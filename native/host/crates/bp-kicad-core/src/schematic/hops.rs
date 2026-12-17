//! Eeschema SCH_LINE::BuildWireWithHopShape. Work in schematic internal units
//! (100 nm) so equal intersections and connections compare exactly, then emit
//! either viewer polylines or native SVG arcs. Never change connectivity.
use super::{arc_points, Item, Prim, Pt, BUS, BUS_ENTRY, JUNCTION, WIRE};
use serde_json::Value;
use std::collections::BTreeMap;

const IU: f64 = 10000.0;
const MIL: f64 = 254.0;

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    radius: f64,
    pub(super) wire: f32,
    pub(super) bus: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            radius: 24.0 * MIL,
            wire: 0.1524,
            bus: 0.3048,
        }
    }
}

impl Settings {
    pub fn from_project(bytes: &[u8]) -> Self {
        let Ok(pro) = serde_json::from_slice::<Value>(bytes) else {
            return Self::default();
        };
        let drawing = &pro["schematic"]["drawing"];
        // None, Smallest, Small (Backplane default), Medium, Large, Largest.
        let scales = [0.0, 1.7, 4.0, 6.0, 9.0, 12.0];
        let choice = drawing["hop_over_size_choice"]
            .as_u64()
            .filter(|&n| n < 6)
            .unwrap_or(2);
        let thick = drawing["default_line_thickness"]
            .as_f64()
            .filter(|v| (5.0..=1000.0).contains(v))
            .unwrap_or(6.0);
        let class = pro["net_settings"]["classes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| c["name"] == "Default");
        let width = |key: &str, fallback: f32| {
            class
                .and_then(|c| c[key].as_f64())
                .filter(|&w| w > 0.0)
                .map_or(fallback, |w| (w * MIL / IU) as f32)
        };
        Self {
            radius: (thick * MIL).round() * scales[choice as usize],
            wire: width("wire_width", 0.1524),
            bus: width("bus_width", 0.3048),
        }
    }

    pub fn enabled(self) -> bool {
        self.radius > 0.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
struct Point(i64, i64);

impl Point {
    fn new(x: f64, y: f64) -> Self {
        Self(
            (x * IU).round() as i32 as i64,
            (y * IU).round() as i32 as i64,
        )
    }
    fn of(p: Pt) -> Self {
        Self::new(p.x.into(), p.y.into())
    }
    fn mm(self) -> Pt {
        Pt {
            x: (self.0 as f64 / IU) as f32,
            y: (self.1 as f64 / IU) as f32,
        }
    }
    fn dist(self, p: Self) -> f64 {
        ((p.0 - self.0) as f64).hypot((p.1 - self.1) as f64)
    }
    fn cross(self, p: Self) -> i128 {
        self.0 as i128 * p.1 as i128 - self.1 as i128 * p.0 as i128
    }
}

impl std::ops::Sub for Point {
    type Output = Self;
    fn sub(self, p: Self) -> Self {
        Self(self.0 - p.0, self.1 - p.1)
    }
}

#[derive(Clone, Copy)]
struct Segment {
    a: Point,
    b: Point,
    width: f64,
    bus: bool,
    item: usize,
    part: usize,
}

#[derive(Clone, Copy, Debug)]
struct Hop {
    start: Point,
    mid: Point,
    end: Point,
}

impl Segment {
    fn left(self) -> i64 {
        self.a.0.min(self.b.0)
    }
    fn right(self) -> i64 {
        self.a.0.max(self.b.0)
    }
    fn top(self) -> i64 {
        self.a.1.min(self.b.1)
    }
    fn bottom(self) -> i64 {
        self.a.1.max(self.b.1)
    }

    fn contains(self, p: Point) -> bool {
        self.left() < p.0 && p.0 < self.right() && (self.b - self.a).cross(p - self.a) == 0
    }

    // The shallower line hops. Equal absolute slopes favor the negative slope.
    fn crossing(self, other: Self) -> Option<Point> {
        let (d, e) = (self.b - self.a, other.b - other.a);
        if d.0 == 0 {
            return None;
        }
        if e.0 != 0 {
            let s = d.1 as f64 / d.0 as f64;
            let t = e.1 as f64 / e.0 as f64;
            if (s.abs(), s) >= (t.abs(), t) {
                return None;
            }
        }
        let det = d.cross(e);
        let delta = other.a - self.a;
        let (u, v) = (delta.cross(e), delta.cross(d));
        let inside = |n: i128| n.signum() == det.signum() && n.abs() < det.abs();
        if !inside(u) || !inside(v) {
            return None;
        }
        let t = v as f64 / det as f64;
        let p = Point(
            other.a.0 + (t * e.0 as f64).round() as i64,
            other.a.1 + (t * e.1 as f64).round() as i64,
        );
        (![self.a, self.b, other.a, other.b].contains(&p)).then_some(p)
    }

    fn shape(self, hits: BTreeMap<Point, f64>, base: f64) -> Vec<Hop> {
        // X order is along every hopping line. A connection reserves its
        // point, while two adjacent crossings share the available distance.
        let mut hits: Vec<_> = hits.into_iter().collect();
        if self.a.0 > self.b.0 {
            hits.reverse()
        }
        let d = self.b - self.a;
        let len = self.a.dist(self.b);
        let side = if d.1 < 0 || (d.1 == 0 && d.0 < 0) {
            -1
        } else {
            1
        };
        let mut out = vec![];
        for (i, &(p, radius)) in hits.iter().enumerate() {
            if radius == 0.0 {
                continue;
            }
            let room = |&(q, r): &(Point, f64)| p.dist(q) / if r > 0.0 { 2.0 } else { 1.0 };
            let before = if i == 0 {
                p.dist(self.a)
            } else {
                room(&hits[i - 1])
            };
            let after = hits.get(i + 1).map_or_else(|| p.dist(self.b), room);
            let r = radius.min(before).min(after);
            if r <= radius - base {
                continue;
            } // too narrow to clear both bus strokes
            let offset = Point(
                (r * d.0 as f64 / len).round() as i64,
                (r * d.1 as f64 / len).round() as i64,
            );
            out.push(Hop {
                start: p - offset,
                mid: Point(p.0 + side * offset.1, p.1 - side * offset.0),
                end: Point(p.0 + offset.0, p.1 + offset.1),
            });
        }
        out
    }
}

#[derive(Default)]
struct Sheet {
    lines: Vec<Segment>,
    connections: Vec<Point>,
}

impl Sheet {
    fn new(items: &[Item]) -> Self {
        let mut sheet = Self::default();
        for (item, it) in items.iter().enumerate() {
            match (&it.prim, it.layer) {
                (Prim::Line { ps, w }, WIRE | BUS) => {
                    for (part, pair) in ps.windows(2).enumerate() {
                        sheet.lines.push(Segment {
                            a: Point::of(pair[0]),
                            b: Point::of(pair[1]),
                            width: (*w as f64 * IU).round(),
                            bus: it.layer == BUS,
                            item,
                            part,
                        });
                    }
                }
                (Prim::Seg { a, b, .. }, BUS_ENTRY) => {
                    sheet.connections.extend([Point::of(*a), Point::of(*b)])
                }
                (Prim::Circ { c, .. }, JUNCTION) => sheet.connections.push(Point::of(*c)),
                _ => {}
            }
        }
        sheet
    }

    fn crossings(&mut self, base: f64) -> Vec<(usize, Vec<Hop>)> {
        let mut hits = vec![BTreeMap::new(); self.lines.len()];
        let mut order: Vec<_> = (0..self.lines.len()).collect();
        order.sort_unstable_by_key(|&i| self.lines[i].left());
        for (k, &i) in order.iter().enumerate() {
            let a = self.lines[i];
            for &j in &order[k + 1..] {
                let b = self.lines[j];
                if b.left() > a.right() {
                    break;
                }
                if a.bottom() < b.top() || b.bottom() < a.top() {
                    continue;
                }
                for (idx, line, other) in [(i, a, b), (j, b, a)] {
                    for p in [other.a, other.b] {
                        if line.contains(p) {
                            hits[idx].insert(p, 0.0);
                        }
                    }
                    if let Some(p) = line.crossing(other) {
                        let r = base
                            + if a.bus || b.bus {
                                (a.width + b.width) / 2.0
                            } else {
                                0.0
                            };
                        let hit = hits[idx].entry(p).or_insert(r);
                        if *hit > 0.0 {
                            *hit = hit.max(r);
                        }
                    }
                }
            }
        }
        self.connections.sort_unstable();
        let mut out = vec![];
        for (index, (&line, mut marks)) in self.lines.iter().zip(hits).enumerate() {
            if !marks.values().any(|&r| r > 0.0) {
                continue;
            }
            let first = self.connections.partition_point(|p| p.0 <= line.left());
            for &p in &self.connections[first..] {
                if p.0 >= line.right() {
                    break;
                }
                if line.contains(p) {
                    marks.insert(p, 0.0);
                }
            }
            let arcs = line.shape(marks, base);
            if !arcs.is_empty() {
                out.push((index, arcs));
            }
        }
        out
    }
}

/// Keep one selectable polyline per original item, with the original key,
/// source signature and net metadata. Splice from the end to preserve indices.
pub fn apply(items: &mut [Item], settings: Settings) {
    if !settings.enabled() {
        return;
    }
    let mut sheet = Sheet::new(items);
    for (index, hops) in sheet.crossings(settings.radius).into_iter().rev() {
        let line = sheet.lines[index];
        let Prim::Line { ps, .. } = &mut items[line.item].prim else {
            continue;
        };
        let points = hops
            .into_iter()
            .flat_map(|h| arc_points(h.start.mm(), h.mid.mm(), h.end.mm()));
        ps.splice(line.part + 1..line.part + 1, points);
    }
}

/// KiCad CLI can export straight paths even for a project with hop-overs
/// enabled. Its SVG is in sheet mm and SCH_LINE emits a single M...L path.
/// Replace those paths in place so colors, clipping and drawing order survive.
/// Use the plotter's resolved pen widths (including any named net classes).
pub fn svg(svg: &str, forms: &[&[u8]], settings: Settings) -> String {
    use std::collections::HashMap;
    use std::fmt::Write;
    if !settings.enabled() {
        return svg.to_owned();
    }
    let ctx = super::Ctx {
        lib: &HashMap::new(),
        nets: &HashMap::new(),
        settings,
    };
    let mut items = vec![];
    for f in forms {
        let i = super::form_index(super::head(f));
        if i <= 3 {
            super::form(&mut items, i, &super::parse(f), "", 0, &ctx);
        }
    }
    let mut sheet = Sheet::new(&items);
    let mut indices = HashMap::new();
    for (i, line) in sheet.lines.iter().enumerate() {
        indices
            .entry((line.a, line.b))
            .or_insert_with(Vec::new)
            .push(i);
    }
    let mut paths = HashMap::new();
    let mut last = 0;
    let mut width = None;
    for (at, _) in svg.match_indices("<path d=\"M") {
        if let Some((_, w)) = svg[last..at].rsplit_once("stroke-width:") {
            width = w
                .split(';')
                .next()
                .and_then(|s| s.trim().parse::<f64>().ok());
        }
        last = at;
        let start = at + "<path d=\"".len();
        let Some((path, _)) = svg[start..].split_once('"') else {
            break;
        };
        let Some((a, b)) = path[1..].split_once('L') else {
            continue;
        };
        let point = |s: &str| {
            let mut coords = s.split_whitespace();
            let p = Point::new(coords.next()?.parse().ok()?, coords.next()?.parse().ok()?);
            coords.next().is_none().then_some(p)
        };
        let (Some(a), Some(b)) = (point(a), point(b)) else {
            continue;
        };
        let Some(i) = indices.get_mut(&(a, b)).and_then(Vec::pop) else {
            continue;
        };
        if let Some(w) = width.filter(|&w| w > 0.0) {
            sheet.lines[i].width = (w * IU).round();
        }
        paths.insert(i, start..start + path.len());
    }
    let mut edits = vec![];
    for (idx, hops) in sheet.crossings(settings.radius) {
        if let Some(range) = paths.remove(&idx) {
            edits.push((range, sheet.lines[idx], hops));
        }
    }
    edits.sort_unstable_by_key(|(range, _, _)| range.start);
    let mut out = String::with_capacity(svg.len());
    let mut pos = 0;
    let xy = |p: Point| format!("{:.4} {:.4}", p.0 as f64 / IU, p.1 as f64 / IU);
    for (range, line, hops) in edits {
        out.push_str(&svg[pos..range.start]);
        write!(out, "M{}", xy(line.a)).unwrap();
        for h in hops {
            let r = h.start.dist(h.end) / (2.0 * IU);
            let sweep = u8::from((h.mid - h.start).cross(h.end - h.start) > 0);
            write!(
                out,
                " L{} A{r:.8} {r:.8} 0 0 {sweep} {}",
                xy(h.start),
                xy(h.end)
            )
            .unwrap();
        }
        write!(out, " L{}", xy(line.b)).unwrap();
        pos = range.end;
    }
    out.push_str(&svg[pos..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sexpr::forms;

    fn plot(src: &str, settings: Settings) -> Vec<Item> {
        let fs = forms(src.as_bytes()).unwrap();
        let order: Vec<_> = (0..fs.len() as u32).collect();
        super::super::items_with_settings(&fs, &|n, f| (0..n).map(f).collect(), &order, settings)
    }
    fn points<'a>(items: &'a [Item], key: &str) -> &'a [Pt] {
        let item = items.iter().find(|it| it.key == key).unwrap();
        let Prim::Line { ps, .. } = &item.prim else {
            panic!("expected line")
        };
        ps
    }
    fn choice(n: u8) -> Settings {
        let pro = serde_json::json!({"schematic":{"drawing":{"hop_over_size_choice":n}}});
        Settings::from_project(pro.to_string().as_bytes())
    }
    #[test]
    fn small_by_default_and_all_kicad_sizes() {
        for pro in ["", "{}", "broken", r#"{"schematic":{"drawing":{}}}"#] {
            assert_eq!(Settings::from_project(pro.as_bytes()).radius, 24.0 * MIL);
        }
        for (n, scale) in [0.0, 1.7, 4.0, 6.0, 9.0, 12.0].into_iter().enumerate() {
            assert_eq!(choice(n as u8).radius, 6.0 * MIL * scale);
        }
        let custom = Settings::from_project(
            br#"{"schematic":{"drawing":{"default_line_thickness":8.0}},
            "net_settings":{"classes":[{"name":"Default","wire_width":8,"bus_width":20}]}}"#,
        );
        assert_eq!(
            (custom.radius, custom.wire, custom.bus),
            (32.0 * MIL, 0.2032, 0.508)
        );
    }

    #[test]
    fn viewer_and_svg_agree_on_kicad_reference_crossings() {
        // Eeschema test_sch_hop_over uses 6 mil wires and 20 mil buses.
        let svg_in =
            "<svg><path d=\"M0.0000 5.0000\nL10.0000 5.0000\n\" /><path d=\"M5 0L5 10\" /></svg>";
        for (a, b, mils) in [
            ("wire", "wire", 24),
            ("bus", "bus", 44),
            ("wire", "bus", 37),
            ("bus", "wire", 37),
        ] {
            let pen = |kind| if kind == "wire" { 0.1524 } else { 0.508 };
            let src = format!(
                "(kicad_sch ({a} (pts (xy 0 5)(xy 10 5))(stroke (width {}))(uuid a))
                ({b} (pts (xy 5 0)(xy 5 10))(stroke (width {}))(uuid b)))",
                pen(a),
                pen(b)
            );
            let items = plot(&src, Settings::default());
            let straight = plot(&src, choice(0));
            let ps = points(&items, "a");
            let r = mils as f64 * MIL / IU;
            assert_eq!(ps.len(), 27);
            assert!((ps[13].y as f64 - (5.0 - r)).abs() < 1e-5);
            assert_eq!(points(&items, "b"), points(&straight, "b"));
            assert_eq!(points(&straight, "a").len(), 2);
            assert!(items
                .iter()
                .zip(&straight)
                .all(|(a, b)| (a.sig, &a.key, &a.info) == (b.sig, &b.key, &b.info)));
            let fs = forms(src.as_bytes()).unwrap();
            let out = svg(svg_in, &fs, Settings::default());
            assert!(out.contains(&format!(" A{r:.8} {r:.8} 0 0 1 ")), "{out}");
            assert_eq!(out.matches(" A").count(), 1);
            assert!(out.contains("M5 0L5 10"));
            assert_eq!(svg(svg_in, &fs, choice(0)), svg_in);
        }
    }

    #[test]
    fn junctions_entries_and_endpoints_reserve_connections() {
        for extra in [
            "(junction (at 5 5))",
            "(bus_entry (at 5 5)(size 1 1))",
            "(bus_entry (at 4 4)(size 1 1))",
            "(wire (pts(xy 5 5)(xy 8 8)))",
        ] {
            let src = format!("(kicad_sch (bus (pts(xy 0 5)(xy 10 5))(uuid a)) (wire (pts(xy 5 0)(xy 5 10))) {extra})");
            assert_eq!(
                points(&plot(&src, Settings::default()), "a").len(),
                2,
                "{extra}"
            );
            let path = "<path d=\"M0 5L10 5\"/>";
            assert_eq!(
                svg(path, &forms(src.as_bytes()).unwrap(), Settings::default()),
                path
            );
        }
        let src = "(kicad_sch (wire (pts(xy 0 5)(xy 10 5))(uuid a))
            (bus (pts(xy 0 5)(xy 0 9))) (wire (pts(xy 2 5)(xy 2 9)))
            (wire (pts(xy 3 5)(xy 12 5))) (polyline (pts(xy 5 0)(xy 5 9))))";
        assert_eq!(points(&plot(src, choice(2)), "a").len(), 2);
    }

    #[test]
    fn diagonal_tie_and_reversal_keep_the_arc_on_the_same_side() {
        let draw = |ends| {
            plot(
                &format!(
                    "(kicad_sch (bus (pts {ends})(uuid a))
            (wire (pts(xy 0 0)(xy 10 10))(uuid b)))"
                ),
                choice(2),
            )
        };
        let f = draw("(xy 0 10)(xy 10 0)");
        let r = draw("(xy 10 0)(xy 0 10)");
        assert_eq!(points(&f, "b").len(), 2);
        let mid = points(&f, "a")[13];
        assert!(mid.x > 5.0 && mid.y > 5.0);
        assert_eq!(Point::of(mid), Point::of(points(&r, "a")[13]));
    }

    #[test]
    fn dense_crossings_coalesce_shrink_and_skip_when_the_strokes_would_touch() {
        let src = "(kicad_sch (bus (pts(xy 0 5)(xy 10 5))(uuid a))
            (wire (pts(xy 4 0)(xy 4 10))) (bus (pts(xy 4 0)(xy 4 10)))
            (bus (pts(xy 5 0)(xy 5 10))) (bus (pts(xy 9.8 0)(xy 9.8 10))))";
        let items = plot(src, choice(2));
        let ps = points(&items, "a");
        assert_eq!(ps.len(), 52);
        assert_eq!((ps[13].y, ps[38].y), (4.5, 4.5));
        assert!(ps.windows(2).all(|p| p[0].x <= p[1].x));
    }
}
