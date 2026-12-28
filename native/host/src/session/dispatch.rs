//! The action dispatcher the Rust presenter calls for a `view.action`: composer (draft, send), then the commands lane's thread/project actions, then `select`, each a pure function
//! that is None for what it does not own or has not ported; the first answer wins, its patch is merged into a copy of the request's session (`patch::merge`), its commands are
//! returned in order, and the shared post-hook of `Ui.act` that is mine, `Fab.sync` (a `send fab.look` after any action with a thread selected whose place changed), is
//! appended for the answers that did not already include it (select does). None from here means the helper, or "not ported" on a hub without one.
use super::{composer, pages, patch, select, thread_actions};
use crate::commands::actions as cmdact;
use serde_json::{json, Value};

/// What the three action families ask of the model: the presenter's metadata implements it (`StateFacts` below over `state::State`).
pub trait Facts: composer::Facts + select::Facts {
    /// a thread's title as the sidebar shows it (the field a rename starts from)
    fn title_of(&self, id: &str) -> String;
    /// the folder a thread works in (Ui.root.thread: its worktree, else its project's root)
    fn root_of(&self, id: &str) -> String;
    /// AT.Att.max: the attachment limit in bytes (setting files.max.mb, default 512 MB, between 1 and 4000)
    fn attach_cap(&self) -> u64 { 512 << 20 }
    /// the thread a fork was made from (the setting fork.<id>): "" for a thread that is no fork
    fn fork_source(&self, _id: &str) -> String { String::new() }
    /// a drag's shelf: (section, ids in order) of a thread or of the projects (sidebar::order_of)
    fn order_of(&self, _kind: &str, _id: &str) -> Option<(String, Vec<String>)> { None }
    /// the project a thread is in ("" for a chat in no project, or an unknown thread)
    fn project_of(&self, _id: &str) -> String { String::new() }
}

pub struct Dispatched { pub session: Value, pub cmds: Vec<Value>, pub next_target: Option<Value> }

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }

/// Fab.sync: the look the actor asks for when where the selected thread stands changed since the last ask (`@fab.at`), after the action's own commands, with the next `rid`.
pub(crate) fn fab_tail<F: Facts>(f: &F, hub: &str, session: &mut Value, cmds: &mut Vec<Value>) {
    let sel = s(session, "sel").to_string();
    if sel.is_empty() || sel.contains('~') || sel.starts_with("project-home-") || sel.starts_with('@') || !select::Facts::thread_exists(f, &sel) { return }
    let at = select::fab_at(f, &sel);
    let d = &session["drafts"];
    if at == s(d, "@fab.at") || at.ends_with('#') { return }
    // a running turn with a card already shown asks nothing, but the place is still noted: without it every turn after the first ends where the
    // last look was made ("completed" again) and the card (Buy it in the header) never sees the fab files that turn wrote
    if at.ends_with("#running") && !s(&session["info"], &format!("fab.line:{sel}")).is_empty() { patch::merge(session, &json!({"drafts": {"@fab.at": at}})); return }
    let rid = session["rid"].as_u64().unwrap_or(0);
    cmds.push(json!({"type": "send", "hub": hub, "text": format!("{{\"id\":{rid},\"m\":\"fab.look\",\"p\":{{\"thread\":{}}}}}", serde_json::to_string(&sel).unwrap_or_default())}));
    patch::merge(session, &json!({"rid": rid + 1, "drafts": {"@fab.at": at}}));
}

/// Accounts.rpc.params for every request an action sends: one about a thread bound to a named account (`p.thread`) carries `accountBinding` first (Ui.rpc applies it to all of them).
fn bind_all<F: Facts>(f: &F, cmds: &mut [Value]) {
    for c in cmds.iter_mut() {
        if c["type"] != "send" { continue }
        let Some(mut req) = c["text"].as_str().and_then(|x| serde_json::from_str::<Value>(x).ok()) else { continue };
        let Some(th) = req["p"]["thread"].as_str().map(str::to_string) else { continue };
        let Some(b) = composer::Facts::account_binding(f, &th) else { continue };
        req["p"] = composer::bind(req["p"].take(), Some(&b));
        c["text"] = json!(req.to_string());
    }
}

/// `params` is the object the hub builds for a view request (`session`, `action`, `value`, `cid`, `hub`, `now` in ms, `target`).
pub fn dispatch<F: Facts>(f: &F, params: &Value) -> Option<Dispatched> {
    dispatch_with_session(f, params, &params["session"])
}
/// Same as `dispatch`, taking the already-adopted `session` directly without cloning `params` (which holds `page`, `window`, `hubInfo`).
pub fn dispatch_with_session<F: Facts>(f: &F, params: &Value, in_session: &Value) -> Option<Dispatched> {
    let (hub, action, value) = (s(params, "hub"), s(params, "action"), s(params, "value"));
    if action.is_empty() { return None }
    let mut session = in_session.clone();
    let room;
    let sel = match params["target"]["kind"].as_str() {
        Some("room") if matches!(action, "attach-up" | "attach-end" | "detach") => {
            room = format!("room:{}",s(&params["target"],"id")); &room
        }
        Some("thread") => s(&params["target"], "id"), Some("bot") => s(in_session, "sel"), _ => "" }; // a bot's Chat is its thread
    // "back" (Back to the original, on a fork): the thread it was forked from is selected, as a click on its row would
    let back;
    let (action, value) = if action == "back" {
        let th = if value.is_empty() { sel } else { value.rsplit('|').next().unwrap_or("") };
        back = f.fork_source(th);
        if back.is_empty() || !select::Facts::thread_exists(f, &back) { return None }
        ("select", back.as_str())
    } else { (action, value) };
    let (cmds, next_target, has_fab) = if let Some(o) = composer::act_with_session(params, in_session, f) {
        patch::merge(&mut session, &o.session_patch); (o.cmds, None, false)
    } else if action == "fold" && value.len() > 1 && matches!(value.as_bytes()[0], b'0' | b'1') {
        // a run of tool calls opened or shut (Fold.run.open): "<1|0><first id>"; the choice is kept in the session's info as `fold:<id>`, which the rows read
        let key = format!("fold:{}", &value[1..]);
        patch::merge(&mut session, &json!({"info": {key: if value.as_bytes()[0] == b'1' { "1" } else { "0" }}})); (vec![], None, false)
    } else if let Some(o) = crate::commands::reorder::act(hub, in_session, action, value, &|k, i| f.order_of(k, i)) {
        patch::merge(&mut session, &o.session_patch); (o.cmds, o.next_target, false)
    } else if let Some(o) = cmdact::act(&cmdact::Req { hub, session: in_session, sel, action, value, title_of: &|t| f.title_of(t) }) {
        patch::merge(&mut session, &o.session_patch);
        // Remove project while one of its threads is on show: back to the start, as a deleted thread's Delete does (the thread stayed on
        // screen with a live composer, its project gone from the sidebar)
        let gone = removes_shown(action, value, &f.project_of(sel));
        if gone { patch::merge(&mut session, &json!({"sel": ""})); }
        (o.cmds, if gone { Some(json!({"kind": "recent", "id": ""})) } else { o.next_target }, false)
    } else if let Some(o) = thread_actions::act(f, hub, in_session, sel, action, value) {
        patch::merge(&mut session, &o.session_patch); (o.cmds, None, !o.look)
    } else if let Some(o) = pages::act_for(hub, in_session, sel, action, value, || {
        let root = crate::files::kicad::canonical::design_root(&f.root_of(sel));
        crate::present::viewer::has_management(&root)
    }) {
        patch::merge(&mut session, &o.session_patch); (o.cmds, None, !o.look)
    } else if action == "select" {
        let o = select::select(f, hub, in_session, value)?;
        patch::merge(&mut session, &o.session_patch); (o.cmds, Some(o.next_target), true)
    } else { return None };
    // the post-hook's Dv.sync / Mpage.sync / Fv.sync would add commands for what is on show now: not ported (the helper's)
    // (a Diff on show is followed by pages::dv_sync, which the presenter runs after every request)
    if thread_actions::syncs_pending(&session) && !pages::diff_only(&session) { return None }
    let mut cmds = cmds;
    bind_all(f, &mut cmds);
    if !has_fab { fab_tail(f, hub, &mut session, &mut cmds) }
    Some(Dispatched { session, cmds, next_target })
}

/// The facts over the presenter's `state::State`. The lean state keeps only the settings the policies read (state/policy.rs `lean_keeps`): `order.enabled`, `order.estimates` and
/// `account.thread.<t>.<provider>` are not among them, so over a lean state they read as unset (Ordering on, estimates on, no account binding): state is asked to keep those prefixes.
pub struct StateFacts<'a>(pub &'a crate::state::State);
/// `StateFacts` backed by `Store` so lean `State` hydrates rare `last_person_text` (Retry) from `events.jsonl` by `last_person_seq`.
pub struct StoreStateFacts<'a>(pub &'a crate::state::State, pub Option<&'a crate::store::Store>);
impl composer::Facts for StoreStateFacts<'_> {
    fn provider_of(&self, thread: &str) -> String { StateFacts(self.0).provider_of(thread) }
    fn last_person_text(&self, thread: &str) -> Option<String> {
        let sum = self.0.ext.sum.get(thread)?;
        if !sum.last_person.is_empty() { return Some(sum.last_person.clone()) }
        if sum.last_person_seq > 0 {
            if let Some(store) = self.1 {
                if let Ok(line) = store.get(sum.last_person_seq as usize - 1) {
                    if let Ok(v) = serde_json::from_str::<Value>(&line) {
                        if let Some(t) = v["text"].as_str().filter(|t| !t.is_empty()) { return Some(t.to_string()) }
                    }
                }
            }
        }
        None
    }
    fn bot_thread(&self, thread: &str) -> bool { StateFacts(self.0).bot_thread(thread) }
    fn bot_of(&self, thread: &str) -> Option<String> { StateFacts(self.0).bot_of(thread) }
    fn account_binding(&self, thread: &str) -> Option<String> { StateFacts(self.0).account_binding(thread) }
}
impl select::Facts for StoreStateFacts<'_> {
    fn thread_exists(&self, id: &str) -> bool { StateFacts(self.0).thread_exists(id) }
    fn turn_name(&self, id: &str) -> String { StateFacts(self.0).turn_name(id) }
    fn order_enabled(&self) -> bool { StateFacts(self.0).order_enabled() }
    fn estimates_on(&self) -> bool { StateFacts(self.0).estimates_on() }
}
impl Facts for StoreStateFacts<'_> {
    fn project_of(&self, id: &str) -> String { StateFacts(self.0).project_of(id) }
    fn title_of(&self, id: &str) -> String { StateFacts(self.0).title_of(id) }
    fn fork_source(&self, id: &str) -> String { StateFacts(self.0).fork_source(id) }
    fn order_of(&self, kind: &str, id: &str) -> Option<(String, Vec<String>)> { StateFacts(self.0).order_of(kind, id) }
    fn attach_cap(&self) -> u64 { StateFacts(self.0).attach_cap() }
    fn root_of(&self, id: &str) -> String { StateFacts(self.0).root_of(id) }
}
impl composer::Facts for StateFacts<'_> {
    fn provider_of(&self, thread: &str) -> String { self.0.threads.get(thread).map_or("claude".into(), |t| t.provider.clone()) }
    fn last_person_text(&self, thread: &str) -> Option<String> { self.0.ext.sum.get(thread).map(|x| x.last_person.clone()).filter(|t| !t.is_empty()) }
    fn bot_thread(&self, thread: &str) -> bool { self.0.bot_threads_has(thread) }
    fn bot_of(&self, thread: &str) -> Option<String> { self.0.bot_of_thread(thread) }
    fn account_binding(&self, thread: &str) -> Option<String> {
        let t = self.0.threads.get(thread)?;
        let raw = self.0.settings.get(&format!("account.thread.{thread}.{}", t.provider))?;
        if raw.is_empty() { return None }
        // Accounts.named: the binding's id is not empty (an unparsable binding reads as "!invalid", also not empty)
        let named = serde_json::from_str::<Value>(raw).ok().map_or(true, |j| !j["id"].as_str().unwrap_or("").is_empty());
        named.then(|| raw.clone())
    }
}
impl select::Facts for StateFacts<'_> {
    fn thread_exists(&self, id: &str) -> bool { self.0.threads.get(id).map_or(false, |t| !t.deleted) }
    fn turn_name(&self, id: &str) -> String { self.0.threads.get(id).map_or(String::new(), |t| if t.project.is_empty() { String::new() } else { t.turn.word().to_string() }) }
    fn order_enabled(&self) -> bool { self.0.settings.get("order.enabled").map_or(true, |v| v != "off") }
    fn estimates_on(&self) -> bool {
        self.0.settings.get("order.estimates").map_or(true, |v| v != "off") && !crate::settings::telemetry::off_by(|k| self.0.settings.get(k).cloned().unwrap_or_default())
    }
}
/// Whether an action removes the project of the thread on show (`shown_project`, its project id): Remove project on it.
pub fn removes_shown(action: &str, value: &str, shown_project: &str) -> bool {
    let raw = |x: &str| x.rsplit('|').next().unwrap_or("").to_string();
    action == "proj-remove" && !shown_project.is_empty() && raw(value) == raw(shown_project)
}
impl Facts for StateFacts<'_> {
    fn project_of(&self, id: &str) -> String { self.0.threads.get(id).map(|t| t.project.clone()).unwrap_or_default() }
    fn title_of(&self, id: &str) -> String { self.0.threads.get(id).map(|t| t.title.clone()).or_else(|| self.0.projects.get(id).map(|p| p.title.clone())).unwrap_or_default() }
    fn fork_source(&self, id: &str) -> String { self.0.settings.get(&format!("fork.{id}")).cloned().unwrap_or_default() }
    fn order_of(&self, kind: &str, id: &str) -> Option<(String, Vec<String>)> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        crate::sidebar::order_of(self.0, now, kind, id)
    }
    fn attach_cap(&self) -> u64 { self.0.settings.get("files.max.mb").and_then(|v| v.trim().parse::<u64>().ok()).map_or(512, |n| n.clamp(1, 4000)) << 20 }
    fn root_of(&self, id: &str) -> String {
        let Some(t) = self.0.threads.get(id) else { return String::new() };
        if !t.worktree.is_empty() { t.worktree.clone() } else { self.0.projects.get(&t.project).map_or(String::new(), |p| p.root.clone()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct M { exists: &'static str, running: bool }
    impl composer::Facts for M { fn bot_thread(&self, _: &str) -> bool { false } }
    impl select::Facts for M {
        fn thread_exists(&self, id: &str) -> bool { id == self.exists }
        fn turn_name(&self, _: &str) -> String { if self.running { "running".into() } else { "idle".into() } }
        fn order_enabled(&self) -> bool { true }
        fn estimates_on(&self) -> bool { true }
    }
    impl Facts for M { fn title_of(&self, _: &str) -> String { "T".into() } fn root_of(&self, _: &str) -> String { "/w/r".into() } }
    const T: &str = "t1700000002-3";
    fn params(action: &str, value: &str, session: Value) -> Value {
        json!({"hub": "http://127.0.0.1:3820", "cid": "parity-gpui", "now": 1793864523000u64, "target": {"kind": "thread", "id": T}, "action": action, "value": value, "session": session})
    }
    fn session() -> Value { json!({"sel": T, "rid": 2, "panel": false, "drafts": {T: "hello parity", "@boot": "", "@fab.at": "onon#t1700000002-3#idle"}, "info": {}}) }
    struct Acct(M);
    impl composer::Facts for Acct { fn bot_thread(&self, _: &str) -> bool { false } fn account_binding(&self, _: &str) -> Option<String> { Some("{\"id\":\"a1\",\"epoch\":2}".into()) } }
    impl select::Facts for Acct {
        fn thread_exists(&self, id: &str) -> bool { self.0.thread_exists(id) } fn turn_name(&self, id: &str) -> String { self.0.turn_name(id) }
        fn order_enabled(&self) -> bool { true } fn estimates_on(&self) -> bool { true }
    }
    impl Facts for Acct { fn title_of(&self, _: &str) -> String { "T".into() } fn root_of(&self, _: &str) -> String { "/w/r".into() } }
    /// Which thread Stop ends, for what the view shows when it arrives and what the button named.
    #[test] fn stop_ends_the_turn_it_was_pressed_in_and_no_other() {
        let f = Acct(M { exists: T, running: true });
        let stops = |target: Value, sel: &str, value: &str| {
            let p = json!({"hub": "http://127.0.0.1:3820", "cid": "c", "now": 1793864523000u64, "target": target, "action": "interrupt", "value": value,
                "session": {"sel": sel, "rid": 2, "panel": false, "drafts": {}, "info": {}}});
            let d = dispatch(&f, &p)?;
            let req: Value = d.cmds.iter().filter_map(|c| serde_json::from_str(c["text"].as_str()?).ok()).find(|r: &Value| r["m"] == "turn.interrupt")?;
            Some(req["p"]["thread"].as_str().unwrap().to_string())
        };
        let thread = |id: &str| json!({"kind": "thread", "id": id}); let it = Some(T.to_string());
        assert_eq!(stops(thread(T), T, T), it, "the thread on show");
        assert_eq!(stops(thread(T), T, &format!("http://127.0.0.1:3820|{T}")), it, "by the window's own key");
        assert_eq!(stops(thread(T), T, ""), it, "an older window names none");
        assert_eq!(stops(json!({"kind": "bot", "id": "b1"}), T, T), it, "a bot's chat is its thread");
        assert_eq!(stops(json!({"kind": "bot", "id": "b1"}), "", T), it, "a bot's chat before its first picture");
        assert_eq!(stops(json!({"kind": "recent", "id": ""}), "", T), it, "right after a start");
        assert_eq!(stops(thread("t1700000009-9"), "t1700000009-9", T), it, "another row was pressed meanwhile: the one it was pressed in");
        assert_eq!(stops(thread(T), T, "t1700000009-9"), None, "another hub's thread: nothing here stops");
        assert_eq!(stops(json!({"kind": "recent", "id": ""}), "", ""), None);
    }
    #[test] fn a_thread_bound_to_an_account_carries_the_binding_first() {
        let f = Acct(M { exists: T, running: false });
        let d = dispatch(&f, &params("interrupt", "", session())).unwrap();
        assert_eq!(d.cmds[0]["text"], json!("{\"id\":2,\"m\":\"turn.interrupt\",\"p\":{\"accountBinding\":\"{\\\"id\\\":\\\"a1\\\",\\\"epoch\\\":2}\",\"thread\":\"t1700000002-3\"}}"));
        let d = dispatch(&f, &params("send", "", session())).unwrap();
        let send = d.cmds.iter().find(|c| c["type"] == "send").unwrap()["text"].as_str().unwrap().to_string();
        assert!(send.contains("\"p\":{\"accountBinding\":"), "{send}");
        assert_eq!(d.session["outbox"]["2"].as_str().unwrap(), send, "the kept copy is the same text");
        let d = dispatch(&f, &params("answer", "a|b", session())).unwrap();
        assert!(!d.cmds[0]["text"].as_str().unwrap().contains("accountBinding"), "no thread in the params, no binding");
    }
}
