//! A small JPEG encoder: baseline, full colour resolution (4:4:4), Huffman tables made for each picture. For the small copies of a thread's
//! pictures (blobsmall.rs), so it does what they need and nothing more.
//!
//! Written from the public texts: ITU-T T.81 (the section is named at each part), JFIF 1.02 (the header, the colours), and the ICC
//! specification's annex on embedding a profile. Annex K's two example tables are the only numbers taken over.

/// How coarse the steps are: annex K's tables times this, rounded, at least 1. 1.0 is the standard's example, smaller is finer and larger.
/// This one factor is the whole quality rule. 0.30 was checked on 218 real screenshots and photos: size, PSNR and SSIM of a usual "quality 85".
const COARSE: f32 = 0.30;

/// Table K.1, brightness, by rows.
const LUMA: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51, 87, 80, 62,
    18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
/// Table K.2, colour, by rows.
const CHROMA: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

/// The zigzag order (figure 5) as (across, down): diagonal after diagonal, the odd ones from the top right down.
const ZIGZAG: [(usize, usize); 64] = {
    let mut z = [(0, 0); 64];
    let (mut k, mut sum) = (0, 0);
    while sum < 15 {
        let mut i = 0;
        while i <= sum {
            let u = if sum % 2 == 1 { sum - i } else { i };
            if u < 8 && sum - u < 8 { z[k] = (u, sum - u); k += 1 }
            i += 1;
        }
        sum += 1;
    }
    z
};
/// Where the k-th coefficient stands in a block as `dct` leaves it (the frequency across chooses the row).
const PLACE: [usize; 64] = { let mut p = [0; 64]; let mut k = 0; while k < 64 { p[k] = ZIGZAG[k].0 * 8 + ZIGZAG[k].1; k += 1 } p };

type Block = [[f32; 8]; 8];

/// `px`: rows without gaps, `ch` bytes a pixel: grey, grey and alpha, RGB, or RGBA; alpha is left out. None: the lengths do not fit together,
/// a side is 0 or over 65,535 (programs that use libjpeg open 65,500 at most), or the profile does not fit in 255 pieces. Needs at most 4 bytes for each sample beside the picture it makes.
pub fn encode(px: &[u8], w: usize, h: usize, ch: usize, icc: &[u8]) -> Option<Vec<u8>> {
    let (w16, h16) = (u16::try_from(w).ok()?, u16::try_from(h).ok()?);
    if w == 0 || h == 0 || !(1..=4).contains(&ch) || w.checked_mul(h)?.checked_mul(ch)? != px.len() { return None }
    let parts = if ch < 3 { 1 } else { 3 };
    let steps = [LUMA, CHROMA].map(|t| ZIGZAG.map(|(u, v)| (t[v * 8 + u] as f32 * COARSE).round().clamp(1.0, 255.0)));
    let tokens = tokens(px, w, ch, parts, &steps);
    let mut counts = [[0u64; 256]; 4];
    for t in &tokens { counts[(t >> 24) as usize & 3][(t >> 16) as usize & 255] += 1 }
    let tables = counts.map(|c| Huffman::new(&c));

    let mut out = vec![0xFF, 0xD8];
    // JFIF 1.02; square pixels, no thumbnail
    segment(&mut out, 0xE0, &[b"JFIF\0", &[1, 2, 0, 0, 1, 0, 1, 0, 0]]);
    // ICC.1 annex B: pieces of at most 65,519 bytes, each with its number, from 1, and how many there are
    let pieces = icc.chunks(65_519);
    let all = u8::try_from(pieces.len()).ok()?;
    for (i, piece) in pieces.enumerate() { segment(&mut out, 0xE2, &[b"ICC_PROFILE\0", &[i as u8 + 1, all], piece]) }
    let kinds = if parts == 1 { 1 } else { 2 };
    // B.2.4.1: the steps, in zigzag order
    for (i, t) in steps[..kinds].iter().enumerate() { segment(&mut out, 0xDB, &[&[i as u8], &t.map(|q| q as u8)]) }
    // B.2.2: baseline, 8 bits, every part at full size
    let mut frame = vec![8];
    frame.extend(h16.to_be_bytes()); frame.extend(w16.to_be_bytes()); frame.push(parts as u8);
    for c in 0..parts as u8 { frame.extend([c + 1, 0x11, c.min(1)]) }
    segment(&mut out, 0xC0, &[&frame]);
    // B.2.4.2: class (0 DC, 1 AC) and number
    for (i, t) in tables[..kinds * 2].iter().enumerate() { segment(&mut out, 0xC4, &[&[(i as u8 & 1) << 4 | i as u8 >> 1], &t.lengths, &t.symbols]) }
    // B.2.3: one scan with everything
    let mut scan = vec![parts as u8];
    for c in 0..parts as u8 { scan.extend([c + 1, c.min(1) * 0x11]) }
    scan.extend([0, 63, 0]);
    segment(&mut out, 0xDA, &[&scan]);
    write(&mut out, &tokens, &tables);
    out.extend([0xFF, 0xD9]);
    Some(out)
}

/// B.1.1.4: a marker, the length with its own two bytes, the content (never over 65,533 bytes here).
fn segment(out: &mut Vec<u8>, marker: u8, content: &[&[u8]]) {
    out.extend([0xFF, marker]);
    out.extend((content.iter().map(|c| c.len()).sum::<usize>() as u16 + 2).to_be_bytes());
    for c in content { out.extend_from_slice(c) }
}

/// The picture as what is to be coded: `table << 24 | symbol << 16 | extra bits`; the symbol's low four bits say how many extra bits.
/// Tables: brightness DC, AC, colour DC, AC.
fn tokens(px: &[u8], w: usize, ch: usize, parts: usize, steps: &[[f32; 64]; 2]) -> Vec<u32> {
    let wide = w.div_ceil(8) * 8;
    let mut lines = vec![0f32; wide * 8 * parts];
    let mut before = [0i32; 3];
    let mut out = Vec::new();
    // 1/step, placed as `dct` leaves a block
    let finer = steps.map(|t| { let mut f = [0f32; 64]; for k in 0..64 { f[PLACE[k]] = 1.0 / t[k] } f });
    for eight in px.chunks(w * ch * 8) {
        // A.2.4: a block that reaches over the edge gets the last pixel, or the last line, again
        let have = eight.len() / (w * ch);
        for y in 0..8 { line(&eight[y.min(have - 1) * w * ch..][..w * ch], ch, y, wide, &mut lines) }
        for x in (0..wide).step_by(8) {
            for part in 0..parts {
                let mut b: Block = [[0.0; 8]; 8];
                for (y, row) in b.iter_mut().enumerate() { row.copy_from_slice(&lines[(part * 8 + y) * wide + x..][..8]) }
                let kind = part.min(1);
                block(&quantised(&dct(b), &finer[kind]), &mut before[part], (kind as u32) << 25, &mut out);
            }
        }
    }
    out
}

/// One line of pixels as brightness and colour, 0 in the middle (A.3.1; the formula is JFIF's, not rounded).
fn line(px: &[u8], ch: usize, y: usize, wide: usize, lines: &mut [f32]) {
    if ch < 3 {
        let to = &mut lines[y * wide..][..wide];
        for (t, p) in to.iter_mut().zip(px.chunks_exact(ch)) { *t = p[0] as f32 - 128.0 }
        let n = px.len() / ch; let last = to[n - 1]; to[n..].fill(last);
        return
    }
    let (a, rest) = lines.split_at_mut(wide * 8);
    let (b, c) = rest.split_at_mut(wide * 8);
    let (a, b, c) = (&mut a[y * wide..][..wide], &mut b[y * wide..][..wide], &mut c[y * wide..][..wide]);
    let each = |p: &[u8], a: &mut f32, b: &mut f32, c: &mut f32| {
        let (r, g, bl) = (p[0] as f32, p[1] as f32, p[2] as f32);
        *a = 0.299 * r + 0.587 * g + 0.114 * bl - 128.0;
        *b = -0.168_735_9 * r - 0.331_264_1 * g + 0.5 * bl;
        *c = 0.5 * r - 0.418_687_6 * g - 0.081_312_4 * bl;
    };
    // the length known when compiled: several pixels at once
    let to = a.iter_mut().zip(b.iter_mut()).zip(c.iter_mut());
    if ch == 3 { for (((a, b), c), p) in to.zip(px.as_chunks::<3>().0) { each(p, a, b, c) } }
    else { for (((a, b), c), p) in to.zip(px.as_chunks::<4>().0) { each(p, a, b, c) } }
    let n = px.len() / ch;
    for l in [a, b, c] { let last = l[n - 1]; l[n..].fill(last) }
}

/// A.3.3, the transform by its definition: F(u) = C(u)/2 * sum over x of f(x) cos((2x+1)u pi/16), down the columns and then along the rows.
/// The answer lies on its side: `[across][down]`.
fn dct(b: Block) -> Block { eight(turn(eight(b))) }

fn turn(b: Block) -> Block { std::array::from_fn(|y| std::array::from_fn(|x| b[x][y])) }

/// cos(k pi/16) / 2 for k = 1 to 7. C(0) = 1/sqrt(2) = cos(4 pi/16), so u = 0 uses the fourth.
const C1: f32 = 0.490_392_64; const C2: f32 = 0.461_939_77; const C3: f32 = 0.415_734_8; const C4: f32 = 0.353_553_4;
const C5: f32 = 0.277_785_12; const C6: f32 = 0.191_341_72; const C7: f32 = 0.097_545_16;

/// The sum for eight columns at once. cos((2(7-x)+1)u pi/16) = (-1)^u cos((2x+1)u pi/16): an even u needs only the sums f(x) + f(7-x), an odd
/// one only the differences, x = 0 to 3. For even u the same holds once more between x and 3-x. What is left is written out, each cosine
/// brought to the first quarter: cos(k pi/16) = cos((32-k) pi/16) = -cos((16-k) pi/16).
fn eight(f: Block) -> Block {
    let mut o = [[0f32; 8]; 8];
    for i in 0..8 {
        let s = [f[0][i] + f[7][i], f[1][i] + f[6][i], f[2][i] + f[5][i], f[3][i] + f[4][i]];
        let d = [f[0][i] - f[7][i], f[1][i] - f[6][i], f[2][i] - f[5][i], f[3][i] - f[4][i]];
        let (a, b) = ([s[0] + s[3], s[1] + s[2]], [s[0] - s[3], s[1] - s[2]]);
        o[0][i] = C4 * (a[0] + a[1]);
        o[4][i] = C4 * (a[0] - a[1]);
        o[2][i] = C2 * b[0] + C6 * b[1];
        o[6][i] = C6 * b[0] - C2 * b[1];
        o[1][i] = C1 * d[0] + C3 * d[1] + C5 * d[2] + C7 * d[3];
        o[3][i] = C3 * d[0] - C7 * d[1] - C1 * d[2] - C5 * d[3];
        o[5][i] = C5 * d[0] - C1 * d[1] + C7 * d[2] + C3 * d[3];
        o[7][i] = C7 * d[0] - C5 * d[1] + C3 * d[2] - C1 * d[3];
    }
    o
}

/// A.3.4: divided by the step, to the nearest whole number.
fn quantised(b: &Block, finer: &[f32; 64]) -> [i32; 64] {
    // with 1.5 * 2^23 added a small number's whole part is the low bits of the float, already rounded
    const WHOLE: f32 = 12_582_912.0;
    let mut o = [0i32; 64];
    for ((o, v), f) in o.iter_mut().zip(b.as_flattened()).zip(finer) { *o = (v * f + WHOLE).to_bits() as i32 - WHOLE.to_bits() as i32 }
    o
}

/// F.1.2.1 and F.1.2.2: the first coefficient as its difference to the block before, the others as (zeros before it, size), 15/0 for sixteen
/// zeros, 0/0 for nothing more.
fn block(q: &[i32; 64], before: &mut i32, table: u32, out: &mut Vec<u32>) {
    // a negative number is written as the bits of itself less 1; the sizes are those of 8-bit pictures, which the steps cannot leave
    let token = |v: i32, zeros: u32| {
        let size = 32 - v.unsigned_abs().leading_zeros();
        let bits = (if v < 0 { v - 1 } else { v }) as u32 & ((1 << size) - 1);
        (zeros << 4 | size) << 16 | bits
    };
    let dc = q[0].clamp(-1024, 1023);
    out.push(table | token(dc - *before, 0));
    *before = dc;
    let table = table | 1 << 24;
    let mut zeros = 0;
    for p in &PLACE[1..] {
        let v = q[*p];
        if v == 0 { zeros += 1; continue }
        while zeros > 15 { out.push(table | 0xF0 << 16); zeros -= 16 }
        out.push(table | token(v.clamp(-1023, 1023), zeros));
        zeros = 0;
    }
    if zeros > 0 { out.push(table) }
}

struct Huffman { /** how many codes have 1 to 16 bits */ lengths: [u8; 16], symbols: Vec<u8>, /** by symbol: the code and its length */ codes: [(u16, u8); 256] }
impl Huffman {
    /// Annex K.2, figures K.1 to K.4: the best codes for these counts, none over 16 bits. Then annex C: the codes themselves.
    fn new(counts: &[u64; 256]) -> Huffman {
        // one more symbol, the rarest, takes the code of all ones, which is not allowed (K.2)
        let mut n = [1u64; 257]; n[..256].copy_from_slice(counts);
        let mut size = [0usize; 257];
        let mut next = [None::<usize>; 257];
        // K.1: the two rarest become one, again and again; of equal ones the later symbol
        let rarest = |n: &[u64; 257], not: usize| (0..257).filter(|i| n[*i] > 0 && *i != not).min_by_key(|i| (n[*i], std::cmp::Reverse(*i)));
        while let Some(a) = rarest(&n, 257) {
            let Some(b) = rarest(&n, a) else { break };
            n[b] += n[a]; n[a] = 0;
            let mut i = b;
            loop { size[i] += 1; match next[i] { Some(j) => i = j, None => break } }
            next[i] = Some(a);
            let mut i = a;
            loop { size[i] += 1; match next[i] { Some(j) => i = j, None => break } }
        }
        // K.2: how many of each length
        let mut bits = [0usize; 258];
        for s in size { bits[s] += 1 }
        bits[0] = 0;
        // K.3: two codes that are too long: their common beginning, one shorter, is one's code; a shorter code of another becomes two
        for i in (17..258).rev() {
            while bits[i] > 0 {
                let Some(j) = (1..i - 1).rev().find(|j| bits[*j] > 0) else { break };
                bits[i] -= 2; bits[i - 1] += 1; bits[j + 1] += 2; bits[j] -= 1;
            }
        }
        // the additional symbol goes: it has one of the longest
        if let Some(i) = (1..17).rev().find(|i| bits[*i] > 0) { bits[i] -= 1 }
        // K.4: the symbols by length; of the same length the more frequent first, as lengths may have changed in K.3
        let mut symbols: Vec<u8> = (0..=255u8).filter(|s| size[*s as usize] > 0).collect();
        symbols.sort_by_key(|s| (size[*s as usize], std::cmp::Reverse(counts[*s as usize])));
        // C.2: numbers in order, twice as large with every bit more
        let mut codes = [(0u16, 0u8); 256];
        let (mut code, mut at) = (0u32, symbols.iter());
        for len in 1..=16u8 {
            for s in at.by_ref().take(bits[len as usize]) { codes[*s as usize] = (code as u16, len); code += 1 }
            code <<= 1;
        }
        Huffman { lengths: std::array::from_fn(|i| bits[i + 1] as u8), symbols, codes }
    }
}

/// F.1.2.3: the bits, highest first; a byte of all ones is followed by a zero byte, and the last byte is filled up with ones.
fn write(out: &mut Vec<u8>, tokens: &[u32], tables: &[Huffman; 4]) {
    let (mut hold, mut have) = (0u64, 0u32);
    let put = |out: &mut Vec<u8>, b: u8| { out.push(b); if b == 0xFF { out.push(0) } };
    for t in tokens {
        let symbol = (t >> 16) as usize & 255;
        let (code, len) = tables[(t >> 24) as usize & 3].codes[symbol];
        let extra = symbol as u32 & 15;
        hold = (hold << len | code as u64) << extra | (t & 0xFFFF) as u64;
        have += len as u32 + extra;
        // at most 31 + 31 bits are held
        if have >= 32 {
            have -= 32;
            let four = ((hold >> have) as u32).to_be_bytes();
            if four.contains(&0xFF) { for b in four { put(out, b) } } else { out.extend_from_slice(&four) }
        }
    }
    if have % 8 > 0 { let fill = 8 - have % 8; hold = hold << fill | ((1 << fill) - 1); have += fill }
    while have > 0 { have -= 8; put(out, (hold >> have) as u8) }
}

#[cfg(test)]
#[path = "jpegenc_tests.rs"]
mod tests;
