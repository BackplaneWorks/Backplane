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
pub struct Write { pub on: On, pub input: Entity<Composer> }
#[derive(Clone, Default)]
pub struct Ui {
    pub sel: Option<Sel>, drag: bool, pub write: Option<Write>,
    /// the files folded to their header, the folds opened (file, first row), the resolved comments shown whole
    closed: HashSet<String>, opened: HashSet<(String, usize)>, shown: HashSet<String>,
}
thread_local! { static UI: RefCell<Ui> = RefCell::new(Ui::default()); }
/// What the keys need between frames: the page's focus, its scroll (viewer.rs tracks it on the page's body), whether the picked line is to
/// be brought into view at the next paint, and the page's width at the last paint (two columns need room).
struct Nav { focus: Option<FocusHandle>, scroll: ScrollHandle, seek: bool, width: f32, on: bool, claim: bool }
thread_local! { static NAV: RefCell<Nav> = RefCell::new(Nav { focus: None, scroll: ScrollHandle::new(), seek: false, width: 0., on: false, claim: false }); }
/// The viewer says at each of its paints whether the Diff page is the one shown: when it comes up, it takes the keys (j/k work at once, with
/// no press in the page first). True when this paint is the one that brought it up.
pub fn shown(on: bool) -> bool { NAV.with(|n| { let mut n = n.borrow_mut(); let came = on && !n.on; n.on = on; n.claim |= came; came }) }
/// The page's scroll: the viewer's body tracks it while the Diff page is the one shown.
pub fn scroll_handle() -> ScrollHandle { NAV.with(|n| n.borrow().scroll.clone()) }
/// Under this the two columns are too narrow to read code in: the page is drawn in one.
pub const SPLIT_MIN: f32 = 560.;
pub fn fits_split(width: f32) -> bool { width <= 0. || width >= SPLIT_MIN }
/// An overlay on the picked line: when a key moved there, the page scrolls until the line is inside it, clear of the edges.
fn seek_probe() -> AnyElement {
    canvas(|b: Bounds<Pixels>, window: &mut Window, _| {
        let handle = NAV.with(|n| { let mut n = n.borrow_mut(); std::mem::take(&mut n.seek).then(|| n.scroll.clone()) });
        let Some(handle) = handle else { return };
        let view = handle.bounds(); let mut o = handle.offset();
        let (top, bottom) = (view.top() + px(70.), view.bottom() - px(110.));
        if b.top() < top { o.y += top - b.top() } else if b.bottom() > bottom { o.y -= b.bottom() - bottom } else { return }
        if o.y > px(0.) { o.y = px(0.) }
        handle.set_offset(o); window.refresh();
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
    let shown = |fi: usize, i: usize| {
        let f = &all[fi];
        !u.closed.contains(&f.name) && !folds(&f.lines, 3, 4).into_iter().any(|(from, to)| from <= i && i <= to && !u.opened.contains(&(f.name.clone(), from)))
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
            let _ = this.tx.try_send(Command::Action("hunk".into(), value));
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
    ui(|u| { u.write = Some(Write { on, input }); u.drag = false });
    cx.notify();
}
fn submit(this: &mut Backplane, send: bool, cx: &mut Context<Backplane>) {
    let Some(w) = ui(|u| u.write.clone()) else { return };
    let Some(v) = write_op(&w.on, &w.input.read(cx).content, send) else { return };
    let _ = this.tx.try_send(Command::Action("dc".into(), v.to_string()));
    ui(|u| { u.write = None; u.sel = None });
    cx.notify();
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
    pill(light, id, label, tone).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
        let _ = this.tx.try_send(Command::Action(action.into(), value.clone()));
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
struct Draw<'a> { light: bool, split: bool, scope: String, u: Ui, comments: &'a [Value], confirm: &'a Value }
impl Draw<'_> {
    fn c(&self, n: &str) -> Rgba { theme::color(self.light, n) }
    fn comment(&self, id: &str) -> Option<&Value> { self.comments.iter().find(|c| c["id"] == id) }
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
/// What goes under a row: its comments, the picked lines' bar, the comment being written on it.
fn under(cx: &mut Context<Backplane>, reg: &Reg, d: &Draw, f: &File, rows: &[usize], out: &mut Vec<AnyElement>) {
    for at in rows {
        for id in &f.lines[*at].c { if let Some(c) = d.comment(id) { let el = card(cx, reg, d, c, false); out.push(on_side(d, c["side"] != "old", el)) } }
    }
    for at in rows {
        if let Some(s) = d.u.sel.as_ref().filter(|s| s.file == f.name && s.a.max(s.b) == *at) {
            let writing = d.u.write.as_ref().is_some_and(|w| matches!(&w.on, On::Lines { file, .. } if *file == f.name));
            if !writing { out.extend(sel_bar(cx, d, f, s)) }
        }
        if let Some(w) = d.u.write.as_ref().filter(|w| matches!(&w.on, On::Lines { file, row, .. } if *file == f.name && row == at)) { let new = !matches!(&w.on, On::Lines { side, .. } if side == "old"); let el = write_box(cx, d, w); out.push(on_side(d, new, el)) }
    }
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
    div().id(SharedString::from(format!("diff-fold-{file}-{from}"))).flex().items_center().gap_2().px_3().py(px(1.)).cursor_pointer().text_size(crate::scale::tpx(11.5)).text_color(d.c("dim")).bg(tint(d.light, "raise", 0.6))
        .hover(move |s| s.bg(raise).text_color(text))
        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| { ui(|u| { u.opened.insert((f.clone(), from)); }); cx.notify(); }))
        .child(format!("⋯ {} {}", to + 1 - from, trs("unchanged lines"))).into_any_element()
}
fn status_letter(status: &str) -> (&'static str, &'static str) {
    match status { "added" => ("A", "ok"), "deleted" => ("D", "bad"), "renamed" => ("R", "accent"), "copied" => ("C", "accent"), _ => ("M", "accent") } // i18n-ok: git's status letters
}
/// The line an editor opens a changed file at: its first added line, else where its first removed line was, else 1.
fn first_changed(lines: &[Row]) -> u32 {
    let num = |s: &str| s.trim().parse::<u32>().ok().filter(|n| *n > 0);
    lines.iter().find(|r| r.k == 1).and_then(|r| num(&r.n)).or_else(|| lines.iter().find(|r| r.k == 2).and_then(|r| num(&r.o))).unwrap_or(1)
}
fn file_head(cx: &mut Context<Backplane>, reg: &Reg, d: &Draw, f: &File) -> AnyElement {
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
    let d = Draw { light, split: wraps(diff), scope: st(diff, "scope"), u: UI.with(|u| u.borrow().clone()), comments: diff["comments"].as_array().unwrap_or(&none), confirm: &diff["confirm"] };
    let all = std::rc::Rc::new(files(diff));
    let mut out: Vec<AnyElement> = vec![];
    for f in all.iter() {
        if *budget == 0 { break }
        out.push(file_head(cx, reg, &d, f));
        if d.confirm.is_object() && d.confirm["file"] == f.name.as_str() && st(d.confirm, "hunk").is_empty() { out.push(confirm_bar(cx, &d, &f.name)) }
        if d.u.closed.contains(&f.name) { continue }
        let hidden: Vec<(usize, usize)> = folds(&f.lines, 3, 4).into_iter().filter(|(from, _)| !d.u.opened.contains(&(f.name.clone(), *from))).collect();
        let fold_at = |at: usize| hidden.iter().find(|(from, to)| *from <= at && at <= *to).copied();
        let head = |cx: &mut Context<Backplane>, r: &Row, out: &mut Vec<AnyElement>| {
            out.push(hunk_head(cx, reg, &d, f, r));
            if d.confirm.is_object() && d.confirm["file"] == f.name.as_str() && !r.h.is_empty() && d.confirm["hunk"] == r.h.as_str() { out.push(confirm_bar(cx, &d, &r.h)) }
        };
        if d.split {
            for p in pairs(&f.lines) {
                if *budget == 0 { break }
                let at = p.full.or(p.left).or(p.right).unwrap_or(0);
                if let Some((from, to)) = fold_at(at) { if at == from { out.push(fold_row(cx, &d, &f.name, from, to)) } continue }
                *budget -= 1;
                match p.full {
                    Some(x) if f.lines[x].k == 4 => head(cx, &f.lines[x], &mut out),
                    Some(x) => out.push(unified_row(cx, reg, &d, &f.name, x, &f.lines[x])),
                    None => {
                        out.push(div().flex().child(half(cx, reg, &d, &f.name, p.left, &f.lines, true)).child(div().w(px(1.)).flex_none().bg(d.c("line"))).child(half(cx, reg, &d, &f.name, p.right, &f.lines, false)).into_any_element());
                        let mut rows: Vec<usize> = p.left.into_iter().chain(p.right).collect(); rows.dedup();
                        under(cx, reg, &d, f, &rows, &mut out);
                    }
                }
            }
        } else {
            for (at, r) in f.lines.iter().enumerate() {
                if *budget == 0 { break }
                if let Some((from, to)) = fold_at(at) { if at == from { out.push(fold_row(cx, &d, &f.name, from, to)) } continue }
                *budget -= 1;
                if r.k == 4 { head(cx, r, &mut out); continue }
                out.push(unified_row(cx, reg, &d, &f.name, at, r));
                under(cx, reg, &d, f, &[at], &mut out);
            }
        }
        // the comments whose lines are no longer in this file's diff
        for c in d.comments.iter().filter(|c| c["placed"] != true && c["file"] == f.name.as_str()) { out.push(card(cx, reg, &d, c, true)) }
    }
    // and those on files that are no longer in the diff at all
    let stray: Vec<&Value> = d.comments.iter().filter(|c| c["placed"] != true && !all.iter().any(|f| c["file"] == f.name.as_str())).collect();
    if !stray.is_empty() {
        out.push(div().px_3().py_1().mt_1().bg(d.c("raise")).border_y_1().border_color(d.c("line")).text_color(d.c("dim")).child(trs("Comments on lines that are no longer in this diff")).into_any_element());
        for c in stray { out.push(card(cx, reg, &d, c, true)) }
    }
    // a press anywhere in the lines gives the page the keys (the comment box keeps its own while it is written in)
    let focus = NAV.with(|n| n.borrow_mut().focus.get_or_insert_with(|| cx.focus_handle()).clone());
    if NAV.with(|n| std::mem::take(&mut n.borrow_mut().claim)) {
        // not while a comment is being written: its box has the keys
        if let (Some(w), true) = (cx.active_window(), d.u.write.is_none()) { let f = focus.clone(); cx.defer(move |cx| { let _ = w.update(cx, |_, window, _| window.focus(&f)); }); }
    }
    let (focus_down, model) = (focus.clone(), all.clone());
    let col = div().flex().flex_col().track_focus(&focus).key_context("DiffPage")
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
    #[test] fn the_page_takes_the_keys_when_it_comes_up_and_once() {
        super::shown(false);
        assert!(super::shown(true), "it came up"); assert!(!super::shown(true), "it is still up: no second claim");
        assert!(!super::shown(false)); assert!(super::shown(true), "closed and opened again");
        super::shown(false); super::NAV.with(|n| n.borrow_mut().claim = false);
    }
    use super::*;
    use core::prelude::v1::test;
    #[test] fn an_editor_opens_a_file_at_its_first_changed_line() {
        assert_eq!(first_changed(&rows("hcc-+c")), 3, "the first added line, by its new number");
        assert_eq!(first_changed(&rows("hc--c")), 2, "nothing added: where the first removed line was");
        assert_eq!((first_changed(&rows("hcc")), first_changed(&[])), (1, 1));
    }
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
    #[test] fn the_keys_walk_lines_and_changes_and_skip_what_is_folded() {
        let f = |name: &str, spec: &str| File { name: name.into(), lines: rows(spec), ..File::default() };
        let all = vec![f("a.rs", "hc-+c"), f("b.rs", "hcc+hc-")];
        let every = |_: usize, _: usize| true;
        // lines: down from nowhere is the first line, never a header; across files; nowhere past the last
        assert_eq!(step(&all, None, true, false, &every), Some((0, 1)));
        assert_eq!(step(&all, Some((0, 1)), true, false, &every), Some((0, 2)));
        assert_eq!(step(&all, Some((0, 4)), true, false, &every), Some((1, 1)), "the next file's first line, past its header");
        assert_eq!(step(&all, Some((1, 1)), false, false, &every), Some((0, 4)));
        assert_eq!(step(&all, Some((1, 6)), true, false, &every), None);
        assert_eq!(step(&all, None, false, false, &every), Some((1, 6)));
        // changes: each is stood on at its first changed line
        assert_eq!(step(&all, None, true, true, &every), Some((0, 2)));
        assert_eq!(step(&all, Some((0, 2)), true, true, &every), Some((1, 3)));
        assert_eq!(step(&all, Some((1, 3)), true, true, &every), Some((1, 6)));
        assert_eq!(step(&all, Some((1, 6)), false, true, &every), Some((1, 3)));
        assert_eq!(step(&all, Some((0, 2)), false, true, &every), None);
        // a folded file is walked past
        let open = |fi: usize, _: usize| fi == 1;
        assert_eq!(step(&all, None, true, false, &open), Some((1, 1)));
        assert_eq!(step(&all, None, true, true, &open), Some((1, 3)));
    }
    #[test] fn two_columns_need_room() {
        assert!(fits_split(0.), "not measured yet: as asked");
        assert!(fits_split(SPLIT_MIN) && fits_split(900.) && !fits_split(SPLIT_MIN - 1.));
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
    #[test] fn long_context_folds_but_never_over_a_comment() {
        let mut l = rows("hcccccccccccc+cccccccccccc");
        // 12 lines after the header: none kept at the header's end, three before the change
        assert_eq!(folds(&l, 3, 4), vec![(1, 9), (17, 25)]);
        l[5].c = vec!["c1".into()];
        assert_eq!(folds(&l, 3, 4), vec![(1, 4), (6, 9), (17, 25)]);
        assert!(folds(&rows("hccc+ccc"), 3, 4).is_empty(), "git's own three lines of context stay");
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
    #[test] fn labels_headers_and_context() {
        assert_eq!(header_parts("@@ -12,3 +14,4 @@ fn main()"), ("@@ -12,3 +14,4 @@", "fn main()"));
        assert_eq!(header_parts("@@ -1 +1 @@"), ("@@ -1 +1 @@", ""));
        assert_eq!(header_parts("Binary files differ"), ("Binary files differ", ""));
        assert_eq!((act_label("discard", 0), act_label("discard", 1), act_label("discard", 2), act_label("stage", 2), act_label("unstage", 0)), ("Discard", "Discard lines", "Discard file", "Stage file", "Unstage"));
        assert_eq!([3, 10, 25, 100_000].map(next_context), [10, 25, 100_000, 3]);
        assert_eq!(choose_mode("", None, "unified"), "unified", "nothing chosen here: the hub's");
        assert_eq!(choose_mode("split", None, "unified"), "split", "after a restart this device's choice stands");
        assert_eq!(choose_mode("split", Some("unified"), "unified"), "split");
        assert_eq!(choose_mode("split", Some("split"), "unified"), "unified", "the hub's mode changed: it is the choice now");
        assert_eq!(run_tone(9), (Some(syntax::Tok::Kw), true));
        assert_eq!(run_tone(0), (None, false));
        assert_eq!(hunk_value("stage", "a.rs", "h1", &[1, 2]), json!({"action": "stage", "file": "a.rs", "hunk": "h1", "lines": [1, 2]}).to_string());
        assert_eq!(serde_json::from_str::<Value>(&hunk_value("undo", "", "", &[])).unwrap().get("lines"), None);
    }
}
