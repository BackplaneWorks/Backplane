//! core/glb in Rust: a binary glTF file to world-space triangles, for the phones' 3D view and for renders. A GLB is a 12-byte
//! header, a JSON chunk and a BIN chunk; scenes lead to nodes (matrix or TRS, children), nodes to meshes, meshes to primitives (mode 4
//! only), primitives to POSITION and indices, a primitive's colour to its material's baseColorFactor. Every F32 step is one
//! in the same order, so the triangles are the same bits.
//!
//! A colour on the wire is linear light, as baseColorFactor is by glTF's rule, and every client lights it as that and applies sRGB once at the end. One exporter breaks the
//! rule: KiCad writes its components' colours linear (OpenCascade reads STEP's sRGB) but its own board layers as the display numbers of its 3D view, so they are decoded here
//! (`board_color`). A layer is known by its mesh's exact name, `<pcb_name>_<role>`, never by its colour.
//!
//! reader's edges are kept, because a malformed file must read the same: JSON is the lenient json (commas and colons are
//! not checked, the first of a duplicate key wins), a table index wraps at the table's power of two (Tab.go reads only d bits), an
//! aligned accessor stops at the end of the data and an unaligned one reads zeros past it.
//!
//! Deliberate differences, both limits where reader runs out of memory instead: `MOST_TRIS` triangles and `MOST_DEPTH` levels
//! of JSON. Past either the file answers `TooBig` (child takes about 300 bytes of memory per byte of a GLB, so a file this
//! size never finished there).
use super::fl;

/// Colours are 0xTTRRGGBB: TT is transparency (0 opaque, 255 clear), so an opaque colour is the plain 0xRRGGBB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tri3 { pub a: [f32; 3], pub b: [f32; 3], pub c: [f32; 3], pub color: u32 }

/// More triangles than any model reader could hold: 40 bytes each, 320 MB at most.
pub const MOST_TRIS: usize = 8 << 20;
const MOST_DEPTH: usize = 4096;
const MOST_WALK: usize = 4 << 20;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TooBig;

// JSON ----------------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum J { Null, Flag(bool), Num(String), Str(String), Arr(Vec<J>), Obj(Vec<(String, J)>) }
static NULL: J = J::Null;

enum Tok { Open(bool), Close, Colon, Comma, Str(String), Num(String), Word(String), Bad }

fn lex(s: &str) -> Vec<Tok> {
    #[derive(PartialEq)]
    enum St { Idle, Str, Esc, Uni(u32, u32), Atom(bool), Bad }
    let mut out = vec![]; let mut st = St::Idle; let mut acc = String::new();
    fn atom(acc: &mut String, num: bool, out: &mut Vec<Tok>) { let t = std::mem::take(acc); out.push(if num { Tok::Num(t) } else { Tok::Word(t) }) }
    for c in s.chars() {
        // a finished atom's character is lexed from idle (Lex.atom.step)
        if let St::Atom(num) = st {
            if matches!(c, '[' | '{' | ']' | '}' | '"' | ':' | ',') || (c as u32) <= 32 { atom(&mut acc, num, &mut out); st = St::Idle } else { acc.push(c); continue }
        }
        match st {
            St::Bad => break,
            St::Idle => match c {
                '[' => out.push(Tok::Open(false)), '{' => out.push(Tok::Open(true)), ']' | '}' => out.push(Tok::Close),
                '"' => { acc.clear(); st = St::Str } ':' => out.push(Tok::Colon), ',' => out.push(Tok::Comma),
                c if (c as u32) <= 32 => {}
                c => { acc.clear(); acc.push(c); st = St::Atom(c == '-' || c.is_ascii_digit()) }
            },
            St::Str => match c { '"' => { out.push(Tok::Str(std::mem::take(&mut acc))); st = St::Idle } '\\' => st = St::Esc, c => acc.push(c) },
            St::Esc => { st = St::Str; match c { 'u' => st = St::Uni(4, 0), 'n' => acc.push('\n'), 't' => acc.push('\t'), 'r' => acc.push('\r'), 'b' => acc.push('\u{8}'), 'f' => acc.push('\u{c}'), c => acc.push(c) } }
            St::Uni(left, code) => match c.to_digit(16) {
                None => st = St::Bad,
                Some(d) => { let code = (code << 4) | d; if left == 1 { acc.push(char::from_u32(code).unwrap_or('\u{fffd}')); st = St::Str } else { st = St::Uni(left - 1, code) } }
            },
            St::Atom(_) => unreachable!(),
        }
    }
    match st { St::Idle => {} St::Atom(num) => atom(&mut acc, num, &mut out), _ => out.push(Tok::Bad) }
    out
}

/// Json.parse: the value of a JSON text, None when malformed (Parse.fin), Err past `MOST_DEPTH`.
pub fn parse(s: &str) -> Result<Option<J>, TooBig> {
    enum Frame { Arr(Vec<J>), Obj(Vec<(String, J)>, Option<String>) }
    fn put(stack: &mut Vec<Frame>, top: &mut Option<J>, v: J) -> bool {
        match stack.last_mut() {
            None => *top = Some(v),
            Some(Frame::Arr(a)) => a.push(v),
            Some(Frame::Obj(a, k)) => match (k.take(), v) { (Some(k), v) => a.push((k, v)), (None, J::Str(s)) => *k = Some(s), _ => return false },
        }
        true
    }
    let (mut stack, mut top): (Vec<Frame>, Option<J>) = (vec![], None);
    for t in lex(s) {
        top = None; // a token after a finished value leaves none (Parse.tok)
        let ok = match t {
            Tok::Open(o) => { stack.push(if o { Frame::Obj(vec![], None) } else { Frame::Arr(vec![]) }); if stack.len() > MOST_DEPTH { return Err(TooBig) } true }
            Tok::Close => match stack.pop() {
                None => false,
                Some(Frame::Arr(a)) => put(&mut stack, &mut top, J::Arr(a)),
                Some(Frame::Obj(a, _)) => put(&mut stack, &mut top, J::Obj(a)),
            },
            Tok::Colon | Tok::Comma => true,
            Tok::Str(s) => put(&mut stack, &mut top, J::Str(s)),
            Tok::Num(r) => put(&mut stack, &mut top, J::Num(r)),
            Tok::Word(w) => put(&mut stack, &mut top, match w.as_str() { "true" => J::Flag(true), "false" => J::Flag(false), _ => J::Null }),
            Tok::Bad => false,
        };
        if !ok { return Ok(None) }
    }
    Ok(if stack.is_empty() { top } else { None })
}

/// U32.read: digits only, None past 32 bits (the runtime's check: n / 10 is the number before).
pub fn u32_read(s: &str) -> Option<u32> {
    if s.is_empty() { return None }
    let mut acc = 0u32;
    for c in s.chars() { let n = acc.wrapping_mul(10).wrapping_add((c as u32).wrapping_sub(48)); if n / 10 != acc { return None } acc = n }
    Some(acc)
}
impl J {
    /// Json.get: the first field of that name
    fn get(&self, key: &str) -> Option<&J> { if let J::Obj(fs) = self { fs.iter().find(|f| f.0 == key).map(|f| &f.1) } else { None } }
    fn get_obj(&self, key: &str) -> &J { self.get(key).unwrap_or(&NULL) }
    fn get_u32(&self, key: &str, d: u32) -> u32 { match self.get(key) { Some(J::Num(r)) | Some(J::Str(r)) => u32_read(r).unwrap_or(d), _ => d } }
    fn get_str<'a>(&'a self, key: &str, d: &'a str) -> &'a str { if let Some(J::Str(s)) = self.get(key) { s } else { d } }
    fn elems(&self) -> &[J] { if let J::Arr(a) = self { a } else { &[] } }
    /// Glb.nums: the numbers of an array field (0 for what is no number)
    fn nums(&self, key: &str) -> Vec<f32> { self.get_obj(key).elems().iter().map(|j| if let J::Num(r) = j { fl::read(r).unwrap_or(0.0) } else { 0.0 }).collect() }
    /// Glb.u32s: an array field's numbers as U32 (0 for one that does not read), what is no number left out
    fn u32s(&self, key: &str) -> Vec<u32> { self.get_obj(key).elems().iter().filter_map(|j| if let J::Num(r) = j { Some(u32_read(r).unwrap_or(0)) } else { None }).collect() }
}
fn nth(xs: &[f32], n: usize, d: f32) -> f32 { xs.get(n).copied().unwrap_or(d) }

// Tables ------------------------------------------------------------------------------------------------------------------------

/// Tab.depth: the smallest d >= 1 with 2^d >= n
fn depth(n: usize) -> u32 { let mut d = 1; while (1u64 << d) < n as u64 { d += 1 } d }
/// Tab.at: an index reads only the table's d bits, and a slot past the end is the default
fn mask(n: usize) -> u64 { (1u64 << depth(n)) - 1 }
struct Tbl<'a> { xs: &'a [J] }
impl<'a> Tbl<'a> { fn at(&self, i: u32) -> &'a J { self.xs.get((i as u64 & mask(self.xs.len())) as usize).unwrap_or(&NULL) } }

// Transforms --------------------------------------------------------------------------------------------------------------------

/// an affine transform, row-major: [a b c d; e f g h; i j k l]
#[derive(Clone, Copy, Debug, PartialEq)]
struct M4([f32; 12]);
const ID: M4 = M4([1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
fn dot(a: f32, b: f32, c: f32, x: f32, y: f32, z: f32) -> f32 { a * x + b * y + c * z }
impl M4 {
    /// M4.mul: q first, then self
    fn mul(&self, q: &M4) -> M4 {
        let [a, b, c, d, e, f, g, h, i, j, k, l] = self.0; let [qa, qb, qc, qd, qe, qf, qg, qh, qi, qj, qk, ql] = q.0;
        M4([dot(a, b, c, qa, qe, qi), dot(a, b, c, qb, qf, qj), dot(a, b, c, qc, qg, qk), dot(a, b, c, qd, qh, ql) + d,
            dot(e, f, g, qa, qe, qi), dot(e, f, g, qb, qf, qj), dot(e, f, g, qc, qg, qk), dot(e, f, g, qd, qh, ql) + h,
            dot(i, j, k, qa, qe, qi), dot(i, j, k, qb, qf, qj), dot(i, j, k, qc, qg, qk), dot(i, j, k, qd, qh, ql) + l])
    }
    fn app(&self, x: f32, y: f32, z: f32) -> [f32; 3] {
        let [a, b, c, d, e, f, g, h, i, j, k, l] = self.0;
        [dot(a, b, c, x, y, z) + d, dot(e, f, g, x, y, z) + h, dot(i, j, k, x, y, z) + l]
    }
    /// M4.cols: a glTF matrix is column-major
    fn cols(m: &[f32]) -> M4 {
        M4([nth(m, 0, 1.0), nth(m, 4, 0.0), nth(m, 8, 0.0), nth(m, 12, 0.0), nth(m, 1, 0.0), nth(m, 5, 1.0), nth(m, 9, 0.0), nth(m, 13, 0.0), nth(m, 2, 0.0), nth(m, 6, 0.0), nth(m, 10, 1.0), nth(m, 14, 0.0)])
    }
    /// M4.trs: translation * rotation (unit quaternion x y z w) * scale
    fn trs(t: &[f32], r: &[f32], s: &[f32]) -> M4 {
        let (tx, ty, tz) = (nth(t, 0, 0.0), nth(t, 1, 0.0), nth(t, 2, 0.0));
        let (x, y, z, w) = (nth(r, 0, 0.0), nth(r, 1, 0.0), nth(r, 2, 0.0), nth(r, 3, 1.0));
        let (sx, sy, sz) = (nth(s, 0, 1.0), nth(s, 1, 1.0), nth(s, 2, 1.0));
        M4([(1.0 - 2.0 * (y * y + z * z)) * sx, (2.0 * (x * y - z * w)) * sy, (2.0 * (x * z + y * w)) * sz, tx,
            (2.0 * (x * y + z * w)) * sx, (1.0 - 2.0 * (x * x + z * z)) * sy, (2.0 * (y * z - x * w)) * sz, ty,
            (2.0 * (x * z - y * w)) * sx, (2.0 * (y * z + x * w)) * sy, (1.0 - 2.0 * (x * x + y * y)) * sz, tz])
    }
    /// M4.of_node: a node's local transform
    fn of_node(n: &J) -> M4 { if n.get("matrix").is_some() { M4::cols(&n.nums("matrix")) } else { M4::trs(&n.nums("translation"), &n.nums("rotation"), &n.nums("scale")) } }
}

// Accessors ---------------------------------------------------------------------------------------------------------------------

/// where an accessor's elements are: byte start, element count, stride, component type and the byte length that covers them all
#[derive(Clone, Copy, Debug)]
struct Acc { start: u32, count: u32, stride: u32, ct: u32, len: u32 }
fn csize(ct: u32) -> u32 { if ct <= 5121 { 1 } else if ct <= 5123 { 2 } else { 4 } }
fn ncomp(t: &str) -> u32 { match t { "SCALAR" => 1, "VEC2" => 2, "VEC3" => 3, "VEC4" => 4, _ => 16 } }
impl Acc {
    fn of(a: &J, views: &Tbl) -> Acc {
        let v = views.at(a.get_u32("bufferView", 0)); let ct = a.get_u32("componentType", 5126);
        let (start, count, vstride) = (v.get_u32("byteOffset", 0).wrapping_add(a.get_u32("byteOffset", 0)), a.get_u32("count", 0), v.get_u32("byteStride", 0));
        let esize = csize(ct).wrapping_mul(ncomp(a.get_str("type", "SCALAR")));
        let stride = if vstride == 0 { esize } else { vstride };
        Acc { start, count, stride, ct, len: if count == 0 { 0 } else { stride.wrapping_mul(count - 1).wrapping_add(esize) } }
    }
}
/// The BIN chunk as a zero-copy byte slice truncated to whole 4-byte words (a partial last word is not read).
struct Bin<'a> { b: &'a [u8] }
impl<'a> Bin<'a> {
    fn from_bytes(body: &'a [u8], words: usize) -> Self {
        let len = (body.len() / 4).min(words) * 4;
        Bin { b: &body[..len] }
    }
    /// Bin.words: the 4-byte-aligned byte slice covering len bytes from byte start
    fn word_bytes(&self, start: u32, len: u32) -> &'a [u8] {
        let lo = (start / 4) as usize;
        let hi = ((start.wrapping_add(len).wrapping_add(3) / 4) as usize).min(self.b.len() / 4);
        if lo < hi { &self.b[lo * 4..hi * 4] } else { &[] }
    }
    /// Bin.slice: zero-copy subslice of len bytes from byte start
    fn slice(&self, start: u32, len: u32) -> &'a [u8] {
        let wb = self.word_bytes(start, len);
        let skip = ((start % 4) as usize).min(wb.len());
        let rest = &wb[skip..];
        &rest[..(len as usize).min(rest.len())]
    }
}
fn word_at(bs: &[u8], at: u64) -> u32 { // Bytes.u32 of what is left: 0 when under four bytes are
    match usize::try_from(at).ok().and_then(|a| bs.get(a..a.checked_add(4)?)) { Some(b) => u32::from_le_bytes([b[0], b[1], b[2], b[3]]), None => 0 }
}
#[inline]
fn f32_le(b: &[u8]) -> f32 { f32::from_le_bytes([b[0], b[1], b[2], b[3]]) }
/// Pos.of: an accessor's positions in world space
fn positions(a: &Acc, bin: &Bin, m: &M4) -> Result<Vec<[f32; 3]>, TooBig> {
    let f = f32::from_bits;
    if a.start % 4 == 0 && a.stride % 4 == 0 {
        let wb = bin.word_bytes(a.start, a.len);
        let step = (3 + (a.stride.wrapping_sub(12) / 4) as usize) * 4;
        let mut o = Vec::with_capacity((a.count as usize).min(wb.len() / 12 + 1));
        let mut at = 0usize;
        for _ in 0..a.count {
            let Some(p) = wb.get(at..at.saturating_add(12)) else { break };
            o.push(m.app(f32_le(&p[0..4]), f32_le(&p[4..8]), f32_le(&p[8..12])));
            at = at.saturating_add(step);
        }
        return Ok(o)
    }
    if a.count as usize > 3 * MOST_TRIS { return Err(TooBig) }
    let bs = bin.slice(a.start, a.len); let step = 12 + a.stride.wrapping_sub(12) as u64;
    Ok((0..a.count as u64).map(|i| { let at = i * step; m.app(f(word_at(bs, at)), f(word_at(bs, at + 4)), f(word_at(bs, at + 8))) }).collect())
}
/// Idx.of: an accessor's indices
fn indices(a: &Acc, bin: &Bin) -> Result<Vec<u32>, TooBig> {
    let kind = if a.start % 4 == 0 && a.stride == csize(a.ct) { a.stride } else { 0 };
    match kind {
        2 => {
            let wb = bin.word_bytes(a.start, a.len);
            let n = (a.count as usize).min(wb.len() / 2);
            let mut out = Vec::with_capacity(n);
            for b in wb.chunks_exact(2).take(n) { out.push(u16::from_le_bytes([b[0], b[1]]) as u32); }
            Ok(out)
        }
        4 => {
            let wb = bin.word_bytes(a.start, a.len);
            let n = (a.count as usize).min(wb.len() / 4);
            let mut out = Vec::with_capacity(n);
            for b in wb.chunks_exact(4).take(n) { out.push(u32::from_le_bytes([b[0], b[1], b[2], b[3]])); }
            Ok(out)
        }
        _ => {
            if a.count as usize > 3 * MOST_TRIS { return Err(TooBig) }
            let (bs, size, stride) = (bin.slice(a.start, a.len), csize(a.ct), a.stride as u64);
            let mut out = Vec::with_capacity(a.count as usize);
            for i in 0..a.count as u64 {
                let at = i * stride;
                let byte = |k: u64| usize::try_from(at + k).ok().and_then(|x| bs.get(x)).copied();
                out.push(match size {
                    1 => byte(0).unwrap_or(0) as u32,
                    2 => match (byte(0), byte(1)) { (Some(a), Some(b)) => a as u32 | (b as u32) << 8, _ => 0 },
                    _ => word_at(bs, at),
                });
            }
            Ok(out)
        }
    }
}

// Materials ---------------------------------------------------------------------------------------------------------------------

fn clamp01(f: f32) -> f32 { fl::min(fl::max(f, 0.0), 1.0) }
fn chan(f: f32) -> u32 { fl::to_u32(clamp01(f) * 255.0 + 0.5) }
/// Glb.color: a material's colour (untextured: the base colour factor)
fn color(m: &J) -> u32 {
    let f = m.get_obj("pbrMetallicRoughness").nums("baseColorFactor");
    let rgb = chan(nth(&f, 0, 1.0)) << 16 | chan(nth(&f, 1, 1.0)) << 8 | chan(nth(&f, 2, 1.0));
    rgb | if m.get_str("alphaMode", "OPAQUE") == "BLEND" { 255u32.wrapping_sub(chan(nth(&f, 3, 1.0))) << 24 } else { 0 }
}

/// sRGB's transfer: a display value as linear light.
fn linear(c: f32) -> f32 { if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) } }
/// A mask this dark is drawn opaque: its authored alpha shows the olive laminate through it and turns a black mask olive (the person's call, 2026-10-31). In display numbers.
const DARK_MASK: f32 = 0.12;
/// Transparency a dark mask keeps so a client still knows it for a coat: 1 in 255 does not show.
const COAT: u32 = 1;
/// What a KiCad board layer's colour is: its display numbers made linear, the alpha as authored.
fn board_color(m: &J, mask: bool) -> u32 {
    let f = m.get_obj("pbrMetallicRoughness").nums("baseColorFactor");
    let (r, g, b) = (nth(&f, 0, 1.0), nth(&f, 1, 1.0), nth(&f, 2, 1.0));
    let rgb = chan(linear(clamp01(r))) << 16 | chan(linear(clamp01(g))) << 8 | chan(linear(clamp01(b)));
    if mask && fl::max(r, fl::max(g, b)) < DARK_MASK { return rgb | COAT << 24 }
    rgb | if m.get_str("alphaMode", "OPAQUE") == "BLEND" { 255u32.wrapping_sub(chan(nth(&f, 3, 1.0))) << 24 } else { 0 }
}
/// Which of KiCad's board layers a mesh is, from the file's own `pcb_name`: (a board layer, its soldermask).
fn layer_of(name: &str, pcb: &str) -> (bool, bool) {
    let role = if pcb.is_empty() { None } else { name.strip_prefix(pcb).and_then(|n| n.strip_prefix('_')) };
    (matches!(role, Some("soldermask" | "silkscreen" | "pad" | "copper" | "via" | "PCB")), role == Some("soldermask"))
}

/// The board's name in its meshes' names. KiCad's `pcb_name` is the output file's stem, so a board exported to a staging `model.glb` says
/// "model" while its meshes are `<board>_PCB`, `<board>_soldermask`...: then the name is the one whose `_PCB` mesh has a `_soldermask`,
/// `_pad` or `_silkscreen` beside it (a component's mesh never does).
fn board_name<'a>(meshes: &Tbl<'a>, pcb: &'a str) -> &'a str {
    let names: Vec<&'a str> = meshes.xs.iter().map(|m| m.get_str("name", "")).collect();
    if pcb.is_empty() || names.iter().any(|n| n.strip_prefix(pcb) == Some("_PCB")) { return pcb }
    names.iter().filter_map(|n| n.strip_suffix("_PCB")).find(|x| !x.is_empty() && names.iter().any(|n| n.strip_prefix(*x).is_some_and(|r| matches!(r, "_soldermask" | "_pad" | "_silkscreen")))).unwrap_or(pcb)
}

// Triangles ---------------------------------------------------------------------------------------------------------------------

struct Gltf<'a> { accs: Tbl<'a>, views: Tbl<'a>, mats: Tbl<'a>, bin: Bin<'a>, pcb: &'a str, textured_fallback: Option<u32> }
/// Prim.tris: a primitive's triangles onto `out` (only mode 4 draws); `name` is its mesh's
/// `faces`: each triangle's B-rep face onto it, numbered across the file from `next` (backplane-step2glb's `extras.faces`, the first vertex
/// of each face); it is left as it is, and `next` unmoved, for a primitive that does not say them.
fn prim(p: &J, name: &str, g: &Gltf, m: &M4, out: &mut Vec<Tri3>, faces: &mut Vec<u32>, next: &mut u32) -> Result<(), TooBig> {
    if p.get_u32("mode", 4) != 4 { return Ok(()) }
    let vs = positions(&Acc::of(g.accs.at(p.get_obj("attributes").get_u32("POSITION", 0)), &g.views), &g.bin, m)?;
    let col = if p.get("material").is_some() {
        let mat = g.mats.at(p.get_u32("material", 0));
        match layer_of(name, g.pcb) {
            (true, mask) => board_color(mat, mask),
            _ => {
                let c = color(mat);
                if c == 0xffffff && mat.get_obj("pbrMetallicRoughness").get("baseColorTexture").is_some() {
                    g.textured_fallback.unwrap_or(c)
                } else {
                    c
                }
            }
        }
    } else { 13421772 };
    let starts = p.get_obj("extras").u32s("faces");
    let (first, said) = (out.len(), !starts.is_empty() && starts.windows(2).all(|w| w[0] < w[1]));
    if let Some(J::Num(r)) = p.get("indices") {
        let ix = indices(&Acc::of(g.accs.at(u32_read(r).unwrap_or(0)), &g.views), &g.bin)?;
        let n_tris = ix.len() / 3;
        if out.len().saturating_add(n_tris) > MOST_TRIS { return Err(TooBig) }
        out.reserve(n_tris);
        let m = mask(vs.len());
        let at = |i: u32| vs.get((i as u64 & m) as usize).copied().unwrap_or([0.0; 3]);
        for t in ix.chunks_exact(3) { out.push(Tri3 { a: at(t[0]), b: at(t[1]), c: at(t[2]), color: col }); }
        if said {
            faces.resize(first, u32::MAX); // a primitive before that said none
            faces.reserve(n_tris);
            for t in ix.chunks_exact(3) { faces.push(*next + (starts.partition_point(|s| *s <= t[0]).max(1) - 1) as u32) }
            *next += starts.len() as u32;
        }
    } else {
        let n_tris = vs.len() / 3;
        if out.len().saturating_add(n_tris) > MOST_TRIS { return Err(TooBig) }
        out.reserve(n_tris);
        for t in vs.chunks_exact(3) { out.push(Tri3 { a: t[0], b: t[1], c: t[2], color: col }); }
    }
    Ok(())
}

/// Glb.parse then Mesh.tris: every triangle of a GLB file in scene order; none when it is not a GLB.
/// The KiCad board a GLB is of, by its meshes' names ("" for another exporter, or no board): what `tris` decodes the board's layers by.
pub fn kicad_board(bs: &[u8]) -> String {
    if word_at(bs, 0) != 1179937895 { return String::new() }
    let jl = word_at(bs, 12) as usize;
    let json = bs.get(20..).map(|r| &r[..jl.min(r.len())]).unwrap_or(&[]);
    let Ok(Some(j)) = parse(&String::from_utf8_lossy(json)) else { return String::new() };
    let extras = j.get_obj("asset").get_obj("extras");
    if !extras.get_str("generator", "").starts_with("KiCad") { return String::new() }
    board_name(&Tbl { xs: j.get_obj("meshes").elems() }, extras.get_str("pcb_name", "")).to_string()
}
/// Whether a GLB was exported by `circuit-json-to-gltf` (tscircuit), which writes Y-up coordinates
/// in millimetres instead of glTF metres.
pub fn is_circuit_json_glb(bs: &[u8]) -> bool {
    if word_at(bs, 0) != 1179937895 { return false }
    let jl = word_at(bs, 12) as usize;
    let json = bs.get(20..).map(|r| &r[..jl.min(r.len())]).unwrap_or(&[]);
    let Ok(Some(j)) = parse(&String::from_utf8_lossy(json)) else { return false };
    j.get_obj("asset").get_str("generator", "").starts_with("circuit-json-to-gltf")
}
pub fn tris(bs: &[u8]) -> Result<Vec<Tri3>, TooBig> { tris_faces(bs).map(|t| t.0) }
/// `tris`, and each triangle's B-rep face where the file says them (backplane-step2glb's GLB: `extras.faces`); else none (empty).
pub fn tris_faces(bs: &[u8]) -> Result<(Vec<Tri3>, Vec<u32>), TooBig> {
    let u32_at = |at: u64| word_at(bs, at);
    if u32_at(0) != 1179937895 { return Ok((vec![], vec![])) }
    let jl = u32_at(12) as usize;
    let json = bs.get(20..).map(|r| &r[..jl.min(r.len())]).unwrap_or(&[]);
    let Some(j) = parse(&String::from_utf8_lossy(json))? else { return Ok((vec![], vec![])) };
    let rest = 20u64 + jl as u64;
    let n = (u32_at(rest) / 4) as usize; // BIN's words, as many as the file holds
    let body = usize::try_from(rest + 8).ok().and_then(|at| bs.get(at..)).unwrap_or(&[]);
    let bin = Bin::from_bytes(body, n);
    let (nodes, meshes) = (Tbl { xs: j.get_obj("nodes").elems() }, Tbl { xs: j.get_obj("meshes").elems() });
    let asset = j.get_obj("asset");
    let extras = asset.get_obj("extras");
    let pcb = if extras.get_str("generator", "").starts_with("KiCad") { board_name(&meshes, extras.get_str("pcb_name", "")) } else { "" };
    let mats = Tbl { xs: j.get_obj("materials").elems() };
    // circuit-json-to-gltf paints top/bottom board quads via baseColorTexture with a white baseColorFactor
    // while writing the true soldermask colour on its sibling `*SideMaterial*`; inherit that colour in untextured views.
    let textured_fallback = if asset.get_str("generator", "").starts_with("circuit-json-to-gltf") {
        mats.xs.iter()
            .find(|m| m.get_str("name", "").contains("SideMaterial") && m.get_obj("pbrMetallicRoughness").get("baseColorFactor").is_some())
            .map(color)
    } else {
        None
    };
    let g = Gltf { accs: Tbl { xs: j.get_obj("accessors").elems() }, views: Tbl { xs: j.get_obj("bufferViews").elems() }, mats, bin, pcb, textured_fallback };
    let scenes = Tbl { xs: j.get_obj("scenes").elems() };
    let roots = scenes.at(j.get_u32("scene", 0)).u32s("nodes");
    // Walk.go: depth first over the node forest, the first child next; fuel bounds the visits
    let mut work: Vec<(u32, M4)> = roots.iter().rev().map(|r| (*r, ID)).collect();
    let (mut fuel, mut out) = (nodes.xs.len().saturating_mul(2).saturating_add(16), vec![]);
    let (mut faces, mut next) = (vec![], 0u32);
    while let Some((idx, m)) = work.pop() {
        if fuel == 0 { break }
        fuel -= 1;
        let n = nodes.at(idx); let w = m.mul(&M4::of_node(n));
        work.extend(n.u32s("children").iter().rev().map(|k| (*k, w)));
        if work.len() > MOST_WALK { return Err(TooBig) }
        if n.get("mesh").is_some() { let mesh = meshes.at(n.get_u32("mesh", 0)); for p in mesh.get_obj("primitives").elems() { prim(p, mesh.get_str("name", ""), &g, &w, &mut out, &mut faces, &mut next)? } }
    }
    // faces only when every triangle has one (a file that says them for some primitives only is read as one that says none)
    if faces.len() != out.len() || faces.contains(&u32::MAX) { faces.clear() }
    Ok((out, faces))
}

#[allow(dead_code)]
pub mod tests {
    /// A GLB of these JSON text and BIN bytes.
    pub fn glb(json: &str, bin: &[u8]) -> Vec<u8> {
        let mut j = json.as_bytes().to_vec(); while j.len() % 4 != 0 { j.push(b' ') }
        let mut b = bin.to_vec(); while b.len() % 4 != 0 { b.push(0) }
        let mut o = vec![]; o.extend(b"glTF"); o.extend(2u32.to_le_bytes()); o.extend(((28 + j.len() + b.len()) as u32).to_le_bytes());
        o.extend((j.len() as u32).to_le_bytes()); o.extend(b"JSON"); o.extend(&j); o.extend((b.len() as u32).to_le_bytes()); o.extend(b"BIN\0"); o.extend(&b); o
    }
    pub fn floats(xs: &[f32]) -> Vec<u8> { xs.iter().flat_map(|x| x.to_le_bytes()).collect() }

    #[cfg(test)]
    mod unit {
    use super::super::*;
    use super::{floats, glb};
    const TRI: &str = r#"{"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],"materials":[{"pbrMetallicRoughness":{"baseColorFactor":[1,0,0.5,1]}}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}],"bufferViews":[{"byteOffset":0}]}"#;
    fn one() -> Vec<u8> { glb(TRI, &floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0])) }

    #[test] fn a_triangle_reads_with_its_material() {
        let t = tris(&one()).unwrap();
        assert_eq!(t, vec![Tri3 { a: [0.0; 3], b: [1.0, 0.0, 0.0], c: [0.0, 1.0, 0.0], color: 0xff0080 }]);
    }
    #[test] fn not_a_glb_is_no_triangles() {
        assert!(tris(b"").unwrap().is_empty()); assert!(tris(b"glTX0000000000000000000000000000").unwrap().is_empty());
        let mut bad = one(); bad[20] = b'['; bad[21] = b'['; assert!(tris(&bad).unwrap().is_empty());
    }
    #[test] fn a_steps_faces_are_read_by_their_first_vertex_and_numbered_across_primitives() {
        // two primitives over one buffer: six corners, two faces in the first (from vertex 0 and 3), one in the second
        let pos: Vec<f32> = (0..6).flat_map(|i| [i as f32, 0.0, (i % 2) as f32]).collect();
        let ix: Vec<u8> = [0u32, 1, 2, 3, 4, 5, 2, 1, 0].iter().flat_map(|x| x.to_le_bytes()).collect();
        let ix2: Vec<u8> = [0u32, 1, 2].iter().flat_map(|x| x.to_le_bytes()).collect();
        let mut bin = floats(&pos); let (i1, i2) = (bin.len(), bin.len() + ix.len()); bin.extend(&ix); bin.extend(&ix2);
        let json = |second: &str| format!(r#"{{"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1,"extras":{{"faces":[0,3]}}}},{{"attributes":{{"POSITION":0}},"indices":2{second}}}]}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":6,"type":"VEC3"}},{{"bufferView":1,"componentType":5125,"count":9,"type":"SCALAR"}},{{"bufferView":2,"componentType":5125,"count":3,"type":"SCALAR"}}],"bufferViews":[{{"byteOffset":0,"byteLength":{i1}}},{{"byteOffset":{i1},"byteLength":36}},{{"byteOffset":{i2},"byteLength":12}}]}}"#);
        let (ts, faces) = tris_faces(&glb(&json(r#","extras":{"faces":[0]}"#), &bin)).unwrap();
        assert_eq!((ts.len(), faces), (4, vec![0, 1, 0, 2]), "a triangle's face is the last that starts at or before its first corner");
        let (ts, faces) = tris_faces(&glb(&json(""), &bin)).unwrap();
        assert_eq!((ts.len(), faces.len()), (4, 0), "a primitive that says none: the file says none");
    }
    #[test] fn nodes_compose_translation_and_children_first_child_first() {
        let j = TRI.replace(r#""nodes":[{"mesh":0}]"#, r#""nodes":[{"translation":[1,2,3],"children":[1,2]},{"mesh":0,"scale":[2,2,2]},{"mesh":0,"matrix":[1,0,0,0,0,1,0,0,0,0,1,0,5,0,0,1]}]"#);
        let t = tris(&glb(&j, &floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]))).unwrap();
        assert_eq!(t.len(), 2); assert_eq!(t[0].b, [3.0, 2.0, 3.0]); assert_eq!(t[1].b, [7.0, 2.0, 3.0]);
    }
    #[test] fn a_cycle_of_nodes_ends_on_fuel() {
        let j = TRI.replace(r#""nodes":[{"mesh":0}]"#, r#""nodes":[{"mesh":0,"children":[0]}]"#);
        assert_eq!(tris(&glb(&j, &floats(&[0.0; 9]))).unwrap().len(), 18); // 1 node: 2 * 1 + 16 visits
    }
    #[test] fn indices_in_every_width_and_a_table_index_wraps() {
        let pts = floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
        for (ct, ixs) in [(5121u32, vec![0u8, 1, 2]), (5123, [0u16, 1, 2].iter().flat_map(|x| x.to_le_bytes()).collect()), (5125, [0u32, 1, 2].iter().flat_map(|x| x.to_le_bytes()).collect())] {
            let j = format!(r#"{{"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}],"accessors":[{{"bufferView":0,"count":3,"type":"VEC3"}},{{"bufferView":1,"componentType":{ct},"count":3}}],"bufferViews":[{{"byteOffset":0}},{{"byteOffset":36}}]}}"#);
            let mut bin = pts.clone(); bin.extend(&ixs);
            let t = tris(&glb(&j, &bin)).unwrap(); assert_eq!(t.len(), 1, "{ct}"); assert_eq!((t[0].b, t[0].color), ([1.0, 0.0, 0.0], 13421772));
        }
        // 3 vertices: a table of 4; index 4 wraps to 0, index 3 is past the end and reads as the origin
        let at = |i: u32| { let vs = [[1.0f32; 3], [2.0; 3], [3.0; 3]]; vs.get((i as u64 & mask(3)) as usize).copied().unwrap_or([0.0; 3]) };
        assert_eq!((at(4), at(3), at(6)), ([1.0; 3], [0.0; 3], [3.0; 3]));
        assert_eq!((depth(0), depth(1), depth(2), depth(3), depth(4), depth(5), depth(1024), depth(1025)), (1, 1, 1, 2, 2, 3, 10, 11));
    }
    #[test] fn an_aligned_accessor_stops_at_the_data_and_an_unaligned_one_reads_zeros() {
        let raw: Vec<u8> = [0u32, 0, 0, 1065353216, 1065353216].iter().flat_map(|w| w.to_le_bytes()).collect();
        let bin = Bin::from_bytes(&raw, 5);
        let a = Acc { start: 0, count: 3, stride: 12, ct: 5126, len: 36 };
        assert_eq!(positions(&a, &bin, &ID).unwrap().len(), 1);
        let u = Acc { start: 2, count: 3, stride: 12, ct: 5126, len: 36 };
        assert_eq!(positions(&u, &bin, &ID).unwrap().len(), 3);
    }
    #[test] fn json_is_lenient() {
        let v = |s: &str| parse(s).unwrap();
        assert_eq!(v(r#"{"a" 1 "a":2}"#), Some(J::Obj(vec![("a".into(), J::Num("1".into())), ("a".into(), J::Num("2".into()))]))); // commas and colons unchecked, the first key wins on read
        assert_eq!(v(r#"{"a":1}"#).unwrap().get("a"), Some(&J::Num("1".into())));
        assert_eq!(v("[1,nan,true,false,\"x\\u0041\\n\"]"), Some(J::Arr(vec![J::Num("1".into()), J::Null, J::Flag(true), J::Flag(false), J::Str("xA\n".into())])));
        assert_eq!(v("[1"), None); assert_eq!(v("]"), None); assert_eq!(v(r#"{1:2}"#), None); assert_eq!(v(r#""\uZZ""#), None); assert_eq!(v("1 ,"), None); assert_eq!(v("  "), None);
        assert_eq!(v("1e-5"), Some(J::Num("1e-5".into())));
        assert_eq!(parse(&"[".repeat(MOST_DEPTH + 1)), Err(TooBig));
    }
    #[test] fn u32_reads_digits_only() {
        for (s, v) in [("0", Some(0)), ("007", Some(7)), ("4294967295", Some(u32::MAX)), ("4294967296", None), ("", None), ("1.0", None), ("-1", None), ("1e3", None)] { assert_eq!(u32_read(s), v, "{s}") }
    }
    #[test] fn too_many_triangles_are_refused_not_held() {
        let j = TRI.replace(r#""count":3"#, r#""count":4294967295"#).replace(r#""byteOffset":0"#, r#""byteOffset":2"#);
        assert_eq!(tris(&glb(&j, &floats(&[0.0; 9]))), Err(TooBig));
    }
    fn kicad(mesh: &str, generator: &str, mat: &str) -> u32 {
        let j = TRI.replace(r#""scenes":"#, &format!(r#""asset":{{"extras":{{"generator":"{generator}","pcb_name":"tig"}}}},"scenes":"#))
            .replace(r#""meshes":[{"primitives""#, &format!(r#""meshes":[{{"name":"{mesh}","primitives""#)).replace(r#""materials":[{"pbrMetallicRoughness":{"baseColorFactor":[1,0,0.5,1]}}]"#, &format!(r#""materials":[{mat}]"#));
        tris(&glb(&j, &floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]))).unwrap()[0].color
    }
    const MASK: &str = r#"{"alphaMode":"BLEND","pbrMetallicRoughness":{"baseColorFactor":[0.08,0.2,0.14,0.83]}}"#;
    #[test] fn a_kicad_board_layer_is_display_numbers_made_linear_and_a_component_stays_as_written() {
        // KiCad's green mask, 0.08 0.2 0.14 on its 3D view: linear 0.007 0.033 0.018, alpha 0.83 is 43 of transparency
        assert_eq!(kicad("tig_soldermask", "KiCad 10.0.7", MASK), 43 << 24 | 0x020804);
        assert_eq!(kicad("tig_PCB", "KiCad 10.0.7", r#"{"pbrMetallicRoughness":{"baseColorFactor":[0.5,0.5,0.5,1]}}"#), 0x373737, "0.5 on the display is 0.214 of light");
        assert_eq!(kicad("R_0402_tig_PCB", "KiCad 10.0.7", MASK), 43 << 24 | 0x143324, "a component's mesh is linear already, whatever it is called");
        assert_eq!(kicad("tig_soldermask", "something else", MASK), 43 << 24 | 0x143324, "another exporter is taken at its word");
    }
    #[test] fn a_board_exported_under_another_file_name_is_known_by_its_meshes() {
        // kicad-cli writes pcb_name from the output's stem: the hub's staging model.glb says "model", its meshes say the board's name
        let two = |first: &str, mat: &str| {
            let j = TRI.replace(r#""scenes":"#, r#""asset":{"extras":{"generator":"KiCad 10.0.7","pcb_name":"model"}},"scenes":"#)
                .replace(r#""meshes":[{"primitives""#, &format!(r#""meshes":[{{"name":"tig_pad","primitives":[]}},{{"name":"{first}","primitives""#))
                .replace(r#""materials":[{"pbrMetallicRoughness":{"baseColorFactor":[1,0,0.5,1]}}]"#, &format!(r#""materials":[{mat}]"#))
                .replace(r#""mesh":0"#, r#""mesh":1"#);
            tris(&glb(&j, &floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]))).unwrap()[0].color
        };
        assert_eq!(two("tig_soldermask", MASK), 43 << 24 | 0x143324, "no tig_PCB mesh: nothing is known to be the board");
        assert_eq!(two("tig_PCB", r#"{"pbrMetallicRoughness":{"baseColorFactor":[0.5,0.5,0.5,1]}}"#), 0x373737, "tig_PCB beside tig_pad: tig is the board");
    }
    #[test] fn a_dark_mask_is_opaque_but_still_known_for_a_coat() {
        let black = r#"{"alphaMode":"BLEND","pbrMetallicRoughness":{"baseColorFactor":[0.08,0.08,0.08,0.83]}}"#;
        assert_eq!(kicad("tig_soldermask", "KiCad 10.0.7", black) >> 24, COAT, "only just transparent: the laminate does not show");
    }
    #[test] fn colours_blend_and_clamp() {
        let m = |s: &str| color(&parse(s).unwrap().unwrap());
        assert_eq!(m(r#"{"pbrMetallicRoughness":{"baseColorFactor":[1,1,1,1]}}"#), 0xffffff);
        assert_eq!(m(r#"{"pbrMetallicRoughness":{"baseColorFactor":[2,-1,0.5,0.5]},"alphaMode":"BLEND"}"#), 0x7fff0080);
        assert_eq!(m("{}"), 0xffffff);
    }
    #[test] fn circuit_json_glb_inherits_soldermask_for_textured_faces_and_detects_mm_generator() {
        let j = r#"{"asset":{"version":"2.0","generator":"circuit-json-to-gltf"},"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],"materials":[{"name":"TopMaterial_1","pbrMetallicRoughness":{"baseColorTexture":{"index":0},"baseColorFactor":[1,1,1,1]}},{"name":"GreenSideMaterial_3","pbrMetallicRoughness":{"baseColorFactor":[0.04,0.16,0.08,1]}}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}],"bufferViews":[{"byteOffset":0}]}"#;
        let bytes = glb(j, &floats(&[-12.0, 0.8, -7.0, 12.0, 0.8, -7.0, 12.0, 0.8, 7.0]));
        assert!(is_circuit_json_glb(&bytes));
        assert!(!is_circuit_json_glb(&one()));
        let t = tris(&bytes).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].color, 0x0a2914, "textured board face should use sibling SideMaterial soldermask colour instead of solid white");
    }
    }
}
