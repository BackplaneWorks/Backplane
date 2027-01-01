//! What a bot's message answers: the person's message it closes a loop for (bots/mail/loops.rs).
//!
//! A person's reply carries its reference in its own text (bots/reply.rs). A bot's message gets one beside it, under the setting
//! `reply.msg.<thread>/<message>`: an ordinary answer is already in the log when the hub knows that it closes a loop, and its words must stay what the bot
//! wrote. Clients get both the same way: `replyTo {id, quote}` on the entry. A message that closes loops of more than one of the person's messages has the
//! rest in `replyAlso`, the same shape; a client that does not know the field shows the first.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const PREFIX: &str = "reply.msg.";
/// the most messages one answer refers to
const MOST: usize = 8;

/// One of the person's messages that a bot's message answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ref { pub id: String, pub quote: String }

pub fn key(thread: &str, msg: &str) -> String { format!("{PREFIX}{thread}/{msg}") }
/// `reply.msg.<thread>/<msg>` back into (thread, msg)
pub fn parse_key(k: &str) -> Option<(&str, &str)> { k.strip_prefix(PREFIX)?.split_once('/').filter(|(t, m)| !t.is_empty() && !m.is_empty()) }
pub fn parse(raw: &str) -> Vec<Ref> { if raw.is_empty() { return vec![] } serde_json::from_str::<Vec<Ref>>(raw).unwrap_or_default().into_iter().filter(|r| !r.id.is_empty()).collect() }
/// The value with `add` in it, each message once, in the order they came.
pub fn merge(raw: &str, add: &[Ref]) -> String {
    let mut v = parse(raw);
    for r in add { if !r.id.is_empty() && v.len() < MOST && !v.iter().any(|x| x.id == r.id) { v.push(r.clone()) } }
    serde_json::to_string(&v).unwrap_or_default()
}
fn shown(r: &Ref) -> Value { json!({"id":r.id,"quote":r.quote.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("")}) }
/// The fields a client reads, on a message's entry (or the desktop's row).
pub fn attach(en: &mut Value, raw: &str) {
    let v = parse(raw); let Some(first) = v.first() else { return };
    en["replyTo"] = shown(first);
    if v.len() > 1 { en["replyAlso"] = v[1..].iter().map(shown).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn r(id: &str, quote: &str) -> Ref { Ref { id: id.into(), quote: quote.into() } }

    #[test]
    fn a_reference_is_kept_once_and_shown_as_a_reply() {
        let one = merge("", &[r("m1", "\n  Fix the login\nplease")]);
        let mut en = json!({"id":"a1"}); attach(&mut en, &one);
        assert_eq!(en, json!({"id":"a1","replyTo":{"id":"m1","quote":"Fix the login"}}));
        let two = merge(&one, &[r("m1", "again"), r("m2", "And the logo"), r("", "nobody")]);
        let mut en = json!({}); attach(&mut en, &two);
        assert_eq!(en, json!({"replyTo":{"id":"m1","quote":"Fix the login"},"replyAlso":[{"id":"m2","quote":"And the logo"}]}));
        let mut bare = json!({}); attach(&mut bare, ""); attach(&mut bare, "not json"); assert_eq!(bare, json!({}));
    }
    #[test]
    fn a_key_names_its_thread_and_message() {
        assert_eq!(parse_key("reply.msg.t1/tell:9"), Some(("t1", "tell:9"))); assert_eq!(parse_key("reply.msg.t1"), None);
    }
}
