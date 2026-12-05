//! Separate Enterprise bot `/far/ws` RPC dispatcher.
//!
//! Security boundary: Enterprise bot sessions MUST be dispatched here and NEVER fall
//! through to the general owner RPC dispatcher (`mcp.call`, `settings.set`, `vault.get`, etc.).
//! Every `bot.act` request is checked against:
//! 1. Strict method allowlist.
//! 2. Enrolled org peer verification.
//! 3. Target's own lease view (law I15 `target_trusts_only_itself` + I4 `effect_carries_term`).
//! 4. `authz::decide` (human ∩ bot intersection, desktop isolation, staleness).
//! 5. Verified online authority admission proof for `MutatingExternal` actions.
//! 6. `ActionStore` idempotency & `outcome_unknown` protection.

use super::action::{ActionError, ActionKey, ActionStore, Receipt};
use super::authz::{decide, AuthzRequest, BotPolicySnapshot, Decision, InvocationContext, TargetContext};
use super::ident::BotId;
use super::lease::{Fenced, LeaseGuard};
use serde::{Deserialize, Serialize};

/// Allowlisted RPC methods on the Enterprise bot `/far/ws` channel.
pub const ALLOWED_BOT_METHODS: &[&str] = &[
    "bot.act",
    "bot.lease.status",
    "bot.projection.pull",
    "bot.standby.ack",
];

/// Proof returned by the Enterprise authority (`POST /v1/relay/vm/bots/act`) in the same
/// serial transaction that verified `(holder, term, expires_at > now())`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnlineAdmissionProof {
    pub admission_id: String,
    pub tenant_id: String,
    pub bot_id: BotId,
    pub holder_machine: String,
    pub term: u64,
    pub action_id: String,
    pub input_digest: String,
    pub expires_at_ms: u64,
    /// Authority-verified signature/MAC checked by target before accepting.
    pub verified: bool,
}

impl OnlineAdmissionProof {
    pub fn matches_request(&self, req: &BotActRequest, now_ms: u64) -> bool {
        self.verified
            && now_ms < self.expires_at_ms
            && self.bot_id == req.bot_id
            && self.holder_machine == req.home_mid
            && self.term == req.term
            && self.action_id == req.action_id
            && self.input_digest == req.input_digest
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotActRequest {
    pub action_id: String,
    pub realm: String,
    pub bot_id: BotId,
    pub term: u64,
    pub home_mid: String,
    pub capability: String,
    pub resource_kind: String,
    pub resource: String,
    pub tool: String,
    pub input_digest: String,
    pub side_effecting: bool,
    pub admission: Option<OnlineAdmissionProof>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchOutcome {
    /// Allowed and newly reserved in `ActionStore`; caller may execute `tool` now.
    ExecuteNow { receipt: Receipt },
    /// Idempotent replay of an already-completed action (law I7).
    Replayed { receipt: Receipt },
    /// Refused with HTTP-like status code and machine-readable error code.
    Rejected {
        status: u16,
        error: &'static str,
        detail: String,
    },
}

/// Check whether an RPC method name is permitted on the isolated Enterprise bot channel.
pub fn is_allowed_bot_method(method: &str) -> bool {
    ALLOWED_BOT_METHODS.contains(&method)
}

/// Dispatch an incoming `bot.act` on the Enterprise bot channel.
#[allow(clippy::too_many_arguments)]
pub fn dispatch_bot_act(
    method: &str,
    peer_is_enrolled_org_machine: bool,
    req: &BotActRequest,
    lease_guard: &LeaseGuard,
    policy: &BotPolicySnapshot,
    invocation: &InvocationContext,
    target: &TargetContext,
    actions: &mut ActionStore,
    now_ms: u64,
) -> DispatchOutcome {
    if !is_allowed_bot_method(method) || method != "bot.act" {
        return DispatchOutcome::Rejected {
            status: 403,
            error: "forbidden_on_bot_channel",
            detail: format!("method '{method}' is not allowed on enterprise bot channel"),
        };
    }

    if !peer_is_enrolled_org_machine {
        return DispatchOutcome::Rejected {
            status: 403,
            error: "peer_not_enrolled",
            detail: "caller is not an enrolled org machine".into(),
        };
    }

    // Target trusts only its own lease view (laws I4 & I15).
    if let Err(fenced) = lease_guard.verify_effect_term(&req.bot_id, &req.home_mid, req.term) {
        let (status, err) = match &fenced {
            Fenced::NotHolder { .. } | Fenced::Offered { .. } => (409, "stale_lease"),
            Fenced::Revoked { .. } => (403, "lease_revoked"),
            _ => (403, "lease_fenced"),
        };
        return DispatchOutcome::Rejected {
            status,
            error: err,
            detail: fenced.reason_code().to_string(),
        };
    }

    // Independent target-side authorization check.
    let decision = decide(
        policy,
        &AuthzRequest {
            capability: &req.capability,
            resource_kind: &req.resource_kind,
            resource: &req.resource,
            invocation,
            target,
            now_ms,
        },
    );

    match decision {
        Decision::Deny { rule, reason_code } => {
            return DispatchOutcome::Rejected {
                status: 403,
                error: "denied",
                detail: format!("{reason_code}:{rule}"),
            };
        }
        Decision::Ask { rule, reason_code } => {
            return DispatchOutcome::Rejected {
                status: 202,
                error: "needs_approval",
                detail: format!("{reason_code}:{rule}"),
            };
        }
        Decision::RequireOnlineAdmission { .. } => {
            let valid = req
                .admission
                .as_ref()
                .map_or(false, |proof| proof.matches_request(req, now_ms));
            if !valid {
                return DispatchOutcome::Rejected {
                    status: 403,
                    error: "online_admission_required",
                    detail: "mutating/external org action requires verified online authority admission".into(),
                };
            }
        }
        Decision::AllowRead | Decision::AllowPersonal => {}
    }

    // Reserve in hard Action/Receipt state machine.
    let key = ActionKey {
        realm: req.realm.clone(),
        bot_id: req.bot_id.clone(),
        action_id: req.action_id.clone(),
    };
    match actions.reserve(key, req.term, req.input_digest.clone(), req.side_effecting, now_ms) {
        Ok((receipt, true)) => DispatchOutcome::ExecuteNow { receipt },
        Ok((receipt, false)) => DispatchOutcome::Replayed { receipt },
        Err(ActionError::OutcomeUnknownNoAutoRetry { .. }) => DispatchOutcome::Rejected {
            status: 409,
            error: "outcome_unknown",
            detail: "action.state.outcome_unknown".into(),
        },
        Err(ActionError::AlreadyInFlight { .. }) => DispatchOutcome::Rejected {
            status: 409,
            error: "already_in_flight",
            detail: "action is already executing".into(),
        },
        Err(ActionError::DigestMismatch { .. }) => DispatchOutcome::Rejected {
            status: 409,
            error: "digest_mismatch",
            detail: "action_id reused with different input digest".into(),
        },
        Err(e) => DispatchOutcome::Rejected {
            status: 500,
            error: "action_store_error",
            detail: format!("{e:?}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::action::digest_input;
    use crate::bots::authz::{BotGrant, GrantEffect};
    use crate::bots::ident::{MachineKind, Owner};
    use crate::bots::lease::{Arbiter, LeaseRecord};

    fn fixture() -> (LeaseGuard, BotPolicySnapshot, InvocationContext, TargetContext, BotId) {
        let bid = BotId::new("B01ENT00000000000000000001");
        let mut lg = LeaseGuard::new("mid-target");
        lg.apply_replicated(LeaseRecord::new_held(
            bid.clone(),
            "mid-home",
            5,
            Arbiter::ControlPlane,
            1_000,
        ));
        let policy = BotPolicySnapshot {
            bid: bid.clone(),
            owner: Owner::Org {
                tenant: "00000000-0000-0000-0000-000000000001".into(),
                bot: "00000000-0000-0000-0000-000000000002".into(),
            },
            active: true,
            policy_blocked: false,
            definition_caps: ["design.write", "design.read"]
                .into_iter()
                .map(String::from)
                .collect(),
            grants: vec![BotGrant {
                id: "g1".into(),
                capability: "*".into(),
                resource_kind: "project".into(),
                resource: "acme/psu".into(),
                effect: GrantEffect::Allow,
                expires_at_ms: None,
                revoked: false,
            }],
            fetched_at_ms: 1_000,
        };
        let inv = InvocationContext::Interactive {
            user_id: "u1".into(),
            user_caps: ["design.write", "design.read"]
                .into_iter()
                .map(String::from)
                .collect(),
        };
        let target = TargetContext {
            machine_id: "mid-target".into(),
            kind: MachineKind::Selfhosted,
            process_isolated: true,
            owner_consented: true,
        };
        (lg, policy, inv, target, bid)
    }

    #[test]
    fn owner_rpcs_are_forbidden_on_enterprise_bot_channel() {
        assert!(!is_allowed_bot_method("mcp.call"));
        assert!(!is_allowed_bot_method("settings.set"));
        assert!(!is_allowed_bot_method("vault.get"));
        assert!(!is_allowed_bot_method("home.move"));
        assert!(is_allowed_bot_method("bot.act"));
    }

    #[test]
    fn mutating_org_act_requires_verified_online_admission_proof() {
        let (lg, policy, inv, target, bid) = fixture();
        let mut store = ActionStore::in_memory();
        let dig = digest_input(b"{\"op\":\"write\"}");

        let mut req = BotActRequest {
            action_id: "act-1".into(),
            realm: "org:acme".into(),
            bot_id: bid.clone(),
            term: 5,
            home_mid: "mid-home".into(),
            capability: "design.write".into(),
            resource_kind: "project".into(),
            resource: "acme/psu".into(),
            tool: "thread_launch".into(),
            input_digest: dig.clone(),
            side_effecting: true,
            admission: None,
        };

        // Without online admission proof -> rejected!
        let r1 = dispatch_bot_act("bot.act", true, &req, &lg, &policy, &inv, &target, &mut store, 2_000);
        assert!(matches!(
            r1,
            DispatchOutcome::Rejected {
                status: 403,
                error: "online_admission_required",
                ..
            }
        ));

        // With valid online admission proof bound to (bot, home, term, action_id, digest) -> executes!
        req.admission = Some(OnlineAdmissionProof {
            admission_id: "adm-1".into(),
            tenant_id: "acme".into(),
            bot_id: bid,
            holder_machine: "mid-home".into(),
            term: 5,
            action_id: "act-1".into(),
            input_digest: dig,
            expires_at_ms: 10_000,
            verified: true,
        });
        let r2 = dispatch_bot_act("bot.act", true, &req, &lg, &policy, &inv, &target, &mut store, 2_000);
        assert!(matches!(r2, DispatchOutcome::ExecuteNow { .. }));
    }

    #[test]
    fn stale_term_returns_409() {
        let (lg, policy, inv, target, bid) = fixture();
        let mut store = ActionStore::in_memory();
        let req = BotActRequest {
            action_id: "act-stale".into(),
            realm: "org:acme".into(),
            bot_id: bid,
            term: 4, // older than target's term 5
            home_mid: "mid-home".into(),
            capability: "design.read".into(),
            resource_kind: "project".into(),
            resource: "acme/psu".into(),
            tool: "files_read".into(),
            input_digest: digest_input(b"r"),
            side_effecting: false,
            admission: None,
        };
        let out = dispatch_bot_act("bot.act", true, &req, &lg, &policy, &inv, &target, &mut store, 2_000);
        assert!(matches!(
            out,
            DispatchOutcome::Rejected {
                status: 409,
                error: "stale_lease",
                ..
            }
        ));
    }
}
