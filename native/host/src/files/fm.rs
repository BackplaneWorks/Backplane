//! core/fm in Rust: what the Files tab and /img may name. Security rules live here, with
//! property tests over hostile corpora (test/files/hostile_paths.tsv). Laws fm_kind_*, fm_safe_*,
//! fm_files_safe_*, fm_parent_*, fm_join_root, plus the symlink/containment rule of server's DirJob.sh.
use std::path::{Component, Path, PathBuf};

/// Fm.ext: the last 12 characters of a name, lower case (a name is short).
pub fn ext(name: &str) -> String {
    let n = name.chars().count();
    name.chars().skip(n.saturating_sub(12)).collect::<String>().to_ascii_lowercase()
}
fn ends(xs: &[&str], e: &str) -> bool { xs.iter().any(|x| e.ends_with(x)) }

/// Supported SolidCraft CAD / 3D model file extensions (lowercase, with leading dot).
pub const CAD_EXTS: &[&str] = &[".step", ".stp", ".sc", ".solidcraft", ".iges", ".igs", ".stl", ".3mf", ".obj", ".glb"];

/// Whether `name` is a CAD or 3D model file supported by the SolidCraft pane / viewers.
pub fn is_cad(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    CAD_EXTS.iter().any(|x| l.len() > x.len() && l.ends_with(x))
}

/// Binary CAD/mesh containers whose raw bytes are not useful text for `files_read`.
pub fn is_binary_cad(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    [".sc", ".solidcraft", ".3mf", ".glb"].iter().any(|x| l.ends_with(x))
}

/// Fm.kind: "board", "schematic", "3d", "image", "pdf" or "" (listed only).
pub fn kind(name: &str) -> &'static str {
    let e = ext(name);
    if e.ends_with(".kicad_pcb") || e.ends_with(".pcbdoc") { "board" } else if e.ends_with(".kicad_sch") || e.ends_with(".schdoc") { "schematic" }
    // a Gerber, drill or job file: drawn on the Board page (kicad/gerber)
    else if crate::files::kicad::gerber::is_fab_file(name) { "board" }
    else if is_cad(name) { "3d" }
    else if ends(&[".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp"], &e) { "image" }
    else if e.ends_with(".pdf") { "pdf" } else { "" }
}
/// Fm.preview: project notes open as text, otherwise the design kind.
pub fn preview(name: &str) -> &'static str {
    if note_text(name) || code_text(name) { "text" } else { kind(name) }
}
/// The notes the Files tab has always previewed.
pub fn note_text(name: &str) -> bool { ends(&[".txt", ".md", ".markdown", ".csv", ".json", ".log", ".yaml", ".yml"], &ext(name)) }
/// Source and config the Files tab opens in its editor (it loads and saves them through `files.op load` / `save`, inside the project;
/// `/img` previews them as text as it does a note). No key, certificate or env file is among them.
pub fn code_text(name: &str) -> bool {
    let n = name.rsplit('/').next().unwrap_or(name).to_ascii_lowercase();
    matches!(n.as_str(), "makefile" | "dockerfile" | "cmakelists.txt" | "license" | "readme")
        || ends(&[".rs", ".toml", ".py", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".c", ".h", ".cpp", ".hpp", ".cc", ".ino", ".sh", ".go", ".swift", ".kt", ".java", ".css", ".html",
            ".xml", ".tsv", ".kicad_pro", ".kicad_dru", ".kicad_sym", ".kicad_mod", ".net", ".wgsl", ".lua", ".sql", ".mdx"], &ext(name))
}

/// Fm.safe: from the root, no ".." part, never absolute. (NUL is refused as well: no path holds one.)
/// Windows: a backslash separates parts too (`..\x` climbs), and no `:` (a drive, `C:x`, or a file's stream).
pub fn safe(rel: &str) -> bool { !crate::plat::fs::is_abs(rel) && !rel.contains('\0') && rel.split(crate::plat::fs::SEPS).all(|p| p != "..") && !(cfg!(windows) && rel.contains(':')) }
/// Fm.drive: "C:" at the start.
fn drive(rel: &str) -> bool { rel.chars().nth(1) == Some(':') }
/// Fm.files.safe: Fm.safe, and nothing Windows would read as another place.
pub fn files_safe(rel: &str) -> bool { safe(rel) && !rel.contains('\\') && !drive(rel) }

/// Returns the uppercased Windows reserved device name (e.g. `"AUX"`, `"COM1"`, `"LPT¹"`) if `name`
/// (a single path segment) collides with a Win32 reserved device name, per Microsoft Learn
/// ("Naming Files, Paths, and Namespaces"): CON, PRN, AUX, NUL, COM0–COM9, COM¹/²/³, LPT0–LPT9, LPT¹/²/³,
/// matched case-insensitively on the stem before the first `.` after trimming trailing spaces/dots.
pub fn win_device_stem(name: &str) -> Option<String> {
    let trimmed = name.trim_end_matches([' ', '.']);
    let base = trimmed.split('.').next().unwrap_or(trimmed);
    let stem = base.trim_end_matches(' ');
    let b = stem.as_bytes();
    if b.len() == 3
        && (b.eq_ignore_ascii_case(b"CON")
            || b.eq_ignore_ascii_case(b"PRN")
            || b.eq_ignore_ascii_case(b"AUX")
            || b.eq_ignore_ascii_case(b"NUL"))
    {
        return Some(stem.to_ascii_uppercase());
    }
    if b.len() >= 4 && (b[..3].eq_ignore_ascii_case(b"COM") || b[..3].eq_ignore_ascii_case(b"LPT")) {
        let mut rest = stem[3..].chars();
        if let (Some(c), None) = (rest.next(), rest.next()) {
            if matches!(c, '0'..='9' | '\u{00B9}' | '\u{00B2}' | '\u{00B3}') {
                return Some(format!("{}{c}", stem[..3].to_ascii_uppercase()));
            }
        }
    }
    None
}

/// Validates a single filename or directory name for Windows / Git for Windows compatibility across all platforms.
/// Rejects Win32 reserved device names (with or without extensions) and trailing dots or spaces.
/// Call on creation, write, and rename targets only — never on reads, opens, or deletes of existing Unix files.
pub fn check_win_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name == "." || name == ".." {
        return Ok(());
    }
    if let Some(dev) = win_device_stem(name) {
        return Err(format!(
            "\"{name}\" uses the Windows reserved device name \"{dev}\", which cannot be checked out on Windows (Git for Windows). Please choose another name."
        ));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err(format!(
            "\"{name}\" ends with a trailing dot or space, which is invalid on Windows and cannot be checked out on Git for Windows. Please choose another name."
        ));
    }
    Ok(())
}

fn format_win_path_err(path: &str, seg: &str) -> String {
    if seg == path {
        return check_win_name(seg).unwrap_err();
    }
    if let Some(dev) = win_device_stem(seg) {
        format!(
            "\"{path}\" contains \"{seg}\", which uses the Windows reserved device name \"{dev}\" and cannot be checked out on Windows (Git for Windows). Please choose another name."
        )
    } else {
        format!(
            "\"{path}\" contains \"{seg}\", which ends with a trailing dot or space and is invalid on Windows (Git for Windows). Please choose another name."
        )
    }
}

/// Strip leading Windows extended-length (`\\?\`), UNC (`\\server\share` / `//server/share` on Windows),
/// or drive (`C:\` / `C:/` / `/C:/`) prefix and return the remaining byte offset into `path`
/// (never trimming trailing whitespace).
fn path_body_start(path: &str) -> usize {
    // Windows extended-length prefix: \\?\UNC\server\share\... or \\?\C:\...
    if let Some(rest) = path.strip_prefix("\\\\?\\") {
        if rest.len() >= 4 && rest.as_bytes()[..4].eq_ignore_ascii_case(b"UNC\\") {
            let unc = &rest[4..];
            if let Some(i1) = unc.find(['/', '\\']) {
                let after_srv = &unc[i1 + 1..];
                if let Some(i2) = after_srv.find(['/', '\\']) {
                    return 8 + i1 + 1 + i2 + 1;
                }
            }
            return 8;
        }
        let b = rest.as_bytes();
        if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/') {
            return 6;
        }
        return 4;
    }
    // Backslash UNC prefix (\\server\share\...) on any OS, or forward-slash UNC (//server/share/...) on Windows only.
    // On POSIX, //aux or //tmp/aux is a root path with redundant slashes, never a UNC share.
    let is_unc = path.starts_with("\\\\") || (cfg!(windows) && path.starts_with("//"));
    if is_unc {
        let rest = &path[2..];
        if let Some(i1) = rest.find(['/', '\\']) {
            let after_srv = &rest[i1 + 1..];
            if let Some(i2) = after_srv.find(['/', '\\']) {
                return 2 + i1 + 1 + i2 + 1;
            }
        }
        return 2;
    }
    let b = path.as_bytes();
    let drive_sep = |idx: usize| b.get(idx).is_some_and(|&c| c == b'/' || c == b'\\');
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (cfg!(windows) || drive_sep(2)) {
        return 2;
    }
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' && drive_sep(3) {
        return 3;
    }
    0
}

fn path_segments_with_ends(path: &str) -> Vec<(&str, usize)> {
    let start = path_body_start(path);
    let bytes = path.as_bytes();
    let mut out = Vec::new();
    let mut i = start;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i] == b'/' || bytes[i] == b'\\') {
            i += 1;
        }
        let seg_start = i;
        while i < bytes.len() && bytes[i] != b'/' && bytes[i] != b'\\' {
            i += 1;
        }
        if i > seg_start {
            let seg = &path[seg_start..i];
            if seg != "." && seg != ".." {
                out.push((seg, i));
            }
        }
    }
    out
}

/// Validates every segment of a project-relative (or full) path for Windows / Git for Windows compatibility.
pub fn check_win_path(path: &str) -> Result<(), String> {
    for (seg, _) in path_segments_with_ends(path) {
        if check_win_name(seg).is_err() {
            return Err(format_win_path_err(path, seg));
        }
    }
    Ok(())
}

/// Validates a path being created on the OS filesystem:
/// - For relative paths, checks every segment.
/// - For absolute paths, always checks the final segment plus every non-existent ancestor segment
///   that would be created, avoiding false positives on pre-existing OS directories outside the repo
///   (e.g. a Unix home directory `/home/con`).
pub fn check_win_new_path(path: &str) -> Result<(), String> {
    let b = path.as_bytes();
    let is_abs = path.starts_with('/')
        || path.starts_with('\\')
        || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':');
    if !is_abs {
        return check_win_path(path);
    }
    let segs = path_segments_with_ends(path);
    if segs.is_empty() {
        return Ok(());
    }
    // Find the deepest existing ancestor directory prefix (excluding the final segment itself, which is always checked).
    // Require `is_dir()` and (on Windows) never treat a segment that fails `check_win_name` as an existing dir,
    // since Win32 resolves DOS device names like `C:\proj\aux` as existing devices.
    let mut first_to_check = 0usize;
    for (idx, &(seg, end)) in segs.iter().enumerate().take(segs.len().saturating_sub(1)).rev() {
        if cfg!(windows) && check_win_name(seg).is_err() {
            continue;
        }
        if std::fs::symlink_metadata(&path[..end]).is_ok_and(|m| m.is_dir()) {
            first_to_check = idx + 1;
            break;
        }
    }
    for &(seg, _) in &segs[first_to_check..] {
        if check_win_name(seg).is_err() {
            return Err(format_win_path_err(path, seg));
        }
    }
    Ok(())
}

/// Validates a path being created relative to a known project `root`: if `path` is inside `root`,
/// checks every segment within the repository (even pre-existing folders like `boards/aux/`);
/// otherwise falls back to [`check_win_new_path`].
pub fn check_win_under(root: &Path, path: &str) -> Result<(), String> {
    if !root.as_os_str().is_empty() {
        let norm = |s: &str| {
            let s = s.replace('\\', "/");
            s.strip_prefix("//?/").unwrap_or(&s).to_string()
        };
        let norm_root = norm(&root.to_string_lossy());
        let norm_root = norm_root.trim_end_matches('/');
        let norm_path = norm(path);
        let under = if cfg!(windows) {
            norm_path.len() > norm_root.len()
                && norm_path.as_bytes()[..norm_root.len()].eq_ignore_ascii_case(norm_root.as_bytes())
                && norm_path.as_bytes().get(norm_root.len()) == Some(&b'/')
        } else {
            norm_path.starts_with(norm_root)
                && norm_path.as_bytes().get(norm_root.len()) == Some(&b'/')
        };
        if under {
            let rel = &norm_path[norm_root.len() + 1..];
            return check_win_path(rel);
        }
    }
    check_win_new_path(path)
}

/// Fm.join / Fm.last / Fm.parent
pub fn join(dir: &str, name: &str) -> String { if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") } }
pub fn last(p: &str) -> &str { p.rsplit(crate::plat::fs::SEPS).next().unwrap_or(p) }
pub fn parent(dir: &str) -> String {
    let cut = dir.len() - last(dir).len() - usize::from(dir.contains(crate::plat::fs::SEPS));
    dir[..cut].to_string()
}

/// Img.is_image / Img.viewable's path half: absolute or `~/`, with an image extension.
fn abs_or_home(p: &str) -> bool { crate::plat::fs::is_abs(p) || p.starts_with("~/") }
pub fn is_image(p: &str) -> bool { abs_or_home(p) && ends(&[".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".svg"], &p.to_lowercase()) }
/// Img.viewable: what /img serves.
pub fn viewable(p: &str) -> bool {
    // since PR #960 a cwd-relative path is no viewer path at all: every kind needs an absolute or ~/ path
    abs_or_home(p) && (is_image(p) || preview(p) == "text" || p.chars().rev().take(4).collect::<String>().to_lowercase() == "fdp.")
}
/// Img.ctype
pub fn ctype(p: &str) -> &'static str {
    let l = p.to_lowercase();
    if preview(&l) == "text" { "text/plain; charset=utf-8" } else if l.ends_with(".pdf") { "application/pdf" } else if l.ends_with(".png") { "image/png" }
    else if l.ends_with(".jpg") || l.ends_with(".jpeg") { "image/jpeg" } else if l.ends_with(".gif") { "image/gif" } else if l.ends_with(".webp") { "image/webp" } else if l.ends_with(".svg") { "image/svg+xml" }
    else if l.ends_with(".mp4") { "video/mp4" } else if l.ends_with(".mov") { "video/quicktime" } else if l.ends_with(".m4v") { "video/x-m4v" } else if l.ends_with(".webm") { "video/webm" } else if l.ends_with(".3gp") { "video/3gpp" } else if l.ends_with(".mkv") { "video/x-matroska" }
    else { "image/bmp" }
}

/// Att.from_uri("file://" ++ s): trim, then percent-decode as UTF-8 (a bad escape stays as written, `+` stays).
/// A decoded path is used once; "%2e%2e" is the literal name "..", which `safe` then refuses where it matters.
pub fn from_uri(s: &str) -> String {
    let t = s.trim().as_bytes(); let mut out = Vec::with_capacity(t.len()); let mut i = 0;
    let hex = |b: u8| (b as char).to_digit(16);
    while i < t.len() {
        match (t[i], t.get(i + 1).and_then(|b| hex(*b)), t.get(i + 2).and_then(|b| hex(*b))) {
            (b'%', Some(h), Some(l)) => { out.push((h * 16 + l) as u8); i += 3 }
            _ => { out.push(t[i]); i += 1 }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Resolve `rel` under `root` the way DirJob.sh does (`pwd -P` of both; the real target must be the
/// real root or below it). Symlinks that leave the root, `..`, absolute and NUL paths all yield None.
pub fn contained(root: &Path, rel: &str) -> Option<PathBuf> {
    if !safe(rel) { return None }
    let rr = crate::plat::fs::canonicalize(root).ok()?;
    let target = if rel.is_empty() { rr.clone() } else { crate::plat::fs::canonicalize(rr.join(rel)).ok()? };
    // case "$(pwd -P)/" in "$rr"/*) : the root itself, or a path below it, by whole components
    if target == rr || target.starts_with(&rr) { Some(target) } else { None }
}
/// Only normal components: a belt for callers that join a path they did not canonicalize.
pub fn plain(rel: &str) -> bool { Path::new(rel).components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plat::fs::symlink;
    // laws fm_kind_board fm_kind_schematic fm_kind_model fm_kind_pdf fm_kind_image fm_kind_other
    #[test] fn fm_kind() {
        for (n, k) in [("a.kicad_pcb","board"),("A.KICAD_PCB","board"),("x.kicad_sch","schematic"),("m.step","3d"),("m.STP","3d"),("m.glb","3d"),("case.sc","3d"),("case.solidcraft","3d"),("p.iges","3d"),("p.IGS","3d"),("m.stl","3d"),("m.3mf","3d"),("m.obj","3d"),("p.PDF","pdf"),("i.png","image"),("i.JpEg","image"),("n.txt",""),("Makefile",""),("",""),("a.kicad_pcb.bak","")] { assert_eq!(kind(n), k, "{n}") }
        assert!(is_binary_cad("a.sc") && is_binary_cad("a.SOLIDCRAFT") && is_binary_cad("a.3mf") && is_binary_cad("a.glb"));
        assert!(!is_binary_cad("a.step") && !is_binary_cad("a.txt"));
        assert!(!is_cad(".sc") && !is_cad(".step") && !is_cad("step"));
        assert_eq!(preview("n.md"), "text"); assert_eq!(preview("a.kicad_pcb"), "board"); assert_eq!(preview("x.YAML"), "text");
    }
    // laws fm_safe_up fm_safe_abs fm_safe_down fm_files_safe_*
    #[test] fn fm_safe_rules() {
        for p in ["", "a", "a/b/c.txt", "..a", "a..", "a/..b/c", "a/.../b", ".hidden/x", "a//b"] { assert!(safe(p), "{p}") }
        for p in ["..", "../x", "a/..", "a/../b", "/etc/passwd", "/", "a/b/../../..", "a\0b"] { assert!(!safe(p), "{p}") }
        assert!(!files_safe("a\\b")); assert!(!files_safe("C:x")); assert!(!files_safe("C:\\x")); assert!(files_safe("a/b")); assert!(!files_safe("\\\\host\\s"));
    }
    #[test] fn fm_parent_join() {
        assert_eq!(parent(""), ""); assert_eq!(parent("a"), ""); assert_eq!(parent("a/b"), "a"); assert_eq!(parent("a/b/c"), "a/b");
        assert_eq!(parent("/"), ""); assert_eq!(parent("a/"), "a");
        assert_eq!(join("", "x"), "x"); assert_eq!(join("a", "x"), "a/x"); assert_eq!(last("a/b"), "b");
        if cfg!(windows) {
            assert_eq!(last(r"a\b"), "b"); assert_eq!(last(r"C:\p\docs\readme.txt"), "readme.txt"); assert_eq!(last(r"a/b\c"), "c");
            assert_eq!(parent(r"a\b"), "a"); assert_eq!(parent(r"a\b\c"), r"a\b"); assert_eq!(parent(r"a/b\c"), "a/b");
            assert_eq!(parent(r"C:\p\docs\readme.txt"), r"C:\p\docs"); assert_eq!(parent(r"a\"), "a"); assert_eq!(parent(r"\"), "");
        } else {
            assert_eq!(last(r"a\b"), r"a\b"); assert_eq!(parent(r"a\b"), "");
        }
    }
    // the corpus: <expected safe 0/1> TAB <decoded rel path as JSON string>; every line is a hostile or odd path
    #[test] fn hostile_corpus() {
        let corpus = include_str!("../../../../test/files/hostile_paths.tsv");
        let mut n = 0;
        for line in corpus.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
            let (want, js) = line.split_once('\t').unwrap();
            let rel: String = serde_json::from_str(js).unwrap_or_else(|_| panic!("bad line {line}"));
            // Windows: what climbs or names a drive through a backslash or a colon is refused there (the corpus is Unix's rule)
            let win_refused = cfg!(windows) && (crate::plat::fs::is_abs(&rel) || rel.contains(':') || rel.split(crate::plat::fs::SEPS).any(|p| p == ".."));
            assert_eq!(safe(&rel), want == "1" && !win_refused, "{rel:?}"); n += 1;
        }
        assert!(n >= 40, "corpus too small: {n}");
    }
    #[test] fn percent_decoding_is_applied_once() {
        assert_eq!(from_uri("/a%20b"), "/a b"); assert_eq!(from_uri("%2e%2e/x"), "../x"); // decoded once: callers then run `safe`
        assert_eq!(from_uri("%252e%252e"), "%2e%2e"); assert!(safe("%2e%2e/x")); // a double-encoded name is a literal name
        assert_eq!(from_uri("100%"), "100%"); assert_eq!(from_uri("%zz"), "%zz"); assert_eq!(from_uri("a+b"), "a+b"); assert_eq!(from_uri("%E6%97%A5"), "日");
        assert!(!safe(&from_uri("%2e%2e%2fetc"))); assert!(!safe(&from_uri("a%2f..%2fb"))); assert!(!safe(&from_uri("%2fetc")));
    }
    fn tmp(name: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("fm-{name}")) }
    // the DirJob.sh rule: a symlink out of the root, a link chain, and a dotdot through a link are all refused
    #[test] fn containment_refuses_symlink_escapes() {
        let base = tmp("contain"); let root = base.join("root"); let out = base.join("outside");
        std::fs::create_dir_all(root.join("sub/deep")).unwrap(); std::fs::create_dir_all(&out).unwrap(); std::fs::write(out.join("secret"), "s").unwrap();
        symlink(&out, root.join("escape")).unwrap(); symlink("../outside", root.join("sub/rel_escape")).unwrap();
        symlink(root.join("sub"), root.join("inside_link")).unwrap(); symlink(root.join("escape"), root.join("chain")).unwrap();
        symlink("/etc", root.join("etc")).unwrap(); symlink("/", root.join("slash")).unwrap();
        assert!(contained(&root, "").is_some()); assert!(contained(&root, "sub/deep").is_some()); assert!(contained(&root, "inside_link/deep").is_some());
        for bad in ["escape", "escape/secret", "sub/rel_escape", "sub/rel_escape/secret", "chain", "etc", "etc/passwd", "slash", "slash/etc", "..", "sub/../../outside", "/etc", "missing", "sub/deep/../../../outside"] { assert!(contained(&root, bad).is_none(), "{bad}") }
        // a sibling that shares the root's name as a prefix is not inside it
        let sib = base.join("root-evil"); std::fs::create_dir_all(&sib).unwrap(); symlink(&sib, root.join("prefix")).unwrap(); assert!(contained(&root, "prefix").is_none());
        let _ = std::fs::remove_dir_all(&base);
    }
    #[test] fn viewable_and_ctype() {
        assert!(viewable("/x/a.PNG")); assert!(viewable("~/a.jpg")); assert!(!viewable("rel/note.md")); assert!(viewable("/x/note.md")); assert!(viewable("/a/b.pdf")); assert!(viewable("~/a.PDF"));
        assert!(!viewable("/etc/passwd")); assert!(!viewable("rel/a.pdf")); assert!(!viewable("/a/b.png.exe")); assert!(!viewable("/a/key.pem")); assert!(!viewable(""));
        assert_eq!(ctype("/a.PNG"), "image/png"); assert_eq!(ctype("/a.md"), "text/plain; charset=utf-8"); assert_eq!(ctype("/a.pdf"), "application/pdf"); assert_eq!(ctype("/a.bmp"), "image/bmp"); assert!(viewable("/x/logo.svg")); assert_eq!(ctype("/x/logo.SVG"), "image/svg+xml");
        assert_eq!(ctype("/a.mp4"), "video/mp4"); assert_eq!(ctype("/a.MOV"), "video/quicktime"); assert_eq!(ctype("/a.m4v"), "video/x-m4v"); assert_eq!(ctype("/a.webm"), "video/webm"); assert_eq!(ctype("/a.3gp"), "video/3gpp");
    }
    #[test] fn win_reserved_device_names_and_trailing_dots_or_spaces_are_refused() {
        for (bad, dev) in [
            ("aux.kicad_sch", "AUX"),
            ("AUX", "AUX"),
            ("Aux.kicad_pcb", "AUX"),
            ("con", "CON"),
            ("con.tar.gz", "CON"),
            ("PRN.txt", "PRN"),
            ("NUL.txt", "NUL"),
            ("COM0", "COM0"),
            ("COM1.sch", "COM1"),
            ("com9.kicad_pro", "COM9"),
            ("LPT0.md", "LPT0"),
            ("lpt9", "LPT9"),
            ("com\u{00B9}.kicad_sch", "COM\u{00B9}"),
            ("COM\u{00B2}", "COM\u{00B2}"),
            ("com\u{00B3}.txt", "COM\u{00B3}"),
            ("lpt\u{00B9}", "LPT\u{00B9}"),
            ("LPT\u{00B2}.sch", "LPT\u{00B2}"),
            ("lpt\u{00B3}.tar.gz", "LPT\u{00B3}"),
            ("aux.", "AUX"),
            ("aux ", "AUX"),
            ("aux. ", "AUX"),
            ("aux .kicad_sch", "AUX"),
            ("aux..kicad_sch", "AUX"),
        ] {
            assert_eq!(win_device_stem(bad).as_deref(), Some(dev), "{bad:?}");
            let e = check_win_name(bad).unwrap_err();
            assert!(e.contains(bad) && e.contains(dev) && e.contains("Windows"), "{bad:?} -> {e}");
        }
        for bad in ["board.", "notes.txt ", "foo. ", "foo.."] {
            assert!(win_device_stem(bad).is_none(), "{bad:?}");
            let e = check_win_name(bad).unwrap_err();
            assert!(e.contains(bad) && e.contains("trailing dot or space") && e.contains("Windows"), "{bad:?} -> {e}");
        }
        for ok in [
            "auxiliary.kicad_sch",
            "console.rs",
            "com10.txt",
            "lpt10",
            "con1",
            "prn2",
            "aux_sheet.kicad_sch",
            "my-aux.kicad_sch",
            "power.aux.kicad_sch",
            ".aux",
            " aux.txt",
            "com",
            "lpt",
            "normal.kicad_pcb",
        ] {
            assert!(check_win_name(ok).is_ok(), "{ok:?}");
        }
        // Nested paths (POSIX, Windows, UNC, extended-length, redundant leading slashes)
        for bad in [
            "boards/aux/main.kicad_sch",
            "boards/CON/sub/a.txt",
            "boards/foo./main.kicad_sch",
            "boards/bar /main.kicad_sch",
            "C:\\proj\\aux\\main.kicad_sch",
            "\\\\?\\C:\\proj\\aux.kicad_sch",
            "\\\\server\\share\\lpt9\\doc.txt",
            "\\\\aux",
            "//aux",
            "//tmp/aux",
        ] {
            let e = check_win_path(bad).unwrap_err();
            assert!(e.contains("Windows"), "{bad:?} -> {e}");
        }
        assert!(check_win_path("boards/auxiliary/main.kicad_sch").is_ok());
        assert!(check_win_path("C:/Users/person/console.rs").is_ok());
        // On POSIX, a relative name like `a:aux` is not a Windows drive prefix
        #[cfg(unix)]
        assert!(check_win_path("a:aux").is_ok());
        // Extended-length Windows prefix matches regular root in check_win_under
        assert!(check_win_under(Path::new("\\\\?\\C:\\proj"), "C:\\proj\\boards\\aux\\main.kicad_sch").is_err());
        assert!(check_win_under(Path::new("\\\\?\\C:\\proj"), "C:\\proj\\boards\\power\\main.kicad_sch").is_ok());
    }
    #[cfg(unix)]
    #[test] fn win_new_path_and_under_respect_existing_os_ancestors_while_checking_repo_segments() {
        let base = tmp("win-anc");
        let existing_con = base.join("con");
        let repo = existing_con.join("my-board");
        std::fs::create_dir_all(repo.join("boards/aux")).unwrap();
        // Existing ancestor outside repo (`/tmp/.../con`) does not block creating a valid project or file below it
        assert!(check_win_new_path(&existing_con.join("ok-proj").to_string_lossy()).is_ok());
        // Final reserved segment or newly created reserved ancestor is blocked
        assert!(check_win_new_path(&existing_con.join("aux").to_string_lossy()).is_err());
        assert!(check_win_new_path(&existing_con.join("newdir/aux/main.kicad_sch").to_string_lossy()).is_err());
        // Inside the repo root, even a pre-existing `boards/aux` folder is caught by check_win_under
        let err = check_win_under(&repo, &repo.join("boards/aux/main.kicad_sch").to_string_lossy()).unwrap_err();
        assert!(err.contains("aux") && err.contains("AUX"), "{err}");
        // While a valid path inside the same repo under `/tmp/.../con/my-board` succeeds
        assert!(check_win_under(&repo, &repo.join("boards/power/main.kicad_sch").to_string_lossy()).is_ok());
        let _ = std::fs::remove_dir_all(&base);
    }
}
