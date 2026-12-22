//! The viewer in a window of its own, for two screens: the board or schematic on one, the thread on the other (Pop out, Dock back).
//!
//! One app state, two windows. The viewer's window draws the very same page the docked pane draws (`Backplane::viewer_part`, a cached part),
//! from the same `Backplane` and the hub's same picture, so a thread switched, a file an agent shows, a click on a design link in the chat, a
//! cross-probe, a theme or text size change reach it in the same frame as the main window. The main window, meanwhile, draws no pane: the
//! thread takes the room, and its top bar says where the viewer went (Show, Dock back).
//!
//! The native panes go with the page. KiCad's and SolidCraft's frames and the Browser's Chromium window are children of the client window they
//! were drawn in: drawn in the other window they move there themselves (their own `rehome` / `move_to` at render), and before the viewer's window
//! closes (Dock back, its own close button, Ctrl+W there) they are moved back into the main window first, since a closing window takes its
//! children with it. The 3D pages' pictures live in the atlas of the window that draws them: they are given back to the window they leave.
//! Closing the main window ends the program (main.rs), its viewer window with it. Where the window was is kept on this device (local.rs).
use crate::{theme, Backplane};
use crate::i18n::trs;
use gpui::{prelude::*, *};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Whether the viewer is in its own window now (the pane's header offers Dock back instead of Pop out).
pub static DETACHED: AtomicBool = AtomicBool::new(false);
/// The main window's native handle (X11 XID, Win32 HWND, macOS window number): where the native panes belong when the viewer is docked.
static MAIN_TOP: AtomicU64 = AtomicU64::new(0);
pub fn main_top() -> Option<u64> { Some(MAIN_TOP.load(Ordering::Relaxed)).filter(|t| *t != 0) }
pub fn is_detached() -> bool { DETACHED.load(Ordering::Relaxed) }
/// The shortcut's keys as drawn in tips (the main window's render keeps it current: it may be rebound).
pub static HINT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// The default size of the viewer's window, and the least it may be restored at.
pub const DEFAULT_W: f32 = 1280.;
pub const DEFAULT_H: f32 = 860.;

#[derive(Default)]
pub struct Detach {
    /// the viewer's window, while it is out
    pub window: Option<AnyWindowHandle>,
    /// the palette was opened from the viewer's window: it is drawn there, and its input has that window's keyboard
    pub palette_here: bool,
    /// the window's title last set (set again only when the thread's changes)
    title: String,
    /// the main window's title last set (main_title), set again only when it changes
    pub main_title: String,
    /// the saved window put back once, at the first picture after start
    pub restored: bool,
    /// the window is being opened (the main window already draws no pane)
    pub opening: bool,
    /// when its place was last written to disk, and whether a write is waiting
    saved_at: Option<std::time::Instant>, save_due: bool,
    /// where it was asked to open, and when: a window manager puts the frame there, while the window reports its inside (X11: the
    /// title bar and border away), so the gap seen in its first moments is taken off again when its place is kept (else it creeps
    /// down and right by a title bar on every start)
    asked: Option<(Point<Pixels>, std::time::Instant)>, frame: Point<Pixels>,
}
impl Detach {
    /// Where the window is, as kept in settings: its frame's place, so it opens there again (`frame` as found in its first moments).
    fn place(&mut self, wb: WindowBounds) -> Vec<f32> {
        let maximized = matches!(wb, WindowBounds::Maximized(_));
        let mut b = wb.get_bounds();
        if let (Some((at, when)), false) = (self.asked, maximized) {
            let d = b.origin - at;
            if when.elapsed().as_secs_f32() < 2. && d.x.abs() <= px(64.) && d.y.abs() <= px(64.) { self.frame = d; }
        }
        if !maximized { b.origin = b.origin - self.frame; }
        kept(b, maximized)
    }
    /// Whether the viewer is out of the main window (its window open, or opening).
    pub fn out(&self) -> bool { self.window.is_some() || self.opening }
}

/// The client window's native handle (X11 XID or Win32 HWND; macOS: the window number). As kicad_pane.rs names it.
pub fn top_of(window: &Window) -> Option<u64> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle as R};
    HasWindowHandle::window_handle(window).ok().map(|h| h.as_raw()).and_then(|h| match h {
        R::Xcb(x) => Some(x.window.get() as u64),
        R::Xlib(x) => Some(x.window as u64),
        R::Win32(w) => Some(w.hwnd.get() as usize as u64),
        #[cfg(target_os = "macos")]
        R::AppKit(a) => crate::viewers::native_child::window_number(a.ns_view.as_ptr()),
        _ => None,
    })
}
/// Said by the main window's render: its native handle.
pub fn note_main(window: &Window) { if let Some(t) = top_of(window) { MAIN_TOP.store(t, Ordering::Relaxed); } }

/// The window manager's close (its title bar's X, Alt+F4) asked of the X11 window `xid`, as the window manager asks it: WM_DELETE_WINDOW.
/// What the e2e uses to close the viewer's window the way a person does (script.rs `{"viewer_window":"wm-close"}`).
#[cfg(target_os = "linux")]
pub fn wm_close(xid: u64) -> bool {
    use x11rb::{connection::Connection, protocol::xproto::*, wrapper::ConnectionExt as _};
    let Ok((c, _)) = x11rb::rust_connection::RustConnection::connect(None) else { return false };
    let atom = |n: &str| c.intern_atom(false, n.as_bytes()).ok().and_then(|r| r.reply().ok()).map(|r| r.atom);
    let (Some(proto), Some(del)) = (atom("WM_PROTOCOLS"), atom("WM_DELETE_WINDOW")) else { return false }; // i18n-ok: X11 atom names
    let ev = ClientMessageEvent::new(32, xid as u32, proto, [del, x11rb::CURRENT_TIME, 0, 0, 0]);
    let ok = c.send_event(false, xid as u32, EventMask::NO_EVENT, ev).is_ok();
    let _ = c.sync();
    ok
}
#[cfg(not(target_os = "linux"))]
pub fn wm_close(_xid: u64) -> bool { false }

/// The window's saved place (x, y, w, h, maximized) as bounds, when it still meets one of the displays; else None (placed afresh).
pub fn saved_bounds(saved: &[f32], displays: &[Bounds<Pixels>]) -> Option<(Bounds<Pixels>, bool)> {
    if saved.len() != 5 || saved.iter().any(|v| !v.is_finite()) || saved[2] < 200. || saved[3] < 150. { return None }
    let b = Bounds { origin: point(px(saved[0]), px(saved[1])), size: size(px(saved[2]), px(saved[3])) };
    // at least a title bar's worth of it on a display that is still there (a monitor unplugged since: placed afresh)
    let seen = displays.iter().any(|d| { let i = d.intersect(&b); i.size.width >= px(120.) && i.size.height >= px(40.) });
    seen.then_some((b, saved[4] > 0.5))
}
/// Where a first pop-out goes: centred on another display than the main window's when there is one (the second screen), else on the main
/// window's, at the default size kept inside the display.
pub fn first_bounds(main: Option<Bounds<Pixels>>, displays: &[Bounds<Pixels>]) -> Bounds<Pixels> {
    let on = |d: &Bounds<Pixels>| main.is_some_and(|m| d.contains(&m.center()));
    let target = displays.iter().find(|d| !on(d)).filter(|_| displays.len() > 1).or_else(|| displays.iter().find(|d| on(d))).or(displays.first()).copied();
    let want = size(px(DEFAULT_W), px(DEFAULT_H));
    match target {
        Some(d) => {
            let s = size(want.width.min(d.size.width * 0.92), want.height.min(d.size.height * 0.92));
            Bounds { origin: point(d.origin.x + (d.size.width - s.width) / 2., d.origin.y + (d.size.height - s.height) / 2.), size: s }
        }
        None => Bounds { origin: point(px(80.), px(80.)), size: want },
    }
}
/// The kept form of a window's place.
pub fn kept(b: Bounds<Pixels>, maximized: bool) -> Vec<f32> {
    vec![f32::from(b.origin.x).round(), f32::from(b.origin.y).round(), f32::from(b.size.width).round(), f32::from(b.size.height).round(), if maximized { 1. } else { 0. }]
}
/// The project and thread the viewer shows ("Amp › Fix the LDO"), as streamer mode shows names; "" with no thread.
pub fn where_for(data: &Value) -> String {
    let thread = crate::string(&data["thread"], "title");
    let project = crate::string(&data["thread"]["project"], "title");
    let what = match (project.is_empty(), thread.is_empty()) { (false, false) => format!("{project} › {thread}"), (true, false) => thread, (false, true) => project, _ => String::new() }; // i18n-ok: names joined, no words
    crate::streamer::shown(&what)
}
/// The viewer window's title: the thread (and its project) it shows.
pub fn title_for(data: &Value) -> String {
    if crate::streamer::is_on() { return crate::i18n::tf("gpui.window.title.none", &[]) }
    let what = where_for(data);
    if what.is_empty() { crate::i18n::tf("gpui.detach.window.title.none", &[]) } else { crate::i18n::tf("gpui.detach.window.title", &[("what", what.into())]) }
}
/// The main window's title (F4): where it is, then the product: a project's page names the project, a thread its project and itself;
/// nothing open yet is the product alone. Replaces the start's placeholder title once the hub's first picture is here.
#[cfg_attr(target_os = "linux", allow(dead_code))] // drawn on macOS and Windows (ui.rs)
pub fn main_title(data: &Value, page: Option<&str>) -> String {
    if crate::streamer::is_on() { return crate::i18n::tf("gpui.window.title.none", &[]) }
    let what = match super::projects::page_title(data, page).filter(|t| !t.is_empty()) { Some(t) => crate::streamer::project_shown(&t), None => where_for(data) };
    if what.is_empty() { crate::i18n::tf("gpui.window.title.none", &[]) } else { crate::i18n::tf("gpui.window.title", &[("what", what.into())]) }
}
/// The tabs the viewer's own window offers (the rail's pages, the tools left out): id, label, icon, key, lit, enabled.
pub fn tabs(viewer: &Value, simulation: bool, lit: Option<&str>) -> Vec<(String, String, String, String, bool, bool)> {
    crate::ui::rail_rows(viewer, simulation).into_iter()
        .filter(|r| r.id != "terminal" && r.group != "tools" && r.under.is_empty() && (r.present || !r.fold || viewer["rail"].is_null()))
        .map(|r| (r.id.to_string(), r.label.to_string(), r.icon.to_string(), r.key.to_string(), lit == Some(r.id), r.state != "disabled"))
        .collect()
}

/// The viewer's window: a thin view whose render is Backplane's (`detached_root`), so both windows draw the same state.
pub struct ViewerWindow { app: WeakEntity<Backplane>, focus: FocusHandle }
impl Render for ViewerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus = self.focus.clone();
        self.app.update(cx, |b, cx| b.detached_root(window, &focus, cx)).unwrap_or_else(|_| Empty.into_any_element())
    }
}

fn button(light: bool, id: &'static str, icon: &'static str, label: String, primary: bool) -> Stateful<Div> {
    let c = |n: &str| theme::color(light, n);
    let (bg, fg, line) = if primary { (c("accent"), c("on-accent"), c("accent")) } else { (c("raise"), c("text"), c("line")) };
    crate::ui::with_rect(div().id(id), move || format!("ui:{id}")).h(crate::scale::tpx(26.)).px_2().flex().flex_shrink_0().whitespace_nowrap().items_center().gap(px(6.))
        .border_1().border_color(line).bg(bg).text_color(fg).text_size(crate::scale::tpx(12.)).cursor_pointer()
        .hover(move |s| if primary { s.opacity(0.9) } else { s.bg(c("panel")) })
        .child(crate::art::icon(icon, 13., fg)).child(label)
}

/// The pane header's Pop out (docked) or Dock back (in its own window): a square button beside Close, as Close is drawn.
pub fn header_button(cx: &mut Context<Backplane>, light: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let out = is_detached();
    // in its own window the viewer has one Dock back, in the window's bar: the pane's header offers none
    if out { return Empty.into_any_element() }
    let (id, icon, tip) = if out { ("viewer-dock", "panel-right", trs("Dock the viewer back into the main window")) } else { ("viewer-popout", "external-link", trs("Pop the viewer out into its own window")) };
    let key = HINT.lock().map(|k| k.clone()).unwrap_or_default();
    crate::ui::with_rect(div().id(id), move || format!("ui:{id}")).size(crate::scale::tpx(super::head::BTN_H)).flex().flex_shrink_0().items_center().justify_center()
        .cursor_pointer().hover(|s| s.bg(c("raise"))).tooltip(crate::keys::tip_raw(&tip, &key, light))
        .child(crate::art::icon(icon, 14., c("dim")))
        .on_click(cx.listener(move |this, _, window, cx| if out { this.viewer_dock(cx) } else { this.viewer_popout(Some(window), cx) }))
        .into_any_element()
}

impl Backplane {
    /// Pop out, or Dock back: the shortcut's and the palette's one action.
    pub(crate) fn viewer_window_toggle(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if self.screens.detach.window.is_some() { self.viewer_dock(cx) } else { self.viewer_popout(window, cx) }
    }

    /// The viewer into a window of its own (`window`: the main window, when the press came from it: its display decides where a first one goes).
    pub(crate) fn viewer_popout(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if self.screens.detach.out() { self.viewer_show_window(cx); return }
        // from the palette or at start: again with the main window at hand (its screen decides where a first window goes, its atlas gives back the 3D pictures)
        let Some(window) = window else {
            let (main, me) = (self.script_window, cx.entity());
            cx.defer(move |cx| { let _ = main.update(cx, |_, w, cx| me.update(cx, |b, cx| b.viewer_popout(Some(w), cx))); });
            return
        };
        let displays: Vec<Bounds<Pixels>> = cx.displays().iter().map(|d| d.bounds()).collect();
        let main = Some(window.bounds());
        let (bounds, maximized) = saved_bounds(&self.local.viewer_window, &displays).unwrap_or_else(|| (first_bounds(main, &displays), false));
        // the 3D pages' pictures are in the main window's atlas: given back to it, drawn again in the new window
        self.solids_leave(window, cx);
        let mut opts = crate::window_options(bounds, title_for(&self.data));
        if maximized { opts.window_bounds = Some(WindowBounds::Maximized(bounds)); }
        opts.display_id = cx.displays().iter().find(|d| d.bounds().contains(&bounds.center())).map(|d| d.id());
        // out from now on: the main window stops drawing the pane, so the page (and a native pane in it) is drawn in one window only
        self.screens.detach.opening = true; DETACHED.store(true, Ordering::Relaxed);
        self.screens.detach.asked = (!maximized).then(|| (bounds.origin, std::time::Instant::now())); self.screens.detach.frame = Point::default();
        self.screens.kicad_full = false; self.screens.kicad_screen = false; self.screens.solidcraft_full = false;
        self.ui_epoch += 1;
        // opened outside this update: the new window draws its first frame at once, from this very state
        let me = cx.entity();
        cx.defer(move |cx| {
            let app = me.downgrade();
            let app2 = app.clone();
            let me2 = me.clone();
            let opened = cx.open_window(opts, move |window, cx| {
                // its own close button (or the window manager's, Alt+F4): docked back, the native panes moved home before the window goes
                window.on_window_should_close(cx, move |window, cx| { if let Some(a) = app2.upgrade() { dock_steps(&a, window, cx); } true });
                cx.new(|cx| {
                    cx.observe(&me2, |_, _, cx| cx.notify()).detach();
                    let focus = cx.focus_handle();
                    window.focus(&focus);
                    ViewerWindow { app, focus }
                })
            });
            me.update(cx, |b, cx| {
                b.screens.detach.opening = false;
                match opened {
                    Ok(h) => {
                        b.screens.detach.window = Some(h.into()); b.screens.detach.title.clear();
                        b.local.viewer_detached = true; b.local.save();
                        eprintln!("GPUI_LOG {}", serde_json::json!({"viewer_window": "out", "bounds": kept(bounds, maximized)}));
                    }
                    Err(e) => { DETACHED.store(false, Ordering::Relaxed); b.note = format!("{} {e}", trs("The viewer's window could not open:")); }
                }
                b.ui_epoch += 1;
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Dock back from anywhere (a press in either window, the shortcut, the palette): done outside this update, with the viewer's window at hand.
    pub(crate) fn viewer_dock(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.screens.detach.window else { return };
        let me = cx.entity();
        cx.defer(move |cx| { let _ = h.update(cx, |_, w, cx| { dock_steps(&me, w, cx); w.remove_window(); }); });
    }

    /// Show the viewer's window (it may be behind another program, or on the other screen).
    pub(crate) fn viewer_show_window(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.screens.detach.window { cx.defer(move |cx| { let _ = h.update(cx, |_, w, _| w.activate_window()); }); }
    }
    /// The e2e's close of the viewer's window through the window system (its X), not through Backplane's own Dock back.
    pub(crate) fn viewer_wm_close(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.screens.detach.window else { return };
        cx.defer(move |cx| { let _ = h.update(cx, |_, w, _| { let ok = top_of(w).is_some_and(wm_close); eprintln!("GPUI_LOG {}", serde_json::json!({"viewer_window": "wm-close", "sent": ok})); }); });
    }
    /// The main window to the front (the chat), from the viewer's window.
    pub(crate) fn show_main_window(&mut self, cx: &mut Context<Self>) {
        let h = self.script_window;
        cx.defer(move |cx| { let _ = h.update(cx, |_, w, _| w.activate_window()); });
    }

    /// The 3D pages' pictures given back to `window`'s atlas (the viewer is leaving it); they are drawn again where it goes.
    pub(crate) fn solids_leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut pages: Vec<_> = self.screens.solids.values().cloned().chain(self.screens.tile_solids().cloned()).collect();
        pages.extend(self.screens.retired_solids.drain(..));
        for p in pages { p.update(cx, |p, _| { p.put_away(); p.release(window); }); }
    }

    /// The saved window put back at start: once, at the first picture, when the viewer was out as the app last closed.
    pub(crate) fn viewer_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.screens.detach.restored || !self.data.is_object() { return }
        self.screens.detach.restored = true;
        if self.local.viewer_detached && self.screens.detach.window.is_none() {
            let me = cx.entity();
            let _ = window;
            cx.defer(move |cx| me.update(cx, |b, cx| b.viewer_popout(None, cx)));
        }
    }

    /// The viewer window's whole content: its bar (where the page comes from, the pages, Show chat, Dock back), the page, and the palette
    /// when it was opened here. Every key of the main window works here (keys::attach): the rail's letters, Ctrl+K, the panels'.
    pub(crate) fn detached_root(&mut self, window: &mut Window, focus: &FocusHandle, cx: &mut Context<Self>) -> AnyElement {
        crate::scale::set(self.local.text_pct);
        let light = self.light();
        let c = |n: &str| theme::color(light, n);
        let title = title_for(&self.data);
        if title != self.screens.detach.title { window.set_window_title(&title); self.screens.detach.title = title; }
        // where it is, kept for the next pop-out and the next start
        let place = self.screens.detach.place(window.window_bounds());
        if !window.is_fullscreen() && place != self.local.viewer_window {
            self.local.viewer_window = place;
            // kept on disk too (a move or resize asks for frames: at most one write a second, and on dock and exit), so a crash keeps it
            if self.screens.detach.saved_at.is_none_or(|t| t.elapsed().as_secs_f32() >= 1.) { self.screens.detach.saved_at = Some(std::time::Instant::now()); self.local.save(); }
            else if !self.screens.detach.save_due { self.screens.detach.save_due = true; cx.spawn(async move |this, cx| { cx.background_executor().timer(std::time::Duration::from_millis(1100)).await; let _ = this.update(cx, |b, _| { b.screens.detach.save_due = false; b.screens.detach.saved_at = Some(std::time::Instant::now()); b.local.save(); }); }).detach(); }
        }
        self.solid_upkeep(window, cx);
        let thread = &self.data["thread"];
        let pane_up = super::viewer::is_open(thread) && !super::projects::page_foreign(&self.data, self.project_page.as_deref(), &self.selected);
        // the pages, lit as the rail lights them
        let can_embed = crate::viewers::kicad_pane::local(self.screens.attacher.target.as_ref().map(|t| t.addr.as_str()), thread);
        let pane_frame = can_embed.then(|| self.kicad_for(thread, cx).map(|p| p.read(cx).tab())).flatten();
        let lit = if pane_up { crate::ui::rail_lit_id(thread, can_embed, pane_frame.as_deref(), self.screens.rail_pending.as_deref()) } else { None };
        let sim = crate::viewers::kicad_pane::rail_simulation(&thread["viewer"], can_embed).is_some();
        let has_thread = thread.is_object();
        let tabs = if has_thread { tabs(&thread["viewer"], sim, lit.as_deref()) } else { vec![] };
        let tab_row = div().id("viewer-window-tabs").flex_1().min_w_0().flex().items_center().gap(px(2.)).overflow_x_scroll()
            .children(tabs.into_iter().map(|(id, label, icon, key, on, enabled)| {
                let col = if on { c("accent") } else if enabled { c("text") } else { c("faint") };
                let tid = id.clone();
                let icon: &'static str = crate::art::icon_name(&icon).unwrap_or("panel-right");
                crate::ui::with_rect(div().id(SharedString::from(format!("vw-tab-{id}"))), move || format!("vw-tab:{tid}"))
                    .h(crate::scale::tpx(28.)).px_2().flex().flex_shrink_0().whitespace_nowrap().items_center().gap(px(5.)).text_size(crate::scale::tpx(12.)).text_color(col)
                    .when(on, |d| d.bg(c("raise")).border_b_2().border_color(c("accent")))
                    .when(enabled && !on, |d| d.cursor_pointer().hover(|s| s.bg(c("raise"))))
                    .when(!key.is_empty(), |d| d.tooltip(crate::keys::tip_raw(&trs(&label), &key.to_uppercase(), light)))
                    .child(crate::art::icon(icon, 14., col)).child(trs(&label))
                    .when(enabled, |d| d.on_click(cx.listener(move |this, _, _, cx| if id == "diff" { this.rail_press("diff", "", cx) } else if id == "simulation" { this.open_simulation(cx) } else { this.rail_press("view-kind", &id, cx) })))
            }));
        let key = crate::keys::hint(&self.local, "viewer-window");
        let place_label = where_for(&self.data);
        let bar = div().h(crate::scale::tpx(40.)).flex_shrink_0().px_2().flex().items_center().gap_2().bg(c("bg")).border_b_1().border_color(c("rule"))
            .child(div().flex_shrink_0().flex().items_center().gap(px(6.)).pr_1().child(crate::art::icon("external-link", 14., c("accent")))
                .child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(trs("Viewer"))))
            // whose viewer it is: the project and the thread, as the OS title says (both follow a thread switched in the main window)
            .children((!place_label.is_empty()).then(|| crate::ui::with_rect(div().id("viewer-window-where"), || "viewer-window-where".to_string()).flex_shrink().min_w(px(60.)).max_w(px(360.)).overflow_hidden().whitespace_nowrap().text_ellipsis()
                .text_size(crate::scale::tpx(12.)).text_color(c("text")).child(place_label.clone())))
            .child(div().w(px(1.)).h(crate::scale::tpx(18.)).bg(c("rule")))
            .child(tab_row)
            .child(button(light, "viewer-window-chat", "message-square", trs("Show chat"), false).tooltip(crate::keys::tip("Bring the main window with the thread to the front", "", light))
                .on_click(cx.listener(|this, _, _, cx| this.show_main_window(cx))))
            .child(button(light, "viewer-window-dock", "panel-right", trs("Dock back"), true).tooltip(crate::keys::tip_raw(&trs("Put the viewer back beside the thread in the main window"), &key, light))
                .on_click(cx.listener(|this, _, _, cx| this.viewer_dock(cx))));
        let body = if pane_up {
            self.screens.parts.el(Backplane::viewer_part, StyleRefinement::default().flex_1().min_h_0(), cx)
        } else {
            let (line, next) = if has_thread { (trs("Nothing is open in the viewer"), trs("Pick a page above, or ask the agent to show a board, a schematic or a file.")) }
                else { (trs("No thread is open"), trs("Open a thread in the main window: its viewer shows here.")) };
            div().flex_1().min_h_0().child(super::panestate::view(light, &super::panestate::PaneState::empty(line, next), None)).into_any_element()
        };
        let palette = if self.screens.detach.palette_here && self.screens.palette.open {
            if self.screens.palette.focus { self.screens.palette.focus = false; if let Some(i) = self.screens.palette.input.clone() { window.focus(&i.focus_handle(cx)); } }
            super::palette::view(cx, light, &self.data, &self.screens.palette, &self.local, &self.selected)
        } else { None };
        let font = crate::keys::tip_font();
        let root = div().id("viewer-window").size_full().relative().flex().flex_col().bg(c("bg")).text_color(c("text")).text_size(crate::scale::tpx(13.)).line_height(crate::scale::tpx(20.))
            .when(!font.is_empty(), |d| d.font_family(font)).track_focus(focus)
            .child(bar).child(body).children(palette)
            .children(super::kcomment::view(self, cx, light, window))
            .children(self.screens.ctx.as_ref().filter(|m|m.probe == "preview").map(|m|super::ctxmenu::render(cx,light,m)));
        // the main window's keys, here too; and three that are this window's own (they come first: a deeper handler is asked first)
        let inner = div().size_full().key_context("ViewerWindow")
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Back),cx.listener(|app,_,_,cx|app.nav_button(NavigationDirection::Back,cx)))
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Forward),cx.listener(|app,_,_,cx|app.nav_button(NavigationDirection::Forward,cx)))
            .on_action(cx.listener(|this, _: &crate::OpenPaletteKey, _, cx| if !this.palette_close(cx) { this.palette_open(cx); this.screens.detach.palette_here = true; }))
            .on_action(cx.listener(|this, _: &crate::keys::CloseWindow, _, cx| this.viewer_dock(cx)))
            .on_action(cx.listener(|this, _: &crate::keys::ToggleViewerWindow, _, cx| this.viewer_dock(cx)))
            .on_action(cx.listener(|this, _: &crate::ClosePopup, _, cx| { if !this.palette_close(cx) { cx.propagate(); } }))
            .child(root);
        crate::keys::attach(div().size_full(), false, false, cx).child(inner).into_any_element()
    }

    /// The main window's top bar while the viewer is out: where it went, Show (to the front) and Dock back.
    pub(crate) fn detached_pill(&mut self, cx: &mut Context<Self>, light: bool) -> Option<AnyElement> {
        self.screens.detach.window?;
        let c = |n: &str| theme::color(light, n);
        let key = crate::keys::hint(&self.local, "viewer-window");
        Some(crate::ui::with_rect(div().id("viewer-out-pill"), || "viewer-out".to_string()).flex_shrink_0().h(crate::scale::tpx(26.)).flex().items_center().border_1().border_color(c("accent")).bg(c("raise")).shadow_md()
            .text_size(crate::scale::tpx(12.))
            .child(button(light, "viewer-out-show", "external-link", trs("Focus viewer"), false).border_0().tooltip(crate::keys::tip("Bring the viewer's window to the front", "", light))
                .on_click(cx.listener(|this, _, _, cx| this.viewer_show_window(cx))))
            .child(div().w(px(1.)).h_full().bg(c("accent")))
            .child(button(light, "viewer-out-dock", "panel-right", trs("Dock back"), false).border_0().tooltip(crate::keys::tip_raw(&trs("Put the viewer back beside the thread in the main window"), &key, light))
                .on_click(cx.listener(|this, _, _, cx| this.viewer_dock(cx))))
            .into_any_element())
    }
}

/// Docking back, with the viewer's window at hand (its close, or a deferred Dock back): the native panes moved into the main window before this
/// one goes, the 3D pictures given back to its atlas, where it was kept, and the main window shown with the pane in it again.
fn dock_steps(app: &Entity<Backplane>, viewer: &mut Window, cx: &mut App) {
    let main = app.read(cx).script_window;
    let home = main_top();
    let (kicad, kicad_own, solid, solid_own, browser) = {
        let b = app.read(cx);
        (b.screens.kicad.clone(), b.screens.kicad_window.is_some(), b.screens.solidcraft.clone(), b.screens.solidcraft_window.is_some(), b.screens.browser.as_ref().map(|(_, p)| p.clone()))
    };
    // KiCad and SolidCraft: their frames into a container in the main window (unless they are in a window of their own: they stay there)
    if let (Some(p), false, Some(h)) = (kicad, kicad_own, home) { p.update(cx, |p, _| p.rehome(h)); }
    if let (Some(p), false, Some(h)) = (solid, solid_own, home) { p.update(cx, |p, cx| { p.rehome(h); cx.notify(); }); }
    let _ = main.update(cx, |_, w, cx| app.update(cx, |b,cx| b.screens.studio.rehome(w,cx)));
    // the Browser's Chromium window: into the main window, whose handle only that window can give
    if let Some(page) = browser { let _ = main.update(cx, |_, w, cx| page.update(cx, |p, cx| p.move_native(w, cx))); }
    app.update(cx, |b, cx| {
        b.solids_leave(viewer, cx);
        if !viewer.is_fullscreen() { b.local.viewer_window = b.screens.detach.place(viewer.window_bounds()); }
        b.screens.detach.window = None; b.screens.detach.palette_here = false; DETACHED.store(false, Ordering::Relaxed);
        b.local.viewer_detached = false; b.local.save();
        eprintln!("GPUI_LOG {}", serde_json::json!({"viewer_window": "docked", "bounds": b.local.viewer_window}));
        b.ui_epoch += 1;
        cx.notify();
    });
    let _ = main.update(cx, |_, w, _| w.activate_window());
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use serde_json::json;
    fn b(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> { Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) } }

    #[test] fn a_first_window_goes_to_the_other_screen() {
        let left = b(0., 0., 1920., 1080.); let right = b(1920., 0., 2560., 1440.);
        let got = first_bounds(Some(b(100., 100., 1400., 900.)), &[left, right]);
        assert!(right.contains(&got.center()), "{got:?}");
        assert_eq!(got.size, size(px(DEFAULT_W), px(DEFAULT_H)));
        // the main window on the right screen: the left one
        let got = first_bounds(Some(b(2000., 100., 1400., 900.)), &[left, right]);
        assert!(left.contains(&got.center()));
        // one screen: centred on it, kept inside a small one
        let small = b(0., 0., 1280., 720.);
        let got = first_bounds(Some(b(0., 0., 800., 600.)), &[small]);
        assert!(got.size.width <= px(1280. * 0.92) && got.size.height <= px(720. * 0.92) && small.contains(&got.center()));
        assert_eq!(first_bounds(None, &[]).size, size(px(DEFAULT_W), px(DEFAULT_H)));
    }

    #[test] fn a_saved_place_is_used_only_while_its_screen_is_there() {
        let screens = [b(0., 0., 1920., 1080.), b(1920., 0., 1920., 1080.)];
        let saved = kept(b(2000., 50., 1200., 800.), false);
        assert_eq!(saved_bounds(&saved, &screens), Some((b(2000., 50., 1200., 800.), false)));
        // the second monitor unplugged: placed afresh
        assert_eq!(saved_bounds(&saved, &screens[..1]), None);
        assert_eq!(saved_bounds(&kept(b(10., 10., 900., 700.), true), &screens).map(|(_, m)| m), Some(true));
        for bad in [vec![], vec![1., 2., 3.], vec![0., 0., 50., 50., 0.], vec![f32::NAN, 0., 900., 700., 0.]] { assert_eq!(saved_bounds(&bad, &screens), None, "{bad:?}"); }
    }

    #[test] fn the_title_names_the_thread_and_its_project() {
        crate::i18n::set_choice("en");
        assert_eq!(title_for(&json!({"thread": {"title": "Fix the LDO", "project": {"title": "Amp"}}})), "Amp › Fix the LDO — Viewer · Backplane");
        assert_eq!(title_for(&json!({})), "Viewer · Backplane");
    }
    #[test] fn the_main_window_is_titled_by_what_it_shows() {
        // F4: never the start's "Backplane GPUI · experimental" once the hub has said where the window is
        crate::i18n::set_choice("en");
        assert_eq!(main_title(&json!({}), None), "Backplane");
        let d = json!({"thread": {"title": "Fix the LDO", "project": {"title": "Amp"}}, "projects": [{"id": "h|p1", "title": "Bench supply"}]});
        assert_eq!(main_title(&d, None), "Amp › Fix the LDO — Backplane");
        assert_eq!(main_title(&d, Some("p1")), "Bench supply — Backplane", "a project's page names that project, not the thread under it");
        assert_eq!(main_title(&d, Some("gone")), "Amp › Fix the LDO — Backplane");
    }

    #[test] fn the_window_tabs_are_the_rails_pages_without_its_tools() {
        let viewer = json!({"rail": [
            {"id": "board", "label": "Board", "icon": "circuit-board", "group": "design", "key": "b", "state": "on", "present": true},
            {"id": "gerbers", "label": "Gerbers", "icon": "layers", "group": "design", "key": "g", "state": "off", "under": "board", "present": true},
            {"id": "schematic", "label": "Schematic", "icon": "cpu", "group": "design", "key": "s", "state": "disabled", "present": false, "fold": true},
            {"id": "files", "label": "Files", "icon": "folder", "group": "work", "key": "f", "state": "off", "present": true},
            {"id": "terminal", "label": "Terminal", "icon": "terminal", "group": "tools", "key": "", "state": "off", "present": true}]});
        let t = tabs(&viewer, false, Some("board"));
        let ids: Vec<&str> = t.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(ids, ["board", "files"]);
        assert!(t[0].4 && !t[1].4 && t[0].5);
        // an older hub (no rail): its fixed pages
        let t = tabs(&json!({}), false, None);
        assert!(t.iter().any(|x| x.0 == "board") && t.iter().all(|x| x.0 != "terminal"));
    }
}
