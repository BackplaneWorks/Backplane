//! MCP OAuth 2.0 client (RFC 9728, RFC 8414, RFC 7591, RFC 7636 PKCE S256, RFC 8707 Resource Indicators, RFC 8252 Loopback, RFC 7009 Revocation).
//!
//! All tokens and DCR client secrets are sealed in the hub's vault under `hub.mcp.oauth.<server_id>` (AES-256-GCM; never exposed to agents,
//! `secret_run`, `servers.json`, `state.json`, argv, or logs). HTTP calls go through `google::net::send_in` (`proc::Kind::Net`, 0600 `-K` files).
use crate::{
    api::{Fut, HttpHandler, HttpReply},
    auth::Req as HttpReq,
    google::{net as gnet, oauth as goauth},
    hub::Hub,
    settings::vault,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Notify,
};

pub const VAULT_PREFIX: &str = "hub.mcp.oauth.";
pub const CALLBACK_PATH: &str = "/oauth/mcp/callback";
/// How long an in-flight OAuth sign-in attempt stays valid before expiring.
pub const ATTEMPT_TTL_S: u64 = 600;
/// Proactive refresh threshold: refresh when access token has <= 120s left (background) or <= 60s left (on demand).
pub const PROACTIVE_REFRESH_S: u64 = 120;
pub const ON_DEMAND_REFRESH_S: u64 = 60;

/// Optional per-server OAuth configuration persisted in `servers.json` (NEVER holds tokens or raw client_secret!).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Optional static OAuth client_id override (skips RFC 7591 DCR when set).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_id: String,
    /// Optional vault secret name holding a static client_secret (never plaintext!).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_secret: String,
    /// Optional space-separated / list of requested scopes override.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
    /// Optional authorization server issuer override.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub authorization_server: String,
}

/// Vault-sealed OAuth state for one MCP server (`hub.mcp.oauth.<id>`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StoredOAuth {
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub token_type: String,
    /// Epoch seconds when `access_token` expires (0 = unknown / non-expiring).
    #[serde(default)]
    pub expires_at: u64,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub resource: String,
    #[serde(default)]
    pub issuer: String,
    #[serde(default)]
    pub authorization_endpoint: String,
    #[serde(default)]
    pub token_endpoint: String,
    #[serde(default)]
    pub registration_endpoint: String,
    #[serde(default)]
    pub revocation_endpoint: String,
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    #[serde(default)]
    pub dcr: bool,
    #[serde(default)]
    pub registered_redirect_uri: String,
    #[serde(default)]
    pub updated_at: u64,
}

/// Parsed `WWW-Authenticate: Bearer ...` challenge (RFC 9728 §5.1).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WwwAuth {
    pub resource_metadata: String,
    pub scope: String,
    pub error: String,
    pub error_description: String,
}

/// Discovered OAuth endpoints for an MCP server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredMeta {
    pub resource: String,
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_endpoint: String,
    pub revocation_endpoint: String,
    pub scopes_supported: Vec<String>,
    pub pkce_s256_supported: bool,
}

/// Callback delivery mode chosen by the initiating client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallbackMode {
    /// Local desktop: spin up an ephemeral `http://127.0.0.1:<port>/callback` listener (RFC 8252).
    Loopback,
    /// Web / remote client: use the hub's own `/oauth/mcp/callback` route.
    Hub { origin: String },
    /// Mobile (iOS ASWebAuthenticationSession / Android Custom Tabs): hub callback then 302 to `<scheme>://mcp-oauth/callback`.
    Mobile { origin: String, scheme: String },
}

/// In-flight OAuth authorization attempt.
#[derive(Clone, Debug)]
pub struct Attempt {
    pub id: String,
    pub server_id: String,
    pub server_title: String,
    pub verifier: String,
    pub state: String,
    pub redirect_uri: String,
    pub auth_url: String,
    pub meta: DiscoveredMeta,
    pub client_id: String,
    pub client_secret: String,
    pub dcr: bool,
    pub scopes: Vec<String>,
    pub mobile_scheme: String,
    pub started_at: u64,
    pub cancel_epoch: u64,
    pub cancelled: bool,
}

/// Per-server runtime OAuth status (in-memory, safe to serialize to UI — NEVER contains tokens/secrets).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RuntimeStatus {
    /// "unauthenticated" | "pending" | "connected" | "error"
    pub state: String,
    pub attempt_id: String,
    pub auth_url: String,
    pub error: String,
    pub error_code: String,
    pub expires_at: u64,
    pub scopes: Vec<String>,
    pub issuer: String,
    pub discovered: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenError {
    AuthRequired(String),
    Transient(String),
}

impl std::fmt::Display for TokenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TokenError::AuthRequired(s) | TokenError::Transient(s) => f.write_str(s),
        }
    }
}

/// Constant-time equality for CSRF `state` validation.
pub fn ct_eq(a: &str, b: &str) -> bool {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    if ab.len() != bb.len() || ab.is_empty() {
        return false;
    }
    ab.iter().zip(bb.iter()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Parse a `WWW-Authenticate` header value for a `Bearer` challenge (RFC 6750 / RFC 9728).
pub fn parse_www_authenticate(header: &str) -> Option<WwwAuth> {
    let trimmed = header.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Locate "Bearer" scheme (case-insensitive) as a standalone token.
    let lower = trimmed.to_ascii_lowercase();
    let idx = lower.find("bearer")?;
    let after = &trimmed[idx + 6..];
    if !after.is_empty() && !after.starts_with(|c: char| c.is_ascii_whitespace() || c == ',') {
        return None;
    }
    let mut out = WwwAuth::default();
    let mut rest = after.trim_start();
    while !rest.is_empty() {
        // Parse key=value or key="quoted value"
        let eq = match rest.find('=') {
            Some(i) => i,
            None => break,
        };
        let key = rest[..eq].trim().trim_start_matches(',').trim().to_ascii_lowercase();
        // If key contains whitespace, another auth scheme started (e.g. `, Basic realm=...`).
        if key.is_empty() || key.contains(char::is_whitespace) {
            break;
        }
        rest = rest[eq + 1..].trim_start();
        let val = if let Some(after_q) = rest.strip_prefix('"') {
            let mut s = String::new();
            let mut chars = after_q.char_indices();
            let mut end_idx = after_q.len();
            while let Some((i, c)) = chars.next() {
                if c == '\\' {
                    if let Some((_, next_c)) = chars.next() {
                        s.push(next_c);
                    }
                } else if c == '"' {
                    end_idx = i + 1;
                    break;
                } else {
                    s.push(c);
                }
            }
            rest = after_q[end_idx..].trim_start().trim_start_matches(',').trim_start();
            s
        } else {
            let end = rest.find([',', ' ']).unwrap_or(rest.len());
            let s = rest[..end].to_string();
            rest = rest[end..].trim_start().trim_start_matches(',').trim_start();
            s
        };
        match key.as_str() {
            "resource_metadata" => out.resource_metadata = val,
            "scope" => out.scope = val,
            "error" => out.error = val,
            "error_description" => out.error_description = val,
            _ => {}
        }
    }
    Some(out)
}

/// Split an HTTP(S) URL into `(scheme, authority, path)` after rejecting unsafe schemes, userinfo, control chars, or metadata IPs.
pub fn split_url(url: &str) -> Option<(String, String, String)> {
    let u = url.trim();
    if u.is_empty() || u.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let (scheme, rest) = if let Some(r) = u.strip_prefix("https://") {
        ("https", r)
    } else if let Some(r) = u.strip_prefix("http://") {
        ("http", r)
    } else {
        return None;
    };
    let no_frag = rest.split('#').next().unwrap_or("");
    let no_query = no_frag.split('?').next().unwrap_or("");
    let (auth, path) = match no_query.find('/') {
        Some(i) => (&no_query[..i], &no_query[i..]),
        None => (no_query, ""),
    };
    if auth.is_empty() || auth.contains('@') {
        return None;
    }
    let host = if auth.starts_with('[') {
        auth.split(']').next().map(|s| format!("{s}]")).unwrap_or_default()
    } else {
        auth.split(':').next().unwrap_or("").to_ascii_lowercase()
    };
    if host.is_empty() {
        return None;
    }
    // Block loopback-wildcard, cloud metadata, link-local, and private IPs (SSRF protection)
    let bare_host = host.trim_start_matches('[').trim_end_matches(']');
    let is_loopback = host == "127.0.0.1" || host == "localhost" || host == "[::1]";
    if bare_host == "0.0.0.0" || bare_host == "::" || bare_host == "metadata.google.internal" {
        return None;
    }
    if let Ok(ip) = bare_host.parse::<std::net::IpAddr>() {
        match ip {
            std::net::IpAddr::V4(v4) => {
                let o = v4.octets();
                if v4.is_unspecified()
                    || v4.is_link_local()
                    || v4.is_broadcast()
                    || v4.is_multicast()
                    || (o[0] == 169 && o[1] == 254)
                    || (o[0] == 100 && (64..=127).contains(&o[1]))
                    || (!is_loopback && v4.is_private())
                {
                    return None;
                }
            }
            std::net::IpAddr::V6(v6) => {
                let segs = v6.segments();
                let is_link_local = (segs[0] & 0xffc0) == 0xfe80;
                let is_ula = (segs[0] & 0xfe00) == 0xfc00;
                if v6.is_unspecified() || v6.is_multicast() || is_link_local || (!is_loopback && is_ula) {
                    return None;
                }
            }
        }
    }
    // Plain http:// is only allowed for loopback (RFC 8252 / local test harnesses)
    if scheme == "http" && !is_loopback {
        return None;
    }
    Some((scheme.to_string(), auth.to_string(), path.to_string()))
}

/// Strictly validate a mobile custom URL scheme per RFC 3986, rejecting web/script/control schemes.
pub fn valid_mobile_scheme(scheme: &str) -> bool {
    let s = scheme.trim();
    if s.is_empty() || s.len() > 64 {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if matches!(lower.as_str(), "http" | "https" | "javascript" | "data" | "file" | "vbscript" | "blob" | "about") {
        return false;
    }
    let mut chars = s.chars();
    let Some(first) = chars.next() else { return false };
    first.is_ascii_alphabetic() && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Extract canonical `(scheme, lowercase_host, effective_port)` origin for an HTTP(S) URL.
/// Fails closed (`None`) on empty/malformed URLs, non-http(s) schemes, userinfo (`@`), backslashes, or invalid ports.
pub fn url_origin(url: &str) -> Option<(String, String, u16)> {
    if url.is_empty() || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let u = url;
    let (scheme, default_port, rest) = if u.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://")) {
        ("https", 443u16, &u[8..])
    } else if u.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://")) {
        ("http", 80u16, &u[7..])
    } else {
        return None;
    };
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let auth = &rest[..auth_end];
    if auth.is_empty() || auth.contains('@') || auth.contains('\\') {
        return None;
    }
    let (host_raw, port_raw) = if let Some(after_open) = auth.strip_prefix('[') {
        let close = after_open.find(']')?;
        let h = &auth[..close + 2];
        let rem = &after_open[close + 1..];
        if rem.is_empty() {
            (h, None)
        } else if let Some(p) = rem.strip_prefix(':') {
            (h, Some(p))
        } else {
            return None;
        }
    } else if let Some((h, p)) = auth.rsplit_once(':') {
        if h.contains(':') {
            return None;
        }
        (h, Some(p))
    } else {
        (auth, None)
    };
    if host_raw.is_empty() || host_raw == "[]" {
        return None;
    }
    let host = if let Some(inner) = host_raw.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let ip: std::net::Ipv6Addr = inner.parse().ok()?;
        format!("[{ip}]")
    } else {
        if !host_raw.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
            return None;
        }
        host_raw.to_ascii_lowercase()
    };
    let port = match port_raw {
        None => default_port,
        Some(p) => {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let n: u16 = p.parse().ok()?;
            if n == 0 {
                return None;
            }
            n
        }
    };
    Some((scheme.to_string(), host, port))
}

/// True iff both URLs parse to the exact same `(scheme, host, effective_port)` origin.
/// Fails closed (`false`) if either URL is empty or unparseable.
pub fn origin_matches(a: &str, b: &str) -> bool {
    match (url_origin(a), url_origin(b)) {
        (Some(oa), Some(ob)) => oa == ob,
        _ => false,
    }
}

/// RFC 9728 §3.3: Protected Resource Metadata `resource` must match `mcp_url` or be a path-boundary prefix of it.
pub fn resource_matches(prm_resource: &str, mcp_url: &str) -> bool {
    let r = canonical_resource(prm_resource).trim_end_matches('/').to_string();
    let m = canonical_resource(mcp_url).trim_end_matches('/').to_string();
    if r.is_empty() || m.is_empty() {
        return false;
    }
    if r == m {
        return true;
    }
    m.starts_with(&r) && m.as_bytes().get(r.len()) == Some(&b'/')
}

/// RFC 8414 §3.3 / RFC 9207: Authorization Server `issuer` must match the requested issuer (normalized without trailing slash).
pub fn issuer_matches(returned: &str, expected: &str) -> bool {
    let a = returned.trim().trim_end_matches('/');
    let b = expected.trim().trim_end_matches('/');
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    // When falling back to an MCP server URL with a path, allow the server's origin as the issuer
    if let Some((s, auth, _)) = split_url(b) {
        if a == format!("{s}://{auth}") {
            return true;
        }
    }
    false
}

/// Validate that a URL is safe to contact or open for OAuth endpoints.
pub fn safe_oauth_url(url: &str) -> bool {
    split_url(url).is_some()
}

/// Canonical resource URI (RFC 8707): scheme + authority + path (no fragment).
pub fn canonical_resource(mcp_url: &str) -> String {
    let no_frag = mcp_url.trim().split('#').next().unwrap_or("").trim();
    no_frag.to_string()
}

/// Candidate Protected Resource Metadata URLs (RFC 9728 §3.1) for a given MCP server URL.
pub fn prm_candidates(mcp_url: &str, www_resource_metadata: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(rm) = www_resource_metadata {
        let rm = rm.trim();
        if !rm.is_empty() && safe_oauth_url(rm) {
            out.push(rm.to_string());
        }
    }
    if let Some((scheme, auth, path)) = split_url(mcp_url) {
        let trimmed = path.trim_end_matches('/');
        if !trimmed.is_empty() && trimmed != "/" {
            let p = format!("{scheme}://{auth}/.well-known/oauth-protected-resource{trimmed}");
            if !out.contains(&p) {
                out.push(p);
            }
        }
        let root = format!("{scheme}://{auth}/.well-known/oauth-protected-resource");
        if !out.contains(&root) {
            out.push(root);
        }
    }
    out
}

/// Candidate Authorization Server Metadata URLs (RFC 8414 §3 + OpenID Connect fallback).
pub fn as_meta_candidates(issuer_or_url: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some((scheme, auth, path)) = split_url(issuer_or_url) else {
        return out;
    };
    let trimmed = path.trim_end_matches('/');
    if !trimmed.is_empty() && trimmed != "/" {
        out.push(format!("{scheme}://{auth}/.well-known/oauth-authorization-server{trimmed}"));
        out.push(format!("{scheme}://{auth}/.well-known/openid-configuration{trimmed}"));
        out.push(format!("{scheme}://{auth}{trimmed}/.well-known/openid-configuration"));
    }
    let root_as = format!("{scheme}://{auth}/.well-known/oauth-authorization-server");
    if !out.contains(&root_as) {
        out.push(root_as);
    }
    let root_oidc = format!("{scheme}://{auth}/.well-known/openid-configuration");
    if !out.contains(&root_oidc) {
        out.push(root_oidc);
    }
    out
}

/// Build an RFC 6749 + RFC 7636 (PKCE S256) + RFC 8707 (`resource`) authorization URL.
pub fn build_auth_url(
    authorization_endpoint: &str,
    client_id: &str,
    redirect_uri: &str,
    code_challenge: &str,
    state: &str,
    resource: &str,
    scopes: &[String],
) -> String {
    let mut ps = vec![
        "response_type=code".to_string(),
        goauth::pair("client_id", client_id),
        goauth::pair("redirect_uri", redirect_uri),
        goauth::pair("code_challenge", code_challenge),
        "code_challenge_method=S256".to_string(),
        goauth::pair("state", state),
    ];
    if !resource.is_empty() {
        ps.push(goauth::pair("resource", resource));
    }
    if !scopes.is_empty() {
        ps.push(goauth::pair("scope", &scopes.join(" ")));
    }
    let sep = if authorization_endpoint.contains('?') { "&" } else { "?" };
    format!("{authorization_endpoint}{sep}{}", ps.join("&"))
}

/// Build an authorization_code token exchange form body with PKCE verifier and RFC 8707 `resource`.
pub fn code_exchange_body(
    client_id: &str,
    client_secret: &str,
    code: &str,
    verifier: &str,
    redirect_uri: &str,
    resource: &str,
) -> String {
    let mut ps = vec![
        "grant_type=authorization_code".to_string(),
        goauth::pair("code", code),
        goauth::pair("redirect_uri", redirect_uri),
        goauth::pair("client_id", client_id),
        goauth::pair("code_verifier", verifier),
    ];
    if !client_secret.is_empty() {
        ps.push(goauth::pair("client_secret", client_secret));
    }
    if !resource.is_empty() {
        ps.push(goauth::pair("resource", resource));
    }
    ps.join("&")
}

/// Build a refresh_token form body with RFC 8707 `resource`.
pub fn refresh_token_body(
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
    resource: &str,
) -> String {
    let mut ps = vec![
        "grant_type=refresh_token".to_string(),
        goauth::pair("refresh_token", refresh_token),
        goauth::pair("client_id", client_id),
    ];
    if !client_secret.is_empty() {
        ps.push(goauth::pair("client_secret", client_secret));
    }
    if !resource.is_empty() {
        ps.push(goauth::pair("resource", resource));
    }
    ps.join("&")
}

/// Human-readable relative expiry string (never leaks timestamps or raw errors).
pub fn format_expires_in(expires_at: u64, now: u64) -> String {
    if expires_at == 0 {
        return String::new();
    }
    if expires_at <= now {
        return "soon".to_string();
    }
    let rem = expires_at - now;
    if rem < 60 {
        "<1m".to_string()
    } else if rem < 3600 {
        format!("{}m", rem / 60)
    } else if rem < 86400 {
        format!("{}h", rem / 3600)
    } else {
        format!("{}d", rem / 86400)
    }
}

/// Map OAuth error codes / raw provider messages into clean, human-readable UI copy (never raw JSON or tokens).
pub fn friendly_error(code: &str, desc: &str) -> String {
    match code.trim() {
        "access_denied" => "Sign-in was cancelled or access was denied.".into(),
        "state_mismatch" => "Sign-in could not be verified (security state mismatch). Try again.".into(),
        "invalid_grant" => "Your session expired or was revoked. Sign in again.".into(),
        "invalid_client" | "unauthorized_client" => "This server rejected the OAuth client registration. Re-authenticate to register again.".into(),
        "invalid_scope" => "The server did not accept the requested permissions.".into(),
        "temporarily_unavailable" | "server_error" => "The authorization server is temporarily unavailable. Try again shortly.".into(),
        "expired_attempt" => "That sign-in link expired before completing. Try signing in again.".into(),
        "discovery_failed" => "Could not discover OAuth settings for this server.".into(),
        "dcr_failed" => "Automatic client registration was refused by this server. You can configure a static Client ID in Edit.".into(),
        _ => {
            let clean = desc.trim();
            if !clean.is_empty() && !clean.starts_with('{') && !clean.starts_with('<') && clean.len() <= 180 {
                clean.to_string()
            } else if !code.trim().is_empty() && code.len() <= 48 && !code.starts_with('{') {
                format!("Sign-in failed ({}). Try again.", code.trim())
            } else {
                "Sign-in did not complete. Try again.".into()
            }
        }
    }
}

/// Vault storage helpers (AES-256-GCM via `vault::own_*`).
pub fn vault_key(server_id: &str) -> String {
    format!("{VAULT_PREFIX}{server_id}")
}

pub fn load_stored(server_id: &str) -> Option<StoredOAuth> {
    let raw = vault::own_get(&vault_key(server_id))?;
    serde_json::from_str(&raw).ok()
}

pub fn save_stored(server_id: &str, stored: &StoredOAuth) -> Result<(), String> {
    let json = serde_json::to_string(stored).map_err(|e| e.to_string())?;
    let r = vault::own_put(&vault_key(server_id), &json, &format!("MCP OAuth tokens for {server_id}"));
    if crate::settings::secret::saved_is(&r) {
        Ok(())
    } else {
        Err(r.strip_prefix("fail ").unwrap_or(&r).to_string())
    }
}

pub fn delete_stored(server_id: &str) {
    let _ = vault::own_del(&vault_key(server_id));
}

/// Parse an OAuth token response JSON into `(access_token, refresh_token, token_type, expires_at, scopes)`.
pub fn parse_token_response(body: &str, now: u64) -> Result<(String, String, String, u64, Vec<String>), (String, String)> {
    let v: Value = serde_json::from_str(body).map_err(|_| ("invalid_response".to_string(), "Token server returned invalid data.".to_string()))?;
    if let Some(err) = v.get("error").and_then(Value::as_str) {
        let desc = v.get("error_description").and_then(Value::as_str).unwrap_or("");
        return Err((err.to_string(), desc.to_string()));
    }
    let access = v.get("access_token").and_then(Value::as_str).unwrap_or("").trim().to_string();
    if access.is_empty() {
        return Err(("missing_token".to_string(), "Token response did not include an access token.".to_string()));
    }
    let refresh = v.get("refresh_token").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let token_type = v.get("token_type").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("Bearer").to_string();
    let expires_in = v.get("expires_in").and_then(|x| x.as_u64().or_else(|| x.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0);
    let expires_at = if expires_in > 0 { now.saturating_add(expires_in) } else { 0 };
    let scopes = v.get("scope").and_then(Value::as_str).unwrap_or("").split_whitespace().map(str::to_string).collect();
    Ok((access, refresh, token_type, expires_at, scopes))
}

/// The central MCP OAuth manager owned by `Mcpx`.
pub struct OAuthManager {
    pub home: std::path::PathBuf,
    pub hub: Arc<Hub>,
    /// Active sign-in attempts keyed by `server_id`.
    attempts: Mutex<HashMap<String, Attempt>>,
    /// Cached discovered metadata keyed by `server_id`.
    discovered: Mutex<HashMap<String, DiscoveredMeta>>,
    /// Outstanding 401s. Keep the challenge for discovery when the person clicks Sign in.
    challenges: Mutex<HashMap<String, String>>,
    /// Last error per server (cleared on success or disconnect).
    errors: Mutex<HashMap<String, (String, String)>>, // (code, friendly_msg)
    /// Single-flight per-server refresh locks to prevent concurrent refresh-token rotation races.
    refresh_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Per-server waiter notifications so blocked MCP tool calls wake up as soon as OAuth finishes or fails.
    waiters: Mutex<HashMap<String, Arc<Notify>>>,
    /// Monotonic cancellation counter per server so `wait_for_auth` exits immediately when cancelled or disconnected.
    cancel_epoch: Mutex<HashMap<String, u64>>,
    /// Optional hook called whenever OAuth status changes so `Mcpx` can publish live updates to all clients.
    on_change: Mutex<Option<Arc<dyn Fn(&str) + Send + Sync>>>,
    /// Optional tailnet origin override for tests.
    pub here_override: Mutex<Option<String>>,
}

// TCP can split the target and headers across reads. Limit the whole request head to 16 KiB.
async fn callback_line(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> Option<String> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut reader = BufReader::new(stream.take(16384));
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line)).await.ok()?.ok()?;
    if !line.ends_with('\n') { return None }
    // Closing with unread headers can reset the browser's socket. A slow header must not lose the answer.
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        let mut header = Vec::new();
        loop {
            header.clear();
            match reader.read_until(b'\n', &mut header).await {
                Ok(0) | Err(_) => break,
                Ok(_) if header.as_slice() == b"\r\n" || header.as_slice() == b"\n" => break,
                Ok(_) => {}
            }
        }
    }).await;
    Some(line)
}

impl OAuthManager {
    pub fn new(home: std::path::PathBuf, hub: Arc<Hub>) -> Arc<Self> {
        Arc::new(Self {
            home,
            hub,
            attempts: Mutex::new(HashMap::new()),
            discovered: Mutex::new(HashMap::new()),
            challenges: Mutex::new(HashMap::new()),
            errors: Mutex::new(HashMap::new()),
            refresh_locks: Mutex::new(HashMap::new()),
            waiters: Mutex::new(HashMap::new()),
            cancel_epoch: Mutex::new(HashMap::new()),
            on_change: Mutex::new(None),
            here_override: Mutex::new(None),
        })
    }

    pub fn set_on_change(&self, f: Arc<dyn Fn(&str) + Send + Sync>) {
        *self.on_change.lock().unwrap() = Some(f);
    }

    fn notify_change(&self, server_id: &str) {
        if let Some(w) = self.waiters.lock().unwrap().get(server_id).cloned() {
            w.notify_waiters();
        }
        let cb = self.on_change.lock().unwrap().clone();
        if let Some(f) = cb {
            f(server_id);
        }
    }

    fn refresh_lock(&self, server_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.refresh_locks
            .lock()
            .unwrap()
            .entry(server_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    fn waiter(&self, server_id: &str) -> Arc<Notify> {
        self.waiters
            .lock()
            .unwrap()
            .entry(server_id.to_string())
            .or_insert_with(|| Arc::new(Notify::new()))
            .clone()
    }

    pub fn now_s() -> u64 {
        crate::hub::now_ms() / 1000
    }

    pub fn is_discovered(&self, server_id: &str) -> bool {
        self.discovered.lock().unwrap().contains_key(server_id)
    }

    pub fn cached_meta(&self, server_id: &str) -> Option<DiscoveredMeta> {
        self.discovered.lock().unwrap().get(server_id).cloned()
    }

    /// A probe must not wait for metadata fetches or start an authorization attempt.
    pub fn require_sign_in(&self, server_id: &str, www: &str) {
        let first = {
            let mut challenges = self.challenges.lock().unwrap();
            let first = !challenges.contains_key(server_id);
            if first || !www.is_empty() {
                challenges.insert(server_id.into(), www.into());
            }
            first
        };
        if first {
            self.errors.lock().unwrap().remove(server_id);
            self.notify_change(server_id);
        }
    }

    /// A previous denied attempt shouldn't instantly fail a new, explicit call.
    pub(super) fn begin_wait(&self, server_id: &str) -> u64 {
        self.errors.lock().unwrap().remove(server_id);
        self.cancel_generation(server_id)
    }

    pub(super) fn needs_sign_in(&self, server_id: &str) -> bool {
        self.challenges.lock().unwrap().contains_key(server_id)
    }

    /// Return the current UI-safe OAuth status for `server_id` (NEVER includes tokens or client secrets).
    /// Stored tokens are only considered connected when their `resource` origin matches `server_url`.
    pub fn status(&self, server_id: &str, server_url: &str, oauth_cfg: Option<&OAuthConfig>, now: u64) -> Option<RuntimeStatus> {
        let required = self.needs_sign_in(server_id);
        let enabled_cfg = required || oauth_cfg.map_or(false, |c| c.enabled);
        let disc = self.discovered.lock().unwrap().get(server_id).cloned().filter(|m| origin_matches(&m.resource, server_url));
        let stored = load_stored(server_id).filter(|s| origin_matches(&s.resource, server_url));
        let attempt = self.attempts.lock().unwrap().get(server_id).cloned().filter(|a| !a.cancelled && now.saturating_sub(a.started_at) < ATTEMPT_TTL_S);
        let err = self.errors.lock().unwrap().get(server_id).cloned();

        if !enabled_cfg && disc.is_none() && stored.is_none() && attempt.is_none() && err.is_none() {
            return None;
        }

        if let Some(a) = attempt {
            return Some(RuntimeStatus {
                state: "pending".into(),
                attempt_id: a.id,
                auth_url: a.auth_url,
                error: String::new(),
                error_code: String::new(),
                expires_at: stored.as_ref().map_or(0, |s| s.expires_at),
                scopes: a.scopes,
                issuer: a.meta.issuer,
                discovered: true,
            });
        }

        if let Some((code, msg)) = err {
            return Some(RuntimeStatus {
                state: "error".into(),
                attempt_id: String::new(),
                auth_url: String::new(),
                error: msg,
                error_code: code,
                expires_at: 0,
                scopes: stored.as_ref().map_or_else(Vec::new, |s| s.scopes.clone()),
                issuer: stored.as_ref().map(|s| s.issuer.clone()).or_else(|| disc.as_ref().map(|d| d.issuer.clone())).unwrap_or_default(),
                discovered: disc.is_some() || stored.is_some(),
            });
        }

        if let Some(s) = stored.filter(|_| !required) {
            if !s.access_token.is_empty() && (s.expires_at == 0 || s.expires_at > now || !s.refresh_token.is_empty()) {
                return Some(RuntimeStatus {
                    state: "connected".into(),
                    attempt_id: String::new(),
                    auth_url: String::new(),
                    error: String::new(),
                    error_code: String::new(),
                    expires_at: s.expires_at,
                    scopes: s.scopes,
                    issuer: s.issuer,
                    discovered: true,
                });
            }
        }

        Some(RuntimeStatus {
            state: "unauthenticated".into(),
            attempt_id: String::new(),
            auth_url: String::new(),
            error: String::new(),
            error_code: String::new(),
            expires_at: 0,
            scopes: disc.as_ref().map_or_else(Vec::new, |d| d.scopes_supported.clone()),
            issuer: disc.as_ref().map_or_else(String::new, |d| d.issuer.clone()),
            discovered: disc.is_some(),
        })
    }

    /// Serialize UI-safe OAuth status JSON for `info["mcp"]`.
    pub fn status_json(&self, server_id: &str, server_url: &str, oauth_cfg: Option<&OAuthConfig>, now: u64) -> Value {
        let Some(st) = self.status(server_id, server_url, oauth_cfg, now) else {
            return Value::Null;
        };
        let exp_text = if st.state == "connected" { format_expires_in(st.expires_at, now) } else { String::new() };
        json!({
            "enabled": true,
            "state": st.state,
            "attempt_id": st.attempt_id,
            "auth_url": st.auth_url,
            "error": st.error,
            "error_code": st.error_code,
            "expires_at": st.expires_at,
            "expires_in_text": exp_text,
            "scopes": st.scopes,
            "issuer": st.issuer,
            "discovered": st.discovered,
        })
    }

    async fn http_get_json(&self, url: &str) -> Result<Value, String> {
        if !safe_oauth_url(url) {
            return Err("unsafe OAuth metadata URL".into());
        }
        let req = gnet::Req {
            method: "GET",
            url: url.to_string(),
            headers: vec!["Accept: application/json".into()],
            body: None,
            secs: 15,
        };
        let resp = gnet::send_in(&self.home, "mcp-oauth", req).await;
        if !resp.ok() {
            return Err(format!("HTTP {}", resp.code));
        }
        serde_json::from_slice(&resp.body).map_err(|_| "invalid JSON metadata".to_string())
    }

    /// Discover OAuth 2.0 Protected Resource Metadata (RFC 9728) and Authorization Server Metadata (RFC 8414).
    pub async fn discover(
        &self,
        server_id: &str,
        mcp_url: &str,
        www_authenticate: Option<&str>,
        oauth_cfg: Option<&OAuthConfig>,
    ) -> Result<DiscoveredMeta, String> {
        if url_origin(mcp_url).is_none() {
            return Err(friendly_error("discovery_failed", ""));
        }
        let www = www_authenticate.and_then(parse_www_authenticate);
        let resource_default = canonical_resource(mcp_url);
        let mut resource = resource_default.clone();
        let mut as_issuers: Vec<String> = Vec::new();
        let mut prm_scopes: Vec<String> = Vec::new();

        if let Some(cfg) = oauth_cfg {
            if !cfg.authorization_server.trim().is_empty() && safe_oauth_url(&cfg.authorization_server) {
                as_issuers.push(cfg.authorization_server.trim().to_string());
            }
        }

        // 1. RFC 9728 Protected Resource Metadata
        if as_issuers.is_empty() {
            for cand in prm_candidates(mcp_url, www.as_ref().map(|w| w.resource_metadata.as_str())) {
                if let Ok(prm) = self.http_get_json(&cand).await {
                    if let Some(r) = prm.get("resource").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                        if !resource_matches(r, mcp_url) {
                            continue;
                        }
                        resource = r.to_string();
                    }
                    if let Some(arr) = prm.get("authorization_servers").and_then(Value::as_array) {
                        for item in arr {
                            if let Some(s) = item.as_str().filter(|s| safe_oauth_url(s)) {
                                as_issuers.push(s.to_string());
                            }
                        }
                    }
                    if let Some(arr) = prm.get("scopes_supported").and_then(Value::as_array) {
                        prm_scopes = arr.iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
                    }
                    if !as_issuers.is_empty() {
                        break;
                    }
                }
            }
        }

        // Fallback to MCP server's own origin when no PRM is served
        if as_issuers.is_empty() {
            as_issuers.push(mcp_url.to_string());
        }

        // 2. RFC 8414 Authorization Server Metadata (with OpenID Connect fallback)
        for issuer_url in &as_issuers {
            for cand in as_meta_candidates(issuer_url) {
                let Ok(asm) = self.http_get_json(&cand).await else { continue };
                let auth_ep = asm.get("authorization_endpoint").and_then(Value::as_str).unwrap_or("").trim().to_string();
                let tok_ep = asm.get("token_endpoint").and_then(Value::as_str).unwrap_or("").trim().to_string();
                if !safe_oauth_url(&auth_ep) || !safe_oauth_url(&tok_ep) {
                    continue;
                }
                let reg_ep = asm.get("registration_endpoint").and_then(Value::as_str).unwrap_or("").trim().to_string();
                let rev_ep = asm.get("revocation_endpoint").and_then(Value::as_str).unwrap_or("").trim().to_string();
                let issuer = asm.get("issuer").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(issuer_url).to_string();
                if let Some(returned_iss) = asm.get("issuer").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    if !issuer_matches(returned_iss, issuer_url) {
                        continue;
                    }
                }
                let methods: Vec<String> = asm
                    .get("code_challenge_methods_supported")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                let pkce_s256_supported = methods.is_empty() || methods.iter().any(|m| m.eq_ignore_ascii_case("S256"));
                if !pkce_s256_supported {
                    return Err("Authorization server does not support PKCE S256.".into());
                }
                let mut scopes: Vec<String> = if let Some(w) = &www {
                    if !w.scope.is_empty() {
                        w.scope.split_whitespace().map(str::to_string).collect()
                    } else {
                        prm_scopes.clone()
                    }
                } else {
                    prm_scopes.clone()
                };
                if scopes.is_empty() {
                    if let Some(arr) = asm.get("scopes_supported").and_then(Value::as_array) {
                        scopes = arr.iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
                    }
                }
                let meta = DiscoveredMeta {
                    resource,
                    issuer,
                    authorization_endpoint: auth_ep,
                    token_endpoint: tok_ep,
                    registration_endpoint: if safe_oauth_url(&reg_ep) { reg_ep } else { String::new() },
                    revocation_endpoint: if safe_oauth_url(&rev_ep) { rev_ep } else { String::new() },
                    scopes_supported: scopes,
                    pkce_s256_supported: true,
                };
                self.discovered.lock().unwrap().insert(server_id.to_string(), meta.clone());
                self.notify_change(server_id);
                return Ok(meta);
            }
        }

        Err(friendly_error("discovery_failed", ""))
    }

    /// RFC 7591 Dynamic Client Registration (returns `(client_id, client_secret)`).
    async fn register_client(&self, registration_endpoint: &str, redirect_uri: &str) -> Result<(String, String), String> {
        if !safe_oauth_url(registration_endpoint) {
            return Err(friendly_error("dcr_failed", ""));
        }
        let body = json!({
            "client_name": "Backplane",
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        });
        let req = gnet::Req {
            method: "POST",
            url: registration_endpoint.to_string(),
            headers: vec![
                "Content-Type: application/json".into(),
                "Accept: application/json".into(),
            ],
            body: Some(body.to_string().into_bytes()),
            secs: 20,
        };
        let resp = gnet::send_in(&self.home, "mcp-oauth", req).await;
        if !resp.ok() {
            return Err(friendly_error("dcr_failed", ""));
        }
        let v: Value = serde_json::from_slice(&resp.body).map_err(|_| friendly_error("dcr_failed", ""))?;
        let cid = v.get("client_id").and_then(Value::as_str).unwrap_or("").trim().to_string();
        if cid.is_empty() {
            return Err(friendly_error("dcr_failed", ""));
        }
        let csec = v.get("client_secret").and_then(Value::as_str).unwrap_or("").trim().to_string();
        Ok((cid, csec))
    }

    /// Hub's own HTTP/HTTPS origin for hub-proxied callbacks (prefers tailnet HTTPS when available).
    pub async fn own_hub_origin(&self) -> String {
        if let Some(h) = self.here_override.lock().unwrap().clone() {
            return h.trim_end_matches('/').to_string();
        }
        if self.hub.tailnet() {
            let st = crate::net::tailnet::status_json().await;
            let dns = crate::net::tailnet::dns_name(&st);
            if !dns.is_empty() {
                return format!("https://{dns}");
            }
        }
        let port = self.hub.cfg.listen.rsplit(':').next().unwrap_or("3790");
        format!("http://127.0.0.1:{port}")
    }

    /// Start an OAuth 2.0 authorization flow for `server_id`:
    /// 1. Discover metadata (RFC 9728 -> RFC 8414) if not cached.
    /// 2. Choose redirect_uri (ephemeral loopback listener for local desktop, or hub-proxied `/oauth/mcp/callback` for Web/mobile).
    /// 3. Obtain client_id (static override -> existing DCR -> RFC 7591 DCR).
    /// 4. Generate PKCE S256 verifier/challenge + CSPRNG state.
    /// 5. Store attempt, notify clients ("pending"), and return `(attempt_id, auth_url)`.
    pub async fn start_auth(
        self: &Arc<Self>,
        server_id: &str,
        server_title: &str,
        mcp_url: &str,
        oauth_cfg: Option<&OAuthConfig>,
        mode: CallbackMode,
    ) -> Result<(String, String), String> {
        if crate::copy::on() {
            return Err("A hub on a copied log (BACKPLANE_COPY=1) cannot sign in to external servers.".into());
        }
        if url_origin(mcp_url).is_none() {
            return Err("This server's URL is not a valid HTTP(S) origin for OAuth 2.0.".into());
        }
        let start_cancel = self.cancel_generation(server_id);
        self.errors.lock().unwrap().remove(server_id);

        // 1. Metadata discovery
        let challenge = self.challenges.lock().unwrap().get(server_id).cloned();
        let meta = match self.cached_meta(server_id).filter(|m| origin_matches(&m.resource, mcp_url)) {
            Some(m) => m,
            None => self.discover(server_id, mcp_url, challenge.as_deref(), oauth_cfg).await.map_err(|e| {
                self.record_error(server_id, "discovery_failed", &e);
                e
            })?,
        };

        // 2. Redirect URI + optional loopback listener
        let (redirect_uri, listener, mobile_scheme) = match mode {
            CallbackMode::Loopback => {
                let l = TcpListener::bind("127.0.0.1:0").await.map_err(|e| format!("Could not start local callback listener: {e}"))?;
                let port = l.local_addr().map_err(|e| e.to_string())?.port();
                (format!("http://127.0.0.1:{port}/callback"), Some(l), String::new())
            }
            CallbackMode::Hub { origin } => {
                let base = if origin.trim().is_empty() { self.own_hub_origin().await } else { origin.trim_end_matches('/').to_string() };
                (format!("{base}{CALLBACK_PATH}"), None, String::new())
            }
            CallbackMode::Mobile { origin, scheme } => {
                let clean_scheme = scheme.trim().to_string();
                if !valid_mobile_scheme(&clean_scheme) {
                    return Err("Invalid mobile callback URL scheme.".into());
                }
                let base = if origin.trim().is_empty() { self.own_hub_origin().await } else { origin.trim_end_matches('/').to_string() };
                (format!("{base}{CALLBACK_PATH}"), None, clean_scheme)
            }
        };

        // 3. Client registration (static override -> reusable DCR for same redirect_uri/issuer -> fresh RFC 7591 DCR)
        let (client_id, client_secret, dcr) = if let Some(cfg) = oauth_cfg.filter(|c| !c.client_id.trim().is_empty()) {
            let sec = if cfg.client_secret.trim().is_empty() {
                String::new()
            } else {
                vault::person_get(cfg.client_secret.trim()).unwrap_or_default()
            };
            (cfg.client_id.trim().to_string(), sec, false)
        } else if let Some(prev) = load_stored(server_id).filter(|s| {
            origin_matches(&s.resource, mcp_url)
                && s.dcr
                && !s.client_id.is_empty()
                && !s.registered_redirect_uri.is_empty()
                && s.registered_redirect_uri == redirect_uri
                && issuer_matches(&s.issuer, &meta.issuer)
        }) {
            (prev.client_id, prev.client_secret, true)
        } else if !meta.registration_endpoint.is_empty() {
            let (cid, csec) = self.register_client(&meta.registration_endpoint, &redirect_uri).await.map_err(|e| {
                self.record_error(server_id, "dcr_failed", &e);
                e
            })?;
            (cid, csec, true)
        } else {
            let msg = friendly_error("dcr_failed", "");
            self.record_error(server_id, "dcr_failed", &msg);
            return Err(msg);
        };

        // 4. PKCE S256 + CSPRNG state
        let verifier = goauth::nonce(48)?;
        let challenge = goauth::challenge(&verifier);
        let nonce = goauth::nonce(24)?;
        let here = self.here_override.lock().unwrap().clone().unwrap_or_default();
        let state = goauth::state(&nonce, &here);
        let scopes = oauth_cfg
            .filter(|c| !c.scopes.is_empty())
            .map(|c| c.scopes.clone())
            .unwrap_or_else(|| meta.scopes_supported.clone());

        let auth_url = build_auth_url(
            &meta.authorization_endpoint,
            &client_id,
            &redirect_uri,
            &challenge,
            &state,
            &meta.resource,
            &scopes,
        );
        let attempt_id = format!("mo_{}", goauth::nonce(8)?.replace(['-', '_'], "x"));
        let attempt = Attempt {
            id: attempt_id.clone(),
            server_id: server_id.to_string(),
            server_title: server_title.to_string(),
            verifier,
            state: state.clone(),
            redirect_uri,
            auth_url: auth_url.clone(),
            meta,
            client_id,
            client_secret,
            dcr,
            scopes,
            mobile_scheme,
            started_at: Self::now_s(),
            cancel_epoch: start_cancel,
            cancelled: false,
        };
        if self.cancel_generation(server_id) != start_cancel {
            return Err("Server configuration changed while starting sign-in. Try again.".into());
        }
        self.attempts.lock().unwrap().insert(server_id.to_string(), attempt);
        self.notify_change(server_id);

        // 5. Serve the loopback listener until this sign-in attempt ends
        if let Some(l) = listener {
            let mgr = self.clone();
            let aid = attempt_id.clone();
            let sid = server_id.to_string();
            tokio::spawn(async move {
                mgr.serve_loopback(l, &sid, &aid).await;
            });
        }

        Ok((attempt_id, auth_url))
    }

    async fn serve_loopback(self: Arc<Self>, listener: TcpListener, server_id: &str, attempt_id: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(ATTEMPT_TTL_S);
        // A speculative browser connection can sit empty. Read in parallel, consume the attempt serially.
        let mut readers = tokio::task::JoinSet::<Option<(tokio::net::TcpStream, String)>>::new();
        loop {
            // Stop if attempt was cancelled or replaced
            let still_active = self
                .attempts
                .lock()
                .unwrap()
                .get(server_id)
                .map_or(false, |a| a.id == attempt_id && !a.cancelled);
            if !still_active {
                break;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                // Expire only this link. The card can start a fresh sign-in,
                // and a newer attempt must not be cancelled by an old listener.
                let mut attempts = self.attempts.lock().unwrap();
                if attempts.get(server_id).is_some_and(|a| a.id == attempt_id) {
                    attempts.remove(server_id);
                }
                break;
            }
            let (mut stream, first_line) = tokio::select! {
                done = readers.join_next(), if !readers.is_empty() => {
                    let Some(Ok(Some(request))) = done else { continue };
                    request
                }
                incoming = listener.accept(), if readers.len() < 8 => {
                    if let Ok((mut stream, _)) = incoming {
                        readers.spawn(async move {
                            let line = callback_line(&mut stream).await?;
                            Some((stream, line))
                        });
                    }
                    continue;
                }
                _ = tokio::time::sleep(remaining.min(Duration::from_secs(2))) => continue,
            };
            let mut parts = first_line.split_whitespace();
            let method = parts.next().unwrap_or("");
            let target = parts.next().unwrap_or("");
            if method != "GET" || !target.starts_with("/callback") {
                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                continue;
            }
            let reply = self.handle_callback_query(goauth::query(target)).await;
            let resp = format!(
                "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n",
                reply.status,
                reply.ctype,
                reply.body.len(),
                reply.extra
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.write_all(&reply.body).await;
            let _ = stream.shutdown().await;
            // Only a matching callback consumes the attempt. Recheck it at the top of the loop.
        }
    }

    /// Cancel an in-flight OAuth attempt and immediately wake any `wait_for_auth` callers.
    pub fn cancel(&self, server_id: &str) {
        {
            let mut ep = self.cancel_epoch.lock().unwrap();
            *ep.entry(server_id.to_string()).or_insert(0) += 1;
        }
        if let Some(mut a) = self.attempts.lock().unwrap().remove(server_id) {
            a.cancelled = true;
        }
        self.notify_change(server_id);
    }

    pub fn record_error(&self, server_id: &str, code: &str, msg: &str) {
        self.errors.lock().unwrap().insert(server_id.to_string(), (code.to_string(), msg.to_string()));
        self.notify_change(server_id);
    }

    pub fn has_state(&self, state: &str) -> bool {
        self.attempts.lock().unwrap().values().any(|a| !a.cancelled && ct_eq(&a.state, state))
    }

    /// Complete an OAuth callback from query string (`code=...&state=...` or `error=...&state=...`).
    pub async fn complete_callback(&self, query: &str) -> Result<(String, String, String), (String, String, String)> {
        let state = goauth::param(query, "state");
        let code = goauth::param(query, "code");
        let err = goauth::param(query, "error");
        let err_desc = goauth::param(query, "error_description");

        let now = Self::now_s();
        // Match attempt by constant-time state comparison
        let attempt = {
            let mut map = self.attempts.lock().unwrap();
            let matched_key = map
                .iter()
                .find(|(_, a)| !a.cancelled && ct_eq(&a.state, &state))
                .map(|(k, _)| k.clone());
            match matched_key {
                Some(k) => map.remove(&k),
                None => None,
            }
        };

        let Some(attempt) = attempt else {
            // Reject bogus/stale state with 400 without destroying any legitimate in-flight attempt (CSRF/DoS protection).
            return Err((String::new(), String::new(), friendly_error("state_mismatch", "")));
        };
        let start_cancel = attempt.cancel_epoch;

        // RFC 9207: if callback includes `iss`, validate it matches the discovered authorization server issuer
        let cb_iss = goauth::param(query, "iss");
        if !cb_iss.is_empty() && !issuer_matches(&cb_iss, &attempt.meta.issuer) {
            let msg = friendly_error("state_mismatch", "Authorization server issuer mismatch.");
            self.record_error(&attempt.server_id, "issuer_mismatch", &msg);
            return Err((attempt.server_id, attempt.mobile_scheme, msg));
        }

        if now.saturating_sub(attempt.started_at) >= ATTEMPT_TTL_S {
            let msg = friendly_error("expired_attempt", "");
            self.record_error(&attempt.server_id, "expired_attempt", &msg);
            return Err((attempt.server_id, attempt.mobile_scheme, msg));
        }

        if !err.is_empty() {
            let msg = friendly_error(&err, &err_desc);
            self.record_error(&attempt.server_id, &err, &msg);
            return Err((attempt.server_id, attempt.mobile_scheme, msg));
        }

        if code.is_empty() {
            let msg = friendly_error("missing_code", "Authorization server did not return a code.");
            self.record_error(&attempt.server_id, "missing_code", &msg);
            return Err((attempt.server_id, attempt.mobile_scheme, msg));
        }

        // Exchange authorization code for tokens (with PKCE verifier + RFC 8707 resource)
        let body = code_exchange_body(
            &attempt.client_id,
            &attempt.client_secret,
            &code,
            &attempt.verifier,
            &attempt.redirect_uri,
            &attempt.meta.resource,
        );
        let req = gnet::Req::form(attempt.meta.token_endpoint.clone(), body);
        let resp = gnet::send_in(&self.home, "mcp-oauth", req).await;
        if !resp.ok() {
            let (ec, ed) = match parse_token_response(&resp.text(), now) {
                Err((c, d)) => (c, d),
                Ok(_) => (format!("http_{}", resp.code), String::new()),
            };
            let msg = friendly_error(&ec, &ed);
            self.record_error(&attempt.server_id, &ec, &msg);
            return Err((attempt.server_id, attempt.mobile_scheme, msg));
        }

        let (access_token, refresh_token, token_type, expires_at, granted_scopes) = match parse_token_response(&resp.text(), now) {
            Ok(t) => t,
            Err((ec, ed)) => {
                let msg = friendly_error(&ec, &ed);
                self.record_error(&attempt.server_id, &ec, &msg);
                return Err((attempt.server_id, attempt.mobile_scheme, msg));
            }
        };

        let stored = StoredOAuth {
            access_token,
            refresh_token,
            token_type,
            expires_at,
            scopes: if granted_scopes.is_empty() { attempt.scopes.clone() } else { granted_scopes },
            resource: attempt.meta.resource.clone(),
            issuer: attempt.meta.issuer.clone(),
            authorization_endpoint: attempt.meta.authorization_endpoint.clone(),
            token_endpoint: attempt.meta.token_endpoint.clone(),
            registration_endpoint: attempt.meta.registration_endpoint.clone(),
            revocation_endpoint: attempt.meta.revocation_endpoint.clone(),
            client_id: attempt.client_id.clone(),
            client_secret: attempt.client_secret.clone(),
            dcr: attempt.dcr,
            registered_redirect_uri: attempt.redirect_uri.clone(),
            updated_at: now,
        };
        if self.cancel_generation(&attempt.server_id) != start_cancel {
            return Err((attempt.server_id, attempt.mobile_scheme, "Sign-in was cancelled.".into()));
        }
        if let Err(e) = save_stored(&attempt.server_id, &stored) {
            let msg = format!("Could not store OAuth tokens in vault: {e}");
            self.record_error(&attempt.server_id, "vault_error", &msg);
            return Err((attempt.server_id, attempt.mobile_scheme, msg));
        }

        self.challenges.lock().unwrap().remove(&attempt.server_id);
        self.errors.lock().unwrap().remove(&attempt.server_id);
        self.notify_change(&attempt.server_id);
        Ok((attempt.server_id, attempt.server_title, attempt.mobile_scheme))
    }

    /// Handle an HTTP callback query and render either a mobile deep-link 302 or a safe HTML completion page.
    pub async fn handle_callback_query(&self, query: &str) -> HttpReply {
        match self.complete_callback(query).await {
            Ok((sid, title, scheme)) => {
                if !scheme.is_empty() && valid_mobile_scheme(&scheme) {
                    let loc = format!("{scheme}://mcp-oauth/callback?server={}&status=ok", goauth::enc(&sid));
                    return HttpReply {
                        status: "302 Found",
                        ctype: "text/plain".into(),
                        extra: format!("Location: {loc}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n"),
                        body: b"Returning to Backplane...".to_vec(),
                    };
                }
                callback_html("200 OK", true, &format!("Connected to {title}"), "You can close this tab and return to Backplane.")
            }
            Err((sid, scheme, msg)) => {
                if !scheme.is_empty() && valid_mobile_scheme(&scheme) {
                    let loc = format!("{scheme}://mcp-oauth/callback?server={}&status=error&error={}", goauth::enc(&sid), goauth::enc(&msg));
                    return HttpReply {
                        status: "302 Found",
                        ctype: "text/plain".into(),
                        extra: format!("Location: {loc}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n"),
                        body: b"Returning to Backplane...".to_vec(),
                    };
                }
                callback_html("400 Bad Request", false, "Sign-in did not complete", &msg)
            }
        }
    }

    /// Return a fresh Bearer access token for `server_id` ONLY when the stored token's `resource` origin matches `expected_url`.
    /// Fails closed (`Ok(None)`) if `stored.resource` or `expected_url` is missing/unparseable or their origins differ — never attaches or refreshes across origins.
    /// Returns `Ok(None)` if this server has no matching stored OAuth credentials.
    pub async fn ensure_fresh_token(&self, server_id: &str, expected_url: &str, force_refresh: bool) -> Result<Option<String>, TokenError> {
        if self.needs_sign_in(server_id) {
            return Ok(None);
        }
        let now = Self::now_s();
        let Some(stored) = load_stored(server_id) else {
            return Ok(None);
        };
        if !origin_matches(&stored.resource, expected_url) {
            return Ok(None);
        }
        let needs_refresh = force_refresh
            || stored.access_token.is_empty()
            || (stored.expires_at > 0 && now.saturating_add(ON_DEMAND_REFRESH_S) >= stored.expires_at);
        if !needs_refresh {
            return Ok(Some(stored.access_token));
        }

        if stored.refresh_token.is_empty() || stored.token_endpoint.is_empty() {
            let msg = friendly_error("invalid_grant", "");
            self.record_error(server_id, "invalid_grant", &msg);
            return Err(TokenError::AuthRequired(msg));
        }

        // Single-flight lock: only one concurrent refresh per server
        let lock = self.refresh_lock(server_id);
        let _guard = lock.lock().await;

        // Re-check vault & origin after acquiring lock — capture cancel_epoch before reading stored tokens!
        let start_cancel = self.cancel_generation(server_id);
        let now = Self::now_s();
        let Some(current) = load_stored(server_id) else {
            return Err(TokenError::AuthRequired(friendly_error("invalid_grant", "")));
        };
        if !origin_matches(&current.resource, expected_url) {
            return Ok(None);
        }
        if !force_refresh && !current.access_token.is_empty() && (current.expires_at == 0 || now.saturating_add(ON_DEMAND_REFRESH_S) < current.expires_at) {
            return Ok(Some(current.access_token));
        }
        if force_refresh && !current.access_token.is_empty() && current.access_token != stored.access_token {
            return Ok(Some(current.access_token));
        }

        let body = refresh_token_body(&current.client_id, &current.client_secret, &current.refresh_token, &current.resource);
        let req = gnet::Req::form(current.token_endpoint.clone(), body);
        let resp = gnet::send_in(&self.home, "mcp-oauth", req).await;
        if self.cancel_generation(server_id) != start_cancel {
            return Ok(None);
        }
        if !resp.ok() {
            let text = resp.text();
            if goauth::dead_grant(&resp.code, &text) {
                let mut dead = current.clone();
                dead.access_token.clear();
                dead.refresh_token.clear();
                dead.expires_at = 0;
                let _ = save_stored(server_id, &dead);
                let msg = friendly_error("invalid_grant", "");
                self.record_error(server_id, "invalid_grant", &msg);
                return Err(TokenError::AuthRequired(msg));
            }
            return Err(TokenError::Transient(format!("Token refresh failed (HTTP {})", resp.code)));
        }

        match parse_token_response(&resp.text(), now) {
            Ok((access_token, new_refresh, token_type, expires_at, scopes)) => {
                if self.cancel_generation(server_id) != start_cancel {
                    return Ok(None);
                }
                let mut updated = current;
                updated.access_token = access_token.clone();
                // Rotate refresh token when AS issues a new one; preserve existing when omitted
                if !new_refresh.is_empty() {
                    updated.refresh_token = new_refresh;
                }
                if !token_type.is_empty() {
                    updated.token_type = token_type;
                }
                updated.expires_at = expires_at;
                if !scopes.is_empty() {
                    updated.scopes = scopes;
                }
                updated.updated_at = now;
                let _ = save_stored(server_id, &updated);
                self.challenges.lock().unwrap().remove(server_id);
                self.errors.lock().unwrap().remove(server_id);
                self.notify_change(server_id);
                Ok(Some(access_token))
            }
            Err((ec, ed)) => {
                let msg = friendly_error(&ec, &ed);
                if ec == "invalid_grant" || ec == "invalid_client" || ec == "unauthorized_client" {
                    self.record_error(server_id, &ec, &msg);
                    Err(TokenError::AuthRequired(msg))
                } else {
                    Err(TokenError::Transient(msg))
                }
            }
        }
    }

    /// Proactive background refresh pass: refresh any server with a refresh_token expiring within `PROACTIVE_REFRESH_S`
    /// whose stored `resource` origin still matches the server's current URL.
    pub async fn proactive_refresh_all(&self, servers: &[(String, String)]) {
        let now = Self::now_s();
        for (id, url) in servers {
            let Some(s) = load_stored(id) else { continue };
            if !origin_matches(&s.resource, url) {
                continue;
            }
            if !s.refresh_token.is_empty() && s.expires_at > 0 && now.saturating_add(PROACTIVE_REFRESH_S) >= s.expires_at {
                let _ = self.ensure_fresh_token(id, url, false).await;
            }
        }
    }

    /// Best-effort RFC 7009 token revocation for previously stored OAuth tokens.
    pub async fn revoke_stored(&self, s: &StoredOAuth) {
        if crate::copy::on() || s.revocation_endpoint.is_empty() || !safe_oauth_url(&s.revocation_endpoint) {
            return;
        }
        for (tok, hint) in [(&s.refresh_token, "refresh_token"), (&s.access_token, "access_token")] {
            if tok.is_empty() {
                continue;
            }
            let mut ps = vec![goauth::pair("token", tok), goauth::pair("token_type_hint", hint)];
            if !s.client_id.is_empty() {
                ps.push(goauth::pair("client_id", &s.client_id));
            }
            if !s.client_secret.is_empty() {
                ps.push(goauth::pair("client_secret", &s.client_secret));
            }
            let req = gnet::Req {
                method: "POST",
                url: s.revocation_endpoint.clone(),
                headers: vec!["Content-Type: application/x-www-form-urlencoded".into()],
                body: Some(ps.join("&").into_bytes()),
                secs: 10,
            };
            let _ = gnet::send_in(&self.home, "mcp-oauth", req).await;
        }
    }

    /// Synchronously delete vaulted tokens and clear ALL in-memory OAuth state (attempts, discovered metadata, challenges, errors)
    /// for a server that was removed or whose URL/transport changed. Returns `(had_any_state, stored_for_revocation)`.
    /// Call `notify_cleared` + `revoke_stored` after releasing any caller locks.
    pub fn clear_local(&self, server_id: &str) -> (bool, Option<StoredOAuth>) {
        // Always bump cancel_epoch unconditionally so any in-flight start_auth / callback / refresh aborts.
        {
            let mut ep = self.cancel_epoch.lock().unwrap();
            *ep.entry(server_id.to_string()).or_insert(0) += 1;
        }
        let stored = load_stored(server_id);
        delete_stored(server_id);
        let had_attempt = self.attempts.lock().unwrap().remove(server_id).is_some();
        let had_disc = self.discovered.lock().unwrap().remove(server_id).is_some();
        let had_chal = self.challenges.lock().unwrap().remove(server_id).is_some();
        let had_err = self.errors.lock().unwrap().remove(server_id).is_some();
        let had_any = stored.is_some() || had_attempt || had_disc || had_chal || had_err;
        if had_any {
            if let Some(w) = self.waiters.lock().unwrap().get(server_id).cloned() {
                w.notify_waiters();
            }
        }
        (had_any, stored)
    }

    /// Notify observers after `clear_local` (called outside caller locks).
    pub fn notify_cleared(&self, server_id: &str) {
        self.notify_change(server_id);
    }

    /// Disconnect and revoke OAuth tokens (best-effort RFC 7009 revocation), then wipe vault storage.
    /// Preserves discovered metadata for the same server so Settings continues showing "Sign in required".
    pub async fn disconnect(&self, server_id: &str) {
        self.cancel(server_id);
        self.errors.lock().unwrap().remove(server_id);
        let stored = load_stored(server_id);
        delete_stored(server_id);
        self.challenges.lock().unwrap().remove(server_id);
        if let Some(s) = stored {
            self.revoke_stored(&s).await;
        }
        self.notify_change(server_id);
    }

    /// Wait until `server_id` becomes connected for `expected_url` (returns its fresh access token), or is cancelled or fails.
    #[cfg(test)]
    pub fn wait_for_auth<'a>(&'a self, server_id: &'a str, expected_url: &'a str) -> impl std::future::Future<Output = Result<String, String>> + 'a {
        let start_cancel = self.cancel_generation(server_id);
        self.wait_since(server_id, expected_url, start_cancel)
    }

    fn cancel_generation(&self, server_id: &str) -> u64 {
        self.cancel_epoch.lock().unwrap().get(server_id).copied().unwrap_or(0)
    }

    pub(super) async fn wait_since(&self, server_id: &str, expected_url: &str, start_cancel: u64) -> Result<String, String> {
        let notify = self.waiter(server_id);
        loop {
            let notified = notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let cur_cancel = self.cancel_generation(server_id);
            if cur_cancel != start_cancel {
                return Err("Sign-in cancelled.".into());
            }
            if let Ok(Some(tok)) = self.ensure_fresh_token(server_id, expected_url, false).await {
                return Ok(tok);
            }
            if let Some((code, msg)) = self.errors.lock().unwrap().get(server_id).cloned() {
                if code != "expired_attempt" && self.attempts.lock().unwrap().get(server_id).is_none() {
                    return Err(msg);
                }
            }
            // Recheck credentials changed by another process too. Only the OAuth link expires.
            let _ = tokio::time::timeout(Duration::from_secs(2), notified).await;
        }
    }
}

fn callback_html(status: &'static str, ok: bool, heading: &str, detail: &str) -> HttpReply {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let color = if ok { "#16a34a" } else { "#dc2626" };
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Backplane · MCP Sign-In</title>\
        <body style=\"font:15px/1.5 system-ui,-apple-system,sans-serif;margin:0;padding:48px 24px;background:#0f1115;color:#e5e7eb;display:flex;justify-content:center\">\
        <div style=\"max-width:460px;width:100%;border:1px solid #262b36;background:#161a22;padding:24px\">\
        <div style=\"font-size:12px;text-transform:uppercase;letter-spacing:.08em;color:{color};font-weight:600;margin-bottom:8px\">Backplane MCP OAuth</div>\
        <h1 style=\"margin:0 0 8px;font-size:18px;font-weight:600\">{}</h1>\
        <p style=\"margin:0;color:#9ca3af;font-size:14px\">{}</p>\
        </div></body>",
        esc(heading),
        esc(detail)
    );
    HttpReply {
        status,
        ctype: "text/html; charset=utf-8".into(),
        extra: "Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n".into(),
        body: body.into_bytes(),
    }
}

/// Hub HTTP route `/oauth/mcp/callback` for Web, remote desktop, tailnet hop, and mobile (iOS/Android) clients.
pub struct CallbackRoute(pub Weak<OAuthManager>);

impl HttpHandler for CallbackRoute {
    fn routes(&self) -> &'static [&'static str] {
        &[CALLBACK_PATH]
    }
    fn own_auth(&self) -> bool {
        true
    }
    fn call<'a>(&'a self, _hub: &'a Arc<Hub>, req: &'a HttpReq) -> Fut<'a, HttpReply> {
        Box::pin(async move {
            // Validate plain GET document navigation (no cross-origin XHR/fetch)
            let h = |k: &str| req.header(k).to_lowercase();
            let doc = (h("sec-fetch-mode") == "navigate" && h("sec-fetch-dest") == "document")
                || (h("sec-fetch-mode").is_empty() && h("sec-fetch-dest").is_empty() && h("sec-fetch-site").is_empty());
            if req.method != "GET" || !h("origin").is_empty() || !doc {
                return HttpReply::text("403 Forbidden", "not an OAuth callback navigation");
            }
            let Some(mgr) = self.0.upgrade() else {
                return callback_html("503 Service Unavailable", false, "MCP OAuth unavailable", "Backplane MCP service is not running.");
            };
            let q = goauth::query(&req.target).to_string();
            let state = goauth::param(&q, "state");
            // Tailnet hop: if state names another tailnet hub and isn't ours, redirect once
            if !mgr.has_state(&state) && goauth::param(&q, "hop") != "1" {
                let home = goauth::state_home(&state);
                if goauth::hop_ok(&home) && q.bytes().all(|x| (33..=126).contains(&x) && x != b'#') {
                    let to = format!("{home}{CALLBACK_PATH}?{q}&hop=1");
                    return HttpReply {
                        status: "302 Found",
                        ctype: "text/plain".into(),
                        extra: format!("Location: {to}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n"),
                        body: b"Forwarding to the hub that started this sign-in".to_vec(),
                    };
                }
            }
            mgr.handle_callback_query(&q).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn the_callback_waits_for_the_whole_request_line() {
        let (mut tx, mut rx) = tokio::io::duplex(4);
        let line = "GET /callback?example=ok HTTP/1.1\r\n";
        let (sent, got) = tokio::join!(tx.write_all(line.as_bytes()), callback_line(&mut rx));
        sent.unwrap();
        assert_eq!(got.as_deref(), Some(line));
        drop(tx);
        assert_eq!(callback_line(&mut rx).await, None);
    }

    #[tokio::test(start_paused = true)]
    async fn the_callback_drains_split_headers_through_the_blank_line() {
        let (mut tx, mut rx) = tokio::io::duplex(128);
        let line = "GET /callback HTTP/1.1\r\n";
        tx.write_all(line.as_bytes()).await.unwrap();
        let read = callback_line(&mut rx);
        tokio::pin!(read);
        assert!(tokio::time::timeout(Duration::from_millis(50), &mut read).await.is_err());
        tx.write_all(b"Host: localhost\r\n\r\n").await.unwrap();
        assert_eq!(tokio::time::timeout(Duration::from_millis(50), read).await.unwrap().as_deref(), Some(line));
    }

    #[test]
    fn url_safety_and_discovery_candidates() {
        assert!(safe_oauth_url("https://mcp.nordicsemi.com/mcp"));
        assert!(safe_oauth_url("http://127.0.0.1:8080/oauth"));
        assert!(safe_oauth_url("http://localhost:8080/oauth"));
        assert!(!safe_oauth_url("http://evil.example.com/oauth"));
        assert!(!safe_oauth_url("http://169.254.169.254/latest/meta-data"));
        assert!(!safe_oauth_url("javascript:alert(1)"));
        assert!(!safe_oauth_url("https://user@evil.com/mcp"));

        let prms = prm_candidates("https://mcp.example.com/v1/mcp", Some("https://mcp.example.com/custom-prm"));
        assert_eq!(prms, vec![
            "https://mcp.example.com/custom-prm",
            "https://mcp.example.com/.well-known/oauth-protected-resource/v1/mcp",
            "https://mcp.example.com/.well-known/oauth-protected-resource",
        ]);
        let asms = as_meta_candidates("https://auth.example.com/tenant1");
        assert_eq!(asms[0], "https://auth.example.com/.well-known/oauth-authorization-server/tenant1");
        assert!(asms.contains(&"https://auth.example.com/.well-known/oauth-authorization-server".to_string()));
    }

    #[test]
    fn auth_url_includes_pkce_s256_state_and_resource() {
        let u = build_auth_url(
            "https://auth.example.com/authorize",
            "cid-1",
            "http://127.0.0.1:43210/callback",
            "CHAL",
            "ST123",
            "https://mcp.example.com/mcp",
            &["mcp:read".into(), "mcp:write".into()],
        );
        for needle in [
            "response_type=code",
            "client_id=cid-1",
            "code_challenge=CHAL",
            "code_challenge_method=S256",
            "state=ST123",
            "resource=https%3A%2F%2Fmcp.example.com%2Fmcp",
            "scope=mcp%3Aread%20mcp%3Awrite",
        ] {
            assert!(u.contains(needle), "missing {needle} in {u}");
        }
    }

    #[test]
    fn url_origin_parsing_and_matching_fail_closed() {
        assert!(origin_matches("https://mcp.example.com/mcp", "https://MCP.EXAMPLE.COM:443/v2/mcp?a=1#frag"));
        assert!(origin_matches("http://127.0.0.1:80/mcp", "http://127.0.0.1/sse"));
        assert!(origin_matches("https://[0:0:0:0:0:0:0:1]:443/a", "https://[::1]/b"));
        // Scheme, host, port mismatches must fail
        assert!(!origin_matches("https://mcp.example.com/mcp", "http://mcp.example.com/mcp"));
        assert!(!origin_matches("https://mcp.example.com/mcp", "https://mcp.example.com:8443/mcp"));
        assert!(!origin_matches("https://mcp.example.com/mcp", "https://evil.example.com/mcp"));
        assert!(!origin_matches("https://mcp.example.com/mcp", "https://mcp.example.com.evil.com/mcp"));
        assert!(!origin_matches("http://127.0.0.1:8080/mcp", "http://127.0.0.1:8081/mcp"));
        // Missing / malformed / tricky authority forms must fail closed
        for bad in [
            "",
            "   ",
            "ftp://mcp.example.com/mcp",
            "https://mcp.example.com@evil.com/mcp",
            "https://mcp.example.com\\@evil.com/mcp",
            "https://mcp.example.com%2f@evil.com/mcp",
            "https://mcp.example.com:0/mcp",
            "https://mcp.example.com:99999/mcp",
            "https://mcp.example.com:abc/mcp",
            "https://mcp.example.com:/mcp",
            "https:///mcp",
            "https://[not-ipv6]/mcp",
            "https://mcp.example.com/mcp\n",
        ] {
            assert_eq!(url_origin(bad), None, "must reject {bad:?}");
            assert!(!origin_matches(bad, "https://mcp.example.com/mcp"), "must not match {bad:?}");
            assert!(!origin_matches("https://mcp.example.com/mcp", bad), "must not match {bad:?}");
        }
    }
}
