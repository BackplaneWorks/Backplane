//! The next prompt an agent's CLI predicted (the hub's `suggest` of the open thread, host/src/present/suggest.rs) as ghost text in the empty message box.
//! Tab, or a click on its keycap, puts it in the box and sends nothing; Escape puts it away. A click on the words is a click in the box.

/// The predictions this window no longer offers, by thread: one put away with Escape, and one whose thread was just sent a message (the hub drops
/// it a moment later). Held only while the hub still says those very words, so the next one shows even when it is worded the same.
#[derive(Default)]
pub struct Away(std::collections::HashMap<String, String>);

impl Away {
    /// What the box of `thread` offers, of what the hub says (`hub`, "" for nothing).
    pub fn offer<'a>(&mut self, thread: &str, hub: &'a str) -> Option<&'a str> {
        let away = self.0.get(thread).is_some_and(|w| w == hub);
        if !away { self.0.remove(thread); }
        (!away && !hub.is_empty()).then_some(hub)
    }
    pub fn put(&mut self, thread: &str, hub: &str) { if !hub.is_empty() { self.0.insert(thread.into(), hub.into()); } }
}

/// Whether the box shows the ghost: the message box alone, empty, and no `@ / % ~` list over it (the list has Tab then).
pub fn shows(ctx: &str, text: &str, popup: bool) -> bool { /* i18n-ok: a key context */ ctx == "Composer" && text.is_empty() && !popup }

impl crate::Backplane {
    /// Escape: the ghost in the box goes, for this prediction. Whether there was one.
    pub(crate) fn suggest_away(&mut self, cx: &mut gpui::Context<Self>) -> bool {
        if self.input.read(cx).ghost_shown().is_none() { return false }
        self.suggest_spent();
        true
    }
    /// The open thread's prediction is used up in this window: put away, or a message was sent.
    pub(crate) fn suggest_spent(&mut self) {
        let t = &self.data["thread"];
        self.screens.suggest.put(t["id"].as_str().unwrap_or(""), t["suggest"].as_str().unwrap_or(""));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test] fn one_put_away_stays_away_until_the_hub_says_another() {
        let mut a = Away::default();
        assert_eq!(a.offer("t1", "run the tests"), Some("run the tests"));
        a.put("t1", "run the tests");
        assert_eq!(a.offer("t1", "run the tests"), None); assert_eq!(a.offer("t1", "run the tests"), None);
        assert_eq!(a.offer("t2", "run the tests"), Some("run the tests"), "another thread's is its own");
        assert_eq!(a.offer("t1", "commit it"), Some("commit it"));
        a.put("t1", "commit it"); assert_eq!(a.offer("t1", ""), None, "the next turn began");
        assert_eq!(a.offer("t1", "commit it"), Some("commit it"), "the same words again, after another turn");
        a.put("t1", ""); assert_eq!(a.offer("t1", "commit it"), Some("commit it"), "a message sent with none on show puts nothing away");
    }
    #[test] fn only_the_empty_message_box_shows_it() {
        assert!(shows("Composer", "", false));
        assert!(!shows("Composer", "@", true) && !shows("Composer", "", true) && !shows("Composer", "x", false) && !shows("AskInput", "", false) && !shows("CodeInput", "", false));
    }
}
