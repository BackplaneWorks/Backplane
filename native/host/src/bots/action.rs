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

/// Closed set of structured action reason codes (namespaced `action.reason.*`).
/// Clients localize every code from their own en/es/ja catalogs — never raw free-text tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionReason {
    Timeout,
    ProviderRestart,
    LeaseChanged,
    PreExecutionDenied,
    CancelledByUser,
    CancelledBySystem,
    ReconciledSucceeded,
    ReconciledNotApplied,
}

impl ActionReason {
    pub fn as_str(self) -> &'static str {
        match self {
            ActionReason::Timeout => "action.reason.timeout",
            ActionReason::ProviderRestart => "action.reason.provider_restart",
            ActionReason::LeaseChanged => "action.reason.lease_changed",
            ActionReason::PreExecutionDenied => "action.reason.pre_execution_denied",
            ActionReason::CancelledByUser => "action.reason.cancelled_by_user",
            ActionReason::CancelledBySystem => "action.reason.cancelled_by_system",
            ActionReason::ReconciledSucceeded => "action.reason.reconciled_succeeded",
            ActionReason::ReconciledNotApplied => "action.reason.reconciled_not_applied",
        }
    }
}

/// Complete list of action reason catalog keys so i18n tests can assert en/es/ja parity.
pub const ALL_REASON_CODES: &[&str] = &[
    "action.reason.timeout",
    "action.reason.provider_restart",
    "action.reason.lease_changed",
    "action.reason.pre_execution_denied",
    "action.reason.cancelled_by_user",
    "action.reason.cancelled_by_system",
    "action.reason.reconciled_succeeded",
    "action.reason.reconciled_not_applied",
];

/// Machine identity carried on client-facing receipts so task rows can render machine chips.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionMachineRef {
    pub mid: String,
    pub name: String,
}

/// Client-facing allowed actions on a receipt row.
/// `Retry` is NEVER included when `state == ActionState::OutcomeUnknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptAction {
    OpenResult,
    CheckResult,
    Cancel,
    RequestStop,
    Retry,
    RunAgain,
}

fn default_true() -> bool {
    true
}

/// Durable record for one action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionRecord {
    pub key: ActionKey,
    pub term: u64,
    #[serde(default)]
    pub title_key: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub title_args: Vec<(String, String)>,
    #[serde(default = "default_true")]
    pub visible: bool,
    pub input_digest: String,
    pub state: ActionState,
    pub side_effecting: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<ActionMachineRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_ref: Option<String>,
    pub result_summary: Option<String>,
    pub reason: Option<ActionReason>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

/// Wire receipt returned to callers and clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub key: ActionKey,
    pub term: u64,
    #[serde(default)]
    pub title_key: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub title_args: Vec<(String, String)>,
    #[serde(default = "default_true")]
    pub visible: bool,
    pub input_digest: String,
    pub state: ActionState,
    pub label_key: String,
    pub reason_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<ActionMachineRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_ref: Option<String>,
    pub result_summary: Option<String>,
    pub allowed_actions: Vec<ReceiptAction>,
}

impl From<&ActionRecord> for Receipt {
    fn from(r: &ActionRecord) -> Self {
        let allowed_actions = match r.state {
            ActionState::Reserved => vec![ReceiptAction::Cancel],
            ActionState::Running => vec![ReceiptAction::RequestStop],
            ActionState::Succeeded => {
                if r.result_ref.is_some() {
                    vec![ReceiptAction::OpenResult]
                } else {
                    vec![]
                }
            }
            ActionState::Failed => vec![ReceiptAction::Retry],
            ActionState::Cancelled => vec![ReceiptAction::RunAgain],
            // Uncertain external side effect: NEVER offer blind retry; offer CheckResult only.
            ActionState::OutcomeUnknown => vec![ReceiptAction::CheckResult],
        };
        Self {
            key: r.key.clone(),
            term: r.term,
            title_key: r.title_key.clone(),
            title_args: r.title_args.clone(),
            visible: r.visible,
            input_digest: r.input_digest.clone(),
            state: r.state,
            label_key: r.state.label_key().to_string(),
            reason_code: r.reason.map(|rc| rc.as_str().to_string()),
            machine: r.machine.clone(),
            result_ref: r.result_ref.clone(),
            result_summary: r.result_summary.clone(),
            allowed_actions,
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
    /// (`ActionReason::ProviderRestart`), never blindly retried.
    /// Load the durable journal without running crash recovery (safe for live queries and
    /// in-process action mutations while the hub is running).
    pub fn load_snapshot(path: impl AsRef<Path>) -> Result<Self, ActionError> {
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
        Ok(Self {
            journal_path: Some(p),
            records,
        })
    }

    pub fn open(path: impl AsRef<Path>, now_ms: u64) -> Result<Self, ActionError> {
        let mut store = Self::load_snapshot(path)?;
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
            self.mark_uncertain(&key, ActionReason::ProviderRestart, now_ms)?;
        }
        Ok(())
    }

    pub fn get(&self, key: &ActionKey) -> Option<Receipt> {
        self.records.get(key).map(Receipt::from)
    }

    /// Return all receipts for a bot, ordered newest-first (`updated_at_ms` desc, then `action_id`).
    pub fn list_for_bot(&self, bot_id: &BotId) -> Vec<Receipt> {
        let mut recs: Vec<&ActionRecord> = self
            .records
            .values()
            .filter(|r| &r.key.bot_id == bot_id)
            .collect();
        recs.sort_by(|a, b| {
            b.updated_at_ms
                .cmp(&a.updated_at_ms)
                .then_with(|| a.key.action_id.cmp(&b.key.action_id))
        });
        recs.into_iter().map(Receipt::from).collect()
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
        machine: Option<ActionMachineRef>,
        now_ms: u64,
    ) -> Result<(Receipt, bool /*newly_reserved*/), ActionError> {
        let fallback_arg = vec![("tool".to_string(), key.action_id.clone())];
        self.reserve_keyed(
            key,
            term,
            "task.title.other",
            fallback_arg,
            side_effecting,
            side_effecting,
            input_digest,
            machine,
            now_ms,
        )
    }

    /// Reserve an action with a dot-spelled `title_key` + typed `title_args` (zero hub prose)
    /// and an explicit `visible` flag (`false` for read-only lookups so they never clutter task rows).
    #[allow(clippy::too_many_arguments)]
    pub fn reserve_keyed(
        &mut self,
        key: ActionKey,
        term: u64,
        title_key: impl Into<String>,
        title_args: Vec<(String, String)>,
        visible: bool,
        side_effecting: bool,
        input_digest: impl Into<String>,
        machine: Option<ActionMachineRef>,
        now_ms: u64,
    ) -> Result<(Receipt, bool /*newly_reserved*/), ActionError> {
        let input_digest = input_digest.into();
        let raw_key = title_key.into();
        let title_key = if raw_key.trim().is_empty() {
            "task.title.other".to_string()
        } else {
            raw_key.trim().replace('_', ".")
        };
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
            title_key,
            title_args,
            visible,
            input_digest,
            state: ActionState::Reserved,
            side_effecting,
            machine,
            result_ref: None,
            result_summary: None,
            reason: None,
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
        result_ref: Option<String>,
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
        next.result_ref = result_ref;
        next.result_summary = summary;
        next.reason = None;
        next.updated_at_ms = now_ms;
        self.persist(&next)?;
        let receipt = Receipt::from(&next);
        self.records.insert(key.clone(), next);
        Ok(receipt)
    }

    /// Transition `Reserved | Running -> Failed` ONLY when failure is provably before external effect.
    pub fn mark_failed(
        &mut self,
        key: &ActionKey,
        reason: ActionReason,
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
        next.reason = Some(reason);
        next.updated_at_ms = now_ms;
        self.persist(&next)?;
        let receipt = Receipt::from(&next);
        self.records.insert(key.clone(), next);
        Ok(receipt)
    }

    /// Transition `Reserved -> Cancelled` (before execution starts).
    pub fn cancel(&mut self, key: &ActionKey, reason: ActionReason, now_ms: u64) -> Result<Receipt, ActionError> {
        let rec = self.records.get(key).ok_or(ActionError::NotFound)?;
        if rec.state != ActionState::Reserved {
            return Err(ActionError::InvalidTransition {
                from: rec.state,
                to: ActionState::Cancelled,
            });
        }
        let mut next = rec.clone();
        next.state = ActionState::Cancelled;
        next.reason = Some(reason);
        next.updated_at_ms = now_ms;
        self.persist(&next)?;
        let receipt = Receipt::from(&next);
        self.records.insert(key.clone(), next);
        Ok(receipt)
    }

    /// Handle `ReceiptAction::RequestStop` while `Running`.
    /// If the action has no external side effect, it transitions cleanly to `Cancelled`.
    /// If it IS side-effecting, stopping mid-flight cannot prove the external service did not
    /// already accept it, so it transitions honestly to `OutcomeUnknown` (`CancelledByUser`).
    pub fn request_stop(&mut self, key: &ActionKey, now_ms: u64) -> Result<Receipt, ActionError> {
        let rec = self.records.get(key).ok_or(ActionError::NotFound)?;
        if rec.state != ActionState::Running {
            return Err(ActionError::InvalidTransition {
                from: rec.state,
                to: ActionState::OutcomeUnknown,
            });
        }
        let mut next = rec.clone();
        next.state = if rec.side_effecting {
            ActionState::OutcomeUnknown
        } else {
            ActionState::Cancelled
        };
        next.reason = Some(ActionReason::CancelledByUser);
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
        reason: ActionReason,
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
        next.reason = Some(reason);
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
        result_ref: Option<String>,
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
        next.result_ref = result_ref;
        next.result_summary = summary;
        next.reason = Some(match verdict {
            ReconcileVerdict::ConfirmedSucceeded => ActionReason::ReconciledSucceeded,
            ReconcileVerdict::ConfirmedNotApplied => ActionReason::ReconciledNotApplied,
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

    fn lab_mac() -> Option<ActionMachineRef> {
        Some(ActionMachineRef {
            mid: "mid-lab-mac".into(),
            name: "Lab Mac".into(),
        })
    }

    #[test]
    fn outcome_unknown_forbids_blind_retry_until_reconciled() {
        let mut store = ActionStore::in_memory();
        let k = key("act-order-1");
        let dig = digest_input(b"{\"order\":\"board-rev3\"}");

        let (r, fresh) = store.reserve(k.clone(), 4, dig.clone(), true, lab_mac(), 1_000).unwrap();
        assert!(fresh);
        assert_eq!(r.state, ActionState::Reserved);
        assert_eq!(r.machine.as_ref().unwrap().name, "Lab Mac");

        store.mark_running(&k, 4, 1_100).unwrap();
        let unc = store.mark_uncertain(&k, ActionReason::Timeout, 5_000).unwrap();
        assert_eq!(unc.state, ActionState::OutcomeUnknown);
        assert_eq!(unc.label_key, "action.state.outcome_unknown");
        assert_eq!(unc.reason_code.as_deref(), Some("action.reason.timeout"));
        assert_eq!(unc.allowed_actions, vec![ReceiptAction::CheckResult]);
        assert!(!unc.allowed_actions.contains(&ReceiptAction::Retry));

        // Blind retry with same key & digest MUST be blocked.
        let retry = store.reserve(k.clone(), 5, dig.clone(), true, lab_mac(), 6_000);
        assert!(matches!(
            retry,
            Err(ActionError::OutcomeUnknownNoAutoRetry { .. })
        ));

        // Explicit operator reconciliation resolves it.
        let resolved = store
            .reconcile_outcome_unknown(
                &k,
                ReconcileVerdict::ConfirmedSucceeded,
                Some("order:42".into()),
                Some("order #42 confirmed".into()),
                7_000,
            )
            .unwrap();
        assert_eq!(resolved.state, ActionState::Succeeded);
        assert_eq!(
            resolved.reason_code.as_deref(),
            Some("action.reason.reconciled_succeeded")
        );
        assert_eq!(resolved.result_ref.as_deref(), Some("order:42"));

        // Now idempotent replay returns the confirmed receipt without re-executing.
        let (replayed, fresh2) = store.reserve(k, 5, dig, true, lab_mac(), 8_000).unwrap();
        assert!(!fresh2);
        assert_eq!(replayed.state, ActionState::Succeeded);
    }

    #[test]
    fn digest_mismatch_is_rejected() {
        let mut store = ActionStore::in_memory();
        let k = key("act-2");
        store.reserve(k.clone(), 1, digest_input(b"a"), true, None, 100).unwrap();
        assert!(matches!(
            store.reserve(k, 1, digest_input(b"b"), true, None, 200),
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
            store.reserve(k.clone(), 2, dig.clone(), true, lab_mac(), 1_000).unwrap();
            store.mark_running(&k, 2, 1_050).unwrap();
            // Simulate crash while Running (no completion record written).
        }

        // Reopen after crash: MUST recover as OutcomeUnknown, never blindly retryable.
        let mut recovered = ActionStore::open(&path, 2_000).unwrap();
        let rec = recovered.get(&k).unwrap();
        assert_eq!(rec.state, ActionState::OutcomeUnknown);
        assert_eq!(
            rec.reason_code.as_deref(),
            Some("action.reason.provider_restart")
        );
        assert!(matches!(
            recovered.reserve(k, 3, dig, true, lab_mac(), 2_100),
            Err(ActionError::OutcomeUnknownNoAutoRetry { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn all_reason_codes_are_namespaced() {
        for code in ALL_REASON_CODES {
            assert!(code.starts_with("action.reason."), "bad namespace: {code}");
        }
        assert_eq!(ALL_REASON_CODES.len(), 8);
    }

    #[test]
    fn offered_actions_are_always_pressable() {
        let mut store = ActionStore::in_memory();
        let dig = digest_input(b"payload");

        // Reserved -> offers [Cancel] -> cancel() succeeds -> Cancelled offers [RunAgain].
        let k_res = key("act-press-res");
        let (r_res, _) = store.reserve(k_res.clone(), 1, dig.clone(), true, lab_mac(), 100).unwrap();
        assert_eq!(r_res.allowed_actions, vec![ReceiptAction::Cancel]);
        let r_can = store.cancel(&k_res, ActionReason::CancelledByUser, 110).unwrap();
        assert_eq!(r_can.state, ActionState::Cancelled);
        assert_eq!(r_can.allowed_actions, vec![ReceiptAction::RunAgain]);

        // Running (side-effecting) -> offers [RequestStop] -> request_stop() -> OutcomeUnknown (CancelledByUser) -> offers [CheckResult] only.
        let k_run_se = key("act-press-run-se");
        store.reserve(k_run_se.clone(), 1, dig.clone(), true, lab_mac(), 200).unwrap();
        let r_run_se = store.mark_running(&k_run_se, 1, 210).unwrap();
        assert_eq!(r_run_se.allowed_actions, vec![ReceiptAction::RequestStop]);
        let r_stopped_se = store.request_stop(&k_run_se, 220).unwrap();
        assert_eq!(r_stopped_se.state, ActionState::OutcomeUnknown);
        assert_eq!(r_stopped_se.reason_code.as_deref(), Some("action.reason.cancelled_by_user"));
        assert_eq!(r_stopped_se.allowed_actions, vec![ReceiptAction::CheckResult]);

        // Running (non-side-effecting) -> offers [RequestStop] -> request_stop() -> Cancelled -> offers [RunAgain].
        let k_run_ro = key("act-press-run-ro");
        store.reserve(k_run_ro.clone(), 1, dig.clone(), false, lab_mac(), 300).unwrap();
        let r_run_ro = store.mark_running(&k_run_ro, 1, 310).unwrap();
        assert_eq!(r_run_ro.allowed_actions, vec![ReceiptAction::RequestStop]);
        let r_stopped_ro = store.request_stop(&k_run_ro, 320).unwrap();
        assert_eq!(r_stopped_ro.state, ActionState::Cancelled);
        assert_eq!(r_stopped_ro.allowed_actions, vec![ReceiptAction::RunAgain]);

        // Failed -> offers [Retry].
        let k_fail = key("act-press-fail");
        store.reserve(k_fail.clone(), 1, dig, true, lab_mac(), 400).unwrap();
        let r_fail = store.mark_failed(&k_fail, ActionReason::PreExecutionDenied, 410).unwrap();
        assert_eq!(r_fail.allowed_actions, vec![ReceiptAction::Retry]);
    }
}
