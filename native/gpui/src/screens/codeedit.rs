//! The Files tab's editor and text viewers. A text file the hub opened (`open == "text"`) is loaded through `files.op load` (its bytes, its
//! SHA-256), edited in a Composer in code mode (screens/composer.rs `code`: Enter a new line, Tab indents, line numbers, syntax colours from
//! syntax.rs, the find bar's matches tinted) and saved through `files.op save` with that SHA as its base: the hub refuses a save over a file
//! that changed on disk since (an agent's write) and the page offers Compare / Reload / Overwrite. A Markdown note shows rendered (the hub's
//! nodes) or as its source; a CSV/TSV as a sortable virtualized table (BOM values by value) or as its source; Diff shows the edit against
//! the last commit (`files.git` path's `head`) line by line (`similar`, Apache-2.0).
use super::composer::{Composer, ComposerEvent};
use super::syntax::{self, Lang};
use crate::hub::Command;
use crate::i18n::{tf, trs};
use crate::{theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::{cell::RefCell, ops::Range, rc::Rc};

struct CsvCache {
    text_sig: u64,
    text_len: usize,
    header: Vec<String>,
    data: Rc<Vec<Vec<String>>>,
    cols: usize,
    widths: Rc<Vec<f32>>,
    sort: Option<(usize, bool)>,
    ord: Rc<Vec<usize>>,
}

struct DiffCache {
    head_present: bool,
    head_sig: u64,
    head_len: usize,
    now_sig: u64,
    now_len: usize,
    lines: Vec<(u8, usize, usize, String)>,
    add: usize,
    del: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum View { #[default] Edit, Rendered, Diff }

#[derive(Clone, Debug, PartialEq)]
pub enum Load { Loading, Ready, Failed(String) }

/// A text file open for editing. It is one thread's copy on one hub: two threads of a project each have their own copy of a path.
pub struct Doc {
    /// The hub and the thread whose copy it is (`owner`); everything asked for it names this thread, whatever is on show.
    at: (String, String),
    /// How the question on closing names it: its thread and path.
    told: std::path::PathBuf,
    pub rel: String,
    /// The requests for its text and for the last commit's: only their answers are taken.
    load_id: u64,
    head_id: u64,
    pub ed: Entity<Composer>,
    pub find: Entity<Composer>,
    pub repl: Entity<Composer>,
    pub find_open: bool,
    pub sha: String,
    pub saved: String,
    pub load: Load,
    pub truncated: bool,
    pub view: View,
    /// The file as the last commit holds it: None not asked yet, Some(None) git holds none.
    pub head: Option<Option<String>>,
    /// The hub refused a save: the file on disk has this SHA now.
    pub conflict: Option<String>,
    /// The saves on their way, oldest first: the request's number and the text it carries. One at a time while the line stands; `again`: Save was
    /// pressed meanwhile; `cut`: the line broke, so an answer may never come.
    sent: Vec<(u64, String)>,
    again: bool,
    cut: bool,
    /// The last save did not go through; `said` is why.
    failed: bool,
    pub lang: Lang,
    /// What the colours were last computed for (the text's signature).
    painted: Option<u64>,
    find_sig: Option<u64>,
    pub matches: Vec<Range<usize>>,
    pub csv_sort: Option<(usize, bool)>,
    pub csv: UniformListScrollHandle,
    csv_cache: RefCell<Option<CsvCache>>,
    diff_cache: RefCell<Option<DiffCache>>,
    pub said: String,
}

/// A table view for the CSV/TSV and a rendered one for Markdown; every other text opens in the editor.
pub fn has_rendered(rel: &str) -> bool { let l = rel.to_ascii_lowercase(); l.ends_with(".md") || l.ends_with(".markdown") || l.ends_with(".csv") || l.ends_with(".tsv") }
pub fn is_table(rel: &str) -> bool { let l = rel.to_ascii_lowercase(); l.ends_with(".csv") || l.ends_with(".tsv") }

/// The hub in use and the thread on show.
fn owner(this: &Backplane) -> (String, String) {
    let hub = this.screens.offers.on_home.clone().or_else(|| this.hubs.first().map(|h| h.key.clone())).unwrap_or_default();
    (hub, super::attach::raw_id(this.data["thread"]["id"].as_str().unwrap_or("")).to_string())
}
/// A document's requests have numbers of their own: an answer is told from any other's by it (`answered`).
const ASK: u64 = 1 << 51;
fn ask(tx: &tokio::sync::mpsc::Sender<Command>, d: &Doc, m: &str, mut p: Value) -> Option<u64> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(ASK);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    p["thread"] = json!(d.at.1); p["path"] = json!(d.rel);
    tx.try_send(Command::Ask(m.into(), p, id)).ok().map(|_| id)
}
fn last(rel: &str) -> String { rel.rsplit('/').next().unwrap_or(rel).to_string() }
fn sig(s: &str) -> u64 { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); s.hash(&mut h); h.finish() }
fn sig_mix<T: std::hash::Hash>(v: T) -> u64 { use std::hash::Hasher; let mut h = std::collections::hash_map::DefaultHasher::new(); v.hash(&mut h); h.finish() }

/// Documents with unsaved words that are not on show, oldest first. One more, and the oldest goes; the window says which.
const KEPT: usize = 32;
/// The document on show gives way to another: with unsaved words, or a save on its way, it is kept for the return.
pub fn put_away(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let Some(d) = this.screens.files.doc.take() else { return };
    if !holds(&d, cx) { return tell(this, cx) }
    d.ed.update(cx, |c, _| c.forget_rows());
    this.screens.files.kept.push(d);
    if this.screens.files.kept.len() > KEPT { let old = this.screens.files.kept.remove(0); this.note = format!("{}: {}", trs("Not everything was saved"), old.rel); }
    tell(this, cx);
}
/// What is unsaved, for whoever closes the window (closing.rs).
fn tell(this: &Backplane, cx: &App) {
    crate::closing::texts(close_names(&this.screens.files, |d| holds(d, cx)));
}
fn close_names(ui: &super::filesui::FilesUi, mut check: impl FnMut(&Doc) -> bool) -> Vec<std::path::PathBuf> {
    // put_away only keeps unsaved documents and answered removes clean ones.
    // Only the visible document can change with each keystroke.
    ui.doc.iter().filter(|d| check(d)).chain(&ui.kept).map(|d| d.told.clone()).collect()
}
// Reload is still waiting for a replacement. Keep the old words in the close question.
fn holds(d: &Doc, cx: &App) -> bool { !d.sent.is_empty() || d.ed.read(cx).content.as_ref() != d.saved }

/// The page opened `rel`: the document kept for this thread's copy, else a new one (loaded from the hub), unless it is the one on show.
pub fn open(this: &mut Backplane, rel: &str, cx: &mut Context<Backplane>) {
    let at = owner(this); let is = |d: &Doc| d.at == at && d.rel == rel;
    if this.screens.files.doc.as_ref().is_some_and(is) { return }
    put_away(this, cx);
    if let Some(i) = this.screens.files.kept.iter().position(is) { this.screens.files.doc = Some(this.screens.files.kept.remove(i)); return cx.notify() }
    let field = |cx: &mut Context<Backplane>, ctx: &'static str, hint: &str| { let e = cx.new(|cx| { let mut c = Composer::with_context(cx, ctx); c.max_lines = 1.0; c }); e.update(cx, |c, _| c.set_placeholder(hint)); e };
    let ed = cx.new(|cx| { let mut c = Composer::with_context(cx, "CodeInput"); c.max_lines = 400.; c.gutter = 46.; c });
    let find = field(cx, "FindInput", &trs("Find")); // i18n-ok: a key context
    let repl = field(cx, "AskInput", &trs("Replace with")); // i18n-ok: a key context
    cx.subscribe(&find, |this, _, ev: &ComposerEvent, cx| match ev { ComposerEvent::Submit => step_find(this, 1, cx), ComposerEvent::SubmitBack => step_find(this, -1, cx), _ => {} }).detach();
    cx.subscribe(&repl, |this, _, ev: &ComposerEvent, cx| if matches!(ev, ComposerEvent::Submit) { replace(this, false, cx) }).detach();
    // the colours follow each change of the text (`sync` is otherwise called only when the hub's data comes)
    cx.observe(&ed, |this, _, cx| { sync(this, cx); cx.notify() }).detach();
    let view = if has_rendered(rel) { View::Rendered } else { View::Edit };
    let title = this.thread_title(&at.1); let title = if title.is_empty() { crate::string(&this.data["thread"], "title") } else { title };
    let told = std::path::Path::new(title.replace(['/', '\\'], " ").trim()).join(rel);
    this.screens.files.doc = Some(Doc { at, told, load_id: 0, head_id: 0, rel: rel.to_string(), ed, find, repl, find_open: false, sha: String::new(), saved: String::new(), load: Load::Loading, truncated: false, view, head: None, conflict: None, sent: vec![], again: false, cut: false, failed: false,
        lang: syntax::lang_of(rel), painted: None, find_sig: None, matches: vec![], csv_sort: None, csv: UniformListScrollHandle::new(), csv_cache: RefCell::new(None), diff_cache: RefCell::new(None), said: String::new() });
    if let Some(d) = this.screens.files.doc.as_mut() { load(&this.tx, d) }
}
fn load(tx: &tokio::sync::mpsc::Sender<Command>, d: &mut Doc) {
    d.load = Load::Loading; d.sent.clear(); d.again = false; d.failed = false;
    match ask(tx, d, "files.op", json!({"op": "load"})) { Some(id) => d.load_id = id, None => load_failed(d, trs("The hub is not reachable. Try again.")) }
}

pub fn dirty(d: &Doc, cx: &App) -> bool { d.load == Load::Ready && d.ed.read(cx).content.as_ref() != d.saved }

/// At each change of the text or of the hub's data: the colours and the find bar's matches follow the text (recomputed only when it changed).
pub fn sync(this: &mut Backplane, cx: &mut Context<Backplane>) {
    tell(this, cx);
    let light = this.light();
    let Some(d) = this.screens.files.doc.as_mut() else { return };
    let text = d.ed.read(cx).content.clone();
    let text_sig = sig(&text);
    let paint_key = sig_mix((text_sig, text.len(), light));
    if d.painted != Some(paint_key) {
        d.painted = Some(paint_key);
        let spans = syntax::spans(&text, d.lang).into_iter().map(|(r, t)| (r, syntax::color(t, light))).collect();
        d.ed.update(cx, |c, _| { c.syntax = spans; c.light = light; });
    }
    if !d.find_open {
        if !d.matches.is_empty() || d.find_sig.is_some() {
            d.find_sig = None;
            d.matches.clear();
            d.ed.update(cx, |c, _| c.marks.clear());
        }
        return;
    }
    let q = d.find.read(cx).content.clone();
    let fs = sig_mix((text_sig, text.len(), q.as_ref()));
    if d.find_sig != Some(fs) {
        d.find_sig = Some(fs);
        d.matches = find_all(&text, &q);
        let m = d.matches.clone();
        d.ed.update(cx, |c, _| c.marks = m);
    }
}

/// Every place `q` occurs in `text` (case-insensitive for ASCII, as an editor's default find), at most 5000.
pub fn find_all(text: &str, q: &str) -> Vec<Range<usize>> {
    if q.is_empty() { return vec![] }
    let (t, q) = (text.to_ascii_lowercase(), q.to_ascii_lowercase());
    t.match_indices(&q).take(5000).map(|(i, m)| i..i + m.len()).collect()
}
/// The match after (dir 1) or before (dir -1) the caret, wrapping.
pub fn next_match(matches: &[Range<usize>], caret: usize, sel_start: usize, dir: i32) -> Option<usize> {
    if matches.is_empty() { return None }
    if dir > 0 { Some(matches.iter().position(|m| m.start > sel_start).unwrap_or(0)) }
    else { Some(matches.iter().rposition(|m| m.end < caret || (m.start < sel_start && m.end <= caret)).unwrap_or(matches.len() - 1)) }
}

fn step_find(this: &mut Backplane, dir: i32, cx: &mut Context<Backplane>) {
    sync(this, cx);
    let Some(d) = this.screens.files.doc.as_ref() else { return };
    let (caret, start) = { let e = d.ed.read(cx).editor(); (e.head(), e.selection().start) };
    let Some(i) = next_match(&d.matches, caret, start, dir) else { return };
    let m = d.matches[i].clone();
    d.ed.update(cx, |c, cx| { c.editor_mut(cx, |e| e.set_selection(m.start..m.end)); c.reveal_caret(cx); });
    cx.notify();
}
/// Replace the selected match (or every match) with the replace field's text.
pub fn replace(this: &mut Backplane, all: bool, cx: &mut Context<Backplane>) {
    sync(this, cx);
    let Some(d) = this.screens.files.doc.as_ref() else { return };
    let with = d.repl.read(cx).content.to_string();
    let ms = d.matches.clone();
    if all {
        if ms.is_empty() { return }
        let n = ms.len();
        d.ed.update(cx, |c, cx| c.editor_mut(cx, |e| { for m in ms.iter().rev() { e.set_selection(m.clone()); e.insert(&with); } }));
        if let Some(d) = this.screens.files.doc.as_mut() { d.said = tf("gpui.b.files.replaced", &[("n", n.into())]); }
    } else {
        let sel = d.ed.read(cx).editor().selection();
        if ms.iter().any(|m| *m == sel) { d.ed.update(cx, |c, cx| c.editor_mut(cx, |e| e.insert(&with))); }
        return step_find(this, 1, cx);
    }
    cx.notify();
}

pub fn save(this: &mut Backplane, overwrite: bool, cx: &mut Context<Backplane>) {
    if let Some(d) = this.screens.files.doc.as_mut() { send(&this.tx, d, overwrite, cx) }
    cx.notify();
}
/// Save all of the question on closing: every document with unsaved words goes out on the `first` call; the others say whether one failed, and with true
/// whether an answer is still to come. A change on disk is never written over here, and a document of another hub cannot be saved from this one.
pub fn save_all(this: &mut Backplane, first: bool, cx: &mut Context<Backplane>) -> (Result<(), String>, bool) {
    let hub = owner(this).0; let up = this.status == "Connected"; // i18n-ok: protocol status
    let ui = &mut this.screens.files;
    let (mut why, mut waits) = (Ok(()), false);
    for d in ui.doc.iter_mut().chain(&mut ui.kept).filter(|d| holds(d, cx)) {
        if first {
            let no = if d.at.0 != hub || !up { Some(trs("The hub is not reachable. Try again.")) } else if d.conflict.is_some() { Some(trs("The file changed on disk since it was opened")) } else if d.truncated { Some(trs("Read-only: too large to edit here")) } else { None };
            if let Some(no) = no { d.failed = true; d.said = no; } else { d.failed = false; if dirty(d, cx) { send(&this.tx, d, false, cx) } }
        }
        if d.failed { if why.is_ok() { why = Err(format!("{}: {}", d.told.display(), d.said)) } } else { waits |= !d.sent.is_empty(); }
    }
    cx.notify();
    (why, waits)
}
/// A save did not go through while the window was to close: its file is on show behind the question, unless it is another hub's.
pub fn show_failed(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let at = owner(this); let ui = &this.screens.files;
    if ui.doc.as_ref().is_some_and(|d| d.failed && d.at == at) && this.data["thread"]["viewer"]["open"] == "text" { return }
    let Some(d) = ui.doc.iter().chain(&ui.kept).find(|d| d.failed && d.at.0 == at.0) else { return };
    let (thread, rel) = (d.at.1.clone(), d.rel.clone());
    if thread != at.1 { if thread.contains('~') { this.go("select", thread, cx) } else { this.select_id(thread, cx) } }
    this.go("fm-open", rel, cx);
}
fn send(tx: &tokio::sync::mpsc::Sender<Command>, d: &mut Doc, overwrite: bool, cx: &App) {
    if d.load != Load::Ready || d.truncated { return }
    d.said = trs("Saving…");
    if !d.sent.is_empty() && !d.cut { d.again = true; return } // its answer names the version the next one is based on
    let text = d.ed.read(cx).content.to_string();
    let base = d.conflict.clone().filter(|_| overwrite).unwrap_or_else(|| d.sha.clone());
    d.failed = false;
    if let Some(id) = ask(tx, d, "files.op", json!({"op": "save", "text": text, "base": base})) { d.sent.push((id, text)); d.cut = false; } else { d.failed = true; d.said = trs("The hub is not reachable. Try again."); }
}
/// The hub's answer to a document's request, also for one not on show. True when it was one of ours.
pub fn answered(this: &mut Backplane, id: u64, reply: &Value, cx: &mut Context<Backplane>) -> bool {
    if id >> 48 != ASK >> 48 { return false }
    let ui = &mut this.screens.files;
    // (none waits for it: the document was let go, or loaded anew since)
    let Some(d) = ui.doc.iter_mut().chain(&mut ui.kept).find(|d| d.load_id == id || d.head_id == id || d.sent.iter().any(|s| s.0 == id)) else { return true };
    if d.load_id == id { loaded(d, reply, cx) }
    else if d.head_id == id { d.head = Some(reply["result"]["head"].as_str().map(str::to_string)); }
    else { saved(&this.tx, d, id, reply, cx) }
    ui.kept.retain(|d| holds(d, cx));
    tell(this, cx);
    cx.notify();
    true
}
/// What a save wrote is the text that was sent; what was typed since is still unsaved.
fn saved(tx: &tokio::sync::mpsc::Sender<Command>, d: &mut Doc, id: u64, reply: &Value, cx: &App) {
    let Some(i) = d.sent.iter().position(|s| s.0 == id) else { return };
    let Some((_, text)) = d.sent.drain(..=i).next_back() else { return };
    let mut again = std::mem::take(&mut d.again);
    let sha = reply["result"]["sha"].as_str().unwrap_or("").to_string();
    if reply["ok"] != true { d.said = trs(&crate::hub::rpc_error(reply)); d.failed = true; again = false; }
    // two went out on one base, the line having broken between them: the file holds the first, nobody else's
    else if reply["result"]["conflict"] == true && sha == d.sha { again = true; }
    else if reply["result"]["conflict"] == true { d.conflict = Some(sha); d.said = trs("The file changed on disk since it was opened"); d.failed = true; again = false; }
    else { d.sha = sha; d.saved = text; d.conflict = None; d.said = tf("gpui.b.files.saved.file", &[("name", last(&d.rel).into())]); d.head = None; }
    if again && dirty(d, cx) { send(tx, d, false, cx) }
}
fn load_failed(d: &mut Doc, why: String) {
    // A first read may still be queued for reconnect. Only a reload could replace edits.
    if d.sha.is_empty() { d.load = Load::Failed(why); }
    else { d.load_id = 0; d.load = Load::Ready; d.said = why; }
}
fn loaded(d: &mut Doc, reply: &Value, cx: &mut Context<Backplane>) {
    let v = &reply["result"];
    if reply["ok"] != true { return load_failed(d, trs(&crate::hub::rpc_error(reply))) }
    if v["binary"] == true { return load_failed(d, trs("This file is binary: it has no text to show here.")) }
    let Some(text) = v["text"].as_str() else { return load_failed(d, trs("The hub is not reachable. Try again.")) };
    d.load_id = 0;
    d.said.clear();
    let text = text.to_string();
    d.sha = v["sha"].as_str().unwrap_or("").to_string(); d.saved = text.clone(); d.truncated = v["truncated"] == true; d.load = Load::Ready; d.conflict = None; d.head = None;
    d.ed.update(cx, |c, cx| c.set(text, cx));
    d.painted = None;
    d.find_sig = None;
    *d.csv_cache.borrow_mut() = None;
    *d.diff_cache.borrow_mut() = None;
}
/// The line is gone: a save on its way may get no answer, so the next press does not wait for it.
pub fn cut(this: &mut Backplane) {
    let ui = &mut this.screens.files;
    for d in ui.doc.iter_mut().chain(&mut ui.kept) {
        if d.load == Load::Loading { load_failed(d, trs("The hub is not reachable. Try again.")); }
        if !d.sent.is_empty() && !d.cut { d.cut = true; d.failed = true; d.again = false; d.said = trs("The hub is not reachable. Try again."); } }
}
pub fn reload(this: &mut Backplane, cx: &mut Context<Backplane>) {
    if let Some(d) = this.screens.files.doc.as_mut() { load(&this.tx, d) }
    tell(this, cx);
    cx.notify();
}
pub fn set_view(this: &mut Backplane, v: View, cx: &mut Context<Backplane>) {
    let Some(d) = this.screens.files.doc.as_mut() else { return };
    d.view = v;
    if v == View::Diff && d.head.is_none() { if let Some(id) = ask(&this.tx, d, "files.git", json!({})) { d.head_id = id } }
    cx.notify();
}
pub fn reveal(this: &mut Backplane, how: &str, cx: &mut Context<Backplane>) {
    let Some(d) = this.screens.files.doc.as_ref() else { return };
    let p = json!({"thread": d.at.1, "path": d.rel, "how": how});
    let _ = this.tx.try_send(Command::Rpc("files.reveal".into(), super::settings::Secret(p), "files-reveal"));
    cx.notify();
}

/// A script step `files` "doc:...": "type:TEXT" (at the top of the file), "find:Q" (opens the find bar on Q, selects the first match),
/// "view:edit|rendered|diff", "save", "sort:N" (a table's column N; again flips it). For the e2e screenshots.
pub fn script(this: &mut Backplane, spec: &str, cx: &mut Context<Backplane>) -> Result<(), String> {
    let (cmd, arg) = spec.split_once(':').unwrap_or((spec, ""));
    /* i18n-ok: a script step's error */ let Some(d) = this.screens.files.doc.as_mut() else { return Err("no document on show".into()) };
    match cmd {
        "type" => { let t = arg.replace("\\n", "\n"); d.ed.update(cx, |c, cx| c.editor_mut(cx, |e| { e.set_selection(0..0); e.insert(&t); })); }
        "find" => { d.find_open = true; let q = arg.to_string(); d.find.update(cx, |f, cx| f.set(q, cx)); step_find(this, 1, cx); }
        "view" => { let v = match arg { "rendered" => View::Rendered, "diff" => View::Diff, _ => View::Edit }; set_view(this, v, cx); }
        "save" => save(this, false, cx),
        "sort" => { let n: usize = arg.parse().map_err(|_| "sort:N")?; d.csv_sort = Some(match d.csv_sort { Some((c, up)) if c == n => (n, !up), _ => (n, true) }); }
        /* i18n-ok: a script step's error */ _ => return Err(format!("unknown doc step {cmd}")),
    }
    cx.notify();
    Ok(())
}

// ------------------------------------------------------------------ elements

fn btn(cx: &mut Context<Backplane>, light: bool, id: &str, label: String, on: bool, primary: bool, enabled: bool, f: impl Fn(&mut Backplane, &mut Window, &mut Context<Backplane>) + 'static) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let b = super::viewer::tall(div().id(SharedString::from(id.to_string()))).flex_none().whitespace_nowrap().px_2().text_size(crate::scale::tpx(12.)).border_1()
        .when(primary && enabled, |d| d.border_color(c("accent")).bg(c("accent")).text_color(c("on-accent")).font_weight(FontWeight::MEDIUM))
        .when(!(primary && enabled) && on, |d| d.bg(super::viewer::active_tint_bg(light)).border_color(super::viewer::active_tint_border(light)).text_color(c("accent")).font_weight(FontWeight::MEDIUM))
        .when(!(primary && enabled) && !on, |d| d.border_color(gpui::transparent_black()).text_color(c("dim")))
        .child(label);
    if !enabled { return b.opacity(0.35).into_any_element() }
    b.cursor_pointer().hover(|s| if primary || on { s.opacity(0.9) } else { s.bg(c("raise")).text_color(c("text")) }).on_click(cx.listener(move |this, _, w, cx| f(this, w, cx))).into_any_element()
}
fn seg(cx: &mut Context<Backplane>, light: bool, items: &[(&'static str, String, View)], cur: View) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut s = super::viewer::seg_track(light, false);
    for (id, label, v) in items {
        let v = *v; let on = v == cur;
        s = s.child(super::viewer::seg_item(light, on, false, div().id(*id))
            .cursor_pointer().when(!on, |d| d.hover(|s| s.bg(c("panel")).text_color(c("text"))))
            .child(label.clone()).on_click(cx.listener(move |this, _, _, cx| set_view(this, v, cx))));
    }
    s.into_any_element()
}

/// The bar's controls for the document on show (between the name and the pane's own actions).
pub fn tools(cx: &mut Context<Backplane>, light: bool, d: &Doc, far: bool) -> Vec<AnyElement> {
    let mut v = vec![];
    let is_dirty = dirty(d, cx);
    let c = |n: &str| theme::color(light, n);
    if is_dirty { v.push(div().px_2().rounded(px(8.)).text_size(crate::scale::tpx(11.)).text_color(c("warn")).bg(gpui::Hsla::from(c("warn")).opacity(0.15)).child(trs("Unsaved")).into_any_element()); }
    let mut modes: Vec<(&'static str, String, View)> = vec![];
    if has_rendered(&d.rel) { modes.push(("doc-rendered", if is_table(&d.rel) { trs("Table") } else { trs("Preview") }, View::Rendered)); }
    modes.push(("doc-edit", trs("Edit"), View::Edit));
    modes.push(("doc-diff", trs("Diff"), View::Diff));
    v.push(seg(cx, light, &modes, d.view));
    if d.view == View::Edit { v.push(btn(cx, light, "doc-find", trs("Find"), d.find_open, false, true, |this, w, cx| toggle_find(this, w, cx))); }
    let can = is_dirty && !d.truncated && d.load == Load::Ready;
    v.push(btn(cx, light, "doc-save", trs("Save"), false, true, can, |this, _, cx| save(this, false, cx)));
    if !far {
        // an icon (the bar is a side pane's width); its name in the tooltip, as the platform says it
        let label = if cfg!(target_os = "macos") { trs("Reveal in Finder") } else if cfg!(windows) { trs("Show in File Explorer") } else { trs("Open in Folder") };
        v.push(super::viewer::tall(div().id("doc-reveal")).flex_none().size(crate::scale::tpx(super::head::BTN_H)).justify_center().cursor_pointer()
            .hover(|s| s.bg(c("raise"))).child(crate::art::icon("folder", 14., c("dim"))).tooltip(crate::keys::tip_raw(&label, "", light))
            .on_click(cx.listener(|this, _, _, cx| reveal(this, "reveal", cx))).into_any_element());
    }
    v
}

fn toggle_find(this: &mut Backplane, w: &mut Window, cx: &mut Context<Backplane>) {
    let Some(d) = this.screens.files.doc.as_mut() else { return };
    d.find_open = !d.find_open;
    if d.find_open {
        // the selection, when it is one line, is what to find
        let sel = d.ed.read(cx).editor().selected().to_string();
        if !sel.is_empty() && !sel.contains('\n') { d.find.update(cx, |f, cx| f.set(sel, cx)); }
        w.focus(&d.find.read(cx).focus_handle(cx));
    } else { w.focus(&d.ed.read(cx).focus_handle(cx)); }
    cx.notify();
}

#[derive(Debug, PartialEq)]
enum DocKey { Save, Find, Replace, Escape }

fn doc_key(stroke: &Keystroke) -> Option<DocKey> {
    let m = &stroke.modifiers;
    // A suppressed app chord (e.g. Ctrl+Shift+S) or an AltGr character must not save the file.
    if m.shift || m.alt || m.function { return None }
    match (m.control, m.platform, stroke.key.as_str()) {
        (false, false, "escape") => Some(DocKey::Escape),
        (true, false, "s") | (false, true, "s") => Some(DocKey::Save),
        (true, false, "f") | (false, true, "f") => Some(DocKey::Find),
        (true, false, "h") | (false, true, "h") => Some(DocKey::Replace),
        _ => None,
    }
}

/// The body for the document: loading, the editor, the rendered view or the diff, with the find bar, the conflict bar and a status line.
pub fn body(cx: &mut Context<Backplane>, light: bool, d: &Doc, rendered: Option<AnyElement>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut col = div().size_full().flex().flex_col().min_h_0().key_context("FilesDoc").on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
        match doc_key(&e.keystroke) {
            Some(DocKey::Save) => save(this, false, cx),
            Some(DocKey::Find) => toggle_find(this, w, cx),
            Some(DocKey::Replace) => {
                if let Some(d) = this.screens.files.doc.as_mut() {
                    d.find_open = true;
                    w.focus(&d.repl.read(cx).focus_handle(cx));
                    cx.notify();
                }
            }
            Some(DocKey::Escape) => {
                let Some(d) = this.screens.files.doc.as_mut().filter(|d| d.find_open) else { return };
                d.find_open = false;
                w.focus(&d.ed.read(cx).focus_handle(cx));
                cx.notify();
            }
            None => return,
        }
        cx.stop_propagation();
    }));
    if d.conflict.is_some() && d.load == Load::Ready {
        col = col.child(div().flex().items_center().gap_2().px_3().py_1().bg(gpui::Hsla::from(c("warn")).opacity(0.16)).border_b_1().border_color(gpui::Hsla::from(c("warn")).opacity(0.4)).text_size(crate::scale::tpx(12.))
            .child(div().flex_1().child(tf("gpui.b.files.conflict", &[("name", last(&d.rel).into())])))
            .child(btn(cx, light, "doc-compare", trs("Compare"), false, false, true, |this, _, cx| { if let Some(d) = this.screens.files.doc.as_mut() { d.head = None; } set_view(this, View::Diff, cx) }))
            .child(btn(cx, light, "doc-reload", trs("Reload"), false, false, true, |this, _, cx| reload(this, cx)))
            .child(btn(cx, light, "doc-overwrite", trs("Overwrite"), false, false, true, |this, _, cx| save(this, true, cx))));
    }
    if d.find_open && d.view == View::Edit {
        let n = d.matches.len();
        let field = |e: &Entity<Composer>, w: f32| div().w(px(w)).px_2().py(px(2.)).border_1().border_color(c("line")).rounded(px(4.)).bg(c("view")).text_size(crate::scale::tpx(12.)).child(e.clone());
        col = col.child(div().flex().items_center().gap_2().px_3().py_1().border_b_1().border_color(c("line")).bg(c("panel")).text_size(crate::scale::tpx(12.))
            .child(crate::art::icon("search", 13., c("dim"))).child(field(&d.find, 220.))
            .child(div().min_w(px(70.)).text_color(c(if n == 0 && !d.find.read(cx).content.is_empty() { "bad" } else { "dim" })).child(if d.find.read(cx).content.is_empty() { String::new() } else { tf("gpui.b.files.matches", &[("n", n.into())]) }))
            .child(btn(cx, light, "find-prev", "↑".into(), false, false, n > 0, |this, _, cx| step_find(this, -1, cx)))
            .child(btn(cx, light, "find-next", "↓".into(), false, false, n > 0, |this, _, cx| step_find(this, 1, cx)))
            .child(field(&d.repl, 180.))
            .child(btn(cx, light, "find-replace", trs("Replace"), false, false, n > 0, |this, _, cx| replace(this, false, cx)))
            .child(btn(cx, light, "find-all", trs("All"), false, false, n > 0, |this, _, cx| replace(this, true, cx))));
    }
    let main: AnyElement = match (&d.load, d.view) {
        (Load::Loading, _) => div().p_3().text_color(c("dim")).child(trs("Loading…")).into_any_element(),
        (Load::Failed(e), _) => {
            let path = d.rel.clone();
            div().p_3().flex().flex_col().items_start().gap_2().text_color(c("bad"))
                .child(tf("gpui.preview.failed",&[("file",last(&path).into())])).child(e.clone())
                .child(btn(cx,light,"text-retry",trs("Retry"),false,false,true,move |app,_,cx|{
                    if app.data["thread"]["viewer"]["open"] == "text" && app.screens.files.doc.as_ref().is_some_and(|doc|
                        doc.rel == path && matches!(doc.load,Load::Failed(_)) && doc.ed.read(cx).content.as_ref() == doc.saved) {
                        reload(app,cx);
                    }
                })).into_any_element()
        },
        (_, View::Rendered) if is_table(&d.rel) => table(cx, light, d),
        (_, View::Rendered) => rendered.unwrap_or_else(|| div().into_any_element()),
        (_, View::Diff) => diff_view(light, d, cx),
        _ => div().flex_1().min_h_0().pl(px(46. * crate::scale::s())).pr_2().py_1().bg(c("view")).font_family(crate::art::MONO).child(d.ed.clone()).into_any_element(),
    };
    col = col.child(div().flex_1().min_h_0().flex().flex_col().overflow_hidden().child(main));
    // status: caret, language, size, saved state
    let (line, colm) = { let ed = d.ed.read(cx); caret_line_col(ed.content.as_ref(), ed.editor().head()) };
    let is_dirty = dirty(d, cx);
    col = col.child(div().flex().items_center().gap_4().px_3().h(px(24.)).border_t_1().border_color(c("line")).bg(c("panel")).text_size(crate::scale::tpx(11.)).text_color(c("dim"))
        .child(tf("gpui.b.files.caret", &[("line", line.into()), ("col", colm.into())]))
        .child(syntax::lang_name(d.lang).to_string())
        .child(format!("{} B", d.saved.len()))
        .when(d.truncated, |s| s.child(trs("Read-only: too large to edit here")))
        .child(div().flex_1())
        .when(!d.said.is_empty(), |s| s.child(d.said.clone()))
        .child(div().text_color(c(if is_dirty { "warn" } else { "dim" })).child(if is_dirty { trs("● Unsaved changes") } else if d.load == Load::Ready { trs("Saved") } else { String::new() })));
    col.into_any_element()
}

/// Caret (1-based line, 1-based column), snapping `head` down to a valid UTF-8 char boundary so slicing never panics.
fn caret_line_col(t: &str, head: usize) -> (usize, usize) {
    let mut h = head.min(t.len());
    while h > 0 && !t.is_char_boundary(h) { h -= 1; }
    let prefix = &t[..h];
    let ls = prefix.rfind('\n').map_or(0, |k| k + 1);
    let line = prefix.as_bytes().iter().filter(|&&b| b == b'\n').count() + 1;
    let colm = t[ls..h].chars().count() + 1;
    (line, colm)
}

// ------------------------------------------------------------------ CSV

/// RFC 4180 rows (quotes, "" escapes, newlines in quotes), at most `max`.
pub fn parse_csv(text: &str, sep: char, max: usize) -> Vec<Vec<String>> {
    let mut rows = vec![]; let mut row = vec![]; let mut f = String::new(); let mut q = false;
    let mut it = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(ch) = it.next() {
        if q { if ch == '"' { if it.peek() == Some(&'"') { f.push('"'); it.next(); } else { q = false } } else { f.push(ch) } }
        else if ch == '"' && f.is_empty() { q = true }
        else if ch == sep { row.push(std::mem::take(&mut f)) }
        else if ch == '\n' || ch == '\r' { if ch == '\r' && it.peek() == Some(&'\n') { it.next(); } row.push(std::mem::take(&mut f)); rows.push(std::mem::take(&mut row)); if rows.len() >= max { return rows } }
        else { f.push(ch) }
    }
    if !f.is_empty() || !row.is_empty() { row.push(f); rows.push(row); }
    rows
}
pub fn sep_of(rel: &str, text: &str) -> char {
    if rel.to_ascii_lowercase().ends_with(".tsv") { return '\t' }
    let first = text.lines().next().unwrap_or("");
    let n = |c: char| first.matches(c).count();
    if n(';') > n(',') && n(';') > n('\t') { ';' } else if n('\t') > n(',') { '\t' } else { ',' }
}
/// A cell's value when it is a number with an SI prefix and a unit (a BOM's 10k, 4.7uF, 100 nF) or an exponent (SPICE's 1.0e-06), for sorting.
/// The web's `cellValue` (files-model.ts) reads the same numbers.
pub fn value_of(s: &str) -> Option<f64> {
    let t = s.trim();
    let mut end = t.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+')).unwrap_or(t.len());
    if end == 0 { return None }
    // an e with no digits after it is a unit's letter
    if t[end..].starts_with(['e', 'E']) {
        let sign = usize::from(t[end + 1..].starts_with(['-', '+']));
        let digits = t[end + 1 + sign..].bytes().take_while(u8::is_ascii_digit).count();
        if (1..=3).contains(&digits) { end += 1 + sign + digits }
    }
    let n: f64 = t[..end].parse().ok()?;
    if !n.is_finite() { return None }
    let rest = t[end..].trim_start();
    let is_unit = |c: char| c.is_ascii_alphabetic() || matches!(c, 'Ω' | '\u{2126}' | '%');
    let mut ch = rest.chars();
    let m = match ch.next() {
        None => 1.,
        Some('p') => 1e-12,
        Some('n') => 1e-9,
        Some('u') | Some('µ') | Some('\u{3bc}') => 1e-6,
        Some('m') => 1e-3,
        Some('k') | Some('K') => 1e3,
        Some('M') => 1e6,
        Some('G') => 1e9,
        Some(c) if is_unit(c) => return if ch.all(is_unit) { Some(if n == 0. { 0. } else { n }) } else { None },
        _ => return None,
    };
    if !ch.as_str().trim_start().chars().all(is_unit) { return None }
    let v = n * m;
    v.is_finite().then_some(if v == 0. { 0. } else { v })
}
/// Natural order: digits as numbers ("R2" before "R10"), case-insensitive, without heap allocations.
pub fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    match (value_of(a), value_of(b)) {
        (Some(x), Some(y)) => return x.total_cmp(&y),
        (Some(_), None) => return std::cmp::Ordering::Less, (None, Some(_)) => return std::cmp::Ordering::Greater, _ => {}
    }
    let (mut ra, mut rb) = (a, b);
    loop {
        match (ra.chars().next(), rb.chars().next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(p), Some(q)) if p.is_ascii_digit() && q.is_ascii_digit() => {
                let da = ra.bytes().take_while(u8::is_ascii_digit).count();
                let db = rb.bytes().take_while(u8::is_ascii_digit).count();
                let na = ra[..da].trim_start_matches('0');
                let nb = rb[..db].trim_start_matches('0');
                let o = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
                if o.is_ne() { return o }
                ra = &ra[da..];
                rb = &rb[db..];
            }
            (Some(p), Some(q)) => {
                let o = p.to_ascii_lowercase().cmp(&q.to_ascii_lowercase());
                if o.is_ne() { return o }
                ra = &ra[p.len_utf8()..];
                rb = &rb[q.len_utf8()..];
            }
        }
    }
}
pub fn order(rows: &[Vec<String>], sort: Option<(usize, bool)>) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..rows.len()).collect();
    if let Some((col, desc)) = sort { idx.sort_by(|&i, &j| { let o = natural(rows[i].get(col).map_or("", |s| s), rows[j].get(col).map_or("", |s| s)); if desc { o.reverse() } else { o } }); }
    idx
}

/// Update the cached CSV parse/sort for `(rel, text, sort)`: re-parses only when `text` changes, re-sorts only when `sort` or `text` changes.
fn ensure_csv_cache(slot: &mut Option<CsvCache>, rel: &str, text: &str, sort: Option<(usize, bool)>) -> bool {
    let text_sig = sig(text);
    let text_len = text.len();
    let text_hit = slot.as_ref().is_some_and(|c| c.text_sig == text_sig && c.text_len == text_len);
    if !text_hit {
        let rows = parse_csv(text, sep_of(rel, text), 200_000);
        if rows.is_empty() {
            *slot = None;
            return false;
        }
        let mut it = rows.into_iter();
        let header = it.next().unwrap_or_default();
        let data = Rc::new(it.collect::<Vec<_>>());
        let cols = header.len().max(data.iter().take(200).map(Vec::len).max().unwrap_or(0));
        let widths = Rc::new((0..cols).map(|k| {
            let n = data.iter().take(200).map(|r| r.get(k).map_or(0, |s| s.chars().count())).max().unwrap_or(0).max(header.get(k).map_or(0, |s| s.chars().count()) + 2);
            (16. + 7.2 * n as f32).clamp(56., 320.)
        }).collect());
        let ord = Rc::new(order(&data, sort));
        *slot = Some(CsvCache { text_sig, text_len, header, data, cols, widths, sort, ord });
        return true;
    }
    if let Some(c) = slot.as_mut() {
        if c.sort != sort {
            c.ord = Rc::new(order(&c.data, sort));
            c.sort = sort;
        }
    }
    true
}

fn table(cx: &mut Context<Backplane>, light: bool, d: &Doc) -> AnyElement {
    let c = move |n: &str| theme::color(light, n);
    let text = d.ed.read(cx).content.clone();
    let mut cache_guard = d.csv_cache.borrow_mut();
    if !ensure_csv_cache(&mut cache_guard, &d.rel, &text, d.csv_sort) {
        return div().p_3().text_color(c("dim")).child(trs("This table is empty")).into_any_element();
    }
    let Some(cache) = cache_guard.as_ref() else {
        return div().p_3().text_color(c("dim")).child(trs("This table is empty")).into_any_element();
    };
    let cols = cache.cols;
    let widths = cache.widths.clone();
    let data = cache.data.clone();
    let ord = cache.ord.clone();
    let sort = d.csv_sort;
    let mut head = div().flex().h(px(28.)).bg(c("panel")).border_b_1().border_color(c("rule")).text_size(crate::scale::tpx(12.)).child(div().w(crate::scale::tpx(52.)).flex_none().text_color(c("faint")).px_2().child("#"));
    for k in 0..cols {
        let on = sort.map_or(false, |s| s.0 == k);
        let arrow = match sort { Some((s, true)) if s == k => "▼", Some((s, false)) if s == k => "▲", _ => "↕" };
        head = head.child(div().id(SharedString::from(format!("csv-h-{k}"))).w(px(widths[k])).flex_none().flex().items_center().gap_1().px_2().border_r_1().border_color(c("line")).cursor_pointer().hover(|s| s.bg(c("raise")))
            .text_color(c(if on { "accent" } else { "text" })).font_weight(FontWeight::SEMIBOLD)
            .child(div().flex_1().overflow_hidden().whitespace_nowrap().child(cache.header.get(k).cloned().unwrap_or_else(|| format!("{}", k + 1))))
            .child(div().text_size(crate::scale::tpx(9.)).text_color(c(if on { "accent" } else { "faint" })).child(arrow))
            .on_click(cx.listener(move |this, _, _, cx| { if let Some(d) = this.screens.files.doc.as_mut() { d.csv_sort = match d.csv_sort { Some((s, false)) if s == k => Some((k, true)), Some((s, true)) if s == k => None, _ => Some((k, false)) }; } cx.notify(); })));
    }
    drop(cache_guard);
    let n = ord.len();
    let (data2, ord2, w2) = (data.clone(), ord.clone(), widths.clone());
    let list = uniform_list("csv-rows", n, move |range: Range<usize>, _w, _cx| {
        range.map(|i| {
            let r = &data2[ord2[i]];
            let mut row = div().flex().h(px(26.)).border_b_1().border_color(gpui::Hsla::from(c("line")).opacity(0.6)).text_size(crate::scale::tpx(12.)).when(i % 2 == 1, |d| d.bg(gpui::Hsla::from(c("text")).opacity(0.025)))
                .child(div().w(crate::scale::tpx(52.)).flex_none().px_2().text_color(c("faint")).font_family(crate::art::MONO).child((ord2[i] + 2).to_string()));
            for k in 0..cols {
                let cell = r.get(k).cloned().unwrap_or_default();
                let num = value_of(&cell).is_some();
                row = row.child(div().w(px(w2[k])).flex_none().px_2().overflow_hidden().whitespace_nowrap().border_r_1().border_color(gpui::Hsla::from(c("line")).opacity(0.6)).when(num, |d| d.font_family(crate::art::MONO)).child(cell));
            }
            row
        }).collect::<Vec<_>>()
    }).track_scroll(d.csv.clone()).flex_1().min_h_0();
    let total: f32 = f32::from(crate::scale::tpx(52.)) + widths.iter().sum::<f32>();
    div().size_full().flex().flex_col()
        .child(div().flex().items_center().gap_3().px_3().h(px(28.)).border_b_1().border_color(c("line")).text_size(crate::scale::tpx(12.))
            .child(tf("gpui.b.files.csv.rows", &[("n", n.into()), ("cols", cols.into())]))
            .child(div().text_color(c("dim")).child(trs("Click a column to sort; BOM values sort by value"))))
        .child(div().id("csv-x").flex_1().min_h_0().overflow_x_scroll().child(div().w(px(total)).h_full().flex().flex_col().child(head).child(list)))
        .into_any_element()
}

// ------------------------------------------------------------------ diff

/// The edit against `head`, line by line: (kind: 0 same, 1 added, 2 removed, old line no, new line no, text). Long runs of unchanged lines fold to 3 either side.
pub fn diff_lines(head: &str, now: &str) -> Vec<(u8, usize, usize, String)> {
    use similar::{ChangeTag, TextDiff};
    let d = TextDiff::from_lines(head, now);
    let mut out = vec![];
    for group in d.grouped_ops(3) {
        if !out.is_empty() { out.push((3, 0, 0, String::new())); }
        for op in group { for ch in d.iter_changes(&op) {
            let k = match ch.tag() { ChangeTag::Equal => 0, ChangeTag::Insert => 1, ChangeTag::Delete => 2 };
            out.push((k, ch.old_index().map_or(0, |i| i + 1), ch.new_index().map_or(0, |i| i + 1), ch.value().trim_end_matches('\n').to_string()));
        } }
    }
    out
}

/// Update the cached git diff for `(head, now)`, avoiding Myers recomputation on unchanged frames.
fn ensure_diff_cache<'a>(slot: &'a mut Option<DiffCache>, head: Option<&str>, now: &str) -> &'a DiffCache {
    let head_present = head.is_some();
    let base = head.unwrap_or("");
    let (head_sig, head_len) = (sig(base), base.len());
    let (now_sig, now_len) = (sig(now), now.len());
    let hit = slot.as_ref().is_some_and(|c| {
        c.head_present == head_present
            && c.head_sig == head_sig
            && c.head_len == head_len
            && c.now_sig == now_sig
            && c.now_len == now_len
    });
    if !hit { *slot = None; }
    slot.get_or_insert_with(|| {
        let lines = diff_lines(base, now);
        let (add, del) = (lines.iter().filter(|l| l.0 == 1).count(), lines.iter().filter(|l| l.0 == 2).count());
        DiffCache { head_present, head_sig, head_len, now_sig, now_len, lines, add, del }
    })
}

fn diff_view(light: bool, d: &Doc, cx: &mut Context<Backplane>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let Some(head) = &d.head else { return div().p_3().text_color(c("dim")).child(trs("Asking git for the last commit…")).into_any_element() };
    let now = d.ed.read(cx).content.clone();
    let mut cache_guard = d.diff_cache.borrow_mut();
    let cache = ensure_diff_cache(&mut cache_guard, head.as_deref(), &now);
    let mut col = div().flex().flex_col().font_family(crate::art::MONO).text_size(crate::scale::tpx(12.));
    if head.is_none() { col = col.child(div().px_3().py_1().text_color(c("dim")).child(trs("Git holds no earlier version of this file: everything is new"))); }
    if cache.lines.is_empty() { col = col.child(div().p_3().text_color(c("dim")).child(trs("No changes since the last commit"))); }
    let (add, del) = (cache.add, cache.del);
    for (k, o, n, t) in cache.lines.iter().take(6000) {
        let (k, o, n) = (*k, *o, *n);
        if k == 3 { col = col.child(div().h(px(18.)).px_3().bg(c("panel")).text_color(c("faint")).child("⋯")); continue }
        let bg = match k { 1 => c("add-bg"), 2 => c("del-bg"), _ => c("view") };
        col = col.child(div().flex().bg(bg).min_h(px(19.))
            .child(div().w(crate::scale::tpx(44.)).flex_none().text_color(c("faint")).px_1().child(if o > 0 { o.to_string() } else { String::new() }))
            .child(div().w(crate::scale::tpx(44.)).flex_none().text_color(c("faint")).px_1().child(if n > 0 { n.to_string() } else { String::new() }))
            .child(div().w(crate::scale::tpx(16.)).flex_none().text_color(c(match k { 1 => "ok", 2 => "bad", _ => "faint" })).child(match k { 1 => "+", 2 => "−", _ => " " }))
            .child(div().flex_none().whitespace_nowrap().child(t.clone())));
    }
    drop(cache_guard);
    div().size_full().flex().flex_col()
        .child(div().flex().gap_3().px_3().h(px(26.)).items_center().border_b_1().border_color(c("line")).text_size(crate::scale::tpx(12.))
            .child(div().text_color(c("ok")).child(format!("+{add}"))).child(div().text_color(c("bad")).child(format!("−{del}")))
            .child(crate::ui::icon_label().text_color(c("dim")).child(trs("Against the last commit"))))
        .child(div().id("doc-diff").flex_1().min_h_0().flex().items_start().overflow_scroll().child(col.flex_none().min_w_full()))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    /// The window's own requests for a file, as the hub gets them, each with how it is answered: through the window's own way in for events.
    #[cfg(target_os = "linux")]
    struct Asked { way: Box<dyn Fn(Value) -> crate::hub::Event>, op: String, p: Value }
    #[cfg(target_os = "linux")]
    impl Asked {
        fn of(&self, k: &str) -> &str { self.p[k].as_str().unwrap_or("") }
        fn take(rx: &mut tokio::sync::mpsc::Receiver<Command>) -> Vec<Asked> {
            use crate::hub::{self, Event};
            let mut v: Vec<Asked> = vec![];
            while let Ok(c) = rx.try_recv() {
                let (m, p, way): (String, Value, Box<dyn Fn(Value) -> Event>) = match c {
                    Command::Rpc(m, p, tag) => (m, p.0.clone(), Box::new(move |r: Value| if r["ok"] == true { Event::Rpc(tag, true, r["result"].to_string()) } else { Event::Rpc(tag, false, hub::rpc_error(&r)) })),
                    Command::Ask(m, p, id) => (m, p, Box::new(move |r| Event::Answer(id, r))),
                    _ => continue };
                // a document's own: a request for the whole project names no path
                let op = match m.as_str() { "files.op" => p["op"].as_str().unwrap_or("").to_string(), "files.git" if p["path"].is_string() => "head".into(), "files.reveal" => "reveal".into(), _ => continue };
                v.push(Asked { way, op, p });
            }
            v
        }
    }
    #[cfg(target_os = "linux")]
    fn text_of(path: &str, text: &str, sha: &str) -> Value { json!({"ok": true, "result": {"path": path, "text": text, "sha": sha}}) }
    /// The window asked for the file's text and gets it.
    #[cfg(target_os = "linux")]
    fn load_as(a: &mut Backplane, rx: &mut tokio::sync::mpsc::Receiver<Command>, text: &str, sha: &str, cx: &mut Context<Backplane>) {
        let q = Asked::take(rx).into_iter().rfind(|q| q.op == "load").expect("the text was not asked for"); // i18n-ok: test
        a.receive((q.way)(text_of(q.of("path"), text, sha)), cx);
    }

    #[cfg(target_os = "linux")] // windows that draw nowhere are the Linux client's
    #[test] fn the_colours_follow_the_text() {
        let o = crate::screens::size_matrix::child("screens::codeedit::tests::colours_in_a_window", &crate::tmp::dir("colours-home")).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    /// A file opened, typed in and taken back, with nothing from the hub but the file.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "opens a window: the_colours_follow_the_text runs it in a home of its own"]
    fn colours_in_a_window() {
        use crate::hub;
        gpui::enable_headless_windows();
        gpui::Application::headless().with_assets(crate::art::Assets).run(|cx| {
            let window = cx.open_window(Default::default(), |w, cx| cx.new(|cx| {
                let config = hub::Config { hub: String::new(), token_file: std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join("token")).unwrap(), unpaired: true, paired: false, pending: false,
                    launched: false, swatches: false, gallery: false, fonts: false, pair_link: None, theme: None, exit_after: None, script: None, solid_demo: None };
                Backplane::new(w, cx, config, std::time::Instant::now())
            })).unwrap();
            let (tx, mut asked) = tokio::sync::mpsc::channel(64);
            window.update(cx, |a, _, _| a.tx = tx).unwrap();
            let mut step = |what: &str, f: &mut dyn FnMut(&mut Backplane, &mut Context<Backplane>)| {
                window.update(cx, |a, _, cx| f(a, cx)).unwrap();
                window.update(cx, |a, _, cx| {
                    let light = a.light();
                    let d = a.screens.files.doc.as_ref().unwrap();
                    let text = d.ed.read(cx).content.clone();
                    assert!(!text.is_empty() && d.painted == Some(sig_mix((sig(&text), text.len(), light))), "{what}: the colours are another text's");
                }).unwrap();
            };
            step("opened", &mut |a, cx| { open(a, "x.rs", cx); load_as(a, &mut asked, "fn a() {}\nlet b = 1;", "1", cx); });
            step("typed in", &mut |a, cx| script(a, "type:// new\\n", cx).unwrap());
            step("deleted", &mut |a, cx| { let ed = a.screens.files.doc.as_ref().unwrap().ed.clone(); ed.update(cx, |c, cx| c.editor_mut(cx, |e| { e.set_selection(0..3); e.insert(""); })); });
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
    #[cfg(target_os = "linux")]
    #[test] fn what_is_typed_while_a_save_is_on_its_way_stays_unsaved() {
        let o = crate::screens::size_matrix::child("screens::codeedit::tests::saves_in_a_window", &crate::tmp::dir("saves-home")).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    /// The window's own requests are taken as the hub gets them, and answered through the window's own way in for events.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "opens a window: what_is_typed_while_a_save_is_on_its_way_stays_unsaved runs it in a home of its own"]
    fn saves_in_a_window() {
        use crate::hub::{self, Event};
        gpui::enable_headless_windows();
        gpui::Application::headless().with_assets(crate::art::Assets).run(|cx| {
            let window = cx.open_window(Default::default(), |w, cx| cx.new(|cx| {
                let config = hub::Config { hub: String::new(), token_file: std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join("token")).unwrap(), unpaired: true, paired: false, pending: false,
                    launched: false, swatches: false, gallery: false, fonts: false, pair_link: None, theme: None, exit_after: None, script: None, solid_demo: None };
                Backplane::new(w, cx, config, std::time::Instant::now())
            })).unwrap();
            let (tx, mut asked) = tokio::sync::mpsc::channel(64);
            window.update(cx, |a, _, cx| {
                a.tx = tx;
                // the saves the hub got: how each is answered, its text and its base
                fn saves(rx: &mut tokio::sync::mpsc::Receiver<Command>) -> Vec<(Box<dyn Fn(Value) -> Event>, String, String)> { Asked::take(rx).into_iter().filter(|q| q.op == "save").map(|q| { let (t, b) = (q.of("text").to_string(), q.of("base").to_string()); (q.way, t, b) }).collect() }
                let ok = |sha: &str| json!({"ok": true, "result": {"path": "x.rs", "op": "save", "sha": sha}}); let no = |sha: &str| json!({"ok": true, "result": {"path": "x.rs", "op": "save", "conflict": true, "sha": sha}});
                let typed = |a: &mut Backplane, t: &str, cx: &mut Context<Backplane>| script(a, &format!("type:{t}"), cx).unwrap();
                let doc = |a: &Backplane, cx: &App| { let d = a.screens.files.doc.as_ref().unwrap(); (d.saved.clone(), d.sha.clone(), dirty(d, cx), d.conflict.clone()) };
                let s = String::from;

                open(a, "x.rs", cx);
                a.receive(Event::Error("gone".into()), cx);
                assert!(matches!(a.screens.files.doc.as_ref().unwrap().load, Load::Failed(_)));
                load_as(a, &mut asked, "0", "s0", cx);
                assert_eq!(a.screens.files.doc.as_ref().unwrap().load, Load::Ready);
                assert_eq!(doc(a, cx), (s("0"), s("s0"), false, None));
                // typed between the save and its answer: unsaved, and the next save carries it on the new version
                typed(a, "a", cx); save(a, false, cx); typed(a, "b", cx); let mut on = saves(&mut asked); assert_eq!((on.len(), on[0].1.as_str(), on[0].2.as_str()), (1, "a0", "s0"));
                a.receive((on.remove(0).0)(ok("s1")), cx); assert_eq!(doc(a, cx), (s("a0"), s("s1"), true, None), "typed meanwhile, and called saved");
                // Save pressed twice: the second waits for the first's answer, and goes by itself with what is there then
                save(a, false, cx); typed(a, "c", cx); save(a, false, cx); let mut on = saves(&mut asked); assert_eq!(on.len(), 1, "both on one version: the second would be refused");
                a.receive((on.remove(0).0)(ok("s2")), cx); let mut on = saves(&mut asked); assert_eq!((on.len(), on[0].1.as_str(), on[0].2.as_str()), (1, "cba0", "s2"));
                a.receive((on.remove(0).0)(ok("s3")), cx); assert_eq!(doc(a, cx), (s("cba0"), s("s3"), false, None)); assert!(saves(&mut asked).is_empty());
                // changed on disk, and typed on: nothing counts as saved, and Overwrite takes what is there now
                typed(a, "d", cx); save(a, false, cx); typed(a, "e", cx); save(a, false, cx); let mut on = saves(&mut asked); a.receive((on.remove(0).0)(no("else")), cx);
                assert_eq!(doc(a, cx), (s("cba0"), s("s3"), true, Some(s("else")))); assert!(saves(&mut asked).is_empty(), "the person is asked first");
                // A failed Reload, and a cut with an answer still in flight, leave Overwrite available.
                for cut in [false, true] {
                    reload(a, cx);
                    let q = Asked::take(&mut asked).into_iter().find(|q| q.op == "load").unwrap();
                    assert!(holds(a.screens.files.doc.as_ref().unwrap(), cx));
                    if cut {
                        a.receive(Event::Error("gone".into()), cx);
                        a.receive((q.way)(text_of("x.rs", "late", "old")), cx);
                    } else {
                        a.receive((q.way)(json!({"ok": false, "error": "read failed"})), cx);
                    }
                    assert_eq!(doc(a, cx), (s("cba0"), s("s3"), true, Some(s("else"))));
                }
                save(a, true, cx); let mut on = saves(&mut asked); assert_eq!((on[0].1.as_str(), on[0].2.as_str()), ("edcba0", "else")); a.receive((on.remove(0).0)(ok("s4")), cx); assert_eq!(doc(a, cx), (s("edcba0"), s("s4"), false, None));
                // refused: still unsaved
                typed(a, "f", cx); save(a, false, cx); let mut on = saves(&mut asked); a.receive((on.remove(0).0)(json!({"ok": false, "error": "disk full"})), cx); assert_eq!(doc(a, cx).0, "edcba0"); assert!(doc(a, cx).2);
                // Reload during a save: its answer says nothing of the text loaded since
                save(a, false, cx); let mut on = saves(&mut asked); reload(a, cx); load_as(a, &mut asked, "disk", "s5", cx); a.receive((on.remove(0).0)(ok("s6")), cx); assert_eq!(doc(a, cx), (s("disk"), s("s5"), false, None));
                // another file and back during a save: it is the same document, and the answer is its own
                typed(a, "g", cx); save(a, false, cx); let mut on = saves(&mut asked); open(a, "y.rs", cx); open(a, "x.rs", cx); typed(a, "h", cx); a.receive((on.remove(0).0)(ok("s7")), cx);
                assert_eq!(doc(a, cx), (s("gdisk"), s("s7"), true, None)); saves(&mut asked);
                // the line breaks with a save on its way: the next press does not wait for its answer; the file holding our own first save is nobody else's change
                save(a, false, cx); typed(a, "i", cx); a.receive(Event::Error("gone".into()), cx); save(a, false, cx); let mut on = saves(&mut asked); assert_eq!(on.len(), 2, "never sent again after a lost answer");
                a.receive((on.remove(0).0)(ok("s8")), cx); assert_eq!(doc(a, cx), (s("hgdisk"), s("s8"), true, None)); a.receive((on.remove(0).0)(no("s8")), cx);
                let mut on = saves(&mut asked); assert_eq!((on.len(), on[0].1.as_str(), on[0].2.as_str()), (1, "ihgdisk", "s8")); a.receive((on.remove(0).0)(ok("s9")), cx); assert_eq!(doc(a, cx), (s("ihgdisk"), s("s9"), false, None));
            }).unwrap();
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
    #[cfg(target_os = "linux")]
    #[test] fn a_document_is_one_threads_copy_and_unsaved_ones_are_kept() {
        let o = crate::screens::size_matrix::child("screens::codeedit::tests::copies_in_a_window", &crate::tmp::dir("copies-home")).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    /// Two threads of a project that show the same path, and the ways from one file to another. Every fault is told, not only the first.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "opens a window: a_document_is_one_threads_copy_and_unsaved_ones_are_kept runs it in a home of its own"]
    fn copies_in_a_window() {
        use crate::hub;
        gpui::enable_headless_windows();
        gpui::Application::headless().with_assets(crate::art::Assets).run(|cx| {
            let window = cx.open_window(Default::default(), |w, cx| cx.new(|cx| {
                let config = hub::Config { hub: String::new(), token_file: std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join("token")).unwrap(), unpaired: true, paired: false, pending: false,
                    launched: false, swatches: false, gallery: false, fonts: false, pair_link: None, theme: None, exit_after: None, script: None, solid_demo: None };
                Backplane::new(w, cx, config, std::time::Instant::now())
            })).unwrap();
            let (tx, mut rx) = tokio::sync::mpsc::channel(256);
            window.update(cx, |a, _, cx| {
                a.tx = tx;
                let mut bad: Vec<String> = vec![];
                let mut is = |what: &str, got: String, want: &str| if got != want { bad.push(format!("{what}: {got:?}, not {want:?}")) };
                // the hub's picture: this thread, with this file on show
                let show = |a: &mut Backplane, thread: &str, rel: &str, cx: &mut Context<Backplane>| { a.data["thread"] = json!({"id": format!("h|{thread}"), "viewer": {"open": "text", "file": {"name": last(rel), "rel": rel}}}); a.selected = thread.into(); crate::screens::filesui::sync(a, cx); };
                let on = |a: &Backplane, cx: &App| a.screens.files.doc.as_ref().map_or("none".to_string(), |d| format!("{}{} {}", if dirty(d, cx) { "*" } else { "" }, d.rel, if d.load == Load::Ready { d.ed.read(cx).content.to_string() } else { "loading".into() }));
                let typed = |a: &mut Backplane, t: &str, cx: &mut Context<Backplane>| script(a, &format!("type:{t}"), cx).unwrap();
                // the hub answers every request for a text with what that thread's copy holds
                let texts = |a: &mut Backplane, rx: &mut tokio::sync::mpsc::Receiver<Command>, cx: &mut Context<Backplane>| for q in Asked::take(rx) { if q.op == "load" { let t = format!("{}:{}", q.of("thread"), q.of("path")); a.receive((q.way)(text_of(q.of("path"), &t, "same")), cx); } };

                // typed in A, then thread B with the same path on show: B's copy
                show(a, "ta", "x.rs", cx); texts(a, &mut rx, cx); typed(a, "A ", cx); is("typed in A", on(a, cx), "*x.rs A ta:x.rs");
                show(a, "tb", "x.rs", cx); texts(a, &mut rx, cx); is("B shows A's words", on(a, cx), "x.rs tb:x.rs");
                typed(a, "B ", cx); save(a, false, cx); let q = Asked::take(&mut rx).pop().unwrap(); is("saved in B", format!("{} {}", q.of("thread"), q.of("text")), "tb B tb:x.rs"); let of_b = q;
                // back to A by a press, the page from the window's own cache: before anything comes from the hub
                a.select_id("ta".into(), cx); if a.data["thread"]["viewer"].is_null() { show(a, "ta", "x.rs", cx) } a.select_id("tb".into(), cx); show(a, "tb", "x.rs", cx); a.select_id("ta".into(), cx); is("back in A, from the cache", on(a, cx), "*x.rs A ta:x.rs");
                // B's save is answered while A is on show: it is B's
                a.receive((of_b.way)(json!({"ok": true, "result": {"path": "x.rs", "sha": "b2"}})), cx); is("B's save answered in A", on(a, cx), "*x.rs A ta:x.rs"); Asked::take(&mut rx);
                save(a, false, cx); let q = Asked::take(&mut rx).pop().unwrap(); is("saved in A", format!("{} {} {}", q.of("thread"), q.of("text"), q.of("base")), "ta A ta:x.rs same");
                // typed on, and B is shown before the answer: the words since are there again in A
                typed(a, "more ", cx); show(a, "tb", "x.rs", cx); a.receive((q.way)(json!({"ok": true, "result": {"path": "x.rs", "sha": "a2"}})), cx); texts(a, &mut rx, cx); is("B again", on(a, cx), "x.rs tb:x.rs");
                show(a, "ta", "x.rs", cx); texts(a, &mut rx, cx); is("A again", on(a, cx), "*x.rs more A ta:x.rs");
                save(a, false, cx); let q = Asked::take(&mut rx).pop(); is("on A's new version", q.as_ref().map_or(String::new(), |q| q.of("base").into()), "a2");
                // the last commit's text and Reveal are this thread's too, and a late answer for A's is not taken for B's
                if let Some(q) = q { a.receive((q.way)(json!({"ok": true, "result": {"path": "x.rs", "sha": "a3"}})), cx); }
                set_view(a, View::Diff, cx); reveal(a, "reveal", cx); let qs = Asked::take(&mut rx); is("asked for A", qs.iter().map(|q| format!("{} {} ", q.op, q.of("thread"))).collect(), "head ta reveal ta ");
                show(a, "tb", "x.rs", cx); for q in qs.iter().filter(|q| q.op == "head") { a.receive((q.way)(json!({"ok": true, "result": {"path": "x.rs", "head": "A's commit"}})), cx); } // i18n-ok: test
                is("A's commit in B", format!("{:?}", a.screens.files.doc.as_ref().unwrap().head), "None"); texts(a, &mut rx, cx);
                // a text asked for A comes when B is on show
                show(a, "ta", "z.rs", cx); let late = Asked::take(&mut rx).pop().unwrap(); show(a, "tb", "z.rs", cx); a.receive((late.way)(text_of("z.rs", "ta:z.rs", "same")), cx); is("A's text in B", on(a, cx), "z.rs loading"); texts(a, &mut rx, cx); is("B's text", on(a, cx), "z.rs tb:z.rs");
                // another file of the same thread, and back: the words, the undo and a conflict are there
                show(a, "ta", "y.rs", cx); texts(a, &mut rx, cx); typed(a, "Y ", cx); save(a, false, cx); let q = Asked::take(&mut rx).pop().unwrap(); show(a, "ta", "w.rs", cx); texts(a, &mut rx, cx); is("another file", on(a, cx), "w.rs ta:w.rs");
                a.receive((q.way)(json!({"ok": true, "result": {"path": "y.rs", "conflict": true, "sha": "agent"}})), cx); show(a, "ta", "y.rs", cx); texts(a, &mut rx, cx); is("back on it", on(a, cx), "*y.rs Y ta:y.rs");
                is("its conflict", format!("{:?}", a.screens.files.doc.as_ref().unwrap().conflict), "Some(\"agent\")");
                // a clean one is not kept: it is read anew
                show(a, "ta", "w.rs", cx); is("a clean one", on(a, cx), "w.rs loading"); texts(a, &mut rx, cx);
                // the 32 last are kept (y.rs is the first of them); one more, and the oldest goes, with a word
                for i in 0..31 { show(a, "ta", &format!("n{i}.rs"), cx); texts(a, &mut rx, cx); typed(a, "N ", cx); } show(a, "ta", "w.rs", cx); texts(a, &mut rx, cx); is("32 kept", a.note.clone(), "");
                let ui = &a.screens.files;
                let mut checks = 0;
                let names = close_names(ui, |d| { checks += 1; holds(d, cx) });
                let all: Vec<_> = ui.doc.iter().chain(&ui.kept).filter(|d| holds(d, cx)).map(|d| d.told.clone()).collect();
                assert_eq!(names, all);
                assert_eq!((names.len(), checks), (32, 1));
                typed(a, "W ", cx); show(a, "ta", "v.rs", cx); texts(a, &mut rx, cx); is("the 33rd", a.note.contains("y.rs").to_string(), "true");
                show(a, "ta", "n0.rs", cx); is("the next oldest", on(a, cx), "*n0.rs N ta:n0.rs"); show(a, "ta", "y.rs", cx); is("the oldest", on(a, cx), "y.rs loading");
                assert!(bad.is_empty(), "\n{}", bad.join("\n"));
            }).unwrap();
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
    #[cfg(target_os = "linux")]
    #[test] fn closing_asks_about_unsaved_text_files() {
        let o = crate::screens::size_matrix::child("screens::codeedit::tests::closes_a_window", &crate::tmp::dir("closes-home")).output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        // Discard ends the program, as closing does with nothing to ask about
        assert!(o.status.success() && said.contains("ALL ASKED") && !said.contains("STILL HERE"), "{said}"); // i18n-ok: test
    }
    /// The window is closed as the person closes it, and the question is answered by the test in place of a person; the hub's answers come through the window's own way in.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "opens a window: closing_asks_about_unsaved_text_files runs it in a home of its own"]
    fn closes_a_window() {
        use std::{cell::Cell, time::Duration};
        struct Asks(FocusHandle);
        impl Focusable for Asks { fn focus_handle(&self, _: &App) -> FocusHandle { self.0.clone() } }
        impl Render for Asks { fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { div() } }
        impl EventEmitter<PromptResponse> for Asks {}
        gpui::enable_headless_windows();
        gpui::Application::headless().with_assets(crate::art::Assets).run(|cx| {
            // the question on show: its words, and where its answer goes
            type Up = Rc<RefCell<Option<(String, Entity<Asks>)>>>;
            let up: Up = Default::default(); let shown = up.clone();
            cx.set_prompt_builder(move |_, title, detail, _, handle, w, cx| { let v = cx.new(|cx| Asks(cx.focus_handle())); *shown.borrow_mut() = Some((format!("{title}\n{}", detail.unwrap_or("")), v.clone())); handle.with_view(v, w, cx) });
            let token = std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join("token");
            let window = cx.open_window(Default::default(), |w, cx| cx.new(|cx| crate::screens::text_bounds::test_app(w, cx, token))).unwrap();
            let (tx, mut rx) = tokio::sync::mpsc::channel(256);
            window.update(cx, |a, _, _| { a.tx = tx; a.status = "Connected".into(); }).unwrap(); // i18n-ok: protocol status
            // the hub's picture: this thread, with this file on show, and the person's words at its top
            fn show(a: &mut Backplane, rx: &mut tokio::sync::mpsc::Receiver<Command>, thread: &str, rel: &str, words: &str, cx: &mut Context<Backplane>) {
                a.data["thread"] = json!({"id": format!("h|{thread}"), "title": format!("Thread {thread}"), "viewer": {"open": "text", "file": {"name": last(rel), "rel": rel}}}); a.selected = thread.into(); crate::screens::filesui::sync(a, cx);
                for q in Asked::take(rx) { if q.op == "load" { a.receive((q.way)(text_of(q.of("path"), "text", "s0")), cx); } }
                if !words.is_empty() { script(a, &format!("type:{words}"), cx).unwrap(); }
            }
            cx.spawn(async move |cx| {
                let nap = |cx: &AsyncApp| cx.background_executor().timer(Duration::from_millis(50));
                // the words of the question that is up
                async fn asked(up: &Up, cx: &AsyncApp) -> String { for _ in 0..400 { if let Some(q) = up.borrow().as_ref() { return q.0.clone() } cx.background_executor().timer(Duration::from_millis(50)).await; } panic!("nothing was asked") } // i18n-ok: test
                let answer = |choice: usize, cx: &mut AsyncApp| { let v = up.borrow_mut().take().unwrap().1; cx.update(|cx| v.update(cx, |_, cx| cx.emit(PromptResponse(choice)))).unwrap(); };
                let left = Rc::new(Cell::new(false));
                // nothing unsaved: nothing asked
                window.update(cx, |a, _, cx| { show(a, &mut rx, "ta", "src/x.rs", "", cx); assert!(crate::closing::free(cx, |_| {})); }).unwrap();
                // one on show and one of another thread, kept: both are named; Cancel stays
                window.update(cx, |a, _, cx| { show(a, &mut rx, "ta", "src/x.rs", "A ", cx); show(a, &mut rx, "tb", "src/x.rs", "B ", cx); }).unwrap(); window.update(cx, |a, _, cx| a.close_window(cx)).unwrap();
                let q = asked(&up, cx).await; assert!(q.contains("Thread ta/src/x.rs") && q.contains("Thread tb/src/x.rs"), "{q}"); // i18n-ok: test
                answer(2, cx); nap(cx).await; nap(cx).await; assert!(up.borrow().is_none() && !crate::closing::asking(), "asked again after Cancel"); // i18n-ok: test
                // Save all: one is written, the other was changed on disk: the window stays, says so, and shows that file
                window.update(cx, |a, _, cx| { assert!(!crate::closing::free(cx, |_| {})); let _ = a; }).unwrap(); asked(&up, cx).await; answer(0, cx);
                let mut saves = vec![]; for _ in 0..100 { nap(cx).await; saves.extend(Asked::take(&mut rx).into_iter().filter(|q| q.op == "save")); if saves.len() == 2 { break } }
                assert_eq!(saves.iter().map(|q| format!("{} {}", q.of("thread"), q.of("text"))).collect::<Vec<_>>(), ["tb B text", "ta A text"]);
                for q in saves { let a_changed = q.of("thread") == "ta"; let r = if a_changed { json!({"ok": true, "result": {"conflict": true, "sha": "agent"}}) } else { json!({"ok": true, "result": {"sha": "s1"}}) }; window.update(cx, |a, _, cx| a.receive((q.way)(r), cx)).unwrap(); }
                let q = asked(&up, cx).await; assert!(q.starts_with("Not everything was saved") && q.contains("The file changed on disk") && q.contains("Thread ta/src/x.rs") && !q.contains("Thread tb/"), "{q}"); // i18n-ok: test
                window.update(cx, |a, _, _| assert_eq!(a.selected, "ta", "the file that was not saved is not on show")).unwrap(); answer(2, cx); nap(cx).await; nap(cx).await;
                // (Reload, as the person's answer to that; and typed anew)
                window.update(cx, |a, _, cx| { show(a, &mut rx, "ta", "src/x.rs", "", cx); reload(a, cx); load_as(a, &mut rx, "disk", "agent", cx); assert!(crate::closing::free(cx, |_| {})); script(a, "type:more ", cx).unwrap(); }).unwrap();
                // the line is away: said at once, nothing is sent
                let l = left.clone(); window.update(cx, |a, _, cx| { a.status = "Connecting…".into(); assert!(!crate::closing::free(cx, move |_| l.set(true))); }).unwrap(); asked(&up, cx).await; answer(0, cx); // i18n-ok: protocol status
                let q = asked(&up, cx).await; assert!(q.contains("The hub is not reachable"), "{q}"); assert!(!Asked::take(&mut rx).iter().any(|q| q.op == "save")); // i18n-ok: test
                // back: Save all, and the hub writes it: the way out goes on by itself
                window.update(cx, |a, _, _| a.status = "Connected".into()).unwrap(); answer(0, cx); // i18n-ok: protocol status
                let mut q = None; for _ in 0..100 { nap(cx).await; q = Asked::take(&mut rx).into_iter().find(|q| q.op == "save"); if q.is_some() { break } } let q = q.unwrap(); assert!(!left.get(), "gone before the hub had it"); // i18n-ok: test
                window.update(cx, |a, _, cx| a.receive((q.way)(json!({"ok": true, "result": {"sha": "s2"}})), cx)).unwrap(); for _ in 0..40 { nap(cx).await; if left.get() { break } } assert!(left.get() && up.borrow().is_none(), "saved, and still here"); // i18n-ok: test
                // many: some are named and the rest counted. Discard leaves
                window.update(cx, |a, _, cx| { for i in 0..11 { show(a, &mut rx, "ta", &format!("n{i}.rs"), "N ", cx); } }).unwrap(); window.update(cx, |a, _, cx| a.close_window(cx)).unwrap();
                let q = asked(&up, cx).await; assert_eq!(q.matches("Thread ta/").count(), 8, "{q}"); assert!(q.contains("3 more"), "{q}"); // i18n-ok: test
                eprintln!("ALL ASKED"); answer(1, cx); for _ in 0..40 { nap(cx).await; } // i18n-ok: test
                eprintln!("STILL HERE"); let _ = cx.update(|cx| cx.quit()); // i18n-ok: test
            }).detach();
        });
    }
    #[test] fn file_editor_document_keys_are_exact() {
        let key = |s| doc_key(&Keystroke::parse(s).unwrap());
        assert_eq!(key("secondary-s"), Some(DocKey::Save));
        assert_eq!(key("secondary-f"), Some(DocKey::Find));
        assert_eq!(key("ctrl-h"), Some(DocKey::Replace));
        assert_eq!(key("escape"), Some(DocKey::Escape));
        for s in ["s", "w", "ctrl-shift-s", "ctrl-alt-s", "ctrl-shift-f", "shift-escape"] {
            assert_eq!(key(s), None, "{s}");
        }
    }
    #[test] fn csv_quotes_newlines_and_separators() {
        assert_eq!(parse_csv("a,b\r\n\"x, y\",\"say \"\"hi\"\"\"\n\"two\nlines\",3\n", ',', 100), vec![vec!["a", "b"], vec!["x, y", "say \"hi\""], vec!["two\nlines", "3"]]);
        assert_eq!(sep_of("p.tsv", "a,b"), '\t'); assert_eq!(sep_of("p.csv", "a;b;c"), ';'); assert_eq!(sep_of("p.csv", "a,b"), ',');
        assert_eq!(parse_csv("a\nb\nc\n", ',', 2).len(), 2);
    }
    #[test] fn csv_columns_sort_by_value_in_every_spelling_of_a_number() {
        let asc = |cells: &[&str]| -> Vec<String> {
            let rows: Vec<Vec<String>> = cells.iter().map(|c| vec![c.to_string()]).collect();
            order(&rows, Some((0, false))).into_iter().map(|i| cells[i].to_string()).collect()
        };
        // what SPICE and instruments export
        assert_eq!(asc(&["1.0e-3", "2.0e-6", "0.5", "5.0E-9", "1e+0"]), ["5.0E-9", "2.0e-6", "1.0e-3", "0.5", "1e+0"]);
        assert_eq!(asc(&["-1.0e-3", "-2.0e-6", "-0", "0", "+1.0e-6", "1.0e-3"]), ["-1.0e-3", "-2.0e-6", "-0", "0", "+1.0e-6", "1.0e-3"]);
        assert_eq!(asc(&["2", ".5", "0.1", "5."]), ["0.1", ".5", "2", "5."]);
        // micro is U+00B5 or U+03BC, ohm U+03A9 or U+2126
        assert_eq!(asc(&["1mF", "10\u{3bc}F", "1\u{b5}F", "100nF"]), ["100nF", "1\u{b5}F", "10\u{3bc}F", "1mF"]);
        assert_eq!(asc(&["10 k\u{2126}", "4.7k\u{3a9}", "100 \u{2126}"]), ["100 \u{2126}", "4.7k\u{3a9}", "10 k\u{2126}"]);
        assert_eq!(asc(&["1e308", "-1e308", "0"]), ["-1e308", "0", "1e308"]);
        assert_eq!(natural("-0", "0"), std::cmp::Ordering::Equal);
    }
    #[test] fn a_csv_exponent_needs_its_digits_and_a_value_that_fits_no_number_is_text() {
        assert_eq!(value_of("2.5e-3A"), Some(0.0025));
        assert!((value_of("2.5e-3 mA").unwrap() - 2.5e-6).abs() < 1e-18);
        assert_eq!(value_of(".5e-3"), Some(0.0005));
        assert_eq!(value_of("5.e2"), Some(500.));
        assert_eq!(value_of("5E"), Some(5.));
        assert_eq!(value_of("5eV"), Some(5.));
        assert_eq!(value_of("-0").map(f64::to_bits), Some(0.0_f64.to_bits()));
        assert!((value_of("10\u{3bc}").unwrap() - 10e-6).abs() < 1e-18);
        assert_eq!(value_of("10 k \u{3a9}"), Some(10000.));
        for s in ["1e999", "1e308k", "12E4567", "1e-", "1e+", "1e-V", "1N4148", "e5", ".", "+inf", "-inf", "10 V A", "10 k \u{3a9} A", "10V\u{b5}", "10\u{3c0}"] {
            assert_eq!(value_of(s), None, "{s}");
        }
    }

    #[test]
    fn caret_line_col_snaps_mid_utf8_boundaries_without_panicking() {
        // "aΩ\n🔥b": 'a' (1), 'Ω' (2 bytes: 1..3), '\n' (3), '🔥' (4 bytes: 4..8), 'b' (8)
        let s = "aΩ\n🔥b";
        assert_eq!(caret_line_col(s, 0), (1, 1));
        assert_eq!(caret_line_col(s, 2), (1, 2)); // inside 'Ω' -> snaps down to byte 1
        assert_eq!(caret_line_col(s, 3), (1, 3)); // right after 'Ω'
        assert_eq!(caret_line_col(s, 4), (2, 1)); // start of line 2
        assert_eq!(caret_line_col(s, 6), (2, 1)); // inside '🔥' -> snaps down to byte 4
        assert_eq!(caret_line_col(s, 8), (2, 2)); // right after '🔥'
        assert_eq!(caret_line_col(s, 999), (2, 3)); // clamped past EOF
    }

    #[test]
    fn natural_handles_large_numbers_leading_zeros_and_overflowing_values() {
        // Overflowing decimal string must not yield non-finite f64 in value_of
        let huge = "9".repeat(400);
        assert_eq!(value_of(&huge), None);
        let big_a = format!("R{}1", "9".repeat(50));
        let big_b = format!("R{}2", "9".repeat(50));
        assert!(natural(&big_a, &big_b).is_lt(), ">u128::MAX digit runs must still order accurately");
        assert!(natural("R02", "R10").is_lt());
        assert_eq!(natural("R00", "R0"), std::cmp::Ordering::Equal);
    }

}
