//! Shared by the hub's system list and the desktop's editor boundary. Backplane-eCAD's
//! multiboard reader has a different grammar from the general KiCad S-expression reader.
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

pub enum Node { Word(String), List(Vec<Node>) }
impl Node {
    fn items(&self) -> &[Node] { match self { Self::List(v) => v, _ => &[] } }
    pub fn name(&self) -> &str { self.word(0) }
    fn word(&self, i: usize) -> &str {
        match self.items().get(i) { Some(Self::Word(w)) => w, _ => "" }
    }
    pub fn arg(&self, i: usize) -> &str { self.word(i + 1) }
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.items().iter().filter(move |n| n.name() == name)
    }
    pub fn attr(&self, name: &str) -> &str {
        self.items().iter().find(|n| n.name() == name).map_or("", |n| n.arg(0))
    }
}

#[derive(Debug)]
pub enum ParseError { Cut, Other }

// Bound both file bytes and tree allocations. A short word costs a whole Node.
pub const MAX_BYTES: usize = 16 << 20;
const MAX_NODES: usize = 500_000;

/// Match parse_tree and Tree::word at the pinned editor revision, with a stricter
/// acceptance rule. Require a single complete root, bounded depth and unambiguous
/// tags (the editor compares some tags raw and others after decoding escapes).
pub fn tree(text: &str) -> Result<Node, ParseError> {
    use ParseError::*;
    let blank = |c: char| matches!(c, ' ' | '\t'..='\r');
    let mut chars = text.chars().peekable();
    let mut open: Vec<Vec<Node>> = Vec::new();
    let mut done = None;
    let mut nodes = 0;
    if text.len() > MAX_BYTES || text.contains('\0') { return Err(Other) }
    while let Some(c) = chars.next() {
        if blank(c) { continue }
        if matches!(c, '#' | ';') {
            chars.by_ref().find(|&x| x == '\n');
            continue;
        }
        if done.is_some() { return Err(Other) }
        if c != ')' {
            nodes += 1;
            if nodes > MAX_NODES { return Err(Other) }
        }
        match c {
            '(' => {
                if open.len() == 64 { return Err(Other) }
                open.push(Vec::new());
            }
            ')' => {
                let list = Node::List(open.pop().ok_or(Other)?);
                if list.name().is_empty() { return Err(Other) }
                if let Some(parent) = open.last_mut() { parent.push(list) } else { done = Some(list) }
            }
            _ => {
                let list = open.last_mut().ok_or(Other)?;
                let mut word = String::new();
                if c == '"' {
                    loop {
                        match chars.next().ok_or(Cut)? {
                            '"' => break,
                            '\\' if list.is_empty() => return Err(Other),
                            '\\' => word.push(match chars.next().ok_or(Cut)? { 'n' => '\n', 't' => '\t', x => x }),
                            x => word.push(x),
                        }
                    }
                } else {
                    word.push(c);
                    while let Some(x) = chars.next_if(|&x| !blank(x) && !matches!(x, '(' | ')')) {
                        // A quote inside a bare word is data to the editor. Never
                        // split it and reinterpret the rest of the line as a string.
                        if x == '"' { return Err(Other) }
                        word.push(x);
                    }
                }
                list.push(Node::Word(word));
            }
        }
    }
    if !open.is_empty() { return Err(Cut) }
    done.filter(|x| matches!(x.name(), "kicad_mbsch" | "kicad_mbasm")).ok_or(Other)
}

/// The lists the views read, by the list they stand in.
pub fn known(list: &str) -> &'static [&'static str] {
    match list {
        "kicad_mbsch" => &["version", "generator", "title", "assembly", "module", "connection"],
        "module" => &["title", "project", "schematic", "pcb", "source_hash", "at", "size", "board_size", "entry"],
        "entry" => &["value", "footprint", "side", "pcb_at", "pin"],
        "connection" => &["label", "type", "from", "to", "cable_length", "wire_gauge", "pin_map"],
        "pin_map" => &["from_net", "to_net", "system_net", "swapped"],
        "kicad_mbasm" => &["version", "generator", "name", "schematic", "board_instance", "connector_mate"],
        "board_instance" => &["module", "pcb", "fixed", "translation", "rotation"],
        "connector_mate" => &["from", "to", "standoff", "offset", "flip", "rotate"],
        _ => &[],
    }
}
/// How many words, and then numbers, they read of a list.
fn values(list: &str) -> (usize, usize) {
    match list {
        "kicad_mbsch" | "kicad_mbasm" => (0, 0),
        "version" | "cable_length" | "standoff" | "rotate" => (0, 1),
        "at" | "size" | "offset" => (0, 2),
        "board_size" | "translation" | "rotation" => (0, 3),
        "pcb_at" => (0, 4),
        "from" | "to" | "pin_map" => (2, 0),
        "pin" => (4, 2),
        _ => (1, 0),
    }
}
/// The lists that a list has many of. Of any other they read the first alone.
const MANY: [&str; 7] = ["module", "connection", "entry", "pin", "pin_map", "board_instance", "connector_mate"];
pub const LINKS: [&str; 4] = ["direct", "wire", "cable", "harness"]; // i18n-ok: KiCad's file format
pub const PINS: [&str; 15] = ["power_in", "pwr_in", "power_out", "pwr_out", "ground", "gnd", "input", "signal_in", "output", "signal_out", "bidirectional", "bidi", "unconnected", "nc", "passive"];

pub fn more(x: &Node) -> bool {
    let Node::List(all) = x else { return false };
    let (name, known, (words, numbers)) = (x.name(), known(x.name()), values(x.name()));
    let own: Vec<&str> = all.iter().skip(1).filter_map(|c| match c { Node::Word(w) => Some(&w[..]), _ => None }).collect();
    if own.len() > words + numbers || own.iter().skip(words).any(|n| n.parse::<f64>().is_err()) { return true }
    let is = |v: &str, all: &[&str]| all.iter().any(|a| a.eq_ignore_ascii_case(v));
    let odd = match (name, &own[..]) {
        ("fixed" | "flip" | "swapped", [v]) => !["yes", "no", "true", "false", "1", "0"].contains(v), // i18n-ok: KiCad's file format
        ("type", [v]) => !is(v, &LINKS),
        ("pin", [_, _, _, v, ..]) => !is(v, &PINS),
        _ => false,
    };
    let lists: Vec<&Node> = all.iter().filter(|c| matches!(c, Node::List(_))).collect();
    odd || lists.iter().enumerate().any(|(i, c)| {
        let n = c.name();
        // an instance's `module` is a name, not the schematic's module: there is one, and it holds nothing
        let named = name == "board_instance" && n == "module";
        !known.contains(&n) || (named || !MANY.contains(&n)) && lists[..i].iter().any(|b| b.name() == n)
            || if named { matches!(c, Node::List(v) if v.len() > 2 || matches!(v.get(1), Some(Node::List(_)))) } else { more(c) }
    })
}
#[cfg(test)]
thread_local! {
    pub static PROBED: std::cell::RefCell<Option<Vec<PathBuf>>> = const { std::cell::RefCell::new(None) };
}
#[cfg(test)]
fn note_probe(p: &Path) {
    PROBED.with(|cell| { if let Some(log) = cell.borrow_mut().as_mut() { log.push(p.to_path_buf()); } });
}
#[cfg(not(test))]
#[inline]
fn note_probe(_: &Path) {}

pub fn fs_canonicalize(p: &Path) -> std::io::Result<PathBuf> { note_probe(p); bp_plat::plat::fs::canonicalize(p) }
fn fs_symlink_metadata(p: &Path) -> std::io::Result<std::fs::Metadata> { note_probe(p); std::fs::symlink_metadata(p) }
fn fs_read_link(p: &Path) -> std::io::Result<PathBuf> { note_probe(p); std::fs::read_link(p) }
/// Check the open file and cap the read itself in case it grows. Never
/// authorize a valid-looking prefix of a longer file.
pub fn fs_read(p: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::{ErrorKind, Read};
    note_probe(p);
    let file = std::fs::File::open(p)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 { return Err(ErrorKind::InvalidData.into()) }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES { return Err(ErrorKind::InvalidData.into()) }
    Ok(bytes)
}

fn is_sep(b: u8) -> bool { b == b'/' || b == b'\\' }
/// Leading double separator (`\\...`, `//...`, `\/...`, `/\...`): UNC or Win32 device/verbatim prefix.
pub fn has_double_sep(p: &str) -> bool { let b = p.as_bytes(); b.len() >= 2 && is_sep(b[0]) && is_sep(b[1]) }
/// Windows drive-letter absolute path (`C:\...`, `C:/...`).
fn is_win_drive_abs(p: &str) -> bool { let b = p.as_bytes(); b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && is_sep(b[2]) }
/// Whether `p` is absolute on Unix or Windows (`/x`, `\x`, `C:/x`, `C:\x`).
fn is_abs_any(p: &str) -> bool { p.as_bytes().first().is_some_and(|&c| is_sep(c)) || is_win_drive_abs(p) }
/// Win32 device/verbatim (`\\?\`, `\\.\`, `//?/`, `//./`), NT object namespace (`\??\`, `/??/`),
/// Windows drive-relative (`C:foo`, `C:`), or NUL-bearing path.
pub fn is_device_or_drive_rel(p: &str) -> bool {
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
    let tail = if is_win_drive_abs(p) { &p[3..] } else { p };
    has_double_sep(p) || is_device_or_drive_rel(p) || tail.split(['/', '\\']).any(|part| {
        if matches!(part, "" | "." | "..") { return false }
        // Do not let a component become a prefix when pushed onto a PathBuf,
        // or let Win32 resolve it as a different name or a DOS device.
        let stem = part.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        part.contains(':') || part.ends_with([' ', '.']) ||
            matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") ||
            (stem.starts_with("COM") || stem.starts_with("LPT")) &&
                matches!(&stem[3..], "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
    })
}

/// Normalize `.` and `..` lexically without touching the filesystem.
pub fn norm(p: &Path) -> PathBuf {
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
pub fn at(base: &Path, rel: &str) -> Option<PathBuf> {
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
pub fn strip_inside_for(root: &Path, p: &Path, windows: bool) -> Option<PathBuf> {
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
pub fn lex_inside(root: &Path, p: &Path) -> bool { strip_inside(root, p).is_some() }

pub fn slashes(p: &Path) -> String { let s = p.to_string_lossy(); if cfg!(windows) { s.replace('\\', "/") } else { s.into_owned() } }
/// `p` from `root`, or whole when it is elsewhere.
pub fn shown(root: &Path, p: &Path) -> String { strip_inside(root, p).map(|rel| slashes(&rel)).unwrap_or_else(|| slashes(p)) }

#[derive(Debug, PartialEq, Eq)]
pub enum Inside {
    /// Lexically outside `root`, or a symlink/reparse point leaving `root` (or naming a forbidden UNC/device target).
    Outside,
    /// Not found inside the project. Missing boards may still be listed.
    Missing,
    /// Cannot prove confinement or regular file type.
    Unverified,
    /// Regular file confirmed inside `root` (with canonical path beneath canonical `root`).
    File(PathBuf),
}

fn is_reparse_link(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() { return true }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return true } // FILE_ATTRIBUTE_REPARSE_POINT
    }
    false
}

/// Convert a symlink/junction target from `read_link` into a safe local path, rejecting UNC/device/NT-namespace/drive-relative targets.
/// On Windows, strips a `\\?\` verbatim prefix only for local drive paths (`\\?\C:\...`); `\\?\UNC\...` and device targets are rejected.
pub fn safe_link_target_for(s: &str, windows: bool) -> Option<PathBuf> {
    if s.is_empty() || s.contains('\0') { return None }
    if windows {
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return (is_win_drive_abs(rest) && !is_forbidden_path(rest)).then(|| PathBuf::from(rest));
        }
    }
    if is_forbidden_path(s) { return None }
    Some(PathBuf::from(s))
}

fn safe_link_target(link: &Path) -> Option<PathBuf> {
    let link = safe_link_target_for(link.to_str()?, cfg!(windows))?;
    // Leading parents are relative to an already walked directory. Never
    // collapse a parent after a component which might itself be a link.
    let mut parts = link.components().skip_while(|c| matches!(c, Component::ParentDir | Component::CurDir));
    if parts.any(|c| c == Component::ParentDir) { return None }
    Some(link)
}

/// Check whether `target` stays inside the trusted project `root` and names an existing regular file,
/// walking components with `symlink_metadata`/`read_link` so symlinks or junctions pointing outside `root`
/// (or to UNC/device paths) are never followed. Caps symlink traversal at 16 hops.
/// `root` is the hub-resolved trusted project folder; all paths read from `.kicad_mbsch`/`.kicad_mbasm` are untrusted.
pub fn inspect_inside_with(root: &Path, real_root: Option<&Path>, target: &Path) -> Inside {
    let Some(rel) = strip_inside(root, target) else { return Inside::Outside };
    let owned_root;
    let real_root = match real_root {
        Some(r) => r,
        None => {
            let Ok(r) = fs_canonicalize(root) else { return Inside::Unverified };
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
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Inside::Missing,
            Err(_) => return Inside::Unverified,
        };
        if is_reparse_link(&meta) {
            hops += 1;
            if hops > 16 { return Inside::Unverified }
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
            let Ok(new_rel) = resolved.strip_prefix(real_root).or_else(|_| resolved.strip_prefix(root)) else { return Inside::Outside };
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
    if !last_is_file { return Inside::Unverified }
    match fs_canonicalize(&cur) {
        Ok(canon) if lex_inside(real_root, &canon) => Inside::File(norm(&canon)),
        Ok(_) => Inside::Outside,
        Err(_) => Inside::Unverified,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block { Unsafe, Newer }

/// The editor passes paths with '..' to the OS. Only collapse a component
/// after checking that it is an ordinary directory, never an escaping link.
fn reference(root: &Path, real: &Path, base: &Path, raw: &str) -> Result<PathBuf, Block> {
    let raw = raw.trim();
    let target = at(base, raw).ok_or(Block::Unsafe)?;
    let original = if cfg!(windows) { raw.to_owned() } else { raw.replace('\\', "/") };
    let joined = base.join(original);
    let sub = joined.strip_prefix(root).map_err(|_| Block::Unsafe)?;
    if !target.starts_with(root) { return Err(Block::Unsafe) }
    if let Some(last) = sub.components().enumerate().filter_map(|(i, c)| (c == Component::ParentDir).then_some(i)).last() {
        let mut dir = real.to_path_buf();
        for part in sub.components().take(last + 1) {
            match part {
                Component::ParentDir if dir != real => { dir.pop(); }
                Component::Normal(name) => {
                    dir.push(name);
                    let meta = fs_symlink_metadata(&dir).map_err(|_| Block::Unsafe)?;
                    if !meta.is_dir() || is_reparse_link(&meta) { return Err(Block::Unsafe) }
                }
                Component::CurDir => {}
                _ => return Err(Block::Unsafe),
            }
        }
    }
    Ok(target)
}

/// Only checked regular files may supply editor input. Use the displayed
/// file's directory for references, even when the file itself is a symlink.
pub fn checked_file(root: &Path, file: &Path) -> Result<PathBuf, Block> {
    if !root.is_absolute() || !file.starts_with(root) || is_forbidden_path(file.to_str().ok_or(Block::Unsafe)?)
        || file.components().any(|c| c == Component::ParentDir) { return Err(Block::Unsafe) }
    match inspect_inside_with(root, None, file) {
        Inside::File(real) => Ok(real),
        _ => Err(Block::Unsafe),
    }
}

pub fn checked_read(root: &Path, file: &Path, kind: &str) -> Result<String, Block> {
    if !matches!(kind, "kicad_mbsch" | "kicad_mbasm") || file.extension().and_then(|e| e.to_str()) != Some(kind) { return Err(Block::Unsafe) }
    let bytes = fs_read(&checked_file(root, file)?).map_err(|_| Block::Unsafe)?;
    let text = String::from_utf8(bytes).map_err(|_| Block::Unsafe)?;
    check_text(root, file, kind, &text)?;
    Ok(text)
}

pub fn check_text(root: &Path, file: &Path, kind: &str, text: &str) -> Result<(), Block> {
    let x = tree(text).map_err(|_| Block::Unsafe)?;
    if x.name() != kind { return Err(Block::Unsafe) }
    // Reject unknown structure and repeated singletons before taking the
    // first attribute, just as the editor's Tree::find does.
    if more(&x) { return Err(Block::Newer) }
    let base = file.parent().ok_or(Block::Unsafe)?;
    let real = fs_canonicalize(root).map_err(|_| Block::Unsafe)?;
    let local = |p: &Path| match inspect_inside_with(root, Some(&real), p) {
        Inside::File(_) | Inside::Missing => Ok(()),
        _ => Err(Block::Unsafe),
    };
    let check = |n: &Node, key: &str| -> Result<(), Block> {
        for attr in n.all(key) {
            if !matches!(attr.items(), [_, Node::Word(_)]) { return Err(Block::Unsafe) }
            let raw = attr.arg(0);
            if !raw.is_empty() { local(&reference(root, &real, base, raw)?)? }
        }
        Ok(())
    };
    if kind == "kicad_mbsch" {
        check(&x, "assembly")?;
        if x.attr("assembly").is_empty() {
            // MultiBoardView can also probe this implicit sibling.
            local(&file.with_extension("kicad_mbasm"))?;
        }
        for m in x.all("module") {
            for key in ["pcb", "project", "schematic"] { check(m, key)? }
        }
    } else {
        for b in x.all("board_instance") { check(b, "pcb")? }
        check(&x, "schematic")?;
        let linked = x.attr("schematic");
        if !linked.is_empty() {
            // AssemblyView can read a schematic even if discovery did not list
            // it. Schematics never recursively load their assembly here.
            let sch = reference(root, &real, base, linked)?;
            checked_read(root, &sch, "kicad_mbsch").map_err(|_| Block::Unsafe)?;
        }
    }
    Ok(())
}

/// A complete document padded with legal whitespace, one byte over the limit.
#[cfg(test)]
pub fn oversized(kind: &str) -> Vec<u8> {
    let mut bytes = format!("({kind})").into_bytes();
    bytes.resize(MAX_BYTES + 1, b' ');
    bytes
}

/// Run the same malformed and forbidden inputs through both production boundaries.
#[cfg(test)]
pub fn rejected_samples(kind: &str, child: &str) -> Vec<String> {
    let mut samples = vec![
        format!("\u{feff}({kind})"), format!("({kind}) ({kind})"),
        format!("({kind}) ()"), format!("({kind}) garbage"), format!("({kind}"),
        format!("({kind} ({child} a (pcb \"cut)))"), format!("({kind} ({child} a (pcb)))"),
        format!("({kind} ({child} a # (pcb safe)\n (pcb //placeholder.invalid/share/a)))"),
        format!("({kind} ({child} a ; (pcb safe)\n (pcb ../outside)))"),
        format!("({kind} ({child} a\" (pcb //placeholder.invalid/share/a) (title x\")))"),
        format!("({kind} ({child} a (\"pcb\" \"\\t//placeholder.invalid/share/a\")))"),
        format!("({kind} ({child} a (pcb safe) (pcb ../outside)))"),
        format!("({kind} ({child} a (pcb C:local)))"),
        format!("({kind} ({child} a (pcb \"\\\\\\\\.\\\\pipe\\\\bp\")))"),
        format!("({kind} ({child} a (pcb \"\\\\\\\\?\\\\C:\\\\a\")))"),
        format!("({kind} ({child} a (pcb \"\\\\\\\\placeholder.invalid\\\\share\")))"),
        format!("({kind} ({child} a (PCB ../outside)))"),
        format!("({kind} ({child} a (pcb \"\\n//placeholder.invalid/share/a\")))"),
        format!("({kind} ({child} a (pcb\"safe\")))"),
        format!("({kind} ({child} a (pcb dir/C:local)))"),
        format!("({kind} ({child} a (pcb CON)))"),
        format!("({kind} ({child} a (pcb \"\\\\??\\\\C:\\\\a\")))"),
        format!("({kind} ({child} a (pcb \"a\\\")))"),
        "(kicad_pcb)".into(), String::new(),
    ];
    for raw in [r"\\placeholder.invalid\share\a", "//placeholder.invalid/share/a", r"\\?\C:\a", r"\\.\pipe\bp", "../outside"] {
        samples.push(format!("({kind} ({child} a (pcb {raw:?}))) ()"));
        for marker in ['#', ';'] {
            samples.push(format!("({kind} ({child} a {marker} ) \"\n (pcb {raw:?})))"));
        }
    }
    samples
}

#[cfg(test)]
#[test]
fn f020_tree_limits_include_words_and_lists() {
    // Root list and tag, then three nodes per module. One extra word
    // crosses the node limit while both inputs are below the byte limit.
    let modules = "(module x)".repeat((MAX_NODES - 2) / 3);
    assert!(tree(&format!("(kicad_mbsch {modules})")).is_ok());
    let over = format!("(kicad_mbsch {modules} x)");
    assert!(over.len() < MAX_BYTES);
    assert!(tree(&over).is_err());
}
