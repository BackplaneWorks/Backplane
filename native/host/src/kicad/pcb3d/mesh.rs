//! A Board's layers as triangles (pcb3d::Layer), each layer on its own core (rayon), the big face sets cut into chunks that triangulate
//! in parallel (geom::triangulate).
//!
//! Heights (mm, z up from the laminate's bottom face): laminate 0..T with T = thickness - 2 copper; copper's outer faces at T + cu and
//! -cu; the finish one wire unit (10 um) above the copper, the mask two, the silk three (the bottom side mirrored). Every height is a whole
//! number of wire units (`heights`): the clients get positions in 10 um, so layers closer than that, or on a half unit, would round onto
//! one plane and fight (a 0.8 mm board's copper at 76.5 units and its mask at 77.5 drew as stripes of both).
use super::geom::{self, Ring, Shapes};
use super::{Board, Drill, Finish, Layer, Rgba, Side};
use rayon::prelude::*;

/// Where the board's outline came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutlineFrom { /** closed Edge.Cuts loops */ Joined, /** Edge.Cuts chains that never closed, taken in as they are */ EdgeOpen, /** the box of the (unclosed) edge shapes */ EdgeBox, /** the box of all copper */ CopperBox, /** nothing to go on */ Nothing }

const KICAD_MASK: Rgba = Rgba { r: 22.0 / 255.0, g: 86.0 / 255.0, b: 48.0 / 255.0, a: 235.0 / 255.0 };
const KICAD_SILK: Rgba = Rgba { r: 244.0 / 255.0, g: 244.0 / 255.0, b: 242.0 / 255.0, a: 1.0 };
const KICAD_FR4: Rgba = Rgba { r: 124.0 / 255.0, g: 126.0 / 255.0, b: 82.0 / 255.0, a: 1.0 };
const POLYIMIDE_FLEX: Rgba = Rgba { r: 204.0 / 255.0, g: 138.0 / 255.0, b: 42.0 / 255.0, a: 0.92 };
const COPPER: Rgba = Rgba { r: 204.0 / 255.0, g: 122.0 / 255.0, b: 68.0 / 255.0, a: 1.0 };
const GOLD: Rgba = Rgba { r: 224.0 / 255.0, g: 184.0 / 255.0, b: 64.0 / 255.0, a: 1.0 };
const SILVER: Rgba = Rgba { r: 218.0 / 255.0, g: 218.0 / 255.0, b: 220.0 / 255.0, a: 1.0 };
const TIN: Rgba = Rgba { r: 176.0 / 255.0, g: 178.0 / 255.0, b: 182.0 / 255.0, a: 1.0 };

/// A mask this dark (display numbers) is drawn opaque and only marked a coat by transparency 1/255 (glb.rs `board_color`).
const DARK_MASK: f32 = 0.12;

fn linear(c: f32) -> f32 { if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) } }
fn chan(f: f32) -> u32 { (f.clamp(0.0, 1.0) * 255.0 + 0.5) as u32 }
/// The wire colour of a display colour: linear light 0xRRGGBB, (255 - alpha) on top.
pub fn wire(c: Rgba, mask: bool) -> u32 {
    let rgb = chan(linear(c.r)) << 16 | chan(linear(c.g)) << 8 | chan(linear(c.b));
    if mask && c.r.max(c.g).max(c.b) < DARK_MASK { return rgb | 1 << 24 }
    rgb | (255 - chan(c.a)) << 24
}

/// Beer-Lambert double-pass colour of LPI solder mask over bright metallic copper (vs darker FR4 substrate):
/// light transmits through the mask's own pigment, reflects off copper underneath, and exits through the same pigment,
/// making traces & pours distinctly brighter and slightly warmer while preserving the mask's true hue.
pub fn mask_over_copper_color(c: Rgba) -> Rgba {
    let hi = c.r.max(c.g).max(c.b);
    let lo = c.r.min(c.g).min(c.b);
    if hi < DARK_MASK {
        // Dark/black mask: subtle graphite sheen over raised copper traces
        return Rgba { r: (c.r + 0.035).min(0.115), g: (c.g + 0.035).min(0.115), b: (c.b + 0.035).min(0.115), a: c.a };
    }
    if lo > 0.78 {
        return Rgba { r: (c.r * 1.04).min(1.0), g: (c.g * 1.03).min(1.0), b: (c.b * 1.01).min(1.0), a: c.a };
    }
    let lift = |ch: f32, warm: f32| (ch * 1.18 * warm + 0.012 * ch.sqrt()).clamp(0.0, 0.95);
    Rgba { r: lift(c.r, 1.15), g: lift(c.g, 1.08), b: lift(c.b, 0.95), a: c.a }
}

/// The finish's colour; None for bare copper (nothing is drawn over it).
fn finish_color(f: Finish) -> Option<Rgba> {
    match f {
        Finish::Enig | Finish::Enepig | Finish::ImmersionGold | Finish::HardGold => Some(GOLD),
        Finish::Hasl | Finish::HaslLeadFree | Finish::ImmersionTin => Some(TIN),
        Finish::ImmersionSilver => Some(SILVER),
        Finish::None | Finish::Osp => None,
    }
}

// Mesh building -----------------------------------------------------------------------------------------------------------------

#[derive(Default)]
struct M { pos: Vec<[f32; 3]>, idx: Vec<u32> }
impl M {
    /// A flat face set from pre-triangulated 2D points and indices at z: facing up (+z) or down.
    fn face_from(&mut self, pts: &[[f64; 2]], idx: &[u32], z: f64, up: bool) {
        if idx.is_empty() { return }
        let base = self.pos.len() as u32;
        self.pos.extend(pts.iter().map(|p| [p[0] as f32, p[1] as f32, z as f32]));
        if up { self.idx.extend(idx.iter().map(|i| i + base)) }
        else { for t in idx.chunks_exact(3) { self.idx.extend([t[0] + base, t[2] + base, t[1] + base]) } }
    }
    /// A flat face set at z: facing up (+z) or down.
    fn face(&mut self, s: &Shapes, z: f64, up: bool) {
        if s.is_empty() { return }
        let (pts, idx) = geom::triangulate(s);
        self.face_from(&pts, &idx, z, up);
    }
    /// Walls from z0 up to z1 along a ring whose material side is on its left (counter-clockwise outer; clockwise holes).
    fn wall(&mut self, ring: &Ring, ccw: bool, z0: f64, z1: f64) {
        let n = ring.len();
        if n < 3 { return }
        let flip = (geom::area2(ring) > 0.0) != ccw;
        let (z0, z1) = (z0 as f32, z1 as f32);
        for i in 0..n {
            let (p, q) = if flip { (ring[(n - i) % n], ring[(n - i - 1) % n]) } else { (ring[i], ring[(i + 1) % n]) };
            let base = self.pos.len() as u32;
            self.pos.extend([[p[0] as f32, p[1] as f32, z0], [q[0] as f32, q[1] as f32, z0], [q[0] as f32, q[1] as f32, z1], [p[0] as f32, p[1] as f32, z1]]);
            self.idx.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }
    fn walls(&mut self, s: &Shapes, z0: f64, z1: f64) {
        for sh in s { for (k, r) in sh.iter().enumerate() { self.wall(r, k == 0, z0, z1) } }
    }
    fn into_layer(self, name: &'static str, color: u32) -> Layer { Layer { name, color, pos: self.pos, idx: self.idx } }
}

// The board's pieces ------------------------------------------------------------------------------------------------------------

/// The outline as shapes (outer loops and their cutouts nested even-odd) and where it came from.
pub fn outline(b: &Board) -> (Shapes, OutlineFrom) {
    let (loops, open) = geom::join_outline(&b.outline);
    let loops = loops;
    // strokes that never closed (a seam past the join's tolerance) are taken in only when closed loops exist too — a seam in an
    // otherwise complete outline: with them the board is bigger than without, and every drill and copper outside the bare loops
    // comes back. Chains with no loop at all are a genuinely partial edge: the box below says the board better than they would.
    if !loops.is_empty() && !open.is_empty() {
        let mut kept = loops.clone();
        for r in &open { if r.len() > 2 { kept.push(r.clone()) } }
        if geom::area(&geom::even_odd(&kept)) > geom::area(&geom::even_odd(&loops)) {
            let union = geom::even_odd(&loops);
            let open_rings: Vec<Ring> = open.iter().filter(|r| r.len() > 2).cloned().collect();
            let open_shapes = geom::even_odd(&open_rings);
            return ([union, open_shapes].concat(), OutlineFrom::EdgeOpen);
        }
    }
    if !loops.is_empty() { return (geom::even_odd(&loops), OutlineFrom::Joined) }
    let boxed = |rs: &[Ring], from| geom::bounds(rs).map(|(x0, y0, x1, y1)| (vec![vec![geom::norm(vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]])]], from));
    // the box of the edge shapes' own geometry (their stroke width does not count)
    let rs: Vec<Ring> = b.outline.iter().map(geom::centerline).collect();
    if let Some(r) = boxed(&rs, OutlineFrom::EdgeBox) { return r }
    let mut rs = vec![];
    for p in &b.pads { if p.layers.cu_top || p.layers.cu_bottom { for s in &p.shapes { geom::shape_rings(s, 0.0, &mut rs) } } }
    for v in &b.vias { rs.push(geom::circle([v.c.x, v.c.y], v.d / 2.0)) }
    for (_, s) in &b.copper { geom::shape_rings(s, 0.0, &mut rs) }
    for (_, z) in &b.zones { rs.push(z.iter().map(|p| [p.x, p.y]).collect()) }
    if let Some(r) = boxed(&rs, OutlineFrom::CopperBox) { return r }
    (vec![], OutlineFrom::Nothing)
}

/// Every hole in the board: pads', vias' and the loose ones.
fn drills(b: &Board) -> Vec<Drill> {
    let mut v: Vec<Drill> = b.pads.iter().filter_map(|p| p.drill).collect();
    v.extend(b.vias.iter().map(|x| Drill { c: x.c, w: x.drill, h: x.drill, rot: 0.0, plated: true }));
    v.extend(b.holes.iter().copied());
    v.retain(|d| d.w > 1e-4 && d.h > 1e-4);
    v
}

fn pt_ring(z: &[super::P2]) -> Ring { z.iter().map(|p| [p.x, p.y]).collect() }

/// Copper rings on a side (before the drills are taken out).
fn copper_rings(b: &Board, side: Side) -> Vec<Ring> {
    let mut rs: Vec<Ring> = vec![];
    for p in &b.pads {
        if (side == Side::Top && p.layers.cu_top) || (side == Side::Bottom && p.layers.cu_bottom) { for s in &p.shapes { geom::shape_rings(s, 0.0, &mut rs) } }
    }
    for v in &b.vias { rs.push(geom::norm(geom::circle([v.c.x, v.c.y], v.d / 2.0))) }
    for (s, sh) in &b.copper { if *s == side { geom::shape_rings(sh, 0.0, &mut rs) } }
    for (s, z) in &b.zones { if *s == side && z.len() >= 3 { rs.push(geom::norm(pt_ring(z))) } }
    rs
}

/// The mask's openings on a side.
fn openings(b: &Board, side: Side) -> Vec<Ring> {
    let mut rs: Vec<Ring> = vec![];
    for p in &b.pads {
        if (side == Side::Top && p.layers.mask_top) || (side == Side::Bottom && p.layers.mask_bottom) { for s in &p.shapes { geom::shape_rings(s, p.mask_margin, &mut rs) } }
    }
    for v in &b.vias {
        let tented = if side == Side::Top { v.tented_top } else { v.tented_bottom };
        if !tented { let r = v.d / 2.0 + b.stack.mask_margin; if r > 1e-6 { rs.push(geom::norm(geom::circle([v.c.x, v.c.y], r))) } }
    }
    for (s, sh) in &b.mask { if *s == side { geom::shape_rings(sh, 0.0, &mut rs) } }
    rs
}

fn silk_rings(b: &Board, side: Side) -> Vec<Ring> {
    let mut rs = vec![];
    for (s, sh) in &b.silk { if *s == side { geom::shape_rings(sh, 0.0, &mut rs) } }
    rs
}

/// The copper of a side as shapes, drills taken out.
#[cfg(test)] pub fn copper_shapes(b: &Board, side: Side, drills: &[Ring]) -> Shapes {
    let rs = copper_rings(b, side);
    geom::difference(&rs, drills)
}

/// The mask of a side as shapes: the board minus the openings.
pub fn mask_shapes(b: &Board, side: Side, board_rings: &[Ring]) -> Shapes { geom::difference(board_rings, &openings(b, side)) }

/// The most triangles a board's own model may have: the phones take (64 << 20) / 84 for a whole model, and its parts need room.
pub const MOST_TRIS: usize = 600_000;
/// The details a board is meshed at, finest first (chord error mm, fewest segments a circle): the first that fits MOST_TRIS is kept.
const DETAILS: [(f64, usize); 4] = [(geom::TOL, 8), (0.015, 6), (0.04, 6), (0.1, 4)];

/// How solder mask relief is meshed: degraded inside `layers_within` before coarsening arcs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MaskRelief { Full, Tint, Flat }

fn walls_tris(s: &Shapes) -> usize {
    s.iter().flat_map(|sh| sh.iter()).filter(|r| r.len() >= 3).map(|r| 2 * r.len()).sum()
}

// Hold while changing the process-wide arc detail or testing geometry at its default precision.
static DETAIL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Every layer of the board, as fine as fits `MOST_TRIS` (the coarser ones run only for a board that needs them). Meshing takes turns
/// (a lock): the detail is the process's while one board is meshed.
#[cfg(test)]
pub fn layers(b: &Board) -> Vec<Layer> { layers_within(b, MOST_TRIS) }
/// A board with many parts leaves them more room: its own model as fine as fits this many triangles (`stream::board_budget`).
pub const MOST_TRIS_WITH_PARTS: usize = 380_000;
/// `layers`, as fine as fits `most` triangles: degrades solder mask relief (full relief -> copper tint without walls -> flat mask)
/// before coarsening arcs so small boards keep full PBR relief and dense boards stay within budget for their 3D parts.
/// Within `unless`: nothing, once it is stopped.
pub fn layers_within(b: &Board, most: usize) -> Vec<Layer> {
    let _turn = DETAIL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    struct ResetDetail;
    impl Drop for ResetDetail { fn drop(&mut self) { geom::set_detail(geom::TOL, 8); } }
    let _reset = ResetDetail;
    static KNOWN: std::sync::Mutex<Known> = std::sync::Mutex::new(Known::new());
    ladder(b, most, &mut KNOWN.lock().unwrap_or_else(|e| e.into_inner())).0
}

thread_local! { static STOP: std::cell::RefCell<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>> = const { std::cell::RefCell::new(None) }; }
/// `f`, whose meshing on this thread is given up soon after `stop` is set: a board made ahead that nobody waits for.
pub fn unless<R>(stop: &std::sync::Arc<std::sync::atomic::AtomicBool>, f: impl FnOnce() -> R) -> R {
    struct Back; impl Drop for Back { fn drop(&mut self) { STOP.with(|s| *s.borrow_mut() = None) } }
    STOP.with(|s| *s.borrow_mut() = Some(stop.clone())); let _back = Back;
    f()
}
fn stopped(s: &Option<std::sync::Arc<std::sync::atomic::AtomicBool>>) -> bool { s.as_ref().is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed)) }

/// The first detail that fits `most`, else the last one, and how many of a board's pieces were meshed to find it. A detail is given up as
/// soon as the triangles it is sure to have are over `most`: the same detail is kept as when each is meshed to its end and counted.
fn ladder(b: &Board, most: usize, known: &mut Known) -> (Vec<Layer>, usize) {
    let mut pieces = 0;
    let halt = STOP.with(|s| s.borrow().clone());
    for (step, &(tol, min)) in DETAILS.iter().enumerate() {
        if stopped(&halt) { break }
        geom::set_detail(tol, min);
        let last = step + 1 == DETAILS.len();
        let got = layers_at(b, most, step, !last, known, &mut pieces).filter(|ls| last || ls.iter().map(Layer::tris).sum::<usize>() <= most);
        if got.is_none() && stopped(&halt) { break }
        known.over[step] = got.is_none();
        if let Some(ls) = got { return (ls, pieces) }
    }
    (vec![], pieces)
}

/// Triangles counted before, by all that a piece of the board is meshed from (and its detail): a save changes one piece, and what the others
/// are sure to have often says alone that a detail is too fine. `over`: the details given up last time, which only says what to mesh first.
struct Known { tris: std::collections::BTreeMap<[u8; 16], usize>, over: [bool; DETAILS.len()] }
impl Known {
    const fn new() -> Self { Known { tris: std::collections::BTreeMap::new(), over: [false; DETAILS.len()] } }
    fn keep(&mut self, k: [u8; 16], n: usize) {
        if self.tris.len() >= 4096 { self.tris.clear() }
        let v = self.tris.entry(k).or_default();
        *v = n.max(*v);
    }
}

/// What a piece is meshed from, as a key.
fn key_of(rings: &[&[Ring]], also: &[f64]) -> [u8; 16] {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    let mut buf: Vec<u8> = Vec::with_capacity(1 << 14);
    let mut put = |v: u64| { buf.extend(v.to_le_bytes()); if buf.len() >= 1 << 14 { h.update(&buf); buf.clear() } };
    put(also.len() as u64);
    for v in also { put(v.to_bits()) }
    for rs in rings {
        put(rs.len() as u64);
        for r in *rs { put(r.len() as u64); for p in r { put(p[0].to_bits()); put(p[1].to_bits()) } }
    }
    h.update(&buf);
    h.finalize()[..16].try_into().unwrap()
}

/// One piece's triangles that are in the model whatever the mask's relief, added to the whole pass's as they are known.
struct Sure<'a> { halt: &'a Option<std::sync::Arc<std::sync::atomic::AtomicBool>>, most: usize, all: &'a std::sync::atomic::AtomicUsize, before: usize, mine: std::sync::atomic::AtomicUsize }
impl Sure<'_> {
    fn add(&self, n: usize) {
        use std::sync::atomic::Ordering::Relaxed;
        let was = self.mine.fetch_add(n, Relaxed);
        self.all.fetch_add((was + n).max(self.before) - was.max(self.before), Relaxed);
    }
    fn over(&self) -> bool { stopped(self.halt) || self.all.load(std::sync::atomic::Ordering::Relaxed) > self.most }
}

/// The wire's unit (mm): positions reach the clients in 10 um (solid.rs `unit`).
pub const WIRE: f64 = 0.01;
/// The laminate's top T and the copper's thickness cu, each a whole number of wire units, cu at least one and the whole board as thick
/// as the file says to the unit: (T, cu).
pub fn heights(thickness: f64, copper: f64) -> (f64, f64) {
    let cu = (copper.max(0.0) / WIRE).round().max(1.0);
    let t = ((thickness / WIRE).round() - 2.0 * cu).max((0.05 / WIRE as f64).round());
    (t * WIRE, cu * WIRE)
}

enum SideMask {
    Flat(Layer),
    Split {
        z_lo: f64,
        z_hi: f64,
        c_fr4: u32,
        c_cu: u32,
        ms: Shapes,
        mask_cu: Shapes,
        fr4_tri: (Vec<[f64; 2]>, Vec<u32>),
        cu_tri: (Vec<[f64; 2]>, Vec<u32>),
        wall_tris: usize,
    },
}

struct SideOut {
    side: Side,
    cu: Layer,
    cu_face_cut: (usize, usize),
    fin: Option<(Layer, (usize, usize))>,
    mask: SideMask,
}

/// The board at the detail set. `stop`: None as soon as it is sure to be over `most`.
fn layers_at(b: &Board, most: usize, step: usize, stop: bool, known: &mut Known, pieces: &mut usize) -> Option<Vec<Layer>> {
    let try_relief = step == 0;
    let st = &b.stack;
    let (t, cu) = heights(st.thickness, st.copper);
    let (outline, _) = outline(b);
    let ds = drills(b);
    let drill_rings: Vec<Ring> = ds.iter().map(|d| geom::norm(geom::drill_ring(d, 0.0))).collect();
    let outline_rings = geom::flat(&outline);
    let board = geom::difference(&outline_rings, &drill_rings);
    let board_rings = geom::flat(&board);
    let fin = finish_color(st.finish);
    let copper_rgba = COPPER;
    let barrel_rgba = fin.unwrap_or(copper_rgba);

    // Rigid-flex split: when companion board_structure defines flex regions, separate rigid FR4 (0..t)
    // from thin amber polyimide flex (fz0..fz1) and seat flex copper/silk onto the thin flex planes.
    let flex_ctx = if b.flex_regions.is_empty() {
        None
    } else {
        let mut flex_raw: Vec<Ring> = Vec::new();
        let mut flex_holes: Vec<Ring> = Vec::new();
        let mut thick_sum = 0.0_f64;
        for fr in &b.flex_regions {
            if fr.outline.len() >= 3 {
                flex_raw.push(geom::norm(pt_ring(&fr.outline)));
                thick_sum += fr.thickness;
                for h in &fr.holes {
                    if h.len() >= 3 { flex_holes.push(geom::norm(pt_ring(h))); }
                }
            }
        }
        if flex_raw.is_empty() {
            None
        } else {
            let flex_mask_shapes = if flex_holes.is_empty() {
                geom::intersect(&board_rings, &flex_raw)
            } else {
                let net_flex = geom::difference(&flex_raw, &flex_holes);
                geom::intersect(&board_rings, &geom::flat(&net_flex))
            };
            if flex_mask_shapes.is_empty() {
                None
            } else {
                let flex_rings = geom::flat(&flex_mask_shapes);
                let rigid_shapes = geom::difference(&board_rings, &flex_rings);
                let rigid_rings = geom::flat(&rigid_shapes);
                let avg_th = thick_sum / b.flex_regions.len().max(1) as f64;
                let ft = ((avg_th / WIRE).round().max(5.0) * WIRE).min((t - 2.0 * WIRE).max(5.0 * WIRE));
                let z_mid = b.flex_regions[0].z_center.unwrap_or(t / 2.0);
                let fz0 = (((z_mid - ft / 2.0) / WIRE).round() * WIRE).clamp(0.0, (t - ft).max(0.0));
                let fz1 = fz0 + ft;
                Some((rigid_shapes, rigid_rings, flex_mask_shapes, flex_rings, fz0, fz1))
            }
        }
    };

    #[derive(Clone, Copy)]
    enum K { Laminate, Holes, Outer(Side), Silk(Side) }
    enum TaskOut { Layers(Vec<Layer>), Side(SideOut) }
    let tasks = [K::Outer(Side::Top), K::Outer(Side::Bottom), K::Laminate, K::Silk(Side::Top), K::Silk(Side::Bottom), K::Holes];
    // each piece's rings, and the key of all it is meshed from
    let base = {
        let mut also = vec![step as f64, t, cu, fin.is_some() as u8 as f64];
        let (mut a, mut c): (&[Ring], &[Ring]) = (&[], &[]);
        if let Some((_, ref rigid_r, _, ref flex_r, fz0, fz1)) = flex_ctx { a = rigid_r; c = flex_r; also.extend([fz0, fz1]) }
        key_of(&[&board_rings, &drill_rings, a, c], &also).map(f64::from)
    };
    let from: Vec<(Vec<Ring>, Vec<Ring>, [u8; 16])> = tasks.par_iter().enumerate().map(|(i, k)| {
        let (r, op) = match *k { K::Outer(side) => (copper_rings(b, side), openings(b, side)), K::Silk(side) => (silk_rings(b, side), vec![]), _ => (vec![], vec![]) };
        // a piece's count is the same on either side: a side is no part of the key, only what kind of piece it is
        let kind = match k { K::Outer(_) => 0.0, K::Silk(_) => 1.0, _ => i as f64 };
        let key = key_of(&[&r, &op], &[&base[..], &[kind]].concat());
        (r, op, key)
    }).collect();
    let before: Vec<usize> = from.iter().map(|f| known.tris.get(&f.2).copied().unwrap_or(0)).collect();
    let all = std::sync::atomic::AtomicUsize::new(before.iter().sum());
    let halt = STOP.with(|s| s.borrow().clone());
    let sure: Vec<Sure> = before.iter().map(|&n| Sure { halt: &halt, most: if stop { most } else { usize::MAX }, all: &all, before: n, mine: Default::default() }).collect();
    let mesh = |i: usize| -> Option<TaskOut> { let (ref rings, ref op, _) = from[i]; let sure = &sure[i]; if sure.over() { return None } Some(match tasks[i] {
        K::Laminate => {
            let sub = Rgba { a: 1.0, ..st.substrate.unwrap_or(KICAD_FR4) };
            if let Some((ref rigid_s, _, ref flex_s, _, fz0, fz1)) = flex_ctx {
                let mut mr = M::default();
                mr.face(rigid_s, t, true);
                mr.face(rigid_s, 0.0, false);
                mr.walls(rigid_s, 0.0, t);
                let mut mf = M::default();
                mf.face(flex_s, fz1, true);
                mf.face(flex_s, fz0, false);
                mf.walls(flex_s, fz0, fz1);
                sure.add((mr.idx.len() + mf.idx.len()) / 3);
                TaskOut::Layers(vec![
                    mr.into_layer("laminate", wire(sub, false)),
                    mf.into_layer("flex_laminate", wire(POLYIMIDE_FLEX, false)),
                ])
            } else {
                let mut m = M::default();
                m.face(&board, t, true);
                m.face(&board, 0.0, false);
                m.walls(&board, 0.0, t);
                sure.add(m.idx.len() / 3);
                TaskOut::Layers(vec![m.into_layer("laminate", wire(sub, false))])
            }
        }
        K::Holes => {
            let mut m = M::default();
            for d in ds.iter().filter(|d| d.plated) {
                let r = geom::drill_ring(d, 0.001);
                m.wall(&r, false, -cu, t + cu);
            }
            sure.add(m.idx.len() / 3);
            TaskOut::Layers(vec![m.into_layer("hole_walls", wire(barrel_rgba, false))])
        }
        K::Outer(side) => {
            let top = side == Side::Top;
            let cu_all = geom::flat(&geom::difference(rings, &drill_rings));
            if sure.over() { return None }
            // Shallow conformal solder mask relief (~20-30 um step over copper) so clearance gaps never read as harsh dark trenches
            let mask_base = (cu - WIRE).max(WIRE);
            let (z_lam, z_mask_lo, z_cu, z_fin, z_mask_hi) = if top {
                (t, t + mask_base, t + cu, t + cu + WIRE, t + cu + 2.0 * WIRE)
            } else {
                (0.0, -mask_base, -cu, -cu - WIRE, -cu - 2.0 * WIRE)
            };
            let c_mask = if top { st.mask_top } else { st.mask_bottom }.unwrap_or(KICAD_MASK);
            let (cu_s, cu_flex, cu_rings, ms, flex_z) = if let Some((_, ref rigid_r, _, ref flex_r, fz0, fz1)) = flex_ctx {
                let cu_rigid = geom::intersect(&cu_all, rigid_r);
                let cu_fl = geom::intersect(&cu_all, flex_r);
                let cu_rigid_rings = geom::flat(&cu_rigid);
                let ms = mask_shapes(b, side, rigid_r.as_slice());
                let fz = if top { (fz1, fz1 + cu, fz1 + cu + WIRE) } else { (fz0, fz0 - cu, fz0 - cu - WIRE) };
                (cu_rigid, Some(cu_fl), cu_rigid_rings, ms, Some(fz))
            } else {
                // clipped to the board, as KiCad's 3D view and kicad-cli are: a pad off the board's edge is not drawn
                let cu_s = geom::intersect(&cu_all, &board_rings);
                let cu_rings = geom::flat(&cu_s);
                let ms = mask_shapes(b, side, &board_rings);
                (cu_s, None, cu_rings, ms, None)
            };
            if sure.over() { return None }
            let (metal, mask) = rayon::join(
                || {
                    let fs = if try_relief || fin.is_some() { geom::intersect(&cu_rings, op) } else { vec![] };
                    let ff = cu_flex.as_ref().map(|cf| if try_relief || fin.is_some() { geom::intersect(&geom::flat(cf), op) } else { vec![] });
                    let mut mc = M::default();
                    mc.face(&cu_s, z_cu, top);
                    if let (Some(cf), Some((_, fzc, _))) = (&cu_flex, flex_z) { mc.face(cf, fzc, top); }
                    let cu_face_cut = (mc.pos.len(), mc.idx.len());
                    sure.add(cu_face_cut.1 / 3);
                    if sure.over() { return None }
                    if try_relief && fin.is_none() {
                        mc.walls(&fs, z_lam.min(z_cu), z_lam.max(z_cu));
                        if let (Some(ff), Some((fz_lam, fzc, _))) = (&ff, flex_z) { mc.walls(ff, fz_lam.min(fzc), fz_lam.max(fzc)); }
                    }
                    let cu_layer = mc.into_layer(if top { "copper_top" } else { "copper_bottom" }, wire(copper_rgba, false));
                    let fin_layer = fin.map(|fc| {
                        let mut mf = M::default();
                        mf.face(&fs, z_fin, top);
                        if let (Some(ff), Some((_, _, fzf))) = (&ff, flex_z) { mf.face(ff, fzf, top); }
                        let fin_face_cut = (mf.pos.len(), mf.idx.len());
                        sure.add(fin_face_cut.1 / 3);
                        if try_relief {
                            mf.walls(&fs, z_lam.min(z_fin), z_lam.max(z_fin));
                            if let (Some(ff), Some((fz_lam, _, fzf))) = (&ff, flex_z) { mf.walls(ff, fz_lam.min(fzf), fz_lam.max(fzf)); }
                        }
                        (mf.into_layer(if top { "finish_top" } else { "finish_bottom" }, wire(fc, false)), fin_face_cut)
                    });
                    Some((cu_layer, cu_face_cut, fin_layer))
                },
                || {
                    let c_fr4 = wire(c_mask, true);
                    if !try_relief {
                        let mut m = M::default();
                        m.face(&ms, z_mask_hi, top);
                        sure.add(m.idx.len() / 3);
                        return Some(SideMask::Flat(m.into_layer(if top { "mask_top" } else { "mask_bottom" }, c_fr4)));
                    }
                    // Conformal solder mask relief: mask over copper sits higher than mask over bare FR4,
                    // with Beer-Lambert copper-reflection tinting and outward-facing relief step walls along
                    // every covered trace, pour and tented via.
                    let ms_rings = geom::flat(&ms);
                    let (mask_cu, mask_fr4) = rayon::join(
                        || geom::intersect(&ms_rings, &cu_rings),
                        || geom::difference(&ms_rings, &cu_rings),
                    );
                    if sure.over() { return None }
                    let (fr4_tri, cu_tri) = rayon::join(
                        || if mask_fr4.is_empty() { (vec![], vec![]) } else { geom::triangulate(&mask_fr4) },
                        || if mask_cu.is_empty() { (vec![], vec![]) } else { geom::triangulate(&mask_cu) },
                    );
                    let wall_tris = walls_tris(&mask_cu);
                    Some(SideMask::Split {
                        z_lo: z_mask_lo,
                        z_hi: z_mask_hi,
                        c_fr4,
                        c_cu: wire(mask_over_copper_color(c_mask), true),
                        ms,
                        mask_cu,
                        fr4_tri,
                        cu_tri,
                        wall_tris,
                    })
                },
            );
            let ((cu_layer, cu_face_cut, fin_layer), mask) = (metal?, mask?);
            TaskOut::Side(SideOut { side, cu: cu_layer, cu_face_cut, fin: fin_layer, mask })
        }
        K::Silk(side) => {
            let top = side == Side::Top;
            let z = if top { t + cu + 3.0 * WIRE } else { -cu - 3.0 * WIRE };
            let mut m = M::default();
            if let Some((_, ref rigid_r, _, ref flex_r, fz0, fz1)) = flex_ctx {
                let sr = geom::intersect(rings, rigid_r);
                let sf = geom::intersect(rings, flex_r);
                let fz = if top { fz1 + cu + 2.0 * WIRE } else { fz0 - cu - 2.0 * WIRE };
                m.face(&sr, z, top);
                m.face(&sf, fz, top);
            } else {
                // the board's shape, not the mask's openings: kicad-cli draws silk over a pad as the file has it (it has no option to subtract the mask)
                let s = geom::intersect(rings, &board_rings);
                m.face(&s, z, top);
            }
            sure.add(m.idx.len() / 3);
            let c = if top { st.silk_top } else { st.silk_bottom }.unwrap_or(KICAD_SILK);
            TaskOut::Layers(vec![m.into_layer(if top { "silk_top" } else { "silk_bottom" }, wire(c, false))])
        }
    }) };
    // where this detail was given up last time, the pieces not counted yet go first: they often settle it
    let (mut first, mut then): (Vec<usize>, Vec<usize>) = (0..tasks.len()).partition(|&i| before[i] == 0);
    if !(stop && known.over[step]) { first = (0..tasks.len()).collect(); then.clear() }
    let mut parts = vec![];
    for turn in [first, then] {
        let got: Vec<(usize, Option<TaskOut>)> = turn.par_iter().map(|&i| (i, mesh(i))).collect();
        *pieces += got.iter().filter(|g| g.1.is_some()).count();
        parts.extend(got);
    }
    for (s, f) in sure.iter().zip(&from) { known.keep(f.2, s.mine.load(std::sync::atomic::Ordering::Relaxed)) }
    if sure[0].over() { return None }
    let parts: Vec<TaskOut> = parts.into_iter().filter_map(|p| p.1).collect();

    let mut out = vec![];
    let mut sides = vec![];
    for p in parts {
        match p {
            TaskOut::Layers(ls) => out.extend(ls),
            TaskOut::Side(s) => sides.push(s),
        }
    }

    let (relief, keep_pad_walls) = if !try_relief {
        (MaskRelief::Flat, false)
    } else {
        let static_tris: usize = out.iter().map(Layer::tris).sum();
        let cu_fin_tris: usize = sides.iter().map(|s| s.cu.tris() + s.fin.as_ref().map_or(0, |(f, _)| f.tris())).sum();
        let cu_fin_flat_tris: usize = sides.iter().map(|s| s.cu_face_cut.1 / 3 + s.fin.as_ref().map_or(0, |(_, (_, i))| i / 3)).sum();
        let split_face_tris: usize = sides.iter().map(|s| match &s.mask {
            SideMask::Split { fr4_tri, cu_tri, .. } => (fr4_tri.1.len() + cu_tri.1.len()) / 3,
            SideMask::Flat(l) => l.tris(),
        }).sum();
        let relief_wall_tris: usize = sides.iter().map(|s| match &s.mask {
            SideMask::Split { wall_tris, .. } => *wall_tris,
            SideMask::Flat(_) => 0,
        }).sum();
        if static_tris + cu_fin_tris + split_face_tris + relief_wall_tris <= most {
            (MaskRelief::Full, true)
        } else if static_tris + cu_fin_tris + split_face_tris <= most {
            (MaskRelief::Tint, true)
        } else if static_tris + cu_fin_flat_tris + split_face_tris <= most {
            (MaskRelief::Tint, false)
        } else {
            // Only step 0 has `try_relief = true`, and coarser `DETAILS` always follow it, so if base layers alone exceed `most`, skip flat mask triangulation here.
            if static_tris + cu_fin_flat_tris > most { return None }
            (MaskRelief::Flat, false)
        }
    };

    let side_layers: Vec<Layer> = sides.into_par_iter().flat_map_iter(|mut s| {
        let top = s.side == Side::Top;
        if !keep_pad_walls {
            s.cu.pos.truncate(s.cu_face_cut.0);
            s.cu.idx.truncate(s.cu_face_cut.1);
            if let Some((f, (vp, vi))) = &mut s.fin {
                f.pos.truncate(*vp);
                f.idx.truncate(*vi);
            }
        }
        let mut v = vec![s.cu];
        if let Some((f, _)) = s.fin { v.push(f); }
        match s.mask {
            SideMask::Flat(l) => v.push(l),
            SideMask::Split { z_lo, z_hi, c_fr4, c_cu, ms, mask_cu, fr4_tri, cu_tri, .. } => match relief {
                MaskRelief::Full => {
                    let mut m_fr4 = M::default();
                    m_fr4.face_from(&fr4_tri.0, &fr4_tri.1, z_lo, top);
                    let mut m_cu = M::default();
                    m_cu.face_from(&cu_tri.0, &cu_tri.1, z_hi, top);
                    m_cu.walls(&mask_cu, z_lo.min(z_hi), z_lo.max(z_hi));
                    v.push(m_fr4.into_layer(if top { "mask_top" } else { "mask_bottom" }, c_fr4));
                    if !m_cu.idx.is_empty() {
                        v.push(m_cu.into_layer(if top { "mask_cu_top" } else { "mask_cu_bottom" }, c_cu));
                    }
                }
                MaskRelief::Tint => {
                    // Copper-reflection tinting without relief step walls: both faces sit coplanar at z_hi so there is no gap at grazing angles.
                    let mut m_fr4 = M::default();
                    m_fr4.face_from(&fr4_tri.0, &fr4_tri.1, z_hi, top);
                    let mut m_cu = M::default();
                    m_cu.face_from(&cu_tri.0, &cu_tri.1, z_hi, top);
                    v.push(m_fr4.into_layer(if top { "mask_top" } else { "mask_bottom" }, c_fr4));
                    if !m_cu.idx.is_empty() {
                        v.push(m_cu.into_layer(if top { "mask_cu_top" } else { "mask_cu_bottom" }, c_cu));
                    }
                }
                MaskRelief::Flat => {
                    let mut m = M::default();
                    m.face(&ms, z_hi, top);
                    v.push(m.into_layer(if top { "mask_top" } else { "mask_bottom" }, c_fr4));
                }
            },
        }
        v
    }).collect();
    out.extend(side_layers);
    let rank = |n: &str| ["laminate", "flex_laminate", "hole_walls", "copper_top", "copper_bottom", "finish_top", "finish_bottom", "mask_top", "mask_cu_top", "mask_bottom", "mask_cu_bottom", "silk_top", "silk_bottom"].iter().position(|x| *x == n).unwrap_or(99);
    out.sort_by_key(|l| rank(l.name));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::super::{glbw, parse, Pad, PadLayers, Shape, Via, P2};
    use super::*;

    fn seg(a: (f64, f64), b: (f64, f64)) -> Shape { Shape::Seg { a: P2::new(a.0, a.1), b: P2::new(b.0, b.1), w: 0.1 } }
    fn square(w: f64, h: f64) -> Vec<Shape> { vec![seg((0.0, 0.0), (w, 0.0)), seg((w, 0.0), (w, h)), seg((w, h), (0.0, h)), seg((0.0, h), (0.0, 0.0))] }
    fn board(w: f64, h: f64) -> Board { Board { outline: square(w, h), ..Default::default() } }
    fn layer<'a>(ls: &'a [Layer], n: &str) -> &'a Layer { ls.iter().find(|l| l.name == n).unwrap_or_else(|| panic!("no layer {n}")) }
    /// Area of the horizontal triangles at height z facing up (or down when `up` is false).
    fn flat_area(l: &Layer, z: f32, up: bool) -> f64 {
        l.idx.chunks_exact(3).map(|t| {
            let (a, b, c) = (l.pos[t[0] as usize], l.pos[t[1] as usize], l.pos[t[2] as usize]);
            if (a[2] - z).abs() > 1e-4 || (b[2] - z).abs() > 1e-4 || (c[2] - z).abs() > 1e-4 { return 0.0 }
            let s = ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])) as f64 / 2.0;
            if (s > 0.0) == up { s.abs() } else { 0.0 }
        }).sum()
    }
    fn wall_tris(l: &Layer) -> usize {
        l.idx.chunks_exact(3).filter(|t| { let z = |i: u32| l.pos[i as usize][2]; z(t[0]) != z(t[1]) || z(t[1]) != z(t[2]) }).count()
    }
    fn round_pad(x: f64, y: f64, d: f64, drill: Option<f64>) -> Pad {
        Pad { shapes: vec![Shape::Circle { c: P2::new(x, y), r: d / 2.0, w: 0.0, fill: true }], layers: PadLayers { cu_top: true, cu_bottom: true, mask_top: true, mask_bottom: true },
            drill: drill.map(|w| Drill { c: P2::new(x, y), w, h: w, rot: 0.0, plated: true }), mask_margin: 0.0, reference: String::new() }
    }
    /// The process's detail for this test alone, at its finest until the test sets another, and again at the end (a panic too). Every test that
    /// comes to `geom::detail` other than by `layers` holds one: another test, or `layers` with a big board, may have it coarse at that moment.
    /// Not held round `layers`, which takes the same lock and would wait for ever.
    struct Turn(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);
    impl Drop for Turn { fn drop(&mut self) { geom::set_detail(geom::TOL, 8) } }
    fn turn() -> Turn { let t = Turn(DETAIL_LOCK.lock().unwrap_or_else(|e| e.into_inner())); geom::set_detail(geom::TOL, 8); t }
    fn poly_area(n: usize, r: f64) -> f64 { n as f64 * r * r * (2.0 * std::f64::consts::PI / n as f64).sin() / 2.0 }

    /// Every detail meshed to its end and counted, the first that fits kept, else the last: what `ladder` must answer.
    fn all_counted(b: &Board, most: usize) -> (Vec<Layer>, [usize; DETAILS.len()]) {
        let (mut best, mut counts): (Option<Vec<Layer>>, _) = (None, [0; DETAILS.len()]);
        for (step, &(tol, min)) in DETAILS.iter().enumerate() {
            geom::set_detail(tol, min);
            let ls = layers_at(b, most, step, false, &mut Known::new(), &mut 0);
            counts[step] = ls.as_ref().map_or(usize::MAX, |ls| ls.iter().map(Layer::tris).sum());
            if !best.as_ref().is_some_and(|l| l.iter().map(Layer::tris).sum::<usize>() <= most) { best = ls.or(best) }
        }
        geom::set_detail(geom::TOL, 8);
        (best.unwrap(), counts)
    }
    fn same(a: &[Layer], b: &[Layer]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.name == b.name && a.color == b.color && a.idx == b.idx
            && a.pos.iter().flatten().map(|v| v.to_bits()).eq(b.pos.iter().flatten().map(|v| v.to_bits())))
    }
    /// Pads, vias, curved tracks and writing on both sides; `n` of each.
    fn busy_board(n: usize) -> Board {
        let mut b = board(40.0, 30.0);
        for i in 0..n {
            let (x, y) = (2.0 + (i % 12) as f64 * 3.0, 2.0 + (i / 12) as f64 * 3.0);
            b.pads.push(round_pad(x, y, 1.6, (i % 2 == 0).then_some(0.8)));
            b.vias.push(Via { c: P2::new(x + 1.5, y + 1.5), d: 0.6, drill: 0.3, tented_top: i % 3 == 0, tented_bottom: true });
            for side in [Side::Top, Side::Bottom] {
                b.copper.push((side, Shape::Seg { a: P2::new(x, y), b: P2::new(x + 1.5, y + 1.5), w: 0.25 }));
                b.silk.push((side, Shape::Circle { c: P2::new(x, y), r: 1.1, w: 0.12, fill: false }));
            }
        }
        b
    }

    #[test]
    fn the_detail_kept_is_the_first_that_fits_whatever_was_counted_before() {
        let _turn = turn();
        let (small, big) = (busy_board(4), busy_board(10));
        let mut plated = big.clone(); plated.stack.finish = Finish::Enig;
        let mut moved = big.clone(); moved.copper[0].1 = Shape::Seg { a: P2::new(2.0, 2.0), b: P2::new(3.5, 4.1), w: 0.25 };
        let boards = [&big, &small, &plated, &moved, &small];
        let counts: Vec<usize> = boards.iter().flat_map(|b| all_counted(b, usize::MAX).1).collect();
        assert!(counts.chunks(4).all(|c| c[0] > c[1] && c[1] > c[3]), "{counts:?}");
        let mut limits: Vec<usize> = counts.iter().take(8).flat_map(|&n| [n - 1, n]).chain([0, usize::MAX - 1]).collect();
        limits.sort(); limits.dedup();
        let mut known = Known::new();
        let mut steps = std::collections::BTreeSet::new();
        // up and down over the limits, the boards in turn: a board that grew, shrank, or is as it was, with all the counts from before
        for &most in limits.iter().chain(limits.iter().rev().step_by(4)) {
            for b in boards {
                let (want, _) = all_counted(b, most);
                let (cold, _) = ladder(b, most, &mut Known::new());
                let (warm, _) = ladder(b, most, &mut known);
                assert!(same(&cold, &want), "first open, {most}");
                assert!(same(&warm, &want), "after other boards, {most}");
                steps.insert(want.iter().map(Layer::tris).sum::<usize>());
            }
        }
        assert!(steps.len() > 9, "every detail and mask was kept once: {steps:?}");
    }

    #[test]
    fn a_detail_known_to_be_too_fine_is_not_meshed_again() {
        let _turn = turn();
        let mut b = busy_board(24);
        let c = all_counted(&b, usize::MAX).1;
        let most = c[2].min(c[1] - 1);
        assert!(most < c[0] / 2, "{c:?}");
        let mut known = Known::new();
        ladder(&b, most, &mut known);
        // Saves of one track on one side: what the rest is sure to have settles the finer details, so of those only the changed piece is meshed.
        // A piece the first open gave up before its end is counted once more, at most (five a detail).
        let saves = 10;
        let mut meshed = 0;
        for k in 0..saves {
            b.copper[0].1 = Shape::Seg { a: P2::new(2.0, 2.0), b: P2::new(3.5, 4.1 + k as f64 * 0.01), w: 0.25 };
            meshed += ladder(&b, most, &mut known).1;
        }
        let kept = c.iter().position(|&n| n <= most).unwrap();
        assert!(kept >= 2 && meshed <= saves * (6 + kept) + 5 * kept, "{meshed} pieces in {saves} saves, detail {kept} kept");
    }

    /// A board made ahead is dropped when it is told to stop: nothing of it comes out, whenever that is, and what was counted meanwhile changes no later model.
    #[test]
    fn a_board_told_to_stop_is_whole_or_nothing() {
        let _turn = turn();
        use std::sync::{atomic::{AtomicBool, Ordering::Relaxed}, Arc};
        let b = busy_board(24);
        let c = all_counted(&b, usize::MAX).1; let most = c[2].min(c[1] - 1);
        let whole = ladder(&b, most, &mut Known::new()).0;
        let mut known = Known::new();
        let (none, pieces) = unless(&Arc::new(AtomicBool::new(true)), || ladder(&b, most, &mut known));
        assert!(none.is_empty() && pieces == 0, "told before it began: nothing is meshed");
        let took = { let t = std::time::Instant::now(); ladder(&b, most, &mut Known::new()); t.elapsed() };
        for k in 0..12 {
            let stop = Arc::new(AtomicBool::new(false)); let s = stop.clone();
            let t = std::thread::spawn(move || { std::thread::sleep(took * k / 10); s.store(true, Relaxed) });
            let got = unless(&stop, || ladder(&b, most, &mut known).0); t.join().unwrap();
            assert!(got.is_empty() || same(&got, &whole), "a part of a board, stopped at {k}");
            assert!(same(&ladder(&b, most, &mut known).0, &whole), "the next one, not told to stop, is whole");
        }
    }

    #[test]
    fn square_with_hole_and_slot() {
        let mut b = board(20.0, 10.0);
        b.pads.push(round_pad(5.0, 5.0, 3.0, Some(2.0)));
        b.holes.push(Drill { c: P2::new(14.0, 5.0), w: 4.0, h: 1.0, rot: 0.0, plated: false });
        let ls = layers(&b);
        let t = heights(1.6, 0.035).0;
        let lam = layer(&ls, "laminate");
        let hole = { let _turn = turn(); poly_area(geom::full_steps(1.0), 1.0) };
        let slot = 3.0 * 1.0 + std::f64::consts::PI * 0.25; // chords of the caps: a little under
        let top = flat_area(lam, t as f32, true);
        assert!((200.0 - top - hole - slot).abs() < 0.05, "top {top}");
        assert!((flat_area(lam, 0.0, false) - top).abs() < 1e-3);
        assert!(wall_tris(lam) > 2 * (8 + 8), "hole walls in the laminate");
        let hw = layer(&ls, "hole_walls");
        assert!(hw.tris() >= 2 * 8, "barrel of the plated hole");
        assert_eq!(wall_tris(hw), hw.tris());
        // walls face the hole axis: for the first barrel quad, the normal points to (5,5)
        let t0 = &hw.idx[0..3];
        let (p, q, r) = (hw.pos[t0[0] as usize], hw.pos[t0[1] as usize], hw.pos[t0[2] as usize]);
        let n = [(q[1] - p[1]) * (r[2] - p[2]) - (q[2] - p[2]) * (r[1] - p[1]), (q[2] - p[2]) * (r[0] - p[0]) - (q[0] - p[0]) * (r[2] - p[2])];
        let to_axis = [5.0 - p[0], 5.0 - p[1]];
        assert!(n[0] * to_axis[0] + n[1] * to_axis[1] > 0.0, "barrel normal points inward");
        // the outer wall faces away
        let outer: Vec<_> = lam.idx.chunks_exact(3).filter(|t| (0..3).all(|k| lam.pos[t[k] as usize][1] == 0.0)).collect();
        assert!(!outer.is_empty());
        let t0 = outer[0];
        let (p, q, r) = (lam.pos[t0[0] as usize], lam.pos[t0[1] as usize], lam.pos[t0[2] as usize]);
        let ny = (q[2] - p[2]) * (r[0] - p[0]) - (q[0] - p[0]) * (r[2] - p[2]);
        assert!(ny < 0.0, "the wall on y=0 faces -y");
    }

    #[test]
    fn track_minus_via_drill() {
        let mut b = board(20.0, 10.0);
        b.copper.push((Side::Top, Shape::Seg { a: P2::new(2.0, 5.0), b: P2::new(12.0, 5.0), w: 0.4 }));
        let alone = turn();
        let no_via = copper_shapes(&b, Side::Top, &[]);
        let full = geom::area(&no_via);
        assert!((full - (10.0 * 0.4 + poly_area(geom::full_steps(0.2), 0.2))).abs() < 0.01, "{full}");
        b.vias.push(Via { c: P2::new(7.0, 5.0), d: 0.2, drill: 0.1, tented_top: true, tented_bottom: true });
        // a pad-less via inside the track: copper is track ∪ via pad − drill
        let ds = vec![geom::norm(geom::circle([7.0, 5.0], 0.05))];
        let cut = geom::area(&copper_shapes(&b, Side::Top, &ds));
        assert!((full - cut - poly_area(geom::full_steps(0.05), 0.05)).abs() < 1e-4, "{full} {cut}");
        drop(alone); // `layers` takes the lock itself
        let ls = layers(&b);
        let cu = layer(&ls, "copper_top");
        let (t, c) = heights(1.6, 0.035);
        assert!((flat_area(cu, (t + c) as f32, true) - cut).abs() < 0.01, "{}", flat_area(cu, (t + c) as f32, true));
    }

    #[test]
    fn mask_openings_grow_and_shrink() {
        let _turn = turn();
        let mut b = board(20.0, 10.0);
        let rect = Shape::Rect { c: P2::new(10.0, 5.0), w: 1.0, h: 1.0, rot: 0.0, r: 0.0, chamfer: 0.0, chamfer_corners: 0 };
        let mk = |m: f64| Pad { shapes: vec![rect.clone()], layers: PadLayers { cu_top: true, cu_bottom: false, mask_top: true, mask_bottom: false }, drill: None, mask_margin: m, reference: String::new() };
        let board_rings = geom::flat(&geom::difference(&geom::flat(&outline(&b).0), &[]));
        let base = 200.0;
        for (m, open) in [(0.0, 1.0), (0.1, 1.44 - 4.0 * 0.01 * (1.0 - std::f64::consts::FRAC_PI_4)), (-0.1, 0.64)] {
            b.pads = vec![mk(m)];
            let a = geom::area(&mask_shapes(&b, Side::Top, &board_rings));
            assert!((base - a - open).abs() < 0.01, "margin {m}: opening {} want {open}", base - a);
        }
        // the bottom has no opening
        assert!((geom::area(&mask_shapes(&b, Side::Bottom, &board_rings)) - base).abs() < 1e-6);
        // a via opens when not tented, with the board's margin
        b.pads.clear();
        b.stack.mask_margin = 0.05;
        b.vias.push(Via { c: P2::new(3.0, 3.0), d: 0.6, drill: 0.3, tented_top: false, tented_bottom: true });
        let a = geom::area(&mask_shapes(&b, Side::Top, &board_rings));
        assert!((base - a - poly_area(geom::full_steps(0.35), 0.35)).abs() < 0.01);
        assert!((geom::area(&mask_shapes(&b, Side::Bottom, &board_rings)) - base).abs() < 1e-6);
    }

    #[test]
    fn outline_joins_out_of_order_with_an_arc() {
        let _turn = turn();
        // 10 x 10 with the top-right corner a quarter circle of radius 3, strokes shuffled, one reversed
        let r = 3.0;
        let c = (7.0, 3.0);
        let k = std::f64::consts::FRAC_1_SQRT_2;
        let shapes = vec![
            seg((0.0, 10.0), (0.0, 0.0)),
            Shape::Arc { a: P2::new(10.0, 3.0), m: P2::new(c.0 + r * k, c.1 - r * k), b: P2::new(7.0, 0.0), w: 0.05 },
            seg((10.0, 10.0), (0.0, 10.0)),
            seg((0.0, 0.0), (7.0, 0.0)),
            seg((10.0, 3.0), (10.0, 10.0)),
        ];
        let (loops, open) = geom::join_outline(&shapes);
        assert_eq!(loops.len(), 1);
        assert!(open.is_empty());
        let b = Board { outline: shapes, ..Default::default() };
        let (s, from) = outline(&b);
        assert_eq!(from, OutlineFrom::Joined);
        let want = 100.0 - (9.0 - std::f64::consts::PI * 9.0 / 4.0);
        assert!((geom::area(&s) - want).abs() < 0.02, "{} vs {want}", geom::area(&s));
    }

    #[test]
    fn outline_nests_cutouts_and_falls_back() {
        let _turn = turn();
        let mut o = square(20.0, 20.0);
        o.push(Shape::Circle { c: P2::new(10.0, 10.0), r: 3.0, w: 0.05, fill: false });
        let (s, from) = outline(&Board { outline: o, ..Default::default() });
        assert_eq!(from, OutlineFrom::Joined);
        assert!((geom::area(&s) - (400.0 - poly_area(geom::full_steps(3.0), 3.0))).abs() < 0.01);
        // unclosed edge: the box of the shapes
        let (s, from) = outline(&Board { outline: vec![seg((0.0, 0.0), (10.0, 0.0)), seg((10.0, 0.0), (10.0, 5.0))], ..Default::default() });
        assert_eq!(from, OutlineFrom::EdgeBox);
        assert!((geom::area(&s) - 50.0 - 0.0).abs() < 0.5, "{}", geom::area(&s));
        // no edge: the copper's box
        let mut b = Board::default();
        b.copper.push((Side::Top, Shape::Seg { a: P2::new(0.0, 0.0), b: P2::new(10.0, 0.0), w: 1.0 }));
        let (_, from) = outline(&b);
        assert_eq!(from, OutlineFrom::CopperBox);
        assert_eq!(outline(&Board::default()).1, OutlineFrom::Nothing);
    }

    fn assert_round_trip(ls: &[Layer]) -> usize {
        let want = glbw::tris(ls);
        let bytes = glbw::glb(ls, "test");
        let got = super::super::super::glb::tris(&bytes).expect("reads");
        assert_eq!(got.len(), want.len(), "triangle count");
        for (g, w) in got.iter().zip(&want) {
            assert_eq!(g.color, w.color);
            for (p, q) in [(g.a, w.a), (g.b, w.b), (g.c, w.c)] { for k in 0..3 { assert!((p[k] - q[k]).abs() < 1e-6, "{p:?} vs {q:?}") } }
        }
        got.len()
    }

    #[test]
    fn glb_round_trip_and_board_coordinates() {
        let mut b = board(20.0, 10.0);
        b.pads.push(round_pad(5.0, 5.0, 3.0, Some(2.0)));
        b.silk.push((Side::Top, seg((1.0, 1.0), (4.0, 2.0))));
        let ls = layers(&b);
        let n = assert_round_trip(&ls);
        assert_eq!(n, ls.iter().map(|l| l.tris()).sum::<usize>());
        let ts = glbw::tris(&ls);
        let s = super::super::super::solid::of(&ts).expect("a solid");
        let _ = s;
        // board coordinates come back: x in 0..20, y in 0..10, z in -0.035..1.6 + a little
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for t in &ts { for v in [t.a, t.b, t.c] { for k in 0..3 { lo[k] = lo[k].min(v[k]); hi[k] = hi[k].max(v[k]) } } }
        assert!(lo[0].abs() < 1e-6 && (hi[0] - 0.020).abs() < 1e-6, "x {lo:?} {hi:?}");
        assert!(lo[2].abs() < 1e-6 && (hi[2] - 0.010).abs() < 1e-6, "board y is glTF z");
        assert!(lo[1] < 0.0 && hi[1] > 0.0015, "board z is glTF y");
        // the top face points up in glTF (+y)
        let lam = layer(&ls, "laminate");
        let up = glbw::tris(std::slice::from_ref(lam)).iter().filter(|t| t.a[1] > 0.0015 && t.b[1] > 0.0015 && t.c[1] > 0.0015).all(|t| {
            let (u, v) = ([t.b[0] - t.a[0], t.b[1] - t.a[1], t.b[2] - t.a[2]], [t.c[0] - t.a[0], t.c[1] - t.a[1], t.c[2] - t.a[2]]);
            u[2] * v[0] - u[0] * v[2] > 0.0
        });
        assert!(up);
    }

    #[test]
    fn rigid_flex_regions_mesh_thin_polyimide_and_seated_copper() {
        let meta = br#"{
            "extensions": { "root": { "board_structure": {
                "stacks": [
                    { "id": "rigid4", "kind": "rigid", "layers": [], "materials": [] },
                    { "id": "flex2", "kind": "flex",
                      "layers": [
                        { "global_copper_layer": 4, "material_id": "cu_flex", "z_offset_nm": 0 },
                        { "global_copper_layer": -1, "material_id": "pi_core", "z_offset_nm": 18000 },
                        { "global_copper_layer": 6, "material_id": "cu_flex", "z_offset_nm": 68000 }
                      ],
                      "materials": [
                        { "id": "cu_flex", "thickness_nm": 18000 },
                        { "id": "pi_core", "thickness_nm": 50000 }
                      ]
                    }
                ],
                "coverlays": [
                    { "id": "cv_top", "region_id": "flex", "top": true, "thickness_nm": 25000, "adhesive_thickness_nm": 25000, "coverage": { "outline": [], "holes": [] } },
                    { "id": "cv_bot", "region_id": "flex", "top": false, "thickness_nm": 25000, "adhesive_thickness_nm": 25000, "coverage": { "outline": [], "holes": [] } }
                ],
                "regions": [
                    { "id": "main", "stack_id": "rigid4", "shape": { "outline": [[0,0],[10000000,0],[10000000,10000000],[0,10000000]], "holes": [] } },
                    { "id": "flex", "stack_id": "flex2", "shape": { "outline": [[10000000,0],[20000000,0],[20000000,10000000],[10000000,10000000]], "holes": [] } }
                ]
            }}}
        }"#;
        let flex = parse::parse_board_structure(meta);
        assert_eq!(flex.len(), 1);
        assert!((flex[0].thickness - 0.186).abs() < 1e-3, "got {}", flex[0].thickness);

        let mut b = board(20.0, 10.0);
        b.flex_regions = flex;
        b.copper.push((Side::Top, seg((2.0, 5.0), (18.0, 5.0))));
        let ls = layers(&b);
        let rigid = layer(&ls, "laminate");
        let flex_l = layer(&ls, "flex_laminate");
        assert!(rigid.tris() > 0 && flex_l.tris() > 0);
        assert_ne!(rigid.color, flex_l.color, "polyimide flex should differ from rigid FR4");
        let z_span = |l: &Layer| -> (f32, f32) {
            l.pos.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p[2]), hi.max(p[2])))
        };
        let (rz0, rz1) = z_span(rigid);
        let (fz0, fz1) = z_span(flex_l);
        assert!((rz1 - rz0) > 1.4, "rigid thickness {rz0}..{rz1}");
        assert!((fz1 - fz0) < 0.3 && (fz1 - fz0) > 0.1, "flex thickness {fz0}..{fz1}");
        // Top copper should have vertices both on the rigid top and on the thinner flex top
        let cu = layer(&ls, "copper_top");
        assert!(cu.pos.iter().any(|p| (p[2] - (rz1 + 0.04)).abs() < 0.02), "rigid copper plane");
        assert!(cu.pos.iter().any(|p| (p[2] - (fz1 + 0.04)).abs() < 0.02), "flex copper plane");
    }

}
