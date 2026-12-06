//! New KiCad files for `kicad_edit` (docs/kicad-edit.md, "New files"): `create` on a path that is not there writes a valid KiCad 10 root
//! schematic or board, and the project file beside it when the folder has none, so an agent's first file of a brand-new project is made
//! by the same call that fills it. A hierarchical sub-sheet's file is never made here: KiCad makes it when its sheet symbol is added
//! (`{add: [{sheet: ...}]}`, kedit.rs), and the paper and title block of one are set over the API (the helpers below give both forms).
//!
//! Nothing here overwrites: [`plan`] refuses a path that exists, and [`write_new`] opens every file with `create_new` (O_EXCL), so a file
//! that appeared in between is refused by the filesystem too, and what this call had written so far is taken back.
//!
//! The text is KiCad 10.0's file format (schematic 20260306, board 20260206): the oldest a KiCad 10 writes, read by every KiCad 10 and by
//! Backplane's own; the call's save then rewrites it in the running KiCad's format, as it does any file it edits.
use serde_json::{json, Value};

pub const SCH_VERSION: u32 = 20260306;
pub const PCB_VERSION: u32 = 20260206;
/// KiCad's page names as its files write them, and the API's name for each.
const PAPERS: &[(&str, &str)] = &[("A5", "PS_A5"), ("A4", "PS_A4"), ("A3", "PS_A3"), ("A2", "PS_A2"), ("A1", "PS_A1"), ("A0", "PS_A0"), ("A", "PS_ANSI_A"), ("B", "PS_ANSI_B"), ("C", "PS_ANSI_C"),
    ("D", "PS_ANSI_D"), ("E", "PS_ANSI_E"), ("GERBER", "PS_GERBER"), ("USLetter", "PS_US_LETTER"), ("USLegal", "PS_US_LEGAL"), ("USLedger", "PS_US_LEDGER")];
pub const PAPER_NAMES: &str = "A5, A4, A3, A2, A1, A0, A, B, C, D, E, USLetter, USLegal, USLedger, or [width, height] in mm";

/// A page as asked: `paper: "A3"` (any case; "letter", "legal", "ledger" and "tabloid" are the US sizes), `portrait: true`, or
/// `paper: [w, h]` in mm. None: nothing asked.
#[derive(Clone, Debug, PartialEq)]
pub enum Paper { Named(&'static str, &'static str, bool), User(f64, f64) }
pub fn paper(o: &Value) -> Result<Option<Paper>, String> {
    let portrait = o["portrait"].as_bool().unwrap_or(false);
    match &o["paper"] {
        Value::Null => if portrait { Ok(Some(Paper::Named("A4", "PS_A4", true))) } else { Ok(None) },
        Value::Array(a) => match (a.first().and_then(Value::as_f64), a.get(1).and_then(Value::as_f64)) {
            (Some(w), Some(h)) if a.len() == 2 && (25.0..=3000.0).contains(&w) && (25.0..=3000.0).contains(&h) => Ok(Some(Paper::User(w, h))),
            _ => Err(format!("paper as a size is [width, height] in mm, each 25 to 3000 ({PAPER_NAMES})")) },
        Value::String(s) => { let t = s.trim().to_ascii_lowercase().replace([' ', '_', '-'], "");
            let t = match t.as_str() { "letter" => "usletter", "legal" => "uslegal", "ledger" | "tabloid" => "usledger", x => x };
            PAPERS.iter().find(|(n, _)| n.to_ascii_lowercase() == t).map(|(n, e)| Some(Paper::Named(n, e, portrait))).ok_or(format!("no paper `{s}`: {PAPER_NAMES}")) }
        _ => Err(format!("paper is a name or a size: {PAPER_NAMES}")),
    }
}
impl Paper {
    /// What follows `paper` in a file: `"A3"`, `"A4" portrait`, `"User" 300 200`.
    pub fn sexpr(&self) -> String { match self { Paper::Named(n, _, p) => format!("\"{n}\"{}", if *p { " portrait" } else { "" }), Paper::User(w, h) => format!("\"User\" {} {}", num(*w), num(*h)) } }
    /// The API's PageSettings (SetPageSettings).
    pub fn settings(&self) -> Value { match self {
        Paper::Named(_, e, p) => json!({"page_size": e, "orientation": if *p { "PO_PORTRAIT" } else { "PO_LANDSCAPE" }}),
        Paper::User(w, h) => json!({"page_size": "PS_USER", "user_page_size": {"x_nm": ((w * 1e6).round() as i64).to_string(), "y_nm": ((h * 1e6).round() as i64).to_string()}, "orientation": "PO_LANDSCAPE"}) } }
}
/// A title block as asked: `title`, `date`, `rev`, `company`, `comments: [up to nine]`. None: nothing asked.
pub fn title(o: &Value) -> Result<Option<[String; 13]>, String> {
    let mut t: [String; 13] = Default::default(); let mut any = false;
    for (i, k) in ["title", "date", "rev", "company"].iter().enumerate() { match &o[*k] { Value::Null => {}, Value::String(s) => { t[i] = s.clone(); any = true }, _ => return Err(format!("{k} is text")) } }
    match &o["comments"] { Value::Null => {}
        Value::Array(a) if a.len() <= 9 && a.iter().all(Value::is_string) => for (i, c) in a.iter().enumerate() { t[4 + i] = c.as_str().unwrap_or("").into(); any = true },
        Value::String(s) => { t[4] = s.clone(); any = true }
        _ => return Err("comments is a list of up to nine texts".into()) }
    Ok(any.then_some(t))
}
/// The API's TitleBlockInfo (SetTitleBlockInfo).
pub fn title_info(t: &[String; 13]) -> Value {
    let mut m = json!({"title": t[0], "date": t[1], "revision": t[2], "company": t[3]});
    for i in 0..9 { if !t[4 + i].is_empty() { m[format!("comment{}", i + 1)] = json!(t[4 + i]) } }
    m
}
fn title_sexpr(t: &[String; 13]) -> String {
    let mut s = String::from("\t(title_block\n");
    for (i, k) in ["title", "date", "rev", "company"].iter().enumerate() { if !t[i].is_empty() { s += &format!("\t\t({k} {})\n", q(&t[i])) } }
    for i in 0..9 { if !t[4 + i].is_empty() { s += &format!("\t\t(comment {} {})\n", i + 1, q(&t[4 + i])) } }
    s + "\t)\n"
}
/// A quoted string of a KiCad file.
pub fn q(s: &str) -> String { format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "")) }
fn num(v: f64) -> String { let s = format!("{:.4}", v); s.trim_end_matches('0').trim_end_matches('.').to_string() }
/// A random KiCad id (a version 4 UUID).
pub fn uuid() -> String {
    let mut b = [0u8; 16]; let _ = crate::plat::fs::random(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40; b[8] = (b[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(b).to_string()
}

/// An empty root schematic: its page, its title block, page 1.
pub fn sch_text(id: &str, paper: Option<&Paper>, title: Option<&[String; 13]>) -> String {
    format!("(kicad_sch\n\t(version {SCH_VERSION})\n\t(generator \"eeschema\")\n\t(generator_version \"10.0\")\n\t(uuid {})\n\t(paper {})\n{}\t(lib_symbols)\n\t(sheet_instances\n\t\t(path \"/\"\n\t\t\t(page \"1\")\n\t\t)\n\t)\n\t(embedded_fonts no)\n)\n",
        q(id), paper.map_or("\"A4\"".to_string(), Paper::sexpr), title.map(title_sexpr).unwrap_or_default())
}
/// What a new board is, from `create`'s keys: `layers` (copper layers: 2, or an even count to 32), `thickness` (mm, 1.6), and
/// `size: [w, h]` for a rectangular outline on Edge.Cuts with its top left corner at `at` ([100, 100]).
#[derive(Clone, Debug, PartialEq)]
pub struct Board { pub copper: u32, pub thickness: f64, pub outline: Option<(f64, f64, f64, f64)> }
pub fn board(o: &Value) -> Result<Board, String> {
    let copper = match &o["layers"] { Value::Null => 2, v => v.as_u64().filter(|n| *n >= 2 && *n <= 32 && n % 2 == 0).ok_or("layers is the number of copper layers: 2, or an even number up to 32")? as u32 };
    let thickness = match &o["thickness"] { Value::Null => 1.6, v => v.as_f64().filter(|t| *t >= 0.1 && *t <= 10.0 && *t > copper as f64 * 0.035 + 0.02 + 0.02 * (copper - 1) as f64).ok_or("thickness is the board's in mm (0.1 to 10, and room for its copper)")? };
    let pt = |v: &Value, what: &str| -> Result<(f64, f64), String> { match (v[0].as_f64(), v[1].as_f64()) { (Some(x), Some(y)) if v.as_array().is_some_and(|a| a.len() == 2) => Ok((x, y)), _ => Err(format!("{what} in mm")) } };
    let outline = match &o["size"] { Value::Null => None, v => { let (w, h) = pt(v, "size is the board's [width, height]")?; if !(w > 0.0 && h > 0.0 && w <= 2000.0 && h <= 2000.0) { return Err("size is the board's [width, height] in mm, each up to 2000".into()) }
        let (x, y) = if o["at"].is_null() { (100.0, 100.0) } else { pt(&o["at"], "at is the outline's top left corner [x, y]")? }; Some((x, y, x + w, y + h)) } };
    Ok(Board { copper, thickness, outline })
}
/// An empty board: its copper layers and KiCad's technical layers, a stackup of that thickness (FR4, 35 um copper, prepreg outside and
/// cores between on four layers and more), and the outline when a size was given.
pub fn pcb_text(b: &Board, paper: Option<&Paper>, title: Option<&[String; 13]>, outline_id: &str) -> String {
    let inner = b.copper - 2;
    let mut layers = String::from("\t\t(0 \"F.Cu\" signal)\n");
    for i in 1..=inner { layers += &format!("\t\t({} \"In{i}.Cu\" signal)\n", 2 * i + 2) }
    layers += "\t\t(2 \"B.Cu\" signal)\n";
    for (n, name, user) in [(9, "F.Adhes", "F.Adhesive"), (11, "B.Adhes", "B.Adhesive"), (13, "F.Paste", ""), (15, "B.Paste", ""), (5, "F.SilkS", "F.Silkscreen"), (7, "B.SilkS", "B.Silkscreen"), (1, "F.Mask", ""), (3, "B.Mask", ""),
        (17, "Dwgs.User", "User.Drawings"), (19, "Cmts.User", "User.Comments"), (21, "Eco1.User", "User.Eco1"), (23, "Eco2.User", "User.Eco2"), (25, "Edge.Cuts", ""), (27, "Margin", ""), (31, "F.CrtYd", "F.Courtyard"), (29, "B.CrtYd", "B.Courtyard"), (35, "F.Fab", ""), (33, "B.Fab", "")] {
        layers += &if user.is_empty() { format!("\t\t({n} \"{name}\" user)\n") } else { format!("\t\t({n} \"{name}\" user \"{user}\")\n") } }
    // the dielectrics share what the copper and the two masks leave
    let gaps = b.copper - 1; let each = (b.thickness - b.copper as f64 * 0.035 - 0.02) / gaps as f64;
    let cu = |name: &str| format!("\t\t\t(layer \"{name}\"\n\t\t\t\t(type \"copper\")\n\t\t\t\t(thickness 0.035)\n\t\t\t)\n");
    let mut stack = String::from("\t\t\t(layer \"F.SilkS\"\n\t\t\t\t(type \"Top Silk Screen\")\n\t\t\t)\n\t\t\t(layer \"F.Paste\"\n\t\t\t\t(type \"Top Solder Paste\")\n\t\t\t)\n\t\t\t(layer \"F.Mask\"\n\t\t\t\t(type \"Top Solder Mask\")\n\t\t\t\t(thickness 0.01)\n\t\t\t)\n");
    stack += &cu("F.Cu");
    for i in 1..=gaps {
        let kind = if gaps == 1 || i % 2 == 0 { "core" } else { "prepreg" };
        stack += &format!("\t\t\t(layer \"dielectric {i}\"\n\t\t\t\t(type \"{kind}\")\n\t\t\t\t(thickness {})\n\t\t\t\t(material \"FR4\")\n\t\t\t\t(epsilon_r 4.5)\n\t\t\t\t(loss_tangent 0.02)\n\t\t\t)\n", num(each));
        stack += &cu(&if i == gaps { "B.Cu".to_string() } else { format!("In{i}.Cu") });
    }
    stack += "\t\t\t(layer \"B.Mask\"\n\t\t\t\t(type \"Bottom Solder Mask\")\n\t\t\t\t(thickness 0.01)\n\t\t\t)\n\t\t\t(layer \"B.Paste\"\n\t\t\t\t(type \"Bottom Solder Paste\")\n\t\t\t)\n\t\t\t(layer \"B.SilkS\"\n\t\t\t\t(type \"Bottom Silk Screen\")\n\t\t\t)\n\t\t\t(copper_finish \"None\")\n\t\t\t(dielectric_constraints no)\n";
    let edge = b.outline.map(|(x0, y0, x1, y1)| format!("\t(gr_rect\n\t\t(start {} {})\n\t\t(end {} {})\n\t\t(stroke\n\t\t\t(width 0.05)\n\t\t\t(type default)\n\t\t)\n\t\t(fill no)\n\t\t(layer \"Edge.Cuts\")\n\t\t(uuid {})\n\t)\n", num(x0), num(y0), num(x1), num(y1), q(outline_id))).unwrap_or_default();
    format!("(kicad_pcb\n\t(version {PCB_VERSION})\n\t(generator \"pcbnew\")\n\t(generator_version \"10.0\")\n\t(general\n\t\t(thickness {})\n\t\t(legacy_teardrops no)\n\t)\n\t(paper {})\n{}\t(layers\n{layers}\t)\n\t(setup\n\t\t(stackup\n{stack}\t\t)\n\t\t(pad_to_mask_clearance 0)\n\t\t(allow_soldermask_bridges_in_footprints no)\n\t)\n\t(net 0 \"\")\n{edge}\t(embedded_fonts no)\n)\n",
        num(b.thickness), paper.map_or("\"A4\"".to_string(), Paper::sexpr), title.map(title_sexpr).unwrap_or_default())
}
/// A new project file: its name, the root sheet when it starts with a schematic, and design rules a common two- or four-layer service
/// makes (0.15 mm track and clearance, 0.3 mm drill, a 0.2 mm Default class with 0.6/0.3 vias). KiCad fills in every other setting with
/// its own default when it loads the file, and writes them all at its first save.
pub fn pro_text(stem: &str, root: Option<&str>) -> String {
    let mut p = json!({
        "board": {"design_settings": {"rules": {"min_clearance": 0.15, "min_copper_edge_clearance": 0.3, "min_hole_clearance": 0.25, "min_hole_to_hole": 0.25,
            "min_through_hole_diameter": 0.3, "min_track_width": 0.15, "min_via_annular_width": 0.1, "min_via_diameter": 0.5}}},
        "meta": {"filename": format!("{stem}.kicad_pro"), "version": 3},
        "net_settings": {"classes": [{"name": "Default", "clearance": 0.2, "track_width": 0.2, "via_diameter": 0.6, "via_drill": 0.3, "diff_pair_width": 0.2, "diff_pair_gap": 0.25}], "meta": {"version": 4}},
    });
    if let Some(id) = root { p["sheets"] = json!([[id, "Root"]]) }
    serde_json::to_string_pretty(&p).unwrap_or_default() + "\n"
}

/// The sub-sheet way, said wherever a second schematic file is asked for in a project's folder.
pub fn sheet_way(root: &str) -> String {
    format!("a hierarchical sub-sheet is made by adding its sheet symbol to the schematic above it, and KiCad then writes its file: kicad_edit {{path: \"{root}\", ops: [{{add: [{{sheet: {{name: \"Power\", file: \"power.kicad_sch\", at: [50, 50], size: [40, 25], pins: [{{name: \"VIN\", side: \"left\", type: \"input\"}}]}}}}]}}, {{add: [...], sheet: \"Power\"}}]}}")
}
/// What `create` writes for `path` (a .kicad_sch or .kicad_pcb that is not there): the files and their text, the project file first.
/// `exists`: `path` is there. `pros`: the names (without .kicad_pro) of the project files in its folder.
/// `opts`: `create`'s own value: true, or {paper, portrait, title, date, rev, company, comments} and for a board {layers, thickness, size, at}.
pub fn plan(path: &str, opts: &Value, exists: bool, pros: &[String]) -> Result<Vec<(String, String)>, String> {
    let p = std::path::Path::new(path);
    let (Some(dir), Some(stem), ext) = (p.parent().map(|d| d.to_string_lossy().into_owned()), p.file_stem().map(|s| s.to_string_lossy().into_owned()), p.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default()) else { return Err("create needs the absolute path of the new .kicad_sch or .kicad_pcb".into()) };
    let board = match ext.as_str() { "kicad_pcb" => true, "kicad_sch" => false,
        "kicad_pro" => return Err("create makes a schematic (.kicad_sch) or a board (.kicad_pcb), and the project file (.kicad_pro) with the first of them: name one of those".into()),
        _ => return Err("create makes a schematic (.kicad_sch) or a board (.kicad_pcb): path must end in one of those".into()) };
    if stem.is_empty() || stem.starts_with('.') { return Err("the new file needs a name before its extension".into()) }
    let name = format!("{stem}.{ext}");
    if exists { return Err(format!("{name} already exists, and create never overwrites or empties a file: nothing was changed. To edit it, send the call without create; for a new design choose a name that is free")) }
    crate::files::fm::check_win_new_path(path)?;
    if !opts.is_boolean() && !opts.is_object() { return Err("create is true, or the new file's settings: {paper, portrait, title, date, rev, company, comments} and for a board {layers, thickness, size, at}".into()) }
    let known: &[&str] = if board { &["paper", "portrait", "title", "date", "rev", "company", "comments", "layers", "thickness", "size", "at"] } else { &["paper", "portrait", "title", "date", "rev", "company", "comments"] };
    if let Some(bad) = opts.as_object().into_iter().flatten().map(|(k, _)| k.as_str()).find(|k| !known.contains(k)) { return Err(format!("create has no `{bad}` for a {}: {}", if board { "board" } else { "schematic" }, known.join(", "))) }
    // one project to a folder: its board and its root schematic carry its name
    let mine = pros.iter().any(|s| *s == stem);
    if !mine { if let Some(other) = pros.first() {
        return Err(if board { format!("this folder holds the project {other}.kicad_pro, whose board is {other}.kicad_pcb: create that one, or put a new project in a folder of its own. Nothing was created") }
            else { format!("this folder holds the project {other}.kicad_pro, whose root schematic is {other}.kicad_sch, so {name} would be a sheet of it: {}. A new project goes in a folder of its own. Nothing was created", sheet_way(&format!("{dir}/{other}.kicad_sch"))) }) } }
    let (pp, tt) = (paper(opts)?, title(opts)?);
    let mut files = vec![]; let root = uuid();
    if !mine { files.push((format!("{dir}/{stem}.kicad_pro"), pro_text(&stem, (!board).then_some(root.as_str())))) }
    files.push((path.to_string(), if board { pcb_text(&self::board(opts)?, pp.as_ref(), tt.as_ref(), &uuid()) } else { sch_text(&root, pp.as_ref(), tt.as_ref()) }));
    Ok(files)
}
/// The project files' names in a folder (what [`plan`] is given); none for a folder that is not there.
pub fn pros_in(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".kicad_pro").map(str::to_string)).filter(|s| !s.is_empty()).collect();
    v.sort(); v
}
/// Write the planned files, none of which may exist: each is opened with `create_new`, so a file that is there (made since the plan) is
/// the filesystem's refusal, and the files this call wrote before it are removed again. Answers the paths written.
pub fn write_new(files: &[(String, String)]) -> Result<Vec<String>, String> {
    use std::io::Write;
    let mut done: Vec<String> = vec![];
    for (path, text) in files {
        let r = (|| { if let Some(d) = std::path::Path::new(path).parent() { std::fs::create_dir_all(d)? }
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?; f.write_all(text.as_bytes())?; f.sync_all() })();
        if let Err(e) = r {
            for d in &done { let _ = std::fs::remove_file(d); }
            let name = path.rsplit('/').next().unwrap_or(path);
            return Err(if e.kind() == std::io::ErrorKind::AlreadyExists { format!("{name} already exists, and create never overwrites a file: nothing was created") } else { format!("could not create {name}: {e}. Nothing was created") });
        }
        done.push(path.clone());
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::kicad::sexpr::{forms, parse};

    #[test] fn papers_and_title_blocks_in_both_forms() {
        assert_eq!(paper(&json!({})).unwrap(), None);
        assert_eq!(paper(&json!({"paper": "a3"})).unwrap().unwrap().sexpr(), "\"A3\"");
        assert_eq!(paper(&json!({"paper": "A4", "portrait": true})).unwrap().unwrap().sexpr(), "\"A4\" portrait");
        assert_eq!(paper(&json!({"paper": "US Letter"})).unwrap().unwrap().sexpr(), "\"USLetter\"");
        assert_eq!(paper(&json!({"paper": "tabloid"})).unwrap().unwrap().settings(), json!({"page_size": "PS_US_LEDGER", "orientation": "PO_LANDSCAPE"}));
        assert_eq!(paper(&json!({"paper": [300, 200.5]})).unwrap().unwrap().sexpr(), "\"User\" 300 200.5");
        assert_eq!(paper(&json!({"paper": [300, 200]})).unwrap().unwrap().settings()["user_page_size"], json!({"x_nm": "300000000", "y_nm": "200000000"}));
        assert!(paper(&json!({"paper": "A7"})).unwrap_err().contains("USLetter") && paper(&json!({"paper": [1, 2]})).is_err() && paper(&json!({"paper": 3})).is_err());
        assert_eq!(title(&json!({"paper": "A3"})).unwrap(), None);
        let t = title(&json!({"title": "Main \"board\"", "rev": "A", "comments": ["one", "", "three"]})).unwrap().unwrap();
        assert_eq!(title_info(&t), json!({"title": "Main \"board\"", "date": "", "revision": "A", "company": "", "comment1": "one", "comment3": "three"}));
        assert_eq!(title_sexpr(&t), "\t(title_block\n\t\t(title \"Main \\\"board\\\"\")\n\t\t(rev \"A\")\n\t\t(comment 1 \"one\")\n\t\t(comment 3 \"three\")\n\t)\n");
        assert!(title(&json!({"title": 3})).is_err() && title(&json!({"comments": vec!["a"; 10]})).is_err());
    }
    #[test] fn a_new_schematic_is_a_whole_kicad_10_file() {
        let t = title(&json!({"title": "Demo", "company": "Acme"})).unwrap(); let p = paper(&json!({"paper": "A3"})).unwrap();
        let s = sch_text("11111111-2222-4333-8444-555555555555", p.as_ref(), t.as_ref());
        let x = parse(s.as_bytes());
        assert_eq!((x.name(), x.get("version").arg(0), x.get("generator_version").arg(0), x.get("uuid").arg(0), x.get("paper").arg(0)), ("kicad_sch", "20260306", "10.0", "11111111-2222-4333-8444-555555555555", "A3"));
        assert_eq!((x.get("title_block").get("title").arg(0), x.get("title_block").get("company").arg(0), x.get("sheet_instances").get("path").arg(0), x.get("sheet_instances").get("path").get("page").arg(0)), ("Demo", "Acme", "/", "1"));
        assert!(forms(sch_text("i", None, None).as_bytes()).is_some() && sch_text("i", None, None).contains("(paper \"A4\")") && !sch_text("i", None, None).contains("title_block"));
        assert_eq!((s.matches('(').count(), s.ends_with(")\n")), (s.matches(')').count(), true));
    }
    #[test] fn a_new_board_has_its_layers_stackup_and_outline() {
        let b = board(&json!({})).unwrap(); assert_eq!(b, Board { copper: 2, thickness: 1.6, outline: None });
        let s = pcb_text(&b, None, None, "e");
        let x = parse(s.as_bytes());
        assert_eq!((x.name(), x.get("version").arg(0), x.get("general").get("thickness").arg(0), x.get("paper").arg(0)), ("kicad_pcb", "20260206", "1.6", "A4"));
        let names: Vec<&str> = x.get("layers").args().iter().map(|l| l.arg(0)).collect();
        assert_eq!((names.len(), names[0], names[1], names.contains(&"Edge.Cuts"), names.contains(&"F.CrtYd")), (20, "F.Cu", "B.Cu", true, true));
        let st: Vec<(&str, &str)> = x.get("setup").get("stackup").all("layer").map(|l| (l.arg(0), l.get("thickness").arg(0))).collect();
        assert_eq!(st[3..6], [("F.Cu", "0.035"), ("dielectric 1", "1.51"), ("B.Cu", "0.035")]);
        assert!(!s.contains("gr_rect") && s.matches('(').count() == s.matches(')').count());
        // four layers, 1.2 mm, an 80 x 50 outline: prepreg, core, prepreg; the thicknesses add up to the board's
        let b = board(&json!({"layers": 4, "thickness": 1.2, "size": [80, 50], "at": [20, 30]})).unwrap();
        let s = pcb_text(&b, paper(&json!({"paper": "A3"})).unwrap().as_ref(), title(&json!({"title": "T"})).unwrap().as_ref(), "edge-id");
        let x = parse(s.as_bytes());
        let ls: Vec<(&str, &str)> = x.get("layers").args().iter().take(4).map(|l| (l.name(), l.arg(0))).collect();
        assert_eq!(ls, [("0", "F.Cu"), ("4", "In1.Cu"), ("6", "In2.Cu"), ("2", "B.Cu")]);
        let st: Vec<(String, f64)> = x.get("setup").get("stackup").all("layer").map(|l| (format!("{} {}", l.arg(0), l.get("type").arg(0)), l.get("thickness").arg(0).parse().unwrap_or(0.0))).collect();
        assert_eq!(st.iter().map(|s| s.0.as_str()).filter(|n| n.starts_with("dielectric")).collect::<Vec<_>>(), ["dielectric 1 prepreg", "dielectric 2 core", "dielectric 3 prepreg"]);
        assert!((st.iter().map(|s| s.1).sum::<f64>() - 1.2).abs() < 1e-3, "{st:?}");
        let r = x.get("gr_rect"); assert_eq!((r.get("start").arg(0), r.get("start").arg(1), r.get("end").arg(0), r.get("end").arg(1), r.get("layer").arg(0), r.get("uuid").arg(0)), ("20", "30", "100", "80", "Edge.Cuts", "edge-id"));
        assert_eq!((x.get("paper").arg(0), x.get("title_block").get("title").arg(0)), ("A3", "T"));
        for bad in [json!({"layers": 3}), json!({"layers": 34}), json!({"thickness": 0.05}), json!({"layers": 32, "thickness": 0.5}), json!({"size": [0, 5]}), json!({"size": [10]}), json!({"size": [10, 10], "at": "x"})] { assert!(board(&bad).is_err(), "{bad}") }
    }
    #[test] fn the_plan_is_one_project_to_a_folder_and_never_an_existing_file() {
        // a brand-new project: the project file and the schematic, the project's root sheet being the schematic's own id
        let f = plan("/p/boards/main/main.kicad_sch", &json!({"paper": "A3", "title": "Main"}), false, &[]).unwrap();
        assert_eq!(f.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["/p/boards/main/main.kicad_pro", "/p/boards/main/main.kicad_sch"]);
        let pro: Value = serde_json::from_str(&f[0].1).unwrap(); let id = parse(f[1].1.as_bytes()).get("uuid").arg(0).to_string();
        assert_eq!((pro["meta"]["filename"].as_str(), pro["meta"]["version"].as_u64(), pro["sheets"][0][0].as_str(), pro["net_settings"]["classes"][0]["name"].as_str()), (Some("main.kicad_pro"), Some(3), Some(id.as_str()), Some("Default")));
        assert_eq!(id.len(), 36); assert_ne!(id, parse(plan("/p/a/a.kicad_sch", &json!(true), false, &[]).unwrap()[1].1.as_bytes()).get("uuid").arg(0));
        // the board of that project: its own file only
        let f = plan("/p/boards/main/main.kicad_pcb", &json!({"layers": 4}), false, &["main".into()]).unwrap();
        assert_eq!((f.len(), f[0].0.as_str(), f[0].1.contains("In2.Cu")), (1, "/p/boards/main/main.kicad_pcb", true));
        // a board first: a project with no root sheet yet
        let f = plan("/p/b/b.kicad_pcb", &json!(true), false, &[]).unwrap(); assert!(f.len() == 2 && serde_json::from_str::<Value>(&f[0].1).unwrap()["sheets"].is_null());
        // never an existing file, whatever else is asked
        let e = plan("/p/boards/main/main.kicad_sch", &json!(true), true, &["main".into()]).unwrap_err(); assert!(e.contains("already exists") && e.contains("never overwrites") && e.contains("without create"), "{e}");
        // a second schematic in a project's folder is a sheet of it: the way is said, nothing planned
        let e = plan("/p/boards/main/power.kicad_sch", &json!(true), false, &["main".into()]).unwrap_err(); assert!(e.contains("sheet symbol") && e.contains("/p/boards/main/main.kicad_sch") && e.contains("Nothing was created"), "{e}");
        assert!(plan("/p/boards/main/other.kicad_pcb", &json!(true), false, &["main".into()]).unwrap_err().contains("main.kicad_pcb"));
        for (path, opts) in [("/p/x.kicad_pro", json!(true)), ("/p/x.txt", json!(true)), ("/p/.kicad_sch", json!(true)), ("/p/x.kicad_sch", json!("yes")), ("/p/x.kicad_sch", json!({"layers": 4})), ("/p/x.kicad_pcb", json!({"colour": 1})), ("/p/x.kicad_sch", json!({"paper": "Z"}))] {
            assert!(plan(path, &opts, false, &[]).is_err(), "{path} {opts}") }
    }
    #[test] fn writing_never_overwrites_and_takes_back_a_half_made_project() {
        let dg = crate::plat::tmp::dir("knew"); let d = dg.to_path_buf(); let ds = d.to_string_lossy().into_owned();
        let files = plan(&format!("{ds}/deep/new/new.kicad_sch"), &json!(true), false, &pros_in(&d.join("deep/new"))).unwrap();
        assert_eq!(write_new(&files).unwrap().len(), 2);
        assert_eq!((pros_in(&d.join("deep/new")), std::fs::read_to_string(&files[1].0).unwrap() == files[1].1), (vec!["new".to_string()], true));
        // the same files again: refused by the filesystem, and both stay as they were
        std::fs::write(&files[1].0, "the person's work").unwrap();
        let e = write_new(&files).unwrap_err(); assert!(e.contains("already exists") && e.contains("never overwrites"), "{e}");
        assert_eq!(std::fs::read_to_string(&files[1].0).unwrap(), "the person's work");
        // a schematic that appeared after the plan: the project file written a moment before is removed again
        let other = vec![(format!("{ds}/two/two.kicad_pro"), "{}".to_string()), (format!("{ds}/two/two.kicad_sch"), "x".to_string())];
        std::fs::create_dir_all(d.join("two")).unwrap(); std::fs::write(&other[1].0, "theirs").unwrap();
        assert!(write_new(&other).is_err()); assert!(!std::path::Path::new(&other[0].0).exists()); assert_eq!(std::fs::read_to_string(&other[1].0).unwrap(), "theirs");
    }
    #[test] fn plan_refuses_windows_reserved_names_for_schematics_boards_and_folders() {
        for bad in [
            "/p/aux.kicad_sch",
            "/p/AUX.kicad_pcb",
            "/p/con.tar.kicad_sch",
            "/p/COM1.kicad_sch",
            "/p/lpt9.kicad_pcb",
            "/p/com0.kicad_sch",
            "/p/com\u{00B9}.kicad_sch",
            "/p/boards/aux/main.kicad_sch",
            "/p/boards/foo./main.kicad_sch",
        ] {
            let e = plan(bad, &json!(true), false, &[]).unwrap_err();
            assert!(e.contains("Windows"), "{bad} -> {e}");
        }
        for ok in ["/p/auxiliary.kicad_sch", "/p/console.kicad_pcb", "/p/com10.kicad_sch"] {
            assert!(plan(ok, &json!(true), false, &[]).is_ok(), "{ok}");
        }
    }
}
