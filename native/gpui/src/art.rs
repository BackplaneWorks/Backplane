//! The logo and the bots' cats, drawn as vector paths at the window's scale (no raster copies).
//! Logo: src/web/favicon.svg / favicon-light.svg (the web's own files, read at build time).
//! Cats: core/cat's rig (Cat.rig.json), generated on Boat into cat-rigs/<look>-<mood>.json.
use gpui::{prelude::*, *};
use lyon::tessellation::{LineCap, LineJoin};
use serde_json::Value;
use std::{collections::HashMap, path::PathBuf, sync::Arc};

#[derive(Clone, Copy)] pub enum Seg { M(f32, f32), L(f32, f32), C(f32, f32, f32, f32, f32, f32), Q(f32, f32, f32, f32), A(f32, f32, f32, bool, bool, f32, f32), Z }

pub(crate) fn parse_d(d: &str) -> Vec<Seg> {
    // M L H V C S Q A Z, absolute or relative (also comma separated, numbers glued by a sign or a second dot)
    let mut toks: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in d.chars() {
        if ch.is_ascii_alphabetic() && ch != 'e' && ch != 'E' { if !cur.is_empty() { toks.push(std::mem::take(&mut cur)); } toks.push(ch.to_string()); }
        else if ch == ',' || ch.is_whitespace() { if !cur.is_empty() { toks.push(std::mem::take(&mut cur)); } }
        else if ch == '-' && !cur.is_empty() && !cur.ends_with('e') { toks.push(std::mem::take(&mut cur)); cur.push(ch); }
        else if ch == '.' && cur.contains('.') { toks.push(std::mem::take(&mut cur)); cur.push(ch); }
        else { cur.push(ch); }
    }
    if !cur.is_empty() { toks.push(cur); }
    let mut out = Vec::new();
    let (mut i, mut cmd) = (0, 'M');
    let (mut x, mut y, mut sx, mut sy) = (0f32, 0f32, 0f32, 0f32);
    let mut last_c: Option<(f32, f32)> = None; // the last cubic's second control point, for S
    let num = |i: usize| toks.get(i).and_then(|t| t.parse::<f32>().ok()).unwrap_or(0.0);
    while i < toks.len() {
        if toks[i].len() == 1 && toks[i].chars().next().unwrap().is_ascii_alphabetic() { cmd = toks[i].chars().next().unwrap(); i += 1; if cmd == 'Z' || cmd == 'z' { out.push(Seg::Z); x = sx; y = sy; } continue; }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (x, y) } else { (0.0, 0.0) };
        let mut next_c = None;
        match cmd.to_ascii_uppercase() {
            'M' => { x = ox + num(i); y = oy + num(i + 1); sx = x; sy = y; out.push(Seg::M(x, y)); i += 2; cmd = if rel { 'l' } else { 'L' }; }
            'L' => { x = ox + num(i); y = oy + num(i + 1); out.push(Seg::L(x, y)); i += 2; }
            'H' => { x = ox + num(i); out.push(Seg::L(x, y)); i += 1; }
            'V' => { y = oy + num(i); out.push(Seg::L(x, y)); i += 1; }
            'C' => { let (a, b, c2, d2) = (ox + num(i), oy + num(i + 1), ox + num(i + 2), oy + num(i + 3)); x = ox + num(i + 4); y = oy + num(i + 5); out.push(Seg::C(a, b, c2, d2, x, y)); next_c = Some((c2, d2)); i += 6; }
            'S' => { let (a, b) = last_c.map_or((x, y), |(cx, cy)| (2.0 * x - cx, 2.0 * y - cy)); let (c2, d2) = (ox + num(i), oy + num(i + 1)); x = ox + num(i + 2); y = oy + num(i + 3); out.push(Seg::C(a, b, c2, d2, x, y)); next_c = Some((c2, d2)); i += 4; }
            'Q' => { let (a, b) = (ox + num(i), oy + num(i + 1)); x = ox + num(i + 2); y = oy + num(i + 3); out.push(Seg::Q(a, b, x, y)); i += 4; }
            'A' => { let (ex, ey) = (ox + num(i + 5), oy + num(i + 6)); out.push(Seg::A(num(i), num(i + 1), num(i + 2), num(i + 3) != 0.0, num(i + 4) != 0.0, ex, ey)); x = ex; y = ey; i += 7; }
            _ => i += 1,
        }
        last_c = next_c;
    }
    out
}

/// A provider's vector mark: its path segments and SVG `viewBox` (`[min_x, min_y, width, height]`).
pub struct Mark { pub segs: Vec<Seg>, pub vb: [f32; 4] }

fn view_box(svg: &str) -> [f32; 4] {
    let Some(v) = attr(svg, "<svg", "viewBox") else { return [0.0, 0.0, 24.0, 24.0] };
    let ns: Vec<f32> = v.split(|c: char| c.is_whitespace() || c == ',').filter(|t| !t.is_empty()).filter_map(|t| t.parse().ok()).collect();
    if ns.len() == 4 && ns[2] > 0.0 && ns[3] > 0.0 { [ns[0], ns[1], ns[2], ns[3]] } else { [0.0, 0.0, 24.0, 24.0] }
}

/// A provider's mark (segments + `viewBox`, from `assets/providers/<provider>.svg`, sources in its NOTICE.md), None for a provider without one.
pub fn mark_info(provider: &str) -> Option<&'static Mark> {
    macro_rules! marks { ($($name:literal),*) => {{
        static CELLS: [std::sync::OnceLock<Mark>; marks!(@n $($name),*)] = [const { std::sync::OnceLock::new() }; marks!(@n $($name),*)];
        let svgs = [$(include_str!(concat!("../../../assets/providers/", $name, ".svg"))),*];
        let names = [$($name),*];
        let i = names.iter().position(|n| *n == provider)?;
        Some(CELLS[i].get_or_init(|| Mark { segs: parse_d(attr(svgs[i], "<path", "d").unwrap_or("")), vb: view_box(svgs[i]) }))
    }}; (@n $($name:literal),*) => { [$($name),*].len() } }
    marks!("claude", "codex", "grok", "muse", "antigravity", "opencode", "pi", "omp", "deepseek")
}

/// A provider's mark as path segments (`mark_info`), None for a provider without one.

/// The mark drawn plain in `color` in a `size` px box (one paint, no repaint loop).
pub fn mark(m: &'static Mark, size: f32, color: u32) -> impl IntoElement {
    canvas(|_, _, _| (), move |b: Bounds<Pixels>, _, window: &mut Window, _| {
        let [vx, vy, vw, vh] = m.vb;
        let s = size / vw.max(vh).max(1.0);
        let (ox, oy) = ((size - vw * s) * 0.5 - vx * s, (size - vh * s) * 0.5 - vy * s);
        let o = b.origin;
        let mut pb = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions::default().with_tolerance(0.02)));
        trace(&mut pb, &m.segs, s, |x, y| point(o.x + px(ox + x * s), o.y + px(oy + y * s)));
        if let Ok(path) = pb.build() { window.paint_path(path, rgb(color)); }
    }).size(px(size)).flex_shrink_0()
}

/// A hardware tool's own logo in its own colours (`assets/tools/<id>.svg`, sources in its NOTICE.md), None for a tool without one.
pub fn tool_logo_svg(id: &str) -> Option<&'static [u8]> {
    macro_rules! logos { ($($name:literal),*) => { match id { $($name => Some(include_bytes!(concat!("../../../assets/tools/", $name, ".svg")).as_slice()),)* _ => None } } }
    logos!("kicad", "tscircuit", "kicad-blood", "solidcraft", "freecad")
}
/// A tool's logo in a `size` px box, drawn once for each size in the screen's own pixels, so its edges stay sharp at every scale.
pub fn tool_logo(id: &str, size: f32) -> Option<impl IntoElement> {
    static DRAWN: std::sync::Mutex<Option<HashMap<(usize, u32), Arc<RenderImage>>>> = std::sync::Mutex::new(None);
    let svg = tool_logo_svg(id)?;
    let name = format!("tool-logo-{id}");
    Some(canvas(|_, _, _| (), move |b: Bounds<Pixels>, _, window: &mut Window, _| {
        let k = window.scale_factor();
        report(&name, b, k);
        let side = (f32::from(b.size.width) * k).round().max(1.) as u32;
        let img = { let mut g = DRAWN.lock().unwrap(); let m = g.get_or_insert_with(Default::default); let key = (svg.as_ptr() as usize, side);
            if !m.contains_key(&key) { if let Some(i) = crate::screens::images::svg_square(svg, side) { m.insert(key, i); } } m.get(&key).cloned() };
        // on whole pixels: a box between two would blur it
        let snap = |v: Pixels| px((f32::from(v) * k).round() / k);
        let at = Bounds { origin: point(snap(b.origin.x), snap(b.origin.y)), size: gpui::size(px(side as f32 / k), px(side as f32 / k)) };
        if let Some(i) = img { let _ = window.paint_image(at, Corners::default(), i, 0, false); }
    }).size(px(size)).flex_shrink_0())
}

fn rgb_alpha(c: u32, a: f32) -> Rgba { rgba((c << 8) | (a.clamp(0.0, 1.0) * 255.0).round() as u32) }

static RECTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// GPUI_RECT lines are for the visual checks only: on with --gallery/--swatches/--fonts or BACKPLANE_GPUI_RECTS=1, off in the normal app
/// (no formatting, no lock, no stderr from the render path).
pub fn enable_rects() { RECTS.store(true, std::sync::atomic::Ordering::Relaxed); }
pub fn rects_on() -> bool { RECTS.load(std::sync::atomic::Ordering::Relaxed) }
/// One `GPUI_RECT` line per distinct drawn region (physical px), for the visual check.
pub fn report(name: &str, b: Bounds<Pixels>, scale: f32) {
    if !rects_on() { return; }
    static SEEN: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);
    let line = format!("{{\"name\":\"{}\",\"x\":{:.1},\"y\":{:.1},\"w\":{:.1},\"h\":{:.1},\"scale\":{}}}", name,
        f32::from(b.origin.x) * scale, f32::from(b.origin.y) * scale, f32::from(b.size.width) * scale, f32::from(b.size.height) * scale, scale);
    let mut g = SEEN.lock().unwrap();
    let set = g.get_or_insert_with(Default::default);
    if set.len() > 4096 { set.clear(); }
    if set.insert(line.clone()) { eprintln!("GPUI_RECT {line}"); }
}

// ---- logo -------------------------------------------------------------------------------------
pub struct Logo { bg: u32, fg: u32, segs: Vec<Seg>, tx: f32, ty: f32, scale: f32, size: f32 }
fn attr<'a>(svg: &'a str, from: &str, name: &str) -> Option<&'a str> {
    let at = svg.find(from)?; let rest = &svg[at..]; let key = format!("{name}=\""); let s = rest.find(&key)? + key.len();
    Some(&rest[s..s + rest[s..].find('"')?])
}
fn hex(s: &str) -> u32 { u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0) }
impl Logo {
    fn parse(svg: &str) -> Logo {
        let tr = attr(svg, "<path", "transform").unwrap_or("");
        let nums: Vec<f32> = tr.replace("translate(", " ").replace("scale(", " ").replace(')', " ").split_whitespace().filter_map(|t| t.parse().ok()).collect();
        Logo { bg: hex(attr(svg, "<rect", "fill").unwrap_or("#000000")), fg: hex(attr(svg, "<path", "fill").unwrap_or("#ffffff")),
            segs: parse_d(attr(svg, "<path", "d").unwrap_or("")), tx: *nums.first().unwrap_or(&0.0), ty: *nums.get(1).unwrap_or(&0.0), scale: *nums.get(2).unwrap_or(&1.0),
            size: attr(svg, "<svg", "width").and_then(|w| w.parse().ok()).unwrap_or(256.0) }
    }
}
pub(crate) fn logo_segs() -> &'static [Seg] {
    static SEGS: std::sync::OnceLock<Vec<Seg>> = std::sync::OnceLock::new();
    SEGS.get_or_init(|| parse_d(attr(include_str!("../../../assets/web/favicon.svg"), "<path", "d").unwrap_or("")))
}
pub fn logo(light: bool, size: f32, name: &'static str) -> impl IntoElement {
    static DARK: std::sync::OnceLock<Logo> = std::sync::OnceLock::new();
    static LIGHT: std::sync::OnceLock<Logo> = std::sync::OnceLock::new();
    let l: &'static Logo = if light { LIGHT.get_or_init(|| Logo::parse(include_str!("../../../assets/web/favicon-light.svg"))) }
        else { DARK.get_or_init(|| Logo::parse(include_str!("../../../assets/web/favicon.svg"))) };
    canvas(|_, _, _| (), move |b: Bounds<Pixels>, _, window: &mut Window, _| {
        report(name, b, window.scale_factor());
        let s = size / l.size;
        window.paint_quad(fill(b, rgb(l.bg)));
        let o = b.origin;
        let mut pb = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions::even_odd().with_tolerance(0.02)));
        trace(&mut pb, &l.segs, 1.0, |x, y| point(o.x + px((l.tx + x * l.scale) * s), o.y + px((l.ty + y * l.scale) * s)));
        if let Ok(path) = pb.build() { window.paint_path(path, rgb(l.fg)); }
    }).size(px(size))
}

fn trace(pb: &mut PathBuilder, segs: &[Seg], rs: f32, f: impl Fn(f32, f32) -> Point<Pixels>) {
    for s in segs {
        match *s {
            Seg::M(x, y) => pb.move_to(f(x, y)),
            Seg::L(x, y) => pb.line_to(f(x, y)),
            Seg::C(a, b, c, d, x, y) => pb.cubic_bezier_to(f(x, y), f(a, b), f(c, d)),
            Seg::Q(a, b, x, y) => pb.curve_to(f(x, y), f(a, b)),
            Seg::A(rx, ry, rot, large, sweep, x, y) => pb.arc_to(point(px(rx * rs), px(ry * rs)), px(rot), large, sweep, f(x, y)),
            Seg::Z => pb.close(),
        }
    }
}

// ---- cats -------------------------------------------------------------------------------------
struct Anim { kind: u8, from: f32, to: f32, px: f32, py: f32, per: f32, delay: f32, ease: u8 }
/// `eye`: the y the part closes to in a blink (an eye, its pupil and shine close on the eye's own middle), None for any other part.
struct Part { name: String, segs: Vec<Seg>, fill: Option<u32>, stroke: Option<u32>, sw: f32, alpha: f32, anims: Vec<Anim>, eye: Option<f32> }
pub struct Rig { parts: Vec<Part>, pub moving: bool }
/// What an animation does to a whole cat, on top of its rig's own: moved by (`dx`, `dy`), scaled by (`sx`, `sy`) about its feet (32, 62),
/// its eyes closed by `blink` (0 open, 1 shut), drawn at `alpha`. The cat's arrival and a new look's pop are made of these (screens/catpick.rs).
/// The cat lounge's (screens/catlounge.rs): leaning `lean` degrees about its feet, its tail turned `tail` degrees more, its pupils moved by `gaze`,
/// and with `smile` its eyes drawn as two happy arcs in the colour of its outline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fx { pub dx: f32, pub dy: f32, pub sx: f32, pub sy: f32, pub blink: f32, pub alpha: f32, pub lean: f32, pub tail: f32, pub gaze: (f32, f32), pub smile: bool }
impl Fx { pub const NONE: Fx = Fx { dx: 0., dy: 0., sx: 1., sy: 1., blink: 0., alpha: 1., lean: 0., tail: 0., gaze: (0., 0.), smile: false }; }

fn color(v: &Value) -> Option<u32> { v.as_u64().map(|n| n as u32) }
fn read_rig(dir: &PathBuf, look: u32, mood: &str) -> Option<Value> { serde_json::from_str(&std::fs::read_to_string(dir.join(format!("{look}-{mood}.json"))).ok()?).ok() }
/// A look's rig in a mood, its fur in `tint` (crate::cat, the hub's own file): away greys the cat, so there a part's colours are its idle ones
/// tinted, then greyed, as the hub tints the phones' (bots/catrig.rs).
fn load_rig(dir: &PathBuf, look: u32, mood: &str, moving: bool, tint: Option<u32>) -> Option<Rig> {
    let v = read_rig(dir, look, mood)?;
    let idle = if mood == "away" && tint.is_some() { read_rig(dir, look, "idle") } else { None };
    let body = idle.as_ref().unwrap_or(&v).as_array()?.iter().find(|p| p["name"] == "body").and_then(|p| color(&p["fill"])).unwrap_or(0);
    let colours = |p: &Value| -> (Option<u32>, Option<u32>) {
        let name = p["name"].as_str().unwrap_or("");
        let Some(idle) = &idle else { return crate::cat::tint(name, color(&p["fill"]), color(&p["stroke"]), body, tint) };
        let Some(i) = idle.as_array().and_then(|a| a.iter().find(|i| i["name"] == p["name"])) else { return (color(&p["fill"]), color(&p["stroke"])) };
        let (f, s) = crate::cat::tint(name, color(&i["fill"]), color(&i["stroke"]), body, tint);
        (if f != color(&i["fill"]) { f.map(crate::cat::grey) } else { color(&p["fill"]) }, if s != color(&i["stroke"]) { s.map(crate::cat::grey) } else { color(&p["stroke"]) })
    };
    let mut parts: Vec<Part> = v.as_array()?.iter().map(|p| { let (fill, stroke) = colours(p); Part {
        name: p["name"].as_str().unwrap_or("").to_string(), eye: None,
        segs: parse_d(p["d"].as_str().unwrap_or("")), fill, stroke,
        sw: p["sw"].as_f64().unwrap_or(1.0) as f32, alpha: p["alpha"].as_f64().unwrap_or(255.0) as f32 / 255.0,
        anims: p["anims"].as_array().map(|a| a.iter().map(|x| Anim {
            kind: match x["k"].as_str().unwrap_or("") { "rot" => 1, "tx" => 2, "ty" => 3, "sx" => 4, "sy" => 5, _ => 6 },
            from: x["from"].as_f64().unwrap_or(0.0) as f32, to: x["to"].as_f64().unwrap_or(0.0) as f32,
            px: x["px"].as_f64().unwrap_or(0.0) as f32, py: x["py"].as_f64().unwrap_or(0.0) as f32,
            per: (x["per"].as_f64().unwrap_or(1000.0) as f32).max(1.0), delay: x["delay"].as_f64().unwrap_or(0.0) as f32,
            ease: match x["ease"].as_str().unwrap_or("io") { "blink" => 1, "saw" => 2, _ => 0 } }).collect()).unwrap_or_default(),
    } }).collect();
    // a blink closes each eye on its middle: the eye's own part's, for its pupil and shine too
    /* i18n-ok: rig part names */ let mid = |side: &str, parts: &[Part]| parts.iter().find(|p| p.name == format!("{side} eye")).map(|p| { let ys: Vec<f32> = p.segs.iter().filter_map(|s| match *s { Seg::M(_, y) | Seg::L(_, y) | Seg::C(_, _, _, _, _, y) | Seg::Q(_, _, _, y) => Some(y), _ => None }).collect(); ys.iter().sum::<f32>() / ys.len().max(1) as f32 });
    let (l, r) = (mid("left", &parts), mid("right", &parts));
    for p in parts.iter_mut() { p.eye = if p.name.starts_with("left eye") { l } else if p.name.starts_with("right eye") { r } else { None } }
    Some(Rig { parts, moving })
}

fn ease(a: &Anim, ms: f32) -> f32 {
    let t = ((ms - a.delay) % a.per + a.per) % a.per / a.per;
    let w = |x: f32| (1.0 - (std::f32::consts::TAU * x).cos()) / 2.0;
    let e = match a.ease { 1 => if t < 0.94 { 0.0 } else { w((t - 0.94) / 0.06) }, 2 => t, _ => w(t) };
    a.from + (a.to - a.from) * e
}
/// A point of a part drawn at A1(A2(...An(p))): the last animation applies first.
fn pose(anims: &[Anim], ms: f32, x: f32, y: f32) -> (f32, f32) { pose_of(anims.iter().rev(), ms, x, y) }
/// `pose` by these animations, the last one first.
fn pose_of<'a>(anims: impl Iterator<Item = &'a Anim>, ms: f32, mut x: f32, mut y: f32) -> (f32, f32) {
    for a in anims {
        let v = ease(a, ms);
        match a.kind {
            1 => { let (s, c) = v.to_radians().sin_cos(); let (dx, dy) = (x - a.px, y - a.py); x = a.px + dx * c - dy * s; y = a.py + dx * s + dy * c; }
            2 => x += v, 3 => y += v,
            4 => x = a.px + (x - a.px) * v, 5 => y = a.py + (y - a.py) * v,
            _ => {}
        }
    }
    (x, y)
}
fn opacity(anims: &[Anim], ms: f32) -> f32 { anims.iter().filter(|a| a.kind == 6).map(|a| ease(a, ms)).product() }

/// A cat with an animation's `fx` on top (Fx).
pub fn paint_cat_fx(window: &mut Window, b: Bounds<Pixels>, rig: &Rig, ms: f32, size: f32, gain: f32, fx: Fx) {
    let s = size / 64.0; let o = b.origin;
    let turn = |deg: f32, (cx, cy): (f32, f32), (x, y): (f32, f32)| { if deg == 0. { return (x, y) } let (sn, cs) = deg.to_radians().sin_cos(); let (dx, dy) = (x - cx, y - cy); (cx + dx * cs - dy * sn, cy + dx * sn + dy * cs) };
    let whole = |x: f32, y: f32| { let (x, y) = turn(fx.lean, (32., 62.), (32. + (x - 32.) * fx.sx, 62. + (y - 62.) * fx.sy)); point(o.x + px((x + fx.dx) * s), o.y + px((y + fx.dy) * s)) };
    let outline = if fx.smile { rig.parts.iter().find(|p| p.name == "head line").and_then(|p| p.stroke) } else { None };
    for p in &rig.parts {
        let al = p.alpha * opacity(&p.anims, ms) * gain * fx.alpha;
        if al <= 0.003 { continue }
        if let (Some(cy), Some(c)) = (p.eye, outline) {
            // a happy eye rides the head as the open one does, without its blink (the scale in y)
            let cx = if p.name == "left eye" { 24.5 } else if p.name == "right eye" { 39.5 } else { continue };
            let f = |x: f32, y: f32| { let (x, y) = pose_of(p.anims.iter().rev().filter(|a| a.kind != 5), ms, x, y); whole(x, y) };
            let w = 1.7 * s;
            let mut pb = PathBuilder::stroke(px(w)).with_style(PathStyle::Stroke(StrokeOptions::default().with_line_width(w).with_line_cap(LineCap::Round).with_line_join(LineJoin::Round).with_tolerance(0.02)));
            trace(&mut pb, &[Seg::M(cx - 3.7, cy + 1.5), Seg::Q(cx, cy - 4.1, cx + 3.7, cy + 1.5)], 1.0, f);
            if let Ok(path) = pb.build() { window.paint_path(path, rgb_alpha(c, al)); }
            continue
        }
        let gaze = if p.name.ends_with("pupil") || p.name.ends_with("shine") { fx.gaze } else { (0., 0.) };
        let tail = if p.name.starts_with("tail") { fx.tail } else { 0. };
        let f = |x: f32, y: f32| {
            let (x, y) = pose(&p.anims, ms, x, y);
            let y = match p.eye { Some(cy) if fx.blink > 0. => cy + (y - cy) * (1. - 0.9 * fx.blink.min(1.)), _ => y };
            let (x, y) = turn(tail, (42.5, 60.), (x, y));
            whole(x + gaze.0, y + gaze.1) };
        if let Some(c) = p.fill {
            let mut pb = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions::even_odd().with_tolerance(0.02)));
            trace(&mut pb, &p.segs, 1.0, f);
            if let Ok(path) = pb.build() { window.paint_path(path, rgb_alpha(c, al)); }
        }
        if let Some(c) = p.stroke {
            let w = p.sw * s;
            let mut pb = PathBuilder::stroke(px(w)).with_style(PathStyle::Stroke(StrokeOptions::default().with_line_width(w).with_line_cap(LineCap::Round).with_line_join(LineJoin::Round).with_tolerance(0.02)));
            trace(&mut pb, &p.segs, 1.0, f);
            if let Ok(path) = pb.build() { window.paint_path(path, rgb_alpha(c, al)); }
        }
    }
}

// ---- fonts: JetBrains Mono (SIL OFL, assets/fonts/jetbrains-mono), bundled for code and mono labels, ligatures off ----
pub const MONO: &str = "JetBrains Mono";
static MONO_REGULAR: &[u8] = include_bytes!("../../../assets/fonts/jetbrains-mono/JetBrainsMono-Regular.ttf");
static MONO_BOLD: &[u8] = include_bytes!("../../../assets/fonts/jetbrains-mono/JetBrainsMono-Bold.ttf");
// Noto Sans CJK JP (SIL OFL, assets/fonts/noto-sans-cjk-jp, subset by scripts/fetch-cjk-font.sh to JIS X 0208 and the catalog's Japanese):
// Linux only, where a machine may have no CJK font at all (Japanese drew as boxes); macOS and Windows always have one. Its family name is
// cosmic-text's own fallback for Han in Japanese, and a font of last resort for kana and Han in any locale; an installed CJK font still comes first.
pub const CJK: &str = "Noto Sans CJK JP";
#[cfg(target_os = "linux")]
static CJK_FACES: [&[u8]; 2] = [include_bytes!("../../../assets/fonts/noto-sans-cjk-jp/NotoSansCJKjp-Regular.subset.otf"), include_bytes!("../../../assets/fonts/noto-sans-cjk-jp/NotoSansCJKjp-Bold.subset.otf")];
#[cfg(not(target_os = "linux"))]
static CJK_FACES: [&[u8]; 0] = [];
/// The editor interface's two typefaces (screens/shell.rs), both SIL OFL 1.1: DINish for its bars, tabs and headings, Roboto for everything read in bulk.
pub const DIN: &str = "DINish"; // i18n-ok: a font name
static DIN_FACES: [&[u8]; 4] = [include_bytes!("../../../assets/fonts/dinish/DINish-Regular.ttf"), include_bytes!("../../../assets/fonts/dinish/DINish-Medium.ttf"), include_bytes!("../../../assets/fonts/dinish/DINish-SemiBold.ttf"), include_bytes!("../../../assets/fonts/dinish/DINish-Bold.ttf")];
static ROBOTO_FACES: [&[u8]; 4] = [include_bytes!("../../../assets/fonts/roboto/Roboto-Regular.ttf"), include_bytes!("../../../assets/fonts/roboto/Roboto-Medium.ttf"), include_bytes!("../../../assets/fonts/roboto/Roboto-SemiBold.ttf"), include_bytes!("../../../assets/fonts/roboto/Roboto-Bold.ttf")];
/// Registers the bundled faces; logs GPUI_LOG {"font":...,"loaded":bool} for each family (loudly false when the family did not appear).
pub fn load_fonts(cx: &mut App) {
    let mut sets: Vec<(&str, Vec<&'static [u8]>)> = vec![(MONO, vec![MONO_REGULAR, MONO_BOLD])];
    sets.push((DIN, DIN_FACES.to_vec())); sets.push(("Roboto", ROBOTO_FACES.to_vec())); // i18n-ok: a font name
    let have_cjk = !CJK_FACES.is_empty() && cx.text_system().all_font_names().iter().any(|n| n == CJK);
    if !CJK_FACES.is_empty() && !have_cjk { sets.push((CJK, CJK_FACES.to_vec())); }
    for (family, faces) in sets {
        let added = cx.text_system().add_fonts(faces.into_iter().map(std::borrow::Cow::Borrowed).collect());
        let loaded = added.is_ok() && cx.text_system().all_font_names().iter().any(|n| n == family);
        match added { Ok(()) => eprintln!("GPUI_LOG {{\"font\":\"{family}\",\"loaded\":{loaded}}}"), Err(e) => eprintln!("GPUI_LOG {{\"font\":\"{family}\",\"loaded\":false,\"error\":{}}}", Value::String(format!("{e:#}"))) }
    }
    if have_cjk { eprintln!("GPUI_LOG {{\"font\":\"{CJK}\",\"loaded\":true}}"); }
}
/// JetBrains Mono with ligatures (calt) off; CJK and anything it lacks falls back (on Linux to the bundled Noto Sans CJK JP when nothing installed has it).
pub fn mono_font() -> Font {
    Font { family: MONO.into(), features: FontFeatures::disable_ligatures(), fallbacks: None, weight: FontWeight::NORMAL, style: FontStyle::Normal }
}

// ---- generated assets (cat rigs, icons): found beside the binary, loud when missing --------------------
/// BACKPLANE_GPUI_ASSETS, else `assets/` beside the binary (try.sh copies it); debug builds also try the repo's build folder.
pub fn assets_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let mut c: Vec<PathBuf> = Vec::new();
        if let Some(d) = std::env::var_os("BACKPLANE_GPUI_ASSETS") { c.push(PathBuf::from(d)); }
        if let Some(p) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.join("assets"))) { c.push(p); }
        #[cfg(debug_assertions)] // a debug build run from the repo; a release build never looks outside its own folder
        /* i18n-ok: svg markup, env names and log lines */ c.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../build/gpui/linux/assets"));
        c.iter().find(|d| d.join("icons.json").is_file()).cloned().unwrap_or_else(|| c.into_iter().next().unwrap_or_default())
    }).clone()
}
/// A message when the generated assets are not there; logged as GPUI_LOG and shown in the window.
pub fn assets_missing() -> Option<String> {
    let d = assets_dir();
    let mut missing = Vec::new();
    if !d.join("icons.json").is_file() { missing.push("icons.json"); }
    if !d.join("cat-rigs").is_dir() { missing.push("cat-rigs/"); }
    if missing.is_empty() { return None; }
    /* i18n-ok: the log line; the window gets the catalog's words */ let m = format!("assets missing in {}: {}", d.display(), missing.join(", "));
    eprintln!("GPUI_LOG {{\"asset_missing\":{}}}", Value::String(m));
    Some(crate::i18n::tf("gpui.assets.missing", &[("dir", d.display().to_string().into()), ("files", missing.join(", ").into())]))
}
fn log_once(what: String) {
    static SEEN: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);
    if SEEN.lock().unwrap().get_or_insert_with(Default::default).insert(what.clone()) { eprintln!("GPUI_LOG {{\"asset_missing\":{}}}", Value::String(what)); }
}

/// icons.json as read: name -> its layers (`d`, `fill`), read once.
fn icons() -> &'static HashMap<String, Value> {
    static ICONS: std::sync::OnceLock<HashMap<String, Value>> = std::sync::OnceLock::new();
    ICONS.get_or_init(|| std::fs::read_to_string(assets_dir().join("icons.json")).ok().and_then(|t| serde_json::from_str::<HashMap<String, Value>>(&t).ok()).unwrap_or_default())
}
/// The icons as SVG files for GPUI's renderer (`icon/<name>.svg`, made from icons.json): GPUI rasterizes each once per size into its sprite
/// atlas, so a frame draws an icon as one sprite instead of tessellating its paths again (40-odd icons on screen, every frame).
pub struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        #[cfg(feature = "kicad-blood")]
        if let Some(svg) = kicad_blood_gpui::ui::load_icon_asset(path) { return Ok(Some(svg)) }
        Ok(path.strip_prefix("icon/").and_then(|p| p.strip_suffix(".svg")).and_then(icon_svg).map(|s| std::borrow::Cow::Owned(s.into_bytes())))
    }
    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> { Ok(Vec::new()) }
}
/// A Lucide icon as an SVG: its layers on the 24 x 24 grid, a 2-unit round stroke or a filled layer (even-odd).
fn icon_svg(name: &str) -> Option<String> {
    let layers = icons().get(name)?.as_array()?;
    let esc = |d: &str| d.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    let body: String = layers.iter().map(|l| { let d = esc(l["d"].as_str().unwrap_or(""));
        /* i18n-ok: svg markup, env names and log lines */ if l["fill"] == true { format!(r#"<path d="{d}" fill="black" fill-rule="evenodd" stroke="none"/>"#) } else { format!(r#"<path d="{d}"/>"#) } }).collect();
    /* i18n-ok: svg markup, env names and log lines */ Some(format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#))
}
/// The icon set's own name for `name` (a hub-sent name, say), if the set has it.
pub fn icon_name(name: &str) -> Option<&'static str> { icons().get_key_value(name).map(|(k, _)| k.as_str()) }
/// A Lucide icon, `size` px square, in `color` (a sprite GPUI keeps per size: `Assets`).
/// Whether icons.json has this icon (a name it lacks draws nothing: callers that must show something fall back, screens/badge.rs `drawable`).
pub fn has_icon(name: &str) -> bool { icons().contains_key(name) }
pub fn icon(name: &'static str, size: f32, color: Rgba) -> AnyElement {
    if !icons().contains_key(name) {
        /* i18n-ok: svg markup, env names and log lines */ log_once(format!("icon {name} not in icons.json"));
        return div().size(px(size)).into_any_element();
    };
    canvas(|_, _, _| (), move |b: Bounds<Pixels>, _, window: &mut Window, cx| {
        if rects_on() { report(&format!("icon:{name}"), b, window.scale_factor()); }
        let _ = window.paint_svg(b, SharedString::from(format!("icon/{name}.svg")), TransformationMatrix::unit(), color.into(), cx);
    }).size(px(size)).into_any_element()
}

/// Rigs by (look, mood): loaded once from the generated folder, at most 64 kept.
/// Rigs by (look, mood, colour), the colour a bot's "#rrggbb" or "" (its coat's own).
pub struct Cats { dir: PathBuf, cache: HashMap<(u32, String, Option<u32>), Option<Arc<Rig>>> }
impl Cats {
    pub fn new() -> Self { Cats { dir: assets_dir().join("cat-rigs"), cache: HashMap::new() } }
    pub fn rig(&mut self, seed: u64, mood: &str, color: &str) -> Option<Arc<Rig>> {
        let look = (seed % crate::cat::LOOKS) as u32; let tint = crate::cat::parse_color(color);
        if self.cache.len() > 64 { self.cache.clear(); }
        let moving = matches!(mood, "work" | "think" | "wait" | "talk");
        let dir = self.dir.clone();
        let r = self.cache.entry((look, mood.to_string(), tint)).or_insert_with(|| load_rig(&dir, look, mood, moving, tint).map(Arc::new)).clone();
        /* i18n-ok: svg markup, env names and log lines */ if r.is_none() { log_once(format!("cat rig {look}-{mood} missing in {}", dir.display())); }
        r
    }
}
/// A moving cat's next pose comes this long after the last: 15 a second, not every display frame (each one draws only the crew pane, not the project list).
pub const CAT_STEP: std::time::Duration = std::time::Duration::from_millis(66);
/// Ask the view a moving cat is drawn in to draw again in CAT_STEP: one wait per window, however many views draw a cat, so all of them step in one
/// frame. That view should be the cat's own (screens/sidetabs.rs `bot_cat`): a notify of the root redraws every part of the window (part.rs).
fn cat_tick(window: &mut Window, cx: &mut App) {
    type Views = std::collections::HashSet<Option<EntityId>>;
    thread_local! { static WAITING: std::cell::RefCell<HashMap<WindowId, Views>> = Default::default(); }
    let (win, view) = (window.window_handle().window_id(), window.try_current_view());
    let waits = WAITING.with(|w| { let mut w = w.borrow_mut(); let waits = w.contains_key(&win); w.entry(win).or_default().insert(view); waits });
    if waits { return }
    window.spawn(cx, async move |cx| {
        cx.background_executor().timer(CAT_STEP).await; prof_cause!("anim.cat");
        let views = WAITING.with(|w| w.borrow_mut().remove(&win)).unwrap_or_default();
        let _ = cx.update(|window, cx| for view in views { match view {
            Some(v) => cx.notify(v),
            None => window.refresh(),
        } });
    }).detach();
}
/// A cat, `size` px square. Only a moving mood asks for another frame (at CAT_STEP), so an idle window never repaints.
pub fn cat(rig: Option<Arc<Rig>>, mood: &str, size: f32, started: std::time::Instant, name: String) -> AnyElement {
    cat_with_dy(rig, mood, size, started, name, 0.0, false)
}
/// A cat, `size` px square, shifted vertically by `dy_px` inside its canvas (no layout shift). A `held` cat keeps its first pose even when its mood
/// moves, and asks for no frame: a bot that has waited on the person past its hops (screens/sidetabs.rs `attention_moves`) costs nothing while it waits.
pub fn cat_with_dy(rig: Option<Arc<Rig>>, mood: &str, size: f32, started: std::time::Instant, name: String, dy_px: f32, held: bool) -> AnyElement {
    let away = mood == "away";
    match rig {
        Some(rig) => canvas(|_, _, _| (), move |b: Bounds<Pixels>, _, window: &mut Window, cx| {
            report(&name, b, window.scale_factor());
            // scrolled out of its pane: nothing to draw and no step to ask for (the scroll that brings it back draws the pane again)
            if b.intersect(&window.content_mask().bounds).is_empty() { return }
            let moving = rig.moving && !held;
            let ms = if moving { started.elapsed().as_secs_f32() * 1000.0 } else { 0.0 };
            let fx = Fx { dy: dy_px * (64.0 / size.max(1.0)), ..Fx::NONE };
            paint_cat_fx(window, b, &rig, ms, size, if away { 0.5 } else { 1.0 }, fx);
            if moving { cat_tick(window, cx); }
        }).size(px(size)).into_any_element(),
        None => div().size(px(size)).into_any_element(),
    }
}

// ---- layout probes (G3): the rectangle of a stable region, in check mode only -------------------
static LAYOUT: std::sync::Mutex<Option<std::collections::BTreeMap<String, [f32; 4]>>> = std::sync::Mutex::new(None);
/// An invisible overlay that records its parent's rectangle when painted (physical px); does nothing outside check mode.
pub fn probe(name: &'static str) -> AnyElement {
    canvas(|_, _, _| (), move |b: Bounds<Pixels>, _, window: &mut Window, _| {
        if !rects_on() { return; }
        let s = window.scale_factor();
        LAYOUT.lock().unwrap().get_or_insert_with(Default::default).insert(name.to_string(), [f32::from(b.origin.x) * s, f32::from(b.origin.y) * s, f32::from(b.size.width) * s, f32::from(b.size.height) * s]);
    }).absolute().top_0().left_0().size_full().into_any_element()
}
/// A probe's region is gone (an overlay shut): its rectangle leaves the snapshot.
pub fn forget(name: &str) { if rects_on() { if let Some(m) = LAYOUT.lock().unwrap().as_mut() { m.remove(name); } } }
/// The recorded rectangles as a JSON object {name:{x,y,w,h}}.
pub fn layout_snapshot() -> String {
    let g = LAYOUT.lock().unwrap();
    let m: serde_json::Map<String, Value> = g.iter().flatten().map(|(k, r)| (k.clone(), serde_json::json!({"x": r[0], "y": r[1], "w": r[2], "h": r[3]}))).collect();
    Value::Object(m).to_string()
}

// ---- control rectangles (G6): the window rectangle of each registered control, in check mode only ------------
static CTL_RECTS: std::sync::Mutex<Option<std::collections::HashMap<String, ([f32; 4], u64)>>> = std::sync::Mutex::new(None);
/// The frame the probes now painted belong to; the last whole frame's are what is on screen (drawn_marks closes a frame). A control no longer
/// drawn is no longer reported: before, its last place stayed, and a test pressed where it had been (real_use clicked the sidebar's row of
/// the other thread where the shown thread's row now is)
static PROBE_FRAME: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static PROBE_DONE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// A frame was painted: what it drew is what is on screen.
pub fn probes_frame_done() { let f = PROBE_FRAME.fetch_add(1, std::sync::atomic::Ordering::SeqCst); PROBE_DONE.store(f, std::sync::atomic::Ordering::SeqCst); }
/// An invisible overlay recording its parent control's rectangle (physical window px) under the control's id.
pub fn probe_rect(id: String) -> AnyElement {
    canvas(|_, _, _| (), move |b: Bounds<Pixels>, _, window: &mut Window, _| {
        // A rail row outside the scrolling pages must never supply a click target over the pinned tools.
        if id.starts_with("rail:") && b.intersect(&window.content_mask().bounds) != b { return; }
        let s = window.scale_factor();
        let mut g = CTL_RECTS.lock().unwrap();
        let m = g.get_or_insert_with(Default::default);
        if m.len() > 2048 { m.clear(); }
        m.insert(id, ([f32::from(b.origin.x) * s, f32::from(b.origin.y) * s, f32::from(b.size.width) * s, f32::from(b.size.height) * s], PROBE_FRAME.load(std::sync::atomic::Ordering::SeqCst)));
    }).absolute().top_0().left_0().size_full().into_any_element()
}
/// A menu that closed (or opened anew): its entries' probes go, so a test never presses where an entry of an earlier menu was drawn (a stale
/// `run-on:New thread on boat-hub` over what is now another entry).
pub fn forget_probes(prefix: &str) { if let Some(m) = CTL_RECTS.lock().unwrap().as_mut() { m.retain(|k, _| !k.starts_with(prefix)); } }
/// The controls on screen: those the last whole painted frame drew (and any drawn since).
pub fn ctl_rects() -> std::collections::HashMap<String, [f32; 4]> {
    let done = PROBE_DONE.load(std::sync::atomic::Ordering::SeqCst);
    CTL_RECTS.lock().unwrap().as_ref().map(|m| m.iter().filter(|(_, (_, f))| *f >= done).map(|(k, (r, _))| (k.clone(), *r)).collect()).unwrap_or_default()
}

#[cfg(test)]
mod generated_assets_tests {
    use std::path::Path;
    /// Every icon the client names in its code is in the repo's assets/icons.json, and every cat rig is there (assets/GENERATED.md): a release
    /// archive carries these files as they are, and without them the client draws empty boxes ("icon X not in icons.json").
    #[test] fn the_generated_assets_cover_what_the_client_draws() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let icons: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(root.join("icons.json")).expect("assets/icons.json")).expect("icons.json is JSON");
        let mut used = std::collections::BTreeSet::new(); let mut todo = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(d) = todo.pop() { for e in std::fs::read_dir(&d).unwrap().flatten() { let p = e.path();
            if p.is_dir() { todo.push(p); continue } if p.extension().map_or(true, |x| x != "rs") { continue }
            let text = std::fs::read_to_string(&p).unwrap();
            for (at, w) in text.match_indices("ic(").chain(text.match_indices("icon(")) {
                // the call itself, not a word ending in it (metric(, topic( ...)
                if text[..at].chars().last().map_or(false, |c| c.is_alphanumeric() || c == '_') { continue }
                let rest = &text[at + w.len()..text.len().min(at + 48)]; let Some(q) = rest.find('"') else { continue };
                // the first argument (icon("x") or ic(light, "x")), not a colour further on (c("accent"))
                let pre = rest[..q].trim(); if !(pre.is_empty() || (pre.ends_with(',') && pre[..pre.len() - 1].chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.'))) { continue }
                let name: String = rest[q + 1..].chars().take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-').collect();
                if !name.is_empty() && rest[q + 1 + name.len()..].starts_with('"') { used.insert(name); }
            } } }
        assert!(used.len() >= 10, "the scan found the icon names: {used:?}");
        let missing: Vec<_> = used.iter().filter(|n| icons.get(n.as_str()).is_none()).collect();
        assert!(missing.is_empty(), "icons the client names but assets/icons.json lacks: {missing:?}");
        let rigs = std::fs::read_dir(root.join("cat-rigs")).expect("assets/cat-rigs").count(); assert_eq!(rigs, 72 * 8, "a rig for every look and mood");
    }
}

#[cfg(test)]
mod cjk_font_tests {
    /// The characters a font's cmap maps (format 4 and 12 subtables), read straight from the OpenType tables.
    fn mapped(font: &[u8]) -> std::collections::HashSet<u32> {
        let u16at = |o: usize| u16::from_be_bytes([font[o], font[o + 1]]) as usize;
        let u32at = |o: usize| u32::from_be_bytes([font[o], font[o + 1], font[o + 2], font[o + 3]]) as usize;
        let cmap = (0..u16at(4)).map(|i| 12 + 16 * i).find(|&r| &font[r..r + 4] == b"cmap").map(|r| u32at(r + 8)).expect("a cmap table");
        let mut out = std::collections::HashSet::new();
        for i in 0..u16at(cmap + 2) {
            let st = cmap + u32at(cmap + 4 + 8 * i + 4);
            match u16at(st) {
                4 => { let n = u16at(st + 6) / 2; let (ends, starts) = (st + 14, st + 16 + 2 * n); let (deltas, ranges) = (starts + 2 * n, starts + 4 * n);
                    for s in 0..n { for c in u16at(starts + 2 * s)..=u16at(ends + 2 * s) { if c == 0xffff { continue }
                        let ro = u16at(ranges + 2 * s);
                        let g = if ro == 0 { (c + u16at(deltas + 2 * s)) & 0xffff } else { let gi = u16at(ranges + 2 * s + ro + 2 * (c - u16at(starts + 2 * s))); if gi == 0 { 0 } else { (gi + u16at(deltas + 2 * s)) & 0xffff } };
                        if g != 0 { out.insert(c as u32); } } } }
                12 => { for g in 0..u32at(st + 12) { let o = st + 16 + 12 * g; for c in u32at(o)..=u32at(o + 4) { out.insert(c as u32); } } }
                _ => {}
            }
        }
        out
    }
    /// Japanese script: CJK symbols and punctuation, kana, the unified ideographs, full- and half-width forms. Arrows and other symbols in the
    /// catalog are not in Noto Sans CJK and fall back to the other fonts as before.
    fn is_cjk(c: char) -> bool { matches!(c as u32, 0x3000..=0x30ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0xff00..=0xffef) }
    /// The Linux client's bundled Japanese font (subset by scripts/fetch-cjk-font.sh) has every character the Japanese catalog draws, and JIS
    /// level 1 kanji and the kana: a machine with no CJK font would show boxes for any it lacked. A failure: run scripts/fetch-cjk-font.sh again.
    #[test] fn bundled_cjk_font_covers_the_catalog() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/noto-sans-cjk-jp");
        for face in ["NotoSansCJKjp-Regular.subset.otf", "NotoSansCJKjp-Bold.subset.otf"] {
            let font = std::fs::read(dir.join(face)).expect(face);
            let has = mapped(&font);
            let missing: String = crate::i18n::JA_MSG.chars().filter(|c| is_cjk(*c) && !has.contains(&(*c as u32))).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
            assert!(missing.is_empty(), "{face} lacks the Japanese {missing:?} of i18n/ja.msg: run scripts/fetch-cjk-font.sh");
            for c in "あいうえおアイウエオ日本語亜唖娃阿哀愛挨姶逢葵茜穐悪握渥旭葦芦鯵梓圧斡扱宛姐虻飴絢綾鮎或粟袷安庵按暗案闇鞍杏腕湾" .chars() { assert!(has.contains(&(c as u32)), "{face} lacks {c}"); }
        }
        assert!(std::fs::read_to_string(dir.join("OFL.txt")).unwrap().contains("SIL OPEN FONT LICENSE"), "OFL.txt holds the licence");
        #[cfg(target_os = "linux")] assert_eq!(super::CJK_FACES.len(), 2, "the Linux client compiles both faces in");
    }
}

#[cfg(test)]
mod provider_mark_tests {
    /// Each built-in agent's mark parses, and its points stay inside its own box (a misread arc or number flies out of it).
    #[test] fn every_agent_has_a_mark_inside_its_box() {
        for p in ["claude", "codex", "grok", "muse", "antigravity", "opencode", "pi", "omp", "deepseek"] {
            let m = super::mark_info(p).unwrap_or_else(|| panic!("{p}"));
            assert!(m.segs.len() > 3, "{p}");
            let all: Vec<f32> = m.segs.iter().flat_map(|s| match *s {
                super::Seg::M(x, y) | super::Seg::L(x, y) => vec![x, y], super::Seg::C(a, b, c, d, x, y) => vec![a, b, c, d, x, y],
                super::Seg::Q(a, b, x, y) => vec![a, b, x, y], super::Seg::A(_, _, _, _, _, x, y) => vec![x, y], super::Seg::Z => vec![] }).collect();
            let side = m.vb[2].max(m.vb[3]);
            assert!(all.iter().all(|v| *v > -side * 0.1 && *v < side * 1.1), "{p}: {all:?}");
        }
    }
}
