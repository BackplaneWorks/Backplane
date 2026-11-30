//! Slash commands in the composer: a draft that is one word starting with `/` is a command being typed;
//! the composer offers the commands whose name starts with it. Backplane's own come first (any provider), then Claude's (only in a Claude thread).

/// `(name, about)`: the commands every thread has.
pub const OWN: [(&str, &str); 7] = [
    ("/btw", "Ask a side question; the thread never sees it"),
    ("/give", "Hand this conversation to a >thread, %project or @bot"),
    ("/secret", "Give an agent a key or token in a masked box, never in the chat"),
    ("/settle", "Settle this thread and stop all of its work"),
    ("/intent", "Edit this project's intent (.backplane/intent.md)"),
    ("/project", "Make a project: /project <name or path> [first message]; alone, Add project"),
    ("/new-project", "Make a project: /new-project <name or path> [first message]"),
];
/// The commands only a Claude thread has.
pub const CLAUDE: [(&str, &str); 2] = [("/compact", "Summarize the conversation to free context"), ("/context", "Show what fills the context window")];

/// Refs.sep: the characters that end a word (space, line feed, tab, carriage return).
fn sep(c: char) -> bool { matches!(c, ' ' | '\n' | '\t' | '\r') }

/// Clamp a UTF-8 byte offset to `draft` on a valid char boundary.
pub fn clamp_caret(draft: &str, caret: usize) -> usize {
    let mut c = caret.min(draft.len());
    while c > 0 && !draft.is_char_boundary(c) { c -= 1; }
    c
}

/// Active composer token byte range `(start, end)` ending at `caret`.
/// Within the current whitespace-delimited word before `caret`, if a reference/skill sigil
/// (`@ > % # & ~ $`) appears at the start of the word or immediately after opening/list
/// punctuation (`( [ { " ' ` , ;`), returns the range from the last such sigil to `caret`.
pub fn token_range_at(draft: &str, caret: usize) -> (usize, usize) {
    let c = clamp_caret(draft, caret);
    let before = &draft[..c];
    let word_start = before.rfind(sep).map_or(0, |i| i + before[i..].chars().next().map_or(1, char::len_utf8));
    let word = &before[word_start..c];
    if word.is_empty() { return (c, c); }
    if word_start == 0 && word.starts_with('/') { return (0, c); }
    let mut prev: Option<char> = None;
    let mut last_sigil: Option<usize> = None;
    for (i, ch) in word.char_indices() {
        let is_sigil = matches!(ch, '@' | '>' | '%' | '#' | '&' | '~' | '$');
        let boundary = prev.map_or(true, |p| matches!(p, '(' | '[' | '{' | '"' | '\'' | '`' | ',' | ';'));
        if is_sigil && boundary { last_sigil = Some(i); }
        prev = Some(ch);
    }
    match last_sigil {
        Some(off) => (word_start + off, c),
        None => (word_start, c),
    }
}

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
pub fn cmds(claude: bool, q: &str) -> Vec<(&'static str, &'static str)> {
    let p = format!("/{q}");
    OWN.iter().chain(if claude { CLAUDE.iter() } else { [].iter() }).filter(|(n, _)| n.starts_with(&p)).copied().collect()
}
pub fn names(cs: &[(&str, &str)]) -> Vec<String> { cs.iter().map(|(n, _)| n.to_string()).collect() }

#[cfg(test)]
mod tests {
    use super::*;
    // laws slash_*: the same statements
    #[test] fn slash_typing_word() { assert!(typing("/gi")) }
    #[test] fn slash_typing_alone() { assert!(typing("/")) }
    #[test] fn slash_not_after_space() { assert!(!typing("/give >a")) }
    #[test] fn slash_not_midline() { assert!(!typing("hi /gi")) }
    #[test] fn slash_typing_needs_slash() { assert!(!typing("give")) }
    #[test] fn slash_claude_prefix() { assert_eq!(names(&cmds(true, "c")), ["/compact", "/context"]) }
    #[test] fn slash_others_own_only() { assert_eq!(names(&cmds(false, "")), ["/btw", "/give", "/secret", "/settle", "/intent", "/project", "/new-project"]) }
    #[test] fn slash_project_and_its_alias() { assert_eq!(names(&cmds(true, "pro")), ["/project"]); assert_eq!(names(&cmds(false, "new")), ["/new-project"]) }
    #[test] fn slash_none_unknown() { assert!(cmds(true, "zz").is_empty()) }
    // Refs.last.go: a separator resets the word, so a trailing one leaves "", tabs and carriage returns count
    #[test] fn token_is_the_last_word() {
        assert_eq!(token("a b"), "b"); assert_eq!(token("a b "), ""); assert_eq!(token("a\nb"), "b"); assert_eq!(token("a\tb\r"), ""); assert_eq!(token(""), "");
    }
    #[test] fn token_at_caret_handles_mid_draft_and_punctuation() {
        assert_eq!(token_at("@bob %pro and >t1", 9), "%pro");
        assert_eq!(token_at("@bob %pro and >t1", 4), "@bob");
        assert_eq!(token_at("(@bob", 5), "@bob");
        assert_eq!(token_at("@bob,@al", 8), "@al");
        assert_eq!(token_at("$s1,$s2", 7), "$s2");
        assert_eq!(token_at("user@example.com", 16), "user@example.com");
        assert_eq!(token_at("100%off", 7), "100%off");
        assert_eq!(token_at("hi — @bo", 10), "@bo");
        assert!(typing_at("/gi >t1", 3));
        assert!(!typing_at("/gi >t1", 7));
    }
}
