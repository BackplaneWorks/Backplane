//! The next prompt an agent's CLI predicted (the hub's `suggest` of the open thread, host/src/present/suggest.rs) as ghost text in the empty message box.
//! Tab, or a click on its keycap, puts it in the box and sends nothing; Escape puts it away. A click on the words is a click in the box.
use std::time::{Duration, Instant};

/// How long a sent message hides predictions when its turn is never seen to run.
const SENT_FOR: Duration = Duration::from_secs(10);

/// The predictions this window no longer offers, by thread.
#[derive(Default)]
pub struct Away(std::collections::HashMap<String, Why>);
enum Why {
    /// Put away with Escape: while the hub still says those very words, so the next one shows even when it is worded the same.
    Escape(String),
    /// A message was sent here, then: what comes before its turn runs is about the turn before it. Over by itself after `SENT_FOR`: the turn may run unseen (another thread on show).
    Sent(Instant),
}

impl Away {
    /// What the box of `thread` offers of what the hub says (`hub`, "" for nothing), given whether a turn runs there.
    pub fn offer<'a>(&mut self, thread: &str, hub: &'a str, running: bool) -> Option<&'a str> {
        let over = match self.0.get(thread) { Some(Why::Escape(w)) => w != hub, Some(Why::Sent(at)) => running || at.elapsed() > SENT_FOR, None => false };
        if over { self.0.remove(thread); }
        (!running && !hub.is_empty() && !self.0.contains_key(thread)).then_some(hub)
    }
    pub fn escape(&mut self, thread: &str, hub: &str) { self.0.insert(thread.into(), Why::Escape(hub.into())); }
    pub fn sent(&mut self, thread: &str) { self.0.insert(thread.into(), Why::Sent(Instant::now())); }
}

/// Whether the box shows the ghost: the message box alone, empty, and no `@ / % ~` list over it (the list has Tab then).
pub fn shows(ctx: &str, text: &str, popup: bool) -> bool { /* i18n-ok: a key context */ ctx == "Composer" && text.is_empty() && !popup }

impl crate::Backplane {
    /// Escape: the ghost in the box goes, for this prediction. Whether there was one.
    pub(crate) fn suggest_away(&mut self, cx: &mut gpui::Context<Self>) -> bool {
        if self.input.read(cx).ghost_shown().is_none() { return false }
        let t = &self.data["thread"];
        self.screens.suggest.escape(super::attach::raw_id(t["id"].as_str().unwrap_or("")), t["suggest"].as_str().unwrap_or(""));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test] fn one_put_away_stays_away_until_the_hub_says_another() {
        let mut a = Away::default();
        assert_eq!(a.offer("t1", "run the tests", false), Some("run the tests"));
        a.escape("t1", "run the tests");
        assert_eq!(a.offer("t1", "run the tests", false), None); assert_eq!(a.offer("t1", "run the tests", false), None);
        assert_eq!(a.offer("t2", "run the tests", false), Some("run the tests"), "another thread's is its own");
        assert_eq!(a.offer("t1", "commit it", false), Some("commit it"));
        a.escape("t1", "commit it"); assert_eq!(a.offer("t1", "", false), None, "the next turn began");
        assert_eq!(a.offer("t1", "commit it", false), Some("commit it"), "the same words again, after another turn");
    }
    #[test] fn a_message_sent_ends_it_until_its_turn_has_run() {
        let mut a = Away::default();
        a.sent("t1");
        assert_eq!(a.offer("t1", "", false), None);
        assert_eq!(a.offer("t1", "about the turn before", false), None, "it came after the message was sent");
        assert_eq!(a.offer("t1", "", true), None);
        assert_eq!(a.offer("t1", "commit it", false), Some("commit it"));
        assert_eq!(a.offer("t1", "commit it", true), None, "a turn runs");
        a.0.insert("t1".into(), Why::Sent(Instant::now() - SENT_FOR - Duration::from_secs(1)));
        assert_eq!(a.offer("t1", "run the tests", false), Some("run the tests"), "its turn ran while another thread was on show");
    }
    #[test] fn only_the_empty_message_box_shows_it() {
        assert!(shows("Composer", "", false));
        assert!(!shows("Composer", "@", true) && !shows("Composer", "", true) && !shows("Composer", "x", false) && !shows("AskInput", "", false) && !shows("CodeInput", "", false));
    }
}
