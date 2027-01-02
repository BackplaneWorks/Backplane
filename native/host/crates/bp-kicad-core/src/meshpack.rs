//! A model's triangles with every corner written once: `pack` makes it of a mesh (`Solid::d`), `unpack` makes a mesh of it with the same
//! triangles, colours and faces to the last bit, those of one face in another order. The desktop reads this file too
//! (native/gpui/src/viewers/solid.rs); web/src/viewers/mesh-pack.ts is the same sum in TypeScript, held to the same bytes.
//!
//! A mesh's triangle repeats all three corners, though a corner is shared by about six triangles. Here a triangle names an edge it shares
//! with one just before it and its third corner, one byte for most; a new corner is written as its distance from where the two triangles
//! would make a parallelogram, which is little on the flats and cylinders CAD parts are made of.
//!
//! Layout: the byte 1 (the form's version), four varints (the bytes of the colours, refs, x and y streams), then the streams:
//! * colours: varint pairs, the colour XOR the one before, then for how many triangles in a row;
//! * codes, a byte a triangle: the high nibble is which of the last `EDGES` edges it shares, newest 0, and the low one its third corner: 0 a new
//!   one, 1 to 14 one of the last corners used, newest 1, 15 one named in `refs`. High nibble 15: no shared edge, all three corners in `refs`;
//! * refs: varints, 0 a new corner, else one more than the zigzag of its number (counted as they were new) less the last one named here;
//! * x, y and z of the new corners in order: varint zigzags (z is what is left).

const EDGES: usize = 15;
const CORNERS: usize = 14;
type P = [i32; 3];
const NONE: u32 = u32::MAX;

fn vread(b: &[u8], at: &mut usize) -> Option<u32> {
    let first = *b.get(*at)?; *at += 1;
    if first < 128 { return Some(first as u32) }
    let (mut v, mut s) = ((first & 127) as u32, 7);
    loop { let x = *b.get(*at)?; *at += 1; if s < 32 { v |= ((x & 127) as u32) << s } if x & 128 == 0 { return Some(v) } s += 7; if s > 35 { return None } }
}
fn vput(o: &mut Vec<u8>, mut z: u32) { while z >= 128 { o.push((z & 127) as u8 | 128); z >>= 7 } o.push(z as u8) }
fn zig(v: i32) -> u32 { ((v << 1) ^ (v >> 31)) as u32 }
fn unzig(z: u32) -> i32 { ((z >> 1) as i32) ^ -((z & 1) as i32) }

/// What both sides remember of the triangles before: the last edges, each as the next triangle would walk it with the corner across
/// it, and the last corners.
struct Seen { edges: [[u32; 3]; 16], e: usize, corners: [u32; 16], c: usize }
impl Seen {
    fn new() -> Self { Seen { edges: [[NONE; 3]; 16], e: 0, corners: [NONE; 16], c: 0 } }
    fn edge(&self, k: usize) -> [u32; 3] { self.edges[self.e.wrapping_sub(1 + k) & 15] }
    fn corner(&self, k: usize) -> u32 { self.corners[self.c.wrapping_sub(1 + k) & 15] }
    fn used(&mut self, v: u32) { self.corners[self.c & 15] = v; self.c = self.c.wrapping_add(1) }
    fn push(&mut self, e: [u32; 3]) { self.edges[self.e & 15] = e; self.e = self.e.wrapping_add(1) }
    /// The triangle `a b c` came by its edge `a b` (its other two are new here), or by none (all three are).
    fn walked(&mut self, [a, b, c]: [u32; 3], by_edge: bool) { if !by_edge { self.push([b, a, c]) } self.push([c, b, a]); self.push([a, c, b]) }
}
/// Where a new corner is looked for: across the edge from the corner on its other side.
fn guess(ps: &[P], [a, b, o]: [u32; 3]) -> P {
    let (a, b, o) = (ps[a as usize], ps[b as usize], ps[o as usize]);
    std::array::from_fn(|k| a[k].wrapping_add(b[k]).wrapping_sub(o[k]))
}

/// Corners by their place: an open table of indices.
struct Table { slots: Vec<u32>, mask: usize }
impl Table {
    fn new(n: usize) -> Self { let cap = (n * 2).next_power_of_two().max(16); Table { slots: vec![NONE; cap], mask: cap - 1 } }
    fn slot(&self, ps: &[P], p: P) -> usize {
        let h = (p[0] as u32 as u64).wrapping_mul(0x9e3779b97f4a7c15) ^ (p[1] as u32 as u64).wrapping_mul(0xc2b2ae3d27d4eb4f) ^ (p[2] as u32 as u64).wrapping_mul(0x165667b19e3779f9);
        let mut i = (h ^ (h >> 32)) as usize & self.mask;
        while self.slots[i] != NONE && ps[self.slots[i] as usize] != p { i = (i + 1) & self.mask }
        i
    }
    fn grow(&mut self, ps: &[P]) {
        *self = Table::new(self.slots.len());
        for (i, p) in ps.iter().enumerate() { let s = self.slot(ps, *p); self.slots[s] = i as u32 }
    }
}

/// The mesh's triangles, each colour and its corners' numbers, and the corners, numbered as they first come. None when the bytes are not `n` triangles.
fn weld(n: usize, d: &[u8]) -> Option<(Vec<u32>, Vec<[u32; 3]>, Vec<P>)> {
    if d.len() < n.checked_mul(10)? { return None }
    let (mut cols, mut tris, mut ps) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::<P>::with_capacity(n / 2 + 3));
    let mut table = Table::new(n / 2 + 3);
    let (mut at, mut p, mut c) = (0, [0i32; 3], 0u32);
    for _ in 0..n {
        c ^= vread(d, &mut at)?; cols.push(c);
        let mut t = [0; 3];
        for v in &mut t {
            for k in &mut p { *k = k.wrapping_add(unzig(vread(d, &mut at)?)) }
            if (ps.len() + 1) * 2 > table.slots.len() { table.grow(&ps) }
            let s = table.slot(&ps, p);
            if table.slots[s] == NONE { table.slots[s] = ps.len() as u32; ps.push(p) }
            *v = table.slots[s];
        }
        tris.push(t);
    }
    (at == d.len()).then_some((cols, tris, ps))
}
/// The triangles of one group by the edges they are walked by: an open table of (corner, corner, triangle).
#[derive(Default)]
struct Edges { slots: Vec<(u32, u32, u32)>, mask: usize }
impl Edges {
    fn fill(&mut self, tris: &[[u32; 3]]) {
        let cap = (tris.len() * 6).next_power_of_two().max(16);
        self.slots.clear(); self.slots.resize(cap, (NONE, NONE, NONE)); self.mask = cap - 1;
        for (i, t) in tris.iter().enumerate() { for r in 0..3 {
            let (a, b) = (t[r], t[(r + 1) % 3]); let mut h = self.hash(a, b);
            while self.slots[h].2 != NONE && (self.slots[h].0, self.slots[h].1) != (a, b) { h = (h + 1) & self.mask }
            if self.slots[h].2 == NONE { self.slots[h] = (a, b, i as u32) } // an edge walked twice: the other triangle is found by its other edges, or at the end
        } }
    }
    fn hash(&self, a: u32, b: u32) -> usize { let h = (a as u64 | (b as u64) << 32).wrapping_mul(0x9e3779b97f4a7c15); (h >> 32) as usize & self.mask }
    fn get(&self, a: u32, b: u32) -> u32 {
        let mut h = self.hash(a, b);
        loop { let s = self.slots[h]; if s.2 == NONE || (s.0, s.1) == (a, b) { return s.2 } h = (h + 1) & self.mask }
    }
}

/// `n` triangles as `Solid::d`, with their faces' runs (`Solid::faces`; empty for none), in this form; None when the bytes are not
/// exactly those. The triangles of one face and colour come in another order and from another corner, neighbours together: nothing that draws a
/// model reads those, and the runs still hold.
pub fn pack(n: u32, d: &[u8], faces: &[u8]) -> Option<Vec<u8>> {
    let n = n as usize;
    let (cols, tris, ps) = weld(n, d)?;
    let (mut colours, mut codes, mut refs) = (vec![], Vec::with_capacity(n), vec![]);
    let mut axes: [Vec<u8>; 3] = Default::default();
    let mut id = vec![NONE; ps.len()]; // a corner's number in the order they are written; `seen` holds the numbers of `ps`
    let (mut count, mut last, mut prev) = (0u32, 0u32, [0; 3]);
    let (mut seen, mut edges, mut done) = (Seen::new(), Edges::default(), vec![]);
    let mut fresh = |v: u32, from: P, id: &mut [u32], prev: &mut P| { let p = ps[v as usize]; for k in 0..3 { vput(&mut axes[k], zig(p[k].wrapping_sub(from[k]))) } id[v as usize] = count; count += 1; *prev = p; };
    let (mut from, mut fa, mut face_end, mut run_from, mut run_col) = (0, 0, if faces.is_empty() { n } else { 0 }, 0, 0);
    while from < n {
        while face_end <= from { face_end = face_end.checked_add(vread(faces, &mut fa)? as usize).filter(|e| *e <= n)? }
        // A direct GLB may be a single colour with no face breaks. Keep the
        // adjacency table in cache, carrying vertex indices across windows.
        let end = face_end.min(from + 4096);
        let upto = (from + 1..end).find(|i| cols[*i] != cols[from]).unwrap_or(end);
        if upto == n || cols[upto] != cols[from] { vput(&mut colours, cols[from] ^ run_col); vput(&mut colours, (upto - run_from) as u32); (run_from, run_col) = (upto, cols[from]) }
        let group = &tris[from..upto]; from = upto;
        edges.fill(group); done.clear(); done.resize(group.len(), false);
        let mut first = 0;
        // The adjacency table is constant until the next group. Probe it
        // once per new edge, even when the walk inspects that edge repeatedly.
        let mut nearby = [NONE; 16];
        let mut scanned = seen.e.saturating_sub(EDGES);
        for _ in 0..group.len() {
            while scanned < seen.e {
                let slot = scanned & 15;
                let [a, b, _] = seen.edges[slot];
                nearby[slot] = edges.get(a, b);
                scanned += 1;
            }
            // a neighbour over a late edge; before all others one whose third corner is a late one too
            let mut pick = None;
            for e in 0..EDGES {
                let [a, b, _] = seen.edge(e);
                if a == NONE { break }
                let t = nearby[seen.e.wrapping_sub(1 + e) & 15];
                if t == NONE || done[t as usize] { continue }
                let g = group[t as usize];
                let c = if g[0] == a && g[1] == b { g[2] } else if g[1] == a && g[2] == b { g[0] } else { g[1] };
                let late = (0..CORNERS).find(|k| seen.corner(*k) == c);
                if pick.is_none() || late.is_some() { pick = Some((e, t, c, late)) }
                if late.is_some() { break }
            }
            let mut name = |i: u32, refs: &mut Vec<u8>| { vput(refs, zig(i.wrapping_sub(last) as i32) + 1); last = i };
            if let Some((e, t, c, late)) = pick {
                done[t as usize] = true;
                let edge = seen.edge(e);
                let code = match late { Some(k) => k as u8 + 1, None if id[c as usize] == NONE => { fresh(c, guess(&ps, edge), &mut id, &mut prev); 0 } None => { name(id[c as usize], &mut refs); 15 } };
                if late.is_none() { seen.used(c) }
                codes.push((e as u8) << 4 | code);
                seen.walked([edge[0], edge[1], c], true);
            } else {
                while done[first] { first += 1 }
                done[first] = true; codes.push(0xf0);
                let mut before = prev;
                for v in group[first] {
                    if id[v as usize] == NONE { refs.push(0); fresh(v, before, &mut id, &mut prev) } else { name(id[v as usize], &mut refs) }
                    before = ps[v as usize]; seen.used(v);
                }
                seen.walked(group[first], false);
            }
        }
    }
    if fa != faces.len() || face_end != n { return None }
    let [x, y, z] = axes;
    let mut o = Vec::with_capacity(32 + colours.len() + codes.len() + refs.len() + x.len() + y.len() + z.len());
    o.push(1);
    for s in [&colours, &refs, &x, &y] { vput(&mut o, s.len() as u32) }
    for s in [&colours, &codes, &refs, &x, &y, &z] { o.extend_from_slice(s) }
    Some(o)
}

/// The `n` triangles `pack` was given: each colour and its corners' numbers, and the corners; None when the bytes are not exactly a mesh of `n`.
pub fn read(n: u32, b: &[u8]) -> Option<(Vec<u32>, Vec<[u32; 3]>, Vec<P>)> {
    let n = n as usize;
    if *b.first()? != 1 { return None }
    let mut at = 1;
    let mut len = || vread(b, &mut at).map(|v| v as usize);
    let (cl, rl, xl, yl) = (len()?, len()?, len()?, len()?);
    let mut take = |k: usize| { let s = b.get(at..at.checked_add(k)?)?; at += k; Some(s) };
    let (colours, codes, refs, x, y) = (take(cl)?, take(n)?, take(rl)?, take(xl)?, take(yl)?);
    let z = b.get(at..)?;
    let (mut cols, mut tris, mut ps): (Vec<u32>, Vec<[u32; 3]>, Vec<P>) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(x.len().min(n * 3)));
    let (mut ca, mut c) = (0, 0u32);
    while ca < colours.len() {
        c ^= vread(colours, &mut ca)?; let run = vread(colours, &mut ca)? as usize;
        if run == 0 || run > n - cols.len() { return None }
        cols.resize(cols.len() + run, c);
    }
    if cols.len() != n { return None }
    let (mut seen, mut last, mut ra, mut xa, mut ya, mut za) = (Seen::new(), 0u32, 0, 0, 0, 0);
    let mut fresh = |from: P, ps: &mut Vec<P>| {
        let v = [from[0].wrapping_add(unzig(vread(x, &mut xa)?)), from[1].wrapping_add(unzig(vread(y, &mut ya)?)), from[2].wrapping_add(unzig(vread(z, &mut za)?))];
        ps.push(v); Some(ps.len() as u32 - 1)
    };
    let mut named = |ps: &Vec<P>| { let r = vread(refs, &mut ra)?; if r == 0 { return Some(NONE) } last = last.wrapping_add(unzig(r - 1) as u32); ((last as usize) < ps.len()).then_some(last) };
    for i in 0..n {
        let (e, low) = ((codes[i] >> 4) as usize, (codes[i] & 15) as usize);
        if e < EDGES {
            let edge = seen.edge(e);
            if edge[0] == NONE { return None }
            let c = match low {
                0 => fresh(guess(&ps, edge), &mut ps)?,
                15 => named(&ps)?,
                k => seen.corner(k - 1),
            };
            if c == NONE { return None }
            if low == 0 || low == 15 { seen.used(c) }
            seen.walked([edge[0], edge[1], c], true); tris.push([edge[0], edge[1], c]);
        } else {
            if low != 0 { return None }
            let (mut t, mut before) = ([0; 3], ps.last().copied().unwrap_or([0; 3]));
            for v in &mut t {
                *v = named(&ps)?;
                if *v == NONE { *v = fresh(before, &mut ps)? }
                before = ps[*v as usize]; seen.used(*v);
            }
            seen.walked(t, false); tris.push(t);
        }
    }
    (ra == refs.len() && xa == x.len() && ya == y.len() && za == z.len()).then_some((cols, tris, ps))
}
/// The mesh of a packed one (`Solid::d`'s form); None when the bytes are not exactly one of `n` triangles.
pub fn unpack(n: u32, b: &[u8]) -> Option<Vec<u8>> {
    let (cols, tris, ps) = read(n, b)?;
    let (mut o, mut c, mut p) = (Vec::with_capacity(tris.len() * 14), 0, [0i32; 3]);
    for (col, t) in cols.iter().zip(&tris) {
        vput(&mut o, col ^ c); c = *col;
        for v in t { let q = ps[*v as usize]; for k in 0..3 { vput(&mut o, zig(q[k].wrapping_sub(p[k]))) } p = q }
    }
    Some(o)
}
/// The equal parts of a model (`Short::same`) with each one's mesh packed (`to`: true) or as it was (false): the counts, places and faces stay.
fn same_as(same: &[u8], to: bool) -> Option<Vec<u8>> {
    let (mut o, mut at) = (Vec::with_capacity(same.len()), 0);
    while at < same.len() {
        let mut word = || { let w = same.get(at..at + 4)?; at += 4; Some(u32::from_le_bytes(w.try_into().ok()?)) };
        let (n, k, ml, fl) = (word()?, word()?, word()?, word()?);
        let mut take = |len: usize| { let s = same.get(at..at.checked_add(len)?)?; at += len; Some(s) };
        let (places, mesh, runs) = (take((k as usize).checked_mul(48)?)?, take(ml as usize)?, take(fl as usize)?);
        let mesh = if to { pack(n, mesh, runs)? } else { unpack(n, mesh)? };
        for w in [n, k, mesh.len() as u32, fl] { o.extend_from_slice(&w.to_le_bytes()) }
        for s in [places, &mesh, runs] { o.extend_from_slice(s) }
    }
    Some(o)
}
pub fn pack_same(same: &[u8]) -> Option<Vec<u8>> { same_as(same, true) }
pub fn unpack_same(same: &[u8]) -> Option<Vec<u8>> { same_as(same, false) }

#[cfg(test)]
mod tests {
    use super::*;
    type T = (u32, [[i32; 3]; 3]);
    fn mesh(ts: &[T]) -> Vec<u8> {
        let (mut d, mut c, mut p) = (vec![], 0, [0i32; 3]);
        for (col, t) in ts { vput(&mut d, col ^ c); c = *col; for v in t { for k in 0..3 { vput(&mut d, zig(v[k].wrapping_sub(p[k]))) } p = *v } }
        d
    }
    /// Every triangle with its colour and face, from its least corner on, in an order of their own: what `pack` keeps of a mesh.
    fn told(n: u32, d: &[u8], faces: &[u8]) -> Vec<(u32, u32, [P; 3])> {
        let (cols, tris, ps) = weld(n as usize, d).unwrap();
        let (mut of, mut at, mut face) = (vec![], 0, 0);
        while at < faces.len() { let k = vread(faces, &mut at).unwrap(); of.extend((0..k).map(|_| face)); face += 1 }
        let mut o: Vec<_> = tris.iter().enumerate().map(|(i, t)| {
            let t = t.map(|v| ps[v as usize]); let r = (0..3).min_by_key(|r| [t[*r], t[(r + 1) % 3], t[(r + 2) % 3]]).unwrap();
            (of.get(i).copied().unwrap_or(0), cols[i], [t[r], t[(r + 1) % 3], t[(r + 2) % 3]])
        }).collect();
        o.sort(); o
    }
    fn holds(ts: &[T], faces: &[u8]) -> usize {
        let d = mesh(ts); let n = ts.len() as u32;
        let p = pack(n, &d, faces).unwrap(); let u = unpack(n, &p).unwrap();
        assert_eq!(told(n, &u, faces), told(n, &d, faces));
        p.len()
    }
    /// A tube of `k` sides and `rings` rings, its triangles in no order.
    fn tube(k: i32, rings: i32, col: u32) -> Vec<T> {
        let at = |i: i32, j: i32| { let a = (i % k) as f64 / k as f64 * std::f64::consts::TAU; [(a.cos() * 5000.0).round() as i32, (a.sin() * 5000.0).round() as i32, j * 700 - 900] };
        let mut o: Vec<T> = (0..rings).flat_map(|j| (0..k).flat_map(move |i| [(col, [at(i, j), at(i + 1, j), at(i + 1, j + 1)]), (col, [at(i, j), at(i + 1, j + 1), at(i, j + 1)])])).collect();
        let n = o.len(); for i in 0..n { o.swap(i, i * 7919 % n) }
        o
    }
    #[test] fn a_mesh_comes_back_with_the_same_triangles_colours_and_faces_in_a_third_of_the_bytes() {
        let (a, b) = (tube(64, 40, 0xff0000), tube(17, 9, 0x00ff00));
        let faces = |ns: &[usize]| { let mut o = vec![]; for n in ns { vput(&mut o, *n as u32) } o };
        let all = [a.clone(), b.clone(), a[..50].to_vec()].concat();
        let len = holds(&all, &faces(&[a.len(), b.len() - 5, 5, 50]));
        assert!(len * 3 < mesh(&all).len(), "{len} of {}", mesh(&all).len());
        holds(&tube(128, 40, 3), &[]); // spans several adjacency windows
        holds(&all, &[]); holds(&[], &[]); holds(&a[..1], &faces(&[1]));
    }
    #[test] fn a_mesh_with_folded_doubled_and_far_triangles_is_kept_too() {
        let (z, x, y) = ([0; 3], [i32::MAX, i32::MIN, 5], [-7, 0, i32::MAX]);
        let t = [(1, [z, x, y]), (1, [z, x, y]), (1, [x, z, y]), (1, [z, z, z]), (1, [z, z, x]), (0xffffffff, [y, y, x]), (0, [x, x, x]), (0, [z, x, y])];
        holds(&t, &[]); holds(&t, &[3, 4, 1]);
        let mut s = 9u64; let mut next = |m: i32| { s ^= s << 13; s ^= s >> 7; s ^= s << 17; (s >> 20) as i32 & m };
        for _ in 0..200 { let n = next(63) + 1; let t: Vec<T> = (0..n).map(|_| (next(1) as u32, std::array::from_fn(|_| std::array::from_fn(|_| next(3))))).collect(); holds(&t, &[]); }
    }
    #[test] fn bytes_that_are_no_mesh_are_refused() {
        let t = tube(9, 4, 3); let (n, d) = (t.len() as u32, mesh(&t));
        assert!(pack(n - 1, &d, &[]).is_none() && pack(n + 1, &d, &[]).is_none() && pack(n, &d[..d.len() - 1], &[]).is_none());
        assert!(pack(n, &d, &[1]).is_none() && pack(n, &d, &[n as u8, 1]).is_none() && pack(n, &d, &[n as u8 + 1]).is_none() && pack(u32::MAX, &d, &[]).is_none());
        let p = pack(n, &d, &[]).unwrap();
        for cut in 0..p.len() { assert!(unpack(n, &p[..cut]).is_none(), "{cut}") }
        assert!(unpack(n + 1, &p).is_none() && unpack(n - 1, &p).is_none() && unpack(u32::MAX, &p).is_none());
        for i in 0..p.len() { for v in [0, 1, 127, 128, 255] { let mut q = p.clone(); q[i] = v; let _ = unpack(n, &q); } } // whatever it says, no panic
    }
    /// The bytes the TypeScript reader is held to (web/test/mesh-pack.test.ts: the same numbers).
    #[test] fn the_form_is_these_bytes() {
        let q = |x: i32, y: i32| [x, y, 2]; // a flat of four squares, two colours
        let t: Vec<T> = [(0, 0, 7), (100, 0, 7), (0, 100, 7), (100, 100, 9)].iter().flat_map(|&(x, y, c)| [(c, [q(x, y), q(x + 100, y), q(x + 100, y + 100)]), (c, [q(x, y), q(x + 100, y + 100), q(x, y + 100)])]).collect();
        let p = pack(8, &mesh(&t), &[6, 2]).unwrap();
        assert_eq!(p, PACKED, "{p:?}");
        assert_eq!(unpack(8, &p).unwrap(), PLAIN, "{:?}", unpack(8, &p).unwrap());
    }
    const PACKED: &[u8] = &[1, 4, 3, 10, 10, 7, 6, 14, 2, 240, 0, 16, 0, 112, 16, 32, 5, 0, 0, 0, 0, 200, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 200, 1, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0];
    const PLAIN: &[u8] = &[7, 0, 0, 4, 200, 1, 0, 0, 0, 200, 1, 0, 0, 199, 1, 199, 1, 0, 200, 1, 200, 1, 0, 199, 1, 0, 0, 0, 0, 0, 0, 200, 1, 0, 0, 0, 200, 1, 0, 0, 199, 1, 199, 1, 0, 200, 1, 200, 1, 0, 199, 1, 0, 0, 0, 200, 1, 199, 1, 0, 0, 199, 1, 0, 200, 1, 200, 1, 0, 0, 0, 0, 0, 199, 1, 199, 1, 0, 200, 1, 0, 0, 14, 199, 1, 200, 1, 0, 200, 1, 0, 0, 0, 200, 1, 0, 0, 199, 1, 199, 1, 0, 200, 1, 200, 1, 0, 199, 1, 0, 0];
    #[test] fn equal_parts_are_packed_each_and_come_back() {
        let t = tube(12, 3, 5); let d = mesh(&t); let runs = [t.len() as u8 - 1, 1];
        let one = |k: u32| { let mut o = vec![]; for w in [t.len() as u32, k, d.len() as u32, 2] { o.extend_from_slice(&w.to_le_bytes()) } o.extend((0..k * 48).map(|i| i as u8)); o.extend_from_slice(&d); o.extend_from_slice(&runs); o };
        let same = [one(3), one(1)].concat(); let p = pack_same(&same).unwrap(); let u = unpack_same(&p).unwrap();
        assert!(p.len() < same.len() && u.len() == pack_same(&u).and_then(|p| unpack_same(&p)).unwrap().len());
        assert_eq!((&u[..8], &u[12..160]), (&same[..8], &same[12..160]), "counts and places stay (the mesh's length may not)");
        for cut in 1..p.len() { let _ = unpack_same(&p[..cut]); }
        assert!(pack_same(&same[..same.len() - 1]).is_none() && unpack_same(&p[..p.len() - 1]).is_none());
    }
}
