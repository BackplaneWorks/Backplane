//! Printed: ink on paper, one orange. What can be pressed has a heavy outline and a hard shadow it moves onto; what is on is solid ink with
//! paper lettering, or gone over with a marker; tabs are index cards with a cut corner. Lists and fields have thin rules only, so that long ones stay calm.
use super::*;
pub(super) struct Kit;
/// How thick an outline is, and how far a shadow falls.
const PEN: f32 = 1.5;
const DROP: f32 = 2.;
/// (Words in an `over` or a `down` would take the place of all that is said of the words before it, their size too: there are none here.)
fn s() -> StyleRefinement { StyleRefinement::default() }
/// A shadow with a hard edge (one with no blur at all is not drawn), `at` down and to the right, `out` bigger all round.
fn hard(c: Hsla, at: f32, out: f32) -> BoxShadow { BoxShadow { color: c, offset: point(px(at), px(at)), blur_radius: px(0.2), spread_radius: px(out) } }
/// `a` up to `at` of the way, then `b`, with a clean edge between.
fn split(angle: f32, a: Hsla, b: Hsla, at: f32) -> Background { linear_gradient(angle, linear_color_stop(a, at), linear_color_stop(b, at + 0.0005)) }
/// The accent as the press has it: full strength, for a solid block with ink on it. The token itself is a step darker, to be read as words.
fn orange(l: &Look, n: &str) -> Hsla { let c = l.c(n); if n == "accent" && l.light { Hsla { s: 1., l: c.l.max(0.5), ..c } } else { c } }
/// A marker gone over paper: the orange, thinned towards yellow so that it does not turn pink.
fn marker(l: &Look) -> Hsla { let c = orange(l, "accent"); mix(l.c("panel"), Hsla { h: (c.h + 0.022).min(1.), l: 0.6, ..c }, 0.5) }
/// Pressed: on its own shadow.
fn sunk() -> StyleRefinement { s().mt(px(DROP)).mb(px(-DROP)).ml(px(DROP)).mr(px(-DROP)).shadow(vec![]) }
/// An index card standing in a row: its corner cut, open at the bottom. Painted to whole pixels.
fn card(face: Hsla, ink: Hsla, pen: f32, foot: bool) -> AnyElement {
    shape(move |b, w| {
        let k = w.scale_factor(); let at = |v: Pixels| px((f32::from(v) * k).round() / k); let pen = px((pen * k).round().max(1.) / k);
        let (x0, y0, x1, y1, cut) = (at(b.left()), at(b.top()), at(b.right()), at(b.bottom()), px(8.));
        let sheet = |x0: Pixels, y0: Pixels, x1: Pixels, cut: Pixels| { let mut p = PathBuilder::fill(); p.move_to(point(x0, y1)); p.line_to(point(x0, y0)); p.line_to(point(x1 - cut, y0)); p.line_to(point(x1, y0 + cut)); p.line_to(point(x1, y1)); p.close(); p.build() };
        if let Ok(p) = sheet(x0, y0, x1, cut) { w.paint_path(p, ink); }
        // the inner corner is cut a little less, so that the line keeps its width round it
        if let Ok(p) = sheet(x0 + pen, y0 + pen, x1 - pen, cut - pen * 0.586) { w.paint_path(p, face); }
        if foot { w.paint_quad(gpui::fill(Bounds::from_corners(point(x0, y1 - px((PEN * k).round().max(1.) / k)), point(x1, y1)), ink)); }
    })
}
impl Paint for Kit {
    fn key(&self, l: &Look, k: Key) -> Coat {
        let (ink, paper) = (l.c("text"), l.c("view")); let clear = transparent_black();
        let block = |face: Hsla, words: Hsla, line: Hsla| theme::heads(s()).bg(face).text_color(words).border(px(PEN)).border_color(line);
        let up = |face: Hsla, words: Hsla, line: Hsla, over: Hsla| Coat { base: block(face, words, line).shadow(vec![hard(line, DROP, 0.)]), over: s().bg(over), down: sunk(), ..Default::default() };
        match k {
            Key::Fill(n) => { let c = orange(l, n); let words = if n == "accent" { l.c("on-accent") } else { paper }; let mut c = up(c, words, ink, mix(c, paper, 0.22)); c.base = c.base.font_weight(FontWeight::BOLD); c }
            Key::Plain => up(paper, ink, ink, l.c("raise")),
            Key::Danger => up(paper, l.c("bad"), l.c("bad"), mix(paper, l.c("bad"), 0.12)),
            // its menu is open: held down
            Key::Open => Coat { base: block(l.c("bg"), ink, ink), ..Default::default() },
            // the tool in hand, and what a screen letters in ink of its own: marked, and held down
            Key::On => Coat { base: block(marker(l), ink, ink).font_weight(FontWeight::SEMIBOLD), over: s().bg(mix(marker(l), paper, 0.35)), icon: Some("text"), ..Default::default() }, // i18n-ok: ids
            Key::Segment(true) | Key::Choice(true) => Coat { base: block(ink, paper, ink).font_weight(FontWeight::SEMIBOLD), over: s().bg(mix(ink, paper, 0.16)), icon: Some("view"), ..Default::default() }, // i18n-ok: ids
            Key::Quiet => Coat { base: block(clear, l.c("dim"), clear), over: s().bg(paper).border_color(ink), down: s().bg(l.c("bg")), ..Default::default() },
            Key::Segment(false) => Coat { base: block(clear, l.c("dim"), clear), over: s().bg(l.c("raise")), ..Default::default() },
            Key::Choice(false) => Coat { base: block(clear, l.c("dim"), l.c("rail-rule")), over: s().bg(paper).border_color(ink), down: s().bg(l.c("bg")), ..Default::default() },
        }
    }
    /// A field to write in: brighter paper, thinly ruled.
    fn well(&self, l: &Look) -> StyleRefinement { s().bg(l.c("view")).border_1().border_color(l.c("rail-rule")) }
    fn track(&self, l: &Look) -> StyleRefinement { s().bg(l.c("view")).border(px(PEN)).border_color(l.c("text")) }
    fn ground(&self, l: &Look, g: Ground) -> Background {
        let ink = l.c("text");
        match g {
            Ground::Window | Ground::Menus => l.c("bg").into(),
            // the row of cards stands on a heavy line, which the shown one breaks
            Ground::Strip => split(180., l.c("bg"), ink, 0.95),
            Ground::Section => split(180., l.c("raise"), ink, 0.945),
            Ground::Shelf => l.c("raise").into(),
            Ground::Tools | Ground::Panel => l.c("panel").into(),
        }
    }
    /// Gone over with a marker, a block of ink at its start.
    fn chosen(&self, l: &Look) -> Background { split(90., l.c("text"), marker(l), 0.018) }
    fn tab(&self, l: &Look, on: bool, first: bool) -> Coat {
        let (ink, dim) = (l.c("text"), l.c("dim")); let base = StyleRefinement { align_self: Some(AlignSelf::FlexEnd), ..theme::heads(s()) }.h(relative(if on { 0.9 } else { 0.8 })).ml(px(if first { 6. } else { 0. }));
        if on { Coat { base: base.text_color(ink).font_weight(FontWeight::BOLD), marks: vec![card(l.c("panel"), ink, PEN, false)], ..Default::default() } }
        else { Coat { base: base.text_color(dim), over: s().h(relative(0.9)), marks: vec![card(l.c("raise"), l.c("dim"), 1., true)], icon: Some("dim"), ..Default::default() } } // i18n-ok: ids
    }
    fn strip(&self) -> (f32, f32) { (30., 2.) }
    /// A sheet on the desk: the outline lies outside, where nothing in the panel can cover it.
    fn panel(&self, l: &Look) -> Coat { Coat { base: s().shadow(vec![hard(l.c("text"), 0., PEN)]), ..Default::default() } }
    fn sheet(&self, l: &Look) -> StyleRefinement { s().bg(l.c("panel")).border(px(PEN)).border_color(l.c("text")).shadow(vec![hard(l.c("text"), 4., 0.)]) }
    /// A bar of ink with paper lettering.
    fn section(&self, l: &Look) -> Coat { Coat { base: s().bg(l.c("text")).text_color(l.c("view")).border_color(l.c("text")), ..Default::default() } }
    /// Two fields, a block in one of them; on: the whole reversed.
    fn switch(&self, l: &Look, on: bool) -> Option<Div> {
        let k = crate::scale::s().max(1.); let (ink, paper) = (l.c("text"), l.c("view"));
        Some(div().flex_none().w(px(switch_w())).h(px(18. * k)).flex().border(px(PEN)).border_color(ink).bg(if on { ink } else { paper }).when(on, |d| d.justify_end().p(px(1.)))
            .hover(move |s| s.bg(if on { mix(ink, paper, 0.2) } else { mix(paper, ink, 0.1) }))
            .child(div().flex_none().w(relative(0.46)).h_full().map(|d| if on { d.bg(paper) } else { d.bg(l.c("line")).border_r(px(PEN)).border_color(ink) })))
    }
    /// A box with an X stamped in it, its arms a little past the line.
    fn tick(&self, l: &Look, on: bool) -> Option<Div> {
        let (ink, over) = (l.c("text"), l.c("raise"));
        Some(div().flex_none().size(tpx(15.)).relative().bg(l.c("view")).border(px(PEN)).border_color(ink).hover(move |s| s.bg(over)).when(on, |d| d.child(shape(move |b, w| {
            let (m, n) = (px(1.5), px(2.)); let mut p = PathBuilder::stroke(px(2.6));
            p.move_to(point(b.left() + m, b.top() + n)); p.line_to(point(b.right() - m, b.bottom() - m)); p.move_to(point(b.right() - n, b.top() + m)); p.line_to(point(b.left() + m, b.bottom() - n));
            if let Ok(p) = p.build() { w.paint_path(p, ink); }
        }))))
    }
    /// A ruler: as far as it goes it is filled and underlined, with a block of ink to take hold of.
    fn slide(&self, l: &Look, part: f32, fill: Background) -> Option<Div> {
        let ink = l.c("text");
        Some(div().h(tpx(22.)).relative().overflow_hidden().bg(l.c("view")).border(px(PEN)).border_color(ink).child(div().absolute().left_0().top_0().bottom_0().w(relative(part)).min_w(px(5.)).bg(fill).child(div().absolute().left_0().right_0().bottom_0().h(px(3.)).bg(ink)).child(div().absolute().right_0().top_0().bottom_0().w(px(5.)).bg(ink))))
    }
}
