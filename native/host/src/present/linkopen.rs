//! `link-open`: a `backplane://` link (or a bare id) clicked in a message, as the desktop client sends it. The hub decides what it opens and how the
//! sidebar gets there: a thread of another project (or a settled or archived one) is selected with its project unfolded and its shelf open; a project
//! opens at its newest thread; a room or a bot's chat opens as its row would. What does not open comes back as a short note. Pure over the state.
use crate::state::State;
use serde_json::{json, Value};

#[derive(Debug, PartialEq)]
pub enum Plan {
    /// A thread here: select it, with these sidebar flags (`open` keys) set.
    Select { id: String, open: Vec<(String, bool)> },
    /// A thread this hub mirrors from a linked machine.
    Far(String),
    Room(String),
    Bot(String),
    Note(&'static str),
}

/// Both link-open and data/1 link.resolve look up the same destination. A notification's
/// query selects a view within it. Leave message fragments and open?thread= intact.
pub(crate) fn destination(url: &str) -> Option<crate::md::refs::Ref> {
    use crate::md::refs;
    if !url.starts_with("backplane://") { return refs::bare(url) }
    if url.starts_with("backplane://thread/") || url.starts_with("backplane://room/") {
        let (path, fragment) = url.split_at(url.find('#').unwrap_or(url.len()));
        if let Some((base, _)) = path.split_once('?') {
            return refs::parse(&format!("{base}{fragment}"));
        }
    }
    refs::parse(url)
}

/// `here` is this machine's name: a thread link may name a machine by its link id or its name (`crate::mirror::thread_ref`).
pub fn plan(st: &State, far: &[(String, &State)], here: &str, url: &str, now: u64) -> Plan {
    if url.is_empty() || url.len() > 4096 { return Plan::Note("That link is empty.") }
    // the app-scheme aliases are the same link
    let alias = ["bpgpui://", "backplane-gpui://"].iter().find_map(|p| url.trim().strip_prefix(p)).map(|r| format!("backplane://{r}"));
    let url = alias.as_deref().unwrap_or(url).trim();
    let parsed = destination(url);
    let Some(r) = parsed else { return Plan::Note(if url.starts_with("backplane://") { "That link is not one this hub knows." } else { "That link does not open here." }) };
    let id = r.rest.first().cloned().unwrap_or_default();
    match r.kind.as_str() {
        "thread" => thread(st, far, here, &id, now),
        "project" => project(st, &id, now),
        "room" => room(st, far, &id),
        "bot" => bot(st, &id),
        // a conversation id: `room:<id>`, `bot:<id>`, `pair:bot:<id>|person` (the bot's own chat)
        "conv" => match id.split_once(':') {
            Some(("room", rest)) => room(st, far, rest),
            Some(("bot", rest)) => bot(st, rest),
            Some(("pair", rest)) => bot(st, rest.strip_prefix("bot:").unwrap_or(rest).split('|').next().unwrap_or("")),
            _ => Plan::Note("That conversation has no screen here."),
        },
        _ => Plan::Note("This window has no screen for that link."),
    }
}

fn thread(st: &State, far: &[(String, &State)], here: &str, id: &str, now: u64) -> Plan {
    let Some(id) = crate::mirror::thread_ref(id, here, &|t| st.threads.get(t).map_or(false, |x| !x.deleted), far) else {
        return Plan::Note(if id.contains('~') { "That thread is on a machine this hub does not mirror (yet)." } else { "That thread is not on this hub." })
    };
    if id.contains('~') { return Plan::Far(id) }
    let id = id.as_str();
    let Some(t) = st.threads.get(id).filter(|t| !t.deleted) else { return Plan::Note("That thread is not on this hub.") };
    let mut open = vec![(format!("project-closed:{}", t.project), false)];
    let until = st.snooze_until.get(id).copied().unwrap_or(0);
    match crate::shelf::shelf_at(t, until, now) {
        crate::shelf::Shelf::Settled => open.push((t.project.clone(), true)),
        crate::shelf::Shelf::Hidden if t.archived => open.push((format!("arch:{}", t.project), true)),
        _ => {}
    }
    Plan::Select { id: id.to_string(), open }
}

fn project(st: &State, id: &str, _now: u64) -> Plan {
    if !st.projects.get(id).map_or(false, |p| !p.removed) { return Plan::Note(if id.contains('~') { "That project is on another machine." } else { "That project is not on this hub." }) }
    let top = st.threads.iter().filter(|(_, t)| t.project == id && !t.archived && !t.deleted).max_by_key(|(i, t)| (t.pinned, t.activity, i.to_string())).map(|(i, _)| i.clone());
    match top { Some(t) => Plan::Select { id: t, open: vec![(format!("project-closed:{id}"), false)] }, None => Plan::Note("That project has no threads yet.") }
}
/// Any room the sidebar's `room` row action opens: a listed room, a bots' exchange or a swarm, here or a linked machine's (its mirror has it)
fn room(st: &State, far: &[(String, &State)], id: &str) -> Plan {
    let id = id.strip_prefix("room:").unwrap_or(id);
    let known = st.rooms_nav.contains_key(id) || (id.contains('~') && far.iter().any(|(_, f)| f.rooms_nav.contains_key(id)));
    if !crate::net::far::local(id).starts_with("dm:") && known { Plan::Room(id.to_string()) } else { Plan::Note("That room is not on this hub.") }
}
fn bot(st: &State, id: &str) -> Plan { let id = id.strip_prefix("bot:").unwrap_or(id); if st.bots_nav.contains_key(id) { Plan::Bot(id.to_string()) } else { Plan::Note("That conversation is not on this hub.") } }

/// The request `link-open` becomes: `link-far` (go to this thread, the sidebar flags already in the session), a room's or a bot's row action, or a note.
pub fn request(st: &State, far: &[(String, &State)], here: &str, p: &Value) -> Value {
        let mut c = p.clone();
    if !c["session"].is_object() { c["session"] = json!({}); }
    if !c["session"]["open"].is_object() { c["session"]["open"] = json!({}); }
    let (action, value): (&str, String) = match plan(st, far, here, p["value"].as_str().unwrap_or(""), p["now"].as_u64().unwrap_or(0) / 1000) {
        Plan::Select { id, open } => { for (k, v) in open { c["session"]["open"][k] = json!(v); } ("link-far", id) }
        Plan::Far(id) => ("link-far", id),
        Plan::Room(id) => ("room", id),
        Plan::Bot(id) => ("bot", id),
        Plan::Note(n) => ("link-note", n.to_string()),
    };
    c["action"] = json!(action); c["value"] = json!(value);
    c
}

