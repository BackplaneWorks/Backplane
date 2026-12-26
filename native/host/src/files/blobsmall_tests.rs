use super::*;
use crate::{api::HttpHandler, auth::Req, files::blob, hub::{Cfg, Hub}, presenter::Canned};
use serde_json::json;

/// How long making a picture waits first, by home; panics when it is u64::MAX.
static BEFORE: Mutex<Vec<(PathBuf, u64)>> = Mutex::new(Vec::new());
static MADE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// The nice value of the thread that makes pictures, by home.
#[cfg(target_os = "linux")] static NICE: Mutex<Vec<(PathBuf, i32)>> = Mutex::new(Vec::new());
#[cfg(target_os = "linux")] fn nice() -> i32 { unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) } }
pub(crate) fn before(home: &Path) {
    #[cfg(target_os = "linux")] NICE.lock().unwrap().push((home.into(), nice()));
    MADE.lock().unwrap().push(home.into());
    let ms = BEFORE.lock().unwrap().iter().find(|x| x.0 == home).map(|x| x.1);
    match ms { Some(u64::MAX) => panic!("a decoder that panics"), Some(ms) => std::thread::sleep(Duration::from_millis(ms)), None => {} }
}
/// How long a request waits for its copy: as shipped where making it is slowed down, else long enough for any machine.
pub(crate) fn wait(home: &Path) -> Duration { if BEFORE.lock().unwrap().iter().any(|x| x.0 == home && x.1 != u64::MAX) { WAIT } else { Duration::from_secs(60) } }
fn made(home: &Path) -> usize { MADE.lock().unwrap().iter().filter(|h| *h == home).count() }

async fn hub(dir: &Path) -> Arc<Hub> {
    Hub::start(Cfg { home: dir.into(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap()
}
async fn get(h: &Arc<Hub>, target: &str, inm: &str) -> crate::api::HttpReply {
    let hd = if inm.is_empty() { vec![] } else { vec![("If-None-Match".into(), inm.into())] };
    blob::BlobHttp.call(h, &Req::new("GET", target, hd)).await
}

/// Colours that change everywhere, so that a PNG of it is large.
fn px(w: usize, h: usize, ch: usize, alpha: u8) -> Vec<u8> {
    let mut s = 7u32; let mut o = Vec::with_capacity(w * h * ch);
    for y in 0..h { for x in 0..w { s = s.wrapping_mul(1664525).wrapping_add(1013904223); let n = (s >> 28) as usize;
        let p = [(x * 255 / w + n).min(255) as u8, (y * 255 / h + n).min(255) as u8, 128 + n as u8, alpha];
        if ch < 3 { o.push(p[0]); if ch == 2 { o.push(alpha) } } else { o.extend(&p[..ch]) }
    } }
    o
}
fn png_of(w: usize, h: usize, ch: usize, data: &[u8], extra: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, w as u32, h as u32);
    e.set_color([png::ColorType::Grayscale, png::ColorType::GrayscaleAlpha, png::ColorType::Rgb, png::ColorType::Rgba][ch - 1]); e.set_depth(png::BitDepth::Eight);
    let mut wr = e.write_header().unwrap();
    for (k, v) in extra { wr.write_chunk(png::chunk::ChunkType(**k), v).unwrap(); }
    wr.write_image_data(data).unwrap(); wr.finish().unwrap(); out
}
/// Colour, or grey for one channel.
fn jpeg_of(w: usize, h: usize, ch: usize, data: &[u8], exif: Option<&[u8]>) -> Vec<u8> {
    let mut b = crate::files::jpegenc::encode(data, w, h, ch, &[]).unwrap();
    // behind the JFIF header
    if let Some(x) = exif { b.splice(20..20, [&[0xFF, 0xE1][..], &(x.len() as u16 + 8).to_be_bytes(), b"Exif\0\0", x].concat()); }
    b
}
/// 1000 x 800 in four parts: a grey one four times as high of one colour, its blocks shared out (all but the first say "as before").
fn four_colours() -> Vec<u8> {
    let mut b = jpeg_of(1000, 3200, 1, &vec![90; 1000 * 3200], None);
    let sof = b.windows(2).position(|x| x == [0xFF, 0xC0]).unwrap();
    b.splice(sof..sof + 13, [&[0xFF, 0xC0, 0, 20, 8, 800u16.to_be_bytes()[0], 800u16.to_be_bytes()[1], 1000u16.to_be_bytes()[0], 1000u16.to_be_bytes()[1], 4][..], &[1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0, 4, 0x11, 0]].concat());
    let sos = b.windows(2).position(|x| x == [0xFF, 0xDA]).unwrap();
    b.splice(sos..sos + 10, [0xFF, 0xDA, 0, 14, 4, 1, 0, 2, 0, 3, 0, 4, 0, 0, 63, 0]); b
}
fn exif(turn: u8) -> Vec<u8> { [&b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0"[..], &[turn, 0, 0, 0, 0, 0, 0, 0]].concat() }
fn seen(s: &Small) -> (Vec<u8>, usize, usize, usize) {
    if s.ctype == "image/jpeg" { let mut d = zune_jpeg::JpegDecoder::new(&s.body[..]); let p = d.decode().unwrap(); let (w, h) = d.dimensions().unwrap(); let ch = p.len() / w / h; return (p, w, h, ch) }
    let mut r = png::Decoder::new(&s.body[..]).read_info().unwrap(); let mut p = vec![0; r.output_buffer_size()]; let i = r.next_frame(&mut p).unwrap(); (p, i.width as usize, i.height as usize, i.color_type.samples())
}

#[test] fn only_one_known_side_written_plainly_counts() {
    for (t, want) in [("/blob/x?side=640", Some(640)), ("/blob/x?a=1&side=960", Some(960)), ("/blob/x?side=1440&b", Some(1440)), ("/blob/x", None), ("/blob/x?side=", None), ("/blob/x?side", None), ("/blob/x?side=641", None),
        ("/blob/x?side=0640", None), ("/blob/x?side=+640", None), ("/blob/x?side=640 ", None), ("/blob/x?side=%36%34%30", None), ("/blob/x?side=640&side=640", None), ("/blob/x?side=640&side", None), ("/blob/x?side=640?x", None), ("/blob/x?Side=640", None), ("/blob/x%3Fside=640", None)] {
        assert_eq!(side_of(t), want, "{t}");
    }
}

#[test] fn the_colours_the_shape_and_grey_stay() {
    let (w, h) = (1500, 1000);
    for ch in 1..=4 {
        let s = make(&png_of(w, h, ch, &px(w, h, ch, 255), &[]), 960).unwrap();
        assert_eq!(s.ctype, "image/jpeg", "{ch} channels, opaque");
        let (p, sw, sh, sch) = seen(&s);
        assert_eq!((sw, sh), (960, 640)); assert_eq!(sch, if ch < 3 { 1 } else { 3 });
        let at = |x: usize, y: usize, c: usize| p[(y * sw + x) * sch + c] as i32;
        assert!(at(10, 300, 0) < 25 && at(950, 300, 0) > 240, "{ch}: {} {}", at(10, 300, 0), at(950, 300, 0));
        if ch > 2 { assert!(at(400, 5, 1) < 25 && at(400, 635, 1) > 240 && (at(400, 300, 2) - 135).abs() < 6) }
    }
}

#[test] fn transparency_stays_and_clear_pixels_do_not_stain() {
    // a red disc's half on clear green: the edge must not turn green
    let (w, h) = (1400, 1400);
    let d: Vec<u8> = (0..w * h).flat_map(|i| if i % w < 701 { [200, 10, 10, 255] } else { [0, 255, 0, 0] }).collect();
    let s = make(&png_of(w, h, 4, &d, &[]), 640).unwrap();
    assert_eq!(s.ctype, "image/png");
    let (p, sw, _, ch) = seen(&s); assert_eq!((sw, ch), (640, 4));
    let row = &p[..sw * 4];
    assert_eq!(&row[..4], &[200, 10, 10, 255]); assert_eq!(row[4 * 639 + 3], 0);
    let edge = row.chunks_exact(4).find(|p| p[3] > 0 && p[3] < 255).expect("a half clear pixel"); assert_eq!(&edge[..3], &[200, 10, 10]);
}

#[test] fn a_photo_is_turned_as_its_exif_says() {
    // the stored picture that each turn shows as: red left top, green right top, blue left bottom, white right bottom
    let want = |x: f32, y: f32| -> [u8; 3] { match (x < 0.5, y < 0.5) { (true, true) => [255, 0, 0], (false, true) => [0, 255, 0], (true, false) => [0, 0, 255], _ => [255, 255, 255] } };
    for turn in 1..=8u8 {
        let (vw, vh) = (1200usize, 900usize); // as seen
        let (w, h) = if turn >= 5 { (vh, vw) } else { (vw, vh) };
        let mut d = vec![0u8; w * h * 3];
        for y in 0..h { for x in 0..w {
            let (fx, fy) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            // where EXIF says the stored point is seen
            let (vx, vy) = match turn { 1 => (fx, fy), 2 => (1.0 - fx, fy), 3 => (1.0 - fx, 1.0 - fy), 4 => (fx, 1.0 - fy), 5 => (fy, fx), 6 => (1.0 - fy, fx), 7 => (1.0 - fy, 1.0 - fx), _ => (fy, 1.0 - fx) };
            d[(y * w + x) * 3..][..3].copy_from_slice(&want(vx, vy));
        } }
        let s = make(&jpeg_of(w, h, 3, &d, Some(&exif(turn))), 640).unwrap();
        let (p, sw, sh, _) = seen(&s); assert_eq!((sw, sh), (640, 480), "turn {turn}");
        for (x, y) in [(100, 100), (540, 100), (100, 380), (540, 380)] {
            let got = &p[(y * sw + x) * 3..][..3]; let w = want(x as f32 / 640.0, y as f32 / 480.0);
            assert!(got.iter().zip(w).all(|(a, b)| a.abs_diff(b) < 8), "turn {turn} at {x},{y}: {got:?} not {w:?}");
        }
    }
    for bad in [&exif(0)[..], &exif(9), b"II*\0", b"nonsense"] { assert!(make(&jpeg_of(1200, 900, 3, &px(1200, 900, 3, 255), Some(bad)), 640).is_none(), "{bad:?}") }
}

/// A JPEG whose three colours are stored as they are, not as YCbCr; `names` are its components, `adobe` the transform its mark gives.
fn rgb_jpeg(d: &[u8], names: &[u8; 3], adobe: Option<u8>, mark_last: bool) -> Vec<u8> {
    let b = jpeg_of(1000, 800, 3, d, None);
    let mark = adobe.map_or(vec![], |t| [&[0xFF, 0xEE, 0, 14][..], b"Adobe", &[0, 100, 0, 0, 0, 0, t]].concat());
    let (mut out, mut at) = (b[..2].to_vec(), 2);
    if !mark_last { out.extend(&mark) }
    loop {
        let (m, end) = (b[at + 1], at + 2 + be16(&b, at + 2).unwrap() as usize); let mut seg = b[at..end].to_vec();
        if matches!(m, 0xC0..=0xC2) { for i in 0..3 { seg[10 + i * 3] = names[i] } }
        if m == 0xDA { for i in 0..3 { seg[5 + i * 2] = names[i] } if mark_last { out.extend(&mark) } }
        if m != 0xE0 { out.extend(seg) } // without the JFIF mark, which says YCbCr
        at = end; if m == 0xDA { out.extend(&b[at..]); return out }
    }
}

#[test] fn a_jpeg_stored_as_rgb_stays_the_original() {
    // this green is stored as Y 200, Cb 110, Cr 90; as red, green and blue these numbers are a pink
    let d = [147u8, 233, 168].repeat(1000 * 800);
    // what the decoder makes of it when it is let through
    let decoded = |b: &[u8]| jpeg(b, Plan { kind: Kind::Jpeg, w: 1000, h: 800, turn: 1 }, 640).and_then(|(s, _)| s.done()).map(|(p, ..)| [p[0], p[1], p[2]]);
    for (what, names, adobe, last) in [("named R, G, B", b"RGB", None, false), ("Adobe 0", b"\x01\x02\x03", Some(0), false), ("Adobe 0 after the size", b"\x01\x02\x03", Some(0), true), ("Adobe 0, named R, G, B", b"RGB", Some(0), false), ("Adobe 2", b"\x01\x02\x03", Some(2), false)] {
        let b = rgb_jpeg(&d, names, adobe, last);
        println!("{what}: decoded {:?}, right is [200, 110, 90]", decoded(&b));
        assert!(make(&b, 640).is_none(), "{what}");
        // this one is why: the names are not looked at
        if what == "named R, G, B" { assert_ne!(decoded(&b).map(|p| p[1] < 140), Some(true), "the decoder does it right now") }
    }
    // the same picture as YCbCr, with the mark and without
    assert!(make(&jpeg_of(1000, 800, 3, &d, None), 640).is_some());
    for adobe in [None, Some(1)] { assert!(make(&rgb_jpeg(&d, b"\x01\x02\x03", adobe, false), 640).is_some(), "{adobe:?}") }
}

#[test] fn what_is_not_surely_right_stays_the_original() {
    let d = px(1000, 800, 3, 255);
    let ok = png_of(1000, 800, 3, &d, &[]); assert!(make(&ok, 640).is_some());
    assert!(make(&ok, 1440).is_none(), "smaller than asked"); assert!(plan(&png_of(960, 300, 3, &px(960, 300, 3, 255), &[]), 960).is_none(), "as large as asked");
    let mut actl = 1u32.to_be_bytes().to_vec(); actl.extend(0u32.to_be_bytes());
    for (k, v) in [(b"acTL", actl), (b"cICP", vec![9, 16, 0, 1]), (b"gAMA", 100_000u32.to_be_bytes().to_vec()), (b"eXIf", exif(6)), (b"eXIf", b"bad".to_vec())] { assert!(make(&png_of(1000, 800, 3, &d, &[(k, &v)]), 640).is_none(), "{}", String::from_utf8_lossy(k)) }
    for (k, v) in [(b"gAMA", 45_455u32.to_be_bytes().to_vec()), (b"eXIf", exif(1))] { assert!(make(&png_of(1000, 800, 3, &d, &[(k, &v)]), 640).is_some(), "{}", String::from_utf8_lossy(k)) }
    for (what, b) in [("four colours", four_colours()), ("a cut png", ok[..ok.len() / 2].to_vec()), ("gif", [b"GIF89a".to_vec(), vec![0; 60_000]].concat()), ("svg", b"<svg xmlns='http://www.w3.org/2000/svg'/>".repeat(2000)), ("nothing", vec![]), ("noise", px(100, 200, 3, 9))] { assert!(make(&b, 640).is_none(), "{what}") }
    let photo = jpeg_of(1000, 800, 3, &d, None); assert!(make(&photo, 640).is_some());
    // a header that claims far more than there is: refused before a byte is set aside for it
    for (w, h) in [(60_000u32, 60_000u32), (20_001, 10), (0, 900), (6000, 5000)] { let mut b = ok.clone(); b[16..20].copy_from_slice(&w.to_be_bytes()); b[20..24].copy_from_slice(&h.to_be_bytes()); assert!(plan(&b, 640).is_none(), "{w}x{h}") }
    // every cut and many flipped bytes: an answer, never a hang
    let photo = jpeg_of(700, 60, 3, &px(700, 60, 3, 255), None);
    for i in (0..photo.len()).step_by(photo.len() / 60) { let _ = std::panic::catch_unwind(|| make(&photo[..i], 640)); let mut b = photo.clone(); b[i] ^= 0x55; let _ = std::panic::catch_unwind(|| make(&b, 640)); }
}

#[tokio::test(flavor = "multi_thread")] async fn a_small_copy_is_served_kept_and_gone_with_its_file() {
    let dir = crate::plat::tmp::dir("blob-small"); let h = hub(&dir).await;
    let (p, b) = (dir.join("a.png"), png_of(1300, 900, 3, &px(1300, 900, 3, 255), &[]));
    std::fs::write(&p, &b).unwrap(); let (sha, _) = blob::register_file(&dir, p.clone(), "image/png").unwrap();
    // the plain address is what it was
    let o = get(&h, &format!("/blob/{sha}"), "").await; assert_eq!((o.status, o.ctype.as_str(), o.body == b), ("200 OK", "image/png", true));
    let url = format!("/blob/{sha}?side=640");
    let s = get(&h, &url, "").await;
    assert_eq!((s.status, s.ctype.as_str()), ("200 OK", "image/jpeg")); assert!(s.body.len() * 3 <= b.len() * 2);
    assert!(s.extra.contains(&format!("ETag: \"{sha}-640\"\r\n")) && s.extra.contains("private, max-age=31536000, immutable") && s.extra.contains(crate::files::serve::MEDIA_SECURITY_HEADERS), "{}", s.extra);
    assert_eq!(get(&h, &url, &format!("\"{sha}-640\"")).await.status, "304 Not Modified"); assert_eq!(get(&h, &url, &format!("\"{sha}\"")).await.status, "200 OK");
    assert_eq!(get(&h, &url, "").await.body, s.body); assert_eq!(made(&dir), 1, "made once, kept");
    #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let d = super::dir(&dir); assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700); for f in std::fs::read_dir(d).unwrap().flatten() { assert_eq!(f.metadata().unwrap().permissions().mode() & 0o777, 0o600) } }
    // a hash nobody registered here, and a side that is none
    assert_eq!(get(&h, &format!("/blob/{}?side=640", "0".repeat(64)), "").await.status, "404 Not Found"); assert_eq!(get(&h, &format!("/blob/{sha}?side=700"), "").await.body, b);
    // the file changes: the copy is not used, and the hash check refuses as it did
    std::fs::write(&p, png_of(1300, 900, 3, &px(1300, 900, 3, 255).iter().rev().copied().collect::<Vec<_>>(), &[])).unwrap();
    assert_eq!(get(&h, &url, "").await.status, "404 Not Found");
}

#[tokio::test(flavor = "multi_thread")] async fn a_slow_one_gives_the_original_and_the_next_request_the_copy() {
    let dir = crate::plat::tmp::dir("blob-small-slow"); let h = hub(&dir).await; BEFORE.lock().unwrap().push((dir.to_path_buf(), 5000));
    let (p, b) = (dir.join("a.png"), png_of(1300, 900, 3, &px(1300, 900, 3, 255), &[])); std::fs::write(&p, &b).unwrap(); let (sha, _) = blob::register_file(&dir, p, "image/png").unwrap();
    let url = format!("/blob/{sha}?side=960"); let t = std::time::Instant::now();
    let (x, y) = tokio::join!(get(&h, &url, ""), get(&h, &url, ""));
    assert!(t.elapsed() < Duration::from_millis(4500), "waited {:?}", t.elapsed());
    for r in [x, y] { assert_eq!(r.body, b); assert!(r.extra.contains(&format!("ETag: \"{sha}\""))) }
    for _ in 0..600 { if file(&Key { home: dir.to_path_buf(), sha: sha.clone(), side: 960 }).exists() { break } tokio::time::sleep(Duration::from_millis(100)).await }
    let r = get(&h, &url, "").await; assert_eq!(r.ctype, "image/jpeg"); assert_eq!(made(&dir), 1, "asked three times, made once");
}

#[tokio::test(flavor = "multi_thread")] async fn a_panic_costs_one_picture_and_what_is_passed_through_does_not_wait() {
    let dir = crate::plat::tmp::dir("blob-small-panic"); let h = hub(&dir).await; BEFORE.lock().unwrap().push((dir.to_path_buf(), u64::MAX));
    let (p, b) = (dir.join("a.png"), png_of(1300, 900, 3, &px(1300, 900, 3, 255), &[])); std::fs::write(&p, &b).unwrap(); let (sha, _) = blob::register_file(&dir, p, "image/png").unwrap();
    for _ in 0..3 { assert_eq!(get(&h, &format!("/blob/{sha}?side=640"), "").await.body, b) }
    assert_eq!(made(&dir), 1, "not tried again");
    let g = [b"GIF89a".to_vec(), vec![0; 60_000]].concat(); let p = dir.join("a.gif"); std::fs::write(&p, &g).unwrap(); let (sha, _) = blob::register_file(&dir, p, "image/gif").unwrap();
    let r = get(&h, &format!("/blob/{sha}?side=640"), "").await; assert_eq!((r.ctype.as_str(), r.body == g), ("image/gif", true)); assert_eq!(made(&dir), 1, "never queued");
}

#[tokio::test(flavor = "multi_thread")] async fn a_damaged_copy_is_not_served_but_made_again() {
    let dir = crate::plat::tmp::dir("blob-small-damaged"); let h = hub(&dir).await;
    let (p, b) = (dir.join("a.png"), png_of(1300, 900, 3, &px(1300, 900, 3, 255), &[])); std::fs::write(&p, &b).unwrap(); let (sha, _) = blob::register_file(&dir, p, "image/png").unwrap();
    let url = format!("/blob/{sha}?side=640"); let first = get(&h, &url, "").await; assert_eq!(first.ctype, "image/jpeg");
    let f = file(&Key { home: dir.to_path_buf(), sha, side: 640 }); let whole = std::fs::read(&f).unwrap(); let n = whole.len();
    let flipped = |i: usize| { let mut b = whole.clone(); b[i] ^= 1; b };
    let zeros = [&whole[..n / 2], &vec![0; n - n / 2]].concat(); // the length is there, the end was never written
    for (i, bad) in [flipped(n / 2), flipped(68), flipped(n - 1), whole[..n - 1].to_vec(), whole[..n / 2].to_vec(), whole[..69].to_vec(), whole[..20].to_vec(), vec![], zeros].into_iter().enumerate() {
        std::fs::write(&f, bad).unwrap();
        let r = get(&h, &url, "").await; assert!(r.ctype == "image/jpeg" && r.body == first.body, "case {i}");
        assert_eq!(made(&dir), i + 2, "case {i}: made again"); assert!(std::fs::read(&f).unwrap() == whole, "case {i}: kept again");
    }
    assert_eq!(get(&h, &url, "").await.body, first.body); assert_eq!(made(&dir), 10, "a whole one is used");
}

/// Somebody waits for a copy: made behind the hub's own work, but ahead of what agents run (nice 10, plat::proc::lower_priority_now).
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")] async fn a_copy_is_made_a_little_behind_the_hub_not_behind_everything() {
    let dir = crate::plat::tmp::dir("blob-small-nice"); let h = hub(&dir).await; let own = nice();
    let p = dir.join("a.png"); std::fs::write(&p, png_of(1300, 900, 3, &px(1300, 900, 3, 255), &[])).unwrap(); let (sha, _) = blob::register_file(&dir, p, "image/png").unwrap();
    assert_eq!(get(&h, &format!("/blob/{sha}?side=640"), "").await.ctype, "image/jpeg");
    // a test run that is itself at a lower priority than that stays there: raising it is not allowed
    let made = NICE.lock().unwrap().iter().find(|x| x.0 == *dir).unwrap().1;
    assert!(made == 5 || own > 5 && made == own, "{made}, the hub {own}");
    assert_eq!(nice(), own, "the thread's own, not the hub's");
}

#[test] fn a_full_cache_lets_the_longest_unused_go() {
    let d = crate::plat::tmp::dir("blob-small-trim");
    for i in 0..10u64 { let f = std::fs::File::create(d.join(format!("{i}"))).unwrap(); f.set_len(100).unwrap(); f.set_modified(SystemTime::now() - Duration::from_secs(1000 - i * 10)).unwrap(); }
    trim(&d, 1000); assert_eq!(std::fs::read_dir(&d).unwrap().count(), 10);
    // unused for a month: gone, however much room there is
    for (n, days) in [("old", 31), ("less old", 29)] { let f = std::fs::File::create(d.join(n)).unwrap(); f.set_modified(SystemTime::now() - Duration::from_secs(days * 24 * 3600)).unwrap(); }
    trim(&d, 1000); assert!(!d.join("old").exists() && d.join("less old").exists()); std::fs::remove_file(d.join("less old")).unwrap();
    trim(&d, 900); let mut left: Vec<String> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect(); left.sort(); assert_eq!(left, ["4", "5", "6", "7", "8", "9"]);
}

/// Real files in, copies out, to look at and to time: BP_SMALL_IN=dir BP_SMALL_OUT=dir BP_SMALL_SIDE=960
#[test] #[ignore] fn blob_small_bench() {
    let side = std::env::var("BP_SMALL_SIDE").unwrap().parse().unwrap(); let out = PathBuf::from(std::env::var("BP_SMALL_OUT").unwrap());
    for f in std::fs::read_dir(std::env::var("BP_SMALL_IN").unwrap()).unwrap().flatten() {
        let b = std::fs::read(f.path()).unwrap(); let t = std::time::Instant::now(); let s = make(&b, side); let ms = t.elapsed().as_millis();
        println!("small {} {} {} {}", f.file_name().to_string_lossy(), b.len(), s.as_ref().map_or(0, |s| s.body.len()), ms);
        if let Some(s) = s { std::fs::write(out.join(format!("{}.{}", f.file_name().to_string_lossy(), if s.ctype == "image/png" { "png" } else { "jpg" })), s.body).unwrap() }
    }
}
