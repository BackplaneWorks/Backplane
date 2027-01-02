//! Settings, Machines: the rows every client draws (the desktop through the presenter, the phones through `machines.page`) and
//! what a press does (`machines.page.act`). Rows are `{label, note, buttons:[{label, action, value, on}], fields?:[{name, hint,
//! secret, value}], tone?}`, voice.page's shape. Linked machines, requests to answer, machines found (suggestions: never trusted),
//! pair a machine (address + code), make a code. The data is `Peering::page_data`; the rows are a pure function of it.
use super::{peering::Peering, sign};
use crate::hub::Hub;
use serde_json::{json, Value};
use std::sync::Arc;

fn btn(label: &str, action: &str, value: &str, on: bool) -> Value { json!({"label": label, "action": action, "value": value, "on": on}) }
fn row(label: &str, note: &str, buttons: Vec<Value>) -> Value { json!({"label": label, "note": note, "buttons": buttons}) }
/// How long a code or a request still works, in words: whole minutes, "under a minute" at the end (a count of seconds read as a stopwatch).
pub fn left_words(secs: u64) -> String { if secs < 60 { "under a minute left".into() } else { format!("{} min left", (secs + 30) / 60) } }
fn field(name: &str, hint: &str, value: &str) -> Value { json!({"name": name, "hint": hint, "secret": false, "value": value}) }
fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }

/// A section's heading: a label alone. Clients that know `head` draw it as one; the others draw a row with only a label, which reads the same.
pub fn head(label: &str) -> Value { json!({"label": label, "note": "", "buttons": [], "head": true}) }
/// A step of a machine's set-up list: `step` is "done" or "todo"; a done one is also toned ok for a client that does not know `step`.
fn step(done: bool, label: &str, note: &str, buttons: Vec<Value>) -> Value {
    let mut r = row(label, note, buttons); r["step"] = json!(if done { "done" } else { "todo" }); if done { r["tone"] = json!("ok") } r
}
fn parsed(info: &Value, k: &str) -> Value { info[k].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null) }

/// Everything the Machines page is drawn from. `d`: `Peering::page_data`; `info`: the hub's info (the sign-in panel and summaries, the move, the
/// Cloud VM and Backplane Enterprise views); `uber`: this hub holds the uberbot; `home_at`: the setting `home.at`; `hidden`: the machines whose
/// set-up list the person put away (`machine.steps.hide.<id>`).
pub struct Facts<'a> { pub d: &'a Value, pub info: &'a Value, pub uber: bool, pub home_at: &'a str, pub stays_on: bool, pub hidden: Vec<String>,
    /// the uberbot's name ("" when this hub cannot say), and the linked machines it may run builds and tools on (`tools_allowed`)
    pub bot: &'a str, pub tools: Vec<String> }
/// Whether the bot may run builds and tools on a linked machine, from the settings alone: the person's answer (`bot.tools.<id>`: "allow" or
/// "skip", the two values present/prompts.rs writes and net/rpc.rs enforces), and with no answer what `bot_tools_allowed` says.
pub fn tools_allowed(get: &dyn Fn(&str) -> String, id: &str) -> bool {
    match get(&format!("bot.tools.{id}")).as_str() { "allow" => true, "skip" => false, _ => get(crate::present::fleet::prompts::BOT_TOOLS_GATE_KEY) != "1" }
}
/// Under a paired machine, on the hub the bot lives on: whether the bot may run builds and tools there, and the press that changes it. It is
/// the place the second-machine prompt's hint and the refusal line name ("Settings, Machines").
fn tools_row(l: &Value, f: &Facts) -> Option<Value> {
    let (id, name, bot) = (s(l, "id"), s(l, "name"), f.bot);
    let at: Value = serde_json::from_str(f.home_at).unwrap_or(Value::Null);
    if !f.uber || bot.is_empty() || !s(&at, "link").is_empty() || s(l, "state") != "paired" { return None }
    let mut x = if f.tools.iter().any(|t| t == id) {
        row(&format!("{bot} can run builds and tools on {name}"), "", vec![btn("Stop allowing", "machine-tools-stop", id, false)])
    } else {
        row(&format!("{bot} cannot run builds and tools on {name}"), "", vec![btn("Allow", "machine-tools-allow", id, false)])
    };
    x["sub"] = json!(true);
    // (which machine it speaks of: the browser's mirror says the sentence under that machine, without the button)
    x["tools"] = json!(id);
    Some(x)
}
/// The setting that puts a machine's set-up list away.
pub fn hide_key(id: &str) -> String { format!("machine.steps.hide.{id}") }

/// What a linked machine is, in the page's words: a Cloud VM (the always-on one this computer made, or the one Backplane Enterprise's bridge
/// reaches) or a computer. (A machine "reached over its own link" is the computer behind a Cloud VM's door, seen from that VM: a computer.)
/// Pre-parsed JSON fields from `info` and `home_at`, computed once per `page()` / `mirror_now_with_presence()`
/// so `setup_rows`, `linked_rows`, `is_cloud`, and `mirror` do not re-parse the same JSON strings 10-20x per call.
struct ParsedInfo {
    at: Value,
    aon: Value,
    ent: Value,
    sums: Value,
    panel: Value,
    mv: Value,
}
impl ParsedInfo {
    fn from(info: &Value, home_at: &str) -> Self {
        Self {
            at: if home_at.is_empty() { Value::Null } else { serde_json::from_str(home_at).unwrap_or(Value::Null) },
            aon: parsed(info, "alwayson"),
            ent: parsed(info, "enterprise"),
            sums: parsed(info, "signin.summary"),
            panel: crate::present::signin_there::of(info),
            mv: parsed(info, "home.move"),
        }
    }
}
pub(crate) fn is_cloud_parsed(l: &Value, aon: &Value, ent: &Value) -> bool {
    let listeners = ent["bridges"].as_array().into_iter().flatten().chain(std::iter::once(&ent["bridge"]));
    (!s(l, "id").is_empty() && s(&aon["boat"], "link") == s(l, "id"))
        || listeners.map(|b| s(b, "peerListen")).any(|listen| !listen.is_empty() && super::machines::hostport(s(l, "url")) == super::machines::hostport(listen))
}
pub fn is_cloud(l: &Value, info: &Value) -> bool {
    let (aon, ent) = (parsed(info, "alwayson"), parsed(info, "enterprise"));
    is_cloud_parsed(l, &aon, &ent)
}
/// What a machine's agents are, in words, from its summary (settings/accounts_there.rs `summary_of`). `signed`: at least one is signed in;
/// `known`: the machine has answered; `uber`: whether the uberbot's own provider (`uber_id`) is signed in there (None: it cannot say, or the
/// machine has not answered), with that provider's name.
pub struct Agents { pub note: String, pub signed: bool, pub known: bool, pub uber: Option<bool>, pub uber_title: String }
pub fn agents_note(name: &str, sum: &Value, uber_id: &str) -> Agents {
    let list = |f: &dyn Fn(&Value) -> bool| sum["providers"].as_array().into_iter().flatten().filter(|p| f(p)).map(|p| s(p, "title")).collect::<Vec<_>>().join(", ");
    let uber_id = if uber_id.is_empty() { "claude" } else { crate::settings::agent_versions::program(uber_id) };
    let up = sum["providers"].as_array().into_iter().flatten().find(|p| s(p, "id") == uber_id);
    let uber_title = up.map_or_else(|| crate::settings::accounts_there::provider(uber_id).map_or(uber_id, |p| p.title).to_string(), |p| s(p, "title").to_string());
    if sum["known"] != true {
        return Agents { note: if s(sum, "error").is_empty() { format!("Checking which agents are installed and signed in on {name}.") } else { format!("Could not ask {name} which agents are signed in.\n{}", s(sum, "error")) }, signed: false, known: false, uber: None, uber_title }
    }
    let synced = |p: &Value| s(p, "id") == "claude" && sum["synced"] == true;
    let is_yes = |p: &Value| p["installed"] == true && (s(p, "signed") == "yes" || synced(p));
    let yes = list(&is_yes);
    let no = list(&|p| p["installed"] == true && s(p, "signed") == "no" && !synced(p));
    let maybe = list(&|p| p["installed"] == true && s(p, "signed") != "yes" && s(p, "signed") != "no" && !synced(p));
    let mut v = vec![];
    if sum["synced"] == true { v.push("Claude uses your synced account. Other agent sign-ins belong to this machine.".to_string()); }
    if !yes.is_empty() { v.push(format!("Signed in: {yes}.")) }
    if !no.is_empty() { v.push(format!("Not signed in yet: {no}.")) }
    // (the ones that cannot say are named only when nothing else is known: beside Claude's and Codex's answers they are noise)
    if v.is_empty() && !maybe.is_empty() { v.push(format!("Installed, sign-in not checked: {maybe}.")) }
    if v.is_empty() { v.push(format!("No agent is installed on {name} yet. Install and sign in from here.")) }
    let uber = match up { Some(p) if is_yes(p) => Some(true), Some(p) if p["installed"] != true || s(p, "signed") == "no" => Some(false), Some(_) => None, None => Some(false) };
    Agents { note: v.join("\n"), signed: !yes.is_empty(), known: true, uber, uber_title }
}
/// The page's data with what only the hub knows of the machines: this computer's name (`me`) and, on each linked machine, `away` while its
/// link does not answer, `unlisted` while it says it no longer has this link.
pub fn with_presence(hub: &Hub, mut d: Value) -> Value {
    d["me"] = json!(hub.mirrors().here());
    if let Some(l) = hub.info_now()[REMOVE_ASK].as_str().and_then(|id| d["linked"].as_array_mut()?.iter_mut().find(|l| s(l, "id") == id)) { l["logins"] = json!(hub.accounts.get().map_or(0, |m| m.shared())) }
    if let Some(out) = super::farsend::global() {
        d["unsent"] = json!(out.returned());
        // what the question before a Remove counts
        if let Some(l) = hub.info_now()[REMOVE_ASK].as_str().and_then(|id| d["linked"].as_array_mut()?.iter_mut().find(|l| s(l, "id") == id)) { let id = s(l, "id").to_string(); l["waiting"] = json!(out.waiting(&id)); l["working"] = json!(hub.mirrors().working(&id)) }
    }
    for l in d["linked"].as_array_mut().into_iter().flatten() { if hub.mirrors().away_since(s(l, "id")).is_some() { l["away"] = json!(true) } if hub.mirrors().unlisted(s(l, "id")) {
        l["unlisted"] = json!(true);
        // the logins that came from it work on here: shown with where they are from, and only the person removes one
        l["itsLogins"] = hub.accounts.get().map_or(json!([]), |m| m.shared_by(s(l, "id")).into_iter().map(|(id, label, busy)| json!({"id": id, "label": label, "busy": busy})).collect());
    } }
    d
}
/// A machine's sign-in panel as this page draws it, under the row that opened it: that row has the Close, so the panel's head has none.
fn panel_rows(id: &str, info: &Value) -> Vec<Value> {
    let mut r = crate::present::signin_there::rows(id, info);
    if let Some(b) = r.first_mut().and_then(|x| x["buttons"].as_array_mut()) { b.retain(|b| s(b, "action") != "machine-signin-close") }
    // `sub`: drawn as the body of the row above (indented, with a rule down its left)
    for x in &mut r { x["sub"] = json!(true) }
    r
}
fn setup_rows_parsed(l: &Value, f: &Facts, pi: &ParsedInfo) -> Vec<Value> {
    let (id, name) = (s(l, "id"), s(l, "name"));
    let at = &pi.at;
    let lives = s(at, "link") == id;
    // the uberbot already lives on another machine: this one is not where it goes
    if s(l, "state") != "paired" || l["unlisted"] == true || f.hidden.iter().any(|h| h == id) || (!s(at, "link").is_empty() && !lives) { return vec![] }
    // the machine the uberbot lives on does not answer: no list saying it is all set up, in green, under the line saying it cannot be reached
    if lives && l["away"] == true { return vec![] }
    let sums = &pi.sums;
    let Agents { note: _, signed, known, uber, uber_title } = agents_note(name, &sums[id], s(sums, "@uber"));
    let provider = crate::settings::agent_versions::program(if s(sums,"@uber").is_empty() { "claude" } else { s(sums,"@uber") });
    let installed = known.then(|| sums[id]["providers"].as_array().and_then(|ps| ps.iter().find(|p| s(p,"id")==provider)).and_then(|p| p["installed"].as_bool())).flatten();
    let online = l["away"] != true;
    let fix = |done: Option<bool>| if online && done != Some(true) { vec![btn("Manage sign-ins","machine-signin-open",id,false)] } else { vec![] };
    let readiness = json!({"linked":true,"online":online,"provider":provider,"providerInstalled":installed,"providerSignedIn":uber,
        "checks":[{"label":"Machine connected","done":online,"buttons":[]},
            {"label":format!("{uber_title} installed"),"done":installed,"buttons":fix(installed)},
            {"label":format!("{uber_title} signed in"),"done":uber,"buttons":fix(uber)}],
        "moves":["Always-on assistant","Bots and routines","Reminders and phone alerts"],"stays":["Projects and repositories","KiCad and hardware"]});
    // all done: one closing row says so, until the person puts it away
    if uber == Some(true) && lives {
        let mut done = step(true, &format!("{name} is set up"), &format!("Your agents are signed in on {name} and Uberbot runs there, also while this computer sleeps."), vec![btn("Done", "machine-steps-hide", id, false)]);
        done["readiness"] = readiness;
        done["buttons"].as_array_mut().unwrap().push(btn("Move back","machine-home","back",false));
        done["note"] = json!(format!("Uberbot runs on {name}. Move back returns Uberbot and its routines to this computer."));
        done["phase"] = json!("moved");
        return vec![done]
    }
    let open = s(&pi.panel, "link") == id;
    let what = if is_cloud_parsed(l, &pi.aon, &pi.ent) { "Cloud VM" } else { "computer" };
    let mut intro = row(&format!("Set up {name}"), &format!("{name} is a {what} of yours. Pair it, sign in your agents, then choose where Uberbot runs."), vec![]);
    intro["intro"] = json!(true);
    let mut r = vec![intro, step(true, &format!("1. Paired with {name}"), "Its threads and projects show in your sidebar, and you can start threads there.", vec![])];
    let required = match uber {
        Some(true) => format!("{uber_title} is signed in for Uberbot."),
        Some(false) => format!("Uberbot needs {uber_title} signed in on {name}."),
        None => format!("Checking {uber_title} sign-in for Uberbot on {name}."),
    };
    let mut agent_status = format!("{required} Other provider sign-ins are optional.");
    if !s(&sums[id],"error").is_empty() { agent_status.push_str(&format!("\n{}", s(&sums[id],"error"))); }
    r.push(step(uber == Some(true), &format!("2. Sign in your agents on {name}"), &agent_status,
        { let mut b = vec![if open { btn("Close", "machine-signin-close", id, false) } else { btn(if uber == Some(true) { "Manage sign-ins" } else { "Sign in agents" }, "machine-signin-open", id, uber != Some(true)) }];
          // it did not answer (after the hub's own tries): ask it again from here
          if !s(&sums[id], "error").is_empty() && sums[id]["known"] != true { b.push(btn("Check again", "machine-steps-check", id, false)) } b }));
    if open { r.extend(panel_rows(id, f.info)) }
    let mv = &pi.mv;
    let err = pi.aon["move_err"].as_str().unwrap_or("");
    let mut m = step(lives, &format!("3. Move Uberbot to {name}"), "You can move it back at any time.",
        vec![btn(&format!("Move Uberbot to {name}"), "alwayson-move", id, signed && uber == Some(true)), btn("Not now", "machine-steps-hide", id, false)]);
    if lives { m["label"] = json!(format!("3. Uberbot runs on {name}")); m["note"] = json!("Bots, routines, reminders and phone alerts run there too."); m["buttons"] = json!([]); }
    // the uberbot runs on one provider, and could not answer on a machine not signed in to it: the move waits for step 2 (a provider that
    // cannot say whether it is signed in does not hold it back; the move's own check there has the last word)
    else if (uber == Some(false) || !known) && s(mv, "state") != "moving" {
        let why = if known { format!("Uberbot runs on {uber_title}. Sign in {uber_title} on {name} first (step 2).") } else { format!("Waiting for {name} to say which agents are signed in.") };
        m["note"] = json!(format!("{why}\n{}", s(&m, "note"))); m["buttons"] = json!([btn("Not now", "machine-steps-hide", id, false)]);
    }
    else { match s(mv, "state") {
        _ if !err.is_empty() => { m["note"] = json!(format!("The move did not start: {err}")); m["tone"] = json!("bad"); }
        // (a move back says so in words: its step word and the name of the machine it leaves read "Moving now: back hub-b")
        "moving" if s(mv, "step") == "back" => { m["note"] = json!("Moving back to this computer now."); m["buttons"] = json!([]); }
        "moving" => { m["note"] = json!(format!("Moving now: {}", [s(mv, "step"), s(mv, "note")].join(" ").trim())); m["buttons"] = json!([]); }
        "failed" => {
            m["note"] = json!(format!("The move did not finish: {}\nNothing was lost: Uberbot still runs on this computer.", s(mv, "note")));
            m["tone"] = json!("bad");
            if mv["replace_needed"] == true && (s(mv, "link").is_empty() || s(mv, "link") == id) {
                m["buttons"] = json!([btn(&format!("Replace and move to {name}"), "alwayson-move-replace", id, true), btn("Not now", "machine-steps-hide", id, false)]);
            }
        }
        _ => {}
    } }
    m["readiness"] = readiness;
    m["phase"] = json!(if lives { "moved" } else if s(mv,"state") == "moving" { "moving" }
        else if m["tone"] == "bad" { "failed" } else if l["away"] == true { "offline" }
        else if uber == Some(true) { "ready" } else { "checking" });
    if l["away"] == true && !lives && s(mv,"state") != "moving" {
        m["note"] = json!(format!("Waiting for {name} to reconnect before moving Uberbot."));
        m["buttons"] = json!([btn("Not now","machine-steps-hide",id,false)]);
    } else if m["phase"] == "ready" {
        m["note"] = json!(format!("{uber_title} is ready on {name}.\n{}", s(&m,"note")));
    }
    if let Some(w) = super::homemove::warn_note(mv) { if !lives { let mut x = row("Not signed in there yet", &w, vec![]); x["tone"] = json!("warn"); r.push(m); r.push(x); return r } }
    r.push(m);
    r
}

fn linked_rows_parsed(f: &Facts, pi: &ParsedInfo, setup_flags: Option<&[bool]>) -> Vec<Value> {
    let mut r = vec![];
    let at = &pi.at;
    let panel = s(&pi.panel, "link");
    let sums = &pi.sums;
    for (idx, l) in f.d["linked"].as_array().into_iter().flatten().enumerate() {
        let (id, name) = (s(l, "id"), s(l, "name"));
        let cloud = is_cloud_parsed(l, &pi.aon, &pi.ent);
        let setting_up = setup_flags.and_then(|fs| fs.get(idx).copied()).unwrap_or_else(|| !setup_rows_parsed(l, f, pi).is_empty());
        let (mut note, mut b) = match s(l, "state") {
            // one of the owner's machines: its agents can be signed in from here (present/signin_there.rs)
            "paired" if l["unlisted"] == true => (format!("{}\n{name} no longer lists this computer. Nothing here was deleted. Remove it here too, or pair the two again.", if cloud { "Cloud VM" } else { "Computer" }), vec![btn("Remove", "machine-remove-ask", id, false)]),
            "paired" => {
                // (eight sentences, each one in the catalogs)
                let mut n = format!("{} · {}{}", if cloud { "Cloud VM" } else { "Computer" }, if l["away"] == true { "Not answering right now" } else { "Connected" }, if s(at, "link") == id { " · Uberbot runs here" } else { "" });
                // (while its set-up list is up, the list says what its agents are)
                // a machine that does not answer: its agents cannot be checked or signed in from here, and the row says so in place of the button
                let away = l["away"] == true;
                if away { n.push('\n'); n.push_str(&format!("Its agents cannot be checked or signed in while {name} does not answer.")) }
                else if !setting_up { n.push('\n'); n.push_str(&agents_note(name, &sums[id], s(sums, "@uber")).note) }
                (n, if setting_up || away { vec![] } else if panel == id { vec![btn("Close", "machine-signin-close", id, false)] } else { vec![crate::present::signin_there::open_button(id)] })
            }
            "no" => ("Linked, but marked as not yours: nothing of yours is shared with it.".to_string(), vec![btn("It is mine", "machine-mine", id, false)]),
            _ => ("Not paired: nobody approved this link. Confirm it is yours, or pair again with a code.".to_string(), vec![btn("It is mine", "machine-mine", id, false)]),
        };
        let shown = if super::peering::over_link(s(l, "url")) { "reached over its own secure link" } else { s(l, "url") };
        let tech = [s(l, "versionLabel"), shown].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
        if !tech.is_empty() { note.push('\n'); note.push_str(&tech) }
        let older = l["older"].as_bool().unwrap_or(false);
        if older { note.push_str("\nOlder version: update it for newer features.") }
        // a paired machine's Remove is under Advanced (`remove_rows`): beside Sign in agents it was one slip from unlinking a machine in use
        if s(l, "state") == "paired" && l["away"] != true && l["unlisted"] != true { let mut terminal = btn("Open terminal", "machine-terminal-open", id, false); terminal["machineName"] = json!(name); b.push(terminal); }
        if s(l, "state") != "paired" { b.push(btn("Remove", "machine-remove", id, false)) }
        let mut x = row(name, &note, b);
        x["machine"] = json!(id);
        let asked = if l["unlisted"] == true { remove_question(l, f, pi) } else { None };
        if s(l, "state") == "unpaired" || older || l["unlisted"] == true || (l["away"] == true && s(l, "state") == "paired") { x["tone"] = json!("warn") }
        r.push(x);
        for a in l["itsLogins"].as_array().into_iter().flatten() {
            let mut y = row(&format!("Claude login: {}", s(a, "label")), &format!("It came from {name}, which removed this computer. It works here until you remove it.{}", if a["busy"] == true { "\nAn agent is using it now. Stop that agent before you remove the login." } else { "" }), vec![btn("Remove", "machine-login-remove", s(a, "id"), false)]);
            y["sub"] = json!(true); y["tone"] = json!("warn"); y["removing"] = json!(true);
            r.push(y);
        }
        r.extend(asked);
        if panel == id && !setting_up { r.extend(panel_rows(id, f.info)) }
        r.extend(tools_row(l, f));
    }
    r
}

/// Unlinking a paired machine, rarely needed: a row each, with what it does. The press asks first (`remove_question`).
fn remove_rows(f: &Facts, pi: &ParsedInfo) -> Vec<Value> {
    f.d["linked"].as_array().into_iter().flatten().filter(|l| s(l, "state") == "paired" && l["unlisted"] != true).flat_map(|l| {
        let name = s(l, "name");
        let x = row(&format!("Remove {name}"), &format!("Its threads, bots and projects leave your sidebar. Nothing on {name} is deleted."), vec![btn("Remove", "machine-remove-ask", s(l, "id"), false)]);
        std::iter::once(x).chain(remove_question(l, f, pi)).map(|mut x| { x["adv"] = json!(true); x })
    }).collect()
}
/// The link whose Remove was pressed and waits for the second press (this hub's info, never the log).
const REMOVE_ASK: &str = "machine.remove.ask";
/// The question under a machine's Remove. The assistant living there comes first: removed, that copy goes on by itself, and nothing here can stop it.
/// It is never forbidden: a machine can be lost or broken.
fn remove_question(l: &Value, f: &Facts, pi: &ParsedInfo) -> Option<Value> {
    let (id, name) = (s(l, "id"), s(l, "name"));
    if id.is_empty() || f.info[REMOVE_ASK] != id { return None }
    let cancel = btn("Cancel", "machine-remove-cancel", id, false);
    let mut x = if s(&pi.at, "link") != id { row(&format!("Remove {name}?"), "", vec![btn("Remove", "machine-remove", id, true), cancel]) }
        else if l["away"] == true || l["unlisted"] == true { row(&format!("Remove {name}?"), &format!("Uberbot lives on {name}, which cannot be reached to move it back. Its copy there goes on by itself, and once you reclaim Uberbot here, routines may run on both machines."), vec![btn("Remove anyway", "machine-remove", id, false), cancel]) }
        else { row(&format!("Remove {name}?"), &format!("Uberbot lives on {name}. Move it back first: if you remove {name} now, its copy there goes on by itself, and once you reclaim Uberbot here, routines may run on both machines."), vec![btn("Move back", "machine-home", "back", true), btn("Remove anyway", "machine-remove", id, false), cancel]) };
    let (waiting, working) = (l["waiting"].as_u64().unwrap_or(0), l["working"].as_u64().unwrap_or(0));
    let more = [
        match waiting { 0 => String::new(), 1 => format!("1 message waits for {name}. It will not be sent; you get it back on this page."), n => format!("{n} messages wait for {name}. They will not be sent; you get them back on this page.") },
        match working { 0 => String::new(), 1 => format!("1 agent is working on {name}. It goes on there, and you cannot stop it from here any more."), n => format!("{n} agents are working on {name}. They go on there, and you cannot stop them from here any more.") },
        if l["logins"].as_u64().unwrap_or(0) == 0 { String::new() } else { format!("{name} keeps the Claude login shared from here. To end it there, end that login at the provider.") },
    ];
    x["note"] = json!([s(&x, "note"), &more[0], &more[1], &more[2]].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n"));
    x["sub"] = json!(true); x["tone"] = json!("warn"); x["removing"] = json!(true);
    Some(x)
}

/// The Fleet Update card (kind "fleet-update"): one-click "Update all machines & providers" with live per-machine × per-provider matrix.
/// Returned whenever `info["fleet.update"]` is published (always on a live hub).
pub fn fleet_update_row(f: &Facts) -> Option<Value> {
    let raw = f.info["fleet.update"].as_str()?;
    let snap: Value = serde_json::from_str(raw).ok()?;
    let running = snap["running"].as_bool().unwrap_or(false);
    let linked_count = f.d["linked"].as_array().map_or(0, |a| a.iter().filter(|l| s(l, "state") == "paired" && l["unlisted"] != true).count());
    let summary = &snap["summary"];
    let failed = summary["failed"].as_u64().unwrap_or(0);
    let note = if running {
        let done = summary["doneItems"].as_u64().unwrap_or(0);
        let total = summary["totalItems"].as_u64().unwrap_or(0);
        let online = summary["onlineMachines"].as_u64().unwrap_or(1);
        let wait = summary["waitingIdle"].as_u64().unwrap_or(0);
        if total > 0 && (done > 0 || total > online) {
            if wait > 0 {
                format!("{done} of {total} done · {wait} waiting for idle")
            } else {
                format!("{done} of {total} done")
            }
        } else {
            "Checking machines & providers…".into()
        }
    } else if snap["finishedAt"].as_u64().unwrap_or(0) > 0 {
        let fin = snap["finishedAt"].as_u64().unwrap_or(0);
        let start = snap["startedAt"].as_u64().unwrap_or(fin);
        let dur = fin.saturating_sub(start);
        let now_s = crate::hub::now_ms() / 1000;
        let ago = crate::update::fleet::format_ago(now_s, fin);
        let mut parts = vec![format!("Finished {ago} · took {dur}\u{00A0}s")];
        let u = summary["updated"].as_u64().unwrap_or(0);
        let ok = summary["upToDate"].as_u64().unwrap_or(0);
        let wait = summary["waitingIdle"].as_u64().unwrap_or(0);
        let off = summary["offlineMachines"].as_u64().unwrap_or(0);
        let managed = summary["managedElsewhere"].as_u64().unwrap_or(0);
        let manual = summary["manual"].as_u64().unwrap_or(0);
        if u > 0 { parts.push(format!("{u}\u{00A0}updated")); }
        if ok > 0 { parts.push(format!("{ok}\u{00A0}up to date")); }
        if wait > 0 { parts.push(format!("{wait}\u{00A0}waiting for idle")); }
        if off > 0 { parts.push(format!("{off}\u{00A0}offline")); }
        if failed > 0 { parts.push(format!("{failed}\u{00A0}failed")); }
        if managed > 0 { parts.push(format!("{managed}\u{00A0}managed elsewhere")); }
        if manual > 0 { parts.push(format!("{manual}\u{00A0}manual")); }
        parts.join(" · ")
    } else if linked_count > 0 {
        format!("Update Backplane and installed AI providers across this computer and {linked_count} paired {}.", if linked_count == 1 { "machine" } else { "machines" })
    } else {
        "Update Backplane and all installed AI provider CLIs on this computer.".into()
    };
    let buttons = if running {
        vec![btn("Updating…", "fleet-update-start", "", true), btn("Cancel", "fleet-update-cancel", "", false)]
    } else if failed > 0 {
        vec![btn(&format!("Retry failed ({failed})"), "fleet-update-retry-failed", "", true), btn("Update all machines & providers", "fleet-update-start", "", false)]
    } else {
        vec![btn("Update all machines & providers", "fleet-update-start", "", true)]
    };
    let mut r = row("Fleet updates", &note, buttons);
    r["kind"] = json!("fleet-update");
    r["fleet"] = snap;
    Some(r)
}

/// The whole page, top to bottom: this computer in a sentence, requests to answer, each new machine's set-up list, the machines, the uberbot's
/// place, then the ways to add a machine. Rarely needed rows are marked by `present::settings::mark_adv`.
pub fn page(f: &Facts, draft: &dyn Fn(&str) -> String) -> Vec<Value> {
    let pi = ParsedInfo::from(f.info, f.home_at);
    page_parsed(f, &pi, draft, false)
}
fn page_parsed(f: &Facts, pi: &ParsedInfo, draft: &dyn Fn(&str) -> String, for_mirror: bool) -> Vec<Value> {
    let d = f.d;
    let linked = d["linked"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let at = &pi.at;
    let aon = &pi.aon;
    let made = !s(&aon["boat"], "id").is_empty() || aon["steps"].as_array().map_or(false, |a| !a.is_empty());
    let mut r = vec![];
    let home_away = !s(at, "link").is_empty() && linked.iter().any(|l| s(l, "id") == s(at, "link") && l["away"] == true);
    if !for_mirror {
        let mut top = row(&if s(d, "me").is_empty() { "This computer".to_string() } else { format!("This computer: {}", s(d, "me")) }, &if !s(at, "name").is_empty() { format!("Projects and hardware stay here; assistant runs on {}.", s(at, "name")) }
            else if linked.is_empty() && !made { "Everything runs locally. Add a Cloud VM or another computer below for always-on hosting.".to_string() }
            else { "Projects, hardware, and assistant currently run on this computer.".to_string() }, vec![]);
        top["intro"] = json!(true);
        // the machine that holds the uberbot does not answer: the page says that, once, and offers no move (nothing takes the home over while it is
        // away, docs/remote-architecture.md 9.7; the presence line says since when and what waits)
        if let Some(fleet_row) = fleet_update_row(f) { r.push(fleet_row); }
        if home_away { top["note"] = json!(format!("Projects stay here; assistant on {} is currently unreachable.", s(at, "name"))); }
        r.push(top);
        // the person's messages that waited for a machine when it was removed: their threads are not here any more
        for u in d["unsent"].as_array().into_iter().flatten() {
            let text = s(u, "text"); let short: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
            let mut x = row(&format!("Not sent to {}", s(u, "name")), &[s(u, "title"), &short].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n"), vec![btn("Copy", "copy", text, false), btn("Dismiss", "machine-unsent-dismiss", s(u, "msg"), false)]);
            x["tone"] = json!("warn"); r.push(x);
        }
        for q in d["requests"].as_array().into_iter().flatten() {
            r.push(row(&format!("{} wants to pair", s(q, "name")), &format!("{} · check code {} (it must match the one on that machine) · {}", s(q, "url"), s(q, "check"), left_words(q["left"].as_u64().unwrap_or(0))),
                vec![btn("Approve", "machine-approve", s(q, "id"), true), btn("Deny", "machine-deny", s(q, "id"), false)]));
        }
    }
    let mut setup_flags = Vec::with_capacity(linked.len());
    for l in linked {
        let sr = setup_rows_parsed(l, f, pi);
        setup_flags.push(!sr.is_empty());
        r.extend(sr);
    }
    // a home move cut short: its own rows, also when the other machine is linked no longer
    let switch: Value = serde_json::from_str(f.info["home.switch"].as_str().unwrap_or("")).unwrap_or(Value::Null);
    let switch_open = !for_mirror && !f.uber && f.home_at.is_empty() && !s(&switch, "link").is_empty();
    // taken back from a machine that is not linked any more: said also when it was the only one
    let left_behind = !for_mirror && { let rec = parsed(f.info, "home.reclaim"); let from = s(&rec, "from_link"); rec["dismissed"] != true && rec["demoted"] != true && !from.is_empty() && !linked.iter().any(|l| s(l, "id") == from) };
    if !linked.is_empty() || made || switch_open || !s(at, "name").is_empty() || left_behind {
        if !for_mirror { r.push(head("Your machines")); }
        r.extend(linked_rows_parsed(f, pi, Some(&setup_flags)));
        // the always-on Cloud VM this computer made: how it is, what it costs, Restart, Resize, Delete
        r.extend(super::alwayson::rows::cloud_rows(aon));
        if !for_mirror {
            let offer: Vec<&Value> = linked.iter().enumerate().filter(|(i, l)| s(l, "state") == "paired" && l["unlisted"] != true && !setup_flags[*i]).map(|(_, l)| l).collect();
            let home_rows = super::homemove::rows_with_fleet(
                f.uber,
                f.home_at,
                f.info["home.move"].as_str().unwrap_or(""),
                &json!(offer),
                f.info["home.preflight"].as_str().unwrap_or(""),
                f.info["home.reclaim"].as_str().unwrap_or(""),
                f.info["home.reclaim.confirm"].as_str().unwrap_or("") == "1",
                home_away,
                f.info["fleet.update"].as_str().unwrap_or(""),
                &|link| !linked.iter().any(|l| s(l, "id") == link && l["unlisted"] != true),
            );
            r.extend(if switch_open { super::homemove::open_switch_rows(&switch, f.info["home.reclaim.confirm"].as_str().unwrap_or("") == "1") } else { home_rows });
        }
    }
    if !for_mirror {
        // machines the linked ones are linked to: one press asks for a code through them, the person approves on that machine
        for v in d["via"].as_array().into_iter().flatten() {
            if linked.iter().any(|l| super::machines::hostport(s(l, "url")) == super::machines::hostport(s(v, "url"))) { continue }
            r.push(row(if s(v, "name").is_empty() { s(v, "url") } else { s(v, "name") }, &format!("{} · linked to {}, not to this computer yet. Pairing asks you to approve on that machine.", s(v, "url"), s(v, "via_name")),
                vec![btn("Pair", "machine-introduce", &format!("{}\u{1f}{}", s(v, "via"), s(v, "url")), true)]));
        }
    }
    if pi.ent["signedIn"] == true {
        if !for_mirror { r.push(head("Cloud Hubs")); }
        r.extend(super::enterprise_hub::rows(f.info, draft));
    }
    let add_at = r.len();
    if !for_mirror {
        r.push(head("Add a machine"));
    }
    if !made {
        // the price before the press that makes it, on the row that offers it and on Make it (the card the setup step draws: one card, every client)
        let mut cloud = super::alwayson::rows::new_cloud_rows(aon);
        if !for_mirror {
            if let Some(card) = crate::present::onboard_alwayson::cost_card_of(aon) {
                for x in &mut cloud { if s(x, "label") == "New always-on Cloud VM" || x["buttons"].as_array().into_iter().flatten().any(|b| s(b, "action") == "alwayson-make") { x["costCard"] = card.clone() } }
            }
        }
        r.extend(cloud);
    }
    if !for_mirror {
        // Enterprise sign-in lives on Settings → Enterprise (never duplicated on Machines).
        for x in d["found"].as_array().into_iter().flatten() {
            let mut y = row(s(x, "name"), &format!("{} · found on the network{}", s(x, "url"), if x["same_user"] == false { ", another account's" } else { "" }), vec![btn("Pair", "machine-pair", s(x, "url"), true)]);
            y["fields"] = json!([field("fcode", "Code from that machine", &draft("fcode"))]);
            r.push(y);
        }
        let mut p = row("Pair another computer", "", vec![btn("Pair", "machine-pair", "", false)]);
        p["fields"] = json!([field("maddr", "https://host:3787", &draft("maddr")), crate::present::settings::field_w("mcode", "Code", &draft("mcode"), 10)]);
        r.push(p);
    }
    // attempts made from here, under the form so the form does not move when one appears. One that ended in a link says nothing more: the
    // machine is in the list above, with its set-up list
    for o in d["outgoing"].as_array().into_iter().flatten() {
        let st = s(o, "status");
        // a pairing that never started says only its reason; one the other machine refused says so
        let failed = st.strip_prefix("failed: ");
        if !matches!(st, "waiting" | "connecting") && failed.is_none() && !st.starts_with("refused") { continue }
        let note = if st == "connecting" { "Connecting to the other machine…".to_string() } else if st == "waiting" { format!("Approve it on that machine. Check code {}.", s(o, "check")) } else { failed.unwrap_or(st).to_string() };
        let label = if s(o, "address").is_empty() { "Pairing".to_string() } else { format!("Pairing with {}", s(o, "address")) };
        let mut x = row(&label, &note, vec![]);
        x["step"] = json!("todo");
        x["pairing"] = json!(true);
        x["phase"] = json!(st.split(':').next().unwrap_or(st));
        if !matches!(st, "waiting" | "connecting") {
            x["tone"] = json!("bad");
            if !for_mirror && !s(o, "address").is_empty() {
                x["buttons"] = json!([btn("Retry pairing", "machine-pair", s(o,"address"), false)]);
                x["fields"] = json!([field("fcode", "New code from that machine", &draft("fcode"))]);
            }
        }
        r.push(x);
    }
    if !for_mirror {
        let c = &d["code"];
        r.push(if c.is_object() {
            let addrs: Vec<&str> = c["addresses"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let at = if addrs.is_empty() { s(c, "address").to_string() } else { addrs.join(" or ") };
            row("Code for this computer", &format!("{} · enter it with {} on the other machine · works once, {}. You approve its request here.", s(c, "code"), at, left_words(c["left"].as_u64().unwrap_or(0))), vec![btn("Make another", "machine-code", "", false)])
        } else { row("Let another machine pair with this one", "A one-time code.", vec![btn("Make a code", "machine-code", "", false)]) });
        if !linked.is_empty() {
            let mut x = row("Rename a machine", "The name agents and ~mentions use.", vec![btn("Rename", "machine-rename", "", false)]);
            x["fields"] = json!([field("rfrom", "Machine now called", &draft("rfrom")), field("rname", "New name", &draft("rname"))]);
            r.push(x);
        }
        // while a set-up list is up, its lit button is the page's one next thing to do: the ways to add another machine are all quiet
        if r.iter().any(|x| x["step"] == "todo") {
            for x in &mut r[add_at..] { for b in x["buttons"].as_array_mut().into_iter().flatten() { if matches!(s(b, "action"), "alwayson-login" | "enterprise-login" | "machine-pair" | "alwayson-make" | "machine-introduce" | "open-url") { b["on"] = json!(false) } } }
        }
        r.extend(remove_rows(f, pi));
        let mut stays = super::alwayson::rows::stays_on_row(f.stays_on, super::alwayson::other::under_systemd());
        stays["adv"] = json!(true);
        r.push(stays);
    }
    r
}
/// The page's facts as this hub has them now, for a caller with the hub and no presenter state (the phones' `machines.page`, the web's mirror).
pub async fn page_now(hub: &Arc<Hub>, p: &Peering) -> Vec<Value> {
    let (uber, (_, bot)) = match crate::bots::api::of(hub) {
        Some(b) => {
            let local = { let w = b.world_read().await; let u = w.uber_bot(); let n = if u.is_empty() { String::new() } else { w.bot(&u).map(|x| x.name.clone()).unwrap_or_default() }; (u, n) };
            if !local.0.is_empty() { (true, local) } else { (false, crate::bots::api::uber_named(hub).await) }
        }
        None => (false, crate::bots::api::uber_named(hub).await),
    };
    page_now_with_uber(hub, p, uber, &bot).await
}
pub(crate) async fn page_now_with_uber(hub: &Arc<Hub>, p: &Peering, uber: bool, bot: &str) -> Vec<Value> {
    let pd = p.page_data();
    let info = hub.info_arc();
    page_now_with_uber_and_data(hub, &pd, info.as_ref(), uber, bot).await
}
pub(crate) async fn page_now_with_uber_and_data(hub: &Arc<Hub>, page_data: &Value, info: &Value, uber: bool, bot: &str) -> Vec<Value> {
    let d = with_presence(hub, page_data.clone());
    let at = hub.setting_lean("home.at").await.unwrap_or_default();
    let mut hidden = vec![];
    for l in d["linked"].as_array().into_iter().flatten() { if hub.setting_lean(&hide_key(s(l, "id"))).await.is_some_and(|v| !v.is_empty()) { hidden.push(s(l, "id").to_string()) } }
    let stays_on = hub.setting_lean(super::alwayson::other::STAYS_ON).await.as_deref() == Some("on");
    let mut tools = vec![];
    for l in d["linked"].as_array().into_iter().flatten() { if crate::present::fleet::prompts::bot_tools_allowed(hub, s(l, "id")).await { tools.push(s(l, "id").to_string()) } }
    page(&Facts { d: &d, info, uber, home_at: &at, stays_on, hidden, bot, tools }, &|_| String::new())
}
/// Fast `mirror(&page_now_with_presence(...), page_data, info)` that parses `info` once and skips
/// building page-only rows (`fleet_update_row`, `found`, forms, `remove_rows`, `stays_on_row`) that `mirror` discards.
#[allow(clippy::too_many_arguments)]
pub(crate) fn mirror_now_with_presence(page_data: &Value, info: &Value, uber: bool, bot: &str, home_at: &str, stays_on: bool, hidden: Vec<String>, tools: Vec<String>) -> (Value, Value) {
    let pi = ParsedInfo::from(info, home_at);
    let f = Facts { d: page_data, info, uber, home_at, stays_on, hidden, bot, tools };
    let rows = page_parsed(&f, &pi, &|_| String::new(), true);
    mirror_parsed(&rows, page_data, &pi)
}
/// What a browser may see of the page (it is refused `machines.page`: data/webpolicy.rs): the set-up steps as words alone, and each linked
/// machine as a name, a kind and a line. No buttons, no fields, no address, no code.
pub fn mirror(rows: &[Value], d: &Value, info: &Value) -> (Value, Value) {
    let pi = ParsedInfo::from(info, "");
    mirror_parsed(rows, d, &pi)
}
fn mirror_parsed(rows: &[Value], d: &Value, pi: &ParsedInfo) -> (Value, Value) {
    let panel = &pi.panel;
    let mut steps: Vec<Value> = rows.iter().filter(|r| r["step"].is_string() || (r["intro"] == true && s(r, "label").starts_with("Set up "))).map(|r| {
        let mut o = json!({"label": s(r, "label"), "note": s(r, "note")});
        if r["vmId"].is_string() { o["note"] = json!("View Cloud Hub connection details in authorized Machines settings."); }
        if r["pairing"] == true {
            o["label"] = json!("1. Pair another machine");
            o["note"] = json!(match s(r,"phase") { "connecting" => "Connecting to the other machine.", "waiting" => "Waiting for approval on the other machine.", _ => "Pairing failed. A new pairing code is needed to retry." });
        }
        for k in ["step", "tone", "intro", "phase"] { if !r[k].is_null() { o[k] = r[k].clone() } }
        o
    }).collect();
    if let Some(machine) = d["linked"].as_array().into_iter().flatten().find(|l| s(l,"id") == s(panel,"link") && s(l,"state") == "paired") {
        let label = format!("2. Sign in your agents on {}", s(machine,"name"));
        if let Some(i) = steps.iter().position(|r| s(r,"label") == label) {
            let mut status = vec![json!({"label":"Claude on all your machines","note":"One browser approval can sign Claude in across linked machines.","sub":true,"phase":"sync"})];
            if !s(panel,"error").is_empty() { status.push(json!({"label":"Could not check agents","note":"Check the connection and try again.","sub":true,"phase":"failed","tone":"bad"})); }
            for p in panel["data"]["providers"].as_array().into_iter().flatten() {
                let Some(provider) = crate::settings::accounts_there::provider(s(p,"id")) else { continue };
                let (phase,note,tone) = match (s(&p["install"],"state"), p["session"]["running"] == true, s(p,"signed")) {
                    ("running",_,_) => ("installing","Installing on this machine.",""),
                    ("failed",_,_) => ("failed","Installation failed on this machine.","bad"),
                    (_,true,_) if !s(&p["session"],"code").is_empty() => ("device-code","Waiting for device-code approval on the desktop or phone.",""),
                    (_,true,_) => ("signing-in","Sign-in is in progress on this machine.",""),
                    (_,_,"yes") => ("signed-in","Signed in on this machine.","ok"),
                    _ if p["installed"] == true => ("installed","Installed on this machine.",""),
                    _ => ("absent","Available to install.",""),
                };
                status.push(json!({"provider":provider.id,"label":provider.title,"note":note,"sub":true,"phase":phase,"tone":tone}));
            }
            steps.splice(i+1..i+1, status);
        }
    }
    let machines: Vec<Value> = d["linked"].as_array().into_iter().flatten().map(|l| {
        let note = rows.iter().find(|r| s(r, "machine") == s(l, "id")).map(|r| s(r, "note").lines().next().unwrap_or("").to_string()).unwrap_or_default();
        let mut o = json!({"name": s(l, "name"), "kind": if is_cloud_parsed(l, &pi.aon, &pi.ent) { "Cloud VM" } else { "Computer" }, "note": note});
        if s(l,"state") == "paired" && l["away"] != true && l["unlisted"] != true { o["terminalLink"] = json!(s(l,"id")); }
        // whether the bot may run builds and tools there, as the sentence alone: the answer is changed on the computer or the phone
        if let Some(t) = rows.iter().find(|r| s(r, "tools") == s(l, "id") && !s(l, "id").is_empty()) { o["tools"] = json!(s(t, "label")) }
        o
    }).collect();
    (json!(steps), json!(machines))
}
/// The page from `Peering::page_data` alone (tests, and callers with nothing else to say): no uberbot, no Cloud VM, nothing put away.
#[cfg(test)]
pub fn rows(d: &Value, draft: &dyn Fn(&str) -> String) -> Vec<Value> {
    page(&Facts { d, info: &Value::Null, uber: false, home_at: "", stays_on: false, hidden: vec![], bot: "", tools: vec![] }, draft)
}

async fn ask_remove(hub: &Arc<Hub>, link: &str) { hub.set_info(REMOVE_ASK, link).await; hub.bump_views(); }
/// What a press does. `fields`: {maddr, mcode, fcode} as typed. Ok is the reply's extra (usually `{}`), Err the reason to show.
pub async fn act(p: &Arc<Peering>, hub: &Arc<Hub>, action: &str, value: &str, fields: &Value) -> Result<Value, String> {
    let f = |k: &str| fields[k].as_str().unwrap_or("").trim().to_string();
    // the question under Remove is answered, or something else was chosen in its place
    if matches!(action, "machine-remove" | "machine-remove-cancel" | "machine-home") { ask_remove(hub, "").await }
    match action {
        "machine-remove-cancel" => Ok(json!({})),
        // only a login that came from a machine which no longer lists this one: the others are removed in Accounts
        "machine-login-remove" => {
            let mgr = hub.accounts.get().cloned().ok_or("accounts are not running")?;
            let (kind, origin) = mgr.kind_of(value);
            if kind != crate::settings::accounts_io::SYNC || origin.is_empty() || !hub.mirrors().unlisted(&origin) { return Err("no such login".into()) }
            let r = mgr.request(&json!({"op": "remove", "profile": value})).await;
            hub.bump_views();
            match r["error"].as_str().unwrap_or("") { "" => Ok(json!({})), e => Err(e.into()) }
        }
        "machine-unsent-dismiss" => { if let Some(out) = super::farsend::global() { out.seen_returned(value)?; } hub.bump_views(); Ok(json!({})) }
        "machine-remove-ask" => {
            if !p.table.with(|t| t.peer(value).map_or(false, |r| !r.revoked)) { return Err("no such link".into()) }
            ask_remove(hub, value).await;
            Ok(json!({}))
        }
        "machine-code" => p.make_code().await,
        "machine-terminal-open" => Err("Update this client to open a terminal on the paired machine.".into()),
        a if a.starts_with("machine-signin") => crate::settings::accounts_there::act(hub, a, value, fields).await,
        // a masked box's Send on the sign-in panel: the typed text is in `fields` of this request only
        "secret-save" if crate::settings::accounts_there::is_save(value) => crate::settings::accounts_there::save(hub, value, fields).await,
        // the always-on rows on the phones' Machines page (their fields are addr and code)
        a if a.starts_with("alwayson-") => super::alwayson::act(hub, &super::alwayson::shared(), a, value, fields).await,
        a if a.starts_with("enterprise-") => {
            let sh = super::enterprise_hub::shared();
            let r = super::enterprise_hub::act(hub, &sh, a, value, fields).await;
            sh.publish(hub).await;
            r
        }
        "machine-home" => super::homemove::start(hub, value).await,
        "machine-home-replace" => super::homemove::start_with(hub, value, true).await,
        "machine-home-reclaim" => super::homemove::reclaim_as(hub, value).await,
        "machine-home-reclaim-ask" => super::homemove::set_reclaim_confirm(hub, true).await,
        "machine-home-reclaim-cancel" => super::homemove::set_reclaim_confirm(hub, false).await,
        "machine-home-reclaim-dismiss" => super::homemove::dismiss_reclaim_info(hub).await,
        "machine-home-cancel" => super::homemove::cancel(hub).await,
        "machine-home-dismiss" => Ok(super::homemove::dismiss(hub).await),
        "machine-home-preflight" => super::homemove::preflight(hub, value).await,
        "machine-enterprise-sync" => {
            super::enterprise_hub::push_to_link_checked(hub, value).await?;
            super::homemove::preflight(hub, value).await
        }
        // the set-up list of a machine put away ("Not now"); the Machines page opened: the linked machines are asked about their agents
        "machine-steps-hide" => { hub.commit(&json!({"$":"SettingSet","key":hide_key(value),"value":"1","at":crate::hub::now_ms() / 1000})).await.map_err(|e| format!("{e:#}"))?; Ok(json!({})) }
        // the bot may, or may no longer, run builds and tools on a linked machine: the two values the second-machine prompt writes
        "machine-tools-allow" | "machine-tools-stop" => {
            if !p.table.with(|t| t.peer(value).map_or(false, |r| !r.revoked)) { return Err("no such link".into()) }
            let v = if action == "machine-tools-allow" { "allow" } else { "skip" };
            hub.commit(&json!({"$":"SettingSet","key":format!("bot.tools.{value}"),"value":v,"at":crate::hub::now_ms() / 1000})).await.map_err(|e| format!("{e:#}"))?; Ok(json!({}))
        }
        "machine-steps-refresh" => {
            crate::settings::accounts_there::summarize_soon(hub, false);
            crate::settings::accounts_there::refresh_open_soon(hub);
            super::enterprise_hub::refresh_soon(hub);
            super::homemove::refresh_preflights_soon(hub);
            Ok(json!({}))
        }
        "machine-steps-check" => {
            crate::settings::accounts_there::summarize_soon(hub, true);
            crate::settings::accounts_there::refresh_open_soon(hub);
            super::homemove::refresh_preflights_soon(hub);
            Ok(json!({}))
        }
        "machine-approve" => p.approve(hub, value).await.map(|_| json!({})),
        "machine-deny" => p.deny(hub, value).await.map(|_| json!({})),
        "machine-remove" | "machine-mine" => {
            if !p.table.with(|t| t.peer(value).map_or(false, |r| !r.revoked)) { return Err("no such link".into()) }
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let ev = if action == "machine-remove" { json!({"$":"PeerSet","id":value,"name":"","url":"","revoked":true,"at":now}) } else { json!({"$":"SettingSet","key":format!("peer.own.{value}"),"value":"owner","at":now}) };
            let name = p.table.with(|t| t.peer(value).map(|r| r.name.clone()).unwrap_or_default());
            hub.commit(&ev).await.map_err(|e| format!("{e:#}"))?;
            // removed: its threads, bots and asks leave this machine's views now, and its mirror goes from the disk
            if action == "machine-remove" { p.unpeered(value); if let Some(out) = super::farsend::global() { super::farsend::unlinked(hub, out, value, &name).await } super::farsync::forget_link(hub, value, &name).await; }
            Ok(json!({}))
        }
        "machine-introduce" => {
            let (via, url) = value.split_once('\u{1f}').ok_or("which machine?")?;
            p.introduce(hub, via, url).await.map(|(id, check)| json!({"attempt": id, "check": check})).inspect_err(|e| p.pair_failed(url, e))
        }
        "machine-rename" => {
            let (from, to) = (f("rfrom"), f("rname"));
            let rows: Vec<(String, String)> = p.table.with(|t| t.live().into_iter().map(|x| (x.id, x.name)).collect());
            let Some(id) = rows.iter().find(|(i, n)| *i == from || crate::bots::mesh::word(n) == crate::bots::mesh::word(&from)).map(|r| r.0.clone()) else { return Err(format!("no linked machine is called {from}")) };
            let to = crate::net::botnet::clean(&to);
            crate::bots::mesh::name_free(&rows, &id, &to, &crate::net::botnet::name().await)?;
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            hub.commit(&json!({"$":"PeerSet","id":id,"name":to,"url":"","revoked":false,"at":now})).await.map_err(|e| format!("{e:#}"))?;
            Ok(json!({}))
        }
        "machine-pair" => {
            let (addr, code) = if value.is_empty() { (f("maddr"), f("mcode")) } else { (value.to_string(), f("fcode")) };
            if addr.starts_with("bp1:") || code.starts_with("bp1:") {
                let inv = if addr.starts_with("bp1:") { addr } else { code };
                let Some(i) = sign::invite_parse(&inv) else { p.pair_failed("", "not an invite"); return Err("not an invite".into()) };
                return p.join(hub, &i, "").await.map(|(_, n)| json!({"linked": n})).inspect_err(|e| p.pair_failed(&i.url, e));
            }
            // (the reason is also the reply's error; the page keeps it as a row because Settings shows no reply)
            p.pair_with(hub, &addr, &code).await.map(|(id, check)| json!({"attempt": id, "check": check})).inspect_err(|e| p.pair_failed(&addr, e))
        }
        "fleet-update-start" => {
            let Some(fl) = crate::update::fleet::of(hub) else { return Err("fleet updater is not running".into()) };
            let machines = (!value.is_empty()).then(|| vec![value.to_string()]);
            let (snap, deduped) = fl.start_fleet(hub, machines, None).await;
            Ok(json!({"state": snap, "deduped": deduped}))
        }
        "fleet-update-cancel" => {
            let Some(fl) = crate::update::fleet::of(hub) else { return Err("fleet updater is not running".into()) };
            let snap = fl.cancel_fleet(hub).await;
            Ok(json!({"state": snap}))
        }
        "fleet-update-retry-failed" => {
            let Some(fl) = crate::update::fleet::of(hub) else { return Err("fleet updater is not running".into()) };
            let cur = fl.snapshot(hub).await;
            let ms: Vec<String> = cur.machines.iter()
                .filter(|m| !m.online || m.state == "failed" || m.app.state == "failed" || m.providers.iter().any(|pr| pr.state == "failed"))
                .map(|m| m.id.clone())
                .collect();
            let ps: Vec<String> = cur.machines.iter()
                .flat_map(|m| m.providers.iter().filter(|pr| pr.state == "failed").map(|pr| pr.id.clone()))
                .collect();
            let (snap, deduped) = fl.start_fleet(
                hub,
                if ms.is_empty() { None } else { Some(ms) },
                if ps.is_empty() || cur.machines.iter().any(|m| !m.online || m.app.state == "failed") { None } else { Some(ps) },
            ).await;
            Ok(json!({"state": snap, "deduped": deduped}))
        }
        "fleet-update-retry" => {
            let Some(fl) = crate::update::fleet::of(hub) else { return Err("fleet updater is not running".into()) };
            let (machines, providers) = match value.split_once('\u{1f}') {
                Some((m, prov)) if !prov.is_empty() => (Some(vec![m.to_string()]), Some(vec![prov.to_string()])),
                Some((m, _)) if !m.is_empty() => (Some(vec![m.to_string()]), None),
                _ if !value.is_empty() => (Some(vec![value.to_string()]), None),
                _ => (None, None),
            };
            let (snap, deduped) = fl.start_fleet(hub, machines, providers).await;
            Ok(json!({"state": snap, "deduped": deduped}))
        }
        _ => Err("unknown action".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn labels(r: &[Value]) -> Vec<&str> { r.iter().map(|x| s(x, "label")).collect() }
    fn paired() -> Value { json!({"me": "desk", "linked": [{"id": "p1", "name": "cloud-vm", "url": "http://127.0.0.1:3796", "state": "paired"}]}) }
    /// (the info of a hub whose Backplane Enterprise bridge reaches the linked machine: a Cloud VM)
    fn inf(mut v: Value) -> Value { v["enterprise"] = json!(json!({"bridge": {"vmId": "vm-1", "peerListen": "http://127.0.0.1:3796", "status": "paired"}}).to_string()); v }
    fn facts<'a>(d: &'a Value, info: &'a Value, home_at: &'a str) -> Facts<'a> { Facts { d, info, uber: true, home_at, stays_on: false, hidden: vec![], bot: "", tools: vec![] } }
    #[test]
    fn a_pairing_that_ended_in_a_link_leaves_no_row_and_nothing_drawn_names_a_provider_or_a_home() {
        let mut d = paired();
        d["outgoing"] = json!([{"id": "o1", "address": "http://x:1", "check": "AB", "status": "linked: cloud-vm"}, {"id": "o2", "address": "http://y:1", "check": "CD", "status": "waiting"}, {"id": "o3", "address": "http://z:1", "check": "", "status": "failed: it does not answer"}]);
        let aon = json!({"key": false, "account": null, "sizes": [], "steps": [], "boat": null, "network": "public"}).to_string();
        let info = inf(json!({"alwayson": aon}));
        let rs = page(&facts(&d, &info, ""), &|_| String::new());
        assert!(!labels(&rs).contains(&"Pairing with http://x:1") && labels(&rs).contains(&"Pairing with http://y:1"));
        assert_eq!(rs.iter().find(|r| s(r, "label") == "Pairing with http://z:1").unwrap()["tone"], "bad");
        assert!(labels(&rs).contains(&"New always-on Cloud VM") && labels(&rs).contains(&"Connect a hosting account"));
        for r in &rs {
            let words = format!("{} {} {}", s(r, "label"), s(r, "note"), r["buttons"].as_array().into_iter().flatten().map(|b| s(b, "label")).collect::<Vec<_>>().join(" ")).to_lowercase();
            assert!(!words.contains("boat") && !words.replace("home server", "").contains("home") && !words.contains("cloud hub") && !words.contains("relay"), "{r}");
        }
    }
    #[test]
    fn a_machine_that_no_longer_lists_this_one_says_so_and_offers_only_its_removal() {
        let mut d = paired();
        d["linked"][0]["unlisted"] = json!(true);
        let info = inf(json!({}));
        let rs = page(&facts(&d, &info, ""), &|_| String::new());
        let at: Vec<&Value> = rs.iter().filter(|r| s(r, "machine") == "p1").collect();
        assert_eq!(at.len(), 1, "{at:?}");
        assert!(s(at[0], "note").contains("cloud-vm no longer lists this computer. Nothing here was deleted.") && !s(at[0], "note").contains("Connected"), "{}", at[0]);
        assert_eq!(at[0]["tone"], "warn");
        let acts: Vec<&str> = rs.iter().flat_map(|r| r["buttons"].as_array().into_iter().flatten()).filter(|b| s(b, "value") == "p1" || s(b, "id") == "p1").map(|b| s(b, "action")).collect();
        assert_eq!(acts, ["machine-remove-ask"], "{rs:?}");
        let (_, m) = mirror(&rs, &d, &info);
        assert!(m[0].get("terminalLink").is_none(), "{m}");
    }
    /// A login that came from a machine which removed this one is shown with where it is from. It stays until the person removes it, and nothing else can go this way.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_login_from_a_machine_that_removed_this_one_is_shown_and_only_the_person_removes_it() {
        use crate::settings::accounts_io::{Accounts, MemTokens};
        let n = crate::net::peering::tests::node_extra("mp-logins", false, false, None).await;
        let mgr = Arc::new(Accounts::open(&n.home, Arc::new(|p: &str| Ok(std::path::PathBuf::from(p)))));
        let vault = Arc::new(MemTokens::default()); mgr.set_tokens(vault.clone());
        assert!(n.hub.accounts.set(mgr.clone()).is_ok());
        let item = |id: &str| json!({"id": id, "label": "Work", "email": "w@example.com", "plan": "max", "token": format!("sk-ant-oat01-{}", id.repeat(3)), "madeAt": 1, "expiresAt": 2});
        let (from_p1, from_p2) = ("11111111-1111-4111-8111-111111111111", "22222222-2222-4222-8222-222222222222");
        assert_eq!((mgr.sync_in("p1", &[item(from_p1)]), mgr.sync_in("p2", &[item(from_p2)])), (Ok(1), Ok(1)));
        // the person's own, under the same name: a shared one and a plain one
        let mut own = vec![];
        for kind in ["sync", ""] { let r = mgr.request(&json!({"op": "add", "provider": "claude", "kind": kind, "label": "Work"})).await; assert_eq!(r["error"], "", "{r}"); own.push(s(&r, "made").to_string()); }
        let all = || { let t = mgr.snapshot(); [from_p1, from_p2, own[0].as_str(), own[1].as_str()].map(|id| t["profiles"].as_array().unwrap().iter().any(|p| p["id"] == id)) };
        let offered = || {
            let d = with_presence(&n.hub, json!({"linked": [{"id": "p1", "name": "box", "url": "http://x:1", "state": "paired"}, {"id": "p2", "name": "vm", "url": "http://y:1", "state": "paired"}]}));
            page(&facts(&d, &json!({}), ""), &|_| String::new()).into_iter().filter(|r| r["buttons"][0]["action"] == "machine-login-remove").collect::<Vec<_>>()
        };
        let press = |id: String| { let (p, h) = (n.p.clone(), n.hub.clone()); async move { act(&p, &h, "machine-login-remove", &id, &json!({})).await } };
        assert!(offered().is_empty(), "both still list this computer");
        assert!(press(from_p1.into()).await.is_err());
        n.hub.mirrors().set_unlisted("p1", true);
        let o = offered(); assert_eq!(o.len(), 1, "{o:?}");
        assert_eq!((s(&o[0], "label"), s(&o[0]["buttons"][0], "value")), ("Claude login: Work", from_p1));
        assert!(s(&o[0], "note").starts_with("It came from box, which removed this computer."), "{o:?}");
        assert_eq!(all(), [true; 4], "nothing goes by itself");
        for id in [from_p2, own[0].as_str(), own[1].as_str(), "x"] { assert!(press(id.into()).await.is_err(), "{id}") }
        assert_eq!(all(), [true; 4]);
        press(from_p1.into()).await.unwrap();
        assert_eq!(all(), [false, true, true, true], "the person removed that one");
        assert_eq!(vault.0.lock().unwrap().keys().cloned().collect::<Vec<_>>(), [from_p2], "and its token went with it");
        assert!(offered().is_empty());
    }
    /// Remove asks. Where the assistant lives there, the question says so, with Move back first while that machine answers; it never forbids.
    #[test]
    fn remove_asks_and_names_the_assistant_that_lives_there() {
        let acts = |r: &Value| r["buttons"].as_array().into_iter().flatten().map(|b| s(b, "action").to_string()).collect::<Vec<_>>();
        let asked = |home_at: &str, set: &[&str], ask: &str| {
            let mut d = paired(); for k in set { d["linked"][0][*k] = json!(true) }
            let info = inf(json!({"machine.remove.ask": ask}));
            page(&facts(&d, &info, home_at), &|_| String::new())
        };
        let question = |rs: &[Value]| rs.iter().find(|r| s(r, "label") == "Remove cloud-vm?").cloned();
        let home = json!({"link": "p1", "name": "cloud-vm", "at": 1}).to_string();
        for ask in ["", "p2"] {
            let rs = asked(&home, &[], ask);
            assert!(question(&rs).is_none());
            assert!(!rs.iter().any(|r| acts(r).iter().any(|a| a == "machine-remove")), "no press removes at once: {rs:?}");
            assert!(rs.iter().any(|r| acts(r) == ["machine-remove-ask"]));
        }
        assert_eq!(acts(&question(&asked("", &[], "p1")).unwrap()), ["machine-remove", "machine-remove-cancel"]);
        let q = question(&asked(&home, &[], "p1")).unwrap();
        assert_eq!(acts(&q), ["machine-home", "machine-remove", "machine-remove-cancel"]);
        assert!(s(&q, "note").starts_with("Uberbot lives on cloud-vm. Move it back first") && q["buttons"][0]["value"] == "back" && q["buttons"][0]["on"] == true && q["buttons"][1]["on"] == false, "{q}");
        // what waits for it and what works there, counted
        let count = |waiting: u64, working: u64| {
            let mut d = paired(); d["linked"][0]["waiting"] = json!(waiting); d["linked"][0]["working"] = json!(working);
            let info = inf(json!({"machine.remove.ask": "p1"}));
            s(&question(&page(&facts(&d, &info, ""), &|_| String::new())).unwrap(), "note").to_string()
        };
        assert_eq!(count(0, 0), "");
        assert!(count(1, 0).starts_with("1 message waits for cloud-vm.") && !count(1, 0).contains("working"));
        assert!(count(3, 2).starts_with("3 messages wait for cloud-vm.") && count(3, 2).contains("\n2 agents are working on cloud-vm."));
        // a login shared from here stays there, whether or not that machine answers
        for k in ["x", "away"] {
            let mut d = paired(); d["linked"][0]["logins"] = json!(1); d["linked"][0][k] = json!(true);
            let info = inf(json!({"machine.remove.ask": "p1"}));
            let q = question(&page(&facts(&d, &info, ""), &|_| String::new())).unwrap();
            assert_eq!(s(&q, "note"), "cloud-vm keeps the Claude login shared from here. To end it there, end that login at the provider.");
        }
        for gone in ["away", "unlisted"] {
            let q = question(&asked(&home, &[gone], "p1")).unwrap();
            assert_eq!(acts(&q), ["machine-remove", "machine-remove-cancel"], "{gone}");
            assert!(s(&q, "note").contains("goes on by itself") && s(&q, "note").contains("routines may run on both machines"), "{q}");
        }
    }
    #[test]
    fn a_message_a_removed_machine_never_got_is_listed_with_its_whole_text_to_copy() {
        let text = format!("first\nline {}", "x".repeat(400));
        let d = json!({"me": "desk", "linked": [], "unsent": [{"msg": "m1", "name": "box", "title": "Layout", "text": text}]});
        let rs = page(&facts(&d, &Value::Null, ""), &|_| String::new());
        let r = rs.iter().find(|r| s(r, "label") == "Not sent to box").unwrap();
        assert!(s(r, "note").starts_with("Layout\nfirst line x") && s(r, "note").len() < 320, "{r}");
        assert_eq!((s(&r["buttons"][0], "value"), s(&r["buttons"][1], "action"), s(&r["buttons"][1], "value")), (text.as_str(), "machine-unsent-dismiss", "m1"));
    }
    /// A holder that is not linked any more: no promise that its copy will be stopped, before the reclaim and after it.
    #[test]
    fn reclaiming_from_a_removed_machine_promises_no_stop_of_its_copy() {
        let home = json!({"link": "p9", "name": "old-box", "at": 1}).to_string();
        let info = inf(json!({"home.reclaim.confirm": "1"}));
        let words = |home_at: &str, d: &Value, info: &Value| page(&facts(d, info, home_at), &|_| String::new()).iter().map(|r| s(r, "note").to_string()).collect::<Vec<_>>().join("\n");
        let mut d = paired();
        let gone = words(&home, &d, &info);
        assert!(gone.contains("old-box, which is no longer linked") && gone.contains("cannot be stopped from here") && !gone.contains("stopped automatically"), "{gone}");
        let rec = json!({"epoch": 2, "from_link": "p9", "from_name": "old-box"}).to_string();
        let after = words("", &d, &inf(json!({"home.reclaim": rec})));
        assert!(after.contains("cannot be stopped from here") && !after.contains("stopped automatically"), "{after}");
        // it was the only machine: the note is there all the same, until it is dismissed
        let alone = json!({"me": "desk", "linked": []});
        assert!(words("", &alone, &inf(json!({"home.reclaim": rec}))).contains("cannot be stopped from here"));
        assert!(!words("", &alone, &inf(json!({}))).contains("cannot be stopped from here"));
        d["linked"][0]["id"] = json!("p9");
        let linked = words(&home, &d, &info) + &words("", &d, &inf(json!({"home.reclaim": rec})));
        assert!(!linked.contains("cannot be stopped from here") && linked.matches("stopped automatically").count() == 2, "{linked}");
    }
    #[test]
    fn browser_machine_status_omits_codes_urls_accounts_and_raw_output() {
        let mut d = paired();
        d["outgoing"] = json!([{"address":"private-address","check":"private-code","status":"waiting"}]);
        let info = inf(json!({"signin.there":json!({"link":"p1","data":{"providers":[
            {"id":"codex","session":{"running":true,"code":"TEST-1234","url":"https://auth.openai.com/codex/device","lines":["private-line"]},"who":"private-account"},
            {"id":"agy","install":{"state":"running","note":"private-line"}}
        ]}}).to_string()}));
        let rows = page(&facts(&d, &info, ""), &|_| String::new());
        let (steps, _) = mirror(&rows,&d,&info);
        let text = steps.to_string();
        assert!(!text.contains("private-") && !text.contains("TEST-1234") && !text.contains("auth.openai.com"), "{steps}");
        assert!(text.contains("device-code") && text.contains("installing"));
    }
}
