//! 3D / Mech: the hub's `solid` frame (CBOR {key, n, mesh, box3, none, ...}; mesh = varints: per triangle the colour XOR the previous one's, then
//! three vertices as zigzag deltas of x y z in 10 micrometres, board axes, z up). Decoding and drawing run on a worker thread, on the GPU (solid_gpu.rs: the model is uploaded once)
//! or else on the cores (raster.rs); the page only receives finished images, so input never waits for a model. The latest request wins, but a picture of a drag is never given up
//! part-way: a mouse moves faster than a picture is drawn, and giving up on each one for the next leaves the screen still until the pointer stops. The camera is the
//! product's free orbit (0.14's solid.js `Orbit`): the model follows the pointer in any direction about its centre, the wheel zooms at the pointer (1.16 a notch)
//! between 1/60 and 20 times the fitted distance, a right/middle or shift drag moves it 1:1, a double click fits, and its keys are 0.14's. The image is as big as
//! the panel in device pixels (a draft while it moves). Nothing repaints while idle.
use gpui::{prelude::*, *};
use crate::i18n::{t, tf, trs};
use super::raster;
#[cfg(test)] use super::raster::render;
#[path = "../../../host/crates/bp-kicad-core/src/unfold.rs"] #[allow(dead_code)] mod unfold;
#[path = "../../../host/crates/bp-kicad-core/src/meshpack.rs"] #[allow(dead_code)] mod meshpack;
use std::sync::{atomic::{AtomicU64, Ordering}, Arc, Condvar, Mutex};

pub const MAX_TRIANGLES: usize = (64 << 20) / 84;
pub const MAX_PIXELS: usize = 2880 * 1800;
/// A frame this big takes a moment to decode: the page says so meanwhile.
const BUILDING_BYTES: usize = 512 << 10;
/// the most pixels a draft covers: beyond it the draft is drawn smaller and stretched
const DRAFT_PIXELS: usize = 1600 * 1000;
/// A picture in motion should take about a display frame or two: a slower one (a machine drawing on its cores, a big model) makes the next
/// smaller (stretched to the panel, sharp again at rest), a quick one lets it grow back, between 1/8 and all of DRAFT_PIXELS.
pub fn draft_scale(scale: f32, ms: f64) -> f32 {
    if !scale.is_finite() { return 1.0 }
    if !ms.is_finite() { return scale.clamp(0.125, 1.0) }
    (if ms > 30.0 { scale * 0.7 } else if ms < 12.0 { scale * 1.15 } else { scale }).clamp(0.125, 1.0)
}
/// Samples a pixel a side: 1 for a draft, then as many as the panel's size leaves cheap (3 x 3 up to ~0.5 MP, 2 x 2 up to ~3 MP, none beyond).
pub fn samples(w: usize, h: usize, draft: bool) -> usize {
    if draft { return 1 }
    let px = w.saturating_mul(h);
    if px <= 520_000 { 3 } else if px <= 3_000_000 { 2 } else { 1 }
}
pub(super) const FOV: f32 = 35.0 * std::f32::consts::PI / 180.0;

/// What a very large board is drawn without: the hub says it on the model, the page tells the person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeftOut { Nothing, Lettering, Silkscreen }
impl LeftOut {
    fn of(word: &str) -> LeftOut { match word { "lettering" => LeftOut::Lettering, "silkscreen" => LeftOut::Silkscreen, _ => LeftOut::Nothing } }
    /// The line under the board; None when it is drawn whole.
    pub fn words(self) -> Option<String> { match self { LeftOut::Nothing => None, LeftOut::Lettering => Some(t("gpui.c.solid.large.lettering")), LeftOut::Silkscreen => Some(t("gpui.c.solid.large.silkscreen")) } }
}
#[derive(Clone, Debug, PartialEq)]
/// `groups`: each triangle's fade group, 0 the board (always shown), k the k-th part frame (it fades in); empty for a model with no parts.
/// `refs`: a part frame's mesh only: the reference designator of each instance (the frame's `refs`; "" none), its triangles `tris.len() / refs.len()`
/// an instance in the instances' order. What a click on the model picks (`pick`).
/// `rough`: a STEP's first picture (`level` 0, hub.rs `levels`), its model still to come: nothing is measured on it.
/// `without`: a board's mesh only: what the hub left out of it because the board is so large (the frame's `without`).
pub struct Mesh { pub tris: Vec<[f32; 9]>, pub normals: Vec<[f32; 9]>, pub colors: Vec<u32>, pub center: [f32; 3], pub radius: f32, pub groups: Vec<u32>, pub refs: Vec<String>, pub without: LeftOut, pub rough: bool }

struct Varints<'a> { b: &'a [u8], at: usize, valid: bool }
impl<'a> Varints<'a> {
    fn new(b: &'a [u8]) -> Self { Varints { b, at: 0, valid: true } }
    #[inline]
    fn next(&mut self) -> u32 {
        let Some(&first) = self.b.get(self.at) else { self.valid = false; return 0 };
        self.at += 1;
        if first < 0x80 { return first as u32 }
        let (mut v, mut shift) = ((first & 0x7f) as u32, 7u32);
        loop {
            let Some(&byte) = self.b.get(self.at) else { self.valid = false; return 0 };
            self.at += 1;
            v |= ((byte & 0x7f) as u32).checked_shl(shift).unwrap_or(0);
            if byte & 0x80 == 0 { return v }
            shift += 7; if shift > 35 { self.valid = false; return 0 }
        }
    }
    fn signed(&mut self) -> i32 { let u = self.next(); ((u >> 1) as i32) ^ -((u & 1) as i32) }
    fn more(&self) -> bool { self.at < self.b.len() }
}

/// Mesh from the frame's `n` and `mesh` bytes. Errors when the bytes are not exactly `n` triangles. Coordinates wrap like the encoder's U32 deltas.
#[cfg(test)]
pub fn decode_mesh(n: usize, bytes: &[u8]) -> Result<Mesh, String> { decode_mesh_faces(n, bytes, &[]) }
/// A frame's `faces` (runs: how many triangles in a row are of one B-rep face, varints) as each triangle's face; None when they are not
/// exactly `n` triangles (then normals are creased by angle).
pub fn face_ids(runs: &[u8], n: usize) -> Option<Vec<u32>> {
    if runs.is_empty() { return None }
    let mut v = Varints::new(runs); let mut out = Vec::with_capacity(n); let mut f = 0u32;
    while v.more() { let k = v.next() as usize; if !v.valid || k == 0 || k > n - out.len() { return None } out.extend(std::iter::repeat(f).take(k)); f = f.wrapping_add(1); }
    (out.len() == n).then_some(out)
}
/// `decode_mesh` with the frame's `faces` (empty: none).
pub fn decode_mesh_faces(n: usize, bytes: &[u8], runs: &[u8]) -> Result<Mesh, String> {
    /* i18n-ok: the note is drawn through note_words */ if n == 0 || n > MAX_TRIANGLES || bytes.len() < n * 10 { return Err("Invalid or oversized model".into()) }
    let mut v = Varints::new(bytes);
    let (mut color, mut p) = (0u32, [0i32; 3]);
    let (mut tris, mut colors, mut keys) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n * 3));
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for _ in 0..n {
        color ^= v.next();
        let mut t = [0f32; 9];
        for k in 0..3 {
            // 10 micrometres -> millimetres; the wire is board axes (x right, y down, z up), the orbit is right-handed: (x, -y, z), as the web's `mesh()` does (without it silk text reads mirrored)
            for a in 0..3 { p[a] = p[a].wrapping_add(v.signed()); t[3 * k + a] = if a == 1 { -(p[a] as f32 * 0.01) } else { p[a] as f32 * 0.01 }; }
            for a in 0..3 { lo[a] = lo[a].min(t[3 * k + a]); hi[a] = hi[a].max(t[3 * k + a]); }
            keys.push(p);
        }
        /* i18n-ok: the note is drawn through note_words */ if !v.valid { return Err("Incomplete model".into()) }
        tris.push(t); colors.push(color);
    }
    /* i18n-ok: the note is drawn through note_words */ if v.more() || !v.valid { return Err("Unexpected model bytes".into()) }
    let center = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
    let radius = (0..3).map(|a| (hi[a] - lo[a]) * (hi[a] - lo[a])).sum::<f32>().sqrt() / 2.0;
    let normals = raster::smooth_normals_in(&tris, &keys, face_ids(runs, n).as_deref());
    Ok(Mesh { tris, normals, colors, center, radius: radius.max(1e-3), groups: Vec::new(), refs: Vec::new(), without: LeftOut::Nothing, rough: false })
}

/// Check whether the 3x3 linear part of an instance placement is a non-degenerate uniform-scale
/// rotation/reflection (preserves triangle angles so local smooth normals transform exactly via the cofactor matrix).
fn instance_normal_cofactor(a: &[f32; 12]) -> Option<[[f32; 3]; 3]> {
    // M = diag(1, -1, 1) * A_3x3 (accounts for the wire's Y-down to viewer Y-up flip).
    let r0 = [a[0], a[1], a[2]];
    let r1 = [-a[4], -a[5], -a[6]];
    let r2 = [a[8], a[9], a[10]];
    let l0 = dot(r0, r0);
    let l1 = dot(r1, r1);
    let l2 = dot(r2, r2);
    if !(l0 > 1e-12 && l1 > 1e-12 && l2 > 1e-12) { return None }
    let tol = l0 * 1e-3;
    if (l1 - l0).abs() > tol || (l2 - l0).abs() > tol { return None }
    if dot(r0, r1).abs() > tol || dot(r0, r2).abs() > tol || dot(r1, r2).abs() > tol { return None }
    // Cofactor matrix C = adj(M)^T satisfies (M u) x (M v) = C (u x v) for both det > 0 and det < 0.
    let c0 = cross(r1, r2);
    let c1 = cross(r2, r0);
    let c2 = cross(r0, r1);
    Some([c0, c1, c2])
}

/// `decode_part` with the frame's `faces` (each instance's triangles in the same faces as the model's).
pub fn decode_part_faces(n: usize, bytes: &[u8], at: &[u8], runs: &[u8]) -> Result<Mesh, String> {
    /* i18n-ok: the note is drawn through note_words */ if n == 0 || n > MAX_TRIANGLES || bytes.len() < n * 10 { return Err("Invalid or oversized part".into()) }
    /* i18n-ok: the note is drawn through note_words */ if at.is_empty() || at.len() % 48 != 0 { return Err("Invalid part placement".into()) }
    let k = at.len() / 48;
    /* i18n-ok: the note is drawn through note_words */ if n.saturating_mul(k) > MAX_TRIANGLES { return Err("Too many part triangles".into()) }
    let mut v = Varints::new(bytes);
    let (mut color, mut p) = (0u32, [0i32; 3]);
    let (mut raw, mut cols) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for _ in 0..n {
        color ^= v.next();
        let mut t = [0f32; 9];
        for c in 0..3 { for a in 0..3 { p[a] = p[a].wrapping_add(v.signed()); t[3 * c + a] = p[a] as f32; } }
        /* i18n-ok: the note is drawn through note_words */ if !v.valid { return Err("Incomplete part".into()) }
        raw.push(t); cols.push(color);
    }
    /* i18n-ok: the note is drawn through note_words */ if v.more() || !v.valid { return Err("Unexpected part bytes".into()) }
    let mut placements = Vec::with_capacity(k);
    for m in at.chunks_exact(48) {
        let a: [f32; 12] = std::array::from_fn(|i| f32::from_le_bytes([m[4 * i], m[4 * i + 1], m[4 * i + 2], m[4 * i + 3]]));
        /* i18n-ok: the note is drawn through note_words */ if a.iter().any(|x| !x.is_finite()) { return Err("Invalid part placement".into()) }
        placements.push(a);
    }
    let cofactors: Option<Vec<[[f32; 3]; 3]>> = (k >= 2)
        .then(|| placements.iter().map(instance_normal_cofactor).collect())
        .flatten();
    let (mut tris, mut colors) = (Vec::with_capacity(n * k), Vec::with_capacity(n * k));
    let mut keys = if cofactors.is_some() { Vec::new() } else { Vec::with_capacity(n * k * 3) };
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for a in &placements {
        for (t, c) in raw.iter().zip(&cols) {
            let mut o = [0f32; 9];
            for c3 in 0..3 {
                let (x, y, z) = (t[3 * c3], t[3 * c3 + 1], t[3 * c3 + 2]);
                let w = [a[0] * x + a[1] * y + a[2] * z + a[3], a[4] * x + a[5] * y + a[6] * z + a[7], a[8] * x + a[9] * y + a[10] * z + a[11]];
                if cofactors.is_none() {
                    keys.push([w[0].round() as i32, w[1].round() as i32, w[2].round() as i32]);
                }
                // 10 micrometres -> millimetres, y turned up, as decode_mesh
                o[3 * c3] = w[0] * 0.01; o[3 * c3 + 1] = -w[1] * 0.01; o[3 * c3 + 2] = w[2] * 0.01;
                for q in 0..3 { lo[q] = lo[q].min(o[3 * c3 + q]); hi[q] = hi[q].max(o[3 * c3 + q]); }
            }
            tris.push(o); colors.push(*c);
        }
    }
    let center = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
    let radius = (0..3).map(|a| (hi[a] - lo[a]) * (hi[a] - lo[a])).sum::<f32>().sqrt() / 2.0;
    /* i18n-ok: the note is drawn through note_words */ if !radius.is_finite() || center.iter().any(|x| !x.is_finite()) { return Err("Invalid part placement".into()) }
    let base_faces = face_ids(runs, n);
    let normals = if let Some(cofs) = cofactors {
        // Compute smooth normals once on the base part mesh, then transform into each instance via cofactor(M).
        let mut base_tris = Vec::with_capacity(n);
        let mut base_keys = Vec::with_capacity(n * 3);
        for t in &raw {
            base_tris.push([
                t[0] * 0.01, t[1] * 0.01, t[2] * 0.01,
                t[3] * 0.01, t[4] * 0.01, t[5] * 0.01,
                t[6] * 0.01, t[7] * 0.01, t[8] * 0.01,
            ]);
            for c3 in 0..3 { base_keys.push([t[3 * c3] as i32, t[3 * c3 + 1] as i32, t[3 * c3 + 2] as i32]); }
        }
        let base_normals = raster::smooth_normals_in(&base_tris, &base_keys, base_faces.as_deref());
        let mut normals = Vec::with_capacity(n * k);
        for cof in cofs {
            for bn in &base_normals {
                let mut tn = [0f32; 9];
                for c3 in 0..3 {
                    let v = [bn[3 * c3], bn[3 * c3 + 1], bn[3 * c3 + 2]];
                    let rn = [dot(cof[0], v), dot(cof[1], v), dot(cof[2], v)];
                    let l2 = dot(rn, rn);
                    if l2 > 1e-20 {
                        let inv = 1.0 / l2.sqrt();
                        tn[3 * c3] = rn[0] * inv; tn[3 * c3 + 1] = rn[1] * inv; tn[3 * c3 + 2] = rn[2] * inv;
                    }
                }
                normals.push(tn);
            }
        }
        normals
    } else {
        // each instance's faces are the model's, numbered apart (a face of one instance never blends with another's)
        let faces = base_faces.and_then(|f| {
            let top = f.last().map_or(0u32, |x| x.saturating_add(1));
            let mut all = Vec::with_capacity(n * k);
            for i in 0..u32::try_from(k).ok()? {
                let base = i.checked_mul(top)?;
                for &x in &f { all.push(x.checked_add(base)?); }
            }
            Some(all)
        });
        raster::smooth_normals_in(&tris, &keys, faces.as_deref())
    };
    Ok(Mesh { tris, normals, colors, center, radius: radius.max(1e-3), groups: Vec::new(), refs: Vec::new(), without: LeftOut::Nothing, rough: false })
}

/// The board and the parts that have come, as one model: the board's triangles (group 0) then each part frame's (group 1, 2...). Its
/// centre and size are the board's, so arriving parts never move the camera.
/// One layer's triangles onto a combined mesh, as fade group `g` (what `combine` does a layer).
pub fn append(m: &mut Mesh, l: &Mesh, g: u32) { m.tris.extend_from_slice(&l.tris); m.normals.extend_from_slice(&l.normals); m.colors.extend_from_slice(&l.colors); m.groups.resize(m.tris.len(), g); }
pub fn combine(board: Option<&Mesh>, parts: &[Arc<Mesh>]) -> Option<Mesh> {
    let first = board.or(parts.first().map(|p| &**p))?;
    let n = board.map_or(0, |b| b.tris.len()) + parts.iter().map(|p| p.tris.len()).sum::<usize>();
    let mut m = Mesh { tris: Vec::with_capacity(n), normals: Vec::with_capacity(n), colors: Vec::with_capacity(n), center: first.center, radius: first.radius, groups: Vec::with_capacity(n), refs: Vec::new(), without: LeftOut::Nothing, rough: false };
    if let Some(b) = board { m.tris.extend_from_slice(&b.tris); m.normals.extend_from_slice(&b.normals); m.colors.extend_from_slice(&b.colors); m.groups.resize(b.tris.len(), 0); }
    for (g, p) in parts.iter().enumerate() { m.tris.extend_from_slice(&p.tris); m.normals.extend_from_slice(&p.normals); m.colors.extend_from_slice(&p.colors); m.groups.resize(m.tris.len(), g as u32 + 1); }
    Some(m)
}
/// The model on show in layers: the board (fade group 0) and each part frame come so far (group k + 1), each its own allocation, so a
/// part that arrives adds itself and moves nothing already made (the GPU keeps a buffer a layer; `combine` makes one mesh of them only for
/// the CPU's drawing). Its centre and size are the board's (else the first part's), so arriving parts never move the camera.
pub struct Layers { pub board: Option<Arc<Mesh>>, pub parts: Vec<Arc<Mesh>>, pub center: [f32; 3], pub radius: f32 }
impl Layers {
    pub fn of(board: Option<Arc<Mesh>>, parts: Vec<Arc<Mesh>>) -> Option<Layers> {
        let first = board.as_ref().or(parts.first())?;
        let (center, radius) = if board.is_some() { (first.center, first.radius) } else { bound(&parts) };
        Some(Layers { board, parts, center, radius })
    }
    pub fn tris(&self) -> usize { self.board.as_ref().map_or(0, |b| b.tris.len()) + self.parts.iter().map(|p| p.tris.len()).sum::<usize>() }
    /// Each layer with its fade group.
    pub fn list(&self) -> Vec<(&Arc<Mesh>, Option<u32>)> { self.board.iter().map(|b| (b, Some(0))).chain(self.parts.iter().enumerate().map(|(g, p)| (p, Some(g as u32 + 1)))).collect() }
    /// One mesh of them all (`combine`).
    pub fn combined(&self) -> Option<Mesh> { combine(self.board.as_deref(), &self.parts) }
}
/// The sphere around every part (a model streamed in parts with no board under them: a STEP's): the box of the parts' spheres, then the
/// smallest sphere about its centre that holds each of them.
pub fn bound(parts: &[Arc<Mesh>]) -> ([f32; 3], f32) {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in parts { for a in 0..3 { lo[a] = lo[a].min(p.center[a] - p.radius); hi[a] = hi[a].max(p.center[a] + p.radius); } }
    if parts.is_empty() { return ([0.0; 3], 1e-3) }
    let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
    let r = parts.iter().map(|p| dot(sub(p.center, c), sub(p.center, c)).sqrt() + p.radius).fold(1e-3f32, f32::max);
    (c, r)
}
/// Whether the camera, fitted to `was` and not moved since, fits again to `now`: the model it shows moved or changed size by more than a
/// fiftieth of itself (a streamed model growing as its parts come, then its whole model).
pub fn refit(was: ([f32; 3], f32), now: ([f32; 3], f32)) -> bool {
    let d = dot(sub(was.0, now.0), sub(was.0, now.0)).sqrt();
    d > now.1 * 0.02 || (now.1 - was.1).abs() > now.1 * 0.02
}
/// How long a part takes to fade in.
pub const FADE_MS: f32 = 300.0;
/// The 3D tools' height and top: a 22 px button centred in the 32 px header row beside the pane.
const TOOL_H: f32 = 22.0;
const TOOL_TOP: f32 = 5.0;
/// What the page says while the first picture of a model it holds is drawn.
/* i18n-ok: drawn through trs */ const DRAWING: &str = "Drawing the view…";
/// The page's own stage while it decodes a large model (the hub has sent it by then).
/* i18n-ok: compared with the stage; drawn through trs (stage_line) */ const BUILDING: &str = "Building the view…";
/// What the note under a model says when the hub could not make a newer revision and the last one stays (kept in English: note_words draws it).
/* i18n-ok: drawn through note_words */ const PREVIOUS_SHOWN: &str = " — previous saved revision shown";
/// And when what stays is the rough first picture of this very revision: its full detail could not be made.
/* i18n-ok: drawn through note_words */ const ROUGH_SHOWN: &str = " — rough picture shown";
/// The quiet line while the picture on show is the rough one and its model is still made.
/* i18n-ok: drawn through trs */ const SHARPENING: &str = "Loading detail…";
/// The page's note in the reader's language: the hub's words (or the page's own) through the catalog, with the "previous revision shown" tail said apart.
pub fn note_words(note: &str) -> String {
    if let Some(why) = note.strip_suffix(ROUGH_SHOWN) { return tf("gpui.c.solid.rough", &[("why", trs(why).into())]) }
    match note.strip_suffix(PREVIOUS_SHOWN) { Some(why) => tf("gpui.c.solid.previous", &[("why", trs(why).into())]), None => trs(note) }
}
/// A part group's opacity `ms` after it showed.
pub fn fade_at(ms: f32) -> f32 { if !ms.is_finite() { 1.0 } else { (ms / FADE_MS).clamp(0.0, 1.0) } }
/// The progress the page shows while parts stream ("" when there are none to wait for).
/* i18n-ok: drawn through trs */ pub fn progress(done: u32, of: u32) -> String { if of == 0 || done >= of { String::new() } else { format!("parts {done}/{of}") } }

// ---- the frame: a minimal CBOR map reader (text keys, or the wire dictionary's integer keys; byte strings) ------
#[cfg(test)]
#[derive(Debug, Clone, PartialEq)]
pub enum Item { Int(i64), Bool(bool), Text(String), Bytes(Vec<u8>), Array(Vec<Item>), Other }
enum ItemRef<'a> { Int(i64), Bool(bool), Text(&'a str), Bytes(&'a [u8]), Array(Vec<ItemRef<'a>>), Parts(u32), Other }
#[cfg(test)]
impl<'a> ItemRef<'a> {
    fn into_owned(self) -> Item {
        match self {
            ItemRef::Int(v) => Item::Int(v), ItemRef::Bool(v) => Item::Bool(v),
            ItemRef::Text(s) => Item::Text(s.to_string()), ItemRef::Bytes(b) => Item::Bytes(b.to_vec()),
            ItemRef::Array(a) => Item::Array(a.into_iter().map(ItemRef::into_owned).collect()),
            ItemRef::Parts(_) | ItemRef::Other => Item::Other,
        }
    }
}
fn head(b: &[u8], at: &mut usize) -> Option<(u8, u64)> {
    let h = *b.get(*at)?; *at += 1; let (major, ai) = (h >> 5, h & 31);
    let n = match ai {
        0..=23 => ai as u64,
        24 => { let v = *b.get(*at)? as u64; *at += 1; v }
        25 => { let end = at.checked_add(2)?; let v = u16::from_be_bytes(b.get(*at..end)?.try_into().ok()?) as u64; *at = end; v }
        26 => { let end = at.checked_add(4)?; let v = u32::from_be_bytes(b.get(*at..end)?.try_into().ok()?) as u64; *at = end; v }
        27 => { let end = at.checked_add(8)?; let v = u64::from_be_bytes(b.get(*at..end)?.try_into().ok()?); *at = end; v }
        _ => return None,
    };
    Some((major, n))
}
fn item_ref<'a>(b: &'a [u8], at: &mut usize, depth: usize) -> Option<ItemRef<'a>> {
    if depth > 8 { return None }
    let (major, n) = head(b, at)?;
    Some(match major {
        0 => ItemRef::Int(i64::try_from(n).ok()?),
        1 => ItemRef::Int((-1i64).checked_sub(i64::try_from(n).ok()?)?),
        2 => { let len = usize::try_from(n).ok()?; let end = at.checked_add(len)?; let v = b.get(*at..end)?; *at = end; ItemRef::Bytes(v) }
        3 => { let len = usize::try_from(n).ok()?; let end = at.checked_add(len)?; let v = std::str::from_utf8(b.get(*at..end)?).ok()?; *at = end; ItemRef::Text(v) }
        4 => { if n > 1 << 20 { return None } let mut a = Vec::with_capacity((n as usize).min(256)); for _ in 0..n { a.push(item_ref(b, at, depth + 1)?); } ItemRef::Array(a) }
        5 => { for _ in 0..n.checked_mul(2)? { skip(b, at, depth + 1)?; } ItemRef::Other } // a map's entries are stepped over, so what follows it reads right
        6 => return item_ref(b, at, depth + 1), // a tag has one value: the tag number was the head's argument (as wire.rs reads it)
        7 if n == 20 => ItemRef::Bool(false),
        7 if n == 21 => ItemRef::Bool(true),
        _ => ItemRef::Other,
    })
}
fn read_key_ref<'a>(b: &'a [u8], at: &mut usize, depth: usize) -> Option<&'a str> {
    match item_ref(b, at, depth)? {
        ItemRef::Text(t) => Some(t),
        ItemRef::Int(i) => crate::wire::KEYS.get(usize::try_from(i).ok()?).copied(),
        _ => None,
    }
}
/// Step over one CBOR item without building it (byte strings are not copied).
fn skip(b: &[u8], at: &mut usize, depth: usize) -> Option<()> {
    if depth > 8 { return None }
    let (major, n) = head(b, at)?;
    match major {
        2 | 3 => { let len = usize::try_from(n).ok()?; *at = at.checked_add(len)?; if *at > b.len() { return None } }
        4 => { for _ in 0..n { skip(b, at, depth + 1)?; } }
        5 => { for _ in 0..n.checked_mul(2)? { skip(b, at, depth + 1)?; } }
        6 => { skip(b, at, depth + 1)?; }
        _ => {}
    }
    Some(())
}
/// Borrowed `key` text only: zero heap allocations on the UI thread's frame router (`accept`).
fn peek_key_str(b: &[u8]) -> Option<&str> {
    let mut at = 0; let (major, n) = head(b, &mut at)?; if major != 5 || n > 256 { return None }
    for _ in 0..n {
        let name = read_key_ref(b, &mut at, 1)?;
        if name == "key" { return match item_ref(b, &mut at, 1)? { ItemRef::Text(t) => Some(t), _ => None } }
        skip(b, &mut at, 1)?;
    }
    None
}
/// The frame's `key` text only: the map is walked and every other value skipped, so a large `mesh` is not copied.
pub fn peek_key(b: &[u8]) -> Option<String> { peek_key_str(b).map(str::to_string) }
/// `parts:{of, rev}` map value read inline while scanning the frame (single pass, no copies).
fn read_parts_map(b: &[u8], at: &mut usize) -> Option<u32> {
    let (major, m) = head(b, at)?; if major != 5 || m > 16 { return None }
    let mut of = 0u32;
    for _ in 0..m {
        let k = match item_ref(b, at, 2)? { ItemRef::Text(t) => t, _ => return None };
        match item_ref(b, at, 2)? { ItemRef::Int(v) if k == "of" && v >= 0 => of = v.min(u32::MAX as i64) as u32, _ => {} }
    }
    Some(of)
}
/// Zero-copy frame map as `(key, ItemRef)` pairs; byte strings borrow directly from `b`.
fn read_frame_ref<'a>(b: &'a [u8]) -> Option<Vec<(&'a str, ItemRef<'a>)>> {
    let mut at = 0; let (major, n) = head(b, &mut at)?; if major != 5 || n > 256 { return None }
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let key = read_key_ref(b, &mut at, 1)?;
        let val = if key == "parts" && b.get(at).is_some_and(|&h| (h >> 5) == 5) {
            let mut sub = at;
            if let Some(of) = read_parts_map(b, &mut sub) { at = sub; ItemRef::Parts(of) }
            else { item_ref(b, &mut at, 1)? }
        } else {
            item_ref(b, &mut at, 1)?
        };
        out.push((key, val));
    }
    Some(out)
}
/// The frame's map as (key, value) pairs; integer keys go through the wire dictionary.
#[cfg(test)]
pub fn read_frame(b: &[u8]) -> Option<Vec<(String, Item)>> {
    Some(read_frame_ref(b)?.into_iter().map(|(k, v)| (k.to_string(), v.into_owned())).collect())
}
#[derive(Debug, PartialEq)]
pub enum SolidFrame { Model(String, Arc<Mesh>), /// why there is no model (the hub's `none`), its `retryable` flag and its `big` one (refused for its
    /// size, so the page offers "Load it anyway"); the previous model stays
    Note(String, String, Option<bool>, bool), Bad(String),
    /// the parts of the model start again: `of` instances will come
    Parts(String, u32),
    /// one part model at its instances (placed), and how many instances have now come
    Part(String, Arc<Mesh>, u32),
    /// what the hub is doing to make the model (`text`, "" when done), for how long already and about how long it took the last time (ms, 0 unknown)
    Stage(String, String, u64, u64) }
pub(crate) fn is_solid_key(k: &str) -> bool { k.starts_with("2|") || k.starts_with("3|") || k.starts_with("4|") }
/// A solid frame as the page uses it; None when the bytes are not a solid frame at all.
pub fn parse_frame(b: &[u8]) -> Option<SolidFrame> {
    parse_with_cache(b, None)
}

// The hub replays layers after a switch or edit. Keep only weak references so
// the page still controls mesh lifetimes. Reusing its Arc also preserves the
// GPU upload and the CPU drawer's incremental prefix. Hash the entire frame:
// placements, face boundaries and picking refs all affect the decoded mesh.
#[derive(Default)]
struct MeshCache(std::collections::HashMap<[u8; 32], std::sync::Weak<Mesh>>);
impl MeshCache {
    fn decode(cache: Option<&mut Self>, frame: &[u8], build: impl FnOnce() -> Result<Mesh, String>) -> Result<Arc<Mesh>, String> {
        let Some(cache) = cache else { return build().map(Arc::new) };
        let digest = ring::digest::digest(&ring::digest::SHA256, frame);
        let id: [u8; 32] = digest.as_ref().try_into().unwrap();
        if let Some(mesh) = cache.0.get(&id).and_then(std::sync::Weak::upgrade) {
            return Ok(mesh);
        }
        let mesh = Arc::new(build()?);
        const LIMIT: usize = 4096;
        if cache.0.len() >= LIMIT {
            cache.0.retain(|_, m| m.strong_count() > 0);
            if cache.0.len() >= LIMIT { cache.0.clear(); }
        }
        cache.0.insert(id, Arc::downgrade(&mesh));
        Ok(mesh)
    }
}

fn parse_with_cache(b: &[u8], cache: Option<&mut MeshCache>) -> Option<SolidFrame> {
    let f = read_frame_ref(b)?;
    let get = |k: &str| f.iter().find(|(n, _)| *n == k).map(|(_, v)| v);
    let key = match get("key") { Some(ItemRef::Text(k)) => *k, _ => return None };
    if !is_solid_key(key) { return None }
    let key = key.to_string();
    if let Some(ItemRef::Text(why)) = get("none") {
        let retryable = match get("retryable") { Some(ItemRef::Bool(b)) => Some(*b), _ => None };
        return Some(SolidFrame::Note(key, (*why).to_string(), retryable, matches!(get("big"), Some(ItemRef::Bool(true)))))
    }
    if let Some(ItemRef::Text(text)) = get("stage") {
        let ms = |k: &str| match get(k) { Some(ItemRef::Int(v)) if *v > 0 => *v as u64, _ => 0 };
        return Some(SolidFrame::Stage(key, (*text).to_string(), ms("ms"), ms("about")))
    }
    if let Some(ItemRef::Parts(of)) = get("parts") { return Some(SolidFrame::Parts(key, *of)) }
    // meshes the hub packed for this window (`pack: true`, hub.rs): the frame's bytes are read as the mesh they stand for
    let packed = matches!(get("packed"), Some(ItemRef::Int(1)));
    let count = match get("n") { Some(ItemRef::Int(n)) if *n >= 0 && *n as usize <= MAX_TRIANGLES => *n as u32, _ => 0 };
    let bytes = |k: &str, un: &dyn Fn(&[u8]) -> Option<Vec<u8>>| match get(k) {
        Some(ItemRef::Bytes(b)) if packed => un(b).map(|b| Some(std::borrow::Cow::Owned(b))),
        Some(ItemRef::Bytes(b)) => Some(Some(std::borrow::Cow::Borrowed(*b))),
        _ => Some(None),
    };
    /* i18n-ok: the note is drawn through note_words */ let invalid = || "Invalid or oversized model".to_string();
    let unpack = || bytes("mesh", &|b| meshpack::unpack(count, b)).flatten().ok_or_else(invalid);
    if let Some(ItemRef::Text(_id)) = get("part") {
        /* i18n-ok: the note is drawn through note_words */ let (Some(ItemRef::Bytes(_)), Some(ItemRef::Bytes(at))) = (get("mesh"), get("at")) else { return Some(SolidFrame::Bad("part without its model".into())) };
        /* i18n-ok: the note is drawn through note_words */ let n = match get("n") { Some(ItemRef::Int(n)) if *n > 0 => *n as usize, _ => return Some(SolidFrame::Bad("missing triangle count".into())) };
        let done = match get("done") { Some(ItemRef::Int(d)) if *d >= 0 => (*d).min(u32::MAX as i64) as u32, _ => 0 };
        let runs = match get("faces") { Some(ItemRef::Bytes(b)) => *b, _ => &[] };
        // each instance's reference (one an instance, or none of them: a list of another length names nothing)
        let refs: Vec<String> = match get("refs") { Some(ItemRef::Array(a)) if a.len().saturating_mul(48) == at.len() => a.iter().map(|r| match r { ItemRef::Text(t) => (*t).to_string(), _ => String::new() }).collect(), _ => Vec::new() };
        return Some(match MeshCache::decode(cache, b, || {
            let mut m = decode_part_faces(n, &unpack()?, at, runs)?;
            m.refs = refs;
            Ok(m)
        }) { Ok(m) => SolidFrame::Part(key, m, done), Err(e) => SolidFrame::Bad(e) })
    }
    let Some(ItemRef::Bytes(_)) = get("mesh") else { return None }; // a note about the parts is not a model
    let count = match get("n") { Some(ItemRef::Int(n)) if *n >= 0 => *n as usize, _ => 0 };
    let runs = match get("faces") { Some(ItemRef::Bytes(b)) => *b, _ => &[] };
    Some(match MeshCache::decode(cache, b, || {
        let mesh = unpack()?;
        let whole = match bytes("same", &meshpack::unpack_same).ok_or_else(invalid)? {
            Some(same) => match unfold::unfold(&unfold::Short { n: count as u32, d: mesh.to_vec(), faces: runs.to_vec(), same: same.to_vec() }, MAX_TRIANGLES) {
                Some(w) => Some(w),
                None => return Err(invalid()),
            },
            _ => None,
        };
        let (n, mesh, runs) = whole.as_ref().map_or((count, &*mesh, runs), |(n, d, f)| (*n as usize, d.as_slice(), f.as_slice()));
        /* i18n-ok: the note is drawn through note_words */ if n == 0 { return Err("missing triangle count".into()) }
        let without = match get("without") { Some(ItemRef::Text(w)) => LeftOut::of(w), _ => LeftOut::Nothing };
        let mut m = decode_mesh_faces(n, mesh, runs)?;
        m.without = without; m.rough = matches!(get("level"), Some(ItemRef::Int(0)));
        Ok(m)
    }) { Ok(m) => SolidFrame::Model(key, m), Err(e) => SolidFrame::Bad(e) })
}

// ---- the camera: free orbit ------------------------------------------------------------------------------------
/// 0.14's `Orbit` (src/web/solid.js): the view turns about the model's centre (`pivot`), and a pan or a zoom at the pointer moves it within
/// the view's plane (`shift`, right and up from the pivot at its depth), so a turn keeps the model where the person put it on the screen.
/// `target` is pivot + right·shift[0] + up·shift[1], kept up to date by every move (`place`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera { pub right: [f32; 3], pub up: [f32; 3], pub fwd: [f32; 3], pub target: [f32; 3], pub dist: f32, pub fit: f32, pub pivot: [f32; 3], pub shift: [f32; 2] }
fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] { [a[0] + b[0], a[1] + b[1], a[2] + b[2]] }
fn mul(a: [f32; 3], s: f32) -> [f32; 3] { [a[0] * s, a[1] * s, a[2] * s] }
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] { [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]] }
fn norm(a: [f32; 3]) -> [f32; 3] { let l = dot(a, a).sqrt(); if l > 0.0 { mul(a, 1.0 / l) } else { [0.0, 0.0, 1.0] } }
/// `v` turned by `angle` about the unit `axis` (Rodrigues).
fn rotate(v: [f32; 3], axis: [f32; 3], angle: f32) -> [f32; 3] {
    let (s, c) = angle.sin_cos(); add(add(mul(v, c), mul(cross(axis, v), s)), mul(axis, dot(axis, v) * (1.0 - c)))
}
/// A wheel event as a zoom factor (over 1: closer). A mouse wheel comes in lines (gpui: 3 a notch, fractions from a high-resolution wheel) and
/// turns 1.16 a notch, as 0.14's 100 px notch did (exp(100 · 0.0015)); a touchpad's pixels zoom smoothly, and with ctrl (a pinch, as browsers
/// send one) faster, as 0.14's pinch did.
pub fn wheel_zoom(lines: Option<f32>, pixels: f32, ctrl: bool) -> f32 {
    let k = match lines { Some(l) => l * 0.05, None => pixels * if ctrl { 0.01 } else { 0.004 } };
    if !k.is_finite() { return 1.0 }
    k.clamp(-2.0, 2.0).exp()
}
/// A trackpad pinch (gpui's `PinchEvent`, AppKit's magnification) as a zoom factor (over 1: closer): AppKit's convention is a scale of
/// 1 + magnification per event; one event's step is held to 0.5 .. 2 so a stray huge value cannot jump the view, and anything not finite is no zoom.
pub fn pinch_zoom(magnification: f32) -> f32 {
    if !magnification.is_finite() { return 1.0 }
    (1.0 + magnification).clamp(0.5, 2.0)
}
impl Camera {
    /// Looking at the model from the front-right and above, fitted to its bounding sphere.
    #[cfg(test)]
    pub fn fitted(mesh: &Mesh) -> Camera { Camera::fitted_for(mesh, 1.0) }
    /// The same, for a panel `aspect` (width / height) wide: the field of view is the vertical one, so a panel narrower than it is tall needs the model further away to fit across.
    #[cfg(test)]
    pub fn fitted_for(mesh: &Mesh, aspect: f32) -> Camera { Camera::fit_to(mesh.center, mesh.radius, aspect) }
    /// The fitted view of a model of this centre and bounding radius.
    pub fn fit_to(center: [f32; 3], radius: f32, aspect: f32) -> Camera {
        let aspect = if aspect.is_finite() && aspect > 0.05 { aspect } else { 1.0 };
        let fit = radius / (FOV / 2.0).sin() * 1.05 / aspect.min(1.0);
        let (yaw, pitch) = (0.6f32, 0.7f32);
        let eye_dir = [pitch.cos() * yaw.sin(), -pitch.cos() * yaw.cos(), pitch.sin()];
        let fwd = mul(eye_dir, -1.0); let right = norm(cross(fwd, [0.0, 0.0, 1.0])); let up = cross(right, fwd);
        Camera { right, up, fwd, target: center, dist: fit, fit, pivot: center, shift: [0.0, 0.0] }
    }
    /// A standard view of the same model at the same distance (the web's toolbar: Top, Bottom, Front, Right, Back, Left; anything else, Iso, is the fitted view).
    /// Z is up and the part's front faces -Y, so Front looks along +Y from the -Y side. The model is centred again.
    pub fn named(&self, name: &str) -> Camera {
        let (fwd, up) = match name {
            "front" => ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]), "back" => ([0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
            "right" => ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]), "left" => ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            "top" => ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0]), "bottom" => ([0.0, 0.0, 1.0], [0.0, -1.0, 0.0]),
            _ => return Camera { target: self.pivot, dist: self.fit, shift: [0.0, 0.0], ..*self },
        };
        let mut c = Camera { right: [1.0, 0.0, 0.0], up, fwd, target: self.pivot, dist: self.fit, fit: self.fit, pivot: self.pivot, shift: [0.0, 0.0] };
        c.reortho(); c.place(); c
    }
    pub fn eye(&self) -> [f32; 3] { sub(self.target, mul(self.fwd, self.dist)) }
    fn reortho(&mut self) { self.fwd = norm(self.fwd); self.right = norm(cross(self.fwd, self.up)); self.up = cross(self.right, self.fwd); }
    /// The target from the pivot and the shift in the view's plane.
    fn place(&mut self) { self.target = add(self.pivot, add(mul(self.right, self.shift[0]), mul(self.up, self.shift[1]))); }
    /// A drag of (dx, dy) pixels (y down): the model follows the pointer, about its centre, in any direction (no pole, no clamp). The web's
    /// `Orbit.spin` exactly: the view turns by -|d|·k about the screen axis u·dx + r·dy, so a drag to the right brings the model's front to the
    /// right (the camera goes round to the left) and a drag down brings its top toward the viewer. Where the model is on the screen stays.
    pub fn orbit(&mut self, dx: f32, dy: f32) {
        if !dx.is_finite() || !dy.is_finite() { return }
        let k = 0.008; // radians per pixel
        let l = (dx * dx + dy * dy).sqrt();
        if !l.is_finite() || l < 1e-6 { return }
        let axis = norm(add(mul(self.up, dx / l), mul(self.right, dy / l)));
        for v in [&mut self.right, &mut self.fwd, &mut self.up] { *v = rotate(*v, axis, -l * k); }
        self.reortho(); self.place();
    }
    /// alt drag: roll about the view axis; a drag to the right turns the model clockwise on screen (the web's `Orbit.roll`).
    pub fn roll(&mut self, dx: f32) { if !dx.is_finite() { return } let (f, a) = (self.fwd, -dx * 0.008); self.right = rotate(self.right, f, a); self.up = rotate(self.up, f, a); self.reortho(); self.place(); }
    /// World units a pixel at the pivot's depth, in a panel `h` pixels high.
    pub fn unit(&self, h: f32) -> f32 { let h = if h.is_finite() { h.max(1.0) } else { 1.0 }; 2.0 * (FOV / 2.0).tan() * self.dist / h }
    /// Move the view: a right/middle or shift drag of (dx, dy) pixels in a panel `h` pixels high; the point under the pointer (at the pivot's depth) follows it.
    pub fn pan(&mut self, dx: f32, dy: f32, h: f32) {
        if !dx.is_finite() || !dy.is_finite() { return }
        let s = self.unit(h);
        self.shift[0] -= dx * s; self.shift[1] += dy * s; self.place();
    }
    /// Zoom by `steps` wheel notches of 1.1 at the pointer (nx, ny in -1..1, y up; aspect = width / height).
    #[cfg(test)]
    pub fn zoom_at(&mut self, steps: f32, nx: f32, ny: f32, aspect: f32) { self.zoom_by(1.1f32.powf(steps), nx, ny, aspect) }
    /// `k` times closer (0.14's `Orbit.zoom`), between 1/60 and 20 times the fitted distance, at the pointer (nx, ny in -1..1, y up; aspect = width / height):
    /// the point under it, at the pivot's depth, stays under it.
    pub fn zoom_by(&mut self, k: f32, nx: f32, ny: f32, aspect: f32) {
        if !k.is_finite() || k <= 0.0 || !self.dist.is_finite() || self.dist <= 0.0 { return }
        let (nx, ny) = (if nx.is_finite() { nx } else { 0.0 }, if ny.is_finite() { ny } else { 0.0 });
        let aspect = if aspect.is_finite() && aspect > 0.0 { aspect } else { 1.0 };
        let t = (FOV / 2.0).tan();
        let d = (self.dist / k).clamp(self.fit / 60.0, self.fit * 20.0);
        let q = d / self.dist;
        let (x, y) = (nx * aspect * t * self.dist, ny * t * self.dist); // the pointer's offset from the view's centre, world units at the pivot's depth
        self.shift[0] += x * (1.0 - q); self.shift[1] += y * (1.0 - q); self.dist = d; self.place();
    }
}

// ---- picking: the part under a click ---------------------------------------------------------------------------
impl Camera {
    /// The ray from the eye through the pointer (nx, ny in -1..1, y up; aspect = width / height), as the pictures are projected: (eye, direction).
    pub fn ray(&self, nx: f32, ny: f32, aspect: f32) -> ([f32; 3], [f32; 3]) {
        let t = (FOV / 2.0).tan();
        (self.eye(), norm(add(self.fwd, add(mul(self.right, nx * aspect * t), mul(self.up, ny * t)))))
    }
}
/// Where a ray meets a triangle (either face), as its distance along the ray; None when it misses or the triangle is behind the eye.
fn ray_tri(eye: [f32; 3], dir: [f32; 3], t: &[f32; 9]) -> Option<f32> {
    let (a, b, c) = ([t[0], t[1], t[2]], [t[3], t[4], t[5]], [t[6], t[7], t[8]]);
    let (e1, e2) = (sub(b, a), sub(c, a));
    let p = cross(dir, e2); let det = dot(e1, p);
    if det.abs() < 1e-12 { return None }
    let inv = 1.0 / det; let s = sub(eye, a);
    let u = dot(s, p) * inv; if !(0.0..=1.0).contains(&u) { return None }
    let q = cross(s, e1);
    let v = dot(dir, q) * inv; if v < 0.0 || u + v > 1.0 { return None }
    let d = dot(e2, q) * inv;
    (d > 1e-6).then_some(d)
}
/// Whether the model names its parts (a board's, whose part frames carry `refs`): only such a model is picked on.
pub fn has_refs(model: &Layers) -> bool { model.parts.iter().any(|p| p.refs.iter().any(|r| !r.is_empty())) }
/// What a click meets first (0.14's solid.js `pick`, by the instance itself): None nothing at all; Some("") the board or a part with no name;
/// Some(reference) the part whose model the ray enters first.
pub fn pick(model: &Layers, eye: [f32; 3], dir: [f32; 3]) -> Option<String> {
    let dl = dot(dir, dir).sqrt();
    if !dl.is_finite() || dl <= 0.0 { return None }
    let dir = mul(dir, 1.0 / dl);
    let mut best: Option<(f32, &str)> = None;
    for (m, g) in model.list() {
        // (a layer behind the eye, past the best hit so far, or clear of the ray is not walked)
        let oc = sub(m.center, eye); let along = dot(oc, dir);
        if along + m.radius < 0.0 { continue }
        if best.is_some_and(|(d, _)| along - m.radius >= d) { continue }
        if dot(oc, oc) - along * along > m.radius * m.radius { continue }
        let per = if g != Some(0) && !m.refs.is_empty() { m.tris.len() / m.refs.len() } else { 0 };
        for (i, t) in m.tris.iter().enumerate() {
            let Some(d) = ray_tri(eye, dir, t) else { continue };
            if best.is_some_and(|(b, _)| b <= d) { continue }
            best = Some((d, if per > 0 { m.refs.get(i / per).map(String::as_str).unwrap_or("") } else { "" }));
        }
    }
    best.map(|(_, r)| r.to_string())
}
/// A reference without a schematic unit's letter ("U1A" is unit A of U1, as the board names it; the hub's plotgen `ref_base`).
fn ref_base(r: &str) -> &str { let t = r.trim_end_matches(|c: char| c.is_ascii_uppercase()); if t.len() < r.len() && t.ends_with(|c: char| c.is_ascii_digit()) { t } else { r } }
/// Whether a probe's reference names this instance's part (a schematic's unit names its whole part).
pub fn same_part(probe: &str, r: &str) -> bool { !probe.is_empty() && !r.is_empty() && (probe == r || ref_base(probe) == r) }
/// The colour a probed part's triangles take: most of the way to the pick colour, its translucency kept.
pub fn lit_color(c: u32) -> u32 {
    let mix = |sh: u32| { let (a, b) = ((c >> sh) & 255, (0xffe066u32 >> sh) & 255); (a * 35 + b * 65) / 100 };
    (c & 0xff00_0000) | mix(16) << 16 | mix(8) << 8 | mix(0)
}
/// The model with the probed part lit: the layers that hold an instance of it made again with that instance's triangles in `lit_color`, the others
/// shared as they are (the GPU keeps their buffers). None when the model has no such part.
pub fn lit_layers(model: &Layers, probe: &str) -> Option<Layers> {
    if !model.parts.iter().any(|p| p.refs.iter().any(|r| same_part(probe, r))) { return None }
    let parts = model.parts.iter().map(|p| {
        if !p.refs.iter().any(|r| same_part(probe, r)) { return p.clone() }
        let mut m = (**p).clone();
        let per = m.tris.len() / m.refs.len().max(1);
        for (k, r) in p.refs.iter().enumerate() {
            if same_part(probe, r) {
                let start = k.saturating_mul(per);
                let end = start.saturating_add(per).min(m.colors.len());
                if let Some(slice) = m.colors.get_mut(start..end) {
                    for c in slice { *c = lit_color(*c); }
                }
            }
        }
        Arc::new(m)
    }).collect();
    Some(Layers { board: model.board.clone(), parts, center: model.center, radius: model.radius })
}


pub fn to_image(bgra: Vec<u8>, w: usize, h: usize) -> Option<Arc<RenderImage>> {
    if w == 0 || h == 0 { return None }
    let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
    let buf = image::RgbaImage::from_raw(w, h, bgra)?; // gpui takes BGRA in this container
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

// ---- the worker: latest request wins -------------------------------------------------------------------------------
/// `Scene`: the model with the parts that have come (`mesh`), after one or more frames: `board` when the board itself is new (its
/// pictures in flight are stale), `reset` when the parts started again, `groups` part frames held, `done` of `of` instances come.
/// `Building`: a large model frame of this key is being decoded now.
enum Msg { Mesh(SolidFrame), Building(String), Scene { key: String, mesh: Option<Arc<Layers>>, board: bool, reset: bool, groups: usize, done: u32, of: u32 }, Image { ticket: u64, key: String, view_rev: u64, image: Arc<RenderImage>, ms: f64, w: usize, h: usize, by: &'static str, draft: bool } }
/// What to render: the source key, the model, the camera, the view revision, the size, the samples a pixel a side, the ticket, whether it is a draft (the model is moving).
type Job = (String, Arc<Layers>, Arc<Vec<f32>>, Camera, u64, usize, usize, usize, u64, bool, raster::Backdrop);
/// What the worker holds of the model on show: the board, the part frames come so far, the progress.
#[derive(Default)] struct Scene { key: String, board: Option<Arc<Mesh>>, parts: Vec<Arc<Mesh>>, done: u32, of: u32 }
impl Scene {
    /// One frame onto the scene: whether the model changed (and whether the board did, and the parts started again), or a message for the page.
    fn take(&mut self, f: SolidFrame, board: &mut bool, reset: &mut bool) -> Result<bool, SolidFrame> {
        match f {
            SolidFrame::Model(key, m) => { self.key = key; self.board = Some(m); self.parts.clear(); self.done = 0; self.of = 0; *board = true; *reset = true; Ok(true) }
            SolidFrame::Parts(key, of) => {
                if key != self.key && self.board.is_some() { return Ok(false) } // another model's parts: not under this board
                self.key = key; self.parts.clear(); self.done = 0; self.of = of; *reset = true; Ok(true)
            }
            SolidFrame::Part(key, m, done) => { if key != self.key { return Ok(false) } self.parts.push(m); self.done = done.min(self.of.max(done)); Ok(true) }
            SolidFrame::Note(key, why, retryable, big) => { if key != self.key { *self = Scene { key: key.clone(), ..Default::default() } } Err(SolidFrame::Note(key, why, retryable, big)) }
            other => Err(other),
        }
    }
}
/// Whether a render in progress goes on: a draft does, or a drag would show nothing at all; a picture at rest gives way to anything newer.
pub fn wanted(draft: bool, my: u64, newest: u64) -> bool { draft || my == newest }
/// Whether a finished picture goes on the screen: it is of this model (`floor` and matching source key) and newer than the one there. Pictures of a drag finish behind the pointer: that is no reason to drop them.
pub fn shows(ticket: u64, shown: u64, floor: u64) -> bool { ticket >= floor && ticket > shown }
/// Whether a finished picture for `image_key` may be painted on a page showing `page_key`.
pub fn shows_for_key(page_key: &str, image_key: &str, ticket: u64, shown: u64, floor: u64) -> bool {
    !page_key.is_empty() && page_key == image_key && shows(ticket, shown, floor)
}
/// Whether the cached image `image_key` belongs to `page_key` and may be kept/drawn under it.
pub fn image_matches_key(page_key: &str, image_key: &str, has_image: bool) -> bool {
    has_image && !page_key.is_empty() && page_key == image_key
}
/// Which backend draws the 3D view: Auto multiplexes between integrated GPU (light models) and dedicated GPU (heavy models) on dual-GPU devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RendererMode { Auto, Dedicated, Integrated, Cpu }
impl RendererMode {
    pub fn parse(s: &str) -> Self {
        match s.trim() {
            "cpu" => Self::Cpu,
            "dedicated" | "gpu" => Self::Dedicated,
            "integrated" => Self::Integrated,
            _ => Self::Auto,
        }
    }
    pub fn as_u8(self) -> u8 { match self { Self::Auto => 0, Self::Dedicated => 1, Self::Integrated => 2, Self::Cpu => 3 } }
    pub fn from_u8(v: u8) -> Self { match v { 1 => Self::Dedicated, 2 => Self::Integrated, 3 => Self::Cpu, _ => Self::Auto } }
    /// Make this setting active for render workers (`BACKPLANE_SOLID_RENDERER` still overrides when set).
    pub fn make_current(self) { RENDERER_MODE.store(self.as_u8(), Ordering::Relaxed); }
    pub fn current() -> Self {
        if let Ok(v) = std::env::var("BACKPLANE_SOLID_RENDERER") {
            let v = v.trim();
            if !v.is_empty() { return Self::parse(v) }
        }
        Self::from_u8(RENDERER_MODE.load(Ordering::Relaxed))
    }
}
static RENDERER_MODE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
pub fn set_renderer_choice(s: &str) { RendererMode::parse(s).make_current(); }

/// What draws: the GPU multiplexer (solid_gpu::mux), or the CPU cores when in CPU mode, no GPU fits, or GPU rendering fails.
/// `cpu`: the layers made one mesh for the CPU's drawing, and the layers it was made of (Weak: no later mesh can take their addresses).
#[derive(Default)] struct Drawer { cpu: Option<(Vec<std::sync::Weak<Mesh>>, Arc<Mesh>)> }
impl Drawer {
    fn draw(&mut self, model: &Layers, fades: &[f32], cam: &Camera, w: usize, h: usize, ss: usize, back: &raster::Backdrop, alive: &(dyn Fn() -> bool + Sync)) -> Option<(Vec<u8>, &'static str)> {
        self.draw_with_mode(RendererMode::current(), model, fades, cam, w, h, ss, back, alive)
    }
    fn draw_with_mode(&mut self, mode: RendererMode, model: &Layers, fades: &[f32], cam: &Camera, w: usize, h: usize, ss: usize, back: &raster::Backdrop, alive: &(dyn Fn() -> bool + Sync)) -> Option<(Vec<u8>, &'static str)> {
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        let _ = mode;
        #[cfg(any(target_os = "linux", target_os = "windows"))] {
            let mut mux = super::solid_gpu::mux().lock().unwrap_or_else(|e| e.into_inner());
            if mode == RendererMode::Cpu {
                mux.forget();
            } else if let Some(res) = mux.render_layers(mode, model.tris(), &model.list(), fades, cam, w, h, back) {
                return Some(res);
            }
        }
        let mesh = self.cpu_mesh(model)?;
        raster::render_faded(&mesh, fades, cam, w, h, ss, back, alive).map(|px| (px, "cpu"))
    }
    /// The layers as one mesh for the CPU's drawing: the one made last when they are its layers, that one with the new layers appended when
    /// they are its layers and more (parts arriving: not every layer copied again a part), else made again.
    fn cpu_mesh(&mut self, model: &Layers) -> Option<Arc<Mesh>> {
        // An ungrouped whole model already draws fully opaque to the fade
        // system. Avoid duplicating its triangles, normals and colors.
        if model.parts.is_empty() && let Some(board) = &model.board && board.groups.is_empty() {
            self.cpu = None;
            return Some(board.clone());
        }
        let list = model.list();
        let same = |of: &[std::sync::Weak<Mesh>], n: usize| of.len() <= list.len() && n == of.len() && of.iter().zip(&list).all(|(w, l)| std::sync::Weak::as_ptr(w) == Arc::as_ptr(l.0));
        let made = self.cpu.as_ref().is_some_and(|(of, _)| same(of, list.len()));
        // parts arriving add layers after the ones drawn: those are appended to the mesh made (not every layer copied again a part)
        let grows = !made && self.cpu.as_ref().is_some_and(|(of, _)| same(of, of.len()));
        if grows {
            if let Some((of, m)) = self.cpu.take() {
                let mut m = Arc::try_unwrap(m).unwrap_or_else(|a| (*a).clone());
                for (l, g) in &list[of.len()..] { append(&mut m, l, g.unwrap_or(0)); }
                self.cpu = Some((list.iter().map(|l| Arc::downgrade(l.0)).collect(), Arc::new(m)));
            }
        } else if !made { self.cpu = model.combined().map(|m| (list.iter().map(|l| Arc::downgrade(l.0)).collect(), Arc::new(m))); }
        Some(self.cpu.as_ref()?.1.clone())
    }
    /// The model's buffer off the GPU (the page is put away).
    fn forget(&mut self) {
        #[cfg(any(target_os = "linux", target_os = "windows"))] { super::solid_gpu::mux().lock().unwrap_or_else(|e| e.into_inner()).forget(); }
    }
}
/// Frames queue (every part frame counts; a burst is applied at once, then one model goes to the page); a render request is the latest only.
/// `forget`: the page was put away: the model's GPU buffer goes (the next picture uploads it again).
#[derive(Default)] struct Pending { frames: Vec<Vec<u8>>, render: Option<Job>, shutdown: bool, forget: bool }
struct Worker { slot: Arc<(Mutex<Pending>, Condvar)>, ticket: Arc<AtomicU64> }
impl Worker {
    fn spawn(tx: async_channel::Sender<Msg>) -> Worker {
        let slot: Arc<(Mutex<Pending>, Condvar)> = Arc::new((Mutex::new(Pending::default()), Condvar::new()));
        let ticket = Arc::new(AtomicU64::new(0));
        let (s2, g2) = (slot.clone(), ticket.clone());
        std::thread::Builder::new().name("solid-render".into()).spawn(move || { let (mut drawer, mut scene, mut cache) = (Drawer::default(), Scene::default(), MeshCache::default()); loop {
            let (frames, render) = { let (m, cv) = &*s2; let mut p = m.lock().unwrap_or_else(|e| e.into_inner());
                while p.frames.is_empty() && p.render.is_none() && !p.shutdown && !p.forget { p = cv.wait(p).unwrap_or_else(|e| e.into_inner()); }
                if p.shutdown { return }
                if std::mem::take(&mut p.forget) && p.render.is_none() { drawer.forget(); }
                (std::mem::take(&mut p.frames), p.render.take()) };
            let (mut changed, mut board, mut reset) = (false, false, false);
            for bytes in &frames {
                if bytes.len() > BUILDING_BYTES { if let Some(k) = peek_key(bytes) { if tx.send_blocking(Msg::Building(k)).is_err() { return } } }
                let Some(f) = parse_with_cache(bytes, Some(&mut cache)) else { continue };
                match scene.take(f, &mut board, &mut reset) { Ok(c) => changed |= c, Err(f) => if tx.send_blocking(Msg::Mesh(f)).is_err() { return } }
            }
            if changed {
                let mesh = Layers::of(scene.board.clone(), scene.parts.clone()).map(Arc::new); // no copy: a new part is one more layer
                if tx.send_blocking(Msg::Scene { key: scene.key.clone(), mesh, board, reset, groups: scene.parts.len(), done: scene.done, of: scene.of }).is_err() { return }
            }
            if let Some((key, mesh, fades, cam, view_rev, w, h, ss, my, draft, back)) = render {
                let t0 = std::time::Instant::now();
                let g = g2.clone();
                if let Some((px, by)) = drawer.draw(&mesh, &fades, &cam, w, h, ss, &back, &move || wanted(draft, my, g.load(Ordering::Relaxed))) {
                    if let Some(image) = to_image(px, w, h) { if tx.send_blocking(Msg::Image { ticket: my, key, view_rev, image, ms: t0.elapsed().as_secs_f64() * 1000.0, w, h, by, draft }).is_err() { return } }
                }
            }
        } }).ok();
        Worker { slot, ticket }
    }
    fn forget(&self) { let (m, cv) = &*self.slot; m.lock().unwrap_or_else(|e| e.into_inner()).forget = true; cv.notify_one(); }
    fn submit_frame(&self, bytes: Vec<u8>) { let (m, cv) = &*self.slot; m.lock().unwrap_or_else(|e| e.into_inner()).frames.push(bytes); cv.notify_one(); }
    /// Ask for an image of `mesh` for source `key` at `view_rev`, replacing any request not yet begun.
    fn submit_render(&self, key: String, mesh: Arc<Layers>, fades: Arc<Vec<f32>>, cam: Camera, view_rev: u64, w: usize, h: usize, ss: usize, draft: bool, back: raster::Backdrop) -> u64 {
        let ticket = self.ticket.fetch_add(1, Ordering::Relaxed) + 1;
        let (m, cv) = &*self.slot; m.lock().unwrap_or_else(|e| e.into_inner()).render = Some((key, mesh, fades, cam, view_rev, w, h, ss, ticket, draft, back)); cv.notify_one(); ticket
    }
}
impl Drop for Worker { fn drop(&mut self) { let (m, cv) = &*self.slot; m.lock().unwrap_or_else(|e| e.into_inner()).shutdown = true; self.ticket.fetch_add(1, Ordering::Relaxed); cv.notify_one(); } }

// ---- the page ---------------------------------------------------------------------------------------------------------
#[derive(Clone, Copy, PartialEq)] enum Drag { Orbit, Pan, Roll, Zoom }
/// What the demo/metrics read: how many images arrived, the last render's time.
#[derive(Clone, Debug, Default)] pub struct Stats { pub images: u64, pub painted: u64, pub last_ms: f64, pub last_size: (usize, usize), pub by: &'static str }

/// A note (no model for this source) keeps the page's model only when it is the same source's: a different key drops it.
/// Whether the panel's shape differs enough from the one the camera was fitted for to fit it again.
pub fn aspect_changed(was: f32, now: f32) -> bool { was <= 0.0 || (now / was - 1.0).abs() > 0.03 }
pub fn note_keeps_model(page_key: &str, note_key: &str) -> bool { page_key == note_key }
/// Whether a picture taken off the screen during window frame `at` is surely no longer read by the GPU when frame `now` is built: the
/// frame that last drew it (`at`) has ended by the end of the next one's draw.
pub fn gone_from_gpu(at: u64, now: u64) -> bool { at + 2 <= now }

/// A model being made: its key, what is happening, since when, about how long it took the last time (ms, 0 unknown).
#[derive(Clone, Debug, PartialEq)] pub struct Stage { pub key: String, pub text: String, pub since: std::time::Instant, pub about: u64, pub retrying: bool }
/// The stage as the page shows it: the hub's words, the seconds so far (from 1 s) and the hub's estimate (the last time's, or one from the
/// file's size), when long enough to say.
pub fn stage_line(text: &str, secs: u64, about_ms: u64) -> String {
    crate::screens::panestate::loading_line(text, secs, about_ms)
}
/// What the page asks of the window: the model of this source made again (its Retry, after the hub could not make it).
/// `Refine`: the person zoomed in on a STEP: its solids near `at` (the model's millimetres) within `r`, meshed finer (kicad.refine).
/// `LoadBig`: the person asked for a model the hub refused for its size, read past the limit (kicad.big).
pub enum SolidEvent { Retry, Refine(String, [f32; 3], f32), LoadBig(String), /** a click on a board's model: the reference of the part under it, "" the board or nothing */ Pick(String) }
impl EventEmitter<SolidEvent> for SolidPage {}
/// Whether a source's model can be refined: a STEP's (the Mech tab's parts; a board's model is made at its finest already).
pub fn refinable(key: &str) -> bool {
    let path = key.splitn(3, '|').nth(2).unwrap_or("").to_ascii_lowercase();
    is_solid_key(key) && (path.ends_with(".step") || path.ends_with(".stp"))
}
/// How zoomed in a view must be for its part to be meshed finer: the half of the view it sees under this share of the model's size.
pub const REFINE_AT: f32 = 0.35;
/// What a view at rest asks to be refined: the point it looks at and the half-size of what it sees (with room around it), when it sees
/// less than REFINE_AT of the model (`radius`: the model's); None when the model as meshed is fine enough at that size.
pub fn refine_focus(cam: &Camera, radius: f32, aspect: f32) -> Option<([f32; 3], f32)> {
    let half = (FOV / 2.0).tan() * cam.dist * aspect.max(1.0);
    (half < radius * REFINE_AT).then(|| (cam.target, half * 1.5))
}
/// Whether the sphere `b` lies within the sphere `a` and is not much smaller (a view inside the one refined asks nothing until it is
/// much closer: what is refined is meshed by its own size).
pub fn covers(a: ([f32; 3], f32), b: ([f32; 3], f32)) -> bool { b.1 * 4.0 > a.1 && dot(sub(a.0, b.0), sub(a.0, b.0)).sqrt() + b.1 <= a.1 }
/// Target render pixel size `(w, h)` for a panel of logical size `(pw, ph)` at scale `sf`.
/// Returns `None` when the panel has not been laid out yet (`pw <= 0.0 || ph <= 0.0`).
pub fn target_px(pw: f32, ph: f32, sf: f32, draft: bool, draft_scale: f32) -> Option<(usize, usize)> {
    if !pw.is_finite() || !ph.is_finite() || pw <= 0.0 || ph <= 0.0 { return None; }
    let sf = if sf.is_finite() && sf > 0.0 { sf } else { 1.0 };
    let (mut wf, mut hf) = ((pw as f64 * sf as f64).max(64.0), (ph as f64 * sf as f64).max(48.0));
    let area = wf * hf;
    if area > MAX_PIXELS as f64 { let k = (MAX_PIXELS as f64 / area).sqrt(); wf *= k; hf *= k; }
    let (mut w, mut h) = ((wf as usize).max(1), (hf as usize).max(1));
    let ds = if draft_scale.is_finite() { draft_scale.clamp(0.125, 1.0) } else { 1.0 };
    let most = (DRAFT_PIXELS as f32 * ds) as usize;
    if draft && w.saturating_mul(h) > most { let k = (most as f64 / w.saturating_mul(h).max(1) as f64).sqrt(); w = ((w as f64 * k) as usize).max(32); h = ((h as f64 * k) as usize).max(24); }
    Some((w, h))
}
/// A cached image kept alongside a `Kept` model, tagged with the exact size, view revision, backdrop and probe that produced it.
struct KeptImage { image: Arc<RenderImage>, size: (usize, usize), view_rev: u64, back: raster::Backdrop, probe: String }
/// The model the page showed before the one on show (one: up to 60 MB of a big board's triangles), with its camera: going back to it
/// (3D after a Mech part, a thread back) shows it at once while the hub sends it again. `groups`: its part frames.
/// `image`: its last picture, as CPU bytes (out of the atlas; painted again only when size, view revision, backdrop and probe still match).
struct Kept { key: String, mesh: Arc<Layers>, cam: Camera, view_rev: u64, touched: bool, fit_aspect: f32, parts: (u32, u32), groups: usize, image: Option<KeptImage> }
struct SceneResult { clear_building_stage: bool, clear_stage: bool, clear_failed: bool, clear_note: bool, should_render: bool, notify: bool }
/// Pure scene/camera/image/cache state machine for `SolidPage` (exercised directly by unit tests).
struct SolidCore {
    probe: String,
    lit: Option<(Arc<Layers>, String, Option<Arc<Layers>>)>,
    mesh: Option<Arc<Layers>>,
    key: String,
    cam: Option<Camera>,
    touched: bool,
    fit_aspect: f32,
    fitted: ([f32; 3], f32),
    refined: Option<([f32; 3], f32)>,
    view_rev: u64,
    image: Option<Arc<RenderImage>>,
    image_key: String,
    image_size: (usize, usize),
    image_view_rev: u64,
    image_gen: u64,
    retired: Vec<(Arc<RenderImage>, u64)>,
    frames: u64,
    born: Vec<std::time::Instant>,
    parts: (u32, u32),
    prev: Option<Kept>,
    restored: Option<usize>,
    back: raster::Backdrop,
    renderer: RendererMode,
    asked: (usize, usize),
    asked_draft: bool,
    latest: u64,
    on_screen: u64,
    floor: u64,
}
/// Whether a model on show is a STEP's rough first picture.
fn is_rough(m: &Option<Arc<Layers>>) -> bool { m.as_ref().and_then(|m| m.board.as_ref()).is_some_and(|b| b.rough) }
impl SolidCore {
    fn new() -> Self {
        SolidCore {
            probe: String::new(), lit: None, mesh: None, key: String::new(), cam: None, touched: false, fit_aspect: 0.0,
            fitted: ([0.0; 3], 0.0), refined: None, view_rev: 0, image: None, image_key: String::new(),
            image_size: (0, 0), image_view_rev: 0, image_gen: 0, retired: Vec::new(), frames: 0, born: Vec::new(),
            parts: (0, 0), prev: None, restored: None, back: raster::Backdrop::DARK, renderer: RendererMode::current(), asked: (0, 0), asked_draft: false, latest: 0, on_screen: 0, floor: 0,
        }
    }
    /// Retire the current image and clear all image metadata so a new source never paints or caches the previous model's pixels.
    fn clear_image(&mut self) {
        if let Some(i) = self.image.take() { self.retired.push((i, self.frames)); }
        self.image_key.clear();
        self.image_size = (0, 0);
        self.image_view_rev = 0;
    }
    /// Advance the view revision on a camera/backdrop/probe/mesh change without clearing the current image (keeps same-key moves flash-free).
    fn bump_view(&mut self) { self.view_rev = self.view_rev.wrapping_add(1); }
    fn drawn(&mut self) -> Option<Arc<Layers>> {
        let mesh = self.mesh.clone()?;
        if self.probe.is_empty() { self.lit = None; return Some(mesh) }
        if !self.lit.as_ref().is_some_and(|l| Arc::ptr_eq(&l.0, &mesh) && l.1 == self.probe) { self.lit = Some((mesh.clone(), self.probe.clone(), lit_layers(&mesh, &self.probe).map(Arc::new))); }
        Some(self.lit.as_ref().and_then(|l| l.2.clone()).unwrap_or(mesh))
    }
    /// The model on show becomes the one kept (Kept). Only caches `image` when it was rendered for `self.key` and the current `view_rev`.
    fn keep_current(&mut self) {
        if let (Some(mesh), Some(cam)) = (self.mesh.clone(), self.cam) {
            let image = (image_matches_key(&self.key, &self.image_key, self.image.is_some()) && self.image_view_rev == self.view_rev)
                .then(|| self.image.clone().map(|image| KeptImage { image, size: self.image_size, view_rev: self.image_view_rev, back: self.back, probe: self.probe.clone() }))
                .flatten();
            self.prev = Some(Kept { key: self.key.clone(), mesh, cam, view_rev: self.view_rev, touched: self.touched, fit_aspect: self.fit_aspect, parts: self.parts, groups: self.born.len(), image });
        }
    }
    /// Save the outgoing source into `prev` and clear all active mesh/camera/image state so nothing of the old source can be rendered under the new key.
    fn switch_source_reset(&mut self) {
        self.keep_current();
        self.clear_image();
        self.mesh = None;
        self.cam = None;
        self.lit = None;
        self.restored = None;
        self.asked = (0, 0);
        self.floor = self.latest + 1;
        self.refined = None;
    }
    fn mirror_layers(&mut self, source: &Self, panel_wh: (f32, f32)) -> bool {
        let changed = match (&self.mesh, &source.mesh) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        };
        if changed || self.key != source.key {
            let board = match (&self.mesh, &source.mesh) {
                (Some(a), Some(b)) => match (&a.board, &b.board) {
                    (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
                    (None, None) => false,
                    _ => true,
                },
                _ => true,
            };
            self.apply_scene(source.key.clone(), source.mesh.clone(), board, false,
                source.born.len(), source.parts.0, source.parts.1, panel_wh);
            self.born.clone_from(&source.born);
        }
        changed
    }

    fn apply_scene(&mut self, key: String, mesh: Option<Arc<Layers>>, board: bool, reset: bool, groups: usize, done: u32, of: u32, panel_wh: (f32, f32)) -> SceneResult {
        if key != self.key { self.switch_source_reset(); }
        // A replay of the same whole model can keep its settled pixels.
        // Layered models may still be fading. Resizes are handled in render().
        if board && key == self.key && self.restored.is_none()
            && self.image_view_rev == self.view_rev && self.latest == self.on_screen
            && !self.asked_draft && self.image_size == self.asked
            && image_matches_key(&key, &self.image_key, self.image.is_some())
            && let (Some(old), Some(new)) = (&self.mesh, &mesh)
            && old.parts.is_empty() && new.parts.is_empty()
            && let (Some(a), Some(b)) = (&old.board, &new.board)
            && Arc::ptr_eq(a, b)
        {
            self.parts = (done, of);
            return SceneResult { clear_building_stage: true, clear_stage: true, clear_failed: true, clear_note: true, should_render: false, notify: true };
        }
        // a model brought back stays until the hub's stream of it has caught up (no parts going and fading in again)
        if key == self.key && let Some(g) = self.restored {
            if groups < g && !(of > 0 && done >= of) && mesh.is_some() {
                return SceneResult { clear_building_stage: true, clear_stage: false, clear_failed: false, clear_note: false, should_render: false, notify: false };
            }
            self.restored = None;
            let shown = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(1)).unwrap_or_else(std::time::Instant::now);
            self.born = vec![shown; groups];
            self.parts = (done, of);
            let should_render = if let Some(m) = mesh {
                self.floor = self.latest + 1;
                self.mesh = Some(m);
                self.bump_view();
                true
            } else {
                false
            };
            return SceneResult { clear_building_stage: true, clear_stage: false, clear_failed: false, clear_note: false, should_render, notify: true };
        }
        let fresh = key != self.key || self.cam.is_none();
        self.key = key;
        if reset { self.born.clear(); }
        let now = std::time::Instant::now();
        self.born.truncate(groups);
        while self.born.len() < groups { self.born.push(now); } // a part fades in from when it shows
        self.parts = (done, of);
        let Some(mesh) = mesh else {
            return SceneResult { clear_building_stage: true, clear_stage: board, clear_failed: true, clear_note: false, should_render: false, notify: true };
        };
        if board || fresh { self.floor = self.latest + 1; } // pictures of the old board are stale; ones without the newest part are not
        if fresh {
            let (pw, ph) = panel_wh;
            self.fit_aspect = pw / ph.max(1.0);
            self.touched = false;
            self.cam = Some(Camera::fit_to(mesh.center, mesh.radius, self.fit_aspect));
            self.fitted = (mesh.center, mesh.radius);
        }
        // a model coming in parts with nothing under them (a STEP streaming) grows: the camera follows it until the person moves it
        // (the same model with more detail is no other size: the camera stays as it is)
        else if !self.touched && !is_rough(&self.mesh) && refit(self.fitted, (mesh.center, mesh.radius)) {
            self.cam = Some(Camera::fit_to(mesh.center, mesh.radius, self.fit_aspect.max(0.05)));
            self.fitted = (mesh.center, mesh.radius);
        }
        self.mesh = Some(mesh);
        self.bump_view();
        SceneResult { clear_building_stage: true, clear_stage: board, clear_failed: true, clear_note: true, should_render: true, notify: true }
    }
    fn apply_note(&mut self, key: String) {
        if !note_keeps_model(&self.key, &key) {
            // another source's model could not be made: the old source's model must not show under this key
            self.keep_current();
            self.restored = None;
            self.mesh = None;
            self.cam = None;
            self.lit = None;
            self.clear_image();
            self.floor = self.latest + 1; // a render of the old model still in flight is stale
            self.born.clear();
            self.parts = (0, 0);
        }
        self.key = key;
    }
    fn apply_image(&mut self, ticket: u64, key: String, view_rev: u64, image: Arc<RenderImage>, w: usize, h: usize) -> bool {
        if !shows_for_key(&self.key, &key, ticket, self.on_screen, self.floor) { return false; } // stale key or ticket: never paint another model's picture
        self.on_screen = ticket;
        self.image_key = key;
        self.image_size = (w, h);
        self.image_view_rev = view_rev;
        self.image_gen = self.image_gen.wrapping_add(1);
        if let Some(old) = self.image.replace(image) { self.retired.push((old, self.frames)); }
        true
    }
    /// Restore `prev` when it matches `key`. Restores its cached pixels immediately only when viewport size, view revision, backdrop and probe still match.
    fn restore_kept(&mut self, key: &str, panel_wh_sf: (f32, f32, f32), draft_scale: f32) -> bool {
        if key.is_empty() || key == self.key || self.prev.as_ref().map_or(true, |p| p.key != key) { return false; }
        let Some(k) = self.prev.take() else { return false; };
        self.keep_current();
        self.clear_image();
        let want_px = target_px(panel_wh_sf.0, panel_wh_sf.1, panel_wh_sf.2, false, draft_scale);
        if let Some(ki) = k.image
            && ki.view_rev == k.view_rev
            && want_px == Some(ki.size)
            && ki.back == self.back
            && ki.probe == self.probe
        {
            self.retired.retain(|(r, _)| !Arc::ptr_eq(r, &ki.image));
            self.image = Some(ki.image);
            self.image_key = k.key.clone();
            self.image_size = ki.size;
            self.image_view_rev = ki.view_rev;
            self.image_gen = self.image_gen.wrapping_add(1);
            self.on_screen = self.latest;
        }
        self.fitted = (k.mesh.center, k.mesh.radius);
        self.key = k.key;
        self.mesh = Some(k.mesh);
        self.cam = Some(k.cam);
        self.view_rev = k.view_rev;
        self.lit = None;
        self.touched = k.touched;
        self.fit_aspect = k.fit_aspect;
        self.parts = k.parts;
        let shown = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(1)).unwrap_or_else(std::time::Instant::now);
        self.born = vec![shown; k.groups];
        self.restored = Some(k.groups);
        self.floor = self.latest + 1;
        self.asked = (0, 0);
        true
    }
    fn prepare_render(&mut self, panel_wh_sf: (f32, f32, f32), draft: bool, draft_scale: f32) -> Option<(String, Arc<Layers>, Camera, u64, usize, usize)> {
        let (mesh, cam) = (self.drawn()?, self.cam?);
        let (w, h) = target_px(panel_wh_sf.0, panel_wh_sf.1, panel_wh_sf.2, draft, draft_scale)?;
        self.asked = (w, h);
        self.asked_draft = draft;
        Some((self.key.clone(), mesh, cam, self.view_rev, w, h))
    }
}
pub struct SolidPage {
    source_rev: u64,
    seen_source: Option<u64>,
    source_subscription: Option<Subscription>,
    /// the button now held down, whose release ends the drag (the table decides what it does)
    press_btn: Option<MouseButton>,
    /** where the left button went down, until the pointer leaves it by 4 px (a click picks the part under it) */ press: Option<Point<Pixels>>,
    /** the page names the probed part beside its tools (a Split names it in its own bar: off there) */ pub names_probe: bool,
    core: SolidCore,
    drag: Option<(Drag, Point<Pixels>)>,
    /** whether the last picture asked for was mid-fade */
    fading: bool,
    /** the page's keys (0.14's: f/Home fit, 0-6 views, arrows turn, shift+arrows move, +/- zoom), taken when the model is pressed; the wheel's burst, to settle after it */ focus: FocusHandle, wheel: u64,
    /** what the hub said it is doing for a model (Stage), shown with its time running; whether a second's tick is running for it */ stage: Option<Stage>, ticking: bool,
    /** the share of DRAFT_PIXELS a picture in motion gets, from how long the last ones took (draft_scale) */ draft_scale: f32,
    /** the hub could not make this source's model (its Note): the page offers Retry when retryable */ failed: bool, retryable: Option<bool>, /** refused for its size: the page offers "Load it anyway" */ big: bool, /** last Retry press time (1 s client cooldown) */ last_retry: Option<std::time::Instant>,
    pub note: String, /** the canvas supplies its own controls in Split */ pub inline_controls: bool, worker: Worker, size: Arc<Mutex<[f32; 5]>> /* panel width, height, scale factor, origin x, y (logical px) */,
    /** runs in normal clients too (one relaxed atomic per qualifying paint); measures the GPUI paint callback with non-zero bounds, not GPU presentation */
    painted: Arc<AtomicU64>, painted_gen: Arc<AtomicU64>, pub stats: Stats,
}
impl SolidPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (tx, rx) = async_channel::bounded::<Msg>(4);
        cx.spawn(async move |weak, cx| {
            while let Ok(msg) = rx.recv().await {
                if weak.update(cx, |this, cx| this.apply(msg, cx)).is_err() { break }
            }
        }).detach();
        SolidPage { source_rev: 0, seen_source: None, source_subscription: None, press_btn: None, press: None, names_probe: true, core: SolidCore::new(), drag: None, fading: false, focus: cx.focus_handle(), wheel: 0, stage: None, ticking: false, draft_scale: 1.0, failed: false, retryable: None, big: false, last_retry: None, note: "No 3D model yet".into(), /* i18n-ok: the note is drawn through note_words */ inline_controls: true, worker: Worker::spawn(tx),
            size: Arc::new(Mutex::new([0.0, 0.0, 1.0, 0.0, 0.0])), painted: Arc::new(AtomicU64::new(0)), painted_gen: Arc::new(AtomicU64::new(0)), stats: Stats::default() }
    }
    /// The background to draw on (the setting resolved by the window): a change draws the picture again at once, the camera untouched.
    /// Each tile renders the source worker's decoded layers at its own size and camera.
    pub fn for_source(source: &Entity<Self>, cx: &mut Context<Self>) -> Self {
        let mut page = Self::new(cx);
        page.source_subscription = Some(cx.observe(source, |tile, source, cx| tile.copy_source(&source, cx)));
        page.copy_source(source, cx);
        page
    }

    fn copy_source(&mut self, source: &Entity<Self>, cx: &mut Context<Self>) {
        let src = source.read(cx);
        if self.seen_source == Some(src.source_rev) { return; }
        self.seen_source = Some(src.source_rev);
        let [w, h, ..] = *self.size.lock().unwrap_or_else(|e| e.into_inner());
        let changed = self.core.mirror_layers(&src.core, (w, h));
        self.failed = src.failed;
        self.retryable = src.retryable;
        self.big = src.big;
        self.note.clone_from(&src.note);
        let stage = src.stage.clone();
        if self.stage != stage { self.set_stage(stage, cx); }
        if changed { self.ask_render(self.drag.is_some()); }
        cx.notify();
    }

    pub fn set_backdrop(&mut self, back: raster::Backdrop) { if self.core.back != back { self.core.back = back; self.core.bump_view(); self.ask_render(false); } }
    /// The 3D renderer choice (device setting): a change redraws at once using the selected backend.
    pub fn set_renderer(&mut self, mode: RendererMode) { if self.core.renderer != mode { self.core.renderer = mode; self.core.bump_view(); self.ask_render(false); } }
    /// The part the hub's probe names ("" none): drawn lit on a board's model, the picture made again when it changes.
    pub fn set_probe(&mut self, r: &str) { if self.core.probe != r { self.core.probe = r.to_string(); self.core.bump_view(); self.ask_render(false); } }
    /// A click on a board's model (a press let go where it went down): the part under it is lit and told to the window (`SolidEvent::Pick`), which
    /// makes it the board's probe; the board itself or the background clears it. A model that names no parts (a STEP, a GLB) is not picked on.
    /// A button went down: the table says what its drag does and whether its click selects.
    fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        let Some(b) = crate::mousecfg::button(e.button) else { return };
        let (scheme, m) = (crate::mousecfg::solid(), crate::mousecfg::mods(&e.modifiers));
        // a double click of the selecting button fits, as 0.14's did
        if e.click_count >= 2 && scheme.selects(b, crate::mouse::Mods::NONE) { self.drag = None; self.press = None; self.set_view("fit"); cx.notify(); return }
        self.press = scheme.selects(b, m).then_some(e.position);
        self.drag = match scheme.drag(b, m) { crate::mouse::Action::Rotate => Some(Drag::Orbit), crate::mouse::Action::Pan => Some(Drag::Pan), crate::mouse::Action::Roll => Some(Drag::Roll), crate::mouse::Action::Zoom => Some(Drag::Zoom), _ => None }.map(|d| (d, e.position));
        self.press_btn = Some(e.button);
    }
    /// A button came up: its drag ends, and a click of the selecting button that did not move picks.
    fn mouse_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        if self.press_btn != Some(e.button) { return }
        self.press_btn = None;
        let click = self.press.take(); if self.drag.take().is_some() { self.settled(cx); cx.notify(); } if let Some(at) = click { self.click_at(at, cx); }
    }
    fn click_at(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (Some(model), Some(cam)) = (self.core.mesh.clone(), self.core.cam) else { return };
        if !has_refs(&model) { return }
        let [pw, ph, _, ox, oy] = *self.size.lock().unwrap_or_else(|e| e.into_inner());
        if pw <= 0.0 || ph <= 0.0 { return }
        let (eye, dir) = cam.ray((f32::from(at.x) - ox) / pw * 2.0 - 1.0, 1.0 - (f32::from(at.y) - oy) / ph * 2.0, pw / ph);
        let r = pick(&model, eye, dir).unwrap_or_default();
        eprintln!("GPUI_LOG {}", serde_json::json!({"event": "solid_pick", "ref": r}));
        self.set_probe(&r); cx.emit(SolidEvent::Pick(r)); cx.notify();
    }
    /// The key of the model the page holds now (set when a decoded frame is applied, not when one is queued): "" before any.
    pub fn key(&self) -> &str { &self.core.key }
    /// The source key the currently painted image was rendered for ("" when no image is held for the current model).
    pub fn image_key(&self) -> &str { &self.core.image_key }
    /// Number of distinct rendered images that have reached the GPUI paint callback with non-zero bounds
    /// (runs in normal clients too as one relaxed atomic per qualifying paint; measures the paint callback, not GPU presentation).
    pub fn painted_at_canvas_size(&self) -> bool {
        let [w, h, scale, _, _] = *self.size.lock().unwrap_or_else(|e| e.into_inner());
        target_px(w, h, scale, false, self.draft_scale) == Some(self.stats.last_size)
            && self.painted_gen.load(Ordering::Relaxed) == self.core.image_gen
            && self.painted_count() > 0
    }
    pub fn painted_count(&self) -> u64 { self.painted.load(Ordering::Relaxed) }
    /// The source the page is showing: the one being made when the hub is making another than the model held (the page then shows its
    /// progress), else `key`. The viewer shows the page when this is the source it asks for.
    pub fn shown_key(&self) -> &str { match &self.stage { Some(s) if s.key != self.core.key => &s.key, _ => &self.core.key } }
    /// The stage line for the page, "" when nothing is being made.
    pub fn stage_text(&self) -> String { self.stage.as_ref().map_or(String::new(), |s| stage_line(&s.text, s.since.elapsed().as_secs(), s.about)) }
    fn set_stage(&mut self, st: Option<Stage>, cx: &mut Context<Self>) {
        self.stage = st;
        if self.stage.is_some() && !self.ticking { // the time runs on the screen: one repaint a second while something is being made; a Retry stage expires after 15 s
            self.ticking = true;
            cx.spawn(async move |weak, cx| loop {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                let go = weak.update(cx, |this, cx| {
                    let Some(s) = &this.stage else { this.ticking = false; return false };
                    if s.retrying && crate::screens::panestate::retry_expired(s.since, std::time::Instant::now()) {
                        this.stage = None; this.ticking = false; cx.notify(); return false
                    }
                    cx.notify(); true
                }).unwrap_or(false);
                if !go { break }
            }).detach();
        }
        cx.notify();
    }
    /// A plot-lane binary frame (keys 2|, 3|, 4| are solids).
    /// None: taken (a solid frame, decoded on the worker; the bytes are moved, not copied). Some(bytes): not a solid frame, handed back unread.
    pub fn accept(&mut self, bytes: Vec<u8>) -> Option<Vec<u8>> {
        if peek_key_str(&bytes).is_some_and(is_solid_key) { self.worker.submit_frame(bytes); None } else { Some(bytes) }
    }
    fn apply(&mut self, msg: Msg, cx: &mut Context<Self>) {
        if !matches!(&msg, Msg::Image { .. }) { self.source_rev = self.source_rev.wrapping_add(1); }
        match msg {
            Msg::Scene { key, mesh, board, reset, groups, done, of } => {
                let [pw, ph, _, _, _] = *self.size.lock().unwrap_or_else(|e| e.into_inner());
                let was_rough = key == self.core.key && is_rough(&self.core.mesh);
                let res = self.core.apply_scene(key, mesh, board, reset, groups, done, of, (pw, ph));
                let mut stage_cleared = false;
                if res.clear_building_stage && self.stage.as_ref().is_some_and(|s| s.key == self.core.key && (res.clear_stage || s.text == BUILDING)) {
                    self.stage = None;
                    stage_cleared = true;
                }
                if res.clear_failed { self.failed = false; self.retryable = None; self.big = false; }
                if res.clear_note { self.note.clear(); }
                if res.should_render { self.ask_render(self.drag.is_some()); }
                if res.notify || stage_cleared { cx.notify(); }
                // a view zoomed in on the rough picture asks for its finer part now that the model is there
                if was_rough && !is_rough(&self.core.mesh) && self.core.touched && self.drag.is_none() { self.settled(cx); }
            }
            Msg::Mesh(SolidFrame::Model(..) | SolidFrame::Parts(..) | SolidFrame::Part(..)) => {} // the worker makes these a Scene
            Msg::Mesh(SolidFrame::Note(key, why, retryable, big)) => { // why there is no model; the same source's previous model stays shown
                self.core.apply_note(key);
                self.stage = None;
                self.failed = !why.is_empty() && !crate::screens::panestate::is_empty_none(&why);
                self.retryable = retryable;
                self.big = self.failed && big;
                self.note = if self.core.mesh.is_some() { format!("{why}{}", if is_rough(&self.core.mesh) { ROUGH_SHOWN } else { PREVIOUS_SHOWN }) } else { why }; cx.notify();
            }
            Msg::Mesh(SolidFrame::Bad(e)) => { self.failed = true; self.retryable = Some(true); self.big = false; self.note = e; self.set_stage(None, cx); }
            Msg::Mesh(SolidFrame::Stage(key, text, ms, about)) => {
                if key == self.core.key && !text.is_empty() { self.failed = false; }
                if text.is_empty() && self.stage.as_ref().is_some_and(|s| s.key != key) { return } // another source's end: not this one's stage
                let st = (!text.is_empty()).then(|| Stage { key, text, since: std::time::Instant::now().checked_sub(std::time::Duration::from_millis(ms)).unwrap_or_else(std::time::Instant::now), about, retrying: false });
                if st.is_none() && self.stage.as_ref().is_some_and(|s| s.text == BUILDING) { return } // the model is still being decoded here
                self.set_stage(st, cx);
            }
            Msg::Building(key) => self.set_stage(Some(Stage { key, text: BUILDING.into(), since: std::time::Instant::now(), about: 0, retrying: false }), cx),
            Msg::Image { ticket, key, view_rev, image, ms, w, h, by, draft } => {
                if draft { self.draft_scale = draft_scale(self.draft_scale, ms); }
                if !self.core.apply_image(ticket, key, view_rev, image, w, h) { return }
                self.stats = Stats { images: self.stats.images + 1, painted: self.painted_count(), last_ms: ms, last_size: (w, h), by }; cx.notify();
                // a fade is drawn picture after picture while it runs (no timer: the next is asked when this one is in), then once more at rest
                if ticket == self.core.latest && self.drag.is_none() && self.fading { let still = self.fades().1; self.ask_render(still); }
            }
        }
    }
    /// The viewer asks for `key`: when it is the model kept, it comes back at once, with its camera (the hub sends it again meanwhile).
    pub fn want(&mut self, key: &str, cx: &mut Context<Self>) {
        let [pw, ph, sf, _, _] = *self.size.lock().unwrap_or_else(|e| e.into_inner());
        if !self.core.restore_kept(key, (pw, ph, sf), self.draft_scale) { return }
        if self.stage.as_ref().is_some_and(|s| s.key == self.core.key) { self.stage = None; }
        self.note.clear(); self.failed = false; self.ask_render(false); cx.notify();
        eprintln!("GPUI_METRIC {{\"event\":\"solid_restored\",\"triangles\":{}}}", self.core.mesh.as_ref().map_or(0, |m| m.tris()));
    }
    /// Each part group's fade now (index 0 the board), and whether any is still fading.
    fn fades(&self) -> (Vec<f32>, bool) {
        let mut v = Vec::with_capacity(self.core.born.len() + 1); v.push(1.0); let mut any = false;
        for b in &self.core.born { let f = fade_at(b.elapsed().as_secs_f32() * 1000.0); any |= f < 1.0; v.push(f); }
        (v, any)
    }
    /// The parts' progress for the page ("" when none is awaited).
    pub fn parts_progress(&self) -> String { progress(self.core.parts.0, self.core.parts.1) }
    /// Request an image at the panel's device-pixel size (half size for a draft), within MAX_PIXELS.
    fn ask_render(&mut self, draft: bool) {
        let (fades, fading) = self.fades(); self.fading = fading;
        let [pw, ph, sf, _, _] = *self.size.lock().unwrap_or_else(|e| e.into_inner());
        let Some((key, mesh, cam, view_rev, w, h)) = self.core.prepare_render((pw, ph, sf), draft, self.draft_scale) else { return };
        self.core.latest = self.worker.submit_render(key, mesh, Arc::new(fades), cam, view_rev, w, h, samples(w, h, draft), draft, self.core.back);
    }
    /// The toolbar's Fit (the first fitted view again, camera untouched) and its standard views.
    pub fn set_view(&mut self, name: &str) {
        let Some(m) = self.core.mesh.clone() else { return };
        let fitted = Camera::fit_to(m.center, m.radius, self.core.fit_aspect.max(0.05));
        if name == "fit" { self.core.cam = Some(fitted); self.core.touched = false; self.core.fitted = (m.center, m.radius); }
        else { self.core.cam = Some(fitted.named(name)); self.core.touched = true; }
        self.core.bump_view();
        self.ask_render(false);
    }
    /// A move of the camera by a key or the wheel: a draft now, the full picture once nothing has moved it for 150 ms.
    fn moved(&mut self, cx: &mut Context<Self>) {
        self.core.touched = true; self.core.bump_view(); self.ask_render(true); self.wheel += 1; let n = self.wheel;
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
            let _ = weak.update(cx, |this, cx| if this.wheel == n && this.drag.is_none() { this.settled(cx) });
        }).detach();
    }
    /// The view came to rest: the full picture, and, zoomed in on a STEP part, its solids there asked to be meshed finer (once a region:
    /// the finer model replaces this one when the hub has it, the camera where the person left it).
    fn settled(&mut self, cx: &mut Context<Self>) {
        self.ask_render(false);
        let (Some(m), Some(c)) = (&self.core.mesh, self.core.cam) else { return };
        if !refinable(&self.core.key) || is_rough(&self.core.mesh) { return }
        let Some(f) = refine_focus(&c, m.radius, self.core.fit_aspect.max(0.05)) else { return };
        if self.core.refined.is_some_and(|r| covers(r, f)) { return }
        self.core.refined = Some(f); cx.emit(SolidEvent::Refine(self.core.key.clone(), f.0, f.1));
    }
    /// The page's keys, as 0.14's 3D view had them; whether the key was one of them.
    fn on_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let m = &e.keystroke.modifiers;
        if m.control || m.alt || m.platform || m.function { return false }
        let k = e.keystroke.key.as_str();
        let view = match k { "f" | "home" => Some("fit"), "0" => Some("iso"), "1" => Some("top"), "2" => Some("bottom"), "3" => Some("front"), "4" => Some("right"), "5" => Some("back"), "6" => Some("left"), _ => None };
        if let Some(v) = view { self.set_view(v); cx.notify(); return true }
        let Some(c) = &mut self.core.cam else { return false };
        let h = self.size.lock().unwrap_or_else(|e| e.into_inner())[1];
        match k {
            "left" | "right" | "up" | "down" => {
                let (dx, dy) = match k { "left" => (-16.0, 0.0), "right" => (16.0, 0.0), "up" => (0.0, -16.0), _ => (0.0, 16.0) };
                if m.shift { c.pan(dx, dy, h) } else { c.orbit(dx, dy) }
            }
            "+" | "=" | "plus" => c.zoom_by(1.15, 0.0, 0.0, 1.0),
            "-" | "_" | "minus" => c.zoom_by(1.0 / 1.15, 0.0, 0.0, 1.0),
            _ => return false,
        }
        self.moved(cx); true
    }
    /// Called after the window successfully enqueues the presenter's `"retry"` action: never clears the error on enqueue; puts the pane into "Trying again…" (bounded at 15 s) until the next frame decides.
    pub fn retry_sent(&mut self, cx: &mut Context<Self>) {
        let now = std::time::Instant::now();
        self.last_retry = Some(now);
        /* i18n-ok: stage_line draws through trs */ self.set_stage(Some(Stage { key: self.core.key.clone(), text: "Trying again…".into(), since: now, about: 0, retrying: true }), cx);
    }
    /// Retry: routed through the window's presenter `"retry"` action (preserving Split and far `on`); disabled during the 1 s cooldown.
    fn retry_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = crate::screens::panestate::retry_ready(self.last_retry, std::time::Instant::now());
        let base = div().id("solid-retry").px_2().py_1().text_size(crate::scale::tpx(12.)).border_1().border_color(rgb(0x3a4456)).child(trs("Retry"))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if !ready {
            return base.text_color(rgb(0x6b7280)).bg(rgba(0x161c26dd));
        }
        base.text_color(rgb(0xc8ced9)).bg(rgba(0x1d2430dd)).cursor_pointer().hover(|d| d.bg(rgba(0x2a3548ee)))
            .on_click(cx.listener(|this, _, _, cx| {
                if !crate::screens::panestate::retry_ready(this.last_retry, std::time::Instant::now()) { return }
                cx.emit(SolidEvent::Retry);
            }))
    }
    /// "Load it anyway", for a model the hub refused for its size: it is read past the limit (kicad.big); the page says so until the hub's
    /// own stage comes (bounded at 15 s, as a Retry).
    fn load_big_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div().id("solid-load-big").px_2().py_1().text_size(crate::scale::tpx(12.)).border_1().border_color(rgb(0x3a4456)).child(trs("Load it anyway"))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .text_color(rgb(0xc8ced9)).bg(rgba(0x1d2430dd)).cursor_pointer().hover(|d| d.bg(rgba(0x2a3548ee)))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.core.key.is_empty() { return }
                let k = this.core.key.clone(); this.big = false;
                /* i18n-ok: stage_line draws through trs */ this.set_stage(Some(Stage { key: k.clone(), text: "Loading it anyway…".into(), since: std::time::Instant::now(), about: 0, retrying: true }), cx);
                cx.emit(SolidEvent::LoadBig(k)); cx.notify();
            }))
    }
    /// What the page offers under a failed model's note: "Load it anyway" for one refused for its size, else Retry when retryable.
    fn failed_action(&self, st_retry: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.core.key.is_empty() || !self.failed { return None }
        if self.big { return Some(self.load_big_button(cx).into_any_element()) }
        st_retry.then(|| self.retry_button(cx).into_any_element())
    }
    /// Snap view: the picture on screen as a PNG in `dir` (never over a file); the path, or why not.
    pub fn snap(&mut self, dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
        /* i18n-ok: a reason inside the translated "Snap view failed" */ let img = self.core.image.clone().ok_or("no picture yet")?;
        let (w, h) = { let s = img.size(0); (s.width.0 as u32, s.height.0 as u32) };
        /* i18n-ok: as above */ let mut px = img.as_bytes(0).ok_or("no picture yet")?.to_vec();
        for p in px.chunks_exact_mut(4) { p.swap(0, 2); } // the container holds BGRA
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let mut path = dir.join(format!("backplane-3d-{stamp}.png")); let mut n = 1;
        while path.exists() { path = dir.join(format!("backplane-3d-{stamp}-{n}.png")); n += 1; }
        /* i18n-ok: as above */ image::RgbaImage::from_raw(w, h, px).ok_or("bad picture")?.save(&path).map_err(|e| e.to_string())?;
        Ok(path)
    }
    /// For the demo and tests: an orbit drag step as the mouse handler does it.
    pub fn drag_by(&mut self, dx: f32, dy: f32) { if let Some(c) = &mut self.core.cam { c.orbit(dx, dy); self.core.bump_view(); } self.ask_render(true); }
    /// For the demo: the button went up, the full picture is asked for.
    pub fn settle(&mut self) { self.ask_render(false); }
    /// Give the images back to the atlas (call before dropping the page, with the window).
    pub fn release(&mut self, window: &mut Window) { self.core.image_key.clear(); self.core.image_size = (0, 0); self.core.image_view_rev = 0; for i in self.core.retired.drain(..).map(|r| r.0).chain(self.core.image.take()) { let _ = window.drop_image(i); } }
    /// The pictures that are (or may still be) in the window's sprite atlas, on the GPU.
    pub fn atlas_images(&self) -> usize { self.core.retired.len() + self.core.image.is_some() as usize }
    /// The page is put away (the viewer closed, another page or thread shown): its pictures leave the atlas and its model the GPU; the model
    /// stays here, on the CPU, so showing the page again draws it again at once. The next paint asks for a new picture.
    pub fn put_away(&mut self) {
        self.size.lock().unwrap_or_else(|e| e.into_inner())[..2].fill(0.0);
        self.core.image_key.clear(); self.core.image_size = (0, 0); self.core.image_view_rev = 0;
        let Some(i) = self.core.image.take() else { return };
        self.core.retired.push((i, self.core.frames)); self.core.asked = (0, 0); self.core.on_screen = self.core.latest; self.worker.forget();
    }
    /// Once a window frame (from the window's render, the page drawn or not): the pictures that left the screen two frames ago leave the
    /// atlas. Not sooner: the frame that last drew one may still be on the GPU (gpui waits for a frame only at the end of the next one's
    /// draw), and gpui destroys an image's texture at once when it is dropped, a texture the GPU would still be reading.
    pub fn collect(&mut self, window: &mut Window) {
        self.core.frames += 1;
        let before = self.core.retired.len();
        let frames = self.core.frames;
        self.core.retired.retain(|(i, at)| if gone_from_gpu(*at, frames) { let _ = window.drop_image(i.clone()); false } else { true });
        if self.core.image.is_none() && self.core.retired.is_empty() && before > 0 { eprintln!("GPUI_METRIC {{\"event\":\"solid_put_away\",\"images_dropped\":{before},\"atlas_images\":{}}}", self.atlas_images()); }
    }

    pub fn run_tool(&mut self, tool: SolidTool, cx: &mut Context<Self>) {
        match tool {
            SolidTool::View(view) => self.set_view(view),
            SolidTool::Snap => {
                /* i18n-ok: a folder name */ let dir = std::env::var_os("BACKPLANE_GPUI_SNAP_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| crate::plat::user_home().map(|h| h.join("Pictures/Backplane")).unwrap_or_default());
                /* i18n-ok: the note is drawn through note_words */ self.note = match self.snap(&dir) { Ok(p) => format!("Saved {}", p.display()), Err(e) => format!("Snap view failed: {e}") };
            }
            SolidTool::ClearProbe => { self.set_probe(""); cx.emit(SolidEvent::Pick(String::new())); }
        }
        cx.notify();
    }

    pub fn probe_tool(&self) -> Option<crate::pane_tool::PaneTool<SolidTool>> {
        (self.names_probe && self.core.lit.as_ref().is_some_and(|l| l.1 == self.core.probe && l.2.is_some()))
            .then(|| crate::pane_tool::PaneTool::new("solid-probe-clear", self.core.probe.clone(), SolidTool::ClearProbe))
    }

    fn view_controls(&self, cx: &mut Context<Self>) -> Div {
        let mut bar = div().flex().flex_wrap().gap_1();
        // a narrow panel (a Split's 3D tile beside a side panel): only the buttons that fit one row, Fit first, so they never cover the model
        let room = self.size.lock().unwrap_or_else(|e| e.into_inner())[0] - 16.;
        let tools = solid_tools(); let n = tools_that_fit(&tools.iter().map(|t| t.label.chars().count()).collect::<Vec<_>>(), room, crate::scale::s());
        for tool in tools.into_iter().take(n) {
            bar = bar.child(div().id(SharedString::from(tool.id)).px_2().h(crate::scale::tpx(TOOL_H)).flex().items_center().text_size(crate::scale::tpx(12.)).text_color(rgb(0xc8ced9)).bg(rgba(0x1d2430dd)).border_1().border_color(rgb(0x3a4456)).cursor_pointer()
                .hover(|d| d.bg(rgba(0x2a3548ee))).child(tool.label)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| this.run_tool(tool.action, cx))));
        }
        // the probed part, when this model has it: its name in the colour it is lit in, and a press to put it away
        if let Some(tool) = self.probe_tool() {
            bar = bar.child(div().id("solid-probe").pl_2().pr(px(2.)).h(crate::scale::tpx(TOOL_H)).flex().items_center().gap_1().text_size(crate::scale::tpx(12.)).text_color(rgb(0xc8ced9)).bg(rgba(0x1d2430dd)).border_1().border_color(rgb(0xffe066))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(tool.label)
                .child(div().id(SharedString::from(tool.id)).p(px(2.)).cursor_pointer().hover(|d| d.bg(rgba(0x2a3548ee))).child(crate::art::icon("x", 12., rgb(0x8a93a3)))
                    .on_click(cx.listener(move |this, _, _, cx| this.run_tool(tool.action, cx)))));
        }
        bar
    }
}
/// How many of the camera buttons (their labels' lengths, in order) fit one row of `room` px at text scale `k` (12 px mono, ~7.3 px a
/// character, the button's padding and gap); all of them before the panel is measured (`room` <= 0), never fewer than one.
pub fn tools_that_fit(labels: &[usize], room: f32, k: f32) -> usize {
    if room <= 0. { return labels.len() }
    let (mut used, mut n) = (0f32, 0usize);
    for len in labels { let w = (*len as f32 * 7.3 + 18.) * k + 4.; if used + w > room { break } used += w; n += 1; }
    n.max(1).min(labels.len())
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SolidTool { View(&'static str), Snap, ClearProbe }

pub fn solid_tools() -> Vec<crate::pane_tool::PaneTool<SolidTool>> {
    [("viewer.fit", "fit"), ("viewer.c.view.iso", "iso"), ("viewer.c.view.top", "top"), ("viewer.c.view.bottom", "bottom"), ("viewer.c.view.front", "front"), ("viewer.c.view.right", "right"), ("viewer.c.view.back", "back"), ("viewer.c.view.left", "left"), ("viewer.c.view.snap", "snap")].into_iter().map(|(key, view)| {
        let action = if view == "snap" { SolidTool::Snap } else { SolidTool::View(view) };
        crate::pane_tool::PaneTool::new(format!("solid-{view}"), t(key), action)
    }).collect()
}

impl Render for SolidPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // PCB meshes can arrive while Studio owns the pane. Warm the GPU only
        // when this page is displayed for mechanical CAD or as the fallback.
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        super::solid_gpu::prewarm(RendererMode::current());
        self.stats.painted = self.painted_count();
        // a panel whose size differs from the last request re-renders at the right size
        let [pw, ph, sf, _, _] = *self.size.lock().unwrap_or_else(|e| e.into_inner());
        // the model was fitted before the panel's size was known: an untouched camera is fitted again to the real shape
        if let Some(m) = self.core.mesh.clone() { if pw > 0.0 && ph > 0.0 && !self.core.touched && aspect_changed(self.core.fit_aspect, pw / ph) { self.core.fit_aspect = pw / ph; self.core.cam = Some(Camera::fit_to(m.center, m.radius, self.core.fit_aspect)); self.core.fitted = (m.center, m.radius); self.core.bump_view(); self.ask_render(false); } }
        if self.core.mesh.is_some() && self.drag.is_none()
            && let Some(want) = target_px(pw, ph, sf, false, self.draft_scale)
        {
            // A half-width draft gets its full picture on settle. A move to a 2× screen has no settle.
            let settling = self.core.asked_draft && self.core.asked.0.saturating_mul(2) == want.0;
            if want != self.core.asked && !settling { self.ask_render(false); }
        }
        // the model is here and its first picture is being drawn (a big board on a machine without a usable GPU: a second or two): said, not blank
        let stage = { let t = self.stage_text(); if t.is_empty() && self.core.image.is_none() && self.core.mesh.is_some() { trs(DRAWING) }
            // over the rough picture one line stays from its first moment to the model's, whatever the hub and the page do for it
            else if self.core.image.is_some() && is_rough(&self.core.mesh) && !self.failed && self.stage.as_ref().is_none_or(|s| s.key == self.core.key) { trs(SHARPENING) } else { t } };
        let making_other = self.stage.as_ref().is_some_and(|s| s.key != self.core.key);
        let showing_image = !making_other && image_matches_key(&self.core.key, &self.core.image_key, self.core.image.is_some());
        let paint_gen = showing_image.then_some(self.core.image_gen);
        let size = self.size.clone();
        let painted = self.painted.clone();
        let painted_gen = self.painted_gen.clone();
        let page = cx.entity().downgrade();
        let probe = canvas(|_, _, _| (), move |b: Bounds<Pixels>, _, window: &mut Window, cx| {
            let new = [f32::from(b.size.width), f32::from(b.size.height), window.scale_factor(), f32::from(b.origin.x), f32::from(b.origin.y)];
            if let Some(g) = paint_gen && new[0] > 0.0 && new[1] > 0.0 && painted_gen.swap(g, Ordering::Relaxed) != g {
                painted.fetch_add(1, Ordering::Relaxed);
            }
            let mut g = size.lock().unwrap_or_else(|e| e.into_inner());
            let resized = g[..3] != new[..3];
            *g = new;
            drop(g);
            if resized {
                let page = page.clone();
                window.defer(cx, move |_, cx| { let _ = page.update(cx, |_, cx| cx.notify()); });
            }
        }).absolute().top_0().left_0().size_full(); // (at the page's corner: with no place of its own it sat under the picture, and the pointer was measured from the page's bottom edge)
        let body = match &self.core.image {
            _ if making_other || (self.core.image.is_none() && !stage.is_empty()) => div().id("solid-stage").size_full().child(crate::screens::panestate::view_on_backdrop(self.core.back, &crate::screens::panestate::PaneState::loading(stage.clone()), None)).into_any_element(),
            Some(i) => img(i.clone()).size_full().object_fit(ObjectFit::Fill).into_any_element(),
            None => {
                let mut st = crate::screens::panestate::classify_solid_note(&self.note, self.failed && !self.core.key.is_empty(), self.retryable);
                let action = self.failed_action(st.retry, cx);
                if self.big && action.is_some() { st.retry = true; st.next = trs("Loading it may take a while and a lot of memory."); }
                crate::screens::panestate::view_on_backdrop(self.core.back, &st, action)
            }
        };
        let left_out = self.core.mesh.as_ref().and_then(|m| m.board.as_ref()).and_then(|b| b.without.words());
        let tools = (self.inline_controls && self.core.mesh.is_some() && !making_other).then(|| {
            self.view_controls(cx).absolute().top(px(TOOL_TOP)).left_2().right_2()
        });
        div().id("solid-page").size_full().overflow_hidden().relative().track_focus(&self.focus).key_context("Viewer").child(body).child(probe).children(tools)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| if this.on_key(e, cx) { cx.stop_propagation() }))
            .when(self.core.image.is_some() && !making_other && !self.note.is_empty(), |d| d.child(div().absolute().bottom_2().left_2().px_2().flex().items_center().gap_2().text_size(crate::scale::tpx(12.)).text_color(rgb(0x8a93a3)).child(note_words(&self.note))
                .children(self.failed_action(self.retryable.unwrap_or_else(|| crate::screens::panestate::is_retryable_none(&self.note)), cx))))
            // (a line above the note's own)
            .when_some(left_out.filter(|_| self.core.image.is_some() && !making_other), |d, w| d.child(div().id("solid-left-out").absolute().left_2().right_2().map(|d| if self.note.is_empty() { d.bottom_2() } else { d.bottom_8() }).px_2().text_size(crate::scale::tpx(12.)).text_color(rgb(0x8a93a3)).child(w)))
            .when(self.core.image.is_some() && !making_other && (!stage.is_empty() || !self.parts_progress().is_empty()), |d| d.child(div().id("solid-parts").absolute().bottom_2().right_2().px_2().text_size(crate::scale::tpx(12.)).text_color(rgb(0x8a93a3)).child(if stage.is_empty() { trs(&self.parts_progress()) } else { stage.clone() })))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| this.mouse_down(e, window, cx)))
            .on_mouse_down(crate::mousecfg::BUTTONS[1], cx.listener(|this, e: &MouseDownEvent, window, cx| this.mouse_down(e, window, cx)))
            .on_mouse_down(crate::mousecfg::BUTTONS[2], cx.listener(|this, e: &MouseDownEvent, window, cx| this.mouse_down(e, window, cx)))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                // (a press that moves is a turn, not a click)
                if let Some(p) = this.press { if f32::from(e.position.x - p.x).abs() > 4.0 || f32::from(e.position.y - p.y).abs() > 4.0 { this.press = None; } }
                let Some((kind, last)) = this.drag else { return };
                if e.pressed_button.is_none() { this.drag = None; this.ask_render(false); cx.notify(); return } // the button went up where we could not see it
                let (dx, dy) = (f32::from(e.position.x - last.x), f32::from(e.position.y - last.y));
                let h = this.size.lock().unwrap_or_else(|e| e.into_inner())[1];
                this.core.touched = true; if let Some(c) = &mut this.core.cam { match kind { Drag::Orbit => c.orbit(dx, dy), Drag::Pan => c.pan(dx, dy, h), Drag::Roll => c.roll(dx), Drag::Zoom => c.zoom_by(crate::mousecfg::drag_zoom_factor(dy, crate::mousecfg::invert()), 0.0, 0.0, 1.0) } this.core.bump_view(); }
                this.drag = Some((kind, e.position)); this.ask_render(true); // a draft while dragging, the full image on release. No repaint here: the picture's arrival is what repaints
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, cx| this.mouse_up(e, cx)))
            .on_mouse_up(crate::mousecfg::BUTTONS[1], cx.listener(|this, e: &MouseUpEvent, _, cx| this.mouse_up(e, cx)))
            .on_mouse_up(crate::mousecfg::BUTTONS[2], cx.listener(|this, e: &MouseUpEvent, _, cx| this.mouse_up(e, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| { this.press = None; if this.drag.take().is_some() { this.settled(cx); cx.notify(); } }))
            .on_mouse_up_out(crate::mousecfg::BUTTONS[1], cx.listener(|this, _: &MouseUpEvent, _, cx| { this.press = None; if this.drag.take().is_some() { this.settled(cx); cx.notify(); } }))
            .on_mouse_up_out(crate::mousecfg::BUTTONS[2], cx.listener(|this, _: &MouseUpEvent, _, cx| { this.press = None; if this.drag.take().is_some() { this.settled(cx); cx.notify(); } }))
            .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| {
                // what a wheel or two-finger scroll means is the table's (mouse.rs)
                let (lines, x, y) = crate::mousecfg::delta(&e.delta);
                let [pw, ph, _, ox, oy] = *this.size.lock().unwrap_or_else(|e| e.into_inner());
                match crate::mousecfg::solid().scroll(crate::mousecfg::mods(&e.modifiers), lines, x, y, crate::mousecfg::invert()) {
                    crate::mouse::Scroll::Zoom { lines, y, ctrl } => {
                        let k = if lines { wheel_zoom(Some(y), 0.0, ctrl) } else { wheel_zoom(None, y, ctrl) };
                        // the pointer in panel coordinates, -1..1 with y up
                        let (nx, ny) = if pw > 0.0 && ph > 0.0 { ((f32::from(e.position.x) - ox) / pw * 2.0 - 1.0, 1.0 - (f32::from(e.position.y) - oy) / ph * 2.0) } else { (0.0, 0.0) };
                        this.core.touched = true;
                        if let Some(c) = &mut this.core.cam { c.zoom_by(k, nx.clamp(-1.0, 1.0), ny.clamp(-1.0, 1.0), pw / ph.max(1.0)); }
                    }
                    crate::mouse::Scroll::Pan { dx, dy } => { this.core.touched = true; if let Some(c) = &mut this.core.cam { c.pan(dx, dy, ph); } }
                    crate::mouse::Scroll::None => return,
                }
                cx.stop_propagation(); this.moved(cx); // drafts while the wheel turns, the full picture when it rests
            }))
            // a trackpad pinch (macOS sends it as a magnify gesture, not a wheel) zooms at the pointer; two-finger scrolling stays the wheel's
            .on_pinch(cx.listener(|this, e: &PinchEvent, _, cx| {
                let [pw, ph, _, ox, oy] = *this.size.lock().unwrap_or_else(|e| e.into_inner());
                let (nx, ny) = if pw > 0.0 && ph > 0.0 { ((f32::from(e.position.x) - ox) / pw * 2.0 - 1.0, 1.0 - (f32::from(e.position.y) - oy) / ph * 2.0) } else { (0.0, 0.0) };
                let f = crate::mousecfg::solid().pinch_factor(pinch_zoom(e.delta), crate::mousecfg::invert()); if f == 1.0 { return }
                this.core.touched = true;
                if let Some(c) = &mut this.core.cam { c.zoom_by(f, nx.clamp(-1.0, 1.0), ny.clamp(-1.0, 1.0), pw / ph.max(1.0)); }
                cx.stop_propagation(); this.moved(cx);
            }))
    }
}

#[cfg(test)]
mod tests {

    #[test] fn a_note_for_another_source_drops_the_old_model_and_the_same_sources_keeps_it() {
        assert!(super::note_keeps_model("2|/a|", "2|/a|"), "the same model: its previous revision stays with the note");
        assert!(!super::note_keeps_model("2|/a|", "2|/b|"), "thread B's model could not be made: A's must not show under B's key");
        assert!(!super::note_keeps_model("", "2|/b|"));
    }
    // not `use super::*`: that glob brings gpui's own `test` attribute macro into scope and #[test] then expands into itself
    use super::{decode_mesh, parse_frame, render, wheel_zoom, Camera, Drawer, Layers, LeftOut, Mesh, Scene, SolidFrame, add, dot, has_refs, lit_color, lit_layers, pick, same_part, meshpack, unfold};
    use std::sync::Arc;
    
    fn put(out: &mut Vec<u8>, mut v: u32) { loop { let b = (v & 0x7f) as u8; v >>= 7; if v == 0 { out.push(b); return } out.push(b | 0x80); } }
    fn zig(v: i32) -> u32 { ((v << 1) ^ (v >> 31)) as u32 }
    fn encode(tris: &[([i32; 9], u32)]) -> Vec<u8> {
        let (mut out, mut color, mut p) = (Vec::new(), 0u32, [0i32; 3]);
        for (t, c) in tris { put(&mut out, c ^ color); color = *c; for k in 0..3 { for a in 0..3 { put(&mut out, zig(t[3 * k + a].wrapping_sub(p[a]))); p[a] = t[3 * k + a]; } } }
        out
    }
    fn cube() -> Vec<([i32; 9], u32)> {
        let s = 1000; let v = |x: i32, y: i32, z: i32| [x * s, y * s, z * s];
        let quad = |a: [i32; 3], b: [i32; 3], c: [i32; 3], d: [i32; 3], col: u32| -> Vec<([i32; 9], u32)> {
            vec![([a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2]], col), ([a[0], a[1], a[2], c[0], c[1], c[2], d[0], d[1], d[2]], col)] };
        let mut t = Vec::new();
        t.extend(quad(v(0, 0, 0), v(1, 0, 0), v(1, 1, 0), v(0, 1, 0), 0x3060c0)); t.extend(quad(v(0, 0, 1), v(1, 0, 1), v(1, 1, 1), v(0, 1, 1), 0xc06030));
        t.extend(quad(v(0, 0, 0), v(1, 0, 0), v(1, 0, 1), v(0, 0, 1), 0x30c060)); t.extend(quad(v(0, 1, 0), v(1, 1, 0), v(1, 1, 1), v(0, 1, 1), 0xc0c030));
        t.extend(quad(v(0, 0, 0), v(0, 1, 0), v(0, 1, 1), v(0, 0, 1), 0x9030c0)); t.extend(quad(v(1, 0, 0), v(1, 1, 0), v(1, 1, 1), v(1, 0, 1), 0x30c0c0));
        t
    }
    fn mesh() -> Mesh { let t = cube(); decode_mesh(t.len(), &encode(&t)).unwrap() }
    const ALIVE: &(dyn Fn() -> bool + Sync) = &|| true;
    #[test] fn decodes_what_the_format_encodes() {
        let m = mesh();
        assert_eq!(m.tris.len(), 12); assert_eq!(m.colors[0], 0x3060c0); assert_eq!(m.colors[11], 0x30c0c0);
        assert!((m.tris[0][3] - 10.0).abs() < 1e-3, "10 mm after 1000 x 10 um");
        assert!((m.center[0] - 5.0).abs() < 1e-3 && (m.radius - (3.0f32).sqrt() * 5.0).abs() < 1e-3);
    }
    #[test] fn the_wire_y_is_turned_over_as_the_webs_mesh_does_so_silk_text_is_not_mirrored() {
        let m = mesh();
        assert!((m.center[1] + 5.0).abs() < 1e-3, "y 0..10 mm on the wire is -10..0 here");
        let t = encode(&[([0, 0, 0, 1000, 0, 0, 0, 500, 0], 1)]); let m = decode_mesh(1, &t).unwrap();
        assert_eq!((m.tris[0][7], m.tris[0][1]), (-5.0, 0.0)); // 500 x 10 um down is 5 mm toward -y
    }
    #[test] fn the_standard_views_look_along_their_axes_with_z_up_and_front_toward_minus_y() {
        let m = mesh(); let c = Camera::fitted(&m);
        let near = |a: [f32; 3], b: [f32; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-5);
        assert!(near(c.named("front").fwd, [0.0, 1.0, 0.0]) && near(c.named("front").up, [0.0, 0.0, 1.0]));
        assert!(near(c.named("right").fwd, [-1.0, 0.0, 0.0]) && near(c.named("top").fwd, [0.0, 0.0, -1.0]) && near(c.named("top").up, [0.0, 1.0, 0.0]));
        assert!(near(c.named("iso").fwd, c.fwd), "Iso is the fitted view");
        for v in ["front", "back", "left", "right", "top", "bottom"] { let n = c.named(v); assert!((super::dot(n.right, n.up)).abs() < 1e-5 && (super::dot(n.fwd, n.up)).abs() < 1e-5, "{v}: orthonormal"); assert_eq!(n.target, c.target); }
    }
    #[test] fn rejects_wrong_counts_truncated_bytes_and_wraps_instead_of_panicking() {
        let bytes = encode(&cube());
        assert!(decode_mesh(11, &bytes).is_err()); assert!(decode_mesh(13, &bytes).is_err()); assert!(decode_mesh(0, &bytes).is_err()); assert!(decode_mesh(12, &bytes[..bytes.len() - 3]).is_err());
        let big = encode(&[([i32::MAX, 0, 0, 0, i32::MAX, 0, 0, 0, i32::MAX], 1), ([i32::MAX, i32::MAX, 0, i32::MAX, i32::MAX, i32::MAX, 5, 5, 5], 2)]);
        let _ = decode_mesh(2, &big); // overflowing deltas wrap (no debug-mode panic)
    }
    /// The BGR of the default (dark) backdrop on output row `y` of `h`, as the renderers mix it: tests compare within a level (the CPU averages samples).
    fn bg_at(y: usize, h: usize) -> [u8; 3] { let c = super::super::raster::Backdrop::DARK.at((y as f32 + 0.5) / h as f32); [c[2], c[1], c[0]] }
    fn is_bg(p: &[u8], y: usize, h: usize) -> bool { let b = bg_at(y, h); (0..3).all(|k| (p[k] as i32 - b[k] as i32).abs() <= 1) }
    #[test] fn zoom_at_the_pointer_keeps_the_point_under_it_fixed() {
        let m = mesh(); let mut c = Camera::fitted(&m); let (nx, ny, aspect) = (0.4f32, -0.3f32, 1.5f32);
        let t = (super::FOV / 2.0).tan();
        let point = |c: &Camera| { let p = [c.target[0] + c.right[0] * nx * aspect * t * c.dist + c.up[0] * ny * t * c.dist, c.target[1] + c.right[1] * nx * aspect * t * c.dist + c.up[1] * ny * t * c.dist, c.target[2] + c.right[2] * nx * aspect * t * c.dist + c.up[2] * ny * t * c.dist]; p };
        let before = point(&c); c.zoom_at(3.0, nx, ny, aspect); let after = point(&c);
        for a in 0..3 { assert!((before[a] - after[a]).abs() < 1e-3, "axis {a}: {before:?} vs {after:?}"); }
    }
    #[test] fn a_triangle_behind_the_near_plane_is_clipped_not_dropped() {
        let m = mesh(); let mut c = Camera::fitted(&m); c.dist = c.fit / 60.0 * 2.0; // inside the cube: faces cross the near plane
        let px = render(&m, &c, 48, 48, 2, ALIVE).unwrap();
        assert!(px.chunks_exact(4).enumerate().any(|(i, p)| !is_bg(p, i / 48, 48)), "the near faces still cover the view");
    }
    /// The one device-backed test: skipped where there is no Vulkan at all.
    fn cbor_text(f: &mut Vec<u8>, s: &str) { if s.len() < 24 { f.push(0x60 | s.len() as u8) } else { f.extend([0x78, s.len() as u8]) } f.extend(s.as_bytes()) }
    fn cbor_bytes(f: &mut Vec<u8>, b: &[u8]) { f.push(0x5a); f.extend((b.len() as u32).to_be_bytes()); f.extend(b) }
    fn part_frame(key: &str, tris: &[([i32; 9], u32)], at: &[[f32; 12]], done: u8) -> Vec<u8> {
        let mut f = vec![0xa6]; cbor_text(&mut f, "key"); cbor_text(&mut f, key); cbor_text(&mut f, "part"); cbor_text(&mut f, "0123456789abcdef");
        cbor_text(&mut f, "n"); f.push(tris.len() as u8); cbor_text(&mut f, "mesh"); cbor_bytes(&mut f, &encode(tris));
        cbor_text(&mut f, "at"); cbor_bytes(&mut f, &at.iter().flatten().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>());
        cbor_text(&mut f, "done"); f.push(done); f
    }
    fn parts_frame(key: &str, of: u8) -> Vec<u8> { let mut f = vec![0xa2]; cbor_text(&mut f, "key"); cbor_text(&mut f, key); cbor_text(&mut f, "parts"); f.push(0xa2); cbor_text(&mut f, "of"); f.push(of); cbor_text(&mut f, "rev"); cbor_text(&mut f, "1.2.3"); f }
    const ID: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    fn at(m: &Mesh, d: [f32; 3]) -> Arc<Mesh> { let mut m = m.clone(); for t in &mut m.tris { for k in 0..9 { t[k] += d[k % 3] } } m.center = add(m.center, d); Arc::new(m) }
    #[test]
    fn replay_reuses_only_live_identical_layers() {
        let mut cache = super::MeshCache::default();
        let mut frame = part_frame("2|b|", &cube(), &[ID], 1);
        frame[0] = 0xa7;
        cbor_text(&mut frame, "refs"); frame.push(0x81); cbor_text(&mut frame, "R1");
        let mut read = |bytes: &[u8]| {
            let Some(SolidFrame::Part(_, mesh, _)) = super::parse_with_cache(bytes, Some(&mut cache)) else { panic!() };
            mesh
        };
        let first = read(&frame);
        assert!(Arc::ptr_eq(&first, &read(&frame)));
        *frame.last_mut().unwrap() = b'2';
        let edited = read(&frame);
        assert!(!Arc::ptr_eq(&first, &edited));
        assert_eq!(edited.refs, ["R2"]);
        let weak = Arc::downgrade(&edited);
        drop(edited);
        assert!(weak.upgrade().is_none());
        assert_eq!(read(&frame).refs, ["R2"]);
    }

    #[test]
    #[ignore = "manual timing with an optional bp-plot --frame file"]
    fn measure_model_replay() {
        let frame = std::env::var_os("BP_SOLID_FRAME").map(|f| std::fs::read(f).unwrap())
            .unwrap_or_else(|| super::super::demo::sphere_frame(200_000).0);
        let mut cache = super::MeshCache::default();
        let start = std::time::Instant::now();
        let Some(SolidFrame::Model(_, original)) = parse_frame(&frame) else { panic!() };
        let baseline = start.elapsed();
        let start = std::time::Instant::now();
        let Some(SolidFrame::Model(_, first)) = super::parse_with_cache(&frame, Some(&mut cache)) else { panic!() };
        let cold = start.elapsed();
        let start = std::time::Instant::now();
        for _ in 0..20 {
            let Some(SolidFrame::Model(_, next)) = super::parse_with_cache(&frame, Some(&mut cache)) else { panic!() };
            assert!(Arc::ptr_eq(&first, &next));
        }
        let replay = start.elapsed() / 20;
        let cam = Camera::fitted(&first);
        let start = std::time::Instant::now();
        let combined = Layers::of(Some(original), vec![]).unwrap().combined().unwrap();
        let copy = start.elapsed();
        let start = std::time::Instant::now();
        let pixels = render(&combined, &cam, 800, 600, 1, &|| true).unwrap();
        let draw = start.elapsed();
        let layers = Layers::of(Some(first.clone()), vec![]).unwrap();
        let start = std::time::Instant::now();
        let shared = Drawer::default().cpu_mesh(&layers).unwrap();
        let reuse = start.elapsed();
        let start = std::time::Instant::now();
        let current = render(&shared, &cam, 800, 600, 1, &|| true).unwrap();
        let current_draw = start.elapsed();
        assert!(pixels == current);
        let mut core = super::SolidCore::new();
        let Some(SolidFrame::Model(key, _)) = super::parse_with_cache(&frame, Some(&mut cache)) else { panic!() };
        let show = |c: &mut super::SolidCore, m| {
            c.apply_scene(key.clone(), Some(Arc::new(m)), true, true, 0, 0, 0, (800., 600.)).should_render
        };
        assert!(show(&mut core, layers));
        let (_, _, _, rev, w, h) = core.prepare_render((800., 600., 1.), false, 1.).unwrap();
        core.latest = 1;
        assert!(core.apply_image(1, key.clone(), rev, super::to_image(current, w, h).unwrap(), w, h));
        let start = std::time::Instant::now();
        for _ in 0..20 {
            let Some(SolidFrame::Model(_, next)) = super::parse_with_cache(&frame, Some(&mut cache)) else { panic!() };
            assert!(!show(&mut core, Layers::of(Some(next), vec![]).unwrap()));
        }
        eprintln!("{} triangles, {} bytes, baseline {baseline:?}, cold {cold:?}, replay {replay:?}, copy {copy:?}, reuse {reuse:?}, render {draw:?} / {current_draw:?}, replay through scene {:?}", first.tris.len(), frame.len(), start.elapsed() / 20);
    }

    #[test] fn a_model_with_its_equal_parts_once_reads_as_the_whole_one() {
        let vu = |o: &mut Vec<u8>, mut z: u32| { while z >= 128 { o.push((z & 127) as u8 | 128); z >>= 7 } o.push(z as u8) };
        let mut mesh = vec![]; vu(&mut mesh, 0xff0000); for v in [0i32, 0, 0, 5000, 0, 0, -5000, 7000, 90] { vu(&mut mesh, ((v << 1) ^ (v >> 31)) as u32) }
        let mut same: Vec<u8> = [1u32, 3, mesh.len() as u32, 1].iter().flat_map(|w| w.to_le_bytes()).collect();
        for m in [[1f32, 0., 0., 10., 0., 1., 0., 0., 0., 0., 1., 0.], [0., -1., 0., 0., 1., 0., 0., 9000., 0., 0., 1., 0.], [-1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 7.]] { same.extend(m.iter().flat_map(|x| x.to_le_bytes())) }
        same.extend(&mesh); same.push(1);
        let bytes = |f: &mut Vec<u8>, b: &[u8]| { f.push(0x59); f.extend((b.len() as u16).to_be_bytes()); f.extend(b) };
        let frame = |n: u8, mesh: &[u8], faces: &[u8], same: Option<&[u8]>| { let mut f = vec![0xa4 + same.is_some() as u8];
            cbor_text(&mut f, "key"); cbor_text(&mut f, "2|/p|a.step"); cbor_text(&mut f, "n"); f.push(n); cbor_text(&mut f, "mesh"); bytes(&mut f, mesh); cbor_text(&mut f, "faces"); bytes(&mut f, faces);
            if let Some(s) = same { cbor_text(&mut f, "same"); bytes(&mut f, s) } f };
        let (n, d, faces) = unfold::unfold(&unfold::Short { n: 0, d: vec![], faces: vec![], same: same.clone() }, 9).unwrap();
        assert_eq!((n, faces.as_slice()), (3, &[1u8, 1, 1][..]));
        let short = parse_frame(&frame(0, &[], &[], Some(&same)));
        assert!(matches!(&short, Some(SolidFrame::Model(_, m)) if m.tris.len() == 3), "{short:?}");
        assert_eq!(short, parse_frame(&frame(3, &d, &faces, None)));
        assert!(matches!(parse_frame(&frame(0, &[], &[], Some(&same[..40]))), Some(SolidFrame::Bad(_))));
        // the same frames with their meshes packed; cut, they are no model
        let packed = |mut f: Vec<u8>| { f[0] += 1; cbor_text(&mut f, "packed"); f.push(1); f };
        let (pd, ps) = (meshpack::pack(3, &d, &faces).unwrap(), meshpack::pack_same(&same).unwrap());
        assert_eq!(parse_frame(&packed(frame(3, &pd, &faces, None))), short);
        let indexed = packed(frame(0, &meshpack::pack(0, &[], &[]).unwrap(), &[], Some(&ps)));
        let mut cache = super::MeshCache::default();
        let first = super::parse_with_cache(&indexed, Some(&mut cache));
        assert_eq!(first, short);
        let replay = super::parse_with_cache(&indexed, Some(&mut cache));
        assert!(matches!((first, replay), (Some(SolidFrame::Model(_, a)), Some(SolidFrame::Model(_, b))) if Arc::ptr_eq(&a, &b)));
        let at: Vec<u8> = ID.iter().flat_map(|x| x.to_le_bytes()).collect();
        let part = |mesh: &[u8]| { let mut f = frame(3, mesh, &faces, None); f[0] += 2; cbor_text(&mut f, "part"); cbor_text(&mut f, "step1"); cbor_text(&mut f, "at"); bytes(&mut f, &at); f };
        assert!(matches!(parse_frame(&part(&d)), Some(SolidFrame::Part(..)))); assert_eq!(parse_frame(&packed(part(&pd))), parse_frame(&part(&d)));
        for bad in [packed(frame(3, &pd[..pd.len() - 1], &faces, None)), packed(frame(3, &d, &faces, None)), packed(frame(0, &[], &[], Some(&ps[..40]))), packed(part(&pd[..9]))] { assert!(matches!(parse_frame(&bad), Some(SolidFrame::Bad(_)))) }
    }
    #[test] fn the_cpu_mesh_grows_by_the_parts_that_came_and_is_the_same_as_made_whole() {
        let m = mesh(); let (a, b, c) = (at(&m, [0.0; 3]), at(&m, [3.0, 0.0, 0.0]), at(&m, [0.0, 7.0, 0.0]));
        let mut d = Drawer::default();
        let single = Layers::of(Some(a.clone()), vec![]).unwrap();
        assert!(Arc::ptr_eq(&a, &d.cpu_mesh(&single).unwrap()));
        let made = d.cpu_mesh(&Layers::of(None, vec![a.clone(), b.clone()]).unwrap()).unwrap();
        let grown = Layers::of(None, vec![a.clone(), b.clone(), c.clone()]).unwrap();
        let now = d.cpu_mesh(&grown).unwrap();
        assert_eq!(*now, grown.combined().unwrap(), "appended: what combining every layer again makes");
        assert_eq!(now.tris.len(), made.tris.len() + c.tris.len());
        assert!(Arc::ptr_eq(&now, &d.cpu_mesh(&grown).unwrap()), "the same layers: the same mesh");
        let other = Layers::of(None, vec![b.clone(), a.clone()]).unwrap();
        assert_eq!(*d.cpu_mesh(&other).unwrap(), other.combined().unwrap(), "other layers: made again");
    }
    /// What the hub left out of a very large board comes on the model, stays with it when parts are added, and is said in words; a word this window does not
    /// know, or none, says nothing.
    #[test] fn a_very_large_boards_model_says_what_it_is_drawn_without() {
        let model = |word: Option<&str>| { let t = cube(); let mut f = vec![0xa3 + word.is_some() as u8]; cbor_text(&mut f, "key"); cbor_text(&mut f, "2|b|"); cbor_text(&mut f, "n"); f.push(t.len() as u8); cbor_text(&mut f, "mesh"); cbor_bytes(&mut f, &encode(&t));
            if let Some(w) = word { cbor_text(&mut f, "without"); cbor_text(&mut f, w); }
            let mut s = Scene::default(); let (mut b, mut r) = (false, false); assert!(matches!(s.take(parse_frame(&f).unwrap(), &mut b, &mut r), Ok(true)));
            assert!(matches!(s.take(parse_frame(&part_frame("2|b|", &cube(), &[ID], 1)).unwrap(), &mut b, &mut r), Ok(true)));
            Layers::of(s.board, s.parts).unwrap().board.unwrap().without };
        assert_eq!([model(Some("lettering")), model(Some("silkscreen")), model(Some("sth")), model(None)], [LeftOut::Lettering, LeftOut::Silkscreen, LeftOut::Nothing, LeftOut::Nothing]);
        assert!(LeftOut::Lettering.words().unwrap().contains("lettering") && LeftOut::Silkscreen.words().unwrap().contains("silkscreen") && LeftOut::Nothing.words().is_none());
    }
    /// A STEP's rough first picture: known by the frame's `level`, and its model takes its place with the camera where it was, moved or
    /// not, whatever its own size; a later change of the model fits again as before.
    #[test] fn a_rough_picture_gives_way_to_its_model_under_the_same_camera() {
        let frame = |k: f32, level: Option<u8>| { let t: Vec<_> = cube().into_iter().map(|(t, c)| (t.map(|x| (x as f32 * k) as i32), c)).collect(); let mut f = vec![0xa3 + level.is_some() as u8]; cbor_text(&mut f, "key"); cbor_text(&mut f, "2|lid.step|"); cbor_text(&mut f, "n"); f.push(t.len() as u8); cbor_text(&mut f, "mesh"); cbor_bytes(&mut f, &encode(&t)); if let Some(l) = level { cbor_text(&mut f, "level"); f.push(l) } f };
        let model = |f: &[u8]| { let Some(SolidFrame::Model(_, m)) = parse_frame(f) else { panic!() }; m };
        let (rough, whole, changed) = (model(&frame(1.0, Some(0))), model(&frame(1.1, None)), model(&frame(2.0, None)));
        assert!(rough.rough && !whole.rough && !model(&frame(1.0, Some(1))).rough);
        for moved in [false, true] {
            let mut core = super::SolidCore::new(); let show = |core: &mut super::SolidCore, m: &std::sync::Arc<Mesh>| core.apply_scene("2|lid.step|".into(), Layers::of(Some(m.clone()), vec![]).map(std::sync::Arc::new), true, true, 0, 0, 0, (800.0, 600.0));
            show(&mut core, &rough); assert!(super::is_rough(&core.mesh));
            if moved { core.cam.as_mut().unwrap().orbit(40.0, 10.0); core.touched = true }
            let was = format!("{:?}", core.cam); let r = show(&mut core, &whole);
            assert!(r.should_render && !super::is_rough(&core.mesh)); assert_eq!(format!("{:?}", core.cam), was, "the camera stays");
            show(&mut core, &changed); assert_eq!(format!("{:?}", core.cam) == was, moved);
        }
        assert!(super::note_words(&format!("Model conversion failed{}", super::ROUGH_SHOWN)).contains("rough picture"));
    }
    #[test] fn a_click_picks_the_part_under_it_by_the_frames_references_and_the_probed_part_is_lit() {
        // one model (a 10 mm cube) at two instances 30 mm apart, named by the frame's `refs`
        let mut f = part_frame("2|b|", &cube(), &[ID, [1.0, 0.0, 0.0, 3000.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]], 2);
        f[0] = 0xa7; cbor_text(&mut f, "refs"); f.push(0x82); cbor_text(&mut f, "R1"); cbor_text(&mut f, "U2");
        let Some(SolidFrame::Part(_, part, _)) = parse_frame(&f) else { panic!() };
        assert_eq!(part.refs, vec!["R1".to_string(), "U2".to_string()]);
        // (a list that is not one an instance names nothing)
        let mut g = part_frame("2|b|", &cube(), &[ID], 1); g[0] = 0xa7; cbor_text(&mut g, "refs"); g.push(0x82); cbor_text(&mut g, "R1"); cbor_text(&mut g, "U2");
        let Some(SolidFrame::Part(_, lone, _)) = parse_frame(&g) else { panic!() }; assert!(lone.refs.is_empty());
        // the board: a slab under the first instance and one off to the side
        let m = mesh(); let board = { let mut b = (*at(&m, [0.0, 0.0, -20.0])).clone(); let side = at(&m, [60.0, 0.0, -20.0]); b.tris.extend_from_slice(&side.tris); b.normals.extend_from_slice(&side.normals); b.colors.extend_from_slice(&side.colors); b.center = [35.0, -5.0, -15.0]; b.radius = 60.0; Arc::new(b) };
        let l = Layers::of(Some(board.clone()), vec![part]).unwrap();
        assert!(has_refs(&l) && !has_refs(&Layers::of(None, vec![lone]).unwrap()), "only a model that names its parts is picked on");
        let down = [0.0, 0.0, -1.0];
        assert_eq!(pick(&l, [5.0, -5.0, 100.0], down), Some("R1".into()), "the part, though the board is under it");
        assert_eq!(pick(&l, [35.0, -5.0, 100.0], down), Some("U2".into()), "the second instance of the same model is its own part");
        assert_eq!(pick(&l, [65.0, -5.0, 100.0], down), Some(String::new()), "the board itself: no part");
        assert_eq!(pick(&l, [20.0, -5.0, 100.0], down), None, "nothing at all");
        assert_eq!(pick(&l, [5.0, -5.0, 100.0], [0.0, 0.0, 1.0]), None, "what is behind the eye is not picked");
        // the ray of a pointer: the middle of the panel looks along the camera, a corner off towards it
        let cam = Camera::fit_to(l.center, l.radius, 1.5);
        let (eye, mid) = cam.ray(0.0, 0.0, 1.5); assert_eq!(eye, cam.eye()); assert!(dot(mid, cam.fwd) > 0.9999);
        let (_, corner) = cam.ray(1.0, 1.0, 1.5); assert!(dot(corner, cam.right) > 0.0 && dot(corner, cam.up) > 0.0 && dot(corner, cam.right) > dot(corner, cam.up), "{corner:?}");
        // the probed part lit: its instance's triangles only, the other layers shared
        assert!(same_part("U2", "U2") && same_part("U2A", "U2") && !same_part("U2", "U21") && !same_part("", "") && !same_part("U2", ""));
        let lit = lit_layers(&l, "U2A").unwrap(); let (was, now) = (&l.parts[0], &lit.parts[0]); let per = was.tris.len() / 2;
        assert!(Arc::ptr_eq(lit.board.as_ref().unwrap(), &board) && !Arc::ptr_eq(was, now));
        assert_eq!(now.colors[..per], was.colors[..per], "R1 as it was");
        assert!((per..2 * per).all(|i| now.colors[i] == lit_color(was.colors[i]) && now.colors[i] != was.colors[i]), "U2 lit");
        assert_eq!((now.tris.len(), &now.refs), (was.tris.len(), &was.refs));
        assert!(lit_layers(&l, "R9").is_none() && lit_layers(&l, "").is_none(), "a part the model has not: the model as it is");
        assert_eq!(lit_color(0x80_102030) >> 24, 0x80, "a translucent triangle stays translucent");
    }
    fn dummy_layers() -> std::sync::Arc<super::Layers> {
        std::sync::Arc::new(super::Layers::of(Some(std::sync::Arc::new(mesh())), vec![]).unwrap())
    }
    fn dummy_img(w: usize, h: usize) -> std::sync::Arc<gpui::RenderImage> {
        super::to_image(vec![0x7fu8; w * h * 4], w, h).unwrap()
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn a_model_requests_one_picture_per_display_scale_change() {
        let mut command = crate::screens::size_matrix::child("viewers::solid::tests::moving_the_model_between_screens", &crate::tmp::dir("model-screens"));
        let out = command.env("BACKPLANE_SOLID_RENDERER", "cpu").output().unwrap();
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "a_model_requests_one_picture_per_display_scale_change runs it with its own headless display"]
    fn moving_the_model_between_screens() {
        use gpui::{AppContext, Application, Bounds, WindowBounds, WindowOptions, point, size, px};
        gpui::enable_headless_windows();
        Application::headless().with_assets(crate::art::Assets).run(move |cx| {
            crate::art::load_fonts(cx);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(400.), px(300.)));
            let handle = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, |_, cx| {
                cx.new(|cx| {
                    let mut page = super::SolidPage::new(cx);
                    page.core.apply_scene("2|/proj|".into(), Some(dummy_layers()), true, true, 0, 0, 0, (400., 300.));
                    page.inline_controls = false;
                    page
                })
            }).unwrap();
            let mut prev = 0;
            let mut got = vec![];
            for sf in [1., 1.5, 1., 2., 2., 1.25, 1.75, 1.] {
                gpui::set_headless_scale(sf);
                gpui::AnyWindowHandle::from(handle).update(cx, |_, w, cx| {
                    w.bounds_changed(cx);
                    for _ in 0..8 { w.refresh(); w.draw(cx).clear(); }
                }).unwrap();
                handle.update(cx, |page, _, _| {
                    let n = page.core.latest;
                    got.push((page.core.asked, n-prev));
                    prev = n;
                }).unwrap();
            }
            assert_eq!(got, vec![((400,300),1),((600,450),1),((400,300),1),((800,600),1),((800,600),0),((500,375),1),((700,525),1),((400,300),1)]);
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
    #[test]
    fn only_a_settled_unchanged_whole_model_keeps_its_pixels() {
        let mut core = super::SolidCore::new();
        let model = dummy_layers();
        let show = |c: &mut super::SolidCore, m| {
            c.apply_scene("2|demo".into(), Some(m), true, true, 0, 0, 0, (80., 60.)).should_render
        };
        assert!(show(&mut core, model.clone()));
        let (key, _, _, rev, w, h) = core.prepare_render((80., 60., 1.), false, 1.).unwrap();
        core.latest = 1;
        assert!(core.apply_image(1, key, rev, dummy_img(w, h), w, h));
        assert!(!show(&mut core, model.clone()));
        core.bump_view();
        assert!(show(&mut core, model));
        core.latest = 2;
        assert!(core.apply_image(2, core.key.clone(), core.view_rev, dummy_img(w, h), w, h));
        assert!(show(&mut core, dummy_layers()));
    }
    #[test] fn a_cached_board_waits_for_a_visible_fallback_viewport() {
        let mut core = super::SolidCore::new();
        core.apply_scene("2|/proj|".into(), Some(dummy_layers()), true, true, 0, 0, 0, (0.0, 0.0));
        assert!(core.prepare_render((0.0, 0.0, 1.0), false, 1.0).is_none());
        let (_, _, _, _, w, h) = core.prepare_render((400.0, 300.0, 2.0), false, 1.0).unwrap();
        assert_eq!((w, h), (800, 600));
    }
    #[test] fn source_switch_to_meshless_parts_header_clears_old_mesh_and_never_submits_it() {
        let board = "2|/proj|";
        let mech = "2|/proj|/proj/mech/bracket.step";
        let mut core = super::SolidCore::new();
        // 1. Paint source A (board).
        let res = core.apply_scene(board.into(), Some(dummy_layers()), true, true, 0, 0, 0, (600.0, 800.0));
        assert!(res.should_render);
        let (rk, _, _, rev, w, h) = core.prepare_render((600.0, 800.0, 1.0), false, 1.0).unwrap();
        assert_eq!((rk.as_str(), w, h), (board, 600, 800));
        core.latest = 1;
        assert!(core.apply_image(1, board.into(), rev, dummy_img(w, h), w, h));
        assert!(core.image.is_some() && core.image_key == board);
        // 2. Switch to source B via a mesh-less Parts header before B's first Part arrives.
        let res_b = core.apply_scene(mech.into(), None, false, true, 0, 0, 4, (600.0, 800.0));
        assert!(!res_b.should_render);
        assert_eq!(core.key, mech);
        assert!(core.mesh.is_none(), "old mesh must be cleared on source switch");
        assert!(core.cam.is_none(), "old camera must be cleared on source switch");
        assert!(core.image.is_none() && core.image_key.is_empty(), "old image must be cleared");
        // 3. Attempting to submit a render before B's first part arrives must produce nothing (never submit A under B).
        assert!(core.prepare_render((600.0, 800.0, 1.0), false, 1.0).is_none());
        // 4. Late image for A is rejected even with a fresh ticket.
        assert!(!core.apply_image(2, board.into(), rev, dummy_img(w, h), w, h));
        assert!(core.image.is_none());
    }
    #[test] fn cbor_overflows_and_truncated_headers_return_none_without_panicking() {
        // major=1 (negative int) with n = 2^63 (0x8000_0000_0000_0000): previously panicked on `-1 - (n as i64)`
        let mut neg_overflow = vec![0xa1];
        cbor_text(&mut neg_overflow, "n");
        neg_overflow.push(0x3b);
        neg_overflow.extend(0x8000_0000_0000_0000u64.to_be_bytes());
        assert!(super::read_frame(&neg_overflow).is_none());
        assert!(parse_frame(&neg_overflow).is_none());
        // major=2 (bytes) with length u64::MAX
        let mut huge_bytes = vec![0xa1];
        cbor_text(&mut huge_bytes, "mesh");
        huge_bytes.push(0x5b);
        huge_bytes.extend(u64::MAX.to_be_bytes());
        assert!(super::read_frame(&huge_bytes).is_none());
        assert!(parse_frame(&huge_bytes).is_none());
        // peek_key_str skips over arbitrary values and returns the borrowed key
        let pf = parts_frame("2|/proj|", 7);
        assert_eq!(super::peek_key_str(&pf), Some("2|/proj|"));
        assert_eq!(parse_frame(&pf), Some(SolidFrame::Parts("2|/proj|".into(), 7)));
    }
    #[test] fn camera_zoom_sizing_and_face_ids_reject_non_finite_and_overflow() {
        assert_eq!(wheel_zoom(Some(f32::NAN), 0.0, false), 1.0);
        assert_eq!(wheel_zoom(None, f32::NAN, true), 1.0);
        assert!(super::draft_scale(f32::NAN, 20.0).is_finite());
        assert!(super::draft_scale(0.5, f64::NAN).is_finite());
        assert!(super::fade_at(f32::NAN).is_finite());
        assert!(super::target_px(f32::NAN, 100.0, 1.0, false, 1.0).is_none());
        assert!(super::target_px(100.0, f32::INFINITY, 1.0, false, 1.0).is_none());
        let huge = super::target_px(1e20, 1e20, 2.0, true, f32::NAN).unwrap();
        assert!(huge.0 > 0 && huge.1 > 0 && huge.0.saturating_mul(huge.1) <= super::MAX_PIXELS);
        assert!(super::to_image(Vec::new(), 0, 0).is_none());
        assert_eq!(super::face_ids(&[0xff, 0xff, 0xff, 0xff, 0x0f], 6), None);
        let m = mesh();
        let mut cam = Camera::fitted(&m);
        let before = cam;
        cam.orbit(f32::NAN, 5.0);
        cam.roll(f32::INFINITY);
        cam.pan(f32::NAN, 0.0, 100.0);
        assert_eq!(cam, before);
        cam.zoom_by(1.5, f32::NAN, f32::INFINITY, f32::NAN);
        assert!(cam.dist.is_finite() && cam.target.iter().all(|v| v.is_finite()));
        // huge finite affine that overflows vertex coords to Inf must error cleanly
        let tris = cube();
        let bytes = encode(&tris);
        let mut at_bytes = Vec::with_capacity(48);
        for v in [1e38f32, 0.0, 0.0, 0.0, 0.0, 1e38, 0.0, 0.0, 0.0, 0.0, 1e38, 0.0] { at_bytes.extend(v.to_le_bytes()); }
        assert!(super::decode_part_faces(tris.len(), &bytes, &at_bytes, &[]).is_err());
    }
    #[test] fn a_view_inside_the_refined_region_asks_again_only_when_much_closer() {
        let had = ([0.0; 3], 8.0);
        use super::covers; assert!(covers(had, ([1.0, 0.0, 0.0], 4.0)) && !covers(had, ([5.0, 0.0, 0.0], 4.0)) && !covers(had, ([0.0; 3], 2.0)) && !covers(had, ([0.0; 3], 9.0)));
    }
    #[test] fn instanced_part_normals_match_direct_smooth_normals_across_rotations_and_mirror() {
        let mut d = Vec::new();
        let mut push_u = |mut z: u32| { while z >= 128 { d.push((z & 127) as u8 | 128); z >>= 7 } d.push(z as u8) };
        let zig = |v: i32| ((v << 1) ^ (v >> 31)) as u32;
        // Two smooth-angled triangles sharing an edge (a curved ridge)
        let raw_tris = [
            [[0, 0, 0], [100, 0, 0], [50, 80, 20]],
            [[100, 0, 0], [180, 20, 30], [50, 80, 20]],
        ];
        let (mut prev_c, mut prev_p) = (0u32, [0i32; 3]);
        for t in &raw_tris {
            push_u(0x0080a0c0 ^ prev_c); prev_c = 0x0080a0c0;
            for p in t {
                for a in 0..3 { push_u(zig(p[a] - prev_p[a])); prev_p[a] = p[a]; }
            }
        }
        // 3 instances: identity + translation, 90-deg Z rotation + 2x scale, bottom-side mirrored
        let mats: [[f32; 12]; 3] = [
            [1.0, 0.0, 0.0, 1000.0, 0.0, 1.0, 0.0, 500.0, 0.0, 0.0, 1.0, 160.0],
            [0.0, -2.0, 0.0, 4000.0, 2.0, 0.0, 0.0, 1000.0, 0.0, 0.0, 2.0, 160.0],
            [1.0, 0.0, 0.0, 8000.0, 0.0, -1.0, 0.0, 2000.0, 0.0, 0.0, -1.0, -10.0],
        ];
        let mut at = Vec::new();
        for m in &mats { for v in m { at.extend_from_slice(&v.to_le_bytes()); } }
        let fast = super::decode_part_faces(raw_tris.len(), &d, &at, &[]).unwrap();
        // Compare against decoding each single instance independently (which runs full smooth_normals_in).
        for (idx, m) in mats.iter().enumerate() {
            let mut one_at = Vec::new();
            for v in m { one_at.extend_from_slice(&v.to_le_bytes()); }
            let single = super::decode_part_faces(raw_tris.len(), &d, &one_at, &[]).unwrap();
            for ti in 0..raw_tris.len() {
                let got = fast.normals[idx * raw_tris.len() + ti];
                let want = single.normals[ti];
                for c in 0..9 {
                    assert!((got[c] - want[c]).abs() < 1e-4, "inst {idx} tri {ti} comp {c}: got {} want {}", got[c], want[c]);
                }
            }
        }
    }
    #[cfg(any(target_os = "linux", target_os = "windows"))] #[test] fn gpu_and_cpu_agree() {
        let Some(mut g) = super::super::solid_gpu::Gpu::for_device(0, true) else { eprintln!("no GPU here: skipped"); return };
        let m = std::sync::Arc::new(mesh()); let (w, h) = (96, 64); let c = Camera::fitted(&m);
        let (a, b) = (g.render(&m, &c, w, h).expect("a picture"), render(&m, &c, w, h, 3, ALIVE).unwrap());
        // inside the model, away from edges where the two anti-alias differently: within a couple of levels of each other in every channel
        let mut worst = 0; let mut seen = 0;
        for y in 1..h - 1 { for x in 1..w - 1 { let i = (y * w + x) * 4;
            let flat = |p: &[u8]| [-(w as isize) * 4, -4, 4, w as isize * 4].iter().all(|d| (0..3).all(|k| (p[(i as isize + d) as usize + k] as i32 - p[i + k] as i32).abs() < 3));
            if !flat(&b) { continue } seen += 1;
            for k in 0..3 { worst = worst.max((a[i + k] as i32 - b[i + k] as i32).abs()); }
        } }
        assert!(seen > 1000 && worst <= 4, "{seen} flat pixels, worst difference {worst}");
    }
}
