//! The uberbot in setup: the last step asks only for its name (`@f.obubername`, from `bfield`; `@ob.uber.err` is the last refusal), and
//! finishing setup makes it, or renames the one there. The cat row (`cat_row`: name, colours, Different cat) is the bot's own Settings
//! tab's (bots/api.rs `catpick`, presses `bot-cat` in present/screen.rs), drawn as one control by native/gpui/src/screens/catpick.rs.
use super::onboard::{draft, Ask, Facts};
use crate::bots::cat;
use serde_json::{json, Value};

/// The name an uberbot gets when the person gave none. The name box starts empty on a home with no uberbot (its hint asks for a name): the
/// person names their own, and only a box left blank, or a skip, falls back to this. A bot already made keeps the name it has.
pub const DEFAULT_NAME: &str = "Assistant";
/// The default name, then the next ones to try when a bot already has it: Assistant, Assistant2, Assistant3...
pub fn default_names() -> impl Iterator<Item = String> { (1u32..).map(|n| if n == 1 { DEFAULT_NAME.to_string() } else { format!("{DEFAULT_NAME}{n}") }) }
/// The default name that no bot of this home has.
pub fn free_default(f: &Facts) -> String {
    default_names().find(|n| !f.st.bots_nav.values().any(|b| b.name.eq_ignore_ascii_case(n))).unwrap_or_else(|| DEFAULT_NAME.to_string())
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
pub fn name_problem(f: &Facts, name: &str, me: Option<&str>) -> Option<String> {
    if !crate::bots::rpc::name_ok(name) { return Some("Use 1 to 24 letters, digits, - or _.".into()) }
    let taken = f.st.bots_nav.iter().any(|(id, b)| Some(id.as_str()) != me && b.name.eq_ignore_ascii_case(name));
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
/// Finishing setup: the uberbot is there under the name typed, or `free_default` for a box left blank; one made before is renamed when
/// another name was typed, and keeps its look. Err(patch) when the name cannot be a bot's: the step stays, and says why at the box.
pub fn ensure_on_finish(f: &Facts, session: &Value, ask: &mut Ask) -> Result<(), Value> {
    let name = typed(f, session).trim().to_string();
    let refused = |e: String| json!({"drafts": {"@ob.uber.err": e}});
    match uber(f) {
        None => {
            let name = if name.is_empty() { free_default(f) } else { name };
            if let Some(e) = name_problem(f, &name, None) { return Err(refused(e)) }
            ask.send("bots.create", json!({"name": name, "uber": true, "color": ""}));
        }
        // a box emptied is no rename
        Some((id, b)) if !name.is_empty() && b.name != name => {
            if let Some(e) = name_problem(f, &name, Some(id)) { return Err(refused(e)) }
            let mut p = json!({"bot": id, "name": name, "color": b.color});
            if b.auto { p["auto"] = json!(true) } else { p["look"] = json!(b.look) }
            ask.send("bots.edit", p);
        }
        Some(_) => {}
    }
    Ok(())
}
