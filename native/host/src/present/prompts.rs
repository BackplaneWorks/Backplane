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
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::Arc;

/// Currency of `net::alwayson::sizes::DEFAULT_RATE` (USD/hour).
pub const PRICE_CURRENCY: &str = "USD";

/// Setting key recording that pre-existing paired machines were grandfathered to `allow` on upgrade.
pub const BOT_TOOLS_GATE_KEY: &str = "bot.tools.gate.v1";

/// Complete exported list of prompt/onboarding catalog keys (dot-spelled, zero underscores).
pub const ALL_PROMPT_LABEL_KEYS: &[&str] = &[
    "prompt.second.machine",
    "prompt.second.machine.allow",
    "prompt.second.machine.skip",
    "prompt.second.machine.settings.hint",
    "bot.tools.not.allowed.on.machine",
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
    pub settings_hint_key: String,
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
        settings_hint_key: "prompt.second.machine.settings.hint".to_string(),
        args,
        target_mid: facts.new_machine_mid.clone(),
        allowed_actions,
        revision,
    }
}

/// Grandfather every machine paired before this version so upgrading hubs never suddenly
/// refuse tools on existing pairs. Once `BOT_TOOLS_GATE_KEY` is recorded, newly paired
/// machines start unset and require explicit `allow` via the second-machine prompt.
pub async fn grandfather_existing_pairs(hub: &Arc<Hub>) {
    if hub.setting(BOT_TOOLS_GATE_KEY).await.as_deref() == Some("1") {
        return;
    }
    let peer_own = hub.settings_with_prefix("peer.own.").await;
    let mut mids: Vec<String> = Vec::new();
    for (k, v) in peer_own {
        if let Some(mid) = k.strip_prefix("peer.own.") {
            if !mid.is_empty() && !v.is_empty() {
                mids.push(mid.to_string());
            }
        }
    }
    for (link, _) in hub.mirrors().names() {
        if !mids.contains(&link) {
            mids.push(link);
        }
    }
    let at = crate::hub::now_ms() / 1000;
    let mut batch: Vec<Value> = vec![];
    for mid in mids {
        if mid.is_empty() {
            continue;
        }
        let key = format!("bot.tools.{mid}");
        if hub.setting(&key).await.map_or(true, |v| v.is_empty()) {
            batch.push(json!({"$": "SettingSet", "key": key, "value": "allow", "at": at}));
        }
    }
    batch.push(json!({"$": "SettingSet", "key": BOT_TOOLS_GATE_KEY, "value": "1", "at": at}));
    let _ = hub.commit_many(&batch).await;
}

/// Check whether remote bot/agent tools are allowed on `link`:
/// - `"allow"` -> allowed
/// - `"skip"` -> refused
/// - unset -> refused once `BOT_TOOLS_GATE_KEY` is active (new pair after upgrade);
///   allowed only before migration has run.
pub async fn bot_tools_allowed(hub: &Arc<Hub>, link: &str) -> bool {
    match hub.setting_lean(&format!("bot.tools.{link}")).await.as_deref() {
        Some("allow") => true,
        Some("skip") => false,
        _ => hub.setting_lean(BOT_TOOLS_GATE_KEY).await.as_deref() != Some("1"),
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
            .setting_lean(&format!("bot.tools.{link}"))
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
/// Synchronous `second_machine_prompt_now` using pre-fetched `bot.tools.<link>` settings (zero `state.read` / `model.read` lock acquisitions).
pub(crate) fn second_machine_prompt_with_settings(
    hub: &Hub,
    bot_name: &str,
    home_name: &str,
    bot_tools: &std::collections::HashMap<String, String>,
) -> Option<SecondMachinePromptView> {
    let m = hub.mirrors();
    for (link, name) in m.names() {
        if m.away_since(&link).is_some() {
            continue;
        }
        let decided = bot_tools.get(&link).is_some_and(|v| !v.is_empty());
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

/// Format a `SecondMachinePromptView` into a Needs-you section row (keyed `label_key` + `args`,
/// no hub-written English prose, wired to `prompt.second_machine.act`).
pub fn second_machine_needs_row(prompt: &SecondMachinePromptView) -> Value {
    json!({
        "kind": "second_machine_prompt",
        "id": format!("second-machine-{}", prompt.target_mid),
        "target_mid": prompt.target_mid,
        "label_key": prompt.label_key,
        "settings_hint_key": prompt.settings_hint_key,
        "args": prompt.args,
        "allowed_actions": prompt.allowed_actions,
        "revision": prompt.revision,
    })
}

/// Apply the person's decision (`"allow_tools"` or `"not_now"`) for a newly paired machine
/// by committing `SettingSet` `bot.tools.<mid>` = `"allow"|"skip"`.
pub async fn apply_second_machine_action(
    hub: &Arc<Hub>,
    mid: &str,
    action: &str,
) -> Result<String, String> {
    if mid.is_empty() {
        return Err("mid is required".into());
    }
    let decision = match action {
        "allow_tools" => "allow",
        "not_now" => "skip",
        _ => return Err(format!("unsupported action: {action}")),
    };
    let at = crate::hub::now_ms() / 1000;
    hub.commit(&json!({
        "$": "SettingSet",
        "key": format!("bot.tools.{mid}"),
        "value": decision,
        "at": at,
    }))
    .await
    .map_err(|e| format!("commit second-machine decision: {e}"))?;
    Ok(decision.to_string())
}

struct BotNavFallback {
    seen: usize,
    bots: std::collections::BTreeMap<String, String>,
}

static BOT_NAV_FALLBACK: std::sync::LazyLock<
    std::sync::Mutex<Vec<(std::path::PathBuf, BotNavFallback)>>,
> = std::sync::LazyLock::new(Default::default);

/// Find the hub's primary bot name (uberbot first, else first bot in `bots_nav`).
/// Returns `None` when the hub has no bots (never offer a second-machine prompt for a nonexistent bot).
pub fn primary_bot_name(hub: &Hub) -> Option<String> {
    if let Some(found) = crate::statehost::with_state_of(hub, |st| {
        if let Some(u) = st.bots_nav.get("uber").filter(|b| !b.name.is_empty()) {
            return Some(u.name.clone());
        }
        let uber_id = st.settings.get("uber.bot").map(String::as_str).unwrap_or("");
        if !uber_id.is_empty() {
            if let Some(u) = st.bots_nav.get(uber_id).filter(|b| !b.name.is_empty()) {
                return Some(u.name.clone());
            }
        }
        st.bots_nav
            .values()
            .find(|b| !b.name.is_empty())
            .map(|b| b.name.clone())
    }) {
        return found;
    }
    let path = hub.store.path().to_path_buf();
    let len = hub.store.len();
    let mut cache = BOT_NAV_FALLBACK.lock().unwrap_or_else(|e| e.into_inner());
    let idx = if let Some(i) = cache.iter().position(|(p, _)| *p == path) {
        i
    } else {
        if cache.len() >= 32 {
            cache.remove(0);
        }
        cache.push((
            path,
            BotNavFallback { seen: 0, bots: std::collections::BTreeMap::new() },
        ));
        cache.len() - 1
    };
    let entry = &mut cache[idx].1;
    if entry.seen > len {
        *entry = BotNavFallback { seen: 0, bots: std::collections::BTreeMap::new() };
    }
    while entry.seen < len {
        let to = (entry.seen + 4096).min(len);
        if let Ok(lines) = hub.store.range(entry.seen, to) {
            for line in lines {
                if !(line.contains("\"BotSet\"") || line.contains("\"BotDeleted\"")) {
                    continue;
                }
                let Ok(ev) = serde_json::from_str::<Value>(&line) else { continue };
                match ev.get("$").and_then(Value::as_str).unwrap_or("") {
                    "BotSet" => {
                        let id = ev.get("id").and_then(Value::as_str).unwrap_or("");
                        let name = ev.get("name").and_then(Value::as_str).unwrap_or("");
                        if !id.is_empty() && !name.is_empty() {
                            entry.bots.insert(id.to_string(), name.to_string());
                        }
                    }
                    "BotDeleted" => {
                        if let Some(id) = ev.get("id").and_then(Value::as_str) {
                            entry.bots.remove(id);
                        }
                    }
                    _ => {}
                }
            }
        }
        entry.seen = to;
    }
    if let Some(u) = entry.bots.get("uber").filter(|n| !n.is_empty()) {
        return Some(u.clone());
    }
    entry.bots.values().find(|n| !n.is_empty()).cloned()
}

async fn primary_bot_name_async(hub: &Arc<Hub>) -> Option<String> {
    if let Some(bots) = crate::bots::api::of(hub) {
        let w = bots.world_read().await;
        let uber_id = w.uber_bot();
        if !uber_id.is_empty() {
            if let Some(b) = w.bots.get(&uber_id).filter(|b| !b.deleted && !b.name.is_empty()) {
                return Some(b.name.clone());
            }
        }
        if let Some(b) = w.bots.get("uber").filter(|b| !b.deleted && !b.name.is_empty()) {
            return Some(b.name.clone());
        }
        return w
            .bots
            .values()
            .find(|b| !b.deleted && !b.name.is_empty())
            .map(|b| b.name.clone());
    }
    primary_bot_name(hub)
}

/// Hub RPC handler for the second-machine Needs-you prompt:
/// - `prompt.second_machine.get {bot?, home?}` (read-only) -> `{prompt, needs_row}`
/// - `prompt.second_machine.act {mid, action, bot?, home?}` (mutating) -> `{mid, decision, prompt, needs_row}`
pub struct PromptRpc;
impl crate::api::RpcHandler for PromptRpc {
    fn methods(&self) -> &'static [&'static str] {
        &["prompt.second_machine.get", "prompt.second_machine.act"]
    }

    fn call<'a>(
        &'a self,
        hub: &'a Arc<Hub>,
        _who: &'a crate::api::Caller,
        id: &'a Value,
        method: &'a str,
        p: &'a Value,
    ) -> crate::api::Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let explicit_bot = p["bot"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
            let bot = match explicit_bot {
                Some(b) => Some(b),
                None => primary_bot_name_async(hub).await,
            };
            let here = crate::net::botnet::name().await;
            let home = p["home"].as_str().filter(|s| !s.is_empty()).unwrap_or(&here);
            match method {
                "prompt.second_machine.get" => {
                    let prompt = match bot.as_deref() {
                        Some(b) => second_machine_prompt_now(hub, b, home).await,
                        None => None,
                    };
                    let needs_row = prompt.as_ref().map(second_machine_needs_row);
                    vec![json!({"t":"reply","id":id,"ok":true,"result":{"prompt":prompt,"needs_row":needs_row}})]
                }
                "prompt.second_machine.act" => {
                    let mid = p["mid"].as_str().unwrap_or("");
                    let action = p["action"].as_str().unwrap_or("");
                    match apply_second_machine_action(hub, mid, action).await {
                        Ok(decision) => {
                            let prompt = match bot.as_deref() {
                                Some(b) => second_machine_prompt_now(hub, b, home).await,
                                None => None,
                            };
                            let needs_row = prompt.as_ref().map(second_machine_needs_row);
                            vec![json!({"t":"reply","id":id,"ok":true,"result":{"mid":mid,"decision":decision,"prompt":prompt,"needs_row":needs_row}})]
                        }
                        Err(e) => vec![json!({"t":"reply","id":id,"ok":false,"error":e})],
                    }
                }
                _ => vec![json!({"t":"reply","id":id,"ok":false,"error":"unknown method"})],
            }
        })
    }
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
    /// Real hosting provider name when known; omitted when unknown so the catalog line
    /// supplies the localized phrase (never hub-written English prose).
    pub billed_by: Option<String>,
    /// Real region when known; omitted when unknown (never invented).
    pub region: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billed_by: Option<String>,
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
    let mut args = vec![
        arg_str("plan", &facts.plan_name),
        arg_money("hourly", json!(facts.hourly_cents), &facts.currency),
        arg_money("monthly", json!(facts.monthly_estimate_cents), &facts.currency),
        arg_str("cpu", facts.vcpu.to_string()),
        arg_str("memory", mem_str),
    ];
    let billed_by = facts
        .billed_by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref b) = billed_by {
        args.push(arg_str("billed_by", b));
    }
    let region = facts
        .region
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref r) = region {
        args.push(arg_str("region", r));
    }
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
        "billed_by": billed_by,
        "region": region,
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
        billed_by,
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
    region: Option<&str>,
    billed_by: Option<&str>,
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
    let cur = if currency.trim().is_empty() {
        PRICE_CURRENCY
    } else {
        currency.trim()
    };
    Some(cloud_vm_cost_card(&CloudVmCostFacts {
        plan_id: sz.id.to_string(),
        plan_name: sz.label.to_string(),
        hourly_cents,
        monthly_estimate_cents: monthly_cents,
        currency: cur.to_string(),
        billed_by: billed_by.map(str::to_string),
        region: region.map(str::to_string),
        vcpu: sz.vcpu,
        memory_gb: sz.ram_gb,
    }))
}

