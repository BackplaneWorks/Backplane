//! The studio round its picture: the tool bar over it, the menus of that, what is written on the picture, and the keys. The controls down the
//! right side are inspector.rs. All of it says what it does with an `Act`, and one place (`studio_act`) does it.
use super::{state::*, *};
use crate::{
    scale::tpx,
    screens::kit::{self, Look, one_line},
    ui::with_rect,
};
use gpui::prelude::FluentBuilder;
use std::{cell::Cell, cell::RefCell, collections::HashMap, rc::Rc};

/// What a control here does.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Act {
    Shot(&'static str),
    /// A command of the renderer that no control remembers: fit, cw, ccw.
    Send(&'static str),
    Flag(&'static str),
    Choose(&'static str, usize),
    Ortho(bool),
    View(usize),
    Quality(usize),
    Finish(usize),
    Tint(&'static str),
    PickFocus,
    FocusPart,
    Inspector,
    Tab(usize),
    Fold(&'static str),
    SidePick(Side),
    Part(usize),
    Save,
    Copy,
    Reload,
}
impl Act {
    /// Whether the menu it was chosen in stays: settings are tried one after another, the rest is done once.
    fn stays(&self) -> bool { matches!(self, Act::Flag(_) | Act::Choose(..) | Act::View(_) | Act::Quality(_) | Act::Ortho(_)) }
}

/// The keys while the studio has the keyboard.
pub(crate) fn key_act(key: &str) -> Option<Act> {
    Some(match key {
        "i" => Act::Inspector,
        "o" => Act::Flag("ortho"),
        "f" | "home" => Act::Send("fit"),
        "b" => Act::Flag("flip"),
        "r" => Act::Send("cw"),
        "t" => Act::Flag("turntable"),
        n => Act::Shot(SHOT_ITEMS.iter().chain(&ANGLE_ITEMS).find(|s| s.2 == n)?.0),
    })
}

/// What the app's own names for the studio's actions do here (`studio_action`).
pub(super) fn act_of(action: &str) -> Option<Act> {
    Some(match action {
        "fit" => Act::Send("fit"),
        "ortho" => Act::Flag("ortho"),
        "inspector" => Act::Inspector,
        "export" => Act::Save,
        "copy" => Act::Copy,
        n => Act::Shot(SHOT_ITEMS.iter().chain(&ANGLE_ITEMS).find(|s| s.0 == n)?.0),
    })
}

#[rustfmt::skip]
const SHOT_ITEMS: [(&str, &str, &str); 4] = [("hero", "Hero 3/4", "0"), ("closeup", "Macro Close-Up", "7"), ("corner", "Corner Detail", "8"), ("edge", "Low Grazing Edge", "9")]; // i18n-ok: drawn through trs
/// (named by the catalog's own keys: "Back" alone is the word for going back)
#[rustfmt::skip]
const ANGLE_ITEMS: [(&str, &str, &str); 6] = [("top", "", "1"), ("bottom", "", "2"), ("front", "", "3"), ("back", "", "4"), ("left", "", "5"), ("right", "", "6")];
pub(super) const VIEWS: [&str; 3] = ["Studio Lit", "Copper Only", "Hide Board"]; // i18n-ok: drawn through trs
const VIEW_NAMES: [&str; 3] = ["Lit", "Copper", "No Board"]; // i18n-ok: drawn through trs
const QUALITIES: [(&str, &str); 3] = [("Realtime", "1 spp"), ("Studio Progressive", "32 spp"), ("Ultra Progressive", "96 spp")]; // i18n-ok: drawn through trs
const QUALITY_NAMES: [&str; 3] = ["Realtime", "Studio", "Ultra"]; // i18n-ok: drawn through trs

/// What the window keeps for the controls beside their values.
#[derive(Default)]
pub(crate) struct Stage {
    pub state: StudioState,
    pub(super) keys: Option<(FocusHandle, Subscription)>,
    pub(super) search: Option<Entity<crate::input::TextInput>>,
    pub(super) code: Option<Entity<crate::input::TextInput>>,
    /// Where each slider was drawn, and whether the mouse has hold of one.
    pub(super) sliders: Rc<RefCell<HashMap<&'static str, Bounds<Pixels>>>>,
    pub(super) held: Rc<Cell<bool>>,
    /// Where the button of the open menu is: a press there is the button's.
    opener: Rc<Cell<Option<Bounds<Pixels>>>>,
}

/// How much of the tool bar a pane has room for, from everything (0) to the least.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Room { pub words: bool, pub names: bool, pub tools: bool, pub realtime: bool, pub quality: bool, pub show: bool, pub light: bool }
impl Room {
    fn at(step: usize) -> Room { Room { words: step < 1, names: step < 2, tools: step < 3, realtime: step < 4, quality: step < 5, show: step < 6, light: step < 7 } }
    /// `More` holds what is not in the row.
    fn more(&self) -> bool { !self.tools }
    /// The first step whose row fits `width`. `words` are the labels in the order they stand; every width is an estimate on the wide side.
    pub fn fit(width: f32, scale: f32, words: &Words) -> Room {
        (0..8).map(Room::at).find(|r| r.width(scale, words) <= width).unwrap_or(Room::at(7))
    }
    fn width(&self, s: f32, w: &Words) -> f32 {
        // a button: its edge and padding, its icon, words, arrow, and the space after it
        let key = |icon: bool, word: &str, arrow: bool| { if word.is_empty() && !arrow { return 24. * s + 8. } let n = icon as u8 + !word.is_empty() as u8 + arrow as u8; 18. + 6. + 5. * f32::from(n.saturating_sub(1)) + s * (if icon { 14. } else { 0. } + if arrow { 11. } else { 0. }) + wide(word, s) };
        let name = |t: &'static str, all: &str| if self.names { all.to_string() } else { t.to_string() };
        let mut x = 12. + key(true, "", false) + key(true, &name("", &w.camera), true);
        if self.light { x += key(true, &name("", &w.light), true); }
        if self.show { x += key(true, &name("", &w.show), true); }
        if self.quality { x += key(false, if self.names { &w.quality } else { &w.quality_short }, true); }
        if self.realtime { x += key(true, if self.words { &w.realtime } else { "" }, false); }
        if self.tools { x += key(true, &w.dof, false) + key(false, &w.stop, false) + 3. * key(true, "", false); }
        if self.more() { x += key(true, "", false); }
        x + key(true, if self.words { &w.inspector } else { "" }, false)
    }
}
#[derive(Clone, Debug, Default)]
pub(super) struct Words { pub camera: String, pub light: String, pub show: String, pub quality: String, pub quality_short: String, pub realtime: String, pub dof: String, pub stop: String, pub inspector: String }
/// How wide words at 12 px are at most, whatever the font: a monospaced letter, or a full-width one.
fn wide(t: &str, s: f32) -> f32 { t.chars().map(|c| if (c as u32) < 0x2e80 { 7.3 } else { 12.4 }).sum::<f32>() * s }

fn heading(l: &Look, name: &str) -> Div { div().px(px(11.)).pt(px(5.)).pb(px(2.)).text_size(tpx(11.)).text_color(l.c("faint")).child(one_line(trs(name))) }
fn line(l: &Look) -> Div { div().flex_none().h(px(1.)).my(px(4.)).mx(px(8.)).bg(l.c("line")) }

pub(super) fn press(cx: &mut Context<Backplane>, act: Act) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static + use<> {
    let me = cx.entity().downgrade();
    move |_, _, cx| { let _ = me.update(cx, |app, cx| app.studio_act(act.clone(), cx)); }
}

/// A row of a menu: a mark when it is on, its words, its key.
fn item(cx: &mut Context<Backplane>, l: &Look, id: String, name: String, hint: &str, on: Option<bool>, act: Act) -> AnyElement {
    let over = l.c("accent").opacity(0.32);
    with_rect(div().id(SharedString::from(format!("studio-mi-{id}"))), move || format!("studio:item:{id}")).flex_none().h(l.h(24.)).px(px(10.)).flex().items_center().gap(px(8.)).cursor_pointer().text_color(l.c("text")).hover(move |s| s.bg(over))
        .child(div().flex_none().w(tpx(13.)).children((on == Some(true)).then(|| l.ic("check", 12., "accent"))))
        .child(one_line(name).flex_1())
        .when(!hint.is_empty(), |d| d.child(div().flex_none().text_size(tpx(11.)).text_color(l.c("faint")).child(hint.to_string())))
        .on_click(press(cx, act))
        .into_any_element()
}

fn camera_items(cx: &mut Context<Backplane>, l: &Look, s: &StudioState, shot: &str) -> Vec<AnyElement> {
    let mut v = vec![heading(l, "Projection").into_any_element()]; // i18n-ok: drawn through trs
    for (id, name, ortho) in [("persp", "Perspective", false), ("ortho", "Orthographic", true)] { // i18n-ok: drawn through trs
        v.push(item(cx, l, id.into(), trs(name), if ortho == s.ortho { "" } else { "O" }, Some(s.ortho == ortho), Act::Ortho(ortho)));
    }
    v.push(line(l).into_any_element());
    v.push(heading(l, "Studio Shots").into_any_element()); // i18n-ok: drawn through trs
    for (id, name, key) in SHOT_ITEMS { v.push(item(cx, l, id.into(), trs(name), key, Some(shot == id), Act::Shot(id))); }
    v.push(line(l).into_any_element());
    v.push(heading(l, "Standard Angles").into_any_element()); // i18n-ok: drawn through trs
    for (id, _, key) in ANGLE_ITEMS { v.push(item(cx, l, id.into(), shot_label(id), key, Some(shot == id), Act::Shot(id))); }
    v.push(line(l).into_any_element());
    v.push(item(cx, l, "cw".into(), trs(ROTATE), "R", None, Act::Send("cw")));
    v.push(item(cx, l, "fit".into(), trs(FIT), "F", None, Act::Send("fit")));
    v
}
const ROTATE: &str = "Rotate +90°"; // i18n-ok: drawn through trs
const FIT: &str = "Fit to Board"; // i18n-ok: drawn through trs
const SAVE_PNG: &str = "Export Studio PNG"; // i18n-ok: drawn through trs
const COPY_PNG: &str = "Copy PNG"; // i18n-ok: drawn through trs
const CHROME: &str = "Chrome Reflection Preview"; // i18n-ok: drawn through trs
const RELOAD: &str = "Reload PCB"; // i18n-ok: drawn through trs
const PANEL: &str = "Inspector Panel"; // i18n-ok: drawn through trs
const FLIP: &str = "Flip Board"; // i18n-ok: drawn through trs
const CLICK_FOCUS: &str = "Click to Focus"; // i18n-ok: drawn through trs
const TURNTABLE: &str = "Turntable Orbit"; // i18n-ok: drawn through trs
const PICK: &str = "Pick"; // i18n-ok: drawn through trs
const DOF: &str = "DoF"; // i18n-ok: drawn through trs
const BLOOM: &str = "Bloom"; // i18n-ok: drawn through trs
const PATHTRACING: &str = "Pathtracing"; // i18n-ok: drawn through trs
const QUALITY: &str = "Quality"; // i18n-ok: drawn through trs

fn light_items(cx: &mut Context<Backplane>, l: &Look, s: &StudioState) -> Vec<AnyElement> {
    let mut v = vec![heading(l, "View Mode").into_any_element()]; // i18n-ok: drawn through trs
    for (n, name) in VIEWS.into_iter().enumerate() { v.push(item(cx, l, format!("view-{n}"), trs(name), "", Some(s.view() == n), Act::View(n))); }
    for (title, key, names) in [("Lighting HDRI", "hdri", &HDRIS[..]), ("Backdrop", "bg", &BACKDROPS[..])] { // i18n-ok: drawn through trs
        v.push(line(l).into_any_element());
        v.push(heading(l, title).into_any_element());
        for (n, name) in names.iter().enumerate() { v.push(item(cx, l, format!("{key}-{n}"), trs(name), "", Some(s.choice(key) == n), Act::Choose(key, n))); }
    }
    v.push(line(l).into_any_element());
    v.push(item(cx, l, "chrome".into(), trs(CHROME), "", Some(s.chrome_preview), Act::Flag("chromePreview")));
    v
}
fn show_items(cx: &mut Context<Backplane>, l: &Look, s: &StudioState) -> Vec<AnyElement> {
    let mut v = Vec::new();
    #[rustfmt::skip]
    let groups: [(&str, &[(&'static str, &str)]); 3] = [
        ("Assembly", &[("components", "Components"), ("solder", "Reflowed Solder Fillets")]), // i18n-ok: drawn through trs
        ("Board Layers", &[("mask", "Soldermask"), ("silk", "Silkscreen")]), // i18n-ok: drawn through trs
        ("Studio", &[("mat", "Black Cutting Mat")]), // i18n-ok: drawn through trs
    ];
    for (n, (title, rows)) in groups.into_iter().enumerate() {
        if n > 0 { v.push(line(l).into_any_element()); }
        v.push(heading(l, title).into_any_element());
        for (key, name) in rows { v.push(item(cx, l, key.to_string(), trs(name), "", Some(s.flag(key)), Act::Flag(key))); }
    }
    v
}
fn quality_items(cx: &mut Context<Backplane>, l: &Look, s: &StudioState) -> Vec<AnyElement> {
    let mut v = vec![heading(l, "Viewport Quality").into_any_element()]; // i18n-ok: drawn through trs
    for (n, (name, spp)) in QUALITIES.into_iter().enumerate() { v.push(item(cx, l, format!("quality-{n}"), trs(name), spp, Some(s.quality() == n), Act::Quality(n))); }
    v.push(line(l).into_any_element());
    v.push(heading(l, "Tone Mapping").into_any_element()); // i18n-ok: drawn through trs
    for (n, name) in TONES.into_iter().enumerate() { v.push(item(cx, l, format!("tone-{n}"), trs(name), "", Some(s.tone == n), Act::Choose("tone", n))); }
    v
}
/// What the row has no room for: nothing the bar does is out of reach in a narrow pane.
fn more_items(cx: &mut Context<Backplane>, l: &Look, s: &StudioState, room: Room) -> Vec<AnyElement> {
    let mut v = Vec::new();
    if !room.realtime { v.push(item(cx, l, "realtime".into(), t("sexcrandr.realtime"), "", Some(s.realtime), Act::Flag("realtime"))); }
    v.push(item(cx, l, "dof".into(), t("sexcrandr.dof"), &s.stop(), Some(s.dof), Act::Flag("dof")));
    v.push(item(cx, l, "pick".into(), trs(CLICK_FOCUS), "", Some(s.click_focus), Act::PickFocus));
    v.push(item(cx, l, "bloom".into(), trs(BLOOM), "", Some(s.bloom), Act::Flag("bloom")));
    v.push(line(l).into_any_element());
    v.push(item(cx, l, "save".into(), trs(SAVE_PNG), "", None, Act::Save));
    v.push(item(cx, l, "copy".into(), trs(COPY_PNG), "", None, Act::Copy));
    for more in [(!room.light).then(|| light_items(cx, l, s)), (!room.show).then(|| show_items(cx, l, s)), (!room.quality).then(|| quality_items(cx, l, s))].into_iter().flatten() {
        v.push(line(l).into_any_element());
        v.extend(more);
    }
    v
}
fn main_items(cx: &mut Context<Backplane>, l: &Look, s: &StudioState) -> Vec<AnyElement> {
    vec![
        item(cx, l, "save".into(), trs(SAVE_PNG), "", None, Act::Save),
        item(cx, l, "copy".into(), trs(COPY_PNG), "", None, Act::Copy),
        item(cx, l, "reload".into(), trs(RELOAD), "", None, Act::Reload),
        line(l).into_any_element(),
        item(cx, l, "inspector".into(), trs(PANEL), "I", Some(s.inspector), Act::Inspector),
        item(cx, l, "fit".into(), trs(FIT), "F", None, Act::Send("fit")),
        item(cx, l, "flip".into(), trs(FLIP), "B", Some(s.flip), Act::Flag("flip")),
        item(cx, l, "cw".into(), trs(ROTATE), "R", None, Act::Send("cw")),
        item(cx, l, "turntable".into(), trs(TURNTABLE), "T", Some(s.turntable), Act::Flag("turntable")),
    ]
}

/// An icon of the set, or one of the two it has not: three bars, and the leaves of a lens.
fn glyph(l: &Look, name: &'static str, ink: &str) -> AnyElement {
    let (side, c) = (tpx(14.), l.c(ink));
    match name {
        "bars" => div().flex_none().size(side).flex().flex_col().justify_center().gap(tpx(2.5)).children((0..3).map(|_| div().w_full().h(tpx(1.5)).bg(c))).into_any_element(),
        "iris" => canvas(|_, _, _| {}, move |b, _, w, _| {
            let (o, r) = (b.center(), f32::from(b.size.width) * 0.44);
            let at = |turn: f32, r: f32| { let a = turn * std::f32::consts::TAU; o + point(px(a.cos() * r), px(a.sin() * r)) };
            let mut p = PathBuilder::stroke(px((r * 0.2).max(1.)));
            for n in 0..=24 { let q = at(n as f32 / 24., r); if n == 0 { p.move_to(q) } else { p.line_to(q) } }
            for n in 0..6 { let t = n as f32 / 6.; p.move_to(at(t, r)); p.line_to(at(t + 0.19, r * 0.42)); }
            if let Ok(p) = p.build() { w.paint_path(p, c); }
        }).flex_none().size(side).into_any_element(),
        _ => l.ic(name, 14., ink),
    }
}
/// A thing in the bar: an icon, words, an arrow, whichever it has.
fn face<E: Styled + ParentElement + FluentBuilder>(l: &Look, e: E, icon: &'static str, word: String, arrow: bool, ink: &str) -> E {
    let alone = word.is_empty() && !arrow;
    e.flex_none().h(l.h(24.)).when(alone, |d| d.w(l.h(24.) + px(2.)).justify_center()).when(!alone, |d| d.px(px(8.))).flex().items_center().gap(px(5.)).whitespace_nowrap().text_size(tpx(12.))
        .when(!icon.is_empty(), |d| d.child(glyph(l, icon, ink))).when(!word.is_empty(), |d| d.child(div().child(word))).when(arrow, |d| d.child(l.ic("chevron-down", 11., "dim")))
}

impl Backplane {
    /// The one place a control of the studio does anything.
    pub(crate) fn studio_act(&mut self, act: Act, cx: &mut Context<Self>) {
        let st = &mut self.screens.studio;
        if !act.stays() { st.stage.state.open_menu = None; }
        let s = &mut st.stage.state;
        let say: Vec<String> = match act {
            Act::Shot(n) => s.shot(n).into_iter().collect(),
            Act::Send(what) => vec![what.into()],
            Act::Flag(k) => s.toggle(k).into_iter().collect(),
            Act::Choose(k, n) => s.choose(k, n).into_iter().collect(),
            Act::Ortho(on) => s.set("ortho", on).into_iter().collect(),
            Act::View(n) => s.set_view(n),
            Act::Quality(n) => s.set_quality(n),
            Act::Finish(n) => s.set_finish(n).into_iter().collect(),
            Act::Tint(c) => s.set_tint(c).into_iter().collect(),
            Act::PickFocus => s.pick_focus().into_iter().collect(),
            Act::FocusPart => s.focus_part(),
            Act::Inspector => { s.inspector = !s.inspector; vec![] }
            Act::Tab(n) => { s.inspector_tab = n; vec![] }
            Act::Fold(name) => { if !s.collapsed_sections.remove(name) { s.collapsed_sections.insert(name.into()); } vec![] }
            Act::SidePick(side) => { s.part_side = side; vec![] }
            Act::Part(n) => { s.selected_part = (s.selected_part != Some(n)).then_some(n); vec![] }
            Act::Save | Act::Copy => {
                // (one at a time: a second press while one is made does nothing)
                if let Some(p) = &mut st.child
                    && let Some(asked) = p.stream_png(if act == Act::Copy { stream::COPY } else { stream::SAVE })
                {
                    p.notice = Some((Instant::now(), t(if asked { "mech.rendering" } else { "notify.failed" })));
                }
                vec![]
            }
            Act::Reload => return self.studio_action("refresh", cx),
        };
        self.studio_say(say);
        cx.notify();
    }
    pub(super) fn studio_say(&mut self, lines: impl IntoIterator<Item = String>) {
        let Some(p) = &self.screens.studio.child else { return };
        for l in lines { let _ = p.commands.send(l + "\n"); }
    }
    /// Esc: what is held, open or being picked is let go of, one at a time. False: there was nothing.
    fn studio_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.studio_undo_drag(cx) { return true }
        let s = &mut self.screens.studio.stage.state;
        if s.open_menu.take().is_none() && !std::mem::take(&mut s.click_focus) && !std::mem::take(&mut s.inspector) { return false }
        cx.notify();
        true
    }
    /// The keyboard's place in the studio, made once. Its keys are heard before the app's own single letters, and only while it has them.
    fn studio_keys(&mut self, cx: &mut Context<Self>) -> FocusHandle {
        if let Some((f, _)) = &self.screens.studio.stage.keys { return f.clone() }
        let (focus, me) = (cx.focus_handle(), cx.entity().downgrade());
        let mine = focus.clone();
        let sub = cx.intercept_keystrokes(move |e, w, cx| {
            let m = e.keystroke.modifiers;
            if !mine.is_focused(w) || m.control || m.alt || m.platform || m.function { return }
            let key = e.keystroke.key.clone();
            let done = me.update(cx, |app, cx| {
                let st = &app.screens.studio;
                if st.child.is_none() || st.parked.is_some() { return false }
                if key == "escape" { return app.studio_escape(cx) }
                let act = if m.shift { (key == "r").then_some(Act::Send("ccw")) } else { key_act(&key) };
                let Some(act) = act else { return false };
                app.studio_act(act, cx);
                true
            });
            if done.unwrap_or(false) { cx.stop_propagation(); }
        });
        self.screens.studio.stage.keys = Some((focus.clone(), sub));
        focus
    }

    /// A button of the bar with a menu under it.
    fn studio_menu(&self, cx: &mut Context<Self>, w: &Window, l: &Look, kind: MenuKind, id: &'static str, (icon, word, arrow): (&'static str, String, bool), tip: &str, rows: impl FnOnce(&mut Context<Self>) -> Vec<AnyElement>) -> Div {
        let st = &self.screens.studio.stage;
        let open = st.state.open_menu == Some(kind);
        let ink = if kind == MenuKind::Quality { "accent" } else { "text" };
        let button = kit::open(l.light, face(l, with_rect(div().id(id), move || format!("studio:{id}")), icon, word, arrow, ink), open).cursor_pointer().when(kind == MenuKind::Quality, |d| d.text_color(l.c("accent")))
            .when(!open && !tip.is_empty(), |d| d.tooltip(crate::keys::tip_raw(tip, "", l.light)))
            .on_click(cx.listener(move |app, _, w, cx| {
                let s = &mut app.screens.studio.stage;
                s.state.open_menu = if s.state.open_menu == Some(kind) { None } else { Some(kind) };
                if let Some((f, _)) = &s.keys { f.focus(w); }
                cx.notify();
            }))
            // with one menu open the next opens as the mouse comes to its button
            .on_hover(cx.listener(move |app, over: &bool, _, cx| {
                let s = &mut app.screens.studio.stage.state;
                if *over && s.open_menu.is_some_and(|m| m != kind) { s.open_menu = Some(kind); cx.notify(); }
            }));
        let mut place = div().relative().flex_none().child(button);
        if open {
            let at = st.opener.clone();
            let high = (w.viewport_size().height - tpx(120.)).max(px(120.));
            let list = div().id("studio-menu").min_w(tpx(214.)).max_h(high).overflow_y_scroll().py(px(5.)).px(px(1.)).flex().flex_col().children(rows(cx));
            let card = l.boxed(with_rect(div().id("studio-card"), || "studio:menu".into()).occlude().shadow_lg(), l.c("panel"), l.rim()).map(crate::theme::heads).text_size(tpx(12.)).child(list.relative())
                .on_mouse_down_out(cx.listener(|app, e: &MouseDownEvent, _, cx| {
                    let s = &mut app.screens.studio.stage;
                    if s.opener.get().is_some_and(|b| b.contains(&e.position)) { return }
                    s.state.open_menu = None;
                    cx.notify();
                }));
            place = place.child(canvas(move |b, _, _| at.set(Some(b)), |_, _, _, _| {}).absolute().inset_0())
                .child(div().absolute().left_0().top(l.h(24.) + px(5.)).child(deferred(anchored().snap_to_window_with_margin(px(8.)).child(card)).with_priority(3)));
        }
        place
    }

    fn studio_bar(&self, cx: &mut Context<Self>, w: &Window, l: &Look) -> Div {
        let st = &self.screens.studio;
        let s = &st.stage.state;
        let shot = st.child.as_ref().map(|p| p.view.clone()).unwrap_or_default();
        let quality = trs(QUALITY_NAMES[s.quality()]);
        let words = Words {
            camera: trs(if s.ortho { "Orthographic" } else { "Perspective" }), // i18n-ok: drawn through trs
            light: trs(VIEW_NAMES[s.view()]), show: trs("Show"), quality: format!("{}: {quality}", trs(QUALITY)), quality_short: quality, // i18n-ok: two words of the catalog
            realtime: t("sexcrandr.realtime"), dof: trs(DOF), stop: if s.click_focus { trs(PICK) } else { s.stop() }, inspector: trs("Inspector"),
        };
        let r = Room::fit(st.width, crate::scale::s(), &words);
        let name = |t: &String| if r.names { t.clone() } else { String::new() };
        let mut row = div().flex_none().w_full().h(l.h(34.)).px(px(6.)).flex().items_center().gap(px(5.)).overflow_hidden().bg(l.tools()).border_b_1().border_color(l.c("rule")).map(crate::theme::heads).text_color(l.c("text"));
        row = row.child(self.studio_menu(cx, w, l, MenuKind::Main, "menu-button", ("bars", String::new(), false), &trs(MENU_TIP), |cx| main_items(cx, l, s)));
        row = row.child(self.studio_menu(cx, w, l, MenuKind::Camera, "camera", (if s.ortho { "grid" } else { "box" }, name(&words.camera), true), &trs(CAMERA_TIP), |cx| camera_items(cx, l, s, &shot)));
        if r.light { row = row.child(self.studio_menu(cx, w, l, MenuKind::Light, "light", ("contrast", name(&words.light), true), &trs(LIGHT_TIP), |cx| light_items(cx, l, s))); }
        if r.show { row = row.child(self.studio_menu(cx, w, l, MenuKind::Show, "show", ("eye", name(&words.show), true), &trs(SHOW_TIP), |cx| show_items(cx, l, s))); }
        if r.quality {
            row = row.child(self.studio_menu(cx, w, l, MenuKind::Quality, "quality", ("", if r.names { words.quality.clone() } else { words.quality_short.clone() }, true), "", |cx| {
                let mut v = quality_items(cx, l, s);
                v.push(line(l).into_any_element());
                v.push(item(cx, l, "save".into(), trs(SAVE_PNG), "", None, Act::Save));
                v
            }));
        }
        row = row.child(div().flex_1().min_w_0());
        let toggle = |cx: &mut Context<Self>, id: &'static str, icon: &'static str, word: &String, on: bool, tip: String, act: Act| {
            let (k, plain) = (if on { kit::Key::On } else { kit::Key::Plain }, "text");
            let ink = l.icon(k, plain);
            l.key(face(l, with_rect(div().id(id), move || format!("studio:{id}")), icon, if r.words { word.clone() } else { String::new() }, false, ink), on).cursor_pointer()
                .tooltip(crate::keys::tip_raw(&tip, "", l.light)).on_click(press(cx, act))
        };
        if r.realtime { row = row.child(toggle(cx, "realtime", "zap", &words.realtime, s.realtime, words.realtime.clone(), Act::Flag("realtime"))); }
        if r.tools {
            let part = |cx: &mut Context<Self>, id: &'static str, icon: &'static str, word: String, on: bool, tip: String, act: Act| {
                let k = kit::Key::Segment(on);
                kit::segment(l.light, face(l, with_rect(div().id(id), move || format!("studio:{id}")), icon, word, false, l.icon(k, if on { "text" } else { "dim" })), on).h(l.h(20.))
                    .tooltip(crate::keys::tip_raw(&tip, "", l.light)).on_click(press(cx, act))
            };
            row = row.child(kit::track(l.light).child(part(cx, "dof", "iris", words.dof.clone(), s.dof, t("sexcrandr.dof"), Act::Flag("dof")))
                    .child(part(cx, "pick", "", words.stop.clone(), s.click_focus, trs(PICK_TIP), Act::PickFocus).font(crate::art::mono_font())))
                .child(kit::track(l.light).child(part(cx, "bloom", "sun", String::new(), s.bloom, trs(BLOOM), Act::Flag("bloom")))
                    .child(part(cx, "save", "download", String::new(), false, trs(SAVE_PNG), Act::Save)).child(part(cx, "copy", "copy", String::new(), false, trs(COPY_PNG), Act::Copy)));
        }
        if r.more() { row = row.child(self.studio_menu(cx, w, l, MenuKind::More, "more", ("", "…".into(), false), "", |cx| more_items(cx, l, s, r))); }
        row.child(toggle(cx, "inspector", "sliders", &words.inspector, s.inspector, words.inspector.clone(), Act::Inspector))
    }

    /// What is written on the picture: how it is drawn and on what, the board's size, parts without a model, what was saved. The mouse goes through it.
    fn studio_hud(&self, l: &Look) -> Div {
        let st = &self.screens.studio;
        let s = &st.stage.state;
        let ground = l.c("bg").opacity(0.9);
        let mut lines = vec![(s.progress().map_or_else(|| t("sexcrandr.realtime"), |p| format!("{} {p}", trs(PATHTRACING))), "text")];
        if let Some(m) = &s.meta { lines.push((m.adapter.clone(), "dim")); lines.push((m.board(), "dim")); }
        lines.push((st.standins.clone(), "warn"));
        let (drop, soft) = (hsla(0., 0., 0., 0.88), hsla(0., 0., 0., 0.45));
        let hud_line = |text: String, color: Hsla| {
            div().relative().max_w_full()
                .child(one_line(text.clone()).absolute().top(px(1.)).left(px(0.)).w_full().text_color(drop))
                .child(one_line(text.clone()).absolute().top(px(1.)).left(px(1.)).w_full().text_color(soft))
                .child(one_line(text).relative().text_color(color))
        };
        div().absolute().top(px(10.)).left(px(12.)).max_w(relative(0.94)).flex().flex_col().items_start().gap(px(4.)).font_family("Roboto").text_size(tpx(11.5)).line_height(tpx(15.5)) // i18n-ok: font name
            .child(with_rect(div(), || "studio:hud".into()).max_w_full().flex().flex_col()
                .children(lines.into_iter().filter(|x| !x.0.is_empty()).map(|(t, ink)| hud_line(t, l.c(ink)))))
            .children(st.child.as_ref().and_then(|p| p.notice.as_ref()).map(|(_, said)| div().max_w_full().px(px(7.)).py(px(4.)).bg(ground).border_l_2().border_color(l.c("accent")).text_color(l.c("text")).child(one_line(said.clone()))))
            .when(s.click_focus, |d| d.child(div().max_w_full().px(px(7.)).py(px(4.)).bg(ground).border_l_2().border_color(l.c("accent")).text_color(l.c("text")).child(one_line(trs(PICK_TIP)))))
    }

    /// The whole of it.
    pub(super) fn studio_stage(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let focus = self.studio_keys(cx);
        self.studio_fields(cx);
        let l = Look::of(self.light());
        let bar = self.studio_bar(cx, window, &l);
        let width = self.screens.studio.width;
        let picture = match &self.screens.studio.child { Some(p) => p.surface(self.screens.studio.stage.state.click_focus, cx), None => div().relative().flex_1().min_w_0().h_full() };
        let picture = picture.child(self.studio_hud(&l));
        let me = cx.entity().downgrade();
        let measure = canvas(move |b, _, cx| {
            let w = f32::from(b.size.width);
            if (w - width).abs() > 0.5 { cx.defer(move |cx| { let _ = me.update(cx, |app, cx| { app.screens.studio.width = w; cx.notify(); }); }); }
        }, |_, _, _, _| {}).absolute().left_0().right_0().top_0().h(px(0.));
        let mut body = div().relative().flex_1().min_h_0().w_full().flex().child(picture);
        if self.screens.studio.stage.state.inspector {
            let side = self.studio_inspector(cx, &l);
            let wide = tpx(288.);
            body = body.child(if width >= 640. * crate::scale::s() {
                side.flex_none().w(wide).h_full().border_l_1()
            } else if width >= 440. * crate::scale::s() {
                side.absolute().right_0().top_0().bottom_0().w(wide).border_l_1().shadow_lg()
            } else {
                // too narrow to stand beside anything: a drawer at the foot
                side.absolute().left_0().right_0().bottom_0().h(relative(0.56)).border_t_1().shadow_lg()
            });
        }
        div().relative().size_full().min_w_0().flex().flex_col().text_size(tpx(12.)).text_color(l.c("dim")).track_focus(&focus).child(measure).child(bar).child(body).child(self.studio_grip(cx)).into_any_element()
    }
}
const MENU_TIP: &str = "Viewport Menu"; // i18n-ok: drawn through trs
const CAMERA_TIP: &str = "Projection & Camera Angles"; // i18n-ok: drawn through trs
const LIGHT_TIP: &str = "View Mode, Lighting & Backdrop"; // i18n-ok: drawn through trs
const SHOW_TIP: &str = "Layer Visibility"; // i18n-ok: drawn through trs
const PICK_TIP: &str = "Click the board to focus there"; // i18n-ok: drawn through trs

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art;
    use core::prelude::v1::test; // (not gpui's own)

    #[test]
    fn a_narrow_bar_loses_words_first_and_what_goes_is_in_the_overflow() {
        let words = Words { camera: "Orthographic".into(), light: "Copper".into(), show: "Show".into(), quality: "Quality: Realtime".into(), quality_short: "Realtime".into(), realtime: "Realtime".into(), dof: "DoF".into(), stop: "f/18".into(), inspector: "Inspector".into() };
        for scale in [0.8, 1., 1.25, 1.6] {
            let mut last = 0;
            for width in (200..1600).rev().step_by(7) {
                let r = Room::fit(width as f32, scale, &words);
                let step = (0..8).find(|n| Room::at(*n) == r).unwrap();
                assert!(step >= last, "a narrower pane shows more at {width}");
                assert!(r.width(scale, &words) <= width as f32 || step == 7);
                last = step;
            }
            assert_eq!(Room::fit(1500., scale, &words), Room::at(0));
        }
        assert!(Room::fit(300., 1., &words).more() && !Room::fit(820., 1., &words).more());
    }

    #[test]
    fn keys_and_action_names_say_the_same_as_the_menus() {
        assert_eq!((key_act("7"), key_act("home"), key_act("z")), (Some(Act::Shot("closeup")), Some(Act::Send("fit")), None));
        for (n, (name, _)) in CAMERAS.iter().enumerate() {
            assert_eq!(act_of(name), Some(Act::Shot(name)));
            assert!(super::super::SHOTS.contains(name), "{n}");
        }
        assert_eq!((act_of("copy"), act_of("png"), act_of("open"), act_of("refresh")), (Some(Act::Copy), None, None, None));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_studio_is_worked_with_a_mouse_and_fits_its_pane() {
        let home = crate::tmp::dir("studio-stage");
        let o = crate::screens::size_matrix::child("viewers::studio::panel::tests::stage", &home).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr).lines().filter(|l| !l.starts_with("GPUI_")).collect::<Vec<_>>().join("\n"));
    }

    #[cfg(target_os = "linux")]
    struct Pane { app: Entity<Backplane>, width: f32 }
    #[cfg(target_os = "linux")]
    impl Render for Pane {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let stage = self.app.update(cx, |app, cx| app.studio_stage(w, cx));
            div().size_full().font_family("Roboto").child(with_rect(div(), || "pane".into()).w(px(self.width)).h(px(700.)).flex().flex_col().child(stage))
        }
    }
    /// The commands of a renderer that is not there: its place is held by a process that only waits.
    #[cfg(target_os = "linux")]
    fn renderer(app: &mut Backplane) -> std::sync::mpsc::Receiver<String> {
        let (commands, said) = std::sync::mpsc::channel();
        let child = bp_plat::proc::std_cmd(bp_plat::proc::Kind::Local, "cat").stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        app.screens.studio.child = Some(ChildPane {
            stream: Default::default(), notice: None, status: String::new(), bindings: String::new(), dependencies: Default::default(), child, commands,
            ortho: false, inspector: false, view: "hero".into(), generation: 1, scene: PathBuf::new(), modified: None, embedded: true, started: Instant::now(),
            board: String::new(), drawn: true, says: true, waits: Instant::now(), adopted: None, heard: Default::default(),
            top: 0, container: 0, frame: None, marker: Default::default(), placed: None, root: (0, 0),
        });
        let pane = app.screens.studio.child.as_mut().unwrap();
        assert!(!pane.ready());
        pane.stream.image = picture::decode("raw 4 1 1 0 0 hero", vec![0, 0, 0, 255]);
        assert!(pane.ready(), "a Linux stream draws without an adopted X11 window");
        pane.drawn = false;
        assert!(!pane.ready(), "the old picture cannot stand in for a new board");
        pane.drawn = true;
        said
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "run by the_studio_is_worked_with_a_mouse_and_fits_its_pane in a home of its own"]
    fn stage() {
        gpui::enable_headless_windows();
        art::enable_rects();
        let token = crate::tmp::dir("studio-token").join("unused");
        Application::headless().with_assets(art::Assets).run(move |cx| {
            art::load_fonts(cx);
            crate::keys::bind_all(cx, &Default::default());
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1300.), px(900.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| {
                let app = cx.new(|cx| crate::screens::text_bounds::test_app(w, cx, token));
                cx.new(|_| Pane { app, width: 1200. })
            }).unwrap();
            let any: AnyWindowHandle = window.into();
            let app = window.update(cx, |p, _, _| p.app.clone()).unwrap();
            let said = app.update(cx, |a, _| renderer(a));
            let heard = |said: &std::sync::mpsc::Receiver<String>| said.try_iter().map(|l| l.trim_end().to_string()).filter(|l| !l.starts_with("size ")).collect::<Vec<_>>();
            // drawn until it stands: a width measured is drawn with in the next frame
            let draw = |cx: &mut App| for _ in 0..3 { any.update(cx, |_, w, cx| { w.refresh(); w.draw(cx).clear(); }).unwrap(); art::probes_frame_done(); };
            let rect = |id: &str| { let [x, y, w, h] = *art::ctl_rects().get(id).unwrap_or_else(|| panic!("{id} is not drawn")); let s = any_scale(); Bounds::new(point(px(x / s), px(y / s)), size(px(w / s), px(h / s))) };
            let drawn = |id: &str| art::ctl_rects().contains_key(id);
            let state = |cx: &App| app.read(cx).screens.studio.stage.state.clone();
            let send = |cx: &mut App, e: PlatformInput| { any.update(cx, |_, w, cx| { w.dispatch_event(e, cx); }).unwrap(); };
            let down = |cx: &mut App, at, n| send(cx, PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: at, modifiers: Default::default(), click_count: n, first_mouse: false }));
            let up = |cx: &mut App, at, n| send(cx, PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at, modifiers: Default::default(), click_count: n }));
            let to = |cx: &mut App, at, held: bool| send(cx, PlatformInput::MouseMove(MouseMoveEvent { position: at, pressed_button: held.then_some(MouseButton::Left), modifiers: Default::default() }));
            let click = |cx: &mut App, at: Point<Pixels>| { draw(cx); to(cx, at, false); down(cx, at, 1); draw(cx); up(cx, at, 1); draw(cx); };
            let press = |cx: &mut App, id: &str| { draw(cx); let at = rect(id).center(); click(cx, at) };

            // a menu opens under its button, stays for a setting, goes for a thing done, a press beside it, or its own button
            press(cx, "studio:light");
            assert!(drawn("studio:item:hdri-13") && rect("studio:menu").top() >= rect("studio:light").bottom());
            press(cx, "studio:item:hdri-3");
            assert_eq!((heard(&said), state(cx).hdri), (vec!["val hdri 3".to_string()], 3));
            assert!(drawn("studio:menu"));
            let show = rect("studio:show").center();
            to(cx, show, false);
            draw(cx);
            assert_eq!(state(cx).open_menu, Some(MenuKind::Show), "the next one opens under the mouse");
            click(cx, show);
            assert_eq!(state(cx).open_menu, None);
            press(cx, "studio:camera");
            press(cx, "studio:item:closeup");
            assert_eq!((heard(&said), state(cx).open_menu, state(cx).focal), (vec!["shot closeup".to_string()], None, 105.));
            press(cx, "studio:menu-button");
            click(cx, point(px(500.), px(500.)));
            assert_eq!(state(cx).open_menu, None);

            // the keyboard: its letters are the studio's, and Esc closes one thing at a time
            let key = |cx: &mut App, k: &str| { any.update(cx, |_, w, cx| { w.dispatch_keystroke(Keystroke::parse(k).unwrap(), cx); }).unwrap(); draw(cx); };
            heard(&said);
            for k in ["r", "shift-r", "b", "o", "i"] { key(cx, k); }
            assert_eq!(heard(&said), ["cw", "ccw", "set flip 1", "set ortho 1"]);
            assert!(state(cx).inspector && drawn("studio:inspector"));
            press(cx, "studio:quality");
            key(cx, "escape");
            assert!(state(cx).open_menu.is_none() && state(cx).inspector);

            // a slider: dragged past its end, let go, pressed twice, and given up
            let b = rect("studio:slider:env");
            let at = |part: f32| point(b.left() + b.size.width * part, b.center().y);
            heard(&said);
            down(cx, at(0.5), 1);
            assert_eq!(heard(&said), ["val env 1.25"]);
            draw(cx);
            to(cx, at(3.), true);
            assert_eq!(heard(&said), ["val env 2.50"]);
            up(cx, at(3.), 1);
            to(cx, at(0.1), false);
            assert_eq!((heard(&said), state(cx).drag), (vec![], None));
            down(cx, at(0.5), 2);
            assert_eq!(heard(&said), ["val env 0.60"]);
            up(cx, at(0.5), 2);
            down(cx, at(0.), 1);
            draw(cx);
            key(cx, "escape");
            assert_eq!((heard(&said), state(cx).env), (vec!["val env 0.00".to_string(), "val env 0.60".into()], 0.6));
            assert!(state(cx).inspector);
            up(cx, at(0.), 1);

            // where to focus is one press on the picture, which does not turn the board
            press(cx, "studio:dof");
            press(cx, "studio:pick");
            assert_eq!(heard(&said), ["set dof 0", "set dof 1"]);
            let hud = rect("studio:hud");
            click(cx, hud.center());
            let said_now = heard(&said);
            assert!(said_now.len() == 1 && said_now[0].starts_with("clickfocus 0.0"), "{said_now:?}");
            assert!(!state(cx).click_focus);

            // the board's parts
            let parts = (1..60).map(|n| json!({"ref":format!("R{n}"),"val":"4k7","fp":"R_0402_1005Metric_Pad0.72x0.64mm_HandSolder","layer":if n % 2 == 0 {"B.Cu"} else {"F.Cu"},"mount":"smd","dnp":n==1,"x":n,"y":2,"rot":90})).collect::<Vec<_>>();
            app.update(cx, |a, _| assert!(a.screens.studio.stage.state.hear(&format!("meta {}", json!({"board_x_mm":84,"board_z_mm":54,"layers":4,"adapter":"Apple M5 Pro","components":parts})))));
            press(cx, "studio:tab:2");
            press(cx, "studio:part:R1");
            assert!(drawn("studio:detail") && !drawn("studio:part:R59"));
            press(cx, "studio:focus");
            assert_eq!(heard(&said), ["set flip 0", "focus 1.000 2.000"]);
            press(cx, "studio:side:Bottom");
            assert!(drawn("studio:part:R2") && !drawn("studio:part:R1"));
            press(cx, "studio:check:clipX");
            assert!(drawn("studio:slider:minX"));
            press(cx, "studio:section:Components");
            assert!(!drawn("studio:parts"));
            press(cx, "studio:section:Components");

            // a finish is worn by the sliders too, and a colour typed makes it the person's own
            press(cx, "studio:tab:1");
            press(cx, "studio:finish:1");
            assert_eq!((heard(&said).pop().unwrap().as_str(), state(cx).coat), ("finish 1", 1.35));
            let code = app.read(cx).screens.studio.stage.code.clone().unwrap();
            code.update(cx, |f, cx| f.set("#1a2B3c".into(), cx));
            draw(cx);
            assert_eq!((heard(&said), state(cx).finish), (vec!["str tint #1a2b3c".to_string()], CUSTOM));

            // nothing runs out of the pane or of what it is in, at any width and text size, on every tab and in every menu
            let mut bad = Vec::new();
            for pct in [80, 100, 125, 160] {
                crate::scale::set(pct);
                for width in [260., 340., 460., 620., 800., 1200.] {
                    window.update(cx, |p, _, cx| { p.width = width; cx.notify(); }).unwrap();
                    for tab in 0..3 {
                        app.update(cx, |a, _| { a.screens.studio.stage.state.inspector_tab = tab; a.screens.studio.stage.state.selected_part = Some(0); });
                        draw(cx);
                        gpui::audit::start_extents();
                        any.update(cx, |_, w, cx| { w.refresh(); w.draw(cx).clear(); }).unwrap();
                        for r in gpui::audit::take_extents() {
                            if !r.scroll && (r.child.left() < r.parent.left() - px(1.) || r.child.right() > r.parent.right() + px(1.)) { bad.push(format!("{pct}% {width} tab {tab}: {r:?}")); }
                        }
                        let pane = rect("pane");
                        for (id, _) in art::ctl_rects().iter().filter(|r| r.0.starts_with("studio:")) { let b = rect(id); if b.left() < pane.left() || b.right() > pane.right() + px(0.5) { bad.push(format!("{pct}% {width}: {id} at {b:?}")); } }
                        if drawn("studio:more") { assert!(!drawn("studio:save") || !drawn("studio:dof")); } else { assert!(drawn("studio:copy")); }
                        assert!(drawn("studio:inspector") && drawn("studio:hud") && drawn("studio:camera"));
                    }
                    if drawn("studio:more") {
                        press(cx, "studio:more");
                        for id in ["studio:item:save", "studio:item:pick"] { assert!(drawn(id), "{id} is out of reach at {width}"); }
                        press(cx, "studio:more");
                    }
                }
            }
            bad.dedup();
            assert!(bad.is_empty(), "{}", bad[..bad.len().min(20)].join("\n"));
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
    /// Headless windows are drawn at one pixel to one.
    #[cfg(target_os = "linux")]
    fn any_scale() -> f32 { 1. }
}
