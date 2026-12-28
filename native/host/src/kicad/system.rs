//! A project's multi-board systems: KiCad's multi-board schematics (`.kicad_mbsch`) and 3D assemblies (`.kicad_mbasm`),
//! and the boards they name. Read for lists only: the editor owns the files, and nothing here writes one.
use super::sexpr::{self, Sx};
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
    /// Files with parts that the editor does not know: it would leave them out of what it saves.
    pub newer: Vec<String> }

/// `rel` as a file in `base` names it: both kinds of slashes, absolute paths as they are, `..` taken out by its letters.
fn at(base: &Path, rel: &str) -> PathBuf {
    let rel = rel.trim();
    let rel = if cfg!(windows) { rel.to_owned() } else { rel.replace('\\', "/") };
    let p = if crate::plat::fs::is_abs(&rel) { PathBuf::from(&rel) } else { base.join(&rel) };
    let mut out = PathBuf::new();
    for c in p.components() { match c { Component::ParentDir => { out.pop(); } Component::CurDir => {} c => out.push(c) } }
    out
}
fn slashes(p: &Path) -> String { let s = p.to_string_lossy(); if cfg!(windows) { s.replace('\\', "/") } else { s.into_owned() } }
/// `p` from `root`, or whole when it is elsewhere.
fn shown(root: &Path, p: &Path) -> String { p.strip_prefix(root).map(slashes).unwrap_or_else(|_| slashes(p)) }
/// Whether `p` lies outside `root` once links are followed. A file that is not there is judged by its name.
fn outside(root: &Path, p: &Path) -> bool {
    if !p.starts_with(root) { return true }
    match (crate::plat::fs::canonicalize(root), crate::plat::fs::canonicalize(p)) { (Ok(r), Ok(p)) => !p.starts_with(r), _ => false }
}

/// The file's tree, when it is a finished one of `kind`.
fn read<T>(p: &Path, kind: &str, take: impl FnOnce(&Sx) -> T) -> Result<T, Unread> {
    let b = std::fs::read(p).map_err(|_| Unread::Closed)?;
    if sexpr::forms(&b).is_none() { return Err(Unread::Cut) }
    let x = sexpr::parse(&b);
    if x.name() == kind { Ok(take(&x)) } else { Err(Unread::Other) }
}

/// The lists the editor writes back, by the list they stand in. It rewrites the whole file, so what is not here would be gone after a save.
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
/// Whether the tree has a list the editor does not know. (An instance's `module` is a name, not the schematic's module: it holds no lists.)
fn newer(x: &Sx) -> bool {
    x.args().iter().any(|c| matches!(c, Sx::List(_)) && (!known(x.name()).contains(&c.name()) || newer(c)))
}

struct Sheet { newer: bool, title: String, asm: String, modules: Vec<[String; 4]> }
struct Assembly { newer: bool, title: String, sch: String, boards: Vec<[String; 3]> }
fn sheet(p: &Path) -> Result<Sheet, Unread> {
    read(p, "kicad_mbsch", |x| Sheet { newer: newer(x), title: x.attr("title").into(), asm: x.attr("assembly").into(),
        modules: x.all("module").map(|m| [m.arg(0), m.attr("title"), m.attr("pcb"), m.attr("project")].map(str::to_owned)).collect() })
}
fn assembly(p: &Path) -> Result<Assembly, Unread> {
    read(p, "kicad_mbasm", |x| Assembly { newer: newer(x), title: x.attr("name").into(), sch: x.attr("schematic").into(),
        boards: x.all("board_instance").map(|b| [b.arg(0), b.attr("module"), b.attr("pcb")].map(str::to_owned)).collect() })
}

fn member(root: &Path, base: &Path, id: &str, title: &str, pcb: &str, pro: &str) -> Member {
    // A module may name its project alone: the board beside it has the same name.
    let named = if pcb.trim().is_empty() { pro.strip_suffix(".kicad_pro").map(|s| format!("{s}.kicad_pcb")).unwrap_or_default() } else { pcb.to_owned() };
    let mut m = Member { id: id.into(), title: if title.is_empty() { id } else { title }.into(), path: named.clone(), missing: true, ..Default::default() };
    if named.trim().is_empty() { return m }
    let full = at(base, &named);
    let own = if pro.trim().is_empty() { full.with_extension("kicad_pro") } else { at(base, pro) };
    m.missing = !full.is_file();
    m.outside = outside(root, &full);
    m.full = slashes(&full);
    if own.is_file() { m.pro = slashes(&own) }
    m
}

fn stem(p: &str) -> String { Path::new(p).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() }

/// The systems made of `files` (from `found`): each schematic with the assembly it names, then assemblies no schematic names.
pub fn systems(root: &Path, files: &[String]) -> Vec<System> {
    let mut out: Vec<System> = vec![];
    let mut taken: Vec<PathBuf> = vec![];
    for f in files.iter().filter(|f| f.ends_with(".kicad_mbsch")) {
        let p = root.join(f);
        let base = p.parent().unwrap_or(root).to_path_buf();
        let mut s = System { title: stem(f), sch: f.clone(), ..Default::default() };
        match sheet(&p) {
            Err(why) => s.unread.push((f.clone(), why)),
            Ok(x) => {
                if x.newer { s.newer.push(f.clone()) }
                if !x.title.is_empty() { s.title = x.title }
                for [id, title, pcb, pro] in &x.modules { s.boards.push(member(root, &base, id, title, pcb, pro)) }
                if !x.asm.trim().is_empty() {
                    let a = at(&base, &x.asm);
                    s.asm = shown(root, &a);
                    s.asm_missing = !a.is_file();
                    if !s.asm_missing { join(root, &a, &mut s); taken.push(a) }
                }
            }
        }
        out.push(s);
    }
    for f in files.iter().filter(|f| f.ends_with(".kicad_mbasm")) {
        let p = root.join(f);
        if taken.contains(&at(root, f)) { continue }
        // An assembly can name its schematic when that one does not name it back.
        let named = assembly(&p).ok().filter(|a| !a.sch.trim().is_empty()).map(|a| shown(root, &at(p.parent().unwrap_or(root), &a.sch)));
        if let Some(s) = named.and_then(|n| out.iter_mut().find(|s| s.sch == n && s.asm.is_empty())) { s.asm = f.clone(); join(root, &p, s); continue }
        let mut s = System { title: stem(f), asm: f.clone(), ..Default::default() };
        join(root, &p, &mut s);
        out.push(s);
    }
    out.truncate(MOST); out
}

/// What the assembly at `p` adds to `s`: how often each board is placed, and boards that the schematic does not have.
fn join(root: &Path, p: &Path, s: &mut System) {
    let a = match assembly(p) { Ok(a) => a, Err(why) => { s.unread.push((shown(root, p), why)); return } };
    if a.newer { s.newer.push(shown(root, p)) }
    if s.sch.is_empty() && !a.title.is_empty() { s.title = a.title }
    let base = p.parent().unwrap_or(root);
    for [id, module, pcb] in &a.boards {
        let m = member(root, base, if module.is_empty() { id } else { module }, "", pcb, "");
        match s.boards.iter_mut().find(|b| if m.full.is_empty() || b.full.is_empty() { b.id == m.id } else { b.full == m.full }) {
            Some(b) => b.placed += 1,
            None => s.boards.push(Member { placed: 1, ..m }),
        }
    }
}

/// What the clients get of them: the files' names from the root, and for each board whether it can be opened.
pub fn wire(root: &Path, all: &[System]) -> serde_json::Value {
    use serde_json::json;
    // where the editor opens a system's own file from: "" for none, for one that is gone and for one outside the project's folder
    let file = |f: &str| { let p = at(root, f); if f.is_empty() || !p.is_file() || outside(root, &p) { String::new() } else { slashes(&p) } };
    json!(all.iter().map(|s| json!({"title": s.title, "sch": s.sch, "asm": s.asm, "sch_file": file(&s.sch), "asm_file": file(&s.asm), "asm_missing": s.asm_missing, "newer": s.newer,
        "unread": s.unread.iter().map(|(f, why)| json!({"file": f, "why": why.code()})).collect::<Vec<_>>(),
        "boards": s.boards.iter().map(|b| json!({"id": b.id, "title": b.title, "path": b.path, "full": b.full, "rel": if b.missing || b.outside { String::new() } else { shown(root, Path::new(&b.full)) }, "pro": b.pro, "placed": b.placed, "missing": b.missing, "outside": b.outside})).collect::<Vec<_>>()
    })).collect::<Vec<_>>())
}

/// What a board (or its schematic, the file beside it) that a system names may do: open, by its path from `root`, or not, and why.
pub fn openable(root: &Path, all: &[System], full: &str) -> Result<String, &'static str> {
    let board = full.strip_suffix(".kicad_sch").map(|s| format!("{s}.kicad_pcb")).unwrap_or_else(|| full.to_owned());
    let named = all.iter().flat_map(|s| &s.boards).find(|b| !b.full.is_empty() && b.full == board).ok_or("That board is not in this project's system any more.")?;
    let p = PathBuf::from(full);
    if !p.is_file() { return Err("That board's file is missing.") }
    if named.outside || outside(root, &p) { return Err("That board is outside this project's folder. Open its own project to see it.") }
    Ok(shown(root, &p))
}

/// Every system file under `root`, as the boards are found (kicad/boards.rs `find`): paths from it, in byte order.
pub fn found(root: &Path) -> Vec<String> {
    super::boards::files(root, &|n| n.ends_with(".kicad_mbsch") || n.ends_with(".kicad_mbasm"))
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir { let d = std::env::temp_dir().join(format!("bp-system-{name}-{}", std::process::id())); std::fs::create_dir_all(&d).unwrap(); Dir(crate::plat::fs::canonicalize(&d).unwrap()) }
        fn put(&self, rel: &str, text: &str) { let p = self.0.join(rel); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, text).unwrap() }
        fn systems(&self) -> Vec<System> { let root = self.0.join("p"); systems(&root, &found(&root)) }
    }
    impl Drop for Dir { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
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
        if !cfg!(windows) { assert_eq!((of("far").missing, of("far").outside, of("far").placed), (false, true, 0)); }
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
    #[test] fn a_file_with_parts_the_editor_does_not_know_is_told() {
        let d = Dir::new("newer");
        d.put("p/old.kicad_mbsch", SHEET); d.put("p/sys.kicad_mbasm", ASM);
        d.put("p/deep.kicad_mbsch", r#"(kicad_mbsch (module "m" (pcb "b.kicad_pcb") (entry "J1" (pin "1" "a" "b" passive 0 0) (lock yes))))"#);
        d.put("p/top.kicad_mbasm", r#"(kicad_mbasm (harness "h") (board_instance "b" (module "m") (pcb "b.kicad_pcb")))"#);
        d.put("p/all.kicad_mbasm", r#"(kicad_mbasm (version 1) (generator "g") (name "n") (board_instance "b" (module "m") (pcb "b.kicad_pcb") (fixed yes) (translation 0 0 0) (rotation 0 0 0)) (connector_mate "c" (from "a" "J1") (to "b" "J1") (standoff 1) (offset 0 0) (flip no) (rotate 0)))"#);
        let all = d.systems();
        let mut n: Vec<_> = all.iter().flat_map(|s| s.newer.clone()).collect(); n.sort();
        assert_eq!(n, ["deep.kicad_mbsch", "top.kicad_mbasm"]);
        assert!(all.iter().find(|s| s.sch == "deep.kicad_mbsch").is_some_and(|s| s.boards.len() == 1 && s.unread.is_empty()), "its boards are listed all the same");
    }
    #[cfg(unix)]
    #[test] fn a_link_out_of_the_project_counts_as_outside() {
        let d = Dir::new("link");
        d.put("p/s.kicad_mbsch", r#"(kicad_mbsch (module "m" (pcb "in/b.kicad_pcb")))"#); d.put("real/b.kicad_pcb", "");
        std::os::unix::fs::symlink(d.0.join("real"), d.0.join("p/in")).unwrap();
        let b = d.systems()[0].boards[0].clone();
        assert!(b.outside && !b.missing);
    }
}
