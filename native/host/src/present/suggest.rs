//! The next prompt an agent's own CLI predicts after a turn, which an empty message box offers as ghost text (Tab takes it, nothing is sent).
//!
//! Only what the CLI itself says is used: Claude Code's `prompt_suggestion` line (`--prompt-suggestions`, documented for `-p` with stream-json).
//! The hub asks no model for one, on nobody's login. Claude Code makes it with a short request on the session's own prompt cache, which counts
//! toward the person's plan, so Settings can turn it off (`agent.suggest`), and the person's own Claude Code setting still holds.
//!
//! It is one short string a thread (`suggest.<thread>`), about the turn that just ended: the fold drops it with the thread's next turn, its next
//! message (not an agent's reply), one queued, and a switch of provider or session (state/mod.rs); a restore of the project's files ends it too (snapguard.rs), and `shown` says it only while the box waits for the person.
use crate::state::{State, Turn};
use serde_json::Value;

pub const ON: &str = "agent.suggest";
/// The first Claude Code release looked at that takes `--prompt-suggestions` (2.1.150 does not): an older one ends at once on a flag it does not know.
pub const CLAUDE_MIN: [u64; 3] = [2, 1, 160];
/// Longer than this is no prompt somebody would take unread.
const MAX: usize = 400;

pub fn key(thread: &str) -> String { format!("suggest.{thread}") }
pub fn on(setting: &str) -> bool { setting != "off" }
/// Whether this Claude Code takes the flag. An unknown version does not get it.
pub fn claude_can(version: Option<&[u64]>) -> bool { version.is_some_and(|v| v >= &CLAUDE_MIN[..]) }

/// The CLI's words as the box offers them: one line; None when there is nothing to offer.
pub fn clean(raw: &str) -> Option<String> {
    let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    // a dash or an ellipsis for "nothing", and an echo of the hub's own notes to the agent, are not a person's next words
    (text.chars().any(char::is_alphanumeric) && text.chars().count() <= MAX && !text.starts_with("[Backplane]")).then_some(text)
}

/// The guess of the turn a process just ended, held until the hub has written that turn's end. Lines are judged in the order the CLI wrote them:
/// only one after a turn's `result` and before anything of a next turn counts.
#[derive(Default)]
pub struct Guess { ended: bool, text: Option<String> }
impl Guess {
    /// Reads one line of the CLI, `session` the thread's; whether it was a prediction (which nothing else reads).
    pub fn line(&mut self, v: &Value, session: &str) -> bool {
        let kind = v["type"].as_str().unwrap_or("");
        if kind == "prompt_suggestion" {
            let its = v["session_id"].as_str().is_none_or(|s| s == session);
            if self.ended && its { self.text = clean(v["suggestion"].as_str().unwrap_or("")) }
            return true;
        }
        if !v["parent_tool_use_id"].as_str().unwrap_or("").is_empty() { return false } // a background subagent's
        match kind {
            "result" => { self.ended = true; self.text = None }
            "assistant" | "user" | "stream_event" => { self.ended = false; self.text = None }
            "system" if v["subtype"] == "init" => { self.ended = false; self.text = None }
            _ => {}
        }
        false
    }
    pub fn take(&mut self) -> Option<String> { self.text.take() }
}

/// What the thread's empty box offers now: nothing while a turn runs, a request waits for an answer (a taken "yes" must not look like one) or messages are queued.
pub fn shown<'a>(st: &'a State, thread: &str) -> Option<&'a str> {
    let mut kbuf = String::with_capacity(8 + thread.len());
    let enabled = on(st.settings.get(ON).map(String::as_str).unwrap_or(""));
    shown_with_buf(st, thread, enabled, &mut kbuf)
}

/// Zero-allocation variant of `shown` for batch callers that pre-check `suggest::on(...)` and reuse a key buffer.
pub fn shown_with_buf<'a>(st: &'a State, thread: &str, enabled: bool, kbuf: &mut String) -> Option<&'a str> {
    if !enabled { return None }
    kbuf.clear();
    kbuf.push_str("suggest.");
    kbuf.push_str(thread);
    let text = st.settings.get(kbuf.as_str()).map(String::as_str).filter(|v| !v.is_empty())?;
    let t = st.threads.get(thread)?;
    let waits = t.turn != Turn::Completed || t.pending > 0 || t.archived || t.deleted || st.queue.get(thread).is_some_and(|q| !q.is_empty());
    (!waits).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ended() -> State {
        let mut st = State::new();
        st.lean = true; // the clients' views are made from the lean copy: it must keep both keys
        for e in [json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/p","at":1}), json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"T","at":1}),
            json!({"$":"MessagePosted","thread":"t1","msg":"m1","role":"user","text":"go","at":2}), json!({"$":"TurnChanged","thread":"t1","state":"running","at":2}),
            json!({"$":"MessagePosted","thread":"t1","msg":"m2","role":"assistant","text":"done","at":3}), json!({"$":"TurnChanged","thread":"t1","state":"completed","at":3}),
            json!({"$":"SettingSet","key":key("t1"),"value":"run the tests","at":4})] { st.apply(&e); }
        st
    }
    #[test] fn it_is_offered_after_its_turn_and_gone_with_whatever_comes_next() {
        assert_eq!(shown(&ended(), "t1"), Some("run the tests"));
        assert_eq!(shown(&ended(), "t2"), None);
        for next in [json!({"$":"MessagePosted","thread":"t1","msg":"m3","role":"user","text":"x","at":5}), json!({"$":"MessagePosted","thread":"t1","msg":"m3","role":"system","text":"x","at":5}),
            json!({"$":"TurnChanged","thread":"t1","state":"running","at":5}), json!({"$":"ProviderSet","id":"t1","provider":"codex","model":"","at":5}),
            json!({"$":"TurnQueued","thread":"t1","msg":"q1","text":"later","at":5}), json!({"$":"SessionSet","id":"t1","session":"another","at":5}),
            json!({"$":"SettingSet","key":key("t1"),"value":"","at":5})] {
            let mut st = ended(); st.apply(&next);
            assert!(!st.settings.contains_key(&key("t1")), "{next}: kept");
            st.apply(&json!({"$":"TurnChanged","thread":"t1","state":"completed","at":6}));
            assert_eq!(shown(&st, "t1"), None, "{next}: an old one came back when the next turn ended");
        }
    }
    #[test] fn it_waits_while_the_box_is_not_the_persons_to_fill() {
        let mut st = ended(); st.apply(&json!({"$":"TurnQueued","thread":"t1","msg":"q1","text":"later","at":5})); st.apply(&json!({"$":"QueueRemoved","thread":"t1","msg":"q1","at":6})); assert_eq!(shown(&st, "t1"), None, "queued and taken out again");
        let late = json!({"$":"SettingSet","key":key("t1"),"value":"too late","at":6});
        let mut st = ended(); for e in [json!({"$":"TurnQueued","thread":"t1","msg":"q1","text":"later","at":5}), late.clone(), json!({"$":"QueueRemoved","thread":"t1","msg":"q1","at":7})] { st.apply(&e); }
        assert_eq!(shown(&st, "t1"), None, "it came while a message waited");
        let mut st = ended(); for e in [json!({"$":"TurnChanged","thread":"t1","state":"running","at":5}), late, json!({"$":"TurnChanged","thread":"t1","state":"completed","at":7})] { st.apply(&e); }
        assert_eq!(shown(&st, "t1"), None, "it came while the next turn ran");
        let mut st = ended(); st.apply(&json!({"$":"PendingChanged","thread":"t1","count":1,"at":5})); assert_eq!(shown(&st, "t1"), None, "an approval waits");
        st.apply(&json!({"$":"PendingChanged","thread":"t1","count":0,"at":6})); assert_eq!(shown(&st, "t1"), Some("run the tests"));
        let mut st = ended(); st.apply(&json!({"$":"SettingSet","key":ON,"value":"off","at":5})); assert_eq!(shown(&st, "t1"), None, "turned off: gone at once");
        st.apply(&json!({"$":"SettingSet","key":ON,"value":"on","at":6})); assert_eq!(shown(&st, "t1"), Some("run the tests"));
    }
    #[test] fn a_guess_counts_only_between_its_turns_result_and_the_next_turn() {
        let (said, res) = (|t: &str| json!({"type":"prompt_suggestion","suggestion":t,"session_id":"s"}), json!({"type":"result","session_id":"s"}));
        let after = |ls: &[Value]| { let mut g = Guess::default(); for l in ls { g.line(l, "s"); } g.take() };
        assert_eq!(after(&[res.clone(), said("a")]), Some("a".into()));
        assert_eq!(after(&[res.clone(), json!({"type":"system","subtype":"session_state_changed","state":"idle"}), said("a")]), Some("a".into()));
        assert_eq!(after(&[res.clone(), json!({"type":"assistant","parent_tool_use_id":"bg1"}), said("a")]), Some("a".into()), "a background subagent's line is no next turn");
        assert_eq!(after(&[said("a")]), None, "no turn ended");
        assert_eq!(after(&[res.clone(), json!({"type":"assistant"}), said("a")]), None, "the next turn began");
        assert_eq!(after(&[res.clone(), said("a"), json!({"type":"system","subtype":"init"}), res.clone()]), None, "the last turn's is not the next one's");
        assert_eq!(after(&[res.clone(), json!({"type":"prompt_suggestion","suggestion":"a","session_id":"other"})]), None, "another session's");
        let mut g = Guess::default(); assert!(g.line(&said("a"), "s") && !g.line(&res, "s"));
    }
    #[test] fn shown_with_buf_matches_shown() {
        let mut kbuf = String::with_capacity(32);
        let st_on = ended();
        assert_eq!(shown_with_buf(&st_on, "t1", true, &mut kbuf), shown(&st_on, "t1"));
        assert_eq!(shown_with_buf(&st_on, "t2", true, &mut kbuf), shown(&st_on, "t2"));
        let mut st_off = ended();
        st_off.apply(&json!({"$":"SettingSet","key":ON,"value":"off","at":5}));
        assert_eq!(shown_with_buf(&st_off, "t1", false, &mut kbuf), shown(&st_off, "t1"));
    }
    #[test] fn only_words_a_person_could_send_are_kept() {
        assert_eq!(clean("  now add\n tests "), Some("now add tests".into())); assert_eq!(clean("はい"), Some("はい".into()));
        for no in ["", " \n", "…", "—", "[Backplane] restarted"] { assert_eq!(clean(no), None, "{no:?}") }
        assert_eq!(clean(&"a".repeat(MAX + 1)), None);
    }
    #[test] fn an_old_or_unknown_claude_is_not_given_the_flag() {
        assert!(claude_can(Some(&[2, 1, 160])) && claude_can(Some(&[2, 1, 356])) && claude_can(Some(&[2, 2, 0])) && claude_can(Some(&[3])));
        assert!(!claude_can(Some(&[2, 1, 150])) && !claude_can(Some(&[1, 9, 999])) && !claude_can(None));
    }
}
