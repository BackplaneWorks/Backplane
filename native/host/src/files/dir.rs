//! files.dir: server's DirJob.sh in Rust. One folder of a thread's project: folders then files,
//! "d|f <tab> size <tab> name" lines, hidden names (glob `*`) left out, symlinked folders left out,
//! files by what they point at, 2000 of each, byte order (the shell's glob in the C locale).
use super::fm;
use std::path::Path;

/// DirJob.sent on refusal (since PR #960): one message for a folder that is missing, a link, or outside the project.
pub const UNAVAILABLE: &str = "that folder is unavailable or outside this project";

pub const MAX: usize = 2000;

/// What a folder's listing shows: its folders, and its files with their sizes, in the listing's order.
#[derive(Default)]
pub struct Shown { pub dirs: Vec<String>, pub files: Vec<(String, u64)>, /** an entry could not be looked at: it may show later although the folder's names stay the same */ pub unsure: bool }

impl Shown {
    pub fn text(&self) -> String {
        use std::fmt::Write;
        let mut t = String::new();
        for name in &self.dirs { let _ = writeln!(t, "d\t0\t{name}"); }
        for (name, size) in &self.files { let _ = writeln!(t, "f\t{size}\t{name}"); }
        t
    }
}

/// `symlink_metadata`, counted in tests.
pub fn stat(p: &Path) -> std::io::Result<std::fs::Metadata> {
    #[cfg(test)] tests::STATS.with(|n| n.set(n.get() + 1));
    std::fs::symlink_metadata(p)
}

/// The listing text, or the shell's one-line error ("no such folder").
pub fn list(root: &Path, rel: &str) -> Result<String, &'static str> { read(&fm::contained(root, rel).ok_or(UNAVAILABLE)?).map(|s| s.text()) }

/// Reads a folder (`fm::contained`'s answer). Only what the listing can show is looked at: a link, and what is past the first MAX, is known from the entry's type.
pub fn read(dir: &Path) -> Result<Shown, &'static str> {
    #[cfg(test)] tests::READS.with(|n| n.set(n.get() + 1));
    let rd = std::fs::read_dir(dir).map_err(|_| UNAVAILABLE)?;
    let mut names: Vec<(String, Option<std::fs::FileType>)> = rd.filter_map(|e| {
        let e = e.ok()?;
        let name = e.file_name().into_string().ok()?;
        // `*` skips dotfiles; KiCad writes `~<name>.lck` temporary lock files beside open documents;
        // a name holding a newline, tab, CR or backslash would break the listing format: left out
        if name.starts_with('.') || (name.starts_with('~') && name.ends_with(".lck")) || name.contains(['\n', '\t', '\r', '\\']) { return None }
        Some((name, e.file_type().ok()))
    }).collect();
    names.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16())); // JS string order (UTF-16 code units)
    let mut s = Shown::default();
    for (name, kind) in names {
        let full = (s.dirs.len() >= MAX, s.files.len() >= MAX);
        if full == (true, true) { break }
        // symlinks and non-regular entries are never exposed (a link to a file is not listed either)
        if kind.is_some_and(|k| if k.is_dir() { full.0 } else { !k.is_file() || full.1 }) { continue }
        let Ok(m) = stat(&dir.join(&name)) else { s.unsure = true; continue };
        if m.is_dir() { if !full.0 { s.dirs.push(name) } }
        else if m.is_file() && !full.1 { s.files.push((name, m.len())) }
    }
    Ok(s)
}

#[cfg(test)]
pub mod tests {
    use super::*; use crate::plat::fs::symlink;
    thread_local! { pub static STATS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; pub static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
    fn tmp(n: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("dir-{n}")) }
    #[test] fn escapes_are_no_such_folder() {
        let b = tmp("e"); let r = b.join("r"); std::fs::create_dir_all(&r).unwrap(); symlink("/etc", r.join("etc")).unwrap();
        for p in ["..", "etc", "/etc", "x/../..", "missing", "a\0b"] { assert_eq!(list(&r, p), Err(UNAVAILABLE), "{p}") }
        assert_eq!(list(&b.join("none"), ""), Err(UNAVAILABLE)); let _ = std::fs::remove_dir_all(&b);
    }
}
