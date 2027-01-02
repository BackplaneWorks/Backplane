//! Dark glass at night: blue-black sheets whose edges catch a cool light that fades along them. What is on is lit from below by a beam;
//! the one action is a lamp; switches and sliders are pipes that fill with light. The cool light says "under the mouse" and "edge", never "on".
use super::*;
pub(super) struct Kit;

fn sty() -> StyleRefinement { StyleRefinement::default() }
/// The cool light.
fn ice(a: f32) -> Hsla { Hsla::from(rgb(0x9cc6ff)).opacity(a) }
/// From `a` to `b` along `angle`, all of the change between `from` and `to`.
fn ramp(angle: f32, a: Hsla, from: f32, b: Hsla, to: f32) -> Background { linear_gradient(angle, linear_color_stop(a, from), linear_color_stop(b, to)) }
/// A soft light round a thing.
fn halo(c: Hsla, blur: f32, y: f32) -> BoxShadow { BoxShadow { color: c, offset: point(px(0.), px(y)), blur_radius: px(blur), spread_radius: px(0.) } }
/// `v` on a whole pixel of the screen, and how thick `n` of them are.
fn snap(w: &Window, v: Pixels) -> Pixels { let s = w.scale_factor(); px((f32::from(v) * s).round() / s) }
fn thick(w: &Window, n: f32) -> Pixels { px(n / w.scale_factor()) }
/// A level line, brightest at `at` (0 to 1) of its length and gone at both ends.
fn line(w: &mut Window, x: Pixels, y: Pixels, long: Pixels, high: Pixels, c: Hsla, at: f32) {
    let (x, y) = (snap(w, x), snap(w, y)); let mid = snap(w, x + long * at); let end = snap(w, x + long);
    if mid > x { w.paint_quad(gpui::fill(Bounds::new(point(x, y), size(mid - x, high)), ramp(90., c.opacity(0.), 0., c, 1.))); }
    if end > mid { w.paint_quad(gpui::fill(Bounds::new(point(mid, y), size(end - mid, high)), ramp(90., c, 0., c.opacity(0.), 1.))); }
}
/// The light a lit `of` throws, seen only inside `clip`.
fn glow(w: &mut Window, clip: Bounds<Pixels>, of: Bounds<Pixels>, c: Hsla, blur: f32) {
    w.with_content_mask(Some(ContentMask { bounds: clip }), |w| w.paint_shadows(of, Corners::all(of.size.height / 2.), &[halo(c, blur, 0.)]));
}
/// Lit from below: a bright line along the foot and the light rising from it. `side`: how far the line stays off the ends.
fn beam(a: Hsla, side: f32, power: f32, at: f32) -> AnyElement {
    let core = mix(a, white(), 0.42);
    shape(move |b, w| {
        let (h, side) = (thick(w, 2.), px(side).min(b.size.width * 0.3)); let long = b.size.width - side * 2.; let (x, y) = (b.left() + side, b.bottom() - h);
        let foot = |inset: f32, y: Pixels, h: Pixels| Bounds::new(point(x + long * inset, y), size(long * (1. - inset * 2.), h));
        glow(w, b, foot(0.12, y, h * 3.), a.opacity((0.70 * power).min(1.)), f32::from(b.size.height) * 0.36);
        if power > 1. { glow(w, b, foot(0.24, y - h * 2., h * 5.), a.opacity(0.34), f32::from(b.size.height) * 0.62); }
        glow(w, b, foot(0.2, y - h, h * 2.), a.opacity(0.75 * power), 3.);
        line(w, x, y, long, h, core.opacity(power.min(1.)), at);
    })
}
/// The line of light on a glass edge.
fn glint(c: Hsla, at: f32) -> AnyElement { shape(move |b, w| { let i = px(4.).min(b.size.width * 0.2); let h = thick(w, 1.); line(w, b.left() + i, b.top(), b.size.width - i * 2., h, c, at) }) }
/// The same line with its light falling into the pane from one side: cold on glass, hot in the lamp.
fn lit(c: Hsla, into: Hsla, at: f32, wide: f32) -> AnyElement {
    shape(move |b, w| {
        let i = px(4.).min(b.size.width * 0.2); let h = thick(w, 1.); let long = (b.size.width * wide).min(px(110.)); let inner = Bounds::from_corners(point(b.left() + h, b.top()), point(b.right() - h, b.bottom() - h));
        glow(w, inner, Bounds::new(point(b.left() + (b.size.width - long) * at, b.top() - px(2.)), size(long, px(4.))), into, f32::from(b.size.height) * 0.24); line(w, b.left() + i, b.top(), b.size.width - i * 2., h, c, at);
    })
}
/// A corner's curve, from one end of it to the other.
fn bend(p: &mut PathBuilder, from: Point<Pixels>, corner: Point<Pixels>, to: Point<Pixels>) {
    let k = 0.5523; let on = |a: Point<Pixels>| point(a.x + (corner.x - a.x) * k, a.y + (corner.y - a.y) * k); p.cubic_bezier_to(to, on(from), on(to));
}

impl Paint for Kit {
    fn key(&self, l: &Look, k: Key) -> Coat {
        let r = l.r(3.75); let a = l.c("accent"); let night = |o: f32| hsla(0.6, 0.6, 0.01, o);
        let glass = |hi: f32, lo: f32| ramp(165., ice(hi), 0., ice(lo), 1.);
        match k {
            // the lamp
            Key::Fill(n) => {
                let c = l.c(n); let hot = mix(c, rgb(0xffe2b0).into(), 0.42); let deep = mix(c, rgb(0x7a1c00).into(), 0.16);
                Coat {
                    base: sty().bg(l.grad(hot, c)).text_color(l.c("on-accent")).font_weight(FontWeight::SEMIBOLD).rounded(r).shadow(vec![halo(c.opacity(0.50), 9., 0.), halo(c.opacity(0.45), 2.5, 0.)]),
                    over: sty().bg(l.grad(mix(hot, white(), 0.25), mix(c, white(), 0.12))).shadow(vec![halo(c.opacity(0.75), 13., 0.), halo(c.opacity(0.6), 3., 0.)]),
                    down: sty().bg(l.grad(deep, c)).shadow(vec![halo(c.opacity(0.35), 5., 0.)]),
                    marks: vec![lit(rgb(0xfffaf0).into(), Hsla::from(rgb(0xfff0c8)).opacity(0.75), 0.5, 0.6)], icon: Some("on-accent"), // i18n-ok: ids
                }
            }
            // lit from below
            Key::On | Key::Segment(true) | Key::Choice(true) => Coat {
                base: sty().bg(ramp(180., mix(l.c("view"), a, 0.05), 0., mix(l.c("view"), a, 0.30), 1.)).border_1().border_color(a.opacity(0.26)).text_color(mix(a, white(), 0.74)).font_weight(FontWeight::MEDIUM).rounded(r),
                over: sty().border_color(a.opacity(0.55)), down: sty().bg(mix(l.c("view"), a, 0.38)), marks: vec![beam(a, 3., 1., 0.5)], icon: Some("accent"), // i18n-ok: ids
            },
            Key::Quiet | Key::Segment(false) => Coat {
                base: sty().border_1().border_color(transparent_black()).text_color(l.c("dim")).rounded(r),
                over: sty().bg(glass(0.17, 0.04)).text_color(l.c("text")), down: sty().bg(glass(0.03, 0.14)), ..Default::default()
            },
            Key::Choice(false) => Coat {
                base: sty().bg(glass(0.055, 0.015)).border_1().border_color(ice(0.11)).text_color(l.c("dim")).rounded(r),
                over: sty().bg(glass(0.17, 0.05)).border_color(ice(0.4)).text_color(l.c("text")), down: sty().bg(glass(0.03, 0.14)), ..Default::default()
            },
            // a red light behind the pane
            Key::Danger => { let c = l.c("bad"); Coat { // i18n-ok: ids
                base: sty().bg(ramp(165., c.opacity(0.20), 0., c.opacity(0.06), 1.)).border_1().border_color(c.opacity(0.32)).text_color(mix(c, white(), 0.25)).rounded(r),
                over: sty().bg(ramp(165., c.opacity(0.34), 0., c.opacity(0.14), 1.)).border_color(c.opacity(0.75)), down: sty().bg(c.opacity(0.12)), marks: vec![glint(mix(c, white(), 0.35).opacity(0.7), 0.3)], icon: Some("bad"), // i18n-ok: ids
            } }
            // a pane, with the cool light on its edge; held bright while something of its own is open
            _ => { let open = k == Key::Open; Coat {
                base: sty().bg(if open { glass(0.24, 0.09) } else { glass(0.13, 0.05) }).border_1().border_color(ice(if open { 0.6 } else { 0.14 })).text_color(l.c("text")).rounded(r).shadow(vec![if open { halo(ice(0.22), 6., 0.) } else { halo(night(0.55), 3., 2.) }]),
                over: sty().bg(glass(0.21, 0.08)).border_color(ice(0.46)).shadow(vec![halo(ice(0.14), 6., 0.)]),
                down: sty().bg(glass(0.04, 0.22)).border_color(ice(0.6)).shadow(vec![]), marks: vec![lit(ice(0.95), ice(if open { 0.6 } else { 0.5 }), 0.22, 0.6)], ..Default::default()
            } }
        }
    }
    fn well(&self, l: &Look) -> StyleRefinement { let v = l.c("view"); sty().bg(ramp(180., v, 0., mix(v, ice(1.), 0.045), 1.)).border_1().border_color(ice(0.13)).rounded(l.r(3.)) } // i18n-ok: ids
    fn track(&self, l: &Look) -> StyleRefinement { self.well(l).p(px(2.)).gap(px(2.)).rounded(l.r(4.5)) }
    fn ground(&self, l: &Look, g: Ground) -> Background {
        let p = l.c("panel"); let (up, down) = (|t: f32| mix(p, rgb(0x2a4470).into(), t), |t: f32| mix(p, l.c("bg"), t));
        match g {
            Ground::Window => l.c("bg").into(),
            Ground::Menus => ramp(100., up(0.13), 0., l.c("bg"), 0.6),
            Ground::Tools => ramp(105., up(0.24), 0., down(0.6), 0.75),
            Ground::Strip => transparent_black().into(),
            Ground::Section => ramp(90., ice(0.085), 0., ice(0.), 0.8),
            Ground::Shelf => ramp(180., up(0.10), 0., down(0.5), 1.),
            Ground::Panel => ramp(160., up(0.14), 0., down(0.6), 0.75),
        }
    }
    fn chosen(&self, l: &Look) -> Background { let a = l.c("accent"); ramp(90., a.opacity(0.52), 0., a.opacity(0.), 0.92) }
    fn tab(&self, l: &Look, on: bool, _first: bool) -> Coat {
        if on { return Coat { base: sty().text_color(l.c("text")).font_weight(FontWeight::SEMIBOLD), marks: vec![beam(l.c("accent"), 2., 1.25, 0.42)], ..Default::default() } }
        Coat { base: sty().text_color(l.c("faint")), over: sty().text_color(l.c("text")).bg(ramp(0., ice(0.14), 0., ice(0.), 0.8)), ..Default::default() }
    }
    fn strip(&self) -> (f32, f32) { (31., 3.) }
    fn panel(&self, l: &Look) -> Coat {
        let out = l.c("bg"); let r = l.r(5.25); let strip = (self.strip().0 * crate::scale::s() * l.st().density).round();
        Coat { marks: vec![shape(move |b, w| {
            // light lying across the sheet
            w.paint_quad(gpui::fill(b, ramp(155., ice(0.055), 0., ice(0.), 0.45)));
            let (x, y) = (snap(w, b.left()), snap(w, b.top())); let (x2, y2) = (snap(w, b.right()), snap(w, b.bottom())); let one = thick(w, 1.); let wide = x2 - x;
            // the shelf the tabs' beams stand on
            if wide > px(70.) { line(w, x, y + px(strip), wide, one, ice(0.20), 0.12); }
            // corners: what is in the panel ends where they turn
            for (cx, cy, dx, dy) in [(x, y, r, r), (x2, y, -r, r), (x, y2, r, -r), (x2, y2, -r, -r)] {
                let mut p = PathBuilder::fill(); let c = point(cx, cy); p.move_to(c); p.line_to(point(cx + dx, cy)); bend(&mut p, point(cx + dx, cy), c, point(cx, cy + dy)); p.close(); if let Ok(p) = p.build() { w.paint_path(p, out); }
            }
            let h = one / 2.; let (x, y, x2, y2) = (x + h, y + h, x2 - h, y2 - h);
            let mut p = PathBuilder::stroke(one); p.move_to(point(x, y2 - r)); p.line_to(point(x, y + r)); bend(&mut p, point(x, y + r), point(x, y), point(x + r, y)); p.line_to(point(x2 - r, y)); bend(&mut p, point(x2 - r, y), point(x2, y), point(x2, y + r));
            p.line_to(point(x2, y2 - r)); bend(&mut p, point(x2, y2 - r), point(x2, y2), point(x2 - r, y2)); p.line_to(point(x + r, y2)); bend(&mut p, point(x + r, y2), point(x, y2), point(x, y2 - r)); if let Ok(p) = p.build() { w.paint_path(p, ice(0.11)); }
            // the one edge that catches the light: round the corner, along the top and down the side
            let mut p = PathBuilder::stroke(one); p.move_to(point(x, y2 - r)); p.line_to(point(x, y + r)); bend(&mut p, point(x, y + r), point(x, y), point(x + r, y)); p.line_to(point(x2 - r, y)); if let Ok(p) = p.build() { w.paint_path(p, ramp(135., ice(0.85), 0., ice(0.), 0.46)); }
        })], ..Default::default() }
    }
    fn sheet(&self, l: &Look) -> StyleRefinement {
        let p = l.c("panel"); sty().bg(ramp(155., mix(p, rgb(0x2b4672).into(), 0.34), 0., mix(p, l.c("bg"), 0.2), 0.8)).border_1().border_color(ice(0.30)).rounded(l.r(4.5)).shadow(vec![halo(hsla(0., 0., 0., 0.75), 18., 10.), halo(ice(0.10), 10., 0.)])
    }
    fn section(&self, _l: &Look) -> Coat { Coat { base: sty().border_color(transparent_black()), marks: vec![shape(|b, w| { let h = thick(w, 1.); line(w, b.left(), b.top(), b.size.width, h, ice(0.30), 0.03) })], ..Default::default() } }
    fn switch(&self, l: &Look, on: bool) -> Option<Div> {
        let s = crate::scale::s().max(1.); let (a, v) = (l.c("accent"), l.c("view"));
        Some(div().flex_none().w(px(switch_w())).h(px(18. * s)).relative().child(shape(move |b, w| {
            let r = px(4.5 * s); let mid = b.center().y; let pipe = Bounds::from_corners(point(b.left(), snap(w, mid - r)), point(b.right(), snap(w, mid + r))); let k = px(7. * s);
            let at = point(if on { b.right() - k } else { b.left() + k }, mid); let knob = Bounds::new(point(at.x - k, at.y - k), size(k * 2., k * 2.));
            if on { w.paint_shadows(pipe, Corners::all(r), &[halo(a.opacity(0.45), 5., 0.)]); }
            let face = if on { ramp(90., a.opacity(0.30), 0., mix(a, white(), 0.25), 0.8) } else { v.into() };
            w.paint_quad(quad(pipe, r, v, px(0.), transparent_black(), BorderStyle::Solid));
            w.paint_quad(quad(pipe, r, face, px(1.), if on { a.opacity(0.7) } else { ice(0.28) }, BorderStyle::Solid));
            w.paint_shadows(knob, Corners::all(k), &[if on { halo(a.opacity(0.8), 4., 0.) } else { halo(black().opacity(0.6), 2., 1.) }]);
            w.paint_quad(quad(knob, k, if on { ramp(180., rgb(0xfff4e2).into(), 0., mix(a, white(), 0.45), 1.) } else { ramp(160., rgb(0x7f95ba).into(), 0., rgb(0x33435f).into(), 1.) }, px(0.), transparent_black(), BorderStyle::Solid));
        })))
    }
    fn tick(&self, l: &Look, on: bool) -> Option<Div> {
        let a = l.c("accent"); let mut d = div().flex_none().size(tpx(15.)).flex().items_center().justify_center(); d.style().refine(&self.well(l)); let d = d.rounded(l.r(2.5));
        Some(if on { d.bg(ramp(180., a.opacity(0.16), 0., a.opacity(0.62), 1.)).border_color(a.opacity(0.9)).shadow(vec![halo(a.opacity(0.35), 3., 0.)]).child(l.ic("check", 11., "text")) } else { d.border_color(ice(0.34)).hover(|s| s.border_color(ice(0.8))) }) // i18n-ok: ids
    }
    fn slide(&self, l: &Look, part: f32, full: Background) -> Option<Div> {
        let a = l.c("accent"); let own = full == self.chosen(l); let mut d = div().h(tpx(22.)).relative().overflow_hidden(); d.style().refine(&self.well(l));
        Some(d.child(shape(move |b, w| {
            // a pipe along the foot, full of light as far as it goes, and the light it throws up
            let (i, h) = (px(5.), thick(w, 3.)); let y = snap(w, b.bottom() - px(3.) - h); let x = snap(w, b.left() + i); let room = b.size.width - i * 2.; let to = snap(w, x + room * part);
            w.paint_quad(quad(Bounds::new(point(x, y), size(room, h)), h / 2., ice(0.16), px(0.), transparent_black(), BorderStyle::Solid));
            if to > x {
                let lit = Bounds::from_corners(point(x, y), point(to, y + h));
                if own { w.paint_quad(gpui::fill(Bounds::from_corners(b.origin, point(to, b.bottom())), ramp(90., a.opacity(0.02), 0., a.opacity(0.26), 1.))); glow(w, b, lit, a.opacity(0.55), 5.); w.paint_quad(quad(lit, h / 2., ramp(90., a.opacity(0.55), 0., mix(a, white(), 0.35), 1.), px(0.), transparent_black(), BorderStyle::Solid)); }
                else { w.paint_quad(quad(lit, h / 2., full, px(0.), transparent_black(), BorderStyle::Solid)); }
            }
            // where it is held
            let k = thick(w, 3.); let hold = Bounds::new(point(to - k / 2., snap(w, b.top() + px(4.))), size(k, y + h - snap(w, b.top() + px(4.)))); glow(w, b, hold, a.opacity(0.7), 3.5);
            w.paint_quad(quad(hold, k / 2., mix(a, white(), 0.7), px(0.), transparent_black(), BorderStyle::Solid));
        })))
    }
}
