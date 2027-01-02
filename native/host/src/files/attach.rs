//! POST /attach?thread=<id>&key=<key>&name=<name>: the phones' way to attach a file.
//! The body goes straight from the socket to `<home>/attachments/<thread>/<key>-<name>`; the hub holds a buffer, never the file.
//! Answer: `{"attached": path, "thread"}`, or on failure `{"text", "thread", "upload": true, "uiError", "uiDetail"}` (Notice.upload.reply).
//! Bounds: the file may not pass the `files.max.mb` setting (Att.max: 512 MB default, 1..4000) nor the transport's own limit
//!.
//! Thread-folder rule (PR #960 spirit): an unknown, empty or deleted thread gets no attachment folder.
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

pub const KEY: &str = "files.max.mb";
/// Why a thread of a linked machine takes none.
pub const IMAGES_HERE: &str = "Images go to threads on this machine only.";
pub const FILES_HERE: &str = "Files go to threads on this machine only.";
/// Why there is no folder for `thread`.
pub fn no_folder(thread: &str) -> &'static str {
    if crate::net::far::is(thread) { FILES_HERE } else { "No folder for this thread or project: unknown, deleted, removed or unavailable" }
}
pub const MB_DEFAULT: u64 = 512;
pub const MB_CEILING: u64 = 4000;

/// Att.ok: a file name char that can never leave its directory.
fn ok(c: char) -> bool { c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' }
/// Att.clean: every other char becomes '_'.
pub fn clean(s: &str) -> String { s.chars().map(|c| if ok(c) { c } else { '_' }).collect() }
/// Att.safe: cleaned, at most 100 chars, never empty, never hidden.
pub fn safe(s: &str) -> String {
    let t: String = clean(s).chars().take(100).collect();
    if t.is_empty() { "file".into() } else if t.starts_with('.') { format!("_{}", &t[1..]) } else { t }
}
/// The longest a file's own name may be in what is stored, in bytes, and that with the key in front (a picture's `.jpeg` may follow; a file
/// system takes 255).
const NAME_BYTES: usize = 200;
const STORED_BYTES: usize = 250;
/// A character no file is stored with: a path's signs (Windows' too, the name is the same on every machine), control characters, and what is
/// not seen but turns the text around it or starts a line. (The joiners in an emoji or a Persian word are none of these.)
fn sign(c: char) -> bool {
    c.is_control() || r#"/\<>:"|?*"#.contains(c)
        || matches!(c, '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}' | '\u{fffd}')
}
/// Whether `c` belongs to the letter before it: cut there, and the letter is another one.
fn follows(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{483}'..='\u{489}' | '\u{591}'..='\u{5c7}' | '\u{610}'..='\u{61a}' | '\u{64b}'..='\u{65f}' | '\u{900}'..='\u{903}'
        | '\u{93a}'..='\u{94f}' | '\u{e31}' | '\u{e34}'..='\u{e3a}' | '\u{e47}'..='\u{e4e}' | '\u{1160}'..='\u{11ff}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}'
        | '\u{200c}' | '\u{200d}' | '\u{20d0}'..='\u{20ff}' | '\u{3099}' | '\u{309a}' | '\u{fe00}'..='\u{fe0f}' | '\u{fe20}'..='\u{fe2f}' | '\u{1f3fb}'..='\u{1f3ff}')
}
/// At most `max` bytes of `s`, never a part of a letter.
fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max { return s }
    let mut end = 0; let mut joined = false;
    for (i, c) in s.char_indices() {
        if i > max { break }
        if !follows(c) && !joined { end = i }
        joined = c == '\u{200d}';
    }
    &s[..end]
}
/// A file's own name as it is stored: the letters of every language stay, what could leave the folder, hide the file or not be written on
/// Windows goes. Never empty; at most `max` bytes, a short ending kept.
fn named(name: &str, max: usize) -> String {
    let t: String = name.chars().map(|c| if sign(c) { '_' } else { c }).collect();
    let t = t.trim_start_matches(|c: char| c == '.' || c == '-' || c.is_whitespace());
    let end = |s: &str| s.trim_end_matches(|c: char| c == '.' || c.is_whitespace()).to_string();
    let t = end(t);
    let t = if super::fm::win_device_stem(&t).is_some() { format!("_{t}") } else { t };
    let ext = t.rfind('.').map(|i| &t[i..]).filter(|e| e.len() <= 12).unwrap_or("");
    let t = if t.len() > max { format!("{}{ext}", end(cut(&t[..t.len() - ext.len()], max - ext.len()))) } else { t };
    if t.is_empty() { "file".into() } else { t }
}
/// The name of a file that is stored under another one (a room's pictures), by the same rule.
pub fn shown(name: &str) -> String { named(name, NAME_BYTES) }
/// Att.stored: the stored file name of an upload.
pub fn stored(key: &str, name: &str) -> String { let key = safe(key); let max = NAME_BYTES.min(STORED_BYTES - key.len() - 1); format!("{key}-{}", named(name, max)) }
/// Whether `file` is a name `stored` (or an older hub) gives: one file of a thread's folder, nothing else.
pub fn stored_ok(file: &str) -> bool { !file.is_empty() && file.len() <= 255 && !file.starts_with('.') && !file.chars().any(sign) }
/// Att.dir
pub fn dir(home: &std::path::Path, thread: &str) -> std::path::PathBuf { home.join("attachments").join(safe(thread)) }
/// An upload of `from`'s composer that goes with another thread's first message: in that thread's folder too, under the same name, so it is shown there and
/// stays when `from` is deleted. Any other path, and one that cannot be put there, stays as it is.
pub fn rehome(home: &std::path::Path, from: &str, to: &str, path: &str) -> String {
    let (p, d) = (std::path::Path::new(path), dir(home, to));
    let own = p.parent() == Some(dir(home, from).as_path()) && std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file());
    let Some(name) = p.file_name().filter(|_| own) else { return path.into() };
    let new = d.join(name);
    use crate::plat::fs::DirBuilderExt;
    let there = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&d).and_then(|()| std::fs::hard_link(p, &new).or_else(|_| std::fs::copy(p, &new).map(|_| ())));
    if there.is_ok() { new.to_string_lossy().into_owned() } else { path.into() }
}
/// Att.mb: the limit in MB for the setting's text ("" or anything not a count: the default; 0 -> 1; over the ceiling -> the ceiling).
pub fn mb(v: &str) -> u64 {
    let t = v.trim();
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) { return MB_DEFAULT }
    match t.parse::<u64>() { Ok(0) => 1, Ok(n) => n.min(MB_CEILING), Err(_) => MB_CEILING }
}
pub fn max_bytes(v: &str) -> u64 { mb(v) * 1048576 }

/// Notice.upload.reply: the failure body with its English words (clients read uiError/uiDetail).
pub fn failure(thread: &str, id: &str, detail: &str) -> Value {
    let text = match id { "upload.network" => "the upload did not reach the hub".to_string(), "upload.failed" => "the upload failed".into(), "upload.incomplete" => "the upload did not arrive whole".into(),
        "upload.cap" => format!("attachments are limited to {detail} MB"), _ => detail.to_string() };
    json!({"text":text,"thread":thread,"upload":true,"uiError":id,"uiDetail":detail})
}
/// Upload.json
pub fn attached(thread: &str, path: &str) -> Value { json!({"attached":path,"thread":thread}) }
pub fn failed_plain(thread: &str, why: &str) -> Value { json!({"text":why,"thread":thread,"upload":true}) }

/// Receive `len` bytes from `body` into the thread's attachment file. Returns (status, JSON).
/// `lim` is the setting's text (files.max.mb); `transport_max` the transport's own limit.
pub async fn receive<R: AsyncRead + Unpin>(home: &std::path::Path, thread: &str, key: &str, name: &str, len: u64, lim: &str, transport_max: u64, body: &mut R) -> (&'static str, Value) {
    let cap = max_bytes(lim).min(transport_max);
    if len > cap { return ("413 Payload Too Large", failure(thread, "upload.cap", &(cap / 1048576).to_string())) }
    let d = dir(home, thread);
    let mut dirs = tokio::fs::DirBuilder::new();
    #[cfg(unix)]
    dirs.mode(0o700);
    if let Err(e) = dirs.recursive(true).create(&d).await { return ("500 Internal Server Error", failed_plain(thread, &e.to_string())) }
    let path = d.join(stored(key, name));
    // O_NOFOLLOW: a link at the target is never followed, the open fails (500) and nothing is written; a plain file there is truncated and replaced
    #[cfg(unix)]
    let opened = tokio::fs::OpenOptions::new().mode(0o600).write(true).create(true).truncate(true).custom_flags(crate::plat::fs::O_NOFOLLOW).open(&path).await;
    #[cfg(windows)]
    let opened = {
        let target = path.clone();
        tokio::task::spawn_blocking(move || {
            let f = crate::plat::fs::open_no_link(&target, std::fs::OpenOptions::new().read(true).write(true).create(true))?;
            f.set_len(0)?;
            Ok(tokio::fs::File::from_std(f))
        }).await.unwrap_or_else(|e| Err(std::io::Error::other(e)))
    };
    let mut f = match opened {
        Ok(f) => f, Err(e) => return ("500 Internal Server Error", failed_plain(thread, &e.to_string())) };
    let p = path.to_string_lossy().into_owned();
    if len == 0 { return ("200 OK", attached(thread, &p)) }
    let mut got = 0u64; let mut buf = vec![0u8; 64 * 1024];
    while got < len {
        let want = ((len - got) as usize).min(buf.len());
        match body.read(&mut buf[..want]).await {
            Ok(0) | Err(_) => { drop(f); let _ = tokio::fs::remove_file(&path).await; return ("400 Bad Request", failure(thread, "upload.incomplete", "")) }
            Ok(n) => { if let Err(e) = f.write_all(&buf[..n]).await { drop(f); let _ = tokio::fs::remove_file(&path).await; return ("500 Internal Server Error", failed_plain(thread, &e.to_string())) } got += n as u64 }
        }
    }
    let _ = f.flush().await;
    ("200 OK", attached(thread, &p))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("att-{n}")) }
    #[test] fn a_file_keeps_its_name_in_every_language() {
        for n in ["Größe Übersicht.pdf", "Gro\u{308}\u{df}e.pdf", "회로도.png", "схема.txt", "図面 (2).pdf", "👩\u{200d}🔧.png", "50% & #1 [a]'s;.txt", "a.b-c_d.tar.gz"] {
            assert_eq!(stored("k", n), format!("k-{n}")); assert!(stored_ok(&stored("k", n)), "{n}");
        }
        for (n, want) in [("", "file"), ("..", "file"), (" . ", "file"), ("../../etc/x", "_.._etc_x"), ("a/b\\c", "a_b_c"), (".env", "env"), ("--rf", "rf"), ("a. ", "a"), ("a\nb\t", "a_b_"),
            ("con.txt", "_con.txt"), ("NUL", "_NUL"), ("a:b", "a_b"), ("x\u{202e}gnp.exe", "x_gnp.exe"), ("a\u{2028}b", "a_b")] { assert_eq!(stored("k", n), format!("k-{want}"), "{n:?}"); }
        for unit in ["ä", "a\u{308}", "한", "👩\u{200d}🔧", "👍\u{1f3fd}", "a"] {
            let s = stored(&"k".repeat(16), &format!("{}.pdf", unit.repeat(200))); let n = &s[17..];
            assert!(n.len() <= NAME_BYTES && n.len() > NAME_BYTES - 24, "{unit}: {}", n.len());
            let stem = n.strip_suffix(".pdf").unwrap(); assert_eq!(stem, unit.repeat(stem.len() / unit.len()), "cut inside a letter");
            assert!(stored(&"k".repeat(300), &unit.repeat(200)).len() <= STORED_BYTES);
        }
        for bad in ["", ".x", "../x", "a/b", "a\\b", "a\0b", "C:x"] { assert!(!stored_ok(bad), "{bad:?}"); }
    }
    #[tokio::test] async fn receives_whole_files_and_refuses_short_big_and_linked_ones() {
        let h = tmp("h");
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let (st, j) = receive(&h, "t1", "k", "a.bin", data.len() as u64, "", 1 << 28, &mut &data[..]).await;
        assert_eq!(st, "200 OK"); let p = j["attached"].as_str().unwrap(); assert!(p.replace('\\', "/").ends_with("/attachments/t1/k-a.bin")); assert_eq!(std::fs::read(p).unwrap(), data);
        // the body ends before its length: refused, nothing left behind
        let short = &data[..1000]; let (st, j) = receive(&h, "t1", "k", "short.bin", 5000, "", 1 << 28, &mut &short[..]).await;
        assert_eq!(st, "400 Bad Request"); assert_eq!(j["uiError"], "upload.incomplete"); assert!(!h.join("attachments/t1/k-short.bin").exists());
        // over the setting's limit, over the transport's: 413 before a byte is read
        let (st, j) = receive(&h, "t1", "k", "big", 3 * 1048576, "2", 1 << 28, &mut &[][..]).await; assert_eq!((st, j["uiDetail"].as_str().unwrap()), ("413 Payload Too Large", "2"));
        let (st, j) = receive(&h, "t1", "k", "big2", 300 << 20, "4000", 256 << 20, &mut &[][..]).await; assert_eq!((st, j["uiDetail"].as_str().unwrap()), ("413 Payload Too Large", "256"));
        assert!(!h.join("attachments/t1/k-big").exists());
        // an empty file is a file; a symlink at the target is not followed
        let (st, _) = receive(&h, "t1", "k", "empty", 0, "", 1 << 28, &mut &[][..]).await; assert_eq!(st, "200 OK"); assert!(h.join("attachments/t1/k-empty").exists());
        std::fs::write(h.join("victim"), "keep").unwrap(); crate::plat::fs::symlink(h.join("victim"), h.join("attachments/t1/k-link")).unwrap();
        let (st, _) = receive(&h, "t1", "k", "link", 3, "", 1 << 28, &mut &b"abc"[..]).await; assert_eq!(st, "500 Internal Server Error"); assert_eq!(std::fs::read_to_string(h.join("victim")).unwrap(), "keep");
        // a hostile thread id and name stay inside <home>/attachments
        let (st, j) = receive(&h, "../../etc", "../k", "../../passwd", 2, "", 1 << 28, &mut &b"hi"[..]).await; assert_eq!(st, "200 OK");
        let p = std::path::PathBuf::from(j["attached"].as_str().unwrap()); assert!(p.starts_with(h.join("attachments")), "{p:?}");
    }
}
