//! The new-bot and new-room forms:
//! the form is open while the session's scratch `@bnew` / `@rnew` is "1"; its typed fields are `@f.name`, `@f.persona`, `@f.rname` (the `bfield` action), the provider `@bnew.provider`, the
//! members `@rnew.members` (bot ids, one a line). Create and Save are the hub's `bots.create` and `bots.room`. The screen's `newBot` / `newRoom` objects come from here.
use crate::state::State;
use serde_json::{json, Value};

pub struct Out { pub patch: Value, pub cmds: Vec<Value> }
/// What the new-bot form says under a name the hub would not take (Bot.name.valid, `bots::rpc::name_ok`).
pub const NAME_RULE: &str = "A bot's name is 1 to 24 letters, digits, - or _, with no spaces.";
const PROVIDERS: &[&str] = &["claude", "codex", "grok", "muse", "antigravity", "opencode", "pi", "omp"];
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn draft<'a>(session: &'a Value, k: &str) -> &'a str { s(&session["drafts"], k) }
fn raw(id: &str) -> &str { id.rsplit('|').next().unwrap_or(id) }
fn on(session: &Value, k: &str) -> bool { draft(session, k) == "1" }
fn members(session: &Value) -> Vec<String> { draft(session, "@rnew.members").lines().filter(|l| !l.is_empty()).map(String::from).collect() }

fn send(session: &Value, hub: &str, m: &str, p: Value, cmds: &mut Vec<Value>, rid: &mut u64) {
    let _ = session;
    cmds.push(json!({"type": "send", "hub": hub, "text": json!({"id": *rid, "m": m, "p": p}).to_string()}));
    *rid += 1;
}

/// None for what is not a form action.
pub fn act(st: &State, hub: &str, session: &Value, action: &str, value: &str) -> Option<Out> {
    let mut rid = session["rid"].as_u64().unwrap_or(1);
    let mut cmds = vec![];
    let provider = { let get = |k: &str| st.settings.get(k).map(String::as_str).unwrap_or(""); let p = crate::settings::models::default_now(get("agent.provider"), get("accounts.inventory")); if PROVIDERS.contains(&p.as_str()) { p } else { "claude".into() } };
    let patch = match action {
        "bot-new" => json!({"drafts": {
            "@bnew": "1", "@rnew": "", "@f.name": "", "@f.persona": "", "@f.berr": "",
            "@bnew.provider": provider, "@bnew.model": "", "@bnew.effort": "",
            "@bnew.daily_usd": crate::agents::budget::BOT_DEFAULT_DAILY_USD,
            "@bnew.daily_tokens": crate::agents::budget::BOT_DEFAULT_DAILY_TOKENS,
            "@bnew.max_turns": crate::agents::budget::BOT_DEFAULT_LOOP_TURNS,
        }}),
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
                "persona" | "rname" | "rpost" | "oname" | "oprompt" | "todonew" | "title" => json!({"drafts": {format!("@f.{name}"): text}}),
                n if n.starts_with("todo.") && n.len() > 5 && n.len() < 100 => json!({"drafts": {format!("@f.{n}"): text}}),
                "provider" if PROVIDERS.contains(&text) => json!({"drafts": {"@bnew.provider": text, "@bnew.model": "", "@bnew.effort": ""}}),
                "bmodel" => json!({"drafts": {"@bnew.model": text, "@bnew.effort": ""}}),
                "beffort" => json!({"drafts": {"@bnew.effort": text}}),
                "bdaily" => json!({"drafts": {"@bnew.daily_usd": text, "@f.berr": ""}}),
                "btokcap" => json!({"drafts": {"@bnew.daily_tokens": text, "@f.berr": ""}}),
                "bloop" => json!({"drafts": {"@bnew.max_turns": text, "@f.berr": ""}}),
                _ => return None,
            }
        }
        "room-pick" => {
            let id = raw(value); if id.is_empty() { return None }
            let mut m = members(session);
            if let Some(i) = m.iter().position(|x| x == id) { m.remove(i); } else { m.push(id.to_string()); }
            json!({"drafts": {"@rnew.members": m.join("\n")}})
        }
        "bot-create" if on(session, "@bnew") => {
            let name = draft(session, "@f.name").trim();
            if name.is_empty() { return Some(Out { patch: json!({}), cmds }) }
            // a name the hub would refuse (a space, a 25th letter) keeps the form and what was typed, and says the rule: the form used to close with nothing made
            if !crate::bots::rpc::name_ok(name) { return Some(Out { patch: json!({"drafts": {"@f.berr": NAME_RULE}}), cmds }) }
            let daily_usd = match crate::agents::budget::validate_input(draft(session, "@bnew.daily_usd")) {
                Ok(v) => v,
                Err(e) => return Some(Out { patch: json!({"drafts": {"@f.berr": e}}), cmds }),
            };
            let daily_tokens = match crate::agents::budget::validate_tokens(draft(session, "@bnew.daily_tokens")) {
                Ok(v) => v,
                Err(e) => return Some(Out { patch: json!({"drafts": {"@f.berr": e}}), cmds }),
            };
            let max_turns = match crate::agents::budget::validate_loop_turns(draft(session, "@bnew.max_turns")) {
                Ok(v) => v,
                Err(e) => return Some(Out { patch: json!({"drafts": {"@f.berr": e}}), cmds }),
            };
            let mut payload = json!({
                "name": name,
                "persona": draft(session, "@f.persona"),
                "provider": draft(session, "@bnew.provider"),
            });
            let model = draft(session, "@bnew.model");
            if !model.is_empty() { payload["model"] = json!(model); }
            let effort = draft(session, "@bnew.effort");
            if !effort.is_empty() { payload["effort"] = json!(effort); }
            if !daily_usd.is_empty() { payload["daily_usd"] = json!(daily_usd); }
            if !daily_tokens.is_empty() { payload["daily_tokens"] = json!(daily_tokens); }
            if !max_turns.is_empty() { payload["max_turns_10m"] = json!(max_turns); }
            let req = rid;
            send(session, hub, "bots.create", payload, &mut cmds, &mut rid);
            // the reply opens the bot just made (session/pages.rs `apply_reads` → `@go.bot`, present/screen.rs `go_made`)
            json!({"drafts": {"@bnew": "", "@f.name": "", "@f.persona": "", "@f.berr": "", "@bnew.model": "", "@bnew.effort": "", format!("@b.req:{req}"): name}})
        }
        "room-save" if on(session, "@rnew") => {
            let m = members(session);
            if m.is_empty() { return Some(Out { patch: json!({}), cmds }) }
            let name = draft(session, "@f.rname").trim();
            let req = rid; let name = if name.is_empty() { "room" } else { name };
            send(session, hub, "bots.room", json!({"room": "", "name": name, "members": m.join("\n")}), &mut cmds, &mut rid);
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
            send(session, hub, "bots.routine", p, &mut cmds, &mut rid);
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

/// Suggest a valid bot name when the user typed spaces or invalid characters (e.g. "DRC Bot" -> "DRC-Bot").
pub fn suggest_name(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for c in raw.trim().chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
            prev_dash = c == '-';
        } else if c.is_whitespace() && !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 24 { break }
    }
    let clean = out.trim_end_matches('-').to_string();
    if crate::bots::rpc::name_ok(&clean) { clean } else { String::new() }
}

/// The screen's `newBot` object: None while the form is shut.
pub fn new_bot(session: &Value) -> Option<Value> {
    let agents = super::keys::picker_agents(None);
    new_bot_with(session, None, &agents)
}
/// `new_bot` enriched with the hub's detected models and per-model thinking effort levels.
pub fn new_bot_with(session: &Value, models_info: Option<&Value>, agents: &Value) -> Option<Value> {
    if !on(session, "@bnew") { return None }
    let cur = draft(session, "@bnew.provider");
    let cur_p = if PROVIDERS.contains(&cur) { cur } else { "claude" };
    let cur_model = draft(session, "@bnew.model");
    let cur_effort = draft(session, "@bnew.effort");
    let cur_daily = draft(session, "@bnew.daily_usd");
    let cur_tok = draft(session, "@bnew.daily_tokens");
    let cur_loop = draft(session, "@bnew.max_turns");
    let models: Vec<Value> = agents[cur_p]["models"].as_array().into_iter().flatten().map(|m| {
        let v = s(m, "value");
        json!({"label": m["label"], "value": v, "note": m["note"], "on": v == cur_model})
    }).collect();
    let efforts: Vec<Value> = super::keys::model_efforts(models_info, cur_p, cur_model).into_iter().map(|e| {
        json!({"label": if e.is_empty() { "Auto" } else { e }, "value": e, "on": e == cur_effort})
    }).collect();
    let name = draft(session, "@f.name");
    let err = draft(session, "@f.berr");
    let suggested = if !err.is_empty() && !crate::bots::rpc::name_ok(name.trim()) { suggest_name(name) } else { String::new() };
    Some(json!({
        "hint": "Name",
        "name": name,
        "persona": draft(session, "@f.persona"),
        "error": err,
        "suggestedName": suggested,
        "provider": cur_p,
        "model": cur_model,
        "effort": cur_effort,
        "dailyUsd": cur_daily,
        "dailyTokens": cur_tok,
        "maxTurns10m": cur_loop,
        "providers": PROVIDERS.iter().map(|p| json!({"label": provider_name(p), "provider": p, "on": *p == cur_p, "ok": agents[*p]["ok"] != false})).collect::<Vec<_>>(),
        "models": models,
        "efforts": efforts,
    }))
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
    fn sess(d: Value) -> Value { json!({"rid": 5, "drafts": d}) }
    #[test] fn the_new_bot_form_opens_takes_fields_and_creates() {
        let st = State::default();
        let o = act(&st, "h", &sess(json!({})), "bot-new", "").unwrap();
        let mut s = sess(json!({})); crate::session::patch::merge(&mut s, &o.patch);
        assert!(new_bot(&s).is_some() && new_room(&st, "h", &s).is_none());
        for (k, v) in [("name", "Rex"), ("persona", "dog"), ("provider", "codex")] { let o = act(&st, "h", &s, "bfield", &format!("{k}\u{1f}{v}")).unwrap(); crate::session::patch::merge(&mut s, &o.patch); }
        let nb = new_bot(&s).unwrap(); assert_eq!(nb["name"], "Rex");
        let labels: Vec<&str> = nb["providers"].as_array().unwrap().iter().map(|p| p["label"].as_str().unwrap()).collect();
        assert_eq!(labels, ["Claude Code", "Codex", "Grok Build", "Muse Code", "Antigravity", "OpenCode", "Pi", "Oh My Pi"], "names, not ids"); assert!(nb["providers"].as_array().unwrap().iter().any(|p| p["provider"] == "codex" && p["on"] == true));
        let o = act(&st, "h", &s, "bot-create", "").unwrap();
        let req: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!((req["m"].as_str(), req["p"]["name"].as_str(), req["p"]["provider"].as_str(), req["id"].as_u64()), (Some("bots.create"), Some("Rex"), Some("codex"), Some(5)));
        crate::session::patch::merge(&mut s, &o.patch); assert!(new_bot(&s).is_none() && s["rid"] == 6);
    }
    #[test] fn a_name_the_hub_would_refuse_keeps_the_form_and_says_the_rule() {
        let st = State::default();
        let mut s = sess(json!({"@bnew": "1", "@f.name": "Librarian Keeps", "@f.persona": "tidy", "@bnew.provider": "claude"}));
        let o = act(&st, "h", &s, "bot-create", "").unwrap();
        assert!(o.cmds.is_empty(), "nothing is asked of the hub");
        crate::session::patch::merge(&mut s, &o.patch);
        let nb = new_bot(&s).expect("the form stays open");
        assert_eq!((nb["name"].as_str(), nb["persona"].as_str(), nb["error"].as_str()), (Some("Librarian Keeps"), Some("tidy"), Some(NAME_RULE)));
        // typing a new name takes the line away; a good one is created and the form shuts
        let o = act(&st, "h", &s, "bfield", "name\u{1f}Librarian").unwrap(); crate::session::patch::merge(&mut s, &o.patch);
        assert_eq!(new_bot(&s).unwrap()["error"], "");
        let o = act(&st, "h", &s, "bot-create", "").unwrap(); assert_eq!(o.cmds.len(), 1);
        crate::session::patch::merge(&mut s, &o.patch); assert!(new_bot(&s).is_none());
        let long = "x".repeat(25); let s2 = sess(json!({"@bnew": "1", "@f.name": long}));
        assert!(act(&st, "h", &s2, "bot-create", "").unwrap().cmds.is_empty(), "25 letters are one too many");
    }
    #[test] fn a_room_needs_a_member_and_a_blank_name_is_room() {
        let st = State::default(); let mut s = sess(json!({"@rnew": "1"}));
        assert!(act(&st, "h", &s, "room-save", "").unwrap().cmds.is_empty());
        for id in ["h|b1", "h|b2", "h|b1"] { let o = act(&st, "h", &s, "room-pick", id).unwrap(); crate::session::patch::merge(&mut s, &o.patch); }
        let o = act(&st, "h", &s, "room-save", "").unwrap();
        let req: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!((req["m"].as_str(), req["p"]["name"].as_str(), req["p"]["members"].as_str()), (Some("bots.room"), Some("room"), Some("b2")));
    }
    #[test] fn a_routine_is_filled_saved_as_cron_or_at() {
        let page = json!({"routines": [{"id": "o1", "name": "tidy", "cron": "0 9 * * *", "prompt": "tidy up"}]});
        let mut s = sess(json!({}));
        let o = routine_act(&page, "b1", "h", &s, "routine-edit", "o1").unwrap(); crate::session::patch::merge(&mut s, &o.patch);
        // the schedule opens in the words its row shows, and those words are sent back as the schedule
        let f = routine_form(&s); assert_eq!((f["open"].as_bool(), f["name"].as_str(), f["cron"].as_str(), f["hint"].as_str()), (Some(true), Some("tidy"), Some("daily at 09:00"), Some("daily at 09:00")));
        let o = routine_act(&page, "b1", "h", &s, "routine-save", "").unwrap();
        let req: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!((req["m"].as_str(), req["p"]["routine"].as_str(), req["p"]["cron"].as_str(), req["p"]["at"].is_null()), (Some("bots.routine"), Some("o1"), Some("daily at 09:00"), true));
        assert_eq!(crate::bots::clock::Cron::text("daily at 09:00"), "0 9 * * *");
        // a cron line with no words of its own, or words that would read as another schedule, opens as the line
        for (cron, shown) in [("*/20 * * * *", "every 20 minutes"), ("0 * * * *", "hourly"), ("0 */1 * * *", "hourly"), ("0 */2 * * *", "every 2 hours"), ("0 8 * * 1-5", "weekdays at 08:00"), ("30 * * * *", "30 * * * *"), ("0 8 1 * *", "0 8 1 * *")] {
            let page = json!({"routines": [{"id": "o1", "name": "tidy", "cron": cron, "prompt": "p"}]}); let mut s = sess(json!({}));
            let o = routine_act(&page, "b1", "h", &s, "routine-edit", "o1").unwrap(); crate::session::patch::merge(&mut s, &o.patch); assert_eq!(routine_form(&s)["cron"], shown, "{cron}");
        }
        crate::session::patch::merge(&mut s, &o.patch); assert_eq!(routine_form(&s)["open"], true, "the form waits for the hub's answer");
        let mut s = sess(json!({"@onew": "1", "@f.ocron": "2030-01-01T09:00"}));
        let o = routine_act(&page, "b1", "h", &s, "routine-save", "").unwrap(); crate::session::patch::merge(&mut s, &o.patch);
        let req: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!((req["p"]["at"].as_str(), req["p"]["cron"].is_null(), req["p"]["name"].as_str()), (Some("2030-01-01T09:00"), true, Some("routine")));
        assert!(routine_act(&page, "b1", "h", &sess(json!({"@onew": "1"})), "routine-save", "").unwrap().cmds.is_empty());
    }
    /// A routine saved with a time the hub cannot read: the hub's own reason lands on the form, which stays open; a good save closes it.
    #[test] fn a_failed_routine_save_shows_the_hubs_reason_on_the_form() {
        use crate::session::pages::apply_reads;
        let st = State::default(); let facts = crate::session::dispatch::StateFacts(&st);
        let page = json!({"routines": []});
        let mut s = json!({"sel": "t1", "rid": 5, "drafts": {"@onew": "1", "@f.oname": "x", "@f.ocron": "banana", "@f.oprompt": "p"}, "info": {}});
        let o = routine_act(&page, "b1", "h", &s, "routine-save", "").unwrap(); crate::session::patch::merge(&mut s, &o.patch);
        let sent: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap();
        let why = match crate::bots::routines::plan(&crate::bots::clock::Zones { settings: &Default::default() }, 1_000_000, "UTC", "", sent["p"]["at"].as_str().unwrap(), None) { crate::bots::routines::Pick::Bad(w) => w, p => panic!("{p:?}") };
        let id = sent["id"].as_u64().unwrap();
        apply_reads(&facts, "h", &mut s, &[json!({"kind": "history.refs", "method": "bots.routine", "id": id, "ok": false, "result": {}, "error": why})]);
        let f = routine_form(&s); assert_eq!(f["open"], true); assert_eq!(f["error"], json!(why)); assert!(why.contains("can't read that time"));
        s["drafts"]["@f.ocron"] = json!("daily 09:30");
        let o = routine_act(&page, "b1", "h", &s, "routine-save", "").unwrap(); crate::session::patch::merge(&mut s, &o.patch);
        assert_eq!(routine_form(&s)["error"], "", "a new save clears the old reason");
        let id = serde_json::from_str::<Value>(o.cmds[0]["text"].as_str().unwrap()).unwrap()["id"].as_u64().unwrap();
        apply_reads(&facts, "h", &mut s, &[json!({"kind": "history.refs", "method": "bots.routine", "id": id, "ok": true, "result": {}})]);
        assert_eq!(routine_form(&s)["open"], false);
    }
    #[test] fn a_bot_or_room_just_made_opens_once_the_hub_has_it() {
        use crate::session::pages::apply_reads;
        let mut st = State::default();
        st.apply_line(r#"{"$":"BotSet","id":"b1","thread":"t9","name":"Scout","color":"","at":1}"#);
        st.apply_line(r#"{"$":"RoomSet","id":"r5-1","name":"bench","members":"b1","at":5}"#);
        st.apply_line(r#"{"$":"RoomSet","id":"r9-2","name":"bench","members":"b1","at":9}"#);
        let facts = crate::session::dispatch::StateFacts(&st);
        let mut s = sess(json!({"@bnew": "1", "@f.name": "Scout", "@bnew.provider": "claude"})); s["sel"] = json!("t1");
        let o = act(&st, "h", &s, "bot-create", "").unwrap(); crate::session::patch::merge(&mut s, &o.patch);
        let id = serde_json::from_str::<Value>(o.cmds[0]["text"].as_str().unwrap()).unwrap()["id"].as_u64().unwrap();
        apply_reads(&facts, "h", &mut s, &[json!({"kind": "history.refs", "method": "bots.create", "id": id, "ok": true, "result": {}})]);
        assert_eq!(crate::present::screen::go_made(&st, &mut s), Some(json!({"kind": "bot", "id": "b1"})));
        assert_eq!(crate::present::screen::go_made(&st, &mut s), None, "once");
        // a room: the newest of that name; a refused one goes nowhere
        let mut s = sess(json!({"@rnew": "1", "@f.rname": "bench", "@rnew.members": "b1"})); s["sel"] = json!("t1");
        let o = act(&st, "h", &s, "room-save", "").unwrap(); crate::session::patch::merge(&mut s, &o.patch);
        let id = serde_json::from_str::<Value>(o.cmds[0]["text"].as_str().unwrap()).unwrap()["id"].as_u64().unwrap();
        apply_reads(&facts, "h", &mut s, &[json!({"kind": "history.refs", "method": "bots.room", "id": id, "ok": true, "result": {}})]);
        assert_eq!(crate::present::screen::go_made(&st, &mut s), Some(json!({"kind": "room", "id": "r9-2"})));
        let mut s = sess(json!({"@bnew": "1", "@f.name": "Kit", "@bnew.provider": "claude"})); s["sel"] = json!("t1");
        let o = act(&st, "h", &s, "bot-create", "").unwrap(); crate::session::patch::merge(&mut s, &o.patch);
        let id = serde_json::from_str::<Value>(o.cmds[0]["text"].as_str().unwrap()).unwrap()["id"].as_u64().unwrap();
        apply_reads(&facts, "h", &mut s, &[json!({"kind": "history.refs", "method": "bots.create", "id": id, "ok": false, "result": {}, "error": "no"})]);
        assert_eq!(crate::present::screen::go_made(&st, &mut s), None);
    }
    #[test] fn typing_the_when_again_takes_the_refusal_away() {
        let st = State::default(); let s = sess(json!({"@onew": "1", "@f.oerr": "I can't read that schedule."}));
        let o = act(&st, "h", &s, "bfield", "ocron\u{1f}daily 09:00").unwrap(); assert_eq!(o.patch["drafts"]["@f.oerr"], "");
    }
    #[test] fn a_form_action_with_no_form_open_is_not_ours() {
        let st = State::default(); assert!(act(&st, "h", &sess(json!({})), "bot-create", "").is_none() && act(&st, "h", &sess(json!({})), "form-close", "x").is_none());
    }
    /// The rename box's typing is kept as its draft: a refused `bfield title` showed "Not ready yet. Try again." on every key.
    #[test] fn the_rename_box_typing_is_a_draft() {
        let st = State::default(); let s = sess(json!({}));
        let o = act(&st, "h", &s, "bfield", "title\u{1f}mechanical new rev").expect("taken");
        assert_eq!(o.patch, json!({"drafts": {"@f.title": "mechanical new rev"}})); assert!(o.cmds.is_empty());
        assert!(act(&st, "h", &s, "bfield", "nosuchfield\u{1f}x").is_none(), "other names stay refused here");
    }
    #[test] fn new_bot_form_carries_model_effort_and_guardrail_defaults() {
        let st = State::default();
        let mut s = sess(json!({}));
        let o = act(&st, "h", &s, "bot-new", "").unwrap();
        crate::session::patch::merge(&mut s, &o.patch);
        let nb = new_bot(&s).unwrap();
        assert_eq!(nb["dailyUsd"], "5");
        assert_eq!(nb["dailyTokens"], "2M");
        assert_eq!(nb["maxTurns10m"], "15");
        for (k, v) in [("name", "DRC-Bot"), ("provider", "antigravity"), ("bmodel", "gemini-4-neon"), ("beffort", "xhigh"), ("bdaily", "10"), ("btokcap", "5M"), ("bloop", "30")] {
            let o = act(&st, "h", &s, "bfield", &format!("{k}\u{1f}{v}")).unwrap();
            crate::session::patch::merge(&mut s, &o.patch);
        }
        let o = act(&st, "h", &s, "bot-create", "").unwrap();
        let req: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(req["m"], "bots.create");
        assert_eq!(req["p"]["provider"], "antigravity");
        assert_eq!(req["p"]["model"], "gemini-4-neon");
        assert_eq!(req["p"]["effort"], "xhigh");
        assert_eq!(req["p"]["daily_usd"], "10");
        assert_eq!(req["p"]["daily_tokens"], "5M");
        assert_eq!(req["p"]["max_turns_10m"], "30");
        assert_eq!(suggest_name("DRC Bot  v2"), "DRC-Bot-v2");
    }
}
