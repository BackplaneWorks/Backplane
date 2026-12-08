//! The 3D page's software renderer, for a machine without a usable GPU (solid_gpu.rs draws the same picture on one). Three things make it fast and clean:
//!   * smooth vertex normals, welded by position and creased by angle (`smooth_normals`), so a curved part shades as a curve, not as facets;
//!   * a tiled, deferred rasterizer: triangles are projected once on all cores, binned into 48 px tiles, each tile is drawn by one core into a
//!     visibility buffer (depth + triangle id), and only the visible pixels are lit, once each (no overdraw shading);
//!   * watertight edges: vertices are snapped to 1/16 pixel and tested with exact integer edge functions and the top-left rule, so no pixel is
//!     lost or drawn twice along a shared edge (no pinholes, no cracks), and supersampling (`ss` x `ss` samples a pixel) smooths the outlines.
//! A colour is 0xTTRRGGBB in linear light (TT transparency): the wire's meaning, what the phones light too. sRGB is applied once, on the way out (`to_srgb`).
use super::solid::{Camera, Mesh, FOV};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// The page's background: a vertical gradient between two sRGB colours (docs/VIEWER-BACKGROUND.md), top to bottom.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Backdrop { pub top: [u8; 3], pub bottom: [u8; 3] }
static CURRENT: Mutex<Backdrop> = Mutex::new(Backdrop::DARK);
impl Backdrop {
    /// The backdrop the window drew its last frame with, for what is shown before a picture exists (the loading card).
    pub fn current() -> Backdrop { *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) }
    pub fn make_current(self) { *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = self; }
    pub const LIGHT: Backdrop = Backdrop { top: [0xf5, 0xf6, 0xf8], bottom: [0xe1, 0xe4, 0xe9] };
    pub const DARK: Backdrop = Backdrop { top: [0x4d, 0x53, 0x5e], bottom: [0x35, 0x3a, 0x43] };
    /// What a setting resolves to: `mode` auto (the theme), light, dark or custom (`rgb` 0xRRGGBB, its bottom 12% darker).
    pub fn resolve(mode: &str, rgb: u32, light_theme: bool) -> Backdrop {
        match mode {
            "light" => Backdrop::LIGHT, "dark" => Backdrop::DARK,
            "custom" => { let c = [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]; Backdrop { top: c, bottom: c.map(|v| (v as f32 * 0.88).round() as u8) } }
            _ => if light_theme { Backdrop::LIGHT } else { Backdrop::DARK },
        }
    }
    /// Both ends in linear light (red, green, blue), the space the picture is mixed in.
    pub fn linear(&self) -> ([f32; 3], [f32; 3]) { (self.top.map(to_linear), self.bottom.map(to_linear)) }
    /// The colour (RGB, sRGB bytes) at `t` from the top (0) to the bottom (1), mixed in linear light as the renderers do.
    pub fn at(&self, t: f32) -> [u8; 3] { let (a, b) = self.linear(); std::array::from_fn(|i| to_srgb(a[i] + (b[i] - a[i]) * t)) }
}
const TILE: i32 = 48; // divisible by 1, 2 and 3: a tile is a whole number of output pixels at any supersampling
/// two faces smooth into one surface when their normals are within about 55 degrees (a hexagon's 60 stays sharp, a circle's 45 steps blend)
const CREASE_COS: f32 = 0.574;

type V3 = [f32; 3];
fn dot(a: V3, b: V3) -> f32 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn cross(a: V3, b: V3) -> V3 { [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]] }
fn sub(a: V3, b: V3) -> V3 { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn norm(a: V3) -> V3 { let l = dot(a, a).sqrt(); if l > 1e-20 { [a[0] / l, a[1] / l, a[2] / l] } else { [0.0, 0.0, 1.0] } }

// ---- smooth normals ---------------------------------------------------------------------------------------------------
#[derive(Default)] struct Fx(u64);
impl Hasher for Fx {
    fn finish(&self) -> u64 { self.0 }
    fn write(&mut self, bytes: &[u8]) { for b in bytes { self.write_u64(*b as u64) } }
    fn write_i32(&mut self, v: i32) { self.write_u64(v as u32 as u64) }
    fn write_u64(&mut self, v: u64) { self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95); }
}

/// A normal for each corner of each triangle. `keys` is the integer position of each corner (3 a triangle, in order): corners with the same
/// key are one vertex. A corner's normal is the angle-weighted mean of the faces around its vertex that lie within the crease angle of its own face.
pub fn smooth_normals(tris: &[[f32; 9]], keys: &[[i32; 3]]) -> Vec<[f32; 9]> { smooth_normals_in(tris, keys, None) }
/// `smooth_normals` with each triangle's B-rep face (a STEP's, from the hub's `faces`): a corner then blends the triangles of its own face
/// only, whatever their angle, so a curve is smooth and every real edge crisp, a shallow chamfer's too. None: the angle decides (CREASE_COS).
pub fn smooth_normals_in(tris: &[[f32; 9]], keys: &[[i32; 3]], faces: Option<&[u32]>) -> Vec<[f32; 9]> {
    let n = tris.len().min(keys.len() / 3);
    let mut out = vec![[0f32; 9]; tris.len()];
    if n == 0 { return out }
    let faces = faces.filter(|f| f.len() >= n);
    let mut ids: HashMap<[i32; 3], u32, BuildHasherDefault<Fx>> = HashMap::with_capacity_and_hasher(n * 3 / 2 + 16, Default::default());
    let vid: Vec<u32> = keys[..n * 3].iter().map(|k| { let next = ids.len() as u32; *ids.entry(*k).or_insert(next) }).collect();
    let nv = ids.len(); drop(ids);
    let threads = std::thread::available_parallelism().map_or(4, |t| t.get()).min(8);
    const PAR_TRIS: usize = 8_192;

    // 1. Face normals and corner angles (parallelized for large meshes; each triangle is independent).
    let (face, ang) = if n >= PAR_TRIS && threads > 1 {
        let mut face = vec![[0f32; 3]; n];
        let mut ang = vec![0f32; n * 3];
        let chunk = n.div_ceil(threads);
        std::thread::scope(|sc| {
            let mut face_chunks = face.chunks_mut(chunk);
            let mut ang_chunks = ang.chunks_mut(chunk * 3);
            let mut tri_chunks = tris[..n].chunks(chunk);
            while let (Some(fc), Some(ac), Some(tc)) = (face_chunks.next(), ang_chunks.next(), tri_chunks.next()) {
                sc.spawn(move || {
                    for (idx, t) in tc.iter().enumerate() {
                        let p = [[t[0], t[1], t[2]], [t[3], t[4], t[5]], [t[6], t[7], t[8]]];
                        let c = cross(sub(p[1], p[0]), sub(p[2], p[0]));
                        let c2 = dot(c, c);
                        let area2 = if c2 > 1e-24 { c2.sqrt() } else { 0.0 };
                        fc[idx] = if area2 > 0.0 { [c[0] / area2, c[1] / area2, c[2] / area2] } else { [0.0; 3] };
                        for k in 0..3 {
                            let (e1, e2) = (sub(p[(k + 1) % 3], p[k]), sub(p[(k + 2) % 3], p[k]));
                            ac[idx * 3 + k] = area2.atan2(dot(e1, e2));
                        }
                    }
                });
            }
        });
        (face, ang)
    } else {
        let mut face = Vec::with_capacity(n); let mut ang = Vec::with_capacity(n * 3);
        for t in &tris[..n] {
            let p = [[t[0], t[1], t[2]], [t[3], t[4], t[5]], [t[6], t[7], t[8]]];
            let c = cross(sub(p[1], p[0]), sub(p[2], p[0]));
            let c2 = dot(c, c);
            let area2 = if c2 > 1e-24 { c2.sqrt() } else { 0.0 };
            face.push(if area2 > 0.0 { [c[0] / area2, c[1] / area2, c[2] / area2] } else { [0.0; 3] });
            for k in 0..3 {
                let (e1, e2) = (sub(p[(k + 1) % 3], p[k]), sub(p[(k + 2) % 3], p[k]));
                ang.push(area2.atan2(dot(e1, e2)));
            }
        }
        (face, ang)
    };

    // 2. Corners around each vertex (CSR)
    let mut start = vec![0u32; nv + 1];
    for v in &vid { start[*v as usize + 1] += 1; }
    for i in 0..nv { start[i + 1] += start[i]; }
    let mut fill = start.clone(); let mut around = vec![0u32; vid.len()];
    for (c, v) in vid.iter().enumerate() { let at = &mut fill[*v as usize]; around[*at as usize] = c as u32; *at += 1; }

    // 3. Per-corner angle-weighted normal blending (parallelized for large meshes).
    let blend_range = |base_t: usize, dst: &mut [[f32; 9]]| {
        for (rel_t, slot) in dst.iter_mut().enumerate() {
            let t = base_t + rel_t;
            let own = face[t];
            let own_ok = dot(own, own) > 0.0;
            for k in 0..3 {
                let c = t * 3 + k;
                let v = vid[c] as usize;
                let list = &around[start[v] as usize..start[v + 1] as usize];
                let mut acc = [0f32; 3];
                if list.len() <= 64 && own_ok {
                    for &d in list {
                        let d = d as usize;
                        let dt = d / 3;
                        let f = face[dt];
                        let blend = match faces { Some(g) => g[dt] == g[t], None => dot(f, own) >= CREASE_COS };
                        if blend { let w = ang[d]; acc[0] += f[0] * w; acc[1] += f[1] * w; acc[2] += f[2] * w; }
                    }
                }
                let nrm = if dot(acc, acc) > 1e-20 { norm(acc) } else { own };
                slot[3 * k..3 * k + 3].copy_from_slice(&nrm);
            }
        }
    };
    if n >= PAR_TRIS && threads > 1 {
        let chunk = n.div_ceil(threads);
        std::thread::scope(|sc| {
            let blend_ref = &blend_range;
            for (ci, dst) in out[..n].chunks_mut(chunk).enumerate() {
                let base_t = ci * chunk;
                sc.spawn(move || blend_ref(base_t, dst));
            }
        });
    } else {
        blend_range(0, &mut out[..n]);
    }
    out
}

// ---- projection ---------------------------------------------------------------------------------------------------------
/// A screen triangle: vertices in 1/16 pixel, wound so every edge function is positive inside; 1/z at the vertices; camera-space unit normals
/// (i16 fixed point); its colour; the pixel box it can touch.
#[derive(Clone, Copy)]
struct Setup { v: [[i32; 2]; 3], iz: [f32; 3], n: [[i16; 3]; 3], color: u32, fade: f32, bx0: i32, by0: i32, bx1: i32, by1: i32 }
struct Geo { eye: V3, right: V3, up: V3, fwd: V3, near: f32, cx: f32, cy: f32, scale: f32, w: i32, h: i32 }
const SUB: f32 = 16.0;
fn floor_div(a: i64, b: i64) -> i64 { a.div_euclid(b) }
fn ceil_div(a: i64, b: i64) -> i64 { -((-a).div_euclid(b)) }

fn quant(n: V3) -> [i16; 3] { let n = norm(n); [(n[0] * 32767.0).round() as i16, (n[1] * 32767.0).round() as i16, (n[2] * 32767.0).round() as i16] }

fn emit(g: &Geo, p: [(V3, V3); 3], color: u32, fade: f32, out: &mut Vec<Setup>) {
    let mut s = [[0f32; 2]; 3]; let mut iz = [0f32; 3];
    for k in 0..3 { let z = p[k].0[2]; iz[k] = 1.0 / z; s[k] = [g.cx + p[k].0[0] * iz[k] * g.scale, g.cy - p[k].0[1] * iz[k] * g.scale]; }
    let (minx, maxx) = (s[0][0].min(s[1][0]).min(s[2][0]), s[0][0].max(s[1][0]).max(s[2][0]));
    let (miny, maxy) = (s[0][1].min(s[1][1]).min(s[2][1]), s[0][1].max(s[1][1]).max(s[2][1]));
    if !(maxx >= 0.0 && minx <= g.w as f32 && maxy >= 0.0 && miny <= g.h as f32) { return } // also false for NaN
    let lim = 4.0e6;
    let q = |v: [f32; 2]| [(v[0].clamp(-lim, lim) * SUB).round() as i32, (v[1].clamp(-lim, lim) * SUB).round() as i32];
    let mut v = [q(s[0]), q(s[1]), q(s[2])];
    let (n0, mut n1, mut n2) = (quant(p[0].1), quant(p[1].1), quant(p[2].1));
    let (mut z1, mut z2) = (iz[1], iz[2]);
    let area = (v[1][0] - v[0][0]) as i64 * (v[2][1] - v[0][1]) as i64 - (v[1][1] - v[0][1]) as i64 * (v[2][0] - v[0][0]) as i64;
    if area == 0 { return }
    if area < 0 { v.swap(1, 2); std::mem::swap(&mut n1, &mut n2); std::mem::swap(&mut z1, &mut z2); }
    let (mnx, mxx) = (v[0][0].min(v[1][0]).min(v[2][0]) as i64, v[0][0].max(v[1][0]).max(v[2][0]) as i64);
    let (mny, mxy) = (v[0][1].min(v[1][1]).min(v[2][1]) as i64, v[0][1].max(v[1][1]).max(v[2][1]) as i64);
    // pixel centres 16x + 8 inside [min, max]
    let (bx0, bx1) = (ceil_div(mnx - 8, 16).max(0), floor_div(mxx - 8, 16).min(g.w as i64 - 1));
    let (by0, by1) = (ceil_div(mny - 8, 16).max(0), floor_div(mxy - 8, 16).min(g.h as i64 - 1));
    if bx0 > bx1 || by0 > by1 { return }
    out.push(Setup { v, iz: [iz[0], z1, z2], n: [n0, n1, n2], color, fade, bx0: bx0 as i32, by0: by0 as i32, bx1: bx1 as i32, by1: by1 as i32 });
}

/// A triangle's fade (0..1): its group's in `fades`, 1 for the board (group 0) and for a mesh without groups.
pub fn fade_of(mesh: &Mesh, fades: &[f32], i: usize) -> f32 {
    match mesh.groups.get(i) {
        Some(&g) if g > 0 => { let f = fades.get(g as usize).copied().unwrap_or(1.0); if f.is_finite() { f.clamp(0.0, 1.0) } else { 1.0 } }
        _ => 1.0,
    }
}
fn project(mesh: &Mesh, fades: &[f32], lo: usize, hi: usize, g: &Geo, out: &mut Vec<Setup>) {
    for i in lo..hi {
        let (t, nm, color) = (&mesh.tris[i], &mesh.normals[i], mesh.colors[i]);
        let fade = fade_of(mesh, fades, i);
        if fade <= 0.0 { continue } // a part that has only just arrived: not there yet
        let mut pv = [([0f32; 3], [0f32; 3]); 3];
        for k in 0..3 {
            let d = sub([t[3 * k], t[3 * k + 1], t[3 * k + 2]], g.eye);
            let n = [nm[3 * k], nm[3 * k + 1], nm[3 * k + 2]];
            pv[k] = ([dot(d, g.right), dot(d, g.up), dot(d, g.fwd)], [dot(n, g.right), dot(n, g.up), dot(n, g.fwd)]);
        }
        if pv.iter().all(|p| p.0[2] >= g.near) { emit(g, pv, color, fade, out); continue }
        // clip against z >= near: 0, 1 or 2 triangles
        let mut poly = [([0f32; 3], [0f32; 3]); 4]; let mut m = 0;
        for k in 0..3 {
            let (p, q) = (pv[k], pv[(k + 1) % 3]);
            let (pin, qin) = (p.0[2] >= g.near, q.0[2] >= g.near);
            if pin { poly[m] = p; m += 1; }
            if pin != qin {
                let s = (g.near - p.0[2]) / (q.0[2] - p.0[2]);
                let l = |a: V3, b: V3| [a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s, a[2] + (b[2] - a[2]) * s];
                let mut pos = l(p.0, q.0); pos[2] = g.near;
                poly[m] = (pos, l(p.1, q.1)); m += 1;
            }
        }
        for k in 1..m.saturating_sub(1) { emit(g, [poly[0], poly[k], poly[k + 1]], color, fade, out); }
    }
}

// ---- lighting -----------------------------------------------------------------------------------------------------------
/// The material model of solid.wgsl, in camera space (x right, y up, z forward): the test `gpu_and_cpu_agree` holds the two together.
struct Light { key: V3, fill: V3, rim: V3, sky_key: V3, sky_fill: V3, sky_lower: V3, top: [f32; 3], bottom: [f32; 3], rows: f32 }
impl Light { fn bg(&self, y: f32) -> [f32; 3] { let t = y / self.rows; std::array::from_fn(|i| self.top[i] + (self.bottom[i] - self.top[i]) * t) } }
/// An sRGB byte as linear light.
pub fn to_linear(c: u8) -> f32 { let v = c as f32 / 255.0; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } }
/// Linear light as an sRGB byte, through a table: this runs for every pixel.
pub fn to_srgb(x: f32) -> u8 {
    static TABLE: OnceLock<Vec<u8>> = OnceLock::new();
    let t = TABLE.get_or_init(|| (0..4096).map(|i| { let l = i as f32 / 4095.0; let e = if l <= 0.0031308 { 12.92 * l } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 }; (e * 255.0 + 0.5) as u8 }).collect());
    if x.is_nan() || x <= 0.0 { return 0 }
    if x >= 1.0 { return 255 }
    t[(x * 4095.0 + 0.5) as usize]
}
/// A wire colour's red, green, blue: the bytes are light already, nothing to decode.
fn albedo(c: u32) -> [f32; 3] { [((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0] }
/// Roughness, metalness, coat, guessed from a colour: the wire carries no more.
fn estimate(c: [f32; 3]) -> [f32; 3] {
    let (hi, lo) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    if hi < 0.12 && hi - lo < (hi * 0.45).max(0.015) { return [0.52, 0.0, 0.18] }
    if lo > 0.85 { return [0.72, 0.0, 0.06] }
    if c[0] > 0.18 && c[1] > c[0] * 0.50 && c[1] < c[0] * 1.02 && c[2] < c[1] * 0.50 { return [0.16, 0.96, 0.0] }
    if c[0] > 0.22 && c[1] > c[0] * 0.22 && c[1] <= c[0] * 0.50 && c[2] < c[1] * 0.50 { return [0.20, 0.94, 0.0] }
    if hi - lo < hi * 0.16 && lo > 0.18 && hi < 0.9 { return [0.22, 0.90, 0.0] }
    if c[0] > c[2] * 1.25 && c[1] > c[2] * 1.12 && c[0] > 0.06 { return [0.76, 0.0, 0.0] }
    if hi - lo > (hi * 0.28).max(0.015) { return [0.32, 0.0, 0.45] }
    [0.55, 0.0, 0.0]
}
fn mix(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }
fn smoothstep(a: f32, b: f32, x: f32) -> f32 { let t = ((x - a) / (b - a)).clamp(0.0, 1.0); t * t * (3.0 - 2.0 * t) }
fn fresnel(f0: [f32; 3], h: f32) -> [f32; 3] { let k = (1.0 - h).powi(5); [f0[0] + (1.0 - f0[0]) * k, f0[1] + (1.0 - f0[1]) * k, f0[2] + (1.0 - f0[2]) * k] }
fn lit(n: V3, v: V3, l: V3, base: [f32; 3], f0: [f32; 3], rough: f32, metal: f32) -> [f32; 3] {
    let h = norm([v[0] + l[0], v[1] + l[1], v[2] + l[2]]);
    let (nl, nv, nh) = (dot(n, l).max(0.0), dot(n, v).max(0.001), dot(n, h).max(0.0));
    let (a2, k) = { let a = rough * rough; (a * a, (rough + 1.0) * (rough + 1.0) / 8.0) };
    let d = nh * nh * (a2 - 1.0) + 1.0;
    let dd = a2 / (std::f32::consts::PI * d * d).max(0.0001);
    let gg = (nl / (nl * (1.0 - k) + k)) * (nv / (nv * (1.0 - k) + k));
    let f = fresnel(f0, dot(v, h).max(0.0));
    let spec = dd * gg / (4.0 * nl * nv).max(0.001);
    std::array::from_fn(|i| (base[i] * (1.0 - metal) * (1.0 - f[i]) / std::f32::consts::PI + f[i] * spec) * nl)
}
fn studio(l: &Light, r: V3, rough: f32, metal: f32) -> [f32; 3] {
    let q = [r[0], r[1], -r[2]];
    let power = mix(180.0, 4.0, rough * rough);
    let strip = smoothstep(0.08, 0.36 + rough * 0.25, q[1]) * (1.0 - smoothstep(0.58 - rough * 0.18, 0.92, q[1]))
        * smoothstep(-0.75, -0.15, q[0]) * (1.0 - smoothstep(0.25, 0.85, q[0]));
    let (key, fill) = (dot(q, l.sky_key).max(0.0).powf(power), dot(q, l.sky_fill).max(0.0).powf(power * 0.55));
    let lower = dot(q, l.sky_lower).max(0.0).powf(mix(18.0, 2.5, rough)) * 0.42;
    let face = q[2].max(0.0).powf(mix(12.0, 2.0, rough)) * 0.52 * mix(0.16, 1.0, metal);
    let baffle = (0.08 + 0.14 * smoothstep(-0.55, 0.10, q[1]) + 0.52 * strip + 0.45 * smoothstep(0.65, 0.92, q[1])) * mix(0.22, 1.0, metal);
    [baffle + 1.75 * key + 0.72 * fill + 0.55 * lower + 0.86 * face, baffle + 1.68 * key + 0.82 * fill + 0.58 * lower + 0.83 * face, baffle + 1.56 * key + 0.96 * fill + 0.62 * lower + 0.78 * face]
}
/// The colour (linear) of a surface point: `n` camera-space unit normal, `ray` the unit direction from the eye to the point, `c` its wire colour.
#[inline]
fn light(l: &Light, n: V3, ray: V3, c: u32) -> [f32; 3] {
    let base = albedo(c);
    let mut m = estimate(base);
    if c >> 24 != 0 && m[0] < 0.74 { m = [0.26, 0.0, 1.0]; } // a translucent coat that is not silk/FR4 is the soldermask: glossy LPI epoxy
    let [rough, metal, coat] = m;
    let v = [-ray[0], -ray[1], -ray[2]];
    let n = if dot(n, v) < 0.0 { [-n[0], -n[1], -n[2]] } else { n }; // two-sided: boards are thin, and a back face shows the same as a front
    let nv = dot(n, v).max(0.0);
    let f0: [f32; 3] = std::array::from_fn(|i| mix(0.04, base[i], metal));
    let amb = (1.0 - metal) * (if rough >= 0.70 { 0.72 } else { 0.30 } + 0.12 * n[1].max(0.0) + 0.06 * (-n[1]).max(0.0));
    let (k, f, rm) = (lit(n, v, l.key, base, f0, rough, metal), lit(n, v, l.fill, base, f0, rough, metal), lit(n, v, l.rim, base, f0, rough, metal));
    let d = 2.0 * dot(n, v); let r = [n[0] * d - v[0], n[1] * d - v[1], n[2] * d - v[2]];
    let (env, fe) = (studio(l, r, rough, metal), fresnel(f0, nv));
    let (gloss, fc) = if coat > 0.0 { (studio(l, r, 0.12, 0.0), fresnel([0.048; 3], nv)) } else { ([0.0; 3], [0.0; 3]) };
    std::array::from_fn(|i| {
        let rgb = base[i] * amb + k[i] * 1.55 + f[i] * 0.85 + rm[i] * 0.38 + env[i] * fe[i] * (1.0 - rough * 0.35) + gloss[i] * fc[i] * coat * 0.95;
        rgb / (1.0 + (rgb - 0.8).max(0.0) * 0.28) // a soft shoulder for highlights
    })
}

// ---- tiles ------------------------------------------------------------------------------------------------------------------
fn draw_tile(tx: i32, ty: i32, ids: &[u32], set: &[Setup], g: &Geo, ss: i32, l: &Light) -> Vec<u8> {
    let (x0t, y0t) = (tx * TILE, ty * TILE);
    let (tw, th) = (TILE.min(g.w - x0t), TILE.min(g.h - y0t));
    let (ow, oh) = ((tw / ss) as usize, (th / ss) as usize);
    // Pure background tile: skip visibility buffers, `acc` allocation, and per-pixel shading
    if ids.is_empty() {
        let mut px = Vec::with_capacity(ow * oh * 4);
        // (summed sample by sample in the order the shaded path sums them, so a bare tile's rows are bit for bit those of the tile beside it)
        let inv = 1.0 / (ss * ss) as f32;
        for oy in 0..oh {
            let mut c = [0f32; 3];
            for sy in 0..ss {
                let bg = l.bg((y0t + oy as i32 * ss + sy) as f32 + 0.5);
                for _ in 0..ss { for a in 0..3 { c[a] += bg[a]; } }
            }
            let pix = if ss == 1 { [to_srgb(c[2]), to_srgb(c[1]), to_srgb(c[0]), 255] } else { [to_srgb(c[2] * inv), to_srgb(c[1] * inv), to_srgb(c[0] * inv), 255] };
            for _ in 0..ow { px.extend_from_slice(&pix); }
        }
        return px;
    }
    const CELLS: usize = (TILE * TILE) as usize;
    let mut zb = [0f32; CELLS]; let mut idb = [u32::MAX; CELLS];
    // Lazily allocate translucent & fading visibility buffers only if this tile actually receives such triangles.
    let mut tz: Option<Box<[f32; CELLS]>> = None; let mut tid: Option<Box<[u32; CELLS]>> = None;
    let mut fz: Option<Box<[f32; CELLS]>> = None; let mut fid: Option<Box<[u32; CELLS]>> = None;
    for &id in ids {
        let s = &set[id as usize]; let clear = s.color >> 24 != 0; let fading = s.fade < 1.0;
        let (bx0, bx1, by0, by1) = (s.bx0.max(x0t), s.bx1.min(x0t + tw - 1), s.by0.max(y0t), s.by1.min(y0t + th - 1));
        if bx0 > bx1 || by0 > by1 { continue }
        let mut e = [0i64; 3]; let mut sx = [0i64; 3]; let mut sy = [0i64; 3];
        let (px, py) = (bx0 as i64 * 16 + 8, by0 as i64 * 16 + 8);
        for k in 0..3 {
            let (a, b) = (s.v[k], s.v[(k + 1) % 3]);
            let (dx, dy) = ((b[0] - a[0]) as i64, (b[1] - a[1]) as i64);
            let own = dy > 0 || (dy == 0 && dx > 0); // a shared edge belongs to exactly one of its two triangles
            e[k] = dx * (py - a[1] as i64) - dy * (px - a[0] as i64) - if own { 0 } else { 1 };
            sx[k] = -dy * 16; sy[k] = dx * 16;
        }
        // 1/z is linear on the screen
        let f = |i: usize, c: usize| s.v[i][c] as f32 / SUB;
        let (ex1, ey1, ex2, ey2) = (f(1, 0) - f(0, 0), f(1, 1) - f(0, 1), f(2, 0) - f(0, 0), f(2, 1) - f(0, 1));
        let (d1, d2) = (s.iz[1] - s.iz[0], s.iz[2] - s.iz[0]);
        let denom = ex1 * ey2 - ex2 * ey1;
        if !denom.is_finite() || denom.abs() < 1e-20 { continue }
        let inv = 1.0 / denom;
        let (gx, gy) = ((d1 * ey2 - d2 * ey1) * inv, (d2 * ex1 - d1 * ex2) * inv);
        let z00 = s.iz[0] + gx * (bx0 as f32 + 0.5 - f(0, 0)) + gy * (by0 as f32 + 0.5 - f(0, 1));
        // Hoist target buffer selection out of the inner pixel loop (fading / clear are constant per triangle).
        let (dz, did): (&mut [f32; CELLS], &mut [u32; CELLS]) = if fading {
            (fz.get_or_insert_with(|| Box::new([0f32; CELLS])), fid.get_or_insert_with(|| Box::new([u32::MAX; CELLS])))
        } else if clear {
            (tz.get_or_insert_with(|| Box::new([0f32; CELLS])), tid.get_or_insert_with(|| Box::new([u32::MAX; CELLS])))
        } else {
            (&mut zb, &mut idb)
        };
        for y in by0..=by1 {
            let dy = (y - by0) as i64; let dyf = (y - by0) as f32;
            let (mut e0, mut e1, mut e2) = (e[0] + sy[0] * dy, e[1] + sy[1] * dy, e[2] + sy[2] * dy);
            let row = ((y - y0t) * TILE) as usize;
            let z_row = z00 + gy * dyf;
            for x in bx0..=bx1 {
                if (e0 | e1 | e2) >= 0 {
                    let z = z_row + gx * (x - bx0) as f32; let i = row + (x - x0t) as usize;
                    if z > dz[i] { dz[i] = z; did[i] = id; }
                }
                e0 += sx[0]; e1 += sx[1]; e2 += sx[2];
            }
        }
    }
    let has_overlay = tid.is_some() || fid.is_some();
    let shade = |x: i32, y: i32, i: usize, row_bg: [f32; 3]| -> [f32; 3] {
        let surface = |id: u32| {
            let s = &set[id as usize];
            let (sxp, syp) = ((x0t + x) as f32 + 0.5, (y0t + y) as f32 + 0.5);
            let (pxs, pys) = (((x0t + x) as i64) * 16 + 8, ((y0t + y) as i64) * 16 + 8);
            let mut w = [0f32; 3];
            for k in 0..3 { // the edge opposite vertex (k + 2) % 3 is edge k
                let (a, b) = (s.v[k], s.v[(k + 1) % 3]);
                let ev = (b[0] - a[0]) as i64 * (pys - a[1] as i64) - (b[1] - a[1]) as i64 * (pxs - a[0] as i64);
                w[(k + 2) % 3] = (ev as f32).max(0.0) * s.iz[(k + 2) % 3];
            }
            let sum = (w[0] + w[1] + w[2]).max(1e-30);
            let mut n = [0f32; 3];
            for k in 0..3 { let f = w[k] / sum / 32767.0; for a in 0..3 { n[a] += s.n[k][a] as f32 * f; } }
            let ray = norm([(sxp - g.cx) / g.scale, -(syp - g.cy) / g.scale, 1.0]);
            light(l, norm(n), ray, s.color)
        };
        let mut c = if idb[i] == u32::MAX { row_bg } else { surface(idb[i]) };
        if has_overlay {
            let ti = tid.as_deref().map_or(u32::MAX, |b| b[i]);
            let tzv = tz.as_deref().map_or(0.0, |b| b[i]);
            let fi = fid.as_deref().map_or(u32::MAX, |b| b[i]);
            let fzv = fz.as_deref().map_or(0.0, |b| b[i]);
            let coat = |c: &mut [f32; 3]| if ti != u32::MAX && tzv > zb[i] {
                let (t, a) = (surface(ti), 1.0 - (set[ti as usize].color >> 24) as f32 / 255.0);
                for k in 0..3 { c[k] += (t[k] - c[k]) * a; }
            };
            let fade = |c: &mut [f32; 3]| if fi != u32::MAX && fzv > zb[i] {
                let s = &set[fi as usize]; let (t, a) = (surface(fi), (1.0 - (s.color >> 24) as f32 / 255.0) * s.fade);
                for k in 0..3 { c[k] += (t[k] - c[k]) * a; }
            };
            // the nearer of the coat and the fading part goes over the other
            if fi != u32::MAX && ti != u32::MAX && tzv > fzv { fade(&mut c); coat(&mut c); } else { coat(&mut c); fade(&mut c); }
        }
        c
    };
    // Draft frames (ss == 1): emit BGRA directly with no `acc` buffer allocation
    if ss == 1 {
        let mut px = Vec::with_capacity(ow * oh * 4);
        for y in 0..th {
            let row_bg = l.bg((y0t + y) as f32 + 0.5);
            let row = (y * TILE) as usize;
            for x in 0..tw {
                let c = shade(x, y, row + x as usize, row_bg);
                px.extend_from_slice(&[to_srgb(c[2]), to_srgb(c[1]), to_srgb(c[0]), 255]);
            }
        }
        return px;
    }
    // shade what is visible, average the samples of each output pixel in linear light
    let mut acc = vec![[0f32; 3]; ow * oh];
    for y in 0..th {
        let row_bg = l.bg((y0t + y) as f32 + 0.5);
        let row = (y * TILE) as usize;
        let oy = (y / ss) as usize * ow;
        for x in 0..tw {
            let c = shade(x, y, row + x as usize, row_bg);
            let o = oy + (x / ss) as usize;
            for a in 0..3 { acc[o][a] += c[a]; }
        }
    }
    let inv = 1.0 / (ss * ss) as f32;
    let mut px = Vec::with_capacity(ow * oh * 4);
    for c in acc { px.extend_from_slice(&[to_srgb(c[2] * inv), to_srgb(c[1] * inv), to_srgb(c[0] * inv), 255]); }
    px
}

/// Render into BGRA (w x h x 4) with `ss` x `ss` samples a pixel (1 for a draft while the model is moving). `alive` is polled between pieces of
/// work: a superseded render stops and returns None.
pub fn render(mesh: &Mesh, cam: &Camera, w: usize, h: usize, ss: usize, alive: &(dyn Fn() -> bool + Sync)) -> Option<Vec<u8>> { render_faded(mesh, &[], cam, w, h, ss, &Backdrop::DARK, alive) }
/// `render` with each group of triangles (`Mesh::groups`) at its fade in `fades` (0 not drawn, under 1 drawn see-through over the rest, 1 as the board).
pub fn render_faded(mesh: &Mesh, fades: &[f32], cam: &Camera, w: usize, h: usize, ss: usize, back: &Backdrop, alive: &(dyn Fn() -> bool + Sync)) -> Option<Vec<u8>> {
    if w == 0 || h == 0 { return None }
    let ss = ss.clamp(1, 3) as i32;
    let iw = i32::try_from(w.checked_mul(ss as usize)?).ok()?;
    let ih = i32::try_from(h.checked_mul(ss as usize)?).ok()?;
    let out_len = w.checked_mul(h)?.checked_mul(4)?;
    let ntris = mesh.tris.len().min(mesh.normals.len()).min(mesh.colors.len());
    let f = 1.0 / (FOV / 2.0).tan();
    let g = Geo { eye: cam.eye(), right: cam.right, up: cam.up, fwd: cam.fwd, near: (cam.dist * 0.02).max(1e-3), cx: iw as f32 / 2.0, cy: ih as f32 / 2.0, scale: ih as f32 / 2.0 * f, w: iw, h: ih };
    let l = Light { key: norm([-0.55, 0.75, -0.65]), fill: norm([0.85, 0.25, -0.35]), rim: norm([-0.35, -0.45, 0.82]), sky_key: norm([-0.42, 0.68, 0.60]), sky_fill: norm([0.82, 0.28, 0.50]), sky_lower: norm([0.0, -0.78, 0.62]),
        top: back.linear().0, bottom: back.linear().1, rows: ih as f32 };
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    // 1: project, in chunks over the cores
    const CHUNK: usize = 16384;
    let nchunks = ntris.div_ceil(CHUNK);
    let next = AtomicUsize::new(0); let done: Mutex<Vec<(usize, Vec<Setup>)>> = Mutex::new(Vec::new());
    if nchunks > 0 {
        std::thread::scope(|sc| { for _ in 0..threads.min(nchunks) { sc.spawn(|| { loop {
            let c = next.fetch_add(1, Ordering::Relaxed); if c >= nchunks || !alive() { return }
            let mut out = Vec::with_capacity(CHUNK / 2);
            project(mesh, fades, c * CHUNK, ((c + 1) * CHUNK).min(ntris), &g, &mut out);
            done.lock().unwrap_or_else(|e| e.into_inner()).push((c, out));
        } }); } });
    }
    if !alive() { return None }
    let mut parts = done.into_inner().unwrap_or_else(|e| e.into_inner()); parts.sort_by_key(|p| p.0);
    let total: usize = parts.iter().map(|p| p.1.len()).sum();
    let mut set = Vec::with_capacity(total);
    for (_, mut chunk) in parts { set.append(&mut chunk); }
    // 2: bin into tiles
    let (tcols, trows) = ((iw + TILE - 1) / TILE, (ih + TILE - 1) / TILE);
    let mut bins: Vec<Vec<u32>> = vec![Vec::new(); (tcols * trows) as usize];
    for (i, s) in set.iter().enumerate() {
        for ty in s.by0 / TILE..=s.by1 / TILE {
            for tx in s.bx0 / TILE..=s.bx1 / TILE {
                if let Some(bin) = bins.get_mut((ty * tcols + tx) as usize) { bin.push(i as u32); }
            }
        }
    }
    // 3: draw the tiles over the cores
    let next = AtomicUsize::new(0); let tiles: Mutex<Vec<(usize, Vec<u8>)>> = Mutex::new(Vec::new());
    std::thread::scope(|sc| { for _ in 0..threads { sc.spawn(|| { loop {
        let t = next.fetch_add(1, Ordering::Relaxed); if t >= bins.len() || !alive() { return }
        let px = draw_tile(t as i32 % tcols, t as i32 / tcols, &bins[t], &set, &g, ss, &l);
        tiles.lock().unwrap_or_else(|e| e.into_inner()).push((t, px));
    } }); } });
    if !alive() { return None }
    let mut out = vec![0u8; out_len];
    let tile_px = (TILE / ss) as usize;
    for (t, px) in tiles.into_inner().unwrap_or_else(|e| e.into_inner()) {
        let (x0, y0) = ((t as i32 % tcols) as usize * tile_px, (t as i32 / tcols) as usize * tile_px);
        let tw = tile_px.min(w.saturating_sub(x0));
        if tw == 0 { continue }
        for (r, row) in px.chunks_exact(tw * 4).enumerate() {
            if y0 + r >= h { break }
            let at = ((y0 + r) * w + x0) * 4;
            if let Some(dst) = out.get_mut(at..at + tw * 4) { dst.copy_from_slice(row); }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_mesh() -> Mesh {
        Mesh { tris: Vec::new(), normals: Vec::new(), colors: Vec::new(), center: [0.0; 3], radius: 1.0, groups: Vec::new(), refs: Vec::new() }
    }

    #[test] fn raster_handles_zero_dimensions_mismatched_arrays_and_nan_inputs() {
        let m = empty_mesh();
        let cam = Camera::fit_to([0.0; 3], 10.0, 1.0);
        assert!(render(&m, &cam, 0, 16, 1, &|| true).is_none());
        assert!(render(&m, &cam, 16, 0, 1, &|| true).is_none());
        assert_eq!(to_srgb(f32::NAN), 0);
        assert_eq!(to_srgb(-0.5), 0);
        assert_eq!(to_srgb(1.5), 255);
        // mismatched tris/normals/colors lengths must not panic
        let mut bad = empty_mesh();
        bad.tris.push([0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        bad.groups.push(1);
        assert_eq!(fade_of(&bad, &[1.0, f32::NAN], 0), 1.0);
        assert!(render_faded(&bad, &[1.0, f32::NAN], &cam, 16, 16, 1, &Backdrop::DARK, &|| true).is_some());
        // smooth_normals_in with mismatched keys length (shorter or longer than tris*3) must not panic
        assert_eq!(smooth_normals_in(&bad.tris, &[[0, 0, 0]], None).len(), 1);
        assert_eq!(smooth_normals_in(&bad.tris, &[[0, 0, 0]; 12], None).len(), 1);
    }

    #[test] fn empty_tile_fast_path_matches_backdrop_gradient_at_all_supersampling_levels() {
        let m = empty_mesh();
        let cam = Camera::fit_to([0.0; 3], 10.0, 1.0);
        for ss in [1, 2, 3] {
            let (w, h) = (64, 48);
            let px = render_faded(&m, &[], &cam, w, h, ss, &Backdrop::LIGHT, &|| true).unwrap();
            assert_eq!(px.len(), w * h * 4);
            for y in [0, h / 2, h - 1] {
                let exp = Backdrop::LIGHT.at((y as f32 + 0.5) / h as f32);
                let at = (y * w + w / 2) * 4;
                assert!((px[at] as i32 - exp[2] as i32).abs() <= 1, "ss={ss} y={y} b");
                assert!((px[at + 1] as i32 - exp[1] as i32).abs() <= 1, "ss={ss} y={y} g");
                assert!((px[at + 2] as i32 - exp[0] as i32).abs() <= 1, "ss={ss} y={y} r");
                assert_eq!(px[at + 3], 255);
            }
        }
    }
}
