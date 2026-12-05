//! Pure keyed projections for the Second-Machine Prompt and Cloud VM Cost-Before-Creation onboarding card.
//!
//! Zero hub-written sentences, zero legacy brand words, exact `[{k, v, as?}]` contract.
use super::{arg_str, FleetArg};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudVmCostFacts {
    pub plan_id: String,
    pub monthly_cents: u64,
    pub currency: String,
    pub region: String,
    pub vcpu: u32,
    pub memory_gb: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CloudVmCostCardView {
    pub plan_id: String,
    pub label_key: String,
    pub args: Vec<FleetArg>,
    pub monthly_cents: u64,
    pub currency: String,
    pub requires_confirm: bool,
    pub allowed_actions: Vec<PromptAction>,
    pub revision: String,
}

fn format_price(monthly_cents: u64, currency: &str) -> String {
    let dollars = monthly_cents / 100;
    let cents = monthly_cents % 100;
    let sym = match currency.to_ascii_uppercase().as_str() {
        "USD" => "$",
        "EUR" => "€",
        "GBP" => "£",
        "JPY" => "¥",
        _ => "",
    };
    if cents == 0 {
        if sym.is_empty() {
            format!("{dollars} {currency}")
        } else {
            format!("{sym}{dollars}")
        }
    } else if sym.is_empty() {
        format!("{dollars}.{cents:02} {currency}")
    } else {
        format!("{sym}{dollars}.{cents:02}")
    }
}

/// Project the Cloud VM cost-before-creation confirmation card (explicit price shown before any VM is provisioned).
pub fn cloud_vm_cost_card(facts: &CloudVmCostFacts) -> CloudVmCostCardView {
    let price = format_price(facts.monthly_cents, &facts.currency);
    let args = vec![
        arg_str("price", price),
        arg_str("region", &facts.region),
        arg_str("cpu", facts.vcpu.to_string()),
        arg_str("memory", facts.memory_gb.to_string()),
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
        "monthly_cents": facts.monthly_cents,
        "currency": facts.currency,
        "region": facts.region,
        "vcpu": facts.vcpu,
        "memory_gb": facts.memory_gb,
    })
    .to_string();
    let revision = hex::encode(&Sha256::digest(rev_src.as_bytes())[..8]);

    CloudVmCostCardView {
        plan_id: facts.plan_id.clone(),
        label_key: "onboard.cloud.cost.summary".to_string(),
        args,
        monthly_cents: facts.monthly_cents,
        currency: facts.currency.clone(),
        requires_confirm: true,
        allowed_actions,
        revision,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_machine_and_cloud_vm_cost_cards_use_clean_keys_and_require_confirmation() {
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
        assert_eq!(sm.allowed_actions.len(), 2);

        let cost = cloud_vm_cost_card(&CloudVmCostFacts {
            plan_id: "cloud-vm-std".into(),
            monthly_cents: 1900,
            currency: "USD".into(),
            region: "us-east".into(),
            vcpu: 4,
            memory_gb: 8,
        });
        assert_eq!(cost.label_key, "onboard.cloud.cost.summary");
        assert!(cost.requires_confirm);
        assert_eq!(cost.args[0].v, "$19");
        assert_eq!(cost.args[1].v, "us-east");
        assert!(!serde_json::to_string(&cost).unwrap().to_ascii_lowercase().contains("boat"));

        for k in ALL_PROMPT_LABEL_KEYS {
            assert!(!k.contains('_'), "catalog key must not contain underscore: {k}");
        }
    }
}
