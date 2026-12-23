//! The swarm forms (docs/SWARM.md): New swarm, opened from a project's menu, and a swarm page's add-member picker.
//! New swarm is open while the session's scratch `@snew` holds its project's id; its typed fields are `@f.stopic`, `@f.sgoal`, `@f.sseed` and each member's role
//! `srole.<i>` (the `bfield` action); its members are `@snew.members`, one "provider\tmodel\trole\tmachine" a line (machine: a linked machine's link, "" for this one). Start is the hub's `swarm.create`.
//! The add picker is open while `@sadd` is "1", with its choice in `@sadd.provider` / `@sadd.model` / `@sadd.machine`; its Add is the page's `swarm-act add|…`.
//! The model lists are the composer picker's (`keys::picker_agents`), so a member's choices are the ones a thread's are.
use crate::state::State;
use serde_json::{json, Value};

pub use super::botforms::Out;
pub const MIN: usize = 2;
pub const MAX: usize = crate::bots::swarm::MAX_MEMBERS;
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn draft<'a>(session: &'a Value, k: &str) -> &'a str { s(&session["drafts"], k) }
fn known(p: &str) -> bool { super::keys::AGENTS.iter().any(|(a, _)| *a == p) }
fn default_provider(st: &State) -> String {
    let get = |k: &str| st.settings.get(k).map(String::as_str).unwrap_or("");
    let p = crate::settings::models::default_now(get("agent.provider"), get("accounts.inventory")); if known(&p) { p } else { "claude".into() }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row { pub provider: String, pub model: String, pub role: String, /** the linked machine it is to run on (its link), "" for this one */ pub machine: String }
pub fn rows(session: &Value) -> Vec<Row> {
    draft(session, "@snew.members").lines().map(|l| { let mut it = l.splitn(4, '\t'); Row { provider: it.next().unwrap_or("").into(), model: it.next().unwrap_or("").into(), role: it.next().unwrap_or("").into(), machine: it.next().unwrap_or("").into() } })
        .filter(|r| !r.provider.is_empty()).collect()
}
fn pack(rows: &[Row]) -> String { rows.iter().map(|r| { let role = r.role.replace(['\t', '\n'], " "); if r.machine.is_empty() { format!("{}\t{}\t{}", r.provider, r.model, role) } else { format!("{}\t{}\t{}\t{}", r.provider, r.model, role, r.machine) } }).collect::<Vec<_>>().join("\n") }
fn index(v: &str) -> Option<usize> { v.parse().ok() }

/// None for what is not a swarm form's action.
pub fn act(st: &State, hub: &str, session: &Value, action: &str, value: &str) -> Option<Out> {
    prof!("present.swarm");
    let open = !draft(session, "@snew").is_empty();
    let mut rid = session["rid"].as_u64().unwrap_or(1);
    let mut cmds = vec![];
    let set = |rs: &[Row]| json!({"drafts": {"@snew.members": pack(rs)}});
    let patch = match action {
        "swarm-new" => {
            let pid = value.rsplit('|').next().unwrap_or(value);
            if !st.projects.get(pid).map_or(false, |p| !p.removed) { return None }
            let p = default_provider(st).to_string();
            let two = vec![Row { provider: p.clone(), model: String::new(), role: String::new(), machine: String::new() }; MIN];
            json!({"drafts": {"@snew": pid, "@bnew": "", "@rnew": "", "@f.stopic": "", "@f.sgoal": "", "@f.sseed": "", "@snew.members": pack(&two)}})
        }
        "form-close" => match value { "@snew" => json!({"drafts": {"@snew": ""}}), "@sadd" => json!({"drafts": {"@sadd": ""}}), _ => return None },
        "bfield" => {
            let (name, text) = value.split_once('\u{1f}')?;
            match name {
                "stopic" | "sgoal" | "sseed" => json!({"drafts": {format!("@f.{name}"): text}}),
                n if n.starts_with("srole.") && open => { let i = index(&n[6..])?; let mut rs = rows(session); rs.get_mut(i)?.role = text.to_string(); set(&rs) }
                _ => return None,
            }
        }
        "swarm-row-add" if open => { let mut rs = rows(session); if rs.len() >= MAX { return Some(Out { patch: json!({}), cmds }) }
            rs.push(Row { provider: rs.last().map_or_else(|| default_provider(st).to_string(), |r| r.provider.clone()), model: String::new(), role: String::new(), machine: String::new() }); set(&rs) }
        "swarm-row-del" if open => { let mut rs = rows(session); let i = index(value)?; if rs.len() <= MIN || i >= rs.len() { return Some(Out { patch: json!({}), cmds }) } rs.remove(i); set(&rs) }
        // a member's agent: its model goes back to the agent's default
        "swarm-row-provider" if open => { let (i, p) = value.split_once('\u{1f}')?; if !known(p) { return None } let mut rs = rows(session); let r = rs.get_mut(index(i)?)?; r.provider = p.into(); r.model.clear(); set(&rs) }
        "swarm-row-model" if open => { let (i, m) = value.split_once('\u{1f}')?; let mut rs = rows(session); rs.get_mut(index(i)?)?.model = m.into(); set(&rs) }
        // where a member runs: a linked machine's link, "" for this machine (the hub refuses one it is not linked to)
        "swarm-row-machine" if open => { let (i, m) = value.split_once('\u{1f}')?; let mut rs = rows(session); rs.get_mut(index(i)?)?.machine = m.replace(['\t', '\n'], ""); set(&rs) }
        "swarm-start" if open => {
            let topic = draft(session, "@f.stopic").trim();
            let rs = rows(session);
            if topic.is_empty() || !(MIN..=MAX).contains(&rs.len()) { return Some(Out { patch: json!({}), cmds }) }
            let members: Vec<Value> = rs.iter().map(|r| { let mut m = json!({"provider": r.provider}); if !r.model.is_empty() { m["model"] = json!(r.model) } if !r.role.trim().is_empty() { m["role"] = json!(r.role.trim()) } if !r.machine.is_empty() { m["machine"] = json!(r.machine) } m }).collect();
            let mut p = json!({"project": draft(session, "@snew"), "topic": topic, "members": members});
            for (k, f) in [("goal", "@f.sgoal"), ("seed", "@f.sseed")] { let t = draft(session, f).trim(); if !t.is_empty() { p[k] = json!(t) } }
            let req = rid;
            cmds.push(json!({"type": "send", "hub": hub, "text": json!({"id": rid, "m": "swarm.create", "p": p}).to_string()})); rid += 1;
            // the reply opens the swarm's board (session/pages.rs `apply_reads` → `@go.roomid`, present/screen.rs `go_made`): the form closed on nothing before
            json!({"drafts": {"@snew": "", "@f.stopic": "", "@f.sgoal": "", "@f.sseed": "", "@snew.members": "", format!("@s.req:{req}"): "1"}})
        }
        // the swarm page's add-member picker
        "swarm-add-open" => json!({"drafts": {"@sadd": "1", "@sadd.provider": default_provider(st), "@sadd.model": "", "@sadd.machine": ""}}),
        "swarm-add-machine" => json!({"drafts": {"@sadd.machine": value}}),
        "swarm-add-provider" if known(value) => json!({"drafts": {"@sadd.provider": value, "@sadd.model": ""}}),
        "swarm-add-model" => json!({"drafts": {"@sadd.model": value}}),
        _ => return None,
    };
    let mut patch = patch;
    if !cmds.is_empty() { patch["rid"] = json!(rid); }
    Some(Out { patch, cmds })
}

/// An agent's choices (`agents` is `keys::picker_agents`): each agent, whether it can be used here, and which is on.
fn providers(agents: &Value, on: &str) -> Value {
    Value::Array(super::keys::AGENTS.iter().map(|(p, what)| json!({"label": super::botforms::provider_name(p), "value": p, "note": what, "on": *p == on, "ok": agents[*p]["ok"] != false})).collect())
}
/// The agent's models, the one chosen on.
fn models(agents: &Value, provider: &str, model: &str) -> Value {
    Value::Array(agents[provider]["models"].as_array().into_iter().flatten().map(|m| json!({"label": m["label"], "value": m["value"], "note": m["note"], "on": s(m, "value") == model})).collect())
}

/// Where a member may run, when machines are linked (`linked`: each `{link, name, state}`, state live | reconnecting | offline): this machine, then each
/// linked one; one that does not answer says so and cannot be picked. Empty with none linked: the forms then show no choice.
pub fn machines(linked: &[Value], on: &str) -> Value {
    let on = if linked.iter().any(|m| s(m, "link") == on) { on } else { "" };
    Value::Array(crate::bots::xswarm::places(linked).into_iter().map(|mut m| { m["on"] = json!(s(&m, "value") == on); m }).collect())
}
/// The screen's `newSwarm` object: None while the form is shut.
pub fn new_swarm(st: &State, session: &Value, agents: &Value, linked: &[Value]) -> Option<Value> {
    let pid = draft(session, "@snew"); if pid.is_empty() { return None }
    let rs = rows(session);
    let topic = draft(session, "@f.stopic");
    Some(json!({"project": pid, "title": st.projects.get(pid).map_or("", |p| p.title.as_str()), "topic": topic, "goal": draft(session, "@f.sgoal"), "seed": draft(session, "@f.sseed"),
        "members": rs.iter().map(|r| json!({"provider": r.provider, "model": r.model, "role": r.role, "providers": providers(agents, &r.provider), "models": models(agents, &r.provider, &r.model), "machine": r.machine, "machines": machines(linked, &r.machine)})).collect::<Vec<_>>(),
        "canAdd": rs.len() < MAX, "canRemove": rs.len() > MIN, "ok": !topic.trim().is_empty() && (MIN..=MAX).contains(&rs.len())}))
}
/// A swarm page's `add` object (under `roomPage.swarm`): the picker's state; absent once the swarm is over or full.
pub fn add_block(session: &Value, swarm: &Value, agents: &Value) -> Option<Value> {
    if swarm["ended"] == true { return None }
    let live = swarm["members"].as_array().map_or(0, |m| m.iter().filter(|m| s(m, "state") != "removed").count());
    if live >= MAX { return None }
    let (p, m) = (draft(session, "@sadd.provider"), draft(session, "@sadd.model"));
    let p = if known(p) { p } else { "claude" };
    let linked: Vec<Value> = swarm["room"]["machines"].as_array().cloned().unwrap_or_default();
    let on = draft(session, "@sadd.machine"); let on = if linked.iter().any(|x| s(x, "link") == on) { on } else { "" };
    Some(json!({"open": draft(session, "@sadd") == "1", "provider": p, "model": m, "providers": providers(agents, p), "models": models(agents, p, m), "machine": on, "machines": machines(&linked, on)}))
}
/// The thread a swarm's page draws its viewer for (Board, Schematic, 3D, Split, Mech, Files: they are a thread's, and the swarm's own
/// is its project's design): its first member still in it, "" for a plain room or a swarm with none. Its members are top-level threads of
/// the swarm's project, so the canonical design they share is the one shown.
pub fn viewer_thread(room_page: &Value) -> String {
    room_page["swarm"]["members"].as_array().into_iter().flatten().find(|m| !s(m, "thread").is_empty() && s(m, "state") != "removed").map(|m| s(m, "thread").to_string()).unwrap_or_default()
}
/// The `swarm.act` params of a swarm page's `swarm-act` value: pause, resume, stop; `add|<provider>|<model>|<role>`; `remove|<thread>` (a member's).
/// An added member runs on `machine` (the picker's choice: one of the swarm's `room.machines`, "" for this machine). None for a value the page does not offer.
pub fn act_params(swarm: &Value, room: &str, value: &str, machine: &str) -> Option<Value> {
    if swarm["ended"] == true { return None }
    match value {
        "pause" | "resume" | "stop" => return Some(json!({"room": room, "action": value})),
        _ => {}
    }
    if let Some(rest) = value.strip_prefix("add|") {
        let mut it = rest.splitn(3, '|');
        let (p, m, r) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or("").trim());
        if !known(p) { return None }
        let mut q = json!({"room": room, "action": "add", "provider": p});
        if !m.is_empty() { q["model"] = json!(m) } if !r.is_empty() { q["role"] = json!(r) }
        if !machine.is_empty() { if !swarm["room"]["machines"].as_array().map_or(false, |l| l.iter().any(|x| s(x, "link") == machine)) { return None } q["machine"] = json!(machine) }
        return Some(q)
    }
    let t = value.strip_prefix("remove|")?;
    let member = swarm["members"].as_array()?.iter().any(|m| !t.is_empty() && s(m, "thread") == t && s(m, "state") != "removed");
    member.then(|| json!({"room": room, "action": "remove", "thread": t}))
}

