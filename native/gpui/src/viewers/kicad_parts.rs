//! The schematic and the board in windows of their own, for two screens: each can leave the project's pane and come back by itself.
//!
//! The project's pane (`Screens::kicad`) keeps the project: it attaches KiCad, follows the page and holds every editor that is not out.
//! Each editor that is out has a `KicadPane` with `only` set, in a `PartWindow`. The built-in editor shares its documents between the two,
//! with undo, unsaved changes and what is selected. Of a KiCad in a process of its own, the one frame moves into the other window, and it is
//! the same process as before, so nothing is opened twice.
use super::kicad_pane::{KicadPane, PaneComment, PaneFrameClosed, PaneKey, ShowBy, strip};
use crate::i18n::{tf, trs};
use crate::screens::detach::{kept, saved_bounds, top_of, DEFAULT_H, DEFAULT_W};
use crate::{theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};

/// The editors that can have a window of their own.
pub const PARTS: [&str; 2] = ["SCH", "PCB"]; // i18n-ok: wire frame kinds
pub fn part_kind(kind: &str) -> Option<&'static str> { PARTS.into_iter().find(|p| *p == kind) }
fn named(kind: &str) -> String { trs(if kind == "SCH" { "Schematic" } else { "Board" }) } // i18n-ok: wire frame kind

/// What a pane with one editor asks of the hub: its frame, and that the person is working in it. The project's pane asks the rest.
pub(super) fn part_asks(rpc: &str) -> bool { matches!(rpc, "editor.kicad.show" | "editor.kicad.touched" | "editor.kicad.dialogs" | "editor.kicad.notice.dismiss") }
/// Whether a pane places the frame of this kind: its one editor's, or in the project's pane every one that is not out.
pub(super) fn places(kind: &str, only: Option<&str>, apart: &[&str]) -> bool { only.map_or_else(|| !apart.contains(&kind), |o| o == kind) }
/// Of the frames KiCad has shown, those a pane maps and unmaps.
pub(super) fn mine(shown: &[u64], info: &Value, only: Option<&str>, apart: &[&str]) -> Vec<u64> {
    let kind = |x: u64| info["frames"].as_array().into_iter().flatten().find(|f| f["xid"].as_u64() == Some(x)).and_then(|f| f["kind"].as_str());
    shown.iter().copied().filter(|x| kind(*x).map_or(only.is_none(), |k| places(k, only, apart))).collect()
}

/// The container of the pane that KiCad was last used in, 0 for the project's own.
static LAST: AtomicU64 = AtomicU64::new(0);
/// Whether KiCad's dialogs belong to this pane: to the one it was last used in.
pub(super) fn dialogs_here(container: u64, keys: bool, part: bool) -> bool {
    if keys { LAST.store(if part { container } else { 0 }, Ordering::Relaxed); }
    dialogs_of(container, part)
}
pub(super) fn dialogs_of(container: u64, part: bool) -> bool { LAST.load(Ordering::Relaxed) == if part { container } else { 0 } }
/// This pane's container goes.
pub(super) fn part_gone(container: u64) { let _ = LAST.compare_exchange(container, 0, Ordering::Relaxed, Ordering::Relaxed); }

/// Where an editor's first window goes: a display that shows none of our windows, else one without the main window, else the main one's, a
/// step away from the windows already there.
pub fn first_place(main: Bounds<Pixels>, others: &[Bounds<Pixels>], displays: &[Bounds<Pixels>]) -> Bounds<Pixels> {
    let on = |d: &Bounds<Pixels>, w: &Bounds<Pixels>| d.contains(&w.center());
    let free = displays.iter().find(|d| !on(d, &main) && !others.iter().any(|w| on(d, w)));
    let d = free.or_else(|| displays.iter().find(|d| !on(d, &main))).or_else(|| displays.iter().find(|d| on(d, &main))).or(displays.first()).copied()
        .unwrap_or(Bounds { origin: point(px(0.), px(0.)), size: size(px(DEFAULT_W), px(DEFAULT_H)) });
    let there = others.iter().filter(|w| on(&d, w)).count() as f32;
    let s = size(px(DEFAULT_W).min(d.size.width * 0.92), px(DEFAULT_H).min(d.size.height * 0.92));
    let gap = |room: Pixels| (room / 2. + px(32.) * there).min(room);
    Bounds { origin: point(d.origin.x + gap(d.size.width - s.width), d.origin.y + gap(d.size.height - s.height)), size: s }
}
/// The editor the project's pane goes to when `out` leaves it: the other one, if the project has it and it is not out too.
pub fn stays(out: &str, apart: &[&str], has: impl Fn(&str) -> bool) -> Option<&'static str> { PARTS.into_iter().find(|k| *k != out && !apart.contains(k) && has(k)) }
fn page_of(kind: &str) -> &'static str { if kind == "SCH" { "schematic" } else { "board" } } // i18n-ok: rail page kinds

/// The pane asks the app to show the window of an editor that is out (`false`), or to take the editor back (`true`).
pub struct PanePart(pub &'static str, pub bool);
impl EventEmitter<PanePart> for KicadPane {}

impl KicadPane {
    /// A pane for the one editor `kind` of `main`'s project.
    fn part(main: &Entity<KicadPane>, kind: &'static str, cx: &mut Context<Self>) -> Self {
        let m = main.read(cx);
        let (project, root, id, native, light, hub) = (m.project.clone(), m.root.clone(), m.project_id.clone(), m.is_native(), m.light, m.hub());
        let (bound, rel, remote, info) = (m.bound.clone(), m.remote_rel.clone(), m.remote_info.clone(), m.info.clone());
        let (conflicts, coedit, jobs) = (m.conflicts.clone(), m.coedit.clone(), m.jobs.clone());
        let page = page_of(kind).to_string();
        let mut p = KicadPane::new(cx, project, root, id, page.clone(), page, hub, ShowBy::Deliberate, native);
        p.only = Some(kind);
        (p.light, p.bound, p.remote_rel, p.remote_info, p.conflicts, p.coedit, p.jobs) = (light, bound, rel, remote, conflicts, coedit, jobs);
        p.set_info(info, cx);
        p
    }
    /// Whether this editor can have a window of its own now. KiCad on macOS keeps all its frames over one window.
    pub fn can_part(&self, kind: &str) -> bool {
        if self.only.is_some() || part_kind(kind).is_none() { return false }
        #[cfg(feature = "kicad-blood")]
        if self.is_native() { return self.blood.is_some() }
        !self.is_native() && !cfg!(target_os = "macos") && self.info["mode"] == "fork" && self.info["state"] == "ready" && self.info["holder"].as_u64().is_some_and(|h| h != 0)
    }
    pub fn is_apart(&self, kind: &str) -> bool { self.apart.contains(&kind) }
    /// The project's pane in place of an editor that is out.
    pub(super) fn away_card(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let light = self.light;
        let c = |n: &str| theme::color(light, n);
        let tab = self.tab();
        let kind = part_kind(&tab).unwrap_or(PARTS[0]);
        let words = trs(if kind == "SCH" { "The schematic is in its own window." } else { "The board is in its own window." }); // i18n-ok: wire frame kind
        let button = |id: &'static str, label: String| crate::ui::with_rect(div().id(id), move || format!("kicad:{id}")).px_3().py_1().border_1().border_color(c("line")).bg(c("raise")).text_color(c("text")).cursor_pointer().hover(|s| s.bg(c("panel"))).child(label);
        div().id("kicad-away").absolute().inset_0().flex().flex_col().items_center().justify_center().gap_3().text_color(c("dim")).child(words)
            .child(div().flex().gap_2()
                .child(button("away-show", trs("Show window")).on_click(cx.listener(move |_, _, _, cx| cx.emit(PanePart(kind, false)))))
                .child(button("away-dock", trs("Dock back")).on_click(cx.listener(move |_, _, _, cx| cx.emit(PanePart(kind, true))))))
    }
}

/// An editor's window, and its pane.
pub struct Part { pub kind: &'static str, pub pane: Entity<KicadPane>, pub window: AnyWindowHandle, /** its number in the window system */ pub top: Option<u64> }

/// The window of one editor: the strip and the pane, as in the main window.
pub struct PartWindow { kind: &'static str, comment_open: bool, checks: crate::screens::mgmt_checks::State, pane: Entity<KicadPane>, app: WeakEntity<Backplane> }
impl PartWindow {
    fn dock(&self, cx: &mut Context<Self>) { let kind = self.kind; let _ = self.app.update(cx, |app, cx| app.kicad_part_in(kind, cx)); }
}
impl Render for PartWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let light = self.pane.read(cx).light;
        let c = |n: &str| theme::color(light, n);
        let place = (!window.is_fullscreen()).then(|| { let b = window.window_bounds(); kept(b.get_bounds(), matches!(b, WindowBounds::Maximized(_))) });
        if let Some(place) = place { let kind = self.kind; let _ = self.app.update(cx, |app, _| { app.local.editor_windows.insert(kind.into(), place); }); }
        let root = div().size_full().flex().flex_col().bg(c("bg")).text_color(c("text"));
        if crate::streamer::is_on() { return root.items_center().justify_center().child(crate::i18n::t("gpui.streamer.cover")) }
        let comment = if self.comment_open { self.app.update(cx, |app, cx| crate::screens::kcomment::view(app, cx, light, window)).ok().flatten() } else { None };
        let strip = strip(cx, light, &self.pane, &self.checks, true, false, false, |this: &mut PartWindow, a, _, cx| match a {
            "popin" => this.dock(cx),
            _ => { let _ = this.app.update(cx, |app, cx| app.kicad_strip_act(a, cx)); }
        });
        let font = crate::keys::tip_font();
        root.key_context("EditorWindow").text_size(crate::scale::tpx(13.)).line_height(crate::scale::tpx(20.)).when(!font.is_empty(), |d| d.font_family(font)).relative() // i18n-ok: a key context
            .on_action(cx.listener(|this, _: &crate::keys::ToggleEditorWindow, _, cx| this.dock(cx)))
            .child(strip).child(div().flex_1().min_h_0().child(self.pane.clone())).children(comment)
    }
}

/// The title of an editor's window: which editor, of which project.
pub(crate) fn part_title(kind: &str, project: &str) -> String {
    if crate::streamer::is_on() { return format!("{} — Backplane", named(kind)) } // i18n-ok: product name
    let name = std::path::Path::new(project).file_stem().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    crate::streamer::shown(&format!("{} · {} — Backplane", named(kind), crate::streamer::project_file_shown(&name))) // i18n-ok: names and the product name
}

impl Backplane {
    /// The project's pane and the editors that are out: what the hub says of the project is told to each.
    pub(crate) fn kicad_panes(&self) -> Vec<Entity<KicadPane>> { self.screens.kicad.iter().chain(self.screens.kicad_parts.iter().map(|p| &p.pane)).cloned().collect() }
    /// The pane an editor is in, and its window.
    pub(crate) fn kicad_pane_of(&self, kind: &str) -> Option<(Entity<KicadPane>, AnyWindowHandle)> {
        self.screens.kicad_parts.iter().find(|p| p.kind == kind).map(|p| (p.pane.clone(), p.window))
            .or_else(|| self.screens.kicad.clone().map(|p| (p, self.kicad_home())))
    }
    /// The window that the project's pane is in.
    pub(crate) fn kicad_home(&self) -> AnyWindowHandle { self.screens.kicad_window.or(self.screens.detach.window).unwrap_or(self.script_window) }

    /// The editor on show into a window of its own, or the last one that is out back, when nothing on show can go (the shortcut).
    pub(crate) fn kicad_part_toggle(&mut self, cx: &mut Context<Self>) {
        let on = self.screens.kicad.as_ref().and_then(|p| part_kind(&p.read(cx).tab()));
        match on {
            Some(kind) if !self.screens.kicad_parts.iter().any(|p| p.kind == kind) => self.kicad_part_out(kind, cx),
            Some(kind) => self.kicad_part_in(kind, cx),
            None => if let Some(kind) = self.screens.kicad_parts.last().map(|p| p.kind) { self.kicad_part_in(kind, cx) },
        }
    }
    /// The editor `kind` into a window of its own; its window to the front when it has one.
    pub(crate) fn kicad_part_out(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        if let Some(window) = self.screens.kicad_parts.iter().find(|p| p.kind == kind).map(|p| p.window) {
            return cx.defer(move |cx| { let _ = window.update(cx, |_, w, _| w.activate_window()); })
        }
        let Some(main) = self.screens.kicad.clone() else { return };
        let viewer = &self.data["thread"]["viewer"];
        let has = |k: &str| crate::screens::viewer::page_document(viewer, page_of(k)) != Some(false);
        if !main.read(cx).can_part(kind) || !has(kind) || main.read(cx).is_apart(kind) { return }
        // before the window: from now on the project's pane leaves this editor alone
        let next = stays(kind, &main.read(cx).apart, has);
        let shown = main.read(cx).tab();
        let me = cx.entity();
        cx.defer(move |cx| open_part(me, main, kind, (shown == kind).then_some(next).flatten(), cx));
    }
    /// The editor `kind` back into the project's pane, and its window closed.
    pub(crate) fn kicad_part_in(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        let Some(window) = self.screens.kicad_parts.iter().find(|p| p.kind == kind).map(|p| p.window) else { return };
        let me = cx.entity();
        cx.defer(move |cx| { let _ = window.update(cx, |_, w, cx| { dock_part(&me, kind, w, cx); w.remove_window(); }); });
    }
    /// The project's pane goes (View, another design): the windows of its editors go with it. What is not saved is kept as it is for that pane.
    pub(crate) fn kicad_parts_close(&mut self, cx: &mut Context<Self>) {
        let main = self.screens.kicad.clone();
        let home = self.kicad_home();
        for part in std::mem::take(&mut self.screens.kicad_parts) {
            part.pane.update(cx, |p, _| p.detach());
            if let Some(main) = &main { main.update(cx, |m, _| m.apart.retain(|k| *k != part.kind)); }
            // held until its editor has what the window had
            #[cfg(feature = "kicad-blood")]
            let editor = main.as_ref().and_then(|m| m.read(cx).blood.clone());
            cx.defer(move |cx| {
                #[cfg(feature = "kicad-blood")]
                if let (Some(to), Some(from)) = (editor, part.pane.read(cx).blood.clone()) { super::kicad_blood_embed::take_back(&to, &from, part.kind, home, cx); }
                #[cfg(not(feature = "kicad-blood"))]
                let _ = home;
                let _ = part.window.update(cx, |_, w, _| w.remove_window());
            });
        }
    }
    /// The e2e's close of an editor's window through the window system.
    pub(crate) fn kicad_part_wm_close(&mut self, kind: &str, cx: &mut Context<Self>) {
        let Some(window) = self.screens.kicad_parts.iter().find(|p| p.kind == kind).map(|p| p.window) else { return };
        cx.defer(move |cx| { let _ = window.update(cx, |_, w, _| { let sent = top_of(w).is_some_and(crate::screens::detach::wm_close); eprintln!("GPUI_LOG {}", json!({"kicad_part": "wm-close", "sent": sent})); }); });
    }
    /// The titles again, when what may be shown of names changed.
    pub(crate) fn kicad_part_titles(&self, cx: &mut Context<Self>) {
        for part in &self.screens.kicad_parts {
            let title = part_title(part.kind, &part.pane.read(cx).project);
            let _ = part.window.update(cx, |_, w, _| { w.set_window_title(&title); w.refresh(); });
        }
    }
}

fn open_part(me: Entity<Backplane>, main: Entity<KicadPane>, kind: &'static str, next: Option<&'static str>, cx: &mut App) {
    if main.read(cx).is_apart(kind) || me.read(cx).screens.kicad.as_ref() != Some(&main) { return }
    let mut open: Vec<AnyWindowHandle> = me.read(cx).screens.kicad_parts.iter().map(|p| p.window).collect();
    open.extend(me.read(cx).screens.kicad_window); open.extend(me.read(cx).screens.detach.window);
    let app = me.read(cx).script_window;
    let of = |w: AnyWindowHandle, cx: &mut App| w.update(cx, |_, w, _| w.bounds()).ok();
    let main_at = of(app, cx).unwrap_or_default();
    let others: Vec<_> = open.into_iter().filter_map(|w| of(w, cx)).collect();
    let displays: Vec<_> = cx.displays().iter().map(|d| d.bounds()).collect();
    let saved = me.read(cx).local.editor_windows.get(kind).cloned().unwrap_or_default();
    let (bounds, maximized) = saved_bounds(&saved, &displays).unwrap_or_else(|| (first_place(main_at, &others, &displays), false));
    let mut opts = crate::window_options(bounds, part_title(kind, &main.read(cx).project));
    if maximized { opts.window_bounds = Some(WindowBounds::Maximized(bounds)); }
    opts.display_id = cx.displays().iter().find(|d| d.bounds().contains(&bounds.center())).map(|d| d.id());
    main.update(cx, |m, cx| m.part_leaves(kind, next, cx));
    let checks = me.read(cx).screens.mgmt.checks.clone();
    let mut made: Result<Entity<KicadPane>, String> = Err(String::new());
    let (app, from) = (me.clone(), main.clone());
    let mut top = None;
    let (slot, at) = (&mut made, &mut top);
    let opened = cx.open_window(opts, |window, cx| {
        *at = top_of(window);
        let pane = cx.new(|cx| KicadPane::part(&from, kind, cx));
        *slot = Ok(pane.clone());
        #[cfg(feature = "kicad-blood")]
        if let Some(editor) = from.read(cx).blood.clone() {
            match super::kicad_blood_embed::part(&editor, kind, window, cx) {
                Ok(view) => pane.update(cx, |p, cx| p.show_editor(view, cx)),
                Err(why) => *slot = Err(why),
            }
        }
        let closes = app.downgrade();
        window.on_window_should_close(cx, move |window, cx| { if let Some(app) = closes.upgrade() { dock_part(&app, kind, window, cx); } true });
        cx.new(|cx: &mut Context<PartWindow>| {
            cx.observe(&pane, |_, _, cx| cx.notify()).detach();
            cx.observe(&app, |this, app, cx| {
                let open = app.read(cx).screens.kcomment.is_some();
                if open || this.comment_open { this.comment_open = open; cx.notify(); }
            }).detach();
            PartWindow { kind, comment_open: false, checks, pane, app: app.downgrade() }
        })
    });
    let (window, pane) = match (opened, made) {
        (Ok(window), Ok(pane)) => (window, pane),
        (opened, made) => {
            let why = opened.as_ref().err().map(|e| e.to_string()).or(made.err()).unwrap_or_default();
            if let Ok(window) = opened { let _ = window.update(cx, |_, w, _| w.remove_window()); }
            main.update(cx, |m, cx| m.part_returns(kind, None, cx));
            return me.update(cx, |b, cx| { b.note = format!("{} {why}", trs("The editor's window could not open:")); cx.notify(); }) // i18n-ok: the system's reason after translated words
        }
    };
    eprintln!("GPUI_LOG {}", json!({"kicad_part": kind, "to": "window", "bounds": kept(bounds, maximized)}));
    me.update(cx, |b, cx| {
        b.screens.kicad_parts.push(Part { kind, pane: pane.clone(), window: window.into(), top });
        // its editor closed in KiCad, or its last tab: nothing is left to show in the window
        cx.subscribe(&pane, move |this, _, _: &PaneFrameClosed, cx| this.kicad_part_in(kind, cx)).detach();
        cx.subscribe(&pane, |this, _, e: &PaneComment, cx| { this.kcomment_open_on(Some(e.0), None, cx); }).detach();
        cx.subscribe(&pane, move |this, p, e: &PaneKey, cx| {
            if e.0 == "ctrl-;" || e.0 == ";" { this.kcomment_open_on(Some(kind), None, cx); return }
            if let Some(id) = ["bom", "checks", "life", "fab"].into_iter().find(|id| this.local.key(&format!("mgmt-{id}")) == e.0) { crate::screens::mgmt::toggle(this, id, cx); }
            else { p.update(cx, |p, cx| { p.press.push(e.0.clone()); cx.notify(); }); }
        }).detach();
        b.ui_epoch += 1;
        cx.notify();
    });
}

/// The editor back in the project's pane, with its window still there: a window takes the windows in it along when it goes.
fn dock_part(app: &Entity<Backplane>, kind: &'static str, window: &mut Window, cx: &mut App) {
    let Some(part) = app.update(cx, |b, _| b.screens.kicad_parts.iter().position(|p| p.kind == kind).map(|i| b.screens.kicad_parts.remove(i))) else { return };
    let (main, home) = { let b = app.read(cx); (b.screens.kicad.clone(), b.kicad_home()) };
    let popped = top_of(window).unwrap_or(0);
    part.pane.update(cx, |p, _| p.detach());
    if let Some(main) = main {
        #[cfg(feature = "kicad-blood")]
        if let (Some(to), Some(from)) = (main.read(cx).blood.clone(), part.pane.read(cx).blood.clone()) { super::kicad_blood_embed::take_back(&to, &from, kind, home, cx); }
        main.update(cx, |m, cx| m.part_returns(kind, Some(popped), cx));
    }
    app.update(cx, |b, cx| {
        if !window.is_fullscreen() { let at = window.window_bounds(); b.local.editor_windows.insert(kind.into(), kept(at.get_bounds(), matches!(at, WindowBounds::Maximized(_)))); }
        b.local.save(); b.ui_epoch += 1; cx.notify();
    });
    eprintln!("GPUI_LOG {}", json!({"kicad_part": kind, "to": "pane"}));
    let _ = home.update(cx, |_, w, _| w.activate_window());
}

/// The control on a tab of the strip: the editor into a window of its own, or its window to the front.
pub(super) fn tab_control(kind: &'static str, out: bool, light: bool) -> Stateful<Div> {
    let c = |n: &str| theme::color(light, n);
    let sch = kind == "SCH"; // i18n-ok: wire frame kind
    let tip = match (sch, out) {
        (true, false) => trs("Open the schematic in its own window"), (false, false) => trs("Open the board in its own window"),
        (true, true) => trs("Show the schematic window"), (false, true) => trs("Show the board window"),
    };
    let key = crate::screens::detach::EDITOR_HINT.lock().map(|k| k.clone()).unwrap_or_default();
    crate::ui::with_rect(div().id(SharedString::from(format!("kicad-part-{kind}"))), move || format!("kicad-part:{kind}")).size(crate::scale::tpx(18.)).flex().flex_shrink_0().items_center().justify_center().cursor_pointer()
        .hover(|s| s.bg(c("raise"))).tooltip(crate::keys::tip_raw(&tip, &key, light)).child(crate::art::icon("external-link", 11., c(if out { "accent" } else { "dim" })))
}
/// The palette's actions for the editors, while the project is open in KiCad.
pub(crate) fn palette_rows(parts: &[(&'static str, bool)]) -> Vec<(String, String)> {
    parts.iter().map(|(kind, out)| {
        let editor = named(kind);
        if *out { (tf("gpui.editor.dock", &[("editor", editor.into())]), format!("in:{kind}")) } else { (tf("gpui.editor.popout", &[("editor", editor.into())]), format!("out:{kind}")) }
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    fn at(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> { Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) } }

    #[test]
    fn each_frame_is_placed_by_one_pane() {
        let info = json!({"frames": [{"kind": "PCB", "xid": 1}, {"kind": "SCH", "xid": 2}, {"kind": "PCB_3D", "xid": 3}]});
        let shown = [1, 2, 3, 9];
        assert_eq!(mine(&shown, &info, None, &[]), shown, "one window: all are the pane's, one the hub no longer names too");
        assert_eq!(mine(&shown, &info, None, &["SCH"]), [1, 3, 9]);
        assert_eq!(mine(&shown, &info, Some("SCH"), &[]), [2]);
        assert_eq!(mine(&shown, &info, None, &["SCH", "PCB"]), [3, 9]);
    }
    #[test]
    fn a_part_asks_nothing_for_the_project() {
        for rpc in ["attach", "detach", "leave", "prewarm", "theme", "host", "warm", "chose"] { assert!(!part_asks(&format!("editor.kicad.{rpc}")), "{rpc}"); }
        assert!(part_asks("editor.kicad.show") && part_asks("editor.kicad.touched"));
    }
    #[test]
    fn dialogs_come_up_over_the_window_kicad_was_used_in() {
        assert!(dialogs_here(7, false, false) && !dialogs_here(8, false, true));
        assert!(dialogs_here(8, true, true) && !dialogs_here(7, false, false));
        part_gone(8);
        assert!(dialogs_here(7, false, false), "its window closed: the project's pane again");
    }
    #[test]
    fn a_first_window_goes_to_a_screen_with_none_of_ours() {
        let displays = [at(0., 0., 1920., 1080.), at(1920., 0., 1920., 1080.), at(3840., 0., 1920., 1080.)];
        let main = at(100., 100., 1400., 800.);
        let first = first_place(main, &[], &displays);
        assert!(displays[1].contains(&first.center()));
        let second = first_place(main, &[first], &displays);
        assert!(displays[2].contains(&second.center()));
        // two screens: both beside each other's, not under the main window, and not in the same place
        let second = first_place(main, &[first], &displays[..2]);
        assert!(displays[1].contains(&second.center()) && second.origin != first.origin);
        let only = first_place(main, &[], &displays[..1]);
        assert!(displays[0].contains(&only.center()) && only.size.width <= px(1920.));
        assert!(first_place(main, &[], &[]).size.width > px(200.), "no display known");
    }
    #[test]
    fn the_pane_goes_to_the_other_editor() {
        assert_eq!(stays("SCH", &[], |_| true), Some("PCB"));
        assert_eq!(stays("PCB", &["SCH"], |_| true), None, "both are out");
        assert_eq!(stays("SCH", &[], |k| k == "SCH"), None, "a project with no board");
    }
}
