//! How a message reaches a Claude turn that is running.
//!
//! Measured with Claude Code 2.1.356 (25 Dec 2026). A line with `priority: "now"` lets a running Bash command finish, but refuses every call of the same step that had
//! not started ("The user doesn't want to take this action right now. STOP ..."), cancels an open permission question and ends the turn: the message starts a new one. A line with
//! "next" refuses nothing: it is read right after the running step's calls, in the same turn, or starts the next turn when no call follows. ("later" waits for
//! the turn's end: never used here, nothing may queue behind a turn.)
//!
//! A running call of an MCP server is not let finish by "now": it is cut off ("interrupted before a result was received"). "next" waits for it.
//! An interrupt leaves a waiting message of either kind queued, and the CLI then starts a turn with it by itself: a Stop withdraws them first (`cancel_async_message`).
//!
//! So the person's own message goes `now`, and a message nobody typed here (a room post, a report, a wake, mail, another thread's or a bot's message) goes `next`.
use super::cmds::{self, Cmds};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// "1": every message goes `now` again, as before.
pub const ALWAYS_NOW: &str = "BACKPLANE_MESSAGES_NOW";
pub fn always_now() -> bool { std::env::var(ALWAYS_NOW).is_ok_and(|v| v == "1") }

/// A message that no person typed. One without an origin is the person's: typed in a thread or to a bot, or what their click on a plan, an order or a retry says.
/// So is their own post in a room, which reaches each member as the room's (`origin`: who from, what kind).
pub fn automatic(person: bool, role: &str, origin: Option<(&str, &str)>) -> bool { !person && origin != Some(("person", "room")) && (role == "system" || origin.is_some()) }

/// The line's priority. `next` only into a running turn of a Claude measured to take it so; else `now`, as before (on an idle process it is just the next turn).
pub fn priority(auto: bool, busy: bool, takes_next: bool, always_now: bool) -> &'static str { if auto && busy && takes_next && !always_now { "next" } else { "now" } }

/// What the agent is told ahead of a message that went `now` over calls that had not started, or over an open permission question.
pub const CALLS: &str = "This message came in while tool calls of yours were still open. A call that just came back as \u{201C}The user doesn't want to take this action right now\u{201D} never started: this message arrived before it, and nobody declined it. Run it again if it is still needed.";
pub const ASK: &str = "This message came in while a permission question of yours was open. The question was closed by the message, and nobody declined it: that call never started. Run it again if it is still needed.";
/// What a hub tool that only waits says when it ends early for a message.
pub const WAIT_ENDED: &str = "Ended early: a message for you came in and follows this step. Wait again if you still need to.";
pub fn note(open_calls: usize, open_asks: usize) -> Option<&'static str> { if open_asks > 0 { Some(ASK) } else if open_calls > 1 { Some(CALLS) } else { None } }
pub fn wrap(note: &str, text: &str) -> String { format!("<message_arrived>\n{note}\n</message_arrived>\n\n{text}") }

/// What the hub knows of one Claude process between its lines.
#[derive(Default)]
pub struct Arrive {
    /// its version is one measured to take `next` (its init line says it)
    pub takes_next: bool,
    /// its init line named an older version: a Stop does as it did before
    pub old: bool,
    /// main-agent tool calls without a result. With two or more, all but the first wait for it (or run beside it, when they only read); 787 of 797 arrivals then had one refused, and 0 of 3433 with one open
    calls: HashSet<String>,
    /// automatic messages the process has not read yet: (uuid, message id, text), oldest first
    pub held: Vec<(String, String, String)>,
    /// the same of what starts a turn, until it does: only a Stop needs it (a start that fails is tried again by itself)
    pub first: Vec<(String, String, String)>,
    /// messages a Stop withdrew and put into the ride: uuid, message id
    pub withdrawn: Vec<(String, String)>,
    /// what waited and went into a running turn as one line: its message id, and whether the person's answer to a card is in it (agents/audience.rs)
    pub rode: HashMap<String, bool>,
}
impl Arrive {
    pub fn open(&self) -> usize { self.calls.len() }
    /// Stop ended the turn: its calls are not open any more. The next message must not have the agent run them again.
    pub fn stopped(&mut self) { self.calls.clear() }
    /// The process had read a withdrawn message after all: the ids, to be taken out of the ride again. Its `started` says so. A refused withdrawal (`cancelled: false`, which
    /// names no message) does not: Claude Code 2.1.356 also refuses one it has queued and is about to begin, and then cancels it unread.
    pub fn read_after_all(&mut self, v: &Value) -> Vec<String> {
        if v["type"] != "command_lifecycle" || v["state"] == "queued" { return vec![] }
        let (its, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.withdrawn).into_iter().partition(|(u, _)| v["command_uuid"] == u.as_str()); self.withdrawn = rest;
        if v["state"] == "cancelled" { vec![] } else { its.into_iter().map(|(_, id)| id).collect() }
    }
    /// A line the process wrote (`cmds`: the ledger once it has seen the line).
    pub fn see(&mut self, v: &Value, cmds: &Cmds) {
        if v["type"] == "system" && v["subtype"] == "init" { self.takes_next = cmds::since(v["claude_code_version"].as_str().unwrap_or(""), cmds::NEXT_MIN); self.old = !self.takes_next }
        if v["type"] == "result" { self.calls.clear() }
        if v["parent_tool_use_id"].as_str().unwrap_or("").is_empty() {
            for b in v["message"]["content"].as_array().into_iter().flatten() {
                match (v["type"].as_str(), b["type"].as_str()) {
                    (Some("assistant"), Some("tool_use")) if !cmds.ending() => { if let Some(id) = b["id"].as_str() { self.calls.insert(id.into()); } }
                    (Some("user"), Some("tool_result")) => { if let Some(id) = b["tool_use_id"].as_str() { self.calls.remove(id); } }
                    _ => {}
                }
            }
        }
        if cmds::moves(v) { for xs in [&mut self.held, &mut self.first] { xs.retain(|(u, _, _)| cmds.state(u) <= 1) } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test] fn the_persons_message_goes_now_and_an_automatic_one_next_only_where_that_was_measured() {
        assert!(!automatic(true, "user", None) && !automatic(false, "user", None) && !automatic(false, "user", Some(("person", "room"))));
        assert!(automatic(false, "user", Some(("t2", "room"))) && automatic(false, "user", Some(("bot:b1", "bot"))) && automatic(false, "system", None));
        assert_eq!(priority(true, true, true, false), "next");
        for (auto, busy, takes, always) in [(false, true, true, false), (true, false, true, false), (true, true, false, false), (true, true, true, true)] { assert_eq!(priority(auto, busy, takes, always), "now") }
        assert!(cmds::since("2.1.356", cmds::NEXT_MIN) && cmds::since("2.2.0", cmds::NEXT_MIN) && !cmds::since("2.1.355", cmds::NEXT_MIN) && !cmds::since("", cmds::NEXT_MIN));
    }
    #[test] fn the_note_is_given_only_when_a_call_waits_behind_another_or_a_question_is_open() {
        assert_eq!((note(0, 0), note(1, 0), note(2, 0), note(1, 1)), (None, None, Some(CALLS), Some(ASK)));
        let mut a = Arrive::default(); let c = Cmds::new();
        let call = |id: &str, parent: Value| json!({"type":"assistant","parent_tool_use_id":parent,"message":{"content":[{"type":"tool_use","id":id}]}});
        a.see(&call("a", Value::Null), &c); a.see(&call("b", Value::Null), &c); a.see(&call("sub", json!("a")), &c); assert_eq!(a.open(), 2, "a subagent's calls are not the turn's");
        a.see(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a"}]}}), &c); assert_eq!(a.open(), 1);
        a.see(&json!({"type":"result"}), &c); assert_eq!(a.open(), 0);
        // Stop: the turn's calls are forgotten, and one read only now is not counted, also with the next message sent already; that message's own turn counts again
        let c = Cmds::new().accept("u1").sent("u1"); let lc = |u: &str| json!({"type":"command_lifecycle","command_uuid":u,"state":"started"}); let c = c.see(&lc("u1"));
        a.see(&call("d", Value::Null), &c); assert_eq!(a.open(), 1); let c = c.stop(&[]); a.stopped(); assert_eq!(a.open(), 0);
        let c = c.accept("u2").sent("u2"); a.see(&call("e", Value::Null), &c); assert_eq!(a.open(), 0);
        let c = c.see(&lc("u2")); a.see(&call("f", Value::Null), &c); assert_eq!(a.open(), 1);
        // a turn Claude woke by itself, with no command of ours: its calls count
        let c = Cmds::new().see(&json!({"type":"system","subtype":"init","claude_code_version":"2.1.356"})); assert!(c.wake); let mut a = Arrive::default();
        a.see(&call("g", Value::Null), &c); a.see(&call("h", Value::Null), &c); assert_eq!(note(a.open(), 0), Some(CALLS));
    }
    #[test] fn a_withdrawn_message_the_process_had_read_leaves_the_ride_again() {
        let mut a = Arrive { withdrawn: vec![("u1".into(), "m1".into()), ("u2".into(), "m2".into())], ..Default::default() };
        let lc = |u: &str, s: &str| json!({"type":"command_lifecycle","command_uuid":u,"state":s}); let none: Vec<String> = vec![];
        assert_eq!(a.read_after_all(&json!({"type":"control_response","response":{"request_id":"drop-u1","response":{"cancelled":false}}})), none, "refused, and not read");
        assert_eq!((a.read_after_all(&lc("u1", "queued")), a.read_after_all(&lc("u1", "cancelled")), a.read_after_all(&lc("u1", "started"))), (none.clone(), none.clone(), none.clone()));
        assert_eq!((a.read_after_all(&lc("u2", "started")), a.read_after_all(&lc("u2", "cancelled"))), (vec!["m2".to_string()], none));
    }
    #[test] fn a_held_message_is_let_go_when_the_process_starts_it() {
        let c = Cmds::new().accept("p").sent("p").accept("m").sent("m"); let mut a = Arrive::default(); a.held.push(("m".into(), "id".into(), "x".into()));
        let lc = |u: &str, s: &str| json!({"type":"command_lifecycle","command_uuid":u,"state":s});
        let c = c.see(&lc("p", "started")); a.see(&lc("p", "started"), &c); assert_eq!(a.held.len(), 1);
        let c = c.see(&lc("m", "started")); a.see(&lc("m", "started"), &c); assert!(a.held.is_empty());
    }
}
