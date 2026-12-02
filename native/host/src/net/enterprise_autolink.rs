//! Local-only, flag-gated zero-friction desktop hub auto-link to Backplane Enterprise.
//!
//! Double-guarded by Cargo feature `enterprise-autolink` (off by default in release and nightly)
//! AND runtime environment variable `BACKPLANE_ENTERPRISE_AUTOLINK=1` (also refused on copy hubs).
//!
//! When active and signed in (`<home>/secrets/enterprise.json`), the hub supervises
//! `backplane cloud link --json`, mirrors its NDJSON lifecycle events into
//! `hub.info["enterprise"]["autolink"]` and `enterprise` RPC `status_view()["autolink"]`,
//! and cleanly unlinks via `backplane cloud unlink` before credentials are removed on sign-out.
//!
//! Security invariants:
//! - Never places bearer tokens, enrollment tokens, or device key material in argv, logs,
//!   `hub.info`, settings, or WebSocket frames.
//! - Does not bypass or weaken hub peer authentication: requests arriving through the relay
//!   keep the hub's normal HMAC/pairing checks.

use crate::hub::Hub;
use crate::net::enterprise_hub::Shared;
use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;
#[cfg(feature = "enterprise-autolink")]
use crate::copy;
#[cfg(feature = "enterprise-autolink")]
use crate::hub::now_ms;
#[cfg(feature = "enterprise-autolink")]
use crate::net::enterprise_hub;
#[cfg(feature = "enterprise-autolink")]
use crate::plat::fs::{DirBuilderExt, OpenOptionsExt};
#[cfg(feature = "enterprise-autolink")]
use crate::plat::hub::hostname;
#[cfg(feature = "enterprise-autolink")]
use crate::proc::{tokio_cmd, Kind};
#[cfg(feature = "enterprise-autolink")]
use serde_json::json;
#[cfg(feature = "enterprise-autolink")]
use std::io::Write;
#[cfg(feature = "enterprise-autolink")]
use std::path::{Path, PathBuf};
#[cfg(feature = "enterprise-autolink")]
use std::time::Duration;
#[cfg(feature = "enterprise-autolink")]
use tokio::io::{AsyncBufReadExt, BufReader};
#[cfg(feature = "enterprise-autolink")]
use tokio::net::TcpListener;
#[cfg(feature = "enterprise-autolink")]
use tokio::sync::oneshot;

/// Compiled binary mark verified by `scripts/enterprise-autolink-gate.sh`.
/// Present ONLY when built with `--features enterprise-autolink`.
#[cfg(feature = "enterprise-autolink")] pub const AUTOLINK_MARK: &str = "backplane-enterprise-autolink-enabled";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutolinkSnapshot {
    pub enabled: bool,
    pub state: String,
    pub machine_id: String,
    pub machine_name: String,
    pub cert_expires_at: String,
    pub reason: String,
    pub updated_at: u64,
}

impl Default for AutolinkSnapshot {
    fn default() -> Self {
        Self {
            enabled: true,
            state: "idle".into(),
            machine_id: String::new(),
            machine_name: String::new(),
            cert_expires_at: String::new(),
            reason: String::new(),
            updated_at: 0,
        }
    }
}

#[derive(Default)]
pub(crate) struct AutolinkState {
    pub snapshot: AutolinkSnapshot,
    #[cfg(feature = "enterprise-autolink")]
    pub gen: u64,
    #[cfg(feature = "enterprise-autolink")]
    pub active_url: String,
    #[cfg(feature = "enterprise-autolink")]
    pub running: bool,
    #[cfg(feature = "enterprise-autolink")]
    pub stop_tx: Option<oneshot::Sender<oneshot::Sender<()>>>,
    #[cfg(all(test, feature = "enterprise-autolink"))]
    pub test_relay_bin: Option<String>,
    #[cfg(all(test, feature = "enterprise-autolink"))]
    pub test_enabled: Option<bool>,
}

/// Pure flag evaluator: true ONLY when compiled with `enterprise-autolink`, not in copy mode,
/// and `BACKPLANE_ENTERPRISE_AUTOLINK` is truthy (`1`, `true`, `yes`).
#[cfg(feature = "enterprise-autolink")]
fn enabled_with(copy_on: bool, env_val: Option<&str>) -> bool {
    let _ = std::hint::black_box(AUTOLINK_MARK);
    if copy_on {
        return false;
    }
    env_val.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

/// True ONLY when compiled with feature `enterprise-autolink`, not in copy mode,
/// and `BACKPLANE_ENTERPRISE_AUTOLINK` is set to a truthy value (`1`, `true`, `yes`).
pub fn enabled() -> bool {
    #[cfg(feature = "enterprise-autolink")]
    {
        enabled_with(
            copy::on(),
            std::env::var("BACKPLANE_ENTERPRISE_AUTOLINK").ok().as_deref(),
        )
    }
    #[cfg(not(feature = "enterprise-autolink"))]
    {
        false
    }
}

/// True when auto-link is enabled for this `Shared` instance (honors `test_enabled` override in unit tests).
pub(crate) fn enabled_for(sh: &Arc<Shared>) -> bool {
    #[cfg(all(test, feature = "enterprise-autolink"))]
    if let Some(v) = sh.with_autolink(|al| al.test_enabled) {
        return v && !copy::on();
    }
    let _ = sh;
    enabled()
}

/// Returns the sanitized `autolink` JSON object ONLY when enabled; `None` otherwise
/// so callers omit the `"autolink"` key completely when the feature flag is off.
pub(crate) fn view_value(st: &AutolinkState) -> Option<Value> {
    #[cfg(all(test, feature = "enterprise-autolink"))]
    let on = match st.test_enabled {
        Some(v) => v && !copy::on(),
        None => enabled(),
    };
    #[cfg(not(all(test, feature = "enterprise-autolink")))]
    let on = enabled();

    if !on {
        return None;
    }
    #[cfg(feature = "enterprise-autolink")]
    {
        serde_json::to_value(&st.snapshot).ok()
    }
    #[cfg(not(feature = "enterprise-autolink"))]
    {
        let _ = st;
        None
    }
}

#[cfg(feature = "enterprise-autolink")]
pub fn state_dir(home: &Path) -> PathBuf {
    home.join("secrets").join("enterprise-autolink")
}

#[cfg(feature = "enterprise-autolink")]
fn unlinked_marker(home: &Path) -> PathBuf {
    state_dir(home).join("unlinked")
}

#[cfg(feature = "enterprise-autolink")]
fn write_unlinked_marker(home: &Path, kind: &str) {
    let sdir = state_dir(home);
    if !sdir.exists() {
        let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&sdir);
    }
    let marker_val = if kind == "unlinked_by_admin" {
        "unlinked_by_admin"
    } else {
        "unlinked"
    };
    let path = unlinked_marker(home);
    let tmp = sdir.join(".unlinked.tmp");
    let ok = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(marker_val.as_bytes())?;
            f.write_all(b"\n")?;
            f.sync_all()
        });
    if ok.is_ok() {
        let _ = crate::plat::fs::rename(&tmp, &path);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

#[cfg(feature = "enterprise-autolink")]
fn read_unlinked_marker(home: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(unlinked_marker(home)).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        Some("unlinked".to_string())
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(feature = "enterprise-autolink")]
fn clear_unlinked_marker(home: &Path) {
    let _ = std::fs::remove_file(unlinked_marker(home));
}

#[cfg(feature = "enterprise-autolink")]
fn sanitized_machine_name() -> String {
    let raw = hostname();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Desktop hub".to_string();
    }
    if trimmed.to_ascii_lowercase().contains("boat") {
        return "Desktop hub".to_string();
    }
    trimmed.to_string()
}

#[cfg(feature = "enterprise-autolink")]
fn relay_url_override() -> Option<String> {
    std::env::var("BP_ENT_RELAY_URL")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

#[cfg(feature = "enterprise-autolink")]
fn cloud_cli_for(sh: &Arc<Shared>) -> enterprise_hub::CloudCli {
    #[cfg(test)]
    if let Some(p) = sh.with_autolink(|al| al.test_relay_bin.clone()) {
        return enterprise_hub::CloudCli::legacy(p);
    }
    let _ = sh;
    enterprise_hub::resolve_cloud_cli_pub()
}

#[cfg(feature = "enterprise-autolink")]
async fn allocate_ephemeral_loopback() -> String {
    if let Ok(l) = TcpListener::bind("127.0.0.1:0").await {
        if let Ok(addr) = l.local_addr() {
            return addr.to_string();
        }
    }
    "127.0.0.1:0".to_string()
}

#[cfg(feature = "enterprise-autolink")]
fn apply_stdout_event(st: &mut AutolinkState, v: &Value) -> bool {
    let Some(ev) = v["event"].as_str() else {
        return false;
    };
    let s = |k: &str| v[k].as_str().map(str::trim).unwrap_or("");
    let machine_id = s("machineId");
    let machine_name = s("machineName");
    let cert_expires = s("certExpiresAt");
    let reason = enterprise_hub::redact_text(s("reason"));
    let message = enterprise_hub::redact_text(s("message"));

    if !machine_id.is_empty() {
        st.snapshot.machine_id = machine_id.to_string();
    }
    if !machine_name.is_empty() && !machine_name.to_ascii_lowercase().contains("boat") {
        st.snapshot.machine_name = machine_name.to_string();
    }
    if !cert_expires.is_empty() {
        st.snapshot.cert_expires_at = cert_expires.to_string();
    }

    match ev {
        "linking" => {
            if st.snapshot.state != "connected" {
                st.snapshot.state = "linking".into();
            }
            st.snapshot.reason.clear();
        }
        "linked" => {
            if st.snapshot.state != "connected" {
                st.snapshot.state = "linking".into();
            }
            st.snapshot.reason.clear();
        }
        "renewed" => {}
        "connected" => {
            st.snapshot.state = "connected".into();
            st.snapshot.reason.clear();
        }
        "disconnected" => {
            st.snapshot.state = "reconnecting".into();
            if !reason.is_empty() {
                st.snapshot.reason = reason;
            }
        }
        "error" => {
            st.snapshot.state = "reconnecting".into();
            st.snapshot.reason = if !message.is_empty() {
                message
            } else if !reason.is_empty() {
                reason
            } else {
                "Temporary link error; retrying.".into()
            };
        }
        "stopped" => {
            let detail = if !message.is_empty() {
                message
            } else {
                reason.clone()
            };
            match s("reason") {
                "auth_expired" => {
                    st.snapshot.state = "auth_expired".into();
                    st.snapshot.reason = if detail.is_empty() {
                        "Enterprise sign-in expired or revoked. Sign in again.".into()
                    } else {
                        detail
                    };
                }
                "disabled_on_server" => {
                    st.snapshot.state = "disabled_on_server".into();
                    st.snapshot.reason = if detail.is_empty() {
                        "Desktop auto-link is not enabled on this Enterprise server.".into()
                    } else {
                        detail
                    };
                }
                "signed_out" => {
                    st.snapshot.state = "idle".into();
                    st.snapshot.machine_id.clear();
                    st.snapshot.cert_expires_at.clear();
                    st.snapshot.reason.clear();
                }
                "unlinked" => {
                    st.snapshot.state = "unlinked".into();
                    st.snapshot.machine_id.clear();
                    st.snapshot.cert_expires_at.clear();
                    st.snapshot.reason = if detail.is_empty() {
                        "Unlinked from Backplane Enterprise.".into()
                    } else {
                        detail
                    };
                }
                "unlinked_by_admin" => {
                    st.snapshot.state = "unlinked_by_admin".into();
                    st.snapshot.machine_id.clear();
                    st.snapshot.cert_expires_at.clear();
                    st.snapshot.reason = if detail.is_empty() {
                        "Unlinked by your organization admin.".into()
                    } else {
                        detail
                    };
                }
                _ => {
                    st.snapshot.state = "error".into();
                    st.snapshot.reason = if detail.is_empty() {
                        "Desktop auto-link stopped.".into()
                    } else {
                        detail
                    };
                }
            }
        }
        _ => return false,
    }
    st.snapshot.updated_at = now_ms();
    true
}

#[cfg(feature = "enterprise-autolink")]
fn backoff_durations() -> &'static [Duration] {
    #[cfg(test)]
    {
        const TEST_BACKOFFS: &[Duration] = &[
            Duration::from_millis(50),
            Duration::from_millis(100),
            Duration::from_millis(150),
            Duration::from_millis(200),
        ];
        TEST_BACKOFFS
    }
    #[cfg(not(test))]
    {
        const PROD_BACKOFFS: &[Duration] = &[
            Duration::from_secs(2),
            Duration::from_secs(4),
            Duration::from_secs(8),
            Duration::from_secs(15),
            Duration::from_secs(30),
        ];
        PROD_BACKOFFS
    }
}

/// Stop any running desktop-link supervisor and increment generation so stale tasks cannot mutate state.
pub fn stop(sh: &Arc<Shared>) {
    #[cfg(feature = "enterprise-autolink")]
    {
        let stop_tx = sh.with_autolink(|al| {
            al.gen = al.gen.saturating_add(1);
            al.running = false;
            al.active_url.clear();
            al.stop_tx.take()
        });
        if let Some(tx) = stop_tx {
            let (ack_tx, _ack_rx) = oneshot::channel();
            let _ = tx.send(ack_tx);
        }
    }
    #[cfg(not(feature = "enterprise-autolink"))]
    {
        let _ = sh;
    }
}

#[cfg(feature = "enterprise-autolink")]
async fn stop_and_wait(sh: &Arc<Shared>) {
    let stop_tx = sh.with_autolink(|al| {
        al.gen = al.gen.saturating_add(1);
        al.running = false;
        al.active_url.clear();
        al.stop_tx.take()
    });
    if let Some(tx) = stop_tx {
        let (ack_tx, ack_rx) = oneshot::channel();
        if tx.send(ack_tx).is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(2), ack_rx).await;
        }
    }
}

/// Ensure the supervised `backplane cloud link` task is running when flag-enabled and signed in.
pub async fn ensure_started(hub: &Arc<Hub>, sh: &Arc<Shared>) {
    #[cfg(feature = "enterprise-autolink")]
    {
        start_inner(hub, sh, false, false).await;
    }
    #[cfg(not(feature = "enterprise-autolink"))]
    {
        let _ = (hub, sh);
    }
}

/// Force a fresh link attempt (used by explicit `enterprise-autolink-reconnect` / `autolink_reconnect`).
pub async fn reconnect(hub: &Arc<Hub>, sh: &Arc<Shared>) -> Result<(), String> {
    #[cfg(feature = "enterprise-autolink")]
    {
        if !enabled_for(sh) {
            return Err("Desktop auto-link is disabled.".into());
        }
        if copy::on() {
            return Err(copy::refusal("enterprise"));
        }
        if enterprise_hub::read_credentials_pub(&hub.cfg.home)?.is_none() {
            return Err("Sign in to Backplane Enterprise first.".into());
        }
        start_inner(hub, sh, true, true).await;
        Ok(())
    }
    #[cfg(not(feature = "enterprise-autolink"))]
    {
        let _ = (hub, sh);
        Err("Desktop auto-link is disabled.".into())
    }
}

#[cfg(feature = "enterprise-autolink")]
async fn start_inner(hub: &Arc<Hub>, sh: &Arc<Shared>, force_restart: bool, relink: bool) {
    if !enabled_for(sh) || copy::on() {
        return;
    }
    let Ok(Some((url, _))) = enterprise_hub::read_credentials_pub(&hub.cfg.home) else {
        return;
    };

    if !force_restart {
        if let Some(marker) = read_unlinked_marker(&hub.cfg.home) {
            let prev_stop = sh.with_autolink(|al| {
                let prev = al.stop_tx.take();
                al.gen = al.gen.saturating_add(1);
                al.running = false;
                al.active_url.clear();
                al.snapshot.enabled = true;
                if marker == "unlinked_by_admin" {
                    al.snapshot.state = "unlinked_by_admin".into();
                    al.snapshot.reason = "Unlinked by your organization admin.".into();
                } else {
                    al.snapshot.state = "unlinked".into();
                    al.snapshot.reason = "Unlinked from Backplane Enterprise.".into();
                }
                if al.snapshot.machine_name.is_empty() {
                    al.snapshot.machine_name = sanitized_machine_name();
                }
                al.snapshot.machine_id.clear();
                al.snapshot.cert_expires_at.clear();
                al.snapshot.updated_at = now_ms();
                prev
            });
            if let Some(tx) = prev_stop {
                let (ack_tx, _ack_rx) = oneshot::channel();
                let _ = tx.send(ack_tx);
            }
            sh.publish(hub).await;
            hub.push_all(&json!({"t": "enterprise"}));
            return;
        }
    }

    let already_running = sh.with_autolink(|al| {
        !force_restart && al.running && al.active_url == url && !matches!(al.snapshot.state.as_str(), "unlinked" | "unlinked_by_admin")
    });
    if already_running {
        return;
    }

    if relink {
        clear_unlinked_marker(&hub.cfg.home);
    }

    let (my_gen, prev_stop, mut stop_rx) = {
        let (tx, rx) = oneshot::channel();
        let (gen_id, prev) = sh.with_autolink(|al| {
            let prev = al.stop_tx.take();
            al.gen = al.gen.saturating_add(1);
            al.running = true;
            al.active_url = url.clone();
            al.stop_tx = Some(tx);
            al.snapshot.enabled = true;
            al.snapshot.state = "linking".into();
            if al.snapshot.machine_name.is_empty() {
                al.snapshot.machine_name = sanitized_machine_name();
            }
            al.snapshot.reason.clear();
            al.snapshot.updated_at = now_ms();
            (al.gen, prev)
        });
        (gen_id, prev, rx)
    };
    if let Some(prev) = prev_stop {
        let (ack_tx, _ack_rx) = oneshot::channel();
        let _ = prev.send(ack_tx);
    }

    sh.publish(hub).await;
    hub.push_all(&json!({"t": "enterprise"}));

    let hub_bg = hub.clone();
    let sh_bg = sh.clone();
    tokio::spawn(async move {
        eprintln!("backplane-hub: {AUTOLINK_MARK}: desktop auto-link supervisor active");
        let backoffs = backoff_durations();
        let mut attempt: usize = 0;

        loop {
            if !enabled_for(&sh_bg) || copy::on() {
                let updated = sh_bg.with_autolink(|al| {
                    if al.gen != my_gen {
                        return false;
                    }
                    al.running = false;
                    al.stop_tx = None;
                    al.snapshot.state = "idle".into();
                    al.snapshot.reason.clear();
                    al.snapshot.updated_at = now_ms();
                    true
                });
                if updated {
                    sh_bg.publish(&hub_bg).await;
                    hub_bg.push_all(&json!({"t": "enterprise"}));
                }
                return;
            }

            let Ok(Some((cur_url, _))) = enterprise_hub::read_credentials_pub(&hub_bg.cfg.home) else {
                let updated = sh_bg.with_autolink(|al| {
                    if al.gen != my_gen {
                        return false;
                    }
                    al.running = false;
                    al.stop_tx = None;
                    al.snapshot.state = "idle".into();
                    al.snapshot.machine_id.clear();
                    al.snapshot.cert_expires_at.clear();
                    al.snapshot.reason.clear();
                    al.snapshot.updated_at = now_ms();
                    true
                });
                if updated {
                    sh_bg.publish(&hub_bg).await;
                    hub_bg.push_all(&json!({"t": "enterprise"}));
                }
                return;
            };

            let cli = cloud_cli_for(&sh_bg);
            let token_file = enterprise_hub::secret_path_pub(&hub_bg.cfg.home);
            let sdir = state_dir(&hub_bg.cfg.home);
            let local_hub = enterprise_hub::hub_local_url_pub(&hub_bg);
            let peer_listen = allocate_ephemeral_loopback().await;
            let machine_name = sanitized_machine_name();

            let mut cmd = tokio_cmd(Kind::Net, &cli.bin);
            cmd.args(cli.head(enterprise_hub::CloudCmd::Link));
            cmd.args([
                "--api-url",
                &cur_url,
                "--token-file",
                &token_file.to_string_lossy(),
                "--state-dir",
                &sdir.to_string_lossy(),
                "--name",
                &machine_name,
                "--local-hub",
                &local_hub,
                "--peer-listen",
                &peer_listen,
            ]);
            if let Some(ca) = enterprise_hub::extra_ca_cert_path_pub() {
                cmd.args(["--ca-cert", &ca]);
            }
            if let Some(rurl) = relay_url_override() {
                cmd.args(["--relay-url", &rurl]);
            }
            if relink && attempt == 0 {
                cmd.arg("--relink");
            }
            cmd.stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            crate::plat::proc::agent_group(&mut cmd);

            let mut child = match cmd.spawn() {
                Ok(c) => {
                    if let Some(pid) = c.id() {
                        crate::plat::proc::adopt(pid, true);
                    }
                    c
                }
                Err(e) => {
                    let msg = enterprise_hub::redact_text(&format!("Could not start desktop link helper ({e})"));
                    let keep = sh_bg.with_autolink(|al| {
                        if al.gen != my_gen {
                            return false;
                        }
                        al.snapshot.state = "reconnecting".into();
                        al.snapshot.reason = msg;
                        al.snapshot.updated_at = now_ms();
                        true
                    });
                    if !keep {
                        return;
                    }
                    sh_bg.publish(&hub_bg).await;
                    hub_bg.push_all(&json!({"t": "enterprise"}));
                    let delay = backoffs[attempt.min(backoffs.len() - 1)];
                    attempt = attempt.saturating_add(1);
                    tokio::select! {
                        ack = &mut stop_rx => {
                            if let Ok(ack_tx) = ack {
                                let _ = ack_tx.send(());
                            }
                            return;
                        }
                        _ = tokio::time::sleep(delay) => continue,
                    }
                }
            };

            let stdout = child.stdout.take();
            let mut lines = stdout.map(|s| BufReader::new(s).lines());
            let mut stdout_done = lines.is_none();
            let mut stopped_by_caller = false;
            let mut saw_terminal_event = false;
            let mut unlinked_kind: Option<String> = None;

            let exit_status = loop {
                tokio::select! {
                    ack = &mut stop_rx => {
                        stopped_by_caller = true;
                        let _ = child.kill().await;
                        let _ = child.wait().await;
                        if let Ok(ack_tx) = ack {
                            let _ = ack_tx.send(());
                        }
                        break None;
                    }
                    line_res = async {
                        match lines.as_mut() {
                            Some(l) => l.next_line().await,
                            None => std::future::pending().await,
                        }
                    }, if !stdout_done => {
                        match line_res {
                            Ok(Some(line)) => {
                                let trimmed = line.trim();
                                if trimmed.is_empty() {
                                    continue;
                                }
                                if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                                    if v["event"].as_str() == Some("connected") {
                                        attempt = 0;
                                    }
                                    if v["event"].as_str() == Some("stopped") {
                                        saw_terminal_event = true;
                                        if let Some(r) = v["reason"].as_str() {
                                            if matches!(r, "unlinked" | "unlinked_by_admin") {
                                                unlinked_kind = Some(r.to_string());
                                            }
                                        }
                                    }
                                    let changed = sh_bg.with_autolink(|al| {
                                        if al.gen != my_gen {
                                            return false;
                                        }
                                        apply_stdout_event(al, &v)
                                    });
                                    if changed {
                                        sh_bg.publish(&hub_bg).await;
                                        hub_bg.push_all(&json!({"t": "enterprise"}));
                                    }
                                }
                            }
                            Ok(None) | Err(_) => {
                                stdout_done = true;
                            }
                        }
                    }
                    st = child.wait() => {
                        break Some(st);
                    }
                }
            };

            if stopped_by_caller {
                return;
            }

            if let Some(ref mut l) = lines {
                if !stdout_done {
                    while let Ok(Some(line)) = l.next_line().await {
                        let trimmed = line.trim();
                        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                            if v["event"].as_str() == Some("stopped") {
                                saw_terminal_event = true;
                                if let Some(r) = v["reason"].as_str() {
                                    if matches!(r, "unlinked" | "unlinked_by_admin") {
                                        unlinked_kind = Some(r.to_string());
                                    }
                                }
                            }
                            let changed = sh_bg.with_autolink(|al| {
                                if al.gen != my_gen {
                                    return false;
                                }
                                apply_stdout_event(al, &v)
                            });
                            if changed {
                                sh_bg.publish(&hub_bg).await;
                                hub_bg.push_all(&json!({"t": "enterprise"}));
                            }
                        }
                    }
                }
            }

            let code = exit_status
                .and_then(|r| r.ok())
                .and_then(|s| s.code());

            // Terminal exit codes from `backplane cloud link`: stop cleanly with zero retry storm.
            if matches!(code, Some(3 | 4 | 5 | 6 | 7)) || saw_terminal_event {
                if unlinked_kind.is_some() || code == Some(7) {
                    write_unlinked_marker(
                        &hub_bg.cfg.home,
                        unlinked_kind.as_deref().unwrap_or("unlinked"),
                    );
                }
                let updated = sh_bg.with_autolink(|al| {
                    if al.gen != my_gen {
                        return false;
                    }
                    al.running = false;
                    al.stop_tx = None;
                    if !saw_terminal_event {
                        match code {
                            Some(3) => {
                                al.snapshot.state = "auth_expired".into();
                                al.snapshot.reason = "Enterprise sign-in expired or revoked. Sign in again.".into();
                            }
                            Some(4) => {
                                al.snapshot.state = "disabled_on_server".into();
                                al.snapshot.reason = "Desktop auto-link is not enabled on this Enterprise server.".into();
                            }
                            Some(5) => {
                                al.snapshot.state = "error".into();
                                al.snapshot.reason = "Desktop hub limit reached or device conflict on Enterprise server.".into();
                            }
                            Some(6) => {
                                al.snapshot.state = "error".into();
                                al.snapshot.reason = "Enterprise server did not advertise a relay URL.".into();
                            }
                            Some(7) => {
                                al.snapshot.state = "unlinked".into();
                                al.snapshot.machine_id.clear();
                                al.snapshot.cert_expires_at.clear();
                                al.snapshot.reason = "Unlinked from Backplane Enterprise.".into();
                            }
                            _ => {}
                        }
                        al.snapshot.updated_at = now_ms();
                    }
                    true
                });
                if updated {
                    sh_bg.publish(&hub_bg).await;
                    hub_bg.push_all(&json!({"t": "enterprise"}));
                }
                return;
            }

            let keep = sh_bg.with_autolink(|al| {
                if al.gen != my_gen {
                    return false;
                }
                al.snapshot.state = "reconnecting".into();
                if al.snapshot.reason.is_empty() {
                    al.snapshot.reason = match code {
                        Some(c) => format!("Desktop link helper exited (code {c}); reconnecting."),
                        None => "Desktop link helper stopped unexpectedly; reconnecting.".into(),
                    };
                }
                al.snapshot.updated_at = now_ms();
                true
            });
            if !keep {
                return;
            }
            sh_bg.publish(&hub_bg).await;
            hub_bg.push_all(&json!({"t": "enterprise"}));

            let delay = backoffs[attempt.min(backoffs.len() - 1)];
            attempt = attempt.saturating_add(1);
            tokio::select! {
                ack = &mut stop_rx => {
                    if let Ok(ack_tx) = ack {
                        let _ = ack_tx.send(());
                    }
                    return;
                }
                _ = tokio::time::sleep(delay) => {}
            }
        }
    });
}

/// Stop the running desktop-link process, invoke `backplane cloud unlink` while credentials
/// are still on disk, and remove local key material.
pub async fn unlink_and_stop(hub: &Arc<Hub>, sh: &Arc<Shared>, keep_unlinked_state: bool) {
    #[cfg(feature = "enterprise-autolink")]
    {
        stop_and_wait(sh).await;
        let sdir = state_dir(&hub.cfg.home);
        if !copy::on() && sdir.exists() {
            if let Ok(Some((url, _))) = enterprise_hub::read_credentials_pub(&hub.cfg.home) {
                let cli = cloud_cli_for(sh);
                let token_file = enterprise_hub::secret_path_pub(&hub.cfg.home);
                let mut cmd = tokio_cmd(Kind::Net, &cli.bin);
                cmd.args(cli.head(enterprise_hub::CloudCmd::Unlink));
                cmd.args([
                    "--api-url",
                    &url,
                    "--token-file",
                    &token_file.to_string_lossy(),
                    "--state-dir",
                    &sdir.to_string_lossy(),
                ]);
                if let Some(ca) = enterprise_hub::extra_ca_cert_path_pub() {
                    cmd.args(["--ca-cert", &ca]);
                }
                cmd.stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .kill_on_drop(true);
                if let Ok(mut child) = cmd.spawn() {
                    let _ = tokio::time::timeout(Duration::from_secs(10), child.wait()).await;
                }
            }
        }

        if keep_unlinked_state {
            for fname in ["device.key", "device.crt", "ca.crt", "link.json"] {
                let _ = std::fs::remove_file(sdir.join(fname));
            }
            write_unlinked_marker(&hub.cfg.home, "unlinked");
        } else {
            let _ = std::fs::remove_dir_all(&sdir);
        }

        sh.with_autolink(|al| {
            al.running = false;
            al.active_url.clear();
            al.stop_tx = None;
            al.snapshot.enabled = true;
            al.snapshot.state = if keep_unlinked_state { "unlinked" } else { "idle" }.into();
            al.snapshot.machine_id.clear();
            al.snapshot.cert_expires_at.clear();
            al.snapshot.reason.clear();
            al.snapshot.updated_at = now_ms();
        });
        sh.publish(hub).await;
        hub.push_all(&json!({"t": "enterprise"}));
    }
    #[cfg(not(feature = "enterprise-autolink"))]
    {
        let _ = (hub, sh, keep_unlinked_state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::enterprise_hub;
    use serde_json::json;

    struct NullPresenter;
    impl crate::presenter::Presenter for NullPresenter {
        fn name(&self) -> &'static str { "null" }
        fn wants_log(&self) -> bool { false }
        fn fold<'a>(&'a self, _f: &'a Value) -> crate::presenter::Fut<'a, ()> { Box::pin(async { Ok(()) }) }
        fn view<'a>(&'a self, _p: &'a Value) -> crate::presenter::Fut<'a, Value> {
            Box::pin(async { Ok(json!({"remoteReady": true, "shown": {}, "session": {}, "cmds": []})) })
        }
        fn ping(&self) -> crate::presenter::Fut<'_, ()> { Box::pin(async { Ok(()) }) }
    }

    async fn test_hub(label: &str) -> crate::hub::TestHub {
        let tmp = crate::plat::tmp::dir(&format!("bp-al-{label}"));
        let cfg = crate::hub::Cfg {
            home: tmp.path().to_path_buf(),
            version: "0.16.4-test".into(),
            commit: "test".into(),
            listen: "127.0.0.1:0".into(),
            os: "linux".into(),
            arch: "x64".into(),
        };
        let hub = Hub::start(cfg, Arc::new(NullPresenter)).await.expect("start test hub");
        crate::hub::TestHub::new(hub, tmp)
    }

    static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    struct EnvGuard {
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl EnvGuard {
        fn set(pairs: &[(&'static str, Option<&str>)]) -> Self {
            let mut saved = Vec::new();
            for (k, v) in pairs {
                saved.push((*k, std::env::var_os(k)));
                match v {
                    Some(val) => std::env::set_var(k, val),
                    None => std::env::remove_var(k),
                }
            }
            Self { saved }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (k, prev) in self.saved.drain(..).rev() {
                match prev {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
        }
    }

    #[cfg(not(feature = "enterprise-autolink"))]
    #[tokio::test]
    async fn flag_off_disables_autolink_completely_even_with_env_set() {
        let _lock = ENV_LOCK.lock().await;
        let _env = EnvGuard::set(&[("BACKPLANE_ENTERPRISE_AUTOLINK", Some("1"))]);

        assert!(!enabled(), "default/release build must never enable autolink");

        let th = test_hub("flagoff").await;
        let sh = Arc::new(Shared::default());
        let tok = "bpe_u_flagoff_secret_token";
        enterprise_hub::write_credentials(&th.cfg.home, "http://127.0.0.1:9999", tok).unwrap();

        let view = sh.view();
        assert!(view.get("autolink").is_none(), "Shared::view must omit autolink when flag off");

        let ent = crate::enterprise::Enterprise::new(&th.hub);
        let st = ent.status_view().await;
        assert!(st.get("autolink").is_none(), "Enterprise::status_view must omit autolink when flag off");

        let err_reconn = enterprise_hub::act(&th.hub, &sh, "enterprise-autolink-reconnect", "", &json!({}))
            .await
            .unwrap_err();
        assert!(err_reconn.contains("unknown Enterprise action"));

        let err_unlink = enterprise_hub::act(&th.hub, &sh, "enterprise-autolink-unlink", "", &json!({}))
            .await
            .unwrap_err();
        assert!(err_unlink.contains("unknown Enterprise action"));

        let info = json!({
            "enterprise": serde_json::to_string(&json!({
                "signedIn": true,
                "url": enterprise_hub::DEFAULT_URL,
                "email": "alex@example.com",
                "vms": []
            })).unwrap()
        });
        let rows = enterprise_hub::rows(&info, &|_| String::new());
        assert!(!rows.iter().any(|r| r["label"] == "Desktop hub"));
    }

    #[cfg(feature = "enterprise-autolink")]
    mod flag_on_tests {
        use super::*;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        fn write_shim(dir: &Path, name: &str, script_body: &str) -> PathBuf {
            let p = dir.join(name);
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o755)
                .open(&p)
                .unwrap();
            f.write_all(b"#!/bin/sh\nset -eu\n").unwrap();
            f.write_all(script_body.as_bytes()).unwrap();
            p
        }

        async fn wait_autolink_state(sh: &Arc<Shared>, target: &str) -> Value {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let v = sh.view();
                    if v["autolink"]["state"].as_str() == Some(target) {
                        return v;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for autolink state {target:?}; last view: {}", sh.view()))
        }

        #[tokio::test]
        async fn runtime_env_and_copy_guard_control_enabled() {
            let _lock = ENV_LOCK.lock().await;
            assert!(!enabled_with(false, None));
            assert!(!enabled_with(false, Some("0")));
            assert!(enabled_with(false, Some("1")));
            assert!(enabled_with(false, Some("true")));
            assert!(!enabled_with(true, Some("1")), "copy mode must always disable autolink");
            {
                let _env = EnvGuard::set(&[("BACKPLANE_ENTERPRISE_AUTOLINK", None)]);
                assert!(!enabled());
            }
            {
                let _env = EnvGuard::set(&[("BACKPLANE_ENTERPRISE_AUTOLINK", Some("0"))]);
                assert!(!enabled());
            }
            {
                let _env = EnvGuard::set(&[("BACKPLANE_ENTERPRISE_AUTOLINK", Some("1"))]);
                assert!(enabled());
            }
        }

        #[tokio::test]
        async fn startup_autolink_restart_and_logout_order_with_zero_secret_leaks() {
            let th = test_hub("autolink-life").await;
            let tok = "bpe_u_super_secret_autolink_tok_123";
            let machine_id = "11111111-2222-3333-4444-555555555555";
            enterprise_hub::write_credentials(&th.cfg.home, "http://127.0.0.1:18080", tok).unwrap();

            let link_argv_log = th.cfg.home.join("link-argv.txt");
            let unlink_log = th.cfg.home.join("unlink-log.txt");
            let shim = write_shim(
                &th.cfg.home,
                "fake-relay.sh",
                &format!(
                    r#"
sub="$1"
shift
case "$sub" in
  desktop-link)
    printf '%s\n' "$@" > "{}"
    sdir=""
    while [ $# -gt 0 ]; do
      if [ "$1" = "--state-dir" ]; then sdir="$2"; shift 2; continue; fi
      shift
    done
    mkdir -p "$sdir"
    chmod 700 "$sdir"
    if [ ! -f "$sdir/device-id" ]; then
      printf 'dev_id_1234567890abcdef' > "$sdir/device-id"
      chmod 600 "$sdir/device-id"
    fi
    printf 'KEY' > "$sdir/device.key"
    chmod 600 "$sdir/device.key"
    printf '{{"event":"linking"}}\n'
    printf '{{"event":"linked","machineId":"{machine_id}","machineName":"dev-box","certExpiresAt":"2026-12-02T00:00:00Z"}}\n'
    printf '{{"event":"connected","machineId":"{machine_id}"}}\n'
    sleep 30
    ;;
  desktop-unlink)
    sdir=""
    tfile=""
    while [ $# -gt 0 ]; do
      if [ "$1" = "--state-dir" ]; then sdir="$2"; shift 2; continue; fi
      if [ "$1" = "--token-file" ]; then tfile="$2"; shift 2; continue; fi
      shift
    done
    tok_exists="no"
    if [ -f "$tfile" ]; then tok_exists="yes"; fi
    printf 'unlink:%s:%s\n' "$tok_exists" "$(cat "$sdir/device-id" 2>/dev/null || true)" >> "{}"
    rm -f "$sdir/device.key" "$sdir/device.crt" "$sdir/ca.crt" "$sdir/link.json"
    printf '{{"event":"unlinked","machineId":"{machine_id}","server":true}}\n'
    ;;
esac
"#,
                    link_argv_log.display(),
                    unlink_log.display(),
                ),
            );

            let sh = Arc::new(Shared::default());
            sh.with_autolink(|al| {
                al.test_enabled = Some(true);
                al.test_relay_bin = Some(shim.to_string_lossy().into_owned());
            });

            ensure_started(&th.hub, &sh).await;
            let v = wait_autolink_state(&sh, "connected").await;
            assert_eq!(v["autolink"]["enabled"], true);
            assert_eq!(v["autolink"]["machineId"], machine_id);
            assert_eq!(v["autolink"]["machineName"], "dev-box");
            assert_eq!(v["autolink"]["certExpiresAt"], "2026-12-02T00:00:00Z");

            let argv = std::fs::read_to_string(&link_argv_log).unwrap();
            assert!(!argv.contains(tok), "token must never appear in argv");
            assert!(!argv.contains("--device-id"), "device-id must stay inside state-dir");
            assert!(argv.contains("--token-file"));
            assert!(argv.contains("--state-dir"));

            let info_dump = serde_json::to_string(&th.hub.info_now()).unwrap();
            assert!(!info_dump.contains(tok), "token must never leak into hub.info");

            let info_with_vms = json!({
                "enterprise": serde_json::to_string(&json!({
                    "signedIn": true,
                    "url": "http://127.0.0.1:18080",
                    "email": "alex@example.com",
                    "autolink": v["autolink"],
                    "vms": [
                        {"id": machine_id, "name": "dev-box", "kind": "desktop", "state": "running", "tunnelState": "connected_mtls"},
                        {"id": "22222222-2222-3333-4444-555555555555", "name": "cloud-pcb", "kind": "cloud", "state": "stopped", "tunnelState": "stopped"}
                    ]
                })).unwrap()
            });
            let r = enterprise_hub::rows(&info_with_vms, &|_| String::new());
            let dumped_rows = serde_json::to_string(&r).unwrap().to_ascii_lowercase();
            assert!(!dumped_rows.contains("boat"));
            assert!(r.iter().any(|row| row["label"] == "Desktop hub"));
            assert!(!r.iter().any(|row| row["label"] == "Cloud Hub: dev-box"));
            assert!(r.iter().any(|row| row["label"] == "Cloud Hub: cloud-pcb"));

            enterprise_hub::act(&th.hub, &sh, "enterprise-autolink-unlink", "", &json!({}))
                .await
                .unwrap();
            let v_unlinked = sh.view();
            assert_eq!(v_unlinked["autolink"]["state"], "unlinked");
            assert!(state_dir(&th.cfg.home).join("device-id").exists(), "manual unlink keeps device-id");
            assert!(!state_dir(&th.cfg.home).join("device.key").exists(), "manual unlink deletes device.key");

            enterprise_hub::act(&th.hub, &sh, "enterprise-autolink-reconnect", "", &json!({}))
                .await
                .unwrap();
            let _ = wait_autolink_state(&sh, "connected").await;

            enterprise_hub::act(&th.hub, &sh, "enterprise-logout", "", &json!({}))
                .await
                .unwrap();
            assert!(!enterprise_hub::secret_path_pub(&th.cfg.home).exists());
            assert!(!state_dir(&th.cfg.home).exists(), "sign-out must wipe entire enterprise-autolink dir");
            let ulog = std::fs::read_to_string(&unlink_log).unwrap();
            assert!(ulog.contains("unlink:yes:dev_id_1234567890abcdef"), "unlink must run before enterprise.json is removed: {ulog}");

            enterprise_hub::write_credentials(&th.cfg.home, "http://127.0.0.1:18080", tok).unwrap();
            let sh2 = Arc::new(Shared::default());
            sh2.with_autolink(|al| {
                al.test_enabled = Some(true);
                al.test_relay_bin = Some(shim.to_string_lossy().into_owned());
            });
            ensure_started(&th.hub, &sh2).await;
            let v2 = wait_autolink_state(&sh2, "connected").await;
            assert_eq!(v2["autolink"]["machineId"], machine_id);
            stop(&sh2);
        }

        #[tokio::test]
        async fn terminal_exit_codes_stop_without_retry_storm_and_transient_retries() {
            let th = test_hub("autolink-term3").await;
            enterprise_hub::write_credentials(&th.cfg.home, "http://127.0.0.1:18080", "bpe_u_expired").unwrap();
            let count_file = th.cfg.home.join("calls.txt");
            let shim3 = write_shim(
                &th.cfg.home,
                "shim3.sh",
                &format!(
                    "printf 'x\\n' >> \"{}\"\nprintf '{{\"event\":\"stopped\",\"reason\":\"auth_expired\",\"message\":\"Bearer token revoked\"}}\\n'\nexit 3\n",
                    count_file.display()
                ),
            );
            let sh3 = Arc::new(Shared::default());
            sh3.with_autolink(|al| {
                al.test_enabled = Some(true);
                al.test_relay_bin = Some(shim3.to_string_lossy().into_owned());
            });
            ensure_started(&th.hub, &sh3).await;
            let v3 = wait_autolink_state(&sh3, "auth_expired").await;
            assert_eq!(v3["autolink"]["reason"], "Bearer token revoked");
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert_eq!(std::fs::read_to_string(&count_file).unwrap().lines().count(), 1, "must not retry on exit 3");

            let count4 = th.cfg.home.join("calls4.txt");
            let shim4 = write_shim(
                &th.cfg.home,
                "shim4.sh",
                &format!(
                    "printf 'x\\n' >> \"{}\"\nprintf '{{\"event\":\"stopped\",\"reason\":\"disabled_on_server\",\"message\":\"Off\"}}\\n'\nexit 4\n",
                    count4.display()
                ),
            );
            let sh4 = Arc::new(Shared::default());
            sh4.with_autolink(|al| {
                al.test_enabled = Some(true);
                al.test_relay_bin = Some(shim4.to_string_lossy().into_owned());
            });
            ensure_started(&th.hub, &sh4).await;
            let _ = wait_autolink_state(&sh4, "disabled_on_server").await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert_eq!(std::fs::read_to_string(&count4).unwrap().lines().count(), 1, "must not retry on exit 4");

            let count_t = th.cfg.home.join("calls_t.txt");
            let shim_t = write_shim(
                &th.cfg.home,
                "shim_t.sh",
                &format!(
                    r#"
n=0
if [ -f "{0}" ]; then n=$(wc -l < "{0}"); fi
printf 'x\n' >> "{0}"
if [ "$n" -eq 0 ]; then
  printf '{{"event":"disconnected","reason":"network blip"}}\n'
  exit 1
fi
printf '{{"event":"connected","machineId":"m-recovered"}}\n'
sleep 30
"#,
                    count_t.display()
                ),
            );
            let sh_t = Arc::new(Shared::default());
            sh_t.with_autolink(|al| {
                al.test_enabled = Some(true);
                al.test_relay_bin = Some(shim_t.to_string_lossy().into_owned());
            });
            ensure_started(&th.hub, &sh_t).await;
            let vt = wait_autolink_state(&sh_t, "connected").await;
            assert_eq!(vt["autolink"]["machineId"], "m-recovered");
            stop(&sh_t);
        }

        #[tokio::test]
        async fn enterprise_module_signin_and_signout_sync_with_autolink() {
            let th = test_hub("ent-mod-sync").await;
            let sh = Arc::new(Shared::default());
            let ent = crate::enterprise::Enterprise::new_with_shared(&th.hub, sh.clone());

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let srv_url = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move {
                while let Ok((mut sock, _)) = listener.accept().await {
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 8192];
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let path = req.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("");
                        let (st, body) = if path == "/v1/me" {
                            (200, json!({"email": "sam@example.com", "tenantName": "Lab", "tenantSlug": "lab", "displayName": "Sam"}).to_string())
                        } else if path == "/v1/auth/logout" {
                            (204, String::new())
                        } else {
                            (200, "{}".into())
                        };
                        let resp = format!("HTTP/1.1 {st} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                        let _ = sock.write_all(resp.as_bytes()).await;
                    });
                }
            });

            let shim = write_shim(
                &th.cfg.home,
                "ent-sync-relay.sh",
                r#"
case "$1" in
  desktop-link)
    shift
    sdir=""
    while [ $# -gt 0 ]; do
      if [ "$1" = "--state-dir" ]; then sdir="$2"; shift 2; continue; fi
      shift
    done
    mkdir -p "$sdir"
    printf '{"event":"connected","machineId":"m-ent-mod"}\n'
    sleep 30
    ;;
  desktop-unlink)
    printf '{"event":"unlinked","machineId":"m-ent-mod","server":true}\n'
    ;;
esac
"#,
            );
            sh.with_autolink(|al| {
                al.test_enabled = Some(true);
                al.test_relay_bin = Some(shim.to_string_lossy().into_owned());
            });

            ent.set_token(&srv_url, "lab", "bpe_u_ent_mod_tok").await.unwrap();
            let _ = wait_autolink_state(&sh, "connected").await;
            let st = ent.status_view().await;
            assert_eq!(st["autolink"]["state"], "connected");
            assert_eq!(st["autolink"]["machineId"], "m-ent-mod");

            ent.sign_out().await.unwrap();
            assert!(!state_dir(&th.cfg.home).exists());
            let st_after = ent.status_view().await;
            assert_eq!(st_after["autolink"]["state"], "idle");
            sh.with_autolink(|al| al.test_relay_bin = None);
        }

        #[tokio::test]
        async fn sticky_unlink_persists_across_restart_and_reconnect_passes_relink() {
            // Case 1: owner web unlink -> state "unlinked", marker written, restart stays "unlinked" with 0 spawns,
            // reconnect passes --relink and recovers to "connected".
            let th = test_hub("sticky-owner").await;
            enterprise_hub::write_credentials(&th.cfg.home, "http://127.0.0.1:18080", "bpe_u_owner_tok").unwrap();
            let calls = th.cfg.home.join("calls.txt");
            let shim_owner = write_shim(
                &th.cfg.home,
                "shim_owner.sh",
                &format!(
                    r#"
sub="$1"; shift
printf '%s\n' "$*" >> "{0}"
case "$sub" in
  desktop-link)
    relink=0
    for a in "$@"; do
      if [ "$a" = "--relink" ]; then relink=1; fi
    done
    if [ "$relink" -eq 0 ]; then
      printf '{{"event":"stopped","reason":"unlinked","message":"Unlinked from web"}}\n'
      exit 7
    fi
    printf '{{"event":"connected","machineId":"m-relinked"}}\n'
    sleep 30
    ;;
esac
"#,
                    calls.display()
                ),
            );

            let sh = Arc::new(Shared::default());
            sh.with_autolink(|al| {
                al.test_enabled = Some(true);
                al.test_relay_bin = Some(shim_owner.to_string_lossy().into_owned());
            });
            ensure_started(&th.hub, &sh).await;
            let v1 = wait_autolink_state(&sh, "unlinked").await;
            assert_eq!(v1["autolink"]["reason"], "Unlinked from web");
            assert_eq!(read_unlinked_marker(&th.cfg.home).as_deref(), Some("unlinked"));
            tokio::time::sleep(Duration::from_millis(150)).await;
            assert_eq!(std::fs::read_to_string(&calls).unwrap().lines().count(), 1);

            // Simulate restart: ensure_started on fresh Shared must NOT spawn desktop-link
            let sh_restart = Arc::new(Shared::default());
            sh_restart.with_autolink(|al| {
                al.test_enabled = Some(true);
                al.test_relay_bin = Some(shim_owner.to_string_lossy().into_owned());
            });
            ensure_started(&th.hub, &sh_restart).await;
            let v_restart = wait_autolink_state(&sh_restart, "unlinked").await;
            assert_eq!(v_restart["autolink"]["state"], "unlinked");
            assert_eq!(std::fs::read_to_string(&calls).unwrap().lines().count(), 1, "restart must make 0 link calls while unlinked");

            // Reconnect passes --relink and recovers
            enterprise_hub::act(&th.hub, &sh_restart, "enterprise-autolink-reconnect", "", &json!({}))
                .await
                .unwrap();
            let v_reconn = wait_autolink_state(&sh_restart, "connected").await;
            assert_eq!(v_reconn["autolink"]["machineId"], "m-relinked");
            assert!(read_unlinked_marker(&th.cfg.home).is_none());
            stop(&sh_restart);

            // Case 2: admin unlink -> state "unlinked_by_admin", restart stays blocked with 0 spawns,
            // reconnect with --relink stays "unlinked_by_admin".
            let th2 = test_hub("sticky-admin").await;
            enterprise_hub::write_credentials(&th2.cfg.home, "http://127.0.0.1:18080", "bpe_u_member_tok").unwrap();
            let calls2 = th2.cfg.home.join("calls2.txt");
            let shim_admin = write_shim(
                &th2.cfg.home,
                "shim_admin.sh",
                &format!(
                    r#"
printf '%s\n' "$*" >> "{0}"
printf '{{"event":"stopped","reason":"unlinked_by_admin","message":"Unlinked by admin"}}\n'
exit 7
"#,
                    calls2.display()
                ),
            );
            let sh_adm = Arc::new(Shared::default());
            sh_adm.with_autolink(|al| {
                al.test_enabled = Some(true);
                al.test_relay_bin = Some(shim_admin.to_string_lossy().into_owned());
            });
            ensure_started(&th2.hub, &sh_adm).await;
            let v_adm = wait_autolink_state(&sh_adm, "unlinked_by_admin").await;
            assert_eq!(v_adm["autolink"]["reason"], "Unlinked by admin");
            assert_eq!(read_unlinked_marker(&th2.cfg.home).as_deref(), Some("unlinked_by_admin"));

            let sh_adm2 = Arc::new(Shared::default());
            sh_adm2.with_autolink(|al| {
                al.test_enabled = Some(true);
                al.test_relay_bin = Some(shim_admin.to_string_lossy().into_owned());
            });
            ensure_started(&th2.hub, &sh_adm2).await;
            let _ = wait_autolink_state(&sh_adm2, "unlinked_by_admin").await;
            assert_eq!(std::fs::read_to_string(&calls2).unwrap().lines().count(), 1, "restart must make 0 link calls when unlinked_by_admin");

            // Reconnect attempts once with --relink and immediately returns to unlinked_by_admin
            enterprise_hub::act(&th2.hub, &sh_adm2, "enterprise-autolink-reconnect", "", &json!({}))
                .await
                .unwrap();
            let _ = wait_autolink_state(&sh_adm2, "unlinked_by_admin").await;
            assert_eq!(read_unlinked_marker(&th2.cfg.home).as_deref(), Some("unlinked_by_admin"));
        }
    }
}
