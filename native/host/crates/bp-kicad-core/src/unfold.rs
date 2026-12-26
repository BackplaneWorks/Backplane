//! A 3D model whose equal parts are written once, and the whole model it stands for. The hub makes the model it sends to everyone else
//! with the same sum, so both forms are the same model to the byte. The desktop reads this file too (native/gpui/src/viewers/solid.rs).

/// A model's equal parts written once: `unfold` makes `Solid::d` and `Solid::faces` of it, byte for byte. `n` triangles that stand
/// alone (`d`, `faces` as Solid's), then the equal ones (`same`, below), for a client that asks for them (`viewer.watch {places}`).
/// `same` is, one after another: four little-endian u32 (n, places, bytes of mesh, bytes of faces), 12 little-endian f32 a place (a
/// row-major 3 x 4 from the mesh's integers to the model's), the mesh and its faces as Solid's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Short { pub n: u32, pub d: Vec<u8>, pub faces: Vec<u8>, pub same: Vec<u8> }
fn vread(b: &[u8], at: &mut usize) -> Option<u32> {
    let (mut v, mut s) = (0u32, 0);
    loop { let x = *b.get(*at)?; *at += 1; if s < 32 { v |= ((x & 127) as u32) << s } if x & 128 == 0 { return Some(v) } s += 7; if s > 35 { return None } }
}
fn vput(o: &mut Vec<u8>, mut z: u32) { while z >= 128 { o.push((z & 127) as u8 | 128); z >>= 7 } o.push(z as u8) }
/// Every one of a mesh's `n` triangles (Solid::d) as integers: colour, then nine coordinates; None when the bytes are not exactly those.
fn each(n: u32, b: &[u8], mut f: impl FnMut(u32, [i32; 9])) -> Option<()> {
    if b.len() < (n as usize).checked_mul(10)? { return None }
    let (mut at, mut c, mut p) = (0, 0u32, [0i32; 3]);
    for _ in 0..n {
        c ^= vread(b, &mut at)?; let mut t = [0i32; 9];
        for k in 0..9 { let z = vread(b, &mut at)?; p[k % 3] = p[k % 3].wrapping_add(((z >> 1) as i32) ^ -((z & 1) as i32)); t[k] = p[k % 3]; }
        f(c, t);
    }
    (at == b.len()).then_some(())
}
/// ... all of them.
fn mesh_ints(n: u32, b: &[u8]) -> Option<Vec<(u32, [i32; 9])>> {
    let mut o = Vec::with_capacity((n as usize).min(b.len() / 10));
    each(n, b, |c, t| o.push((c, t))).map(|()| o)
}
/// The box of a mesh's triangles, as Solid's `b`. Read one by one: of a big model all of them at once are more than its bytes.
pub fn mesh_box(n: u32, d: &[u8]) -> Option<[u32; 6]> {
    let (mut lo, mut hi) = ([i32::MAX; 3], [i32::MIN; 3]);
    each(n, d, |_, t| for (k, v) in t.into_iter().enumerate() { lo[k % 3] = lo[k % 3].min(v); hi[k % 3] = hi[k % 3].max(v) })?;
    Some([lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]].map(|v| v as u32))
}
/// The whole model of a `Short`: its triangles' count, mesh and faces, as Solid's. Every client does this sum the same way: a place's
/// coordinate is the double-precision a*x + b*y + c*z + d, left to right, and the integer is the floor of it plus a half.
pub fn unfold(s: &Short, most: usize) -> Option<(u32, Vec<u8>, Vec<u8>)> {
    let (mut n, mut d, mut faces, mut said) = (s.n, s.d.clone(), s.faces.clone(), s.n == 0 || !s.faces.is_empty());
    let (mut c, mut p) = (0, [0; 3]); // the last of the triangles before them
    each(s.n, &s.d, |k, t| { c = k; p = [t[6], t[7], t[8]] })?;
    let mut at = 0;
    while at < s.same.len() {
        let mut word = || { let w = s.same.get(at..at + 4)?; at += 4; Some(u32::from_le_bytes(w.try_into().ok()?) as usize) };
        let (tn, k, ml, fl) = (word()?, word()?, word()?, word()?);
        if tn == 0 || k == 0 { return None }
        n = u32::try_from(tn.checked_mul(k)?.checked_add(n as usize)?).ok().filter(|n| *n as usize <= most)?;
        let places = s.same.get(at..at.checked_add(k.checked_mul(48)?)?)?; at += k * 48;
        let mesh = mesh_ints(tn as u32, s.same.get(at..at.checked_add(ml)?)?)?; at += ml;
        let runs = s.same.get(at..at.checked_add(fl)?)?; at += fl; said &= fl > 0;
        d.reserve(ml * k);
        for m in places.chunks_exact(48) {
            let a: [f64; 12] = std::array::from_fn(|i| f32::from_le_bytes([m[4 * i], m[4 * i + 1], m[4 * i + 2], m[4 * i + 3]]) as f64);
            if a.iter().any(|x| !x.is_finite()) { return None }
            for (col, t) in &mesh {
                vput(&mut d, col ^ c); c = *col;
                for v in t.chunks_exact(3) {
                    let (x, y, z) = (v[0] as f64, v[1] as f64, v[2] as f64);
                    for r in 0..3 {
                        let w = (a[4 * r] * x + a[4 * r + 1] * y + a[4 * r + 2] * z + a[4 * r + 3] + 0.5).floor() as i32;
                        let step = w.wrapping_sub(p[r]); p[r] = w; vput(&mut d, ((step << 1) ^ (step >> 31)) as u32);
                    }
                }
            }
            faces.extend_from_slice(runs);
        }
    }
    if !said { faces.clear() }
    Some((n, d, faces))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn mesh(ts: &[(u32, [i32; 9])]) -> Vec<u8> {
        let (mut d, mut c, mut p) = (vec![], 0, [0i32; 3]);
        for (col, t) in ts { vput(&mut d, col ^ c); c = *col; for (k, v) in t.iter().enumerate() { let s = v.wrapping_sub(p[k % 3]); p[k % 3] = *v; vput(&mut d, ((s << 1) ^ (s >> 31)) as u32) } }
        d
    }
    fn same(ts: &[(u32, [i32; 9])], runs: &[u8], at: &[[f32; 12]]) -> Vec<u8> {
        let d = mesh(ts); let mut o = vec![];
        for w in [ts.len(), at.len(), d.len(), runs.len()] { o.extend_from_slice(&(w as u32).to_le_bytes()) }
        for x in at.iter().flatten() { o.extend_from_slice(&x.to_le_bytes()) }
        o.extend(d); o.extend_from_slice(runs); o
    }
    const T: [(u32, [i32; 9]); 2] = [(0xff0000, [0, 0, 0, 100, 0, 0, 0, 100, 0]), (0x00ff00, [0, 0, 0, 0, 100, 0, 0, 0, 100])];
    /// The bytes every client's own `unfold` is held to (web/src, native/gpui: the same case with the same numbers).
    #[test] fn equal_parts_unfold_to_the_model_written_one_by_one() {
        let lone = [(7, [5, 5, 5, 6, 5, 5, 5, 6, 5])];
        let places = [[0.1, 0., 0., 1000., 0., 0.1, 0., -2000., 0., 0., 0.1, 30.], /* a quarter turn */ [0., -0.1, 0., 5.4, 0.1, 0., 0., 0.5, 0., 0., 0.1, -0.5], /* mirrored */ [-0.1, 0., 0., 0., 0., 0.1, 0., 0., 0., 0., 0.1, 0.]];
        let s = Short { n: 1, d: mesh(&lone), faces: vec![1], same: same(&T, &[1, 1], &places) };
        let (n, d, faces) = unfold(&s, 100).unwrap();
        let mut want = lone.to_vec();
        want.extend([(0xff0000, [1000, -2000, 30, 1010, -2000, 30, 1000, -1990, 30]), (0x00ff00, [1000, -2000, 30, 1000, -1990, 30, 1000, -2000, 40])]);
        want.extend([(0xff0000, [5, 1, 0, 5, 11, 0, -5, 1, 0]), (0x00ff00, [5, 1, 0, -5, 1, 0, 5, 1, 10])]);
        want.extend([(0xff0000, [0, 0, 0, -10, 0, 0, 0, 10, 0]), (0x00ff00, [0, 0, 0, 0, 10, 0, 0, 0, 10])]);
        assert_eq!((n, &d, faces), (7, &mesh(&want), vec![1; 7]));
        assert_eq!(mesh_box(n, &d), Some([-10i32, -2000, 0, 1010, 11, 40].map(|v| v as u32)));
        // no triangle alone, two different solids
        let two = Short { n: 0, d: vec![], faces: vec![], same: [same(&T, &[2], &places[..2]), same(&T[..1], &[1], &places[..2])].concat() };
        assert_eq!(unfold(&two, 100).map(|m| (m.0, m.2)), Some((6, vec![2, 2, 1, 1])));
    }
    #[test] fn a_short_form_that_is_cut_or_too_big_makes_nothing() {
        let one = [[1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.]; 2];
        let s = Short { n: 0, d: vec![], faces: vec![], same: same(&T, &[1, 1], &one) };
        assert!(unfold(&s, 4).is_some() && unfold(&s, 3).is_none());
        for cut in 1..s.same.len() { assert!(unfold(&Short { same: s.same[..cut].to_vec(), ..Default::default() }, 100).is_none(), "{cut}") }
        let mut wild = one; wild[1][3] = f32::NAN;
        assert!(unfold(&Short { same: same(&T, &[], &wild), ..Default::default() }, 100).is_none());
        let huge = Short { same: [u32::MAX, u32::MAX, 0, 0].iter().flat_map(|w| w.to_le_bytes()).collect(), ..Default::default() };
        assert!(unfold(&huge, usize::MAX).is_none());
    }
}
