//! Pure delivery ladder projection (`delivery_of`) for messages sent to a bot across machines.
//!
//! Models the four user-visible stages with strict separation between:
//! - `QueuedOnDevice`: message has not left this phone/desktop yet (`edit`, `remove`).
//! - `HomeAsleep`: bot's home machine is offline (`wait`, `cancel` — NEVER takeover per §9.7).
//! - `TargetAsleep`: bot's home is awake, but the target execution machine is asleep (`wait`, `cancel`,
//!   and `choose_machine` when an alternate machine exists).
//! - `ReceivedByBot`: bot's home durably received the message (`[]`).
use super::{arg_str, arg_time, FleetArg};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

/// Complete exported list of delivery ladder catalog keys (dot-spelled, zero underscores).
pub const ALL_DELIVERY_LABEL_KEYS: &[&str] = &[
    "delivery.queued.device",
    "delivery.home.asleep",
    "delivery.target.asleep",
    "delivery.received",
    "delivery.action.edit",
    "delivery.action.remove",
    "delivery.action.wait",
    "delivery.action.cancel",
    "delivery.action.choose.machine",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryStage {
    QueuedOnDevice,
    HomeAsleep { home_name: String },
    TargetAsleep { target_name: String, has_alternates: bool },
    ReceivedByBot { received_at_ms: u64 },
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
    let (state, label_key, args, tone, allowed_actions) = match &facts.stage {
        DeliveryStage::QueuedOnDevice => (
            "queued_on_device",
            "delivery.queued.device",
            vec![arg_str("bot", &facts.bot_name)],
            "neutral",
            vec![
                act("edit", "delivery.action.edit"),
                act("remove", "delivery.action.remove"),
            ],
        ),
        DeliveryStage::HomeAsleep { home_name } => (
            "home_asleep",
            "delivery.home.asleep",
            vec![arg_str("bot", &facts.bot_name), arg_str("machine", home_name)],
            "neutral",
            vec![
                act("wait", "delivery.action.wait"),
                act("cancel", "delivery.action.cancel"),
            ],
        ),
        DeliveryStage::TargetAsleep {
            target_name,
            has_alternates,
        } => {
            let mut actions = vec![
                act("wait", "delivery.action.wait"),
                act("cancel", "delivery.action.cancel"),
            ];
            if *has_alternates {
                actions.push(act("choose_machine", "delivery.action.choose.machine"));
            }
            (
                "target_asleep",
                "delivery.target.asleep",
                vec![arg_str("bot", &facts.bot_name), arg_str("machine", target_name)],
                "neutral",
                actions,
            )
        }
        DeliveryStage::ReceivedByBot { received_at_ms } => (
            "received_by_bot",
            "delivery.received",
            vec![
                arg_str("bot", &facts.bot_name),
                arg_time("at", *received_at_ms),
            ],
            "neutral",
            Vec::new(),
        ),
    };

    let rev_src = json!({
        "id": facts.message_id,
        "state": state,
        "label_key": label_key,
        "args": args,
        "allowed_actions": allowed_actions,
    })
    .to_string();
    let revision = hex::encode(&Sha256::digest(rev_src.as_bytes())[..8]);

    DeliveryView {
        message_id: facts.message_id.clone(),
        state: state.to_string(),
        label_key: label_key.to_string(),
        args,
        tone: tone.to_string(),
        allowed_actions,
        revision,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivery_ladder_separates_device_queue_home_asleep_target_asleep_and_received() {
        let q = delivery_of(&DeliveryFacts {
            message_id: "m1".into(),
            bot_name: "Bub".into(),
            stage: DeliveryStage::QueuedOnDevice,
        });
        assert_eq!(q.label_key, "delivery.queued.device");
        let q_ids: Vec<&str> = q.allowed_actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(q_ids, vec!["edit", "remove"]);

        // Home asleep: Wait/Cancel only — NEVER takeover or choose_machine (§9.7).
        let ha = delivery_of(&DeliveryFacts {
            message_id: "m2".into(),
            bot_name: "Bub".into(),
            stage: DeliveryStage::HomeAsleep { home_name: "Cloud VM".into() },
        });
        assert_eq!(ha.label_key, "delivery.home.asleep");
        let ha_ids: Vec<&str> = ha.allowed_actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ha_ids, vec!["wait", "cancel"]);
        assert!(!ha_ids.contains(&"takeover") && !ha_ids.contains(&"choose_machine"));

        // Target asleep with alternates offers choose_machine; without alternates omits dead button.
        let ta_alt = delivery_of(&DeliveryFacts {
            message_id: "m3".into(),
            bot_name: "Bub".into(),
            stage: DeliveryStage::TargetAsleep { target_name: "Lab Mac".into(), has_alternates: true },
        });
        let ta_alt_ids: Vec<&str> = ta_alt.allowed_actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ta_alt_ids, vec!["wait", "cancel", "choose_machine"]);

        let ta_no_alt = delivery_of(&DeliveryFacts {
            message_id: "m4".into(),
            bot_name: "Bub".into(),
            stage: DeliveryStage::TargetAsleep { target_name: "Lab Mac".into(), has_alternates: false },
        });
        let ta_no_ids: Vec<&str> = ta_no_alt.allowed_actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ta_no_ids, vec!["wait", "cancel"]);

        // Received by bot carries typed time arg and zero actions.
        let rec = delivery_of(&DeliveryFacts {
            message_id: "m5".into(),
            bot_name: "Bub".into(),
            stage: DeliveryStage::ReceivedByBot { received_at_ms: 1_700_000_000_000 },
        });
        assert_eq!(rec.label_key, "delivery.received");
        assert!(rec.allowed_actions.is_empty());
        assert_eq!(rec.args[1].as_kind.as_deref(), Some("time"));

        for k in ALL_DELIVERY_LABEL_KEYS {
            assert!(!k.contains('_'), "catalog key must not contain underscore: {k}");
        }
    }
}
