//! One picture of the renderer's stream (`--serve`): `frame <bytes> <w> <h> <samples> <ortho> <view>` and a JPEG, or, when the window asked
//! for `--raw`, `raw` with the same fields and the picture's BGRA pixels. A renderer that does not know `--raw` sends JPEG.
use gpui::RenderImage;
use std::{io::Read, sync::Arc};

const MOST: usize = 16 * 1024 * 1024;

/// Whether a line of the renderer is a picture's header: its bytes follow.
pub(super) fn header(line: &str) -> bool {
    line.starts_with("frame ") || line.starts_with("raw ")
}

/// The bytes after a picture's header; None when there are fewer, none or too many, or not a raw picture's `w * h * 4`.
pub(super) fn read(header: &str, reader: &mut impl Read) -> Option<Vec<u8>> {
    let len = header.split_whitespace().nth(1)?.parse::<usize>().ok()?;
    if !(1..=MOST).contains(&len) {
        return None;
    }
    if header.starts_with("raw ") {
        let (w, h) = size(header)?;
        if (w as usize).checked_mul(h as usize)?.checked_mul(4)? != len {
            return None;
        }
    }
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

fn size(header: &str) -> Option<(u32, u32)> {
    let mut n = header.split_whitespace().skip(2).map(|n| n.parse::<u32>().ok());
    Some((n.next()??, n.next()??))
}

/// The picture to draw. A raw one is taken as it is, without a copy.
pub(super) fn decode(header: &str, bytes: Vec<u8>) -> Option<Arc<RenderImage>> {
    if !header.starts_with("raw ") {
        return super::super::browser::decode_jpeg(&bytes);
    }
    let (w, h) = size(header)?;
    let pixels = image::RgbaImage::from_raw(w, h, bytes)?; // gpui's image container holds BGRA
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
}

/// A move between screens can change the renderer's pixels without changing the pane.
pub(super) fn stream_size(previous: Option<(gpui::Bounds<gpui::Pixels>, f32)>, b: gpui::Bounds<gpui::Pixels>, scale: f32) -> Option<String> {
    if previous.is_some_and(|(p, s)| p.size == b.size && s == scale) { return None }
    let pixels = |b: gpui::Bounds<gpui::Pixels>, scale: f32| {
        let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
        if w <= 1. || h <= 1. { return None }
        let s = scale.min(2560. / w).min(1600. / h);
        Some(((w * s).round_ties_even() as u32, (h * s).round_ties_even() as u32))
    };
    let (w, h) = pixels(b, scale)?;
    if previous.and_then(|(p, s)| pixels(p, s)) == Some((w, h)) { return None }
    Some(format!("size {w} {h}\n")) // i18n-ok: renderer protocol
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_tracks_device_pixels_on_a_monitor_change() {
        use gpui::{Bounds, point, px, size};
        let pane = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        let mut previous = None;
        let mut sent = vec![];
        for scale in [1., 1.25, 1.5, 1.5, 1.75, 2., 1.] {
            if let Some(s) = stream_size(previous, pane, scale) { sent.push(s); }
            previous = Some((pane, scale));
        }
        let capped = Bounds::new(pane.origin, size(px(2560.), px(1600.)));
        assert_eq!(stream_size(Some((capped, 1.)), capped, 2.), None);
        assert_eq!(sent.concat(), "size 800 600\nsize 1000 750\nsize 1200 900\nsize 1400 1050\nsize 1600 1200\nsize 800 600\n");
    }
}
