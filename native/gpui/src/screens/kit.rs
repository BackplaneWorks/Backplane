//! The things to press, set and read that every screen is made of, drawn as the theme in force has them (theme.rs): how much relief, which
//! corners. A screen lays its control out (id, size, words, what a press does) and one function here paints it; none paints its own.
//!
//! What each says, everywhere:
//! - `call`: solid accent, the one thing to press in a place (Send, Order, Save). `fill`: the same in another colour of the theme.
//! - `on`: accent sunk into the ground, what is chosen or in force (the tool in hand, a filter, a tab of a setting). Never a call.
//! - `plain`: raised, any other button. `danger`: the same with its words in red.
//! - `well`: sunk, a field. `track` with `segment`s in it: one of a few. `slide`: how far along. `switch`: on or off now. `tick`: picked for what comes next.
//!
//! Who does the painting is the theme's to say too (`"kit"`): the plain bevel is here, the others are a `Paint` each in kit/.
use crate::{scale::tpx, theme};
use gpui::{prelude::*, *};
mod glass; mod ink; mod keycap; mod soft; mod wire;

/// What a thing to press says (see above). `Segment` and `Choice`: chosen or not; `Open`: its own menu is open under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Key<'a> { Fill(&'a str), Plain, On, Quiet, Danger, Open, Segment(bool), Choice(bool) }
/// The big surfaces. `Window`: what shows between the panels. `Shelf`: the column of tools beside the board.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Ground { Window, Menus, Tools, Strip, Section, Shelf, Panel }
/// Everything a painter puts on a thing: its style, what that becomes under the mouse and while pressed, and marks drawn on it under its words
/// (`shape`, or divs placed with `absolute`). `icon`: the colour of an icon on it. Sizes and paddings are the caller's.
#[derive(Default)]
pub(crate) struct Coat { pub base: StyleRefinement, pub over: StyleRefinement, pub down: StyleRefinement, pub marks: Vec<AnyElement>, pub icon: Option<&'static str> }
/// One way to paint everything. What is not said is as the plain one has it.
pub(crate) trait Paint: Sync {
    fn key(&self, l: &Look, k: Key) -> Coat;
    /// A field (text, a value, a list to pick from); `track`: what `Segment`s lie in.
    fn well(&self, l: &Look) -> StyleRefinement;
    fn track(&self, l: &Look) -> StyleRefinement { self.well(l) }
    fn ground(&self, l: &Look, g: Ground) -> Background;
    /// A row that is chosen in a list, an open menu's title, how far a slider is.
    fn chosen(&self, l: &Look) -> Background;
    /// A tab in a panel's row of them. `first`: nothing stands before it.
    fn tab(&self, l: &Look, on: bool, first: bool) -> Coat;
    /// How tall a panel's row of tabs is, and how far apart its tabs stand.
    fn strip(&self) -> (f32, f32) { (28., 0.) }
    /// A panel: its frame and corners (`marks` are drawn over what is in it).
    fn panel(&self, _l: &Look) -> Coat { Coat::default() }
    /// What floats over the rest: a menu, a tab being dragged.
    fn sheet(&self, l: &Look) -> StyleRefinement;
    /// The head of a section in a panel (over `Ground::Section`).
    fn section(&self, _l: &Look) -> Coat { Coat::default() }
    fn switch(&self, _l: &Look, _on: bool) -> Option<Div> { None }
    fn tick(&self, _l: &Look, _on: bool) -> Option<Div> { None }
    /// A slider's whole body, `part` (0 to 1) of the way along; words may be laid over it.
    fn slide(&self, _l: &Look, _part: f32, _fill: Background) -> Option<Div> { None }
}
/// Drawn by hand over the whole of what it is a mark of: `f` gets the box and paints (`window.paint_path`, `paint_quad`).
pub(super) fn shape(f: impl Fn(Bounds<Pixels>, &mut Window) + 'static) -> AnyElement { canvas(|_, _, _| {}, move |b, _, w, _| f(b, w)).absolute().inset_0().into_any_element() }
/// `top` over what `e` has, its text style one property at a time (a colour leaves the size and typeface alone).
fn put<E: Styled>(e: &mut E, top: &StyleRefinement) {
    let text = e.style().text.clone(); e.style().refine(top);
    if let (Some(mut was), Some(t)) = (text, &top.text) { was.refine(t); e.style().text = Some(was); }
}
/// A coat put on.
fn wear<E: Styled + ParentElement + InteractiveElement>(mut e: E, c: Coat) -> E {
    if e.style().position != Some(Position::Absolute) { e = e.relative(); }
    let keep = e.style().position; put(&mut e, &c.base); if keep == Some(Position::Absolute) { e.style().position = keep; }
    let (over, bare) = (c.over, StyleRefinement::default()); if over != bare { e = e.hover(move |_| over); } if c.down != bare { e.interactivity().set_active_style(c.down); }
    e.children(c.marks)
}

pub(crate) struct Look { pub light: bool, st: theme::Style }
/// `a` on its way to `b`.
pub(super) fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla { let (a, b, t) = (Rgba::from(a), Rgba::from(b), t.clamp(0., 1.)); let f = |x: f32, y: f32| x + (y - x) * t; Rgba { r: f(a.r, b.r), g: f(a.g, b.g), b: f(a.b, b.b), a: f(a.a, b.a) }.into() }
/// What is between the panels.
pub fn gutter(light: bool) -> Background { let l = Look::of(light); if let Some(p) = l.by() { return p.ground(&l, Ground::Window) } mix(l.c("rule"), l.dark(), l.st.depth * 4. * l.st.fine.gutter).into() }
/// The face of a thing to press: its edge, its face, the line of light along its top, its face under the mouse and while pressed, and how dark its shadow is.
struct Face { drop: f32, edge: Hsla, face: Background, lit: Hsla, over: Background, down: Background }
impl Look {
    pub fn of(light: bool) -> Look { Look { light, st: theme::style() } }
    pub fn st(&self) -> theme::Style { self.st }
    /// The painter in force; None: the plain bevel, painted here.
    fn by(&self) -> Option<&'static dyn Paint> { Some(match self.st.kit { "keycap" => &keycap::Kit as &dyn Paint, "glass" => &glass::Kit, "wire" => &wire::Kit, "soft" => &soft::Kit, "ink" => &ink::Kit, _ => return None }) } // i18n-ok: ids
    /// The colour of an icon on what `k` paints.
    pub fn icon(&self, k: Key, plain: &'static str) -> &'static str { if self.by().is_none() && self.st.fine.on_ink > 0.5 && matches!(k, Key::On | Key::Segment(true) | Key::Choice(true)) { return "accent" } self.by().and_then(|p| p.key(self, k).icon).unwrap_or(plain) } // i18n-ok: a colour
    /// `e` as a tab. None: the caller has its own.
    pub fn tab(&self, on: bool, first: bool) -> Option<Coat> { Some(self.by()?.tab(self, on, first)) }
    pub fn strip_h(&self) -> (f32, f32) { self.by().map_or((28., 0.), |p| p.strip()) }
    pub fn panel(&self) -> Coat { self.by().map(|p| p.panel(self)).unwrap_or_default() }
    pub fn head(&self) -> Coat { self.by().map(|p| p.section(self)).unwrap_or_default() }
    pub fn shelf(&self) -> Background { self.by().map_or_else(|| self.c("panel").into(), |p| p.ground(self, Ground::Shelf)) }
    pub fn floor(&self) -> Background { self.by().map_or_else(|| self.c(theme::ground()).into(), |p| p.ground(self, Ground::Panel)) }
    pub fn wear<E: Styled + ParentElement + InteractiveElement>(&self, e: E, c: Coat) -> E { wear(e, c) }
    pub fn c(&self, n: &str) -> Hsla { theme::color(self.light, n).into() }
    /// A step towards the light: on light panels, where there is little of that left, towards the dark.
    pub fn shade(&self, n: &str, by: f32) -> Hsla { let mut h = self.c(n); let ground = matches!(n, "bg" | "panel" | "raise" | "view" | "line" | "rule"); h.l = (h.l + if self.light && ground { -by * 0.6 } else { by }).clamp(0., 1.); h }
    /// The same step in relief: none in a flat theme.
    pub fn lit(&self, n: &str, by: f32) -> Hsla { self.shade(n, by * self.st.depth) }
    pub fn flat(&self) -> bool { self.st.depth < 0.1 }
    pub fn grad(&self, a: Hsla, b: Hsla) -> Background { linear_gradient(180., linear_color_stop(a, 0.), linear_color_stop(b, 1.)) }
    pub fn r(&self, n: f32) -> Pixels { px(n * self.st.corners / 3.) }
    /// How tall a row that is `n` in the design is.
    pub fn h(&self, n: f32) -> Pixels { tpx(n * self.st.density) }
    /// The menu bar: darker than the tool bar under it, and lit from above.
    pub fn bar(&self) -> Background { if let Some(p) = self.by() { return p.ground(self, Ground::Menus) } if self.flat() { return self.c("bg").into() } self.two(self.st.fine.bar_top, self.st.fine.bar_low) }
    pub fn tools(&self) -> Background { if let Some(p) = self.by() { return p.ground(self, Ground::Tools) } self.two(self.st.fine.tools_top, self.st.fine.tools_low) }
    /// A panel's row of tabs, and the heads of the sections in it.
    pub fn strip(&self) -> Background { if let Some(p) = self.by() { return p.ground(self, Ground::Strip) } self.two(self.st.fine.strip_top, self.st.fine.strip_low) }
    pub fn sect(&self) -> Background { if let Some(p) = self.by() { return p.ground(self, Ground::Section) } if self.flat() { return self.shade("panel", 0.036).into() } self.two(self.st.fine.sect_top, self.st.fine.sect_low) }
    pub fn dark(&self) -> Hsla { if self.light { self.c("line") } else { hsla(0., 0., 0., 1.) } }
    /// The line round a thing to press: black in relief, a plain one on flat ground.
    pub fn seam(&self) -> Hsla { mix(self.c("line"), self.edge(), self.st.depth * 2.) }
    /// What relief draws the outside of a thing in: black, or on its way there from the theme's own line.
    fn edge(&self) -> Hsla { mix(self.c("line"), self.dark(), self.st.fine.seam) }
    /// A surface between two steps of light from the panel's.
    fn two(&self, a: f32, b: f32) -> Background { if a == b { self.lit("panel", a).into() } else { self.grad(self.lit("panel", a), self.lit("panel", b)) } }
    /// The accent in the ground, `top` and `low` of it at its two ends (closer together the flatter the theme), the ground `rise` over the window's.
    fn tint(&self, top: f32, low: f32, rise: f32) -> Background {
        let (g, a, k) = (self.shade(if self.light { "panel" } else { "bg" }, if self.light { 0. } else { rise }), self.c("accent"), if self.light { 0.62 } else { 1. }); let (m, d) = ((top + low) / 2. * k, (top - low) / 2. * self.st.depth);
        if d == 0. { g.blend(a.opacity(m.min(1.))).into() } else { self.grad(g.blend(a.opacity((m + d).clamp(0., 1.))), g.blend(a.opacity((m - d).clamp(0., 1.)))) }
    }
    /// The colour of the words on what is on.
    fn on_ink(&self) -> Hsla { mix(self.c("text"), self.c("accent"), self.st.fine.on_ink) }
    /// A row that is chosen, an open menu's title; its bar of accent, if the theme has one.
    pub fn row(&self) -> Background { if self.by().is_some() { return self.on() } let f = self.st.fine; self.tint(f.row_top, f.row_low, f.row_rise) }
    pub fn row_bar(&self) -> Option<Div> { let w = self.st.fine.row_bar; (self.by().is_none() && w > 0.).then(|| div().absolute().left_0().top_0().bottom_0().w(px(w)).bg(self.c("accent"))) }
    /// How far a slider is.
    pub fn part(&self) -> Background { if self.by().is_some() { return self.on() } let f = self.st.fine; self.tint(f.fill_top, f.fill_low, f.row_rise) }
    /// What is on: a lifted surface (or the accent sunk into the ground, when a theme asks for it), shifted by `delta` for hover/press.
    fn on_face(&self, delta: f32) -> Background {
        let f = self.st.fine;
        if f.on_top == 0. && f.on_low == 0. {
            let base = f.on_rise + delta;
            if self.flat() { self.shade("panel", base).into() } else { self.two(base + 0.014, base - 0.014) }
        } else {
            self.tint(f.on_top, f.on_low, f.on_rise + delta)
        }
    }
    /// What is on: the active button surface.
    pub fn on(&self) -> Background { if let Some(p) = self.by() { return p.chosen(self) } self.on_face(0.) }
    /// The edge of a well (a field, a list to pick from, a menu).
    pub fn rim(&self) -> Background { self.grad(self.lit("line", -0.09), self.lit("line", 0.01)) }
    pub fn rim_on(&self) -> Background { let a = self.c("accent"); self.grad(self.lit("accent", 0.08), a.opacity(1. - 0.5 * self.st.depth.min(1.))) }
    /// `e` as a box with that edge round a flat `face`: its own background is the edge, the face lies on it a pixel in. Before `e`'s other children.
    pub fn boxed<E: Styled + ParentElement>(&self, e: E, face: Hsla, rim: Background) -> E { if let Some(p) = self.by() { let mut e = e.relative(); put(&mut e, &p.sheet(self)); return e } e.relative().rounded(self.r(3.)).bg(rim).child(div().absolute().top(px(1.)).left(px(1.)).right(px(1.)).bottom(px(1.)).rounded(self.r(2.)).bg(face)) }
    /// The one way a thing to press is painted. Its place and size stay the caller's (a box placed by hand stays where it was put).
    fn press<E: Styled + ParentElement + InteractiveElement>(&self, mut e: E, f: Face) -> E {
        if e.style().position != Some(Position::Absolute) { e = e.relative(); }
        let r = self.r(3.); let over = f.over;
        // the light stops where the corners begin to turn
        let mut e = e.border_1().border_color(f.edge).rounded(r).bg(f.face).hover(move |s| s.bg(over));
        e.interactivity().set_active_style(StyleRefinement::default().bg(f.down));
        if f.drop > 0. { e = e.shadow(vec![BoxShadow { color: hsla(0., 0., 0., f.drop), offset: point(px(0.), px(1.)), blur_radius: px(2.), spread_radius: px(0.) }]); }
        if self.flat() { e } else { e.child(div().absolute().top_0().left(r - px(1.)).right(r - px(1.)).h(px(1.)).bg(f.lit)) }
    }
    /// Solid in a colour of the theme.
    pub fn fill<E: Styled + ParentElement + InteractiveElement>(&self, e: E, n: &str) -> E {
        if let Some(p) = self.by() { return wear(theme::heads(e), p.key(self, Key::Fill(n))) }
        let e = theme::heads(e.text_color(self.c("on-accent")).font_weight(FontWeight::SEMIBOLD));
        let (t, d) = (self.st.fine, self.st.depth);
        self.press(e, Face {
            drop: t.drop, edge: mix(self.c(n), self.edge(), d * 2.),
            face: self.grad(self.lit(n, t.call_top), self.lit(n, t.call_low)),
            lit: self.lit(n, t.call_lit),
            over: self.grad(self.shade(n, t.call_top * d + 0.06), self.shade(n, t.call_low * d + 0.05)),
            down: self.grad(self.shade(n, t.call_low * d - 0.04), self.shade(n, t.call_low * d - 0.02)),
        })
    }
    pub fn key<E: Styled + ParentElement + InteractiveElement>(&self, e: E, on: bool) -> E {
        if let Some(p) = self.by() { return wear(theme::heads(e), p.key(self, if on { Key::On } else { Key::Plain })) }
        let e = theme::heads(e.text_color(if on { self.on_ink() } else { self.c("text") })); let (a, t) = (self.c("accent"), self.st.fine);
        self.press(e, if on {
            let neutral = t.on_top == 0. && t.on_low == 0.;
            Face {
                drop: 0.,
                edge: if neutral && t.on_edge == 0. { self.seam() } else { mix(mix(a, self.edge(), self.st.depth * 2.), a, t.on_edge) },
                face: self.on_face(0.),
                lit: if neutral && t.on_lit == 0. { self.lit("panel", (t.on_rise + 0.08).min(0.35)) } else { a.opacity(t.on_lit.clamp(0., 1.)) },
                over: self.on_face(0.048),
                down: self.on_face(-0.025),
            }
        } else {
            Face {
                drop: t.drop,
                edge: self.seam(),
                face: if self.flat() { self.c("raise").into() } else { self.two(t.key_top, t.key_low) },
                lit: self.lit("panel", t.key_lit),
                over: if self.flat() { self.shade("raise", 0.065).into() } else { self.two(t.key_top + 0.055, t.key_low + 0.048) },
                down: if self.flat() { self.shade("raise", -0.025).into() } else { self.two(t.key_low - 0.028, t.key_low - 0.015) },
            }
        })
    }
    /// A field: what can be read or set, a little below the panel.
    pub fn well<E: Styled>(&self, mut e: E) -> E { if let Some(p) = self.by() { put(&mut e, &p.well(self)); return e } let dip = self.st.fine.well_dip; let e = if dip == 0. { e.bg(self.c("view")) } else { e.bg(self.grad(self.lit("view", -dip), self.c("view"))) }; e.border_1().border_color(mix(self.c("line"), self.shade("panel", 0.055), self.st.depth * 2.)).rounded(self.r(2.)) }
    pub fn ic(&self, n: &'static str, size: f32, tok: &str) -> AnyElement { crate::art::icon(n, size * crate::scale::s(), theme::color(self.light, tok)) }
}
pub(crate) fn one_line(t: impl Into<SharedString>) -> Div { div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(t.into()) }

pub(crate) fn call<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E) -> E { fill(light, e, "accent") }
pub(crate) fn fill<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E, n: &str) -> E { Look::of(light).fill(e, n) }
pub(crate) fn plain<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E) -> E { Look::of(light).key(e, false) }
pub(crate) fn on<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E) -> E { Look::of(light).key(e, true) }
/// A button in a row of them, on the row's own ground until the mouse is on it.
pub(crate) fn quiet<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E) -> E {
    let l = Look::of(light); if let Some(p) = l.by() { return wear(theme::heads(e), p.key(&l, Key::Quiet)) }
    let (g, d, t) = (l.shade("panel", 0.09), l.shade("panel", 0.045), l.c("text"));
    let mut e = theme::heads(e).border_1().border_color(transparent_black()).rounded(l.r(3.)).text_color(l.c("dim")).hover(move |s| s.bg(g).text_color(t));
    e.interactivity().set_active_style(StyleRefinement::default().bg(d)); e
}
pub(crate) fn danger<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E) -> E { let l = Look::of(light); if let Some(p) = l.by() { return wear(theme::heads(e), p.key(&l, Key::Danger)) } l.key(e, false).text_color(l.c("bad")) }
/// The one to press, or another.
pub(crate) fn button<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E, main: bool) -> E { if main { call(light, e) } else { plain(light, e) } }
/// Something to choose: chosen, or not.
pub(crate) fn choice<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E, chosen: bool) -> E { let l = Look::of(light); if let Some(p) = l.by() { return wear(theme::heads(e), p.key(&l, Key::Choice(chosen))) } let e = l.key(e, chosen); if chosen { e } else { e.text_color(l.c("dim")) } }
/// A button with something of its own open under it (a menu, a card): raised as any other, its face lifted while that is open.
pub(crate) fn open<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E, now: bool) -> E { let l = Look::of(light); if let Some(p) = l.by() { return wear(theme::heads(e), p.key(&l, if now { Key::Open } else { Key::Plain })) } l.key(e, now) }
pub(crate) fn well<E: Styled>(light: bool, e: E) -> E { Look::of(light).well(e) }
/// What `segment`s lie in.
pub(crate) fn track(light: bool) -> Div { let l = Look::of(light); if let Some(p) = l.by() { let mut d = div().flex().flex_shrink_0().items_center(); d.style().refine(&p.track(&l)); return d } well(light, div().flex().flex_shrink_0().items_center().p(px(1.)).gap(px(1.))) }
/// One of a few in a `track`: the one in force is `on`, the others are words on its ground.
pub(crate) fn segment<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E, chosen: bool) -> E {
    let l = Look::of(light); let e = e.whitespace_nowrap().cursor_pointer(); if let Some(p) = l.by() { return wear(theme::heads(e), p.key(&l, Key::Segment(chosen))) }
    if chosen { l.key(e, true).rounded(l.r(2.)) } else { let (g, t) = (l.shade("panel", 0.08), l.c("text")); theme::heads(e).border_1().border_color(transparent_black()).rounded(l.r(2.)).text_color(l.c("dim")).hover(move |s| s.bg(g).text_color(t)) }
}
/// How far along a range: a well, filled up to where it is (`part`, 0 to 1) with an edge to take hold of. The caller gives it its id, width, words and drag.
pub(crate) fn slide(light: bool, part: f32) -> Div { let l = Look::of(light); let a = l.c("accent"); let d = slide_in(light, part, l.part()); if l.by().is_some() { d } else { d.hover(move |s| s.border_color(a)) } }
pub(crate) fn slide_in(light: bool, part: f32, fill: Background) -> Div {
    let l = Look::of(light); if let Some(d) = l.by().and_then(|p| p.slide(&l, part.clamp(0., 1.), fill)) { return d }
    l.well(div()).h(tpx(22.)).relative().overflow_hidden().child(div().absolute().left_0().top_0().bottom_0().w(relative(part.clamp(0., 1.))).bg(fill).border_r_2().border_color(l.c("accent")))
}
/// How wide a `switch` is.
pub(crate) fn switch_w() -> f32 { 34. * crate::scale::s().max(1.) }
/// On or off now: a knob at the end of its track. The caller gives it its id and press.
pub(crate) fn switch(light: bool, on: bool) -> Div {
    let l = Look::of(light); if let Some(d) = l.by().and_then(|p| p.switch(&l, on)) { return d.cursor_pointer() } let (s, over) = (crate::scale::s().max(1.), l.c(if on { "accent" } else { "dim" }));
    let d = div().flex_none().w(px(switch_w())).h(px(18. * s)).p(px(2.)).flex().items_center().cursor_pointer().when(on, |d| d.justify_end());
    let d = if on { l.key(d, true) } else { l.well(d).hover(move |s| s.border_color(over)) };
    d.child(div().flex_none().w(px(14. * s)).h_full().rounded(l.r(2.)).bg(if on { l.grad(l.lit("accent", 0.1), l.c("accent")) } else { l.grad(l.shade("panel", 0.34), l.shade("panel", 0.26)) }))
}
/// Picked, or not, for what comes next.
pub(crate) fn tick(light: bool, on: bool) -> Div {
    let l = Look::of(light); if let Some(d) = l.by().and_then(|p| p.tick(&l, on)) { return d } let s = tpx(15.); let d = div().flex_none().size(s).flex().items_center().justify_center();
    if on { l.key(d, true).child(l.ic("check", 11., "accent")) } else { let c = l.c("dim"); l.well(d).hover(move |s| s.border_color(c)) }
}

/// Clockwise outer ring indices of a 3×3 grid (`squinner`): cells 0..9 with 4 as the center.
const SQUINNER_RING: [usize; 8] = [0, 1, 2, 5, 8, 7, 6, 3];
const SQUINNER_TRAIL: usize = 3;

/// Returns `(is_primary, opacity)` for cell `index` (`0..9`) at step `active` (`0..8`). Pure.
pub(crate) fn squinner_cell(index: usize, active: usize) -> (bool, f32) {
    if index == 4 { return (false, 0.12) }
    let Some(pos) = SQUINNER_RING.iter().position(|&i| i == index) else { return (false, 0.28) };
    let dist = (active + 8 - pos) % 8;
    if dist == 0 {
        (true, 1.0)
    } else if dist <= SQUINNER_TRAIL {
        (true, 0.9 - ((dist - 1) as f32) * (0.6 / SQUINNER_TRAIL as f32))
    } else {
        (false, 0.28)
    }
}

/// Square 3×3 animated loader ("Squinner") matching Backplane's square industrial aesthetic.
/// Uses the active accent for the leading head + 3-cell trail and muted text for inactive cells; animates only while mounted.
pub(crate) fn squinner(light: bool, id: &str, size: f32) -> AnyElement {
    squinner_colored(id, size, theme::color(light, "accent").into(), theme::color(light, "dim").into())
}

pub(crate) fn squinner_colored(id: &str, size: f32, primary: Hsla, secondary: Hsla) -> AnyElement {
    let sz = size * crate::scale::s().max(1.);
    let anim_id = SharedString::from(format!("squinner-{id}"));
    div()
        .size(px(sz))
        .flex_none()
        .with_animation(
            anim_id,
            Animation::new(std::time::Duration::from_millis(800)).repeat(),
            move |d, delta| {
                let active = ((delta * 8.0).floor() as usize) % 8;
                d.child(
                    canvas(|_, _, _| {}, move |b, _, w, _| {
                        let s = f32::from(b.size.width).min(f32::from(b.size.height));
                        let cell = (s / 3.0) * 0.8;
                        let gap = (s - cell * 3.0) * 0.5;
                        let rad = if s <= 14.0 { 0.0 } else { (s * 0.05).max(1.0) };
                        for idx in 0..9 {
                            let (is_pri, alpha) = squinner_cell(idx, active);
                            let col = (idx % 3) as f32;
                            let row = (idx / 3) as f32;
                            let x = b.origin.x + px(col * (cell + gap));
                            let y = b.origin.y + px(row * (cell + gap));
                            let c = if is_pri { primary } else { secondary }.opacity(alpha);
                            w.paint_quad(gpui::fill(
                                Bounds::new(point(x, y), gpui::size(px(cell), px(cell))),
                                c,
                            ).corner_radii(Corners::all(px(rad))));
                        }
                    })
                    .size_full(),
                )
            },
        )
        .into_any_element()
}

#[cfg(test)] mod tests {
    #[test] fn squinner_walks_outer_ring_clockwise_with_three_cell_trail() {
        use super::{squinner_cell, SQUINNER_RING};
        // Center is always muted secondary
        for step in 0..8 {
            assert_eq!(squinner_cell(4, step), (false, 0.12));
        }
        // At step 0, head is cell 0 (1.0), trail is 3 (0.9), 6 (0.7), 7 (0.5), rest are inactive secondary (0.28)
        assert_eq!(squinner_cell(0, 0), (true, 1.0));
        assert!((squinner_cell(3, 0).1 - 0.9).abs() < 1e-5 && squinner_cell(3, 0).0);
        assert!((squinner_cell(6, 0).1 - 0.7).abs() < 1e-5 && squinner_cell(6, 0).0);
        assert!((squinner_cell(7, 0).1 - 0.5).abs() < 1e-5 && squinner_cell(7, 0).0);
        for inactive in [1, 2, 5, 8] {
            assert_eq!(squinner_cell(inactive, 0), (false, 0.28));
        }
        // Every step lights its ring cell at 1.0
        for (step, &cell) in SQUINNER_RING.iter().enumerate() {
            assert_eq!(squinner_cell(cell, step), (true, 1.0));
        }
    }
    // A solid accent with the accent's lettering is a button (`call`) or a choice (`on`), and those are painted here alone. Things that are
    // neither to press nor to choose (who holds the browser, a picture's number, words in a button, a red strip) are listed.
    #[test] fn no_screen_paints_a_button_of_its_own() {
        const MARKS: [&str; 4] = ["pane_header.rs", "timeline.rs", "asks.rs", "improvements.rs"];
        fn walk(d: &std::path::Path, bad: &mut Vec<String>) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path(); if p.is_dir() { if p.file_name().is_none_or(|n| n != "kit") { walk(&p, bad); } continue } // (the painters are there)
                let name = p.file_name().unwrap().to_string_lossy().to_string(); if !name.ends_with(".rs") || name == "kit.rs" { continue }
                let n = std::fs::read_to_string(&p).unwrap().lines().filter(|l| l.contains("text_color") && l.contains(r#"c("on-accent")"#) || l.contains(r#"(c("accent"), c("on-accent")"#)).count();
                if n > MARKS.contains(&name.as_str()) as usize { bad.push(format!("{name}: {n}")); } // i18n-ok: a test's words
            }
        }
        let mut bad = Vec::new(); walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut bad); // i18n-ok: a path
        assert!(bad.is_empty(), "paint these with kit::call, kit::on or kit::choice: {bad:?}"); // i18n-ok: a test's words
    }
}
