//! Fleet-wide "Update all machines & providers" engine and idle-safe silent background auto-updater.
//!
//! Coordinates Backplane self-updates and installed AI provider CLI upgrades across this machine
//! and every connected paired machine over signed `/far/rpc` (`fleet.node.*`), plus a periodic
//! idle-gated background scheduler with a persisted audit log (`<home>/update/silent-log.json`).
use super::{rel, svc::Updates};
use crate::{
    agents::proc::Cli,
    api::{Caller, Fut, RpcHandler, Ticker},
    hub::{now_ms, Hub},
    proc::{self, Kind},
    settings::{agent_versions, tools_install::{self, Plan}},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
        Arc, Mutex, OnceLock,
    },
    time::Duration,
};

pub const SETTING_SILENT_APP: &str = "update.silent.app";
pub const SETTING_SILENT_PROVIDERS: &str = "update.silent.providers";
pub const SETTING_SILENT_PEERS: &str = "update.silent.peers";

/// Default interval between silent background provider update checks (6 hours).
const SILENT_PROVIDER_EVERY_S: u64 = 6 * 3600;
/// Maximum persisted audit log entries.
const MAX_SILENT_LOG: usize = 24;
/// Per-provider upgrade timeout.
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(180);
/// Per-provider `--version` probe timeout.
const VERSION_TIMEOUT: Duration = Duration::from_secs(8);

pub fn silent_app_on(raw: &str) -> bool { raw != "off" }
pub fn silent_providers_on(raw: &str) -> bool { raw == "on" }
pub fn silent_peers_on(raw: &str) -> bool { raw != "off" }

fn silent_provider_interval_s() -> u64 {
    std::env::var("BACKPLANE_SILENT_PROVIDER_INTERVAL_S")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&n| n >= 10)
        .unwrap_or(SILENT_PROVIDER_EVERY_S)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUpdateItem {
    pub id: String,
    pub title: String,
    /// One of: "pending", "checking", "updating", "waiting_idle", "updated", "up_to_date", "manual", "skipped", "failed".
    pub state: String,
    pub old_version: String,
    pub new_version: String,
    pub note: String,
    pub retryable: bool,
    pub page: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateItem {
    /// One of: "idle", "checking", "downloading", "updating", "waiting_idle", "updated", "up_to_date", "package", "off", "failed".
    pub state: String,
    pub channel: String,
    pub old_version: String,
    pub new_version: String,
    pub note: String,
    pub active_turns: usize,
    pub retryable: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MachineUpdateItem {
    /// "local" for this machine, or the peer's link id.
    pub id: String,
    pub name: String,
    pub is_local: bool,
    /// "local" | "computer" | "cloud"
    pub kind: String,
    pub os: String,
    pub online: bool,
    /// "idle" | "checking" | "updating" | "waiting_idle" | "done" | "offline" | "failed" | "cancelled"
    pub state: String,
    pub note: String,
    pub app: AppUpdateItem,
    pub providers: Vec<ProviderUpdateItem>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SilentLogEntry {
    pub at: u64,
    /// "app" | "provider"
    pub scope: String,
    pub machine: String,
    pub target: String,
    pub old_version: String,
    pub new_version: String,
    /// "updated" | "up_to_date" | "deferred" | "failed"
    pub outcome: String,
    pub note: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SilentStatus {
    pub app_enabled: bool,
    pub providers_enabled: bool,
    pub peers_enabled: bool,
    pub last_checked_at: u64,
    pub last_updated_at: u64,
    pub deferred_reason: String,
    pub summary_line: String,
    pub history: Vec<SilentLogEntry>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FleetUpdateSummary {
    pub total_machines: usize,
    pub online_machines: usize,
    pub offline_machines: usize,
    pub updated: usize,
    pub up_to_date: usize,
    #[serde(default)]
    pub managed_elsewhere: usize,
    #[serde(default)]
    pub manual: usize,
    pub waiting_idle: usize,
    pub failed: usize,
    pub in_progress: usize,
    pub done_items: usize,
    pub total_items: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FleetUpdateSnapshot {
    pub run_id: String,
    pub running: bool,
    pub cancelled: bool,
    pub started_at: u64,
    pub finished_at: u64,
    pub summary: FleetUpdateSummary,
    pub machines: Vec<MachineUpdateItem>,
    pub silent: SilentStatus,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedSilentLog {
    last_checked_at: u64,
    last_updated_at: u64,
    deferred_reason: String,
    history: Vec<SilentLogEntry>,
}

/// Pure idle-gate inputs for background auto-updates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdleCheck {
    pub active_turns: usize,
    pub open_asks: usize,
    pub fleet_running: bool,
    pub copy_mode: bool,
}

/// Decides whether a silent background auto-update may run right now.
/// Never interrupts an active agent turn or open user prompt.
pub fn idle_gate(c: &IdleCheck) -> Result<(), String> {
    if c.copy_mode {
        return Err("Copy mode: background updates disabled".into());
    }
    if c.fleet_running {
        return Err("Fleet update is already running".into());
    }
    if c.active_turns > 0 {
        return Err(format!(
            "Waiting for {} active {} to finish",
            c.active_turns,
            if c.active_turns == 1 { "turn" } else { "turns" }
        ));
    }
    if c.open_asks > 0 {
        return Err(format!(
            "Waiting for {} open {} to close",
            c.open_asks,
            if c.open_asks == 1 { "dialog" } else { "dialogs" }
        ));
    }
    Ok(())
}

/// Whether a periodic silent check is due (handles clock skew backwards safely).
pub fn silent_due(now_s: u64, last_s: u64, interval_s: u64) -> bool {
    last_s == 0 || now_s < last_s || now_s.saturating_sub(last_s) >= interval_s
}

/// Computes fleet-wide aggregate counts from the per-machine states.
pub fn summarize(machines: &[MachineUpdateItem]) -> FleetUpdateSummary {
    let mut s = FleetUpdateSummary {
        total_machines: machines.len(),
        ..Default::default()
    };
    for m in machines {
        if m.online {
            s.online_machines += 1;
        } else {
            s.offline_machines += 1;
            continue;
        }
        match m.app.state.as_str() {
            "updated" => { s.updated += 1; s.done_items += 1; s.total_items += 1; }
            "up_to_date" => { s.up_to_date += 1; s.done_items += 1; s.total_items += 1; }
            "package" | "off" => { s.managed_elsewhere += 1; s.done_items += 1; s.total_items += 1; }
            "waiting_idle" => { s.waiting_idle += 1; s.total_items += 1; }
            "failed" => { s.failed += 1; s.done_items += 1; s.total_items += 1; }
            "checking" | "downloading" | "updating" | "restarting" => { s.in_progress += 1; s.total_items += 1; }
            _ => {}
        }
        for p in &m.providers {
            match p.state.as_str() {
                "updated" => { s.updated += 1; s.done_items += 1; s.total_items += 1; }
                "up_to_date" => { s.up_to_date += 1; s.done_items += 1; s.total_items += 1; }
                "manual" | "skipped" => { s.manual += 1; s.done_items += 1; s.total_items += 1; }
                "waiting_idle" => { s.waiting_idle += 1; s.total_items += 1; }
                "failed" => { s.failed += 1; s.done_items += 1; s.total_items += 1; }
                "pending" | "checking" | "updating" => { s.in_progress += 1; s.total_items += 1; }
                _ => {}
            }
        }
    }
    s
}

/// Formats a relative time string for the silent auto-update status line.
pub fn format_ago(now_s: u64, at_s: u64) -> String {
    if at_s == 0 {
        return "never".into();
    }
    let d = now_s.saturating_sub(at_s);
    match d {
        0..=89 => "just now".into(),
        90..=5399 => format!("{} min ago", (d + 30) / 60),
        5400..=129_599 => format!("{} h ago", (d + 1800) / 3600),
        _ => format!("{} d ago", (d + 43_200) / 86_400),
    }
}

/// Formats a concise, transparent one-line summary of the silent auto-updater.
pub fn format_silent_summary(st: &SilentStatus, now_s: u64) -> String {
    if !st.app_enabled && !st.providers_enabled {
        return "Silent background auto-updates are off.".into();
    }
    if !st.deferred_reason.is_empty() {
        return format!("Deferred: {}.", st.deferred_reason);
    }
    if st.last_checked_at == 0 {
        return "Enabled · waiting for first idle check.".into();
    }
    let checked = format!("Last checked {}", format_ago(now_s, st.last_checked_at));
    if let Some(last_upd) = st.history.iter().find(|e| e.outcome == "updated") {
        let delta = if !last_upd.old_version.is_empty() && !last_upd.new_version.is_empty() {
            format!(" {} → {}", vstr(&last_upd.old_version), vstr(&last_upd.new_version))
        } else {
            String::new()
        };
        let on_machine = if last_upd.machine.is_empty() {
            String::new()
        } else {
            format!(" on {}", last_upd.machine)
        };
        return format!("{checked} · Updated {}{delta}{on_machine}.", last_upd.target);
    }
    if let Some(last_err) = st.history.iter().find(|e| e.outcome == "failed") {
        return format!("{checked} · {} failed: {}", last_err.target, last_err.note);
    }
    format!("{checked} · Everything up to date.")
}

/// Extracts a concise actionable error line from command stderr/stdout.
pub fn concise_error(stderr: &str, stdout: &str, code: Option<i32>) -> String {
    let pick = |txt: &str| {
        txt.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("at ") && !l.starts_with("Stack trace"))
            .rev()
            .find(|l| {
                let low = l.to_ascii_lowercase();
                low.contains("error")
                    || low.contains("failed")
                    || low.contains("denied")
                    || low.contains("not found")
                    || low.contains("timeout")
                    || low.contains("network")
                    || low.contains("ssl")
            })
            .or_else(|| txt.lines().map(str::trim).rev().find(|l| !l.is_empty()))
            .map(|l| {
                let c: String = l.chars().take(180).collect();
                c
            })
    };
    if let Some(line) = pick(stderr).or_else(|| pick(stdout)) {
        let trimmed = line
            .strip_prefix("Error: ")
            .or_else(|| line.strip_prefix("error: "))
            .or_else(|| line.strip_prefix("ERROR: "))
            .unwrap_or(&line);
        return trimmed.to_string();
    }
    match code {
        Some(c) => format!("Updater exited with status {c}"),
        None => "Updater was terminated".into(),
    }
}

/// Formats a version string consistently with a leading `v` when it starts with a digit (empty or non-numeric like `test` stays as-is).
fn vstr(v: &str) -> String {
    let t = v.trim();
    if t.is_empty() {
        String::new()
    } else if t.starts_with('v') || !t.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        t.to_string()
    } else {
        format!("v{t}")
    }
}

/// Formats a parsed version tuple as dotted string.
fn dotted(v: &[u64]) -> String {
    v.iter().map(u64::to_string).collect::<Vec<_>>().join(".")
}

/// Parses a version string from CLI `--version` output using `agent_versions::parse`.
pub fn parse_version(out: &str) -> String {
    agent_versions::parse(out).map(|v| dotted(&v)).unwrap_or_default()
}

/// A locally installed provider CLI discovered on this machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedProvider {
    pub id: String,
    pub title: String,
    pub program: String,
    pub path: PathBuf,
    pub version: String,
    pub page: String,
}

async fn output_with_etxtbsy_retry(
    cmd: &mut tokio::process::Command,
    timeout: Duration,
) -> Result<std::io::Result<std::process::Output>, tokio::time::error::Elapsed> {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut tries = 0u32;
    loop {
        let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(rem, cmd.output()).await {
            Ok(Err(e)) if e.raw_os_error() == Some(crate::plat::errno::ETXTBSY) && tries < 40 => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            other => return other,
        }
    }
}

async fn probe_cli_version(path: &Path, cli_path: Option<&std::ffi::OsStr>) -> String {
    let mut cmd = proc::tokio_cmd(Kind::Local, path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("CI", "1")
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .kill_on_drop(true);
    if let Some(p) = cli_path {
        cmd.env("PATH", p);
    }
    let Ok(Ok(out)) = output_with_etxtbsy_retry(&mut cmd, VERSION_TIMEOUT).await else {
        return String::new();
    };
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    parse_version(&text)
}

/// Detects only the AI provider CLIs actually installed on this machine.
/// Never installs or probes providers that are not present on PATH / Backplane's tool dirs.
pub async fn detect_installed_providers(cli: &Cli) -> Vec<DetectedProvider> {
    let child_path = cli.child_path();
    let mut out = Vec::new();
    for s in agent_versions::TABLE {
        let prog = agent_versions::program(s.id);
        let Ok(path) = cli.resolve(prog) else { continue };
        let version = probe_cli_version(&path, child_path.as_deref()).await;
        out.push(DetectedProvider {
            id: s.id.to_string(),
            title: s.title.to_string(),
            program: prog.to_string(),
            path,
            version,
            page: s.page.to_string(),
        });
    }
    out
}

/// Runs the real OS-appropriate non-interactive upgrade command for a single installed provider; its outcome held to the version
/// Backplane needs (`held_to_min`), the same `min` setup and the picker go by.
pub async fn upgrade_provider(
    det: &DetectedProvider,
    cli: &Cli,
    tools: &Path,
    os: &str,
    arch: &str,
    cancel: &AtomicBool,
) -> ProviderUpdateItem {
    held_to_min(run_provider_update(det, cli, tools, os, arch, cancel).await)
}

/// An agent CLI still older than the oldest version Backplane supports (`agent_versions` `min`) after its update is never "Up to date"
/// nor "Updated" (F6: Fleet said Codex 0.100.0 was up to date while setup said it needs 0.169.0): it failed, can be tried again, and says
/// what it is and what is needed, with the CLI's page. A manual-only one says the same in its note.
pub fn held_to_min(mut item: ProviderUpdateItem) -> ProviderUpdateItem {
    let v = &item.new_version;
    if v.trim().is_empty() || !matches!(item.state.as_str(), "up_to_date" | "updated" | "manual") { return item }
    let Some(support) = agent_versions::of(&item.id) else { return item };
    if agent_versions::verdict(&item.id, v)["state"] != "old" { return item }
    let needs = format!("Backplane needs {} or newer", vstr(support.min));
    if item.state == "manual" { item.note = format!("{}: {needs}", vstr(v)); return item }
    item.note = format!("{} after its updater; {needs}", vstr(v));
    item.state = "failed".into();
    item.retryable = true;
    if item.page.is_empty() { item.page = support.page.to_string(); }
    item
}

async fn run_provider_update(
    det: &DetectedProvider,
    cli: &Cli,
    tools: &Path,
    os: &str,
    arch: &str,
    cancel: &AtomicBool,
) -> ProviderUpdateItem {
    if cancel.load(SeqCst) {
        return ProviderUpdateItem {
            id: det.id.clone(),
            title: det.title.clone(),
            state: "skipped".into(),
            old_version: det.version.clone(),
            new_version: det.version.clone(),
            note: "Cancelled".into(),
            retryable: true,
            page: det.page.clone(),
        };
    }
    let has_node = cli.resolve("npm").is_ok();
    let plan = tools_install::update_plan(&det.id, &det.path, tools, os, arch, has_node);
    match plan {
        None => ProviderUpdateItem {
            id: det.id.clone(),
            title: det.title.clone(),
            state: "manual".into(),
            old_version: det.version.clone(),
            new_version: det.version.clone(),
            note: "No automated updater available".into(),
            retryable: false,
            page: det.page.clone(),
        },
        Some(Plan::Link(url)) => ProviderUpdateItem {
            id: det.id.clone(),
            title: det.title.clone(),
            state: "manual".into(),
            old_version: det.version.clone(),
            new_version: det.version.clone(),
            note: if det.version.is_empty() { "Manual update".into() } else { vstr(&det.version) },
            retryable: false,
            page: url.to_string(),
        },
        Some(ref p) => {
            let Some((prog, args)) = tools_install::command(p) else {
                return ProviderUpdateItem {
                    id: det.id.clone(),
                    title: det.title.clone(),
                    state: "manual".into(),
                    old_version: det.version.clone(),
                    new_version: det.version.clone(),
                    note: format!("Manual update ({})", det.page),
                    retryable: false,
                    page: det.page.clone(),
                };
            };
            let child_path = cli.child_path();
            let run_once = |exe: &str, argv: &[String], use_path: bool| {
                let exe = exe.to_string();
                let argv = argv.to_vec();
                let cp = if use_path { child_path.clone() } else { None };
                async move {
                    let mut cmd = proc::tokio_cmd(Kind::Local, &exe);
                    cmd.args(&argv)
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped())
                        .env("CI", "1")
                        .env("NO_COLOR", "1")
                        .env("TERM", "dumb")
                        .env("NONINTERACTIVE", "1")
                        .kill_on_drop(true);
                    if let Some(p) = cp {
                        cmd.env("PATH", p);
                    }
                    match output_with_etxtbsy_retry(&mut cmd, PROVIDER_TIMEOUT).await {
                        Ok(Ok(o)) => Ok(o),
                        Ok(Err(e)) => Err(format!("Could not start {}: {e}", exe)),
                        Err(_) => Err(format!("Timed out after {} s", PROVIDER_TIMEOUT.as_secs())),
                    }
                }
            };

            let mut res = run_once(&prog, &args, matches!(p, Plan::Run(..))).await;
            // Codex fallback: if external `codex update` cannot detect its own install method,
            // fall back to Backplane's managed Codex bundle (same safety net as tools_install.rs).
            if det.id == "codex" && matches!(p, Plan::Run(..)) {
                if let Ok(ref out) = res {
                    if !out.status.success() {
                        let combined = format!(
                            "{}\n{}",
                            String::from_utf8_lossy(&out.stdout),
                            String::from_utf8_lossy(&out.stderr)
                        );
                        if tools_install::codex_update_unknown_method(&combined) {
                            if let Some(bundle) = tools_install::codex_bundle(os, arch) {
                                let fb_plan = tools_install::codex_plan_for(
                                    tools,
                                    tools_install::CODEX_TAG,
                                    &[bundle.codex, bundle.code_mode_host],
                                );
                                if let Some((fb_prog, fb_args)) = tools_install::command(&fb_plan) {
                                    res = run_once(&fb_prog, &fb_args, false).await;
                                }
                            }
                        }
                    }
                }
            }

            match res {
                Err(why) => ProviderUpdateItem {
                    id: det.id.clone(),
                    title: det.title.clone(),
                    state: "failed".into(),
                    old_version: det.version.clone(),
                    new_version: det.version.clone(),
                    note: why,
                    retryable: true,
                    page: det.page.clone(),
                },
                Ok(out) if !out.status.success() => {
                    let note = concise_error(
                        &String::from_utf8_lossy(&out.stderr),
                        &String::from_utf8_lossy(&out.stdout),
                        out.status.code(),
                    );
                    ProviderUpdateItem {
                        id: det.id.clone(),
                        title: det.title.clone(),
                        state: "failed".into(),
                        old_version: det.version.clone(),
                        new_version: det.version.clone(),
                        note,
                        retryable: true,
                        page: det.page.clone(),
                    }
                }
                Ok(_) => {
                    // Re-resolve in case a managed fallback placed a newer binary earlier on PATH.
                    let resolved = cli.resolve(&det.program).unwrap_or_else(|_| det.path.clone());
                    let new_ver = probe_cli_version(&resolved, child_path.as_deref()).await;
                    let (state, note) = if !new_ver.is_empty() && !det.version.is_empty() && new_ver != det.version {
                        ("updated".to_string(), format!("{} → {}", vstr(&det.version), vstr(&new_ver)))
                    } else if !new_ver.is_empty() {
                        ("up_to_date".to_string(), vstr(&new_ver))
                    } else {
                        ("up_to_date".to_string(), String::new())
                    };
                    ProviderUpdateItem {
                        id: det.id.clone(),
                        title: det.title.clone(),
                        state,
                        old_version: det.version.clone(),
                        new_version: if new_ver.is_empty() { det.version.clone() } else { new_ver },
                        note,
                        retryable: false,
                        page: det.page.clone(),
                    }
                }
            }
        }
    }
}

/// Maps `update.status` JSON into an `AppUpdateItem`.
pub fn app_item_from_status(
    current: &str,
    channel: &str,
    status_json: &str,
    active_turns: usize,
) -> AppUpdateItem {
    let v: Value = serde_json::from_str(status_json).unwrap_or_default();
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let raw_state = s("state");
    let avail = s("available");
    let note = s("note");
    let ch = if !s("channel").is_empty() { s("channel") } else { channel.to_string() };
    let cur = if !s("current").is_empty() { s("current") } else { current.to_string() };

    let (state, display_note, retryable) = match raw_state.as_str() {
        // a hub not run from a builds folder (svc.rs: a system package, a plain folder, a dev build) or one that said nothing: how it is
        // updated is not known here, so no package manager is named (Backplane ships no apt, brew or winget package)
        "" | "package" => ("package".into(), format!("{} · updated outside Backplane", vstr(&cur)), false),
        "off" => ("off".into(), format!("{} · self-updates disabled", vstr(&cur)), false),
        "checking" => ("checking".into(), vstr(&cur), false),
        "downloading" => ("downloading".into(), format!("{} → {}", vstr(&cur), vstr(&avail)), false),
        "waiting" => (
            "waiting_idle".into(),
            if active_turns > 0 {
                format!("{} ready · waiting for {active_turns} active {}", vstr(&avail), if active_turns == 1 { "turn" } else { "turns" })
            } else if note.is_empty() {
                format!("{} ready · waiting for idle", vstr(&avail))
            } else {
                note
            },
            false,
        ),
        "installing" => ("updating".into(), format!("{} → {}", vstr(&cur), vstr(&avail)), false),
        "failed" => ("failed".into(), if note.is_empty() { "Backplane update failed".into() } else { note }, true),
        _ => {
            if note.starts_with("Updated to ") {
                ("updated".into(), note, false)
            } else {
                ("up_to_date".into(), vstr(&cur), false)
            }
        }
    };
    AppUpdateItem {
        state,
        channel: ch,
        old_version: cur,
        new_version: avail,
        note: display_note,
        active_turns,
        retryable,
    }
}

/// Whether a `/far/rpc` reply from `fleet.node.update` means the peer predates remote self-update.
pub fn is_unsupported_remote_update(code: u16, body: &str) -> bool {
    let trimmed = body.trim();
    code == 501
        || (code == 403 && trimmed == "not something this machine shares")
        || (code == 200 && trimmed.contains("not something this machine does"))
}

/// Clear, actionable explanation when a peer predates `fleet.node.update`.
pub fn unsupported_remote_update_note(name: &str, kind: &str) -> String {
    if kind == "cloud" {
        "Runs an older Backplane build that predates remote self-update. Update this Cloud Hub from its host/AWS control plane once; future updates can run from here.".into()
    } else {
        format!("Runs an older Backplane build that predates remote self-update. Update Backplane directly on {name} once; future updates can run from here.")
    }
}

/// Clear explanation when a Cloud Hub VM runs an image-managed binary without `BACKPLANE_BUILDS`.
pub fn cloud_package_update_note(cur_ver: &str) -> String {
    let v = vstr(cur_ver);
    if v.is_empty() {
        "Cloud Hub binary is image-managed and cannot self-update in place. Update this Cloud Hub from its host/AWS control plane.".into()
    } else {
        format!("{v} · Cloud Hub binary is image-managed and cannot self-update in place. Update this Cloud Hub from its host/AWS control plane.")
    }
}

/// Global registry so `/far/rpc` (`fleet.node.*`) and `machinespage` can access the hub's `FleetUpdater`.
static REGISTRY: OnceLock<Mutex<BTreeMap<PathBuf, Arc<FleetUpdater>>>> = OnceLock::new();
fn registry() -> &'static Mutex<BTreeMap<PathBuf, Arc<FleetUpdater>>> {
    REGISTRY.get_or_init(|| Mutex::new(BTreeMap::new()))
}

pub fn of(hub: &Hub) -> Option<Arc<FleetUpdater>> {
    registry().lock().unwrap().get(&hub.cfg.home).cloned()
}

/// Coordinator for manual fleet updates and silent idle-safe background auto-updates.
pub struct FleetUpdater {
    updates: Arc<Updates>,
    state: Mutex<FleetUpdateSnapshot>,
    publish_lock: tokio::sync::Mutex<()>,
    local_node: Mutex<Option<MachineUpdateItem>>,
    running: AtomicBool,
    local_node_running: AtomicBool,
    cancel: Arc<AtomicBool>,
    local_cancel: Arc<AtomicBool>,
    seq: AtomicU64,
    last_silent_providers: Mutex<u64>,
}

impl FleetUpdater {
    pub fn new(updates: Arc<Updates>) -> Self {
        Self {
            updates,
            state: Mutex::new(FleetUpdateSnapshot::default()),
            publish_lock: tokio::sync::Mutex::new(()),
            local_node: Mutex::new(None),
            running: AtomicBool::new(false),
            local_node_running: AtomicBool::new(false),
            cancel: Arc::new(AtomicBool::new(false)),
            local_cancel: Arc::new(AtomicBool::new(false)),
            seq: AtomicU64::new(1),
            last_silent_providers: Mutex::new(0),
        }
    }

    pub fn is_running(&self) -> bool {
        self.running.load(SeqCst)
    }

    fn silent_log_path(hub: &Hub) -> PathBuf {
        hub.cfg.home.join("update").join("silent-log.json")
    }

    fn load_silent_log(hub: &Hub) -> PersistedSilentLog {
        fs::read_to_string(Self::silent_log_path(hub))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save_silent_log(hub: &Hub, log: &PersistedSilentLog) {
        let p = Self::silent_log_path(hub);
        if let Some(dir) = p.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(log) {
            let tmp = p.with_extension("json.tmp");
            if fs::write(&tmp, text).is_ok() {
                let _ = fs::rename(&tmp, &p);
            }
        }
    }

    /// Appends an entry to the persisted silent audit log and publishes updated status.
    pub async fn record_silent_event(
        &self,
        hub: &Arc<Hub>,
        entry: Option<SilentLogEntry>,
        checked_at: Option<u64>,
        deferred_reason: String,
    ) {
        let mut log = Self::load_silent_log(hub);
        if let Some(at) = checked_at {
            log.last_checked_at = at;
        }
        log.deferred_reason = deferred_reason;
        if let Some(e) = entry {
            if e.outcome == "updated" {
                log.last_updated_at = e.at;
            }
            log.history.insert(0, e);
            log.history.truncate(MAX_SILENT_LOG);
        }
        Self::save_silent_log(hub, &log);
        self.refresh_silent_status(hub).await;
    }

    async fn read_silent_status(&self, hub: &Arc<Hub>) -> SilentStatus {
        let app_enabled = silent_app_on(&hub.setting(SETTING_SILENT_APP).await.unwrap_or_default());
        let providers_enabled = silent_providers_on(&hub.setting(SETTING_SILENT_PROVIDERS).await.unwrap_or_default());
        let peers_enabled = silent_peers_on(&hub.setting(SETTING_SILENT_PEERS).await.unwrap_or_default());
        let log = Self::load_silent_log(hub);
        let now_s = now_ms() / 1000;
        let mut st = SilentStatus {
            app_enabled,
            providers_enabled,
            peers_enabled,
            last_checked_at: log.last_checked_at,
            last_updated_at: log.last_updated_at,
            deferred_reason: log.deferred_reason,
            summary_line: String::new(),
            history: log.history,
        };
        st.summary_line = format_silent_summary(&st, now_s);
        st
    }

    pub async fn refresh_silent_status(&self, hub: &Arc<Hub>) {
        let silent = self.read_silent_status(hub).await;
        {
            let mut g = self.state.lock().unwrap();
            g.silent = silent.clone();
        }
        self.publish(hub).await;
    }

    pub async fn snapshot(&self, hub: &Arc<Hub>) -> FleetUpdateSnapshot {
        let silent = self.read_silent_status(hub).await;
        let mut snap = self.state.lock().unwrap().clone();
        snap.silent = silent;
        snap.summary = summarize(&snap.machines);
        snap
    }

    async fn publish(&self, hub: &Arc<Hub>) {
        let _guard = self.publish_lock.lock().await;
        let snap = {
            let mut g = self.state.lock().unwrap();
            g.summary = summarize(&g.machines);
            g.clone()
        };
        if let Ok(line) = serde_json::to_string(&snap) {
            hub.set_info("fleet.update", &line).await;
            hub.push_all(&json!({"t": "fleet.update", "state": snap}));
            hub.bump_views();
        }
    }

    async fn count_idle_state(hub: &Arc<Hub>, fleet_running: bool) -> IdleCheck {
        let g = hub.model().await;
        let active_turns = g.threads.values().filter(|t| t.turn == "running").count();
        let open_asks = crate::statehost::policies()
            .and_then(|p| p.with_state(|st| st.asks.values().filter(|(_, open)| *open).count()))
            .unwrap_or(0);
        IdleCheck {
            active_turns,
            open_asks,
            fleet_running,
            copy_mode: crate::copy::on(),
        }
    }

    /// Builds a machine's local info snapshot (used both locally and via `/far/rpc` `fleet.node.info`).
    pub async fn local_info(&self, hub: &Arc<Hub>) -> MachineUpdateItem {
        let name = hub.mirrors().here();
        let name = if name.is_empty() { "This computer".into() } else { name };
        let info = hub.info_now();
        let ch = rel::channel(&hub.setting("update.channel").await.unwrap_or_default()).to_string();
        let idle = Self::count_idle_state(hub, false).await;
        let app = app_item_from_status(
            &hub.cfg.version,
            &ch,
            info["update.status"].as_str().unwrap_or(""),
            idle.active_turns,
        );
        let cli = Cli::from_env();
        let detected = detect_installed_providers(&cli).await;
        let providers = detected
            .into_iter()
            .map(|d| ProviderUpdateItem {
                id: d.id,
                title: d.title,
                state: "pending".into(),
                old_version: d.version.clone(),
                new_version: d.version,
                note: String::new(),
                retryable: false,
                page: d.page,
            })
            .collect();
        MachineUpdateItem {
            id: "local".into(),
            name,
            is_local: true,
            kind: "local".into(),
            os: format!("{}/{}", hub.cfg.os, hub.cfg.arch),
            online: true,
            state: "idle".into(),
            note: String::new(),
            app,
            providers,
        }
    }

    /// Runs a local node update (Backplane check/stage respecting idle gate + all installed providers).
    /// Used both for this machine during a fleet run and when a paired machine calls `fleet.node.update`.
    pub async fn run_local_node(
        self: &Arc<Self>,
        hub: &Arc<Hub>,
        provider_filter: Option<HashSet<String>>,
        include_app: bool,
        silent: bool,
        cancel: Arc<AtomicBool>,
        mut on_progress: impl FnMut(&MachineUpdateItem) + Send,
    ) -> MachineUpdateItem {
        let mut item = self.local_info(hub).await;
        if let Some(ref filter) = provider_filter {
            item.providers.retain(|p| filter.contains(&p.id));
        }
        item.state = "updating".into();
        on_progress(&item);

        // 1. Installed provider CLIs first (never installs uninstalled providers; never interrupts active turns on that provider).
        let cli = Cli::from_env();
        let tools = tools_install::tools_dir();
        let detected = detect_installed_providers(&cli).await;
        let filtered: Vec<DetectedProvider> = detected
            .into_iter()
            .filter(|d| provider_filter.as_ref().map_or(true, |f| f.contains(&d.id)))
            .collect();

        if silent {
            let idle = Self::count_idle_state(hub, false).await;
            if let Err(reason) = idle_gate(&idle) {
                for p in &mut item.providers {
                    p.state = "waiting_idle".into();
                    p.note = reason.clone();
                }
                item.state = "waiting_idle".into();
                item.note = reason;
                on_progress(&item);
                return item;
            }
        }

        let mut deferred: Vec<DetectedProvider> = Vec::new();
        let active_for = |hub: &Arc<Hub>, prog: &str| {
            let hub = hub.clone();
            let prog = prog.to_string();
            async move {
                let def_prov = hub.setting("agent.provider").await.unwrap_or_else(|| "claude".into());
                let def_prog = crate::settings::agent_versions::program(&def_prov);
                let g = hub.model().await;
                g.threads
                    .values()
                    .filter(|t| {
                        t.turn == "running" && {
                            let tp = if t.provider.is_empty() {
                                def_prog
                            } else {
                                crate::settings::agent_versions::program(&t.provider)
                            };
                            tp == prog
                        }
                    })
                    .count()
            }
        };

        for det in filtered {
            // Check whether a live turn is actively running on this provider: never upgrade a CLI out from under a running turn.
            let active_for_prov = active_for(hub, &det.program).await;
            if active_for_prov > 0 && !cancel.load(SeqCst) {
                let ver = vstr(&det.version);
                let wait_note = if ver.is_empty() {
                    format!(
                        "Waiting for {active_for_prov} active {} to finish",
                        if active_for_prov == 1 { "turn" } else { "turns" }
                    )
                } else {
                    format!(
                        "{ver} · waiting for {active_for_prov} active {}",
                        if active_for_prov == 1 { "turn" } else { "turns" }
                    )
                };
                if let Some(slot) = item.providers.iter_mut().find(|p| p.id == det.id) {
                    slot.state = "waiting_idle".into();
                    slot.note = wait_note;
                    slot.retryable = false;
                }
                deferred.push(det);
                on_progress(&item);
                continue;
            }

            if let Some(slot) = item.providers.iter_mut().find(|p| p.id == det.id) {
                slot.state = if cancel.load(SeqCst) { "skipped".into() } else { "updating".into() };
                slot.note = if cancel.load(SeqCst) { "Cancelled".into() } else { vstr(&det.version) };
            }
            on_progress(&item);

            let res = upgrade_provider(&det, &cli, &tools, &hub.cfg.os, &hub.cfg.arch, &cancel).await;
            if let Some(slot) = item.providers.iter_mut().find(|p| p.id == det.id) {
                *slot = res;
            } else {
                item.providers.push(res);
            }
            on_progress(&item);
        }

        // Actually wait for any deferred provider's active turn(s) to finish, then upgrade automatically (cancellable).
        while !deferred.is_empty() {
            if cancel.load(SeqCst) {
                for det in deferred.drain(..) {
                    if let Some(slot) = item.providers.iter_mut().find(|p| p.id == det.id) {
                        slot.state = "skipped".into();
                        slot.note = "Cancelled while waiting for idle".into();
                        slot.retryable = true;
                    }
                }
                on_progress(&item);
                break;
            }
            let mut still_waiting = Vec::new();
            let mut progressed = false;
            for det in deferred {
                let active_n = active_for(hub, &det.program).await;
                if active_n > 0 {
                    let ver = vstr(&det.version);
                    let wait_note = if ver.is_empty() {
                        format!(
                            "Waiting for {active_n} active {} to finish",
                            if active_n == 1 { "turn" } else { "turns" }
                        )
                    } else {
                        format!(
                            "{ver} · waiting for {active_n} active {}",
                            if active_n == 1 { "turn" } else { "turns" }
                        )
                    };
                    if let Some(slot) = item.providers.iter_mut().find(|p| p.id == det.id) {
                        if slot.note != wait_note {
                            slot.note = wait_note;
                            progressed = true;
                        }
                    }
                    still_waiting.push(det);
                } else {
                    progressed = true;
                    if let Some(slot) = item.providers.iter_mut().find(|p| p.id == det.id) {
                        slot.state = "updating".into();
                        slot.note = vstr(&det.version);
                    }
                    on_progress(&item);
                    let res = upgrade_provider(&det, &cli, &tools, &hub.cfg.os, &hub.cfg.arch, &cancel).await;
                    if let Some(slot) = item.providers.iter_mut().find(|p| p.id == det.id) {
                        *slot = res;
                    } else {
                        item.providers.push(res);
                    }
                    on_progress(&item);
                }
            }
            deferred = still_waiting;
            if progressed && !deferred.is_empty() {
                on_progress(&item);
            }
            if !deferred.is_empty() {
                tokio::time::sleep(Duration::from_millis(400)).await;
            }
        }

        // 2. Backplane app update LAST (after provider upgrades finish, never forcing restart while turns are running).
        if include_app && !cancel.load(SeqCst) {
            let idle = Self::count_idle_state(hub, false).await;
            if silent {
                if let Err(reason) = idle_gate(&idle) {
                    item.app.state = "waiting_idle".into();
                    item.app.note = reason;
                    item.app.active_turns = idle.active_turns;
                    on_progress(&item);
                } else {
                    self.updates.pass(hub, now_ms() / 1000).await;
                    let info = hub.info_now();
                    let ch = rel::channel(&hub.setting("update.channel").await.unwrap_or_default()).to_string();
                    item.app = app_item_from_status(
                        &hub.cfg.version,
                        &ch,
                        info["update.status"].as_str().unwrap_or(""),
                        idle.active_turns,
                    );
                    on_progress(&item);
                }
            } else {
                item.app.state = "checking".into();
                item.app.note = "Checking for Backplane updates…".into();
                on_progress(&item);
                self.updates.pass(hub, now_ms() / 1000).await;
                let info = hub.info_now();
                let ch = rel::channel(&hub.setting("update.channel").await.unwrap_or_default()).to_string();
                let idle_after = Self::count_idle_state(hub, false).await;
                item.app = app_item_from_status(
                    &hub.cfg.version,
                    &ch,
                    info["update.status"].as_str().unwrap_or(""),
                    idle_after.active_turns,
                );
                on_progress(&item);
            }
        }

        // Refresh models probe after provider updates so version badges in Settings stay current.
        if item.providers.iter().any(|p| p.state == "updated") {
            crate::settings::models_probe::refresh_soon(hub);
        }

        item.state = if cancel.load(SeqCst) {
            "cancelled".into()
        } else if item.app.state == "failed" || item.providers.iter().any(|p| p.state == "failed") {
            "failed".into()
        } else if item.app.state == "waiting_idle" || item.providers.iter().any(|p| p.state == "waiting_idle") {
            "waiting_idle".into()
        } else if item.app.state == "updated" || item.providers.iter().any(|p| p.state == "updated") {
            "updated".into()
        } else {
            "done".into()
        };
        on_progress(&item);
        item
    }

    /// Starts a fleet-wide update across this machine and every connected paired machine.
    /// Deduplicates concurrent triggers: if a run is already active, returns `(snapshot, true)`.
    pub async fn start_fleet(
        self: &Arc<Self>,
        hub: &Arc<Hub>,
        machine_filter: Option<Vec<String>>,
        provider_filter: Option<Vec<String>>,
    ) -> (FleetUpdateSnapshot, bool) {
        self.start_fleet_scoped(hub, machine_filter, provider_filter, None).await
    }

    /// Starts a fleet update with optional per-machine provider scopes (used by `retryFailed`).
    pub async fn start_fleet_scoped(
        self: &Arc<Self>,
        hub: &Arc<Hub>,
        machine_filter: Option<Vec<String>>,
        provider_filter: Option<Vec<String>>,
        per_machine_providers: Option<std::collections::HashMap<String, Option<HashSet<String>>>>,
    ) -> (FleetUpdateSnapshot, bool) {
        if self.running.swap(true, SeqCst) {
            return (self.snapshot(hub).await, true);
        }
        self.cancel.store(false, SeqCst);
        let run_id = format!("fleet-{}-{}", now_ms() / 1000, self.seq.fetch_add(1, SeqCst));
        let started_at = now_ms() / 1000;
        let mfilter: Option<HashSet<String>> = machine_filter
            .filter(|v| !v.is_empty())
            .map(|v| v.into_iter().collect());
        let pfilter: Option<HashSet<String>> = provider_filter
            .filter(|v| !v.is_empty())
            .map(|v| v.into_iter().collect());

        let local_name = {
            let h = hub.mirrors().here();
            if h.is_empty() { "This computer".into() } else { h }
        };
        let mut initial_machines = Vec::new();
        if mfilter.as_ref().map_or(true, |f| f.contains("local")) {
            initial_machines.push(MachineUpdateItem {
                id: "local".into(),
                name: local_name,
                is_local: true,
                kind: "local".into(),
                os: format!("{}/{}", hub.cfg.os, hub.cfg.arch),
                online: true,
                state: "checking".into(),
                note: "Starting update…".into(),
                app: AppUpdateItem {
                    state: "checking".into(),
                    old_version: hub.cfg.version.clone(),
                    note: "Checking…".into(),
                    ..Default::default()
                },
                providers: vec![],
            });
        }
        // Collect ALL paired owner peers: live `far_machines()` plus offline/away paired peers from `Peering::page_data()` (or `info["machines"]` in tests).
        let mut seen_peers: HashSet<String> = HashSet::new();
        let mut all_peers: Vec<(String, String, bool, String)> = Vec::new(); // (id, name, away, kind)
        let info_now = hub.info_now();
        let peering_data = crate::net::start::peering().map(|p| p.page_data());
        let info_machines_parsed: Value = info_now["machines"]
            .as_str()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_else(|| info_now["machines"].clone());
        let linked_meta: Vec<Value> = peering_data
            .as_ref()
            .and_then(|d| d["linked"].as_array())
            .into_iter()
            .flatten()
            .chain(info_machines_parsed["linked"].as_array().into_iter().flatten())
            .cloned()
            .collect();
        let kind_for = |id: &str| -> String {
            linked_meta
                .iter()
                .find(|l| l["id"].as_str() == Some(id))
                .map_or("computer", |l| {
                    if crate::net::machinespage::is_cloud(l, &info_now) { "cloud" } else { "computer" }
                })
                .to_string()
        };
        for (link, name, _url) in hub.far_machines() {
            seen_peers.insert(link.clone());
            let away = hub.mirrors().away_since(&link).is_some();
            let kind = kind_for(&link);
            all_peers.push((link, name, away, kind));
        }
        for l in &linked_meta {
            if l["state"].as_str() != Some("paired") { continue }
            let id = l["id"].as_str().unwrap_or("").to_string();
            if id.is_empty() || !seen_peers.insert(id.clone()) { continue }
            let name = l["name"].as_str().unwrap_or(&id).to_string();
            let away = l["away"].as_bool().unwrap_or(false) || hub.mirrors().away_since(&id).is_some();
            let kind = if crate::net::machinespage::is_cloud(l, &info_now) { "cloud" } else { "computer" }.to_string();
            all_peers.push((id, name, away, kind));
        }
        for (link, name, away, kind) in &all_peers {
            if !mfilter.as_ref().map_or(true, |f| f.contains(link)) {
                continue;
            }
            initial_machines.push(MachineUpdateItem {
                id: link.clone(),
                name: if name.is_empty() { link.clone() } else { name.clone() },
                is_local: false,
                kind: kind.clone(),
                os: String::new(),
                online: !away,
                state: if *away { "offline".into() } else { "checking".into() },
                note: if *away { "Offline — skipped".into() } else { String::new() },
                app: AppUpdateItem::default(),
                providers: vec![],
            });
        }

        let silent = self.read_silent_status(hub).await;
        let scoped = mfilter.is_some() || pfilter.is_some() || per_machine_providers.is_some();
        let filter_for = |mid: &str| -> Option<HashSet<String>> {
            if let Some(ref map) = per_machine_providers {
                map.get(mid).cloned().flatten()
            } else {
                pfilter.clone()
            }
        };
        {
            let mut g = self.state.lock().unwrap();
            let merged_machines = if scoped && !g.machines.is_empty() {
                let mut cur = g.machines.clone();
                for upd in &initial_machines {
                    if let Some(slot) = cur.iter_mut().find(|m| m.id == upd.id) {
                        if let Some(pf) = filter_for(&upd.id) {
                            // Scoped provider retry: keep existing app & untouched providers in place.
                            slot.state = "updating".into();
                            for pr in &mut slot.providers {
                                if pf.contains(&pr.id) {
                                    pr.state = "checking".into();
                                    pr.note.clear();
                                    pr.retryable = false;
                                }
                            }
                        } else {
                            *slot = upd.clone();
                        }
                    } else {
                        cur.push(upd.clone());
                    }
                }
                cur
            } else {
                initial_machines.clone()
            };
            *g = FleetUpdateSnapshot {
                run_id: run_id.clone(),
                running: true,
                cancelled: false,
                started_at,
                finished_at: 0,
                summary: summarize(&merged_machines),
                machines: merged_machines,
                silent,
            };
        }
        self.publish(hub).await;

        let me = self.clone();
        let hub_bg = hub.clone();
        tokio::spawn(async move {
            let local_pf = if let Some(ref map) = per_machine_providers {
                map.get("local").cloned().flatten()
            } else {
                pfilter.clone()
            };
            let run_local = initial_machines.iter().any(|m| m.is_local && m.online);
            let run_local_app = run_local && local_pf.is_none();
            let mut handles = Vec::new();
            for m in initial_machines {
                if !m.online {
                    continue;
                }
                let me = me.clone();
                let hub = hub_bg.clone();
                let m_pfilter = if let Some(ref map) = per_machine_providers {
                    map.get(&m.id).cloned().flatten()
                } else {
                    pfilter.clone()
                };
                let cancel = me.cancel.clone();
                let include_app = m_pfilter.is_none();
                handles.push(tokio::spawn(async move {
                    if m.is_local {
                        // Run local provider updates concurrently with remote peers,
                        // deferring local Backplane self-update/restart until all remote peers finish
                        // so the coordinator hub never restarts mid-fleet-run.
                        let me_cb = me.clone();
                        let hub_cb = hub.clone();
                        let pf_merge = m_pfilter.clone();
                        let pf_done = m_pfilter.clone();
                        let final_item = me
                            .run_local_node(&hub, m_pfilter, false, false, cancel, move |cur| {
                                me_cb.merge_machine_sync("local", cur.clone(), pf_merge.as_ref());
                                let me2 = me_cb.clone();
                                let h2 = hub_cb.clone();
                                tokio::spawn(async move { me2.publish(&h2).await; });
                            })
                            .await;
                        me.merge_machine_sync("local", final_item, pf_done.as_ref());
                        me.publish(&hub).await;
                    } else {
                        me.run_remote_peer(&hub, &m.id, &m.name, &m.kind, m_pfilter, include_app, cancel).await;
                    }
                }));
            }
            for h in handles {
                let _ = h.await;
            }
            // Now that all remote peers have finished, apply local Backplane update last.
            if run_local_app && !me.cancel.load(SeqCst) {
                me.updates.pass(&hub_bg, now_ms() / 1000).await;
                let info = hub_bg.info_now();
                let ch = rel::channel(&hub_bg.setting("update.channel").await.unwrap_or_default()).to_string();
                let idle_after = Self::count_idle_state(&hub_bg, false).await;
                let app = app_item_from_status(
                    &hub_bg.cfg.version,
                    &ch,
                    info["update.status"].as_str().unwrap_or(""),
                    idle_after.active_turns,
                );
                {
                    let mut g = me.state.lock().unwrap();
                    if let Some(slot) = g.machines.iter_mut().find(|m| m.id == "local") {
                        slot.app = app;
                        slot.state = if slot.app.state == "failed" || slot.providers.iter().any(|p| p.state == "failed") {
                            "failed".into()
                        } else if slot.app.state == "waiting_idle" || slot.providers.iter().any(|p| p.state == "waiting_idle") {
                            "waiting_idle".into()
                        } else if slot.app.state == "updated" || slot.providers.iter().any(|p| p.state == "updated") {
                            "updated".into()
                        } else {
                            "done".into()
                        };
                    }
                    g.summary = summarize(&g.machines);
                }
            }
            let cancelled = me.cancel.load(SeqCst);
            {
                let mut g = me.state.lock().unwrap();
                g.running = false;
                g.cancelled = cancelled;
                g.finished_at = now_ms() / 1000;
                g.summary = summarize(&g.machines);
            }
            me.running.store(false, SeqCst);
            me.publish(&hub_bg).await;
        });

        (self.snapshot(hub).await, false)
    }

    fn merge_machine_sync(&self, id: &str, mut item: MachineUpdateItem, pfilter: Option<&HashSet<String>>) {
        let mut g = self.state.lock().unwrap();
        if let Some(slot) = g.machines.iter_mut().find(|m| m.id == id) {
            if let Some(pf) = pfilter {
                // Keep untouched providers and app status during a scoped provider retry.
                let mut merged = slot.providers.clone();
                for p in item.providers {
                    if pf.contains(&p.id) {
                        if let Some(existing) = merged.iter_mut().find(|e| e.id == p.id) {
                            *existing = p;
                        } else {
                            merged.push(p);
                        }
                    }
                }
                slot.providers = merged;
                slot.state = if slot.app.state == "failed" || slot.providers.iter().any(|p| p.state == "failed") {
                    "failed".into()
                } else if slot.providers.iter().any(|p| matches!(p.state.as_str(), "checking" | "updating")) {
                    "updating".into()
                } else if slot.app.state == "waiting_idle" || slot.providers.iter().any(|p| p.state == "waiting_idle") {
                    "waiting_idle".into()
                } else if slot.app.state == "updated" || slot.providers.iter().any(|p| p.state == "updated") {
                    "updated".into()
                } else {
                    "done".into()
                };
            } else {
                // Preserve existing app state if item came from a provider-only phase.
                if item.app.state == "checking" && !slot.app.state.is_empty() && slot.app.state != "checking" {
                    item.app = slot.app.clone();
                }
                *slot = item;
            }
        } else {
            g.machines.push(item);
        }
        g.summary = summarize(&g.machines);
    }

    fn update_machine_sync(&self, id: &str, item: MachineUpdateItem) {
        self.merge_machine_sync(id, item, None);
    }

    async fn run_remote_peer(
        &self,
        hub: &Arc<Hub>,
        link: &str,
        name: &str,
        kind: &str,
        pfilter: Option<HashSet<String>>,
        include_app: bool,
        cancel: Arc<AtomicBool>,
    ) {
        let params = json!({
            "providers": pfilter.as_ref().map(|s| s.iter().cloned().collect::<Vec<_>>()),
            "includeApp": include_app,
            "silent": false,
        });
        let (code, body) = hub.far_raw(link, "fleet.node.update", &params).await;
        match crate::settings::accounts_there::answer(name, code, &body) {
            Ok(val) => {
                let mut saw_app_update = include_app;
                let mut waiting_reconnect = false;
                let mut lost_polls: u32 = 0;
                let normalize = |item: &mut MachineUpdateItem| {
                    item.id = link.to_string();
                    item.name = name.to_string();
                    item.is_local = false;
                    item.kind = kind.to_string();
                    item.online = true;
                    if kind == "cloud" && item.app.state == "package" {
                        item.app.note = cloud_package_update_note(&item.app.old_version);
                    }
                };
                if let Ok(mut item) = serde_json::from_value::<MachineUpdateItem>(val) {
                    normalize(&mut item);
                    if matches!(item.app.state.as_str(), "checking" | "downloading" | "updating") {
                        saw_app_update = true;
                    }
                    self.merge_machine_sync(link, item, pfilter.as_ref());
                    self.publish(hub).await;
                }
                // Poll `fleet.node.status` until the remote machine finishes (or restarts & reconnects, or cancelled).
                for _ in 0..120 {
                    if cancel.load(SeqCst) {
                        let _ = hub.far_raw(link, "fleet.node.cancel", &json!({})).await;
                        break;
                    }
                    let done = {
                        let g = self.state.lock().unwrap();
                        g.machines.iter().find(|m| m.id == link).map_or(true, |m| {
                            !matches!(m.state.as_str(), "checking" | "updating")
                                && !matches!(m.app.state.as_str(), "checking" | "downloading" | "updating" | "restarting")
                        })
                    };
                    if done && !waiting_reconnect {
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    let (sc, sb) = hub.far_raw(link, "fleet.node.status", &json!({})).await;
                    if let Ok(sv) = crate::settings::accounts_there::answer(name, sc, &sb) {
                        if let Ok(mut item) = serde_json::from_value::<MachineUpdateItem>(sv) {
                            normalize(&mut item);
                            if waiting_reconnect {
                                waiting_reconnect = false;
                                lost_polls = 0;
                                if matches!(item.state.as_str(), "idle" | "done")
                                    && matches!(item.app.state.as_str(), "idle" | "up_to_date" | "updated")
                                {
                                    item.state = "updated".into();
                                    if item.app.state != "updated" {
                                        item.app.state = "updated".into();
                                    }
                                    if item.app.note.is_empty() {
                                        item.app.note = format!("Reconnected on {}", vstr(&item.app.old_version));
                                    }
                                }
                            } else if matches!(item.app.state.as_str(), "checking" | "downloading" | "updating") {
                                saw_app_update = true;
                            }
                            self.merge_machine_sync(link, item, pfilter.as_ref());
                            self.publish(hub).await;
                        }
                    } else if sc == 0 {
                        if saw_app_update && lost_polls < 45 {
                            waiting_reconnect = true;
                            lost_polls += 1;
                            if lost_polls == 1 {
                                let restarting_item = {
                                    let g = self.state.lock().unwrap();
                                    let mut cur = g
                                        .machines
                                        .iter()
                                        .find(|m| m.id == link)
                                        .cloned()
                                        .unwrap_or_else(|| MachineUpdateItem {
                                            id: link.to_string(),
                                            name: name.to_string(),
                                            is_local: false,
                                            kind: kind.to_string(),
                                            online: true,
                                            ..Default::default()
                                        });
                                    cur.online = true;
                                    cur.state = "updating".into();
                                    cur.note = format!("Restarting {name} and waiting for it to reconnect…");
                                    cur.app.state = "restarting".into();
                                    cur.app.note = "Restarting and reconnecting…".into();
                                    cur
                                };
                                self.update_machine_sync(link, restarting_item);
                                self.publish(hub).await;
                            }
                            continue;
                        }
                        let msg = if waiting_reconnect {
                            "Did not reconnect after restarting"
                        } else {
                            "Connection lost during update"
                        };
                        self.mark_peer_offline(hub, link, name, kind, msg).await;
                        break;
                    }
                }
            }
            Err(why) => {
                if code == 0 {
                    self.mark_peer_offline(hub, link, name, kind, "Machine is offline — skipped").await;
                } else {
                    let msg = if is_unsupported_remote_update(code, &body) {
                        unsupported_remote_update_note(name, kind)
                    } else {
                        why
                    };
                    self.update_machine_sync(
                        link,
                        MachineUpdateItem {
                            id: link.to_string(),
                            name: name.to_string(),
                            is_local: false,
                            kind: kind.to_string(),
                            os: String::new(),
                            online: true,
                            state: "failed".into(),
                            note: msg.clone(),
                            app: AppUpdateItem {
                                state: "failed".into(),
                                note: msg,
                                retryable: true,
                                ..Default::default()
                            },
                            providers: vec![],
                        },
                    );
                    self.publish(hub).await;
                }
            }
        }
        // Automatically re-evaluate bot-move preflight after a peer update finishes or fails.
        crate::net::homemove::on_fleet_update_finished(hub, link);
    }

    async fn mark_peer_offline(&self, hub: &Arc<Hub>, link: &str, name: &str, kind: &str, note: &str) {
        self.update_machine_sync(
            link,
            MachineUpdateItem {
                id: link.to_string(),
                name: name.to_string(),
                is_local: false,
                kind: kind.to_string(),
                os: String::new(),
                online: false,
                state: "offline".into(),
                note: note.into(),
                app: AppUpdateItem::default(),
                providers: vec![],
            },
        );
        self.publish(hub).await;
    }

    pub async fn cancel_fleet(&self, hub: &Arc<Hub>) -> FleetUpdateSnapshot {
        self.cancel.store(true, SeqCst);
        self.local_cancel.store(true, SeqCst);
        let snap = self.snapshot(hub).await;
        self.publish(hub).await;
        snap
    }

    /// Periodic idle-safe silent provider auto-update pass.
    pub async fn silent_provider_tick(self: &Arc<Self>, hub: &Arc<Hub>, now_s: u64) {
        let enabled = silent_providers_on(&hub.setting(SETTING_SILENT_PROVIDERS).await.unwrap_or_default());
        if !enabled {
            return;
        }
        let last = *self.last_silent_providers.lock().unwrap();
        if !silent_due(now_s, last, silent_provider_interval_s()) {
            return;
        }
        let idle = Self::count_idle_state(hub, self.running.load(SeqCst)).await;
        if let Err(reason) = idle_gate(&idle) {
            self.record_silent_event(hub, None, None, reason).await;
            return;
        }
        *self.last_silent_providers.lock().unwrap() = now_s;
        let cancel = Arc::new(AtomicBool::new(false));
        let res = self
            .run_local_node(hub, None, false, true, cancel, |_| {})
            .await;

        let mut any_logged = false;
        for p in &res.providers {
            if matches!(p.state.as_str(), "updated" | "failed") {
                any_logged = true;
                self.record_silent_event(
                    hub,
                    Some(SilentLogEntry {
                        at: now_s,
                        scope: "provider".into(),
                        machine: res.name.clone(),
                        target: p.title.clone(),
                        old_version: p.old_version.clone(),
                        new_version: p.new_version.clone(),
                        outcome: p.state.clone(),
                        note: p.note.clone(),
                    }),
                    Some(now_s),
                    String::new(),
                )
                .await;
            }
        }
        if !any_logged {
            self.record_silent_event(hub, None, Some(now_s), String::new()).await;
        }

        // Propagate silent idle-safe provider updates to connected peers, poll completion, and record outcomes.
        if silent_peers_on(&hub.setting(SETTING_SILENT_PEERS).await.unwrap_or_default()) {
            for (link, name, _) in hub.far_machines() {
                if hub.mirrors().away_since(&link).is_some() {
                    continue;
                }
                let (code, body) = hub
                    .far_raw(
                        &link,
                        "fleet.node.update",
                        &json!({"includeApp": false, "silent": true}),
                    )
                    .await;
                let Ok(mut remote) = crate::settings::accounts_there::answer(&name, code, &body)
                    .and_then(|v| serde_json::from_value::<MachineUpdateItem>(v).map_err(|e| e.to_string()))
                else {
                    continue;
                };
                for _ in 0..30 {
                    if !matches!(remote.state.as_str(), "checking" | "updating") {
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    let (sc, sb) = hub.far_raw(&link, "fleet.node.status", &json!({})).await;
                    if let Ok(item) = crate::settings::accounts_there::answer(&name, sc, &sb)
                        .and_then(|v| serde_json::from_value::<MachineUpdateItem>(v).map_err(|e| e.to_string()))
                    {
                        remote = item;
                    } else {
                        break;
                    }
                }
                for p in &remote.providers {
                    if matches!(p.state.as_str(), "updated" | "failed") {
                        self.record_silent_event(
                            hub,
                            Some(SilentLogEntry {
                                at: now_s,
                                scope: "provider".into(),
                                machine: name.clone(),
                                target: p.title.clone(),
                                old_version: p.old_version.clone(),
                                new_version: p.new_version.clone(),
                                outcome: p.state.clone(),
                                note: p.note.clone(),
                            }),
                            Some(now_s),
                            String::new(),
                        )
                        .await;
                    }
                }
            }
        }
    }
}

/// Handles incoming owner-only `/far/rpc` calls (`fleet.node.info`, `fleet.node.update`, `fleet.node.status`, `fleet.node.cancel`).
pub async fn serve_peer(hub: &Arc<Hub>, method: &str, p: &Value) -> Value {
    let Some(fleet) = of(hub) else {
        return json!({"t": "reply", "ok": false, "error": "fleet updater is not running"});
    };
    match method {
        "fleet.node.info" => {
            let info = fleet.local_info(hub).await;
            json!({"t": "reply", "ok": true, "result": info})
        }
        "fleet.node.status" => {
            let cur = fleet.local_node.lock().unwrap().clone();
            let item = match cur {
                Some(i) => i,
                None => fleet.local_info(hub).await,
            };
            json!({"t": "reply", "ok": true, "result": item})
        }
        "fleet.node.cancel" => {
            fleet.local_cancel.store(true, SeqCst);
            let cur = fleet.local_node.lock().unwrap().clone();
            json!({"t": "reply", "ok": true, "result": cur})
        }
        "fleet.node.update" => {
            if fleet.local_node_running.swap(true, SeqCst) {
                let cur = fleet.local_node.lock().unwrap().clone();
                return json!({"t": "reply", "ok": true, "result": cur});
            }
            fleet.local_cancel.store(false, SeqCst);
            let include_app = p["includeApp"].as_bool().unwrap_or(true);
            let silent = p["silent"].as_bool().unwrap_or(false);
            let pfilter: Option<HashSet<String>> = p["providers"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .filter(|s: &HashSet<String>| !s.is_empty());

            let mut initial = fleet.local_info(hub).await;
            initial.state = "updating".into();
            *fleet.local_node.lock().unwrap() = Some(initial.clone());

            let f2 = fleet.clone();
            let h2 = hub.clone();
            let cancel = fleet.local_cancel.clone();
            tokio::spawn(async move {
                let f_cb = f2.clone();
                let final_item = f2
                    .run_local_node(&h2, pfilter, include_app, silent, cancel, move |cur| {
                        *f_cb.local_node.lock().unwrap() = Some(cur.clone());
                    })
                    .await;
                *f2.local_node.lock().unwrap() = Some(final_item);
                f2.local_node_running.store(false, SeqCst);
            });
            json!({"t": "reply", "ok": true, "result": initial})
        }
        _ => json!({"t": "reply", "ok": false, "error": "unknown fleet node method"}),
    }
}

pub struct FleetRpc(pub Arc<FleetUpdater>);
impl RpcHandler for FleetRpc {
    fn methods(&self) -> &'static [&'static str] {
        &["fleet.update.status", "fleet.update.start", "fleet.update.cancel", "fleet.update.settings"]
    }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            match method {
                "fleet.update.status" => {
                    let snap = self.0.snapshot(hub).await;
                    vec![json!({"t": "reply", "id": id, "ok": true, "result": snap})]
                }
                "fleet.update.start" => {
                    let retry_failed = p["retryFailed"].as_bool().unwrap_or(false);
                    let (snap, deduped) = if retry_failed {
                        let cur = self.0.state.lock().unwrap().clone();
                        let mut ms = Vec::new();
                        let mut per_m: std::collections::HashMap<String, Option<HashSet<String>>> =
                            std::collections::HashMap::new();
                        for m in &cur.machines {
                            let failed_ps: HashSet<String> = m
                                .providers
                                .iter()
                                .filter(|pr| pr.state == "failed")
                                .map(|pr| pr.id.clone())
                                .collect();
                            let needs_full = !m.online || m.app.state == "failed" || (m.state == "failed" && failed_ps.is_empty());
                            if needs_full || !failed_ps.is_empty() {
                                ms.push(m.id.clone());
                                per_m.insert(m.id.clone(), if needs_full { None } else { Some(failed_ps) });
                            }
                        }
                        self.0
                            .start_fleet_scoped(
                                hub,
                                if ms.is_empty() { None } else { Some(ms) },
                                None,
                                if per_m.is_empty() { None } else { Some(per_m) },
                            )
                            .await
                    } else {
                        let machines: Option<Vec<String>> = p["machines"]
                            .as_array()
                            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect());
                        let providers: Option<Vec<String>> = p["providers"]
                            .as_array()
                            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect());
                        self.0.start_fleet(hub, machines, providers).await
                    };
                    vec![json!({"t": "reply", "id": id, "ok": true, "result": {"state": snap, "deduped": deduped}})]
                }
                "fleet.update.cancel" => {
                    let snap = self.0.cancel_fleet(hub).await;
                    vec![json!({"t": "reply", "id": id, "ok": true, "result": snap})]
                }
                "fleet.update.settings" => {
                    let at = now_ms() / 1000;
                    let mut batch = Vec::new();
                    for (param, key) in [
                        ("app", SETTING_SILENT_APP),
                        ("providers", SETTING_SILENT_PROVIDERS),
                        ("peers", SETTING_SILENT_PEERS),
                    ] {
                        if let Some(b) = p[param].as_bool() {
                            batch.push(json!({"$": "SettingSet", "key": key, "value": if b { "on" } else { "off" }, "at": at}));
                        } else if let Some(s) = p[param].as_str() {
                            if !matches!(s, "on" | "off") {
                                return vec![json!({"t": "reply", "id": id, "ok": false, "error": format!("{key} must be on or off")})];
                            }
                            batch.push(json!({"$": "SettingSet", "key": key, "value": s, "at": at}));
                        }
                    }
                    if !batch.is_empty() {
                        if let Err(e) = hub.commit_many(&batch).await {
                            return vec![json!({"t": "reply", "id": id, "ok": false, "error": format!("{e:#}")})];
                        }
                        crate::net::settings_sync::push_now(hub.clone());
                    }
                    self.0.refresh_silent_status(hub).await;
                    let snap = self.0.snapshot(hub).await;
                    vec![json!({"t": "reply", "id": id, "ok": true, "result": snap})]
                }
                _ => vec![json!({"t": "reply", "id": id, "ok": false, "error": "unknown method"})],
            }
        })
    }
}

pub struct SilentTicker(pub Arc<FleetUpdater>);
impl Ticker for SilentTicker {
    fn every_s(&self) -> u64 { 60 }
    fn tick<'a>(&'a self, hub: &'a Arc<Hub>, now_s: u64) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let f = self.0.clone();
            let h = hub.clone();
            tokio::spawn(async move { f.silent_provider_tick(&h, now_s).await });
            vec![]
        })
    }
}

/// Registers the fleet update RPCs and silent background ticker on `hub`.
pub fn install(hub: &Arc<Hub>, updates: Arc<Updates>) -> Arc<FleetUpdater> {
    let f = Arc::new(FleetUpdater::new(updates));
    // Hydrate last_silent_providers from persisted silent-log.json so hub restarts don't immediately re-trigger.
    let persisted = FleetUpdater::load_silent_log(hub);
    if persisted.last_checked_at > 0 {
        *f.last_silent_providers.lock().unwrap() = persisted.last_checked_at;
    }
    registry().lock().unwrap().insert(hub.cfg.home.clone(), f.clone());
    hub.register_rpc(Arc::new(FleetRpc(f.clone())));
    hub.register_ticker(Arc::new(SilentTicker(f.clone())));
    let f2 = f.clone();
    let h2 = hub.clone();
    tokio::spawn(async move { f2.refresh_silent_status(&h2).await });
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, state: &str, new: &str) -> ProviderUpdateItem {
        ProviderUpdateItem { id: id.into(), title: "T".into(), state: state.into(), old_version: "0.100.0".into(), new_version: new.into(), note: vstr(new), retryable: false, page: String::new() }
    }
    #[test]
    fn an_agent_still_too_old_after_its_updater_is_never_up_to_date() {
        // F6: the same `min` as setup's ("update needed, Backplane needs 0.169.0 or newer")
        let min = agent_versions::of("codex").unwrap().min;
        let old = held_to_min(item("codex", "up_to_date", "0.100.0"));
        assert_eq!((old.state.as_str(), old.retryable), ("failed", true));
        assert_eq!(old.note, format!("v0.100.0 after its updater; Backplane needs v{min} or newer"));
        assert!(!old.page.is_empty(), "the CLI's page to update it by hand");
        assert_eq!(held_to_min(item("codex", "updated", "0.150.0")).state, "failed", "updated, but still below the minimum");
        let ok = held_to_min(item("codex", "up_to_date", min)); assert_eq!((ok.state.as_str(), ok.note.as_str()), ("up_to_date", vstr(min).as_str()));
        assert_eq!(held_to_min(item("codex", "updated", "9.0.0")).state, "updated");
        let manual = held_to_min(item("muse", "manual", "0.1.0")); assert_eq!(manual.state, "manual"); assert!(manual.note.contains("Backplane needs"), "{}", manual.note);
        // no version read, an agent the table does not know, a failure: as they were
        assert_eq!(held_to_min(item("codex", "up_to_date", "")).state, "up_to_date");
        assert_eq!(held_to_min(item("nope", "up_to_date", "0.1.0")).state, "up_to_date");
        assert_eq!(held_to_min(item("codex", "failed", "0.100.0")).note, "v0.100.0");
    }
    use crate::{hub::Cfg, presenter::Canned};

    async fn test_hub(name: &str) -> Arc<Hub> {
        let home = crate::plat::tmp::dir(name);
        Hub::start(
            Cfg {
                home: home.to_path_buf(),
                version: "0.16.4".into(),
                commit: "abc1234".into(),
                listen: "127.0.0.1:0".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(Canned { reply: json!({}) }),
        )
        .await
        .unwrap()
    }

    #[test]
    fn idle_gate_blocks_active_turns_and_open_dialogs() {
        assert!(idle_gate(&IdleCheck { active_turns: 0, open_asks: 0, fleet_running: false, copy_mode: false }).is_ok());
        let e1 = idle_gate(&IdleCheck { active_turns: 2, open_asks: 0, fleet_running: false, copy_mode: false }).unwrap_err();
        assert!(e1.contains("2 active turns"), "{e1}");
        let e2 = idle_gate(&IdleCheck { active_turns: 1, open_asks: 0, fleet_running: false, copy_mode: false }).unwrap_err();
        assert!(e2.contains("1 active turn"), "{e2}");
        let e3 = idle_gate(&IdleCheck { active_turns: 0, open_asks: 1, fleet_running: false, copy_mode: false }).unwrap_err();
        assert!(e3.contains("1 open dialog"), "{e3}");
        let e4 = idle_gate(&IdleCheck { active_turns: 0, open_asks: 0, fleet_running: true, copy_mode: false }).unwrap_err();
        assert!(e4.contains("already running"), "{e4}");
        let e5 = idle_gate(&IdleCheck { active_turns: 0, open_asks: 0, fleet_running: false, copy_mode: true }).unwrap_err();
        assert!(e5.contains("Copy mode"), "{e5}");
    }

    #[test]
    fn a_hub_updated_outside_backplane_names_no_package_manager() {
        for status in ["", r#"{"state":"package","current":"0.16.4"}"#, r#"{"state":""}"#] {
            let a = app_item_from_status("0.16.4", "stable", status, 0);
            assert_eq!((a.state.as_str(), a.retryable), ("package", false), "{status}");
            assert!(a.note.ends_with("· updated outside Backplane") && a.note.contains("0.16.4"), "{}", a.note);
            for pm in ["apt", "brew", "winget"] { assert!(!a.note.contains(pm), "{}", a.note); }
        }
    }

    #[test]
    fn silent_scheduler_due_handles_never_elapsed_and_clock_skew() {
        assert!(silent_due(100, 0, 3600));
        assert!(!silent_due(1000, 100, 3600));
        assert!(silent_due(3700, 100, 3600));
        assert!(silent_due(50, 100, 3600), "clock moved backwards");
    }

    #[test]
    fn summary_counts_mixed_fleet_states() {
        let machines = vec![
            MachineUpdateItem {
                id: "local".into(),
                name: "desktop".into(),
                is_local: true,
                online: true,
                state: "done".into(),
                app: AppUpdateItem { state: "up_to_date".into(), ..Default::default() },
                providers: vec![
                    ProviderUpdateItem { id: "claude".into(), state: "updated".into(), ..Default::default() },
                    ProviderUpdateItem { id: "codex".into(), state: "up_to_date".into(), ..Default::default() },
                ],
                ..Default::default()
            },
            MachineUpdateItem {
                id: "p1".into(),
                name: "mac-mini".into(),
                online: true,
                state: "failed".into(),
                app: AppUpdateItem { state: "waiting_idle".into(), ..Default::default() },
                providers: vec![
                    ProviderUpdateItem { id: "opencode".into(), state: "failed".into(), ..Default::default() },
                ],
                ..Default::default()
            },
            MachineUpdateItem {
                id: "p2".into(),
                name: "lab-box".into(),
                online: false,
                state: "offline".into(),
                ..Default::default()
            },
        ];
        let s = summarize(&machines);
        assert_eq!(s.total_machines, 3);
        assert_eq!(s.online_machines, 2);
        assert_eq!(s.offline_machines, 1);
        assert_eq!(s.updated, 1);
        assert_eq!(s.up_to_date, 2);
        assert_eq!(s.waiting_idle, 1);
        assert_eq!(s.failed, 1);
        assert_eq!(s.in_progress, 0);
    }

    #[test]
    fn silent_summary_formats_off_deferred_updated_and_clean() {
        let mut st = SilentStatus::default();
        assert!(format_silent_summary(&st, 1000).contains("are off"));
        st.app_enabled = true;
        assert!(format_silent_summary(&st, 1000).contains("first idle check"));
        st.deferred_reason = "Waiting for 1 active turn to finish".into();
        assert!(format_silent_summary(&st, 1000).contains("Deferred: Waiting for 1 active turn"));
        st.deferred_reason.clear();
        st.last_checked_at = 950;
        assert!(format_silent_summary(&st, 1000).contains("Everything up to date"));
        st.history.push(SilentLogEntry {
            at: 950,
            scope: "provider".into(),
            machine: "desktop".into(),
            target: "Claude Code".into(),
            old_version: "2.1.320".into(),
            new_version: "2.1.322".into(),
            outcome: "updated".into(),
            note: String::new(),
        });
        let line = format_silent_summary(&st, 1000);
        assert!(line.contains("Claude Code v2.1.320 → v2.1.322 on desktop"), "{line}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn provider_detection_and_real_upgrade_captures_version_delta_and_skips_uninstalled() {
        use std::os::unix::fs::PermissionsExt;
        let bin = crate::plat::tmp::dir("fleet-cli-bin");
        let ver_file = bin.join("claude.ver");
        fs::write(&ver_file, "2.1.320 (Claude Code)\n").unwrap();
        let claude = bin.join("claude");
        fs::write(
            &claude,
            format!(
                "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then cat '{}'; exit 0; fi\nif [ \"$1\" = \"update\" ]; then echo '2.1.322 (Claude Code)' > '{}'; echo 'Updated'; exit 0; fi\nexit 1\n",
                ver_file.display(),
                ver_file.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();

        let grok = bin.join("grok");
        fs::write(&grok, "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'grok 1.0.88'; exit 0; fi\nif [ \"$1\" = \"update\" ]; then echo 'Error: network timeout' >&2; exit 1; fi\n").unwrap();
        fs::set_permissions(&grok, fs::Permissions::from_mode(0o755)).unwrap();

        let cli = Cli::standin(&bin);
        let detected = detect_installed_providers(&cli).await;
        let ids: Vec<&str> = detected.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, vec!["claude", "grok"], "only installed providers detected; uninstalled skipped");

        let tools = crate::plat::tmp::dir("fleet-tools");
        let cancel = AtomicBool::new(false);
        let r_claude = upgrade_provider(&detected[0], &cli, &tools, "linux", "x64", &cancel).await;
        assert_eq!(r_claude.state, "updated", "{r_claude:?}");
        assert_eq!(r_claude.old_version, "2.1.320");
        assert_eq!(r_claude.new_version, "2.1.322");
        assert!(r_claude.note.contains("v2.1.320 → v2.1.322"), "{r_claude:?}");

        let r_grok = upgrade_provider(&detected[1], &cli, &tools, "linux", "x64", &cancel).await;
        assert_eq!(r_grok.state, "failed", "{r_grok:?}");
        assert!(r_grok.retryable);
        assert!(r_grok.note.contains("network timeout"), "{r_grok:?}");
    }

    #[tokio::test]
    async fn concurrent_start_deduplicates_and_settings_rpc_persists() {
        let hub = test_hub("fleet-dedup").await;
        let updates = Arc::new(Updates::default());
        updates.start(&hub).await;
        let fleet = install(&hub, updates);
        let rpc = FleetRpc(fleet.clone());
        let caller = Caller { gen: "1".into(), client: 1 };

        let s_res = rpc
            .call(&hub, &caller, &json!(1), "fleet.update.settings", &json!({"app": false, "providers": true, "peers": true}))
            .await
            .remove(0);
        assert_eq!(s_res["ok"], true, "{s_res}");
        assert_eq!(hub.setting(SETTING_SILENT_APP).await.as_deref(), Some("off"));
        assert_eq!(hub.setting(SETTING_SILENT_PROVIDERS).await.as_deref(), Some("on"));
        assert_eq!(hub.setting(SETTING_SILENT_PEERS).await.as_deref(), Some("on"));

        // Hold `running` true to deterministically verify concurrent trigger deduplication.
        fleet.running.store(true, SeqCst);
        let r2 = rpc.call(&hub, &caller, &json!(2), "fleet.update.start", &json!({})).await.remove(0);
        assert_eq!(r2["ok"], true);
        assert_eq!(r2["result"]["deduped"], true);
        fleet.running.store(false, SeqCst);
    }

    #[tokio::test]
    async fn silent_provider_tick_defers_when_turn_is_running() {
        let hub = test_hub("fleet-silent-defer").await;
        let updates = Arc::new(Updates::default());
        let fleet = install(&hub, updates);
        hub.commit(&json!({"$": "SettingSet", "key": SETTING_SILENT_PROVIDERS, "value": "on", "at": 1}))
            .await
            .unwrap();
        // Simulate an active turn in the hub state
        hub.commit(&json!({"$": "ThreadCreated", "id": "t1", "project": "p1", "title": "work", "at": 1}))
            .await
            .unwrap();
        hub.commit(&json!({"$": "TurnChanged", "thread": "t1", "state": "running", "at": 2}))
            .await
            .unwrap();

        fleet.silent_provider_tick(&hub, 10_000).await;
        let snap = fleet.snapshot(&hub).await;
        assert!(snap.silent.deferred_reason.contains("1 active turn"), "{:?}", snap.silent);
        assert_eq!(*fleet.last_silent_providers.lock().unwrap(), 0, "must not mark checked when deferred");
    }

    #[tokio::test]
    async fn silent_log_hydrates_last_checked_across_restart_and_scoped_retry_merges_in_place() {
        let hub = test_hub("fleet-hydrate-merge").await;
        let u1 = Arc::new(Updates::default());
        let f1 = install(&hub, u1);
        f1.record_silent_event(&hub, None, Some(50_000), String::new()).await;

        // Re-installing (simulating hub restart) hydrates last_silent_providers from silent-log.json.
        let u2 = Arc::new(Updates::default());
        let f2 = install(&hub, u2);
        assert_eq!(*f2.last_silent_providers.lock().unwrap(), 50_000);

        // Seed a 3-machine matrix (local + online peer + offline peer) and verify scoped retry merges in place.
        {
            let mut g = f2.state.lock().unwrap();
            g.machines = vec![
                MachineUpdateItem {
                    id: "local".into(),
                    name: "desktop".into(),
                    is_local: true,
                    online: true,
                    state: "failed".into(),
                    app: AppUpdateItem { state: "package".into(), note: "v0.16.4 · managed by your system package".into(), ..Default::default() },
                    providers: vec![
                        ProviderUpdateItem { id: "claude".into(), title: "Claude Code".into(), state: "updated".into(), note: "v2.1.320 → v2.1.322".into(), ..Default::default() },
                        ProviderUpdateItem { id: "grok".into(), title: "Grok CLI".into(), state: "failed".into(), note: "timeout".into(), retryable: true, ..Default::default() },
                    ],
                    ..Default::default()
                },
                MachineUpdateItem {
                    id: "peer-online".into(),
                    name: "mac-mini".into(),
                    online: true,
                    state: "updated".into(),
                    ..Default::default()
                },
                MachineUpdateItem {
                    id: "peer-offline".into(),
                    name: "lab-win01".into(),
                    online: false,
                    state: "offline".into(),
                    note: "Offline — skipped".into(),
                    ..Default::default()
                },
            ];
        }
        // Merge a single retried provider on local: peer-online, peer-offline, and claude must all remain intact!
        let mut pf = HashSet::new();
        pf.insert("grok".to_string());
        f2.merge_machine_sync(
            "local",
            MachineUpdateItem {
                id: "local".into(),
                providers: vec![ProviderUpdateItem {
                    id: "grok".into(),
                    title: "Grok CLI".into(),
                    state: "updated".into(),
                    note: "v1.0.88 → v1.0.89".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            Some(&pf),
        );
        let snap = f2.snapshot(&hub).await;
        assert_eq!(snap.machines.len(), 3, "other machines must remain in place");
        let local = snap.machines.iter().find(|m| m.id == "local").unwrap();
        assert_eq!(local.state, "updated", "local transitions from failed to updated once retried provider succeeds");
        assert_eq!(local.providers.len(), 2, "untouched claude provider preserved");
        assert_eq!(local.providers.iter().find(|p| p.id == "claude").unwrap().state, "updated");
        assert_eq!(local.providers.iter().find(|p| p.id == "grok").unwrap().state, "updated");
    }

    #[tokio::test]
    async fn serve_peer_update_starts_in_updating_state_and_polls_to_completion() {
        let hub = test_hub("fleet-peer-serve").await;
        let updates = Arc::new(Updates::default());
        updates.start(&hub).await;
        let _fleet = install(&hub, updates);

        // `fleet.node.update` must return state "updating" (not "idle") so remote coordinators poll until done.
        let r = serve_peer(&hub, "fleet.node.update", &json!({"includeApp": false, "providers": ["nonexistent"], "silent": false})).await;
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["result"]["state"], "updating", "initial peer reply must be updating so poll loop does not exit on iteration 0");

        // Poll `fleet.node.status` until the background local_node task finishes.
        let mut final_state = String::new();
        for _ in 0..40 {
            let st = serve_peer(&hub, "fleet.node.status", &json!({})).await;
            final_state = st["result"]["state"].as_str().unwrap_or("").to_string();
            if !matches!(final_state.as_str(), "checking" | "updating") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(final_state, "done", "peer node must transition cleanly to done");
    }

    #[tokio::test]
    async fn start_fleet_includes_offline_paired_peer_in_snapshot_and_summary() {
        let hub = test_hub("fleet-offline-peer").await;
        let updates = Arc::new(Updates::default());
        updates.start(&hub).await;
        let fleet = install(&hub, updates);

        // Seed an offline paired peer via info["machines"] (simulating Peering::page_data()).
        hub.set_info(
            "machines",
            &json!({
                "linked": [
                    {"id": "peer-win01", "name": "lab-win01", "state": "paired", "away": true}
                ]
            })
            .to_string(),
        )
        .await;

        let (snap, _) = fleet
            .start_fleet(&hub, None, Some(vec!["nonexistent".into()]))
            .await;
        assert_eq!(snap.summary.offline_machines, 1, "offline paired peer must be counted in summary");
        let off = snap.machines.iter().find(|m| m.id == "peer-win01").expect("lab-win01 present");
        assert_eq!(off.name, "lab-win01");
        assert!(!off.online);
        assert_eq!(off.state, "offline");
        assert!(off.note.contains("Offline"));
    }

    #[test]
    fn unsupported_remote_update_detection_and_cloud_hub_guidance() {
        assert!(is_unsupported_remote_update(501, "not implemented"));
        assert!(is_unsupported_remote_update(403, "not something this machine shares"));
        assert!(is_unsupported_remote_update(200, r#"{"ok":false,"error":"not something this machine does"}"#));
        assert!(!is_unsupported_remote_update(401, "bad signature"));
        assert!(!is_unsupported_remote_update(403, "not yours"));

        let cloud_note = unsupported_remote_update_note("bot-home", "cloud");
        assert!(cloud_note.contains("predates remote self-update"));
        assert!(cloud_note.contains("host/AWS control plane"));
        let desk_note = unsupported_remote_update_note("lab-box", "computer");
        assert!(desk_note.contains("lab-box"));

        let pkg_note = cloud_package_update_note("0.16.6");
        assert!(pkg_note.contains("v0.16.6"));
        assert!(pkg_note.contains("image-managed"));
        assert!(!pkg_note.contains("apt upgrade"));

        let restarting = MachineUpdateItem {
            id: "L1".into(),
            name: "cloud-vm".into(),
            online: true,
            state: "updating".into(),
            app: AppUpdateItem { state: "restarting".into(), ..Default::default() },
            ..Default::default()
        };
        let sum = summarize(&[restarting]);
        assert_eq!(sum.in_progress, 1, "restarting peer must count as in_progress");
    }
}
