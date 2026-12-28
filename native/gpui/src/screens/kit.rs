//! The things to press, set and read that every screen is made of, drawn as the theme in force has them (theme.rs): how much relief, which
//! corners. A screen lays its control out (id, size, words, what a press does) and one function here paints it; none paints its own.
//!
//! What each says, everywhere:
//! - `call`: solid accent, the one thing to press in a place (Send, Order, Save). `fill`: the same in another colour of the theme.
//! - `on`: accent sunk into the ground, what is chosen or in force (the tool in hand, a filter, a tab of a setting). Never a call.
//! - `plain`: raised, any other button. `danger`: the same with its words in red.
//! - `well`: sunk, a field. `track` with `segment`s in it: one of a few. `slide`: how far along. `switch`: on or off now. `tick`: picked for what comes next.
use crate::{scale::tpx, theme};
use gpui::{prelude::*, *};

pub(crate) struct Look { pub light: bool, st: theme::Style }
/// `a` on its way to `b`.
pub(super) fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla { let (a, b, t) = (Rgba::from(a), Rgba::from(b), t.clamp(0., 1.)); let f = |x: f32, y: f32| x + (y - x) * t; Rgba { r: f(a.r, b.r), g: f(a.g, b.g), b: f(a.b, b.b), a: f(a.a, b.a) }.into() }
/// What is between the panels.
pub fn gutter(light: bool) -> Hsla { let l = Look::of(light); mix(l.c("rule"), l.dark(), l.st.depth * 4.) }
/// The face of a thing to press: its edge, its face, the line of light along its top, and its edge under the mouse.
struct Face { edge: Hsla, face: Background, lit: Hsla, over: Hsla }
impl Look {
    pub fn of(light: bool) -> Look { Look { light, st: theme::style() } }
    pub fn st(&self) -> theme::Style { self.st }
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
    pub fn bar(&self) -> Background { if self.flat() { return self.c("bg").into() } self.grad(self.lit("panel", 0.037), self.lit("panel", -0.016)) }
    pub fn tools(&self) -> Hsla { self.lit("panel", 0.044) }
    /// A panel's row of tabs, and the heads of the sections in it.
    pub fn strip(&self) -> Background { self.grad(self.lit("panel", 0.056), self.lit("panel", 0.022)) }
    pub fn sect(&self) -> Hsla { self.shade("panel", 0.036) }
    pub fn dark(&self) -> Hsla { if self.light { self.c("line") } else { hsla(0., 0., 0., 1.) } }
    /// The line round a thing to press: black in relief, a plain one on flat ground.
    pub fn seam(&self) -> Hsla { mix(self.c("line"), self.dark(), self.st.depth * 2.) }
    /// What is on: the accent, sunk into the ground.
    pub fn on(&self) -> Background { let (g, a, d) = (self.c(if self.light { "panel" } else { "bg" }), self.c("accent"), self.st.depth * 0.075); let m = if self.light { 0.24 } else { 0.385 }; self.grad(g.blend(a.opacity(m + d)), g.blend(a.opacity(m - d))) }
    /// The edge of a well (a field, a list to pick from, a menu).
    pub fn rim(&self) -> Background { self.grad(self.lit("line", -0.09), self.lit("line", 0.01)) }
    pub fn rim_on(&self) -> Background { let a = self.c("accent"); self.grad(self.lit("accent", 0.08), a.opacity(1. - 0.5 * self.st.depth.min(1.))) }
    /// `e` as a box with that edge round a flat `face`: its own background is the edge, the face lies on it a pixel in. Before `e`'s other children.
    pub fn boxed<E: Styled + ParentElement>(&self, e: E, face: Hsla, rim: Background) -> E { e.relative().rounded(self.r(3.)).bg(rim).child(div().absolute().top(px(1.)).left(px(1.)).right(px(1.)).bottom(px(1.)).rounded(self.r(2.)).bg(face)) }
    /// The one way a thing to press is painted. Its place and size stay the caller's (a box placed by hand stays where it was put).
    fn press<E: Styled + ParentElement + InteractiveElement>(&self, mut e: E, f: Face) -> E {
        if e.style().position != Some(Position::Absolute) { e = e.relative(); }
        let r = self.r(3.); let over = f.over;
        // the light stops where the corners begin to turn
        let e = e.border_1().border_color(f.edge).rounded(r).bg(f.face).hover(move |s| s.border_color(over));
        if self.flat() { e } else { e.child(div().absolute().top_0().left(r - px(1.)).right(r - px(1.)).h(px(1.)).bg(f.lit)) }
    }
    /// Solid in a colour of the theme.
    pub fn fill<E: Styled + ParentElement + InteractiveElement>(&self, e: E, n: &str) -> E {
        let e = theme::heads(e.text_color(self.c("on-accent")).font_weight(FontWeight::SEMIBOLD));
        self.press(e, Face { edge: mix(self.c(n), self.dark(), self.st.depth * 2.), face: self.grad(self.lit(n, 0.07), self.lit(n, -0.03)), lit: self.lit(n, 0.2), over: self.shade(n, 0.14) })
    }
    pub fn key<E: Styled + ParentElement + InteractiveElement>(&self, e: E, on: bool) -> E {
        let e = theme::heads(e.text_color(self.c("text"))); let a = self.c("accent");
        self.press(e, if on { Face { edge: mix(a, self.dark(), self.st.depth * 2.), face: self.on(), lit: a.opacity(0.75), over: a } }
            else { Face { edge: self.seam(), face: if self.flat() { self.c("raise").into() } else { self.grad(self.lit("panel", 0.125), self.lit("panel", 0.066)) }, lit: self.lit("panel", 0.19), over: a.opacity(0.8) } })
    }
    /// A field: what can be read or set, a little below the panel.
    pub fn well<E: Styled>(&self, e: E) -> E { e.bg(self.c("view")).border_1().border_color(mix(self.c("line"), self.shade("panel", 0.055), self.st.depth * 2.)).rounded(self.r(2.)) }
    pub fn ic(&self, n: &'static str, size: f32, tok: &str) -> AnyElement { crate::art::icon(n, size * crate::scale::s(), theme::color(self.light, tok)) }
}
pub(crate) fn one_line(t: impl Into<SharedString>) -> Div { div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(t.into()) }

pub(crate) fn call<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E) -> E { fill(light, e, "accent") }
pub(crate) fn fill<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E, n: &str) -> E { Look::of(light).fill(e, n) }
pub(crate) fn plain<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E) -> E { Look::of(light).key(e, false) }
pub(crate) fn on<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E) -> E { Look::of(light).key(e, true) }
/// A button in a row of them, on the row's own ground until the mouse is on it.
pub(crate) fn quiet<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E) -> E { let l = Look::of(light); let (g, t) = (l.shade("panel", 0.09), l.c("text")); theme::heads(e).border_1().border_color(transparent_black()).rounded(l.r(3.)).text_color(l.c("dim")).hover(move |s| s.bg(g).text_color(t)) }
pub(crate) fn danger<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E) -> E { let l = Look::of(light); l.key(e, false).text_color(l.c("bad")) }
/// The one to press, or another.
pub(crate) fn button<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E, main: bool) -> E { if main { call(light, e) } else { plain(light, e) } }
/// Something to choose: chosen, or not.
pub(crate) fn choice<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E, chosen: bool) -> E { let l = Look::of(light); let e = l.key(e, chosen); if chosen { e } else { e.text_color(l.c("dim")) } }
/// A button with something of its own open under it (a menu, a card): raised as any other, its edge lit while that is open.
pub(crate) fn open<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E, now: bool) -> E { let e = plain(light, e); if now { e.border_color(theme::color(light, "accent")) } else { e } }
pub(crate) fn well<E: Styled>(light: bool, e: E) -> E { Look::of(light).well(e) }
/// What `segment`s lie in.
pub(crate) fn track(light: bool) -> Div { well(light, div().flex().flex_shrink_0().items_center().p(px(1.)).gap(px(1.))) }
/// One of a few in a `track`: the one in force is `on`, the others are words on its ground.
pub(crate) fn segment<E: Styled + ParentElement + InteractiveElement>(light: bool, e: E, chosen: bool) -> E {
    let l = Look::of(light); let e = e.whitespace_nowrap().cursor_pointer();
    if chosen { l.key(e, true).rounded(l.r(2.)) } else { let t = l.c("text"); theme::heads(e).border_1().border_color(transparent_black()).text_color(l.c("dim")).hover(move |s| s.text_color(t)) }
}
/// How far along a range: a well, filled up to where it is (`part`, 0 to 1) with an edge to take hold of. The caller gives it its id, width, words and drag.
pub(crate) fn slide(light: bool, part: f32) -> Div { let l = Look::of(light); let a = l.c("accent"); slide_in(light, part, l.on()).hover(move |s| s.border_color(a)) }
pub(crate) fn slide_in(light: bool, part: f32, fill: Background) -> Div {
    let l = Look::of(light);
    l.well(div()).h(tpx(22.)).relative().overflow_hidden().child(div().absolute().left_0().top_0().bottom_0().w(relative(part.clamp(0., 1.))).bg(fill).border_r_2().border_color(l.c("accent")))
}
/// How wide a `switch` is.
pub(crate) fn switch_w() -> f32 { 34. * crate::scale::s().max(1.) }
/// On or off now: a knob at the end of its track. The caller gives it its id and press.
pub(crate) fn switch(light: bool, on: bool) -> Div {
    let l = Look::of(light); let (s, over) = (crate::scale::s().max(1.), l.c(if on { "accent" } else { "dim" }));
    let d = div().flex_none().w(px(switch_w())).h(px(18. * s)).p(px(2.)).flex().items_center().cursor_pointer().when(on, |d| d.justify_end());
    let d = if on { l.key(d, true) } else { l.well(d).hover(move |s| s.border_color(over)) };
    d.child(div().flex_none().w(px(14. * s)).h_full().rounded(l.r(2.)).bg(if on { l.grad(l.lit("accent", 0.1), l.c("accent")) } else { l.grad(l.shade("panel", 0.34), l.shade("panel", 0.26)) }))
}
/// Picked, or not, for what comes next.
pub(crate) fn tick(light: bool, on: bool) -> Div {
    let l = Look::of(light); let s = tpx(15.); let d = div().flex_none().size(s).flex().items_center().justify_center();
    if on { l.key(d, true).child(l.ic("check", 11., "accent")) } else { let c = l.c("dim"); l.well(d).hover(move |s| s.border_color(c)) }
}

#[cfg(test)] mod tests {
    // A solid accent with the accent's lettering is a button (`call`) or a choice (`on`), and those are painted here alone. Things that are
    // neither to press nor to choose (who holds the browser, a picture's number, words in a button, a red strip) are listed.
    #[test] fn no_screen_paints_a_button_of_its_own() {
        const MARKS: [&str; 4] = ["pane_header.rs", "timeline.rs", "asks.rs", "improvements.rs"];
        fn walk(d: &std::path::Path, bad: &mut Vec<String>) {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path(); if p.is_dir() { walk(&p, bad); continue }
                let name = p.file_name().unwrap().to_string_lossy().to_string(); if !name.ends_with(".rs") || name == "kit.rs" { continue }
                let n = std::fs::read_to_string(&p).unwrap().lines().filter(|l| l.contains("text_color") && l.contains(r#"c("on-accent")"#) || l.contains(r#"(c("accent"), c("on-accent")"#)).count();
                if n > MARKS.contains(&name.as_str()) as usize { bad.push(format!("{name}: {n}")); } // i18n-ok: a test's words
            }
        }
        let mut bad = Vec::new(); walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut bad); // i18n-ok: a path
        assert!(bad.is_empty(), "paint these with kit::call, kit::on or kit::choice: {bad:?}"); // i18n-ok: a test's words
    }
}
