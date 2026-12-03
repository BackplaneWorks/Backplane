//! #1304: a message the person sends into a running turn gets an answer. Claude Code takes a `priority: "now"` line as one more text block after
//! the tool results of the step in flight, and Fable 5.2 answered it in its thinking, which the person does not see, then went on with its tools
//! (measured: 86 s, 90 s and nothing in 300 s before a visible reply; in the issue, 15 minutes). A note asking for a text reply did not change that
//! (71 s, 155 s, 262 s); a note asking for a tool call did: the model is calling tools, and `thread_reply` posts its words in the thread at once
//! (5 s, three runs of three). Codex starts its turn again with the message as the prompt; it gets the same note (and called the tool with
//! `message` for `text`: both are taken).
//! So the person's own mid-turn message goes to the agent with the note ahead of it (`wrap`); a bot's, another thread's or a report's does not: no one
//! waits on those.
//! There is no "hasn't answered your message yet" notice any more: the hub cannot tell a model still thinking about the message (no output for
//! minutes at a high effort) from one that went past it, and the notice kept showing over threads that were only thinking.

/// What the agent is told ahead of the person's mid-turn message.
pub const NOTE: &str = "The person sent this message while you work and is waiting for your answer. Answer them now, before any other tool call: call the Backplane tool `thread_reply` (mcp__backplane__thread_reply) with your answer as `text` (it posts it in the thread at once; they do not see your thinking). Answer what they ask (asked for a status, say where the work stands and what is next), briefly, then carry on with the work.";
/// The person's mid-turn message as the agent gets it: the note, then their words as they wrote them.
pub fn wrap(text: &str) -> String { format!("<sent_while_you_work>\n{NOTE}\n</sent_while_you_work>\n\n{text}") }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn the_note_comes_first_and_the_words_stay_whole() {
        let w = wrap("Status?\nand the pins?"); assert!(w.starts_with("<sent_while_you_work>\n")); assert!(w.contains("before any other tool call")); assert!(w.contains("`thread_reply`")); assert!(w.ends_with("\n\nStatus?\nand the pins?"));
    }
}
