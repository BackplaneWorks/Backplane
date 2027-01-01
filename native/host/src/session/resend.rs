//! Retry: the newest message the person wrote in a thread, whole, to be sent once more.
//!
//! Only a line that IS that message of that thread is ever taken. The line number the state holds is where the search begins, never the proof: it once ran
//! ahead of the log (Dec 2026), and Retry then said there was no message, or could have taken whatever stood on that line.
use super::composer::Resend;
use crate::{api::FarView, state::{fam::turnend::policy_direct, State, Turn}, store::Store};
use serde_json::Value;

/// How far back the log is searched when the state's line number is wrong.
const BACK: usize = 50_000;
/// How many pages of a linked machine's thread are looked through.
const PAGES: usize = 20;
/// The lines after a message in which its `MessageAttached` line can stand (data/mod.rs `attachments_of`).
const AFTER: usize = 13;
/// The event of `line` when it is the person's message `id` in `thread`.
fn message(line: &str, thread: &str, id: &str) -> Option<Value> {
    if !line.contains(id) { return None }
    let v: Value = serde_json::from_str(line).ok()?;
    (v["$"] == "MessagePosted" && v["thread"] == thread && v["msg"] == id && v["role"] == "user").then_some(v)
}
fn made(v: &Value, id: &str, running: bool, after: impl Iterator<Item = String>) -> Option<Resend> {
    let text = v["text"].as_str().filter(|t| !t.trim().is_empty())?.to_string();
    let attachments = match v.get("attachments") { Some(a) => a.clone(), None => after.take(AFTER).filter(|l| l.contains("\"MessageAttached\"")).filter_map(|l| serde_json::from_str::<Value>(&l).ok())
        .find(|a| a["$"] == "MessageAttached" && a["thread"] == v["thread"] && a["msg"] == v["msg"]).map_or(Value::Null, |a| a["attachments"].clone()) };
    Some(Resend { id: id.to_string(), text, attachments, running })
}
fn running(st: &State, thread: &str) -> bool { st.threads.get(thread).is_some_and(|t| t.turn == Turn::Running) }

/// A thread of this hub.
pub fn own(st: &State, store: Option<&Store>, thread: &str) -> Option<Resend> {
    let sum = st.ext.sum.get(thread)?;
    let (id, run) = (sum.person_id.to_string(), running(st, thread));
    let Some(store) = store else { return Some(Resend { id, text: Some(sum.last_person.to_string()).filter(|t| !t.trim().is_empty())?, attachments: Value::Null, running: run }) };
    if id.is_empty() { return None }
    let len = store.len();
    let at = |i: usize| store.get(i).ok().and_then(|l| message(&l, thread, &id));
    let hit = (sum.last_person_seq as usize).checked_sub(1).filter(|i| *i < len).and_then(|i| at(i).map(|v| (i, v)));
    let (i, v) = hit.or_else(|| {
        let mut end = len; let floor = len.saturating_sub(BACK);
        while end > floor {
            let from = end.saturating_sub(1000).max(floor);
            let lines = store.range(from, end).ok()?;
            if let Some(x) = lines.iter().enumerate().rev().find_map(|(k, l)| message(l, thread, &id).map(|v| (from + k, v))) { return Some(x) }
            end = from;
        }
        None
    })?;
    made(&v, &id, run, (i + 1..len).map_while(|k| store.get(k).ok()))
}
/// A thread of a linked machine, from this hub's mirror of it (`<link>~<id>`; `st` the mirror's state).
pub fn far(st: &State, view: &dyn FarView, thread: &str) -> Option<Resend> {
    let (mut before, mut row) = (0, None);
    for _ in 0..PAGES { // (a long turn stands after the message)
        let rows = view.page(thread, before, if before == 0 { 32 } else { 200 })?.rows;
        let Some(oldest) = rows.iter().map(|r| r.ord).min() else { break };
        row = rows.into_iter().filter(|r| r.thread == thread && r.kind == "msg" && r.role == "user" && policy_direct(&r.id, &r.text)).max_by_key(|r| r.seq);
        if row.is_some() || oldest == 0 || oldest == before { break }
        before = oldest;
    }
    let row = row?;
    let link = crate::net::far::link(thread); let n = row.seq as usize;
    let v = message(&view.event(&link, n)?, thread, &row.id)?;
    made(&v, &row.id, running(st, thread), (n + 1..).map_while(|k| view.event(&link, k)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::composer::{act, again_id, Facts};
    use serde_json::json;
    fn store(name: &str, log: &[Value]) -> (crate::plat::tmp::TempDir, Store) {
        let dir = crate::plat::tmp::dir(name); let path = dir.join("events.jsonl");
        std::fs::write(&path, log.iter().map(|e| e.to_string() + "\n").collect::<String>()).unwrap();
        let s = Store::open(&path).unwrap(); (dir, s)
    }
    fn state(log: &[Value]) -> State { let mut st = State::new(); st.lean = true; for e in log { st.apply(e); } st }
    fn post(th: &str, id: &str, role: &str, text: &str) -> Value { json!({"$":"MessagePosted","thread":th,"msg":id,"role":role,"text":text,"at":5}) }
    fn thread(id: &str) -> Value { json!({"$":"ThreadCreated","id":id,"project":"","title":id,"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}) }
    fn log() -> Vec<Value> { vec![thread("t1"), thread("t2"), post("t1", "u1", "user", "old words"), post("t1", "u2", "user", "look at this\n\n[attachment: /a/plan.png]"),
        json!({"$":"TurnChanged","thread":"t1","state":"running","at":5}), json!({"$":"MessageAttached","thread":"t2","msg":"u2","attachments":[{"id":"other"}],"at":5}),
        json!({"$":"MessageAttached","thread":"t1","msg":"u2","attachments":[{"id":"plan"}],"at":5}), post("t1", "a1", "assistant", "an answer"), post("t2", "v1", "user", "another thread's words"), json!({"$":"TurnChanged","thread":"t1","state":"failed","at":6})] }

    #[test] fn only_the_persons_newest_message_of_that_thread_is_taken_whatever_line_the_state_names() {
        let log = log(); let (_d, s) = store("resend-own", &log); let mut st = state(&log);
        // right, one early (the older message), on another thread's message, on an answer, past the end, none
        for line in [4, 3, 9, 8, 99, 0] {
            st.ext.sum.get_mut("t1").unwrap().last_person_seq = line;
            assert_eq!(own(&st, Some(&s), "t1"), Some(Resend { id: "u2".into(), text: "look at this\n\n[attachment: /a/plan.png]".into(), attachments: json!([{"id":"plan"}]), running: false }), "line {line}");
        }
        st.ext.sum.get_mut("t1").unwrap().person_id = "gone".into();
        assert_eq!(own(&st, Some(&s), "t1"), None, "a message the log does not have is not replaced by another");
        assert_eq!(own(&st, Some(&s), "t9"), None);
    }

    struct Given(Option<Resend>);
    impl Facts for Given { fn bot_thread(&self, _: &str) -> bool { false } fn last_person(&self, _: &str) -> Option<Resend> { self.0.as_ref().map(|r| Resend { id: r.id.clone(), text: r.text.clone(), attachments: r.attachments.clone(), running: r.running }) } }
    fn press(id: &str, running: bool, rid: u64) -> Vec<Value> {
        let f = Given(Some(Resend { id: id.into(), text: "go".into(), attachments: json!([{"id":"plan"}]), running }));
        act(&json!({"action":"retry","hub":"h","cid":"c","now":5000,"session":{"sel":"t1","rid":rid}}), &f).unwrap().cmds
    }
    fn request(c: &[Value]) -> Value { serde_json::from_str::<Value>(c[0]["text"].as_str().unwrap()).unwrap()["p"].clone() }
    #[test] fn two_presses_name_one_copy_and_a_press_after_it_was_taken_sends_nothing() {
        let (a, b) = (request(&press("u2", false, 1)), request(&press("u2", false, 2)));
        assert_eq!((&a["msg"], &a["text"], &a["attachments"], &a["retry"]), (&json!("again-1-u2"), &json!("go"), &json!([{"id":"plan"}]), &json!(true))); assert_eq!(a["msg"], b["msg"]);
        assert!(press("again-1-u2", true, 3).is_empty(), "the copy is at work");
        assert_eq!(request(&press("again-1-u2", false, 4))["msg"], "again-2-u2", "it failed too: again");
        assert_eq!(request(&press("u2", true, 5))["msg"], "again-1-u2", "a turn that hangs can be tried again");
        assert_eq!(again_id("again-x"), "again-1-again-x");
    }

    struct Mirror(Vec<Value>);
    impl FarView for Mirror {
        fn has(&self, _: &str) -> bool { true }
        fn page(&self, thread: &str, _: u64, _: usize) -> Option<crate::model::Page> {
            let (_d, s) = store("resend-far", &self.0); let mut m = crate::model::Model::default();
            for (i, e) in self.0.iter().enumerate() { m.apply_line(i as u32 + 1, &e.to_string()); }
            m.page(&s, thread, 0, 32).ok()
        }
        fn latest_context(&self, _: &str) -> Vec<crate::model::Row> { vec![] }
        fn event(&self, link: &str, n: usize) -> Option<String> { assert_eq!(link, "m1"); self.0.get(n.checked_sub(1)?).map(Value::to_string) }
    }
    #[test] fn a_message_in_a_thread_of_a_linked_machine_is_found_in_its_mirror() {
        let mut log = vec![thread("m1~t1"), post("m1~t1", "u1", "user", "old"), post("m1~t1", "phone-7", "user", &"long words ".repeat(4000)), json!({"$":"MessageAttached","thread":"m1~t1","msg":"phone-7","attachments":[{"id":"pic"}],"at":5})];
        log.push(post("m1~t1", "t:m1~t9:3", "user", "from another thread")); log.push(json!({"$":"TurnChanged","thread":"m1~t1","state":"failed","at":6}));
        let r = far(&state(&log), &Mirror(log.clone()), "m1~t1").unwrap();
        assert_eq!((r.id.as_str(), r.text.len(), r.attachments, r.running), ("phone-7", 44_000, json!([{"id":"pic"}]), false));
    }
}
