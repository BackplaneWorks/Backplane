//! The new-bot and new-room forms:
//! the form is open while the session's scratch `@bnew` / `@rnew` is "1"; its typed fields are `@f.name`, `@f.persona`, `@f.rname` (the `bfield` action), the provider `@bnew.provider`, the
//! members `@rnew.members` (bot ids, one a line). Create and Save are the hub's `bots.create` and `bots.room`. The screen's `newBot` / `newRoom` objects come from here.
//! `bot-new` with the value `uber` opens the same form as Create Uberbot (`@bnew.uber`): the name with the cat and its colours (`@bnew.color`,
//! `@bnew.look`, the presses `bnew-cat`), the row setup's last step has (onboard_uber.rs `cat_row`), and no provider or persona.
use super::onboard_uber as uber;
use crate::state::State;
use serde_json::{json, Value};

pub struct Out { pub patch: Value, pub cmds: Vec<Value> }
/// What the new-bot form says under a name the hub would not take (Bot.name.valid, `bots::rpc::name_ok`).
pub const NAME_RULE: &str = "A bot's name is 1 to 24 letters, digits, - or _, with no spaces.";
const PROVIDERS: &[&str] = &["claude", "codex", "grok", "muse", "antigravity", "opencode", "pi", "omp", "deepseek"];
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn draft<'a>(session: &'a Value, k: &str) -> &'a str { s(&session["drafts"], k) }
fn raw(id: &str) -> &str { id.rsplit('|').next().unwrap_or(id) }
fn on(session: &Value, k: &str) -> bool { draft(session, k) == "1" }
fn members(session: &Value) -> Vec<String> { draft(session, "@rnew.members").lines().filter(|l| !l.is_empty()).map(String::from).collect() }

fn send(hub: &str, m: &str, p: Value, cmds: &mut Vec<Value>, rid: &mut u64) {
    cmds.push(json!({"type": "send", "hub": hub, "text": json!({"id": *rid, "m": m, "p": p}).to_string()}));
    *rid += 1;
}

/// None for what is not a form action.
pub fn act(st: &State, hub: &str, session: &Value, action: &str, value: &str) -> Option<Out> {
    let mut rid = session["rid"].as_u64().unwrap_or(1);
    let mut cmds = vec![];
    let provider = { let get = |k: &str| st.settings.get(k).map(String::as_str).unwrap_or(""); let p = crate::settings::models::default_now(get("agent.provider"), get("accounts.inventory")); if PROVIDERS.contains(&p.as_str()) { p } else { "claude".into() } };
    let patch = match action {
        "bot-new" => json!({"drafts": {"@bnew": "1", "@bnew.uber": if value == "uber" { "1" } else { "" }, "@bnew.color": "", "@bnew.look": "", "@f.bcustom": "", "@rnew": "", "@f.name": "", "@f.persona": "", "@f.berr": "", "@bnew.provider": provider}}),
        "room-new" => json!({"drafts": {"@rnew": "1", "@bnew": "", "@f.rname": "", "@rnew.members": ""}}),
        "form-close" => match value { "@bnew" => json!({"drafts": {"@bnew": ""}}), "@rnew" => json!({"drafts": {"@rnew": ""}}), "@onew" => json!({"drafts": {"@onew": ""}}), _ => return None },
        "bfield" => {
            let (name, text) = value.split_once('\u{1f}')?;
            match name {
                // a new name takes the refusal of the last one away
                "name" => json!({"drafts": {"@f.name": text, "@f.berr": ""}}),
                // `title`: the rename box (commands/actions.rs `rename-save` reads it when the press does not carry the title)
                // a When typed again takes the hub's refusal of the last one away (it was about that field)
                "ocron" => json!({"drafts": {"@f.ocron": text, "@f.oerr": ""}}),
                "persona" | "bcustom" | "rname" | "rpost" | "oname" | "oprompt" | "todonew" | "title" => json!({"drafts": {format!("@f.{name}"): text}}),
                n if n.starts_with("todo.") && n.len() > 5 && n.len() < 100 => json!({"drafts": {format!("@f.{n}"): text}}),
                "provider" if PROVIDERS.contains(&text) => json!({"drafts": {"@bnew.provider": text}}),
                _ => return None,
            }
        }
        "room-pick" => {
            let id = raw(value); if id.is_empty() { return None }
            let mut m = members(session);
            if let Some(i) = m.iter().position(|x| x == id) { m.remove(i); } else { m.push(id.to_string()); }
            json!({"drafts": {"@rnew.members": m.join("\n")}})
        }
        "bnew-cat" if on(session, "@bnew") && on(session, "@bnew.uber") => {
            let (name, look) = (draft(session, "@f.name").trim(), draft(session, "@bnew.look").parse().ok());
            let look = look.unwrap_or_else(|| crate::bots::cat::look_of(&if name.is_empty() { uber::free_default(st) } else { name.to_string() }));
            match uber::cat_press("@bnew", look, draft(session, "@f.bcustom"), value)? {
                Ok(mut d) => { d["@f.berr"] = json!(""); json!({"drafts": d}) }
                Err(e) => json!({"drafts": {"@f.berr": e}}),
            }
        }
        "bot-create" if on(session, "@bnew") && on(session, "@bnew.uber") => {
            let name = Some(draft(session, "@f.name").trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| uber::free_default(st));
            if let Some(e) = uber::name_problem(st, &name, None) { return Some(Out { patch: json!({"drafts": {"@f.berr": e}}), cmds }) }
            let mut p = json!({"name": name, "uber": true, "color": draft(session, "@bnew.color")});
            if let Ok(l) = draft(session, "@bnew.look").parse::<u64>() { p["look"] = json!(l); }
            let req = rid;
            send(hub, "bots.create", p, &mut cmds, &mut rid);
            json!({"drafts": {"@bnew": "", "@bnew.uber": "", "@f.name": "", "@f.berr": "", format!("@b.req:{req}"): name}})
        }
        "bot-create" if on(session, "@bnew") => {
            let name = draft(session, "@f.name").trim();
            if name.is_empty() { return Some(Out { patch: json!({}), cmds }) }
            // a name the hub would refuse (a space, a 25th letter) keeps the form and what was typed, and says the rule: the form used to close with nothing made
            if !crate::bots::rpc::name_ok(name) { return Some(Out { patch: json!({"drafts": {"@f.berr": NAME_RULE}}), cmds }) }
            let req = rid;
            send(hub, "bots.create", json!({"name": name, "persona": draft(session, "@f.persona"), "provider": draft(session, "@bnew.provider")}), &mut cmds, &mut rid);
            // the reply opens the bot just made (session/pages.rs `apply_reads` → `@go.bot`, present/screen.rs `go_made`)
            json!({"drafts": {"@bnew": "", "@f.name": "", "@f.persona": "", "@f.berr": "", format!("@b.req:{req}"): name}})
        }
        "room-save" if on(session, "@rnew") => {
            let m = members(session);
            if m.is_empty() { return Some(Out { patch: json!({}), cmds }) }
            let name = draft(session, "@f.rname").trim();
            let req = rid; let name = if name.is_empty() { "room" } else { name };
            send(hub, "bots.room", json!({"room": "", "name": name, "members": m.join("\n")}), &mut cmds, &mut rid);
            json!({"drafts": {"@rnew": "", "@f.rname": "", "@rnew.members": "", format!("@r.req:{req}"): name}})
        }
        _ => return None,
    };
    let mut patch = patch;
    if !cmds.is_empty() { patch["rid"] = json!(rid); }
    Some(Out { patch, cmds })
}

/// A bot page's routine form: `bot` is the bot's id,
/// `page` its page (the routines it lists). A schedule the hub reads as cron is sent as `cron`, anything else as `at` (a one-time time): the hub's `bots.routine` says what it cannot read.
pub fn routine_act(page: &Value, bot: &str, hub: &str, session: &Value, action: &str, value: &str) -> Option<Out> {
    let mut rid = session["rid"].as_u64().unwrap_or(1);
    let mut cmds = vec![];
    let patch = match action {
        "routine-edit" => {
            let r = page["routines"].as_array().and_then(|rs| rs.iter().find(|r| s(r, "id") == value));
            if !value.is_empty() && r.is_none() { return None }
            let g = |k: &str| r.map_or("", |r| s(r, k));
            // the schedule opens in the words its row shows when those words read back as the same schedule; any other cron line opens as it is
            let words = crate::bots::sched_text::when_cron(g("cron")); let same = crate::bots::clock::Cron::parse(&words).is_some() && crate::bots::sched_text::when_cron(&words) == words;
            let when = if g("cron").is_empty() { g("label") } else if same { words.as_str() } else { g("cron") };
            json!({"drafts": {"@onew": "1", "@f.oerr": "", "@f.oid": value, "@f.oname": g("name"), "@f.ocron": when, "@f.oprompt": g("prompt")}})
        }
        "routine-save" if on(session, "@onew") => {
            let when = draft(session, "@f.ocron").trim();
            if when.is_empty() { return Some(Out { patch: json!({}), cmds }) }
            let name = draft(session, "@f.oname");
            let key = if crate::bots::clock::Cron::parse(when).is_some() { "cron" } else { "at" };
            let mut p = json!({"bot": bot, "routine": draft(session, "@f.oid"), "name": if name.is_empty() { "routine" } else { name }, "prompt": draft(session, "@f.oprompt"), "on": true});
            p[key] = json!(when);
            // the form stays open until the hub accepts it: a refusal comes back as `@f.oerr` (session/pages.rs `apply_reads`)
            let req = rid;
            send(hub, "bots.routine", p, &mut cmds, &mut rid);
            json!({"drafts": {"@f.oerr": "", format!("@o.req:{req}"): "1"}, "rid": rid})
        }
        _ => return None,
    };
    Some(Out { patch, cmds })
}
/// The bot page's `routine` object (MBots.routine.form).
pub fn routine_form(session: &Value) -> Value {
    let when = draft(session, "@f.ocron").trim();
    let hint = if crate::bots::clock::Cron::parse(when).is_some() { crate::bots::sched_text::when_cron(when) } else { String::new() };
    json!({"open": on(session, "@onew"), "id": draft(session, "@f.oid"), "name": draft(session, "@f.oname"), "cron": draft(session, "@f.ocron"), "prompt": draft(session, "@f.oprompt"), "hint": hint, "error": draft(session, "@f.oerr")})
}

/// The screen's `newBot` object: None while the form is shut.
pub fn new_bot(st: &State, session: &Value) -> Option<Value> {
    if !on(session, "@bnew") { return None }
    if on(session, "@bnew.uber") {
        let mut cat = uber::cat_row("name", "bcustom", draft(session, "@f.name"), draft(session, "@f.bcustom"), draft(session, "@bnew.look").parse().ok(), draft(session, "@bnew.color"), "bnew-cat", None, "");
        cat["blank"] = json!(uber::free_default(st)); cat["fields"][0]["hint"] = json!(uber::DEFAULT_NAME);
        return Some(json!({"uber": true, "hint": uber::DEFAULT_NAME, "name": draft(session, "@f.name"), "persona": "", "error": draft(session, "@f.berr"), "providers": [], "cat": cat}))
    }
    let cur = draft(session, "@bnew.provider");
    Some(json!({"hint": "Name", "name": draft(session, "@f.name"), "persona": draft(session, "@f.persona"), "error": draft(session, "@f.berr"),
        "providers": PROVIDERS.iter().map(|p| json!({"label": provider_name(p), "provider": p, "on": *p == cur})).collect::<Vec<_>>()}))
}
/// A provider's name as setup lists it (onboard.rs `AGENTS`: Claude Code, Codex, Grok Build…), not its id; setup names Antigravity's CLI `agy`.
pub(crate) fn provider_name(p: &str) -> &str { let id = if p == "antigravity" { "agy" } else { p }; super::onboard::AGENTS.iter().find(|a| a.id == id).map_or(p, |a| a.name) }
/// The screen's `newRoom` object: the bots of this machine to pick from.
pub fn new_room(st: &State, hub: &str, session: &Value) -> Option<Value> {
    if !on(session, "@rnew") { return None }
    let have = members(session);
    let mut bots: Vec<_> = st.bots_nav.iter().filter(|(id, b)| !id.contains('~') && !b.thread.is_empty()).collect();
    bots.sort_by(|(ia, a), (ib, b)| a.created.cmp(&b.created).then(ia.cmp(ib)));
    Some(json!({"name": draft(session, "@f.rname"),
        "picks": bots.iter().map(|(id, b)| json!({"id": format!("{hub}|{id}"), "name": b.name, "on": have.iter().any(|h| h == *id)})).collect::<Vec<_>>()}))
}


#[cfg(test)]
mod tests {
    use super::*;
    fn sess(d: Value) -> Value { json!({"rid": 4, "drafts": d}) }
    fn press(st: &State, d: Value, action: &str, value: &str) -> Out { act(st, "h", &sess(d), action, value).unwrap() }
    fn sent(o: &Out) -> Value { serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap() }

    #[test] fn create_uberbot_is_the_new_bot_form_with_the_cat_and_its_colours() {
        let mut st = State::new();
        let d = press(&st, json!({}), "bot-new", "uber").patch["drafts"].clone();
        let f = new_bot(&st, &sess(d.clone())).unwrap();
        assert_eq!((&f["uber"], &f["cat"]["act"], &f["cat"]["blank"], f["providers"].as_array().unwrap().len()), (&json!(true), &json!("bnew-cat"), &json!("Assistant"), 0));
        let mut with = d.clone(); with["@bnew.color"] = press(&st, d.clone(), "bnew-cat", "color\u{1f}#A98BF0").patch["drafts"]["@bnew.color"].clone();
        assert_eq!(new_bot(&st, &sess(with.clone())).unwrap()["cat"]["color"], "#a98bf0");
        let o = press(&st, with.clone(), "bot-create", "");
        assert_eq!((sent(&o)["m"].clone(), sent(&o)["p"].clone()), (json!("bots.create"), json!({"name": "Assistant", "uber": true, "color": "#a98bf0"})));
        assert_eq!((o.patch["drafts"]["@bnew"].clone(), o.patch["drafts"]["@b.req:4"].clone()), (json!(""), json!("Assistant")), "shut, and its reply opens the bot");
        assert_eq!(press(&st, d.clone(), "bnew-cat", "custom\u{1f}mauve").patch["drafts"]["@f.berr"], "Type a colour like #6fb3f2.");
        // a name that is taken keeps the form; a blank one takes the next default
        st.bots_nav.insert("b1".into(), crate::state::BotNav { name: "Assistant".into(), ..Default::default() });
        with["@f.name"] = json!("assistant");
        let o = press(&st, with.clone(), "bot-create", ""); assert!(o.cmds.is_empty()); assert_eq!(o.patch["drafts"]["@f.berr"], "A bot named assistant already exists.");
        assert_eq!(sent(&press(&st, d, "bot-create", ""))["p"]["name"], "Assistant2");
    }
    #[test] fn new_bot_stays_the_plain_form() {
        let st = State::new();
        let d = press(&st, json!({"@bnew.uber": "1"}), "bot-new", "").patch["drafts"].clone();
        let f = new_bot(&st, &sess(d.clone())).unwrap(); assert!(f["uber"].is_null() && !f["providers"].as_array().unwrap().is_empty());
        let mut named = d.clone(); named["@f.name"] = json!("ada");
        assert!(sent(&press(&st, named, "bot-create", ""))["p"]["uber"].is_null());
        assert!(act(&st, "h", &sess(d), "bnew-cat", "shuffle").is_none(), "no cat to press there");
    }
}
