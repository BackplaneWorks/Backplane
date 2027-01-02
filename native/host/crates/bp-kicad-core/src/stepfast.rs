//! A STEP file's first picture, before OpenCascade has read it. Reading and translating a STEP is 70 to 85% of the time to a meshed
//! model (`docs/step-mesher.md`), so a coarser OpenCascade mesh shows nothing sooner. This reads only what a picture needs (faces, their
//! edges and surfaces, where each part stands, colours) straight from the file's text on every core, and meshes it roughly itself.
//!
//! It is a picture, never the model: nothing is measured, exported or cached from it. What it cannot read it leaves out and counts
//! (`Rough::missed`), and a file with too much of that has no first picture (`rough`'s Err), which costs nothing but the wait there was.
//! An edge is sampled once and both its faces use those points, so there are no cracks between faces.
use crate::glb::{Same, Tri3};
use std::collections::{HashMap, HashSet};
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// `sag`: how far a chord may stand from its curve, as a share of the model's diagonal. `most`: the most triangles (what is over is
/// made coarser, then the smallest parts go).
#[derive(Clone, Copy, Debug)]
pub struct Detail { pub sag: f64, pub most: usize }
/// The first picture: an arc within about a pixel of its curve with the model filling a window.
pub const FIRST: Detail = Detail { sag: 1.0 / 700.0, most: 260_000 };
/// Triangles as `glb::tris_same` gives them (mm, z up, a face id each, the equal parts said), and how many faces of `of` were left out.
pub struct Rough { pub tris: Vec<Tri3>, pub faces: Vec<u32>, pub same: Vec<Same>, pub missed: usize, pub of: usize }
/// More of its faces left out than this, and a model is not shown roughly at all.
const MOST_MISSED: f64 = 0.03;
/// How fine this pass is: `sag` in the file's units, `wide` the widest step along an arc whatever `sag` allows.
#[derive(Clone, Copy)]
struct Fine { sag: f64, wide: f64 }
impl Fine {
    /// how far an arc of `wide` stands off its chord, as a share of the chord
    fn bow(&self) -> f64 { (1.0 - (self.wide / 2.0).cos()) / (2.0 * (self.wide / 2.0).sin()) }
}
/// A bend smaller than this share of `sag` is not followed, however tight: about a sixth of a pixel.
const UNSEEN: f64 = 0.15;
/// The passes: a circle is an octagon at least, and, of a model with too many triangles for that, a hexagon or a square.
const WIDE: [f64; 3] = [PI / 4.0, PI / 3.0, PI / 2.0];
const DEEP: usize = 64;
const MOST_LEAVES: usize = 200_000;

// ---- vectors ---------------------------------------------------------------------------------------------------
type V = [f64; 3];
fn add(a: V, b: V) -> V { [a[0] + b[0], a[1] + b[1], a[2] + b[2]] }
fn sub(a: V, b: V) -> V { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn mul(a: V, k: f64) -> V { [a[0] * k, a[1] * k, a[2] * k] }
fn dot(a: V, b: V) -> f64 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn cross(a: V, b: V) -> V { [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]] }
fn len(a: V) -> f64 { dot(a, a).sqrt() }
fn unit(a: V) -> Option<V> { let l = len(a); (l > 1e-300 && l.is_finite()).then(|| mul(a, 1.0 / l)) }
fn lerp(a: V, b: V, t: f64) -> V { add(a, mul(sub(b, a), t)) }

/// An axis placement: its origin and right-handed axes.
#[derive(Clone, Copy, Debug)]
struct Frame { o: V, x: V, y: V, z: V }
impl Frame {
    fn of(o: V, z: Option<V>, x: Option<V>) -> Frame {
        let z = z.and_then(unit).unwrap_or([0.0, 0.0, 1.0]);
        let flat = |v: V| unit(sub(v, mul(z, dot(v, z)))).filter(|u| dot(*u, z).abs() < 1e-3);
        let x = x.and_then(flat).or_else(|| flat([1.0, 0.0, 0.0])).or_else(|| flat([0.0, 1.0, 0.0])).unwrap_or([1.0, 0.0, 0.0]);
        Frame { o, x, y: cross(z, x), z }
    }
    fn to(&self, p: V) -> V { let d = sub(p, self.o); [dot(d, self.x), dot(d, self.y), dot(d, self.z)] }
    fn at(&self, p: V) -> V { add(self.o, add(mul(self.x, p[0]), add(mul(self.y, p[1]), mul(self.z, p[2])))) }
}
/// A rigid place, rows of 3 x 4.
#[derive(Clone, Copy, Debug)]
struct Place([[f64; 4]; 3]);
impl Place {
    const ID: Place = Place([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]]);
    fn of(f: &Frame) -> Place { Place(std::array::from_fn(|r| [f.x[r], f.y[r], f.z[r], f.o[r]])) }
    fn then(&self, b: &Place) -> Place { Place(std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| self.0[r][k] * b.0[k][c]).sum::<f64>() + if c == 3 { self.0[r][3] } else { 0.0 }))) }
    fn inverse(&self) -> Place { let m = &self.0; Place(std::array::from_fn(|r| [m[0][r], m[1][r], m[2][r], -(0..3).map(|k| m[k][r] * m[k][3]).sum::<f64>()])) }
    fn at(&self, p: V) -> V { std::array::from_fn(|r| self.0[r][0] * p[0] + self.0[r][1] * p[1] + self.0[r][2] * p[2] + self.0[r][3]) }
    fn flat(&self) -> [f32; 12] { std::array::from_fn(|i| self.0[i / 4][i % 4] as f32) }
}

// ---- the file's text -------------------------------------------------------------------------------------------
/// A reader over one record's arguments. Every step is bounded by the record.
#[derive(Clone, Copy)]
struct Cur<'a> { b: &'a [u8], i: usize }
impl<'a> Cur<'a> {
    fn ws(&mut self) {
        while let Some(c) = self.b.get(self.i) {
            if c.is_ascii_whitespace() { self.i += 1 }
            else if *c == b'/' && self.b.get(self.i + 1) == Some(&b'*') {
                self.i += 2;
                while self.i < self.b.len() && !(self.b[self.i] == b'*' && self.b.get(self.i + 1) == Some(&b'/')) { self.i += 1 }
                self.i = (self.i + 2).min(self.b.len());
            } else { break }
        }
    }
    fn peek(&mut self) -> u8 { self.ws(); self.b.get(self.i).copied().unwrap_or(0) }
    fn eat(&mut self, c: u8) -> bool { let hit = self.peek() == c; if hit { self.i += 1 } hit }
    fn name(&mut self) -> &'a [u8] {
        self.ws(); let s = self.i;
        while self.b.get(self.i).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') { self.i += 1 }
        &self.b[s..self.i]
    }
    /// past one value, and the comma after it
    fn skip(&mut self) -> Option<()> {
        let mut deep = 0usize;
        loop {
            match self.peek() {
                0 => return None,
                b'\'' => { self.i += 1; while *self.b.get(self.i)? != b'\'' { self.i += 1 } self.i += 1 }
                b'(' => { deep += 1; self.i += 1 }
                b')' if deep == 0 => return Some(()),
                b')' => { deep -= 1; self.i += 1 }
                b',' if deep == 0 => { self.i += 1; return Some(()) }
                _ => self.i += 1,
            }
        }
    }
    fn skips(&mut self, n: usize) -> Option<()> { for _ in 0..n { self.skip()? } Some(()) }
    /// a `#123`; None (past it) for anything else
    fn id(&mut self) -> Option<u32> {
        if self.peek() != b'#' { self.skip(); return None }
        self.i += 1; let mut n = 0u32;
        while let Some(c @ b'0'..=b'9') = self.b.get(self.i) { n = n.checked_mul(10)?.checked_add((c - b'0') as u32)?; self.i += 1 }
        self.eat(b','); Some(n)
    }
    fn num(&mut self) -> Option<f64> {
        self.ws(); let s = self.i;
        while self.b.get(self.i).is_some_and(|c| matches!(c, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E')) { self.i += 1 }
        let v = std::str::from_utf8(&self.b[s..self.i]).ok()?.parse::<f64>().ok().filter(|v| v.is_finite())?;
        self.eat(b','); Some(v)
    }
    /// a number, or one in a type's brackets: `LENGTH_MEASURE(25.4)`
    fn measure(&mut self) -> Option<f64> {
        if self.peek().is_ascii_alphabetic() { self.name(); if !self.eat(b'(') { return None } let v = self.num(); self.eat(b')'); self.eat(b','); v } else { self.num() }
    }
    fn word(&mut self) -> &'a [u8] {
        if self.peek() != b'.' { self.skip(); return b"" }
        self.i += 1; let w = self.name(); self.eat(b'.'); self.eat(b','); w
    }
    fn yes(&mut self) -> bool { self.word() != b"F" }
    fn each(&mut self, mut f: impl FnMut(&mut Cur<'a>) -> Option<()>) -> Option<()> {
        if !self.eat(b'(') { self.skip(); return None }
        while !self.eat(b')') { let at = self.i; if self.peek() == 0 { return None } f(self)?; if self.i == at { return None } }
        self.eat(b','); Some(())
    }
    fn ids(&mut self) -> Vec<u32> { let mut v = vec![]; let _ = self.each(|c| { v.extend(c.id()); Some(()) }); v }
    fn nums(&mut self) -> Option<Vec<f64>> { let mut v = vec![]; self.each(|c| { v.push(c.num()?); Some(()) })?; Some(v) }
}

/// The records by number, and the ones of the kinds everything starts from, in the file's order.
#[derive(Default)]
struct Roots { styles: Vec<u32>, shapes: Vec<u32>, uses: Vec<u32>, places: Vec<u32>, links: Vec<u32>, edges: Vec<u32> }
struct File<'a> { b: &'a [u8], at: Vec<(u32, u32)>, roots: Roots }

fn par<T: Send>(n: usize, step: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(16).min(n.div_ceil(step.max(1)));
    if workers < 2 { return (0..n).map(f).collect() }
    let next = AtomicUsize::new(0);
    let mut got: Vec<(usize, Vec<T>)> = std::thread::scope(|s| {
        let all: Vec<_> = (0..workers).map(|_| s.spawn(|| {
            let mut mine = vec![];
            loop { let a = next.fetch_add(step, Ordering::Relaxed); if a >= n { return mine } mine.push((a, (a..(a + step).min(n)).map(&f).collect::<Vec<T>>())) }
        })).collect();
        all.into_iter().flat_map(|h| match h.join() { Ok(v) => v, Err(e) => std::panic::resume_unwind(e) }).collect()
    });
    got.sort_by_key(|g| g.0);
    got.into_iter().flat_map(|g| g.1).collect()
}

impl<'a> File<'a> {
    fn open(b: &'a [u8]) -> Option<File<'a>> {
        if b.len() >= u32::MAX as usize { return None }
        let data = find(b, b"DATA", 0)?;
        // each worker starts at a record: after a `;` that ends a line, before a `#`
        let parts = (b.len() / (1 << 20)).clamp(1, 64); let mut cuts = vec![data + 4];
        for k in 1..parts {
            let mut at = data + (b.len() - data) / parts * k;
            while let Some(e) = find(b, b";", at) {
                let mut j = e + 1; let mut line = false;
                while b.get(j).is_some_and(|c| c.is_ascii_whitespace()) { line |= b[j] == b'\n' || b[j] == b'\r'; j += 1 }
                if line && b.get(j) == Some(&b'#') { if *cuts.last()? < j { cuts.push(j) } break }
                at = e + 1;
            }
        }
        cuts.push(b.len());
        let got = par(cuts.len() - 1, 1, |k| scan(b, cuts[k], cuts[k + 1]));
        let (most, count) = got.iter().fold((0u32, 0usize), |(m, n), g| (m.max(g.0.iter().map(|r| r.0).max().unwrap_or(0)), n + g.0.len()));
        if count == 0 || most as usize > count.saturating_mul(16).saturating_add(1 << 20) { return None }
        let mut at = vec![(0, 0); most as usize + 1]; let mut roots = Roots::default();
        for (recs, r) in got {
            for (id, s, e) in recs { at[id as usize] = (s, e) }
            roots.styles.extend(r.styles); roots.shapes.extend(r.shapes); roots.uses.extend(r.uses); roots.places.extend(r.places); roots.links.extend(r.links); roots.edges.extend(r.edges);
        }
        Some(File { b, at, roots })
    }
    fn rec(&self, id: u32) -> Option<Cur<'a>> { let (s, e) = *self.at.get(id as usize)?; (e > s).then(|| Cur { b: &self.b[s as usize..e as usize], i: 0 }) }
    /// a simple record's type, and its arguments; a complex one's type is ""
    fn ent(&self, id: u32) -> Option<(&'a [u8], Cur<'a>)> { let mut c = self.rec(id)?; let n = c.name(); c.eat(b'(').then_some((n, c)) }
    /// the arguments of `id` as `kind`: the simple record's, or that part of a complex one
    fn arg(&self, id: u32, kind: &[u8]) -> Option<Cur<'a>> {
        let (n, mut c) = self.ent(id)?;
        if n == kind { return Some(c) }
        if !n.is_empty() { return None }
        loop { let n = c.name(); if n.is_empty() || c.peek() != b'(' { return None } if n == kind { c.i += 1; return Some(c) } let at = c.i; skip_group(&mut c)?; if c.i == at { return None } }
    }
    fn point(&self, id: u32) -> Option<V> { self.triple(id, b"CARTESIAN_POINT") }
    fn triple(&self, id: u32, kind: &[u8]) -> Option<V> {
        let mut c = self.arg(id, kind)?; c.skip()?;
        let mut v = [0.0; 3]; let mut n = 0;
        c.each(|c| { let x = c.num()?; if n < 3 { v[n] = x } n += 1; Some(()) })?;
        (n > 0).then_some(v)
    }
    fn vertex(&self, id: u32) -> Option<V> { let mut c = self.arg(id, b"VERTEX_POINT")?; c.skip()?; self.point(c.id()?) }
    fn frame(&self, id: u32) -> Option<Frame> {
        let (n, mut c) = self.ent(id)?; if !matches!(n, b"AXIS2_PLACEMENT_3D" | b"AXIS1_PLACEMENT") { return None }
        c.skip()?; let o = self.point(c.id()?)?;
        let z = c.id().and_then(|i| self.triple(i, b"DIRECTION")); let x = c.id().and_then(|i| self.triple(i, b"DIRECTION"));
        Some(Frame::of(o, z, x))
    }
}
fn find(b: &[u8], what: &[u8], from: usize) -> Option<usize> { b.get(from..)?.windows(what.len()).position(|w| w == what).map(|p| p + from) }
fn skip_group(c: &mut Cur) -> Option<()> {
    let mut deep = 0usize;
    loop {
        match c.peek() {
            0 => return None,
            b'\'' => { c.i += 1; while *c.b.get(c.i)? != b'\'' { c.i += 1 } c.i += 1 }
            b'(' => { deep += 1; c.i += 1 }
            b')' => { deep = deep.checked_sub(1)?; c.i += 1; if deep == 0 { return Some(()) } }
            _ => c.i += 1,
        }
    }
}
fn scan(b: &[u8], mut i: usize, end: usize) -> (Vec<(u32, u32, u32)>, Roots) {
    let (mut recs, mut r) = (Vec::with_capacity((end - i) / 64), Roots::default());
    while i < end {
        while i < end && b[i] != b'#' { if b[i] == b'E' && b[i..].starts_with(b"ENDSEC") { return (recs, r) } i += 1 }
        i += 1; let (mut id, mut any) = (0u32, false);
        while let Some(c @ b'0'..=b'9') = b.get(i) { id = id.wrapping_mul(10).wrapping_add((c - b'0') as u32); any = true; i += 1 }
        while b.get(i).is_some_and(|c| c.is_ascii_whitespace()) { i += 1 }
        if !any || b.get(i) != Some(&b'=') { continue }
        i += 1; let s = i;
        loop { match b.get(i) { None => return (recs, r), Some(b';') => break, Some(b'\'') => { i += 1; while b.get(i).is_some_and(|c| *c != b'\'') { i += 1 } i += 1 } _ => i += 1 } }
        recs.push((id, s as u32, i as u32));
        let mut c = Cur { b: &b[s..i], i: 0 };
        match c.name() {
            b"EDGE_CURVE" => r.edges.push(id),
            b"STYLED_ITEM" | b"OVER_RIDING_STYLED_ITEM" => r.styles.push(id),
            b"SHAPE_DEFINITION_REPRESENTATION" => r.shapes.push(id),
            b"NEXT_ASSEMBLY_USAGE_OCCURRENCE" => r.uses.push(id),
            b"CONTEXT_DEPENDENT_SHAPE_REPRESENTATION" => r.places.push(id),
            b"SHAPE_REPRESENTATION_RELATIONSHIP" => r.links.push(id),
            _ => {}
        }
        i += 1;
    }
    (recs, r)
}

// ---- curves ----------------------------------------------------------------------------------------------------
/// A B-spline's basis: `deg`, the knots written out. What it is evaluated at stays within [lo, hi].
#[derive(Clone, Debug)]
struct Knots { deg: usize, k: Vec<f64>, n: usize }
impl Knots {
    fn of(deg: usize, n: usize, times: &[f64], at: &[f64]) -> Option<Knots> {
        if deg == 0 || deg > 25 || n <= deg || times.len() != at.len() { return None }
        let mut k = vec![];
        for (m, v) in times.iter().zip(at) { if *m < 0.0 || k.len() + *m as usize > n + deg + 1 { return None } k.extend(std::iter::repeat_n(*v, *m as usize)) }
        (k.len() == n + deg + 1 && k.windows(2).all(|w| w[0] <= w[1]) && k[n] > k[deg]).then_some(Knots { deg, k, n })
    }
    fn range(&self) -> (f64, f64) { (self.k[self.deg], self.k[self.n]) }
    /// the span `t` is in, and its deg + 1 basis values
    fn basis(&self, t: f64, out: &mut [f64; 26]) -> usize {
        let (lo, hi) = self.range(); let t = t.clamp(lo, hi);
        let s = (self.k[self.deg + 1..self.n].partition_point(|k| *k <= t) + self.deg).min(self.n - 1);
        let (mut l, mut r) = ([0.0; 26], [0.0; 26]); out[0] = 1.0;
        for j in 1..=self.deg {
            l[j] = t - self.k[s + 1 - j]; r[j] = self.k[s + j] - t; let mut keep = 0.0;
            for q in 0..j { let d = r[q + 1] + l[j - q]; let x = if d != 0.0 { out[q] / d } else { 0.0 }; out[q] = keep + r[q + 1] * x; keep = l[j - q] * x }
            out[j] = keep;
        }
        s - self.deg
    }
    fn spans(&self) -> Vec<f64> { let (lo, hi) = self.range(); let mut v: Vec<f64> = self.k.iter().copied().filter(|k| *k >= lo && *k <= hi).collect(); v.dedup(); v }
}
#[derive(Clone, Debug)]
enum Curve {
    Line { o: V, d: V },
    Oval { f: Frame, a: f64, b: f64 },
    Spline { k: Knots, p: Vec<V>, w: Vec<f64> },
    Poly(Vec<V>),
}
impl Curve {
    fn read(f: &File, id: u32, deep: usize) -> Option<(Curve, bool)> {
        if deep > 8 { return None }
        let (n, mut c) = f.ent(id)?;
        match n {
            b"SURFACE_CURVE" | b"SEAM_CURVE" | b"INTERSECTION_CURVE" | b"BOUNDED_SURFACE_CURVE" => { c.skip()?; Curve::read(f, c.id()?, deep + 1) }
            b"TRIMMED_CURVE" => { c.skip()?; let (q, way) = Curve::read(f, c.id()?, deep + 1)?; c.skips(2)?; Some((q, way == c.yes())) }
            b"LINE" => { c.skip()?; let o = f.point(c.id()?)?; let mut v = f.arg(c.id()?, b"VECTOR")?; v.skip()?; let d = f.triple(v.id()?, b"DIRECTION")?; Some((Curve::Line { o, d: unit(d)? }, true)) }
            b"CIRCLE" => { c.skip()?; let p = f.frame(c.id()?)?; let r = c.measure()?; (r > 0.0).then_some((Curve::Oval { f: p, a: r, b: r }, true)) }
            b"ELLIPSE" => { c.skip()?; let p = f.frame(c.id()?)?; let (a, b) = (c.measure()?, c.measure()?); (a > 0.0 && b > 0.0).then_some((Curve::Oval { f: p, a, b }, true)) }
            b"POLYLINE" => { c.skip()?; let p: Vec<V> = c.ids().into_iter().filter_map(|i| f.point(i)).collect(); (p.len() > 1).then_some((Curve::Poly(p), true)) }
            b"B_SPLINE_CURVE_WITH_KNOTS" => { c.skip()?; let mut k = c; Curve::spline(f, &mut c, { k.skips(5)?; k }, None) }
            b"" => {
                let mut c = f.arg(id, b"B_SPLINE_CURVE")?; let k = f.arg(id, b"B_SPLINE_CURVE_WITH_KNOTS")?;
                let w = f.arg(id, b"RATIONAL_B_SPLINE_CURVE").and_then(|mut c| c.nums());
                Curve::spline(f, &mut c, k, w)
            }
            _ => None,
        }
    }
    fn spline(f: &File, c: &mut Cur, mut k: Cur, w: Option<Vec<f64>>) -> Option<(Curve, bool)> {
        let deg = c.num()? as usize; let p = c.ids().into_iter().map(|i| f.point(i)).collect::<Option<Vec<V>>>()?;
        let (m, at) = (k.nums()?, k.nums()?);
        let w = w.unwrap_or_default(); if !w.is_empty() && (w.len() != p.len() || w.iter().any(|w| *w <= 0.0)) { return None }
        Some((Curve::Spline { k: Knots::of(deg, p.len(), &m, &at)?, p, w }, true))
    }
    fn at(&self, t: f64) -> V {
        match self {
            Curve::Line { o, d } => add(*o, mul(*d, t)),
            Curve::Oval { f, a, b } => f.at([a * t.cos(), b * t.sin(), 0.0]),
            Curve::Poly(p) => { let i = (t.max(0.0) as usize).min(p.len() - 2); lerp(p[i], p[i + 1], (t - i as f64).clamp(0.0, 1.0)) }
            Curve::Spline { k, p, w } => {
                let mut n = [0.0; 26]; let s = k.basis(t, &mut n); let (mut o, mut sum) = ([0.0; 3], 0.0);
                for (j, n) in n[..=k.deg].iter().enumerate() { let h = n * w.get(s + j).copied().unwrap_or(1.0); o = add(o, mul(p[s + j], h)); sum += h }
                if w.is_empty() { o } else { mul(o, 1.0 / sum) }
            }
        }
    }
    /// its range, and whether it comes round on itself; a line has none
    fn range(&self) -> Option<(f64, f64, bool)> {
        let (lo, hi) = match self { Curve::Line { .. } => return None, Curve::Oval { .. } => return Some((0.0, TAU, true)), Curve::Poly(p) => (0.0, (p.len() - 1) as f64), Curve::Spline { k, .. } => k.range() };
        let (a, b, m) = (self.at(lo), self.at(hi), self.at((lo + hi) / 2.0));
        Some((lo, hi, len(sub(a, b)) < 1e-6 * (len(sub(a, m)) + 1e-9)))
    }
    /// parameters close enough together that nothing of its shape is missed between them
    fn marks(&self) -> Vec<f64> {
        match self {
            Curve::Line { .. } => vec![0.0, 1.0],
            Curve::Oval { .. } => (0..=32).map(|i| TAU * i as f64 / 32.0).collect(),
            Curve::Poly(p) => (0..p.len()).map(|i| i as f64).collect(),
            Curve::Spline { k, .. } => {
                let s = k.spans(); let each = if k.deg == 1 { 1 } else { (24 / s.len().max(1)).clamp(3, 16) };
                let mut v: Vec<f64> = s.windows(2).flat_map(|w| (0..each).map(move |i| w[0] + (w[1] - w[0]) * i as f64 / each as f64)).collect(); v.push(k.range().1); v
            }
        }
    }
    /// the parameter nearest in `far`'s sense (a distance squared), from the best of `marks` on
    fn nearest(&self, marks: &[(f64, V)], far: impl Fn(V) -> f64) -> f64 {
        let Some(i) = (0..marks.len()).min_by(|a, b| far(marks[*a].1).total_cmp(&far(marks[*b].1))) else { return 0.0 };
        let (mut lo, mut hi) = (marks[i.saturating_sub(1)].0, marks[(i + 1).min(marks.len() - 1)].0);
        for _ in 0..28 { let (a, b) = (lo + (hi - lo) * 0.382, lo + (hi - lo) * 0.618); if far(self.at(a)) < far(self.at(b)) { hi = b } else { lo = a } }
        let t = (lo + hi) / 2.0;
        // an end is met exactly: the search only closes in on it
        [marks[i].0, t].into_iter().min_by(|a, b| far(self.at(*a)).total_cmp(&far(self.at(*b)))).unwrap_or(t)
    }
}
/// How many steps an arc of `angle` and radius `r` takes.
fn steps(angle: f64, r: f64, d: Fine) -> usize { let s = if r > 0.0 { (8.0 * d.sag / r).sqrt().clamp(0.05, d.wide) } else { d.wide }; ((angle.abs() / s - 1e-6).ceil() as usize).clamp(1, 512) }
/// The points of a polyline that matter within `sag` (Douglas-Peucker), its ends always.
fn thin(p: &[V], d: Fine) -> Vec<V> {
    if p.len() < 3 { return p.to_vec() }
    let mut keep = vec![false; p.len()]; keep[0] = true; keep[p.len() - 1] = true;
    let mut todo = vec![(0, p.len() - 1)];
    while let Some((a, b)) = todo.pop() {
        if b < a + 2 { continue }
        let way = sub(p[b], p[a]); let l = dot(way, way); let mut best = (0.0, a);
        for (i, q) in p.iter().enumerate().take(b).skip(a + 1) { let e = sub(*q, p[a]); let t = if l > 0.0 { (dot(e, way) / l).clamp(0.0, 1.0) } else { 0.0 }; let f = len(sub(e, mul(way, t))); if f > best.0 { best = (f, i) } }
        // a tight bend is kept, however small it is: as an arc is
        if best.0 > d.sag || best.0 > 0.96 * d.bow() * l.sqrt() && best.0 > UNSEEN * d.sag { keep[best.1] = true; todo.push((a, best.1)); todo.push((best.1, b)) }
    }
    p.iter().zip(keep).filter(|k| k.1).map(|k| *k.0).collect()
}
/// An EDGE_CURVE's points from its first vertex to its second.
fn edge(f: &File, id: u32, d: Fine) -> Option<Vec<V>> {
    let mut c = f.arg(id, b"EDGE_CURVE")?; c.skip()?;
    let (i, j) = (c.id()?, c.id()?); let (a, b) = (f.vertex(i)?, f.vertex(j)?); let q = c.id(); let way = c.yes();
    let Some((q, sense)) = q.and_then(|q| Curve::read(f, q, 0)) else { return Some(vec![a, b]) };
    let way = way == sense; let closed = i == j || len(sub(a, b)) < 1e-9 * (1.0 + len(a));
    let mut out = match &q {
        Curve::Line { .. } => return Some(vec![a, b]),
        Curve::Oval { f: p, a: ra, b: rb } => {
            let turn = |v: V| { let l = p.to(v); (l[1] / rb).atan2(l[0] / ra) }; let (s, e) = (turn(a), turn(b));
            let span = if closed { TAU } else { let d = if way { e - s } else { s - e }.rem_euclid(TAU); if d < 1e-9 { TAU } else { d } };
            let span = if way { span } else { -span }; let n = steps(span, ra.max(*rb), d).max(if closed { 4 } else { 1 });
            (0..=n).map(|k| q.at(s + span * k as f64 / n as f64)).collect::<Vec<V>>()
        }
        _ => {
            let (lo, hi, round) = q.range()?; let marks: Vec<(f64, V)> = q.marks().into_iter().map(|t| (t, q.at(t))).collect();
            let (s, e) = if way { (a, b) } else { (b, a) }; let near = |x: V, y: V| len(sub(x, y)) < 1e-4 * (1e-3 + len(sub(a, b)));
            let t0 = if near(q.at(lo), s) || closed && !round { lo } else { q.nearest(&marks, |p| dot(sub(p, s), sub(p, s))) };
            let t1 = if near(q.at(hi), e) || closed { hi } else { q.nearest(&marks, |p| dot(sub(p, e), sub(p, e))) };
            let mut v: Vec<V> = if t1 > t0 { std::iter::once(q.at(t0)).chain(marks.iter().filter(|m| m.0 > t0 && m.0 < t1).map(|m| m.1)).chain([q.at(t1)]).collect() }
                else if round { std::iter::once(q.at(t0)).chain(marks.iter().filter(|m| m.0 > t0).map(|m| m.1)).chain(marks.iter().filter(|m| m.0 > lo && m.0 < t1).map(|m| m.1)).chain([q.at(t1)]).collect() }
                else { vec![s, e] };
            if !way { v.reverse() }
            let n = v.len() - 1; v[0] = a; v[n] = b; thin(&v, d)
        }
    };
    let n = out.len() - 1; out[0] = a; out[n] = b;
    Some(out)
}

// ---- surfaces --------------------------------------------------------------------------------------------------
enum Surface {
    Plane(Frame), Cylinder(Frame, f64), Cone(Frame, f64, f64), Sphere(Frame, f64), Torus(Frame, f64, f64),
    Spline(Box<Patch>),
    /// a curve swept along `d` / turned about the axis of `f`; the curve's marks, in `f`'s half plane for a turned one
    Swept { c: Curve, d: V, marks: Vec<(f64, V)> }, Turned { c: Curve, f: Frame, marks: Vec<(f64, V)> },
}
struct Patch { u: Knots, v: Knots, p: Vec<V>, w: Vec<f64>, grid: Vec<(f64, f64, V)>, round: [bool; 2], size: [f64; 2] }
impl Patch {
    fn at(&self, u: f64, v: f64) -> V {
        let (mut a, mut b) = ([0.0; 26], [0.0; 26]); let (i, j) = (self.u.basis(u, &mut a), self.v.basis(v, &mut b)); let (mut o, mut sum) = ([0.0; 3], 0.0);
        for (x, a) in a[..=self.u.deg].iter().enumerate() { for (y, b) in b[..=self.v.deg].iter().enumerate() {
            let k = (i + x) * self.v.n + j + y; let h = a * b * self.w.get(k).copied().unwrap_or(1.0); o = add(o, mul(self.p[k], h)); sum += h;
        } }
        if self.w.is_empty() { o } else { mul(o, 1.0 / sum) }
    }
}
fn wrap(t: f64, lo: f64, hi: f64) -> f64 { lo + (t - lo).rem_euclid(hi - lo) }
impl Surface {
    fn read(f: &File, id: u32, angle: f64, deep: usize) -> Option<Surface> {
        if deep > 4 { return None }
        let (n, mut c) = f.ent(id)?; if !n.is_empty() { c.skip()? }
        Some(match n {
            // its own axes are not used: holes in rows along them would line up exactly, where joining them to the border has no one answer
            b"PLANE" => { let p = f.frame(c.id()?)?; let (k, s) = (0.757_f64, 0.653_419_467_7_f64); let x = add(mul(p.x, k), mul(p.y, s)); Surface::Plane(Frame::of(p.o, Some(p.z), Some(x))) }
            b"CYLINDRICAL_SURFACE" => Surface::Cylinder(f.frame(c.id()?)?, c.measure().filter(|r| *r > 0.0)?),
            b"CONICAL_SURFACE" => { let p = f.frame(c.id()?)?; let r = c.measure()?; let t = (c.measure()? * angle).tan(); if t.abs() < 1e-12 { Surface::Cylinder(p, r) } else { Surface::Cone(p, r, t) } }
            b"SPHERICAL_SURFACE" => Surface::Sphere(f.frame(c.id()?)?, c.measure().filter(|r| *r > 0.0)?),
            b"TOROIDAL_SURFACE" | b"DEGENERATE_TOROIDAL_SURFACE" => Surface::Torus(f.frame(c.id()?)?, c.measure()?, c.measure().filter(|r| *r > 0.0)?),
            b"RECTANGULAR_TRIMMED_SURFACE" => return Surface::read(f, c.id()?, angle, deep + 1),
            b"SURFACE_OF_LINEAR_EXTRUSION" => {
                let (q, _) = Curve::read(f, c.id()?, 0)?; let mut v = f.arg(c.id()?, b"VECTOR")?; v.skip()?; let d = unit(f.triple(v.id()?, b"DIRECTION")?)?;
                let marks = q.marks().into_iter().map(|t| (t, q.at(t))).collect(); Surface::Swept { c: q, d, marks }
            }
            b"SURFACE_OF_REVOLUTION" => {
                let (q, _) = Curve::read(f, c.id()?, 0)?; let p = f.frame(c.id()?)?; let marks = q.marks().into_iter().map(|t| (t, q.at(t))).collect();
                Surface::Turned { c: q, f: p, marks }
            }
            b"B_SPLINE_SURFACE_WITH_KNOTS" => { let mut k = c; k.skips(7)?; Surface::spline(f, c, k, None)? }
            b"" => {
                let (c, k) = (f.arg(id, b"B_SPLINE_SURFACE")?, f.arg(id, b"B_SPLINE_SURFACE_WITH_KNOTS")?);
                let w = f.arg(id, b"RATIONAL_B_SPLINE_SURFACE").and_then(|mut c| { let mut w = vec![]; c.each(|c| { w.extend(c.nums()?); Some(()) })?; Some(w) });
                Surface::spline(f, c, k, w)?
            }
            _ => return None,
        })
    }
    fn spline(f: &File, mut c: Cur, mut k: Cur, w: Option<Vec<f64>>) -> Option<Surface> {
        let (du, dv) = (c.num()? as usize, c.num()? as usize); let (mut p, mut rows) = (vec![], 0);
        c.each(|c| { rows += 1; for i in c.ids() { p.push(f.point(i)?) } Some(()) })?;
        if rows == 0 || p.len() % rows != 0 || p.len() > 1 << 20 { return None }
        let (mu, mv, ku, kv) = (k.nums()?, k.nums()?, k.nums()?, k.nums()?); let w = w.unwrap_or_default();
        if !w.is_empty() && (w.len() != p.len() || w.iter().any(|w| *w <= 0.0)) { return None }
        let (u, v) = (Knots::of(du, rows, &mu, &ku)?, Knots::of(dv, p.len() / rows, &mv, &kv)?);
        let mut s = Patch { u, v, p, w, grid: vec![], round: [false; 2], size: [1.0; 2] };
        let marks = |k: &Knots| { let s = k.spans(); let each = (12 / s.len()).clamp(1, 8); let mut v: Vec<f64> = s.windows(2).flat_map(|w| (0..each).map(move |i| w[0] + (w[1] - w[0]) * i as f64 / each as f64)).collect(); v.push(k.range().1); let skip = v.len().div_ceil(48); let last = v[v.len() - 1]; let mut v: Vec<f64> = v.into_iter().step_by(skip).collect(); if v[v.len() - 1] < last { v.push(last) } v };
        let (us, vs) = (marks(&s.u), marks(&s.v));
        s.grid = us.iter().flat_map(|u| vs.iter().map(|v| (*u, *v))).map(|(u, v)| (u, v, s.at(u, v))).collect();
        let (nu, nv) = (us.len(), vs.len()); let g = |i: usize, j: usize| s.grid[i * nv + j].2;
        let along = |u: bool| -> f64 { let (a, b) = if u { (nu, nv) } else { (nv, nu) }; (0..b).map(|j| (1..a).map(|i| if u { len(sub(g(i, j), g(i - 1, j))) } else { len(sub(g(j, i), g(j, i - 1))) }).sum::<f64>()).sum::<f64>() / b as f64 };
        let (lu, lv) = (along(true), along(false)); if !(lu + lv).is_finite() || lu + lv <= 0.0 { return None }
        let eps = 1e-5 * (lu + lv);
        let round = [lu > 1e3 * eps && (0..nv).all(|j| len(sub(g(0, j), g(nu - 1, j))) < eps), lv > 1e3 * eps && (0..nu).all(|i| len(sub(g(i, 0), g(i, nv - 1))) < eps)];
        let ((u0, u1), (v0, v1)) = (s.u.range(), s.v.range());
        s.round = round; s.size = [(lu / (u1 - u0)).max(1e-12), (lv / (v1 - v0)).max(1e-12)];
        Some(Surface::Spline(Box::new(s)))
    }
    /// how much its u and v turn before they come back (0: never)
    fn period(&self) -> [f64; 2] {
        match self {
            Surface::Plane(_) => [0.0; 2], Surface::Cylinder(..) | Surface::Cone(..) | Surface::Sphere(..) => [TAU, 0.0], Surface::Torus(..) => [TAU; 2],
            Surface::Spline(s) => { let (u, v) = (s.u.range(), s.v.range()); [if s.round[0] { u.1 - u.0 } else { 0.0 }, if s.round[1] { v.1 - v.0 } else { 0.0 }] }
            Surface::Swept { c, .. } => [c.range().filter(|r| r.2).map_or(0.0, |r| r.1 - r.0), 0.0],
            Surface::Turned { c, .. } => [TAU, c.range().filter(|r| r.2).map_or(0.0, |r| r.1 - r.0)],
        }
    }
    /// millimetres (the file's units) a step of one in u and in v is, about
    fn scale(&self) -> [f64; 2] {
        let of = |c: &Curve, m: &[(f64, V)]| match c { Curve::Line { .. } => 1.0, _ => (m.windows(2).map(|w| len(sub(w[1].1, w[0].1))).sum::<f64>() / (m[m.len() - 1].0 - m[0].0)).max(1e-12) };
        match self {
            Surface::Plane(_) => [1.0; 2], Surface::Cylinder(_, r) => [*r, 1.0], Surface::Cone(_, r, t) => [r.abs().max(1e-3 * t.abs()), 1.0], Surface::Sphere(_, r) => [*r; 2],
            Surface::Torus(_, a, b) => [a + b, *b], Surface::Spline(s) => s.size,
            Surface::Swept { c, marks, .. } => [of(c, marks), 1.0],
            Surface::Turned { c, f, marks } => [marks.iter().map(|m| { let l = f.to(m.1); l[0].hypot(l[1]) }).fold(1e-9, f64::max), of(c, marks)],
        }
    }
    fn at(&self, u: f64, v: f64) -> V {
        match self {
            Surface::Plane(f) => f.at([u, v, 0.0]), Surface::Cylinder(f, r) => f.at([r * u.cos(), r * u.sin(), v]),
            Surface::Cone(f, r, t) => { let r = r + v * t; f.at([r * u.cos(), r * u.sin(), v]) }
            Surface::Sphere(f, r) => f.at([r * v.cos() * u.cos(), r * v.cos() * u.sin(), r * v.sin()]),
            Surface::Torus(f, a, b) => { let r = a + b * v.cos(); f.at([r * u.cos(), r * u.sin(), b * v.sin()]) }
            Surface::Spline(s) => { let ((u0, u1), (v0, v1)) = (s.u.range(), s.v.range()); s.at(if s.round[0] && !(u0..=u1).contains(&u) { wrap(u, u0, u1) } else { u }, if s.round[1] && !(v0..=v1).contains(&v) { wrap(v, v0, v1) } else { v }) }
            Surface::Swept { c, d, .. } => add(along(c, u), mul(*d, v)),
            Surface::Turned { c, f, .. } => { let l = f.to(along(c, v)); let (s, k) = u.sin_cos(); f.at([l[0] * k - l[1] * s, l[0] * s + l[1] * k, l[2]]) }
        }
    }
    /// where on it `p` is; u None where every u is the same point (a pole, an apex). `near`: where the point before it was
    fn uv(&self, p: V, near: Option<[f64; 2]>) -> (Option<f64>, f64) {
        let turn = |l: V, r: f64| (l[0].hypot(l[1]) > 1e-6 * r).then(|| l[1].atan2(l[0]));
        match self {
            Surface::Plane(f) => { let l = f.to(p); (Some(l[0]), l[1]) }
            Surface::Cylinder(f, r) => { let l = f.to(p); (turn(l, *r), l[2]) }
            Surface::Cone(f, r, t) => { let l = f.to(p); (turn(l, r.abs().max((l[2] * t).abs())), l[2]) }
            Surface::Sphere(f, r) => { let l = f.to(p); (turn(l, r * 10.0), l[2].atan2(l[0].hypot(l[1]))) }
            Surface::Torus(f, a, b) => { let l = f.to(p); (turn(l, a + b), l[2].atan2(l[0].hypot(l[1]) - a)) }
            Surface::Spline(s) => {
                let far = |q: V| { let d = sub(q, p); dot(d, d) };
                let mut best = near.map(|n| { let ((u0, u1), (v0, v1)) = (s.u.range(), s.v.range()); let u = if s.round[0] { wrap(n[0], u0, u1) } else { n[0] }; let v = if s.round[1] { wrap(n[1], v0, v1) } else { n[1] }; (far(s.at(u, v)), u, v) }).unwrap_or((f64::INFINITY, 0.0, 0.0));
                for g in &s.grid { let d = far(g.2); if d < best.0 { best = (d, g.0, g.1) } }
                let ((u0, u1), (v0, v1)) = (s.u.range(), s.v.range()); let (hu, hv) = ((u1 - u0) * 1e-5, (v1 - v0) * 1e-5);
                for _ in 0..12 {
                    let (u, v) = (best.1, best.2); let o = s.at(u, v);
                    let side = |t: f64, h: f64, hi: f64| if t + h > hi { -h } else { h }; let (hu, hv) = (side(u, hu, u1), side(v, hv, v1));
                    let (a, b, d) = (mul(sub(s.at(u + hu, v), o), 1.0 / hu), mul(sub(s.at(u, v + hv), o), 1.0 / hv), sub(p, o));
                    let (aa, bb, ab, ad, bd) = (dot(a, a), dot(b, b), dot(a, b), dot(a, d), dot(b, d)); let det = aa * bb - ab * ab;
                    let (mut x, mut y) = if det > 1e-12 * aa * bb { ((ad * bb - bd * ab) / det, (bd * aa - ad * ab) / det) } else { (if aa > 0.0 { ad / aa } else { 0.0 }, 0.0) };
                    let mut better = false;
                    for _ in 0..6 {
                        let (nu, nv) = ((u + x).clamp(u0, u1), (v + y).clamp(v0, v1)); let d = far(s.at(nu, nv));
                        if d < best.0 { better = best.0 - d > 1e-9 * best.0; best = (d, nu, nv); break } x *= 0.4; y *= 0.4;
                    }
                    if !better { break }
                }
                (Some(best.1), best.2)
            }
            Surface::Swept { c, d, marks } => {
                let u = if let Curve::Line { o, d: l } = c { let q = sub(p, *o); let k = dot(*l, *d); let den = 1.0 - k * k; if den < 1e-12 { 0.0 } else { (dot(q, *l) - dot(q, *d) * k) / den } }
                    else { c.nearest(marks, |q| { let e = sub(p, q); let k = dot(e, *d); dot(e, e) - k * k }) };
                (Some(u), dot(sub(p, c.at(u)), *d))
            }
            Surface::Turned { c, f, marks } => {
                let l = f.to(p); let r = l[0].hypot(l[1]); let half = |q: V| { let m = f.to(q); [m[0].hypot(m[1]), m[2]] };
                let v = if let Curve::Line { o, d } = c { let (a, b) = (half(*o), half(add(*o, *d))); let e = [b[0] - a[0], b[1] - a[1]]; let n = e[0] * e[0] + e[1] * e[1]; if n < 1e-18 { 0.0 } else { ((r - a[0]) * e[0] + (l[2] - a[1]) * e[1]) / n } }
                    else { c.nearest(marks, |q| { let m = half(q); (m[0] - r).powi(2) + (m[1] - l[2]).powi(2) }) };
                let m = f.to(along(c, v)); let big = marks.iter().map(|m| half(m.1)[0]).fold(0.0, f64::max);
                (turn(l, big).map(|t| t - m[1].atan2(m[0])), v)
            }
        }
    }
    /// whether a whole turn of u can close on one point: that v, above (`up`) or below the loop
    fn pole(&self, up: bool, from: f64) -> Option<f64> {
        match self {
            Surface::Sphere(..) => Some(if up { FRAC_PI_2 } else { -FRAC_PI_2 }),
            Surface::Cone(_, r, t) => { let v = -r / t; ((v > from) == up).then_some(v) }
            Surface::Turned { c, f, .. } => { let (lo, hi, _) = c.range()?; let v = if up { hi } else { lo }; let l = f.to(c.at(v)); (l[0].hypot(l[1]) < 1e-6 * self.scale()[0]).then_some(v) }
            Surface::Spline(s) => { let (lo, hi) = s.v.range(); let v = if up { hi } else { lo }; let (a, b) = s.u.range(); (len(sub(s.at(a, v), s.at((a + b) / 2.0, v))) < 1e-6 * s.size[0] * (b - a)).then_some(v) }
            _ => None,
        }
    }
    /// all of it, for a face without a border: u's and v's ends
    fn whole(&self) -> Option<[[f64; 2]; 2]> {
        match self {
            Surface::Sphere(..) => Some([[-PI, PI], [-FRAC_PI_2, FRAC_PI_2]]), Surface::Torus(..) => Some([[-PI, PI]; 2]),
            Surface::Spline(s) => { let (u, v) = (s.u.range(), s.v.range()); Some([[u.0, u.1], [v.0, v.1]]) }
            Surface::Turned { c, .. } => c.range().map(|r| [[0.0, TAU], [r.0, r.1]]),
            _ => None,
        }
    }
}
/// a closed curve's point past its end is the one a turn before
fn along(c: &Curve, t: f64) -> V { match (c, c.range()) { (Curve::Spline { .. } | Curve::Poly(_), Some((lo, hi, true))) if t < lo || t > hi => c.at(wrap(t, lo, hi)), _ => c.at(t) } }

// ---- a face's triangles ----------------------------------------------------------------------------------------
/// A corner: where on the surface, and the point itself (an edge's own point, never the surface's nearest one).
#[derive(Clone, Copy, Debug)]
struct Pt { u: f64, v: f64, p: V }
type Tris = (Vec<V>, Vec<[u32; 3]>);

fn area(l: &[Pt]) -> f64 { (0..l.len()).map(|i| { let (a, b) = (l[i], l[(i + 1) % l.len()]); a.u * b.v - b.u * a.v }).sum::<f64>() / 2.0 }
fn inside(l: &[Pt], q: &Pt) -> bool { let mut i = false; for k in 0..l.len() { let (a, b) = (l[k], l[(k + 1) % l.len()]); if (a.v > q.v) != (b.v > q.v) && q.u < (b.u - a.u) * (q.v - a.v) / (b.v - a.v) + a.u { i = !i } } i }

/// The triangles of a face: its borders' points (each loop round the face's own normal) on its surface.
fn face(s: &Surface, loops: &[Vec<V>], along_normal: bool, fine: Fine) -> Option<Tris> {
    // two arcs as their one chord: nothing to fill
    if !loops.is_empty() && loops.iter().all(|l| l.len() < 3) { return Some((vec![], vec![])) }
    let (per, size) = (s.period(), s.scale()); let mut flat: Vec<(Vec<Pt>, [i32; 2])> = vec![];
    for l in loops {
        if l.len() < 2 { continue }
        let mut p: Vec<V> = l.clone(); if !along_normal { p.reverse() }
        let mut near = None;
        let raw: Vec<(Option<f64>, f64)> = p.iter().map(|q| { let r = s.uv(*q, near); near = r.0.map(|u| [u, r.1]); r }).collect();
        let first = raw.iter().position(|r| r.0.is_some())?;
        let n = raw.len(); let (mut out, mut at): (Vec<Pt>, [f64; 2]) = (Vec::with_capacity(n + 2), [raw[first].0?, raw[first].1]); let mut blind: Option<usize> = None;
        let start = at;
        for k in 0..=n {
            let i = (first + k) % n; let (u, mut v) = raw[i];
            if per[1] > 0.0 { v = at[1] + step(v - at[1], per[1]) }
            match u {
                Some(u) => {
                    let mut d = if per[0] > 0.0 { step(u - at[0], per[0]) } else { u - at[0] };
                    if let Some(b) = blind.take() {
                        // through a pole: along its edge, which the face has on its left: back over the top, forward under the bottom
                        if per[0] > 0.0 { let up = out[b].v > v; d = if up { -(-d).rem_euclid(per[0]) } else { d.rem_euclid(per[0]) }; if d.abs() < 1e-6 * per[0] || per[0] - d.abs() < 1e-6 * per[0] { d = if up { -per[0] } else { per[0] } } }
                        let q = out[b]; let m = steps(if per[0] > 0.0 { d / per[0] * TAU } else { 0.0 }, 0.0, fine);
                        for j in 1..=m { out.push(Pt { u: q.u + d * j as f64 / m as f64, ..q }) }
                    }
                    at = [at[0] + d, v];
                    if k < n { out.push(Pt { u: at[0], v, p: p[i] }) }
                }
                None if k < n => { if blind.is_none() { out.push(Pt { u: at[0], v, p: p[i] }); blind = Some(out.len() - 1) } at[1] = v }
                None => {}
            }
        }
        let turns = [0, 1].map(|a| if per[a] > 0.0 { ((at[a] - start[a]) / per[a]).round() as i32 } else { 0 });
        if out.len() > 1 { flat.push((out, turns)) }
    }
    let mut swap = false; let bare: Vec<Vec<Pt>>;
    let polys: Vec<Vec<Pt>> = if flat.is_empty() {
        let [[u0, u1], [v0, v1]] = s.whole()?; let t = [per[0], per[1]];
        let n = |a: usize, d: f64| if t[a] > 0.0 || matches!(s, Surface::Sphere(..)) { steps(if a == 0 && t[0] > 0.0 { d / t[0] * TAU } else if t[a] > 0.0 { d / t[a] * TAU } else { d }, d * size[a] / TAU, fine) } else { 8 };
        let (nu, nv) = (n(0, u1 - u0).max(8), n(1, v1 - v0).max(4)); let pt = |i: usize, j: usize| { let (u, v) = (u0 + (u1 - u0) * i as f64 / nu as f64, v0 + (v1 - v0) * j as f64 / nv as f64); Pt { u, v, p: s.at(u, v) } };
        // as rows: the same points on both sides of the seam
        let mut pts: Vec<V> = vec![]; let mut ts = vec![];
        for j in 0..=nv { for i in 0..=nu { pts.push(if i == nu && t[0] > 0.0 { pt(0, j).p } else if j == nv && t[1] > 0.0 { pt(i % nu, 0).p } else { pt(i, j).p }) } }
        for j in 0..nv { for i in 0..nu { let a = (j * (nu + 1) + i) as u32; let b = a + nu as u32 + 1; ts.push([a, a + 1, b + 1]); ts.push([a, b + 1, b]) } }
        if !along_normal { for t in &mut ts { t.swap(1, 2) } }
        return Some((pts, ts));
    } else {
        if flat.iter().any(|l| l.1[1] != 0) {
            // turned about in v: the same with u and v changed over, which turns the loops the other way too
            if flat.iter().any(|l| l.1[0] != 0) { return None }
            swap = true; for l in &mut flat { for p in &mut l.0 { std::mem::swap(&mut p.u, &mut p.v) } l.0.reverse(); l.1 = [-l.1[1], 0] }
        }
        let period = per[swap as usize]; let (mut wound, mut shut): (Vec<_>, Vec<_>) = flat.into_iter().partition(|l| l.1[0] != 0);
        if wound.iter().any(|l| l.1[0].abs() != 1) { return None }
        let mut outer: Vec<Vec<Pt>> = vec![];
        let spot = |u: f64, v: f64| { let (a, b) = if swap { (v, u) } else { (u, v) }; s.at(a, b) };
        // the band between two loops that go all round, or from one to the pole: cut open along a line both its sides share
        let cut = |a: Pt, b: Pt| -> Vec<Pt> {
            let pts: Vec<Pt> = (0..=16).map(|k| { let t = k as f64 / 16.0; let (u, v) = (a.u + (b.u - a.u) * t, a.v + (b.v - a.v) * t); Pt { u, v, p: spot(u, v) } }).collect();
            let keep = thin(&pts.iter().map(|p| p.p).collect::<Vec<_>>(), fine); let mut k = 0;
            pts[1..16].iter().filter(|p| { let hit = keep[k.min(keep.len() - 1)..].iter().position(|q| *q == p.p); if let Some(h) = hit { k += h + 1 } hit.is_some() }).copied().collect()
        };
        wound.sort_by(|a, b| mean(&a.0).total_cmp(&mean(&b.0)));
        while !wound.is_empty() {
            let (mut a, turn) = wound.remove(0);
            if turn[0] > 0 && !wound.is_empty() && wound[0].1[0] < 0 {
                let mut b = wound.remove(0).0; let a0 = a[0]; let end = a0.u + period;
                let k = (0..b.len()).min_by(|x, y| step(b[*x].u - end, period).abs().total_cmp(&step(b[*y].u - end, period).abs()))?;
                // from there on, its turns going on
                let shift = end + step(b[k].u - end, period) - b[k].u; let m = b.len();
                let turned: Vec<Pt> = (0..=m).map(|i| { let q = b[(k + i) % m]; Pt { u: q.u + shift - if k + i >= m { period } else { 0.0 }, ..q } }).collect(); b = turned;
                let side = cut(Pt { u: end, ..a0 }, b[0]);
                a.push(Pt { u: end, ..a0 }); a.extend(side.iter().copied()); a.extend(b.iter().copied()); a.extend(side.iter().rev().map(|p| Pt { u: p.u - period, ..*p }));
            } else {
                if swap { return None }
                let up = turn[0] > 0; let a0 = a[0]; let v = s.pole(up, mean(&a))?; let tip = s.at(a0.u, v); let end = a0.u + period * turn[0] as f64;
                let side = cut(Pt { u: end, ..a0 }, Pt { u: end, v, p: tip }); let n = a.len().clamp(8, 64);
                a.push(Pt { u: end, ..a0 }); a.extend(side.iter().copied()); a.extend((0..=n).map(|i| Pt { u: end + (a0.u - end) * i as f64 / n as f64, v, p: tip }));
                a.extend(side.iter().rev().map(|p| Pt { u: p.u - (end - a0.u), ..*p }));
            }
            outer.push(a);
        }
        if outer.is_empty() {
            let big = (0..shut.len()).max_by(|a, b| area(&shut[*a].0).abs().total_cmp(&area(&shut[*b].0).abs()))?; outer.push(shut.remove(big).0);
            if area(&outer[0]) < 0.0 && !matches!(s, Surface::Sphere(..) | Surface::Torus(..)) { outer[0].reverse() }
            if area(&outer[0]) < 0.0 { return None } // all of a ball but this: the whole model brings it
        }
        // each hole into the piece it is in, a turn away if need be
        let mut polys = outer; bare = polys.clone();
        let n = polys.len(); let mut holes: Vec<Vec<Vec<Pt>>> = vec![vec![]; n];
        for (mut h, _) in shut {
            if h.len() < 3 || area(&h).abs() < 1e-14 { continue }
            let mut put = None;
            'find: for (i, o) in polys.iter().enumerate() { for k in [0.0, 1.0, -1.0, 2.0, -2.0] { if k != 0.0 && period == 0.0 { continue } let q = Pt { u: h[0].u + k * period, ..h[0] }; if inside(o, &q) { put = Some((i, k * period)); break 'find } } }
            let Some((i, du)) = put else { continue };
            for p in &mut h { p.u += du } if area(&h) > 0.0 { h.reverse() } holes[i].push(h);
        }
        for (o, hs) in polys.iter_mut().zip(holes) { if !hs.is_empty() { bridge(o, hs) } }
        polys
    };
    let (ku, kv) = if swap { (size[1], size[0]) } else { (size[0], size[1]) };
    let (mut pts, mut out) = (vec![], vec![]);
    for (poly, bare) in polys.iter().zip(&bare) {
        let flat = |p: &[Pt]| -> Vec<[f64; 2]> { p.iter().map(|p| [p.u * ku, p.v * kv]).collect() };
        // a border its holes cannot be joined to is drawn without them: a panel with no holes is nearer than no panel
        let (mut xy, mut poly) = (flat(poly), poly); let mut ts = ears(&xy);
        if ts.is_none() { poly = bare; xy = flat(bare); ts = ears(&xy) } let mut p3: Vec<V> = poly.iter().map(|p| p.p).collect();
        let mut ts = ts?;
        if !matches!(s, Surface::Plane(_)) { refine(&mut xy, &mut p3, &mut ts, fine, |x, y| { let (u, v) = (x / ku, y / kv); let (u, v) = if swap { (v, u) } else { (u, v) }; s.at(u, v) }) }
        let base = pts.len() as u32; pts.extend(p3);
        out.extend(ts.into_iter().filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]).map(|[a, b, c]| if along_normal != swap { [a + base, b + base, c + base] } else { [a + base, c + base, b + base] }));
    }
    Some((pts, out))
}
fn mean(l: &[Pt]) -> f64 { l.iter().map(|p| p.v).sum::<f64>() / l.len() as f64 }
/// the shortest way round for a difference
fn step(d: f64, period: f64) -> f64 { d - period * (d / period).round() }

/// The holes joined to the border by a line there and back each, so one loop goes round it all (the rightmost hole first).
fn bridge(o: &mut Vec<Pt>, mut holes: Vec<Vec<Pt>>) {
    let most = |h: &[Pt]| (0..h.len()).max_by(|a, b| h[*a].u.total_cmp(&h[*b].u)).unwrap_or(0);
    holes.sort_by(|a, b| b[most(b)].u.total_cmp(&a[most(a)].u));
    for h in holes {
        let k = most(&h); let m = h[k];
        // the nearest border line to its right, then the corner of it that is seen
        let (mut best, mut at) = (f64::INFINITY, None); let n = o.len();
        for i in 0..n {
            let (a, b) = (o[i], o[(i + 1) % n]); if (a.v > m.v) == (b.v > m.v) && a.v != m.v { continue }
            let x = if a.v == b.v { a.u.min(b.u).max(m.u) } else { a.u + (b.u - a.u) * (m.v - a.v) / (b.v - a.v) };
            if x >= m.u - 1e-12 && x < best && (a.v.min(b.v)..=a.v.max(b.v)).contains(&m.v) { best = x; at = Some(if a.u > b.u { i } else { (i + 1) % n }) }
        }
        let Some(mut c) = at else { continue };
        let corner = o[c]; let hit = Pt { u: best, ..m };
        let side = |a: &Pt, b: &Pt, p: &Pt| (b.u - a.u) * (p.v - a.v) - (b.v - a.v) * (p.u - a.u);
        let mut slant = f64::INFINITY;
        for i in 0..n {
            let p = o[i]; if p.u < m.u || i == c || (p.u == corner.u && p.v == corner.v) { continue }
            let (x, y, z) = (side(&m, &hit, &p), side(&hit, &corner, &p), side(&corner, &m, &p));
            if !((x >= 0.0 && y >= 0.0 && z >= 0.0) || (x <= 0.0 && y <= 0.0 && z <= 0.0)) { continue }
            let (a, b) = (o[(i + n - 1) % n], o[(i + 1) % n]); if side(&a, &p, &b) > 0.0 { continue } // only a corner that points in can hide another
            let t = (p.v - m.v).abs() / (p.u - m.u).max(1e-300); if t < slant { slant = t; c = i }
        }
        // an earlier line doubled its corners: of those at this place, the one whose own side of the border the hole is on
        let sees = |i: usize| { let (a, p, b) = (&o[(i + n - 1) % n], &o[i], &o[(i + 1) % n]); let (x, y) = (side(a, p, &m), side(p, b, &m)); if side(a, p, b) >= 0.0 { x >= 0.0 && y >= 0.0 } else { x >= 0.0 || y >= 0.0 } };
        if !sees(c) { if let Some(i) = (0..n).find(|i| o[*i].u == o[c].u && o[*i].v == o[c].v && sees(*i)) { c = i } }
        let back = o[c]; let ring: Vec<Pt> = (0..=h.len()).map(|i| h[(k + i) % h.len()]).chain([back]).collect();
        o.splice(c + 1..c + 1, ring);
    }
}
/// A simple polygon's triangles, ear by ear; None when it is none. Turned either way, they come out counter-clockwise.
fn ears(p: &[[f64; 2]]) -> Option<Vec<[u32; 3]>> {
    let n = p.len(); if n < 3 { return None }
    let turn = |a: usize, b: usize, c: usize| (p[b][0] - p[a][0]) * (p[c][1] - p[a][1]) - (p[b][1] - p[a][1]) * (p[c][0] - p[a][0]);
    let whole: f64 = (0..n).map(|i| { let j = (i + 1) % n; (p[i][0] - p[0][0]) * (p[j][1] - p[0][1]) - (p[j][0] - p[0][0]) * (p[i][1] - p[0][1]) }).sum();
    let (mut next, mut prev): (Vec<usize>, Vec<usize>) = ((0..n).map(|i| (i + 1) % n).collect(), (0..n).map(|i| (i + n - 1) % n).collect());
    if whole < 0.0 { std::mem::swap(&mut next, &mut prev) }
    let eps = whole.abs() * 1e-12; let same = |a: usize, b: usize| p[a] == p[b];
    // only a corner that points in can lie in an ear
    let mut dents: Vec<usize> = (0..n).filter(|i| turn(prev[*i], *i, next[*i]) <= eps).collect();
    let (mut out, mut left, mut i, mut idle, mut lax) = (Vec::with_capacity(n), n, 0, 0, 0);
    let mut gone = vec![false; n];
    while left > 3 {
        let (a, c) = (prev[i], next[i]); let t = turn(a, i, c);
        let ear = if lax == 0 && t.abs() <= eps && (same(a, i) || same(i, c)) { true } else if t <= if lax > 1 { f64::NEG_INFINITY } else { eps } { false } else {
            let (lo, hi) = ([0, 1].map(|k| p[a][k].min(p[i][k]).min(p[c][k])), [0, 1].map(|k| p[a][k].max(p[i][k]).max(p[c][k])));
            lax > 0 || !dents.iter().any(|q| { let q = *q;
                !gone[q] && q != a && q != i && q != c && (0..2).all(|k| p[q][k] >= lo[k] && p[q][k] <= hi[k]) && !same(q, a) && !same(q, i) && !same(q, c)
                    && turn(a, i, q) >= -eps && turn(i, c, q) >= -eps && turn(c, a, q) >= -eps })
        };
        if ear {
            if t > eps || lax > 0 { out.push([a as u32, i as u32, c as u32]) } else { out.push([a as u32, i as u32, c as u32]) }
            next[a] = c; prev[c] = a; gone[i] = true; left -= 1; idle = 0; lax = 0;
            if dents.len() > 64 && dents.len() > 2 * left { dents.retain(|q| !gone[*q]) }
            // every other ear: long thin fans look worse
            i = next[c];
        } else {
            i = c; idle += 1;
            if idle > left { idle = 0; lax += 1; if lax > 2 { return None } }
        }
    }
    out.push([prev[i] as u32, i as u32, next[i] as u32]);
    let sum: f64 = out.iter().map(|t| turn(t[0] as usize, t[1] as usize, t[2] as usize).abs()).sum();
    (sum <= whole.abs() * 1.02 + 1e-300).then_some(out)
}
/// A curved face's triangles turned to fit it, and split inside where they stand off it. A border line is never split: its
/// neighbour has the same one.
fn refine(xy: &mut Vec<[f64; 2]>, p: &mut Vec<V>, ts: &mut Vec<[u32; 3]>, d: Fine, at: impl Fn(f64, f64) -> V) {
    flip(xy, ts);
    for _ in 0..7 {
        let mut sides: HashMap<(u32, u32), u8> = HashMap::with_capacity(ts.len() * 2);
        for t in ts.iter() { for k in 0..3 { let (a, b) = (t[k], t[(k + 1) % 3]); *sides.entry((a.min(b), a.max(b))).or_default() += 1 } }
        let mut mids: HashMap<(u32, u32), u32> = HashMap::new(); let mut order: Vec<_> = sides.into_iter().filter(|s| s.1 == 2).map(|s| s.0).collect(); order.sort_unstable();
        for (a, b) in order {
            let (i, j) = (a as usize, b as usize); let m = [(xy[i][0] + xy[j][0]) / 2.0, (xy[i][1] + xy[j][1]) / 2.0]; let q = at(m[0], m[1]);
            let (off, long) = (len(sub(q, lerp(p[i], p[j], 0.5))), len(sub(p[i], p[j])));
            if off > d.sag || off > 1.05 * d.bow() * long && off > UNSEEN * d.sag { mids.insert((a, b), xy.len() as u32); xy.push(m); p.push(q) }
        }
        if mids.is_empty() || ts.len() > 40_000 { break }
        let mut out = Vec::with_capacity(ts.len() * 2);
        for t in ts.iter() {
            let m: [Option<u32>; 3] = std::array::from_fn(|k| { let (a, b) = (t[k], t[(k + 1) % 3]); mids.get(&(a.min(b), a.max(b))).copied() });
            let n = m.iter().flatten().count(); let r = match n { 1 => m.iter().position(|m| m.is_some()).unwrap_or(0), 2 => (m.iter().position(|m| m.is_none()).unwrap_or(0) + 1) % 3, _ => 0 };
            let (a, b, c, x, y, z) = (t[r], t[(r + 1) % 3], t[(r + 2) % 3], m[r], m[(r + 1) % 3], m[(r + 2) % 3]);
            match (x, y, z) {
                (Some(x), Some(y), Some(z)) => out.extend([[a, x, z], [x, b, y], [z, y, c], [x, y, z]]),
                (Some(x), Some(y), None) => out.extend([[x, b, y], [a, x, y], [a, y, c]]),
                (Some(x), None, None) => out.extend([[a, x, c], [x, b, c]]),
                _ => out.push(*t),
            }
        }
        *ts = out; flip(xy, ts);
    }
}
/// Each pair of triangles across an inner line given the better of its two diagonals (Delaunay), until none changes.
fn flip(p: &[[f64; 2]], ts: &mut [[u32; 3]]) {
    let turn = |a: u32, b: u32, c: u32| { let (a, b, c) = (p[a as usize], p[b as usize], p[c as usize]); (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]) };
    let circle = |a: u32, b: u32, c: u32, d: u32| {
        let d = p[d as usize]; let r = [a, b, c].map(|q| { let q = p[q as usize]; let (x, y) = (q[0] - d[0], q[1] - d[1]); [x, y, x * x + y * y] });
        r[0][0] * (r[1][1] * r[2][2] - r[1][2] * r[2][1]) - r[0][1] * (r[1][0] * r[2][2] - r[1][2] * r[2][0]) + r[0][2] * (r[1][0] * r[2][1] - r[1][1] * r[2][0])
    };
    if ts.len() < 2 { return }
    for _ in 0..12 {
        let mut by: HashMap<(u32, u32), (usize, u32)> = HashMap::with_capacity(ts.len() * 2); let mut moved = vec![false; ts.len()]; let mut any = false;
        for i in 0..ts.len() { for k in 0..3 {
            if moved[i] { break }
            let (a, b, c) = (ts[i][k], ts[i][(k + 1) % 3], ts[i][(k + 2) % 3]);
            if let Some((j, d)) = by.get(&(b, a)).copied().filter(|(j, d)| !moved[*j] && *j != i && c != *d) {
                // a, b shared; c left of a to b, d right of it
                let (n, m) = (turn(d, b, c), turn(d, c, a)); let whole = (n + m).abs();
                if n > 1e-9 * whole && m > 1e-9 * whole {
                    let now = (turn(a, b, c), turn(b, a, d));
                    let x = circle(a, b, c, d); let big = { let (a, c) = (p[a as usize], p[c as usize]); (a[0] - c[0]).powi(2) + (a[1] - c[1]).powi(2) };
                    if x > 1e-9 * big * whole || now.0 <= 1e-9 * whole || now.1 <= 1e-9 * whole { ts[i] = [d, b, c]; ts[j] = [d, c, a]; moved[i] = true; moved[j] = true; any = true; continue }
                }
            }
            by.insert((a, b), (i, c));
        } }
        if !any { break }
    }
}

// ---- the model -------------------------------------------------------------------------------------------------
/// A face to draw: its record, its solid's or shell's colour, whether its shell turns it over.
#[derive(Clone, Copy)]
struct Skin { id: u32, color: Option<u32>, over: bool }
struct Leaf { rep: usize, at: Place, tint: u32, lone: Option<u32> }
struct Model { leaves: Vec<Leaf>, reps: Vec<(u32, Vec<Skin>, f64)> }

const PAL: [V; 6] = [[0.62, 0.66, 0.72], [0.74, 0.68, 0.58], [0.52, 0.62, 0.52], [0.7, 0.58, 0.64], [0.58, 0.7, 0.72], [0.8, 0.8, 0.8]];
/// A STEP's display colour as the wire's: linear light (glb.rs).
fn rgb(c: V) -> u32 { let k = |x: f64| { let x = x.clamp(0.0, 1.0); ((if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }) * 255.0 + 0.5) as u32 }; k(c[0]) << 16 | k(c[1]) << 8 | k(c[2]) }

struct Walk<'f, 'a> {
    f: &'f File<'a>, colors: HashMap<u32, u32>, rep_of: HashMap<u32, u32>, kids: HashMap<u32, Vec<(u32, u32)>>, place: HashMap<u32, (u32, u32, u32)>, links: HashMap<u32, Vec<u32>>, /** the colour of one use of a part */ worn: HashMap<u32, u32>,
    units: HashMap<u32, (f64, f64)>, slots: HashMap<u32, usize>, out: Model, plain: usize,
}
impl<'a> Walk<'_, 'a> {
    /// a style's surface colour as the wire has them (0xTTRRGGBB); FreeCAD's default grey-blue is no colour
    fn style(f: &File, id: u32, deep: usize, clear: &mut f64) -> Option<u32> {
        let (n, mut c) = f.ent(id)?; if deep > 10 { return None }
        match n {
            b"COLOUR_RGB" => { c.skip()?; let (r, g, b) = (c.num()?, c.num()?, c.num()?); let d = |a: f64, b: f64| (a - b).abs() < 0.01; if d(r, 0.8) && d(g, 0.8) && d(b, 0.901961) { return None } Some(rgb([r, g, b])) }
            b"DRAUGHTING_PRE_DEFINED_COLOUR" | b"PRE_DEFINED_COLOUR" => { c.ws(); let t = c.b[c.i..].split(|b| *b == b'\'').nth(1)?; Some(match t { b"red" => 0xff0000, b"green" => 0x00ff00, b"blue" => 0x0000ff, b"yellow" => 0xffff00, b"magenta" => 0xff00ff, b"cyan" => 0x00ffff, b"black" => 0, b"white" => 0xffffff, _ => return None }) }
            b"SURFACE_STYLE_TRANSPARENT" => { *clear = c.measure()?; None }
            b"PRESENTATION_STYLE_ASSIGNMENT" | b"PRESENTATION_STYLE_BY_CONTEXT" | b"SURFACE_STYLE_USAGE" | b"SURFACE_SIDE_STYLE" | b"SURFACE_STYLE_FILL_AREA" | b"FILL_AREA_STYLE" | b"FILL_AREA_STYLE_COLOUR" | b"SURFACE_STYLE_RENDERING" | b"SURFACE_STYLE_RENDERING_WITH_PROPERTIES" => {
                let mut got = None;
                while c.peek() != 0 { if c.peek() == b'#' { if let Some(i) = c.id() { got = Walk::style(f, i, deep + 1, clear).or(got) } } else if c.peek() == b'\'' { c.skip()? } else { c.i += 1 } }
                got
            }
            _ => None,
        }
    }
    /// a representation's millimetres a unit, and radians an angle unit
    fn unit(&mut self, rep: u32) -> (f64, f64) {
        let f = self.f; let Some(ctx) = f.ent(rep).and_then(|(_, mut c)| { c.skips(2)?; c.id() }) else { return (1.0, 1.0) };
        if let Some(u) = self.units.get(&ctx) { return *u }
        let (mut l, mut a) = (1.0, 1.0);
        if let Some(mut c) = f.arg(ctx, b"GLOBAL_UNIT_ASSIGNED_CONTEXT") { for u in c.ids() {
            let len = f.arg(u, b"LENGTH_UNIT").is_some(); if !len && f.arg(u, b"PLANE_ANGLE_UNIT").is_none() { continue }
            let Some(k) = scale(f, u, 0) else { continue }; if len { l = k * 1000.0 } else { a = k }
        } }
        self.units.insert(ctx, (l, a)); (l, a)
    }
    fn skins(&self, id: u32, color: Option<u32>, over: bool, deep: usize, out: &mut Vec<Skin>) {
        let Some((n, mut c)) = self.f.ent(id) else { return }; if deep > 8 || c.skip().is_none() { return }
        let color = self.colors.get(&id).copied().or(color);
        match n {
            b"ADVANCED_FACE" | b"FACE_SURFACE" => out.push(Skin { id, color, over }),
            b"MANIFOLD_SOLID_BREP" | b"FACETED_BREP" => if let Some(s) = c.id() { self.skins(s, color, over, deep + 1, out) },
            b"BREP_WITH_VOIDS" => { if let Some(s) = c.id() { self.skins(s, color, over, deep + 1, out) } for s in c.ids() { self.skins(s, color, over, deep + 1, out) } }
            b"ORIENTED_CLOSED_SHELL" | b"ORIENTED_OPEN_SHELL" => { let _ = c.skip(); if let Some(s) = c.id() { let same = c.yes(); self.skins(s, color, over == same, deep + 1, out) } }
            b"CLOSED_SHELL" | b"OPEN_SHELL" | b"CONNECTED_FACE_SET" | b"SHELL_BASED_SURFACE_MODEL" | b"FACE_BASED_SURFACE_MODEL" => for s in c.ids() { self.skins(s, color, over, deep + 1, out) },
            _ => {}
        }
    }
    /// What a representation shows, at `at`: its own faces, those of the ones linked to it, and its mapped ones.
    fn rep(&mut self, rep: u32, at: Place, deep: usize, seen: &mut Vec<u32>, parent: Option<u32>) -> Option<()> {
        // (a part of many shapes links them all to one: `seen` grows with them, the depth does not)
        if seen.contains(&rep) || deep > DEEP { return Some(()) }
        if self.out.leaves.len() > MOST_LEAVES { return None }
        seen.push(rep); let depth = seen.len(); let (mm, _) = self.unit(rep);
        let items = self.f.ent(rep).and_then(|(_, mut c)| { c.skip()?; Some(c.ids()) }).unwrap_or_default();
        let color = self.colors.get(&rep).copied().or(parent);
        let slot = match self.slots.get(&rep) { Some(s) => *s, None => {
            let mut skins = vec![]; for i in &items { self.skins(*i, None, false, 0, &mut skins) }
            let s = self.out.reps.len(); self.out.reps.push((rep, skins, mm)); self.slots.insert(rep, s); s
        } };
        if !self.out.reps[slot].1.is_empty() {
            // a leaf of one coloured solid has that colour; one without any takes the next tint, as the mesher's
            let solids: Vec<&u32> = items.iter().filter(|i| self.f.ent(**i).is_some_and(|e| e.0.ends_with(b"BREP") || e.0 == b"BREP_WITH_VOIDS" || e.0 == b"SHELL_BASED_SURFACE_MODEL")).collect();
            let lone = match solids[..] { [one] => self.colors.get(one).copied(), _ => None }; let own = color.or(lone);
            let tint = own.unwrap_or_else(|| { self.plain += 1; rgb(PAL[(self.plain - 1) % 6]) });
            self.out.leaves.push(Leaf { rep: slot, at, tint, lone: color });
        }
        for i in items { if let Some(mut c) = self.f.arg(i, b"MAPPED_ITEM") {
            c.skip()?; let (Some(map), Some(to)) = (c.id(), c.id()) else { continue }; let Some(mut m) = self.f.arg(map, b"REPRESENTATION_MAP") else { continue };
            let (Some(from), Some(of)) = (m.id(), m.id()) else { continue }; let (Some(a), Some(b)) = (self.f.frame(from), self.f.frame(to)) else { continue };
            let k = self.unit(of).0; let t = moved(a, k, b, mm); self.rep(of, at.then(&t), deep + 1, seen, color)?; seen.truncate(depth);
        } }
        for l in self.links.get(&rep).cloned().unwrap_or_default() { if !seen.contains(&l) { self.rep(l, at, deep + 1, seen, color)?; } }
        Some(())
    }
    fn product(&mut self, pd: u32, at: Place, way: &mut Vec<u32>, color: Option<u32>) -> Option<()> {
        if way.contains(&pd) || way.len() > DEEP || self.out.leaves.len() > MOST_LEAVES { return None }
        way.push(pd);
        for (usage, child) in self.kids.get(&pd).cloned().unwrap_or_default() {
            let t = match self.place.get(&usage).copied() {
                Some((r1, r2, t)) => {
                    let mut c = self.f.arg(t, b"ITEM_DEFINED_TRANSFORMATION")?; c.skips(2)?; let (a, b) = (self.f.frame(c.id()?)?, self.f.frame(c.id()?)?);
                    let (u1, u2) = (self.unit(r1).0, self.unit(r2).0); let t = moved(a, u1, b, u2);
                    // written the other way round by some: the first is the parent's
                    if self.rep_of.get(&pd) == Some(&r1) && self.rep_of.get(&child) != Some(&r1) { t.inverse() } else { t }
                }
                None => Place::ID,
            };
            let worn = self.worn.get(&usage).copied().or(color); self.product(child, at.then(&t), way, worn)?;
        }
        // its own shapes after the parts it places, as the mesher has them (the tints go by it); what it places is reached through its uses, never through a link as well
        if let Some(rep) = self.rep_of.get(&pd).copied() { self.rep(rep, at, 0, &mut vec![], color)? }
        way.pop(); Some(())
    }
}
/// from `a` (in units of `ka` mm) to `b`
fn moved(mut a: Frame, ka: f64, mut b: Frame, kb: f64) -> Place { a.o = mul(a.o, ka); b.o = mul(b.o, kb); Place::of(&b).then(&Place::of(&a).inverse()) }
/// a unit in metres or radians
fn scale(f: &File, id: u32, deep: usize) -> Option<f64> {
    if deep > 4 { return None }
    if let Some(mut c) = f.arg(id, b"SI_UNIT") {
        return Some(match c.word() { b"KILO" => 1e3, b"DECI" => 1e-1, b"CENTI" => 1e-2, b"MILLI" => 1e-3, b"MICRO" => 1e-6, b"NANO" => 1e-9, _ => 1.0 });
    }
    let mut c = f.arg(id, b"CONVERSION_BASED_UNIT")?; c.skip()?; let m = c.id()?;
    let mut c = ["LENGTH_MEASURE_WITH_UNIT", "PLANE_ANGLE_MEASURE_WITH_UNIT", "MEASURE_WITH_UNIT"].iter().find_map(|k| f.arg(m, k.as_bytes()))?;
    let k = c.measure()?; Some(k * scale(f, c.id()?, deep + 1)?)
}

fn model(f: &File) -> Option<Model> {
    let mut w = Walk { f, colors: HashMap::new(), rep_of: HashMap::new(), kids: HashMap::new(), place: HashMap::new(), links: HashMap::new(), worn: HashMap::new(), units: HashMap::new(), slots: HashMap::new(), out: Model { leaves: vec![], reps: vec![] }, plain: 0 };
    let mut of_use: HashMap<u32, u32> = HashMap::new(); // what a shape representation is the shape of: a part, or one use of it
    for s in &f.roots.shapes { let Some((_, mut c)) = f.ent(*s) else { continue }; let (Some(pds), Some(rep)) = (c.id(), c.id()) else { continue };
        if let Some(pd) = f.arg(pds, b"PRODUCT_DEFINITION_SHAPE").and_then(|mut c| { c.skips(2)?; c.id() }) { w.rep_of.entry(pd).or_insert(rep); of_use.insert(rep, pd); } }
    let mut styles: HashMap<u32, Option<u32>> = HashMap::new();
    for s in &f.roots.styles {
        let Some((_, mut c)) = f.ent(*s) else { continue }; c.skip()?; let by = c.ids(); let Some(of) = c.id() else { continue };
        // a style for one use of the part only, said by that use's own shape
        let worn = by.iter().find_map(|b| { let mut c = f.arg(*b, b"PRESENTATION_STYLE_BY_CONTEXT")?; c.skip()?; of_use.get(&c.id()?).copied() }).filter(|u| f.arg(*u, b"NEXT_ASSEMBLY_USAGE_OCCURRENCE").is_some());
        let got = by.into_iter().find_map(|b| *styles.entry(b).or_insert_with(|| { let mut clear = 0.0; Walk::style(f, b, 0, &mut clear).map(|c| c | ((clear.clamp(0.0, 1.0) * 255.0).round() as u32) << 24) }));
        if let Some(c) = got { match worn { Some(u) => { w.worn.entry(u).or_insert(c); } None => { w.colors.insert(of, c); } } }
    }
    let mut below = HashSet::new();
    for u in &f.roots.uses { let Some((_, mut c)) = f.ent(*u) else { continue }; c.skips(3)?; let (Some(up), Some(down)) = (c.id(), c.id()) else { continue }; w.kids.entry(up).or_default().push((*u, down)); below.insert(down); }
    for p in &f.roots.places {
        let Some((_, mut c)) = f.ent(*p) else { continue }; let (Some(rel), Some(pds)) = (c.id(), c.id()) else { continue };
        let Some(usage) = f.arg(pds, b"PRODUCT_DEFINITION_SHAPE").and_then(|mut c| { c.skips(2)?; c.id() }) else { continue };
        let (Some(mut r), Some(mut t)) = (f.arg(rel, b"REPRESENTATION_RELATIONSHIP"), f.arg(rel, b"REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION")) else { continue };
        r.skips(2)?; if let (Some(a), Some(b), Some(t)) = (r.id(), r.id(), t.id()) { w.place.insert(usage, (a, b, t)); }
    }
    for l in &f.roots.links { let Some((_, mut c)) = f.ent(*l) else { continue }; c.skips(2)?; if let (Some(a), Some(b)) = (c.id(), c.id()) { w.links.entry(a).or_default().push(b); w.links.entry(b).or_default().push(a); } }
    let mut tops: Vec<u32> = w.rep_of.keys().chain(w.kids.keys()).copied().filter(|p| !below.contains(p)).collect(); tops.sort_unstable(); tops.dedup();
    for t in tops { w.product(t, Place::ID, &mut vec![], None)? }
    (!w.out.leaves.is_empty()).then_some(w.out)
}

/// A face's loops as points: each round the face's own normal. Some loop that is only a point says nothing.
fn loops(f: &File, id: u32, edges: &[u32], lines: &[Option<Vec<V>>]) -> Option<(Vec<Vec<V>>, u32, bool)> {
    let (_, mut c) = f.ent(id)?; c.skip()?; let bounds = c.ids(); let surface = c.id()?; let same = c.yes(); let mut out = vec![];
    for b in bounds {
        let (_, mut c) = f.ent(b)?; c.skip()?; let l = c.id()?; let way = c.yes(); let (n, mut c) = f.ent(l)?; c.skip()?;
        let mut p: Vec<V> = vec![];
        match n {
            b"EDGE_LOOP" => for o in c.ids() {
                let mut c = f.arg(o, b"ORIENTED_EDGE")?; c.skips(3)?; let e = c.id()?; let fwd = c.yes(); let e = lines[edges.binary_search(&e).ok()?].as_ref()?;
                if fwd { p.extend_from_slice(&e[..e.len() - 1]) } else { p.extend(e[1..].iter().rev()) }
            },
            b"POLY_LOOP" => for i in c.ids() { p.push(f.point(i)?) },
            _ => continue,
        }
        p.dedup(); if p.len() > 1 { if !way { p.reverse() } out.push(p) }
    }
    Some((out, surface, same))
}

/// A STEP's first picture from its text, or why there is none. `stop` ends it at once (the file was closed, or the real model is there).
pub fn rough(b: &[u8], d: Detail, stop: &AtomicBool) -> Result<Rough, &'static str> {
    let halt = || if stop.load(Ordering::Relaxed) { Err("stopped") } else { Ok(()) };
    let f = File::open(b).ok_or("no records to read")?; halt()?;
    let m = model(&f).ok_or("no faces to draw")?; halt()?;
    // how big it is: every vertex where it stands
    let angle = { let mut w = 1.0; if let Some(r) = m.reps.first() { let mut k = Walk { f: &f, colors: HashMap::new(), rep_of: HashMap::new(), kids: HashMap::new(), place: HashMap::new(), links: HashMap::new(), worn: HashMap::new(), units: HashMap::new(), slots: HashMap::new(), out: Model { leaves: vec![], reps: vec![] }, plain: 0 }; w = k.unit(r.0).1 } w };
    let mut edges = f.roots.edges.clone(); edges.sort_unstable(); edges.dedup();
    let jobs: Vec<(usize, Skin)> = m.reps.iter().enumerate().flat_map(|(r, x)| x.1.iter().map(move |s| (r, *s))).collect();
    let of = jobs.len(); if of == 0 { return Err("no faces to draw") }
    let straight: Vec<Option<Vec<V>>> = par(edges.len(), 512, |i| { let mut c = f.arg(edges[i], b"EDGE_CURVE")?; c.skip()?; Some(vec![f.vertex(c.id()?)?, f.vertex(c.id()?)?]) }); halt()?;
    let reach: Vec<Option<([f64; 3], [f64; 3])>> = {
        let each = par(jobs.len(), 64, |i| { let (l, ..) = loops(&f, jobs[i].1.id, &edges, &straight)?; span(l.iter().flatten().copied()) });
        let mut v = vec![None; m.reps.len()]; for (j, e) in jobs.iter().zip(each) { v[j.0] = both(v[j.0], e) } v
    };
    drop(straight); halt()?;
    let boxes: Vec<_> = m.leaves.iter().map(|l| reach[l.rep].map(|(a, b)| { let k = m.reps[l.rep].2; span((0..8).map(|i| l.at.at(mul([if i & 1 > 0 { a[0] } else { b[0] }, if i & 2 > 0 { a[1] } else { b[1] }, if i & 4 > 0 { a[2] } else { b[2] }], k)))) }).unwrap_or(None)).collect();
    let all = boxes.iter().fold(None, |a, b| both(a, *b)).ok_or("no size")?; let diagonal = len(sub(all.1, all.0)); if !(diagonal > 0.0 && diagonal.is_finite()) { return Err("no size") }
    let mut times = vec![0usize; m.reps.len()]; for l in &m.leaves { times[l.rep] += 1 }
    // the biggest parts first: what there is no room for even at a few triangles a face waits for the whole model
    let mut first = vec![0usize; m.reps.len() + 1]; for j in &jobs { first[j.0 + 1] += 1 } for i in 0..m.reps.len() { first[i + 1] += first[i] }
    let mut order: Vec<usize> = (0..m.leaves.len()).collect(); let size = |i: usize| boxes[i].map_or(0.0, |b| len(sub(b.1, b.0)));
    order.sort_by(|a, b| size(*b).total_cmp(&size(*a)));
    let pick = |cost: &dyn Fn(usize) -> usize| { let (mut show, mut sum, mut any) = (vec![false; m.leaves.len()], 0, false); for i in &order { let c = cost(m.leaves[*i].rep); if !any || sum + c <= d.most { sum += c; show[*i] = true; any = true } } show };
    let mut show = pick(&|r| (first[r + 1] - first[r]) * 3);
    let mut pass = 0;
    while pass < WIDE.len() {
        let wide = WIDE[pass];
        let sag = d.sag * diagonal * [1.0, 2.0, 4.0][pass];
        let mut used = vec![false; m.reps.len()]; for (l, s) in m.leaves.iter().zip(&show) { used[l.rep] |= s }
        let lines: Vec<Option<Vec<V>>> = par(edges.len(), 128, |i| edge(&f, edges[i], Fine { sag: sag / m.reps[0].2, wide })); halt()?;
        let made: Vec<Option<Tris>> = par(jobs.len(), 16, |i| {
            let (r, s) = jobs[i]; if !used[r] { return Some((vec![], vec![])) } if stop.load(Ordering::Relaxed) { return None }
            let (l, surface, same) = loops(&f, s.id, &edges, &lines)?; let t = face(&Surface::read(&f, surface, angle, 0)?, &l, same, Fine { sag: sag / m.reps[r].2, wide })?;
            t.0.iter().flatten().all(|x| x.is_finite()).then_some(t) }); halt()?;
        let missed = made.iter().filter(|t| t.is_none()).count();
        if missed as f64 > of as f64 * MOST_MISSED { return Err("too much of it is of kinds this does not read") }
        let mut by = vec![0usize; m.reps.len()]; for (j, t) in jobs.iter().zip(&made) { by[j.0] += t.as_ref().map_or(0, |t| t.1.len()) }
        let count: usize = m.leaves.iter().zip(&show).filter(|l| *l.1).map(|l| by[l.0.rep]).sum();
        if count > d.most { if pass + 1 < WIDE.len() { pass = if count > 2 * d.most { 2 } else { pass + 1 }; continue } show = pick(&|r| if used[r] { by[r] } else { usize::MAX / 2 }); }
        let out = build(&m, &jobs, &made, &show, missed, of);
        return if out.tris.is_empty() { Err("nothing to draw") } else { Ok(out) };
    }
    Err("nothing to draw")
}
type Span = Option<(V, V)>;
fn span(p: impl Iterator<Item = V>) -> Span { p.fold(None, |s, p| both(s, Some((p, p)))) }
fn both(a: Span, b: Span) -> Span { match (a, b) { (Some(a), Some(b)) => Some((std::array::from_fn(|k| a.0[k].min(b.0[k])), std::array::from_fn(|k| a.1[k].max(b.1[k])))), (a, b) => a.or(b) } }

fn build(m: &Model, jobs: &[(usize, Skin)], made: &[Option<Tris>], show: &[bool], missed: usize, of: usize) -> Rough {
    let mut first = vec![0; m.reps.len() + 1]; for j in jobs { first[j.0 + 1] += 1 } for i in 0..m.reps.len() { first[i + 1] += first[i] }
    let mut out = Rough { tris: vec![], faces: vec![], same: vec![], missed, of }; let mut next = 0u32;
    let mut groups: Vec<(usize, u32, Option<u32>, Vec<usize>)> = vec![]; let mut at: HashMap<(usize, u32, Option<u32>), usize> = HashMap::new();
    for (i, l) in m.leaves.iter().enumerate().filter(|l| show[l.0]) {
        let g = *at.entry((l.rep, l.tint, l.lone)).or_insert_with(|| { groups.push((l.rep, l.tint, l.lone, vec![])); groups.len() - 1 }); groups[g].3.push(i);
    }
    for (rep, tint, _, leaves) in groups {
        let k = m.reps[rep].2; let (mut ts, mut faces, mut id) = (vec![], vec![], 0u32);
        for (j, t) in jobs[first[rep]..first[rep + 1]].iter().zip(&made[first[rep]..first[rep + 1]]) {
            let Some((p, t)) = t else { continue }; let color = j.1.color.unwrap_or(tint);
            for [a, b, c] in t { let [a, b, c] = [a, b, c].map(|i| mul(p[*i as usize], k)); let (b, c) = if j.1.over { (c, b) } else { (b, c) }; if a == b || b == c || a == c { continue } ts.push(([a, b, c], color)); faces.push(id) }
            id += 1;
        }
        if ts.is_empty() { continue }
        let from = out.tris.len(); let small = |p: V| p.map(|x| x as f32);
        for l in &leaves { let at = &m.leaves[*l].at; for ([a, b, c], color) in &ts { out.tris.push(Tri3 { a: small(at.at(*a)), b: small(at.at(*b)), c: small(at.at(*c)), color: *color }) } out.faces.extend(faces.iter().map(|f| f + next)); next += id }
        if leaves.len() > 1 { out.same.push(Same { first: from, tris: ts.iter().map(|([a, b, c], color)| Tri3 { a: small(*a), b: small(*b), c: small(*c), color: *color }).collect(), faces, at: leaves.iter().map(|l| m.leaves[*l].at.flat()).collect() }) }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(name: &str) -> Vec<u8> { std::fs::read(format!("{}/../../../../test/files/fixtures/mesh/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap() }
    fn read(b: &[u8]) -> Rough { rough(b, FIRST, &AtomicBool::new(false)).unwrap() }
    fn p3(p: [f32; 3]) -> V { p.map(f64::from) }
    fn bounds(r: &Rough) -> (V, V) {
        let mut b = ([f64::MAX; 3], [f64::MIN; 3]);
        for p in r.tris.iter().flat_map(|t| [t.a, t.b, t.c]).map(p3) { for a in 0..3 { b.0[a] = b.0[a].min(p[a]); b.1[a] = b.1[a].max(p[a]) } }
        b
    }
    fn volume(r: &Rough) -> f64 { r.tris.iter().map(|t| dot(p3(t.a), cross(p3(t.b), p3(t.c))) / 6.0).sum() }
    /// What each fixture is: its size and its volume (mm), from its drawing for the cylinder and OpenCascade's mesh for the bracket.
    const BRACKET: (V, f64) = ([40.0, 20.0, 18.0], 5440.0);
    const CYLINDER: (V, f64) = ([6.0, 6.0, 10.0], 282.7);
    /// Every side of a triangle is the side of one other, run the other way: no crack between two faces and none turned inside out.
    fn closed(r: &Rough) {
        let at = |p: [f32; 3]| p.map(|x| (x as f64 * 1e4).round() as i64);
        let mut sides: HashMap<_, i32> = HashMap::new();
        for t in &r.tris { let q = [at(t.a), at(t.b), at(t.c)]; for k in 0..3 { let (a, b) = (q[k], q[(k + 1) % 3]); if a < b { *sides.entry((a, b)).or_default() += 1 } else if b < a { *sides.entry((b, a)).or_default() -= 1 } } }
        let open = sides.values().filter(|n| **n != 0).count(); assert_eq!(open, 0, "{open} open sides of {}", sides.len());
    }
    #[test] fn a_part_is_whole_where_it_is_and_has_no_cracks() {
        for (name, size) in [("bracket.step", BRACKET), ("cylinder_r3.step", CYLINDER)] {
            let r = read(&file(name)); assert_eq!(r.missed, 0, "{name}"); closed(&r);
            let (lo, hi) = bounds(&r); let d = sub(hi, lo);
            for a in 0..3 { assert!((d[a] - size.0[a]).abs() < 0.02, "{name}: {d:?}") }
            assert!((volume(&r) / size.1 - 1.0).abs() < 0.03, "{name}: {}", volume(&r));
        }
    }
    #[test] fn colours_and_opacities_are_the_files() {
        let r = read(&file("box_two_opacities.step")); closed(&r);
        let all: HashSet<u32> = r.tris.iter().map(|t| t.color).collect(); assert_eq!(all, [0xff0000, 0xbfff0000].into(), "{all:x?}");
    }
    #[test] fn units_are_read() {
        let t = String::from_utf8(file("cylinder_r3.step")).unwrap(); let metres = t.replace("SI_UNIT(.MILLI.,.METRE.)", "SI_UNIT($,.METRE.)"); assert_ne!(t, metres);
        let (a, b) = (bounds(&read(t.as_bytes())), bounds(&read(metres.as_bytes())));
        for k in 0..3 { assert!((b.1[k] - b.0[k] - 1000.0 * (a.1[k] - a.0[k])).abs() < 1.0) }
    }
    #[test] fn a_part_of_more_shapes_than_any_nesting_shows_them_all() {
        let t = String::from_utf8(file("cylinder_r3.step")).unwrap(); let (head, _) = t.rsplit_once("ENDSEC;").unwrap();
        let more: String = (0..2 * DEEP).map(|i| { let n = 9000 + 2 * i; format!("#{n} = ADVANCED_BREP_SHAPE_REPRESENTATION('',(#15),#113);\n#{} = SHAPE_REPRESENTATION_RELATIONSHIP('','',#10,#{n});\n", n + 1) }).collect();
        assert_eq!(read(format!("{head}{more}ENDSEC;\nEND-ISO-10303-21;\n").as_bytes()).tris.len(), (2 * DEEP + 1) * read(t.as_bytes()).tris.len());
    }
    #[test] fn a_budget_is_kept_and_a_coarser_one_has_fewer() {
        let b = file("bracket.step"); let all = read(&b).tris.len();
        let coarse = rough(&b, Detail { sag: 1.0 / 20.0, most: 260_000 }, &AtomicBool::new(false)).unwrap().tris.len(); assert!(coarse < all, "{coarse} {all}");
        if let Ok(r) = rough(&b, Detail { most: all / 2, ..FIRST }, &AtomicBool::new(false)) { assert!(r.tris.len() <= all / 2) }
    }
    #[test] fn a_stopped_one_ends_and_what_is_no_step_is_refused() {
        assert_eq!(rough(&file("bracket.step"), FIRST, &AtomicBool::new(true)).err(), Some("stopped"));
        for b in [&b""[..], b"solid x", b"ISO-10303-21;\nDATA;\n#1=", b"DATA;#1=A(#1);ENDSEC;"] { assert!(rough(b, FIRST, &AtomicBool::new(false)).is_err()) }
    }
    /// A file cut anywhere, or with any byte changed, gives a picture or a refusal, never a crash.
    #[test] fn a_broken_file_never_fails_harder_than_a_refusal() {
        let b = file("bracket.step"); let go = AtomicBool::new(false);
        for k in 0..60 { let _ = rough(&b[..b.len() * k / 60], FIRST, &go); }
        let mut x = 7u64; for _ in 0..250 { let mut c = b.clone(); for _ in 0..6 { x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); let n = c.len(); c[(x >> 33) as usize % n] = b"#0123456789,.()$*'E-"[(x >> 20) as usize % 20]; } let _ = rough(&c, FIRST, &go); }
    }
}
