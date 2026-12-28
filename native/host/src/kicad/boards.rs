//! boards.list: the boards the viewer's picker offers.
//! Pure twin of rule until the rules process is wired; defs are named at each function. Law boards_list_offered.
use std::path::Path;

pub const MOST: usize = 24;

/// Project paths use the host separator, while picker entries always use slashes.
pub fn default_board(root: &str, pcb: &str) -> String {
    let root = root.replace('\\', "/");
    pcb.replace('\\', "/").strip_prefix(&format!("{}/", root.trim_end_matches('/'))).unwrap_or_default().to_owned()
}
/// Boards.copies on a folder's name
fn copies(d: &str) -> bool { super::project::copies(&d.to_lowercase()) }
/// Boards.copy: the path is inside a folder of copies (its file name is not a folder)
fn copy(p: &str) -> bool { let parts: Vec<&str> = p.split('/').collect(); parts[..parts.len() - 1].iter().any(|d| copies(d)) }
fn pcb(p: &str) -> bool { p.ends_with(".kicad_pcb") || alt(p, ".pcbdoc") }
/// an Altium file by its extension (any case)
fn alt(p: &str, ext: &str) -> bool { p.to_ascii_lowercase().ends_with(ext) }
/// Altium's own copies (its History/ backups, its __Previews/ and other __ folders): never a board of the project's. A KiCad file there still counts.
fn altium_backup(p: &str) -> bool { p.split('/').rev().skip(1).any(|d| d.eq_ignore_ascii_case("history") || d.starts_with("__")) }
fn dir(p: &str) -> &str { p.rsplit_once('/').map_or("", |x| x.0) }
/// an Altium board is its project's when a .PrjPcb is in its folder
fn owned(all: &[String], p: &str) -> bool { if alt(p, ".pcbdoc") { all.iter().any(|q| alt(q, ".prjpcb") && dir(q) == dir(p)) } else { all.contains(&pro(p)) } }
/// Boards.pro: the project file a board would have beside it
fn pro(p: &str) -> String { format!("{}.kicad_pro", &p[..p.len() - 10.min(p.len())]) }

/// Boards.real: a KiCad project's own boards (a project file beside them), outside folders of copies. Only these count as something to order: a repository holding
/// board files as test fixtures is no KiCad project, and offering it Buy it is what the person asked to be rid of (the picker below still shows them).
pub fn own(all: &[String]) -> Vec<String> { all.iter().filter(|p| pcb(p) && !copy(p) && owned(all, p)).cloned().collect() }

/// Boards.pick: all = the hub's list (boards and project files, from the folder); bd = the default board.
pub fn pick(all: &[String], bd: &str) -> Vec<String> {
    let real = own(all);
    let outside: Vec<String> = all.iter().filter(|p| pcb(p) && !copy(p)).cloned().collect();
    let pcbs: Vec<String> = all.iter().filter(|p| pcb(p)).cloned().collect();
    let chosen = if !real.is_empty() { real } else if !outside.is_empty() { outside } else { pcbs };
    let mut v: Vec<String> = if bd.is_empty() { chosen } else { std::iter::once(bd.to_string()).chain(chosen.into_iter().filter(|x| x != bd)).collect() };
    v.truncate(MOST); v
}

/// Od.boards: `find . -maxdepth 5` for *.kicad_pcb and *.kicad_pro (hidden folders, node_modules, ./extra and ./mfg pruned; `_autosave-*`
/// and `*backup*` files left out), LC_ALL=C sorted, 2000 at most, paths from the folder.
pub fn find(root: &Path) -> Vec<String> {
    files(root, &|name| name.ends_with(".kicad_pcb") || name.ends_with(".kicad_pro") || alt(name, ".pcbdoc") || alt(name, ".prjpcb"))
        .into_iter().filter(|p| !(alt(p, ".pcbdoc") || alt(p, ".prjpcb")) || !altium_backup(p)).collect()
}
/// The files whose names `want` takes, where `find` looks and in its order.
pub fn files(root: &Path, want: &dyn Fn(&str) -> bool) -> Vec<String> {
    fn walk(dir: &Path, rel: &str, depth: usize, want: &dyn Fn(&str) -> bool, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let Some(name) = e.file_name().to_str().map(str::to_string) else { continue };
            let Ok(ft) = e.file_type() else { continue };
            let p = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if ft.is_dir() { // a symlink to a folder is not -type d: find lists nothing for it
                if depth < 5 && !name.starts_with('.') && name != "node_modules" && p != "extra" && p != "mfg" && !crate::plat::tcc_protected_dir(&e.path()) { walk(&e.path(), &p, depth + 1, want, out) }
            } else if want(&name) && !name.starts_with("_autosave-") && !name.contains("backup") { out.push(p) }
        }
    }
    let mut v = vec![]; walk(root, "", 1, want, &mut v); v.sort(); v.truncate(2000); v
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn project_default_matches_picker_paths_on_both_platforms() {
        assert_eq!(default_board(r"C:\Design", r"C:\Design\boards\a.kicad_pcb"), "boards/a.kicad_pcb");
        assert_eq!(default_board("/Design/", "/Design/a.kicad_pcb"), "a.kicad_pcb");
        assert_eq!(default_board("/Design", "/Design2/a.kicad_pcb"), "");
    }
}
