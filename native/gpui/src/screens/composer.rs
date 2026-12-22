//! The multi-line composer: wrapped text, caret and selection painted from GPUI's shaped lines, mouse
//! (click, drag, double and triple click, drag by word or line after them, middle-click paste and the primary selection on Linux, a right-click
//! menu), Tab and Shift+Tab between a form's fields, the system input method, undo/redo, and paste / drop of images
//! and files. The text model is `edit::Editor`; this file only maps GPUI input onto it. Attachments leave
//! as `ComposerEvent`s; the hub decides what is attached (screens::attach).
use super::edit::Editor;
use crate::theme;
use gpui::{
    actions, fill, point, prelude::*, px, relative, rgb, rgba, size, App, Bounds, ClipboardEntry, ClipboardItem, Context,
    ContentMask, CursorStyle, ElementId, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, GlobalElementId, ImageFormat, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, ScrollDelta, ScrollWheelEvent, Point, SharedString, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, WrappedLine, Window,
};
use std::ops::Range;
use std::path::PathBuf;

actions!(composer, [Backspace, Delete, WordBackspace, WordDelete, LineBackspace, LineDelete, Left, Right, WordLeft, WordRight, SelLeft, SelRight, SelWordLeft, SelWordRight,
    Up, Down, SelUp, SelDown, Home, End, DocStart, DocEnd, SelHome, SelEnd, SelDocStart, SelDocEnd, SelectAll, Copy, Cut, Paste, Undo, Redo, Newline, CharPalette, Go, GoBack, Tab, BackTab,
    /** a right click in a field: the window opens its menu (`take_field_menu`) */ FieldMenu]);

thread_local! {
    /// The field a right click was in and where, for the window's `FieldMenu` handler (the action carries no data).
    static FIELD_MENU: std::cell::RefCell<Option<(gpui::WeakEntity<Composer>, Point<Pixels>)>> = const { std::cell::RefCell::new(None) };
}
/// The last right-clicked field and the pointer's place, once.
pub fn take_field_menu() -> Option<(gpui::WeakEntity<Composer>, Point<Pixels>)> { FIELD_MENU.with(|m| m.borrow_mut().take()) }
/// Whether Tab and Shift+Tab in a field of this key context move the keyboard to the next or previous field (a form's: a bot's Name then
/// Persona, settings). The message box keeps Tab for its popup, and the palette's search and the find bar are one field over the window.
pub fn tabs_between_fields(ctx: &str) -> bool { /* i18n-ok: key contexts */ matches!(ctx, "AskInput" | "ImpInput") }
/// Text pasted into a one-row field: its line breaks as spaces.
pub fn one_row(s: &str) -> String { s.replace("\r\n", " ").replace(['\r', '\n'], " ") }
/// A right click at `i` keeps the selection when it is inside it (the menu then cuts or copies it), else the caret goes there.
pub fn keeps_selection(sel: &Range<usize>, i: usize) -> bool { !sel.is_empty() && sel.start <= i && i <= sel.end }

pub const MAX_LINES: f32 = 12.0;

/// `*` for every byte of every character, so a byte offset in the secret is the same offset in what is shown.
pub fn mask(s: &str) -> String { let mut o = String::with_capacity(s.len()); for ch in s.chars() { if ch == '\n' { o.push('\n'); } else { for _ in 0..ch.len_utf8() { o.push('*'); } } } o }

pub enum ComposerEvent {
    RemoveImages(Vec<usize>),
    /// A clipboard image (encoded bytes and extension).
    Image { bytes: Vec<u8>, ext: &'static str },
    /// The drawing pad's picture (RGBA, encoded off the UI thread).
    Drawing(Vec<u8>),
    /// Files dropped on the composer or chosen in the picker.
    Files(Vec<PathBuf>),
    /// Enter in an ask's box (key context AskInput).
    Submit,
    /// Shift+Enter in the find bar (key context FindInput): the previous match.
    SubmitBack,
    /// Ctrl-C with nothing selected in the box: the window copies the timeline's selection.
    CopyTimeline,
    /// The suggestion popup is open and Up (-1) or Down (1) was pressed: the highlighted row moves instead of the caret.
    PopupMove(i32),
    /// The popup is open and Tab was pressed: the highlighted row is chosen.
    PopupPick,
    /// Ctrl+A (Cmd+A) in the message box right after a selection in the thread or the document (the box kept the keyboard): the window selects all of that.
    SelectAllTimeline,
    /// Up (-1) or Down (1) in the main message box while it is empty or shows an untouched recalled message: the window brings back what was sent before (`recall`).
    Recall(i32),
}

fn floor_char_boundary(s: &str, i: usize) -> usize {
    let mut o = i.min(s.len());
    while o > 0 && !s.is_char_boundary(o) { o -= 1; }
    o
}
fn caret_line_of(text: &str, head: usize) -> usize {
    text.as_bytes()[..head.min(text.len())].iter().filter(|&&b| b == b'\n').count()
}
fn row_for_offset(rows: &[Row], offset: usize) -> Option<&Row> {
    let idx = rows.partition_point(|r| r.start <= offset);
    idx.checked_sub(1).and_then(|i| rows.get(i))
}
/// The draft's pills (its reference words: `@bot`, `>thread`, `$skill`...): each one's place in the text and the colours of its sigil and of the rest of
/// the word (the pill's box is painted behind the text, in prepaint).
#[derive(Clone, Default)]
pub struct Chips { pub pills: Vec<(Range<usize>, gpui::Hsla, gpui::Hsla)> }
/// The runs of one logical line that starts at `start` of the text: a pill's sigil and the rest of its word in their colours, everything else as `base`.
/// `pills` must be sorted by `r.start`; `cursor` advances monotonically across lines so shaping a multi-line file is O(lines + spans) instead of O(lines * spans).
/// Colours only: the layout measures the same line with no pills and must find the same widths.
fn chip_runs(line: &str, start: usize, base: &TextRun, pills: &[(Range<usize>, gpui::Hsla, gpui::Hsla)], cursor: &mut usize) -> Vec<TextRun> {
    let line_end = start.saturating_add(line.len());
    while *cursor < pills.len() && pills[*cursor].0.end <= start { *cursor += 1; }
    let mut spans: Vec<(usize, usize, gpui::Hsla)> = Vec::new();
    let mut idx = *cursor;
    while idx < pills.len() {
        let (r, mark, name) = &pills[idx];
        if r.start >= line_end { break; }
        idx += 1;
        if r.start >= start && r.end <= line_end && !r.is_empty() && (r.len() > 1 || mark == name) {
            let a = r.start - start;
            let b = r.end - start;
            if !line.is_char_boundary(a) || !line.is_char_boundary(b) || a >= b { continue; }
            if mark == name {
                spans.push((a, b, *mark));
            } else {
                let cut = line[a..b].chars().next().map_or(0, char::len_utf8);
                let mid = (a + cut).min(b);
                if mid > a { spans.push((a, mid, *mark)); }
                if b > mid { spans.push((mid, b, *name)); }
            }
        }
    }
    if spans.is_empty() { return vec![TextRun { len: line.len(), ..base.clone() }]; }
    let (mut runs, mut at) = (Vec::with_capacity(spans.len() * 2 + 1), 0usize);
    for (i, e, color) in spans {
        let i = i.max(at);
        if e <= i { continue; }
        if i > at { runs.push(TextRun { len: i - at, ..base.clone() }); }
        runs.push(TextRun { len: e - i, color, ..base.clone() });
        at = e;
    }
    if at < line.len() { runs.push(TextRun { len: line.len() - at, ..base.clone() }); }
    if runs.is_empty() { runs.push(TextRun { len: line.len(), ..base.clone() }); }
    runs
}
/// How far a pill's box reaches past its word on each side, and how far the caret at its edge stands off it.
const PILL_OUT: f32 = 2.5;

/// One logical line, shaped on its own so an empty line (and a trailing newline) is a row too.
struct Row { offsets: Vec<(usize, usize)>, start: usize, len: usize, top: Pixels, line: Option<WrappedLine> }
// Shaping uses bullet glyphs. Keep the editor and all its ranges in source bytes.
fn display_offset(offsets: &[(usize, usize)], byte: usize, reverse: bool) -> usize {
    if offsets.is_empty() { return byte }
    let n = offsets.partition_point(|&(src, dst)| if reverse { dst <= byte } else { src <= byte });
    let (src, dst) = offsets[n.saturating_sub(1)];
    if reverse { src } else { dst }
}

impl Row {
    fn height(&self, lh: Pixels) -> Pixels { self.line.as_ref().map_or(lh, |l| l.size(lh).height.max(lh)) }
    fn width(&self) -> Pixels { self.line.as_ref().map_or(px(0.), |l| l.width()) }
    fn pos(&self, off: usize, lh: Pixels) -> Point<Pixels> { self.line.as_ref().and_then(|l| l.position_for_index(display_offset(&self.offsets, off.min(self.len), false), lh)).unwrap_or_default() }
    fn hit(&self, p: Point<Pixels>, lh: Pixels) -> usize {
        match &self.line { Some(l) => match l.closest_index_for_position(p, lh) { Ok(i) | Err(i) => display_offset(&self.offsets, i, true).min(self.len) }, None => 0 }
    }
}

/// Shape every logical line of `text` for `width`, with the input method's composition underlined.
fn shape_rows(window: &mut Window, text: &str, base: &TextRun, marked: Option<&Range<usize>>, font_size: Pixels, width: Option<Pixels>, lh: Pixels, chips: &Chips) -> Vec<Row> {
    let sorted_storage;
    let pills: &[(Range<usize>, gpui::Hsla, gpui::Hsla)] = if chips.pills.windows(2).all(|w| w[0].0.start <= w[1].0.start) {
        &chips.pills
    } else {
        let mut v = chips.pills.clone();
        v.sort_by_key(|(r, _, _)| r.start);
        sorted_storage = v;
        &sorted_storage
    };
    let (mut rows, mut start, mut top, mut pill_cursor) = (Vec::new(), 0usize, px(0.), 0usize);
    for l in text.split('\n') {
        let masked = crate::streamer::same_width(l, true);
        let offsets: Vec<_> = masked.as_deref().map(|shown| {
            l.char_indices().map(|(i, _)| i).chain([l.len()])
                .zip(shown.char_indices().map(|(i, _)| i).chain([shown.len()])).collect()
        }).unwrap_or_default();
        let line = if l.is_empty() { None } else {
            let m = marked.and_then(|m| { let (a, b) = (m.start.max(start), m.end.min(start + l.len())); (a < b).then(|| a - start..b - start) });
            let mut runs = if m.is_none() && !pills.is_empty() { chip_runs(l, start, base, pills, &mut pill_cursor) } else { runs_for(l.len(), base, m.as_ref()) };
            if !offsets.is_empty() {
                let mut at = 0;
                for run in &mut runs {
                    let end = at + run.len;
                    run.len = display_offset(&offsets, end, false) - display_offset(&offsets, at, false);
                    at = end;
                }
            }
            window.text_system().shape_text(SharedString::from(masked.unwrap_or_else(|| l.to_string())), font_size, &runs, width, None).ok().and_then(|v| v.into_iter().next())
        };
        let row = Row { offsets, start, len: l.len(), top, line };
        top += row.height(lh); start += l.len() + 1; rows.push(row);
    }
    rows
}

// GPUI remembers the last text field across activation changes. A native child can
// also own the keyboard without deactivating its containing window.
fn owns_keyboard(active: bool, focused: bool, native_keys: bool) -> bool {
    active && focused && !native_keys
}

pub struct Composer {
    pub native_keys: bool,
    focus: FocusHandle,
    ed: Editor,
    pub content: SharedString,
    /// Set by the window each frame: the suggestion popup is showing, so Up/Down/Tab drive it.
    pub popup_open: bool,
    /// The draft's reference words the hub has a word about (`@bot`, `>thread`, `$skill`...) and the word being typed (screens/pills.rs): each but that one is drawn as a pill and is one thing to the caret.
    pills: super::pills::Draft,
    placeholder: SharedString,
    rows: Vec<Row>,
    bounds: Option<Bounds<Pixels>>,
    line_height: Pixels,
    scroll_y: Pixels,
    /// A one-row box's sideways scroll (its text never wraps: `scroll_x` keeps the caret in view).
    scroll_x: Pixels,
    /// The text's full height as last laid out (`scroll_y` runs over 0..total - view).
    total_h: Pixels,
    /// The width the text was last wrapped at when painted: the layout measures the box's height at it, so the box is always as tall as the rows
    /// drawn in it (taffy may measure at another width than the one it then gives the box, and the last row was drawn under the border).
    painted_w: Option<Pixels>,
    /// What the view last followed the caret for (text, caret, box size): prepaint follows the caret again only when it changes, so a wheel scroll stays put.
    followed: Option<(u64, gpui::Size<Pixels>)>,
    selecting: bool,
    blink: super::blink::Blink,
    pub light: bool,
    /// Show every character as `*` (same byte length, so offsets stay exact); copy and cut give nothing.
    pub masked: bool,
    /// The most rows the box is tall (`MAX_LINES`); a one-row box (a row's rename) scrolls to the caret's row instead of growing over its neighbours.
    pub max_lines: f32,
    ctx: &'static str,
    /// A selection was made elsewhere in the window (the thread's, `drop_selection`) and nothing was done in the box since: Ctrl+A selects all there.
    elsewhere: bool,
    /// The message brought back by Up (its place among the messages sent, newest first, and its text); the box still showing that text is "untouched".
    pub recalled: Option<(usize, String)>,
    /// The Files tab's code editor (context "CodeInput", screens/codeedit.rs): no pills, Enter is a new line, Tab indents, and the text takes `syntax`'s colours.
    pub code: bool,
    /// Colour spans over the text (byte ranges, sorted, not overlapping): syntax highlighting, and the find bar's matches (`marks`, painted behind).
    pub syntax: Vec<(Range<usize>, gpui::Hsla)>,
    pub marks: Vec<Range<usize>>,
    /// Line numbers painted in this many pixels left of the text (the parent leaves that padding); 0 for none.
    pub gutter: f32,
}

impl EventEmitter<ComposerEvent> for Composer {}

pub fn ext_of(f: ImageFormat) -> &'static str {
    match f { ImageFormat::Png => "png", ImageFormat::Jpeg => "jpg", ImageFormat::Webp => "webp", ImageFormat::Gif => "gif", ImageFormat::Bmp => "bmp", ImageFormat::Tiff => "tiff", ImageFormat::Svg => "svg", #[allow(unreachable_patterns)] _ => "png" }
}

impl Composer {
    pub fn has_keyboard(&self, window: &Window) -> bool {
        owns_keyboard(window.is_window_active(), self.focus.is_focused(window), self.native_keys)
    }

    /* i18n-ok: key contexts */ pub fn new(cx: &mut Context<Self>) -> Self { Self::with_context(cx, "Composer") }
    /// A composer with its own key context: "Composer" sends on Enter (main.rs), "AskInput" emits Submit.
    pub fn with_context(cx: &mut Context<Self>, ctx: &'static str) -> Self {
        /* i18n-ok: the hint, drawn through trs by shown_placeholder */ Self { native_keys: false, blink: Default::default(), light: false, masked: false, max_lines: MAX_LINES, ctx, focus: cx.focus_handle().tab_stop(tabs_between_fields(ctx)), ed: Editor::default(), content: "".into(), popup_open: false, pills: Default::default(), placeholder: "Ask anything: @bot, >thread, ~machine, %project, #room, &model, $skill, /btw".into(),
            rows: vec![], bounds: None, line_height: px(20.), scroll_y: px(0.), scroll_x: px(0.), total_h: px(0.), painted_w: None, followed: None, selecting: false, elsewhere: false, recalled: None,
            code: ctx == "CodeInput", syntax: vec![], marks: vec![], gutter: 0. }
    }
    /// A field of one line (a search, a name, an address): it never wraps in its box, whatever the text size; it scrolls sideways to the caret.
    pub fn one_row(cx: &mut Context<Self>, ctx: &'static str) -> Self { Self { max_lines: 1., ..Self::with_context(cx, ctx) } }
    fn display_text(&self) -> SharedString {
        if self.content.is_empty() { return self.shown_placeholder(); }
        if self.masked { return mask(&self.content).into(); }
        self.content.clone()
    }

    pub fn set(&mut self, text: String, cx: &mut Context<Self>) { self.ed.set(&text); self.pills.live = None; self.sync(cx); }
    /// The draft's reference words as the hub knows them (word, a `$word` that names no skill): the box draws each as a pill. True when that changed what is drawn.
    pub fn set_skills(&mut self, known: Vec<(String, bool)>, cx: &mut Context<Self>) -> bool { if self.pills.known == known { return false } self.pills.known = known; cx.notify(); true }
    /// The pills of the draft as drawn now: each one's place and whether it names no skill.
    pub fn pill_marks(&self) -> Vec<(Range<usize>, bool)> { if self.masked || self.code { vec![] } else { self.pills.marks(self.ed.text()) } }
    /// The editor's text model (the code editor's find and replace select and replace through it).
    pub fn editor_mut(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Editor)) { self.edit(cx, f); }
    /// Scroll so the caret's row shows (a find's match): the next frame follows the caret again.
    pub fn reveal_caret(&mut self, cx: &mut Context<Self>) { self.followed = None; cx.notify(); }
    /// Replace the draft text and place the caret at UTF-8 byte offset `caret` (clamped to a char boundary).
    pub fn set_with_caret(&mut self, text: String, caret: usize, cx: &mut Context<Self>) {
        self.ed.set(&text); self.pills.live = None;
        let mut c = caret.min(self.ed.text().len());
        while c > 0 && !self.ed.text().is_char_boundary(c) { c -= 1; }
        self.ed.place(c, false);
        self.sync(cx);
    }
    pub fn dictate(&mut self, range: std::ops::Range<usize>, with: &str, caret: usize, cx: &mut Context<Self>) { self.ed.dictate(range, with, caret); self.pills.live = None; self.sync(cx); }
    pub fn set_placeholder(&mut self, text: &str) { self.placeholder = text.to_string().into(); }
    /// The hint as drawn: English in the code, in the language in force on screen (measured and painted the same).
    fn shown_placeholder(&self) -> SharedString { crate::i18n::trs(&self.placeholder).into() }
    /// Move the caret one character: `dir` < 0 back, else forward.
    pub fn caret(&mut self, dir: i32, cx: &mut Context<Self>) { self.pill_key(cx, |d, e| if !d.step(e, dir, false) { if dir < 0 { e.left(false, false) } else { e.right(false, false) } }); }
    pub fn reset(&mut self) { self.ed.set(""); self.pills.live = None; self.content = "".into(); self.rows.clear(); self.scroll_y = px(0.); self.scroll_x = px(0.); self.followed = None; }
    pub fn uploaded_images(&mut self, batches: &mut Vec<super::image_tokens::Batch>, thread: &str, paths: &[String], cx: &mut Context<Self>) {
        self.set_images(paths.len(), cx);
        if batches.is_empty() { return }
        super::image_tokens::received(batches, thread, paths, &mut self.ed);
        if self.ed.text() != self.content.as_ref() { self.sync(cx); }
    }
    pub fn discard_images(&mut self, count: usize, removed: &[usize], cx: &mut Context<Self>) {
        super::image_tokens::discard(&mut self.ed, count, removed);
        self.set_images(count - removed.len(), cx);
        self.sync(cx);
    }
    pub fn set_images(&mut self, count: usize, cx: &mut Context<Self>) {
        if self.pills.images != count { self.pills.images = count; cx.notify(); }
    }
    pub fn editor(&self) -> &Editor { &self.ed }
    /// All of the text selected with the caret at its start (the anchor at the end): a one-row box opened this way (a rename) shows where
    /// the text begins, End shows its end, and typing still replaces it all.
    pub fn select_everything(&mut self, cx: &mut Context<Self>) { self.edit(cx, |e| { let n = e.text().len(); e.set_selection(n..0) }); }
    /// A selection made elsewhere in the window (the timeline's) is the one to copy: this one goes, the caret stays where it was.
    pub fn drop_selection(&mut self, cx: &mut Context<Self>) { self.elsewhere = true; if !self.ed.selection().is_empty() { let h = self.ed.head(); self.ed.set_selection(h..h); cx.notify(); } }
    /// Insert a selected excerpt formatted as a Markdown blockquote at the caret/selection as one undoable edit.
    pub fn insert_quote(&mut self, selected: &str, cx: &mut Context<Self>) {
        let t = self.ed.text();
        let start = floor_char_boundary(t, self.ed.selection().start);
        let ins = format_quote_insert(&t[..start], selected);
        if !ins.is_empty() { self.edit(cx, |e| e.insert(&ins)); }
    }
    pub fn insert_context(&mut self, context: &str, cx: &mut Context<Self>) {
        let t = self.ed.text();
        let start = floor_char_boundary(t, self.ed.selection().start);
        let ins = format_context_insert(&t[..start], context);
        if !ins.is_empty() { self.edit(cx, |e| e.insert(&ins)); }
    }
    /// For the right-click menu: (a selection that may be cut or copied, any text to select).
    pub fn menu_state(&self) -> (bool, bool) { (!self.masked && !self.ed.selection().is_empty(), !self.ed.is_empty()) }
    /// A right-click menu item ("cut", "copy", "paste", "all"): what its key does.
    pub fn menu_do(&mut self, what: &str, window: &mut Window, cx: &mut Context<Self>) {
        match what { "cut" => self.cut(&Cut, window, cx), "copy" => self.copy(&Copy, window, cx), "paste" => self.paste(&Paste, window, cx), "all" => { self.elsewhere = false; self.select_all(&SelectAll, window, cx) } _ => {} }
    }
    fn sync(&mut self, cx: &mut Context<Self>) { self.elsewhere = false; self.content = self.ed.text().to_string().into(); cx.notify(); }
    fn edit(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Editor)) { self.settled(cx, false, f); }
    /// A key or a click on the text: `f` does it, then the pills settle (screens/pills.rs `Draft::settle`): the word being typed is found again, and a caret
    /// left inside a pill goes to an edge, the nearer one for a click (`nearest`).
    fn settled(&mut self, cx: &mut Context<Self>, nearest: bool, f: impl FnOnce(&mut Editor)) {
        if self.code { f(&mut self.ed); return self.sync(cx); }
        if !super::pills::has_sigil(self.ed.text()) { f(&mut self.ed); self.pills.settle(&mut self.ed, "", 0, nearest); return self.sync(cx); }
        let (old, head) = (self.ed.text().to_string(), self.ed.head());
        f(&mut self.ed); self.pills.settle(&mut self.ed, &old, head, nearest);
        if self.pills.images > 0 && old != self.ed.text() {
            let removed = super::image_tokens::lost(&old, self.ed.text(), self.pills.images);
            if !removed.is_empty() { cx.emit(ComposerEvent::RemoveImages(removed)); }
        }
        self.sync(cx);
    }
    /// A key that a pill at the caret takes: Left and Right cross it, Backspace and Delete remove it; else `f`, the editor's own.
    fn pill_key(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&super::pills::Draft, &mut Editor)) { let d = self.pills.clone(); self.settled(cx, false, |e| f(&d, e)); }

    // ---- actions
    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) { self.pill_key(cx, |d, e| if !d.remove(e, -1) { e.backspace(false) }); }
    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) { self.pill_key(cx, |d, e| if !d.remove(e, 1) { e.delete(false) }); }
    fn word_backspace(&mut self, _: &WordBackspace, _: &mut Window, cx: &mut Context<Self>) { self.pill_key(cx, |d, e| if !d.remove(e, -1) { e.backspace(true) }); }
    fn word_delete(&mut self, _: &WordDelete, _: &mut Window, cx: &mut Context<Self>) { self.pill_key(cx, |d, e| if !d.remove(e, 1) { e.delete(true) }); }
    fn line_backspace(&mut self, _: &LineBackspace, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| e.backspace_line()); }
    fn line_delete(&mut self, _: &LineDelete, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| e.delete_line()); }
    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) { self.pill_key(cx, |d, e| if !d.step(e, -1, false) { e.left(false, false) }); }
    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) { self.pill_key(cx, |d, e| if !d.step(e, 1, false) { e.right(false, false) }); }
    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| e.left(false, true)); }
    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| e.right(false, true)); }
    fn sel_left(&mut self, _: &SelLeft, _: &mut Window, cx: &mut Context<Self>) { self.pill_key(cx, |d, e| if !d.step(e, -1, true) { e.left(true, false) }); }
    fn sel_right(&mut self, _: &SelRight, _: &mut Window, cx: &mut Context<Self>) { self.pill_key(cx, |d, e| if !d.step(e, 1, true) { e.right(true, false) }); }
    fn sel_word_left(&mut self, _: &SelWordLeft, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| e.left(true, true)); }
    fn sel_word_right(&mut self, _: &SelWordRight, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| e.right(true, true)); }
    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| e.home(false)); }
    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| e.end(false)); }
    fn sel_home(&mut self, _: &SelHome, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| e.home(true)); }
    fn sel_end(&mut self, _: &SelEnd, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| e.end(true)); }
    fn doc_start(&mut self, _: &DocStart, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| e.doc_start(false)); }
    fn doc_end(&mut self, _: &DocEnd, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| e.doc_end(false)); }
    fn sel_doc_start(&mut self, _: &SelDocStart, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| e.doc_start(true)); }
    fn sel_doc_end(&mut self, _: &SelDocEnd, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| e.doc_end(true)); }
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        // just after a selection in the thread (the box kept the keyboard, as it does): all of the thread, as a page's Ctrl+A
        /* i18n-ok: a key context */ if self.elsewhere && self.ctx == "Composer" { cx.emit(ComposerEvent::SelectAllTimeline); return }
        self.edit(cx, |e| e.select_all());
    }
    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| { e.undo(); }); }
    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) { self.edit(cx, |e| { e.redo(); }); }
    fn go(&mut self, _: &Go, _: &mut Window, cx: &mut Context<Self>) { cx.emit(ComposerEvent::Submit); }
    fn go_back(&mut self, _: &GoBack, _: &mut Window, cx: &mut Context<Self>) { cx.emit(ComposerEvent::SubmitBack); }
    fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) { if self.max_lines <= 1.0 { return; } self.edit(cx, |e| e.newline()); }
    fn palette(&mut self, _: &CharPalette, window: &mut Window, _: &mut Context<Self>) { window.show_character_palette(); }
    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) { if self.popup_open { cx.emit(ComposerEvent::PopupMove(-1)); } else if self.recalling() { cx.emit(ComposerEvent::Recall(-1)); } else { self.vertical(-1, false, cx); } }
    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) { if self.popup_open { cx.emit(ComposerEvent::PopupMove(1)); } else if self.recalling() && recalled_at(self.ed.text(), self.recalled.as_ref()).is_some() { cx.emit(ComposerEvent::Recall(1)); } else { self.vertical(1, false, cx); } }
    /// Up and Down bring back sent messages: the main message box only, while it is empty or shows a recalled message as it was brought back.
    /* i18n-ok: a key context */ fn recalling(&self) -> bool { self.ctx == "Composer" && untouched(self.ed.text(), self.recalled.as_ref()) }
    fn tab(&mut self, _: &Tab, window: &mut Window, cx: &mut Context<Self>) { if self.code { return self.edit(cx, |e| e.insert("    ")); } if self.popup_open { cx.emit(ComposerEvent::PopupPick); } else if tabs_between_fields(self.ctx) { window.focus_next(); } }
    fn back_tab(&mut self, _: &BackTab, window: &mut Window, _: &mut Context<Self>) { if !self.popup_open && tabs_between_fields(self.ctx) { window.focus_prev(); } }
    fn sel_up(&mut self, _: &SelUp, _: &mut Window, cx: &mut Context<Self>) { self.vertical(-1, true, cx); }
    fn sel_down(&mut self, _: &SelDown, _: &mut Window, cx: &mut Context<Self>) { self.vertical(1, true, cx); }
    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.masked { return; }
        if !self.ed.selection().is_empty() { cx.write_to_clipboard(ClipboardItem::new_string(self.ed.selected().to_string())); } else { cx.emit(ComposerEvent::CopyTimeline); }
    }
    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if self.masked { return; }
        let s = self.ed.cut(); if !s.is_empty() { cx.write_to_clipboard(ClipboardItem::new_string(s)); self.sync(cx); }
    }
    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        let mut text = String::new();
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => cx.emit(ComposerEvent::Image { bytes: image.bytes.clone(), ext: ext_of(image.format) }),
                ClipboardEntry::String(s) => text.push_str(s.text()),
                ClipboardEntry::File(_) => {}
                #[allow(unreachable_patterns)] _ => {}
            }
        }
        if self.max_lines <= 1.0 { text = one_row(&text) }
        if !text.is_empty() { self.edit(cx, |e| e.insert(&text)); }
    }

    // ---- geometry
    /// Move by one visual row, so wrapped lines behave as lines.
    fn vertical(&mut self, dir: i32, extend: bool, cx: &mut Context<Self>) {
        let at = self.point_of(self.ed.head());
        let target = at.map(|p| point(p.x, p.y + self.line_height * (dir as f32 + 0.5) - self.line_height * 0.5));
        if let Some((t, i)) = target.and_then(|t| self.index_at_local(t).map(|i| (t, i))) {
            // at the first or last row the key goes to the document edge, as in a textarea; below the last row the hit test gives 0, not a place on that row
            let below = self.rows.last().map_or(false, |r| t.y >= r.top + r.height(self.line_height));
            let to = if dir < 0 && t.y < px(0.) { 0 } else if dir > 0 && (below || i == self.ed.head()) { self.ed.text().len() } else { i };
            self.edit(cx, |e| e.place(to, extend));
        } else {
            self.edit(cx, |e| if dir < 0 { e.up(extend) } else { e.down(extend) });
        }
    }
    /// Position of a byte offset in the text's own coordinates (before scroll).
    fn point_of(&self, offset: usize) -> Option<Point<Pixels>> {
        let row = row_for_offset(&self.rows, offset)?;
        let p = row.pos(offset - row.start, self.line_height);
        Some(point(p.x, row.top + p.y))
    }
    fn index_at_local(&self, p: Point<Pixels>) -> Option<usize> {
        if self.rows.is_empty() { return None; }
        if p.y < px(0.) { return Some(0); }
        let idx = self.rows.partition_point(|r| r.top <= p.y).saturating_sub(1);
        let row = &self.rows[idx];
        let hit = row.start + row.hit(point(p.x, p.y - row.top), self.line_height);
        // Masked non-ASCII scalars span several marks. Never place the caret inside a scalar.
        let mut offset = hit.min(self.content.len());
        while !self.content.is_char_boundary(offset) { offset -= 1; }
        Some(offset)
    }
    fn index_at(&self, window_pos: Point<Pixels>) -> usize {
        let Some(b) = self.bounds else { return 0 };
        self.index_at_local(point(window_pos.x - b.left() + self.scroll_x, window_pos.y - b.top() + self.scroll_y)).unwrap_or(0)
    }

    // ---- mouse
    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        self.selecting = true;
        let i = self.index_at(e.position);
        match e.click_count {
            2 => self.settled(cx, true, |ed| ed.select_word_at(i)),
            n if n >= 3 => self.settled(cx, true, |ed| ed.select_line_at(i)),
            _ if e.modifiers.shift => self.settled(cx, true, |ed| ed.extend_chars(i)),
            _ => self.settled(cx, true, |ed| ed.place(i, false)),
        }
        if e.click_count >= 2 { self.to_primary(cx); }
    }
    /// A drag: by character after a click, by word after a double click, by line after a triple (`Editor::drag_to`).
    fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selecting { let i = self.index_at(e.position); self.settled(cx, true, |ed| ed.drag_to(i)); }
    }
    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) { if std::mem::take(&mut self.selecting) { self.to_primary(cx); } }
    /// A selection made with the mouse is the PRIMARY selection on Linux (middle click pastes it in other programs); a secret's never is.
    fn to_primary(&self, cx: &mut Context<Self>) {
        #[cfg(target_os = "linux")]
        if !self.masked && !self.ed.selection().is_empty() { cx.write_to_primary(ClipboardItem::new_string(self.ed.selected().to_string())); }
        #[cfg(not(target_os = "linux"))]
        let _ = cx;
    }
    /// Middle click on Linux: the PRIMARY selection goes in where the pointer is, as one undo step (a one-row field gets it on one row).
    fn middle_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "linux")]
        {
            cx.stop_propagation();
            window.focus(&self.focus);
            let i = self.index_at(e.position);
            let text = cx.read_from_primary().and_then(|c| c.text()).map(|t| if self.max_lines <= 1.0 { one_row(&t) } else { t });
            self.edit(cx, |ed| { ed.place(i, false); if let Some(t) = text { ed.insert(&t); } });
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (e, window, cx);
    }
    /// Right click: the keyboard comes here, the caret goes to the pointer unless it is inside the selection, and the window opens the
    /// field's menu (Cut, Copy, Paste, Select all) through `FieldMenu`.
    fn right_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.focus(&self.focus);
        let i = self.index_at(e.position);
        if !keeps_selection(&self.ed.selection(), i) { self.settled(cx, true, |ed| ed.place(i, false)); }
        FIELD_MENU.with(|m| *m.borrow_mut() = Some((cx.entity().downgrade(), e.position)));
        window.dispatch_action(Box::new(FieldMenu), cx);
    }
    /// The wheel or trackpad scrolls the text inside the box (the caret stays); the event goes on to the thread behind when the box has nothing to scroll that way.
    fn wheel(&mut self, e: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.bounds else { return };
        let to = wheel_scroll(self.scroll_y, wheel_dy(&e.delta, self.line_height), self.total_h, b.size.height.max(self.line_height));
        if to != self.scroll_y { self.scroll_y = to; cx.stop_propagation(); cx.notify(); }
    }

    // ---- utf16 for the input method
    fn to16(&self, offset: usize) -> usize { let t = self.ed.text(); t[..floor_char_boundary(t, offset)].encode_utf16().count() }
    fn from16(&self, offset: usize) -> usize {
        let (mut u8, mut u16) = (0, 0);
        for ch in self.ed.text().chars() { if u16 >= offset { break; } u16 += ch.len_utf16(); u8 += ch.len_utf8(); }
        u8
    }
    fn r16(&self, r: &Range<usize>) -> Range<usize> { self.to16(r.start)..self.to16(r.end) }
    fn r8(&self, r: &Range<usize>) -> Range<usize> { self.from16(r.start)..self.from16(r.end) }
}

impl EntityInputHandler for Composer {
    fn text_for_range(&mut self, r: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let r8 = self.r8(&r); let (a, b) = (r8.start.min(r8.end), r8.end.max(r8.start)); actual.replace(self.r16(&(a..b))); self.ed.text().get(a..b).map(str::to_string)
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let sel = self.ed.selection();
        Some(UTF16Selection { range: self.r16(&sel), reversed: self.ed.head() < sel.end && !sel.is_empty() })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> { self.ed.marked.as_ref().map(|r| self.r16(r)) }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) { self.ed.marked = None; }
    fn replace_text_in_range(&mut self, r: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        let r8 = r.map(|r| self.r8(&r));
        self.settled(cx, false, |e| e.ime(r8, text, false, None));
    }
    fn replace_and_mark_text_in_range(&mut self, r: Option<Range<usize>>, text: &str, sel: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        let r8 = r.map(|r| self.r8(&r));
        // the selection is relative to the new text, in utf16
        let sel8 = sel.map(|s| { let f = |o: usize| { let (mut b, mut u) = (0, 0); for ch in text.chars() { if u >= o { break; } u += ch.len_utf16(); b += ch.len_utf8(); } b }; f(s.start)..f(s.end) });
        self.settled(cx, false, |e| e.ime(r8, text, true, sel8));
    }
    fn bounds_for_range(&mut self, r: Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let r8 = self.r8(&r);
        let a = self.point_of(r8.start)?; let b = self.point_of(r8.end).unwrap_or(a);
        let l = bounds.left() - self.scroll_x;
        Some(Bounds::from_corners(point(l + a.x, bounds.top() + a.y - self.scroll_y), point(l + b.x.max(a.x + px(1.)), bounds.top() + a.y - self.scroll_y + self.line_height)))
    }
    fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let i = self.index_at(p); Some(self.to16(i))
    }
}

struct Element_ { input: Entity<Composer> }
struct Prepaint { rows: Vec<Row>, carets: Vec<gpui::PaintQuad>, sel: Vec<gpui::PaintQuad>, /** the pills' boxes, behind the text */ pills: Vec<gpui::PaintQuad>, empty: bool, scroll: Pixels, scroll_x: Pixels, total: Pixels, follow_sig: (u64, gpui::Size<Pixels>) }

impl IntoElement for Element_ { type Element = Self; fn into_element(self) -> Self { self } }

fn runs_for(len: usize, base: &TextRun, marked: Option<&Range<usize>>) -> Vec<TextRun> {
    match marked {
        Some(m) if m.end <= len => [(m.start, false), (m.end - m.start, true), (len - m.end, false)].into_iter().filter(|(l, _)| *l > 0)
            .map(|(l, under)| TextRun { len: l, underline: under.then(|| UnderlineStyle { color: Some(base.color), thickness: px(1.), wavy: false }), ..base.clone() }).collect(),
        _ => vec![TextRun { len, ..base.clone() }],
    }
}


/// The width the layout measures the box's rows at: the width the box was last painted at, else what the layout offers. Taffy measures
/// a leaf at widths that need not be the one it gives it; measured at another width, a row that just fit wrapped once more when painted and the
/// last row was drawn under the box's border, over the line below it.
/// A box painted with no room (a pane shut to nothing) does not count.
pub fn measure_wrap(painted: Option<Pixels>, offered: Option<Pixels>) -> Option<Pixels> { painted.filter(|w| *w > px(8.)).or(offered) }
/// Wrap width passed to `shape_rows`: a one-row box never wraps, its text or its placeholder (it scrolls sideways: `scroll_x`).
pub fn wrap_width_for(max_lines: f32, width: Option<Pixels>) -> Option<Pixels> {
    if max_lines <= 1.0 { None } else { width }
}

/// A one-row box's sideways scroll: the caret (`caret_x`, in the text's own coordinates) stays inside the box (`box_w`) with a small margin,
/// the text's end (`text_w`, plus the caret after it) never leaves empty space at the right, and a text that fits is not scrolled at all.
pub fn scroll_x(was: Pixels, caret_x: Pixels, text_w: Pixels, box_w: Pixels) -> Pixels {
    let end = text_w + px(2.);
    if end <= box_w { return px(0.) }
    let m = px(12.).min(box_w / 4.);
    let mut s = was;
    if caret_x - s > box_w - m { s = caret_x - (box_w - m) }
    if caret_x - s < m { s = caret_x - m }
    s.min(end - box_w).max(px(0.))
}

impl gpui::Element for Element_ {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;
    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> { None }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let input = self.input.read(cx);
        let text = input.display_text();
        let style = window.text_style();
        let (max_lines, painted_w) = (input.max_lines, input.painted_w);
        let (font_size, lh) = (style.font_size.to_pixels(window.rem_size()), window.line_height());
        let base = TextRun { len: text.len(), font: style.font(), color: style.color, background_color: None, underline: None, strikethrough: None };
        let layout = window.request_measured_layout(Style { size: gpui::Size { width: relative(1.).into(), height: gpui::Length::Auto }, ..Default::default() }, move |known, avail, window, _| {
            let w = known.width.or(match avail.width { gpui::AvailableSpace::Definite(w) => Some(w), _ => None });
            let rows = shape_rows(window, &text, &base, None, font_size, wrap_width_for(max_lines, measure_wrap(painted_w, w)), lh, &Chips::default());
            let h = rows.last().map_or(lh, |r| r.top + r.height(lh));
            size(w.unwrap_or(px(100.)), h.max(lh).min(lh * max_lines))
        });
        (layout, ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Prepaint {
        let input = self.input.read(cx);
        let light = input.light;
        let style = window.text_style();
        let (font_size, lh) = (style.font_size.to_pixels(window.rem_size()), window.line_height());
        let empty = input.content.is_empty();
        let text = input.display_text();
        let color = if empty { theme::color(light, "faint").into() } else { style.color };
        let base = TextRun { len: text.len(), font: style.font(), color, background_color: None, underline: None, strikethrough: None };
        let marked = if empty { None } else { input.ed.marked.clone() };
        let marks = if empty || marked.is_some() { vec![] } else { input.pill_marks() };
        // a pill: its sigil in the accent and the rest of the word as the text around it; a `$word` that names no skill is dim
        let chips = if empty || input.masked { Chips::default() } else if input.code { Chips { pills: input.syntax.iter().map(|(r, c)| (r.clone(), *c, *c)).collect() } } else { let a = theme::color(light, "accent");
            Chips { pills: marks.iter().map(|(r, missing)| if *missing { (r.clone(), theme::color(light, "faint").into(), theme::color(light, "dim").into()) } else { (r.clone(), a.into(), style.color) }).collect() } };
        // a one-row box's hint longer than the box ends in an ellipsis (its text scrolls)
        let text = if empty && input.max_lines <= 1.0 { window.text_system().line_wrapper(style.font(), font_size).truncate_line(text, bounds.size.width, "…", &mut vec![base.clone()]) } else { text };
        let rows = shape_rows(window, &text, &base, marked.as_ref(), font_size, wrap_width_for(input.max_lines, Some(bounds.size.width)), lh, &chips);
        let total = rows.last().map_or(lh, |r| r.top + r.height(lh));
        // keep the caret in view, but only when the text, the caret or the box changed since the last frame: otherwise a wheel scroll would be pulled back
        let head = input.ed.head();
        let follow_sig = (super::blink::sig(&input.content, head, input.ed.selection().start), bounds.size);
        let follow = input.followed != Some(follow_sig);
        let caret_y = if !follow { None } else if empty { Some(px(0.)) } else { row_for_offset(&rows, head).map(|r| r.top + r.pos(head - r.start, lh).y) };
        // a box squeezed under one row (a parent with a fixed height) never scrolls: that flipped the text 1-2 px every frame
        let view = bounds.size.height.max(lh);
        let scroll = view_scroll(input.scroll_y, caret_y, lh, view, total);
        // a one-row box: sideways to the caret (on a change only, as above); a box of more rows wraps and never scrolls sideways
        let sx = if input.max_lines > 1.0 || empty { px(0.) } else {
            let text_w = rows.iter().map(Row::width).fold(px(0.), |a, b| a.max(b));
            let caret_x = if follow { row_for_offset(&rows, head).map_or(px(0.), |r| r.pos(head - r.start, lh).x) } else { input.scroll_x + bounds.size.width / 2. };
            scroll_x(input.scroll_x, caret_x, text_w, bounds.size.width)
        };
        let origin = point(bounds.left() - sx, bounds.top() - scroll);
        let (accent, mut sel, mut carets) = (theme::color(light, "accent"), Vec::new(), Vec::new());
        let range = input.ed.selection();
        // the pills' boxes: the accent's tint with its border around a skill's word, a dashed dim border around a word that names none; a word wrapped
        // over two rows (longer than the box is wide) gets a box on each
        let out = px(PILL_OUT * crate::scale::s());
        let mut pill_quads = Vec::new();
        for (r, missing) in &marks {
            let Some(row) = row_for_offset(&rows, r.start) else { continue };
            let (pa, pb) = (row.pos(r.start - row.start, lh), row.pos(r.end - row.start, lh));
            // a pill a soft wrap put at a row's start: its first place is given as the end of the row above, so its box starts where its word does
            let after = row.pos(r.start + 1 - row.start, lh);
            let pa = if after.y != pa.y { point(px(0.), after.y) } else { pa };
            let (bg, border): (gpui::Hsla, gpui::Hsla) = if *missing { (gpui::transparent_black(), theme::color(light, "faint").into()) } else { let a: gpui::Hsla = accent.into(); (a.opacity(0.12), a.opacity(0.45)) };
            let mut boxed = |x0: Pixels, x1: Pixels, y: Pixels| pill_quads.push(gpui::quad(Bounds::from_corners(point(origin.x + x0 - out, origin.y + row.top + y + px(1.)), point(origin.x + x1 + out, origin.y + row.top + y + lh - px(1.))),
                gpui::Corners::default(), bg, gpui::Edges::all(px(1.)), border, if *missing { gpui::BorderStyle::Dashed } else { gpui::BorderStyle::Solid }));
            if pa.y == pb.y { boxed(pa.x, pb.x, pa.y); } else { boxed(pa.x, row.width(), pa.y); let mut y = pa.y + lh; while y < pb.y { boxed(px(0.), row.width(), y); y += lh; } boxed(px(0.), pb.x, pb.y); }
        }
        // the caret at a pill's edge stands just outside its box
        let caret_dx = |at: usize| marks.iter().find_map(|(r, _)| if r.end == at { Some(out + px(1.)) } else if r.start == at { Some(-out - px(2.)) } else { None }).unwrap_or(px(0.));
        if empty || range.is_empty() {
            let at = if empty { Some(point(px(0.), px(0.))) } else { row_for_offset(&rows, head).map(|r| { let p = r.pos(head - r.start, lh); point(p.x, r.top + p.y) }) };
            if let Some(p) = at { carets.push(fill(Bounds::new(point(origin.x + p.x + if empty { px(0.) } else { caret_dx(head) }, origin.y + p.y), size(px(2.), lh)), accent)); }
        } else {
            let c = super::select::highlight(light); let w = bounds.size.width;
            for r in &rows {
                let end = r.start + r.len;
                let (a, b) = (range.start.max(r.start), range.end.min(end));
                if range.end < r.start || range.start > end || a > b { continue; }
                let (pa, pb) = (r.pos(a - r.start, lh), r.pos(b - r.start, lh));
                let nl = range.end > end && b == end; // the selection continues past this line's newline
                let right = |x: Pixels| if nl { w.max(x) } else { x };
                if pa.y == pb.y { sel.push(fill(Bounds::from_corners(point(origin.x + pa.x, origin.y + r.top + pa.y), point(origin.x + right(pb.x.max(pa.x + px(if nl { 6. } else { 0. }))), origin.y + r.top + pa.y + lh)), c)); }
                else {
                    let mut y = pa.y;
                    sel.push(fill(Bounds::from_corners(point(origin.x + pa.x, origin.y + r.top + y), point(origin.x + w, origin.y + r.top + y + lh)), c));
                    y += lh;
                    while y < pb.y { sel.push(fill(Bounds::from_corners(point(origin.x, origin.y + r.top + y), point(origin.x + w, origin.y + r.top + y + lh)), c)); y += lh; }
                    sel.push(fill(Bounds::from_corners(point(origin.x, origin.y + r.top + pb.y), point(origin.x + right(pb.x), origin.y + r.top + pb.y + lh)), c));
                }
            }
        }
        // the find bar's matches: a warm tint behind each (one row's part each, as a selection is drawn)
        if !empty && !input.marks.is_empty() {
            let tint: gpui::Hsla = gpui::Hsla::from(theme::color(light, "warn")).opacity(0.28);
            for m in &input.marks {
                let Some(r) = row_for_offset(&rows, m.start) else { continue };
                if m.end > r.start + r.len { continue }
                let (pa, pb) = (r.pos(m.start - r.start, lh), r.pos(m.end - r.start, lh));
                if pa.y == pb.y { pill_quads.push(fill(Bounds::from_corners(point(origin.x + pa.x, origin.y + r.top + pa.y), point(origin.x + pb.x.max(pa.x + px(2.)), origin.y + r.top + pa.y + lh)), tint)); }
            }
        }
        Prepaint { rows, carets, sel, pills: pill_quads, empty, scroll, scroll_x: sx, total, follow_sig }
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&gpui::InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), pre: &mut Prepaint, window: &mut Window, cx: &mut App) {
        let focused = self.input.read(cx).has_keyboard(window);
        let focus = self.input.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.input.clone()), cx);
        let lh = window.line_height();
        let origin = point(bounds.left() - pre.scroll_x, bounds.top() - pre.scroll);
        // a pill at a row's start or end reaches a little past the text's own box, into the padding around it (a one-row box scrolls sideways and keeps its edge)
        let side = if self.input.read(cx).max_lines > 1.0 { px((PILL_OUT + 2.) * crate::scale::s()) } else { px(0.) };
        let mask = Bounds::from_corners(point(bounds.left() - side, bounds.top()), point(bounds.right() + side, bounds.bottom()));
        let gutter = px(self.input.read(cx).gutter * crate::scale::s());
        if gutter > px(0.) {
            // line numbers: the first row of each logical line, right-aligned in the padding the parent left, the caret's line brighter
            let (light, caret_line) = { let i = self.input.read(cx); (i.light, caret_line_of(i.ed.text(), i.ed.head())) };
            let style = window.text_style();
            let fs = style.font_size.to_pixels(window.rem_size()) * 0.9;
            let gm = Bounds::from_corners(point(bounds.left() - gutter, bounds.top()), point(bounds.left(), bounds.bottom()));
            window.with_content_mask(Some(ContentMask { bounds: gm }), |window| {
                for (n, r) in pre.rows.iter().enumerate() {
                    let y = origin.y + r.top;
                    if y + lh < bounds.top() { continue }
                    if y > bounds.bottom() { break }
                    let label: SharedString = (n + 1).to_string().into();
                    let color = theme::color(light, if n == caret_line { "dim" } else { "faint" });
                    let run = TextRun { len: label.len(), font: style.font(), color: color.into(), background_color: None, underline: None, strikethrough: None };
                    let line = window.text_system().shape_line(label, fs, &[run], None);
                    let x = bounds.left() - px(10.) - line.width;
                    let _ = line.paint(point(x, y + (lh - fs * 1.2) / 2.), lh, window, cx);
                }
            });
        }
        window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
            for q in pre.sel.drain(..) { window.paint_quad(q); }
            for q in pre.pills.drain(..) { window.paint_quad(q); }
            if gpui::audit::on() {
                let text = self.input.read(cx).display_text();
                let shown = pre.rows.iter().map(Row::width).fold(px(0.), |a, b| a.max(b));
                gpui::audit::sideways(!pre.empty, || gpui::audit::text(&text, Bounds::new(origin, bounds.size), shown.into(), pre.total.into(), &window.content_mask()));
            }
            for r in &pre.rows {
                let y = origin.y + r.top;
                if y + r.height(lh) < bounds.top() { continue }
                if y > bounds.bottom() { break }
                if let Some(l) = &r.line { let _ = l.paint(point(origin.x, y), lh, TextAlign::Left, Some(bounds), window, cx); }
            }
            if focused && self.input.read(cx).blink.shown() { for q in pre.carets.drain(..) { window.paint_quad(q); } }
        });
        // the blink: solid after an edit or a move, then the platform's phases; one repaint per phase change, only while focused
        let sig = { let i = self.input.read(cx); super::blink::sig(&i.content, i.ed.head(), i.ed.selection().start) };
        let wait = self.input.update(cx, |i, _| { i.blink.seen(sig, focused); if focused && !i.blink.pending { let w = i.blink.wait(); if w.is_some() { i.blink.pending = true; } w } else { None } });
        if let Some(w) = wait {
            let input = self.input.clone();
            cx.spawn(async move |cx| { cx.background_executor().timer(w).await; prof_cause!("composer.blink"); let _ = input.update(cx, |i, cx| { i.blink.pending = false; cx.notify(); }); }).detach();
        }
        let rows = std::mem::take(&mut pre.rows);
        let (scroll, sx, empty, total, follow_sig) = (pre.scroll, pre.scroll_x, pre.empty, pre.total, pre.follow_sig);
        let rewrap = self.input.update(cx, |i, _| { i.rows = if empty { vec![] } else { rows }; i.bounds = Some(bounds); i.line_height = lh; i.scroll_y = scroll; i.scroll_x = sx; i.total_h = total; i.followed = Some(follow_sig);
            std::mem::replace(&mut i.painted_w, Some(bounds.size.width)) != Some(bounds.size.width) });
        if rewrap { window.refresh(); } // a new width: the next frame measures the height at it (once per width change, never a loop)
        let drag_input = self.input.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == gpui::DispatchPhase::Bubble && drag_input.read(cx).selecting {
                drag_input.update(cx, |i, cx| i.mouse_move(event, window, cx));
            }
        });
        let up_input = self.input.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase == gpui::DispatchPhase::Bubble && event.button == MouseButton::Left && up_input.read(cx).selecting {
                up_input.update(cx, |i, cx| i.mouse_up(event, window, cx));
            }
        });
    }
}

impl Render for Composer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        prof!("ui.composer");
        gpui::div().flex().key_context(self.ctx).track_focus(&self.focus).cursor(CursorStyle::IBeam).w_full()
            .on_action(cx.listener(Self::backspace)).on_action(cx.listener(Self::delete)).on_action(cx.listener(Self::word_backspace)).on_action(cx.listener(Self::word_delete)).on_action(cx.listener(Self::line_backspace)).on_action(cx.listener(Self::line_delete))
            .on_action(cx.listener(Self::left)).on_action(cx.listener(Self::right)).on_action(cx.listener(Self::word_left)).on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::sel_left)).on_action(cx.listener(Self::sel_right)).on_action(cx.listener(Self::sel_word_left)).on_action(cx.listener(Self::sel_word_right))
            .on_action(cx.listener(Self::tab)).on_action(cx.listener(Self::back_tab)).on_action(cx.listener(Self::up)).on_action(cx.listener(Self::down)).on_action(cx.listener(Self::sel_up)).on_action(cx.listener(Self::sel_down))
            .on_action(cx.listener(Self::home)).on_action(cx.listener(Self::end)).on_action(cx.listener(Self::sel_home)).on_action(cx.listener(Self::sel_end))
            .on_action(cx.listener(Self::doc_start)).on_action(cx.listener(Self::doc_end)).on_action(cx.listener(Self::sel_doc_start)).on_action(cx.listener(Self::sel_doc_end))
            .on_action(cx.listener(Self::select_all)).on_action(cx.listener(Self::copy)).on_action(cx.listener(Self::cut)).on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::undo)).on_action(cx.listener(Self::redo)).on_action(cx.listener(Self::newline)).on_action(cx.listener(Self::go)).on_action(cx.listener(Self::go_back)).on_action(cx.listener(Self::palette))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down)).on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::middle_down)).on_mouse_down(MouseButton::Right, cx.listener(Self::right_down))
            .on_scroll_wheel(cx.listener(Self::wheel))
            .line_height(crate::scale::tpx(20.)).text_size(crate::scale::tpx(13.))
            .child(gpui::div().w_full().child(Element_ { input: cx.entity() }))
    }
}

impl Focusable for Composer { fn focus_handle(&self, _: &App) -> FocusHandle { self.focus.clone() } }

pub fn bind(cx: &mut App) { cx.bind_keys(bindings()); }
pub fn bindings() -> Vec<KeyBinding> { bindings_for(crate::keys::mac()) }
/// The text fields' editing keys. Off a Mac, Ctrl moves and deletes by word and Home/End go to the line's ends (Ctrl+Home/End the text's).
/// On a Mac as its own text fields do (#1172): Option by word, Cmd to the line's start or end (Left/Right, Backspace/Delete) and to the
/// text's (Up/Down), Shift selecting with each; Home/End and Cmd+Home/End as off a Mac. The shared chords name their modifier (Ctrl, or
/// Cmd for a Mac) rather than `secondary-`, which GPUI reads by the OS it was built on: `bindings_for(false)` is Ctrl on a Mac build too.
pub fn bindings_for(mac: bool) -> Vec<KeyBinding> {
    let mut v: Vec<KeyBinding> = Vec::new();
    let sec = |k: &str| format!("{}-{k}", if mac { "cmd" } else { "ctrl" });
    /* i18n-ok: key contexts */ for ctx in ["Composer", "AskInput", "ImpInput", "PickInput", "FindInput", "PadLength", "CodeInput"] {
    let c = Some(ctx);
    v.extend([
        KeyBinding::new("backspace", Backspace, c), KeyBinding::new("shift-backspace", Backspace, c),
        KeyBinding::new("delete", Delete, c), KeyBinding::new("shift-delete", Delete, c),
        KeyBinding::new("left", Left, c), KeyBinding::new("right", Right, c),
        KeyBinding::new("shift-left", SelLeft, c), KeyBinding::new("shift-right", SelRight, c),
        KeyBinding::new("tab", Tab, c), KeyBinding::new("up", Up, c), KeyBinding::new("down", Down, c), KeyBinding::new("shift-up", SelUp, c), KeyBinding::new("shift-down", SelDown, c),
        KeyBinding::new("home", Home, c), KeyBinding::new("end", End, c), KeyBinding::new("shift-home", SelHome, c), KeyBinding::new("shift-end", SelEnd, c),
        KeyBinding::new(&sec("home"), DocStart, c), KeyBinding::new(&sec("end"), DocEnd, c),
        KeyBinding::new(&sec("shift-home"), SelDocStart, c), KeyBinding::new(&sec("shift-end"), SelDocEnd, c),
        KeyBinding::new(&sec("a"), SelectAll, c), KeyBinding::new(&sec("c"), Copy, c), KeyBinding::new(&sec("x"), Cut, c), KeyBinding::new(&sec("v"), Paste, c),
        KeyBinding::new(&sec("z"), Undo, c), KeyBinding::new(&sec("shift-z"), Redo, c), KeyBinding::new(&sec("y"), Redo, c),
        KeyBinding::new("shift-enter", Newline, c),
    ]);
    // Shift+Tab to the previous field; in the message box it stays Plan mode's (keys.rs)
    if ctx != "Composer" { v.push(KeyBinding::new("shift-tab", BackTab, c)); }
    if mac {
        v.extend([
            KeyBinding::new("alt-left", WordLeft, c), KeyBinding::new("alt-right", WordRight, c), KeyBinding::new("alt-shift-left", SelWordLeft, c), KeyBinding::new("alt-shift-right", SelWordRight, c),
            KeyBinding::new("alt-backspace", WordBackspace, c), KeyBinding::new("alt-delete", WordDelete, c),
            KeyBinding::new("cmd-left", Home, c), KeyBinding::new("cmd-right", End, c), KeyBinding::new("cmd-shift-left", SelHome, c), KeyBinding::new("cmd-shift-right", SelEnd, c),
            KeyBinding::new("cmd-backspace", LineBackspace, c), KeyBinding::new("cmd-delete", LineDelete, c),
            KeyBinding::new("cmd-up", DocStart, c), KeyBinding::new("cmd-down", DocEnd, c), KeyBinding::new("cmd-shift-up", SelDocStart, c), KeyBinding::new("cmd-shift-down", SelDocEnd, c),
        ]);
    } else {
        v.extend([
            KeyBinding::new("ctrl-left", WordLeft, c), KeyBinding::new("ctrl-right", WordRight, c), KeyBinding::new("ctrl-shift-left", SelWordLeft, c), KeyBinding::new("ctrl-shift-right", SelWordRight, c),
            KeyBinding::new("ctrl-backspace", WordBackspace, c), KeyBinding::new("ctrl-delete", WordDelete, c),
        ]);
    }
    }
    // the Files tab's code editor: Enter is a new line
    v.push(KeyBinding::new("enter", Newline, Some("CodeInput")));
    v.extend([KeyBinding::new("enter", Go, Some("AskInput")), KeyBinding::new("enter", Go, Some("PickInput")), KeyBinding::new("enter", Go, Some("PadLength")),
        // the find bar: Enter the next match, Shift+Enter the previous (bound after the editing keys, so it is not a new line there)
        KeyBinding::new("enter", Go, Some("FindInput")), KeyBinding::new("shift-enter", GoBack, Some("FindInput"))]);
    v
}

/// Format selected text as a Markdown blockquote with a trailing blank line so the reply starts outside it.
pub fn format_blockquote(selected: &str) -> String {
    let norm = selected.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = norm.trim_matches('\n');
    if trimmed.is_empty() { return String::new(); }
    let mut out = trimmed.split('\n')
        .map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") })
        .collect::<Vec<_>>()
        .join("\n");
    out.push_str("\n\n");
    out
}

/// Format a quote insertion given the draft text before the caret/selection.
/// Up (-1) and Down (1) over the messages sent before in this thread, `history` newest first; `at` the one the box shows (None: the empty box).
/// Up from the empty box brings the newest, each Up an older one (the oldest stays); Down a newer one, and past the newest the empty box again.
pub fn recall(history: &[String], at: Option<usize>, dir: i32) -> Option<usize> {
    if history.is_empty() { return None }
    let last = history.len() - 1;
    match (at.map(|i| i.min(last)), dir < 0) {
        (None, true) => Some(0),
        (Some(i), true) => Some((i + 1).min(last)),
        (None, false) | (Some(0), false) => None,
        (Some(i), false) => Some(i - 1),
    }
}
/// The box is untouched for recall: empty, or still exactly the message Up brought back (any edit ends recall, and Up moves the caret again).
pub fn untouched(text: &str, recalled: Option<&(usize, String)>) -> bool { text.is_empty() || recalled.is_some_and(|r| r.1 == text) }
/// Where recall stands: the recalled message's place while the box shows it untouched, None for the empty box (or an edited one).
pub fn recalled_at(text: &str, recalled: Option<&(usize, String)>) -> Option<usize> { if text.is_empty() { None } else { recalled.filter(|r| r.1 == text).map(|r| r.0) } }

pub fn format_quote_insert(before_caret: &str, selected: &str) -> String {
    let q = format_blockquote(selected);
    if q.is_empty() { return String::new(); }
    let prefix = if before_caret.is_empty() || before_caret.ends_with("\n\n") { "" } else if before_caret.ends_with('\n') { "\n" } else { "\n\n" };
    format!("{prefix}{q}")
}
/// Format a plain context block (such as BOM component info for "Ask AI…") for insertion at the caret,
/// separated from preceding text by a blank line and ending with a blank line so the user can type their question.
pub fn format_context_insert(before_caret: &str, context: &str) -> String {
    let body = context.trim();
    if body.is_empty() { return String::new(); }
    let prefix = if before_caret.is_empty() || before_caret.ends_with("\n\n") { "" } else if before_caret.ends_with('\n') { "\n" } else { "\n\n" };
    format!("{prefix}{body}\n\n")
}

/// A wheel or trackpad delta as pixels down the text (lines are the box's rows); GPUI's positive y scrolls toward the top.
fn wheel_dy(delta: &ScrollDelta, lh: Pixels) -> Pixels { match delta { ScrollDelta::Pixels(p) => -p.y, ScrollDelta::Lines(l) => lh * -l.y } }
/// The box's scroll after a wheel move of `dy`, within the text.
fn wheel_scroll(scroll: Pixels, dy: Pixels, total: Pixels, view: Pixels) -> Pixels { (scroll + dy).min((total - view).max(px(0.))).max(px(0.)) }
/// The scroll a frame draws at: brought to the caret's row when there is one to follow (`caret_y`), always within `[0, total - view]`.
fn view_scroll(scroll: Pixels, caret_y: Option<Pixels>, lh: Pixels, view: Pixels, total: Pixels) -> Pixels {
    let mut s = scroll;
    if let Some(y) = caret_y { if y < s { s = y; } else if y + lh > s + view { s = y + lh - view; } }
    s.min((total - view).max(px(0.))).max(px(0.))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn remembered_composer_only_shows_focus_while_it_has_the_keyboard() {
        assert!(owns_keyboard(true, true, false)); // including the X11 key proxy
        assert!(!owns_keyboard(false, true, false)); // another OS window
        assert!(!owns_keyboard(true, true, true)); // embedded editor, same active window
        assert!(!owns_keyboard(true, false, false)); // another GPUI control
    }

    /// The editing action `key` does in the message box with these bindings, "" for none.
    fn edit_key(mac: bool, key: &str, ctx: &str) -> String {
        let map = gpui::Keymap::new(bindings_for(mac));
        let stack = [gpui::KeyContext::parse("Backplane").unwrap(), gpui::KeyContext::parse(ctx).unwrap()];
        map.bindings_for_input(&[gpui::Keystroke::parse(key).unwrap()], &stack).0.first().map(|b| b.action().name().to_string()).unwrap_or_default()
    }
    // #1172: a Mac's text keys: Option by word, Cmd to the line's (Left/Right, Backspace/Delete) and the text's (Up/Down) ends; Shift selects
    #[test] fn up_brings_back_what_was_sent_newest_first_and_down_goes_back_to_the_empty_box() {
        let h: Vec<String> = ["third", "second", "first"].map(String::from).to_vec();
        assert_eq!(recall(&h, None, -1), Some(0), "Up in the empty box: the newest");
        assert_eq!(recall(&h, Some(0), -1), Some(1)); assert_eq!(recall(&h, Some(2), -1), Some(2), "the oldest stays");
        assert_eq!(recall(&h, Some(2), 1), Some(1)); assert_eq!(recall(&h, Some(0), 1), None, "past the newest: the empty box");
        assert_eq!(recall(&h, None, 1), None); assert_eq!(recall(&[], None, -1), None, "nothing sent yet");
        assert_eq!(recall(&h, Some(9), -1), Some(2), "a place past the list (the thread changed) stands at its end");
        let held = (1, "second".to_string());
        assert!(untouched("", None) && untouched("", Some(&held)) && untouched("second", Some(&held)), "empty, or the recalled text as it came");
        assert!(!untouched("second!", Some(&held)) && !untouched("a draft", None), "an edit ends recall: Up moves the caret");
        assert_eq!(recalled_at("second", Some(&held)), Some(1)); assert_eq!(recalled_at("", Some(&held)), None); assert_eq!(recalled_at("seco", Some(&held)), None);
    }
    #[test] fn on_a_mac_option_moves_by_word_and_cmd_to_the_line_and_text_ends() {
        for ctx in ["Composer", "AskInput", "ImpInput", "PickInput", "FindInput", "PadLength"] {
            for (k, a) in [("alt-left", "WordLeft"), ("alt-right", "WordRight"), ("alt-shift-left", "SelWordLeft"), ("alt-shift-right", "SelWordRight"),
                ("alt-backspace", "WordBackspace"), ("alt-delete", "WordDelete"),
                ("cmd-left", "Home"), ("cmd-right", "End"), ("cmd-shift-left", "SelHome"), ("cmd-shift-right", "SelEnd"),
                ("cmd-backspace", "LineBackspace"), ("cmd-delete", "LineDelete"),
                ("cmd-up", "DocStart"), ("cmd-down", "DocEnd"), ("cmd-shift-up", "SelDocStart"), ("cmd-shift-down", "SelDocEnd"),
                ("left", "Left"), ("shift-right", "SelRight"), ("home", "Home"), ("end", "End")] { // (the secondary chords, Cmd+A, Cmd+Z, Cmd+Home, are the shared ones)
                assert_eq!(edit_key(true, k, ctx), format!("composer::{a}"), "{ctx} {k}");
            }
        }
    }
    #[test] fn off_a_mac_the_text_keys_are_unchanged() {
        for (k, a) in [("ctrl-left", "WordLeft"), ("ctrl-right", "WordRight"), ("ctrl-shift-left", "SelWordLeft"), ("ctrl-shift-right", "SelWordRight"),
            ("ctrl-backspace", "WordBackspace"), ("ctrl-delete", "WordDelete"), ("home", "Home"), ("end", "End"), ("shift-home", "SelHome"),
            ("ctrl-home", "DocStart"), ("ctrl-shift-end", "SelDocEnd"), ("up", "Up"), ("ctrl-a", "SelectAll"), ("ctrl-y", "Redo")] {
            assert_eq!(edit_key(false, k, "Composer"), format!("composer::{a}"), "{k}");
        }
        for k in ["alt-left", "alt-right", "alt-backspace", "ctrl-up", "ctrl-down", "super-left", "super-backspace"] { assert_eq!(edit_key(false, k, "Composer"), "", "{k} unbound off a Mac, as before"); }
    }
    // a Mac build read `secondary-` as Cmd, so the Linux/Windows key table (`bindings_for(false)`) lost Ctrl there
    #[test] fn the_shared_chords_name_their_modifier_and_shift_tab_goes_back_a_field() {
        for ctx in ["Composer", "AskInput"] {
            assert_eq!(edit_key(false, "ctrl-c", ctx), "composer::Copy"); assert_eq!(edit_key(false, "ctrl-shift-z", ctx), "composer::Redo");
            assert_eq!(edit_key(true, "cmd-c", ctx), "composer::Copy"); assert_eq!(edit_key(true, "cmd-home", ctx), "composer::DocStart");
            assert_eq!(edit_key(false, "cmd-c", ctx), ""); assert_eq!(edit_key(true, "ctrl-c", ctx), "");
        }
        for mac in [false, true] { assert_eq!(edit_key(mac, "shift-tab", "AskInput"), "composer::BackTab"); assert_eq!(edit_key(mac, "tab", "AskInput"), "composer::Tab"); }
        assert_eq!(edit_key(false, "shift-tab", "Composer"), "", "the message box's Shift+Tab is Plan mode's");
    }
    #[test] fn tab_moves_between_a_forms_fields_only() {
        assert!(tabs_between_fields("AskInput") && tabs_between_fields("ImpInput"));
        for c in ["Composer", "PickInput", "FindInput", "PadLength"] { assert!(!tabs_between_fields(c), "{c}"); }
    }
    #[test] fn a_middle_click_paste_in_a_one_row_field_stays_on_one_row_and_a_right_click_keeps_a_selection_it_is_in() {
        assert_eq!(one_row("a\nb\r\nc\rd"), "a b c d");
        assert!(keeps_selection(&(2..5), 2) && keeps_selection(&(2..5), 5) && keeps_selection(&(2..5), 3));
        assert!(!keeps_selection(&(2..5), 6) && !keeps_selection(&(2..5), 1) && !keeps_selection(&(3..3), 3));
    }
    #[test] fn the_pairing_fields_get_the_macs_line_and_clipboard_keys() {
        let k = |mac: bool, key: &str| { let map = gpui::Keymap::new(crate::input::bindings_for(mac));
            map.bindings_for_input(&[gpui::Keystroke::parse(key).unwrap()], &[gpui::KeyContext::parse("TextInput").unwrap()]).0.first().map(|b| b.action().name().to_string()).unwrap_or_default() };
        for (key, a) in [("cmd-left", "Home"), ("cmd-right", "End"), ("cmd-v", "Paste"), ("cmd-c", "Copy"), ("cmd-x", "Cut"), ("cmd-a", "SelectAll"), ("ctrl-v", "Paste")] { assert_eq!(k(true, key), format!("text_input::{a}"), "{key}"); }
        assert_eq!(k(false, "cmd-left"), ""); assert_eq!(k(false, "ctrl-v"), "text_input::Paste");
    }
    #[test] fn shift_backspace_and_shift_delete_delete_characters() {
        for mac in [false, true] {
            for ctx in ["Composer", "AskInput", "ImpInput", "PickInput", "FindInput", "PadLength"] {
                assert_eq!(edit_key(mac, "shift-backspace", ctx), "composer::Backspace", "{ctx} mac={mac}");
                assert_eq!(edit_key(mac, "shift-delete", ctx), "composer::Delete", "{ctx} mac={mac}");
            }
            let map = gpui::Keymap::new(crate::input::bindings_for(mac));
            let ti = [gpui::KeyContext::parse("TextInput").unwrap()];
            let resolve = |key: &str| map.bindings_for_input(&[gpui::Keystroke::parse(key).unwrap()], &ti).0.first().map(|b| b.action().name().to_string()).unwrap_or_default();
            assert_eq!(resolve("shift-backspace"), "text_input::Backspace", "TextInput mac={mac}");
            assert_eq!(resolve("shift-delete"), "text_input::Delete", "TextInput mac={mac}");
        }
        let mut ed = Editor::default();
        ed.insert("abc");
        assert_eq!(edit_key(false, "shift-backspace", "Composer"), "composer::Backspace");
        ed.backspace(false);
        assert_eq!(ed.text(), "ab");
        ed.place(0, false);
        assert_eq!(edit_key(false, "shift-delete", "Composer"), "composer::Delete");
        ed.delete(false);
        assert_eq!(ed.text(), "b");
    }
    #[test] fn streamer_display_offsets_preserve_multibyte_carets() {
        let offsets = [(0,0), (1,3), (3,6), (6,9), (7,10)];
        for (src, dst) in offsets {
            assert_eq!(display_offset(&offsets, src, false), dst);
            assert_eq!(display_offset(&offsets, dst, true), src);
        }
        assert_eq!(display_offset(&offsets, 5, true), 1);
    }
    #[test] fn the_mask_keeps_every_byte_offset_and_newline() {
        let s = "key-é日\nline2";
        let m = mask(s);
        assert_eq!(m.len(), s.len()); assert_eq!(m.find('\n'), s.find('\n')); assert!(m.chars().all(|c| c == '*' || c == '\n'));
        assert_eq!(mask(""), "");
    }
    // #1111: the wheel scrolls a box taller than its text, the caret stays put, and a frame with no change keeps the wheel's scroll
    #[test] fn the_wheel_scrolls_the_text_within_the_box() {
        let (lh, view, total) = (px(20.), px(240.), px(600.));
        assert_eq!(wheel_dy(&ScrollDelta::Pixels(point(px(0.), px(-30.))), lh), px(30.));
        assert_eq!(wheel_dy(&ScrollDelta::Lines(point(0., 2.)), lh), px(-40.));
        assert_eq!(wheel_scroll(px(100.), px(30.), total, view), px(130.));
        assert_eq!(wheel_scroll(px(350.), px(30.), total, view), px(360.), "no further than the text's end");
        assert_eq!(wheel_scroll(px(10.), px(-40.), total, view), px(0.), "no higher than its start");
        // nothing to scroll (the text fits): the scroll stays 0, so the wheel goes on to the thread behind
        assert_eq!(wheel_scroll(px(0.), px(50.), px(100.), view), px(0.));
        assert_eq!(wheel_scroll(px(360.), px(30.), total, view), px(360.), "at the end, scrolling on changes nothing");
    }
    #[test] fn a_frame_follows_the_caret_only_when_told_to() {
        let (lh, view, total) = (px(20.), px(240.), px(600.));
        // the caret on the last row, the wheel took the view to the top: an unchanged frame keeps it there
        assert_eq!(view_scroll(px(0.), None, lh, view, total), px(0.));
        // an edit or a caret move brings the caret's row back into view
        assert_eq!(view_scroll(px(0.), Some(px(580.)), lh, view, total), px(360.));
        assert_eq!(view_scroll(px(300.), Some(px(40.)), lh, view, total), px(40.));
        assert_eq!(view_scroll(px(100.), Some(px(200.)), lh, view, total), px(100.), "a caret already in view moves nothing");
        // always clamped, as before: text that shrank, a box squeezed under one row
        assert_eq!(view_scroll(px(500.), None, lh, view, total), px(360.));
        assert_eq!(view_scroll(px(50.), Some(px(0.)), lh, view, px(20.)), px(0.));
    }
    #[test] fn blockquote_formatting_and_draft_insertion_preserve_markdown_separation() {
        assert_eq!(format_blockquote(""), "");
        assert_eq!(format_blockquote("\n\r\n"), "");
        assert_eq!(format_blockquote("single line"), "> single line\n\n");
        assert_eq!(format_blockquote("\nline 1\r\n\r\nline 2\n"), "> line 1\n>\n> line 2\n\n");
        assert_eq!(format_quote_insert("", "hello"), "> hello\n\n");
        assert_eq!(format_quote_insert("existing", "hello"), "\n\n> hello\n\n");
        assert_eq!(format_quote_insert("existing\n", "hello"), "\n> hello\n\n");
        assert_eq!(format_quote_insert("existing\n\n", "hello"), "> hello\n\n");
        let mut ed = Editor::new("draft");
        let ins = format_quote_insert(&ed.text()[..ed.selection().start], "cited\ntext");
        ed.insert(&ins);
        assert_eq!(ed.text(), "draft\n\n> cited\n> text\n\n");
        assert!(ed.undo());
        assert_eq!(ed.text(), "draft");
        assert_eq!(format_context_insert("", "BOM Component:\nMPN: ABC"), "BOM Component:\nMPN: ABC\n\n");
        assert_eq!(format_context_insert("draft", "BOM Component:\nMPN: ABC"), "\n\nBOM Component:\nMPN: ABC\n\n");
        assert_eq!(format_context_insert("draft\n", "BOM Component:\nMPN: ABC"), "\nBOM Component:\nMPN: ABC\n\n");
        assert_eq!(format_context_insert("", "   "), "");
    }
    #[test] fn the_box_is_measured_at_the_width_it_is_painted_at() {
        assert_eq!(measure_wrap(Some(px(240.)), Some(px(266.))), Some(px(240.)), "painted narrower than offered: rows at the painted width");
        assert_eq!(measure_wrap(Some(px(300.)), None), Some(px(300.)), "an intrinsic pass (no width offered) still wraps as painted");
        assert_eq!(measure_wrap(None, Some(px(266.))), Some(px(266.)), "the first frame: what the layout offers");
        assert_eq!(measure_wrap(Some(px(0.)), Some(px(266.))), Some(px(266.)), "painted with no room: what the layout offers");
    }
    #[test] fn a_one_row_box_never_wraps() {
        assert_eq!(wrap_width_for(1.0, Some(px(120.))), None, "a one-row box's text and placeholder stay on one line");
        assert_eq!(wrap_width_for(12.0, Some(px(120.))), Some(px(120.)), "a taller box wraps at its width");
        assert_eq!(wrap_width_for(1.0, None), None);
    }
    #[test] fn a_one_row_box_scrolls_sideways_to_the_caret() {
        let (b, t) = (px(100.), px(400.));
        assert_eq!(scroll_x(px(0.), px(50.), px(80.), b), px(0.), "a text that fits is never scrolled");
        assert_eq!(scroll_x(px(37.), px(50.), px(80.), b), px(0.), "not even when it was");
        assert_eq!(scroll_x(px(0.), px(40.), t, b), px(0.), "a caret inside the box: no move");
        assert_eq!(scroll_x(px(0.), px(200.), t, b), px(112.), "a caret past the right edge: brought in, a margin before the edge");
        assert_eq!(scroll_x(px(150.), px(155.), t, b), px(143.), "a caret near the left edge: a margin after it");
        assert_eq!(scroll_x(px(150.), px(0.), t, b), px(0.), "Home: the start");
        assert_eq!(scroll_x(px(0.), t, t, b), px(302.), "End: the end at the right edge, the caret after it in view, no empty space");
        assert_eq!(scroll_x(px(500.), px(390.), t, b), px(302.), "a shorter text never leaves space after its end");
        let s = scroll_x(px(0.), t, t, b); assert!(t - s >= px(0.) && t - s + px(2.) <= b, "the caret at the end is drawn inside the box");
    }
    #[test] fn chip_runs_handles_utf8_misaligned_and_overlapping_spans_without_panicking() {
        let base = TextRun { len: 0, font: gpui::font("monospace"), color: gpui::white(), background_color: None, underline: None, strikethrough: None };
        let mark = gpui::red();
        let name = gpui::blue();
        // Multibyte line: "é@bot 日" (é is 2 bytes [0..2], @bot is [2..6], space [6..7], 日 is 3 bytes [7..10])
        let line = "é@bot 日";
        let pills = vec![
            (1..3, mark, name),       // misaligned start inside 'é' -> skipped safely
            (2..6, mark, name),       // valid pill "@bot" -> 1-byte '@' in mark, 3-byte "bot" in name
            (4..7, name, name),       // overlapping span -> clamped to non-overlapping tail [6..7]
            (7..10, name, name),      // syntax span (mark == name) on multibyte char -> single 3-byte run
            (8..9, name, name),       // misaligned 1-byte inside '日' -> skipped safely
        ];
        let mut cursor = 0;
        let runs = chip_runs(line, 0, &base, &pills, &mut cursor);
        let total: usize = runs.iter().map(|r| r.len).sum();
        assert_eq!(total, line.len());
        assert!(runs.iter().all(|r| r.len > 0));
        // Confirm "@bot" split into '@' (1 byte, mark) + "bot" (3 bytes, name) and "日" stayed a single 3-byte run
        assert_eq!(runs.iter().map(|r| (r.len, r.color)).collect::<Vec<_>>(), vec![
            (2, gpui::white()),
            (1, mark),
            (3, name),
            (1, name),
            (3, name),
        ]);
    }
    #[test] fn floor_char_boundary_and_caret_line_handle_multibyte_offsets() {
        let s = "αβ\nγδ\nε";
        // 'α' is [0..2], 'β' is [2..4], '\n' is [4..5], 'γ' is [5..7]
        assert_eq!(floor_char_boundary(s, 1), 0);
        assert_eq!(floor_char_boundary(s, 3), 2);
        assert_eq!(floor_char_boundary(s, 999), s.len());
        assert_eq!(caret_line_of(s, 1), 0);
        assert_eq!(caret_line_of(s, 6), 1);
        assert_eq!(caret_line_of(s, 999), 2);
    }
    #[test] fn chip_runs_cursor_scales_linearly_across_multiline_syntax() {
        let base = TextRun { len: 0, font: gpui::font("monospace"), color: gpui::white(), background_color: None, underline: None, strikethrough: None };
        let c = gpui::blue();
        let mut text = String::new();
        let mut pills = Vec::new();
        for _ in 0..2000 {
            let start = text.len();
            text.push_str("let alpha = beta + gamma + delta;\n");
            pills.push((start..start + 3, c, c));
            pills.push((start + 4..start + 9, c, c));
            pills.push((start + 12..start + 16, c, c));
            pills.push((start + 19..start + 24, c, c));
        }
        let mut cursor = 0;
        let mut start = 0;
        let mut total_runs = 0;
        for line in text.split('\n') {
            if !line.is_empty() {
                let runs = chip_runs(line, start, &base, &pills, &mut cursor);
                assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), line.len());
                total_runs += runs.len();
            }
            start += line.len() + 1;
        }
        assert_eq!(total_runs, 2000 * 8);
        assert!(cursor >= pills.len() - 4);
    }
}
