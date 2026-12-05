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
use super::{arg_str, arg_time, catalog_key, FleetArg};
use crate::hub::Hub;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::Arc;

/// Complete exported list of delivery ladder catalog keys (dot-spelled, zero underscores).
pub const ALL_DELIVERY_LABEL_KEYS: &[&str] = &[
    "delivery.queued.phone",
    "delivery.queued.computer",
    "delivery.queued.browser",
    "delivery.home.asleep",
    "delivery.target.asleep",
    "delivery.failed.send",
    "delivery.failed.too.large",
    "delivery.failed.not.allowed",
    "delivery.failed.bot.removed",
    "delivery.received",
    "delivery.seen",
    "delivery.action.edit",
    "delivery.action.remove",
    "delivery.action.wait",
    "delivery.action.cancel",
    "delivery.action.choose.machine",
];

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

/// Complete exported list of delivery failure reason codes for i18n catalog parity checks.
pub const ALL_DELIVERY_FAIL_CODES: &[&str] = &[
    DeliveryFailCode::TooLarge.as_str(),
    DeliveryFailCode::NotAllowed.as_str(),
    DeliveryFailCode::BotRemoved.as_str(),
    DeliveryFailCode::Rejected.as_str(),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryStage {
    /// `device`: `"phone"` | `"computer"` | `"browser"`
    QueuedOnDevice { device: String },
    HomeAsleep { home_name: String },
    TargetAsleep { target_name: String, has_alternates: bool },
    FailedToSend { reason: DeliveryFailCode },
    ReceivedByBot { received_at_ms: u64, seen_by_bot: bool },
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
                "delivery.target.asleep".to_string(),
                None,
                vec![arg_str("bot", &facts.bot_name), arg_str("machine", target_name)],
                "neutral",
                actions,
            )
        }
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
        DeliveryStage::ReceivedByBot {
            received_at_ms,
            seen_by_bot,
        } => (
            if *seen_by_bot { "seen_by_bot" } else { "received_by_bot" },
            if *seen_by_bot {
                "delivery.seen".to_string()
            } else {
                "delivery.received".to_string()
            },
            None,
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

/// Gather live delivery state for a message from `hub.mirrors()` (away/connected machines) and
/// queue/delivery metadata.
#[allow(clippy::too_many_arguments)]
pub async fn delivery_now(
    hub: &Arc<Hub>,
    message_id: &str,
    bot_name: &str,
    home_link: Option<&str>,
    target_link: Option<&str>,
    delivered_at_ms: Option<u64>,
    seen_by_bot: bool,
    failed_reason: Option<DeliveryFailCode>,
    device: &str,
) -> DeliveryView {
    let m = hub.mirrors();
    let names = m.names();
    let name_for = |link: &str| {
        names
            .iter()
            .find(|(l, _)| l == link)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| link.to_string())
    };

    let stage = if let Some(reason) = failed_reason {
        DeliveryStage::FailedToSend { reason }
    } else if let Some(at) = delivered_at_ms {
        DeliveryStage::ReceivedByBot {
            received_at_ms: at,
            seen_by_bot,
        }
    } else if let Some(hl) = home_link.filter(|l| m.away_since(l).is_some()) {
        DeliveryStage::HomeAsleep {
            home_name: name_for(hl),
        }
    } else if let Some(tl) = target_link.filter(|l| m.away_since(l).is_some()) {
        let has_alternates = names
            .iter()
            .any(|(l, _)| l != tl && m.away_since(l).is_none());
        DeliveryStage::TargetAsleep {
            target_name: name_for(tl),
            has_alternates,
        }
    } else {
        DeliveryStage::QueuedOnDevice {
            device: device.to_string(),
        }
    };

    delivery_of(&DeliveryFacts {
        message_id: message_id.to_string(),
        bot_name: bot_name.to_string(),
        stage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivery_ladder_separates_device_queue_home_asleep_target_asleep_failed_and_received() {
        let q = delivery_of(&DeliveryFacts {
            message_id: "m1".into(),
            bot_name: "Bub".into(),
            stage: DeliveryStage::QueuedOnDevice { device: "phone".into() },
        });
        assert_eq!(q.label_key, "delivery.queued.phone", "the device is in the key, never an English word in an arg");
        assert_eq!(q.args.len(), 1);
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

        // Failed to send rung offers Edit/Remove with attention tone and closed DeliveryFailCode.
        let failed = delivery_of(&DeliveryFacts {
            message_id: "m5".into(),
            bot_name: "Bub".into(),
            stage: DeliveryStage::FailedToSend { reason: DeliveryFailCode::TooLarge },
        });
        assert_eq!(failed.reason_code.as_deref(), Some("delivery.failed.too_large"));
        assert_eq!(failed.label_key, "delivery.failed.too.large");
        assert_eq!(failed.tone, "attention");
        let f_ids: Vec<&str> = failed.allowed_actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(f_ids, vec!["edit", "remove"]);
        for code in ALL_DELIVERY_FAIL_CODES {
            assert!(ALL_DELIVERY_LABEL_KEYS.contains(&catalog_key(code).as_str()));
        }

        // Received vs seen by bot.
        let rec = delivery_of(&DeliveryFacts {
            message_id: "m6".into(),
            bot_name: "Bub".into(),
            stage: DeliveryStage::ReceivedByBot { received_at_ms: 1_700_000_000_000, seen_by_bot: false },
        });
        assert_eq!(rec.label_key, "delivery.received");
        assert!(rec.allowed_actions.is_empty());
        assert_eq!(rec.args[1].as_kind.as_deref(), Some("time"));

        let seen = delivery_of(&DeliveryFacts {
            message_id: "m7".into(),
            bot_name: "Bub".into(),
            stage: DeliveryStage::ReceivedByBot { received_at_ms: 1_700_000_000_500, seen_by_bot: true },
        });
        assert_eq!(seen.label_key, "delivery.seen");

        for k in ALL_DELIVERY_LABEL_KEYS {
            assert!(!k.contains('_'), "catalog key must not contain underscore: {k}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_hub_delivery_now_transitions_from_home_asleep_to_received() {
        use crate::net::{
            farstore::FarStore,
            farsync::FarSync,
            peering::tests::{know, link_by_code, node_extra},
            peerws,
        };
        use std::time::Duration;

        let a = node_extra("deliv-a", false, false, None).await;
        let b = node_extra("deliv-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link_id = link_by_code(&b, &a).await;

        let lid = link_id.clone();
        a.hub.mirrors().set_names(Arc::new(move || vec![(lid.clone(), "Cloud VM".into())]));
        a.hub.mirrors().set_away(&link_id, true);

        // 1. While home B is away, delivery_now reports delivery.home.asleep (no takeover).
        let v_asleep = delivery_now(&a.hub, "msg-1", "Bub", Some(&link_id), None, None, false, None, "phone").await;
        assert_eq!(v_asleep.label_key, "delivery.home.asleep");
        assert_eq!(v_asleep.args[1].v, "Cloud VM");

        // 2. B comes back online over /far/ws -> away clears automatically -> message delivered -> delivery.received!
        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        peerws::start(&a.hub, sa.clone());
        peerws::start(&b.hub, sb.clone());

        let lb = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_b = lb.local_addr().unwrap().port();
        let url_b = format!("http://127.0.0.1:{port_b}");
        let hb_srv = b.hub.clone();
        let srv = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = lb.accept().await else { break };
                let h = hb_srv.clone();
                tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; });
            }
        });
        let conn = tokio::spawn(peerws::connect_outbound(a.hub.clone(), sa, link_id.clone(), url_b));
        for _ in 0..50 {
            if peerws::connected(&a.home, &link_id) && a.hub.mirrors().away_since(&link_id).is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert!(a.hub.mirrors().away_since(&link_id).is_none(), "reconnected home clears away");

        let v_recv = delivery_now(
            &a.hub,
            "msg-1",
            "Bub",
            Some(&link_id),
            None,
            Some(1_700_000_000_000),
            true,
            None,
            "phone",
        )
        .await;
        assert_eq!(v_recv.label_key, "delivery.seen");
        assert!(v_recv.allowed_actions.is_empty());

        conn.abort();
        srv.abort();
    }
}
