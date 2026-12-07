//! Single-source-of-truth Backplane tray icon loader backed by the reviewed PNG assets in `assets/tray/`.
//!
//! All three platforms (Linux SNI `IconPixmap`, macOS `NSImage`, Windows `HICON`) and the
//! `--dump-tray-icons` exporter use these exact embedded bytes — zero drift between contact sheets,
//! live captures, and shipped binaries.
use super::state::TrayStatus;
use flate2::read::ZlibDecoder;
use std::io::Read;
use std::path::Path;

/// Standard tray icon pixel sizes across Linux, macOS, and Windows (1x and 2x HiDPI).
pub const SIZES: &[u32] = &[16, 20, 22, 24, 32, 36, 44, 64];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BarTheme {
    /// Light ink on a dark menu bar / taskbar.
    Dark,
    /// Dark ink on a light menu bar / taskbar.
    Light,
    /// Monochrome black alpha mask for macOS `NSImage.setTemplate(YES)` (Idle state).
    Template,
}

impl BarTheme {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::Template => "template",
        }
    }
}

macro_rules! tray_png_table {
    ($($st:ident => $st_s:literal),* $(,)?) => {
        /// Return the exact reviewed PNG bytes from `assets/tray/` for `(status, size, theme)`.
        pub fn png_bytes(status: TrayStatus, size: u32, theme: BarTheme) -> &'static [u8] {
            let sz = nearest_size(size);
            match (status, theme, sz) {
                $(
                    (TrayStatus::$st, BarTheme::Dark, 16) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-dark-16.png")),
                    (TrayStatus::$st, BarTheme::Dark, 20) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-dark-20.png")),
                    (TrayStatus::$st, BarTheme::Dark, 22) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-dark-22.png")),
                    (TrayStatus::$st, BarTheme::Dark, 24) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-dark-24.png")),
                    (TrayStatus::$st, BarTheme::Dark, 32) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-dark-32.png")),
                    (TrayStatus::$st, BarTheme::Dark, 36) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-dark-36.png")),
                    (TrayStatus::$st, BarTheme::Dark, 44) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-dark-44.png")),
                    (TrayStatus::$st, BarTheme::Dark, _)  => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-dark-64.png")),

                    (TrayStatus::$st, BarTheme::Light, 16) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-light-16.png")),
                    (TrayStatus::$st, BarTheme::Light, 20) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-light-20.png")),
                    (TrayStatus::$st, BarTheme::Light, 22) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-light-22.png")),
                    (TrayStatus::$st, BarTheme::Light, 24) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-light-24.png")),
                    (TrayStatus::$st, BarTheme::Light, 32) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-light-32.png")),
                    (TrayStatus::$st, BarTheme::Light, 36) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-light-36.png")),
                    (TrayStatus::$st, BarTheme::Light, 44) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-light-44.png")),
                    (TrayStatus::$st, BarTheme::Light, _)  => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-light-64.png")),

                    (TrayStatus::$st, BarTheme::Template, 16) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-template-16.png")),
                    (TrayStatus::$st, BarTheme::Template, 20) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-template-20.png")),
                    (TrayStatus::$st, BarTheme::Template, 22) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-template-22.png")),
                    (TrayStatus::$st, BarTheme::Template, 24) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-template-24.png")),
                    (TrayStatus::$st, BarTheme::Template, 32) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-template-32.png")),
                    (TrayStatus::$st, BarTheme::Template, 36) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-template-36.png")),
                    (TrayStatus::$st, BarTheme::Template, 44) => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-template-44.png")),
                    (TrayStatus::$st, BarTheme::Template, _)  => include_bytes!(concat!("../../../../assets/tray/", $st_s, "-template-64.png")),
                )*
            }
        }
    };
}

tray_png_table!(
    Idle => "idle",
    Working => "working",
    NeedsYou => "needs-you",
    Error => "error",
);

fn nearest_size(size: u32) -> u32 {
    *SIZES
        .iter()
        .min_by_key(|&&s| s.abs_diff(size))
        .unwrap_or(&32)
}

/// Decode the embedded `assets/tray/` PNG into straight-alpha RGBA8888 (`size * size * 4` bytes).
pub fn render_rgba(status: TrayStatus, size: u32, theme: BarTheme) -> Vec<u8> {
    let png = png_bytes(status, size, theme);
    decode_png_rgba(png).map(|(_, _, px)| px).unwrap_or_else(|| vec![0u8; (size * size * 4) as usize])
}

/// Convert embedded PNG to network-byte-order ARGB32 for Freedesktop SNI `IconPixmap`.
pub fn render_argb32_be(status: TrayStatus, size: u32, theme: BarTheme) -> Vec<u8> {
    let rgba = render_rgba(status, size, theme);
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        out.push(px[3]); // A
        out.push(px[0]); // R
        out.push(px[1]); // G
        out.push(px[2]); // B
    }
    out
}

/// Convert embedded PNG to premultiplied BGRA32 (top-down DIB) for Windows `HICON`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn render_bgra_premul(status: TrayStatus, size: u32, theme: BarTheme) -> Vec<u8> {
    let rgba = render_rgba(status, size, theme);
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        let a = px[3] as u16;
        let r = ((px[0] as u16 * a + 127) / 255) as u8;
        let g = ((px[1] as u16 * a + 127) / 255) as u8;
        let b = ((px[2] as u16 * a + 127) / 255) as u8;
        out.push(b);
        out.push(g);
        out.push(r);
        out.push(px[3]);
    }
    out
}

/// Dump every `(status, size, theme)` PNG using the exact embedded `assets/tray/` bytes into `dir`.
pub fn dump_all(dir: &Path) -> std::io::Result<usize> {
    std::fs::create_dir_all(dir)?;
    let mut count = 0usize;
    let statuses = [TrayStatus::Idle, TrayStatus::Working, TrayStatus::NeedsYou, TrayStatus::Error];
    let themes = [BarTheme::Dark, BarTheme::Light, BarTheme::Template];
    for st in statuses {
        for &sz in SIZES {
            for th in themes {
                let png = png_bytes(st, sz, th);
                let name = format!("{}-{}-{}.png", st.as_str(), th.as_str(), sz);
                std::fs::write(dir.join(name), png)?;
                count += 1;
            }
        }
    }
    Ok(count)
}

// ---- Pure-Rust PNG decoder (8-bit RGBA/RGB/Gray/Indexed via flate2, zero extra crates) -------------------

pub fn decode_png_rgba(data: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    const SIG: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
    if data.len() < 8 || data[..8] != SIG {
        return None;
    }
    let mut pos = 8usize;
    let (mut w, mut h, mut bit_depth, mut color_type) = (0u32, 0u32, 0u8, 0u8);
    let mut idat = Vec::new();
    let mut plte: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();

    while pos + 12 <= data.len() {
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().ok()?) as usize;
        let kind = &data[pos + 4..pos + 8];
        let body = data.get(pos + 8..pos + 8 + len)?;
        pos += 12 + len;
        match kind {
            b"IHDR" if body.len() >= 13 => {
                w = u32::from_be_bytes(body[0..4].try_into().ok()?);
                h = u32::from_be_bytes(body[4..8].try_into().ok()?);
                bit_depth = body[8];
                color_type = body[9];
            }
            b"PLTE" => {
                for rgb in body.chunks_exact(3) {
                    plte.push([rgb[0], rgb[1], rgb[2]]);
                }
            }
            b"tRNS" => trns.extend_from_slice(body),
            b"IDAT" => idat.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
    }
    if w == 0 || h == 0 || bit_depth != 8 {
        return None;
    }
    let bpp: usize = match color_type {
        6 => 4, // RGBA
        2 => 3, // RGB
        4 => 2, // Gray+Alpha
        0 | 3 => 1, // Gray or Indexed
        _ => return None,
    };

    let mut raw = Vec::new();
    ZlibDecoder::new(idat.as_slice()).read_to_end(&mut raw).ok()?;
    let stride = (w as usize) * bpp;
    if raw.len() < (stride + 1) * (h as usize) {
        return None;
    }

    let mut prev = vec![0u8; stride];
    let mut cur = vec![0u8; stride];
    let mut rgba = Vec::with_capacity((w as usize) * (h as usize) * 4);

    for row in 0..(h as usize) {
        let base = row * (stride + 1);
        let filter = raw[base];
        let src = &raw[base + 1..base + 1 + stride];
        for i in 0..stride {
            let a = if i >= bpp { cur[i - bpp] } else { 0 };
            let b = prev[i];
            let c = if i >= bpp { prev[i - bpp] } else { 0 };
            let v = match filter {
                0 => src[i],
                1 => src[i].wrapping_add(a),
                2 => src[i].wrapping_add(b),
                3 => src[i].wrapping_add((((a as u16) + (b as u16)) / 2) as u8),
                4 => src[i].wrapping_add(paeth(a, b, c)),
                _ => return None,
            };
            cur[i] = v;
        }
        match color_type {
            6 => rgba.extend_from_slice(&cur),
            2 => {
                for px in cur.chunks_exact(3) {
                    rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
            }
            4 => {
                for px in cur.chunks_exact(2) {
                    rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
                }
            }
            0 => {
                for &g in &cur {
                    rgba.extend_from_slice(&[g, g, g, 255]);
                }
            }
            3 => {
                for &idx in &cur {
                    let rgb = plte.get(idx as usize).copied().unwrap_or([0, 0, 0]);
                    let a = trns.get(idx as usize).copied().unwrap_or(255);
                    rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
                }
            }
            _ => return None,
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    Some((w, h, rgba))
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (a, b, c) = (a as i32, b as i32, c as i32);
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_embedded_assets_decode_with_exact_dimensions_and_distinct_silhouettes() {
        let mut sigs = Vec::new();
        for st in [TrayStatus::Idle, TrayStatus::Working, TrayStatus::NeedsYou, TrayStatus::Error] {
            for &sz in SIZES {
                for th in [BarTheme::Dark, BarTheme::Light, BarTheme::Template] {
                    let png = png_bytes(st, sz, th);
                    let (w, h, rgba) = decode_png_rgba(png).expect("valid embedded PNG");
                    assert_eq!((w, h), (sz, sz), "{st:?} {th:?} {sz}px");
                    assert_eq!(rgba.len(), (sz * sz * 4) as usize);
                    let opaque = rgba.chunks_exact(4).filter(|p| p[3] > 120).count();
                    assert!(opaque > 20, "{st:?} {th:?} {sz}px had too few visible pixels: {opaque}");
                }
            }
            let rgba22 = render_rgba(st, 22, BarTheme::Dark);
            let alpha: Vec<u8> = rgba22.chunks_exact(4).map(|p| p[3]).collect();
            assert!(!sigs.contains(&alpha), "{st:?} alpha silhouette collides with another state");
            sigs.push(alpha);
        }
    }

    #[test]
    fn argb32_and_bgra_conversions_preserve_dimensions() {
        let argb = render_argb32_be(TrayStatus::NeedsYou, 16, BarTheme::Light);
        assert_eq!(argb.len(), 16 * 16 * 4);
        let bgra = render_bgra_premul(TrayStatus::Working, 24, BarTheme::Dark);
        assert_eq!(bgra.len(), 24 * 24 * 4);
    }
}
