//! An instrument panel: milled plates on a dark chassis, keys that travel, tabs that stand up like dividers, levers and faders.
//! A key is a lighter face on a darker side. Its side is the thick lower border; pressed, the thickness goes to the top, so face and words move down.
use super::*;
pub(super) struct Kit;

const SLANT: f32 = 9.;
fn s() -> StyleRefinement { StyleRefinement::default() }
fn black(a: f32) -> Hsla { hsla(0., 0., 0., a) }
fn white(a: f32) -> Hsla { hsla(0., 0., 1., a) }
fn cast(color: Hsla, y: f32, blur: f32, spread: f32) -> BoxShadow { BoxShadow { color, offset: point(px(0.), px(y)), blur_radius: px(blur), spread_radius: px(spread) } }
/// A filled outline, in px from the box's top left.
fn poly(w: &mut Window, b: Bounds<Pixels>, pts: &[(f32, f32)], c: impl Into<Background>) {
    let mut p = PathBuilder::fill(); for (n, (x, y)) in pts.iter().enumerate() { let q = b.origin + point(px(*x), px(*y)); if n == 0 { p.move_to(q) } else { p.line_to(q) } }
    p.close(); if let Ok(p) = p.build() { w.paint_path(p, c); }
}
fn line(w: &mut Window, b: Bounds<Pixels>, pts: &[(f32, f32)], c: Hsla) {
    let mut p = PathBuilder::stroke(px(1.)); for (n, (x, y)) in pts.iter().enumerate() { let q = b.origin + point(px(*x), px(*y)); if n == 0 { p.move_to(q) } else { p.line_to(q) } }
    if let Ok(p) = p.build() { w.paint_path(p, c); }
}
fn slab(w: &mut Window, b: Bounds<Pixels>, (x, y, ww, h): (f32, f32, f32, f32), r: f32, c: impl Into<Background>) {
    w.paint_quad(gpui::fill(Bounds::new(b.origin + point(px(x), px(y)), size(px(ww), px(h))), c).corner_radii(px(r)));
}
fn dot(w: &mut Window, b: Bounds<Pixels>, x: f32, y: f32, r: f32, c: impl Into<Background>) { slab(w, b, (x - r, y - r, 2. * r, 2. * r), r, c) }

/// A key standing up: `face` on a side of `side`.
fn cap(l: &Look, face: Hsla, side: Hsla) -> Coat {
    let up = |f: Hsla| l.grad(mix(f, white(1.), 0.07), mix(f, black(1.), 0.05)); let hot = mix(face, white(1.), 0.1);
    Coat {
        base: s().bg(up(face)).border_1().border_b(px(4.)).border_color(side).rounded(l.r(4.)).shadow(vec![cast(black(0.45), 1., 1.5, 0.)]),
        over: s().bg(up(hot)),
        down: s().bg(l.grad(mix(face, black(1.), 0.1), face)).border_t(px(4.)).border_b(px(1.)).shadow(vec![]),
        marks: vec![div().absolute().top_0().left(l.r(3.)).right(l.r(3.)).h(px(1.)).bg(mix(face, white(1.), 0.3)).into_any_element()], ..Default::default()
    }
}
/// A key that stays down, its lamp lit.
fn sunk(l: &Look) -> Coat {
    let (a, face) = (l.c("accent"), mix(l.c("view"), l.c("panel"), 0.45)); let glow = |t: f32| l.grad(mix(face, white(1.), t), mix(mix(face, a, 0.27), white(1.), t));
    let lamp = div().absolute().left_0().right_0().bottom_0().flex().justify_center().child(div().w(relative(0.56)).max_w(px(26.)).h(px(2.5)).rounded(px(1.25)).bg(mix(a, white(1.), 0.2)).shadow(vec![cast(a.opacity(0.75), 0., 5., 0.5)]));
    Coat {
        base: s().bg(glow(0.)).border_1().border_t(px(3.)).border_color(l.c("line")).rounded(l.r(4.)).text_color(l.c("text")).shadow(vec![cast(white(0.13), 1., 0., 0.)]),
        over: s().bg(glow(0.06)), down: s().opacity(0.85), marks: vec![lamp.into_any_element()], icon: Some("accent"), // i18n-ok: ids
    }
}

impl Paint for Kit {
    fn key(&self, l: &Look, k: Key) -> Coat {
        let (raise, view) = (l.c("raise"), l.c("view")); let side = mix(raise, black(1.), 0.66);
        match k {
            Key::Fill(n) => { let f = l.c(n); let mut c = cap(l, f, mix(f, black(1.), 0.56)); c.base = c.base.text_color(l.c("on-accent")).font_weight(FontWeight::BOLD); c.icon = Some("on-accent"); c } // i18n-ok: ids
            Key::On | Key::Segment(true) | Key::Choice(true) => sunk(l),
            Key::Plain => { let mut c = cap(l, raise, side); c.base = c.base.text_color(l.c("text")); c }
            Key::Segment(false) | Key::Choice(false) => { let mut c = cap(l, mix(raise, l.c("panel"), 0.35), side); c.base = c.base.text_color(l.c("dim")); c.over = c.over.text_color(l.c("text")); c }
            Key::Danger => { let f = mix(l.c("panel"), hsla(0., 0.75, 0.2, 1.), 0.6); let mut c = cap(l, f, mix(f, black(1.), 0.5)); c.base = c.base.text_color(l.c("bad")); c }
            // half way down, its side lit
            Key::Open => { let mut c = cap(l, mix(raise, white(1.), 0.06), mix(l.c("accent"), black(1.), 0.25)); c.base = c.base.text_color(l.c("text")).border_t(px(2.)).border_b(px(3.)); c }
            Key::Quiet => {
                let mut c = cap(l, raise, side); c.marks.clear();
                c.base = s().bg(transparent_black()).border_1().border_b(px(4.)).border_color(transparent_black()).rounded(l.r(4.)).text_color(l.c("dim"));
                c.over = c.over.border_color(side).text_color(l.c("text")); c
            }
        }
    }
    /// Milled into the plate: dark, deepest under its upper edge, the lower edge catching the light.
    fn well(&self, l: &Look) -> StyleRefinement {
        let v = l.c("view"); s().bg(l.grad(mix(v, black(1.), 0.3), mix(v, l.c("panel"), 0.12))).border_1().border_color(mix(l.c("line"), black(1.), 0.3)).rounded(l.r(4.)).shadow(vec![cast(white(0.15), 1., 0., 0.)])
    }
    fn track(&self, l: &Look) -> StyleRefinement { self.well(l).p(px(2.)).gap(px(2.)) }
    fn ground(&self, l: &Look, g: Ground) -> Background {
        let (bg, p) = (l.c("bg"), l.c("panel"));
        match g {
            Ground::Window | Ground::Strip => bg.into(),
            Ground::Menus => l.grad(mix(p, bg, 0.35), mix(p, bg, 0.5)),
            Ground::Section => l.grad(mix(p, l.c("raise"), 0.55), mix(p, l.c("raise"), 0.3)),
            Ground::Shelf => mix(p, bg, 0.35).into(),
            Ground::Tools | Ground::Panel => p.into(),
        }
    }
    /// Sunk, with a lamp at its left end (two stops at one place make a hard edge).
    fn chosen(&self, l: &Look) -> Background {
        let a = l.c("accent"); linear_gradient(90., linear_color_stop(a, 0.014), linear_color_stop(mix(l.c("view"), a, 0.2), 0.0145))
    }
    /// Dividers one behind the other: each leans to the right and tucks under the one on its left; the one on show leans both ways and stands before both.
    fn tab(&self, l: &Look, on: bool, first: bool) -> Coat {
        let (p, bg) = (l.c("panel"), l.c("bg")); let back = mix(bg, p, 0.42); let edge = l.c("line"); let top = if on { 1. } else { 4. };
        let m = shape(move |b, w| {
            let (x, h) = (f32::from(b.size.width) + SLANT, f32::from(b.size.height)); let c = 2.5; let k = SLANT * (h - top) / h;
            let foot = if on || first { (-k, h) } else { (0., h) }; let head = if on || first { 0. } else { -k };
            if on { poly(w, b, &[(foot.0 - 4., h), (head - 1., top + 5.), (x - k + 1., top + 5.), (x + 4., h)], black(0.3)); }
            let out = [foot, (head - 0.5, top + c), (head + c, top), (x - k - c, top), (x - k + 0.5, top + c), (x, h)];
            let face: Background = if on { linear_gradient(180., linear_color_stop(mix(p, white(1.), 0.1), 0.), linear_color_stop(p, 0.7)) } else { linear_gradient(180., linear_color_stop(mix(back, white(1.), 0.05), 0.), linear_color_stop(back, 1.)) };
            poly(w, b, &out, face); line(w, b, &out, edge);
            line(w, b, &[(head + c, top + 1.), (x - k - c, top + 1.)], white(if on { 0.32 } else { 0.13 }));
            // the plate's upper edge runs before the ones behind
            if !on { slab(w, b, (foot.0, h - 1.5, x - foot.0, 1.5), 0., edge); }
        });
        let mut base = s().border_r(px(SLANT)).border_color(transparent_black()).text_color(l.c(if on { "text" } else { "dim" })).font_weight(if on { FontWeight::BOLD } else { FontWeight::NORMAL });
        if first { base = base.ml(px(SLANT)); }
        Coat { base, over: s().text_color(l.c("text")), marks: vec![m], ..Default::default() }
    }
    fn strip(&self) -> (f32, f32) { (30., 0.) }
    /// A plate: its lower side shows, and its lower corners are round (the chassis painted over them).
    fn panel(&self, l: &Look) -> Coat {
        let (bg, side) = (l.c("bg"), mix(l.c("panel"), black(1.), 0.5)); let r = f32::from(l.r(5.));
        let m = shape(move |b, w| {
            let (x, h) = (f32::from(b.size.width), f32::from(b.size.height)); if h < 60. { return }
            slab(w, b, (0., h - 3., x, 3.), 0., side);
            for (at, to) in [(0., r), (x, -r)] {
                let q = |x: f32, y: f32| b.origin + point(px(x), px(y)); let mut p = PathBuilder::fill(); p.move_to(q(at, h - r)); p.curve_to(q(at + to, h), q(at, h)); p.line_to(q(at, h)); p.close();
                if let Ok(p) = p.build() { w.paint_path(p, bg); }
            }
        });
        Coat { marks: vec![m], ..Default::default() }
    }
    fn sheet(&self, l: &Look) -> StyleRefinement {
        let p = l.c("panel"); s().bg(l.grad(mix(p, white(1.), 0.07), p)).border_1().border_b(px(4.)).border_color(l.c("line")).rounded(l.r(5.)).shadow(vec![cast(black(0.5), 10., 24., 0.), cast(black(0.35), 2., 5., 0.)])
    }
    /// Three ribs to get a grip on, before the name.
    fn section(&self, l: &Look) -> Coat {
        let (dark, lit) = (l.c("line"), white(0.2));
        let m = shape(move |b, w| {
            let (x, h) = (f32::from(b.size.width), f32::from(b.size.height)); slab(w, b, (0., 0., x, 1.), 0., white(0.1)); slab(w, b, (0., h - 1., x, 1.), 0., dark.opacity(0.6));
            for n in 0..3 { let at = 10. + n as f32 * 4.; slab(w, b, (at, h / 2. - 5., 1.6, 10.), 0.8, dark); slab(w, b, (at + 1.6, h / 2. - 5., 0.8, 10.), 0., lit); }
        });
        Coat { base: s().pl(px(27.)).border_color(l.c("line")), marks: vec![m], ..Default::default() }
    }
    /// A lever on its pivot, and a lamp in the place it left.
    fn switch(&self, l: &Look, on: bool) -> Option<Div> {
        let k = crate::scale::s().max(1.); let (a, p, view) = (l.c("accent"), l.c("panel"), l.c("view")); let metal = l.c("dim"); let mut d = div().relative().flex_none().w(px(switch_w())).h(px(18. * k)); d.style().refine(&self.well(l)); d.style().refine(&s().rounded(px(9. * k)));
        if on { d.style().refine(&s().bg(mix(view, a, 0.28))); }
        Some(d.child(shape(move |b, w| {
            let (x, y) = (f32::from(b.size.width) / 2., f32::from(b.size.height) / 2.); let t = if on { 1. } else { -1. }; let end = x + t * (x - 7. * k);
            dot(w, b, x - t * (x - 6. * k), y, 4. * k, if on { a.opacity(0.35) } else { black(0.) }); dot(w, b, x - t * (x - 6. * k), y, 2.4 * k, if on { mix(a, white(1.), 0.3) } else { mix(view, a, 0.22) });
            dot(w, b, x, y, 4.2 * k, mix(p, black(1.), 0.1));
            let neck = mix(metal, black(1.), 0.25); dot(w, b, x, y, 2. * k, neck);
            poly(w, b, &[(x, y - 2. * k), (end, y - 3.4 * k), (end, y + 3.4 * k), (x, y + 2. * k)], neck);
            dot(w, b, end, y + 0.8 * k, 6.4 * k, black(0.55)); dot(w, b, end, y, 5.8 * k, linear_gradient(180., linear_color_stop(mix(metal, white(1.), 0.5), 0.), linear_color_stop(mix(metal, black(1.), 0.35), 1.)));
            dot(w, b, end, y, 3.8 * k, mix(metal, white(1.), 0.1));
        })))
    }
    fn tick(&self, l: &Look, on: bool) -> Option<Div> {
        let mut d = div().relative().flex_none().size(tpx(15.)).flex().items_center().justify_center(); d.style().refine(&self.well(l)); d.style().refine(&s().rounded(l.r(3.)));
        if !on { let c = l.c("dim"); return Some(d.hover(move |s| s.border_color(c))) }
        let a = l.c("accent"); Some(d.bg(mix(l.c("view"), a, 0.25)).border_color(a).child(l.ic("check", 11., "accent")))
    }
    /// A fader: a slot with its scale, and a grooved cap to take hold of.
    fn slide(&self, l: &Look, part: f32, fill: Background) -> Option<Div> {
        let (raise, view) = (l.c("raise"), l.c("view")); let mark = l.c("faint").opacity(0.55); let mut slot = div().absolute().inset_0().overflow_hidden(); slot.style().refine(&self.well(l));
        let scale = shape(move |b, w| { let (x, h) = (f32::from(b.size.width), f32::from(b.size.height)); for n in 1..20 { let tall = if n % 5 == 0 { 5. } else { 3. }; slab(w, b, (x * n as f32 / 20., h - tall, 1., tall), 0., mark); } });
        let face = mix(raise, white(1.), 0.3); let line_c = l.c("text");
        let grip = div().absolute().top(px(-1.)).bottom(px(-1.)).w(px(13.)).left(relative(part)).ml(px(-7.5 + part)).bg(l.grad(mix(face, white(1.), 0.15), face)).border_1().border_b(px(4.)).border_color(mix(raise, view, 0.8)).rounded(px(3.)).shadow(vec![cast(black(0.6), 1., 3., 0.)])
            .child(shape(move |b, w| { let (x, h) = (f32::from(b.size.width) / 2., f32::from(b.size.height)); for at in [-3.5, 3.5] { slab(w, b, (x + at - 0.5, 3., 1., h - 6.), 0., black(0.4)); } slab(w, b, (x - 0.75, 1., 1.5, h - 2.), 0., line_c); }));
        Some(div().relative().h(tpx(22.)).child(slot.child(div().absolute().left_0().top_0().bottom_0().w(relative(part)).bg(fill)).child(scale)).child(grip))
    }
}
