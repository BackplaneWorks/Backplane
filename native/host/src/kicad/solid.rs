//! core/plot's solids in Rust: a 3D model's triangles for the phones' 3D view, in board axes (x, y as on the board, z up) and 10
//! micrometre units: each triangle is the XOR of its colour with the one before, then its 9 coordinates as zigzag deltas, varints.
//! Grid.thin is the vertex clustering the phones and the web get a model through. The same bytes as `Line.solid`'s `m` line.
use super::{fl, glb::{Same, Tri3}, plot::{mesh_box, unfold, Plot, Rect, Short, Solid}, plotgen::zig};

/// Solid.most: the biggest GLB the hub reads into a solid. reader took about 300 bytes of memory per byte; this reader does
/// not, but the limit is the product's rule and its words, so the same models show.
pub const MOST: u64 = 12582912;
/// The biggest STEP mesh the hub reads (one it made: its triangles are then held to `STEP_TRIS` by `fit`, not by the file's size).
pub const MOST_STEP: u64 = 64 << 20;
/// Whether a model's GLB of `size` bytes is read: a STEP's mesh up to MOST_STEP, any other up to MOST.
#[cfg(test)]
pub fn fits_for(size: u64, step: bool) -> bool { size <= if step { MOST_STEP } else { MOST } }
/// The most triangles a STEP's model goes out with: a phone takes (64 << 20) / 84 for a model, and a frame of about 10 bytes a triangle
/// stays under the hub's 8 MB outbox. A model within it is sent exactly as meshed.
pub const STEP_TRIS: usize = 600_000;
/// The biggest GLB the hub reads when the person asked for a model past its limit (`kicad.big`, the page's "Load it anyway"). The GLB
/// reader's own bounds (glb::MOST_TRIS) still hold, and what goes out is thinned to `STEP_TRIS` like a STEP's.
pub const MOST_ASKED: u64 = 512 << 20;
/// Whether a model's GLB of `size` bytes is read: `fits_for`, or up to MOST_ASKED once the person asked for it.
pub fn fits_asked(size: u64, step: bool, asked: bool) -> bool { size <= if asked { MOST_ASKED } else if step { MOST_STEP } else { MOST } }
/// The words every refusal of a model for its size starts with (the hub marks such a refusal `big` for the page's "Load it anyway").
pub const BIG_WORDS: &str = "This 3D model is too big to show here";
/// What a model refused for its size says, with the limit it was held to (a STEP's mesh, or one the person asked for, has a higher one).
pub fn big_for(size: u64, step: bool, asked: bool) -> String { big_past(size, if asked { MOST_ASKED } else if step { MOST_STEP } else { MOST }) }
fn big_past(size: u64, most: u64) -> String { format!("{BIG_WORDS} ({} MB; the hub reads models up to {} MB)", (size + 1048575) >> 20, most >> 20) }
/// Whether a refusal is one for the model's size.
pub fn is_big(why: &str) -> bool { why.starts_with(BIG_WORDS) }

/// Mech.upright: CAD parts are Z up, the viewer's world is Y up: (x, y, z) goes to (x, z, -y)
pub fn upright(ts: &mut [Tri3]) { for t in ts { for v in [&mut t.a, &mut t.b, &mut t.c] { *v = [v[0], v[2], -v[1]] } } }
/// Mech.metres: a STEP's millimetres in glTF's metres
pub fn metres(ts: &mut [Tri3]) { for t in ts { for v in [&mut t.a, &mut t.b, &mut t.c] { *v = [v[0] * 0.001, v[1] * 0.001, v[2] * 0.001] } } }

/// Grid.at: a coordinate's cell (F32.to_u32: a negative or a fraction under 1 is 0)
fn cell_of(v: f32, o: f32, s: f32) -> u32 { fl::to_u32(((v - o) / s).floor()) }
/// Grid.snap: a coordinate at its cell's centre
fn snap(v: f32, o: f32, s: f32) -> f32 { o + (((v - o) / s).floor() + 0.5) * s }
/// Solid.thin: every corner moves across to the centre of its cell in a grid a 4000th of the model's size, a triangle two of whose
/// corners land in one cell is dropped. y, the model's up, keeps its value, so a board's thin layers stay apart. A thousandth moved a
/// 60 mm part's corners by up to 30 um: its small holes and fillets came out dented and shaded in blocks.
pub fn thin(ts: Vec<Tri3>) -> Vec<Tri3> { thin_by(ts, 4000.0) }
/// A STEP's triangles within `most`: as they are when they fit (thinning snaps corners to a grid, which made a small hole in a 2 m
/// assembly a jagged 16-gon), else thinned on the finest grid that fits.
pub fn fit(ts: Vec<Tri3>, most: usize) -> Vec<Tri3> {
    if ts.len() <= most { return ts }
    let (lo, hi) = bounds(&ts);
    let mut last = vec![];
    for cells in [64000.0, 16000.0, 4000.0, 1000.0, 250.0] {
        last = thin_with_bounds(&ts, lo, hi, cells);
        if last.len() <= most { break }
    }
    last
}
fn bounds(ts: &[Tri3]) -> ([f32; 3], [f32; 3]) {
    let big = 1000000000.0f32;
    let (mut lo, mut hi) = ([big; 3], [-big; 3]);
    for t in ts { for v in [t.a, t.b, t.c] { for k in 0..3 { lo[k] = fl::min(lo[k], v[k]); hi[k] = fl::max(hi[k], v[k]) } } }
    (lo, hi)
}
fn thin_with_bounds(ts: &[Tri3], lo: [f32; 3], hi: [f32; 3], cells: f32) -> Vec<Tri3> {
    let d = |k: usize| fl::max(hi[k] - lo[k], 0.0);
    let (dx, dy, dz) = (d(0), d(1), d(2));
    let s = (dx * dx + (dy * dy + dz * dz)).sqrt() / cells;
    if !(s > 0.0) { return ts.to_vec() }
    let same = |p: [f32; 3], q: [f32; 3]| (0..3).all(|k| cell_of(p[k], lo[k], s) == cell_of(q[k], lo[k], s));
    let moved = |v: [f32; 3]| [snap(v[0], lo[0], s), v[1], snap(v[2], lo[2], s)];
    ts.iter().copied().filter(|t| !(same(t.a, t.b) || same(t.b, t.c) || same(t.a, t.c))).map(|t| Tri3 { a: moved(t.a), b: moved(t.b), c: moved(t.c), color: t.color }).collect()
}
/// `thin` on a grid of `cells` a side of the model's size (fewer cells: fewer triangles, coarser).
pub fn thin_by(ts: Vec<Tri3>, cells: f32) -> Vec<Tri3> {
    let (lo, hi) = bounds(&ts);
    let d = |k: usize| fl::max(hi[k] - lo[k], 0.0);
    let (dx, dy, dz) = (d(0), d(1), d(2));
    let s = (dx * dx + (dy * dy + dz * dz)).sqrt() / cells;
    if !(s > 0.0) { return ts }
    if ts.len() < 2 * BATCH || ts.len() > STEP_TRIS { return thin_with_bounds(&ts, lo, hi, cells) }
    use rayon::prelude::*;
    ts.par_chunks(BATCH).map(|chunk| thin_with_bounds(chunk, lo, hi, cells)).collect::<Vec<_>>().concat()
}

const BATCH: usize = 16_384;

fn num(o: &mut Vec<u8>, mut z: u32) { while z >= 128 { o.push((z & 127) as u8 | 128); z >>= 7 } o.push(z as u8) }
/// SE.u: a glTF coordinate (metres, y up) in 10 micrometre units
fn unit(m: f32) -> u32 {
    // Same half-up rounding as um. The cast in to_u32 already truncates a positive magnitude.
    let n = fl::to_u32(m.abs() * 100.0 * 1000.0 + 0.5);
    if m < 0.0 { n.wrapping_neg() } else { n }
}
/// Each triangle's corners in the wire's integers (board axes, 10 micrometre units), as `of` writes them, and its colour: a part frame
/// of these with the identity placement draws exactly where `of`'s model does (a STEP's streamed parts, then its whole model).
pub fn ints(ts: &[Tri3]) -> impl Iterator<Item = ([i32; 9], u32)> + '_ {
    ts.iter().map(|t| { let mut o = [0i32; 9]; for (k, v) in [t.a, t.b, t.c].into_iter().enumerate() { o[3 * k] = unit(v[0]) as i32; o[3 * k + 1] = unit(v[2]) as i32; o[3 * k + 2] = unit(v[1]) as i32 } (o, t.color) })
}
/// Each triangle's face as runs (Solid::faces): a varint a face, how many triangles in a row are of it. Empty when `faces` is not one a
/// triangle (a model thinned, or one whose mesher said none).
pub fn face_runs(faces: &[u32], n: usize) -> Vec<u8> {
    if faces.len() != n || n == 0 { return vec![] }
    let mut o = vec![]; let mut run = 1u32;
    for w in faces.windows(2) { if w[1] == w[0] { run += 1 } else { num(&mut o, run); run = 1 } }
    num(&mut o, run); o
}
/// A part frame's `n` and `mesh` (plot::part_frame) of these triangles, placed by the identity: the same bytes as `of`'s mesh.
pub fn part_mesh(ts: &[Tri3]) -> (u32, Vec<u8>) {
    let (mut d, mut c, mut p) = (Vec::with_capacity(ts.len() * 16), 0u32, [0u32; 3]);
    for (t, color) in ints(ts) { num(&mut d, color ^ c); c = color; for k in 0..3 { for a in 0..3 { let v = t[3 * k + a] as u32; num(&mut d, zig(v.wrapping_sub(p[a]))); p[a] = v } } }
    (ts.len() as u32, d)
}
/// Solid.of: a model's triangles as a solid; None for no triangles (Line.solid prints nothing for one)
pub fn of(ts: &[Tri3]) -> Option<Solid> {
    if ts.len() < 2 * BATCH { return encode(ts, None) }
    use rayon::prelude::*;
    // Seed each run from the preceding triangle. Ordered concatenation gives
    // exactly the serial byte stream, including colour changes at boundaries.
    let runs: Vec<_> = ts.par_chunks(BATCH).enumerate().map(|(i, chunk)| {
        encode(chunk, ts[..i * BATCH].last()).unwrap()
    }).collect();
    let mut out = Solid { n: ts.len() as u32, b: runs[0].b, d: Vec::with_capacity(runs.iter().map(|r| r.d.len()).sum()), faces: vec![], without: "", short: None };
    for run in runs {
        out.d.extend_from_slice(&run.d);
        for k in 0..3 {
            out.b[k] = (out.b[k] as i32).min(run.b[k] as i32) as u32;
            out.b[k+3] = (out.b[k+3] as i32).max(run.b[k+3] as i32) as u32;
        }
    }
    Some(out)
}

fn encode(ts: &[Tri3], previous: Option<&Tri3>) -> Option<Solid> {
    if ts.is_empty() { return None }
    let mut d = Vec::with_capacity(ts.len() * 16);
    let (mut px, mut py, mut pz, mut c) = previous.map_or((0, 0, 0, 0), |t| (unit(t.c[0]), unit(t.c[2]), unit(t.c[1]), t.color));
    let mut b: Option<[i32; 6]> = None; // SE.box compares as two's complement (Box.lt)
    for t in ts {
        num(&mut d, t.color ^ c); c = t.color;
        for v in [t.a, t.b, t.c] {
            let (x, y, z) = (unit(v[0]), unit(v[2]), unit(v[1]));
            num(&mut d, zig(x.wrapping_sub(px))); num(&mut d, zig(y.wrapping_sub(py))); num(&mut d, zig(z.wrapping_sub(pz)));
            (px, py, pz) = (x, y, z);
            let (i, j, k) = (x as i32, y as i32, z as i32);
            b = Some(match b { None => [i, j, k, i, j, k], Some([x0, y0, z0, x1, y1, z1]) => [x0.min(i), y0.min(j), z0.min(k), x1.max(i), y1.max(j), z1.max(k)] });
        }
    }
    Some(Solid { n: ts.len() as u32, b: b.unwrap().map(|v| v as u32), d, faces: vec![], without: "", short: None })
}
/// A glTF place (millimetres, z up: backplane-step2glb's) as a part frame's, from integers of a `per`th of the wire's 10 micrometres.
pub fn place(m: &[f32; 12], per: f32) -> [f32; 12] {
    let up = [1.0, -1.0, 1.0]; // the wire's y points the other way
    std::array::from_fn(|i| { let (r, c) = (i / 4, i % 4); up[r] * m[i] * if c == 3 { 100.0 } else { up[c] / per } })
}
/// A STEP's model with its equal solids written once (`plot::Short`), when it has some and that is under three quarters of the bytes. Its triangles
/// are the ones `unfold` makes of it, so a client that takes the short form and one that does not hold the same model, byte for byte. A
/// copied solid's own corners go in micrometres: its copies round as the triangles written one by one do.
pub fn short(ts: Vec<Tri3>, faces: Vec<u32>, same: &[Same]) -> Option<Solid> {
    if same.is_empty() || faces.len() != ts.len() { return None }
    // the lone triangles, in the place of them all: a big model is not held twice
    let (all, mut lone, mut own, mut at, mut to) = (ts.len(), ts, faces, 0, 0);
    for (from, upto) in same.iter().map(|s| (s.first, s.first + s.tris.len() * s.at.len())).chain([(all, all)]) {
        if from < at || upto > all { return None }
        lone.copy_within(at..from, to); own.copy_within(at..from, to); to += from - at; at = upto;
    }
    lone.truncate(to); lone.shrink_to_fit(); own.truncate(to);
    metres(&mut lone); upright(&mut lone);
    let (n, d) = part_mesh(&lone);
    let mut sh = Short { n, d, faces: face_runs(&own, lone.len()), same: vec![] };
    drop((lone, own));
    for s in same {
        let mut t = s.tris.clone(); metres(&mut t); upright(&mut t);
        for t in &mut t { for v in [&mut t.a, &mut t.b, &mut t.c] { *v = v.map(|x| x * 10.0) } }
        let ((n, d), runs) = (part_mesh(&t), face_runs(&s.faces, s.tris.len()));
        for w in [n, s.at.len() as u32, d.len() as u32, runs.len() as u32] { sh.same.extend_from_slice(&w.to_le_bytes()) }
        for m in &s.at { for x in place(m, 10.0) { sh.same.extend_from_slice(&x.to_le_bytes()) } }
        sh.same.extend_from_slice(&d); sh.same.extend_from_slice(&runs);
    }
    let (n, d, faces) = unfold(&sh, all)?;
    if (sh.d.len() + sh.faces.len() + sh.same.len()) * 4 > d.len() * 3 { return None }
    Some(Solid { n, b: mesh_box(n, &d)?, d, faces, without: "", short: Some(Box::new(sh)) })
}
/// Plot.of.solid: the plot of a model: no chunks, Box.empty, thickness 0 (None: Line.solid prints nothing and no mesh goes out)
pub fn plot(so: Option<Solid>) -> Plot {
    let e = Rect { x0: 2147483647, y0: 2147483647, x1: 2147483648, y1: 2147483648 };
    Plot { cs: vec![], b: e, thick: 0, solid: so, edge: e, note: String::new(), warn: false }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tri(a: [f32; 3], b: [f32; 3], c: [f32; 3], color: u32) -> Tri3 { Tri3 { a, b, c, color } }
    fn read(d: &[u8]) -> Vec<u32> { let (mut o, mut z, mut s) = (vec![], 0u32, 0); for b in d { z |= ((*b & 127) as u32) << s; s += 7; if b & 128 == 0 { o.push(z); z = 0; s = 0 } } o }
    fn unzig(z: u32) -> i32 { ((z >> 1) ^ 0u32.wrapping_sub(z & 1)) as i32 }
    #[test] fn a_step_within_its_budget_is_kept_exact_and_one_over_it_thinned_as_little_as_fits() {
        let fine: Vec<Tri3> = (0..200).map(|i| { let a = i as f32 * 0.0314; tri([a.cos() * 0.003, a.sin() * 0.003, 0.0], [(a + 0.0314).cos() * 0.003, (a + 0.0314).sin() * 0.003, 0.0], [0.0, 0.0, 0.0], 1) }).collect();
        let mut model = fine.clone(); model.push(tri([2.0, 0.0, 0.0], [2.0, 0.001, 0.0], [2.0, 0.0, 0.001], 2)); // a 6 mm hole's rim in a 2 m model
        assert_eq!(fit(model.clone(), 1000), model, "within the budget: not one corner moved");
        assert!(thin(model.clone()).len() < 120, "the old grid (a 4000th of 2 m: 0.5 mm) kept {} of the 6 mm rim's 200", thin(model.clone()).len());
        let f = fit(model.clone(), 199); assert!(f.len() <= 199 && f.len() > 150, "over it: the finest grid that fits ({})", f.len());
        assert!(fits_for(MOST_STEP, true) && !fits_for(MOST + 1, false) && fits_for(MOST, false));
        assert!(fits_asked(MOST + 1, false, true) && fits_asked(MOST_ASKED, false, true) && !fits_asked(MOST_ASKED + 1, true, true) && !fits_asked(MOST + 1, false, false));
        assert_eq!(big_for(73 << 20, true, false), "This 3D model is too big to show here (73 MB; the hub reads models up to 64 MB)");
        assert!(is_big(&big_for(MOST_ASKED + 1, false, true)) && !is_big("3D export failed: x"));
    }
    #[test] fn parallel_runs_match_one_serial_mesh() {
        for v in [0., -0.000005, 0.000005, -1.5, 4., 42950., f32::NAN, f32::INFINITY] {
            assert_eq!(unit(v), super::super::schematic::um(v * 100.0));
        }
        let ts: Vec<_> = (0..3 * BATCH + 7).map(|i| {
            let x = (i / BATCH) as f32 - 1.;
            tri([x, -1., 0.], [x, 2., 0.], [x, 0., 3.], i as u32)
        }).collect();
        let (lo, hi) = bounds(&ts);
        assert_eq!(thin(ts.clone()), thin_with_bounds(&ts, lo, hi, 4000.));
        let (a, b) = (of(&ts).unwrap(), encode(&ts, None).unwrap());
        assert_eq!((a.n, a.b, a.d), (b.n, b.b, b.d));
    }
    #[test] fn a_solid_codes_colours_by_xor_and_points_by_zigzag_deltas() {
        let t = [tri([0.001, 0.002, 0.003], [0.002, 0.002, 0.003], [0.001, -0.002, 0.003], 0xff0000), tri([0.0; 3], [0.0; 3], [0.0; 3], 0xff0001)];
        let s = of(&t).unwrap(); let n = read(&s.d);
        assert_eq!(s.n, 2); assert_eq!(n.len(), 20);
        assert_eq!(n[0], 0xff0000); assert_eq!(n[10], 1); // the colour, then the XOR with the one before
        assert_eq!((unzig(n[1]), unzig(n[2]), unzig(n[3])), (100, 300, 200)); // board x, y = glTF x, z; z up = glTF y; 10 um units
        assert_eq!((unzig(n[4]), unzig(n[5]), unzig(n[6])), (100, 0, 0));
        assert_eq!((unzig(n[7]), unzig(n[8]), unzig(n[9])), (-100, 0, -400));
        assert_eq!(s.b.map(|v| v as i32), [0, 0, -200, 200, 300, 200]);
    }
    #[test] fn thinning_drops_a_collapsed_triangle_and_keeps_heights() {
        // a box 1 m across: cells of about 0.4 mm
        let big = tri([0.0, 0.0, 0.0], [1.0, 0.25, 0.0], [0.0, 0.5, 1.0], 7);
        let speck = tri([0.5, 0.0, 0.5], [0.5001, 0.0, 0.5], [0.5, 0.0, 0.5001], 7);
        let out = thin(vec![big, speck]);
        assert_eq!(out.len(), 1); assert_eq!(out[0].a[1], 0.0); assert_eq!(out[0].b[1], 0.25); assert_eq!(out[0].c[1], 0.5);
        assert_ne!(out[0].b[0], 1.0); // moved across, to a cell's centre
    }
}
