//! Canonical Enterprise state and policy-denial copy for desktop screens (`Settings → Enterprise`,
//! Team, Libraries, Orders, Home).
//!
//! Speaks the hub's `enterprise` RPC answer shape (`native/host/src/enterprise/client.rs`):
//! `{state, message, fetched_at, http, data}` where `state` is one of
//! `ok | signed_out | offline | not_allowed | not_offered | error`,
//! as well as the top-level account `connection_status`
//! (`checking | connected | expired | not_allowed | offline | error | disconnected`).
//!
//! The exact same wording rules live in `mobile/ios/Backplane/EnterpriseTeamView.swift`
//! (`EnterpriseTeamModel`) so desktop, iOS, and Android show identical states and
//! `"Not allowed by <org>"` copy.
use super::kit;
use crate::{i18n::t, scale::tpx, theme};
use gpui::{prelude::*, *};
use serde_json::Value;

/// Area-level state returned by `enterprise` RPC `<area>.<verb>` calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AreaState {
    Ok,
    SignedOut,
    Offline,
    NotAllowed,
    NotOffered,
    Error,
}

impl AreaState {
    pub fn parse(s: &str) -> Self {
        match s {
            "ok" => Self::Ok,
            "signed_out" => Self::SignedOut,
            "offline" => Self::Offline,
            "not_allowed" => Self::NotAllowed,
            "not_offered" => Self::NotOffered,
            _ => Self::Error,
        }
    }
}

/// Parsed response from an `enterprise` RPC `<area>.<verb>` call.
#[derive(Clone, Debug, PartialEq)]
pub struct AreaAnswer {
    pub op: String,
    pub org: String,
    pub state: AreaState,
    pub message: String,
    pub fetched_at: u64,
    pub http: u16,
    pub data: Value,
}

impl AreaAnswer {
    pub fn from_value(v: &Value) -> Self {
        Self {
            op: v["op"].as_str().unwrap_or("").to_string(),
            org: clean_no_boat(v["org"].as_str().unwrap_or("")),
            state: AreaState::parse(v["state"].as_str().unwrap_or("error")),
            message: clean_no_boat(v["message"].as_str().unwrap_or("")),
            fetched_at: v["fetched_at"].as_u64().unwrap_or(0),
            http: v["http"].as_u64().unwrap_or(0) as u16,
            data: v["data"].clone(),
        }
    }

    pub fn has_data(&self) -> bool {
        !self.data.is_null()
    }
}

/// Display-ready state banner derived purely from hub data (clients decide nothing).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateNotice {
    pub headline: String,
    pub detail: String,
    /// Theme color token: `"bad"`, `"warn"`, or `"dim"`.
    pub tone: &'static str,
    /// True when cached `data` should still be shown underneath this notice (e.g. `offline`).
    pub show_cached: bool,
    /// True when the screen should offer a Sign in action.
    pub show_signin: bool,
    /// True when the screen should offer a Retry/Refresh action.
    pub show_retry: bool,
}

fn clean_no_boat(s: &str) -> String {
    if s.to_ascii_lowercase().contains("boat") {
        String::new()
    } else {
        s.trim().to_string()
    }
}

/// Extract the best human-readable organization name or slug from a sanitized hub `enterprise` view.
pub fn org_label(enterprise_view: &Value) -> Option<String> {
    let candidates = [
        enterprise_view["org_name"].as_str(),
        enterprise_view["organization"]["name"].as_str(),
        enterprise_view["policy"]["orgName"].as_str(),
        enterprise_view["org"].as_str(),
        enterprise_view["policy"]["org"].as_str(),
    ];
    for c in candidates.into_iter().flatten() {
        let cleaned = clean_no_boat(c);
        if !cleaned.is_empty() {
            return Some(cleaned);
        }
    }
    None
}

/// Canonical `"Not allowed by <org>"` copy shared across desktop and mobile clients.
///
/// Appends `detail` when it adds specific context beyond the generic refusal sentence.
pub fn not_allowed_line(org: Option<&str>, detail: &str) -> String {
    let org_clean = org.map(clean_no_boat).filter(|s| !s.is_empty());
    let base = match org_clean {
        Some(name) => format!("Not allowed by {name}"), // i18n-ok: canonical cross-client Enterprise refusal line
        None => "Not allowed by your organization".to_string(), // i18n-ok: canonical cross-client Enterprise refusal line
    };
    let extra = clean_no_boat(detail);
    let generic = extra.eq_ignore_ascii_case("your organization does not allow this for your account.")
        || extra.eq_ignore_ascii_case("not allowed by your organization")
        || extra.eq_ignore_ascii_case(&base);
    if extra.is_empty() || generic {
        base
    } else {
        format!("{base}: {extra}") // i18n-ok: joins canonical refusal prefix with server policy detail
    }
}

/// Compact relative age for cached offline data (`fetched_at` in ms).
pub fn format_age(fetched_at_ms: u64, now_ms: u64) -> String {
    if fetched_at_ms == 0 || now_ms <= fetched_at_ms {
        return "just now".to_string(); // i18n-ok: compact relative age token
    }
    let secs = (now_ms - fetched_at_ms) / 1000;
    if secs < 60 {
        "just now".to_string() // i18n-ok: compact relative age token
    } else if secs < 3600 {
        format!("{}m ago", secs / 60) // i18n-ok: compact relative age token
    } else if secs < 86_400 {
        format!("{}h ago", secs / 3600) // i18n-ok: compact relative age token
    } else {
        format!("{}d ago", secs / 86_400) // i18n-ok: compact relative age token
    }
}

/// Build the canonical state banner for an `enterprise` RPC `<area>.<verb>` answer.
/// Returns `None` for a normal `ok` answer (HTTP != 202).
pub fn notice_for_answer(ans: &AreaAnswer, org: Option<&str>, now_ms: u64) -> Option<StateNotice> {
    match ans.state {
        AreaState::Ok => {
            if ans.http == 202 {
                let detail = if ans.message.is_empty() {
                    "This request was accepted and is waiting for organization approval.".to_string() // i18n-ok: canonical Enterprise 202 state copy
                } else {
                    ans.message.clone()
                };
                Some(StateNotice {
                    headline: "Waiting for approval".to_string(), // i18n-ok: canonical Enterprise 202 state copy
                    detail,
                    tone: "warn",
                    show_cached: ans.has_data(),
                    show_signin: false,
                    show_retry: false,
                })
            } else {
                None
            }
        }
        AreaState::SignedOut => {
            let expired = ans.http == 401
                || ans.message.to_ascii_lowercase().contains("ended")
                || ans.message.to_ascii_lowercase().contains("expired");
            let headline = if expired {
                t("enterprise.status.expired")
            } else {
                t("enterprise.status.disconnected")
            };
            let detail = if !ans.message.is_empty() {
                ans.message.clone()
            } else if expired {
                "Your Enterprise sign-in has ended. Sign in again.".to_string() // i18n-ok: matches host enterprise/client.rs EXPIRED
            } else {
                "Sign in to Backplane Enterprise to see this.".to_string() // i18n-ok: matches host enterprise/client.rs SIGNED_OUT
            };
            Some(StateNotice {
                headline,
                detail,
                tone: if expired { "bad" } else { "dim" },
                show_cached: false,
                show_signin: true,
                show_retry: false,
            })
        }
        AreaState::Offline => {
            let base = if !ans.message.is_empty() {
                ans.message.clone()
            } else {
                "The Enterprise server did not answer.".to_string() // i18n-ok: matches host enterprise/client.rs OFFLINE
            };
            let detail = if ans.has_data() && ans.fetched_at > 0 {
                let age = format_age(ans.fetched_at, now_ms);
                format!("{base} Showing saved data from {age}.") // i18n-ok: canonical offline cache notice
            } else {
                base
            };
            Some(StateNotice {
                headline: t("enterprise.remote.offline"),
                detail,
                tone: "warn",
                show_cached: ans.has_data(),
                show_signin: false,
                show_retry: true,
            })
        }
        AreaState::NotAllowed => {
            let effective_org = if !ans.org.is_empty() { Some(ans.org.as_str()) } else { org };
            Some(StateNotice {
                headline: not_allowed_line(effective_org, ""),
                detail: not_allowed_line(effective_org, &ans.message),
                tone: "bad",
                show_cached: false,
                show_signin: false,
                show_retry: false,
            })
        }
        AreaState::NotOffered => Some(StateNotice {
            headline: "Not available on this server".to_string(), // i18n-ok: canonical Enterprise not_offered state copy
            detail: if !ans.message.is_empty() {
                ans.message.clone()
            } else {
                "This Enterprise server does not offer this yet.".to_string() // i18n-ok: matches host enterprise/client.rs NOT_OFFERED
            },
            tone: "dim",
            show_cached: false,
            show_signin: false,
            show_retry: false,
        }),
        AreaState::Error => Some(StateNotice {
            headline: t("enterprise.status.error"),
            detail: if !ans.message.is_empty() {
                ans.message.clone()
            } else {
                "The Enterprise server could not complete this request.".to_string() // i18n-ok: canonical Enterprise error fallback
            },
            tone: "bad",
            show_cached: ans.has_data(),
            show_signin: false,
            show_retry: true,
        }),
    }
}

/// Build a canonical notice for the hub's top-level `enterprise` status view
/// (`connection_status = checking | connected | expired | not_allowed | offline | error | disconnected`).
pub fn notice_for_connection(view: &Value) -> Option<StateNotice> {
    let connected = view["connected"] == true;
    let status = view["connection_status"].as_str().unwrap_or(if connected { "connected" } else { "disconnected" });
    let msg = clean_no_boat(view["connection_error"].as_str().or_else(|| view["error"].as_str()).unwrap_or(""));
    let org = org_label(view);
    match status {
        "connected" | "checking" => None,
        "disconnected" => Some(StateNotice {
            headline: t("enterprise.status.disconnected"),
            detail: if msg.is_empty() {
                "Sign in to Backplane Enterprise to see this.".to_string() // i18n-ok: matches host enterprise/client.rs SIGNED_OUT
            } else {
                msg
            },
            tone: "dim",
            show_cached: false,
            show_signin: true,
            show_retry: false,
        }),
        "expired" => Some(StateNotice {
            headline: t("enterprise.status.expired"),
            detail: if msg.is_empty() {
                "Your Enterprise sign-in has ended. Sign in again.".to_string() // i18n-ok: matches host enterprise/client.rs EXPIRED
            } else {
                msg
            },
            tone: "bad",
            show_cached: false,
            show_signin: true,
            show_retry: false,
        }),
        "not_allowed" => Some(StateNotice {
            headline: not_allowed_line(org.as_deref(), ""),
            detail: not_allowed_line(org.as_deref(), &msg),
            tone: "bad",
            show_cached: false,
            show_signin: false,
            show_retry: false,
        }),
        "offline" => Some(StateNotice {
            headline: t("enterprise.remote.offline"),
            detail: if msg.is_empty() {
                "The Enterprise server did not answer.".to_string() // i18n-ok: matches host enterprise/client.rs OFFLINE
            } else {
                msg
            },
            tone: "warn",
            show_cached: true,
            show_signin: false,
            show_retry: true,
        }),
        _ => Some(StateNotice {
            headline: t("enterprise.status.error"),
            detail: if msg.is_empty() {
                "The Enterprise server could not complete this request.".to_string() // i18n-ok: canonical Enterprise error fallback
            } else {
                msg
            },
            tone: "bad",
            show_cached: false,
            show_signin: false,
            show_retry: true,
        }),
    }
}

/// Org-aware capability check returning canonical `"Not allowed by <org>: <detail>"` wording
/// when a capability is denied by organization policy.
pub fn check_capability_with_org(v: &Value, cap_id: &str) -> Result<(), String> {
    if v["connected"] != true {
        return Ok(());
    }
    let pol = &v["policy"];
    if !pol.is_object() || pol["enforced"] != true {
        return Ok(());
    }
    match pol["status"].as_str().unwrap_or("") {
        "revoked" => return Err(t("enterprise.policy.revoked")),
        "invalid" => return Err(t("enterprise.policy.invalid")),
        "unverified" => return Err(t("enterprise.policy.unverified")),
        "active" => {}
        _ => return Err(t("enterprise.policy.invalid")),
    }
    let org = org_label(v);
    if let Some(denied) = pol["deniedCapabilities"].as_array() {
        if let Some(entry) = denied.iter().find(|d| d["id"].as_str() == Some(cap_id)) {
            let expl = clean_no_boat(entry["explanation"].as_str().unwrap_or(""));
            let label = clean_no_boat(entry["label"].as_str().unwrap_or(cap_id));
            let reason = if !expl.is_empty() {
                format!("{label} ({expl})") // i18n-ok: joins server capability label and explanation
            } else {
                label
            };
            return Err(not_allowed_line(org.as_deref(), &reason));
        }
    }
    if let Some(allowed) = pol["allowedCapabilities"].as_array() {
        if !allowed.iter().any(|c| c.as_str() == Some(cap_id)) {
            return Err(not_allowed_line(org.as_deref(), cap_id));
        }
    }
    Ok(())
}

/// Render a `StateNotice` using the 0.18.0 UI kit (`kit::well`, square corners, theme tokens).
pub fn render_state_banner(light: bool, id: &'static str, notice: &StateNotice) -> Stateful<Div> {
    let accent = theme::color(light, notice.tone);
    let dim = theme::color(light, "dim");
    let show_detail = !notice.detail.is_empty() && notice.detail != notice.headline;
    kit::well(
        light,
        div()
            .id(id)
            .w_full()
            .px(px(10.))
            .py(px(8.))
            .border_l_2()
            .border_color(accent)
            .flex()
            .flex_col()
            .gap(px(3.)),
    )
    .child(
        div()
            .text_size(tpx(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(accent)
            .child(notice.headline.clone()),
    )
    .when(show_detail, |d| {
        d.child(div().text_size(tpx(11.5)).text_color(dim).child(notice.detail.clone()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn not_allowed_line_uses_org_and_deduplicates_generic_message() {
        assert_eq!(not_allowed_line(Some("Acme Hardware"), ""), "Not allowed by Acme Hardware");
        assert_eq!(
            not_allowed_line(Some("Acme Hardware"), "Your organization does not allow this for your account."),
            "Not allowed by Acme Hardware"
        );
        assert_eq!(
            not_allowed_line(Some("Acme Hardware"), "AdminManage required"),
            "Not allowed by Acme Hardware: AdminManage required"
        );
        assert_eq!(not_allowed_line(None, ""), "Not allowed by your organization");
        assert_eq!(
            not_allowed_line(Some("Acme"), "Boat feature blocked"),
            "Not allowed by Acme"
        );
    }

    #[test]
    fn org_label_prefers_human_name_then_slug() {
        assert_eq!(org_label(&json!({"org_name": "Acme Corp", "org": "acme"})).as_deref(), Some("Acme Corp"));
        assert_eq!(org_label(&json!({"org": "acme"})).as_deref(), Some("acme"));
        assert_eq!(org_label(&json!({"policy": {"orgName": "Lab 7"}})).as_deref(), Some("Lab 7"));
        assert_eq!(org_label(&json!({})), None);
    }

    #[test]
    fn notice_for_answer_covers_all_six_states_and_202() {
        let now = 1_700_000_600_000;

        // ok 200 -> no notice
        let ok = AreaAnswer::from_value(&json!({"state": "ok", "http": 200, "data": [1]}));
        assert_eq!(notice_for_answer(&ok, Some("Acme"), now), None);

        // ok 202 -> waiting for approval
        let wait = AreaAnswer::from_value(&json!({"state": "ok", "http": 202, "data": {"id": "o1"}}));
        let n = notice_for_answer(&wait, Some("Acme"), now).unwrap();
        assert_eq!(n.headline, "Waiting for approval");
        assert_eq!(n.tone, "warn");
        assert!(n.show_cached);

        // signed_out (no creds) vs expired (401)
        let out = AreaAnswer::from_value(&json!({"state": "signed_out", "http": 0, "message": ""}));
        let n = notice_for_answer(&out, Some("Acme"), now).unwrap();
        assert_eq!(n.tone, "dim");
        assert!(n.show_signin);

        let exp = AreaAnswer::from_value(&json!({"state": "signed_out", "http": 401, "message": "Your Enterprise sign-in has ended. Sign in again."}));
        let n = notice_for_answer(&exp, Some("Acme"), now).unwrap();
        assert_eq!(n.tone, "bad");
        assert!(n.show_signin);

        // offline with cached data keeps showing data + age
        let off = AreaAnswer::from_value(&json!({
            "state": "offline",
            "http": 503,
            "fetched_at": now - 180_000,
            "message": "The Enterprise server did not answer.",
            "data": [{"id": "m1"}]
        }));
        let n = notice_for_answer(&off, Some("Acme"), now).unwrap();
        assert_eq!(n.tone, "warn");
        assert!(n.show_cached);
        assert!(n.show_retry);
        assert!(n.detail.contains("3m ago"), "detail was: {}", n.detail);

        // not_allowed uses canonical "Not allowed by <org>"
        let denied = AreaAnswer::from_value(&json!({
            "state": "not_allowed",
            "http": 403,
            "message": "Admin role required"
        }));
        let n = notice_for_answer(&denied, Some("Acme"), now).unwrap();
        assert_eq!(n.headline, "Not allowed by Acme");
        assert_eq!(n.detail, "Not allowed by Acme: Admin role required");
        assert_eq!(n.tone, "bad");
        assert!(!n.show_cached);

        // not_offered
        let no = AreaAnswer::from_value(&json!({"state": "not_offered", "http": 404}));
        let n = notice_for_answer(&no, Some("Acme"), now).unwrap();
        assert_eq!(n.headline, "Not available on this server");
        assert_eq!(n.tone, "dim");

        // error
        let err = AreaAnswer::from_value(&json!({"state": "error", "http": 500, "message": "boom"}));
        let n = notice_for_answer(&err, Some("Acme"), now).unwrap();
        assert_eq!(n.tone, "bad");
        assert!(n.show_retry);
        assert_eq!(n.detail, "boom");
    }

    #[test]
    fn notice_for_connection_handles_all_statuses() {
        assert_eq!(notice_for_connection(&json!({"connected": true, "connection_status": "connected"})), None);
        assert_eq!(notice_for_connection(&json!({"connected": true, "connection_status": "checking"})), None);

        let n = notice_for_connection(&json!({"connected": true, "connection_status": "not_allowed", "org_name": "Acme"})).unwrap();
        assert_eq!(n.headline, "Not allowed by Acme");
        assert_eq!(n.tone, "bad");

        let n = notice_for_connection(&json!({"connected": true, "connection_status": "offline"})).unwrap();
        assert_eq!(n.tone, "warn");
        assert!(n.show_retry);

        let n = notice_for_connection(&json!({"connected": true, "connection_status": "expired"})).unwrap();
        assert_eq!(n.tone, "bad");
        assert!(n.show_signin);
    }

    #[test]
    fn check_capability_with_org_formats_canonical_denial() {
        let view = json!({
            "connected": true,
            "org_name": "Acme Hardware",
            "policy": {
                "enforced": true,
                "status": "active",
                "deniedCapabilities": [
                    {"id": "ai.models.external_providers", "label": "External Providers", "explanation": "Self-hosted only"}
                ],
                "allowedCapabilities": ["kicad.view"]
            }
        });
        assert!(check_capability_with_org(&view, "kicad.view").is_ok());
        assert_eq!(
            check_capability_with_org(&view, "ai.models.external_providers").unwrap_err(),
            "Not allowed by Acme Hardware: External Providers (Self-hosted only)"
        );
        assert_eq!(
            check_capability_with_org(&view, "orders.approve").unwrap_err(),
            "Not allowed by Acme Hardware: orders.approve"
        );
    }

    #[test]
    fn format_age_buckets() {
        let now = 10_000_000_000;
        assert_eq!(format_age(0, now), "just now");
        assert_eq!(format_age(now - 30_000, now), "just now");
        assert_eq!(format_age(now - 120_000, now), "2m ago");
        assert_eq!(format_age(now - 7_200_000, now), "2h ago");
        assert_eq!(format_age(now - 172_800_000, now), "2d ago");
    }
}
