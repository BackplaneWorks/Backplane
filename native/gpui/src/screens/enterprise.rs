//! Backplane Cloud / Enterprise sign-in card in Settings → Accounts.
//!
//! Talks to the hub's `enterprise` RPC (never receives or stores the raw token).
//! Browser sign-in uses PKCE S256 with a loopback `127.0.0.1` callback (`/oauth/enterprise`),
//! catching the redirect and handing the callback URL to the hub to exchange and write
//! `<home>/secrets/enterprise.json` (`0600`).
use super::accounts::button;
use super::composer::{Composer, ComposerEvent};
use super::settings::Secret;
use crate::{hub::Command, i18n::{t, trs}, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const DEFAULT_URL: &str = "https://enterprise.backplaneworks.com";
pub const PATH: &str = "/oauth/enterprise";

#[derive(Default)]
pub struct Enterprise {
    /// Latest status view from the hub (never contains a bearer token).
    pub view: Value,
    /// Last error notice shown in the card.
    pub error: String,
    /// Last info/success notice shown in the card.
    pub info: String,
    /// Sign-in attempt whose browser URL was already opened.
    pub opened: String,
    /// True after the user pressed "Sign in with Browser" until the browser opens.
    pub want_open: bool,
    /// Whether the "Advanced / Use API token" section is expanded.
    pub show_token: bool,
    /// Two-step confirmation for Sign out.
    pub armed_signout: bool,
    /// True while a sync_now or set_token request is in flight.
    pub busy_action: bool,
    /// Stops the local loopback listener when sign-in finishes or is cancelled.
    pub stop: Option<Arc<AtomicBool>>,
    pub url_input: Option<Entity<Composer>>,
    pub org_input: Option<Entity<Composer>>,
    pub token_input: Option<Entity<Composer>>,
    pub paste_input: Option<Entity<Composer>>,
}

// ---- pure helpers ----------------------------------------------------------------------------------------------------------------------------------

pub fn redirect_for(port: u16) -> String { format!("http://127.0.0.1:{port}{PATH}") }

pub fn request_target(head: &str) -> Option<String> {
    let line = head.lines().next()?;
    let mut p = line.split(' ');
    let (method, target, version) = (p.next()?, p.next()?, p.next()?);
    if p.next().is_some() || !version.starts_with("HTTP/1.") { return None }
    if target.len() > 8000 || target.chars().any(|c| c.is_whitespace() || c.is_control()) { return None }
    let (path, query) = target.split_once('?')?;
    (method == "GET" && path == PATH && !query.is_empty()).then(|| target.to_string())
}

/// Strict client-side guard for Enterprise OAuth / sign-in URLs before handing to the OS browser.
/// Allows `https://` with a non-empty host (no userinfo `@`), or `http://` only for loopback hosts.
pub fn is_safe_auth_url(url: &str) -> bool {
    if url.is_empty() || url.len() > 8000 || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let (is_https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    if is_https {
        return true;
    }
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

pub fn host_ok(head: &str, port: u16) -> bool {
    let host = head.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("host").then(|| v.trim().to_string())
    });
    matches!(host, Some(h) if h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}"))
}

pub fn caught(port: u16, target: &str) -> Option<String> {
    let (_, q) = target.split_once('?')?;
    Some(format!("{}?{q}", redirect_for(port)))
}

pub fn classify(head: &str, port: u16) -> Option<String> {
    if !host_ok(head, port) { return None }
    caught(port, &request_target(head)?)
}

pub fn is_connected(v: &Value) -> bool { v["connected"] == true }
pub fn is_signin_busy(v: &Value) -> bool { v["signin"]["busy"] == true }

pub fn status_badge(v: &Value) -> (&'static str, &'static str) {
    if !is_connected(v) { return ("enterprise.status.disconnected", "faint") }
    match v["connection_status"].as_str().unwrap_or("connected") {
        "expired" => ("enterprise.status.expired", "bad"),
        "error" => ("enterprise.status.error", "warn"),
        _ => ("enterprise.status.connected", "ok"),
    }
}

/// Seat tier pill `(i18n_key, color_token)` when connected and seat tier is known.
pub fn seat_tier_badge(v: &Value) -> Option<(&'static str, &'static str)> {
    if !is_connected(v) { return None }
    let tier = v["seat_tier"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| v["policy"]["seatTier"].as_str());
    match tier {
        Some("bot_only") => Some(("enterprise.seat.botonly", "warn")),
        Some("enterprise_full" | "full") => Some(("enterprise.seat.full", "accent")),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyBanner {
    pub headline: String,
    pub detail: String,
    pub tone: &'static str,
    pub restrictions: Vec<String>,
}

fn clean_no_boat(s: &str) -> String {
    if s.to_ascii_lowercase().contains("boat") {
        String::new()
    } else {
        s.trim().to_string()
    }
}

/// Pure client check against the hub's sanitized `enterprise` view: `Ok(())` when
/// unenrolled or capability is allowed, `Err(reason)` when restricted, revoked, or invalid.
pub fn check_capability(v: &Value, cap_id: &str) -> Result<(), String> {
    if !is_connected(v) { return Ok(()) }
    let pol = &v["policy"];
    if !pol.is_object() || pol["enforced"] != true { return Ok(()) }
    match pol["status"].as_str().unwrap_or("") {
        "revoked" => return Err(t("enterprise.policy.revoked")),
        "invalid" => return Err(t("enterprise.policy.invalid")),
        "unverified" => return Err(t("enterprise.policy.unverified")),
        "active" => {}
        _ => return Err(t("enterprise.policy.invalid")),
    }
    if let Some(denied) = pol["deniedCapabilities"].as_array() {
        if let Some(entry) = denied.iter().find(|d| d["id"].as_str() == Some(cap_id)) {
            let expl = clean_no_boat(entry["explanation"].as_str().unwrap_or(""));
            let label = clean_no_boat(entry["label"].as_str().unwrap_or(cap_id));
            if !expl.is_empty() {
                return Err(format!("{label}: {expl}")); // i18n-ok: combines server capability label and explanation
            }
            return Err(format!("{label}: {}", t("enterprise.policy.restricted"))); // i18n-ok: combines capability label with catalog text
        }
    }
    if let Some(allowed) = pol["allowedCapabilities"].as_array() {
        if !allowed.iter().any(|c| c.as_str() == Some(cap_id)) {
            return Err(t("enterprise.policy.restricted"));
        }
    }
    Ok(())
}

/// Pure summary banner for the active Enterprise governance policy in Settings → Accounts.
/// Returns `None` when signed out or when no restrictions/notices need attention.
pub fn policy_banner(v: &Value) -> Option<PolicyBanner> {
    if !is_connected(v) { return None }
    let pol = &v["policy"];
    if !pol.is_object() || pol["enforced"] != true { return None }

    match pol["status"].as_str().unwrap_or("") {
        "revoked" => {
            return Some(PolicyBanner {
                headline: t("enterprise.policy.label"),
                detail: t("enterprise.policy.revoked"),
                tone: "bad",
                restrictions: Vec::new(),
            });
        }
        "invalid" => {
            return Some(PolicyBanner {
                headline: t("enterprise.policy.label"),
                detail: t("enterprise.policy.invalid"),
                tone: "bad",
                restrictions: Vec::new(),
            });
        }
        "unverified" => {
            return Some(PolicyBanner {
                headline: t("enterprise.policy.label"),
                detail: t("enterprise.policy.unverified"),
                tone: "warn",
                restrictions: Vec::new(),
            });
        }
        "active" => {}
        _ => return None,
    }

    let mut restrictions: Vec<String> = Vec::new();
    if let Some(cap) = pol["constraints"]["maxEffort"].as_str().filter(|s| !s.is_empty()) {
        restrictions.push(format!("{}: {}", t("enterprise.policy.effortcap"), cap)); // i18n-ok: joins catalog label with effort tier
    }
    if pol["zdrRequired"] == true {
        restrictions.push(t("enterprise.policy.zdr"));
    }
    let ext_denied = pol["deniedCapabilities"]
        .as_array()
        .is_some_and(|a| a.iter().any(|c| c["id"].as_str() == Some("ai.models.external_providers")));
    if ext_denied {
        restrictions.push(t("enterprise.policy.noexternal"));
    }
    if let Some(denied) = pol["deniedCapabilities"].as_array() {
        let mut names: Vec<String> = denied
            .iter()
            .filter(|d| d["orgHardDenied"] == true || d["seatTierBlocked"] == true || d["source"].as_str() == Some("user_override_deny"))
            .filter_map(|d| d["label"].as_str())
            .map(clean_no_boat)
            .filter(|s| !s.is_empty())
            .collect();
        if !names.is_empty() {
            let total = names.len();
            names.truncate(3);
            let list = if total > 3 {
                format!("{} (+{})", names.join(", "), total - 3) // i18n-ok: compact capability list count
            } else {
                names.join(", ")
            };
            restrictions.push(format!("{}: {list}", t("enterprise.policy.restricted"))); // i18n-ok: joins catalog label with capability names
        }
    }

    let is_bot_only = pol["seatTier"].as_str() == Some("bot_only");
    let dropped = pol["privilegeDropped"] == true;

    if !is_bot_only && !dropped && restrictions.is_empty() {
        return None;
    }

    let (detail, tone) = if is_bot_only {
        (t("enterprise.policy.botonly.note"), "warn")
    } else if dropped {
        let note = clean_no_boat(pol["privilegeDropNote"].as_str().unwrap_or(""));
        (if note.is_empty() { t("enterprise.policy.dropped") } else { note }, "warn")
    } else {
        (String::new(), "dim")
    };

    Some(PolicyBanner {
        headline: t("enterprise.policy.label"),
        detail,
        tone,
        restrictions,
    })
}

/// Canonical 5-stage Cloud Hub 60s onboarding progress order (aligned with hub `cloudProgress` & mobile).
/// Second tuple element is the i18n catalog key (`i18n/*.msg`).
pub const CLOUD_PHASES: &[(&str, &str)] = &[
    ("signing_in", "cloud.onboard.phase.signing.in"),
    ("creating", "cloud.onboard.phase.creating"),
    ("booting", "cloud.onboard.phase.booting"),
    ("pairing", "cloud.onboard.phase.pairing"),
    ("ready", "cloud.onboard.phase.ready"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudProgressStep {
    pub id: &'static str,
    pub label_key: &'static str,
    /// `"done"`, `"active"`, `"todo"`, or `"failed"`.
    pub state: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudProgressView {
    pub phase: String,
    pub steps: Vec<CloudProgressStep>,
    pub elapsed_label: String,
    pub error: String,
    pub can_retry: bool,
    pub retry_action: String,
    pub retry_value: String,
    pub is_ready: bool,
    pub is_failed: bool,
}

/// Format elapsed milliseconds into a concise human timer (`12s`, `1m 04s`).
pub fn format_elapsed_ms(elapsed_ms: u64) -> String {
    let secs = elapsed_ms / 1000;
    if secs < 60 {
        format!("{secs}s") // i18n-ok: compact duration
    } else {
        format!("{}m {:02}s", secs / 60, secs % 60) // i18n-ok: compact duration
    }
}

fn phase_index(phase: &str) -> Option<usize> {
    match phase {
        "signing_in" | "signing-in" | "waiting" => Some(0),
        "creating" | "provisioning" => Some(1),
        "booting" | "starting" | "waking" => Some(2),
        "pairing" | "connecting" => Some(3),
        "ready" | "online" | "paired" => Some(4),
        _ => None,
    }
}

/// Pure view-model for hub-reported Cloud Hub onboarding progress (`cloudProgress` / `cloud_progress`).
/// Accepts `{phase, step?, failedStep?, failed_phase?, vmId?, vmName?, startedMs?, phaseMs?, elapsedMs?, error?, action?, actionValue?, retry?, retry_action?, retry_value?}`.
pub fn cloud_progress_view(cp: &Value) -> Option<CloudProgressView> {
    if !cp.is_object() { return None }
    let raw_phase = cp["phase"].as_str().unwrap_or("").trim();
    if raw_phase.is_empty() { return None }

    let is_failed = raw_phase == "failed" || raw_phase == "error";
    let is_ready = matches!(raw_phase, "ready" | "online" | "paired");
    let active_idx = if is_failed {
        if let Some(fs) = cp["failedStep"].as_u64().or_else(|| cp["failed_step"].as_u64()) {
            (fs as usize).min(CLOUD_PHASES.len() - 1)
        } else {
            let fp = cp["failed_phase"].as_str().or_else(|| cp["failedPhase"].as_str()).unwrap_or("");
            phase_index(fp).unwrap_or(1)
        }
    } else if let Some(s) = cp["step"].as_u64() {
        (s as usize).min(CLOUD_PHASES.len() - 1)
    } else {
        phase_index(raw_phase)?
    };

    let steps = CLOUD_PHASES
        .iter()
        .enumerate()
        .map(|(idx, (id, label_key))| {
            let state = if is_ready {
                "done"
            } else if is_failed {
                if idx < active_idx { "done" } else if idx == active_idx { "failed" } else { "todo" }
            } else if idx < active_idx {
                "done"
            } else if idx == active_idx {
                "active"
            } else {
                "todo"
            };
            CloudProgressStep { id, label_key, state }
        })
        .collect();

    let elapsed_ms = cp["elapsedMs"].as_u64().or_else(|| cp["elapsed_ms"].as_u64()).or_else(|| {
        let started = cp["startedMs"].as_u64().or_else(|| cp["started_ms"].as_u64()).unwrap_or(0);
        let phase_ms = cp["phaseMs"].as_u64().or_else(|| cp["phase_ms"].as_u64()).unwrap_or(0);
        (started > 0 && phase_ms >= started).then_some(phase_ms - started)
    });
    let elapsed_label = elapsed_ms.map(format_elapsed_ms).unwrap_or_default();

    let error = clean_no_boat(cp["error"].as_str().unwrap_or(""));
    let explicit_action = cp.get("action").and_then(Value::as_str);
    let (can_retry, retry_action, retry_value) = match explicit_action {
        Some("") => (false, String::new(), String::new()),
        Some(act) => (
            is_failed || !is_ready,
            act.to_string(),
            cp["actionValue"]
                .as_str()
                .or_else(|| cp["action_value"].as_str())
                .unwrap_or("")
                .to_string(),
        ),
        None => (
            is_failed && cp["retry"].as_bool().unwrap_or(true),
            cp["retry_action"]
                .as_str()
                .or_else(|| cp["retryAction"].as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("enterprise-vm-create")
                .to_string(),
            cp["retry_value"]
                .as_str()
                .or_else(|| cp["retryValue"].as_str())
                .unwrap_or("")
                .to_string(),
        ),
    };

    Some(CloudProgressView {
        phase: raw_phase.to_string(),
        steps,
        elapsed_label,
        error,
        can_retry,
        retry_action,
        retry_value,
        is_ready,
        is_failed,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteHubDisplay {
    pub label: String,
    pub status_text: String,
    pub line: String,
    pub tone: &'static str,
    pub vm_id: String,
    pub can_wake: bool,
    pub is_sleeping: bool,
    pub is_busy: bool,
}

/// Pure status view for the Cloud Hub / Cloud VM, including sleeping (wake-on-open) and booting states.
pub fn remote_hub_display(v: &Value) -> Option<RemoteHubDisplay> {
    let rh = &v["remote_hub"];
    if rh["configured"] != true { return None }
    let raw_label = clean_no_boat(rh["label"].as_str().unwrap_or(""));
    let name = if raw_label.is_empty() { t("enterprise.remote.cloud.vm") } else { raw_label };
    let status = string(rh, "status");
    let url = string(rh, "url");
    let vm_id = string(rh, "vm_id");
    let vm_id = if vm_id.is_empty() { string(rh, "id") } else { vm_id };

    let (status_text, tone, can_wake, is_sleeping, is_busy) = match status.as_str() {
        "up" | "online" | "running" | "ready" => (t("enterprise.remote.online"), "ok", false, false, false),
        "sleeping" | "stopped" | "suspended" | "paused" => (t("cloud.onboard.sleeping"), "dim", true, true, false),
        "waking" | "starting" | "booting" => (t("cloud.onboard.waking"), "accent", false, false, true),
        "creating" | "provisioning" => (t("cloud.onboard.creating"), "accent", false, false, true),
        "pairing" => (t("cloud.onboard.pairing"), "accent", false, false, true),
        "down" | "offline" => (t("enterprise.remote.offline"), "warn", true, false, false),
        "error" | "failed" => (t("cloud.onboard.attention"), "bad", true, false, false),
        _ => (t("enterprise.remote.configured"), "dim", false, false, false),
    };
    let line = if url.is_empty() {
        format!("{name}: {status_text}") // i18n-ok: combines hub label with localized status
    } else {
        format!("{name} ({status_text}) — {url}") // i18n-ok: combines hub label, localized status, and URL
    };
    Some(RemoteHubDisplay { label: name, status_text, line, tone, vm_id, can_wake, is_sleeping, is_busy })
}

pub fn remote_hub_line(v: &Value) -> Option<String> {
    remote_hub_display(v).map(|d| d.line)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutolinkDisplay {
    pub line: String,
    pub tone: &'static str,
    pub can_reconnect: bool,
    pub is_unlinked: bool,
    pub can_unlink: bool,
}

/// Sanitized desktop-hub auto-link state for Settings -> Accounts.
/// `None` when signed out, when the hub does not link itself (`autolink` absent: a copy hub), and when the server does not
/// offer it (`disabled_on_server`): there is nothing to show and nothing for the person to do.
pub fn autolink_display(v: &Value) -> Option<AutolinkDisplay> {
    if !is_connected(v) { return None }
    let al = v.get("autolink")?;
    if !al.is_object() || al["enabled"] != true { return None }
    let raw_name = string(al, "machineName");
    let name = if raw_name.trim().is_empty() || raw_name.to_ascii_lowercase().contains("boat") {
        t("enterprise.autolink.this.desktop")
    } else {
        raw_name.trim().to_string()
    };
    let state = string(al, "state");
    if state == "disabled_on_server" { return None }
    let raw_reason = string(al, "reason");
    let reason = if raw_reason.to_ascii_lowercase().contains("boat") {
        String::new()
    } else {
        raw_reason.trim().to_string()
    };
    let with_reason = |base: String| -> String {
        if reason.is_empty() { base } else { format!("{base} — {reason}") } // i18n-ok: joins catalog text with hub reason
    };
    let join_state = |key: &str| format!("{name} · {}", t(key)); // i18n-ok: joins machine name with catalog state
    let pair_allowed = check_capability(v, "machines.pair").is_ok();
    let (line, tone, can_reconnect, is_unlinked, can_unlink) = match state.as_str() {
        "connected" => (join_state("enterprise.autolink.connected"), "ok", false, false, true),
        "linking" => (join_state("enterprise.autolink.linking"), "accent", false, false, false),
        "reconnecting" => (with_reason(join_state("enterprise.autolink.reconnecting")), "warn", pair_allowed, false, true),
        "idle" | "" => (join_state("enterprise.autolink.starting"), "dim", pair_allowed, false, false),
        "unlinked" => (join_state("enterprise.autolink.unlinked"), "faint", pair_allowed, true, false),
        "unlinked_by_admin" => (with_reason(join_state("enterprise.autolink.unlinked")), "bad", false, true, false),
        "auth_expired" => (t("enterprise.autolink.auth.expired"), "bad", false, false, false),
        "conflict" | "no_relay_url" | "error" | _ => (with_reason(t("enterprise.autolink.error")), "bad", pair_allowed, false, false),
    };
    Some(AutolinkDisplay { line, tone, can_reconnect, is_unlinked, can_unlink })
}

pub fn backup_line(v: &Value) -> String {
    let b = &v["backup"];
    if !b.is_object() { return t("enterprise.sync.never") }
    let err = string(b, "error");
    if !err.is_empty() { return trs(&err) }
    let sent = b["sent"].as_u64().unwrap_or(0);
    let restored = b["restored"].as_u64().unwrap_or(0);
    format!("{} ({} / {})", t("enterprise.sync.synced"), sent, restored)
}

// ---- loopback listener -----------------------------------------------------------------------------------------------------------------------------

/* i18n-ok: HTTP response text for local loopback callback */ const PAGE: &str = "<!doctype html><meta charset=utf-8><title>Signed in</title><body style=\"font:16px system-ui,sans-serif;margin:3em\">Signed in to Backplane Cloud. You can close this tab.</body>";
fn answer(mut s: TcpStream, status: &str, body: &str) {
    /* i18n-ok: HTTP response header */ let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\r\n{body}", body.len());
}

fn serve_one(mut s: TcpStream, port: u16) -> Option<String> {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(2)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while buf.len() < 8192 && !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        match s.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    match classify(&String::from_utf8_lossy(&buf), port) {
        /* i18n-ok: HTTP status */ Some(url) => { answer(s, "200 OK", PAGE); Some(url) }
        /* i18n-ok: HTTP status */ None => { answer(s, "404 Not Found", "Not found"); None }
    }
}

fn listen(l: TcpListener, port: u16, stop: Arc<AtomicBool>, tx: async_channel::Sender<String>) {
    let _ = l.set_nonblocking(true);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(15 * 60);
    while !stop.load(Ordering::Relaxed) && std::time::Instant::now() < end {
        match l.accept() {
            Ok((s, _)) => if let Some(url) = serve_one(s, port) { let _ = tx.send_blocking(url); return },
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    }
}

// ---- hub requests & events -------------------------------------------------------------------------------------------------------------------------

pub fn ask(this: &mut Backplane, params: Value) {
    if this.tx.try_send(Command::Rpc("enterprise".into(), Secret(params), "enterprise")).is_err() {
        this.screens.acct.enterprise.error = t("enterprise.err.hub.unreachable");
    }
}

pub fn refresh_status(this: &mut Backplane) { ask(this, json!({"op": "status"})) }
fn stop_listener(e: &mut Enterprise) { if let Some(s) = e.stop.take() { s.store(true, Ordering::Relaxed) } }

pub fn open_page(this: &mut Backplane, cx: &mut Context<Backplane>) {
    ensure_inputs(this, cx);
    this.screens.acct.enterprise.armed_signout = false;
    this.screens.acct.enterprise.error.clear();
    refresh_status(this);
}

fn ensure_inputs(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let e = &mut this.screens.acct.enterprise;
    if e.url_input.is_none() {
        let input = cx.new(|cx| {
            let mut c = Composer::one_row(cx, "AskInput");
            c.set_placeholder(DEFAULT_URL);
            c
        });
        input.update(cx, |i, cx| i.set(DEFAULT_URL.to_string(), cx));
        e.url_input = Some(input);
    }
    if e.org_input.is_none() {
        let input = cx.new(|cx| {
            let mut c = Composer::one_row(cx, "AskInput");
            c.set_placeholder(&t("enterprise.org.placeholder"));
            c
        });
        e.org_input = Some(input);
    }
    if e.token_input.is_none() {
        let input = cx.new(|cx| {
            let mut c = Composer::one_row(cx, "AskInput");
            c.set_placeholder(&t("enterprise.token.placeholder"));
            c.masked = true;
            c
        });
        cx.subscribe(&input, |this, _, ev: &ComposerEvent, cx| {
            if matches!(ev, ComposerEvent::Submit) { submit_token(this, cx); }
        }).detach();
        e.token_input = Some(input);
    }
    if e.paste_input.is_none() {
        let input = cx.new(|cx| {
            let mut c = Composer::one_row(cx, "AskInput");
            c.set_placeholder(&t("enterprise.paste.placeholder"));
            c.masked = true;
            c
        });
        cx.subscribe(&input, |this, _, ev: &ComposerEvent, cx| {
            if matches!(ev, ComposerEvent::Submit) { submit_paste(this, cx); }
        }).detach();
        e.paste_input = Some(input);
    }
}

fn read_url_org(this: &Backplane, cx: &Context<Backplane>) -> (String, String) {
    let e = &this.screens.acct.enterprise;
    let url = e.url_input.as_ref().map(|i| i.read(cx).content.to_string()).unwrap_or_else(|| DEFAULT_URL.into());
    let org = e.org_input.as_ref().map(|i| i.read(cx).content.to_string()).unwrap_or_default();
    (url.trim().to_string(), org.trim().to_string())
}

fn start_browser_signin(this: &mut Backplane, cx: &mut Context<Backplane>) {
    stop_listener(&mut this.screens.acct.enterprise);
    let (url, org) = read_url_org(this, cx);
    let e = &mut this.screens.acct.enterprise;
    e.error.clear();
    e.info.clear();
    e.opened.clear();
    e.want_open = true;

    let mut params = json!({"op": "begin", "url": url, "org_slug": org});
    if let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) {
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        if port > 0 {
            let stop = Arc::new(AtomicBool::new(false));
            e.stop = Some(stop.clone());
            let (tx, rx) = async_channel::bounded::<String>(1);
            std::thread::spawn(move || listen(listener, port, stop, tx));
            cx.spawn(async move |me, cx| {
                if let Ok(cb_url) = rx.recv().await {
                    let _ = me.update(cx, |this, cx| {
                        send_callback(this, &cb_url);
                        cx.notify();
                    });
                }
            }).detach();
            params["redirect"] = json!(redirect_for(port));
        }
    }
    ask(this, params);
}

fn send_callback(this: &mut Backplane, code_url: &str) {
    let attempt = string(&this.screens.acct.enterprise.view["signin"], "attempt");
    ask(this, json!({"op": "finish", "attempt": attempt, "code": code_url}));
}

fn submit_paste(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let Some(input) = this.screens.acct.enterprise.paste_input.clone() else { return };
    let text = input.read(cx).content.to_string();
    if text.trim().is_empty() {
        this.screens.acct.enterprise.error = t("enterprise.paste.placeholder");
        cx.notify();
        return;
    }
    send_callback(this, text.trim());
    input.update(cx, |i, cx| i.set(String::new(), cx));
}

fn submit_token(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let (url, org) = read_url_org(this, cx);
    let Some(input) = this.screens.acct.enterprise.token_input.clone() else { return };
    let token = input.read(cx).content.to_string();
    if token.trim().is_empty() {
        this.screens.acct.enterprise.error = t("enterprise.token.empty");
        cx.notify();
        return;
    }
    this.screens.acct.enterprise.error.clear();
    this.screens.acct.enterprise.info.clear();
    this.screens.acct.enterprise.busy_action = true;
    ask(this, json!({"op": "set_token", "url": url, "org_slug": org, "token": token.trim()}));
    input.update(cx, |i, cx| i.set(String::new(), cx));
    cx.notify();
}

fn cancel_signin(this: &mut Backplane) {
    let attempt = string(&this.screens.acct.enterprise.view["signin"], "attempt");
    stop_listener(&mut this.screens.acct.enterprise);
    this.screens.acct.enterprise.want_open = false;
    ask(this, json!({"op": "cancel", "attempt": attempt}));
}

fn sync_now(this: &mut Backplane) {
    this.screens.acct.enterprise.error.clear();
    this.screens.acct.enterprise.info.clear();
    this.screens.acct.enterprise.busy_action = true;
    ask(this, json!({"op": "sync_now"}));
}

fn autolink_reconnect(this: &mut Backplane) {
    this.screens.acct.enterprise.error.clear();
    this.screens.acct.enterprise.info.clear();
    this.screens.acct.enterprise.busy_action = true;
    ask(this, json!({"op": "autolink_reconnect"}));
}

fn autolink_unlink(this: &mut Backplane) {
    this.screens.acct.enterprise.error.clear();
    this.screens.acct.enterprise.info.clear();
    this.screens.acct.enterprise.busy_action = true;
    ask(this, json!({"op": "autolink_unlink"}));
}

fn press_signout(this: &mut Backplane) {
    if this.screens.acct.enterprise.armed_signout {
        this.screens.acct.enterprise.armed_signout = false;
        this.screens.acct.enterprise.error.clear();
        this.screens.acct.enterprise.info.clear();
        ask(this, json!({"op": "sign_out"}));
    } else {
        this.screens.acct.enterprise.armed_signout = true;
    }
}

pub fn got(this: &mut Backplane, v: Value, cx: &mut Context<Backplane>) {
    if !v.is_object() { return }
    let e = &mut this.screens.acct.enterprise;
    e.busy_action = false;
    if v["sync_result"].is_object() {
        let sent = v["sync_result"]["sent"].as_u64().unwrap_or(0);
        let restored = v["sync_result"]["restored"].as_u64().unwrap_or(0);
        e.info = format!("{} ({} / {})", t("enterprise.sync.done"), sent, restored);
    }
    let attempt = string(&v["signin"], "attempt");
    let auth_url = string(&v["signin"], "url");
    if !attempt.is_empty() && !auth_url.is_empty() && e.opened != attempt && e.want_open && is_signin_busy(&v) {
        if is_safe_auth_url(&auth_url) {
            e.opened = attempt;
            e.want_open = false;
            cx.open_url(&auth_url);
        } else {
            e.want_open = false;
            e.error = t("cloud.onboard.err.unsafe.url");
        }
    }
    if !is_signin_busy(&v) {
        stop_listener(e);
    }
    if !is_connected(&v) {
        e.armed_signout = false;
    }
    let signin_err = string(&v["signin"], "error");
    if !signin_err.is_empty() && v["signin"]["status"] == "failed" && e.error.is_empty() {
        e.error = trs(&signin_err);
    }
    let was_revoked = e.view["policy"]["status"].as_str() == Some("revoked");
    let now_revoked = v["policy"]["status"].as_str() == Some("revoked");
    if now_revoked && !was_revoked {
        e.error = t("enterprise.policy.revoked");
    }
    e.view = v;
    cx.notify();
}

pub fn done(this: &mut Backplane, ok: bool, why: &str) {
    let e = &mut this.screens.acct.enterprise;
    e.busy_action = false;
    if !ok && !why.is_empty() {
        e.error = trs(why);
    }
}

pub fn changed(this: &mut Backplane) {
    refresh_status(this);
}

// ---- view ------------------------------------------------------------------------------------------------------------------------------------------

pub fn section(cx: &mut Context<Backplane>, light: bool, st: &Enterprise) -> Vec<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    let v = &st.view;
    let connected = is_connected(v);
    let waiting = is_signin_busy(v);
    let (badge_key, badge_color) = status_badge(v);

    let mut card = div()
        .id("enterprise-card")
        .mb_2()
        .p_4()
        .bg(c("panel"))
        .border_1()
        .border_color(c("line"))
        .flex()
        .flex_col()
        .gap_3();

    // Header row: title + seat tier pill (when enrolled) + status pill
    let mut pills = div().flex().items_center().gap_2();
    if let Some((tier_key, tier_color)) = seat_tier_badge(v) {
        pills = pills.child(
            div()
                .id("ent-seat-tier-badge")
                .px_2()
                .py(px(2.))
                .bg(c("raise"))
                .border_1()
                .border_color(c(tier_color))
                .text_size(crate::scale::tpx(11.))
                .text_color(c(tier_color))
                .child(t(tier_key)),
        );
    }
    pills = pills.child(
        div()
            .px_2()
            .py(px(2.))
            .bg(c("raise"))
            .border_1()
            .border_color(c(badge_color))
            .text_size(crate::scale::tpx(11.))
            .text_color(c(badge_color))
            .child(t(badge_key)),
    );
    let head = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .text_size(crate::scale::tpx(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c("text"))
                .child(t("enterprise.title")),
        )
        .child(pills);
    card = card.child(head);

    if !st.error.is_empty() {
        card = card.child(
            div()
                .p_2()
                .bg(c("raise"))
                .border_l_2()
                .border_color(c("bad"))
                .text_size(crate::scale::tpx(12.))
                .text_color(c("bad"))
                .child(st.error.clone()),
        );
    }
    if !st.info.is_empty() {
        card = card.child(
            div()
                .p_2()
                .bg(c("raise"))
                .border_l_2()
                .border_color(c("ok"))
                .text_size(crate::scale::tpx(12.))
                .text_color(c("text"))
                .child(st.info.clone()),
        );
    }

    if connected {
        let email = string(v, "email");
        let org = string(v, "org_name");
        let url = string(v, "url");
        let who = if !email.is_empty() { email } else { url.clone() };
        card = card.child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_size(crate::scale::tpx(13.)).text_color(c("text")).child(who))
                .when(!org.is_empty(), |d| {
                    d.child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(format!("{}: {}", t("enterprise.org.label"), org)))
                })
                .child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(url)),
        );

        // Settings sync line
        card = card.child(
            div()
                .text_size(crate::scale::tpx(12.))
                .text_color(c("dim"))
                .child(format!("{}: {}", t("enterprise.sync.label"), backup_line(v))),
        );

        // Governance / seat-tier / restrictions banner
        if let Some(pb) = policy_banner(v) {
            let border_tok = if pb.tone == "bad" || pb.tone == "warn" { pb.tone } else { "line" };
            let detail_tok = if pb.tone == "bad" || pb.tone == "warn" { pb.tone } else { "dim" };
            let mut box_div = div()
                .id("ent-policy-banner")
                .p_2()
                .bg(c("raise"))
                .border_l_2()
                .border_color(c(border_tok))
                .flex()
                .flex_col()
                .gap(px(2.));
            if !pb.detail.is_empty() {
                box_div = box_div.child(
                    div()
                        .text_size(crate::scale::tpx(12.))
                        .text_color(c(detail_tok))
                        .child(pb.detail),
                );
            }
            for line in pb.restrictions {
                box_div = box_div.child(
                    div()
                        .text_size(crate::scale::tpx(11.))
                        .text_color(c("dim"))
                        .child(line),
                );
            }
            card = card.child(box_div);
        }

        // This desktop's own link: its state, with Unlink and Link / Reconnect among the buttons below
        let autolink = autolink_display(v);
        if let Some(ref al) = autolink {
            let text_tok = if al.tone == "bad" || al.tone == "warn" { al.tone } else { "dim" };
            card = card.child(
                div()
                    .id("ent-autolink-status")
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().size(px(7.)).flex_shrink_0().bg(c(al.tone)))
                    .child(
                        div()
                            .text_size(crate::scale::tpx(12.))
                            .text_color(c(text_tok))
                            .child(format!("{}: {}", t("enterprise.autolink.label"), al.line)),
                    ),
            );
        }

        // Cloud Hub / Cloud VM status line (if configured), with wake-on-open cue
        let rh_disp = remote_hub_display(v);
        if let Some(ref rh) = rh_disp {
            let text_tok = if rh.tone == "bad" || rh.tone == "warn" || rh.tone == "accent" { rh.tone } else { "dim" };
            card = card.child(
                div()
                    .id("ent-remote-hub-status")
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().size(px(7.)).flex_shrink_0().bg(c(rh.tone)))
                    .child(
                        div()
                            .text_size(crate::scale::tpx(12.))
                            .text_color(c(text_tok))
                            .child(format!("{}: {}", t("enterprise.remote.label"), rh.line)),
                    ),
            );
        }

        // Live 5-phase Cloud Hub provisioning progress stepper (when hub reports `cloudProgress` or `cloud_progress`)
        let cp_val = if v["cloudProgress"].is_object() { &v["cloudProgress"] } else { &v["cloud_progress"] };
        if let Some(cp) = cloud_progress_view(cp_val) {
            let mut stepper = div()
                .id("ent-cloud-progress")
                .p_2()
                .bg(c("raise"))
                .border_1()
                .border_color(c(if cp.is_failed { "bad" } else { "line" }))
                .flex()
                .flex_col()
                .gap_2();
            let mut row = div().flex().flex_wrap().items_center().gap_2();
            for step in &cp.steps {
                let (dot_tok, lbl_tok) = match step.state {
                    "done" => ("ok", "dim"),
                    "active" => ("accent", "text"),
                    "failed" => ("bad", "bad"),
                    _ => ("line", "faint"),
                };
                row = row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .child(div().size(px(7.)).flex_shrink_0().bg(c(dot_tok)))
                        .child(
                            div()
                                .text_size(crate::scale::tpx(11.))
                                .text_color(c(lbl_tok))
                                .child(t(step.label_key)),
                        ),
                );
            }
            if !cp.elapsed_label.is_empty() {
                row = row.child(
                    div()
                        .ml_auto()
                        .text_size(crate::scale::tpx(11.))
                        .text_color(c("faint"))
                        .child(cp.elapsed_label.clone()),
                );
            }
            stepper = stepper.child(row);
            if !cp.error.is_empty() {
                stepper = stepper.child(
                    div()
                        .text_size(crate::scale::tpx(12.))
                        .text_color(c("bad"))
                        .child(trs(&cp.error)),
                );
            }
            if cp.can_retry {
                let act = cp.retry_action.clone();
                let val = cp.retry_value.clone();
                stepper = stepper.child(
                    div().flex().gap_2().child(button(cx, light, "ent-cloud-retry".into(), &t("cloud.onboard.retry"), true, false, move |this, cx| {
                        let _ = this.tx.try_send(Command::Action(act.clone(), val.clone()));
                        cx.notify();
                    })),
                );
            }
            card = card.child(stepper);
        }

        // Action buttons
        let signout_label = if st.armed_signout { t("enterprise.signout.confirm") } else { t("enterprise.signout") };
        let mut btns = div()
            .pt_1()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(button(cx, light, "ent-sync-now".into(), &t("enterprise.sync.now"), true, false, |this, cx| {
                sync_now(this);
                cx.notify();
            }))
            .child(button(cx, light, "ent-refresh".into(), &t("enterprise.refresh"), false, false, |this, cx| {
                ask(this, json!({"op": "refresh"}));
                cx.notify();
            }));
        if let Some(ref rh) = rh_disp {
            if rh.can_wake {
                let wake_lbl = if rh.is_sleeping { t("cloud.onboard.wake") } else { t("cloud.onboard.reconnect") };
                let vm_id = rh.vm_id.clone();
                btns = btns.child(button(cx, light, "ent-remote-wake".into(), &wake_lbl, false, false, move |this, cx| {
                    if !vm_id.is_empty() {
                        let _ = this.tx.try_send(Command::Action("enterprise-vm-connect".into(), vm_id.clone()));
                    } else {
                        ask(this, json!({"op": "refresh"}));
                    }
                    cx.notify();
                }));
            }
        }
        if let Some(ref al) = autolink {
            if al.can_reconnect {
                let lbl = t(if al.is_unlinked { "enterprise.autolink.link" } else { "enterprise.autolink.reconnect" });
                btns = btns.child(button(cx, light, "ent-autolink-reconnect".into(), &lbl, false, false, |this, cx| {
                    autolink_reconnect(this);
                    cx.notify();
                }));
            }
            if al.can_unlink {
                btns = btns.child(button(cx, light, "ent-autolink-unlink".into(), &t("enterprise.autolink.unlink"), false, false, |this, cx| {
                    autolink_unlink(this);
                    cx.notify();
                }));
            }
        }
        btns = btns.child(button(cx, light, "ent-signout".into(), &signout_label, false, st.armed_signout, |this, cx| {
            press_signout(this);
            cx.notify();
        }));
        card = card.child(btns);
    } else {
        card = card.child(
            div()
                .text_size(crate::scale::tpx(12.))
                .text_color(c("dim"))
                .child(t("enterprise.subtitle")),
        );

        // Server URL + optional org slug inputs
        if let Some(url_in) = &st.url_input {
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(t("enterprise.url.label")))
                    .child(div().w_full().h(crate::scale::tpx(32.)).px_3().flex().items_center().bg(c("bg")).border_1().border_color(c("line")).child(url_in.clone())),
            );
        }
        if let Some(org_in) = &st.org_input {
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(t("enterprise.org.optional")))
                    .child(div().w_full().h(crate::scale::tpx(32.)).px_3().flex().items_center().bg(c("bg")).border_1().border_color(c("line")).child(org_in.clone())),
            );
        }

        if waiting {
            let mut wait_box = div()
                .pt_1()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(t("enterprise.signin.waiting")));
            if let Some(paste_in) = &st.paste_input {
                wait_box = wait_box.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().min_w_0().h(crate::scale::tpx(32.)).px_3().flex().items_center().bg(c("raise")).border_1().border_color(c("line")).child(paste_in.clone()))
                        .child(button(cx, light, "ent-paste-ok".into(), &t("enterprise.paste.finish"), true, false, |this, cx| submit_paste(this, cx)))
                        .child(button(cx, light, "ent-cancel".into(), &t("enterprise.cancel"), false, false, |this, cx| {
                            cancel_signin(this);
                            cx.notify();
                        })),
                );
            }
            card = card.child(wait_box);
        } else {
            let adv_label = if st.show_token { t("enterprise.token.hide") } else { t("enterprise.token.advanced") };
            card = card.child(
                div()
                    .pt_1()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(button(cx, light, "ent-signin-browser".into(), &t("enterprise.signin.browser"), true, false, |this, cx| {
                        start_browser_signin(this, cx);
                        cx.notify();
                    }))
                    .child(button(cx, light, "ent-toggle-token".into(), &adv_label, false, false, |this, cx| {
                        this.screens.acct.enterprise.show_token = !this.screens.acct.enterprise.show_token;
                        cx.notify();
                    })),
            );

            if st.show_token {
                if let Some(tok_in) = &st.token_input {
                    card = card.child(
                        div()
                            .pt_1()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().h(crate::scale::tpx(32.)).px_3().flex().items_center().bg(c("raise")).border_1().border_color(c("line")).child(tok_in.clone()))
                            .child(button(cx, light, "ent-connect-token".into(), &t("enterprise.token.connect"), false, false, |this, cx| submit_token(this, cx))),
                    );
                }
            }
        }
    }

    vec![card.into_any_element()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn loopback_classifier_validates_host_and_path() {
        let ok = "GET /oauth/enterprise?state=abc&code=t1.xyz HTTP/1.1\r\nHost: 127.0.0.1:49152\r\n\r\n";
        assert_eq!(classify(ok, 49152), Some("http://127.0.0.1:49152/oauth/enterprise?state=abc&code=t1.xyz".into()));

        let bad_host = "GET /oauth/enterprise?state=abc&code=t1.xyz HTTP/1.1\r\nHost: evil.example:49152\r\n\r\n";
        assert_eq!(classify(bad_host, 49152), None);

        let bad_path = "GET /other?state=abc&code=t1.xyz HTTP/1.1\r\nHost: 127.0.0.1:49152\r\n\r\n";
        assert_eq!(classify(bad_path, 49152), None);

        let no_query = "GET /oauth/enterprise HTTP/1.1\r\nHost: 127.0.0.1:49152\r\n\r\n";
        assert_eq!(classify(no_query, 49152), None);

        let bad_ctrl = "GET /oauth/enterprise?state=a\x00b&code=1 HTTP/1.1\r\nHost: 127.0.0.1:49152\r\n\r\n";
        assert_eq!(classify(bad_ctrl, 49152), None);
    }

    #[test]
    fn safe_auth_url_enforces_https_or_loopback_and_blocks_userinfo_and_control_chars() {
        assert!(is_safe_auth_url("https://enterprise.backplaneworks.com/oauth/authorize?client_id=bp"));
        assert!(is_safe_auth_url("http://127.0.0.1:8787/oauth/authorize?state=1"));
        assert!(is_safe_auth_url("http://localhost:8787/oauth/authorize?state=1"));
        assert!(is_safe_auth_url("http://[::1]:8787/oauth/authorize?state=1"));

        assert!(!is_safe_auth_url(""));
        assert!(!is_safe_auth_url("http://enterprise.backplaneworks.com/oauth"));
        assert!(!is_safe_auth_url("https://enterprise.backplaneworks.com@evil.example/oauth"));
        assert!(!is_safe_auth_url("http://[::1]@evil.example/oauth"));
        assert!(!is_safe_auth_url("javascript:alert(1)"));
        assert!(!is_safe_auth_url("file:///etc/passwd"));
        assert!(!is_safe_auth_url("https://enterprise.backplaneworks.com/a\nb"));
    }

    #[test]
    fn cloud_progress_view_tracks_all_five_phases_elapsed_time_and_retry_recovery() {
        assert_eq!(cloud_progress_view(&json!(null)), None);
        assert_eq!(cloud_progress_view(&json!({})), None);

        let booting = cloud_progress_view(&json!({
            "phase": "booting",
            "startedMs": 1_000_000,
            "phaseMs": 1_018_500,
        })).unwrap();
        assert_eq!(booting.steps.len(), 5);
        assert_eq!(booting.steps[0].state, "done");
        assert_eq!(booting.steps[1].state, "done");
        assert_eq!(booting.steps[2].state, "active");
        assert_eq!(booting.steps[3].state, "todo");
        assert_eq!(booting.steps[4].state, "todo");
        assert_eq!(booting.elapsed_label, "18s");
        assert!(!booting.is_ready && !booting.is_failed && !booting.can_retry);

        let failed = cloud_progress_view(&json!({
            "phase": "failed",
            "failed_phase": "pairing",
            "startedMs": 1_000_000,
            "phaseMs": 1_065_000,
            "error": "Pairing timed out waiting for Cloud Hub",
            "retry": true,
            "retry_action": "enterprise-vm-connect",
            "retry_value": "vm-42",
        })).unwrap();
        assert!(failed.is_failed && failed.can_retry);
        assert_eq!(failed.steps[2].state, "done");
        assert_eq!(failed.steps[3].state, "failed");
        assert_eq!(failed.steps[4].state, "todo");
        assert_eq!(failed.elapsed_label, "1m 05s");
        assert_eq!(failed.retry_action, "enterprise-vm-connect");
        assert_eq!(failed.retry_value, "vm-42");

        let ready = cloud_progress_view(&json!({"phase": "ready", "startedMs": 1000, "phaseMs": 42_000})).unwrap();
        assert!(ready.is_ready);
        assert!(ready.steps.iter().all(|s| s.state == "done"));
        assert_eq!(ready.elapsed_label, "41s");

        // Exact host `cloudProgress` contract: failedStep + elapsedMs + explicit action (empty action disables retry)
        let no_perm = cloud_progress_view(&json!({
            "phase": "failed",
            "failedStep": 1,
            "elapsedMs": 4200,
            "error": "Ask an admin to create a Cloud Hub.",
            "action": "",
            "actionValue": "",
        })).unwrap();
        assert!(no_perm.is_failed && !no_perm.can_retry);
        assert_eq!(no_perm.steps[0].state, "done");
        assert_eq!(no_perm.steps[1].state, "failed");
        assert_eq!(no_perm.elapsed_label, "4s");

        let wake_act = cloud_progress_view(&json!({
            "phase": "failed",
            "failedStep": 2,
            "elapsedMs": 22_000,
            "error": "Wake timed out.",
            "action": "enterprise-vm-connect",
            "actionValue": "vm-99",
        })).unwrap();
        assert!(wake_act.is_failed && wake_act.can_retry);
        assert_eq!(wake_act.steps[2].state, "failed");
        assert_eq!(wake_act.retry_action, "enterprise-vm-connect");
        assert_eq!(wake_act.retry_value, "vm-99");
    }

    #[test]
    fn remote_hub_display_surfaces_sleeping_wake_on_open_and_waking_states() {
        let sleeping = remote_hub_display(&json!({
            "remote_hub": {"configured": true, "id": "vm-1", "label": "Cloud Hub", "status": "sleeping"}
        })).unwrap();
        assert!(sleeping.is_sleeping && sleeping.can_wake && !sleeping.is_busy);
        assert!(sleeping.status_text.contains("Sleeping"));
        assert_eq!(sleeping.vm_id, "vm-1");

        let waking = remote_hub_display(&json!({
            "remote_hub": {"configured": true, "label": "Cloud Hub", "status": "waking"}
        })).unwrap();
        assert!(waking.is_busy && !waking.can_wake);
        assert_eq!(waking.tone, "accent");

        let boat = remote_hub_display(&json!({
            "remote_hub": {"configured": true, "label": "boat-vm", "status": "stopped"}
        })).unwrap();
        assert!(!boat.line.to_ascii_lowercase().contains("boat"));
    }

    #[test]
    fn status_badge_and_remote_hub_line_have_no_internal_branding() {
        assert_eq!(status_badge(&json!({"connected": false})), ("enterprise.status.disconnected", "faint"));
        assert_eq!(status_badge(&json!({"connected": true, "connection_status": "connected"})), ("enterprise.status.connected", "ok"));
        assert_eq!(status_badge(&json!({"connected": true, "connection_status": "expired"})), ("enterprise.status.expired", "bad"));
        let rh = remote_hub_line(&json!({"remote_hub": {"configured": true, "label": "Cloud VM", "status": "up", "url": "https://hub.example.ts.net"}})).unwrap();
        assert!(!rh.to_ascii_lowercase().contains("boat"));
        assert!(rh.contains("Cloud VM"));
    }

    #[test]
    fn autolink_display_is_none_when_signed_out_or_the_hub_does_not_link() {
        assert_eq!(autolink_display(&json!({"connected": true})), None);
        assert_eq!(autolink_display(&json!({"connected": true, "autolink": null})), None);
        assert_eq!(autolink_display(&json!({"connected": true, "autolink": {"enabled": false, "state": "connected"}})), None);
        assert_eq!(autolink_display(&json!({"connected": false, "autolink": {"enabled": true, "state": "connected"}})), None);
    }

    #[test]
    fn autolink_display_maps_all_states_and_strips_internal_branding() {
        let mk = |st: &str, name: &str, reason: &str| {
            json!({
                "connected": true,
                "autolink": {
                    "enabled": true,
                    "state": st,
                    "machineName": name,
                    "reason": reason,
                }
            })
        };

        let conn = autolink_display(&mk("connected", "workstation", "")).unwrap();
        assert_eq!(conn.tone, "ok");
        assert!(conn.line.contains("workstation"));
        assert!(!conn.can_reconnect && conn.can_unlink && !conn.is_unlinked);

        let linking = autolink_display(&mk("linking", "", "")).unwrap();
        assert_eq!(linking.tone, "accent");
        assert!(!linking.can_reconnect && !linking.can_unlink);

        let reconn = autolink_display(&mk("reconnecting", "desk", "tunnel closed")).unwrap();
        assert_eq!(reconn.tone, "warn");
        assert!(reconn.line.contains("desk") && reconn.line.contains("tunnel closed"));
        assert!(reconn.can_reconnect && reconn.can_unlink);

        let idle = autolink_display(&mk("idle", "desk", "")).unwrap();
        assert_eq!(idle.tone, "dim");
        assert!(idle.can_reconnect && !idle.can_unlink);

        let unlinked = autolink_display(&mk("unlinked", "desk", "Unlinked from web")).unwrap();
        assert_eq!(unlinked.tone, "faint");
        assert!(!unlinked.line.contains("Unlinked from web"), "the person unlinked it: no reason beside it");
        assert!(unlinked.can_reconnect && unlinked.is_unlinked && !unlinked.can_unlink);

        let unlinked_admin = autolink_display(&mk("unlinked_by_admin", "desk", "Unlinked by admin")).unwrap();
        assert_eq!(unlinked_admin.tone, "bad");
        assert!(unlinked_admin.line.contains("Unlinked by admin"));
        assert!(!unlinked_admin.can_reconnect && unlinked_admin.is_unlinked && !unlinked_admin.can_unlink);

        assert_eq!(autolink_display(&mk("disabled_on_server", "desk", "This server does not link desktops.")), None, "a server without it draws nothing");

        let expired = autolink_display(&mk("auth_expired", "desk", "")).unwrap();
        assert_eq!(expired.tone, "bad");
        assert!(!expired.can_reconnect && !expired.can_unlink);

        for st in ["conflict", "no_relay_url", "error"] {
            let err = autolink_display(&mk(st, "boat-host", "boat failed")).unwrap();
            assert_eq!(err.tone, "bad");
            assert!(err.can_reconnect);
            assert!(!err.line.to_ascii_lowercase().contains("boat"));
        }
        let clean = autolink_display(&mk("error", "boat-desk", "boat error")).unwrap();
        assert!(!clean.line.to_ascii_lowercase().contains("boat"));
        let clean_conn = autolink_display(&mk("connected", "My Boat", "")).unwrap();
        assert!(!clean_conn.line.to_ascii_lowercase().contains("boat"));
    }

    #[test]
    fn seat_tier_badge_policy_banner_and_capability_checks_are_fail_closed_with_zero_boat_branding() {
        // Disconnected: no badge, no banner, capability check passes.
        assert_eq!(seat_tier_badge(&json!({"connected": false})), None);
        assert_eq!(policy_banner(&json!({"connected": false})), None);
        assert!(check_capability(&json!({"connected": false}), "tools.shell.exec").is_ok());

        // Bot-Only seat tier with effort cap, ZDR, and hard-denies.
        let bot_view = json!({
            "connected": true,
            "seat_tier": "bot_only",
            "policy": {
                "enforced": true,
                "status": "active",
                "seatTier": "bot_only",
                "zdrRequired": true,
                "privilegeDropped": false,
                "allowedCapabilities": ["ai.llm.use", "compute.bots.operate", "boards.read"],
                "deniedCapabilities": [
                    {"id": "tools.shell.exec", "label": "Shell & Command Execution", "source": "seat_tier", "orgHardDenied": false, "seatTierBlocked": true, "explanation": "Requires Enterprise Full seat tier."},
                    {"id": "machines.pair", "label": "Machine Pairing", "source": "seat_tier", "orgHardDenied": false, "seatTierBlocked": true, "explanation": "Requires Enterprise Full seat tier."},
                    {"id": "ai.models.external_providers", "label": "External Hosted LLM Providers", "source": "org_hard_deny", "orgHardDenied": true, "seatTierBlocked": false, "explanation": "Denied by organization hard-deny policy."}
                ],
                "constraints": { "maxEffort": "medium" }
            },
            "autolink": { "enabled": true, "state": "unlinked", "machineName": "workstation", "reason": "" }
        });
        assert_eq!(seat_tier_badge(&bot_view), Some(("enterprise.seat.botonly", "warn")));
        let banner = policy_banner(&bot_view).unwrap();
        assert_eq!(banner.tone, "warn");
        assert!(!banner.detail.to_ascii_lowercase().contains("boat"));
        assert!(banner.restrictions.iter().any(|r| r.contains("medium")));
        assert!(check_capability(&bot_view, "ai.llm.use").is_ok());
        assert!(check_capability(&bot_view, "tools.shell.exec").is_err());
        // Autolink reconnect is blocked when machines.pair is denied.
        let al = autolink_display(&bot_view).unwrap();
        assert!(!al.can_reconnect);

        // Revoked session fails closed.
        let revoked_view = json!({
            "connected": true,
            "connection_status": "expired",
            "policy": { "enforced": true, "status": "revoked", "error": "HTTP 401" }
        });
        let rev_banner = policy_banner(&revoked_view).unwrap();
        assert_eq!(rev_banner.tone, "bad");
        assert!(check_capability(&revoked_view, "ai.llm.use").is_err());

        // Enterprise Full with privilege drop notice.
        let drop_view = json!({
            "connected": true,
            "seat_tier": "enterprise_full",
            "policy": {
                "enforced": true,
                "status": "active",
                "seatTier": "enterprise_full",
                "privilegeDropped": true,
                "privilegeDropNote": "Your organization permissions were tightened.",
                "allowedCapabilities": ["ai.llm.use"],
                "deniedCapabilities": [],
                "constraints": {}
            }
        });
        assert_eq!(seat_tier_badge(&drop_view), Some(("enterprise.seat.full", "accent")));
        let drop_banner = policy_banner(&drop_view).unwrap();
        assert_eq!(drop_banner.tone, "warn");
        assert!(drop_banner.detail.contains("tightened"));
    }
}
