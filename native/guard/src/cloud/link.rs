//! A signed-in person's desktop hub linking itself to Backplane Enterprise:
//!
//! - `backplane cloud link`   links this desktop hub to the account that
//!   is signed in (no enrollment token, no admin), then keeps its outbound
//!   mTLS tunnel up: reconnects, renews the short-lived certificate, and
//!   links again when the sign-in changes.
//! - `backplane cloud unlink` unlinks it and deletes its key material.
//!
//! The Backplane hub supervises `backplane cloud link --json` and reads its
//! stdout: one JSON object per line (`linking`, `linked`, `connected`,
//! `disconnected`, `error`, `stopped`). Without `--json` the same events are
//! said in words, for a person at a terminal. Nothing secret is printed, logged or passed on argv: the
//! sign-in is read from `--token-file`, and the device key is generated here
//! and lives only in `--state-dir` (owner-only).
//!
//! The server answers 404 unless desktop auto-link is switched on there
//! (`BP_ENT_DESKTOP_AUTOLINK=1`); this process then stops with
//! `disabled_on_server` and does not retry.

use super::bridge::{self, TunnelHandle};
use anyhow::{bail, Context};
use super::core::Secret;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;
use tokio::sync::watch;

pub const EXIT_AUTH: i32 = 3;
pub const EXIT_DISABLED: i32 = 4;
pub const EXIT_CONFLICT: i32 = 5;
pub const EXIT_NO_RELAY_URL: i32 = 6;
pub const EXIT_UNLINKED: i32 = 7;

const RETRY_MIN: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(60);
/// Link again (a fresh certificate) once the current one has this little left.
const RENEW_MARGIN: time::Duration = time::Duration::hours(6);
/// How often a running tunnel looks at the sign-in file and the clock.
const WATCH_EVERY: Duration = Duration::from_secs(5);
/// A tunnel that lived at least this long was a working one.
const HEALTHY_AFTER: Duration = Duration::from_secs(15);

pub struct LinkOpts {
    pub api_url: String,
    pub token_file: PathBuf,
    pub state_dir: PathBuf,
    pub name: String,
    pub local_hub: String,
    pub peer_listen: SocketAddr,
    pub ca_cert: Option<PathBuf>,
    pub relay_url: Option<String>,
    /// The person asked on this desktop to link again a hub they unlinked in
    /// the portal: link at once, saying so. Said once per run, so a later
    /// Unlink in the portal still sticks while this process lives.
    pub relink: bool,
    /// Optional path to the local hub's credential (`<home>/token`) so the
    /// owner's phone can reach this linked desktop hub through `/v1/relay/hub/{id}/...`.
    pub hub_token_file: Option<PathBuf>,
}

pub struct UnlinkOpts {
    pub api_url: String,
    pub token_file: PathBuf,
    pub state_dir: PathBuf,
    pub ca_cert: Option<PathBuf>,
}

/// What `link.json` remembers about the current link (nothing secret).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct LinkFile {
    machine_id: String,
    machine_name: String,
    api_url: String,
    /// SHA-256 of the sign-in that made this link: a different sign-in links again.
    token_sha256: String,
    relay_url: String,
    expires_at: String,
}

/// Why the process ends for good.
#[derive(Debug)]
pub struct Stop {
    pub code: i32,
    pub reason: &'static str,
    pub message: String,
}

enum LinkError {
    Stop(Stop),
    /// Worth another try (network, 5xx, rate limit).
    Retry(String),
}

/// `--json`: events as one JSON object per line (what the hub reads). Off: in words.
static JSON_EVENTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn json_events(on: bool) {
    JSON_EVENTS.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// An event in words, for a person at a terminal. Nothing secret is in an event.
pub fn in_words(v: &Value) -> String {
    let s = |k: &str| v[k].as_str().unwrap_or("");
    match s("event") {
        "linking" => "Linking this desktop hub to your account...".into(),
        "linked" => format!("Linked as {} (its certificate is good until {}).", s("machineName"), s("certExpiresAt")),
        "connected" => "Connected: your other devices can reach this hub while this runs.".into(),
        "disconnected" => match s("reason") {
            "signed_out" => "Disconnected: this desktop is signed out.".into(),
            "sign_in_changed" => "Disconnected: the sign-in changed; linking again.".into(),
            "certificate_renewal" => "Renewing this hub's certificate.".into(),
            _ => "Disconnected; trying again.".into(),
        },
        "error" => format!("Not connected ({}); trying again in {} s.", s("reason"), v["retrySecs"].as_u64().unwrap_or(0)),
        "stopped" => format!("Stopped: {}.", s("message").trim_end_matches('.')),
        "unlinked" => {
            if s("machineId").is_empty() {
                "This desktop hub was not linked.".into()
            } else if v["server"] == json!(true) {
                "Unlinked: this desktop hub is removed from your account and its key is deleted.".into()
            } else {
                "Unlinked here and its key is deleted, but the server could not be told: remove the machine in the portal.".into()
            }
        }
        other => other.to_string(),
    }
}

fn emit(v: Value) {
    let mut out = std::io::stdout().lock();
    if JSON_EVENTS.load(std::sync::atomic::Ordering::Relaxed) {
        let _ = writeln!(out, "{v}");
    } else {
        let _ = writeln!(out, "{}", in_words(&v));
    }
    let _ = out.flush();
}

/// Say why on stdout and end the process with the reason's exit code.
pub fn finish(s: Stop) -> ! {
    emit(json!({ "event": "stopped", "reason": s.reason, "message": s.message }));
    std::process::exit(s.code)
}

fn key_path(dir: &Path) -> PathBuf {
    dir.join("device.key")
}
fn cert_path(dir: &Path) -> PathBuf {
    dir.join("device.crt")
}
fn ca_path(dir: &Path) -> PathBuf {
    dir.join("ca.crt")
}
fn link_path(dir: &Path) -> PathBuf {
    dir.join("link.json")
}
fn device_id_path(dir: &Path) -> PathBuf {
    dir.join("device-id")
}

fn ensure_state_dir(dir: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("make {} owner-only", dir.display()))?;
    }
    Ok(())
}

/// Owner-only, replaced atomically.
fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let dir = path.parent().context("no state folder")?;
    let name = path.file_name().and_then(|n| n.to_str()).context("bad file name")?;
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let res = (|| -> std::io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res.with_context(|| format!("write {}", path.display()))
}

fn valid_device_id(s: &str) -> bool {
    (16..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// This desktop hub's id: made once, then the same on every run. To the server a new id is another machine, so one is made only when there is
/// none: a file that cannot be read is an error and stays, a damaged one is kept beside the new one.
fn device_id(dir: &Path) -> anyhow::Result<String> {
    let path = device_id_path(dir);
    match std::fs::read(&path) {
        Ok(b) => {
            if let Some(id) = std::str::from_utf8(&b).ok().map(str::trim).filter(|id| valid_device_id(id)) {
                return Ok(id.to_string());
            }
            let kept = dir.join(format!("device-id.unreadable-{}", OffsetDateTime::now_utc().unix_timestamp()));
            std::fs::rename(&path, &kept).with_context(|| format!("write {}", kept.display()))?;
            tracing::warn!("cloud link: {} is damaged; it is kept as {}", path.display(), kept.display());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    }
    let id = super::core::random_token(24);
    let id: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').take(32).collect();
    if !valid_device_id(&id) {
        bail!("could not make a device id");
    }
    write_private(&path, format!("{id}\n").as_bytes())?;
    Ok(id)
}

fn token_fingerprint(token: &Secret<String>) -> String {
    hex::encode(Sha256::digest(token.expose().as_bytes()))
}

fn read_link(dir: &Path) -> Option<LinkFile> {
    serde_json::from_str(&std::fs::read_to_string(link_path(dir)).ok()?).ok()
}

fn http(ca_cert: Option<&PathBuf>) -> anyhow::Result<reqwest::Client> {
    let mut b = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("backplane-desktop");
    if let Some(path) = ca_cert {
        let pem = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
        for cert in reqwest::Certificate::from_pem_bundle(&pem).context("--ca-cert is not a PEM certificate")? {
            b = b.add_root_certificate(cert);
        }
    }
    Ok(b.build()?)
}

/// Is the stored link still the right one for this sign-in, with a
/// certificate that has time left?
fn link_is_current(dir: &Path, api_url: &str, token_fp: &str, now: OffsetDateTime) -> Option<LinkFile> {
    let link = read_link(dir)?;
    if link.api_url != api_url || link.token_sha256 != token_fp {
        return None;
    }
    if !key_path(dir).is_file() || !cert_path(dir).is_file() || !ca_path(dir).is_file() {
        return None;
    }
    let expires = OffsetDateTime::parse(&link.expires_at, &Rfc3339).ok()?;
    (expires - now > RENEW_MARGIN).then_some(link)
}

fn renew_at(link: &LinkFile) -> Option<OffsetDateTime> {
    Some(OffsetDateTime::parse(&link.expires_at, &Rfc3339).ok()? - RENEW_MARGIN)
}

/// The sign-in, or the reason there is none.
fn read_token(path: &Path) -> Result<Secret<String>, Stop> {
    super::login::read_token_file(path).map_err(|_| Stop {
        code: EXIT_AUTH,
        reason: "signed_out",
        message: "this desktop is not signed in to Backplane Enterprise".into(),
    })
}

/// Make a fresh key, ask the server to link this desktop hub to the signed-in
/// account, and store the answer. The key is written only after the server
/// has signed it.
async fn link_now(opts: &LinkOpts, api: &str, token: &Secret<String>, device: &str, relink: bool) -> Result<LinkFile, LinkError> {
    let retry = |e: anyhow::Error| LinkError::Retry(bridge::scrub_err(&format!("{e:#}")));
    let key = rcgen::KeyPair::generate().map_err(|e| retry(e.into()))?;
    let csr = rcgen::CertificateParams::default()
        .serialize_request(&key)
        .and_then(|c| c.pem())
        .map_err(|e| retry(e.into()))?;
    let client = http(opts.ca_cert.as_ref()).map_err(retry)?;
    let resp = client
        .post(format!("{api}/v1/machines/desktop/link"))
        .bearer_auth(token.expose())
        .json(&if relink {
            json!({ "deviceId": device, "name": opts.name, "csrPem": csr, "relink": true })
        } else {
            json!({ "deviceId": device, "name": opts.name, "csrPem": csr })
        })
        .send()
        .await
        .map_err(|e| LinkError::Retry(format!("could not reach the server ({})", e.without_url())))?;
    let status = resp.status().as_u16();
    match status {
        200 => {}
        401 | 403 => {
            return Err(LinkError::Stop(Stop {
                code: EXIT_AUTH,
                reason: "auth_expired",
                message: "the Backplane Enterprise sign-in is no longer valid; sign in again".into(),
            }))
        }
        404 => {
            return Err(LinkError::Stop(Stop {
                code: EXIT_DISABLED,
                reason: "disabled_on_server",
                message: "this server does not link desktop hubs".into(),
            }))
        }
        409 => {
            let body = resp.json::<Value>().await.unwrap_or(Value::Null);
            let msg = body["error"]["message"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| "this desktop hub cannot be linked to this account".into());
            let (code, reason) = match body["error"]["reason"].as_str() {
                Some("unlinked") => (EXIT_UNLINKED, "unlinked"),
                Some("unlinked_by_admin") => (EXIT_UNLINKED, "unlinked_by_admin"),
                _ => (EXIT_CONFLICT, "conflict"),
            };
            return Err(LinkError::Stop(Stop { code, reason, message: bridge::scrub_err(&msg) }));
        }
        c => return Err(LinkError::Retry(format!("the server answered {c}"))),
    }
    let body: Value = resp.json().await.map_err(|_| LinkError::Retry("the server's answer was not understood".into()))?;
    let field = |k: &str| body[k].as_str().unwrap_or("").to_string();
    let (cert_pem, ca_pem, expires_at) = (field("certPem"), field("caCertPem"), field("expiresAt"));
    let machine_id = body["machine"]["id"].as_str().unwrap_or("").to_string();
    if cert_pem.is_empty() || ca_pem.is_empty() || machine_id.is_empty() || OffsetDateTime::parse(&expires_at, &Rfc3339).is_err() {
        return Err(LinkError::Retry("the server's answer was not understood".into()));
    }
    let relay_url = opts.relay_url.clone().filter(|u| !u.trim().is_empty()).unwrap_or_else(|| field("relayUrl"));
    let link = LinkFile {
        machine_id,
        machine_name: body["machine"]["name"].as_str().unwrap_or(&opts.name).to_string(),
        api_url: api.to_string(),
        token_sha256: token_fingerprint(token),
        relay_url,
        expires_at,
    };
    let dir = &opts.state_dir;
    // link.json goes first out and last in, so a half-written set is never taken for a link.
    let _ = std::fs::remove_file(link_path(dir));
    let key_pem = Secret::new(key.serialize_pem());
    write_private(&key_path(dir), key_pem.expose().as_bytes()).map_err(retry)?;
    write_private(&ca_path(dir), ca_pem.as_bytes()).map_err(retry)?;
    write_private(&cert_path(dir), cert_pem.as_bytes()).map_err(retry)?;
    write_private(&link_path(dir), serde_json::to_vec_pretty(&link).map_err(|e| retry(e.into()))?.as_slice()).map_err(retry)?;
    Ok(link)
}

fn check_relay_url(raw: &str) -> Result<String, Stop> {
    let bad = |message: &str| Stop { code: EXIT_NO_RELAY_URL, reason: "no_relay_url", message: message.into() };
    let u = raw.trim();
    if u.is_empty() {
        return Err(bad("the server did not say where its relay is (BP_RELAY_MTLS_PUBLIC_URL); pass --relay-url"));
    }
    match url::Url::parse(u) {
        Ok(p) if p.scheme() == "wss" && p.host_str().is_some() => Ok(u.to_string()),
        _ => Err(bad("the relay address must start with wss://")),
    }
}

/// Keep this desktop hub linked and its tunnel up. Returns only with the
/// reason it must stop for good (see [`finish`]).
pub async fn run_desktop_link(opts: LinkOpts) -> anyhow::Result<Stop> {
    let api = super::login::check_url(&opts.api_url)?;
    if opts.name.trim().is_empty() {
        bail!("--name must not be empty");
    }
    ensure_state_dir(&opts.state_dir)?;

    let mut tunnel = TunnelHandle::new();
    if let Some(token_file) = opts.hub_token_file.clone() {
        tunnel = tunnel.with_hub_client(super::hubclient::HubAgentConfig { token_file });
    }
    let bound = bridge::spawn_peer_listener(opts.peer_listen, tunnel.clone()).await?;
    tracing::info!(%bound, local_hub = %opts.local_hub, "cloud link: local listener ready");

    let mut backoff = RETRY_MIN;
    // Set when the relay keeps refusing the certificate we hold: ask for a new one.
    let mut force_link = opts.relink;
    let mut relink = opts.relink;
    let mut failures = 0u32;
    loop {
        let token = match read_token(&opts.token_file) {
            Ok(t) => t,
            Err(stop) => return Ok(stop),
        };
        let token_fp = token_fingerprint(&token);

        let current = if force_link { None } else { link_is_current(&opts.state_dir, &api, &token_fp, OffsetDateTime::now_utc()) };
        let link = match current {
            Some(link) => link,
            None => {
                emit(json!({ "event": "linking" }));
                // asked for only here: a link that is current needs no id
                let linked = match device_id(&opts.state_dir) {
                    Ok(device) => link_now(&opts, &api, &token, &device, relink).await,
                    Err(e) => Err(LinkError::Retry(bridge::scrub_err(&format!("{e:#}")))),
                };
                match linked {
                    Ok(link) => {
                        force_link = false;
                        relink = false;
                        emit(json!({
                            "event": "linked",
                            "machineId": link.machine_id,
                            "machineName": link.machine_name,
                            "certExpiresAt": link.expires_at,
                        }));
                        link
                    }
                    Err(LinkError::Stop(stop)) => return Ok(stop),
                    Err(LinkError::Retry(reason)) => {
                        emit(json!({ "event": "error", "reason": reason, "retrySecs": backoff.as_secs() }));
                        tokio::time::sleep(backoff).await;
                        backoff = (backoff * 2).min(RETRY_MAX);
                        continue;
                    }
                }
            }
        };
        drop(token);

        let relay_url = match check_relay_url(&link.relay_url) {
            Ok(u) => u,
            Err(stop) => return Ok(stop),
        };

        let dir = &opts.state_dir;
        match bridge::connect_mtls_ws(&relay_url, &ca_path(dir), &cert_path(dir), &key_path(dir)).await {
            Ok(ws) => {
                emit(json!({ "event": "connected", "machineId": link.machine_id }));
                let started = std::time::Instant::now();
                let (shut_tx, shut_rx) = watch::channel(false);
                let (why_tx, mut why_rx) = tokio::sync::mpsc::channel::<&'static str>(1);
                let token_file = opts.token_file.clone();
                let fp = token_fp.clone();
                let renew = renew_at(&link);
                let watcher = tokio::spawn(async move {
                    let mut tick = tokio::time::interval(WATCH_EVERY);
                    tick.tick().await;
                    loop {
                        tick.tick().await;
                        let why = match super::login::read_token_file(&token_file) {
                            Err(_) => Some("signed_out"),
                            Ok(t) if token_fingerprint(&t) != fp => Some("sign_in_changed"),
                            Ok(_) if renew.is_some_and(|at| OffsetDateTime::now_utc() >= at) => Some("certificate_renewal"),
                            Ok(_) => None,
                        };
                        if let Some(why) = why {
                            let _ = why_tx.send(why).await;
                            let _ = shut_tx.send(true);
                            break;
                        }
                    }
                });
                bridge::run_ws_session_until(ws, opts.local_hub.clone(), tunnel.clone(), shut_rx).await;
                watcher.abort();
                let reason = why_rx.try_recv().unwrap_or("relay_closed");
                emit(json!({ "event": "disconnected", "reason": reason }));
                if started.elapsed() >= HEALTHY_AFTER || reason != "relay_closed" {
                    backoff = RETRY_MIN;
                    failures = 0;
                    if reason != "relay_closed" {
                        // Our own decision: go straight back round, no wait.
                        continue;
                    }
                } else {
                    failures += 1;
                }
            }
            Err(e) => {
                failures += 1;
                emit(json!({
                    "event": "error",
                    "reason": format!("relay: {}", bridge::scrub_err(&e.to_string())),
                    "retrySecs": backoff.as_secs(),
                }));
            }
        }
        // The relay refusing or dropping us twice running: the certificate may
        // be revoked. Asking for a new one settles it either way: a live
        // sign-in gets one, a dead sign-in ends the process cleanly.
        if failures >= 2 {
            force_link = true;
            failures = 0;
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(RETRY_MAX);
    }
}

/// Unlink on the server (best effort) and always delete the local key
/// material. The device id stays: it names this desktop hub, not a link.
pub async fn run_desktop_unlink(opts: UnlinkOpts) -> anyhow::Result<()> {
    let dir = &opts.state_dir;
    let link = read_link(dir);
    let mut on_server = false;
    if let Some(link) = &link {
        let api = super::login::check_url(&opts.api_url).ok();
        let token = super::login::read_token_file(&opts.token_file).ok();
        if let (Some(api), Some(token), Ok(id)) = (api, token, uuid::Uuid::parse_str(&link.machine_id)) {
            if let Ok(client) = http(opts.ca_cert.as_ref()) {
                match client
                    .post(format!("{api}/v1/machines/desktop/{id}/unlink"))
                    .bearer_auth(token.expose())
                    // This desktop is signing out: leave no block, so signing in here links again.
                    .json(&json!({ "signOut": true }))
                    .send()
                    .await {
                    // 404: already gone (or the server has the feature off): nothing left there.
                    Ok(r) if r.status().is_success() || r.status().as_u16() == 404 => on_server = true,
                    Ok(r) => tracing::warn!(status = r.status().as_u16(), "cloud unlink: the server refused"),
                    Err(e) => tracing::warn!(error = %e.without_url(), "cloud unlink: could not reach the server"),
                }
            }
        }
    }
    for p in [link_path(dir), key_path(dir), cert_path(dir), ca_path(dir)] {
        match std::fs::remove_file(&p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("delete {}", p.display())),
        }
    }
    emit(json!({
        "event": "unlinked",
        "machineId": link.map(|l| l.machine_id).unwrap_or_default(),
        "server": on_server,
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(label: &str) -> crate::tmp::TempDir {
        let d = crate::tmp::dir(&format!("cloud-link-{label}"));
        ensure_state_dir(&d).unwrap();
        d
    }

    #[test]
    fn device_id_is_made_once_and_kept_owner_only() {
        let d = tmp("id");
        let a = device_id(&d).unwrap();
        let b = device_id(&d).unwrap();
        assert_eq!(a, b);
        assert!(valid_device_id(&a));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(device_id_path(&d)).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_damaged_device_id_is_kept_beside_the_new_one_and_a_failed_write_loses_none() {
        for bad in [&b"half-of-an"[..], b"", b"\xff\xfe not text at all"] {
            let d = tmp("id-damaged");
            std::fs::write(device_id_path(&d), bad).unwrap();
            let id = device_id(&d).unwrap();
            assert_eq!(device_id(&d).unwrap(), id);
            let kept: Vec<_> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().path()).filter(|p| *p != device_id_path(&d)).collect();
            assert_eq!(kept.len(), 1, "{kept:?}");
            assert!(kept[0].file_name().unwrap().to_str().unwrap().starts_with("device-id.unreadable-"), "{kept:?}");
            assert_eq!(std::fs::read(&kept[0]).unwrap(), bad);
        }
        // the new one cannot be written (a folder is in the way of its first copy): an error, and what was there is untouched
        let d = tmp("id-write");
        write_private(&device_id_path(&d), b"0123456789abcdef\n").unwrap();
        std::fs::create_dir(d.join(format!(".device-id.{}.tmp", std::process::id()))).unwrap();
        assert!(write_private(&device_id_path(&d), b"another-id-of-this-hub\n").is_err());
        assert_eq!(device_id(&d).unwrap(), "0123456789abcdef");
    }

    #[test]
    fn a_link_is_current_only_for_the_same_sign_in_server_and_a_certificate_with_time_left() {
        let d = tmp("cur");
        let now = OffsetDateTime::now_utc();
        let link = LinkFile {
            machine_id: uuid::Uuid::new_v4().to_string(),
            machine_name: "desk".into(),
            api_url: "https://e.example".into(),
            token_sha256: "aa".into(),
            relay_url: "wss://e.example:8443/v1/relay/boat/connect".into(),
            expires_at: (now + time::Duration::hours(24)).format(&Rfc3339).unwrap(),
        };
        write_private(&link_path(&d), &serde_json::to_vec(&link).unwrap()).unwrap();
        // No key material yet: not a link.
        assert!(link_is_current(&d, "https://e.example", "aa", now).is_none());
        for p in [key_path(&d), cert_path(&d), ca_path(&d)] {
            write_private(&p, b"x").unwrap();
        }
        assert_eq!(link_is_current(&d, "https://e.example", "aa", now), Some(link.clone()));
        assert!(link_is_current(&d, "https://e.example", "bb", now).is_none(), "another sign-in links again");
        assert!(link_is_current(&d, "https://other.example", "aa", now).is_none(), "another server links again");
        assert!(link_is_current(&d, "https://e.example", "aa", now + time::Duration::hours(19)).is_none(), "renews before expiry");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn relay_url_must_be_wss() {
        assert!(check_relay_url("wss://relay.example:8443/v1/relay/boat/connect").is_ok());
        assert_eq!(check_relay_url("").unwrap_err().code, EXIT_NO_RELAY_URL);
        assert!(check_relay_url("ws://relay.example/x").is_err());
        assert!(check_relay_url("https://relay.example/x").is_err());
    }

    #[tokio::test]
    async fn unlink_without_a_link_deletes_nothing_it_should_keep() {
        let d = tmp("unlink");
        let id = device_id(&d).unwrap();
        write_private(&key_path(&d), b"k").unwrap();
        run_desktop_unlink(UnlinkOpts {
            api_url: "https://e.example".into(),
            token_file: d.join("missing.json"),
            state_dir: d.to_path_buf(),
            ca_cert: None,
        })
        .await
        .unwrap();
        assert!(!key_path(&d).exists());
        assert_eq!(device_id(&d).unwrap(), id, "the device id survives an unlink");
        std::fs::remove_dir_all(d).unwrap();
    }
}
