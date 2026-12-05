//! Pure keyed projections + live gatherers for the Second-Machine Prompt and Cloud VM
//! Cost-Before-Creation onboarding card.
//!
//! - Zero hub-written sentences, zero hub-formatted currency symbols (uses `{k, v, as: "money", currency}`),
//!   zero legacy brand words, exact `[{k, v, as?, currency?}]` contract.
//! - Cloud VM cost card reads real pricing from `net::alwayson::sizes` (`DEFAULT_RATE`, `month_dollars`,
//!   `SIZES`), carrying hourly rate, monthly estimate, plan name, and `billed_by` (the hosting provider,
//!   not Backplane).
use super::{arg_money, arg_str, FleetArg};
use crate::hub::Hub;
use crate::net::alwayson::sizes;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::Arc;

/// Complete exported list of prompt/onboarding catalog keys (dot-spelled, zero underscores).
pub const ALL_PROMPT_LABEL_KEYS: &[&str] = &[
    "prompt.second.machine",
    "prompt.second.machine.allow",
    "prompt.second.machine.skip",
    "onboard.cloud.cost.summary",
    "onboard.cloud.cost.confirm",
    "onboard.cloud.cost.cancel",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PromptAction {
    pub id: String,
    pub label_key: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecondMachineFacts {
    pub bot_name: String,
    pub home_name: String,
    pub new_machine_mid: String,
    pub new_machine_name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SecondMachinePromptView {
    pub label_key: String,
    pub args: Vec<FleetArg>,
    pub target_mid: String,
    pub allowed_actions: Vec<PromptAction>,
    pub revision: String,
}

/// Project the second-machine onboarding prompt:
/// e.g. `"Bub already lives on Cloud VM. Allow Bub to run builds and tools on Mac mini?"`
pub fn second_machine_prompt(facts: &SecondMachineFacts) -> SecondMachinePromptView {
    let args = vec![
        arg_str("bot", &facts.bot_name),
        arg_str("home", &facts.home_name),
        arg_str("machine", &facts.new_machine_name),
    ];
    let allowed_actions = vec![
        PromptAction {
            id: "allow_tools".to_string(),
            label_key: "prompt.second.machine.allow".to_string(),
        },
        PromptAction {
            id: "not_now".to_string(),
            label_key: "prompt.second.machine.skip".to_string(),
        },
    ];
    let rev_src = json!({
        "k": "prompt.second.machine",
        "args": args,
        "mid": facts.new_machine_mid,
    })
    .to_string();
    let revision = hex::encode(&Sha256::digest(rev_src.as_bytes())[..8]);

    SecondMachinePromptView {
        label_key: "prompt.second.machine".to_string(),
        args,
        target_mid: facts.new_machine_mid.clone(),
        allowed_actions,
        revision,
    }
}

/// Check `hub`'s paired machines and return a second-machine prompt for the first newly-paired
/// online machine that has not yet been granted or skipped tool access (`bot.tools.<link>` setting).
pub async fn second_machine_prompt_now(
    hub: &Arc<Hub>,
    bot_name: &str,
    home_name: &str,
) -> Option<SecondMachinePromptView> {
    let m = hub.mirrors();
    for (link, name) in m.names() {
        if m.away_since(&link).is_some() {
            continue;
        }
        let decided = hub
            .setting(&format!("bot.tools.{link}"))
            .await
            .is_some_and(|v| !v.is_empty());
        if !decided {
            return Some(second_machine_prompt(&SecondMachineFacts {
                bot_name: bot_name.to_string(),
                home_name: home_name.to_string(),
                new_machine_mid: link,
                new_machine_name: name,
            }));
        }
    }
    None
}

#[derive(Clone, Debug, PartialEq)]
pub struct CloudVmCostFacts {
    pub plan_id: String,
    pub plan_name: String,
    /// Hourly cost in cents (may be fractional, e.g. 1.8 cents = $0.018/hr).
    pub hourly_cents: f64,
    /// Estimated monthly cost in whole cents (rounded).
    pub monthly_estimate_cents: u64,
    pub currency: String,
    /// Hosting provider that bills the person (never Backplane).
    pub billed_by: String,
    pub region: String,
    pub vcpu: u32,
    pub memory_gb: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CloudVmCostCardView {
    pub plan_id: String,
    pub plan_name: String,
    pub label_key: String,
    pub args: Vec<FleetArg>,
    pub hourly_cents: f64,
    pub monthly_estimate_cents: u64,
    pub currency: String,
    pub billed_by: String,
    pub requires_confirm: bool,
    pub allowed_actions: Vec<PromptAction>,
    pub revision: String,
}

/// Project the Cloud VM cost-before-creation confirmation card using typed `as: "money"` args
/// (clients format currency in the person's locale `en`/`es`/`ja`; hub never formats `$`).
pub fn cloud_vm_cost_card(facts: &CloudVmCostFacts) -> CloudVmCostCardView {
    let mem_str = if (facts.memory_gb - facts.memory_gb.round()).abs() < 0.05 {
        format!("{}", facts.memory_gb.round() as u32)
    } else {
        format!("{:.1}", facts.memory_gb)
    };
    let args = vec![
        arg_str("plan", &facts.plan_name),
        arg_money("hourly", json!(facts.hourly_cents), &facts.currency),
        arg_money("monthly", json!(facts.monthly_estimate_cents), &facts.currency),
        arg_str("billed_by", &facts.billed_by),
        arg_str("region", &facts.region),
        arg_str("cpu", facts.vcpu.to_string()),
        arg_str("memory", mem_str),
    ];
    let allowed_actions = vec![
        PromptAction {
            id: "confirm_create".to_string(),
            label_key: "onboard.cloud.cost.confirm".to_string(),
        },
        PromptAction {
            id: "cancel".to_string(),
            label_key: "onboard.cloud.cost.cancel".to_string(),
        },
    ];
    let rev_src = json!({
        "plan_id": facts.plan_id,
        "hourly_cents": facts.hourly_cents,
        "monthly_estimate_cents": facts.monthly_estimate_cents,
        "currency": facts.currency,
        "billed_by": facts.billed_by,
        "region": facts.region,
        "vcpu": facts.vcpu,
        "memory_gb": facts.memory_gb,
    })
    .to_string();
    let revision = hex::encode(&Sha256::digest(rev_src.as_bytes())[..8]);

    CloudVmCostCardView {
        plan_id: facts.plan_id.clone(),
        plan_name: facts.plan_name.clone(),
        label_key: "onboard.cloud.cost.summary".to_string(),
        args,
        hourly_cents: facts.hourly_cents,
        monthly_estimate_cents: facts.monthly_estimate_cents,
        currency: facts.currency.clone(),
        billed_by: facts.billed_by.clone(),
        requires_confirm: true,
        allowed_actions,
        revision,
    }
}

/// Build a Cloud VM cost-before-creation card directly from `net::alwayson::sizes` pricing.
pub fn cloud_vm_cost_card_from_size(
    size_id: &str,
    rate_default: f64,
    currency: &str,
    region: &str,
    billed_by: &str,
) -> Option<CloudVmCostCardView> {
    let sz = sizes::of(size_id)?;
    let rate = if rate_default > 0.0 {
        rate_default
    } else {
        sizes::DEFAULT_RATE
    };
    let hourly_dollars = rate * sz.mult;
    let hourly_cents = (hourly_dollars * 100.0 * 10.0).round() / 10.0;
    let monthly_cents = (sizes::month_dollars(rate, sz.id) * 100.0).round() as u64;
    Some(cloud_vm_cost_card(&CloudVmCostFacts {
        plan_id: sz.id.to_string(),
        plan_name: sz.label.to_string(),
        hourly_cents,
        monthly_estimate_cents: monthly_cents,
        currency: currency.to_string(),
        billed_by: billed_by.to_string(),
        region: region.to_string(),
        vcpu: sz.vcpu,
        memory_gb: sz.ram_gb,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_machine_and_cloud_vm_cost_cards_use_typed_money_args_from_sizes() {
        let sm = second_machine_prompt(&SecondMachineFacts {
            bot_name: "Bub".into(),
            home_name: "Cloud VM".into(),
            new_machine_mid: "m-mac".into(),
            new_machine_name: "Mac mini".into(),
        });
        assert_eq!(sm.label_key, "prompt.second.machine");
        assert_eq!(sm.args[0].v, "Bub");
        assert_eq!(sm.args[1].v, "Cloud VM");
        assert_eq!(sm.args[2].v, "Mac mini");
        assert_eq!(sm.target_mid, "m-mac");

        // Fed directly from net::alwayson::sizes ("small" @ DEFAULT_RATE = $0.018/h, ~$13.14/mo).
        let cost = cloud_vm_cost_card_from_size("small", 0.0, "USD", "us-east", "your hosting provider").unwrap();
        assert_eq!(cost.label_key, "onboard.cloud.cost.summary");
        assert!(cost.requires_confirm);
        assert_eq!(cost.plan_name, "Small");
        let hourly = cost.args.iter().find(|a| a.k == "hourly").unwrap();
        assert_eq!(hourly.as_kind.as_deref(), Some("money"));
        assert_eq!(hourly.currency.as_deref(), Some("USD"));
        assert_eq!(hourly.v, json!(1.8));
        let monthly = cost.args.iter().find(|a| a.k == "monthly").unwrap();
        assert_eq!(monthly.as_kind.as_deref(), Some("money"));
        assert_eq!(monthly.currency.as_deref(), Some("USD"));
        assert_eq!(monthly.v, json!(1314));
        let billed = cost.args.iter().find(|a| a.k == "billed_by").unwrap();
        assert_eq!(billed.v, "your hosting provider");

        let serialized = serde_json::to_string(&cost).unwrap();
        assert!(!serialized.contains('$'), "hub must never pre-format currency symbols");
        assert!(!serialized.to_ascii_lowercase().contains("boat"));

        for k in ALL_PROMPT_LABEL_KEYS {
            assert!(!k.contains('_'), "catalog key must not contain underscore: {k}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn second_machine_prompt_now_triggers_for_newly_paired_machine_and_clears_once_decided() {
        let home = crate::plat::tmp::dir("second-machine-live");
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
        hub.mirrors().set_names(Arc::new(|| vec![("link-mac".into(), "Mac mini".into())]));

        let p = second_machine_prompt_now(&hub, "Bub", "Cloud VM").await.unwrap();
        assert_eq!(p.target_mid, "link-mac");
        assert_eq!(p.args[2].v, "Mac mini");

        // Once the person answers (sets bot.tools.link-mac), the prompt no longer fires.
        hub.commit(&json!({"$":"SettingSet","key":"bot.tools.link-mac","value":"allow","at":1})).await.unwrap();
        assert!(second_machine_prompt_now(&hub, "Bub", "Cloud VM").await.is_none());
    }
}
