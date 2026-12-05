//! Bot authorization choke point: two-tier enforcement, human ∩ bot intersection,
//! fail-closed org policy staleness, and enrolled-desktop workload isolation.
//!
//! Key invariants enforced:
//! - Cached org policy (max 15 min) is ONLY sufficient for `ActionTier::ReadLocal`
//!   (reads and UI projections).
//! - Any `ActionTier::MutatingExternal` action on an org bot (state-mutating, secret-using,
//!   CAD-writing, order, external effect) ALWAYS returns `Decision::RequireOnlineAdmission`,
//!   forcing an online authority admission claim in the same serial transaction as
//!   `(holder, term, expiry)` — eliminating the 15-min stale-target window.
//! - Interactive calls intersect `invoking_user_caps ∩ bot_grants` so a low-privilege user
//!   can never escalate privileges through an org bot.
//! - Unattended routines require an active, unexpired, budget-bounded `ServiceGrant`.
//! - Non-isolated enrolled desktops are strictly view-only (`ReadLocal` only).

use super::ident::{ActionTier, BotId, MachineKind, Owner};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Maximum age (15 minutes) for a cached org policy before failing closed (law I14).
pub const ORG_POLICY_MAX_AGE_MS: u64 = 900_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantEffect {
    Allow,
    Approve,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotGrant {
    pub id: String,
    pub capability: String,
    /// e.g. "machine", "project", "secret", "mcp", "skill", "room", "*"
    pub resource_kind: String,
    /// Exact resource, prefix ending with `*`, or `*`
    pub resource: String,
    pub effect: GrantEffect,
    pub expires_at_ms: Option<u64>,
    pub revoked: bool,
}

impl BotGrant {
    pub fn matches(&self, cap: &str, resource_kind: &str, resource: &str, now_ms: u64) -> Option<u8> {
        if self.revoked {
            return None;
        }
        if let Some(exp) = self.expires_at_ms {
            if now_ms >= exp {
                return None;
            }
        }
        if self.capability != "*" && self.capability != cap {
            return None;
        }
        if self.resource_kind != "*" && self.resource_kind != resource_kind {
            return None;
        }
        // Return specificity score (higher = more specific): exact=3, prefix=2, wildcard=1.
        if self.resource == resource {
            Some(3)
        } else if let Some(prefix) = self.resource.strip_suffix('*') {
            if prefix.is_empty() {
                Some(1)
            } else if resource.starts_with(prefix) {
                Some(2)
            } else {
                None
            }
        } else {
            None
        }
    }
}

/// Sponsor/budget/expiry-bounded service grant required for unattended org routines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceGrant {
    pub sponsor_user_id: String,
    pub allowed_caps: HashSet<String>,
    pub expires_at_ms: u64,
    pub remaining_budget_cents: u64,
    pub revoked: bool,
}

/// Who initiated the bot call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvocationContext {
    /// Interactive call initiated by a human user; their own capabilities MUST be intersected.
    Interactive {
        user_id: String,
        user_caps: HashSet<String>,
    },
    /// Unattended routine/webhook call; requires an explicit bounded `ServiceGrant`.
    UnattendedRoutine {
        service_grant: Option<ServiceGrant>,
        estimated_cost_cents: u64,
    },
}

/// Target machine properties verified from the target's own enrollment state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetContext {
    pub machine_id: String,
    pub kind: MachineKind,
    /// True iff the target enforces local OS/container/sandbox workload isolation for org bots.
    pub process_isolated: bool,
    /// For enrolled personal desktops, whether the desktop owner consented to this org bot.
    pub owner_consented: bool,
}

/// Synced policy snapshot held by the hub (home or target).
#[derive(Debug, Clone)]
pub struct BotPolicySnapshot {
    pub bid: BotId,
    pub owner: Owner,
    pub active: bool,
    pub policy_blocked: bool,
    /// Definition ceiling: capabilities the bot is ever allowed to use.
    pub definition_caps: HashSet<String>,
    pub grants: Vec<BotGrant>,
    /// Epoch ms when this org policy copy was last verified with the control plane.
    pub fetched_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthzRequest<'a> {
    pub capability: &'a str,
    pub resource_kind: &'a str,
    pub resource: &'a str,
    pub invocation: &'a InvocationContext,
    pub target: &'a TargetContext,
    pub now_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum Decision {
    /// Read/projection action permitted locally against a fresh policy.
    AllowRead,
    /// Personal bot action permitted by local owner switches.
    AllowPersonal,
    /// Org mutating/external action passed local checks and MUST obtain an online authority
    /// admission claim in the same serial transaction as `(holder, term, expiry)` before running.
    RequireOnlineAdmission {
        capability: String,
        resource_kind: String,
        resource: String,
    },
    /// Requires explicit human/admin approval gate.
    Ask {
        rule: String,
        reason_code: String,
    },
    /// Denied (fail-closed).
    Deny {
        rule: String,
        reason_code: String,
    },
}

/// Evaluate authorization for a bot action.
/// Pure function enforcing fail-closed defaults, human ∩ bot intersection, desktop isolation,
/// 15-minute org policy staleness, and mandatory online admission for mutating/external org actions.
pub fn decide(policy: &BotPolicySnapshot, req: &AuthzRequest<'_>) -> Decision {
    let tier = ActionTier::for_capability(req.capability);

    if !policy.active {
        return Decision::Deny {
            rule: "bot.inactive".into(),
            reason_code: "authz.bot_disabled".into(),
        };
    }
    if policy.policy_blocked {
        return Decision::Deny {
            rule: "bot.policy_blocked".into(),
            reason_code: "authz.policy_blocked".into(),
        };
    }

    // 1. Definition ceiling (applies to both personal and org bots).
    if !policy.definition_caps.contains("*") && !policy.definition_caps.contains(req.capability) {
        return Decision::Deny {
            rule: "definition.ceiling".into(),
            reason_code: "authz.outside_definition".into(),
        };
    }

    // Personal bots use local switches and are not gated by Enterprise control-plane staleness.
    if !policy.owner.is_org() {
        return match evaluate_grants(&policy.grants, req) {
            Some((GrantEffect::Deny, id)) => Decision::Deny {
                rule: id,
                reason_code: "authz.grant_denied".into(),
            },
            Some((GrantEffect::Approve, id)) => Decision::Ask {
                rule: id,
                reason_code: "authz.approval_required".into(),
            },
            Some((GrantEffect::Allow, _)) => match tier {
                ActionTier::ReadLocal => Decision::AllowRead,
                ActionTier::MutatingExternal => Decision::AllowPersonal,
            },
            None => Decision::Deny {
                rule: "default.deny".into(),
                reason_code: "authz.no_matching_grant".into(),
            },
        };
    }

    // --- Org Bot Enforcement ---

    // 2. Law I14 `org_bot_fails_closed`: stale org policy denies everything (> 15 min).
    if req.now_ms.saturating_sub(policy.fetched_at_ms) > ORG_POLICY_MAX_AGE_MS {
        return Decision::Deny {
            rule: "org.policy_stale".into(),
            reason_code: "authz.org_policy_stale".into(),
        };
    }

    // 3. Enrolled personal desktop rules: owner consent + mandatory workload isolation for mutations.
    if req.target.kind == MachineKind::Desktop {
        if !req.target.owner_consented {
            return Decision::Deny {
                rule: "desktop.no_consent".into(),
                reason_code: "authz.desktop_consent_required".into(),
            };
        }
        if tier == ActionTier::MutatingExternal && !req.target.process_isolated {
            return Decision::Deny {
                rule: "desktop.isolation_required".into(),
                reason_code: "authz.desktop_not_isolated".into(),
            };
        }
    }

    // 4. Caller intersection: Human ∩ Bot for interactive calls; ServiceGrant for unattended routines.
    match req.invocation {
        InvocationContext::Interactive { user_caps, .. } => {
            if !user_caps.contains("*") && !user_caps.contains(req.capability) {
                return Decision::Deny {
                    rule: "intersection.user_lacks_cap".into(),
                    reason_code: "authz.human_cap_missing".into(),
                };
            }
        }
        InvocationContext::UnattendedRoutine {
            service_grant,
            estimated_cost_cents,
        } => {
            let Some(sg) = service_grant else {
                return Decision::Deny {
                    rule: "routine.missing_service_grant".into(),
                    reason_code: "authz.service_grant_required".into(),
                };
            };
            if sg.revoked || req.now_ms >= sg.expires_at_ms {
                return Decision::Deny {
                    rule: "routine.service_grant_expired".into(),
                    reason_code: "authz.service_grant_expired".into(),
                };
            }
            if !sg.allowed_caps.contains("*") && !sg.allowed_caps.contains(req.capability) {
                return Decision::Deny {
                    rule: "routine.service_grant_cap".into(),
                    reason_code: "authz.service_grant_cap_missing".into(),
                };
            }
            if *estimated_cost_cents > sg.remaining_budget_cents {
                return Decision::Deny {
                    rule: "routine.service_grant_budget".into(),
                    reason_code: "authz.service_grant_budget_exceeded".into(),
                };
            }
        }
    }

    // 5. Grant evaluation: most specific resource first, Deny > Approve > Allow, default deny.
    match evaluate_grants(&policy.grants, req) {
        Some((GrantEffect::Deny, id)) => Decision::Deny {
            rule: id,
            reason_code: "authz.grant_denied".into(),
        },
        Some((GrantEffect::Approve, id)) => Decision::Ask {
            rule: id,
            reason_code: "authz.approval_required".into(),
        },
        Some((GrantEffect::Allow, _)) => match tier {
            // Read/projection may proceed on fresh cached policy (<= 15 min).
            ActionTier::ReadLocal => Decision::AllowRead,
            // State-mutating / external / secret / CAD-write / order MUST do online admission.
            ActionTier::MutatingExternal => Decision::RequireOnlineAdmission {
                capability: req.capability.to_string(),
                resource_kind: req.resource_kind.to_string(),
                resource: req.resource.to_string(),
            },
        },
        None => Decision::Deny {
            rule: "default.deny".into(),
            reason_code: "authz.no_matching_grant".into(),
        },
    }
}

fn evaluate_grants(grants: &[BotGrant], req: &AuthzRequest<'_>) -> Option<(GrantEffect, String)> {
    let mut best_specificity = 0u8;
    let mut best_effect: Option<(GrantEffect, String)> = None;

    for g in grants {
        let Some(spec) = g.matches(req.capability, req.resource_kind, req.resource, req.now_ms) else {
            continue;
        };
        if spec > best_specificity {
            best_specificity = spec;
            best_effect = Some((g.effect, g.id.clone()));
        } else if spec == best_specificity {
            // Tie-break at same specificity: Deny > Approve > Allow.
            let rank = |e: GrantEffect| match e {
                GrantEffect::Deny => 3,
                GrantEffect::Approve => 2,
                GrantEffect::Allow => 1,
            };
            if best_effect.as_ref().map_or(true, |(cur, _)| rank(g.effect) > rank(*cur)) {
                best_effect = Some((g.effect, g.id.clone()));
            }
        }
    }
    best_effect
}

#[cfg(test)]
mod tests {
    use super::*;

    fn org_policy(fetched_at_ms: u64) -> BotPolicySnapshot {
        BotPolicySnapshot {
            bid: BotId::new("B01ORG00000000000000000001"),
            owner: Owner::Org {
                tenant: "00000000-0000-0000-0000-000000000001".into(),
                bot: "00000000-0000-0000-0000-000000000002".into(),
            },
            active: true,
            policy_blocked: false,
            definition_caps: ["design.read", "design.write", "order.place", "thread.launch"]
                .into_iter()
                .map(String::from)
                .collect(),
            grants: vec![
                BotGrant {
                    id: "g-read".into(),
                    capability: "design.read".into(),
                    resource_kind: "project".into(),
                    resource: "acme/*".into(),
                    effect: GrantEffect::Allow,
                    expires_at_ms: None,
                    revoked: false,
                },
                BotGrant {
                    id: "g-write".into(),
                    capability: "design.write".into(),
                    resource_kind: "project".into(),
                    resource: "acme/psu".into(),
                    effect: GrantEffect::Allow,
                    expires_at_ms: None,
                    revoked: false,
                },
                BotGrant {
                    id: "g-order".into(),
                    capability: "order.place".into(),
                    resource_kind: "project".into(),
                    resource: "acme/psu".into(),
                    effect: GrantEffect::Approve,
                    expires_at_ms: None,
                    revoked: false,
                },
            ],
            fetched_at_ms,
        }
    }

    fn cloud_target() -> TargetContext {
        TargetContext {
            machine_id: "vm-1".into(),
            kind: MachineKind::Cloud,
            process_isolated: true,
            owner_consented: true,
        }
    }

    #[test]
    fn read_uses_fresh_cache_but_mutating_requires_online_admission() {
        let p = org_policy(1_000);
        let inv = InvocationContext::Interactive {
            user_id: "u1".into(),
            user_caps: ["design.read", "design.write"]
                .into_iter()
                .map(String::from)
                .collect(),
        };
        let target = cloud_target();

        // Read tier -> AllowRead on fresh policy.
        let r = decide(
            &p,
            &AuthzRequest {
                capability: "design.read",
                resource_kind: "project",
                resource: "acme/psu",
                invocation: &inv,
                target: &target,
                now_ms: 2_000,
            },
        );
        assert_eq!(r, Decision::AllowRead);

        // Mutating tier -> MUST return RequireOnlineAdmission (never AllowRead/AllowPersonal).
        let w = decide(
            &p,
            &AuthzRequest {
                capability: "design.write",
                resource_kind: "project",
                resource: "acme/psu",
                invocation: &inv,
                target: &target,
                now_ms: 2_000,
            },
        );
        assert!(matches!(w, Decision::RequireOnlineAdmission { .. }));
    }

    #[test]
    fn human_bot_intersection_prevents_privilege_escalation() {
        let p = org_policy(1_000);
        // Low-privilege user only has design.read, NOT design.write.
        let low_priv = InvocationContext::Interactive {
            user_id: "intern".into(),
            user_caps: ["design.read"].into_iter().map(String::from).collect(),
        };
        let target = cloud_target();

        let d = decide(
            &p,
            &AuthzRequest {
                capability: "design.write",
                resource_kind: "project",
                resource: "acme/psu",
                invocation: &low_priv,
                target: &target,
                now_ms: 2_000,
            },
        );
        assert_eq!(
            d,
            Decision::Deny {
                rule: "intersection.user_lacks_cap".into(),
                reason_code: "authz.human_cap_missing".into(),
            }
        );
    }

    #[test]
    fn stale_org_policy_fails_closed_law_i14() {
        let p = org_policy(1_000);
        let inv = InvocationContext::Interactive {
            user_id: "u1".into(),
            user_caps: ["design.read"].into_iter().map(String::from).collect(),
        };
        let d = decide(
            &p,
            &AuthzRequest {
                capability: "design.read",
                resource_kind: "project",
                resource: "acme/psu",
                invocation: &inv,
                target: &cloud_target(),
                now_ms: 1_000 + ORG_POLICY_MAX_AGE_MS + 1,
            },
        );
        assert_eq!(
            d,
            Decision::Deny {
                rule: "org.policy_stale".into(),
                reason_code: "authz.org_policy_stale".into(),
            }
        );
    }

    #[test]
    fn non_isolated_enrolled_desktop_is_view_only() {
        let p = org_policy(1_000);
        let inv = InvocationContext::Interactive {
            user_id: "u1".into(),
            user_caps: ["design.read", "design.write"]
                .into_iter()
                .map(String::from)
                .collect(),
        };
        let desktop = TargetContext {
            machine_id: "desk-1".into(),
            kind: MachineKind::Desktop,
            process_isolated: false,
            owner_consented: true,
        };

        assert_eq!(
            decide(
                &p,
                &AuthzRequest {
                    capability: "design.read",
                    resource_kind: "project",
                    resource: "acme/psu",
                    invocation: &inv,
                    target: &desktop,
                    now_ms: 2_000,
                }
            ),
            Decision::AllowRead
        );
        assert_eq!(
            decide(
                &p,
                &AuthzRequest {
                    capability: "design.write",
                    resource_kind: "project",
                    resource: "acme/psu",
                    invocation: &inv,
                    target: &desktop,
                    now_ms: 2_000,
                }
            ),
            Decision::Deny {
                rule: "desktop.isolation_required".into(),
                reason_code: "authz.desktop_not_isolated".into(),
            }
        );
    }

    #[test]
    fn unattended_routine_requires_unexpired_budgeted_service_grant() {
        let p = org_policy(1_000);
        let target = cloud_target();

        let no_grant = InvocationContext::UnattendedRoutine {
            service_grant: None,
            estimated_cost_cents: 10,
        };
        assert!(matches!(
            decide(
                &p,
                &AuthzRequest {
                    capability: "design.write",
                    resource_kind: "project",
                    resource: "acme/psu",
                    invocation: &no_grant,
                    target: &target,
                    now_ms: 2_000,
                }
            ),
            Decision::Deny { reason_code, .. } if reason_code == "authz.service_grant_required"
        ));

        let valid_grant = InvocationContext::UnattendedRoutine {
            service_grant: Some(ServiceGrant {
                sponsor_user_id: "eng-lead".into(),
                allowed_caps: ["design.write"].into_iter().map(String::from).collect(),
                expires_at_ms: 10_000,
                remaining_budget_cents: 500,
                revoked: false,
            }),
            estimated_cost_cents: 100,
        };
        assert!(matches!(
            decide(
                &p,
                &AuthzRequest {
                    capability: "design.write",
                    resource_kind: "project",
                    resource: "acme/psu",
                    invocation: &valid_grant,
                    target: &target,
                    now_ms: 2_000,
                }
            ),
            Decision::RequireOnlineAdmission { .. }
        ));
    }
}
