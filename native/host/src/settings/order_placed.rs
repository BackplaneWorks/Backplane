//! An assembled order's placement file and parts list against the design's do-not-populate marks. The agent makes both files, so what they
//! must not name comes from the hub's own kicad-cli exports of the saved files.
//!
//! Stops the order: a do-not-populate part in either file; such a file that cannot be read; a part the schematic and the board mark
//! differently; a design whose marks could not be exported. Only informs: a part in the parts list with no position (soldered by hand), a
//! part placed on the board that the placement file leaves out. A part kept out by "exclude from position files" or "exclude from bill of
//! materials" is no finding. A bare board, a project with no KiCad board and one that marks no part are not looked at any further.
use super::order_view::{csv_col, csv_refs, csv_rows, REF_COLS};
use serde_json::Value;
use std::{collections::BTreeSet, path::{Path, PathBuf}, time::{Duration, Instant}};

/// The placement file's command in the Buy it skill (its SKILL.md holds these very words: a test compares them).
pub const POSITIONS: &str = "pcb export pos --format csv --units mm --side both --exclude-dnp";
const AGAIN: &str = "Export this board's files again into a new mfg/ folder (the placement file with --exclude-dnp, the parts list without these parts) and call order_quote with that folder";

#[derive(Debug, Default, PartialEq)]
pub struct Said { pub stops: Vec<String>, pub notes: Vec<String> }
type Refs = BTreeSet<String>;
/// What one board's design says: the parts its placement export names with --exclude-dnp, the board's do-not-populate parts and the ones it
/// has unmarked, its schematic's parts and those marked there. `sch` is None for a board without a schematic beside it.
struct Design { placed: Refs, marked: Refs, plain: Refs, sch: Option<(Refs, Refs)> }
/// How long one kicad-cli export may take. The first that takes longer ends the check: a hanging one is not waited for again.
#[cfg(not(test))] pub const LIMIT: Duration = Duration::from_secs(120);
#[cfg(test)] pub const LIMIT: Duration = Duration::from_secs(10);

fn sv<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn list<'a>(it: impl IntoIterator<Item = &'a String>) -> String {
    let v: Vec<&str> = it.into_iter().map(String::as_str).collect();
    if v.len() > 12 { format!("{} and {} more", v[..12].join(", "), v.len() - 12) } else { v.join(", ") }
}
/// The manifest's boards that come assembled (`assemble` above 0) with a placement file or a parts list.
fn assembled(m: &Value) -> Vec<&Value> {
    let some = |v: &Value| match v { Value::Bool(b) => *b, Value::Number(n) => n.as_f64().unwrap_or(0.0) > 0.0, Value::String(s) => !matches!(s.trim(), "" | "0"), _ => false };
    m["parts"].as_array().into_iter().flatten().filter(|p| some(&p["assemble"]) && (p["files"]["positions"].is_string() || p["files"]["bom"].is_string())).collect()
}
pub fn applies(m: &Value) -> bool { !assembled(m).is_empty() }

/// The board file a part of the manifest is made from: the project's only one; else the one its Gerbers are named after (KiCad puts the
/// board's name first), and of several of that name the one beside the part's fab file. None: the project has no KiCad board.
pub(super) fn board_of(root: &Path, order: &Path, p: &Value) -> Result<Option<PathBuf>, String> {
    let all: Vec<String> = crate::files::kicad::boards::pick(&crate::files::kicad::boards::find(root), "").into_iter().filter(|b| b.ends_with(".kicad_pcb")).collect();
    if all.len() < 2 { return Ok(all.first().map(|b| root.join(b))) }
    let split = |b: &str| { let (d, f) = b.rsplit_once('/').unwrap_or(("", b)); (d.to_string(), f.trim_end_matches(".kicad_pcb").to_string()) };
    let names: Vec<String> = p["files"]["gerbers"].as_str().filter(|g| super::order::safe(g)).and_then(|g| std::fs::read_dir(order.join(g)).ok())
        .map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    let named = |s: &str| names.iter().any(|n| n.strip_prefix(s).is_some_and(|r| r.starts_with(['-', '.'])));
    let long = all.iter().map(|b| split(b).1).filter(|s| named(s)).map(|s| s.len()).max();
    let mut hits: Vec<&String> = all.iter().filter(|b| { let s = split(b).1; named(&s) && Some(s.len()) == long }).collect();
    if hits.is_empty() { hits = all.iter().collect() }
    if hits.len() > 1 {
        let dirs: Vec<String> = super::fab::find_fab(root).into_iter().filter(|f| crate::plat::read_text(root.join(f)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|j| j["name"].is_string() && j["name"] == p["name"]))
            .map(|f| f.rsplit_once('/').map_or(String::new(), |x| x.0.to_string())).collect();
        hits.retain(|b| dirs.contains(&split(b).0));
    }
    match hits[..] { [b] => Ok(Some(root.join(b))), _ => Err(format!("{}: Backplane cannot tell which of the project's boards this is, so its do-not-populate parts could not be checked. Keep KiCad's own file names in its gerbers folder, or give its fab file the same name as in manifest.json, and call order_quote again", sv(p, "name"))) }
}
/// Whether a design's files may mark a part do-not-populate at all. "Maybe" costs an export, never an answer.
fn may_mark(pcb: &Path, sch: &Path) -> bool {
    let marks = |b: &[u8]| String::from_utf8_lossy(b).replace("(dnp no)", "").to_ascii_lowercase().contains("dnp");
    std::fs::read(pcb).map_or(true, |b| marks(&b)) || crate::files::kicad::bompanel::read_sheets(&sch.to_string_lossy()).iter().any(|s| marks(&s.text))
}
/// The references in a CSV's reference column, each with the row it is in (the header is row 1).
fn refs_in(text: &str) -> Result<Vec<(String, usize)>, String> {
    let rows = csv_rows(text).ok_or("a quote in it is never closed")?;
    let head = rows.first().ok_or("it is empty")?;
    let i = csv_col(head, &REF_COLS).ok_or("it has no Designator column")?;
    Ok(rows.iter().enumerate().skip(1).flat_map(|(n, r)| csv_refs(r.get(i).map_or("", String::as_str)).into_iter().map(move |x| (x, n + 1))).collect())
}
/// The parts in KiCad's XML netlist, and those marked do-not-populate: a `dnp` property without a value (a field somebody named "dnp" has one).
fn marks_in(xml: &str) -> (Refs, Refs) {
    let (mut every, mut off, mut at) = (Refs::new(), Refs::new(), String::new());
    for tag in xml.split('<').skip(1) {
        let tag = tag.split('>').next().unwrap_or("");
        if let Some(r) = tag.strip_prefix("comp ref=\"").and_then(|r| r.split('"').next()) {
            at = r.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&amp;", "&"); every.insert(at.clone());
        } else if tag.trim_end_matches(['/', ' ']) == "property name=\"dnp\"" && !at.is_empty() { off.insert(at.clone()); }
    }
    (every, off)
}
fn design(pcb: &Path, sch: &Path, export: &mut dyn FnMut(&[&str], &Path) -> Result<String, String>) -> Result<Design, String> {
    let set = |t: String| refs_in(&t).map(|v| v.into_iter().map(|x| x.0).collect::<Refs>());
    let with: Vec<&str> = POSITIONS.split(' ').collect(); let without: Vec<&str> = with.iter().copied().filter(|a| *a != "--exclude-dnp").collect();
    let (all, placed) = (set(export(&without, pcb)?)?, set(export(&with, pcb)?)?);
    // what the exports leave out both times, the footprints say: a part marked and also excluded from position files
    let on = crate::review::checks::usage(&String::from_utf8_lossy(&std::fs::read(pcb).map_err(|e| e.to_string())?)).parts;
    let mut marked: Refs = all.difference(&placed).cloned().collect(); marked.extend(on.iter().filter(|p| p.dnp).map(|p| p.reference.clone()));
    let plain = on.into_iter().map(|p| p.reference).chain(placed.iter().cloned()).filter(|r| !marked.contains(r)).collect();
    let sch = if !sch.is_file() { None } else {
        // the netlist, not the parts list: that leaves out every part excluded from it, marked or not (KiCad 10's --include-excluded-from-bom does nothing)
        let t = export(&["sch", "export", "netlist", "--format", "kicadxml"], sch)?;
        if !t.contains("<export") { return Err("the schematic's parts could not be read".into()) }
        let (every, off) = marks_in(&t);
        Some((every, off))
    };
    Ok(Design { placed, marked, plain, sch })
}
/// Od.placed: the order in `order` (its manifest `m`) against the project in `root`. `export` runs kicad-cli with these arguments on this
/// file and answers what it wrote.
pub fn check(root: &Path, order: &Path, m: &Value, export: &mut dyn FnMut(&[&str], &Path) -> Result<String, String>) -> Said {
    let mut out = Said::default();
    for p in assembled(m) {
        let name = sv(p, "name");
        let pcb = match board_of(root, order, p) { Ok(Some(b)) => b, Ok(None) => continue, Err(e) => { out.stops.push(e); continue } };
        let sch = pcb.with_extension("kicad_sch");
        if !may_mark(&pcb, &sch) { continue }
        let d = match design(&pcb, &sch, export) { Ok(d) => d, Err(e) => { out.stops.push(format!("{name}: its do-not-populate parts could not be read from the saved design ({e}), so the placement file and the parts list were not checked and nothing was sent")); continue } };
        let board = d.marked; let (every, marked) = d.sch.unwrap_or_default();
        let only_sch: Vec<&String> = marked.iter().filter(|r| d.plain.contains(*r)).collect();
        let only_board: Vec<&String> = board.iter().filter(|r| every.contains(*r) && !marked.contains(*r)).collect();
        if !only_sch.is_empty() || !only_board.is_empty() {
            let mut said = vec![];
            if !only_sch.is_empty() { said.push(format!("{} only in the schematic", list(only_sch))) }
            if !only_board.is_empty() { said.push(format!("{} only on the board", list(only_board))) }
            out.stops.push(format!("{name}: the schematic and the board disagree about do-not-populate: {}. Ask the person which is right; then the board is updated from the schematic (Update PCB from Schematic), saved, and its files exported again", said.join("; ")));
            continue
        }
        let off: Refs = board.union(&marked).cloned().collect();
        if off.is_empty() { continue }
        let mut read = |key: &str| -> Option<Refs> {
            let f = p["files"][key].as_str()?;
            if !super::order::safe(f) { return None }
            let got = std::fs::read(order.join(f)).map_err(|e| e.to_string()).and_then(|b| refs_in(&String::from_utf8_lossy(&b)));
            match got {
                Err(e) => { out.stops.push(format!("{f} could not be read: {e}. {AGAIN}")); None }
                Ok(v) => {
                    let bad: Vec<String> = off.iter().filter_map(|r| v.iter().find(|x| x.0 == *r).map(|x| format!("{r} (row {})", x.1))).collect();
                    if !bad.is_empty() { out.stops.push(format!("{f} names {}, marked do-not-populate in the design. {AGAIN}", list(&bad))) }
                    Some(v.into_iter().map(|x| x.0).collect())
                }
            }
        };
        let (pos, bom) = (read("positions"), read("bom"));
        if let Some(pos) = &pos {
            let missing: Vec<&String> = d.placed.difference(pos).collect();
            if !missing.is_empty() { out.notes.push(format!("{name}: on the board but not in the placement file: {}", list(missing))) }
            let hand: Vec<&String> = bom.iter().flatten().filter(|r| every.contains(*r) && !off.contains(*r) && !d.placed.contains(*r) && !pos.contains(*r)).collect();
            if !hand.is_empty() { out.notes.push(format!("{name}: in the parts list with no position (to be soldered by hand?): {}", list(hand))) }
        }
    }
    out
}
/// Runs it with nothing on its input and what it says on its error output in `said`; ended (this one only) when `limit` is over.
fn run(mut c: std::process::Command, said: &Path, limit: Duration) -> Result<(), String> {
    use std::process::Stdio;
    let err = std::fs::File::create(said).map_err(|e| e.to_string())?;
    let mut c = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(err).spawn().map_err(|e| format!("could not start kicad-cli: {e}"))?;
    let from = Instant::now();
    let ran = loop {
        match c.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if from.elapsed() < limit => std::thread::sleep(Duration::from_millis(10)),
            r => { let _ = c.kill(); let _ = c.wait(); return Err(r.err().map_or(format!("kicad-cli took longer than {} s", limit.as_secs()), |e| e.to_string())) }
        }
    };
    if ran.success() { return Ok(()) }
    let text = std::fs::read(said).unwrap_or_default();
    Err(String::from_utf8_lossy(&text).lines().last().unwrap_or("kicad-cli failed").to_string())
}
/// `check` with this hub's kicad-cli, its exports in a folder of their own under `home`, removed after.
pub fn check_with(cli: &str, limit: Duration, home: &Path, root: &Path, order: &Path, m: &Value) -> Said {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = home.join("cache").join("order").join(format!("{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let mut late: Option<String> = None;
    let said = check(root, order, m, &mut |args, file| {
        if let Some(e) = &late { return Err(e.clone()) }
        if cli.is_empty() { return Err("there is no kicad-cli to export with".into()) }
        if let Some(why) = crate::files::kicad::deeplayers::args_refused(cli, &[file]) { return Err(why) }
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        let out = tmp.join("out.csv"); let _ = std::fs::remove_file(&out);
        let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, cli); c.args(args).arg("-o").arg(&out).arg(file);
        let from = Instant::now(); run(c, &tmp.join("said.txt"), limit).inspect_err(|e| if from.elapsed() >= limit { late = Some(e.clone()) })?;
        std::fs::read_to_string(&out).map_err(|e| format!("kicad-cli wrote no file: {e}"))
    });
    let _ = std::fs::remove_dir_all(&tmp);
    said
}

#[cfg(test)]
#[path = "order_placed_tests.rs"]
pub(crate) mod tests;
