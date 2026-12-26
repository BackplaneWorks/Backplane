//! `/blob/<sha256>?side=640|960|1440`: a still picture made small enough for a thread, its longest side in real pixels.
//!
//! The answer is `image/jpeg` (`image/png` where the picture has real transparency) or the original: anything this file does not surely do
//! right, or not within a second, goes out as it is. A hub from before this ignores the parameter and sends the original too.
//! Copies are made by at most two threads of lowest priority, only for a hash this home already registered (files/blob.rs), and kept in
//! `<home>/cache/blob-small` (KEEP_BYTES, the longest unused out first; not part of a home's move, net/homemove.rs).
//! Off: `BACKPLANE_NO_SMALL_PICTURES=1`.
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, OnceLock},
    time::{Duration, SystemTime},
};
use tokio::sync::oneshot;

pub const SIDES: [u32; 3] = [640, 960, 1440];
/// A smaller file is not worth the work.
const MIN_BYTES: u64 = 40 << 10;
const MAX_BYTES: u64 = 16 << 20;
const MAX_PIXELS: u64 = 24_000_000;
const MAX_EDGE: u32 = 20_000;
/// Above this one picture is made at a time.
const BIG_PIXELS: u64 = 8_000_000;
/// How long a request waits for its copy; after it, the original (the copy is still made, for the next one).
const WAIT: Duration = Duration::from_secs(1);
const MAX_QUEUE: usize = 32;
const THREADS: usize = 2;
/// A thread with nothing to do ends after this long.
const IDLE: Duration = Duration::from_secs(20);
const KEEP_BYTES: u64 = 64 << 20;
/// A copy nobody asked for in this long goes with the next one made: a deleted thread's pictures do not stay for years.
const KEEP_UNUSED: Duration = Duration::from_secs(30 * 24 * 3600);
/// The part of a file its header is looked for in (a phone's photo has its EXIF and colour profile before its size).
const HEAD: u64 = 256 << 10;
const MAX_ICC: usize = 16 << 10;
const QUALITY: u8 = 85;

/// The side asked for: exactly one `side`, exactly one of SIDES as it is written there. Anything else is no side: the original.
pub fn side_of(target: &str) -> Option<u32> {
    let mut asked = target.split_once('?')?.1.split('&').filter(|kv| kv.split('=').next() == Some("side"));
    let v = asked.next()?.strip_prefix("side=")?;
    if asked.next().is_some() { return None }
    SIDES.into_iter().find(|s| s.to_string() == v)
}

pub fn off() -> bool { std::env::var_os("BACKPLANE_NO_SMALL_PICTURES").is_some_and(|v| !v.is_empty() && v != "0") }

#[derive(Clone, Debug, PartialEq)]
pub struct Small { pub ctype: &'static str, pub body: Vec<u8> }

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key { home: PathBuf, sha: String, side: u32 }

/// The file a copy was made from, as it was: a changed one has another stamp, and its copy is not used.
#[derive(Clone, PartialEq, Eq)]
struct Source { path: PathBuf, len: u64, mtime: u128 }
impl Source {
    fn of(path: &Path) -> Option<Source> {
        let m = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
        let mtime = m.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_nanos();
        Some(Source { path: path.to_path_buf(), len: m.len(), mtime })
    }
    fn stamp(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(self.path.as_os_str().as_encoded_bytes()); h.update([0]); h.update(self.len.to_le_bytes()); h.update(self.mtime.to_le_bytes());
        h.finalize().into()
    }
}

struct Job { key: Key, src: Source, big: bool }
#[derive(Default)]
struct Pool {
    queue: VecDeque<Job>,
    /// who waits for each picture queued or being made
    waiting: HashMap<Key, Vec<oneshot::Sender<Arc<Option<Small>>>>>,
    threads: usize,
    big: bool,
    /// looked at and better sent as they are
    never: HashSet<Key>,
}
fn pool() -> &'static (Mutex<Pool>, Condvar) {
    static P: OnceLock<(Mutex<Pool>, Condvar)> = OnceLock::new();
    P.get_or_init(Default::default)
}
fn lock() -> std::sync::MutexGuard<'static, Pool> { pool().0.lock().unwrap_or_else(|e| e.into_inner()) }

enum Look { Original, Kept(Small), Wait(oneshot::Receiver<Arc<Option<Small>>>) }

/// The small copy of a registered file, or None: send the original. The caller has checked who asks and that `sha` is this home's.
pub async fn small(home: &Path, sha: &str, side: u32, path: &Path) -> Option<Small> {
    if off() { return None }
    let (key, path) = (Key { home: home.to_path_buf(), sha: sha.into(), side }, path.to_path_buf());
    match tokio::task::spawn_blocking(move || look(key, &path)).await.ok()? {
        Look::Original => None,
        Look::Kept(s) => Some(s),
        Look::Wait(rx) => tokio::time::timeout(WAIT, rx).await.ok()?.ok().and_then(|s| (*s).clone()),
    }
}

fn look(key: Key, path: &Path) -> Look {
    let Some(src) = Source::of(path).filter(|s| (MIN_BYTES..=MAX_BYTES).contains(&s.len)) else { return Look::Original };
    if let Some(s) = kept(&key, &src) { return Look::Kept(s) }
    if lock().never.contains(&key) { return Look::Original }
    // what goes out as it is, is known from its first bytes: no wait
    let mut head = Vec::new();
    if std::fs::File::open(path).and_then(|f| f.take(HEAD).read_to_end(&mut head)).is_err() { return Look::Original }
    let Some(plan) = plan(&head, key.side) else { return Look::Original };
    let (tx, rx) = oneshot::channel();
    let mut p = lock();
    if let Some(w) = p.waiting.get_mut(&key) { w.push(tx); return Look::Wait(rx) }
    if p.queue.len() >= MAX_QUEUE { return Look::Original }
    if p.threads < THREADS {
        if std::thread::Builder::new().name("small-pictures".into()).spawn(work).is_err() { return Look::Original }
        p.threads += 1;
    }
    p.waiting.insert(key.clone(), vec![tx]);
    p.queue.push_back(Job { key, src, big: plan.w as u64 * plan.h as u64 > BIG_PIXELS });
    drop(p);
    pool().1.notify_all();
    Look::Wait(rx)
}

fn work() {
    crate::plat::proc::lower_thread_priority_now();
    let mut p = lock();
    loop {
        let next = p.queue.iter().position(|j| !(j.big && p.big));
        let Some(job) = next.and_then(|i| p.queue.remove(i)) else {
            let (q, t) = pool().1.wait_timeout(p, IDLE).unwrap_or_else(|e| e.into_inner());
            p = q;
            if t.timed_out() && p.queue.is_empty() { p.threads -= 1; return }
            continue
        };
        if job.big { p.big = true }
        drop(p);
        // a decoder that panics costs this picture, not the thread. This needs a program that unwinds, as every profile of
        // Cargo.toml does: with `panic = "abort"` there a broken picture would end the hub
        let made = std::panic::catch_unwind(|| run(&job)).unwrap_or(Made::Never);
        p = lock();
        if job.big { p.big = false }
        let small = match made {
            Made::Small(s) => Some(s),
            Made::Never => { if p.never.len() >= 4096 { p.never.clear() } p.never.insert(job.key.clone()); None }
            Made::Failed => None,
        };
        let waiting = p.waiting.remove(&job.key).unwrap_or_default();
        drop(p);
        let small = Arc::new(small);
        for w in waiting { let _ = w.send(small.clone()); }
        pool().1.notify_all();
        p = lock();
    }
}

enum Made { Small(Small), Never, Failed }

fn run(job: &Job) -> Made {
    #[cfg(test)] tests::before(&job.key.home);
    let Ok(bytes) = std::fs::read(&job.src.path) else { return Made::Failed };
    // the file as it was looked at, and the one the hash names
    if bytes.len() as u64 != job.src.len || hex::encode(Sha256::digest(&bytes)) != job.key.sha { return Made::Failed }
    let Some(s) = make(&bytes, job.key.side) else { return Made::Never };
    if s.body.len() as u64 * 3 > job.src.len * 2 { return Made::Never }
    if Source::of(&job.src.path).as_ref() == Some(&job.src) { keep(&job.key, &job.src, &s) }
    Made::Small(s)
}

// ---- the copies kept ----

fn dir(home: &Path) -> PathBuf { home.join("cache").join("blob-small") }
fn file(key: &Key) -> PathBuf { dir(&key.home).join(format!("{}-{}", key.sha, key.side)) }
const MAGIC: &[u8; 4] = b"BPS1";
/// MAGIC, the source's stamp, the hash of all that follows, `j` or `p`; then the picture.
const HEADER: usize = 4 + 32 + 32 + 1;
fn sum(b: &[u8]) -> [u8; 32] { Sha256::digest(b).into() }

fn kept(key: &Key, src: &Source) -> Option<Small> {
    let p = file(key);
    let mut b = std::fs::read(&p).ok()?;
    // the body's hash: nothing is flushed when it is kept, so after a power cut half of it may be there
    if b.len() <= HEADER || &b[..4] != MAGIC || b[4..36] != src.stamp() || b[36..68] != sum(&b[68..]) { return None }
    let ctype = match b[68] { b'j' => "image/jpeg", b'p' => "image/png", _ => return None };
    // used: not the first to go (once an hour is enough)
    if let Ok(f) = std::fs::OpenOptions::new().append(true).open(&p) {
        if f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > Duration::from_secs(3600)) { let _ = f.set_modified(SystemTime::now()); }
    }
    b.drain(..HEADER);
    Some(Small { ctype, body: b })
}

fn keep(key: &Key, src: &Source, s: &Small) {
    use crate::plat::fs::{OpenOptionsExt, PermissionsExt};
    let d = dir(&key.home);
    if std::fs::create_dir_all(&d).is_err() || std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).is_err() { return }
    let tmp = d.join(format!(".{}-{}.tmp", key.sha, key.side)); // one picture is made once at a time
    let wrote = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        let body = [if s.ctype == "image/png" { &b"p"[..] } else { b"j" }, &s.body].concat();
        f.write_all(MAGIC)?; f.write_all(&src.stamp())?; f.write_all(&sum(&body))?; f.write_all(&body)?;
        drop(f);
        crate::plat::fs::rename(&tmp, &file(key))
    })();
    if wrote.is_err() { let _ = std::fs::remove_file(&tmp); return }
    trim(&d, KEEP_BYTES);
}

/// What was unused for KEEP_UNUSED goes; then, over `most` bytes, the longest unused, down to three quarters of it.
fn trim(d: &Path, most: u64) {
    let Ok(rd) = std::fs::read_dir(d) else { return };
    let mut all: Vec<(SystemTime, u64, PathBuf)> = rd.flatten().filter_map(|e| { let m = e.metadata().ok()?; Some((m.modified().ok()?, m.len(), e.path())) }).collect();
    all.retain(|(used, _, p)| !(used.elapsed().is_ok_and(|a| a > KEEP_UNUSED) && std::fs::remove_file(p).is_ok()));
    let mut sum: u64 = all.iter().map(|x| x.1).sum();
    if sum <= most { return }
    all.sort();
    for (_, len, p) in all { if sum <= most / 4 * 3 { break } if std::fs::remove_file(&p).is_ok() { sum -= len } }
}

// ---- what a file is, from its header ----

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind { Png, Jpeg, Webp }
/// A picture this file makes smaller: its size as stored, and how it is turned to be seen (EXIF, 1 to 8).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Plan { kind: Kind, w: u32, h: u32, turn: u8 }

fn be16(b: &[u8], i: usize) -> Option<u32> { Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?) as u32) }
fn be32(b: &[u8], i: usize) -> Option<u32> { Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?)) }
fn le32(b: &[u8], i: usize) -> Option<u32> { Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?)) }
fn le24(b: &[u8], i: usize) -> Option<u32> { let x = b.get(i..i + 3)?; Some(x[0] as u32 | (x[1] as u32) << 8 | (x[2] as u32) << 16) }

fn plan(b: &[u8], side: u32) -> Option<Plan> {
    let p = match super::webimg::kind(b)? { "image/png" => png_plan(b), "image/jpeg" => jpeg_plan(b), "image/webp" => webp_plan(b), _ => None }?;
    let longest = p.w.max(p.h);
    (p.w > 0 && p.h > 0 && longest <= MAX_EDGE && longest > side && p.w as u64 * p.h as u64 <= MAX_PIXELS && (1..=8).contains(&p.turn)).then_some(p)
}

/// The Orientation of a TIFF block: 1 when it says none; None when it cannot be read.
fn tiff_turn(t: &[u8]) -> Option<u8> {
    let le = match t.get(..4)? { b"II*\0" => true, b"MM\0*" => false, _ => return None };
    let u16_ = |i: usize| -> Option<u32> { let x: [u8; 2] = t.get(i..i + 2)?.try_into().ok()?; Some(if le { u16::from_le_bytes(x) } else { u16::from_be_bytes(x) } as u32) };
    let ifd = if le { le32(t, 4)? } else { be32(t, 4)? } as usize;
    for i in 0..u16_(ifd)? as usize {
        let e = ifd + 2 + i * 12;
        if u16_(e)? == 0x0112 { return (u16_(e + 2)? == 3).then(|| u16_(e + 8)).flatten().and_then(|v| u8::try_from(v).ok()) }
    }
    Some(1)
}

fn png_plan(b: &[u8]) -> Option<Plan> {
    let (mut at, mut size, mut srgb, mut icc) = (8usize, None, false, false);
    let mut gamma_ok = true;
    loop {
        let (len, kind) = (be32(b, at)? as usize, b.get(at + 4..at + 8)?);
        let body = at + 8;
        match kind {
            b"IHDR" => size = Some((be32(b, body)?, be32(b, body + 4)?)),
            b"IDAT" => break,
            // moving pictures, and colours described in a way that is not carried over
            b"acTL" | b"cICP" | b"mDCv" | b"cLLi" => return None,
            b"sRGB" => srgb = true,
            b"iCCP" => icc = true,
            b"gAMA" => gamma_ok &= (44_000..=47_000).contains(&be32(b, body)?),
            b"cHRM" => for (i, want) in [31270u32, 32900, 64000, 33000, 30000, 60000, 15000, 6000].into_iter().enumerate() { gamma_ok &= be32(b, body + i * 4)?.abs_diff(want) <= 1000 },
            b"eXIf" => if tiff_turn(b.get(body..body.checked_add(len)?)?)? != 1 { return None },
            _ => {}
        }
        at = body.checked_add(len)?.checked_add(4)?;
    }
    if !gamma_ok && !srgb && !icc { return None }
    let (w, h) = size?;
    Some(Plan { kind: Kind::Png, w, h, turn: 1 })
}

fn jpeg_plan(b: &[u8]) -> Option<Plan> {
    let (mut at, mut turn, mut size) = (2usize, 1u8, None);
    let (mut colours, mut adobe) = (0, None);
    // up to the pixels: what says how the colours are stored may stand after the size
    loop {
        if *b.get(at)? != 0xFF { return None }
        while *b.get(at + 1)? == 0xFF { at += 1 }
        let m = b[at + 1];
        let len = be16(b, at + 2)? as usize;
        let body = at + 4;
        match m {
            0xE1 if b.get(body..body + 6) == Some(b"Exif\0\0") => turn = tiff_turn(b.get(body + 6..at + 2 + len)?)?,
            0xEE if b.get(body..body + 5) == Some(b"Adobe") => adobe = Some(*b.get(body + 11)?),
            // baseline, extended, progressive: 8 bits, grey or colour (four channels are for print)
            0xC0..=0xC2 => {
                colours = *b.get(body + 5)?;
                if size.is_some() || *b.get(body)? != 8 || !matches!(colours, 1 | 3) { return None }
                // colours stored as red, green and blue: the decoder takes them for YCbCr
                if colours == 3 && [*b.get(body + 6)?, *b.get(body + 9)?, *b.get(body + 12)?] == *b"RGB" { return None }
                size = Some((be16(b, body + 3)?, be16(b, body + 1)?));
            }
            0xDA => break,
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF | 0xD0..=0xD9 => return None,
            _ => {}
        }
        at += 2 + len;
    }
    // Adobe's mark: 1 is YCbCr, 0 is RGB, and 2 is no three colours at all
    if colours == 3 && adobe.is_some_and(|t| t != 1) { return None }
    let (w, h) = size?;
    Some(Plan { kind: Kind::Jpeg, w, h, turn })
}

fn webp_plan(b: &[u8]) -> Option<Plan> {
    let (w, h) = match b.get(12..16)? {
        b"VP8X" => {
            // animated, or with EXIF, which stands at the file's end
            if b.get(20)? & (0x02 | 0x08) != 0 { return None }
            (le24(b, 24)? + 1, le24(b, 27)? + 1)
        }
        b"VP8L" => { let v = le32(b, 21)?; ((v & 0x3FFF) + 1, (v >> 14 & 0x3FFF) + 1) }
        b"VP8 " => { let v = le32(b, 26)?; (v & 0x3FFF, v >> 16 & 0x3FFF) }
        _ => return None,
    };
    Some(Plan { kind: Kind::Webp, w, h, turn: 1 })
}

// ---- the copy ----

/// `bytes` as a picture whose longest side is `side`; None: send the original.
fn make(bytes: &[u8], side: u32) -> Option<Small> {
    let p = plan(bytes, side)?;
    let (shrunk, icc) = match p.kind { Kind::Png => png(bytes, p, side)?, Kind::Jpeg => jpeg(bytes, p, side)?, Kind::Webp => webp(bytes, p, side)? };
    if icc.as_ref().is_some_and(|i| i.len() > MAX_ICC || i.len() < 128 || &i[16..20] != if shrunk.ch < 3 { b"GRAY" } else { b"RGB " }) { return None }
    let clear = shrunk.clear;
    let (px, w, h, ch) = turned(shrunk.done()?, p.turn);
    let (w16, h16) = (u16::try_from(w).ok()?, u16::try_from(h).ok()?);
    if clear {
        let mut out = Vec::new();
        let mut info = png::Info::with_size(w as u32, h as u32);
        info.color_type = if ch == 2 { png::ColorType::GrayscaleAlpha } else { png::ColorType::Rgba };
        info.bit_depth = png::BitDepth::Eight;
        info.icc_profile = icc.map(Into::into);
        let mut e = png::Encoder::with_info(&mut out, info).ok()?;
        e.set_compression(png::Compression::Best); e.set_adaptive_filter(png::AdaptiveFilterType::Adaptive);
        let mut wr = e.write_header().ok()?; wr.write_image_data(&px).ok()?; wr.finish().ok()?;
        return Some(Small { ctype: "image/png", body: out })
    }
    let (px, color) = match ch {
        1 => (px, jpeg_encoder::ColorType::Luma),
        2 => (px.chunks_exact(2).map(|c| c[0]).collect(), jpeg_encoder::ColorType::Luma),
        3 => (px, jpeg_encoder::ColorType::Rgb),
        _ => (px, jpeg_encoder::ColorType::Rgba), // alpha is 255 everywhere, and left out by the encoder
    };
    let mut out = Vec::new();
    let mut e = jpeg_encoder::Encoder::new(&mut out, QUALITY);
    e.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1); // full colour: red and blue text on a dark ground stays sharp
    e.set_optimized_huffman_tables(true);
    if let Some(i) = icc { e.add_icc_profile(&i).ok()?; }
    e.encode(&px, w16, h16, color).ok()?;
    Some(Small { ctype: "image/jpeg", body: out })
}

fn png(b: &[u8], p: Plan, side: u32) -> Option<(Shrink, Option<Vec<u8>>)> {
    let mut d = png::Decoder::new_with_limits(b, png::Limits { bytes: MAX_PIXELS as usize * 4 + (8 << 20) });
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info().ok()?;
    let (color, depth) = r.output_color_type();
    if depth != png::BitDepth::Eight || (r.info().width, r.info().height) != (p.w, p.h) { return None }
    let ch = match color { png::ColorType::Grayscale => 1, png::ColorType::GrayscaleAlpha => 2, png::ColorType::Rgb => 3, png::ColorType::Rgba => 4, _ => return None };
    let icc = r.info().icc_profile.as_ref().map(|i| i.to_vec());
    let mut s = Shrink::new(p.w, p.h, ch, side);
    if r.info().interlaced {
        let mut px = vec![0; r.output_buffer_size()];
        r.next_frame(&mut px).ok()?;
        for row in px.chunks_exact(p.w as usize * ch) { s.row(row) }
    } else { while let Some(row) = r.next_row().ok()? { s.row(row.data()) } } // one line at a time: a large screenshot costs no memory
    Some((s, icc))
}

fn jpeg(b: &[u8], p: Plan, side: u32) -> Option<(Shrink, Option<Vec<u8>>)> {
    use zune_core::{colorspace::ColorSpace, options::DecoderOptions};
    let o = DecoderOptions::default().set_max_width(p.w as usize).set_max_height(p.h as usize).set_strict_mode(true).jpeg_set_max_scans(64).jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut d = zune_jpeg::JpegDecoder::new_with_options(b, o);
    d.decode_headers().ok()?;
    let grey = d.get_input_colorspace()? == ColorSpace::Luma;
    if grey { let o = d.get_options().jpeg_set_out_colorspace(ColorSpace::Luma); d.set_options(o) }
    let px = d.decode().ok()?;
    let ch = if grey { 1 } else { 3 };
    if d.dimensions()? != (p.w as usize, p.h as usize) || px.len() != p.w as usize * p.h as usize * ch { return None }
    let mut s = Shrink::new(p.w, p.h, ch, side);
    for row in px.chunks_exact(p.w as usize * ch) { s.row(row) }
    Some((s, d.icc_profile()))
}

fn webp(b: &[u8], p: Plan, side: u32) -> Option<(Shrink, Option<Vec<u8>>)> {
    let mut d = image_webp::WebPDecoder::new(Cursor::new(b)).ok()?;
    d.set_memory_limit(MAX_PIXELS as usize * 4);
    if d.is_animated() || d.dimensions() != (p.w, p.h) { return None }
    let icc = d.icc_profile().ok()?;
    let ch = if d.has_alpha() { 4 } else { 3 };
    let mut px = vec![0; d.output_buffer_size().filter(|n| *n == p.w as usize * p.h as usize * ch)?];
    d.read_image(&mut px).ok()?;
    let mut s = Shrink::new(p.w, p.h, ch, side);
    for row in px.chunks_exact(p.w as usize * ch) { s.row(row) }
    Some((s, icc))
}

/// Which old pixels a new one is made of, and how much of each (they add up to 1).
fn spans(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
    let step = from as f64 / to as f64;
    (0..to).map(|i| {
        let (a, b) = (i as f64 * step, ((i + 1) as f64 * step).min(from as f64));
        let (first, last) = (a as usize, (b.ceil() as usize).clamp(a as usize + 1, from));
        (first, (first..last).map(|x| ((b.min(x as f64 + 1.0) - a.max(x as f64)) / (b - a)) as f32).collect())
    }).collect()
}

/// Lines in, a smaller picture out: each new pixel is the average of the area it covers, colours weighted by how solid they are.
struct Shrink { ch: usize, w: usize, h: usize, across: Vec<(usize, Vec<f32>)>, down: Vec<(usize, Vec<f32>)>, y: usize, at: usize, line: Vec<f32>, acc: Vec<f32>, out: Vec<u8>, clear: bool }
impl Shrink {
    fn new(w: u32, h: u32, ch: usize, side: u32) -> Shrink {
        let k = side as f64 / w.max(h) as f64;
        let (nw, nh) = (((w as f64 * k).round() as usize).max(1), ((h as f64 * k).round() as usize).max(1));
        Shrink { ch, w: nw, h: nh, across: spans(w as usize, nw), down: spans(h as usize, nh), y: 0, at: 0, line: vec![0.0; nw * ch], acc: vec![0.0; nw * ch], out: Vec::with_capacity(nw * nh * ch), clear: false }
    }
    fn row(&mut self, px: &[u8]) {
        if self.at >= self.h { return }
        let ch = self.ch;
        let alpha = ch == 2 || ch == 4;
        if alpha && !self.clear { self.clear = px.chunks_exact(ch).any(|p| p[ch - 1] != 255) }
        for ((first, weights), out) in self.across.iter().zip(self.line.chunks_exact_mut(ch)) {
            let mut sum = [0f32; 4];
            for (p, k) in px[first * ch..].chunks_exact(ch).zip(weights) {
                if alpha { let a = p[ch - 1] as f32 * k; for c in 0..ch - 1 { sum[c] += p[c] as f32 * a } sum[ch - 1] += a }
                else { for c in 0..ch { sum[c] += p[c] as f32 * k } }
            }
            out.copy_from_slice(&sum[..ch]);
        }
        // a line can end one new line and begin the next
        while let Some((first, weights)) = self.down.get(self.at) {
            let Some(k) = self.y.checked_sub(*first).and_then(|i| weights.get(i)) else { break };
            for (a, l) in self.acc.iter_mut().zip(&self.line) { *a += l * k }
            if self.y + 1 < first + weights.len() { break }
            for p in self.acc.chunks_exact_mut(ch) {
                if alpha { let a = p[ch - 1]; for c in &mut p[..ch - 1] { *c = if a > 0.0 { *c / a } else { 0.0 } } }
                self.out.extend(p.iter().map(|v| (v + 0.5) as u8));
                p.fill(0.0);
            }
            self.at += 1;
        }
        self.y += 1;
    }
    /// Pixels, width, height, channels; None when lines were missing.
    fn done(self) -> Option<(Vec<u8>, usize, usize, usize)> { (self.at == self.h).then_some((self.out, self.w, self.h, self.ch)) }
}

/// The picture as EXIF says it is seen.
fn turned((px, w, h, ch): (Vec<u8>, usize, usize, usize), turn: u8) -> (Vec<u8>, usize, usize, usize) {
    if turn == 1 { return (px, w, h, ch) }
    let (nw, nh) = if turn >= 5 { (h, w) } else { (w, h) };
    let mut out = Vec::with_capacity(px.len());
    for y in 0..nh { for x in 0..nw {
        let (sx, sy) = match turn { 2 => (w - 1 - x, y), 3 => (w - 1 - x, h - 1 - y), 4 => (x, h - 1 - y), 5 => (y, x), 6 => (y, h - 1 - x), 7 => (w - 1 - y, h - 1 - x), _ => (w - 1 - y, x) };
        let i = (sy * w + sx) * ch;
        out.extend_from_slice(&px[i..i + ch]);
    } }
    (out, nw, nh, ch)
}

#[cfg(test)]
#[path = "blobsmall_tests.rs"]
pub(crate) mod tests;
