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

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_swarm_page_draws_its_viewer_for_its_first_member_still_in_it() {
        let page = json!({"kind": "room", "swarm": {"members": [{"member": "cat", "thread": "", "state": "bot"}, {"member": "thread:t1", "thread": "t1", "state": "removed"}, {"member": "thread:t2", "thread": "t2", "state": "idle"}, {"member": "thread:t3", "thread": "t3", "state": "working"}]}});
        assert_eq!(viewer_thread(&page), "t2");
        assert_eq!(viewer_thread(&json!({"kind": "room", "posts": []})), "", "a plain room has no viewer");
        assert_eq!(viewer_thread(&json!({"kind": "room", "swarm": {"members": [{"thread": "t1", "state": "removed"}]}})), "", "nobody left");
    }
    use crate::session::patch::merge;
    fn sess(d: Value) -> Value { json!({"rid": 5, "drafts": d}) }
    fn st() -> State { let mut st = State::default(); st.projects.insert("p1".into(), crate::state::Project { title: "Motor".into(), root: "/r".into(), created: 1, removed: false }); st }
    fn agents() -> Value { super::super::keys::picker_agents(Some(&json!({"claude": ["opus", "sonnet"], "codex": ["gpt-6"]}))) }
    fn req(o: &Out) -> Value { serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap() }
    fn run(st: &State, s: &mut Value, a: &str, v: &str) -> Out { let o = act(st, "h", s, a, v).unwrap(); merge(s, &o.patch); o }

    #[test] fn new_swarm_opens_on_a_project_with_two_members_and_starts_swarm_create() {
        let st = st(); let mut s = sess(json!({}));
        assert!(act(&st, "h", &s, "swarm-new", "nope").is_none(), "an unknown project opens nothing");
        run(&st, &mut s, "swarm-new", "h|p1");
        let f = new_swarm(&st, &s, &agents(), &[]).unwrap();
        assert_eq!((f["project"].as_str(), f["title"].as_str(), f["members"].as_array().unwrap().len(), f["ok"].as_bool(), f["canRemove"].as_bool()), (Some("p1"), Some("Motor"), 2, Some(false), Some(false)));
        assert!(f["members"][0]["models"].as_array().unwrap().iter().any(|m| m["value"] == "opus"), "the composer's model list");
        assert!(act(&st, "h", &s, "swarm-start", "").unwrap().cmds.is_empty(), "no topic: nothing is sent");
        for (k, v) in [("stopic", "debounce"), ("sgoal", "a clean button"), ("sseed", "see src/btn.rs")] { run(&st, &mut s, "bfield", &format!("{k}\u{1f}{v}")); }
        run(&st, &mut s, "swarm-row-provider", "1\u{1f}codex"); run(&st, &mut s, "swarm-row-model", "0\u{1f}opus"); run(&st, &mut s, "bfield", "srole.1\u{1f}tester");
        run(&st, &mut s, "swarm-row-add", ""); assert_eq!(rows(&s).len(), 3); run(&st, &mut s, "swarm-row-del", "2");
        let f = new_swarm(&st, &s, &agents(), &[]).unwrap(); assert_eq!(f["ok"], true); assert_eq!(f["members"][1]["providers"].as_array().unwrap().iter().find(|p| p["on"] == true).unwrap()["value"], "codex");
        let o = run(&st, &mut s, "swarm-start", "");
        let r = req(&o);
        assert_eq!(r["m"], "swarm.create"); assert_eq!(r["id"], 5);
        assert_eq!(r["p"], json!({"project": "p1", "topic": "debounce", "goal": "a clean button", "seed": "see src/btn.rs", "members": [{"provider": "claude", "model": "opus"}, {"provider": "codex", "role": "tester"}]}));
        assert!(new_swarm(&st, &s, &agents(), &[]).is_none() && s["rid"] == 6, "the form shuts");
        assert_eq!(f["members"][1]["providers"][0]["label"], "Claude Code", "names, not ids");
        // the reply opens the swarm's board
        let mut st = st; st.apply_line(r#"{"$":"RoomSet","id":"r9-1","name":"debounce","members":"thread:t1","kind":"swarm","project":"p1","at":9}"#);
        s["sel"] = json!("t0");
        crate::session::pages::apply_reads(&crate::session::dispatch::StateFacts(&st), "h", &mut s, &[json!({"kind": "history.refs", "method": "swarm.create", "id": 5, "ok": true, "result": {"room": "r9-1"}})]);
        assert_eq!(crate::present::screen::go_made(&st, &mut s), Some(json!({"kind": "room", "id": "r9-1"})));
    }
    #[test] fn a_swarm_keeps_two_to_128_members() {
        let st = st(); let mut s = sess(json!({}));
        run(&st, &mut s, "swarm-new", "p1");
        run(&st, &mut s, "swarm-row-del", "0"); assert_eq!(rows(&s).len(), 2, "never fewer than two");
        for _ in 0..130 { run(&st, &mut s, "swarm-row-add", ""); }
        assert_eq!(rows(&s).len(), 128); assert_eq!(new_swarm(&st, &s, &agents(), &[]).unwrap()["canAdd"], false);
        assert!(act(&st, "h", &s, "swarm-row-provider", "0\u{1f}nobody").is_none(), "an unknown agent is not ours");
        run(&st, &mut s, "form-close", "@snew"); assert!(new_swarm(&st, &s, &agents(), &[]).is_none());
        assert!(act(&st, "h", &s, "swarm-row-add", "").is_none(), "a row action with the form shut is not ours");
    }
    #[test] fn the_page_actions_map_onto_swarm_act() {
        let sw = json!({"ended": false, "members": [{"thread": "t1", "state": "idle"}, {"thread": "t2", "state": "removed"}]});
        assert_eq!(act_params(&sw, "r1", "pause", ""), Some(json!({"room": "r1", "action": "pause"})));
        assert_eq!(act_params(&sw, "r1", "add|codex|gpt-6|critic", ""), Some(json!({"room": "r1", "action": "add", "provider": "codex", "model": "gpt-6", "role": "critic"})));
        assert_eq!(act_params(&sw, "r1", "add|claude||", ""), Some(json!({"room": "r1", "action": "add", "provider": "claude"})));
        assert_eq!(act_params(&sw, "r1", "add|claude|opus|a|b", ""), Some(json!({"room": "r1", "action": "add", "provider": "claude", "model": "opus", "role": "a|b"})), "a role may hold a bar");
        assert_eq!(act_params(&sw, "r1", "remove|t1", ""), Some(json!({"room": "r1", "action": "remove", "thread": "t1"})));
        for bad in ["remove|t2", "remove|t9", "remove|", "add|nobody|x|", "delete", "budget"] { assert_eq!(act_params(&sw, "r1", bad, ""), None, "{bad}"); }
        assert_eq!(act_params(&json!({"ended": true, "members": []}), "r1", "resume", ""), None, "an ended swarm offers nothing");
    }
    #[test] fn a_member_may_be_put_on_a_linked_machine_from_both_forms_and_not_on_one_that_is_offline() {
        let st = st(); let mut s = sess(json!({}));
        let linked = vec![json!({"link": "l1", "name": "Desk", "state": "live"}), json!({"link": "l2", "name": "backplane-mac01s-Mac-mini.local", "state": "offline"})];
        run(&st, &mut s, "swarm-new", "p1");
        assert_eq!(new_swarm(&st, &s, &agents(), &[]).unwrap()["members"][0]["machines"], json!([]), "nothing linked: no choice shown");
        let f = new_swarm(&st, &s, &agents(), &linked).unwrap();
        assert_eq!(f["members"][0]["machines"], json!([{"label": "This machine", "value": "", "note": "", "on": true, "ok": true}, {"label": "Desk", "value": "l1", "note": "", "on": false, "ok": true},
            {"label": "backplane-mac01s-Mac-mini.local", "value": "l2", "note": "offline", "on": false, "ok": false}]));
        run(&st, &mut s, "swarm-row-machine", "1\u{1f}l1"); run(&st, &mut s, "bfield", "srole.1\u{1f}critic"); run(&st, &mut s, "bfield", "stopic\u{1f}pair");
        assert_eq!(new_swarm(&st, &s, &agents(), &linked).unwrap()["members"][1]["machines"][1]["on"], true);
        let o = run(&st, &mut s, "swarm-start", "");
        assert_eq!(req(&o)["p"]["members"], json!([{"provider": "claude"}, {"provider": "claude", "role": "critic", "machine": "l1"}]));
        // the page's picker: the swarm's own list (on a copy: its home only)
        let sw = json!({"ended": false, "room": {"machines": linked}, "members": [{"thread": "t1", "state": "idle"}]});
        run(&st, &mut s, "swarm-add-open", ""); assert_eq!(add_block(&s, &sw, &agents()).unwrap()["machines"][0]["on"], true, "this machine first");
        run(&st, &mut s, "swarm-add-machine", "l1");
        let a = add_block(&s, &sw, &agents()).unwrap(); assert_eq!((a["machine"].as_str(), a["machines"][1]["on"].as_bool()), (Some("l1"), Some(true)));
        assert_eq!(act_params(&sw, "r1", "add|codex||critic", "l1"), Some(json!({"room": "r1", "action": "add", "provider": "codex", "role": "critic", "machine": "l1"})));
        assert_eq!(act_params(&sw, "r1", "add|codex||critic", "l9"), None, "not a machine the swarm offers");
        assert_eq!(add_block(&s, &json!({"ended": false, "members": []}), &agents()).unwrap()["machines"], json!([]), "a swarm with no machine linked shows no choice");
    }
    #[test] fn the_add_picker_follows_its_choice_and_leaves_with_the_swarm() {
        let st = st(); let mut s = sess(json!({}));
        let sw = json!({"ended": false, "members": [{"thread": "t1", "state": "idle"}]});
        assert_eq!(add_block(&s, &sw, &agents()).unwrap()["open"], false);
        run(&st, &mut s, "swarm-add-open", ""); run(&st, &mut s, "swarm-add-provider", "codex"); run(&st, &mut s, "swarm-add-model", "gpt-6");
        let a = add_block(&s, &sw, &agents()).unwrap();
        assert_eq!((a["open"].as_bool(), a["provider"].as_str(), a["model"].as_str()), (Some(true), Some("codex"), Some("gpt-6")));
        assert!(a["models"].as_array().unwrap().iter().any(|m| m["value"] == "gpt-6" && m["on"] == true));
        run(&st, &mut s, "form-close", "@sadd"); assert_eq!(add_block(&s, &sw, &agents()).unwrap()["open"], false);
        assert!(add_block(&s, &json!({"ended": true}), &agents()).is_none());
        let full = json!({"members": (0..MAX).map(|i| json!({"thread": format!("t{i}"), "state": "idle"})).collect::<Vec<_>>()}); assert!(add_block(&s, &full, &agents()).is_none());
    }
}
