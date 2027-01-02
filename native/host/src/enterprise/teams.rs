//! `teams.*` of the `enterprise` RPC (see `client.rs`).
//!
//! Reads the caller's identity (`/v1/me`), organization (`/v1/admin/org`), member roster
//! (`/v1/admin/users`), open invitations (`/v1/admin/invitations`), and seat/billing summary
//! (`/v1/billing/summary`, `/v1/billing/status`) from Backplane Enterprise.
//!
//! Access rules enforced by the Enterprise server:
//! - `/v1/me` and `/v1/billing/status` are readable by any signed-in member.
//! - `/v1/admin/org`, `/v1/admin/users`, `/v1/admin/invitations` require `admin:manage` (403 for
//!   ordinary members).
//! - `/v1/billing/summary` requires `billing:manage` (403 otherwise).
//! - Member and billing mutations require an interactive browser session in the Enterprise portal
//!   (`portal.members_url`, `portal.permissions_url`, `portal.billing_url`) and are not exposed
//!   through the desktop/mobile token.
use super::client::{self, Answer, State};
use super::{read_secrets, Enterprise};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) async fn op(ent: &Arc<Enterprise>, verb: &str, _p: &Value) -> Answer {
    match verb {
        "overview" | "summary" => overview(ent).await,
        "me" => me(ent).await,
        "org" => org(ent).await,
        "members" | "list" => members(ent).await,
        "invitations" => invitations(ent).await,
        "billing" => billing(ent).await,
        "billing_status" => billing_status(ent).await,
        _ => Answer::error(format!("unknown enterprise op \"teams.{verb}\"")),
    }
}

fn portal_urls(ent: &Arc<Enterprise>) -> (String, String, String, String) {
    let base = read_secrets(&ent.hub.cfg.home)
        .map(|s| s.url.trim_end_matches('/').to_string())
        .unwrap_or_default();
    if base.is_empty() {
        return (String::new(), String::new(), String::new(), String::new());
    }
    let members = format!("{base}/#/admin/sso");
    let permissions = format!("{base}/#/admin/permissions");
    let billing = format!("{base}/#/admin/billing");
    (base, members, permissions, billing)
}

fn str_field<'a>(v: &'a Value, camel: &str, snake: &str) -> &'a str {
    v.get(camel)
        .and_then(Value::as_str)
        .or_else(|| v.get(snake).and_then(Value::as_str))
        .unwrap_or("")
}

fn opt_str_field(v: &Value, camel: &str, snake: &str) -> Value {
    match v
        .get(camel)
        .and_then(Value::as_str)
        .or_else(|| v.get(snake).and_then(Value::as_str))
    {
        Some(s) if !s.is_empty() => json!(s),
        _ => Value::Null,
    }
}

fn u64_field(v: &Value, camel: &str, snake: &str) -> u64 {
    v.get(camel)
        .and_then(Value::as_u64)
        .or_else(|| v.get(snake).and_then(Value::as_u64))
        .unwrap_or(0)
}

fn bool_field(v: &Value, camel: &str, snake: &str) -> bool {
    v.get(camel)
        .and_then(Value::as_bool)
        .or_else(|| v.get(snake).and_then(Value::as_bool))
        .unwrap_or(false)
}

fn has_permission(me_raw: &Value, perm: &str) -> bool {
    me_raw
        .get("permissions")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .any(|p| p == perm || p == "*")
        })
        .unwrap_or(false)
}

fn normalize_me(v: &Value) -> Value {
    let role = str_field(v, "role", "role");
    let auth_kind = str_field(v, "authKind", "auth_kind");
    let can_manage_team = has_permission(v, "admin:manage");
    let can_manage_billing = has_permission(v, "billing:manage");
    json!({
        "tenant_id": str_field(v, "tenantId", "tenant_id"),
        "tenant_slug": str_field(v, "tenantSlug", "tenant_slug"),
        "tenant_name": str_field(v, "tenantName", "tenant_name"),
        "user_id": str_field(v, "userId", "user_id"),
        "email": str_field(v, "email", "email"),
        "display_name": str_field(v, "displayName", "display_name"),
        "role": role,
        "seat_tier": str_field(v, "seatTier", "seat_tier"),
        "auth_kind": auth_kind,
        "scopes": v.get("scopes").cloned().unwrap_or_else(|| json!([])),
        "permissions": v.get("permissions").cloned().unwrap_or_else(|| json!([])),
        "effective_capabilities": v
            .get("effectiveCapabilities")
            .or_else(|| v.get("effective_capabilities"))
            .cloned()
            .unwrap_or_else(|| json!([])),
        "override_count": u64_field(v, "overrideCount", "override_count"),
        "can_manage_team": can_manage_team,
        "can_manage_billing": can_manage_billing,
        "can_view_approvals": bool_field(v, "canViewApprovals", "can_view_approvals"),
    })
}

fn normalize_org(v: &Value) -> Value {
    json!({
        "id": str_field(v, "id", "id"),
        "name": str_field(v, "name", "name"),
        "slug": str_field(v, "slug", "slug"),
        "active_seats": u64_field(v, "activeSeats", "active_seats"),
        "created_at": str_field(v, "createdAt", "created_at"),
    })
}

fn normalize_member(v: &Value) -> Value {
    json!({
        "id": str_field(v, "id", "id"),
        "email": str_field(v, "email", "email"),
        "display_name": str_field(v, "displayName", "display_name"),
        "role": str_field(v, "role", "role"),
        "status": str_field(v, "status", "status"),
        "seat_tier": str_field(v, "seatTier", "seat_tier"),
        "override_count": u64_field(v, "overrideCount", "override_count"),
        "has_allow_overrides": bool_field(v, "hasAllowOverrides", "has_allow_overrides"),
        "has_deny_overrides": bool_field(v, "hasDenyOverrides", "has_deny_overrides"),
        "last_login_at": opt_str_field(v, "lastLoginAt", "last_login_at"),
        "created_at": str_field(v, "createdAt", "created_at"),
    })
}

fn normalize_invitation(v: &Value) -> Value {
    json!({
        "id": str_field(v, "id", "id"),
        "email": str_field(v, "email", "email"),
        "role": str_field(v, "role", "role"),
        "status": str_field(v, "status", "status"),
        "expires_at": str_field(v, "expiresAt", "expires_at"),
        "created_at": str_field(v, "createdAt", "created_at"),
    })
}

fn normalize_billing_summary(v: &Value) -> Value {
    let vm_hours = v
        .get("vmHoursThisCycle")
        .or_else(|| v.get("vm_hours_this_cycle"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let invoice_usd = v
        .get("estimatedInvoiceUsd")
        .or_else(|| v.get("estimated_invoice_usd"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    json!({
        "plan_name": str_field(v, "planName", "plan_name"),
        "seats_active": u64_field(v, "seatsActive", "seats_active"),
        "seats_included": u64_field(v, "seatsIncluded", "seats_included"),
        "vm_hours_this_cycle": vm_hours,
        "estimated_invoice_usd": invoice_usd,
        "stripe_customer_linked": bool_field(v, "stripeCustomerLinked", "stripe_customer_linked"),
        "subscription_status": str_field(v, "subscriptionStatus", "subscription_status"),
        "current_period_end": opt_str_field(v, "currentPeriodEnd", "current_period_end"),
    })
}

fn normalize_billing_status(v: &Value) -> Value {
    json!({
        "enforced": bool_field(v, "enforced", "enforced"),
        "entitlement": v.get("entitlement").cloned().unwrap_or(Value::Null),
        "can_write": bool_field(v, "canWrite", "can_write"),
        "can_run_compute": bool_field(v, "canRunCompute", "can_run_compute"),
        "can_manage": bool_field(v, "canManage", "can_manage"),
        "plan": opt_str_field(v, "plan", "plan"),
    })
}

fn member_counts(items: &[Value]) -> (u64, u64, u64, u64, u64) {
    let (mut active, mut invited, mut suspended, mut full_seats, mut bot_seats) = (0, 0, 0, 0, 0);
    for m in items {
        let st = m["status"].as_str().unwrap_or("");
        match st {
            "active" => active += 1,
            "invited" => invited += 1,
            "suspended" => suspended += 1,
            _ => {}
        }
        if st == "active" {
            match m["seat_tier"].as_str().unwrap_or("") {
                "bot_only" => bot_seats += 1,
                _ => full_seats += 1,
            }
        }
    }
    (active, invited, suspended, full_seats, bot_seats)
}

fn section_list(ans: &Answer, items: Vec<Value>) -> Value {
    json!({
        "state": ans.state.as_str(),
        "message": ans.message,
        "fetched_at": ans.fetched_at,
        "items": items,
    })
}

async fn me(ent: &Arc<Enterprise>) -> Answer {
    client::get(ent, "/v1/me").await.map(|v| normalize_me(&v))
}

async fn org(ent: &Arc<Enterprise>) -> Answer {
    client::get(ent, "/v1/admin/org").await.map(|v| normalize_org(&v))
}

async fn members(ent: &Arc<Enterprise>) -> Answer {
    let (_, members_url, _, _) = portal_urls(ent);
    client::get(ent, "/v1/admin/users").await.map(|v| {
        let items: Vec<Value> = v
            .as_array()
            .map(|a| a.iter().map(normalize_member).collect())
            .unwrap_or_default();
        let (active, invited, suspended, full_seats, bot_seats) = member_counts(&items);
        json!({
            "members": items,
            "counts": {
                "total": items.len(),
                "active": active,
                "invited": invited,
                "suspended": suspended,
                "full_seats": full_seats,
                "bot_seats": bot_seats,
            },
            "portal_url": members_url,
        })
    })
}

async fn invitations(ent: &Arc<Enterprise>) -> Answer {
    let (_, members_url, _, _) = portal_urls(ent);
    client::get(ent, "/v1/admin/invitations").await.map(|v| {
        let items: Vec<Value> = v
            .as_array()
            .map(|a| a.iter().map(normalize_invitation).collect())
            .unwrap_or_default();
        let pending_count = items.iter().filter(|i| i["status"] == "pending").count();
        json!({
            "invitations": items,
            "pending_count": pending_count,
            "portal_url": members_url,
        })
    })
}

async fn billing(ent: &Arc<Enterprise>) -> Answer {
    let (_, _, _, billing_url) = portal_urls(ent);
    client::get(ent, "/v1/billing/summary").await.map(|v| {
        let mut out = normalize_billing_summary(&v);
        out["portal_url"] = json!(billing_url);
        out
    })
}

async fn billing_status(ent: &Arc<Enterprise>) -> Answer {
    client::get(ent, "/v1/billing/status")
        .await
        .map(|v| normalize_billing_status(&v))
}

async fn overview(ent: &Arc<Enterprise>) -> Answer {
    let me_ans = client::get(ent, "/v1/me").await;
    if me_ans.state == State::SignedOut || me_ans.state == State::NotOffered {
        return me_ans;
    }
    if me_ans.data.is_null() {
        return me_ans;
    }

    let (org_ans, members_ans, invites_ans, billing_ans, bstatus_ans) = tokio::join!(
        client::get(ent, "/v1/admin/org"),
        client::get(ent, "/v1/admin/users"),
        client::get(ent, "/v1/admin/invitations"),
        client::get(ent, "/v1/billing/summary"),
        client::get(ent, "/v1/billing/status"),
    );

    // If any concurrent call observed a revoked token (401), propagate signed_out immediately.
    for a in [&org_ans, &members_ans, &invites_ans, &billing_ans, &bstatus_ans] {
        if a.state == State::SignedOut {
            return a.clone();
        }
    }

    let me_norm = normalize_me(&me_ans.data);
    let org_norm = if !org_ans.data.is_null() {
        normalize_org(&org_ans.data)
    } else {
        json!({
            "id": me_norm["tenant_id"],
            "name": me_norm["tenant_name"],
            "slug": me_norm["tenant_slug"],
            "active_seats": Value::Null,
            "created_at": "",
        })
    };

    let member_items: Vec<Value> = members_ans
        .data
        .as_array()
        .map(|a| a.iter().map(normalize_member).collect())
        .unwrap_or_default();
    let (active_from_members, invited_count, suspended_count, full_seats, bot_seats) =
        member_counts(&member_items);

    let invite_items: Vec<Value> = invites_ans
        .data
        .as_array()
        .map(|a| a.iter().map(normalize_invitation).collect())
        .unwrap_or_default();

    let billing_summary = (!billing_ans.data.is_null()).then(|| normalize_billing_summary(&billing_ans.data));
    let billing_status_norm = (!bstatus_ans.data.is_null()).then(|| normalize_billing_status(&bstatus_ans.data));

    let seats_active = billing_summary
        .as_ref()
        .and_then(|b| b["seats_active"].as_u64())
        .or_else(|| org_norm["active_seats"].as_u64())
        .or_else(|| (!members_ans.data.is_null()).then_some(active_from_members));
    let seats_included = billing_summary
        .as_ref()
        .and_then(|b| b["seats_included"].as_u64());

    let (base_url, members_url, permissions_url, billing_url) = portal_urls(ent);
    let can_edit_in_app = false;

    let seats = json!({
        "active": seats_active,
        "included": seats_included,
        "invited": (!members_ans.data.is_null()).then_some(invited_count),
        "suspended": (!members_ans.data.is_null()).then_some(suspended_count),
        "full_seats": (!members_ans.data.is_null()).then_some(full_seats),
        "bot_seats": (!members_ans.data.is_null()).then_some(bot_seats),
        "plan_name": billing_summary.as_ref().map(|b| b["plan_name"].clone()).unwrap_or(Value::Null),
        "subscription_status": billing_summary.as_ref().map(|b| b["subscription_status"].clone()).unwrap_or(Value::Null),
        "billing_enforced": billing_status_norm.as_ref().and_then(|b| b["enforced"].as_bool()),
        "entitlement": billing_status_norm.as_ref().map(|b| b["entitlement"].clone()).unwrap_or(Value::Null),
        "can_write": billing_status_norm.as_ref().and_then(|b| b["can_write"].as_bool()),
        "can_run_compute": billing_status_norm.as_ref().and_then(|b| b["can_run_compute"].as_bool()),
    });

    let data = json!({
        "me": me_norm,
        "org": org_norm,
        "seats": seats,
        "members": section_list(&members_ans, member_items),
        "invitations": section_list(&invites_ans, invite_items),
        "billing": {
            "state": billing_ans.state.as_str(),
            "message": billing_ans.message,
            "fetched_at": billing_ans.fetched_at,
            "summary": billing_summary,
            "status": billing_status_norm,
        },
        "portal": {
            "base_url": base_url,
            "members_url": members_url,
            "permissions_url": permissions_url,
            "billing_url": billing_url,
            "can_edit_in_app": can_edit_in_app,
        },
    });

    Answer {
        state: me_ans.state,
        message: me_ans.message,
        fetched_at: me_ans.fetched_at,
        http: me_ans.http,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::enterprise::{write_secrets, Secrets};
    use crate::{hub::Cfg, presenter::Canned};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};

    struct MockEnterprise {
        url: String,
        stop: Arc<AtomicBool>,
        mode: Arc<AtomicU16>, // 0 = admin ok, 1 = member (403 admin/billing), 2 = 401 expired, 3 = 503 offline, 4 = 404 not offered
    }

    impl Drop for MockEnterprise {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
        }
    }

    impl MockEnterprise {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock enterprise");
            let port = listener.local_addr().unwrap().port();
            let _ = listener.set_nonblocking(true);
            let stop = Arc::new(AtomicBool::new(false));
            let mode = Arc::new(AtomicU16::new(0));
            let stop_c = stop.clone();
            let mode_c = mode.clone();
            std::thread::spawn(move || {
                while !stop_c.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                            let mut buf = [0u8; 4096];
                            let n = stream.read(&mut buf).unwrap_or(0);
                            let req = String::from_utf8_lossy(&buf[..n]);
                            let first = req.lines().next().unwrap_or("");
                            let mut parts = first.split_whitespace();
                            let method = parts.next().unwrap_or("");
                            let path = parts.next().unwrap_or("");
                            let m = mode_c.load(Ordering::Relaxed);
                            let (status, body) = Self::route(m, method, path);
                            let resp = format!(
                                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(std::time::Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                url: format!("http://127.0.0.1:{port}"),
                stop,
                mode,
            }
        }

        fn route(mode: u16, method: &str, path: &str) -> (&'static str, String) {
            if mode == 2 {
                return ("401 Unauthorized", r#"{"error":{"code":"unauthorized","message":"token expired"}}"#.into());
            }
            if mode == 3 {
                return ("503 Service Unavailable", r#"{"error":{"code":"unavailable","message":"down"}}"#.into());
            }
            if mode == 4 {
                return ("404 Not Found", r#"{"error":{"code":"not_found","message":"not found"}}"#.into());
            }
            match (method, path) {
                ("GET", "/v1/me") => {
                    let is_admin = mode == 0;
                    let perms = if is_admin {
                        json!(["admin:manage", "billing:manage", "parts:read", "orders:read"])
                    } else {
                        json!(["parts:read", "orders:read"])
                    };
                    let role = if is_admin { "org_admin" } else { "engineer" };
                    (
                        "200 OK",
                        json!({
                            "tenantId": "11111111-1111-4111-8111-111111111111",
                            "tenantSlug": "example-org",
                            "tenantName": "Example Org",
                            "userId": "22222222-2222-4222-8222-222222222222",
                            "email": "alex@example.com",
                            "displayName": "Alex",
                            "role": role,
                            "authKind": "user_token",
                            "scopes": ["*"],
                            "permissions": perms,
                            "seatTier": "enterprise_full",
                            "effectiveCapabilities": ["parts.read"],
                            "overrideCount": 0,
                            "canViewApprovals": is_admin
                        })
                        .to_string(),
                    )
                }
                ("GET", "/v1/admin/org") if mode == 0 => (
                    "200 OK",
                    json!({
                        "id": "11111111-1111-4111-8111-111111111111",
                        "name": "Example Org",
                        "slug": "example-org",
                        "createdAt": "2026-01-01T00:00:00Z",
                        "activeSeats": 2
                    })
                    .to_string(),
                ),
                ("GET", "/v1/admin/users") if mode == 0 => (
                    "200 OK",
                    json!([
                        {
                            "id": "22222222-2222-4222-8222-222222222222",
                            "email": "alex@example.com",
                            "displayName": "Alex",
                            "role": "org_admin",
                            "status": "active",
                            "seatTier": "enterprise_full",
                            "overrideCount": 0,
                            "hasAllowOverrides": false,
                            "hasDenyOverrides": false,
                            "lastLoginAt": "2026-12-31T12:00:00Z",
                            "createdAt": "2026-01-01T00:00:00Z"
                        },
                        {
                            "id": "33333333-3333-4333-8333-333333333333",
                            "email": "sam@example.com",
                            "displayName": "Sam",
                            "role": "engineer",
                            "status": "active",
                            "seatTier": "bot_only",
                            "overrideCount": 1,
                            "hasAllowOverrides": true,
                            "hasDenyOverrides": false,
                            "lastLoginAt": null,
                            "createdAt": "2026-02-01T00:00:00Z"
                        },
                        {
                            "id": "44444444-4444-4444-8444-444444444444",
                            "email": "new@example.com",
                            "displayName": "",
                            "role": "engineer",
                            "status": "invited",
                            "seatTier": "enterprise_full",
                            "overrideCount": 0,
                            "hasAllowOverrides": false,
                            "hasDenyOverrides": false,
                            "lastLoginAt": null,
                            "createdAt": "2026-12-30T00:00:00Z"
                        }
                    ])
                    .to_string(),
                ),
                ("GET", "/v1/admin/invitations") if mode == 0 => (
                    "200 OK",
                    json!([
                        {
                            "id": "55555555-5555-4555-8555-555555555555",
                            "email": "new@example.com",
                            "role": "engineer",
                            "status": "pending",
                            "expiresAt": "2027-01-09T00:00:00Z",
                            "createdAt": "2027-01-02T00:00:00Z"
                        }
                    ])
                    .to_string(),
                ),
                ("GET", "/v1/billing/summary") if mode == 0 => (
                    "200 OK",
                    json!({
                        "planName": "Enterprise",
                        "seatsActive": 2,
                        "seatsIncluded": 5,
                        "vmHoursThisCycle": 12.5,
                        "estimatedInvoiceUsd": 245.0,
                        "stripeCustomerLinked": true,
                        "subscriptionStatus": "active",
                        "currentPeriodEnd": "2027-02-01T00:00:00Z"
                    })
                    .to_string(),
                ),
                ("GET", "/v1/billing/status") => (
                    "200 OK",
                    json!({
                        "enforced": true,
                        "entitlement": "active",
                        "canWrite": true,
                        "canRunCompute": true,
                        "canManage": mode == 0,
                        "plan": "enterprise"
                    })
                    .to_string(),
                ),
                ("GET", p) if p.starts_with("/v1/admin/") || p == "/v1/billing/summary" => (
                    "403 Forbidden",
                    r#"{"error":{"code":"forbidden","message":"forbidden"}}"#.into(),
                ),
                _ => ("404 Not Found", r#"{"error":{"code":"not_found","message":"not found"}}"#.into()),
            }
        }
    }

    async fn test_ent(tag: &str, url: Option<&str>, token: &str) -> (Arc<Enterprise>, crate::plat::tmp::TempDir) {
        let dir = crate::plat::tmp::dir(&format!("ent-teams-{tag}"));
        std::fs::write(dir.join("events.jsonl"), "").unwrap();
        std::fs::write(dir.join("token"), "tok").unwrap();
        let cfg = Cfg {
            home: dir.to_path_buf(),
            version: "0".into(),
            commit: "c".into(),
            listen: "127.0.0.1:0".into(),
            os: "linux".into(),
            arch: "x64".into(),
        };
        let hub = crate::hub::Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        if let Some(u) = url {
            write_secrets(
                &hub.cfg.home,
                &Secrets {
                    url: u.into(),
                    token: token.into(),
                    org_slug: "example-org".into(),
                    email: "alex@example.com".into(),
                    org_name: "Example Org".into(),
                    display_name: "Alex".into(),
                    expires_at: String::new(),
                },
            )
            .expect("write secrets");
        }
        (Enterprise::new(&hub), dir)
    }

    #[tokio::test]
    async fn signed_out_returns_signed_out_state() {
        let (ent, _dir) = test_ent("signed-out", None, "").await;
        let a = op(&ent, "overview", &json!({})).await;
        assert_eq!(a.state, State::SignedOut);
        assert!(a.data.is_null());
        let m = op(&ent, "members", &json!({})).await;
        assert_eq!(m.state, State::SignedOut);
    }

    #[tokio::test]
    async fn admin_overview_and_offline_cache_and_401_purge() {
        let srv = MockEnterprise::start();
        let (ent, _dir) = test_ent("admin", Some(&srv.url), "tok-admin").await;

        let ov = op(&ent, "overview", &json!({})).await;
        assert_eq!(ov.state, State::Ok);
        assert_eq!(ov.data["org"]["name"], "Example Org");
        assert_eq!(ov.data["me"]["role"], "org_admin");
        assert_eq!(ov.data["me"]["can_manage_team"], true);
        assert_eq!(ov.data["seats"]["active"], 2);
        assert_eq!(ov.data["seats"]["included"], 5);
        assert_eq!(ov.data["seats"]["invited"], 1);
        assert_eq!(ov.data["seats"]["full_seats"], 1);
        assert_eq!(ov.data["seats"]["bot_seats"], 1);
        assert_eq!(ov.data["members"]["state"], "ok");
        assert_eq!(ov.data["members"]["items"].as_array().unwrap().len(), 3);
        assert_eq!(ov.data["invitations"]["state"], "ok");
        assert_eq!(ov.data["invitations"]["items"].as_array().unwrap().len(), 1);
        assert_eq!(ov.data["billing"]["state"], "ok");
        assert_eq!(ov.data["portal"]["can_edit_in_app"], false);
        assert_eq!(ov.data["portal"]["members_url"], format!("{}/#/admin/sso", srv.url));
        assert_eq!(ov.data["portal"]["billing_url"], format!("{}/#/admin/billing", srv.url));

        // Server goes offline (503): overview returns offline WITH last good data and fetched_at
        srv.mode.store(3, Ordering::Relaxed);
        let off = op(&ent, "overview", &json!({})).await;
        assert_eq!(off.state, State::Offline);
        assert!(off.fetched_at > 0);
        assert_eq!(off.data["org"]["name"], "Example Org");
        assert_eq!(off.data["members"]["items"].as_array().unwrap().len(), 3);

        // Token revoked (401): signed_out with NO stale data
        srv.mode.store(2, Ordering::Relaxed);
        let expired = op(&ent, "overview", &json!({})).await;
        assert_eq!(expired.state, State::SignedOut);
        assert!(expired.data.is_null());
    }

    #[tokio::test]
    async fn regular_member_gets_graceful_overview_and_not_allowed_on_admin_lists() {
        let srv = MockEnterprise::start();
        srv.mode.store(1, Ordering::Relaxed);
        let (ent, _dir) = test_ent("member", Some(&srv.url), "tok-member").await;

        let ov = op(&ent, "overview", &json!({})).await;
        assert_eq!(ov.state, State::Ok);
        assert_eq!(ov.data["me"]["role"], "engineer");
        assert_eq!(ov.data["me"]["can_manage_team"], false);
        // Org name/slug still populated from /v1/me fallback
        assert_eq!(ov.data["org"]["name"], "Example Org");
        assert_eq!(ov.data["org"]["slug"], "example-org");
        assert_eq!(ov.data["members"]["state"], "not_allowed");
        assert_eq!(ov.data["invitations"]["state"], "not_allowed");
        assert_eq!(ov.data["billing"]["state"], "not_allowed");
        assert_eq!(ov.data["seats"]["can_write"], true);

        let m = op(&ent, "members", &json!({})).await;
        assert_eq!(m.state, State::NotAllowed);
        assert!(m.data.is_null());
    }

    #[tokio::test]
    async fn not_offered_and_unknown_mutation_rejected() {
        let srv = MockEnterprise::start();
        let (ent, _dir) = test_ent("not-offered", Some(&srv.url), "tok-admin").await;

        // Member-changing verbs are not exposed through the desktop/mobile token
        for verb in ["invite", "revoke_invitation", "set_role", "set_status", "set_seat_tier", "remove_member"] {
            assert_eq!(op(&ent, verb, &json!({})).await.state, State::Error, "verb {verb}");
        }

        // 404 on list endpoint -> not_offered
        srv.mode.store(4, Ordering::Relaxed);
        let nf = op(&ent, "members", &json!({})).await;
        assert_eq!(nf.state, State::NotOffered);
    }
}
