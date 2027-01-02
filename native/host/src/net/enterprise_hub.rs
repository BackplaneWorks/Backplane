//! Native Backplane Enterprise integration for Remote VMs (remote hubs):
//! PKCE browser sign-in or token entry, `<home>/secrets/enterprise.json` atomic
//! 0600 storage, supervised `backplane cloud connect` tunnel lifecycle,
//! per-VM vault secret grants, and `Settings -> Machines` rows.

use crate::api::{Caller, Fut, RpcHandler};
use crate::copy;
use crate::hub::{now_ms, Hub};
use crate::net::{pairing::urandom, settings_backup};
use crate::plat::hub::hostname;
use crate::proc::{tokio_cmd, Kind};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use uuid::Uuid;

mod reopen;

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
    login_gen: u64,
    /// Multiplexed Enterprise relay bridges, keyed by `vm_id` so multiple remote hubs stay connected concurrently.
    bridges: HashMap<String, BridgeProcess>,
    next_bridge_gen: u64,
    autolink: super::enterprise_autolink::AutolinkState,
    last_refresh_at_ms: u64,
    refresh_in_flight: bool,
    loading_vms: bool,
    note: String,
    err: String,
    /// `/v1/me`'s `userId`: a Cloud Hub made here is assigned to it (net/enterprise_create.rs)
    me_user_id: String,
    /// `/v1/me`'s permissions include `vm_manage`
    may_create: bool,
    /// a `POST /v1/vms` in flight, and the last one's refusal in plain words
    creating: bool,
    create_error: String,
    /// when the person requested Cloud Hub creation
    onboard_started_ms: u64,
    /// (the real ones are this process's alone, and the tests run side by side)
    #[cfg(test)]
    test_cli: Option<CloudCli>,
    #[cfg(test)]
    test_peering: Option<Arc<super::peering::Peering>>,
    #[cfg(test)]
    test_hello_tries: Option<u32>,
}

#[derive(Default)]
pub struct Shared {
    st: Mutex<State>,
    /// held while a bridge is remembered or forgotten (enterprise_hub/reopen.rs), so a Disconnect and a Connect never cross
    keep: tokio::sync::Mutex<()>,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

pub fn shared() -> Arc<Shared> {
    SHARED.get_or_init(|| Arc::new(Shared::default())).clone()
}

impl State {
    fn finish_refresh(&mut self, generation: u64, result: Result<(), String>) -> Result<bool, String> {
        if self.login_gen != generation { return Ok(false) }
        if let Err(e) = result {
            self.err = e.clone();
            return Err(e)
        }
        Ok(true)
    }

    fn replace_login(&mut self) -> u64 {
        self.login_gen += 1;
        self.refresh_in_flight = false;
        self.loading_vms = false;
        if let Some(tx) = self.login.take().and_then(|l| l.cancel_tx) { let _ = tx.send(()); }
        self.login_gen
    }

    // Cancel, replacement and the local save all take the same state lock.
    fn finish_login(&mut self, attempt: u64, save: impl FnOnce() -> Result<(), String>) -> bool {
        if self.login_gen != attempt { return false }
        self.login = None;
        match save() {
            Ok(()) => { self.err.clear(); true }
            Err(e) => { self.err = e; false }
        }
    }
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
            "loadingVms": g.loading_vms,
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
    let sh = shared();
    hub.register_rpc(Arc::new(Rpc(sh.clone())));
    begin(hub, &sh);
}

/// What this hub does for Enterprise as it starts: its own link, the account, and the bridges the person left open.
fn begin(hub: &Arc<Hub>, sh: &Arc<Shared>) {
    let signed_in = read_credentials(&hub.cfg.home);
    let signed_out = matches!(signed_in, Ok(None));
    if let Ok(Some((url, _))) = signed_in {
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
                // (also when the server did not answer: the supervisors try again)
                reopen::reopen_kept(&h, &s, copy::on()).await;
                s.publish(&h).await;
            }
        });
    } else {
        let h = hub.clone();
        let s = sh.clone();
        tokio::spawn(async move {
            // signed out while this hub was not running (`backplane cloud logout`)
            if signed_out { reopen::close(&h, &s, None).await; }
            s.publish(&h).await
        });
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



/// Stop all active Enterprise VM bridges immediately after token revocation or policy drop.
pub(crate) async fn stop_bridges_on_policy_drop(hub: &Arc<Hub>, sh: &Arc<Shared>) {
    stop_all_bridges(sh).await;
    reopen::close_if_revoked(hub, sh).await;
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
            g.replace_login();
            // The next profile belongs to a new session, even at the same URL.
            g.email.clear();
            g.tenant_name.clear();
            g.role.clear();
            g.vms.clear();
            g.selected_vm = None;
            g.vm_grants.clear();
            g.vault_secrets.clear();
            g.me_user_id.clear();
            g.may_create = false;
            g.create_error.clear();
            g.onboard_started_ms = 0;
            g.last_refresh_at_ms = 0;
            g.loading_vms = !copy::on();
            g.note.clear();
            g.signed_in = true;
            g.url = url;
            g.policy = pol.summary_json();
            g.seat_tier = pol
                .resolved()
                .map(|p| p.seat_tier.as_str().to_string())
                .unwrap_or_default();
            g.err.clear();
        }
        // A successful refresh pushes credentials to connected VM bridges.
        stop_all_bridges(sh).await;
        sh.publish(hub).await;
        refresh_soon_with(hub, sh);
        if !copy::on()
            && super::enterprise_autolink::enabled_for(sh)
            && pol.check_capability(crate::enterprise::policy::Capability::MachinesPair).is_ok()
        {
            super::enterprise_autolink::ensure_started(hub, sh).await;
        }
    }
}


/// Once the sign-in is off the disk: a Connect pressed while the sign-out was asking the server began with the old one. It is closed
/// here, or finds `login_gen` moved before it has a bridge to close.
pub(crate) async fn close_after_signout(hub: &Arc<Hub>, sh: &Arc<Shared>) {
    sh.st.lock().unwrap().replace_login();
    reopen::close(hub, sh, None).await;
}

pub(crate) async fn sync_before_signout_with(hub: &Arc<Hub>, sh: &Arc<Shared>) {
    sh.st.lock().unwrap().replace_login();
    reopen::close(hub, sh, None).await;
    super::enterprise_autolink::unlink_and_stop(hub, sh, false).await;
    {
        let mut g = sh.st.lock().unwrap();
        g.signed_in = false;
        g.loading_vms = false;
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
    let generation = {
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
        g.login_gen
    };
    let hub = hub.clone();
    let sh = sh.clone();
    tokio::spawn(async move {
        if sh.st.lock().unwrap().login_gen != generation { return }
        let result = refresh_account(&hub, &sh).await;
        {
            let mut g = sh.st.lock().unwrap();
            if g.login_gen != generation { return }
            if let Err(e) = result { g.err = e; }
            g.loading_vms = false;
            g.refresh_in_flight = false;
            g.last_refresh_at_ms = now_ms();
        }
        sh.publish(&hub).await;
    });
}

/// Write `<home>/secrets/enterprise.json` using the unified `crate::enterprise::Secrets` schema
/// (preserving org/profile metadata only for the same Enterprise URL and token, and
/// atomically writing `0600` in a `0700` directory via `crate::enterprise::write_secrets`).
pub fn write_credentials(home: &Path, url: &str, token: &str) -> Result<(), String> {
    let clean_url = normalize_enterprise_url(url)?;
    let tok = token.trim();
    if tok.is_empty() || tok.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return Err("Enterprise token is empty or contains invalid characters".into());
    }
    let mut secrets = crate::enterprise::read_secrets(home)
        .filter(|existing| existing.url == clean_url && existing.token == tok)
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
    crate::enterprise::remove_secrets(home)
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

const UNREACHABLE: &str = "Can't reach the server.";

fn curl_exit_error(status: std::process::ExitStatus) -> String {
    match status.code() {
        Some(6 | 7 | 28) => UNREACHABLE.into(),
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
    // Invalid too: a new sign-in waits for its own policy, and only a good answer opens the gate.
    if matches!(policy::state_for(&hub.cfg.home), PolicyState::Unverified { .. } | PolicyState::Invalid { .. }) {
        // an answer for an account that was replaced meanwhile says nothing about the one signed in now
        let current = || matches!(read_credentials(&hub.cfg.home), Ok(Some((u, t))) if u == url && t == token);
        let profile = api_call("GET", &format!("{url}/v1/me"), Some(token), None).await;
        if !current() { return }
        let me_hints = match profile {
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
        if !current() { return }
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
    let generation = sh.st.lock().unwrap().login_gen;
    let profile = api_call("GET", &format!("{url}/v1/me"), Some(token), None).await?;
    refresh_from_profile(home, url, token, sh, generation, profile).await
}

async fn refresh_from_profile(
    home: &Path,
    url: &str,
    token: &str,
    sh: &Arc<Shared>,
    generation: u64,
    (me_status, me_body): (u16, String),
) -> Result<(), String> {
    use crate::enterprise::policy;
    let current = || {
        let g = sh.st.lock().unwrap();
        if g.login_gen == generation { Ok(g) } else { Err("The sign-in changed.".to_string()) }
    };

    drop(current()?);
    if me_status == 401 || me_status == 403 {
        let msg = api_error_msg(me_status, &me_body);
        policy::set_revoked(home, msg.clone());
        stop_all_bridges(sh).await;
        let mut g = current()?;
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
            current()?.policy = policy::state_for(home).summary_json();
            return Err(e);
        }
    };
    let email = me["email"].as_str().unwrap_or("").to_string();
    let tenant_name = me["tenantName"].as_str().unwrap_or("").to_string();
    let role = me["role"].as_str().unwrap_or("").to_string();
    let me_user_id = me["userId"].as_str().filter(|u| Uuid::parse_str(u).is_ok()).unwrap_or("").to_string();
    let may_create = super::enterprise_create::may_create(&me);

    // Sync `/v1/policy` right after `/v1/me` (backward-compatible on 404/501; fail-closed on 401/403 or corrupt JSON).
    let policy_reply = api_call("GET", &format!("{url}/v1/policy"), Some(token), None).await;
    drop(current()?);
    match policy_reply {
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
            let mut g = current()?;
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
        drop(current()?);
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
            .ok_or("parse /v1/vms: not a list")?;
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
        let mut g = current()?;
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
    let generation = sh.st.lock().unwrap().login_gen;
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
        reopen::close(hub, sh, None).await;
        return Ok(());
    };
    let res = match api_call("GET", &format!("{url}/v1/me"), Some(&token), None).await {
        Ok(profile) => refresh_from_profile(&hub.cfg.home, &url, &token, sh, generation, profile).await,
        Err(e) => Err(e),
    };
    crate::enterprise::policy::publish_to_hub(hub).await;
    reopen::close_if_revoked(hub, sh).await;
    if !sh.st.lock().unwrap().finish_refresh(generation, res)? { return Ok(()) }
    // bridges a policy change closed: open again now that it lets them
    reopen::reopen_kept(hub, sh, copy::on()).await;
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

/// Why nothing gets through to `link`, a machine at `url`: it is a remote hub this computer reaches through Enterprise, and this
/// computer's own sign-in has expired or was revoked. None for every other link.
pub async fn link_needs_signin(hub: &Arc<Hub>, link: &str, url: &str) -> Option<String> {
    let state = crate::enterprise::policy::state_for(&hub.cfg.home);
    if !matches!(state, crate::enterprise::policy::PolicyState::Revoked { .. }) || super::machines::host(url) != "127.0.0.1" { return None }
    if !hub.settings_with_prefix(&vm_peer_key("")).await.values().any(|peer| peer == link) { return None }
    state.check_capability(crate::enterprise::policy::Capability::ComputeVmUse).err().map(|d| d.message)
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

// A browser can connect before it has a redirect to send. Keep both Cancel and
// the overall deadline active until an actual request line arrives.
async fn callback_line(listener: &TcpListener, idle: Duration) -> std::io::Result<(tokio::net::TcpStream, String)> {
    loop {
        let (mut stream, _) = listener.accept().await?;
        let mut line = String::new();
        let mut reader = BufReader::new(&mut stream);
        if let Ok(Ok(n)) = tokio::time::timeout(idle, reader.read_line(&mut line)).await {
            if n > 0 && line.ends_with('\n') { return Ok((stream, line)) }
        }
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
    attempt: u64,
) {
    let accept_res = tokio::select! {
        _ = &mut cancel_rx => { return; }
        _ = tokio::time::sleep(LOGIN_TIMEOUT) => {
            {
                let mut g = sh.st.lock().unwrap();
                if g.login_gen != attempt { return }
                g.login = None;
                g.err = "Enterprise sign-in timed out".into();
            }
            sh.publish(&hub).await;
            return;
        }
        res = callback_line(&listener, Duration::from_secs(5)) => res,
    };

    let Ok((mut stream, req_line)) = accept_res else {
        {
            let mut g = sh.st.lock().unwrap();
            if g.login_gen != attempt { return }
            g.login = None;
            g.err = "Enterprise sign-in callback listener closed".into();
        }
        sh.publish(&hub).await;
        return;
    };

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

    let code = code.filter(|c| !c.trim().is_empty());
    let (status_line, reply_html) = callback_page(code.is_some());
    let http_resp = format!(
        "HTTP/1.1 {status_line}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply_html}",
        reply_html.len()
    );
    let _ = stream.write_all(http_resp.as_bytes()).await;
    let _ = stream.shutdown().await;

    let Some(auth_code) = code else {
        {
            let mut g = sh.st.lock().unwrap();
            if g.login_gen != attempt { return }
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
            let saved = {
                let mut g = sh.st.lock().unwrap();
                if g.login_gen != attempt { return }
                let ok = g.finish_login(attempt, || {
                    if tok.is_empty() { return Err("Enterprise token exchange returned no token".into()) }
                    write_credentials(&hub.cfg.home, &url, &tok)
                });
                if ok {
                    g.org = org;
                    g.note = "Signed in to Backplane Enterprise.".into();
                }
                ok
            };
            if !saved { sh.publish(&hub).await; return }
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
            if g.login_gen != attempt { return }
            g.login = None;
            g.err = api_error_msg(st, &body);
        }
        Err(e) => {
            let mut g = sh.st.lock().unwrap();
            if g.login_gen != attempt { return }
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

/// How far `auto_pair_bridge` got.
enum BridgeOutcome {
    /// The remote hub answers and is linked with this one.
    Paired,
    /// It answers; the row says what stands in the way of pairing.
    Unpaired,
    /// Nothing answered through the bridge in time.
    NoAnswer,
}

fn peering_for(sh: &Arc<Shared>) -> Option<Arc<super::peering::Peering>> {
    #[cfg(test)]
    if let Some(p) = sh.st.lock().unwrap().test_peering.clone() { return Some(p) }
    let _ = sh;
    super::start::peering()
}

/// `may_pair`: the person's own Connect, which pairs when it must. A bridge that reopened by itself only uses the pairing there is.
#[allow(clippy::too_many_arguments)]
async fn auto_pair_bridge(
    hub: Arc<Hub>,
    sh: Arc<Shared>,
    bridge_gen: u64,
    url: String,
    token: String,
    vm_id: String,
    peer_listen: String,
    may_pair: bool,
) -> BridgeOutcome {
    let bridge_url = format!("http://{peer_listen}");
    let still_active = || {
        let g = sh.st.lock().unwrap();
        g.bridges
            .get(&vm_id)
            .is_some_and(|b| b.gen == bridge_gen && b.vm_id == vm_id && b.peer_listen == bridge_url)
    };
    let mut bridge_up = false;
    let hello_tries = 120;
    #[cfg(test)]
    let hello_tries = sh.st.lock().unwrap().test_hello_tries.unwrap_or(hello_tries);
    for _ in 0..hello_tries {
        if !still_active() {
            return BridgeOutcome::Unpaired;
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
    if !bridge_up { return BridgeOutcome::NoAnswer }

    // (a hub that is just starting opens its bridges before its own peering is up)
    let mut peering = peering_for(&sh);
    for _ in 0..240 {
        if peering.is_some() || may_pair { break }
        tokio::time::sleep(Duration::from_millis(250)).await;
        peering = peering_for(&sh);
    }
    let Some(peering) = peering else { return BridgeOutcome::Unpaired };

    let target_hp = super::machines::hostport(&bridge_url);
    let saved_peer = hub.setting(&vm_peer_key(&vm_id)).await.unwrap_or_default();
    let linked = || !saved_peer.is_empty()
        && peering.table.with(|t| {
            t.live()
                .iter()
                .any(|x| x.id == saved_peer && super::machines::hostport(&x.url) == target_hp)
        });
    if !may_pair {
        // the table of linked machines is read from the log as the hub starts, and may not be there yet
        for _ in 0..80 {
            if linked() || saved_peer.is_empty() { break }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
    if linked() {
        set_bridge_pair_state(&sh, bridge_gen, &vm_id, &bridge_url, "paired", Some(String::new()), None);
        sh.publish(&hub).await;
        push_to_link(&hub, &saved_peer).await;
        return BridgeOutcome::Paired;
    }
    if !may_pair {
        set_bridge_pair_state(&sh, bridge_gen, &vm_id, &bridge_url, "connected", Some(if saved_peer.is_empty() { "This computer is not paired with it yet. Press Retry to pair." } else { "This computer is no longer paired with it. Press Retry to pair again." }.into()), None);
        sh.publish(&hub).await;
        return BridgeOutcome::Unpaired;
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
            return BridgeOutcome::Unpaired;
        }
        Ok(EscrowOutcome::Cancelled) => return BridgeOutcome::Unpaired,
        Err(e) => {
            set_bridge_pair_state(&sh, bridge_gen, &vm_id, &bridge_url, "connected", Some(e), None);
            sh.publish(&hub).await;
            return BridgeOutcome::Unpaired;
        }
    };

    let pair_res = peering.pair_over_link(&hub, &bridge_url, &code).await;
    drop(code);
    let (attempt_id, check_code) = match pair_res {
        Ok(res) => res,
        Err(e) => {
            set_bridge_pair_state(&sh, bridge_gen, &vm_id, &bridge_url, "connected", Some(e), None);
            sh.publish(&hub).await;
            return BridgeOutcome::Unpaired;
        }
    };

    if let Err(e) = deposit_escrow_check(&url, &token, &vm_id, &exchange_id, &check_code).await {
        set_bridge_pair_state(&sh, bridge_gen, &vm_id, &bridge_url, "connected", Some(e), None);
        sh.publish(&hub).await;
        return BridgeOutcome::Unpaired;
    }

    for _ in 0..120 {
        if !still_active() {
            return BridgeOutcome::Unpaired;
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
                return BridgeOutcome::Paired;
            }
            Some("refused") | Some("failed") => {
                let err = st["error"]
                    .as_str()
                    .unwrap_or("Remote hub pairing did not complete")
                    .to_string();
                set_bridge_pair_state(&sh, bridge_gen, &vm_id, &bridge_url, "connected", Some(err), None);
                sh.publish(&hub).await;
                return BridgeOutcome::Unpaired;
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
    BridgeOutcome::Unpaired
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
    let pref_listener = if pref_taken_by_peer { None } else { TcpListener::bind(&pref_addr).await.ok() };
    let chosen = if let Some(l) = pref_listener {
        l.local_addr().map(|a| a.to_string()).unwrap_or(pref_addr)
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

/// Start the program that holds the bridge to `vm_id`; its local address with it. `wake`: the person pressed Connect, so a stopped
/// hub may be started. Without it the program gets `--no-wake`; the standalone relay client does not have that switch and is not run.
async fn start_bridge(hub: &Arc<Hub>, sh: &Arc<Shared>, url: &str, vm_id: &str, wake: bool) -> Result<(tokio::process::Child, String), String> {
    let local_hub = hub_local_url(hub);
    #[cfg(test)]
    let cli = sh.st.lock().unwrap().test_cli.clone().unwrap_or_else(resolve_cloud_cli);
    #[cfg(not(test))]
    let cli = { let _ = sh; resolve_cloud_cli() };
    if !wake && cli.legacy { return Err("This relay client cannot promise to leave a stopped Cloud Hub asleep. Press Connect to open the bridge.".into()) }
    let peer_listen = allocate_peer_listen_for_vm(hub, vm_id).await?;
    let token_file = secret_path(&hub.cfg.home);

    let mut cmd = tokio_cmd(Kind::Net, &cli.bin);
    cmd.args(cli.head(CloudCmd::Connect));
    cmd.args([
        "--api-url",
        url,
        cli.vm_flag(),
        vm_id,
        "--token-file",
        &token_file.to_string_lossy(),
        "--local-hub",
        &local_hub,
        "--peer-listen",
        &peer_listen,
    ]);
    if !wake { cmd.arg("--no-wake"); }
    if let Ok(ca) = std::env::var("BP_ENT_CA_CERT") {
        if !ca.trim().is_empty() {
            cmd.args(["--ca-cert", ca.trim()]);
        }
    }
    cmd.kill_on_drop(true).stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // it ends with this hub however this hub ends: one left behind would hold the port the next start needs
    crate::plat::proc::agent_group(&mut cmd);
    let child = cmd.spawn().map_err(|e| format!("start remote hub bridge ({}): {e}", cli.bin))?;
    if let Some(pid) = child.id() { crate::plat::proc::adopt(pid, true); }
    Ok((child, peer_listen))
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
        if g.onboard_started_ms == 0 { g.onboard_started_ms = now_ms(); }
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
            let attempt = sh.st.lock().unwrap().replace_login();
            let start_url = match pick_login_url(&url, &org, value.trim(), &redirect, &challenge).await {
                Ok(start) => start,
                Err(message) if fields["setup"] == true && message == UNREACHABLE => {
                    // Publish the inline setup error instead of a second RPC refusal.
                    let mut g = sh.st.lock().unwrap();
                    if g.login_gen == attempt {
                        g.err = message;
                    }
                    return Ok(json!({}));
                }
                Err(message) => return Err(message),
            };
            let (cancel_tx, cancel_rx) = oneshot::channel();
            {
                let mut g = sh.st.lock().unwrap();
                if g.login_gen != attempt { return Ok(json!({})) }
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
                finish_pkce_callback(listener, cancel_rx, h, s, url, org, verifier, attempt).await;
            });
            Ok(json!({"url": start_url}))
        }
        "enterprise-login-cancel" => {
            let mut g = sh.st.lock().unwrap();
            g.replace_login();
            g.err.clear();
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
            let attempt = sh.st.lock().unwrap().replace_login();
            // A rejected candidate must never revoke the current account or
            // install its own grants. Validate first and reuse this profile.
            let profile = api_call("GET", &format!("{url}/v1/me"), Some(tok), None).await?;
            let checked = if profile.0 == 200 {
                serde_json::from_str::<Value>(&profile.1)
                    .map_err(|_| "Unreadable Enterprise profile.".to_string())
                    .and_then(|me| crate::enterprise::policy::parse_me_hints(&me).map(|_| me))
            } else {
                Err(api_error_msg(profile.0, &profile.1))
            };
            {
                let mut g = sh.st.lock().unwrap();
                if g.login_gen != attempt { return Err("Sign-in was cancelled or replaced.".into()) }
                if !g.finish_login(attempt, || {
                    let me = checked?;
                    let field = |key: &str| me[key].as_str().unwrap_or_default().to_string();
                    crate::enterprise::write_secrets(&hub.cfg.home, &crate::enterprise::Secrets {
                        url: url.clone(), token: tok.into(), email: field("email"),
                        org_slug: field("tenantSlug"), org_name: field("tenantName"),
                        display_name: field("displayName"), expires_at: String::new(),
                    })
                }) {
                    return Err(g.err.clone())
                }
                g.note = "Connected to Backplane Enterprise.".into();
            }
            let result = refresh_from_profile(&hub.cfg.home, &url, tok, sh, attempt, profile).await;
            crate::enterprise::policy::publish_to_hub(hub).await;
            result?;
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
            sh.st.lock().unwrap().replace_login();
            reopen::close(hub, sh, None).await;
            super::enterprise_autolink::unlink_and_stop(hub, sh, false).await;
            if let Ok(Some((url, token))) = read_credentials(&hub.cfg.home) {
                if !copy::on() {
                    let _ = api_call("POST", &format!("{url}/v1/auth/logout"), Some(&token), None).await;
                }
            }
            clear_credentials(&hub.cfg.home)?;
            crate::enterprise::policy::clear(&hub.cfg.home);
            close_after_signout(hub, sh).await;
            crate::enterprise::policy::publish_to_hub(hub).await;
            {
                let mut g = sh.st.lock().unwrap();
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
            let login = sh.st.lock().unwrap().login_gen;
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
                if g.login_gen != login { return Err("The sign-in changed. Press Connect again.".into()) }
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

            start_bridge(hub, sh, &url, &vm_id, true).await
            };
            let result = tokio::select! {
                // (a sign-in found revoked stops every bridge, this press too)
                _ = &mut stop_rx => { reopen::close_if_revoked(hub, sh).await; return Ok(json!({})) }
                result = prepare => result,
            };
            let (child, peer_listen) = match result {
                Ok(pair) => pair,
                Err(error) => {
                    set_bridge_pair_state(sh,bridge_gen,&vm_id,"","failed",Some(error.clone()),None);
                    sh.publish(hub).await;
                    // a refused Retry does not end a bridge the person had left open
                    if reopen::kept(hub, &vm_id).await {
                        tokio::spawn(reopen::supervise(hub.clone(), sh.clone(), bridge_gen, vm_id, stop_rx, reopen::Start::Refused));
                    }
                    return Err(error);
                }
            };
            if !reopen::keep(hub, sh, bridge_gen, &vm_id).await { return Ok(json!({})) }
            tokio::spawn(reopen::supervise(hub.clone(), sh.clone(), bridge_gen, vm_id.clone(), stop_rx, reopen::Start::Open(child, peer_listen.clone())));

            Ok(json!({"peerListen": format!("http://{peer_listen}"), "vmId": vm_id}))
        }
        "enterprise-vm-disconnect" => {
            let target = value.trim();
            reopen::close(hub, sh, (!target.is_empty()).then_some(target)).await;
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
            reopen::close(hub, sh, Some(&vm_id)).await;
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

/// While signing in or loading the initial VM profile, phones poll `machines.page`
/// every 2 s while `busy` is true so sign-in completion refreshes live.
pub fn busy(info: &Value) -> bool {
    let v = view_of(info);
    v["loadingVms"] == true || v["signedIn"] != true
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

    if v["loadingVms"] == true {
        r.push(row("Cloud VMs", "Checking Cloud VM access…", vec![]));
        return r;
    }
    if visible_vms.is_empty() && v["err"].as_str().is_some_and(|e| !e.is_empty()) && v["canCreateHub"] != true {
        r.push(row("Cloud VMs", "Could not check Cloud VM access. Refresh to try again.", vec![]));
        return r;
    }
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
        let phase = match bridge_info { None => "available", Some(("asleep", _)) => "asleep", Some(("reconnecting", _)) => "connecting", Some((_, err)) if !err.is_empty() => "failed", Some(("paired", _)) => "paired", Some(_) => "connecting" };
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
                ("asleep", _) => "This computer connects again when it runs; Connect wakes it now".to_string(),
                (_, "reconnecting") => "Not connected right now; this computer keeps trying".to_string(),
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
            "asleep" => vec![btn("Connect","enterprise-vm-connect",id,true),btn("Disconnect","enterprise-vm-disconnect",id,false)],
            "connecting" if bridge_info.is_some_and(|(s, _)| s == "reconnecting") => vec![btn("Retry","enterprise-vm-connect",id,true),btn("Disconnect","enterprise-vm-disconnect",id,false)],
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

fn callback_page(received: bool) -> (&'static str, &'static str) {
    if received {
        ("200 OK", "<!doctype html><html><body><h2>Return to Backplane</h2><p>Backplane is checking your sign-in. You may close this tab.</p></body></html>")
    } else {
        ("400 Bad Request", "<!doctype html><html><body><h2>Sign-in did not complete</h2><p>Return to Backplane to retry.</p></body></html>")
    }
}

#[test]
fn callback_does_not_promise_sign_in_before_exchange() {
    let (status, page) = callback_page(true);
    assert_eq!(status, "200 OK");
    assert!(page.contains("checking your sign-in") && !page.contains("Signed in"));
    assert_eq!(callback_page(false).0, "400 Bad Request");
}

#[cfg(test)]
mod tests {
    use super::*;
    /// For what comes by itself when the code is right: only a fault waits this long, however slow the box.
    pub(super) const STUCK: Duration = Duration::from_secs(60);
    #[cfg(unix)]
    use crate::plat::fs::PermissionsExt;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn a_silent_browser_connection_does_not_take_the_callback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _idle = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut browser = tokio::net::TcpStream::connect(addr).await.unwrap();
        browser.write_all(b"GET /callback HTTP/1.1\r\n").await.unwrap();
        let (_, line) = tokio::time::timeout(Duration::from_secs(2),
            callback_line(&listener, Duration::from_millis(50))).await.unwrap().unwrap();
        assert_eq!(line, "GET /callback HTTP/1.1\r\n");
    }

    pub(super) fn rand_uuid() -> String {
        let bytes: [u8; 16] = urandom(16).try_into().expect("16 random bytes");
        Uuid::from_bytes(bytes).to_string()
    }

    pub(super) async fn test_hub(label: &str) -> crate::hub::TestHub {
        let tmp = crate::plat::tmp::dir(&format!("bp-ent-{label}"));
        let cfg = crate::hub::Cfg {
            home: tmp.path().to_path_buf(),
            version: "0.16.0-test".into(),
            commit: "test".into(),
            listen: "127.0.0.1:3797".into(),
            os: "linux".into(),
            arch: "x64".into(),
        };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({"remoteReady": true, "shown": {}, "session": {}, "cmds": []}) }))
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

    #[test]
    fn stale_regular_refresh_stays_quiet() {
        let mut g = State::default();
        let previous = g.login_gen;
        let new = g.replace_login();
        g.err = "new message".into();
        assert_eq!(g.finish_refresh(previous, Err("The sign-in changed.".into())), Ok(false));
        assert_eq!(g.err, "new message");
        assert_eq!(g.finish_refresh(new, Err("offline".into())), Err("offline".into()));
        assert_eq!(g.err, "offline");
    }

    #[test]
    fn late_enterprise_login_cannot_save_or_clear_its_replacement() {
        let mut g = State::default();
        let first = g.replace_login();
        g.replace_login(); // Cancel
        assert!(!g.finish_login(first, || panic!("cancelled write")));
        let next = g.replace_login();
        g.err = "new attempt".into();
        assert!(!g.finish_login(first, || Err("late error".into())));
        assert_eq!(g.err, "new attempt");
        assert!(g.finish_login(next, || Ok(())));
        assert!(g.err.is_empty());
    }

    #[tokio::test]
    async fn rpc_signin_loads_vm_controls_and_forgets_the_previous_account() {
        let th = test_hub("vm-signin").await;
        let sh = Arc::new(Shared::default());
        let routes = Arc::new(Mutex::new(vec![
            ("*GET".into(), "/v1/policy".into(), 404, json!({})),
            ("*GET".into(), "/v1/vms".into(), 200, json!([])),
        ]));
        let url = spawn_mock_enterprise(routes.clone()).await;
        for (role, permissions) in [
            ("org_admin", json!(["vm_use", "vm_manage"])),
            ("engineer", json!(["vm_use"])),
        ] {
            let profile = json!({"role": role, "userId": rand_uuid(), "permissions": permissions});
            routes.lock().unwrap().push(("GET".into(), "/v1/me".into(), 200, profile));
            write_credentials(&th.cfg.home, &url, &format!("bpe_u_test_{role}")).unwrap();
            sync_after_signin_with(&th.hub, &sh).await;
            let initial = th.info_now();
            assert_eq!(view_of(&initial)["vms"], json!([]));
            assert!(busy(&initial));
            let cloud = |info: &Value| rows(info, &|_| String::new()).into_iter()
                .find(|r| r["label"] == "Cloud VMs").unwrap();
            assert_eq!(cloud(&initial)["buttons"], json!([]));
            tokio::time::timeout(Duration::from_secs(5), async {
                while busy(&th.info_now()) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await.expect("initial profile refresh");
            let info = th.info_now();
            assert_eq!(view_of(&info)["role"], role);
            let row = cloud(&info);
            let create = row["buttons"].as_array().unwrap().iter()
                .any(|b| b["action"] == "enterprise-vm-create" && b["on"] == true);
            assert_eq!(create, role == "org_admin", "{row}");
            if role == "org_admin" {
                sh.st.lock().unwrap().vms.push(VmSummary { id: rand_uuid(), ..Default::default() });
                sh.publish(&th.hub).await;
                assert_eq!(view_of(&th.info_now())["vms"].as_array().unwrap().len(), 1);
            }
        }
    }

    #[tokio::test]
    async fn a_connect_of_the_old_account_does_not_open_the_new_accounts_gate() {
        use crate::enterprise::policy::{state_for, PolicyState};
        let th = test_hub("old-connect").await;
        let sh = Arc::new(Shared::default());
        let url = spawn_mock_enterprise(Arc::new(Mutex::new(vec![
            ("*GET".into(), "/v1/me".into(), 200, json!({"email": "u@t.test", "tenantName": "T", "role": "org_admin"})),
            ("*GET".into(), "/v1/policy".into(), 404, json!({})),
        ]))).await;
        write_credentials(&th.cfg.home, &url, "bpe_u_old").unwrap();
        write_credentials(&th.cfg.home, &url, "bpe_u_new").unwrap();
        ensure_policy_synced(&th.hub, &url, "bpe_u_old", &sh).await;
        assert!(matches!(state_for(&th.cfg.home), PolicyState::Invalid { .. }));
        ensure_policy_synced(&th.hub, &url, "bpe_u_new", &sh).await;
        assert!(matches!(state_for(&th.cfg.home), PolicyState::Active(_)));
    }

    #[tokio::test]
    async fn create_is_single_flight_assigned_to_me_and_a_409_adopts_without_a_second_post() {
        let th = test_hub("create").await;
        let me = "3f1c2b8e-1d2a-4c55-9a7e-0e1f2a3b4c5d";
        let other = "9a9a9a9a-1111-4222-8333-444455556666";
        let (mine, theirs) = (rand_uuid(), rand_uuid());
        let tok = "bpe_u_test_create_secret_1234";
        let me_body = json!({"email": "u@t.test", "tenantName": "T", "role": "member", "userId": me, "permissions": ["vm_use", "vm_manage"]});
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

        // 6) without vm_manage nothing is posted and the person is told to ask an admin
        sh.st.lock().unwrap().may_create = false;
        let routes = Arc::new(Mutex::new(vec![("POST".into(), "/v1/vms".into(), 200, json!({"id": rand_uuid()}))]));
        let url = spawn_mock_enterprise(routes.clone()).await;
        assert!(create_hub_single_flight(&th.hub, &sh, &url, tok).await.unwrap_err().contains("admin"));
        assert_eq!(routes.lock().unwrap().len(), 1, "nothing posted");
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
    async fn unreachable_provider_discovery_reports_inline_in_setup() {
        let th = test_hub("offline-setup").await;
        let sh = Arc::new(Shared::default());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let fields = json!({"ent_url":url, "ent_org":"acme", "setup":true});
        let reply = act(&th.hub, &sh, "enterprise-login", "google", &fields).await.unwrap();
        assert!(reply.get("url").is_none());
        let view = sh.view();
        assert_eq!(view["err"], UNREACHABLE);
        assert!(view["login"].is_null());
        assert!(view["cloudProgress"].is_null());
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

        tokio::time::timeout(STUCK, async {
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
        crate::plat::tmp::exe(&shim, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\nsleep 30\n\n", args_log.display()));
        std::env::set_var("BP_ENT_RELAY_BIN", &shim);

        let out = act(&th, &sh, "enterprise-vm-connect", &vm_id, &json!({})).await.unwrap();
        assert_eq!(out["vmId"], vm_id);
        std::env::remove_var("BP_ENT_RELAY_BIN");

        tokio::time::timeout(STUCK, async {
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

        // Repeating the same credential preserves its metadata.
        write_credentials(&dir, "https://enterprise.example.com/", "bpe_u_old_token").unwrap();
        assert_credential_file(&dir);
        let after = crate::enterprise::read_secrets(&dir).unwrap();
        assert_eq!(after.url, "https://enterprise.example.com");
        assert_eq!(after.token, "bpe_u_old_token");
        assert_eq!(after.org_slug, "acme");
        assert_eq!(after.email, "person@example.com");
        assert_eq!(after.org_name, "Acme Corp");
        assert_eq!(after.display_name, "Alex");
        assert_eq!(after.expires_at, "2027-01-01T00:00:00Z");
        // A different token on that server may belong to a different user.
        write_credentials(&dir, "https://enterprise.example.com/", "bpe_u_new_token").unwrap();
        let replaced = crate::enterprise::read_secrets(&dir).unwrap();
        assert!(replaced.email.is_empty() && replaced.org_slug.is_empty() && replaced.expires_at.is_empty());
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

}
