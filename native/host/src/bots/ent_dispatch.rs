//! Separate Enterprise bot `/far/ws` RPC dispatcher.
//!
//! Security boundary: Enterprise bot sessions MUST be dispatched here and NEVER fall
//! through to the general owner RPC dispatcher (`mcp.call`, `settings.set`, `vault.get`, etc.).
//! Every `bot.act` request is checked against:
//! 1. Strict method allowlist.
//! 2. Enrolled org peer verification.
//! 3. Target's own lease view (law I15 `target_trusts_only_itself` + I4 `effect_carries_term`).
//! 4. `authz::decide` (human ∩ bot intersection, desktop isolation, staleness).
//! 5. Cryptographically verified online authority admission proof (Ed25519 signature +
//!    `tenant_id` match against `policy.owner`) for `MutatingExternal` actions.
//! 6. `ActionStore` idempotency & `outcome_unknown` protection.

use super::action::{ActionError, ActionKey, ActionMachineRef, ActionStore, Receipt};
use super::authz::{decide, AuthzRequest, BotPolicySnapshot, Decision, InvocationContext, TargetContext};
use super::ident::{BotId, Owner};
use super::lease::{Fenced, LeaseGuard};
use ed25519_compact::{PublicKey, Signature};
use serde::{Deserialize, Serialize};

/// Allowlisted RPC methods on the Enterprise bot `/far/ws` channel.
pub const ALLOWED_BOT_METHODS: &[&str] = &[
    "bot.act",
    "bot.lease.status",
    "bot.projection.pull",
    "bot.standby.ack",
];

/// Cryptographic verifier for authority-issued `OnlineAdmissionProof`s.
pub trait AdmissionVerifier: Send + Sync {
    fn verify(&self, proof: &OnlineAdmissionProof) -> bool;
}

/// Real Ed25519 verifier backed by the Enterprise control plane's admission public key.
#[derive(Debug, Clone)]
pub struct Ed25519AdmissionVerifier {
    pub public_key: PublicKey,
}

impl Ed25519AdmissionVerifier {
    pub fn new(public_key: PublicKey) -> Self {
        Self { public_key }
    }
}

impl AdmissionVerifier for Ed25519AdmissionVerifier {
    fn verify(&self, proof: &OnlineAdmissionProof) -> bool {
        let Ok(sig_bytes) = hex::decode(&proof.signature_hex) else {
            return false;
        };
        let Ok(sig) = Signature::from_slice(&sig_bytes) else {
            return false;
        };
        self.public_key.verify(proof.signing_bytes(), &sig).is_ok()
    }
}

/// Proof returned by the Enterprise authority (`POST /v1/relay/vm/bots/act`) in the same
/// serial transaction that verified `(holder, term, expires_at > now())`.
/// Carries a real Ed25519 signature — never a caller-supplied boolean!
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
    /// Hex-encoded 64-byte Ed25519 signature over `signing_bytes()`.
    pub signature_hex: String,
}

impl OnlineAdmissionProof {
    /// Canonical length-prefixed signing payload covered by `signature_hex`.
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(256);
        out.extend_from_slice(b"bpe-bot-admission-v1");
        for part in [
            self.admission_id.as_bytes(),
            self.tenant_id.as_bytes(),
            self.bot_id.as_str().as_bytes(),
            self.holder_machine.as_bytes(),
            self.action_id.as_bytes(),
            self.input_digest.as_bytes(),
        ] {
            out.extend_from_slice(&(part.len() as u32).to_be_bytes());
            out.extend_from_slice(part);
        }
        out.extend_from_slice(&self.term.to_be_bytes());
        out.extend_from_slice(&self.expires_at_ms.to_be_bytes());
        out
    }

    pub fn verify_for_request(
        &self,
        verifier: &dyn AdmissionVerifier,
        expected_tenant: &str,
        req: &BotActRequest,
        now_ms: u64,
    ) -> bool {
        now_ms < self.expires_at_ms
            && self.tenant_id == expected_tenant
            && self.bot_id == req.bot_id
            && self.holder_machine == req.home_mid
            && self.term == req.term
            && self.action_id == req.action_id
            && self.input_digest == req.input_digest
            && verifier.verify(self)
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
    /// Refused with HTTP-like status code and separated structured `reason_code` + `rule`.
    Rejected {
        status: u16,
        error: &'static str,
        reason_code: String,
        rule: Option<String>,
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
    verifier: &dyn AdmissionVerifier,
    actions: &mut ActionStore,
    now_ms: u64,
) -> DispatchOutcome {
    if !is_allowed_bot_method(method) || method != "bot.act" {
        return DispatchOutcome::Rejected {
            status: 403,
            error: "forbidden_on_bot_channel",
            reason_code: "dispatch.forbidden_method".into(),
            rule: Some(method.to_string()),
        };
    }

    if !peer_is_enrolled_org_machine {
        return DispatchOutcome::Rejected {
            status: 403,
            error: "peer_not_enrolled",
            reason_code: "dispatch.peer_not_enrolled".into(),
            rule: None,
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
            reason_code: fenced.reason_code().to_string(),
            rule: None,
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
                reason_code,
                rule: Some(rule),
            };
        }
        Decision::Ask { rule, reason_code } => {
            return DispatchOutcome::Rejected {
                status: 202,
                error: "needs_approval",
                reason_code,
                rule: Some(rule),
            };
        }
        Decision::RequireOnlineAdmission { .. } => {
            let expected_tenant = match &policy.owner {
                Owner::Org { tenant, .. } => tenant.as_str(),
                Owner::Person { .. } => {
                    return DispatchOutcome::Rejected {
                        status: 403,
                        error: "online_admission_required",
                        reason_code: "authz.missing_org_tenant".into(),
                        rule: None,
                    };
                }
            };
            let valid = req.admission.as_ref().map_or(false, |proof| {
                proof.verify_for_request(verifier, expected_tenant, req, now_ms)
            });
            if !valid {
                return DispatchOutcome::Rejected {
                    status: 403,
                    error: "online_admission_required",
                    reason_code: "authz.online_admission_invalid".into(),
                    rule: None,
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
    let machine_ref = Some(ActionMachineRef {
        mid: target.machine_id.clone(),
        name: target.machine_id.clone(),
    });
    match actions.reserve(
        key,
        req.term,
        req.input_digest.clone(),
        req.side_effecting,
        machine_ref,
        now_ms,
    ) {
        Ok((receipt, true)) => DispatchOutcome::ExecuteNow { receipt },
        Ok((receipt, false)) => DispatchOutcome::Replayed { receipt },
        Err(ActionError::OutcomeUnknownNoAutoRetry { .. }) => DispatchOutcome::Rejected {
            status: 409,
            error: "outcome_unknown",
            reason_code: "action.state.outcome_unknown".into(),
            rule: None,
        },
        Err(ActionError::AlreadyInFlight { .. }) => DispatchOutcome::Rejected {
            status: 409,
            error: "already_in_flight",
            reason_code: "action.state.running".into(),
            rule: None,
        },
        Err(ActionError::DigestMismatch { .. }) => DispatchOutcome::Rejected {
            status: 409,
            error: "digest_mismatch",
            reason_code: "action.digest_mismatch".into(),
            rule: None,
        },
        Err(_) => DispatchOutcome::Rejected {
            status: 500,
            error: "action_store_error",
            reason_code: "action.store_error".into(),
            rule: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::action::digest_input;
    use crate::bots::authz::{BotGrant, GrantEffect};
    use crate::bots::ident::MachineKind;
    use crate::bots::lease::{Arbiter, LeaseRecord};
    use ed25519_compact::{KeyPair, Seed};

    const TENANT_A: &str = "00000000-0000-0000-0000-000000000001";
    const TENANT_B: &str = "00000000-0000-0000-0000-000000000099";

    fn test_keypair() -> KeyPair {
        KeyPair::from_seed(Seed::new([7u8; 32]))
    }

    fn sign_proof(kp: &KeyPair, mut proof: OnlineAdmissionProof) -> OnlineAdmissionProof {
        let sig = kp.sk.sign(proof.signing_bytes(), None);
        proof.signature_hex = hex::encode(sig.as_ref());
        proof
    }

    fn fixture() -> (
        LeaseGuard,
        BotPolicySnapshot,
        InvocationContext,
        TargetContext,
        BotId,
        KeyPair,
        Ed25519AdmissionVerifier,
    ) {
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
                tenant: TENANT_A.into(),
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
        let kp = test_keypair();
        let verifier = Ed25519AdmissionVerifier::new(kp.pk);
        (lg, policy, inv, target, bid, kp, verifier)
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
    fn mutating_org_act_requires_cryptographically_verified_online_admission() {
        let (lg, policy, inv, target, bid, kp, verifier) = fixture();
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

        // 1. Missing proof -> rejected.
        let r1 = dispatch_bot_act(
            "bot.act", true, &req, &lg, &policy, &inv, &target, &verifier, &mut store, 2_000,
        );
        assert!(matches!(
            r1,
            DispatchOutcome::Rejected {
                status: 403,
                error: "online_admission_required",
                ..
            }
        ));

        // 2. Forged signature -> rejected.
        let forged = OnlineAdmissionProof {
            admission_id: "adm-forged".into(),
            tenant_id: TENANT_A.into(),
            bot_id: bid.clone(),
            holder_machine: "mid-home".into(),
            term: 5,
            action_id: "act-1".into(),
            input_digest: dig.clone(),
            expires_at_ms: 10_000,
            signature_hex: hex::encode([0x42u8; 64]),
        };
        req.admission = Some(forged);
        let r_forged = dispatch_bot_act(
            "bot.act", true, &req, &lg, &policy, &inv, &target, &verifier, &mut store, 2_000,
        );
        assert!(matches!(
            r_forged,
            DispatchOutcome::Rejected {
                status: 403,
                error: "online_admission_required",
                ..
            }
        ));

        // 3. Valid signature for WRONG tenant -> rejected.
        let wrong_tenant = sign_proof(
            &kp,
            OnlineAdmissionProof {
                admission_id: "adm-wrong-tenant".into(),
                tenant_id: TENANT_B.into(),
                bot_id: bid.clone(),
                holder_machine: "mid-home".into(),
                term: 5,
                action_id: "act-1".into(),
                input_digest: dig.clone(),
                expires_at_ms: 10_000,
                signature_hex: String::new(),
            },
        );
        req.admission = Some(wrong_tenant);
        let r_tenant = dispatch_bot_act(
            "bot.act", true, &req, &lg, &policy, &inv, &target, &verifier, &mut store, 2_000,
        );
        assert!(matches!(
            r_tenant,
            DispatchOutcome::Rejected {
                status: 403,
                error: "online_admission_required",
                ..
            }
        ));

        // 4. Tampered field after valid signing -> rejected.
        let mut tampered = sign_proof(
            &kp,
            OnlineAdmissionProof {
                admission_id: "adm-tampered".into(),
                tenant_id: TENANT_A.into(),
                bot_id: bid.clone(),
                holder_machine: "mid-home".into(),
                term: 5,
                action_id: "act-1".into(),
                input_digest: dig.clone(),
                expires_at_ms: 10_000,
                signature_hex: String::new(),
            },
        );
        tampered.expires_at_ms = 99_999; // tampered after signing!
        req.admission = Some(tampered);
        let r_tampered = dispatch_bot_act(
            "bot.act", true, &req, &lg, &policy, &inv, &target, &verifier, &mut store, 2_000,
        );
        assert!(matches!(
            r_tampered,
            DispatchOutcome::Rejected {
                status: 403,
                error: "online_admission_required",
                ..
            }
        ));

        // 5. Valid Ed25519-signed proof for TENANT_A -> executes!
        let valid = sign_proof(
            &kp,
            OnlineAdmissionProof {
                admission_id: "adm-1".into(),
                tenant_id: TENANT_A.into(),
                bot_id: bid,
                holder_machine: "mid-home".into(),
                term: 5,
                action_id: "act-1".into(),
                input_digest: dig,
                expires_at_ms: 10_000,
                signature_hex: String::new(),
            },
        );
        req.admission = Some(valid);
        let r2 = dispatch_bot_act(
            "bot.act", true, &req, &lg, &policy, &inv, &target, &verifier, &mut store, 2_000,
        );
        assert!(matches!(r2, DispatchOutcome::ExecuteNow { .. }));
    }

    #[test]
    fn stale_term_returns_409() {
        let (lg, policy, inv, target, bid, _kp, verifier) = fixture();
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
        let out = dispatch_bot_act(
            "bot.act", true, &req, &lg, &policy, &inv, &target, &verifier, &mut store, 2_000,
        );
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
