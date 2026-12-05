//! Dense per-audience projections (no sparse sequence-number metadata leaks).
//!
//! When an org bot serves multiple audiences with different project/thread ACLs, exposing raw
//! journal sequence numbers leaks the existence and frequency of hidden private activity via
//! sequence gaps (e.g. seeing seq 1, 2, 17). Each audience therefore receives a densely
//! numbered stream `(epoch, dense_seq = 1, 2, 3, ...)` containing ONLY items visible to that
//! audience. Revoking an audience's access bumps `epoch` and re-projects contiguously so the
//! client replaces its cached view cleanly.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AudienceId(pub String);

impl AudienceId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

/// Canonical journal item with its ACL scope tag (e.g. project or room scope).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalEntry {
    pub raw_seq: u64,
    pub scope: String,
    pub payload: serde_json::Value,
}

/// One densely numbered item delivered to a specific audience.
/// Notice `raw_seq` is intentionally omitted from the wire struct!
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectedEntry {
    pub epoch: u64,
    pub dense_seq: u64,
    pub scope: String,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudienceCursor {
    pub epoch: u64,
    pub head_dense_seq: u64,
}

#[derive(Debug, Clone)]
struct AudienceView {
    epoch: u64,
    allowed_scopes: HashSet<String>,
    entries: Vec<ProjectedEntry>,
}

/// Maintains densely numbered per-audience views over a canonical journal.
#[derive(Debug, Default)]
pub struct ProjectionIndex {
    canonical: Vec<CanonicalEntry>,
    audiences: HashMap<AudienceId, AudienceView>,
}

impl ProjectionIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register or grant scopes to an audience. Granting additional scopes rebuilds the view
    /// under a new epoch so previously hidden items appear cleanly in dense order.
    pub fn set_audience_scopes(&mut self, audience: AudienceId, scopes: HashSet<String>) -> AudienceCursor {
        let next_epoch = self
            .audiences
            .get(&audience)
            .map_or(1, |v| v.epoch.saturating_add(1));
        let mut entries = Vec::new();
        for item in &self.canonical {
            if scopes.contains("*") || scopes.contains(&item.scope) {
                let dense_seq = (entries.len() as u64) + 1;
                entries.push(ProjectedEntry {
                    epoch: next_epoch,
                    dense_seq,
                    scope: item.scope.clone(),
                    payload: item.payload.clone(),
                });
            }
        }
        let head = entries.len() as u64;
        self.audiences.insert(
            audience,
            AudienceView {
                epoch: next_epoch,
                allowed_scopes: scopes,
                entries,
            },
        );
        AudienceCursor {
            epoch: next_epoch,
            head_dense_seq: head,
        }
    }

    /// Revoke a scope from an audience: bumps `epoch` and densely renumbers remaining items.
    pub fn revoke_scope(&mut self, audience: &AudienceId, scope: &str) -> Option<AudienceCursor> {
        let mut scopes = self.audiences.get(audience)?.allowed_scopes.clone();
        scopes.remove(scope);
        Some(self.set_audience_scopes(audience.clone(), scopes))
    }

    /// Append a new canonical journal entry; only audiences authorized for `scope` receive
    /// the next contiguous `dense_seq`.
    pub fn append(&mut self, scope: impl Into<String>, payload: serde_json::Value) -> u64 {
        let raw_seq = (self.canonical.len() as u64) + 1;
        let entry = CanonicalEntry {
            raw_seq,
            scope: scope.into(),
            payload,
        };
        for view in self.audiences.values_mut() {
            if view.allowed_scopes.contains("*") || view.allowed_scopes.contains(&entry.scope) {
                let dense_seq = (view.entries.len() as u64) + 1;
                view.entries.push(ProjectedEntry {
                    epoch: view.epoch,
                    dense_seq,
                    scope: entry.scope.clone(),
                    payload: entry.payload.clone(),
                });
            }
        }
        self.canonical.push(entry);
        raw_seq
    }

    /// Pull entries for `audience` strictly after `after_dense_seq` in `client_epoch`.
    /// If `client_epoch != current_epoch`, returns `(current_epoch, full_reset=true, all_entries)`
    /// so the client replaces its stale view cleanly.
    pub fn pull(
        &self,
        audience: &AudienceId,
        client_epoch: u64,
        after_dense_seq: u64,
    ) -> Option<(u64, bool /*reset*/, Vec<ProjectedEntry>)> {
        let view = self.audiences.get(audience)?;
        if client_epoch != view.epoch {
            return Some((view.epoch, true, view.entries.clone()));
        }
        let start = (after_dense_seq as usize).min(view.entries.len());
        Some((view.epoch, false, view.entries[start..].to_vec()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hidden_private_entries_leave_zero_sequence_gaps() {
        let mut idx = ProjectionIndex::new();
        let pub_aud = AudienceId::new("role:engineer");
        let sec_aud = AudienceId::new("role:security");

        idx.set_audience_scopes(pub_aud.clone(), ["acme/psu"].into_iter().map(String::from).collect());
        idx.set_audience_scopes(
            sec_aud.clone(),
            ["acme/psu", "acme/secret-chip"].into_iter().map(String::from).collect(),
        );

        idx.append("acme/psu", json!({"msg": "a"}));           // raw 1
        idx.append("acme/secret-chip", json!({"msg": "s1"}));  // raw 2 (hidden from engineer)
        idx.append("acme/secret-chip", json!({"msg": "s2"}));  // raw 3 (hidden from engineer)
        idx.append("acme/psu", json!({"msg": "b"}));           // raw 4
        idx.append("acme/psu", json!({"msg": "c"}));           // raw 5

        let (epoch, reset, eng_items) = idx.pull(&pub_aud, 1, 0).unwrap();
        assert_eq!(epoch, 1);
        assert!(!reset);
        let seqs: Vec<u64> = eng_items.iter().map(|e| e.dense_seq).collect();
        // Strictly contiguous 1, 2, 3 — zero gaps revealing raw 2 & 3!
        assert_eq!(seqs, vec![1, 2, 3]);
        assert!(eng_items.iter().all(|e| e.scope == "acme/psu"));
    }

    #[test]
    fn revocation_bumps_epoch_and_triggers_clean_dense_reset() {
        let mut idx = ProjectionIndex::new();
        let aud = AudienceId::new("user:alex");
        idx.set_audience_scopes(
            aud.clone(),
            ["acme/psu", "acme/board-b"].into_iter().map(String::from).collect(),
        );
        idx.append("acme/psu", json!({"n": 1}));
        idx.append("acme/board-b", json!({"n": 2}));
        idx.append("acme/psu", json!({"n": 3}));

        let cur = idx.revoke_scope(&aud, "acme/board-b").unwrap();
        assert_eq!(cur.epoch, 2);
        assert_eq!(cur.head_dense_seq, 2);

        // Client still on epoch 1 gets reset=true with contiguous [1, 2] of acme/psu only.
        let (epoch, reset, items) = idx.pull(&aud, 1, 3).unwrap();
        assert_eq!(epoch, 2);
        assert!(reset);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].dense_seq, 1);
        assert_eq!(items[1].dense_seq, 2);
        assert!(items.iter().all(|e| e.scope == "acme/psu"));
    }
}
