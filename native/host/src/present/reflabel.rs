//! What a Backplane reference in a message is called. A thread id (`t1798070661-6620107`, `<link>~t…`, `backplane://thread/…`) says nothing to a person,
//! so the hub names it once for every client: `%Project · Thread title`, a project `%Project`, a room `#Room`, a bot `@Bot`. The desktop, the room
//! and the swarm pages get the words in the rendered nodes (`apply`: the anchor's text, and `pill`, `title`, `project`, `state` for its look and tip); the web
//! and phone clients, which render the Markdown themselves, get them beside the text (`links_of`: an entry's `links`, by the reference's address).
//! Pure over the states given; `with_now` lends the running hub's (docs/links.md).
use crate::md::refs::{self, Ref};
use crate::state::State;
use serde_json::{json, Value};
use std::sync::{Arc, OnceLock, Weak};

/// A title longer than this (in characters) ends in an ellipsis: a pill is a name in a sentence, not a paragraph.
const TITLE_MAX: usize = 56;
/// The most references of one message that are named.
const MAX: usize = 64;

/// The states a reference is looked up in: this hub's, the linked machines' mirrors by name, and this machine's own name.
pub struct Names<'a> { pub local: &'a State, pub far: &'a [(String, &'a State)], pub here: &'a str }

/// A reference's words. `uri` is where a press goes (a far message's own thread is named through its link); `text` is what the pill says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label { pub uri: String, pub kind: &'static str, pub id: String, pub title: String, pub project: String, pub text: String, pub state: &'static str }

/// Whether `text` may hold a reference this module names: a cheap look before any Markdown is walked.
pub fn may(text: &str) -> bool {
    if text.contains("backplane://") { return true }
    let b = text.as_bytes();
    b.iter().enumerate().any(|(i, c)| matches!(c, b't' | b'r')
        && b.get(i + 1..i + 11).is_some_and(|d| d.iter().all(u8::is_ascii_digit)))
}

fn short(s: &str) -> String {
    if s.is_empty() { return String::new() }
    let mut chars = 0usize;
    let mut prev_ws = true;
    let mut clean = true;
    for c in s.chars() {
        if c.is_whitespace() {
            if c != ' ' || prev_ws { clean = false; break }
            prev_ws = true;
        } else {
            prev_ws = false;
        }
        chars += 1;
    }
    if clean && !prev_ws && chars <= TITLE_MAX { return s.to_string() }
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= TITLE_MAX { return s }
    let cut: String = s.chars().take(TITLE_MAX - 1).collect();
    format!("{}…", cut.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '·' | ',' | '-' | ':')))
}
fn joined(project: &str, title: &str) -> String {
    match (project.is_empty(), title.is_empty()) { (false, false) => format!("%{project} · {title}"), (false, true) => format!("%{project}"), _ => title.to_string() }
}

impl Names<'_> {
    /// The state that holds `id`, live as `has` says, this hub's first.
    fn holder(&self, has: &dyn Fn(&State) -> bool) -> Option<&State> {
        if has(self.local) { return Some(self.local) }
        self.far.iter().map(|(_, s)| *s).find(|s| has(s))
    }
    /// `from`: the thread the message is in. A far thread's text names its own machine's threads by their bare ids.
    fn thread(&self, id: &str, from: &str) -> Option<(String, &State)> {
        let local = |t: &str| self.local.threads.get(t).is_some_and(|x| !x.deleted);
        let near = from.split_once('~').filter(|_| !id.contains('~')).map(|(link, _)| format!("{link}~{id}"));
        let id = near.and_then(|n| crate::mirror::thread_ref(&n, self.here, &local, self.far))
            .or_else(|| crate::mirror::thread_ref(id, self.here, &local, self.far))?;
        let st = self.holder(&|s| s.threads.get(&id).is_some_and(|t| !t.deleted))?;
        Some((id, st))
    }
    /// The words of one reference; None for a kind that is not named here (a file, a mail, a setting keeps its own words).
    pub fn label(&self, r: &Ref, from: &str) -> Option<Label> {
        let id = r.rest.first()?.as_str();
        let uri = |id: &str| refs::uri(&Ref { kind: r.kind.clone(), rest: vec![id.to_string()], frag: r.frag.clone() });
        let gone = |kind, text: &str| Label { uri: uri(id), kind, id: id.into(), title: String::new(), project: String::new(), text: text.into(), state: "missing" };
        Some(match r.kind.as_str() {
            "thread" => {
                let Some((id, st)) = self.thread(id, from) else { return Some(gone("thread", if id.contains('~') { "Thread on another machine" } else { "Unknown thread" })) };
                let t = &st.threads[&id];
                let title = short(&t.title);
                // a bot's own conversation is the bot
                if let Some(b) = st.bots_nav.values().find(|b| b.thread == id) {
                    let name = short(&b.name);
                    return Some(Label { uri: uri(&id), kind: "thread", text: format!("@{name}"), title: name, project: String::new(), id, state: "ok" })
                }
                let project = st.projects.get(&t.project).filter(|p| !p.removed).map(|p| short(&p.title)).unwrap_or_default();
                let title = if title.is_empty() { "New thread".to_string() } else { title };
                Label { uri: uri(&id), kind: "thread", text: joined(&project, &title), title, project, id, state: "ok" }
            }
            "project" => {
                let far = from.split_once('~').filter(|_| !id.contains('~')).map(|(link, _)| format!("{link}~{id}"));
                let hit = far.into_iter().chain([id.to_string()]).find_map(|id| self.holder(&|s| s.projects.get(&id).is_some_and(|p| !p.removed)).map(|s| (short(&s.projects[&id].title), id)));
                let Some((title, id)) = hit else { return Some(gone("project", "Unknown project")) };
                Label { uri: uri(&id), kind: "project", text: format!("%{title}"), project: title.clone(), title, id, state: "ok" }
            }
            "room" => {
                let Some(name) = self.holder(&|s| s.rooms_nav.contains_key(id)).map(|s| short(&s.rooms_nav[id].name)) else { return Some(gone("room", "Unknown room")) };
                Label { uri: uri(id), kind: "room", text: format!("#{name}"), title: name, project: String::new(), id: id.into(), state: "ok" }
            }
            "bot" => {
                let Some(name) = self.holder(&|s| s.bots_nav.contains_key(id)).map(|s| short(&s.bots_nav[id].name)) else { return Some(gone("bot", "Unknown bot")) };
                Label { uri: uri(id), kind: "bot", text: format!("@{name}"), title: name, project: String::new(), id: id.into(), state: "ok" }
            }
            _ => return None,
        })
    }
}

/// Whether an anchor's own words are only its address (`t179…`, `backplane://thread/…`), which nobody should have to read.
fn raw_words(words: &str) -> bool { let w = words.trim(); w.is_empty() || w.starts_with("backplane://") || refs::bare(w).is_some() }
fn words(n: &Value, out: &mut String) {
    if let Some(t) = n["text"].as_str() { out.push_str(t) }
    for k in n["kids"].as_array().into_iter().flatten() { words(k, out) }
}
/// What a named link says: its label, or the words the author gave it under the project's name.
fn said(l: &Label, words: &str) -> String {
    if raw_words(words) { return l.text.clone() }
    let w = words.trim();
    if l.project.is_empty() || l.kind != "thread" || w.starts_with('%') || w.to_lowercase().contains(&l.project.to_lowercase()) { return w.to_string() }
    joined(&l.project, w)
}

/// Every reference anchor of `nodes`, given to `f`.
fn anchors(nodes: &mut [Value], f: &mut dyn FnMut(&mut Value, Ref)) {
    for n in nodes {
        let r = if n["tag"] == "a" { n["ref"].as_str().and_then(refs::parse) } else { None };
        if let Some(r) = r { f(n, r); continue }
        if let Some(k) = n.get_mut("kids").and_then(Value::as_array_mut) { anchors(k, f) }
    }
}

/// Name the references of rendered nodes in place. `name` answers a reference's label (a caller that keeps the result notes what it asked).
pub fn apply(nodes: &mut [Value], name: &mut dyn FnMut(&Ref) -> Option<Label>) {
    anchors(nodes, &mut |n, r| {
        let Some(l) = name(&r) else { return };
        let mut own = String::new(); words(n, &mut own);
        n["kids"] = json!([{"text": said(&l, &own)}]);
        n["ref"] = json!(l.uri); n["bare"] = json!(false);
        n["pill"] = json!(l.kind); n["state"] = json!(l.state);
        if !l.title.is_empty() { n["title"] = json!(l.title) }
        if !l.project.is_empty() { n["project"] = json!(l.project) }
    });
}

/// Screens recorded before references had names: the names taken off again (each recorded one was a bare id), so the rest compares as it was.
#[cfg(test)]
pub fn as_recorded(v: &mut Value) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(as_recorded),
        Value::Object(o) => {
            if o.contains_key("kind") && o.contains_key("text") { o.remove("links"); }
            if o.remove("pill").is_some() {
                for k in ["state", "title", "project"] { o.remove(k); }
                let r = refs::parse(o["ref"].as_str().unwrap()).unwrap();
                assert!(o["kids"][0]["text"].as_str().is_some_and(|t| !t.is_empty() && !t.contains(&r.rest[0])), "a pill says a name: {o:?}");
                o.insert("kids".into(), json!([{"text": r.rest[0]}])); o.insert("bare".into(), json!(true));
            }
            o.values_mut().for_each(as_recorded)
        }
        _ => {}
    }
}

/// The named references of a message's text, each once: `[{ref, kind, id, title, project, text, state}]`, `ref` the address a client's own Markdown
/// gives the link (`backplane://thread/<id as written>`), `open` the one to open when the two differ.
pub fn links_of(names: &Names, from: &str, text: &str) -> Vec<Value> { links_with(text, &mut |r| names.label(r, from)) }
pub fn links_with(text: &str, name: &mut dyn FnMut(&Ref) -> Option<Label>) -> Vec<Value> {
    if !may(text) { return vec![] }
    let mut nodes = super::thread::md_blocks(text);
    let mut out: Vec<Value> = vec![];
    anchors(&mut nodes, &mut |_, r| {
        let key = refs::uri(&Ref { frag: String::new(), ..r.clone() });
        if out.len() >= MAX || out.iter().any(|o| o["ref"] == key.as_str()) { return }
        let Some(l) = name(&Ref { frag: String::new(), ..r }) else { return };
        let mut o = json!({"ref": key, "kind": l.kind, "id": l.id, "title": l.title, "project": l.project, "text": l.text, "state": l.state});
        if l.uri != key { o["open"] = json!(l.uri) }
        out.push(o);
    });
    out
}

// ---- the running hub's states, for what is rendered outside a view (entries of data/1, a room's posts)
static HUB: OnceLock<Weak<crate::hub::Hub>> = OnceLock::new();
pub fn start(hub: &Arc<crate::hub::Hub>) { let _ = HUB.set(Arc::downgrade(hub)); }
/// This machine's name (a link may name it), "" before the hub runs.
pub fn here() -> String { HUB.get().and_then(Weak::upgrade).map(|h| h.mirrors().here()).unwrap_or_default() }
/// Monotonic generation bumped whenever `here()` changes (lock-free, zero allocation).
pub fn here_gen() -> u64 { HUB.get().and_then(Weak::upgrade).map(|h| h.mirrors().generation()).unwrap_or(0) }
/// `f` with the running hub's states: the mirrors first, this hub's own inside (lockorder.rs). Never call it from inside `with_state`.
fn with_now<R>(f: impl FnOnce(&Names) -> R) -> Option<R> {
    let hub = HUB.get()?.upgrade()?; let m = hub.mirrors(); let here = m.here();
    m.shown(|far| crate::statehost::with_state_of(&hub, |st| f(&Names { local: st, far, here: &here })))
}
/// The references a kept rendering named, each with the thread it was in and what it was called: the rendering holds while `current`.
#[derive(Default, Debug)]
pub struct Seen(Vec<(String, Ref, Option<Label>)>);
impl Seen {
    fn label(&mut self, names: &Names, r: &Ref, from: &str) -> Option<Label> {
        let l = names.label(r, from);
        if !self.0.iter().any(|(f, k, was)| f == from && k == r && *was == l) { self.0.push((from.into(), r.clone(), l.clone())) }
        l
    }
    fn holds(&self, names: &Names) -> bool { self.0.iter().all(|(from, r, was)| names.label(r, from) == *was) }
    /// Whether everything is still called what it was. Takes the state's locks, like `with_now`.
    pub fn current(&self) -> bool { self.0.is_empty() || with_now(|n| self.holds(n)).unwrap_or(true) }
}
/// `apply` over a rendered text outside a view (a room's post).
pub fn apply_now(nodes: &mut [Value], from: &str, text: &str, seen: &mut Seen) {
    if !may(text) { return }
    with_now(|n| apply(nodes, &mut |r| seen.label(n, r, from)));
}
/// An entry's `links` (data/1), left out when it names nothing.
pub fn with_links(en: &mut Value, from: &str, seen: &mut Seen) {
    let text = en["text"].as_str().unwrap_or("");
    if !may(text) { return }
    let l = with_now(|n| links_with(text, &mut |r| seen.label(n, r, from))).unwrap_or_default();
    if !l.is_empty() { en["links"] = Value::Array(l) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state(events: &[Value]) -> State { let mut s = State::new(); for e in events { s.apply(e); } s }
    fn made(pid: &str, name: &str, tid: &str, title: &str) -> Vec<Value> {
        vec![json!({"$":"ProjectCreated","id":pid,"title":name,"root":"/w/x","at":1}),
            json!({"$":"ThreadCreated","id":tid,"project":pid,"title":title,"env":"local","branch":"","worktree":"","provider":"claude","at":2})]
    }
    const T: &str = "t1798070661-6620107";
    fn shown(names: &Names, from: &str, text: &str) -> (String, Vec<Value>) {
        let mut n = crate::md::nodes_json(&crate::md::render(text));
        apply(&mut n, &mut |r| names.label(r, from));
        let mut s = String::new(); for x in &n { words(x, &mut s) } (s, n)
    }

    #[test] fn a_thread_is_its_project_and_title_in_every_spelling() {
        let st = state(&made("p1", "Backplane", T, "KiCad Parity W3")); let names = Names { local: &st, far: &[], here: "desk" };
        for text in [T.to_string(), format!("`{T}`"), format!("backplane://thread/{T}"), format!("[{T}](backplane://thread/{T})"), format!("**{T}**")] {
            let (s, n) = shown(&names, "", &text);
            assert_eq!(s, "%Backplane · KiCad Parity W3", "{text}");
            let j = serde_json::to_string(&n).unwrap();
            assert!(j.contains("\"pill\":\"thread\"") && j.contains(&format!("backplane://thread/{T}")), "{j}");
        }
        // the author's own words stay, under the project's name, which is not said twice
        assert_eq!(shown(&names, "", &format!("see [the parity run](backplane://thread/{T}).")).0, "see %Backplane · the parity run.");
        assert_eq!(shown(&names, "", &format!("[Backplane parity](backplane://thread/{T})")).0, "Backplane parity");
        // code samples keep their bytes
        assert!(shown(&names, "", &format!("```\n{T}\n```")).0.contains(T));
    }
    #[test] fn an_unknown_thread_never_shows_its_id() {
        let st = state(&[]); let names = Names { local: &st, far: &[], here: "desk" };
        assert_eq!(shown(&names, "", T).0, "Unknown thread");
        assert_eq!(shown(&names, "", &format!("lab~{T}")).0, "Thread on another machine");
        let l = links_of(&names, "", &format!("{T} and {T}"));
        assert_eq!((l.len(), l[0]["state"].as_str()), (1, Some("missing")));
    }
    #[test] fn a_kept_rendering_ends_with_a_rename() {
        let mut st = state(&made("p1", "Backplane", T, "First name")); let mut seen = Seen::default();
        let r = refs::parse(&format!("backplane://thread/{T}")).unwrap();
        let gone = refs::parse("backplane://thread/t1798070661-77").unwrap();
        let names = Names { local: &st, far: &[], here: "" };
        assert_eq!(seen.label(&names, &r, "").unwrap().text, "%Backplane · First name");
        seen.label(&names, &r, ""); seen.label(&names, &gone, "");
        assert_eq!(seen.0.len(), 2);
        assert!(seen.holds(&names));
        st.apply(&json!({"$":"ThreadRenamed","id":T,"title":"Second name","at":3}));
        assert!(!seen.holds(&Names { local: &st, far: &[], here: "" }));
    }
    #[test] fn a_far_thread_is_named_and_opened_through_its_link() {
        let st = state(&made("p1", "Backplane", "t1798070661-1", "Here"));
        let far = state(&made("L~p9", "Rover", &format!("L~{T}"), "Motor board")); let far = [("lab".to_string(), &far)];
        let names = Names { local: &st, far: &far, here: "desk" };
        // by link id, by the machine's name, and by its bare id from a message of that machine
        for (from, text) in [("", format!("L~{T}")), ("", format!("backplane://thread/lab~{T}")), ("L~t1798070661-9", T.to_string())] {
            let (s, n) = shown(&names, from, &text);
            assert_eq!(s, "%Rover · Motor board", "{text}");
            assert!(serde_json::to_string(&n).unwrap().contains(&format!("backplane://thread/L~{T}")), "{text}");
        }
        let l = links_of(&names, "L~t1798070661-9", T);
        assert_eq!((l[0]["ref"].as_str().unwrap(), l[0]["open"].as_str().unwrap()), (format!("backplane://thread/{T}").as_str(), format!("backplane://thread/L~{T}").as_str()));
        // this hub's own id is not taken for the far machine's
        assert_eq!(shown(&names, "L~t1798070661-9", "t1798070661-1").0, "%Backplane · Here");
    }
    #[test] fn projects_and_long_titles() {
        let st = state(&made("p1798070661-3", "Backplane", T, &"word ".repeat(40))); let names = Names { local: &st, far: &[], here: "" };
        let (s, _) = shown(&names, "", T); assert!(s.ends_with('…') && s.chars().count() < TITLE_MAX + 16, "{s}");
        assert_eq!(shown(&names, "", "[x](backplane://project/p1798070661-3)").0, "x");
        assert_eq!(shown(&names, "", "backplane://project/p1798070661-3").0, "%Backplane");
        assert!(may(T) && may("backplane://x") && !may("t179807066 plain"));
    }
}
