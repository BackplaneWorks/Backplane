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
    "task.action.open.result",
    "task.action.check.result",
    "task.action.run.again",
    "task.title.thread.launch",
    "task.title.thread.launch.generic",
    "task.title.thread.send",
    "task.title.thread.interrupt",
    "task.title.thread.update",
    "task.title.thread.settle",
    "task.title.other",
    "task.predispatch",
    "task.predispatch.no.revision",
];

/// Complete exported list of cross-machine approval card label keys for en/es/ja catalog parity.
pub const ALL_APPROVAL_CARD_LABEL_KEYS: &[&str] = &[
    "approval.bot.action",
    "approval.bot.action.unattended",
    "approval.thread.action",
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
    "approval.stale",
];

fn arg_str(k: &str, v: impl Into<String>) -> FleetArg {
    FleetArg {
        k: k.to_string(),
        v: Value::String(v.into()),
        as_kind: None,
        currency: None,
    }
}

fn arg_num(k: &str, v: u64) -> FleetArg {
    FleetArg {
        k: k.to_string(),
        v: json!(v),
        as_kind: None,
        currency: None,
    }
}

/// A moment that may be days away (a grant's or a request's end): `as: "datetime"`, so a client writes the day and not a bare clock time.
fn arg_time(k: &str, ms: u64) -> FleetArg {
    FleetArg {
        k: k.to_string(),
        v: json!(ms),
        as_kind: Some("datetime".to_string()),
        currency: None,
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
    pub title_key: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub title_args: Vec<FleetArg>,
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
pub fn task_row_of(receipt: &Receipt) -> TaskRowView {
    let label_key = task_state_key(receipt.state).to_string();
    let title_key = if receipt.title_key.trim().is_empty() {
        "task.title.other".to_string()
    } else {
        catalog_key(receipt.title_key.trim())
    };
    let mut title_args: Vec<FleetArg> = receipt
        .title_args
        .iter()
        .map(|(k, v)| arg_str(k, v))
        .collect();
    if title_key == "task.title.other" && title_args.is_empty() {
        title_args.push(arg_str("tool", &receipt.key.action_id));
    }
    let reason_code = receipt.reason_code.as_deref().map(catalog_key);
    let tone = task_state_tone(receipt.state).to_string();

    let mut args = Vec::new();
    if let Some(m) = &receipt.machine {
        if !m.name.trim().is_empty() {
            args.push(arg_str("machine", m.name.trim()));
        }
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
            ReceiptAction::OpenResult => ("open_result", "task.action.open.result"),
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
        "title_key": &title_key,
        "title_args": &title_args,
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
        title_key,
        title_args,
        reason_code,
        args,
        tone,
        machine: receipt.machine.clone(),
        result_ref: receipt.result_ref.clone(),
        allowed_actions,
        revision,
    }
}

/// Live helper: project every visible (job, non-lookup) receipt in `ActionStore` belonging to
/// `bot_id` (newest first). Read-only lookups (`visible == false`) are excluded so they never
/// clutter task rows.
pub fn task_rows_for_store(store: &ActionStore, bot_id: &BotId) -> Vec<TaskRowView> {
    store
        .list_for_bot(bot_id)
        .iter()
        .filter(|receipt| receipt.visible)
        .map(task_row_of)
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
        "check_result" | "open_result" => store.get(key).ok_or(ActionError::NotFound)?,
        "run_again" | "retry" => {
            let cur = store.get(key).ok_or(ActionError::NotFound)?;
            if cur.state == ActionState::OutcomeUnknown {
                return Err(ActionError::OutcomeUnknownNoAutoRetry { receipt: cur });
            }
            cur
        }
        _ => return Err(ActionError::NotFound),
    };
    Ok(task_row_of(&receipt))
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
    /// When `false`, the request originated in a normal thread rather than a named bot thread,
    /// so `approval_card_of` emits `"approval.thread.action"` with `{k: "thread"}` instead of
    /// naming the thread as if it were a bot.
    pub is_bot_thread: bool,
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
        ApprovalGateKind::BotAction if !facts.is_bot_thread => {
            let mut a = vec![
                arg_str("thread", facts.bot_name.trim()),
                arg_str(
                    "action",
                    facts.action.as_deref().unwrap_or("run action").trim(),
                ),
                arg_str("machine", facts.machine_name.trim()),
            ];
            if let Some(p) = person {
                a.push(arg_str("person", p));
            }
            ("approval.thread.action".to_string(), a)
        }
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

// ---------------------------------------------------------------------------
// 3. Live Personal Approval Cards & Time-Boxed Grant Persistence
// ---------------------------------------------------------------------------

/// Persisted time-boxed or project-scoped personal approval grant checked by `Mcp::permit`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalApprovalGrant {
    pub id: String,
    pub thread: String,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub scope: ApprovalScopeKind,
    pub created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    #[serde(default)]
    pub revoked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at_ms: Option<u64>,
}

/// Client-facing view of one personal approval grant (Settings › Permissions), matching the
/// Enterprise portal's grants list shape.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonalApprovalGrantView {
    pub id: String,
    pub tool: String,
    pub scope: ApprovalScopeKind,
    pub thread: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    /// `"active"` | `"expired"` | `"revoked"`
    pub status: String,
    pub created_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    pub until_revoked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at_ms: Option<u64>,
}

fn load_latest_grants(home: &Path) -> Vec<PersonalApprovalGrant> {
    use std::io::{BufRead, BufReader};
    let path = approval_grants_path(home);
    let Ok(f) = std::fs::File::open(&path) else {
        return Vec::new();
    };
    let mut latest_by_id: std::collections::HashMap<String, PersonalApprovalGrant> =
        std::collections::HashMap::new();
    for line in BufReader::new(f).lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(g) = serde_json::from_str::<PersonalApprovalGrant>(trimmed) {
            latest_by_id.insert(g.id.clone(), g);
        }
    }
    let mut out: Vec<PersonalApprovalGrant> = latest_by_id.into_values().collect();
    out.sort_by(|a, b| {
        b.created_at_ms
            .cmp(&a.created_at_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// Live hub gatherer: list personal time-boxed/project approval grants (Settings › Permissions).
pub async fn approval_grants_now(hub: &Arc<Hub>, now_ms: u64) -> Vec<PersonalApprovalGrantView> {
    let grants = load_latest_grants(&hub.cfg.home);
    if grants.is_empty() {
        return Vec::new();
    }
    let model = hub.model().await;
    grants
        .into_iter()
        .map(|g| {
            let status = if g.revoked {
                "revoked"
            } else if g.expires_at_ms.is_some_and(|exp| now_ms >= exp) {
                "expired"
            } else {
                "active"
            }
            .to_string();
            let project_name = g
                .project
                .as_deref()
                .and_then(|pid| model.projects.get(pid))
                .map(|p| p.title.clone())
                .filter(|s| !s.trim().is_empty());
            let thread_title = model
                .threads
                .get(&g.thread)
                .map(|t| t.title.clone())
                .filter(|s| !s.trim().is_empty());
            let until_revoked = g.scope == ApprovalScopeKind::ThisProject && g.expires_at_ms.is_none();
            PersonalApprovalGrantView {
                id: g.id,
                tool: g.tool,
                scope: g.scope,
                thread: g.thread,
                thread_title,
                project_id: g.project,
                project_name,
                status,
                created_at_ms: g.created_at_ms,
                expires_at_ms: g.expires_at_ms,
                until_revoked,
                revoked_at_ms: g.revoked_at_ms,
            }
        })
        .collect()
}

/// Revoke a persisted personal approval grant by id so subsequent requests prompt again.
pub fn revoke_timebox_grant(
    home: &Path,
    grant_id: &str,
    now_ms: u64,
) -> Result<PersonalApprovalGrant, String> {
    let Some(mut grant) = load_latest_grants(home)
        .into_iter()
        .find(|g| g.id == grant_id)
    else {
        return Err("not_found".to_string());
    };
    grant.revoked = true;
    grant.revoked_at_ms = Some(now_ms);
    save_timebox_grant(home, &grant).map_err(|e| e.to_string())?;
    Ok(grant)
}

/// Canonical path for personal time-boxed approval grants (`<home>/bots/approval_grants.jsonl`).
pub fn approval_grants_path(home: &Path) -> PathBuf {
    home.join("bots").join("approval_grants.jsonl")
}

/// Persist a personal approval grant with durable `sync_data()`.
pub fn save_timebox_grant(home: &Path, grant: &PersonalApprovalGrant) -> std::io::Result<()> {
    use std::io::Write;
    let path = approval_grants_path(home);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut line = serde_json::to_string(grant)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    line.push('\n');
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    f.write_all(line.as_bytes())?;
    f.flush()?;
    f.sync_data()?;
    Ok(())
}

/// Check whether an active (non-revoked, non-expired) personal time-boxed or project grant covers
/// `(thread, project, tool)` at `now_ms`. Called live by `agents::mcp::Mcp::permit`.
///
/// - `ApprovalScopeKind::ThisProject`: matches any thread in the same `project` for `tool`.
/// - `ApprovalScopeKind::UntilTime`: matches `(thread, tool)` while `now_ms < expires_at_ms`.
/// - Never admits tool Y when the grant is for tool X.
pub fn has_active_timebox_grant(
    home: &Path,
    thread: &str,
    project: Option<&str>,
    tool: &str,
    now_ms: u64,
) -> bool {
    use std::io::{BufRead, BufReader};
    let path = approval_grants_path(home);
    let Ok(f) = std::fs::File::open(&path) else {
        return false;
    };
    let mut latest_by_id: std::collections::HashMap<String, PersonalApprovalGrant> =
        std::collections::HashMap::new();
    for line in BufReader::new(f).lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(g) = serde_json::from_str::<PersonalApprovalGrant>(trimmed) {
            latest_by_id.insert(g.id.clone(), g);
        }
    }
    let project_norm = project.map(str::trim).filter(|s| !s.is_empty());
    latest_by_id.values().any(|g| {
        if g.revoked || g.tool != tool {
            return false;
        }
        match g.scope {
            ApprovalScopeKind::ThisProject => {
                let g_proj = g.project.as_deref().map(str::trim).filter(|s| !s.is_empty());
                g_proj.is_some() && g_proj == project_norm
            }
            ApprovalScopeKind::UntilTime => {
                g.thread == thread && g.expires_at_ms.is_some_and(|exp| now_ms < exp)
            }
            ApprovalScopeKind::Once | ApprovalScopeKind::Session => false,
        }
    })
}

struct BotThreadCache {
    seen: usize,
    bot_by_id: std::collections::HashMap<String, (String, String)>,
}

static BOT_THREAD_CACHE: std::sync::LazyLock<
    std::sync::Mutex<Vec<(std::path::PathBuf, BotThreadCache)>>,
> = std::sync::LazyLock::new(Default::default);

/// Resolve whether `thread_id` belongs to a named bot (returning `Some(bot_name)`).
/// Uses the live `Bots` world or `statehost` fold in O(1); falls back to an incremental
/// chunked scan for standalone unit-test hubs without `Bots` or `statehost`.
async fn bot_name_for_thread(hub: &Arc<Hub>, thread_id: &str) -> Option<String> {
    if let Some(bots) = crate::bots::api::of(hub) {
        let w = bots.world_read().await;
        return w
            .bots
            .values()
            .find(|b| !b.deleted && b.thread == thread_id)
            .map(|b| b.name.clone())
            .filter(|n| !n.trim().is_empty());
    }
    if let Some(found) = crate::statehost::with_state_of(hub, |st| {
        st.bot_of_thread(thread_id)
            .and_then(|bid| st.bots_nav.get(&bid))
            .map(|b| b.name.clone())
            .filter(|n| !n.trim().is_empty())
    }) {
        return found;
    }
    let path = hub.store.path().to_path_buf();
    let total = hub.store.len();
    let mut cache = BOT_THREAD_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let idx = if let Some(i) = cache.iter().position(|(p, _)| *p == path) {
        i
    } else {
        if cache.len() >= 32 {
            cache.remove(0);
        }
        cache.push((
            path,
            BotThreadCache { seen: 0, bot_by_id: std::collections::HashMap::new() },
        ));
        cache.len() - 1
    };
    let entry = &mut cache[idx].1;
    if entry.seen > total {
        *entry = BotThreadCache { seen: 0, bot_by_id: std::collections::HashMap::new() };
    }
    while entry.seen < total {
        let to = (entry.seen + 4096).min(total);
        if let Ok(lines) = hub.store.range(entry.seen, to) {
            for line in lines {
                if !(line.contains("\"BotSet\"") || line.contains("\"BotDeleted\"")) {
                    continue;
                }
                let Ok(ev) = serde_json::from_str::<Value>(&line) else { continue };
                match ev.get("$").and_then(Value::as_str).unwrap_or("") {
                    "BotSet" => {
                        let id = ev.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                        let name = ev.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                        let th = ev.get("thread").and_then(Value::as_str).unwrap_or("").to_string();
                        if !id.is_empty() && !th.is_empty() {
                            entry.bot_by_id.insert(id, (th, name));
                        }
                    }
                    "BotDeleted" => {
                        if let Some(id) = ev.get("id").and_then(Value::as_str) {
                            entry.bot_by_id.remove(id);
                        }
                    }
                    _ => {}
                }
            }
        }
        entry.seen = to;
    }
    entry
        .bot_by_id
        .values()
        .find(|(th, _)| th == thread_id)
        .map(|(_, name)| name.clone())
        .filter(|n| !n.trim().is_empty())
}

#[derive(Clone)]
struct OpenApprovalAsk {
    id: String,
    thread: String,
    tool: String,
    at_s: u64,
}

const APPROVAL_ASK_TAIL: usize = 4096;

struct ApprovalAskCache {
    seen: usize,
    open: std::collections::BTreeMap<String, OpenApprovalAsk>,
    answered: std::collections::HashSet<String>,
}

static APPROVAL_ASK_CACHE: std::sync::LazyLock<
    std::sync::Mutex<Vec<(std::path::PathBuf, ApprovalAskCache)>>,
> = std::sync::LazyLock::new(Default::default);

/// Incrementally track approval asks over the bounded log tail (`APPROVAL_ASK_TAIL` on cold
/// start, delta-only thereafter) in chunked `store.range` reads with substring pre-filtering.
fn sync_approval_ask_tail(
    hub: &Arc<Hub>,
) -> (std::collections::BTreeMap<String, OpenApprovalAsk>, std::collections::HashSet<String>) {
    let path = hub.store.path().to_path_buf();
    let total = hub.store.len();
    let floor = total.saturating_sub(APPROVAL_ASK_TAIL);
    let mut cache = APPROVAL_ASK_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let idx = if let Some(i) = cache.iter().position(|(p, _)| *p == path) {
        i
    } else {
        if cache.len() >= 32 {
            cache.remove(0);
        }
        cache.push((
            path,
            ApprovalAskCache {
                seen: floor,
                open: std::collections::BTreeMap::new(),
                answered: std::collections::HashSet::new(),
            },
        ));
        cache.len() - 1
    };
    let entry = &mut cache[idx].1;
    if entry.seen > total {
        *entry = ApprovalAskCache {
            seen: floor,
            open: std::collections::BTreeMap::new(),
            answered: std::collections::HashSet::new(),
        };
    }
    let mut at = entry.seen.max(floor);
    while at < total {
        let to = (at + 4096).min(total);
        if let Ok(lines) = hub.store.range(at, to) {
            for line in lines {
                if !(line.contains("\"AskOpened\"")
                    || line.contains("\"AskClosed\"")
                    || line.contains("\"AskAnswered\""))
                {
                    continue;
                }
                let Ok(ev) = serde_json::from_str::<Value>(&line) else { continue };
                match ev.get("$").and_then(Value::as_str).unwrap_or("") {
                    "AskOpened" => {
                        if ev.get("kind").and_then(Value::as_str) != Some("approval") {
                            continue;
                        }
                        let id = ev.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                        let thread =
                            ev.get("thread").and_then(Value::as_str).unwrap_or("").to_string();
                        let tool = ev.get("tool").and_then(Value::as_str).unwrap_or("").to_string();
                        let at_s = ev.get("at").and_then(Value::as_u64).unwrap_or(0);
                        if !id.is_empty() {
                            entry.answered.remove(&id);
                            entry
                                .open
                                .insert(id.clone(), OpenApprovalAsk { id, thread, tool, at_s });
                        }
                    }
                    "AskClosed" => {
                        if let Some(id) = ev.get("id").and_then(Value::as_str) {
                            entry.open.remove(id);
                            entry.answered.remove(id);
                        }
                    }
                    "AskAnswered" => {
                        if let Some(id) = ev.get("id").and_then(Value::as_str) {
                            entry.open.remove(id);
                            entry.answered.insert(id.to_string());
                            if entry.answered.len() > 1024 {
                                entry.answered.clear();
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        at = to;
    }
    entry.seen = total;
    (entry.open.clone(), entry.answered.clone())
}

fn open_approval_asks(hub: &Arc<Hub>) -> Vec<OpenApprovalAsk> {
    if let Some(state_asks) = crate::statehost::with_state_of(hub, |st| {
        st.ask_data
            .iter()
            .filter(|a| a.2 == "approval" && !a.0.is_empty())
            .map(|a| (a.0.clone(), a.1.clone(), a.3.clone()))
            .collect::<Vec<_>>()
    }) {
        if state_asks.is_empty() {
            return Vec::new();
        }
        let (tail_open, tail_answered) = sync_approval_ask_tail(hub);
        let mut by_id: std::collections::BTreeMap<String, OpenApprovalAsk> =
            std::collections::BTreeMap::new();
        for (id, thread, tool) in state_asks {
            if tail_answered.contains(&id) {
                continue;
            }
            let at_s = tail_open.get(&id).map_or(0, |a| a.at_s);
            by_id.insert(id.clone(), OpenApprovalAsk { id, thread, tool, at_s });
        }
        return by_id.into_values().collect();
    }
    sync_approval_ask_tail(hub).0.into_values().collect()
}

/// Structured result of `apply_approval` (zero hub prose on stale requests).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ApplyApprovalOutcome {
    Decided {
        stale: bool,
        card: ApprovalCardView,
    },
    Stale {
        stale: bool,
        label_key: String,
        cards: Vec<ApprovalCardView>,
    },
}

/// Live hub gatherer: project every open `kind == "approval"` ask in `hub.store` into a keyed
/// `ApprovalCardView` with bounded time-box scope choices.
pub async fn approval_cards_now(hub: &Arc<Hub>) -> Vec<ApprovalCardView> {
    let asks = open_approval_asks(hub);
    if asks.is_empty() {
        return Vec::new();
    }
    let now_ms = crate::hub::now_ms();
    let machine_name = crate::plat::hub::hostname();
    let mut bot_names: std::collections::HashMap<String, Option<String>> =
        std::collections::HashMap::new();
    for ask in &asks {
        if !bot_names.contains_key(&ask.thread) {
            let name = bot_name_for_thread(hub, &ask.thread).await;
            bot_names.insert(ask.thread.clone(), name);
        }
    }
    let model = hub.model().await;
    asks.into_iter()
        .map(|ask| {
            let thread_meta = model.threads.get(&ask.thread);
            let maybe_bot = bot_names.get(&ask.thread).cloned().flatten();
            let is_bot_thread = maybe_bot.is_some();
            let subject_name = maybe_bot.unwrap_or_else(|| {
                thread_meta
                    .map(|t| t.title.clone())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| ask.thread.clone())
            });
            let project_name = thread_meta
                .and_then(|t| model.projects.get(&t.project))
                .map(|p| p.title.clone())
                .filter(|s| !s.trim().is_empty());
            let mut offered = vec![
                ApprovalScopeKind::Once,
                ApprovalScopeKind::Session,
                ApprovalScopeKind::UntilTime,
            ];
            if project_name.is_some() {
                offered.push(ApprovalScopeKind::ThisProject);
            }
            approval_card_of(&ApprovalCardFacts {
                approval_id: ask.id,
                gate_kind: ApprovalGateKind::BotAction,
                status: ApprovalCardStatus::Pending,
                is_bot_thread,
                bot_name: subject_name,
                on_behalf_of_name: None,
                action: Some(ask.tool),
                secret_name: None,
                machine_name: machine_name.clone(),
                from_machine_name: None,
                project_name,
                request_expires_at_ms: if ask.at_s > 0 {
                    Some(ask.at_s.saturating_mul(1000).saturating_add(86_400_000))
                } else {
                    None
                },
                can_decide: true,
                offered_scopes: offered,
                until_preset_hours: DEFAULT_UNTIL_PRESET_HOURS.to_vec(),
                now_ms,
                outcome: None,
            })
        })
        .collect()
}

fn format_utc_short_date(ms: u64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let days = (ms / 1000 / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as usize;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as usize;
    format!("{} {d}", MONTHS.get(m.saturating_sub(1)).copied().unwrap_or(""))
}

/// Live hub applier for a cross-machine/personal approval card press:
/// - When `ask_id` is no longer pending, returns `ApplyApprovalOutcome::Stale` with
///   `{stale: true, label_key: "approval.stale", cards: <fresh>}` (zero hub prose).
/// - Persists a bounded time-box (`UntilTime`, clamped to `MAX_GRANT_HOURS`) or project grant
///   (keyed by `project_id` so every thread in that project is covered!) to
///   `<home>/bots/approval_grants.jsonl`.
/// - Commits `AskAnswered` into `hub.store` and returns `ApplyApprovalOutcome::Decided`.
pub async fn apply_approval(
    hub: &Arc<Hub>,
    ask_id: &str,
    scope: ApprovalScopeKind,
    until_ms: Option<u64>,
    deny: bool,
    approver_name: &str,
    now_ms: u64,
) -> Result<ApplyApprovalOutcome, String> {
    let Some(ask) = open_approval_asks(hub).into_iter().find(|a| a.id == ask_id) else {
        let cards = approval_cards_now(hub).await;
        return Ok(ApplyApprovalOutcome::Stale {
            stale: true,
            label_key: "approval.stale".to_string(),
            cards,
        });
    };

    let maybe_bot = bot_name_for_thread(hub, &ask.thread).await;
    let is_bot_thread = maybe_bot.is_some();
    let (subject_name, project_id, project_name) = {
        let model = hub.model().await;
        let thread_meta = model.threads.get(&ask.thread);
        let subj = maybe_bot.unwrap_or_else(|| {
            thread_meta
                .map(|t| t.title.clone())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| ask.thread.clone())
        });
        let pid = thread_meta
            .map(|t| t.project.clone())
            .filter(|s| !s.trim().is_empty());
        let pname = thread_meta
            .and_then(|t| model.projects.get(&t.project))
            .map(|p| p.title.clone())
            .filter(|s| !s.trim().is_empty());
        (subj, pid, pname)
    };

    let clamped_until = if !deny && scope == ApprovalScopeKind::UntilTime {
        let max_until = now_ms.saturating_add(MAX_GRANT_HOURS.saturating_mul(3_600_000));
        let requested = until_ms.unwrap_or_else(|| now_ms.saturating_add(24 * 7 * 3_600_000));
        Some(requested.clamp(now_ms.saturating_add(60_000), max_until))
    } else {
        None
    };

    if !deny && matches!(scope, ApprovalScopeKind::UntilTime | ApprovalScopeKind::ThisProject) {
        let grant = PersonalApprovalGrant {
            id: format!("pgr-{ask_id}"),
            thread: ask.thread.clone(),
            tool: ask.tool.clone(),
            project: project_id.clone(),
            scope,
            created_at_ms: now_ms,
            expires_at_ms: clamped_until,
            revoked: false,
            revoked_at_ms: None,
        };
        save_timebox_grant(&hub.cfg.home, &grant).map_err(|e| e.to_string())?;
    }

    let answer = if deny {
        "decline"
    } else if scope == ApprovalScopeKind::Session {
        "session"
    } else {
        "accept"
    };
    // Wake the live permission_prompt waiter via `ask.answer` when Agents is registered;
    // fall back to committing `AskAnswered` directly for standalone unit-test hubs.
    let mut c = crate::hub::Conn {
        local_view_socket: false,
        sent: vec![],
        client: 0,
        gen: String::new(),
        view_id: String::new(),
        target: Value::Null,
        cbor: false,
        lastrev: 0,
    };
    let answered_live = hub
        .request_here(
            &mut c,
            &json!({"id": 0, "m": "ask.answer", "p": {"id": ask.id, "answer": answer}}),
        )
        .await
        .into_iter()
        .any(|v| v["t"] == "reply" && v["ok"] == true);
    if !answered_live {
        let ev = json!({
            "$": "AskClosed",
            "id": ask.id,
            "thread": ask.thread,
            "answer": answer,
            "at": now_ms / 1000,
        });
        hub.commit(&ev).await.map_err(|e| e.to_string())?;
    }
    if !deny && matches!(scope, ApprovalScopeKind::UntilTime | ApprovalScopeKind::ThisProject) {
        let summary = if scope == ApprovalScopeKind::ThisProject {
            let proj = project_name.as_deref().unwrap_or("this project");
            format!("Allowed all {} in {proj} until revoked", ask.tool)
        } else {
            let until_ms_val = clamped_until.unwrap_or(now_ms);
            let hrs = until_ms_val.saturating_sub(now_ms) / 3_600_000;
            let dur = if hrs <= 36 {
                "24 hours".to_string()
            } else if hrs % 24 == 0 {
                format!("{} days", hrs / 24)
            } else {
                format!("{} days", (hrs + 12) / 24)
            };
            let date = format_utc_short_date(until_ms_val);
            format!(
                "Allowed all {} in this thread for {dur} (until {date})",
                ask.tool
            )
        };
        let _ = hub
            .commit(&json!({
                "$": "ActivityLogged",
                "thread": ask.thread,
                "act": format!("grant:{}", ask.id),
                "tone": "info",
                "kind": "answer",
                "summary": summary,
                "at": now_ms / 1000,
            }))
            .await;
    }

    let card = approval_card_of(&ApprovalCardFacts {
        approval_id: ask.id,
        gate_kind: ApprovalGateKind::BotAction,
        status: if deny {
            ApprovalCardStatus::Denied
        } else {
            ApprovalCardStatus::Approved
        },
        is_bot_thread,
        bot_name: subject_name,
        on_behalf_of_name: None,
        action: Some(ask.tool),
        secret_name: None,
        machine_name: crate::plat::hub::hostname(),
        from_machine_name: None,
        project_name,
        request_expires_at_ms: None,
        can_decide: false,
        offered_scopes: Vec::new(),
        until_preset_hours: Vec::new(),
        now_ms,
        outcome: Some(ApprovalOutcome {
            approver_name: approver_name.to_string(),
            scope,
            grant_expires_at_ms: clamped_until,
        }),
    });
    Ok(ApplyApprovalOutcome::Decided { stale: false, card })
}

// ---------------------------------------------------------------------------
// 4. Hub RPC Registration (`bot.tasks.*` & `approval.cards.*`)
// ---------------------------------------------------------------------------

/// RPC methods registered by `install_rpcs` (called automatically at startup by `Agents::start_host`):
/// - `bot.tasks.get` (read-only): `{bot_id}` -> `{tasks: TaskRowView[]}`
/// - `bot.tasks.act` (mutating): `{realm?, bot_id, action_id, action}` -> `TaskRowView`
/// - `approval.cards.get` (read-only): `{}` -> `{cards: ApprovalCardView[]}`
/// - `approval.cards.act` (mutating): `{id, scope?, until_ms?, deny?, approver?}` -> `ApplyApprovalOutcome`
/// - `approval.grants.get` (read-only): `{}` -> `{grants: PersonalApprovalGrantView[]}`
/// - `approval.grants.revoke` (mutating): `{id}` -> `{revoked: true, id, grants}`
pub const BOT_TASK_RPC_METHODS: &[&str] = &[
    "bot.tasks.get",
    "bot.tasks.act",
    "approval.cards.get",
    "approval.cards.act",
    "approval.grants.get",
    "approval.grants.revoke",
];

struct BotTasksRpc;

impl crate::api::RpcHandler for BotTasksRpc {
    fn methods(&self) -> &'static [&'static str] {
        BOT_TASK_RPC_METHODS
    }

    fn call<'a>(
        &'a self,
        hub: &'a Arc<Hub>,
        _who: &'a crate::api::Caller,
        id: &'a Value,
        method: &'a str,
        params: &'a Value,
    ) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let reply = |ok: bool, r: Value| {
                if ok {
                    vec![json!({
                        "t": "reply",
                        "id": id,
                        "ok": true,
                        "result": r,
                    })]
                } else {
                    vec![json!({
                        "t": "reply",
                        "id": id,
                        "ok": false,
                        "error": r,
                    })]
                }
            };
            match method {
                "bot.tasks.get" => {
                    let bot_id = params.get("bot_id").and_then(Value::as_str).unwrap_or("");
                    if bot_id.is_empty() {
                        return reply(false, json!({"code": "bad_request"}));
                    }
                    let rows = bot_tasks_now(hub, &BotId::new(bot_id));
                    reply(true, json!({"tasks": rows}))
                }
                "bot.tasks.act" => {
                    let realm = params
                        .get("realm")
                        .and_then(Value::as_str)
                        .unwrap_or("personal");
                    let bot_id = params.get("bot_id").and_then(Value::as_str).unwrap_or("");
                    let action_id = params.get("action_id").and_then(Value::as_str).unwrap_or("");
                    let action = params.get("action").and_then(Value::as_str).unwrap_or("");
                    if bot_id.is_empty() || action_id.is_empty() || action.is_empty() {
                        return reply(false, json!({"code": "bad_request"}));
                    }
                    let key = ActionKey {
                        realm: realm.to_string(),
                        bot_id: BotId::new(bot_id),
                        action_id: action_id.to_string(),
                    };
                    match apply_task_action(hub, &key, action, crate::hub::now_ms()) {
                        Ok(row) => reply(true, serde_json::to_value(row).unwrap_or(Value::Null)),
                        Err(ActionError::OutcomeUnknownNoAutoRetry { receipt }) => reply(
                            false,
                            json!({"code": "outcome_unknown", "receipt": receipt}),
                        ),
                        Err(_) => reply(false, json!({"code": "not_found"})),
                    }
                }
                "approval.cards.get" => {
                    let cards = approval_cards_now(hub).await;
                    reply(true, json!({"cards": cards}))
                }
                "approval.cards.act" => {
                    let ask_id = params.get("id").and_then(Value::as_str).unwrap_or("");
                    if ask_id.is_empty() {
                        return reply(false, json!({"code": "bad_request"}));
                    }
                    let deny = params.get("deny").and_then(Value::as_bool).unwrap_or(false);
                    let scope = match params.get("scope").and_then(Value::as_str).unwrap_or("once") {
                        "session" => ApprovalScopeKind::Session,
                        "until_time" => ApprovalScopeKind::UntilTime,
                        "this_project" => ApprovalScopeKind::ThisProject,
                        _ => ApprovalScopeKind::Once,
                    };
                    let until_ms = params.get("until_ms").and_then(Value::as_u64);
                    let approver = params
                        .get("approver")
                        .and_then(Value::as_str)
                        .unwrap_or("you");
                    match apply_approval(
                        hub,
                        ask_id,
                        scope,
                        until_ms,
                        deny,
                        approver,
                        crate::hub::now_ms(),
                    )
                    .await
                    {
                        Ok(out) => reply(true, serde_json::to_value(out).unwrap_or(Value::Null)),
                        Err(_) => reply(false, json!({"code": "internal"})),
                    }
                }
                "approval.grants.get" => {
                    let grants = approval_grants_now(hub, crate::hub::now_ms()).await;
                    reply(true, json!({"grants": grants}))
                }
                "approval.grants.revoke" => {
                    let grant_id = params.get("id").and_then(Value::as_str).unwrap_or("");
                    if grant_id.is_empty() {
                        return reply(false, json!({"code": "bad_request"}));
                    }
                    let now_ms = crate::hub::now_ms();
                    match revoke_timebox_grant(&hub.cfg.home, grant_id, now_ms) {
                        Ok(_) => {
                            let grants = approval_grants_now(hub, now_ms).await;
                            reply(true, json!({"revoked": true, "id": grant_id, "grants": grants}))
                        }
                        Err(_) => reply(false, json!({"code": "not_found"})),
                    }
                }
                _ => reply(false, json!({"code": "unknown_method"})),
            }
        })
    }
}

/// Register `bot.tasks.get`, `bot.tasks.act`, `approval.cards.get`, and `approval.cards.act` on `hub`.
pub fn install_rpcs(hub: &Arc<Hub>) {
    hub.register_rpc(Arc::new(BotTasksRpc));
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
            title_key: "task.title.thread.send".to_string(),
            title_args: Vec::new(),
            visible: true,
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

        let row = task_row_of(&receipt);
        assert_eq!(row.label_key, "task.state.outcome.unknown");
        assert_eq!(row.title_key, "task.title.thread.send");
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
        assert_eq!(rows[1].allowed_actions[0].id, "open_result");
        assert_eq!(rows[1].allowed_actions[0].label_key, "task.action.open.result");
    }

    #[test]
    fn three_reads_and_one_send_yields_one_visible_task_row() {
        let mut store = ActionStore::in_memory();
        let bot = BotId::new("bot-bub");
        for i in 0..3 {
            let k = ActionKey {
                realm: "personal".to_string(),
                bot_id: bot.clone(),
                action_id: format!("read-{i}"),
            };
            store
                .reserve_keyed(
                    k,
                    1,
                    "task.title.other",
                    vec![("tool".into(), "thread_list".into())],
                    false, // read-only lookup -> not a visible task row
                    false,
                    format!("r-{i}"),
                    Some(sample_machine()),
                    1000 + i,
                )
                .unwrap();
        }
        let k_send = ActionKey {
            realm: "personal".to_string(),
            bot_id: bot.clone(),
            action_id: "send-1".to_string(),
        };
        store
            .reserve_keyed(
                k_send,
                1,
                "task.title.thread.send",
                Vec::new(),
                true,
                true,
                "s-1",
                Some(sample_machine()),
                2000,
            )
            .unwrap();

        let rows = task_rows_for_store(&store, &bot);
        assert_eq!(rows.len(), 1, "read-only lookups must never bury visible jobs");
        assert_eq!(rows[0].action_id, "send-1");
        assert_eq!(rows[0].title_key, "task.title.thread.send");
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
            is_bot_thread: true,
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
        assert_eq!(card.expiry_args[0].as_kind.as_deref(), Some("datetime"));
        assert_eq!(card.scopes.len(), 4);

        let until_scope = card
            .scopes
            .iter()
            .find(|s| s.scope == ApprovalScopeKind::UntilTime)
            .unwrap();
        assert_eq!(until_scope.presets.len(), 3);
        assert_eq!(until_scope.presets[2].hours, MAX_GRANT_HOURS);
        assert_eq!(until_scope.presets[2].args[1].as_kind.as_deref(), Some("datetime"));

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
            is_bot_thread: true,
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
            .any(|a| a.k == "until" && a.as_kind.as_deref() == Some("datetime")));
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

    #[tokio::test(flavor = "multi_thread")]
    async fn live_hub_approval_cards_now_and_timebox_grant_skips_second_prompt() {
        use crate::net::peering::tests::node_extra;

        let n = node_extra("approval-live", false, false, None).await;
        let hub = n.hub.clone();
        install_rpcs(&hub);
        let now_ms = 1_764_900_000_000;
        let thread_a = "t-approval-a";
        let thread_b = "t-approval-b";
        let proj_psu = "proj-psu";
        let ask_id_1 = "q-approval-1";
        let ask_id_2 = "q-approval-2";

        // Create a project and a normal (non-bot) thread "Fix DRC errors"
        hub.commit(&json!({
            "$": "ProjectCreated",
            "id": proj_psu,
            "title": "acme/psu",
            "root": "/tmp/acme-psu",
            "at": now_ms / 1000,
        }))
        .await
        .unwrap();
        hub.commit(&json!({
            "$": "ThreadCreated",
            "id": thread_a,
            "project": proj_psu,
            "title": "Fix DRC errors",
            "at": now_ms / 1000,
        }))
        .await
        .unwrap();
        hub.commit(&json!({
            "$": "AskOpened",
            "id": ask_id_1,
            "thread": thread_a,
            "kind": "approval",
            "tool": "Bash",
            "detail": "kicad-cli pcb drc",
            "options": "",
            "at": now_ms / 1000,
        }))
        .await
        .unwrap();

        let cards = approval_cards_now(&hub).await;
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].approval_id, ask_id_1);
        assert_eq!(cards[0].status, ApprovalCardStatus::Pending);
        // Non-bot thread must use thread-worded key, NOT name the thread as a bot!
        assert_eq!(cards[0].label_key, "approval.thread.action");
        assert!(cards[0]
            .args
            .iter()
            .any(|a| a.k == "thread" && a.v == "Fix DRC errors"));
        assert!(cards[0]
            .scopes
            .iter()
            .any(|s| s.scope == ApprovalScopeKind::ThisProject));

        // 1. Grant `ThisProject` on thread A -> covers thread B in the same project, NEVER tool Y or another project!
        let decided_proj = apply_approval(
            &hub,
            ask_id_1,
            ApprovalScopeKind::ThisProject,
            None,
            false,
            "Maya Chen",
            now_ms,
        )
        .await
        .unwrap();
        match decided_proj {
            ApplyApprovalOutcome::Decided { stale, card } => {
                assert!(!stale);
                assert_eq!(card.status, ApprovalCardStatus::Approved);
                assert_eq!(
                    card.outcome_label_key.as_deref(),
                    Some("approval.status.approved.project")
                );
            }
            other => panic!("expected Decided, got {other:?}"),
        }
        assert!(has_active_timebox_grant(
            &hub.cfg.home,
            thread_b,
            Some(proj_psu),
            "Bash",
            now_ms + 3_600_000
        ));
        assert!(!has_active_timebox_grant(
            &hub.cfg.home,
            thread_b,
            Some(proj_psu),
            "Write",
            now_ms + 3_600_000
        ));
        assert!(!has_active_timebox_grant(
            &hub.cfg.home,
            thread_b,
            Some("proj-other"),
            "Bash",
            now_ms + 3_600_000
        ));

        // 2. Stale approval press returns structured `{stale: true, label_key: "approval.stale", cards}` (zero hub prose)
        let stale_out = apply_approval(
            &hub,
            ask_id_1,
            ApprovalScopeKind::Once,
            None,
            false,
            "Maya Chen",
            now_ms + 1000,
        )
        .await
        .unwrap();
        match stale_out {
            ApplyApprovalOutcome::Stale {
                stale,
                label_key,
                cards,
            } => {
                assert!(stale);
                assert_eq!(label_key, "approval.stale");
                assert!(cards.is_empty());
            }
            other => panic!("expected Stale, got {other:?}"),
        }

        // 3. Grant `UntilTime` (7 days) on a bot thread -> uses `approval.bot.action`, expires after 7d, refuses tool Y
        let bot_thread = "t-bot-release";
        hub.commit(&json!({
            "$": "BotSet",
            "id": "b-rel",
            "name": "Release Bot",
            "thread": bot_thread,
            "at": now_ms / 1000,
        }))
        .await
        .unwrap();
        hub.commit(&json!({
            "$": "AskOpened",
            "id": ask_id_2,
            "thread": bot_thread,
            "kind": "approval",
            "tool": "kicad_edit",
            "detail": "update silkscreen",
            "options": "",
            "at": now_ms / 1000,
        }))
        .await
        .unwrap();

        let bot_cards = approval_cards_now(&hub).await;
        assert_eq!(bot_cards.len(), 1);
        assert_eq!(bot_cards[0].label_key, "approval.bot.action.unattended");
        assert!(bot_cards[0]
            .args
            .iter()
            .any(|a| a.k == "bot" && a.v == "Release Bot"));

        let until_ms = now_ms + 7 * 86_400_000;
        let _ = apply_approval(
            &hub,
            ask_id_2,
            ApprovalScopeKind::UntilTime,
            Some(until_ms),
            false,
            "Maya Chen",
            now_ms,
        )
        .await
        .unwrap();
        assert!(has_active_timebox_grant(
            &hub.cfg.home,
            bot_thread,
            None,
            "kicad_edit",
            now_ms + 3_600_000
        ));
        assert!(!has_active_timebox_grant(
            &hub.cfg.home,
            bot_thread,
            None,
            "kicad_edit",
            until_ms + 1
        ));
        assert!(!has_active_timebox_grant(
            &hub.cfg.home,
            bot_thread,
            None,
            "Bash",
            now_ms + 3_600_000
        ));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_hub_far_route_records_succeeded_and_drop_mid_run_outcome_unknown() {
        use crate::agents::{far::FarServe, Agents};
        use crate::net::{
            farstore::FarStore,
            farsync::FarSync,
            peering::tests::{know, link_by_code, node_extra},
            peerws,
        };
        use std::time::Duration;

        let a = node_extra("far-task-a", false, false, None).await;
        let b = node_extra("far-task-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link_id = link_by_code(&b, &a).await;

        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        a.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sa.clone(), false)));
        b.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sb.clone(), false)));
        peerws::start(&a.hub, sa.clone());
        peerws::start(&b.hub, sb.clone());

        let ag_a = Agents::start(a.hub.clone()).await.unwrap();
        let ag_b = Agents::start(b.hub.clone()).await.unwrap();
        b.hub.set_far_mcp(Arc::new(FarServe(Arc::downgrade(&ag_b))));

        let lb = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_b = lb.local_addr().unwrap().port();
        let url_b = format!("http://127.0.0.1:{port_b}");
        let hb_srv = b.hub.clone();
        let srv = tokio::spawn(async move {
            let mut conns = tokio::task::JoinSet::new();
            loop {
                let Ok((s, _)) = lb.accept().await else { break };
                let h = hb_srv.clone();
                conns.spawn(async move {
                    let _ = crate::wire::serve(h, s).await;
                });
            }
        });

        let conn = tokio::spawn(peerws::connect_outbound(
            a.hub.clone(),
            sa,
            link_id.clone(),
            url_b,
        ));
        for _ in 0..50 {
            if peerws::connected(&a.home, &link_id) && peerws::connected(&b.home, &link_id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert!(peerws::connected(&a.home, &link_id));

        let thread = "t-bub-home";
        let bot = BotId::new(thread);

        // 1. Live far_route read-only calls (3x thread_list on peer B) succeed but stay hidden
        // from visible task rows (`bot_tasks_now` returns 0 rows, never burying real jobs).
        for _ in 0..3 {
            let res = ag_a
                .far_route(thread, "thread_list", &json!({"machine": &link_id}))
                .await
                .unwrap();
            assert!(res.0, "expected far_route thread_list to succeed: {:?}", res.1);
        }
        assert!(
            bot_tasks_now(&a.hub, &bot).is_empty(),
            "read-only thread_list calls must not clutter visible task rows"
        );

        // 2. Drop B mid-run cleanly (abort server + outbound WS and drop the test WS handle so
        // far_route observes the peer drop immediately instead of waiting 20s in peerws REQ_TIMEOUT),
        // then issue a side-effecting far_route call -> 1 visible row in OutcomeUnknown.
        srv.abort();
        conn.abort();
        peerws::disconnect_for_test(&a.home, &link_id);
        peerws::disconnect_for_test(&b.home, &link_id);
        let res_drop = ag_a
            .far_route(
                thread,
                "thread_send",
                &json!({"threadId": format!("{link_id}~t-remote"), "text": "run drc"}),
            )
            .await
            .unwrap();
        assert!(!res_drop.0);

        let rows2 = bot_tasks_now(&a.hub, &bot);
        assert_eq!(rows2.len(), 1);
        assert_eq!(rows2[0].label_key, "task.state.outcome.unknown");
        assert_eq!(rows2[0].title_key, "task.title.thread.send");
        assert!(rows2[0].machine.as_ref().map(|m| m.mid.as_str()) == Some(link_id.as_str()));
        assert_eq!(rows2[0].allowed_actions.len(), 1);
        assert_eq!(rows2[0].allowed_actions[0].id, "check_result");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn rpc_dispatch_registers_all_six_methods_and_grants_revoke_roundtrip() {
        use crate::agents::Agents;
        use crate::api::Caller;
        use crate::net::peering::tests::node_extra;

        let n = node_extra("rpc-bot-tasks", false, false, None).await;
        let hub = n.hub.clone();
        // Agents::start registers all 6 RPCs automatically at hub startup (no manual install_rpcs call).
        let _ag = Agents::start(hub.clone()).await.unwrap();

        let call_rpc = |method: &'static str, params: Value| {
            let hub = hub.clone();
            async move {
                let h = hub
                    .rpc_for(method)
                    .unwrap_or_else(|| panic!("RPC {method} not registered on startup"));
                let out = h
                    .call(&hub, &Caller { gen: String::new(), client: 1 }, &json!(1), method, &params)
                    .await;
                out.into_iter().next().unwrap()
            }
        };

        // All 6 methods are registered on hub startup.
        for m in BOT_TASK_RPC_METHODS {
            assert!(hub.rpc_for(m).is_some(), "missing startup RPC {m}");
        }

        let now_s = crate::hub::now_ms() / 1000;
        hub.commit(&json!({
            "$": "ProjectCreated",
            "id": "proj-rpc",
            "title": "acme/psu",
            "root": "/tmp/acme-psu",
            "at": now_s,
        }))
        .await
        .unwrap();
        hub.commit(&json!({
            "$": "ThreadCreated",
            "id": "t-rpc-1",
            "project": "proj-rpc",
            "title": "Fix DRC",
            "at": now_s,
        }))
        .await
        .unwrap();
        hub.commit(&json!({
            "$": "AskOpened",
            "id": "q-rpc-1",
            "thread": "t-rpc-1",
            "kind": "approval",
            "tool": "Bash",
            "detail": "kicad-cli",
            "options": "",
            "at": now_s,
        }))
        .await
        .unwrap();

        // 1. approval.cards.get -> finds the pending ask
        let r_cards = call_rpc("approval.cards.get", json!({})).await;
        assert_eq!(r_cards["ok"], true);
        assert_eq!(r_cards["result"]["cards"].as_array().unwrap().len(), 1);

        // 2. approval.cards.act (this_project) -> grants and persists
        let r_act = call_rpc(
            "approval.cards.act",
            json!({"id": "q-rpc-1", "scope": "this_project", "approver": "Maya Chen"}),
        )
        .await;
        assert_eq!(r_act["ok"], true);
        assert_eq!(r_act["result"]["stale"], false);

        // 3. approval.grants.get -> lists the active grant
        let r_grants = call_rpc("approval.grants.get", json!({})).await;
        assert_eq!(r_grants["ok"], true);
        let grants = r_grants["result"]["grants"].as_array().unwrap();
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0]["status"], "active");
        assert_eq!(grants[0]["tool"], "Bash");
        assert_eq!(grants[0]["project_name"], "acme/psu");
        let grant_id = grants[0]["id"].as_str().unwrap().to_string();

        // Active grant skips re-prompting on another thread in the same project
        assert!(has_active_timebox_grant(
            &hub.cfg.home,
            "t-rpc-2",
            Some("proj-rpc"),
            "Bash",
            crate::hub::now_ms()
        ));

        // 4. approval.grants.revoke -> revokes the grant; next identical request asks again!
        let r_rev = call_rpc("approval.grants.revoke", json!({"id": grant_id})).await;
        assert_eq!(r_rev["ok"], true);
        assert_eq!(r_rev["result"]["revoked"], true);
        assert_eq!(r_rev["result"]["grants"][0]["status"], "revoked");
        assert!(!has_active_timebox_grant(
            &hub.cfg.home,
            "t-rpc-2",
            Some("proj-rpc"),
            "Bash",
            crate::hub::now_ms()
        ));

        // 5. bot.tasks.get via RPC dispatch returns empty list cleanly
        let r_tasks = call_rpc("bot.tasks.get", json!({"bot_id": "t-rpc-1"})).await;
        assert_eq!(r_tasks["ok"], true);
        assert!(r_tasks["result"]["tasks"].as_array().unwrap().is_empty());
    }

    /// Regression: repeated `approval_cards_now` calls on a large log must stay O(1)
    /// and never do O(N) per-line `store.get(0..N)` full-log rescans.
    #[tokio::test(flavor = "multi_thread")]
    async fn approval_cards_now_stays_bounded_without_full_log_rescan() {
        let home = crate::plat::tmp::dir("approval-cards-bounded");
        let mut seed = String::new();
        seed.push_str("{\"$\":\"BotSet\",\"id\":\"b1\",\"name\":\"Bub\",\"thread\":\"t-bot\",\"at\":1}\n");
        for i in 0..8_000 {
            seed.push_str(&format!(
                "{{\"$\":\"SettingSet\",\"key\":\"pad.{}\",\"value\":\"v-{i}\",\"at\":2}}\n",
                i % 32
            ));
        }
        seed.push_str("{\"$\":\"AskOpened\",\"id\":\"q-big-1\",\"thread\":\"t-bot\",\"kind\":\"approval\",\"tool\":\"Bash\",\"detail\":\"ls\",\"options\":\"\",\"at\":1700000000}\n");
        std::fs::write(home.join("events.jsonl"), seed).unwrap();

        let hub = Hub::start(
            crate::hub::Cfg {
                home: home.to_path_buf(),
                version: "0.18.0".into(),
                commit: "c".into(),
                listen: "x".into(),
                os: "linux".into(),
                arch: "x64".into(),
            },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        )
        .await
        .unwrap();

        let first = approval_cards_now(&hub).await;
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].approval_id, "q-big-1");
        assert!(first[0].args.iter().any(|a| a.k == "bot" && a.v == "Bub"));

        let t0 = std::time::Instant::now();
        for _ in 0..100 {
            let cards = approval_cards_now(&hub).await;
            assert_eq!(cards.len(), 1);
        }
        assert!(
            t0.elapsed() < std::time::Duration::from_secs(1),
            "100 approval_cards_now calls took {:?}",
            t0.elapsed()
        );
    }
}
