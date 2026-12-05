//! Pure hub-side keyed projections for:
//! 1. **Remote bot task rows** (`task_row_of`, `task_rows_for_store`) from `bots::action::Receipt`
//!    and **pre-dispatch sentences** (`pre_dispatch_of`).
//! 2. **Cross-machine approval cards** (`approval_card_of`) extending the Allow / Allow for session
//!    / Deny card with bounded time-box scope choices (`once`, `session`, `until_time`, `this_project`).
//!
//! Contract matches `net::presence` and `present::fleet` verbatim:
//! - Dot-spelled catalog keys via `crate::net::botmove::catalog_key` (zero hub-written sentences).
//! - Typed placeholder list `args: [{k, v, as?}]` (`FleetArg`), with IDs kept beside `args` (never inside).
//! - Explicit `allowed_actions` and 16-hex SHA-256 content-hashed `revision`.
//! - Exported `ALL_BOT_TASK_LABEL_KEYS` and `ALL_APPROVAL_CARD_LABEL_KEYS` for en/es/ja catalog parity.

use crate::bots::action::{
    ActionError, ActionKey, ActionMachineRef, ActionState, ActionStore, Receipt, ReceiptAction,
};
use crate::bots::ident::BotId;
use crate::hub::Hub;
use crate::present::fleet::{catalog_key, FleetArg};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Maximum time-box grant duration enforced by the Enterprise backend (90 days).
pub const MAX_GRANT_HOURS: u64 = 90 * 24;

/// Default time-box presets offered on cross-machine approval cards (hours).
pub const DEFAULT_UNTIL_PRESET_HOURS: &[u64] = &[24, 24 * 7, 24 * 30];

/// Complete exported list of remote task row & pre-dispatch label keys for en/es/ja catalog parity.
pub const ALL_BOT_TASK_LABEL_KEYS: &[&str] = &[
    "task.state.reserved",
    "task.state.running",
    "task.state.succeeded",
    "task.state.failed",
    "task.state.cancelled",
    "task.state.outcome.unknown",
    "action.reason.timeout",
    "action.reason.provider.restart",
    "action.reason.lease.changed",
    "action.reason.pre.execution.denied",
    "action.reason.cancelled.by.user",
    "action.reason.cancelled.by.system",
    "action.reason.reconciled.succeeded",
    "action.reason.reconciled.not.applied",
    "task.action.cancel",
    "task.action.request.stop",
    "task.action.check.result",
    "task.action.run.again",
    "task.predispatch",
    "task.predispatch.no.revision",
];

/// Complete exported list of cross-machine approval card label keys for en/es/ja catalog parity.
pub const ALL_APPROVAL_CARD_LABEL_KEYS: &[&str] = &[
    "approval.bot.action",
    "approval.bot.action.unattended",
    "approval.bot.migrate",
    "approval.bot.migrate.unattended",
    "approval.bot.secret",
    "approval.bot.secret.unattended",
    "approval.scope.once",
    "approval.scope.session",
    "approval.scope.until",
    "approval.scope.project",
    "approval.action.allow.once",
    "approval.action.allow.session",
    "approval.action.allow.until",
    "approval.action.allow.project",
    "approval.action.deny",
    "approval.request.expires",
    "approval.status.approved.once",
    "approval.status.approved.until",
    "approval.status.approved.project",
    "approval.status.denied",
    "approval.status.expired",
];

fn arg_str(k: &str, v: impl Into<String>) -> FleetArg {
    FleetArg {
        k: k.to_string(),
        v: Value::String(v.into()),
        as_kind: None,
    }
}

fn arg_num(k: &str, v: u64) -> FleetArg {
    FleetArg {
        k: k.to_string(),
        v: json!(v),
        as_kind: None,
    }
}

fn arg_time(k: &str, ms: u64) -> FleetArg {
    FleetArg {
        k: k.to_string(),
        v: json!(ms),
        as_kind: Some("time".to_string()),
    }
}

fn content_revision(payload: &Value) -> String {
    let bytes = serde_json::to_vec(payload).unwrap_or_default();
    let hash = Sha256::digest(&bytes);
    hex::encode(&hash[..8])
}

// ---------------------------------------------------------------------------
// 1. Remote Bot Task Row & Pre-Dispatch Sentence
// ---------------------------------------------------------------------------

/// One allowed button on a remote task row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRowAction {
    /// Wire action id: `"cancel"` | `"request_stop"` | `"check_result"` | `"run_again"`.
    pub id: String,
    pub label_key: String,
}

/// Keyed projection for a single remote bot job row built from a `Receipt`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TaskRowView {
    pub action_id: String,
    pub bot_id: String,
    pub state: ActionState,
    pub label_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    pub args: Vec<FleetArg>,
    /// `"neutral"` | `"positive"` | `"attention"` | `"danger"`
    pub tone: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<ActionMachineRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_ref: Option<String>,
    pub allowed_actions: Vec<TaskRowAction>,
    pub revision: String,
}

fn task_state_key(state: ActionState) -> &'static str {
    match state {
        ActionState::Reserved => "task.state.reserved",
        ActionState::Running => "task.state.running",
        ActionState::Succeeded => "task.state.succeeded",
        ActionState::Failed => "task.state.failed",
        ActionState::Cancelled => "task.state.cancelled",
        ActionState::OutcomeUnknown => "task.state.outcome.unknown",
    }
}

fn task_state_tone(state: ActionState) -> &'static str {
    match state {
        ActionState::Reserved | ActionState::Running | ActionState::Cancelled => "neutral",
        ActionState::Succeeded => "positive",
        ActionState::OutcomeUnknown => "attention",
        ActionState::Failed => "danger",
    }
}

/// Project a `Receipt` into a client-ready `TaskRowView`.
///
/// Strictly preserves the `outcome_unknown` invariant: `run_again` / `retry` is NEVER emitted when
/// `receipt.state == ActionState::OutcomeUnknown`; only `check_result` is offered until reconciled.
pub fn task_row_of(receipt: &Receipt, task_title: Option<&str>) -> TaskRowView {
    let label_key = task_state_key(receipt.state).to_string();
    let reason_code = receipt.reason_code.as_deref().map(catalog_key);
    let tone = task_state_tone(receipt.state).to_string();

    let mut args = Vec::new();
    if let Some(m) = &receipt.machine {
        if !m.name.trim().is_empty() {
            args.push(arg_str("machine", m.name.trim()));
        }
    }
    if let Some(t) = task_title.map(str::trim).filter(|s| !s.is_empty()) {
        args.push(arg_str("title", t));
    }

    let mut allowed_actions = Vec::new();
    for act in &receipt.allowed_actions {
        // Hard safety guard: never expose retry/run_again on OutcomeUnknown even if a caller
        // synthesized a malformed Receipt.
        if receipt.state == ActionState::OutcomeUnknown
            && matches!(act, ReceiptAction::Retry | ReceiptAction::RunAgain)
        {
            continue;
        }
        let mapped = match act {
            ReceiptAction::Cancel => ("cancel", "task.action.cancel"),
            ReceiptAction::RequestStop => ("request_stop", "task.action.request.stop"),
            ReceiptAction::CheckResult => ("check_result", "task.action.check.result"),
            ReceiptAction::Retry | ReceiptAction::RunAgain => ("run_again", "task.action.run.again"),
        };
        if !allowed_actions.iter().any(|a: &TaskRowAction| a.id == mapped.0) {
            allowed_actions.push(TaskRowAction {
                id: mapped.0.to_string(),
                label_key: mapped.1.to_string(),
            });
        }
    }

    let revision = content_revision(&json!({
        "action_id": &receipt.key.action_id,
        "bot_id": receipt.key.bot_id.as_str(),
        "state": &receipt.state,
        "label_key": &label_key,
        "reason_code": &reason_code,
        "args": &args,
        "tone": &tone,
        "machine": &receipt.machine,
        "result_ref": &receipt.result_ref,
        "allowed_actions": &allowed_actions,
    }));

    TaskRowView {
        action_id: receipt.key.action_id.clone(),
        bot_id: receipt.key.bot_id.as_str().to_string(),
        state: receipt.state,
        label_key,
        reason_code,
        args,
        tone,
        machine: receipt.machine.clone(),
        result_ref: receipt.result_ref.clone(),
        allowed_actions,
        revision,
    }
}

/// Live helper: project every receipt in `ActionStore` belonging to `bot_id` (newest first).
pub fn task_rows_for_store(store: &ActionStore, bot_id: &BotId) -> Vec<TaskRowView> {
    store
        .list_for_bot(bot_id)
        .iter()
        .map(|receipt| task_row_of(receipt, None))
        .collect()
}

/// Canonical path for a hub's durable bot action log (`<home>/bots/actions.jsonl`).
pub fn action_store_path(home: &Path) -> PathBuf {
    home.join("bots").join("actions.jsonl")
}

/// Live hub gatherer: read persisted receipts from `<hub.cfg.home>/bots/actions.jsonl` for `bot_id`.
/// Ready for `hello` / `lists` carriers to call directly.
pub fn bot_tasks_now(hub: &Arc<Hub>, bot_id: &BotId) -> Vec<TaskRowView> {
    let path = action_store_path(&hub.cfg.home);
    if !path.exists() {
        return Vec::new();
    }
    match ActionStore::load_snapshot(&path) {
        Ok(store) => task_rows_for_store(&store, bot_id),
        Err(_) => Vec::new(),
    }
}

/// Live hub handler for a task row button press (`"cancel"`, `"request_stop"`, `"check_result"`).
/// Strictly refuses `"run_again"` / `"retry"` while `OutcomeUnknown`.
pub fn apply_task_action(
    hub: &Arc<Hub>,
    key: &ActionKey,
    action_id: &str,
    now_ms: u64,
) -> Result<TaskRowView, ActionError> {
    let path = action_store_path(&hub.cfg.home);
    let mut store = ActionStore::load_snapshot(&path)?;
    let receipt = match action_id {
        "cancel" => store.cancel(key, crate::bots::action::ActionReason::CancelledByUser, now_ms)?,
        "request_stop" => store.request_stop(key, now_ms)?,
        "check_result" => store.get(key).ok_or(ActionError::NotFound)?,
        "run_again" | "retry" => {
            let cur = store.get(key).ok_or(ActionError::NotFound)?;
            if cur.state == ActionState::OutcomeUnknown {
                return Err(ActionError::OutcomeUnknownNoAutoRetry { receipt: cur });
            }
            cur
        }
        _ => return Err(ActionError::NotFound),
    };
    Ok(task_row_of(&receipt, None))
}

/// Live hub gatherer for the pre-dispatch sentence: resolves `target_mid` to its paired peer name
/// from `hub.mirrors()` (or local hostname when `target_mid == "local"`).
pub fn pre_dispatch_now(
    hub: &Arc<Hub>,
    target_mid: &str,
    project: &str,
    git_revision: Option<&str>,
) -> PreDispatchView {
    let name = if target_mid == "local" {
        crate::plat::hub::hostname()
    } else {
        hub.mirrors()
            .names()
            .into_iter()
            .find(|(link, _)| link == target_mid)
            .map(|(_, n)| n)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| target_mid.to_string())
    };
    pre_dispatch_of(
        ActionMachineRef {
            mid: target_mid.to_string(),
            name,
        },
        project,
        git_revision,
    )
}

/// Pre-dispatch sentence projection shown before sending a remote job: names machine, project,
/// and (when present) revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PreDispatchView {
    pub label_key: String,
    pub args: Vec<FleetArg>,
    pub machine: ActionMachineRef,
    pub revision: String,
}

pub fn pre_dispatch_of(
    machine: ActionMachineRef,
    project: &str,
    git_revision: Option<&str>,
) -> PreDispatchView {
    let rev = git_revision.map(str::trim).filter(|s| !s.is_empty());
    let (label_key, args) = match rev {
        Some(r) => (
            "task.predispatch".to_string(),
            vec![
                arg_str("machine", &machine.name),
                arg_str("project", project.trim()),
                arg_str("revision", r),
            ],
        ),
        None => (
            "task.predispatch.no.revision".to_string(),
            vec![
                arg_str("machine", &machine.name),
                arg_str("project", project.trim()),
            ],
        ),
    };
    let revision = content_revision(&json!({
        "label_key": &label_key,
        "args": &args,
        "machine": &machine,
    }));
    PreDispatchView {
        label_key,
        args,
        machine,
        revision,
    }
}

// ---------------------------------------------------------------------------
// 2. Cross-Machine Approval Card (Allow / Allow for session / Time-box / Deny)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalGateKind {
    BotAction,
    BotMigrate,
    BotSecretAccess,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalCardStatus {
    Pending,
    Approved,
    Denied,
    Expired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalScopeKind {
    Once,
    Session,
    UntilTime,
    ThisProject,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalOutcome {
    pub approver_name: String,
    pub scope: ApprovalScopeKind,
    pub grant_expires_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalCardFacts {
    pub approval_id: String,
    pub gate_kind: ApprovalGateKind,
    pub status: ApprovalCardStatus,
    pub bot_name: String,
    pub on_behalf_of_name: Option<String>,
    /// For `BotAction`: human action name (e.g. `"run DRC"`).
    pub action: Option<String>,
    /// For `BotSecretAccess`: vault secret name (e.g. `"distributor-api-key"`).
    pub secret_name: Option<String>,
    /// Target machine name (or destination for `BotMigrate`).
    pub machine_name: String,
    /// Source machine name for `BotMigrate`.
    pub from_machine_name: Option<String>,
    pub project_name: Option<String>,
    pub request_expires_at_ms: Option<u64>,
    pub can_decide: bool,
    pub offered_scopes: Vec<ApprovalScopeKind>,
    /// Preset durations in hours for `UntilTime` (clamped to `1..=MAX_GRANT_HOURS`).
    pub until_preset_hours: Vec<u64>,
    pub now_ms: u64,
    pub outcome: Option<ApprovalOutcome>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApprovalTimePreset {
    pub hours: u64,
    pub until_ms: u64,
    pub args: Vec<FleetArg>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApprovalScopeOption {
    pub scope: ApprovalScopeKind,
    pub label_key: String,
    pub args: Vec<FleetArg>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presets: Vec<ApprovalTimePreset>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApprovalCardAction {
    /// `"allow_once"` | `"allow_session"` | `"allow_until"` | `"allow_project"` | `"deny"`
    pub id: String,
    pub label_key: String,
    pub args: Vec<FleetArg>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApprovalCardView {
    pub approval_id: String,
    pub gate_kind: ApprovalGateKind,
    pub status: ApprovalCardStatus,
    pub label_key: String,
    pub args: Vec<FleetArg>,
    pub tone: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_expires_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expiry_label_key: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expiry_args: Vec<FleetArg>,
    pub scopes: Vec<ApprovalScopeOption>,
    pub allowed_actions: Vec<ApprovalCardAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome_label_key: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outcome_args: Vec<FleetArg>,
    pub revision: String,
}

/// Project a cross-machine bot approval request into a keyed `ApprovalCardView`.
pub fn approval_card_of(facts: &ApprovalCardFacts) -> ApprovalCardView {
    let person = facts
        .on_behalf_of_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let project = facts
        .project_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let (label_key, mut args) = match facts.gate_kind {
        ApprovalGateKind::BotAction => {
            let key = if person.is_some() {
                "approval.bot.action"
            } else {
                "approval.bot.action.unattended"
            };
            let mut a = vec![arg_str("bot", facts.bot_name.trim())];
            if let Some(p) = person {
                a.push(arg_str("person", p));
            }
            a.push(arg_str(
                "action",
                facts.action.as_deref().unwrap_or("run action").trim(),
            ));
            a.push(arg_str("machine", facts.machine_name.trim()));
            (key.to_string(), a)
        }
        ApprovalGateKind::BotMigrate => {
            let key = if person.is_some() {
                "approval.bot.migrate"
            } else {
                "approval.bot.migrate.unattended"
            };
            let mut a = vec![arg_str("bot", facts.bot_name.trim())];
            if let Some(p) = person {
                a.push(arg_str("person", p));
            }
            if let Some(from) = facts
                .from_machine_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                a.push(arg_str("from", from));
            }
            a.push(arg_str("to", facts.machine_name.trim()));
            (key.to_string(), a)
        }
        ApprovalGateKind::BotSecretAccess => {
            let key = if person.is_some() {
                "approval.bot.secret"
            } else {
                "approval.bot.secret.unattended"
            };
            let mut a = vec![arg_str("bot", facts.bot_name.trim())];
            if let Some(p) = person {
                a.push(arg_str("person", p));
            }
            a.push(arg_str(
                "secret",
                facts.secret_name.as_deref().unwrap_or("secret").trim(),
            ));
            a.push(arg_str("machine", facts.machine_name.trim()));
            (key.to_string(), a)
        }
    };
    if let Some(proj) = project {
        args.push(arg_str("project", proj));
    }

    let tone = match facts.status {
        ApprovalCardStatus::Pending => "attention",
        ApprovalCardStatus::Approved => "positive",
        ApprovalCardStatus::Denied => "danger",
        ApprovalCardStatus::Expired => "neutral",
    }
    .to_string();

    let (expiry_label_key, expiry_args) = match (facts.status, facts.request_expires_at_ms) {
        (ApprovalCardStatus::Pending, Some(ms)) => (
            Some("approval.request.expires".to_string()),
            vec![arg_time("until", ms)],
        ),
        _ => (None, Vec::new()),
    };

    let mut scopes = Vec::new();
    let mut allowed_actions = Vec::new();
    if facts.status == ApprovalCardStatus::Pending && facts.can_decide {
        let offered = if facts.offered_scopes.is_empty() {
            vec![
                ApprovalScopeKind::Once,
                ApprovalScopeKind::Session,
                ApprovalScopeKind::UntilTime,
                ApprovalScopeKind::ThisProject,
            ]
        } else {
            facts.offered_scopes.clone()
        };

        let raw_presets = if facts.until_preset_hours.is_empty() {
            DEFAULT_UNTIL_PRESET_HOURS.to_vec()
        } else {
            facts.until_preset_hours.clone()
        };

        for scope in offered {
            match scope {
                ApprovalScopeKind::Once => {
                    scopes.push(ApprovalScopeOption {
                        scope,
                        label_key: "approval.scope.once".to_string(),
                        args: Vec::new(),
                        presets: Vec::new(),
                    });
                    allowed_actions.push(ApprovalCardAction {
                        id: "allow_once".to_string(),
                        label_key: "approval.action.allow.once".to_string(),
                        args: Vec::new(),
                    });
                }
                ApprovalScopeKind::Session => {
                    scopes.push(ApprovalScopeOption {
                        scope,
                        label_key: "approval.scope.session".to_string(),
                        args: Vec::new(),
                        presets: Vec::new(),
                    });
                    allowed_actions.push(ApprovalCardAction {
                        id: "allow_session".to_string(),
                        label_key: "approval.action.allow.session".to_string(),
                        args: Vec::new(),
                    });
                }
                ApprovalScopeKind::UntilTime => {
                    let mut presets = Vec::new();
                    for h in &raw_presets {
                        let clamped = (*h).clamp(1, MAX_GRANT_HOURS);
                        let until_ms = facts.now_ms.saturating_add(clamped.saturating_mul(3_600_000));
                        if !presets.iter().any(|p: &ApprovalTimePreset| p.hours == clamped) {
                            presets.push(ApprovalTimePreset {
                                hours: clamped,
                                until_ms,
                                args: vec![arg_num("hours", clamped), arg_time("until", until_ms)],
                            });
                        }
                    }
                    let default_until = presets.first().map(|p| p.until_ms).unwrap_or(facts.now_ms);
                    scopes.push(ApprovalScopeOption {
                        scope,
                        label_key: "approval.scope.until".to_string(),
                        args: vec![arg_time("until", default_until)],
                        presets,
                    });
                    allowed_actions.push(ApprovalCardAction {
                        id: "allow_until".to_string(),
                        label_key: "approval.action.allow.until".to_string(),
                        args: vec![arg_time("until", default_until)],
                    });
                }
                ApprovalScopeKind::ThisProject => {
                    if let Some(proj) = project {
                        scopes.push(ApprovalScopeOption {
                            scope,
                            label_key: "approval.scope.project".to_string(),
                            args: vec![arg_str("project", proj)],
                            presets: Vec::new(),
                        });
                        allowed_actions.push(ApprovalCardAction {
                            id: "allow_project".to_string(),
                            label_key: "approval.action.allow.project".to_string(),
                            args: vec![arg_str("project", proj)],
                        });
                    }
                }
            }
        }
        allowed_actions.push(ApprovalCardAction {
            id: "deny".to_string(),
            label_key: "approval.action.deny".to_string(),
            args: Vec::new(),
        });
    }

    let (outcome_label_key, outcome_args) = match facts.status {
        ApprovalCardStatus::Pending => (None, Vec::new()),
        ApprovalCardStatus::Expired => (
            Some("approval.status.expired".to_string()),
            facts
                .request_expires_at_ms
                .map(|ms| vec![arg_time("until", ms)])
                .unwrap_or_default(),
        ),
        ApprovalCardStatus::Denied => (
            Some("approval.status.denied".to_string()),
            facts
                .outcome
                .as_ref()
                .map(|o| vec![arg_str("approver", o.approver_name.trim())])
                .unwrap_or_default(),
        ),
        ApprovalCardStatus::Approved => match &facts.outcome {
            Some(o) if o.scope == ApprovalScopeKind::ThisProject => {
                let mut a = vec![arg_str("approver", o.approver_name.trim())];
                if let Some(proj) = project {
                    a.push(arg_str("project", proj));
                }
                (Some("approval.status.approved.project".to_string()), a)
            }
            Some(o) if o.grant_expires_at_ms.is_some() => (
                Some("approval.status.approved.until".to_string()),
                vec![
                    arg_str("approver", o.approver_name.trim()),
                    arg_time("until", o.grant_expires_at_ms.unwrap()),
                ],
            ),
            Some(o) => (
                Some("approval.status.approved.once".to_string()),
                vec![arg_str("approver", o.approver_name.trim())],
            ),
            None => (Some("approval.status.approved.once".to_string()), Vec::new()),
        },
    };

    let revision = content_revision(&json!({
        "approval_id": &facts.approval_id,
        "gate_kind": &facts.gate_kind,
        "status": &facts.status,
        "label_key": &label_key,
        "args": &args,
        "tone": &tone,
        "request_expires_at_ms": &facts.request_expires_at_ms,
        "scopes": &scopes,
        "allowed_actions": &allowed_actions,
        "outcome_label_key": &outcome_label_key,
        "outcome_args": &outcome_args,
    }));

    ApprovalCardView {
        approval_id: facts.approval_id.clone(),
        gate_kind: facts.gate_kind,
        status: facts.status,
        label_key,
        args,
        tone,
        request_expires_at_ms: facts.request_expires_at_ms,
        expiry_label_key,
        expiry_args,
        scopes,
        allowed_actions,
        outcome_label_key,
        outcome_args,
        revision,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::action::{ActionKey, ActionReason, ActionStore};

    fn sample_machine() -> ActionMachineRef {
        ActionMachineRef {
            mid: "m-lab-mac".to_string(),
            name: "Lab Mac".to_string(),
        }
    }

    #[test]
    fn all_exported_keys_are_dot_spelled_and_underscore_free() {
        for key in ALL_BOT_TASK_LABEL_KEYS
            .iter()
            .chain(ALL_APPROVAL_CARD_LABEL_KEYS.iter())
        {
            assert!(
                !key.contains('_'),
                "catalog key {key:?} must be dot-spelled (no underscores)"
            );
            assert!(!key.is_empty());
        }
    }

    #[test]
    fn task_row_from_outcome_unknown_receipt_never_offers_run_again_or_retry() {
        let receipt = Receipt {
            key: ActionKey {
                realm: "org".to_string(),
                bot_id: BotId::new("bot-rel"),
                action_id: "act-42".to_string(),
            },
            term: 3,
            input_digest: "deadbeef".to_string(),
            state: ActionState::OutcomeUnknown,
            label_key: "action.state.outcome_unknown".to_string(),
            reason_code: Some(ActionReason::Timeout.as_str().to_string()),
            machine: Some(sample_machine()),
            result_ref: None,
            result_summary: None,
            // Even if a malformed receipt tries to include Retry/RunAgain, projection strips them.
            allowed_actions: vec![
                ReceiptAction::CheckResult,
                ReceiptAction::Retry,
                ReceiptAction::RunAgain,
            ],
        };

        let row = task_row_of(&receipt, Some("Run DRC"));
        assert_eq!(row.label_key, "task.state.outcome.unknown");
        assert_eq!(row.reason_code.as_deref(), Some("action.reason.timeout"));
        assert_eq!(row.tone, "attention");
        assert_eq!(row.allowed_actions.len(), 1);
        assert_eq!(row.allowed_actions[0].id, "check_result");
        assert_eq!(row.allowed_actions[0].label_key, "task.action.check.result");
        // Machine ID stays beside args, never inside args.
        assert!(row.args.iter().any(|a| a.k == "machine" && a.v == "Lab Mac"));
        assert!(!row.args.iter().any(|a| a.v == "m-lab-mac"));
        assert_eq!(row.revision.len(), 16);
    }

    #[test]
    fn task_row_lifecycle_and_store_ordering() {
        let mut store = ActionStore::in_memory();
        let bot = BotId::new("bot-dfm");
        let k1 = ActionKey {
            realm: "personal".to_string(),
            bot_id: bot.clone(),
            action_id: "act-1".to_string(),
        };
        let k2 = ActionKey {
            realm: "personal".to_string(),
            bot_id: bot.clone(),
            action_id: "act-2".to_string(),
        };
        store
            .reserve(k1.clone(), 1, "h1", true, Some(sample_machine()), 1000)
            .unwrap();
        store.mark_running(&k1, 1, 1100).unwrap();
        store
            .mark_succeeded(
                &k1,
                Some("https://hub/results/1".to_string()),
                Some("0 DRC errors".to_string()),
                1200,
            )
            .unwrap();

        store
            .reserve(k2.clone(), 1, "h2", true, Some(sample_machine()), 2000)
            .unwrap();
        store.mark_running(&k2, 1, 2100).unwrap();

        let rows = task_rows_for_store(&store, &bot);
        assert_eq!(rows.len(), 2);
        // Newest first: act-2 (Running) before act-1 (Succeeded)
        assert_eq!(rows[0].action_id, "act-2");
        assert_eq!(rows[0].label_key, "task.state.running");
        assert_eq!(rows[0].allowed_actions[0].id, "request_stop");

        assert_eq!(rows[1].action_id, "act-1");
        assert_eq!(rows[1].label_key, "task.state.succeeded");
        assert_eq!(rows[1].tone, "positive");
        assert_eq!(rows[1].result_ref.as_deref(), Some("https://hub/results/1"));
        assert_eq!(rows[1].allowed_actions[0].id, "check_result");
    }

    #[test]
    fn pre_dispatch_sentence_includes_machine_project_and_revision() {
        let pd = pre_dispatch_of(sample_machine(), "acme/psu", Some("rev-b-9f2a"));
        assert_eq!(pd.label_key, "task.predispatch");
        assert_eq!(pd.args.len(), 3);
        assert_eq!(pd.args[0].k, "machine");
        assert_eq!(pd.args[0].v, "Lab Mac");
        assert_eq!(pd.args[1].k, "project");
        assert_eq!(pd.args[1].v, "acme/psu");
        assert_eq!(pd.args[2].k, "revision");
        assert_eq!(pd.args[2].v, "rev-b-9f2a");

        let pd_no_rev = pre_dispatch_of(sample_machine(), "acme/psu", None);
        assert_eq!(pd_no_rev.label_key, "task.predispatch.no.revision");
        assert_eq!(pd_no_rev.args.len(), 2);
    }

    #[test]
    fn approval_card_projects_per_gate_keys_timebox_presets_and_clamps_90d_cap() {
        let now_ms = 1_764_900_000_000;
        let card = approval_card_of(&ApprovalCardFacts {
            approval_id: "apr-54".to_string(),
            gate_kind: ApprovalGateKind::BotAction,
            status: ApprovalCardStatus::Pending,
            bot_name: "Release Bot".to_string(),
            on_behalf_of_name: Some("Kelly".to_string()),
            action: Some("run DRC".to_string()),
            secret_name: None,
            machine_name: "Lab Mac".to_string(),
            from_machine_name: None,
            project_name: Some("acme/psu".to_string()),
            request_expires_at_ms: Some(now_ms + 86_400_000),
            can_decide: true,
            offered_scopes: vec![
                ApprovalScopeKind::Once,
                ApprovalScopeKind::Session,
                ApprovalScopeKind::UntilTime,
                ApprovalScopeKind::ThisProject,
            ],
            // 365 days must clamp to MAX_GRANT_HOURS (90 days = 2160h)
            until_preset_hours: vec![24, 24 * 7, 24 * 365],
            now_ms,
            outcome: None,
        });

        assert_eq!(card.label_key, "approval.bot.action");
        assert_eq!(card.tone, "attention");
        assert_eq!(card.expiry_label_key.as_deref(), Some("approval.request.expires"));
        assert_eq!(card.expiry_args[0].as_kind.as_deref(), Some("time"));
        assert_eq!(card.scopes.len(), 4);

        let until_scope = card
            .scopes
            .iter()
            .find(|s| s.scope == ApprovalScopeKind::UntilTime)
            .unwrap();
        assert_eq!(until_scope.presets.len(), 3);
        assert_eq!(until_scope.presets[2].hours, MAX_GRANT_HOURS);
        assert_eq!(until_scope.presets[2].args[1].as_kind.as_deref(), Some("time"));

        let proj_scope = card
            .scopes
            .iter()
            .find(|s| s.scope == ApprovalScopeKind::ThisProject)
            .unwrap();
        assert_eq!(proj_scope.args[0].k, "project");
        assert_eq!(proj_scope.args[0].v, "acme/psu");
        assert!(card.allowed_actions.iter().any(|a| a.id == "deny"));
    }

    #[test]
    fn approval_card_migrate_and_approved_outcome_carry_from_to_and_approver() {
        let card = approval_card_of(&ApprovalCardFacts {
            approval_id: "apr-53".to_string(),
            gate_kind: ApprovalGateKind::BotMigrate,
            status: ApprovalCardStatus::Approved,
            bot_name: "DFM Review".to_string(),
            on_behalf_of_name: Some("Liam Ortiz".to_string()),
            action: None,
            secret_name: None,
            machine_name: "Cloud Hub West".to_string(),
            from_machine_name: Some("Lab Mac".to_string()),
            project_name: Some("acme/flight-ctrl".to_string()),
            request_expires_at_ms: None,
            can_decide: true,
            offered_scopes: vec![ApprovalScopeKind::Once, ApprovalScopeKind::UntilTime],
            until_preset_hours: vec![24 * 7],
            now_ms: 1_764_900_000_000,
            outcome: Some(ApprovalOutcome {
                approver_name: "Maya Chen".to_string(),
                scope: ApprovalScopeKind::UntilTime,
                grant_expires_at_ms: Some(1_765_504_800_000),
            }),
        });

        assert_eq!(card.label_key, "approval.bot.migrate");
        assert!(card.args.iter().any(|a| a.k == "from" && a.v == "Lab Mac"));
        assert!(card.args.iter().any(|a| a.k == "to" && a.v == "Cloud Hub West"));
        assert!(card.allowed_actions.is_empty());
        assert_eq!(
            card.outcome_label_key.as_deref(),
            Some("approval.status.approved.until")
        );
        assert!(card
            .outcome_args
            .iter()
            .any(|a| a.k == "approver" && a.v == "Maya Chen"));
        assert!(card
            .outcome_args
            .iter()
            .any(|a| a.k == "until" && a.as_kind.as_deref() == Some("time")));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn live_hub_bot_tasks_now_and_apply_task_action_roundtrip() {
        use crate::net::peering::tests::node_extra;

        let n = node_extra("bot-tasks-live", false, false, None).await;
        let hub = n.hub.clone();
        let bot = BotId::new("bot-live");
        assert!(bot_tasks_now(&hub, &bot).is_empty());

        let path = action_store_path(&hub.cfg.home);
        let mut store = ActionStore::open(&path, 10_000).unwrap();
        let key = ActionKey {
            realm: "personal".to_string(),
            bot_id: bot.clone(),
            action_id: "act-live-1".to_string(),
        };
        store
            .reserve(key.clone(), 1, "digest-live", true, Some(sample_machine()), 10_000)
            .unwrap();
        store.mark_running(&key, 1, 10_100).unwrap();
        drop(store);

        // Live read from hub disk store shows Running + request_stop
        let rows = bot_tasks_now(&hub, &bot);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label_key, "task.state.running");
        assert_eq!(rows[0].allowed_actions[0].id, "request_stop");

        // Pressing request_stop on a Running side-effecting action transitions to OutcomeUnknown
        // (cannot prove the external call didn't apply) and offers ONLY check_result.
        let after_stop = apply_task_action(&hub, &key, "request_stop", 10_200).unwrap();
        assert_eq!(after_stop.label_key, "task.state.outcome.unknown");
        assert_eq!(after_stop.allowed_actions.len(), 1);
        assert_eq!(after_stop.allowed_actions[0].id, "check_result");
        // Live action handler refuses blind run_again on OutcomeUnknown
        assert!(matches!(
            apply_task_action(&hub, &key, "run_again", 10_250),
            Err(ActionError::OutcomeUnknownNoAutoRetry { .. })
        ));

        // Now test cancel on a Reserved action (pre-execution -> Cancelled + run_again)
        let key_res = ActionKey {
            realm: "personal".to_string(),
            bot_id: bot.clone(),
            action_id: "act-live-2".to_string(),
        };
        let mut store2 = ActionStore::load_snapshot(&path).unwrap();
        store2
            .reserve(key_res.clone(), 2, "digest-res", true, Some(sample_machine()), 10_300)
            .unwrap();
        drop(store2);

        let after_cancel = apply_task_action(&hub, &key_res, "cancel", 10_400).unwrap();
        assert_eq!(after_cancel.label_key, "task.state.cancelled");
        assert_eq!(after_cancel.allowed_actions[0].id, "run_again");

        let rows2 = bot_tasks_now(&hub, &bot);
        assert_eq!(rows2.len(), 2);
        assert_eq!(rows2[0].action_id, "act-live-2");
        assert_eq!(rows2[1].action_id, "act-live-1");

        // Live pre_dispatch_now resolves local machine name
        let pd = pre_dispatch_now(&hub, "local", "acme/psu", Some("rev-c"));
        assert_eq!(pd.label_key, "task.predispatch");
        assert_eq!(pd.machine.mid, "local");
        assert!(!pd.machine.name.is_empty());
    }
}
