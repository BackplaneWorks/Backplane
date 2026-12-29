//! The uberbot in setup: the last step asks for its name (`@f.obubername`, from `bfield`; `@ob.uber.err` is the last refusal) and shows its
//! cat with the colours (`@ob.uber.color`, `@ob.uber.look`, the presses `ob-uber`); finishing setup makes it, or changes the one there, and
//! `ob-skip-bot` ends setup without one. The cat row (`cat_row`: name, colours, Different cat) is also a bot's own Settings tab's (bots/api.rs
//! `catpick`, presses `bot-cat` in present/screen.rs) and Create Uberbot's (botforms.rs), drawn as one control by native/gpui/src/screens/catpick.rs.
use super::onboard::{draft, Ask, Facts};
use crate::bots::cat;
use crate::state::State;
use serde_json::{json, Value};

/// The name an uberbot gets when the person gave none. The name box starts empty on a home with no uberbot (its hint asks for a name): the
/// person names their own, and only a box left blank, or a skip, falls back to this. A bot already made keeps the name it has.
pub const DEFAULT_NAME: &str = "Assistant";
/// The default name, then the next ones to try when a bot already has it: Assistant, Assistant2, Assistant3...
pub fn default_names() -> impl Iterator<Item = String> { (1u32..).map(|n| if n == 1 { DEFAULT_NAME.to_string() } else { format!("{DEFAULT_NAME}{n}") }) }
/// The default name that no bot of this home has.
pub fn free_default(st: &State) -> String {
    default_names().find(|n| !st.bots_nav.values().any(|b| b.name.eq_ignore_ascii_case(n))).unwrap_or_else(|| DEFAULT_NAME.to_string())
}

/// The cat control. `field`/`name`: the name box and its text; `look`: a picked look, None for the name's; `color` "#rrggbb" or "";
/// `act`: the action its presses send, with values `color\u{1f}#rrggbb` (or empty: the coat's own), `custom`, `shuffle`, `auto`, `go`;
/// `go`: the label of a button that saves the name (None: there is none, the step's Next does it); `spawn`: the bot that just arrived.
pub fn cat_row(field: &str, custom: &str, name: &str, custom_text: &str, look: Option<u64>, color: &str, act: &str, go: Option<&str>, spawn: &str) -> Value {
    let presets: Vec<Value> = cat::PRESETS.iter().map(|(n, c)| json!({"name": n, "color": cat::color_hex(*c)})).collect();
    json!({"kind": "cat", "label": "Name", "note": "", "act": act, "look": look, "color": color, "presets": presets, "picked": look.is_some(),
        "fields": [{"name": field, "hint": "Name", "secret": false, "value": name}, {"name": custom, "hint": "#rrggbb", "secret": false, "value": custom_text}],
        "go": go.map(|g| json!({"label": g})), "spawn": spawn,
        "words": {"color": "Colour", "own": "Its own", "custom": "Custom", "use": "Use", "shuffle": "Different cat", "auto": "The name's cat"}})
}

/// Whether a name may be a bot's: well formed and free (its own bot, `me`, may keep it in any case).
pub fn name_problem(st: &State, name: &str, me: Option<&str>) -> Option<String> {
    if !crate::bots::rpc::name_ok(name) { return Some("Use 1 to 24 letters, digits, - or _.".into()) }
    let taken = st.bots_nav.iter().any(|(id, b)| Some(id.as_str()) != me && b.name.eq_ignore_ascii_case(name));
    taken.then(|| format!("A bot named {name} already exists."))
}

fn uber<'a>(f: &'a Facts) -> Option<(&'a str, &'a crate::state::BotNav)> {
    let u = f.st.settings.get("uber.bot").map(String::as_str).unwrap_or("");
    f.st.bots_nav.get_key_value(u).map(|(k, b)| (k.as_str(), b))
}
/// The name box's text: what was typed in this view, else the uberbot's own name, else nothing (the hint shows).
pub fn typed(f: &Facts, session: &Value) -> String {
    if session["drafts"]["@f.obubername"].is_string() { draft(session, "@f.obubername").to_string() } else { uber(f).map_or(String::new(), |(_, b)| b.name.clone()) }
}
/// The cat shown in this view: the look picked (None: the name's) and the colour ("" the coat's own), else those the uberbot has.
fn picked(f: &Facts, session: &Value) -> (Option<u64>, String) {
    let b = uber(f).map(|(_, b)| b);
    let look = match draft(session, "@ob.uber.look") { "" => b.filter(|b| !b.auto).map(|b| b.look), l => l.parse().ok() };
    let color = if session["drafts"]["@ob.uber.color"].is_string() { draft(session, "@ob.uber.color").to_string() } else { b.map_or(String::new(), |b| b.color.clone()) };
    (look, color)
}
/// The last step's cat with its name box and colours.
pub fn setup_cat(f: &Facts, session: &Value) -> Value {
    let (look, color) = picked(f, session);
    let mut r = cat_row("obubername", "obubercustom", &typed(f, session), draft(session, "@f.obubercustom"), look, &color, "ob-uber", None, "");
    r["blank"] = json!(free_default(f.st)); r["fields"][0]["hint"] = json!(DEFAULT_NAME);
    r
}
/// A press on a cat row that keeps its picks in drafts: the drafts it changes, `<key>.color` and `<key>.look`. `look`: the one shown now.
/// `custom` reads the colour it carries, else `typed`. Err: what is wrong with the colour typed.
pub fn cat_press(key: &str, look: u64, typed: &str, value: &str) -> Option<Result<Value, String>> {
    let (k, v) = value.split_once('\u{1f}').unwrap_or((value, ""));
    Some(match k {
        "color" if v.is_empty() => Ok(json!({format!("{key}.color"): ""})),
        "color" | "custom" => match cat::parse_color(if v.is_empty() { typed } else { v }) {
            Some(c) => Ok(json!({format!("{key}.color"): cat::color_hex(c)})),
            None => Err("Type a colour like #6fb3f2.".into()),
        },
        "shuffle" => Ok(json!({format!("{key}.look"): cat::shuffled(look).to_string()})),
        "auto" => Ok(json!({format!("{key}.look"): "auto"})),
        _ => return None,
    })
}
/// `ob-uber`: a press on the last step's cat.
pub fn press(f: &Facts, session: &Value, value: &str) -> Option<Value> {
    let name = Some(typed(f, session)).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| free_default(f.st));
    let look = picked(f, session).0.unwrap_or_else(|| cat::look_of(&name));
    Some(match cat_press("@ob.uber", look, draft(session, "@f.obubercustom"), value)? {
        Ok(mut d) => { d["@ob.uber.err"] = json!(""); json!({"drafts": d}) }
        Err(e) => json!({"drafts": {"@ob.uber.err": e}}),
    })
}
/// Finishing setup: the uberbot is there under the name typed, or `free_default` for a box left blank; with the colour and
/// look picked. One made before is changed when another name, colour or look was, and keeps the rest. Err(patch) when the name cannot be a bot's: the step stays, and says why at the box.
pub fn ensure_on_finish(f: &Facts, session: &Value, ask: &mut Ask) -> Result<(), Value> {
    let name = typed(f, session).trim().to_string();
    let (look, color) = picked(f, session);
    let refused = |e: String| json!({"drafts": {"@ob.uber.err": e}});
    match uber(f) {
        None => {
            let name = if name.is_empty() { free_default(f.st) } else { name };
            if let Some(e) = name_problem(f.st, &name, None) { return Err(refused(e)) }
            let mut p = json!({"name": name, "uber": true, "color": color});
            if let Some(l) = look { p["look"] = json!(l); }
            ask.send("bots.create", p);
        }
        Some((id, b)) => {
            // a box emptied is no rename
            let name = if name.is_empty() { b.name.clone() } else { name };
            if b.name == name && b.color == color && look == (!b.auto).then_some(b.look) { return Ok(()) }
            if b.name != name { if let Some(e) = name_problem(f.st, &name, Some(id)) { return Err(refused(e)) } }
            let mut p = json!({"bot": id, "name": name, "color": color});
            match look { Some(l) => p["look"] = json!(l), None => p["auto"] = json!(true) }
            ask.send("bots.edit", p);
        }
    }
    Ok(())
}
