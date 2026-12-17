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
        let closed = matches!(m.tool.as_str(), "Box" | "Ellipse" | "Polygon");
        if !match m.tool.as_str() {
            "Pin" => count == 1,
            "Pen" => count >= 1,
            "Polygon" => count >= 3,
            "Box" | "Ellipse" | "Arrow" => count == 2,
            _ => false,
        } {
            return Err("Incomplete markup");
        }
        let [x, y] = m.points[0];
        let [u, v] = m.points[count - 1];
        let p = match m.tool.as_str() {
            "Box" => vec![[x, y], [u, y], [u, v], [x, v]],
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
        || r.labels.iter().any(|v| v.len() > 200)
        || r.marks.iter().any(|m| {
            !(1.0..=8.0).contains(&m.stroke_px)
                || !matches!(
                    m.intent.as_str(),
                    "Issue" | "Keepout" | "Placement" | "Pour" | "Corridor"
                )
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
        let (color, alpha) = if !r.light || fill && c.width != 0 || r.key.starts_with("5|") {
            (c.color, c.alpha)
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
    #[test]
    fn schematic_nets_follow_board_units_and_labels() {
        let sch = HashMap::from([(
            1,
            vec!["pin 3;symbol=U1A;g=5", "wire;g=5", "label;text=SDA;g=7"],
        )]);
        let nets = group_nets(&sch, "2 22 pad 3;ref=U1;net=BIAS");
        assert_eq!(nets["5"], "BIAS");
        assert_eq!(nets["7"], "SDA");
    }
    #[test]
    fn valid_placement_and_inspector_fields() {
        assert!(simple_polygon(&[[0., 0.], [5., 0.], [5., 5.], [0., 5.]]));
        assert!(!simple_polygon(&[[0., 0.], [5., 5.], [5., 0.], [0., 5.]]));
        assert_eq!(
            hit("pad 3;ref=U1;net=SDA"),
            json!({"kind":"pad","pad":"3","refdes":"U1","net":"SDA"})
        );
    }
    #[test]
    fn crossing_and_containment() {
        let m = Mark {
            tool: "Polygon".into(),
            intent: "Keepout".into(),
            color: 0,
            stroke_px: 2.6,
            points: vec![[0., 0.], [10., 0.], [0., 10.]],
        };
        let reg = Region::new(&m).unwrap();
        assert!(reg.touches(&[[-1., 5.], [15., 5.]], false, 0.));
        assert!(reg.touches(&[[1., 1.]], false, 0.));
        assert!(!reg.touches(&[[9., 9.]], false, 0.));
        assert!(reg.touches(&[[-1., -1.], [20., -1.], [20., 20.], [-1., 20.]], true, 0.));
    }
    #[test]
    fn pin_in_zone() {
        let reg = Region::new(&Mark {
            tool: "Pin".into(),
            intent: "Issue".into(),
            color: 0,
            stroke_px: 2.6,
            points: vec![[2., 2.]],
        })
        .unwrap();
        let q = [[0., 0.], [5., 0.], [5., 5.], [0., 5.]];
        assert!(reg.touches(&q, true, 0.));
        assert!(!reg.touches(&q, false, 0.));
    }
}

#[cfg(test)]
mod fixture {
    use super::*;
    #[test]
    fn render_plot_fixtures() {
        for (kind, ext) in [("board", "pcb"), ("sch", "sch")] {
            let base = format!("../../test/files/fixtures/plot/ecc83-pp.kicad_{ext}");
            let data = std::fs::read_to_string(format!("{base}.plot")).unwrap();
            let chunks = super::super::plot::parse_child(&data).cs;
            let infos = std::fs::read_to_string(format!("{base}.infos")).unwrap();
            let shots = std::env::var_os("BP_REDLINE_FIXTURES").map(PathBuf::from);
            let dir = shots
                .clone()
                .unwrap_or_else(|| std::env::temp_dir().join(super::super::knew::uuid()));
            let mut req = if shots.is_some() {
                serde_json::from_slice(&std::fs::read(dir.join(format!("{kind}.json"))).unwrap())
                    .unwrap()
            } else {
                json!({"key":if ext=="pcb"{"0|/fixture|"}else{"1|/fixture|"},"note":"Verify the highlighted area","center":[147.0,112.0],"size":[800,600],"scale":2.5,"light":false,"lift":255,"off":0,"dim":0,"marks":[{"tool":"Box","points":[[90,45],[190,145]],"color":16737131,"intent":"Placement"}]})
            };
            req["thread"] = json!("fixture");
            let c = render(req, chunks, &infos, "", dir.clone()).unwrap();
            let geometry = c["geometry"].as_str().unwrap();
            let note = std::fs::read_to_string(geometry).unwrap();
            std::fs::remove_file(geometry).unwrap();
            assert!(!c["note"].as_str().unwrap().contains("viewport"));
            assert!(
                note.contains("\"net\"")
                    || note.contains("\"refdes\"")
                    || note.contains("\"symbol\""),
                "{note}"
            );
            if ext == "pcb" {
                assert!(note.contains("allowed_area"))
            }
            let path = c["image"].as_str().unwrap();
            assert!(Pixmap::load_png(path).unwrap().width() >= 1000);
            if shots.is_some() {
                std::fs::rename(path, dir.join(format!("{kind}-export.png"))).unwrap();
                std::fs::write(dir.join(format!("{kind}-payload.txt")), note).unwrap();
            } else {
                std::fs::remove_file(path).unwrap();
                std::fs::remove_dir(dir).unwrap()
            }
        }
    }
}
