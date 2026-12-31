//! A project's multi-board systems: KiCad's multi-board schematics (`.kicad_mbsch`) and 3D assemblies (`.kicad_mbasm`),
//! and the boards they name. Read for lists only: the editor owns the files, and nothing here writes one.
#[path = "../../../multiboard.rs"]
mod multiboard;
use multiboard::*;
use std::path::{Path, PathBuf};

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

/// A board's block on the multi-board schematic (mm), with its connectors in the file's order: the editor's places for them follow from it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Block { pub id: String, pub title: String, pub at: [f64; 2], pub size: [f64; 2], pub entries: Vec<(String, String, usize)> }
/// A connection between two blocks' connectors: `from` and `to` are (block, connector).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Link { pub id: String, pub label: String, pub kind: String, pub from: [String; 2], pub to: [String; 2], pub pins: Vec<[String; 3]> }

/// A schematic with its assembly, or one of the two alone. Paths from the project's root; `asm` may lie outside it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct System { pub title: String, pub sch: String, pub asm: String,
    /// The schematic names an assembly that is not there.
    pub asm_missing: bool,
    pub boards: Vec<Member>, pub unread: Vec<(String, Unread)>,
    /// Unreadable or unsafe at discovery. Never authorize these paths in wire.
    pub(crate) sch_unsafe: bool,
    pub(crate) asm_unsafe: bool,
    /// What the schematic draws.
    pub blocks: Vec<Block>, pub links: Vec<Link> }

fn inspect_inside(root: &Path, target: &Path) -> Inside { inspect_inside_with(root, None, target) }

/// Whether a non-empty untrusted path reference `rel` from `base` escapes `root` or is forbidden (UNC/device/NT/drive-relative/NUL).
fn ref_outside(root: &Path, real_root: Option<&Path>, base: &Path, rel: &str) -> bool {
    if rel.trim().is_empty() { return false }
    let Some(p) = at(base, rel) else { return true };
    matches!(inspect_inside_with(root, real_root, &p), Inside::Outside)
}

/// The file's tree, when it is a finished one of `kind`.
fn read<T>(p: &Path, kind: &str, take: impl FnOnce(&Node) -> T) -> Result<T, Unread> {
    let b = fs_read(p).map_err(|_| Unread::Closed)?;
    let text = std::str::from_utf8(&b).map_err(|_| Unread::Other)?;
    let x = tree(text).map_err(|e| match e { ParseError::Cut => Unread::Cut, ParseError::Other => Unread::Other })?;
    if x.name() == kind { Ok(take(&x)) } else { Err(Unread::Other) }
}

struct Sheet { title: String, asm: String, modules: Vec<[String; 5]>, blocks: Vec<Block>, links: Vec<Link> }
struct Assembly { title: String, sch: String, boards: Vec<[String; 3]> }
fn sheet(p: &Path) -> Result<Sheet, Unread> {
    read(p, "kicad_mbsch", |x| Sheet { title: x.attr("title").into(), asm: x.attr("assembly").into(),
        modules: x.all("module").map(|m| [m.arg(0), m.attr("title"), m.attr("pcb"), m.attr("project"), m.attr("schematic")].map(str::to_owned)).collect(),
        blocks: x.all("module").map(block).collect(), links: x.all("connection").map(link).collect() })
}
/// The two numbers of `x`'s list `name`, or what the editor takes when they are not there.
fn pair(x: &Node, name: &str, or: [f64; 2]) -> [f64; 2] {
    let k = x.all(name).next();
    [0, 1].map(|i| k.and_then(|k| k.arg(i).parse::<f64>().ok()).filter(|v| v.is_finite()).unwrap_or(or[i]))
}
fn block(m: &Node) -> Block {
    let title = if m.attr("title").is_empty() { m.arg(0) } else { m.attr("title") };
    Block { id: m.arg(0).into(), title: title.into(), at: pair(m, "at", [20.0, 20.0]), size: pair(m, "size", [70.0, 50.0]).map(|v| v.max(1.0)),
        entries: m.all("entry").map(|e| (e.arg(0).to_owned(), e.attr("value").to_owned(), e.all("pin").count())).collect() }
}
fn link(c: &Node) -> Link {
    let end = |name: &str| c.all(name).next().map(|k| [k.arg(0).to_owned(), k.arg(1).to_owned()]).unwrap_or_default();
    Link { id: c.arg(0).into(), label: c.attr("label").into(), kind: c.attr("type").into(), from: end("from"), to: end("to"),
        pins: c.all("pin_map").map(|p| [p.arg(0), p.arg(1), p.attr("system_net")].map(str::to_owned)).collect() }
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
        Inside::Missing | Inside::Unverified => {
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
                Inside::Missing | Inside::Unverified => {}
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
            Inside::Missing | Inside::Unverified | Inside::Outside => {
                s.sch_unsafe = true;
                s.unread.push((f.clone(), Unread::Closed));
                out.push(s);
                continue;
            }
        };
        match sheet(&real_p) {
            Err(why) => { s.sch_unsafe = true; s.unread.push((f.clone(), why)); }
            Ok(x) => {
                (s.blocks, s.links) = (x.blocks, x.links);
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
                                Inside::Missing | Inside::Unverified => { s.asm_missing = true; s.asm_unsafe = true; }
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
            Inside::Missing | Inside::Unverified | Inside::Outside => {
                let mut s = System { title: stem(f), asm: f.clone(), asm_unsafe: true, ..Default::default() };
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
    let a = match parsed { Ok(a) => a, Err(why) => { s.asm_unsafe = true; s.unread.push((shown(root, p), why)); return } };
    if s.sch.is_empty() && !a.title.is_empty() { s.title = a.title }
    let base = p.parent().unwrap_or(root);
    // A missing linked sheet blocks the assembly. Name the missing file in
    // the existing unread diagnostic, even when it was absent from discovery.
    if !a.sch.is_empty() {
        match at(base, &a.sch) {
            None => s.asm_unsafe = true,
            Some(path) => match inspect_inside_with(root, real_root, &path) {
                Inside::Outside => s.asm_unsafe = true,
                Inside::Missing | Inside::Unverified => {
                    s.asm_unsafe = true;
                    let name = shown(root, &path);
                    if !s.unread.iter().any(|(f, _)| f == &name) { s.unread.push((name, Unread::Closed)) }
                }
                Inside::File(_) => {}
            },
        }
    }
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
    // Discovery can be stale. Authorize the current file and any linked schematic
    // here, even if they were not in the original directory listing.
    let file = |f: &str, kind: &str, blocked: bool| {
        if blocked { return None }
        let p = at(root, f)?;
        checked_read(root, &p, kind).ok()?;
        Some(slashes(&p))
    };
    serde_json::Value::Array(all.iter().map(|s| {
        let mut item = json!({"title": s.title, "sch": s.sch, "asm": s.asm, "asm_missing": s.asm_missing,
            "blocks": s.blocks.iter().map(|b| json!({"id": b.id, "title": b.title, "at": b.at, "size": b.size, "entries": b.entries.iter().map(|(r, v, n)| json!({"ref": r, "value": v, "pins": n})).collect::<Vec<_>>()})).collect::<Vec<_>>(),
            "links": s.links.iter().map(|l| json!({"id": l.id, "label": l.label, "kind": l.kind, "from": l.from, "to": l.to, "pins": l.pins})).collect::<Vec<_>>(),
            "unread": s.unread.iter().map(|(f, why)| json!({"file": f, "why": why.code()})).collect::<Vec<_>>(),
            "boards": s.boards.iter().map(|b| json!({"id": b.id, "title": b.title, "path": b.path, "full": b.full, "rel": if b.missing || b.outside { String::new() } else { shown(root, Path::new(&b.full)) }, "pro": b.pro, "placed": b.placed, "missing": b.missing, "outside": b.outside})).collect::<Vec<_>>()
        });
        if let Some(p) = file(&s.sch, "kicad_mbsch", s.sch_unsafe) { item["sch_file"] = p.into() }
        if let Some(p) = file(&s.asm, "kicad_mbasm", s.asm_unsafe || s.sch_unsafe) {
            // the same for a page that asks by paths from the root, as the web's does
            item["asm_rel"] = shown(root, Path::new(&p)).into();
            item["asm_file"] = p.into();
        }
        item
    }).collect())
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
        Inside::Missing | Inside::Unverified => Err("That board's file is missing."),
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
    #[test] fn what_the_schematic_draws_goes_to_the_clients() {
        let d = Dir::new("draws");
        d.put("p/s.kicad_mbsch", r#"(kicad_mbsch (assembly "a/s.kicad_mbasm") (module "m" (title "Main") (at 15 20) (size 60 40) (entry "J1" (value "Hdr") (pin "1" "A" "GND" ground 0 0) (pin "2" "B" "SDA" passive 0 1)))
            (module "n") (connection "C" (label "BUS") (type cable) (from "m" "J1") (to "n" "J9") (pin_map "1" "2" (system_net "GND"))))"#);
        d.put("p/a/s.kicad_mbasm", &ASM.replace("sys.kicad_mbsch", "../s.kicad_mbsch"));
        let w = wire(&d.0.join("p"), &d.systems());
        assert_eq!(w[0]["asm_rel"], "a/s.kicad_mbasm");
        assert_eq!(w[0]["blocks"][0], serde_json::json!({"id": "m", "title": "Main", "at": [15.0, 20.0], "size": [60.0, 40.0], "entries": [{"ref": "J1", "value": "Hdr", "pins": 2}]}));
        assert_eq!((&w[0]["blocks"][1]["at"], &w[0]["blocks"][1]["size"]), (&serde_json::json!([20.0, 20.0]), &serde_json::json!([70.0, 50.0])), "the editor's own defaults");
        assert_eq!(w[0]["links"][0], serde_json::json!({"id": "C", "label": "BUS", "kind": "cable", "from": ["m", "J1"], "to": ["n", "J9"], "pins": [["1", "2", "GND"]]}));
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
    #[test] fn f020_only_verified_system_files_reach_the_editor() {
        let d = Dir::new("f020-parser");
        let root = d.0.join("p");
        for (kind, child, field) in [("kicad_mbasm", "board_instance", "asm_file"), ("kicad_mbsch", "module", "sch_file")] {
            let name = format!("sys.{kind}");
            let file = root.join(&name);
            let files = [name.clone()];
            let list = || systems(&root, &files);
            let clean = format!("# comment )\n({kind} ; (\n ({child} a (pcb \"board.kicad_pcb\"))) ; end");
            d.put("p/board.kicad_pcb", "(kicad_pcb)");
            d.put(&format!("p/{name}"), &clean);
            let ok = list();
            assert_eq!(wire(&root, &ok)[0][field], slashes(&file));
            assert_eq!(ok[0].boards[0].path, "board.kicad_pcb");
            for bad in rejected_samples(kind, child) {
                std::fs::write(&file, &bad).unwrap();
                let (w, probes) = trace_probes(|| wire(&root, &list()));
                assert!(w[0].get(field).is_none(), "{bad}");
                assert!(probes.iter().all(|p| p.starts_with(&root)), "{bad}: {probes:?}");
                assert!(wire(&root, &ok)[0].get(field).is_none(), "changed since discovery: {bad}");
            }
            for bytes in [b"\xff".as_slice(), format!("({kind}) ()").as_bytes()] {
                std::fs::write(&file, bytes).unwrap();
                let all = list();
                assert_eq!(all[0].unread, [(name.clone(), Unread::Other)]);
                assert!(wire(&root, &all)[0].get(field).is_none());
            }
            std::fs::write(&file, oversized(kind)).unwrap();
            let oversized = list();
            assert_eq!(oversized[0].unread, [(name.clone(), Unread::Closed)]);
            assert!(wire(&root, &oversized)[0].get(field).is_none());
            assert!(wire(&root, &ok)[0].get(field).is_none());
            std::fs::remove_file(&file).unwrap();
            let missing = list();
            assert_eq!(missing[0].unread, [(name.clone(), Unread::Closed)]);
            std::fs::write(&file, &clean).unwrap();
            assert!(wire(&root, &missing)[0].get(field).is_none(), "never authorized");
        }
    }

    #[test] fn f020_checks_linked_files_even_when_not_listed() {
        let d = Dir::new("f020-linked");
        let root = d.0.join("p");
        let asm = "sys.kicad_mbasm";
        let sch = "sys.kicad_mbsch";
        d.put("p/sys.kicad_mbasm", "(kicad_mbasm (schematic sys.kicad_mbsch))");
        let only = systems(&root, &[asm.into()]);
        assert!(only[0].asm_unsafe);
        assert_eq!(only[0].unread, [(sch.to_owned(), Unread::Closed)]);
        assert_eq!(wire(&root, &only)[0]["unread"][0]["file"], sch);
        assert!(wire(&root, &only)[0].get("asm_file").is_none());
        d.put("p/sys.kicad_mbsch", "(kicad_mbsch (assembly sys.kicad_mbasm))");
        let both = d.systems();
        let good = wire(&root, &both);
        assert_eq!(good[0]["sch_file"], slashes(&root.join(sch)));
        assert_eq!(good[0]["asm_file"], slashes(&root.join(asm)));
        d.put("p/sys.kicad_mbsch", "(kicad_mbsch) ()");
        assert!(wire(&root, &both)[0].get("asm_file").is_none());
        let unlisted = systems(&root, &[asm.into()]);
        assert!(wire(&root, &unlisted)[0].get("asm_file").is_none());
        d.put("p/sys.kicad_mbsch", "(kicad_mbsch (assembly sys.kicad_mbasm))");
        d.put("p/sys.kicad_mbasm", "(kicad_mbasm) ()");
        let named = systems(&root, &[sch.into()]);
        assert!(named[0].asm_unsafe);
        assert!(wire(&root, &named)[0].get("asm_file").is_none());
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
            assert!(item.get("asm_file").is_none(), "asm_file must be absent for {item}");
            if item["sch"] == "clean.kicad_mbsch" {
                assert!(!item["sch_file"].as_str().unwrap_or("").is_empty(), "clean schematic must stay openable");
            } else {
                assert!(item.get("sch_file").is_none(), "sch_file must be absent when file has unsafe/outside refs: {item}");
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
        assert!(evil_wire.get("sch_file").is_none());
        let safe_wire = w.as_array().unwrap().iter().find(|s| s["sch"] == "s.kicad_mbsch").unwrap();
        assert!(safe_wire.get("asm_file").is_none());
        assert!(safe_wire.get("sch_file").is_none(), "schematic referencing escaping symlink assembly must not expose sch_file");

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
