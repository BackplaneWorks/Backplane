//! The swarm forms (docs/SWARM.md): New swarm, opened from a project's menu, and a swarm page's add-member picker.
//! New swarm is open while the session's scratch `@snew` holds its project's id; its typed fields are `@f.stopic`, `@f.sgoal`, `@f.sseed` and each member's role
//! `srole.<i>` (the `bfield` action); its members are `@snew.members`, one "provider\tmodel\trole" a line. Start is the hub's `swarm.create`.
//! The add picker is open while `@sadd` is "1", with its choice in `@sadd.provider` / `@sadd.model`; its Add is the page's `swarm-act add|…`.
//! The model lists are the composer picker's (`keys::picker_agents`), so a member's choices are the ones a thread's are.
use crate::state::State;
use serde_json::{json, Value};

pub use super::botforms::Out;
pub const MIN: usize = 2;
pub const MAX: usize = 8;
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn draft<'a>(session: &'a Value, k: &str) -> &'a str { s(&session["drafts"], k) }
fn known(p: &str) -> bool { super::keys::AGENTS.iter().any(|(a, _)| *a == p) }
fn default_provider(st: &State) -> String {
    let get = |k: &str| st.settings.get(k).map(String::as_str).unwrap_or("");
    let p = crate::settings::models::default_now(get("agent.provider"), get("accounts.inventory")); if known(&p) { p } else { "claude".into() }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row { pub provider: String, pub model: String, pub role: String, pub effort: String, pub speed: String, pub read_only: bool }
pub fn rows(session: &Value) -> Vec<Row> {
    draft(session, "@snew.members").lines().map(|l| {
        let mut it = l.split('\t');
        Row {
            provider: it.next().unwrap_or("").into(),
            model: it.next().unwrap_or("").into(),
            role: it.next().unwrap_or("").into(),
            effort: it.next().unwrap_or("").into(),
            speed: it.next().unwrap_or("").into(),
            read_only: matches!(it.next().unwrap_or(""), "1" | "true"),
        }
    }).filter(|r| !r.provider.is_empty()).collect()
}
fn pack(rows: &[Row]) -> String {
    rows.iter().map(|r| {
        let role = r.role.replace(['\t', '\n'], " ");
        if r.effort.is_empty() && r.speed.is_empty() && !r.read_only {
            format!("{}\t{}\t{role}", r.provider, r.model)
        } else {
            format!("{}\t{}\t{role}\t{}\t{}\t{}", r.provider, r.model, r.effort, r.speed, if r.read_only { "1" } else { "" })
        }
    }).collect::<Vec<_>>().join("\n")
}
fn index(v: &str) -> Option<usize> { v.parse().ok() }
fn effort_clean(provider: &str, raw: &str) -> String {
    let e = raw.trim().to_ascii_lowercase();
    if e.is_empty() || e == "default" { return String::new() }
    if super::keys::levels(provider).contains(&e.as_str()) { e } else { String::new() }
}
fn speed_clean(raw: &str) -> String { crate::agents::speed::parse(raw).unwrap_or("").to_string() }
fn bool_str(raw: &str) -> bool { matches!(raw.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes") }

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
            let two = vec![Row { provider: p.clone(), ..Default::default() }; MIN];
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
            rs.push(Row { provider: rs.last().map_or_else(|| default_provider(st).to_string(), |r| r.provider.clone()), ..Default::default() }); set(&rs) }
        "swarm-row-del" if open => { let mut rs = rows(session); let i = index(value)?; if rs.len() <= MIN || i >= rs.len() { return Some(Out { patch: json!({}), cmds }) } rs.remove(i); set(&rs) }
        // a member's agent: its model, effort and speed go back to the agent's defaults
        "swarm-row-provider" if open => { let (i, p) = value.split_once('\u{1f}')?; if !known(p) { return None } let mut rs = rows(session); let r = rs.get_mut(index(i)?)?; r.provider = p.into(); r.model.clear(); r.effort.clear(); r.speed.clear(); set(&rs) }
        "swarm-row-model" if open => { let (i, m) = value.split_once('\u{1f}')?; let mut rs = rows(session); rs.get_mut(index(i)?)?.model = m.into(); set(&rs) }
        "swarm-row-effort" if open => { let (i, e) = value.split_once('\u{1f}')?; let mut rs = rows(session); let r = rs.get_mut(index(i)?)?; r.effort = effort_clean(&r.provider, e); set(&rs) }
        "swarm-row-speed" if open => { let (i, sp) = value.split_once('\u{1f}')?; let mut rs = rows(session); rs.get_mut(index(i)?)?.speed = speed_clean(sp); set(&rs) }
        "swarm-row-readonly" if open => {
            let mut rs = rows(session);
            if let Some((i, v)) = value.split_once('\u{1f}') {
                rs.get_mut(index(i)?)?.read_only = bool_str(v);
            } else {
                let r = rs.get_mut(index(value)?)?;
                r.read_only = !r.read_only;
            }
            set(&rs)
        }
        "swarm-start" if open => {
            let topic = draft(session, "@f.stopic").trim();
            let rs = rows(session);
            if topic.is_empty() || !(MIN..=MAX).contains(&rs.len()) { return Some(Out { patch: json!({}), cmds }) }
            let members: Vec<Value> = rs.iter().map(|r| {
                let mut m = json!({"provider": r.provider});
                if !r.model.is_empty() { m["model"] = json!(r.model) }
                if !r.role.trim().is_empty() { m["role"] = json!(r.role.trim()) }
                if !r.effort.is_empty() { m["effort"] = json!(r.effort) }
                if !r.speed.is_empty() { m["speed"] = json!(r.speed) }
                if r.read_only { m["read_only"] = json!(true) }
                m
            }).collect();
            let mut p = json!({"project": draft(session, "@snew"), "topic": topic, "members": members});
            for (k, f) in [("goal", "@f.sgoal"), ("seed", "@f.sseed")] { let t = draft(session, f).trim(); if !t.is_empty() { p[k] = json!(t) } }
            let req = rid;
            cmds.push(json!({"type": "send", "hub": hub, "text": json!({"id": rid, "m": "swarm.create", "p": p}).to_string()})); rid += 1;
            // the reply opens the swarm's board (session/pages.rs `apply_reads` → `@go.roomid`, present/screen.rs `go_made`): the form closed on nothing before
            json!({"drafts": {"@snew": "", "@f.stopic": "", "@f.sgoal": "", "@f.sseed": "", "@snew.members": "", format!("@s.req:{req}"): "1"}})
        }
        // the swarm page's add-member picker
        "swarm-add-open" => json!({"drafts": {"@sadd": "1", "@sadd.provider": default_provider(st), "@sadd.model": "", "@sadd.effort": "", "@sadd.speed": "", "@sadd.readonly": ""}}),
        "swarm-add-provider" if known(value) => json!({"drafts": {"@sadd.provider": value, "@sadd.model": "", "@sadd.effort": "", "@sadd.speed": ""}}),
        "swarm-add-model" => json!({"drafts": {"@sadd.model": value}}),
        "swarm-add-effort" => { let p = draft(session, "@sadd.provider"); let p = if known(p) { p } else { "claude" }; json!({"drafts": {"@sadd.effort": effort_clean(p, value)}}) }
        "swarm-add-speed" => json!({"drafts": {"@sadd.speed": speed_clean(value)}}),
        "swarm-add-readonly" => { let next = if value.is_empty() { !bool_str(draft(session, "@sadd.readonly")) } else { bool_str(value) }; json!({"drafts": {"@sadd.readonly": if next { "1" } else { "" }}}) }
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

/// The agent's effort choices, the chosen one on ("" = provider default / auto).
fn efforts(provider: &str, effort: &str) -> Value {
    let lv = super::keys::levels(provider);
    if lv.is_empty() { return json!([]) }
    Value::Array(std::iter::once("").chain(lv.iter().copied()).map(|e| json!({"label": if e.is_empty() { "Default" } else { e }, "value": e, "on": e == effort})).collect())
}
/// The speed tier choices for `provider`, each with its label and usage-multiplier cost note.
fn speeds(provider: &str, speed: &str) -> Value {
    Value::Array(std::iter::once("").chain(crate::agents::speed::MODES.iter().copied()).map(|m| json!({"label": crate::agents::speed::label(m), "value": m, "on": m == speed, "cost": crate::agents::speed::cost(provider, m)})).collect())
}

/// The screen's `newSwarm` object: None while the form is shut.
pub fn new_swarm(st: &State, session: &Value, agents: &Value) -> Option<Value> {
    let pid = draft(session, "@snew"); if pid.is_empty() { return None }
    let rs = rows(session);
    let topic = draft(session, "@f.stopic");
    Some(json!({"project": pid, "title": st.projects.get(pid).map_or("", |p| p.title.as_str()), "topic": topic, "goal": draft(session, "@f.sgoal"), "seed": draft(session, "@f.sseed"),
        "members": rs.iter().map(|r| json!({"provider": r.provider, "model": r.model, "role": r.role, "effort": r.effort, "speed": r.speed, "speedCost": crate::agents::speed::cost(&r.provider, &r.speed), "readOnly": r.read_only,
            "providers": providers(agents, &r.provider), "models": models(agents, &r.provider, &r.model), "efforts": efforts(&r.provider, &r.effort), "speeds": speeds(&r.provider, &r.speed)})).collect::<Vec<_>>(),
        "canAdd": rs.len() < MAX, "canRemove": rs.len() > MIN, "ok": !topic.trim().is_empty() && (MIN..=MAX).contains(&rs.len())}))
}
/// A swarm page's `add` object (under `roomPage.swarm`): the picker's state; absent once the swarm is over or full.
pub fn add_block(session: &Value, swarm: &Value, agents: &Value) -> Option<Value> {
    if swarm["ended"] == true { return None }
    let live = swarm["members"].as_array().map_or(0, |m| m.iter().filter(|m| s(m, "state") != "removed").count());
    if live >= MAX { return None }
    let (p, m) = (draft(session, "@sadd.provider"), draft(session, "@sadd.model"));
    let p = if known(p) { p } else { "claude" };
    let (eff, spd, ro) = (draft(session, "@sadd.effort"), draft(session, "@sadd.speed"), bool_str(draft(session, "@sadd.readonly")));
    Some(json!({"open": draft(session, "@sadd") == "1", "provider": p, "model": m, "effort": eff, "speed": spd, "speedCost": crate::agents::speed::cost(p, spd), "readOnly": ro,
        "providers": providers(agents, p), "models": models(agents, p, m), "efforts": efforts(p, eff), "speeds": speeds(p, spd)}))
}
/// The thread a swarm's page draws its viewer for (Board, Schematic, 3D, Split, Mech, Files: they are a thread's, and the swarm's own
/// is its project's design): its first member still in it, "" for a plain room or a swarm with none. Its members are top-level threads of
/// the swarm's project, so the canonical design they share is the one shown.
pub fn viewer_thread(room_page: &Value) -> String {
    room_page["swarm"]["members"].as_array().into_iter().flatten().find(|m| !s(m, "thread").is_empty() && s(m, "state") != "removed").map(|m| s(m, "thread").to_string()).unwrap_or_default()
}
/// The `swarm.act` params of a swarm page's `swarm-act` value: pause, resume, stop; `add|<provider>|<model>|<role>` or `add\u{1f}<provider>\u{1f}<model>\u{1f}<role>\u{1f}<effort>\u{1f}<speed>\u{1f}<ro>`; `remove|<thread>` (a member's).
/// None for a value the page does not offer.
pub fn act_params(swarm: &Value, room: &str, value: &str) -> Option<Value> {
    if swarm["ended"] == true { return None }
    match value {
        "pause" | "resume" | "stop" => return Some(json!({"room": room, "action": value})),
        _ => {}
    }
    if let Some(rest) = value.strip_prefix("add\u{1f}") {
        let mut it = rest.split('\u{1f}');
        let (p, m, r) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or("").trim());
        let (eff, spd, ro) = (it.next().unwrap_or(""), it.next().unwrap_or(""), bool_str(it.next().unwrap_or("")));
        if !known(p) { return None }
        let mut q = json!({"room": room, "action": "add", "provider": p});
        if !m.is_empty() { q["model"] = json!(m) }
        if !r.is_empty() { q["role"] = json!(r) }
        let eff = effort_clean(p, eff); if !eff.is_empty() { q["effort"] = json!(eff) }
        let spd = speed_clean(spd); if !spd.is_empty() { q["speed"] = json!(spd) }
        if ro { q["read_only"] = json!(true) }
        return Some(q)
    }
    if let Some(rest) = value.strip_prefix("add|") {
        let mut it = rest.splitn(3, '|');
        let (p, m, r) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or("").trim());
        if !known(p) { return None }
        let mut q = json!({"room": room, "action": "add", "provider": p});
        if !m.is_empty() { q["model"] = json!(m) } if !r.is_empty() { q["role"] = json!(r) }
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
        let f = new_swarm(&st, &s, &agents()).unwrap();
        assert_eq!((f["project"].as_str(), f["title"].as_str(), f["members"].as_array().unwrap().len(), f["ok"].as_bool(), f["canRemove"].as_bool()), (Some("p1"), Some("Motor"), 2, Some(false), Some(false)));
        assert!(f["members"][0]["models"].as_array().unwrap().iter().any(|m| m["value"] == "opus"), "the composer's model list");
        assert!(act(&st, "h", &s, "swarm-start", "").unwrap().cmds.is_empty(), "no topic: nothing is sent");
        for (k, v) in [("stopic", "debounce"), ("sgoal", "a clean button"), ("sseed", "see src/btn.rs")] { run(&st, &mut s, "bfield", &format!("{k}\u{1f}{v}")); }
        run(&st, &mut s, "swarm-row-provider", "1\u{1f}codex"); run(&st, &mut s, "swarm-row-model", "0\u{1f}opus"); run(&st, &mut s, "bfield", "srole.1\u{1f}tester");
        run(&st, &mut s, "swarm-row-add", ""); assert_eq!(rows(&s).len(), 3); run(&st, &mut s, "swarm-row-del", "2");
        let f = new_swarm(&st, &s, &agents()).unwrap(); assert_eq!(f["ok"], true); assert_eq!(f["members"][1]["providers"].as_array().unwrap().iter().find(|p| p["on"] == true).unwrap()["value"], "codex");
        let o = run(&st, &mut s, "swarm-start", "");
        let r = req(&o);
        assert_eq!(r["m"], "swarm.create"); assert_eq!(r["id"], 5);
        assert_eq!(r["p"], json!({"project": "p1", "topic": "debounce", "goal": "a clean button", "seed": "see src/btn.rs", "members": [{"provider": "claude", "model": "opus"}, {"provider": "codex", "role": "tester"}]}));
        assert!(new_swarm(&st, &s, &agents()).is_none() && s["rid"] == 6, "the form shuts");
        assert_eq!(f["members"][1]["providers"][0]["label"], "Claude Code", "names, not ids");
        // the reply opens the swarm's board
        let mut st = st; st.apply_line(r#"{"$":"RoomSet","id":"r9-1","name":"debounce","members":"thread:t1","kind":"swarm","project":"p1","at":9}"#);
        s["sel"] = json!("t0");
        crate::session::pages::apply_reads(&crate::session::dispatch::StateFacts(&st), "h", &mut s, &[json!({"kind": "history.refs", "method": "swarm.create", "id": 5, "ok": true, "result": {"room": "r9-1"}})]);
        assert_eq!(crate::present::screen::go_made(&st, &mut s), Some(json!({"kind": "room", "id": "r9-1"})));
    }
    #[test] fn a_swarm_keeps_two_to_eight_members() {
        let st = st(); let mut s = sess(json!({}));
        run(&st, &mut s, "swarm-new", "p1");
        run(&st, &mut s, "swarm-row-del", "0"); assert_eq!(rows(&s).len(), 2, "never fewer than two");
        for _ in 0..10 { run(&st, &mut s, "swarm-row-add", ""); }
        assert_eq!(rows(&s).len(), 8); assert_eq!(new_swarm(&st, &s, &agents()).unwrap()["canAdd"], false);
        assert!(act(&st, "h", &s, "swarm-row-provider", "0\u{1f}nobody").is_none(), "an unknown agent is not ours");
        run(&st, &mut s, "form-close", "@snew"); assert!(new_swarm(&st, &s, &agents()).is_none());
        assert!(act(&st, "h", &s, "swarm-row-add", "").is_none(), "a row action with the form shut is not ours");
    }
    #[test] fn the_page_actions_map_onto_swarm_act() {
        let sw = json!({"ended": false, "members": [{"thread": "t1", "state": "idle"}, {"thread": "t2", "state": "removed"}]});
        assert_eq!(act_params(&sw, "r1", "pause"), Some(json!({"room": "r1", "action": "pause"})));
        assert_eq!(act_params(&sw, "r1", "add|codex|gpt-6|critic"), Some(json!({"room": "r1", "action": "add", "provider": "codex", "model": "gpt-6", "role": "critic"})));
        assert_eq!(act_params(&sw, "r1", "add|claude||"), Some(json!({"room": "r1", "action": "add", "provider": "claude"})));
        assert_eq!(act_params(&sw, "r1", "add|claude|opus|a|b"), Some(json!({"room": "r1", "action": "add", "provider": "claude", "model": "opus", "role": "a|b"})), "a role may hold a bar");
        assert_eq!(act_params(&sw, "r1", "remove|t1"), Some(json!({"room": "r1", "action": "remove", "thread": "t1"})));
        for bad in ["remove|t2", "remove|t9", "remove|", "add|nobody|x|", "delete", "budget"] { assert_eq!(act_params(&sw, "r1", bad), None, "{bad}"); }
        assert_eq!(act_params(&json!({"ended": true, "members": []}), "r1", "resume"), None, "an ended swarm offers nothing");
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
        let full = json!({"members": (0..8).map(|i| json!({"thread": format!("t{i}"), "state": "idle"})).collect::<Vec<_>>()}); assert!(add_block(&s, &full, &agents()).is_none());
    }
    #[test] fn swarm_form_persists_effort_speed_and_readonly_into_swarm_create_and_act_params() {
        let st = st(); let mut s = sess(json!({}));
        run(&st, &mut s, "swarm-new", "p1");
        run(&st, &mut s, "bfield", "stopic\u{1f}DDR3 review");
        run(&st, &mut s, "swarm-row-provider", "1\u{1f}codex");
        run(&st, &mut s, "swarm-row-effort", "0\u{1f}xhigh");
        run(&st, &mut s, "swarm-row-speed", "0\u{1f}fast");
        run(&st, &mut s, "swarm-row-effort", "1\u{1f}medium");
        run(&st, &mut s, "swarm-row-readonly", "1");
        let f = new_swarm(&st, &s, &agents()).unwrap();
        assert_eq!((f["members"][0]["effort"].as_str(), f["members"][0]["speed"].as_str(), f["members"][0]["speedCost"].as_str(), f["members"][0]["readOnly"].as_bool()),
            (Some("xhigh"), Some("fast"), Some("×2 cost"), Some(false)));
        assert_eq!((f["members"][1]["effort"].as_str(), f["members"][1]["speed"].as_str(), f["members"][1]["readOnly"].as_bool()),
            (Some("medium"), Some(""), Some(true)));
        let o = run(&st, &mut s, "swarm-start", "");
        let r = req(&o);
        assert_eq!(r["p"]["members"], json!([
            {"provider": "claude", "effort": "xhigh", "speed": "fast"},
            {"provider": "codex", "effort": "medium", "read_only": true}
        ]));
        // add-member picker + unit-separator act_params
        let sw = json!({"ended": false, "members": [{"thread": "t1", "state": "idle"}]});
        run(&st, &mut s, "swarm-add-open", "");
        run(&st, &mut s, "swarm-add-provider", "codex");
        run(&st, &mut s, "swarm-add-effort", "high");
        run(&st, &mut s, "swarm-add-speed", "ultrafast");
        run(&st, &mut s, "swarm-add-readonly", "1");
        let a = add_block(&s, &sw, &agents()).unwrap();
        assert_eq!((a["effort"].as_str(), a["speed"].as_str(), a["speedCost"].as_str(), a["readOnly"].as_bool()),
            (Some("high"), Some("ultrafast"), Some("×8 usage"), Some(true)));
        assert_eq!(act_params(&sw, "r1", "add\u{1f}codex\u{1f}gpt-6\u{1f}reviewer\u{1f}medium\u{1f}fast\u{1f}1"),
            Some(json!({"room": "r1", "action": "add", "provider": "codex", "model": "gpt-6", "role": "reviewer", "effort": "medium", "speed": "fast", "read_only": true})));
        // legacy 3-column @snew.members still parses cleanly
        let legacy = sess(json!({"@snew.members": "claude\topus\tarchitect\ncodex\t\tcritic"}));
        assert_eq!(rows(&legacy).len(), 2);
        assert_eq!(rows(&legacy)[0], Row { provider: "claude".into(), model: "opus".into(), role: "architect".into(), effort: String::new(), speed: String::new(), read_only: false });
    }
}
