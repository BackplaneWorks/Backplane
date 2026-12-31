//! Read a live file, a file in a commit or a comparison of two versions into a plot, and read schematic sheet trees.
use super::board::{Item, Prim};
use super::fl;
use super::plotgen::{self, Read};
use super::schematic::{head, hops::Settings, sheet_prop};
use std::path::{Path, PathBuf};
use super::sexpr::{forms, parse, decode, Sx};

/// Hist.kind: 0 a live file, 1 a file in a commit, 2 a comparison
pub fn kind_of(p: &str) -> u8 { if p.starts_with("git\t") { 1 } else if p.starts_with("diff\n") { 2 } else { 0 } }
fn at<'p>(p: &'p str, sep: char, i: usize) -> &'p str { p.split(sep).nth(i).unwrap_or("") }
/// Hist.family: the live file a version or a comparison is of
pub fn family(p: &str) -> String {
    let abs = |q: &str| if kind_of(q) == 1 { at(q, '\t', 4).to_string() } else { q.to_string() };
    if kind_of(p) == 2 { abs(at(p, '\n', 2)) } else { abs(p) }
}
/// Hist.norm: a path inside a commit, "a/./b" and "a/x/../b" folded
fn norm(p: &str) -> String {
    let mut acc: Vec<&str> = vec![];
    for x in p.split('/') {
        if x.is_empty() || x == "." { continue }
        match acc.last() { Some(h) if x == ".." && *h != ".." => { acc.pop(); } _ => acc.push(x) }
    }
    acc.join("/")
}
/// Hist.git.obj: how `git show` names a file in a commit
fn git_obj(p: &str) -> String {
    let n = at(p, '\t', 3).chars().fold(0usize, |a, c| a.wrapping_mul(10).wrapping_add((c as u32).wrapping_sub(48) as usize));
    let rel: String = at(p, '\t', 4).chars().skip(n.saturating_add(1)).collect();
    format!("{}:{}", at(p, '\t', 2), norm(&rel))
}
/// Git.version: the bytes of a version the viewer names; empty when it cannot be read
pub fn version(path: &str) -> Vec<u8> { version_env(path, &[]) }
/// The same, with the hub's git settings. A commit word starting with "-" reads as nothing: to `git show` it is an option (--output writes a file).
pub fn version_env(path: &str, env: &[(&str, &str)]) -> Vec<u8> {
    if kind_of(path) != 1 { return crate::plat::read_file(path).unwrap_or_default() }
    let obj = git_obj(path);
    if obj.starts_with('-') { return vec![] }
    let o = crate::proc::std_cmd(crate::proc::Kind::Local, "git").arg(format!("--git-dir={}", at(path, '\t', 1))).arg("show").arg(obj).current_dir("/").envs(env.iter().copied())
        .stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
    match o { Ok(o) if o.status.success() => decode(&o.stdout).into_bytes(), _ => vec![] }
}

// Comparisons: core/hist's Hist.mark
const REMOVED: u32 = 26; const CHANGED: u32 = 27; const ADDED: u32 = 28;
fn on(layer: u32, suffix: &str, i: Item) -> Item {
    let prim = match i.prim { Prim::Tint { ps, .. } => Prim::Poly { ps, w: 0.0, fill: true }, p => p };
    Item { ink: 0, key: format!("{}{suffix}", i.key), sig: i.sig, layer, prim, info: i.info }
}
fn dim(mut i: Item) -> Item {
    if let Prim::Tint { alpha, .. } = &mut i.prim { *alpha /= 3 }
    if i.ink != 0 { i.ink = (i.ink & 0xffffff) | (((i.ink >> 24) / 3).max(1) << 24) }
    i
}
fn box_of(i: &Item) -> [f32; 4] {
    let mut b = [1000000.0f32, 1000000.0, -1000000.0, -1000000.0];
    if let Prim::Poly { ps, .. } = &i.prim { for q in ps { b = [fl::min(b[0], q.x), fl::min(b[1], q.y), fl::max(b[2], q.x), fl::max(b[3], q.y)] } }
    b
}
/// Mark.refill: a pour filled again, its extent the same, dims like what did not change
fn refill(o: &Item, n: &Item) -> bool {
    if !n.info.starts_with("zone") { return false }
    let (a, b) = (box_of(o), box_of(n));
    (0..4).all(|i| (a[i] - b[i]).abs() < 0.001)
}
/// Hist.mark: the comparison of an old version's items with a new one's
fn mark(mut os: Vec<Item>, mut ns: Vec<Item>) -> Vec<Item> {
    os.sort_by(|a, b| a.key.cmp(&b.key)); ns.sort_by(|a, b| a.key.cmp(&b.key));
    let (mut o, mut n) = (os.into_iter().peekable(), ns.into_iter().peekable());
    let mut out = Vec::new();
    loop {
        let c = match (o.peek(), n.peek()) { (None, None) => break, (None, _) => std::cmp::Ordering::Greater, (_, None) => std::cmp::Ordering::Less, (Some(a), Some(b)) => a.key.cmp(&b.key) };
        match c {
            std::cmp::Ordering::Greater => out.push(on(ADDED, "", n.next().unwrap())),
            std::cmp::Ordering::Less => out.push(on(REMOVED, "", o.next().unwrap())),
            std::cmp::Ordering::Equal => {
                let (a, b) = (o.next().unwrap(), n.next().unwrap());
                if a.sig == b.sig || refill(&a, &b) { out.push(dim(b)) } else { out.push(on(REMOVED, "~was", a)); out.push(on(CHANGED, "", b)) }
            }
        }
    }
    out
}
fn in_bits(bits: u32, l: u32) -> bool { bits & (1u32 << l.min(31)) != 0 }
/// Hist.mark.on: the comparison of two versions on some layers (0 every layer)
fn mark_on(bits: u32, os: Vec<Item>, ns: Vec<Item>) -> Vec<Item> {
    if bits == 0 { return mark(os, ns) }
    let (ko, _): (Vec<Item>, Vec<Item>) = os.into_iter().partition(|i| in_bits(bits, i.layer));
    let (kn, rest): (Vec<Item>, Vec<Item>) = ns.into_iter().partition(|i| in_bits(bits, i.layer));
    let mut m = mark(ko, kn);
    m.extend(rest.into_iter().map(dim));
    m
}
/// A root sheet's own project wins. Sub-sheets can be in a subdirectory
/// of the watched design. Never guess between multiple projects there.
pub fn schematic_project(sheet: &Path, root: Option<&Path>) -> Option<PathBuf> {
    let own = sheet.with_extension("kicad_pro");
    if own.is_file() && !own.is_symlink() { return Some(own) }
    for dir in sheet.ancestors().skip(1) {
        if dir != sheet.parent()? && !root.is_some_and(|r| dir.starts_with(r)) { break }
        let mut projects = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "kicad_pro") && !p.is_symlink() && p.is_file());
        if let Some(p) = projects.next() { return projects.next().is_none().then_some(p) }
    }
    None
}

pub(super) fn drawing(path: &str, root: Option<&Path>) -> Settings {
    if !path.ends_with(".kicad_sch") { return Settings::default() }
    let sheet = family(path);
    let project = schematic_project(Path::new(&sheet), root);
    let raw = if kind_of(path) == 1 {
        // Look up the companion at the same revision, even if it was removed.
        let p = project.unwrap_or_else(|| Path::new(&sheet).with_extension("kicad_pro"));
        version(&format!("{}{}", &path[..path.len()-sheet.len()], p.display()))
    } else {
        project.and_then(|p| crate::plat::read_file(p).ok()).unwrap_or_default()
    };
    Settings::from_project(&raw)
}

/// Pv.side: one side of a comparison: a file that is not there has no items; None for one still being written
fn side(kind: u32, path: &str, root: Option<&Path>) -> Option<Vec<Item>> {
    let b = version(path);
    if b.is_empty() { return Some(vec![]) }
    let fs = forms(&b)?;
    Some(if kind == 0 || kind == plotgen::NETCOLOR { plotgen::board_items(&fs) } else { plotgen::sch_items_with(&fs, drawing(path, root)) })
}
fn u32_read(s: &str) -> u32 { if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) { 0 } else { s.parse().unwrap_or(0) } }
/// A source path as a plot (kind 0 board, 1 schematic)
pub fn read(kind: u32, path: &str) -> Read { read_in(kind, path, None) }

/// The same, confining Gerber reads and companion-board lookups to `root` when known.
pub fn read_in(kind: u32, path: &str, root: Option<&std::path::Path>) -> Read {
    if kind_of(path) == 2 {
        let (a, b) = (side(kind, at(path, '\n', 1), root), side(kind, at(path, '\n', 2), root));
        let (Some(a), Some(b)) = (a, b) else { return Read::Half };
        let (mut p, t) = plotgen::items_plot_at(mark_on(u32_read(at(path, '\n', 3)), a, b), kind | plotgen::DIFF, &family(at(path, '\n', 2)));
        p.thick = 0;
        return Read::Plot(Box::new(p), t)
    }
    // a Gerber set (an mfg/ folder, or a Gerber or drill file) drawn on the board's layers (kicad/gerber)
    if kind == 0 && (path.starts_with(super::gerber::CMP) || (kind_of(path) == 0 && super::gerber::is_set_path(std::path::Path::new(path)))) { return super::gerber::plot_in(path, root) }
    let fixed = kind_of(path) != 0;
    let b = version(path);
    if b.is_empty() { return if fixed { Read::Fail(plotgen::UNREAD.into()) } else { plotgen::empty(path) } }
    // an Altium sheet's special strings resolve against its project and name (a version's: the live file's)
    plotgen::of_bytes_with(kind, &b, fixed, &family(path), drawing(path, root))
}

/// A board's content (SHA-256): all its normal plot depends on (not the net-colour one: that takes the project file's colours).
pub type Sum = [u8; 32];
pub fn is_live_board(path: &str) -> bool { kind_of(path) == 0 && path.ends_with(".kicad_pcb") }
/// `read` of a live board, unless its content is still `had`: then None, nothing parsed. The content is that of the very bytes read.
pub fn read_board(path: &str, had: Option<Sum>) -> (Option<Sum>, Option<Read>) {
    use sha2::{Digest, Sha256};
    let b = version(path);
    if b.is_empty() || super::altium_hook::is_cfb(&b) { return (None, Some(read(0, path))) }
    let sum: Sum = Sha256::digest(&b).into();
    if had == Some(sum) { return (had, None) }
    (Some(sum), Some(plotgen::of_bytes_at(0, &b, false, path)))
}

// A schematic's sheets: core/hier
pub struct Kids { pub file: String, pub sheets: Vec<(String, String)> }
/// Platform-independent absolute path check (Unix `/`, Windows drive `C:/`/`C:\`, UNC `//server/share`/`\\server\share`).
fn is_abs_any(p: &str) -> bool {
    let s = p.replace('\\', "/");
    s.starts_with('/') || (s.len() >= 3 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':' && s.as_bytes()[2] == b'/')
}

/// Hier.dir: the folder of a path, with its trailing slash ("" for a bare name)
fn dir(p: &str) -> &str { p.rfind(|c| c == '/' || c == '\\').map(|i| &p[..=i]).unwrap_or("") }

/// Normalize path separators to `/` and collapse `.` / `..`, preserving Unix `/`, Windows `C:/`, and UNC `//server/share/` prefixes.
fn clean_path(p: &str) -> String {
    let slashed = p.replace('\\', "/");
    let (prefix, rest) = if let Some(after) = slashed.strip_prefix("//") {
        // UNC: preserve //server/share as the immovable root prefix
        let mut parts = after.splitn(3, '/');
        let srv = parts.next().unwrap_or("");
        let shr = parts.next().unwrap_or("");
        if !srv.is_empty() && !shr.is_empty() {
            let lead = 2 + srv.len() + 1 + shr.len();
            if slashed.len() > lead {
                (&slashed[..=lead], &slashed[lead + 1..])
            } else {
                return format!("//{srv}/{shr}");
            }
        } else {
            ("//", after)
        }
    } else if let Some(r) = slashed.strip_prefix('/') {
        ("/", r)
    } else if slashed.len() >= 3 && slashed.as_bytes()[0].is_ascii_alphabetic() && slashed.as_bytes()[1] == b':' && slashed.as_bytes()[2] == b'/' {
        (&slashed[..3], &slashed[3..])
    } else {
        ("", slashed.as_str())
    };
    let mut stack: Vec<&str> = vec![];
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if !stack.is_empty() && stack.last() != Some(&"..") { stack.pop(); }
                else if prefix.is_empty() { stack.push(".."); }
            }
            s => stack.push(s),
        }
    }
    format!("{prefix}{}", stack.join("/"))
}
/// Normalized comparison key for schematic sheet paths across platforms (`/` vs `\` and `.`/`..`).
pub fn sheet_key(p: &str) -> String {
    if kind_of(p) != 0 { return p.to_string() }
    clean_path(p)
}
fn resolve(parent: &str, f: &str) -> String {
    let raw = if is_abs_any(f) { f.to_string() } else { format!("{}{f}", dir(parent)) };
    let file = clean_path(&raw);
    // Match project::abs for native Windows roots. The BOM and review
    // walkers use the path as the key for sheets already visited.
    if cfg!(windows) && parent.contains('\\') && !parent.contains('/') { file.replace('/', "\\") } else { file }
}
fn sheet_forms<'b>(fs: &'b Option<Vec<&'b [u8]>>) -> impl Iterator<Item = &'b [u8]> + 'b { fs.iter().flatten().copied().filter(|f| head(f) == b"sheet") }
pub fn kids(file: &str, b: &[u8]) -> Kids {
    if super::altium_hook::is_cfb(b) {
        // an Altium sheet: its sheet symbols name child .SchDoc files beside it
        let mut sheets: Vec<(String, String)> = super::altium_hook::sheets(b).into_iter().map(|(n, f)| (n, super::altium_hook::sheet_file(&resolve(file, &f.replace('\\', "/"))))).collect();
        // the project's top sheet also leads to its other top-level sheets (a flat design's sheets: no sheet symbol places them)
        if kind_of(file) == 0 {
            let rs = super::altium_hook::roots_for(file);
            if rs.first().map_or(false, |r| sheet_key(r).eq_ignore_ascii_case(&sheet_key(file))) {
                for r in &rs[1..] { sheets.push((r.rsplit(['/', '\\']).next().unwrap_or(r).trim_end_matches(".SchDoc").trim_end_matches(".schdoc").to_string(), r.clone())) }
            }
        }
        return Kids { file: file.to_string(), sheets }
    }
    sheet_kids(file, &forms(b))
}
fn sheet_kids(file: &str, fs: &Option<Vec<&[u8]>>) -> Kids {
    let sheets = sheet_forms(fs).map(|f| { let x = parse(f); (sheet_prop(&x, "Sheetname", "Sheet name").to_string(), resolve(file, sheet_prop(&x, "Sheetfile", "Sheet file"))) }).collect();
    Kids { file: file.to_string(), sheets }
}
fn boxes_line(key: &str, b: &[u8], fs: &Option<Vec<&[u8]>>) -> String {
    let mut v = vec![key.to_string()];
    if super::altium_hook::is_cfb(b) {
        for (x0, y0, x1, y1) in super::altium_hook::sheet_boxes(b) { v.push(format!("{} {} {} {}", fl::show(x0), fl::show(y0), fl::show(x1), fl::show(y1))) }
        return v.join("\t")
    }
    for f in sheet_forms(fs) {
        let x = parse(f);
        let (a, s) = (x.get("at"), x.get("size"));
        v.push(format!("{} {} {} {}", fl::show(a.f(0)), fl::show(a.f(1)), fl::show(a.f(0) + s.f(0)), fl::show(a.f(1) + s.f(1))));
    }
    v.join("\t")
}
fn page_of(p: &Sx) -> String { format!("{}={}", p.arg(0), p.attr("page")) }
fn uids_line(key: &str, fs: &Option<Vec<&[u8]>>) -> String {
    let mut v = vec![key.to_string()];
    for f in sheet_forms(fs) {
        let x = parse(f);
        let mut e = vec![x.attr("uuid").to_string()];
        for pr in x.get("instances").all("project") { e.extend(pr.all("path").map(page_of)) }
        v.push(e.join("|"));
    }
    v.join("\t")
}
/// Hier.top: the root file's own uuid and its sheet_instances pages
fn top(fs: &Option<Vec<&[u8]>>) -> String {
    let Some(fs) = fs else { return String::new() };
    let first = |n: &[u8]| fs.iter().copied().find(|f| head(f) == n);
    let mut v = vec![first(b"uuid").map(|f| parse(f).arg(0).to_string()).unwrap_or_default()];
    if let Some(f) = first(b"sheet_instances") { let x = parse(f); v.extend(x.all("path").map(page_of)) }
    v.join("|")
}
const MARK: &[u8] = b"(property \"Reference\" \"";
/// Hier.refs: each placed symbol's reference, found by a scan with no parse (a byte is a char, as the scan keeps it)
fn refs(b: &[u8]) -> Vec<String> {
    let (mut m, mut live, mut cur, mut out): (usize, bool, String, Vec<String>) = (0, false, String::new(), vec![]);
    for &c in b {
        if live {
            if c == 34 {
                if !cur.starts_with('#') && !cur.contains('?') && cur.bytes().any(|d| d.is_ascii_digit()) { out.push(std::mem::take(&mut cur)) } else { cur.clear() }
                live = false; m = 0;
            } else { cur.push(c as char) }
        } else if c == MARK[m] {
            if m + 1 == MARK.len() { live = true; m = 0; cur.clear() } else { m += 1 }
        } else { m = (c == 40) as usize }
    }
    out
}
fn refs_line(key: &str, b: &[u8]) -> String {
    let mut v = vec![key.to_string()];
    if super::altium_hook::is_cfb(b) { v.extend(super::altium_hook::refdes(b).into_iter().filter(|r| !r.contains('?') && r.bytes().any(|d| d.is_ascii_digit()))) } else { v.extend(refs(b)) }
    v.join("\t")
}
fn trim_end(s: &str) -> &str { s.trim_end_matches([' ', '\t', '\n', '\u{b}', '\u{c}', '\r']) }

#[derive(Debug, PartialEq)]
struct Row { depth: usize, name: String, file: String, lp: bool }
/// Hier.rows: the whole tree from the root file, pre-order, at most 4096 rows; a sheet that includes an ancestor is listed, marked, and never expanded. `tab` holds the newest entry last.
fn rows(tab: &[Kids], root: &str) -> Vec<Row> {
    struct Td { d: usize, n: String, f: String, above: Vec<String> }
    let mut st = vec![Td { d: 0, n: root.rsplit('/').next().unwrap_or(root).to_string(), f: root.to_string(), above: vec![] }];
    let mut out = vec![];
    while let Some(t) = st.pop() {
        if out.len() == 4096 { break }
        let tk = sheet_key(&t.f);
        let lp = t.above.iter().any(|a| sheet_key(a) == tk);
        if !lp {
            if let Some(k) = tab.iter().rev().find(|k| sheet_key(&k.file) == tk) {
                let mut above = t.above.clone(); above.push(t.f.clone());
                for (n, f) in k.sheets.iter().rev() { st.push(Td { d: t.d + 1, n: n.clone(), f: f.clone(), above: above.clone() }) }
            }
        }
        out.push(Row { depth: t.d, name: t.n, file: t.f, lp });
    }
    out
}
/// A schematic sheet tree
#[derive(Debug, PartialEq, Default)]
pub struct Tree { pub rows: String, pub boxes: String, pub ids: String, pub top: String, pub refs: String }
/// The files the root reaches, read one by one (a sheet that includes an ancestor is listed but never read twice, at most 64 files), and the rows from the root, pre-order
#[allow(dead_code)]
pub fn tree(root: &str) -> Tree { tree_in(root, "") }

/// Project-root-bounded version of `tree`: when `project_root` is non-empty and live files are being read,
/// refuses to traverse/read child sheets whose canonical path escapes `project_root`.
pub fn tree_in(root: &str, project_root: &str) -> Tree {
    let root_norm = if kind_of(root) == 0 { clean_path(root) } else { root.to_string() };
    let canon_root = (!project_root.is_empty() && kind_of(root) == 0)
        .then(|| std::fs::canonicalize(project_root).ok())
        .flatten();
    let allowed = |p: &str| -> bool {
        let Some(ref cr) = canon_root else { return true };
        if kind_of(p) != 0 { return true }
        std::fs::canonicalize(p).is_ok_and(|c| c.starts_with(cr))
    };
    let mut tab: Vec<Kids> = vec![]; // newest last
    let mut todo: Vec<String> = vec![root_norm.clone()];
    let mut meta = Vec::new();
    let mut root_page = String::new();
    for _ in 0..64 {
        if todo.is_empty() { break }
        let p = todo.remove(0);
        if !allowed(&p) { continue }
        let b = version(&p);
        // Cut each file once, then retain just the tree fields, not every sheet's bytes.
        let fs = forms(&b);
        if tab.is_empty() { root_page = top(&fs) }
        let k = if super::altium_hook::is_cfb(&b) { kids(&p, &b) } else { sheet_kids(&p, &fs) };
        let key = family(&p);
        meta.push([boxes_line(&key, &b, &fs), uids_line(&key, &fs), refs_line(&key, &b)]);
        let ss: Vec<String> = k.sheets.iter().map(|s| s.1.clone()).collect();
        tab.push(k);
        for f in ss {
            if !allowed(&f) { continue }
            let fk = sheet_key(&f);
            if !tab.iter().any(|k| sheet_key(&k.file) == fk) && !todo.iter().any(|t| sheet_key(t) == fk) { todo.push(f) }
        }
    }
    let lines = |column: usize| -> String {
        let mut o = String::new();
        for fields in meta.iter().rev() { o.push_str(&fields[column]); o.push('\n') } // Tree.boxes walks the table newest first
        trim_end(&o).to_string()
    };
    let rows: Vec<String> = rows(&tab, &root_norm).iter().map(|r| format!("{}\t{}\t{}\t{}", r.depth, if r.lp { "1" } else { "0" }, r.name, family(&r.file))).collect();
    Tree { rows: rows.join("\n"), boxes: lines(0), ids: lines(1), top: root_page, refs: lines(2) }
}
#[allow(dead_code)] // used by bp-plot via tree_json
fn quote(s: &str, o: &mut String) {
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""), '\\' => o.push_str("\\\\"), '\n' => o.push_str("\\n"), '\r' => o.push_str("\\r"), '\t' => o.push_str("\\t"),
            c if (c as u32) < 32 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
}
/// JSON output for bp-plot --tree
#[allow(dead_code)] // used by bp-plot
pub fn tree_json(t: &Tree) -> String {
    let mut o = String::from("{");
    for (i, (k, v)) in [("rows", &t.rows), ("boxes", &t.boxes), ("ids", &t.ids), ("top", &t.top), ("refs", &t.refs)].iter().enumerate() {
        if i > 0 { o.push(',') }
        quote(k, &mut o); o.push(':'); quote(v, &mut o);
    }
    o.push('}');
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::board::Pt;
    use std::sync::Arc;
    fn it(key: &str, sig: u32, layer: u32, info: &str, x: f32) -> Item { Item { ink: 0, key: key.into(), sig, layer, prim: Prim::Poly { ps: vec![Pt { x, y: 0.0 }, Pt { x: 10.0, y: 5.0 }], w: 0.0, fill: true }, info: Arc::from(info) } }
    #[test] fn comparison_dims_unchanged_ink_and_overrides_changed_ink() {
        let mut a = it("a", 1, 5, "text", 0.0);
        a.ink = 0xff123456;
        assert_eq!(mark(vec![a.clone()], vec![a.clone()])[0].ink, 0x55123456);
        let b = Item { sig: 2, ink: 0xff654321, ..a.clone() };
        let diff = mark(vec![a], vec![b]);
        assert_eq!(diff.iter().map(|i| (i.layer, i.ink)).collect::<Vec<_>>(), [(REMOVED, 0), (CHANGED, 0)]);
    }
    #[test] fn shared_sheet_cut_keeps_page_and_instance_ids_separate() {
        let b = br#"(kicad_sch (uuid root) (sheet_instances (path "/" (page "1")))
            (sheet (uuid child) (instances (project "P" (path "/root" (page "2"))))))"#;
        let fs = forms(b);
        assert_eq!(top(&fs), "root|/=1");
        assert_eq!(uids_line("s", &fs), "s\tchild|/root=2");
        let cut = forms(&b[..b.len()-1]);
        assert_eq!(top(&cut), "");
        assert_eq!(uids_line("s", &cut), "s");
    }
    // law hier_loop_listed_once: a sheet that includes an ancestor is listed once, marked, and never expanded
    #[test] fn hier_loop_listed_once() {
        let k = |f: &str, n: &str, g: &str| Kids { file: f.into(), sheets: vec![(n.into(), g.into())] };
        let r = rows(&[k("/p/b", "a", "/p/a"), k("/p/a", "b", "/p/b")], "/p/a");
        let row = |d, n: &str, f: &str, lp| Row { depth: d, name: n.into(), file: f.into(), lp };
        assert_eq!(r, [row(0, "a", "/p/a", false), row(1, "b", "/p/b", false), row(2, "a", "/p/a", true)]);
    }
    #[test] fn resolve_normalizes_parent_relative_and_windows_subsheet_paths() {
        assert_eq!(resolve("/proj/sub/a.kicad_sch", "../shared/power.kicad_sch"), "/proj/shared/power.kicad_sch");
        assert_eq!(resolve("/proj/main.kicad_sch", "./sub/io.kicad_sch"), "/proj/sub/io.kicad_sch");
        assert_eq!(resolve("/proj/main.kicad_sch", r"sub\io.kicad_sch"), "/proj/sub/io.kicad_sch");
        assert_eq!(resolve("/proj/main.kicad_sch", r"C:\other\io.kicad_sch"), "C:/other/io.kicad_sch");
        assert_eq!(clean_path(r"C:\proj\sub\..\shared\power.kicad_sch"), "C:/proj/shared/power.kicad_sch");
        assert_eq!(clean_path(r"\\server\share\a\..\..\b.kicad_sch"), "//server/share/b.kicad_sch");
        assert_eq!(sheet_key(r"C:\Proj\a.kicad_sch"), sheet_key("C:/Proj/sub/../a.kicad_sch"));
        assert_eq!(sheet_key(r"\\Server\Share\a.kicad_sch"), sheet_key("//Server/Share/a.kicad_sch"));
        assert_eq!(sheet_key("/proj/sub/../a.kicad_sch"), "/proj/a.kicad_sch");
        assert_ne!(sheet_key("C:/Proj/Power.kicad_sch"), sheet_key("C:/Proj/power.kicad_sch"));
    }
    #[test] fn tree_in_enforces_project_containment_and_reads_nested_sheets() {
        let outer = crate::plat::tmp::dir("plotread-bounded");
        let proj = outer.join("proj");
        std::fs::create_dir_all(proj.join("sub")).unwrap();
        std::fs::create_dir_all(proj.join("shared")).unwrap();
        std::fs::write(outer.join("secret.kicad_sch"), r#"(kicad_sch (sheet (at 1 1) (size 5 5) (property "Sheetname" "Leaked") (property "Sheetfile" "never.kicad_sch")))"#).unwrap();
        std::fs::write(proj.join("main.kicad_sch"), r#"(kicad_sch (sheet (at 10 20) (size 40 30) (uuid "s1") (property "Sheetname" "Power") (property "Sheetfile" "sub/power.kicad_sch")) (sheet (at 60 20) (size 20 20) (uuid "s3") (property "Sheetname" "Escape") (property "Sheetfile" "../secret.kicad_sch")))"#).unwrap();
        std::fs::write(proj.join("sub/power.kicad_sch"), r#"(kicad_sch (sheet (at 15 25) (size 20 15) (uuid "s2") (property "Sheetname" "Reg") (property "Sheetfile" "../shared/reg.kicad_sch")))"#).unwrap();
        std::fs::write(proj.join("shared/reg.kicad_sch"), "(kicad_sch)").unwrap();
        let t = tree_in(&proj.join("main.kicad_sch").to_string_lossy(), &proj.to_string_lossy());
        assert!(t.rows.contains("\tPower\t") && t.rows.contains("/sub/power.kicad_sch"), "rows: {}", t.rows);
        assert!(t.rows.contains("\tReg\t") && t.rows.contains("/shared/reg.kicad_sch") && !t.rows.contains(".."), "rows: {}", t.rows);
        assert!(!t.rows.contains("Leaked"), "escaped sheet outside project root must never be traversed: {}", t.rows);
        assert!(t.boxes.contains("10 20 50 50"), "boxes: {}", t.boxes);
        assert!(t.boxes.contains("15 25 35 40"), "boxes: {}", t.boxes);
        let _ = std::fs::remove_dir_all(&outer);
    }
}
