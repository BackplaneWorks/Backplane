//! Delete message: the trash under a message (a thread's, a bot chat's) or a room's post. It shows while the pointer is on the row, in a slot that is always
//! laid out (hidden, not absent: nothing moves on hover). One press asks in place ("Delete" and "Cancel" where the trash was, one message at a time); the second
//! sends the hub's `message.delete`. The hub decides: what it deletes leaves with the view's next picture, what it refuses comes back as its sentence.
//! The functions here are the decisions, pure, with their tests; ui.rs and bots.rs draw them.
use serde_json::{json, Value};

/// What `message.delete` deletes: a thread's message, or a room's post.
#[derive(Clone, Debug, PartialEq)]
pub enum Target { Message { thread: String, id: String }, Post { room: String, id: String } }
impl Target {
    pub fn params(&self) -> Value {
        match self { Target::Message { thread, id } => json!({"thread": thread, "msg": id}), Target::Post { room, id } => json!({"room": room, "post": id}) }
    }
    /// The key the confirm is held under (`Screens::delete_ask`): one message or post at a time.
    pub fn key(&self) -> String { match self { Target::Message { id, .. } => format!("m:{id}"), Target::Post { room, id } => format!("p:{room}:{id}") } }
}

/// Whether a timeline row offers Delete: a logged message of the person's or an agent's. Not the reply being streamed or the Working row (`@…`: no message yet),
/// not a message still on its way in (`unread`: the agent has not logged it), not a thread with no id.
pub fn deletable(thread: &str, kind: &str, id: &str, streaming: bool, unread: bool) -> bool {
    !thread.is_empty() && matches!(kind, "user" | "assistant") && !id.is_empty() && !id.starts_with('@') && !streaming && !unread
}
/// Whether a room's post offers Delete: the person's or a bot's, in a room of this machine. A guard's own note (`hub`) says why the room paused and stays.
/// One still on its way has no post at the hub to delete.
pub fn post_deletable(room: &str, id: &str, from: &str) -> bool { !room.is_empty() && !room.contains('~') && !id.is_empty() && !id.starts_with(super::unsent::LOCAL_PREFIX) && from != "hub" }

/// What the slot under a message shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Slot { /** the trash, visible only while the pointer is on the row */ Trash, /** Delete and Cancel, visible until one is pressed */ Confirm }
pub fn slot(ask: &str, t: &Target) -> Slot { if ask == t.key() { Slot::Confirm } else { Slot::Trash } }

/// The trash was pressed: this one is asked about (and no other).
pub fn press(ask: &mut String, t: &Target) { *ask = t.key(); }
/// Cancel, or Delete sent: nothing is asked about.
pub fn clear(ask: &mut String) { ask.clear(); }
/// The hub answered (`hub::answer_text`: which message it was, and its words): a refusal is the error the window shows; a yes names the row that leaves
/// the rows held (glue.rs `drop_row`), when its thread is the one on show. A confirm open by now is another message's, and stays.
pub fn replied(error: &mut String, selected: &str, ok: bool, answer: &str) -> Option<String> {
    let v: Value = serde_json::from_str(answer).unwrap_or(Value::Null); // (one that never reached the hub has plain words)
    if !ok { *error = v["error"].as_str().unwrap_or(answer).to_string(); return None }
    v["asked"]["msg"].as_str().filter(|_| v["asked"]["thread"] == selected).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn m(id: &str) -> Target { Target::Message { thread: "t1".into(), id: id.into() } }
    #[test] fn only_logged_messages_of_the_person_or_an_agent_offer_delete() {
        assert!(deletable("t1", "user", "m1", false, false)); assert!(deletable("t1", "assistant", "a1", false, false));
        assert!(!deletable("t1", "assistant", "@stream:t1", true, false), "the reply being written");
        assert!(!deletable("t1", "assistant", "@working:t1", false, false), "the Working row");
        assert!(!deletable("t1", "assistant", "a1", true, false)); assert!(!deletable("t1", "user", "c-1", false, true), "not logged yet");
        for k in ["fold", "act", "ask", "term", "handoff", "step", "note"] { assert!(!deletable("t1", k, "x1", false, false), "{k}") }
        assert!(!deletable("", "user", "m1", false, false)); assert!(!deletable("t1", "user", "", false, false));
        assert!(post_deletable("r1", "p1", "")); assert!(post_deletable("r1", "p1", "Ada")); assert!(!post_deletable("r1", "p1", "hub")); assert!(!post_deletable("L~r1", "p1", "")); assert!(!post_deletable("r1", "", ""));
    }
    #[test] fn two_quick_deletes_each_take_their_own_row() {
        let answer = |t: &Target, ok: bool, e: &str| { let x = json!({"ok": ok, "error": e, "asked": crate::hub::asked_for("message.delete", &t.params())}); crate::hub::answer_text(&x) };
        let mut e = String::new(); let (a, b) = (m("m1"), m("m2"));
        assert_eq!(replied(&mut e, "t1", true, &answer(&a, true, "")).as_deref(), Some("m1")); assert_eq!(replied(&mut e, "t1", true, &answer(&b, true, "")).as_deref(), Some("m2"));
        assert_eq!(replied(&mut e, "t2", true, &answer(&a, true, "")), None, "another thread is on show"); assert_eq!(e, "");
        assert_eq!(replied(&mut e, "t1", false, &answer(&b, false, "still being written")), None); assert_eq!(e, "still being written"); // i18n-ok: test
        assert_eq!(replied(&mut e, "t1", false, "the hub is away"), None); assert_eq!(e, "the hub is away"); // i18n-ok: test
        let p = Target::Post { room: "r1".into(), id: "p1".into() }; assert_eq!(replied(&mut e, "t1", true, &answer(&p, true, "")), None, "a room's posts come with its page");
    }
    #[test] fn one_press_asks_and_the_second_sends_what_the_hub_takes() {
        let mut ask = String::new(); let (a, b) = (m("m1"), m("m2"));
        assert_eq!(slot(&ask, &a), Slot::Trash);
        press(&mut ask, &a); assert_eq!((slot(&ask, &a), slot(&ask, &b)), (Slot::Confirm, Slot::Trash), "one at a time");
        press(&mut ask, &b); assert_eq!((slot(&ask, &a), slot(&ask, &b)), (Slot::Trash, Slot::Confirm), "asking about another drops the first");
        clear(&mut ask); assert_eq!(slot(&ask, &b), Slot::Trash, "Cancel");
        assert_eq!(a.params(), json!({"thread": "t1", "msg": "m1"}));
        let p = Target::Post { room: "r1".into(), id: "p1".into() }; assert_eq!(p.params(), json!({"room": "r1", "post": "p1"}));
        assert_ne!(p.key(), Target::Message { thread: "r1".into(), id: "p1".into() }.key(), "a post and a message of the same id are not one confirm");
    }
}
