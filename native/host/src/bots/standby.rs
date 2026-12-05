//! Synchronous standby durability for protected watermarks.
//!
//! When a bot has configured warm standby(s) under synchronous durability, protected
//! watermarks (acknowledged protected inputs and committed journal heads) MUST NOT
//! advance until both the home and the required warm standby(s) have fsynced the
//! sequence number with a matching hash chain.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Durability policy for advancing protected watermarks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum StandbyDurabilityPolicy {
    /// No warm standby configured: local fsync suffices.
    SingleNode,
    /// All named warm standbys must fsync `seq` with matching hash before acknowledging.
    SyncAll { required_standbys: Vec<String> },
    /// At least `min_standbys` distinct warm standbys must fsync `seq` with matching hash.
    SyncQuorum { min_standbys: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandbyAck {
    pub standby_mid: String,
    pub fsynced_seq: u64,
    pub chain_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StandbyError {
    /// Standby acknowledged a different chain hash than the home's committed hash for `seq`.
    HashMismatch {
        seq: u64,
        expected: String,
        got: String,
    },
    /// Sequence number is unknown or ahead of local fsynced state.
    AheadOfLocal { local: u64, acked: u64 },
    /// No recorded local chain hash exists for this sequence number (fail closed).
    UnknownSeq { seq: u64 },
}

/// Tracks local and warm-standby fsync watermarks for one bot journal.
#[derive(Debug, Clone)]
pub struct StandbyWatermark {
    policy: StandbyDurabilityPolicy,
    local_fsynced_seq: u64,
    /// Map of `seq -> chain_hash` for locally fsynced entries awaiting standby confirmation.
    local_hashes: HashMap<u64, String>,
    /// Per-standby highest verified fsynced sequence number.
    standby_acks: HashMap<String, u64>,
    /// Highest protected watermark proven durable under `policy`.
    protected_seq: u64,
}

impl StandbyWatermark {
    pub fn new(policy: StandbyDurabilityPolicy) -> Self {
        Self {
            policy,
            local_fsynced_seq: 0,
            local_hashes: HashMap::new(),
            standby_acks: HashMap::new(),
            protected_seq: 0,
        }
    }

    pub fn local_fsynced_seq(&self) -> u64 {
        self.local_fsynced_seq
    }

    pub fn protected_seq(&self) -> u64 {
        self.protected_seq
    }

    /// Record that the home hub has locally fsynced journal sequence `seq` with `chain_hash`.
    pub fn record_local_fsync(&mut self, seq: u64, chain_hash: impl Into<String>) {
        let hash = chain_hash.into();
        if seq > self.local_fsynced_seq {
            self.local_fsynced_seq = seq;
        }
        self.local_hashes.insert(seq, hash);
        self.recompute_protected();
    }

    /// Record a synchronous fsync acknowledgement from a warm standby.
    /// Rejects acknowledgements whose `chain_hash` does not match the home's committed hash.
    pub fn record_standby_ack(&mut self, ack: StandbyAck) -> Result<u64, StandbyError> {
        if ack.fsynced_seq > self.local_fsynced_seq {
            return Err(StandbyError::AheadOfLocal {
                local: self.local_fsynced_seq,
                acked: ack.fsynced_seq,
            });
        }
        let Some(expected) = self.local_hashes.get(&ack.fsynced_seq) else {
            return Err(StandbyError::UnknownSeq {
                seq: ack.fsynced_seq,
            });
        };
        if expected != &ack.chain_hash {
            return Err(StandbyError::HashMismatch {
                seq: ack.fsynced_seq,
                expected: expected.clone(),
                got: ack.chain_hash,
            });
        }
        let entry = self.standby_acks.entry(ack.standby_mid).or_insert(0);
        if ack.fsynced_seq > *entry {
            *entry = ack.fsynced_seq;
        }
        self.recompute_protected();
        Ok(self.protected_seq)
    }

    /// True iff `seq` is durably protected under the configured standby policy and may be
    /// acknowledged to callers as committed.
    pub fn is_protected(&self, seq: u64) -> bool {
        seq <= self.protected_seq
    }

    fn recompute_protected(&mut self) {
        let candidate = match &self.policy {
            StandbyDurabilityPolicy::SingleNode => self.local_fsynced_seq,
            StandbyDurabilityPolicy::SyncAll { required_standbys } => {
                if required_standbys.is_empty() {
                    self.local_fsynced_seq
                } else {
                    required_standbys
                        .iter()
                        .map(|m| self.standby_acks.get(m).copied().unwrap_or(0))
                        .min()
                        .unwrap_or(0)
                        .min(self.local_fsynced_seq)
                }
            }
            StandbyDurabilityPolicy::SyncQuorum { min_standbys } => {
                if *min_standbys == 0 {
                    self.local_fsynced_seq
                } else if self.standby_acks.len() < *min_standbys {
                    0
                } else {
                    let mut seqs: Vec<u64> = self.standby_acks.values().copied().collect();
                    seqs.sort_unstable_by(|a, b| b.cmp(a));
                    seqs[*min_standbys - 1].min(self.local_fsynced_seq)
                }
            }
        };
        if candidate > self.protected_seq {
            self.protected_seq = candidate;
            // Prune hashes strictly below the protected watermark.
            self.local_hashes.retain(|&s, _| s >= self.protected_seq);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_watermark_waits_for_sync_standby_fsync() {
        let mut wm = StandbyWatermark::new(StandbyDurabilityPolicy::SyncAll {
            required_standbys: vec!["mid-standby-1".into()],
        });

        wm.record_local_fsync(10, "sha256:aaa");
        assert_eq!(wm.local_fsynced_seq(), 10);
        // MUST NOT advance before standby fsync ack.
        assert_eq!(wm.protected_seq(), 0);
        assert!(!wm.is_protected(10));

        // Mismatched hash MUST be rejected and NOT advance watermark.
        let bad = wm.record_standby_ack(StandbyAck {
            standby_mid: "mid-standby-1".into(),
            fsynced_seq: 10,
            chain_hash: "sha256:wrong".into(),
        });
        assert!(matches!(bad, Err(StandbyError::HashMismatch { seq: 10, .. })));
        assert_eq!(wm.protected_seq(), 0);

        // Matching fsync ack advances protected watermark immediately.
        let p = wm
            .record_standby_ack(StandbyAck {
                standby_mid: "mid-standby-1".into(),
                fsynced_seq: 10,
                chain_hash: "sha256:aaa".into(),
            })
            .unwrap();
        assert_eq!(p, 10);
        assert!(wm.is_protected(10));
    }

    #[test]
    fn quorum_standby_advances_at_kth_highest_ack() {
        let mut wm = StandbyWatermark::new(StandbyDurabilityPolicy::SyncQuorum { min_standbys: 2 });
        wm.record_local_fsync(20, "h20");
        wm.record_local_fsync(25, "h25");

        wm.record_standby_ack(StandbyAck {
            standby_mid: "s1".into(),
            fsynced_seq: 25,
            chain_hash: "h25".into(),
        })
        .unwrap();
        assert_eq!(wm.protected_seq(), 0);

        wm.record_standby_ack(StandbyAck {
            standby_mid: "s2".into(),
            fsynced_seq: 20,
            chain_hash: "h20".into(),
        })
        .unwrap();
        assert_eq!(wm.protected_seq(), 20);
        assert!(wm.is_protected(20));
        assert!(!wm.is_protected(25));
    }

    #[test]
    fn unknown_seq_fails_closed() {
        let mut wm = StandbyWatermark::new(StandbyDurabilityPolicy::SyncAll {
            required_standbys: vec!["s1".into()],
        });
        wm.record_local_fsync(10, "h10");
        // Sequence 5 was never recorded locally -> MUST fail closed with UnknownSeq.
        let err = wm.record_standby_ack(StandbyAck {
            standby_mid: "s1".into(),
            fsynced_seq: 5,
            chain_hash: "h5".into(),
        });
        assert_eq!(err, Err(StandbyError::UnknownSeq { seq: 5 }));
        assert_eq!(wm.protected_seq(), 0);
    }
}
