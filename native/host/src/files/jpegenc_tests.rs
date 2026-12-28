use super::*;
use zune_core::{colorspace::ColorSpace, options::DecoderOptions};

/// What another decoder sees, and the profile it finds.
fn seen(j: &[u8], ch: usize) -> (Vec<u8>, usize, usize, Option<Vec<u8>>) {
    let o = DecoderOptions::default().set_strict_mode(true).set_max_width(65_535).set_max_height(65_535).jpeg_set_out_colorspace(if ch < 3 { ColorSpace::Luma } else { ColorSpace::RGB });
    let mut d = zune_jpeg::JpegDecoder::new_with_options(j, o);
    let p = d.decode().unwrap(); let (w, h) = d.dimensions().unwrap(); (p, w, h, d.icc_profile())
}
/// How far off a part may be (root of the mean square): a coefficient is at most half a step off, and the transform keeps sums of squares.
fn most(t: &[u8; 64]) -> f64 { (t.iter().map(|q| ((*q as f32 * COARSE).round().max(1.0) as f64 / 2.0).powi(2)).sum::<f64>() / 64.0).sqrt() }
/// Encodes, decodes, compares; the largest difference of a sample. The limit: `most`, taken through JFIF's formula to red, green and blue,
/// and 1 for the rounding of both sides. It holds for whole blocks, so a picture is counted with what fills them up.
fn check(what: &str, px: &[u8], w: usize, h: usize, ch: usize) -> u8 {
    let j = encode(px, w, h, ch, &[]).unwrap();
    let (got, gw, gh, _) = seen(&j, ch);
    assert_eq!((gw, gh), (w, h), "{what}");
    let c = if ch < 3 { 1 } else { 3 };
    assert_eq!(got.len(), w * h * c, "{what}");
    let whole = (w.div_ceil(8) * h.div_ceil(8) * 64) as f64;
    let (y, k) = (most(&LUMA), most(&CHROMA));
    let limit = if c == 1 { [y; 3] } else { [y + 1.402 * k, y + (0.3442 + 0.7142) * k, y + 1.772 * k] };
    let mut max = 0;
    for i in 0..c {
        let mut sum = 0f64;
        for (a, b) in px.chunks_exact(ch).zip(got.chunks_exact(c)) { let d = a[i].abs_diff(b[i]); max = max.max(d); sum += (d as f64).powi(2) }
        assert!((sum / whole).sqrt() <= limit[i] + 1.0, "{what} {w}x{h}x{ch}, part {i}: {} over {}", (sum / whole).sqrt(), limit[i]);
    }
    max
}
fn made(w: usize, h: usize, ch: usize, mut f: impl FnMut(usize, usize, usize) -> u8) -> Vec<u8> {
    let mut o = Vec::with_capacity(w * h * ch);
    for y in 0..h { for x in 0..w { for c in 0..ch { o.push(f(x, y, c)) } } }
    o
}
struct Rand(u64);
impl Rand { fn next(&mut self) -> usize { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; (self.0 >> 16) as usize } }

/// Pictures that could go wrong; also written out for other decoders (`write_cases`). The number: how far off a sample may be, 255 for any.
fn cases() -> Vec<(String, Vec<u8>, usize, usize, usize, u8)> {
    let mut o = vec![]; let mut r = Rand(7);
    for ch in 1..=4 {
        let mut add = |n: &str, w: usize, h: usize, off: u8, f: &mut dyn FnMut(usize, usize, usize) -> u8| o.push((format!("{n}-{w}x{h}x{ch}"), made(w, h, ch, f), w, h, ch, off));
        for (w, h) in [(1, 1), (7, 9), (8, 8), (8, 9), (17, 1), (1, 17)] { add("size", w, h, 255, &mut |x, y, c| (x * 13 + y * 7 + c * 60) as u8) }
        add("black", 33, 20, 1, &mut |_, _, _| 0); add("white", 33, 20, 1, &mut |_, _, _| 255);
        add("colour", 40, 40, 6, &mut |_, _, c| [200, 30, 90, 255][c]);
        add("checker", 50, 50, 255, &mut |x, y, _| ((x + y) % 2 * 255) as u8);
        add("coloured-checker", 50, 50, 255, &mut |x, y, c| ((x + y + c) % 2 * 255) as u8);
        add("noise", 100, 75, 255, &mut |_, _, _| r.next() as u8);
        add("gradient", 256, 64, 8, &mut |x, y, c| if c % 2 == 0 { x as u8 } else { (y * 4) as u8 });
        // every frequency as black and white, both ways round
        add("frequencies", 64, 128, 255, &mut |x, y, _| { let wave = |i: usize, u: usize| (((2 * i + 1) * u) as f64 * std::f64::consts::PI / 16.0).cos(); let v = wave(x % 8, x / 8) * wave(y % 8, y / 8 % 8); if (v > 0.0) == (y < 64) { 255 } else { 0 } });
    }
    o
}

#[test] fn every_case_is_near_its_source() { for (n, px, w, h, ch, off) in cases() { let d = check(&n, &px, w, h, ch); assert!(d <= off, "{n}: {d} off") } }

#[test] fn alpha_changes_nothing() {
    let (w, h) = (31, 18);
    let a = made(w, h, 4, |x, y, c| if c == 3 { (x * y) as u8 } else { (x * 8 + y * c) as u8 }); let b: Vec<u8> = a.chunks_exact(4).flat_map(|p| p[..3].to_vec()).collect();
    assert_eq!(encode(&a, w, h, 4, &[]), encode(&b, w, h, 3, &[]));
    let b: Vec<u8> = b.chunks_exact(3).map(|p| p[0]).collect(); let a: Vec<u8> = b.iter().flat_map(|v| [*v, 9]).collect();
    assert_eq!(encode(&a, w, h, 2, &[]), encode(&b, w, h, 1, &[]));
}

#[test] fn sizes_that_cannot_be_are_refused() {
    // zune-jpeg fails for sides over this (libjpeg takes up to 65,500); macOS shows the largest ones right (`write_cases`)
    for (w, h) in [(65_528, 1), (1, 65_528)] { for ch in [1, 3] { check("long", &made(w, h, ch, |x, y, _| ((x + y) / 300) as u8), w, h, ch); } }
    for (w, h) in [(65_535, 1), (1, 65_535)] { let j = encode(&vec![9; 65_535], w, h, 1, &[]).unwrap(); let at = j.windows(2).position(|m| m == [0xFF, 0xC0]).unwrap(); assert_eq!(j[at + 5..at + 9], [(h >> 8) as u8, h as u8, (w >> 8) as u8, w as u8]) }
    for (w, h) in [(65_536, 1), (1, 65_536)] { assert!(encode(&vec![0; 65_536], w, h, 1, &[]).is_none()) }
    for (n, w, h, ch) in [(0, 0, 0, 3), (0, 0, 5, 3), (0, 5, 0, 1), (5, 5, 1, 0), (25, 5, 1, 5), (14, 5, 1, 3), (16, 5, 1, 3), (0, 65_535, 65_535, 4), (0, usize::MAX, usize::MAX, usize::MAX)] { assert!(encode(&vec![0; n], w, h, ch, &[]).is_none(), "{n} {w} {h} {ch}") }
}

#[test] fn a_profile_comes_back_whole() {
    let px = made(20, 10, 3, |x, _, _| x as u8);
    let count = |j: &[u8]| j.windows(12).filter(|w| *w == b"ICC_PROFILE\0").count();
    for (n, pieces) in [(0, 0), (1, 1), (65_519, 1), (65_520, 2), (200_000, 4), (255 * 65_519, 255)] {
        let icc: Vec<u8> = (0..n).map(|i| (i / 251 + i) as u8).collect();
        let j = encode(&px, 20, 10, 3, &icc).unwrap();
        assert_eq!(count(&j), pieces, "{n}");
        // each piece its number, from 1, and how many there are; put together they are the profile
        let mut whole: Vec<u8> = vec![];
        for (i, at) in j.windows(12).enumerate().filter(|(_, w)| *w == b"ICC_PROFILE\0").map(|x| x.0).enumerate() {
            assert_eq!((j[at + 12] as usize, j[at + 13] as usize), (i + 1, pieces));
            whole.extend(&j[at + 14..at - 2 + u16::from_be_bytes([j[at - 2], j[at - 1]]) as usize]);
        }
        assert!(whole == icc, "{n}");
        // zune-jpeg gives none back for the last one
        let got = seen(&j, 3).3; if n <= 200_000 { assert!(got.unwrap_or_default() == icc, "{n}") }
    }
    assert!(encode(&px, 20, 10, 3, &vec![0; 255 * 65_519 + 1]).is_none());
}

/// Straight from the formula in A.3.3.
#[test] fn the_transform_is_the_one_of_the_standard() {
    let mut r = Rand(3);
    for _ in 0..50 {
        let b: Block = std::array::from_fn(|_| std::array::from_fn(|_| (r.next() % 256) as f32 - 128.0)); let got = dct(b);
        for v in 0..8 { for u in 0..8 {
            let c = |k: usize| if k == 0 { 0.5f64.sqrt() } else { 1.0 }; let wave = |i: usize, k: usize| (((2 * i + 1) * k) as f64 * std::f64::consts::PI / 16.0).cos();
            let want = 0.25 * c(u) * c(v) * (0..64).map(|i| b[i / 8][i % 8] as f64 * wave(i % 8, u) * wave(i / 8, v)).sum::<f64>();
            assert!((got[u][v] as f64 - want).abs() < 0.001, "{u} {v}: {} {want}", got[u][v]);
        } }
    }
    assert_eq!(ZIGZAG[..10], [(0, 0), (1, 0), (0, 1), (0, 2), (1, 1), (2, 0), (3, 0), (2, 1), (1, 2), (0, 3)]); assert_eq!(ZIGZAG[63], (7, 7));
    let mut all = PLACE; all.sort(); assert!(all.iter().enumerate().all(|(i, p)| i == *p));
}

#[test] fn codes_are_right_for_any_counts() {
    let test = |n: &[u64; 256]| {
        let h = Huffman::new(n); let used = n.iter().filter(|n| **n > 0).count();
        assert_eq!((h.symbols.len(), h.lengths.iter().map(|l| *l as usize).sum::<usize>()), (used, used));
        let mut all: Vec<(u32, u8)> = vec![];
        for (s, (code, len)) in h.codes.iter().enumerate() {
            assert_eq!(*len > 0, n[s] > 0); if *len == 0 { continue }
            assert!(*len <= 16 && (*code as u32) < (1 << len) - 1, "too long, or all ones"); all.push(((*code as u32) << (16 - len), *len));
        }
        all.sort(); for p in all.windows(2) { assert!(p[0].0 + (1 << (16 - p[0].1)) <= p[1].0, "one begins like another") }
        // a rarer symbol has no shorter code
        for a in 0..256 { for b in 0..256 { if n[a] > n[b] && n[b] > 0 { assert!(h.codes[a].1 <= h.codes[b].1) } } }
    };
    test(&[0; 256]); test(&[1; 256]); test(&std::array::from_fn(|i| (i == 9) as u64)); test(&std::array::from_fn(|i| (i < 2) as u64 * 5));
    // each as frequent as the two before together: the longest codes there can be
    let mut f = [0u64; 256]; let (mut a, mut b) = (1, 1); for v in &mut f[100..185] { *v = a; (a, b) = (b, a + b) } test(&f);
    let mut r = Rand(11); for i in 0..200 { test(&std::array::from_fn(|_| if r.next() % 3 == 0 { 0 } else { (r.next() as u64 & 0xFFFF_FFFF) >> (r.next() % 32) + i % 2 })) }
}

/// One symbol a table: every block is the same as the one before and has nothing in it.
#[test] fn a_picture_with_one_symbol() {
    let j = encode(&[128; 64 * 64], 64, 64, 1, &[]).unwrap(); assert_eq!(seen(&j, 1).0, [128; 64 * 64]);
    // 64 blocks of two codes of one bit, all zero
    let n = j.len(); assert_eq!(j[n - 18..], [&[0; 16][..], &[0xFF, 0xD9]].concat());
}

/// Coefficients outside of what 8-bit pictures can give: still codes that exist.
#[test] fn the_largest_numbers_have_codes() {
    let mut out = vec![]; let mut before = 0;
    for v in [i32::MAX, i32::MIN + 1, 1024, -1024] { block(&[v; 64], &mut before, 0, &mut out) }
    for t in out { let s = t >> 16 & 255; if t >> 24 == 0 { assert!(s <= 11) } else { assert!(s & 15 <= 10 && s & 15 > 0) } }
}

/// Random sizes and contents, some seconds; BP_JPEG_SECS for longer.
#[test] fn random_pictures_are_near_their_source() {
    let secs = std::env::var("BP_JPEG_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(3); let seed = std::env::var("BP_JPEG_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(0x9E37_79B9_7F4A_7C15);
    let (t, mut r, mut n) = (std::time::Instant::now(), Rand(seed), 0);
    while t.elapsed().as_secs() < secs {
        let (w, h, ch) = (1 + r.next() % 90, 1 + r.next() % 90, 1 + r.next() % 4); let (kind, k, m) = (r.next() % 5, r.next() % 256, 1 + r.next() % 40);
        let px = made(w, h, ch, |x, y, c| match kind { 0 => r.next() as u8, 1 => (r.next() % 2 * 255) as u8, 2 => (x * m + y * k + c * 90) as u8, 3 => if (x / m + y / m) % 2 == 0 { k as u8 } else { (c * 127) as u8 }, _ => if r.next() % 50 == 0 { 255 } else { k as u8 } });
        check(&format!("seed {seed}, picture {n}, kind {kind}"), &px, w, h, ch); n += 1;
    }
    println!("{n} pictures");
}

/// The cases as files, for decoders outside: BP_JPEG_OUT=dir. Beside each its source as PPM or PGM.
#[test] #[ignore] fn write_cases() {
    let d = std::path::PathBuf::from(std::env::var("BP_JPEG_OUT").unwrap()); let mut all = cases();
    all.push(("long-65535x1x3".into(), made(65_535, 1, 3, |x, _, _| (x / 300) as u8), 65_535, 1, 3, 255)); all.push(("long-1x65535x3".into(), made(1, 65_535, 3, |_, y, _| (y / 300) as u8), 1, 65_535, 3, 255));
    for (n, px, w, h, ch, _) in all {
        std::fs::write(d.join(format!("{n}.jpg")), encode(&px, w, h, ch, &[]).unwrap()).unwrap();
        let c = if ch < 3 { 1 } else { 3 }; let mut p = format!("P{}\n{w} {h}\n255\n", if c == 1 { 5 } else { 6 }).into_bytes(); for x in px.chunks_exact(ch) { p.extend(&x[..c]) }
        std::fs::write(d.join(format!("{n}.pnm")), p).unwrap();
    }
}
