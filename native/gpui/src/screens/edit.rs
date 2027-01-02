//! The composer's text model: pure, no GPUI. A buffer with one selection (anchor + head, byte offsets on
//! grapheme boundaries), word and line motions, multi-line text and an undo history that merges a run of
//! typing. Mirrors src/core/edit's behaviour; the view only maps keys and mouse onto these calls.
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Debug, PartialEq)]
struct Snap { text: String, anchor: usize, head: usize }

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind { Type, Delete, Other }

/// What a mouse drag extends by: a double click drags word by word, a triple click line by line.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Unit { #[default] Char, Word, Line }

#[derive(Debug, Clone)]
pub struct Editor {
    text: String, anchor: usize, head: usize,
    undo: Vec<Snap>, redo: Vec<Snap>, last: Kind,
    /// The drag unit and what the double or triple click selected (`drag_to` always keeps it selected).
    unit: Unit, origin: Range<usize>,
    /// IME composition range, replaced by the next commit.
    pub marked: Option<Range<usize>>,
}

const HISTORY: usize = 200;

impl Default for Editor { fn default() -> Self { Self::new("") } }

impl Editor {
    pub fn new(text: &str) -> Self { let n = text.len(); Self { text: text.into(), anchor: n, head: n, undo: vec![], redo: vec![], last: Kind::Other, marked: None, unit: Unit::Char, origin: 0..0 } }
    pub fn text(&self) -> &str { &self.text }
    pub fn head(&self) -> usize { self.head }
    pub fn selection(&self) -> Range<usize> { self.anchor.min(self.head)..self.anchor.max(self.head) }
    pub fn selected(&self) -> &str { &self.text[self.selection()] }
    pub fn is_empty(&self) -> bool { self.text.is_empty() }

    /// Replace everything (a thread switch, a restored draft, a sent message). History is dropped.
    pub fn set(&mut self, text: &str) { *self = Self::new(text); }
    /// `set`, but a word the input method is composing stays after `text`, still open: thrown away, it would be typed a second time or not at all.
    pub fn set_while_composing(&mut self, text: &str) {
        let word = self.marked.clone().map(|r| self.text[self.clamp(r.start)..self.clamp(r.end).max(self.clamp(r.start))].to_string());
        self.set(text);
        if let Some(w) = word.filter(|w| !w.is_empty()) { self.ime(None, &w, true, None); self.undo.clear(); }
    }

    fn snap(&self) -> Snap { Snap { text: self.text.clone(), anchor: self.anchor, head: self.head } }
    fn record(&mut self, kind: Kind) {
        // a run of typing, or of deleting, is one undo step
        if !(kind != Kind::Other && self.last == kind && !self.undo.is_empty()) {
            self.undo.push(self.snap());
            if self.undo.len() > HISTORY { self.undo.remove(0); }
        }
        self.redo.clear();
        self.last = kind;
    }
    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else { return false };
        self.redo.push(self.snap());
        self.text = s.text; self.anchor = s.anchor; self.head = s.head; self.last = Kind::Other; self.marked = None; true
    }
    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else { return false };
        self.undo.push(self.snap());
        self.text = s.text; self.anchor = s.anchor; self.head = s.head; self.last = Kind::Other; self.marked = None; true
    }

    fn replace(&mut self, range: Range<usize>, with: &str, kind: Kind) {
        self.record(kind);
        self.marked = None;
        self.text.replace_range(range.clone(), with);
        self.head = range.start + with.len(); self.anchor = self.head;
    }
    /// The draft with a picked row's word in it: one undo step, as if it had been typed.
    pub fn pick(&mut self, text: &str, caret: usize) { self.replace(0..self.text.len(), text, Kind::Other); let c = self.clamp(caret); self.anchor = c; self.head = c; }
    /// Words from dictation at a range: one undo step, the caret where the hub says.
    pub fn dictate(&mut self, range: Range<usize>, with: &str, caret: usize) { let r = self.clamp(range.start)..self.clamp(range.end); self.replace(r, with, Kind::Other); let c = self.clamp(caret); self.anchor = c; self.head = c; }
    /// Typing and paste. Line endings are normalised to \n.
    pub fn insert(&mut self, s: &str) {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        if s.is_empty() { return; }
        let r = self.marked.take().unwrap_or_else(|| self.selection());
        let kind = if s.len() <= 4 && !s.contains('\n') && r.is_empty() { Kind::Type } else { Kind::Other };
        self.replace(r, &s, kind);
    }
    pub fn newline(&mut self) { self.insert("\n"); }

    pub fn prev(&self, i: usize) -> usize { self.text[..i].grapheme_indices(true).next_back().map_or(0, |(k, _)| k) }
    pub fn next(&self, i: usize) -> usize { self.text[i..].graphemes(true).next().map_or(self.text.len(), |g| i + g.len()) }
    pub fn word_start(&self, i: usize) -> usize {
        let mut it = self.text[..i].split_word_bound_indices().rev().peekable();
        while let Some((k, w)) = it.next() { if w.chars().any(char::is_alphanumeric) { return k; } if it.peek().is_none() { return 0; } }
        0
    }
    pub fn word_end(&self, i: usize) -> usize {
        for (k, w) in self.text[i..].split_word_bound_indices() { if w.chars().any(char::is_alphanumeric) { return i + k + w.len(); } }
        self.text.len()
    }
    pub fn line_start(&self, i: usize) -> usize { self.text[..i].rfind('\n').map_or(0, |k| k + 1) }
    pub fn line_end(&self, i: usize) -> usize { self.text[i..].find('\n').map_or(self.text.len(), |k| i + k) }

    fn go(&mut self, to: usize, extend: bool) { self.head = to; if !extend { self.anchor = to; } self.last = Kind::Other; }
    pub fn left(&mut self, extend: bool, word: bool) {
        if !extend && self.anchor != self.head { self.go(self.selection().start, false); return; }
        let t = if word { self.word_start(self.head) } else { self.prev(self.head) };
        self.go(t, extend);
    }
    pub fn right(&mut self, extend: bool, word: bool) {
        if !extend && self.anchor != self.head { self.go(self.selection().end, false); return; }
        let t = if word { self.word_end(self.head) } else { self.next(self.head) };
        self.go(t, extend);
    }
    pub fn home(&mut self, extend: bool) { let t = self.line_start(self.head); self.go(t, extend); }
    pub fn end(&mut self, extend: bool) { let t = self.line_end(self.head); self.go(t, extend); }
    pub fn doc_start(&mut self, extend: bool) { self.go(0, extend); }
    pub fn doc_end(&mut self, extend: bool) { self.go(self.text.len(), extend); }
    /// Up/down by logical line, keeping the column in characters; the view uses wrapped rows when it can.
    pub fn up(&mut self, extend: bool) {
        let s = self.line_start(self.head);
        if s == 0 { return self.go(0, extend); }
        let col = self.text[s..self.head].chars().count();
        let ps = self.line_start(s - 1);
        self.go(self.at_col(ps, s - 1, col), extend);
    }
    pub fn down(&mut self, extend: bool) {
        let e = self.line_end(self.head);
        if e == self.text.len() { return self.go(e, extend); }
        let col = self.text[self.line_start(self.head)..self.head].chars().count();
        let ns = e + 1;
        self.go(self.at_col(ns, self.line_end(ns), col), extend);
    }
    fn at_col(&self, start: usize, end: usize, col: usize) -> usize {
        self.text[start..end].char_indices().nth(col).map_or(end, |(k, _)| start + k)
    }
    pub fn select_all(&mut self) { self.anchor = 0; self.head = self.text.len(); }
    /// A click (`extend` false) drags by character again; Shift extends with whatever unit is in force.
    pub fn place(&mut self, offset: usize, extend: bool) { let o = self.clamp(offset); if !extend { self.unit = Unit::Char; } self.go(o, extend); }
    /// Shift+click: extend to `offset` by character, whatever the last multi-click was.
    pub fn extend_chars(&mut self, offset: usize) { self.unit = Unit::Char; self.place(offset, true); }
    fn clamp(&self, mut o: usize) -> usize { o = o.min(self.text.len()); while !self.text.is_char_boundary(o) { o -= 1; } o }
    /// Double click: the word under `offset`; triple click: its line.
    pub fn select_word_at(&mut self, offset: usize) {
        let o = self.clamp(offset);
        let r = self.word_range(o).unwrap_or(o..o);
        self.anchor = r.start; self.head = r.end; self.unit = Unit::Word; self.origin = r;
    }
    pub fn select_line_at(&mut self, offset: usize) { let o = self.clamp(offset); let r = self.line_start(o)..self.line_end(o); self.anchor = r.start; self.head = r.end; self.unit = Unit::Line; self.origin = r; }
    /// The word a double click at `o` (a char boundary) selects; None on spaces or punctuation.
    fn word_range(&self, o: usize) -> Option<Range<usize>> {
        self.text.split_word_bound_indices().find(|(k, w)| o >= *k && o <= k + w.len() && w.chars().any(char::is_alphanumeric)).map(|(k, w)| k..k + w.len())
    }
    /// A mouse drag to `offset`: by character after a click, else the union of the double/triple click's origin and the word or line
    /// under the pointer, the head on the far side from the origin. A selection change, not an edit (no undo step).
    pub fn drag_to(&mut self, offset: usize) {
        let o = self.clamp(offset);
        let r = match self.unit { Unit::Char => return self.place(o, true), Unit::Word => self.word_range(o).unwrap_or(o..o), Unit::Line => self.line_start(o)..self.line_end(o) };
        let g = self.origin.clone();
        (self.anchor, self.head) = if r.start < g.start { (g.end, r.start) } else if r.end > g.end { (g.start, r.end) } else { (g.start, g.end) };
        self.last = Kind::Other;
    }

    pub fn backspace(&mut self, word: bool) {
        let sel = self.selection();
        if !sel.is_empty() { return self.replace(sel, "", Kind::Other); }
        if self.head == 0 { return; }
        let from = if word { self.word_start(self.head) } else { self.prev(self.head) };
        self.replace(from..self.head, "", if word { Kind::Other } else { Kind::Delete });
    }
    /// Cmd+Backspace on a Mac: the selection, else back to the line's start (at its start, the newline before it, as a Mac's fields do).
    pub fn backspace_line(&mut self) {
        let sel = self.selection();
        if !sel.is_empty() { return self.replace(sel, "", Kind::Other); }
        let from = match self.line_start(self.head) { s if s == self.head => self.prev(self.head), s => s };
        if from < self.head { self.replace(from..self.head, "", Kind::Other); }
    }
    /// Cmd+Delete on a Mac: the selection, else on to the line's end (at its end, the newline after it).
    pub fn delete_line(&mut self) {
        let sel = self.selection();
        if !sel.is_empty() { return self.replace(sel, "", Kind::Other); }
        let to = match self.line_end(self.head) { e if e == self.head => self.next(self.head), e => e };
        if to > self.head { self.replace(self.head..to, "", Kind::Other); }
    }
    pub fn delete(&mut self, word: bool) {
        let sel = self.selection();
        if !sel.is_empty() { return self.replace(sel, "", Kind::Other); }
        if self.head == self.text.len() { return; }
        let to = if word { self.word_end(self.head) } else { self.next(self.head) };
        self.replace(self.head..to, "", if word { Kind::Other } else { Kind::Delete });
    }
    /// An IME update: replace `range` (default: the composition, else the selection) and keep the new text
    /// marked while composing. `sel` is relative to the replaced text's start.
    pub fn ime(&mut self, range: Option<Range<usize>>, text: &str, mark: bool, sel: Option<Range<usize>>) {
        let r = range.or_else(|| self.marked.clone()).map(|r| { let (a, b) = (self.clamp(r.start), self.clamp(r.end)); a.min(b)..a.max(b) }).unwrap_or_else(|| self.selection());
        // real keys come in here too, one letter at a time: they go back word by word; a composition and the word chosen for it are one step
        let kind = if !mark && self.marked.is_none() && r.is_empty() && r.start == self.head && text.len() <= 4 && !text.contains('\n') { Kind::Type } else { Kind::Other };
        if kind == Kind::Type && !text.starts_with(char::is_whitespace) && self.text[..r.start].ends_with(char::is_whitespace) { self.last = Kind::Other; }
        if self.marked.is_none() { self.record(kind); } else { self.redo.clear(); self.last = kind; }
        self.text.replace_range(r.clone(), text);
        self.marked = if mark && !text.is_empty() { Some(r.start..r.start + text.len()) } else { None };
        let (a, h) = match sel { Some(s) => (r.start + s.start.min(text.len()), r.start + s.end.min(text.len())), None => (r.start + text.len(), r.start + text.len()) };
        self.anchor = self.clamp(a); self.head = self.clamp(h);
    }
    pub fn set_selection(&mut self, r: Range<usize>) { self.anchor = self.clamp(r.start); self.head = self.clamp(r.end); }
    pub fn cut(&mut self) -> String { let s = self.selected().to_string(); let r = self.selection(); if !r.is_empty() { self.replace(r, "", Kind::Other); } s }
}

#[cfg(test)]
mod tests {
    use super::*;
    // #1172: Cmd+Backspace / Cmd+Delete on a Mac: to the line's start or end; at it, the newline; a selection goes first
    #[test] fn cmd_backspace_and_delete_go_to_the_line_ends() {
        let mut e = Editor::new("one two\nthree four"); e.place(14, false); // after "three "
        e.backspace_line(); assert_eq!(e.text(), "one two\nfour"); assert_eq!(e.head(), 8);
        e.backspace_line(); assert_eq!(e.text(), "one twofour", "at the line's start: the newline");
        e.place(3, false); e.delete_line(); assert_eq!(e.text(), "one");
        e.delete_line(); assert_eq!(e.text(), "one", "at the text's end: nothing");
        e.place(0, false); e.backspace_line(); assert_eq!(e.text(), "one", "at its start: nothing");
        e.set_selection(1..2); e.backspace_line(); assert_eq!(e.text(), "oe", "a selection is what goes");
        assert!(e.undo()); assert_eq!(e.text(), "one");
    }
    fn typed(s: &str) -> Editor { let mut e = Editor::default(); for c in s.chars() { e.insert(&c.to_string()); } e }
    #[test] fn typing_is_one_undo_step_and_redo_restores() {
        let mut e = typed("hello world");
        e.undo(); assert_eq!(e.text(), "");
        e.redo(); assert_eq!(e.text(), "hello world");
        assert!(!e.redo());
    }
    #[test] fn multi_line_with_crlf_and_vertical_motion() {
        let mut e = Editor::default(); e.insert("one\r\ntwo three\rfour");
        assert_eq!(e.text(), "one\ntwo three\nfour"); assert_eq!(e.text().split('\n').count(), 3);
        e.up(false); assert_eq!(e.head(), 8); // column 4 of "two three"
        e.up(false); assert_eq!(e.head(), 3); // clamps to the end of the shorter first line
        e.down(false); assert_eq!(e.head(), 7); e.down(false); assert_eq!(e.head(), 17); e.down(false); assert_eq!(e.head(), e.text().len());
    }
    #[test] fn a_word_drag_over_multi_byte_text_stays_on_char_boundaries() {
        let mut e = Editor::new("héllo wörld");
        for o in 0..=e.text().len() + 2 { e.select_word_at(o); for p in 0..=e.text().len() + 2 { e.drag_to(p); assert!(e.text().is_char_boundary(e.head())); let _ = e.selected(); } }
        e.select_word_at(2); assert_eq!(e.selected(), "héllo"); e.drag_to(9); assert_eq!(e.selected(), "héllo wörld");
        e.select_line_at(3); e.drag_to(99); assert_eq!(e.selected(), "héllo wörld");
    }
    #[test] fn emoji_and_combining_clusters_move_as_one() {
        let mut e = typed("a👨‍👩‍👧b"); e.left(false, false); e.left(false, false);
        assert_eq!(e.head(), 1); e.right(false, false); assert_eq!(e.head(), "a👨‍👩‍👧".len());
        e.backspace(false); assert_eq!(e.text(), "ab");
        let mut f = typed("e\u{301}x"); f.left(false, false); f.backspace(false); assert_eq!(f.text(), "x");
    }
    #[test] fn ime_composition_is_replaced_by_the_commit() {
        let mut e = typed("x"); e.insert("に"); e.marked = Some(1..1 + "に".len());
        e.insert("日本"); assert_eq!(e.text(), "x日本"); assert!(e.marked.is_none());
    }
    #[test] fn keys_from_the_window_go_back_word_by_word() {
        let keys = |e: &mut Editor, s: &str| for c in s.chars() { e.ime(None, &c.to_string(), false, None) };
        let back = |e: &mut Editor| { assert!(e.undo()); e.text().to_string() };
        let mut e = Editor::default(); keys(&mut e, "hello wide  world"); e.newline(); keys(&mut e, "ab");
        assert_eq!([(); 5].map(|_| back(&mut e)), ["hello wide  world\n", "hello wide  world", "hello wide  ", "hello ", ""]); assert!(!e.undo());
        for want in ["hello ", "hello wide  ", "hello wide  world"] { assert!(e.redo()); assert_eq!(e.text(), want); }
        // the caret moved, a selection typed over, a deletion: steps of their own
        e.place(0, false); keys(&mut e, "x"); e.set_selection(0..6); keys(&mut e, "J"); e.backspace(false);
        assert_eq!([(); 3].map(|_| back(&mut e)), ["J wide  world", "xhello wide  world", "hello wide  world"]);
        // more than the history's 200 letters come back
        let mut e = Editor::new("start "); keys(&mut e, &"word ".repeat(150)); for _ in 0..150 { e.undo(); } assert_eq!(e.text(), "start ");
        // a composition: every update and the word chosen are one step, given up it leaves nothing
        let mut e = Editor::default(); keys(&mut e, "a "); for w in ["n", "ni", "に"] { e.ime(None, w, true, None); } e.ime(None, "日本", false, None); keys(&mut e, "b");
        assert_eq!(e.text(), "a 日本b"); assert_eq!([(); 3].map(|_| back(&mut e)), ["a 日本", "a ", ""]);
    }
    #[test] fn a_picked_row_is_one_undo_step() {
        let mut e = typed("ask >be"); e.pick("ask >beta ", 10); assert_eq!((e.text(), e.head()), ("ask >beta ", 10));
        e.insert("now"); assert!(e.undo()); assert_eq!(e.text(), "ask >beta "); assert!(e.undo()); assert_eq!((e.text(), e.head()), ("ask >be", 7)); assert!(e.undo()); assert_eq!(e.text(), "");
        assert!(e.redo() && e.redo()); assert_eq!((e.text(), e.head()), ("ask >beta ", 10));
    }
    #[test] fn editing_during_composition_clears_the_mark_and_a_stale_range_is_clamped() {
        let mut e = typed("ab"); e.ime(None, "ni", true, None); assert!(e.marked.is_some());
        e.backspace(false); assert!(e.marked.is_none()); assert_eq!(e.text(), "abn");
        e.ime(None, "xyz", true, None); e.marked = Some(2..99);           // stale, past the end
        e.ime(None, "q", false, None); assert_eq!(e.text(), "abq");
        let mut f = typed("abc"); f.ime(None, "d", true, None); f.select_all(); f.cut(); assert!(f.marked.is_none());
        f.ime(Some(5..9), "!", false, None); assert_eq!(f.text(), "!");
    }
    #[test] fn a_draft_from_the_hub_leaves_the_word_being_composed() {
        for (hub, now, done) in [("", "に", "日本"), ("back again ", "back again に", "back again 日本")] {
            let mut e = typed("/goal x"); e.ime(None, "に", true, None);
            e.set_while_composing(hub);
            assert_eq!((e.text(), e.marked.clone()), (now, Some(hub.len()..now.len())));
            e.ime(None, "日本", false, None); // the input method's word, chosen
            assert_eq!((e.text(), e.head(), e.marked.is_none()), (done, done.len(), true));
        }
        let mut e = typed("old"); e.set_while_composing("new"); assert_eq!((e.text(), e.marked.is_none()), ("new", true));
    }
}
