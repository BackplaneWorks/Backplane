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
    fn account_params(&self, thread: &str) -> bool { StateFacts(self.0).account_params(thread) }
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
    fn account_params(&self, thread: &str) -> bool { self.account_binding(thread).is_some() }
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
mod answer_tests {
    use super::*;
    #[test] fn an_answer_action_becomes_ask_answer_with_the_next_rid() {
        // the shape Ui.answer makes: askid|answer, the answer may hold '|'
        let rid = 7u64; let (id, ans) = "q1-9|yes|always".split_once('|').unwrap();
        let text = format!("{{\"id\":{rid},\"m\":\"ask.answer\",\"p\":{{\"id\":{},\"answer\":{}}}}}", serde_json::to_string(id).unwrap(), serde_json::to_string(ans).unwrap());
        assert_eq!(text, r#"{"id":7,"m":"ask.answer","p":{"id":"q1-9","answer":"yes|always"}}"#);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct M { exists: &'static str, running: bool }
    impl composer::Facts for M { fn bot_thread(&self, _: &str) -> bool { false } fn account_params(&self, _: &str) -> bool { false } }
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
    #[test] fn removing_the_shown_threads_project_goes_back_to_the_start() {
        assert!(removes_shown("proj-remove", "p1", "p1"));
        assert!(removes_shown("proj-remove", "h|p1", "p1"));
        assert!(!removes_shown("proj-remove", "p2", "p1"), "another project: the thread stays");
        assert!(!removes_shown("proj-remove", "p1", ""), "a chat in no project, or nothing on show");
        assert!(!removes_shown("proj-rename", "p1", "p1"));
        struct P; impl composer::Facts for P { fn bot_thread(&self, _: &str) -> bool { false } fn account_params(&self, _: &str) -> bool { false } }
        impl select::Facts for P { fn thread_exists(&self, _: &str) -> bool { true } fn turn_name(&self, _: &str) -> String { "idle".into() } fn order_enabled(&self) -> bool { true } fn estimates_on(&self) -> bool { true } }
        impl Facts for P { fn title_of(&self, _: &str) -> String { "T".into() } fn root_of(&self, _: &str) -> String { "/w/r".into() } fn project_of(&self, _: &str) -> String { "p1".into() } }
        let d = dispatch(&P, &params("proj-remove", "p1", session())).unwrap();
        assert_eq!(d.session["sel"], json!(""), "{:?}", d.session); assert_eq!(d.next_target, Some(json!({"kind": "recent", "id": ""})));
        let d = dispatch(&P, &params("proj-remove", "p9", session())).unwrap();
        assert_eq!(d.session["sel"], json!(T)); assert!(d.next_target.is_none());
    }
    #[test] fn a_send_is_the_composers_and_merges_its_patch() {
        let d = dispatch(&M { exists: T, running: false }, &params("send", "", session())).unwrap();
        assert_eq!(d.session["rid"], json!(3)); assert_eq!(d.session["drafts"][T], json!(""));
        assert_eq!(d.cmds.len(), 3, "keep, send, scroll: the place did not change, no look");
        assert!(d.next_target.is_none());
    }
    #[test] fn select_is_mine_and_carries_its_own_look() {
        let mut s = session(); s["sel"] = json!(""); s["rid"] = json!(1); s["drafts"].as_object_mut().unwrap().remove("@fab.at");
        let d = dispatch(&M { exists: T, running: false }, &params("select", &format!("http://127.0.0.1:3820|{T}"), s)).unwrap();
        assert_eq!(d.session["sel"], json!(T)); assert_eq!(d.session["rid"], json!(2));
        assert_eq!(d.cmds.len(), 3); assert_eq!(d.next_target, Some(json!({"kind": "thread", "id": T})));
    }
    #[test] fn a_thread_action_is_the_commands_lanes_and_gets_the_look_tail() {
        // pin acts on the selected thread; the session never asked for a look at this place: the tail appends it after the action's own commands
        let mut s = session(); s["drafts"].as_object_mut().unwrap().remove("@fab.at");
        let d = dispatch(&M { exists: T, running: false }, &params("row-pin", T, s)).unwrap();
        let last = d.cmds.last().unwrap();
        assert_eq!(last["type"], json!("send")); assert!(last["text"].as_str().unwrap().contains("\"m\":\"fab.look\""));
        assert_eq!(d.session["drafts"]["@fab.at"], json!("onon#t1700000002-3#idle"));
        assert_eq!(d.session["rid"].as_u64(), Some(2 + d.cmds.iter().filter(|c| c["type"] == "send").count() as u64), "one rid per send: the pin's and the look's");
    }
    /// e2e n1110: an agent wrote the board's fab file in the thread's third turn and said "press Buy it"; the header had no Buy it until the window was
    /// reopened. Every turn after the first ended at the place of the last look, so nothing looked again.
    #[test] fn every_turn_that_ends_asks_for_the_card_again() {
        let looks = |c: &[Value]| c.iter().filter(|c| c["text"].as_str().map_or(false, |t| t.contains("\"m\":\"fab.look\""))).count();
        let mut s = session(); s["info"] = json!({format!("fab.line:{T}"): "No goal yet."}); // the card of the look made when the thread was opened
        for turn in 1..=3 {
            let mut c = vec![]; fab_tail(&M { exists: T, running: true }, "h", &mut s, &mut c);
            assert_eq!(looks(&c), 0, "turn {turn}: a card that is shown is not asked for while the turn runs");
            let rid = s["rid"].clone();
            let mut c = vec![]; fab_tail(&M { exists: T, running: false }, "h", &mut s, &mut c);
            assert_eq!(looks(&c), 1, "turn {turn} ended: its files (a new fab file) are looked at: {s}");
            assert_eq!(s["rid"].as_u64(), rid.as_u64().map(|r| r + 1), "one rid for the look, none for the note");
            let mut c = vec![]; fab_tail(&M { exists: T, running: false }, "h", &mut s, &mut c);
            assert_eq!(looks(&c), 0, "turn {turn}: the same place asks nothing more");
        }
    }
    #[test] fn answer_and_interrupt_are_one_numbered_request_each() {
        let f = M { exists: T, running: false };
        let d = dispatch(&f, &params("answer", "ask1|yes|really", session())).unwrap();
        assert_eq!(d.cmds[0]["text"], json!("{\"id\":2,\"m\":\"ask.answer\",\"p\":{\"id\":\"ask1\",\"answer\":\"yes|really\"}}"));
        assert_eq!(d.session["rid"], json!(3));
        let d = dispatch(&f, &params("interrupt", "", session())).unwrap();
        assert_eq!(d.cmds[0]["text"], json!("{\"id\":2,\"m\":\"turn.interrupt\",\"p\":{\"thread\":\"t1700000002-3\"}}"));
        let d = dispatch(&f, &params("copy", "x", session())).unwrap();
        assert!(d.cmds.is_empty() && d.session["rid"] == json!(2));
    }
    struct Acct(M);
    impl composer::Facts for Acct { fn bot_thread(&self, _: &str) -> bool { false } fn account_params(&self, _: &str) -> bool { true } fn account_binding(&self, _: &str) -> Option<String> { Some("{\"id\":\"a1\",\"epoch\":2}".into()) } }
    impl select::Facts for Acct {
        fn thread_exists(&self, id: &str) -> bool { self.0.thread_exists(id) } fn turn_name(&self, id: &str) -> String { self.0.turn_name(id) }
        fn order_enabled(&self) -> bool { true } fn estimates_on(&self) -> bool { true }
    }
    impl Facts for Acct { fn title_of(&self, _: &str) -> String { "T".into() } fn root_of(&self, _: &str) -> String { "/w/r".into() } }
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
    #[test] fn what_nobody_owns_is_none() {
        let f = M { exists: T, running: false };
        for a in ["", "fm-open", "settings"] { assert!(dispatch(&f, &params(a, "x", session())).is_none(), "{a}") }
        let mut open = session(); open["panel"] = json!(true); open["info"] = json!({format!("view.kind:{T}"): "mech"});
        assert!(dispatch(&f, &params("send", "", open)).is_none(), "a Mech page not yet asked for: Mpage.sync would ask, not ported");
        let mut diff = session(); diff["panel"] = json!(true); diff["info"] = json!({format!("view.kind:{T}"): "diff"});
        assert!(dispatch(&f, &params("send", "", diff)).is_some(), "a Diff on show is followed by pages::dv_sync, after the request");
        assert!(dispatch(&f, &params("select", "h|unknown", session())).is_none());
    }
    #[test] fn back_on_a_fork_selects_the_thread_it_was_forked_from() {
        let mut st = crate::state::State::new();
        for e in [json!({"$":"ProjectCreated","id":"p","title":"P","root":"/p","at":1}), json!({"$":"ThreadCreated","id":"t1","project":"p","title":"One","at":2}),
            json!({"$":"ThreadCreated","id":"t2","project":"p","title":"Two","at":3}), json!({"$":"SettingSet","key":"fork.t2","value":"t1","at":4})] { assert!(st.apply(&e)); }
        let f = StateFacts(&st);
        let p = json!({"hub":"h","action":"back","value":"","target":{"kind":"thread","id":"t2"},"session":{"sel":"t2","rid":3,"drafts":{},"info":{}}});
        let o = dispatch(&f, &p).expect("back is ported"); assert_eq!(o.next_target.unwrap()["id"], "t1");
        let mut p1 = p.clone(); p1["target"]["id"] = json!("t1"); p1["session"]["sel"] = json!("t1");
        assert!(dispatch(&f, &p1).is_none(), "a thread that is no fork has nowhere to go back to");
    }
    #[test] fn lean_state_hydrates_last_person_from_store_without_retaining_text() {
        let d = crate::plat::tmp::dir("dispatch-lean-retry");
        let p = d.join("events.jsonl");
        let l1 = r#"{"$":"ThreadCreated","id":"t1","project":"p","title":"One","at":1}"#;
        let l2 = r#"{"$":"MessagePosted","thread":"t1","msg":"m1","role":"user","text":"rebuild the LDO layout","at":2}"#;
        std::fs::write(&p, format!("{l1}\n{l2}\n")).unwrap();
        let store = crate::store::Store::open(&p).unwrap();
        let mut st = crate::state::State::new();
        st.lean = true;
        assert!(st.apply_line(l1));
        assert!(st.apply_line(l2));
        let sum = &st.ext.sum["t1"];
        assert!(sum.last_person.is_empty(), "lean mode must not retain full prompt text in RAM");
        assert_eq!(sum.last_person_seq, 2);
        let facts = StoreStateFacts(&st, Some(&store));
        assert_eq!(composer::Facts::last_person_text(&facts, "t1").as_deref(), Some("rebuild the LDO layout"));
    }
}
