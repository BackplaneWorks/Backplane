//! Another tool's design brought into a new KiCad project for `kicad_edit {path, import}` (docs/kicad-edit.md, "Imported designs"):
//! JLC EDA / EasyEDA Std (`.json` exports, zipped backups) and Pro (`.epro`, `.epro2` (Pro v3), `.eprj`, zipped projects), and whatever
//! else KiCad's own importers read (Altium, Eagle, CADSTAR, ...). Nothing here parses or translates a design: KiCad's importers do, run
//! headless by `kicad-cli import`, which writes the project, its schematic, every board, and their symbol and footprint libraries.
//!
//! It never overwrites: the new project's folder must not be there yet, or be empty. kicad-cli writes into a hidden staging folder beside
//! it, and the staging folder becomes the project's folder by one rename once the import is whole; a failed import leaves nothing behind.
//!
//! One project to a folder, its board named like it: an EasyEDA Pro project keeps several boards, each written under its own name. The
//! one whose footprints carry the most of the schematic's references (the most footprints when that is even) takes the project's name,
//! with its rules file; the others stay beside it under their own names.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// What KiCad's own files are: never something to import.
const KICAD_EXT: &[&str] = &["kicad_pro", "kicad_sch", "kicad_pcb", "kicad_sym", "kicad_mod", "kicad_prl", "kicad_dru", "kicad_wks"];
/// JLC EDA / EasyEDA files that are a design (its libraries, `.elibz`, `.elibz2`, `.efoo`, are libraries: `lib_import`).
pub const JLC_EXT: &[&str] = &["epro", "epro2", "eprj", "eprj2", "epcb", "esch"];
/// The longest an import may take.
pub const IMPORT_SECS: u64 = 600;

/// Whether `path` names a file to bring in with `import`: a JLC EDA / EasyEDA project or export, or a zip of one.
pub fn importable(path: &str) -> bool {
    let ext = Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    JLC_EXT.contains(&ext.as_str()) || ext == "zip" || (ext == "json" && easyeda_json(path))
}
/// An EasyEDA Std export (`.json`): its document type and EasyEDA's own keys in the first few KB.
fn easyeda_json(path: &str) -> bool {
    use std::io::Read;
    let mut head = vec![0u8; 8192];
    let n = std::fs::File::open(path).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
    let t = String::from_utf8_lossy(&head[..n]);
    t.contains("\"docType\"") || t.contains("\"editorVersion\"") || (t.contains("\"head\"") && t.contains("\"canvas\""))
}

/// The import as asked: the source file, and the new project's folder and name.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan { pub source: PathBuf, pub dir: PathBuf, pub stem: String }
/// `path`: the new project's `.kicad_pro` (or its `.kicad_sch` or `.kicad_pcb`: the same project). `source`: the file to import.
/// `dir_state`: None when the folder is not there, Some(true) when it is there and empty, Some(false) when it holds anything.
pub fn plan(path: &str, source: &str, source_is_file: bool, dir_state: Option<bool>) -> Result<Plan, String> {
    let p = Path::new(path);
    let ext = p.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    if !matches!(ext.as_str(), "kicad_pro" | "kicad_sch" | "kicad_pcb") {
        return Err("import makes a new project: path is its .kicad_pro, e.g. \"<root>/boards/<name>/<name>.kicad_pro\"".into())
    }
    let (Some(dir), Some(stem)) = (p.parent(), p.file_stem().map(|s| s.to_string_lossy().into_owned())) else { return Err("path is the absolute path of the new project's .kicad_pro".into()) };
    if stem.is_empty() || stem.starts_with('.') { return Err("the new project needs a name before its extension".into()) }
    crate::files::fm::check_win_new_path(path)?;
    if !crate::plat::fs::is_abs(source) { return Err("import is the absolute path of the file to bring in (a JLC EDA / EasyEDA .epro, .epro2, .json export or .zip, or another tool's design KiCad imports)".into()) }
    let sx = Path::new(source).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if KICAD_EXT.contains(&sx.as_str()) { return Err(format!("{} is already a KiCad file: open or copy it, there is nothing to import", file_name(source))) }
    if !source_is_file { return Err(format!("{source} is not a file: import names the design file to bring in")) }
    match dir_state {
        Some(false) => return Err(format!("{} already holds files, and import never overwrites or mixes into a folder: nothing was imported. Give the new project a folder of its own (boards/<name>/)", dir.display())),
        _ => {}
    }
    Ok(Plan { source: source.into(), dir: dir.to_path_buf(), stem })
}
fn file_name(p: &str) -> &str { p.rsplit(['/', '\\']).next().unwrap_or(p) }

/// A folder's state for [`plan`].
pub fn dir_state(dir: &Path) -> Option<bool> {
    let rd = std::fs::read_dir(dir).ok()?;
    Some(rd.flatten().next().is_none())
}

/// The references of a KiCad file's symbols or footprints (`(property "Reference" "R1"`), power symbols (`#...`) left out.
fn references(text: &str) -> std::collections::HashSet<String> {
    let key = "(property \"Reference\" \"";
    text.match_indices(key).filter_map(|(i, _)| { let s = &text[i + key.len()..]; let e = s.find('"')?; Some(s[..e].to_string()) })
        .filter(|r| !r.is_empty() && !r.starts_with('#') && !r.ends_with('?')).collect()
}
/// The board that is the project's own among several: the most of the schematic's references, then the most footprints, then the name.
pub fn main_board(boards: &[(String, String)], sch_texts: &[String]) -> Option<String> {
    let sch: std::collections::HashSet<String> = sch_texts.iter().flat_map(|t| references(t)).collect();
    boards.iter().map(|(name, text)| { let refs = references(text); (refs.intersection(&sch).count(), text.matches("\n\t(footprint ").count(), name) })
        .max_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then_with(|| b.2.cmp(a.2))).map(|x| x.2.clone())
}

/// What the import made, read from the staging folder once kicad-cli is done; the main board renamed after the project.
/// Answers {schematic, board, other_boards, libraries} as file names.
pub fn settle(stage: &Path, stem: &str) -> Result<Value, String> {
    let names = |ext: &str| -> Vec<String> { let mut v: Vec<String> = std::fs::read_dir(stage).into_iter().flatten().flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(ext)).collect(); v.sort(); v };
    let pro = format!("{stem}.kicad_pro");
    if !stage.join(&pro).is_file() { return Err("kicad-cli made no project file".into()) }
    let schs = names(".kicad_sch"); let mut boards = names(".kicad_pcb");
    if schs.is_empty() && boards.is_empty() { return Err("kicad-cli made neither a schematic nor a board".into()) }
    let own = format!("{stem}.kicad_pcb");
    if !boards.is_empty() && !boards.contains(&own) {
        let texts: Vec<(String, String)> = boards.iter().map(|b| (b.clone(), std::fs::read_to_string(stage.join(b)).unwrap_or_default())).collect();
        let sch_texts: Vec<String> = schs.iter().filter_map(|s| std::fs::read_to_string(stage.join(s)).ok()).collect();
        if let Some(main) = main_board(&texts, &sch_texts) {
            let from = main.trim_end_matches(".kicad_pcb").to_string();
            crate::plat::fs::rename(stage.join(&main), stage.join(&own)).map_err(|e| format!("could not name the board {own}: {e}"))?;
            // the project's list of its boards (this KiCad's multi-board projects) names the board by its new name too
            let pro_path = stage.join(&pro);
            if let Ok(t) = std::fs::read_to_string(&pro_path) {
                let (a, b) = (serde_json::to_string(&main).unwrap_or_default(), serde_json::to_string(&own).unwrap_or_default());
                let raw = format!("\"{main}\"");
                let t2 = t.replace(&a, &b).replace(&raw, &b);
                if t2 != t { std::fs::write(&pro_path, t2).map_err(|e| format!("could not update {pro}: {e}"))? }
            }
            let dru = stage.join(format!("{from}.kicad_dru"));
            if dru.is_file() && !stage.join(format!("{stem}.kicad_dru")).exists() { let _ = crate::plat::fs::rename(dru, stage.join(format!("{stem}.kicad_dru"))); }
            boards = names(".kicad_pcb");
        }
    }
    // a sub-sheet named by a path back into the source's folder (kicad-cli import before Backplane_KiCad#54) is the file beside the root
    for sch in &schs { let f = stage.join(sch); if let Ok(t) = std::fs::read_to_string(&f) { let t2 = local_sheets(&t, stage); if t2 != t { std::fs::write(&f, t2).map_err(|e| format!("could not update {sch}: {e}"))? } } }
    // the importer's own backups of the library tables it wrote twice are not the design
    for b in ["fp-lib-table.bak", "sym-lib-table.bak"] { let _ = std::fs::remove_file(stage.join(b)); }
    let sch = format!("{stem}.kicad_sch");
    let libraries: Vec<String> = { let mut v: Vec<String> = std::fs::read_dir(stage).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".pretty") || n.ends_with(".kicad_sym")).collect(); v.sort(); v };
    Ok(json!({
        "schematic": if schs.contains(&sch) { json!(sch) } else { Value::Null },
        "sheets": schs.iter().filter(|s| **s != sch).collect::<Vec<_>>(),
        "board": if boards.contains(&own) { json!(own) } else { Value::Null },
        "other_boards": boards.iter().filter(|b| **b != own).collect::<Vec<_>>(),
        "libraries": libraries,
    }))
}
/// A schematic's sub-sheet file names that are paths (`../../upload/2_IO.kicad_sch`) made the bare name, when that file is in `dir`.
pub fn local_sheets(text: &str, dir: &Path) -> String {
    let key = "(property \"Sheetfile\" \"";
    let mut out = String::with_capacity(text.len()); let mut rest = text;
    while let Some(i) = rest.find(key) {
        let (head, tail) = rest.split_at(i + key.len()); out.push_str(head);
        let Some(e) = tail.find('"') else { rest = tail; break };
        let val = &tail[..e];
        let name = val.rsplit(['/', '\\']).next().unwrap_or(val);
        out.push_str(if name != val && !name.is_empty() && dir.join(name).is_file() { name } else { val });
        rest = &tail[e..];
    }
    out.push_str(rest); out
}
/// What kicad-cli said that is worth passing on: its notes about the design, without the progress lines.
pub fn notes(out: &str) -> Vec<String> {
    out.lines().map(|l| l.trim()).filter(|l| !l.is_empty())
        .map(|l| { // a wx log line starts with its time: "03:49:02 PM: Font ..."
            let t = l.splitn(2, ": ").collect::<Vec<_>>(); if t.len() == 2 && t[0].len() <= 11 && t[0].chars().next().is_some_and(|c| c.is_ascii_digit()) && t[0].contains(':') { t[1] } else { l } })
        .filter(|l| !(l.starts_with("Importing '") || l.starts_with("Successfully saved") || l.starts_with("Created project")))
        .map(str::to_string).take(30).collect()
}
/// The staging folder beside the new project's folder (same filesystem: one rename makes it the project's).
pub fn stage_of(dir: &Path) -> PathBuf {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    dir.with_file_name(format!(".{name}.import-{}", &super::knew::uuid()[..8]))
}
/// The staging folder made the project's: the folder must still be absent or empty (an empty one is replaced).
pub fn commit(stage: &Path, dir: &Path) -> Result<Vec<String>, String> {
    match dir_state(dir) {
        Some(false) => return Err(format!("{} gained files while the import ran: nothing was imported", dir.display())),
        Some(true) => { std::fs::remove_dir(dir).map_err(|e| format!("could not use {}: {e}", dir.display()))? }
        None => {}
    }
    crate::plat::fs::rename(stage, dir).map_err(|e| format!("could not move the imported project into {}: {e}", dir.display()))?;
    let mut v: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path().to_string_lossy().into_owned()).collect();
    v.sort(); Ok(v)
}

/// Run the whole import: kicad-cli into the staging folder, the board named, the folder moved into place. Answers the tool's result
/// ({imported, project, schematic, board, other_boards, sheets, libraries, created, notes}); on an error nothing is left behind.
pub async fn run(cli: &str, p: &Plan) -> Result<Value, String> {
    if cli.is_empty() { return Err("KiCad is not installed on this machine (no kicad-cli), so nothing can be imported".into()) }
    if let Some(parent) = p.dir.parent() { std::fs::create_dir_all(parent).map_err(|e| format!("could not make {}: {e}", parent.display()))? }
    let stage = stage_of(&p.dir);
    std::fs::create_dir(&stage).map_err(|e| format!("could not make the staging folder {}: {e}", stage.display()))?;
    struct Gone(PathBuf, bool);
    impl Drop for Gone { fn drop(&mut self) { if !self.1 { let _ = std::fs::remove_dir_all(&self.0); } } }
    let mut gone = Gone(stage.clone(), false);
    let out_stem = stage.join(&p.stem).to_string_lossy().into_owned();
    let argv: Vec<String> = [cli, "import", "-o", &out_stem, &p.source.to_string_lossy()].iter().map(|s| s.to_string()).collect();
    let mut cmd = super::checkrun::low_priority(&argv);
    cmd.kill_on_drop(true).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let o = tokio::time::timeout(std::time::Duration::from_secs(IMPORT_SECS), cmd.output()).await
        .map_err(|_| format!("the import took longer than {IMPORT_SECS} s and was stopped: nothing was imported"))?
        .map_err(|e| format!("could not start kicad-cli: {e}"))?;
    let said = format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    if !o.status.success() {
        let why: Vec<&str> = said.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let why = why[why.len().saturating_sub(4)..].join(" / ");
        return Err(format!("KiCad could not import {} (kicad-cli import exit {}): {why}. Nothing was imported", file_name(&p.source.to_string_lossy()), o.status.code().unwrap_or(-1)))
    }
    let stage2 = stage.clone(); let stem = p.stem.clone();
    let mut v = tokio::task::spawn_blocking(move || settle(&stage2, &stem)).await.map_err(|e| e.to_string())?.map_err(|e| format!("{e}. Nothing was imported"))?;
    let (stage2, dir) = (stage.clone(), p.dir.clone());
    let created = tokio::task::spawn_blocking(move || commit(&stage2, &dir)).await.map_err(|e| e.to_string())??;
    gone.1 = true;
    let dir = p.dir.to_string_lossy().into_owned();
    let abs = |v: &Value| -> Value { match v { Value::String(s) => json!(format!("{dir}/{s}")), Value::Array(a) => Value::Array(a.iter().map(|x| json!(format!("{dir}/{}", x.as_str().unwrap_or("")))).collect()), x => x.clone() } };
    for k in ["schematic", "board", "other_boards", "sheets"] { v[k] = abs(&v[k]) }
    v["imported"] = json!(p.source.to_string_lossy());
    v["project"] = json!(format!("{dir}/{}.kicad_pro", p.stem));
    v["created"] = json!(created.len());
    let n = notes(&said); if !n.is_empty() { v["notes"] = json!(n) }
    Ok(v)
}

/// A kicad-cli ERC or DRC report (JSON) said as counts: {errors, warnings} and for a board the unconnected items and parity findings.
pub fn check_counts(r: &Value) -> Value {
    let mut all: Vec<&Value> = r["sheets"].as_array().into_iter().flatten().flat_map(|s| s["violations"].as_array().into_iter().flatten()).collect();
    all.extend(r["violations"].as_array().into_iter().flatten());
    let sev = |s: &str| all.iter().filter(|x| x["severity"].as_str() == Some(s)).count();
    let mut v = json!({"errors": sev("error"), "warnings": sev("warning")});
    if r.get("unconnected_items").is_some() { v["unconnected"] = json!(r["unconnected_items"].as_array().map_or(0, Vec::len)) }
    if r.get("schematic_parity").is_some() { v["parity"] = json!(r["schematic_parity"].as_array().map_or(0, Vec::len)) }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test] fn what_is_importable() {
        let d = crate::plat::tmp::dir("kimport-ext"); let ds = d.to_string_lossy().into_owned();
        for n in ["a.epro", "b.EPRO2", "c.eprj", "d.zip"] { assert!(importable(&format!("{ds}/{n}")), "{n}") }
        std::fs::write(d.join("std.json"), r#"{"head":{"docType":"3","editorVersion":"6.5.29"},"canvas":"CA~1000"}"#).unwrap();
        std::fs::write(d.join("pkg.json"), r#"{"name":"x","version":"1.0.0"}"#).unwrap();
        assert!(importable(&format!("{ds}/std.json")) && !importable(&format!("{ds}/pkg.json")) && !importable(&format!("{ds}/x.kicad_pcb")) && !importable(&format!("{ds}/x.elibz2")));
    }
    #[test] fn the_plan_is_a_new_folder_and_never_a_kicad_file() {
        let p = plan("/p/boards/watch/watch.kicad_pro", "/in/x.epro", true, None).unwrap();
        assert_eq!(p, Plan { source: "/in/x.epro".into(), dir: "/p/boards/watch".into(), stem: "watch".into() });
        assert_eq!(plan("/p/boards/watch/watch.kicad_sch", "/in/x.epro", true, Some(true)).unwrap().stem, "watch");
        let e = plan("/p/boards/watch/watch.kicad_pro", "/in/x.epro", true, Some(false)).unwrap_err(); assert!(e.contains("never overwrites") && e.contains("nothing was imported"), "{e}");
        assert!(plan("/p/boards/watch/watch.kicad_pro", "/in/x.kicad_pcb", true, None).unwrap_err().contains("already a KiCad file"));
        assert!(plan("/p/boards/watch/watch.kicad_pro", "/in/missing.epro", false, None).unwrap_err().contains("not a file"));
        assert!(plan("/p/boards/watch/watch.kicad_pro", "rel.epro", true, None).is_err());
        assert!(plan("/p/boards/watch", "/in/x.epro", true, None).unwrap_err().contains(".kicad_pro"));
        assert!(plan("/p/boards/aux/aux.kicad_pro", "/in/x.epro", true, None).unwrap_err().contains("Windows"));
    }
    #[test] fn the_board_with_the_schematics_parts_is_the_projects() {
        let fp = |r: &str| format!("\n\t(footprint \"L:F\"\n\t\t(property \"Reference\" \"{r}\"\n");
        let sch = vec!["(property \"Reference\" \"R1\"\n(property \"Reference\" \"#PWR01\"\n(property \"Reference\" \"U1\"\n".to_string()];
        let boards = vec![("outline.kicad_pcb".to_string(), String::new()), ("panel.kicad_pcb".to_string(), [fp("X1"), fp("X2"), fp("X3")].concat()), ("main.kicad_pcb".to_string(), [fp("R1"), fp("U1")].concat())];
        assert_eq!(main_board(&boards, &sch).as_deref(), Some("main.kicad_pcb"));
        // no schematic: the most footprints; even: the first name
        assert_eq!(main_board(&boards, &[]).as_deref(), Some("panel.kicad_pcb"));
        assert_eq!(main_board(&[("b.kicad_pcb".into(), String::new()), ("a.kicad_pcb".into(), String::new())], &[]).as_deref(), Some("a.kicad_pcb"));
        assert_eq!(main_board(&[], &sch), None);
    }
    #[test] fn settling_names_the_board_after_the_project_and_moves_it_into_place() {
        let d = crate::plat::tmp::dir("kimport-settle"); let stage = d.join(".w.import-1"); std::fs::create_dir_all(stage.join("PCB1-import-fps.pretty")).unwrap();
        for (n, t) in [("w.kicad_pro", "{\n  \"boards\": [[\"a\", \"PCB1.kicad_pcb\"], [\"b\", \"Shape.kicad_pcb\"]]\n}"), ("w.kicad_sch", "(kicad_sch\n(property \"Reference\" \"R1\"\n(property \"Sheetfile\" \"../../up/2_IO.kicad_sch\"\n"), ("2_IO.kicad_sch", "(kicad_sch)"), ("Shape.kicad_pcb", "(kicad_pcb)"),
            ("PCB1.kicad_pcb", "(kicad_pcb\n\t(footprint \"x\"\n\t\t(property \"Reference\" \"R1\"\n"), ("PCB1.kicad_dru", "(version 1)"), ("fp-lib-table", "x"), ("fp-lib-table.bak", "x"), ("w-import-syms.kicad_sym", "x")] {
            std::fs::write(stage.join(n), t).unwrap() }
        let v = settle(&stage, "w").unwrap();
        assert_eq!(v, json!({"schematic": "w.kicad_sch", "sheets": ["2_IO.kicad_sch"], "board": "w.kicad_pcb", "other_boards": ["Shape.kicad_pcb"], "libraries": ["PCB1-import-fps.pretty", "w-import-syms.kicad_sym"]}));
        assert_eq!(std::fs::read_to_string(stage.join("w.kicad_pro")).unwrap(), "{\n  \"boards\": [[\"a\", \"w.kicad_pcb\"], [\"b\", \"Shape.kicad_pcb\"]]\n}");
        assert!(std::fs::read_to_string(stage.join("w.kicad_sch")).unwrap().contains("(property \"Sheetfile\" \"2_IO.kicad_sch\""));
        assert!(stage.join("w.kicad_dru").is_file() && !stage.join("PCB1.kicad_pcb").exists() && !stage.join("fp-lib-table.bak").exists());
        // the folder: made empty meanwhile is taken; holding a file is refused and the person's file stays
        let dir = d.join("w"); std::fs::create_dir(&dir).unwrap();
        let created = commit(&stage, &dir).unwrap(); assert!(created.iter().any(|c| Path::new(c) == dir.join("w.kicad_pcb")) && !stage.exists(), "created={created:?}");
        let s2 = d.join(".v.import-2"); std::fs::create_dir(&s2).unwrap(); let dir2 = d.join("v"); std::fs::create_dir(&dir2).unwrap(); std::fs::write(dir2.join("mine.txt"), "mine").unwrap();
        assert!(commit(&s2, &dir2).is_err()); assert_eq!(std::fs::read_to_string(dir2.join("mine.txt")).unwrap(), "mine");
        // nothing made: refused
        let s3 = d.join(".u.import-3"); std::fs::create_dir(&s3).unwrap(); assert!(settle(&s3, "u").is_err());
    }
    #[test] fn sheet_paths_into_the_source_folder_become_the_file_beside_the_root() {
        let d = crate::plat::tmp::dir("kimport-sheets"); std::fs::write(d.join("2_IO.kicad_sch"), "x").unwrap();
        let t = "(sheet\n(property \"Sheetname\" \"IO\")\n(property \"Sheetfile\" \"../../../tmp/up/2_IO.kicad_sch\")\n)(property \"Sheetfile\" \"sub/gone.kicad_sch\")(property \"Sheetfile\" \"2_IO.kicad_sch\")";
        assert_eq!(local_sheets(t, &d), "(sheet\n(property \"Sheetname\" \"IO\")\n(property \"Sheetfile\" \"2_IO.kicad_sch\")\n)(property \"Sheetfile\" \"sub/gone.kicad_sch\")(property \"Sheetfile\" \"2_IO.kicad_sch\")");
        assert_eq!(local_sheets("no sheets", &d), "no sheets");
    }
    #[test] fn check_reports_are_counted() {
        let erc = json!({"sheets": [{"violations": [{"severity": "error"}, {"severity": "warning"}]}, {"violations": [{"severity": "error"}]}]});
        assert_eq!(check_counts(&erc), json!({"errors": 2, "warnings": 1}));
        let drc = json!({"violations": [{"severity": "warning"}], "unconnected_items": [{}, {}], "schematic_parity": []});
        assert_eq!(check_counts(&drc), json!({"errors": 0, "warnings": 1, "unconnected": 2, "parity": 0}));
    }
    #[test] fn notes_drop_progress_and_times() {
        let out = "Importing 'a.json' using EasyEDA / JLCEDA Std format...\n03:49:02 PM: Font 'Arial' not found; substituting 'Liberation Sans Regular'.\nImported footprint 'CAP 0603' has 18 differing placed versions; each is kept as its own library item.\nSuccessfully saved imported board to 'x'\nCreated project 'y'\n";
        assert_eq!(notes(out), ["Font 'Arial' not found; substituting 'Liberation Sans Regular'.", "Imported footprint 'CAP 0603' has 18 differing placed versions; each is kept as its own library item."]);
    }
}
