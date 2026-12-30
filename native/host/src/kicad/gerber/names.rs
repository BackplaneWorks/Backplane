//! Which files and folders are fab output (Gerbers, drills, job files), and a project's newest set: by name and listing only, no reading,
//! so the presenter and the Files tab can ask (kicad/gerber reads them).
use std::path::{Path, PathBuf};

/// The fab output files by name: Gerbers (KiCad's .gbr and the Protel extensions), drills, the job file.
pub fn is_gerber(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let ext = n.rsplit_once('.').map_or("", |x| x.1);
    matches!(ext, "gbr" | "ger" | "pho" | "art" | "gtl" | "gbl" | "gts" | "gbs" | "gto" | "gbo" | "gtp" | "gbp" | "gta" | "gba" | "gm1" | "gm2" | "gm" | "gko" | "gml" | "gtv")
        || (ext.len() >= 2 && ext.starts_with('g') && ext[1..].bytes().all(|c| c.is_ascii_digit()))
        || (ext.len() >= 3 && ext.starts_with("gl") && ext[2..].bytes().all(|c| c.is_ascii_digit()))
}
pub fn is_drill(name: &str) -> bool { let n = name.to_ascii_lowercase(); n.ends_with(".drl") || n.ends_with(".xln") || n.ends_with(".exc") || n.ends_with(".drd") }
pub fn is_job(name: &str) -> bool { name.to_ascii_lowercase().ends_with(".gbrjob") }
pub fn is_fab_file(name: &str) -> bool { is_gerber(name) || is_drill(name) || is_job(name) }

/// Canonicalise `p` only if it resolves inside `canon_root` (skips symlinks escaping the project root).
pub fn canon_in(p: &Path, canon_root: &Path) -> Option<PathBuf> {
    let c = crate::plat::fs::canonicalize(p).ok()?;
    c.starts_with(canon_root).then_some(c)
}

/// The files of a set: a folder's fab files (and its subfolders', two deep: mfg/gerbers/), a job file's folder's, or the one file.
/// Every directory and file read must canonicalise inside `root` (or inside the set's own canonical folder when `root` is `None`).
/// Returns canonical paths so callers open the verified target directly.
pub fn set_files_in(path: &Path, root: Option<&Path>) -> Vec<PathBuf> {
    set_listing(path, root).0
}

fn set_listing(path: &Path, root: Option<&Path>) -> (Vec<PathBuf>, Option<std::time::SystemTime>) {
    let bound = match root {
        Some(r) => match crate::plat::fs::canonicalize(r) { Ok(c) => c, Err(_) => return Default::default() },
        None => {
            let base = if path.is_file() { path.parent().unwrap_or(path) } else { path };
            match crate::plat::fs::canonicalize(base) { Ok(c) => c, Err(_) => return Default::default() }
        }
    };
    let Some(canon_path) = canon_in(path, &bound) else { return Default::default() };
    let Ok(meta) = canon_path.metadata() else { return Default::default() };
    if meta.is_file() {
        let n = canon_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        return if is_job(&n) { canon_path.parent().map(|d| set_listing(d, Some(&bound))).unwrap_or_default() } else { (vec![canon_path], meta.modified().ok()) }
    }
    let mut out = vec![];
    let mut newest = None;
    fn walk(d: &Path, depth: u32, bound: &Path, out: &mut Vec<PathBuf>, newest: &mut Option<std::time::SystemTime>) {
        let Some(cd) = canon_in(d, bound) else { return };
        let Ok(rd) = std::fs::read_dir(&cd) else { return };
        let mut es: Vec<_> = rd.flatten().collect();
        es.sort_by_key(|e| e.file_name());
        for e in es {
            let p = e.path(); let n = e.file_name().to_string_lossy().into_owned();
            let Some(cp) = canon_in(&p, bound) else { continue };
            let Ok(meta) = cp.metadata() else { continue };
            if meta.is_dir() { if depth > 0 && !n.starts_with('.') { walk(&cp, depth - 1, bound, out, newest) } } else if meta.is_file() && is_fab_file(&n) {
                if is_gerber(&n) || is_drill(&n) { *newest = (*newest).max(meta.modified().ok()); }
                out.push(cp);
            }
            if out.len() >= 200 { return }
        }
    }
    walk(&canon_path, 2, &bound, &mut out, &mut newest);
    (out, newest)
}

/// Whether a path is a Gerber set this reader draws: a fab file, or a folder holding some (directly).
pub fn is_set_path(p: &Path) -> bool {
    if p.is_dir() { return std::fs::read_dir(p).map_or(false, |rd| rd.flatten().any(|e| { let n = e.file_name().to_string_lossy().into_owned(); is_gerber(&n) || is_drill(&n) })) }
    p.file_name().map_or(false, |n| is_fab_file(&n.to_string_lossy()))
}
/// Fast presence check: whether a project has at least one eligible Gerber set inside its canonical root (stops at the first match).
pub fn has_gerbers(root: &Path) -> bool {
    let Ok(canon_root) = crate::plat::fs::canonicalize(root) else { return false };
    fn walk(d: &Path, depth: u32, canon_root: &Path) -> bool {
        let Some(cd) = canon_in(d, canon_root) else { return false };
        let Ok(rd) = std::fs::read_dir(&cd) else { return false };
        for e in rd.flatten() {
            let p = e.path(); let n = e.file_name().to_string_lossy().into_owned();
            let Some(cp) = canon_in(&p, canon_root) else { continue };
            if cp.is_dir() { if depth > 0 && !n.starts_with('.') && walk(&cp, depth - 1, canon_root) { return true } }
            else if is_gerber(&n) || is_drill(&n) { return true }
        }
        false
    }
    ["mfg", "gerbers", "gerber"].iter().any(|top| walk(&canon_root.join(top), 3, &canon_root))
}
/// A project's Gerbers: the folder under `<root>/mfg` (three deep) or `<root>/gerbers` holding fab files inside the canonical root, the one written last.
/// Returns the path spelled under `root` (keeping watch keys consistent when `root` itself is a symlink) after verifying canonical containment.
pub fn default_set(root: &Path) -> Option<PathBuf> {
    newest_set(root).map(|(rel, _)| root.join(rel))
}

/// Project-relative set and newest fabrication file modification time in that set.
pub fn newest_set(root: &Path) -> Option<(PathBuf, std::time::SystemTime)> {
    let canon_root = crate::plat::fs::canonicalize(root).ok()?;
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    fn walk(d: &Path, depth: u32, canon_root: &Path, best: &mut Option<(std::time::SystemTime, PathBuf)>) {
        let Some(cd) = canon_in(d, canon_root) else { return };
        let Ok(rd) = std::fs::read_dir(&cd) else { return };
        let mut newest: Option<std::time::SystemTime> = None;
        for e in rd.flatten() {
            let p = e.path(); let n = e.file_name().to_string_lossy().into_owned();
            let Some(cp) = canon_in(&p, canon_root) else { continue };
            if cp.is_dir() { if depth > 0 && !n.starts_with('.') { walk(&cp, depth - 1, canon_root, best) } }
            else if is_gerber(&n) || is_drill(&n) { if let Ok(t) = std::fs::metadata(&cp).and_then(|m| m.modified()) { newest = Some(newest.map_or(t, |x| x.max(t))) } }
        }
        if let Some(t) = newest { if best.as_ref().map_or(true, |b| t > b.0) { *best = Some((t, cd)) } }
    }
    for top in ["mfg", "gerbers", "gerber"] { walk(&canon_root.join(top), 3, &canon_root, &mut best) }
    best.and_then(|(time, cd)| cd.strip_prefix(&canon_root).ok().map(|rel| (rel.to_owned(), time)))
}

/// Extract the KiCad board stem that produced a Gerber/drill file name, if recognizable:
/// e.g. `prog_board-F_Cu.gbr` -> `"prog_board"`, `prog_board-In2_Cu.gbr` -> `"prog_board"`,
/// `prog_board-PTH.drl` -> `"prog_board"`, `prog_board.gtl` -> `"prog_board"`.
fn fab_file_stem(name: &str) -> Option<String> {
    let (base, ext) = name.rsplit_once('.')?;
    let ext_low = ext.to_ascii_lowercase();
    if ext_low == "gbrjob" {
        let stem = base
            .strip_suffix("-job")
            .or_else(|| base.strip_suffix("_job"))
            .or_else(|| base.strip_suffix("-JOB"))
            .or_else(|| base.strip_suffix("_JOB"))
            .unwrap_or(base)
            .trim();
        return (!stem.is_empty()).then(|| stem.to_string());
    }
    if !(is_gerber(name) || is_drill(name)) {
        return None;
    }
    let low = base.to_ascii_lowercase();
    // Standard KiCad layer and drill suffixes appended to `<board>-<suffix>.<ext>`.
    const SUFFIXES: &[&str] = &[
        "-f_cu", "-b_cu", "-f_mask", "-b_mask", "-f_silkscreen", "-b_silkscreen",
        "-f_silks", "-b_silks", "-f_paste", "-b_paste", "-f_fab", "-b_fab",
        "-f_crtyd", "-b_crtyd", "-edge_cuts", "-margin", "-dwgs_user", "-cmts_user",
        "-eco1_user", "-eco2_user", "-f_adhes", "-b_adhes",
        "-pth-drl_map", "-npth-drl_map", "-pth", "-npth", "-drl_map",
    ];
    for suf in SUFFIXES {
        if low.ends_with(suf) {
            let prefix = base[..base.len() - suf.len()].trim();
            return (!prefix.is_empty()).then(|| prefix.to_string());
        }
    }
    if let Some(pos) = low.rfind("-in") {
        let tail = &low[pos + 3..];
        if let Some(num) = tail.strip_suffix("_cu") {
            if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
                let prefix = base[..pos].trim();
                return (!prefix.is_empty()).then(|| prefix.to_string());
            }
        }
    }
    // Protel-style extensions (e.g. `board.gtl`, `board.gbl`, `board.drl`) carry the board stem directly.
    if matches!(
        ext_low.as_str(),
        "gtl" | "gbl" | "gts" | "gbs" | "gto" | "gbo" | "gtp" | "gbp" | "gm1" | "gko" | "drl" | "xln"
    ) && !base.contains('-')
    {
        let prefix = base.trim();
        return (!prefix.is_empty()).then(|| prefix.to_string());
    }
    None
}

/// Infer the source KiCad board stem for a Gerber/drill set (confined to `root` when provided):
/// 1. `.gbrjob` `GeneralSpecs.ProjectId.Name` (bounded to 256 KiB), else `.gbrjob` filename stem.
/// 2. Unanimous board prefix across recognizable Gerber/drill filenames in the set.
pub fn set_board_stem(set: &Path, root: Option<&Path>) -> Option<String> {
    let files = set_files_in(set, root);
    if files.is_empty() {
        return None;
    }
    // Prefer .gbrjob metadata first (KiCad writes GeneralSpecs.ProjectId.Name directly from the board stem).
    for f in &files {
        let Some(name) = f.file_name().and_then(|n| n.to_str()) else { continue };
        if !is_job(name) { continue }
        if f.metadata().map_or(false, |m| m.len() <= 256 * 1024) {
            if let Ok(text) = std::fs::read_to_string(f) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(proj) = v.pointer("/GeneralSpecs/ProjectId/Name").and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
                        return Some(proj.to_string());
                    }
                }
            }
        }
        if let Some(stem) = fab_file_stem(name) {
            return Some(stem);
        }
    }
    // Otherwise require unanimous agreement across all recognizable Gerber/drill stems.
    let mut consensus: Option<String> = None;
    for f in &files {
        let Some(name) = f.file_name().and_then(|n| n.to_str()) else { continue };
        let Some(stem) = fab_file_stem(name) else { continue };
        match &consensus {
            None => consensus = Some(stem),
            Some(prev) if prev.eq_ignore_ascii_case(&stem) => {}
            Some(_) => return None,
        }
    }
    consensus
}

fn boards_in_dir(d: &Path, canon_root: Option<&Path>) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(d) else { return vec![] };
    let mut out = vec![];
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().map_or(false, |x| x == "kicad_pro") {
            let b = p.with_extension("kicad_pcb");
            match canon_root {
                Some(cr) => { if let Some(cb) = canon_in(&b, cr) { out.push(cb); } }
                None => { if b.is_file() { out.push(b); } }
            }
        }
    }
    out.sort();
    out
}

fn stem_matches_board(board: &Path, stem: &str) -> bool {
    board.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case(stem))
}

fn shared_ancestor_depth(a: &Path, b: &Path) -> usize {
    a.components().zip(b.components()).take_while(|(x, y)| x == y).count()
}

/// Find a board inside `canon_root` (bounded depth and directory budget, skipping dot-dirs and build caches)
/// whose filename stem matches `stem`, preferring the board sharing the deepest common path with `near`.
fn find_board_by_stem(canon_root: &Path, near: &Path, stem: &str) -> Option<PathBuf> {
    let mut matches = vec![];
    let mut dirs_left: usize = 256;
    fn walk(d: &Path, depth: u32, canon_root: &Path, stem: &str, dirs_left: &mut usize, out: &mut Vec<PathBuf>) {
        if *dirs_left == 0 { return }
        *dirs_left -= 1;
        let Some(cd) = canon_in(d, canon_root) else { return };
        for b in boards_in_dir(&cd, Some(canon_root)) {
            if stem_matches_board(&b, stem) { out.push(b); }
        }
        if depth == 0 { return }
        let Ok(rd) = std::fs::read_dir(&cd) else { return };
        let mut subdirs: Vec<PathBuf> = rd.flatten().filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.starts_with('.') || matches!(n.as_str(), "target" | "node_modules" | "dist" | "build") {
                return None;
            }
            let cp = canon_in(&e.path(), canon_root)?;
            cp.is_dir().then_some(cp)
        }).collect();
        subdirs.sort();
        for sd in subdirs {
            walk(&sd, depth - 1, canon_root, stem, dirs_left, out);
            if *dirs_left == 0 { return }
        }
    }
    walk(canon_root, 4, canon_root, stem, &mut dirs_left, &mut matches);
    matches.sort();
    matches.into_iter().max_by_key(|b| shared_ancestor_depth(b, near))
}

/// The board a set was made from: matches the Gerber set's board stem (`.gbrjob` `ProjectId.Name` or filename prefix)
/// against `.kicad_pro`/`.kicad_pcb` pairs in the set's folder or up to four ancestors (then bounded inside `root` for
/// multi-board repos), falling back to the nearest ancestor board in sorted order when no stem match exists.
/// Never leaves `root` when provided. Returns the canonical path when `root` is provided.
pub fn board_of_in(set: &Path, root: Option<&Path>) -> Option<std::path::PathBuf> {
    let canon_root = match root {
        Some(r) => Some(crate::plat::fs::canonicalize(r).ok()?),
        None => None,
    };
    let start = match &canon_root {
        Some(cr) => canon_in(set, cr)?,
        None => set.to_path_buf(),
    };
    let wanted_stem = set_board_stem(&start, canon_root.as_deref());
    let mut nearest_fallback: Option<PathBuf> = None;
    for d in start.ancestors().take(5) {
        if let Some(cr) = &canon_root { if !d.starts_with(cr) { break } }
        let boards = boards_in_dir(d, canon_root.as_deref());
        if boards.is_empty() { continue }
        if let Some(ref stem) = wanted_stem {
            if let Some(matched) = boards.iter().find(|b| stem_matches_board(b, stem)) {
                return Some(matched.clone());
            }
        }
        if nearest_fallback.is_none() {
            nearest_fallback = Some(boards[0].clone());
        }
    }
    if let (Some(cr), Some(stem)) = (&canon_root, wanted_stem.as_deref()) {
        if let Some(matched) = find_board_by_stem(cr, &start, stem) {
            return Some(matched);
        }
    }
    nearest_fallback
}

/// The RPC watch validates operands against the registered spelling of the root.
pub fn board_for_watch(set: &Path, root: &Path) -> Option<PathBuf> {
    let canonical_root = crate::plat::fs::canonicalize(root).ok()?;
    let board = board_of_in(set, Some(&canonical_root))?;
    Some(root.join(board.strip_prefix(canonical_root).ok()?))
}

/// What "Open in GerbView" opens of a set (Backplane KiCad's in-process GerbView, `OpenGerbers`), confined to `root`, and when it was made.
pub fn shown_set(root: &Path, set: &Path, newest: Option<std::time::SystemTime>) -> (Vec<String>, Option<u64>) {
    let (files, listed) = set_listing(set, Some(root));
    if files.is_empty() { return Default::default() }
    let made_at = newest.or(listed).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
    (open_files(&files), made_at)
}

/// A set's job file, which brings all its layers, else its Gerber and drill files.
fn open_files(fs: &[PathBuf]) -> Vec<String> {
    if let Some(j) = fs.iter().find(|f| is_job(&f.to_string_lossy())) { return vec![j.to_string_lossy().into_owned()] }
    fs.iter().map(|f| f.to_string_lossy().into_owned()).collect()
}
/// The path of a set compared with its board (kicad/plotread.rs reads it here): "gerbercmp\n<set>\n<board>".
pub const CMP: &str = "gerbercmp\n";
pub fn cmp_path(set: &str, board: &str) -> String { format!("{CMP}{set}\n{board}") }
/// The set a viewer's file names: itself, or the set of a comparison.
pub fn set_of(file: &str) -> &str { file.strip_prefix(CMP).map_or(file, |r| r.split_once('\n').map_or(r, |x| x.0)) }

/// The last comparison of each set with its board, layer by layer: (name, on the board only, in the Gerbers only), for the layer list.
static COUNTS: std::sync::Mutex<Vec<(String, Vec<(String, usize, usize)>)>> = std::sync::Mutex::new(Vec::new());
pub fn set_counts(set: &str, v: Vec<(String, usize, usize)>) { let mut c = COUNTS.lock().unwrap(); c.retain(|x| x.0 != set); c.push((set.to_string(), v)); if c.len() > 16 { c.remove(0); } }
pub fn counts_of(set: &str) -> Vec<(String, usize, usize)> { COUNTS.lock().unwrap().iter().find(|x| x.0 == set).map(|x| x.1.clone()).unwrap_or_default() }

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test] fn gerber_discovery_members_and_companion_board_stay_inside_project_root() {
        use std::os::unix::fs::symlink;
        let base = crate::plat::tmp::dir("gerber-contain");
        let outside = base.join("outside");
        let proj = base.join("proj");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(outside.join("ext-F_Cu.gbr"), "G04 ext*\nM02*\n").unwrap();

        // 1. Linked set directory pointing outside project root is skipped
        symlink(&outside, proj.join("gerbers")).unwrap();
        assert!(!has_gerbers(&proj), "linked outside set dir must not report has_gerbers");
        assert!(default_set(&proj).is_none(), "linked outside set dir must be skipped by default_set");
        assert!(set_files_in(&proj.join("gerbers"), Some(&proj)).is_empty());

        // 2. Linked member file inside a valid in-root set is skipped while in-root members stay
        let mfg = proj.join("mfg");
        std::fs::create_dir_all(&mfg).unwrap();
        std::fs::write(mfg.join("in-F_Cu.gbr"), "G04 in*\nM02*\n").unwrap();
        symlink(outside.join("ext-F_Cu.gbr"), mfg.join("leak-B_Cu.gbr")).unwrap();
        assert!(has_gerbers(&proj));
        let set = default_set(&proj).expect("valid in-root mfg set");
        let names: Vec<String> = set_files_in(&set, Some(&proj))
            .iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
        assert_eq!(names, vec!["in-F_Cu.gbr"]);

        // 3. Companion board in an ancestor outside project root is skipped; one inside root is found
        std::fs::write(base.join("parent.kicad_pro"), "{}").unwrap();
        std::fs::write(base.join("parent.kicad_pcb"), "(kicad_pcb)").unwrap();
        assert!(board_of_in(&set, Some(&proj)).is_none(), "companion board outside root must be skipped");
        std::fs::write(proj.join("local.kicad_pro"), "{}").unwrap();
        std::fs::write(proj.join("local.kicad_pcb"), "(kicad_pcb)").unwrap();
        assert_eq!(board_of_in(&set, Some(&proj)).unwrap().file_name().unwrap(), "local.kicad_pcb");

        // 4. Project root that is itself a symlink keeps watch-key spelling under the symlink while I/O reads canonical files
        let sym_root = base.join("proj-link");
        symlink(&proj, &sym_root).unwrap();
        let sym_set = default_set(&sym_root).expect("symlinked root finds its in-root set");
        assert!(sym_set.starts_with(&sym_root), "watch-key spelling stays under symlinked root: {sym_set:?}");
        let sym_files = set_files_in(&sym_set, Some(&sym_root));
        assert_eq!(sym_files.len(), 1);
        assert_eq!(sym_files[0], crate::plat::fs::canonicalize(mfg.join("in-F_Cu.gbr")).unwrap(), "I/O paths returned are canonical");
    }
}

#[cfg(test)]
mod multi_board_tests {
    use super::*;

    #[test] fn board_of_in_matches_gerber_stem_in_multi_board_repos() {
        let root = crate::plat::tmp::dir("gerber-multiboard");
        // Root parent board + sibling panel board in the same directory
        std::fs::write(root.join("alpha_main.kicad_pro"), "{}").unwrap();
        std::fs::write(root.join("alpha_main.kicad_pcb"), "(kicad_pcb)").unwrap();
        std::fs::write(root.join("zeta_panel.kicad_pro"), "{}").unwrap();
        std::fs::write(root.join("zeta_panel.kicad_pcb"), "(kicad_pcb)").unwrap();

        // Sub-board in a nested directory
        let sub = root.join("sub/prog_board");
        std::fs::create_dir_all(sub.join("mfg/gerbers")).unwrap();
        std::fs::write(sub.join("prog_board.kicad_pro"), "{}").unwrap();
        std::fs::write(sub.join("prog_board.kicad_pcb"), "(kicad_pcb)").unwrap();
        std::fs::write(sub.join("mfg/gerbers/prog_board-F_Cu.gbr"), "G04*\nM02*\n").unwrap();

        // 1. Two boards in the same folder: panel Gerbers match zeta_panel.kicad_pcb, not alphabetical alpha_main
        let mfg_panel = root.join("mfg/panel");
        std::fs::create_dir_all(&mfg_panel).unwrap();
        std::fs::write(mfg_panel.join("zeta_panel-F_Cu.gbr"), "G04*\nM02*\n").unwrap();
        std::fs::write(mfg_panel.join("zeta_panel-job.gbrjob"), r#"{"GeneralSpecs":{"ProjectId":{"Name":"zeta_panel"}}}"#).unwrap();
        assert_eq!(set_board_stem(&mfg_panel, Some(&root)).as_deref(), Some("zeta_panel"));
        assert_eq!(
            board_of_in(&mfg_panel, Some(&root)).unwrap().file_name().unwrap(),
            "zeta_panel.kicad_pcb",
            "must match zeta_panel instead of picking alpha_main first"
        );

        // 2. Sub-board Gerbers under root/mfg/prog_board/ match sub/prog_board/prog_board.kicad_pcb,
        //    NOT the parent board alpha_main.kicad_pcb sitting in the ancestor root directory!
        let mfg_sub_at_root = root.join("mfg/prog_board");
        std::fs::create_dir_all(&mfg_sub_at_root).unwrap();
        std::fs::write(mfg_sub_at_root.join("prog_board-F_Cu.gbr"), "G04*\nM02*\n").unwrap();
        std::fs::write(mfg_sub_at_root.join("prog_board-B_Cu.gbr"), "G04*\nM02*\n").unwrap();
        assert_eq!(
            board_of_in(&mfg_sub_at_root, Some(&root)).unwrap().file_name().unwrap(),
            "prog_board.kicad_pcb",
            "must match nested sub-board by stem rather than parent root board"
        );

        // 3. Sub-board's own mfg/gerbers matches its local prog_board.kicad_pcb
        assert_eq!(
            board_of_in(&sub.join("mfg/gerbers"), Some(&root)).unwrap().file_name().unwrap(),
            "prog_board.kicad_pcb"
        );
    }
}
