//! Drawn, not built: every surface is one ground, and what stands on it is line work. A button is four corner brackets that close into a box
//! under the mouse; what is on is hatched; the one action is the only solid shape, with two corners cut. The tab on show is a callout: the line
//! of its row runs round it in one stroke and leaves the panel open under it.
use super::*;
use std::cell::Cell;
pub(super) struct Kit;

// Where the tab on show was painted, for its panel: the panel is painted after its row of tabs and draws the whole line itself.
thread_local! { static SHOWN: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) }; }

/// A pen that draws on whole device pixels: straight runs are rectangles, only slants are paths.
struct Pen<'a> { w: &'a mut Window, f: f32, t: f32 }
impl<'a> Pen<'a> {
    fn new(w: &'a mut Window) -> Self { let f = w.scale_factor(); Pen { w, f, t: f.round().max(1.) / f } }
    fn at(&self, v: f32) -> f32 { (v * self.f).round() / self.f }
    /// Left, top, right, bottom of a box, on the grid.
    fn edges(&self, b: Bounds<Pixels>) -> (f32, f32, f32, f32) { (self.at(f32::from(b.left())), self.at(f32::from(b.top())), self.at(f32::from(b.right())), self.at(f32::from(b.bottom()))) }
    fn block(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Hsla) { let (a, b) = (point(px(self.at(x0)), px(self.at(y0))), point(px(self.at(x1)), px(self.at(y1)))); if b.x > a.x && b.y > a.y { self.w.paint_quad(gpui::fill(Bounds::from_corners(a, b), c)); } }
    fn across(&mut self, x0: f32, x1: f32, y: f32, c: Hsla) { let t = self.t; self.block(x0, y, x1, y + t, c); }
    fn down(&mut self, x: f32, y0: f32, y1: f32, c: Hsla) { let t = self.t; self.block(x, y0, x + t, y1, c); }
    fn poly(&mut self, p: &[(f32, f32)], c: Hsla) {
        let mut b = PathBuilder::fill(); for (n, (x, y)) in p.iter().enumerate() { let q = point(px(*x), px(*y)); if n == 0 { b.move_to(q) } else { b.line_to(q) } } b.close();
        if let Ok(p) = b.build() { self.w.paint_path(p, c); }
    }
    /// Four corners of a box, each arm `n` long.
    fn corners(&mut self, b: Bounds<Pixels>, n: f32, c: Hsla) {
        let (x0, y0, x1, y1) = self.edges(b); let t = self.t; let n = self.at(n.min((x1 - x0) * 0.4).min((y1 - y0) * 0.4));
        for y in [y0, y1 - t] { self.across(x0, x0 + n, y, c); self.across(x1 - n, x1, y, c); }
        for x in [x0, x1 - t] { self.down(x, y0 + t, y0 + n, c); self.down(x, y1 - n, y1 - t, c); }
    }
    /// The first and the last corner of a box filled in.
    fn wedges(&mut self, b: Bounds<Pixels>, n: f32, c: Hsla) {
        let (x0, y0, x1, y1) = self.edges(b); let n = self.at(n.min((y1 - y0) * 0.35));
        self.poly(&[(x0, y0), (x0 + n, y0), (x0, y0 + n)], c); self.poly(&[(x1, y1), (x1 - n, y1), (x1, y1 - n)], c);
    }
}
// (A style's text settings are put on whole: one with a text colour alone would lose the size and typeface. So hovering changes grounds and edges only.)
fn s() -> StyleRefinement { StyleRefinement::default() }
fn brackets(c: Hsla) -> AnyElement { shape(move |b, w| Pen::new(w).corners(b, 6., c)) }
fn hatch(c: Hsla, a: f32) -> Background { pattern_slash(c.opacity(a), 1.5, 5.) }
/// The line things stand out with, brighter than the one between panels.
fn ink(l: &Look) -> Hsla { mix(l.c("line"), l.c("text"), 0.42) }

impl Paint for Kit {
    fn key(&self, l: &Look, k: Key) -> Coat {
        let (a, text, clear) = (l.c("accent"), l.c("text"), transparent_black());
        // brackets in one colour, words in another; the box closes under the mouse and fills while pressed
        let open = |line: Hsla, word: Hsla, face: Hsla| Coat { base: s().bg(face).border_1().border_color(clear).text_color(word), over: s().bg(line.opacity(0.18)).border_color(line), down: s().bg(line.opacity(0.42)), marks: vec![brackets(line)], icon: None };
        match k {
            Key::Fill(n) => {
                let c = l.c(n); let word = if c.l < 0.38 { text } else { l.c("on-accent") }; let lit = mix(c, white(), 0.22);
                Coat { base: s().text_color(word).font_weight(FontWeight::BOLD), over: s().border_color(clear), down: s().opacity(0.7), icon: None, marks: vec![shape(move |b, w| {
                    let c = if b.contains(&w.mouse_position()) { lit } else { c }; let mut p = Pen::new(w); let (x0, y0, x1, y1) = p.edges(b); let n = p.at(((y1 - y0) * 0.34).min(9.));
                    p.poly(&[(x0 + n, y0), (x1, y0), (x1, y1 - n), (x1 - n, y1), (x0, y1), (x0, y0 + n)], c);
                })] }
            }
            Key::On | Key::Segment(true) | Key::Choice(true) => Coat { base: s().bg(hatch(a, 0.46)).border_1().border_color(a).text_color(text), over: s().bg(hatch(a, 0.7)), down: s().bg(a.opacity(0.4)), marks: vec![shape(move |b, w| Pen::new(w).wedges(b, 6., a))], icon: Some("accent") }, // i18n-ok: ids
            Key::Open => open(a, text, a.opacity(0.12)),
            Key::Danger => open(l.c("bad"), l.c("bad"), clear),
            Key::Choice(false) => open(mix(l.c("line"), text, 0.2), l.c("dim"), clear),
            Key::Quiet | Key::Segment(false) => Coat { base: s().border_1().border_color(clear).text_color(l.c("dim")), over: s().bg(ink(l).opacity(0.18)), down: s().bg(ink(l).opacity(0.4)), ..Default::default() },
            Key::Plain => open(ink(l), text, clear),
        }
    }
    /// A line to write on, with a stop at each end. The stops are the sides of a box behind the field: its own ground ends short of the bottom.
    fn well(&self, l: &Look) -> StyleRefinement {
        let (v, c) = (l.c("view"), ink(l)); let under = |color: Hsla, spread: f32| BoxShadow { color, offset: point(px(0.), px(0.)), blur_radius: px(0.05), spread_radius: px(spread) };
        s().bg(linear_gradient(180., linear_color_stop(v, 0.74), linear_color_stop(v.opacity(0.), 0.741))).border_b_1().border_color(c).shadow(vec![under(c, 0.), under(v, -1.)])
    }
    fn track(&self, l: &Look) -> StyleRefinement { s().border_1().border_color(l.c("line")).p(px(2.)).gap(px(2.)) }
    fn ground(&self, l: &Look, g: Ground) -> Background { l.c(match g { Ground::Window => "line", Ground::Menus => "bg", _ => "panel" }).into() } // i18n-ok: ids
    fn chosen(&self, l: &Look) -> Background { hatch(l.c("accent"), 0.5) }
    fn tab(&self, l: &Look, on: bool, first: bool) -> Coat {
        // (fixed-width letters are wide: smaller, and closer together, so two tabs still fit a narrow panel)
        let base = theme::heads(s()).text_size(tpx(12.)).pl(px(8.)).pr(px(6.)).gap(px(5.)).text_color(l.c(if on { "text" } else { "dim" })); let base = if first { base.ml(px(9.)) } else { base };
        if on { Coat { base: base.mr(px(12.)).font_weight(FontWeight::BOLD), marks: vec![shape(|b, _| SHOWN.set(Some(b)))], icon: Some("accent"), ..Default::default() } } // i18n-ok: ids
        else { Coat { base, over: s().bg(ink(l).opacity(0.13)), icon: Some("dim"), ..Default::default() } } // i18n-ok: ids
    }
    fn strip(&self) -> (f32, f32) { (31., 0.) }
    fn panel(&self, l: &Look) -> Coat {
        let (line, tick, a) = (ink(l), mix(l.c("line"), l.c("text"), 0.6), l.c("accent"));
        Coat { marks: vec![shape(move |b, w| {
            let mut p = Pen::new(w);
            if let Some(t) = SHOWN.take().filter(|t| b.contains(&t.center())) {
                let (x0, _, x1, _) = p.edges(b); let (l0, t0, r0, foot) = p.edges(t); let (top, base, k) = (t0 + 3., foot - p.t, p.t);
                let (top, r0) = (p.at(top), p.at(r0 - 4.)); let end = r0 + (base - top);
                p.across(x0, l0 + k, base, line); p.down(l0, top, base, line); p.across(l0, r0 + k, top, line);
                p.poly(&[(r0, top), (r0 + k * 1.5, top), (end + k * 1.5, base + k), (end, base + k)], line); p.across(end, x1, base, line);
                p.poly(&[(l0, top), (l0 + 7., top), (l0, top + 7.)], a);
            }
            let q = b.inset(px(2.)); p.corners(q, 6., tick);
        })], ..Default::default() }
    }
    /// A sheet laid on the drawing: a line, a margin, and a second line round it.
    fn sheet(&self, l: &Look) -> StyleRefinement {
        let ring = |color: Hsla, spread: f32, blur: f32| BoxShadow { color, offset: point(px(0.), px(0.)), blur_radius: px(blur), spread_radius: px(spread) };
        s().bg(l.c("bg")).border_1().border_color(ink(l)).shadow(vec![ring(hsla(0., 0., 0., 0.6), 6., 18.), ring(l.c("line"), 4., 0.05), ring(l.c("bg"), 3., 0.05)])
    }
    /// The name breaks a rule that runs on to the far edge; a count or note stands before it, as an item's number does.
    fn section(&self, l: &Look) -> Coat {
        let c = l.c("line"); let stub = ink(l);
        Coat { base: s().flex_row_reverse().gap(px(8.)).border_t_0(), marks: vec![div().flex_1().h_full().relative().child(shape(move |b, w| {
            let mut p = Pen::new(w); let (x0, y0, x1, y1) = p.edges(b); let y = p.at((y0 + y1) / 2.); p.across(x0, x1, y, c); p.down(x1 - p.t, y - 3., y + 4., stub);
        })).into_any_element(), div().absolute().left_0().top_0().bottom_0().w(px(6.)).child(shape(move |b, w| { let mut p = Pen::new(w); let (x0, y0, x1, y1) = p.edges(b); p.across(x0, x1, (y0 + y1) / 2., c); })).into_any_element()], ..Default::default() }
    }
    fn switch(&self, l: &Look, on: bool) -> Option<Div> {
        let k = crate::scale::s().max(1.); let (a, c) = (l.c("accent"), if on { l.c("accent") } else { ink(l) }); let d = div().relative().flex_none().w(px(switch_w())).h(px(18. * k)).border_1().border_color(c);
        Some(d.when(on, |d| d.bg(hatch(a, 0.45))).child(shape(move |b, w| {
            let mut p = Pen::new(w); let (x0, y0, x1, y1) = p.edges(b); let n = y1 - y0 - 4.;
            // off: only the outline of the knob
            let (a0, a1) = if on { (x1 - 2. - n, x1 - 2.) } else { (x0 + 2., x0 + 2. + n) }; let (a0, a1, t) = (p.at(a0), p.at(a1), p.t);
            if on { p.block(a0, y0 + 2., a1, y1 - 2., a); } else { for y in [y0 + 2., y1 - 2. - t] { p.across(a0, a1, y, c); } for x in [a0, a1 - t] { p.down(x, y0 + 2., y1 - 2., c); } }
        })))
    }
    fn tick(&self, l: &Look, on: bool) -> Option<Div> {
        let c = if on { l.c("accent") } else { ink(l) }; let d = div().relative().flex_none().size(tpx(15.)).flex().items_center().justify_center().border_1().border_color(c);
        Some(if on { d.bg(hatch(c, 0.4)).child(l.ic("check", 11., "text")) } else { d.hover(move |s| s.bg(c.opacity(0.2))) }) // i18n-ok: ids
    }
    /// A gauge: hatched as far as it is, a needle with a head there, and a scale along its foot.
    fn slide(&self, l: &Look, part: f32, fill: Background) -> Option<Div> {
        let (a, c) = (l.c("accent"), ink(l)); let faint = l.c("line");
        Some(div().relative().h(tpx(22.)).bg(l.c("view")).child(div().absolute().left_0().top_0().bottom_0().w(relative(part)).bg(fill)).child(shape(move |b, w| {
            let mut p = Pen::new(w); let (x0, y0, x1, y1) = p.edges(b); let k = p.t; let wide = x1 - x0 - k; p.across(x0, x1, y1 - k, c);
            for n in 0..=10 { let end = n % 5 == 0; p.down(p.at(x0 + wide * n as f32 / 10.), y1 - if end { 6. } else { 4. }, y1 - k, if end { c } else { faint }); }
            let x = p.at((x0 + wide * part).clamp(x0 + 1., x1 - 2.)); p.block(x, y0, x + 2., y1, a); p.poly(&[(x - 4., y0), (x + 6., y0), (x + 1., y0 + 5.)], a);
        })))
    }
}
