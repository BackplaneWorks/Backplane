//! Images in messages (hub-served local paths, #798): GET /message-image?entry=<message id>&path=<image path>. The hub keeps a private
//! snapshot of each image an assistant message names, taken when the message is committed (server/message-image,
//! effects/message_image.js, core/images): `<home>/message-images/<sha256>.<ext>` plus a ref `<sha256(entry NUL path)>.json`
//! naming it. The route serves only a snapshot a ref names (the message's own text granted the path); the credential must be the
//! hub's own (Conn.allowed AND Auth.credential), not a browser's cross-site request. The snapshot code is hub's, line for line:
//! raster signatures only (no SVG/HTML renamed to .png), 24 MiB encoded, 32 megapixels decoded, no symlink on the normalized source path,
//! the file read once with O_NOFOLLOW and checked unchanged. Older messages that no ref names answer 404 (hub looks their text up in
//! store.db; this hub keeps no entry-id index) - stated limitation.
use sha2::{Digest, Sha256};
use std::{io::Read, path::{Path, PathBuf}}; use crate::plat::fs::{MetadataExt, OpenOptionsExt};

pub const MI_BYTES: u64 = 24 * 1024 * 1024;
pub const MI_PIXELS: u64 = 32 * 1024 * 1024;
const EXTS: [&str; 6] = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp"];

// ---- core/images: which paths a message names
fn sep(c: char) -> bool { matches!(c, ' ' | '\n' | '\t' | '\r' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '`' | '"' | '\'' | ',' | ';' | '|') }
fn abs_or_home(p: &str) -> bool { crate::plat::fs::is_abs(p) || p.starts_with("~/") }
/// Img.is_image
pub fn is_image(p: &str) -> bool {
    abs_or_home(p) && crate::present::spelling::local_spelling(p)
        && has_ext(p)
        && crate::md::links::share_route(p).is_none()
        && crate::md::links::blob_route(p).is_none()
}
fn has_ext(p: &str) -> bool {
    let b = p.as_bytes();
    EXTS.iter().any(|e| b.len() >= e.len() && b[b.len() - e.len()..].eq_ignore_ascii_case(e.as_bytes()))
}
/// Img.bare: "file://" dropped, bold/strike marks (* ~) around it dropped, trailing . : ! ? dropped (each, repeatedly).
fn bare(w: &str) -> &str {
    let w = w.trim_start_matches('*'); let w = w.trim_start_matches("~~"); let w = w.strip_prefix("file://").unwrap_or(w);
    w.trim_end_matches(['.', ':', '!', '?', '*', '~'])
}
/// Img.may: an image extension (any case) follows some dot.
pub fn may(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'.' {
            let rest = &b[i..];
            if EXTS.iter().any(|e| rest.len() >= e.len() && rest[..e.len()].eq_ignore_ascii_case(e.as_bytes())) {
                return true;
            }
        }
        i += 1;
    }
    false
}
/// Img.code: a fenced block that names a language (```rust, ```python) is a code sample: its paths are not pictures. A bare fence (or text/plain) is
/// just a way of quoting, so its lines stay. The fence lines themselves are dropped.
fn without_code(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains("```") && !text.contains("~~~") {
        return std::borrow::Cow::Borrowed(text);
    }
    let (mut out, mut skip, mut open) = (String::with_capacity(text.len()), false, false);
    for l in text.split('\n') {
        let t = l.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            if open { open = false; skip = false } else {
                open = true;
                let tag = t.trim_start_matches(['`', '~']).trim();
                skip = !(tag.is_empty()
                    || tag.eq_ignore_ascii_case("text")
                    || tag.eq_ignore_ascii_case("txt")
                    || tag.eq_ignore_ascii_case("plain")
                    || tag.eq_ignore_ascii_case("plaintext")
                    || tag.eq_ignore_ascii_case("markdown")
                    || tag.eq_ignore_ascii_case("md"));
            }
            continue
        }
        if !skip { out.push_str(l); out.push('\n') }
    }
    std::borrow::Cow::Owned(out)
}
fn exists(p: &str) -> bool { match source(p) { Ok(f) => std::fs::symlink_metadata(&f).map_or(false, |m| m.is_file()), Err(_) => false } }
fn is_dir(p: &str) -> bool { if !crate::present::spelling::local_spelling(p) { return false } let f = match p.strip_prefix("~/") { Some(r) => PathBuf::from(crate::plat::dirs::home_or_empty()).join(r), None => PathBuf::from(p) }; f.is_absolute() && std::fs::metadata(&f).map_or(false, |m| m.is_dir()) }
#[inline]
fn line_bare_image_name(line: &str) -> Option<&str> {
    let t = line.trim_start().trim_start_matches(|c: char| matches!(c, '-' | '*' | '+' | '>' | '`' | ' ' | '\t'));
    let first = match t.split_once(". ") { Some((n, rest)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => rest.trim_start(), _ => t };
    let first = first.split(sep).next().unwrap_or("");
    let name = bare(first);
    (!name.is_empty() && !name.contains(['/', '\\']) && has_ext(name) && !abs_or_home(name)).then_some(name)
}
fn has_bare_image_line(cleaned: &str) -> bool {
    cleaned.lines().any(|line| line_bare_image_name(line).is_some())
}
fn paths_with_cleaned(cleaned: &str, check_folders: bool) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let (mut folder, mut idle): (Option<String>, u8) = (None, 0);
    for line in cleaned.lines() {
        let mut hit = false;
        for w in line.split(sep).filter(|w| !w.is_empty() && (w.len() <= 1024 || w.chars().count() <= 1024)) {
            let name = bare(w);
            let decoded;
            let p = if w.trim_start_matches(['*', '~']).starts_with("file://") {
                decoded = crate::present::spelling::url_path(name);
                decoded.as_str()
            } else { name };
            if is_image(p) {
                if !out.iter().any(|x| x == p) { out.push(p.to_string()) }
                hit = true;
            } else if check_folders && abs_or_home(p) && !has_ext(p) && p.len() > 1 && is_dir(p) {
                folder = Some(p.trim_end_matches('/').to_string());
                hit = true;
            }
        }
        // a list item that starts with a bare file name, under a folder line
        if check_folders {
            if let Some(dir) = &folder {
                if let Some(name) = line_bare_image_name(line) {
                    let p = format!("{dir}/{name}");
                    if is_image(&p) && exists(&p) {
                        if !out.iter().any(|x| x == &p) { out.push(p) }
                        hit = true;
                    }
                }
            }
            if hit { idle = 0 } else if !line.trim().is_empty() { idle += 1; if idle >= 2 { folder = None } }
        }
    }
    out
}
/// Img.paths: the images a message shows, in order, each once. A word longer than 1024 characters is no path.
/// Forms: bare, in `backticks`, in lists, **bold**, (parentheses), with trailing punctuation, `![alt](path)`, `~/path`, file://path, and a folder
/// followed by file names (a line naming a folder that exists, then lines that begin with an image's bare name): each joined name that exists is shown.
pub fn paths(text: &str) -> Vec<String> {
    if !may(text) { return Vec::new(); }
    let cleaned = without_code(text);
    let check_folders = has_bare_image_line(&cleaned);
    paths_with_cleaned(&cleaned, check_folders)
}

/// The owner may use a different OS. Parse without checking for folders
/// on this computer, and leave all filesystem checks to that owner.
pub(crate) fn peer_paths(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    if !may(text) { return out }
    for word in without_code(text).split(sep).filter(|w| !w.is_empty() && w.len() <= 3072) {
        let mut p = bare(word).to_string();
        if word.trim_start_matches(['*', '~']).starts_with("file://") {
            if p.get(..10).is_some_and(|v| v.eq_ignore_ascii_case("localhost/")) { p.drain(..9); }
            p = crate::md::refs::unpct(&p);
            if matches!(p.as_bytes(), [b'/', c, b':', b'/' | b'\\', ..] if c.is_ascii_alphabetic()) { p.remove(0); }
        }
        if peer_image(&p) && !out.contains(&p) { out.push(p) }
    }
    out
}
pub(super) fn peer_image(p: &str) -> bool {
    p.len() <= 1024 && has_ext(p) && !p.chars().any(char::is_control)
        && (p.starts_with('/') || p.starts_with("~/") || matches!(p.as_bytes(), [c, b':', b'/' | b'\\', ..] if c.is_ascii_alphabetic()))
        && !p.starts_with("//") && !p.split(['/', '\\']).any(|s| s == "." || s == "..")
        && crate::md::links::share_route(p).is_none() && crate::md::links::blob_route(p).is_none()
}

const MIMG_PATHS_TTL: std::time::Duration = std::time::Duration::from_secs(30);
const MIMG_PATHS_CAP: usize = 512;
static MIMG_PATHS_CACHE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<(usize, u64), (std::time::Instant, Vec<String>)>>> = std::sync::LazyLock::new(Default::default);
static MIMG_PATHS_INFLIGHT: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<(usize, u64)>>> = std::sync::LazyLock::new(Default::default);
static MIMG_PATHS_VER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

thread_local! {
    static NONBLOCKING_MIMG: std::cell::RefCell<Option<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>> = const { std::cell::RefCell::new(None) };
    static MIMG_FOLDER_USED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// RAII guard enabling non-blocking cold-miss warming for folder-list `paths_for_present()` calls
/// while holding `state.read` (mirrors `files::share::NonblockingLinkableGuard`).
pub struct NonblockingMimgGuard {
    prev: Option<Option<std::sync::Arc<dyn Fn() + Send + Sync>>>,
}
impl NonblockingMimgGuard {
    pub fn enter_with(on_changed: std::sync::Arc<dyn Fn() + Send + Sync>) -> Self {
        let prev = NONBLOCKING_MIMG.with(|c| c.borrow_mut().replace(Some(on_changed)));
        Self { prev }
    }
}
impl Drop for NonblockingMimgGuard {
    fn drop(&mut self) {
        let prev = self.prev.take();
        NONBLOCKING_MIMG.with(|c| { *c.borrow_mut() = prev; });
    }
}

/// Monotonic version bumped whenever a background `paths_for_present` folder-list refresh observes
/// a different result. `TimelineCache` tracks this only when a message uses the folder-list path.
pub fn paths_version() -> u64 {
    MIMG_PATHS_VER.load(std::sync::atomic::Ordering::Acquire)
}

/// Returns whether any `paths_for_present()` call on this thread used the disk-backed folder-list
/// path since the last `take_folder_used()` call, resetting the flag to `false`.
pub fn take_folder_used() -> bool {
    MIMG_FOLDER_USED.with(|c| c.replace(false))
}

#[inline]
fn paths_cache_key(text: &str) -> (usize, u64) {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    (text.len(), h.finish())
}

/// Presenter-only wrapper around `paths(text)`: pure in-memory messages (no bare image filenames
/// under a folder line) execute zero syscalls directly; rare folder-list messages use an SWR cache
/// and non-blocking background warming when `NonblockingMimgGuard` is active so `present.timeline`
/// never stalls `state.read` on `fs::metadata` / `fs::symlink_metadata`.
/// Security path `message_allowed()` continues to call synchronous, uncached `paths()`.
pub fn paths_for_present(text: &str) -> Vec<String> {
    if !may(text) { return Vec::new(); }
    let cleaned = without_code(text);
    if !has_bare_image_line(&cleaned) {
        return paths_with_cleaned(&cleaned, false);
    }
    MIMG_FOLDER_USED.with(|c| c.set(true));
    let key = paths_cache_key(text);
    if let Some((at, v)) = MIMG_PATHS_CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned() {
        if at.elapsed() < MIMG_PATHS_TTL {
            return v;
        }
        if MIMG_PATHS_INFLIGHT.lock().unwrap_or_else(|e| e.into_inner()).insert(key) {
            let owned = text.to_string();
            let prev = v.clone();
            let nb_cb = NONBLOCKING_MIMG.with(|c| c.borrow().clone()).flatten();
            let refresh = move || {
                let fresh = paths(&owned);
                let changed = fresh != prev;
                {
                    let mut g = MIMG_PATHS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
                    if g.len() >= MIMG_PATHS_CAP {
                        g.retain(|_, (t, _)| t.elapsed() < MIMG_PATHS_TTL * 3);
                        if g.len() >= MIMG_PATHS_CAP { g.clear(); }
                    }
                    g.insert(key, (std::time::Instant::now(), fresh));
                }
                MIMG_PATHS_INFLIGHT.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
                if changed {
                    MIMG_PATHS_VER.fetch_add(1, std::sync::atomic::Ordering::Release);
                    if let Some(cb) = nb_cb { cb(); }
                }
            };
            if let Ok(h) = tokio::runtime::Handle::try_current() {
                h.spawn_blocking(refresh);
            } else {
                std::thread::spawn(refresh);
            }
        }
        return v;
    }
    let nb_cb = NONBLOCKING_MIMG.with(|c| c.borrow().clone());
    if let Some(cb) = nb_cb {
        if MIMG_PATHS_INFLIGHT.lock().unwrap_or_else(|e| e.into_inner()).insert(key) {
            let owned = text.to_string();
            let warm = move || {
                let fresh = paths(&owned);
                let non_empty = !fresh.is_empty();
                {
                    let mut g = MIMG_PATHS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
                    if g.len() >= MIMG_PATHS_CAP {
                        g.retain(|_, (t, _)| t.elapsed() < MIMG_PATHS_TTL * 3);
                        if g.len() >= MIMG_PATHS_CAP { g.clear(); }
                    }
                    g.insert(key, (std::time::Instant::now(), fresh));
                }
                MIMG_PATHS_INFLIGHT.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
                if non_empty {
                    MIMG_PATHS_VER.fetch_add(1, std::sync::atomic::Ordering::Release);
                    if let Some(on_changed) = cb { on_changed(); }
                }
            };
            if let Ok(h) = tokio::runtime::Handle::try_current() {
                h.spawn_blocking(warm);
            } else {
                std::thread::spawn(warm);
            }
        }
        return Vec::new();
    }
    let fresh = paths_with_cleaned(&cleaned, true);
    let mut g = MIMG_PATHS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= MIMG_PATHS_CAP {
        g.retain(|_, (t, _)| t.elapsed() < MIMG_PATHS_TTL * 3);
        if g.len() >= MIMG_PATHS_CAP { g.clear(); }
    }
    g.insert(key, (std::time::Instant::now(), fresh.clone()));
    fresh
}
/// Img.message_allowed: both the saved message and the exact spelling authorize the path.
/// A path that does not climb: no `.` or `..` part under this system's separators (Windows: `\\` and `/`), and on Unix no `\\` at all.
pub fn no_climb(p: &str) -> bool { !(cfg!(unix) && p.contains('\\')) && !p.split(crate::plat::fs::SEPS).any(|x| x == "." || x == "..") }
pub fn message_allowed(text: &str, path: &str) -> bool {
    is_image(path) && no_climb(path) && paths(text).iter().any(|p| p == path)
}

// ---- effects/message_image.js
fn sha_hex(v: &[u8]) -> String { hex::encode(Sha256::digest(v)) }
/// mi_type: a raster signature and its dimensions; Err for anything else or too big.
pub fn image_type(b: &[u8]) -> Result<&'static str, &'static str> {
    let (mut ext, mut w, mut h) = ("", 0u64, 0u64);
    let le = |i: usize, n: usize| (0..n).fold(0u64, |a, k| a | (b[i + k] as u64) << (8 * k));
    let be = |i: usize, n: usize| (0..n).fold(0u64, |a, k| a << 8 | b[i + k] as u64);
    if b.len() >= 24 && b[..8] == [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a] && &b[12..16] == b"IHDR" { ext = "png"; w = be(16, 4); h = be(20, 4) }
    else if b.len() >= 10 && (&b[..6] == b"GIF87a" || &b[..6] == b"GIF89a") { ext = "gif"; w = le(6, 2); h = le(8, 2) }
    else if b.len() >= 26 && &b[..2] == b"BM" && le(14, 4) >= 40 { ext = "bmp"; let wi = le(18, 4) as u32 as i32; let hi = le(22, 4) as u32 as i32; w = if wi > 0 { wi as u64 } else { 0 }; h = hi.unsigned_abs() as u64 }
    else if b.len() >= 30 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        ext = "webp";
        match &b[12..16] {
            b"VP8X" => { w = le(24, 3) + 1; h = le(27, 3) + 1 }
            b"VP8L" if b[20] == 0x2f => { let n = le(21, 4); w = (n & 0x3fff) + 1; h = ((n >> 14) & 0x3fff) + 1 }
            b"VP8 " if b[23..26] == [0x9d, 1, 0x2a] => { w = le(26, 2) & 0x3fff; h = le(28, 2) & 0x3fff }
            _ => {}
        }
    } else if b.len() >= 4 && b[0] == 0xff && b[1] == 0xd8 {
        ext = "jpg"; let mut i = 2usize;
        while i + 4 <= b.len() {
            if b[i] != 0xff { break } i += 1;
            while i < b.len() && b[i] == 0xff { i += 1 }
            if i >= b.len() { break }
            let marker = b[i]; i += 1;
            if marker == 0xda || marker == 0xd9 { break }
            if marker == 0x01 || (0xd0..=0xd7).contains(&marker) { continue }
            if i + 2 > b.len() { break }
            let len = be(i, 2) as usize;
            if len < 2 || i + len > b.len() { break }
            if [0xc0, 0xc1, 0xc2, 0xc3, 0xc5, 0xc6, 0xc7, 0xc9, 0xca, 0xcb, 0xcd, 0xce, 0xcf].contains(&marker) && len >= 8 { h = be(i + 3, 2); w = be(i + 5, 2); break }
            i += len;
        }
    }
    if ext.is_empty() || !(w > 0 && h > 0 && w.saturating_mul(h) <= MI_PIXELS) { return Err("Unsupported or oversized image") }
    Ok(ext)
}
/// Read a verified regular-file handle once, enforcing the size cap and unchanged metadata across the read.
fn read_opened_image(mut f: std::fs::File, st: &std::fs::Metadata) -> Result<Vec<u8>, &'static str> {
    if st.is_file() && st.len() == 0 { return Err("Image pending") }
    if !st.is_file() || st.len() > MI_BYTES { return Err("Image unavailable") }
    let mut b = Vec::with_capacity(st.len() as usize);
    f.by_ref().take(st.len() + 1).read_to_end(&mut b).map_err(|_| "Image truncated")?;
    if b.len() as u64 != st.len() { return Err("Image truncated") }
    let after = f.metadata().map_err(|_| "Image changed")?;
    if after.len() != st.len() || after.mtime() != st.mtime() || after.mtime_nsec() != st.mtime_nsec() || after.ctime() != st.ctime() || after.ctime_nsec() != st.ctime_nsec() { return Err("Image changed") }
    Ok(b)
}
/// mi_regular + mi_read: a regular file (not a link), 1..=24 MiB, opened without following, unchanged while read.
pub fn read_image(file: &Path) -> Result<Vec<u8>, &'static str> {
    read_stamped(file).map(|(b, _)| b)
}
type Stamped = (Vec<u8>, std::time::SystemTime);
fn read_stamped(file: &Path) -> Result<Stamped, &'static str> {
    let before = std::fs::symlink_metadata(file).map_err(|_| "Image unavailable")?;
    if before.is_file() && before.len() == 0 { return Err("Image pending") }
    if !before.is_file() || before.file_type().is_symlink() || before.len() > MI_BYTES { return Err("Image unavailable") }
    let f = std::fs::OpenOptions::new().read(true).custom_flags(crate::plat::fs::O_NONBLOCK | crate::plat::fs::O_NOFOLLOW).open(file).map_err(|_| "Image unavailable")?;
    let st = f.metadata().map_err(|_| "Image unavailable")?;
    if !st.is_file() || st.dev() != before.dev() || st.ino() != before.ino() || st.len() != before.len() { return Err("Image changed") }
    Ok((read_opened_image(f, &st)?, st.modified().unwrap_or_else(|_| std::time::SystemTime::now())))
}
/// mi_dir: <home>/message-images, private (0700, ours).
fn snapshot_dir(home: &Path) -> Result<PathBuf, &'static str> {
    let dir = home.join("message-images");
    std::fs::create_dir_all(&dir).map_err(|_| "Private image directory unavailable")?;
    { use crate::plat::fs::PermissionsExt; let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)); } // mkdirSync(mode) + umask: made 0700 here
    let st = std::fs::symlink_metadata(&dir).map_err(|_| "Private image directory unavailable")?;
    if !st.is_dir() || st.file_type().is_symlink() || (st.mode() & 0o077) != 0 || st.uid() != crate::plat::fs::uid() { return Err("Private image directory unavailable") }
    Ok(dir)
}
#[cfg(all(unix, any(target_os = "macos", test)))]
const MACOS_SYSTEM_ALIASES: [(&str, &str); 2] = [
    ("tmp", "private/tmp"),
    ("var", "private/var"),
];

/// On macOS, `/tmp` and `/var` are stock root-owned symlinks to `private/tmp` and `private/var`.
/// Rewrite a leading alias under `root` to its stock target only when `root/<alias>` is actually a
/// symlink pointing to that stock target (and owned by root when `root` is `/`). Any symlink deeper
/// in the path or at the target itself is left untouched so `no_link_on` still rejects it.
#[cfg(all(unix, any(target_os = "macos", test)))]
fn normalize_system_aliases_under(file: PathBuf, root: &Path, aliases: &[(&str, &str)]) -> PathBuf {
    for &(alias, target_rel) in aliases {
        let alias_path = root.join(alias);
        let Ok(rest) = file.strip_prefix(&alias_path) else { continue };
        if rest.as_os_str().is_empty() { continue }
        let Ok(meta) = std::fs::symlink_metadata(&alias_path) else { continue };
        if !meta.file_type().is_symlink() { continue }
        if root == Path::new("/") && meta.uid() != 0 { continue }
        let Ok(link) = std::fs::read_link(&alias_path) else { continue };
        let target_path = root.join(target_rel);
        if link == Path::new(target_rel) || link == target_path {
            return target_path.join(rest);
        }
    }
    file
}

// Resolve only the configured home prefix. The bots directory, bot ID and
// every component below them must still pass the no-link checks unchanged.
pub(super) fn physical_bot_path(home: &Path, file: &Path) -> Option<PathBuf> {
    let suffix = file.strip_prefix(home).ok()?;
    if !suffix.starts_with("bots") { return None }
    Some(crate::plat::fs::canonicalize(home).ok()?.join(suffix))
}

fn normalize_source_path(file: PathBuf) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        normalize_system_aliases_under(file, Path::new("/"), &MACOS_SYSTEM_ALIASES)
    }
    #[cfg(not(target_os = "macos"))]
    {
        file
    }
}

fn source_with(src: &str, normalize: impl FnOnce(PathBuf) -> PathBuf) -> Result<PathBuf, &'static str> {
    // (Windows: a backslash is a separator there, not refused)
    if src.len() > 1024 || (cfg!(windows) && (src.chars().skip(2).any(|c| c == ':') || super::fm::check_win_path(src).is_err())) || !crate::present::spelling::local_spelling(src) || src.contains(['\0', '\r', '\n']) || (cfg!(unix) && src.contains('\\')) || src.split(crate::plat::fs::SEPS).any(|x| x == "." || x == "..") { return Err("Invalid image path") }
    let file = match src.strip_prefix("~/") { Some(rest) => PathBuf::from(crate::plat::dirs::home_or_empty()).join(rest), None => PathBuf::from(src) };
    let l = file.to_string_lossy().to_lowercase();
    if !file.is_absolute() || !(l.ends_with(".png") || l.ends_with(".jpg") || l.ends_with(".jpeg") || l.ends_with(".gif") || l.ends_with(".webp") || l.ends_with(".bmp")) { return Err("Invalid image path") }
    let file = normalize(file);
    if !crate::plat::fs::no_link_on(&file).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { "Image pending" } else { "Invalid image path" })? { return Err("Image symlink") }
    Ok(file)
}

/// mi_source: the source path to read: absolute or ~/, an image extension, no "." or ".." part, no NUL CR LF or backslash, and no symlink anywhere on it
/// (on macOS, the stock `/tmp` -> `private/tmp` and `/var` -> `private/var` system aliases are normalized to their physical prefix first).
pub fn source(src: &str) -> Result<PathBuf, &'static str> {
    source_with(src, normalize_source_path)
}
fn valid_name(n: &str) -> bool { n.len() > 65 && n.as_bytes()[64] == b'.' && n[..64].bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) && matches!(&n[65..], "png" | "jpg" | "gif" | "webp" | "bmp") }
pub fn ref_name(entry: &str, source: &str) -> String { format!("{}.json", sha_hex(format!("{entry}\0{source}").as_bytes())) }
/// What a ref says besides the image: the thread of the message.
pub struct Snap { pub path: PathBuf, pub thread: Option<String> }
/// The ref half of mi_snapshot: the snapshot an existing ref names, checked against its own hash; never makes one.
pub fn lookup(home: &Path, entry: &str, src: &str) -> Result<Snap, &'static str> {
    if entry.is_empty() || entry.len() > 1024 { return Err("") }
    let dir = snapshot_dir(home)?; let rf = dir.join(ref_name(entry, src));
    let st = std::fs::symlink_metadata(&rf).map_err(|_| "")?;
    if !st.is_file() || st.file_type().is_symlink() || st.len() > 256 { return Err("") }
    let j: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&rf).map_err(|_| "")?).map_err(|_| "")?;
    let name = j.get("image").and_then(|v| v.as_str()).unwrap_or("");
    if !valid_name(name) { return Err("") }
    let file = dir.join(name); let b = read_image(&file)?; let ext = image_type(&b)?;
    if name == format!("{}.{ext}", sha_hex(&b)) { Ok(Snap { path: file, thread: j.get("thread").and_then(|v| v.as_str()).map(str::to_string) }) } else { Err("") }
}
/// Write the thread into a ref hub made (it has none), so the deleted-thread check can apply to it from now on.
pub fn set_thread(home: &Path, entry: &str, src: &str, thread: &str) -> bool {
    let Ok(dir) = snapshot_dir(home) else { return false };
    let rf = dir.join(ref_name(entry, src));
    let Ok(text) = std::fs::read_to_string(&rf) else { return false };
    let Ok(mut j) = serde_json::from_str::<serde_json::Value>(&text) else { return false };
    if j.get("thread").is_some() { return true }
    j["thread"] = serde_json::json!(thread);
    let tmp = rf.with_extension("json.thread");
    let ok = (|| { use std::io::Write; let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?; f.write_all(j.to_string().as_bytes())?; crate::plat::fs::rename(&tmp, &rf) })();
    let _ = std::fs::remove_file(&tmp); ok.is_ok()
}
fn read_source_bytes(link: impl FnOnce() -> Result<std::fs::File, &'static str>, src: &str, normalize: &impl Fn(PathBuf) -> PathBuf) -> Result<Stamped, &'static str> {
    match source_with(src, normalize) {
        Ok(file) => {
            let b = read_stamped(&file)?;
            if source_with(src, normalize)? != file { return Err("") }
            Ok(b)
        }
        Err("Image symlink") => {
            let file = link()?;
            let md = file.metadata().map_err(|_| "Image unavailable")?;
            Ok((read_opened_image(file, &md)?, md.modified().unwrap_or_else(|_| std::time::SystemTime::now())))
        }
        Err(e) => Err(e),
    }
}
// A renderer may pause long enough for both metadata reads to agree, even after
// writing a valid header. Never pin that incomplete version in an immutable ref.
fn snapshot_type(b: &[u8], modified: std::time::SystemTime) -> Result<&'static str, &'static str> {
    for (magic, min) in [
        (&b"\x89PNG\r\n\x1a\n"[..], 24), (b"GIF87a", 10), (b"GIF89a", 10),
        (b"BM", 26), (b"RIFF", 30), (b"\xff\xd8", 4),
    ] {
        if b.len() < min && (magic.starts_with(b) || b.starts_with(magic)) { return Err("Image pending") }
    }
    let ext = match image_type(b) {
        Err(_) if b.starts_with(b"\xff\xd8") && !b.ends_with(b"\xff\xd9") => return Err("Image pending"),
        other => other?,
    };
    let complete = match ext {
        "png" => b.ends_with(b"\0\0\0\0IEND\xaeB`\x82"),
        "jpg" => b.ends_with(b"\xff\xd9"),
        "gif" => b.ends_with(b";"),
        "webp" => b.len() as u64 >= 8 + u32::from_le_bytes(b[4..8].try_into().unwrap()) as u64,
        "bmp" => b.len() >= u32::from_le_bytes(b[2..6].try_into().unwrap()) as usize,
        _ => false,
    };
    // Some encoders append metadata or another exposure after the end of the
    // primary image. Avoid mistaking an embedded thumbnail for the primary
    // JPEG while it is still being written.
    if complete { return Ok(ext) }
    let marker: &[u8] = match ext {
        "png" => b"\0\0\0\0IEND\xaeB`\x82",
        "jpg" => b"\xff\xd9",
        "gif" => b";",
        _ => return Err("Image pending"),
    };
    if modified.elapsed().is_ok_and(|d| d.as_secs() >= 10) && b.windows(marker.len()).any(|w| w == marker) {
        Ok(ext)
    } else { Err("Image pending") }
}
fn store_image(out: &Path, b: &[u8]) -> Result<(), &'static str> {
    match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(out) {
        Ok(mut f) => { use std::io::Write; f.write_all(b).map_err(|_| "")? }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => { if read_image(out)? != b { return Err("Image snapshot changed") } }
        Err(_) => return Err(""),
    }
    Ok(())
}

/// Do not create a message ref here. A fresh owner authorization is required
/// for every read, even when the content-addressed bytes are already local.
pub(super) fn peer_snapshot(home: &Path, bytes: &[u8], hash: &str, thread: String) -> Option<Snap> {
    if bytes.len() as u64 > MI_BYTES || sha_hex(bytes) != hash { return None }
    let ext = image_type(bytes).ok()?;
    let path = snapshot_dir(home).ok()?.join(format!("{hash}.{ext}"));
    store_image(&path, bytes).ok()?;
    Some(Snap { path, thread: Some(thread) })
}

fn snapshot_inner(home: &Path, link: impl FnOnce() -> Result<std::fs::File, &'static str>, entry: &str, src: &str, thread: &str, normalize: impl Fn(PathBuf) -> PathBuf) -> Result<Snap, &'static str> {
    if entry.is_empty() || entry.len() > 1024 { return Err("") }
    let dir = snapshot_dir(home)?; let rf = dir.join(ref_name(entry, src));
    if rf.exists() { return lookup(home, entry, src) }
    let (b, modified) = read_source_bytes(link, src, &normalize)?;
    let ext = snapshot_type(&b, modified)?;
    let name = format!("{}.{ext}", sha_hex(&b));
    let out = dir.join(&name);
    store_image(&out, &b)?;
    let tmp = rf.with_extension(format!("json.{}", &sha_hex(&b)[..16]));
    let body = serde_json::json!({"image": name, "thread": thread}).to_string();
    let r = (|| { use std::io::Write; let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?; f.write_all(body.as_bytes())?; crate::plat::fs::rename(&tmp, &rf) })();
    let _ = std::fs::remove_file(&tmp);
    r.map_err(|_| "")?;
    Ok(Snap { path: out, thread: Some(thread.to_string()) })
}
#[cfg(all(unix, test))]
fn snapshot_with(home: &Path, entry: &str, src: &str, thread: &str, normalize: impl Fn(PathBuf) -> PathBuf) -> Result<Snap, &'static str> {
    snapshot_inner(home, || Err("Image symlink"), entry, src, thread, normalize)
}
/// mi_snapshot: the snapshot file for (entry, source), made if it is not there yet; Err when it cannot be had.
pub fn snapshot(home: &Path, entry: &str, src: &str, thread: &str) -> Result<Snap, &'static str> {
    snapshot_inner(home, || Err("Image symlink"), entry, src, thread, normalize_source_path)
}
/// The hub can supply a checked file handle when the named image is a symlink.
pub(super) fn snapshot_with_link(home: &Path, entry: &str, src: &str, thread: &str, link: impl FnOnce() -> Result<std::fs::File, &'static str>) -> Result<Snap, &'static str> {
    snapshot_inner(home, link, entry, src, thread, |file| {
        physical_bot_path(home, &file).unwrap_or_else(|| normalize_source_path(file))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    // canonical: `source()` refuses a path with a link anywhere on it, so a TMPDIR that is itself a link (symlinked Linux /tmp, macOS /var) must be resolved first
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::canonical(&format!("mi-{n}")) }
    fn png(w: u32, h: u32) -> Vec<u8> { let mut v = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R']; v.extend(w.to_be_bytes()); v.extend(h.to_be_bytes()); v.extend([8, 6, 0, 0, 0]); v.extend([0u8; 16]); v.extend_from_slice(b"\0\0\0\0IEND\xaeB`\x82"); v }
    #[test]
    fn jpeg_metadata_after_end_does_not_hide_the_image() {
        let jpg = b"\xff\xd8\xff\xc0\x00\x08\x08\x00\x01\x00\x01\x00\xff\xd9metadata";
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(11);
        assert_eq!(snapshot_type(jpg, old), Ok("jpg"));
        assert!(snapshot_type(&jpg[..12], old).is_err());
    }

    #[test]
    fn pending_image_urls_decode_once_and_only_grant_local_paths() {
        let text = "![pending](file:///project/output%20image.png)";
        assert_eq!(paths(text), ["/project/output image.png"]);
        assert!(message_allowed(text, "/project/output image.png"));
        assert!(!message_allowed(text, "/project/output%20image.png"));
        assert!(paths("![pending](file://server/img.png)").is_empty());
        assert!(!message_allowed("![pending](file:///root/%2e%2e/img.png)", "/root/../img.png"));
    }

    /// Windows: an image an agent names as C:\\x\\y.png (the hub's own attachments are written so) is allowed, a climb under either separator is not.
    #[cfg(windows)] #[test] fn a_windows_path_is_allowed_and_a_climb_is_not() {
        let p = r"C:\x\home\attachments\t1\a-pasted-1.png";
        assert_eq!(paths(&format!("echo: look [attachment: {p}]")), [p]);
        assert!(message_allowed(&format!("[attachment: {p}]"), p));
        for q in [r"C:\x\..\y.png", r"C:\x\.\y.png", r"C:/x/../y.png"] { assert!(!message_allowed(&format!("see {q}"), q), "{q}") }
    }
    #[test] fn snapshot_refs_and_refusals() {
        let home = tmp("home"); let src = tmp("src"); let f = src.join("p.png"); std::fs::write(&f, png(8, 8)).unwrap();
        let fs = f.to_string_lossy().into_owned();
        let s = snapshot(&home, "m1", &fs, "t1").unwrap(); assert!(s.path.starts_with(home.join("message-images")) && s.thread.as_deref() == Some("t1"));
        assert_eq!(std::fs::read(&s.path).unwrap(), png(8, 8)); assert!(s.path.file_name().unwrap().to_string_lossy().ends_with(".png"));
        // the file may change or go away afterwards: the snapshot answers
        std::fs::remove_file(&f).unwrap(); let again = snapshot(&home, "m1", &fs, "t1").unwrap(); assert_eq!(again.path, s.path);
        // a different message naming it has no ref and the source is gone
        assert!(snapshot(&home, "m2", &fs, "t1").is_err());
        // refusals: a link anywhere on the path, a non-raster, a relative path, "..", a big file
        let real = src.join("real"); std::fs::create_dir_all(&real).unwrap(); std::fs::write(real.join("a.png"), png(4, 4)).unwrap(); crate::plat::fs::symlink(&real, src.join("ln")).unwrap();
        crate::plat::fs::symlink(real.join("a.png"), src.join("l.png")).unwrap(); std::fs::write(src.join("x.png"), b"<svg/>").unwrap(); std::fs::write(src.join("big.png"), vec![0u8; 25 << 20]).unwrap();
        for bad in [src.join("ln/a.png"), src.join("l.png"), src.join("x.png"), src.join("big.png"), src.join("none.png"), PathBuf::from("rel/a.png"), src.join("real/../real/a.png")] { assert!(snapshot(&home, "m3", &bad.to_string_lossy(), "t").is_err(), "{bad:?}") }
        assert!(snapshot(&home, "m3", &real.join("a.png").to_string_lossy(), "t").is_ok());
        // a ref pointing at something that is not its own hash is refused; ref names are hub's hash of entry NUL path
        assert_eq!(ref_name("e", "/p.png").len(), 64 + 5); assert_eq!(ref_name("e", "/p.png"), format!("{}.json", sha_hex(b"e\0/p.png")));
        // m1's own snapshot (not "the first .png in the folder": read_dir order differs between hosts) is replaced by another image: its hash no longer fits its name
        std::fs::write(&s.path, png(9, 9)).unwrap(); assert!(snapshot(&home, "m1", &fs, "t1").is_err());
    }
    #[cfg(unix)]
    #[test]
    fn macos_system_aliases_normalize_and_still_reject_user_symlinks() {
        let home = tmp("mac-home");
        let root = tmp("mac-root");
        let priv_tmp = root.join("private/tmp/repro");
        let priv_var = root.join("private/var/folders/ab/T");
        std::fs::create_dir_all(&priv_tmp).unwrap();
        std::fs::create_dir_all(&priv_var).unwrap();
        let tmp_img = priv_tmp.join("example.png");
        let var_img = priv_var.join("shot.png");
        let png_tmp = png(6, 6);
        let png_var = png(8, 8);
        std::fs::write(&tmp_img, &png_tmp).unwrap();
        std::fs::write(&var_img, &png_var).unwrap();
        // Stock macOS relative symlinks: /tmp -> private/tmp, /var -> private/var
        crate::plat::fs::symlink("private/tmp", root.join("tmp")).unwrap();
        crate::plat::fs::symlink("private/var", root.join("var")).unwrap();

        let norm = |p: PathBuf| normalize_system_aliases_under(p, &root, &MACOS_SYSTEM_ALIASES);
        let tmp_alias = root.join("tmp/repro/example.png").to_string_lossy().into_owned();
        let var_alias = root.join("var/folders/ab/T/shot.png").to_string_lossy().into_owned();
        let tmp_real = tmp_img.to_string_lossy().into_owned();

        // System aliases resolve to their physical /private/* targets
        assert_eq!(source_with(&tmp_alias, norm), Ok(tmp_img.clone()));
        assert_eq!(source_with(&var_alias, norm), Ok(var_img.clone()));

        // Snapshot retains the image under the exact posted alias spelling, not the rewritten spelling
        let snap = snapshot_with(&home, "m-tmp", &tmp_alias, "t1", norm).unwrap();
        assert_eq!(std::fs::read(&snap.path).unwrap(), png_tmp);
        assert_eq!(lookup(&home, "m-tmp", &tmp_alias).unwrap().path, snap.path);
        assert!(lookup(&home, "m-tmp", &tmp_real).is_err());
        assert!(message_allowed(&format!("see {tmp_alias}"), &tmp_alias));
        assert!(!message_allowed(&format!("see {tmp_alias}"), &tmp_real));
        let snap_var = snapshot_with(&home, "m-var", &var_alias, "t1", norm).unwrap();
        assert_eq!(std::fs::read(&snap_var.path).unwrap(), png_var);

        // Retained snapshot still serves after the source file is removed
        std::fs::remove_file(&tmp_img).unwrap();
        assert_eq!(lookup(&home, "m-tmp", &tmp_alias).unwrap().path, snap.path);
        std::fs::write(&tmp_img, &png_tmp).unwrap();

        // User symlinks beneath /tmp or /var remain rejected
        crate::plat::fs::symlink(&tmp_img, priv_tmp.join("file-link.png")).unwrap();
        crate::plat::fs::symlink(&priv_tmp, root.join("private/tmp/dir-link")).unwrap();
        crate::plat::fs::symlink(&var_img, priv_var.join("var-link.png")).unwrap();
        for bad in [
            root.join("tmp/repro/file-link.png"),
            root.join("tmp/dir-link/example.png"),
            root.join("var/folders/ab/T/var-link.png"),
        ] {
            let s = bad.to_string_lossy().into_owned();
            assert_eq!(source_with(&s, norm), Err("Image symlink"), "{s}");
            assert!(snapshot_with(&home, "m-bad", &s, "t1", norm).is_err(), "{s}");
        }

        // Climb attempts through the alias are still refused before normalization
        let climb = format!("{}/tmp/../private/tmp/repro/example.png", root.to_string_lossy());
        assert_eq!(source_with(&climb, norm), Err("Invalid image path"));

        // Sibling prefix (/tmpfoo -> private/tmp) is NOT treated as /tmp
        crate::plat::fs::symlink("private/tmp", root.join("tmpfoo")).unwrap();
        let sibling = root.join("tmpfoo/repro/example.png").to_string_lossy().into_owned();
        assert_eq!(source_with(&sibling, norm), Err("Image symlink"));

        // A /tmp symlink pointing somewhere other than private/tmp is rejected
        let rogue_root = tmp("mac-rogue");
        let elsewhere = rogue_root.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("a.png"), png(4, 4)).unwrap();
        crate::plat::fs::symlink(&elsewhere, rogue_root.join("tmp")).unwrap();
        let norm_rogue = |p: PathBuf| normalize_system_aliases_under(p, &rogue_root, &MACOS_SYSTEM_ALIASES);
        let rogue_path = rogue_root.join("tmp/a.png").to_string_lossy().into_owned();
        assert_eq!(source_with(&rogue_path, norm_rogue), Err("Image symlink"));

        // A chained symlink (tmp -> private/tmp, and private/tmp -> real_tmp) is rejected
        let chain_root = tmp("mac-chain");
        let real_tmp = chain_root.join("real_tmp");
        std::fs::create_dir_all(&real_tmp).unwrap();
        std::fs::create_dir_all(chain_root.join("private")).unwrap();
        std::fs::write(real_tmp.join("a.png"), png(4, 4)).unwrap();
        crate::plat::fs::symlink(&real_tmp, chain_root.join("private/tmp")).unwrap();
        crate::plat::fs::symlink("private/tmp", chain_root.join("tmp")).unwrap();
        let norm_chain = |p: PathBuf| normalize_system_aliases_under(p, &chain_root, &MACOS_SYSTEM_ALIASES);
        let chain_path = chain_root.join("tmp/a.png").to_string_lossy().into_owned();
        assert_eq!(source_with(&chain_path, norm_chain), Err("Image symlink"));

        // A real directory named tmp (not a symlink) is NOT redirected to private/tmp
        let dir_root = tmp("mac-dir");
        std::fs::create_dir_all(dir_root.join("tmp")).unwrap();
        std::fs::create_dir_all(dir_root.join("private/tmp")).unwrap();
        std::fs::write(dir_root.join("tmp/a.png"), png(4, 4)).unwrap();
        std::fs::write(dir_root.join("private/tmp/a.png"), png(9, 9)).unwrap();
        let norm_dir = |p: PathBuf| normalize_system_aliases_under(p, &dir_root, &MACOS_SYSTEM_ALIASES);
        let dir_path = dir_root.join("tmp/a.png");
        assert_eq!(source_with(&dir_path.to_string_lossy(), norm_dir), Ok(dir_path));

        // Absolute stock target (<root>/private/tmp) is also accepted
        let abs_root = tmp("mac-abs");
        let abs_priv_tmp = abs_root.join("private/tmp");
        std::fs::create_dir_all(&abs_priv_tmp).unwrap();
        let abs_img = abs_priv_tmp.join("a.png");
        std::fs::write(&abs_img, png(4, 4)).unwrap();
        crate::plat::fs::symlink(&abs_priv_tmp, abs_root.join("tmp")).unwrap();
        let norm_abs = |p: PathBuf| normalize_system_aliases_under(p, &abs_root, &MACOS_SYSTEM_ALIASES);
        assert_eq!(source_with(&abs_root.join("tmp/a.png").to_string_lossy(), norm_abs), Ok(abs_img));
    }

    #[cfg(unix)]
    #[test]
    fn mimg_paths_parity_and_nonblocking() {
        let d = tmp("perf-mimg");
        std::fs::write(d.join("shot.png"), png(4, 4)).unwrap();
        let dir = d.to_string_lossy().into_owned();
        // 1. Folder + bare filename list: NonblockingMimgGuard returns [] immediately, warms in background,
        //    bumps paths_version(), and fires callback; message_allowed() stays synchronous and exact!
        let folder_text = format!("Renders in `{dir}`\n- shot.png\n");
        let v0 = paths_version();
        let fired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let fired2 = std::sync::Arc::clone(&fired);
        {
            let _g = NonblockingMimgGuard::enter_with(std::sync::Arc::new(move || {
                fired2.store(true, std::sync::atomic::Ordering::SeqCst);
            }));
            // Security path must remain synchronous & exact even under NonblockingMimgGuard
            assert!(message_allowed(&folder_text, &format!("{dir}/shot.png")));
            let cold = paths_for_present(&folder_text);
            assert!(cold.is_empty(), "cold folder-list under NonblockingMimgGuard must not block");
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !fired.load(std::sync::atomic::Ordering::SeqCst) {
            assert!(std::time::Instant::now() < deadline, "background mimg warm never fired callback");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(paths_version() > v0, "paths_version must bump when folder-list finds images");
        assert_eq!(paths_for_present(&folder_text), vec![format!("{dir}/shot.png")]);

        // 2. Prose with many absolute paths & dirs (no image ext) vs absolute image path + many dirs
        let prose_no_ext = format!(
            "Checked `{dir}`, `/usr/bin`, `/usr/lib`, `/etc/hosts`, `/var/log`, `~/Documents/project/src/main.rs`.\n\
             Updated `native/host/src/present/thread.rs` and `native/host/src/files/mimg.rs`.\n"
        ).repeat(10);
        assert!(paths(&prose_no_ext).is_empty());
        assert!(paths_for_present(&prose_no_ext).is_empty());

        let prose_abs_img = format!(
            "Checked `{dir}`, `/usr/bin`, `/usr/lib`, `/etc/hosts`, `/var/log`, `~/Documents/project/src`.\n\
             Rendered {dir}/shot.png successfully.\n"
        );
        assert_eq!(paths(&prose_abs_img), vec![format!("{dir}/shot.png")]);
        assert_eq!(paths_for_present(&prose_abs_img), vec![format!("{dir}/shot.png")]);
    }
}
