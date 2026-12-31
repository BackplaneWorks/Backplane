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
use std::borrow::Cow;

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
pub enum J { Null, Flag(bool), Num(String), Str(String), Arr(Vec<J>), Obj(Vec<(String, J)>),
    /// a node's `matrix` as numbers at once: a model has one for every place of a repeated solid, and as texts they were most of the memory
    Matrix(Vec<f32>),
    /// a primitive's `extras.faces` as u32s at once: avoids per-number String allocations on large STEP meshes
    U32s(Vec<u32>) }
static NULL: J = J::Null;

enum Tok<'a> { Open(bool), Close, Colon, Comma, Str(Cow<'a, str>), Num(&'a str), Word(&'a str), Bad }

/// A JSON text's tokens, each given to `out` as it is read (all of them at once are many times the text), until `out` ends it.
fn lex<'a, E>(s: &'a str, mut out: impl FnMut(Tok<'a>) -> Result<(), E>) -> Result<(), E> {
    let b = s.as_bytes();
    let len = b.len();
    let mut i = 0usize;
    let mut acc = String::new();
    while i < len {
        let c = b[i];
        if c <= 32 { i += 1; continue }
        match c {
            b'[' => { i += 1; out(Tok::Open(false))?; }
            b'{' => { i += 1; out(Tok::Open(true))?; }
            b']' | b'}' => { i += 1; out(Tok::Close)?; }
            b':' => { i += 1; out(Tok::Colon)?; }
            b',' => { i += 1; out(Tok::Comma)?; }
            b'"' => {
                i += 1;
                let start = i;
                while i < len && b[i] != b'"' && b[i] != b'\\' { i += 1; }
                if i < len && b[i] == b'"' {
                    let sl = &s[start..i];
                    i += 1;
                    out(Tok::Str(Cow::Borrowed(sl)))?;
                } else {
                    acc.clear();
                    acc.push_str(&s[start..i]);
                    let mut closed = false;
                    while i < len {
                        let ch = b[i];
                        if ch == b'"' { i += 1; closed = true; break }
                        if ch == b'\\' {
                            i += 1;
                            if i >= len { out(Tok::Bad)?; return Ok(()) }
                            match b[i] {
                                b'u' => {
                                    i += 1;
                                    if i + 4 > len { out(Tok::Bad)?; return Ok(()) }
                                    let mut code = 0u32;
                                    for k in 0..4 {
                                        let Some(d) = (b[i + k] as char).to_digit(16) else { out(Tok::Bad)?; return Ok(()) };
                                        code = (code << 4) | d;
                                    }
                                    i += 4;
                                    acc.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                                }
                                b'n' => { acc.push('\n'); i += 1; }
                                b't' => { acc.push('\t'); i += 1; }
                                b'r' => { acc.push('\r'); i += 1; }
                                b'b' => { acc.push('\u{8}'); i += 1; }
                                b'f' => { acc.push('\u{c}'); i += 1; }
                                _ => {
                                    let ch_full = s[i..].chars().next().unwrap();
                                    acc.push(ch_full);
                                    i += ch_full.len_utf8();
                                }
                            }
                        } else {
                            let seg = i;
                            while i < len && b[i] != b'"' && b[i] != b'\\' { i += 1; }
                            acc.push_str(&s[seg..i]);
                        }
                    }
                    if closed { out(Tok::Str(Cow::Owned(std::mem::take(&mut acc))))?; }
                    else { out(Tok::Bad)?; return Ok(()) }
                }
            }
            _ => {
                let start = i;
                let num = c == b'-' || c.is_ascii_digit();
                i += 1;
                while i < len {
                    let ch = b[i];
                    if ch <= 32 || matches!(ch, b'[' | b'{' | b']' | b'}' | b'"' | b':' | b',') { break }
                    i += 1;
                }
                let sl = &s[start..i];
                out(if num { Tok::Num(sl) } else { Tok::Word(sl) })?;
            }
        }
    }
    Ok(())
}

/// Json.parse: the value of a JSON text, None when malformed (Parse.fin), Err past `MOST_DEPTH`.
pub fn parse(s: &str) -> Result<Option<J>, TooBig> {
    enum Frame { Arr(Vec<J>), Matrix(Vec<f32>), U32s(Vec<u32>), Obj(Vec<(String, J)>, Option<String>) }
    fn put(stack: &mut Vec<Frame>, top: &mut Option<J>, v: J) -> bool {
        match stack.last_mut() {
            None => *top = Some(v),
            Some(Frame::Arr(a)) => a.push(v),
            Some(Frame::Matrix(a)) => a.push(v.f32()),
            Some(Frame::U32s(a)) => { if let J::Num(r) = v { a.push(u32_read(&r).unwrap_or(0)); } }
            Some(Frame::Obj(a, k)) => match (k.take(), v) { (Some(k), v) => a.push((k, v)), (None, J::Str(s)) => *k = Some(s), _ => return false },
        }
        true
    }
    let (mut stack, mut top): (Vec<Frame>, Option<J>) = (vec![], None);
    // Err(None): malformed
    let read = lex(s, |t| {
        top = None; // a token after a finished value leaves none (Parse.tok)
        let ok = match t {
            Tok::Open(o) => {
                let f = if o {
                    Frame::Obj(vec![], None)
                } else {
                    match stack.last() {
                        Some(Frame::Obj(_, Some(k))) if k == "matrix" => Frame::Matrix(Vec::with_capacity(16)),
                        Some(Frame::Obj(_, Some(k))) if k == "faces" => Frame::U32s(Vec::new()),
                        _ => Frame::Arr(vec![]),
                    }
                };
                stack.push(f);
                if stack.len() > MOST_DEPTH { return Err(Some(TooBig)) }
                true
            }
            Tok::Close => match stack.pop() {
                None => false,
                Some(Frame::Matrix(a)) => put(&mut stack, &mut top, J::Matrix(a)),
                Some(Frame::U32s(a)) => put(&mut stack, &mut top, J::U32s(a)),
                Some(Frame::Arr(a)) => put(&mut stack, &mut top, J::Arr(a)),
                Some(Frame::Obj(a, _)) => put(&mut stack, &mut top, J::Obj(a)),
            },
            Tok::Colon | Tok::Comma => true,
            Tok::Str(s) => match stack.last_mut() {
                Some(Frame::Matrix(a)) => { a.push(0.0); true }
                Some(Frame::U32s(_)) => true,
                _ => put(&mut stack, &mut top, J::Str(s.into_owned())),
            },
            Tok::Num(r) => match stack.last_mut() {
                Some(Frame::Matrix(a)) => { a.push(fl::read(r).unwrap_or(0.0)); true }
                Some(Frame::U32s(a)) => { a.push(u32_read(r).unwrap_or(0)); true }
                _ => put(&mut stack, &mut top, J::Num(r.to_string())),
            },
            Tok::Word(w) => match stack.last_mut() {
                Some(Frame::Matrix(a)) => { a.push(0.0); true }
                Some(Frame::U32s(_)) => true,
                _ => put(&mut stack, &mut top, match w { "true" => J::Flag(true), "false" => J::Flag(false), _ => J::Null }),
            },
            Tok::Bad => false,
        };
        if ok { Ok(()) } else { Err(None) }
    });
    match read { Err(Some(big)) => return Err(big), Err(None) => return Ok(None), Ok(()) => {} }
    Ok(if stack.is_empty() { top } else { None })
}

/// U32.read: digits only, None past 32 bits (the runtime's check: n / 10 is the number before).
pub fn u32_read(s: &str) -> Option<u32> {
    if s.is_empty() { return None }
    let mut acc = 0u32;
    for b in s.bytes() {
        let d = (b as u32).wrapping_sub(48);
        if d > 9 { return None }
        let n = acc.wrapping_mul(10).wrapping_add(d);
        if n / 10 != acc { return None }
        acc = n;
    }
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
    fn nums(&self, key: &str) -> Vec<f32> { if let Some(J::Matrix(m)) = self.get(key) { return m.clone() } self.get_obj(key).elems().iter().map(J::f32).collect() }
    fn f32(&self) -> f32 { if let J::Num(r) = self { fl::read(r).unwrap_or(0.0) } else { 0.0 } }
    /// Glb.u32s: an array field's numbers as U32 (0 for one that does not read), what is no number left out
    fn u32s(&self, key: &str) -> Vec<u32> {
        if let Some(J::U32s(u)) = self.get(key) { return u.clone() }
        self.get_obj(key).elems().iter().filter_map(|j| if let J::Num(r) = j { Some(u32_read(r).unwrap_or(0)) } else { None }).collect()
    }
    fn u32_slice(&self, key: &str) -> Cow<'_, [u32]> {
        if let Some(J::U32s(u)) = self.get(key) { return Cow::Borrowed(u) }
        Cow::Owned(self.u32s(key))
    }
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

/// where an accessor's elements are: byte start, element count, stride, component type, normalized flag, and byte length
#[derive(Clone, Copy, Debug)]
struct Acc { start: u32, count: u32, stride: u32, ct: u32, len: u32, norm: bool }
fn csize(ct: u32) -> u32 { if ct <= 5121 { 1 } else if ct <= 5123 { 2 } else { 4 } }
fn ncomp(t: &str) -> u32 { match t { "SCALAR" => 1, "VEC2" => 2, "VEC3" => 3, "VEC4" => 4, _ => 16 } }
impl Acc {
    fn of(a: &J, views: &Tbl) -> Acc {
        let v = views.at(a.get_u32("bufferView", 0)); let ct = a.get_u32("componentType", 5126);
        let (start, count, vstride) = (v.get_u32("byteOffset", 0).wrapping_add(a.get_u32("byteOffset", 0)), a.get_u32("count", 0), v.get_u32("byteStride", 0));
        let esize = csize(ct).wrapping_mul(ncomp(a.get_str("type", "SCALAR")));
        let stride = if vstride == 0 { esize } else { vstride };
        let norm = matches!(a.get("normalized"), Some(J::Flag(true)));
        Acc { start, count, stride, ct, len: if count == 0 { 0 } else { stride.wrapping_mul(count - 1).wrapping_add(esize) }, norm }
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
/// Pos.of: an accessor's positions in world space (supports FLOAT plus KHR_mesh_quantization INT8/UINT8/INT16/UINT16, normalized or raw)
fn positions(a: &Acc, bin: &Bin, m: &M4) -> Result<Vec<[f32; 3]>, TooBig> {
    let is_id = *m == ID;
    if matches!(a.ct, 5120 | 5121 | 5122 | 5123) {
        if a.count as usize > 3 * MOST_TRIS { return Err(TooBig) }
        let bs = bin.slice(a.start, a.len);
        let cs = csize(a.ct) as usize;
        let esize = cs * 3;
        let stride = (a.stride as usize).max(esize);
        let max_n = if bs.len() >= esize { (bs.len() - esize) / stride + 1 } else { 0 };
        let n = (a.count as usize).min(max_n);
        let mut o = Vec::with_capacity(n);
        let norm = a.norm;
        for i in 0..n {
            let p = &bs[i * stride..i * stride + esize];
            let (x, y, z) = match a.ct {
                5120 => {
                    let dec = |b: u8| { let v = b as i8 as f32; if norm { (v / 127.0).max(-1.0) } else { v } };
                    (dec(p[0]), dec(p[1]), dec(p[2]))
                }
                5121 => {
                    let dec = |b: u8| { let v = b as f32; if norm { v / 255.0 } else { v } };
                    (dec(p[0]), dec(p[1]), dec(p[2]))
                }
                5122 => {
                    let dec = |q: &[u8]| { let v = i16::from_le_bytes([q[0], q[1]]) as f32; if norm { (v / 32767.0).max(-1.0) } else { v } };
                    (dec(&p[0..2]), dec(&p[2..4]), dec(&p[4..6]))
                }
                _ => {
                    let dec = |q: &[u8]| { let v = u16::from_le_bytes([q[0], q[1]]) as f32; if norm { v / 65535.0 } else { v } };
                    (dec(&p[0..2]), dec(&p[2..4]), dec(&p[4..6]))
                }
            };
            o.push(if is_id { [x, y, z] } else { m.app(x, y, z) });
        }
        return Ok(o)
    }
    let f = f32::from_bits;
    if a.start % 4 == 0 && a.stride % 4 == 0 {
        let wb = bin.word_bytes(a.start, a.len);
        let step = (3 + (a.stride.wrapping_sub(12) / 4) as usize) * 4;
        let mut o = Vec::with_capacity((a.count as usize).min(wb.len() / 12 + 1));
        let mut at = 0usize;
        if is_id {
            for _ in 0..a.count {
                let Some(p) = wb.get(at..at.saturating_add(12)) else { break };
                o.push([f32_le(&p[0..4]), f32_le(&p[4..8]), f32_le(&p[8..12])]);
                at = at.saturating_add(step);
            }
        } else {
            for _ in 0..a.count {
                let Some(p) = wb.get(at..at.saturating_add(12)) else { break };
                o.push(m.app(f32_le(&p[0..4]), f32_le(&p[4..8]), f32_le(&p[8..12])));
                at = at.saturating_add(step);
            }
        }
        return Ok(o)
    }
    if a.count as usize > 3 * MOST_TRIS { return Err(TooBig) }
    let bs = bin.slice(a.start, a.len); let step = 12 + a.stride.wrapping_sub(12) as u64;
    Ok((0..a.count as u64).map(|i| { let at = i * step; let (x, y, z) = (f(word_at(bs, at)), f(word_at(bs, at + 4)), f(word_at(bs, at + 8))); if is_id { [x, y, z] } else { m.app(x, y, z) } }).collect())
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

/// One mesh primitive decoded once in local space so instanced nodes (and `Same` extraction) never re-read buffers, indices or faces.
struct DecodedPrim {
    verts: Vec<[f32; 3]>,
    indices: Option<Vec<u32>>,
    in_bounds: bool,
    color: u32,
    local_faces: Option<Vec<u32>>,
    face_count: u32,
}

fn decode_prim(p: &J, name: &str, g: &Gltf) -> Result<Option<DecodedPrim>, TooBig> {
    if p.get_u32("mode", 4) != 4 { return Ok(None) }
    let verts = positions(&Acc::of(g.accs.at(p.get_obj("attributes").get_u32("POSITION", 0)), &g.views), &g.bin, &ID)?;
    let color = if p.get("material").is_some() {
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
    let starts = p.get_obj("extras").u32_slice("faces");
    let said = !starts.is_empty() && starts.windows(2).all(|w| w[0] < w[1]);
    if let Some(J::Num(r)) = p.get("indices") {
        let ix = indices(&Acc::of(g.accs.at(u32_read(r).unwrap_or(0)), &g.views), &g.bin)?;
        let n_tris = ix.len() / 3;
        if n_tris > MOST_TRIS { return Err(TooBig) }
        let local_faces = if said {
            let mut lf = Vec::with_capacity(n_tris);
            let mut cur = 0usize;
            let slen = starts.len();
            for t in ix.chunks_exact(3) {
                let v0 = t[0];
                if cur < slen && v0 >= starts[cur] {
                    while cur + 1 < slen && starts[cur + 1] <= v0 { cur += 1; }
                } else {
                    cur = starts.partition_point(|s| *s <= v0).saturating_sub(1);
                }
                lf.push(cur as u32);
            }
            Some(lf)
        } else {
            None
        };
        let face_count = if said { starts.len() as u32 } else { 0 };
        let vlen = verts.len();
        let in_bounds = ix.iter().all(|&i| (i as usize) < vlen);
        Ok(Some(DecodedPrim { verts, indices: Some(ix), in_bounds, color, local_faces, face_count }))
    } else {
        let n_tris = verts.len() / 3;
        if n_tris > MOST_TRIS { return Err(TooBig) }
        Ok(Some(DecodedPrim { verts, indices: None, in_bounds: true, color, local_faces: None, face_count: 0 }))
    }
}

fn emit_prims(prims: &[DecodedPrim], m: &M4, scratch: &mut Vec<[f32; 3]>, out: &mut Vec<Tri3>, faces: &mut Vec<u32>, next: &mut u32) -> Result<(), TooBig> {
    let is_id = *m == ID;
    for dp in prims {
        let vs: &[[f32; 3]] = if is_id {
            &dp.verts
        } else {
            scratch.clear();
            scratch.reserve(dp.verts.len());
            for v in &dp.verts { scratch.push(m.app(v[0], v[1], v[2])); }
            scratch.as_slice()
        };
        let first = out.len();
        let col = dp.color;
        if let Some(ix) = &dp.indices {
            let n_tris = ix.len() / 3;
            if out.len().saturating_add(n_tris) > MOST_TRIS { return Err(TooBig) }
            out.reserve(n_tris);
            if dp.in_bounds && vs.len() == dp.verts.len() {
                for t in ix.chunks_exact(3) {
                    out.push(Tri3 { a: vs[t[0] as usize], b: vs[t[1] as usize], c: vs[t[2] as usize], color: col });
                }
            } else {
                let mask_v = mask(vs.len());
                let at = |i: u32| vs.get((i as u64 & mask_v) as usize).copied().unwrap_or([0.0; 3]);
                for t in ix.chunks_exact(3) { out.push(Tri3 { a: at(t[0]), b: at(t[1]), c: at(t[2]), color: col }); }
            }
            if let Some(lf) = &dp.local_faces {
                faces.resize(first, u32::MAX); // a primitive before that said none
                faces.reserve(lf.len());
                let base = *next;
                faces.extend(lf.iter().map(|&f| base + f));
                *next += dp.face_count;
            }
        } else {
            let n_tris = vs.len() / 3;
            if out.len().saturating_add(n_tris) > MOST_TRIS { return Err(TooBig) }
            out.reserve(n_tris);
            for t in vs.chunks_exact(3) { out.push(Tri3 { a: t[0], b: t[1], c: t[2], color: col }); }
        }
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
pub fn tris_faces(bs: &[u8]) -> Result<(Vec<Tri3>, Vec<u32>), TooBig> { tris_same(bs).map(|t| (t.0, t.1)) }
/// A mesh that several nodes in a row show (backplane-step2glb's equal solids): its triangles as written, and each node's row-major
/// 3 x 4 place. `first`: where in `tris_faces`' triangles its first copy starts; the others follow it, `tris.len()` each.
pub struct Same { pub first: usize, pub tris: Vec<Tri3>, pub faces: Vec<u32>, pub at: Vec<[f32; 12]> }
/// `tris_faces`, and which of its triangles are copies of one another.
pub fn tris_same(bs: &[u8]) -> Result<(Vec<Tri3>, Vec<u32>, Vec<Same>), TooBig> {
    let u32_at = |at: u64| word_at(bs, at);
    if u32_at(0) != 1179937895 { return Ok((vec![], vec![], vec![])) }
    let jl = u32_at(12) as usize;
    let json = bs.get(20..).map(|r| &r[..jl.min(r.len())]).unwrap_or(&[]);
    let Some(j) = parse(&String::from_utf8_lossy(json))? else { return Ok((vec![], vec![], vec![])) };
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
    let mut runs: Vec<(u32, usize, Vec<[f32; 12]>)> = vec![]; // a mesh, where its first copy starts, its places in a row
    let mut decoded: Vec<Option<Vec<DecodedPrim>>> = (0..meshes.xs.len()).map(|_| None).collect();
    let mut scratch: Vec<[f32; 3]> = Vec::new();
    let mesh_mask = mask(meshes.xs.len());
    while let Some((idx, m)) = work.pop() {
        if fuel == 0 { break }
        fuel -= 1;
        let n = nodes.at(idx); let w = m.mul(&M4::of_node(n));
        work.extend(n.u32s("children").iter().rev().map(|k| (*k, w)));
        if work.len() > MOST_WALK { return Err(TooBig) }
        if n.get("mesh").is_some() {
            let ix = n.get_u32("mesh", 0);
            match runs.last_mut() { Some(r) if r.0 == ix => r.2.push(w.0), _ => runs.push((ix, out.len(), vec![w.0])) }
            let slot = (ix as u64 & mesh_mask) as usize;
            if let Some(entry) = decoded.get_mut(slot) {
                if entry.is_none() {
                    let mesh = &meshes.xs[slot];
                    let name = mesh.get_str("name", "");
                    let mut ps = Vec::new();
                    for p in mesh.get_obj("primitives").elems() {
                        if let Some(dp) = decode_prim(p, name, &g)? { ps.push(dp); }
                    }
                    *entry = Some(ps);
                }
                emit_prims(entry.as_deref().unwrap_or(&[]), &w, &mut scratch, &mut out, &mut faces, &mut next)?;
            }
        }
    }
    // faces only when every triangle has one (a file that says them for some primitives only is read as one that says none)
    if faces.len() != out.len() || faces.contains(&u32::MAX) { faces.clear() }
    let mut same = vec![];
    let ours = asset.get_str("generator", "").starts_with("backplane-step2glb"); // nobody asks it of another program's
    for (ix, first, at) in runs.into_iter().filter(|r| ours && r.2.len() > 1) {
        let slot = (ix as u64 & mesh_mask) as usize;
        if let Some(Some(ps)) = decoded.get(slot) {
            let (mut tris, mut own, mut next) = (vec![], vec![], 0u32);
            emit_prims(ps, &ID, &mut scratch, &mut tris, &mut own, &mut next)?;
            if faces.is_empty() { own.clear() }
            if !tris.is_empty() { same.push(Same { first, tris, faces: own, at }) }
        }
    }
    Ok((out, faces, same))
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

    #[test] fn khr_mesh_quantization_positions_decode_all_integer_types() {
        // 1. UNSIGNED_SHORT (5123) normalized with 8-byte stride (4-byte aligned, 2-byte pad) + node scale & translation
        let mut bin_u16 = Vec::new();
        for (x, y, z) in [(0u16, 0u16, 0u16), (65535, 0, 0), (0, 65535, 32767)] {
            bin_u16.extend_from_slice(&x.to_le_bytes());
            bin_u16.extend_from_slice(&y.to_le_bytes());
            bin_u16.extend_from_slice(&z.to_le_bytes());
            bin_u16.extend_from_slice(&0u16.to_le_bytes()); // pad to 8-byte stride
        }
        let j_u16 = r#"{"extensionsUsed":["KHR_mesh_quantization"],"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0,"translation":[10,20,30],"scale":[2,4,6]}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"accessors":[{"bufferView":0,"componentType":5123,"normalized":true,"count":3,"type":"VEC3"}],"bufferViews":[{"byteOffset":0,"byteLength":24,"byteStride":8}]}"#;
        let ts = tris(&glb(j_u16, &bin_u16)).unwrap();
        assert_eq!(ts.len(), 1);
        assert!((ts[0].a[0] - 10.0).abs() < 1e-4 && (ts[0].a[1] - 20.0).abs() < 1e-4 && (ts[0].a[2] - 30.0).abs() < 1e-4);
        assert!((ts[0].b[0] - 12.0).abs() < 1e-4 && (ts[0].b[1] - 20.0).abs() < 1e-4);
        assert!((ts[0].c[1] - 24.0).abs() < 1e-4 && (ts[0].c[2] - 33.0).abs() < 1e-3);

        // 2. SHORT (5122) unnormalized, tightly packed (6-byte stride) + negative values
        let mut bin_i16 = Vec::new();
        for (x, y, z) in [(-10i16, 0i16, 5i16), (20, -30, 0), (0, 40, -50)] {
            bin_i16.extend_from_slice(&x.to_le_bytes());
            bin_i16.extend_from_slice(&y.to_le_bytes());
            bin_i16.extend_from_slice(&z.to_le_bytes());
        }
        let j_i16 = r#"{"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"accessors":[{"bufferView":0,"componentType":5122,"count":3,"type":"VEC3"}],"bufferViews":[{"byteOffset":0,"byteLength":18}]}"#;
        let ts = tris(&glb(j_i16, &bin_i16)).unwrap();
        assert_eq!(ts[0].a, [-10.0, 0.0, 5.0]);
        assert_eq!(ts[0].b, [20.0, -30.0, 0.0]);
        assert_eq!(ts[0].c, [0.0, 40.0, -50.0]);

        // 3. BYTE (5120) normalized (clamps -128 -> -1.0) and UNSIGNED_BYTE (5121) normalized with 4-byte stride
        let bin_i8: Vec<u8> = vec![128, 0, 127, 0,  0, 127, 0, 0,  127, 0, 0, 0];
        let j_i8 = r#"{"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"accessors":[{"bufferView":0,"componentType":5120,"normalized":true,"count":3,"type":"VEC3"}],"bufferViews":[{"byteOffset":0,"byteLength":12,"byteStride":4}]}"#;
        let ts = tris(&glb(j_i8, &bin_i8)).unwrap();
        assert_eq!(ts[0].a, [-1.0, 0.0, 1.0]);
        assert_eq!(ts[0].b, [0.0, 1.0, 0.0]);

        let bin_u8: Vec<u8> = vec![0, 0, 0, 0,  255, 0, 0, 0,  0, 255, 0, 0];
        let j_u8 = r#"{"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"accessors":[{"bufferView":0,"componentType":5121,"normalized":true,"count":3,"type":"VEC3"}],"bufferViews":[{"byteOffset":0,"byteLength":12,"byteStride":4}]}"#;
        let ts = tris(&glb(j_u8, &bin_u8)).unwrap();
        assert_eq!(ts[0].a, [0.0, 0.0, 0.0]);
        assert_eq!(ts[0].b, [1.0, 0.0, 0.0]);
        assert_eq!(ts[0].c, [0.0, 1.0, 0.0]);
    }

    #[test] fn instanced_mesh_cache_matches_faces_and_same_groups() {
        let pos: Vec<f32> = (0..6).flat_map(|i| [i as f32, 0.0, (i % 2) as f32]).collect();
        // Out-of-order face indices in second triangle to exercise both linear cursor and partition_point fallback
        let ix: Vec<u8> = [3u32, 4, 5, 0, 1, 2, 3, 5, 4].iter().flat_map(|x| x.to_le_bytes()).collect();
        let mut bin = floats(&pos);
        let ix_off = bin.len();
        bin.extend(&ix);
        let j = format!(
            r#"{{"asset":{{"generator":"backplane-step2glb"}},"scenes":[{{"nodes":[0,1]}}],"nodes":[{{"mesh":0,"translation":[1,0,0]}},{{"mesh":0,"translation":[5,0,0]}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1,"extras":{{"faces":[0,3]}}}}]}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":6,"type":"VEC3"}},{{"bufferView":1,"componentType":5125,"count":9,"type":"SCALAR"}}],"bufferViews":[{{"byteOffset":0,"byteLength":{ix_off}}},{{"byteOffset":{ix_off},"byteLength":36}}]}}"#
        );
        let (ts, fs, same) = tris_same(&glb(&j, &bin)).unwrap();
        assert_eq!(ts.len(), 6);
        assert_eq!(fs, vec![1, 0, 1, 3, 2, 3]);
        assert_eq!(same.len(), 1);
        assert_eq!(same[0].first, 0);
        assert_eq!(same[0].tris.len(), 3);
        assert_eq!(same[0].faces, vec![1, 0, 1]);
        assert_eq!(same[0].at.len(), 2);
        assert_eq!(ts[0].a[0], 4.0); // 3.0 + translation 1.0
        assert_eq!(ts[3].a[0], 8.0); // 3.0 + translation 5.0
    }

    #[test] #[ignore] fn bench_glb_decode() {
        // 1. Instanced assembly: 1 mesh with 2000 tris & 200 faces, placed 200 times (400,000 tris total, 40,000 faces)
        let n_verts = 1002usize;
        let n_tris = 2000usize;
        let mut pos = Vec::with_capacity(n_verts * 3);
        for i in 0..n_verts { pos.extend_from_slice(&[(i % 50) as f32 * 0.1, (i / 50) as f32 * 0.1, (i % 7) as f32 * 0.05]); }
        let mut ix = Vec::with_capacity(n_tris * 3);
        for t in 0..n_tris { let v = (t / 2) as u32 % (n_verts as u32 - 2); ix.extend_from_slice(&[v, v + 1, v + 2]); }
        let mut bin = floats(&pos);
        let ix_off = bin.len();
        bin.extend(ix.iter().flat_map(|x| x.to_le_bytes()));
        let faces_s: String = (0..200).map(|f| (f * 5).to_string()).collect::<Vec<_>>().join(",");
        let nodes_s: String = (0..200).map(|k| format!(r#"{{"mesh":0,"matrix":[1,0,0,0,0,1,0,0,0,0,1,0,{},0,0,1]}}"#, k)).collect::<Vec<_>>().join(",");
        let root_ids: String = (0..200).map(|k| k.to_string()).collect::<Vec<_>>().join(",");
        let inst_json = format!(
            r#"{{"asset":{{"version":"2.0","generator":"backplane-step2glb"}},"scenes":[{{"nodes":[{root_ids}]}}],"nodes":[{nodes_s}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1,"material":0,"extras":{{"faces":[{faces_s}]}}}}]}}],"materials":[{{"pbrMetallicRoughness":{{"baseColorFactor":[0.6,0.65,0.7,1]}}}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":{n_verts},"type":"VEC3"}},{{"bufferView":1,"componentType":5125,"count":{},"type":"SCALAR"}}],"bufferViews":[{{"byteOffset":0,"byteLength":{ix_off}}},{{"byteOffset":{ix_off},"byteLength":{}}}]}}"#,
            ix.len(), ix.len() * 4
        );
        let inst_glb = glb(&inst_json, &bin);

        // 2. Single large STEP mesh: 200,000 tris & 20,000 faces in extras.faces
        let big_v = 100_002usize;
        let big_t = 200_000usize;
        let mut bpos = Vec::with_capacity(big_v * 3);
        for i in 0..big_v { bpos.extend_from_slice(&[(i % 500) as f32 * 0.01, (i / 500) as f32 * 0.01, (i % 5) as f32 * 0.01]); }
        let mut bix = Vec::with_capacity(big_t * 3);
        for t in 0..big_t { let v = (t / 2) as u32; bix.extend_from_slice(&[v, v + 1, v + 2]); }
        let mut bbin = floats(&bpos);
        let bix_off = bbin.len();
        bbin.extend(bix.iter().flat_map(|x| x.to_le_bytes()));
        let bfaces_s: String = (0..20_000).map(|f| (f * 5).to_string()).collect::<Vec<_>>().join(",");
        let big_json = format!(
            r#"{{"asset":{{"version":"2.0","generator":"backplane-step2glb"}},"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1,"material":0,"extras":{{"faces":[{bfaces_s}]}}}}]}}],"materials":[{{"pbrMetallicRoughness":{{"baseColorFactor":[0.5,0.6,0.7,1]}}}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":{big_v},"type":"VEC3"}},{{"bufferView":1,"componentType":5125,"count":{},"type":"SCALAR"}}],"bufferViews":[{{"byteOffset":0,"byteLength":{bix_off}}},{{"byteOffset":{bix_off},"byteLength":{}}}]}}"#,
            bix.len(), bix.len() * 4
        );
        let big_glb = glb(&big_json, &bbin);

        let measure = |label: &str, data: &[u8]| {
            let mut times = vec![];
            let mut summary = (0usize, 0usize, 0usize);
            for _ in 0..7 {
                let t0 = std::time::Instant::now();
                let (ts, fs, same) = tris_same(data).unwrap();
                times.push(t0.elapsed().as_secs_f64() * 1000.0);
                summary = (ts.len(), fs.len(), same.len());
            }
            times.sort_by(|a, b| a.partial_cmp(b).unwrap());
            eprintln!("BENCH {label}: size={} B, tris={}, faces={}, same={}, median={:.2} ms, min={:.2} ms", data.len(), summary.0, summary.1, summary.2, times[3], times[0]);
        };
        measure("instanced_200x2k", &inst_glb);
        measure("single_200k_20kfaces", &big_glb);
    }
    }
}
