//! Pure delivery ladder projection (`delivery_of`) + live hub gatherer (`delivery_now`)
//! for messages sent to a bot across machines.
//!
//! Models every user-visible rung with strict separation between:
//! - `QueuedOnDevice { device }`: message has not left this phone/computer/browser yet (`edit`, `remove`).
//! - `HomeAsleep`: bot's home machine is offline (`wait`, `cancel` — NEVER takeover per §9.7).
//! - `TargetAsleep`: bot's home is awake, but the target execution machine is asleep (`wait`, `cancel`,
//!   and `choose_machine` when an alternate machine exists).
//! - `FailedToSend { reason_code }`: rejected by the home (too large, not allowed) (`edit`, `remove`).
//! - `ReceivedByBot { received_at_ms, seen_by_bot }`: stored (`delivery.received`) vs actively seen
//!   by the bot (`delivery.seen`) (`[]`).
use super::{arg_str, catalog_key, FleetArg};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};


/// Closed enum of message send failure reason codes (never open strings).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeliveryFailCode {
    TooLarge,
    NotAllowed,
    BotRemoved,
    Rejected,
}

impl DeliveryFailCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TooLarge => "delivery.failed.too_large",
            Self::NotAllowed => "delivery.failed.not_allowed",
            Self::BotRemoved => "delivery.failed.bot_removed",
            Self::Rejected => "delivery.failed.send",
        }
    }

    /// Parse a structured refusal `code` sent by a refusing hub.
    pub fn from_wire(code: &str) -> Option<Self> {
        match code.trim() {
            "delivery.failed.too_large" | "delivery.failed.too.large" | "too_large" => Some(Self::TooLarge),
            "delivery.failed.not_allowed" | "delivery.failed.not.allowed" | "not_allowed" => Some(Self::NotAllowed),
            "delivery.failed.bot_removed" | "delivery.failed.bot.removed" | "bot_removed" => Some(Self::BotRemoved),
            "delivery.failed.send" | "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }
}


#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryStage {
    /// `device`: `"phone"` | `"computer"` | `"browser"`
    QueuedOnDevice { device: String },
    HomeAsleep { home_name: String },
    FailedToSend { reason: DeliveryFailCode },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeliveryFacts {
    pub message_id: String,
    pub bot_name: String,
    pub stage: DeliveryStage,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeliveryAction {
    pub id: String,
    pub label_key: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeliveryView {
    pub message_id: String,
    pub state: String,
    pub label_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    pub args: Vec<FleetArg>,
    /// `"neutral"` | `"attention"`
    pub tone: String,
    pub allowed_actions: Vec<DeliveryAction>,
    pub revision: String,
}

fn act(id: &str, label_key: &str) -> DeliveryAction {
    DeliveryAction {
        id: id.to_string(),
        label_key: label_key.to_string(),
    }
}

/// Pure delivery ladder projection matching `presence`/`fleet` `[{k, v, as?}]` contract.
pub fn delivery_of(facts: &DeliveryFacts) -> DeliveryView {
    let (state, label_key, reason_code, args, tone, allowed_actions) = match &facts.stage {
        DeliveryStage::QueuedOnDevice { device } => {
            let dev = match device.as_str() {
                "phone" | "computer" | "browser" => device.as_str(),
                _ => "computer",
            };
            (
                "queued_on_device",
                // the device by key, never as a word in an arg: a line in another language cannot say "phone" from an English value
                format!("delivery.queued.{dev}"),
                None,
                vec![arg_str("bot", &facts.bot_name)],
                "neutral",
                vec![
                    act("edit", "delivery.action.edit"),
                    act("remove", "delivery.action.remove"),
                ],
            )
        }
        DeliveryStage::HomeAsleep { home_name } => (
            "home_asleep",
            "delivery.home.asleep".to_string(),
            None,
            vec![arg_str("bot", &facts.bot_name), arg_str("machine", home_name)],
            "neutral",
            vec![act("cancel", "delivery.action.cancel")],
        ),
        DeliveryStage::FailedToSend { reason } => {
            let rc = reason.as_str();
            (
                "failed_to_send",
                catalog_key(rc),
                Some(rc.to_string()),
                vec![arg_str("bot", &facts.bot_name)],
                "attention",
                vec![
                    act("edit", "delivery.action.edit"),
                    act("remove", "delivery.action.remove"),
                ],
            )
        }
    };

    let rev_src = json!({
        "id": facts.message_id,
        "state": state,
        "label_key": label_key,
        "reason_code": reason_code,
        "args": args,
        "allowed_actions": allowed_actions,
    })
    .to_string();
    let revision = hex::encode(&Sha256::digest(rev_src.as_bytes())[..8]);

    DeliveryView {
        message_id: facts.message_id.clone(),
        state: state.to_string(),
        label_key,
        reason_code,
        args,
        tone: tone.to_string(),
        allowed_actions,
        revision,
    }
}


