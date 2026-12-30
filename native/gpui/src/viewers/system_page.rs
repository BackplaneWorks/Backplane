//! The System page: a project's multi-board systems (the hub's kicad/system.rs). The multi-board schematic and its 3D assembly are drawn and
//! edited by the built-in KiCad editor's own views, on the hub's own machine; the list of boards is there everywhere, also without that editor.
use crate::{hub::Command, i18n::{t, tf, trs}, screens::{pane_header::{self, Header, Press, Tool}, panestate::{self, PaneState}}, theme, ui::with_rect, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Show { #[default] Schematic, Assembly, Boards }
impl Show {
    fn id(self) -> &'static str { match self { Show::Schematic => "schematic", Show::Assembly => "assembly", Show::Boards => "boards" } }
    fn label(self) -> String { t(match self { Show::Schematic => "gpui.c.system.schematic", Show::Assembly => "gpui.c.system.assembly", Show::Boards => "gpui.c.system.boards" }) }
}

/// What each thread's page shows: the system (its file) and the side of it. Only as long as this window lives.
#[derive(Default)]
struct Picks(HashMap<String, (String, Show)>);
impl Global for Picks {}

fn st<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or_default() }
fn list(v: &Value) -> &[Value] { v.as_array().map(Vec::as_slice).unwrap_or_default() }
/// A system by its own file: the schematic, or the assembly of one that has no schematic.
fn key(s: &Value) -> &str { if st(s, "sch").is_empty() { st(s, "asm") } else { st(s, "sch") } }

/// What the chooser calls a system: its file, as systems often share a title. With its folder where two files have one name.
fn name(all: &[Value], s: &Value) -> String {
    let stem = |k: &str| { let f = k.rsplit('/').next().unwrap_or(k); f.rsplit_once('.').map_or(f, |x| x.0).to_string() };
    let own = stem(key(s));
    if all.iter().filter(|o| stem(key(o)) == own).count() > 1 { key(s).to_string() } else { own }
}

/// The sides of a system that there are.
fn sides(s: &Value) -> Vec<Show> {
    let mut v = vec![];
    if !st(s, "sch").is_empty() { v.push(Show::Schematic) }
    if !st(s, "asm").is_empty() { v.push(Show::Assembly) }
    v.push(Show::Boards); v
}
/// The system and side to show: those picked while they are there, else the first system and its first side.
fn shown<'a>(all: &'a [Value], picked: Option<&(String, Show)>) -> Option<(&'a Value, Show)> {
    let s = picked.and_then(|(k, _)| all.iter().find(|s| key(s) == k)).or(all.first())?;
    let have = sides(s);
    let side = picked.filter(|(k, side)| k == key(s) && have.contains(side)).map_or(have[0], |p| p.1);
    Some((s, side))
}
/// Where a file asked for from a view is on this page (a system's own file), by its path.
fn place(all: &[Value], file: &str) -> Option<(String, Show)> {
    if file.is_empty() { return None }
    all.iter().find_map(|s| {
        if st(s, "sch_file") == file { return Some((key(s).to_string(), Show::Schematic)) }
        (st(s, "asm_file") == file).then(|| (key(s).to_string(), Show::Assembly))
    })
}
/// What is wrong with a system, a line each: files that cannot be read, an assembly and boards that are not there.
fn troubles(s: &Value) -> Vec<String> {
    let mut v: Vec<String> = list(&s["unread"]).iter().map(|u| {
        let why = t(match st(u, "why") { "cut" => "gpui.c.system.cut", "other" => "gpui.c.system.other", _ => "gpui.c.system.closed" });
        tf("gpui.c.system.unread", &[("file", st(u, "file").into()), ("why", why.into())])
    }).collect();
    if s["asm_missing"] == true { v.push(tf("gpui.c.system.asm.missing", &[("file", st(s, "asm").into())])) }
    v.extend(list(&s["boards"]).iter().filter(|b| b["missing"] == true).map(|b| {
        if st(b, "path").is_empty() { tf("gpui.c.system.board.unnamed", &[("board", st(b, "title").into())]) }
        else { tf("gpui.c.system.board.missing", &[("board", st(b, "title").into()), ("file", st(b, "path").into())]) }
    }));
    v
}

/// Whether no board is known because a file of the system cannot be read.
fn unknown(s: &Value) -> bool { list(&s["boards"]).is_empty() && !list(&s["unread"]).is_empty() }

/// Whether the file is another than the view last read or wrote. One that cannot be read counts as such.
#[cfg_attr(not(feature = "kicad-blood"), allow(dead_code))]
fn written_elsewhere(known: Option<&[u8]>, now: std::io::Result<Vec<u8>>) -> bool {
    match now { Ok(b) => known != Some(&b[..]), Err(e) => e.kind() != std::io::ErrorKind::NotFound }
}

fn pick(cx: &mut Context<Backplane>, thread: &str, key: String, side: Show) {
    cx.default_global::<Picks>().0.insert(thread.to_string(), (key, side));
    cx.notify();
}

/// A press of the page's header.
#[derive(Clone, Debug, PartialEq)]
pub struct Go { thread: String, key: String, side: Show }
impl Go { pub fn run(&self, cx: &mut Context<Backplane>) { pick(cx, &self.thread, self.key.clone(), self.side) } }

/// `facts`: the page's or the tile's `systems` and `empty`. `local`: this window is on the hub's machine and the thread is of it.
pub fn page(cx: &mut Context<Backplane>, light: bool, thread: &Value, facts: &Value, header: Option<Header>, local: bool) -> AnyElement {
    let bar = |header: Option<Header>, tools: Vec<Tool>| header.map(|h| pane_header::pane_header(light, h.identity, tools, h.controls));
    let whole = |bar: Option<AnyElement>, body: AnyElement| div().size_full().flex().flex_col().children(bar).child(div().flex_1().min_h_0().flex().flex_col().child(body)).into_any_element();
    let id = st(thread, "id").to_string();
    if let Some(authoritative) = authoritative_systems(facts) {
        #[cfg(feature = "kicad-blood")]
        held::sync_suppressed(cx, &id, authoritative);
        #[cfg(not(feature = "kicad-blood"))]
        let _ = authoritative;
    }
    if let Some(why) = facts["empty"].as_str() { return whole(bar(header, vec![]), panestate::view(light, &PaneState::empty(trs(why), trs(st(facts, "emptyNext"))), None)) }
    let all = list(&facts["systems"]);
    if !facts["systems"].is_array() {
        // another machine's folder is not read here
        let state = if id.rsplit('|').next().is_some_and(|i| i.contains('~')) { PaneState::empty(t("gpui.c.system.far"), String::new()) } else { PaneState::loading(trs("Loading…")) };
        return whole(bar(header, vec![]), panestate::view(light, &state, None))
    }
    let Some((s, side)) = shown(all, cx.default_global::<Picks>().0.get(&id)) else { return whole(bar(header, vec![]), div().into_any_element()) };
    let mut tools: Vec<Tool> = vec![];
    for o in sides(s) {
        let mut b = pane_header::button(cx, format!("system-{}", o.id()), o.label(), Press::System(Go { thread: id.clone(), key: key(s).into(), side: o }));
        b.active = o == side;
        tools.push(b);
    }
    // after the sides: what does not fit goes into the menu from the end
    if all.len() > 1 {
        for o in all {
            let mut b = pane_header::button(cx, format!("system-of-{}", key(o)), name(all, o), Press::System(Go { thread: id.clone(), key: key(o).into(), side: Show::default() }));
            b.active = key(o) == key(s);
            tools.push(pane_header::hint(b, format!("{} · {}", st(o, "title"), key(o)), ""));
        }
    }
    let bar = bar(header, tools);
    let file = match side { Show::Schematic => st(s, "sch_file"), Show::Assembly => st(s, "asm_file"), Show::Boards => "" };
    let rel = match side { Show::Schematic => st(s, "sch"), Show::Assembly => st(s, "asm"), Show::Boards => "" };
    let root = root_of_file(file, rel);
    let c = |n: &str| theme::color(light, n);
    let notes = |lines: Vec<String>, tone: &str| (!lines.is_empty()).then(|| with_rect(div().id("system-notes"), || "system:notes".to_string())
        .flex_shrink_0().max_h(px(120.)).overflow_y_scroll().px_2().py_1().bg(c("panel")).border_b_1().border_color(c("rule"))
        .text_size(crate::scale::tpx(11.)).text_color(c(tone)).children(lines.into_iter().map(|l| div().child(l))));
    // a file that cannot be read says nothing about its boards: the reason stands in their place
    let unread = |f: &str| list(&s["unread"]).iter().any(|u| st(u, "file") == f);
    let wrong = if unknown(s) { vec![] } else { troubles(s) };
    if side != Show::Boards && !file.is_empty() && local {
        match editor(cx, &serde_json::json!({"kicad.engine": thread["viewer"]["kicadEngine"]}), &id, root.as_deref(), file, side, light) {
            // i18n-ok: GPUI key context for the focused editor and its dialogs
            Editor::Here(view) => return whole(bar, div().size_full().flex().flex_col().children(notes(wrong, "warn"))
                .child(with_rect(div().id("system-editor"), || "system:editor".to_string()).key_context("BloodEditor").flex_1().min_h_0().child(view)).into_any_element()),
            Editor::Not(why) => return whole(bar, div().size_full().flex().flex_col().children(notes(if unread(st(s, if side == Show::Assembly { "asm" } else { "sch" })) { vec![] } else { vec![why] }, "warn")).children(notes(wrong, "warn")).child(boards(cx, light, s)).into_any_element()),
        }
    }
    // the list alone: why, when a drawing was asked for
    let why = match side {
        Show::Boards => vec![],
        _ if !local => vec![t("gpui.c.system.needs.local")],
        // told above it already when it is missing or cannot be read; the file is outside the folder otherwise
        _ if s["asm_missing"] == true && side == Show::Assembly => vec![],
        _ if unknown(s) || unread(rel) => vec![],
        _ => vec![t("gpui.c.system.outside.file")],
    };
    whole(bar, div().size_full().flex().flex_col().children(notes(why, "dim")).children(notes(wrong, "warn")).child(boards(cx, light, s)).into_any_element())
}

/// The system's boards: a press opens one that is there and in this project's folder (the hub decides: `system-board`).
fn boards(cx: &mut Context<Backplane>, light: bool, s: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let rows = list(&s["boards"]).iter().enumerate().map(|(i, b)| {
        let (missing, outside) = (b["missing"] == true, b["outside"] == true);
        let (state, tone) = if missing { (t("gpui.c.system.missing"), "warn") } else if outside { (t("gpui.c.system.outside"), "dim") } else { (String::new(), "dim") };
        let placed = b["placed"].as_u64().unwrap_or(0);
        let times = (placed > 1).then(|| format!("×{placed}"));
        let full = st(b, "full").to_string();
        with_rect(div().id(("system-board", i)), move || format!("system:board:{i}")).flex().items_center().gap_2().px_3().py_2().border_b_1().border_color(c("line"))
            .child(crate::art::icon("circuit-board", 14., c(if missing { "warn" } else { "dim" })))
            .child(div().flex_1().min_w_0().flex().flex_col()
                .child(div().flex().gap_2().text_color(c("text")).child(st(b, "title").to_string()).children(times.map(|n| div().text_color(c("dim")).child(n))))
                .child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(st(b, "path").to_string())))
            .child(div().flex_shrink_0().text_size(crate::scale::tpx(11.)).text_color(c(tone)).child(state))
            .when(!missing && !outside, |d| d.cursor_pointer().hover(|h| h.bg(c("raise"))).on_click(cx.listener(move |this, _, _, cx| {
                let _ = this.tx.try_send(Command::Action("system-board".into(), full.clone())); cx.notify();
            })))
    }).collect::<Vec<_>>();
    if unknown(s) { return panestate::view(light, &PaneState::empty(troubles(s).join("\n"), String::new()), None) }
    if rows.is_empty() { return panestate::view(light, &PaneState::empty(t("gpui.c.system.no.boards"), String::new()), None) }
    div().id("system-boards").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().children(rows).into_any_element()
}

/// Recover the project root folder from a system file's full path and its project-relative path.
fn root_of_file(file: &str, rel: &str) -> Option<std::path::PathBuf> {
    if file.is_empty() || rel.is_empty() { return None }
    let file = file.replace('\\', "/");
    let rel = rel.replace('\\', "/");
    let prefix = file.strip_suffix(&format!("/{rel}"))?;
    if prefix.is_empty() { return Some(std::path::PathBuf::from("/")) }
    let b = prefix.as_bytes();
    if b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return Some(std::path::PathBuf::from(format!("{prefix}/")));
    }
    Some(std::path::PathBuf::from(prefix))
}

/// Authoritative system list from `facts` when the hub has answered (including `[]` alongside `facts["empty"]`),
/// `None` while loading or waiting on an unreachable folder (`systems: null`).
fn authoritative_systems(facts: &Value) -> Option<&[Value]> {
    facts["systems"].as_array().map(Vec::as_slice)
}

/// Whether `file` is still authorized as an openable `sch_file` or `asm_file` in `all`.
#[cfg_attr(not(feature = "kicad-blood"), allow(dead_code))]
fn hub_allows(all: &[Value], file: &str) -> bool {
    !file.is_empty() && all.iter().any(|s| st(s, "sch_file") == file || st(s, "asm_file") == file)
}

/// A view of the built-in editor, or why there is none.
enum Editor { #[cfg_attr(not(feature = "kicad-blood"), allow(dead_code))] Here(AnyElement), Not(String) }

#[cfg(not(feature = "kicad-blood"))]
fn editor(_: &mut Context<Backplane>, _: &Value, _: &str, _: Option<&std::path::Path>, _: &str, _: Show, _: bool) -> Editor { Editor::Not(t("gpui.c.system.needs.blood")) }
#[cfg(feature = "kicad-blood")]
fn editor(cx: &mut Context<Backplane>, settings: &Value, thread_id: &str, root: Option<&std::path::Path>, file: &str, side: Show, light: bool) -> Editor {
    if !super::kicad_blood_embed::enabled(settings) {
        return Editor::Not(super::kicad_blood_embed::trouble(settings, "x.kicad_pro").unwrap_or_else(|| t("gpui.c.system.needs.blood"))) // i18n-ok: any project's name
    }
    let name = file.rsplit('/').next().unwrap_or(file).to_string();
    match held::view(cx, thread_id, root, file, side, light) {
        Ok(held::Open::Here(v)) => Editor::Here(v),
        Ok(held::Open::Newer) => Editor::Not(tf(if held::waiting(cx, file) { "gpui.c.system.newer.waiting" } else { "gpui.c.system.newer" }, &[("file", name.into())])),
        Ok(held::Open::Outside) => Editor::Not(t("gpui.c.system.outside.file")),
        Err(why) => Editor::Not(tf("gpui.c.system.unread", &[("file", name.into()), ("why", why.into())])),
    }
}

#[cfg(feature = "kicad-blood")]
pub(super) use held::{save_all, unsaved};

#[cfg(feature = "kicad-blood")]
mod held {
    //! The editor's views of system files. One stays, with its changes, when another page is shown; closing Backplane asks about it (closing.rs).
    use super::*;
    use super::super::system_parts::{self, Block};
    use kicad_blood_gpui::{editors::{assembly_view::{AssemblyEvent, AssemblyView}, multiboard_view::{MultiBoardEvent, MultiBoardView}}, theme::{Theme, ThemePreset}};
    use std::{path::{Path, PathBuf}, rc::Rc, time::{Duration, Instant}};

    pub(super) enum Open { Here(AnyElement), Newer, Outside }
    enum View { Schematic(Entity<MultiBoardView>), Assembly(Entity<AssemblyView>) }
    impl View {
        fn is_unsaved(&self, cx: &App) -> bool {
            match self { View::Schematic(v) => v.read(cx).is_unsaved(), View::Assembly(v) => v.read(cx).is_unsaved() }
        }
    }
    struct Held {
        view: View, light: Option<bool>,
        /// Owning thread id and project root, so hub suppression and save checks stay scoped to this view.
        thread: String,
        root: Option<PathBuf>,
        /// True when the file or one of its references became unsafe/outside while unsaved edits existed:
        /// kept out of rendering and Save All refuses to overwrite it, while `unsaved()` preserves user recovery.
        blocked: bool,
        /// The file as this view last read or wrote it: "Save all" at closing must never replace what another program wrote since.
        known: Option<Vec<u8>>,
    }
    #[derive(Default)]
    struct OpenViews(HashMap<PathBuf, Held>);
    impl Global for OpenViews {}
    /// Only reuse a decision for a held view of the same file and root.
    /// Every new open and observer callback reads and checks the current contents.
    #[derive(Default)]
    struct GuardCache(HashMap<PathBuf, (PathBuf, (std::time::SystemTime, u64), Instant, Result<(), Block>)>);
    impl Global for GuardCache {}

    fn inspect(cx: &mut Context<Backplane>, root: Option<&Path>, path: &Path, fresh: bool) -> Result<Option<String>, Block> {
        let root = root.ok_or(Block::Unsafe)?;
        if system_parts::path_unsafe(Some(root), path) { return Err(Block::Unsafe) }
        let meta = std::fs::metadata(path).map_err(|_| Block::Unsafe)?;
        let stamp = (meta.modified().map_err(|_| Block::Unsafe)?, meta.len());
        let now = Instant::now();
        if !fresh {
            if let Some((was_root, was_stamp, checked, result)) = cx.default_global::<GuardCache>().0.get(path) {
                if was_root == root && *was_stamp == stamp && now.duration_since(*checked) < Duration::from_millis(500) {
                    return result.map(|_| None);
                }
            }
        }
        let result = system_parts::inspect(Some(root), path);
        cx.default_global::<GuardCache>().0.insert(path.into(), (root.into(), stamp, now, result.as_ref().map(|_| ()).map_err(|e| *e)));
        result.map(Some)
    }

    /// Evict a clean held view immediately; if it has unsaved edits, mark it blocked so unsaved work is preserved
    /// without rendering or silently overwriting an unsafe file.
    fn evict_or_block(cx: &mut Context<Backplane>, path: &Path) {
        let dirty = cx.try_global::<OpenViews>().and_then(|o| o.0.get(path)).is_some_and(|h| h.view.is_unsaved(cx));
        if dirty {
            if let Some(h) = cx.default_global::<OpenViews>().0.get_mut(path) { h.blocked = true; }
        } else if cx.try_global::<OpenViews>().is_some_and(|o| o.0.contains_key(path)) {
            cx.default_global::<OpenViews>().0.remove(path);
        }
    }

    /// Reconcile held views for `thread_id` against the hub's latest `systems` list: any file the hub no longer
    /// authorizes (`sch_file`/`asm_file` omitted) is evicted if clean or blocked if unsaved.
    pub(super) fn sync_suppressed(cx: &mut Context<Backplane>, thread_id: &str, all: &[Value]) {
        let to_check: Vec<PathBuf> = cx.try_global::<OpenViews>().into_iter().flat_map(|o| &o.0)
            .filter(|(_, h)| h.thread == thread_id)
            .map(|(p, _)| p.clone())
            .collect();
        for path in to_check {
            let file = if cfg!(windows) { path.to_string_lossy().replace('\\', "/") } else { path.to_string_lossy().into_owned() };
            if !hub_allows(all, &file) {
                evict_or_block(cx, &path);
            } else {
                let blocked_root = cx.try_global::<OpenViews>().and_then(|o| o.0.get(&path))
                    .filter(|h| h.blocked)
                    .map(|h| h.root.clone());
                if let Some(root) = blocked_root {
                    if inspect(cx, root.as_deref(), &path, true).is_ok() {
                        if let Some(h) = cx.default_global::<OpenViews>().0.get_mut(&path) { h.blocked = false; }
                    }
                }
            }
        }
    }

    /// A view takes over what another program wrote, on its own clock: the page looks whether it may still show it.
    fn looked<V: 'static>(v: &Entity<V>, root: Option<PathBuf>, path: &Path, cx: &mut Context<Backplane>) {
        let path = path.to_path_buf();
        cx.observe(v, move |_, _, cx| {
            let was = cx.default_global::<GuardCache>().0.get(&path).map(|n| n.3);
            let now = inspect(cx, root.as_deref(), &path, true).map(|_| ());
            if now.is_err() { evict_or_block(cx, &path); }
            if was != Some(now) { cx.notify() }
        }).detach();
    }

    /// The file's view; `Newer` when the file has parts that a save would leave out, `Outside` when the file or any of its
    /// referenced paths is forbidden (UNC/device) or escapes the project folder.
    pub(super) fn view(cx: &mut Context<Backplane>, thread_id: &str, root: Option<&Path>, file: &str, side: Show, light: bool) -> Result<Open, String> {
        let path = PathBuf::from(file);
        let already_open = cx.default_global::<OpenViews>().0.contains_key(&path);
        let kind = if side == Show::Assembly { "kicad_mbasm" } else { "kicad_mbsch" };
        if path.extension().and_then(|e| e.to_str()) != Some(kind) { return Ok(Open::Outside) }
        let text = match inspect(cx, root, &path, !already_open) {
            Ok(text) => text,
            Err(reason) => {
                evict_or_block(cx, &path);
                return Ok(if reason == Block::Newer { Open::Newer } else { Open::Outside });
            }
        };
        if !already_open {
            let Some(text) = text else { return Ok(Open::Outside) };
            let view = if side == Show::Assembly {
                // `AssemblyView::open` can only refuse inside the making of its entity: read first, made after
                let editor = kicad_blood_gpui::editors::multiboard::MbAssemblyEditor::open(path.clone())?;
                // open reads again. Bind the actual model to the verified bytes
                // before AssemblyView can start resolving board poses.
                let mut expected = kicad_blood_gpui::editors::multiboard::read_assembly(&text)?;
                expected.base = path.parent().ok_or_else(|| t("gpui.c.system.outside.file"))?.to_owned();
                if editor.assembly != expected { return Ok(Open::Outside) }
                let v = cx.new(|cx| AssemblyView::of(editor, cx));
                cx.subscribe(&v, |this, _, ev: &AssemblyEvent, cx| if let AssemblyEvent::Open { path, .. } = ev { asked(this, path, cx) }).detach();
                looked(&v, root.map(Path::to_path_buf), &path, cx);
                View::Assembly(v)
            } else {
                let v = MultiBoardView::open(&path, cx)?;
                v.update(cx, |v, _| v.set_unsaved(Rc::new(|cx| { let mut all = kicad_blood_gpui::engine::unsaved_files(); all.extend(changed(cx)); all })));
                cx.subscribe(&v, |this, v, ev: &MultiBoardEvent, cx| match ev {
                    MultiBoardEvent::Open { path, .. } => asked(this, path, cx),
                    MultiBoardEvent::Changed => told(&v, cx),
                    MultiBoardEvent::Probe { .. } => {}
                }).detach();
                looked(&v, root.map(Path::to_path_buf), &path, cx);
                View::Schematic(v)
            };
            cx.default_global::<OpenViews>().0.insert(path.clone(), Held { view, light: None, thread: thread_id.to_owned(), root: root.map(Path::to_path_buf), blocked: false, known: Some(text.into_bytes()) });
        }
        let theme = Theme::from_preset(if light { ThemePreset::BackplaneLight } else { ThemePreset::BackplaneDark });
        let held = cx.default_global::<OpenViews>().0.get_mut(&path).unwrap();
        held.blocked = false;
        let new_theme = held.light.replace(light) != Some(light);
        match &held.view {
            View::Schematic(v) => { let v = v.clone(); if new_theme { v.update(cx, |v, cx| v.set_theme(theme, cx)) } Ok(Open::Here(v.into_any_element())) }
            View::Assembly(v) => { let v = v.clone(); if new_theme { v.update(cx, |v, cx| v.set_theme(theme, cx)) } Ok(Open::Here(v.into_any_element())) }
        }
    }

    /// A schematic view with nothing unsaved holds what the file holds; saved under another name, it is that file's view.
    fn told(v: &Entity<MultiBoardView>, cx: &mut Context<Backplane>) {
        let (path, clean) = { let v = v.read(cx); (v.path().to_path_buf(), !v.is_unsaved()) };
        let open = &mut cx.default_global::<OpenViews>().0;
        let is = |h: &Held| matches!(&h.view, View::Schematic(o) if o == v);
        let Some(was) = open.iter().find(|(_, h)| is(h)).map(|(p, _)| p.clone()) else { return };
        let mut held = open.remove(&was).unwrap();
        if clean { held.known = system_parts::fs_read(&path).ok(); }
        open.insert(path, held);
        cx.notify();
    }

    /// A board, a schematic or the other side of the system, asked for by a double-click in a view.
    fn asked(this: &mut Backplane, path: &Path, cx: &mut Context<Backplane>) {
        let file = if cfg!(windows) { path.to_string_lossy().replace('\\', "/") } else { path.to_string_lossy().into_owned() };
        let thread = &this.data["thread"];
        let id = st(thread, "id").to_string();
        let viewer = &thread["viewer"];
        let tiles = viewer["tiles"].as_object().into_iter().flatten().map(|(_, t)| &t["systems"]);
        let here = std::iter::once(&viewer["systems"]).chain(tiles).find_map(|s| place(list(s), &file));
        match here {
            Some((key, side)) => pick(cx, &id, key, side),
            None => { let _ = this.tx.try_send(Command::Action("system-board".into(), file)); cx.notify(); }
        }
    }

    /// Whether a view that is not shown has changes that are not saved.
    pub(super) fn waiting(cx: &App, file: &str) -> bool { changed(cx).contains(&PathBuf::from(file)) }
    fn changed(cx: &App) -> Vec<PathBuf> {
        cx.try_global::<OpenViews>().into_iter().flat_map(|o| &o.0).filter(|(_, h)| h.view.is_unsaved(cx)).map(|(p, _)| p.clone()).collect()
    }
    /// System files with changes, for the question at closing.
    pub fn unsaved(cx: &App) -> Vec<PathBuf> { let mut v = changed(cx); v.sort(); v }
    /// Saves them. The first that cannot be is the error; the others are still tried. A file another program wrote waits for the person's answer in the view.
    pub fn save_all(cx: &mut App) -> Result<(), String> {
        let mut said = None;
        for path in unsaved(cx) {
            let Some(h) = cx.default_global::<OpenViews>().0.get(&path) else { continue };
            let done = if h.blocked || super::super::system_parts::path_unsafe(h.root.as_deref(), &path) {
                Err(t("gpui.c.system.outside.file"))
            } else {
                match &h.view {
                    View::Assembly(v) => { let v = v.clone(); v.update(cx, |v, cx| v.save(cx)) }
                    View::Schematic(_) if written_elsewhere(h.known.as_deref(), system_parts::fs_read(&path)) => Err(tf("gpui.c.system.ondisk", &[("file", path.file_name().unwrap_or_default().to_string_lossy().into_owned().into())])),
                    View::Schematic(v) => { let v = v.clone(); v.update(cx, |v, cx| v.save(cx)) }
                }
            };
            if let Err(why) = done { said.get_or_insert(why); }
        }
        said.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::{list, name, place, shown, st, troubles, unknown, written_elsewhere, Show}; // not `*`: gpui has a `test` of its own
    use serde_json::{json, Value};
    fn two() -> Value { json!([
        {"title": "Rover", "sch": "r.kicad_mbsch", "asm": "r.kicad_mbasm", "sch_file": "/p/r.kicad_mbsch", "asm_file": "/p/r.kicad_mbasm", "unread": [], "boards": [{"title": "Main", "path": "m/m.kicad_pcb", "missing": true}, {"title": "Blank", "path": "", "missing": true}, {"title": "Ok", "path": "ok.kicad_pcb", "missing": false}]},
        {"title": "stack", "sch": "", "asm": "a.kicad_mbasm", "unread": [{"file": "a.kicad_mbasm", "why": "cut"}], "boards": []}]) }

    #[test] fn the_picked_side_stays_while_it_is_there() {
        let v = two(); let all = list(&v);
        let of = |p: Option<(&str, Show)>| { let p = p.map(|(k, s)| (k.to_string(), s)); let (s, side) = shown(all, p.as_ref()).unwrap(); (st(s, "title").to_string(), side) };
        assert_eq!(of(None), ("Rover".into(), Show::Schematic));
        assert_eq!(of(Some(("r.kicad_mbsch", Show::Assembly))), ("Rover".into(), Show::Assembly));
        assert_eq!(of(Some(("a.kicad_mbasm", Show::Schematic))), ("stack".into(), Show::Assembly), "it has no schematic");
        assert_eq!(of(Some(("gone.kicad_mbsch", Show::Boards))), ("Rover".into(), Show::Schematic));
        assert!(shown(&[], None).is_none());
    }
    #[test] fn systems_of_one_title_are_told_apart() {
        let v = json!([{"title": "Rover", "sch": "a.kicad_mbsch"}, {"title": "Rover", "sch": "b.kicad_mbsch"}, {"title": "Rover", "asm": "old/b.kicad_mbasm"}]);
        assert_eq!(list(&v).iter().map(|s| name(list(&v), s)).collect::<Vec<_>>(), ["a", "b.kicad_mbsch", "old/b.kicad_mbasm"]);
    }
    #[test] fn a_views_own_files_stay_on_the_page() {
        let v = two();
        assert_eq!(place(list(&v), "/p/r.kicad_mbasm"), Some(("r.kicad_mbsch".into(), Show::Assembly)));
        assert_eq!(place(list(&v), "/p/m/m.kicad_pcb"), None);
        assert_eq!(place(list(&v), "/p/a.kicad_mbasm"), None);
        assert_eq!(place(list(&v), ""), None);
    }
    #[test] fn a_file_another_program_wrote_is_not_replaced_at_closing() {
        let gone = |k| Err(std::io::Error::from(k));
        assert!(!written_elsewhere(Some(b"ours"), Ok(b"ours".to_vec())));
        assert!(written_elsewhere(Some(b"ours"), Ok(b"theirs".to_vec())) && written_elsewhere(None, Ok(b"theirs".to_vec())));
        assert!(!written_elsewhere(Some(b"ours"), gone(std::io::ErrorKind::NotFound)), "deleted: saving brings it back and replaces nothing");
        assert!(written_elsewhere(Some(b"ours"), gone(std::io::ErrorKind::PermissionDenied)));
    }
    #[test] fn what_is_missing_is_named_with_its_path() {
        let v = two();
        let a = troubles(&v[0]);
        assert!(a.len() == 2 && a[0].contains("Main") && a[0].contains("m/m.kicad_pcb") && a[1].contains("Blank"), "{a:?}");
        assert!(troubles(&v[1])[0].contains("a.kicad_mbasm")); assert!(unknown(&v[1]) && !unknown(&v[0]) && !unknown(&json!({"boards": [], "unread": []})));
    }
    #[test] fn root_of_file_recovers_project_root() {
        use std::path::PathBuf;
        assert_eq!(super::root_of_file("/p/sub/r.kicad_mbsch", "sub/r.kicad_mbsch"), Some(PathBuf::from("/p")));
        assert_eq!(super::root_of_file("C:/Users/u/p/r.kicad_mbsch", "r.kicad_mbsch"), Some(PathBuf::from("C:/Users/u/p")));
        assert_eq!(super::root_of_file("C:/r.kicad_mbsch", "r.kicad_mbsch"), Some(PathBuf::from("C:/")));
        assert_eq!(super::root_of_file("/r.kicad_mbsch", "r.kicad_mbsch"), Some(PathBuf::from("/")));
        assert_eq!(super::root_of_file("", "r.kicad_mbsch"), None);
        let v = two();
        assert!(super::hub_allows(list(&v), "/p/r.kicad_mbsch"));
        assert!(super::hub_allows(list(&v), "/p/r.kicad_mbasm"));
        assert!(!super::hub_allows(list(&v), "/p/other.kicad_mbsch"));
        assert!(!super::hub_allows(list(&v), ""));
        // Empty-page payload from hub still carries an authoritative empty `systems: []` that revokes previously held views;
        // loading/unreachable payload (`systems: null`) does not.
        let empty_facts = json!({"empty": "No multi-board system in this project", "systems": []});
        let auth = super::authoritative_systems(&empty_facts).expect("empty systems array must reconcile");
        assert!(auth.is_empty() && !super::hub_allows(auth, "/p/r.kicad_mbsch"));
        assert!(super::authoritative_systems(&json!({"empty": "Waiting…", "systems": null})).is_none());
    }
}
