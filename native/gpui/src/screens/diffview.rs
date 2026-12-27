//! The Diff page's lines as the hub's page model gives them (host files/codeview.rs, `rev: 2`): one column or two, each line in the colours
//! the hub chose (the language's words, and the words that changed), what is staged, a hunk's Stage / Unstage / Discard beside its header,
//! and the review comments on their lines. The hub reads the diff, rebuilds every patch and keeps every comment; this file lays rows out,
//! keeps what the person is pointing at (the picked lines, the comment being written, what is folded), and sends actions (`diff-scope`,
//! `diff-mode`, `diff-context`, `hunk`, `hunk-yes`, `hunk-no`, `dc`, `dc-send`: host session/pages.rs `code_act`).
use crate::{hub::Command, i18n::trs, screens::{composer::{Composer, ComposerEvent}, md, syntax, timeline::{self, Reg}, viewer}, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::HashSet};

// ---- the model: the hub's rows, and the few pure functions that lay them out ----

/// One row: k 0 context, 1 added, 2 removed, 3 a note ("\ No newline at end of file"), 4 a hunk's header.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub k: u32, pub t: String, pub o: String, pub n: String,
    /// its index in its hunk's body (what a line-level Stage names)
    pub i: Option<u64>,
    /// runs of one colour (class, text); empty for a plain line
    pub g: Vec<(u8, String)>,
    /// staged already (since the thread began)
    pub s: bool,
    /// the comments whose last line this is
    pub c: Vec<String>,
    /// a header's hunk id, what may be done to the hunk, how much of it is staged ("none", "some", "all"; "" outside the Thread scope)
    pub h: String, pub a: Vec<String>, pub st: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct File { pub name: String, pub from: String, pub status: String, pub add: u64, pub del: u64, pub binary: bool, pub big: bool, pub acts: Vec<String>, pub st: String, pub lines: Vec<Row> }

fn st(v: &Value, k: &str) -> String { v[k].as_str().unwrap_or("").to_string() }
fn strs(v: &Value, k: &str) -> Vec<String> { v[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect() }
fn row(l: &Value) -> Row {
    Row { k: l["k"].as_u64().unwrap_or(0) as u32, t: st(l, "t"), o: st(l, "o"), n: st(l, "n"), i: l["i"].as_u64(),
        g: l["g"].as_array().into_iter().flatten().filter_map(|r| Some((r[0].as_u64()? as u8, r[1].as_str()?.to_string()))).collect(),
        s: l["s"] == true, c: strs(l, "c"), h: st(l, "h"), a: strs(l, "a"), st: st(l, "st") }
}
pub fn files(diff: &Value) -> Vec<File> {
    diff["files"].as_array().into_iter().flatten().map(|f| File { name: st(f, "name"), from: st(f, "from"), status: st(f, "status"), add: f["add"].as_u64().unwrap_or(0), del: f["del"].as_u64().unwrap_or(0),
        binary: f["binary"] == true, big: f["big"] == true, acts: strs(f, "acts"), st: st(f, "st"), lines: f["lines"].as_array().into_iter().flatten().map(row).collect() }).collect()
}
/// Whether the diff is the hub's page model (a hub before it, or another machine's, sends the lines alone: viewer.rs draws those as it did).
pub fn modelled(diff: &Value) -> bool { diff["rev"].as_u64().unwrap_or(0) >= 2 }

/// A row of the two-column layout: indices into the file's lines. A removed line beside the line that replaced it, or one row across both.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pair { pub left: Option<usize>, pub right: Option<usize>, pub full: Option<usize> }
/// Two columns from the rows: context on both sides, the i-th of a run of removals beside the i-th of the additions after it.
pub fn pairs(lines: &[Row]) -> Vec<Pair> {
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        match lines[i].k {
            0 => { out.push(Pair { left: Some(i), right: Some(i), full: None }); i += 1; continue }
            1 | 2 => {}
            _ => { out.push(Pair { left: None, right: None, full: Some(i) }); i += 1; continue }
        }
        let (mut dels, mut adds, mut notes) = (vec![], vec![], vec![]);
        while i < lines.len() && (lines[i].k == 2 || (lines[i].k == 3 && !dels.is_empty() && adds.is_empty())) { if lines[i].k == 2 { dels.push(i) } else { notes.push(i) } i += 1 }
        while i < lines.len() && (lines[i].k == 1 || (lines[i].k == 3 && !adds.is_empty())) { if lines[i].k == 1 { adds.push(i) } else { notes.push(i) } i += 1 }
        for j in 0..dels.len().max(adds.len()) { out.push(Pair { left: dels.get(j).copied(), right: adds.get(j).copied(), full: None }) }
        for x in notes { out.push(Pair { left: None, right: None, full: Some(x) }) }
    }
    out
}
/// The unchanged stretches worth putting away, as (first row, last row): a run of context longer than `2 * keep + min` keeps `keep` lines
/// at each end (none at an end that touches a hunk's header or the file's end). A row with a comment is never put away.
pub fn folds(lines: &[Row], keep: usize, min: usize) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut i = 0;
    while i < lines.len() {
        if lines[i].k != 0 { i += 1; continue }
        let mut j = i; while j < lines.len() && lines[j].k == 0 { j += 1 }
        let top = if i > 0 && lines[i - 1].k == 4 { 0 } else { keep };
        let bottom = if j >= lines.len() || lines[j].k == 4 { 0 } else { keep };
        let (mut from, to) = (i + top, (j - i).checked_sub(bottom + 1).map(|d| i + d));
        if let Some(to) = to {
            let mut x = from;
            while x <= to + 1 {
                if x > to || !lines[x].c.is_empty() { if x >= from + min { out.push((from, x - 1)) } from = x + 1 }
                x += 1;
            }
        }
        i = j;
    }
    out
}
/// The hunk a row is in: the index of its header row.
pub fn hunk_of(lines: &[Row], at: usize) -> Option<usize> { (0..=at.min(lines.len().checked_sub(1)?)).rev().find(|i| lines[*i].k == 4) }
/// The lines a comment written on rows a..b (any order) is about: (side, first, last), the new side's numbers, or the old side's when
/// only removed lines were picked.
pub fn comment_anchor(lines: &[Row], a: usize, b: usize) -> Option<(&'static str, u64, u64)> {
    let (lo, hi) = (a.min(b), a.max(b).min(lines.len().checked_sub(1)?));
    let rows: Vec<&Row> = lines.get(lo..=hi)?.iter().filter(|r| r.k <= 2).collect();
    if rows.is_empty() { return None }
    let side = if rows.iter().all(|r| r.k == 2) { "old" } else { "new" };
    let nums: Vec<u64> = rows.iter().filter_map(|r| if side == "old" { r.o.parse().ok() } else { r.n.parse().ok() }).filter(|n| *n > 0).collect();
    Some((side, *nums.iter().min()?, *nums.iter().max()?))
}
/// What Stage, Unstage or Discard of rows a..b names: the hunk's id, what may be done to it and the indices of the changed lines picked.
/// None when the rows hold no change or reach into another hunk (one patch is one hunk).
pub fn line_target(lines: &[Row], a: usize, b: usize) -> Option<(String, Vec<String>, Vec<u64>)> {
    let (lo, hi) = (a.min(b), a.max(b));
    let h = hunk_of(lines, lo)?;
    if hi >= lines.len() || hunk_of(lines, hi) != Some(h) { return None }
    let picked: Vec<u64> = lines[lo..=hi].iter().filter(|r| r.k == 1 || r.k == 2).filter_map(|r| r.i).collect();
    let head = &lines[h];
    if picked.is_empty() || head.h.is_empty() || head.a.is_empty() { return None }
    Some((head.h.clone(), head.a.clone(), picked))
}
/// Where a key takes the line the person is on: `line` the next (or previous) line that is drawn, `hunk` the first changed line of the
/// next (or previous) change. `at`: (file's index, row), None before the first key; `shown(file, row)`: whether that row is drawn (not
/// in a folded file or a run of unchanged lines that is folded). None when there is nowhere further to go.
pub fn step(all: &[File], at: Option<(usize, usize)>, down: bool, hunk: bool, shown: &dyn Fn(usize, usize) -> bool) -> Option<(usize, usize)> {
    // every place a key can stop, top to bottom
    let stops: Vec<(usize, usize)> = all.iter().enumerate().flat_map(|(fi, f)| {
        let l = &f.lines;
        (0..l.len()).filter(move |i| if hunk { l[*i].k == 4 } else { l[*i].k <= 2 }).map(move |i| {
            // a change is stood on at its first changed line (its header is no line to comment on)
            if hunk { (fi, (i + 1..l.len()).take_while(|j| l[*j].k != 4).find(|j| l[*j].k == 1 || l[*j].k == 2).unwrap_or((i + 1).min(l.len() - 1))) } else { (fi, i) }
        })
    }).filter(|(fi, i)| shown(*fi, *i)).collect();
    match at {
        None => if down { stops.first().copied() } else { stops.last().copied() },
        Some(at) => if down { stops.iter().find(|s| **s > at).copied() } else { stops.iter().rev().find(|s| **s < at).copied() },
    }
}
/// "src/a.rs:12-14" for the picked rows (" (old)" for removed lines), as the comment will say it.
pub fn place(file: &str, anchor: (&str, u64, u64)) -> String {
    let (side, l0, l1) = anchor;
    let lines = if l0 == l1 { l0.to_string() } else { format!("{l0}-{l1}") };
    format!("{file}:{lines}{}", if side == "old" { " (old)" } else { "" }) // i18n-ok: a file's place, as the hub writes it
}
/// "@@ -12,3 +14,4 @@ fn main()" as its range and what follows it.
pub fn header_parts(t: &str) -> (&str, &str) {
    match t.strip_prefix("@@ ").and_then(|r| r.find(" @@").map(|i| i + 6)) { Some(end) if end <= t.len() => (&t[..end], t[end..].trim_start()), _ => (t, "") }
}
/// The button's words for an action. One word for the one that loses work, in every scope and on every client: Discard.
pub fn act_label(act: &str, what: u8) -> &'static str {
    match (act, what) {
        ("stage", 0) => "Stage", ("stage", 1) => "Stage lines", ("stage", _) => "Stage file", // i18n-ok: drawn through trs
        ("unstage", 0) => "Unstage", ("unstage", 1) => "Unstage lines", ("unstage", _) => "Unstage file", // i18n-ok: drawn through trs
        (_, 0) => "Discard", // i18n-ok: drawn through trs
        (_, 1) => "Discard lines", // i18n-ok: drawn through trs
        _ => "Discard file", // i18n-ok: drawn through trs
    }
}
/// The context a press of the Context button asks for next: 3, 10, 25, the whole file, 3 again.
pub fn next_context(now: u64) -> u64 { match now { 0..=3 => 10, 4..=10 => 25, 11..=25 => 100_000, _ => 3 } }
/// What a line's run is drawn in: the colour of its class (None: the text's own), and whether it is a changed word.
pub fn run_tone(cls: u8) -> (Option<syntax::Tok>, bool) {
    use syntax::Tok::*;
    (match cls & 7 { 1 => Some(Kw), 2 => Some(Str), 3 => Some(Com), 4 => Some(Num), 5 => Some(Type), 6 => Some(Fn), _ => None }, cls & 8 != 0)
}

// ---- what the person is pointing at ----

/// The rows picked in a file's gutter (in the order pressed).
#[derive(Clone, Debug, PartialEq)]
pub struct Sel { pub file: String, pub a: usize, pub b: usize }
/// What the comment being written is on: lines of a file (drawn under row `row`), a reply to a comment, or a comment's own text.
#[derive(Clone, Debug, PartialEq)]
pub enum On { Lines { file: String, row: usize, side: String, l0: u64, l1: u64 }, Reply(String), Edit(String) }
#[derive(Clone)]
pub struct Write { pub on: On, pub input: Entity<Composer>, /** the thread it was opened in */ of: String }
#[derive(Clone, Default)]
pub struct Ui {
    pub sel: Option<Sel>, drag: bool, pub write: Option<Write>,
    /// the files folded to their header, the folds opened (file, first row), the resolved comments shown whole
    closed: HashSet<String>, opened: HashSet<(String, usize)>, shown: HashSet<String>,
}
thread_local! { static UI: RefCell<Ui> = RefCell::new(Ui::default()); }
/// What the keys need between frames: the page's focus, its scroll (viewer.rs tracks it on the page's body), whether the picked line is to
/// be brought into view at the next paint, and the page's width at the last paint (two columns need room).
struct Nav { focus: Option<FocusHandle>, scroll: ScrollHandle, seek: bool, /** the offset before a jump that was made ahead of the layout (`lines`) */ from: Option<Pixels>, width: f32, on: bool, claim: bool }
thread_local! { static NAV: RefCell<Nav> = RefCell::new(Nav { focus: None, scroll: ScrollHandle::new(), seek: false, from: None, width: 0., on: false, claim: false }); }
/// The viewer says at each of its paints whether the Diff page is the one shown: when it comes up, it takes the keys (j/k work at once, with
/// no press in the page first). True when this paint is the one that brought it up.
pub fn shown(on: bool) -> bool { NAV.with(|n| { let mut n = n.borrow_mut(); let came = on && !n.on; n.on = on; n.claim |= came; came }) }
/// The page's scroll: the viewer's body tracks it while the Diff page is the one shown.
pub fn scroll_handle() -> ScrollHandle { NAV.with(|n| n.borrow().scroll.clone()) }
/// Under this the two columns are too narrow to read code in: the page is drawn in one.
pub const SPLIT_MIN: f32 = 560.;
pub fn fits_split(width: f32) -> bool { width <= 0. || width >= SPLIT_MIN }
/// Another frame, asked for while one is laid out (`Window::refresh` does nothing then).
fn redraw(window: &Window) { window.on_next_frame(|window, _| window.refresh()) }
/// Where a jump leaves the page, scrolled to `y`, for a row drawn from `top` to `bottom`: inside the view, clear of its edges.
fn jump(view: Bounds<Pixels>, y: Pixels, top: Pixels, bottom: Pixels) -> Pixels {
    let (lo, hi) = (view.top() + px(70.), view.bottom() - px(110.));
    if top < lo { (y + (lo - top)).min(px(0.)) } else if bottom > hi { (y - (bottom - hi)).min(px(0.)) } else { y }
}
/// An overlay on the picked line: when a key moved there, the page scrolls until the line is inside it, clear of the edges. `lines` has
/// scrolled already when it knew where the line is; this looks at where it was drawn, and draws again only when that was not the place.
fn seek_probe() -> AnyElement {
    canvas(|b: Bounds<Pixels>, window: &mut Window, _| {
        let found = NAV.with(|n| { let mut n = n.borrow_mut(); let from = n.from.take(); std::mem::take(&mut n.seek).then(|| (n.scroll.clone(), from)) });
        let Some((handle, from)) = found else { return };
        let mut o = handle.offset(); let now = o.y; let back = from.map_or(px(0.), |y| y - now);
        o.y = jump(handle.bounds(), now + back, b.top() + back, b.bottom() + back).max(-handle.max_offset().height);
        if (o.y - now).abs() < px(0.01) { return }
        SEEN.with(|s| s.borrow_mut().sought = f32::from(o.y - now));
        handle.set_offset(o); redraw(window);
    }, |_, _, _, _| ()).absolute().top_0().left_0().size_full().into_any_element()
}
/// Records the page's width (the bar spans it) for `fits_split`.
fn width_probe() -> AnyElement {
    canvas(|b: Bounds<Pixels>, window: &mut Window, _| {
        let w = f32::from(b.size.width);
        let changed = NAV.with(|n| { let mut n = n.borrow_mut(); let was = fits_split(n.width); n.width = w; was != fits_split(w) });
        if changed { window.refresh() }
    }, |_, _, _, _| ()).absolute().top_0().left_0().size_full().into_any_element()
}
fn set_mode(this: &mut Backplane, mode: &str) {
    // this device's choice, kept in its own settings; the hub hears it too (the session's other windows follow)
    MODE.with(|m| m.borrow_mut().0 = Some(mode.to_string()));
    if this.local.diff_mode != mode { this.local.diff_mode = mode.to_string(); this.local.save(); }
    let _ = this.tx.try_send(Command::Action("diff-mode".into(), mode.into()));
}
/// A key on the Diff page (the page has the focus from when it comes up, and after a press anywhere in it; script.rs `diff_key` presses one in the e2e):
/// j / k or the arrows a line down or up (Shift: pick the lines on the way), n / p the next or previous change, c or Enter a comment on
/// the picked lines, s stage them (unstage them in Staged; with one line picked, its whole change), u one column or two, Esc lets go.
/// Discard has no key: it asks first, and it is asked with the pointer. True when the key was the page's.
pub fn key(this: &mut Backplane, all: &[File], k: &str, shift: bool, window: Option<&mut Window>, cx: &mut Context<Backplane>) -> bool {
    let u = UI.with(|u| u.borrow().clone());
    let at = u.sel.as_ref().and_then(|s| all.iter().position(|f| f.name == s.file).map(|fi| (fi, s.b)));
    let hidden: std::cell::OnceCell<Vec<Vec<(usize, usize)>>> = Default::default();
    let shown = |fi: usize, i: usize| {
        !u.closed.contains(&all[fi].name) && !hidden.get_or_init(|| all.iter().map(|f| hidden_of(&u, f)).collect())[fi].iter().any(|(from, to)| *from <= i && i <= *to)
    };
    match k {
        "j" | "down" | "k" | "up" | "n" | "p" => {
            let down = matches!(k, "j" | "down" | "n"); let hunk = matches!(k, "n" | "p");
            let Some((fi, i)) = step(all, at, down, hunk, &shown) else { return true };
            ui(|u| match u.sel.as_mut().filter(|s| shift && !hunk && s.file == all[fi].name) { Some(s) => s.b = i, None => u.sel = Some(Sel { file: all[fi].name.clone(), a: i, b: i }) });
            NAV.with(|n| n.borrow_mut().seek = true);
        }
        "c" | "enter" => {
            let (Some(s), Some(window)) = (u.sel.as_ref(), window) else { return k == "c" };
            let Some(f) = all.iter().find(|f| f.name == s.file) else { return true };
            let Some((side, l0, l1)) = comment_anchor(&f.lines, s.a, s.b) else { return true };
            open_write(this, On::Lines { file: f.name.clone(), row: s.a.max(s.b), side: side.into(), l0, l1 }, String::new(), window, cx);
        }
        "s" => {
            let Some(s) = u.sel.as_ref() else { return true };
            let Some(f) = all.iter().find(|f| f.name == s.file) else { return true };
            // one line picked: the change it is in; more: those lines
            let value = if s.a == s.b {
                hunk_of(&f.lines, s.a).map(|h| &f.lines[h]).and_then(|h| h.a.iter().find(|a| *a != "discard").map(|a| hunk_value(a, &f.name, &h.h, &[])))
            } else {
                line_target(&f.lines, s.a, s.b).and_then(|(h, acts, lines)| acts.iter().find(|a| *a != "discard").map(|a| hunk_value(a, &f.name, &h, &lines)))
            };
            let Some(value) = value else { return true };
            let _ = this.tx.try_send(crate::whose::now("hunk", &value));
            ui(|u| u.sel = None);
        }
        "u" => { let split = MODE.with(|m| m.borrow().0.as_deref() == Some("split")); set_mode(this, if split { "unified" } else { "split" }) }
        "escape" => ui(|u| { u.sel = None; u.write = None }),
        _ => return false,
    }
    cx.notify();
    true
}
// (this device's mode, the hub's mode at the last frame): see `wraps`
thread_local! { static MODE: RefCell<(Option<String>, Option<String>)> = const { RefCell::new((None, None)) }; }
fn ui<R>(f: impl FnOnce(&mut Ui) -> R) -> R { UI.with(|u| f(&mut u.borrow_mut())) }

/// The comment box's field while one is open (the e2e types into it: script.rs `field` "dc").
pub fn write_input() -> Option<Entity<Composer>> { ui(|u| u.write.as_ref().map(|w| w.input.clone())) }
/// What the comment box sends (`dc`): a new comment on lines (`send`: now, not with the review), a reply, an edit. None with nothing written.
pub fn write_op(on: &On, text: &str, send: bool) -> Option<Value> {
    let text = text.trim();
    if text.is_empty() { return None }
    Some(match on {
        On::Lines { file, side, l0, l1, .. } => json!({"op": "add", "file": file, "side": side, "l0": l0, "l1": l1, "text": text, "send": send}),
        On::Reply(id) => json!({"op": "add", "parent": id, "text": text}),
        On::Edit(id) => json!({"op": "edit", "id": id, "text": text}),
    })
}
fn open_write(this: &mut Backplane, on: On, text: String, window: &mut Window, cx: &mut Context<Backplane>) {
    let light = this.light();
    let input = cx.new(|cx| { let mut c = Composer::with_context(cx, "AskInput"); c.light = light; /* i18n-ok: drawn through trs by the composer */ c.set_placeholder("Comment for the agent (Markdown)"); if !text.is_empty() { c.set(text, cx) } c });
    cx.subscribe(&input, |this, _, e: &ComposerEvent, cx| if matches!(e, ComposerEvent::Submit) { submit(this, false, cx) }).detach();
    window.focus(&input.focus_handle(cx));
    ui(|u| { u.write = Some(Write { on, input, of: crate::whose::drawn() }); u.drag = false });
    cx.notify();
}
fn submit(this: &mut Backplane, send: bool, cx: &mut Context<Backplane>) {
    let Some(w) = ui(|u| u.write.clone()) else { return };
    let Some(v) = write_op(&w.on, &w.input.read(cx).content, send) else { return };
    let _ = this.tx.try_send(crate::whose::press(&w.of, "dc", &v.to_string()));
    ui(|u| { u.write = None; u.sel = None });
    cx.notify();
}

// ---- the rows in view ----
// Every row used to be made and laid out on every frame (307 ms for one `j` at 1,000 rows). Now the page is planned first: what is on it, in
// order, and how tall each part is. The parts in view (and a few beyond both edges) are made; a run of the others is one empty box as tall as they
// are, so the page is as long as it was and every scroll offset means what it did. A height is known when the row surely fits on one line, or when
// the same row was laid out before at this width, text size and display scale; a row whose height is not known is made. The text of a row that is not made still
// goes to the registry (`timeline::line_undrawn`): a selection and its copy do not depend on what is drawn.
// Heights are in the display's pixels as the layout engine adds them up, before it rounds a row to where it stands (at 125% one header is 42 pixels
// here and 43 there). The engine places each row at the f32 sum of what is above it, in order; an empty box is as tall as brings that sum to
// the very number the rows it stands for would have (`boxes`), so no rounding error grows with the page and a row lands on the same pixel.

/// A part of the page. `usize`s are the file's index and the row's.
enum What<'a> { Head(usize), Confirm(String), Fold(usize, usize, usize), Hunk(usize, usize), Line(usize, usize), Pair(usize, Pair),
    Card(&'a Value, bool, Option<bool>), Bar(usize), Write(bool), Strays }
impl What<'_> {
    /// What the log calls it.
    fn name(&self) -> &'static str {
        match self { What::Head(_) => "file header", What::Confirm(_) => "question", What::Fold(..) => "fold", What::Hunk(..) => "hunk header", What::Line(..) => "line", What::Pair(..) => "pair of lines", // i18n-ok: the log's words
            What::Card(..) => "comment", What::Bar(_) => "bar", What::Write(_) => "comment box", What::Strays => "stray comments" } // i18n-ok: the log's words
    }
}
/// `h`: its height in the display's pixels when `known`, else the least it can be, and `most` the most. `key`: what its height is kept under. `keep`: made wherever it is (a comment, a box
/// being written in, the row a key is about to scroll to).
struct Part<'a> { what: What<'a>, key: u64, h: f32, most: f32, known: bool, keep: bool }
/// What the last frame's layout said. Heights are good for one width, text size, number of columns and display scale (`at`).
#[derive(Default)]
struct Seen { at: (u32, u32, bool, u32), scale: f32, width: f32, top: f32, below: f32, room: f32, heights: std::collections::HashMap<u64, f32>, advance: Option<f32>, wrong: bool, again: u8, /** how far a key's jump moved the page while this frame was laid out (`seek_probe`) */ sought: f32 }
thread_local! { static SEEN: RefCell<Seen> = RefCell::new(Seen::default()); }
/// The window's height and display scale (ui.rs, before the page is made): the pane is never taller, also in the frame that makes it so.
pub fn room(h: Pixels, scale: f32) { SEEN.with(|s| { let mut s = s.borrow_mut(); s.room = h.into(); s.scale = scale }) }
#[cfg(test)]
thread_local! { /// (rows and headers made in a frame, every part made regardless: the page as it was before)
    pub(crate) static MADE: std::cell::Cell<(usize, bool)> = const { std::cell::Cell::new((0, false)) }; }

fn hash(x: impl std::hash::Hash) -> u64 { use std::hash::{DefaultHasher, Hasher}; let mut h = DefaultHasher::new(); x.hash(&mut h); h.finish() }
/// `BACKPLANE_DIFF_ROWS=whole` in the window's environment: every row is made in every frame, as before (native/gpui/README.md).
fn told_whole() -> bool { static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new(); *OFF.get_or_init(|| std::env::var("BACKPLANE_DIFF_ROWS").is_ok_and(|v| v == "whole")) }
/// The one line of a run about a page that is made whole because a height was wrong; None until then.
static TOLD: std::sync::OnceLock<String> = std::sync::OnceLock::new();
/// Say it, the first time only: the kind of part, the height reckoned and the height it had in the display's pixels. Nothing of the diff's text.
fn tell(part: &str, reckoned: f32, had: f32, scale: f32) {
    if told_whole() { return }
    let line = json!({"diff_rows": "whole", "part": part, "reckoned": reckoned, "had": had, "text": crate::scale::s(), "scale": scale}).to_string();
    if TOLD.set(line).is_ok() { eprintln!("GPUI_LOG {}", TOLD.get().unwrap()) }
}
/// How many characters of the code's font surely fit in `room` px (one kept back for rounding).
fn columns(room: f32, advance: f32) -> usize { ((room / advance).floor() as usize).saturating_sub(1) }
/// Whether a text is one line where `cols` characters fit: only plain ASCII, each as wide as the next in the code's font.
fn one_line(t: &str, cols: usize) -> bool { t.len() <= cols && t.bytes().all(|b| (0x20..0x7f).contains(&b)) }
/// The parts to make, for a page scrolled so that `lo..hi` of it is to be there. A part after one of unknown height stands
/// somewhere between the least and the most of what is before it: it is left out when it starts below `hi` at the least, or ends above `lo` at the most.
fn in_view(parts: &[Part], lo: f32, hi: f32) -> Vec<bool> {
    let (mut least, mut most) = (0f32, 0f32);
    parts.iter().map(|p| {
        let made = p.keep || !p.known || !(least > hi || most + p.most < lo);
        least += p.h; most += p.most;
        made
    }).collect()
}
/// The heights (as a style has them) of the empty boxes that take the layout's sum from `from` to exactly `to`, both in the display's
/// pixels: one, and a sliver after it where no single f32 gets there.
fn boxes(from: f32, to: f32, scale: f32) -> Vec<f32> {
    let (mut out, mut at) = (vec![], from);
    while at < to && out.len() < 4 {
        let h = (to - at) / scale;
        let h = [h, h.next_up(), h.next_down()].into_iter().find(|h| at + h * scale == to).unwrap_or_else(|| { let mut h = h; while at + h * scale > to { h = h.next_down() } h });
        at += h * scale; out.push(h);
    }
    out
}
/// A child of the page, and its height as the layout engine has it.
struct Tall { el: AnyElement, out: std::rc::Rc<RefCell<Vec<f32>>> }
impl IntoElement for Tall { type Element = Self; fn into_element(self) -> Self { self } }
impl Element for Tall {
    type RequestLayoutState = LayoutId; type PrepaintState = ();
    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> { None }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, LayoutId) { let id = self.el.request_layout(window, cx); (id, id) }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, id: &mut LayoutId, window: &mut Window, cx: &mut App) {
        self.out.borrow_mut().push(window.unrounded_height(*id)); self.el.prepaint(window, cx);
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut LayoutId, _: &mut (), window: &mut Window, cx: &mut App) { self.el.paint(window, cx) }
}
/// The runs of unchanged lines of a file that are folded now.
fn hidden_of(u: &Ui, f: &File) -> Vec<(usize, usize)> { folds(&f.lines, 3, 4).into_iter().filter(|(from, _)| !u.opened.contains(&(f.name.clone(), *from))).collect() }

/// The page's parts, top to bottom, as many rows as `budget` lets.
fn plan<'a>(cx: &App, d: &Draw<'a>, all: &[File], seen: &Seen, budget: &mut usize) -> Vec<Part<'a>> {
    let mut out: Vec<Part<'a>> = vec![];
    let lh = f32::from(crate::scale::tpx(20.)).round() * seen.scale; let s = crate::scale::s();
    // the room for a line's text beside its numbers and sign: `unified_row` (and its note), `half`
    let cols = |room: f32| seen.advance.filter(|a| *a > 0. && seen.width > 0.).map_or(0, |a| columns(room, a));
    let (line_cols, note_cols, half_cols) = (cols(seen.width - 15. - 94. * s), cols(seen.width - 24.), cols((seen.width - 1.) / 2. - 11. - 54. * s));
    // a height by its key when it was seen, else `least`
    let part = |what: What<'a>, key: u64, least: f32, keep: bool| { let h = seen.heights.get(&key).copied(); Part { what, key, h: h.unwrap_or(least), most: h.unwrap_or(f32::INFINITY), known: h.is_some(), keep } };
    // the bar and the box for a new comment move with every key, before their height is known: no taller than so many lines (the box: its
    // buttons and title, and the text written in it, twenty letters to a line at the least)
    let small = |mut p: Part<'a>, lines: f32| { if !p.known { p.most = lines * lh } p };
    // a line's: one line of text, or what the same text took before
    let line = |what: What<'a>, one: bool, key: u64, keep: bool| if one { Part { what, key: 0, h: lh, most: lh, known: true, keep } } else { part(what, key, lh, keep) };
    let confirm = |f: &File, hunk: &str| d.confirm.is_object() && d.confirm["file"] == f.name.as_str() && st(d.confirm, "hunk") == hunk;
    let card = |c: &'a Value, outdated: bool, side: Option<bool>| {
        let id = c["id"].as_str().unwrap_or("");
        let writing = d.u.write.as_ref().is_some_and(|w| matches!(&w.on, On::Reply(i) | On::Edit(i) if i == id));
        part(What::Card(c, outdated, side), hash(("card", c.to_string(), outdated, writing, d.u.shown.contains(id))), 0., true)
    };
    for (fi, f) in all.iter().enumerate() {
        if *budget == 0 { break }
        let closed = d.u.closed.contains(&f.name);
        out.push(part(What::Head(fi), hash(("head", closed, f.from.is_empty(), &f.st, f.acts.len(), f.status == "deleted", f.binary)), 0., false));
        if confirm(f, "") { out.push(part(What::Confirm(f.name.clone()), hash(("confirm", st(d.confirm, "text"))), 0., true)) }
        if closed { continue }
        let hidden = hidden_of(&d.u, f);
        let fold_at = |at: usize| hidden.iter().find(|(from, to)| *from <= at && at <= *to).copied();
        // the line a key moved to is made wherever it is: it is what the page scrolls to (`seek_probe`)
        let picked = d.u.sel.as_ref().filter(|s| s.file == f.name);
        let at_key = |at: usize| picked.is_some_and(|s| s.b == at);
        let fold = |from: usize, to: usize| part(What::Fold(fi, from, to), hash(("fold", fold_words(from, to))), lh, false);
        let head = |at: usize, out: &mut Vec<Part<'a>>| {
            let r = &f.lines[at];
            out.push(part(What::Hunk(fi, at), hash(("hunk", header_parts(&r.t).1.is_empty(), &r.st, r.a.len())), 0., false));
            if !r.h.is_empty() && confirm(f, &r.h) { out.push(part(What::Confirm(r.h.clone()), hash(("confirm", st(d.confirm, "text"))), 0., true)) }
        };
        let row = |at: usize| { let r = &f.lines[at]; line(What::Line(fi, at), one_line(&r.t, if r.k == 3 { note_cols } else { line_cols }), hash(("line", r.k == 3, &r.t)), at_key(at)) };
        // what goes under a row: its comments, the picked lines' bar, the comment being written on it
        let under = |rows: &[usize], out: &mut Vec<Part<'a>>| {
            for at in rows { for id in &f.lines[*at].c { if let Some(c) = d.comment(id) { out.push(card(c, false, Some(c["side"] != "old"))) } } }
            for at in rows {
                if picked.is_some_and(|s| s.a.max(s.b) == *at) {
                    let writing = d.u.write.as_ref().is_some_and(|w| matches!(&w.on, On::Lines { file, .. } if *file == f.name));
                    if !writing { out.push(small(part(What::Bar(fi), hash(("bar", &f.name, picked.map(|s| (s.a, s.b)))), 0., true), 10.)) }
                }
                if let Some(On::Lines { side, .. }) = d.u.write.as_ref().map(|w| &w.on).filter(|on| matches!(on, On::Lines { file, row, .. } if *file == f.name && row == at)) { {
                    let text = d.u.write.as_ref().map_or("", |w| w.input.read(cx).content.as_ref());
                    out.push(small(part(What::Write(side != "old"), hash(("write", text)), 0., true), 20. + text.lines().count() as f32 * 2. + text.len() as f32 / 10.));
                } }
            }
        };
        if d.split {
            for p in pairs(&f.lines) {
                if *budget == 0 { break }
                let at = p.full.or(p.left).or(p.right).unwrap_or(0);
                if let Some((from, to)) = fold_at(at) { if at == from { out.push(fold(from, to)) } continue }
                *budget -= 1;
                match p.full {
                    Some(x) if f.lines[x].k == 4 => head(x, &mut out),
                    Some(x) => out.push(row(x)),
                    None => {
                        let t = |i: Option<usize>| i.map_or("", |i| f.lines[i].t.as_str());
                        let one = one_line(t(p.left), half_cols) && one_line(t(p.right), half_cols);
                        out.push(line(What::Pair(fi, p), one, hash(("pair", t(p.left), t(p.right))), p.left.into_iter().chain(p.right).any(at_key)));
                        let mut rows: Vec<usize> = p.left.into_iter().chain(p.right).collect(); rows.dedup();
                        under(&rows, &mut out);
                    }
                }
            }
        } else {
            for at in 0..f.lines.len() {
                if *budget == 0 { break }
                if let Some((from, to)) = fold_at(at) { if at == from { out.push(fold(from, to)) } continue }
                *budget -= 1;
                if f.lines[at].k == 4 { head(at, &mut out); continue }
                out.push(row(at));
                under(&[at], &mut out);
            }
        }
        // the comments whose lines are no longer in this file's diff
        for c in d.comments.iter().filter(|c| c["placed"] != true && c["file"] == f.name.as_str()) { out.push(card(c, true, None)) }
    }
    // and those on files that are no longer in the diff at all
    let mut strays = d.comments.iter().filter(|c| c["placed"] != true && !all.iter().any(|f| c["file"] == f.name.as_str())).peekable();
    if strays.peek().is_some() { out.push(part(What::Strays, hash("strays"), 0., true)) }
    out.extend(strays.map(|c| card(c, true, None)));
    out
}
/// A child of the page. `parts`: the parts it stands for (one that was made, or the run an empty box is for); of one that was made, `key`: what its height is
/// kept under (0: one line of text), `name`: what the log calls it, `held`: it may be left out at the height it was reckoned at, `over`: the room over it in rems.
struct Kid { parts: std::ops::Range<usize>, key: Option<u64>, name: &'static str, held: bool, over: f32 }
/// After the layout: the page's width and place, and the height of each part that was made. `hs`: the parts' heights as they were reckoned; `tall`: the
/// children's as they came out; the first child is a line of no height that marks the top.
fn learn(bounds: &[Bounds<Pixels>], kids: &[Kid], hs: &[f32], tall: &[f32], window: &mut Window) {
    let Some(mark) = bounds.first() else { return };
    let scroll = scroll_handle(); let view = scroll.bounds(); let (rem, z) = (f32::from(window.rem_size()), window.scale_factor());
    let again = SEEN.with(|s| {
        let mut s = s.borrow_mut();
        let (width, skipped) = (f32::from(mark.size.width), kids.iter().any(|k| k.key.is_none()));
        // drawn at another width or scale than it was planned for: what was left out has other heights now
        let moved = width != s.width || z != s.scale;
        if moved { (s.width, s.scale) = (width, z); (s.at.0, s.at.3) = (width.to_bits(), z.to_bits()); s.heights.clear(); s.wrong = false }
        let bottom = bounds.last().unwrap_or(mark).bottom();
        // where the engine put each child, and where it would have with every part made
        let (mut at, mut whole, mut off) = (0f32, 0f32, false);
        for (kid, h) in kids.iter().zip(tall) {
            off |= kid.key.is_some() && at != whole;
            let h = kid.over * rem * z + h; at += h;
            let Some(key) = kid.key else { whole = hs[kid.parts.clone()].iter().fold(whole, |a, h| a + h); continue };
            whole += h;
            // a row that is not as tall as it was said to be, one that may be left out: this page is made whole from now on. (The same row has the
            // same height to the last bit, wherever it stands: the engine measures it before it places it.)
            if !moved && kid.held && h != hs[kid.parts.start] { s.wrong = true; tell(kid.name, hs[kid.parts.start], h, z) }
            if key != 0 { s.heights.insert(key, h); }
        }
        off |= at != whole;
        // (this frame was laid out before a jump in it moved the offset)
        s.top = f32::from(mark.top() - view.top() - scroll.offset().y) + std::mem::take(&mut s.sought);
        s.below = (f32::from(scroll.max_offset().height + view.size.height) - s.top - f32::from(bottom - mark.top())).max(0.);
        // an empty box in view: the page was scrolled or resized under this frame. Or a part was made that is taller than the least it was reckoned
        // at, so the boxes after it were cut for another sum
        let gap = off || bounds[1..].iter().zip(kids).any(|(b, kid)| kid.key.is_none() && b.bottom() > view.top() && b.top() < view.bottom());
        s.again = if skipped && gap { s.again + 1 } else { 0 };
        if s.again > 2 { s.wrong = true; s.again = 0; tell("empty box in view", whole, at, z) } // i18n-ok: the log's words
        skipped && (moved || gap || s.wrong)
    });
    if again { redraw(window) }
}

// ---- drawing ----

#[derive(Clone, Copy, PartialEq)]
enum Tone { Plain, On, Accent, Bad, /** what loses work, before it is asked: as quiet as its neighbours until the pointer is on it */ Quiet }
fn pill(light: bool, id: String, label: String, tone: Tone) -> Stateful<Div> {
    let c = |n: &str| theme::color(light, n);
    // (the e2e's pointer presses a control at its drawn rectangle: `dv:<id>`)
    let probe = crate::art::rects_on().then(|| crate::art::probe_rect(format!("dv:{id}")));
    let d = div().id(SharedString::from(id)).h(crate::scale::tpx(20.)).px_2().flex().flex_none().items_center().whitespace_nowrap()
        .text_size(crate::scale::tpx(11.5)).cursor_pointer().border_1().child(label).when_some(probe, |d, p| d.relative().child(p));
    match tone {
        Tone::Plain => d.border_color(c("line")).text_color(c("dim")).hover(move |s| s.bg(c("raise")).text_color(c("text"))),
        Tone::On => d.bg(viewer::active_tint_bg(light)).border_color(viewer::active_tint_border(light)).text_color(c("accent")).font_weight(FontWeight::MEDIUM),
        Tone::Accent => d.bg(c("accent")).border_color(c("accent")).text_color(c("on-accent")).font_weight(FontWeight::MEDIUM),
        Tone::Bad => { let mut soft = c("bad"); soft.a = 0.14; d.border_color(c("bad")).text_color(c("bad")).hover(move |s| s.bg(soft)) }
        Tone::Quiet => { let mut soft = c("bad"); soft.a = 0.14; d.border_color(c("line")).text_color(c("dim")).hover(move |s| s.bg(soft).border_color(c("bad")).text_color(c("bad"))) }
    }
}
/// A button that sends an action to the hub (and lets go of the picked lines: the page that comes back has other rows).
fn hub(cx: &mut Context<Backplane>, light: bool, id: String, label: String, tone: Tone, action: &'static str, value: String) -> AnyElement {
    let of = crate::whose::drawn();
    pill(light, id, label, tone).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
        let _ = this.tx.try_send(crate::whose::press(&of, action, &value));
        if action == "hunk" || action == "hunk-yes" { ui(|u| u.sel = None) }
        cx.notify();
    })).into_any_element()
}
/// A button for what only this window keeps.
fn local(cx: &mut Context<Backplane>, light: bool, id: String, label: String, tone: Tone, f: impl Fn(&mut Backplane, &mut Window, &mut Context<Backplane>) + 'static) -> AnyElement {
    pill(light, id, label, tone).on_click(cx.listener(move |this, _: &ClickEvent, window, cx| { f(this, window, cx); cx.notify(); })).into_any_element()
}
fn tint(light: bool, name: &str, a: f32) -> Rgba { let mut c = theme::color(light, name); c.a = a; c }
fn chip(light: bool, label: String, tone: &str) -> Div {
    div().px_1().flex_none().whitespace_nowrap().text_size(crate::scale::tpx(10.5)).border_1().border_color(tint(light, tone, 0.55)).text_color(theme::color(light, tone)).child(label)
}
fn hunk_value(action: &str, file: &str, hunk: &str, lines: &[u64]) -> String {
    let mut v = json!({"action": action, "file": file, "hunk": hunk});
    if !lines.is_empty() { v["lines"] = json!(lines) }
    v.to_string()
}

/// The page's keys, said where they are always on show (under the bar, which stays put while the lines scroll).
pub fn keys_hint(light: bool) -> AnyElement {
    div().px_3().py(px(2.)).border_b_1().border_color(theme::color(light, "line")).text_size(crate::scale::tpx(11.)).text_color(theme::color(light, "faint")).whitespace_nowrap().overflow_hidden()
        .child(trs("j / k line · n / p change · Shift picks more · c comment · s stage · u one or two columns · Esc clear")).into_any_element()
}
/// The page's own bar, under the pane's header: the scope (since the thread began, unstaged, staged), one column or two, how much context,
/// the last Discard's Undo, and the review that waits to be sent.
pub fn bar(cx: &mut Context<Backplane>, light: bool, diff: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut row = crate::ui::action_row().gap_1().px_3().py_1().border_b_1().border_color(c("line"));
    let scope = st(diff, "scope");
    for s in diff["scopes"].as_array().into_iter().flatten() {
        let id = st(s, "id");
        let label = match s["n"].as_u64() { Some(n) => format!("{} {}", trs(&st(s, "label")), n), None => trs(&st(s, "label")) };
        row = row.child(hub(cx, light, format!("diff-scope-{id}"), label, if id == scope { Tone::On } else { Tone::Plain }, "diff-scope", id));
    }
    row = row.child(div().w(px(8.)));
    let split = wraps(diff);
    for (mode, label, on) in [("unified", trs("Unified"), !split), ("split", trs("Split"), split)] {
        row = row.child(local(cx, light, format!("diff-mode-{mode}"), label, if on { Tone::On } else { Tone::Plain }, move |this, _, _| set_mode(this, mode)));
    }
    // two columns were asked for and the page is too narrow for them: it says why it shows one
    if !split && wants_split(diff) { row = row.child(div().flex_none().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs("Two columns need a wider pane"))); }
    row = row.child(div().w(px(8.)));
    let ctx = diff["context"].as_u64().unwrap_or(3);
    let shown = if ctx > 25 { trs("Whole file") } else { format!("{} {}", trs("Context"), ctx) };
    row = row.child(hub(cx, light, "diff-context".into(), shown, Tone::Plain, "diff-context", next_context(ctx).to_string()));
    row = row.child(div().flex_1());
    let undo = st(diff, "undo");
    if !undo.is_empty() { row = row.child(hub(cx, light, "diff-undo".into(), format!("{}: {}", trs("Undo"), undo), Tone::Plain, "hunk", hunk_value("undo", "", "", &[]))); }
    let held = diff["held"].as_u64().unwrap_or(0);
    if held > 0 { row = row.child(hub(cx, light, "diff-send-review".into(), format!("{} · {}", trs("Send review"), held), Tone::Accent, "dc-send", String::new())); }
    row.relative().child(width_probe()).into_any_element()
}

/// What the rows are drawn with: the frame's copy of what the person points at, and the page's comments by id.
struct Draw<'a> { light: bool, split: bool, u: Ui, comments: &'a [Value], confirm: &'a Value }
impl<'a> Draw<'a> {
    fn c(&self, n: &str) -> Rgba { theme::color(self.light, n) }
    fn comment(&self, id: &str) -> Option<&'a Value> { self.comments.iter().find(|c| c["id"] == id) }
    fn picked(&self, file: &str, at: usize) -> bool { self.u.sel.as_ref().is_some_and(|s| s.file == file && s.a.min(s.b) <= at && at <= s.a.max(s.b)) }
}

/// A line's text in the hub's colours, selectable as the file view's.
fn code(reg: &Reg, light: bool, r: &Row) -> AnyElement {
    if r.g.is_empty() { return timeline::line_text(reg, light, r.t.clone(), "") }
    let base: Hsla = theme::color(light, "text").into();
    let shade: Hsla = tint(light, if r.k == 2 { "bad" } else { "ok" }, 0.30).into();
    let paint = r.g.iter().map(|(cls, text)| { let (tok, changed) = run_tone(*cls); (text.len(), tok.map_or(base, |t| syntax::color(t, light)), (changed && r.k != 0).then_some(shade)) }).collect();
    timeline::code_line(reg, light, r.t.clone(), paint)
}
/// A number in the gutter: a press picks its line, a drag or a Shift press the lines to it.
fn gutter(cx: &mut Context<Backplane>, d: &Draw, file: &str, at: usize, num: &str, old: bool) -> AnyElement {
    let picked = d.picked(file, at);
    let probe = crate::art::rects_on().then(|| crate::art::probe_rect(format!("dv:{}:{file}:{at}", if old { "o" } else { "n" })));
    let (f, f2) = (file.to_string(), file.to_string());
    let (raise, accent) = (d.c("raise"), d.c("accent"));
    div().w(crate::scale::tpx(40.)).flex_none().flex().justify_end().pr_1().cursor_pointer().font(crate::art::mono_font())
        .text_color(if picked { accent } else { d.c("faint") }).hover(move |s| s.bg(raise).text_color(accent))
        .on_mouse_down(MouseButton::Left, cx.listener(move |_, e: &MouseDownEvent, _, cx| {
            ui(|u| {
                match u.sel.as_mut().filter(|s| e.modifiers.shift && s.file == f) { Some(s) => s.b = at, None => u.sel = Some(Sel { file: f.clone(), a: at, b: at }) }
                u.drag = true;
            });
            cx.stop_propagation(); cx.notify();
        }))
        .on_mouse_move(cx.listener(move |_, e: &MouseMoveEvent, _, cx| {
            let moved = ui(|u| {
                if e.pressed_button != Some(MouseButton::Left) { u.drag = false; return false }
                if !u.drag { return false }
                match u.sel.as_mut().filter(|s| s.file == f2 && s.b != at) { Some(s) => { s.b = at; true } None => false }
            });
            if moved { cx.notify() }
        }))
        .child(num.to_string()).when_some(probe, |d, p| d.relative().child(p))
        .when(d.u.sel.as_ref().is_some_and(|s| s.file == file && s.b == at), |d| d.relative().child(seek_probe())).into_any_element()
}
fn row_tint(d: &Draw, k: u32, picked: bool) -> Option<Rgba> {
    if picked { return Some(tint(d.light, "accent", 0.16)) }
    match k { 1 => Some(tint(d.light, "ok", 0.13)), 2 => Some(tint(d.light, "bad", 0.13)), _ => None }
}
fn staged_bar(d: &Draw, on: bool) -> Div { div().w(px(3.)).flex_none().when(on, |b| b.bg(d.c("ok"))) }

/// One line across the page: both numbers, the sign, the text wrapped to the page (a long line's changed end is on show, not past the edge).
fn unified_row(cx: &mut Context<Backplane>, reg: &Reg, d: &Draw, file: &str, at: usize, r: &Row) -> AnyElement {
    made();
    let mut el = div().flex();
    if let Some(b) = row_tint(d, r.k, d.picked(file, at)) { el = el.bg(b) }
    if r.k == 3 { return el.px_3().text_color(d.c("faint")).font(crate::art::mono_font()).child(timeline::line_text(reg, d.light, r.t.clone(), "")).into_any_element() }
    el.child(staged_bar(d, r.s)).child(gutter(cx, d, file, at, &r.o, true)).child(gutter(cx, d, file, at, &r.n, false))
        .child(div().w(crate::scale::tpx(14.)).flex_none().font(crate::art::mono_font()).text_color(d.c("dim")).child(viewer::diff_sign(r.k)))
        .child(div().flex_1().min_w_0().pr_3().font(crate::art::mono_font()).child(code(reg, d.light, r))).into_any_element()
}
/// One side of the two-column row: the side's number, the sign, the text wrapped to the column.
fn half(cx: &mut Context<Backplane>, reg: &Reg, d: &Draw, file: &str, at: Option<usize>, lines: &[Row], old: bool) -> AnyElement {
    let mut el = div().flex_1().min_w_0().flex();
    let Some(at) = at else { return el.bg(tint(d.light, "raise", 0.5)).into_any_element() };
    let r = &lines[at];
    // context is one row on both sides: picked on either, it is picked
    if let Some(b) = row_tint(d, r.k, d.picked(file, at)) { el = el.bg(b) }
    el.child(staged_bar(d, r.s)).child(gutter(cx, d, file, at, if old { &r.o } else { &r.n }, old))
        .child(div().w(crate::scale::tpx(14.)).flex_none().font(crate::art::mono_font()).text_color(d.c("dim")).child(viewer::diff_sign(r.k)))
        .child(div().flex_1().min_w_0().pr_2().font(crate::art::mono_font()).child(code(reg, d.light, r))).into_any_element()
}

fn confirm_bar(cx: &mut Context<Backplane>, d: &Draw, key: &str) -> AnyElement {
    let yes = trs("Discard");
    div().flex().flex_wrap().items_center().gap_2().px_3().py_1().bg(tint(d.light, "bad", 0.10)).border_y_1().border_color(d.c("bad")).text_size(crate::scale::tpx(12.))
        .child(div().w(px(620.)).max_w_full().whitespace_normal().text_color(d.c("text")).child(trs(&st(d.confirm, "text"))))
        .child(div().w_full().h(px(0.)))
        .child(hub(cx, d.light, format!("hunk-yes-{key}"), yes, Tone::Bad, "hunk-yes", String::new()))
        .child(hub(cx, d.light, format!("hunk-no-{key}"), trs("Cancel"), Tone::Plain, "hunk-no", String::new())).into_any_element()
}
fn staged_chip(d: &Draw, st: &str) -> Option<Div> {
    match st { "all" => Some(chip(d.light, trs("Staged"), "ok")), "some" => Some(chip(d.light, trs("Partly staged"), "accent")), _ => None }
}
/// A hunk's header: its range, what follows it, how much is staged, and what may be done to it.
fn hunk_head(cx: &mut Context<Backplane>, reg: &Reg, d: &Draw, f: &File, r: &Row) -> AnyElement {
    made();
    let (range, context) = header_parts(&r.t);
    let mut el = div().flex().items_center().gap_2().px_3().py(px(1.)).bg(tint(d.light, "accent", 0.07)).border_y_1().border_color(d.c("line"))
        .child(div().flex_none().whitespace_nowrap().font(crate::art::mono_font()).text_color(d.c("accent")).child(timeline::line_text(reg, d.light, range.to_string(), "")));
    if !context.is_empty() { el = el.child(div().flex_none().whitespace_nowrap().font(crate::art::mono_font()).text_color(d.c("dim")).child(timeline::line_text(reg, d.light, context.to_string(), ""))) }
    el = el.children(staged_chip(d, &r.st));
    for a in &r.a {
        let tone = if a == "discard" { Tone::Quiet } else { Tone::Plain };
        el = el.child(hub(cx, d.light, format!("hunk-{a}-{}", r.h), trs(act_label(a, 0)), tone, "hunk", hunk_value(a, &f.name, &r.h, &[])));
    }
    el.into_any_element()
}
/// Under the last picked row: where the lines are, and what may be done with them.
fn sel_bar(cx: &mut Context<Backplane>, d: &Draw, f: &File, s: &Sel) -> Option<AnyElement> {
    let anchor = comment_anchor(&f.lines, s.a, s.b);
    let target = line_target(&f.lines, s.a, s.b);
    if anchor.is_none() && target.is_none() { return None }
    let mut el = div().flex().flex_wrap().items_center().gap_1().px_3().py_1().bg(tint(d.light, "accent", 0.10)).border_y_1().border_color(d.c("accent")).text_size(crate::scale::tpx(12.));
    if let Some((side, l0, l1)) = anchor {
        el = el.child(div().flex_none().mr_1().font(crate::art::mono_font()).text_color(d.c("text")).child(place(&f.name, (side, l0, l1))));
        let on = On::Lines { file: f.name.clone(), row: s.a.max(s.b), side: side.into(), l0, l1 };
        el = el.child(local(cx, d.light, "diff-sel-comment".into(), trs("Comment"), Tone::Accent, move |this, w, cx| open_write(this, on.clone(), String::new(), w, cx)));
    }
    if let Some((hunk, acts, lines)) = target {
        for a in acts {
            let tone = if a == "discard" { Tone::Quiet } else { Tone::Plain };
            el = el.child(hub(cx, d.light, format!("diff-sel-{a}"), trs(act_label(&a, 1)), tone, "hunk", hunk_value(&a, &f.name, &hunk, &lines)));
        }
    }
    Some(el.child(local(cx, d.light, "diff-sel-clear".into(), trs("Clear"), Tone::Plain, |_, _, _| ui(|u| u.sel = None))).into_any_element())
}
/// The box a comment is written in: Enter adds it to the review that waits (or saves a reply or an edit), Send now posts it alone, Esc cancels.
fn write_box(cx: &mut Context<Backplane>, d: &Draw, w: &Write) -> AnyElement {
    let focus = w.input.focus_handle(cx);
    let (title, go, hint) = match &w.on {
        On::Lines { file, side, l0, l1, .. } => (place(file, (side.as_str(), *l0, *l1)), trs("Add to review"), trs("Enter adds it to the review · Shift+Enter a new line · Esc cancels")),
        On::Reply(_) => (trs("Reply"), trs("Reply"), trs("Enter posts the reply · Esc cancels")),
        On::Edit(_) => (trs("Edit comment"), trs("Save"), trs("Enter saves · Esc cancels")),
    };
    let lines = matches!(w.on, On::Lines { .. });
    let mut acts = div().flex().flex_wrap().items_center().gap_1()
        .child(local(cx, d.light, "diff-write-add".into(), go, Tone::Accent, |this, _, cx| submit(this, false, cx)));
    if lines { acts = acts.child(local(cx, d.light, "diff-write-send".into(), trs("Send now"), Tone::Plain, |this, _, cx| submit(this, true, cx))) }
    acts = acts.child(local(cx, d.light, "diff-write-cancel".into(), trs("Cancel"), Tone::Plain, |_, _, _| ui(|u| u.write = None)))
        .child(div().ml_1().text_size(crate::scale::tpx(11.)).text_color(d.c("faint")).child(hint));
    div().id("diff-write").key_context("DiffComment") /* i18n-ok: a key context */ .w(px(620.)).max_w_full().mx_3().my_1().p_2().flex().flex_col().gap_1().bg(d.c("panel")).border_1().border_color(d.c("accent"))
        .text_size(crate::scale::tpx(12.)).text_color(d.c("text"))
        .on_action(cx.listener(|_, _: &crate::ClosePopup, _, cx| { ui(|u| u.write = None); cx.notify(); }))
        .on_mouse_down(MouseButton::Left, move |_, window, cx| { window.focus(&focus); cx.stop_propagation(); })
        .child(div().font(crate::art::mono_font()).text_color(d.c("dim")).child(title))
        .child(div().min_h(crate::scale::tpx(52.)).px_2().py_1().bg(d.c("bg")).border_1().border_color(d.c("line")).text_size(crate::scale::tpx(13.)).child(w.input.clone()))
        .child(acts).into_any_element()
}
fn who(by: &str) -> String { match by { "" | "person" | "you" => trs("You"), "agent" => trs("Agent"), other => other.to_string() } }
fn words(cx: &mut Context<Backplane>, reg: &Reg, d: &Draw, v: &Value, key: &str) -> Div {
    let mut body = div().flex().flex_col().gap_1().min_w_0();
    match v["blocks"].as_array().filter(|b| !b.is_empty()) {
        Some(nodes) => for el in timeline::blocks(cx, reg, d.light, &md::parse(nodes), key) { body = body.child(el) },
        None => body = body.child(timeline::line_text(reg, d.light, st(v, "text"), "")),
    }
    body
}
/// A comment on its line: who wrote it, where, whether it waits in the review, was sent or is resolved; its replies; what may be done.
fn card(cx: &mut Context<Backplane>, reg: &Reg, d: &Draw, c: &Value, outdated: bool) -> AnyElement {
    let id = st(c, "id");
    let state = st(c, "state");
    let (label, tone) = match state.as_str() { "held" => (trs("Pending"), "accent"), "resolved" => (trs("Resolved"), "dim"), _ => (trs("Sent"), "ok") };
    let mut head = div().flex().flex_wrap().items_center().gap_2().text_size(crate::scale::tpx(11.5))
        .child(div().text_color(d.c("text")).font_weight(FontWeight::MEDIUM).child(who(&st(c, "by"))))
        .child(div().font(crate::art::mono_font()).text_color(d.c("dim")).child(st(c, "place")))
        .child(chip(d.light, label, tone));
    if outdated { head = head.child(chip(d.light, trs("Outdated"), "dim")) }
    let mut el = div().w(px(620.)).max_w_full().mx_3().my_1().p_2().flex().flex_col().gap_1().bg(d.c("panel")).border_1().border_color(d.c("line")).border_l_2()
        .text_size(crate::scale::tpx(13.)).text_color(d.c("text"));
    el = el.border_color(match state.as_str() { "held" => d.c("accent"), "resolved" => d.c("line"), _ => d.c("ok") });
    let folded = state == "resolved" && !d.u.shown.contains(&id);
    if folded {
        let (i2, first) = (id.clone(), st(c, "text").lines().next().unwrap_or("").to_string());
        head = head.child(div().flex_1().min_w_0().truncate().text_color(d.c("dim")).child(first))
            .child(local(cx, d.light, format!("dc-show-{id}"), trs("Show"), Tone::Plain, move |_, _, _| ui(|u| { u.shown.insert(i2.clone()); })));
        return el.child(head).into_any_element()
    }
    el = el.child(head);
    // a comment whose lines left the diff keeps the lines it was written on
    if outdated && !st(c, "snip").is_empty() {
        let mut snip = div().flex().flex_col().px_2().py_1().bg(d.c("bg")).font(crate::art::mono_font()).text_size(crate::scale::tpx(11.5)).text_color(d.c("dim")).overflow_hidden();
        for l in st(c, "snip").lines().take(8) { snip = snip.child(div().whitespace_nowrap().child(timeline::line_text(reg, d.light, l.to_string(), ""))) }
        el = el.child(snip);
    }
    el = el.child(words(cx, reg, d, c, &format!("dc-{id}")));
    for r in c["replies"].as_array().into_iter().flatten() {
        el = el.child(div().pl_3().border_l_1().border_color(d.c("line")).flex().flex_col().gap_1()
            .child(div().text_size(crate::scale::tpx(11.5)).text_color(d.c("dim")).child(who(&st(r, "by"))))
            .child(words(cx, reg, d, r, &format!("dc-{id}-{}", st(r, "id")))));
    }
    let op = |name: &str| json!({"op": name, "id": id}).to_string();
    let mut acts = div().flex().flex_wrap().items_center().gap_1();
    let i2 = id.clone();
    acts = acts.child(local(cx, d.light, format!("dc-reply-{id}"), trs("Reply"), Tone::Plain, move |this, w, cx| open_write(this, On::Reply(i2.clone()), String::new(), w, cx)));
    if state == "held" {
        let (i3, text) = (id.clone(), st(c, "text"));
        acts = acts.child(local(cx, d.light, format!("dc-edit-{id}"), trs("Edit"), Tone::Plain, move |this, w, cx| open_write(this, On::Edit(i3.clone()), text.clone(), w, cx)))
            .child(hub(cx, d.light, format!("dc-send-{id}"), trs("Send now"), Tone::Plain, "dc", json!({"op": "send", "ids": [id]}).to_string()));
    }
    acts = acts.child(if state == "resolved" { hub(cx, d.light, format!("dc-reopen-{id}"), trs("Reopen"), Tone::Plain, "dc", op("reopen")) }
        else { hub(cx, d.light, format!("dc-resolve-{id}"), trs("Resolve"), Tone::Plain, "dc", op("resolve")) })
        .child(hub(cx, d.light, format!("dc-drop-{id}"), trs("Delete"), Tone::Quiet, "dc", op("drop")));
    el = el.child(acts);
    if let Some(w) = d.u.write.as_ref().filter(|w| matches!(&w.on, On::Reply(i) | On::Edit(i) if *i == id)) { el = el.child(write_box(cx, d, w)) }
    el.into_any_element()
}
/// In two columns a comment sits under the column it was written on (new lines: the right one), the other column left empty beside it.
fn on_side(d: &Draw, new: bool, el: AnyElement) -> AnyElement {
    if !d.split { return el }
    let (card, gap) = (div().flex_1().min_w_0().child(el), div().flex_1().min_w_0());
    let line = div().w(px(1.)).flex_none();
    if new { div().flex().child(gap).child(line).child(card).into_any_element() } else { div().flex().child(card).child(line).child(gap).into_any_element() }
}
fn fold_row(cx: &mut Context<Backplane>, d: &Draw, file: &str, from: usize, to: usize) -> AnyElement {
    let f = file.to_string();
    let (raise, text) = (d.c("raise"), d.c("text"));
    made();
    div().id(SharedString::from(format!("diff-fold-{file}-{from}"))).flex().items_center().gap_2().px_3().py(px(1.)).cursor_pointer().text_size(crate::scale::tpx(11.5)).text_color(d.c("dim")).bg(tint(d.light, "raise", 0.6))
        .hover(move |s| s.bg(raise).text_color(text))
        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| { ui(|u| { u.opened.insert((f.clone(), from)); }); cx.notify(); }))
        .child(fold_words(from, to)).into_any_element()
}
fn fold_words(from: usize, to: usize) -> String { format!("⋯ {} {}", to + 1 - from, trs("unchanged lines")) }
/// The width of a character of the code's font at the size the lines are drawn in, when each has the same.
fn mono_advance(cx: &App) -> Option<f32> {
    let ts = cx.text_system(); let id = ts.resolve_font(&crate::art::mono_font());
    let w = |c: char| ts.advance(id, crate::scale::tpx(12.), c).ok().map(|s| f32::from(s.width));
    let a = w('m')?;
    ['i', 'W', ' ', '.', '@'].into_iter().all(|c| w(c).is_some_and(|b| (a - b).abs() < 0.001)).then_some(a)
}
#[cfg(test)] fn whole_for_test() -> bool { MADE.with(|m| m.get().1) }
#[cfg(not(test))] const fn whole_for_test() -> bool { false }
/// Counts a row or header made in this frame (the tests hold it to the rows in view).
fn made() { #[cfg(test)] MADE.with(|m| m.set((m.get().0 + 1, m.get().1))) }
fn status_letter(status: &str) -> (&'static str, &'static str) {
    match status { "added" => ("A", "ok"), "deleted" => ("D", "bad"), "renamed" => ("R", "accent"), "copied" => ("C", "accent"), _ => ("M", "accent") } // i18n-ok: git's status letters
}
/// The line an editor opens a changed file at: its first added line, else where its first removed line was, else 1.
fn first_changed(lines: &[Row]) -> u32 {
    let num = |s: &str| s.trim().parse::<u32>().ok().filter(|n| *n > 0);
    lines.iter().find(|r| r.k == 1).and_then(|r| num(&r.n)).or_else(|| lines.iter().find(|r| r.k == 2).and_then(|r| num(&r.o))).unwrap_or(1)
}
fn file_head(cx: &mut Context<Backplane>, reg: &Reg, d: &Draw, f: &File) -> AnyElement {
    made();
    let closed = d.u.closed.contains(&f.name);
    let (letter, tone) = status_letter(&f.status);
    let name = f.name.clone();
    let mut el = div().flex().items_center().gap_2().px_3().py_1().mt_1().bg(d.c("raise")).border_y_1().border_color(d.c("line"))
        .child(div().id(SharedString::from(format!("diff-file-{}", f.name))).w(crate::scale::tpx(14.)).flex_none().cursor_pointer().text_color(d.c("dim")).child(if closed { "▸" } else { "▾" })
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| { ui(|u| if !u.closed.remove(&name) { u.closed.insert(name.clone()); }); cx.notify(); })))
        .child(div().w(crate::scale::tpx(14.)).flex_none().font(crate::art::mono_font()).font_weight(FontWeight::MEDIUM).text_color(d.c(tone)).child(letter))
        .child(div().flex_none().whitespace_nowrap().child(timeline::line_text(reg, d.light, f.name.clone(), "")));
    if !f.from.is_empty() { el = el.child(div().flex_none().whitespace_nowrap().text_color(d.c("dim")).child(format!("← {}", f.from))) }
    el = el.child(div().flex_none().font(crate::art::mono_font()).text_color(d.c("ok")).child(format!("+{}", f.add)))
        .child(div().flex_none().font(crate::art::mono_font()).text_color(d.c("bad")).child(format!("−{}", f.del)))
        .children(staged_chip(d, &f.st));
    for a in &f.acts {
        let tone = if a == "discard" { Tone::Quiet } else { Tone::Plain };
        el = el.child(hub(cx, d.light, format!("file-{a}-{}", f.name), trs(act_label(a, 2)), tone, "hunk", hunk_value(a, &f.name, "", &[])));
    }
    // the file in the person's editor, at its first changed line (a deleted file has none to open)
    if f.status != "deleted" && !f.binary { el = el.child(super::filesui::editor_button(cx, d.light, f.name.clone(), first_changed(&f.lines), 1, true)) }
    el.into_any_element()
}

/// The page's files and lines. `budget`: the rows this frame may still draw (viewer.rs MAX_ROWS); false when it ran out.
pub fn lines(cx: &mut Context<Backplane>, reg: &Reg, light: bool, diff: &Value, budget: &mut usize) -> AnyElement {
    let none = vec![];
    let d = Draw { light, split: wraps(diff), u: UI.with(|u| u.borrow().clone()), comments: diff["comments"].as_array().unwrap_or(&none), confirm: &diff["confirm"] };
    let all = std::rc::Rc::new(files(diff));
    let (parts, view, z) = SEEN.with(|s| {
        let mut s = s.borrow_mut();
        // the width the page had, else its bar's (it spans the page and is drawn before there is a line to show)
        if s.width <= 0. { s.width = NAV.with(|n| n.borrow().width) }
        let at = (s.width.to_bits(), crate::scale::s().to_bits(), d.split, s.scale.to_bits());
        if s.at != at { s.at = at; s.heights.clear(); s.wrong = false; s.advance = mono_advance(cx) }
        if s.heights.len() > 20_000 { s.heights.clear() }
        let parts = plan(cx, &d, &all, &s, budget);
        // where the page will be scrolled to: the offset, no further than its end (which the layout sees to, after this)
        let scroll = scroll_handle(); let view = f32::from(scroll.bounds().size.height); let z = s.scale;
        // a key moved to a line whose place is known: the page is scrolled there before it is laid out, not in a second frame (`seek_probe` looks)
        if view > 0. && NAV.with(|n| n.borrow().seek) {
            let to = parts.iter().position(|p| p.keep && matches!(p.what, What::Line(..) | What::Pair(..))).filter(|i| parts[..=*i].iter().all(|p| p.known));
            if let Some(i) = to {
                let at = parts[..i].iter().fold(0f32, |a, p| a + p.h);
                let mut o = scroll.offset(); o.y = o.y.clamp(-scroll.max_offset().height, px(0.));
                let top = scroll.bounds().top() + px(s.top + at.round() / z) + o.y;
                NAV.with(|n| n.borrow_mut().from = Some(o.y));
                o.y = jump(scroll.bounds(), o.y, top, top + px(((at + parts[i].h).round() - at.round()) / z));
                scroll.set_offset(o);
            }
        }
        let total = parts.iter().map(|p| p.h).sum::<f32>() / z;
        let end = if view > 0. { (s.top + total + s.below - s.room.max(view)).max(0.) } else { 0. };
        let off = (-f32::from(scroll.offset().y)).max(0.); // (a wheel may turn past the top)
        // a drag reads the rows beyond the pane's edges too, wherever the pointer goes
        let beyond = if reg.borrow().dragging { 4. * s.room } else { 200. };
        let (lo, hi) = (off.min(end) - s.top - beyond, off - s.top + s.room.max(view) + beyond);
        // whole: when it is asked for, before anything is known of the window, when a line did not have the height it was said to have, at a text size whose
        // lines are no whole number of pixels
        let lh = f32::from(crate::scale::tpx(20.));
        let whole = told_whole() || s.room <= 0. || s.wrong || (lh - lh.round()).abs() > 0.001 || cfg!(test) && whole_for_test();
        let view = if whole { vec![true; parts.len()] } else { in_view(&parts, lo * z, hi * z) };
        (parts, view, z)
    });
    let mut out: Vec<AnyElement> = vec![div().h(px(0.)).flex_none().into_any_element()];
    let mut kids: Vec<Kid> = vec![];
    let mut hs: Vec<f32> = parts.iter().map(|p| p.h).collect();
    let tall = std::rc::Rc::new(RefCell::new(vec![]));
    // the layout's sum so far, and where the run of parts that are not made began: its sum there and its first part
    let (mut sum, mut gap) = (0f32, None::<(f32, usize)>);
    let empty = |gap: &mut Option<(f32, usize)>, sum: f32, i: usize, out: &mut Vec<AnyElement>, kids: &mut Vec<Kid>| if let Some((from, first)) = gap.take() {
        // (a sliver after the box stands for no part of its own)
        for (n, h) in boxes(from, sum, z).into_iter().enumerate() {
            out.push(Tall { el: div().h(px(h)).flex_none().into_any_element(), out: tall.clone() }.into_any_element());
            kids.push(Kid { parts: if n == 0 { first..i } else { i..i }, key: None, name: "", held: false, over: 0. });
        }
    };
    for (i, (p, seen)) in parts.into_iter().zip(view).enumerate() {
        if !seen {
            gap.get_or_insert((sum, i)); sum += p.h;
            match p.what {
                What::Head(fi) => timeline::line_undrawn(reg, &all[fi].name),
                What::Hunk(fi, at) => { let (range, context) = header_parts(&all[fi].lines[at].t); timeline::line_undrawn(reg, range); if !context.is_empty() { timeline::line_undrawn(reg, context) } }
                What::Line(fi, at) => timeline::line_undrawn(reg, &all[fi].lines[at].t),
                What::Pair(fi, p) => for at in p.left.into_iter().chain(p.right) { timeline::line_undrawn(reg, &all[fi].lines[at].t) },
                _ => {}
            }
            continue
        }
        let over = if matches!(p.what, What::Head(_)) { 0.25 } else { 0. }; // `file_head`'s mt_1
        let roomy = p.keep && !matches!(p.what, What::Pair(..)); let name = p.what.name();
        let el = match p.what {
            What::Head(fi) => Some(file_head(cx, reg, &d, &all[fi])),
            What::Confirm(key) => Some(confirm_bar(cx, &d, &key)),
            What::Fold(fi, from, to) => Some(fold_row(cx, &d, &all[fi].name, from, to)),
            What::Hunk(fi, at) => Some(hunk_head(cx, reg, &d, &all[fi], &all[fi].lines[at])),
            What::Line(fi, at) => Some(unified_row(cx, reg, &d, &all[fi].name, at, &all[fi].lines[at])),
            What::Pair(fi, p) => { made(); let f = &all[fi]; Some(div().flex().child(half(cx, reg, &d, &f.name, p.left, &f.lines, true)).child(div().w(px(1.)).flex_none().bg(d.c("line"))).child(half(cx, reg, &d, &f.name, p.right, &f.lines, false)).into_any_element()) }
            What::Card(c, outdated, side) => { let el = card(cx, reg, &d, c, outdated); Some(match side { Some(new) => on_side(&d, new, el), None => el }) }
            What::Bar(fi) => d.u.sel.as_ref().and_then(|s| sel_bar(cx, &d, &all[fi], s)),
            What::Write(new) => d.u.write.as_ref().map(|w| { let el = write_box(cx, &d, w); on_side(&d, new, el) }),
            What::Strays => Some(div().px_3().py_1().mt_1().bg(d.c("raise")).border_y_1().border_color(d.c("line")).text_color(d.c("dim")).child(trs("Comments on lines that are no longer in this diff")).into_any_element()),
        };
        let Some(el) = el else { hs[i] = 0.; continue };
        empty(&mut gap, sum, i, &mut out, &mut kids); sum += p.h;
        // a comment and its box have room over and under them: inside a box of their own, whose height is all of it
        let el = if roomy { div().flex_none().flex().flex_col().child(el).into_any_element() } else { el };
        // (a comment or a box may grow as it is written in: only what may be left out is held to its height)
        out.push(Tall { el, out: tall.clone() }.into_any_element()); kids.push(Kid { parts: i..i + 1, key: Some(p.key), name, held: p.known && !p.keep, over });
    }
    empty(&mut gap, sum, hs.len(), &mut out, &mut kids);
    // a press anywhere in the lines gives the page the keys (the comment box keeps its own while it is written in)
    let focus = NAV.with(|n| n.borrow_mut().focus.get_or_insert_with(|| cx.focus_handle()).clone());
    if NAV.with(|n| std::mem::take(&mut n.borrow_mut().claim)) {
        // not while a comment is being written: its box has the keys
        if let (Some(w), true) = (cx.active_window(), d.u.write.is_none()) { let f = focus.clone(); cx.defer(move |cx| { let _ = w.update(cx, |_, window, _| window.focus(&f)); }); }
    }
    let (focus_down, model) = (focus.clone(), all.clone());
    let col = div().on_children_prepainted(move |b, window, _| learn(&b, &kids, &hs, &tall.take(), window)).flex().flex_col().track_focus(&focus).key_context("DiffPage")
        .on_mouse_down(MouseButton::Left, move |_, window, _| { if ui(|u| u.write.is_none()) { window.focus(&focus_down) } })
        .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
            let m = &e.keystroke.modifiers;
            if m.control || m.alt || m.platform { return }
            let k = e.keystroke.key.as_str();
            // while a comment is written the letters are its text; Esc alone is the page's (it closes the box)
            if ui(|u| u.write.is_some()) { if k == "escape" { key(this, &model, k, false, Some(window), cx); if let Some(f) = NAV.with(|n| n.borrow().focus.clone()) { window.focus(&f) } cx.stop_propagation(); } return }
            if key(this, &model, k, m.shift, Some(window), cx) { cx.stop_propagation() }
        }))
        // Esc is the window's ClosePopup, which runs before any key listener and would shut the pane: with lines picked it lets go of
        // them and the pane stays; with nothing picked it is the window's
        .on_action(cx.listener(|_, _: &crate::ClosePopup, _, cx| { if ui(|u| u.sel.take().is_some()) { cx.notify() } else { cx.propagate() } }))
        .on_mouse_up(MouseButton::Left, |_, _, _| ui(|u| u.drag = false)).children(out);
    col.w_full().min_w_0().into_any_element()
}
/// Whether the page is drawn in two columns (asked for, and wide enough). Lines wrap in their column either way.
pub fn wraps(diff: &Value) -> bool { wants_split(diff) && NAV.with(|n| fits_split(n.borrow().width)) }
/// Whether two columns are asked for (by this device, or by the hub's session when this device chose nothing).
pub fn wants_split(diff: &Value) -> bool {
    let hub = st(diff, "mode");
    MODE.with(|m| {
        let mut m = m.borrow_mut();
        if m.0.is_none() { m.0 = Some(crate::local::Local::load().diff_mode) }
        let now = choose_mode(m.0.as_deref().unwrap_or(""), m.1.as_deref(), &hub);
        *m = (Some(now.clone()), Some(hub));
        now == "split"
    })
}
/// One column or two: `mine` is this device's choice ("": none yet), `was` the hub's mode at the last frame, `hub` its mode now. The
/// hub's wins when it has just changed (an action from this window or another of the session) or when nothing was chosen here.
pub fn choose_mode(mine: &str, was: Option<&str>, hub: &str) -> String {
    if mine.is_empty() || was.is_some_and(|w| w != hub) { hub.to_string() } else { mine.to_string() }
}
/// Whether the page has something to draw under its bar: a file, or a comment whose lines left the diff.
pub fn has_rows(diff: &Value) -> bool { viewer::diff_changed(diff) || diff["comments"].as_array().is_some_and(|c| !c.is_empty()) }

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    fn rows(spec: &str) -> Vec<Row> {
        // one letter a row: h header, c context, - removed, + added, n note; numbers count up from 1 on each side, body indices from the header
        let (mut o, mut n, mut i) = (1u64, 1u64, 0u64);
        spec.chars().map(|ch| match ch {
            'h' => { i = 0; Row { k: 4, t: "@@ -1,2 +1,2 @@ fn main()".into(), h: format!("h{o}"), a: vec!["stage".into(), "discard".into()], ..Row::default() } }
            'n' => { i += 1; Row { k: 3, t: "\\ No newline at end of file".into(), i: Some(i - 1), ..Row::default() } }
            '-' => { o += 1; i += 1; Row { k: 2, o: (o - 1).to_string(), i: Some(i - 1), ..Row::default() } }
            '+' => { n += 1; i += 1; Row { k: 1, n: (n - 1).to_string(), i: Some(i - 1), ..Row::default() } }
            _ => { o += 1; n += 1; i += 1; Row { k: 0, o: (o - 1).to_string(), n: (n - 1).to_string(), i: Some(i - 1), ..Row::default() } }
        }).collect()
    }
    #[test] fn the_hubs_page_is_read_row_by_row() {
        let diff = json!({"rev": 2, "files": [{"name": "src/a.rs", "from": "", "status": "modified", "add": 1, "del": 1, "binary": false, "acts": ["discard"], "st": "some", "lines": [
            {"k": 4, "t": "@@ -1,2 +1,2 @@", "o": "", "n": "", "h": "ab12", "a": ["stage", "discard"], "st": "none"},
            {"k": 2, "t": "let a = 1;", "o": "1", "n": "", "i": 0, "g": [[1, "let"], [0, " a = "], [12, "1"], [0, ";"]]},
            {"k": 1, "t": "let a = 2;", "o": "", "n": "1", "i": 1, "s": true, "c": ["c1"]}]}]});
        assert!(modelled(&diff) && !modelled(&json!({"files": []})));
        let f = &files(&diff)[0];
        assert_eq!((f.name.as_str(), f.st.as_str(), f.acts.len(), f.lines.len()), ("src/a.rs", "some", 1, 3));
        assert_eq!((f.lines[0].h.as_str(), f.lines[0].a.join(",").as_str()), ("ab12", "stage,discard"));
        assert_eq!(f.lines[1].g, vec![(1, "let".to_string()), (0, " a = ".to_string()), (12, "1".to_string()), (0, ";".to_string())]);
        assert_eq!(f.lines[1].g.iter().map(|g| g.1.len()).sum::<usize>(), f.lines[1].t.len(), "the runs cover the line");
        assert!(f.lines[2].s && f.lines[2].c == ["c1"] && f.lines[2].i == Some(1));
    }
    #[test] fn two_columns_put_a_removed_line_beside_the_line_that_replaced_it() {
        let l = rows("hc--+c+n");
        let p = pairs(&l);
        assert_eq!(p[0], Pair { left: None, right: None, full: Some(0) });
        assert_eq!(p[1], Pair { left: Some(1), right: Some(1), full: None });
        assert_eq!(p[2], Pair { left: Some(2), right: Some(4), full: None });
        assert_eq!(p[3], Pair { left: Some(3), right: None, full: None });
        assert_eq!(p[4], Pair { left: Some(5), right: Some(5), full: None });
        assert_eq!(p[5], Pair { left: None, right: Some(6), full: None });
        assert_eq!(p[6], Pair { left: None, right: None, full: Some(7) }, "the note keeps a row of its own");
        assert_eq!(p.len(), 7);
    }
    #[test] fn picked_rows_name_their_lines_and_their_hunk() {
        let l = rows("hc-+chc+");
        assert_eq!(comment_anchor(&l, 2, 2), Some(("old", 2, 2)), "a removed line alone is the old side's");
        assert_eq!(comment_anchor(&l, 3, 1), Some(("new", 1, 2)), "any order; a mixed pick is the new side's");
        assert_eq!(comment_anchor(&l, 0, 0), None, "a header is no line");
        assert_eq!(line_target(&l, 1, 3), Some(("h1".to_string(), vec!["stage".to_string(), "discard".to_string()], vec![1, 2])));
        assert_eq!(line_target(&l, 1, 1), None, "context alone is no change");
        assert_eq!(line_target(&l, 3, 7), None, "one patch is one hunk");
        assert_eq!(line_target(&l, 7, 7).map(|t| (t.0, t.2)), Some(("h4".to_string(), vec![1])));
        assert_eq!(place("src/a.rs", ("new", 12, 14)), "src/a.rs:12-14");
        assert_eq!(place("src/a.rs", ("old", 7, 7)), "src/a.rs:7 (old)");
    }
    #[test] fn the_comment_box_sends_what_was_written() {
        let on = On::Lines { file: "src/a.rs".into(), row: 4, side: "new".into(), l0: 12, l1: 14 };
        assert_eq!(write_op(&on, "  why `unwrap`?  ", false).unwrap(), json!({"op": "add", "file": "src/a.rs", "side": "new", "l0": 12, "l1": 14, "text": "why `unwrap`?", "send": false}));
        assert_eq!(write_op(&on, "now", true).unwrap()["send"], true);
        assert_eq!(write_op(&On::Reply("c1".into()), "yes", false).unwrap(), json!({"op": "add", "parent": "c1", "text": "yes"}));
        assert_eq!(write_op(&On::Edit("c1".into()), "better", true).unwrap(), json!({"op": "edit", "id": "c1", "text": "better"}));
        assert!(write_op(&on, " \n ", true).is_none(), "nothing written, nothing sent");
    }
}

/// The page with only its rows in view made, against the page made whole (as it was before): the same steps on each, in windows that draw
/// nowhere, frame by frame.
#[cfg(all(test, target_os = "linux"))]
mod view_tests {
    use super::*;
    use crate::{art, hub, scale, screens::{select::Selection, size_matrix::child}};
    use core::prelude::v1::test;
    use std::{path::Path, time::Instant};

    /// The steps of `review` that are drawn and compared in the short run; the others only leave their mark on the page.
    const SHORT: [&str; 22] = ["opened", "past the top", "scrolled to 2500", "scrolled to 1000000", "key n", "k from below", "a comment box", "written in", "the box out of view", "a run opened", "file 0 folded true", "two columns",
        "two columns at 6000", "n in two columns", "one column", "lines added above", "larger text", "top", "pressed", "scrolled with the press held", "dragged to 900", "all selected"];
    const NAMES: [&str; 4] = ["src/long.rs", "src/wide.rs", "docs/notes.md", "src/last.rs"];
    fn line(k: u32, o: usize, n: usize, t: String) -> Value {
        let num = |x: usize| if x == 0 { String::new() } else { x.to_string() };
        let cut = t.char_indices().nth(6).map_or(t.len(), |x| x.0);
        json!({"k": k, "t": t, "o": num(if k == 1 { 0 } else { o }), "n": num(if k == 2 { 0 } else { n }), "i": n, "g": if t.is_empty() { json!([]) } else { json!([[1, &t[..cut]], [if k == 0 { 0 } else { 10 }, &t[cut..]]]) }})
    }
    /// `n` rows of a file: short lines, empty ones, ones that wrap, tabs, letters of other widths, a long unchanged run that folds.
    fn file(name: &str, n: usize, c: &str) -> Value {
        let mut lines = vec![json!({"k": 4, "t": format!("@@ -1,{n} +1,{n} @@ fn {c}()"), "o": "", "n": "", "h": format!("{name}#0"), "a": ["stage", "discard"], "st": "some"})];
        for i in 1..n {
            if i % 97 == 0 { lines.push(json!({"k": 4, "t": format!("@@ -{i},9 +{i},9 @@"), "o": "", "n": "", "h": format!("{name}#{i}"), "a": ["stage", "discard"]})); }
            let t = match i % 13 {
                3 => String::new(),
                5 => format!("{i} {}", "a long line of words that has to wrap in the page ".repeat(1 + i % 5)),
                7 => format!("\tif x{i} {{\t// tabbed"),
                9 => format!("let s{i} = \"größe 日本語 🎉\";"),
                11 => format!("{i}{}", "x".repeat(60 + i % 40)),
                _ => format!("    let value_{i} = compute(input[{i}]);"),
            };
            let k = if (60..90).contains(&i) { 0 } else { [0, 2, 1, 0, 0, 1][i % 6] };
            lines.push(line(k, i, i, t));
        }
        lines.push(json!({"k": 3, "t": "\\ No newline at end of file", "o": "", "n": ""}));
        json!({"name": name, "from": if c == "b" { "src/old.rs" } else { "" }, "status": "modified", "add": n, "del": n, "acts": ["stage", "discard"], "st": "some", "lines": lines})
    }
    fn diff(more: usize, rows: usize) -> Value {
        let comment = |id: &str, file: &str, state: &str, placed: bool| json!({"id": id, "file": file, "side": "new", "l0": 1, "l1": 1, "place": format!("{file}:1"), "text": format!("Comment {id}\nwith a second line"), "by": "you", "state": state, "placed": placed, "snip": "let gone = 1;", "replies": [{"id": "r", "text": "a reply", "by": "agent"}]});
        let mut files = vec![file(NAMES[0], rows, "a"), file(NAMES[1], rows / 2, "b"), file(NAMES[2], 30, "c"), file(NAMES[3], rows / 2, "d")];
        files[0]["lines"][40]["c"] = json!(["c1"]); files[1]["lines"][70.min(rows / 2 - 1)]["c"] = json!(["c2", "c3"]);
        for i in 0..more { files[0]["lines"].as_array_mut().unwrap().insert(3, line(1, 0, 9000 + i, format!("added above {i}"))); }
        json!({"rev": 2, "summary": "4 files changed", "files": files, "scope": "unstaged", "context": 3, "mode": "unified", "held": 1, "reverting": false,
            "scopes": [{"id": "thread", "label": "Thread"}, {"id": "unstaged", "label": "Unstaged", "n": 4}, {"id": "staged", "label": "Staged", "n": 0}],
            "comments": [comment("c1", NAMES[0], "held", true), comment("c2", NAMES[1], "resolved", true), comment("c3", NAMES[1], "open", true), comment("c4", NAMES[2], "open", false), comment("c5", "gone.rs", "open", false)]})
    }

    struct Rig { window: WindowHandle<Backplane>, log: Vec<(String, String)>, most: usize, at: String, short: bool }
    impl Rig {
        fn draw(&self, cx: &mut App) -> usize {
            MADE.with(|m| m.set((0, m.get().1)));
            AnyWindowHandle::from(self.window).update(cx, |_, w, cx| { w.refresh(); w.draw(cx).clear() }).unwrap();
            MADE.with(|m| m.get().0)
        }
        fn app<R>(&self, cx: &mut App, f: impl FnOnce(&mut Backplane, &mut Window, &mut Context<Backplane>) -> R) -> R { self.window.update(cx, f).unwrap() }
        /// What the frame drawn last shows and holds: every text and box that can be seen, the scroll, the blocks a selection runs over.
        fn seen(&mut self, cx: &mut App, name: String) {
            let frame: Value = serde_json::from_str(&gpui::audit::take()).unwrap();
            let four = |v: &Value| -> [f64; 4] { serde_json::from_value(v.clone()).unwrap() };
            let mut shown: Vec<String> = frame["recs"].as_array().unwrap().iter().filter(|r| { let (b, m) = (four(&r["b"]), four(&r["mask"])); b[0] < m[0] + m[2] && m[0] < b[0] + b[2] && b[1] < m[1] + m[3] && m[1] < b[1] + b[3] }).map(|r| r.to_string()).collect();
            shown.sort();
            let s = scroll_handle();
            let held = self.app(cx, |a, _, _| { let r = a.screens.reg.borrow(); format!("{:?} | {} | {}", r.sel, r.selected(&[], |_| vec![]), r.texts().iter().map(|t| format!("{}{:?}", t.text, t.more)).collect::<Vec<_>>().join("\n")) });
            assert!(shown.len() > 20, "{name} drew nothing");
            assert!(!SEEN.with(|s| s.borrow().wrong), "{name}: a height was not what it was reckoned to be");
            assert!(SEEN.with(|s| s.borrow().again) == 0, "{name}: blank space in view");
            self.log.push((name, format!("scroll {:?} of {:?} in {:?}\n{}\n{held}", s.offset(), s.max_offset(), s.bounds(), shown.join("\n"))));
        }
        /// The most rows and headers made in a frame (a drag has more made on purpose: the pointer may go past the pane's edges).
        fn count(&mut self, cx: &mut App, n: usize, name: &str) { if n > self.most && !self.app(cx, |a, _, _| a.screens.reg.borrow().dragging) { self.most = n; self.at = name.into() } }
        /// Do `f`, then keep the frame it makes and the one it settles on. `first`: the frame it makes is held to the whole page's too.
        fn step(&mut self, cx: &mut App, name: &str, first: bool, f: impl FnOnce(&mut Backplane, &mut Window, &mut Context<Backplane>)) {
            self.app(cx, f);
            if self.short && !SHORT.contains(&name) { return }
            let n = self.draw(cx);
            if first { self.count(cx, n, name); self.seen(cx, format!("{name}, first frame")); } else { self.draw(cx); }
            let n = self.draw(cx); self.count(cx, n, name);
            self.seen(cx, name.into());
        }
    }
    fn to(y: f32) -> impl FnOnce(&mut Backplane, &mut Window, &mut Context<Backplane>) {
        // as the wheel does: the offset, and the page told (what is past the end is the layout's to bring back)
        move |_, _, cx| { let h = scroll_handle(); let x = h.offset().x; h.set_offset(point(x, px(-y))); cx.notify() }
    }
    fn press(k: &'static str, shift: bool) -> impl FnOnce(&mut Backplane, &mut Window, &mut Context<Backplane>) {
        move |a, w, cx| { let all = files(&a.data["thread"]["diff"]); key(a, &all, k, shift, Some(w), cx); }
    }
    /// A review of `n` small files: most of the page is headers, whose height is no whole number of pixels at most scales.
    fn many(n: usize) -> Value {
        let mut d = diff(0, 100); let one = |i: usize| { let mut f = file(&format!("src/f{i}.rs"), 7, "a"); f["st"] = json!(["some", "", "all"][i % 3]); f };
        d["files"] = (0..n).map(one).collect(); d["comments"] = json!([]); d
    }
    /// The window on a display of another scale.
    fn moved(z: f32) -> impl FnOnce(&mut Backplane, &mut Window, &mut Context<Backplane>) { move |_, w, cx| { gpui::set_headless_scale(z); w.bounds_changed(cx); cx.notify() } }
    fn sized(w: f32, h: f32) -> impl FnOnce(&mut Backplane, &mut Window, &mut Context<Backplane>) { move |_, win, cx| { win.resize(size(px(w), px(h))); win.bounds_changed(cx); cx.notify() } }
    /// The page of many files: its ends, jumps, a wheel past both ends, a window of another size and back.
    fn headers(cx: &mut App, n: usize, pct: u32, whole: bool) -> Rig {
        let mut r = open(cx, many(n), (1440., 900.), pct, whole);
        r.step(cx, "opened", false, |_, _, _| {}); if !whole { r.most = 0; }
        for y in [400., 2400., 1e6, 0., -900.] { r.step(cx, &format!("scrolled to {y}"), true, to(y)); }
        for k in ["j", "n", "n", "n", "j", "j", "n", "p", "n", "n", "n", "k"] { r.step(cx, &format!("key {k}"), true, press(k, false)); }
        r.step(cx, "the end", true, to(1e6)); r.step(cx, "n from the end", true, press("n", false)); r.step(cx, "p from below", true, press("p", false));
        let (most, at) = (r.most, r.at.clone());
        r.step(cx, "narrow", false, sized(1000., 700.)); r.step(cx, "narrow, the end", true, to(1e6)); r.step(cx, "narrow, n", true, press("n", false));
        r.step(cx, "wide", false, sized(1440., 900.)); r.step(cx, "wide, further", true, to(1700.));
        (r.most, r.at) = (most, at); r
    }
    fn same(what: &str, whole: &Rig, part: &Rig) {
        assert_eq!(whole.log.len(), part.log.len());
        for ((name, a), (_, b)) in whole.log.iter().zip(&part.log) {
            if a != b { let (x, y) = a.lines().zip(b.lines()).find(|(x, y)| x != y).unwrap_or(("(shorter)", "(longer)")); panic!("{what}, {name}:\nwhole {}\npart  {}", &x[..x.floor_char_boundary(600)], &y[..y.floor_char_boundary(600)]) }
        }
        assert!(part.most < whole.most, "{what}: {} rows made in a frame at {:?}, of {}", part.most, part.at, whole.most);
        eprintln!("{what}: made at most: whole {} part {} at {:?}", whole.most, part.most, part.at);
    }
    fn open(cx: &mut App, d: Value, (w, h): (f32, f32), pct: u32, whole: bool) -> Rig {
        SEEN.with(|s| *s.borrow_mut() = Default::default()); UI.with(|u| *u.borrow_mut() = Default::default());
        NAV.with(|n| *n.borrow_mut() = Nav { focus: None, scroll: ScrollHandle::new(), seek: false, from: None, width: 0., on: false, claim: false });
        MODE.with(|m| *m.borrow_mut() = (Some("unified".into()), None)); MADE.with(|m| m.set((0, whole)));
        let all: Value = serde_json::from_str(include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/e2e/layout/pictures.json"))).unwrap();
        let mut p = all[""].clone(); for (k, v) in all["viewer-diff"].as_object().unwrap() { p[k] = v.clone(); }
        p["thread"]["diff"] = d;
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(w), px(h)));
        let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, |window, cx| cx.new(|cx| {
            let config = hub::Config { hub: String::new(), token_file: std::env::var_os("HOME").map(|h| Path::new(&h).join("token")).unwrap(), unpaired: true, paired: false, pending: false,
                launched: false, swatches: false, gallery: false, fonts: false, pair_link: None, theme: None, exit_after: None, script: None, solid_demo: None };
            let mut a = Backplane::new(window, cx, config, Instant::now());
            (a.pair, a.usable, a.local.text_pct) = (None, true, pct);
            a.receive(hub::Event::Picture(json!({"shown": p}), Default::default()), cx);
            a
        })).unwrap();
        Rig { window, log: vec![], most: 0, at: String::new(), short: false }
    }

    /// A review from the page's first frame to its end; what each step showed.
    fn review(cx: &mut App, at: (f32, f32), pct: u32, whole: bool) -> Rig {
        let mut r = open(cx, diff(0, 100), at, pct, whole); r.short = std::env::var_os("BACKPLANE_DIFF_ALL").is_none();
        r.step(cx, "opened", false, |_, _, _| {}); if !whole { r.most = 0; }
        for y in [700., 2500., 5000., 9000., 1e6, 0.] { r.step(cx, &format!("scrolled to {y}"), true, to(y)); }
        // the wheel turned on past the top, and past the end
        r.step(cx, "past the top", true, to(-700.)); r.step(cx, "past the end", true, to(1e6)); r.step(cx, "past the top", true, to(-5000.));
        for (k, shift) in [("j", false), ("j", false), ("j", true), ("n", false), ("n", false), ("n", false), ("n", false), ("n", false), ("p", false), ("k", false), ("k", true)] { r.step(cx, &format!("key {k}"), true, press(k, shift)); }
        r.step(cx, "to the end and up", true, to(1e6)); r.step(cx, "k from below", true, press("k", false));
        // a comment written on a picked line: its text and its focus outlive a scroll far away and back
        r.step(cx, "a comment box", true, press("c", false));
        r.step(cx, "written in", true, |_, _, cx| { let i = write_input().unwrap(); i.update(cx, |c, cx| c.set("first line\nsecond line\nthird line".into(), cx)) });
        for y in [1e6, 0.] {
            r.step(cx, "the box out of view", true, to(y));
            r.app(cx, |_, w, cx| { let i = write_input().unwrap(); assert_eq!(i.read(cx).content, "first line\nsecond line\nthird line"); assert!(i.focus_handle(cx).is_focused(w), "the comment box kept the keys") });
        }
        r.step(cx, "let go", true, press("escape", false));
        // folds: a file from its middle and from the page's end, a run of unchanged lines, a resolved comment
        r.step(cx, "down", true, to(4000.));
        r.step(cx, "a run opened", true, |_, _, cx| { ui(|u| { u.opened.insert((NAMES[0].into(), files_run())); }); cx.notify() });
        r.step(cx, "a comment shown", true, |_, _, cx| { ui(|u| { u.shown.insert("c2".into()); }); cx.notify() });
        r.step(cx, "end", true, to(1e6));
        for (n, on) in [(3, true), (0, true), (0, false), (1, true), (3, false), (1, false)] { r.step(cx, &format!("file {n} folded {on}"), true, |_, _, cx| { ui(|u| if on { u.closed.insert(NAMES[n].into()); } else { u.closed.remove(NAMES[n]); }); cx.notify() }); }
        // two columns and back, in the middle of the page (other heights: the frame after is the one that counts)
        r.step(cx, "middle", true, to(3000.));
        r.step(cx, "two columns", false, |a, _, cx| { set_mode(a, "split"); cx.notify() });
        for y in [1200., 6000., 1e6] { r.step(cx, &format!("two columns at {y}"), true, to(y)); }
        r.step(cx, "n in two columns", true, press("n", false));
        r.step(cx, "one column", false, |a, _, cx| { set_mode(a, "unified"); cx.notify() });
        // the diff changes under the reader
        r.step(cx, "lines added above", true, |a, _, cx| { a.data["thread"]["diff"] = diff(25, 100); cx.notify() });
        // another width, other text sizes
        r.step(cx, "the sidebar away", false, |a, _, cx| { a.sidebar_open = false; cx.notify() });
        r.step(cx, "scrolled", true, to(5200.));
        r.step(cx, "larger text", false, move |a, _, cx| { a.local.text_pct = (pct + 5).min(160); cx.notify() });
        r.step(cx, "scrolled again", true, to(2100.));
        // a selection from the first line, the page scrolled far off and its other end put there; then all of it
        r.step(cx, "top", true, to(0.));
        let mid = |r: &Rig, cx: &mut App, dy: f32| r.app(cx, |a, _, _| { let b = scroll_handle().bounds(); let p = point(b.center().x, b.top() + px(dy)); (p, a.screens.reg.borrow().hit_scoped(p, Some(false)).unwrap()) });
        let (p, pos) = mid(&r, cx, 150.);
        r.step(cx, "pressed", true, move |a, _, cx| { a.screens.reg.borrow_mut().press(p, pos, 1, false, false); cx.notify() });
        r.step(cx, "scrolled with the press held", true, to(6000.));
        for dy in [200., 900., -80.] { // in the page, under its last row in view, over its first
            let (_, pos) = mid(&r, cx, dy);
            r.step(cx, &format!("dragged to {dy}"), true, move |a, _, cx| { a.screens.reg.borrow_mut().extend_drag(pos); cx.notify() });
        }
        r.step(cx, "let go, elsewhere", true, |a, w, cx| { a.screens.reg.borrow_mut().dragging = false; to(1500.)(a, w, cx) });
        r.step(cx, "all selected", true, |a, _, cx| { let all: Selection = a.screens.reg.borrow().span(false).unwrap(); a.screens.reg.borrow_mut().select(all); cx.notify() });
        r
    }
    fn files_run() -> usize { let f = files(&diff(0, 100)); folds(&f[0].lines, 3, 4)[0].0 }

    #[test]
    #[ignore = "one text size of the_page_shows_what_it_showed_when_every_row_was_made, which runs it in a home of its own"]
    fn one_size() {
        let (pct, z) = setting();
        gpui::enable_headless_windows(); gpui::set_headless_scale(z);
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx); gpui::audit::enable();
            {
                let at = if pct % 2 == 0 { (1440., 900.) } else { (2400., 1300.) };
                let whole = review(cx, at, pct, true); let part = review(cx, at, pct, false);
                same(&format!("{at:?} at {pct}%, scale {z}"), &whole, &part);
                let n = if whole.short { 40 } else { 90 };
                let whole = headers(cx, n, pct, true); let part = headers(cx, n, pct, false);
                same(&format!("{n} files at {pct}%, scale {z}"), &whole, &part);
            }
            // the rows made in a frame are the window's, however long the diff is (with every row made: 311 and 1,007)
            scale::set(pct);
            let most = |cx: &mut App, rows: usize| { let mut r = open(cx, diff(0, rows), (1440., 900.), pct, false); r.step(cx, "opened", false, |_, _, _| {}); r.most = 0; for y in [0., 900., 2000.] { r.step(cx, "scrolled", true, to(y)); } r.step(cx, "j", true, press("j", false)); r.most };
            let (short, long) = (most(cx, 160), most(cx, 640));
            assert!(long <= short + 8 && long < 160, "{short} rows made for a short diff, {long} for a long one"); eprintln!("rows made: {short} of a short diff, {long} of a long one");
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
    /// The text size and display scale a run in a program of its own is for: "110 1.25".
    fn setting() -> (u32, f32) { let v = std::env::var("BACKPLANE_DIFF_TEST").unwrap(); let (p, z) = v.split_once(' ').unwrap(); (p.parse().unwrap(), z.parse().unwrap()) }
    /// `test` in programs of their own, one for each text size and scale, side by side.
    fn sizes(test: &str, all: &[(u32, f32)], every: bool) {
        let tmp = crate::tmp::dir("diff-rows");
        let kids: Vec<_> = all.iter().map(|(pct, z)| { let mut c = child(&format!("screens::diffview::view_tests::{test}"), &tmp.join(format!("{test}-{pct}-{z}"))); c.env("BACKPLANE_DIFF_TEST", format!("{pct} {z}")).env("BACKPLANE_GPUI_BLINK_MS", "0"); if every { c.env("BACKPLANE_DIFF_ALL", "1"); } (pct, z, c.spawn().unwrap()) }).collect();
        let bad: Vec<String> = kids.into_iter().filter_map(|(pct, z, k)| { let o = k.wait_with_output().unwrap(); (!o.status.success()).then(|| format!("at {pct}%, scale {z}:\n{}", String::from_utf8_lossy(&o.stderr))) }).collect();
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
    #[test]
    fn the_page_shows_what_it_showed_when_every_row_was_made() { sizes("one_size", &[(155, 1.), (100, 1.25)], false) }
    #[test]
    #[ignore = "every step at every kind of text size and display scale, some minutes: run it by name after a change to the Diff page's rows"]
    fn the_page_shows_what_it_showed_at_every_size() {
        sizes("one_size", &[(80, 1.), (85, 1.), (100, 1.), (110, 1.), (125, 1.), (155, 1.)], true);
        sizes("one_size", &[(100, 1.25), (100, 1.5), (100, 1.75), (100, 2.), (110, 1.25)], true);
    }
    /// `change` with the page open, scrolled and its heights known: none of them is used again, and the page is the one made whole.
    fn drops(cx: &mut App, change: impl Fn(&mut Backplane, &mut Window, &mut Context<Backplane>) + Clone + 'static, back: impl Fn()) {
        const OLD: u64 = 7; // a height under a key no part has: it goes only when all go
        let run = |cx: &mut App, whole: bool| {
            back(); let mut r = open(cx, many(40), (1440., 900.), 100, whole);
            r.step(cx, "opened", false, |_, _, _| {}); r.step(cx, "scrolled", true, to(1500.)); r.step(cx, "n", true, press("n", false));
            SEEN.with(|s| { let mut s = s.borrow_mut(); assert!(s.heights.len() > 2); s.heights.insert(OLD, 1.); });
            r.step(cx, "steady", true, |_, _, cx| cx.notify()); assert!(SEEN.with(|s| s.borrow().heights.contains_key(&OLD)), "kept while nothing changes");
            // (held to the whole page from the first frame at the new size)
            r.step(cx, "changed", true, change.clone()); assert!(!SEEN.with(|s| s.borrow().heights.contains_key(&OLD)), "a height from before the change was kept");
            r.step(cx, "changed, the end", true, to(1e6)); r.step(cx, "changed, p", true, press("p", false)); r
        };
        let whole = run(cx, true); let part = run(cx, false); same("changed", &whole, &part);
    }
    fn alone(f: impl FnOnce(&mut App) + 'static) {
        gpui::enable_headless_windows();
        Application::headless().with_assets(art::Assets).run(move |cx| { art::load_fonts(cx); gpui::audit::enable(); f(cx); cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach(); });
    }
    #[test]
    #[ignore = "run by a_window_moved_to_a_display_of_another_scale_drops_the_heights in a home of its own"]
    fn one_scale() { let z = setting().1; alone(move |cx| drops(cx, move |a, w, cx| moved(z)(a, w, cx), || gpui::set_headless_scale(1.))) }
    #[test]
    #[ignore = "run by another_text_size_drops_the_heights in a home of its own"]
    fn one_text() { let (pct, z) = setting(); alone(move |cx| drops(cx, move |a, _, cx| { a.local.text_pct = pct; cx.notify() }, move || gpui::set_headless_scale(z))) }
    #[test]
    fn a_window_moved_to_a_display_of_another_scale_drops_the_heights() { sizes("one_scale", &[(100, 1.25), (100, 2.)], true) }
    #[test]
    fn another_text_size_drops_the_heights() { sizes("one_text", &[(110, 1.), (110, 1.25)], true) }

    #[test]
    #[ignore = "run by a_wrong_height_makes_the_page_whole_and_is_told_once in a home of its own"]
    fn one_wrong() { let z = setting().1; gpui::set_headless_scale(z); alone(move |cx| {
        let d = many(40);
        let whole = { let mut w = open(cx, d.clone(), (1440., 900.), 100, true); w.step(cx, "opened", false, |_, _, _| {}); w.draw(cx) };
        let mut r = open(cx, d, (1440., 900.), 100, false);
        r.step(cx, "opened", false, |_, _, _| {}); let few = r.draw(cx); assert!(few < whole / 2, "{few} of {whole}"); assert_eq!(TOLD.get(), None, "nothing was wrong");
        let spoil = |by: f32| SEEN.with(|s| s.borrow_mut().heights.values_mut().for_each(|h| *h += by));
        spoil(3.); r.draw(cx); assert_eq!(r.draw(cx), whole, "every row is made after a wrong height");
        let told: Value = serde_json::from_str(TOLD.get().expect("it was told")).unwrap();
        assert_eq!((told["part"].as_str(), told["scale"].as_f64(), told["text"].as_f64()), (Some("file header"), Some(z as f64), Some(1.)), "{told}");
        assert_eq!(told["reckoned"].as_f64().unwrap() - told["had"].as_f64().unwrap(), 3., "{told}"); assert_eq!(told.as_object().unwrap().len(), 6, "and nothing else: {told}");
        // wrong again, after another text size had begun anew: no second line
        r.app(cx, |a, _, cx| { a.local.text_pct = 110; cx.notify() }); r.draw(cx); assert!(r.draw(cx) < whole / 2, "begun anew");
        spoil(5.); r.draw(cx); assert_eq!(r.draw(cx), whole); assert_eq!(serde_json::from_str::<Value>(TOLD.get().unwrap()).unwrap(), told);
    }) }
    #[test]
    fn a_wrong_height_makes_the_page_whole_and_is_told_once() { sizes("one_wrong", &[(100, 1.), (100, 1.25)], true) }
    #[test]
    #[ignore = "run by the_switch_makes_every_row in a home of its own"]
    fn one_switched() { alone(|cx| {
        let made = |cx: &mut App, whole: bool| { let mut r = open(cx, many(40), (1440., 900.), 100, whole); r.step(cx, "opened", false, |_, _, _| {}); r.step(cx, "n", true, press("n", false)); r.draw(cx) };
        let (all, page) = (made(cx, true), made(cx, false));
        if told_whole() { assert_eq!(page, all) } else { assert!(page < all / 2, "{page} of {all}") }
        assert_eq!(told_whole(), std::env::var("BACKPLANE_DIFF_ROWS").as_deref() == Ok("whole"));
    }) }
    #[test]
    fn the_switch_makes_every_row() {
        let tmp = crate::tmp::dir("diff-switch");
        for v in ["whole", "", "seen"] {
            let mut c = child("screens::diffview::view_tests::one_switched", &tmp.join(format!("s{v}"))); c.env("BACKPLANE_DIFF_ALL", "1").env("BACKPLANE_GPUI_BLINK_MS", "0").env("BACKPLANE_DIFF_ROWS", v);
            let o = c.output().unwrap(); assert!(o.status.success(), "{v:?}:\n{}", String::from_utf8_lossy(&o.stderr));
        }
    }

    /// Pages far longer than the app shows, by the layout engine itself: a row between empty boxes stands at the very number it stands at with
    /// every row made. The heights are the page's own kinds at each scale, and some that no f32 holds exactly.
    #[test]
    fn empty_boxes_end_where_the_rows_they_stand_for_would() {
        use gpui::{compute_test_layout, TestLayoutNode as N};
        let mut naive = 0f32;
        for z in [1f32, 1.1, 1.25, 1.5, 1.75, 2., 2.25, 3.] { for n in [2_000usize, 20_000] {
            let rows: Vec<f32> = (0..n).map(|i| match i % 8 { 0 => 34. * z, 1 => 24. * z, 5 => 100. * z, 6 => 26.4 * z, 7 => 21.7 * z, _ => 20. * z }).collect();
            let row = |h: f32, tag: Option<usize>| N::Container { tag: tag.map(|i| i.to_string()), style: Style { flex_shrink: 0., size: size(Length::Auto, px(h).into()), ..Default::default() }, children: vec![] };
            let page = |children: Vec<N>| { let style = Style { display: Display::Flex, flex_direction: FlexDirection::Column, ..Default::default() };
                compute_test_layout(N::Container { tag: None, style, children }, size(AvailableSpace::Definite(px(500.)), AvailableSpace::MaxContent), px(16.)) };
            let made = |i: usize| i % 997 < 3 || i == n - 1;
            let (_, whole) = page(rows.iter().enumerate().map(|(i, h)| row(*h, made(i).then_some(i))).collect());
            let (mut kids, mut sum, mut from) = (vec![], 0f32, None::<f32>);
            for (i, h) in rows.iter().enumerate() {
                if !made(i) { from.get_or_insert(sum); sum += h; continue }
                if let Some(from) = from.take() {
                    let hs = boxes(from, sum, z);
                    assert_eq!(hs.iter().fold(from, |a, h| a + h * z), sum, "the sum after the box, at scale {z}"); assert!(hs.len() <= 2, "{hs:?}");
                    kids.extend(hs.iter().map(|h| row(h * z, None)));
                }
                kids.push(row(*h, Some(i))); sum += h;
            }
            let (_, part) = page(kids);
            assert_eq!(whole.len(), part.len());
            for (i, a) in &whole { assert_eq!((a.bounds.origin.y, a.bounds.size.height), (part[i].bounds.origin.y, part[i].bounds.size.height), "row {i} of {n} at scale {z}"); }
            // what it guards against: the same heights added up apart from what is above them
            let (mut one, mut two) = (0f32, 0f32); for c in rows.chunks(997) { one = c.iter().fold(one, |a, h| a + h); two += c.iter().sum::<f32>(); naive = naive.max((one - two).abs()); }
        } }
        eprintln!("a box as tall as the plain sum of its rows would be off by up to {naive} of a pixel"); assert!(naive > 0.);
    }
    #[test]
    fn a_part_is_left_out_only_where_it_cannot_be_seen() {
        let p = |h: f32, known: bool, keep: bool| Part { what: What::Strays, key: 1, h, most: if known { h } else { f32::INFINITY }, known, keep };
        let of = |v: &[Part], lo, hi| in_view(v, lo, hi).iter().map(|b| if *b { 'x' } else { '.' }).collect::<String>();
        let v: Vec<Part> = (0..10).map(|_| p(20., true, false)).collect();
        assert_eq!(of(&v, 60., 100.), "..xxxx....", "a part that touches the edge is made");
        let mut v = v; v[8].keep = true; assert_eq!(of(&v, 60., 100.), "..xxxx..x.");
        // one of unknown height: what follows it may stand lower, so nothing after it is taken to be above the view
        (v[0].known, v[0].most) = (false, f32::INFINITY); assert_eq!(of(&v, 60., 100.), "xxxxxx..x.");
        v[0].most = 40.; assert_eq!(of(&v, 60., 100.), "xxxxxx..x.", "20 lower at the most"); assert_eq!(of(&v, 81., 100.), "x..xxx..x.");
        assert_eq!((one_line("let a", 5), one_line("let a", 4), one_line("a\tb", 9), one_line("größe", 9), one_line("", 0)), (true, false, false, false, true));
        assert_eq!((columns(100., 7.), columns(3., 7.)), (13, 0));
    }
}
