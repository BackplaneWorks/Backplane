//! Images in messages: fetched once from the hub (`/message-image?entry=&path=` for a reply's images, the hub's
//! `url` for attachments), kept bounded, and drawn when they arrive. The fetch runs on a thread of its own; the
//! window repaints while any is loading (glue.rs). The credential travels in `Authorization: Bearer` and is never logged.
use super::attach::Target;
use gpui::{actions, prelude::*, *};
use std::{collections::{HashMap, VecDeque}, io::{Read, Write}, sync::{mpsc, Arc, Condvar, Mutex}, time::{Duration, Instant}};

pub const MAX_BYTES: usize = 24 << 20;
/// What the cache may hold, counted as drawn (width x height x 4: GPUI keeps each image decoded, and again in its texture atlas), and how
/// many fetches run at once.
pub const CACHE_BYTES: usize = 4 << 20;
pub const WORKERS: usize = 4;

#[derive(Clone, Default)]
pub enum Slot { #[default] Loading, Ready(Arc<Image>), Failed,
    /// the hub knows the path from the message, but the picture is not written yet (docs/message-images.md): asked for again while it is in view
    Pending }

struct Job {
    key: String,
    target: Target,
    // Usually the key is the URL itself. A PDF uses a connection-local key.
    url: Option<String>,
    /// a thread's picture: its file is kept on disk (picdisk.rs), and in memory a copy no larger than this box (`State::shown_box`)
    keep: Option<(u32, u32)>,
}
impl Job {
    fn url(&self) -> &str { self.url.as_deref().unwrap_or(&self.key) }
}

/// `made_for`: the box a thread's picture was made to fit (`Job::keep`).
#[derive(Default)]
struct Entry { slot: Slot, used: u64, bytes: usize, made_for: Option<(u32, u32)>,
    /// `Slot::Pending`: how often it was asked for, and when to ask again (None while a fetch is out)
    tries: u32, again: Option<Instant> }
#[derive(Default)]
struct State { items: HashMap<String, Entry>, queue: VecDeque<Job>, workers: usize, tick: u64, done: u64, retired: Vec<Arc<Image>>, decoded: HashMap<String, Arc<RenderImage>>, retired_decoded: Vec<Arc<RenderImage>>,
    /// the pictures kept smaller than they came (`shrink`), with their own size: zoom and Save image as fetch those again whole
    shrunk: HashMap<String, (u32, u32)>,
    /// the display's scale factor (0: not told yet, taken as 1)
    scale: f32,
    /// jobs queued or at work
    jobs: usize,
    /// the next frame draws every part of the window again (`every_part`)
    every: bool,
    /// asked for since the poll last looked (`looked`): one that is here before the poll starts is drawn all the same
    asked: bool }

impl State {
    /// The most pixels a thread draws a picture with: its largest box there at this display's scale.
    fn shown_box(&self) -> (u32, u32) {
        let k = self.scale.max(1.);
        ((super::timeline::CHAT_IMG_MAX_W * k).ceil() as u32, (super::timeline::CHAT_IMG_MAX_H * k).ceil() as u32)
    }
    /// Retire the least recently drawn images until the cache is within `budget` bytes, but none that is in view: `tick` counts the frames that draw
    /// every part, so a picture not asked for since the one before the last began was left out of a whole one (the last may still be at it).
    /// One pass: the total is summed once and the candidates sorted once (it was summed and searched again for every image let go).
    fn evict(&mut self, budget: usize) {
        let mut total = self.items.values().fold(0usize, |a, e| a.saturating_add(e.bytes));
        if total <= budget { return }
        let tick = self.tick;
        let mut old: Vec<(u64, String, usize)> = self.items.iter().filter(|(_, e)| e.used + 1 < tick && e.bytes > 0).map(|(k, e)| (e.used, k.clone(), e.bytes)).collect();
        old.sort_unstable();
        for (_, k, bytes) in old {
            if total <= budget { break }
            total = total.saturating_sub(bytes);
            if let Some(Entry { slot: Slot::Ready(i), .. }) = self.items.remove(&k) { self.retired.push(i); }
            if let Some(r) = self.decoded.remove(&k) { self.retired_decoded.push(r); }
            self.shrunk.remove(&k);
        }
    }
}

/// Shared by the render and the fetch workers.
#[derive(Clone, Default)]
pub struct Images { s: Arc<(Mutex<State>, Condvar)>,
    /// opened by the first picture kept; only the fetch and upload threads touch it
    disk: Arc<Mutex<Option<super::picdisk::Disk>>>,
    /// uploaded pictures no message has shown yet, by their name on disk
    sent: Arc<Mutex<HashMap<String, Held>>> }

/// The image format by its first bytes; None for anything else (a hub error page is not an image).
pub fn sniff(b: &[u8]) -> Option<ImageFormat> {
    if b.starts_with(&[0x89, b'P', b'N', b'G']) { Some(ImageFormat::Png) }
    else if b.starts_with(&[0xFF, 0xD8, 0xFF]) { Some(ImageFormat::Jpeg) }
    /* i18n-ok: file signatures and an HTTP request */ else if b.starts_with(b"GIF8") { Some(ImageFormat::Gif) }
    /* i18n-ok: file signatures and an HTTP request */ else if b.len() > 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" { Some(ImageFormat::Webp) }
    else if is_svg(b) { Some(ImageFormat::Svg) }
    else { None }
}

/// An SVG document by its start (a README's badges are SVG): an XML prolog, comment or doctype may come before the `<svg`.
fn is_svg(b: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&b[..b.len().min(1024)]).to_ascii_lowercase();
    let t = head.trim_start_matches('\u{feff}').trim_start();
    /* i18n-ok: file signatures */ (t.starts_with("<svg") || t.starts_with("<?xml") || t.starts_with("<!--") || t.starts_with("<!doctype svg")) && t.contains("<svg")
}
/// The largest side an SVG may say it has and still be given a size (layout reserves a box of it).
const SVG_MAX_SIDE: f32 = 1_000_000.;
/// An SVG's size: its `width` and `height` in pixels, else its viewBox's.
fn svg_dims(b: &[u8]) -> Option<(u32, u32)> {
    let head = String::from_utf8_lossy(&b[..b.len().min(4096)]).into_owned();
    let tag = &head[head.find("<svg")?..]; let tag = &tag[..tag.find('>')?];
    let attr = |name: &str| -> Option<String> {
        let mut at = 0;
        while let Some(i) = tag[at..].find(name) { let i = at + i; let before = tag[..i].chars().last().map_or(false, |c| c.is_whitespace()); let rest = tag[i + name.len()..].trim_start();
            if before && rest.starts_with('=') { let rest = rest[1..].trim_start(); let q = rest.chars().next()?; if q == '"' || q == '\'' { return rest[1..].split(q).next().map(String::from) } } at = i + name.len(); }
        None
    };
    let num = |v: Option<String>| v.and_then(|v| { let v = v.trim().trim_end_matches("px"); v.parse::<f32>().ok() }).filter(|x| x.is_finite() && *x > 0.);
    let (w, h) = (num(attr("width")), num(attr("height")));
    let vb: Vec<f32> = attr("viewBox").map(|v| v.split([' ', ',']).filter_map(|x| x.parse().ok()).collect()).unwrap_or_default();
    let vb = match vb.as_slice() { [_, _, vw, vh] if vw.is_finite() && vh.is_finite() && *vw > 0. && *vh > 0. => Some((*vw, *vh)), _ => None };
    let (w, h) = match (w, h, vb) { (Some(w), Some(h), _) => (w, h), (Some(w), None, Some((vw, vh))) => (w, w * vh / vw), (None, Some(h), Some((vw, vh))) => (h * vw / vh, h), (None, None, Some((vw, vh))) => (vw, vh), _ => return None };
    // a zero-wide viewBox or an absurd width gives infinity, which `as u32` would keep as 4,294,967,295 px: no size rather than that one
    (w.is_finite() && h.is_finite() && w >= 1. && h >= 1. && w <= SVG_MAX_SIDE && h <= SVG_MAX_SIDE).then(|| (w.round() as u32, h.round() as u32))
}

/// A GET request for a path on the hub, carrying the credential in `Authorization: Bearer` (except `/s/` shares, which carry their own token).
pub fn request(t: &Target, url: &str) -> String { request_unless(t, url, None) }
/// `request`, answered 304 without the bytes when they still have this SHA-256 (a hub from before that sends them).
fn request_unless(t: &Target, url: &str, sha: Option<&str>) -> String {
    let auth = if url.starts_with("/s/") || t.token.is_empty() {
        String::new()
    } else {
        /* i18n-ok: HTTP auth header */ format!("Authorization: Bearer {}\r\n", t.token)
    };
    /* i18n-ok: an HTTP header */ let same = sha.map_or_else(String::new, |h| format!("If-None-Match: \"{h}\"\r\n"));
    /* i18n-ok: file signatures and an HTTP request */ format!("GET {url} HTTP/1.1\r\nHost: {}\r\n{auth}{same}Connection: close\r\n\r\n", t.addr)
}

/// Split an HTTP response into (status, body); None when it is not a complete head.
pub fn split(resp: &[u8]) -> Option<(u16, &[u8])> {
    let at = resp.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&resp[..at]).ok()?;
    let status = head.split_whitespace().nth(1)?.parse().ok()?;
    Some((status, &resp[at + 4..]))
}

/// The longest side an image is kept at. Messages show pictures a few hundred pixels wide (the lightbox at most the window), and GPUI keeps
/// each one decoded at full size and again in its texture atlas: the person's 3,800 x 2,500 screenshots cost 37 MB each, twice.
pub const MAX_SIDE: u32 = 2048;
/// `shrink` to a longest side of `side`.
#[cfg(test)]
pub fn shrink_to(img: Arc<Image>, side: u32) -> Arc<Image> {
    shrink_and_decode(img, side).0
}
/// Decode and resize once when larger than `side`, returning both the kept `Arc<Image>` and its BGRA `RenderImage`
/// without a redundant second PNG decode.
pub fn shrink_and_decode(img: Arc<Image>, side: u32) -> (Arc<Image>, Option<Arc<RenderImage>>) {
    let Some((w, h)) = dims(&img.bytes) else {
        let painted = decode(&img);
        return (img, painted);
    };
    if w.max(h) <= side || !matches!(img.format, ImageFormat::Png | ImageFormat::Jpeg) {
        let painted = decode(&img);
        return (img, painted);
    }
    let Ok(full) = image::load_from_memory(&img.bytes) else { return (img, None) };
    let (small, painted) = shrink_decoded(full, side);
    (small.unwrap_or(img), Some(painted))
}
/// `shrink_and_decode` for a picture decoded already.
fn shrink_decoded(full: image::DynamicImage, side: u32) -> (Option<Arc<Image>>, Arc<RenderImage>) {
    let mut small = smaller(full, side);
    let mut out = Vec::new();
    let enc = image::codecs::png::PngEncoder::new_with_quality(&mut out, image::codecs::png::CompressionType::Fast, image::codecs::png::FilterType::Adaptive);
    use image::ImageEncoder;
    let shrunk = if enc.write_image(small.as_raw(), small.width(), small.height(), image::ExtendedColorType::Rgba8).is_ok() {
        Some(Arc::new(Image::from_bytes(ImageFormat::Png, out)))
    } else {
        None
    };
    for px in small.chunks_exact_mut(4) { px.swap(0, 2); }
    (shrunk, Arc::new(RenderImage::new(vec![image::Frame::new(small)])))
}
/// `full` with a longest side of `side`, by the image crate's CatmullRom filter (small text stays readable) at about a tenth of its time:
/// whole rows are summed first, which the compiler turns into vector code.
fn smaller(full: image::DynamicImage, side: u32) -> image::RgbaImage {
    let (w, h) = (full.width() as usize, full.height() as usize);
    let k = side as f64 / w.max(h) as f64;
    let (nw, nh) = (((w as f64 * k).round() as usize).max(1), ((h as f64 * k).round() as usize).max(1));
    let (n, px) = match full { image::DynamicImage::ImageRgb8(i) => (3, i.into_raw()), other => (4, other.into_rgba8().into_raw()) };
    // for each place in the result: the first place it takes from, and how much of each from there on
    let taps = |from: usize, to: usize| -> Vec<(usize, Vec<f32>)> {
        let r = (from as f32 / to as f32).max(1.);
        (0..to).map(|i| {
            let mid = (i as f32 + 0.5) * from as f32 / to as f32;
            let (lo, hi) = (((mid - 2. * r).floor().max(0.)) as usize, ((mid + 2. * r).ceil() as usize).min(from));
            let mut of: Vec<f32> = (lo..hi).map(|x| { let d = ((x as f32 + 0.5 - mid) / r).abs();
                if d < 1. { 1.5 * d * d * d - 2.5 * d * d + 1. } else if d < 2. { -0.5 * d * d * d + 2.5 * d * d - 4. * d + 2. } else { 0. } }).collect();
            let sum: f32 = of.iter().sum(); for v in &mut of { *v /= sum; }
            (lo, of)
        }).collect()
    };
    let (rows, cols) = (taps(h, nh), taps(w, nw));
    let mut out = Vec::with_capacity(nw * nh * 4);
    let mut line = vec![0f32; w * n];
    for (top, of) in &rows {
        line.fill(0.);
        for (y, k) in of.iter().enumerate() {
            let row = &px[(top + y) * w * n..][..w * n];
            for (sum, v) in line.iter_mut().zip(row) { *sum += *k * *v as f32; }
        }
        for (left, of) in &cols {
            let mut p = [0f32, 0., 0., if n == 3 { 255. } else { 0. }];
            for (px, k) in line[left * n..].chunks_exact(n).zip(of) { for (sum, v) in p.iter_mut().zip(px) { *sum += k * v; } }
            out.extend(p.map(|v| (v + 0.5) as u8));
        }
    }
    image::RgbaImage::from_raw(nw as u32, nh as u32, out).unwrap_or_default()
}
/// Decode an image for painting, resizing directly to `side` without re-encoding to PNG first.
pub fn decode_capped(img: &Image, side: u32) -> Option<Arc<RenderImage>> {
    if img.format == ImageFormat::Svg { return svg_raster(&img.bytes) }
    if img.format == ImageFormat::Gif { return decode_gif(&img.bytes) }
    let format = match img.format { ImageFormat::Png => image::ImageFormat::Png, ImageFormat::Jpeg => image::ImageFormat::Jpeg, _ => return None };
    let decoded = image::load_from_memory_with_format(&img.bytes, format).ok()?;
    let mut buf = if decoded.width().max(decoded.height()) > side {
        decoded.resize(side, side, image::imageops::FilterType::Triangle).into_rgba8()
    } else {
        decoded.into_rgba8()
    };
    for px in buf.chunks_exact_mut(4) { px.swap(0, 2); }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}
/// Bounds for decoding an animated GIF on the fetch thread so a huge GIF cannot exhaust memory.
pub const MAX_GIF_FRAMES: usize = 300;
pub const MAX_GIF_BYTES: usize = 64 << 20;
/// Browsers clamp GIF frame delays below 20 ms (including 0 ms) to 100 ms so animations do not spin at max FPS.
pub const MIN_GIF_DELAY_MS: u32 = 20;
pub const DEFAULT_GIF_DELAY_MS: u32 = 100;

/// Decode a GIF's frames (BGRA) with sanitized delays so GPUI's `img` element animates them without stalling or spinning.
pub fn decode_gif(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    use image::AnimationDecoder;
    let dec = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let mut frames = Vec::new();
    let mut total_bytes = 0usize;
    for item in dec.into_frames().take(MAX_GIF_FRAMES) {
        let frame = item.ok()?;
        let (left, top, raw_delay) = (frame.left(), frame.top(), frame.delay());
        let (num, den) = raw_delay.numer_denom_ms();
        let delay = if den == 0 || num / den < MIN_GIF_DELAY_MS {
            image::Delay::from_numer_denom_ms(DEFAULT_GIF_DELAY_MS, 1)
        } else {
            raw_delay
        };
        let mut buf = frame.into_buffer();
        let frame_bytes = buf.as_raw().len();
        if !frames.is_empty() && total_bytes.saturating_add(frame_bytes) > MAX_GIF_BYTES { break; }
        total_bytes = total_bytes.saturating_add(frame_bytes);
        for px in buf.chunks_exact_mut(4) { px.swap(0, 2); }
        frames.push(image::Frame::from_parts(buf, left, top, delay));
    }
    if frames.is_empty() { return None; }
    Some(Arc::new(RenderImage::new(frames)))
}

/// The picture decoded here, on the fetch thread, as GPUI paints it (BGRA). Handed to `img` as a RenderImage it is drawn in the first frame
/// it is on; as an Image, GPUI decodes it on its own executor and draws an empty box until that ends: a reply's pictures showed as blank boxes
/// for a few frames each time they came on screen (Nov 10). None for a format this build does not decode (GPUI decodes those as before).
pub fn decode(img: &Image) -> Option<Arc<RenderImage>> {
    if img.format == ImageFormat::Svg { return svg_raster(&img.bytes) }
    if img.format == ImageFormat::Gif { return decode_gif(&img.bytes) }
    let format = match img.format { ImageFormat::Png => image::ImageFormat::Png, ImageFormat::Jpeg => image::ImageFormat::Jpeg, _ => return None };
    let mut buf = image::load_from_memory_with_format(&img.bytes, format).ok()?.into_rgba8();
    for px in buf.chunks_exact_mut(4) { px.swap(0, 2); }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}
/// How much finer than its own size an SVG is drawn: sharp on a high-density screen (the box it is drawn in stays its own size).
pub const SVG_SCALE: f32 = 2.;
/// An SVG drawn to pixels as GPUI paints them (BGRA, straight alpha), its text in the system's fonts. GPUI's own drawing of an SVG image
/// gives its red and blue swapped (a blue badge came out orange) and at one pixel a point.
pub fn svg_raster(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    use resvg::{tiny_skia, usvg};
    static FONTS: std::sync::LazyLock<Arc<usvg::fontdb::Database>> = std::sync::LazyLock::new(|| { let mut db = usvg::fontdb::Database::new(); db.load_system_fonts(); Arc::new(db) });
    let opt = usvg::Options { fontdb: FONTS.clone(), ..Default::default() };
    let tree = usvg::Tree::from_data(bytes, &opt).ok()?;
    let size = tree.size();
    if !size.width().is_finite() || !size.height().is_finite() || size.width() <= 0. || size.height() <= 0. { return None; }
    let k = SVG_SCALE.min(4096. / size.width().max(size.height()).max(1.));
    let (w, h) = ((size.width() * k).ceil().max(1.) as u32, (size.height() * k).ceil().max(1.) as u32);
    painted(&tree, tiny_skia::Transform::from_scale(k, k), w, h)
}
/// A picture without words (a logo) drawn to exactly `side` x `side` pixels, its own shape kept and centered: one pixel of it for one of the screen's.
pub fn svg_square(bytes: &[u8], side: u32) -> Option<Arc<RenderImage>> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default()).ok()?;
    let (w, h, s) = (tree.size().width(), tree.size().height(), side as f32);
    let k = s / w.max(h);
    painted(&tree, tiny_skia::Transform::from_row(k, 0., 0., k, (s - w * k) / 2., (s - h * k) / 2.), side, side)
}
fn painted(tree: &resvg::usvg::Tree, at: resvg::tiny_skia::Transform, w: u32, h: u32) -> Option<Arc<RenderImage>> {
    let mut pix = resvg::tiny_skia::Pixmap::new(w, h)?;
    resvg::render(tree, at, &mut pix.as_mut());
    let cap = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    let mut buf = Vec::with_capacity(cap);
    for p in pix.pixels() { let c = p.demultiply(); buf.extend_from_slice(&[c.blue(), c.green(), c.red(), c.alpha()]); }
    let frame = image::RgbaImage::from_raw(w, h, buf)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(frame)])))
}
fn fetch(t: &Target, url: &str) -> Result<Arc<Image>, Missed> {
    match ask(t, url, None)? { Answer::Came(img, _) => Ok(img), Answer::Same => Err(Missed::Gone) }
}
/// Why no picture came: `Later`, the hub says it is not written yet; `Gone`, anything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Missed { Later, Gone }
/// How long until a picture that is not written yet is asked for again: 2 s at first, twice as long each fourth time, 15 s at most.
fn again_in(tries: u32) -> Duration { Duration::from_secs((2u64 << (tries / 4).min(3)).min(15)) }
/// The hub's word that a picture is still to be written (host files/imgroutes.rs).
fn says_pending(head: &[u8]) -> bool {
    /* i18n-ok: an HTTP header */ String::from_utf8_lossy(head).lines().filter_map(|l| l.split_once(':')).any(|(k, v)| k.eq_ignore_ascii_case("x-backplane-image") && v.trim().eq_ignore_ascii_case("pending"))
}
/// `Came`: the picture, and whether every byte the hub announced arrived. `Same`: it still has the SHA-256 asked with.
enum Answer { Came(Arc<Image>, bool), Same }
fn ask(t: &Target, url: &str, sha: Option<&str>) -> Result<Answer, Missed> {
    let gone = |_| Missed::Gone;
    let mut s = t.stream().map_err(|_| Missed::Gone)?; s.set_timeouts(Duration::from_secs(30)).map_err(|_| Missed::Gone)?;
    s.write_all(request_unless(t, url, sha).as_bytes()).map_err(gone)?;
    let mut buf = Vec::new(); s.take((MAX_BYTES + 8192) as u64).read_to_end(&mut buf).map_err(gone)?;
    let (status, body) = split(&buf).ok_or(Missed::Gone)?;
    if status == 304 && sha.is_some() { return Ok(Answer::Same) }
    if status != 200 || body.len() > MAX_BYTES { return Err(if says_pending(&buf[..buf.len() - body.len()]) { Missed::Later } else { Missed::Gone }) }
    let format = sniff(body).ok_or(Missed::Gone)?;
    let whole = announced(&buf[..buf.len() - body.len()]) == Some(body.len());
    let off = body.as_ptr() as usize - buf.as_ptr() as usize;
    let len = body.len();
    buf.copy_within(off.., 0);
    buf.truncate(len);
    Ok(Answer::Came(Arc::new(Image::from_bytes(format, buf)), whole))
}
/// The Content-Length of a reply's head.
fn announced(head: &[u8]) -> Option<usize> {
    /* i18n-ok: an HTTP header */ std::str::from_utf8(head).ok()?.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case("content-length"))?.1.trim().parse().ok()
}
/// A URL whose picture never changes: a message's picture (the hub's copy from when the message came, host files/mimg.rs) and a blob, named by its hash.
fn fixed(url: &str) -> bool { url.starts_with("/message-image?") || url.starts_with("/blob/") }
/// Where the hub serves an uploaded file, spelled as it spells it (host present/thread.rs `chip`). Spelled otherwise by some hub, its picture is
/// only fetched.
pub(super) fn uploaded_url(path: &str) -> String {
    /* i18n-ok: a URL */ format!("/img?path={}", path.bytes().map(|b| if b.is_ascii_alphanumeric() || b"/.-_".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>())
}
fn small_key(key: &str, most: (u32, u32)) -> String { format!("{key}#{}x{}", most.0, most.1) }
/// A thread of the window's own makes pictures: the poll draws them as it does those the hub sends. Dropped, it ends.
pub struct Making(Images);
impl Making {
    /// One can be drawn.
    pub fn made(&self) { if let Ok(mut st) = self.0.s.0.lock() { st.done += 1; } }
}
impl Drop for Making {
    fn drop(&mut self) { if let Ok(mut st) = self.0.s.0.lock() { st.jobs = st.jobs.saturating_sub(1); st.done += 1; } }
}
/// A picture this window uploads, kept on disk with the copy a thread shows until the hub says where it is (`uploaded`).
/// `kept`: it ends when both are written.
pub struct Held { key: String, most: (u32, u32), kept: mpsc::Receiver<()> }
/// The name a thread's picture has in the cache: beside the whole one of the same URL, which a file's viewer or a document shows.
pub fn shown_key(url: &str) -> String { format!("{url}#shown") }
/// The longest side of a `w` x `h` picture made to fit `most`.
fn side_in((w, h): (u32, u32), most: (u32, u32)) -> u32 {
    let (w, h) = fit(w, h, most.0 as f32, most.1 as f32);
    ((w.max(h) - 0.01).ceil() as u32).clamp(1, MAX_SIDE)
}
/// A picture as the cache keeps it: the copy in hand, it decoded, and its own size when the copy was made smaller.
type Made = (Arc<Image>, Option<Arc<RenderImage>>, Option<(u32, u32)>);
fn make(came: Arc<Image>, side: u32) -> Made {
    let (img, painted) = shrink_and_decode(came.clone(), side);
    let from = if Arc::ptr_eq(&came, &img) { None } else { dims(&came.bytes) };
    (img, painted, from)
}
/// A smaller copy on disk: the SHA-256 of the file it was made from, that file's own size, the copy (PNG).
fn pack(sha: &str, (w, h): (u32, u32), small: &[u8]) -> Vec<u8> { [sha.as_bytes(), &w.to_le_bytes(), &h.to_le_bytes(), small].concat() }
fn unpack(b: Vec<u8>) -> Option<(String, Made)> {
    let sha = std::str::from_utf8(b.get(..64)?).ok()?.to_string();
    let n = |i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let from = (n(64)?, n(68)?);
    let img = Arc::new(Image::from_bytes(ImageFormat::Png, b[72..].to_vec()));
    let painted = decode(&img)?;
    Some((sha, (img, Some(painted), Some(from))))
}
fn sha256(b: &[u8]) -> String { ring::digest::digest(&ring::digest::SHA256, b).as_ref().iter().map(|x| format!("{x:02x}")).collect() }

/// Pixel size of an image from its header: PNG's IHDR, a JPEG's start-of-frame, a GIF's screen, WebP's VP8/VP8L/VP8X chunk.
pub fn dims(b: &[u8]) -> Option<(u32, u32)> {
    let be = |i: usize| b.get(i..i + 4).map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]));
    let le16 = |i: usize| b.get(i..i + 2).map(|x| u16::from_le_bytes([x[0], x[1]]) as u32);
    let r = if b.starts_with(&[0x89, b'P', b'N', b'G']) { (be(16)?, be(20)?) }
    /* i18n-ok: file signatures and an HTTP request */ else if b.starts_with(b"GIF8") { (le16(6)?, le16(8)?) }
    else if b.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2;
        loop {
            while *b.get(i)? != 0xFF { i += 1; }
            while *b.get(i)? == 0xFF { i += 1; }
            let m = *b.get(i)?; i += 1;
            if (0xC0..=0xCF).contains(&m) && !matches!(m, 0xC4 | 0xC8 | 0xCC) { let h = ((*b.get(i + 3)? as u32) << 8) | *b.get(i + 4)? as u32; let w = ((*b.get(i + 5)? as u32) << 8) | *b.get(i + 6)? as u32; break (w, h); }
            if m == 0xD8 || m == 0x01 || (0xD0..=0xD7).contains(&m) { continue; }
            if m == 0xD9 || m == 0xDA { return None; }
            let len = ((*b.get(i)? as usize) << 8) | *b.get(i + 1)? as usize;
            if len < 2 { return None; }
            i = i.checked_add(len)?;
        }
    }
    /* i18n-ok: file signatures and an HTTP request */ else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        match b.get(12..16)? {
            b"VP8X" => { let g = |i: usize| -> Option<u32> { Some(*b.get(i)? as u32 | (*b.get(i + 1)? as u32) << 8 | (*b.get(i + 2)? as u32) << 16) }; (g(24)? + 1, g(27)? + 1) }
            b"VP8L" => { let v = u32::from_le_bytes(b.get(21..25)?.try_into().ok()?); ((v & 0x3FFF) + 1, ((v >> 14) & 0x3FFF) + 1) }
            _ => (le16(26)? & 0x3FFF, le16(28)? & 0x3FFF),
        }
    } else if is_svg(b) { svg_dims(b)? } else { return None };
    if r.0 == 0 || r.1 == 0 { None } else { Some(r) }
}

/// The size a picture is drawn at: its own pixels, shrunk to fit `max_w` x `max_h` with its aspect kept, never enlarged. Layout reserves exactly this box.
pub fn fit(w: u32, h: u32, max_w: f32, max_h: f32) -> (f32, f32) {
    let (w, h) = (w as f32, h as f32); let k = (max_w / w).min(max_h / h).min(1.0); ((w * k).max(1.0), (h * k).max(1.0))
}

/// Estimated decoded memory footprint (BGRA pixels x frames) using saturating math so crafted headers cannot overflow.
fn decoded_bytes(img: &Image, frames: usize) -> usize {
    dims(&img.bytes).map_or_else(
        || img.bytes.len().saturating_mul(4),
        |(w, h)| (w as usize).saturating_mul(h as usize).saturating_mul(4).saturating_mul(frames),
    )
}

/// Only a path on the hub, no whitespace or control characters (nothing that could add to the request line).
pub fn safe_url(url: &str) -> bool { url.starts_with('/') && !url.starts_with("//") && !url.chars().any(|c| c.is_whitespace() || c.is_control()) }

impl Images {
    /// The cache lets go of a picture.
    #[cfg(all(test, not(windows)))]
    pub(crate) fn retire(&self, r: Arc<RenderImage>) { self.s.0.lock().unwrap().retired_decoded.push(r); }
    #[cfg(all(test, not(windows)))]
    pub(crate) fn retired(&self) -> usize { self.s.0.lock().unwrap().retired_decoded.len() }

    /// Record the real fetch queue without starting workers or opening sockets.
    #[cfg(test)]
    pub(super) fn recording() -> Self {
        let images = Self::default();
        images.s.0.lock().unwrap().workers = WORKERS;
        images
    }

    #[cfg(all(test, not(windows)))]
    pub(crate) fn whole_frames(&self) -> u64 { self.s.0.lock().unwrap().tick }
    #[cfg(test)]
    pub(super) fn queued(&self) -> Vec<(String, String)> {
        self.s.0.lock().unwrap().queue.iter().map(|job| (job.target.base(), job.url().to_string())).collect()
    }

    /// A new frame. One that some part of the window asked for (a caret, a cat, a hover) reuses the others, which then ask for no picture though theirs
    /// are in view: only a frame that draws every part counts, and what was over the byte cap and is out of view goes.
    pub fn frame(&self) { if let Ok(mut st) = self.s.0.lock() { if std::mem::take(&mut st.every) { st.tick += 1; st.evict(CACHE_BYTES); } } }
    /// Every part of the window is drawn again in the next frame (part.rs).
    pub fn every_part(&self) { if let Ok(mut st) = self.s.0.lock() { st.every = true; } }

    /// The previous thread's last paint is no longer the current frame.
    /// Leave the next render to retire GPUI assets even if no fetch is running.
    pub fn leave_thread(&self) {
        if let Ok(mut st) = self.s.0.lock() {
            st.tick += 2;
            st.evict(1 << 20);
        }
    }
    /// The display's scale factor, told each frame: a thread's pictures made for another one are made again as they are drawn.
    pub fn set_scale(&self, scale: f32) { if let Ok(mut st) = self.s.0.lock() { st.scale = scale; } }
    /// The image for `url` if it has arrived; the first ask queues the fetch. A failed one stays failed until `retry`.
    pub fn get(&self, t: Option<&Target>, url: &str) -> Slot { self.get_as(t, url, url) }
    /// `get` for a thread's picture, which scrolls out of view and back: its file is kept on disk and not downloaded again while it is the same,
    /// and in memory only a copy of the size it is shown at, named `shown_key(url)` here (`decoded`, `shrunk`).
    pub fn get_kept(&self, t: Option<&Target>, url: &str) -> Slot { self.want(t, &shown_key(url), url, true) }

    pub(super) fn get_as(&self, t: Option<&Target>, key: &str, url: &str) -> Slot { self.want(t, key, url, false) }
    fn want(&self, t: Option<&Target>, key: &str, url: &str, keep: bool) -> Slot {
        let Ok(mut st) = self.s.0.lock() else { return Slot::Failed };
        let tick = st.tick;
        let keep = keep.then(|| st.shown_box());
        // not written yet when last asked: asked again when it is time, the card on show until it is here
        if let Some(e) = st.items.get_mut(key).filter(|e| matches!(e.slot, Slot::Pending)) {
            e.used = tick;
            let due = e.again.is_some_and(|at| Instant::now() >= at);
            let (true, Some(t)) = (due, t.cloned()) else { return Slot::Pending };
            e.again = None; e.made_for = keep;
            st.jobs += 1;
            st.queue.push_back(Job { key: key.to_string(), target: t, url: (key != url).then(|| url.to_string()), keep });
            if st.workers < WORKERS { st.workers += 1; let me = self.clone(); std::thread::spawn(move || me.work()); }
            self.s.1.notify_one();
            return Slot::Pending
        }
        let mut again = false; // on a display of another scale: made again, and the copy in hand drawn until then
        if let Some(e) = st.items.get_mut(key) {
            e.used = tick;
            again = e.made_for != keep && matches!(e.slot, Slot::Ready(_));
            if !again || t.is_none() { return e.slot.clone(); }
            e.made_for = keep;
        }
        let Some(t) = t.cloned().filter(|_| safe_url(url)) else { st.items.insert(key.to_string(), Entry { slot: Slot::Failed, used: tick, ..Default::default() }); return Slot::Failed };
        if !again { st.items.insert(key.to_string(), Entry { used: tick, made_for: keep, ..Default::default() }); }
        st.jobs += 1; st.asked = true;
        st.queue.push_back(Job { key: key.to_string(), target: t, url: (key != url).then(|| url.to_string()), keep });
        if st.workers < WORKERS { st.workers += 1; let me = self.clone(); std::thread::spawn(move || me.work()); }
        self.s.1.notify_one();
        st.items.get(key).map_or(Slot::Loading, |e| e.slot.clone())
    }
    /// The image for `url` if it was asked for (its state), without asking: a document's pictures are asked for only near the screen.
    pub fn peek(&self, url: &str) -> Option<Slot> {
        let Ok(mut st) = self.s.0.lock() else { return None };
        let tick = st.tick;
        st.items.get_mut(url).map(|e| { e.used = tick; e.slot.clone() })
    }
    /// A thread was opened again: failed images may be asked for once more.
    /// The picture for `url` decoded for painting, once it has arrived and could be (see `decode`).
    pub fn decoded(&self, url: &str) -> Option<Arc<RenderImage>> { self.s.0.lock().ok()?.decoded.get(url).cloned() }
    /// The size the picture for `url` came at when the copy kept here is smaller (`shrink`); None when the copy is the picture as it came.
    pub fn shrunk(&self, url: &str) -> Option<(u32, u32)> { self.s.0.lock().ok()?.shrunk.get(url).copied() }
    pub(super) fn retry_failed(&self,key:&str) {
        if let Ok(mut st) = self.s.0.lock() {
            if st.items.get(key).is_some_and(|e|matches!(e.slot,Slot::Failed)) { st.items.remove(key); }
        }
    }
    pub fn retry(&self) { if let Ok(mut st) = self.s.0.lock() { st.items.retain(|_, e| !matches!(e.slot, Slot::Failed | Slot::Pending)); } }
    /// How many fetches have finished (arrived or failed) so far: the window redraws when this moves, not on every poll.
    pub fn done(&self) -> u64 { self.s.0.lock().map_or(0, |st| st.done) }
    /// The images the cache let go of leave GPUI too: its decoded copy (asset cache) and its texture, which otherwise stay for as long as the
    /// window runs, however many images a long thread shows. True when one went (the parts are drawn again: one may still have been on screen).
    pub fn release(&self, window: &mut Window, cx: &mut App) -> bool {
        let (gone, gone_decoded) = self.s.0.lock().map(|mut st| (std::mem::take(&mut st.retired), std::mem::take(&mut st.retired_decoded))).unwrap_or_default();
        for r in &gone_decoded { cx.drop_image(r.clone(), Some(window)); }
        for img in &gone {
            if let Some(r) = img.clone().get_render_image(window, cx) { cx.drop_image(r, Some(window)); }
            img.clone().remove_asset(cx);
        }
        !gone.is_empty() || !gone_decoded.is_empty()
    }
    /// The poll (timeline.rs) has work: a picture is on its way or came since it looked, or one was let go of and its texture is to go.
    pub fn loading(&self) -> bool { self.s.0.lock().map_or(false, |st| st.jobs > 0 || st.asked || !st.retired.is_empty() || !st.retired_decoded.is_empty() || st.items.values().any(|e| matches!(e.slot, Slot::Loading))) }
    /// The poll is to run: something is on its way, or is waited for.
    pub fn wanted(&self) -> bool { self.loading() || self.waits().0 }
    /// A picture in view is still to be written, so the poll keeps an eye on it. `due`: it is time to ask for one again, which the next frame does.
    /// One that went out of view, or whose window draws nothing, is asked for by nobody.
    pub fn waits(&self) -> (bool, bool) {
        let now = Instant::now();
        self.s.0.lock().map_or((false, false), |st| st.items.values().filter(|e| matches!(e.slot, Slot::Pending) && e.used + 1 >= st.tick)
            .fold((false, false), |(_, due), e| (true, due || e.again.is_some_and(|at| now >= at))))
    }
    /// The poll draws what came so far.
    pub fn looked(&self) { if let Ok(mut st) = self.s.0.lock() { st.asked = false; } }
    #[cfg(test)]
    pub fn bytes(&self) -> usize { self.s.0.lock().map_or(0, |st| st.items.values().fold(0usize, |a, e| a.saturating_add(e.bytes))) }
    /// Retires least-recently-used images out of view down to `budget_bytes`
    /// (called on thread switches so off-screen decoded bitmaps and GPU atlas tiles are released promptly).
    #[cfg(test)]
    pub fn evict_stale(&self, budget_bytes: usize) {
        if let Ok(mut st) = self.s.0.lock() { st.evict(budget_bytes); }
    }
    fn on_disk(&self, key: &str) -> Option<Vec<u8>> { self.disk.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().get(key) }
    fn to_disk(&self, key: &str, bytes: &[u8]) { self.disk.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().put(key, bytes) }
    pub fn making(&self) -> Making { if let Ok(mut st) = self.s.0.lock() { st.jobs += 1; } Making(self.clone()) }
    /// Keep a picture that is being uploaded, named `id`; `pic`: it decoded, when it had to be. `at_work` is called before the work begins.
    pub fn hold(&self, id: &str, img: &Image, pic: Option<image::DynamicImage>, at_work: impl FnOnce(Held)) {
        let most = self.s.0.lock().map_or((1, 1), |st| st.shown_box());
        let (key, (_done, kept)) = (format!("upload:{id}"), mpsc::channel());
        at_work(Held { key: key.clone(), most, kept });
        self.to_disk(&key, &img.bytes);
        if let (Some(pic), ImageFormat::Png | ImageFormat::Jpeg) = (pic, img.format) {
            let from = (pic.width(), pic.height()); let side = side_in(from, most);
            if from.0.max(from.1) > side {
                if let Some(small) = shrink_decoded(pic, side).0 { self.to_disk(&small_key(&key, most), &pack(&sha256(&img.bytes), from, &small.bytes)); }
            }
        }
    }
    /// The hub has it as the file `path`: the message that carries it asks for nothing.
    pub fn uploaded(&self, t: &Target, held: Held, path: &str) {
        self.sent.lock().unwrap_or_else(|e| e.into_inner()).insert(format!("{}{}", t.base(), uploaded_url(path)), held);
    }
    pub fn not_uploaded(&self, held: Held) { self.name(held, None) }
    /// Once `held` is written: its name on disk is `to`, or it goes.
    fn name(&self, held: Held, to: Option<&str>) {
        let _ = held.kept.recv();
        let mut disk = self.disk.lock().unwrap_or_else(|e| e.into_inner());
        let disk = disk.get_or_insert_default();
        let whole = |k: &str, _: (u32, u32)| k.to_string();
        for of in [whole as fn(&str, (u32, u32)) -> String, small_key] {
            let from = of(&held.key, held.most);
            match to { Some(to) => disk.name(&from, &of(to, held.most)), None => disk.forget(&from) }
        }
    }
    /// The picture at `url` cannot be another one by now, or is the one this window put there.
    fn settled(&self, key: &str, url: &str) -> bool { fixed(url) || self.disk.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|d| d.own(key)) }
    /// A thread's picture no larger than `most`, from the disk: the smaller copy made last time, else made from the file. The hub is asked first
    /// whether the file changed unless it cannot have (`settled`); a new one is fetched and kept.
    fn kept(&self, t: &Target, url: &str, most: (u32, u32)) -> Result<Made, Missed> {
        let key = format!("{}{url}", t.base());
        let sent = self.sent.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
        if let Some(held) = sent { self.name(held, Some(&key)); }
        let small_key = small_key(&key, most);
        let small = self.on_disk(&small_key).and_then(unpack);
        // the file itself is read only when there is no smaller copy of it
        let held = if small.is_some() { None } else { self.on_disk(&key).and_then(|b| Some(Arc::new(Image::from_bytes(sniff(&b)?, b)))) };
        let sha = small.as_ref().map(|s| s.0.clone()).or_else(|| held.as_ref().map(|i| sha256(&i.bytes)));
        let (img, whole) = if sha.is_some() && (self.settled(&key, url) || self.settled(&small_key, url)) { (held, true) } else {
            match ask(t, url, sha.as_deref())? {
                Answer::Same => (held, true),
                Answer::Came(img, whole) => { if whole { self.to_disk(&key, &img.bytes); } (Some(img), whole) }
            }
        };
        let Some(img) = img else { return small.map(|s| s.1).ok_or(Missed::Gone) };
        let made = make(img.clone(), dims(&img.bytes).map_or(MAX_SIDE, |d| side_in(d, most)));
        if let (true, Some(from)) = (whole, made.2) { self.to_disk(&small_key, &pack(&sha256(&img.bytes), from, &made.0.bytes)); }
        Ok(made)
    }
    /// The picture's file, whole: a thread's from the disk (asked about first when it may have changed; as it was when the hub does not
    /// answer), any other from the hub. `sent`: a thread's picture asks, which stays as this window sent it; a document's is the file of now.
    fn whole(&self, t: &Target, url: &str, sent: bool) -> Option<Arc<Image>> {
        let key = format!("{}{url}", t.base());
        let Some(held) = self.on_disk(&key).and_then(|b| Some(Arc::new(Image::from_bytes(sniff(&b)?, b)))) else { return fetch(t, url).ok() };
        if fixed(url) || sent && self.settled(&key, url) { return Some(held) }
        Some(match ask(t, url, Some(&sha256(&held.bytes))) { Ok(Answer::Came(img, true)) => img, _ => held })
    }
    /// The picture as its file is (bytes and format): the copy in hand, or the file again when that one was made smaller (Copy image, Save image as).
    pub fn original(&self, s: &Save) -> Result<Arc<Image>, String> {
        if !s.shrunk { return Ok(s.img.clone()) }
        let (t, url) = s.src.as_ref().ok_or_else(|| crate::i18n::t("gpui.c.image.err.nohub"))?;
        self.whole(t, url, s.sent).ok_or_else(|| crate::i18n::t("gpui.c.image.err.unsent"))
    }
    /// Write the original to `path`.
    pub fn save_to(&self, s: &Save, path: &std::path::Path) -> Result<(), String> { std::fs::write(path, &self.original(s)?.bytes).map_err(|e| e.to_string()) }
    fn work(&self) {
        loop {
            let job = {
                let Ok(mut st) = self.s.0.lock() else { return };
                loop { if let Some(j) = st.queue.pop_front() { break j; } st = match self.s.1.wait_timeout(st, Duration::from_secs(30)) { Ok((g, to)) => { if to.timed_out() && g.queue.is_empty() { let mut g = g; g.workers -= 1; return; } g } Err(_) => return }; }
            };
            let made = match job.keep { Some(most) => self.kept(&job.target, job.url(), most), None => fetch(&job.target, job.url()).map(|c| make(c, MAX_SIDE)) };
            self.took(job, made);
        }
    }
    /// A job ended: what it made goes into the cache.
    fn took(&self, job: Job, made: Result<Made, Missed>) {
        let later = matches!(made, Err(Missed::Later)); let made = made.ok();
        let (img, painted, smaller) = made.map_or((None, None, None), |(i, p, d)| (Some(i), p, d));
        let Ok(mut st) = self.s.0.lock() else { return };
        st.jobs = st.jobs.saturating_sub(1);
        // the scale changed again meanwhile: a later job makes the copy that is wanted, and may already have
        if st.items.get(&job.key).is_some_and(|e| e.made_for != job.keep) { return }
        let frames = painted.as_ref().map_or(1, |r| r.frame_count().max(1));
        // Retain both the encoded file and the decoded BGRA frames for paint.
        let bytes = img.as_ref().map_or(0, |i| decoded_bytes(i, frames).saturating_add(i.bytes.len()));
        // made again for another scale and it could not be: the copy in hand stays
        let stays = img.is_none() && st.items.get(&job.key).is_some_and(|e| matches!(e.slot, Slot::Ready(_)));
        if !stays && st.items.contains_key(&job.key) {
            match smaller { Some(d) => { st.shrunk.insert(job.key.clone(), d); } None => { st.shrunk.remove(&job.key); } }
            if let Some(r) = painted {
                if let Some(old) = st.decoded.insert(job.key.clone(), r) { st.retired_decoded.push(old); }
            } else if let Some(old) = st.decoded.remove(&job.key) {
                st.retired_decoded.push(old);
            }
            let old = st.items.get_mut(&job.key).map(|e| { e.bytes = bytes; 
                // still to be written: asked for again later. A hub that did not answer once does not end the wait for one that was promised.
                let none = if later || (img.is_none() && e.tries > 0 && e.tries < 200 && matches!(e.slot, Slot::Pending)) { e.tries += 1; e.again = Some(Instant::now() + again_in(e.tries)); Slot::Pending } else { Slot::Failed };
                std::mem::replace(&mut e.slot, img.map_or(none, Slot::Ready)) });
            if let Some(Slot::Ready(old)) = old { st.retired.push(old); }
        }
        st.done += 1;
        // over the byte cap: drop the least recently drawn images that are out of view
        st.evict(CACHE_BYTES);
    }
}

// The lightbox's zoom keys (bound in the `Lightbox` key context, so only while a picture is shown large).
actions!(lightbox, [ZoomIn, ZoomOut, ZoomFit]);
/* i18n-ok: key names and a key context */ pub fn bindings() -> Vec<KeyBinding> {
    /* i18n-ok: key names and a key context */ const CX: Option<&str> = Some("Lightbox");
    /* i18n-ok: key names and a key context */ vec![KeyBinding::new("secondary-=", ZoomIn, CX), KeyBinding::new("secondary-+", ZoomIn, CX), KeyBinding::new("secondary-shift-=", ZoomIn, CX),
        KeyBinding::new("secondary--", ZoomOut, CX), KeyBinding::new("secondary-0", ZoomFit, CX)]
}

/// Room left around a fitted picture, in px.
pub const FIT_MARGIN: f32 = 16.;
/// One zoom step (Cmd/Ctrl + = or -, the bar's buttons).
pub const STEP: f32 = 1.25;
/// How far in the lightbox zooms: this many screen pixels to one of the picture's, or this many times the fitted size, whichever is more.
pub const MAX_ZOOM: f32 = 16.;
/// The longest side the lightbox paints an original at (a GPU texture has a limit); Save image as still writes it whole.
pub const PAINT_SIDE: u32 = 8192;

/// What the lightbox's zoom works in: the picture's own pixels, the area it is shown in (px) and the scale of actual size (one of the
/// picture's pixels to one of the screen's: 1 / the window's scale factor, in px).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geom { pub pic: (f32, f32), pub area: (f32, f32), pub actual: f32 }
impl Geom {
    /// The scale that shows it whole inside the area, never larger than its own size.
    pub fn fit(&self) -> f32 {
        let (aw, ah) = ((self.area.0 - 2. * FIT_MARGIN).max(1.), (self.area.1 - 2. * FIT_MARGIN).max(1.));
        (aw / self.pic.0.max(1.)).min(ah / self.pic.1.max(1.)).min(1.)
    }
    /// How small and how large it may be drawn: down to the fit or actual size, up to MAX_ZOOM times either, and always far enough to
    /// fill the area twice over (a small picture can still be zoomed past the window and moved about).
    pub fn limits(&self) -> (f32, f32) {
        let f = self.fit(); let cover = (self.area.0 / self.pic.0.max(1.)).max(self.area.1 / self.pic.1.max(1.));
        (f.min(self.actual), (self.actual * MAX_ZOOM).max(f * MAX_ZOOM).max(cover * 2.))
    }
}
/// The lightbox's view: `k` px per picture pixel (0: fitted, which follows the area's size), `off` the picture's centre from the area's.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Zoom { pub k: f32, pub off: (f32, f32) }
impl Zoom {
    pub fn fitted(&self) -> bool { self.k <= 0. }
    pub fn scale(&self, g: &Geom) -> f32 { if self.fitted() { g.fit() } else { self.k } }
    /// To scale `k1` (held to the limits), keeping the picture's point under `at` (from the area's centre) where it is; landing on the fit is fitted.
    pub fn to(self, k1: f32, at: (f32, f32), g: &Geom) -> Zoom {
        let (lo, hi) = g.limits(); let fit = g.fit(); let k0 = self.scale(g);
        if !k1.is_finite() || !at.0.is_finite() || !at.1.is_finite() || !lo.is_finite() || !hi.is_finite() || lo > hi || k0 <= 0. { return self }
        let k1 = k1.clamp(lo, hi);
        if (k1 - fit).abs() <= fit * 1e-3 { return Zoom::default() }
        let r = k1 / k0; let off = if self.fitted() { (0., 0.) } else { self.off };
        Zoom { k: k1, off: (at.0 - (at.0 - off.0) * r, at.1 - (at.1 - off.1) * r) }.clamped(g)
    }
    /// Zoom by `factor` at `at` (a wheel, a pinch).
    pub fn by(self, factor: f32, at: (f32, f32), g: &Geom) -> Zoom { if !factor.is_finite() || factor <= 0. || factor == 1. { return self } self.to(self.scale(g) * factor, at, g) }
    /// One step in or out; actual size (100%) and the fit are stops on the way.
    pub fn step(self, up: bool, at: (f32, f32), g: &Geom) -> Zoom {
        let k0 = self.scale(g); let k1 = if up { k0 * STEP } else { k0 / STEP };
        let between = |s: f32| if up { s > k0 * 1.001 && s < k1 } else { s < k0 / 1.001 && s > k1 };
        let stop = [g.actual, g.fit()].into_iter().filter(|s| between(*s)).min_by(|a, b| (a - k0).abs().total_cmp(&(b - k0).abs()));
        self.to(stop.unwrap_or(k1), at, g)
    }
    /// Actual size at `at`.
    pub fn actual(self, at: (f32, f32), g: &Geom) -> Zoom { self.to(g.actual, at, g) }
    /// A double click: from the fit to actual size at the pointer (twice the fit when that is the fit), from anything else back to the fit.
    pub fn toggle(self, at: (f32, f32), g: &Geom) -> Zoom {
        if !self.fitted() { return Zoom::default() }
        let fit = g.fit(); self.to(if (g.actual - fit).abs() <= fit * 1e-3 { fit * 2. } else { g.actual }, at, g)
    }
    /// Moved by `d` px (a drag, a scroll); a fitted picture stays put.
    pub fn pan(self, d: (f32, f32), g: &Geom) -> Zoom { if self.fitted() || !d.0.is_finite() || !d.1.is_finite() { return self } Zoom { k: self.k, off: (self.off.0 + d.0, self.off.1 + d.1) }.clamped(g) }
    /// Kept on screen: centred along a side where it is smaller than the area, else never leaving a gap at an edge.
    pub fn clamped(self, g: &Geom) -> Zoom {
        let k = self.scale(g);
        let c = |off: f32, size: f32, area: f32| { let room = (size * k - area) / 2.; if room <= 0. { 0. } else { off.clamp(-room, room) } };
        Zoom { k: self.k, off: (c(self.off.0, g.pic.0, g.area.0), c(self.off.1, g.pic.1, g.area.1)) }
    }
    /// Where it is drawn: x, y (from the area's top left), width and height, in px.
    pub fn rect(&self, g: &Geom) -> (f32, f32, f32, f32) {
        let z = if self.fitted() { Zoom::default() } else { self.clamped(g) }; let k = self.scale(g);
        let (w, h) = (g.pic.0 * k, g.pic.1 * k);
        (g.area.0 / 2. + z.off.0 - w / 2., g.area.1 / 2. + z.off.1 - h / 2., w, h)
    }
    /// Larger than the area along a side: a drag moves it.
    pub fn pannable(&self, g: &Geom) -> bool { let (_, _, w, h) = self.rect(g); !self.fitted() && (w > g.area.0 + 0.5 || h > g.area.1 + 0.5) }
    /// Its size as a share of actual size.
    pub fn percent(&self, g: &Geom) -> u32 { (self.scale(g) / g.actual.max(1e-6) * 100.).round() as u32 }
}

/// The picture behind a menu's Save image as or the lightbox's: the copy in hand, its name, where the hub serves it, and whether the copy
/// in hand was made smaller than the file (then the file is fetched again, whole).
#[derive(Clone)]
pub struct Save { pub img: Arc<Image>, pub name: String, pub src: Option<(Target, String)>, pub shrunk: bool, /** A thread's own picture, not a document's or a file's. */ pub sent: bool }
/// The file name offered: the picture's own name (no folders, nothing a file system refuses), with the extension of its format when it has none.
pub fn save_name(name: &str, format: ImageFormat) -> String {
    let base: String = name.rsplit(['/', '\\']).next().unwrap_or("").chars().map(|c| if c.is_control() || ":*?\"<>|".contains(c) { '_' } else { c }).collect();
    let base = base.trim().trim_start_matches('.').to_string();
    let base = if base.is_empty() { "image".to_string() } else { base };
    let ext = match format { ImageFormat::Png => "png", ImageFormat::Jpeg => "jpg", ImageFormat::Gif => "gif", ImageFormat::Webp => "webp", ImageFormat::Svg => "svg", ImageFormat::Bmp => "bmp", ImageFormat::Tiff => "tiff" };
    if base.rsplit_once('.').map_or(false, |(stem, e)| !stem.is_empty() && !e.is_empty() && e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric())) { base } else { format!("{base}.{ext}") }
}

/// A picture opened large: the copy in hand, its name, its file on the hub's machine ("" when it is none), where the hub serves it, and its
/// own size when the copy in hand was made smaller.
#[derive(Clone)]
pub struct Shown { pub img: Arc<Image>, pub name: String, pub file: String, pub src: Option<(Target, String)>, pub shrunk: Option<(u32, u32)>, /** As `Save::sent`. */ pub sent: bool }
/// The original, fetched again for a picture kept smaller: the file, and it decoded for painting.
pub enum Full { None, Loading, Ready(Arc<Image>, Option<Arc<RenderImage>>), Failed }
/// The lightbox: the picture, its zoom, the area it was last drawn in, a drag in progress, its keyboard focus (and the one to give back),
/// and a word after a save.
pub struct Lightbox { pub gallery: Vec<Shown>, pub id: u64, pub shown: Shown, pub paint: Option<Arc<RenderImage>>, pub full: Full, pub zoom: Zoom,
    pub area: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>, pub drag: Option<Point<Pixels>>, pub focus: FocusHandle, pub back: Option<FocusHandle>, pub note: String,
    /// the original has been on its way for SAY_LOADING: say so (before that the line would only flash)
    pub slow: bool }
const SAY_LOADING: Duration = Duration::from_millis(200);
impl Lightbox {
    /// The picture's own size in pixels.
    pub fn dims(&self) -> Option<(u32, u32)> { self.shown.shrunk.or_else(|| dims(&self.shown.img.bytes)) }
    pub fn geom(&self, scale_factor: f32) -> Option<Geom> {
        let a = self.area.get(); let (aw, ah) = (f32::from(a.size.width), f32::from(a.size.height));
        let (w, h) = self.dims()?;
        (aw > 0. && ah > 0.).then(|| Geom { pic: (w as f32, h as f32), area: (aw, ah), actual: 1. / scale_factor.max(0.1) })
    }
    /// A window point from the area's centre.
    pub fn at(&self, p: Point<Pixels>) -> (f32, f32) { let a = self.area.get(); (f32::from(p.x - a.origin.x) - f32::from(a.size.width) / 2., f32::from(p.y - a.origin.y) - f32::from(a.size.height) / 2.) }
    /// A window point on the picture as drawn.
    pub fn on_picture(&self, p: Point<Pixels>, g: &Geom) -> bool {
        let a = self.area.get(); let (x, y, w, h) = self.zoom.rect(g);
        let (px_, py_) = (f32::from(p.x - a.origin.x), f32::from(p.y - a.origin.y));
        px_ >= x && px_ <= x + w && py_ >= y && py_ <= y + h
    }
    /// What Save image as writes: the original when it is here, else the copy in hand (fetched again whole if that was made smaller).
    pub fn save(&self) -> Save {
        match &self.full { Full::Ready(i, _) => Save { img: i.clone(), name: self.shown.name.clone(), src: self.shown.src.clone(), shrunk: false, sent: self.shown.sent },
            _ => Save { img: self.shown.img.clone(), name: self.shown.name.clone(), src: self.shown.src.clone(), shrunk: self.shown.shrunk.is_some(), sent: self.shown.sent } }
    }
    /// The best copy to copy to the clipboard.
    pub fn best(&self) -> Arc<Image> { match &self.full { Full::Ready(i, _) => i.clone(), _ => self.shown.img.clone() } }
}

static LIGHTBOX_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl crate::Backplane {
    /// Show a picture large; a picture kept smaller has its original fetched again for the zoom.
    pub(crate) fn lightbox_open(&mut self, shown: Shown, window: &mut Window, cx: &mut Context<Self>) {
        if self.screens.lightbox.is_some() { self.lightbox_close(window, cx); }
        let id = LIGHTBOX_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let paint = shown.src.as_ref().and_then(|(_, u)| self.screens.images.decoded(u).or_else(|| self.screens.images.decoded(&shown_key(u))));
        let (again, sent) = (shown.shrunk.and(shown.src.clone()), shown.sent);
        let focus = cx.focus_handle(); let back = window.focused(cx);
        window.focus(&focus);
        self.screens.lightbox = Some(Lightbox { gallery: Vec::new(), id, shown, paint, full: if again.is_some() { Full::Loading } else { Full::None }, zoom: Zoom::default(),
            area: Default::default(), drag: None, focus, back, note: String::new(), slow: false });
        if let Some((t, url)) = again {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SAY_LOADING).await;
                let _ = this.update(cx, |this, cx| if let Some(lb) = this.screens.lightbox.as_mut().filter(|lb| lb.id == id && matches!(lb.full, Full::Loading)) { lb.slow = true; cx.notify(); });
            }).detach();
            let images = self.screens.images.clone();
            let task = cx.background_executor().spawn(async move { let orig = images.whole(&t, &url, sent)?; let paint = decode_capped(&orig, PAINT_SIDE); Some((orig, paint)) });
            cx.spawn(async move |this, cx| {
                let got = task.await;
                let _ = this.update(cx, |this, cx| { if let Some(lb) = this.screens.lightbox.as_mut().filter(|lb| lb.id == id) { lb.full = got.map_or(Full::Failed, |(o, p)| Full::Ready(o, p)); cx.notify(); } });
            }).detach();
        }
        cx.notify();
    }
    /// Put the lightbox away: the original leaves GPUI's memory, and the keyboard goes back where it was. True when one was open.
    pub(crate) fn lightbox_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(lb) = self.screens.lightbox.take() else { return false };
        if let Full::Ready(img, paint) = lb.full {
            match paint { Some(r) => cx.drop_image(r, Some(window)), None => { if let Some(r) = img.clone().get_render_image(window, cx) { cx.drop_image(r, Some(window)); } img.remove_asset(cx); } }
        }
        if let Some(b) = lb.back { window.focus(&b); }
        crate::art::forget_probes("lightbox:");
        cx.notify(); true
    }
    fn lightbox_zoom(&mut self, window: &Window, cx: &mut Context<Self>, f: impl FnOnce(Zoom, &Lightbox, &Geom) -> Zoom) {
        let sf = window.scale_factor();
        let Some(lb) = self.screens.lightbox.as_mut() else { return };
        let Some(g) = lb.geom(sf) else { return };
        let z = f(lb.zoom, lb, &g); if z != lb.zoom { lb.zoom = z; cx.notify(); }
    }
    /// Save image as…: the person picks where (the Downloads folder first), then the original is written there.
    pub(crate) fn save_image(&mut self, s: Save, cx: &mut Context<Self>) {
        let name = save_name(&s.name, s.img.format);
        // test hook (no file dialog portal on a bare Xvfb): save to this path instead of asking the person
        let test = std::env::var_os("BACKPLANE_SAVE_TEST_FILE").filter(|f| !f.is_empty()).map(std::path::PathBuf::from);
        let r = test.is_none().then(|| cx.prompt_for_new_path(&crate::viewers::downloads::downloads_folder(), Some(&name)));
        let images = self.screens.images.clone();
        cx.spawn(async move |this, cx| {
            let picked = match r { Some(r) => r.await.ok().and_then(|r| r.ok()).flatten(), None => test };
            let Some(path) = picked else { return };
            let p2 = path.clone();
            let said = cx.background_executor().spawn(async move { images.save_to(&s, &p2) }).await;
            let note = match &said { Ok(()) => crate::i18n::tf("gpui.c.image.saved", &[("path", path.display().to_string().into())]), Err(e) => { eprintln!("save image: {e}"); crate::i18n::tf("gpui.c.image.save.failed", &[("why", e.clone().into())]) } };
            let _ = this.update(cx, |this, cx| { if let Some(lb) = this.screens.lightbox.as_mut() { lb.note = note; cx.notify(); } });
        }).detach();
    }
    fn lightbox_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(lb) = self.screens.lightbox.as_ref() else { return };
        let (img, save, file) = (lb.best(), lb.save(), lb.shown.file.clone());
        self.screens.ctx_img = Some(img); self.screens.ctx_save = Some(save);
        self.ctx_open(at, super::ctxmenu::image_items(&file), cx);
    }
}

/// The lightbox: the picture over a dimmed page, fitted to it at first. Pinch, Cmd/Ctrl + scroll and Cmd/Ctrl + = / - zoom, a drag moves a
/// zoomed picture (a plain scroll too), a double click or Cmd/Ctrl + 0 fits it again; the bar has Fit, 100%, - and +, its size in pixels and
/// Save image as…. Esc or a press on the dimmed page puts it away, never one on the picture.
pub fn lightbox(cx: &mut Context<crate::Backplane>, lb: Option<&Lightbox>, media: &super::media_copy::State, scale_factor: f32) -> Option<AnyElement> {
    let lb = lb?;
    let g = lb.geom(scale_factor);
    let fg = gpui::rgb(0xc8ccd4);
    let area_cell = lb.area.clone();
    let mut area = crate::ui::with_rect(div().id("lightbox-area"), || "lightbox:area".to_string()).relative().flex_1().min_h_0().w_full().overflow_hidden()
        // the area as laid out: the zoom's frame (drawn again once when it changes, as on the first frame)
        .child(canvas(move |b, window, _| { if area_cell.get() != b { area_cell.set(b); window.refresh(); } }, |_, _, _, _| {}).absolute().size_full());
    if let Some(g) = g {
        let (x, y, w, h) = lb.zoom.rect(&g);
        let src = match &lb.full { Full::Ready(_, Some(r)) => ImageSource::Render(r.clone()), Full::Ready(i, None) => ImageSource::Image(i.clone()), _ => lb.paint.clone().map_or(ImageSource::Image(lb.shown.img.clone()), ImageSource::Render) };
        area = area.child(crate::ui::with_rect(div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)), || "lightbox:pic".to_string()).child(gpui::img(src).id(SharedString::from(format!("lightbox-img-{}", lb.id))).size_full().object_fit(ObjectFit::Fill)
            .with_loading(|| div().size_full().flex().items_center().justify_center().text_color(gpui::white()).child(crate::i18n::t("gpui.c.image.loading.full")).into_any_element())
            .with_fallback(|| div().size_full().flex().items_center().justify_center().text_color(gpui::white()).child(crate::i18n::t("gpui.c.image.full.failed")).into_any_element())));
        if lb.zoom.pannable(&g) { area = area.cursor(if lb.drag.is_some() { CursorStyle::ClosedHand } else { CursorStyle::OpenHand }); }
    }
    let area = area
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
            let sf = window.scale_factor();
            let Some(lb) = this.screens.lightbox.as_mut() else { return };
            let Some(g) = lb.geom(sf) else { return };
            if !lb.on_picture(e.position, &g) { return } // the dimmed page: the lightbox's own press closes it
            cx.stop_propagation();
            if e.click_count == 2 { let at = lb.at(e.position); lb.zoom = lb.zoom.toggle(at, &g); lb.drag = None; } else { lb.drag = Some(e.position); }
            cx.notify();
        }))
        .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, window, cx| {
            let sf = window.scale_factor();
            let Some(lb) = this.screens.lightbox.as_ref() else { return };
            if !lb.geom(sf).map_or(false, |g| lb.on_picture(e.position, &g)) { return }
            cx.stop_propagation(); this.lightbox_menu(e.position, cx);
        }))
        .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, window, cx| {
            let sf = window.scale_factor();
            let Some(lb) = this.screens.lightbox.as_mut() else { return };
            let Some(from) = lb.drag else { return };
            if e.pressed_button != Some(MouseButton::Left) { lb.drag = None; cx.notify(); return }
            let Some(g) = lb.geom(sf) else { return };
            let d = e.position - from; lb.drag = Some(e.position);
            let z = lb.zoom.pan((f32::from(d.x), f32::from(d.y)), &g); if z != lb.zoom { lb.zoom = z; cx.notify(); }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| { if let Some(lb) = this.screens.lightbox.as_mut() { if lb.drag.take().is_some() { cx.notify(); } } }))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| { if let Some(lb) = this.screens.lightbox.as_mut() { if lb.drag.take().is_some() { cx.notify(); } } }))
        .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, window, cx| {
            // Cmd/Ctrl + scroll zooms at the pointer (Ctrl + wheel is also how Linux and Windows send a touchpad pinch); a plain scroll moves a zoomed picture
            let d = e.delta.pixel_delta(px(16.)); let (dx, dy) = (f32::from(d.x), f32::from(d.y));
            if e.modifiers.secondary() || e.modifiers.control { let f = (1.0 + dy * 0.0015).clamp(0.5, 2.0); this.lightbox_zoom(window, cx, |z, lb, g| z.by(f, lb.at(e.position), g)); }
            else { this.lightbox_zoom(window, cx, |z, _, g| z.pan((dx, dy), g)); }
        }))
        // a trackpad pinch (macOS's magnify gesture, gpui's PinchEvent: #1106)
        .on_pinch(cx.listener(|this, e: &PinchEvent, window, cx| {
            let f = crate::viewers::solid::pinch_zoom(e.delta);
            this.lightbox_zoom(window, cx, |z, lb, g| z.by(f, lb.at(e.position), g));
        }));
    let btn = |id: &'static str, label: String| crate::ui::with_rect(div().id(id), move || id.replace('-', ":")).px_2().border_1().border_color(gpui::rgb(0x5a5f69)).text_color(fg).cursor_pointer().hover(|s| s.bg(gpui::rgb(0x30343b))).child(label);
    let size = lb.dims().map(|(w, h)| crate::i18n::tf("gpui.c.image.size", &[("w", w.into()), ("h", h.into())]));
    let pct = g.map(|g| format!("{}%", lb.zoom.percent(&g)));
    let state = match lb.full { Full::Loading if lb.slow => Some(crate::i18n::t("gpui.c.image.loading.full")), Full::Failed => Some(crate::i18n::t("gpui.c.image.full.failed")), _ => None };
    /* i18n-ok: a number with its unit */ let actual_label = "100%".to_string();
    let count = lb.gallery.len();
    let index = lb.gallery.iter().position(|s| s.file == lb.shown.file);
    let mut bar = div().id("lightbox-bar").bg(gpui::rgb(0x16191e)).flex_none().flex().flex_wrap().items_center().justify_center().gap_2().px_4().py_2().text_size(crate::scale::tpx(12.)).text_color(fg)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        ;
    if let Some(i) = index.filter(|_| count > 1) {
        for (id, label, next) in [("lightbox-prev","‹",(i+count-1)%count),("lightbox-next","›",(i+1)%count)] {
            bar = bar.child(btn(id, label.into()).on_click(cx.listener(move |this, _, window, cx| {
                let Some(gallery) = this.screens.lightbox.as_ref().map(|lb| lb.gallery.clone()) else { return };
                if let Some(shown) = gallery.get(next) {
                    this.lightbox_open(shown.clone(), window, cx);
                    if let Some(lb) = this.screens.lightbox.as_mut() { lb.gallery = gallery; }
                }
            })));
        }
        bar = bar.child(format!("{} / {count}", i+1)); // i18n-ok: numeric gallery position
    }
    let bar = bar.child(div().max_w(px(280.)).truncate().child(lb.shown.name.clone()))
        .children(size.map(|s| div().text_color(gpui::rgb(0x9aa0aa)).child(s)))
        .children(pct.map(|p| div().min_w(px(40.)).child(p)))
        .child(btn("lightbox-fit", crate::i18n::t("gpui.c.image.fit")).on_click(cx.listener(|this, _, window, cx| this.lightbox_zoom(window, cx, |_, _, _| Zoom::default()))))
        .child(btn("lightbox-100", actual_label).on_click(cx.listener(|this, _, window, cx| this.lightbox_zoom(window, cx, |z, _, g| z.actual((0., 0.), g)))))
        .child(btn("lightbox-out", "\u{2212}".into()).on_click(cx.listener(|this, _, window, cx| this.lightbox_zoom(window, cx, |z, _, g| z.step(false, (0., 0.), g)))))
        .child(btn("lightbox-in", "+".into()).on_click(cx.listener(|this, _, window, cx| this.lightbox_zoom(window, cx, |z, _, g| z.step(true, (0., 0.), g)))))
        .child(btn("lightbox-copy", super::media_copy::label(media, "lightbox")).on_click(cx.listener(|this, _, _, cx| {
            if let Some(s) = this.screens.lightbox.as_ref().map(|lb| lb.save()) { this.copy_saved_image(s, cx); }
        })))
        .child(btn("lightbox-save", crate::i18n::trs("Save image as…")).on_click(cx.listener(|this, _, _, cx| { if let Some(s) = this.screens.lightbox.as_ref().map(|lb| lb.save()) { this.save_image(s, cx); } })))
        .children(state.map(|s| div().text_color(gpui::rgb(0x9aa0aa)).child(s)))
        .children((!lb.note.is_empty()).then(|| div().text_color(gpui::rgb(0x9aa0aa)).child(lb.note.clone())))
        .child(div().text_color(gpui::rgb(0x9aa0aa)).child(crate::i18n::trs("Esc to close")));
    let close = btn("lightbox-close", "×".into()).absolute().top(px(12.)).right(px(12.))
        .bg(gpui::rgb(0x16191e)).text_size(px(20.)) // a mark in a fixed box
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(|this, _, window, cx| { this.lightbox_close(window, cx); }));
    Some(div().id("lightbox").absolute().inset_0().occlude().track_focus(&lb.focus).key_context("Lightbox").flex().flex_col().bg(gpui::hsla(0., 0., 0., 0.88))
        .on_action(cx.listener(|this, _: &ZoomIn, window, cx| this.lightbox_zoom(window, cx, |z, _, g| z.step(true, (0., 0.), g))))
        .on_action(cx.listener(|this, _: &ZoomOut, window, cx| this.lightbox_zoom(window, cx, |z, _, g| z.step(false, (0., 0.), g))))
        .on_action(cx.listener(|this, _: &ZoomFit, window, cx| this.lightbox_zoom(window, cx, |_, _, _| Zoom::default())))
        // a press on the dimmed page (not the picture, not the bar) puts it away
        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| { this.lightbox_close(window, cx); }))
        .child(area).child(bar).child(close).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test] fn animated_gif_decodes_all_frames_with_sanitized_delays_and_is_not_shrunk() {
        // 2x2 GIF89a with 2 frames: frame 0 has 0ms delay (sanitized to 100ms), frame 1 has 150ms delay (kept).
        let mut gif_bytes = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut gif_bytes);
            enc.set_repeat(image::codecs::gif::Repeat::Infinite).unwrap();
            let red = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
            let blue = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 255, 255]));
            enc.encode_frame(image::Frame::from_parts(red, 0, 0, image::Delay::from_numer_denom_ms(0, 1))).unwrap();
            enc.encode_frame(image::Frame::from_parts(blue, 0, 0, image::Delay::from_numer_denom_ms(150, 1))).unwrap();
        }
        assert!(matches!(sniff(&gif_bytes), Some(ImageFormat::Gif)));
        assert_eq!(dims(&gif_bytes), Some((2, 2)));
        let img = Arc::new(Image::from_bytes(ImageFormat::Gif, gif_bytes));
        assert!(Arc::ptr_eq(&shrink_to(img.clone(), 1), &img), "GIFs must never be flattened by shrink");
        let rendered = decode(&img).expect("animated GIF should decode");
        assert_eq!(rendered.frame_count(), 2);
        assert_eq!(Duration::from(rendered.delay(0)), Duration::from_millis(DEFAULT_GIF_DELAY_MS as u64));
        assert_eq!(Duration::from(rendered.delay(1)), Duration::from_millis(150));
        // BGRA pixels: frame 0 is red (0, 0, 255, 255), frame 1 is blue (255, 0, 0, 255)
        assert_eq!(&rendered.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);
        assert_eq!(&rendered.as_bytes(1).unwrap()[..4], &[255, 0, 0, 255]);
    }
    #[test] fn only_hub_paths_are_requested() {
        for ok in ["/message-image?entry=e&path=%2Fa.png", "/img?path=x"] { assert!(safe_url(ok), "{ok}"); }
        for bad in ["http://evil/", "//evil/x", "x", "/a b", "/a\r\nHost: x", "/a\u{7f}", ""] { assert!(!safe_url(bad), "{bad:?}"); }
    }
    #[test] fn failed_stays_failed_until_retry_and_never_refetches() {
        let im = Images::default();
        assert!(matches!(im.get(None, "/x.png"), Slot::Failed));            // no target: failed, recorded
        assert!(matches!(im.get(Some(&Target { addr: "127.0.0.1:1".into(), token: "t".into(), tls: false }), "/x.png"), Slot::Failed), "a failed image is not fetched again");
        im.retry(); assert!(matches!(im.get(Some(&Target { addr: "127.0.0.1:1".into(), token: "t".into(), tls: false }), "/x.png"), Slot::Loading));
    }
    #[test] fn the_request_carries_the_token_in_authorization_header() {
        let t = Target { addr: "h:1".into(), token: "tok".into(), tls: false };
        let req = request(&t, "/message-image?entry=e1&path=%2Fa.png");
        assert_eq!(req, "GET /message-image?entry=e1&path=%2Fa.png HTTP/1.1\r\nHost: h:1\r\nAuthorization: Bearer tok\r\nConnection: close\r\n\r\n");
        assert!(!req.contains("token="), "token must travel in Authorization header, not URL query: {req}");
        assert_eq!(request(&t, "/img"), "GET /img HTTP/1.1\r\nHost: h:1\r\nAuthorization: Bearer tok\r\nConnection: close\r\n\r\n");
        let share = "/s/0123456789abcdef0123456789abcdef0123456789abcdef/a.png";
        assert_eq!(request(&t, share), format!("GET {share} HTTP/1.1\r\nHost: h:1\r\nConnection: close\r\n\r\n"));
        let empty = Target { addr: "h:1".into(), token: String::new(), tls: false };
        assert_eq!(request(&empty, "/img"), "GET /img HTTP/1.1\r\nHost: h:1\r\nConnection: close\r\n\r\n");
    }
    /// A real fetch from a local one-shot server, and a 404 that must not become an image.
    #[test] fn fetches_a_png_and_rejects_an_error_page() {
        let png: Vec<u8> = { let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]; v.extend_from_slice(&[0; 32]); v };
        for (status, body, ok) in [("200 OK", png.clone(), true), ("404 Not Found", b"<html>no</html>".to_vec(), false)] {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let addr = l.local_addr().unwrap().to_string();
            let b2 = body.clone();
            let srv = std::thread::spawn(move || {
                let (mut s, _) = l.accept().unwrap();
                let mut b = [0u8; 2048];
                let n = s.read(&mut b).unwrap_or(0);
                let req = String::from_utf8_lossy(&b[..n]);
                assert!(req.contains("Authorization: Bearer t\r\n") && !req.contains("token="), "{req}");
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b2.len());
                let _ = s.write_all(&b2);
            });
            let t = Target { addr, token: "t".into(), tls: false };
            assert_eq!(fetch(&t, "/message-image?entry=e&path=p").is_ok(), ok);
            srv.join().unwrap();
        }
    }

    /// A hub in small: each path's file, whether a request is cut off half way, and every answer's (path, status, body bytes).
    #[derive(Default)]
    struct Served { files: HashMap<String, Vec<u8>>, cut: bool, log: Vec<(String, u16, usize)> }
    fn small_hub(served: Arc<Mutex<Served>>) -> Target {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let addr = l.local_addr().unwrap().to_string();
        std::thread::spawn(move || for c in l.incoming() {
            let Ok(mut c) = c else { continue }; let mut b = [0u8; 4096]; let n = c.read(&mut b).unwrap_or(0);
            let req = String::from_utf8_lossy(&b[..n]).into_owned(); let url = req.split(' ').nth(1).unwrap_or("").to_string();
            let held = req.lines().find_map(|l| l.strip_prefix("If-None-Match: ")).map(|h| h.trim_matches('"').to_string());
            let mut s = served.lock().unwrap(); let file = s.files.get(&url).cloned().unwrap_or_default();
            let (status, body) = if file.is_empty() { (404, &file[..]) } else if held.is_some_and(|h| h == sha256(&file)) { (304, &file[..0]) } else { (200, &file[..if s.cut { file.len() / 2 } else { file.len() }]) };
            let _ = write!(c, "HTTP/1.1 {status} x\r\ncontent-length: {}\r\n\r\n", if status == 200 { file.len() } else { 0 }); let _ = c.write_all(body);
            s.log.push((url, status, body.len()));
        });
        Target { addr, token: "t".into(), tls: false }
    }
    fn png(shade: u8) -> Vec<u8> {
        use image::ImageEncoder; let mut b = Vec::new();
        image::codecs::png::PngEncoder::new(&mut b).write_image(&vec![shade; 64 * 64 * 4], 64, 64, image::ExtendedColorType::Rgba8).unwrap(); b
    }
    /// Each of `urls` scrolls into view (what is painted), then all are out of view and let go.
    fn pass(im: &Images, t: &Target, urls: &[String]) -> Vec<Vec<u8>> {
        let out = urls.iter().map(|u| {
            for _ in 0..1200 { match im.get_kept(Some(t), u) { Slot::Loading | Slot::Pending => std::thread::sleep(Duration::from_millis(5)), Slot::Failed => return Vec::new(), Slot::Ready(_) => return im.decoded(&shown_key(u)).map_or(vec![0], |r| r.as_bytes(0).unwrap().to_vec()) } }
            panic!("still loading after 6 s")
        }).collect();
        for _ in 0..2 { im.every_part(); im.frame(); }
        im.evict_stale(0); assert_eq!(im.bytes(), 0);
        out
    }
    #[test] fn pictures_that_scroll_back_are_not_downloaded_again() {
        let served = Arc::new(Mutex::new(Served::default())); let t = small_hub(served.clone());
        let urls: Vec<String> = (0..12).map(|i| if i < 6 { format!("/message-image?entry=e{i}&path=%2Fa.png") } else { format!("/img?path=%2F{i}.png") }).collect();
        for (i, u) in urls.iter().enumerate() { served.lock().unwrap().files.insert(u.clone(), png(i as u8)); }
        let im = Images::default();
        let first = pass(&im, &t, &urls);
        for _ in 0..3 { assert_eq!(pass(&im, &t, &urls), first, "the same pixels"); }
        let log = std::mem::take(&mut served.lock().unwrap().log);
        assert_eq!(log.iter().filter(|x| x.1 == 200).count(), 12, "four passes, each picture sent once: {log:?}");
        assert_eq!(log.iter().map(|x| x.2).sum::<usize>(), served.lock().unwrap().files.values().map(|f| f.len()).sum::<usize>());
        // a message's own picture is not asked for again; a file that may change is asked about, without its bytes
        assert_eq!(log.iter().filter(|x| x.0.starts_with("/message-image")).count(), 6);
        assert_eq!(log.iter().filter(|x| x.1 == 304).count(), 3 * 6);
        // changed on disk under the same name: the new picture; gone: not shown
        served.lock().unwrap().files.insert(urls[7].clone(), png(200)); served.lock().unwrap().files.remove(&urls[8]);
        let now = pass(&im, &t, &urls);
        assert_eq!(now[7], vec![200; 64 * 64 * 4]); assert!(now[8].is_empty()); assert_eq!(now[6], first[6]);
        // the same path on another hub is another picture
        let there = Arc::new(Mutex::new(Served::default())); there.lock().unwrap().files.insert(urls[0].clone(), png(99));
        assert_eq!(pass(&im, &small_hub(there), &urls[..1])[0], vec![99; 64 * 64 * 4]);
    }
    fn screenshot(shade: u8, w: u32, h: u32) -> Vec<u8> {
        use image::ImageEncoder; let mut b = Vec::new();
        image::codecs::png::PngEncoder::new(&mut b).write_image(&vec![shade; (w * h * 3) as usize], w, h, image::ExtendedColorType::Rgb8).unwrap(); b
    }
    fn arrived(im: &Images, t: &Target, url: &str) -> Arc<RenderImage> {
        for _ in 0..1200 { if !matches!(im.get_kept(Some(t), url), Slot::Loading) { return im.decoded(&shown_key(url)).unwrap() } std::thread::sleep(Duration::from_millis(5)); }
        panic!("still loading after 6 s")
    }
    /// A thread's pictures are kept at the size they are shown at, and come back from that copy: the file itself is not read or decoded again.
    #[test] fn pictures_that_scroll_back_are_not_decoded_whole_again() {
        let served = Arc::new(Mutex::new(Served::default())); let t = small_hub(served.clone());
        let urls: Vec<String> = (0..12).map(|i| if i < 6 { format!("/message-image?entry=e{i}&path=%2Fa.png") } else { format!("/img?path=%2F{i}.png") }).collect();
        for (i, u) in urls.iter().enumerate() { served.lock().unwrap().files.insert(u.clone(), screenshot(i as u8, 1920, 1200)); }
        let im = Images::default();
        for u in &urls { let r = arrived(&im, &t, u); assert_eq!((r.size(0).width.0, r.size(0).height.0), (480, 300)); assert_eq!(im.shrunk(&shown_key(u)), Some((1920, 1200))); }
        assert!(im.bytes() < 12 * 600_000, "{} bytes for twelve pictures", im.bytes());
        // without the files on the disk a picture made from its file would have to be fetched again
        for u in &urls { im.to_disk(&format!("{}{u}", t.base()), b"-"); }
        let first = pass(&im, &t, &urls);
        for _ in 0..3 { assert_eq!(pass(&im, &t, &urls), first); }
        assert_eq!(served.lock().unwrap().log.iter().filter(|x| x.1 == 200).count(), 12, "each file sent and decoded once");
        // changed under the same address
        served.lock().unwrap().files.insert(urls[7].clone(), screenshot(200, 1000, 1000));
        let now = pass(&im, &t, &urls);
        assert_eq!(now[7], [200, 200, 200, 255].repeat(360 * 360)); assert_eq!(now[6], first[6]);
    }
    /// Two pictures at scale 2 are more than the cache holds, and both are in view: frames that reuse the thread's part ask for neither, and a third
    /// that arrives between them lets go of none. Drawn again without one, that one goes.
    #[test] fn a_picture_in_view_is_never_let_go() {
        let t = small_hub(Default::default()); let im = Images::recording(); im.set_scale(2.);
        let urls = ["a", "b", "c"].map(|n| format!("/message-image?entry={n}&path=%2Fa.png"));
        let draw = |shown: &[String]| { im.every_part(); im.frame(); for u in shown { im.get_kept(Some(&t), u); } };
        let arrive = |shade: u8| { let job = im.s.0.lock().unwrap().queue.pop_front().unwrap();
            im.took(job, Ok(make(Arc::new(Image::from_bytes(ImageFormat::Png, screenshot(shade, 1920, 1440))), 960))); };
        let here = || urls.iter().map(|u| matches!(im.s.0.lock().unwrap().items.get(&shown_key(u)).map(|e| &e.slot), Some(Slot::Ready(_)))).collect::<Vec<_>>();
        draw(&urls[..2]); im.frame(); arrive(1); im.frame(); im.frame(); arrive(2);
        assert!(im.bytes() > CACHE_BYTES); assert_eq!(here(), [true, true, false]);
        // a new picture comes in under them, and the sidebar's cat steps while it is made
        draw(&urls); for _ in 0..5 { im.frame(); } arrive(3);
        assert_eq!(here(), [true; 3], "all three are in view");
        // a frame at work, its rows not drawn yet
        im.every_part(); im.frame(); im.evict_stale(CACHE_BYTES); assert_eq!(here(), [true; 3]);
        for u in &urls[1..] { im.get_kept(Some(&t), u); }
        // the first is scrolled out: it goes, with no other picture on its way; the two in view stay however full the cache is
        for _ in 0..3 { draw(&urls[1..]); }
        assert_eq!(here(), [false, true, true]); assert!(im.bytes() > CACHE_BYTES);
        im.leave_thread(); assert_eq!(here(), [false; 3], "another thread is opened");
    }
    /// On a display of another scale the pictures are made again from their files, the ones in hand drawn until then.
    #[test] fn another_display_scale_makes_the_pictures_again() {
        let served = Arc::new(Mutex::new(Served::default())); let t = small_hub(served.clone()); let url = "/message-image?entry=e&path=%2Fa.png";
        served.lock().unwrap().files.insert(url.into(), screenshot(9, 1920, 1200));
        let im = Images::default(); let width = || im.decoded(&shown_key(url)).unwrap().size(0).width.0;
        arrived(&im, &t, url); assert_eq!(width(), 480);
        for (scale, w) in [(2., 960), (1.25, 600), (1., 480)] {
            im.set_scale(scale); im.frame();
            assert!(matches!(im.get_kept(Some(&t), url), Slot::Ready(_)), "never an empty box");
            for _ in 0..1200 { if width() == w { break } std::thread::sleep(Duration::from_millis(5)); }
            assert_eq!(width(), w);
        }
        assert_eq!(served.lock().unwrap().log.len(), 1);
    }
    /// The scale changes twice and both copies are being made at once; the first one asked for is ready last and is not taken.
    #[test] fn a_copy_for_a_scale_that_is_over_is_dropped() {
        let t = Target { addr: "127.0.0.1:9".into(), token: "t".into(), tls: false }; let url = "/message-image?entry=e&path=%2Fa.png";
        let im = Images::recording(); let file = Arc::new(Image::from_bytes(ImageFormat::Png, screenshot(9, 1920, 1200)));
        let ask = |scale: f32| { im.set_scale(scale); im.frame(); im.get_kept(Some(&t), url); im.s.0.lock().unwrap().queue.pop_front().unwrap() };
        let end = |job: Job| { let side = side_in((1920, 1200), job.keep.unwrap()); im.took(job, Ok(make(file.clone(), side))) };
        let width = || im.decoded(&shown_key(url)).unwrap().size(0).width.0;
        end(ask(1.)); assert_eq!(width(), 480);
        assert!(im.loading(), "here before the poll looked: it still has to be drawn"); im.looked(); assert!(!im.loading());
        let (first, second) = (ask(2.), ask(1.25));
        end(second); assert_eq!(width(), 600);
        end(first); assert_eq!(width(), 600, "the copy for the scale of now stays"); assert_eq!(im.s.0.lock().unwrap().jobs, 0);
    }
    /// Shown large, copied and saved: the file as the hub sent it, also when the hub is not there; a file that changed is the new one.
    #[test] fn the_whole_picture_comes_from_the_disk() {
        let served = Arc::new(Mutex::new(Served::default())); let t = small_hub(served.clone());
        let (mine, may_change) = ("/message-image?entry=e&path=%2Fa.png", "/img?path=%2Fb.png");
        let (a, b, c) = (screenshot(1, 1920, 1200), screenshot(2, 1920, 1200), screenshot(3, 800, 800));
        served.lock().unwrap().files.extend([(mine.to_string(), a.clone()), (may_change.to_string(), b.clone())]);
        let im = Images::default(); for u in [mine, may_change] { arrived(&im, &t, u); }
        assert_eq!(im.whole(&t, mine, true).unwrap().bytes, a); assert_eq!(im.whole(&t, may_change, true).unwrap().bytes, b);
        assert_eq!(served.lock().unwrap().log.iter().filter(|x| x.1 == 200).count(), 2, "sent once");
        served.lock().unwrap().files.remove(may_change); assert_eq!(im.whole(&t, may_change, true).unwrap().bytes, b, "the hub has it no more");
        served.lock().unwrap().files.insert(may_change.into(), c.clone()); assert_eq!(im.whole(&t, may_change, true).unwrap().bytes, c);
    }
    /// An agent changed a file this window had uploaded: the message shows it as it was sent, a document that shows the same address the file of now.
    #[test] fn only_a_threads_picture_stays_as_it_was_sent() {
        let served = Arc::new(Mutex::new(Served::default())); let t = small_hub(served.clone());
        let path = "/a/k-a.png"; let url = uploaded_url(path); let (was, now) = (screenshot(1, 1920, 1200), screenshot(2, 1920, 1200));
        served.lock().unwrap().files.insert(url.clone(), now.clone());
        let im = Images::default(); let mut held = None;
        im.hold("up:0", &Image::from_bytes(ImageFormat::Png, was.clone()), image::load_from_memory(&was).ok(), |h| held = Some(h));
        im.uploaded(&t, held.unwrap(), path); arrived(&im, &t, &url);
        assert!(im.whole(&t, &url, true).unwrap().bytes == was); assert!(served.lock().unwrap().log.is_empty(), "nothing asked for");
        assert!(im.whole(&t, &url, false).unwrap().bytes == now);
        assert!(im.whole(&t, &url, true).unwrap().bytes == was, "and the message still as it was");
    }
    /// `smaller` gives what the image crate's filter gives, for wide, tall, thin and see-through pictures.
    #[test] fn a_smaller_copy_is_the_image_crates() {
        use image::{DynamicImage, RgbImage, RgbaImage, imageops::FilterType::CatmullRom};
        let v = |x: u32, y: u32, c: u32| ((x * (7 + c) ^ y * 13) % 256) as u8;
        for (w, h, side) in [(640, 400, 160), (401, 903, 100), (1000, 9, 480), (700, 700, 699)] {
            for full in [DynamicImage::ImageRgb8(RgbImage::from_fn(w, h, |x, y| image::Rgb([v(x, y, 0), v(x, y, 1), v(x, y, 2)]))), DynamicImage::ImageRgba8(RgbaImage::from_fn(w, h, |x, y| image::Rgba([v(x, y, 0), v(x, y, 1), v(x, y, 2), v(x, y, 3)])))] {
                let theirs = full.resize(side, side, CatmullRom).into_rgba8(); let ours = smaller(full, side);
                assert_eq!(ours.dimensions(), theirs.dimensions());
                let most = ours.as_raw().iter().zip(theirs.as_raw()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                assert!(most <= 1, "{w}x{h} to {side}: off by {most}");
            }
        }
    }
    #[test] fn a_download_that_was_cut_off_is_not_kept() {
        let served = Arc::new(Mutex::new(Served::default())); let t = small_hub(served.clone());
        let url = "/message-image?entry=e&path=%2Fa.png".to_string();
        { let mut s = served.lock().unwrap(); s.files.insert(url.clone(), png(7)); s.cut = true; }
        let im = Images::default(); let urls = [url];
        assert_ne!(pass(&im, &t, &urls)[0], vec![7; 64 * 64 * 4]);
        served.lock().unwrap().cut = false;
        assert_eq!(pass(&im, &t, &urls)[0], vec![7; 64 * 64 * 4]);
    }

    /// A 4000 x 2000 picture in an 1000 x 600 area on a 2x screen: fitted, zoomed at the pointer, panned and kept on screen.
    fn g() -> Geom { Geom { pic: (4000., 2000.), area: (1000., 600.), actual: 0.5 } }
    /// A 4096 x 64 picture comes through the cache at 2048 px: the cache says so, and Save image as writes the 4096 px file the hub serves,
    /// byte for byte; a picture kept as it came is written from the copy in hand, with no second fetch.
    #[test] fn saving_writes_the_original_not_the_smaller_copy() {
        use image::ImageEncoder;
        let mut big = Vec::new();
        image::codecs::png::PngEncoder::new_with_quality(
            &mut big,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::NoFilter,
        ).write_image(&vec![90u8; 4096 * 64 * 4], 4096, 64, image::ExtendedColorType::Rgba8).unwrap();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let addr = l.local_addr().unwrap().to_string();
        let served = big.clone(); let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0)); let h2 = hits.clone();
        std::thread::spawn(move || { for c in l.incoming() { let Ok(mut s) = c else { continue }; h2.fetch_add(1, std::sync::atomic::Ordering::SeqCst); let mut b = [0u8; 2048]; let _ = s.read(&mut b);
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", served.len()); let _ = s.write_all(&served); } });
        let t = Target { addr, token: "t".into(), tls: false }; let url = "/message-image?entry=e&path=%2Fbig.png";
        let im = Images::default(); im.frame(); let _ = im.get(Some(&t), url);
        for _ in 0..1200 { if !im.loading() { break; } std::thread::sleep(Duration::from_millis(25)); }
        let kept = match im.get(Some(&t), url) {
            Slot::Ready(kept) => kept,
            Slot::Loading | Slot::Pending => panic!("not fetched: still loading after 30s"),
            Slot::Failed => panic!("not fetched: fetch failed"),
        };
        assert_eq!(dims(&kept.bytes), Some((MAX_SIDE, 32)), "kept smaller"); assert_eq!(im.shrunk(url), Some((4096, 64)));
        let save = Save { img: kept.clone(), name: "big.png".into(), src: Some((t.clone(), url.into())), shrunk: im.shrunk(url).is_some(), sent: true };
        let dir = crate::tmp::dir("img-save");
        let out = dir.join(save_name(&save.name, kept.format)); im.save_to(&save, &out).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), big, "the file as the hub has it, at 4096 x 64");
        // as it came: no fetch, the bytes in hand
        let before = hits.load(std::sync::atomic::Ordering::SeqCst);
        let small = Save { img: Arc::new(Image::from_bytes(ImageFormat::Png, vec![1, 2, 3])), name: "s".into(), src: Some((t, url.into())), shrunk: false, sent: true };
        assert_eq!(im.original(&small).unwrap().bytes, vec![1, 2, 3]); assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), before);
        // kept smaller with no hub to ask: refused, never the smaller copy
        assert!(im.original(&Save { src: None, shrunk: true, ..small }).is_err());
    }

    /// What Linux programs are offered for a copied picture (vendor/gpui clipboard_offer.rs): upstream gpui offered every item as text only,
    /// so a copied picture was an empty string there.
    #[cfg(target_os = "linux")]
    mod linux_offers {
        
    }

    #[test]
    fn evict_stale_retires_offscreen_images_and_keeps_current_frame() {
        let im = Images::default();
        let dummy = Arc::new(Image::from_bytes(ImageFormat::Png, vec![1, 2, 3, 4]));
        {
            let mut st = im.s.0.lock().unwrap();
            st.tick = 5;
            st.items.insert("/old".into(), Entry { slot: Slot::Ready(dummy.clone()), used: 1, bytes: 8 << 20, ..Default::default() });
            st.items.insert("/cur".into(), Entry { slot: Slot::Ready(dummy), used: 5, bytes: 4 << 20, ..Default::default() });
        }
        assert_eq!(im.bytes(), 12 << 20);
        im.evict_stale(4 << 20);
        assert_eq!(im.bytes(), 4 << 20);
        assert!(im.peek("/old").is_none());
        assert!(im.peek("/cur").is_some());
    }

    #[test]
    fn malformed_jpeg_and_huge_png_headers_do_not_overflow_or_misread_scan_data() {
        // JPEG segment with len < 2 must be rejected, and SOS (0xDA) stops before entropy-coded bytes that look like SOF0
        let bad_len = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x01, 0xFF, 0xC0, 0, 17, 8, 0x01, 0x00, 0x01, 0x00, 3];
        assert_eq!(dims(&bad_len), None);
        let sos_fake_sof = [0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0, 17, 8, 0x01, 0x00, 0x01, 0x00, 3];
        assert_eq!(dims(&sos_fake_sof), None);
        // Crafted PNG IHDR claiming 0x8000_0000 x 0x8000_0000: w * h * 4 = 2^64 would overflow usize without saturating math
        let mut huge_png = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        huge_png.extend(0x8000_0000u32.to_be_bytes());
        huge_png.extend(0x8000_0000u32.to_be_bytes());
        let img = Image::from_bytes(ImageFormat::Png, huge_png);
        assert_eq!(decoded_bytes(&img, 1), usize::MAX);
        // Non-finite zoom/pan inputs never poison Zoom state
        let g = g();
        let z = Zoom::default().actual((0., 0.), &g);
        assert_eq!(z.pan((f32::NAN, 10.), &g), z);
        assert_eq!(z.pan((10., f32::INFINITY), &g), z);
        assert_eq!(z.to(1.0, (f32::NAN, 0.), &g), z);
    }
}
