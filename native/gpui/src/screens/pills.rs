//! Reference words drawn as pills, in a sent message and in the draft: `@bot`, `>thread`, `%project`, `#room`, `&model`, `~machine` and `$skill`. The text
//! keeps its characters, so what is copied, sent and undone is the text as written; these functions only say which words are pills and how the caret treats one. The same rules are in the hub (agents/skills.rs
//! `mention_tokens`, session/mention.rs `sigil_words`), the web client (web/src/skill-pills.ts) and both phone apps; test/fixtures/skill_pills.json holds the cases all of them pass.
//! Offsets are bytes here; a word is ASCII, so its length is the same in every client.
use std::ops::Range;

fn namec(c: u8) -> bool { c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b':') }
fn closes(text: &str, at: usize) -> bool {
    match text[at..].chars().next() {
        None => true,
        Some('.') => !text.as_bytes().get(at + 1).is_some_and(u8::is_ascii_alphanumeric),
        Some(c) => c.is_whitespace() || matches!(c, ',' | ';' | '!' | '?' | ')' | ']' | '}' | '"' | '\'' | '`'),
    }
}
/// The `$name` words of `text`: a `$` at the start, after white space or after an opening bracket or quote, then letters, digits, `-`, `_` and `:`,
/// ended by the end, white space or closing punctuation (`$HOME/x` and `$a.md` are no words).
pub fn tokens(text: &str) -> Vec<Range<usize>> {
    let b = text.as_bytes(); let (mut out, mut i) = (vec![], 0);
    while i < b.len() {
        if b[i] != b'$' || !text[..i].chars().next_back().map_or(true, |c| c.is_whitespace() || matches!(c, '(' | '[' | '"' | '\'' | '`')) { i += 1; continue }
        let mut e = i + 1; while e < b.len() && namec(b[e]) { e += 1 }
        if e > i + 1 && closes(text, e) { out.push(i..e) }
        i = e.max(i + 1);
    }
    out
}

/// Whether `text` may have a reference word at all (a sigil in it).
pub fn has_sigil(text: &str) -> bool { text.contains("[Image ") || text.contains(['$', '@', '>', '%', '#', '&', '~']) }
/// The other reference words of `text` (`@bot`, `>thread`, `%project`, `#room`, `&model`, `~machine`), as the hub cuts them (session/mention.rs
/// `sigil_words`): a run with no white space, its opening brackets and quotes off the front, its punctuation (and a `]` no `[` opens) off the end, that
/// starts with a sigil and has something after it.
pub fn ref_tokens(text: &str) -> Vec<Range<usize>> {
    let mut out = vec![]; let mut at = 0;
    for raw in text.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';')) {
        let base = at; at += raw.len() + text[at + raw.len()..].chars().next().map_or(0, char::len_utf8);
        let w0 = raw.trim_start_matches(|c| matches!(c, '(' | '{' | '[' | '"' | '\'' | '`')); let start = base + raw.len() - w0.len();
        let mut w = w0;
        loop {
            let t = w.trim_end_matches(|c| matches!(c, '.' | ',' | ':' | ';' | '!' | '?' | '}' | ')' | '"' | '\'' | '`'));
            if t.len() < w.len() { w = t; continue }
            if w.ends_with(']') && w.bytes().filter(|&b| b == b']').count() > w.bytes().filter(|&b| b == b'[').count() { w = &w[..w.len() - 1]; continue }
            break;
        }
        if w.len() > 1 && matches!(w.chars().next(), Some('@' | '>' | '%' | '#' | '&' | '~')) { out.push(start..start + w.len()); }
    }
    out
}
/// Every reference word of `text`, in order: its `$skill` words and the words of the other sigils.
pub fn all_tokens(text: &str) -> Vec<Range<usize>> {
    let mut out = ref_tokens(text);
    if text.contains('$') { out.extend(tokens(text)); out.sort_by_key(|r| r.start); }
    out
}

/// The word being typed (its start), which stays plain text until the caret leaves it: `prev` is the one before this change. A change that types
/// inside a word (no white space, not the whole word at once) makes that word live; a deletion keeps the live word live; anything else (a paste of a
/// whole word, a pick, the caret going elsewhere) ends it.
pub fn next_live(prev: Option<usize>, old: &str, new: &str, caret: usize) -> Option<usize> {
    let toks = all_tokens(new);
    let holds = |t: &Range<usize>| caret > t.start && caret <= t.end;
    let kept = || prev.and_then(|p| toks.iter().find(|t| t.start == p)).filter(|t| holds(t)).map(|t| t.start);
    if old == new { return kept() }
    let (ob, nb) = (old.as_bytes(), new.as_bytes()); let max = ob.len().min(nb.len());
    let mut p = 0; while p < max && ob[p] == nb[p] { p += 1 }
    while !new.is_char_boundary(p) { p -= 1 }
    let mut s = 0; while s < max - p && ob[ob.len() - 1 - s] == nb[nb.len() - 1 - s] { s += 1 }
    while !new.is_char_boundary(new.len() - s) { s -= 1 }
    let ins = &new[p..new.len() - s];
    if ins.is_empty() { return kept() }
    if ins.chars().any(char::is_whitespace) { return None }
    let t = toks.iter().find(|t| t.start <= p && p + ins.len() <= t.end)?;
    (holds(t) && ins.len() < t.len()).then_some(t.start)
}

/// The words drawn as pills: those the hub has a word about (`known`), but for the one being typed.
pub fn pill_ranges(text: &str, known: impl Fn(&str) -> bool, live: Option<usize>) -> Vec<Range<usize>> {
    all_tokens(text).into_iter().filter(|t| Some(t.start) != live && known(&text[t.clone()])).collect()
}

fn inside(pills: &[Range<usize>], at: usize) -> Option<&Range<usize>> { pills.iter().find(|p| at > p.start && at < p.end) }
/// A place inside a pill goes to its nearer edge (its end when as near).
pub fn snap_nearest(pills: &[Range<usize>], at: usize) -> usize {
    match inside(pills, at) { Some(p) => if at - p.start < p.end - at { p.start } else { p.end }, None => at }
}
/// The caret moved from `prev` to `next`: one step into a pill from an edge crosses it, any other place inside goes to the nearer edge.
pub fn snap_caret(pills: &[Range<usize>], prev: usize, next: usize) -> usize {
    let Some(p) = inside(pills, next) else { return next };
    if prev == p.end && next + 1 == p.end { p.start } else if prev == p.start && next == p.start + 1 { p.end } else { snap_nearest(pills, next) }
}
/// A selection never ends inside a pill: each end goes outward to take the whole pill.
pub fn snap_selection(pills: &[Range<usize>], start: usize, end: usize) -> Range<usize> {
    if start == end { let at = snap_nearest(pills, start); return at..at }
    inside(pills, start).map_or(start, |p| p.start)..inside(pills, end).map_or(end, |p| p.end)
}
/// Backspace with the caret after a pill removes the pill.
pub fn backspace_range(pills: &[Range<usize>], caret: usize) -> Option<Range<usize>> { pills.iter().find(|p| p.end == caret).cloned() }
/// Delete with the caret before a pill removes the pill.
pub fn delete_range(pills: &[Range<usize>], caret: usize) -> Option<Range<usize>> { pills.iter().find(|p| p.start == caret).cloned() }
/// Left (`dir` < 0) or Right from `caret`: across a pill in one step, else None (the key does what it does).
pub fn step_over(pills: &[Range<usize>], caret: usize, dir: i32) -> Option<usize> {
    if dir < 0 { pills.iter().find(|p| p.end == caret).map(|p| p.start) } else { pills.iter().find(|p| p.start == caret).map(|p| p.end) }
}

/// A draft's pills as its box keeps them: the reference words the hub has a word about (each with whether it is a `$word` that names no skill) and the word being typed. The box
/// asks this before and after every key and click, so a pill is one thing to the caret and the word under the caret is text until it is left.
#[derive(Clone, Debug, Default)]
pub struct Draft { pub images: usize, pub known: Vec<(String, bool)>, pub live: Option<usize> }
impl Draft {
    /// The pills of `text` and whether each names no skill.
    pub fn marks(&self, text: &str) -> Vec<(Range<usize>, bool)> {
        if (self.images == 0 && self.known.is_empty()) || !has_sigil(text) { return vec![] }
        let mut marks: Vec<_> = all_tokens(text).into_iter().filter(|t| Some(t.start) != self.live).filter_map(|t| self.known.iter().find(|(w, _)| *w == text[t.clone()]).map(|(_, m)| (t, *m))).collect();
        if self.images > 0 {
            for (r, _) in super::image_tokens::references(text, self.images) {
                marks.retain(|(t, _)| t.end <= r.start || t.start >= r.end);
                marks.push((r, false));
            }
            marks.sort_by_key(|(r, _)| r.start);
        }
        marks
    }
    pub fn ranges(&self, text: &str) -> Vec<Range<usize>> { self.marks(text).into_iter().map(|(r, _)| r).collect() }
    /// After a key or a click changed `ed` (its text was `old`, its caret at `old_head`): the word being typed is found again, and a caret or a
    /// selection's end left inside a pill goes to an edge: outward for a selection, the nearer edge for a click (`nearest`), else the way the caret went.
    pub fn settle(&mut self, ed: &mut super::edit::Editor, old: &str, old_head: usize, nearest: bool) {
        if !has_sigil(old) && !has_sigil(ed.text()) { self.live = None; return }
        self.live = next_live(self.live, old, ed.text(), ed.head());
        if old != ed.text() { return }
        let pills = self.ranges(ed.text()); if pills.is_empty() { return }
        let (sel, h) = (ed.selection(), ed.head()); let a = if h == sel.start { sel.end } else { sel.start };
        let to_h = match inside(&pills, h) { None => h, Some(p) => if a != h { if h < a { p.start } else { p.end } } else if nearest { snap_nearest(&pills, h) } else if h < old_head { p.start } else { p.end } };
        let to_a = if a == h { to_h } else { match inside(&pills, a) { None => a, Some(p) => if a < to_h { p.start } else { p.end } } };
        if (to_a, to_h) != (a, h) { ed.set_selection(to_a..to_h); }
    }
    /// Left or Right (`dir`) with the caret at a pill's edge crosses the pill; false when the key is the editor's own.
    pub fn step(&self, ed: &mut super::edit::Editor, dir: i32, extend: bool) -> bool {
        if !extend && !ed.selection().is_empty() { return false }
        match step_over(&self.ranges(ed.text()), ed.head(), dir) { Some(to) => { ed.place(to, extend); true } None => false }
    }
    /// Backspace after a pill (`dir` < 0) or Delete before one removes it whole, as one undo step; false when the key is the editor's own.
    pub fn remove(&self, ed: &mut super::edit::Editor, dir: i32) -> bool {
        if !ed.selection().is_empty() { return false }
        let pills = self.ranges(ed.text());
        match if dir < 0 { backspace_range(&pills, ed.head()) } else { delete_range(&pills, ed.head()) } { Some(r) => { ed.set_selection(r); ed.cut(); true } None => false }
    }
}

/// The hub's word about a draft's `$skill` words (`refs`: word, names no skill), kept in `known` so a pill does not blink while the next answer is on its
/// way. An answer for the draft as it is now (`in_sync`) is the whole truth about its words: one the hub no longer has a word about is forgotten.
/// True when `known` changed.
pub fn remember(known: &mut Vec<(String, bool)>, refs: &[(String, bool)], draft: &str, in_sync: bool) -> bool {
    let was = known.clone();
    for r in refs { match known.iter_mut().find(|k| k.0 == r.0) { Some(k) => k.1 = r.1, None => known.push(r.clone()) } }
    if in_sync { let words: Vec<&str> = all_tokens(draft).into_iter().map(|t| &draft[t]).collect(); known.retain(|k| !words.contains(&k.0.as_str()) || refs.iter().any(|r| r.0 == k.0)); }
    if known.len() > 200 { let n = known.len() - 200; known.drain(..n); }
    *known != was
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use serde_json::{json, Value};
    fn cases() -> Value { serde_json::from_str(include_str!("../../../../test/fixtures/skill_pills.json")).unwrap() }
    fn n(v: &Value) -> usize { v.as_u64().unwrap() as usize }
    fn opt(v: &Value) -> Option<usize> { v.as_u64().map(|x| x as usize) }
    fn pills(v: &Value) -> Vec<Range<usize>> { v.as_array().unwrap().iter().map(|p| n(&p[0])..n(&p[1])).collect() }
    fn pair(r: Option<Range<usize>>) -> Value { r.map_or(Value::Null, |r| json!([r.start, r.end])) }
    #[test] fn the_words_of_a_text() {
        for c in cases()["tokens"].as_array().unwrap() {
            let text = c["text"].as_str().unwrap();
            let got: Vec<Value> = tokens(text).into_iter().map(|r| json!([r.start, r.end, &text[r]])).collect();
            assert_eq!(Value::Array(got), c["want"], "{text:?}");
        }
        assert_eq!(tokens("日本語 $pdf と"), vec![10..14], "bytes past text that is not ASCII");
    }
    #[test] fn the_words_of_the_other_sigils_and_all_of_them_together() {
        let all = cases();
        for c in all["words"].as_array().unwrap() {
            let text = c["text"].as_str().unwrap();
            let got: Vec<Value> = ref_tokens(text).into_iter().map(|r| json!([r.start, r.end, &text[r]])).collect();
            assert_eq!(Value::Array(got), c["want"], "{text:?}");
        }
        for c in all["all"].as_array().unwrap() {
            let text = c["text"].as_str().unwrap();
            let got: Vec<Value> = all_tokens(text).into_iter().map(|r| json!([r.start, r.end, &text[r]])).collect();
            assert_eq!(Value::Array(got), c["want"], "{text:?}");
        }
        assert_eq!(ref_tokens("日本 @bub\n\t>x-y。"), vec![7..11, 13..20], "bytes; a full stop of another script is part of the run, as the hub has it");
    }
    #[test] fn the_word_being_typed_stays_text() {
        for c in cases()["live"].as_array().unwrap() {
            let got = next_live(opt(&c["prev"]), c["old"].as_str().unwrap(), c["new"].as_str().unwrap(), n(&c["caret"]));
            assert_eq!(got, opt(&c["want"]), "{}", c["why"]);
        }
        assert_eq!(next_live(None, "é $", "é $s", 5), Some(3), "a change after text that is not ASCII");
        assert_eq!(next_live(None, "日 $pdf", "月 $pdf", 3), None, "a change inside a character of several bytes");
    }
    #[test] fn which_words_are_pills() {
        for c in cases()["pills"].as_array().unwrap() {
            let known: Vec<&str> = c["known"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
            let got: Vec<Value> = pill_ranges(c["text"].as_str().unwrap(), |w| known.contains(&w), opt(&c["live"])).into_iter().map(|r| json!([r.start, r.end])).collect();
            assert_eq!(Value::Array(got), c["want"], "{}", c["text"]);
        }
    }
    #[test] fn the_caret_and_the_selection_treat_a_pill_as_one_thing() {
        let all = cases();
        for c in all["nearest"].as_array().unwrap() { assert_eq!(snap_nearest(&pills(&c["pills"]), n(&c["at"])), n(&c["want"]), "{c}"); }
        for c in all["caret"].as_array().unwrap() { assert_eq!(snap_caret(&pills(&c["pills"]), n(&c["prev"]), n(&c["next"])), n(&c["want"]), "{c}"); }
        for c in all["selection"].as_array().unwrap() { assert_eq!(pair(Some(snap_selection(&pills(&c["pills"]), n(&c["start"]), n(&c["end"])))), c["want"], "{c}"); }
        for c in all["backspace"].as_array().unwrap() { assert_eq!(pair(backspace_range(&pills(&c["pills"]), n(&c["caret"]))), c["want"], "{c}"); }
        for c in all["delete"].as_array().unwrap() { assert_eq!(pair(delete_range(&pills(&c["pills"]), n(&c["caret"]))), c["want"], "{c}"); }
        for c in all["step"].as_array().unwrap() { assert_eq!(step_over(&pills(&c["pills"]), n(&c["caret"]), c["dir"].as_i64().unwrap() as i32), opt(&c["want"]), "{c}"); }
    }
    fn draft(words: &[(&str, bool)]) -> Draft { Draft { images: 0, known: words.iter().map(|(w, m)| (w.to_string(), *m)).collect(), live: None } }
    /// What the box does with a key: the pills first, then the editor, then `settle`.
    fn key(d: &mut Draft, ed: &mut crate::screens::edit::Editor, f: impl FnOnce(&Draft, &mut crate::screens::edit::Editor)) {
        let (old, head) = (ed.text().to_string(), ed.head()); f(d, ed); d.settle(ed, &old, head, false);
    }
    fn typed(d: &mut Draft, ed: &mut crate::screens::edit::Editor, s: &str) { for ch in s.chars() { key(d, ed, |_, e| e.insert(&ch.to_string())); } }
    #[test] fn a_word_is_text_while_it_is_typed_and_a_pill_once_it_is_left() {
        let mut d = draft(&[("$pdf", false), ("$made-up", true)]); let mut ed = crate::screens::edit::Editor::new("");
        typed(&mut d, &mut ed, "use $pdf");
        assert_eq!((d.live, d.marks(ed.text())), (Some(4), vec![]), "the word under the caret is text");
        typed(&mut d, &mut ed, " ");
        assert_eq!((d.live, d.marks(ed.text())), (None, vec![(4..8, false)]), "a space ends it: a pill");
        typed(&mut d, &mut ed, "and $made-up, ok");
        assert_eq!(d.marks(ed.text()), vec![(4..8, false), (13..21, true)], "a word that names no skill is a pill too, marked so");
        let mut d = draft(&[("@bub", false), (">fix-perf-lag", false)]); let mut ed = crate::screens::edit::Editor::new("");
        typed(&mut d, &mut ed, "ask @bub");
        assert_eq!((d.live, d.marks(ed.text())), (Some(4), vec![]), "any sigil's word is text while it is typed");
        typed(&mut d, &mut ed, ", see >fix-perf-lag and @ghost ");
        assert_eq!(d.marks(ed.text()), vec![(4..8, false), (14..27, false)], "a comma ends it; a word the hub has no word about stays text");
        key(&mut d, &mut ed, |_, e| e.place(27, false));
        key(&mut d, &mut ed, |d, e| if !d.remove(e, -1) { e.backspace(false) }); assert_eq!(ed.text(), "ask @bub, see  and @ghost ", "Backspace removes a thread's pill whole");
    }
    #[test] fn the_caret_crosses_a_pill_and_backspace_removes_it() {
        let mut d = draft(&[("$pdf", false)]); let mut ed = crate::screens::edit::Editor::new("use $pdf now"); ed.place(9, false);
        key(&mut d, &mut ed, |_, e| e.left(false, false)); assert_eq!(ed.head(), 8, "over the space");
        key(&mut d, &mut ed, |d, e| if !d.step(e, -1, false) { e.left(false, false) }); assert_eq!(ed.head(), 4, "over the pill in one step");
        key(&mut d, &mut ed, |d, e| if !d.step(e, 1, true) { e.right(true, false) }); assert_eq!((ed.selection(), ed.head()), (4..8, 8), "Shift+Right takes it whole");
        key(&mut d, &mut ed, |_, e| e.place(8, false));
        key(&mut d, &mut ed, |d, e| if !d.remove(e, -1) { e.backspace(false) }); assert_eq!((ed.text(), ed.head()), ("use  now", 4), "Backspace after it removes the pill");
        assert!(ed.undo()); assert_eq!(ed.text(), "use $pdf now", "as one undo step");
        key(&mut d, &mut ed, |_, e| e.place(4, false));
        key(&mut d, &mut ed, |d, e| if !d.remove(e, 1) { e.delete(false) }); assert_eq!(ed.text(), "use  now", "Delete before it too");
    }
    #[test] fn a_click_or_a_word_move_never_leaves_the_caret_inside_a_pill() {
        let mut d = draft(&[("$made-up", true)]); let mut ed = crate::screens::edit::Editor::new("a $made-up b");
        let click = |d: &mut Draft, ed: &mut crate::screens::edit::Editor, at: usize| { let (old, head) = (ed.text().to_string(), ed.head()); ed.place(at, false); d.settle(ed, &old, head, true); };
        click(&mut d, &mut ed, 4); assert_eq!(ed.head(), 2, "the nearer edge");
        click(&mut d, &mut ed, 8); assert_eq!(ed.head(), 10);
        key(&mut d, &mut ed, |_, e| e.left(false, true)); assert_eq!(ed.head(), 2, "a word move inside it goes on to the edge that way");
        key(&mut d, &mut ed, |_, e| e.right(false, true)); assert_eq!(ed.head(), 10);
        ed.place(0, false); let (old, head) = (ed.text().to_string(), ed.head()); ed.place(5, true); d.settle(&mut ed, &old, head, true);
        assert_eq!(ed.selection(), 0..10, "a drag into it takes it whole");
        key(&mut d, &mut ed, |_, e| e.place(10, false)); typed(&mut d, &mut ed, "x");
        assert_eq!((d.live, d.marks(ed.text()).len()), (Some(2), 0), "a letter typed at its edge makes it text again");
        key(&mut d, &mut ed, |d, e| if !d.remove(e, -1) { e.backspace(false) }); assert_eq!(ed.text(), "a $made-up b", "and Backspace then takes one letter");
        assert_eq!(d.live, Some(2));
    }
    #[test] fn the_hubs_word_about_a_draft_is_kept_until_it_takes_it_back() {
        let mut known = vec![];
        assert!(remember(&mut known, &[("$pdf".into(), false)], "use $pdf", true));
        assert!(!remember(&mut known, &[("$pdf".into(), false)], "use $pdf", true), "nothing new");
        assert!(!remember(&mut known, &[], "use $pdf and $made-up", false), "an answer for an older draft takes nothing away");
        assert!(remember(&mut known, &[("$pdf".into(), true)], "use $pdf", true), "the skill was removed: its word names nothing now");
        assert!(remember(&mut known, &[], "use $pdf", true) && known.is_empty(), "the hub has no word about it any more");
        let mut other = vec![("$kept".to_string(), false)];
        assert!(!remember(&mut other, &[], "no such word here", true), "a word that is not in the draft stays known");
    }
}
