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
        row(&format!("{bot} can run builds and tools on {name}"), "Allowed. You can stop this at any time.", vec![btn("Stop allowing", "machine-tools-stop", id, false)])
    } else {
        row(&format!("{bot} cannot run builds and tools on {name}"), &format!("Not allowed: what {bot} tries to run on {name} is refused."), vec![btn("Allow", "machine-tools-allow", id, false)])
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
/// link does not answer.
pub fn with_presence(hub: &Hub, mut d: Value) -> Value {
    d["me"] = json!(hub.mirrors().here());
    for l in d["linked"].as_array_mut().into_iter().flatten() { if hub.mirrors().away_since(s(l, "id")).is_some() { l["away"] = json!(true) } }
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
/// The set-up list of one paired machine, shown until its agents are signed in and the uberbot lives there (or the person puts it away): what
/// to do next after a pairing, in order, with the sign-in panel right under its step when it is open. None once there is nothing left to do.
pub fn setup_rows(l: &Value, f: &Facts) -> Vec<Value> {
    let pi = ParsedInfo::from(f.info, f.home_at);
    setup_rows_parsed(l, f, &pi)
}
fn setup_rows_parsed(l: &Value, f: &Facts, pi: &ParsedInfo) -> Vec<Value> {
    let (id, name) = (s(l, "id"), s(l, "name"));
    let at = &pi.at;
    let lives = s(at, "link") == id;
    // the uberbot already lives on another machine: this one is not where it goes
    if s(l, "state") != "paired" || f.hidden.iter().any(|h| h == id) || (!s(at, "link").is_empty() && !lives) { return vec![] }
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

/// The linked machines, each in plain words: what it is, whether the uberbot runs there, its agents; then its version and address.
pub fn linked_rows(f: &Facts) -> Vec<Value> {
    let pi = ParsedInfo::from(f.info, f.home_at);
    linked_rows_parsed(f, &pi, None)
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
        if s(l, "state") == "paired" && l["away"] != true { let mut terminal = btn("Open terminal", "machine-terminal-open", id, false); terminal["machineName"] = json!(name); b.push(terminal); }
        if s(l, "state") != "paired" { b.push(btn("Remove", "machine-remove", id, false)) }
        let mut x = row(name, &note, b);
        x["machine"] = json!(id);
        if s(l, "state") == "unpaired" || older || (l["away"] == true && s(l, "state") == "paired") { x["tone"] = json!("warn") }
        r.push(x);
        if panel == id && !setting_up { r.extend(panel_rows(id, f.info)) }
        r.extend(tools_row(l, f));
    }
    r
}

/// Unlinking a paired machine, rarely needed: a row each, with what it does.
pub fn remove_rows(d: &Value) -> Vec<Value> {
    d["linked"].as_array().into_iter().flatten().filter(|l| s(l, "state") == "paired").map(|l| {
        let name = s(l, "name");
        let mut x = row(&format!("Remove {name}"), &format!("Unlinks {name} from this computer: its threads, bots and projects leave your sidebar. Nothing on {name} is deleted."), vec![btn("Remove", "machine-remove", s(l, "id"), false)]);
        x["adv"] = json!(true); x
    }).collect()
}

/// The Fleet Update card (kind "fleet-update"): one-click "Update all machines & providers" with live per-machine × per-provider matrix.
/// Returned whenever `info["fleet.update"]` is published (always on a live hub).
pub fn fleet_update_row(f: &Facts) -> Option<Value> {
    let raw = f.info["fleet.update"].as_str()?;
    let snap: Value = serde_json::from_str(raw).ok()?;
    let running = snap["running"].as_bool().unwrap_or(false);
    let linked_count = f.d["linked"].as_array().map_or(0, |a| a.iter().filter(|l| s(l, "state") == "paired").count());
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
    if !linked.is_empty() || made || !s(at, "name").is_empty() {
        if !for_mirror { r.push(head("Your machines")); }
        r.extend(linked_rows_parsed(f, pi, Some(&setup_flags)));
        // the always-on Cloud VM this computer made: how it is, what it costs, Restart, Resize, Delete
        r.extend(super::alwayson::rows::cloud_rows(aon));
        if !for_mirror {
            let offer: Vec<&Value> = linked.iter().enumerate().filter(|(i, l)| s(l, "state") == "paired" && !setup_flags[*i]).map(|(_, l)| l).collect();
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
            );
            r.extend(home_rows);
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
        let mut p = row("Pair another computer", "Enter the other machine's address and pairing code.", vec![btn("Pair", "machine-pair", "", false)]);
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
        } else { row("Let another machine pair with this one", "Generate a one-time pairing code for another machine.", vec![btn("Make a code", "machine-code", "", false)]) });
        if !linked.is_empty() {
            let mut x = row("Rename a machine", "Short name used by agents and ~mentions.", vec![btn("Rename", "machine-rename", "", false)]);
            x["fields"] = json!([field("rfrom", "Machine now called", &draft("rfrom")), field("rname", "New name", &draft("rname"))]);
            r.push(x);
        }
        // while a set-up list is up, its lit button is the page's one next thing to do: the ways to add another machine are all quiet
        if r.iter().any(|x| x["step"] == "todo") {
            for x in &mut r[add_at..] { for b in x["buttons"].as_array_mut().into_iter().flatten() { if matches!(s(b, "action"), "alwayson-login" | "enterprise-login" | "machine-pair" | "alwayson-make" | "machine-introduce" | "open-url") { b["on"] = json!(false) } } }
        }
        r.extend(remove_rows(d));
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
/// Synchronous `page_now_with_uber_and_data` using pre-fetched settings and an already presence-enriched `page_data` (zero clone).
#[allow(clippy::too_many_arguments)]
pub(crate) fn page_now_with_presence(page_data: &Value, info: &Value, uber: bool, bot: &str, home_at: &str, stays_on: bool, hidden: Vec<String>, tools: Vec<String>) -> Vec<Value> {
    page(&Facts { d: page_data, info, uber, home_at, stays_on, hidden, bot, tools }, &|_| String::new())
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
        if s(l,"state") == "paired" && l["away"] != true { o["terminalLink"] = json!(s(l,"id")); }
        // whether the bot may run builds and tools there, as the sentence alone: the answer is changed on the computer or the phone
        if let Some(t) = rows.iter().find(|r| s(r, "tools") == s(l, "id") && !s(l, "id").is_empty()) { o["tools"] = json!(s(t, "label")) }
        o
    }).collect();
    (json!(steps), json!(machines))
}
/// The page from `Peering::page_data` alone (tests, and callers with nothing else to say): no uberbot, no Cloud VM, nothing put away.
pub fn rows(d: &Value, draft: &dyn Fn(&str) -> String) -> Vec<Value> {
    page(&Facts { d, info: &Value::Null, uber: false, home_at: "", stays_on: false, hidden: vec![], bot: "", tools: vec![] }, draft)
}

/// What a press does. `fields`: {maddr, mcode, fcode} as typed. Ok is the reply's extra (usually `{}`), Err the reason to show.
pub async fn act(p: &Arc<Peering>, hub: &Arc<Hub>, action: &str, value: &str, fields: &Value) -> Result<Value, String> {
    let f = |k: &str| fields[k].as_str().unwrap_or("").trim().to_string();
    match action {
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
        "machine-home-reclaim" => super::homemove::reclaim(hub).await,
        "machine-home-reclaim-ask" => super::homemove::set_reclaim_confirm(hub, true).await,
        "machine-home-reclaim-cancel" => super::homemove::set_reclaim_confirm(hub, false).await,
        "machine-home-reclaim-dismiss" => super::homemove::dismiss_reclaim_info(hub).await,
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
            if action == "machine-remove" { p.unpeered(value); super::farsync::forget_link(hub, value, &name).await; }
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

    #[test]
    fn each_enterprise_listener_identifies_its_own_cloud_machine() {
        let info = json!({"enterprise":json!({"bridges":[{"peerListen":"http://127.0.0.1:4101"},
            {"peerListen":"http://127.0.0.1:4102"}]}).to_string()});
        for port in [4101,4102,4103] {
            assert_eq!(is_cloud(&json!({"url":format!("http://127.0.0.1:{port}")}),&info),port != 4103);
        }
    }
    #[test]
    fn a_code_says_the_minutes_it_has_left() {
        let rs = rows(&json!({"code": {"code": "ABCD", "address": "http://h:3787", "left": 600}}), &|_| String::new());
        assert!(rs.iter().any(|r| r["note"].as_str().unwrap_or("").contains("works once, 10 min left.")), "{rs:?}");
        assert_eq!((left_words(59), left_words(60), left_words(89), left_words(90)), ("under a minute left".into(), "1 min left".into(), "1 min left".into(), "2 min left".into()));
    }
    #[test]
    fn the_pairing_code_box_is_short_and_the_address_box_is_not() {
        let rs = rows(&json!({}), &|_| String::new());
        let p = rs.iter().find(|r| r["label"] == "Pair another computer").unwrap();
        assert_eq!((p["fields"][0]["name"].as_str(), p["fields"][0].get("w")), (Some("maddr"), None));
        assert_eq!((p["fields"][1]["name"].as_str(), p["fields"][1]["w"].as_u64()), (Some("mcode"), Some(10)));
    }
    #[test]
    fn linked_machine_rows_show_version_and_warn_when_older() {
        let d = json!({
            "linked": [
                {"id": "p1", "name": "desktop", "url": "http://d:3797", "state": "paired", "versionLabel": "v0.16.0 (d0ac5f6)"},
                {"id": "p2", "name": "laptop", "url": "http://l:3797", "state": "paired", "versionLabel": "v0.15.2 (abc1234)", "older": true}
            ]
        });
        let rs = rows(&d, &|_| String::new());
        let desk = rs.iter().find(|r| r["label"] == "desktop").unwrap();
        assert!(desk["note"].as_str().unwrap().contains("v0.16.0 (d0ac5f6)"));
        assert!(desk.get("tone").is_none());
        let lap = rs.iter().find(|r| r["label"] == "laptop").unwrap();
        assert!(lap["note"].as_str().unwrap().contains("v0.15.2 (abc1234)"));
        assert!(lap["note"].as_str().unwrap().ends_with("Older version: update it for newer features."));
        assert_eq!(lap["tone"], "warn");
    }
    fn labels(r: &[Value]) -> Vec<&str> { r.iter().map(|x| s(x, "label")).collect() }
    fn summary(providers: Value) -> String { json!({"p1": {"known": true, "providers": providers, "synced": false}}).to_string() }
    fn paired() -> Value { json!({"me": "desk", "linked": [{"id": "p1", "name": "cloud-vm", "url": "http://127.0.0.1:3796", "state": "paired"}]}) }
    /// (the info of a hub whose Backplane Enterprise bridge reaches the linked machine: a Cloud VM)
    fn inf(mut v: Value) -> Value { v["enterprise"] = json!(json!({"bridge": {"vmId": "vm-1", "peerListen": "http://127.0.0.1:3796", "status": "paired"}}).to_string()); v }
    fn facts<'a>(d: &'a Value, info: &'a Value, home_at: &'a str) -> Facts<'a> { Facts { d, info, uber: true, home_at, stays_on: false, hidden: vec![], bot: "", tools: vec![] } }
    #[test]
    fn with_nothing_linked_the_page_says_so_and_leads_to_adding_a_machine() {
        let rs = rows(&json!({"me": "desk"}), &|_| String::new());
        assert_eq!(labels(&rs)[..2], ["This computer: desk", "Add a machine"]);
        assert!(s(&rs[0], "note").starts_with("Everything runs locally.") && rs[0]["intro"] == true && rs[1]["head"] == true);
        assert!(!labels(&rs).contains(&"Your machines") && !labels(&rs).contains(&"Rename a machine"));
    }
    #[test]
    fn a_machine_just_paired_gets_its_set_up_list_first_with_what_to_do_next() {
        let (d, info) = (paired(), inf(json!({"signin.summary": summary(json!([{"id": "claude", "title": "Claude", "installed": true, "signed": "no"}, {"id": "grok", "title": "Grok", "installed": false, "signed": "unknown"}]))})));
        let rs = page(&facts(&d, &info, ""), &|_| String::new());
        assert_eq!(labels(&rs)[..6], ["This computer: desk", "Set up cloud-vm", "1. Paired with cloud-vm", "2. Sign in your agents on cloud-vm", "3. Move Uberbot to cloud-vm", "Your machines"], "the list is first, above the machines and every form");
        assert!(s(&rs[1], "note").starts_with("cloud-vm is a Cloud VM of yours."), "reached over its own link: a Cloud VM");
        assert_eq!((rs[2]["step"].as_str(), rs[2]["tone"].as_str(), rs[3]["step"].as_str(), rs[4]["step"].as_str()), (Some("done"), Some("ok"), Some("todo"), Some("todo")));
        assert_eq!(s(&rs[3], "note"), "Uberbot needs Claude signed in on cloud-vm. Other provider sign-ins are optional.");
        assert_eq!(rs[3]["buttons"], json!([{"label": "Sign in agents", "action": "machine-signin-open", "value": "p1", "on": true}]), "the one lit button is the next thing to do");
        // the move waits for an agent there: no Move button yet, and the row says why
        assert!(s(&rs[4], "note").starts_with("Uberbot runs on Claude. Sign in Claude on cloud-vm first (step 2).\nYou can move it back"), "{}", rs[4]["note"]);
        assert!(rs[4]["readiness"]["stays"].as_array().unwrap().contains(&json!("KiCad and hardware")));
        assert_eq!(rs[4]["buttons"], json!([{"label": "Not now", "action": "machine-steps-hide", "value": "p1", "on": false}]));
        // its own row says what it is and has no second Sign in button while the list is up; Remove is under Advanced
        let m = rs.iter().find(|r| r["machine"] == "p1").unwrap();
        assert_eq!((s(m, "note"), m["buttons"].as_array().unwrap().len()), ("Cloud VM · Connected\nhttp://127.0.0.1:3796", 1));
        assert!(rs.iter().any(|r| s(r, "label") == "Remove cloud-vm" && r["adv"] == true && r["buttons"][0]["action"] == "machine-remove"));
        // signed in: step 2 is done and the move is the lit button
        let info = inf(json!({"signin.summary": summary(json!([{"id": "claude", "title": "Claude", "installed": true, "signed": "yes"}, {"id": "codex", "title": "Codex", "installed": true, "signed": "no"}]))}));
        let rs = page(&facts(&d, &info, ""), &|_| String::new());
        assert_eq!((rs[3]["step"].as_str(), s(&rs[3], "note"), s(&rs[3]["buttons"][0], "label")), (Some("done"), "Claude is signed in for Uberbot. Other provider sign-ins are optional.", "Manage sign-ins"));
        assert_eq!(rs[4]["buttons"][0], json!({"label": "Move Uberbot to cloud-vm", "action": "alwayson-move", "value": "p1", "on": true}));
        // the summary not read yet, and a machine that did not answer
        let rs = page(&facts(&d, &inf(json!({})), ""), &|_| String::new());
        assert_eq!(s(&rs[3], "note"), "Checking Claude sign-in for Uberbot on cloud-vm. Other provider sign-ins are optional.");
        assert!(s(&rs[4], "note").starts_with("Waiting for cloud-vm to say which agents are signed in.\n") && rs[4]["buttons"].as_array().unwrap().len() == 1);
        // the uberbot on another provider: that one is the one to sign in
        let info = inf(json!({"signin.summary": json!({"@uber": "codex", "p1": {"known": true, "providers": [{"id": "claude", "title": "Claude", "installed": true, "signed": "yes"}, {"id": "codex", "title": "Codex", "installed": true, "signed": "no"}]}}).to_string()}));
        let rs = page(&facts(&d, &info, ""), &|_| String::new());
        assert!(s(&rs[4], "note").starts_with("Uberbot runs on Codex. Sign in Codex on cloud-vm first (step 2).\n") && rs[3]["step"] == "todo");
        // uberbot on antigravity maps to the "agy" provider id in signin.summary
        let info = inf(json!({"signin.summary": json!({"@uber": "antigravity", "p1": {"known": true, "providers": [{"id": "agy", "title": "Antigravity", "installed": false, "signed": "unknown"}]}}).to_string()}));
        let rs = page(&facts(&d, &info, ""), &|_| String::new());
        assert!(s(&rs[4], "note").starts_with("Uberbot runs on Antigravity. Sign in Antigravity on cloud-vm first (step 2).\n"), "{}", rs[4]["note"]);
        let info = inf(json!({"signin.summary": json!({"@uber": "antigravity", "p1": {"known": true, "providers": [{"id": "agy", "title": "Antigravity", "installed": true, "signed": "yes"}]}}).to_string()}));
        let rs = page(&facts(&d, &info, ""), &|_| String::new());
        assert_eq!(rs[4]["buttons"][0], json!({"label": "Move Uberbot to cloud-vm", "action": "alwayson-move", "value": "p1", "on": true}));
        // nothing under Add a machine is lit while the list is up
        let add = rs.iter().position(|r| s(r, "label") == "Add a machine").unwrap();
        assert!(rs[add..].iter().filter(|r| r["adv"].is_null()).flat_map(|r| r["buttons"].as_array().cloned().unwrap_or_default()).all(|b| b["on"] != true), "{:?}", &rs[add..]);
        let info = inf(json!({"signin.summary": json!({"p1": {"known": false, "error": "that machine is away"}}).to_string()}));
        assert_eq!(s(&page(&facts(&d, &info, ""), &|_| String::new())[3], "note"), "Checking Claude sign-in for Uberbot on cloud-vm. Other provider sign-ins are optional.\nthat machine is away");
    }
    #[test]
    fn the_sign_in_panel_opens_right_under_its_step_and_the_move_says_how_it_goes() {
        let d = paired();
        let panel = json!({"link": "p1", "name": "cloud-vm", "data": {"providers": [{"id": "codex", "title": "Codex", "installed": true, "signed": "no"}], "sync": []}, "local": {}, "error": ""}).to_string();
        let info = inf(json!({"signin.there": panel, "signin.summary": json!({"@uber": "agy", "p1": {"known": true, "providers": [{"id": "agy", "title": "Antigravity", "installed": true, "signed": "unknown"}]}}).to_string(), "home.move": json!({"state": "failed", "step": "checking", "note": "no room"}).to_string()}));
        let rs = page(&facts(&d, &info, ""), &|_| String::new());
        assert_eq!(labels(&rs)[3..8], ["2. Sign in your agents on cloud-vm", "Agents on cloud-vm", "Claude on all your machines", "Codex", "3. Move Uberbot to cloud-vm"]);
        assert_eq!(rs[3]["buttons"][0]["action"], "machine-signin-close");
        assert_eq!((s(&rs[3], "note"), rs[7]["tone"].as_str()), ("Checking Antigravity sign-in for Uberbot on cloud-vm. Other provider sign-ins are optional.", Some("bad")));
        assert!(rs[4..7].iter().all(|r| r["sub"] == true) && rs[3]["sub"].is_null() && rs[7]["sub"].is_null(), "the panel is its step's body");
        assert!(!rs[4]["buttons"].as_array().unwrap().iter().any(|b| b["action"] == "machine-signin-close"), "one Close: the step's");
        assert_eq!(s(&rs[7], "note"), "The move did not finish: no room\nNothing was lost: Uberbot still runs on this computer.");
        assert_eq!(rs[7]["buttons"][0]["action"], "alwayson-move", "an agent that cannot say whether it is signed in does not hold the move back");
        let info = inf(json!({"home.move": json!({"state": "moving", "step": "log", "note": "94000 events"}).to_string()}));
        let rs = page(&facts(&d, &info, ""), &|_| String::new());
        assert_eq!((s(&rs[4], "note"), rs[4]["buttons"].as_array().unwrap().len()), ("Moving now: log 94000 events", 0));
        assert!(!labels(&rs).contains(&"Uberbot move"), "said once, on its step");
    }
    #[test]
    fn a_machine_that_is_set_up_says_so_once_and_its_row_says_where_the_uberbot_runs() {
        let d = paired();
        let info = inf(json!({"signin.summary": summary(json!([{"id": "claude", "title": "Claude", "installed": true, "signed": "yes"}]))}));
        let at = json!({"link": "p1", "name": "cloud-vm"}).to_string();
        let rs = page(&facts(&d, &info, &at), &|_| String::new());
        assert_eq!(labels(&rs)[..5], ["This computer: desk", "cloud-vm is set up", "Your machines", "cloud-vm", "Uberbot"]);
        assert!(s(&rs[0], "note").contains("assistant runs on cloud-vm."));
        assert_eq!((rs[1]["step"].as_str(), s(&rs[1]["buttons"][0], "action")), (Some("done"), "machine-steps-hide"));
        assert_eq!(s(&rs[3], "note"), "Cloud VM · Connected · Uberbot runs here\nhttp://127.0.0.1:3796");
        assert_eq!(rs[4]["buttons"], json!([{"label": "Move back", "action": "machine-home", "value": "back", "on": false}, {"label": "Reclaim here now", "action": "machine-home-reclaim-ask", "value": "reclaim", "on": false}]));
        // put away: the machine's own row has the agents and the button
        let rs = page(&Facts { hidden: vec!["p1".into()], ..facts(&d, &info, &at) }, &|_| String::new());
        assert_eq!(labels(&rs)[..3], ["This computer: desk", "Your machines", "cloud-vm"]);
        assert_eq!((s(&rs[2], "note"), s(&rs[2]["buttons"][0], "label")), ("Cloud VM · Connected · Uberbot runs here\nSigned in: Claude.\nhttp://127.0.0.1:3796", "Sign in agents"));
        // a machine that does not answer says so and warns
        let mut away = d.clone(); away["linked"][0]["away"] = json!(true);
        let rs = page(&Facts { hidden: vec!["p1".into()], ..facts(&away, &info, "") }, &|_| String::new());
        let m = rs.iter().find(|r| r["machine"] == "p1").unwrap();
        assert!(s(m, "note").starts_with("Cloud VM · Not answering right now\n") && m["tone"] == "warn");
        assert_eq!(rs.iter().find(|r| s(r, "label") == "Uberbot").unwrap()["buttons"][0], json!({"label": "Move Uberbot to cloud-vm", "action": "machine-home", "value": "p1", "on": false}));
    }
    #[test]
    fn while_the_machine_holding_the_uberbot_does_not_answer_nothing_says_set_up_and_no_move_is_offered() {
        let mut d = paired(); d["linked"][0]["away"] = json!(true);
        let (id, name) = (s(&d["linked"][0], "id").to_string(), s(&d["linked"][0], "name").to_string());
        let at = json!({"link": id, "name": name}).to_string();
        let info = inf(json!({"signin.summary": json!({"@uber": "claude", id.clone(): {"known": true, "providers": [{"id": "claude", "title": "Claude Code", "installed": true, "signed": "yes"}]}}).to_string()}));
        let rs = page(&facts(&d, &info, &at), &|_| String::new());
        let all = rs.iter().map(|r| format!("{} {}", s(r, "label"), s(r, "note"))).collect::<Vec<_>>().join("\n");
        assert!(!all.contains("is set up") && !all.contains("which stays on"), "no affirmative row under a machine that does not answer: {all}");
        assert!(rs[0]["note"].as_str().unwrap().ends_with(&format!("assistant on {name} is currently unreachable.")), "{}", rs[0]);
        let u = rs.iter().find(|r| s(r, "label") == "Uberbot").unwrap();
        assert_eq!(u["tone"], "warn");
        assert!(s(u, "note").contains("reclaim Uberbot on this computer now"), "reclaim recovery offered while home is away: {u}");
        assert_eq!(u["buttons"], json!([{"label": "Reclaim here now", "action": "machine-home-reclaim-ask", "value": "reclaim", "on": false}]));
        assert!(!rs.iter().any(|r| r["buttons"].as_array().into_iter().flatten().any(|b| s(b, "action") == "machine-home")), "no press that moves the home");
        let m = rs.iter().find(|r| s(r, "label") == name).unwrap();
        assert!(m["buttons"].as_array().unwrap().is_empty() && s(m, "note").contains(&format!("cannot be checked or signed in while {name} does not answer")) && !s(m, "note").contains("Signed in:") && !s(m, "note").contains("Checking"), "no sign-in press and no claim about its agents: {m}");
        // and when it answers again the page is as it was
        d["linked"][0]["away"] = json!(false);
        let rs = page(&facts(&d, &info, &at), &|_| String::new());
        assert!(rs.iter().any(|r| r["buttons"].as_array().into_iter().flatten().any(|b| s(b, "action") == "machine-home")));
    }
    #[test]
    fn under_a_paired_machine_the_page_says_whether_the_bot_may_run_tools_there_and_offers_the_other_answer() {
        let d = paired(); let info = inf(json!({}));
        let find = |rs: &[Value]| rs.iter().find(|r| s(r, "label").contains("builds and tools")).cloned();
        let no = find(&page(&Facts { bot: "Bub", hidden: vec!["p1".into()], ..facts(&d, &info, "") }, &|_| String::new())).unwrap();
        assert_eq!((s(&no, "label"), s(&no, "note"), &no["sub"]), ("Bub cannot run builds and tools on cloud-vm", "Not allowed: what Bub tries to run on cloud-vm is refused.", &json!(true)));
        assert_eq!(no["buttons"], json!([{"label": "Allow", "action": "machine-tools-allow", "value": "p1", "on": false}]));
        let yes = find(&page(&Facts { bot: "Bub", tools: vec!["p1".into()], hidden: vec!["p1".into()], ..facts(&d, &info, "") }, &|_| String::new())).unwrap();
        assert_eq!((s(&yes, "label"), s(&yes, "note")), ("Bub can run builds and tools on cloud-vm", "Allowed. You can stop this at any time."));
        assert_eq!(yes["buttons"], json!([{"label": "Stop allowing", "action": "machine-tools-stop", "value": "p1", "on": false}]));
        // no row where it would be untrue: the bot lives elsewhere (that machine decides), no bot, or a machine that is not the person's
        let at = json!({"link": "p1", "name": "cloud-vm"}).to_string();
        assert!(find(&page(&Facts { bot: "Bub", ..facts(&d, &info, &at) }, &|_| String::new())).is_none());
        assert!(find(&page(&facts(&d, &info, ""), &|_| String::new())).is_none());
        let other = json!({"me": "desk", "linked": [{"id": "p1", "name": "cloud-vm", "url": "http://127.0.0.1:3796", "state": "no"}]});
        assert!(find(&page(&Facts { bot: "Bub", ..facts(&other, &info, "") }, &|_| String::new())).is_none());
        // the answer is read as net/rpc.rs enforces it: "skip" refuses, "allow" allows, no answer follows the gate
        let get = |m: &'static [(&'static str, &'static str)]| move |k: &str| m.iter().find(|x| x.0 == k).map_or(String::new(), |x| x.1.to_string());
        assert!(tools_allowed(&get(&[("bot.tools.p1", "allow"), ("bot.tools.gate.v1", "1")]), "p1"));
        assert!(!tools_allowed(&get(&[("bot.tools.p1", "skip")]), "p1"));
        assert!(!tools_allowed(&get(&[("bot.tools.gate.v1", "1")]), "p1") && tools_allowed(&get(&[]), "p1"));
    }
    #[test]
    fn the_cloud_vm_rows_carry_the_price_before_anything_is_made() {
        let aon = json!({"key": false, "account": {"email": "person@example.com"}, "sizes": crate::net::alwayson::sizes::list(0.036, true, 2, &[], ""), "steps": [], "boat": null, "network": "public", "rate": 0.036}).to_string();
        let d = json!({"me": "desk", "linked": []});
        let info = inf(json!({"alwayson": aon}));
        let rs = page(&facts(&d, &info, ""), &|_| String::new());
        let offer = rs.iter().find(|r| s(r, "label") == "New always-on Cloud VM").expect("the row that offers it");
        let card = &offer["costCard"];
        assert_eq!(card["label_key"], "onboard.cloud.cost.summary", "{offer}");
        let money: Vec<&Value> = card["args"].as_array().unwrap().iter().filter(|a| a["as"] == "money").collect();
        assert!(money.len() == 2 && money.iter().all(|a| a["v"].is_number() && a["currency"].is_string()), "hourly and monthly as typed money, never a formatted string: {card}");
        assert!(!card.to_string().contains('$'), "the hub formats no money");
    }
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
    fn the_set_up_sentence_names_the_kind_of_machine_in_a_catalog_line_of_its_own() {
        // (a kind passed as a value stayed English inside the translated sentence: "hub-b はあなたのcomputerです")
        let en = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../i18n/en.msg")).unwrap();
        let line = |k: &str| en.lines().find_map(|l| l.strip_prefix(&format!("{k} = "))).unwrap().replace("{name}", "cloud-vm");
        let note = |info: &Value| { let d = paired(); s(&page(&facts(&d, info, ""), &|_| String::new())[1], "note").to_string() };
        assert_eq!(note(&inf(json!({}))), line("android.hub.setup.setup.note.cloud"));
        assert_eq!(note(&json!({})), line("android.hub.setup.setup.note"));
        assert!(!en.contains("is a {what} of yours"));
    }
    #[test]
    fn a_browser_gets_the_steps_and_the_machines_as_words_alone() {
        let (d, info) = (paired(), inf(json!({})));
        let rs = page(&facts(&d, &info, ""), &|_| String::new());
        let (steps, machines) = mirror(&rs, &d, &info);
        assert_eq!(steps.as_array().unwrap().iter().map(|x| s(x, "label")).collect::<Vec<_>>(), ["Set up cloud-vm", "1. Paired with cloud-vm", "2. Sign in your agents on cloud-vm", "3. Move Uberbot to cloud-vm"]);
        assert_eq!(steps[1], json!({"label": "1. Paired with cloud-vm", "note": "Its threads and projects show in your sidebar, and you can start threads there.", "step": "done", "tone": "ok"}));
        assert_eq!(machines, json!([{"name": "cloud-vm", "kind": "Cloud VM", "terminalLink":"p1", "note": "Cloud VM · Connected"}]));
        let all = format!("{steps}{machines}"); assert!(!all.contains("buttons") && !all.contains("http") && !all.contains("action"), "{all}");
        // with a bot here: whether it may run builds and tools on the machine, as the sentence alone (nothing to press, no id)
        let rs = page(&Facts { bot: "Bub", ..facts(&d, &info, "") }, &|_| String::new());
        let (_, machines) = mirror(&rs, &d, &info);
        assert_eq!(machines, json!([{"name": "cloud-vm", "kind": "Cloud VM", "terminalLink":"p1", "note": "Cloud VM · Connected", "tools": "Bub cannot run builds and tools on cloud-vm"}]));
        assert_eq!(machines[0]["terminalLink"], "p1");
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
    #[test]
    fn signed_in_enterprise_emits_cloud_hubs_refresh_and_connect_without_duplicating_signed_out_form() {
        let d = json!({"me": "desk", "linked": []});
        let vm_id = "11111111-2222-3333-4444-555555555555";
        let info = json!({
            "enterprise": json!({
                "signedIn": true,
                "url": "https://enterprise.example.com",
                "email": "person@example.com",
                "tenantName": "Acme",
                "role": "org_admin",
                "vms": [{
                    "id": vm_id,
                    "name": "Bot Home",
                    "state": "running",
                    "tunnelState": "connected_mtls",
                    "region": "us-east"
                }]
            }).to_string()
        });
        let rs = page(&facts(&d, &info, ""), &|_| String::new());
        assert!(rs.iter().any(|r| s(r, "label") == "Cloud Hubs" && r["head"] == true), "Cloud Hubs heading missing: {rs:?}");
        let ent_row = rs.iter().find(|r| s(r, "label") == "Backplane Enterprise").expect("Enterprise account row");
        assert!(ent_row["buttons"].as_array().unwrap().iter().any(|b| s(b, "label") == "Refresh" && s(b, "action") == "enterprise-refresh"), "{ent_row}");
        let vm_row = rs.iter().find(|r| s(r, "label") == "Cloud VM: Bot Home").expect("Cloud VM row");
        assert!(vm_row["buttons"].as_array().unwrap().iter().any(|b| s(b, "label") == "Connect" && s(b, "action") == "enterprise-vm-connect" && s(b, "value") == vm_id), "{vm_row}");
        assert!(!serde_json::to_string(&rs).unwrap().to_ascii_lowercase().contains("boat"));

        // Connected/bridged VM shows Disconnect instead of Connect, and policy warnings still appear.
        let bridged = json!({
            "enterprise": json!({
                "signedIn": true,
                "url": "https://enterprise.example.com",
                "email": "person@example.com",
                "policy": {"status": "revoked", "error": "Session revoked"},
                "vms": [{
                    "id": vm_id,
                    "name": "Bot Home",
                    "state": "running",
                    "tunnelState": "connected_mtls"
                }],
                "bridge": {
                    "vmId": vm_id,
                    "vmName": "Bot Home",
                    "peerListen": "http://127.0.0.1:41001",
                    "status": "paired",
                    "lastError": ""
                }
            }).to_string()
        });
        let rs_bridged = page(&facts(&d, &bridged, ""), &|_| String::new());
        assert!(rs_bridged.iter().any(|r| s(r, "label") == "Organization policy" && r["tone"] == "bad"));
        let vm_conn = rs_bridged.iter().find(|r| s(r, "label") == "Cloud VM: Bot Home").unwrap();
        assert!(vm_conn["buttons"].as_array().unwrap().iter().any(|b| s(b, "label") == "Disconnect" && s(b, "action") == "enterprise-vm-disconnect" && s(b, "value") == vm_id), "{vm_conn}");

        // Signed out: never duplicates the Enterprise sign-in form on Machines.
        let signed_out = json!({"enterprise": json!({"signedIn": false}).to_string()});
        let rs_out = page(&facts(&d, &signed_out, ""), &|_| String::new());
        assert!(!labels(&rs_out).contains(&"Cloud Hubs"));
        assert!(!labels(&rs_out).contains(&"Backplane Enterprise"));
    }

    #[test]
    fn setup_step_offers_replace_and_move_when_target_has_active_uberbot() {
        let d = paired();
        let info = inf(json!({
            "signin.summary": summary(json!([{"id": "claude", "title": "Claude", "installed": true, "signed": "yes"}])),
            "home.move": json!({
                "state": "failed",
                "step": "checking",
                "note": "cloud-vm already has an active Uberbot (2 messages). Remove it on cloud-vm first, or use Replace and move.",
                "link": "p1",
                "to": "cloud-vm",
                "replace_needed": true
            }).to_string()
        }));
        let rs = page(&facts(&d, &info, ""), &|_| String::new());
        let step3 = rs.iter().find(|r| s(r, "label") == "3. Move Uberbot to cloud-vm").expect("step 3");
        assert_eq!(step3["tone"], "bad");
        assert_eq!(
            step3["buttons"][0],
            json!({"label": "Replace and move to cloud-vm", "action": "alwayson-move-replace", "value": "p1", "on": true})
        );
        assert_eq!(step3["buttons"][1]["action"], "machine-steps-hide");

        // Failure for a different link keeps the normal alwayson-move button.
        let other = inf(json!({
            "signin.summary": summary(json!([{"id": "claude", "title": "Claude", "installed": true, "signed": "yes"}])),
            "home.move": json!({
                "state": "failed",
                "step": "checking",
                "note": "other already has an active Uberbot",
                "link": "p2",
                "to": "other",
                "replace_needed": true
            }).to_string()
        }));
        let rs_other = page(&facts(&d, &other, ""), &|_| String::new());
        let step3_other = rs_other.iter().find(|r| s(r, "label") == "3. Move Uberbot to cloud-vm").expect("step 3");
        assert_eq!(step3_other["buttons"][0]["action"], "alwayson-move");
    }
    #[test]
    fn mirror_now_with_presence_matches_full_page_mirror_and_is_faster() {
        let d = json!({
            "me": "desk",
            "linked": [
                {"id": "p1", "name": "cloud-vm", "url": "https://vm.example:3787", "state": "paired", "versionLabel": "v0.17.1 (abcdef1)"},
                {"id": "p2", "name": "mac-mini", "url": "https://mac.example:3787", "state": "paired", "away": true, "versionLabel": "v0.17.1 (abcdef1)"},
                {"id": "p3", "name": "win-box", "url": "https://win.example:3787", "state": "paired", "versionLabel": "v0.17.1 (abcdef1)"},
                {"id": "p4", "name": "unpaired-box", "url": "https://other.example:3787", "state": "unpaired"}
            ],
            "found": [{"name": "lan-box", "url": "http://192.168.1.50:3787", "same_user": true}],
            "outgoing": [{"id": "o1", "address": "https://new.example:3787", "check": "123456", "status": "waiting"}],
            "requests": [{"id": "r1", "name": "laptop", "url": "https://lap.example:3787", "check": "654321", "left": 120}],
            "via": [{"via": "p1", "via_name": "cloud-vm", "name": "far-box", "url": "https://far.example:3787"}],
            "code": {"code": "ABCD-1234", "address": "https://desk.example:3787", "addresses": ["https://desk.example:3787"], "left": 300}
        });
        let fleet_items: Vec<Value> = (0..40).map(|i| json!({
            "machine": format!("m{i}"), "provider": "claude", "status": "upToDate", "version": "1.0.0", "detail": "already current on this machine"
        })).collect();
        let info = json!({
            "alwayson": json!({"boat": {"id": "b1", "link": "p1"}, "account": {"email": "person@example.com", "plan": "Pro", "hours": 100.0, "hours_left": 80.0}}).to_string(),
            "enterprise": json!({
                "signedIn": true, "url": "https://enterprise.example.com", "email": "person@example.com",
                "vms": [{"id": "11111111-2222-3333-4444-555555555555", "name": "Org VM", "state": "running", "tunnelState": "connected_mtls"}],
                "bridge": {"peerListen": "127.0.0.1:9999"}
            }).to_string(),
            "signin.summary": json!({
                "@uber": "claude",
                "p1": {"known": true, "providers": [{"id": "claude", "title": "Claude", "installed": true, "signed": "yes"}, {"id": "codex", "title": "Codex", "installed": true, "signed": "no"}]},
                "p2": {"known": true, "providers": [{"id": "claude", "title": "Claude", "installed": true, "signed": "yes"}]},
                "p3": {"known": false, "error": "timeout"}
            }).to_string(),
            "signin.there": json!({"link": "p1", "data": {"providers": [{"id": "claude", "installed": true, "signed": "yes"}]}}).to_string(),
            "fleet.update": json!({"running": false, "startedAt": 1700000000, "finishedAt": 1700000042, "summary": {"upToDate": 40}, "items": fleet_items}).to_string()
        });
        let home_at = json!({"link": "p1", "name": "cloud-vm"}).to_string();
        let full_rows = page_now_with_presence(&d, &info, true, "Bub", &home_at, true, vec!["p3".into()], vec!["p1".into()]);
        let expected = mirror(&full_rows, &d, &info);
        let fast = mirror_now_with_presence(&d, &info, true, "Bub", &home_at, true, vec!["p3".into()], vec!["p1".into()]);
        assert_eq!(fast, expected, "mirror_now_with_presence must match full page + mirror byte-for-byte");

        let iters = 100u32;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let rows = page_now_with_presence(&d, &info, true, "Bub", &home_at, true, vec!["p3".into()], vec!["p1".into()]);
            std::hint::black_box(mirror(&rows, &d, &info));
        }
        let full_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;
        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            std::hint::black_box(mirror_now_with_presence(&d, &info, true, "Bub", &home_at, true, vec!["p3".into()], vec!["p1".into()]));
        }
        let fast_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;
        eprintln!("MACHINESPAGE_MIRROR_BENCH: full_page+mirror={full_us:.1}us/op | mirror_now_with_presence={fast_us:.1}us/op ({:.2}x)", full_us / fast_us.max(0.1));
    }
}
