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
pub fn post_deletable(room: &str, id: &str, from: &str) -> bool { !room.is_empty() && !room.contains('~') && !id.is_empty() && from != "hub" }

/// What the slot under a message shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Slot { /** the trash, visible only while the pointer is on the row */ Trash, /** Delete and Cancel, visible until one is pressed */ Confirm }
pub fn slot(ask: &str, t: &Target) -> Slot { if ask == t.key() { Slot::Confirm } else { Slot::Trash } }

/// The trash was pressed: this one is asked about (and no other).
pub fn press(ask: &mut String, t: &Target) { *ask = t.key(); }
/// Cancel, or Delete sent: nothing is asked about.
pub fn clear(ask: &mut String) { ask.clear(); }
/// The hub answered: a refusal is the error the window shows; either way no confirm is left open.
pub fn replied(ask: &mut String, error: &mut String, ok: bool, why: &str) { ask.clear(); if !ok { *error = why.to_string(); } }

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
    #[test] fn the_hubs_answer_closes_the_confirm_and_a_refusal_is_shown() {
        let (mut ask, mut err) = (String::new(), String::new()); press(&mut ask, &m("m1"));
        replied(&mut ask, &mut err, true, ""); assert_eq!((ask.as_str(), err.as_str()), ("", ""));
        press(&mut ask, &m("m1")); replied(&mut ask, &mut err, false, "This message is part of the turn that is running."); assert_eq!((ask.as_str(), err.as_str()), ("", "This message is part of the turn that is running."));
    }
}
