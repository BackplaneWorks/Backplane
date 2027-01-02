//! Backplane Cloud / Enterprise sign-in, session management, settings sync, and remote hub status.
//!
//! OAuth/OIDC PKCE S256 flow with a loopback `127.0.0.1` callback (`/oauth/enterprise`), matching
//! Backplane Enterprise's desktop hand-off (`POST /v1/auth/desktop/token`, `GET /v1/me`,
//! `POST /v1/auth/logout`, `PUT /v1/me/settings-backup`).
//!
//! Credentials live exclusively in `<home>/secrets/enterprise.json` (`0600` inside `0700` dir)
//! and are NEVER returned to any client (desktop, web, or mobile) and NEVER passed on a CLI arg.
pub mod client;
pub mod home;
pub mod libraries;
pub mod orders;
pub mod policy;
pub mod teams;
pub(crate) mod buy_it;

use crate::api::{Caller, Fut, HttpHandler, HttpReply, RpcHandler};
use crate::auth::Req;
use crate::google::oauth;
use crate::hub::{now_ms, Hub};
use crate::plat::fs::{DirBuilderExt, OpenOptionsExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

pub const DEFAULT_URL: &str = "https://enterprise.backplaneworks.com";
pub const CALLBACK_PATH: &str = "/oauth/enterprise";
const WAIT_S: u64 = 900;
// Internal outcome, outside the HTTP status range.
const ACCOUNT_CHANGED: u16 = u16::MAX;

static SEQ: AtomicU64 = AtomicU64::new(0);
static ME: OnceLock<Arc<Enterprise>> = OnceLock::new();

pub fn get() -> Option<Arc<Enterprise>> { ME.get().cloned() }
fn now_s() -> u64 { now_ms() / 1000 }

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Secrets {
    pub url: String,
    pub token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub org_slug: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub email: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub org_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub expires_at: String,
}

#[derive(Clone, Debug)]
pub struct Attempt {
    pub id: String,
    pub verifier: String,
    pub state: String,
    pub base_url: String,
    pub org_slug: String,
    pub authorize_url: String,
    pub at: u64,
    pub status: String,
    pub error: String,
}

#[derive(Clone, Debug, Default)]
struct CachedHealth {
    status: String,
    error: String,
}

impl CachedHealth {
    fn failure(code: u16, msg: &str) -> Self {
        let status = match code {
            401 => "expired",
            403 => "not_allowed",
            0 | 500..=599 => "offline",
            _ => "error",
        };
        Self { status: status.into(), error: msg.into() }
    }
}

pub struct Enterprise {
    pub hub: Arc<Hub>,
    attempts: Mutex<Vec<Attempt>>,
    health: Arc<Mutex<CachedHealth>>,
    refresh_lock: tokio::sync::Mutex<()>,
    net_shared: Arc<crate::net::enterprise_hub::Shared>,
}

/// Normalize and validate an Enterprise server URL.
/// Empty defaults to `DEFAULT_URL`. Requires `https://` (or loopback `http://127.0.0.1:...` / `http://localhost:...` / `http://[::1]:...` for local tests).
/// One validator for every path that stores or sends to this URL (sign-in, token entry, `enterprise.sync` from a peer, push):
/// `crate::net::enterprise_hub::normalize_enterprise_url`, which also refuses userinfo (`https://trusted@evil`), query, fragment and bad ports,
/// so the bearer token and PKCE code only ever go to the host the person sees.
pub fn normalize_url(raw: &str) -> Result<String, String> {
    if raw.trim().chars().any(char::is_control) || raw.trim().contains(' ') {
        return Err("Server URL contains invalid characters.".into());
    }
    crate::net::enterprise_hub::normalize_enterprise_url(raw)
}

/// Validate an optional organization slug (`a-z`, `0-9`, `-`, 2-63 chars when non-empty).
pub fn normalize_org_slug(raw: &str) -> Result<String, String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() { return Ok(String::new()) }
    let ok = s.len() >= 2
        && s.len() <= 63
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
        && !s.contains("--");
    if !ok {
        return Err("Organization slug must be 2–63 lowercase letters, digits, or single dashes.".into());
    }
    Ok(s)
}

/// Valid loopback redirect for a client's own listener: `http://127.0.0.1:<1-65535>/oauth/enterprise`.
pub fn loopback_redirect(url: &str) -> bool {
    oauth::loopback_for(url, CALLBACK_PATH)
}

/// Build the browser sign-in URL for Backplane Enterprise's desktop PKCE hand-off.
pub fn build_authorize_url(base_url: &str, org_slug: &str, idp_id: Option<&str>, redirect_with_state: &str, challenge: &str) -> String {
    let base = base_url.trim_end_matches('/');
    if !org_slug.is_empty() {
        if let Some(id) = idp_id.filter(|s| !s.is_empty()) {
            return format!(
                "{base}/v1/auth/oauth/start?{}&{}&{}&{}",
                oauth::pair("orgSlug", org_slug),
                oauth::pair("idpId", id),
                oauth::pair("desktopRedirect", redirect_with_state),
                oauth::pair("desktopChallenge", challenge),
            );
        }
        return format!(
            "{base}/signup?{}&{}&{}",
            oauth::pair("org", org_slug),
            oauth::pair("desktopRedirect", redirect_with_state),
            oauth::pair("desktopChallenge", challenge),
        );
    }
    format!(
        "{base}/signup?{}&{}",
        oauth::pair("desktopRedirect", redirect_with_state),
        oauth::pair("desktopChallenge", challenge),
    )
}

/// Extract `(code, state)` from a callback URL or query string.
pub fn parse_callback(text: &str) -> Result<(String, String), String> {
    let q = oauth::query(text.trim());
    let err = oauth::param(q, "error");
    if !err.is_empty() {
        let desc = oauth::param(q, "error_description");
        return Err(if desc.is_empty() { format!("Sign-in failed: {err}") } else { format!("Sign-in failed: {err} ({desc})") });
    }
    let code = oauth::param(q, "code");
    let state = oauth::param(q, "state");
    if code.is_empty() {
        return Err("No authorization code in callback.".into());
    }
    if state.is_empty() {
        return Err("Missing state parameter in callback.".into());
    }
    Ok((code, state))
}

fn secrets_path(home: &Path) -> PathBuf {
    home.join("secrets").join("enterprise.json")
}

fn secrets_cache() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, (std::time::Instant, bool)>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<PathBuf, (std::time::Instant, bool)>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Fast cached check of whether `<home>/secrets/enterprise.json` exists and is valid (2 s TTL, invalidated by `write_secrets` / `remove_secrets`).
pub(crate) fn has_secrets_cached(home: &Path) -> bool {
    const TTL: std::time::Duration = std::time::Duration::from_secs(2);
    if let Some((at, has)) = secrets_cache().lock().unwrap_or_else(|e| e.into_inner()).get(home).copied() {
        if at.elapsed() < TTL {
            return has;
        }
    }
    let has = read_secrets(home).is_some();
    let mut g = secrets_cache().lock().unwrap_or_else(|e| e.into_inner());
    if g.len() > 64 { g.retain(|_, (at, _)| at.elapsed() < TTL); }
    g.insert(home.to_path_buf(), (std::time::Instant::now(), has));
    has
}

/// Read `<home>/secrets/enterprise.json` if present and valid.
pub fn read_secrets(home: &Path) -> Option<Secrets> {
    let text = std::fs::read_to_string(secrets_path(home)).ok()?;
    let mut s: Secrets = serde_json::from_str(&text).ok()?;
    let url = normalize_url(&s.url).ok()?;
    let token = s.token.trim().to_string();
    if token.is_empty() || token.chars().any(char::is_control) { return None }
    s.url = url;
    s.token = token;
    Some(s)
}

// Serialize profile comparison and replacement with both sign-in surfaces.
static CREDENTIAL_WRITE: Mutex<()> = Mutex::new(());

/// Atomically write `<home>/secrets/enterprise.json` with `0600` permissions (parent dir `0700`).
pub fn write_secrets(home: &Path, s: &Secrets) -> Result<(), String> {
    let _guard = CREDENTIAL_WRITE.lock().unwrap();
    write_secrets_locked(home, s)
}

fn write_secrets_locked(home: &Path, s: &Secrets) -> Result<(), String> {
    let dir = home.join("secrets");
    if !dir.exists() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).map_err(|e| format!("could not create secrets folder: {e}"))?;
    }
    let body = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(".enterprise-{}-{}.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::SeqCst)));
    let write_res = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(body.as_bytes())?;
            f.write_all(b"\n")?;
            f.sync_all()
        });
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("could not write enterprise credentials: {e}"));
    }
    // Invalidate the old account before exposing the new token to other readers.
    if read_secrets(home).is_some_and(|old| old.url != s.url || old.token != s.token) {
        policy::set_invalid(home, "Waiting for the new account policy.");
    }
    let dest = secrets_path(home);
    if let Err(e) = std::fs::rename(&tmp, &dest) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("could not save enterprise credentials: {e}"));
    }
    secrets_cache().lock().unwrap_or_else(|e| e.into_inner()).remove(home);
    Ok(())
}

/// Remove `<home>/secrets/enterprise.json` if it exists.
pub fn remove_secrets(home: &Path) -> Result<(), String> {
    let _guard = CREDENTIAL_WRITE.lock().unwrap();
    let p = secrets_path(home);
    secrets_cache().lock().unwrap_or_else(|e| e.into_inner()).remove(home);
    match std::fs::remove_file(&p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("could not remove enterprise credentials: {e}")),
    }
}

// ---- HTTP client via curl (token passed via stdin header, never on CLI) ----

fn curl_request(home: &Path, method: &str, url: &str, token: Option<&str>, body: Option<&str>) -> Result<(u16, String), String> {
    let tmp = home.join("tmp");
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let d = tmp.join(format!("ent-http-{}-{:x}-{}", now_ms(), std::process::id(), SEQ.fetch_add(1, Ordering::SeqCst)));
    std::fs::DirBuilder::new().mode(0o700).create(&d).map_err(|e| e.to_string())?;
    let r = (|| {
        let mut c = crate::proc::std_cmd(crate::proc::Kind::Net, "curl");
        let timeout = if url.ends_with("/v1/orders/buy-it") && body.is_some_and(|b| b.len() > 65536) { "300" } else { "15" };
        c.args(["-q", "-sS", "--proto", "=http,https", "--max-time", timeout, "--max-redirs", "0", "-X", method, "-H", "@-"]);
        let mut headers = String::new();
        if let Some(t) = token {
            if t.chars().any(char::is_control) { return Err("Invalid Enterprise token.".into()) }
            headers.push_str(&format!("Authorization: Bearer {t}\n"));
        }
        if let Some(b) = body {
            let file = d.join("body.json");
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&file)
                .and_then(|mut f| f.write_all(b.as_bytes()))
                .map_err(|e| e.to_string())?;
            c.arg("--data-binary").arg(format!("@{}", file.display()));
            headers.push_str("Content-Type: application/json\n");
        }
        headers.push_str("Accept: application/json\n");
        c.args(["-w", "\n%{http_code}", "--url", url])
            .current_dir(&d)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let mut child = c.spawn().map_err(|_| "curl is missing".to_string())?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(headers.as_bytes());
        }
        let out = child.wait_with_output().map_err(|_| "The Enterprise server did not answer.".to_string())?;
        let text = String::from_utf8_lossy(&out.stdout);
        let (resp_body, code) = text.rsplit_once('\n').unwrap_or(("", text.as_ref()));
        Ok((code.trim().parse::<u16>().unwrap_or(0), resp_body.to_string()))
    })();
    let _ = std::fs::remove_dir_all(&d);
    r
}

#[derive(Clone, Debug, Default)]
struct MeProfile {
    email: String,
    org_name: String,
    org_slug: String,
    display_name: String,
    hints: policy::MePolicyHints,
}

#[derive(Clone, Debug)]
enum PolicyFetch {
    /// Server returned 200 with a valid `/v1/policy` payload.
    Ok(policy::PolicyResponse),
    /// Older server does not serve `/v1/policy` (404 / 405 / 501): backward-compatible fallback.
    LegacyNotSupported,
    /// Token was revoked or forbidden (401 / 403): fail closed immediately.
    Revoked(u16, String),
    /// Malformed or unreadable policy payload: fail closed immediately.
    Invalid(String),
    /// Transient transport/server error.
    Error(u16, String),
}

async fn fetch_first_idp(home: PathBuf, base_url: String, org_slug: String) -> Option<String> {
    if org_slug.is_empty() { return None }
    let url = format!("{base_url}/v1/auth/providers?{}", oauth::pair("org", &org_slug));
    let (code, body) = tokio::task::spawn_blocking(move || curl_request(&home, "GET", &url, None, None)).await.ok()?.ok()?;
    if code != 200 { return None }
    let v: Value = serde_json::from_str(&body).ok()?;
    v.as_array()?.first()?.get("id")?.as_str().map(str::to_string)
}

async fn exchange_desktop_code(home: PathBuf, base_url: String, code: String, verifier: String) -> Result<(String, String), String> {
    let url = format!("{base_url}/v1/auth/desktop/token");
    let body = json!({
        "code": code,
        "codeVerifier": verifier,
        "deviceName": "Backplane Desktop",
    })
    .to_string();
    let (status, resp) = tokio::task::spawn_blocking(move || curl_request(&home, "POST", &url, None, Some(&body)))
        .await
        .map_err(|_| "Sign-in exchange task failed.".to_string())??;
    match status {
        200 => {
            let v: Value = serde_json::from_str(&resp).map_err(|_| "Unreadable token response from Enterprise server.".to_string())?;
            let token = v["token"].as_str().filter(|s| !s.is_empty()).ok_or("Enterprise server returned no token.")?.to_string();
            let expires_at = v["expiresAt"].as_str().unwrap_or("").to_string();
            Ok((token, expires_at))
        }
        401 | 403 => Err("Sign-in code was rejected or expired. Please try again.".into()),
        429 => Err("Too many sign-in attempts. Please wait a minute and try again.".into()),
        0 => Err("Could not reach the Enterprise server.".into()),
        c => Err(format!("Enterprise server returned HTTP {c} during sign-in.")),
    }
}

async fn fetch_me(home: PathBuf, base_url: String, token: String) -> Result<MeProfile, (u16, String)> {
    let url = format!("{base_url}/v1/me");
    let (status, resp) = tokio::task::spawn_blocking(move || curl_request(&home, "GET", &url, Some(&token), None))
        .await
        .map_err(|_| (0, "Profile check task failed.".to_string()))?
        .map_err(|e| (0, e))?;
    match status {
        200 => {
            let v: Value = serde_json::from_str(&resp).map_err(|_| (200, "Unreadable profile response from Enterprise server.".to_string()))?;
            let hints = policy::parse_me_hints(&v).map_err(|e| (200, e))?;
            Ok(MeProfile {
                email: v["email"].as_str().unwrap_or("").to_string(),
                org_name: v["tenantName"].as_str().or_else(|| v["orgName"].as_str()).unwrap_or("").to_string(),
                org_slug: v["tenantSlug"].as_str().or_else(|| v["orgSlug"].as_str()).unwrap_or("").to_string(),
                display_name: v["displayName"].as_str().unwrap_or("").to_string(),
                hints,
            })
        }
        401 => Err((status, "Sign-in expired or token revoked.".into())),
        403 => Err((status, "Your organization denied access to this profile.".into())),
        429 => Err((status, "Rate limited by Enterprise server.".into())),
        0 => Err((0, "Could not reach the Enterprise server.".into())),
        c => Err((c, format!("Enterprise server returned HTTP {c}."))),
    }
}

async fn fetch_policy(home: PathBuf, base_url: String, token: String) -> PolicyFetch {
    let url = format!("{base_url}/v1/policy");
    let res = tokio::task::spawn_blocking(move || curl_request(&home, "GET", &url, Some(&token), None))
        .await
        .map_err(|_| "Policy check task failed.".to_string());
    let (status, resp) = match res {
        Ok(Ok(pair)) => pair,
        Ok(Err(e)) | Err(e) => return PolicyFetch::Error(0, e),
    };
    match status {
        200 => match policy::parse_policy_response(&resp) {
            Ok(p) => PolicyFetch::Ok(p),
            Err(e) => PolicyFetch::Invalid(e),
        },
        401 => PolicyFetch::Revoked(status, "Sign-in expired or token revoked.".into()),
        403 => PolicyFetch::Revoked(status, "Your organization denied access to this policy.".into()),
        404 | 405 | 501 => PolicyFetch::LegacyNotSupported,
        0 => PolicyFetch::Error(0, "Could not reach the Enterprise server.".into()),
        c => PolicyFetch::Error(c, format!("Enterprise server returned HTTP {c} for /v1/policy.")),
    }
}

async fn remote_logout(home: PathBuf, base_url: String, token: String) {
    let url = format!("{base_url}/v1/auth/logout");
    let _ = tokio::task::spawn_blocking(move || curl_request(&home, "POST", &url, Some(&token), Some("{}"))).await;
}

// ---- Remote Hub / Cloud VM status (zero "Boat" branding) ----

async fn remote_hub_status(hub: &Arc<Hub>) -> Value {
    let saved_raw = hub.setting(crate::net::alwayson::SETTING).await.unwrap_or_default();
    let saved: Value = serde_json::from_str(&saved_raw).unwrap_or(Value::Null);
    let info_all = hub.info_now();
    let info_raw = info_all["alwayson"].as_str().unwrap_or("");
    let info: Value = serde_json::from_str(&info_raw).unwrap_or(Value::Null);
    let url = saved["url"].as_str().unwrap_or("").to_string();
    let configured = !url.is_empty() || !saved["id"].as_str().unwrap_or("").is_empty();
    let raw_status = info["status"].as_str().unwrap_or("");
    let status = if !configured {
        "none"
    } else if raw_status.is_empty() {
        "configured"
    } else {
        raw_status
    };
    let mut name = saved["name"].as_str().unwrap_or("").to_string();
    if name.to_ascii_lowercase().contains("boat") {
        name = "Cloud VM".to_string();
    }
    json!({
        "configured": configured,
        "status": status,
        "label": if name.is_empty() { "Cloud VM".to_string() } else { name },
        "url": url,
    })
}

/// Start the Enterprise service: registers the `enterprise` RPC and `/oauth/enterprise` HTTP route.
pub fn start(hub: &Arc<Hub>) -> Arc<Enterprise> {
    let e = Enterprise::new(hub);
    let _ = ME.set(e.clone());
    e
}

impl Enterprise {
    pub fn new(hub: &Arc<Hub>) -> Arc<Enterprise> {
        Self::new_with_shared(hub, crate::net::enterprise_hub::shared())
    }

    pub(crate) fn new_with_shared(
        hub: &Arc<Hub>,
        net_shared: Arc<crate::net::enterprise_hub::Shared>,
    ) -> Arc<Enterprise> {
        let e = Arc::new(Enterprise {
            hub: hub.clone(),
            attempts: Mutex::new(Vec::new()),
            health: Default::default(),
            refresh_lock: Default::default(),
            net_shared,
        });
        hub.register_rpc(Arc::new(EnterpriseRpc(Arc::downgrade(&e))));
        hub.register_http(Arc::new(Route(Arc::downgrade(&e))));
        // Synchronously preload any disk-cached verified policy before agents::Agents::start runs.
        let preloaded = policy::preload(&hub.cfg.home);
        #[cfg(not(test))]
        let wait_initial_sync = !crate::copy::on()
            && read_secrets(&hub.cfg.home).is_some()
            && matches!(preloaded, policy::PolicyState::Unverified { .. });
        #[cfg(not(test))]
        if wait_initial_sync {
            policy::begin_initial_sync(&hub.cfg.home);
        }
        #[cfg(test)]
        let _ = preloaded;
        let e2 = e.clone();
        tokio::spawn(async move {
            #[cfg(not(test))]
            struct InitialSyncGuard(Option<PathBuf>);
            #[cfg(not(test))]
            impl Drop for InitialSyncGuard {
                fn drop(&mut self) {
                    if let Some(home) = self.0.take() {
                        policy::finish_initial_sync(&home);
                    }
                }
            }
            #[cfg(not(test))]
            let mut sync_guard = InitialSyncGuard(wait_initial_sync.then(|| e2.home()));
            e2.publish_info().await;
            #[cfg(not(test))]
            if !crate::copy::on() {
                if read_secrets(&e2.home()).is_some() {
                    let _ = e2.refresh().await;
                }
                if let Some(h) = sync_guard.0.take() {
                    policy::finish_initial_sync(&h);
                }
                // Also clean up a signed-out home after an interrupted logout.
                libraries::tick(&e2).await;
                let mut iv = tokio::time::interval(std::time::Duration::from_secs(300));
                iv.tick().await;
                loop {
                    iv.tick().await;
                    let home = e2.home();
                    let _ = tokio::task::spawn_blocking(move || policy::retry_cache(&home)).await;
                    if read_secrets(&e2.home()).is_some() {
                        let _ = e2.refresh().await;
                    }
                    libraries::tick(&e2).await;
                }
            }
        });
        e
    }

    fn schedule_library_sync(self: &Arc<Self>) {
        // Like the periodic refresh, keep background HTTP off in unit tests.
        #[cfg(not(test))]
        {
            let ent = self.clone();
            tokio::spawn(async move { libraries::tick(&ent).await });
        }
    }

    fn home(&self) -> PathBuf { self.hub.cfg.home.clone() }

    fn own_redirect(&self) -> String {
        let port = self.hub.cfg.listen.rsplit(':').next().unwrap_or("");
        format!("http://127.0.0.1:{port}{CALLBACK_PATH}")
    }

    async fn publish_info(&self) {
        let sec = read_secrets(&self.home());
        let pol = policy::state_for(&self.home());
        let summary = match sec {
            Some(s) => {
                let mut v = json!({
                    "connected": true,
                    "url": s.url,
                    "email": s.email,
                    "org_name": s.org_name,
                    "org_slug": s.org_slug,
                });
                if let Some(p) = pol.resolved() {
                    v["seat_tier"] = json!(p.seat_tier.as_str());
                    v["role"] = json!(p.role);
                }
                v
            }
            None => json!({ "connected": false }),
        };
        self.hub.set_info("enterprise.status", &summary.to_string()).await;
        policy::publish_to_hub(&self.hub).await;
    }

    /// Sync `/v1/policy` for the given credentials and apply fail-closed transitions.
    async fn sync_policy_with(
        &self,
        base_url: &str,
        token: &str,
        me_hints: Option<&policy::MePolicyHints>,
    ) -> Result<(), (u16, String)> {
        let home = self.home();
        let url = base_url.to_owned();
        let token = token.to_owned();
        let fetched = fetch_policy(home.clone(), url.clone(), token.clone()).await;
        let hints = me_hints.cloned();
        let health = self.health.clone();
        // Profile and policy are separate network round trips. Check ownership
        // again *inside* the blocking cache write, including on a late denial.
        let (stop, result) = tokio::task::spawn_blocking(move || {
            let _guard = CREDENTIAL_WRITE.lock().unwrap();
            if !read_secrets(&home).is_some_and(|s| s.url == url && s.token == token) {
                return (false, Err((ACCOUNT_CHANGED, "The signed-in account changed.".to_string())));
            }
            let (stop, result) = match fetched {
                PolicyFetch::Ok(_) | PolicyFetch::LegacyNotSupported => {
                    let response = match &fetched { PolicyFetch::Ok(r) => Some(r), _ => None };
                    let resolved = policy::resolve_policy(hints.as_ref(), response, now_ms());
                    (policy::set_active(&home, resolved).vm_use_revoked, Ok(()))
                }
                PolicyFetch::Revoked(code, msg) => {
                    policy::set_revoked(&home, msg.clone());
                    (true, Err((code, msg)))
                }
                PolicyFetch::Invalid(msg) => {
                    policy::set_invalid(&home, msg.clone());
                    (true, Err((200, msg)))
                }
                PolicyFetch::Error(code, msg) => {
                    policy::set_unverified(&home, msg.clone());
                    (false, Err((code, msg)))
                }
            };
            *health.lock().unwrap() = match &result {
                Ok(()) => CachedHealth { status: "connected".into(), error: String::new() },
                Err((code, msg)) => CachedHealth::failure(*code, msg),
            };
            (stop, result)
        }).await.map_err(|_| (0, "Policy update failed.".to_string()))?;
        if stop {
            crate::net::enterprise_hub::stop_bridges_on_policy_drop(&self.hub, &self.net_shared).await;
        }
        result
    }

    /// Build the safe status payload (NEVER includes the bearer token).
    pub async fn status_view(&self) -> Value {
        let sec = read_secrets(&self.home());
        let health = self.health.lock().unwrap().clone();
        let backup = crate::net::settings_backup::last().map(|l| {
            json!({
                "at": l.at,
                "sent": l.sent,
                "restored": l.restored,
                "error": l.error,
            })
        });
        let remote_hub = remote_hub_status(&self.hub).await;
        let signin = {
            let now = now_s();
            let v = self.attempts.lock().unwrap();
            v.iter()
                .rev()
                .find(|a| now.saturating_sub(a.at) < WAIT_S * 2)
                .map(|a| {
                    let expired = a.status == "waiting" && now.saturating_sub(a.at) >= WAIT_S;
                    let busy = !expired && (a.status == "waiting" || a.status == "trading");
                    json!({
                        "busy": busy,
                        "attempt": a.id,
                        "url": if busy && a.status == "waiting" { a.authorize_url.as_str() } else { "" },
                        "status": if expired { "failed" } else { &a.status },
                        "error": if expired { "Sign-in timed out. Please try again." } else { &a.error },
                    })
                })
                .unwrap_or_else(|| json!({"busy": false}))
        };

        let pol_state = policy::state_for(&self.home());
        let pol_json = pol_state.summary_json();
        let (seat_tier, seat_tier_label, role) = match pol_state.resolved() {
            Some(p) => (p.seat_tier.as_str(), p.seat_tier.label(), p.role.as_str()),
            None => ("", "", ""),
        };

        let mut out = match sec {
            Some(s) => {
                let conn_status = if health.status == "not_allowed" {
                    "not_allowed"
                } else if matches!(pol_state, policy::PolicyState::Revoked { .. }) {
                    "expired"
                } else if matches!(pol_state, policy::PolicyState::Invalid { .. }) {
                    "error"
                } else if health.status.is_empty() {
                    "checking"
                } else {
                    health.status.as_str()
                };
                json!({
                    "connected": true,
                    "url": s.url,
                    "default_url": DEFAULT_URL,
                    "org_slug": s.org_slug,
                    "email": s.email,
                    "org_name": s.org_name,
                    "display_name": s.display_name,
                    "expires_at": s.expires_at,
                    "seat_tier": seat_tier,
                    "seat_tier_label": seat_tier_label,
                    "role": role,
                    "policy": pol_json,
                    "connection_status": conn_status,
                    "error": health.error,
                    "backup": backup,
                    "remote_hub": remote_hub,
                    "signin": signin,
                })
            }
            None => json!({
                "connected": false,
                "url": DEFAULT_URL,
                "default_url": DEFAULT_URL,
                "org_slug": "",
                "email": "",
                "org_name": "",
                "display_name": "",
                "expires_at": "",
                "seat_tier": "",
                "seat_tier_label": "",
                "role": "",
                "policy": pol_json,
                "connection_status": "disconnected",
                "error": "",
                "backup": backup,
                "remote_hub": remote_hub,
                "signin": signin,
            }),
        };
        if let Some(al) = crate::net::enterprise_hub::autolink_view_with(&self.net_shared) {
            out["autolink"] = al;
        }
        out
    }

    /// Start a PKCE S256 browser sign-in flow.
    pub async fn begin(&self, raw_url: &str, raw_org: &str, client_redirect: &str) -> Result<Attempt, String> {
        if crate::copy::on() {
            return Err("A hub on a copied log (BACKPLANE_COPY=1) cannot sign in.".into());
        }
        let base_url = normalize_url(raw_url)?;
        let org_slug = normalize_org_slug(raw_org)?;
        let redirect_base = if loopback_redirect(client_redirect) {
            client_redirect.to_string()
        } else {
            self.own_redirect()
        };
        let verifier = oauth::nonce(48)?;
        let state = oauth::nonce(24)?;
        let challenge = oauth::challenge(&verifier);
        let redirect_with_state = format!("{redirect_base}?{}", oauth::pair("state", &state));
        let idp_id = fetch_first_idp(self.home(), base_url.clone(), org_slug.clone()).await;
        let authorize_url = build_authorize_url(&base_url, &org_slug, idp_id.as_deref(), &redirect_with_state, &challenge);

        let a = Attempt {
            id: format!("e{}", oauth::nonce(6)?.replace(['-', '_'], "x")),
            verifier,
            state,
            base_url,
            org_slug,
            authorize_url,
            at: now_s(),
            status: "waiting".into(),
            error: String::new(),
        };
        let mut v = self.attempts.lock().unwrap();
        let now = now_s();
        v.retain(|x| now.saturating_sub(x.at) < WAIT_S * 2);
        v.push(a.clone());
        if v.len() > 16 {
            let k = v.len() - 16;
            v.drain(..k);
        }
        Ok(a)
    }

    fn take_waiting(&self, state: &str, attempt_id: &str) -> Option<Attempt> {
        let now = now_s();
        let mut v = self.attempts.lock().unwrap();
        let idx = v.iter().rposition(|a| {
            a.status == "waiting"
                && now.saturating_sub(a.at) < WAIT_S
                && a.state == state
                && (attempt_id.is_empty() || a.id == attempt_id)
        })?;
        v[idx].status = "trading".into();
        Some(v[idx].clone())
    }

    fn set_attempt(&self, id: &str, f: impl FnOnce(&mut Attempt)) {
        if let Some(a) = self.attempts.lock().unwrap().iter_mut().find(|a| a.id == id) {
            f(a);
        }
    }

    pub fn cancel(&self, attempt_id: &str) {
        let mut v = self.attempts.lock().unwrap();
        for a in v.iter_mut() {
            if matches!(a.status.as_str(), "waiting" | "trading") && (attempt_id.is_empty() || a.id == attempt_id) {
                a.status = "failed".into();
                a.error = "Cancelled.".into();
            }
        }
    }

    /// Finish a PKCE browser sign-in from the loopback callback URL/query.
    pub async fn finish(self: &Arc<Self>, callback_text: &str, attempt_id: &str) -> Result<String, String> {
        let (code, state) = parse_callback(callback_text)?;
        let Some(a) = self.take_waiting(&state, attempt_id) else {
            return Err("This sign-in was not started here, already finished, or expired. Please start again.".into());
        };
        let (token, expires_at) = match exchange_desktop_code(self.home(), a.base_url.clone(), code, a.verifier.clone()).await {
            Ok(v) => v,
            Err(e) => {
                self.set_attempt(&a.id, |x| {
                    x.status = "failed".into();
                    x.error = e.clone();
                });
                self.hub.push_all(&json!({"t": "enterprise"}));
                return Err(e);
            }
        };
        let profile_res = fetch_me(self.home(), a.base_url.clone(), token.clone()).await;
        let (profile, me_hints) = match profile_res {
            Ok(p) => {
                let h = p.hints.clone();
                (p, Some(h))
            }
            Err((_, msg)) => {
                self.set_attempt(&a.id, |x| {
                    x.status = "failed".into();
                    x.error = msg.clone();
                });
                self.hub.push_all(&json!({"t": "enterprise"}));
                return Err(msg);
            }
        };
        let secrets = Secrets {
            url: a.base_url.clone(),
            token: token.clone(),
            org_slug: if !profile.org_slug.is_empty() { profile.org_slug.clone() } else { a.org_slug.clone() },
            email: profile.email.clone(),
            org_name: profile.org_name.clone(),
            display_name: profile.display_name.clone(),
            expires_at,
        };
        let saved = {
            let mut attempts = self.attempts.lock().unwrap();
            let Some(active) = attempts.iter_mut().find(|x| x.id == a.id && x.status == "trading") else {
                let home = self.home();
                tokio::spawn(async move { remote_logout(home, a.base_url, token).await });
                return Err("Sign-in was cancelled.".into());
            };
            let result = write_secrets(&self.home(), &secrets);
            if result.is_ok() {
                active.status = "done".into();
                attempts.retain(|x| x.id == a.id);
                *self.health.lock().unwrap() = CachedHealth::default();
            }
            result
        };
        if let Err(e) = saved {
            self.set_attempt(&a.id, |x| {
                x.status = "failed".into();
                x.error = e.clone();
            });
            return Err(e);
        }
        let policy_sync = self.sync_policy_with(&a.base_url, &token, me_hints.as_ref()).await;
        if let Err((ACCOUNT_CHANGED, msg)) = policy_sync { return Err(msg) }
        self.schedule_library_sync();
        self.publish_info().await;
        crate::net::enterprise_hub::sync_after_signin_with(&self.hub, &self.net_shared).await;
        let hub = self.hub.clone();
        tokio::spawn(async move {
            let _ = crate::net::settings_backup::sync(&hub).await;
            hub.push_all(&json!({"t": "enterprise"}));
        });
        self.hub.push_all(&json!({"t": "enterprise"}));
        Ok(if secrets.email.is_empty() { secrets.url } else { secrets.email })
    }

    /// Connect using a personal API token (fallback under "Advanced / Use API token").
    pub async fn set_token(self: &Arc<Self>, raw_url: &str, raw_org: &str, raw_token: &str) -> Result<(), String> {
        if crate::copy::on() {
            return Err("A hub on a copied log (BACKPLANE_COPY=1) cannot sign in.".into());
        }
        let base_url = normalize_url(raw_url)?;
        let org_slug = normalize_org_slug(raw_org)?;
        let token = raw_token.trim().to_string();
        if token.is_empty() || token.chars().any(char::is_control) {
            return Err("Enter a valid API token.".into());
        }
        let profile = fetch_me(self.home(), base_url.clone(), token.clone()).await.map_err(|(_, e)| e)?;
        let me_hints = profile.hints.clone();
        let secrets = Secrets {
            url: base_url.clone(),
            token: token.clone(),
            org_slug: if !profile.org_slug.is_empty() { profile.org_slug } else { org_slug },
            email: profile.email,
            org_name: profile.org_name,
            display_name: profile.display_name,
            expires_at: String::new(),
        };
        {
            let mut attempts = self.attempts.lock().unwrap();
            write_secrets(&self.home(), &secrets)?;
            attempts.clear();
            *self.health.lock().unwrap() = CachedHealth::default();
        }
        let policy_sync = self.sync_policy_with(&base_url, &token, Some(&me_hints)).await;
        if let Err((ACCOUNT_CHANGED, msg)) = policy_sync { return Err(msg) }
        self.schedule_library_sync();
        self.publish_info().await;
        crate::net::enterprise_hub::sync_after_signin_with(&self.hub, &self.net_shared).await;
        let hub = self.hub.clone();
        tokio::spawn(async move {
            let _ = crate::net::settings_backup::sync(&hub).await;
            hub.push_all(&json!({"t": "enterprise"}));
        });
        self.hub.push_all(&json!({"t": "enterprise"}));
        Ok(())
    }

    /// Refresh profile, policy, and token validity against `GET /v1/me` and `GET /v1/policy`.
    pub async fn refresh(&self) -> Result<(), String> {
        let _refresh = self.refresh_lock.lock().await;
        let Some(s) = read_secrets(&self.home()) else {
            policy::clear(&self.home());
            *self.health.lock().unwrap() = CachedHealth::default();
            self.publish_info().await;
            return Ok(());
        };
        let profile = fetch_me(self.home(), s.url.clone(), s.token.clone()).await;
        {
            let _guard = CREDENTIAL_WRITE.lock().unwrap();
            let home = self.home();
            if read_secrets(&home).as_ref() != Some(&s) { return Ok(()) }
            if let Ok(p) = &profile {
                let mut updated = s.clone();
                if !p.email.is_empty() { updated.email.clone_from(&p.email); }
                if !p.org_name.is_empty() { updated.org_name.clone_from(&p.org_name); }
                if !p.org_slug.is_empty() { updated.org_slug.clone_from(&p.org_slug); }
                if !p.display_name.is_empty() { updated.display_name.clone_from(&p.display_name); }
                if updated != s { let _ = write_secrets_locked(&home, &updated); }
            }
        }
        let result = match profile {
            Ok(p) => self.sync_policy_with(&s.url, &s.token, Some(&p.hints)).await,
            Err((code, msg)) => {
                {
                    let _guard = CREDENTIAL_WRITE.lock().unwrap();
                    if read_secrets(&self.home()).as_ref() != Some(&s) { return Ok(()) }
                    match code {
                        401 | 403 => policy::set_revoked(&self.home(), msg.clone()),
                        200 => policy::set_invalid(&self.home(), msg.clone()),
                        _ => {}
                    }
                    *self.health.lock().unwrap() = CachedHealth::failure(code, &msg);
                }
                if matches!(code, 401 | 403 | 200) {
                    crate::net::enterprise_hub::stop_bridges_on_policy_drop(&self.hub, &self.net_shared).await;
                }
                Err((code, msg))
            }
        };
        self.publish_info().await;
        self.hub.push_all(&json!({"t": "enterprise"}));
        result.map_err(|(_, msg)| msg)
    }

    /// Notify `Enterprise` after `enterprise_hub` wrote or removed `secrets/enterprise.json`.
    pub async fn notify_external_change(self: &Arc<Self>) {
        if read_secrets(&self.home()).is_some() {
            let pol = policy::state_for(&self.home());
            let (st, err) = match pol {
                policy::PolicyState::Revoked { reason } => ("expired", reason),
                policy::PolicyState::Invalid { reason } => ("error", reason),
                policy::PolicyState::Unverified { reason } => ("checking", reason),
                _ => ("connected", String::new()),
            };
            *self.health.lock().unwrap() = CachedHealth {
                status: st.into(),
                error: err,
            };
        } else {
            policy::clear(&self.home());
            *self.health.lock().unwrap() = CachedHealth::default();
            self.attempts.lock().unwrap().clear();
        }
        self.schedule_library_sync();
        self.publish_info().await;
        self.hub.push_all(&json!({"t": "enterprise"}));
    }

    /// Sign out: unlink desktop auto-link while credentials exist, revoke token remotely (best-effort),
    /// clear cached policy, and remove `<home>/secrets/enterprise.json`.
    pub async fn sign_out(self: &Arc<Self>) -> Result<(), String> {
        self.attempts.lock().unwrap().clear();
        crate::net::enterprise_hub::sync_before_signout_with(&self.hub, &self.net_shared).await;
        if let Some(s) = read_secrets(&self.home()) {
            if !crate::copy::on() {
                let home = self.home();
                tokio::spawn(async move { remote_logout(home, s.url, s.token).await });
            }
        }
        remove_secrets(&self.home())?;
        client::forget(&self.home());
        policy::clear(&self.home());
        crate::net::enterprise_hub::close_after_signout(&self.hub, &self.net_shared).await;
        *self.health.lock().unwrap() = CachedHealth::default();
        self.attempts.lock().unwrap().clear();
        self.schedule_library_sync();
        self.publish_info().await;
        self.hub.push_all(&json!({"t": "enterprise"}));
        Ok(())
    }
}

struct EnterpriseRpc(Weak<Enterprise>);
impl RpcHandler for EnterpriseRpc {
    fn methods(&self) -> &'static [&'static str] { &["enterprise"] }
    fn call<'a>(&'a self, _hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, _m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let ok = |r: Value| vec![json!({"t":"reply","id":id,"ok":true,"result":r})];
            let err = |e: String| vec![json!({"t":"reply","id":id,"ok":false,"error":e})];
            let Some(ent) = self.0.upgrade() else {
                return err("Enterprise sign-in service is not running.".into());
            };
            match p["op"].as_str().unwrap_or("status") {
                "status" => ok(ent.status_view().await),
                "policy" => ok(policy::state_for(&ent.home()).summary_json()),
                "refresh" => {
                    let _ = ent.refresh().await;
                    ok(ent.status_view().await)
                }
                "begin" => {
                    let url = p["url"].as_str().unwrap_or("");
                    let org = p["org_slug"].as_str().or_else(|| p["org"].as_str()).unwrap_or("");
                    let redirect = p["redirect"].as_str().unwrap_or("");
                    match ent.begin(url, org, redirect).await {
                        Ok(_) => ok(ent.status_view().await),
                        Err(e) => err(e),
                    }
                }
                "finish" => {
                    let code = p["code"].as_str().unwrap_or("");
                    let attempt = p["attempt"].as_str().unwrap_or("");
                    match ent.finish(code, attempt).await {
                        Ok(_) => ok(ent.status_view().await),
                        Err(e) => err(e),
                    }
                }
                "set_token" => {
                    let url = p["url"].as_str().unwrap_or("");
                    let org = p["org_slug"].as_str().or_else(|| p["org"].as_str()).unwrap_or("");
                    let token = p["token"].as_str().unwrap_or("");
                    match ent.set_token(url, org, token).await {
                        Ok(()) => ok(ent.status_view().await),
                        Err(e) => err(e),
                    }
                }
                "sync_now" => match crate::net::settings_backup::sync(&ent.hub).await {
                    None => err("Not signed in to Backplane Cloud / Enterprise.".into()),
                    Some(Err(e)) => err(e),
                    Some(Ok((sent, restored))) => {
                        let mut view = ent.status_view().await;
                        view["sync_result"] = json!({"sent": sent, "restored": restored});
                        ent.hub.push_all(&json!({"t": "enterprise"}));
                        ok(view)
                    }
                },
                "cancel" => {
                    ent.cancel(p["attempt"].as_str().unwrap_or(""));
                    ok(ent.status_view().await)
                }
                "sign_out" => match ent.sign_out().await {
                    Ok(()) => ok(ent.status_view().await),
                    Err(e) => err(e),
                },
                "autolink_reconnect" if crate::net::enterprise_autolink::enabled_for(&ent.net_shared) => {
                    let r = crate::net::enterprise_hub::act(&ent.hub, &ent.net_shared, "enterprise-autolink-reconnect", "", &json!({})).await;
                    ent.net_shared.publish(&ent.hub).await;
                    match r {
                        Ok(_) => ok(ent.status_view().await),
                        Err(e) => err(e),
                    }
                }
                "autolink_unlink" if crate::net::enterprise_autolink::enabled_for(&ent.net_shared) => {
                    let r = crate::net::enterprise_hub::act(&ent.hub, &ent.net_shared, "enterprise-autolink-unlink", "", &json!({})).await;
                    ent.net_shared.publish(&ent.hub).await;
                    match r {
                        Ok(_) => ok(ent.status_view().await),
                        Err(e) => err(e),
                    }
                }
                // teams.*, orders.*, home.*: one file each, one answer shape (client.rs)
                op if op.contains('.') => ok(client::dispatch(&ent, op, p).await),
                other => err(format!("unknown enterprise op {other:?}")),
            }
        })
    }
}

struct Route(Weak<Enterprise>);

impl HttpHandler for Route {
    fn routes(&self) -> &'static [&'static str] { &[CALLBACK_PATH] }
    fn own_auth(&self) -> bool { true }
    fn call<'a>(&'a self, _hub: &'a Arc<Hub>, req: &'a Req) -> Fut<'a, HttpReply> {
        Box::pin(async move {
            if !crate::google::navigation(req) {
                return HttpReply::text("403 Forbidden", "not a sign-in");
            }
            let Some(ent) = self.0.upgrade() else {
                return crate::google::page("503 Service Unavailable", "Backplane sign-in is not running.");
            };
            match ent.finish(&req.target, "").await {
                Ok(who) => crate::google::page("200 OK", &format!("Signed in to Backplane Cloud as {who}. You can close this tab.")),
                Err(m) => crate::google::page("400 Bad Request", &format!("Sign-in did not finish: {m}")),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hub::Cfg, presenter::Canned};
    use std::io::Read;

    #[tokio::test]
    async fn an_area_answers_signed_out_offline_and_reads_with_the_bearer_off_the_command_line() {
        let h = test_hub("areas").await;
        let ent = Enterprise::new(&h.hub);
        assert_eq!(client::get(&ent, "/v1/x").await.state, client::State::SignedOut);
        let (url, server) = mock_server(1, |m, route, raw| {
            assert_eq!((m, route), ("GET", "/v1/x"));
            assert!(raw.to_ascii_lowercase().contains("authorization: bearer old"));
            (200, "[7]".into())
        });
        write_secrets(&ent.home(), &Secrets { url, token: "old".into(), ..Default::default() }).unwrap();
        let a = client::get(&ent, "/v1/x").await;
        server.join().unwrap();
        assert_eq!((a.state, a.data.clone()), (client::State::Ok, json!([7])));
        // the server is gone: the same list, said to be old
        let b = client::get(&ent, "/v1/x").await;
        assert_eq!((b.state, b.data, b.fetched_at), (client::State::Offline, json!([7]), a.fetched_at));
        assert_eq!(client::dispatch(&ent, "nothing.here", &json!({})).await["state"], "error");
        // refused by the policy: the same shape, and the server is not asked
        policy::set_for_test(&ent.home(), &[policy::Capability::OrdersRead]);
        let c = client::dispatch(&ent, "orders.list", &json!({"op": "status"})).await;
        assert_eq!((c["state"].as_str(), c["op"].as_str(), c["data"].is_null()), (Some("not_allowed"), Some("orders.list"), true));
    }

    #[tokio::test]
    async fn a_download_is_whole_or_not_there() {
        let h = test_hub("files").await;
        let ent = Enterprise::new(&h.hub);
        let dest = ent.home().join("part.step");
        let n = AtomicU64::new(0);
        let (url, server) = mock_server(3, move |_, _, _| match n.fetch_add(1, Ordering::SeqCst) {
            0 => (200, "solid".into()),
            1 => (403, "{}".into()),
            _ => (200, "x".repeat(100)),
        });
        write_secrets(&ent.home(), &Secrets { url, token: "old".into(), ..Default::default() }).unwrap();
        let a = client::file(&ent, "/f", &dest, 50).await;
        assert_eq!((a.state, a.data["bytes"].as_u64()), (client::State::Ok, Some(5)));
        assert_eq!(client::file(&ent, "/f", &dest, 50).await.state, client::State::NotAllowed);
        assert_eq!(client::file(&ent, "/f", &dest, 50).await.state, client::State::Error);
        server.join().unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "solid");
        let left = std::fs::read_dir(ent.home()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".part")).count();
        assert_eq!(left, 0);
    }

    #[tokio::test]
    async fn late_policy_does_not_grant_or_revoke_another_accounts_access() {
        let h = test_hub("late-policy").await;
        let ent = Enterprise::new(&h.hub);
        for code in [404, 401] {
            let home = ent.home();
            let (url, server) = mock_server(2, move |_, route, _| {
                if route == "/v1/me" { return (200, r#"{"email":"alex@example.com"}"#.into()) }
                assert_eq!(route, "/v1/policy");
                write_secrets(&home, &Secrets { url: "https://example.com".into(), token: "new".into(), ..Default::default() }).unwrap();
                (code, "{}".into())
            });
            write_secrets(&ent.home(), &Secrets { url, token: "old".into(), ..Default::default() }).unwrap();
            assert!(ent.refresh().await.is_err());
            server.join().unwrap();
            assert!(matches!(policy::state_for(&ent.home()), policy::PolicyState::Invalid { .. }));
            assert_eq!(read_secrets(&ent.home()).unwrap().token, "new");
        }
    }

    #[tokio::test]
    async fn offline_then_recovered_then_denied_keeps_the_saved_session() {
        let h = test_hub("session-health").await;
        let ent = Enterprise::new(&h.hub);
        let index = AtomicU64::new(0);
        let (url, server) = mock_server(5, move |_, route, _| {
            match index.fetch_add(1, Ordering::SeqCst) {
                0 => (502, String::new()),
                1 | 3 => (200, r#"{"email":"alex@example.com"}"#.into()),
                n => {
                    assert_eq!(route, "/v1/policy");
                    (if n == 2 { 404 } else { 403 }, "{}".into())
                }
            }
        });
        write_secrets(&ent.home(), &Secrets { url, token: "saved".into(), ..Default::default() }).unwrap();
        assert_eq!(ent.status_view().await["connection_status"], "checking");
        for expected in ["offline", "connected", "not_allowed"] {
            assert_eq!(ent.refresh().await.is_ok(), expected == "connected");
            let v = ent.status_view().await;
            assert_eq!(v["connection_status"], expected);
            assert_eq!(v["connected"], true);
            assert_eq!(read_secrets(&ent.home()).unwrap().token, "saved");
        }
        server.join().unwrap();
    }

    #[tokio::test]
    async fn cancellation_during_exchange_prevents_installing_credentials() {
        let h = test_hub("cancel-trading").await;
        let ent = Enterprise::new(&h.hub);
        let other = ent.clone();
        let (url, server) = mock_server(3, move |_, route, _| {
            if route == "/v1/auth/logout" { return (204, String::new()) }
            if route == "/v1/auth/desktop/token" {
                other.cancel("");
                return (200, r#"{"token":"temporary"}"#.into())
            }
            assert_eq!(route, "/v1/me");
            (200, r#"{"email":"alex@example.com"}"#.into())
        });
        let attempt = ent.begin(&url, "", "").await.unwrap();
        let callback = format!("?state={}&code=test", attempt.state);
        assert_eq!(ent.finish(&callback, &attempt.id).await.unwrap_err(), "Sign-in was cancelled.");
        tokio::task::spawn_blocking(move || server.join().unwrap()).await.unwrap();
        assert!(read_secrets(&ent.home()).is_none());
        assert_eq!(ent.status_view().await["signin"]["busy"], false);
    }

    #[tokio::test]
    async fn buy_it_upload_retries_the_same_quote_only_for_the_original_account() {
        let home = crate::plat::tmp::dir("buy-it");
        let count = AtomicU64::new(0);
        let (url, server) = mock_server(3, move |method, route, _| {
            assert_eq!((method, route), ("POST", "/v1/orders/buy-it"));
            match count.fetch_add(1, Ordering::SeqCst) {
                0 => (503, "{}".into()),
                1 => (200, json!({"canPay":false}).to_string()),
                _ => (200, json!({"canPay":true}).to_string()),
            }
        });
        let mut s = Secrets { url, email: "buyer@example.test".into(), org_slug: "test".into(), token: "mock".into(), ..Default::default() };
        write_secrets(&home, &s).unwrap();
        std::fs::write(home.join("part.step"), b"abc").unwrap();
        let mut ledger = buy_it::prepare(&buy_it::account(&home), &home, &["part.step".into()], &json!({"parts":[{"name":"Part","qty":3}]})).unwrap();
        let q = json!({"quote":{"total":12.34},"token":"quote-private"});
        assert!(buy_it::sync(&home, &mut ledger, "q_mock", &q, "quoted").await.is_err());
        s.org_slug = "other".into();
        write_secrets(&home, &s).unwrap();
        assert!(buy_it::sync(&home, &mut ledger, "q_mock", &q, "quoted").await.is_err());
        s.org_slug = "test".into();
        write_secrets(&home, &s).unwrap();
        assert_eq!(buy_it::sync(&home, &mut ledger, "q_mock", &q, "quoted").await, Ok(false));
        assert_eq!(buy_it::sync(&home, &mut ledger, "q_mock", &q, "quoted").await, Ok(true));
        let requests = server.join().unwrap();
        let bodies: Vec<Value> = requests.iter().map(|raw| serde_json::from_str(raw.split_once("\r\n\r\n").unwrap().1).unwrap()).collect();
        assert_eq!(bodies[0], bodies[1]);
        assert_eq!(bodies[0]["files"][0]["contentBase64"], "YWJj");
        assert_eq!(bodies[2]["files"], json!([]));
        assert!(!requests.join("").contains("quote-private"));
    }

    #[tokio::test]
    async fn late_profile_cannot_restore_or_replace_a_login() {
        let h = test_hub("late-profile").await;
        let ent = Enterprise::new(&h.hub);
        let replacement = Secrets { url: "https://example.com".into(), token: "new".into(), ..Default::default() };
        for expected in [None, Some(replacement)] {
            let home = ent.home();
            let next = expected.clone();
            let (url, server) = mock_server(1, move |_, route, _| {
                assert_eq!(route, "/v1/me");
                match &next {
                    None => crate::net::enterprise_hub::clear_credentials(&home).unwrap(),
                    Some(s) => write_secrets(&home, s).unwrap(),
                }
                (200, json!({"email":"alex@example.com"}).to_string())
            });
            write_secrets(&ent.home(), &Secrets { url, token: "old".into(), ..Default::default() }).unwrap();
            let result = ent.refresh().await;
            server.join().unwrap();
            assert_eq!(read_secrets(&ent.home()), expected);
            result.unwrap();
        }
    }

    async fn test_hub(tag: &str) -> crate::hub::TestHub {
        let dir = crate::plat::tmp::dir(&format!("ent-signin-{tag}"));
        std::fs::write(dir.join("events.jsonl"), "").unwrap();
        std::fs::write(dir.join("token"), "tok").unwrap();
        let h = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:3799".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        )
        .await
        .unwrap();
        crate::hub::TestHub::new(h, dir)
    }

    fn nav_req(target: &str, host: &str) -> Req {
        Req {
            method: "GET".into(),
            target: target.into(),
            headers: vec![
                ("Host".into(), host.into()),
                ("Sec-Fetch-Mode".into(), "navigate".into()),
                ("Sec-Fetch-Dest".into(), "document".into()),
            ],
            body: Vec::new(),
            trusted: false,
            peer: Some("127.0.0.1:54321".parse().unwrap()),
        }
    }

    /// Tiny HTTP server that serves `n` sequential requests using a closure `(method, path, raw_req) -> (status, body)`.
    fn mock_server<F>(n: usize, handler: F) -> (String, std::thread::JoinHandle<Vec<String>>)
    where
        F: Fn(&str, &str, &str) -> (u16, String) + Send + 'static,
    {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..n {
                let (mut s, _) = l.accept().unwrap();
                let mut got = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let read = s.read(&mut buf).unwrap();
                    got.extend_from_slice(&buf[..read]);
                    let text = String::from_utf8_lossy(&got).to_string();
                    if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                        let len = head
                            .lines()
                            .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                            .unwrap_or(0);
                        if rest.len() >= len {
                            break;
                        }
                    }
                    if read == 0 {
                        break;
                    }
                }
                let raw = String::from_utf8_lossy(&got).to_string();
                let first = raw.lines().next().unwrap_or("");
                let mut parts = first.split(' ');
                let method = parts.next().unwrap_or("");
                let path = parts.next().unwrap_or("");
                let (status, body) = handler(method, path, &raw);
                let _ = write!(
                    s,
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                seen.push(raw);
            }
            seen
        });
        (url, handle)
    }

    #[test]
    fn url_validation_enforces_https_except_loopback() {
        assert_eq!(normalize_url("").unwrap(), DEFAULT_URL);
        assert_eq!(normalize_url("  https://enterprise.example.com/ ").unwrap(), "https://enterprise.example.com");
        assert_eq!(normalize_url("http://127.0.0.1:8080/").unwrap(), "http://127.0.0.1:8080");
        assert_eq!(normalize_url("http://localhost:9000").unwrap(), "http://localhost:9000");
        assert!(normalize_url("http://enterprise.example.com").is_err(), "plain http rejected outside loopback");
        assert!(normalize_url("ftp://enterprise.example.com").is_err());
        assert!(normalize_url("https://").is_err());
        assert!(normalize_url("https://example.com\nX-Inject: 1").is_err());
        // the host the person sees is the host that gets the token
        assert!(normalize_url("https://enterprise.backplaneworks.com@evil.example").is_err(), "userinfo");
        assert!(normalize_url("https://enterprise.backplaneworks.com?x=1").is_err(), "query");
        assert!(normalize_url("https://enterprise.backplaneworks.com#x").is_err(), "fragment");
        assert!(normalize_url("http://[::1]@evil.example").is_err(), "fake IPv6 loopback");
        assert!(normalize_url("http://127.0.0.1@evil.example").is_err(), "fake v4 loopback");
        assert!(normalize_url("http://localhost.evil.example").is_err());
        assert!(normalize_url("https://enterprise.example.com:44x3").is_err(), "port must be digits");
        assert_eq!(normalize_url("http://[::1]:8080").unwrap(), "http://[::1]:8080");
        assert_eq!(normalize_url("https://enterprise.example.com:8443/").unwrap(), "https://enterprise.example.com:8443");
    }

    #[tokio::test]
    async fn pkce_loopback_flow_writes_0600_secrets_and_never_leaks_token() {
        let h = test_hub("pkce").await;
        let ent = Enterprise::new(&h.hub);

        let (srv_url, srv) = mock_server(4, |method, path, raw| {
            if method == "GET" && path.starts_with("/v1/auth/providers") {
                (200, r#"[{"id":"11111111-1111-1111-1111-111111111111","provider":"google","displayName":"Google"}]"#.into())
            } else if method == "POST" && path == "/v1/auth/desktop/token" {
                let body: Value = serde_json::from_str(raw.split_once("\r\n\r\n").unwrap().1).unwrap();
                assert_eq!(body["code"], "tenant1.one_time_code");
                assert!(!body["codeVerifier"].as_str().unwrap_or("").is_empty());
                (
                    200,
                    json!({"token": "bpe_u_super_secret_token", "tokenId": "22222222-2222-2222-2222-222222222222", "expiresAt": "2027-01-01T00:00:00Z"}).to_string(),
                )
            } else if method == "GET" && path == "/v1/me" {
                assert!(raw.to_ascii_lowercase().contains("authorization: bearer bpe_u_super_secret_token"));
                (
                    200,
                    json!({"email": "alex@example.com", "tenantName": "Acme Hardware", "tenantSlug": "acme", "displayName": "Alex"}).to_string(),
                )
            } else if method == "GET" && path == "/v1/policy" {
                (404, "{}".into())
            } else {
                (404, "{}".into())
            }
        });

        let a = ent.begin(&srv_url, "acme", "").await.unwrap();
        assert!(a.authorize_url.contains("/v1/auth/oauth/start?"));
        assert!(a.authorize_url.contains("orgSlug=acme"));
        assert!(a.authorize_url.contains("desktopChallenge="));

        // Simulate browser landing on /oauth/enterprise with state and code
        let route = h.hub.http_for(CALLBACK_PATH).unwrap();
        let target = format!("{CALLBACK_PATH}?state={}&code=tenant1.one_time_code", oauth::enc(&a.state));
        let reply = route.call(&h.hub, &nav_req(&target, "127.0.0.1:3799")).await;
        assert_eq!(reply.status, "200 OK");
        assert!(String::from_utf8_lossy(&reply.body).contains("alex@example.com"));

        // Replay of the same state/code is refused
        let replay = route.call(&h.hub, &nav_req(&target, "127.0.0.1:3799")).await;
        assert_eq!(replay.status, "400 Bad Request");

        // Verify secrets/enterprise.json written with 0600 permissions
        let sec_path = h.cfg.home.join("secrets/enterprise.json");
        assert!(sec_path.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&sec_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "enterprise.json must be 0600, got {mode:o}");
        }
        assert_eq!(
            crate::push::enterprise::credentials(&h.hub).await,
            Some((srv_url.clone(), "bpe_u_super_secret_token".into()))
        );

        // Status view has profile info and NEVER exposes the raw token
        let st = ent.status_view().await;
        assert_eq!(st["connected"], true);
        assert_eq!(st["email"], "alex@example.com");
        assert_eq!(st["org_name"], "Acme Hardware");
        assert_eq!(st["org_slug"], "acme");
        assert!(!st.to_string().contains("bpe_u_super_secret_token"), "token must never appear in status");
        assert!(!st.to_string().to_ascii_lowercase().contains("boat"), "never expose internal codename");

        srv.join().unwrap();
    }

    #[tokio::test]
    async fn csrf_state_mismatch_and_non_loopback_callback_are_rejected() {
        let h = test_hub("csrf").await;
        let ent = Enterprise::new(&h.hub);
        let _a = ent.begin("https://enterprise.example.com", "", "").await.unwrap();
        let route = h.hub.http_for(CALLBACK_PATH).unwrap();

        // Wrong state rejected
        let r = route.call(&h.hub, &nav_req("/oauth/enterprise?state=wrong&code=abc", "127.0.0.1:3799")).await;
        assert_eq!(r.status, "400 Bad Request");

        // Origin header rejected (CSRF)
        let mut with_origin = nav_req("/oauth/enterprise?state=x&code=y", "127.0.0.1:3799");
        with_origin.headers.push(("Origin".into(), "https://evil.example".into()));
        assert_eq!(route.call(&h.hub, &with_origin).await.status, "403 Forbidden");

        // Non-loopback peer rejected
        let mut remote = nav_req("/oauth/enterprise?state=x&code=y", "127.0.0.1:3799");
        remote.peer = Some("100.64.0.9:1234".parse().unwrap());
        assert_eq!(route.call(&h.hub, &remote).await.status, "403 Forbidden");
    }

    #[tokio::test]
    async fn policy_sync_enforces_seat_tier_hard_denies_effort_cap_revocation_and_signout() {
        let h = test_hub("policy-e2e").await;
        let ent = Enterprise::new(&h.hub);
        // Seed a project and thread so hub.request exercises real RPC entry points.
        h.hub
            .commit_many(&[
                json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/tmp/p","at":1}),
                json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
            ])
            .await
            .unwrap();

        let stage = Arc::new(AtomicU64::new(0));
        let server_stage = stage.clone();
        let (srv_url, srv) = mock_server(6, move |method, path, _raw| {
            let current = server_stage.load(Ordering::SeqCst);
            if method == "GET" && path == "/v1/me" {
                if current == 0 {
                    (
                        200,
                        json!({
                            "email": "alex@example.com",
                            "tenantName": "Acme",
                            "tenantSlug": "acme",
                            "role": "engineer",
                            "seatTier": "enterprise_full",
                            "scopes": ["*"]
                        })
                        .to_string(),
                    )
                } else if current == 1 {
                    (
                        200,
                        json!({
                            "email": "alex@example.com",
                            "tenantName": "Acme",
                            "tenantSlug": "acme",
                            "role": "engineer",
                            "seatTier": "bot_only",
                            "scopes": ["*"]
                        })
                        .to_string(),
                    )
                } else {
                    (401, json!({"error": {"message": "token revoked"}}).to_string())
                }
            } else if method == "GET" && path == "/v1/policy" {
                if current == 0 {
                    (
                        200,
                        json!({
                            "llmPolicy": {
                                "providers": [
                                    {"provider": "anthropic", "models": ["claude-sonnet-*"], "zdr": true},
                                    {"provider": "openai", "models": ["*"], "zdr": false}
                                ],
                                "zdrRequired": true
                            },
                            "seatTier": "enterprise_full",
                            "governancePolicy": {
                                "hardDeniedCapabilities": ["tools.shell.exec"],
                                "maxEffort": "medium"
                            },
                            "effectivePolicy": {
                                "role": "engineer",
                                "seatTier": "enterprise_full",
                                "capabilities": [
                                    {"id": "ai.llm.use", "allowed": true, "source": "role_default", "state": "inherit", "roleDefault": true, "orgHardDenied": false, "seatTierBlocked": false, "explanation": "Allowed"},
                                    {"id": "ai.models.external_providers", "allowed": true, "source": "role_default", "state": "inherit", "roleDefault": true, "orgHardDenied": false, "seatTierBlocked": false, "explanation": "Allowed"},
                                    {"id": "ai.models.high_effort", "allowed": true, "source": "role_default", "state": "inherit", "roleDefault": true, "orgHardDenied": false, "seatTierBlocked": false, "explanation": "Allowed"},
                                    {"id": "tools.shell.exec", "allowed": false, "source": "org_hard_deny", "state": "inherit", "roleDefault": true, "orgHardDenied": true, "seatTierBlocked": false, "explanation": "Denied by org hard-deny."},
                                    {"id": "git.push", "allowed": true, "source": "role_default", "state": "inherit", "roleDefault": true, "orgHardDenied": false, "seatTierBlocked": false, "explanation": "Allowed"}
                                ],
                                "allowedCapabilities": ["ai.llm.use", "ai.models.external_providers", "ai.models.high_effort", "git.push"],
                                "effectivePermissions": ["llm:use"],
                                "constraints": {
                                    "allowedProviders": ["anthropic", "openai"],
                                    "maxEffort": "medium"
                                }
                            }
                        })
                        .to_string(),
                    )
                } else {
                    (
                        200,
                        json!({
                            "llmPolicy": {
                                "providers": [{"provider": "anthropic", "models": ["*"], "zdr": true}],
                                "zdrRequired": true
                            },
                            "seatTier": "bot_only",
                            "governancePolicy": {},
                            "effectivePolicy": {
                                "role": "engineer",
                                "seatTier": "bot_only",
                                "capabilities": [],
                                "allowedCapabilities": ["ai.llm.use", "compute.bots.operate", "compute.vm.use", "collab.rooms.use", "parts.read", "boards.read"],
                                "effectivePermissions": ["llm:use"],
                                "constraints": {"allowedProviders": ["anthropic"]}
                            }
                        })
                        .to_string(),
                    )
                }
            } else {
                (204, String::new())
            }
        });

        // Drive each policy refresh explicitly. A new sign-in would also start
        // an independent VM profile refresh against this six-request server.
        crate::net::enterprise_hub::write_credentials(&h.cfg.home, &srv_url, "bpe_u_policy_test_tok").unwrap();
        ent.refresh().await.unwrap();
        let st = ent.status_view().await;
        assert_eq!(st["seat_tier"], "enterprise_full");
        assert_eq!(st["policy"]["status"], "active");
        assert!(!st.to_string().to_ascii_lowercase().contains("boat"));

        let (mut conn, _) = h.hub.connect(false);
        // Hard-denied shell execution is blocked at Hub::request.
        let r_term = h.hub.request(&mut conn, &json!({"id": 1, "m": "term.open", "p": {"thread": "t1"}})).await;
        assert_eq!(r_term[0]["ok"], false);
        assert_eq!(r_term[0]["errorCode"], "enterprise_org_hard_deny");

        // Effort cap medium blocks high effort, allows medium.
        let r_high = h.hub.request(&mut conn, &json!({"id": 2, "m": "thread.effort", "p": {"thread": "t1", "effort": "high"}})).await;
        assert_eq!(r_high[0]["ok"], false);
        assert_eq!(r_high[0]["errorCode"], "enterprise_effort_capped");

        // ZDR blocks non-ZDR codex provider.
        let r_codex = h.hub.request(&mut conn, &json!({"id": 3, "m": "thread.provider", "p": {"thread": "t1", "provider": "codex"}})).await;
        assert_eq!(r_codex[0]["ok"], false);
        assert_eq!(r_codex[0]["errorCode"], "enterprise_zdr_required");

        // Refresh picks up seat downgrade to bot_only (privilege drop!).
        stage.store(1, Ordering::SeqCst);
        ent.refresh().await.unwrap();
        let st2 = ent.status_view().await;
        assert_eq!(st2["seat_tier"], "bot_only");
        assert_eq!(st2["policy"]["privilegeDropped"], true);
        let r_git = h.hub.request(&mut conn, &json!({"id": 4, "m": "git.act", "p": {"thread": "t1", "action": "commit_push"}})).await;
        assert_eq!(r_git[0]["ok"], false);
        assert_eq!(r_git[0]["errorCode"], "enterprise_seat_tier_blocked");

        // Refresh sees 401 -> immediately fails closed as revoked!
        stage.store(2, Ordering::SeqCst);
        assert!(ent.refresh().await.is_err());
        let st3 = ent.status_view().await;
        assert_eq!(st3["connection_status"], "expired");
        assert_eq!(st3["policy"]["status"], "revoked");
        let r_turn = h.hub.request(&mut conn, &json!({"id": 5, "m": "turn.start", "p": {"thread": "t1", "text": "hi"}})).await;
        assert_eq!(r_turn[0]["ok"], false);
        assert_eq!(r_turn[0]["errorCode"], "enterprise_session_revoked");

        // Sign-out is always allowed and returns hub to unenrolled personal mode.
        ent.sign_out().await.unwrap();
        assert_eq!(policy::state_for(&h.cfg.home), policy::PolicyState::Unenrolled);
        let _ = tokio::task::spawn_blocking(move || srv.join().unwrap()).await.unwrap();
    }

    #[tokio::test]
    async fn corrupted_policy_payload_fails_closed() {
        let h = test_hub("policy-corrupt").await;
        let ent = Enterprise::new(&h.hub);
        let (srv_url, srv) = mock_server(2, |method, path, _raw| {
            if method == "GET" && path == "/v1/me" {
                (200, json!({"email": "sam@example.com", "tenantName": "Lab", "role": "org_admin"}).to_string())
            } else if method == "GET" && path == "/v1/policy" {
                (200, r#"{"seatTier":"invalid_tier_value"}"#.into())
            } else {
                (404, "{}".into())
            }
        });

        ent.set_token(&srv_url, "lab", "bpe_u_corrupt_test").await.unwrap();
        let st = ent.status_view().await;
        assert_eq!(st["policy"]["status"], "invalid");
        assert!(policy::check_capability(&h.cfg.home, policy::Capability::AiLlmUse).is_err());
        assert!(policy::check_capability(&h.cfg.home, policy::Capability::ToolsShellExec).is_err());

        policy::clear(&h.cfg.home);
        let _ = tokio::task::spawn_blocking(move || srv.join().unwrap()).await.unwrap();
    }

    #[tokio::test]
    async fn boot_race_hub_rpc_waits_for_initial_policy_sync_and_allows_legacy_server() {
        let h = test_hub("policy-boot-race").await;
        h.hub
            .commit_many(&[
                json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/tmp/p","at":1}),
                json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
            ])
            .await
            .unwrap();

        let (srv_url, srv) = mock_server(2, |method, path, _raw| {
            // Simulate realistic network latency during boot so the RPC arrives first.
            std::thread::sleep(std::time::Duration::from_millis(80));
            if method == "GET" && path == "/v1/me" {
                (
                    200,
                    json!({
                        "email": "dev@example.com",
                        "tenantName": "DevOrg",
                        "tenantSlug": "devorg",
                        "role": "owner"
                    })
                    .to_string(),
                )
            } else if method == "GET" && path == "/v1/policy" {
                // Legacy server without /v1/policy enabled.
                (404, json!({"error": "not found"}).to_string())
            } else {
                (204, String::new())
            }
        });

        // Pre-populate secrets/enterprise.json with NO enterprise-policy.json cache (first boot).
        write_secrets(
            &h.cfg.home,
            &Secrets {
                url: srv_url.clone(),
                token: "bpe_u_boot_test_tok".into(),
                org_slug: "devorg".into(),
                email: "dev@example.com".into(),
                org_name: "DevOrg".into(),
                display_name: "Dev".into(),
                expires_at: String::new(),
            },
        )
        .unwrap();
        policy::clear(&h.cfg.home);
        assert!(matches!(policy::state_for(&h.cfg.home), policy::PolicyState::Unverified { .. }));

        let ent = Enterprise::new(&h.hub);
        policy::begin_initial_sync(&h.cfg.home);
        let ent_bg = ent.clone();
        let sync_task = tokio::spawn(async move {
            let res = ent_bg.refresh().await;
            policy::finish_initial_sync(&ent_bg.home());
            res
        });

        // Governed RPC arrives immediately while initial sync is still in flight:
        // must wait for initial sync rather than failing closed with enterprise_policy_unverified.
        let (mut conn, _) = h.hub.connect(false);
        let r = h
            .hub
            .request(&mut conn, &json!({"id": 1, "m": "thread.effort", "p": {"thread": "t1", "effort": "high"}}))
            .await;
        // Not blocked by enterprise_policy_unverified!
        assert_ne!(r[0]["errorCode"], "enterprise_policy_unverified");
        assert!(sync_task.await.unwrap().is_ok());
        assert!(matches!(policy::state_for(&h.cfg.home), policy::PolicyState::Active(_)));
        assert!(policy::check_llm(&h.cfg.home, "claude", "claude-opus-4", None, "high").is_ok());
        assert!(policy::check_llm(&h.cfg.home, "grok", "", None, "high").is_ok());

        policy::clear(&h.cfg.home);
        let _ = tokio::task::spawn_blocking(move || srv.join().unwrap()).await.unwrap();
    }
}
