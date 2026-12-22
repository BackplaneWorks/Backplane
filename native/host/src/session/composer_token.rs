/// Refs.sep: the characters that end a word (space, line feed, tab, carriage return).
pub(crate) fn sep(c: char) -> bool { matches!(c, ' ' | '\n' | '\t' | '\r') }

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

/// Existing results remain useful while typing within this same reference.
pub fn anchor(text: &str, caret: usize) -> Option<(usize, char)> {
    let (start, end) = token_range_at(text, caret);
    let mut chars = text[start..end].chars();
    let sigil = chars.next()?;
    if !matches!(sigil, '@' | '>' | '%' | '#' | '&' | '~' | '$') { return None; }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')
        || (sigil == '~' && c == '.') || (sigil == '&' && "/.:+[]".contains(c)) || (sigil == '$' && c == ':'))
        .then_some((start, sigil))
}
