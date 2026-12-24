//! Slash commands in the composer: a draft that is one word starting with `/` is a command being typed;
//! the composer offers the commands whose name starts with it. Backplane's own come first (any provider), then Claude's (only in a Claude thread).

use super::slash_args::OWN;
/// The commands only a Claude thread has.
pub const CLAUDE: [(&str, &str); 2] = [("/compact", "Summarize the conversation to free context"), ("/context", "Show what fills the context window")];

#[path = "composer_token.rs"]
mod composer_token;
use composer_token::sep;
pub use composer_token::{clamp_caret, token_range_at};

/// The active token ending at `caret`.
pub fn token_at(draft: &str, caret: usize) -> &str {
    let (s, e) = token_range_at(draft, caret);
    &draft[s..e]
}

/// Refs.token: the word being typed, the draft's last, after its last separator ("" when the draft ends with one).
pub fn token(draft: &str) -> &str { draft.rsplit(sep).next().unwrap_or("") }

/// Slash.typing at `caret`: the draft starts with `/`, caret is still in that first word (no separator before caret, and either at end or before a separator).
pub fn typing_at(draft: &str, caret: usize) -> bool {
    let c = clamp_caret(draft, caret);
    c > 0 && draft.starts_with('/') && !draft[..c].chars().any(sep) && (c == draft.len() || draft[c..].starts_with(sep))
}

/// Slash.typing: the draft is one word, starting with "/", no separator yet.
pub fn typing(draft: &str) -> bool { draft.starts_with('/') && token(draft) == draft }

/// Slash.cmds: the commands whose name starts with "/" + `q`, in table order.
pub fn cmds(claude: bool, q: &str) -> Vec<(&'static str, String)> {
    let p = format!("/{q}");
    OWN.iter().filter(|s|s.word.starts_with(&p)).map(|s|(s.word,s.palette()))
        .chain(CLAUDE.iter().filter(|(n,_)|claude && n.starts_with(&p)).map(|(n,a)|(*n,a.to_string()))).collect()
}
pub fn names(cs: &[(&str, String)]) -> Vec<String> { cs.iter().map(|(n, _)| n.to_string()).collect() }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn slash_others_own_only() { assert_eq!(names(&cmds(false, "")), ["/btw", "/give", "/secret", "/settle", "/intent", "/project", "/new-project", "/spawn"]) }
}
