//! Hard `Action` / `Receipt` state machine with `outcome_unknown` protection.
//!
//! A timeout, provider restart, or lease change while a side-effecting action is `Running`
//! can NEVER prove that the external service rejected the call. Such actions transition to
//! `OutcomeUnknown` and strictly forbid blind automatic retry until reconciled.

use super::ident::BotId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

/// Uniquely identifies an action invocation at both authority and target.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ActionKey {
    pub realm: String,
    pub bot_id: BotId,
    pub action_id: String,
}

/// Hard lifecycle states for a cross-machine or external action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionState {
    Reserved,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    OutcomeUnknown,
}

impl ActionState {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            ActionState::Succeeded | ActionState::Failed | ActionState::Cancelled
        )
    }

    /// Structured client localization key (clients translate from en/es/ja catalogs).
    pub fn label_key(self) -> &'static str {
        match self {
            ActionState::Reserved => "action.state.reserved",
            ActionState::Running => "action.state.running",
            ActionState::Succeeded => "action.state.succeeded",
            ActionState::Failed => "action.state.failed",
            ActionState::Cancelled => "action.state.cancelled",
            ActionState::OutcomeUnknown => "action.state.outcome_unknown",
        }
    }
}

/// Durable record for one action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionRecord {
    pub key: ActionKey,
    pub term: u64,
    pub input_digest: String,
    pub state: ActionState,
    pub side_effecting: bool,
    pub result_summary: Option<String>,
    pub reason_code: Option<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

/// Wire receipt returned to callers and clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub key: ActionKey,
    pub term: u64,
    pub input_digest: String,
    pub state: ActionState,
    pub label_key: String,
    pub reason_code: Option<String>,
    pub result_summary: Option<String>,
}

impl From<&ActionRecord> for Receipt {
    fn from(r: &ActionRecord) -> Self {
        Self {
            key: r.key.clone(),
            term: r.term,
            input_digest: r.input_digest.clone(),
            state: r.state,
            label_key: r.state.label_key().to_string(),
            reason_code: r.reason_code.clone(),
            result_summary: r.result_summary.clone(),
        }
    }
}

/// Explicit operator reconciliation for an `OutcomeUnknown` action after checking the external service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReconcileVerdict {
    ConfirmedSucceeded,
    ConfirmedNotApplied,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionError {
    /// Same `(realm, bot_id, action_id)` submitted with a different `input_digest`.
    DigestMismatch { expected: String, got: String },
    /// Action is in `OutcomeUnknown` — blind retry is strictly forbidden.
    OutcomeUnknownNoAutoRetry { receipt: Receipt },
    /// Action is already `Reserved` or `Running`.
    AlreadyInFlight { receipt: Receipt },
    /// Unknown action key.
    NotFound,
    /// Invalid state transition.
    InvalidTransition { from: ActionState, to: ActionState },
    /// Lease term did not match the reserved term.
    TermMismatch { expected: u64, got: u64 },
    /// Durable persistence failure.
    Io(String),
}

/// Compute canonical SHA-256 hex digest of an action input payload.
pub fn digest_input(canonical_bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(canonical_bytes);
    hex::encode(h.finalize())
}

/// Durable, fsynced store for the `Action`/`Receipt` state machine.
pub struct ActionStore {
    journal_path: Option<PathBuf>,
    records: HashMap<ActionKey, ActionRecord>,
}

impl ActionStore {
    /// In-memory store for pure unit tests.
    pub fn in_memory() -> Self {
        Self {
            journal_path: None,
            records: HashMap::new(),
        }
    }

    /// Open or create a durable fsynced action journal at `path`.
    /// Any side-effecting action left `Running` before a crash is recovered as `OutcomeUnknown`
    /// (`reason_code = "provider_restart"`), never blindly retried.
    pub fn open(path: impl AsRef<Path>, now_ms: u64) -> Result<Self, ActionError> {
        let p = path.as_ref().to_path_buf();
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ActionError::Io(e.to_string()))?;
        }
        let mut records = HashMap::new();
        if p.exists() {
            let f = File::open(&p).map_err(|e| ActionError::Io(e.to_string()))?;
            for line in BufReader::new(f).lines() {
                let Ok(line) = line else { break };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(rec) = serde_json::from_str::<ActionRecord>(trimmed) {
                    records.insert(rec.key.clone(), rec);
                }
            }
        }
        let mut store = Self {
            journal_path: Some(p),
            records,
        };
        store.recover_running_on_startup(now_ms)?;
        Ok(store)
    }

    fn persist(&self, rec: &ActionRecord) -> Result<(), ActionError> {
        let Some(path) = &self.journal_path else {
            return Ok(());
        };
        let mut line = serde_json::to_string(rec).map_err(|e| ActionError::Io(e.to_string()))?;
        line.push('\n');
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|e| ActionError::Io(e.to_string()))?;
        f.write_all(line.as_bytes())
            .map_err(|e| ActionError::Io(e.to_string()))?;
        f.flush().map_err(|e| ActionError::Io(e.to_string()))?;
        f.sync_data().map_err(|e| ActionError::Io(e.to_string()))?;
        Ok(())
    }

    fn recover_running_on_startup(&mut self, now_ms: u64) -> Result<(), ActionError> {
        let keys: Vec<ActionKey> = self
            .records
            .values()
            .filter(|r| r.state == ActionState::Running && r.side_effecting)
            .map(|r| r.key.clone())
            .collect();
        for key in keys {
            self.mark_uncertain(&key, "provider_restart", now_ms)?;
        }
        Ok(())
    }

    pub fn get(&self, key: &ActionKey) -> Option<Receipt> {
        self.records.get(key).map(Receipt::from)
    }

    /// Reserve an action idempotently.
    ///
    /// - If the same `(realm, bot_id, action_id)` + `input_digest` already succeeded/failed/cancelled,
    ///   returns the existing `Receipt` (law I7 `intent_once`).
    /// - If it is in `OutcomeUnknown`, returns `Err(ActionError::OutcomeUnknownNoAutoRetry)` so
    ///   callers never blind-retry an uncertain external side effect.
    /// - If the same key is reused with a different `input_digest`, returns `Err(ActionError::DigestMismatch)`.
    pub fn reserve(
        &mut self,
        key: ActionKey,
        term: u64,
        input_digest: impl Into<String>,
        side_effecting: bool,
        now_ms: u64,
    ) -> Result<(Receipt, bool /*newly_reserved*/), ActionError> {
        let input_digest = input_digest.into();
        if let Some(existing) = self.records.get(&key) {
            if existing.input_digest != input_digest {
                return Err(ActionError::DigestMismatch {
                    expected: existing.input_digest.clone(),
                    got: input_digest,
                });
            }
            let receipt = Receipt::from(existing);
            return match existing.state {
                ActionState::OutcomeUnknown => {
                    Err(ActionError::OutcomeUnknownNoAutoRetry { receipt })
                }
                ActionState::Reserved | ActionState::Running => {
                    Err(ActionError::AlreadyInFlight { receipt })
                }
                ActionState::Succeeded | ActionState::Failed | ActionState::Cancelled => {
                    Ok((receipt, false))
                }
            };
        }

        let rec = ActionRecord {
            key: key.clone(),
            term,
            input_digest,
            state: ActionState::Reserved,
            side_effecting,
            result_summary: None,
            reason_code: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        };
        self.persist(&rec)?;
        let receipt = Receipt::from(&rec);
        self.records.insert(key, rec);
        Ok((receipt, true))
    }

    /// Transition `Reserved -> Running` for matching `term`.
    pub fn mark_running(&mut self, key: &ActionKey, term: u64, now_ms: u64) -> Result<Receipt, ActionError> {
        let rec = self.records.get(key).ok_or(ActionError::NotFound)?;
        if rec.term != term {
            return Err(ActionError::TermMismatch {
                expected: rec.term,
                got: term,
            });
        }
        if rec.state != ActionState::Reserved {
            return Err(ActionError::InvalidTransition {
                from: rec.state,
                to: ActionState::Running,
            });
        }
        let mut next = rec.clone();
        next.state = ActionState::Running;
        next.updated_at_ms = now_ms;
        self.persist(&next)?;
        let receipt = Receipt::from(&next);
        self.records.insert(key.clone(), next);
        Ok(receipt)
    }

    /// Transition `Running -> Succeeded`.
    pub fn mark_succeeded(
        &mut self,
        key: &ActionKey,
        summary: Option<String>,
        now_ms: u64,
    ) -> Result<Receipt, ActionError> {
        let rec = self.records.get(key).ok_or(ActionError::NotFound)?;
        if rec.state != ActionState::Running {
            return Err(ActionError::InvalidTransition {
                from: rec.state,
                to: ActionState::Succeeded,
            });
        }
        let mut next = rec.clone();
        next.state = ActionState::Succeeded;
        next.result_summary = summary;
        next.reason_code = None;
        next.updated_at_ms = now_ms;
        self.persist(&next)?;
        let receipt = Receipt::from(&next);
        self.records.insert(key.clone(), next);
        Ok(receipt)
    }

    /// Transition `Reserved | Running -> Failed` ONLY when the failure is provably before external effect.
    pub fn mark_failed(
        &mut self,
        key: &ActionKey,
        reason_code: impl Into<String>,
        now_ms: u64,
    ) -> Result<Receipt, ActionError> {
        let rec = self.records.get(key).ok_or(ActionError::NotFound)?;
        if !matches!(rec.state, ActionState::Reserved | ActionState::Running) {
            return Err(ActionError::InvalidTransition {
                from: rec.state,
                to: ActionState::Failed,
            });
        }
        let mut next = rec.clone();
        next.state = ActionState::Failed;
        next.reason_code = Some(reason_code.into());
        next.updated_at_ms = now_ms;
        self.persist(&next)?;
        let receipt = Receipt::from(&next);
        self.records.insert(key.clone(), next);
        Ok(receipt)
    }

    /// Transition `Reserved -> Cancelled` (before execution starts).
    pub fn cancel(&mut self, key: &ActionKey, reason_code: impl Into<String>, now_ms: u64) -> Result<Receipt, ActionError> {
        let rec = self.records.get(key).ok_or(ActionError::NotFound)?;
        if rec.state != ActionState::Reserved {
            return Err(ActionError::InvalidTransition {
                from: rec.state,
                to: ActionState::Cancelled,
            });
        }
        let mut next = rec.clone();
        next.state = ActionState::Cancelled;
        next.reason_code = Some(reason_code.into());
        next.updated_at_ms = now_ms;
        self.persist(&next)?;
        let receipt = Receipt::from(&next);
        self.records.insert(key.clone(), next);
        Ok(receipt)
    }

    /// Transition `Running -> OutcomeUnknown` on timeout, provider restart, or lease change.
    pub fn mark_uncertain(
        &mut self,
        key: &ActionKey,
        reason_code: impl Into<String>,
        now_ms: u64,
    ) -> Result<Receipt, ActionError> {
        let rec = self.records.get(key).ok_or(ActionError::NotFound)?;
        if rec.state != ActionState::Running {
            return Err(ActionError::InvalidTransition {
                from: rec.state,
                to: ActionState::OutcomeUnknown,
            });
        }
        let mut next = rec.clone();
        next.state = ActionState::OutcomeUnknown;
        next.reason_code = Some(reason_code.into());
        next.updated_at_ms = now_ms;
        self.persist(&next)?;
        let receipt = Receipt::from(&next);
        self.records.insert(key.clone(), next);
        Ok(receipt)
    }

    /// Explicit human/operator resolution of an `OutcomeUnknown` action.
    pub fn reconcile_outcome_unknown(
        &mut self,
        key: &ActionKey,
        verdict: ReconcileVerdict,
        summary: Option<String>,
        now_ms: u64,
    ) -> Result<Receipt, ActionError> {
        let rec = self.records.get(key).ok_or(ActionError::NotFound)?;
        if rec.state != ActionState::OutcomeUnknown {
            return Err(ActionError::InvalidTransition {
                from: rec.state,
                to: ActionState::Succeeded,
            });
        }
        let mut next = rec.clone();
        next.state = match verdict {
            ReconcileVerdict::ConfirmedSucceeded => ActionState::Succeeded,
            ReconcileVerdict::ConfirmedNotApplied => ActionState::Failed,
        };
        next.result_summary = summary;
        next.reason_code = Some(match verdict {
            ReconcileVerdict::ConfirmedSucceeded => "reconciled.succeeded".into(),
            ReconcileVerdict::ConfirmedNotApplied => "reconciled.not_applied".into(),
        });
        next.updated_at_ms = now_ms;
        self.persist(&next)?;
        let receipt = Receipt::from(&next);
        self.records.insert(key.clone(), next);
        Ok(receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(id: &str) -> ActionKey {
        ActionKey {
            realm: "org:acme".into(),
            bot_id: BotId::new("B01ACT00000000000000000001"),
            action_id: id.into(),
        }
    }

    #[test]
    fn outcome_unknown_forbids_blind_retry_until_reconciled() {
        let mut store = ActionStore::in_memory();
        let k = key("act-order-1");
        let dig = digest_input(b"{\"order\":\"board-rev3\"}");

        let (r, fresh) = store.reserve(k.clone(), 4, dig.clone(), true, 1_000).unwrap();
        assert!(fresh);
        assert_eq!(r.state, ActionState::Reserved);

        store.mark_running(&k, 4, 1_100).unwrap();
        let unc = store.mark_uncertain(&k, "timeout", 5_000).unwrap();
        assert_eq!(unc.state, ActionState::OutcomeUnknown);
        assert_eq!(unc.label_key, "action.state.outcome_unknown");

        // Blind retry with same key & digest MUST be blocked.
        let retry = store.reserve(k.clone(), 5, dig.clone(), true, 6_000);
        assert!(matches!(
            retry,
            Err(ActionError::OutcomeUnknownNoAutoRetry { .. })
        ));

        // Explicit operator reconciliation resolves it.
        let resolved = store
            .reconcile_outcome_unknown(
                &k,
                ReconcileVerdict::ConfirmedSucceeded,
                Some("order #42 confirmed".into()),
                7_000,
            )
            .unwrap();
        assert_eq!(resolved.state, ActionState::Succeeded);

        // Now idempotent replay returns the confirmed receipt without re-executing.
        let (replayed, fresh2) = store.reserve(k, 5, dig, true, 8_000).unwrap();
        assert!(!fresh2);
        assert_eq!(replayed.state, ActionState::Succeeded);
    }

    #[test]
    fn digest_mismatch_is_rejected() {
        let mut store = ActionStore::in_memory();
        let k = key("act-2");
        store.reserve(k.clone(), 1, digest_input(b"a"), true, 100).unwrap();
        assert!(matches!(
            store.reserve(k, 1, digest_input(b"b"), true, 200),
            Err(ActionError::DigestMismatch { .. })
        ));
    }

    #[test]
    fn crash_recovery_marks_running_side_effect_as_outcome_unknown() {
        let dir = std::env::temp_dir().join(format!("bp-action-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("actions.jsonl");
        let k = key("act-crash-1");
        let dig = digest_input(b"{\"tool\":\"order_submit\"}");

        {
            let mut store = ActionStore::open(&path, 1_000).unwrap();
            store.reserve(k.clone(), 2, dig.clone(), true, 1_000).unwrap();
            store.mark_running(&k, 2, 1_050).unwrap();
            // Simulate crash while Running (no completion record written).
        }

        // Reopen after crash: MUST recover as OutcomeUnknown, never blindly retryable.
        let mut recovered = ActionStore::open(&path, 2_000).unwrap();
        let rec = recovered.get(&k).unwrap();
        assert_eq!(rec.state, ActionState::OutcomeUnknown);
        assert_eq!(rec.reason_code.as_deref(), Some("provider_restart"));
        assert!(matches!(
            recovered.reserve(k, 3, dig, true, 2_100),
            Err(ActionError::OutcomeUnknownNoAutoRetry { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
