//! What the editor's multi-board views read of a `.kicad_mbsch` or `.kicad_mbasm`. They write the whole file anew from that, so anything else in it
//! (a newer version's parts) would be gone after a save, with no word. A file that has more is not opened for editing (system_page.rs).

enum Node { Word(String), List(Vec<Node>) }
impl Node {
    fn name(&self) -> &str { match self { Node::List(v) => match v.first() { Some(Node::Word(w)) => w, _ => "" }, _ => "" } }
}

/// Deeper than any such file (they go four lists deep): walking or dropping a tree without an end would take the stack, and the Desktop with it.
const DEEPEST: usize = 64;
/// The file's tree. `None` when it is not one finished list, and the views say what is wrong with it; `Err` when it is too deep to be told.
fn tree(text: &str) -> Result<Option<Node>, ()> {
    let mut deep = false;
    let t = walk(text, &mut deep);
    if deep { Err(()) } else { Ok(t) }
}
fn walk(text: &str, deep: &mut bool) -> Option<Node> {
    let (mut open, mut done): (Vec<Vec<Node>>, Option<Node>) = (vec![], None);
    let mut c = text.chars().peekable();
    while let Some(x) = c.next() {
        let node = match x {
            _ if x.is_whitespace() => continue,
            '(' => { if open.len() == DEEPEST { *deep = true; return None } open.push(vec![]); continue }
            ')' => Node::List(open.pop()?),
            '"' => {
                let mut w = String::new();
                loop { match c.next()? { '"' => break, '\\' => w.push(c.next()?), y => w.push(y) } }
                Node::Word(w)
            }
            _ => {
                let mut w = String::from(x);
                while let Some(y) = c.next_if(|y| !y.is_whitespace() && !matches!(y, '(' | ')' | '"')) { w.push(y) }
                Node::Word(w)
            }
        };
        match open.last_mut() { Some(l) => l.push(node), None if done.is_none() => done = Some(node), None => return None }
    }
    done.filter(|_| open.is_empty())
}

/// The lists the views read, by the list they stand in.
fn known(list: &str) -> &'static [&'static str] {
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
const LINKS: [&str; 4] = ["direct", "wire", "cable", "harness"]; // i18n-ok: KiCad's file format
const PINS: [&str; 15] = ["power_in", "pwr_in", "power_out", "pwr_out", "ground", "gnd", "input", "signal_in", "output", "signal_out", "bidirectional", "bidi", "unconnected", "nc", "passive"];

fn more(x: &Node) -> bool {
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
/// Whether the file has something the views would leave out of what they save: a list, a value or a kind they do not know, or a second one of what
/// there is one of. (Numbers keep four decimals and a kind gets its usual spelling, as when KiCad saves.)
pub fn newer(text: &str) -> bool {
    match tree(text) { Ok(x) => x.is_some_and(|x| matches!(x.name(), "kicad_mbsch" | "kicad_mbasm") && more(&x)), Err(()) => true }
}

use std::path::{Component, Path, PathBuf};

fn is_sep(b: u8) -> bool { b == b'/' || b == b'\\' }
fn has_double_sep(p: &str) -> bool { let b = p.as_bytes(); b.len() >= 2 && is_sep(b[0]) && is_sep(b[1]) }
fn is_win_drive_abs(p: &str) -> bool { let b = p.as_bytes(); b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && is_sep(b[2]) }
fn is_abs_any(p: &str) -> bool { p.as_bytes().first().is_some_and(|&c| is_sep(c)) || is_win_drive_abs(p) }
fn is_forbidden_path(p: &str) -> bool {
    let p = p.trim();
    if p.contains('\0') { return true }
    let b = p.as_bytes();
    if has_double_sep(p) { return true }
    if b.len() >= 3 && is_sep(b[0]) && b[1] == b'?' && b[2] == b'?' && b.get(3).is_none_or(|&c| is_sep(c)) { return true }
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && !b.get(2).is_some_and(|&c| is_sep(c)) { return true }
    false
}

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

fn strip_inside(root: &Path, p: &Path) -> Option<PathBuf> {
    let r = norm(root);
    let p = norm(p);
    if !cfg!(windows) && is_win_drive_abs(&p.to_string_lossy()) { return None }
    let mut rc = r.components();
    let mut pc = p.components();
    for want in rc.by_ref() {
        let got = pc.next()?;
        let eq = match (got, want) {
            (Component::RootDir, Component::RootDir) => true,
            (Component::Prefix(_), Component::Prefix(_)) if cfg!(windows) => {
                got.as_os_str().to_string_lossy().replace('\\', "/").eq_ignore_ascii_case(&want.as_os_str().to_string_lossy().replace('\\', "/"))
            }
            (Component::Normal(_), Component::Normal(_)) if cfg!(windows) => {
                got.as_os_str().to_string_lossy().eq_ignore_ascii_case(&want.as_os_str().to_string_lossy())
            }
            _ => got == want,
        };
        if !eq { return None }
    }
    let mut rel = PathBuf::new();
    for c in pc {
        match c { Component::Normal(s) => rel.push(s), _ => return None }
    }
    Some(rel)
}

fn push_attr<'a>(list: &'a [Node], key: &str, is_sch_link: bool, out: &mut Vec<(bool, &'a str)>) {
    for n in list {
        if let Node::List(v) = n {
            if v.first().is_some_and(|h| matches!(h, Node::Word(w) if w == key)) {
                if let Some(Node::Word(w)) = v.get(1) {
                    out.push((is_sch_link, w.as_str()));
                }
            }
        }
    }
}

fn collect_refs<'a>(x: &'a Node, out: &mut Vec<(bool, &'a str)>) {
    let Node::List(items) = x else { return };
    match x.name() {
        "kicad_mbsch" => {
            push_attr(items, "assembly", false, out);
            for child in items {
                if let Node::List(m) = child {
                    if child.name() == "module" {
                        push_attr(m, "pcb", false, out);
                        push_attr(m, "project", false, out);
                        push_attr(m, "schematic", false, out);
                    }
                }
            }
        }
        "kicad_mbasm" => {
            push_attr(items, "schematic", true, out);
            for child in items {
                if let Node::List(b) = child {
                    if child.name() == "board_instance" {
                        push_attr(b, "pcb", false, out);
                    }
                }
            }
        }
        _ => {}
    }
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

fn safe_link_target(link: &Path) -> Option<PathBuf> {
    let s = link.to_string_lossy();
    let s = s.as_ref();
    if s.is_empty() || s.contains('\0') { return None }
    #[cfg(windows)]
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return is_win_drive_abs(rest).then(|| PathBuf::from(rest));
    }
    if is_forbidden_path(s) { return None }
    Some(link.to_path_buf())
}

fn canonicalize_clean(p: &Path) -> std::io::Result<PathBuf> {
    let c = std::fs::canonicalize(p)?;
    #[cfg(windows)]
    {
        let s = c.to_string_lossy();
        if let Some(r) = s.strip_prefix(r"\\?\UNC\") { return Ok(norm(&PathBuf::from(format!(r"\\{r}")))) } // i18n-ok: Windows path prefix
        if let Some(r) = s.strip_prefix(r"\\?\") { return Ok(norm(&PathBuf::from(r))) } // i18n-ok: Windows path prefix
    }
    Ok(norm(&c))
}

/// Walk `rel` under `real_root` with `symlink_metadata`/`read_link`, returning `true` if any link escapes `real_root`
/// or points to a forbidden UNC/device target. Never follows escaping links.
fn link_escapes(root: &Path, real_root: &Path, rel: &Path) -> bool {
    let mut pending: std::collections::VecDeque<std::ffi::OsString> = rel.components().filter_map(|c| match c {
        Component::Normal(s) => Some(s.to_os_string()),
        _ => None,
    }).collect();
    let mut cur = real_root.to_path_buf();
    let mut hops = 0usize;
    while let Some(part) = pending.pop_front() {
        cur.push(&part);
        let Ok(meta) = std::fs::symlink_metadata(&cur) else { return false };
        if is_reparse_link(&meta) {
            hops += 1;
            if hops > 16 { return true }
            let Ok(raw_link) = std::fs::read_link(&cur) else { return true };
            let Some(link) = safe_link_target(&raw_link) else { return true };
            let link_str = link.to_string_lossy();
            let resolved = if is_abs_any(&link_str) {
                norm(&link)
            } else {
                norm(&cur.parent().unwrap_or(real_root).join(&link))
            };
            let Some(new_rel) = strip_inside(real_root, &resolved).or_else(|| strip_inside(root, &resolved)) else { return true };
            let mut next_parts: Vec<std::ffi::OsString> = new_rel.components().filter_map(|c| match c {
                Component::Normal(s) => Some(s.to_os_string()),
                _ => None,
            }).collect();
            while let Some(p) = next_parts.pop() { pending.push_front(p); }
            cur = real_root.to_path_buf();
        }
    }
    false
}

/// Whether `file` itself is forbidden or escapes `root` (lexically or via symlink/junction).
#[cfg_attr(not(feature = "kicad-blood"), allow(dead_code))]
pub fn path_unsafe(root: Option<&Path>, file: &Path) -> bool {
    let s = file.to_string_lossy();
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.contains('\0') { return true }
    let root_is_unc = root.is_some_and(|r| has_double_sep(&r.to_string_lossy()));
    if !root_is_unc && has_double_sep(trimmed) { return true }
    let b = trimmed.as_bytes();
    if b.len() >= 3 && is_sep(b[0]) && is_sep(b[1]) && (b[2] == b'?' || b[2] == b'.') && b.get(3).is_none_or(|&c| is_sep(c)) { return true }
    if b.len() >= 3 && is_sep(b[0]) && b[1] == b'?' && b[2] == b'?' && b.get(3).is_none_or(|&c| is_sep(c)) { return true }
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && !b.get(2).is_some_and(|&c| is_sep(c)) { return true }
    if let Some(root) = root {
        let Some(rel) = strip_inside(root, file) else { return true };
        if let Ok(real_root) = canonicalize_clean(root) {
            if link_escapes(root, &real_root, &rel) { return true }
        }
    }
    false
}

/// Whether `text` (a `.kicad_mbsch` or `.kicad_mbasm` at `file` inside `root`) contains any path reference that
/// is a forbidden UNC/device/NT-namespace/drive-relative/NUL path or escapes `root` (lexically or via symlink/junction).
/// For `.kicad_mbasm`, also checks its referenced in-project `.kicad_mbsch` (since `AssemblyView` loads it).
/// Checked before handing a system file to the embedded KiCad Blood editor so it never resolves unsafe references.
#[cfg_attr(not(feature = "kicad-blood"), allow(dead_code))]
pub fn unsafe_refs(root: Option<&Path>, file: &Path, text: &str) -> bool {
    unsafe_refs_inner(root, file, text, true)
}

fn unsafe_refs_inner(root: Option<&Path>, file: &Path, text: &str, follow_linked_sch: bool) -> bool {
    let Ok(Some(x)) = tree(text) else { return false };
    if !matches!(x.name(), "kicad_mbsch" | "kicad_mbasm") { return false }
    let base = file.parent().unwrap_or_else(|| Path::new(""));
    let boundary = root.unwrap_or(base);
    let real_root = root.and_then(|r| canonicalize_clean(r).ok());
    let mut refs = vec![];
    collect_refs(&x, &mut refs);
    let mut linked_schs: Vec<PathBuf> = vec![];
    for (is_sch_link, raw) in refs {
        let rel = raw.trim();
        if rel.is_empty() { continue }
        if is_forbidden_path(rel) { return true }
        let rel_norm = if cfg!(windows) { rel.to_owned() } else { rel.replace('\\', "/") };
        let resolved = if is_abs_any(&rel_norm) { norm(Path::new(&rel_norm)) } else { norm(&base.join(&rel_norm)) };
        let Some(sub) = strip_inside(boundary, &resolved) else { return true };
        if let (Some(r), Some(rr)) = (root, real_root.as_deref()) {
            if link_escapes(r, rr, &sub) { return true }
        }
        if is_sch_link && follow_linked_sch {
            linked_schs.push(resolved);
        }
    }
    for sch_path in linked_schs {
        if let Ok(sch_text) = std::fs::read_to_string(&sch_path) {
            if unsafe_refs_inner(root, &sch_path, &sch_text, false) { return true }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{newer, unsafe_refs};
    use std::path::Path;
    const SCH: &str = r#"(kicad_mbsch (version 20261208) (generator "g") (title "A \"b\" (c)") (assembly "s.kicad_mbasm")
        (module "m" (title "M") (project "m.kicad_pro") (schematic "m.kicad_sch") (pcb "m.kicad_pcb") (source_hash "9") (at 1 -2.5) (size 3 4) (board_size 1 2 1.6)
            (entry "J1" (value "v") (footprint "a:b") (side "top") (pcb_at 1 2 90 6) (pin "1" "P" "+3V3" power_in 0 0) (pin "2" "P" "" passive 0 2.54)) (entry "J2"))
        (connection "c" (label "L") (type wire) (from "m" "J1") (to "n" "J1") (cable_length 12) (wire_gauge "AWG 24")
            (pin_map "1" "2" (from_net "A") (to_net "B") (system_net "C") (swapped no)) (pin_map "2" "1" (from_net "") (to_net "") (system_net "") (swapped yes))))"#;
    const ASM: &str = r#"(kicad_mbasm (version 1) (generator "g") (name "n") (schematic "s.kicad_mbsch")
        (board_instance "a" (module "m") (pcb "m.kicad_pcb") (fixed yes) (translation 1 2 3.5) (rotation 10 20 90)) (board_instance "b" (module "m") (pcb "m.kicad_pcb"))
        (connector_mate "x" (from "a" "J1") (to "b" "J1") (standoff 10.0) (offset 1 -2) (flip yes) (rotate 90)))"#;

    #[test] fn a_file_of_todays_kicad_has_nothing_more() {
        assert!(!newer(SCH) && !newer(ASM));
        for other in ["", "(kicad_pcb (version 1))", "(kicad_mbsch (harness 1)", "(kicad_mbsch) (more)", "word"] { assert!(!newer(other), "the view says what is wrong with {other}") }
    }
    #[test] fn a_file_nested_without_end_is_not_opened_and_ends_nothing() {
        let deep = |n: usize| format!("(kicad_mbsch {}{})", "(module ".repeat(n), ")".repeat(n));
        assert!(newer(&deep(1_000_000)) && newer(&"(".repeat(1_000_000)) && newer(&deep(64)));
        assert!(!newer("(kicad_pcb (a (b (c (d (e))))))"), "another file, within reason");
    }
    /// Whatever the table calls known, the editor in this build reads and writes: a later one that drops a list fails here, not in someone's file.
    #[cfg(feature = "kicad-blood")]
    #[test] fn the_editor_keeps_all_that_the_table_knows() {
        use kicad_blood_gpui::editors::multiboard as mb;
        use super::{known, tree, Node};
        /// A list as text, its lists in one order (the editor has its own) and its numbers by value.
        fn same(x: &Node) -> String {
            match x {
                Node::Word(w) => w.parse::<f64>().map_or_else(|_| format!("{w:?}"), |n| format!("{n:?}")),
                Node::List(v) => {
                    let (mut lists, words): (Vec<_>, Vec<_>) = v.iter().partition(|n| matches!(n, Node::List(_)));
                    let mut of: Vec<String> = lists.drain(..).map(same).collect(); of.sort();
                    format!("({} {})", words.into_iter().map(same).collect::<Vec<_>>().join(" "), of.join(" "))
                }
            }
        }
        fn names(x: &Node, all: &mut Vec<(String, String)>) {
            if let Node::List(v) = x { for c in v.iter().filter(|c| matches!(c, Node::List(_))) { all.push((x.name().into(), c.name().into())); names(c, all); } }
        }
        // the parts with every list, and with a value that is not the one an editor would fill in
        let sch = SCH.replace(r#" (entry "J2")"#, ""); let asm = ASM.replace(r#" (board_instance "b" (module "m") (pcb "m.kicad_pcb"))"#, "");
        assert!(sch != SCH && asm != ASM);
        let mut seen = vec![];
        for (was, now) in [(&sch, mb::read_schematic(&sch).unwrap().to_sexpr_text()), (&asm, mb::read_assembly(&asm).unwrap().to_sexpr_text())] {
            let (a, b) = (tree(was).unwrap().unwrap(), tree(&now).unwrap().unwrap());
            assert_eq!(same(&a), same(&b), "{now}");
            assert!(!newer(&now), "what it writes itself: {now}");
            names(&a, &mut seen);
        }
        for list in ["kicad_mbsch", "module", "entry", "connection", "pin_map", "kicad_mbasm", "board_instance", "connector_mate"] {
            for part in known(list) { assert!(seen.iter().any(|(l, p)| l == list && p == part), "the samples have no {part} in {list}"); }
        }
        // a kind it does not know becomes its usual one
        for k in super::PINS { assert_eq!(mb::normalize_pin_kind(k) == mb::normalize_pin_kind("?"), k == "passive", "{k}"); }
        for k in super::LINKS { assert_eq!(mb::normalize_link_kind(k), k); }
    }
    #[test] fn a_part_that_would_be_left_out_is_seen_wherever_it_stands() {
        let put = |s: &str, at: &str, with: &str| { assert_eq!(s.matches(at).count(), 1, "{at}"); let t = s.replace(at, with); assert!(newer(&t), "{with}") };
        put(SCH, r#"(title "M")"#, r#"(title "M") (harness "h" (length 2))"#);
        put(SCH, r#"(assembly "s.kicad_mbasm")"#, r#"(assembly "s.kicad_mbasm") (assembly "t.kicad_mbasm")"#);
        put(SCH, "(at 1 -2.5)", "(at 1 -2.5 90)");
        put(SCH, "(at 1 -2.5)", "(at 1in -2.5)");
        put(SCH, r#"(pcb "m.kicad_pcb")"#, r#"(pcb "m.kicad_pcb") (pcb "o.kicad_pcb")"#);
        put(SCH, r#"(entry "J2")"#, r#"(entry "J2" locked)"#);
        put(SCH, "power_in 0 0", "optical 0 0");
        put(SCH, "power_in 0 0", "power_in 0 0 (length 3)");
        put(SCH, "(type wire)", "(type fibre)");
        put(SCH, r#"(from "m" "J1")"#, r#"(from "m" "J1" "A")"#);
        put(SCH, "(swapped no)", "(swapped twisted)");
        put(ASM, "(fixed yes)", "(fixed axis)");
        put(ASM, "(standoff 10.0)", "(standoff 10.0 (tolerance 0.1))");
        put(ASM, "(rotation 10 20 90)", "(rotation 10 20 90) (scale 1)");
        assert!(newer(r#"(kicad_mbasm (board_instance "a" (module "m" (title "t"))))"#) && newer(r#"(kicad_mbasm (board_instance "a" (module "m") (module "n")))"#));
    }
    #[test] fn unsafe_refs_blocks_unc_device_and_outside_paths_in_system_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let sch = root.join("sub/sys.kicad_mbsch");
        let asm = root.join("sub/sys.kicad_mbasm");
        assert!(!unsafe_refs(Some(&root), &sch, SCH));
        assert!(!unsafe_refs(Some(&root), &asm, ASM));
        assert!(!unsafe_refs(Some(&root), &sch, r#"(kicad_mbsch (module "m" (pcb "../main/m.kicad_pcb")))"#));
        for bad in [
            r#"(kicad_mbsch (assembly "//attacker.example/s/a.kicad_mbasm"))"#,
            r#"(kicad_mbsch (assembly "\\\\attacker.example\\s\\a.kicad_mbasm"))"#,
            r#"(kicad_mbsch (assembly "\\\\?\\C:\\proj\\a.kicad_mbasm"))"#,
            r#"(kicad_mbsch (assembly "\\\\.\\pipe\\bp"))"#,
            r#"(kicad_mbsch (assembly "../../outside/a.kicad_mbasm"))"#,
            r#"(kicad_mbsch (module "m" (pcb "//attacker.example/s/b.kicad_pcb")))"#,
            r#"(kicad_mbsch (module "m" (project "\\\\attacker.example\\s\\b.kicad_pro")))"#,
            r#"(kicad_mbsch (module "m" (schematic "//attacker.example/s/b.kicad_sch")))"#,
            r#"(kicad_mbsch (module "m" (pcb "C:\\Windows\\win.ini")))"#,
            r#"(kicad_mbsch (module "m" (pcb "C:rel\\b.kicad_pcb")))"#,
            r#"(kicad_mbsch (module "m" (pcb "/etc/passwd")))"#,
            r#"(kicad_mbasm (schematic "//attacker.example/s/s.kicad_mbsch"))"#,
            r#"(kicad_mbasm (board_instance "b" (pcb "\\\\attacker.example\\s\\b.kicad_pcb")))"#,
            r#"(kicad_mbasm (board_instance "b" (pcb "../../outside/b.kicad_pcb")))"#,
        ] {
            let file = if bad.starts_with("(kicad_mbasm") { &asm } else { &sch };
            assert!(unsafe_refs(Some(&root), file, bad), "expected unsafe_refs for {bad}");
        }
        // Assembly linking an in-project schematic that itself contains a UNC reference must be rejected.
        std::fs::write(&sch, r#"(kicad_mbsch (module "m" (pcb "//attacker.example/s/b.kicad_pcb")))"#).unwrap();
        let asm_linking_bad_sch = r#"(kicad_mbasm (schematic "sys.kicad_mbsch") (board_instance "b" (pcb "m.kicad_pcb")))"#;
        assert!(unsafe_refs(Some(&root), &asm, asm_linking_bad_sch));
        assert!(super::path_unsafe(Some(&root), Path::new("//attacker.example/s/a.kicad_mbsch")));
        assert!(super::path_unsafe(Some(&root), Path::new(r"\\?\C:\proj\a.kicad_mbsch")));
        assert!(super::path_unsafe(Some(&root), Path::new("/etc/passwd")));
        assert!(!super::path_unsafe(Some(&root), &sch));
        #[cfg(unix)]
        {
            let ext = dir.path().join("outside");
            std::fs::create_dir_all(&ext).unwrap();
            std::os::unix::fs::symlink(&ext, root.join("sub/escape")).unwrap();
            assert!(unsafe_refs(Some(&root), &sch, r#"(kicad_mbsch (module "m" (pcb "escape/b.kicad_pcb")))"#));
            assert!(super::path_unsafe(Some(&root), &root.join("sub/escape/sys.kicad_mbsch")));
            // Absolute symlink targeting an unresolved root alias (e.g. macOS `/var/...` -> `/private/var/...`) must stay allowed.
            let alias_root = dir.path().join("alias_project");
            std::os::unix::fs::symlink(&root, &alias_root).unwrap();
            std::os::unix::fs::symlink(alias_root.join("sub"), root.join("sub/abs_in")).unwrap();
            let aliased_sch = alias_root.join("sub/sys.kicad_mbsch");
            assert!(!unsafe_refs(Some(&alias_root), &aliased_sch, r#"(kicad_mbsch (module "m" (pcb "abs_in/b.kicad_pcb")))"#));
        }
    }
}
