//! Soft: no lines at all. Cards float on a dark ground, things to press are pills lying on their own shadow, what can be read or set is a hollow.
//! The action is orange running into coral; what is on turns the tones round, a cream pill with dark lettering.
use super::*;
pub(super) struct Kit;

const CARD: f32 = 14.; // a panel's corners
const PILL: f32 = 15.; // everything up to 30 px tall is round-ended, what is taller is a soft box
const STRIP: f32 = 34.; const LOZENGE: f32 = 24.; const SIDE: f32 = 5.;

fn s() -> StyleRefinement { StyleRefinement::default() }
/// `blur` is what the shader takes for its spread of tones: nothing is drawn at 0.
fn drop(y: f32, blur: f32, spread: f32, color: Hsla) -> BoxShadow { BoxShadow { color, offset: point(px(0.), px(y)), blur_radius: px(blur), spread_radius: px(spread) } }
fn black(a: f32) -> Hsla { hsla(0., 0., 0., a) }
/// `h` lighter (or darker) by this much.
fn up(mut h: Hsla, by: f32) -> Hsla { h.l = (h.l + by).clamp(0., 1.); h }
/// The warm light tone of what is on.
fn cream(l: &Look) -> Hsla { mix(l.c("accent"), hsla(0.09, 1., 0.97, 1.), 0.76) }
fn oval(w: &mut Window, b: Bounds<Pixels>, r: Pixels, bg: impl Into<Background>) { w.paint_quad(quad(b, Corners::all(r), bg, Edges::all(px(0.)), transparent_black(), BorderStyle::default())) }
/// A matte pill in tone `a`: lit a little from above, a thin light on its shoulder, its shadow under it.
fn pill(l: &Look, a: Hsla, ink: &str) -> Coat {
    let rest = vec![drop(2., 4., -1., black(0.42)), drop(1., 1., 0., black(0.2))];
    let lift = vec![drop(5., 8., -1., black(0.55)), drop(1., 2., 0., black(0.24))];
    Coat { base: s().bg(l.grad(up(a, 0.032), up(a, -0.012))).text_color(l.c(ink)).rounded(px(PILL)).shadow(rest),
        over: s().bg(l.grad(up(a, 0.085), up(a, 0.035))).shadow(lift), down: s().bg(l.grad(up(a, -0.05), up(a, -0.02))).shadow(vec![drop(0., 1., 0., black(0.3))]), ..Default::default() }
}
/// The four corners of a card taken off in the ground's tone: what is in it is clipped to a rectangle.
fn corners(b: Bounds<Pixels>, w: &mut Window, r: Pixels, ground: Hsla) {
    let (x0, y0, x1, y1) = (b.left(), b.top(), b.right(), b.bottom());
    for (c, from, to) in [(point(x0, y0), point(x0 + r, y0), point(x0, y0 + r)), (point(x0, y1), point(x0, y1 - r), point(x0 + r, y1)), (point(x1, y1), point(x1 - r, y1), point(x1, y1 - r)), (point(x1, y0), point(x1, y0 + r), point(x1 - r, y0))] {
        let mut p = PathBuilder::fill(); p.move_to(c); p.line_to(from); p.arc_to(point(r, r), px(0.), false, false, to); p.line_to(c); p.close();
        if let Ok(p) = p.build() { w.paint_path(p, ground); }
    }
}

impl Paint for Kit {
    fn key(&self, l: &Look, k: Key) -> Coat {
        let on = || Coat { icon: Some("on-accent"), base: pill(l, cream(l), "on-accent").base.font_weight(FontWeight::SEMIBOLD), ..pill(l, cream(l), "on-accent") }; // i18n-ok: ids
        match k {
            Key::Fill(n) => {
                let a = l.c(n); let mut b = a; b.h = (a.h - 0.062).rem_euclid(1.); b.l = (a.l + 0.05).min(0.72); if n != "accent" { b = up(a, -0.05); } // i18n-ok: ids
                let run = |by: f32| linear_gradient(100., linear_color_stop(up(a, by + 0.02), 0.), linear_color_stop(up(b, by), 1.)); let glow = |y: f32, r: f32, o: f32| vec![drop(y, r, -2., mix(a, b, 0.6).opacity(o)), drop(1., 3., 0., black(0.3))];
                Coat { base: s().bg(run(0.)).text_color(l.c("on-accent")).font_weight(FontWeight::SEMIBOLD).rounded(px(PILL)).shadow(glow(3., 10., 0.34)), over: s().bg(run(0.05)).shadow(glow(5., 16., 0.5)), down: s().bg(run(-0.06)).shadow(glow(0., 3., 0.2)), icon: Some("on-accent"), ..Default::default() } // i18n-ok: ids
            }
            Key::On | Key::Choice(true) => on(),
            // in its track: the pill alone, nearly no shadow
            Key::Segment(true) => { let mut c = on(); c.base = c.base.shadow(vec![drop(1., 4., 0., black(0.4))]); c }
            Key::Segment(false) => Coat { base: s().text_color(l.c("dim")).rounded(px(PILL)), over: s().text_color(l.c("text")).bg(l.c("raise").opacity(0.7)), ..Default::default() },
            Key::Choice(false) => { let a = mix(l.c("panel"), l.c("raise"), 0.6); Coat { base: s().bg(a).text_color(l.c("dim")).rounded(px(PILL)), over: s().bg(up(a, 0.06)).text_color(l.c("text")), down: s().bg(up(a, -0.05)), ..Default::default() } }
            Key::Quiet => Coat { base: s().text_color(l.c("dim")).rounded(px(PILL)), over: s().bg(l.c("raise")).text_color(l.c("text")), down: s().bg(l.c("view")), ..Default::default() },
            Key::Danger => pill(l, mix(l.c("raise"), l.c("bad"), 0.1), "bad"),
            Key::Open => pill(l, mix(l.c("raise"), cream(l), 0.2), "text"),
            Key::Plain => pill(l, up(l.c("raise"), 0.012), "text"),
        }
    }
    // darker at its top, where the edge would throw its shade, and a breath of light on its lower lip
    fn well(&self, l: &Look) -> StyleRefinement { let v = l.c("view"); s().bg(l.grad(up(v, -0.022), up(v, 0.014))).rounded(px(14.)).shadow(vec![drop(1., 0.5, 0., up(l.c("panel"), 0.05))]) }
    fn track(&self, l: &Look) -> StyleRefinement { self.well(l).p(px(2.)).gap(px(2.)) }
    fn ground(&self, l: &Look, g: Ground) -> Background {
        match g {
            Ground::Window => l.c("bg").into(),
            // one deck over the cards: just the tone of the line the caller draws between the two bars, so that there is none
            Ground::Menus | Ground::Tools => mix(l.c("rule"), l.shade("panel", 0.1), l.st().depth * 2.).into(),
            Ground::Strip => transparent_black().into(),
            _ => l.c("panel").into(),
        }
    }
    fn chosen(&self, l: &Look) -> Background { let (g, a) = (l.c("panel"), cream(l)); linear_gradient(90., linear_color_stop(mix(g, a, 0.3), 0.), linear_color_stop(mix(g, a, 0.1), 1.)) }
    /// The row is a sunken capsule that the first tab draws (the row's own ground lies under the card's corners), the shown tab a lozenge lying in it.
    fn tab(&self, l: &Look, on: bool, first: bool) -> Coat {
        let base = s().h(relative(LOZENGE / STRIP)).my(px((STRIP - LOZENGE) / 2.)).mr(px(SIDE + 2.)).rounded(px(PILL)); let base = if first { base.ml(px(SIDE + 2.)) } else { base };
        let (lo, hi) = (up(l.c("view"), -0.022), up(l.c("view"), 0.014)); let lip = up(l.c("panel"), 0.035);
        let groove = first.then(|| shape(move |b, w| {
            let end = w.content_mask().bounds.right() - px(SIDE); let t = Bounds::from_corners(point(b.left() - px(2.), b.top() - px(2.)), point(end, b.bottom() + px(2.))); let r = t.size.height / 2.;
            oval(w, t + point(px(0.), px(1.)), r, lip); oval(w, t, r, linear_gradient(180., linear_color_stop(lo, 0.), linear_color_stop(hi, 1.)));
        }));
        // its face is painted after the groove, which else would lie over it
        let face = up(l.c("raise"), 0.06); let lozenge = on.then(|| shape(move |b, w| {
            let r = b.size.height / 2.; w.paint_shadows(b, Corners::all(r), &[drop(2., 3., 0., black(0.5))]);
            oval(w, b, r, linear_gradient(180., linear_color_stop(up(face, 0.03), 0.), linear_color_stop(up(face, -0.02), 1.)));
        }));
        let mut c = if on { Coat { base: base.text_color(l.c("text")).font_weight(FontWeight::SEMIBOLD), icon: Some("accent"), ..Default::default() } } // i18n-ok: ids
            else { Coat { base: base.text_color(l.c("dim")), over: s().text_color(l.c("text")).bg(l.c("raise").opacity(0.45)), icon: Some("faint"), ..Default::default() } }; // i18n-ok: ids
        c.marks.extend(groove); c.marks.extend(lozenge); c
    }
    fn strip(&self) -> (f32, f32) { (STRIP, 0.) }
    fn panel(&self, l: &Look) -> Coat {
        let g = l.c("bg"); // the first shadow is a rim of the ground itself: a loose panel keeps its moat, and the square frame it is given is hidden
        Coat { base: s().rounded(px(CARD)).shadow(vec![drop(0., 0.5, 5.5, g), drop(4., 9., -1., black(0.5))]), marks: vec![shape(move |b, w| corners(b, w, px(CARD), g))], ..Default::default() }
    }
    fn sheet(&self, l: &Look) -> StyleRefinement { let a = mix(l.c("panel"), l.c("raise"), 0.45); s().bg(l.grad(up(a, 0.012), a)).p(px(6.)).rounded(px(CARD)).shadow(vec![drop(10., 18., -4., black(0.6)), drop(2., 5., 0., black(0.34))]) }
    fn section(&self, l: &Look) -> Coat { Coat { base: s().border_color(transparent_black()).text_color(l.c("dim")), ..Default::default() } }
    fn switch(&self, l: &Look, on: bool) -> Option<Div> {
        let k = crate::scale::s().max(1.); let d = div().flex_none().w(px(switch_w())).h(px(20. * k)).p(px(3. * k)).flex().items_center().rounded_full(); let knob = div().flex_none().size(px(14. * k)).rounded_full();
        Some(if on { let a = cream(l); d.justify_end().bg(l.grad(up(a, 0.02), up(a, -0.04))).child(knob.bg(l.c("on-accent"))) }
            else { let mut d = d; d.style().refine(&self.well(l)); let n = mix(l.c("raise"), l.c("dim"), 0.4); d.rounded_full().hover(|x| x.bg(l.c("raise"))).child(knob.bg(l.grad(up(n, 0.05), n)).shadow(vec![drop(1., 3., 0., black(0.5))])) })
    }
    fn tick(&self, l: &Look, on: bool) -> Option<Div> {
        let mut d = div().flex_none().size(tpx(16.)).flex().items_center().justify_center();
        if on { return Some(d.rounded(px(5.)).bg(cream(l)).child(l.ic("check", 12., "on-accent"))) } // i18n-ok: ids
        d.style().refine(&self.well(l)); Some(d.rounded(px(5.)).hover(|x| x.bg(l.c("raise"))))
    }
    /// A thick round bar with a round thumb; the thumb is of a middle tone, as the number may lie over it.
    fn slide(&self, l: &Look, part: f32, fill: Background) -> Option<Div> {
        let c = cream(l); let bar = if fill == self.chosen(l) { linear_gradient(90., linear_color_stop(mix(l.c("panel"), c, 0.1), 0.), linear_color_stop(mix(l.c("panel"), c, 0.3), 1.)) } else { fill };
        let knob = mix(l.c("raise"), c, 0.34); let mut d = div(); d.style().refine(&self.well(l));
        Some(d.h(tpx(22.)).relative().rounded_full().child(shape(move |b, w| {
            let r = b.size.height / 2.; let x = b.left() + r + (b.size.width - r * 2.).max(px(0.)) * part; let i = px(2.); let y = b.center().y;
            oval(w, Bounds::from_corners(b.origin + point(i, i), point(x + r - i, b.bottom() - i)), r - i, bar);
            let at = |q: Pixels, dy: f32| Bounds::from_corners(point(x - q, y - q + px(dy)), point(x + q, y + q + px(dy)));
            oval(w, at(r - i + px(0.5), 1.), r, black(0.35)); oval(w, at(r - i, 0.), r, linear_gradient(180., linear_color_stop(up(knob, 0.07), 0.), linear_color_stop(knob, 1.)));
        })))
    }
}
