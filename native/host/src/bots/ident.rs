//! Durable bot identity, ownership, and capability-tier types.
//!
//! A bot is a durable principal identified globally by `BotId`, independent of which
//! machine currently holds its lease.

use serde::{Deserialize, Serialize};

/// Global fleet-wide bot identifier ("B" + Crockford ULID, or legacy `uber.uid`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BotId(pub String);

impl BotId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Canonical bot address used as thread launcher and intent destination (`bot:<bid>`).
    pub fn addr(&self) -> String {
        format!("bot:{}", self.0)
    }

    /// Validate that a `BotId` is non-empty and safe for filenames, wire keys, and SQL.
    pub fn is_valid(&self) -> bool {
        !self.0.is_empty()
            && self.0.len() <= 64
            && self
                .0
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }
}

impl std::fmt::Display for BotId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Who owns a bot principal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Owner {
    Person { fleet: String },
    Org { tenant: String, bot: String },
}

impl Owner {
    pub fn is_org(&self) -> bool {
        matches!(self, Owner::Org { .. })
    }
}

/// Replication tier for a non-home machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplicaLevel {
    Cold,
    Warm,
}

/// Lease lifecycle state. `Offered` never authorizes any machine to act (law I3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseState {
    Held,
    Offered,
}

/// Machine enrollment kind for authorization and placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineKind {
    Cloud,
    Desktop,
    Selfhosted,
}

/// Action latency and fencing tier.
///
/// `ReadLocal` may be evaluated against a fresh cached org policy (<= 15 min) so interactive
/// UI projections never stall on WAN RTTs. `MutatingExternal` MUST require an online authority
/// admission claim in the same serial transaction as `(holder, term, expiry)` for org bots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionTier {
    ReadLocal,
    MutatingExternal,
}

impl ActionTier {
    /// Classify a capability name into its enforcement tier. Unknown capabilities fail closed
    /// into `MutatingExternal`.
    pub fn for_capability(cap: &str) -> Self {
        match cap {
            "design.read" | "thread.read" | "project.list" | "projection.read" | "board.read" => {
                ActionTier::ReadLocal
            }
            _ => ActionTier::MutatingExternal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_id_validation_rejects_traversal_and_empty() {
        assert!(BotId::new("B01JDF8Z3K4M5N6P7Q8R9S0T1V").is_valid());
        assert!(BotId::new("uber_main-1").is_valid());
        assert!(!BotId::new("").is_valid());
        assert!(!BotId::new("../escape").is_valid());
        assert!(!BotId::new("bot/slash").is_valid());
        assert!(!BotId::new("bot with space").is_valid());
    }

    #[test]
    fn unknown_capability_defaults_to_mutating_external() {
        assert_eq!(ActionTier::for_capability("design.read"), ActionTier::ReadLocal);
        assert_eq!(ActionTier::for_capability("thread.read"), ActionTier::ReadLocal);
        assert_eq!(ActionTier::for_capability("design.write"), ActionTier::MutatingExternal);
        assert_eq!(ActionTier::for_capability("secret.use:gh"), ActionTier::MutatingExternal);
        assert_eq!(ActionTier::for_capability("order.place"), ActionTier::MutatingExternal);
        assert_eq!(ActionTier::for_capability("unknown.future.cap"), ActionTier::MutatingExternal);
    }
}
