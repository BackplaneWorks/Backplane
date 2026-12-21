//! One-click Cloud Hub: the "Creating Cloud Hub" step of the Enterprise onboarding and the single progress object every client draws.
//!
//! The person signs in, and when their organization has no Cloud Hub of theirs this computer makes one (`POST /v1/vms`, assigned to
//! the signed-in person, since only the assigned person may open its tunnel), then the existing connect (wake → bridge → escrow pairing)
//! runs. Every client (GPUI, the web, iOS, Android) draws the same five steps from `cloudProgress` in the `enterprise` info:
//!
//! ```text
//! cloudProgress: {phase: "signing_in"|"creating"|"booting"|"pairing"|"ready"|"failed",
//!                 step: 0..=4, failedStep?: 0..=4, vmId, vmName, startedMs, elapsedMs, error, action, actionValue}
//! ```
//!
//! `phase` is derived here from what the hub already knows (signed in, the person's VMs, the bridge's status, a create in flight); no
//! client decides anything. `action`/`actionValue` is the one button that moves on or recovers (`enterprise-vm-create`,
//! `enterprise-vm-connect`, `enterprise-login`). `elapsedMs` counts from the first step of this attempt, for the 60-second target.
//! No token, code or secret is ever placed in it.
use serde_json::{json, Value};

/// Ordered onboarding phases.
pub const PHASES: [&str; 5] = ["signing_in", "creating", "booting", "pairing", "ready"];

/// Name the first Cloud Hub gets; a second one (the first name taken) gets "Cloud Hub 2", and so on.
pub const BASE_NAME: &str = "Cloud Hub";

pub fn step_of(phase: &str) -> usize { PHASES.iter().position(|p| *p == phase).unwrap_or(0) }

/// A name for a new Cloud Hub that none of the person's hubs (`taken`, case-insensitive, trimmed) has: the server refuses a second
/// hub of one name per person with 409.
pub fn fresh_name(taken: &[&str]) -> String {
    let has = |n: &str| taken.iter().any(|t| t.trim().eq_ignore_ascii_case(n));
    if !has(BASE_NAME) { return BASE_NAME.into() }
    (2..1000).map(|i| format!("{BASE_NAME} {i}")).find(|n| !has(n)).unwrap_or_else(|| format!("{BASE_NAME} {}", crate::hub::now_ms() % 100_000))
}

/// The body of `POST /v1/vms`: the hub is the person's own (`assignedUserId`), so they alone may connect to it and the vault
/// secrets it is sent are theirs. Region and KiCad come from the server's image; it is not always-on (a spending decision left to
/// the portal). None when `/v1/me` gave no user id: an unassigned hub could not be opened by a member.
pub fn create_body(name: &str, me: &Value) -> Option<Value> {
    let uid = me["userId"].as_str().map(str::trim).filter(|u| uuid::Uuid::parse_str(u).is_ok())?;
    Some(json!({"name": name, "assignedUserId": uid}))
}

/// Whether `/v1/me` says this credential may make a Cloud Hub (`vm:manage`). A person without it is told to ask their admin
/// instead of being shown a button that answers 403.
pub fn may_create(me: &Value) -> bool {
    me["permissions"].as_array().is_some_and(|a| a.iter().any(|p| p.as_str() == Some("vm:manage")))
}

/// Plain words for a refused create, and whether trying again could help.
pub fn create_error(status: u16, server_msg: &str) -> (String, bool) {
    // a server's words are shown, but never a flood of them
    let m: String = server_msg.trim().chars().take(200).collect();
    let m = m.as_str();
    match status {
        401 => ("Your Backplane Enterprise sign-in expired. Sign in again, then create the Cloud Hub.".into(), false),
        402 => ("Your plan has no Cloud Hub time left. Add minutes in the Backplane Enterprise portal, then try again.".into(), false),
        403 => ("Your organization lets only its admins create Cloud Hubs. Ask an admin to create one for you; it then shows here.".into(), false),
        409 => ("You already have a Cloud Hub of that name; it shows here in a moment. Refresh, then connect to it.".into(), false),
        429 => ("Backplane Enterprise is busy. Try again in a minute.".into(), true),
        0 => ("Backplane Enterprise did not answer. Check the connection and try again.".into(), true),
        s if s >= 500 => (format!("Backplane Enterprise could not create the Cloud Hub (error {s}). Try again."), true),
        s => (if m.is_empty() { format!("Creating the Cloud Hub was refused (error {s}).") } else { format!("Creating the Cloud Hub was refused: {m}") }, false),
    }
}

/// What the derivation needs to know about one VM.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Vm<'a> { pub id: &'a str, pub name: &'a str, pub kind: &'a str, pub state: &'a str, pub tunnel: &'a str, pub assignee: &'a str }

impl Vm<'_> {
    /// A Cloud Hub (not a linked desktop) that is not gone.
    pub fn live_cloud(&self) -> bool { self.kind != "desktop" && self.state != "terminated" }
    /// Whether it is `me`'s. An older server that lists no assignee lists only the caller's hubs to a member; with no `me` known
    /// nothing can be told apart, so it counts.
    pub fn of(&self, me: &str) -> bool { self.assignee.is_empty() || me.is_empty() || self.assignee == me }
}

/// After a 409 on `POST /v1/vms` with `assignedUserId = me`: the relay keys names by assignee, so the conflict is a hub of `me`'s
/// called `tried` (made a moment ago by another of the person's devices, say). Its id when listed, assigned to `me` exactly; None
/// otherwise (not listed yet): the caller stops and says so, and never posts again under another name (a second billed hub).
pub fn adopt_on_conflict<'a>(tried: &str, me: &str, listed: &[Vm<'a>]) -> Option<&'a str> {
    if me.is_empty() { return None }
    listed.iter().find(|v| v.live_cloud() && v.assignee == me && v.name.trim().eq_ignore_ascii_case(tried.trim())).map(|v| v.id)
}

/// What the hub knows right now.
#[derive(Clone, Debug, Default)]
pub struct Facts<'a> {
    pub signed_in: bool,
    /// a browser sign-in is open
    pub login_open: bool,
    /// the sign-in failed, in plain words
    pub login_error: &'a str,
    /// the VMs `/v1/vms` listed for this credential (an admin's list has other people's too)
    pub vms: Vec<Vm<'a>>,
    /// `/v1/me`'s `userId`
    pub me: &'a str,
    /// a `POST /v1/vms` in flight
    pub creating: bool,
    /// the last create's refusal, plain words
    pub create_error: &'a str,
    pub may_create: bool,
    /// the VM a bridge runs for, its status (`connecting`, `pairing`, `paired`, ...) and its last error
    pub bridge: Option<(&'a str, &'a str, &'a str)>,
    pub started_ms: u64,
    pub now_ms: u64,
}

fn out(phase: &str, failed_step: Option<usize>, vm: Option<&Vm>, f: &Facts, error: &str, action: &str, value: &str) -> Value {
    let elapsed = if f.started_ms == 0 { 0 } else { f.now_ms.saturating_sub(f.started_ms) };
    let mut v = json!({
        "phase": phase,
        "step": failed_step.unwrap_or_else(|| step_of(phase)),
        "vmId": vm.map_or("", |v| v.id),
        "vmName": vm.map_or("", |v| v.name),
        "startedMs": f.started_ms,
        "elapsedMs": elapsed,
        "error": crate::net::enterprise_hub::redact_text(error),
        "action": action,
        "actionValue": value,
    });
    if let Some(s) = failed_step { v["failedStep"] = json!(s) }
    v
}

/// The one progress object for every client (see the module's comment).
pub fn progress(f: &Facts) -> Value {
    if !f.signed_in {
        if !f.login_error.is_empty() { return out("failed", Some(0), None, f, f.login_error, "enterprise-login", "") }
        return out("signing_in", None, None, f, "", if f.login_open { "" } else { "enterprise-login" }, "");
    }
    // the VM to show: the one a bridge runs for, else the first running cloud hub, else the first cloud hub
    let clouds: Vec<&Vm> = f.vms.iter().filter(|v| v.live_cloud() && v.of(f.me)).collect();
    let bridged = f.bridge.and_then(|(id, _, _)| clouds.iter().copied().find(|v| v.id == id));
    let vm = bridged.or_else(|| clouds.iter().copied().find(|v| v.state == "running")).or_else(|| clouds.first().copied());
    let Some(vm) = vm else {
        if f.creating { return out("creating", None, None, f, "", "", "") }
        if !f.create_error.is_empty() { return out("failed", Some(1), None, f, f.create_error, if f.may_create { "enterprise-vm-create" } else { "" }, "") }
        if !f.may_create {
            return out("failed", Some(1), None, f, "Your organization lets only its admins create Cloud Hubs. Ask an admin to create one for you; it then shows here.", "", "");
        }
        return out("creating", None, None, f, "", "enterprise-vm-create", "");
    };
    match f.bridge.filter(|(id, _, _)| *id == vm.id) {
        Some((_, _, err)) if !err.is_empty() => {
            // the step it failed at: before the VM ran it was booting, after it pairing
            let at = if vm.state == "running" && !vm.tunnel.is_empty() && vm.tunnel != "offline" { 3 } else { 2 };
            out("failed", Some(at), Some(vm), f, err, "enterprise-vm-connect", vm.id)
        }
        Some((_, "paired", _)) => out("ready", None, Some(vm), f, "", "", ""),
        Some((_, "pairing", _)) => out("pairing", None, Some(vm), f, "", "", ""),
        Some(_) => out(if vm.state == "running" && vm.tunnel != "offline" && !vm.tunnel.is_empty() { "pairing" } else { "booting" }, None, Some(vm), f, "", "", ""),
        // a hub and no bridge: connecting wakes it and pairs (one button; a sleeping hub wakes on it)
        None => out("booting", None, Some(vm), f, "", "enterprise-vm-connect", vm.id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "3f1c2b8e-1d2a-4c55-9a7e-0e1f2a3b4c5d";
    fn vm<'a>(id: &'a str, state: &'a str, tunnel: &'a str) -> Vm<'a> { Vm { id, name: "Cloud Hub", kind: "cloud", state, tunnel, assignee: ME } }
    fn signed() -> Facts<'static> { Facts { signed_in: true, may_create: true, me: ME, started_ms: 1_000, now_ms: 31_000, ..Default::default() } }

    #[test]
    fn names_avoid_the_persons_existing_hubs() {
        assert_eq!(fresh_name(&[]), "Cloud Hub");
        assert_eq!(fresh_name(&[" cloud hub "]), "Cloud Hub 2");
        assert_eq!(fresh_name(&["Cloud Hub", "Cloud Hub 2"]), "Cloud Hub 3");
    }

    #[test]
    fn create_body_is_assigned_to_me_and_carries_nothing_else() {
        let b = create_body("Cloud Hub", &json!({"userId": ME, "email": "p@example.com"})).unwrap();
        assert_eq!(b, json!({"name": "Cloud Hub", "assignedUserId": ME}));
        assert!(create_body("Cloud Hub", &json!({})).is_none(), "no user id: never make an unassigned hub");
        assert!(create_body("Cloud Hub", &json!({"userId": "x\" , \"alwaysOn\": true"})).is_none(), "a user id must be a UUID");
    }

    #[test]
    fn permission_and_errors_read_plainly() {
        assert!(may_create(&json!({"permissions": ["vm:use", "vm:manage"]})));
        assert!(!may_create(&json!({"permissions": ["vm:use"]})));
        assert!(!may_create(&json!({})));
        assert!(!create_error(402, "").1);
        assert!(create_error(402, "").0.contains("no Cloud Hub time"));
        assert!(!create_error(403, "").1);
        assert!(!create_error(409, "you already have a Cloud Hub called Cloud Hub").1, "a 409 is never retried under another name");
        assert!(create_error(418, &"x".repeat(5000)).0.len() < 300, "a server's message is capped");
        assert!(create_error(503, "").1 && create_error(0, "").1);
    }

    #[test]
    fn signing_in_then_create_then_boot_pair_ready() {
        let out_ = progress(&Facts { started_ms: 1_000, now_ms: 2_000, ..Default::default() });
        assert_eq!((out_["phase"].as_str(), out_["step"].as_u64(), out_["action"].as_str()), (Some("signing_in"), Some(0), Some("enterprise-login")));
        let open = progress(&Facts { login_open: true, ..Default::default() });
        assert_eq!(open["action"], "", "a sign-in in progress offers no second button");

        let f = signed();
        let p = progress(&f);
        assert_eq!((p["phase"].as_str(), p["step"].as_u64(), p["action"].as_str()), (Some("creating"), Some(1), Some("enterprise-vm-create")));
        assert_eq!(p["elapsedMs"], 30_000);

        let p = progress(&Facts { creating: true, ..signed() });
        assert_eq!((p["phase"].as_str(), p["action"].as_str()), (Some("creating"), Some("")));

        let vms = vec![vm("vm-1", "stopped", "offline")];
        let p = progress(&Facts { vms: vms.clone(), ..signed() });
        assert_eq!((p["phase"].as_str(), p["action"].as_str(), p["actionValue"].as_str()), (Some("booting"), Some("enterprise-vm-connect"), Some("vm-1")));

        let p = progress(&Facts { vms: vms.clone(), bridge: Some(("vm-1", "connecting", "")), ..signed() });
        assert_eq!((p["phase"].as_str(), p["action"].as_str()), (Some("booting"), Some("")));

        let up = vec![vm("vm-1", "running", "connected_mtls")];
        assert_eq!(progress(&Facts { vms: up.clone(), bridge: Some(("vm-1", "connecting", "")), ..signed() })["phase"], "pairing");
        assert_eq!(progress(&Facts { vms: up.clone(), bridge: Some(("vm-1", "pairing", "")), ..signed() })["phase"], "pairing");
        let r = progress(&Facts { vms: up, bridge: Some(("vm-1", "paired", "")), ..signed() });
        assert_eq!((r["phase"].as_str(), r["step"].as_u64(), r["vmName"].as_str()), (Some("ready"), Some(4), Some("Cloud Hub")));
    }

    #[test]
    fn failures_name_their_step_and_offer_the_one_recovery() {
        let p = progress(&Facts { login_error: "Sign-in failed: access_denied", ..Default::default() });
        assert_eq!((p["phase"].as_str(), p["failedStep"].as_u64(), p["action"].as_str()), (Some("failed"), Some(0), Some("enterprise-login")));

        let p = progress(&Facts { create_error: "Backplane Enterprise is busy. Try again in a minute.", ..signed() });
        assert_eq!((p["phase"].as_str(), p["failedStep"].as_u64(), p["action"].as_str()), (Some("failed"), Some(1), Some("enterprise-vm-create")));

        let p = progress(&Facts { may_create: false, ..signed() });
        assert_eq!((p["phase"].as_str(), p["action"].as_str()), (Some("failed"), Some("")));
        assert!(p["error"].as_str().unwrap().contains("admin"));

        let boot = progress(&Facts { vms: vec![vm("vm-1", "stopped", "offline")], bridge: Some(("vm-1", "connecting", "Wake refused")), ..signed() });
        assert_eq!((boot["failedStep"].as_u64(), boot["action"].as_str(), boot["actionValue"].as_str()), (Some(2), Some("enterprise-vm-connect"), Some("vm-1")));
        let pair = progress(&Facts { vms: vec![vm("vm-1", "running", "connected_mtls")], bridge: Some(("vm-1", "pairing", "Timed out waiting for remote hub pairing approval")), ..signed() });
        assert_eq!(pair["failedStep"], 3);
    }

    #[test]
    fn picks_the_bridged_hub_skips_desktops_and_terminated() {
        let vms = vec![
            Vm { id: "d-1", name: "Laptop", kind: "desktop", state: "running", tunnel: "connected_mtls", assignee: ME },
            Vm { id: "vm-0", name: "Old", kind: "cloud", state: "terminated", tunnel: "", assignee: ME },
            vm("vm-1", "stopped", "offline"),
            Vm { id: "vm-2", name: "Second", kind: "cloud", state: "running", tunnel: "connected_mtls", assignee: ME },
        ];
        assert_eq!(progress(&Facts { vms: vms.clone(), ..signed() })["vmId"], "vm-2", "a running hub before a stopped one");
        assert_eq!(progress(&Facts { vms: vms.clone(), bridge: Some(("vm-1", "connecting", "")), ..signed() })["vmId"], "vm-1");
        let only_desktop = vec![vms[0].clone()];
        assert_eq!(progress(&Facts { vms: only_desktop, ..signed() })["phase"], "creating", "a linked desktop is not a Cloud Hub");
    }

    #[test]
    fn errors_are_redacted_before_any_client_sees_them() {
        let p = progress(&Facts { create_error: "refused for bpe_live_SECRETTOKEN123456", ..signed() });
        assert!(!p.to_string().contains("SECRETTOKEN123456"), "{p}");
    }

    const OTHER: &str = "9a9a9a9a-1111-4222-8333-444455556666";

    #[test]
    fn a_409_adopts_only_my_listed_hub_and_never_renames() {
        let other = Vm { id: "vm-other", name: "Cloud Hub", kind: "cloud", state: "running", tunnel: "connected_mtls", assignee: OTHER };
        let mine = Vm { id: "vm-mine", name: "cloud hub", kind: "cloud", state: "stopped", tunnel: "offline", assignee: ME };
        assert_eq!(adopt_on_conflict("Cloud Hub", ME, &[other.clone(), mine.clone()]), Some("vm-mine"), "someone else's same-named hub listed first is skipped");
        assert_eq!(adopt_on_conflict("Cloud Hub", ME, &[]), None, "not listed yet: stop, do not post again");
        assert_eq!(adopt_on_conflict("Cloud Hub", ME, &[other.clone()]), None);
        assert_eq!(adopt_on_conflict("Cloud Hub", ME, &[Vm { state: "terminated", ..mine.clone() }]), None);
        assert_eq!(adopt_on_conflict("Cloud Hub", ME, &[Vm { kind: "desktop", ..mine.clone() }]), None);
        assert_eq!(adopt_on_conflict("Cloud Hub", "", &[mine]), None, "no user id: adopt nothing");
    }

    #[test]
    fn an_admin_sees_other_peoples_hubs_but_onboarding_is_about_their_own() {
        let others = vec![Vm { id: "vm-x", name: "Cloud Hub", kind: "cloud", state: "running", tunnel: "connected_mtls", assignee: OTHER }];
        let p = progress(&Facts { vms: others, ..signed() });
        assert_eq!((p["phase"].as_str(), p["action"].as_str()), (Some("creating"), Some("enterprise-vm-create")));
        let legacy = vec![Vm { assignee: "", ..vm("vm-l", "running", "connected_mtls") }];
        assert_eq!(progress(&Facts { vms: legacy, ..signed() })["vmId"], "vm-l", "an older server without assignees: a member's list is their own");
    }
}
