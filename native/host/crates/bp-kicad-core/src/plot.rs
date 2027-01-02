//! core/plot's hub side in Rust: a phone's delta against what it holds
//! (Plot.delta, Plot.quiet) and the frames it receives (Plot.msg.fam, Plot.msg.solid), byte for byte.
//! Laws plot_delta_exact, plot_unchanged_sends_nothing are stated as Rust tests below.

/// The plot format has one u32 for RGB. Reserve bit 24 for file-authored
/// colors so width remains a physical width. Only the optional marker goes on the wire.
pub const AUTHORED: u32 = 1 << 24;
#[derive(Clone, Debug, PartialEq)]
pub struct Chunk { pub sig: u32, pub layer: u32, pub color: u32, pub alpha: u32, pub mode: u32, pub width: u32, pub d: Vec<u8>, pub info: String }
impl Chunk {
    pub fn authored(&self) -> bool { self.color & AUTHORED != 0 }
    pub fn rgb(&self) -> u32 { self.color & 0xffffff }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect { pub x0: u32, pub y0: u32, pub x1: u32, pub y1: u32 }
#[derive(Clone, Debug, PartialEq)]
/// `faces`: the triangles' B-rep faces as runs (varints, one a face: how many triangles in a row are of it), when the model's mesher said
/// them (a STEP's, unthinned): a client smooths normals within a face and leaves every face's edge crisp. Empty otherwise.
/// `short`: the same model with its equal parts written once, when that is much less.
/// `without`: what a board too large for the apps is drawn without ("lettering", "silkscreen"), for the page to say so; "" for one drawn whole.
pub struct Solid { pub n: u32, pub b: [u32; 6], pub d: Vec<u8>, pub faces: Vec<u8>, pub without: &'static str, pub short: Option<Box<Short>> }
pub use super::unfold::{mesh_box, unfold, Short};
#[derive(Clone, Debug, PartialEq)]
/// `note`: a line the page shows over the drawing (a Gerber set's: kicad/gerber), `warn` when it is a warning (amber); empty for others.
pub struct Plot { pub cs: Vec<Chunk>, pub b: Rect, pub thick: u32, pub solid: Option<Solid>, pub edge: Rect, pub note: String, pub warn: bool }
#[derive(Clone, Debug, PartialEq)]
pub enum Ref { Keep(usize), KeepHash(u64), Fresh(usize) } // Fresh: index into the plot's chunks

fn same(a: &Chunk, b: &Chunk) -> bool { a.sig == b.sig && a.layer == b.layer && a.color == b.color && a.alpha == b.alpha && a.mode == b.mode && a.width == b.width && a.d == b.d && a.info == b.info }

/// Content-addressed 64-bit FNV-1a id of a 2D plot chunk (`keptChunks` cache across board switches).
pub fn chunk_id(c: &Chunk) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    let mut feed = |bytes: &[u8]| { for &b in bytes { h = (h ^ b as u64).wrapping_mul(0x100000001b3); } };
    for n in [c.sig, c.layer, c.color, c.alpha, c.mode, c.width] { feed(&n.to_le_bytes()); }
    feed(&c.d);
    h
}

fn chunk_key(c: &Chunk) -> (u32, u32, u32, u32, u32, u32, usize, usize) {
    (c.sig, c.layer, c.color, c.alpha, c.mode, c.width, c.d.len(), c.info.len())
}

enum HeldSlot { One(usize), Many(Vec<usize>) }

struct HeldIndex<'a> {
    held: &'a [Chunk],
    map: Option<std::collections::HashMap<(u32, u32, u32, u32, u32, u32, usize, usize), HeldSlot>>,
}

impl<'a> HeldIndex<'a> {
    fn new(held: &'a [Chunk]) -> Self {
        if held.len() <= 16 {
            return Self { held, map: None };
        }
        let mut map = std::collections::HashMap::with_capacity(held.len());
        for (k, c) in held.iter().enumerate() {
            map.entry(chunk_key(c))
                .and_modify(|slot| match slot {
                    HeldSlot::One(first) => *slot = HeldSlot::Many(vec![*first, k]),
                    HeldSlot::Many(v) => v.push(k),
                })
                .or_insert(HeldSlot::One(k));
        }
        Self { held, map: Some(map) }
    }

    fn position(&self, n: &Chunk) -> Option<usize> {
        let Some(map) = &self.map else {
            return self.held.iter().position(|o| same(n, o));
        };
        match map.get(&chunk_key(n))? {
            HeldSlot::One(k) => same(n, &self.held[*k]).then_some(*k),
            HeldSlot::Many(v) => v.iter().copied().find(|&k| same(n, &self.held[k])),
        }
    }
}

/// Plot.delta: each new chunk as the index of the first equal chunk the phone holds, else itself.
pub fn delta(ns: &[Chunk], held: &[Chunk]) -> Vec<Ref> {
    let idx = HeldIndex::new(held);
    ns.iter().enumerate().map(|(i, n)| match idx.position(n) { Some(k) => Ref::Keep(k), None => Ref::Fresh(i) }).collect()
}
/// Content-addressed delta: uses `Keep(idx)` for current-view chunks, `KeepHash(h)` for chunks in the
/// client's persistent `keptChunks` cache, and `Fresh(i)` only for chunks the client does not hold anywhere.
pub fn delta_kept(ns: &[Chunk], held: &[Chunk], kept: &std::collections::HashSet<u64>) -> Vec<Ref> {
    // No advertised cache hits are possible. The frame writer hashes fresh chunks for the client.
    if kept.is_empty() { return delta(ns, held) }
    let idx = HeldIndex::new(held);
    ns.iter().enumerate().map(|(i, n)| {
        if let Some(k) = idx.position(n) { Ref::Keep(k) }
        else { let id = chunk_id(n); if kept.contains(&id) { Ref::KeepHash(id) } else { Ref::Fresh(i) } }
    }).collect()
}
/// Plot.quiet: the delta changes nothing for a phone holding `held` chunks (each kept where it was).
pub fn quiet(rs: &[Ref], held: usize) -> bool { rs.len() == held && rs.iter().enumerate().all(|(i, r)| *r == Ref::Keep(i)) }
/// Plot.apply: what the phone rebuilds.
pub fn apply(rs: &[Ref], ns: &[Chunk], held: &[Chunk]) -> Vec<Chunk> {
    rs.iter().enumerate().map(|(pos, r)| match r { Ref::Keep(k) => held[*k].clone(), Ref::KeepHash(_) => ns[pos].clone(), Ref::Fresh(i) => ns[*i].clone() }).collect()
}

// --- CBOR, in the hub's dialect, written straight onto the frame
fn head(o: &mut Vec<u8>, major: u8, n: u32) {
    let mb = major << 5;
    if n < 24 { o.push(mb | n as u8) } else if n < 256 { o.extend([mb | 24, n as u8]) } else if n < 65536 { o.push(mb | 25); o.extend((n as u16).to_be_bytes()) } else { o.push(mb | 26); o.extend(n.to_be_bytes()) }
}
fn text(o: &mut Vec<u8>, s: &str) { head(o, 3, s.len() as u32); o.extend(s.as_bytes()) }
fn uint(o: &mut Vec<u8>, n: u32) { head(o, 0, n) }
/// Cb.int: a two's complement U32 as major 0 or 1.
fn int(o: &mut Vec<u8>, v: u32) { if v >= 2147483648 { head(o, 1, !v) } else { head(o, 0, v) } }
fn rect(o: &mut Vec<u8>, r: &Rect) { head(o, 4, 4); int(o, r.x0); int(o, r.y0); int(o, r.x1); int(o, r.y1) }
fn bytes(o: &mut Vec<u8>, d: &[u8]) { head(o, 2, d.len() as u32); o.extend(d) }

fn hex16(o: &mut Vec<u8>, h: u64) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 16];
    for (i, slot) in buf.iter_mut().enumerate() {
        *slot = HEX[((h >> (60 - i * 4)) & 0xf) as usize];
    }
    head(o, 3, 16);
    o.extend_from_slice(&buf);
}

/// Plot.msg.fam: `{1: "plot", 31: key, fam, base, box, thick, edge, cs}`.
pub fn frame(key: &str, fam: &str, base: &str, p: &Plot, rs: &[Ref]) -> Vec<u8> { frame_kept(key, fam, base, p, rs, false) }
/// `frame` with optional content-addressed chunk hashes (`h` on fresh chunks, 16-hex string entries for `KeepHash`).
pub fn frame_kept(key: &str, fam: &str, base: &str, p: &Plot, rs: &[Ref], with_hash: bool) -> Vec<u8> {
    frame_versioned(key, fam, base, p, rs, with_hash, 0, 0)
}
/// An index refers to one specific picture of the named source. Optional text
/// fields keep old decoders working and avoid integer precision loss on Web.
pub fn frame_versioned(key: &str, fam: &str, base: &str, p: &Plot, rs: &[Ref], with_hash: bool, id: u64, previous: u64) -> Vec<u8> {
    let indexed = previous != 0 && rs.iter().any(|r| matches!(r, Ref::Keep(_)));
    let payload: usize = rs.iter().map(|r| match r {
        Ref::Keep(_) => 5,
        Ref::KeepHash(_) => 18,
        Ref::Fresh(i) => p.cs[*i].d.len() + if with_hash { 80 } else { 60 },
    }).sum();
    let mut o = Vec::with_capacity(256 + key.len() + fam.len() + base.len() + p.note.len() + payload);
    head(&mut o, 5, 8 + u32::from(id != 0) + u32::from(indexed) + (!p.note.is_empty()) as u32 * 2); uint(&mut o, 1); text(&mut o, "plot"); uint(&mut o, 31); text(&mut o, key);
    if id != 0 { text(&mut o, "plotId"); hex16(&mut o, id); }
    if indexed { text(&mut o, "baseId"); hex16(&mut o, previous); }
    if !p.note.is_empty() { text(&mut o, "note"); text(&mut o, &p.note); text(&mut o, "warn"); uint(&mut o, p.warn as u32); }
    text(&mut o, "fam"); text(&mut o, fam); text(&mut o, "base"); text(&mut o, base);
    text(&mut o, "box"); rect(&mut o, &p.b); text(&mut o, "thick"); uint(&mut o, p.thick); text(&mut o, "edge"); rect(&mut o, &p.edge);
    text(&mut o, "cs"); head(&mut o, 4, rs.len() as u32);
    for r in rs { match r {
        Ref::Keep(k) => uint(&mut o, *k as u32),
        Ref::KeepHash(h) => hex16(&mut o, *h),
        Ref::Fresh(i) => { let c = &p.cs[*i];
            let authored = c.authored();
            head(&mut o, 5, 7 + u32::from(with_hash) + u32::from(authored));
            if authored { text(&mut o, "own"); uint(&mut o, 1); }
            text(&mut o, "s"); uint(&mut o, c.sig); text(&mut o, "l"); uint(&mut o, c.layer); text(&mut o, "c"); uint(&mut o, c.rgb()); text(&mut o, "a"); uint(&mut o, c.alpha);
            text(&mut o, "m"); uint(&mut o, c.mode); text(&mut o, "w"); uint(&mut o, c.width); text(&mut o, "d"); bytes(&mut o, &c.d);
            if with_hash { text(&mut o, "h"); hex16(&mut o, chunk_id(c)); } }
    } }
    o
}
/// A model's id on the wire: FNV-1a, 64 bits, of its `mesh` bytes. A phone keeps the model it last showed and names it (as 16 hex digits,
/// `viewer.watch {kept}`); the hub then sends that model only if it changed. The phones compute the same over the bytes they received.
pub fn mesh_id(d: &[u8]) -> u64 { d.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3)) }
/// Plot.msg.solid: `{1: "plot", 31: key, box3, n, mesh}`, with `faces` and `without` when there are any (a client that does not know them skips them).
pub fn solid_frame(key: &str, so: &Solid) -> Vec<u8> {
    let mut o = Vec::with_capacity(64 + key.len() + so.d.len() + so.faces.len() + if so.faces.is_empty() { 0 } else { 16 });
    head(&mut o, 5, 5 + !so.faces.is_empty() as u32 + !so.without.is_empty() as u32); uint(&mut o, 1); text(&mut o, "plot"); uint(&mut o, 31); text(&mut o, key);
    text(&mut o, "box3"); head(&mut o, 4, 6); for v in so.b { int(&mut o, v) }
    text(&mut o, "n"); uint(&mut o, so.n); text(&mut o, "mesh"); bytes(&mut o, &so.d);
    if !so.faces.is_empty() { text(&mut o, "faces"); bytes(&mut o, &so.faces); }
    if !so.without.is_empty() { text(&mut o, "without"); text(&mut o, so.without); }
    o
}

/// `solid_frame` for a client that asked for places, of a model that has them: `n` counts the triangles in `mesh` alone, `same` holds
/// the rest (`Short`). `unfold` makes the frame `solid_frame` would have been.
pub fn short_frame(key: &str, so: &Solid, s: &Short) -> Vec<u8> {
    let mut o = Vec::with_capacity(96 + key.len() + s.d.len() + s.faces.len() + s.same.len());
    head(&mut o, 5, 8); uint(&mut o, 1); text(&mut o, "plot"); uint(&mut o, 31); text(&mut o, key);
    text(&mut o, "id"); hex16(&mut o, mesh_id(&so.d)); // the whole model's: what `kept` names it by
    text(&mut o, "box3"); head(&mut o, 4, 6); for v in so.b { int(&mut o, v) }
    text(&mut o, "n"); uint(&mut o, s.n); text(&mut o, "mesh"); bytes(&mut o, &s.d);
    text(&mut o, "faces"); bytes(&mut o, &s.faces); text(&mut o, "same"); bytes(&mut o, &s.same);
    o
}

/// A whole model's frame as one of a model still gaining detail (`viewer.watch {levels}`): `level: 0`, a rough picture that the same
/// source's next model replaces. A frame without `level` is the model itself. Nothing is measured on, kept or named from a rough one.
pub fn rough_frame(b: &[u8]) -> Vec<u8> {
    let Some((5, pairs, _)) = item(b, 0).filter(|i| i.1 < 23 && b[0] & 31 < 23) else { return b.to_vec() };
    let mut o = Vec::with_capacity(b.len() + 8); head(&mut o, 5, pairs as u32 + 1); o.extend_from_slice(&b[1..]); text(&mut o, "level"); uint(&mut o, 0); o
}

/// The bytes of one CBOR item of these frames from `at`: its head's major and number, and where it ends.
fn item(b: &[u8], at: usize) -> Option<(u8, usize, usize)> {
    let h = *b.get(at)?; let (major, low) = (h >> 5, h & 31);
    let w = match low { 0..=23 => 0, 24 => 1, 25 => 2, 26 => 4, _ => return None };
    let n = if w == 0 { low as usize } else { b.get(at + 1..at + 1 + w)?.iter().fold(0, |n, x| n << 8 | *x as usize) };
    let from = at + 1 + w;
    let end = match major {
        0 | 1 => from,
        2 | 3 => from.checked_add(n).filter(|e| *e <= b.len())?,
        4 | 5 => { let mut e = from; for _ in 0..n * (major as usize - 3) { e = item(b, e)?.2 } e }
        _ => return None,
    };
    Some((major, n, end))
}
/// A model's or part's frame (`solid_frame`, `short_frame`, `part_frame`) for a client that reads packed meshes: `mesh` and `same` in
/// meshpack.rs's form, `packed: 1` saying so, and a whole model's `id`, since the client cannot count it from these bytes. None when the frame
/// has no mesh that packs, or packing gains nothing: the frame goes as it is.
pub fn packed_frame(b: &[u8]) -> Option<Vec<u8>> {
    let (5, pairs, _) = item(b, 0)? else { return None };
    let mut at = 1 + if b[0] & 31 < 24 { 0 } else { 1usize << (b[0] & 3) };
    let mut all: Vec<(&[u8], &[u8], &[u8])> = vec![]; // each pair as written, then the key's own bytes and the value's
    for _ in 0..pairs {
        let (_, kn, k) = item(b, at)?; let (vm, vn, v) = item(b, k)?;
        all.push((&b[at..v], &b[(k - kn.min(k - at))..k], if matches!(vm, 2 | 3) { &b[v - vn..v] } else { &b[k..v] })); at = v;
    }
    let get = |k: &str| all.iter().find(|p| p.1 == k.as_bytes()).map(|p| p.2);
    let (mesh, runs) = (get("mesh")?, get("faces").unwrap_or(&[]));
    let n = item(get("n")?, 0)?.1 as u32;
    let small = super::meshpack::pack(n, mesh, runs)?;
    let same = match get("same") { Some(s) => Some(super::meshpack::pack_same(s)?), None => None };
    if small.len() + same.as_ref().map_or(0, Vec::len) >= mesh.len() + get("same").map_or(0, <[u8]>::len) { return None }
    let id = get("part").is_none() && get("id").is_none();
    let mut o = Vec::with_capacity(b.len() - mesh.len() + small.len() + 64);
    head(&mut o, 5, pairs as u32 + 1 + id as u32);
    for p in &all { match p.1 {
        b"mesh" => { text(&mut o, "packed"); uint(&mut o, 1); if id { text(&mut o, "id"); hex16(&mut o, mesh_id(mesh)) } text(&mut o, "mesh"); bytes(&mut o, &small) }
        b"same" => { text(&mut o, "same"); bytes(&mut o, same.as_deref()?) }
        _ => o.extend_from_slice(p.0),
    } }
    Some(o)
}

/// A piece of a `patch_frame`: `Copy(at, n)` of the frame the client holds, or new bytes.
pub enum Op<'a> { Copy(u32, u32), New(&'a [u8]) }
/// A model's frame as a patch of the one sent before it: `{1: "plot", 31: key, hash, patch: [at, n | bytes, ...]}`, `hash` that of the whole new frame.
pub fn patch_frame(key: &str, hash: u64, ops: &[Op]) -> Vec<u8> {
    let mut o = Vec::with_capacity(64 + key.len() + ops.iter().map(|x| match x { Op::Copy(..) => 10, Op::New(b) => 5 + b.len() }).sum::<usize>());
    head(&mut o, 5, 4); uint(&mut o, 1); text(&mut o, "plot"); uint(&mut o, 31); text(&mut o, key);
    text(&mut o, "hash"); hex16(&mut o, hash);
    text(&mut o, "patch"); head(&mut o, 4, ops.iter().map(|x| match x { Op::Copy(..) => 2, Op::New(_) => 1 }).sum());
    for x in ops { match x { Op::Copy(at, n) => { uint(&mut o, *at); uint(&mut o, *n) } Op::New(b) => bytes(&mut o, b) } }
    o
}

/// The parts of a board's model start again: `{1: "plot", 31: key, parts: {of, rev}}` (docs/PHONE-DATA.md).
pub fn parts_frame(key: &str, of: u32, rev: &str) -> Vec<u8> {
    let mut o = Vec::with_capacity(64 + key.len() + rev.len());
    head(&mut o, 5, 3); uint(&mut o, 1); text(&mut o, "plot"); uint(&mut o, 31); text(&mut o, key);
    text(&mut o, "parts"); head(&mut o, 5, 2); text(&mut o, "of"); uint(&mut o, of); text(&mut o, "rev"); text(&mut o, rev);
    o
}
/// One part model and its instances: `{1: "plot", 31: key, part, n, mesh, at, refs, done}`; `at` is 12 little-endian f32 an instance.
pub fn part_frame(key: &str, id: &str, n: u32, mesh: &[u8], at: &[[f32; 12]], refs: &[String], done: u32) -> Vec<u8> { part_frame_faces(key, id, n, mesh, at, refs, done, &[]) }
/// `part_frame` with its triangles' B-rep faces (`Solid::faces`), when its mesher said them.
#[allow(clippy::too_many_arguments)]
pub fn part_frame_faces(key: &str, id: &str, n: u32, mesh: &[u8], at: &[[f32; 12]], refs: &[String], done: u32, faces: &[u8]) -> Vec<u8> {
    let mut o = Vec::with_capacity(96 + key.len() + id.len() + mesh.len() + faces.len() + at.len() * 48 + refs.iter().map(|r| r.len() + 2).sum::<usize>());
    head(&mut o, 5, if faces.is_empty() { 8 } else { 9 }); uint(&mut o, 1); text(&mut o, "plot"); uint(&mut o, 31); text(&mut o, key);
    text(&mut o, "part"); text(&mut o, id); text(&mut o, "n"); uint(&mut o, n); text(&mut o, "mesh"); bytes(&mut o, mesh);
    text(&mut o, "at"); head(&mut o, 2, (at.len() * 48) as u32);
    for m in at { for x in m { o.extend_from_slice(&x.to_le_bytes()); } }
    text(&mut o, "refs"); head(&mut o, 4, refs.len() as u32); for r in refs { text(&mut o, r) }
    text(&mut o, "done"); uint(&mut o, done);
    if !faces.is_empty() { text(&mut o, "faces"); bytes(&mut o, faces); }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ch(sig: u32, d: &[u8], info: &str) -> Chunk { Chunk { sig, layer: 5, color: 0xff00, alpha: 200, mode: 1, width: 500, d: d.to_vec(), info: info.into() } }
    // law plot_delta_exact: what the phone rebuilds from the delta is exactly the new plot, whatever it held
    #[test] fn a_packed_frame_is_the_frame_with_its_meshes_packed() {
        use super::super::meshpack::{unpack, unpack_same};
        let mut d = vec![]; for i in 0..200u32 { d.extend([if i == 0 { 5 } else { 0 }, 2, 0, 0, 0, 2, 0, 1, 1, 0]) }
        let so = Solid { n: 200, b: [1, 2, 3, 4, 5, 6], d: d.clone(), faces: vec![100, 100], without: "lettering", short: None };
        let count = |f: &[u8]| (item(f, 0).unwrap().1, item(f, 0).unwrap().2);
        let field = |f: &[u8], k: &str| { let mut key = vec![]; text(&mut key, k); let at = f.windows(key.len()).position(|w| w == key).unwrap() + key.len(); let (m, n, e) = item(f, at).unwrap(); if m == 2 || m == 3 { f[e - n..e].to_vec() } else { f[at..e].to_vec() } };
        let whole = solid_frame("2|k", &so); let f = packed_frame(&whole).unwrap();
        assert_eq!(count(&f), (count(&whole).0 + 2, f.len())); assert!(f.len() < whole.len());
        assert_eq!(field(&f, "id"), format!("{:016x}", mesh_id(&d)).into_bytes());
        for k in ["box3", "n", "faces", "without"] { assert_eq!(field(&f, k), field(&whole, k), "{k}") }
        let back = unpack(200, &field(&f, "mesh")).unwrap(); assert_eq!(mesh_box(200, &back), mesh_box(200, &d));
        let part = part_frame_faces("2|k", "step1", 200, &d, &[[0.5; 12]; 2], &["R1".into(), "a\"é".into()], 2, &[200, 0].map(|_: i32| 100));
        let f = packed_frame(&part).unwrap(); assert_eq!(count(&f), (count(&part).0 + 1, f.len()));
        for k in ["at", "refs", "done", "part"] { assert_eq!(field(&f, k), field(&part, k), "{k}") }
        let mut same: Vec<u8> = [200, 1, d.len() as u32, 0].iter().flat_map(|w: &u32| w.to_le_bytes()).collect(); same.extend([0; 48]); same.extend(&d);
        let sh = Short { n: 0, d: vec![], faces: vec![], same };
        let f = packed_frame(&short_frame("2|k", &so, &sh)).unwrap(); assert_eq!(count(&f).1, f.len());
        assert_eq!(unpack_same(&field(&f, "same")).unwrap().len(), sh.same.len());
        assert_eq!(field(&f, "id"), format!("{:016x}", mesh_id(&d)).into_bytes());
        // no mesh, and one that is not `n` triangles: as they are
        assert!(packed_frame(&parts_frame("2|k", 3, "r")).is_none() && packed_frame(b"part").is_none() && packed_frame(&[]).is_none());
        assert!(packed_frame(&solid_frame("2|k", &Solid { n: 3, ..so })).is_none());
    }
    #[test] fn plot_delta_exact() {
        let all: Vec<Chunk> = (0..6).map(|i| ch(i, &[i as u8; 3], "i")).collect();
        let sets: Vec<Vec<usize>> = vec![vec![], vec![0, 1, 2], vec![2, 1, 0], vec![0, 0, 3], vec![5], vec![4, 3, 2, 1, 0, 5]];
        for old in &sets { for new in &sets {
            let (o, n): (Vec<Chunk>, Vec<Chunk>) = (old.iter().map(|i| all[*i].clone()).collect(), new.iter().map(|i| all[*i].clone()).collect());
            assert_eq!(apply(&delta(&n, &o), &n, &o), n);
        } }
    }
    #[test] fn empty_cache_keeps_held_indices_and_sends_fresh_hashes() {
        let cs = vec![ch(1, b"same", ""), ch(2, b"new", "")];
        let held = vec![ch(0, b"old", ""), cs[0].clone()];
        let rs = delta_kept(&cs, &held, &Default::default());
        assert_eq!(rs, [Ref::Keep(1), Ref::Fresh(1)]);
        let p = Plot { cs, b: Rect::default(), thick: 0, solid: None, edge: Rect::default(), note: String::new(), warn: false };
        let frame = frame_kept("k", "k", "k", &p, &rs, true);
        let hash = format!("{:016x}", chunk_id(&p.cs[1]));
        assert!(frame.windows(16).any(|w| w == hash.as_bytes()));
    }
    #[test] fn kept_chunks_avoids_resending_unchanged_board_geometry() {
        let cs: Vec<Chunk> = (0..12).map(|i| ch(i, &vec![i as u8; 1500], "")).collect();
        let p = Plot { cs: cs.clone(), b: Rect { x0: 0, y0: 0, x1: 100, y1: 100 }, thick: 1600, solid: None, edge: Rect::default(), note: String::new(), warn: false };
        let cold = frame_kept("0|/p|b.kicad_pcb", "0|/p|b.kicad_pcb", "", &p, &delta(&cs, &[]), true);
        let kept: std::collections::HashSet<u64> = cs.iter().map(chunk_id).collect();
        let rs = delta_kept(&cs, &[], &kept);
        assert!(rs.iter().all(|r| matches!(r, Ref::KeepHash(_))), "all chunks resolved from cache");
        let warm = frame_kept("0|/p|b.kicad_pcb", "0|/p|b.kicad_pcb", "", &p, &rs, true);
        assert!(cold.len() > 18_000, "cold={}", cold.len());
        assert!(warm.len() < 350, "re-opening unchanged board should be header+hashes only, got {}B", warm.len());
    }
    #[test]
    fn authored_strokes_have_an_optional_marker_and_plain_rgb() {
        let mut stroke = ch(3, &[], "");
        stroke.color = AUTHORED | 0x143956;
        let mut automatic = stroke.clone();
        automatic.color = stroke.rgb();
        assert_ne!(chunk_id(&stroke), chunk_id(&automatic));
        assert_eq!(delta(&[stroke.clone()], &[automatic]), [Ref::Fresh(0)]);
        let plot = Plot { cs: vec![stroke], b: Rect::default(), thick: 0, solid: None, edge: Rect::default(), note: String::new(), warn: false };
        for kept in [false, true] {
            let msg = frame_kept("1|", "1|", "", &plot, &[Ref::Fresh(0)], kept);
            assert!(msg.windows(5).any(|w| w == b"\x63own\x01"));
            assert!(msg.windows(7).any(|w| w == b"\x61c\x1a\x00\x14\x39\x56"));
        }
    }
    #[test] fn indexed_delta_matches_first_equal_and_handles_key_collisions() {
        let mut held: Vec<Chunk> = (0..40).map(|i| ch(i, &[i as u8; 4], "a")).collect();
        // Duplicate at index 5 & 25 (must return first index 5), and key-collision (same metadata & lengths, different d/info) at 10 & 30.
        held[25] = held[5].clone();
        held[30] = ch(10, &[99, 99, 99, 99], "a");
        let mut ns = vec![
            held[5].clone(),
            held[30].clone(),
            ch(10, &[10, 10, 10, 10], "b"), // same metadata & lengths, different info -> Fresh
            ch(99, &[1, 2, 3, 4], "z"),
        ];
        let rs = delta(&ns, &held);
        assert_eq!(rs, vec![Ref::Keep(5), Ref::Keep(30), Ref::Fresh(2), Ref::Fresh(3)]);
        assert_eq!(apply(&rs, &ns, &held), ns);

        let kept: std::collections::HashSet<u64> = [chunk_id(&ns[3])].into_iter().collect();
        let rk = delta_kept(&ns, &held, &kept);
        assert_eq!(rk[0], Ref::Keep(5));
        assert_eq!(rk[1], Ref::Keep(30));
        assert_eq!(rk[2], Ref::Fresh(2));
        assert_eq!(rk[3], Ref::KeepHash(chunk_id(&ns[3])));

        // Verify hex16 matches {:016x} formatting inside CBOR frames.
        let p = Plot { cs: std::mem::take(&mut ns), b: Rect::default(), thick: 1600, solid: None, edge: Rect::default(), note: String::new(), warn: false };
        let f = frame_kept("k", "f", "b", &p, &rk, true);
        let expected_hex = format!("{:016x}", chunk_id(&p.cs[3]));
        assert!(f.windows(16).any(|w| w == expected_hex.as_bytes()));
    }
}
