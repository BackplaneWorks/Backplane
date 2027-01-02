//! /img: the preview send of effects/host.js (`sock_send_preview`) as an HttpReply: open without
//! following a final symlink and without blocking, regular files only, one `bytes=a-b` range
//! (malformed or multipart ranges are ignored), 416 with `Content-Range: bytes */size`.
//! LIMIT: HttpReply holds the body in memory, so one reply carries at most `PIECE` bytes; a longer answer
//! is a 206 of the first piece with its Content-Range (valid HTTP), until the API streams bodies.
use crate::api::HttpReply;
use std::io::{Read, Seek, SeekFrom};
#[cfg(unix)] use crate::plat::fs::OpenOptionsExt;

pub const PIECE: u64 = 32 << 20;

/// The parsed `Range` of the JS hub: Some((first, last)) for a satisfiable single range, Err for 416, None to ignore.
pub fn range(h: &str, size: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(r) = h.strip_prefix("bytes=") else { return Ok(None) };
    let Some((a, b)) = r.split_once('-') else { return Ok(None) };
    if !a.bytes().all(|c| c.is_ascii_digit()) || !b.bytes().all(|c| c.is_ascii_digit()) || (a.is_empty() && b.is_empty()) { return Ok(None) }
    let (first, last) = (a.parse::<u64>().ok(), b.parse::<u64>().ok());
    if (a.len() > 0 && first.is_none()) || (b.len() > 0 && last.is_none()) { return Ok(None) }
    if size == 0 || match first { None => last == Some(0), Some(f) => f >= size || last.map_or(false, |l| l < f) } { return Err(()) }
    let start = match first { Some(f) => f, None => { let l = last.unwrap(); if l >= size { 0 } else { size - l } } };
    let end = match (first, last) { (Some(_), Some(l)) if l < size => l, _ => size - 1 };
    Ok(Some((start, end)))
}

/// Hardened security headers shared by `/img`, `/blob/<sha256>`, and sibling media routes (F-002 / F-011):
/// blocks active script execution (e.g. `image/svg+xml`) and strips referrers.
pub(crate) const MEDIA_SECURITY_HEADERS: &str = concat!(
    "X-Content-Type-Options: nosniff\r\n",
    "Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; sandbox\r\n",
    "Referrer-Policy: no-referrer\r\n",
);

fn head(status: &'static str, ctype: &str, extra: String, body: Vec<u8>) -> HttpReply {
    HttpReply { status, ctype: ctype.into(), extra: format!("Cache-Control: private, no-cache\r\nAccept-Ranges: bytes\r\n{MEDIA_SECURITY_HEADERS}{extra}"), body }
}
fn fail(status: &'static str, msg: &str, extra: &str) -> HttpReply { head(status, "text/plain; charset=utf-8", extra.into(), msg.as_bytes().to_vec()) }

/// `path` is already decoded, viewable-checked and `~/`-expanded.
pub fn send(path: &str, ctype: &str, range_header: &str) -> HttpReply {
    if path.contains('\0') || ctype.contains(['\r', '\n']) { return fail("400 Bad Request", "invalid preview request", "") }
    #[cfg(unix)]
    let f = std::fs::OpenOptions::new().read(true).custom_flags(crate::plat::fs::O_NONBLOCK | crate::plat::fs::O_NOFOLLOW).open(path);
    #[cfg(windows)]
    let f = crate::plat::fs::open_no_link(path.as_ref(), std::fs::OpenOptions::new().read(true));
    let mut f = match f { Ok(f) => f, Err(e) => return match e.kind() {
        std::io::ErrorKind::NotFound => fail("404 Not Found", "not found", ""),
        std::io::ErrorKind::PermissionDenied if cfg!(windows) && std::path::Path::new(path).is_dir() => fail("404 Not Found", "not a regular file", ""), // Windows opens no folder as a file
        std::io::ErrorKind::PermissionDenied => fail("403 Forbidden", "cannot read preview", ""),
        _ if e.raw_os_error() == Some(crate::plat::errno::ENOTDIR) => fail("404 Not Found", "not found", ""),
        _ => fail("500 Internal Server Error", "cannot read preview", "") } };
    let Ok(md) = f.metadata() else { return fail("500 Internal Server Error", "cannot read preview", "") };
    if !md.is_file() { return fail("404 Not Found", "not a regular file", "") }
    let size = md.len();
    let (mut status, mut extra, mut start, mut end) = ("200 OK", String::new(), 0u64, size.saturating_sub(1));
    match range(range_header, size) {
        Err(()) => return fail("416 Range Not Satisfiable", "range not satisfiable", &format!("Content-Range: bytes */{size}\r\n")),
        Ok(Some((a, b))) => { start = a; end = b; status = "206 Partial Content" }
        Ok(None) => {}
    }
    if size > 0 && end - start + 1 > PIECE { end = start + PIECE - 1; status = "206 Partial Content" }
    if status.starts_with("206") { extra = format!("Content-Range: bytes {start}-{end}/{size}\r\n") }
    let len = if size == 0 { 0 } else { end - start + 1 };
    let mut body = vec![0u8; len as usize];
    if f.seek(SeekFrom::Start(start)).is_err() || f.read_exact(&mut body).is_err() { return fail("500 Internal Server Error", "cannot read preview", "") }
    head(status, ctype, extra, body)
}

/// `r`, or a 304 without the bytes when the client says it holds them: `If-None-Match` with the SHA-256 of the file, which the client counts itself
/// (no reply carries an ETag, so only a client that knows this asks, and nothing is hashed for the others).
pub fn unless_held(r: HttpReply, if_none_match: &str) -> HttpReply {
    use sha2::{Digest, Sha256};
    let Some(tag) = if_none_match.trim().strip_prefix('"').and_then(|t| t.strip_suffix('"')).filter(|t| t.len() == 64) else { return r };
    if r.status != "200 OK" || hex::encode(Sha256::digest(&r.body)) != tag { return r }
    HttpReply { status: "304 Not Modified", body: Vec::new(), ..r }
}

/// Minimum body size worth gzip-compressing over HTTP.
pub const GZIP_MIN_BYTES: usize = 512;
/// Minimum byte savings required to emit `Content-Encoding: gzip` (covers response headers).
pub const GZIP_SAVINGS_OVERHEAD: usize = 64;

/// RFC 9110 `Accept-Encoding` check for `gzip` (or `x-gzip`) with `q > 0`.
pub fn accepts_gzip(header: &str) -> bool {
    for part in header.split(',') {
        let mut pieces = part.split(';');
        let Some(coding) = pieces.next().map(str::trim) else { continue };
        if !coding.eq_ignore_ascii_case("gzip") && !coding.eq_ignore_ascii_case("x-gzip") {
            continue;
        }
        let mut q = 1.0f32;
        for param in pieces {
            let Some((k, v)) = param.split_once('=') else { continue };
            if k.trim().eq_ignore_ascii_case("q") {
                q = v.trim().parse::<f32>().unwrap_or(0.0);
            }
        }
        if q > 0.0 {
            return true;
        }
    }
    false
}

/// Whether `ctype` benefits from HTTP gzip compression (3D/CAD models, text, JSON, SVG, CBOR, raw binaries).
/// Skips already-compressed containers (PNG, JPEG, WebP, AVIF, video, audio, ZIP, 3MF, PDF, gzip, zstd).
pub fn is_compressible(ctype: &str) -> bool {
    let mime = ctype.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if mime.starts_with("text/") {
        return true;
    }
    if mime.starts_with("model/") {
        return mime != "model/3mf";
    }
    matches!(
        mime.as_str(),
        "image/svg+xml"
            | "image/bmp"
            | "image/tiff"
            | "image/x-icon"
            | "application/json"
            | "application/javascript"
            | "application/xml"
            | "application/cbor"
            | "application/wasm"
            | "application/octet-stream"
    )
}

/// Representation-distinct ETag for a gzip-encoded variant (RFC 9110 §8.8.3).
pub fn gz_etag(tag: &str) -> String {
    if let Some(inner) = tag.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        format!("\"{inner}-gz\"")
    } else {
        format!("{tag}-gz")
    }
}

/// Gzip-compress `raw` in memory if it shrinks by at least `GZIP_SAVINGS_OVERHEAD` bytes.
pub fn gzip_bytes(raw: &[u8]) -> Option<Vec<u8>> {
    use std::io::Write;
    if raw.len() < GZIP_MIN_BYTES {
        return None;
    }
    let level = if raw.len() > (256 << 10) {
        flate2::Compression::fast()
    } else {
        flate2::Compression::new(4)
    };
    let mut enc = flate2::write::GzEncoder::new(Vec::with_capacity(raw.len() / 2 + 32), level);
    enc.write_all(raw).ok()?;
    let gz = enc.finish().ok()?;
    if gz.len().saturating_add(GZIP_SAVINGS_OVERHEAD) < raw.len() {
        Some(gz)
    } else {
        None
    }
}

/// Apply standard HTTP `Content-Encoding: gzip` to a 200 OK `HttpReply` when the client accepts it
/// and compression meaningfully reduces wire bytes. Preserves ranges, 304s, and pre-encoded bodies.
pub fn compress_reply(r: &mut HttpReply, accept_encoding: &str) {
    if r.status != "200 OK" || r.body.len() < GZIP_MIN_BYTES || !accepts_gzip(accept_encoding) || !is_compressible(&r.ctype) {
        return;
    }
    let lower = r.extra.to_ascii_lowercase();
    if lower.contains("content-encoding:") || lower.contains("content-range:") {
        return;
    }
    let raw_len = r.body.len();
    let Some(gz) = gzip_bytes(&r.body) else { return };
    r.body = gz;
    if !r.extra.is_empty() && !r.extra.ends_with("\r\n") {
        r.extra.push_str("\r\n");
    }
    r.extra.push_str("Content-Encoding: gzip\r\n");
    if !lower.contains("vary:") {
        r.extra.push_str("Vary: Accept-Encoding\r\n");
    }
    r.extra.push_str(&format!("X-Uncompressed-Length: {raw_len}\r\n"));
}

#[cfg(test)]
mod tests {
    use super::*;
    // the range cases of effects/host.js, one by one
    #[test] fn ranges_like_the_js_hub() {
        assert_eq!(range("", 10), Ok(None)); assert_eq!(range("bytes=0-3", 10), Ok(Some((0, 3)))); assert_eq!(range("bytes=2-", 10), Ok(Some((2, 9))));
        assert_eq!(range("bytes=-4", 10), Ok(Some((6, 9)))); assert_eq!(range("bytes=-40", 10), Ok(Some((0, 9)))); assert_eq!(range("bytes=5-99", 10), Ok(Some((5, 9))));
        assert_eq!(range("bytes=10-", 10), Err(())); assert_eq!(range("bytes=5-2", 10), Err(())); assert_eq!(range("bytes=-0", 10), Err(())); assert_eq!(range("bytes=0-0", 0), Err(()));
        for ignored in ["bytes=-", "bytes=a-b", "bytes=0-1,3-4", "items=0-1", "bytes=0", "bytes= 0-1"] { assert_eq!(range(ignored, 10), Ok(None), "{ignored}") }
    }
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("srv-{n}")) }
    #[cfg(windows)]
    #[test]
    fn compressed_preview_and_file_operations() {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{FileAttributeTagInfo, GetFileInformationByHandleEx,
            FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_OPEN_REPARSE_POINT};
        let d = tmp("compressed");
        let p = d.join("original.txt");
        let bytes = b"compressible text\n".repeat(16384);
        std::fs::write(&p, &bytes).unwrap();
        // compact and WOF are optional. The platform tests exercise the
        // tagged reopen independently on volumes that hide the tag.
        let compressed = std::process::Command::new("compact.exe").args(["/c", "/exe:xpress4k"]).arg(&p).output();
        let f = std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(&p).unwrap();
        let mut tag: FILE_ATTRIBUTE_TAG_INFO = unsafe { std::mem::zeroed() };
        assert_ne!(unsafe { GetFileInformationByHandleEx(f.as_raw_handle() as _, FileAttributeTagInfo,
            (&mut tag as *mut FILE_ATTRIBUTE_TAG_INFO).cast(), std::mem::size_of_val(&tag) as u32) }, 0);
        eprintln!("compact success={} attributes={:#x} tag={:#x}", compressed.is_ok_and(|o| o.status.success()), tag.FileAttributes, tag.ReparseTag);
        drop(f);
        let reply = send(p.to_str().unwrap(), "text/plain", "");
        assert_eq!(reply.status, "200 OK");
        assert!(reply.body == bytes);
        crate::files::ops::rename(&d, "original.txt", "moved.txt").unwrap();
        assert!(std::fs::read(d.join("moved.txt")).unwrap() == bytes);
        crate::files::ops::delete(&d, "moved.txt").unwrap();
        assert!(!d.join("moved.txt").exists());
    }
    #[test] fn serves_ranges_and_refuses_non_files_and_links() {
        let d = tmp("s"); let f = d.join("a.png"); std::fs::write(&f, b"0123456789").unwrap();
        let r = send(f.to_str().unwrap(), "image/png", ""); assert_eq!((r.status, r.body.as_slice()), ("200 OK", &b"0123456789"[..]));
        let r = send(f.to_str().unwrap(), "image/png", "bytes=2-4"); assert_eq!((r.status, r.body.as_slice()), ("206 Partial Content", &b"234"[..])); assert!(r.extra.contains("Content-Range: bytes 2-4/10\r\n"));
        let r = send(f.to_str().unwrap(), "image/png", "bytes=20-"); assert_eq!(r.status, "416 Range Not Satisfiable"); assert!(r.extra.contains("bytes */10"));
        assert_eq!(send(d.to_str().unwrap(), "image/png", "").status, "404 Not Found");
        crate::plat::fs::symlink(&f, d.join("l.png")).unwrap(); assert_eq!(send(d.join("l.png").to_str().unwrap(), "image/png", "").status, "500 Internal Server Error"); // O_NOFOLLOW: ELOOP, as the JS hub
        assert_eq!(send(d.join("none.png").to_str().unwrap(), "image/png", "").status, "404 Not Found");
        assert_eq!(send("/etc/pass\0wd", "image/png", "").status, "400 Bad Request"); assert_eq!(send("/dev/null", "image/png", "").status, "404 Not Found");
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn a_client_that_holds_the_file_is_not_sent_it_again_until_it_changes() {
        use sha2::{Digest, Sha256};
        let d = tmp("held"); let f = d.join("a.png"); std::fs::write(&f, b"first").unwrap();
        let ask = |range: &str, tag: &str| unless_held(send(f.to_str().unwrap(), "image/png", range), tag);
        let held = format!("\"{}\"", hex::encode(Sha256::digest(b"first")));
        let r = ask("", &held); assert_eq!((r.status, r.body.len()), ("304 Not Modified", 0)); assert!(r.extra.contains("Content-Security-Policy"));
        for other in ["", "*", "\"x\"", &held[1..65]] { assert_eq!(ask("", other).body, b"first", "{other}"); }
        assert_eq!(ask("bytes=0-1", &held).body, b"fi");
        std::fs::write(&f, b"other").unwrap(); // the same length
        let r = ask("", &held); assert_eq!((r.status, r.body.as_slice()), ("200 OK", &b"other"[..]));
        std::fs::remove_file(&f).unwrap(); assert_eq!(ask("", &held).status, "404 Not Found");
    }
    #[test] fn every_response_is_sandboxed_and_sends_no_referrer() {
        let d = tmp("csp"); let f = d.join("a.svg"); std::fs::write(&f, b"<svg xmlns='http://www.w3.org/2000/svg'><script>1</script></svg>").unwrap();
        for r in [send(f.to_str().unwrap(), "image/svg+xml", ""), send(f.to_str().unwrap(), "image/svg+xml", "bytes=0-3"), send(d.join("none.svg").to_str().unwrap(), "image/svg+xml", "")] {
            assert!(r.extra.contains("Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; sandbox\r\n"), "{}", r.extra);
            assert!(r.extra.contains("Referrer-Policy: no-referrer\r\n")); assert!(r.extra.contains("X-Content-Type-Options: nosniff\r\n"));
        }
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn accept_encoding_negotiation_and_compressible_types() {
        assert!(accepts_gzip("gzip"));
        assert!(accepts_gzip("br, gzip, deflate"));
        assert!(accepts_gzip("x-gzip;q=0.8, identity;q=0.5"));
        assert!(accepts_gzip("GZIP"));
        assert!(!accepts_gzip(""));
        assert!(!accepts_gzip("br, zstd, deflate"));
        assert!(!accepts_gzip("gzip;q=0"));
        assert!(!accepts_gzip("gzip;q=0.000, br;q=1"));
        assert!(!accepts_gzip("notgzip"));

        for ct in ["model/step", "model/gltf-binary", "model/gltf+json", "model/stl", "model/obj", "model/iges", "image/svg+xml", "application/json", "text/plain; charset=utf-8", "application/octet-stream"] {
            assert!(is_compressible(ct), "should compress {ct}");
        }
        for ct in ["image/png", "image/jpeg", "image/webp", "video/mp4", "audio/mpeg", "application/zip", "model/3mf", "application/pdf"] {
            assert!(!is_compressible(ct), "should not compress {ct}");
        }
        assert_eq!(gz_etag("\"abc-123\""), "\"abc-123-gz\"");
    }
    #[test] fn compress_reply_shrinks_step_payload_and_respects_ranges_and_incompressible() {
        use std::io::Read;
        let step_bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test/files/fixtures/mesh/box_two_opacities.step")).unwrap();
        let mut r = HttpReply::ok("model/step", step_bytes.clone());
        compress_reply(&mut r, "br, gzip, deflate");
        assert!(r.extra.contains("Content-Encoding: gzip\r\n"), "{}", r.extra);
        assert!(r.extra.contains("Vary: Accept-Encoding\r\n"), "{}", r.extra);
        assert!(r.extra.contains(&format!("X-Uncompressed-Length: {}\r\n", step_bytes.len())), "{}", r.extra);
        assert!(r.body.len() * 3 < step_bytes.len(), "expected >=3x reduction: {} vs {}", r.body.len(), step_bytes.len());
        let mut dec = flate2::read::GzDecoder::new(r.body.as_slice());
        let mut out = Vec::new();
        dec.read_to_end(&mut out).unwrap();
        assert_eq!(out, step_bytes);

        // No gzip when client doesn't accept it
        let mut r2 = HttpReply::ok("model/step", step_bytes.clone());
        compress_reply(&mut r2, "br");
        assert!(!r2.extra.contains("Content-Encoding:"));
        assert_eq!(r2.body, step_bytes);

        // Never compress 206 Partial Content or PNG
        let mut r_part = HttpReply { status: "206 Partial Content", ctype: "model/step".into(), extra: "Content-Range: bytes 0-999/2000\r\n".into(), body: step_bytes[..1000].to_vec() };
        compress_reply(&mut r_part, "gzip");
        assert!(!r_part.extra.contains("Content-Encoding:"));

        let mut r_png = HttpReply::ok("image/png", vec![0x89; 4096]);
        compress_reply(&mut r_png, "gzip");
        assert!(!r_png.extra.contains("Content-Encoding:"));
    }
}
