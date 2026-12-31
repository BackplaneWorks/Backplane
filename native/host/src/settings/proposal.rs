//! Settings propose / approve: an agent proposes one setting or several from a closed allowlist (`SPECS`: appearance, notifications
//! and quiet hours, default model, CAD viewer, KiCad Code Mode, attachments, update channel, provider fallback; never a credential, account, path or port); the
//! person reviews each as current → proposed with its reason and accepts all, some or none. Labels and pages are Settings' own words (a test keeps them so). The tool never applies anything. The proposal is
//! stored in an ask (tool `settings_proposal`) with the value of each setting it was made against. A write to a proposed setting makes the proposal stale.
//!
//! The ask's options are `{v:2, reason, items:[{key, old, new, reason}]}`; a 0.16 `{old_on, old_chain, new_on, new_chain, expires}`
//! record reads as the two fallback items. Answers: `accept` (every item), `accept:<key>,<key>` (those), `decline`.
use super::fallback;
use crate::agents::mcp::kicad_code;
use crate::hub::Hub;
use serde_json::{json, Value};
use std::sync::Arc;

pub const TOOL: &str = "settings_proposal";
/// The most settings one proposal names.
pub const MAX_ITEMS: usize = 24;
/// A reason is a sentence or two, never a document.
pub const MAX_REASON: usize = 400;

/// What a check may consult: the installed models (`{provider: [model]}`) and the value the proposal leaves another key at.
pub struct Ctx<'a> { pub caps: &'a Value, pub provider: &'a str }

/// A setting an agent may propose: its key, what the person reads, the value an unset key behaves as, and the values it may take.
pub struct Spec { pub key: &'static str, pub label: &'static str, pub page: &'static str, pub default: &'static str, pub check: fn(&str, &Ctx) -> bool }

fn on_off(v: &str, _: &Ctx) -> bool { v == "on" || v == "off" }
fn sound_vol(v: &str, _: &Ctx) -> bool { !v.is_empty() && crate::push::sound_volume_ok(v) }
fn theme(v: &str, _: &Ctx) -> bool { v == "dark" || v == "light" }
fn quiet(v: &str, _: &Ctx) -> bool { v == "off" || crate::push::window(v).is_some() }
fn mech(v: &str, _: &Ctx) -> bool { v == "solidcraft" || v == "backplane" }
fn eda_backend(v: &str, _: &Ctx) -> bool { matches!(v, "auto" | "kicad" | "tscircuit") }
fn kicad_engine(v: &str, _: &Ctx) -> bool { matches!(v, "auto" | "blood" | "legacy") }
fn files_mb(v: &str, _: &Ctx) -> bool { v.len() <= 4 && v.parse::<u64>().is_ok_and(|n| (1..=4000).contains(&n)) && !v.starts_with('0') }
fn channel(v: &str, _: &Ctx) -> bool { matches!(v, "stable" | "beta" | "nightly") }
pub const PROVIDERS: [&str; 9] = ["claude", "codex", "antigravity", "grok", "muse", "opencode", "pi", "omp", "deepseek"];
fn provider(v: &str, _: &Ctx) -> bool { PROVIDERS.contains(&v) }
fn model(v: &str, c: &Ctx) -> bool {
    !v.is_empty() && v.len() <= 120 && v.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '/' | ':' | '[' | ']'))
        && (v == "default" || super::models::model_compatible(c.provider, v, Some(&super::models::info_value())))
}
fn chain(v: &str, c: &Ctx) -> bool { chain_valid(v, c.caps) && !v.is_empty() }

/// The allowlist. A key not here cannot be proposed; nothing here is a secret, an account, a folder or a port.
pub const SPECS: &[Spec] = &[
    Spec { key: "ui.theme", label: "Hub default theme", page: "General", default: "dark", check: theme },
    Spec { key: "notify.needs", label: "Needs me", page: "Notifications", default: "on", check: on_off },
    Spec { key: "notify.settled", label: "Settled", page: "Notifications", default: "on", check: on_off },
    Spec { key: "notify.reminders", label: "Reminders", page: "Notifications", default: "on", check: on_off },
    Spec { key: "notify.all", label: "Everything", page: "Notifications", default: "off", check: on_off },
    Spec { key: "notify.sound", label: "Notification sounds", page: "Notifications", default: "on", check: on_off },
    Spec { key: "notify.sound.volume", label: "Notification volume", page: "Notifications", default: "100", check: sound_vol },
    Spec { key: "notify.quiet", label: "Quiet hours", page: "Notifications", default: "off", check: quiet },
    Spec { key: "notify.quiet.urgent", label: "Urgent asks come through", page: "Notifications", default: "on", check: on_off },
    Spec { key: "agent.provider", label: "Provider", page: "Agents", default: "claude", check: provider },
    Spec { key: "agent.model", label: "Model", page: "Agents", default: "default", check: model },
    Spec { key: "agent.thinking", label: "Show thinking", page: "Agents", default: "off", check: on_off },
    Spec { key: "agent.suggest", label: "Suggest the next prompt", page: "Agents", default: "on", check: on_off },
    Spec { key: "eda.backend", label: "EDA backend", page: "Editors", default: "auto", check: eda_backend },
    Spec { key: "kicad.engine", label: "KiCad version", page: "Labs", default: "auto", check: kicad_engine },
    Spec { key: "viewer.mech", label: "Mech tab", page: "Editors", default: "solidcraft", check: mech },
    Spec { key: kicad_code::SETTING, label: "KiCad Code Mode", page: "Labs", default: "off", check: |v, _| kicad_code::SETTING_VALUES.contains(&v) },
    Spec { key: "files.max.mb", label: "Largest attachment (MB)", page: "General", default: "512", check: files_mb },
    Spec { key: "update.channel", label: "Update channel", page: "About", default: "stable", check: channel },
    Spec { key: "update.silent.app", label: "Backplane silent auto-update", page: "About", default: "on", check: on_off },
    Spec { key: "update.silent.providers", label: "Providers silent auto-update", page: "About", default: "off", check: on_off },
    Spec { key: "update.silent.peers", label: "Include paired machines", page: "About", default: "on", check: on_off },
    // the switch and the order are one row in Settings (its On/Off), the order the rows under it
    Spec { key: "fallback.on", label: "Failover order", page: "Accounts", default: "on", check: on_off },
    Spec { key: "fallback.chain", label: "Failover order", page: "Accounts", default: fallback::DEFAULT_CHAIN, check: chain },
    Spec { key: "limits.budgets", label: "Budgets and limits", page: "Accounts", default: "on", check: on_off },
];
pub fn spec(key: &str) -> Option<&'static Spec> { SPECS.iter().find(|s| s.key == key) }

/// The value a setting behaves as: its stored value, else its default (`fallback.on` is on unless "off").
pub fn effective_of(key: &str, stored: Option<&str>) -> String {
    let Some(s) = spec(key) else { return String::new() };
    if key == "fallback.on" { return if fallback::chain_on(stored) { "on" } else { "off" }.into() }
    if key == "limits.budgets" { return if crate::agents::budget::enabled(stored.unwrap_or("")) { "on" } else { "off" }.into() }
    match stored { Some(v) if !v.is_empty() => v.to_string(), _ => s.default.to_string() }
}

/// A value as the person reads it.
pub fn shown(key: &str, v: &str) -> String {
    match (key, v) {
        (_, "") => String::new(),
        (_, "on") => "On".into(), (_, "off") => "Off".into(),
        ("ui.theme", "dark") => "Dark".into(), ("ui.theme", "light") => "Light".into(),
        ("agent.provider", p) => fallback::provider_name(p),
        ("agent.model", "default") => "Provider default".into(),
        ("eda.backend", "auto") => "Either (auto)".into(), ("eda.backend", "kicad") => "KiCad".into(), ("eda.backend", "tscircuit") => "tscircuit".into(),
        ("kicad.engine", "auto") => "Automatic (Backplane-eCAD when installed)".into(), ("kicad.engine", "blood") => "Backplane-eCAD (Experimental)".into(), ("kicad.engine", "legacy") => "Regular KiCad".into(),
        ("viewer.mech", "solidcraft") => "SolidCraft".into(), ("viewer.mech", "backplane") => "Backplane's viewer".into(),
        ("files.max.mb", n) => format!("{n} MB"),
        ("notify.sound.volume", n) => format!("{n}%"),
        ("update.channel", c) => { let mut s = c.to_string(); if let Some(f) = s.get_mut(0..1) { f.make_ascii_uppercase() } s }
        ("notify.quiet", w) => w.replacen('-', "–", 1),
        ("fallback.chain", c) => c.split(',').collect::<Vec<_>>().join(" → "),
        (_, v) => v.to_string(),
    }
}

fn chain_valid(chain: &str, caps: &Value) -> bool { let t = fallback::parse(chain); chain.chars().count() <= 2000 && t.len() <= 16 && fallback::valid(&t, caps) }
fn clean_reason(r: &str) -> String { r.chars().filter(|c| !c.is_control() || *c == '\n').take(MAX_REASON).collect::<String>().trim().to_string() }

#[derive(Clone, Debug, PartialEq)]
pub struct Item { pub key: String, pub old: String, pub new: String, pub reason: String }
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal { pub reason: String, pub items: Vec<Item> }

impl Proposal {
    /// Every item names an allowlisted key once, changes it, and proposes a value it may take (a default model is checked against the
    /// provider the proposal leaves; fallback on needs an order).
    /// `provider_now`: the default provider today (what a proposed default model must belong to unless the proposal changes it too).
    pub fn valid(&self, caps: &Value, provider_now: &str) -> bool {
        if self.items.is_empty() || self.items.len() > MAX_ITEMS { return false }
        let after = |k: &str, now: &str| self.items.iter().find(|i| i.key == k).map_or(now.to_string(), |i| i.new.clone());
        let prov = after("agent.provider", provider_now);
        let ctx = Ctx { caps, provider: if prov.is_empty() { "claude" } else { &prov } };
        for (n, i) in self.items.iter().enumerate() {
            let Some(s) = spec(&i.key) else { return false };
            if self.items[..n].iter().any(|j| j.key == i.key) || i.old == i.new || !(s.check)(&i.new, &ctx) { return false }
        }
        if let Some(on) = self.items.iter().find(|i| i.key == "fallback.on") { if on.new == "on" && after("fallback.chain", "x").is_empty() { return false } }
        true
    }
    /// Still current for `keys`: each of those settings is as it was (`now_of`: a key's effective value now).
    pub fn current_for(&self, keys: &[&str], now_of: &dyn Fn(&str) -> String) -> bool {
        self.items.iter().filter(|i| keys.contains(&i.key.as_str())).all(|i| now_of(&i.key) == i.old)
    }
    pub fn keys(&self) -> Vec<&str> { self.items.iter().map(|i| i.key.as_str()).collect() }
    /// The stored record (no free-form field except the reasons, bounded and stripped of control characters).
    pub fn json(&self) -> Value {
        json!({"v": 2, "reason": self.reason, "items": self.items.iter().map(|i| json!({"key": i.key, "old": i.old, "new": i.new, "reason": i.reason})).collect::<Vec<_>>()})
    }
    pub fn from(o: &Value) -> Proposal {
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        if o["v"] == 2 {
            let items = o["items"].as_array().into_iter().flatten().take(MAX_ITEMS).map(|i| Item { key: s(i, "key"), old: s(i, "old"), new: s(i, "new"), reason: s(i, "reason") }).collect();
            return Proposal { reason: s(o, "reason"), items };
        }
        // a 0.16 fallback record: its changed settings, as items
        let mut items = vec![];
        if s(o, "old_on") != s(o, "new_on") { items.push(Item { key: "fallback.on".into(), old: s(o, "old_on"), new: s(o, "new_on"), reason: String::new() }) }
        if s(o, "old_chain") != s(o, "new_chain") { items.push(Item { key: "fallback.chain".into(), old: s(o, "old_chain"), new: s(o, "new_chain"), reason: String::new() }) }
        Proposal { reason: String::new(), items }
    }
    /// What the person reads where there is no dialog (the phones, the plain card).
    pub fn detail(&self) -> String {
        let mut out = vec![if self.items.len() == 1 { "Suggested setting".to_string() } else { format!("Suggested settings ({})", self.items.len()) }];
        if !self.reason.is_empty() { out.push(self.reason.clone()) }
        for i in &self.items {
            let label = spec(&i.key).map_or(i.key.as_str(), |s| s.label);
            let old = shown(&i.key, &i.old); let old = if old.is_empty() { "not set".to_string() } else { old };
            out.push(format!("{label}: {old} → {}{}", shown(&i.key, &i.new), if i.reason.is_empty() { String::new() } else { format!(" ({})", i.reason) }));
        }
        out.push("Nothing is applied until you accept. You can accept some and leave the rest.".into());
        out.join("\n")
    }
    /// The card's `proposal` (the clients' contract, gpui screens/proposal_card.rs): every text as the person reads it. `now_of`: each key's
    /// effective value now; `stale` once any of them moved.
    pub fn card(&self, from: &str, now_of: &dyn Fn(&str) -> String) -> Value {
        let stale = self.items.iter().any(|i| now_of(&i.key) != i.old);
        json!({"reason": self.reason, "from": from, "stale": stale, "items": self.items.iter().map(|i| {
            let s = spec(&i.key);
            json!({"key": i.key, "label": s.map_or(i.key.as_str(), |s| s.label), "page": s.map_or("", |s| s.page), "current": shown(&i.key, &i.old), "proposed": shown(&i.key, &i.new), "reason": i.reason})
        }).collect::<Vec<_>>()})
    }
}

/// An ask's options as its proposal's card; None when they are not a proposal.
pub fn card_of(options: &str, from: &str, stored: &dyn Fn(&str) -> Option<String>) -> Option<Value> {
    let o: Value = serde_json::from_str(options).ok()?;
    let p = Proposal::from(&o);
    if p.items.is_empty() { return None }
    Some(p.card(from, &|k| effective_of(k, stored(k).as_deref())))
}

/// Every proposable key's effective value now.
async fn now_values(hub: &Arc<Hub>) -> Vec<(String, String)> {
    let mut v = vec![];
    for s in SPECS { v.push((s.key.to_string(), effective_of(s.key, hub.setting(s.key).await.as_deref()))) }
    v
}
fn lookup(v: &[(String, String)]) -> impl Fn(&str) -> String + '_ { move |k: &str| v.iter().find(|(x, _)| x == k).map(|(_, y)| y.clone()).unwrap_or_default() }

/// settings_inspect: the settings an agent may propose, each with its value now, what it may be set to, and the installed models. Never credentials.
pub async fn tool_inspect(hub: &Arc<Hub>, models: &Value) -> (bool, Value) {
    let now = now_values(hub).await; let get = lookup(&now);
    let allowed = |k: &str| -> Value { match k {
        kicad_code::SETTING => json!(kicad_code::SETTING_VALUES),
        "ui.theme" => json!(["dark", "light"]), "eda.backend" => json!(["auto", "kicad", "tscircuit"]), "kicad.engine" => json!(["auto", "blood", "legacy"]), "viewer.mech" => json!(["solidcraft", "backplane"]),
        "update.channel" => json!(["stable", "beta", "nightly"]), "agent.provider" => json!(PROVIDERS),
        "notify.quiet" => json!("off, or HH:MM-HH:MM (24 hours)"), "files.max.mb" => json!("1..4000"),
        "agent.model" => json!("default, or a model of the default provider (see models)"), "fallback.chain" => json!("comma-separated installed provider/model, at most 16"),
        _ => json!(["on", "off"]) } };
    let settings: Vec<Value> = SPECS.iter().map(|s| json!({"key": s.key, "label": s.label, "page": s.page, "value": get(s.key), "allowed": allowed(s.key)})).collect();
    (true, json!({"scope": "this hub", "settings": settings, "models": models, "on": get("fallback.on"), "chain": get("fallback.chain")}))
}

/// The items an agent asked for: `items: [{key, value, reason}]`, or the 0.16 form `{on, chain}` (its changed settings).
pub fn requested(a: &Value, now_of: &dyn Fn(&str) -> String) -> Result<Vec<Item>, String> {
    let g = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let raw: Vec<(String, String, String)> = if let Some(items) = a.get("items").and_then(Value::as_array) {
        if items.len() > MAX_ITEMS { return Err(format!("At most {MAX_ITEMS} settings in one proposal.")) }
        items.iter().map(|i| (g(i, "key").unwrap_or_default(), g(i, "value").unwrap_or_default(), clean_reason(&g(i, "reason").unwrap_or_default()))).collect()
    } else if a.get("on").is_some() || a.get("chain").is_some() {
        let mut v = vec![];
        if let Some(on) = g(a, "on") { v.push(("fallback.on".to_string(), on, String::new())) }
        if let Some(c) = g(a, "chain") { if c != now_of("fallback.chain") { v.push(("fallback.chain".to_string(), c, String::new())) } }
        v
    } else { return Err("Name the settings: items: [{key, value, reason}].".into()) };
    let mut out = vec![];
    for (key, value, reason) in raw {
        if spec(&key).is_none() { return Err(format!("{key:?} cannot be proposed; settings_inspect lists the settings that can.")) }
        let old = now_of(&key);
        if old == value { continue } // already so: not part of the proposal
        out.push(Item { key, old, new: value, reason });
    }
    if out.is_empty() { return Err("Every named setting already has that value; nothing to propose.".into()) }
    Ok(out)
}

/// settings_propose: opens the ask (never applies) and counts it as pending on the thread. `ask_id` is the hub's id for it.
pub async fn tool_propose(ag: &Arc<crate::agents::Agents>, thread: &str, models: &Value, a: &Value, now: u64, ask_id: &str) -> (bool, Value) {
    let hub = &ag.hub;
    let vals = now_values(hub).await; let get = lookup(&vals);
    let items = match requested(a, &get) { Ok(i) => i, Err(e) => return (false, json!({"error": format!("{e} No proposal was stored.")})) };
    let p = Proposal { reason: clean_reason(a.get("reason").and_then(Value::as_str).unwrap_or("")), items };
    if !p.valid(models, &get("agent.provider")) { return (false, json!({"error":"A proposed value is not one that setting can take (settings_inspect says which), or the model catalog is unavailable; no proposal was stored."})) }
    let ev = json!({"$":"AskOpened","id":ask_id,"thread":thread,"kind":"approval","tool":TOOL,"detail":p.detail(),"options":p.json().to_string(),"at":now});
    let pend = ag.pending_ev(thread, 1, "", now).await;
    if hub.commit_many(&[ev, pend]).await.is_err() { return (false, json!({"error":"could not store the proposal"})) }
    (true, json!({"id":ask_id,"status":"awaiting person","proposal":p.json()}))
}

/// Pend.fix: PendingChanged for every thread whose asks the batch closes, counting the asks that stay open (so the thread is not
/// counted as blocked once its proposal is answered or made stale).
pub fn pending_after(open_asks: &[(String, String)], batch: &[Value], at: u64) -> Vec<Value> {
    let closed: Vec<&str> = batch.iter().filter(|e| e["$"] == "AskClosed").filter_map(|e| e["id"].as_str()).collect();
    let mut threads: Vec<&str> = vec![];
    for (id, th) in open_asks { if closed.contains(&id.as_str()) && !threads.contains(&th.as_str()) { threads.push(th) } }
    threads.into_iter().map(|th| json!({"$":"PendingChanged","thread":th,"count":open_asks.iter().filter(|(id, t)| t == th && !closed.contains(&id.as_str())).count(),"at":at})).collect()
}
/// The batch with its PendingChanged events (from the agents' world).
pub async fn with_pending(ag: &Arc<crate::agents::Agents>, mut batch: Vec<Value>, at: u64) -> Vec<Value> {
    let open: Vec<(String, String)> = ag.world().await.asks.iter().map(|(i, k)| (i.clone(), k.thread.clone())).collect();
    let p = pending_after(&open, &batch, at); batch.extend(p); batch
}

/// What the person's answer chooses: None for a decline (anything but accept), else the keys (every item for a bare `accept`).
pub fn chosen<'a>(answer: &'a str, p: &'a Proposal) -> Option<Vec<&'a str>> {
    if answer == "accept" { return Some(p.keys()) }
    let list = answer.strip_prefix("accept:")?;
    let mut keys: Vec<&str> = vec![];
    for k in list.split(',').map(str::trim).filter(|k| !k.is_empty()) { if !keys.contains(&k) { keys.push(k) } } // a key named twice is chosen once
    Some(keys)
}
/// Whether `answer` is one a settings proposal takes (the agents' approval check lets `accept:<keys>` through for it).
pub fn answer_ok(answer: &str) -> bool { matches!(answer, "accept" | "session" | "decline" | "deny") || answer.strip_prefix("accept:").is_some_and(|l| !l.is_empty() && l.len() <= 2000) }

/// The person answers a settings proposal (Settings.answer): the events to write and the error to reply with, if any. `now_of`: each key's
/// effective value now. Accepting a key the proposal does not name, or one that moved, applies nothing.
pub fn answer_events(answer: &str, ask: &str, thread: &str, options: &str, now: u64, now_of: &dyn Fn(&str) -> String, caps: &Value) -> (Vec<Value>, Option<String>) {
    let act = |text: &str| json!({"$":"ActivityLogged","thread":thread,"act":format!("settings:{ask}"),"tone":"info","kind":"settings","summary":text,"at":now});
    let closed = |why: &str| json!({"$":"AskClosed","id":ask,"answer":why,"at":now});
    let p = Proposal::from(&serde_json::from_str::<Value>(options).unwrap_or(Value::Null));
    let Some(keys) = chosen(answer, &p) else { return (vec![closed("decline"), act("Settings proposal declined; no change was applied.")], None) };
    let named = p.keys();
    if keys.is_empty() || keys.iter().any(|k| !named.contains(k) || spec(k).is_none()) {
        return (vec![], Some("Accept names only settings of this proposal.".into())) // the ask stays open: the person can still answer it
    }
    if !p.current_for(&keys, now_of) {
        let why = "The settings changed. Request a new proposal.";
        return (vec![closed("stale"), act("The settings changed. No change was applied.")], Some(why.into()))
    }
    // what is chosen must stand on its own: a model without the provider it was proposed with, or failover on without its order, is refused
    let part = Proposal { reason: String::new(), items: p.items.iter().filter(|i| keys.contains(&i.key.as_str())).cloned().collect() };
    if let (Some(m), None) = (part.items.iter().find(|i| i.key == "agent.model"), part.items.iter().find(|i| i.key == "agent.provider")) {
        if let Some(pv) = p.items.iter().find(|i| i.key == "agent.provider") {
            if !(spec("agent.model").unwrap().check)(&m.new, &Ctx { caps, provider: &now_of("agent.provider") }) {
                return (vec![], Some(format!("Model {} needs provider {}; tick both or neither.", shown("agent.model", &m.new), shown("agent.provider", &pv.new))))
            }
        }
    }
    if !part.valid(caps, &now_of("agent.provider")) { return (vec![], Some("These settings only work together; tick all of them or fewer.".into())) }
    let mut ev = vec![closed(if keys.len() == named.len() { "accept".to_string() } else { format!("accept:{}", keys.join(",")) }.as_str())];
    for i in p.items.iter().filter(|i| keys.contains(&i.key.as_str())) { ev.push(json!({"$":"SettingSet","key":i.key,"value":i.new,"at":now})) }
    let left = named.len() - keys.len();
    ev.push(act(&if left == 0 { format!("Suggested settings applied ({}).", keys.len()) } else { format!("Suggested settings applied ({}); {left} left as they were.", keys.len()) }));
    (ev, None)
}

/// The agents' `answer` for an ask whose tool is `settings_proposal`: closes it and applies the chosen settings when still current.
/// `open` is every open settings proposal `(id, options)` (the ask being answered included): what is applied closes the others that name
/// any of those settings "stale" in the same batch. EVERY writer of a proposable setting must call `invalidate` on its batch (setting.set and this).
pub async fn answer_ask(ag: &Arc<crate::agents::Agents>, ask: &str, thread: &str, options: &str, answer: &str, now: u64, open: &[(String, String)]) -> Result<(), String> {
    let hub = &ag.hub;
    let vals = now_values(hub).await;
    let (mut ev, err) = answer_events(answer, ask, thread, options, now, &lookup(&vals), &ag.host.models);
    if ev.is_empty() { return Err(err.unwrap_or_default()) }
    let extra = invalidate(&ev, open, now); ev.extend(extra);
    let mut ev = with_pending(ag, ev, now).await;
    crate::net::settings_sync::stamp_choices(hub, &mut ev);
    hub.commit_many(&ev).await.map_err(|e| format!("{e:#}"))?;
    // an applied shared setting goes to the owner's other machines and the Enterprise backup, as a write in Settings does
    if ev.iter().any(|e| e["$"] == "SettingSet" && e["key"].as_str().is_some_and(crate::net::settings_sync::is_shared)) { crate::net::settings_sync::push_now(hub.clone()) }
    match err { Some(e) => Err(e), None => Ok(()) }
}

/// Proposal.invalidate: any write to a setting an open proposal names, even one that restores a value, closes that proposal in the same batch
/// (an ask already closed in that batch is left alone so its decision is never overwritten). `open`: `(id, options)`.
pub fn invalidate(batch: &[Value], open: &[(String, String)], now: u64) -> Vec<Value> {
    let touched: Vec<&str> = batch.iter().filter(|e| e["$"] == "SettingSet").filter_map(|e| e["key"].as_str()).filter(|k| spec(k).is_some()).collect();
    if touched.is_empty() { return vec![] }
    open.iter().filter(|(id, _)| !batch.iter().any(|e| e["$"] == "AskClosed" && e["id"].as_str() == Some(id.as_str())))
        .filter(|(_, o)| { let p = Proposal::from(&serde_json::from_str::<Value>(o).unwrap_or(Value::Null)); p.items.iter().any(|i| touched.contains(&i.key.as_str())) })
        .map(|(id, _)| json!({"$":"AskClosed","id":id,"answer":"stale","at":now})).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn caps() -> Value { json!({"claude":["opus","sonnet"],"codex":["gpt-6"]}) }
    fn it(k: &str, old: &str, new: &str) -> Item { Item { key: k.into(), old: old.into(), new: new.into(), reason: String::new() } }
    fn prop(items: Vec<Item>) -> Proposal { Proposal { reason: "Late nights".into(), items } }
    fn vals<'a>(kv: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> String + 'a { move |k: &str| kv.iter().find(|(x, _)| *x == k).map(|(_, v)| v.to_string()).unwrap_or_else(|| effective_of(k, None)) }
    fn sets(ev: &[Value]) -> Vec<(&str, &str)> { ev.iter().filter(|e| e["$"] == "SettingSet").map(|e| (e["key"].as_str().unwrap(), e["value"].as_str().unwrap())).collect() }

    #[test] fn only_allowlisted_safe_settings_can_be_proposed() {
        for k in ["secret.openai", "enterprise.url", "account.thread.t1.claude", "kicad.main.t1", "harness.code_run", "labs.other", "home.at", "port", "project.link.p1", "push.apns.key", ""] { assert!(spec(k).is_none(), "{k}") }
        let e = requested(&json!({"items":[{"key":"secret.openai","value":"sk-x"}]}), &vals(&[])).unwrap_err(); assert!(e.contains("cannot be proposed"), "{e}");
        for s in SPECS { let l = s.key.to_ascii_lowercase(); assert!(!["secret", "token", "password", "key", "account", "path", "port"].iter().any(|w| l.contains(w)), "{}", s.key) }
    }
    #[test] fn settings_proposal_decline_no_write() {
        let o = prop(vec![it("ui.theme", "dark", "light")]).json().to_string();
        for a in ["decline", "deny", "session"] { let (ev, err) = answer_events(a, "s1", "t1", &o, 100, &vals(&[]), &caps()); assert!(err.is_none() && sets(&ev).is_empty() && ev[0]["answer"] == "decline") }
    }
    #[test] fn accepting_a_key_the_proposal_does_not_name_applies_nothing_and_keeps_it_open() {
        let o = prop(vec![it("ui.theme", "dark", "light")]).json().to_string();
        for a in ["accept:agent.model", "accept:ui.theme,secret.x", "accept:"] { let (ev, err) = answer_events(a, "s1", "t1", &o, 100, &vals(&[]), &caps()); assert!(ev.is_empty() && err.is_some(), "{a}") }
        assert!(answer_ok("accept:ui.theme,notify.all") && answer_ok("decline") && !answer_ok("accept:") && !answer_ok("maybe"));
    }
    #[test] fn a_stale_acceptance_applies_nothing_and_says_so() {
        let o = prop(vec![it("ui.theme", "dark", "light"), it("notify.all", "off", "on")]).json().to_string();
        let (ev, err) = answer_events("accept", "s1", "t1", &o, 100, &vals(&[("ui.theme", "light")]), &caps());
        assert_eq!(err.as_deref(), Some("The settings changed. Request a new proposal."));
        assert!(sets(&ev).is_empty() && ev[0]["answer"] == "stale");
        // only the chosen settings must be as they were
        let (ev, err) = answer_events("accept:notify.all", "s1", "t1", &o, 100, &vals(&[("ui.theme", "light")]), &caps()); assert!(err.is_none()); assert_eq!(sets(&ev), [("notify.all", "on")]);
    }
}
