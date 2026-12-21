//! Native Backplane Enterprise integration for Remote VMs (remote hubs):
//! PKCE browser sign-in or token entry, `<home>/secrets/enterprise.json` atomic
//! 0600 storage, supervised `backplane cloud connect` tunnel lifecycle,
//! per-VM vault secret grants, and `Settings -> Machines` rows.

use crate::api::{Caller, Fut, RpcHandler};
use crate::copy;
use crate::hub::{now_ms, Hub};
use crate::net::{pairing::urandom, settings_backup};
use crate::plat::fs::{rename, DirBuilderExt, OpenOptionsExt};
use crate::plat::hub::hostname;
use crate::proc::{tokio_cmd, Kind};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use uuid::Uuid;

pub const DEFAULT_URL: &str = "https://enterprise.backplaneworks.com";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
const HTTP_TIMEOUT_SECS: &str = "15";

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VmSummary {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    pub state: String,
    pub tunnel_state: String,
    pub region: String,
    /// whose hub it is (`/v1/vms` `assignedUserId`); an admin's list also has other people's
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub assigned_user_id: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultSecretSummary {
    pub id: String,
    pub scope: String,
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VmGrantSummary {
    pub secret_id: String,
    pub name: String,
    pub env_name: String,
    pub status: String,
    pub synced_at: Option<String>,
    pub last_error: Option<String>,
}

struct PendingLogin {
    url: String,
    started_at: u64,
    cancel_tx: Option<oneshot::Sender<()>>,
}

struct BridgeProcess {
    gen: u64,
    vm_id: String,
    vm_name: String,
    peer_listen: String,
    status: String,
    last_error: String,
    stop_tx: Option<oneshot::Sender<()>>,
}

#[derive(Default)]
struct State {
    signed_in: bool,
    url: String,
    org: String,
    email: String,
    tenant_name: String,
    role: String,
    seat_tier: String,
    policy: Value,
    vms: Vec<VmSummary>,
    vault_secrets: Vec<VaultSecretSummary>,
    vm_grants: HashMap<String, Vec<VmGrantSummary>>,
    selected_vm: Option<String>,
    login: Option<PendingLogin>,
    /// Multiplexed Enterprise relay bridges, keyed by `vm_id` so multiple remote hubs stay connected concurrently.
    bridges: HashMap<String, BridgeProcess>,
    next_bridge_gen: u64,
    autolink: super::enterprise_autolink::AutolinkState,
    last_refresh_at_ms: u64,
    refresh_in_flight: bool,
    note: String,
    err: String,
    /// `/v1/me`'s `userId`: a Cloud Hub made here is assigned to it (net/enterprise_create.rs)
    me_user_id: String,
    /// `/v1/me`'s permissions include `vm:manage`
    may_create: bool,
    /// a `POST /v1/vms` in flight, and the last one's refusal in plain words
    creating: bool,
    create_error: String,
    /// when this onboarding attempt began (the first sign-in or create press), for the 60-second target
    onboard_started_ms: u64,
}

pub struct Shared {
    st: Mutex<State>,
}

impl Default for Shared {
    fn default() -> Self {
        Self { st: Mutex::new(State::default()) }
    }
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

pub fn shared() -> Arc<Shared> {
    SHARED.get_or_init(|| Arc::new(Shared::default())).clone()
}

impl Shared {
    pub(crate) fn with_autolink<R>(
        &self,
        f: impl FnOnce(&mut super::enterprise_autolink::AutolinkState) -> R,
    ) -> R {
        let mut g = self.st.lock().unwrap();
        f(&mut g.autolink)
    }

    /// Sanitized JSON published under `hub.info["enterprise"]`.
    /// Never includes bearer tokens, PKCE verifiers, or secret values.
    pub fn view(&self) -> Value {
        let g = self.st.lock().unwrap();
        let selected_grants = g
            .selected_vm
            .as_ref()
            .and_then(|id| g.vm_grants.get(id))
            .cloned()
            .unwrap_or_default();
        let mut bridge_list: Vec<&BridgeProcess> = g.bridges.values().collect();
        bridge_list.sort_by(|a, b| a.vm_id.cmp(&b.vm_id));
        let bridge_json = |b: &BridgeProcess| {
            json!({
                "vmId": b.vm_id,
                "vmName": b.vm_name,
                "peerListen": b.peer_listen,
                "status": b.status,
                "lastError": b.last_error,
            })
        };
        let primary_bridge = g
            .selected_vm
            .as_ref()
            .and_then(|id| g.bridges.get(id))
            .or_else(|| bridge_list.first().copied())
            .map(bridge_json);
        let progress_bridge = g
            .selected_vm
            .as_ref()
            .and_then(|id| g.bridges.get(id))
            .or_else(|| bridge_list.first().copied())
            .map(|b| (b.vm_id.as_str(), b.status.as_str(), b.last_error.as_str()));
        let cloud_progress = super::enterprise_create::progress(&super::enterprise_create::Facts {
            signed_in: g.signed_in,
            login_open: g.login.is_some(),
            login_error: if g.signed_in || g.login.is_some() { "" } else { g.err.as_str() },
            vms: g.vms.iter().map(|v| super::enterprise_create::Vm { id: &v.id, name: &v.name, kind: &v.kind, state: &v.state, tunnel: &v.tunnel_state, assignee: &v.assigned_user_id }).collect(),
            me: &g.me_user_id,
            creating: g.creating,
            create_error: &g.create_error,
            may_create: g.may_create,
            bridge: progress_bridge,
            started_ms: g.onboard_started_ms,
            now_ms: now_ms(),
        });
        let bridges_json: Vec<Value> = bridge_list.into_iter().map(bridge_json).collect();
        let mut out = json!({
            "signedIn": g.signed_in,
            "url": g.url,
            "org": g.org,
            "email": g.email,
            "tenantName": g.tenant_name,
            "role": g.role,
            "seatTier": g.seat_tier,
            "policy": g.policy,
            "vms": g.vms,
            "vaultSecrets": g.vault_secrets,
            "selectedVm": g.selected_vm,
            "selectedGrants": selected_grants,
            "login": g.login.as_ref().map(|l| json!({"url": l.url, "startedAt": l.started_at})),
            "bridge": primary_bridge,
            "bridges": bridges_json,
            "note": g.note,
            "err": g.err,
            "canCreateHub": g.may_create,
            "cloudProgress": cloud_progress,
        });
        if let Some(al) = super::enterprise_autolink::view_value(&g.autolink) {
            out["autolink"] = al;
        }
        out
    }

    pub async fn publish(&self, hub: &Arc<Hub>) {
        let txt = serde_json::to_string(&self.view()).unwrap_or_else(|_| "{}".into());
        let _ = hub.set_info("enterprise", &txt).await;
    }
}

struct Rpc(Arc<Shared>);

impl RpcHandler for Rpc {
    fn methods(&self) -> &'static [&'static str] {
        &["enterprise.view", "enterprise.act"]
    }

    fn call<'a>(
        &'a self,
        hub: &'a Arc<Hub>,
        _w: &'a Caller,
        id: &'a Value,
        method: &'a str,
        p: &'a Value,
    ) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            if method == "enterprise.view" {
                return vec![json!({"t": "reply", "id": id, "ok": true, "view": self.0.view()})];
            }
            let s = |k: &str| p[k].as_str().unwrap_or("").to_string();
            let res = act(hub, &self.0, &s("action"), &s("value"), &p["fields"]).await;
            self.0.publish(hub).await;
            match res {
                Ok(x) => {
                    let mut out = json!({"t": "reply", "id": id, "ok": true});
                    if let (Some(m), Some(extra)) = (out.as_object_mut(), x.as_object()) {
                        for (k, v) in extra {
                            m.insert(k.clone(), v.clone());
                        }
                    }
                    vec![out]
                }
                Err(e) => vec![json!({"t": "reply", "id": id, "ok": false, "error": e})],
            }
        })
    }
}

pub fn install(hub: &Arc<Hub>) {
    install_with(hub, shared());
}

pub(crate) fn install_with(hub: &Arc<Hub>, sh: Arc<Shared>) {
    hub.register_rpc(Arc::new(Rpc(sh.clone())));
    if let Ok(Some((url, _))) = read_credentials(&hub.cfg.home) {
        {
            let mut g = sh.st.lock().unwrap();
            g.signed_in = true;
            g.url = url;
        }
        let h = hub.clone();
        let s = sh.clone();
        tokio::spawn(async move {
            s.publish(&h).await;
            if !copy::on() {
                super::enterprise_autolink::ensure_started(&h, &s).await;
                let _ = refresh_account(&h, &s).await;
                s.publish(&h).await;
            }
        });
    } else {
        let h = hub.clone();
        let s = sh.clone();
        tokio::spawn(async move { s.publish(&h).await });
    }
}

pub fn normalize_enterprise_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let effective = if trimmed.is_empty() { DEFAULT_URL } else { trimmed };
    if effective.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return Err("Enterprise URL contains whitespace or control characters".into());
    }
    if effective.contains('?') || effective.contains('#') {
        return Err("Enterprise URL must not contain query or fragment parts".into());
    }
    let (is_http, rest) = if let Some(r) = effective.strip_prefix("https://") {
        (false, r)
    } else if let Some(r) = effective.strip_prefix("http://") {
        (true, r)
    } else {
        return Err("Enterprise URL must start with https:// (or loopback http://)".into());
    };
    let host_port = rest.split('/').next().unwrap_or("");
    if host_port.is_empty() || host_port.contains('@') {
        return Err("Enterprise URL has an invalid host".into());
    }
    let (host, port) = if let Some(after) = host_port.strip_prefix('[') {
        let Some((h, tail)) = after.split_once(']') else {
            return Err("Enterprise URL has malformed IPv6 host".into());
        };
        let port = match tail.strip_prefix(':') {
            Some(p) => Some(p),
            None if tail.is_empty() => None,
            None => return Err("Enterprise URL has malformed IPv6 host".into()),
        };
        (h, port)
    } else {
        match host_port.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (host_port, None),
        }
    };
    if let Some(p) = port {
        if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) || !matches!(p.parse::<u32>(), Ok(1..=65535)) {
            return Err("Enterprise URL has an invalid port".into());
        }
    }
    if host.is_empty() {
        return Err("Enterprise URL is missing a host".into());
    }
    if is_http && !matches!(host.to_ascii_lowercase().as_str(), "127.0.0.1" | "localhost" | "::1") {
        return Err("http:// Enterprise URLs are allowed only for loopback addresses".into());
    }
    Ok(effective.to_string())
}

fn secret_path(home: &Path) -> PathBuf {
    home.join("secrets").join("enterprise.json")
}

pub(crate) fn secret_path_pub(home: &Path) -> PathBuf {
    secret_path(home)
}

pub(crate) fn read_credentials_pub(home: &Path) -> Result<Option<(String, String)>, String> {
    read_credentials(home)
}

pub(crate) fn redact_text(s: &str) -> String {
    redact_enterprise_tokens(s)
}

pub(crate) fn extra_ca_cert_path_pub() -> Option<String> {
    extra_ca_cert_path()
}

pub(crate) fn hub_local_url_pub(hub: &Arc<Hub>) -> String {
    hub_local_url(hub)
}

pub(crate) fn resolve_cloud_cli_pub() -> CloudCli {
    resolve_cloud_cli()
}

/// Returns the sanitized `autolink` status object for `sh` when enabled; `None` otherwise.
pub(crate) fn autolink_view_with(sh: &Arc<Shared>) -> Option<Value> {
    let g = sh.st.lock().unwrap();
    super::enterprise_autolink::view_value(&g.autolink)
}

/// The sanitized `autolink` status object; `None` where this hub does not link itself.
pub fn autolink_view() -> Option<Value> {
    autolink_view_with(&shared())
}

/// Called by `crate::enterprise::Enterprise` after PKCE or token sign-in so `enterprise_hub`
/// stays in sync and this desktop links itself.
pub async fn sync_after_signin(hub: &Arc<Hub>) {
    sync_after_signin_with(hub, &shared()).await;
}

/// Stop all active Enterprise VM bridges immediately after token revocation or policy drop.
pub(crate) async fn stop_bridges_on_policy_drop(hub: &Arc<Hub>, sh: &Arc<Shared>) {
    stop_all_bridges(sh).await;
    let pol = crate::enterprise::policy::state_for(&hub.cfg.home);
    {
        let mut g = sh.st.lock().unwrap();
        g.policy = pol.summary_json();
        g.seat_tier = pol
            .resolved()
            .map(|p| p.seat_tier.as_str().to_string())
            .unwrap_or_default();
        if let crate::enterprise::policy::PolicyState::Revoked { ref reason } = pol {
            g.err = reason.clone();
        }
    }
    sh.publish(hub).await;
}

pub(crate) async fn sync_after_signin_with(hub: &Arc<Hub>, sh: &Arc<Shared>) {
    if let Ok(Some((url, _))) = read_credentials(&hub.cfg.home) {
        let pol = crate::enterprise::policy::state_for(&hub.cfg.home);
        {
            let mut g = sh.st.lock().unwrap();
            g.signed_in = true;
            g.url = url;
            g.policy = pol.summary_json();
            g.seat_tier = pol
                .resolved()
                .map(|p| p.seat_tier.as_str().to_string())
                .unwrap_or_default();
            g.err.clear();
        }
        sh.publish(hub).await;
        if !copy::on()
            && super::enterprise_autolink::enabled_for(sh)
            && pol.check_capability(crate::enterprise::policy::Capability::MachinesPair).is_ok()
        {
            super::enterprise_autolink::ensure_started(hub, sh).await;
        }
    }
}

/// Called by `crate::enterprise::Enterprise` before removing `secrets/enterprise.json` on sign-out.
pub async fn sync_before_signout(hub: &Arc<Hub>) {
    sync_before_signout_with(hub, &shared()).await;
}

pub(crate) async fn sync_before_signout_with(hub: &Arc<Hub>, sh: &Arc<Shared>) {
    stop_all_bridges(sh).await;
    super::enterprise_autolink::unlink_and_stop(hub, sh, false).await;
    {
        let mut g = sh.st.lock().unwrap();
        let cancel_tx = g.login.take().and_then(|mut l| l.cancel_tx.take());
        if let Some(tx) = cancel_tx {
            let _ = tx.send(());
        }
        g.signed_in = false;
        g.email.clear();
        g.tenant_name.clear();
        g.role.clear();
        g.seat_tier.clear();
        g.policy = Value::Null;
        g.vms.clear();
        g.vault_secrets.clear();
        g.vm_grants.clear();
        g.selected_vm = None;
        g.last_refresh_at_ms = 0;
        g.refresh_in_flight = false;
        g.note.clear();
        g.err.clear();
        g.me_user_id.clear();
        g.may_create = false;
        g.create_error.clear();
        g.onboard_started_ms = 0;
    }
    sh.publish(hub).await;
}

const AUTO_REFRESH_MIN_INTERVAL_MS: u64 = 20_000;

/// Non-blocking, throttled background refresh of Enterprise Cloud Hubs when
/// `Settings -> Machines` is opened while signed in (at most once per 20 s,
/// never concurrent, silent no-op when signed out or in copy mode).
pub fn refresh_soon(hub: &Arc<Hub>) {
    refresh_soon_with(hub, &shared());
}

pub(crate) fn refresh_soon_with(hub: &Arc<Hub>, sh: &Arc<Shared>) {
    if copy::on() {
        return;
    }
    let now = now_ms();
    {
        let mut g = sh.st.lock().unwrap();
        if !g.signed_in || g.refresh_in_flight {
            return;
        }
        if g.last_refresh_at_ms != 0
            && now.saturating_sub(g.last_refresh_at_ms) < AUTO_REFRESH_MIN_INTERVAL_MS
        {
            return;
        }
        g.refresh_in_flight = true;
        g.last_refresh_at_ms = now;
    }
    let hub = hub.clone();
    let sh = sh.clone();
    tokio::spawn(async move {
        let _ = refresh_account(&hub, &sh).await;
        {
            let mut g = sh.st.lock().unwrap();
            g.refresh_in_flight = false;
            g.last_refresh_at_ms = now_ms();
        }
        sh.publish(&hub).await;
    });
}

/// Write `<home>/secrets/enterprise.json` using the unified `crate::enterprise::Secrets` schema
/// (preserving org/profile metadata when updating credentials for the same Enterprise URL, and
/// atomically writing `0600` in a `0700` directory via `crate::enterprise::write_secrets`).
pub fn write_credentials(home: &Path, url: &str, token: &str) -> Result<(), String> {
    let clean_url = normalize_enterprise_url(url)?;
    let tok = token.trim();
    if tok.is_empty() || tok.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return Err("Enterprise token is empty or contains invalid characters".into());
    }
    let mut secrets = crate::enterprise::read_secrets(home)
        .filter(|existing| existing.url == clean_url)
        .unwrap_or_default();
    secrets.url = clean_url;
    secrets.token = tok.to_string();
    crate::enterprise::write_secrets(home, &secrets)
}

fn read_credentials(home: &Path) -> Result<Option<(String, String)>, String> {
    let p = secret_path(home);
    let raw = match std::fs::read_to_string(&p) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("read Enterprise credentials: {e}")),
    };
    let parsed: crate::enterprise::Secrets = serde_json::from_str(&raw)
        .map_err(|e| format!("parse Enterprise credentials: {e}"))?;
    let url = normalize_enterprise_url(&parsed.url)?;
    let token = parsed.token.trim().to_string();
    if token.is_empty() || token.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return Err("Enterprise credentials contain an invalid token".into());
    }
    Ok(Some((url, token)))
}

pub fn clear_credentials(home: &Path) -> Result<(), String> {
    match std::fs::remove_file(secret_path(home)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("remove Enterprise credentials: {e}")),
    }
}

fn check_header_safe(s: &str, what: &str) -> Result<(), String> {
    if s.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0)) {
        return Err(format!("{what} contains forbidden newline/null bytes"));
    }
    Ok(())
}

fn curl_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn curl_argv() -> &'static [&'static str] {
    // `-q` MUST be the very first argument so user `~/.curlrc` (e.g. verbose/trace) is ignored.
    &["-q", "--globoff", "-sS", "--max-time", HTTP_TIMEOUT_SECS, "-w", "\n%{http_code}", "-K", "-"]
}

fn curl_exit_error(status: std::process::ExitStatus) -> String {
    match status.code() {
        Some(6) => "Enterprise request failed: DNS resolution error".into(),
        Some(7) => "Enterprise request failed: could not connect to control plane".into(),
        Some(28) => "Enterprise request failed: request timed out".into(),
        Some(35 | 51 | 58 | 60) => "Enterprise request failed: TLS certificate verification error".into(),
        Some(code) => format!("Enterprise request failed (network status {code})"),
        None => "Enterprise request interrupted by signal".into(),
    }
}

fn redact_enterprise_tokens(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find("bpe_") {
        out.push_str(&rest[..idx]);
        out.push_str("bpe_[redacted]");
        let after = &rest[idx + 4..];
        let end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(after.len());
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

fn extra_ca_cert_path() -> Option<String> {
    ["BP_EXTRA_CA_CERT_FILE", "BP_ENT_CA_CERT"]
        .into_iter()
        .find_map(|k| std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
}

async fn api_call(
    method: &str,
    url: &str,
    token: Option<&str>,
    body: Option<&Value>,
) -> Result<(u16, String), String> {
    if copy::on() {
        return Err(copy::refusal("enterprise"));
    }
    check_header_safe(url, "url")?;
    let mut cfg = format!(
        "url = \"{}\"\nrequest = \"{}\"\n",
        curl_escape(url),
        curl_escape(method)
    );
    if let Some(ca) = extra_ca_cert_path() {
        check_header_safe(&ca, "CA cert path")?;
        cfg.push_str(&format!("cacert = \"{}\"\n", curl_escape(&ca)));
    }
    if let Some(tok) = token {
        check_header_safe(tok, "token")?;
        cfg.push_str(&format!("header = \"Authorization: Bearer {}\"\n", curl_escape(tok)));
    }
    if let Some(b) = body {
        let json_str = serde_json::to_string(b).map_err(|e| format!("encode request body: {e}"))?;
        cfg.push_str("header = \"Content-Type: application/json\"\n");
        cfg.push_str(&format!("data-raw = \"{}\"\n", curl_escape(&json_str)));
    }

    let mut cmd = tokio_cmd(Kind::Net, "curl");
    cmd.args(curl_argv())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = cmd.spawn().map_err(|e| format!("start curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(cfg.as_bytes())
            .await
            .map_err(|e| format!("write curl config: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .await
        .map_err(|e| format!("wait curl: {e}"))?;
    if !out.status.success() {
        return Err(curl_exit_error(out.status));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (resp_body, code_str) = text
        .rsplit_once('\n')
        .ok_or_else(|| "unexpected curl response format".to_string())?;
    let status: u16 = code_str
        .trim()
        .parse()
        .map_err(|_| format!("invalid HTTP status {code_str:?}"))?;
    Ok((status, resp_body.to_string()))
}

/// Why waking a Cloud Hub failed, when the server said no (4xx other than 409 "already awake") or could not be reached;
/// None when the wake was accepted and connecting should go on. Token-redacted like every API error.
fn wake_refusal(r: &Result<(u16, String), String>) -> Option<String> {
    match r {
        Err(e) => Some(format!("Could not wake the Cloud Hub: {}", redact_enterprise_tokens(e))),
        Ok((st, _)) if (200..300).contains(st) || *st == 409 => None,
        Ok((st, body)) if (400..500).contains(st) => Some(format!("Could not wake the Cloud Hub: {}", api_error_msg(*st, body))),
        // 5xx: the server may still bring it up; the bridge's own wait says if it does not
        Ok(_) => None,
    }
}

fn api_error_msg(status: u16, body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if let Some(m) = v["error"]["message"].as_str().or_else(|| v["message"].as_str()) {
            let trimmed = m.trim();
            if !trimmed.is_empty() {
                return format!("HTTP {status}: {}", redact_enterprise_tokens(trimmed));
            }
        }
    }
    format!("HTTP {status}")
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn pct_decode(s: &str) -> String {
    let raw = s.replace('+', " ");
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_uuid(s: &str, what: &str) -> Result<String, String> {
    let u = Uuid::parse_str(s.trim()).map_err(|_| format!("invalid {what}"))?;
    Ok(u.to_string())
}

fn hub_local_url(hub: &Arc<Hub>) -> String {
    let listen = hub.cfg.listen.trim();
    if let Ok(addr) = listen.parse::<SocketAddr>() {
        if addr.port() != 0 {
            return format!("http://127.0.0.1:{}", addr.port());
        }
    }
    if let Some(port) = listen.rsplit(':').next().and_then(|p| p.parse::<u16>().ok()) {
        if port != 0 {
            return format!("http://127.0.0.1:{port}");
        }
    }
    "http://127.0.0.1:3797".to_string()
}

/// The program that holds this hub's cloud tunnels, and how its commands are spelled: Backplane's own `backplane cloud ...`
/// (native/guard/src/cloud), or, when `BP_ENT_RELAY_BIN` names one (tests, the Enterprise repo's E2E), a standalone relay client with
/// the names it has always had.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CloudCli {
    pub bin: String,
    legacy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloudCmd {
    /// The bridge to a remote hub, with the person's sign-in.
    Connect,
    /// This desktop hub's own link; its events are read from stdout, one JSON object per line.
    Link,
    Unlink,
}

impl CloudCli {
    /// A standalone relay client (`desktop-bridge`, `desktop-link`, `desktop-unlink`).
    pub(crate) fn legacy(bin: impl Into<String>) -> Self {
        Self { bin: bin.into(), legacy: true }
    }
    /// The words before the flags.
    pub(crate) fn head(&self, cmd: CloudCmd) -> &'static [&'static str] {
        match (self.legacy, cmd) {
            (true, CloudCmd::Connect) => &["desktop-bridge"],
            (true, CloudCmd::Link) => &["desktop-link"],
            (true, CloudCmd::Unlink) => &["desktop-unlink"],
            (false, CloudCmd::Connect) => &["cloud", "connect"],
            (false, CloudCmd::Link) => &["cloud", "link", "--json"],
            (false, CloudCmd::Unlink) => &["cloud", "unlink", "--json"],
        }
    }
    /// The flag that names the remote hub's id.
    pub(crate) fn vm_flag(&self) -> &'static str {
        if self.legacy { "--vm-id" } else { "--vm" }
    }
}

/// `backplane` for a hub at `exe`: beside it (a build tree, an unpacked archive), or at the prefix of a guarded install
/// (`<prefix>/builds/<tag>/backplane-hub` with the guard at `<prefix>/backplane`, deploy/install.sh.in); else the one on PATH.
pub(crate) fn backplane_bin_for(exe: Option<&std::path::Path>) -> String {
    let name = if cfg!(windows) { "backplane.exe" } else { "backplane" };
    if let Some(dir) = exe.and_then(|e| e.parent()) {
        let sibling = dir.join(name);
        if sibling.is_file() {
            return sibling.to_string_lossy().into_owned();
        }
        if dir.parent().and_then(|b| b.file_name()).is_some_and(|n| n == "builds") {
            if let Some(guard) = dir.parent().and_then(|b| b.parent()).map(|prefix| prefix.join(name)) {
                if guard.is_file() {
                    return guard.to_string_lossy().into_owned();
                }
            }
        }
    }
    "backplane".to_string()
}

pub(crate) fn cloud_cli_with(relay_override: Option<&str>, exe: Option<&std::path::Path>) -> CloudCli {
    match relay_override.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => CloudCli::legacy(p),
        None => CloudCli { bin: backplane_bin_for(exe), legacy: false },
    }
}

fn resolve_cloud_cli() -> CloudCli {
    cloud_cli_with(std::env::var("BP_ENT_RELAY_BIN").ok().as_deref(), std::env::current_exe().ok().as_deref())
}

async fn ensure_policy_synced(hub: &Arc<Hub>, url: &str, token: &str, sh: &Arc<Shared>) {
    use crate::enterprise::policy::{self, PolicyState};
    if matches!(policy::state_for(&hub.cfg.home), PolicyState::Unverified { .. }) {
        let me_hints = match api_call("GET", &format!("{url}/v1/me"), Some(token), None).await {
            Ok((200, body)) => serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| policy::parse_me_hints(&v).ok()),
            Ok((401 | 403, body)) => {
                policy::set_revoked(&hub.cfg.home, api_error_msg(401, &body));
                stop_bridges_on_policy_drop(hub, sh).await;
                policy::publish_to_hub(hub).await;
                return;
            }
            _ => None,
        };
        let pol_res = api_call("GET", &format!("{url}/v1/policy"), Some(token), None).await;
        match pol_res {
            Ok((200, body)) => match policy::parse_policy_response(&body) {
                Ok(resp) => {
                    let resolved = policy::resolve_policy(me_hints.as_ref(), Some(&resp), now_ms());
                    let tr = policy::set_active(&hub.cfg.home, resolved);
                    if tr.vm_use_revoked {
                        stop_all_bridges(sh).await;
                    }
                }
                Err(e) => {
                    policy::set_invalid(&hub.cfg.home, e);
                    stop_all_bridges(sh).await;
                }
            },
            Ok((401 | 403, body)) => {
                policy::set_revoked(&hub.cfg.home, api_error_msg(401, &body));
                stop_all_bridges(sh).await;
            }
            Ok((404 | 405 | 501, _)) => {
                let resolved = policy::resolve_policy(me_hints.as_ref(), None, now_ms());
                let _ = policy::set_active(&hub.cfg.home, resolved);
            }
            _ => {}
        }
        let st = policy::state_for(&hub.cfg.home);
        {
            let mut g = sh.st.lock().unwrap();
            g.policy = st.summary_json();
            g.seat_tier = st
                .resolved()
                .map(|p| p.seat_tier.as_str().to_string())
                .unwrap_or_default();
        }
        policy::publish_to_hub(hub).await;
    }
}

async fn refresh_account_with(
    home: &Path,
    url: &str,
    token: &str,
    sh: &Arc<Shared>,
) -> Result<(), String> {
    use crate::enterprise::policy;

    let (me_status, me_body) = api_call("GET", &format!("{url}/v1/me"), Some(token), None).await?;
    if me_status == 401 || me_status == 403 {
        let msg = api_error_msg(me_status, &me_body);
        policy::set_revoked(home, msg.clone());
        stop_all_bridges(sh).await;
        let mut g = sh.st.lock().unwrap();
        g.policy = policy::state_for(home).summary_json();
        g.seat_tier.clear();
        g.err = msg.clone();
        return Err(msg);
    }
    if !(200..300).contains(&me_status) {
        return Err(api_error_msg(me_status, &me_body));
    }
    let me: Value = serde_json::from_str(&me_body).map_err(|e| format!("parse /v1/me: {e}"))?;
    let me_hints = match policy::parse_me_hints(&me) {
        Ok(h) => h,
        Err(e) => {
            policy::set_invalid(home, e.clone());
            stop_all_bridges(sh).await;
            sh.st.lock().unwrap().policy = policy::state_for(home).summary_json();
            return Err(e);
        }
    };
    let email = me["email"].as_str().unwrap_or("").to_string();
    let tenant_name = me["tenantName"].as_str().unwrap_or("").to_string();
    let role = me["role"].as_str().unwrap_or("").to_string();
    let me_user_id = me["userId"].as_str().filter(|u| Uuid::parse_str(u).is_ok()).unwrap_or("").to_string();
    let may_create = super::enterprise_create::may_create(&me);

    // Sync `/v1/policy` right after `/v1/me` (backward-compatible on 404/501; fail-closed on 401/403 or corrupt JSON).
    match api_call("GET", &format!("{url}/v1/policy"), Some(token), None).await {
        Ok((200, pol_body)) => match policy::parse_policy_response(&pol_body) {
            Ok(resp) => {
                let resolved = policy::resolve_policy(Some(&me_hints), Some(&resp), now_ms());
                let tr = policy::set_active(home, resolved);
                if tr.vm_use_revoked {
                    stop_all_bridges(sh).await;
                }
            }
            Err(e) => {
                policy::set_invalid(home, e.clone());
                stop_all_bridges(sh).await;
            }
        },
        Ok((401 | 403, pol_body)) => {
            let msg = api_error_msg(401, &pol_body);
            policy::set_revoked(home, msg.clone());
            stop_all_bridges(sh).await;
            let mut g = sh.st.lock().unwrap();
            g.policy = policy::state_for(home).summary_json();
            g.seat_tier.clear();
            g.err = msg.clone();
            return Err(msg);
        }
        Ok((404 | 405 | 501, _)) => {
            let resolved = policy::resolve_policy(Some(&me_hints), None, now_ms());
            let tr = policy::set_active(home, resolved);
            if tr.vm_use_revoked {
                stop_all_bridges(sh).await;
            }
        }
        Ok((st, pol_body)) => {
            policy::set_unverified(home, api_error_msg(st, &pol_body));
        }
        Err(e) => {
            policy::set_unverified(home, e);
        }
    }

    let pol_state = policy::state_for(home);
    let can_vm = pol_state
        .check_capability(policy::Capability::ComputeVmUse)
        .is_ok();
    let vms: Vec<VmSummary> = if can_vm {
        let (vms_status, vms_body) =
            api_call("GET", &format!("{url}/v1/vms"), Some(token), None).await?;
        if vms_status == 401 {
            let msg = api_error_msg(vms_status, &vms_body);
            policy::set_revoked(home, msg.clone());
            stop_all_bridges(sh).await;
            return Err(msg);
        }
        if !(200..300).contains(&vms_status) {
            return Err(api_error_msg(vms_status, &vms_body));
        }
        let vms_val: Value =
            serde_json::from_str(&vms_body).map_err(|e| format!("parse /v1/vms: {e}"))?;
        let vms_arr = vms_val
            .as_array()
            .or_else(|| vms_val["vms"].as_array())
            .cloned()
            .unwrap_or_default();
        vms_arr
            .into_iter()
            .filter_map(|v| {
                let id = v["id"].as_str()?.to_string();
                Some(VmSummary {
                    id,
                    name: v["name"].as_str().unwrap_or("Remote VM").to_string(),
                    kind: v["kind"].as_str().unwrap_or("").to_string(),
                    state: v["state"].as_str().unwrap_or("unknown").to_string(),
                    tunnel_state: v["tunnelState"].as_str().unwrap_or("offline").to_string(),
                    region: v["region"].as_str().unwrap_or("").to_string(),
                    assigned_user_id: v["assignedUserId"].as_str().unwrap_or("").to_string(),
                })
            })
            .collect()
    } else {
        Vec::new()
    };

    let selected = {
        let mut g = sh.st.lock().unwrap();
        g.signed_in = true;
        g.url = url.to_string();
        g.email = email;
        g.tenant_name = tenant_name;
        g.role = role;
        g.seat_tier = pol_state
            .resolved()
            .map(|p| p.seat_tier.as_str().to_string())
            .unwrap_or_default();
        g.policy = pol_state.summary_json();
        g.vms = vms;
        g.me_user_id = me_user_id;
        g.may_create = may_create;
        g.last_refresh_at_ms = now_ms();
        g.err.clear();
        g.selected_vm.clone()
    };

    if let Some(vm_id) = selected {
        if can_vm
            && pol_state
                .check_capability(policy::Capability::SecretsRead)
                .is_ok()
        {
            let _ = refresh_vm_secrets_with(url, token, &vm_id, sh).await;
        }
    }
    Ok(())
}

async fn refresh_account(hub: &Arc<Hub>, sh: &Arc<Shared>) -> Result<(), String> {
    let Some((url, token)) = read_credentials(&hub.cfg.home)? else {
        crate::enterprise::policy::clear(&hub.cfg.home);
        {
            let mut g = sh.st.lock().unwrap();
            g.signed_in = false;
            g.email.clear();
            g.tenant_name.clear();
            g.role.clear();
            g.seat_tier.clear();
            g.policy = Value::Null;
            g.vms.clear();
        }
        crate::enterprise::policy::publish_to_hub(hub).await;
        return Ok(());
    };
    let res = refresh_account_with(&hub.cfg.home, &url, &token, sh).await;
    crate::enterprise::policy::publish_to_hub(hub).await;
    if let Err(e) = res {
        sh.st.lock().unwrap().err = e.clone();
        return Err(e);
    }
    let h = hub.clone();
    let s = sh.clone();
    tokio::spawn(async move { push_to_bridges(&h, &s).await; });
    Ok(())
}

/// Push this machine's active Enterprise credentials (`secrets/enterprise.json`) to a paired peer
/// (e.g. an Enterprise Cloud Hub that a user cannot open Settings -> Accounts on directly) over
/// the authenticated owner-only `/far/rpc` channel (`enterprise.sync`). Best-effort; never logs tokens.
pub async fn push_to_link(hub: &Arc<Hub>, link: &str) {
    let _ = push_to_link_checked(hub, link).await;
}

/// Checked version of `push_to_link` used by `home.move.preflight` and manual retry:
/// returns `Ok(true)` when the peer accepted the session and confirmed an active Enterprise policy,
/// `Ok(false)` when this hub is not enrolled in Enterprise, or `Err(reason)` when sync or policy
/// verification failed. Never logs or returns raw tokens.
pub async fn push_to_link_checked(hub: &Arc<Hub>, link: &str) -> Result<bool, String> {
    if link.is_empty() || crate::copy::on() {
        return Ok(false);
    }
    if !matches!(
        crate::enterprise::policy::state_for(&hub.cfg.home),
        crate::enterprise::policy::PolicyState::Active(_)
    ) {
        return Ok(false);
    }
    let Ok(Some((url, token))) = read_credentials(&hub.cfg.home) else {
        return Err("this computer has no saved Enterprise credentials to sync".into());
    };
    let (code, text) = hub
        .far_raw_paired(link, "enterprise.sync", &json!({"url": url, "token": token}))
        .await;
    if code == 0 {
        return Err("target did not answer Enterprise session sync (link is down)".into());
    }
    if code != 200 {
        return Err(format!(
            "Enterprise session sync refused ({code}): {}",
            text.chars().take(160).collect::<String>()
        ));
    }
    let v: Value = serde_json::from_str(&text)
        .map_err(|_| "Enterprise session sync returned invalid JSON".to_string())?;
    if v["ok"] != true {
        let err = v["error"].as_str().unwrap_or("Enterprise session sync failed");
        return Err(err.to_string());
    }
    if v["changed"] == true {
        eprintln!("enterprise: synced session to paired hub {link}");
    }
    // Verify the target's resulting policy state when reported (newer hubs always report `policy`).
    if let Some(pol) = v.get("policy") {
        let st = pol["state"].as_str().unwrap_or("");
        if !st.is_empty() && st != "active" {
            let reason = pol["reason"].as_str().unwrap_or("session is not active");
            return Err(format!("Enterprise session on target is {st}: {reason}"));
        }
    }
    Ok(true)
}

/// Summary of this hub's Enterprise policy state for `home.move.preflight`:
/// `"active"`, `"revoked"`, `"unconfigured"`, or `"none"`.
pub fn enterprise_policy_status(home: &Path) -> (&'static str, String) {
    match crate::enterprise::policy::state_for(home) {
        crate::enterprise::policy::PolicyState::Active(_) => ("active", String::new()),
        crate::enterprise::policy::PolicyState::Revoked { reason, .. } => ("revoked", reason),
        _ => {
            if read_credentials(home).ok().flatten().is_some() {
                ("unconfigured", "Enterprise credentials present but policy not yet synced".into())
            } else {
                ("none", String::new())
            }
        }
    }
}

/// Push this machine's active Enterprise session to all currently connected Enterprise Cloud Hub bridges.
pub async fn push_to_bridges(hub: &Arc<Hub>, sh: &Arc<Shared>) {
    if crate::copy::on() { return }
    let vm_ids: Vec<String> = sh.st.lock().unwrap().bridges.keys().cloned().collect();
    for vm_id in vm_ids {
        let peer_id = hub.setting(&vm_peer_key(&vm_id)).await.unwrap_or_default();
        if !peer_id.is_empty() {
            push_to_link(hub, &peer_id).await;
            super::homemove::recheck_preflight_soon(hub, &peer_id);
        }
    }
}

/// Owner-only `/far/rpc` handler for `enterprise.sync`: writes fresh Enterprise credentials from the
/// owner's signed-in machine and refreshes local policy so a headless Cloud Hub recovers from an
/// expired/revoked session automatically.
pub async fn serve_sync(hub: &Arc<Hub>, p: &Value) -> Value {
    let raw_url = p["url"].as_str().unwrap_or("");
    let token = p["token"].as_str().unwrap_or("").trim();
    let norm_url = match crate::enterprise::normalize_url(raw_url) {
        Ok(u) => u,
        Err(e) => return json!({"ok": false, "error": e}),
    };
    if token.is_empty() || token.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return json!({"ok": false, "error": "Enterprise token is empty or contains invalid characters"});
    }
    let same_creds = matches!(read_credentials(&hub.cfg.home), Ok(Some((ref u, ref t))) if u == &norm_url && t == token);
    let already_active = matches!(crate::enterprise::policy::state_for(&hub.cfg.home), crate::enterprise::policy::PolicyState::Active(_));
    if same_creds && already_active {
        return json!({"ok": true, "changed": false});
    }
    if let Err(e) = write_credentials(&hub.cfg.home, &norm_url, token) {
        return json!({"ok": false, "error": e});
    }
    crate::enterprise::policy::clear(&hub.cfg.home);
    let sh = shared();
    ensure_policy_synced(hub, &norm_url, token, &sh).await;
    sh.publish(hub).await;
    json!({
        "ok": true,
        "changed": true,
        "policy": crate::enterprise::policy::state_for(&hub.cfg.home).summary_json(),
    })
}

async fn refresh_vm_secrets_with(
    url: &str,
    token: &str,
    vm_id: &str,
    sh: &Arc<Shared>,
) -> Result<(), String> {
    let (vs_status, vs_body) =
        api_call("GET", &format!("{url}/v1/vault/secrets"), Some(token), None).await?;
    if !(200..300).contains(&vs_status) {
        return Err(api_error_msg(vs_status, &vs_body));
    }
    let vs_json: Value =
        serde_json::from_str(&vs_body).map_err(|e| format!("parse /v1/vault/secrets: {e}"))?;
    let vault_secrets: Vec<VaultSecretSummary> = vs_json
        .as_array()
        .or_else(|| vs_json["secrets"].as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| {
            let id = v["id"].as_str()?.to_string();
            Some(VaultSecretSummary {
                id,
                scope: v["scope"].as_str().unwrap_or("org").to_string(),
                name: v["name"].as_str().unwrap_or("").to_string(),
                description: v["description"].as_str().unwrap_or("").to_string(),
            })
        })
        .collect();

    let (gs_status, gs_body) =
        api_call("GET", &format!("{url}/v1/vms/{vm_id}/secrets"), Some(token), None).await?;
    if !(200..300).contains(&gs_status) {
        return Err(api_error_msg(gs_status, &gs_body));
    }
    let gs_json: Value =
        serde_json::from_str(&gs_body).map_err(|e| format!("parse /v1/vms/{vm_id}/secrets: {e}"))?;
    let grants: Vec<VmGrantSummary> = gs_json
        .as_array()
        .or_else(|| gs_json["grants"].as_array())
        .or_else(|| gs_json["secrets"].as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| {
            let secret_id = v["secretId"].as_str().or_else(|| v["id"].as_str())?.to_string();
            Some(VmGrantSummary {
                secret_id,
                name: v["name"].as_str().unwrap_or("").to_string(),
                env_name: v["envName"].as_str().unwrap_or("").to_string(),
                status: v["status"].as_str().unwrap_or("pending").to_string(),
                synced_at: v["syncedAt"]
                    .as_str()
                    .or_else(|| v["lastDeliveredAt"].as_str())
                    .map(str::to_string),
                last_error: v["lastError"].as_str().map(str::to_string),
            })
        })
        .collect();

    let mut g = sh.st.lock().unwrap();
    g.vault_secrets = vault_secrets;
    g.selected_vm = Some(vm_id.to_string());
    g.vm_grants.insert(vm_id.to_string(), grants);
    g.err.clear();
    Ok(())
}

async fn pick_login_url(url: &str, org: &str, provider: &str, redirect: &str, challenge: &str) -> Result<String, String> {
    if !org.is_empty() {
        let (status, body) = api_call(
            "GET",
            &format!("{url}/v1/auth/providers?org={}", pct_encode(org)),
            None,
            None,
        )
        .await?;
        if !(200..300).contains(&status) {
            return Err(api_error_msg(status, &body));
        }
        let parsed: Value = serde_json::from_str(&body).map_err(|e| format!("parse providers: {e}"))?;
        let providers = parsed.as_array().cloned().unwrap_or_default();
        let chosen = if !provider.is_empty() {
            providers
                .iter()
                .find(|p| p["provider"].as_str() == Some(provider))
                .or_else(|| providers.first())
        } else {
            providers.first()
        };
        let mut qs = format!(
            "org={}&desktopRedirect={}&desktopChallenge={}",
            pct_encode(org),
            pct_encode(redirect),
            pct_encode(challenge)
        );
        if let Some(idp) = chosen.and_then(|p| p["id"].as_str()).filter(|s| !s.is_empty()) {
            qs.push_str(&format!("&idpId={}", pct_encode(idp)));
        } else if !provider.is_empty() {
            qs.push_str(&format!("&provider={}", pct_encode(provider)));
        }
        Ok(format!("{url}/v1/auth/oauth/start?{qs}"))
    } else {
        let prov = match provider {
            "google" => "google",
            _ => "github",
        };
        Ok(format!(
            "{url}/v1/signup/start?provider={prov}&intent=login&desktopRedirect={}&desktopChallenge={}",
            pct_encode(redirect),
            pct_encode(challenge)
        ))
    }
}

async fn finish_pkce_callback(
    listener: TcpListener,
    mut cancel_rx: oneshot::Receiver<()>,
    hub: Arc<Hub>,
    sh: Arc<Shared>,
    url: String,
    org: String,
    verifier: String,
) {
    let accept_res = tokio::select! {
        _ = &mut cancel_rx => { return; }
        _ = tokio::time::sleep(LOGIN_TIMEOUT) => {
            {
                let mut g = sh.st.lock().unwrap();
                g.login = None;
                g.err = "Enterprise sign-in timed out".into();
            }
            sh.publish(&hub).await;
            return;
        }
        res = listener.accept() => res,
    };

    let Ok((mut stream, _)) = accept_res else {
        {
            let mut g = sh.st.lock().unwrap();
            g.login = None;
            g.err = "Enterprise sign-in callback listener closed".into();
        }
        sh.publish(&hub).await;
        return;
    };

    let mut req_line = String::new();
    let mut reader = BufReader::new(&mut stream);
    let _ = reader.read_line(&mut req_line).await;
    let target = req_line.split_whitespace().nth(1).unwrap_or("");
    let query = target.split_once('?').map_or("", |(_, q)| q);
    let mut code = None;
    let mut oauth_err = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "code" => code = Some(pct_decode(v)),
                "error" | "error_description" => {
                    if oauth_err.is_none() {
                        oauth_err = Some(pct_decode(v));
                    }
                }
                _ => {}
            }
        }
    }

    let reply_html = if code.is_some() {
        "<!doctype html><html><body><h2>Signed in to Backplane Enterprise</h2><p>You may close this tab and return to Backplane.</p></body></html>"
    } else {
        "<!doctype html><html><body><h2>Sign-in did not complete</h2><p>Return to Backplane to retry.</p></body></html>"
    };
    let status_line = if code.is_some() { "200 OK" } else { "400 Bad Request" };
    let http_resp = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply_html}",
        reply_html.len()
    );
    let _ = stream.write_all(http_resp.as_bytes()).await;
    let _ = stream.shutdown().await;

    let Some(auth_code) = code.filter(|c| !c.trim().is_empty()) else {
        {
            let mut g = sh.st.lock().unwrap();
            g.login = None;
            g.err = oauth_err.unwrap_or_else(|| "Sign-in callback did not receive a code".into());
        }
        sh.publish(&hub).await;
        return;
    };

    let device_name = hostname();
    let exchange = json!({
        "code": auth_code,
        "codeVerifier": verifier,
        "deviceName": device_name,
    });
    let res = api_call("POST", &format!("{url}/v1/auth/desktop/token"), None, Some(&exchange)).await;
    match res {
        Ok((st, body)) if (200..300).contains(&st) => {
            let parsed: Result<Value, _> = serde_json::from_str(&body);
            let tok = parsed
                .ok()
                .and_then(|v| v["token"].as_str().map(str::to_string))
                .unwrap_or_default();
            if tok.is_empty() {
                {
                    let mut g = sh.st.lock().unwrap();
                    g.login = None;
                    g.err = "Enterprise token exchange returned no token".into();
                }
                sh.publish(&hub).await;
                return;
            }
            if let Err(e) = write_credentials(&hub.cfg.home, &url, &tok) {
                {
                    let mut g = sh.st.lock().unwrap();
                    g.login = None;
                    g.err = e;
                }
                sh.publish(&hub).await;
                return;
            }
            {
                let mut g = sh.st.lock().unwrap();
                g.login = None;
                g.org = org;
                g.note = "Signed in to Backplane Enterprise.".into();
                g.err.clear();
            }
            let _ = refresh_account_with(&hub.cfg.home, &url, &tok, &sh).await;
            crate::enterprise::policy::publish_to_hub(&hub).await;
            let _ = settings_backup::sync(&hub).await;
            if crate::enterprise::policy::check_capability(
                &hub.cfg.home,
                crate::enterprise::policy::Capability::MachinesPair,
            )
            .is_ok()
            {
                super::enterprise_autolink::ensure_started(&hub, &sh).await;
            }
            if let Some(ent) = crate::enterprise::get() {
                ent.notify_external_change().await;
            }
        }
        Ok((st, body)) => {
            let mut g = sh.st.lock().unwrap();
            g.login = None;
            g.err = api_error_msg(st, &body);
        }
        Err(e) => {
            let mut g = sh.st.lock().unwrap();
            g.login = None;
            g.err = e;
        }
    }
    sh.publish(&hub).await;
    hub.push_all(&json!({"t": "enterprise"}));
}

async fn stop_bridge_for(sh: &Arc<Shared>, vm_id: &str) {
    let stop_tx = {
        let mut g = sh.st.lock().unwrap();
        g.bridges.remove(vm_id).and_then(|mut b| b.stop_tx.take())
    };
    if let Some(tx) = stop_tx {
        let _ = tx.send(());
    }
}

async fn stop_all_bridges(sh: &Arc<Shared>) {
    let stops: Vec<oneshot::Sender<()>> = {
        let mut g = sh.st.lock().unwrap();
        g.bridges
            .drain()
            .filter_map(|(_, mut b)| b.stop_tx.take())
            .collect()
    };
    for tx in stops {
        let _ = tx.send(());
    }
}

#[derive(Debug, PartialEq, Eq)]
enum EscrowOutcome {
    Code(String, String),
    Unavailable,
    Cancelled,
}

async fn request_escrow_code(
    url: &str,
    token: &str,
    vm_id: &str,
    is_still_active: impl Fn() -> bool,
) -> Result<EscrowOutcome, String> {
    let base = format!("{url}/v1/vms/{vm_id}/pairing");
    let (st, body) = api_call("POST", &base, Some(token), None).await?;
    if st == 404 {
        return Ok(EscrowOutcome::Unavailable);
    }
    if !(200..300).contains(&st) {
        return Err(api_error_msg(st, &body));
    }
    let parsed: Value =
        serde_json::from_str(&body).map_err(|e| format!("invalid pairing response: {e}"))?;
    let exchange_id = parsed["id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Pairing escrow response missing exchange id".to_string())?
        .to_string();

    let status_url = format!("{base}?id={}", pct_encode(&exchange_id));
    let poll_every = if cfg!(test) {
        Duration::from_millis(20)
    } else {
        Duration::from_secs(1)
    };
    for _ in 0..45 {
        if !is_still_active() {
            return Ok(EscrowOutcome::Cancelled);
        }
        let (st, body) = api_call("GET", &status_url, Some(token), None).await?;
        if !(200..300).contains(&st) {
            return Err(api_error_msg(st, &body));
        }
        let v: Value = serde_json::from_str(&body)
            .map_err(|e| format!("invalid pairing status JSON: {e}"))?;
        match v["state"].as_str() {
            Some("code") => {
                let code = v["code"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "Pairing escrow returned an empty code".to_string())?
                    .to_string();
                return Ok(EscrowOutcome::Code(exchange_id, code));
            }
            Some("wanted") => tokio::time::sleep(poll_every).await,
            _ => return Err("Pairing request was interrupted or expired".into()),
        }
    }
    Err("Remote hub did not publish a pairing code in time (ensure bp-vm-pairing.service is running on the VM)".into())
}

async fn deposit_escrow_check(
    url: &str,
    token: &str,
    vm_id: &str,
    exchange_id: &str,
    check: &str,
) -> Result<(), String> {
    let check_url = format!("{url}/v1/vms/{vm_id}/pairing/check");
    let (st, body) = api_call(
        "PUT",
        &check_url,
        Some(token),
        Some(&json!({"id": exchange_id, "check": check})),
    )
    .await?;
    if !(200..300).contains(&st) {
        return Err(api_error_msg(st, &body));
    }
    Ok(())
}

fn vm_port_key(vm_id: &str) -> String {
    format!("enterprise.vm.port.{vm_id}")
}

fn vm_peer_key(vm_id: &str) -> String {
    format!("enterprise.vm.peer.{vm_id}")
}

fn preferred_vm_port(vm_id: &str) -> u16 {
    if let Ok(u) = Uuid::parse_str(vm_id) {
        return 41000 + (u.as_u128() % 9000) as u16;
    }
    let digest = Sha256::digest(format!("bp-ent-vm-port:{vm_id}").as_bytes());
    41000 + (u16::from_be_bytes([digest[0], digest[1]]) % 9000)
}

async fn save_vm_setting(hub: &Arc<Hub>, key: &str, value: &str) {
    let ev = json!({"$": "SettingSet", "key": key, "value": value, "at": now_ms() / 1000});
    let _ = hub.commit(&ev).await;
}

fn set_bridge_pair_state(
    sh: &Arc<Shared>,
    bridge_gen: u64,
    vm_id: &str,
    bridge_url: &str,
    status: &str,
    last_error: Option<String>,
    note: Option<String>,
) {
    let mut g = sh.st.lock().unwrap();
    let matches = g.bridges.get(vm_id).is_some_and(|b| {
        b.gen == bridge_gen && b.vm_id == vm_id && b.peer_listen == bridge_url
    });
    if !matches {
        return;
    }
    if let Some(b) = g.bridges.get_mut(vm_id) {
        b.status = status.into();
        if let Some(e) = last_error {
            b.last_error = redact_enterprise_tokens(&e);
        }
    }
    if let Some(n) = note {
        g.note = n;
    }
}

async fn auto_pair_bridge(
    hub: Arc<Hub>,
    sh: Arc<Shared>,
    bridge_gen: u64,
    url: String,
    token: String,
    vm_id: String,
    peer_listen: String,
) {
    let bridge_url = format!("http://{peer_listen}");
    let still_active = || {
        let g = sh.st.lock().unwrap();
        g.bridges
            .get(&vm_id)
            .is_some_and(|b| b.gen == bridge_gen && b.vm_id == vm_id && b.peer_listen == bridge_url)
    };
    let Some(peering) = super::start::peering() else {
        return;
    };

    let mut bridge_up = false;
    for _ in 0..120 {
        if !still_active() {
            return;
        }
        if matches!(
            api_call("GET", &format!("{bridge_url}/hello"), None, None).await,
            Ok((200, _))
        ) {
            bridge_up = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    if !bridge_up && still_active() {
        set_bridge_pair_state(&sh,bridge_gen,&vm_id,&bridge_url,"failed",Some("The Cloud Hub did not answer in time.".into()),None);
        sh.publish(&hub).await;
    }
    if !bridge_up || !still_active() {
        return;
    }

    let target_hp = super::machines::hostport(&bridge_url);
    let saved_peer = hub.setting(&vm_peer_key(&vm_id)).await.unwrap_or_default();
    if !saved_peer.is_empty()
        && peering.table.with(|t| {
            t.live()
                .iter()
                .any(|x| x.id == saved_peer && super::machines::hostport(&x.url) == target_hp)
        })
    {
        set_bridge_pair_state(&sh, bridge_gen, &vm_id, &bridge_url, "paired", Some(String::new()), None);
        sh.publish(&hub).await;
        push_to_link(&hub, &saved_peer).await;
        return;
    }

    set_bridge_pair_state(&sh, bridge_gen, &vm_id, &bridge_url, "pairing", Some(String::new()), None);
    sh.publish(&hub).await;

    let (exchange_id, code) = match request_escrow_code(&url, &token, &vm_id, still_active).await {
        Ok(EscrowOutcome::Code(id, code)) => (id, code),
        Ok(EscrowOutcome::Unavailable) => {
            set_bridge_pair_state(
                &sh,
                bridge_gen,
                &vm_id,
                &bridge_url,
                "connected",
                Some("Automatic pairing unavailable (VM not assigned or server predates pairing)".into()),
                None,
            );
            sh.publish(&hub).await;
            return;
        }
        Ok(EscrowOutcome::Cancelled) => return,
        Err(e) => {
            set_bridge_pair_state(&sh, bridge_gen, &vm_id, &bridge_url, "connected", Some(e), None);
            sh.publish(&hub).await;
            return;
        }
    };

    let pair_res = peering.pair_over_link(&hub, &bridge_url, &code).await;
    drop(code);
    let (attempt_id, check_code) = match pair_res {
        Ok(res) => res,
        Err(e) => {
            set_bridge_pair_state(&sh, bridge_gen, &vm_id, &bridge_url, "connected", Some(e), None);
            sh.publish(&hub).await;
            return;
        }
    };

    if let Err(e) = deposit_escrow_check(&url, &token, &vm_id, &exchange_id, &check_code).await {
        set_bridge_pair_state(&sh, bridge_gen, &vm_id, &bridge_url, "connected", Some(e), None);
        sh.publish(&hub).await;
        return;
    }

    for _ in 0..120 {
        if !still_active() {
            return;
        }
        let st = peering.attempt(&attempt_id);
        match st["state"].as_str() {
            Some("linked") => {
                let synced_peer = peering.table.with(|t| {
                    t.live()
                        .iter()
                        .find(|x| super::machines::hostport(&x.url) == target_hp)
                        .map(|x| x.id.clone())
                });
                if let Some(peer_id) = &synced_peer {
                    save_vm_setting(&hub, &vm_peer_key(&vm_id), peer_id).await;
                }
                let name = st["name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("remote hub");
                set_bridge_pair_state(
                    &sh,
                    bridge_gen,
                    &vm_id,
                    &bridge_url,
                    "paired",
                    Some(String::new()),
                    Some(format!("Paired with {name} over reverse link.")),
                );
                sh.publish(&hub).await;
                if let Some(peer_id) = &synced_peer {
                    push_to_link(&hub, peer_id).await;
                }
                return;
            }
            Some("refused") | Some("failed") => {
                let err = st["error"]
                    .as_str()
                    .unwrap_or("Remote hub pairing did not complete")
                    .to_string();
                set_bridge_pair_state(&sh, bridge_gen, &vm_id, &bridge_url, "connected", Some(err), None);
                sh.publish(&hub).await;
                return;
            }
            _ => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    }
    set_bridge_pair_state(
        &sh,
        bridge_gen,
        &vm_id,
        &bridge_url,
        "connected",
        Some("Timed out waiting for remote hub pairing approval".into()),
        None,
    );
    sh.publish(&hub).await;
}

async fn allocate_peer_listen_for_vm(hub: &Arc<Hub>, vm_id: &str) -> Result<String, String> {
    let saved_port = hub
        .setting(&vm_port_key(vm_id))
        .await
        .and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|&p| p >= 1024);
    let has_saved_peer = hub
        .setting(&vm_peer_key(vm_id))
        .await
        .is_some_and(|s| !s.trim().is_empty());

    if let Some(port) = saved_port {
        let addr = format!("127.0.0.1:{port}");
        match TcpListener::bind(&addr).await {
            Ok(l) => {
                return Ok(l.local_addr().map(|a| a.to_string()).unwrap_or(addr));
            }
            Err(e) if has_saved_peer => {
                return Err(format!(
                    "Local bridge port {addr} for this VM is in use ({e}); free it before reconnecting"
                ));
            }
            Err(_) => {}
        }
    }

    let pref = preferred_vm_port(vm_id);
    let pref_addr = format!("127.0.0.1:{pref}");
    let pref_url = format!("http://{pref_addr}");
    let pref_taken_by_peer = super::start::peering().is_some_and(|p| {
        let hp = super::machines::hostport(&pref_url);
        p.table
            .with(|t| t.live().iter().any(|x| super::machines::hostport(&x.url) == hp))
    });
    let chosen = if !pref_taken_by_peer {
        if let Ok(l) = TcpListener::bind(&pref_addr).await {
            l.local_addr().map(|a| a.to_string()).unwrap_or(pref_addr)
        } else {
            let l = TcpListener::bind("127.0.0.1:0")
                .await
                .map_err(|e| format!("allocate local bridge port: {e}"))?;
            let addr = l.local_addr().map_err(|e| format!("read bridge port: {e}"))?;
            addr.to_string()
        }
    } else {
        let l = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("allocate local bridge port: {e}"))?;
        let addr = l.local_addr().map_err(|e| format!("read bridge port: {e}"))?;
        addr.to_string()
    };
    if let Some((_, p)) = chosen.rsplit_once(':') {
        save_vm_setting(hub, &vm_port_key(vm_id), p).await;
    }
    Ok(chosen)
}

/// `POST /v1/vms` for the signed-in person, at most one at a time on this hub (checked and set under one lock), answering the
/// new or adopted hub's id. A 409 means the person already has a hub of that name (the relay keys names by assignee): that hub is
/// refreshed and adopted, never a second one made under another name, so two devices pressing Create at once leave one hub.
async fn create_hub_single_flight(hub: &Arc<Hub>, sh: &Arc<Shared>, url: &str, token: &str) -> Result<String, String> {
    use super::enterprise_create as ec;
    // a cold cache (just signed in) could miss a hub of the person's under another name: look again when it is older than 10 s
    let stale = { let g = sh.st.lock().unwrap(); !g.creating && now_ms().saturating_sub(g.last_refresh_at_ms) > 10_000 };
    if stale { let _ = refresh_account_with(&hub.cfg.home, url, token, sh).await; }
    let (user_id, may) = {
        let mut g = sh.st.lock().unwrap();
        if g.creating {
            return Err("A Cloud Hub is already being created.".into());
        }
        // a stale view or an older client may still offer Create: a hub of the person's (any name) is connected to, never a second made
        let me = g.me_user_id.clone();
        if let Some(v) = g.vms.iter().find(|v| {
            let vm = ec::Vm { id: &v.id, name: &v.name, kind: &v.kind, state: &v.state, tunnel: &v.tunnel_state, assignee: &v.assigned_user_id };
            vm.live_cloud() && !me.is_empty() && vm.assignee == me
        }) {
            return Ok(v.id.clone());
        }
        g.creating = true;
        g.create_error.clear();
        if g.onboard_started_ms == 0 { g.onboard_started_ms = now_ms(); }
        (me, g.may_create)
    };
    // cleared however this ends, also when the press's future is dropped mid-POST (a client gone, the hub stopping)
    struct Latch(Arc<Shared>);
    impl Drop for Latch {
        fn drop(&mut self) { self.0.st.lock().unwrap_or_else(|e| e.into_inner()).creating = false; }
    }
    let latch = Latch(sh.clone());
    sh.publish(hub).await;
    let r = async {
        if !may {
            return Err(ec::create_error(403, "").0);
        }
        let name = ec::BASE_NAME;
        let body = ec::create_body(name, &json!({"userId": user_id}))
            .ok_or_else(|| "Backplane Enterprise did not say who is signed in. Sign in again, then create the Cloud Hub.".to_string())?;
        let (status, resp) = match api_call("POST", &format!("{url}/v1/vms"), Some(token), Some(&body)).await {
            Ok(x) => x,
            Err(e) => return Err(format!("{} ({})", ec::create_error(0, "").0, redact_enterprise_tokens(&e))),
        };
        if (200..300).contains(&status) {
            let v: Value = serde_json::from_str(&resp).map_err(|e| format!("parse /v1/vms: {e}"))?;
            let id = v["id"].as_str().unwrap_or("").to_string();
            let _ = refresh_account_with(&hub.cfg.home, url, token, sh).await;
            return parse_uuid(&id, "VM id");
        }
        if status == 409 {
            let _ = refresh_account_with(&hub.cfg.home, url, token, sh).await;
            let g = sh.st.lock().unwrap();
            let listed: Vec<ec::Vm> = g.vms.iter().map(|v| ec::Vm { id: &v.id, name: &v.name, kind: &v.kind, state: &v.state, tunnel: &v.tunnel_state, assignee: &v.assigned_user_id }).collect();
            // adopt the person's own hub of that name, or stop: never a second POST under another name
            return ec::adopt_on_conflict(name, &user_id, &listed).map(str::to_string).ok_or_else(|| ec::create_error(409, "").0);
        }
        let msg = serde_json::from_str::<Value>(&resp).ok().and_then(|v| v["error"]["message"].as_str().or_else(|| v["message"].as_str()).map(str::to_string)).unwrap_or_default();
        Err(ec::create_error(status, &msg).0)
    }
    .await;
    drop(latch);
    if let Err(e) = &r { sh.st.lock().unwrap().create_error = redact_enterprise_tokens(e); }
    sh.publish(hub).await;
    r
}

pub async fn act(
    hub: &Arc<Hub>,
    sh: &Arc<Shared>,
    action: &str,
    value: &str,
    fields: &Value,
) -> Result<Value, String> {
    match action {
        "enterprise-login" => {
            if copy::on() {
                return Err(copy::refusal("enterprise"));
            }
            {
                let mut g = sh.st.lock().unwrap();
                if g.onboard_started_ms == 0 { g.onboard_started_ms = now_ms(); }
            }
            let url = normalize_enterprise_url(fields["ent_url"].as_str().unwrap_or(""))?;
            let org = fields["ent_org"].as_str().unwrap_or("").trim().to_string();
            let verifier = URL_SAFE_NO_PAD.encode(urandom(32));
            let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .map_err(|e| format!("bind sign-in callback listener: {e}"))?;
            let port = listener
                .local_addr()
                .map_err(|e| format!("read callback port: {e}"))?
                .port();
            let redirect = format!("http://127.0.0.1:{port}/callback");
            let start_url = pick_login_url(&url, &org, value.trim(), &redirect, &challenge).await?;

            // Cancel any in-flight login attempt before starting a new one.
            let prev_cancel = sh
                .st
                .lock()
                .unwrap()
                .login
                .take()
                .and_then(|mut l| l.cancel_tx.take());
            if let Some(tx) = prev_cancel {
                let _ = tx.send(());
            }

            let (cancel_tx, cancel_rx) = oneshot::channel();
            {
                let mut g = sh.st.lock().unwrap();
                g.url = url.clone();
                g.org = org.clone();
                g.err.clear();
                g.login = Some(PendingLogin {
                    url: start_url.clone(),
                    started_at: now_ms(),
                    cancel_tx: Some(cancel_tx),
                });
            }
            let h = hub.clone();
            let s = sh.clone();
            tokio::spawn(async move {
                finish_pkce_callback(listener, cancel_rx, h, s, url, org, verifier).await;
            });
            Ok(json!({"url": start_url}))
        }
        "enterprise-login-cancel" => {
            let cancel_tx = sh
                .st
                .lock()
                .unwrap()
                .login
                .take()
                .and_then(|mut l| l.cancel_tx.take());
            if let Some(tx) = cancel_tx {
                let _ = tx.send(());
            }
            sh.st.lock().unwrap().err.clear();
            Ok(json!({}))
        }
        "enterprise-token" => {
            if copy::on() {
                return Err(copy::refusal("enterprise"));
            }
            let url = normalize_enterprise_url(fields["ent_url"].as_str().unwrap_or(""))?;
            let tok = fields["ent_token"].as_str().unwrap_or("").trim();
            if tok.is_empty() || !tok.starts_with("bpe_") || tok.bytes().any(|b| b <= 0x20 || b == 0x7f) {
                let msg = "Enter a valid Backplane Enterprise API token (bpe_...)".to_string();
                sh.st.lock().unwrap().err = msg.clone();
                return Err(msg);
            }
            refresh_account_with(&hub.cfg.home, &url, tok, sh).await.map_err(|e| {
                sh.st.lock().unwrap().err = e.clone();
                e
            })?;
            write_credentials(&hub.cfg.home, &url, tok)?;
            crate::enterprise::policy::publish_to_hub(hub).await;
            sh.st.lock().unwrap().note = "Connected to Backplane Enterprise.".into();
            let _ = settings_backup::sync(hub).await;
            if crate::enterprise::policy::check_capability(
                &hub.cfg.home,
                crate::enterprise::policy::Capability::MachinesPair,
            )
            .is_ok()
            {
                super::enterprise_autolink::ensure_started(hub, sh).await;
            }
            if let Some(ent) = crate::enterprise::get() {
                ent.notify_external_change().await;
            }
            hub.push_all(&json!({"t": "enterprise"}));
            Ok(json!({}))
        }
        "enterprise-refresh" => {
            if copy::on() {
                return Err(copy::refusal("enterprise"));
            }
            refresh_account(hub, sh).await?;
            Ok(json!({}))
        }
        "enterprise-logout" => {
            stop_all_bridges(sh).await;
            super::enterprise_autolink::unlink_and_stop(hub, sh, false).await;
            if let Ok(Some((url, token))) = read_credentials(&hub.cfg.home) {
                if !copy::on() {
                    let _ = api_call("POST", &format!("{url}/v1/auth/logout"), Some(&token), None).await;
                }
            }
            clear_credentials(&hub.cfg.home)?;
            crate::enterprise::policy::clear(&hub.cfg.home);
            crate::enterprise::policy::publish_to_hub(hub).await;
            {
                let mut g = sh.st.lock().unwrap();
                let cancel_tx = g.login.take().and_then(|mut l| l.cancel_tx.take());
                if let Some(tx) = cancel_tx {
                    let _ = tx.send(());
                }
                g.signed_in = false;
                g.email.clear();
                g.tenant_name.clear();
                g.role.clear();
                g.seat_tier.clear();
                g.policy = Value::Null;
                g.vms.clear();
                g.vault_secrets.clear();
                g.vm_grants.clear();
                g.selected_vm = None;
                g.last_refresh_at_ms = 0;
                g.refresh_in_flight = false;
                g.note.clear();
                g.err.clear();
                g.me_user_id.clear();
                g.may_create = false;
                g.create_error.clear();
                g.onboard_started_ms = 0;
            }
            if let Some(ent) = crate::enterprise::get() {
                ent.notify_external_change().await;
            }
            hub.push_all(&json!({"t": "enterprise"}));
            Ok(json!({}))
        }
        // Only the person's own press makes a Cloud Hub (it spends the organization's compute): never a retry loop, a wake or a reconnect.
        "enterprise-vm-create" => {
            if copy::on() {
                return Err(copy::refusal("enterprise"));
            }
            let (url, token) = read_credentials(&hub.cfg.home)?
                .ok_or_else(|| "Sign in to Backplane Enterprise first".to_string())?;
            let vm_id = create_hub_single_flight(hub, sh, &url, &token).await?;
            // a hub of the person's: connecting wakes it, bridges and pairs this computer
            Box::pin(act(hub, sh, "enterprise-vm-connect", &vm_id, &json!({}))).await
        }
        "enterprise-vm-connect" => {
            if copy::on() {
                return Err(copy::refusal("enterprise"));
            }
            let vm_id = parse_uuid(value, "VM id")?;
            let (url, token) = read_credentials(&hub.cfg.home)?
                .ok_or_else(|| "Sign in to Backplane Enterprise first".to_string())?;
            stop_bridge_for(sh, &vm_id).await;
            let vm_name = {
                let g = sh.st.lock().unwrap();
                g.vms
                    .iter()
                    .find(|v| v.id == vm_id)
                    .map(|v| v.name.clone())
                    .unwrap_or_else(|| "Remote VM".into())
            };
            let (stop_tx, mut stop_rx) = oneshot::channel();
            let bridge_gen = {
                let mut g = sh.st.lock().unwrap();
                g.next_bridge_gen += 1;
                let bg = g.next_bridge_gen;
                g.bridges.insert(
                    vm_id.clone(),
                    BridgeProcess {
                        gen: bg,
                        vm_id: vm_id.clone(),
                        vm_name,
                        peer_listen: String::new(),
                        status: "connecting".into(),
                        last_error: String::new(),
                        stop_tx: Some(stop_tx),
                    },
                );
                g.err.clear();
                bg
            };

            sh.publish(hub).await;
            let prepare = async {
            ensure_policy_synced(hub, &url, &token, sh).await;
            if let Err(denial) = crate::enterprise::policy::check_capability(
                &hub.cfg.home,
                crate::enterprise::policy::Capability::ComputeVmUse,
            ) {
                sh.st.lock().unwrap().err = denial.message.clone();
                return Err(denial.message);
            }
            // the wake's own answer is the reason the person needs (no plan, no access, hub gone, server unreachable),
            // not a pairing timeout a minute later
            let wake = api_call(
                "POST",
                &format!("{url}/v1/vms/{vm_id}/wake"),
                Some(&token),
                None,
            )
            .await;
            if let Some(why) = wake_refusal(&wake) {
                sh.st.lock().unwrap().err = why.clone();
                return Err(why);
            }
            let _ = refresh_account_with(&hub.cfg.home, &url, &token, sh).await;
            crate::enterprise::policy::publish_to_hub(hub).await;
            if let Err(denial) = crate::enterprise::policy::check_capability(
                &hub.cfg.home,
                crate::enterprise::policy::Capability::ComputeVmUse,
            ) {
                sh.st.lock().unwrap().err = denial.message.clone();
                return Err(denial.message);
            }


            let peer_listen = allocate_peer_listen_for_vm(hub, &vm_id).await?;
            let local_hub = hub_local_url(hub);
            let cli = resolve_cloud_cli();
            let relay_bin = cli.bin.clone();
            let token_file = secret_path(&hub.cfg.home);

            let mut cmd = tokio_cmd(Kind::Net, &relay_bin);
            cmd.args(cli.head(CloudCmd::Connect));
            cmd.args([
                "--api-url",
                &url,
                cli.vm_flag(),
                &vm_id,
                "--token-file",
                &token_file.to_string_lossy(),
                "--local-hub",
                &local_hub,
                "--peer-listen",
                &peer_listen,
            ]);
            if let Ok(ca) = std::env::var("BP_ENT_CA_CERT") {
                if !ca.trim().is_empty() {
                    cmd.args(["--ca-cert", ca.trim()]);
                }
            }
            cmd.kill_on_drop(true).stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());

            let child = cmd
                .spawn()
                .map_err(|e| format!("start remote hub bridge ({relay_bin}): {e}"))?;

                Ok::<_, String>((child,peer_listen))
            };
            let result = tokio::select! {
                _ = &mut stop_rx => return Ok(json!({})),
                result = prepare => result,
            };
            let (mut child, peer_listen) = match result {
                Ok(pair) => pair,
                Err(error) => {
                    set_bridge_pair_state(sh,bridge_gen,&vm_id,"","failed",Some(error.clone()),None);
                    sh.publish(hub).await;
                    return Err(error);
                }
            };
            {
                let mut state = sh.st.lock().unwrap();
                let Some(bridge) = state.bridges.get_mut(&vm_id).filter(|b| b.gen == bridge_gen) else { return Ok(json!({})); };
                bridge.peer_listen = format!("http://{peer_listen}");
            }
            let h = hub.clone();
            let s = sh.clone();
            let vm_id_owned = vm_id.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = &mut stop_rx => {
                        let _ = child.kill().await;
                        let _ = child.wait().await;
                    }
                    res = child.wait() => {
                        let msg = match res {
                            Ok(st) if st.success() => String::new(),
                            Ok(st) => match st.code() {
                                Some(code) => format!("Remote hub bridge exited (code {code})"),
                                None => "Remote hub bridge stopped by signal".into(),
                            },
                            Err(_) => "Remote hub bridge failed to wait for exit".into(),
                        };
                        {
                            let mut g = s.st.lock().unwrap();
                            if g.bridges
                                .get(&vm_id_owned)
                                .is_some_and(|b| b.gen == bridge_gen)
                            {
                                if let Some(b) = g.bridges.get_mut(&vm_id_owned) { b.status = "failed".into(); b.last_error = if msg.is_empty() { "Cloud Hub disconnected".into() } else { msg }; }
                            }
                        }
                        s.publish(&h).await;
                    }
                }
            });

            tokio::spawn(auto_pair_bridge(
                hub.clone(),
                sh.clone(),
                bridge_gen,
                url,
                token,
                vm_id.clone(),
                peer_listen.clone(),
            ));

            Ok(json!({"peerListen": format!("http://{peer_listen}"), "vmId": vm_id}))
        }
        "enterprise-vm-disconnect" => {
            let target = value.trim();
            if target.is_empty() {
                stop_all_bridges(sh).await;
            } else {
                stop_bridge_for(sh, target).await;
            }
            Ok(json!({}))
        }
        "enterprise-vm-stop" => {
            if copy::on() {
                return Err(copy::refusal("enterprise"));
            }
            let vm_id = parse_uuid(value, "VM id")?;
            let (url, token) = read_credentials(&hub.cfg.home)?
                .ok_or_else(|| "Sign in to Backplane Enterprise first".to_string())?;
            ensure_policy_synced(hub, &url, &token, sh).await;
            let pol = crate::enterprise::policy::state_for(&hub.cfg.home);
            if pol.check_capability(crate::enterprise::policy::Capability::ComputeVmManage).is_err() {
                if let Err(denial) = pol.check_capability(crate::enterprise::policy::Capability::ComputeVmUse) {
                    sh.st.lock().unwrap().err = denial.message.clone();
                    return Err(denial.message);
                }
            }
            let attached = sh.st.lock().unwrap().bridges.contains_key(&vm_id);
            if attached {
                stop_bridge_for(sh, &vm_id).await;
            }
            let (st, body) = api_call(
                "POST",
                &format!("{url}/v1/vms/{vm_id}/stop"),
                Some(&token),
                None,
            )
            .await?;
            if st == 401 {
                let msg = api_error_msg(st, &body);
                crate::enterprise::policy::set_revoked(&hub.cfg.home, msg.clone());
                stop_bridges_on_policy_drop(hub, sh).await;
                crate::enterprise::policy::publish_to_hub(hub).await;
                return Err(msg);
            }
            if !(200..300).contains(&st) {
                let msg = api_error_msg(st, &body);
                sh.st.lock().unwrap().err = msg.clone();
                return Err(msg);
            }
            let _ = refresh_account_with(&hub.cfg.home, &url, &token, sh).await;
            crate::enterprise::policy::publish_to_hub(hub).await;
            Ok(json!({}))
        }
        "enterprise-vm-secrets" => {
            if copy::on() {
                return Err(copy::refusal("enterprise"));
            }
            let vm_id = parse_uuid(value, "VM id")?;
            let (url, token) = read_credentials(&hub.cfg.home)?
                .ok_or_else(|| "Sign in to Backplane Enterprise first".to_string())?;
            ensure_policy_synced(hub, &url, &token, sh).await;
            let pol = crate::enterprise::policy::state_for(&hub.cfg.home);
            for cap in [
                crate::enterprise::policy::Capability::ComputeVmUse,
                crate::enterprise::policy::Capability::SecretsRead,
            ] {
                if let Err(denial) = pol.check_capability(cap) {
                    sh.st.lock().unwrap().err = denial.message.clone();
                    return Err(denial.message);
                }
            }
            refresh_vm_secrets_with(&url, &token, &vm_id, sh).await.map_err(|e| {
                sh.st.lock().unwrap().err = e.clone();
                e
            })?;
            Ok(json!({}))
        }
        "enterprise-vm-secret-grant" | "enterprise-vm-secret-revoke" => {
            if copy::on() {
                return Err(copy::refusal("enterprise"));
            }
            let (raw_vm, raw_secret) = value
                .split_once(':')
                .ok_or_else(|| "expected <vmId>:<secretId>".to_string())?;
            let vm_id = parse_uuid(raw_vm, "VM id")?;
            let secret_id = parse_uuid(raw_secret, "secret id")?;
            let (url, token) = read_credentials(&hub.cfg.home)?
                .ok_or_else(|| "Sign in to Backplane Enterprise first".to_string())?;
            ensure_policy_synced(hub, &url, &token, sh).await;
            let pol = crate::enterprise::policy::state_for(&hub.cfg.home);
            if let Err(denial) = pol.check_capability(crate::enterprise::policy::Capability::ComputeVmUse) {
                sh.st.lock().unwrap().err = denial.message.clone();
                return Err(denial.message);
            }
            let secret_cap = if action == "enterprise-vm-secret-grant" {
                crate::enterprise::policy::Capability::SecretsInject
            } else {
                crate::enterprise::policy::Capability::SecretsRead
            };
            if pol.check_capability(crate::enterprise::policy::Capability::SecretsManage).is_err() {
                if let Err(denial) = pol.check_capability(secret_cap) {
                    sh.st.lock().unwrap().err = denial.message.clone();
                    return Err(denial.message);
                }
            }
            let method = if action == "enterprise-vm-secret-grant" {
                "PUT"
            } else {
                "DELETE"
            };
            let (st, body) = api_call(
                method,
                &format!("{url}/v1/vms/{vm_id}/secrets/{secret_id}"),
                Some(&token),
                None,
            )
            .await?;
            if st == 401 {
                let msg = api_error_msg(st, &body);
                crate::enterprise::policy::set_revoked(&hub.cfg.home, msg.clone());
                stop_bridges_on_policy_drop(hub, sh).await;
                crate::enterprise::policy::publish_to_hub(hub).await;
                return Err(msg);
            }
            if !(200..300).contains(&st) {
                let msg = api_error_msg(st, &body);
                sh.st.lock().unwrap().err = msg.clone();
                return Err(msg);
            }
            refresh_vm_secrets_with(&url, &token, &vm_id, sh).await?;
            Ok(json!({}))
        }
        "enterprise-autolink-reconnect" if super::enterprise_autolink::enabled_for(sh) => {
            if let Ok(Some((url, token))) = read_credentials(&hub.cfg.home) {
                ensure_policy_synced(hub, &url, &token, sh).await;
            }
            if let Err(denial) = crate::enterprise::policy::check_capability(
                &hub.cfg.home,
                crate::enterprise::policy::Capability::MachinesPair,
            ) {
                sh.st.lock().unwrap().err = denial.message.clone();
                return Err(denial.message);
            }
            super::enterprise_autolink::reconnect(hub, sh).await?;
            Ok(json!({}))
        }
        "enterprise-autolink-unlink" if super::enterprise_autolink::enabled_for(sh) => {
            if copy::on() {
                return Err(copy::refusal("enterprise"));
            }
            if read_credentials(&hub.cfg.home)?.is_none() {
                return Err("Sign in to Backplane Enterprise first.".into());
            }
            super::enterprise_autolink::unlink_and_stop(hub, sh, true).await;
            Ok(json!({}))
        }
        _ => Err(format!("unknown Enterprise action {action:?}")),
    }
}

fn btn(label: &str, action: &str, value: &str, on: bool) -> Value {
    json!({"label": label, "action": action, "value": value, "on": on})
}

fn row(label: &str, note: &str, buttons: Vec<Value>) -> Value {
    json!({"label": label, "note": note, "buttons": buttons})
}

fn field(name: &str, hint: &str, secret: bool, value: &str) -> Value {
    json!({"name": name, "hint": hint, "secret": secret, "value": value})
}

pub fn view_of(info: &Value) -> Value {
    info["enterprise"]
        .as_str()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null)
}

/// Whether an Enterprise browser sign-in is in flight: phones poll `machines.page`
/// every 2 s while `busy` is true so sign-in completion refreshes live.
pub fn busy(info: &Value) -> bool {
    let v = view_of(info);
    v["signedIn"] != true
        && v["login"]["url"]
            .as_str()
            .is_some_and(|u| !u.trim().is_empty())
}

/// Pure settings rows for `Settings -> Machines` (and phone `machines.page`).
/// Always emits `"Backplane Enterprise"` when signed out or signed in, uses zero
/// `"Boat"` copy, and never includes secret values or tokens.
pub fn rows(info: &Value, draft: &dyn Fn(&str) -> String) -> Vec<Value> {
    let v = view_of(info);
    let mut r = Vec::new();
    let ent_url = {
        let d = draft("ent_url");
        if !d.trim().is_empty() {
            d
        } else {
            v["url"].as_str().filter(|s| !s.is_empty()).unwrap_or(DEFAULT_URL).to_string()
        }
    };
    let ent_org = {
        let d = draft("ent_org");
        if !d.trim().is_empty() {
            d
        } else {
            v["org"].as_str().unwrap_or("").to_string()
        }
    };

    if v["signedIn"] != true {
        if let Some(login_url) = v["login"]["url"].as_str().filter(|s| !s.is_empty()) {
            r.push(row(
                "Backplane Enterprise",
                "Finish signing in using your browser. Your credential will save automatically.",
                vec![
                    btn("Open sign-in page", "open-url", login_url, true),
                    btn("Cancel", "enterprise-login-cancel", "", false),
                ],
            ));
        } else {
            let sign_in_row = row(
                "Backplane Enterprise",
                "For teams: sign in to use the Cloud VMs your organization runs, with no Tailscale and no open ports. Organization SSO, another server and API tokens are under Advanced.",
                vec![
                    btn("Sign in with GitHub", "enterprise-login", "github", false),
                    btn("Sign in with Google", "enterprise-login", "google", false),
                ],
            );
            r.push(sign_in_row);
            // rarely needed: an organization's own sign-in, another server, a pasted token
            let mut more = row(
                "Backplane Enterprise: organization sign-in",
                "Your organization's slug for SSO, the server's address when it is not Backplane's, or an API token.",
                vec![
                    btn("Sign in with Org SSO", "enterprise-login", "sso", false),
                    btn("Save API token", "enterprise-token", "", false),
                ],
            );
            more["fields"] = json!([
                field("ent_url", DEFAULT_URL, false, &ent_url),
                field("ent_org", "Organization slug (for Enterprise SSO)", false, &ent_org),
                field("ent_token", "Or paste API token (bpe_...)", true, ""),
            ]);
            more["adv"] = json!(true);
            r.push(more);
        }
        if let Some(err) = v["err"].as_str().filter(|s| !s.is_empty()) {
            let mut warn_row = row("Enterprise sign-in error", err, vec![]);
            warn_row["tone"] = json!("bad");
            r.push(warn_row);
        }
        return r;
    }

    let seat_label = match v["seatTier"].as_str().unwrap_or("") {
        "bot_only" => "Persistent Bot-Only",
        "enterprise_full" | "full" => "Enterprise Full",
        _ => "",
    };
    let who = [
        v["tenantName"].as_str().unwrap_or("").trim(),
        v["email"].as_str().unwrap_or("").trim(),
        v["role"].as_str().unwrap_or("").trim(),
        seat_label,
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    let base_note = if who.is_empty() {
        format!("Connected to {}", v["url"].as_str().unwrap_or(DEFAULT_URL))
    } else {
        format!("{who} · {}", v["url"].as_str().unwrap_or(DEFAULT_URL))
    };
    let account_note = match v["note"].as_str().filter(|s| !s.is_empty()) {
        Some(n) => format!("{base_note}\n{n}"),
        None => base_note,
    };
    r.push(row(
        "Backplane Enterprise",
        &account_note,
        vec![
            btn("Refresh", "enterprise-refresh", "", false),
            btn("Sign out", "enterprise-logout", "", false),
        ],
    ));

    let pol = &v["policy"];
    let pol_status = pol["status"].as_str().unwrap_or("");
    if matches!(pol_status, "revoked" | "invalid") {
        let msg = pol["error"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(if pol_status == "revoked" {
                "Sign-in expired or revoked. Governed actions are blocked until you sign in again."
            } else {
                "Organization policy could not be verified. Governed actions are blocked."
            });
        let mut warn_row = row("Organization policy", msg, vec![btn("Refresh", "enterprise-refresh", "", true)]);
        warn_row["tone"] = json!("bad");
        r.push(warn_row);
    } else if pol["seatTier"].as_str() == Some("bot_only") {
        let mut tier_row = row(
            "Seat tier: Persistent Bot-Only",
            "Scoped to operating persistent bots and read-only library/board context. Interactive shell, file write, git, and admin tools require Enterprise Full.",
            vec![],
        );
        tier_row["tone"] = json!("warn");
        r.push(tier_row);
    } else if pol["privilegeDropped"] == true {
        let note = pol["privilegeDropNote"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Your organization permissions were updated and some capabilities are now restricted.");
        let mut drop_row = row("Organization policy updated", note, vec![]);
        drop_row["tone"] = json!("warn");
        r.push(drop_row);
    }

    if let Some(err) = v["err"].as_str().filter(|s| !s.is_empty()) {
        let mut warn_row = row("Backplane Enterprise error", err, vec![]);
        warn_row["tone"] = json!("warn");
        r.push(warn_row);
    }

    // This desktop's own link. A server that does not offer it draws no row: there is nothing for the person to do about it.
    let autolink_id = if let Some(al) = v.get("autolink").filter(|x| x.is_object() && x["state"] != "disabled_on_server") {
        let st = al["state"].as_str().unwrap_or("idle");
        let name = al["machineName"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("This computer");
        let reason = al["reason"].as_str().unwrap_or("").trim();
        let mut parts = vec![name.to_string()];
        let status_word = match st {
            "connected" => "linked",
            "linking" => "linking…",
            "reconnecting" => "reconnecting…",
            "unlinked" => "unlinked",
            "unlinked_by_admin" => "unlinked by your admin",
            "auth_expired" => "sign-in expired",
            "error" | "conflict" | "no_relay_url" => "could not link",
            _ => "starting…",
        };
        parts.push(status_word.to_string());
        // the reason explains a fault; a link that is up, coming up or switched off by the person needs none
        if !reason.is_empty() && !matches!(st, "connected" | "linking" | "unlinked" | "unlinked_by_admin" | "idle") {
            parts.push(reason.to_string());
        }
        let buttons = match st {
            "connected" | "linking" => vec![btn("Unlink", "enterprise-autolink-unlink", "", false)],
            "reconnecting" => vec![
                btn("Reconnect", "enterprise-autolink-reconnect", "", true),
                btn("Unlink", "enterprise-autolink-unlink", "", false),
            ],
            "unlinked" => vec![btn("Link", "enterprise-autolink-reconnect", "", true)],
            "error" | "conflict" | "no_relay_url" | "idle" => {
                vec![btn("Reconnect", "enterprise-autolink-reconnect", "", true)]
            }
            _ => Vec::new(),
        };
        let mut al_row = row("This computer on Backplane Enterprise", &parts.join(" · "), buttons);
        if matches!(st, "auth_expired" | "unlinked_by_admin" | "error" | "conflict" | "no_relay_url") {
            al_row["tone"] = json!("warn");
        }
        r.push(al_row);
        al["machineId"].as_str().unwrap_or("")
    } else {
        ""
    };

    // Map active bridges by vmId from `bridges` array (multiplexed) with fallback to legacy single `bridge`.
    let mut bridge_by_vm: HashMap<&str, (&str, &str)> = HashMap::new();
    if let Some(arr) = v["bridges"].as_array() {
        for b in arr {
            if let Some(bvm) = b["vmId"].as_str().filter(|s| !s.is_empty()) {
                bridge_by_vm.insert(
                    bvm,
                    (
                        b["status"].as_str().unwrap_or(""),
                        b["lastError"].as_str().unwrap_or(""),
                    ),
                );
            }
        }
    }
    if let Some(bvm) = v["bridge"]["vmId"].as_str().filter(|s| !s.is_empty()) {
        bridge_by_vm.entry(bvm).or_insert((
            v["bridge"]["status"].as_str().unwrap_or(""),
            v["bridge"]["lastError"].as_str().unwrap_or(""),
        ));
    }
    let selected_vm = v["selectedVm"].as_str().unwrap_or("");
    let vms = v["vms"].as_array().cloned().unwrap_or_default();
    let visible_vms: Vec<&Value> = vms
        .iter()
        .filter(|vm| {
            let id = vm["id"].as_str().unwrap_or("");
            autolink_id.is_empty() || id != autolink_id
        })
        .collect();

    if visible_vms.is_empty() {
        r.push(row(
            "Cloud VMs",
            if v["canCreateHub"] == true {
                "You have no Cloud VM yet. Create one: it starts, then pairs with this computer."
            } else {
                "You have no Cloud VM yet. Your organization lets only its admins create one: ask an admin, and it shows here."
            },
            if v["canCreateHub"] == true {
                let busy = v["cloudProgress"]["phase"] == "creating" && v["cloudProgress"]["action"] == "";
                vec![btn(if busy { "Creating Cloud VM…" } else { "Create Cloud VM" }, if busy { "" } else { "enterprise-vm-create" }, "", !busy)]
            } else {
                vec![btn("Open Enterprise portal", "open-url", v["url"].as_str().unwrap_or(DEFAULT_URL), false)]
            },
        ));
        return r;
    }

    for vm in visible_vms {
        let id = vm["id"].as_str().unwrap_or("");
        let is_desktop = vm["kind"].as_str() == Some("desktop");
        let name = vm["name"]
            .as_str()
            .unwrap_or(if is_desktop { "Computer" } else { "Cloud VM" });
        let state = vm["state"].as_str().unwrap_or("unknown");
        let tunnel = vm["tunnelState"].as_str().unwrap_or("offline");
        let region = vm["region"].as_str().unwrap_or("");
        let bridge_info = if id.is_empty() { None } else { bridge_by_vm.get(id).copied() };
        let phase = match bridge_info { None => "available", Some((_, err)) if !err.is_empty() => "failed", Some(("paired", _)) => "paired", Some(_) => "connecting" };
        // in plain words: how it is, then whether this computer uses it; the relay, the bridge's port and the reverse link are not the person's to read
        let how = match (state, tunnel) {
            ("running", "offline") | ("running", "") => "Running, not reachable right now".to_string(),
            ("running", _) => "Running".to_string(),
            (s, _) => { let mut c = s.chars(); c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str()) }
        };
        let mut parts = vec![how];
        if !region.is_empty() {
            parts.push(region.to_string());
        }
        if let Some((bridge_status, bridge_err)) = bridge_info {
            parts.push(match (phase, bridge_status) {
                ("paired", _) => "Connected and paired with this computer: it is in Your machines above".to_string(),
                ("failed", _) => "Connection to this computer was not completed".to_string(),
                (_, "pairing") => "Pairing with this computer…".to_string(),
                _ => "Waiting to pair with this computer…".to_string(),
            });
            if !bridge_err.is_empty() {
                parts.push(bridge_err.to_string());
            }
        } else {
            parts.push("Connect pairs it with this computer".to_string());
        }
        let mut buttons = match phase {
            "paired" => vec![btn("Disconnect", "enterprise-vm-disconnect", id, false)],
            "failed" => vec![btn("Retry","enterprise-vm-connect",id,true),btn("Cancel","enterprise-vm-disconnect",id,false)],
            "connecting" => vec![btn("Cancel","enterprise-vm-disconnect",id,false)],
            _ => vec![btn("Connect","enterprise-vm-connect",id,true)],
        };
        if !is_desktop && state == "running" {
            buttons.push(btn("Stop VM", "enterprise-vm-stop", id, false));
        }
        if !is_desktop {
            buttons.push(btn("Secrets", "enterprise-vm-secrets", id, selected_vm == id));
        }
        let row_label = if is_desktop {
            format!("Computer: {name}")
        } else {
            format!("Cloud VM: {name}")
        };
        let mut vm_row = row(&row_label, &parts.join(" · "), buttons);
        vm_row["vmId"] = json!(id); vm_row["phase"] = json!(phase);
        vm_row["step"] = json!(if phase == "paired" { "done" } else { "todo" });
        vm_row["tone"] = json!(match phase { "failed" => "bad", "paired" => "ok", "connecting" => "warn", _ => "dim" });
        r.push(vm_row);
    }

    if !selected_vm.is_empty() {
        let grants = v["selectedGrants"].as_array().cloned().unwrap_or_default();
        let vault_secrets = v["vaultSecrets"].as_array().cloned().unwrap_or_default();
        let selected_running = vms
            .iter()
            .find(|vm| vm["id"].as_str() == Some(selected_vm))
            .is_some_and(|vm| vm["state"].as_str() == Some("running"));
        for g in &grants {
            let sid = g["secretId"].as_str().unwrap_or("");
            let sname = g["name"].as_str().unwrap_or("Secret");
            let env_name = g["envName"].as_str().unwrap_or("");
            let st = g["status"].as_str().unwrap_or("pending");
            let synced_at = g["syncedAt"]
                .as_str()
                .or_else(|| g["lastDeliveredAt"].as_str())
                .filter(|s| !s.is_empty());
            let mut parts = Vec::new();
            if !env_name.is_empty() {
                parts.push(format!("env {env_name}"));
            }
            parts.push(format!("Status: {st}"));
            if let Some(e) = g["lastError"].as_str().filter(|s| !s.is_empty()) {
                parts.push(e.to_string());
            } else if let Some(ts) = synced_at {
                parts.push(format!("synced {ts}"));
            } else if !selected_running && st == "pending" {
                parts.push("VM is stopped — arrives when it next runs".to_string());
            }
            let note = parts.join(" · ");
            r.push(row(
                &format!("VM secret: {sname}"),
                &note,
                vec![btn("Take back", "enterprise-vm-secret-revoke", &format!("{selected_vm}:{sid}"), false)],
            ));
        }
        for vs in &vault_secrets {
            let sid = vs["id"].as_str().unwrap_or("");
            if grants.iter().any(|g| g["secretId"].as_str() == Some(sid)) {
                continue;
            }
            let sname = vs["name"].as_str().unwrap_or("Secret");
            let scope = vs["scope"].as_str().unwrap_or("org");
            let desc = vs["description"].as_str().unwrap_or("");
            let note = if desc.is_empty() {
                format!("{scope} vault secret · not handed to this VM")
            } else {
                format!("{scope} vault secret · {desc}")
            };
            r.push(row(
                &format!("Vault secret: {sname}"),
                &note,
                vec![btn("Give to VM", "enterprise-vm-secret-grant", &format!("{selected_vm}:{sid}"), true)],
            ));
        }
    }

    r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::plat::fs::PermissionsExt;
    use tokio::io::AsyncReadExt;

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

    fn rand_uuid() -> String {
        let bytes: [u8; 16] = urandom(16).try_into().expect("16 random bytes");
        Uuid::from_bytes(bytes).to_string()
    }

    async fn test_hub(label: &str) -> crate::hub::TestHub {
        let tmp = crate::plat::tmp::dir(&format!("bp-ent-{label}"));
        let cfg = crate::hub::Cfg {
            home: tmp.path().to_path_buf(),
            version: "0.16.0-test".into(),
            commit: "test".into(),
            listen: "127.0.0.1:3797".into(),
            os: "linux".into(),
            arch: "x64".into(),
        };
        let hub = Hub::start(cfg, Arc::new(NullPresenter))
            .await
            .expect("start test hub");
        crate::hub::TestHub::new(hub, tmp)
    }

    async fn spawn_mock_enterprise(
        routes: Arc<Mutex<Vec<(String, String, u16, Value)>>>,
    ) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let routes = routes.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let Ok(n) = sock.read(&mut buf).await else { return };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("").to_string();
                    let raw_target = parts.next().unwrap_or("").to_string();
                    let path = raw_target.split('?').next().unwrap_or("").to_string();
                    let (_, body_part) = req.split_once("\r\n\r\n").unwrap_or(("", ""));
                    let reply = {
                        let mut reply = (404u16, json!({"error": {"message": "not found"}}));
                        let mut guard = routes.lock().unwrap();
                        if let Some(pos) = guard.iter().position(|(m, p, _, _)| m == &method && (p == &raw_target || p == &path)) {
                            let (_, _, code, mut val) = guard.remove(pos);
                            if let Some(obj) = val.as_object_mut() {
                                if obj.remove("__echoBody").is_some() {
                                    if let Ok(parsed) = serde_json::from_str::<Value>(body_part.trim()) {
                                        obj.insert("receivedBody".into(), parsed);
                                    }
                                }
                            }
                            reply = (code, val);
                        } else if let Some((_, _, code, val)) = guard
                            .iter()
                            .find(|(m, p, _, _)| m == &format!("*{method}") && p == &path)
                            .cloned()
                        {
                            reply = (code, val);
                        }
                        reply
                    };
                    let body = serde_json::to_string(&reply.1).unwrap();
                    let resp = format!(
                        "HTTP/1.1 {} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        reply.0,
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn url_validation_accepts_https_and_loopback_and_rejects_plain_remote_http() {
        assert_eq!(
            normalize_enterprise_url("https://enterprise.backplaneworks.com/").unwrap(),
            "https://enterprise.backplaneworks.com"
        );
        assert_eq!(
            normalize_enterprise_url("http://127.0.0.1:8080/").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            normalize_enterprise_url("http://localhost:8080").unwrap(),
            "http://localhost:8080"
        );
        assert!(normalize_enterprise_url("http://enterprise.example.com").is_err());
        assert!(normalize_enterprise_url("https://user@enterprise.example.com").is_err());
        assert!(normalize_enterprise_url("https://enterprise.example.com\nX-Bad: 1").is_err());
        assert!(normalize_enterprise_url("https://enterprise.example.com:").is_err(), "empty port");
        assert!(normalize_enterprise_url("https://enterprise.example.com:99999").is_err(), "port out of range");
        assert!(normalize_enterprise_url("https://enterprise.example.com:443x").is_err(), "port not digits");
        assert!(normalize_enterprise_url("http://[::1]evil.example").is_err(), "junk after IPv6 host");
        assert!(normalize_enterprise_url("http://[::1]@evil.example").is_err());
        assert_eq!(normalize_enterprise_url("http://[::1]:8080").unwrap(), "http://[::1]:8080");
    }


    #[tokio::test]
    async fn create_is_single_flight_assigned_to_me_and_a_409_adopts_without_a_second_post() {
        let th = test_hub("create").await;
        let me = "3f1c2b8e-1d2a-4c55-9a7e-0e1f2a3b4c5d";
        let other = "9a9a9a9a-1111-4222-8333-444455556666";
        let (mine, theirs) = (rand_uuid(), rand_uuid());
        let tok = "bpe_u_test_create_secret_1234";
        let me_body = json!({"email": "u@t.test", "tenantName": "T", "role": "member", "userId": me, "permissions": ["vm:use", "vm:manage"]});
        // 1) a create: the POST carries assignedUserId = me, and nothing else of the person's
        let routes = Arc::new(Mutex::new(vec![
            ("POST".into(), "/v1/vms".into(), 200, json!({"id": mine, "name": "Cloud Hub", "__echoBody": true})),
            ("*GET".into(), "/v1/me".into(), 200, me_body.clone()),
            ("*GET".into(), "/v1/policy".into(), 404, json!({})),
            ("*GET".into(), "/v1/vms".into(), 200, json!([{"id": mine, "name": "Cloud Hub", "state": "stopped", "tunnelState": "offline", "assignedUserId": me}])),
        ]));
        let url = spawn_mock_enterprise(routes.clone()).await;
        write_credentials(&th.cfg.home, &url, tok).unwrap();
        let sh = Arc::new(Shared::default());
        {
            let mut g = sh.st.lock().unwrap();
            g.me_user_id = me.into();
            g.may_create = true;
            g.signed_in = true;
        }
        // single flight: while one create is in flight a second press is refused and posts nothing
        sh.st.lock().unwrap().creating = true;
        let busy = create_hub_single_flight(&th.hub, &sh, &url, tok).await.unwrap_err();
        assert!(busy.contains("already being created"), "{busy}");
        assert!(routes.lock().unwrap().iter().any(|(m, p, _, _)| m == "POST" && p == "/v1/vms"), "the refused press posted nothing");
        sh.st.lock().unwrap().creating = false;

        let id = create_hub_single_flight(&th.hub, &sh, &url, tok).await.unwrap();
        assert_eq!(id, mine);
        assert!(!sh.st.lock().unwrap().creating, "the flag is cleared after the create");
        let view = sh.view();
        assert!(!view.to_string().contains(tok), "no token in the view");
        assert_eq!(view["cloudProgress"]["phase"], "booting", "{view}");
        assert_eq!(view["cloudProgress"]["action"], "enterprise-vm-connect");

        // 2) another device made "Cloud Hub" a moment ago: 409, the list has someone else's same-named hub first, then mine
        let routes = Arc::new(Mutex::new(vec![
            ("POST".into(), "/v1/vms".into(), 409, json!({"error": {"message": "you already have a Cloud Hub called Cloud Hub"}})),
            ("*GET".into(), "/v1/me".into(), 200, me_body.clone()),
            ("*GET".into(), "/v1/policy".into(), 404, json!({})),
            ("*GET".into(), "/v1/vms".into(), 200, json!([
                {"id": theirs, "name": "Cloud Hub", "state": "running", "tunnelState": "connected_mtls", "assignedUserId": other},
                {"id": mine, "name": "Cloud Hub", "state": "stopped", "tunnelState": "offline", "assignedUserId": me}])),
        ]));
        let url = spawn_mock_enterprise(routes.clone()).await;
        sh.st.lock().unwrap().vms.clear(); // this device had not seen it yet
        assert_eq!(create_hub_single_flight(&th.hub, &sh, &url, tok).await.unwrap(), mine, "adopts my hub, not theirs");

        // 3) 409 and my hub not listed yet: stop; no second POST under another name
        let routes = Arc::new(Mutex::new(vec![
            ("POST".into(), "/v1/vms".into(), 409, json!({"error": {"message": "you already have a Cloud Hub called Cloud Hub"}})),
            ("*GET".into(), "/v1/me".into(), 200, me_body.clone()),
            ("*GET".into(), "/v1/policy".into(), 404, json!({})),
            ("*GET".into(), "/v1/vms".into(), 200, json!([])),
            ("POST".into(), "/v1/vms".into(), 200, json!({"id": rand_uuid(), "name": "Cloud Hub 2"})),
        ]));
        let url = spawn_mock_enterprise(routes.clone()).await;
        sh.st.lock().unwrap().vms.clear();
        let e = create_hub_single_flight(&th.hub, &sh, &url, tok).await.unwrap_err();
        assert!(e.contains("already have a Cloud Hub"), "{e}");
        assert!(routes.lock().unwrap().iter().any(|(m, p, c, _)| m == "POST" && p == "/v1/vms" && *c == 200), "never a second POST");
        assert_eq!(sh.view()["cloudProgress"]["phase"], "failed");

        // 4) a stale view presses Create while I already have a hub under another name: connect to it, post nothing
        sh.st.lock().unwrap().vms = vec![VmSummary { id: mine.clone(), name: "My Hub".into(), kind: "cloud".into(), state: "stopped".into(), tunnel_state: "offline".into(), region: String::new(), assigned_user_id: me.into() }];
        let routes = Arc::new(Mutex::new(vec![("POST".into(), "/v1/vms".into(), 200, json!({"id": rand_uuid()}))]));
        let url = spawn_mock_enterprise(routes.clone()).await;
        assert_eq!(create_hub_single_flight(&th.hub, &sh, &url, tok).await.unwrap(), mine);
        assert_eq!(routes.lock().unwrap().len(), 1, "nothing posted");
        sh.st.lock().unwrap().vms.clear();

        // 5) a press dropped mid-POST does not leave the latch stuck
        let stall = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stall_url = format!("http://{}", stall.local_addr().unwrap());
        sh.st.lock().unwrap().last_refresh_at_ms = now_ms(); // fresh: straight to the POST, which stalls
        let fut = create_hub_single_flight(&th.hub, &sh, &stall_url, tok);
        let _ = tokio::time::timeout(Duration::from_millis(300), fut).await;
        assert!(!sh.st.lock().unwrap().creating, "the latch is cleared when the press is dropped");
        drop(stall);

        // 6) without vm:manage nothing is posted and the person is told to ask an admin
        sh.st.lock().unwrap().may_create = false;
        let routes = Arc::new(Mutex::new(vec![("POST".into(), "/v1/vms".into(), 200, json!({"id": rand_uuid()}))]));
        let url = spawn_mock_enterprise(routes.clone()).await;
        assert!(create_hub_single_flight(&th.hub, &sh, &url, tok).await.unwrap_err().contains("admin"));
        assert_eq!(routes.lock().unwrap().len(), 1, "nothing posted");
    }

    #[test]
    fn wake_refusal_names_the_servers_reason_and_redacts_tokens() {
        assert_eq!(wake_refusal(&Ok((200, String::new()))), None);
        assert_eq!(wake_refusal(&Ok((202, String::new()))), None);
        assert_eq!(wake_refusal(&Ok((409, String::new()))), None, "already awake");
        assert_eq!(wake_refusal(&Ok((503, String::new()))), None, "server-side hiccup: let the bridge wait decide");
        let r = wake_refusal(&Ok((402, r#"{"error":{"message":"Plan has no compute hours left"}}"#.into()))).unwrap();
        assert!(r.contains("402") && r.contains("no compute hours"), "{r}");
        let r = wake_refusal(&Ok((403, r#"{"message":"denied for bpe_secret123"}"#.into()))).unwrap();
        assert!(r.contains("bpe_[redacted]") && !r.contains("secret123"), "{r}");
        assert!(wake_refusal(&Err("Enterprise request failed: DNS resolution error".into())).unwrap().contains("DNS"));
    }

    #[cfg(windows)]
    fn file_dacl(file: &std::fs::File) -> Vec<u32> {
        use std::{os::windows::io::AsRawHandle, ptr::null_mut};
        use windows_sys::Win32::Security::{GetKernelObjectSecurity, GetSecurityDescriptorDacl, DACL_SECURITY_INFORMATION};
        let handle = file.as_raw_handle();
        let mut bytes = 0;
        // SAFETY: the file owns the handle throughout. The size query gives the byte
        // count for the aligned buffer, which outlives the DACL pointer into it.
        unsafe {
            GetKernelObjectSecurity(handle, DACL_SECURITY_INFORMATION, null_mut(), 0, &mut bytes);
            assert!(bytes > 0);
            let mut sd = vec![0u32; bytes.div_ceil(4) as usize];
            let buf = sd.as_mut_ptr().cast();
            assert_ne!(GetKernelObjectSecurity(handle, DACL_SECURITY_INFORMATION, buf, bytes, &mut bytes), 0);
            let (mut present, mut acl, mut defaulted) = (0, null_mut(), 0);
            assert_ne!(GetSecurityDescriptorDacl(buf, &mut present, &mut acl, &mut defaulted), 0);
            assert!(present != 0 && !acl.is_null(), "missing or null DACL allows unrestricted access");
            sd
        }
    }

    fn assert_credential_file(home: &Path) -> PathBuf {
        let path = secret_path(home);
        assert_eq!(path, home.join("secrets/enterprise.json"));
        let meta = std::fs::symlink_metadata(&path).unwrap();
        assert!(meta.is_file());
        #[cfg(unix)]
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        #[cfg(windows)]
        {
            // The profile ACL governs access. An empty sibling inherits the same
            // permissions a new file in this fixture's secrets folder should get.
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
            let dir = std::fs::symlink_metadata(home.join("secrets")).unwrap();
            assert_eq!((dir.file_attributes() | meta.file_attributes()) & FILE_ATTRIBUTE_REPARSE_POINT, 0);
            assert_eq!(crate::plat::fs::file_nlink(&path).unwrap(), 1);
            let file = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
            let control = path.with_file_name("acl-control");
            let inherited = file_dacl(&std::fs::File::create_new(&control).unwrap());
            std::fs::remove_file(control).unwrap();
            assert!(file_dacl(&file) == inherited, "enterprise.json must inherit the secrets folder's DACL");
        }
        path
    }

    #[tokio::test]
    async fn pkce_browser_login_writes_0600_enterprise_json_and_sanitizes_info() {
        let th = test_hub("pkce").await;
        let sh = Arc::new(Shared::default());
        let vm_id = rand_uuid();
        let tok = "bpe_u_test_pkce_secret_value_12345";
        let captured = Arc::new(Mutex::new(Vec::<(String, String)>::new()));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let cap_clone = captured.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let cap = cap_clone.clone();
                let vm_id = vm_id.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let n = sock.read(&mut buf).await.unwrap();
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let first = req.lines().next().unwrap_or("");
                    let path = first.split_whitespace().nth(1).unwrap_or("");
                    let body = req.split_once("\r\n\r\n").map_or("", |(_, b)| b);
                    let resp_body = if path == "/v1/auth/desktop/token" {
                        cap.lock().unwrap().push(("token".into(), body.to_string()));
                        json!({"token": tok}).to_string()
                    } else if path == "/v1/me" {
                        json!({"email": "dev@acme.test", "tenantName": "Acme", "role": "member"}).to_string()
                    } else if path == "/v1/vms" {
                        json!([{"id": vm_id, "name": "hub-vm-1", "state": "stopped", "tunnelState": "offline", "region": "us-east-2"}]).to_string()
                    } else {
                        "{}".into()
                    };
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_body.len(),
                        resp_body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let out = act(
            &th,
            &sh,
            "enterprise-login",
            "github",
            &json!({"ent_url": base_url}),
        )
        .await
        .unwrap();
        let start_url = out["url"].as_str().unwrap();
        assert!(start_url.contains("provider=github"));
        let redirect_q = start_url
            .split("desktopRedirect=")
            .nth(1)
            .unwrap()
            .split('&')
            .next()
            .unwrap();
        let redirect = pct_decode(redirect_q);
        let challenge = start_url
            .split("desktopChallenge=")
            .nth(1)
            .unwrap()
            .split('&')
            .next()
            .unwrap();

        let (cb_st, _) = api_call("GET", &format!("{redirect}?code=auth_code_99"), None, None)
            .await
            .unwrap();
        assert_eq!(cb_st, 200);

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if sh.st.lock().unwrap().signed_in {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("PKCE callback must complete sign-in");

        let exch_body = captured.lock().unwrap()[0].1.clone();
        let exch_json: Value = serde_json::from_str(&exch_body).unwrap();
        let verifier = exch_json["codeVerifier"].as_str().unwrap();
        assert_eq!(
            URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
            challenge
        );

        let cred_path = assert_credential_file(&th.cfg.home);
        let cred_json: Value = serde_json::from_str(&std::fs::read_to_string(&cred_path).unwrap()).unwrap();
        assert_eq!(cred_json["token"], tok);

        let info_str = serde_json::to_string(&th.info_now()).unwrap();
        assert!(!info_str.contains(tok), "hub.info must never contain bearer token");
        assert!(!info_str.contains(verifier), "hub.info must never contain PKCE verifier");
    }

    #[tokio::test]
    async fn token_paste_rejects_invalid_and_logout_clears_credentials() {
        let th = test_hub("token").await;
        let sh = Arc::new(Shared::default());
        let tok = "bpe_u_valid_pasted_token_xyz";
        let vm_id = rand_uuid();
        let routes = Arc::new(Mutex::new(vec![
            ("GET".into(), "/v1/me".into(), 200, json!({"email": "u@t.test", "tenantName": "T", "role": "org_admin"})),
            ("GET".into(), "/v1/vms".into(), 200, json!([{"id": vm_id, "name": "workstation-1", "state": "running", "tunnelState": "online", "region": "us-east-2"}])),
            ("POST".into(), "/v1/auth/logout".into(), 200, json!({"ok": true})),
        ]));
        let url = spawn_mock_enterprise(routes).await;

        assert!(act(
            &th,
            &sh,
            "enterprise-token",
            "",
            &json!({"ent_url": url, "ent_token": "not-a-valid-token"}),
        )
        .await
        .is_err());
        assert!(!secret_path(&th.cfg.home).exists());

        act(
            &th,
            &sh,
            "enterprise-token",
            "",
            &json!({"ent_url": url, "ent_token": tok}),
        )
        .await
        .unwrap();
        assert!(secret_path(&th.cfg.home).exists());
        assert!(sh.st.lock().unwrap().signed_in);

        act(&th, &sh, "enterprise-logout", "", &json!({})).await.unwrap();
        assert!(!secret_path(&th.cfg.home).exists());
        assert!(!sh.st.lock().unwrap().signed_in);
    }

    #[tokio::test]
    async fn vm_connect_spawns_bridge_with_token_file_no_token_in_argv_and_disconnect_stops_it() {
        let th = test_hub("bridge").await;
        let sh = Arc::new(Shared::default());
        let vm_id = rand_uuid();
        let tok = "bpe_u_bridge_secret_token_never_argv";
        write_credentials(&th.cfg.home, "http://127.0.0.1:9999", tok).unwrap();

        let routes = Arc::new(Mutex::new(vec![
            ("POST".into(), format!("/v1/vms/{vm_id}/wake"), 200, json!({"id": vm_id, "state": "running"})),
            ("GET".into(), "/v1/me".into(), 200, json!({"email": "u@t.test", "tenantName": "T", "role": "member"})),
            ("GET".into(), "/v1/vms".into(), 200, json!([{"id": vm_id, "name": "dev-vm", "state": "running", "tunnelState": "online", "region": "us-east-2"}])),
        ]));
        let url = spawn_mock_enterprise(routes).await;
        write_credentials(&th.cfg.home, &url, tok).unwrap();

        let args_log = th.cfg.home.join("bridge-argv.txt");
        let shim = th.cfg.home.join("fake-bp-ent-relay.sh");
        {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o755)
                .open(&shim)
                .unwrap();
            writeln!(f, "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\nsleep 30\n", args_log.display()).unwrap();
        }
        std::env::set_var("BP_ENT_RELAY_BIN", &shim);

        let out = act(&th, &sh, "enterprise-vm-connect", &vm_id, &json!({})).await.unwrap();
        assert_eq!(out["vmId"], vm_id);
        std::env::remove_var("BP_ENT_RELAY_BIN");

        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if args_log.exists() && std::fs::metadata(&args_log).unwrap().len() > 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("bridge shim must record argv");

        let argv = std::fs::read_to_string(&args_log).unwrap();
        assert!(argv.contains("desktop-bridge"));
        assert!(argv.contains("--token-file"));
        assert!(argv.contains(&secret_path(&th.cfg.home).to_string_lossy().into_owned()));
        assert!(!argv.contains(tok), "bridge argv must NEVER contain the Enterprise token");

        act(&th, &sh, "enterprise-vm-disconnect", "", &json!({})).await.unwrap();
        assert!(sh.st.lock().unwrap().bridges.is_empty());
    }

    #[test]
    fn the_hub_runs_backplane_cloud_itself_and_a_named_relay_client_keeps_its_old_words() {
        let t = crate::plat::tmp::dir("cloudcli");
        let name = if cfg!(windows) { "backplane.exe" } else { "backplane" };
        // a build tree or an unpacked archive: `backplane` beside the hub
        let flat = t.join("flat");
        std::fs::create_dir_all(&flat).unwrap();
        std::fs::write(flat.join(name), b"x").unwrap();
        let cli = cloud_cli_with(None, Some(&flat.join("backplane-hub")));
        assert_eq!(cli.bin, flat.join(name).to_string_lossy());
        assert_eq!(cli.head(CloudCmd::Connect), ["cloud", "connect"]);
        assert_eq!(cli.head(CloudCmd::Link), ["cloud", "link", "--json"]);
        assert_eq!(cli.head(CloudCmd::Unlink), ["cloud", "unlink", "--json"]);
        assert_eq!(cli.vm_flag(), "--vm");
        // a guarded install: the hub in <prefix>/builds/<tag>/, the guard at <prefix>/backplane
        let tag = t.join("prefix").join("builds").join("v1");
        std::fs::create_dir_all(&tag).unwrap();
        std::fs::write(t.join("prefix").join(name), b"x").unwrap();
        assert_eq!(cloud_cli_with(Some("  "), Some(&tag.join("backplane-hub"))).bin, t.join("prefix").join(name).to_string_lossy());
        // neither: the one on PATH; never a separate relay program
        let bare = t.join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        assert_eq!(cloud_cli_with(None, Some(&bare.join("backplane-hub"))).bin, "backplane");
        assert_eq!(cloud_cli_with(None, None).bin, "backplane");
        // BP_ENT_RELAY_BIN: that program, with the words it knows
        let old = cloud_cli_with(Some("/opt/relay-client"), Some(&flat.join("backplane-hub")));
        assert_eq!(old, CloudCli::legacy("/opt/relay-client"));
        assert_eq!((old.head(CloudCmd::Connect), old.head(CloudCmd::Link), old.head(CloudCmd::Unlink)), (&["desktop-bridge"][..], &["desktop-link"][..], &["desktop-unlink"][..]));
        assert_eq!(old.vm_flag(), "--vm-id");
    }

    #[tokio::test]
    async fn vm_secrets_list_grant_and_revoke_update_state() {
        let th = test_hub("secrets").await;
        let sh = Arc::new(Shared::default());
        let vm_id = rand_uuid();
        let sec_id = rand_uuid();
        let tok = "bpe_u_secrets_token";

        let routes = Arc::new(Mutex::new(vec![
            ("GET".into(), "/v1/vault/secrets".into(), 200, json!([{"id": sec_id, "scope": "org", "name": "anthropic-api-key", "description": "Claude"}])),
            ("GET".into(), format!("/v1/vms/{vm_id}/secrets"), 200, json!([])),
            ("PUT".into(), format!("/v1/vms/{vm_id}/secrets/{sec_id}"), 200, json!({"ok": true})),
            ("GET".into(), "/v1/vault/secrets".into(), 200, json!([{"id": sec_id, "scope": "org", "name": "anthropic-api-key", "description": "Claude"}])),
            ("GET".into(), format!("/v1/vms/{vm_id}/secrets"), 200, json!([{"secretId": sec_id, "name": "anthropic-api-key", "envName": "ANTHROPIC_API_KEY", "status": "delivered", "syncedAt": "2026-12-01T00:00:00Z"}])),
            ("DELETE".into(), format!("/v1/vms/{vm_id}/secrets/{sec_id}"), 200, json!({"ok": true})),
            ("GET".into(), "/v1/vault/secrets".into(), 200, json!([{"id": sec_id, "scope": "org", "name": "anthropic-api-key", "description": "Claude"}])),
            ("GET".into(), format!("/v1/vms/{vm_id}/secrets"), 200, json!([])),
        ]));
        let url = spawn_mock_enterprise(routes).await;
        write_credentials(&th.cfg.home, &url, tok).unwrap();

        act(&th, &sh, "enterprise-vm-secrets", &vm_id, &json!({})).await.unwrap();
        assert_eq!(sh.st.lock().unwrap().vm_grants[&vm_id].len(), 0);

        act(&th, &sh, "enterprise-vm-secret-grant", &format!("{vm_id}:{sec_id}"), &json!({})).await.unwrap();
        assert_eq!(sh.st.lock().unwrap().vm_grants[&vm_id].len(), 1);
        assert_eq!(sh.st.lock().unwrap().vm_grants[&vm_id][0].status, "delivered");
        assert_eq!(sh.st.lock().unwrap().vm_grants[&vm_id][0].env_name, "ANTHROPIC_API_KEY");
        assert_eq!(sh.st.lock().unwrap().vm_grants[&vm_id][0].synced_at.as_deref(), Some("2026-12-01T00:00:00Z"));

        act(&th, &sh, "enterprise-vm-secret-revoke", &format!("{vm_id}:{sec_id}"), &json!({})).await.unwrap();
        assert_eq!(sh.st.lock().unwrap().vm_grants[&vm_id].len(), 0);
    }

    #[test]
    fn rows_emit_backplane_enterprise_signed_out_and_signed_in_with_zero_boat_copy_and_no_tokens() {
        let out_rows = rows(&json!({}), &|_| String::new());
        assert_eq!(out_rows[0]["label"], "Backplane Enterprise");
        let signed_in_info = json!({
            "enterprise": serde_json::to_string(&json!({
                "signedIn": true,
                "url": DEFAULT_URL,
                "email": "dev@acme.test",
                "tenantName": "Acme",
                "role": "org_admin",
                "vms": [{"id": "vm-1", "name": "pcb-worker", "state": "stopped", "tunnelState": "offline", "region": "us-east-2"}],
                "selectedVm": "vm-1",
                "selectedGrants": [{"secretId": "sec-1", "name": "anthropic-api-key", "envName": "ANTHROPIC_API_KEY", "status": "pending"}],
                "vaultSecrets": [
                    {"id": "sec-1", "scope": "org", "name": "anthropic-api-key", "description": "Claude"},
                    {"id": "sec-2", "scope": "org", "name": "OPENAI_API_KEY", "description": "Codex"}
                ],
                "bridge": {"vmId": "vm-1", "vmName": "pcb-worker", "peerListen": "http://127.0.0.1:3796", "status": "connected", "lastError": ""}
            })).unwrap()
        });
        let in_rows = rows(&signed_in_info, &|_| String::new());
        let dumped = serde_json::to_string(&in_rows).unwrap().to_ascii_lowercase();
        assert!(!dumped.contains("boat"), "user-facing rows must not contain Boat copy: {dumped}");
        assert!(!dumped.contains("bpe_"), "rows must never leak tokens");
        assert!(in_rows.iter().any(|r| r["label"] == "Backplane Enterprise"));
        assert!(in_rows.iter().any(|r| r["label"] == "Cloud VM: pcb-worker"));
        assert!(!dumped.contains("cloud hub") && !dumped.contains("relay") && !dumped.contains("bridge"), "the VM rows are in plain words: {dumped}");
        let grant_row = in_rows.iter().find(|r| r["label"] == "VM secret: anthropic-api-key").unwrap();
        let grant_note = grant_row["note"].as_str().unwrap();
        assert!(grant_note.contains("env ANTHROPIC_API_KEY"));
        assert!(grant_note.contains("stopped"));
        assert!(in_rows.iter().any(|r| r["label"] == "Vault secret: OPENAI_API_KEY"));
    }

    #[test]
    fn busy_is_true_only_while_signed_out_login_url_is_pending() {
        assert!(!busy(&json!({})));
        let pending = json!({
            "enterprise": serde_json::to_string(&json!({
                "signedIn": false,
                "login": {"url": "https://enterprise.example.com/v1/auth/oauth/start?x=1"}
            })).unwrap()
        });
        assert!(busy(&pending));
        let signed_in = json!({
            "enterprise": serde_json::to_string(&json!({
                "signedIn": true,
                "login": {"url": "https://enterprise.example.com/v1/auth/oauth/start?x=1"}
            })).unwrap()
        });
        assert!(!busy(&signed_in));
    }

    #[test]
    fn curl_args_disable_rc_and_globbing_and_errors_are_sanitized() {
        let argv = curl_argv();
        assert_eq!(argv.first().copied(), Some("-q"));
        assert!(argv.contains(&"--globoff"));
        assert!(argv.contains(&"-K"));

        let err = api_error_msg(
            401,
            r#"{"error":{"message":"invalid token bpe_u_secret12345"}}"#,
        );
        assert!(err.starts_with("HTTP 401: "));
        assert!(!err.contains("bpe_u_secret12345"));
        assert!(err.contains("bpe_[redacted]"));
    }

    #[test]
    fn copy_mode_refuses_enterprise_network_actions() {
        assert!(copy::is_on("1"));
        assert!(!copy::is_on("0"));
    }

    #[tokio::test]
    async fn escrow_pairing_flow_binds_exchange_id_and_never_leaks_code() {
        let vm_id = rand_uuid();
        let ex_id = rand_uuid();
        let code = "PAIR999Z";
        let check = "616010";
        let sh = Arc::new(Shared::default());
        let routes = Arc::new(Mutex::new(vec![
            ("POST".into(), format!("/v1/vms/{vm_id}/pairing"), 200, json!({"id": ex_id})),
            ("GET".into(), format!("/v1/vms/{vm_id}/pairing?id={ex_id}"), 200, json!({"state": "wanted"})),
            ("GET".into(), format!("/v1/vms/{vm_id}/pairing?id={ex_id}"), 200, json!({"state": "code", "code": code})),
            ("PUT".into(), format!("/v1/vms/{vm_id}/pairing/check"), 204, json!({"__echoBody": true})),
            ("POST".into(), format!("/v1/vms/{vm_id}/pairing"), 404, json!({"error": {"message": "not found"}})),
        ]));
        let url = spawn_mock_enterprise(routes.clone()).await;

        let (rx_id, rx_code) = match request_escrow_code(&url, "bpe_u_test", &vm_id, || true)
            .await
            .unwrap()
        {
            EscrowOutcome::Code(id, code) => (id, code),
            other => panic!("expected escrow code, got {other:?}"),
        };
        assert_eq!(rx_id, ex_id);
        assert_eq!(rx_code, code);
        assert!(
            !sh.view().to_string().contains(code),
            "pairing code must never be placed into Shared::view"
        );

        deposit_escrow_check(&url, "bpe_u_test", &vm_id, &rx_id, check)
            .await
            .unwrap();

        let fallback = request_escrow_code(&url, "bpe_u_test", &vm_id, || true)
            .await
            .unwrap();
        assert_eq!(fallback, EscrowOutcome::Unavailable, "404 must return EscrowOutcome::Unavailable");
        assert!(routes.lock().unwrap().is_empty(), "all mock routes should have been consumed");
    }

    #[tokio::test]
    async fn deterministic_vm_port_is_stable_and_distinct_per_vm() {
        let nil_id = "00000000-0000-0000-0000-000000000000";
        let vm_a = "11110000-0000-0000-0000-000000000001";
        let vm_b = "11110000-0000-0000-0000-000000000002";
        assert_eq!(preferred_vm_port(nil_id), 41000);
        assert_eq!(preferred_vm_port(vm_a), preferred_vm_port(vm_a));
        assert!((41000..=49999).contains(&preferred_vm_port(vm_a)));
        assert_ne!(preferred_vm_port(vm_a), preferred_vm_port(vm_b));

        let th = test_hub("vmport").await;
        let p_a = allocate_peer_listen_for_vm(&th.hub, vm_a).await.unwrap();
        let p_b = allocate_peer_listen_for_vm(&th.hub, vm_b).await.unwrap();
        assert_ne!(p_a, p_b, "two distinct VMs must not collide on the same loopback port");
        assert_eq!(
            th.hub.setting(&vm_port_key(vm_a)).await.as_deref(),
            p_a.rsplit(':').next()
        );
    }

    #[test]
    fn stale_bridge_generation_cannot_overwrite_newer_bridge_state() {
        let sh = Arc::new(Shared::default());
        {
            let mut g = sh.st.lock().unwrap();
            g.next_bridge_gen = 2;
            g.bridges.insert(
                "vm-b".into(),
                BridgeProcess {
                    gen: 2,
                    vm_id: "vm-b".into(),
                    vm_name: "VM B".into(),
                    peer_listen: "http://127.0.0.1:42002".into(),
                    status: "paired".into(),
                    last_error: String::new(),
                    stop_tx: None,
                },
            );
            g.note = "Paired with VM B over reverse link.".into();
        }

        // Stale gen 1 task tries to overwrite state/error/note: must be ignored.
        set_bridge_pair_state(
            &sh,
            1,
            "vm-b",
            "http://127.0.0.1:42002",
            "connected",
            Some("stale timeout".into()),
            Some("stale note".into()),
        );
        let g = sh.st.lock().unwrap();
        let b = g.bridges.get("vm-b").unwrap();
        assert_eq!(b.status, "paired");
        assert!(b.last_error.is_empty());
        assert_eq!(g.note, "Paired with VM B over reverse link.");
    }

    #[test]
    fn rows_show_paired_over_reverse_link_status() {
        let info = json!({
            "enterprise": serde_json::to_string(&json!({
                "signedIn": true,
                "url": DEFAULT_URL,
                "email": "dev@acme.test",
                "vms": [{"id": "vm-1", "name": "pcb-worker", "state": "running", "tunnelState": "connected_mtls"}],
                "bridge": {
                    "vmId": "vm-1",
                    "vmName": "pcb-worker",
                    "peerListen": "http://127.0.0.1:3796",
                    "status": "paired",
                    "lastError": ""
                }
            })).unwrap()
        });
        let r = rows(&info, &|_| String::new());
        let vm_row = r.iter().find(|row| row["label"] == "Cloud VM: pcb-worker").unwrap();
        let note = vm_row["note"].as_str().unwrap();
        assert_eq!(note, "Running · Connected and paired with this computer: it is in Your machines above", "plain words, no relay, bridge or port");
    }

    #[test]
    fn cloud_connection_note_tracks_pairing_even_when_the_vm_is_running() {
        for (status, error, phase, expected) in [
            ("connecting", "", "connecting", "Waiting to pair with this computer…"),
            ("pairing", "", "connecting", "Pairing with this computer…"),
            ("connected", "Pairing service unavailable", "failed",
                "Connection to this computer was not completed · Pairing service unavailable"),
        ] {
            let info = json!({"enterprise":json!({"signedIn":true,
                "vms":[{"id":"vm-1","name":"Lab","state":"running","tunnelState":"online","region":"us-east"}],
                "bridges":[{"vmId":"vm-1","status":status,"lastError":error}]}).to_string()});
            let all = rows(&info, &|_| String::new());
            let vm = all.iter().find(|r| r["vmId"] == "vm-1").unwrap();
            assert_eq!(vm["phase"],phase);
            assert_eq!(vm["note"],format!("Running · us-east · {expected}"));
        }
    }

    #[test]
    fn write_credentials_preserves_unified_enterprise_secrets_schema() {
        let dir = crate::plat::tmp::dir("ent-unified-schema");
        let orig = crate::enterprise::Secrets {
            url: "https://enterprise.example.com".into(),
            token: "bpe_u_old_token".into(),
            org_slug: "acme".into(),
            email: "person@example.com".into(),
            org_name: "Acme Corp".into(),
            display_name: "Alex".into(),
            expires_at: "2027-01-01T00:00:00Z".into(),
        };
        crate::enterprise::write_secrets(&dir, &orig).unwrap();

        // Updating token for the same URL via enterprise_hub::write_credentials preserves all 5 metadata fields.
        write_credentials(&dir, "https://enterprise.example.com/", "bpe_u_new_token").unwrap();
        assert_credential_file(&dir);
        let after = crate::enterprise::read_secrets(&dir).unwrap();
        assert_eq!(after.url, "https://enterprise.example.com");
        assert_eq!(after.token, "bpe_u_new_token");
        assert_eq!(after.org_slug, "acme");
        assert_eq!(after.email, "person@example.com");
        assert_eq!(after.org_name, "Acme Corp");
        assert_eq!(after.display_name, "Alex");
        assert_eq!(after.expires_at, "2027-01-01T00:00:00Z");
        assert_eq!(
            read_credentials(&dir).unwrap(),
            Some(("https://enterprise.example.com".into(), "bpe_u_new_token".into()))
        );

        // Switching to a different Enterprise URL clears stale org metadata from the old server.
        write_credentials(&dir, "https://other.example.com", "bpe_u_other_token").unwrap();
        let switched = crate::enterprise::read_secrets(&dir).unwrap();
        assert_eq!(switched.url, "https://other.example.com");
        assert_eq!(switched.token, "bpe_u_other_token");
        assert!(switched.org_slug.is_empty());
        assert!(switched.email.is_empty());
    }

    #[tokio::test]
    async fn multiplexed_bridges_coexist_in_view_rows_and_disconnect_independently() {
        let sh = Arc::new(Shared::default());
        let (tx_a, mut rx_a) = oneshot::channel();
        let (tx_b, mut rx_b) = oneshot::channel();
        {
            let mut g = sh.st.lock().unwrap();
            g.signed_in = true;
            g.url = DEFAULT_URL.into();
            g.selected_vm = Some("vm-b".into());
            g.vms = vec![
                VmSummary { id: "vm-a".into(), name: "alpha".into(), kind: String::new(), state: "running".into(), tunnel_state: "connected_mtls".into(), region: String::new(), assigned_user_id: String::new() },
                VmSummary { id: "vm-b".into(), name: "beta".into(), kind: String::new(), state: "running".into(), tunnel_state: "connected_mtls".into(), region: String::new(), assigned_user_id: String::new() },
            ];
            g.bridges.insert("vm-a".into(), BridgeProcess {
                gen: 1, vm_id: "vm-a".into(), vm_name: "alpha".into(),
                peer_listen: "http://127.0.0.1:41001".into(), status: "paired".into(),
                last_error: "reconnect timed out".into(), stop_tx: Some(tx_a),
            });
            g.bridges.insert("vm-b".into(), BridgeProcess {
                gen: 2, vm_id: "vm-b".into(), vm_name: "beta".into(),
                peer_listen: "http://127.0.0.1:41002".into(), status: "connected".into(),
                last_error: String::new(), stop_tx: Some(tx_b),
            });
        }

        let v = sh.view();
        assert_eq!(v["bridges"].as_array().unwrap().len(), 2);
        assert_eq!(v["bridge"]["vmId"], "vm-b", "primary bridge follows selectedVm for backwards compatibility");

        // Each VM shows its own pairing phase, including errors on a non-selected VM.
        let info = json!({"enterprise": serde_json::to_string(&v).unwrap()});
        let r = rows(&info, &|_| String::new());
        let row_a = r.iter().find(|row| row["label"] == "Cloud VM: alpha").unwrap();
        let row_b = r.iter().find(|row| row["label"] == "Cloud VM: beta").unwrap();
        assert_eq!(row_a["phase"], "failed");
        assert!(row_a["note"].as_str().unwrap().contains("Connection to this computer was not completed"));
        assert!(row_a["note"].as_str().unwrap().contains("reconnect timed out"), "non-selected VM row must show its own lastError");
        assert_eq!(row_b["phase"], "connecting");
        assert!(row_b["note"].as_str().unwrap().contains("Waiting to pair with this computer"));
        assert!(!row_b["note"].as_str().unwrap().contains("reconnect timed out"), "selected VM row must not bleed another VM's error");

        // Disconnecting vm-a stops only vm-a and leaves vm-b alive.
        stop_bridge_for(&sh, "vm-a").await;
        assert!(rx_a.try_recv().is_ok(), "vm-a stop signal sent");
        assert!(rx_b.try_recv().is_err(), "vm-b remains running");
        assert_eq!(sh.st.lock().unwrap().bridges.len(), 1);
        assert!(sh.st.lock().unwrap().bridges.contains_key("vm-b"));

        stop_all_bridges(&sh).await;
        assert!(rx_b.try_recv().is_ok(), "vm-b stopped on stop_all_bridges");
        assert!(sh.st.lock().unwrap().bridges.is_empty());
    }

    #[tokio::test]
    async fn enterprise_hub_enforces_vm_and_secrets_capabilities_and_surfaces_seat_tier_rows() {
        use crate::enterprise::policy;

        let th = test_hub("ent-hub-policy").await;
        let sh = Arc::new(Shared::default());
        let vm_id = rand_uuid();
        let sec_id = rand_uuid();
        let tok = "bpe_u_policy_hub_test";
        write_credentials(&th.cfg.home, "http://127.0.0.1:9999", tok).unwrap();

        // Install a policy where compute.vm.use and secrets.read are hard-denied.
        let resp = policy::parse_policy_response(
            &json!({
                "seatTier": "bot_only",
                "governancePolicy": {
                    "hardDeniedCapabilities": ["compute.vm.use", "secrets.read"]
                }
            })
            .to_string(),
        )
        .unwrap();
        let resolved = policy::resolve_policy(
            Some(&policy::MePolicyHints { role: "engineer".into(), ..Default::default() }),
            Some(&resp),
            1000,
        );
        policy::set_active(&th.cfg.home, resolved);

        let err_vm = act(&th, &sh, "enterprise-vm-connect", &vm_id, &json!({})).await.unwrap_err();
        assert!(err_vm.contains("blocked"), "{err_vm}");
        let err_sec = act(&th, &sh, "enterprise-vm-secrets", &vm_id, &json!({})).await.unwrap_err();
        assert!(err_sec.contains("blocked"), "{err_sec}");
        let err_grant = act(&th, &sh, "enterprise-vm-secret-grant", &format!("{vm_id}:{sec_id}"), &json!({}))
            .await
            .unwrap_err();
        assert!(err_grant.contains("blocked"), "{err_grant}");

        // Rows surface seat tier and revoked warning cleanly with zero forbidden copy.
        let bot_info = json!({
            "enterprise": serde_json::to_string(&json!({
                "signedIn": true,
                "url": DEFAULT_URL,
                "email": "dev@acme.test",
                "tenantName": "Acme",
                "role": "engineer",
                "seatTier": "bot_only",
                "policy": { "enforced": true, "status": "active", "seatTier": "bot_only" },
                "vms": []
            })).unwrap()
        });
        let r = rows(&bot_info, &|_| String::new());
        let dump = serde_json::to_string(&r).unwrap().to_ascii_lowercase();
        assert!(dump.contains("persistent bot-only"), "{dump}");
        assert!(!dump.contains("boat") && !dump.contains("cloud hub") && !dump.contains("relay") && !dump.contains("bridge"));

        let rev_info = json!({
            "enterprise": serde_json::to_string(&json!({
                "signedIn": true,
                "url": DEFAULT_URL,
                "email": "dev@acme.test",
                "policy": { "enforced": true, "status": "revoked", "error": "token revoked" },
                "vms": []
            })).unwrap()
        });
        let r_rev = rows(&rev_info, &|_| String::new());
        assert!(r_rev.iter().any(|row| row["label"] == "Organization policy" && row["tone"] == "bad"));
        policy::clear(&th.cfg.home);
    }

    #[tokio::test]
    async fn refresh_soon_fetches_new_cloud_hubs_in_background_and_throttles_repeats() {
        let th = test_hub("refresh-soon").await;
        let sh = Arc::new(Shared::default());
        let vm_id = rand_uuid();
        let routes = Arc::new(Mutex::new(vec![
            ("GET".into(), "/v1/me".into(), 200, json!({"email": "person@example.com", "tenantName": "Acme", "role": "org_admin"})),
            ("GET".into(), "/v1/policy".into(), 404, json!({})),
            ("GET".into(), "/v1/vms".into(), 200, json!([{"id": vm_id, "name": "Bot Home", "state": "running", "tunnelState": "connected_mtls", "region": "us-east"}])),
        ]));
        let url = spawn_mock_enterprise(routes.clone()).await;
        write_credentials(&th.cfg.home, &url, "bpe_u_refresh_soon_tok").unwrap();

        // Signed-out state is a no-op.
        refresh_soon_with(&th.hub, &sh);
        assert_eq!(routes.lock().unwrap().len(), 3);

        // Signed-in state triggers one background refresh and populates vms + hub.info.
        sh.st.lock().unwrap().signed_in = true;
        refresh_soon_with(&th.hub, &sh);
        // Immediate repeat while in flight or within 20 s throttle window is a no-op.
        refresh_soon_with(&th.hub, &sh);

        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let done = {
                    let g = sh.st.lock().unwrap();
                    !g.refresh_in_flight && g.vms.iter().any(|v| v.id == vm_id && v.name == "Bot Home")
                };
                if done {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("background refresh_soon should populate new Cloud Hub");

        assert!(routes.lock().unwrap().is_empty(), "all 3 mock routes consumed once");
        // Another immediate call after completion is still throttled (< 20 s).
        refresh_soon_with(&th.hub, &sh);
        assert!(!sh.st.lock().unwrap().refresh_in_flight);
        assert!(th.hub.info_now()["enterprise"].as_str().unwrap_or("").contains("Bot Home"));
    }

    #[tokio::test]
    async fn serve_sync_recovers_revoked_cloud_hub_and_is_idempotent() {
        use crate::enterprise::policy;
        let th = test_hub("enterprise-sync").await;
        let bad_url = serve_sync(&th.hub, &json!({"url": "http://evil.example.com", "token": "bpe_tok"})).await;
        assert_eq!(bad_url["ok"], false);
        let bad_tok = serve_sync(&th.hub, &json!({"url": "https://enterprise.example.com", "token": "bad\ntok"})).await;
        assert_eq!(bad_tok["ok"], false);

        // Simulate a headless Cloud Hub with an expired token stuck in Revoked state.
        write_credentials(&th.cfg.home, "https://enterprise.example.com", "bpe_u_expired_tok").unwrap();
        policy::set_revoked(&th.cfg.home, "Sign-in expired or token revoked.");
        assert!(matches!(policy::state_for(&th.cfg.home), policy::PolicyState::Revoked { .. }));

        let routes = Arc::new(Mutex::new(vec![
            ("GET".into(), "/v1/me".into(), 200, json!({"email": "person@example.com", "tenantName": "Acme", "role": "org_admin"})),
            ("GET".into(), "/v1/policy".into(), 404, json!({})),
        ]));
        let url = spawn_mock_enterprise(routes.clone()).await;

        let r1 = serve_sync(&th.hub, &json!({"url": url, "token": "bpe_u_fresh_tok"})).await;
        assert_eq!(r1["ok"], true, "{r1}");
        assert_eq!(r1["changed"], true, "{r1}");
        assert!(matches!(policy::state_for(&th.cfg.home), policy::PolicyState::Active(_)));
        assert_eq!(read_credentials(&th.cfg.home).unwrap(), Some((url.clone(), "bpe_u_fresh_tok".into())));

        // Second identical sync is a no-op (no extra control-plane calls).
        let r2 = serve_sync(&th.hub, &json!({"url": url, "token": "bpe_u_fresh_tok"})).await;
        assert_eq!(r2["ok"], true, "{r2}");
        assert_eq!(r2["changed"], false, "{r2}");
        assert!(routes.lock().unwrap().is_empty());
        policy::clear(&th.cfg.home);
    }
}
