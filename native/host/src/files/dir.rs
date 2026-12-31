//! files.dir: server's DirJob.sh in Rust. One folder of a thread's project: folders then files,
//! "d|f <tab> size <tab> name" lines, hidden names (glob `*`) left out, symlinked folders left out,
//! files by what they point at, 2000 of each, byte order (the shell's glob in the C locale).
use super::fm;
use std::path::Path;

/// DirJob.sent on refusal (since PR #960): one message for a folder that is missing, a link, or outside the project.
pub const UNAVAILABLE: &str = "that folder is unavailable or outside this project";

pub const MAX: usize = 2000;

/// A listed entry: its name as shown, and its name on the disk where that is another one (`said`).
pub struct Entry { pub name: String, real: Option<std::ffi::OsString> }
impl Entry { pub fn at(&self, dir: &Path) -> std::path::PathBuf { match &self.real { Some(r) => dir.join(r), None => dir.join(&self.name) } } }

/// What a folder's listing shows: its folders, and its files with their sizes, in the listing's order.
#[derive(Default)]
pub struct Shown { pub dirs: Vec<Entry>, pub files: Vec<(Entry, u64)>, /** an entry could not be looked at: it may show later although the folder's names stay the same */ pub unsure: bool }

impl Shown {
    pub fn text(&self) -> String {
        use std::fmt::Write;
        let mut t = String::new();
        for Entry { name, .. } in &self.dirs { let _ = writeln!(t, "d\t0\t{name}"); }
        for (Entry { name, .. }, size) in &self.files { let _ = writeln!(t, "f\t{size}\t{name}"); }
        t
    }
}

/// `symlink_metadata`, counted in tests.
pub fn stat(p: &Path) -> std::io::Result<std::fs::Metadata> {
    #[cfg(test)] tests::STATS.with(|n| n.set(n.get() + 1));
    std::fs::symlink_metadata(p)
}

/// A name as the listing shows it, and whether that is its name to the letter: a line break, a tab or a byte that is no text would break the
/// listing's lines and is written `\n`, `\t`, `\xff`. The backslash in it is why no path made from what is shown reaches another file:
/// `fm::files_safe` refuses it in every request.
pub fn said(name: &std::ffi::OsStr) -> (String, bool) {
    if let Some(n) = name.to_str().filter(|n| !n.contains(['\n', '\t', '\r'])) { return (n.to_string(), true) }
    let mut s = String::new();
    for part in name.as_encoded_bytes().utf8_chunks() {
        for c in part.valid().chars() { match c { '\n' => s.push_str("\\n"), '\t' => s.push_str("\\t"), '\r' => s.push_str("\\r"), c => s.push(c) } }
        for b in part.invalid() { s.push_str(&format!("\\x{b:02x}")) }
    }
    (s, false)
}
/// Why a listed name cannot be opened here ("" when it can).
pub fn unopenable(rel: &str) -> &'static str {
    if fm::files_safe(rel) { "" } else if rel.contains('\\') { "Cannot be opened here: a backslash, a line break or an unreadable character in its name" } else { "Cannot be opened here: a colon in its name" }
}

/// The listing text, or the shell's one-line error ("no such folder").
pub fn list(root: &Path, rel: &str) -> Result<String, &'static str> { read(&fm::contained(root, rel).ok_or(UNAVAILABLE)?).map(|s| s.text()) }

/// Reads a folder (`fm::contained`'s answer). Only what the listing can show is looked at: a link, and what is past the first MAX, is known from the entry's type.
pub fn read(dir: &Path) -> Result<Shown, &'static str> {
    #[cfg(test)] tests::READS.with(|n| n.set(n.get() + 1));
    let rd = std::fs::read_dir(dir).map_err(|_| UNAVAILABLE)?;
    let mut names: Vec<(Entry, Option<std::fs::FileType>)> = rd.filter_map(|e| {
        let e = e.ok()?;
        let real = e.file_name(); let (name, exact) = said(&real);
        // `*` skips dotfiles; KiCad writes `~<name>.lck` temporary lock files beside open documents
        if name.starts_with('.') || (name.starts_with('~') && name.ends_with(".lck")) { return None }
        Some((Entry { name, real: (!exact).then_some(real) }, e.file_type().ok()))
    }).collect();
    names.sort_by(|(a, _), (b, _)| a.name.encode_utf16().cmp(b.name.encode_utf16())); // JS string order (UTF-16 code units)
    let mut s = Shown::default();
    for (entry, kind) in names {
        let full = (s.dirs.len() >= MAX, s.files.len() >= MAX);
        if full == (true, true) { break }
        // symlinks and non-regular entries are never exposed (a link to a file is not listed either)
        if kind.is_some_and(|k| if k.is_dir() { full.0 } else { !k.is_file() || full.1 }) { continue }
        let Ok(m) = stat(&entry.at(dir)) else { s.unsure = true; continue };
        if m.is_dir() { if !full.0 { s.dirs.push(entry) } }
        else if m.is_file() && !full.1 { s.files.push((entry, m.len())) }
    }
    Ok(s)
}

#[cfg(test)]
pub mod tests {
    use super::*; use crate::plat::fs::symlink;
    thread_local! { pub static STATS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; pub static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("dir-{n}")) }
    #[cfg(unix)]
    #[test] fn a_name_that_cannot_be_opened_is_listed_and_reaches_no_other_file() {
        use std::os::unix::ffi::OsStrExt;
        let b = tmp("odd");
        for n in ["ok.txt", "x\ny", "back\\s", "a:12.txt"] { std::fs::write(b.join(n), "1").unwrap(); }
        std::fs::create_dir(b.join("t\tab")).unwrap();
        let mut want = vec!["d\t0\tt\\tab", "f\t1\ta:12.txt", "f\t1\tback\\s", "f\t1\tok.txt"];
        // (a Mac's disk takes no name that is no text)
        if std::fs::write(b.join(std::ffi::OsStr::from_bytes(b"u\xff")), "1").is_ok() { want.push("f\t1\tu\\xff"); }
        want.push("f\t1\tx\\ny");
        let text = list(&b, "").unwrap(); assert_eq!(text.lines().collect::<Vec<_>>(), want);
        for r in crate::present::viewer::rows_of(&text, "t1", "") {
            let (n, ok) = (r["label"].as_str().unwrap(), r["label"] == "ok.txt");
            assert_eq!(fm::files_safe(r["value"].as_str().unwrap()), ok, "{n}");
            assert_eq!((r["down"] != "", r["action"] != "", r["detail"].as_str().unwrap().starts_with("Cannot be opened here")), (ok, ok, !ok), "{n}");
        }
        // in a folder the colon stands elsewhere in the path, and the file opens
        assert_eq!(unopenable("d/a:12.txt"), "");
    }
    #[test] fn escapes_are_no_such_folder() {
        let b = tmp("e"); let r = b.join("r"); std::fs::create_dir_all(&r).unwrap(); symlink("/etc", r.join("etc")).unwrap();
        for p in ["..", "etc", "/etc", "x/../..", "missing", "a\0b"] { assert_eq!(list(&r, p), Err(UNAVAILABLE), "{p}") }
        assert_eq!(list(&b.join("none"), ""), Err(UNAVAILABLE)); let _ = std::fs::remove_dir_all(&b);
    }
}
