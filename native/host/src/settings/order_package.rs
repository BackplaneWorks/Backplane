//! The package of an order against itself and against the saved board, looked at when `order_quote` is called: the manufacturing review comes
//! before the export, so nothing it found says anything about these files.
use super::{order::{safe, BOARD_KINDS}, order_placed::board_of};
use serde_json::Value;
use std::path::{Path, PathBuf};

fn sv<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn num(v: &Value) -> Option<f64> { match v { Value::Number(n) => n.as_f64(), Value::String(s) => s.trim().parse().ok(), _ => None } }
/// The manifest's boards.
fn boards(m: &Value) -> impl Iterator<Item = &Value> { m["parts"].as_array().into_iter().flatten().filter(|p| BOARD_KINDS.contains(&sv(p, "kind"))) }
/// The saved board a part is made from, when its Gerbers carry that board's name (KiCad puts it first). None: the project has no such board,
/// or the files come from somewhere else (a panel's own board, another program), and then the board says nothing about them.
fn made_from(root: &Path, order: &Path, p: &Value) -> Option<PathBuf> {
    let pcb = board_of(root, order, p).ok()??; let stem = pcb.file_stem()?.to_string_lossy().into_owned();
    let g = p["files"]["gerbers"].as_str().filter(|g| safe(g))?;
    std::fs::read_dir(order.join(g)).ok()?.flatten().any(|e| e.file_name().to_string_lossy().strip_prefix(stem.as_str()).is_some_and(|r| r.starts_with(['-', '.']))).then_some(pcb)
}

/// The project files of the saved boards the order is made from, each once.
pub fn projects(root: &Path, order: &Path, m: &Value) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = boards(m).filter_map(|p| made_from(root, order, p)).map(|b| b.with_extension("kicad_pro")).collect(); v.sort(); v.dedup(); v
}
/// The line in the person's question about edits KiCad has not written yet; "" for none. An export reads the saved files.
pub fn unsaved_line(docs: &[String]) -> String {
    if docs.is_empty() { return String::new() }
    let more = if docs.len() > 3 { format!(" and {} more", docs.len() - 3) } else { String::new() };
    format!("KiCad has changes that are not saved ({}{more}). They are not in this package.", docs[..docs.len().min(3)].join(", "))
}

/// Numbers of the manifest that cannot be right, each with both numbers: more boards assembled than made, boards assembled from no list at
/// all, and another number of copper layers than the saved board has.
pub fn numbers(root: &Path, order: &Path, m: &Value) -> Vec<String> {
    let mut out = vec![];
    for p in boards(m) {
        let name = if sv(p, "name").is_empty() { "the board" } else { sv(p, "name") };
        let fit = num(&p["assemble"]).unwrap_or(0.0);
        if let Some(q) = num(&p["qty"]).filter(|q| fit > *q) { out.push(format!("{name}: assemble is {fit}, but qty is {q}: more boards cannot be assembled than are made")) }
        if fit > 0.0 && !p["files"]["bom"].is_string() && !p["files"]["positions"].is_string() { out.push(format!("{name}: assemble is {fit}, but its files name no parts list (bom) and no placement file (positions)")) }
        let Some(said) = num(&p["options"]["layers"]) else { continue };
        let has = made_from(root, order, p).and_then(|b| crate::plat::read_text(b).ok()).and_then(|t| num(&crate::fab::project::board_opts(&t)["layers"]));
        if let Some(has) = has.filter(|h| *h != said) { out.push(format!("{name}: options.layers is {said}, but the saved board has {has} copper layers")) }
    }
    out
}

#[cfg(test)]
#[path = "order_package_tests.rs"]
mod tests;
