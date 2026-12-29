//! A project's multi-board systems: KiCad's multi-board schematics (`.kicad_mbsch`) and 3D assemblies (`.kicad_mbasm`),
//! and the boards they name. Read for lists only: the editor owns the files, and nothing here writes one.
use super::sexpr::{self, Sx};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

pub const MOST: usize = 24;

/// Why a file's content is not known. The client words it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Unread { /// could not be opened
    Closed, /// ends before it is finished
    Cut, /// is something else than its name says
    Other }
impl Unread { pub fn code(self) -> &'static str { match self { Unread::Closed => "closed", Unread::Cut => "cut", Unread::Other => "other" } } }

/// A board of a system. `path` is as the file names it, `full` where that is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Member { pub id: String, pub title: String, pub path: String, pub full: String, pub pro: String,
    /// how many times the assembly holds it (0: only in the schematic)
    pub placed: usize, pub missing: bool,
    /// not in the project's folder, links followed
    pub outside: bool }

/// A schematic with its assembly, or one of the two alone. Paths from the project's root; `asm` may lie outside it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct System { pub title: String, pub sch: String, pub asm: String,
    /// The schematic names an assembly that is not there.
    pub asm_missing: bool,
    pub boards: Vec<Member>, pub unread: Vec<(String, Unread)>,
    /// The schematic (or assembly) references a path outside the project's folder or a forbidden UNC/device path,
    /// so `wire` omits `sch_file` / `asm_file` and the embedded editor will not open it.
    pub(crate) sch_unsafe: bool,
    pub(crate) asm_unsafe: bool }

#[cfg(test)]
thread_local! {
    static PROBED: std::cell::RefCell<Option<Vec<PathBuf>>> = const { std::cell::RefCell::new(None) };
}
#[cfg(test)]
fn note_probe(p: &Path) {
    PROBED.with(|cell| { if let Some(log) = cell.borrow_mut().as_mut() { log.push(p.to_path_buf()); } });
}
#[cfg(not(test))]
#[inline]
fn note_probe(_: &Path) {}

fn fs_canonicalize(p: &Path) -> std::io::Result<PathBuf> { note_probe(p); crate::plat::fs::canonicalize(p) }
fn fs_symlink_metadata(p: &Path) -> std::io::Result<std::fs::Metadata> { note_probe(p); std::fs::symlink_metadata(p) }
fn fs_read_link(p: &Path) -> std::io::Result<PathBuf> { note_probe(p); std::fs::read_link(p) }
fn fs_read(p: &Path) -> std::io::Result<Vec<u8>> { note_probe(p); std::fs::read(p) }

fn is_sep(b: u8) -> bool { b == b'/' || b == b'\\' }
/// Leading double separator (`\\...`, `//...`, `\/...`, `/\...`): UNC or Win32 device/verbatim prefix.
fn has_double_sep(p: &str) -> bool { let b = p.as_bytes(); b.len() >= 2 && is_sep(b[0]) && is_sep(b[1]) }
/// Windows drive-letter absolute path (`C:\...`, `C:/...`).
fn is_win_drive_abs(p: &str) -> bool { let b = p.as_bytes(); b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && is_sep(b[2]) }
/// Whether `p` is absolute on Unix or Windows (`/x`, `\x`, `C:/x`, `C:\x`).
fn is_abs_any(p: &str) -> bool { p.as_bytes().first().is_some_and(|&c| is_sep(c)) || is_win_drive_abs(p) }
/// Win32 device/verbatim (`\\?\`, `\\.\`, `//?/`, `//./`), NT object namespace (`\??\`, `/??/`),
/// Windows drive-relative (`C:foo`, `C:`), or NUL-bearing path.
fn is_device_or_drive_rel(p: &str) -> bool {
    let p = p.trim();
    if p.contains('\0') { return true }
    let b = p.as_bytes();
    if b.len() >= 3 && is_sep(b[0]) && is_sep(b[1]) && (b[2] == b'?' || b[2] == b'.') && b.get(3).is_none_or(|&c| is_sep(c)) { return true }
    if b.len() >= 3 && is_sep(b[0]) && b[1] == b'?' && b[2] == b'?' && b.get(3).is_none_or(|&c| is_sep(c)) { return true }
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && !b.get(2).is_some_and(|&c| is_sep(c)) { return true }
    false
}
/// Whether `p` names a Windows UNC, device/verbatim, NT-namespace, drive-relative, or NUL-bearing path.
/// Rejected lexically before any filesystem call on every platform.
fn is_forbidden_path(p: &str) -> bool {
    let p = p.trim();
    has_double_sep(p) || is_device_or_drive_rel(p)
}

/// Normalize `.` and `..` lexically without touching the filesystem.
fn norm(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => { out.pop(); }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                None | Some(Component::ParentDir) => out.push(c),
                Some(Component::CurDir) => {}
            },
            c => out.push(c),
        }
    }
    out
}

/// `rel` as a file in `base` names it: both kinds of slashes, absolute paths as they are, `..` taken out lexically.
/// Returns `None` for empty strings, UNC paths, Windows device/verbatim/NT-namespace paths, drive-relative paths, or NUL bytes.
fn at(base: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim();
    if rel.is_empty() || is_forbidden_path(rel) { return None }
    let rel_norm = if cfg!(windows) { rel.to_owned() } else { rel.replace('\\', "/") };
    let p = if is_abs_any(&rel_norm) { PathBuf::from(&rel_norm) } else { base.join(&rel_norm) };
    Some(norm(&p))
}

/// Strip `root` from `p` component-by-component.
/// On Windows, `Prefix` and `Normal` components compare ASCII case-insensitively (slash-normalized for prefixes);
/// per-directory case sensitivity is still confined beneath `root` because `..` and separators are never folded across components,
/// and `inspect_inside` validates the canonical final path against the canonical root.
/// Returns `Some(rel)` only when `p` is lexically at or beneath `root` (with only `Normal` components below `root`).
fn strip_inside_for(root: &Path, p: &Path, windows: bool) -> Option<PathBuf> {
    let r = norm(root);
    let p = norm(p);
    if !windows && is_win_drive_abs(&p.to_string_lossy()) { return None }
    let mut rc = r.components();
    let mut pc = p.components();
    for want in rc.by_ref() {
        let got = pc.next()?;
        let eq = match (got, want) {
            (Component::RootDir, Component::RootDir) => true,
            (Component::Prefix(_), Component::Prefix(_)) if windows => {
                got.as_os_str().to_string_lossy().replace('\\', "/").eq_ignore_ascii_case(&want.as_os_str().to_string_lossy().replace('\\', "/"))
            }
            (Component::Normal(_), Component::Normal(_)) if windows => {
                got.as_os_str().to_string_lossy().eq_ignore_ascii_case(&want.as_os_str().to_string_lossy())
            }
            _ => got == want,
        };
        if !eq { return None }
    }
    let mut rel = PathBuf::new();
    for c in pc {
        match c {
            Component::Normal(s) => rel.push(s),
            _ => return None,
        }
    }
    Some(rel)
}

fn strip_inside(root: &Path, p: &Path) -> Option<PathBuf> { strip_inside_for(root, p, cfg!(windows)) }
fn lex_inside(root: &Path, p: &Path) -> bool { strip_inside(root, p).is_some() }

fn slashes(p: &Path) -> String { let s = p.to_string_lossy(); if cfg!(windows) { s.replace('\\', "/") } else { s.into_owned() } }
/// `p` from `root`, or whole when it is elsewhere.
fn shown(root: &Path, p: &Path) -> String { strip_inside(root, p).map(|rel| slashes(&rel)).unwrap_or_else(|| slashes(p)) }

#[derive(Debug, PartialEq, Eq)]
enum Inside {
    /// Lexically outside `root`, or a symlink/reparse point leaving `root` (or naming a forbidden UNC/device target).
    Outside,
    /// Inside `root`, not present as a regular file (missing, directory, unreadable, or symlink loop past 16 hops).
    Missing,
    /// Regular file confirmed inside `root` (with canonical path beneath canonical `root`).
    File(PathBuf),
}

fn is_reparse_link(meta: &std::fs::Metadata) -> bool {
    let ft = meta.file_type();
    if ft.is_symlink() { return true }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if ft.is_symlink_dir() || ft.is_symlink_file() { return true }
    }
    false
}

/// Convert a symlink/junction target from `read_link` into a safe local path, rejecting UNC/device/NT-namespace/drive-relative targets.
/// On Windows, strips a `\\?\` verbatim prefix only for local drive paths (`\\?\C:\...`); `\\?\UNC\...` and device targets are rejected.
fn safe_link_target_for(s: &str, windows: bool) -> Option<PathBuf> {
    if s.is_empty() || s.contains('\0') { return None }
    if windows {
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return is_win_drive_abs(rest).then(|| PathBuf::from(rest));
        }
    }
    if is_forbidden_path(s) { return None }
    Some(PathBuf::from(s))
}

fn safe_link_target(link: &Path) -> Option<PathBuf> {
    safe_link_target_for(&link.to_string_lossy(), cfg!(windows))
}

/// Check whether `target` stays inside the trusted project `root` and names an existing regular file,
/// walking components with `symlink_metadata`/`read_link` so symlinks or junctions pointing outside `root`
/// (or to UNC/device paths) are never followed. Caps symlink traversal at 16 hops (loops report `Missing`).
/// `root` is the hub-resolved trusted project folder; all paths read from `.kicad_mbsch`/`.kicad_mbasm` are untrusted.
fn inspect_inside_with(root: &Path, real_root: Option<&Path>, target: &Path) -> Inside {
    let Some(rel) = strip_inside(root, target) else { return Inside::Outside };
    let owned_root;
    let real_root = match real_root {
        Some(r) => r,
        None => {
            let Ok(r) = fs_canonicalize(root) else { return Inside::Missing };
            owned_root = norm(&r);
            &owned_root
        }
    };
    let mut pending: VecDeque<OsString> = rel.components().filter_map(|c| match c {
        Component::Normal(s) => Some(s.to_os_string()),
        _ => None,
    }).collect();
    let mut cur = real_root.to_path_buf();
    let mut hops = 0usize;
    let mut last_is_file = false;
    while let Some(part) = pending.pop_front() {
        cur.push(&part);
        let meta = match fs_symlink_metadata(&cur) {
            Ok(m) => m,
            Err(_) => return Inside::Missing,
        };
        if is_reparse_link(&meta) {
            hops += 1;
            if hops > 16 { return Inside::Missing }
            let Ok(raw_link) = fs_read_link(&cur) else { return Inside::Outside };
            let Some(link) = safe_link_target(&raw_link) else { return Inside::Outside };
            let link_str = link.to_string_lossy();
            let resolved = if is_abs_any(&link_str) {
                norm(&link)
            } else {
                norm(&cur.parent().unwrap_or(real_root).join(&link))
            };
            // Accept targets anchored under either the canonical root or the caller's unresolved root
            // (e.g. macOS `/var/...` symlinked to `/private/var/...`).
            let Some(new_rel) = strip_inside(real_root, &resolved).or_else(|| strip_inside(root, &resolved)) else { return Inside::Outside };
            let mut next_parts: Vec<OsString> = new_rel.components().filter_map(|c| match c {
                Component::Normal(s) => Some(s.to_os_string()),
                _ => None,
            }).collect();
            while let Some(p) = next_parts.pop() { pending.push_front(p); }
            cur = real_root.to_path_buf();
            last_is_file = false;
            continue;
        }
        last_is_file = meta.is_file();
    }
    if !last_is_file { return Inside::Missing }
    match fs_canonicalize(&cur) {
        Ok(canon) if lex_inside(real_root, &canon) => Inside::File(norm(&canon)),
        Ok(_) => Inside::Outside,
        Err(_) => Inside::Missing,
    }
}

fn inspect_inside(root: &Path, target: &Path) -> Inside { inspect_inside_with(root, None, target) }

/// Whether a non-empty untrusted path reference `rel` from `base` escapes `root` or is forbidden (UNC/device/NT/drive-relative/NUL).
fn ref_outside(root: &Path, real_root: Option<&Path>, base: &Path, rel: &str) -> bool {
    if rel.trim().is_empty() { return false }
    let Some(p) = at(base, rel) else { return true };
    matches!(inspect_inside_with(root, real_root, &p), Inside::Outside)
}

/// The file's tree, when it is a finished one of `kind`.
fn read<T>(p: &Path, kind: &str, take: impl FnOnce(&Sx) -> T) -> Result<T, Unread> {
    let b = fs_read(p).map_err(|_| Unread::Closed)?;
    if sexpr::forms(&b).is_none() { return Err(Unread::Cut) }
    let x = sexpr::parse(&b);
    if x.name() == kind { Ok(take(&x)) } else { Err(Unread::Other) }
}

struct Sheet { title: String, asm: String, modules: Vec<[String; 5]> }
struct Assembly { title: String, sch: String, boards: Vec<[String; 3]> }
fn sheet(p: &Path) -> Result<Sheet, Unread> {
    read(p, "kicad_mbsch", |x| Sheet { title: x.attr("title").into(), asm: x.attr("assembly").into(),
        modules: x.all("module").map(|m| [m.arg(0), m.attr("title"), m.attr("pcb"), m.attr("project"), m.attr("schematic")].map(str::to_owned)).collect() })
}
fn assembly(p: &Path) -> Result<Assembly, Unread> {
    read(p, "kicad_mbasm", |x| Assembly { title: x.attr("name").into(), sch: x.attr("schematic").into(),
        boards: x.all("board_instance").map(|b| [b.arg(0), b.attr("module"), b.attr("pcb")].map(str::to_owned)).collect() })
}

fn member_with(root: &Path, real_root: Option<&Path>, base: &Path, id: &str, title: &str, pcb: &str, pro: &str) -> (Member, bool) {
    // A module may name its project alone: the board beside it has the same name.
    let named = if pcb.trim().is_empty() { pro.strip_suffix(".kicad_pro").map(|s| format!("{s}.kicad_pcb")).unwrap_or_default() } else { pcb.to_owned() };
    let mut m = Member { id: id.into(), title: if title.is_empty() { id } else { title }.into(), path: named.clone(), missing: true, ..Default::default() };
    let pro_trimmed = pro.trim();
    if named.trim().is_empty() {
        return (m, ref_outside(root, real_root, base, pro_trimmed));
    }
    let Some(full) = at(base, &named) else {
        m.missing = false;
        m.outside = true;
        return (m, true);
    };
    match inspect_inside_with(root, real_root, &full) {
        Inside::Outside => {
            m.missing = false;
            m.outside = true;
            m.full = slashes(&full);
            return (m, true);
        }
        Inside::Missing => {
            m.missing = true;
            m.outside = false;
            m.full = slashes(&full);
        }
        Inside::File(_) => {
            m.missing = false;
            m.outside = false;
            m.full = slashes(&full);
        }
    }
    let mut pro_outside = false;
    if pro_trimmed.is_empty() {
        let own = full.with_extension("kicad_pro");
        if matches!(inspect_inside_with(root, real_root, &own), Inside::File(_)) { m.pro = slashes(&own) }
    } else {
        match at(base, pro_trimmed) {
            None => pro_outside = true,
            Some(own) => match inspect_inside_with(root, real_root, &own) {
                Inside::Outside => pro_outside = true,
                Inside::Missing => {}
                Inside::File(_) => m.pro = slashes(&own),
            },
        }
    }
    (m, pro_outside)
}

fn stem(p: &str) -> String { Path::new(p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() }

/// The systems made of `files` (from `found`): each schematic with the assembly it names, then assemblies no schematic names.
pub fn systems(root: &Path, files: &[String]) -> Vec<System> {
    let mut out: Vec<System> = vec![];
    let mut taken: Vec<PathBuf> = vec![];
    let real_root = if files.iter().any(|f| at(root, f).is_some_and(|p| lex_inside(root, &p))) {
        fs_canonicalize(root).ok().map(|r| norm(&r))
    } else {
        None
    };
    let rr = real_root.as_deref();
    for f in files.iter().filter(|f| f.ends_with(".kicad_mbsch")) {
        let Some(p) = at(root, f).filter(|p| lex_inside(root, p)) else { continue };
        let base = p.parent().unwrap_or(root).to_path_buf();
        let mut s = System { title: stem(f), sch: f.clone(), ..Default::default() };
        let real_p = match inspect_inside_with(root, rr, &p) {
            Inside::File(real) => real,
            Inside::Missing | Inside::Outside => {
                s.unread.push((f.clone(), Unread::Closed));
                out.push(s);
                continue;
            }
        };
        match sheet(&real_p) {
            Err(why) => s.unread.push((f.clone(), why)),
            Ok(x) => {
                if !x.title.is_empty() { s.title = x.title }
                for [id, title, pcb, pro, sch] in &x.modules {
                    let (m, pro_out) = member_with(root, rr, &base, id, title, pcb, pro);
                    if m.outside || pro_out || ref_outside(root, rr, &base, sch) { s.sch_unsafe = true; }
                    s.boards.push(m);
                }
                if !x.asm.trim().is_empty() {
                    match at(&base, &x.asm) {
                        None => {
                            s.asm = x.asm.trim().to_owned();
                            s.asm_missing = false;
                            s.sch_unsafe = true;
                            s.asm_unsafe = true;
                        }
                        Some(a) => {
                            s.asm = shown(root, &a);
                            match inspect_inside_with(root, rr, &a) {
                                Inside::Outside => {
                                    s.asm_missing = false;
                                    s.sch_unsafe = true;
                                    s.asm_unsafe = true;
                                }
                                Inside::Missing => s.asm_missing = true,
                                Inside::File(real_a) => {
                                    s.asm_missing = false;
                                    join(root, rr, &a, &real_a, &mut s);
                                    taken.push(real_a);
                                }
                            }
                        }
                    }
                }
            }
        }
        out.push(s);
    }
    for f in files.iter().filter(|f| f.ends_with(".kicad_mbasm")) {
        let Some(p) = at(root, f).filter(|p| lex_inside(root, p)) else { continue };
        let real_p = match inspect_inside_with(root, rr, &p) {
            Inside::File(real) => real,
            Inside::Missing | Inside::Outside => {
                let mut s = System { title: stem(f), asm: f.clone(), ..Default::default() };
                s.unread.push((f.clone(), Unread::Closed));
                out.push(s);
                continue;
            }
        };
        if taken.contains(&real_p) { continue }
        let parsed = assembly(&real_p);
        let base = p.parent().unwrap_or(root);
        // An assembly can name its schematic when that one does not name it back.
        let named = parsed.as_ref().ok()
            .filter(|a| !a.sch.trim().is_empty())
            .and_then(|a| at(base, &a.sch))
            .filter(|sch| lex_inside(root, sch))
            .map(|sch| shown(root, &sch));
        if let Some(s) = named.as_ref().and_then(|n| out.iter_mut().find(|s| s.sch == *n && s.asm.is_empty())) {
            s.asm = f.clone();
            join_parsed(root, rr, &p, parsed, s);
            continue;
        }
        let linked_sch_unsafe = named.as_ref().is_some_and(|n| out.iter().any(|o| o.sch == *n && o.sch_unsafe));
        let mut s = System { title: stem(f), asm: f.clone(), asm_unsafe: linked_sch_unsafe, ..Default::default() };
        join_parsed(root, rr, &p, parsed, &mut s);
        out.push(s);
    }
    out.truncate(MOST); out
}

/// What the assembly at `p` (verified canonical path `real_p`) adds to `s`: how often each board is placed, and boards that the schematic does not have.
fn join(root: &Path, real_root: Option<&Path>, p: &Path, real_p: &Path, s: &mut System) {
    join_parsed(root, real_root, p, assembly(real_p), s);
}

fn join_parsed(root: &Path, real_root: Option<&Path>, p: &Path, parsed: Result<Assembly, Unread>, s: &mut System) {
    let a = match parsed { Ok(a) => a, Err(why) => { s.unread.push((shown(root, p), why)); return } };
    if s.sch.is_empty() && !a.title.is_empty() { s.title = a.title }
    let base = p.parent().unwrap_or(root);
    if ref_outside(root, real_root, base, &a.sch) { s.asm_unsafe = true; }
    for [id, module, pcb] in &a.boards {
        let (m, _) = member_with(root, real_root, base, if module.is_empty() { id } else { module }, "", pcb, "");
        if m.outside { s.asm_unsafe = true; }
        match s.boards.iter_mut().find(|b| if m.full.is_empty() || b.full.is_empty() { b.id == m.id } else { b.full == m.full }) {
            Some(b) => b.placed += 1,
            None => s.boards.push(Member { placed: 1, ..m }),
        }
    }
}

/// What the clients get of them: the files' names from the root, and for each board whether it can be opened.
pub fn wire(root: &Path, all: &[System]) -> serde_json::Value {
    use serde_json::json;
    let needs_fs = all.iter().any(|s| (!s.sch_unsafe && at(root, &s.sch).is_some_and(|p| lex_inside(root, &p)))
        || (!s.asm_unsafe && !s.sch_unsafe && at(root, &s.asm).is_some_and(|p| lex_inside(root, &p))));
    let real_root = if needs_fs { fs_canonicalize(root).ok().map(|r| norm(&r)) } else { None };
    let rr = real_root.as_deref();
    // where the editor opens a system's own file from: "" for none, for one that is gone, for one outside the project's folder,
    // or for one whose references leave the project's folder (so the embedded editor never follows them)
    let file = |f: &str, blocked: bool| {
        if blocked { return String::new() }
        let Some(p) = at(root, f) else { return String::new() };
        if matches!(inspect_inside_with(root, rr, &p), Inside::File(_)) { slashes(&p) } else { String::new() }
    };
    json!(all.iter().map(|s| json!({"title": s.title, "sch": s.sch, "asm": s.asm,
        "sch_file": file(&s.sch, s.sch_unsafe), "asm_file": file(&s.asm, s.asm_unsafe || s.sch_unsafe), "asm_missing": s.asm_missing,
        "unread": s.unread.iter().map(|(f, why)| json!({"file": f, "why": why.code()})).collect::<Vec<_>>(),
        "boards": s.boards.iter().map(|b| json!({"id": b.id, "title": b.title, "path": b.path, "full": b.full, "rel": if b.missing || b.outside { String::new() } else { shown(root, Path::new(&b.full)) }, "pro": b.pro, "placed": b.placed, "missing": b.missing, "outside": b.outside})).collect::<Vec<_>>()
    })).collect::<Vec<_>>())
}

/// What a board (or its schematic, the file beside it) that a system names may do: open, by its path from `root`, or not, and why.
pub fn openable(root: &Path, all: &[System], full: &str) -> Result<String, &'static str> {
    let board = full.strip_suffix(".kicad_sch").map(|s| format!("{s}.kicad_pcb")).unwrap_or_else(|| full.to_owned());
    let named = all.iter().flat_map(|s| &s.boards).find(|b| !b.full.is_empty() && b.full == board).ok_or("That board is not in this project's system any more.")?;
    if named.outside { return Err("That board is outside this project's folder. Open its own project to see it.") }
    let full_trimmed = full.trim();
    if is_device_or_drive_rel(full_trimmed) || (has_double_sep(full_trimmed) && !has_double_sep(&root.to_string_lossy())) {
        return Err("That board is outside this project's folder. Open its own project to see it.");
    }
    let p = PathBuf::from(full_trimmed);
    match inspect_inside(root, &p) {
        Inside::Outside => Err("That board is outside this project's folder. Open its own project to see it."),
        Inside::Missing => Err("That board's file is missing."),
        Inside::File(_) => Ok(shown(root, &p)),
    }
}

/// Every system file under `root`, as the boards are found (kicad/boards.rs `find`): paths from it, in byte order.
pub fn found(root: &Path) -> Vec<String> {
    super::boards::files(root, &system_file)
}
pub fn system_file(name: &str) -> bool { name.ends_with(".kicad_mbsch") || name.ends_with(".kicad_mbasm") }

#[cfg(test)]
mod tests {
    use super::*;
    struct Dir(PathBuf, #[allow(dead_code)] /* removed when it is dropped */ crate::plat::tmp::TempDir);
    impl Dir {
        fn new(name: &str) -> Dir { let d = crate::plat::tmp::dir(&format!("system-{name}")); Dir(crate::plat::fs::canonicalize(&d).unwrap(), d) }
        fn put(&self, rel: &str, text: &str) { let p = self.0.join(rel); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, text).unwrap() }
        fn systems(&self) -> Vec<System> { let root = self.0.join("p"); systems(&root, &found(&root)) }
    }
    fn trace_probes<R>(f: impl FnOnce() -> R) -> (R, Vec<PathBuf>) {
        PROBED.with(|c| *c.borrow_mut() = Some(Vec::new()));
        let r = f();
        let log = PROBED.with(|c| c.borrow_mut().take()).unwrap_or_default();
        (r, log)
    }
    const SHEET: &str = r#"(kicad_mbsch (version 20261208) (title "Flight \"A\"") (assembly "sys.kicad_mbasm")
        (module "main" (title "Main") (project "main/main.kicad_pro") (pcb "main/main.kicad_pcb") (at 1 2))
        (module "far" (project "../far/far.kicad_pro") (pcb "..\\far\\far.kicad_pcb"))
        (module "gone" (pcb "gone/gone.kicad_pcb")) (module "blank"))"#;
    const ASM: &str = r#"(kicad_mbasm (version 20261208) (name "stack") (schematic "sys.kicad_mbsch")
        (board_instance "main" (module "main") (pcb "main/main.kicad_pcb")) (board_instance "main_2" (module "main") (pcb "main/main.kicad_pcb"))
        (board_instance "extra" (pcb "ex/ex.kicad_pcb")))"#;

    #[test] fn a_system_lists_its_boards_and_says_which_are_missing_or_elsewhere() {
        let d = Dir::new("lists");
        for (f, t) in [("p/sys.kicad_mbsch", SHEET), ("p/sys.kicad_mbasm", ASM), ("p/main/main.kicad_pcb", ""), ("p/main/main.kicad_pro", ""), ("p/ex/ex.kicad_pcb", ""), ("far/far.kicad_pcb", ""), ("far/far.kicad_pro", "")] { d.put(f, t) }
        let all = d.systems();
        assert_eq!(all.len(), 1);
        let s = &all[0];
        assert_eq!((s.title.as_str(), s.sch.as_str(), s.asm.as_str(), s.asm_missing), ("Flight \"A\"", "sys.kicad_mbsch", "sys.kicad_mbasm", false));
        let of = |id: &str| s.boards.iter().find(|b| b.id == id).unwrap();
        assert_eq!((of("main").title.as_str(), of("main").placed, of("main").missing, of("main").outside), ("Main", 2, false, false));
        assert!(of("main").pro.ends_with("/p/main/main.kicad_pro"));
        assert_eq!((of("far").missing, of("far").outside, of("far").placed), (false, true, 0));
        assert!(of("far").pro.is_empty(), "outside project file must not be probed");
        assert!(of("gone").missing && of("gone").path == "gone/gone.kicad_pcb" && of("gone").full.ends_with("/p/gone/gone.kicad_pcb"));
        assert!(of("blank").missing && of("blank").full.is_empty());
        assert_eq!((of("extra").placed, of("extra").missing), (1, false));
    }
    #[test] fn one_of_the_two_files_is_enough_and_an_assembly_not_there_is_told() {
        let d = Dir::new("alone");
        d.put("p/a/only.kicad_mbasm", ASM); d.put("p/b/sheet.kicad_mbsch", SHEET);
        let all = d.systems();
        assert_eq!(all.iter().map(|s| (s.sch.as_str(), s.asm.as_str(), s.asm_missing)).collect::<Vec<_>>(), [("b/sheet.kicad_mbsch", "b/sys.kicad_mbasm", true), ("", "a/only.kicad_mbasm", false)]);
        assert_eq!(all[1].title, "stack");
    }
    #[test] fn a_file_that_cannot_be_read_says_why() {
        let d = Dir::new("broken");
        d.put("p/cut.kicad_mbsch", &SHEET[..120]); d.put("p/other.kicad_mbasm", "(kicad_pcb)"); d.put("p/empty.kicad_mbsch", "");
        std::fs::create_dir_all(d.0.join("p/folder.kicad_mbsch")).unwrap();
        let why: Vec<_> = d.systems().iter().flat_map(|s| s.unread.clone()).collect();
        assert_eq!(why, [("cut.kicad_mbsch".to_string(), Unread::Cut), ("empty.kicad_mbsch".into(), Unread::Other), ("other.kicad_mbasm".into(), Unread::Other)]);
    }
    #[test] fn rejects_unc_device_and_outside_paths_lexically() {
        let root = Path::new("/tmp/project");
        let base = Path::new("/tmp/project/sub");
        for bad in [
            r"\\attacker.example\s\a.kicad_mbasm",
            "//attacker.example/s/a.kicad_mbasm",
            r"\/attacker.example/s/b.kicad_pcb",
            r"/\attacker.example\s\b.kicad_pcb",
            "///attacker.example/s/b.kicad_pcb",
            "  //attacker.example/s/b.kicad_pcb  ",
            r"\\?\C:\project\a.kicad_pcb",
            r"\\?\UNC\attacker.example\s\a.kicad_pcb",
            r"\\.\pipe\backplane",
            "//?/C:/project/a.kicad_pcb",
            "//./PhysicalDrive0",
            r"\??\C:\project\a.kicad_pcb",
            "/??/C:/project/a.kicad_pcb",
            r"C:rel\a.kicad_pcb",
            "D:a.kicad_pcb",
            "C:",
            "main/a.kicad_pcb\0.txt",
            "",
            "   ",
        ] {
            assert!(at(base, bad).is_none(), "expected lexical rejection for {bad:?}");
        }
        // Outside-project absolute paths and `..` traversal resolve lexically outside `root`.
        assert!(!lex_inside(root, &at(root, "../far/far.kicad_pcb").unwrap()));
        for outside_rel in [
            "/etc/passwd",
            r"C:\Windows\win.ini",
            "C:/Windows/win.ini",
            "../../far/far.kicad_pcb",
            r"..\..\far\far.kicad_pcb",
            "/tmp/project2/a.kicad_pcb",
        ] {
            let p = at(base, outside_rel).expect("non-UNC path");
            assert!(!lex_inside(root, &p), "expected {outside_rel:?} ({p:?}) to be outside {root:?}");
        }
        // Relative root `.` must still reject `..` and absolute paths.
        assert!(!lex_inside(Path::new("."), &at(Path::new("."), "../far/a.kicad_pcb").unwrap()));
        assert!(!lex_inside(Path::new("."), &at(Path::new("."), "/etc/passwd").unwrap()));
        assert!(!lex_inside(Path::new("."), &at(Path::new("."), r"C:\outside\a.kicad_pcb").unwrap()));
        assert!(lex_inside(Path::new("."), &at(Path::new("."), "main/a.kicad_pcb").unwrap()));
        // Valid in-project paths (relative, mixed slashes, in-project `..`, and absolute under `root`).
        for inside_rel in ["a.kicad_pcb", "./a.kicad_pcb", r"nested\..\a.kicad_pcb", "../far/far.kicad_pcb", "../main/main.kicad_pcb", "/tmp/project/main/main.kicad_pcb"] {
            let p = at(base, inside_rel).expect("valid path");
            assert!(lex_inside(root, &p), "expected {inside_rel:?} ({p:?}) to stay inside {root:?}");
        }
        // Windows-mode junction/symlink target handling tested unconditionally on Linux and Windows.
        assert_eq!(safe_link_target_for(r"\\?\C:\proj\main", true), Some(PathBuf::from(r"C:\proj\main")));
        assert_eq!(safe_link_target_for(r"\\?\C:\proj\main", false), None);
        for bad_target in [
            r"\\?\UNC\attacker.example\s\a",
            r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\a",
            r"\\.\pipe\bp",
            r"\\attacker.example\s",
            "//attacker.example/s",
            r"\??\C:\proj\main",
            "C:rel",
            "a\0b",
            "",
        ] {
            assert_eq!(safe_link_target_for(bad_target, true), None, "win target {bad_target:?}");
            assert_eq!(safe_link_target_for(bad_target, false), None, "unix target {bad_target:?}");
        }
        // Windows-mode case-insensitive component prefix matching.
        assert!(strip_inside_for(Path::new("/Proj/Sub"), Path::new("/proj/sub/a.kicad_pcb"), true).is_some());
        assert!(strip_inside_for(Path::new("/Proj/Sub"), Path::new("/proj/sub/a.kicad_pcb"), false).is_none());
    }
    #[test] fn unc_device_and_outside_paths_in_system_files_are_never_read_or_opened() {
        let d = Dir::new("f020");
        let root = d.0.join("p");
        let ext_pcb = slashes(&d.0.join("outside/ext.kicad_pcb"));
        let ext_asm = r#"(kicad_mbasm (version 20261208) (name "Leaked")
            (board_instance "leaked" (module "leaked") (pcb "ext.kicad_pcb")))"#;
        d.put("outside/ext.kicad_mbasm", ext_asm);
        d.put("outside/ext.kicad_pcb", "(kicad_pcb)");
        d.put("outside/ext.kicad_pro", "{}");
        d.put("p/main/main.kicad_pcb", "(kicad_pcb)");
        d.put("p/sub/ok.kicad_pcb", "(kicad_pcb)");
        d.put("p/sys.kicad_mbsch", &format!(
            r#"(kicad_mbsch (version 20261208) (title "Guard") (assembly "../outside/ext.kicad_mbasm")
                (module "unc_fwd" (pcb "//attacker.example/s/b.kicad_pcb"))
                (module "unc_bwd" (pcb "\\\\attacker.example\\s\\b.kicad_pcb"))
                (module "dev_verb" (pcb "\\\\?\\C:\\proj\\b.kicad_pcb"))
                (module "dev_pipe" (pcb "\\\\.\\pipe\\bp"))
                (module "ext_abs" (pcb "{ext_pcb}"))
                (module "win_abs" (pcb "C:\\outside\\b.kicad_pcb"))
                (module "rel_up" (pcb "../outside/ext.kicad_pcb"))
                (module "unc_pro" (pcb "main/main.kicad_pcb") (project "//attacker.example/s/main.kicad_pro"))
                (module "unc_sch" (pcb "main/main.kicad_pcb") (schematic "//attacker.example/s/main.kicad_sch"))
                (module "in_ok" (pcb "dir/../sub/ok.kicad_pcb")))"#
        ));
        d.put("p/unc_asm.kicad_mbsch", r#"(kicad_mbsch (title "UncAsm") (assembly "//attacker.example/s/a.kicad_mbasm"))"#);
        d.put("p/dev_asm.kicad_mbsch", r#"(kicad_mbsch (title "DevAsm") (assembly "\\\\?\\UNC\\attacker.example\\s\\a.kicad_mbasm"))"#);
        d.put("p/clean.kicad_mbsch", r#"(kicad_mbsch (title "Clean") (module "ok" (pcb "sub/ok.kicad_pcb")))"#);

        let (all, probes) = trace_probes(|| d.systems());
        // Prove zero filesystem probes ever touched anything outside `root` or any attacker/UNC/device string.
        assert!(!probes.is_empty());
        for p in &probes {
            assert!(lex_inside(&root, p), "unexpected filesystem probe outside project root: {p:?}");
        }

        let (w, wire_probes) = trace_probes(|| wire(&root, &all));
        for p in &wire_probes {
            assert!(lex_inside(&root, p), "unexpected wire filesystem probe outside project root: {p:?}");
        }

        let sys = all.iter().find(|s| s.sch == "sys.kicad_mbsch").unwrap();
        assert!(!sys.asm_missing, "outside assembly is outside, not probed as missing");
        assert!(sys.unread.is_empty(), "outside assembly must not be read");
        assert!(sys.boards.iter().all(|b| b.id != "leaked"), "outside assembly contents must never be merged");
        let of = |id: &str| sys.boards.iter().find(|b| b.id == id).unwrap();
        for id in ["unc_fwd", "unc_bwd", "dev_verb", "dev_pipe"] {
            let b = of(id);
            assert!(b.outside && !b.missing && b.full.is_empty() && b.pro.is_empty(), "{id}: {b:?}");
        }
        for id in ["ext_abs", "win_abs", "rel_up"] {
            let b = of(id);
            assert!(b.outside && !b.missing && b.pro.is_empty(), "{id}: {b:?}");
            let (res, op_probes) = trace_probes(|| openable(&root, &all, &b.full));
            assert!(res.is_err(), "outside board {id} must not open");
            assert!(op_probes.is_empty(), "outside openable must perform zero FS probes, got {op_probes:?}");
        }
        assert!(!of("unc_pro").outside && !of("unc_pro").missing && of("unc_pro").pro.is_empty(), "UNC project attribute must not be probed");
        assert!(!of("in_ok").outside && !of("in_ok").missing);
        assert_eq!(openable(&root, &all, &of("in_ok").full), Ok("sub/ok.kicad_pcb".into()));

        // Wire output omits sch_file and asm_file for any system with unsafe/outside references, while keeping clean systems openable.
        for item in w.as_array().unwrap() {
            assert_eq!(item["asm_file"], "", "asm_file must be empty for {item}");
            if item["sch"] == "clean.kicad_mbsch" {
                assert!(!item["sch_file"].as_str().unwrap_or("").is_empty(), "clean schematic must stay openable");
            } else {
                assert_eq!(item["sch_file"], "", "sch_file must be empty when file has unsafe/outside refs: {item}");
            }
        }
        // `openable` rejects UNC/device paths with ZERO filesystem probes even on a crafted System with `outside: false`.
        for crafted in ["//attacker.example/s/b.kicad_pcb", r"\\attacker.example\s\b.kicad_pcb", r"\\?\C:\proj\b.kicad_pcb", r"\\.\pipe\bp"] {
            let fake = vec![System { boards: vec![Member { full: crafted.into(), outside: false, ..Default::default() }], ..Default::default() }];
            let (res, op_probes) = trace_probes(|| openable(&root, &fake, crafted));
            assert!(res.is_err(), "openable must reject {crafted:?}");
            assert!(op_probes.is_empty(), "crafted openable must perform zero FS probes for {crafted:?}, got {op_probes:?}");
        }
        // Direct callers passing outside/UNC entries in `files` perform ZERO filesystem probes.
        let (direct, direct_probes) = trace_probes(|| systems(&root, &[
            "../outside/ext.kicad_mbasm".into(),
            "//attacker.example/s/a.kicad_mbsch".into(),
            r"\\?\C:\outside\a.kicad_mbsch".into(),
        ]));
        assert!(direct.is_empty());
        assert!(direct_probes.is_empty(), "outside files list must perform zero FS probes, got {direct_probes:?}");
        // Direct `member_with` calls on UNC/device/outside paths perform ZERO filesystem probes.
        for (pcb, pro) in [
            ("//attacker.example/s/b.kicad_pcb", "//attacker.example/s/b.kicad_pro"),
            (r"\\attacker.example\s\b.kicad_pcb", r"\\?\C:\proj\b.kicad_pro"),
            ("../outside/ext.kicad_pcb", "../outside/ext.kicad_pro"),
            ("/etc/passwd", "/etc/passwd"),
        ] {
            let ((m, _), m_probes) = trace_probes(|| member_with(&root, None, &root, "x", "X", pcb, pro));
            assert!(m.outside && !m.missing && m.pro.is_empty());
            assert!(m_probes.is_empty(), "member_with must perform zero FS probes for {pcb:?}, got {m_probes:?}");
        }
    }
    #[cfg(unix)]
    #[test] fn a_link_out_of_the_project_counts_as_outside() {
        let d = Dir::new("link");
        d.put("p/s.kicad_mbsch", r#"(kicad_mbsch (module "m" (pcb "in/b.kicad_pcb")))"#); d.put("real/b.kicad_pcb", "");
        std::os::unix::fs::symlink(d.0.join("real"), d.0.join("p/in")).unwrap();
        let (all, probes) = trace_probes(|| d.systems());
        let b = all[0].boards[0].clone();
        assert!(b.outside && !b.missing);
        let real = d.0.join("real");
        assert!(probes.iter().all(|p| !p.starts_with(&real)), "symlink escape must never probe target dir {real:?}: {probes:?}");
    }
    #[cfg(unix)]
    #[test] fn symlink_escapes_are_blocked_and_internal_symlinks_still_work() {
        let d = Dir::new("symlinks");
        let root = d.0.join("p");
        let real = d.0.join("real");
        d.put("real/ext.kicad_mbasm", r#"(kicad_mbasm (name "Leaked") (board_instance "leaked" (pcb "b.kicad_pcb")))"#);
        d.put("real/ext.kicad_mbsch", r#"(kicad_mbsch (title "LeakedSch") (module "leaked" (pcb "b.kicad_pcb")))"#);
        d.put("real/secret.kicad_sch", "(kicad_sch)");
        d.put("p/main/main.kicad_pcb", "(kicad_pcb)");
        d.put("p/s.kicad_mbsch", r#"(kicad_mbsch (title "Safe") (assembly "out/ext.kicad_mbasm")
            (module "main" (pcb "main/main.kicad_pcb"))
            (module "alias" (pcb "in_link/main.kicad_pcb"))
            (module "loop" (pcb "loop_a/b.kicad_pcb")))"#);
        std::os::unix::fs::symlink(&real, root.join("out")).unwrap();
        std::os::unix::fs::symlink(real.join("ext.kicad_mbsch"), root.join("evil.kicad_mbsch")).unwrap();
        std::os::unix::fs::symlink(real.join("secret.kicad_sch"), root.join("main/main.kicad_sch")).unwrap();
        std::os::unix::fs::symlink(Path::new("main"), root.join("in_link")).unwrap();
        std::os::unix::fs::symlink(Path::new("loop_b"), root.join("loop_a")).unwrap();
        std::os::unix::fs::symlink(Path::new("loop_a"), root.join("loop_b")).unwrap();

        let (all, probes) = trace_probes(|| d.systems());
        assert!(probes.iter().all(|p| !p.starts_with(&real)), "symlink escapes must never probe {real:?}: {probes:?}");
        let w = wire(&root, &all);
        let safe = all.iter().find(|s| s.sch == "s.kicad_mbsch").unwrap();
        assert!(!safe.asm_missing && safe.unread.is_empty());
        assert!(safe.boards.iter().all(|b| b.id != "leaked"), "symlinked external assembly must not be read");
        let of = |id: &str| safe.boards.iter().find(|b| b.id == id).unwrap();
        assert!(!of("alias").outside && !of("alias").missing, "in-project symlink must still work");
        assert!(openable(&root, &all, &of("alias").full).is_ok());
        assert!(of("loop").missing && !of("loop").outside, "symlink loop must terminate cleanly");
        // Symlinked schematic sidecar escaping root must be refused by `openable` without touching target.
        let sch_escape = slashes(&root.join("main/main.kicad_sch"));
        let (res, op_probes) = trace_probes(|| openable(&root, &all, &sch_escape));
        assert!(res.is_err());
        assert!(op_probes.iter().all(|p| !p.starts_with(&real)), "openable must not probe {real:?}: {op_probes:?}");
        // Symlinked `.kicad_mbsch` pointing outside root must not be read.
        let evil = all.iter().find(|s| s.sch == "evil.kicad_mbsch").unwrap();
        assert!(evil.boards.is_empty() && evil.unread == [("evil.kicad_mbsch".into(), Unread::Closed)]);
        let evil_wire = w.as_array().unwrap().iter().find(|s| s["sch"] == "evil.kicad_mbsch").unwrap();
        assert_eq!(evil_wire["sch_file"], "");
        let safe_wire = w.as_array().unwrap().iter().find(|s| s["sch"] == "s.kicad_mbsch").unwrap();
        assert_eq!(safe_wire["asm_file"], "");
        assert_eq!(safe_wire["sch_file"], "", "schematic referencing escaping symlink assembly must not expose sch_file");

        // Absolute in-project symlink targeting an unresolved root alias (e.g. macOS `/var/...` -> `/private/var/...`) must still work.
        let alias_root = d.0.join("alias_p");
        std::os::unix::fs::symlink(&root, &alias_root).unwrap();
        std::os::unix::fs::symlink(alias_root.join("main"), root.join("abs_in")).unwrap();
        d.put("p/mac_alias.kicad_mbsch", r#"(kicad_mbsch (title "Alias") (module "m" (pcb "abs_in/main.kicad_pcb")))"#);
        let aliased = systems(&alias_root, &["mac_alias.kicad_mbsch".into()]);
        let ab = &aliased[0].boards[0];
        assert!(!ab.outside && !ab.missing, "unresolved-root absolute symlink inside project must stay allowed: {ab:?}");
        assert_eq!(openable(&alias_root, &aliased, &ab.full), Ok("abs_in/main.kicad_pcb".into()));
    }
}
