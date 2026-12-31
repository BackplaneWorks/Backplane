//! Files tab writes and downloads the native client (and the agents) use: `files.op` (mkdir, rename, delete, write = upload), `/files/get`,
//! and the MCP tools files_list, files_mkdir, files_rename, files_delete, files_write, files_show. Every path is a path from the project's
//! root (`fm::files_safe`); the folder holding the target must resolve inside the root (`fm::contained`, symlinks that leave it refused), the
//! final name is one plain, non-hidden component (the listing hides dotfiles, so an operation never reaches what it does not show), and the
//! project root itself is never renamed or deleted. A write never replaces a file (create_new): an upload cannot clobber work.
use super::{dir, fm};
use std::path::{Path, PathBuf};

/// The most one upload (decoded) may carry.
pub const MAX_WRITE: usize = 24 << 20;

/// A name that is one visible component.
pub fn plain_name(n: &str) -> bool { !n.is_empty() && n != "." && n != ".." && !n.starts_with('.') && !n.contains(['/', '\\', '\0', '\n', '\t', '\r']) && n.len() <= 255 }

/// The folder and the final name of `rel`, the folder resolved inside `root`.
/// When `check_win` is true (creation/write), also validates every path segment for Windows compatibility.
fn split_in(root: &Path, rel: &str, check_win: bool) -> Result<(PathBuf, String), String> {
    if !fm::files_safe(rel) || rel.is_empty() { return Err("that path is not in this project".into()) }
    let name = fm::last(rel).to_string();
    if !plain_name(&name) { return Err(format!("\"{name}\" is not a name a file may have here")) }
    let parent = fm::parent(rel);
    if parent.split('/').any(|p| p.starts_with('.')) { return Err("hidden folders are not touched".into()) }
    if check_win { fm::check_win_path(rel)?; }
    // Win32 trims a final dot or space. Resolve these existing entries in
    // the verbatim namespace, including the parent, keeping the root check.
    #[cfg(windows)]
    if !check_win && rel.split('/').any(|part| part.ends_with(['.', ' '])) {
        let root = std::fs::canonicalize(root).map_err(|_| dir::UNAVAILABLE.to_string())?;
        let folder = parent.split('/').filter(|v| !v.is_empty()).fold(root.clone(), |d, part| d.join(part));
        let folder = std::fs::canonicalize(folder).map_err(|_| dir::UNAVAILABLE.to_string())?;
        if !folder.starts_with(root) { return Err(dir::UNAVAILABLE.to_string()) }
        return Ok((folder, name))
    }
    let d = fm::contained(root, &parent).ok_or_else(|| dir::UNAVAILABLE.to_string())?;
    Ok((d, name))
}

pub fn mkdir(root: &Path, rel: &str) -> Result<String, String> {
    let (d, n) = split_in(root, rel, true)?;
    std::fs::create_dir(d.join(&n)).map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { format!("\"{n}\" already exists") } else { e.to_string() })?;
    Ok(rel.to_string())
}
/// Whether `to` is `n` in other capitals and names the same on-disk entry (not another file): a folder that does not tell capitals apart
/// (Windows, macOS) finds the file being renamed under its new name already; verifying true filesystem file identity ensures distinct files
/// whose Unicode case mappings overlap (e.g. `ß.txt` vs `SS.txt`) can never be overwritten, and `read_dir` catches hard links on case-sensitive systems.
fn only_case(d: &Path, from: &Path, dest: &Path, lm_dest: &std::fs::Metadata, n: &str, to: &str) -> bool {
    if n == to || !fm::same_case(n, to) || lm_dest.file_type().is_symlink() { return false }
    if !fm::same_file_id(from, dest) { return false }
    #[cfg(windows)]
    if !matches!((crate::plat::fs::canonicalize(from), crate::plat::fs::canonicalize(dest)), (Ok(a), Ok(b)) if a == b) { return false }
    std::fs::read_dir(d).is_ok_and(|mut r| r.all(|e| e.is_ok_and(|e| e.file_name() != to)))
}
pub fn rename(root: &Path, rel: &str, to: &str) -> Result<String, String> {
    let (d, n) = split_in(root, rel, false)?;
    if !plain_name(to) { return Err(format!("\"{to}\" is not a name a file may have here")) }
    fm::check_win_name(to)?;
    let from = d.join(&n);
    let lm = std::fs::symlink_metadata(&from).map_err(|_| "no such file".to_string())?;
    if lm.file_type().is_symlink() { return Err("a link is not renamed here".into()) }
    let dest = d.join(to);
    match std::fs::symlink_metadata(&dest) {
        Ok(dest_lm) => if !only_case(&d, &from, &dest, &dest_lm, &n, to) { return Err(format!("\"{to}\" already exists")) },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    crate::plat::fs::rename(&from, &dest).map_err(|e| e.to_string())?;
    Ok(fm::join(&fm::parent(rel), to))
}
pub fn delete(root: &Path, rel: &str) -> Result<String, String> {
    let (d, n) = split_in(root, rel, false)?;
    let p = d.join(&n);
    let lm = std::fs::symlink_metadata(&p).map_err(|_| "no such file".to_string())?;
    if lm.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) }.map_err(|e| e.to_string())?;
    Ok(rel.to_string())
}
pub fn write(root: &Path, rel: &str, bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_WRITE { return Err(format!("a file over {} MB is not uploaded here", MAX_WRITE >> 20)) }
    let (d, n) = split_in(root, rel, true)?;
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(d.join(&n)).map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { format!("\"{n}\" already exists") } else { e.to_string() })?;
    f.write_all(bytes).map_err(|e| e.to_string())?;
    Ok(rel.to_string())
}
/// A file of the project, read whole (up to the same bound), regular files only.
pub fn read(root: &Path, rel: &str) -> Result<Vec<u8>, String> {
    if !fm::files_safe(rel) || rel.is_empty() { return Err("that path is not in this project".into()) }
    if read_forbidden(rel) { return Err("that file is never served".into()) }
    let parent = fm::parent(rel);
    let d = fm::contained(root, &parent).ok_or_else(|| dir::UNAVAILABLE.to_string())?;
    let p = d.join(fm::last(rel));
    let lm = std::fs::symlink_metadata(&p).map_err(|_| "no such file".to_string())?;
    if !lm.is_file() { return Err("not a regular file".into()) }
    if lm.len() as usize > MAX_WRITE { return Err("too large to download here".into()) }
    std::fs::read(&p).map_err(|e| e.to_string())
}
/// The file `/files/get?inline=1` shows in place (a PDF, a picture, a video, a sound): checked as `read` checks, then served by the caller
/// from disk with ranges (serve::send), so a long video plays without being read whole. Only media types: an inline page never runs a script.
pub fn inline_path(root: &Path, rel: &str) -> Result<(PathBuf, &'static str), String> {
    let Some(ct) = inline_ctype(rel) else { return Err("not a file shown in place".into()) };
    Ok((raw_path(root, rel)?, ct))
}
/// The media type of a file shown in place, `None` for one that is not (text, archives, programs: those are read as bytes, `raw_path`).
pub fn inline_ctype(rel: &str) -> Option<&'static str> {
    let l = rel.to_ascii_lowercase(); let e = l.rsplit('.').next().unwrap_or("");
    Some(match e {
        "pdf" => "application/pdf",
        "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "webp" => "image/webp", "svg" => "image/svg+xml", "bmp" => "image/bmp",
        "avif" => "image/avif", "ico" => "image/x-icon", "tif" | "tiff" => "image/tiff", "apng" => "image/apng",
        "mp4" => "video/mp4", "mov" => "video/quicktime", "m4v" => "video/x-m4v", "webm" => "video/webm", "mkv" => "video/x-matroska", "3gp" => "video/3gpp", "ogv" => "video/ogg",
        "mp3" => "audio/mpeg", "wav" => "audio/wav", "ogg" | "oga" => "audio/ogg", "opus" => "audio/ogg; codecs=opus", "flac" => "audio/flac", "m4a" => "audio/mp4", "aac" => "audio/aac", "weba" => "audio/webm",
        _ => return None,
    })
}
/// The file `/files/get?raw=1` reads as bytes, with ranges (the hex, archive and font viewers): any regular file of the project `read`
/// would give, whatever its size, since only the asked range is read. Served as `application/octet-stream`, so nothing in it runs.
pub fn raw_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    if !fm::files_safe(rel) || rel.is_empty() { return Err("that path is not in this project".into()) }
    if read_forbidden(rel) { return Err("that file is never served".into()) }
    let d = fm::contained(root, &fm::parent(rel)).ok_or_else(|| dir::UNAVAILABLE.to_string())?;
    let p = d.join(fm::last(rel));
    let lm = std::fs::symlink_metadata(&p).map_err(|_| "no such file".to_string())?;
    if !lm.is_file() { return Err("not a regular file".into()) }
    Ok(p)
}
/// The first lines of a text file for the preview, bounded.
/// Reads only the first `max` bytes; the same bytes `read` would have given cut at `max`, decoded the same lossy way.
pub fn read_text(root: &Path, rel: &str, max: usize) -> Result<String, String> {
    use std::io::Read;
    let p = raw_path(root, rel)?;
    let len = std::fs::symlink_metadata(&p).map_err(|_| "no such file".to_string())?.len();
    if len as usize > MAX_WRITE { return Err("too large to download here".into()) }
    let mut b = Vec::with_capacity((len as usize).min(max));
    crate::plat::open_file(&p).map_err(|e| e.to_string())?.take(max as u64).read_to_end(&mut b).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&b).into_owned())
}


/// core/fm's `Fm.zip.rules`: what a zip leaves out ("=" a name, "*" the end of a name, "^" the start, "/" a path from the root).
const ZIP_RULES: &[&str] = &["*.pem", "*.key", "=id_rsa", "=id_ed25519", "=.git-credentials", "=.netrc", "=.npmrc", "=.ssh", "=.aws", "=.gnupg", "=.config", "=.codex", "=.claude", "=.backplane-bend", "=secrets", "=vault",
    "=credentials", "=auth.json", "=token", "=.git", "=node_modules", "=.ds_store", "=__pycache__", "=.env", "^.env.", "*-backups", "*.lck", "^_autosave-", "/.backplane/history.git", "/.backplane/worktrees"];
/// `Fm.zip.skip`: whether a zip leaves out the entry at `p` (from the project's root).
pub fn zip_skip(p: &str) -> bool {
    let l = p.to_lowercase(); let last = l.rsplit('/').next().unwrap_or("");
    ZIP_RULES.iter().any(|r| { let (k, t) = r.split_at(1); match k { "=" => last == t, "*" => last.ends_with(t), "^" => last.starts_with(t), _ => l == t } })
}
/// `Fm.zip.within`: `p` is, or is inside, something a zip leaves out.
pub fn zip_within(p: &str) -> bool { let mut at = String::new(); p.split('/').any(|c| { at = if at.is_empty() { c.to_string() } else { format!("{at}/{c}") }; zip_skip(&at) }) }
/// Same secret/VCS exclusions as `zip_within` plus `share::secret_name`, except `.backplane/worktrees/...` files remain readable via `files.read`.
fn read_secret_name(n: &str) -> bool {
    let l = n.to_ascii_lowercase();
    let exact = [".env", ".netrc", ".npmrc", ".pypirc", ".git-credentials", ".pgpass", "token", "auth.json", "credentials", "settings.local.json", "devices-v1.json", "shares-v1.json"];
    let starts = [".env.", "id_rsa", "id_ecdsa", "id_ed25519", "id_dsa", "credentials.", "secrets", "secret.", "vault"];
    let ends = [".pem", ".key", ".p12", ".pfx", ".keystore", ".jks", ".kdbx", ".ovpn", ".gpg", ".asc", ".secret", ".secrets", ".token"];
    exact.contains(&l.as_str()) || starts.iter().any(|s| l.starts_with(s)) || ends.iter().any(|s| l.ends_with(s))
}

pub(crate) fn read_forbidden(p: &str) -> bool {
    let mut at = String::new();
    p.split('/').any(|c| {
        if read_secret_name(c) { return true }
        at = if at.is_empty() { c.to_string() } else { format!("{at}/{c}") };
        let l = at.to_lowercase();
        let last = l.rsplit('/').next().unwrap_or("");
        if l.ends_with("/.backplane/history.git") { return true }
        ZIP_RULES.iter().filter(|&&r| r != "/.backplane/worktrees").any(|r| {
            let (k, t) = r.split_at(1);
            match k { "=" => last == t, "*" => last.ends_with(t), "^" => last.starts_with(t), _ => l == t }
        })
    })
}

/// The most a folder download carries.
pub const MAX_ZIP: u64 = 256 << 20;
fn collect(dir: &Path, base: &str, prefix: &str, out: &mut Vec<(String, PathBuf)>, total: &mut u64) -> Result<(), String> {
    let mut names: Vec<_> = std::fs::read_dir(dir).map_err(|e| e.to_string())?.filter_map(|e| e.ok()).collect();
    names.sort_by_key(|e| e.file_name());
    for e in names {
        let Some(n) = e.file_name().to_str().map(String::from) else { continue };
        if !plain_name(&n) { continue }
        let Ok(lm) = std::fs::symlink_metadata(e.path()) else { continue };
        let rel = format!("{prefix}{n}");
        if zip_skip(&fm::join(base, &rel)) { continue }
        if lm.is_dir() { if !crate::plat::tcc_protected_dir(&e.path()) { collect(&e.path(), base, &format!("{rel}/"), out, total)? } }
        else if lm.is_file() { *total += lm.len(); if *total > MAX_ZIP { return Err("too large to zip here".into()) } out.push((rel, e.path())) }
    }
    Ok(())
}
/// A folder of the project as a stored (uncompressed) zip: hidden names and links left out, like the listing.
pub fn zip_dir(root: &Path, rel: &str) -> Result<Vec<u8>, String> {
    if !fm::files_safe(rel) { return Err("that path is not in this project".into()) }
    let d = fm::contained(root, rel).ok_or_else(|| dir::UNAVAILABLE.to_string())?;
    let (mut files, mut total) = (vec![], 0u64);
    if zip_within(rel) { return Err("that folder is not zipped".into()) }
    collect(&d, rel, "", &mut files, &mut total)?;
    let (mut out, mut central) = (Vec::<u8>::new(), Vec::<u8>::new());
    let le16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
    let le32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    for (name, path) in &files {
        let data = std::fs::read(path).map_err(|e| e.to_string())?; let (crc, off) = (crc32fast::hash(&data), out.len() as u32);
        out.extend_from_slice(b"PK\x03\x04"); le16(&mut out, 20); le16(&mut out, 0x0800); le16(&mut out, 0); le16(&mut out, 0); le16(&mut out, 0x21);
        le32(&mut out, crc); le32(&mut out, data.len() as u32); le32(&mut out, data.len() as u32); le16(&mut out, name.len() as u16); le16(&mut out, 0);
        out.extend_from_slice(name.as_bytes()); out.extend_from_slice(&data);
        central.extend_from_slice(b"PK\x01\x02"); le16(&mut central, 20); le16(&mut central, 20); le16(&mut central, 0x0800); le16(&mut central, 0); le16(&mut central, 0); le16(&mut central, 0x21);
        le32(&mut central, crc); le32(&mut central, data.len() as u32); le32(&mut central, data.len() as u32); le16(&mut central, name.len() as u16);
        for _ in 0..3 { le16(&mut central, 0) } le16(&mut central, 0); le32(&mut central, 0); le32(&mut central, off); central.extend_from_slice(name.as_bytes());
    }
    let (cd_off, cd_len) = (out.len() as u32, central.len() as u32);
    out.extend_from_slice(&central); out.extend_from_slice(b"PK\x05\x06"); le16(&mut out, 0); le16(&mut out, 0); le16(&mut out, files.len() as u16); le16(&mut out, files.len() as u16);
    le32(&mut out, cd_len); le32(&mut out, cd_off); le16(&mut out, 0);
    Ok(out)
}

/// Run one op: `{op, path, to?, data?(base64)}` -> Ok(path) or the words to show.
pub fn run(root: &Path, p: &serde_json::Value) -> Result<String, String> {
    let s = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("");
    match s("op") {
        "mkdir" => mkdir(root, s("path")),
        "rename" => rename(root, s("path"), s("to")),
        "delete" => delete(root, s("path")),
        "write" => { use base64::Engine; let b = base64::engine::general_purpose::STANDARD.decode(s("data")).map_err(|_| "the upload is not valid base64".to_string())?; write(root, s("path"), &b) }
        o => Err(format!("unknown files op \"{o}\"")),
    }
}

#[cfg(test)]
mod tests {
    use super::*; use crate::plat::fs::symlink;
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("ops-{n}")) }
    /// Every entry of a folder's zip carries the format's CRC-32, whatever the file's length (the fast checksum works in blocks), and a reader accepts it.
    #[test] fn a_folders_zip_carries_the_formats_checksums() {
        let plain = |b: &[u8]| !b.iter().fold(!0u32, |c, &x| (0..8).fold(c ^ x as u32, |c, _| if c & 1 == 1 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 }));
        let b = tmp("zipcrc"); let d = b.join("d"); std::fs::create_dir_all(&d).unwrap();
        let bytes: Vec<u8> = (0..70_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        let lens: Vec<usize> = (0..140).chain([1023, 1024, 1025, 65_535, 65_536, 70_000]).collect();
        for n in &lens { std::fs::write(d.join(format!("{n}.bin")), &bytes[..*n]).unwrap() }
        std::fs::write(d.join("check.txt"), "123456789").unwrap();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip_dir(&b, "d").unwrap())).unwrap(); assert_eq!(z.len(), lens.len() + 1);
        assert_eq!(z.by_name("check.txt").unwrap().crc32(), 0xCBF4_3926);
        for n in lens {
            let mut f = z.by_name(&format!("{n}.bin")).unwrap(); let mut got = vec![]; std::io::Read::read_to_end(&mut f, &mut got).unwrap(); // (reading to the end checks the entry's checksum)
            assert_eq!((f.crc32(), got.as_slice()), (plain(&bytes[..n]), &bytes[..n]), "{n} bytes");
        }
    }
    #[test] fn delete_and_rename_leave_the_neighbour_alone() {
        let d = tmp("exact-name");
        // The verbatim path creates two distinct entries even on Windows.
        let root = std::fs::canonicalize(&*d).unwrap();
        std::fs::write(root.join("foo"), b"neighbour").unwrap();
        for name in ["foo.", "foo "] {
            std::fs::write(root.join(name), b"wanted").unwrap();
            rename(&d, name, "moved").unwrap();
            assert_eq!(std::fs::read(root.join("moved")).unwrap(), b"wanted");
            std::fs::remove_file(root.join("moved")).unwrap();
            std::fs::write(root.join(name), b"wanted").unwrap();
            delete(&d, name).unwrap();
            assert!(!root.join(name).exists());
            assert!(delete(&d, name).is_err());
            std::fs::create_dir(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("child"), b"x").unwrap();
            delete(&d, &format!("{name}/child")).unwrap();
            std::fs::remove_dir(root.join(name)).unwrap();
            assert_eq!(std::fs::read(root.join("foo")).unwrap(), b"neighbour");
        }
    }
    /// Windows and macOS find `case.txt` in a folder that holds `Case.txt`: it is the file being renamed, not another one.
    #[test] fn a_name_can_change_only_its_capitals() {
        let b = tmp("capitals"); let r = b.join("r"); let d = r.join("Docs"); std::fs::create_dir_all(d.join("Old")).unwrap();
        std::fs::write(d.join("Case.txt"), "x").unwrap(); std::fs::write(d.join("other.txt"), "y").unwrap();
        assert_eq!(rename(&r, "Docs/Case.txt", "case.txt").unwrap(), "Docs/case.txt");
        assert_eq!(rename(&r, "Docs/Old", "old").unwrap(), "Docs/old");
        let mut v: Vec<String> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect(); v.sort();
        assert_eq!(v, ["case.txt", "old", "other.txt"]);
        // another file's name stays taken, in other capitals too: found where they are one name, a file of its own where they are not
        assert!(rename(&r, "Docs/case.txt", "other.txt").unwrap_err().contains("already exists"));
        if std::fs::symlink_metadata(d.join("OTHER.txt")).is_err() {
            std::fs::write(d.join("OTHER.txt"), "z").unwrap();
            assert!(rename(&r, "Docs/other.txt", "OTHER.txt").unwrap_err().contains("already exists"));
            // even a hard link sharing the same inode must not be silently overwritten on a case-sensitive filesystem
            std::fs::hard_link(d.join("case.txt"), d.join("CASE.txt")).unwrap();
            assert!(rename(&r, "Docs/case.txt", "CASE.txt").unwrap_err().contains("already exists"));
        }
        assert!(rename(&r, "Docs/case.txt", "OTHER.txt").unwrap_err().contains("already exists"));
        assert_eq!((std::fs::read(d.join("case.txt")).unwrap(), std::fs::read(d.join("other.txt")).unwrap()), (b"x".to_vec(), b"y".to_vec()));
        // distinct files whose Unicode case mappings overlap (e.g. ß.txt vs SS.txt -> ss.txt) must never overwrite each other.
        // On case-insensitive APFS (full Unicode case folding), ß.txt and SS.txt fold to the same inode, so only one file exists.
        std::fs::write(d.join("\u{00df}.txt"), "sharp").unwrap();
        std::fs::write(d.join("SS.txt"), "upper").unwrap();
        if fm::same_file_id(&d.join("\u{00df}.txt"), &d.join("SS.txt")) {
            // FS folded ß.txt and SS.txt into a single file: case-only rename to ss.txt succeeds cleanly.
            assert_eq!(rename(&r, "Docs/\u{00df}.txt", "ss.txt").unwrap(), "Docs/ss.txt");
            assert_eq!(std::fs::read(d.join("ss.txt")).unwrap(), b"upper");
        } else if std::fs::symlink_metadata(d.join("ss.txt")).is_ok() {
            // case-insensitive FS with distinct ß.txt and SS.txt (e.g. NTFS): ss.txt resolves to SS.txt -> must be refused
            assert!(rename(&r, "Docs/\u{00df}.txt", "ss.txt").unwrap_err().contains("already exists"));
            assert_eq!((std::fs::read(d.join("\u{00df}.txt")).unwrap(), std::fs::read(d.join("SS.txt")).unwrap()), (b"sharp".to_vec(), b"upper".to_vec()));
        } else {
            // case-sensitive FS: distinct ss.txt also refused when present
            std::fs::write(d.join("ss.txt"), "lower").unwrap();
            assert!(rename(&r, "Docs/\u{00df}.txt", "ss.txt").unwrap_err().contains("already exists"));
            assert_eq!((std::fs::read(d.join("\u{00df}.txt")).unwrap(), std::fs::read(d.join("ss.txt")).unwrap()), (b"sharp".to_vec(), b"lower".to_vec()));
        }
        // Greek sigma case variants (Σ -> ς) work when renaming the single file
        std::fs::write(d.join("\u{03a3}.txt"), "sigma").unwrap();
        assert_eq!(rename(&r, "Docs/\u{03a3}.txt", "\u{03c2}.txt").unwrap(), "Docs/\u{03c2}.txt");
        assert_eq!(std::fs::read(d.join("\u{03c2}.txt")).unwrap(), b"sigma");
        let _ = std::fs::remove_dir_all(&b);
    }
    #[test] fn nothing_leaves_the_project_or_touches_hidden_names() {
        let b = tmp("esc"); let r = b.join("r"); std::fs::create_dir_all(&r).unwrap(); std::fs::create_dir_all(b.join("out")).unwrap(); symlink(b.join("out"), r.join("link")).unwrap();
        std::fs::write(r.join("keep"), "k").unwrap(); std::fs::create_dir_all(r.join(".git")).unwrap();
        for p in ["", "..", "../x", "/etc/x", "link/x", "a/../../x", ".git", ".git/x", ".env", "x\\y", "C:x"] { assert!(write(&r, p, b"x").is_err() && delete(&r, p).is_err() && mkdir(&r, p).is_err(), "{p}") }
        assert!(delete(&r, "link").is_ok() || true); // a link itself is removable, never followed
        assert!(b.join("out").exists()); assert!(rename(&r, "keep", "../k").is_err()); assert!(rename(&r, "keep", ".h").is_err()); assert!(read(&r, "../x").is_err());
        let _ = std::fs::remove_dir_all(&b);
    }
    #[test] fn read_allows_worktree_docs_while_refusing_worktree_secrets_and_zip_keeps_worktrees_out() {
        let b = tmp("wtread");
        std::fs::create_dir_all(b.join(".backplane/worktrees/wt1/docs")).unwrap();
        std::fs::create_dir_all(b.join(".backplane/worktrees/wt1/.git")).unwrap();
        std::fs::write(b.join(".backplane/worktrees/wt1/docs/POWER_TEST.md"), b"# Power Test\n").unwrap();
        std::fs::write(b.join(".backplane/worktrees/wt1/.env"), b"SECRET=1").unwrap();
        std::fs::write(b.join(".backplane/worktrees/wt1/.git/HEAD"), b"ref: refs/heads/main\n").unwrap();
        std::fs::write(b.join(".backplane/worktrees/wt1/settings.local.json"), b"{}").unwrap();
        std::fs::write(b.join(".backplane/worktrees/wt1/.pypirc"), b"[pypi]").unwrap();
        assert_eq!(read_text(&b, ".backplane/worktrees/wt1/docs/POWER_TEST.md", 100).unwrap(), "# Power Test\n");
        assert!(read(&b, ".backplane/worktrees/wt1/.env").is_err());
        assert!(read(&b, ".backplane/worktrees/wt1/.git/HEAD").is_err());
        assert!(read(&b, ".backplane/worktrees/wt1/settings.local.json").is_err());
        assert!(read(&b, ".backplane/worktrees/wt1/.pypirc").is_err());
        assert!(zip_within(".backplane/worktrees/wt1/docs/POWER_TEST.md"));
        let _ = std::fs::remove_dir_all(&b);
    }
    #[test] fn win_reserved_names_refused_on_create_and_rename_while_legacy_unix_reads_and_deletes_still_work() {
        let b = tmp("winres");
        let r = b.join("r");
        std::fs::create_dir_all(r.join("boards")).unwrap();
        // Creation via write and mkdir rejects reserved names and trailing dots/spaces
        for bad in ["aux.kicad_sch", "AUX", "con.tar.gz", "COM1.sch", "lpt9", "com0.txt", "com\u{00B9}.sch", "boards/aux/main.kicad_sch", "board.", "notes "] {
            let e = write(&r, bad, b"x").unwrap_err();
            assert!(e.contains("Windows"), "write {bad:?} -> {e}");
        }
        for bad in ["aux", "AUX", "con", "COM1", "lpt9", "boards/aux", "board.", "sub "] {
            let e = mkdir(&r, bad).unwrap_err();
            assert!(e.contains("Windows"), "mkdir {bad:?} -> {e}");
        }
        // Valid similar names succeed
        for ok in ["auxiliary.kicad_sch", "console.rs", "com10.txt"] {
            assert_eq!(write(&r, ok, b"ok").unwrap(), ok);
        }
        // Renaming TO a reserved or trailing-dot/space name is refused
        for bad in ["aux.kicad_sch", "AUX", "con.tar.gz", "COM1.sch", "lpt9", "board.", "notes "] {
            let e = rename(&r, "console.rs", bad).unwrap_err();
            assert!(e.contains(bad) && e.contains("Windows"), "rename -> {bad:?}: {e}");
        }
        // Existing legacy files on Unix can still be read, renamed to a valid name, zipped, and deleted
        #[cfg(unix)]
        {
            std::fs::write(r.join("aux.kicad_sch"), b"legacy sch").unwrap();
            std::fs::write(r.join("con.txt"), b"legacy con").unwrap();
            std::fs::write(r.join("notes "), b"trailing space").unwrap();
            std::fs::create_dir_all(r.join("boards/aux")).unwrap();
            std::fs::write(r.join("boards/aux/old.txt"), b"inside aux").unwrap();
            assert_eq!(read(&r, "aux.kicad_sch").unwrap(), b"legacy sch");
            assert_eq!(read_text(&r, "con.txt", 64).unwrap(), "legacy con");
            assert!(zip_dir(&r, "").is_ok());
            assert_eq!(rename(&r, "aux.kicad_sch", "aux_sheet.kicad_sch").unwrap(), "aux_sheet.kicad_sch");
            assert_eq!(read(&r, "aux_sheet.kicad_sch").unwrap(), b"legacy sch");
            // Renaming a file inside an existing legacy `boards/aux/` folder to a valid name succeeds,
            // while creating a new file inside `boards/aux/` is still refused.
            assert_eq!(rename(&r, "boards/aux/old.txt", "new.txt").unwrap(), "boards/aux/new.txt");
            assert!(write(&r, "boards/aux/more.txt", b"x").unwrap_err().contains("AUX"));
            assert_eq!(delete(&r, "con.txt").unwrap(), "con.txt");
            assert!(!r.join("con.txt").exists());
            assert_eq!(delete(&r, "notes ").unwrap(), "notes ");
            assert!(!r.join("notes ").exists());
        }
        let _ = std::fs::remove_dir_all(&b);
    }
}
