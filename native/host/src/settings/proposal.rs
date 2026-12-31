//! Settings propose / approve: an agent proposes one setting or several of those a person can change in Settings (registry.rs lists them, with
//! Settings' own words for each); the person reads each as current → proposed with its reason and what it does, and accepts all, some or none. The
//! tool never applies anything. Credentials, tokens, accounts and the hub's own state are neither read nor proposed (`registry::blocked`).
//!
//! The proposal is stored in an ask (tool `settings_proposal`) with the value of each setting it was made against: `{v:2, reason, items:[{key, old,
//! new, reason, of?}]}` (`of`: the project, machine, phone or shortcut it is of). A 0.16 `{old_on, old_chain, new_on, new_chain, expires}` record
//! reads as the two fallback items. Answers: `accept` (every item), `accept:<key>,<key>` (those), `decline`.
//!
//! What is accepted is written by the checks and followed by the effects of the same press in Settings (set.rs `prepare` and `applied`; outside.rs for
//! what is kept outside the log). A write to a proposed setting, by anyone, makes the proposal stale in the same batch (`invalidate`, called for
//! every batch by state/policy.rs).
use super::{outside, registry::{self, Ctx, Place}, set};
use crate::hub::Hub;
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashMap}, sync::Arc};

pub const TOOL: &str = "settings_proposal";
/// The most settings one proposal names.
pub const MAX_ITEMS: usize = 24;
/// A reason is a sentence or two, never a document.
pub const MAX_REASON: usize = 400;
const MOVED: &str = "The settings changed. Request a new proposal.";

fn clean_reason(r: &str) -> String { r.chars().filter(|c| !c.is_control() || *c == '\n').take(MAX_REASON).collect::<String>().trim().to_string() }

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Item { pub key: String, pub old: String, pub new: String, pub reason: String, pub of: String }
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal { pub reason: String, pub items: Vec<Item> }

impl Proposal {
    /// Why this cannot be proposed (or applied), None when it can: every item names a setting once, changes it, and proposes a value it takes (a default model
    /// is checked against the provider the proposal leaves; failover on needs an order; forwarding needs Browser access). `now_of`: each key's value today.
    pub fn problem(&self, caps: &Value, now_of: &dyn Fn(&str) -> String) -> Option<String> {
        if self.items.is_empty() || self.items.len() > MAX_ITEMS { return Some(format!("A proposal names 1 to {MAX_ITEMS} settings.")) }
        let after = |k: &str| self.items.iter().find(|i| i.key == k).map_or_else(|| now_of(k), |i| i.new.clone());
        let or_claude = |p: String| if p.is_empty() { "claude".to_string() } else { p };
        let (provider, text_provider) = (or_claude(after("agent.provider")), or_claude(after("text.provider")));
        let ctx = Ctx { caps, provider: &provider, text_provider: &text_provider };
        for (n, i) in self.items.iter().enumerate() {
            let Some(s) = registry::spec(&i.key).filter(|_| !registry::blocked(&i.key)) else { return Some(format!("{:?} cannot be proposed.", i.key)) };
            if self.items[..n].iter().any(|j| j.key == i.key) { return Some(format!("{} is named twice.", i.key)) }
            if i.old == i.new { return Some(format!("{} already has that value.", i.key)) }
            if !registry::takes(&i.key, &i.new, &ctx) { return Some(format!("{} ({}) does not take {:?}. It takes: {}.", i.key, s.label, i.new, registry::allowed(s))) }
        }
        let named = |k: &str, v: &str| self.items.iter().any(|i| i.key == k && i.new == v);
        if named("fallback.on", "on") && after("fallback.chain").is_empty() { return Some("Failover needs an order: propose fallback.chain with it.".into()) }
        if named(registry::FORWARDING, "on") && after(registry::WEB) != "on" { return Some("Forwarding needs Browser access on: propose web.enabled on with it.".into()) }
        None
    }
    /// Still current for `keys`: each of those settings is as it was (`now_of`: a key's value now).
    pub fn current_for(&self, keys: &[&str], now_of: &dyn Fn(&str) -> String) -> bool {
        self.items.iter().filter(|i| keys.contains(&i.key.as_str())).all(|i| now_of(&i.key) == i.old)
    }
    pub fn keys(&self) -> Vec<&str> { self.items.iter().map(|i| i.key.as_str()).collect() }
    /// The stored record (no free-form field except the reasons, bounded and stripped of control characters).
    pub fn json(&self) -> Value {
        json!({"v": 2, "reason": self.reason, "items": self.items.iter().map(|i| {
            let mut o = json!({"key": i.key, "old": i.old, "new": i.new, "reason": i.reason});
            if !i.of.is_empty() { o["of"] = json!(i.of); }
            o
        }).collect::<Vec<_>>()})
    }
    pub fn from(o: &Value) -> Proposal {
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        if o["v"] == 2 {
            let items = o["items"].as_array().into_iter().flatten().take(MAX_ITEMS).map(|i| Item { key: s(i, "key"), old: s(i, "old"), new: s(i, "new"), reason: s(i, "reason"), of: s(i, "of") }).collect();
            return Proposal { reason: s(o, "reason"), items };
        }
        // a 0.16 fallback record: its changed settings, as items
        let mut items = vec![];
        for (key, old, new) in [("fallback.on", "old_on", "new_on"), ("fallback.chain", "old_chain", "new_chain")] {
            if s(o, old) != s(o, new) { items.push(Item { key: key.into(), old: s(o, old), new: s(o, new), ..Default::default() }) }
        }
        Proposal { reason: String::new(), items }
    }
    pub fn of_options(options: &str) -> Proposal { Proposal::from(&serde_json::from_str::<Value>(options).unwrap_or(Value::Null)) }
    /// What the person reads where the card is not drawn (the phones, a notification): each setting with its page, what it becomes and what that does.
    pub fn detail(&self) -> String {
        let mut out = vec![if self.items.len() == 1 { "Suggested setting".to_string() } else { format!("Suggested settings ({})", self.items.len()) }];
        if !self.reason.is_empty() { out.push(self.reason.clone()) }
        for i in &self.items {
            let page = registry::spec(&i.key).map_or("", |s| s.page);
            let old = registry::shown(&i.key, &i.old); let old = if old.is_empty() { "not set".to_string() } else { old };
            let mut line = registry::label(&i.key, &i.of);
            if !page.is_empty() { line += &format!(" ({page})"); }
            line += &format!(": {old} → {}", registry::shown(&i.key, &i.new));
            for more in [registry::effect(&i.key, &i.new), &i.reason] { if !more.is_empty() { line += if line.ends_with('.') { " " } else { ". " }; line += more; } }
            out.push(line);
        }
        out.push(if self.items.len() == 1 { "Nothing is applied until you approve." } else { "Nothing is applied until you approve. Approve applies all of them." }.into());
        out.join("\n")
    }
    /// The card's `proposal` (the clients' contract: gpui screens/proposal_card.rs, web/src/proposal-card.ts): every text as the person reads it. `now_of`: each
    /// key's value now, None where only the hub's other parts know (that is checked when it is accepted); `stale` once any of them moved.
    pub fn card(&self, from: &str, now_of: &dyn Fn(&str) -> Option<String>) -> Value {
        let stale = self.items.iter().any(|i| now_of(&i.key).is_some_and(|n| n != i.old));
        json!({"reason": self.reason, "from": from, "stale": stale, "items": self.items.iter().map(|i| json!({
            "key": i.key, "label": registry::label(&i.key, &i.of), "page": registry::spec(&i.key).map_or("", |s| s.page),
            "current": registry::shown(&i.key, &i.old), "proposed": registry::shown(&i.key, &i.new), "effect": registry::effect(&i.key, &i.new), "reason": i.reason})).collect::<Vec<_>>()})
    }
}

/// An ask's options as its proposal's card; None when they are not a proposal. `now`: `registry::now` over whichever state the caller draws from.
pub fn card_of(options: &str, from: &str, now: &dyn Fn(&str) -> Option<String>) -> Option<Value> {
    let p = Proposal::of_options(options);
    if p.items.is_empty() { return None }
    Some(p.card(from, now))
}

/// The settings of the log that say what `keys` are now, as they stand, and the projects' folders.
pub struct Snapshot { settings: BTreeMap<String, String>, roots: HashMap<String, String>, outside: HashMap<String, String> }
impl Snapshot {
    /// The log's part only (the card, which is drawn often).
    pub async fn log(hub: &Hub, keys: &[&str]) -> Snapshot {
        let roots: HashMap<String, String> = hub.model().await.projects.iter().filter(|(_, p)| !p.removed).map(|(id, p)| (id.clone(), p.root.clone())).collect();
        let reads: Vec<String> = keys.iter().flat_map(|k| registry::reads(k, &|id| roots.get(id).cloned())).collect();
        let settings = hub.settings_batch(&[], &reads.iter().map(String::as_str).collect::<Vec<_>>()).await;
        Snapshot { settings, roots, outside: HashMap::new() }
    }
    pub async fn take(hub: &Arc<Hub>, keys: &[&str]) -> Snapshot {
        let mut s = Snapshot::log(hub, keys).await;
        for k in keys { if registry::spec(k).is_some_and(|s| s.place == Place::Outside) { if let Some(v) = outside::now(hub, k).await { s.outside.insert(k.to_string(), v); } } }
        s
    }
    pub fn now(&self, key: &str) -> Option<String> { self.outside.get(key).cloned().or_else(|| registry::now(key, &|k| self.settings.get(k).cloned(), &|id| self.roots.get(id).cloned())) }
    fn or_empty(&self) -> impl Fn(&str) -> String + '_ { |k: &str| self.now(k).unwrap_or_default() }
}
/// The settings the checks of a proposal read beside its own.
const BESIDE: [&str; 5] = ["agent.provider", "text.provider", "fallback.on", "fallback.chain", registry::WEB];
fn with_beside<'a>(keys: &[&'a str]) -> Vec<&'a str> { let mut v = keys.to_vec(); for k in BESIDE { if !v.contains(&k) { v.push(k) } } v }

/// settings_inspect {find?, project?}: the settings an agent may propose, each with its value now and what it may be set to. `find`: only those whose key, name
/// or page has these words (and the shortcuts that do); `project`: those of that project too. Never a credential, an account or the hub's own state.
pub async fn tool_inspect(hub: &Arc<Hub>, models: &Value, a: &Value) -> (bool, Value) {
    let arg = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or("").trim().to_lowercase();
    let (find, project) = (arg("find"), arg("project"));
    let hit = |words: &[&str]| { let all = words.join(" ").to_lowercase(); find.split_whitespace().all(|w| all.contains(w)) };
    let projects: Vec<(String, String)> = { let mut v: Vec<_> = hub.model().await.projects.iter().filter(|(_, p)| !p.removed).map(|(id, p)| (id.clone(), p.title.clone())).collect(); v.sort_by_key(|p| p.1.to_lowercase()); v };
    let mine = projects.iter().find(|(id, t)| !project.is_empty() && (id.to_lowercase() == project || t.to_lowercase() == project));
    if !project.is_empty() && mine.is_none() { return (false, json!({"error": "There is no such project; settings_inspect without one lists them.", "projects": named(&projects)})) }
    // every setting there is one of, and the ones there is one of per project, machine and phone that were asked for
    let mut keys: Vec<(String, String)> = registry::SPECS.iter().map(|s| (s.key.to_string(), String::new())).collect();
    for f in registry::FAMILIES {
        let key = |id: &str| format!("{}{id}{}", f.head, f.tail);
        match f.of {
            registry::Of::Project => if let Some((id, t)) = mine { keys.push((key(id), t.clone())) },
            registry::Of::Machine => for (id, n) in machines() { keys.push((key(&id), n)) },
            registry::Of::Phone => for d in outside::phones(hub) { if let Some(h) = d["h"].as_str() { keys.push((key(h), d["name"].as_str().unwrap_or(h).to_string())) } },
            registry::Of::Shortcut => {}
        }
    }
    keys.retain(|(k, of)| registry::spec(k).is_some_and(|s| !registry::blocked(k) && hit(&[k, s.label, s.page, of])));
    let names: Vec<&str> = keys.iter().map(|k| k.0.as_str()).collect();
    let snap = Snapshot::take(hub, &with_beside(&names)).await;
    let mut settings: Vec<Value> = keys.iter().filter_map(|(k, of)| {
        let s = registry::spec(k)?;
        Some(json!({"key": k, "label": registry::label(k, of), "page": s.page, "value": registry::told(k, &snap.now(k)?), "allowed": registry::allowed(s)}))
    }).collect();
    // there are over a hundred shortcuts: only those looked for
    if !find.is_empty() {
        for r in outside::shortcuts(hub).await {
            let t = |k: &str| r[k].as_str().unwrap_or("");
            let key = format!("shortcut.{}", t("id"));
            let Some(s) = registry::spec(&key) else { continue };
            if settings.len() < 80 && hit(&["shortcut", t("id"), t("title"), t("scope")]) {
                settings.push(json!({"key": key, "label": registry::label(&key, t("title")), "page": s.page, "value": if t("key").is_empty() { "none" } else { t("key") }, "allowed": registry::allowed(s)}))
            }
        }
    }
    let web = outside::web_status(hub);
    let mut out = json!({"scope": "this hub", "settings": settings, "models": models, "on": snap.or_empty()("fallback.on"), "chain": snap.or_empty()("fallback.chain"),
        "perItem": registry::FAMILIES.iter().filter(|f| hit(&[f.spec.key, f.spec.label, f.spec.page])).map(|f| json!({"key": f.spec.key, "label": f.spec.label, "page": f.spec.page, "allowed": registry::allowed(&f.spec)})).collect::<Vec<_>>()});
    if mine.is_none() { out["projects"] = named(&projects); }
    if hit(&["lan.listen local network", "machines"]) { out["lanAddresses"] = json!(outside::lan_addresses()); }
    // how the Web UI stands: its address once it is up, else what it waits for
    if hit(&["web.enabled web.forwarding web ui browser access tailscale https forwarding", "machines"]) && !web.is_null() {
        let mut w = json!({}); for k in ["available", "address", "reason", "operatorCommand"] { if !web[k].is_null() { w[k] = web[k].clone(); } }
        out["web"] = w;
    }
    (true, out)
}
/// The projects by id and title, as many as a tool answer should carry.
fn named(projects: &[(String, String)]) -> Value { json!(projects.iter().take(200).map(|(id, t)| json!({"id": id, "title": t})).collect::<Vec<_>>()) }
fn machines() -> Vec<(String, String)> { crate::net::start::peering().map(|p| p.table.with(|t| t.live().into_iter().map(|l| (l.id.clone(), l.name.clone())).collect())).unwrap_or_default() }

/// The settings an agent asked for: `items: [{key, value, reason}]`, or the 0.16 form `{on, chain}`: (key, value in the registry's form, reason).
pub fn requested(a: &Value) -> Result<Vec<(String, String, String)>, String> {
    let g = |v: &Value, k: &str| match v.get(k) { Some(Value::String(s)) => Some(s.clone()), Some(Value::Bool(b)) => Some(if *b { "on" } else { "off" }.into()), Some(Value::Number(n)) => Some(n.to_string()), _ => None };
    let raw: Vec<(String, Option<String>, String)> = if let Some(items) = a.get("items").and_then(Value::as_array) {
        if items.len() > MAX_ITEMS { return Err(format!("At most {MAX_ITEMS} settings in one proposal.")) }
        items.iter().map(|i| (g(i, "key").unwrap_or_default(), g(i, "value"), clean_reason(&g(i, "reason").unwrap_or_default()))).collect()
    } else if a.get("on").is_some() || a.get("chain").is_some() {
        [("fallback.on", g(a, "on")), ("fallback.chain", g(a, "chain"))].into_iter().filter(|(_, v)| v.is_some()).map(|(k, v)| (k.to_string(), v, String::new())).collect()
    } else { return Err("Name the settings: items: [{key, value, reason}].".into()) };
    let mut out = vec![];
    for (key, value, reason) in raw {
        // (the value is never repeated: it may be the secret itself)
        if registry::blocked(&key) { return Err(format!("{key:?} is a credential, an account or the hub's own state; an assistant can neither read nor propose it.")) }
        if registry::spec(&key).is_none() { return Err(match registry::why_not(&key) { Some(why) => format!("{key:?} cannot be proposed: {why}."), None => format!("{key:?} cannot be proposed; settings_inspect lists the settings that can.") }) }
        let Some(value) = value else { return Err(format!("{key} has no value.")) };
        out.push((key.clone(), registry::canon(&key, &value), reason));
    }
    Ok(out)
}
/// Those that change something, against what each is now.
pub fn changes(asked: Vec<(String, String, String)>, now_of: &dyn Fn(&str) -> String) -> Result<Vec<Item>, String> {
    let out: Vec<Item> = asked.into_iter().filter_map(|(key, new, reason)| { let old = now_of(&key); (old != new).then_some(Item { key, old, new, reason, of: String::new() }) }).collect();
    if out.is_empty() { return Err("Every named setting already has that value; nothing to propose.".into()) }
    Ok(out)
}

/// settings_propose: opens the ask (never applies) and counts it as pending on the thread. `ask_id` is the hub's id for it.
pub async fn tool_propose(ag: &Arc<crate::agents::Agents>, thread: &str, models: &Value, a: &Value, now: u64, ask_id: &str) -> (bool, Value) {
    let hub = &ag.hub;
    let p = match proposed(hub, models, a).await { Ok(p) => p, Err(e) => return (false, json!({"error": format!("{e} No proposal was stored.")})) };
    let ev = json!({"$":"AskOpened","id":ask_id,"thread":thread,"kind":"approval","tool":TOOL,"detail":p.detail(),"options":p.json().to_string(),"at":now});
    let pend = ag.pending_ev(thread, 1, "", now).await;
    if hub.commit_many(&[ev, pend]).await.is_err() { return (false, json!({"error":"could not store the proposal"})) }
    let mut seen = p.clone(); for i in &mut seen.items { i.old = registry::told(&i.key, &i.old); }
    (true, json!({"id":ask_id,"status":"awaiting person","proposal":seen.json()}))
}
async fn proposed(hub: &Arc<Hub>, models: &Value, a: &Value) -> Result<Proposal, String> {
    let asked = requested(a)?;
    let mut of = HashMap::new();
    for (key, ..) in &asked {
        if let Some((_, id, Some(kind))) = registry::find(key) {
            let Some(name) = outside::name(hub, kind, id).await else { return Err(format!("{key}: there is no such {}.", format!("{kind:?}").to_lowercase())) };
            of.insert(key.clone(), name);
        }
    }
    let keys: Vec<&str> = asked.iter().map(|a| a.0.as_str()).collect();
    let snap = Snapshot::take(hub, &with_beside(&keys)).await;
    let get = snap.or_empty();
    let mut items = changes(asked.clone(), &get)?;
    for i in &mut items { if let Some(n) = of.remove(&i.key) { i.of = n.chars().filter(|c| !c.is_control()).take(80).collect(); } }
    let p = Proposal { reason: clean_reason(a.get("reason").and_then(Value::as_str).unwrap_or("")), items };
    if let Some(why) = p.problem(models, &get) { return Err(why) }
    // what accepting it would check is checked now too, writing nothing: the person is never shown a setting the hub would refuse
    let (mut order, mut batch) = (p.items.clone(), vec![]);
    in_order(&mut order);
    for i in &order {
        outside::can(hub, &i.key, &i.new).await.map_err(|e| format!("{}: {e}", i.key))?;
        let (Some(s), Some(key)) = (registry::spec(&i.key), registry::log_key(&i.key, &|id| snap.roots.get(id).cloned())) else { continue };
        let more = set::prepare(hub, &key, &registry::to_store(s, &i.new), crate::hub::now_ms() / 1000, &batch).await.map_err(|e| format!("{}: {e}", i.key))?;
        batch.extend(more);
    }
    Ok(p)
}

/// Pend.fix: PendingChanged for every thread whose asks the batch closes, counting the asks that stay open (so the thread is not
/// counted as blocked once its proposal is answered or made stale). `open_asks`: `(ask, thread)`.
pub fn pending_after(open_asks: &[(String, String)], batch: &[Value], at: u64) -> Vec<Value> {
    let closed: Vec<&str> = batch.iter().filter(|e| e["$"] == "AskClosed").filter_map(|e| e["id"].as_str()).collect();
    let mut threads: Vec<&str> = vec![];
    for (id, th) in open_asks { if closed.contains(&id.as_str()) && !threads.contains(&th.as_str()) { threads.push(th) } }
    threads.into_iter().map(|th| json!({"$":"PendingChanged","thread":th,"count":open_asks.iter().filter(|(id, t)| t == th && !closed.contains(&id.as_str())).count(),"at":at})).collect()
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
pub fn answer_ok(answer: &str) -> bool { matches!(answer, "accept" | "session" | "decline" | "deny") || answer.strip_prefix("accept:").is_some_and(|l| !l.is_empty() && l.len() <= 4000) }

/// The order they are written in: a provider clears the model it had, so it goes before the model; Browser access before the forwarding that needs it.
fn in_order(items: &mut [Item]) { items.sort_by_key(|i| !matches!(i.key.as_str(), "agent.provider" | "text.provider" | registry::WEB)); }

/// What an answer comes to, before anything is written.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Close it, applying nothing: the ask's answer, what the thread says, and the error to reply with, if any.
    Close(&'static str, &'static str, Option<String>),
    /// Refused: the ask stays open and the person can still answer it.
    Refuse(String),
    /// Apply these, in the order they are written.
    Apply(Vec<Item>),
}
/// `now_of`: each key's value now. Accepting a key the proposal does not name, or one that moved, applies nothing.
pub fn decide(answer: &str, options: &str, now_of: &dyn Fn(&str) -> String, caps: &Value) -> Outcome {
    let p = Proposal::of_options(options);
    let Some(keys) = chosen(answer, &p) else { return Outcome::Close("decline", "Settings proposal declined; no change was applied.", None) };
    if keys.is_empty() || keys.iter().any(|k| !p.items.iter().any(|i| i.key == *k) || registry::spec(k).is_none() || registry::blocked(k)) { return Outcome::Refuse("Accept names only settings of this proposal.".into()) }
    if !p.current_for(&keys, now_of) { return Outcome::Close("stale", "The settings changed. No change was applied.", Some(MOVED.into())) }
    // what is chosen must stand on its own: a model without the provider it was proposed with, or failover on without its order, is refused
    let mut part = Proposal { reason: String::new(), items: p.items.iter().filter(|i| keys.contains(&i.key.as_str())).cloned().collect() };
    for (model, provider) in [("agent.model", "agent.provider"), ("text.model", "text.provider")] {
        let (has, other) = (part.items.iter().find(|i| i.key == model), p.items.iter().find(|i| i.key == provider));
        if let (Some(m), Some(pv), false) = (has, other, keys.contains(&provider)) {
            let today = now_of(provider);
            if !registry::takes(model, &m.new, &Ctx { caps, provider: &today, text_provider: &today }) {
                return Outcome::Refuse(format!("Model {} needs provider {}; tick both or neither.", registry::shown(model, &m.new), registry::shown(provider, &pv.new)))
            }
        }
    }
    if let Some(why) = part.problem(caps, now_of) {
        // it stood as proposed: what is missing is an item left unticked
        return Outcome::Refuse(if keys.len() < p.items.len() { "These settings only work together; tick all of them or fewer.".into() } else { why })
    }
    in_order(&mut part.items);
    Outcome::Apply(part.items)
}

/// Settings a paired browser may not approve: its policy (data/webpolicy.rs) keeps such a change to a desktop or a phone, and a proposal is no way round that. The
/// sentence for whoever answered from one, None when they may.
pub fn native_only(answer: &str, options: &str) -> Option<String> {
    let p = Proposal::of_options(options);
    let i = chosen(answer, &p)?.into_iter().find_map(|k| p.items.iter().find(|i| i.key == k && registry::spec(k).is_some_and(|s| s.native)))?;
    Some(format!("{} can only be approved in Backplane on your computer or phone, not from a browser.", registry::label(&i.key, &i.of)))
}
pub async fn refused_from_browser(ag: &Arc<crate::agents::Agents>, client: u64, ask: &str, answer: &str) -> Option<String> {
    let options = ag.world().await.asks.get(ask).filter(|a| a.tool == TOOL).map(|a| a.options.clone())?;
    let why = native_only(answer, &options)?;
    crate::net::start::registry(&ag.hub.cfg.home).is_some_and(|r| r.browser_clients().contains(&client)).then_some(why)
}

/// The call Settings makes for a change of `key`: an enterprise policy that forbids the call forbids accepting the change.
fn door(key: &str) -> &'static str {
    match key {
        registry::WEB | registry::FORWARDING | registry::LAN => "devices.page.act", registry::BLENDER => "blender.runtime", registry::TELEMETRY => "telemetry.choice", "person.tz" => "zone.set",
        crate::net::alwayson::other::STAYS_ON => "alwayson.act",
        k if k.starts_with("mcp.") || k == crate::agents::mcp::pilot::SETTING => "mcp.page.act", k if k.starts_with("skills.") => "skill.page.act",
        k if k.starts_with("bot.tools.") => "machines.page.act", k if k.starts_with("notify.phone.") => "notify.page.act", k if k.starts_with("shortcut.") => "keybinds.set",
        _ => "setting.set",
    }
}

/// The person answers a settings proposal: closes it and applies the chosen settings when they are still as they were, all in one batch, then does
/// what each switch does beyond being kept (set.rs `applied`) and what is not in the log (outside.rs). An error with the ask still open changed nothing.
pub async fn answer_ask(ag: &Arc<crate::agents::Agents>, ask: &str, thread: &str, options: &str, answer: &str, now: u64) -> Result<(), String> {
    // one answer at a time: a second press, or another proposal of the same setting, is judged by what the first one left
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    if !ag.world().await.asks.contains_key(ask) { return Ok(()) } // ask_closes_once
    let hub = &ag.hub;
    let p = Proposal::of_options(options);
    let snap = Snapshot::take(hub, &with_beside(&p.keys())).await;
    let act = |id: String, tone: &str, text: &str| json!({"$":"ActivityLogged","thread":thread,"act":id,"tone":tone,"kind":"settings","summary":text,"at":now});
    let first = format!("settings:{ask}");
    let (mut ev, items, err) = match decide(answer, options, &snap.or_empty(), &ag.host.models) {
        Outcome::Refuse(why) => return Err(why),
        Outcome::Close(how, said, err) => (vec![json!({"$":"AskClosed","id":ask,"answer":how,"at":now}), act(first, "info", said)], vec![], err),
        Outcome::Apply(items) => {
            let all = items.len() == p.items.len();
            let how = if all { "accept".to_string() } else { format!("accept:{}", items.iter().map(|i| i.key.as_str()).collect::<Vec<_>>().join(",")) };
            let mut ev = vec![json!({"$":"AskClosed","id":ask,"answer":how,"at":now})];
            for i in &items {
                crate::enterprise::policy::check_rpc(&hub.cfg.home, door(&i.key), &json!({"key": i.key, "value": i.new})).map_err(|d| d.message)?;
                let s = registry::spec(&i.key).ok_or("that setting is gone")?;
                if s.place == Place::Outside { continue }
                let key = registry::log_key(&i.key, &|id| snap.roots.get(id).cloned()).ok_or("that project is gone")?;
                let more = set::prepare(hub, &key, &registry::to_store(s, &i.new), now, &ev).await.map_err(|e| format!("{}: {e}", registry::label(&i.key, &i.of)))?;
                ev.extend(more);
            }
            let left = p.items.len() - items.len();
            ev.push(act(first, "info", &if left == 0 { format!("Suggested settings applied ({}).", items.len()) } else { format!("Suggested settings applied ({}); {left} left as they were.", items.len()) }));
            (ev, items, None)
        }
    };
    let open: Vec<(String, String)> = ag.world().await.asks.iter().map(|(i, k)| (i.clone(), k.thread.clone())).collect();
    ev.extend(pending_after(&open, &ev, now));
    crate::net::settings_sync::stamp_choices(hub, &mut ev);
    hub.commit_many(&ev).await.map_err(|e| format!("{e:#}"))?;
    let written: Vec<(String, String)> = ev.iter().filter(|e| e["$"] == "SettingSet").map(|e| (e["key"].as_str().unwrap_or("").into(), e["value"].as_str().unwrap_or("").into())).collect();
    set::applied(hub, &written).await;
    let mut failed = vec![];
    for i in items.iter().filter(|i| registry::spec(&i.key).is_some_and(|s| s.place == Place::Outside)) {
        if i.key == registry::FORWARDING { outside::forward_in_background(hub, thread, ask); continue }
        if let Err(e) = outside::apply(hub, &i.key, &i.new).await { failed.push(format!("{} was not changed: {}", registry::label(&i.key, &i.of), e.trim_end_matches('.'))) }
    }
    if !failed.is_empty() {
        let text = format!("{}.", failed.join(". "));
        let _ = hub.commit(&act(format!("settings:{ask}:failed"), "error", &text)).await;
        return Err(text)
    }
    match err { Some(e) => Err(e), None => Ok(()) }
}

/// Any write to a setting an open proposal names, even one that restores a value, closes that proposal in the same batch (an ask already closed in that batch
/// is left alone so its decision is never overwritten). `open`: `(id, options)`; `root`: a project's folder by its id. The state policy calls it for every
/// batch the hub writes, whoever wrote it (Settings, a page's own button, another machine's sync, a bot's tool), so no writer has to remember to.
pub fn invalidate(batch: &[Value], open: &[(&str, &str)], root: &dyn Fn(&str) -> Option<String>, now: u64) -> Vec<Value> {
    let touched: Vec<&str> = batch.iter().filter(|e| e["$"] == "SettingSet").filter_map(|e| e["key"].as_str()).collect();
    if touched.is_empty() { return vec![] }
    open.iter().filter(|(id, _)| !batch.iter().any(|e| e["$"] == "AskClosed" && e["id"].as_str() == Some(*id)))
        .filter(|(_, o)| Proposal::of_options(o).items.iter().any(|i| touched.iter().any(|t| registry::touched_by(&i.key, t, root))))
        .map(|(id, _)| json!({"$":"AskClosed","id":id,"answer":"stale","at":now})).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn caps() -> Value { json!({"claude":["opus","haiku"],"codex":["gpt-5"]}) }
    fn it(key: &str, old: &str, new: &str) -> Item { Item { key: key.into(), old: old.into(), new: new.into(), reason: String::new(), of: String::new() } }
    fn opts(items: &[Item]) -> String { Proposal { reason: "why".into(), items: items.to_vec() }.json().to_string() }
    fn at<'a>(kv: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> String + 'a { move |k: &str| kv.iter().find(|(x, _)| *x == k).map_or_else(|| registry::effective(k, None), |(_, v)| v.to_string()) }
    fn keys(o: Outcome) -> Vec<String> { match o { Outcome::Apply(i) => i.into_iter().map(|i| i.key).collect(), o => panic!("not applied: {o:?}") } }

    #[test] fn only_an_accept_applies_anything() {
        let o = opts(&[it("ui.theme", "dark", "light")]);
        for a in ["decline", "deny", "session", "", "yes", "Accept", "accept "] { assert!(matches!(decide(a, &o, &at(&[]), &caps()), Outcome::Close("decline", _, None)), "{a:?}") }
        assert_eq!(keys(decide("accept", &o, &at(&[]), &caps())), ["ui.theme"]);
        for a in ["accept:", "accept:nope", "accept:ui.theme,nope", "accept:push.webhook.secret"] { assert!(matches!(decide(a, &o, &at(&[]), &caps()), Outcome::Refuse(_)), "{a:?}") }
        assert!(answer_ok("accept:ui.theme") && answer_ok("session") && !answer_ok("accept:") && !answer_ok("allow"));
    }
    #[test] fn some_of_it_is_applied_and_only_what_is_chosen_must_still_stand() {
        let o = opts(&[it("ui.theme", "dark", "light"), it("notify.all", "off", "on"), it("files.max.mb", "512", "1024")]);
        assert_eq!(keys(decide("accept:notify.all,ui.theme,notify.all", &o, &at(&[]), &caps())), ["ui.theme", "notify.all"], "a key named twice counts once");
        let moved = [("files.max.mb", "128")];
        assert!(matches!(decide("accept", &o, &at(&moved), &caps()), Outcome::Close("stale", _, Some(_))));
        assert_eq!(keys(decide("accept:ui.theme", &o, &at(&moved), &caps())), ["ui.theme"]);
    }
    #[test] fn what_only_works_together_is_not_split() {
        let o = opts(&[it("agent.model", "default", "gpt-5"), it("agent.provider", "claude", "codex")]);
        assert_eq!(keys(decide("accept", &o, &at(&[]), &caps())), ["agent.provider", "agent.model"], "the provider clears the model it had: it goes first");
        assert!(matches!(decide("accept:agent.model", &o, &at(&[]), &caps()), Outcome::Refuse(_)));
        let o = opts(&[it(registry::FORWARDING, "off", "on"), it(registry::WEB, "off", "on")]);
        assert_eq!(keys(decide("accept", &o, &at(&[(registry::FORWARDING, "off")]), &caps())), [registry::WEB, registry::FORWARDING]);
        assert!(matches!(decide("accept:web.forwarding", &o, &at(&[(registry::FORWARDING, "off")]), &caps()), Outcome::Refuse(_)));
        assert_eq!(keys(decide("accept:web.enabled", &o, &at(&[(registry::FORWARDING, "off")]), &caps())), [registry::WEB]);
    }
    #[test] fn a_proposal_is_checked_before_it_is_stored() {
        let why = |items: &[Item]| Proposal { reason: String::new(), items: items.to_vec() }.problem(&caps(), &at(&[(registry::FORWARDING, "off")]));
        assert_eq!(why(&[it("ui.theme", "dark", "light")]), None);
        for bad in [vec![], vec![it("ui.theme", "dark", "dark")], vec![it("ui.theme", "dark", "light"); 2], vec![it("push.webhook.secret", "", "x")], vec![it("notify.sound.volume", "100", "300")], vec![it("web.forwarding", "off", "on")], vec![it("agent.model", "default", "gpt-5")]] { assert!(why(&bad).is_some(), "{bad:?}") }
        assert_eq!(why(&[it("web.forwarding", "off", "on"), it("web.enabled", "off", "on")]), None);
    }
    #[test] fn what_an_agent_asks_for_is_read_and_a_secret_is_never_repeated() {
        let r = requested(&json!({"items":[{"key":"web.enabled","value":true,"reason":"a\u{7}b"},{"key":"files.max.mb","value":1024}]})).unwrap();
        assert_eq!(r, [("web.enabled".to_string(), "on".to_string(), "ab".to_string()), ("files.max.mb".into(), "1024".into(), String::new())]);
        assert_eq!(requested(&json!({"on":"off"})).unwrap()[0].0, "fallback.on", "the 0.16 form");
        for k in ["push.webhook.secret", "account.chosen.t1.claude", "voice.api_key", "enterprise.policy", "not.a.setting"] {
            let e = requested(&json!({"items":[{"key":k,"value":"sk-zq-9999"}]})).unwrap_err(); assert!(!e.contains("sk-zq"), "{e}"); assert!(e.contains(k), "{e}");
        }
        assert!(requested(&json!({"items": vec![json!({"key":"ui.theme","value":"light"}); MAX_ITEMS + 1]})).is_err()); assert!(requested(&json!({"items":[{"key":"models.favorites","value":"x"}]})).unwrap_err().contains("model picker")); assert!(requested(&json!({})).is_err()); assert!(requested(&json!({"items":[{"key":"ui.theme"}]})).is_err());
        assert!(changes(vec![("ui.theme".into(), "dark".into(), String::new())], &at(&[])).is_err(), "nothing to change");
    }
    /// 0.16 records stay readable. Their `expires` never closes one: a proposal has no time limit, it is out of date once a setting it names moved.
    #[test] fn a_016_record_reads_as_its_items_whatever_it_says_of_expiry() {
        let o = json!({"old_on":"on","new_on":"off","old_chain":"claude","new_chain":"claude","expires":1}).to_string();
        assert_eq!(Proposal::of_options(&o).items, [it("fallback.on", "on", "off")]);
        assert_eq!(keys(decide("accept", &o, &at(&[]), &caps())), ["fallback.on"]); assert!(matches!(decide("accept", &o, &at(&[("fallback.on", "off")]), &caps()), Outcome::Close("stale", ..)));
        assert!(Proposal::of_options("nonsense").items.is_empty()); assert!(card_of("{}", "x", &|_| None).is_none());
    }
    #[test] fn a_card_and_its_plain_text_say_where_what_and_what_it_does() {
        let p = Proposal { reason: "You asked for the Web UI.".into(), items: vec![it("web.enabled", "off", "on"), Item { reason: "One address for your phone".into(), ..it("web.forwarding", "off", "on") }] };
        let c = p.card("Bub", &|k| registry::now(k, &|_| None, &|_| None));
        assert_eq!(c["stale"], false); let f = &c["items"][1];
        assert_eq!((f["page"].as_str(), f["current"].as_str(), f["proposed"].as_str()), (Some("Machines"), Some("Off"), Some("On"))); assert!(f["effect"].as_str().unwrap().contains("Exposes the Web UI on your tailnet via Tailscale HTTPS"));
        let d = p.detail(); assert!(d.contains("Set up private HTTPS forwarding (Machines): Off → On. Exposes the Web UI") && d.contains("One address for your phone") && d.ends_with("Approve applies all of them."), "{d}");
        assert_eq!(p.card("Bub", &|k| (k == "web.enabled").then(|| "on".into()))["stale"], true);
        assert_eq!(Proposal::from(&p.json()), p, "stored and read back");
    }
    #[test] fn nobody_reads_the_tools_name() {
        let d = Proposal { reason: String::new(), items: vec![it("ui.theme", "dark", "light")] }.detail();
        assert!(!crate::agents::rules::unanswered("approval", TOOL, &d).contains(TOOL)); assert!(!crate::state::fam::turnend::ask_say(TOOL, &d).contains(TOOL));
        let mut st = crate::state::State::new(); st.apply(&json!({"$":"ThreadCreated","id":"t1","project":"","title":"T","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1})); st.apply(&json!({"$":"AskOpened","id":"s1","thread":"t1","kind":"approval","tool":TOOL,"detail":d,"options":"","at":2}));
        assert_eq!(crate::present::home::detail(&st, "t1", "needs"), "Suggested setting");
    }
    #[test] fn a_browser_may_not_approve_what_it_cannot_change() {
        let o = opts(&[it("ui.theme", "dark", "light"), it("web.enabled", "off", "on")]);
        assert!(native_only("accept", &o).is_some() && native_only("accept:web.enabled", &o).is_some()); assert_eq!(native_only("accept:ui.theme", &o), None); assert_eq!(native_only("decline", &o), None);
    }
    #[test] fn a_write_makes_the_proposals_that_name_it_stale() {
        let (a, b, c) = (opts(&[it("ui.theme", "dark", "light")]), opts(&[it("web.forwarding", "off", "on")]), opts(&[it("eda.project.p1", "auto", "kicad")]));
        let open = [("a", a.as_str()), ("b", b.as_str()), ("c", c.as_str())];
        let root = |id: &str| (id == "p1").then(|| "/srv/alpha".to_string());
        let hit = |b: Value| invalidate(b.as_array().unwrap(), &open, &root, 5).iter().map(|e| e["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(hit(json!([{"$":"SettingSet","key":"ui.theme","value":"dark"}])), ["a"], "even one that restores the value");
        assert_eq!(hit(json!([{"$":"SettingSet","key":"web.enabled","value":"0"}])), ["b"]); assert_eq!(hit(json!([{"$":"SettingSet","key":"eda.project./srv/alpha","value":"kicad"}])), ["c"]);
        assert!(hit(json!([{"$":"SettingSet","key":"notify.all","value":"on"}])).is_empty()); assert!(hit(json!([{"$":"AskClosed","id":"a","answer":"accept"},{"$":"SettingSet","key":"ui.theme","value":"light"}])).is_empty(), "its own decision stands");
        let asks = [("a".to_string(), "t1".to_string()), ("z".into(), "t1".into()), ("y".into(), "t2".into())];
        let p = pending_after(&asks, &[json!({"$":"AskClosed","id":"a"})], 5); assert_eq!((p.len(), p[0]["thread"].as_str(), p[0]["count"].as_u64()), (1, Some("t1"), Some(1)));
    }
}
