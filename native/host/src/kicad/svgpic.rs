//! KiCad's SVG drawn to a PNG in the hub, so a schematic or a 2D board can be shown to an agent on a machine with no SVG converter
//! installed. `vrender::rasterize_svg_to_png` asks here first; whatever this does not draw goes to the converters on the PATH.
use resvg::{tiny_skia, usvg};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The most pixels drawn here (64 MB while drawing), for the picture and for each picture placed in it. `target_pixel_size` asks for at
/// most 3200 x 2400, half of it; only a crop far taller than it is wide passes it.
const MAX_PIXELS: u64 = 16_000_000;

/// The deepest elements may lie in each other. resvg goes down one call a level, and a stack that runs out ends the hub: no error, no
/// panic to catch. KiCad's own go 4 deep.
const MAX_DEPTH: usize = 64;

/// Off with BACKPLANE_SVG_BUILTIN=0: the converters on the PATH only, in the order they always had.
pub fn on() -> bool { std::env::var("BACKPLANE_SVG_BUILTIN").map_or(true, |v| v != "0") }

/// `svg` as a PNG `px_w` pixels wide, with its width and height. Err: not drawn here, and why.
pub fn png(svg: &str, px_w: u32) -> Result<(Vec<u8>, u32, u32), String> {
    if depth(svg) > MAX_DEPTH { return Err("the SVG's elements lie too deep in each other".into()) }
    if shows_text(svg) { return Err("the SVG has text that needs fonts".into()) }
    // only pictures inside the SVG itself (KiCad writes PNG data): a name in <image href> never opens a file
    let refused = Arc::new(AtomicBool::new(false));
    let no = refused.clone();
    let opt = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(move |_, data, _| {
                let fits = super::vrender::png_dimensions(&data).is_some_and(|(w, h)| w as u64 * h as u64 <= MAX_PIXELS);
                if fits { return Some(usvg::ImageKind::PNG(data)) }
                no.store(true, Ordering::Relaxed);
                None
            }),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(svg, &opt).map_err(|e| e.to_string())?;
    if refused.load(Ordering::Relaxed) { return Err("a picture in the SVG is not a PNG, or too large".into()) }
    let size = tree.size();
    // whole rows only: a last row the picture covers in part would be see-through
    let scale = px_w as f32 / size.width();
    let h = (size.height() as f64 * scale as f64 + 0.01).floor().max(1.0);
    if px_w == 0 || !h.is_finite() || px_w as f64 * h > MAX_PIXELS as f64 { return Err(format!("{px_w} x {h} pixels is too large")) }
    let h = h as u32;
    let mut pix = tiny_skia::Pixmap::new(px_w, h).ok_or("no room for the picture")?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pix.as_mut());
    if pix.pixels().iter().all(|p| p.alpha() == 0) { return Err("the picture came out empty".into()) }
    Ok((encode(&pix)?, px_w, h))
}

/// How deep the elements lie in each other, from the tags alone.
fn depth(svg: &str) -> usize {
    let (mut now, mut most) = (0usize, 0);
    for tag in svg.split('<').skip(1) {
        match tag.as_bytes().first() {
            Some(b'/') => now = now.saturating_sub(1),
            Some(b'!' | b'?') | None => {}
            _ if tag.split('>').next().unwrap_or("").ends_with('/') => {}
            _ => { now += 1; most = most.max(now) }
        }
    }
    most
}

/// Whether a `<text>` is drawn. KiCad draws its text as paths, in every font, and adds each string as a `<text opacity="0">` to search for.
fn shows_text(svg: &str) -> bool {
    svg.match_indices("<text").any(|(i, _)| !svg[i..].split('>').next().unwrap_or("").split_ascii_whitespace().any(|a| a == "opacity=\"0\""))
}

/// Rows without a filter: flat line art packs smallest so. RGB when nothing shows through, as Cairo writes it.
fn encode(pix: &tiny_skia::Pixmap) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let solid = pix.pixels().iter().all(|p| p.alpha() == 255);
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let mut row = Vec::with_capacity(pix.width() as usize * 4 + 1);
    for line in pix.pixels().chunks_exact(pix.width() as usize) {
        row.clear();
        row.push(0);
        for p in line {
            let c = p.demultiply();
            row.extend_from_slice(&[c.red(), c.green(), c.blue()]);
            if !solid { row.push(c.alpha()) }
        }
        z.write_all(&row).map_err(|e| e.to_string())?;
    }
    let data = z.finish().map_err(|e| e.to_string())?;
    let mut head = [pix.width().to_be_bytes(), pix.height().to_be_bytes()].concat();
    head.extend([8, if solid { 2 } else { 6 }, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, body) in [(b"IHDR", &head[..]), (b"IDAT", &data[..]), (b"IEND", &[][..])] {
        let from = out.len() + 4;
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(kind);
        out.extend(body);
        let crc = crc32fast::hash(&out[from..]);
        out.extend(crc.to_be_bytes());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(inner: &str) -> String {
        format!("<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"20mm\" height=\"10mm\" viewBox=\"0 0 20 10\">{inner}</svg>")
    }
    fn pixels(png: &[u8]) -> tiny_skia::Pixmap { tiny_skia::Pixmap::decode_png(png).unwrap() }
    fn data_url(png: &[u8]) -> String { use base64::Engine as _; format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png)) }

    #[test]
    fn draws_at_the_asked_width_and_keeps_see_through_parts() {
        let (png, w, h) = super::png(&svg("<rect width=\"20\" height=\"10\" fill=\"#112233\"/>"), 400).unwrap();
        assert_eq!((w, h, super::super::vrender::png_dimensions(&png)), (400, 200, Some((400, 200))));
        assert_eq!(png[25], 2, "a solid picture is written as RGB");
        let c = pixels(&png).pixel(399, 199).unwrap();
        assert_eq!((c.red(), c.green(), c.blue(), c.alpha()), (0x11, 0x22, 0x33, 255));
        let (png, ..) = super::png(&svg("<rect width=\"10\" height=\"10\" fill=\"#112233\"/>"), 400).unwrap();
        assert_eq!((pixels(&png).pixel(10, 10).unwrap().alpha(), pixels(&png).pixel(390, 10).unwrap().alpha()), (255, 0));
    }

    #[test]
    fn a_placed_picture_is_drawn_and_a_named_file_is_never_opened() {
        let (red, ..) = super::png(&svg("<rect width=\"20\" height=\"10\" fill=\"#ff0000\"/>"), 200).unwrap();
        let back = "<rect width=\"20\" height=\"10\" fill=\"#ffffff\"/>";
        let image = |href: &str| svg(&format!("{back}<image x=\"0\" y=\"0\" width=\"20\" height=\"10\" xlink:href=\"{href}\"/>"));
        let mid = |s: &str| { let c = pixels(&super::png(s, 200).unwrap().0).pixel(100, 50).unwrap(); (c.red(), c.green(), c.blue()) };
        assert_eq!(mid(&image(&data_url(&red))), (255, 0, 0));
        let dir = crate::plat::tmp::dir("svgpic");
        let file = dir.join("red.png");
        std::fs::write(&file, &red).unwrap();
        assert_eq!(mid(&image(&file.to_string_lossy())), (255, 255, 255), "a file named in the SVG was opened");
    }

    #[test]
    fn what_it_cannot_draw_right_is_left_to_the_converters() {
        let full = "<rect width=\"20\" height=\"10\"/>";
        assert!(super::png(&svg(&format!("{full}<text x=\"1\"\ny=\"2\" opacity=\"0\" stroke-opacity=\"0\">R1</text>")), 200).is_ok(), "KiCad's own hidden text");
        assert!(super::png(&svg(&format!("{full}<text x=\"1\" y=\"2\" stroke-opacity=\"0\">R1</text>")), 200).unwrap_err().contains("text"));
        assert!(super::png(&svg(""), 200).unwrap_err().contains("empty"));
        assert!(super::png("not an svg", 200).is_err());
        let tall = svg(full).replace("0 0 20 10", "0 0 1 500").replace("20mm", "1mm").replace("10mm", "500mm");
        assert!(super::png(&tall, 3200).unwrap_err().contains("too large"));
        // a placed picture that says it is 100000 x 100000, and one that is no PNG
        let mut big = super::png(&svg(full), 200).unwrap().0;
        big[16..24].copy_from_slice(&[0, 1, 0x86, 0xa0, 0, 1, 0x86, 0xa0]);
        for href in [data_url(&big), "data:image/gif;base64,R0lGODlhAQABAAAAACw=".to_string()] {
            assert!(super::png(&svg(&format!("{full}<image width=\"20\" height=\"10\" xlink:href=\"{href}\"/>")), 200).unwrap_err().contains("PNG"));
        }
    }

    #[test]
    fn deep_nesting_does_not_end_the_hub() {
        // the deepest it draws, and deeper, on the stack a blocking thread of the hub has
        for (levels, drawn) in [(MAX_DEPTH - 1, true), (MAX_DEPTH, false), (5000, false)] {
            let s = svg(&format!("{}<rect width=\"20\" height=\"10\"/>{}", "<g opacity=\"0.999\">".repeat(levels), "</g>".repeat(levels)));
            let ok = std::thread::Builder::new().stack_size(2 << 20).spawn(move || super::png(&s, 200).is_ok()).unwrap().join().unwrap();
            assert_eq!(ok, drawn, "{levels} levels");
        }
    }
}
