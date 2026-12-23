//! Setup's step 1 ("Welcome"): combines Welcome with the equal-weight choice between Backplane Enterprise and Local.
//! Signing in links this computer, pulls org policies and providers, and auto-skips redundant steps;
//! Local uses your own provider logins with no account needed. Both paths are reversible anytime in Settings → Accounts.
use super::onboard::{draft, Ask, Facts, Step};
use serde_json::{json, Value};

/// "local" once the person chose Local; empty until then. Signing in needs no mark: the sign-in is the choice.
pub const CHOICE: &str = "onboard.cloud";
pub const TITLE: &str = "Welcome to Backplane";
pub const BODY: &str = "Agents that design boards, schematics, and mechanical parts with you.";
const FIELD_URL: &str = "obcloudurl";
const FIELD_ORG: &str = "obcloudorg";
const FIELD_TOKEN: &str = "obcloudtoken";

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn parsed(info: &Value, k: &str) -> Value { serde_json::from_str(s(info, k)).unwrap_or(Value::Null) }

/// Structured summary of what Backplane Enterprise configured for this hub, and which setup steps are auto-skipped.
/// Pure and deterministic: signing out or switching to local immediately restores all skipped steps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OrgConfigured {
    pub signed_in: bool,
    pub org: String,
    pub email: String,
    pub seat_tier: String,
    pub pricing_line: String,
    pub policy_status: String,
    pub policy_title: String,
    pub policy_error: String,
    pub providers_managed: bool,
    pub policy_enforced: bool,
    pub cloud_bot_home: bool,
    pub skipped_steps: Vec<&'static str>,
    pub summary: String,
}

impl OrgConfigured {
    pub fn to_json(&self) -> Value {
        if !self.signed_in { return Value::Null }
        json!({
            "org": self.org,
            "email": self.email,
            "seat_tier": self.seat_tier,
            "pricing_line": self.pricing_line,
            "policy_status": self.policy_status,
            "policy_title": self.policy_title,
            "policy_error": self.policy_error,
            "providers_managed": self.providers_managed,
            "policy_enforced": self.policy_enforced,
            "cloud_bot_home": self.cloud_bot_home,
            "skipped_steps": self.skipped_steps,
            "summary": self.summary,
        })
    }
}

/// The account as the hub's two Enterprise views have it.
fn account(info: &Value) -> (bool, String, String, String, String, bool, bool) {
    let (st, hub) = (parsed(info, "enterprise.status"), parsed(info, "enterprise"));
    let pick = |a: &str, b: &str| if a.is_empty() { b.to_string() } else { a.to_string() };
    let signed = st["connected"] == true || hub["signedIn"] == true;
    let email = pick(s(&st, "email"), s(&hub, "email"));
    let org = pick(s(&st, "org_name"), s(&hub, "tenantName"));
    let link = if hub["autolink"].is_object() { pick(s(&hub["autolink"], "state"), "idle") } else { String::new() };
    let seat_tier = pick(s(&st, "seat_tier"), s(&hub, "seat_tier"));
    let pricing = st["pricing_enabled"] == true || hub["pricing_enabled"] == true;
    let cloud_home = st["cloud_bot_home"] == true
        || st["remote_hub"]["online"] == true
        || hub["remote_hub"]["online"] == true;
    (signed, email, org, link, seat_tier, pricing, cloud_home)
}

fn policy_json(f: &Facts) -> Value {
    let from_info = parsed(f.info, "enterprise.policy");
    if from_info.is_object() { return from_info }
    if let Some(raw) = f.st.settings.get(crate::enterprise::policy::SETTING_KEY) {
        let state = crate::enterprise::policy::PolicyState::from_setting(raw);
        return state.summary_json();
    }
    Value::Null
}

/// Single source of truth for Enterprise auto-skip and org-configured summary.
pub fn org_configured(f: &Facts) -> OrgConfigured {
    let (signed, email, org, _link, seat_tier_info, pricing_enabled, cloud_bot_home) = account(f.info);
    if !signed { return OrgConfigured::default() }

    let st = parsed(f.info, "enterprise.status");
    let hub = parsed(f.info, "enterprise");
    let pol = policy_json(f);
    let pol_status = s(&pol, "status").to_string();
    let pol_enforced = pol["enforced"] == true;

    let seat_tier = if !seat_tier_info.is_empty() {
        seat_tier_info
    } else {
        s(&pol, "seatTier").to_string()
    };

    // Unconditional fail-closed: never auto-skip steps when org policy is revoked, invalid, or unverified.
    if matches!(pol_status.as_str(), "revoked" | "invalid" | "unverified") {
        let (title, msg) = match pol_status.as_str() {
            "revoked" => ("Access revoked", "Your organization ended this session. Sign in again."),
            "unverified" => ("Policy not verified", "Could not verify your organization's policy. Sign in again."),
            _ => ("Policy invalid", "Your organization's policy could not be read. Sign in again."),
        };
        return OrgConfigured {
            signed_in: true,
            org,
            email,
            seat_tier,
            pricing_line: String::new(),
            policy_status: pol_status,
            policy_title: title.to_string(),
            policy_error: msg.to_string(),
            providers_managed: false,
            policy_enforced: true,
            cloud_bot_home: false,
            skipped_steps: vec![],
            summary: String::new(),
        };
    }

    let policy_active = pol_enforced && pol_status == "active";
    let allowed_providers = pol["constraints"]["allowedProviders"]
        .as_array()
        .map(|a| !a.is_empty())
        .unwrap_or(false);
    let providers_managed = allowed_providers
        || st["managed_providers"] == true
        || hub["managedProviders"] == true
        || hub["proxy"]["enabled"] == true;

    let mut skipped_steps = vec![];
    // Bot-Only seats skip design tools & projects; when providers are also org-managed, the entire Agents & tools step is skipped.
    if providers_managed && seat_tier == "bot_only" {
        skipped_steps.push("setup");
    }

    let pricing_line = match (pricing_enabled, seat_tier.as_str()) {
        (true, "bot_only") => "Bot-Only · $5/mo".to_string(),
        (true, "enterprise_full" | "full") => "Enterprise Full · $49/mo".to_string(),
        (false, "bot_only") => "Bot-Only seat".to_string(),
        (false, "enterprise_full" | "full") => "Enterprise Full seat".to_string(),
        _ => String::new(),
    };

    let org_label = if org.is_empty() { "your organization" } else { org.as_str() };
    let summary = match (providers_managed, policy_active, cloud_bot_home) {
        (true, true, true) => format!("Providers, policy and Cloud Hub set by {org_label}."),
        (true, true, false) => format!("Providers and policy set by {org_label}."),
        (true, false, true) => format!("Providers and Cloud Hub set by {org_label}."),
        (true, false, false) => format!("Providers set by {org_label}."),
        (false, true, true) => format!("Policy and Cloud Hub set by {org_label}."),
        (false, true, false) => format!("Policy set by {org_label}."),
        (false, false, true) => format!("Cloud Hub set by {org_label}."),
        (false, false, false) if !org.is_empty() => format!("Managed by {org_label}."),
        _ => String::new(),
    };

    OrgConfigured {
        signed_in: true,
        org,
        email,
        seat_tier,
        pricing_line,
        policy_status: if pol_status.is_empty() { "unenrolled".into() } else { pol_status },
        policy_title: String::new(),
        policy_error: String::new(),
        providers_managed,
        policy_enforced: policy_active,
        cloud_bot_home,
        skipped_steps,
        summary,
    }
}

fn local(f: &Facts) -> bool { f.st.settings.get(CHOICE).map(String::as_str) == Some("local") }

/// The sign-in page of a sign-in in flight; empty when none is.
pub fn open_url(info: &Value) -> String { s(&parsed(info, "enterprise")["login"], "url").to_string() }

/// Done once signed in with a valid (non-blocked) policy, or once Local is chosen.
pub fn done(f: &Facts) -> bool {
    let oc = org_configured(f);
    (oc.signed_in && oc.policy_error.is_empty()) || local(f)
}

fn link_note(state: &str) -> &'static str {
    match state {
        "connected" => "This computer is linked to your account.",
        "linking" | "idle" | "reconnecting" => "Linking this computer to your account.",
        "unlinked" | "unlinked_by_admin" => "Not linked. Link it in Settings → Accounts.",
        "" | "disabled_on_server" => "",
        _ => "Not linked yet. Check Settings → Accounts.",
    }
}

/// Classify raw sign-in error into `(kind, title, detail)` with zero triple-retry slop.
fn classify_error(raw: &str) -> (&'static str, String, String) {
    let low = raw.to_ascii_lowercase();
    if low.contains("timed out") || low.contains("expired") {
        ("expired", String::new(), "Sign-in expired.".to_string())
    } else if low.contains("connection refused") || low.contains("could not connect") || low.contains("dns") || low.contains("unreachable") || low.contains("resolve") {
        ("unreachable", "Can't reach the server.".to_string(), "Check the address below.".to_string())
    } else {
        ("generic", "Sign-in failed".to_string(), raw.to_string())
    }
}

/// The Cloud Hub's progress (net/enterprise_create.rs `cloudProgress`, the same object on every client), whether the person may
/// create one, and, once this computer is paired with it, One Bub: "Move Uberbot to <hub>" (`alwayson-move` with the hub's link,
/// the same press as Settings → Machines) unless the uberbot already lives there. Never automatic: moving the home is the person's
/// choice (docs/remote-architecture.md 9.7).
fn cloud_fields(f: &Facts, hub: &Value, form: &mut Value) {
    let cp = &hub["cloudProgress"];
    if !cp.is_object() { return }
    form["cloud_progress"] = cp.clone();
    form["can_create_hub"] = json!(hub["canCreateHub"] == true);
    let vm = s(cp, "vmId");
    if s(cp, "phase") != "ready" || vm.is_empty() { return }
    let link = f.st.settings.get(&format!("enterprise.vm.peer.{vm}")).map(String::as_str).unwrap_or("");
    if link.is_empty() { return }
    let at: Value = f.st.settings.get("home.at").and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null);
    if s(&at, "link") == link { return }
    let name = { let n = s(cp, "vmName"); if n.is_empty() { "Cloud Hub" } else { n } };
    form["one_bub_action"] = json!("alwayson-move");
    form["one_bub_label"] = json!(format!("Move Uberbot to {name}"));
    form["one_bub_value"] = json!(link);
}

pub fn step(f: &Facts, session: &Value) -> Step {
    let (signed, email, org, link, _seat, _pricing, _cloud_home) = account(f.info);
    let hub = parsed(f.info, "enterprise");
    let oc = org_configured(f);
    let mut choice_cards = vec![];
    let mut enterprise_form = Value::Null;
    let mut title = TITLE.to_string();
    let mut body = BODY.to_string();

    if signed {
        if !oc.policy_error.is_empty() {
            title = "Sign in to Enterprise".into();
            body = String::new();
            enterprise_form = json!({
                "mode": "policy_blocked",
                "email": email,
                "org": org,
                "error_kind": "policy",
                "error_title": oc.policy_title,
                "error_detail": oc.policy_error,
            });
        } else {
            title = "Backplane Enterprise".into();
            body = if !oc.summary.is_empty() {
                oc.summary.clone()
            } else {
                "Connected to your organization.".into()
            };
            let who = match (email.is_empty(), org.is_empty()) {
                (false, false) => format!("{email} · {org}"),
                (false, true) => email.clone(),
                _ => "Signed in".to_string(),
            };
            enterprise_form = json!({
                "mode": "signed_in",
                "who": who,
                "seat_line": oc.pricing_line,
                "seat_tier": oc.seat_tier,
                "link_note": link_note(&link),
            });
            cloud_fields(f, &hub, &mut enterprise_form);
        }
    } else {
        let pending = open_url(f.info);
        let err = hub["err"].as_str().filter(|e| !e.is_empty());
        let in_enterprise_form = draft(session, "@ob.cloud.mode") == "enterprise" || err.is_some();

        if !pending.is_empty() {
            title = "Finish in your browser".into();
            body = "This screen updates when you're done.".into();
            enterprise_form = json!({
                "mode": "waiting",
                "open_url": pending,
            });
            cloud_fields(f, &hub, &mut enterprise_form);
        } else if in_enterprise_form {
            title = "Sign in to Enterprise".into();
            body = "Opens your browser.".into();
            let (err_kind, err_title, err_detail) = err.map(classify_error).unwrap_or(("", String::new(), String::new()));
            let url = if session["drafts"][format!("@f.{FIELD_URL}")].is_string() {
                draft(session, &format!("@f.{FIELD_URL}")).to_string()
            } else {
                s(&hub, "url").to_string()
            };
            let url = if url.trim().is_empty() { crate::enterprise::DEFAULT_URL.to_string() } else { url };
            let show_server = draft(session, "@ob.cloud.server") == "1" || err_kind == "unreachable";
            let show_token = draft(session, "@ob.cloud.token") == "1";
            enterprise_form = json!({
                "mode": "idle",
                "org": draft(session, &format!("@f.{FIELD_ORG}")),
                "server_url": url,
                "show_server": show_server,
                "show_token": show_token,
                "token": draft(session, &format!("@f.{FIELD_TOKEN}")),
                "error_kind": err_kind,
                "error_title": err_title,
                "error_detail": err_detail,
            });
        } else {
            // Equal-weight two-option Choice screen (1:1 with mobile)
            choice_cards = vec![
                json!({
                    "id": "enterprise",
                    "icon": "cloud",
                    "title": "Backplane Enterprise",
                    "desc": "Your organization's providers, policy, and settings, already set up.",
                    "cta": "Sign in",
                    "action": "ob-cloud-mode",
                    "value": "enterprise",
                    "chosen": false,
                }),
                json!({
                    "id": "local",
                    "icon": "computer",
                    "title": "Local",
                    "desc": "Use your own provider logins. No account needed.",
                    "cta": "Continue",
                    "action": "ob-cloud-local",
                    "value": "",
                    "chosen": local(f),
                }),
            ];
        }
    }

    Step {
        id: "welcome",
        rail_title: "Welcome",
        group: "",
        title,
        body,
        rows: vec![],
        choice_cards,
        enterprise_form,
        choices: vec![],
        panel: String::new(),
        done: done(f),
        task: true,
        accept: true,
    }
}

/// Next with nothing chosen is Local: the account is offered, never required.
pub fn next(f: &Facts, ask: &mut Ask) { if !done(f) { ask.put(CHOICE, "local"); } }

/// This step's presses. `ob-cloud-local` is finished by onboard::act (it goes on to the next step).
pub fn act(_f: &Facts, session: &Value, action: &str, value: &str, ask: &mut Ask) -> Option<Value> {
    match action {
        "ob-cloud-mode" if matches!(value, "enterprise" | "choose") => {
            let mode = if value == "enterprise" { "enterprise" } else { "" };
            Some(json!({"drafts": {"@ob.cloud.mode": mode, "@ob.cloud.token": "", "@ob.cloud.server": ""}}))
        }
        "ob-cloud-server-toggle" => {
            let next = if draft(session, "@ob.cloud.server") == "1" { "" } else { "1" };
            Some(json!({"drafts": {"@ob.cloud.server": next}}))
        }
        "ob-cloud-token-toggle" => {
            let next = if draft(session, "@ob.cloud.token") == "1" { "" } else { "1" };
            Some(json!({"drafts": {"@ob.cloud.token": next}}))
        }
        "ob-cloud-signin" if matches!(value, "github" | "google") => {
            let raw_url = draft(session, &format!("@f.{FIELD_URL}")).trim().to_string();
            let ent_url = if raw_url.is_empty() { crate::enterprise::DEFAULT_URL.to_string() } else { raw_url };
            let ent_org = draft(session, &format!("@f.{FIELD_ORG}")).trim().to_string();
            ask.send("enterprise.act", json!({
                "action": "enterprise-login",
                "value": value,
                "fields": {"ent_url": ent_url, "ent_org": ent_org},
            }));
            Some(json!({"drafts": {"@ob.cloud.mode": "enterprise"}}))
        }
        "ob-cloud-token" => {
            let token = draft(session, &format!("@f.{FIELD_TOKEN}")).trim().to_string();
            let raw_url = draft(session, &format!("@f.{FIELD_URL}")).trim().to_string();
            let url = if raw_url.is_empty() { crate::enterprise::DEFAULT_URL.to_string() } else { raw_url };
            let org = draft(session, &format!("@f.{FIELD_ORG}")).trim().to_string();
            if token.is_empty() { return Some(json!({})) }
            ask.send("enterprise.act", json!({
                "action": "enterprise-token",
                "value": "",
                "fields": {"ent_url": url, "ent_token": token, "ent_org": org},
            }));
            ask.send("enterprise", json!({"op": "set_token", "url": url, "token": token}));
            Some(json!({"drafts": {format!("@f.{FIELD_TOKEN}"): ""}}))
        }
        "ob-cloud-cancel" => {
            ask.send("enterprise.act", json!({"action": "enterprise-login-cancel", "value": "", "fields": {}}));
            Some(json!({"drafts": {"@ob.cloud.mode": "enterprise"}}))
        }
        // the Cloud Hub step's one button (cloudProgress.action): made or woken and paired by the hub's Enterprise bridge
        "enterprise-vm-create" | "enterprise-vm-connect" => {
            ask.send("enterprise.act", json!({"action": action, "value": value, "fields": {}}));
            Some(json!({}))
        }
        "ob-cloud-signout" => {
            ask.send("enterprise.act", json!({"action": "enterprise-logout", "value": "", "fields": {}}));
            ask.send("enterprise", json!({"op": "sign_out"}));
            ask.put(CHOICE, "");
            Some(json!({"drafts": {"@ob.cloud.mode": "", "@ob.cloud.token": "", "@ob.cloud.server": ""}}))
        }
        _ => None,
    }
}

