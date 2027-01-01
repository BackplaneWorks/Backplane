//! Redlines use the caller's held plot, never a path supplied by an RPC.
//! Convert plot micrometres once. All intersection work is in design mm.
use super::{
    plot::Chunk,
    plotgen::{field, pin_of},
};
use bp_kicad_core::ae_theme;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::{collections::BTreeSet, path::PathBuf};
use tiny_skia::*;
type Pt = [f32; 2];
#[derive(Deserialize, Serialize)]
struct Mark {
    tool: String,
    #[serde(default = "normal_width")]
    stroke_px: f32,
    intent: String,
    color: u32,
    points: Vec<Pt>,
    /// Only a Text mark: the height of its letters, in design mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text_mm: Option<f32>,
}
fn normal_width() -> f32 {
    2.6
}
#[derive(Deserialize)]
struct Request {
    key: String,
    #[serde(default)]
    source_file: String,
    thread: String,
    note: String,
    center: Pt,
    size: Pt,
    scale: f32,
    off: u32,
    dim: u32,
    lift: u32,
    light: bool,
    marks: Vec<Mark>,
    #[serde(default)]
    preview: bool,
    #[serde(default)]
    labels: Vec<String>,
}
fn sub(a: Pt, b: Pt) -> Pt {
    [a[0] - b[0], a[1] - b[1]]
}
fn cross(a: Pt, b: Pt) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}
fn dot(a: Pt, b: Pt) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}
fn near(p: Pt, a: Pt, b: Pt, r: f32) -> bool {
    let d = sub(b, a);
    let v = sub(p, a);
    let t = (dot(d, v) / dot(d, d).max(1e-20)).clamp(0., 1.);
    let e = sub(v, [d[0] * t, d[1] * t]);
    dot(e, e) <= r * r
}
fn edges(p: &[Pt], closed: bool) -> impl Iterator<Item = (Pt, Pt)> + '_ {
    p.iter()
        .copied()
        .zip(p.iter().copied().cycle().skip(1))
        .take(if closed || p.len() == 1 {
            p.len()
        } else {
            p.len() - 1
        })
}
fn inside(p: Pt, q: &[Pt]) -> bool {
    edges(q, true)
        .filter(|(a, b)| {
            (a[1] > p[1]) != (b[1] > p[1])
                && p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
        })
        .count()
        % 2
        == 1
}
fn bounds(p: &[Pt]) -> [f32; 4] {
    p.iter()
        .fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, [x, y]| {
            [b[0].min(*x), b[1].min(*y), b[2].max(*x), b[3].max(*y)]
        })
}
fn overlaps(a: [f32; 4], b: [f32; 4], r: f32) -> bool {
    a[0] <= b[2] + r && a[1] <= b[3] + r && b[0] <= a[2] + r && b[1] <= a[3] + r
}
// Same title;field=value grammar as the viewer inspector. Keep the original
// title for unfamiliar piece types and expose pad numbers separately.
fn hit(info: &str) -> Value {
    let mut parts = info.split(';');
    let title = parts.next().unwrap_or_default();
    let mut obj = json!({"kind":title});
    if let Some(pad) = title.strip_prefix("pad ") {
        obj["kind"] = json!("pad");
        obj["pad"] = json!(pad)
    }
    for (k, v) in parts.filter_map(|p| p.split_once('=')) {
        match k {
            "g" => {
                let (src, group) = v.split_once('\u{1}').unwrap_or(("", v));
                obj["group"] = json!(group);
                if !src.is_empty() {
                    obj["sheet"] = json!(src)
                }
            }
            "ref" => obj["refdes"] = json!(v),
            _ => obj[k] = json!(v),
        }
    }
    obj
}
fn simple_polygon(p: &[Pt]) -> bool {
    if p.len() < 3 || p.len() > 1024 {
        return false;
    }
    let mut area = 0.;
    for (i, (a, b)) in edges(p, true).enumerate() {
        if a == b {
            return false;
        }
        area += cross(sub(a, p[0]), sub(b, p[0]));
        for (j, (c, d)) in edges(p, true).enumerate().skip(i + 2) {
            if i == 0 && j == p.len() - 1 {
                continue;
            }
            if overlaps(bounds(&[a, b]), bounds(&[c, d]), 0.)
                && cross(sub(b, a), sub(c, a)) * cross(sub(b, a), sub(d, a)) <= 0.
                && cross(sub(d, c), sub(a, c)) * cross(sub(d, c), sub(b, c)) <= 0.
            {
                return false;
            }
        }
    }
    area.abs() > 1e-8
}
struct Region {
    p: Vec<Pt>,
    closed: bool,
    b: [f32; 4],
    hits: BTreeSet<String>,
}
impl Region {
    fn new(m: &Mark) -> Result<Self, &'static str> {
        let count = m.points.len();
        let closed = matches!(m.tool.as_str(), "Box" | "Ellipse" | "Polygon" | "Text");
        if !match m.tool.as_str() {
            "Pin" => count == 1,
            "Pen" => count >= 1,
            "Polygon" => count >= 3,
            "Box" | "Ellipse" | "Arrow" | "Text" => count == 2,
            _ => false,
        } {
            return Err("Incomplete markup");
        }
        let [x, y] = m.points[0];
        let [u, v] = m.points[count - 1];
        let p = match m.tool.as_str() {
            "Box" | "Text" => vec![[x, y], [u, y], [u, v], [x, v]],
            "Ellipse" => (0..96)
                .map(|i| {
                    let (s, c) = (i as f32 * std::f32::consts::TAU / 96.).sin_cos();
                    [(x + u + (u - x) * c) / 2., (y + v + (v - y) * s) / 2.]
                })
                .collect(),
            _ => m.points.clone(),
        };
        if closed && m.intent == "Placement" && !simple_polygon(&p) {
            return Err("Redraw the placement area without crossing or repeating vertices");
        }
        Ok(Self {
            b: bounds(&p),
            p,
            closed,
            hits: Default::default(),
        })
    }
    fn touches(&self, q: &[Pt], fill: bool, r: f32) -> bool {
        (self.closed && inside(q[0], &self.p))
            || (fill && inside(self.p[0], q))
            || edges(&self.p, self.closed).any(|(a, b)| {
                edges(q, fill).any(|(c, d)| {
                    let ab = sub(b, a);
                    let cd = sub(d, c);
                    (cross(ab, sub(c, a)) * cross(ab, sub(d, a)) < 0.
                        && cross(cd, sub(a, c)) * cross(cd, sub(b, c)) < 0.)
                        || near(a, c, d, r)
                        || near(b, c, d, r)
                        || near(c, a, b, r)
                        || near(d, a, b, r)
                })
            })
    }
}
fn var(d: &mut &[u8]) -> Option<u32> {
    let mut v = 0;
    for shift in (0..32).step_by(7) {
        let (&a, rest) = d.split_first()?;
        *d = rest;
        v |= ((a & 127) as u32) << shift;
        if a < 128 {
            return Some(v);
        }
    }
    None
}
fn decode(ch: &Chunk, mut visit: impl FnMut(usize, &[Pt])) -> Option<()> {
    let mut d = ch.d.as_slice();
    let mut pos = [0i32; 2];
    let mut pts = vec![];
    while !d.is_empty() {
        let i = var(&mut d)?;
        let n = if ch.mode == 2 { 1 } else { var(&mut d)? };
        pts.clear();
        for _ in 0..n {
            for x in &mut pos {
                let z = var(&mut d)?;
                *x = x.wrapping_add(((z >> 1) as i32) ^ -((z & 1) as i32));
            }
            pts.push(pos.map(|v| v as f32 / 1000.))
        }
        if !pts.is_empty() {
            visit(i as usize, &pts)
        }
    }
    Some(())
}
// As in plotgen::info_find the index counts Unicode characters, not bytes.
fn index(mut t: &str) -> std::collections::HashMap<u32, Vec<&str>> {
    let mut out = std::collections::HashMap::new();
    while let Some((sig, r)) = t.split_once(' ') {
        let Some((n, r)) = r.split_once(' ') else {
            break;
        };
        let Ok(n) = n.parse::<usize>() else { break };
        let end = r.char_indices().nth(n).map_or(r.len(), |(i, _)| i);
        if let Ok(k) = sig.parse() {
            out.insert(k, r[..end].split('\0').collect());
        }
        t = r[end..].strip_prefix('\n').unwrap_or(&r[end..]);
    }
    out
}
// Resolve connectivity once per view, preserving group IDs even without a board.
fn group_nets<'a>(sch: &HashMap<u32, Vec<&'a str>>, board: &'a str) -> HashMap<&'a str, &'a str> {
    let pads: HashMap<_, _> = index(board)
        .into_values()
        .flatten()
        .filter_map(|n| Some((pin_of(n)?, field(n, "net")?)))
        .collect();
    let items = sch.values().flatten().copied();
    let power: HashMap<_, _> = items
        .clone()
        .filter_map(|n| Some((field(n, "ref")?.strip_prefix("#PWR")?, field(n, "value")?)))
        .collect();
    let mut out = HashMap::new();
    for n in items {
        let Some(g) = field(n, "g") else { continue };
        if let Some(net) = pin_of(n)
            .and_then(|p| pads.get(&p).copied())
            .filter(|v| !v.is_empty())
        {
            out.insert(g, net);
        } else if let Some(name) = field(n, "symbol")
            .and_then(|r| r.strip_prefix("#PWR"))
            .and_then(|r| power.get(r).copied())
            .or_else(|| {
                if n.split(';').next()?.ends_with("label") {
                    field(n, "text")
                } else {
                    None
                }
            })
        {
            out.entry(g).or_insert(name);
        }
    }
    out
}
fn paint(color: u32, a: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8((color >> 16) as u8, (color >> 8) as u8, color as u8, a);
    p
}
fn draw(img: &mut Pixmap, p: &[Pt], closed: bool, width: f32, color: u32, a: u8) {
    let mut b = PathBuilder::new();
    let [x, y] = p[0];
    if p.len() == 1 {
        b.push_circle(x, y, (width / 2.).max(0.6))
    } else {
        b.move_to(x, y);
        for [x, y] in &p[1..] {
            b.line_to(*x, *y)
        }
        if closed {
            b.close()
        }
    }
    let Some(path) = b.finish() else { return };
    if width == 0. || p.len() == 1 {
        img.fill_path(
            &path,
            &paint(color, a),
            FillRule::EvenOdd,
            Transform::identity(),
            None,
        )
    } else {
        img.stroke_path(
            &path,
            &paint(color, a),
            &Stroke {
                width,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            },
            Transform::identity(),
            None,
        )
    }
}
fn caption(img: &mut Pixmap, text: &str, [x, y]: Pt, h: f32, ink: u32, centered: bool) {
    use bp_kicad_core::{board::Prim, strokefont};
    for prim in strokefont::text_full(
        text,
        x,
        y,
        h,
        h * 0.91,
        h * 0.14,
        0.,
        centered as u32,
        1,
        false,
        false,
    ) {
        if let Prim::Line { ps, w } = prim {
            let pts = ps.iter().map(|p| [p.x, p.y]).collect::<Vec<_>>();
            if !pts.is_empty() {
                draw(img, &pts, false, w, ink, 255)
            }
        }
    }
}
/// The lines of `text` in a box `w` wide, broken at spaces and inside a word only when the word alone is too long.
fn wrap(text: &str, size: f32, w: f32) -> Vec<String> {
    let wide = |t: &str| bp_kicad_core::strokefont::width(t, size * 0.91) > w;
    let mut out = vec![];
    for row in text.lines() {
        let mut line = String::new();
        for word in row.split_whitespace() {
            let next = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if !wide(&next) {
                line = next;
                continue;
            }
            if !line.is_empty() {
                out.push(std::mem::take(&mut line));
            }
            for c in word.chars() {
                line.push(c);
                if line.chars().count() > 1 && wide(&line) {
                    line.pop();
                    out.push(std::mem::replace(&mut line, c.to_string()));
                }
            }
        }
        out.push(line);
    }
    out
}
const LINE: f32 = 1.5;
/// A text box: all of its words, the letters no larger than `size` and smaller when the box is small for them. Below a readable size the box grows down instead.
fn text_box(img: &mut Pixmap, b: [f32; 4], text: &str, size: f32, s: f32, ink: u32) -> [f32; 4] {
    let pad = 6. * s;
    let (w, h) = ((b[2] - b[0] - 2. * pad).max(8. * s), b[3] - b[1] - 2. * pad);
    let least = 9. * s;
    let mut size = size.max(least);
    let mut lines = wrap(text, size, w);
    while size > least && lines.len() as f32 * size * LINE > h {
        size = (size * 0.94).max(least);
        lines = wrap(text, size, w);
    }
    let b = [
        b[0],
        b[1],
        b[2],
        b[3].max(b[1] + 2. * pad + lines.len() as f32 * size * LINE),
    ];
    let edge = [[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]]];
    draw(img, &edge, true, 0., 0x101722, 225);
    draw(img, &edge, true, 1.4 * s, ink, 255);
    for (i, line) in lines.iter().enumerate() {
        caption(
            img,
            line,
            [b[0] + pad, b[1] + pad + (i as f32 + 0.5) * size * LINE],
            size,
            0xe4edf8,
            false,
        );
    }
    b
}
fn pin(img: &mut Pixmap, at: Pt, n: usize, s: f32, color: u32) {
    draw(img, &[at], false, 31. * s, 0x101722, 255);
    draw(img, &[at], false, 27. * s, color, 255);
    caption(
        img,
        &n.to_string(),
        at,
        if n < 10 { 14. } else { 11. } * s,
        0x101722,
        true,
    );
}
fn summary(hits: &Value) -> String {
    let mut result = Vec::new();
    for key in ["refdes", "net", "symbol"] {
        let names = hits
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|h| h[key].as_str())
            .collect::<BTreeSet<_>>();
        result.extend(names.into_iter().take(3));
    }
    if result.is_empty() {
        result.extend(
            hits.as_array()
                .into_iter()
                .flatten()
                .filter_map(|h| h["kind"].as_str())
                .take(1),
        )
    }
    result.join(" · ").chars().take(60).collect()
}
fn footer(
    img: &mut Pixmap,
    r: &Request,
    layers: &BTreeSet<String>,
    s: f32,
) -> Result<(), &'static str> {
    let w = img.width();
    let h = img.height();
    let sw = w as f32 / s;
    let mut canvas = Pixmap::new(w, h + (54. * s).ceil() as u32).ok_or("Invalid image size")?;
    canvas.fill(Color::from_rgba8(16, 23, 34, 255));
    canvas.draw_pixmap(
        0,
        0,
        img.as_ref(),
        &PixmapPaint::default(),
        Transform::identity(),
        None,
    );
    let y = h as f32;
    let sch = r.key.starts_with("1|");
    let name = r
        .source_file
        .rsplit('|')
        .next()
        .and_then(|p| std::path::Path::new(p).file_name())
        .and_then(|p| p.to_str())
        .unwrap_or(if sch { "Schematic" } else { "Board" });
    let names = layers
        .iter()
        .filter(|l| {
            (sch && matches!(l.as_str(), "wire" | "pin" | "body" | "label"))
                || l.ends_with(".Cu")
                || *l == "Pads"
        })
        .take(5)
        .cloned()
        .collect::<Vec<_>>()
        .join("  ");
    let label = format!("{name}   /   {names}")
        .chars()
        .take(((sw - 145.) / 10.).max(0.) as usize)
        .collect::<String>();
    caption(
        &mut canvas,
        &label,
        [12. * s, y + 15. * s],
        10. * s,
        0xe4edf8,
        false,
    );
    if sw > 175. {
        let mm = 10f32.powf((80. / r.scale).log10().floor());
        let mm = mm
            * if mm * r.scale < 16. {
                5.
            } else if mm * r.scale < 40. {
                2.
            } else {
                1.
            };
        let x = (sw - 14.) * s;
        let a = x - mm * r.scale * s;
        draw(
            &mut canvas,
            &[
                [a, y + 13. * s],
                [a, y + 19. * s],
                [x, y + 19. * s],
                [x, y + 13. * s],
            ],
            false,
            1.6 * s,
            0xe4edf8,
            255,
        );
        caption(
            &mut canvas,
            &format!("{mm} mm"),
            [(a + x) / 2., y + 36. * s],
            9. * s,
            0xe4edf8,
            true,
        );
    }
    let mut x = 14.;
    let mut used = BTreeSet::new();
    for m in &r.marks {
        if !used.insert((&m.intent, m.color)) || x + 80. > sw - 100. {
            continue;
        }
        draw(
            &mut canvas,
            &[[x * s, y + 38. * s]],
            false,
            9. * s,
            m.color,
            255,
        );
        caption(
            &mut canvas,
            &m.intent,
            [(x + 10.) * s, y + 38. * s],
            10. * s,
            m.color,
            false,
        );
        x += m.intent.len() as f32 * 10. + 28.;
    }
    *img = canvas;
    Ok(())
}
pub(super) fn render(
    req: Value,
    mut chunks: Vec<Chunk>,
    infos: &str,
    board: &str,
    dir: PathBuf,
) -> Result<Value, &'static str> {
    let r: Request = serde_json::from_value(req).map_err(|_| "Invalid markup")?;
    let [w, h] = r.size;
    if ![w, h].iter().all(|v| (1.0..=16000.).contains(v))
        || !(0.00001..=1000000.).contains(&r.scale)
        || r.marks.is_empty()
        || r.marks.len() > 99
        || r.marks.iter().map(|m| m.points.len()).sum::<usize>() > 8192
        || r.labels.len() > 99
        || r.labels.iter().enumerate().any(|(i, v)| {
            let text = r.marks.get(i).is_some_and(|m| m.tool == "Text");
            v.len() > if text { 2000 } else { 200 }
        })
        || r.marks.iter().any(|m| {
            !(1.0..=8.0).contains(&m.stroke_px)
                || !matches!(
                    m.intent.as_str(),
                    "Issue" | "Keepout" | "Placement" | "Pour" | "Corridor"
                )
                || m.text_mm.is_some_and(|v| !(0.0..=1e5).contains(&v))
                || m.points
                    .iter()
                    .flatten()
                    .any(|x| !x.is_finite() || x.abs() > 3e6)
        })
        || r.note.len() > 16384
    {
        return Err("Reduce the markup size");
    }
    let mut regions = r
        .marks
        .iter()
        .map(Region::new)
        .collect::<Result<Vec<_>, _>>()?;
    let s = (3072. / w.max(h)).min(2.);
    let mut img =
        Pixmap::new((w * s).round() as u32, (h * s).round() as u32).ok_or("Invalid view")?;
    let sch = r.key.starts_with("1|");
    let kind = if sch { 1 } else { 0 };
    let bg = ae_theme::background(r.light, kind);
    img.fill(Color::from_rgba8(
        (bg >> 16) as u8,
        (bg >> 8) as u8,
        bg as u8,
        255,
    ));
    let project = |[x, y]: Pt| {
        [
            s * (w / 2. + (x - r.center[0]) * r.scale),
            s * (h / 2. + (y - r.center[1]) * r.scale),
        ]
    };
    let [x, y] = r.center;
    let dx = w / 2. / r.scale;
    let dy = h / 2. / r.scale;
    let viewport = [x - dx, y - dy, x + dx, y + dy];
    let index = index(infos);
    let nets = if sch {
        group_nets(&index, board)
    } else {
        HashMap::new()
    };
    let mut layers = BTreeSet::new();
    chunks.sort_by_key(|c| c.layer == r.lift);
    for c in chunks {
        let bit = 1u32.checked_shl(c.layer).unwrap_or(0);
        if bit & r.off != 0 {
            continue;
        }
        let layer = if sch {
            crate::present::viewer::SCH_LAYERS
                .get(c.layer as usize)
                .copied()
        } else {
            crate::present::viewer::BOARD_LAYERS
                .iter()
                .find(|l| l.0 == c.layer)
                .map(|l| l.1)
        };
        layers.insert(
            layer
                .map(str::to_owned)
                .unwrap_or_else(|| c.layer.to_string()),
        );
        let fill = c.mode == 0;
        let width = if fill { 0. } else { c.width as f32 / 1000. };
        let (color, alpha) = if !r.light || c.authored() || fill && c.width != 0 || r.key.starts_with("5|") {
            (c.rgb(), c.alpha)
        } else if sch {
            ae_theme::schematic_look(true, c.layer)
        } else {
            ae_theme::board_look(true, c.layer)
        };
        let a = if bit & r.dim != 0 { alpha / 4 } else { alpha };
        let names = index.get(&c.sig);
        decode(&c, |i, q| {
            let b = bounds(q);
            if let Some(name) = names.and_then(|v| v.get(i)).filter(|n| !n.is_empty()) {
                for reg in &mut regions {
                    let tol = width / 2. + if reg.p.len() == 1 { 5. } else { 1.5 } / r.scale;
                    if reg.hits.len() < 65
                        && overlaps(reg.b, b, tol)
                        && !reg.hits.contains(*name)
                        && reg.touches(q, fill, tol)
                    {
                        reg.hits.insert(name.to_string());
                    }
                }
            }
            if !r.preview && overlaps(viewport, b, width / 2.) {
                let pts = q.iter().copied().map(project).collect::<Vec<_>>();
                draw(
                    &mut img,
                    &pts,
                    fill,
                    if fill {
                        0.
                    } else {
                        (width * r.scale * s).max(0.8)
                    },
                    color,
                    a as u8,
                )
            }
        })
        .ok_or("Invalid plot")?;
    }
    let mut marks = vec![];
    let mut n = 0;
    let mut summaries = vec![];
    let mut badges = Vec::new();
    let mut pins = Vec::new();
    let mut texts = Vec::new();
    for (m, reg) in r.marks.iter().zip(regions) {
        let mut mark = json!(m);
        mark["hits"] = json!(reg
            .hits
            .iter()
            .take(64)
            .map(|n| {
                let mut h = hit(n);
                if let Some(net) = field(n, "g").and_then(|g| nets.get(g)) {
                    h["net"] = json!(net);
                }
                if n.starts_with("pin ") {
                    if let Some((part, pin)) = pin_of(n) {
                        h["refdes"] = json!(part);
                        h["pin"] = json!(pin);
                    }
                }
                h
            })
            .collect::<Vec<_>>());
        let desc = summary(&mark["hits"]);
        let label = r
            .labels
            .get(marks.len())
            .filter(|l| !l.trim().is_empty())
            .cloned()
            .unwrap_or_default();
        mark["label"] = json!(label);
        summaries.push(desc);
        if r.preview {
            marks.push(mark);
            continue;
        }
        if reg.hits.len() > 64 {
            mark["hits_truncated"] = json!(true)
        }
        if reg.closed && m.intent == "Placement" && !sch {
            mark["allowed_area"] = if m.tool == "Box" {
                json!(reg.b)
            } else {
                json!(reg.p)
            }
        }
        let p = reg.p.iter().copied().map(project).collect::<Vec<_>>();
        if m.tool == "Text" {
            let size = m.text_mm.filter(|v| *v > 0.).map_or(16. * s, |v| v * r.scale * s);
            texts.push((bounds(&p), label, size, m.color));
            marks.push(mark);
            continue;
        }
        if !label.is_empty() {
            let anchor = if m.tool == "Arrow" {
                p[0]
            } else if m.tool == "Pin" {
                p[0]
            } else {
                let b = bounds(&p);
                [b[0], b[1]]
            };
            badges.push((anchor, label, m.color, m.tool == "Pin"));
        }
        if m.tool == "Pin" {
            n += 1;
            mark["number"] = json!(n);
            pins.push((p[0], n, m.color))
        } else {
            if reg.closed {
                draw(
                    &mut img,
                    &p,
                    true,
                    0.,
                    m.color,
                    if m.intent == "Issue" { 12 } else { 31 },
                )
            }
            let mut lines = vec![p];
            if m.tool == "Arrow" {
                let [x, y] = lines[0][1];
                let [dx, dy] = sub(lines[0][0], [x, y]);
                let a = dy.atan2(dx);
                lines.push(
                    [a - 0.48, a, a + 0.48]
                        .map(|t| {
                            if t == a {
                                [x, y]
                            } else {
                                [x + 15. * s * t.cos(), y + 15. * s * t.sin()]
                            }
                        })
                        .to_vec(),
                )
            }
            if m.intent == "Corridor" {
                draw(&mut img, &lines[0], false, 18. * s, m.color, 72)
            }
            for (width, color) in [(m.stroke_px + 2.4, 0x101722), (m.stroke_px, m.color)] {
                for (i, line) in lines.iter().enumerate() {
                    if i == 0 && reg.closed && matches!(m.intent.as_str(), "Placement" | "Keepout")
                    {
                        let mut path = PathBuilder::new();
                        path.move_to(line[0][0], line[0][1]);
                        for p in &line[1..] {
                            path.line_to(p[0], p[1])
                        }
                        path.close();
                        if let Some(path) = path.finish() {
                            img.stroke_path(
                                &path,
                                &paint(color, 255),
                                &Stroke {
                                    width: width * s,
                                    dash: StrokeDash::new(
                                        vec![
                                            if m.intent == "Keepout" {
                                                3. * s
                                            } else {
                                                10. * s
                                            },
                                            5. * s,
                                        ],
                                        0.,
                                    ),
                                    ..Default::default()
                                },
                                Transform::identity(),
                                None,
                            )
                        }
                    } else {
                        draw(&mut img, line, i == 0 && reg.closed, width * s, color, 255)
                    }
                }
            }
        }
        marks.push(mark);
    }
    if r.preview {
        return Ok(json!({"summaries":summaries}));
    }
    let mut occupied = Vec::new();
    // Reserve every callout before placing labels, regardless of drawing order.
    for ([x, y], n, ink) in pins {
        pin(&mut img, [x, y], n, s, ink);
        let r = 15. * s;
        occupied.push([x - r, y - r, x + r, y + r]);
    }
    // over the other marks: words stay readable
    for (b, text, size, ink) in texts {
        occupied.push(text_box(&mut img, b, &text, size, s, ink));
    }
    for ([x, y], label, ink, pin) in badges {
        let text = label.chars().take(18).collect::<String>();
        let width = bp_kicad_core::strokefont::width(&text, 9.1 * s) + 14. * s;
        let gap = if pin { 18. } else { 6. } * s;
        for (u, v) in [
            (x + gap, y - 10. * s),
            (x - gap - width, y - 10. * s),
            (x - width / 2., y - gap - 20. * s),
            (x - width / 2., y + gap),
        ] {
            let b = [u, v, u + width, v + 20. * s];
            if u < 0.
                || v < 0.
                || b[2] > w * s
                || b[3] > h * s
                || occupied.iter().any(|r| overlaps(*r, b, 2. * s))
            {
                continue;
            }
            occupied.push(b);
            draw(
                &mut img,
                &[[u, v], [b[2], v], [b[2], b[3]], [u, b[3]]],
                true,
                0.,
                0x101722,
                255,
            );
            caption(
                &mut img,
                &text,
                [u + 7. * s, v + 10. * s],
                10. * s,
                ink,
                false,
            );
            break;
        }
    }
    footer(&mut img, &r, &layers, s)?;
    let payload = json!({"version":1,"units":"mm","source":r.key,"file":r.source_file,"viewport":viewport,"visible_layers":layers,"dim_mask":r.dim,"lift":r.lift,"marks":marks,"note":r.note});
    let encoded = payload.to_string();
    if encoded.len() > 256000 {
        return Err("Too many hits. Send fewer marks");
    }
    let path = dir.join(format!("redline-{}.png", super::knew::uuid()));
    std::fs::create_dir_all(dir).map_err(|_| "Cannot create attachment directory")?;
    img.save_png(&path).map_err(|_| "Cannot save markup")?;
    let geometry = path.with_extension("json");
    std::fs::write(&geometry, encoded).map_err(|_| "Cannot save geometry")?;
    let names = summaries
        .iter()
        .flat_map(|s| s.split(" · "))
        .filter(|s| !s.is_empty())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(8)
        .collect::<Vec<_>>()
        .join(" · ");
    let note = format!(
        "{}\n\nKiCad markup · {} marks · {}\nGeometry and hits in mm\n\n[attachment: {}]",
        r.note,
        r.marks.len(),
        names,
        geometry.display()
    );
    Ok(json!({"thread":r.thread,"note":note,"image":path,"geometry":geometry}))
}


#[cfg(test)]
mod tests {
    use super::*;
    fn request(marks: Value, labels: Value) -> Value {
        json!({"key":"0|/p|","thread":"t","note":"","center":[50.,50.],"size":[400.,400.],"scale":4.,"off":0,"dim":0,"lift":255,"light":false,"marks":marks,"labels":labels})
    }
    fn text(points: Value, text_mm: f32) -> Value {
        json!({"tool":"Text","points":points,"intent":"Issue","color":0xff465a,"stroke_px":2.6,"text_mm":text_mm})
    }
    fn sent(req: Value) -> Result<(Value, Pixmap), &'static str> {
        let dir = crate::plat::tmp::dir("redline-text");
        let out = render(req, vec![], "", "", dir.to_path_buf())?;
        let img = Pixmap::load_png(out["image"].as_str().unwrap()).unwrap();
        let geometry = serde_json::from_slice(&std::fs::read(out["geometry"].as_str().unwrap()).unwrap()).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        Ok((geometry, img))
    }
    #[test]
    fn text_lines_keep_every_word_and_fit_the_width() {
        let words = "Move this connector two millimetres left and keep the antenna clear";
        let lines = wrap(words, 10., 140.);
        assert!(lines.len() > 2);
        assert_eq!(lines.join(" "), words);
        let wide = |l: &String| bp_kicad_core::strokefont::width(l, 9.1) <= 140.;
        assert!(lines.iter().all(wide), "{lines:?}");
        // one long word is broken, never cut off
        assert_eq!(wrap("/very/long/net/name/without/spaces", 10., 60.).concat(), "/very/long/net/name/without/spaces");
        assert_eq!(wrap("one\ntwo", 10., 500.), ["one", "two"]);
    }
    #[test]
    fn a_text_box_is_drawn_whole_and_told_whole() {
        let words = "Long enough to be far more than the eighteen letters of a badge, over several lines";
        let (g, img) = sent(request(json!([text(json!([[20., 20.], [60., 24.]]), 3.)]), json!([words]))).unwrap();
        assert_eq!(g["marks"][0]["label"], words);
        assert_eq!(g["marks"][0]["text_mm"], 3.);
        // the box is too low for its words: it grows down, and its letters are there
        let s = img.width() as f32 / 400.;
        let at = |x: f32, y: f32| img.pixel(((200. + (x - 50.) * 4.) * s) as u32, ((200. + (y - 50.) * 4.) * s) as u32).unwrap();
        let light = |p: PremultipliedColorU8| p.red() > 180 && p.green() > 180 && p.blue() > 180;
        let below = (20..60).any(|x| (25..40).any(|y| (0..4).any(|k| light(at(x as f32 + k as f32 / 4., y as f32)))));
        assert!(below, "the words under the box's own height are drawn");
    }
    #[test]
    fn only_a_text_box_takes_long_words() {
        let long = "x".repeat(900);
        let pin = json!({"tool":"Pin","points":[[50.,50.]],"intent":"Issue","color":1,"stroke_px":2.6});
        assert!(sent(request(json!([text(json!([[20., 20.], [60., 40.]]), 3.)]), json!([long]))).is_ok());
        assert!(sent(request(json!([pin]), json!([long]))).is_err());
        assert!(sent(request(json!([text(json!([[20., 20.]]), 3.)]), json!(["a"]))).is_err(), "a text box has two corners");
        assert!(sent(request(json!([text(json!([[20., 20.], [60., 40.]]), f32::MAX)]), json!(["a"]))).is_err());
    }
}
