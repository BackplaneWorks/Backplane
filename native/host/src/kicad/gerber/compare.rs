//! Gerbers vs their board: each copper layer, the drills and the outline drawn on a fine grid from both (the board's own items, as the
//! board viewer has them, and the Gerber set's), and where they differ by more than a grid cell's slack marked: copper the board has and
//! the Gerbers do not (removed, red) and copper the Gerbers have and the board does not (added, green). Stale output (the board changed
//! after the export) shows as marks wherever it changed. Inner layers' pads and via rings count as optional (fab output may leave
//! unused ones out); a missing one is no difference, an extra one is.
use super::super::board::{self, Item, Prim, Pt};
use std::sync::Arc;

/// The grid's cell (mm): finer than any fab's smallest feature, coarse enough to stay quick on a large board.
pub const CELL: f32 = 0.025;
/// A difference narrower than this many cells is the two drawings' rounding (arc chords, stroke ends), not a difference.
const SLACK: usize = 2;
/// The smallest difference marked (mm, its larger side).
const MIN: f32 = 0.3;

pub struct Grid { x0: f32, y0: f32, pub w: usize, pub h: usize, bits: Vec<bool> }

/// Half-open cell bounds. Use the rasterizer's actual clipped spans, including its
/// minimum stroke width and polygon edge rounding, rather than a second conversion from mm.
struct Bounds { left: usize, top: usize, right: usize, bottom: usize }
impl Bounds {
    const EMPTY: Self = Self { left: usize::MAX, top: usize::MAX, right: 0, bottom: 0 };
    fn include(&mut self, left: usize, top: usize, right: usize, bottom: usize) {
        if left < right && top < bottom {
            self.left = self.left.min(left);
            self.top = self.top.min(top);
            self.right = self.right.max(right);
            self.bottom = self.bottom.max(bottom);
        }
    }
}

impl Grid {
    pub fn new(b: [f32; 4]) -> Grid {
        let (w, h) = ((((b[2] - b[0]) / CELL).ceil() as usize + 2).min(8000), (((b[3] - b[1]) / CELL).ceil() as usize + 2).min(8000));
        Grid { x0: b[0] - CELL, y0: b[1] - CELL, w, h, bits: vec![false; w * h] }
    }
    fn cx(&self, i: usize) -> f32 { self.x0 + (i as f32 + 0.5) * CELL }
    fn cy(&self, j: usize) -> f32 { self.y0 + (j as f32 + 0.5) * CELL }
    fn span(&self, lo: f32, hi: f32, n: usize, o: f32) -> (usize, usize) { (((lo - o) / CELL).floor().max(0.0) as usize, (((hi - o) / CELL).ceil().max(0.0) as usize).min(n)) }
    fn set(&mut self, i: usize, j: usize, v: bool) { self.bits[j * self.w + i] = v }
    /// a round-ended stroke from a to b, r its half width (r of a disc when a == b)
    fn capsule<const TRACK: bool>(&mut self, a: Pt, b: Pt, r: f32, v: bool, area: &mut Bounds) {
        let r = r.max(CELL / 2.0);
        let (i0, i1) = self.span(a.x.min(b.x) - r, a.x.max(b.x) + r, self.w, self.x0);
        let (j0, j1) = self.span(a.y.min(b.y) - r, a.y.max(b.y) + r, self.h, self.y0);
        if TRACK { area.include(i0, j0, i1, j1) }
        let (dx, dy) = (b.x - a.x, b.y - a.y); let l2 = dx * dx + dy * dy;
        for j in j0..j1 { for i in i0..i1 {
            let (px, py) = (self.cx(i) - a.x, self.cy(j) - a.y);
            let t = if l2 > 0.0 { ((px * dx + py * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
            let (qx, qy) = (px - t * dx, py - t * dy);
            if qx * qx + qy * qy <= r * r { self.set(i, j, v) }
        } }
    }
    /// a filled outline, even-odd, by rows
    fn poly<const TRACK: bool>(&mut self, ps: &[Pt], v: bool, area: &mut Bounds) {
        if ps.len() < 3 { return }
        let (ymin, ymax) = ps.iter().fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.y), a.1.max(p.y)));
        let (j0, j1) = self.span(ymin, ymax, self.h, self.y0);
        let mut xs: Vec<f32> = vec![];
        // A candidate can be a whole zone crossing a small difference. Keep only
        // edges that can cross a row centre in this band. Never clip in x here:
        // crossings outside the rectangle still determine even-odd parity inside.
        const ROWS: usize = 32;
        let filter = TRACK && ps.len() >= 64 && j1.saturating_sub(j0) >= 8;
        let mut edges = Vec::new();
        for j in j0..j1 {
            let y = self.cy(j); xs.clear();
            let mut cross = |a: Pt, b: Pt| {
                if (a.y <= y) != (b.y <= y) { xs.push(a.x + (y - a.y) / (b.y - a.y) * (b.x - a.x)) }
            };
            if filter {
                if (j - j0) % ROWS == 0 {
                    let last = self.cy((j + ROWS).min(j1) - 1);
                    edges.clear();
                    for k in 0..ps.len() {
                        let (a, b) = (ps[k], ps[(k + 1) % ps.len()]);
                        if (a.y <= y && b.y <= y) || (a.y > last && b.y > last) { continue }
                        edges.push((a, b));
                    }
                }
                for &(a, b) in &edges { cross(a, b) }
            } else {
                for k in 0..ps.len() { cross(ps[k], ps[(k + 1) % ps.len()]) }
            }
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            for pair in xs.chunks_exact(2) {
                let (i0, i1) = (((pair[0] - self.x0) / CELL - 0.5).ceil().max(0.0) as usize, (((pair[1] - self.x0) / CELL - 0.5).floor() as i64 + 1).clamp(0, self.w as i64) as usize);
                if TRACK { area.include(i0, j, i1, j + 1) }
                for i in i0..i1.max(i0) { self.set(i, j, v) }
            }
        }
    }
    pub fn draw(&mut self, p: &Prim, v: bool) { self.raster::<false>(p, v); }

    fn raster<const TRACK: bool>(&mut self, p: &Prim, v: bool) -> Bounds {
        let mut area = Bounds::EMPTY;
        match p {
            Prim::Seg { a, b, w } => self.capsule::<TRACK>(*a, *b, w / 2.0, v, &mut area),
            Prim::Line { ps, w } => for s in ps.windows(2) { self.capsule::<TRACK>(s[0], s[1], w / 2.0, v, &mut area) },
            Prim::Circ { c, r, fill: true, .. } => self.capsule::<TRACK>(*c, *c, *r, v, &mut area),
            Prim::Circ { c, r, w, fill: false } => { let ring: Vec<Pt> = (0..=48).map(|k| { let t = std::f32::consts::TAU * k as f32 / 48.0; Pt { x: c.x + r * t.cos(), y: c.y + r * t.sin() } }).collect(); for s in ring.windows(2) { self.capsule::<TRACK>(s[0], s[1], w / 2.0, v, &mut area) } }
            Prim::Poly { ps, fill: true, .. } => self.poly::<TRACK>(ps, v, &mut area),
            Prim::Poly { ps, w, fill: false } => { for k in 0..ps.len() { self.capsule::<TRACK>(ps[k], ps[(k + 1) % ps.len()], w / 2.0, v, &mut area) } }
            Prim::Tint { ps, .. } => self.poly::<TRACK>(ps, v, &mut area),
        }
        area
    }
}

/// Erode `raw` (`w x h` row-major) by a `(2*SLACK + 1)` square: a cell stays set iff every cell within `SLACK` of it is set.
/// Streams in a single row-major pass with an `O(w)` column-run vector (no 2D intermediate grid and no column-major cache misses).
/// Returns `None` when no eroded cells remain.
fn erode(raw: &[bool], w: usize, h: usize) -> Option<Vec<bool>> {
    let run = 2 * SLACK + 1;
    if w < run || h < run { return None }
    let mut col_run = vec![0usize; w];
    let mut out: Option<Vec<bool>> = None;
    for j in 0..h {
        let row = &raw[j * w..(j + 1) * w];
        let mut hrun = 0usize;
        for (i, &v) in row.iter().enumerate() {
            hrun = if v { hrun + 1 } else { 0 };
            if i >= SLACK {
                let c = i - SLACK;
                if hrun >= run {
                    col_run[c] += 1;
                    if col_run[c] >= run {
                        let dst = out.get_or_insert_with(|| vec![false; w * h]);
                        dst[(j - SLACK) * w + c] = true;
                    }
                } else {
                    col_run[c] = 0;
                }
            }
        }
    }
    out
}
/// The places (boxes, mm) where cells are set: connected groups (8 ways), each grown back by the slack.
fn places(g: &Grid, cells: &[bool]) -> Vec<[f32; 4]> {
    let (w, h) = (g.w, g.h);
    let mut seen = vec![false; w * h]; let mut out = vec![];
    for k in 0..w * h {
        if !cells[k] || seen[k] { continue }
        let (mut i0, mut j0, mut i1, mut j1) = (usize::MAX, usize::MAX, 0, 0);
        let mut st = vec![k]; seen[k] = true;
        while let Some(c) = st.pop() {
            let (i, j) = (c % w, c / w); i0 = i0.min(i); i1 = i1.max(i); j0 = j0.min(j); j1 = j1.max(j);
            for (dx, dy) in [(-1i64, -1i64), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
                let (x, y) = (i as i64 + dx, j as i64 + dy);
                if x < 0 || y < 0 || x >= w as i64 || y >= h as i64 { continue }
                let n = y as usize * w + x as usize;
                if cells[n] && !seen[n] { seen[n] = true; st.push(n) }
            }
        }
        let s = (SLACK + 1) as f32 * CELL;
        let b = [g.cx(i0) - s, g.cy(j0) - s, g.cx(i1) + s, g.cy(j1) + s];
        // a speck (both sides under MIN) is the two drawings' detail, not a difference a fab would make
        if b[2] - b[0] < MIN && b[3] - b[1] < MIN { continue }
        out.push(b);
        if out.len() >= 500 { break }
    }
    out
}

/// What a comparison found on one layer: its differences, the board's (board only, or changed: the board's and the Gerbers' side by side)
/// and the Gerbers' alone.
#[derive(Debug, Default, PartialEq)]
pub struct Layer { pub name: String, pub removed: usize, pub added: usize, pub places: Vec<Place> }
/// One difference: its box (mm), whether the board has copper here the Gerbers have not (`board`) and the other way (`gerbers`), and what
/// it is, named from the board's items ("track on GND near U5", "pad C12.1 on GND", "zone fill on GND").
#[derive(Clone, Debug, PartialEq)]
pub struct Place { pub b: [f32; 4], pub board: bool, pub gerbers: bool, pub what: String }
impl Place {
    /// "board only", "Gerbers only", or "changed" (both: copper moved)
    pub fn side(&self) -> &'static str { match (self.board, self.gerbers) { (true, true) => "changed", (true, false) => "board only", _ => "Gerbers only" } }
}
/// Differences this close (mm) are one: a moved track is the board's copper and the Gerbers' side by side, a refilled zone many specks
/// along its edge. A difference grows no larger than MERGED_MAX on a side by joining.
const NEAR: f32 = 2.0;
const MERGED_MAX: f32 = 8.0;
fn merge(mut v: Vec<Place>) -> Vec<Place> {
    loop {
        let mut joined = false;
        let mut i = 0;
        while i < v.len() {
            let mut j = i + 1;
            while j < v.len() {
                let (a, b) = (v[i].b, v[j].b);
                let u = [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
                let near = a[0] - NEAR <= b[2] && b[0] - NEAR <= a[2] && a[1] - NEAR <= b[3] && b[1] - NEAR <= a[3];
                if near && u[2] - u[0] <= MERGED_MAX && u[3] - u[1] <= MERGED_MAX {
                    let o = v.swap_remove(j);
                    v[i].b = u; v[i].board |= o.board; v[i].gerbers |= o.gerbers; joined = true;
                } else { j += 1 }
            }
            i += 1;
        }
        if !joined { break }
    }
    // the largest first
    v.sort_by(|a, b| ((b.b[2] - b.b[0]) * (b.b[3] - b.b[1])).partial_cmp(&((a.b[2] - a.b[0]) * (a.b[3] - a.b[1]))).unwrap_or(std::cmp::Ordering::Equal));
    v
}
fn field<'a>(info: &'a str, k: &str) -> &'a str { info.split(';').skip(1).find_map(|f| f.strip_prefix(k).and_then(|r| r.strip_prefix('='))).unwrap_or("") }
/// A board item as a difference names it, on layer `l`: "pad C12.1 on GND", "track on GND", "via on GND", "zone fill on GND", "copper
/// shape"; on the drills the hole of it, on Edge.Cuts the outline.
pub fn describe(info: &str, l: u32) -> String {
    let head = info.split(';').next().unwrap_or("");
    let (net, r) = (field(info, "net"), field(info, "ref"));
    let on = if net.is_empty() { String::new() } else { format!(" on {net}") };
    if l == 22 { return "board outline".into() }
    let what = if let Some(n) = head.strip_prefix("pad ") { match (r.is_empty(), n.is_empty()) { (true, _) => format!("pad {n}{on}").replace("  ", " "), (false, true) => format!("pad of {r}{on}"), _ => format!("pad {r}.{n}{on}") } }
        else { match head { "via" => format!("via{on}"), "track" => format!("track{on}"), "zone" => format!("zone fill{on}"), "gr_poly" => "copper shape".into(),
            h if !r.is_empty() => format!("{} of {r}", h.trim_start_matches("fp_")), h => h.trim_start_matches("gr_").to_string() } };
    if l == 24 { format!("hole of {what}") } else { what }
}
type Holder = for<'a> fn([f32; 4], &Grid, &[bool], &[(&'a Item, [f32; 4])]) -> Option<&'a Item>;

#[cfg(test)]
thread_local! { static SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

/// The board's item that holds most of a difference's cells (`cells`, of grid `g`, within `b`): the one its name comes from.
fn holder<'a>(b: [f32; 4], g: &Grid, cells: &[bool], cands: &[(&'a Item, [f32; 4])]) -> Option<&'a Item> {
    let (i0, i1) = g.span(b[0], b[2], g.w, g.x0); let (j0, j1) = g.span(b[1], b[3], g.h, g.y0);
    if i1 <= i0 || j1 <= j0 { return None }
    // Keep the original origin, dimensions and stride. Rebasing on the candidate
    // changes which side of a pixel centre a rounded edge falls on.
    let mut sub = Grid { x0: g.x0 + i0 as f32 * CELL, y0: g.y0 + j0 as f32 * CELL,
        w: i1 - i0, h: j1 - j0, bits: Vec::new() };
    let mut best: Option<(&Item, usize)> = None;
    for (it, ib) in cands {
        if ib[0] > b[2] || ib[2] < b[0] || ib[1] > b[3] || ib[3] < b[1] { continue }
        if sub.bits.is_empty() { sub.bits.resize(sub.w * sub.h, false) }
        let area = sub.raster::<true>(&it.prim, true);
        let mut n = 0;
        for j in area.top..area.bottom {
            let start = j * sub.w;
            let row = &mut sub.bits[start + area.left..start + area.right];
            let at = (j + j0) * g.w + i0 + area.left;
            #[cfg(test)]
            SCANNED.with(|s| s.set(s.get() + row.len()));
            let mask = &cells[at..at + row.len()];
            for (pixel, &cell) in row.iter_mut().zip(mask) {
                n += (*pixel & cell) as usize;
                *pixel = false;
            }
        }
        if n > 0 && best.map_or(true, |x| n > x.1) { best = Some((it, n)) }
    }
    best.map(|x| x.0)
}
/// The part nearest a place (within 5 mm), by its pads.
fn near(b: [f32; 4], pads: &[(Pt, &str)]) -> Option<String> {
    let c = Pt { x: (b[0] + b[2]) / 2.0, y: (b[1] + b[3]) / 2.0 };
    pads.iter().map(|(p, r)| ((p.x - c.x).hypot(p.y - c.y), *r)).filter(|x| x.0 <= 5.0).min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal)).map(|x| x.1.to_string())
}
/// A difference's colours: the board's copper the Gerbers lack (solid red), the Gerbers' copper the board lacks (green, striped: told apart without colour).
pub const BOARD_ONLY: u32 = 0xe5484d;
pub const GERBERS_ONLY: u32 = 0x30a46c;
/// A difference's place as its info says it (the probe that lights and zooms on it): "at=x,y" to the hundredth of a mm.
pub fn at_text(b: [f32; 4]) -> String { format!("{:.2},{:.2}", (b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0) }
/// A difference drawn as itself: its cells (grid resolution) merged into rectangles, on the layer it is of, as tints (their own colour, shown and
/// hidden with the layer); `striped` leaves out every other pair of rows.
fn shapes(g: &Grid, raw: &[bool], b: [f32; 4], layer: u32, color: u32, striped: bool, info: &board::Info, key: &str, out: &mut Vec<Item>) {
    let (i0, i1) = g.span(b[0], b[2], g.w, g.x0); let (j0, j1) = g.span(b[1], b[3], g.h, g.y0);
    let mut open: Vec<(usize, usize, usize)> = vec![]; // (from, to, first row) of runs still growing down
    let emit = |a: usize, z: usize, r0: usize, r1: usize, out: &mut Vec<Item>| {
        let (x0, x1, y0, y1) = (g.x0 + a as f32 * CELL, g.x0 + z as f32 * CELL, g.y0 + r0 as f32 * CELL, g.y0 + r1 as f32 * CELL);
        let k = format!("{key}/{}", out.len());
        out.push(Item { ink: 0, sig: board::hash(k.as_bytes(), board::FNV), key: k, layer, prim: board::tint_of(vec![Pt { x: x0, y: y0 }, Pt { x: x1, y: y0 }, Pt { x: x1, y: y1 }, Pt { x: x0, y: y1 }], color, 235), info: info.clone() });
    };
    for j in j0..=j1 {
        let mut runs: Vec<(usize, usize)> = vec![];
        if j < j1 && !(striped && (j / 2) % 2 == 1) {
            let mut i = i0;
            while i < i1 { if raw[j * g.w + i] { let a = i; while i < i1 && raw[j * g.w + i] { i += 1 } runs.push((a, i)) } else { i += 1 } }
        }
        let mut next = vec![];
        for (a, z, r0) in open.drain(..) { if runs.contains(&(a, z)) { next.push((a, z, r0)) } else { emit(a, z, r0, j, out) } }
        for (a, z) in runs { if !next.iter().any(|x| x.0 == a && x.1 == z) { next.push((a, z, j)) } }
        open = next;
        if out.len() > 40_000 { return }
    }
}

fn bbox(items: &[&Item]) -> [f32; 4] {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    let mut add = |p: &Pt, r: f32| { b = [b[0].min(p.x - r), b[1].min(p.y - r), b[2].max(p.x + r), b[3].max(p.y + r)] };
    for it in items { match &it.prim {
        Prim::Seg { a, b: q, w } => { add(a, *w); add(q, *w) }
        Prim::Line { ps, w } => for p in ps { add(p, *w) },
        Prim::Circ { c, r, w, .. } => add(c, r + w),
        Prim::Poly { ps, w, .. } => for p in ps { add(p, *w) },
        Prim::Tint { ps, .. } => for p in ps { add(p, 0.0) },
    } }
    b
}

/// The layers compared: (name, the board's layer, whether its pads and vias may be left out of the Gerber).
fn compared() -> Vec<(&'static str, u32, bool)> {
    vec![("F.Cu", 12, false), ("In1.Cu", 11, true), ("In2.Cu", 10, true), ("In3.Cu", 9, true), ("In4.Cu", 8, true), ("In5.Cu", 7, true), ("In6.Cu", 6, true), ("B.Cu", 5, false), ("Drills", 24, false), ("Edge.Cuts", 22, false)]
}
const PADS: u32 = 13; const VIAS: u32 = 23;

/// One layer's comparison (None when the set has not got the layer).
fn one_layer(gerber: &[Item], board_items: &[Item], pads: &[(Pt, &str)], b: [f32; 4], name: &'static str, l: u32, optional: bool, holder: Holder) -> Option<(Vec<Item>, Layer)> {
    let mut marks = vec![];
    let g_items: Vec<&Item> = gerber.iter().filter(|i| i.layer == l).collect();
    if g_items.is_empty() { return None }
    let copper = (5..=12).contains(&l);
    // the board's: the layer's own items, and on copper the pads of every layer (*.Cu) and the vias (their rings)
    let mut need = Grid::new(b); let mut may = Grid::new(b); let mut gg = Grid::new(b);
    let mut cands: Vec<(&Item, [f32; 4])> = vec![];
    for it in board_items {
        // a slot inside its pad's copper is that pad's (the board viewer draws an oval drill as a circle)
        if l == 24 && it.layer == PADS && !matches!(it.prim, Prim::Tint { .. }) { may.draw(&it.prim, true); continue }
        let shared = copper && (it.layer == PADS || it.layer == VIAS);
        // a non-plated hole's pad is no copper
        if it.info.contains("type=np_thru_hole") && l != 24 { continue }
        if it.layer == l || shared {
            if matches!(it.prim, Prim::Tint { .. }) { continue }
            // vias are optional on every layer (a blind or micro via's ring is on its own layers only; the drills are compared apart)
            if (shared && optional) || it.layer == VIAS { may.draw(&it.prim, true) } else { need.draw(&it.prim, true) }
            cands.push((it, bbox(&[it])));
        }
    }
    // the Gerber's, in order: a clear (a tint) takes away what is under it
    for it in &g_items { gg.draw(&it.prim, !matches!(it.prim, Prim::Tint { .. })) }
    // compute raw differences once (reused for erosion, item attribution, and mark shapes) without allocating a full `either` grid
    let raw_removed: Vec<bool> = need.bits.iter().zip(&gg.bits).map(|(&n, &g)| n && !g).collect();
    let raw_added: Vec<bool> = gg.bits.iter().zip(need.bits.iter().zip(&may.bits)).map(|(&g, (&n, &m))| g && !n && !m).collect();
    drop(may);
    let removed = erode(&raw_removed, need.w, need.h).map_or_else(Vec::new, |cells| places(&need, &cells));
    let added = erode(&raw_added, gg.w, gg.h).map_or_else(Vec::new, |cells| places(&gg, &cells));
    let all: Vec<Place> = removed.iter().map(|r| Place { b: *r, board: true, gerbers: false, what: String::new() }).chain(added.iter().map(|r| Place { b: *r, board: false, gerbers: true, what: String::new() })).collect();
    let mut out = merge(all);
    for (i, p) in out.iter_mut().enumerate() {
        // named by the board's item under its board-side cells; copper only the Gerbers have, by the item it touches or the part it is near
        let held = if p.board { holder(p.b, &need, &raw_removed, &cands) } else { None };
        let held = held.or_else(|| { let g = [p.b[0] - 0.1, p.b[1] - 0.1, p.b[2] + 0.1, p.b[3] + 0.1]; holder(g, &need, &need.bits, &cands) });
        let named = held.map(|it| describe(&it.info, l));
        let by = near(p.b, pads).filter(|r| !named.as_deref().map_or(false, |n| n.contains(&format!(" {r}.")) || n.ends_with(&format!(" of {r}"))));
        p.what = match (named, p.board) {
            (Some(n), true) => n,
            (Some(n), false) => format!("{} beside {n}", match l { 24 => "hole", 22 => "outline", _ => "copper" }),
            (None, _) => match l { 24 => "hole", 22 => "outline", _ => "copper" }.into(),
        };
        if let Some(r) = by { p.what.push_str(&format!(" near {r}")) }
        let info: board::Info = Arc::from(format!("difference: {} · {};layer={name};at={};size={:.2}x{:.2} mm", p.side(), p.what, at_text(p.b), p.b[2] - p.b[0], p.b[3] - p.b[1]).as_str());
        if p.board { shapes(&need, &raw_removed, p.b, l, BOARD_ONLY, false, &info, &format!("cmp/{name}/b{i}"), &mut marks) }
        if p.gerbers { shapes(&gg, &raw_added, p.b, l, GERBERS_ONLY, true, &info, &format!("cmp/{name}/g{i}"), &mut marks) }
    }
    let removed = out.iter().filter(|p| p.board).count();
    Some((marks, Layer { name: name.into(), removed, added: out.len() - removed, places: out }))
}

/// The comparison of a Gerber set's items with its board's: marks (tints on the layers they are of: BOARD_ONLY, GERBERS_ONLY striped) and what each layer came to. Only the layers
/// the set has are compared (a set without inner layers says nothing of them).
pub fn compare(gerber: &[Item], board_items: &[Item]) -> (Vec<Item>, Vec<Layer>) {
    compare_using(gerber, board_items, holder)
}

fn compare_using(gerber: &[Item], board_items: &[Item], holder: Holder) -> (Vec<Item>, Vec<Layer>) {
    let (mut marks, mut out) = (vec![], vec![]);
    let all: Vec<&Item> = gerber.iter().chain(board_items.iter()).collect();
    let b = bbox(&all);
    if b[0] > b[2] { return (marks, out) }
    // the parts' pads (their middles), for "near U5"
    let pads: Vec<(Pt, &str)> = board_items.iter().filter(|i| i.layer == PADS).filter_map(|i| { let r = field(&i.info, "ref"); let q = bbox(&[i]); (!r.is_empty()).then(|| (Pt { x: (q[0] + q[2]) / 2.0, y: (q[1] + q[3]) / 2.0 }, r)) }).collect();
    // each layer on a thread of its own (a large board's ten layers at once)
    let per: Vec<Option<(Vec<Item>, Layer)>> = std::thread::scope(|sc| {
        let hs: Vec<_> = compared().into_iter().map(|(name, l, optional)| { let pads = &pads; sc.spawn(move || one_layer(gerber, board_items, pads, b, name, l, optional, holder)) }).collect();
        hs.into_iter().map(|h| h.join().unwrap_or(None)).collect()
    });
    for (m, lay) in per.into_iter().flatten() { marks.extend(m); out.push(lay) }
    (marks, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn it(layer: u32, prim: Prim) -> Item { Item { ink: 0, key: String::new(), sig: 0, layer, prim, info: Arc::from("") } }
    fn p(x: f32, y: f32) -> Pt { Pt { x, y } }
    #[test] fn the_same_copper_drawn_two_ways_is_no_difference() {
        // the board's pad as a rectangle, the Gerber's as a region; the track as one stroke and as two halves
        let board = vec![it(12, Prim::Poly { ps: vec![p(0.0, 0.0), p(1.0, 0.0), p(1.0, 0.5), p(0.0, 0.5)], w: 0.0, fill: true }), it(12, Prim::Seg { a: p(2.0, 0.0), b: p(6.0, 0.0), w: 0.25 })];
        let gerb = vec![it(12, Prim::Poly { ps: vec![p(0.0, 0.0), p(1.0, 0.0), p(1.0, 0.5), p(0.0, 0.5), p(0.0, 0.0)], w: 0.0, fill: true }), it(12, Prim::Line { ps: vec![p(2.0, 0.0), p(4.0, 0.0), p(6.0, 0.0)], w: 0.25 })];
        let (m, l) = compare(&gerb, &board);
        assert!(m.is_empty(), "{:?}", m.iter().map(|i| i.info.to_string()).collect::<Vec<_>>());
        assert_eq!((l.len(), l[0].name.as_str(), l[0].removed, l[0].added), (1, "F.Cu", 0, 0));
    }
    #[test] fn a_moved_track_and_a_missing_pad_are_marked() {
        let board = vec![it(12, Prim::Seg { a: p(0.0, 0.0), b: p(5.0, 0.0), w: 0.2 }), it(13, Prim::Circ { c: p(10.0, 0.0), r: 0.5, w: 0.0, fill: true })];
        // the Gerber's track 0.3 mm over; its pad missing
        let gerb = vec![it(12, Prim::Seg { a: p(0.0, 0.3), b: p(5.0, 0.3), w: 0.2 })];
        let (m, l) = compare(&gerb, &board);
        // the track's two sides (the board's, the Gerbers') are one difference: changed; the pad another
        assert_eq!(l[0].places.iter().map(|p| p.side()).collect::<Vec<_>>(), ["changed", "board only"], "{:?}", l[0].places);
        assert!(m.iter().any(|i| i.layer == 12 && i.info.contains("board only") && i.info.contains("at=10.00,0.00")), "the pad, marked on F.Cu where it is");
        // drawn as itself: the marks lie within the pad's own extent (its cells), not a grown block
        let pad: Vec<&Item> = m.iter().filter(|i| i.info.contains("at=10.00,0.00")).collect();
        let ext = pad.iter().flat_map(|i| match &i.prim { Prim::Tint { ps, .. } => ps.clone(), _ => vec![] }).fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |a, q| [a[0].min(q.x), a[1].min(q.y), a[2].max(q.x), a[3].max(q.y)]);
        assert!(ext[0] >= 9.45 && ext[2] <= 10.55 && ext[1] >= -0.55 && ext[3] <= 0.55, "{ext:?}");
        // the Gerbers' side of the moved track striped green, the board's red
        let colors: std::collections::BTreeSet<u32> = m.iter().filter_map(|i| match i.prim { Prim::Tint { color, .. } => Some(color), _ => None }).collect();
        assert_eq!(colors.len(), 2, "red and green");
        // on an inner layer a missing pad is no difference (fab output leaves unused ones out), an extra one is
        let board = vec![it(13, Prim::Circ { c: p(10.0, 0.0), r: 0.5, w: 0.0, fill: true })];
        let gerb = vec![it(11, Prim::Circ { c: p(3.0, 0.0), r: 0.5, w: 0.0, fill: true })];
        let (_, l) = compare(&gerb, &board);
        assert_eq!((l[0].name.as_str(), l[0].removed, l[0].added), ("In1.Cu", 0, 1));
        assert_eq!(l[0].places[0].side(), "Gerbers only");
        // a layer the set has not got is not compared
        assert!(compare(&[], &board).1.is_empty());
    }
}

#[cfg(test)]
mod bounds_tests;
