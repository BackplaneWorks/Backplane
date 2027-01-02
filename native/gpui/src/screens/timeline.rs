//! The timeline's text: Markdown blocks drawn as styled, wrapped, selectable text (selection runs across blocks and
//! messages), links, code blocks with Copy and light highlighting, tables, and images. What to draw comes from the hub's
//! nodes (screens::md); this file only lays them out and answers the pointer. The pure rules are in md.rs and select.rs.
use super::{images::Slot, md::{self, Align, Block, Dim, Img, Inline, Link, RefChip, Span, Tok, UserSeg}, select::{self, More, Pos, Selection, Text}};
use crate::{art, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use unicode_segmentation::UnicodeSegmentation;
use std::{cell::RefCell, ops::Range, rc::Rc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DragMode { #[default] Char, Word, Block }

// Include the hub, conversation and file root. A second hub may reuse a
// thread id, and switching worktrees can change what a relative path names.
#[derive(Debug, PartialEq)]
struct DragOwner {
    thread: String,
    bot: String,
    root: String,
}

fn drag_owner(data: &Value) -> DragOwner {
    DragOwner {
        thread: data["thread"]["id"].as_str().unwrap_or_default().into(),
        bot: data["bot"]["id"].as_str().unwrap_or_default().into(),
        root: data["thread"]["dragRoot"].as_str().unwrap_or_default().into(),
    }
}

/// Everything the pointer needs about the blocks drawn this frame; rebuilt on every render, the selection survives.
pub struct Registry {
    pub blocks: Vec<Info>, pub dragging: bool, pub entry: usize,
    /// Monotonic counter incremented on every mouse-down so a delayed single-click copy cancels when a second click arrives.
    pub click_seq: u64,
    /// Which surface started the active drag (`Some(true)` = timeline rows, `Some(false)` = doc/outside blocks).
    pub drag_surface: Option<bool>,
    /// What the open asks' cards drew last, for while they are scrolled away (`begin_asks`).
    asks_away: Vec<Info>,
    drag_mode: DragMode,
    drag_origin: Option<(KPos, KPos)>,
    pub drag_pos: Option<Point<Pixels>>,
    pub drag_scrolling: bool,
    export: Option<(Point<Pixels>, Link, DragOwner)>,
    /// The link a plain press went down on: where, and the entry it is in. Its release opens it, whatever was redrawn under the pointer since.
    pressed: Option<(Point<Pixels>, Link, String)>,
    /// The entry being drawn and how many blocks it has had so far: a block's identity is (entry id, index in entry).
    entry_id: String, idx: usize,
    /// The selection as the person made it, by identity; `sel` is that resolved to this frame's ordinals.
    keyed: Option<(KPos, KPos)>, pub sel: Selection,
    /// Where each code block's Copy button was painted this frame (for the check harness), by index.
    pub copies: Vec<(usize, Bounds<Pixels>)>,
    pub copy_seen: usize,
    /// The target of the link under the pointer, shown at the corner of the timeline.
    pub hover: String,
    /// The `$skill` pill under the pointer: where it is drawn and what it says (its name over its description), shown as a tip under it.
    pub tip: Option<(Bounds<Pixels>, Rc<(String, String)>)>,
    /// The thread's design names: its parts, pins and nets in a message are links (screens/xprobe.rs).
    pub design: Rc<super::xprobe::Design>,
    /// The window's app, for a command's Run in terminal (set each frame by the part that draws the rows).
    pub app: Option<WeakEntity<Backplane>>,
    /// While a table row's cells are made: that row's number (`More::cell`), so a copy joins its cells by a tab; `cells` counts the rows made.
    cell_row: Option<u64>, cells: u64,
    /// Entry ids entered in the current frame mapped to their row ordinal (so `enter()` skips O(B) `retain` on the common single-draw path and disambiguates duplicate hub ids across different rows).
    seen: std::collections::HashMap<String, usize>,
    /// First block index in `blocks` for each entry id (for O(1) `at(id, idx)` lookups).
    by_id: std::collections::HashMap<String, usize>,
    /// Only the active span keeps its buttons visible while the pointer travels to them.
    active_chip: Option<SharedString>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct KPos { pub entry: String, pub idx: usize, pub off: usize }
pub struct Info { pub text: String, pub entry: usize, pub id: String, pub idx: usize, pub links: Vec<(Range<usize>, Link)>, pub copy_spans: Vec<(Range<usize>, String, SharedString)>, pub layout: Option<BlockLayout>, pub more: More }
pub type Reg = Rc<RefCell<Registry>>;
/// The asks' cards (approval, question) under the timeline: their blocks are the rows' surface (a selection runs from the thread into them), kept
/// apart by this prefix of their id and drawn after every row.
pub const ASK_ID: &str = "ask:";
pub const ASK_ROW: usize = usize::MAX / 2;
/// Settings' and setup's words (settings.rs `with_sel`): on the "outside" surface, drawn by the window's own frame, so the parts keep them.
pub const SET_ID: &str = "@set:";
/// A block of the viewer's page, a project's README or Settings, not of the rows.
fn outside(id: &str) -> bool { id.is_empty() || id.starts_with("home-readme") || id.starts_with(SET_ID) }
/// Which of `rows` goes by `key`: the row with this id, else the place the key names (a room's post, `talk-3`; an id two rows have, registry `enter`).
pub(crate) fn row_at(rows: &[Value], key: &str) -> Option<usize> {
    if key.is_empty() { return None }
    rows.iter().position(|r| r["id"].as_str() == Some(key))
        .or_else(|| key.strip_prefix("talk-").or_else(|| key.rsplit_once('\x1f').map(|k| k.1))?.parse().ok().filter(|i| *i < rows.len()))
}
/// Whether a block is on the surface asked for: the thread's rows and the asks' cards (`Some(true)`), the viewer's page, a project's README or
/// Settings (`Some(false)`), any.
fn in_scope(b: &Info, rows_only: Option<bool>) -> bool {
    let outside = outside(&b.id);
    match rows_only {
        Some(true) => !outside,
        Some(false) => outside,
        None => true,
    }
}
/// The viewer page's code blocks' Copy places are numbered from here (`copy:1000`...), the thread's rows' from 0: each part may draw without the other.
pub const VIEWER_COPIES: usize = 1000;

impl Default for Registry {
    fn default() -> Self {
        Self {
            blocks: Vec::new(), dragging: false, entry: 0, click_seq: 0,
            drag_surface: None, asks_away: vec![], drag_mode: DragMode::Char, drag_origin: None, drag_pos: None, drag_scrolling: false, export: None, pressed: None,
            entry_id: String::new(), idx: 0, keyed: None, sel: Selection::default(), copies: Vec::new(), copy_seen: 0,
            hover: String::new(), tip: None, design: Default::default(), app: None, cell_row: None, cells: 0,
            seen: Default::default(), by_id: Default::default(),
            active_chip: None,
        }
    }
}

impl Registry {
    fn rebuild_index(&mut self) {
        self.by_id.clear();
        self.seen.clear();
        for (i, b) in self.blocks.iter().enumerate() {
            if !b.id.is_empty() {
                self.by_id.entry(b.id.clone()).or_insert(i);
                self.seen.entry(b.id.clone()).or_insert(b.entry);
            }
        }
    }
    fn push_block(&mut self, info: Info) {
        let pos = self.blocks.len();
        if !info.id.is_empty() {
            self.by_id.entry(info.id.clone()).or_insert(pos);
        }
        self.blocks.push(info);
    }
    /// A new frame: forget the blocks, keep the selection (by identity).
    #[cfg(test)]
    pub fn begin(&mut self) {
        self.blocks.clear(); self.by_id.clear(); self.seen.clear(); self.copies.clear(); self.copy_seen = 0; self.idx = 0; self.entry = 0; self.entry_id.clear();
    }
    /// The viewer's page draws (or is gone): forget the blocks drawn outside the thread's rows (a review or file page, no entry id) and its
    /// code blocks' Copy places (numbered from VIEWER_COPIES). The rows' stay: their part (part.rs) may reuse its last frame.
    pub fn begin_outside(&mut self) { self.blocks.retain(|b| !b.id.is_empty()); self.rebuild_index(); self.copies.retain(|c| c.0 < VIEWER_COPIES); self.copy_seen = VIEWER_COPIES; self.idx = 0; self.entry = 0; self.entry_id.clear(); }
    /// The rows' part draws (or is gone): forget the rows' blocks and Copy places, keep the viewer's, Settings' (drawn by the window) and the asks' (`begin_asks`).
    pub fn begin_rows(&mut self) {
        self.blocks.retain(|b| b.id.is_empty() || b.id.starts_with(ASK_ID) || b.id.starts_with(SET_ID)); self.rebuild_index(); self.copies.retain(|c| c.0 >= VIEWER_COPIES); self.copy_seen = 0; self.idx = 0; self.entry = 0; self.entry_id.clear();
    }
    /// The list draws only the rows on screen, in its own order, and may draw one twice in a frame: the last drawing's blocks stand.
    /// If two different rows ever carry the same hub `id` (e.g. legacy Codex turns reusing `item_0-1`), disambiguate the second row's key so their blocks and selection never collide.
    pub fn enter(&mut self, row: usize, id: &str) {
        let key = if id.is_empty() {
            String::new()
        } else if self.seen.get(id).is_some_and(|&prev| prev != row) {
            format!("{id}\x1f{row}")
        } else {
            id.to_string()
        };
        if !key.is_empty() {
            if self.seen.get(&key) == Some(&row) {
                self.blocks.retain(|b| b.id != key);
                self.rebuild_index();
            }
            self.seen.insert(key.clone(), row);
        }
        self.entry = row; self.entry_id = key; self.idx = 0;
    }
    /// A row's id changed and it is the same row (history.rs `land`): a selection in it stays, and a drag goes on.
    pub fn rename(&mut self, old: &str, new: &str) {
        for k in self.keyed.iter_mut().chain(self.drag_origin.iter_mut()).flat_map(|(a, b)| [a, b]) { if k.entry == old { k.entry = new.to_string() } }
        for b in &mut self.blocks { if b.id == old { b.id = new.to_string() } }
        self.rebuild_index();
    }
    fn next_idx(&mut self) -> usize { let i = self.idx; self.idx += 1; i }
    /// The asks' cards draw again, under the last row. What an open one (`open`: their ids) drew last is kept beside, so a selection that ends in
    /// it holds and copies whole while the card is scrolled away; a closed one's is gone.
    pub fn begin_asks(&mut self, open: &std::collections::HashSet<String>) {
        let drawn: Vec<Info> = { let (asks, rest) = std::mem::take(&mut self.blocks).into_iter().partition(|b| b.id.starts_with(ASK_ID)); self.blocks = rest; asks };
        self.asks_away.retain(|b| !drawn.iter().any(|d| d.id == b.id));
        self.asks_away.extend(drawn);
        self.asks_away.retain(|b| { let id = &b.id[ASK_ID.len()..]; open.contains(id) || id.strip_suffix("-b").is_some_and(|id| open.contains(id)) });
        self.rebuild_index();
    }
    /// What the open asks' cards that are scrolled away would show.
    fn away(&self) -> impl Iterator<Item = &Info> { self.asks_away.iter().filter(|a| !self.blocks.iter().any(|b| b.id == a.id)) }
    fn ask_row(&self, k: &KPos) -> Option<usize> { self.ord(k).map(|p| self.blocks[p.block].entry).or_else(|| self.away().find(|b| b.id == k.entry && b.idx == k.idx).map(|b| b.entry)) }
    /// Draw `f` as the blocks of `id` at `row`, then go on with the scope that was open (the asks' cards are made in the middle of the window's frame).
    pub fn scoped<R>(reg: &Reg, row: usize, id: &str, f: impl FnOnce() -> R) -> R {
        let saved = { let mut r = reg.borrow_mut(); let s = (r.entry, std::mem::take(&mut r.entry_id), r.idx); r.enter(row, id); s };
        let out = f();
        let mut r = reg.borrow_mut(); (r.entry, r.entry_id, r.idx) = saved; out
    }
    /// The block just made gets `more` (a cut activity row's whole text, its tightness).
    pub fn mark_last(&mut self, more: More) { if let Some(b) = self.blocks.last_mut() { b.more = more; } }
    /// The cells made from now on are one table row's (`false`: no longer in a table).
    pub fn table_row(&mut self, on: bool) { self.cell_row = on.then(|| { self.cells += 1; self.cells }); }
    /// Whether a window point is on a block of the surface itself (not in a margin, a gutter or a button between blocks): a double or triple click
    /// selects only there.
    pub fn inside(&self, p: Point<Pixels>, rows_only: bool) -> bool { self.blocks.iter().any(|b| in_scope(b, Some(rows_only)) && b.layout.as_ref().is_some_and(|l| l.bounds().contains(&p))) }
    /// From the first block of a surface (the rows, or the open document's page) to the end of its last: Select all.
    pub fn span(&self, rows_only: bool) -> Option<Selection> {
        let first = self.blocks.iter().position(|b| in_scope(b, Some(rows_only)))?; let last = self.blocks.iter().rposition(|b| in_scope(b, Some(rows_only)))?;
        Some(Selection { anchor: Pos { block: first, off: 0 }, head: Pos { block: last, off: self.blocks[last].text.len() } })
    }
    /// The surface the selection on screen was made on (true: the thread's rows; false: the document's page); None with nothing selected.
    pub fn sel_surface(&self) -> Option<bool> {
        if self.keyed.is_none() || self.sel.anchor == self.sel.head { return None }
        self.blocks.get(self.sel.anchor.block).map(|b| in_scope(b, Some(true)))
    }
    /// Esc: the selection goes (true when there was one).
    pub fn deselect(&mut self) -> bool { let had = self.keyed.is_some() && self.sel.anchor != self.sel.head; self.keyed = None; self.sel = Selection::default(); had }
    /// The block with this identity, as drawn this frame.
    fn at(&self, id: &str, idx: usize) -> Option<usize> {
        if let Some(&base) = self.by_id.get(id) {
            if let Some(b) = self.blocks.get(base + idx) {
                if b.id == id && b.idx == idx { return Some(base + idx); }
            }
        }
        self.blocks.iter().position(|b| b.id == id && b.idx == idx)
    }
    fn links(&self, id: &str, idx: usize) -> &[(Range<usize>, Link)] {
        self.at(id, idx).map_or(&[], |o| self.blocks[o].links.as_slice())
    }
    fn key(&self, p: Pos) -> Option<KPos> { let b = self.blocks.get(p.block)?; Some(KPos { entry: b.id.clone(), idx: b.idx, off: p.off.min(b.text.len()) }) }
    fn ord(&self, k: &KPos) -> Option<Pos> { self.blocks.iter().position(|b| b.id == k.entry && b.idx == k.idx).map(|block| Pos { block, off: k.off }) }
    /// Make `s` (ordinals of this frame) the selection.
    pub fn select(&mut self, s: Selection) {
        self.keyed = self.key(s.anchor).zip(self.key(s.head));
        self.sel = s;
    }
    /// Move the selection's moving end; its other end stays what the person chose, even scrolled away.
    pub fn extend(&mut self, head: Pos) {
        match (self.keyed.clone(), self.key(head)) { (Some((a, _)), Some(h)) => { self.keyed = Some((a, h)); self.sel.head = head; } _ => self.select(Selection { anchor: head, head }) }
    }
    /// Extend an active drag according to its mode (character, double-click word, or triple-click line).
    pub fn extend_drag(&mut self, pos: Pos) {
        let Some(b) = self.blocks.get(pos.block) else { return };
        let (target_start, target_end) = match self.drag_mode {
            DragMode::Char => { self.extend(pos); return; }
            DragMode::Word => {
                let w = select::word_at(&b.text, pos.off);
                (Pos { block: pos.block, off: w.start }, Pos { block: pos.block, off: w.end })
            }
            DragMode::Block => { let l = select::line_at(&b.text, pos.off); (Pos { block: pos.block, off: l.start }, Pos { block: pos.block, off: l.end }) }
        };
        let Some((oa, ob)) = self.drag_origin.clone() else { self.select(Selection { anchor: target_start, head: target_end }); return; };
        let before = self.ord(&oa).map_or_else(|| pos < self.sel.anchor, |a| pos < a);
        let (anchor_k, head_p) = if before { (ob, target_start) } else { (oa, target_end) };
        if let Some(head_k) = self.key(head_p) {
            let anchor_p = self.ord(&anchor_k).unwrap_or(self.sel.anchor);
            self.keyed = Some((anchor_k, head_k));
            self.sel = Selection { anchor: anchor_p, head: head_p };
        }
    }
    #[cfg(test)] pub fn resolve(&mut self) { self.resolve_by(|_| None) }
    /// After the frame's blocks are known: in reading order, and the selection by identity as ordinals. An end scrolled off the rows drawn stands at the
    /// edge of them on its side, so what is on screen of the selection still shows. `row_of`: where a row is in the thread; one that is not there clears it.
    pub fn resolve_by(&mut self, row_of: impl Fn(&str) -> Option<usize>) {
        self.blocks.sort_by_key(|b| b.entry);
        self.rebuild_index();
        let Some((a, h)) = self.keyed.clone() else { self.sel = Selection::default(); return };
        if let Some((anchor, head)) = self.ord(&a).zip(self.ord(&h)) { self.sel = Selection { anchor, head }; return; }
        // (an ask's card is no row: it stands where it is drawn, under them all)
        let at = |k: &KPos| if k.entry.starts_with(ASK_ID) { self.ask_row(k) } else { row_of(&k.entry) };
        let Some((ra, rh)) = at(&a).zip(at(&h)) else { self.keyed = None; self.sel = Selection::default(); return };
        self.sel = self.end(&a, ra).zip(self.end(&h, rh)).map_or(Selection::default(), |(anchor, head)| Selection { anchor, head });
    }
    fn end(&self, k: &KPos, row: usize) -> Option<Pos> {
        if let Some(p) = self.ord(k) { return Some(p); }
        // the edge of what is drawn on its own surface: the page beside the rows is in the same list, and an ask's card is under rows that are not drawn
        let same = |b: &Info| outside(&b.id) == outside(&k.entry);
        if self.blocks.iter().any(|b| same(b) && b.entry == row) {
            // the row is drawn, under another key (an id two rows have goes to the one drawn first)
            return self.blocks.iter().position(|b| same(b) && b.entry == row && b.idx == k.idx).map(|block| Pos { block, off: k.off.min(self.blocks[block].text.len()) });
        }
        if let Some(i) = self.blocks.iter().rposition(|b| same(b) && b.entry < row) { return Some(Pos { block: i, off: self.blocks[i].text.len() }); }
        self.blocks.iter().position(same).map(|block| Pos { block, off: 0 })
    }
    /// The selected text. Rows that are not drawn say what they would show (`shown`, ui.rs `row_shown`), so a copy is the same wherever the thread stands.
    pub fn selected(&self, rows: &[Value], shown: impl Fn(usize) -> Vec<Text>) -> String {
        let Some((a, h)) = self.keyed.clone() else { return select::extract(&self.texts(), &self.sel) };
        let ask = |k: &KPos| k.entry.starts_with(ASK_ID);
        let on_screen = self.ord(&a).is_some() && self.ord(&h).is_some();
        // both on screen: all between is too (not with one end in an ask's card: a row between may be folded away from the list)
        if on_screen && ask(&a) == ask(&h) { return select::extract(&self.texts(), &self.sel); }
        let at = |k: &KPos| if ask(k) { self.ask_row(k) } else { row_at(rows, &k.entry) };
        let Some((ra, rh)) = at(&a).zip(at(&h)) else { return if on_screen { select::extract(&self.texts(), &self.sel) } else { String::new() } };
        let ((lo, from), (hi, to)) = if (ra, a.idx, a.off) <= (rh, h.idx, h.off) { ((ra, a), (rh, h)) } else { ((rh, h), (ra, a)) };
        let mut drawn: std::collections::HashMap<usize, Vec<(usize, Text)>> = Default::default();
        for b in self.blocks.iter().chain(self.away()) {
            if outside(&b.id) { continue }
            let row = if b.id.starts_with(ASK_ID) { Some(b.entry) } else if rows.get(b.entry).is_some_and(|r| r["id"].as_str() == Some(b.id.as_str())) { Some(b.entry) } else { row_at(rows, &b.id) };
            if let Some(row) = row { drawn.entry(row).or_default().push((b.idx, Text { text: b.text.clone(), entry: row, more: b.more.clone() })); }
        }
        let mut asks: Vec<usize> = drawn.keys().copied().filter(|r| *r >= ASK_ROW && (lo..=hi).contains(r)).collect(); asks.sort_unstable();
        let (mut texts, mut start, mut end) = (Vec::new(), None, None);
        for row in (lo..rows.len().min(hi.saturating_add(1))).chain(asks) {
            let base = texts.len();
            let of_row = drawn.remove(&row).unwrap_or_else(|| shown(row).into_iter().map(|mut t| {
                t.entry = row; t.more.cell = t.more.cell.map(|c| c - ((row as u64) << 32)); // (two rows' tables are never one)
                t
            }).enumerate().collect());
            let find = |k: &KPos| of_row.iter().position(|(idx, _)| *idx == k.idx).map(|i| Pos { block: base + i, off: k.off.min(of_row[i].1.text.len()) });
            // (an end whose text is gone, a row that changed or folded since: the row's own edge)
            if row == lo { start = find(&from).or(Some(Pos { block: base, off: 0 })); }
            let last = if row == hi { find(&to) } else { None };
            texts.extend(of_row.into_iter().map(|(_, t)| t));
            if row == hi { end = last.or_else(|| texts.last().map(|t| Pos { block: texts.len() - 1, off: t.text.len() })); }
        }
        start.zip(end).filter(|(s, e)| s <= e).map_or(String::new(), |(anchor, head)| select::extract(&texts, &Selection { anchor, head }))
    }
    /// Select from `a` to `h` by what they are, drawn or not.
    fn select_keys(&mut self, a: KPos, h: KPos, row_of: impl Fn(&str) -> Option<usize>) { self.keyed = Some((a, h)); self.resolve_by(row_of); }
    /// Everything the rows hold, from the first to the last and the asks' cards under them, whatever of it is drawn: Select all.
    fn select_rows(&mut self, rows: &[Value], shown: impl Fn(usize) -> Vec<Text>) -> bool {
        let Some(drawn) = self.span(true) else { return false };
        // the key a row's blocks go by: the one it is drawn under, else its id (with its place where another row has the same)
        let key = |r: &Self, row: usize| r.blocks.iter().find(|b| b.entry == row && in_scope(b, Some(true))).map_or_else(|| {
            let id = rows[row]["id"].as_str().unwrap_or("");
            if id.is_empty() { format!("talk-{row}") } else if row_at(rows, id) == Some(row) { id.to_string() } else { format!("{id}\x1f{row}") } // i18n-ok: a row's key
        }, |b| b.id.clone());
        let first = (0..rows.len()).find(|i| !shown(*i).is_empty()).map(|i| KPos { entry: key(self, i), idx: 0, off: 0 });
        let last = (0..rows.len()).rev().find_map(|i| { let t = shown(i); t.last().map(|l| KPos { entry: key(self, i), idx: t.len() - 1, off: l.text.len() }) });
        let card = self.key(drawn.head).filter(|k| k.entry.starts_with(ASK_ID));
        let Some((a, h)) = first.or_else(|| self.key(drawn.anchor)).zip(card.or(last).or_else(|| self.key(drawn.head))) else { return false };
        self.select_keys(a, h, |k| row_at(rows, k)); true
    }
    pub fn texts(&self) -> Vec<Text> { self.blocks.iter().map(|b| Text { text: b.text.clone(), entry: b.entry, more: b.more.clone() }).collect() }
    /// The position under a window point: inside a block its character; elsewhere the nearest block, above it its start, below its end.
    /// Optionally restricted to timeline row blocks (`Some(true)`) or doc/outside blocks (`Some(false)`).
    pub fn hit_scoped(&self, p: Point<Pixels>, rows_only: Option<bool>) -> Option<Pos> {
        let matches = |b: &Info| in_scope(b, rows_only);
        // the block under the point first (a table's cells share a row, so distance alone would pick the first), else the nearest
        let inside = self.blocks.iter().position(|b| matches(b) && b.layout.as_ref().map_or(false, |l| l.bounds().contains(&p)));
        let i = match inside {
            Some(i) => i,
            None => {
                let mut best: Option<(Pixels, Pixels, usize)> = None;
                for (i, b) in self.blocks.iter().enumerate() {
                    if !matches(b) { continue; }
                    let Some(l) = &b.layout else { continue };
                    let r = l.bounds();
                    let dy = if p.y < r.top() { r.top() - p.y } else if p.y > r.bottom() { p.y - r.bottom() } else { px(0.) };
                    let dx = if p.x < r.left() { r.left() - p.x } else if p.x > r.right() { p.x - r.right() } else { px(0.) };
                    if best.map_or(true, |(by, bx, _)| (dy, dx) < (by, bx)) { best = Some((dy, dx, i)); }
                }
                best?.2
            }
        };
        let l = self.blocks[i].layout.as_ref()?;
        let r = l.bounds(); let len = self.blocks[i].text.len();
        // at or past the right edge of a one-line block: its end (a row drawn cut to one line ends at its real end)
        let one_line = r.size.height <= l.line_height() * 1.5;
        let off = if p.y < r.top() { 0 } else if p.y > r.bottom() || (one_line && p.x >= r.right() - px(1.)) { len } else { match l.closest_index_for_position(p) { Ok(o) | Err(o) => o.min(len) } };
        Some(Pos { block: i, off })
    }
    /// A press of the left button at `p` (`pos`: where `hit_scoped` puts it): a click puts the caret there (Shift extends the selection), a double
    /// click selects the word and a triple the line (a block without newlines: the block), and the drag that follows goes by the same unit. Only on a block itself: off every block
    /// (a margin, a fold's head, a button) a double or triple click clears the selection as a click does. True when it picked text.
    pub fn press(&mut self, p: Point<Pixels>, pos: Pos, clicks: usize, shift: bool, rows_only: bool) -> bool {
        let texts = self.texts();
        let direct = clicks < 2 || self.inside(p, rows_only);
        match clicks {
            2 if direct => {
                let w = select::word_at(&texts[pos.block].text, pos.off);
                self.select(Selection { anchor: Pos { block: pos.block, off: w.start }, head: Pos { block: pos.block, off: w.end } });
                self.drag_mode = DragMode::Word; self.drag_origin = self.keyed.clone();
            }
            n if n >= 3 && direct => {
                if let Some(s) = select::line_range(&texts, pos) { self.select(s); }
                self.drag_mode = DragMode::Block; self.drag_origin = self.keyed.clone();
            }
            _ => {
                if shift && direct { self.extend(pos); } else { self.select(Selection { anchor: pos, head: pos }); }
                self.drag_mode = DragMode::Char; self.drag_origin = None;
            }
        }
        self.dragging = true; self.drag_surface = Some(rows_only); self.drag_pos = Some(p);
        clicks >= 2 && direct
    }
    /// The chip drawn at `p` in the block of `pos` (a chip is one place to the selection, its start or its end, so its own box says whether the pointer is on it).
    pub fn chip_at(&self, pos: Pos, p: Point<Pixels>) -> Option<(Range<usize>, Bounds<Pixels>, &ChipPaint)> {
        let Some(BlockLayout::Flow(l)) = self.blocks.get(pos.block)?.layout.as_ref() else { return None };
        l.lines.iter().flat_map(|vl| vl.items.iter()).find_map(|it| match it { FlowItem::Chip { rect, range, paint, .. } if rect.contains(&p) => Some((range.clone(), *rect, paint)), _ => None })
    }
    /// The link at `pos`, or the one a chip at `p` stands for (a skill's pill opens its SKILL.md wherever on it the pointer is).
    pub fn link_under(&self, pos: Pos, p: Point<Pixels>) -> Option<&Link> {
        if let Some((range, _, _)) = self.chip_at(pos, p) { return self.blocks.get(pos.block)?.links.iter().find(|(r, _)| *r == range).map(|(_, l)| l) }
        // by the boxes it is drawn in, as the hand over it is: a caret place is the nearest gap between letters, so it misses a link's last
        // half letter and gives the empty space beside a link to it
        let b = self.blocks.get(pos.block)?; let l = b.layout.as_ref()?;
        b.links.iter().find(|(r, _)| link_boxes(l.range_rects(r)).any(|b| b.contains(&p))).map(|(_, l)| l)
    }
    pub fn copy_span_at(&self, pos: Pos) -> Option<(String, SharedString)> { self.blocks.get(pos.block)?.copy_spans.iter().find(|(r, _, _)| r.contains(&pos.off)).map(|(_, t, id)| (t.clone(), id.clone())) }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind { Body, Quote, Code, Head,
    /** in the colour of what it is drawn in (a tool row's faint line, a card's dim detail, an error's red): a line that was plain text before */ Plain }

/// A block of text that paints its own selection and reports its layout to the registry.
pub struct SelText { spans: Vec<Span>, plain: SharedString, kind: Kind, light: bool, reg: Reg, id: String, idx: usize, styled: Option<StyledText>, tokens: Vec<(Range<usize>, Tok)>,
    /// A line drawn in colours its caller chose (the Diff page's code: the hub's word classes and the words that changed): each run's
    /// length in bytes, colour and shade, in the mono font. Empty for every other text.
    paint: Vec<(usize, Hsla, Option<Hsla>)>,
    /// The code spans with a copy button (md::CopyAs): where they are in the text, what they copy, and their buttons while shown.
    chips: Vec<Chip>,
    /// The text ranges drawn on a shade (a code span, a key, a Settings link's button): painted under the selection, which is under the glyphs.
    shaded: Vec<Range<usize>>,
    /// The named references (a thread, a project...): each a box on the accent's tint, as the pills of a person's message are.
    pills: Vec<(Range<usize>, md::PillLook)> }
/// The ranges of `spans` that are named references.
fn pill_ranges(spans: &[Span]) -> Vec<(Range<usize>, md::PillLook)> {
    let (mut out, mut at): (Vec<(Range<usize>, md::PillLook)>, usize) = (Vec::new(), 0);
    for s in spans {
        let r = at..at + s.text.len(); at = r.end;
        if let Some(p) = s.style.pill.filter(|_| !s.text.is_empty()) {
            // a name with emphasis inside is one box
            match out.last_mut() { Some((l, q)) if l.end == r.start && *q == p => l.end = r.end, _ => out.push((r, p)) }
        }
    }
    out
}
/// The ranges of `spans` drawn on a shade (`code`, `kbd`, a link into Settings or a plan, drawn as a button).
pub fn shaded(spans: &[Span]) -> Vec<Range<usize>> {
    let mut out = Vec::new(); let mut at = 0usize;
    for s in spans {
        let button = s.style.link.as_ref().is_some_and(|l| l.href.starts_with("backplane://settings/") || l.href.starts_with("backplane://plan/"));
        if !s.text.is_empty() && (s.style.code || s.style.kbd || button) { out.push(at..at + s.text.len()); }
        at += s.text.len();
    }
    out
}
/// The rectangles a text range covers, line by line, from `a` (its start's position) to `b` (its end's), lines `lh` tall in text `left`..`right`.
pub fn line_rects(a: Point<Pixels>, b: Point<Pixels>, lh: Pixels, left: Pixels, right: Pixels) -> Vec<Bounds<Pixels>> {
    if a.y == b.y { return vec![Bounds::from_corners(a, point(b.x, b.y + lh))] }
    let mut out = vec![Bounds::from_corners(a, point(right, a.y + lh))];
    let mut y = a.y + lh;
    while y < b.y { out.push(Bounds::from_corners(point(left, y), point(right, y + lh))); y += lh; }
    out.push(Bounds::from_corners(point(left, b.y), point(b.x, b.y + lh)));
    out
}
/// Where a link drawn in `rects` is pressed: two pixels past its letters at each side, as a named reference's box is drawn.
fn link_boxes(rects: Vec<Bounds<Pixels>>) -> impl Iterator<Item = Bounds<Pixels>> {
    rects.into_iter().map(|b| Bounds::from_corners(point(b.left() - px(2.), b.top()), point(b.right() + px(2.), b.bottom())))
}
struct Chip { range: Range<usize>, text: SharedString, cmd: bool, is_link: bool, editor_path: Option<String>, id: SharedString, el: Option<AnyElement>, hot: Vec<Bounds<Pixels>>, shown: bool }

/// The only safe place for a bar is empty space on its own row. Stay inside the
/// block (including its reserved padding), even in a table cell or a narrow pane.
/// Plain code already copies on click, so don't put a distant button after prose.
fn chip_bar_bounds(last: Bounds<Pixels>, row: Bounds<Pixels>, area: Bounds<Pixels>, bar: Size<Pixels>, adjacent_only: bool) -> Option<Bounds<Pixels>> {
    if adjacent_only && row.right() > last.right() { return None }
    let x = row.right().max(last.right()) + px(3.);
    let y = last.top() + (last.size.height - bar.height) / 2.;
    let b = Bounds::new(point(x, y), bar);
    (bar.height <= last.size.height && b.is_contained_within(&area)).then_some(b)
}

impl SelText {
    /// A click on a link opens it, and a command also offers Run. Reserve space
    /// for these controls at layout time, so hovering never rewraps the text.
    fn button_room(&self) -> Pixels {
        if self.chips.iter().any(|ch| ch.cmd || ch.editor_path.is_some()) { px(52.) }
        else if self.chips.iter().any(|ch| ch.is_link) { px(28.) }
        else { px(0.) }
    }
    pub fn new(reg: &Reg, spans: Vec<Span>, kind: Kind, light: bool) -> Self {
        let mut r = reg.borrow_mut();
        let spans = if kind == Kind::Code || kind == Kind::Plain || r.design.is_empty() { spans } else { super::xprobe::links(spans, &r.design) };
        let mut at = 0usize; let mut links = Vec::new();
        for s in &spans { if let Some(l) = &s.style.link { links.push((at..at + s.text.len(), l.clone())); } at += s.text.len(); }
        let entry = r.entry; let (id, idx) = (r.entry_id.clone(), r.next_idx());
        let mut chips = Vec::new(); let mut copy_spans = Vec::new(); let mut at = 0usize;
        for s in &spans {
            // every code span and bare file-path link copies (the hub's `copy` says what it is; a command also gets Run in terminal), its button shown on hover
            let is_file = s.style.link.as_ref().is_some_and(|l| l.file);
            if (s.style.copy.is_some() || s.style.code || is_file) && !s.text.trim().is_empty() {
                let k = s.style.copy;
                let cid = SharedString::from(format!("ic-{id}-{idx}-{at}"));
                if s.style.link.is_none() && (s.style.copy.is_some() || s.style.code) {
                    copy_spans.push((at..at + s.text.len(), s.text.clone(), cid.clone()));
                }
                let editor_path = s.style.link.as_ref().filter(|link| link.file).and_then(|link| {
                    match super::linkroute::route(&link.href, true) {
                        super::linkroute::Route::File(path) => Some(path),
                        _ => None,
                    }
                });
                chips.push(Chip { editor_path, range: at..at + s.text.len(), text: s.text.clone().into(), cmd: k == Some(md::CopyAs::Cmd), is_link: s.style.link.is_some(), id: cid, el: None, hot: vec![], shown: false });
            }
            at += s.text.len();
        }
        let more = More { cell: r.cell_row, ..More::default() };
        let plain_str = md::plain(&spans);
        let plain = SharedString::from(plain_str.clone());
        r.push_block(Info { text: plain_str, entry, id: id.clone(), idx, links, copy_spans, layout: None, more });
        drop(r);
        let shaded = if kind == Kind::Code { Vec::new() } else { shaded(&spans) };
        let pills = pill_ranges(&spans);
        Self { spans, plain, kind, light, reg: reg.clone(), id, idx, styled: None, tokens: Vec::new(), paint: Vec::new(), chips, shaded, pills }
    }
    fn runs(&self, base: &TextStyle) -> Vec<TextRun> {
        let c = |n: &str| theme::color(self.light, n);
        let mono = art::mono_font();
        let mut runs = Vec::new();
        if !self.paint.is_empty() {
            return self.paint.iter().filter(|p| p.0 > 0).map(|(len, color, shade)| TextRun { len: *len, font: mono.clone(), color: *color, background_color: *shade, underline: None, strikethrough: None }).collect();
        }
        if self.kind == Kind::Code {
            // light highlighting over the whole block (the chat carries no language), tokens computed when it was parsed
            for (r, tok) in &self.tokens {
                let color = match *tok { Tok::Keyword => c("accent"), Tok::Str => c("ok"), Tok::Comment => c("faint"), Tok::Number => c("dim"), Tok::Plain => c("text") };
                runs.push(TextRun { len: r.len(), font: mono.clone(), color: color.into(), background_color: None, underline: None, strikethrough: None });
            }
            if runs.is_empty() {
                let len = self.spans.iter().map(|s| s.text.len()).sum();
                runs.push(TextRun { len, font: mono, color: c("text").into(), background_color: None, underline: None, strikethrough: None });
            }
            return runs;
        }
        for s in &self.spans {
            if s.text.is_empty() { continue; }
            let mut font = base.font();
            if s.style.bold || self.kind == Kind::Head { font.weight = FontWeight::BOLD; }
            if s.style.italic { font.style = FontStyle::Italic; }
            if s.style.code { font = mono.clone(); }
            // a link into Settings (an agent's "Open Settings › CAD"): drawn as a button, a filled label with no underline
            let button = s.style.link.as_ref().is_some_and(|l| l.href.starts_with("backplane://settings/") || l.href.starts_with("backplane://plan/"));
            if button { font.weight = FontWeight::BOLD; }
            let color: Hsla = if s.style.pill == Some(md::PillLook::Missing) { c("dim").into() } else if s.style.link.is_some() { c("accent").into() } else if self.kind == Kind::Plain { base.color } else if self.kind == Kind::Quote || s.style.small { c("dim").into() } else { c("text").into() };
            runs.push(TextRun {
                len: s.text.len(), font, color: color.into(),
                // a code span's shade is painted under the selection by `paint` (shaded), not by the text: a run's own background covered the highlight
                background_color: None,
                underline: (s.style.link.is_some() && !button && s.style.pill.is_none()).then(|| UnderlineStyle { color: Some(color.into()), thickness: px(1.), wavy: false }),
                strikethrough: s.style.strike.then(|| StrikethroughStyle { color: Some(color.into()), thickness: px(1.) }),
            });
        }
        runs
    }
}

impl IntoElement for SelText { type Element = Self; fn into_element(self) -> Self { self } }

impl Element for SelText {
    type RequestLayoutState = ();
    type PrepaintState = Vec<(Hitbox, CursorStyle)>;
    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> { None }
    fn request_layout(&mut self, id: Option<&GlobalElementId>, inspector: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let runs = self.runs(&window.text_style());
        let mut styled = StyledText::new(self.plain.clone()).with_runs(runs);
        let r = styled.request_layout(id, inspector, window, cx);
        self.styled = Some(styled);
        r
    }
    fn prepaint(&mut self, id: Option<&GlobalElementId>, inspector: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Vec<(Hitbox, CursorStyle)> {
        let mut unit = ();
        if let Some(s) = self.styled.as_mut() { s.prepaint(id, inspector, bounds, &mut unit, window, cx); }
        // the OS I-beam over selectable text, the hand over a link (the later request wins where they overlap)
        let mut out = vec![(window.insert_hitbox(bounds, HitboxBehavior::Normal), CursorStyle::IBeam)];
        let Some(styled) = self.styled.as_ref() else { return out };
        let layout = styled.layout().clone();
        {
            let registry = self.reg.borrow();
            for (r, link) in registry.links(&self.id, self.idx) {
                let rects = layout.range_rects(r.clone());
                // (check mode: where each link is, for the e2e drivers that click one)
                if crate::art::rects_on() && let Some(first) = rects.first() {
                    /* i18n-ok: an e2e rect name */ crate::art::report(&format!("link:{}", link.href.replace(['"', '\\'], "")), *first, window.scale_factor());
                }
                for rect in link_boxes(rects) { out.push((window.insert_hitbox(rect, HitboxBehavior::Normal), CursorStyle::PointingHand)); }
            }
        }
        if art::rects_on() && !self.id.is_empty() && self.kind != Kind::Plain {
            for (i, row) in layout.range_rects(0..self.plain.len()).into_iter().enumerate() {
                art::report(&format!("md-row:{}-{}-{i}", self.id, self.idx), row, window.scale_factor());
            }
        }
        if self.chips.is_empty() { return out }
        let mouse = window.mouse_position();
        let (app, active, dragging) = {
            let r = self.reg.borrow();
            (r.app.clone(), r.active_chip.clone(), r.dragging)
        };
        let room = self.button_room();
        let mut area = bounds;
        area.size.width += room;
        let area = area.intersect(&window.content_mask().bounds);
        let mut over_action = false;
        for ch in &mut self.chips {
            ch.el = None;
            ch.hot = layout.range_rects(ch.range.clone());
            if art::rects_on() && let Some(last) = ch.hot.last() {
                art::report(&format!("span:{}", ch.id), *last, window.scale_factor());
            }
            // A click-to-copy span in the intervening prose doesn't close a
            // command's bar while the pointer travels across it.
            ch.shown = !dragging && ch.hot.iter().any(|b| b.contains(&mouse));
            over_action |= ch.shown && (ch.cmd || ch.is_link);
        }
        let mut rows = None;
        let light = self.light;
        for ch in &mut self.chips {
            let Some(last) = ch.hot.last().copied() else { continue };
            let on_span = ch.shown;
            let was_open = active.as_ref() == Some(&ch.id);
            let focused = super::copyable::focused(&ch.id, window)
                || (ch.cmd && super::copyable::focused(&SharedString::from(format!("run:{}", ch.id)), window));
            let pinned = !over_action && (focused || super::copyable::just_copied(&ch.id));
            ch.shown |= pinned;
            let plain = !ch.cmd && !ch.is_link;
            // Keep the shared space for actions that need a button. Plain
            // spans in the same paragraph still copy directly on click.
            if plain && room > px(0.) { continue }
            if !ch.shown && !was_open && !art::rects_on() && !gpui::audit::measuring() { continue }

            let rows = rows.get_or_insert_with(|| layout.range_rects(0..self.plain.len()));
            let Some(mut row) = rows.iter().find(|r| r.top() == last.top()).copied() else { continue };
            // range_rects is left-relative. For centered/right-aligned documents
            // only the reserved space beyond the text box is known to be free.
            if window.text_style().text_align != TextAlign::Left { row.size.width = bounds.size.width; }
            let mut bar = div().flex().items_center().gap_px();
            if let (true, Some(app)) = (ch.cmd, app.clone()) { bar = bar.child(super::copyable::run_button(light, ch.id.clone(), ch.text.clone(), false, app, cx)); }
            if let (Some(path), Some(app)) = (ch.editor_path.clone(), app.clone()) {
                let action = div().id(SharedString::from(format!("editor-{}", ch.id)))
                    .flex_none().w(px(21.)).h(crate::scale::tpx(18.)).flex().items_center().justify_center()
                    .cursor_pointer().hover(|s| s.bg(theme::color(light, "raise")))
                    .tooltip(crate::keys::tip("Open in Editor", "", light))
                    .child(art::icon("external-link", 13., theme::color(light, "accent")))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = app.update(cx, |this, _| {
                            let params = serde_json::json!({"thread": this.thread_raw_id(), "path": path, "how":"editor-link"});
                            let _ = this.tx.try_send(crate::hub::Command::Rpc("files.reveal".into(), super::settings::Secret(params), "files-editor"));
                        });
                    });
                bar = bar.child(action);
            }
            bar = bar.child(super::copyable::inline_button(light, ch.id.clone(), ch.text.clone(), cx));
            let mut el = bar.into_any_element();
            let bar_size = el.layout_as_root(size(AvailableSpace::MinContent, AvailableSpace::MinContent), window, cx);
            let Some(b) = chip_bar_bounds(last, row, area, bar_size, plain) else { continue };
            if gpui::audit::measuring() {
                // Include potential hover bars even when the test pointer is
                // elsewhere. Only the remainder of this visual row is free.
                let free = Bounds::from_corners(point(row.right(), row.top()), point(area.right(), row.bottom()));
                gpui::audit::extent(free, b, false, None);
            }
            // The bridge keeps the bar open but has no hitbox. Links, selection
            // and other spans between the source and its buttons remain live.
            let bridge = Bounds::from_corners(point(last.right(), last.top()), point(b.right(), last.bottom()));
            let over = !dragging && (on_span || (was_open && !over_action && bridge.contains(&mouse)));
            if over { self.reg.borrow_mut().active_chip = Some(ch.id.clone()); }
            else if was_open && self.reg.borrow().active_chip.as_ref() == Some(&ch.id) { self.reg.borrow_mut().active_chip = None; }
            ch.shown = pinned || over;
            if !ch.shown && !art::rects_on() { continue }
            ch.hot.push(bridge);
            el.prepaint_at(b.origin, window, cx);
            ch.el = Some(el);
        }
        out
    }
    fn paint(&mut self, id: Option<&GlobalElementId>, inspector: Option<&InspectorElementId>, bounds: Bounds<Pixels>, rl: &mut (), pre: &mut Vec<(Hitbox, CursorStyle)>, window: &mut Window, cx: &mut App) {
        let Some(styled) = self.styled.as_mut() else { return };
        let layout = styled.layout().clone();
        // in order: a code span's shade, the selection over it, then the glyphs (a run's own background would cover the selection)
        let (lh, left, right) = (layout.line_height(), bounds.left(), bounds.right());
        let shade = theme::color(self.light, "raise");
        for r in &self.shaded {
            // row by wrapped row, around the span's own glyphs (`range_rects`): two positions and the text's edges left a box after the last word of the
            // row above a span that wrapped whole (a position on a wrap point is the end of the row before), and ran a wrapped span's shade to the edge
            for q in layout.range_rects(r.clone()) { window.paint_quad(fill(q, shade)); }
        }
        let accent: Hsla = theme::color(self.light, "accent").into(); let faint: Hsla = theme::color(self.light, "faint").into();
        for (r, look) in &self.pills {
            let (bg, border, line) = match look { md::PillLook::Here => (accent.opacity(0.12), accent.opacity(0.45), BorderStyle::Solid), md::PillLook::Missing => (gpui::transparent_black(), faint, BorderStyle::Dashed) };
            for q in layout.range_rects(r.clone()) {
                // two pixels over the glyphs at each side (a space is wider), one off the line above and below
                let q = Bounds::from_corners(point((q.left() - px(2.)).max(left), q.top() + px(1.)), point((q.right() + px(2.)).min(right), q.bottom() - px(1.)));
                window.paint_quad(gpui::quad(q, Corners::default(), bg, Edges::all(px(1.)), border, line));
            }
        }
        // Feedback stays under the selection and glyphs, even when no icon fits.
        for ch in &self.chips {
            if ch.shown {
                let copied = super::copyable::just_copied(&ch.id);
                let mut tint = theme::color(self.light, if copied { "ok" } else { "accent" });
                tint.a = if copied { 0.22 } else { 0.10 };
                for q in layout.range_rects(ch.range.clone()) { window.paint_quad(fill(q, tint)); }
            }
        }
        let range = { let r = self.reg.borrow(); r.at(&self.id, self.idx).and_then(|o| r.sel.within(o, r.blocks[o].text.len())) };
        if let Some(range) = range {
            let tint = select::highlight(self.light);
            // (an end past what a line cut short draws stands at its drawn end)
            let at = |i: usize| layout.position_for_index(i).or_else(|| layout.position_for_index(layout.len()));
            if let (Some(pa), Some(pb)) = (at(range.start), at(range.end)) { for q in line_rects(pa, pb, lh, left, right) { window.paint_quad(fill(q, tint)); } }
        }
        styled.paint(id, inspector, bounds, rl, &mut (), window, cx);
        for (h, style) in pre.iter() { window.set_cursor_style(*style, h); }
        for ch in self.chips.iter_mut() { if let Some(el) = ch.el.as_mut() { el.paint(window, cx); } }
        // the pointer coming onto a code span or leaving it draws the view it is in again (not the whole window), which shows or hides its buttons
        let hot: Vec<(Vec<Bounds<Pixels>>, bool)> = self.chips.iter().filter(|c| !c.hot.is_empty()).map(|c| (c.hot.clone(), c.shown)).collect();
        if !hot.is_empty() && !crate::art::rects_on() {
            let owner = window.try_current_view();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble { return }
                if hot.iter().any(|(h, shown)| h.iter().any(|b| b.contains(&e.position)) != *shown) {
                    match owner { Some(v) => cx.notify(v), None => window.refresh() }
                }
            });
        }
        let mut r = self.reg.borrow_mut(); if let Some(o) = r.at(&self.id, self.idx) { r.blocks[o].layout = Some(BlockLayout::Text(layout)); }
    }
}

/// Stored layout of one painted text block (plain `StyledText` or inline-chip `FlowText`).
#[derive(Clone)]
pub enum BlockLayout {
    Text(TextLayout),
    Flow(FlowLayout),
}

impl BlockLayout {
    pub fn bounds(&self) -> Bounds<Pixels> {
        match self { Self::Text(l) => l.bounds(), Self::Flow(l) => l.bounds }
    }
    pub fn line_height(&self) -> Pixels {
        match self { Self::Text(l) => l.line_height(), Self::Flow(l) => l.line_height }
    }
    pub fn closest_index_for_position(&self, p: Point<Pixels>) -> Result<usize, usize> {
        match self { Self::Text(l) => l.closest_index_for_position(p), Self::Flow(l) => l.index_for_position(p) }
    }
    pub fn position_for_index(&self, index: usize) -> Option<Point<Pixels>> {
        match self { Self::Text(l) => l.position_for_index(index), Self::Flow(l) => l.position_for_index(index) }
    }
    /// The boxes the text of `r` is drawn in, one for each line it is on.
    pub fn range_rects(&self, r: &Range<usize>) -> Vec<Bounds<Pixels>> {
        match self { Self::Text(l) => l.range_rects(r.clone()), Self::Flow(l) => flow_range_rects(&l.lines, r, l.line_height) }
    }
}

#[derive(Clone)]
pub enum FlowItem {
    Text { x: Pixels, text_y: Pixels, range: Range<usize>, shaped: ShapedLine },
    Chip { rect: Bounds<Pixels>, range: Range<usize>, amp: ShapedLine, label: ShapedLine, amp_x: Pixels, label_x: Pixels, paint: ChipPaint },
}

/// How a pill's box is drawn, what pointing at it says (its name over its description and what it is), and what a click on it opens (a bot, thread,
/// project or room: its kind and id; a skill's SKILL.md is a link over the pill instead).
#[derive(Clone)]
pub struct ChipPaint { pub bg: Hsla, pub border: Hsla, pub dashed: bool, pub tip: Option<Rc<(String, String)>>, pub open: Option<(String, String)> }

#[derive(Clone)]
pub struct FlowLine {
    pub top: Pixels,
    pub height: Pixels,
    pub text_y: Pixels,
    pub range: Range<usize>,
    pub items: Vec<FlowItem>,
}

#[derive(Clone)]
pub struct FlowLayout {
    pub bounds: Bounds<Pixels>,
    pub line_height: Pixels,
    pub text_len: usize,
    pub lines: Vec<FlowLine>,
}

impl FlowLayout {
    pub fn index_for_position(&self, p: Point<Pixels>) -> Result<usize, usize> {
        if self.lines.is_empty() || p.y < self.bounds.top() { return Err(0) }
        for vl in &self.lines {
            if p.y <= vl.top + vl.height {
                let Some(first) = vl.items.first() else { return Err(vl.range.start) };
                let first_x = match first { FlowItem::Text { x, .. } => *x, FlowItem::Chip { rect, .. } => rect.left() };
                if p.x < first_x { return Err(vl.range.start) }
                for it in &vl.items {
                    match it {
                        FlowItem::Text { x, range, shaped, .. } => {
                            if p.x <= *x + shaped.width {
                                let off = shaped.closest_index_for_x((p.x - *x).max(px(0.)));
                                return Ok((range.start + off).min(range.end));
                            }
                        }
                        FlowItem::Chip { rect, range, .. } => {
                            if p.x <= rect.right() {
                                let mid = rect.left() + rect.size.width / 2.;
                                return Ok(if p.x < mid { range.start } else { range.end });
                            }
                        }
                    }
                }
                return Err(vl.range.end);
            }
        }
        Err(self.text_len)
    }

    pub fn position_for_index(&self, index: usize) -> Option<Point<Pixels>> {
        if index > self.text_len { return None }
        for vl in &self.lines {
            if index < vl.range.start { return Some(point(self.bounds.left(), vl.top + vl.text_y)) }
            if index <= vl.range.end {
                for it in &vl.items {
                    match it {
                        FlowItem::Text { x, text_y, range, shaped } if index >= range.start && index <= range.end => {
                            return Some(point(*x + shaped.x_for_index(index - range.start), vl.top + *text_y));
                        }
                        FlowItem::Chip { rect, range, .. } if index >= range.start && index <= range.end => {
                            let x = if index == range.end { rect.right() } else { rect.left() };
                            return Some(point(x, vl.top + vl.text_y));
                        }
                        _ => {}
                    }
                }
                return Some(point(self.bounds.left(), vl.top + vl.text_y));
            }
        }
        None
    }
}

#[derive(Clone, Debug, PartialEq)]
struct WrapAtom {
    width: f32,
    is_space: bool,
    is_chip: bool,
    glue_prev: bool,
}

/// Groups wrappable atoms into visual lines `(atom_range, has_chip)` under optional `wrap_w`, keeping
/// adjacent pieces together only while their combined advances fit a whole row.
/// Spaces have advances too, including preserved indentation and trailing spaces.
fn wrap_flow_lines(atoms: &[WrapAtom], wrap_w: Option<f32>) -> Vec<(Range<usize>, bool)> {
    if atoms.is_empty() { return vec![(0..0, false)] }
    let Some(max_w) = wrap_w else {
        return vec![(0..atoms.len(), atoms.iter().any(|a| a.is_chip))];
    };
    struct Cluster { range: Range<usize>, width: f32, is_space: bool, has_chip: bool }
    let mut clusters: Vec<Cluster> = Vec::new();
    for (i, a) in atoms.iter().enumerate() {
        if a.glue_prev && !a.is_space && clusters.last().is_some_and(|c| !c.is_space && c.width + a.width <= max_w) {
            let c = clusters.last_mut().unwrap();
            c.range.end = i + 1;
            c.width += a.width;
            c.has_chip |= a.is_chip;
        } else {
            clusters.push(Cluster { range: i..i + 1, width: a.width, is_space: a.is_space, has_chip: a.is_chip });
        }
    }
    let mut out = Vec::new();
    let (mut line_start, mut line_end, mut cur_w, mut has_chip) = (0usize, 0usize, 0.0f32, false);
    for cl in clusters {
        let empty = line_start == line_end;
        if empty {
            line_start = cl.range.start;
            line_end = cl.range.end;
            cur_w = cl.width;
            has_chip = cl.has_chip;
            continue;
        }
        if cur_w + cl.width > max_w + 0.01 {
            out.push((line_start..line_end, has_chip));
            line_start = cl.range.start;
            line_end = cl.range.end;
            cur_w = cl.width;
            has_chip = cl.has_chip;
        } else {
            line_end = cl.range.end;
            cur_w += cl.width;
            has_chip |= cl.has_chip;
        }
    }
    out.push((line_start..line_end, has_chip));
    out
}

#[derive(Clone)]
enum RawPiece {
    Span { text: String, style: md::Style, range: Range<usize> },
    /// A reference word's pill: its sigil, the rest of the word as written, whether it is a `$word` that names no skill, its tip and what it opens.
    /// `named`: an address under its name, so what is drawn is not the text of `range`.
    Chip { mark: String, label: String, named: bool, range: Range<usize>, missing: bool, tip: Rc<(String, String)>, open: Option<(String, String)> },
}

#[derive(Clone)]
struct HardLine {
    range: Range<usize>,
    pieces: Vec<RawPiece>,
}

#[derive(Clone)]
enum AtomKind {
    Text(ShapedLine),
    Chip { amp: ShapedLine, label: ShapedLine, width: Pixels, height: Pixels, pad_x: Pixels, gap: Pixels, paint: ChipPaint },
}

#[derive(Clone)]
struct MeasuredAtom {
    range: Range<usize>,
    width: f32,
    is_space: bool,
    is_chip: bool,
    glue_prev: bool,
    kind: AtomKind,
}

#[derive(Clone)]
enum BuiltItem {
    Text { x: Pixels, range: Range<usize>, shaped: ShapedLine },
    Chip { x: Pixels, w: Pixels, h: Pixels, pad_x: Pixels, gap: Pixels, range: Range<usize>, amp: ShapedLine, label: ShapedLine, paint: ChipPaint },
}

#[derive(Clone)]
struct BuiltLine {
    top: Pixels,
    height: Pixels,
    text_y: Pixels,
    range: Range<usize>,
    items: Vec<BuiltItem>,
}

#[derive(Clone)]
struct BuiltFlow {
    wrap_w: Option<f32>,
    size: Size<Pixels>,
    lh: Pixels,
    lines: Vec<BuiltLine>,
}

fn span_run(style: &md::Style, base_font: &Font, light: bool) -> TextRun {
    let c = |n: &str| theme::color(light, n);
    let mut font = base_font.clone();
    if style.bold { font.weight = FontWeight::BOLD; }
    if style.italic { font.style = FontStyle::Italic; }
    if style.code { font = art::mono_font(); }
    let button = style.link.as_ref().is_some_and(|l| l.href.starts_with("backplane://settings/") || l.href.starts_with("backplane://plan/"));
    if button { font.weight = FontWeight::BOLD; }
    let color = if style.pill == Some(md::PillLook::Missing) { c("dim") } else if style.link.is_some() { c("accent") } else if style.small { c("dim") } else { c("text") };
    TextRun {
        len: 0,
        font,
        color: color.into(),
        background_color: None,
        underline: (style.link.is_some() && !button && style.pill.is_none()).then(|| UnderlineStyle { color: Some(color.into()), thickness: px(1.), wavy: false }),
        strikethrough: style.strike.then(|| StrikethroughStyle { color: Some(color.into()), thickness: px(1.) }),
    }
}

fn shape_text_piece(text: &str, style: &md::Style, base_font: &Font, font_size: Pixels, light: bool, window: &Window) -> ShapedLine {
    let mut run = span_run(style, base_font, light);
    run.len = text.len();
    window.text_system().shape_line(SharedString::from(text.to_string()), font_size, &[run], None)
}

fn shape_truncated_label(label: &str, max_w: Pixels, base_font: &Font, font_size: Pixels, color: Rgba, window: &Window) -> ShapedLine {
    let make = |s: &str| {
        let run = TextRun { len: s.len(), font: base_font.clone(), color: color.into(), background_color: None, underline: None, strikethrough: None };
        window.text_system().shape_line(SharedString::from(s.to_string()), font_size, &[run], None)
    };
    let full = make(label);
    if full.width <= max_w { return full; }
    let chars: Vec<&str> = label.graphemes(true).collect();
    let mut lo = 1usize;
    let mut hi = chars.len();
    let mut best = make("…");
    if best.width > max_w { return make(""); }
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let cand: String = chars[..mid].concat() + "…";
        let shaped = make(&cand);
        if shaped.width <= max_w {
            best = shaped;
            lo = mid + 1;
        } else {
            if mid == 0 { break; }
            hi = mid - 1;
        }
    }
    best
}

/// Fit a prefix by advance, never by the nearest caret (which rounds up).
/// Bound the work on long tokens by probing progressively larger prefixes.
/// Keep a single grapheme intact even when the viewport is smaller than it.
fn fit_piece(text: &str, width: Option<f32>, shape: impl Fn(&str) -> ShapedLine) -> (usize, ShapedLine) {
    let Some(width) = width else { return (text.len(), shape(text)) };
    let mut ends = text.grapheme_indices(true).map(|(i, _)| i).skip(1).chain([text.len()]);
    let mut cuts = Vec::new();
    let mut n = 64;
    let mut shaped = loop {
        cuts.extend(ends.by_ref().take(n));
        let end = *cuts.last().unwrap();
        let line = shape(&text[..end]);
        if line.width > px(width) { break line; }
        if end == text.len() { return (end, line); }
        n *= 2;
    };
    let x = shaped.index_for_x(px(width)).unwrap_or(text.len());
    let mut count = cuts.partition_point(|&i| i <= x).max(1);
    loop {
        let cut = cuts[count - 1];
        shaped = shape(&text[..cut]);
        if shaped.width <= px(width) || count == 1 { return (cut, shaped); }
        count -= 1;
    }
}

fn split_hard_lines(segs: &[UserSeg]) -> Vec<HardLine> {
    let mut out = Vec::new();
    let mut cur = Vec::new();
    let mut byte_at = 0usize;
    let mut line_start = 0usize;
    for seg in segs {
        match seg {
            UserSeg::Pill(k) => {
                let len = k.word.len(); let named = !k.shown.is_empty(); let said = if named { &k.shown } else { &k.word };
                // a name begins with its sigil (`%Project · Title`); one that has none is all label
                let cut = if named && !said.starts_with(['%', '#', '@']) { 0 } else { said.chars().next().map_or(0, char::len_utf8) };
                cur.push(RawPiece::Chip { mark: said[..cut].to_string(), label: said[cut..].to_string(), named, range: byte_at..byte_at + len, missing: k.missing(), tip: Rc::new(k.tip()), open: k.opens() });
                byte_at += len;
            }
            UserSeg::Span(sp) => {
                for (i, part) in sp.text.split('\n').enumerate() {
                    if i > 0 {
                        out.push(HardLine { range: line_start..byte_at, pieces: std::mem::take(&mut cur) });
                        byte_at += 1;
                        line_start = byte_at;
                    }
                    if !part.is_empty() {
                        let len = part.len();
                        cur.push(RawPiece::Span { text: part.to_string(), style: sp.style.clone(), range: byte_at..byte_at + len });
                        byte_at += len;
                    }
                }
            }
        }
    }
    out.push(HardLine { range: line_start..byte_at, pieces: cur });
    out
}

fn flow_range_rects(lines: &[FlowLine], r: &Range<usize>, lh: Pixels) -> Vec<Bounds<Pixels>> {
    let mut out = Vec::new();
    for vl in lines {
        if r.end <= vl.range.start || r.start >= vl.range.end { continue }
        for it in &vl.items {
            match it {
                FlowItem::Text { x, text_y, range, shaped } => {
                    let a = r.start.max(range.start);
                    let b = r.end.min(range.end);
                    if a < b {
                        let x0 = *x + shaped.x_for_index(a - range.start);
                        let x1 = *x + shaped.x_for_index(b - range.start);
                        out.push(Bounds::from_corners(point(x0, vl.top + *text_y), point(x1, vl.top + *text_y + lh)));
                    }
                }
                FlowItem::Chip { rect, range, .. } => {
                    if r.start < range.end && r.end > range.start {
                        out.push(*rect);
                    }
                }
            }
        }
    }
    out
}

/// Selectable, wrapping paragraph element that renders resolved `&provider/model` references as
/// inline bordered chips while keeping raw text selection/copy (`&provider/model`) and link hits intact.
pub struct FlowText {
    text_len: usize,
    hard_lines: Rc<Vec<HardLine>>,
    light: bool,
    reg: Reg,
    id: String,
    idx: usize,
    shaded: Vec<Range<usize>>,
    measured: Rc<RefCell<Option<BuiltFlow>>>,
    layout: Option<FlowLayout>,
}

impl FlowText {
    pub fn new(reg: &Reg, raw_text: &str, segs: &[UserSeg], light: bool) -> Self {
        let mut r = reg.borrow_mut();
        let mut at = 0usize;
        let mut links = Vec::new();
        let mut shaded = Vec::new();
        for seg in segs {
            match seg {
                UserSeg::Span(sp) => {
                    if let Some(l) = &sp.style.link { links.push((at..at + sp.text.len(), l.clone())); }
                    let button = sp.style.link.as_ref().is_some_and(|l| l.href.starts_with("backplane://settings/") || l.href.starts_with("backplane://plan/"));
                    if !sp.text.is_empty() && (sp.style.code || sp.style.kbd || button) { shaded.push(at..at + sp.text.len()); }
                    at += sp.text.len();
                }
                // a skill's pill opens its SKILL.md, as a link to that file does (a word that names no skill opens nothing)
                UserSeg::Pill(k) => { if k.kind == "skill" && !k.missing() && !k.path.is_empty() { links.push((at..at + k.word.len(), Link { href: k.path.clone(), file: true })); } at += k.word.len(); }
            }
        }
        let entry = r.entry;
        let (id, idx) = (r.entry_id.clone(), r.next_idx());
        r.push_block(Info { text: raw_text.to_string(), entry, id: id.clone(), idx, links, copy_spans: vec![], layout: None, more: More::default() });
        drop(r);
        let hard_lines = Rc::new(split_hard_lines(segs));
        Self { text_len: raw_text.len(), hard_lines, light, reg: reg.clone(), id, idx, shaded, measured: Rc::new(RefCell::new(None)), layout: None }
    }

    fn build(hard_lines: &[HardLine], light: bool, wrap_w: Option<f32>, style: &TextStyle, window: &Window) -> BuiltFlow {
        let c = |n: &str| theme::color(light, n);
        let sc = crate::scale::s();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let lh = style.line_height.to_pixels(font_size.into(), window.rem_size());
        let base_font = style.font();
        // a pill is its word in a box: the text's own size, the line's own height (a row with one is no taller)
        let pad_x = px(4. * sc);
        let gap = px(1. * sc);
        let chip_h = lh - px(2. * sc);
        let chip_line_h = lh;

        let mut built_lines = Vec::new();
        let mut y = px(0.);
        let mut max_w = px(0.);

        for hl in hard_lines {
            if hl.pieces.is_empty() {
                built_lines.push(BuiltLine { top: y, height: lh, text_y: px(0.), range: hl.range.clone(), items: Vec::new() });
                y += lh;
                continue;
            }
            let mut atoms: Vec<MeasuredAtom> = Vec::new();
            // Match before splitting styled runs. Byte-preserving edits keep the source
            // ranges valid even when the middle of an email is a bold or linked span.
            let masked_line = crate::streamer::active().map(|masker| {
                let mut line = String::with_capacity(hl.range.len());
                for piece in &hl.pieces {
                    match piece {
                        RawPiece::Span { text, .. } => line.push_str(text),
                        RawPiece::Chip { range, named: true, .. } => line.extend(std::iter::repeat_n(' ', range.len())),
                        RawPiece::Chip { mark, label, .. } => { line.push_str(mark); line.push_str(label); }
                    }
                }
                masker.same_width(&line, false)
            });
            for p in &hl.pieces {
                match p {
                    RawPiece::Chip { mark, label, range, missing, tip, open, named } => {
                        // every kind the same: the sigil in the accent and the word on the accent's tint; a `$word` that names no skill is dim and dashed
                        let a: Hsla = c("accent").into();
                        let (mark_c, label_c, paint) = if *missing { (c("faint"), c("dim"), ChipPaint { bg: gpui::transparent_black(), border: c("faint").into(), dashed: true, tip: Some(tip.clone()), open: None }) }
                            else { (c("accent"), c("text"), ChipPaint { bg: a.opacity(0.12), border: a.opacity(0.45), dashed: false, tip: Some(tip.clone()), open: open.clone() }) };
                        let mut amp_font = base_font.clone();
                        amp_font.weight = FontWeight::BOLD;
                        let amp = window.text_system().shape_line(SharedString::from(mark.clone()), font_size, &[TextRun { len: mark.len(), font: amp_font, color: mark_c.into(), background_color: None, underline: None, strikethrough: None }], None);
                        let own = if *named { crate::streamer::active().map(|m| m.same_width(label, false)) } else { None };
                        let masked_label = if *named { own.as_deref().unwrap_or(label) } else { masked_line.as_ref().map_or(label.as_str(), |line|
                            &line[range.start - hl.range.start + mark.len()..range.end - hl.range.start]) };
                        let chrome = pad_x * 2. + amp.width + gap;
                        let max_label_w = wrap_w.map_or(px(260. * sc), |w| (px(w) - chrome).max(px(0.)));
                        let lbl = shape_truncated_label(masked_label, max_label_w, &base_font, font_size, label_c, window);
                        let w = chrome + lbl.width;
                        let glue_prev = atoms.last().is_some_and(|prev| !prev.is_space);
                        atoms.push(MeasuredAtom {
                            range: range.clone(),
                            width: f32::from(w),
                            is_space: false,
                            is_chip: true,
                            glue_prev,
                            kind: AtomKind::Chip { amp, label: lbl, width: w, height: chip_h, pad_x, gap, paint },
                        });
                    }
                    RawPiece::Span { text, style: sp_style, range } => {
                        let text: &str = masked_line.as_ref().map_or(text.as_str(), |line|
                            &line[range.start - hl.range.start..range.end - hl.range.start]);
                        let mut pos = 0usize;
                        while pos < text.len() {
                            let ws = text[pos..].chars().next().unwrap().is_whitespace();
                            let mut end = pos;
                            for ch in text[pos..].chars() {
                                if ch.is_whitespace() != ws { break }
                                end += ch.len_utf8();
                            }
                            let mut sub_start = pos;
                            let mut first_sub = true;
                            while sub_start < end {
                                let (cut, shaped) = fit_piece(&text[sub_start..end], wrap_w, |s|
                                    shape_text_piece(s, sp_style, &base_font, font_size, light, window));
                                let start = range.start + sub_start;
                                atoms.push(MeasuredAtom {
                                    range: start..start + cut,
                                    width: f32::from(shaped.width),
                                    is_space: ws,
                                    is_chip: false,
                                    glue_prev: first_sub && !ws && atoms.last().is_some_and(|prev| !prev.is_space),
                                    kind: AtomKind::Text(shaped),
                                });
                                sub_start += cut;
                                first_sub = false;
                            }
                            pos = end;
                        }
                    }
                }
            }

            let wrap_atoms: Vec<WrapAtom> = atoms.iter().map(|a| WrapAtom { width: a.width, is_space: a.is_space, is_chip: a.is_chip, glue_prev: a.glue_prev }).collect();
            for (atom_range, has_chip) in wrap_flow_lines(&wrap_atoms, wrap_w) {
                let line_h = if has_chip { chip_line_h } else { lh };
                let text_y = (line_h - lh) / 2.;
                let line_atoms = &atoms[atom_range];
                let line_byte_range = line_atoms.first().map(|a| a.range.start).unwrap_or(hl.range.start)..line_atoms.last().map(|a| a.range.end).unwrap_or(hl.range.end);

                // Use the exact glyphs we measured. Re-shaping across boundaries
                // after wrapping can change the advance and invalidate the fit.
                let mut merged = Vec::new();
                let mut x = px(0.);
                for a in line_atoms {
                    match &a.kind {
                        AtomKind::Text(shaped) => {
                            merged.push(BuiltItem::Text { x, range: a.range.clone(), shaped: shaped.clone() });
                            x += shaped.width;
                        }
                        AtomKind::Chip { amp, label, width, height, pad_x, gap, paint } => {
                            merged.push(BuiltItem::Chip { x, w: *width, h: *height, pad_x: *pad_x, gap: *gap, range: a.range.clone(), amp: amp.clone(), label: label.clone(), paint: paint.clone() });
                            x += *width;
                        }
                    }
                }
                max_w = max_w.max(x.ceil());
                built_lines.push(BuiltLine { top: y, height: line_h, text_y, range: line_byte_range, items: merged });
                y += line_h;
            }
        }

        let out_w = wrap_w.map_or(max_w, |mw| max_w.min(px(mw)));
        BuiltFlow { wrap_w, size: size(out_w, y.max(lh)), lh, lines: built_lines }
    }
}

impl IntoElement for FlowText { type Element = Self; fn into_element(self) -> Self { self } }

fn flow_needs_rebuild(cached_wrap_w: Option<f32>, cached_w: f32, cached_lines: usize, bounds_w: f32) -> bool {
    cached_w > bounds_w + 0.5 || cached_wrap_w.is_some_and(|w| bounds_w > w + 0.5 && cached_lines > 1)
}

impl Element for FlowText {
    type RequestLayoutState = ();
    type PrepaintState = Vec<(Hitbox, CursorStyle)>;
    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> { None }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, _: &mut App) -> (LayoutId, ()) {
        let style = window.text_style();
        let hard_lines = self.hard_lines.clone();
        let light = self.light;
        let cache = self.measured.clone();
        let layout_id = window.request_measured_layout(Default::default(), move |known, avail, window, _| {
            let wrap_w = known.width.or(match avail.width { AvailableSpace::Definite(x) => Some(x), _ => None }).map(f32::from);
            let mut g = cache.borrow_mut();
            if g.as_ref().is_none_or(|b| b.wrap_w != wrap_w) {
                *g = Some(FlowText::build(&hard_lines, light, wrap_w, &style, window));
            }
            g.as_ref().unwrap().size
        });
        (layout_id, ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, _: &mut App) -> Vec<(Hitbox, CursorStyle)> {
        let style = window.text_style();
        let bounds_w = f32::from(bounds.size.width);
        let built = {
            let mut g = self.measured.borrow_mut();
            let need_rebuild = g.as_ref().is_none_or(|b| flow_needs_rebuild(b.wrap_w, f32::from(b.size.width), b.lines.len(), bounds_w));
            if need_rebuild {
                *g = Some(FlowText::build(&self.hard_lines, self.light, Some(bounds_w), &style, window));
            }
            g.as_ref().unwrap().clone()
        };
        let lines = built.lines.into_iter().map(|vl| {
            let top = bounds.top() + vl.top;
            let items = vl.items.into_iter().map(|it| match it {
                BuiltItem::Text { x, range, shaped } => FlowItem::Text { x: bounds.left() + x, text_y: vl.text_y, range, shaped },
                BuiltItem::Chip { x, w, h, pad_x, gap, range, amp, label, paint } => {
                    let chip_y = top + (vl.height - h) / 2.;
                    let rect = Bounds::new(point(bounds.left() + x, chip_y), size(w, h));
                    let amp_x = rect.left() + pad_x;
                    let label_x = amp_x + amp.width + gap;
                    FlowItem::Chip { rect, range, amp, label, amp_x, label_x, paint }
                }
            }).collect();
            FlowLine { top, height: vl.height, text_y: vl.text_y, range: vl.range, items }
        }).collect();
        let layout = FlowLayout { bounds, line_height: built.lh, text_len: self.text_len, lines };

        let mut out = vec![(window.insert_hitbox(bounds, HitboxBehavior::Normal), CursorStyle::IBeam)];
        for (r, link) in self.reg.borrow().links(&self.id, self.idx) {
            let rects = flow_range_rects(&layout.lines, r, layout.line_height);
            if crate::art::rects_on() && let Some(first) = rects.first() {
                /* i18n-ok: an e2e rect name */ crate::art::report(&format!("link:{}", link.href.replace(['"', '\\'], "")), *first, window.scale_factor());
            }
            for rect in link_boxes(rects) {
                out.push((window.insert_hitbox(rect, HitboxBehavior::Normal), CursorStyle::PointingHand));
            }
        }
        // a pill that opens what it names (a bot, a thread, a project, a room) is pressed like a link
        for vl in &layout.lines { for it in &vl.items { if let FlowItem::Chip { rect, paint, .. } = it { if paint.open.is_some() { out.push((window.insert_hitbox(*rect, HitboxBehavior::Normal), CursorStyle::PointingHand)); } } } }
        self.layout = Some(layout);
        out
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), pre: &mut Vec<(Hitbox, CursorStyle)>, window: &mut Window, cx: &mut App) {
        let Some(layout) = self.layout.clone() else { return };
        window.with_content_mask(Some(ContentMask { bounds: layout.bounds }), |window| {
            let c = |n: &str| theme::color(self.light, n);
            let shade = c("raise");
            for r in &self.shaded {
                for q in flow_range_rects(&layout.lines, r, layout.line_height) { window.paint_quad(fill(q, shade)); }
            }
            for vl in &layout.lines {
                for it in &vl.items {
                    if let FlowItem::Chip { rect, paint, .. } = it {
                        window.paint_quad(gpui::quad(*rect, Corners::default(), paint.bg, Edges::all(px(1.)), paint.border, if paint.dashed { BorderStyle::Dashed } else { BorderStyle::Solid }));
                    }
                }
            }
            let sel_range = { let r = self.reg.borrow(); r.at(&self.id, self.idx).and_then(|o| r.sel.within(o, r.blocks[o].text.len())) };
            if let Some(range) = sel_range {
                let tint = select::highlight(self.light);
                for q in flow_range_rects(&layout.lines, &range, layout.line_height) { window.paint_quad(fill(q, tint)); }
            }
            for vl in &layout.lines {
                for it in &vl.items {
                    match it {
                        FlowItem::Text { x, text_y, shaped, .. } => {
                            if gpui::audit::measuring() {
                                gpui::audit::extent(layout.bounds, Bounds::new(point(*x, vl.top + *text_y), size(shaped.width, layout.line_height)), false, Some(&shaped.text));
                            }
                            let _ = shaped.paint(point(*x, vl.top + *text_y), layout.line_height, window, cx);
                        }
                        FlowItem::Chip { rect, amp, label, amp_x, label_x, .. } => {
                            let h = rect.size.height;
                            let y = rect.top();
                            if gpui::audit::measuring() {
                                gpui::audit::extent(layout.bounds, *rect, false, None);
                                gpui::audit::extent(*rect, Bounds::new(point(*label_x, y), size(label.width, h)), false, Some(&label.text));
                            }
                            let _ = amp.paint(point(*amp_x, y), h, window, cx);
                            let _ = label.paint(point(*label_x, y), h, window, cx);
                        }
                    }
                }
            }
        });
        for (h, style) in pre.iter() { window.set_cursor_style(*style, h); }
        let mut r = self.reg.borrow_mut();
        if let Some(o) = r.at(&self.id, self.idx) { r.blocks[o].layout = Some(BlockLayout::Flow(layout)); }
    }
}

pub(crate) fn text(reg: &Reg, light: bool, spans: Vec<Span>, kind: Kind) -> AnyElement {
    let text = SelText::new(reg, spans, kind, light);
    let room = text.button_room();
    if room > px(0.) { div().min_w_0().pr(room).child(text).into_any_element() } else { text.into_any_element() }
}
fn plain_spans(s: &str) -> Vec<Span> { vec![Span { text: s.to_string(), style: Default::default() }] }
/// A line that was plain text (a tool or activity row, an ask's words, a reply's Finished stamp), now selectable with the font and colour around it:
/// `shown` as drawn, `whole` what a copy that runs to its end gives (a heredoc's first line is drawn, all of it is copied).
pub(crate) fn line_text(reg: &Reg, light: bool, shown: String, whole: &str) -> AnyElement {
    let more = shown_line(shown.clone(), whole).more;
    let el = SelText::new(reg, plain_spans(&shown), Kind::Plain, light).into_any_element();
    reg.borrow_mut().mark_last(more); el
}

/// The block of a `line_text` or `code_line` that is out of view and not drawn (the Diff page's rows): the selection, Select all and a copy
/// see the same blocks in the same order as if it were; it has no place on screen.
pub(crate) fn line_undrawn(reg: &Reg, text: &str) {
    let mut r = reg.borrow_mut();
    let (entry, id, idx) = (r.entry, r.entry_id.clone(), r.next_idx());
    r.push_block(Info { text: text.to_string(), entry, id, idx, links: vec![], copy_spans: vec![], layout: None, more: More { whole: None, tight: true, cell: None } });
}

/// A line of code that selects and copies as `line_text` does, drawn in the colours given: `paint` is each run's length in bytes, colour
/// and shade, and covers the whole text (a paint that does not is dropped, and the line is drawn plain).
pub(crate) fn code_line(reg: &Reg, light: bool, text: String, paint: Vec<(usize, Hsla, Option<Hsla>)>) -> AnyElement {
    let whole = paint.iter().map(|p| p.0).sum::<usize>() == text.len();
    let mut s = SelText::new(reg, plain_spans(&text), Kind::Plain, light);
    if whole { s.paint = paint; }
    let el = s.into_any_element();
    reg.borrow_mut().mark_last(More { whole: None, tight: true, cell: None }); el
}

/// A person's message whose text may wrap gets the bubble's full width (640 px at most) instead of shrinking to its text: a shrink-to-fit
/// parent let the layout measure the wrapping text at one width and paint it at another, so a long message was drawn over what follows it.
/// A message of short lines never wraps and keeps its snug bubble.
/// A message with pictures is laid out in blocks too: in the snug flex bubble the pictures' wrapping row was measured on one line and painted on
/// two, so the second picture spilled out of the bubble over the rows below and the composer.
pub fn bubble_full_width(text: &str, attachments: &Value) -> bool {
    text.lines().any(|l| l.chars().count() > 60) || !split_attachments(attachments).0.is_empty()
}

/// [`bubble_full_width`] with a lower threshold when the message has pills (each is a little wider than its word).
pub fn bubble_full_width_with_chips(text: &str, attachments: &Value, has_chips: bool) -> bool {
    bubble_full_width(text, attachments) || (has_chips && text.lines().any(|l| l.chars().count() > 40))
}

/// A user's message text.
pub fn user_text(reg: &Reg, light: bool, s: &str, refs: &[String]) -> AnyElement { user_text_scoped(reg, light, s, refs, true) }

pub fn user_text_scoped(reg: &Reg, light: bool, s: &str, refs: &[String], allow_relative: bool) -> AnyElement {
    text(reg, light, md::chips(md::linkify_scoped(s, allow_relative), refs), Kind::Body)
}

/// A user's message text with a pill in the place of each of its reference words (`pills`: the hub's refs), from the cache: `linkify` and the cut into
/// words run only when the message or its refs change. Answers whether a pill was drawn.
pub fn user_text_with_pills_cached(cache: &mut ParseCache, id: &str, reg: &Reg, light: bool, s: &str, pills: &[RefChip], allow_relative: bool) -> (AnyElement, bool) {
    let segs = cache.get_user_segments(id, s, pills, allow_relative);
    if !segs.iter().any(UserSeg::is_chip) {
        let spans: Vec<Span> = segs.iter().filter_map(|seg| match seg { UserSeg::Span(sp) => Some(sp.clone()), _ => None }).collect();
        return (text(reg, light, spans, Kind::Body), false);
    }
    (FlowText::new(reg, s, &segs, light).into_any_element(), true)
}

/// An invisible overlay that records where its parent was painted, for the check harness's control rectangles.
fn copy_probe(reg: &Reg, ix: usize) -> impl IntoElement {
    let reg = reg.clone();
    canvas(|b, _, _| b, move |_, b, _, _| { reg.borrow_mut().copies.push((ix, b)); }).absolute().size_full()
}

/// The texts `block_el` puts in the registry for these blocks, in its order, without drawing them (`key`: as given to `chat_blocks`): what a copy of a
/// message says when it is not on screen. The two go together: a_row_not_drawn_copies_what_it_shows (`copy_tests`) holds each to the other.
pub(crate) fn shown_texts(blocks: &[Block], key: &str) -> Vec<Text> {
    let mut out = Vec::new(); for (i, b) in blocks.iter().enumerate() { shown_block(b, &format!("{key}-{i}"), &mut out); } out // i18n-ok: a block's key
}
fn shown_block(b: &Block, key: &str, out: &mut Vec<Text>) {
    let mut add = |s: &[Span]| out.push(Text::new(md::plain(s), 0));
    match b {
        Block::Para(s) | Block::Heading(_, s) | Block::Quote(s) => add(s),
        Block::Code(t, _, _) => out.push(Text::new(t.clone(), 0)),
        Block::Flow(parts, _) => for p in parts { if let Inline::Text(s) = p { add(s) } },
        Block::List { items, .. } => for (i, it) in items.iter().enumerate() {
            if !it.spans.is_empty() || it.sub.is_empty() { out.push(Text::new(md::plain(&it.spans), 0)); }
            for (k, s) in it.sub.iter().enumerate() { shown_block(s, &format!("{key}-{i}-{k}"), out); } // i18n-ok: a block's key
        },
        Block::Table { head, rows } => {
            let cols = head.len().max(rows.iter().map(Vec::len).max().unwrap_or(0)).max(1);
            for r in (!head.is_empty()).then_some(head).into_iter().chain(rows.iter().take(TABLE_ROWS)) {
                // a number no drawn row's cells have (`table_row` counts up from 0)
                let row = Some(u64::MAX - out.len() as u64);
                for i in 0..cols { out.push(Text { text: r.get(i).map_or(String::new(), |c| md::plain(c)), entry: 0, more: More { cell: row, ..More::default() } }); }
            }
        }
        Block::Aligned(_, bs) | Block::Callout(_, bs) => for (i, b) in bs.iter().enumerate() { shown_block(b, &format!("{key}-{i}"), out); }, // i18n-ok: a block's key
        Block::Details { summary, open, blocks } => {
            add(summary);
            if details_shown(key, *open) { for (i, b) in blocks.iter().enumerate() { shown_block(b, &format!("{key}-{i}"), out); } } // i18n-ok: a block's key
        }
        Block::Rule | Block::Anchor(_) => {}
    }
}
/// A line of the kind `line_text` makes.
pub(crate) fn shown_line(shown: String, whole: &str) -> Text {
    let more = More { whole: (!whole.is_empty() && whole != shown).then(|| whole.to_string()), tight: true, cell: None };
    Text { text: shown, entry: 0, more }
}
/// A row's blocks as the hub sent them, those of a page of older history unpacked; None when it has none.
pub(crate) fn row_blocks(row: &Value) -> Option<Vec<Block>> {
    if let Some(nodes) = row["blocks"].as_array() { return (!nodes.is_empty()).then(|| md::parse(nodes)); }
    Some(md::parse(super::history::expanded_blocks(row)?.as_array()?))
}
/// The most rows of a table that are drawn.
const TABLE_ROWS: usize = 500;
fn details_shown(key: &str, open: bool) -> bool { open != DETAILS.with(|d| d.borrow().contains(key)) }

/// A list: a marker column and the item, its nested lists below it one step in. Bullets change with the level (• ◦ ▪), numbers keep their own count.
fn list_el(cx: &mut Context<Backplane>, reg: &Reg, light: bool, b: &Block, key: &str, level: usize, media: Option<Media<'_>>) -> AnyElement {
    let Block::List { ordered, start, items } = b else { return block_el(cx, reg, light, b, key, media) };
    let c = |n: &str| theme::color(light, n);
    let mut col = div().flex().flex_col().gap_1();
    if level == 0 { col = col.pl(px(8.)); }
    for (i, it) in items.iter().enumerate() {
        let mark = match it.checked { Some(true) => "☑".to_string(), Some(false) => "☐".to_string(), None if *ordered => format!("{}.", u128::from(*start) + i as u128), None => ["•", "◦", "▪"][level % 3].to_string() };
        let mut body = div().flex_1().min_w_0().flex().flex_col().gap_1();
        if !it.spans.is_empty() || it.sub.is_empty() { body = body.child(text(reg, light, it.spans.clone(), Kind::Body)); }
        for (k, s) in it.sub.iter().enumerate() { body = body.child(list_el(cx, reg, light, s, &format!("{key}-{i}-{k}"), if matches!(s, Block::List { .. }) { level + 1 } else { level }, media)); }
        col = col.child(div().flex().gap_2().child(div().min_w(px(18.)).flex_shrink_0().text_color(c(if it.checked == Some(true) { "ok" } else { "dim" })).child(mark)).child(body));
    }
    col.into_any_element()
}

pub(crate) fn table_shell(light: bool, key: &str) -> Stateful<Div> {
    div().id(SharedString::from(format!("tbl-{key}"))).w_full().min_w_0().overflow_x_scroll().border_1().border_color(theme::color(light, "line")).flex().flex_col().text_size(crate::scale::tpx(12.5))
}
// Scroll extents come from the viewport's direct children, not their
// descendants. Give every row the same minimum including cell padding and
// room for inline copy/run controls, even when its text happens to be short.
fn table_column_width() -> Pixels { crate::scale::tpx(112.) }
pub(crate) fn table_row_shell(light: bool, cols: usize) -> Div {
    div().min_w(table_column_width() * cols).flex().border_b_1().border_color(theme::color(light, "line"))
}
pub(crate) fn table_cell_shell() -> Div {
    div().flex_1().min_w(table_column_width()).px_2().py_1()
}

pub fn block_el(cx: &mut Context<Backplane>, reg: &Reg, light: bool, b: &Block, key: &str, media: Option<Media<'_>>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let is_doc = matches!(media, Some(Media::Doc(_)));
    match b {
        Block::Para(s) => text(reg, light, s.clone(), Kind::Body),
        Block::Heading(l, s) => {
            // a document's h1 and h2 are underlined, as GitHub draws them
            let h = div().text_size(crate::scale::tpx(if is_doc { doc_heading_size(*l) } else { heading_size(*l) })).mt_1().child(text(reg, light, s.clone(), Kind::Head));
            if is_doc && *l <= 2 { h.pb_1().border_b_1().border_color(c("line")).into_any_element() } else { h.into_any_element() }
        }
        Block::Flow(parts, level) => flow_el(cx, reg, light, parts, *level, key, media, Align::Left),
        Block::Aligned(a, bs) => {
            let mut col = aligned_column(*a);
            for (i, b) in bs.iter().enumerate() {
                let k = format!("{key}-{i}");
                col = col.child(match b { Block::Flow(p, l) => flow_el(cx, reg, light, p, *l, &k, media, *a), _ => block_el(cx, reg, light, b, &k, media) });
            }
            col.into_any_element()
        }
        Block::Callout(kind, bs) => {
            let (word, tone) = kind.as_deref().map(alert_of).map_or((None, "line"), |(w, t)| (Some(w), t));
            let mut col = div().border_l_2().border_color(c(tone)).pl_3().flex().flex_col().gap_2();
            if let Some(w) = word { col = col.child(div().font_weight(FontWeight::BOLD).text_color(c(tone)).child(crate::i18n::t(w))); }
            for (i, b) in bs.iter().enumerate() { col = col.child(block_el(cx, reg, light, b, &format!("{key}-{i}"), media)); }
            col.into_any_element()
        }
        Block::Details { summary, open, blocks } => {
            let k = key.to_string();
            let shown = details_shown(&k, *open);
            let head = div().id(SharedString::from(format!("details-{key}"))).flex().gap_2().items_center().cursor_pointer()
                .child(div().text_color(c("dim")).child(if shown { "▾" } else { "▸" })).child(div().flex_1().min_w_0().child(text(reg, light, summary.clone(), Kind::Body)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.screens.reg.borrow().sel.collapsed() { return; }
                    DETAILS.with(|d| { let mut d = d.borrow_mut(); if !d.remove(&k) { d.insert(k.clone()); } }); cx.notify();
                }));
            let mut col = div().flex().flex_col().gap_2().child(head);
            if shown { let mut inner = div().pl_4().flex().flex_col().gap_2(); for (i, b) in blocks.iter().enumerate() { inner = inner.child(block_el(cx, reg, light, b, &format!("{key}-{i}"), media)); } col = col.child(inner); }
            col.into_any_element()
        }
        Block::Anchor(id) => { let id = id.clone(); canvas(|_, _, _| (), move |b, _, _, _| { ANCHORS.with(|a| { a.borrow_mut().insert(id.clone(), b); }); }).w_full().h(px(0.)).into_any_element() }
        Block::Quote(s) => div().border_l_2().border_color(c("line")).pl_3().child(text(reg, light, s.clone(), Kind::Quote)).into_any_element(),
        Block::Rule => div().h(px(1.)).w_full().bg(c("line")).my_1().into_any_element(),
        Block::List { .. } => list_el(cx, reg, light, b, key, 0, media),
        Block::Code(t, tokens, cmd) => {
            let copy_ix = { let mut r = reg.borrow_mut(); let n = r.copy_seen; r.copy_seen += 1; n };
            let id = SharedString::from(format!("code-{key}"));
            let app = cx.entity().downgrade();
            div().w_full().bg(c("raise")).border_1().border_color(c("line")).flex().flex_col()
                .child(div().flex().flex_wrap().flex_shrink_0().justify_end().gap_1().px_2().pt_1().pb_1()
                    .when(*cmd, |d| d.child(super::copyable::run_button(light, id.clone(), t.clone(), true, app, cx)))
                    .child(div().relative().child(super::copyable::button(light, id.clone(), t.clone(), super::copyable::Opts { word: true, always: true }, cx)).child(copy_probe(reg, copy_ix))))
                .child(div().id(SharedString::from(format!("code-{key}"))).min_w_0().flex().overflow_x_scroll().px_2().pb_2().text_size(crate::scale::tpx(12.)).whitespace_nowrap().child(div().flex_none().child({ let mut s = SelText::new(reg, plain_spans(t), Kind::Code, light); s.tokens = tokens.clone(); s.into_any_element() })))
                .into_any_element()
        }
        Block::Table { head, rows } => {
            let cols = head.len().max(rows.iter().map(Vec::len).max().unwrap_or(0)).max(1);
            // a row's cells are marked as one (`More::cell`): a copy joins them by a tab, rows by a newline, as a sheet takes them
            let row = |cells: &Vec<Vec<Span>>, bold: bool| {
                reg.borrow_mut().table_row(true);
                let els = (0..cols).map(|i| {
                    let spans = cells.get(i).cloned().unwrap_or_default();
                    let spans = if bold { spans.into_iter().map(|mut s| { s.style.bold = true; s }).collect() } else { spans };
                    table_cell_shell().child(text(reg, light, spans, Kind::Body)).into_any_element()
                }).collect::<Vec<_>>();
                reg.borrow_mut().table_row(false);
                table_row_shell(light, cols).children(els)
            };
            let mut t = table_shell(light, key);
            if !head.is_empty() { t = t.child(row(head, true).bg(c("raise"))); }
            for r in rows.iter().take(TABLE_ROWS) { t = t.child(row(r, false)); }
            if rows.len() > TABLE_ROWS { t = t.child(div().px_2().py_1().text_color(c("dim")).child(crate::i18n::tf("gpui.timeline.more.rows", &[("n", (rows.len() - TABLE_ROWS).into())]))); }
            t.into_any_element()
        }
    }
}

/// Parsed blocks & user-message segments by entry id, valid while the entry's content hash matches.
/// Bounded LRU (evicts oldest half instead of clear-all) so scrolling through 1,000+ entries never thrashes.
#[derive(Default)]
pub struct ParseCache {
    items: Parsed<Block, (u64, Option<u64>)>,
    user_items: Parsed<UserSeg>,
    tick: u64,
}
pub(crate) const PARSE_KEEP: usize = 512;
fn fingerprint(text: &str, nodes: &[Value], extra: u64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new(); text.hash(&mut h); nodes.len().hash(&mut h); extra.hash(&mut h); h.finish()
}
fn user_fingerprint(text: &str, pills: &[RefChip], allow_relative: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    for k in pills { k.word.hash(&mut h); k.kind.hash(&mut h); k.id.hash(&mut h); k.name.hash(&mut h); k.state.hash(&mut h); k.desc.hash(&mut h); k.path.hash(&mut h); k.shown.hash(&mut h); }
    allow_relative.hash(&mut h);
    h.finish()
}
const PARSE_BYTES: usize = 2 << 20;
fn storage<T>(v: &Vec<T>) -> usize { v.capacity() * size_of::<T>() }
fn span_bytes(s: &Span) -> usize {
    s.text.capacity() + s.style.link.as_ref().map_or(0, |l| l.href.capacity())
}
fn spans(v: &Vec<Span>) -> usize { storage(v) + v.iter().map(span_bytes).sum::<usize>() }
fn parsed_bytes(v: &Vec<Block>) -> usize {
    let cells = |row: &Vec<Vec<Span>>| storage(row) + row.iter().map(spans).sum::<usize>();
    storage(v) + v.iter().map(|block| match block {
        Block::Para(s) | Block::Heading(_, s) | Block::Quote(s) => spans(s),
        Block::List { items, .. } => storage(items) + items.iter().map(|i| spans(&i.spans) + parsed_bytes(&i.sub)).sum::<usize>(),
        Block::Code(s, t, _) => s.capacity() + storage(t),
        Block::Table { head, rows } => cells(head) + storage(rows) + rows.iter().map(cells).sum::<usize>(),
        Block::Rule => 0,
        Block::Flow(v, _) => storage(v) + v.iter().map(|i| match i {
            Inline::Text(s) => spans(s),
            Inline::Img(i) => i.src.capacity() + i.alt.capacity() + i.title.capacity()
                + i.link.as_ref().map_or(0, |l| l.href.capacity())
                + i.dark.as_ref().map_or(0, String::capacity) + i.light.as_ref().map_or(0, String::capacity),
            Inline::Break => 0,
        }).sum::<usize>(),
        Block::Aligned(_, v) => parsed_bytes(v),
        Block::Callout(name, v) => name.as_ref().map_or(0, String::capacity) + parsed_bytes(v),
        Block::Details { summary, blocks, .. } => spans(summary) + parsed_bytes(blocks),
        Block::Anchor(s) => s.capacity(),
    }).sum::<usize>()
}

/// Hashes a JSON value by its whole structure (kinds, lengths, keys, values), for keying a parse of the hub's nodes.
pub(crate) fn hash_json_value(v: &Value, h: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    match v {
        Value::Null => 0u8.hash(h),
        Value::Bool(b) => { 1u8.hash(h); b.hash(h); }
        Value::Number(n) => { 2u8.hash(h); n.to_string().hash(h); }
        Value::String(s) => { 3u8.hash(h); s.hash(h); }
        Value::Array(a) => { 4u8.hash(h); a.len().hash(h); for x in a { hash_json_value(x, h); } }
        Value::Object(m) => { 5u8.hash(h); m.len().hash(h); for (k, x) in m { k.hash(h); hash_json_value(x, h); } }
    }
}
fn doc_key(nodes: &[Value]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    crate::i18n::tag().hash(&mut h);
    nodes.len().hash(&mut h);
    for n in nodes { hash_json_value(n, &mut h); }
    h.finish()
}

// The hub also marks missing names as pills. For unchanged source, only rows
// that had a pill need to revisit the nodes when checking the cached parse.
fn named_links_key(nodes: &[Value]) -> Option<u64> {
    use std::hash::{DefaultHasher, Hasher};
    fn visit(nodes: &[Value], key: &mut Option<DefaultHasher>, depth: usize) {
        if depth > 64 { return; } // beyond the block and inline parsing limits
        for n in nodes {
            if n["pill"].is_string() {
                hash_json_value(n, key.get_or_insert_with(DefaultHasher::new));
            } else if let Some(kids) = n["kids"].as_array() {
                visit(kids, key, depth + 1);
            }
        }
    }
    let mut key = None;
    visit(nodes, &mut key, 0);
    key.map(|h| h.finish())
}

type Parsed<T, K = u64> = std::collections::HashMap<String, (K, u64, Rc<Vec<T>>, usize)>;
fn remember<T, K>(cache: &mut Parsed<T, K>, id: &str, f: K, tick: u64, value: &Rc<Vec<T>>, cost: usize) {
    cache.remove(id);
    let cost = cost + id.len() + 128;
    if cost > PARSE_BYTES { return; }
    let mut total = cost + cache.values().map(|e| e.3).sum::<usize>();
    if cache.len() >= PARSE_KEEP || total > PARSE_BYTES {
        let mut oldest: Vec<_> = cache.values().map(|e| (e.1, e.3)).collect();
        oldest.sort_unstable();
        let mut left = cache.len();
        let mut cut = 0;
        for (time, bytes) in oldest {
            cut = time;
            total -= bytes;
            left -= 1;
            if left <= PARSE_KEEP / 2 && total <= PARSE_BYTES { break; }
        }
        cache.retain(|_, entry| entry.1 > cut);
    }
    cache.insert(id.into(), (f, tick, value.clone(), cost));
}
impl ParseCache {
    // A history page stores a compact string instead of a block array.
    // Hash the source first. Decode on a miss only, even while scrolling.
    pub fn row(&mut self, id: &str, text: &str, row: &Value) -> Option<Rc<Vec<Block>>> {
        if let Some(nodes) = row["blocks"].as_array() {
            return (!nodes.is_empty()).then(|| self.get(id, text, nodes));
        }
        let packed = row["blocks"].as_str()?;
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        (text, packed).hash(&mut hash);
        let f = (hash.finish(), None);
        self.tick = self.tick.wrapping_add(1);
        if let Some((key, tick, blocks, _)) = self.items.get_mut(id) {
            if *key == f { *tick = self.tick; return Some(blocks.clone()); }
        }
        let expanded = super::history::expanded_blocks(row)?;
        let blocks = Rc::new(md::parse(expanded.as_array()?.as_slice()));
        remember(&mut self.items, id, f, self.tick, &blocks, parsed_bytes(&blocks));
        Some(blocks)
    }
    pub fn get(&mut self, id: &str, text: &str, nodes: &[Value]) -> Rc<Vec<Block>> {
        self.get_with(id, text, nodes, 0, |_| {})
    }
    /// A document drawn from the hub's nodes alone (a file preview, a review or release note): parsed again only when the nodes or the
    /// language change, not on every frame that draws it. `id` names the slot it is drawn in; there is no source text to fingerprint, so
    /// the key is the nodes' structure (and the language, which the parse's "more blocks" line is written in).
    pub fn doc(&mut self, id: &str, nodes: &[Value]) -> Rc<Vec<Block>> {
        self.get_with(id, "", nodes, doc_key(nodes), |_| {})
    }
    pub fn get_with(&mut self, id: &str, text: &str, nodes: &[Value], extra: u64, post: impl FnOnce(&mut Vec<Block>)) -> Rc<Vec<Block>> {
        let f = fingerprint(text, nodes, extra);
        self.tick = self.tick.wrapping_add(1);
        let now = self.tick;
        let hit = self.items.get_mut(id).filter(|((key, _), ..)| *key == f);
        // Plain hits need only the existing fingerprint. Documents hash the whole tree already.
        let names = if text.is_empty() || matches!(hit, Some(((_, None), ..))) { None } else { named_links_key(nodes) };
        if let Some(((_, old), t, b, _)) = hit {
            if *old == names { *t = now; return b.clone(); }
        }
        let f = (f, names);
        let mut parsed = md::parse(nodes);
        post(&mut parsed);
        let b = Rc::new(parsed);
        remember(&mut self.items, id, f, now, &b, parsed_bytes(&b));
        b
    }
    pub fn get_user_segments(&mut self, id: &str, text: &str, pills: &[RefChip], allow_relative: bool) -> Rc<Vec<UserSeg>> {
        let f = user_fingerprint(text, pills, allow_relative);
        self.tick = self.tick.wrapping_add(1);
        let now = self.tick;
        if let Some((g, t, segs, _)) = self.user_items.get_mut(id) {
            if *g == f { *t = now; return segs.clone(); }
        }
        let segs = Rc::new(md::user_segments(text, pills, allow_relative));
        let cost = storage(&segs) + segs.iter().map(|seg| match seg {
            UserSeg::Span(v) => span_bytes(v),
            UserSeg::Pill(p) => [&p.word, &p.kind, &p.id, &p.name, &p.state, &p.desc, &p.path, &p.shown]
                .into_iter().map(String::capacity).sum::<usize>(),
        }).sum::<usize>();
        remember(&mut self.user_items, id, f, now, &segs, cost);
        segs
    }
}

/// Where markdown pictures get their cache + hub target.
#[derive(Clone, Copy)]
pub enum Media<'a> {
    Doc(&'a Doc<'a>),
    Chat { imgs: &'a super::images::Images, target: Option<&'a super::attach::Target> },
}

/// An assistant message's blocks.
pub fn blocks(cx: &mut Context<Backplane>, reg: &Reg, light: bool, parsed: &[Block], key: &str) -> Vec<AnyElement> {
    parsed.iter().enumerate().map(|(i, b)| block_el(cx, reg, light, b, &format!("{key}-{i}"), None)).collect()
}
/// A chat/bot/room timeline message's blocks: renders inline `/s/` and `/blob/` images with click-to-lightbox.
pub fn chat_blocks(cx: &mut Context<Backplane>, reg: &Reg, light: bool, parsed: &[Block], key: &str, imgs: &super::images::Images, target: Option<&super::attach::Target>) -> Vec<AnyElement> {
    parsed.iter().enumerate().map(|(i, b)| block_el(cx, reg, light, b, &format!("{key}-{i}"), Some(Media::Chat { imgs, target }))).collect()
}
/// A document's image cache and the hub it loads from.
pub struct Doc<'a> { pub imgs: &'a super::images::Images, pub target: Option<&'a super::attach::Target> }
/// A document's blocks: as `blocks`, with its pictures drawn.
pub fn doc_blocks(cx: &mut Context<Backplane>, reg: &Reg, light: bool, parsed: &[Block], key: &str, doc: &Doc) -> Vec<AnyElement> {
    parsed.iter().enumerate().map(|(i, b)| block_el(cx, reg, light, b, &format!("{key}-{i}"), Some(Media::Doc(doc)))).collect()
}

fn blob_img_route(src: &str) -> Option<String> {
    let s = src.trim().split('#').next().unwrap_or(src);
    let s = s.split('?').next().unwrap_or(s);
    let id = s.strip_prefix("/blob/")?;
    if id.is_empty() || id == "." || id == ".." || id.contains("..") { return None }
    if !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) { return None }
    Some(format!("/blob/{id}"))
}

/// Where a document's picture is fetched from on the hub: `/s/` and `/blob/` directly, a web address through `/webimg`, a file through `/img`.
pub fn doc_img_url(src: &str) -> String {
    let s = src.trim();
    if super::linkroute::share_name(s).is_some() { return s.split(['?', '#']).next().unwrap_or(s).to_string() }
    if let Some(b) = blob_img_route(s) { return b }
    let l = s.to_ascii_lowercase();
    if l.starts_with("https://") || l.starts_with("http://") { format!("/webimg?url={}", super::attach::enc(s)) } else { format!("/img?path={}", super::attach::enc(s)) }
}

/// Hub-served image routes allowed inline in chat/bot/room timelines (`/s/<token>/<name>`, `/blob/<id>`, `/message-image?...`).
pub fn chat_img_url(src: &str) -> Option<String> {
    let s = src.trim();
    if super::linkroute::share_name(s).is_some() { return Some(s.split(['?', '#']).next().unwrap_or(s).to_string()) }
    if let Some(b) = blob_img_route(s) { return Some(b) }
    if s.starts_with("/message-image?") && super::images::safe_url(s) { return Some(s.to_string()) }
    None
}

pub const CHAT_IMG_MAX_W: f32 = 480.;
pub const CHAT_IMG_MAX_H: f32 = 360.;

/// An image has two independent upper bounds on its width. Keep the percentage
/// in the layout tree so it follows the current column, including list indents,
/// even on the first frame or during a resize.
#[derive(Clone, Copy, Debug)]
struct PictureBox {
    pixels: Option<f32>,
    fraction: f32,
    aspect: f32,
}

impl PictureBox {
    fn new(img: &Img, natural: Option<(f32, f32)>, chat: bool) -> Option<Self> {
        // Two declared sides reserve space before the bytes arrive. Once
        // decoded, treat them as limits on the same, intrinsic aspect ratio.
        let (w, h) = match (natural, img.width, img.height) {
            (Some(size), _, _) => size,
            (None, Some(Dim::Px(w)), Some(Dim::Px(h))) |
            (None, Some(Dim::Pct(w)), Some(Dim::Pct(h))) => (w, h),
            _ => return None,
        };
        let aspect = w / h;
        let mut pixels = f32::INFINITY;
        let mut fraction = 1_f32;
        if img.width.is_none() && img.height.is_none() { pixels = w; }
        for (dim, factor) in [(img.width, 1.), (img.height, aspect)] {
            match dim {
                Some(Dim::Px(x)) => pixels = pixels.min(x * factor),
                Some(Dim::Pct(x)) => fraction = fraction.min(x * factor / 100.),
                None => {}
            }
        }
        if chat { pixels = pixels.min(CHAT_IMG_MAX_W).min(CHAT_IMG_MAX_H * aspect); }
        Some(Self { pixels: pixels.is_finite().then_some(pixels.max(1.)), fraction, aspect })
    }

    fn frame(self) -> Div {
        let width = self.pixels.map_or(relative(self.fraction), |w| px(w).into());
        let mut frame = div().relative().w(width).max_w(relative(self.fraction)).flex_none().overflow_hidden();
        frame.style().aspect_ratio = Some(self.aspect);
        frame
    }
}

thread_local! {
    /// A document's `<details>` the person opened or closed, by block key (each toggles its own default).
    static DETAILS: RefCell<std::collections::HashSet<String>> = RefCell::new(Default::default());
    /// Where each anchor (`#usage`) was painted last: the heading a page's `#` link scrolls to.
    pub static ANCHORS: RefCell<std::collections::HashMap<String, Bounds<Pixels>>> = RefCell::new(Default::default());
}

/// A document's picture: drawn when it has arrived (a link around it opens the link, else a click shows it large); while it loads a box of
/// its size, and only once it comes near the screen is it asked for (a long README's pictures load as it is read).
fn doc_img(cx: &mut Context<Backplane>, light: bool, img: &Img, key: &str, doc: &Doc) -> AnyElement {
    if crate::streamer::is_on() { return div().p_2().child(crate::i18n::t("gpui.streamer.cover")).into_any_element() }
    let c = |n: &str| theme::color(light, n);
    let src = img.source(light).to_string();
    let url = doc_img_url(&src);
    let name = if img.alt.is_empty() { src.rsplit('/').next().unwrap_or("").to_string() } else { img.alt.clone() };
    let slot = doc.imgs.peek(&url);
    let ready = match &slot { Some(Slot::Ready(i)) => Some(i.clone()), _ => None };
    let shrunk = ready.as_ref().and_then(|_| doc.imgs.shrunk(&url));
    let natural = shrunk.or_else(|| ready.as_ref().and_then(|i| super::images::dims(&i.bytes))).map(|(w, h)| (w as f32, h as f32));
    let size = PictureBox::new(img, natural, false);
    let id = SharedString::from(format!("dimg-{key}"));
    match (ready, slot) {
        (Some(pic), _) => {
            let frame = size.unwrap_or(PictureBox { pixels: Some(240.), fraction: 1., aspect: 2. }).frame().id(id);
            let (shown, n, link) = (pic.clone(), name.clone(), img.link.clone());
            let src_img = doc.imgs.decoded(&url).map_or(ImageSource::Image(pic), ImageSource::Render);
            // the same menu as a message's pictures; Open, Show in folder and Copy path only for a file named by its full path
            let file = if super::linkroute::whole_path(&src) { src.clone() } else { String::new() };
            let file_name = src.rsplit(if file.is_empty() || file.starts_with(['/', '~']) { &['/'][..] } else { &['/', '\\'][..] }).next().unwrap_or("").split(['?', '#']).next().unwrap_or("").to_string();
            let open = super::images::Shown { img: shown.clone(), name: if file_name.is_empty() { n.clone() } else { file_name }, file, src: doc.target.cloned().map(|t| (t, url.clone())), shrunk, sent: false };
            let open2 = open.clone();
            frame.cursor_pointer()
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| { cx.stop_propagation(); let s = &open2; this.screens.ctx_img = Some(s.img.clone());
                    this.screens.ctx_save = Some(super::images::Save { img: s.img.clone(), name: s.name.clone(), src: s.src.clone(), shrunk: s.shrunk.is_some(), sent: s.sent }); this.ctx_open(e.position, super::ctxmenu::image_items(&s.file), cx); }))
                .on_click(cx.listener(move |this, _, window, cx| { match &link { Some(l) => this.open_link(l, cx), None => this.lightbox_open(open.clone(), window, cx) } cx.notify(); }))
                .child(gpui::img(src_img).id(SharedString::from(format!("dimg-pic-{key}"))).size_full().object_fit(ObjectFit::Contain)
                    .with_fallback(move || div().child(name.clone()).into_any_element())).into_any_element()
        }
        (None, Some(Slot::Failed)) => {
            // GitHub shows the words of a picture that cannot be drawn
            div().max_w_full().min_w_0().px_1().text_size(crate::scale::tpx(12.)).text_color(c("dim")).border_1().border_color(c("line")).child(name).into_any_element()
        }
        (None, slot) => {
            let asked = slot.is_some();
            let (imgs, target, u) = (doc.imgs.clone(), doc.target.cloned(), url.clone());
            // When the aspect is unknown, let the label determine its own height.
            // A fixed 22px placeholder cuts off wrapped alt text on narrow pages.
            // Give the label a definite width. The absolute lazy-load canvas
            // otherwise leaves only the padding when the row measures it.
            let b = size.map_or_else(|| div().relative().w_full().min_w_0().min_h(crate::scale::tpx(22.)), PictureBox::frame)
                .id(id).border_1().border_color(c("line")).text_size(crate::scale::tpx(11.)).text_color(c("faint"))
                .when(size.is_none(), |b| b.px_1().child(name));
            b.when(!asked, |b| b.child(canvas(move |bounds, window, _| {
                // near the screen (a screen's height above or below): ask for it, and draw again so the window keeps polling until it arrives
                let view = window.viewport_size(); let margin = view.height;
                if bounds.bottom() > -margin && bounds.top() < view.height + margin { let _ = imgs.get(target.as_ref(), &u); window.refresh(); }
            }, |_, _, _, _| {}).absolute().size_full())).into_any_element()
        }
    }
}

/// An inline picture in a chat/bot/room timeline (e.g. `/s/<token>/<name>` or `/blob/<id>`): fetches through the authenticated hub client,
/// shows a subtle loading placeholder, opens in the lightbox on click, and falls back to a clickable link on error.
fn chat_img(cx: &mut Context<Backplane>, light: bool, img: &Img, key: &str, imgs: &super::images::Images, target: Option<&super::attach::Target>) -> AnyElement {
    if crate::streamer::is_on() { return div().p_2().child(crate::i18n::t("gpui.streamer.cover")).into_any_element() }
    let c = |n: &str| theme::color(light, n);
    let src = img.source(light).to_string();
    let Some(url) = chat_img_url(&src) else {
        let label = if img.alt.is_empty() { src } else { img.alt.clone() };
        return div().min_w_0().max_w_full().text_color(c("dim")).child(label).into_any_element();
    };
    let name = if img.alt.is_empty() {
        super::linkroute::share_name(&url).unwrap_or_else(|| url.rsplit('/').next().unwrap_or("").to_string())
    } else {
        img.alt.clone()
    };
    let file_name = super::linkroute::share_name(&url).unwrap_or_else(|| {
        let s = url.rsplit('/').next().unwrap_or("").split(['?', '#']).next().unwrap_or("");
        if s.is_empty() { name.clone() } else { s.to_string() }
    });
    let id = SharedString::from(format!("cimg-{key}"));
    match imgs.get_kept(target, &url) {
        Slot::Ready(pic) => {
            let key_in = super::images::shown_key(&url);
            let shrunk = imgs.shrunk(&key_in);
            let natural = shrunk.or_else(|| super::images::dims(&pic.bytes)).map(|(w, h)| (w as f32, h as f32));
            let size = PictureBox::new(img, natural, true).unwrap_or(PictureBox { pixels: Some(240.), fraction: 1., aspect: 1.5 });
            let frame = size.frame().id(id).border_1().border_color(c("line")).cursor_pointer();
            let (shown, link) = (pic.clone(), img.link.clone());
            let src_img = imgs.decoded(&key_in).map_or(ImageSource::Image(pic), ImageSource::Render);
            let open = super::images::Shown { img: shown, name: file_name, file: String::new(), src: target.cloned().map(|t| (t, url.clone())), shrunk, sent: true };
            let open2 = open.clone();
            frame
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let s = &open2;
                    this.screens.ctx_img = Some(s.img.clone());
                    this.screens.ctx_save = Some(super::images::Save { img: s.img.clone(), name: s.name.clone(), src: s.src.clone(), shrunk: s.shrunk.is_some(), sent: s.sent });
                    this.ctx_open(e.position, super::ctxmenu::image_items(""), cx);
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    match &link { Some(l) => this.open_link(l, cx), None => this.lightbox_open(open.clone(), window, cx) }
                    cx.notify();
                }))
                .child(gpui::img(src_img).id(SharedString::from(format!("cimg-pic-{key}"))).size_full().object_fit(ObjectFit::Contain)
                    .with_fallback(move || div().child(name.clone()).into_any_element()))
                .into_any_element()
        }
        Slot::Pending => pending_card(light, &name),
        Slot::Loading => {
            let size = PictureBox::new(img, None, true);
            size.map_or_else(|| div().max_w_full().min_w_0().px_2().py_1(), PictureBox::frame)
                .id(id).border_1().border_color(c("line")).bg(c("raise"))
                .text_size(crate::scale::tpx(12.)).text_color(c("dim"))
                .when(size.is_none(), |b| b.child(crate::i18n::tf("gpui.timeline.loading", &[("name", name.as_str().into())])))
                .into_any_element()
        }
        Slot::Failed => {
            let fallback_link = img.link.clone().unwrap_or_else(|| Link { href: url.clone(), file: false });
            div().id(id).max_w_full().min_w_0().px_2().py_1()
                .text_size(crate::scale::tpx(12.)).cursor_pointer().map(|d| super::kit::plain(light, d)).text_color(c("dim"))
                .child(name)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| { this.open_link(&fallback_link, cx); cx.notify(); }))
                .into_any_element()
        }
    }
}

fn aligned_column(align: Align) -> Div {
    let col = div().w_full().min_w_0().flex_none().flex().flex_col().gap_2();
    match align { Align::Center => col.text_center(), Align::Right => col.text_right(), Align::Left => col }
}

fn picture_row() -> Div {
    div().w_full().min_w_0().flex_none().flex().flex_wrap().items_end().gap_1()
}

/// A paragraph or heading with pictures: its text and pictures in a row that wraps, aligned as asked.
fn flow_el(cx: &mut Context<Backplane>, reg: &Reg, light: bool, parts: &[Inline], level: u8, key: &str, media: Option<Media<'_>>, align: Align) -> AnyElement {
    let mut row = picture_row();
    row = match align { Align::Center => row.justify_center(), Align::Right => row.justify_end(), Align::Left => row };
    let is_doc = matches!(media, Some(Media::Doc(_)));
    if level > 0 { row = row.text_size(crate::scale::tpx(if is_doc { doc_heading_size(level) } else { heading_size(level) })).mt_1(); }
    for (i, p) in parts.iter().enumerate() {
        row = match p {
            Inline::Text(s) => row.child(div().min_w_0().max_w_full().child(text(reg, light, s.clone(), if level > 0 { Kind::Head } else { Kind::Body }))),
            Inline::Img(img) => match media {
                Some(Media::Doc(d)) => row.child(doc_img(cx, light, img, &format!("{key}-{i}"), d)),
                Some(Media::Chat { imgs, target }) => row.child(chat_img(cx, light, img, &format!("{key}-{i}"), imgs, target)),
                None => row.child(crate::ui::flex_label().text_color(theme::color(light, "dim")).child(img.alt.clone())),
            },
            Inline::Break => row.child(div().w_full().h(px(0.))),
        };
    }
    row.into_any_element()
}
fn heading_size(level: u8) -> f32 { match level { 1 => 20., 2 => 17., 3 => 15., _ => 14. } }
/// A document's headings, larger, as GitHub draws them (2em, 1.5em, 1.25em of its text).
fn doc_heading_size(level: u8) -> f32 { match level { 1 => 27., 2 => 21., 3 => 17.5, _ => 15. } }

/// An alert's word (its catalog key) and colour (GitHub's five).
fn alert_of(kind: &str) -> (&'static str, &'static str) {
    match kind { "tip" => ("gpui.md.alert.tip", "ok"), "important" => ("gpui.md.alert.important", "accent"), "warning" => ("gpui.md.alert.warning", "warn"), "caution" => ("gpui.md.alert.caution", "bad"), _ => ("gpui.md.alert.note", "accent") }
}

const MAX_IMAGES: usize = 12;
/// Images a message names: each as its picture when it has arrived, a placeholder while it loads or when it cannot.
/// The number a picture of several carries in its corner (`n`, from 1): the order it was attached in, the agent's "Image n" (agents/inputs.rs).
pub fn number_badge(light: bool, n: usize) -> Div {
    let c = |k: &str| theme::color(light, k);
    div().absolute().top(px(4.)).left(px(4.)).min_w(px(18.)).h(px(18.)).px_1().flex().items_center().justify_center().bg(c("accent")).text_color(c("on-accent")).text_size(crate::scale::tpx(11.)).font_weight(FontWeight::BOLD).child(n.to_string())
}
pub fn images(cx: &mut Context<Backplane>, light: bool, list: &Value, key: &str, target: Option<&super::attach::Target>, imgs: &super::images::Images) -> Option<AnyElement> {
    images_n(cx, light, list, key, target, imgs, false)
}
/// The box a message's picture is drawn in: one picture up to 480 x 360; several (a sent message's, numbered) a wrapping row of thumbnails at
/// most 120 px high, so three pictures are one row and not a window-tall stack. Aspect kept, never larger than the picture.
pub fn thumb_size(w: u32, h: u32, count: usize) -> (f32, f32) { if count >= 2 { super::images::fit(w, h, 480., 120.) } else { super::images::fit(w, h, 480., 360.) } }
/// A picture's name as the person knows it: an attachment's label ("case.png"), not the stored file's name ("fe04384b-case.png"); else the
/// path's last part.
pub fn shown_name(it: &Value) -> String {
    let label = it["label"].as_str().unwrap_or("").rsplit('/').next().unwrap_or("").trim();
    if !label.is_empty() { return label.to_string() }
    it["path"].as_str().unwrap_or("").rsplit('/').next().unwrap_or("").to_string()
}
/// A picture an agent said will come (docs/message-images.md): a calm box where it will be, drawn over by the picture itself once it is written.
fn pending_card(light: bool, name: &str) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    div().w(px(260.)).max_w_full().h(px(96.)).flex().flex_col().items_center().justify_center().gap_1().px_3()
        .border_1().border_dashed().border_color(c("line")).bg(c("raise")).text_size(crate::scale::tpx(12.))
        .child(div().text_color(c("text")).child(crate::i18n::t("image.pending")))
        .child(div().max_w_full().min_w_0().truncate().text_color(c("dim")).child(name.to_string()))
        .into_any_element()
}
/// `numbered`: each picture shows its place (a message's attached pictures, when there are several).
pub fn images_n(cx: &mut Context<Backplane>, light: bool, list: &Value, key: &str, target: Option<&super::attach::Target>, imgs: &super::images::Images, numbered: bool) -> Option<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    let items = list.as_array().filter(|a| !a.is_empty())?;
    let mut row = div().flex().flex_wrap().gap_2();
    for (i, it) in items.iter().take(MAX_IMAGES).enumerate() {
        let url = it["url"].as_str().unwrap_or("");
        let name = shown_name(it);
        let el = match imgs.get_kept(target, url) {
            Slot::Ready(img) => { let shown = img.clone(); let n = name.clone();
                let key_in = super::images::shown_key(url); let shrunk = imgs.shrunk(&key_in);
                let (bw, bh) = match shrunk.or_else(|| super::images::dims(&img.bytes)) { Some((w, h)) => thumb_size(w, h, if numbered { items.len() } else { 1 }), None => (480., 120.) };
                // a box of the picture's own aspect: layout and paint agree, so the picture never spills over the rows below. In a column
                // narrower than the picture (a viewer open beside the thread) the box narrows with it and its height follows, so the picture
                // is drawn whole instead of being cut at the column's edge.
                let (copy, ipath) = (img.clone(), it["path"].as_str().unwrap_or("").to_string());
                let mut frame = div().w(px(bw)).max_w_full().flex_none(); frame.style().aspect_ratio = Some(bw / bh.max(1.0));
                let open = super::images::Shown { img: shown, name: n, file: ipath.clone(), src: target.cloned().map(|t| (t, url.to_string())), shrunk, sent: true };
                let save = super::images::Save { img: copy.clone(), name: open.name.clone(), src: open.src.clone(), shrunk: open.shrunk.is_some(), sent: open.sent };
                frame.overflow_hidden().cursor_pointer().on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| { cx.stop_propagation(); this.screens.ctx_img = Some(copy.clone()); this.screens.ctx_save = Some(save.clone()); this.ctx_open(e.position, super::ctxmenu::image_items(&ipath), cx); }))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| { this.lightbox_open(open.clone(), window, cx); }))
                    .child(gpui::img(imgs.decoded(&key_in).map_or(ImageSource::Image(img), ImageSource::Render)).id(SharedString::from(format!("timg-{key}-{i}"))).size_full().object_fit(ObjectFit::Contain)).into_any_element() }
            Slot::Loading => div().px_2().py_1().border_1().border_color(c("line")).flex().items_center().gap_2().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(super::kit::squinner(light, &format!("tl-img-{key}-{i}"), 12.)).child(crate::i18n::tf("gpui.timeline.loading", &[("name", name.as_str().into())])).into_any_element(),
            Slot::Pending => pending_card(light, &name),
            Slot::Failed => div().px_2().py_1().border_1().border_color(c("line")).text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(crate::i18n::tf("image.missing", &[("name", name.as_str().into())])).into_any_element(),
        };
        row = row.child(crate::ui::with_rect(div().id(SharedString::from(format!("img-{key}-{i}"))), || format!("img:{name}")).relative().max_w_full().child(el).when(numbered, |d| d.child(number_badge(light, i + 1))));
    }
    if items.len() > MAX_IMAGES { row = row.child(div().px_2().py_1().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(crate::i18n::tf("gpui.timeline.more.images", &[("n", (items.len() - MAX_IMAGES).into())]))); }
    Some(row.into_any_element())
}

/// A sent message's attachments (the hub's chips: label, path, image, url): pictures drawn like a reply's images, other files as a chip.
pub fn split_attachments(list: &Value) -> (Vec<Value>, Vec<String>) {
    let mut pics = Vec::new(); let mut files = Vec::new();
    for a in list.as_array().into_iter().flatten() {
        if a["image"].as_bool().unwrap_or(false) && a["url"].as_str().map_or(false, |u| !u.is_empty()) { pics.push(a.clone()); }
        else { let l = a["label"].as_str().filter(|l| !l.is_empty()).or_else(|| a["path"].as_str()).unwrap_or("").rsplit('/').next().unwrap_or("").to_string(); if !l.is_empty() { files.push(l); } }
    }
    (pics, files)
}
/// Non-image attachment entries with their label, path, and whether they are a video file.
pub fn attachment_file_items(list: &Value) -> Vec<(String, String, bool)> {
    let mut files = Vec::new();
    for a in list.as_array().into_iter().flatten() {
        if a["image"].as_bool().unwrap_or(false) && a["url"].as_str().map_or(false, |u| !u.is_empty()) { continue; }
        let path = a["path"].as_str().unwrap_or("").to_string();
        let l = a["label"].as_str().filter(|l| !l.is_empty()).or_else(|| a["path"].as_str()).unwrap_or("").rsplit(['/', '\\']).next().unwrap_or("").to_string();
        if !l.is_empty() {
            let is_vid = super::attach::is_video_ext(&super::attach::ext_of_name(&l));
            files.push((l, path, is_vid));
        }
    }
    files
}
/// The hub lists downloadable files separately from the message's pictures.
pub fn reply_files(entry: &Value) -> Vec<Value> {
    entry["files"].as_array().into_iter().flatten().filter(|f| f["open"] == "download"
        || super::filesui::is_video(f["name"].as_str().unwrap_or("")))
        .map(|f| serde_json::json!({"path":f["path"],"label":f["name"]})).collect()
}
pub fn attachments(cx: &mut Context<Backplane>, light: bool, list: &Value, key: &str, state: &super::media_copy::State, target: Option<&super::attach::Target>, imgs: &super::images::Images) -> Vec<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    let (pics, _) = split_attachments(list);
    let files = attachment_file_items(list);
    let mut out = Vec::new();
    let numbered = pics.len() > 1; // the agent is told them as Image 1, Image 2, ... in this order
    if let Some(p) = images_n(cx, light, &Value::Array(pics), key, target, imgs, numbered) { out.push(p); }
    if !files.is_empty() {
        out.push(div().flex().flex_wrap().gap_1().children(files.into_iter().enumerate().map(|(idx, (f, path, is_vid))| {
            let text = if is_vid { format!("▶ {f}") } else { f.clone() };
            let chip = crate::ui::flex_label().id(SharedString::from(format!("att-file-{key}-{idx}"))).px_2().py_1().border_1().border_color(c("line")).bg(c("panel")).text_size(crate::scale::tpx(11.)).text_color(if is_vid { c("text") } else { c("dim") }).child(text);
            if !path.is_empty() {
                let actions = super::media_copy::actions(cx, light, state, format!("att-{key}-{idx}"), path.clone(), f, false);
                let chip = chip.cursor_pointer().hover(|s| s.border_color(c("accent"))).on_click(cx.listener(move |this, _, _, _| {
                    let _ = this.tx.try_send(crate::hub::Command::Rpc("file.open".into(), crate::screens::settings::Secret(serde_json::json!({"path": path, "thread": "", "how": "open"})), "fileopen"));
                }));
                div().flex().max_w_full().flex_wrap().items_center().gap_1().child(chip).child(actions).into_any_element()
            } else {
                chip.into_any_element()
            }
        })).into_any_element());
    }
    out
}

/// For a list that has drawn its rows, which ask for their pictures after the window looked whether a poll is needed: it starts when this
/// frame is over, not with whatever draws the next one.
pub fn poll_after_frame(this: &Entity<Backplane>, window: &mut Window, cx: &mut App) {
    let needed = |b: &Backplane| !b.screens.img_poll && b.screens.images.wanted();
    if !needed(this.read(cx)) { return }
    let this = this.clone();
    window.defer(cx, move |window, cx| this.update(cx, |b, cx| if needed(b) { b.screens.img_poll = true; poll(window, cx); }));
}

/// Repaint a few times a second while an image is still arriving, then stop (no standing repaint loop).
pub fn poll(window: &mut Window, cx: &mut Context<Backplane>) {
    let mut seen = None; let mut wait = 150;
    cx.spawn_in(window, async move |weak, cx| loop {
        cx.background_executor().timer(std::time::Duration::from_millis(wait)).await;
        // redraw (every part of the window) only when a fetch finished since the last look, not every 150 ms while one is slow;
        // images the cache let go of leave GPUI's memory then too
        let Ok(more) = weak.update_in(cx, |this, window, cx| {
            // Check loading first: if the last worker finishes between the two reads, we must see its new count before stopping.
            let loading = this.screens.images.loading();
            // one still to be written is looked at twice a second, and the window drawn (which asks for it) only when its time has come
            let (waits, due) = this.screens.images.waits();
            let more = loading || waits;
            let done = this.screens.images.done();
            this.screens.images.looked();
            // the only place their textures go: never in a frame (a part GPUI reuses paints its pictures from the last one, and with a texture
            // gone the renderer panics), and every part is drawn again without them
            if this.screens.images.release(window, cx) | this.screens.files.pdf.release_textures(window, cx) | due | (seen != Some(done)) { seen = Some(done); cx.notify(); }
            if !more { this.screens.img_poll = false; } (more, loading)
        }) else { return };
        if !more.0 { return; }
        wait = if more.1 { 150 } else { 500 };
    }).detach();
}

impl Backplane {
    /// Every link and every code block's Copy button as painted in the last frame: ("link:<n>", url, bounds) and
    /// ("copy:<n>", "", bounds), logical pixels, for the check harness (G6).
    pub(crate) fn link_and_copy_rects(&self) -> Vec<(String, String, Bounds<Pixels>)> {
        let r = self.screens.reg.borrow();
        let mut out = Vec::new(); let mut n = 0usize;
        for b in &r.blocks {
            let Some(l) = &b.layout else { continue };
            let lh = l.line_height();
            for (range, link) in &b.links {
                let (Some(a), Some(z)) = (l.position_for_index(range.start), l.position_for_index(range.end)) else { continue };
                // a link that wraps is reported by its first line, to the edge of the text
                let right = if a.y == z.y { z.x } else { l.bounds().right() };
                out.push((format!("link:{n}"), link.href.clone(), Bounds::from_corners(a, point(right, a.y + lh)))); n += 1;
            }
        }
        for (i, bounds) in &r.copies { out.push((format!("copy:{i}"), String::new(), *bounds)); }
        out
    }
    /// Whether a delayed single-click copy should fire after the double-click window passes.
    fn should_delayed_copy(seq_then: u64, seq_now: u64, collapsed: bool) -> bool { seq_then == seq_now && collapsed }
    fn scoped_pos(&self, p: Point<Pixels>, rows_only: bool) -> Option<Pos> { self.screens.reg.borrow().hit_scoped(p, Some(rows_only)) }
    fn notify_sel(&self, rows_only: bool, cx: &mut Context<Self>) {
        if rows_only {
            let bot_kind = self.data["bot"]["kind"].as_str().unwrap_or("");
            if bot_kind == "room" && self.data["bot"]["swarm"].is_object() {
                if !self.screens.parts.notify(Backplane::swarm_part, cx) { cx.notify(); }
            } else if matches!(bot_kind, "room" | "remote") {
                cx.notify();
            } else if !self.screens.parts.notify(Backplane::timeline_part, cx) {
                cx.notify();
            }
        } else if self.project_page.is_some() {
            cx.notify();
        } else if super::viewer::is_open(&self.data["thread"]) {
            if !self.screens.parts.notify(Backplane::viewer_part, cx) { cx.notify(); }
        } else {
            cx.notify();
        }
    }
    pub(crate) fn timeline_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) { self.sel_down(e, true, window, cx); }
    pub(crate) fn doc_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) { self.sel_down(e, false, window, cx); }
    fn sel_down(&mut self, e: &MouseDownEvent, rows_only: bool, window: &mut Window, cx: &mut Context<Self>) {
        { let mut r = self.screens.reg.borrow_mut(); r.click_seq = r.click_seq.wrapping_add(1); }
        let Some(pos) = self.scoped_pos(e.position, rows_only) else { return };
        if e.button == MouseButton::Right {
            // a selection's Copy and Quote first, then a link's own items; with nothing selected, on a message's text: Copy message and Select all
            let link = self.screens.reg.borrow().link_under(pos, e.position).cloned();
            let selected = self.timeline_selected();
            let mut items = super::ctxmenu::selection_items(&selected);
            if selected.is_empty() && rows_only && self.screens.reg.borrow().inside(e.position, true) { items = super::ctxmenu::message_items(&self.message_text_at(pos)); }
            // Settings and Setup text: Copy only (a Quote would go into the message box behind the dialog)
            if self.screens.reg.borrow().blocks.get(pos.block).is_some_and(|b| b.id.starts_with(SET_ID)) { items.retain(|i| i.action != super::ctxmenu::LOCAL_QUOTE); }
            if let Some(l) = link { let dl = self.link_download(pos.block, &l); items.extend(super::ctxmenu::link_items(&l.href, l.file, dl)); }
            if !items.is_empty() { self.ctx_open(e.position, items, cx); }
            return;
        }
        let picked = self.screens.reg.borrow_mut().press(e.position, pos, e.click_count, e.modifiers.shift, rows_only);
        let link = (e.button == MouseButton::Left && e.click_count == 1 && !e.modifiers.shift)
            .then(|| self.screens.reg.borrow().link_under(pos,e.position).cloned()).flatten();
        {
            let mut r = self.screens.reg.borrow_mut();
            let entry = r.blocks.get(pos.block).map(|b| b.id.clone()).unwrap_or_default();
            r.pressed = link.clone().map(|link| (e.position, link, entry));
            r.export = link.map(|link| (e.position, link, drag_owner(&self.data)));
        }
        if picked { self.timeline_selection_made(window, cx); }
        self.notify_sel(rows_only, cx);
    }
    pub(crate) fn timeline_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) { self.sel_hover(e, true, cx); }
    pub(crate) fn doc_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) { self.sel_hover(e, false, cx); }
    fn sel_hover(&mut self, e: &MouseMoveEvent, rows_only: bool, cx: &mut Context<Self>) {
        if self.screens.reg.borrow().dragging { return; }
        let pos = self.scoped_pos(e.position, rows_only);
        // a skill's pill says what it is in a tip under it (its name, its description), so the strip that names a link's target stays away
        let tip = pos.and_then(|p| self.screens.reg.borrow().chip_at(p, e.position).and_then(|(_, rect, paint)| paint.tip.clone().map(|t| (rect, t))));
        let under = if tip.is_some() { String::new() } else { pos.and_then(|p| self.screens.reg.borrow().link_under(p, e.position).map(|l| super::linkroute::target(&l.href))).unwrap_or_default() };
        let changed = { let r = self.screens.reg.borrow(); under != r.hover || tip.as_ref().map(|t| t.0) != r.tip.as_ref().map(|t| t.0) };
        if changed { { let mut r = self.screens.reg.borrow_mut(); r.hover = under; r.tip = tip; } self.notify_sel(rows_only, cx); }
    }
    fn active_drag_list(&self) -> Option<&ListState> {
        let bot_kind = self.data["bot"]["kind"].as_str().unwrap_or("");
        if bot_kind == "room" && self.data["bot"]["swarm"].is_object() {
            Some(&self.screens.swarm_list)
        } else if matches!(bot_kind, "room" | "remote") {
            Some(&self.screens.room_list)
        } else {
            Some(&self.timeline)
        }
    }
    fn drag_scroll_step(&self, p: Point<Pixels>) -> Pixels {
        let Some(list) = self.active_drag_list() else { return px(0.); };
        let vp = list.viewport_bounds();
        drag_scroll_delta(p.y, vp.top(), vp.bottom())
    }
    fn ensure_drag_scroll(&mut self, cx: &mut Context<Self>) {
        {
            let mut r = self.screens.reg.borrow_mut();
            if r.drag_scrolling { return; }
            r.drag_scrolling = true;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(32)).await;
                let keep = this.update(cx, |b, cx| {
                    let (dragging, rows_only, pos) = {
                        let r = b.screens.reg.borrow();
                        (r.dragging, r.drag_surface.unwrap_or(true), r.drag_pos)
                    };
                    if !dragging || !rows_only { b.screens.reg.borrow_mut().drag_scrolling = false; return false; }
                    let Some(p) = pos else { b.screens.reg.borrow_mut().drag_scrolling = false; return false; };
                    let dy = b.drag_scroll_step(p);
                    if dy == px(0.) { b.screens.reg.borrow_mut().drag_scrolling = false; return false; }
                    if let Some(list) = b.active_drag_list() { list.scroll_by(dy); }
                    if let Some(hit) = b.scoped_pos(p, true) { b.screens.reg.borrow_mut().extend_drag(hit); }
                    b.notify_sel(true, cx);
                    true
                }).unwrap_or(false);
                if !keep { break; }
            }
        }).detach();
    }
    pub(crate) fn timeline_drag_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let export = self.screens.reg.borrow_mut().export.take();
        if let Some((origin,link,owner)) = export {
            if e.pressed_button == Some(MouseButton::Left) && owner == drag_owner(&self.data) {
                if (e.position.x-origin.x).abs().max((e.position.y-origin.y).abs()) < px(5.) {
                    self.screens.reg.borrow_mut().export = Some((origin,link,owner));
                    return
                }
                if super::filesui::export_link(self,&link,window,cx) {
                    let mut r = self.screens.reg.borrow_mut();
                    r.dragging = false;
                    r.drag_pos = None;
                    r.hover.clear();
                    cx.notify();
                    return
                }
            }
        }
        let rows_only = {
            let mut r = self.screens.reg.borrow_mut();
            if !r.dragging { return; }
            r.drag_pos = Some(e.position);
            r.drag_surface.unwrap_or(true)
        };
        if let Some(pos) = self.scoped_pos(e.position, rows_only) {
            self.screens.reg.borrow_mut().extend_drag(pos);
        }
        if rows_only {
            let dy = self.drag_scroll_step(e.position);
            if dy != px(0.) {
                if let Some(list) = self.active_drag_list() { list.scroll_by(dy); }
                self.ensure_drag_scroll(cx);
            }
        }
        self.notify_sel(rows_only, cx);
    }
    pub(crate) fn timeline_up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (was, rows_only, pressed) = {
            let mut r = self.screens.reg.borrow_mut();
            r.export = None;
            let pressed = r.pressed.take();
            let was = std::mem::replace(&mut r.dragging, false);
            let rows_only = r.drag_surface.take().unwrap_or(true);
            r.drag_pos = None; r.drag_scrolling = false; r.drag_origin = None;
            (was, rows_only, pressed)
        };
        if !was { return; }
        // a click without a drag on a link opens it: the one that was pressed, though the pointer shook or a reply being written moved it since
        let (collapsed, pos) = { let r = self.screens.reg.borrow(); (r.sel.collapsed(), self.scoped_pos(e.position, rows_only)) };
        let link = pressed.filter(|(at, ..)| collapsed && (e.position.x - at.x).abs().max((e.position.y - at.y).abs()) < px(5.));
        // a pill that opens what it names: its bot, thread, project or room, as the card under the message did
        let opens = pos.filter(|_| collapsed && link.is_none()).and_then(|p| self.screens.reg.borrow().chip_at(p, e.position).and_then(|(_, _, paint)| paint.open.clone()));
        if let Some((kind, id)) = opens {
            { let mut r = self.screens.reg.borrow_mut(); r.hover.clear(); r.tip = None; }
            self.open_ref(&kind, id, window, cx);
            cx.notify();
            return;
        }
        if let Some((_, l, entry)) = link {
            { let mut r = self.screens.reg.borrow_mut(); r.hover.clear(); r.tip = None; }
            // `entry`: the row the link was pressed in, whose `files` decide (the same path may be a link in another row too)
            self.open_link_in(&l, &entry, cx);
        } else if collapsed && e.click_count == 1 {
            let (seq, span) = { let r = self.screens.reg.borrow(); (r.click_seq, pos.and_then(|p| r.copy_span_at(p))) };
            if let Some((text, cid)) = span {
                let w = window.window_handle();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(240)).await;
                    let _ = w.update(cx, |_, window, cx| {
                        let _ = this.update(cx, |this, cx| {
                            let r = this.screens.reg.borrow();
                            if Self::should_delayed_copy(seq, r.click_seq, r.sel.collapsed()) {
                                drop(r);
                                super::copyable::copy(&cid, &text, window, cx);
                            }
                        });
                    });
                }).detach();
            }
        }
        self.timeline_selection_made(window, cx);
        self.notify_sel(rows_only, cx);
    }
    /// Select all (the right-click menu): the thread's rows, on screen or not, and the asks' cards under them.
    fn select_all_rows(&mut self) -> bool { self.screens.reg.borrow_mut().select_rows(self.active_rows(), |i| self.row_shown(i)) }
    pub(crate) fn timeline_select_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.select_all_rows() { self.timeline_selection_made(window, cx); }
        self.notify_sel(true, cx);
    }
    /// Ctrl+A (Cmd+A on a Mac) with the keyboard in no field, terminal or web page, as a browser selects its page: the surface of the last
    /// selection (the open document's page when it was made there), else the thread's rows. `window`: None from the message box, which keeps
    /// the keyboard (its Copy copies this, `ComposerEvent::CopyTimeline`).
    pub(crate) fn select_all_key(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let surface = self.screens.reg.borrow().sel_surface().unwrap_or(true);
        let page = if surface { None } else { self.screens.reg.borrow().span(false) };
        let rows_only = page.is_none();
        match page { Some(s) => self.screens.reg.borrow_mut().select(s), None => if !self.select_all_rows() { return } }
        match window { Some(w) => self.timeline_selection_made(w, cx), None => {
            #[cfg(target_os = "linux")]
            { let t = self.timeline_selected(); if !t.is_empty() { cx.write_to_primary(ClipboardItem::new_string(t)); } }
        } }
        self.notify_sel(rows_only, cx);
    }
    /// Esc with nothing above it to shut: the selection in the thread or the document goes (false when there was none).
    pub(crate) fn selection_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let surface = self.screens.reg.borrow().sel_surface();
        if !self.screens.reg.borrow_mut().deselect() { return false }
        self.notify_sel(surface.unwrap_or(true), cx); true
    }
    /// The whole text of the message (or tool row, or ask) a block belongs to, as its Copy button gives it: the row's text from the hub, else the
    /// message's drawn blocks.
    fn message_text_at(&self, pos: Pos) -> String {
        let r = self.screens.reg.borrow();
        let Some(id) = r.blocks.get(pos.block).map(|b| b.id.clone()) else { return String::new() };
        let from_hub = if let Some(ask) = id.strip_prefix(super::timeline::ASK_ID) { super::asks::copy_text(&self.data["thread"]["asks"], ask) }
            else { self.active_rows().iter().find(|e| e["id"].as_str() == Some(id.as_str())).map(|e| crate::string(e, "text")).unwrap_or_default() };
        if !from_hub.is_empty() { return from_hub }
        r.blocks.iter().filter(|b| b.id == id).map(|b| b.more.whole.clone().unwrap_or_else(|| b.text.clone())).collect::<Vec<_>>().join("\n")
    }
    /// A selection was made in the timeline (a drag, a double or a triple click): it is the PRIMARY selection on Linux (middle-click paste in
    /// other programs), and the copy chord (Ctrl+C, Cmd+C on a Mac) copies it from now on, wherever the keyboard was (`copy_claim`).
    fn timeline_selection_made(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.timeline_selected();
        if s.is_empty() { return }
        #[cfg(target_os = "linux")]
        cx.write_to_primary(ClipboardItem::new_string(s));
        match copy_claim(self.input.focus_handle(cx).is_focused(window), self.screens.root_focus.is_focused(window)) {
            Claim::ComposerDrops => self.input.update(cx, |c, cx| c.drop_selection(cx)),
            Claim::Root => window.focus(&self.screens.root_focus),
            Claim::Stay => {}
        }
    }
    /// What a reference's pill opens: a bot's conversation, a room, a project's page, or a thread (`id` is the hub-qualified id of the hub's `refs`).
    pub(crate) fn open_ref(&mut self, kind: &str, id: String, window: &mut Window, cx: &mut Context<Self>) {
        match kind {
            "bot" => self.go("bot", id, cx),
            "room" => self.go("room", id, cx),
            "link" => { self.note.clear(); self.go("link-open", id, cx); }
            "project" => { self.open_project(id.rsplit('|').next().unwrap_or(&id).to_string(), cx); }
            _ => { self.select(id, window, cx); }
        }
    }
    /// Open a link of the timeline or a document: a file in the viewer, a web address in the browser, a document's `#anchor` scrolled to.
    pub(crate) fn open_link(&mut self, l: &Link, cx: &mut Context<Self>) { self.open_link_in(l, "", cx) }
    /// A link an agent opened (the hub's `link.open`): only what the hub sends there, a web or mail address or a Backplane link, never a path.
    pub(crate) fn agent_link(&mut self, url: &str, cx: &mut Context<Self>) {
        if !super::linkroute::agent_may(url) { return }
        self.open_link(&Link { href: url.trim().to_string(), file: false }, cx);
        cx.notify();
    }
    /// `entry`: the thread row the link was pressed in ("" when unknown: the first row drawn with that link).
    pub(crate) fn open_link_in(&mut self, l: &Link, entry: &str, cx: &mut Context<Self>) {
        if let Some(id) = l.href.strip_prefix('#') { self.jump_to_anchor(id); cx.notify(); return; }
        // the quote message's Buy now is the Order card's: it goes through the card's notes step, never straight to checkout
        if super::order::is_card_pay(&self.data["thread"]["order"], &l.href) { super::order::pay(self, &l.href.clone(), cx); return; }
        match super::linkroute::route(&l.href, l.file) {
            super::linkroute::Route::File(p) => { self.note.clear();
                // on another computer's hub a file the hub lists as a download comes down to this one (docs/file-links.md)
                let files = if entry.is_empty() { self.link_files(l) } else { self.row_files(entry) };
                match super::linkroute::file_go(&p, &files, self.screens.elsewhere.is_some(), &self.thread_raw_id()) {
                    super::linkroute::FileGo::Download { url, name } => self.download(url, name, super::dlbar::From::Other, cx),
                    super::linkroute::FileGo::Open(p) => self.link_file(&p, false, cx),
                } }
            super::linkroute::Route::Share(u) => { self.note.clear(); let name = super::linkroute::share_name(&u).unwrap_or_default(); self.download(u, name, super::dlbar::From::Other, cx) }
            super::linkroute::Route::Web(u) => cx.open_url(&u),
            super::linkroute::Route::Settings(page) => {
                self.note.clear();
                if page == "accounts" { self.open_accounts(cx); } else { self.go("link-open", format!("backplane://settings/{page}"), cx); }
            }
            super::linkroute::Route::Hub(u) => { self.note.clear(); self.go("link-open", u, cx); }
            super::linkroute::Route::Note(n) => self.note = n.to_string(),
            super::linkroute::Route::Design(w) => super::xprobe::clicked(self, &w),
            // an agent's plan review: the board page, then (screens/mgmt.rs `host`) that board with its Plan panel open
            super::linkroute::Route::Plan(rel) => { self.note.clear(); self.screens.mgmt.plan_next = Some((rel, std::time::Instant::now(), false)); let _ = self.tx.try_send(super::viewer::view_kind("board")); cx.notify(); }
        }
    }
    /// The thread on show, by its raw id (`<link>~<id>` for one of another machine).
    pub(crate) fn thread_raw_id(&self) -> String { let t = self.data["thread"]["id"].as_str().unwrap_or(""); t.rsplit_once('|').map_or(t, |(_, i)| i).to_string() }
    /// The files the hub lists for the message a link of the timeline is in (its row's `files`); none for a link outside the thread's rows.
    fn link_files(&self, l: &Link) -> Value {
        let r = self.screens.reg.borrow();
        let id = r.blocks.iter().find(|b| b.links.iter().any(|(_, x)| x == l)).map(|b| b.id.clone()).unwrap_or_default();
        drop(r);
        self.row_files(&id)
    }
    pub(crate) fn active_rows(&self) -> &[Value] {
        if self.data["bot"]["kind"] == "room" && self.data["bot"]["swarm"].is_object() {
            self.data["bot"]["swarm"]["posts"].as_array().map_or(&[], |r| r.as_slice())
        } else if matches!(self.data["bot"]["kind"].as_str(), Some("room" | "remote")) {
            self.data["bot"]["posts"].as_array().map_or(&[], |r| r.as_slice())
        } else {
            self.data["thread"]["entries"].as_array().map_or(&[], |r| r.as_slice())
        }
    }
    fn row_files(&self, entry: &str) -> Value {
        if entry.is_empty() { return Value::Null }
        let is_swarm = self.data["bot"]["kind"] == "room" && self.data["bot"]["swarm"].is_object();
        self.active_rows().iter().find(|e| e["id"].as_str() == Some(entry)).map_or(Value::Null, |e| {
            if is_swarm { e["linkFiles"].clone() } else { e["files"].clone() }
        })
    }
    /// The Download a link's menu offers (a share always; a file on another computer's hub), as (hub address, name).
    fn link_download(&self, block: usize, l: &Link) -> Option<(String, String)> {
        if let Some(n) = super::linkroute::share_name(&l.href) { return Some((l.href.trim().to_string(), n)) }
        if !matches!(super::linkroute::route(&l.href, l.file), super::linkroute::Route::File(_)) { return None }
        let id = self.screens.reg.borrow().blocks.get(block).map(|b| b.id.clone()).unwrap_or_default();
        super::linkroute::menu_download(&l.href, &self.row_files(&id), self.screens.elsewhere.is_some(), &self.thread_raw_id())
    }
    /// Scroll the document on screen (the project's README, or a note in the file viewer) so the anchor `id` is at its top.
    fn jump_to_anchor(&mut self, id: &str) {
        // a project's page: its list goes to the README block the anchor is in, drawn or not
        if !self.screens.home_list_key.is_empty() {
            if let Some(&i) = self.screens.home_anchors.get(id) { self.screens.home_list.scroll_to(gpui::ListOffset { item_ix: crate::screens::projects::items(0) - 1 + i, offset_in_item: px(0.) }); return }
        }
        let Some(at) = ANCHORS.with(|a| a.borrow().get(id).copied()) else { return };
        for h in [&self.screens.home_scroll, &self.screens.files.preview_scroll] {
            let view = h.bounds();
            if view.size.height <= px(0.) || at.left() < view.left() || at.left() > view.right() { continue }
            let off = h.offset();
            let y = (off.y - (at.top() - view.top()) + px(8.)).min(px(0.)).max(-h.max_offset().height);
            h.set_offset(point(off.x, y));
            return;
        }
    }
    /// Ctrl-C with the composer's selection empty: copy what is selected in the timeline.
    pub(crate) fn timeline_copy(&mut self, cx: &mut Context<Self>) {
        let s = self.timeline_selected();
        if !s.is_empty() { cx.write_to_clipboard(ClipboardItem::new_string(s)); }
    }
    fn timeline_selected(&self) -> String { self.screens.reg.borrow().selected(self.active_rows(), |i| self.row_shown(i)) }
    fn active_composer(&mut self) -> Entity<super::composer::Composer> {
        let bot_kind = self.data["bot"]["kind"].as_str().unwrap_or("");
        let field_input = if self.project_page.is_none() {
            match bot_kind {
                "room" => self.screens.fields.get("rpost").map(|s| s.input.clone()),
                "remote" => self.screens.fields.get("rtext").map(|s| s.input.clone()),
                _ => None,
            }
        } else {
            None
        };
        match field_input {
            Some(input) => input,
            None => {
                self.want_focus = true;
                self.input.clone()
            }
        }
    }
    /// Insert the selected text as a Markdown blockquote into the active composer and focus it.
    pub(crate) fn quote_into_composer(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.active_composer();
        target.update(cx, |c, cx| c.insert_quote(text, cx));
        target.focus_handle(cx).focus(window);
        cx.notify();
    }
    /// Insert structured context (e.g. BOM component info) into the active composer and focus it so the user can ask a question.
    pub(crate) fn insert_context_into_composer(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.active_composer();
        target.update(cx, |c, cx| c.insert_context(text, cx));
        target.focus_handle(cx).focus(window);
        cx.notify();
    }
}

/// Auto-scroll step in pixels when dragging above (`y < top`) or below (`y > bottom`) a list viewport.
pub fn drag_scroll_delta(y: Pixels, top: Pixels, bottom: Pixels) -> Pixels {
    if bottom <= top { return px(0.); }
    if y < top { -((top - y).min(px(160.)) * 0.35 + px(6.)) }
    else if y > bottom { (y - bottom).min(px(160.)) * 0.35 + px(6.) }
    else { px(0.) }
}

/// What a selection made in the timeline does with the keyboard, so that the copy chord copies it (the chord goes where the keyboard is).
#[derive(Debug, PartialEq)]
pub enum Claim {
    /// The composer keeps the keyboard (the person goes on typing) and drops its own selection: its Copy, with nothing of its own selected,
    /// copies the timeline's (`ComposerEvent::CopyTimeline`). One selection in the window, the newest, as a web page has.
    ComposerDrops,
    /// Anywhere else (a terminal, a viewer, a search box, a copy button, nothing at all) the window's own handle takes it: its Copy is the timeline's.
    Root,
    /// The window's handle has it already.
    Stay,
}
pub fn copy_claim(composer_focused: bool, root_focused: bool) -> Claim {
    if composer_focused { Claim::ComposerDrops } else if root_focused { Claim::Stay } else { Claim::Root }
}

/// Self-contained GPUI view for the `@working:` breathing square + "Working..." dots.
/// Asks for a frame at each step (`part::pulse_wait`) by notifying only itself. GPUI redraws a notified view's ancestors too, so a step draws the
/// timeline's visible rows again; the sidebar and the other parts are reused.
pub struct WorkingPulse {
    pub started: std::time::Instant,
    pub light: bool,
    /// what the hub says the agent does, when it is more than working ("Compacting")
    pub word: String,
    ticking: bool,
}
impl WorkingPulse {
    pub fn new(started: std::time::Instant, light: bool) -> Self {
        Self { started, light, word: "Working".into(), ticking: false } // i18n-ok: drawn through trs
    }
    /// The word a row asks for: its own text, "Working" when it has none.
    pub fn word_of(text: &str) -> &str { if text.trim().is_empty() { "Working" } else { text } } // i18n-ok: drawn through trs
}
impl Render for WorkingPulse {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        prof!("ui.timeline.view");
        let (t, still) = (self.started.elapsed(), crate::plat::reduce_motion());
        let (d, dots) = crate::part::pulse(t, still);
        if !self.ticking {
            self.ticking = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(crate::part::pulse_wait(t, still)).await;
                let _ = this.update(cx, |this, cx| {
                    this.ticking = false;
                    cx.notify();
                });
            }).detach();
        }
        let c = |name: &str| theme::color(self.light, name);
        let square = div().size(px(12.)).flex_shrink_0().flex().items_center().justify_center()
            .child(div().size(px(5. + 7. * d)).opacity(0.45 + 0.55 * d).bg(c("accent")));
        div().flex().items_center().gap_2().text_color(c("dim")).child(square)
            // the dots count up and start over: "Working." "Working.." "Working..." (a fixed width so the line does not jitter)
            .child(div().min_w(px(86.)).child(format!("{}{}", crate::i18n::trs(&self.word), ".".repeat(dots))))
    }
}

/// How far ahead of the reader rows are measured and history is asked for: about two screens, the web's runway.
pub const RUNWAY: f32 = 1600.;
/// ListState overdraw buffer (px above/below the viewport): tight enough that thread open doesn't synchronously lay out 3-4 screens of heavy rows,
/// while still giving smooth wheel scrolling and matching the top-of-list history prefetch threshold.
pub const LIST_OVERDRAW: f32 = 640.;

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn link_drags_cannot_cross_hubs_or_worktrees_with_matching_thread_ids() {
        let owner = |id: &str, root: &str| drag_owner(&serde_json::json!({"thread":{"id":id,"dragRoot":root}}));
        assert_ne!(owner("one|t", "/project"), owner("two|t", "/project"));
        assert_ne!(owner("one|t", "/project"), owner("one|t", "/worktree"));
    }


    /// Every breath shows the same poses, the smallest and the whole square among them, and no two steps in a row look the same.
    #[test] fn the_working_square_changes_at_every_step() {
        use crate::part::{pulse, pulse_wait, PULSE};
        let at = |ms: u64, still| pulse(std::time::Duration::from_millis(ms), still);
        let step = PULSE.as_millis() as u64;
        let breath: Vec<f32> = (0..6).map(|i| at(i * step, false).0).collect();
        assert!(breath[0] < 0.01 && breath[3] > 0.99, "{breath:?}");
        for i in 0..18 {
            assert!((at(i * step, false).0 - at((i + 1) * step, false).0).abs() > 0.15, "step {i} looks still: {breath:?}");
            assert_eq!(at(i * step, false), at(i * step + step - 1, false), "nothing changes between two steps");
            assert_eq!(at(i * step, true).0, 1.0, "less motion: the square is whole");
        }
        assert_eq!([0, 599, 600, 1200, 1799, 1800].map(|ms| at(ms, true).1), [1, 1, 2, 3, 3, 1]);
        let wait = |ms, still| pulse_wait(std::time::Duration::from_millis(ms), still).as_millis();
        assert_eq!([wait(0, false), wait(250, false), wait(250, true)], [200, 150, 350]);
        // however late a slow machine draws, half a step goes by before the next draw, and that one is on a step
        for late in 0..400 {
            let w = wait(late, false);
            assert!((100..300).contains(&w) && (late as u128 + w) % 200 == 0, "{late}: {w}");
        }
    }

    /// Frames asked for in 2 s by the row in a window (one that draws nowhere), each in a program of its own: 10, or 3 to 4 with less motion.
    #[cfg(target_os = "linux")]
    #[test] fn the_working_row_asks_for_five_frames_a_second() {
        for (less, most) in [("0", 11), ("1", 4)] {
            let home = crate::tmp::dir(&format!("pulse-{less}"));
            let o = crate::screens::size_matrix::child("screens::timeline::tests::pulse_in_a_window", &home).env("BACKPLANE_REDUCE_MOTION", less).output().unwrap();
            let said = String::from_utf8_lossy(&o.stderr);
            assert!(o.status.success(), "{said}");
            let n: usize = said.lines().find_map(|l| l.strip_prefix("PULSES ")).expect("a count").parse().unwrap();
            assert!((2..=most).contains(&n), "less motion {less}: {n} frames asked for in 2 s, at most {most} wanted");
        }
    }
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "opens a window: the_working_row_asks_for_five_frames_a_second runs it in a home of its own"]
    fn pulse_in_a_window() {
        gpui::enable_headless_windows();
        Application::headless().run(|cx| {
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(400.), px(100.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, |_, cx| cx.new(|_| WorkingPulse::new(std::time::Instant::now(), false))).unwrap();
            cx.spawn(async move |cx| {
                let n = std::rc::Rc::new(std::cell::Cell::new(0));
                let c = n.clone();
                window.update(cx, |_, _, cx| cx.observe_self(move |_, _| c.set(c.get() + 1)).detach()).unwrap();
                let (any, from): (AnyWindowHandle, _) = (window.into(), std::time::Instant::now());
                while from.elapsed() < std::time::Duration::from_millis(2000) {
                    any.update(cx, |_, w, cx| w.draw(cx).clear()).unwrap();
                    cx.background_executor().timer(std::time::Duration::from_millis(5)).await;
                }
                eprintln!("PULSES {}", n.get());
                let _ = cx.update(|cx| cx.quit());
            }).detach();
        });
    }

    /// The Working row says the hub's word in the window's language; an older hub's row, or an empty one, says "Working".
    #[test] fn the_working_row_says_the_hubs_word_in_each_language() {
        for t in ["", " ", "Working"] { assert_eq!(WorkingPulse::word_of(t), "Working"); }
        let word = WorkingPulse::word_of("Compacting");
        for (lang, says) in [("en", "Compacting"), ("ja", "圧縮中"), ("es", "Compactando")] { crate::i18n::with_lang(lang, || assert_eq!(crate::i18n::trs(word), says)); }
    }

    #[test] fn a_selection_in_the_timeline_is_what_the_copy_chord_copies_wherever_the_keyboard_was() {
        // the composer's own Ctrl+C would copy its older selection (a draft copied before): it is dropped, the keyboard stays to type on
        assert_eq!(copy_claim(true, false), Claim::ComposerDrops);
        // a terminal (Ctrl+C is its ^C), a search box, a copy button or no focus at all (no keys reach the window): the window's handle takes it
        assert_eq!(copy_claim(false, false), Claim::Root);
        assert_eq!(copy_claim(false, true), Claim::Stay);
    }

    fn node(tag: &str, mut el: impl Styled, children: Vec<TestLayoutNode>) -> TestLayoutNode {
        let mut style = gpui::Style::default();
        style.refine(el.style());
        TestLayoutNode::Container { tag: Some(tag.into()), style, children }
    }

    #[test]
    fn markdown_image_flow_reserves_its_painted_height() {
        // The file viewer sizes its scroll area inside the editor's flex column.
        // A standalone scroll root misses the intrinsic sizing pass from that column.
        for width in [1320., 220., 360., 860., 1080., 1600.] {
            let frame = PictureBox::new(&Img::default(), Some((1600., 450.)), false).unwrap().frame();
            let mut pic = div().size_full();
            pic.style().aspect_ratio = Some(1600. / 450.);
            let row = node("row", picture_row().justify_center(), vec![
                node("frame", frame, vec![node("pic", pic, vec![])])
            ]);
            let col = node("align", aligned_column(Align::Center), vec![row]);
            let text = TestLayoutNode::Leaf {
                tag: Some("text".into()), style: gpui::Style::default(),
                measure: Box::new(|known, avail| {
                    let width = known.width.or(match avail.width { AvailableSpace::Definite(w) => Some(w), _ => None });
                    let used = width.map(f32::from).unwrap_or(2200.).clamp(1., 2200.);
                    size(px(used), px(22. * (2200. / used).ceil()))
                }),
            };
            let doc = node("doc", super::super::filesui::markdown_column(), vec![
                text, col, node("after", div().h(px(880.)), vec![]),
            ]);
            let page = node("page", super::super::filesui::markdown_page(), vec![doc]);
            let scroll = node("scroll", div().id("fm-md").size_full().overflow_y_scroll(), vec![page]);
            let body = node("body", div().flex_1().min_h_0().flex().flex_col().overflow_hidden(), vec![scroll]);
            let editor = node("editor", div().size_full().flex().flex_col().min_h_0(), vec![body]);
            let root = node("root", div().size_full().flex().flex_col(), vec![
                node("preview", div().flex_1().min_h_0(), vec![editor])
            ]);
            let (_, layout) = compute_test_layout(root, size(px(width).into(), px(250.).into()), px(16.));
            let pic = layout["pic"].bounds;
            let text = layout["text"].bounds;
            let content = width.min(860.) - 32.;
            let painted_bottom = text.top() + px(22. * (2200. / content).ceil());
            assert!(pic.top() >= painted_bottom + px(11.), "{width}: {layout:?}");
            assert!(pic.size.width == px(content), "{width}: {layout:?}");
            assert!(layout["after"].bounds.top() >= pic.bottom() + px(11.), "{width}: {layout:?}");
            assert!((f32::from(pic.size.height) - content * 450. / 1600.).abs() < 1., "{width}: {layout:?}");
        }
    }
    fn picture_size(img: &Img, natural: Option<(f32, f32)>, avail: f32, chat: bool) -> Option<(f32, f32)> {
        let picture = PictureBox::new(img, natural, chat)?;
        let child = node("picture", picture.frame(), vec![]);
        let parent = node("row", picture_row().w(px(avail)), vec![child]);
        let (_, map) = compute_test_layout(parent, size(px(avail).into(), AvailableSpace::MinContent), px(16.));
        let b = map["picture"].bounds.size;
        Some((b.width.into(), b.height.into()))
    }
    #[test] fn inline_chat_images_allow_share_and_blob_routes_and_fit_within_bounds() {
        let tok = "0123456789abcdef0123456789abcdef0123456789abcdef";
        let share = format!("/s/{tok}/render.png");
        assert_eq!(chat_img_url(&format!("{share}?inline=1#top")).as_deref(), Some(share.as_str()));
        assert_eq!(chat_img_url("/blob/img-1.png").as_deref(), Some("/blob/img-1.png"));
        assert_eq!(chat_img_url("/message-image?entry=e1&path=%2Fa.png").as_deref(), Some("/message-image?entry=e1&path=%2Fa.png"));
        for bad in ["https://evil.example/a.png", "/etc/passwd", "/blob/../secret", "/s/short/a.png", "javascript:alert(1)"] {
            assert_eq!(chat_img_url(bad), None, "{bad}");
        }
        let img = |w: Option<Dim>, h: Option<Dim>| Img { width: w, height: h, ..Default::default() };
        let chat_img_size = |img: &Img, natural| picture_size(img, natural, 800., true).unwrap();
        assert_eq!(chat_img_size(&img(None, None), Some((1920., 1080.))), (480., 270.));
        assert_eq!(chat_img_size(&img(None, None), Some((400., 800.))), (180., 360.));
        assert_eq!(chat_img_size(&img(None, None), Some((120., 80.))), (120., 80.));
        assert_eq!(picture_size(&img(None, None), Some((1920., 1080.)), 256., true), Some((256., 144.)));
    }
    #[test] fn reply_file_actions_include_media_and_downloads_without_duplicating_image_previews() {
        let entry = serde_json::json!({"files":[
            {"path":"/video.mp4","name":"video.mp4","open":"view"},
            {"path":"/track.wav","name":"track.wav","open":"download"},
            {"path":"/file.zip","name":"file.zip","open":"download"},
            {"path":"/img.jpg","name":"img.jpg","open":"view"}
        ]});
        let files = attachment_file_items(&Value::Array(reply_files(&entry)));
        assert_eq!(files.len(), 3);
        assert_eq!(files[0], ("video.mp4".into(),"/video.mp4".into(),true));
    }
    fn info(id: &str, idx: usize, text: &str) -> Info { Info { text: text.into(), entry: id[1..].parse().unwrap_or(0), id: id.into(), idx, links: vec![], copy_spans: vec![], layout: None, more: More::default() } }
    fn frame(r: &mut Registry, blocks: &[(&str, usize, &str)]) { r.begin(); for (id, idx, t) in blocks { r.blocks.push(info(id, *idx, t)); } r.resolve(); }
    #[test] fn a_selection_follows_its_text_when_blocks_are_added_above() {
        let mut r = Registry::default();
        frame(&mut r, &[("e2", 0, "second"), ("e3", 0, "third message")]);
        r.select(Selection { anchor: Pos { block: 0, off: 2 }, head: Pos { block: 1, off: 5 } }); r.resolve();
        assert_eq!(select::extract(&r.texts(), &r.sel), "cond\n\nthird");
        // older history loads above: every ordinal shifts by two
        frame(&mut r, &[("e0", 0, "old one"), ("e1", 0, "old two"), ("e2", 0, "second"), ("e3", 0, "third message")]);
        assert_eq!(select::extract(&r.texts(), &r.sel), "cond\n\nthird", "same text after the shift");
        assert_eq!((r.sel.anchor.block, r.sel.head.block), (2, 3));
    }
    #[test] fn a_selection_and_a_drag_go_on_when_the_message_takes_the_row_of_its_paragraphs() {
        let mut r = Registry::default();
        r.push_block(info("@paras:t:1", 0, "One line.")); r.push_block(info("@paras:t:1", 1, "Two."));
        r.select(Selection { anchor: Pos { block: 0, off: 4 }, head: Pos { block: 1, off: 3 } });
        r.rename("@paras:t:1", "m1");
        r.begin(); // the next frame draws the whole message
        for (i, t) in ["One line.", "Two.", "Three."].iter().enumerate() { r.push_block(info("m1", i, t)); }
        r.resolve();
        assert_eq!(r.sel, Selection { anchor: Pos { block: 0, off: 4 }, head: Pos { block: 1, off: 3 } });
        r.extend(Pos { block: 2, off: 5 });
        assert_eq!(r.sel, Selection { anchor: Pos { block: 0, off: 4 }, head: Pos { block: 2, off: 5 } });
    }
    #[test] fn copying_a_selection_scrolled_off_reads_the_rows_not_drawn() {
        let thread: Vec<Value> = ["one", "two", "three"].iter().enumerate().map(|(i, t)| serde_json::json!({"id": format!("e{}", i + 1), "text": t})).collect();
        let mut r = Registry::default(); frame(&mut r, &[("e1", 0, "one"), ("e3", 0, "three")]);
        r.select(Selection { anchor: Pos { block: 0, off: 1 }, head: Pos { block: 1, off: 2 } });
        r.begin(); r.blocks.push(info("e3", 0, "three")); r.resolve_by(|id| ["e1", "e2", "e3"].iter().position(|x| *x == id));
        assert_eq!(r.selected(&thread, |i| vec![Text::new(thread[i]["text"].as_str().unwrap(), 0)]), "ne\n\ntwo\n\nth", "from the letter pressed, though its row is not drawn");
    }

    fn json_hash(v: &Value) -> u64 { use std::hash::Hasher; let mut h = std::collections::hash_map::DefaultHasher::new(); hash_json_value(v, &mut h); h.finish() }
    #[test] fn hash_json_value_is_structural() {
        let v = |s: &str| -> Value { serde_json::from_str(s).unwrap() };
        assert_eq!(json_hash(&v(r#"{"tag":"p","kids":[{"text":"hi"}]}"#)), json_hash(&v(r#"{"tag":"p","kids":[{"text":"hi"}]}"#)));
        // a value, a key, the order in an array, the kind and the nesting each count
        assert_ne!(json_hash(&v(r#"{"text":"hi"}"#)), json_hash(&v(r#"{"text":"ho"}"#)));
        assert_ne!(json_hash(&v(r#"{"text":"hi"}"#)), json_hash(&v(r#"{"alt":"hi"}"#)));
        assert_ne!(json_hash(&v(r#"{"a":1,"b":2}"#)), json_hash(&v(r#"{"a":2,"b":1}"#)));
        assert_ne!(json_hash(&v(r#"["a","b"]"#)), json_hash(&v(r#"["b","a"]"#)));
        assert_ne!(json_hash(&v(r#"["ab"]"#)), json_hash(&v(r#"["a","b"]"#)));
        assert_ne!(json_hash(&v(r#"[["a"],"b"]"#)), json_hash(&v(r#"[["a","b"]]"#)));
        assert_ne!(json_hash(&v(r#"{"a":"b"}"#)), json_hash(&v(r#"["a","b"]"#)));
        assert_ne!(json_hash(&v("1")), json_hash(&v(r#""1""#)));
        assert_ne!(json_hash(&v("null")), json_hash(&v("false")));
        assert_ne!(json_hash(&v("true")), json_hash(&v("false")));
    }
    #[test] fn named_links_reparse_on_rename_state_or_destination_only() {
        let mut cache = ParseCache::default();
        let mut parses = 0;
        let mut draw = |name: &str, state: &str, target: &str| {
            let nodes = [serde_json::json!({"tag":"p","kids":[{"tag":"strong","kids":[
                {"tag":"a","pill":"thread","state":state,"ref":target,"kids":[{"text":name}]}
            ]}]})];
            cache.get_with("reply", "t1798640000-1", &nodes, 0, |_| parses += 1);
            parses
        };
        let here = "backplane://thread/t1798640000-1";
        assert_eq!(draw("Unknown thread", "missing", here), 1);
        assert_eq!(draw("Unknown thread", "ok", here), 2);
        assert_eq!(draw("Board", "ok", here), 3);
        assert_eq!(draw("Board", "ok", here), 3);
        assert_eq!(draw("Board", "ok", "backplane://thread/lab~t1798640000-1"), 4);

        let mut plain_parses = 0;
        for _ in 0..3 {
            let nodes = [serde_json::json!({"tag":"p","kids":[{"text":"same"}]})];
            cache.get_with("plain", "same", &nodes, 0, |_| plain_parses += 1);
        }
        assert_eq!(plain_parses, 1);
    }

    #[test] fn the_doc_cache_reparses_only_when_the_nodes_or_language_change() {
        let mut c = ParseCache::default();
        let n: Vec<Value> = serde_json::from_str(r#"[{"tag":"p","kids":[{"text":"hi"}]}]"#).unwrap();
        let a = c.doc("doc:file:a.md", &n); let b = c.doc("doc:file:a.md", &n.clone());
        assert!(Rc::ptr_eq(&a, &b), "the same nodes are not parsed again");
        // the same number of nodes with other text in them (the row cache's text+len key would miss this)
        let m: Vec<Value> = serde_json::from_str(r#"[{"tag":"p","kids":[{"text":"ho"}]}]"#).unwrap();
        let d = c.doc("doc:file:a.md", &m); assert!(!Rc::ptr_eq(&a, &d));
        assert_eq!(md::plain(match &d[0] { Block::Para(s) => s, _ => panic!("a paragraph") }), "ho");
        // another slot keeps its own entry
        let e = c.doc("doc:review:pane:summary", &n); assert!(!Rc::ptr_eq(&d, &e));
        assert!(Rc::ptr_eq(&d, &c.doc("doc:file:a.md", &m)));
        // the language the "more blocks" line is written in is part of the key
        let many: Vec<Value> = (0..md::MAX_BLOCKS + 1).map(|i| serde_json::json!({"tag":"p","kids":[{"text": i.to_string()}]})).collect();
        let en = crate::i18n::with_lang("en", || c.doc("doc:file:long.md", &many));
        let ja = crate::i18n::with_lang("ja", || c.doc("doc:file:long.md", &many));
        assert!(!Rc::ptr_eq(&en, &ja), "a change of language parses again");
        assert!(Rc::ptr_eq(&ja, &crate::i18n::with_lang("ja", || c.doc("doc:file:long.md", &many))));
    }

    #[test] fn registry_indexed_lookup_stays_in_sync_across_enter_and_resolve() {
        let mut r = Registry::default();
        r.begin_rows();
        for row in [5usize, 2, 8] {
            let id = format!("e{row}");
            r.enter(row, &id);
            for k in 0..3 {
                let idx = r.next_idx();
                r.push_block(Info { text: format!("{id}-{k}"), entry: row, id: id.clone(), idx, links: vec![], copy_spans: vec![], layout: None, more: More::default() });
            }
        }
        // Duplicate draw of e2 replaces its blocks cleanly
        r.enter(2, "e2");
        let idx = r.next_idx();
        r.push_block(Info { text: "e2-fresh".into(), entry: 2, id: "e2".into(), idx, links: vec![], copy_spans: vec![], layout: None, more: More::default() });
        r.resolve();
        assert_eq!(r.at("e2", 0), Some(0));
        assert_eq!(r.blocks[0].text, "e2-fresh");
        assert_eq!(r.at("e5", 2), Some(3));
        assert_eq!(r.at("e8", 1), Some(5));
        assert_eq!(r.at("e2", 1), None);
    }

    #[test] fn duplicate_hub_ids_across_different_rows_never_share_selection() {
        let reg: Reg = Default::default();
        let mk = |t: &str| vec![Span { text: t.into(), style: md::Style::default() }];
        reg.borrow_mut().begin_rows();
        reg.borrow_mut().enter(0, "item_0-1");
        let s0 = SelText::new(&reg, mk("First assistant message"), Kind::Body, true);
        reg.borrow_mut().enter(2, "item_0-1");
        let s2 = SelText::new(&reg, mk("Second assistant message"), Kind::Body, true);
        reg.borrow_mut().enter(4, "item_0-1");
        let s4 = SelText::new(&reg, mk("Third assistant message"), Kind::Body, true);
        reg.borrow_mut().resolve();

        assert_ne!(s0.id, s2.id, "different rows with colliding hub id must get distinct registry keys");
        assert_ne!(s2.id, s4.id);
        assert_ne!(s0.id, s4.id);
        assert_eq!(reg.borrow().blocks.len(), 3, "later rows must not delete earlier rows' blocks");

        // Select text in row 0 only
        let o0 = reg.borrow().at(&s0.id, s0.idx).unwrap();
        let o2 = reg.borrow().at(&s2.id, s2.idx).unwrap();
        let o4 = reg.borrow().at(&s4.id, s4.idx).unwrap();
        reg.borrow_mut().select(Selection { anchor: Pos { block: o0, off: 0 }, head: Pos { block: o0, off: 10 } });

        let r = reg.borrow();
        assert_eq!(r.sel.within(o0, r.blocks[o0].text.len()), Some(0..10));
        assert_eq!(r.sel.within(o2, r.blocks[o2].text.len()), None, "row 2 must NOT be highlighted");
        assert_eq!(r.sel.within(o4, r.blocks[o4].text.len()), None, "row 4 must NOT be highlighted");
    }
}

/// A copy says the same of a row whether it is on screen or not: every kind of row is made as the window makes it and held to what `row_shown` says of it.
#[cfg(all(test, target_os = "linux"))]
mod copy_tests {
    use super::*;
    use crate::{art, hub, screens::{size_matrix::child, swarm::BoardMeta}};
    use core::prelude::v1::test;
    use serde_json::json;
    use std::{path::Path, time::Instant};

    fn t(s: &str) -> Value { json!({"text": s}) }
    fn n(tag: &str, kids: Vec<Value>) -> Value { json!({"tag": tag, "kids": kids}) }
    fn p(s: &str) -> Value { n("p", vec![t(s)]) }
    /// One of each block a message can hold, some within others.
    fn every_block() -> Value {
        let row = |cell: &str, c: &[&str]| n("tr", c.iter().map(|x| n(cell, if x.is_empty() { vec![] } else { vec![t(x)] })).collect());
        json!([
            n("p", vec![t("Some "), n("strong", vec![t("bold")]), t(", "), n("em", vec![t("slanted")]), t(", "), n("code", vec![t("a_name")]), t(" and "),
                json!({"tag": "a", "href": "https://example.com/x", "kids": [t("a link")]}), json!({"tag": "br"}), t("on two lines, größe 日本語")]),
            n("h2", vec![t("A heading")]),
            n("ul", vec![n("li", vec![t("first")]), n("li", vec![t("second"), n("ul", vec![n("li", vec![t("within")]), n("li", vec![p("words"), json!({"tag": "pre", "kids": [t("let x = 1;\n")]})])])]), n("li", vec![])]),
            n("ol", vec![json!({"tag": "li", "n": "3", "checked": "true", "kids": [t("done")]}), json!({"tag": "li", "checked": "false", "kids": [t("to do")]})]),
            n("blockquote", vec![p("said once")]), json!({"tag": "blockquote", "alert": "warning", "kids": [p("mind this"), n("ul", vec![n("li", vec![t("and this")])])]}),
            n("div", vec![n("button", vec![t("Copy")]), json!({"tag": "pre", "copy": "cmd", "kids": [n("code", vec![t("make all\nmake test\n")])]})]),
            n("table", vec![row("th", &["Rail", "Part"]), row("td", &["5V", "X1"]), row("td", &["3V3"]), row("td", &["", "", "third"])]), n("table", vec![row("td", &["alone"])]),
            json!({"tag": "hr"}), json!({"tag": "p", "align": "center", "kids": [t("in the middle")]}),
            n("p", vec![t("before "), json!({"tag": "img", "src": "/s/abc/x.png", "alt": "a picture"}), t(" after")]),
            n("details", vec![n("summary", vec![t("folded")]), p("hidden words")]), json!({"tag": "details", "open": "", "kids": [n("summary", vec![t("unfolded")]), p("words to see")]}),
        ])
    }
    /// Every kind of row a thread holds, folded and open.
    fn thread() -> Vec<Value> {
        let item = |kind: &str, title: &str| json!({"kind": kind, "title": title, "titleBlocks": [n("p", vec![t("the "), n("strong", vec![t(title)])])], "body": "the **whole** body", "bodyBlocks": [p("the whole body"), p("of it")],
            "previewMd": "the whole", "previewBlocks": [p("the whole")], "next": "do **this**", "nextBlocks": [n("p", vec![t("do "), n("strong", vec![t("this")])])], "badge": "Done"});
        let bare = json!({"kind": "done", "title": "bare **title**", "body": "bare body"});
        let mut rows = vec![
            json!({"kind": "user", "text": "a question about main.rs and https://example.com, `code`\nand **stars**", "stamp": "10:01"}),
            json!({"kind": "user", "text": "ask @helper about it", "refs": [{"word": "@helper", "kind": "bot", "label": "Helper", "id": "b1"}]}),
            json!({"kind": "user", "text": "a reply", "replyTo": {"id": "r0", "quote": "a question"}, "attachments": []}),
            json!({"kind": "assistant", "text": "**as written**", "blocks": every_block(), "stamp": "Finished 10:02"}),
            json!({"kind": "assistant", "text": "no blocks, a **star**", "hover": "10:03"}), json!({"kind": "assistant", "text": "`x`", "blocks": [], "stamp": "10:04", "partial": true}),
            json!({"kind": "assistant", "text": "from older **history**", "historyPage": 1, "blocks": format!("a{}", json!([p("from older history"), p("a second line")]))}),
            json!({"kind": "assistant", "id": "@live:1", "text": "Working"}), json!({"kind": "assistant", "id": "@working:1", "text": "Working"}),
            json!({"kind": "assistant", "text": "a card", "push": {"items": [item("done", "one")]}}), json!({"kind": "assistant", "text": "a card", "push": {"items": [bare.clone()], "acked": true}}),
            json!({"kind": "assistant", "text": "cards", "push": {"items": [item("done", "two"), item("needs_you", "three"), bare]}}), json!({"kind": "assistant", "text": "no cards", "push": {"items": []}}),
            json!({"kind": "incoming", "label": "Task", "from": "t2", "text": "**in**", "blocks": [p("in")]}), json!({"kind": "incoming", "label": "Task", "text": "in **plain**"}),
            json!({"kind": "fold", "text": "3 steps", "value": "f1"}), json!({"kind": "fold", "text": "3 steps", "value": "f2", "open": true}),
            json!({"kind": "term", "text": "a terminal"}), json!({"kind": "handoff", "text": "handed over"}), json!({"kind": "halt", "head": "Stopped", "text": "why"}), json!({"kind": "step", "text": "Changed a file"}),
            json!({"kind": "tool", "label": "Agent", "text": "a subagent", "sub": "s1"}), json!({"kind": "tool", "label": "Bash", "text": "make\nall", "now": true}),
            json!({"kind": "tool", "label": "Thought", "text": "a thought", "folds": true}), json!({"kind": "tool", "label": "Thought", "text": "a **thought**", "folds": true, "open": true, "blocks": [p("a thought")]}),
            json!({"kind": "tool", "label": "Thought", "text": "a thought without blocks", "folds": true, "open": true}),
            json!({"kind": "tool", "label": "Read", "text": "src/main.rs"}), json!({"kind": "tool", "label": "Bash", "text": "cat <<EOF\none\ntwo\nEOF"}), json!({"kind": "tool", "label": "Bash", "text": "cat <<EOF\none\nEOF", "run": "f2"}),
            json!({"kind": "tool", "label": "Bash", "text": "it failed\non two lines", "tone": "error"}), json!({"kind": "tool", "label": "Note", "text": "**noted**", "blocks": [p("noted")]}), json!({"kind": "tool", "label": "WebSearch", "text": ""}),
            json!({"kind": "assistant", "text": "a table to end with", "blocks": [n("table", vec![n("tr", vec![n("td", vec![t("x")]), n("td", vec![t("y")])])])]}), json!({"kind": "assistant", "text": "and one to begin with", "blocks": [n("table", vec![n("tr", vec![n("td", vec![t("z")])])])]}),
            json!({"kind": "user", "text": "the last words"}),
        ];
        for (i, r) in rows.iter_mut().enumerate() { if r["id"].is_null() { r["id"] = json!(format!("r{i}")); } }
        rows
    }
    fn posts() -> Vec<Value> {
        vec![json!({"id": "p0", "from": "one", "text": "**as written**", "blocks": every_block(), "mentions": ["thread:1"]}), json!({"id": "p1", "from": "two", "text": "ask @opus: `code`\n\n```\nlet x = 1;\n```\nafter"}),
            json!({"id": "p2", "text": "the swarm was held", "guard": true}), json!({"id": "p3", "text": "mine", "mine": true, "blocks": [p("mine")]})]
    }

    fn alone(f: impl FnOnce(&mut Backplane, &mut Window, &mut Context<Backplane>) + 'static) {
        gpui::enable_headless_windows();
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            let window = cx.open_window(WindowOptions::default(), |window, cx| cx.new(|cx| {
                let config = hub::Config { hub: String::new(), token_file: Path::new(&std::env::var("HOME").unwrap()).join("token"), unpaired: true, paired: false, pending: false,
                    launched: false, swatches: false, gallery: false, fonts: false, pair_link: None, theme: None, exit_after: None, script: None, solid_demo: None };
                let mut a = Backplane::new(window, cx, config, Instant::now()); (a.pair, a.usable) = (None, true); a
            })).unwrap();
            window.update(cx, f).unwrap();
            println!("ALL SAID");
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
    /// The rows `which` made as the window makes them; what each put in the registry is there after.
    fn make(a: &mut Backplane, which: std::ops::Range<usize>, cx: &mut Context<Backplane>) {
        a.screens.reg.borrow_mut().begin_rows();
        let (swarm, room) = (a.data["bot"]["swarm"].is_object(), a.data["bot"].is_object());
        let meta = BoardMeta { who: Default::default(), names: [("thread:1".to_string(), "opus".to_string())].into(), claims: Default::default(), claim_lines: Default::default(), machines: Default::default() };
        for i in which { let _ = if swarm { a.swarm_row(i, &meta, cx) } else if room { a.talk_row(i, cx) } else { a.timeline_row(i, cx) }; }
        let rows = a.active_rows(); a.screens.reg.borrow_mut().resolve_by(|k| row_at(rows, k));
        // All the views in this test share one update, with no draw between them.
        // Only the registry is needed now. Release the elements as a frame would.
        gpui::ArenaClearNeeded.clear();
    }
    /// Texts to compare: a table row's number is only the same or another one.
    fn plainly(v: Vec<Text>) -> Vec<(String, Option<String>, bool, Option<usize>)> {
        let mut cells = Vec::new();
        v.into_iter().map(|t| { let c = t.more.cell.map(|c| cells.iter().position(|x| *x == c).unwrap_or_else(|| { cells.push(c); cells.len() - 1 })); (t.text, t.more.whole, t.more.tight, c) }).collect()
    }
    fn every_row(a: &mut Backplane, cx: &mut Context<Backplane>, what: &str) {
        for i in 0..a.active_rows().len() {
            make(a, i..i + 1, cx);
            let drawn = plainly(a.screens.reg.borrow().texts());
            assert_eq!(plainly(a.row_shown(i)), drawn, "{what}, row {i}: {}", a.active_rows()[i]);
        }
    }
    /// Any selection, and Select all, copies the same with every row drawn and with only some of them.
    fn every_copy(a: &mut Backplane, cx: &mut Context<Backplane>, what: &str) {
        let len = a.active_rows().len();
        make(a, 0..len, cx);
        let all = a.screens.reg.borrow().texts();
        let ends: Vec<Pos> = all.iter().enumerate().filter(|(i, t)| t.text.len() > 1 && (i % 5 == 0 || *i + 1 == all.len())).map(|(block, t)| Pos { block, off: t.text.char_indices().nth(1).unwrap().0 }).collect();
        let mut views: Vec<std::ops::Range<usize>> = (0..len).step_by(3).map(|i| i..(i + 4).min(len)).collect(); views.push(0..len);
        let mut n = 0;
        for (x, &anchor) in ends.iter().enumerate() {
            for &head in ends.iter().skip(x) {
                for (anchor, head) in [(anchor, head), (head, anchor)] {
                    make(a, 0..len, cx);
                    let sel = Selection { anchor, head }; a.screens.reg.borrow_mut().select(sel);
                    let want = select::extract(&all, &sel);
                    for v in &views { make(a, v.clone(), cx); assert_eq!(a.timeline_selected(), want, "{what}: {sel:?} with rows {v:?} on screen"); n += 1; }
                }
            }
        }
        let want = select::extract(&all, &Selection { anchor: Pos::default(), head: Pos { block: all.len() - 1, off: all.last().unwrap().text.len() } });
        for v in &views {
            make(a, v.clone(), cx); a.screens.reg.borrow_mut().deselect();
            if a.screens.reg.borrow().span(true).is_none() { continue }
            assert!(a.select_all_rows()); assert_eq!(a.timeline_selected(), want, "{what}: all, with rows {v:?} on screen");
            // what is on screen of it shows as selected, from the first letter to the last
            let r = a.screens.reg.borrow(); assert_eq!((r.sel.anchor, r.sel.head.block), (Pos::default(), r.blocks.len() - 1), "{what}: all, shown with rows {v:?}");
        }
        assert!(n > 100, "{what}: {n} copies compared");
    }

    #[test]
    #[ignore = "run by a_row_not_drawn_copies_what_it_shows in a home of its own"]
    fn one_window() {
        alone(|a, w, cx| {
            // a question in a thread with no message yet is drawn in the timeline's own chain (it crashed: the registry was still borrowed)
            a.data["bot"] = Value::Null; a.data["thread"] = json!({"id": "t", "entries": [], "asks": [{"id": "q", "kind": "input", "head": "The agent asks", "detail": "Which port?", "buttons": [], "skip": {"label": "Dismiss", "value": "q|"}}]});
            drop(a.timeline_part(w, cx));
            assert_eq!(a.screens.reg.borrow().texts().iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["The agent asks", "Which port?"]);
            a.data["thread"] = json!({}); a.screens.reg.borrow_mut().begin_asks(&Default::default());
            a.data["thread"]["entries"] = json!(thread());
            every_row(a, cx, "a thread");
            every_copy(a, cx, "a thread");
            // in one screen (what `press` does once it knows the letter): a double click takes the word, a triple one the line; a press and a shift
            // press, or a drag, take what is between, over two rows too, in either direction
            make(a, 0..4, cx);
            let (reg, texts) = (a.screens.reg.clone(), a.screens.reg.borrow().texts());
            let at = |block, off| Pos { block, off };
            let word = select::word_at(&texts[0].text, 4); reg.borrow_mut().select(Selection { anchor: at(0, word.start), head: at(0, word.end) });
            assert_eq!(a.timeline_selected(), "question");
            reg.borrow_mut().select(select::line_range(&texts, at(0, texts[0].text.len() - 2)).unwrap()); assert_eq!(a.timeline_selected(), "and **stars**");
            let code = texts.iter().position(|t| t.text.starts_with("make all\n")).unwrap();
            reg.borrow_mut().select(select::line_range(&texts, at(code, 2)).unwrap()); assert_eq!(a.timeline_selected(), "make all");
            for (from, to, want) in [(at(0, 2), at(0, 10), "question"), (at(0, 10), at(0, 2), "question"), (at(0, texts[0].text.len() - 7), at(1, 3), "stars**\n\nask")] {
                { let mut r = reg.borrow_mut(); r.select(Selection { anchor: from, head: from }); r.extend(to); }
                assert_eq!(a.timeline_selected(), want);
            }
            // everything that folds the other way: a card's body, its rows, a receipt, a block's details
            for r in thread() {
                let id = crate::string(&r, "id");
                for k in ["push-acked:", "push-stack:", "push-body:"] { crate::screens::mailpush::toggle_expanded(&format!("{k}{id}")); }
                DETAILS.with(|d| for i in 0..20 { d.borrow_mut().insert(format!("{id}-{i}")); });
            }
            every_row(a, cx, "the other way round");
            for r in thread() { let id = crate::string(&r, "id"); crate::screens::mailpush::toggle_expanded(&format!("push-stack:{id}")); crate::screens::mailpush::toggle_expanded(&format!("push-item:{id}:0")); }
            every_row(a, cx, "one card of several open");
            every_copy(a, cx, "one card of several open");
            // a board, whose rows are other rows
            a.data["bot"] = json!({"kind": "room", "id": "s1", "swarm": {"posts": posts()}});
            every_row(a, cx, "a swarm");
            a.data["bot"]["swarm"]["posts"] = json!((0..12).map(|i| { let mut p = posts()[i % 4].clone(); p["id"] = json!(format!("p{i}")); p }).collect::<Vec<_>>());
            every_copy(a, cx, "a swarm");
            // a plain room, and a linked machine's bot, whose posts may have no id
            for kind in ["room", "remote"] {
                let posts: Vec<Value> = (0..12).map(|i| { let mut p = posts()[i % 4].clone(); p["id"] = if i % 3 == 0 { Value::Null } else { json!(format!("p{i}")) }; p }).collect();
                a.data["bot"] = json!({"kind": kind, "id": "r1", "posts": posts});
                every_row(a, cx, kind); every_copy(a, cx, kind);
            }
        });
    }
    /// A link opens wherever on its words it is pressed and nowhere else, and the one pressed opens though the text moved before the release.
    #[test]
    #[ignore = "run by a_link_opens_where_it_is_drawn in a home of its own"]
    fn links_in_a_window() {
        gpui::enable_headless_windows();
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            // an address no client opens: pressing it says so in the window's note, and nothing leaves the test
            let link = |s: &str| json!({"tag": "a", "href": "x-test:1", "kids": [t(s)]});
            let long = "a long name ".repeat(30);
            let data = move |before: &str| json!({"thread": {"id": "t", "title": "Links", "entries": [
                {"id": "m0", "kind": "assistant", "text": before, "blocks": [n("p", vec![t(before), link("WWWW"), t(" and words after it")])]},
                {"id": "m1", "kind": "assistant", "text": "", "blocks": [n("p", vec![link("WWWW")])]},
                {"id": "m2", "kind": "assistant", "text": "", "blocks": [n("p", vec![t("Read "), link(long.trim()), t(" now")])]}]}});
            let first = data("See ");
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(900.), px(800.))))), ..Default::default() }, move |w, cx| cx.new(|cx| {
                let mut a = crate::screens::text_bounds::test_app(w, cx, crate::tmp::dir("links").join("unused"));
                (a.pair, a.usable, a.sidebar_open, a.selected) = (None, true, false, "t".into());
                a.timeline.reset(3); a.data = first; a
            })).unwrap();
            let draw = |cx: &mut App| cx.update_window(window.into(), |_, w, cx| { w.refresh(); w.draw(cx).clear(); }).unwrap();
            let boxes = |cx: &mut App, id: &str| window.update(cx, |a, _, _| {
                let r = a.screens.reg.borrow(); let b = r.blocks.iter().find(|b| b.id == id && !b.links.is_empty()).unwrap();
                b.layout.as_ref().unwrap().range_rects(&b.links[0].0)
            }).unwrap();
            let down = |cx: &mut App, at: Point<Pixels>| { cx.update_window(window.into(), |_, w, cx| w.dispatch_event(gpui::PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: at, click_count: 1, ..Default::default() }), cx)).unwrap(); };
            let up = |cx: &mut App, at: Point<Pixels>| {
                cx.update_window(window.into(), |_, w, cx| w.dispatch_event(gpui::PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at, click_count: 1, ..Default::default() }), cx)).unwrap();
                window.update(cx, |a, _, _| !std::mem::take(&mut a.note).is_empty()).unwrap()
            };
            draw(cx); draw(cx);
            for id in ["m0", "m1", "m2"] {
                let all = boxes(cx, id); assert_eq!(all.len() > 1, id == "m2", "{id}: {all:?}");
                for b in &all {
                    for x in [b.left() + px(1.), b.center().x, b.right() - px(1.)] { let at = point(x, b.center().y); down(cx, at); assert!(up(cx, at), "{id}: {at:?} is on the link {b:?}"); draw(cx); }
                }
                let (a, z) = (all[0], *all.last().unwrap());
                for at in [point(a.left() - px(5.), a.center().y), point(z.right() + px(5.), z.center().y), point(a.left() + px(3.), a.top() - px(5.)), point(z.left() + px(3.), z.bottom() + px(5.))] {
                    down(cx, at); assert!(!up(cx, at), "{id}: {at:?} is off the link {all:?}"); draw(cx);
                }
            }
            // a reply being written pushes the link away between the press and the release
            let at = boxes(cx, "m0")[0].center();
            down(cx, at);
            window.update(cx, |a, _, _| a.data = data("Some more words came in before it, see ")).unwrap(); draw(cx);
            assert!(!boxes(cx, "m0")[0].contains(&at)); assert!(up(cx, at), "the link that was pressed");
            println!("ALL SAID");
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach(); // once the loop runs: before it, a quit is lost
        });
    }
    #[test]
    fn a_link_opens_where_it_is_drawn() {
        let o = child("screens::timeline::copy_tests::links_in_a_window", &crate::tmp::dir("link-press").join("home")).output().unwrap();
        assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("ALL SAID"), "{}\n{}", o.status, String::from_utf8_lossy(&o.stderr));
    }
    #[test]
    fn a_row_not_drawn_copies_what_it_shows() {
        let tmp = crate::tmp::dir("copy-rows");
        let o = child("screens::timeline::copy_tests::one_window", &tmp.join("home")).output().unwrap();
        assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("ALL SAID"), "{}\n{}", o.status, String::from_utf8_lossy(&o.stderr));
    }
    #[test]
    fn a_row_is_found_by_its_id_or_by_the_place_its_key_names() {
        let rows = [json!({"id": "a"}), json!({"text": "from an older machine"}), json!({"id": "a"})];
        assert_eq!((row_at(&rows, "a"), row_at(&rows, "talk-1"), row_at(&rows, "a\x1f2")), (Some(0), Some(1), Some(2)));
        assert_eq!((row_at(&rows, ""), row_at(&rows, "talk-3"), row_at(&rows, "b")), (None, None, None));
    }
}
