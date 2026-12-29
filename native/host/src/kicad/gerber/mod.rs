//! Backplane's own Gerber viewer, hub side: a fab output set (an mfg/ folder, or one Gerber or drill file) read into the same board items
//! the board viewer draws (kicad/plotgen.rs `items_plot`), so the renderer, the layer list, picking, the viewers' probe and the phones'
//! data path are the board's. Each file is put on the board layer it is (its .gbrjob entry, its X2 TF.FileFunction, else its name),
//! Gerber's Y up turned to the board's Y down so a set lies over its board. An object's X2 attributes (net, part, pin, aperture function)
//! are its info card, as a board item's are. A file that does not read fully is kept as far as it read; what did not read is said,
//! file and line (`notes`).
pub mod compare;
pub mod excellon;
pub mod iso_verify;
pub mod names;
pub mod rs274x;

use super::board::{self, Item, Prim, Pt};
use std::{path::Path, sync::Arc};

pub use names::*;

fn modified_ms(p: &Path) -> u64 { std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64) }
/// A span of time as a person says it: "40 s", "12 min", "3 h", "2 d".
pub fn span(ms: u64) -> String { let s = ms / 1000; if s < 90 { format!("{s} s") } else if s < 5400 { format!("{} min", s / 60) } else if s < 172800 { format!("{} h", s / 3600) } else { format!("{} d", s / 86400) } }
/// The bar's line for a set: where it is, how many files, and how old against its board (stale, a warning, when the board was saved
/// more than a minute after the newest file of the set).
pub fn set_line(label: &str, files: usize, newest_ms: u64, board_ms: u64) -> (String, bool) {
    let n = format!("{label} · {files} file{}", if files == 1 { "" } else { "s" });
    if board_ms == 0 || newest_ms == 0 { return (n, false) }
    if board_ms > newest_ms + 60_000 { (format!("{n} · made {} before the board's last change", span(board_ms - newest_ms)), true) } else { (format!("{n} · made after the board's last change"), false) }
}
fn label_of(set: &Path, board: Option<&Path>) -> String {
    let root = board.and_then(Path::parent);
    root.and_then(|r| set.strip_prefix(r).ok()).map(|r| r.to_string_lossy().replace('\\', "/")).filter(|r| !r.is_empty()).unwrap_or_else(|| set.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
}

/// What did not read in the sets read last (by path), for their viewers' note.
static NOTES: std::sync::Mutex<Vec<(String, Vec<String>)>> = std::sync::Mutex::new(Vec::new());
pub fn notes_of(path: &str) -> Vec<String> { NOTES.lock().unwrap().iter().find(|(p, _)| p == path).map(|x| x.1.clone()).unwrap_or_default() }
/// Differences found by comparisons not yet taken up by the Checks panel (kicad/checkrun.rs): (set, board, [(layer, difference)], how
/// long before the board's last change the set was made (ms; 0 not before)).
pub type Diffs = (String, String, Vec<(String, compare::Place)>, u64);
pub static DIFFS: std::sync::Mutex<Vec<Diffs>> = std::sync::Mutex::new(Vec::new());
/// Exact-geometry Gerber-to-netlist reports (`iso_verify`) paired with a comparison, keyed by set path.
pub static ISO_REPORTS: std::sync::Mutex<Vec<(String, String, iso_verify::Report)>> = std::sync::Mutex::new(Vec::new());

/// Read a Gerber set (confined to canonical `root` when provided) into `iso_verify::Board`.
pub fn iso_board_in(path: &Path, root: Option<&Path>) -> iso_verify::Board {
    let paths = set_files_in(path, root);
    let mut files: Vec<(String, String)> = vec![];
    let mut jobs: Vec<(String, String)> = vec![];
    let mut unread = None;
    for p in paths {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let bytes = match std::fs::read(&p) {
            Ok(bytes) => bytes,
            Err(e) => { unread.get_or_insert_with(|| format!("{name}: {e}")); continue }
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if is_job(&name) { jobs.extend(job_functions(&text)); } else { files.push((name, text)); }
    }
    let function_of = |name: &str| -> String {
        jobs.iter().find(|(p, _)| p.rsplit(['/', '\\']).next() == Some(name)).map(|(_, f)| f.clone()).unwrap_or_default()
    };
    let mut board = iso_verify::board_from_files(&files, &function_of);
    board.incomplete = board.incomplete.or(unread);
    board
}

/// Run exact-geometry Gerber-to-netlist verification on a set (confined to `root` when provided).
/// Returns `None` when the set has no copper layers or no Gerber X2 pad attributes (`TO.P`).
pub fn iso_check_set_in(
    set: &Path,
    root: Option<&Path>,
    netlist: Option<&iso_verify::Netlist>,
    audit: Option<bool>,
) -> Option<(iso_verify::Board, iso_verify::Report, &'static str)> {
    let b = iso_board_in(set, root);
    if b.layers.is_empty() || !iso_verify::has_x2_pads(&b) { return None }
    let own;
    let (sch, src) = match netlist {
        Some(s) => (s, "provided"),
        None => { own = iso_verify::Netlist::from_attrs(&b); (&own, "x2_attrs") }
    };
    let x = iso_verify::extract(&b);
    let r = iso_verify::verify_with(&b, &x, sch, audit);
    Some((b, r, src))
}

pub fn iso_board_layer(layer: &str) -> String {
    if layer.starts_with("barrel ") { return "hole".into() }
    let l = layer_of_name(layer);
    if l == "Dwgs.User" { layer.to_string() } else { l }
}
pub fn iso_nm_mm(p: iso_verify::Pt) -> (f64, f64) { (p.x as f64 / 1e6, -(p.y as f64) / 1e6) }

/// Machine-readable JSON payload for an `iso_verify::Report` (used by `gerber_verify` and `design_review`).
pub fn iso_report_json(r: &iso_verify::Report, set: &str, netlist_source: &str, off_grid: usize) -> serde_json::Value {
    use serde_json::json;
    let verdict = match r.verdict {
        iso_verify::Verdict::Certified => "certified",
        iso_verify::Verdict::Failed => "failed",
        iso_verify::Verdict::Inconclusive => "inconclusive",
    };
    let shorts: Vec<serde_json::Value> = r.shorts.iter().map(|s| {
        let hop = iso_verify::crossing_hop(s);
        let crossing_nm = hop.map(|h| json!({"x": h.at.x, "y": h.at.y}));
        let crossing_board_mm = hop.map(|h| { let (x, y) = iso_nm_mm(h.at); json!({"x": x, "y": y}) });
        let layer = hop.map(|h| h.layer.clone()).unwrap_or_default();
        let board_layer = hop.map(|h| iso_board_layer(&h.layer)).unwrap_or_default();
        let hops: Vec<serde_json::Value> = s.hops.iter().map(|h| json!({
            "node": h.node, "layer": h.layer, "at_nm": {"x": h.at.x, "y": h.at.y}, "claims": h.claims
        })).collect();
        json!({
            "a": s.a, "b": s.b, "net_a": s.net_a, "net_b": s.net_b,
            "checked": s.checked, "tie": s.tie, "bypasses_tie": s.bypass, "conductors": s.hops.len() + 1,
            "layer": layer, "board_layer": board_layer,
            "crossing_nm": crossing_nm, "crossing_board_mm": crossing_board_mm,
            "hops": hops
        })
    }).collect();
    let opens: Vec<serde_json::Value> = r.opens.iter().map(|o| {
        let at_nm = o.at.map(|p| json!({"x": p.x, "y": p.y}));
        let at_board_mm = o.at.map(|p| { let (x, y) = iso_nm_mm(p); json!({"x": x, "y": y}) });
        json!({
            "net": o.net, "a": o.a, "b": o.b, "islands": o.islands,
            "gap_nm": o.gap_nm, "at_nm": at_nm, "at_board_mm": at_board_mm,
            "non_plated_tool": o.drill.as_ref().map(|(file, line)| json!({"file": file, "line": line}))
        })
    }).collect();
    json!({
        "verdict": verdict,
        "set": set,
        "netlist_source": netlist_source,
        "summary": iso_verify::describe(r),
        "exact": r.exact,
        "forest_ok": r.forest_ok,
        "audited": r.audited,
        "stats": {
            "atoms": r.atoms,
            "barrels": r.barrels,
            "pads": r.pads,
            "pad_atoms": r.pad_atoms,
            "nets_schematic": r.nets_schematic,
            "nets_copper": r.nets_copper,
            "pairs": r.pairs,
            "touch": r.touch,
            "apart": r.apart,
            "marginal": r.marginal,
            "off_grid": off_grid
        },
        "ties": r.ties,
        "shorts": shorts,
        "opens": opens,
        "missing_pads": r.missing,
        "unlisted_pads": r.unlisted,
        "undecided": r.undecided,
        "notes": r.notes
    })
}

/// A set as a plot, as the board viewer draws one (kicad/plotread.rs `read` sends a Gerber path here), with its note: the set, its age
/// against the board, what did not read; compared with the board (a CMP path), the differences marked and counted.
/// Confined to canonical `root` when provided (skipping symlinked sets/members and companion boards outside `root`).
pub fn plot_in(path: &str, root: Option<&Path>) -> super::plotgen::Read {
    let (set, cmp_board) = match path.strip_prefix(CMP) { Some(r) => { let (a, b) = r.split_once('\n').unwrap_or((r, "")); (a.to_string(), Some(b.to_string())) } None => (path.to_string(), None) };
    let sp = Path::new(&set);
    let r = read_set_in(sp, root);
    { let mut n = NOTES.lock().unwrap(); n.retain(|(p, _)| p != path); n.push((path.to_string(), r.notes.clone())); if n.len() > 32 { n.remove(0); } }
    let board = board_of_in(sp, root);
    let newest = set_files_in(sp, root).iter().map(|f| modified_ms(f)).max().unwrap_or(0);
    let board_ms = board.as_deref().map(modified_ms).unwrap_or(0);
    let (mut note, mut warn) = set_line(&label_of(sp, board.as_deref()), r.layers.len(), newest, board_ms);
    let older = if newest > 0 && board_ms > newest + 60_000 { board_ms - newest } else { 0 };
    if !r.notes.is_empty() { warn = true; note.push_str(&format!(" · {}{}", r.notes[0], if r.notes.len() > 1 { format!(" (and {} more)", r.notes.len() - 1) } else { String::new() })); }
    let (items, kind) = match cmp_board {
        None => (r.items, super::plotgen::GERBER),
        Some(b) => {
            let b_path = match root {
                Some(r) => crate::plat::fs::canonicalize(r).ok().and_then(|cr| canon_in(Path::new(&b), &cr)),
                None => crate::plat::fs::canonicalize(&b).ok(),
            };
            let Some(b_path) = b_path else { return super::plotgen::Read::Fail("that board is not in this project".into()) };
            let bytes = std::fs::read(&b_path).unwrap_or_default();
            let bi = super::sexpr::forms(&bytes).map(|fs| super::plotgen::board_items(&fs)).unwrap_or_default();
            let t0 = std::time::Instant::now();
            let (marks, layers) = compare::compare(&r.items, &bi);
            eprintln!("gerber: {} compared with its board in {} ms ({} marks)", set, t0.elapsed().as_millis(), marks.len());
            // the bar: the total (each layer's count is in the layer list: names.rs COUNTS); each difference to the Checks panel (DIFFS)
            let total: usize = layers.iter().map(|l| l.places.len()).sum();
            let differ = layers.iter().filter(|l| l.removed + l.added > 0).count();
            if total == 0 { note.push_str(&format!(" · vs board: the same on {} layers", layers.len())) } else { warn = true; note.push_str(&format!(" · vs board: {total} difference{} on {differ} layer{}", if total == 1 { "" } else { "s" }, if differ == 1 { "" } else { "s" })) }
            set_counts(&set, layers.iter().map(|l| (l.name.clone(), l.removed, l.added)).collect());
            // Complement the 25 µm raster diff with exact-geometry (nm) netlist isomorphism verification when X2 pads are present.
            let iso_rep = if let Some((_, iso_r, _)) = iso_check_set_in(sp, root, None, None) {
                match iso_r.verdict {
                    iso_verify::Verdict::Certified => note.push_str(" · netlist certified"),
                    iso_verify::Verdict::Failed => {
                        warn = true;
                        let mut parts = vec![];
                        if !iso_r.shorts.is_empty() { parts.push(format!("{} short{}", iso_r.shorts.len(), if iso_r.shorts.len() == 1 { "" } else { "s" })); }
                        if !iso_r.opens.is_empty() { parts.push(format!("{} open{}", iso_r.opens.len(), if iso_r.opens.len() == 1 { "" } else { "s" })); }
                        if !iso_r.missing.is_empty() { parts.push(format!("{} missing pad{}", iso_r.missing.len(), if iso_r.missing.len() == 1 { "" } else { "s" })); }
                        note.push_str(&format!(" · netlist: {}", parts.join(", ")));
                    }
                    iso_verify::Verdict::Inconclusive => {
                        warn = true;
                        note.push_str(" · netlist: inconclusive");
                    }
                }
                Some(iso_r)
            } else { None };
            {
                let mut i = ISO_REPORTS.lock().unwrap();
                i.retain(|x| x.0 != set);
                if let Some(rep) = iso_rep { i.push((set.clone(), b.clone(), rep)); }
            }
            { let mut d = DIFFS.lock().unwrap(); d.retain(|x| x.0 != set); d.push((set.clone(), b.clone(), layers.iter().flat_map(|l| l.places.iter().map(|p| (l.name.clone(), p.clone()))).collect(), older)); }
            let mut items = r.items; items.extend(marks);
            (items, super::plotgen::GERBER | super::plotgen::DIFF)
        }
    };
    let (mut p, t) = super::plotgen::items_plot(items, kind);
    p.thick = 0;
    // a set (or a file) with no outline is fitted to what it draws
    if (p.edge.x0 as i32) > (p.edge.x1 as i32) { p.edge = p.b }
    p.note = note; p.warn = warn;
    // Fit fits the board's outline (not parts placed off it, nor marks of theirs)
    if (p.edge.x0 as i32) <= (p.edge.x1 as i32) && path.starts_with(CMP) { p.b = p.edge }
    super::plotgen::Read::Plot(Box::new(p), t)
}

/// A layer function (X2 "Copper,L2,Inr", "Soldermask,Top", ...) as a board layer name; "" for one the board has no layer for.
pub fn layer_of_function(f: &str) -> String {
    let p: Vec<&str> = f.split(',').map(str::trim).collect();
    let side = |top: &str, bot: &str| -> String { if p.iter().any(|x| *x == "Bot") { bot.into() } else { top.into() } };
    match p.first().map(|x| x.to_ascii_lowercase()).unwrap_or_default().as_str() {
        "copper" => {
            let n: u32 = p.get(1).and_then(|l| l.strip_prefix('L')).and_then(|l| l.parse().ok()).unwrap_or(1);
            match p.get(2).copied().unwrap_or("") { "Top" => "F.Cu".into(), "Bot" => "B.Cu".into(), _ if (2..=7).contains(&n) => format!("In{}.Cu", n - 1), _ => "*.Cu".into() }
        }
        "soldermask" => side("F.Mask", "B.Mask"),
        "paste" | "solderpaste" => side("F.Paste", "B.Paste"),
        "legend" => side("F.SilkS", "B.SilkS"),
        "profile" => "Edge.Cuts".into(),
        "assemblydrawing" | "component" => side("F.Fab", "B.Fab"),
        "plated" | "nonplated" => "hole".into(),
        "" => String::new(),
        _ => "Dwgs.User".into(),
    }
}
/// A file's layer by its name: KiCad's "<board>-F_Cu.gbr" or a Protel extension.
pub fn layer_of_name(name: &str) -> String {
    let n = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let (stem, ext) = n.rsplit_once('.').unwrap_or((n, ""));
    let ext = ext.to_ascii_lowercase();
    if is_drill(n) { return "hole".into() }
    for (k, v) in [("F_Cu", "F.Cu"), ("B_Cu", "B.Cu"), ("F_Mask", "F.Mask"), ("B_Mask", "B.Mask"), ("F_Paste", "F.Paste"), ("B_Paste", "B.Paste"), ("F_Silkscreen", "F.SilkS"), ("B_Silkscreen", "B.SilkS"),
        ("F_SilkS", "F.SilkS"), ("B_SilkS", "B.SilkS"), ("Edge_Cuts", "Edge.Cuts"), ("F_Fab", "F.Fab"), ("B_Fab", "B.Fab"), ("F_Courtyard", "F.CrtYd"), ("B_Courtyard", "B.CrtYd")] {
        if stem.ends_with(&format!("-{k}")) || stem.ends_with(&format!("_{k}")) || stem == k { return v.into() }
    }
    if let Some(p) = stem.rfind("-In") { if let Some(k) = stem[p + 3..].strip_suffix("_Cu").and_then(|d| d.parse::<u32>().ok()) { return if k <= 6 { format!("In{k}.Cu") } else { "*.Cu".into() } } }
    match ext.as_str() {
        "gtl" => "F.Cu", "gbl" => "B.Cu", "gts" => "F.Mask", "gbs" => "B.Mask", "gto" => "F.SilkS", "gbo" => "B.SilkS", "gtp" => "F.Paste", "gbp" => "B.Paste",
        "gm1" | "gm2" | "gm" | "gko" | "gml" => "Edge.Cuts",
        e if e.starts_with('g') && e[1..].parse::<u32>().map_or(false, |k| (1..=6).contains(&k)) => return format!("In{}.Cu", &e[1..]),
        e if e.starts_with("gl") && e[2..].parse::<u32>().map_or(false, |k| (2..=7).contains(&k)) => return format!("In{}.Cu", e[2..].parse::<u32>().unwrap() - 1),
        _ => "Dwgs.User",
    }.into()
}
/// A job file's (file name -> layer function).
pub fn job_functions(text: &str) -> Vec<(String, String)> {
    let v: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    v["FilesAttributes"].as_array().into_iter().flatten().filter_map(|f| Some((f["Path"].as_str()?.to_string(), f["FileFunction"].as_str()?.to_string()))).collect()
}

/// Files read (content hash with name and job function -> items, layer, notes), so a set opened again, or with one file exported anew,
/// parses only what changed.
type Cached = (String, Vec<Item>, String, Vec<String>);
static CACHE: std::sync::Mutex<Vec<Cached>> = std::sync::Mutex::new(Vec::new());

/// One file of a set as read: its board layer, what it held, what did not read.
#[derive(Debug, Default)]
pub struct Read { pub items: Vec<Item>, pub layers: Vec<(String, String, usize)>, pub notes: Vec<String> }

fn pt((x, y): (f64, f64)) -> Pt { Pt { x: x as f32, y: -y as f32 } }
fn info(title: &str, fields: &[(&str, &str)]) -> board::Info {
    let mut s = title.replace([';', '\n'], ",");
    for (k, v) in fields { if !v.is_empty() { s.push_str(&format!(";{k}={}", v.replace([';', '\n'], ","))) } }
    Arc::from(s.as_str())
}
/// Clear (negative) objects are painted in the viewer's board colour over what they clear.
const CLEAR: u32 = 0x10141a;
fn disc_ring(c: (f64, f64), r: f64) -> Vec<Pt> { (0..32).map(|i| { let t = std::f64::consts::TAU * i as f64 / 32.0; pt((c.0 + r * t.cos(), c.1 + r * t.sin())) }).collect() }

/// A Gerber's objects as board items on `layer`.
pub fn gerber_items(file: &str, l: &rs274x::Layer, layer: u32, out: &mut Vec<Item>) {
    for (i, o) in l.objs.iter().enumerate() {
        let prim = match (&o.shape, o.dark) {
            (rs274x::Shape::Stroke { ps, w }, true) if ps.len() == 2 => Prim::Seg { a: pt(ps[0]), b: pt(ps[1]), w: *w as f32 },
            (rs274x::Shape::Stroke { ps, w }, true) => Prim::Line { ps: ps.iter().map(|p| pt(*p)).collect(), w: *w as f32 },
            (rs274x::Shape::Disc { c, r }, true) => Prim::Circ { c: pt(*c), r: *r as f32, w: 0.0, fill: true },
            (rs274x::Shape::Poly { ps }, true) => Prim::Poly { ps: ps.iter().map(|p| pt(*p)).collect(), w: 0.0, fill: true },
            (rs274x::Shape::Disc { c, r }, false) => board::tint_of(disc_ring(*c, *r), CLEAR, 255),
            (rs274x::Shape::Poly { ps }, false) => board::tint_of(ps.iter().map(|p| pt(*p)).collect(), CLEAR, 255),
            (rs274x::Shape::Stroke { .. }, false) => continue, // a clearing draw: rare in fab output, not drawn
        };
        let w = &o.owner;
        let (kind, _) = w.function.split_once(',').unwrap_or((&w.function, ""));
        let title = if !w.part.is_empty() && !w.pin.is_empty() { format!("pad {}.{}", w.part, w.pin) } else if kind.is_empty() { match &o.shape { rs274x::Shape::Stroke { .. } => "draw".into(), rs274x::Shape::Disc { .. } => "flash".into(), rs274x::Shape::Poly { .. } => "region".into() } } else { kind.to_lowercase() };
        let line = o.line.to_string(); let ap = if o.aperture > 0 { format!("D{}", o.aperture) } else { String::new() };
        let inf = info(&title, &[("ref", &w.part), ("pin", &w.pin), ("net", &w.net), ("function", &w.function), ("aperture", &ap), ("file", file), ("line", &line)]);
        let key = format!("{file}#{i}");
        out.push(Item { ink: 0, sig: board::hash(key.as_bytes(), board::FNV), key, layer, prim, info: inf });
    }
}
/// A drill file's holes as board items on the hole layer.
pub fn drill_items(file: &str, d: &excellon::Drills, out: &mut Vec<Item>) {
    let hole = board::layer_id("hole");
    let fallback = d.file_plating(file);
    for (i, (h, line, tool)) in d.holes.iter().enumerate() {
        let (prim, size) = match h {
            excellon::Hole::Drill { c, d } => (Prim::Circ { c: pt(*c), r: (*d / 2.0) as f32, w: 0.0, fill: true }, *d),
            excellon::Hole::Slot { a, b, d } => (Prim::Seg { a: pt(*a), b: pt(*b), w: *d as f32 }, *d),
        };
        let key = format!("{file}#{i}");
        let (sz, ln) = (format!("{size:.3} mm"), line.to_string());
        let plated = match tool.or(fallback) { Some(true) => "yes", Some(false) => "no", None => "unknown" };
        let inf = info(if matches!(h, excellon::Hole::Slot { .. }) { "slot" } else { "hole" }, &[("size", &sz), ("plated", plated), ("file", file), ("line", &ln)]);
        out.push(Item { ink: 0, sig: board::hash(key.as_bytes(), board::FNV), key, layer: hole, prim, info: inf });
    }
}

/// A set (folder, job file, or one file) read: its items, each file's (name, layer, objects), and what did not read.
/// Confines every file read to canonical `root` when provided.
pub fn read_set_in(path: &Path, root: Option<&Path>) -> Read {
    let files = set_files_in(path, root);
    let mut r = Read::default();
    let jobs: Vec<(String, String)> = files.iter().filter(|f| is_job(&f.to_string_lossy())).filter_map(|f| std::fs::read_to_string(f).ok()).flat_map(|t| job_functions(&t)).collect();
    for f in files.iter().filter(|f| !is_job(&f.to_string_lossy())) {
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let bytes = match std::fs::read(f) { Ok(b) => b, Err(e) => { r.notes.push(format!("{name}: {e}")); continue } };
        // a file read before (the same bytes, name and job) is not parsed again: its items, layer and notes are kept (CACHE)
        let job_fn = jobs.iter().find(|(p, _)| p.rsplit(['/', '\\']).next() == Some(&name)).map(|(_, f)| f.clone()).unwrap_or_default();
        let h = format!("{:016x}{name}\u{1}{job_fn}", bytes.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3)));
        if let Some((items, layer, notes)) = CACHE.lock().unwrap().iter().find(|e| e.0 == h).map(|e| (e.1.clone(), e.2.clone(), e.3.clone())) {
            r.layers.push((name, layer, items.len())); r.items.extend(items); r.notes.extend(notes);
            continue
        }
        let (n0, k0) = (r.items.len(), r.notes.len());
        let text = String::from_utf8_lossy(&bytes);
        let layer_name = if is_drill(&name) {
            let d = excellon::parse(&text);
            drill_items(&name, &d, &mut r.items);
            for (line, e) in d.errors.iter().take(20) { r.notes.push(format!("{name}:{line}: {e}")) }
            if d.errors.len() > 20 { r.notes.push(format!("{name}: {} more lines not read", d.errors.len() - 20)) }
            if d.file_plating(&name) == Some(false) { "hole (non-plated)".to_string() } else { "hole".to_string() }
        } else {
            let g = rs274x::parse(&text);
            let by_job = jobs.iter().find(|(p, _)| p.rsplit(['/', '\\']).next() == Some(&name)).map(|(_, func)| layer_of_function(func));
            let by_fn = by_job.filter(|l| !l.is_empty()).or_else(|| Some(layer_of_function(&g.function)).filter(|l| !l.is_empty()));
            // a generic function ("Other,User": KiCad's courtyards and user layers) says less than the name
            let ln = match by_fn { Some(l) if l != "Dwgs.User" => l, _ => layer_of_name(&name) };
            gerber_items(&name, &g, board::layer_id(&ln), &mut r.items);
            for (line, e) in g.errors.iter().take(20) { r.notes.push(format!("{name}:{line}: {e}")) }
            if g.errors.len() > 20 { r.notes.push(format!("{name}: {} more words not read", g.errors.len() - 20)) }
            if !g.ended && !g.objs.is_empty() { r.notes.push(format!("{name}: no end (M02): the file may be cut short")) }
            // a mask is "negative" by nature (its openings are drawn); a negative copper layer (a plane) is drawn as written, which is not what it makes
            if g.negative && ln.ends_with(".Cu") { r.notes.push(format!("{name}: a negative copper layer (a plane): drawn as written, which is the copper removed")) }
            ln
        };
        r.layers.push((name.clone(), layer_name.clone(), r.items.len() - n0));
        let mut c = CACHE.lock().unwrap();
        c.push((h, r.items[n0..].to_vec(), layer_name, r.notes[k0..].to_vec()));
        // about the files of a few sets
        while c.len() > 256 { c.remove(0); }
    }
    if files.is_empty() { r.notes.push("no Gerber or drill files here".into()) }
    r
}

/// The stamp of a set: every file's (name, size, modified), so a new export (files rewritten in place or replaced) shows at once.
/// Confines metadata enumeration to canonical `root` when provided.
pub fn set_stamp_in(path: &Path, root: Option<&Path>) -> String {
    let mut s = String::new();
    for f in set_files_in(path, root) { if let Ok(m) = std::fs::metadata(&f) { s.push_str(&format!("{}:{}:{:?};", f.display(), m.len(), m.modified().ok())) } }
    format!("{:016x}", s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn the_hole_view_uses_the_selected_tools_plating() {
        let d = excellon::parse("M48\n; #@! TF.FileFunction,MixedPlating,1,2\nMETRIC\n\
            ; #@! TA.AperFunction,Plated,PTH,ComponentDrill\nT1C0.800\n\
            ; #@! TA.AperFunction,NonPlated,NPTH,ComponentDrill\nT2C0.800\nT3C0.800\n%\n\
            T2\nX0.0Y0.0\nT1\nX1.0Y0.0\nT3\nX2.0Y0.0\nM30\n");
        let mut items = vec![];
        drill_items("mix.drl", &d, &mut items);
        assert_eq!(items.len(), 3);
        for (item, label) in items.iter().zip(["no", "yes", "unknown"]) {
            assert!(item.info.contains(&format!(";plated={label};")), "{}", item.info);
        }
    }
    /// A real set (BACKPLANE_TEST_GERBERS=<folder>): every file read with no note, timed.
    #[test] fn a_real_set_reads_cleanly() {
        let Ok(dir) = std::env::var("BACKPLANE_TEST_GERBERS") else { eprintln!("skipped: no BACKPLANE_TEST_GERBERS"); return };
        let t = std::time::Instant::now();
        let r = read_set_in(Path::new(&dir), None);
        let ms = t.elapsed().as_millis();
        let t2 = std::time::Instant::now();
        let (p, _) = super::super::plotgen::items_plot(r.items, 0);
        eprintln!("read {ms} ms, plot {} ms, {} chunks", t2.elapsed().as_millis(), p.cs.len());
        for (n, l, k) in &r.layers { eprintln!("  {n} -> {l}: {k}") }
        assert!(r.notes.is_empty(), "{:?}", r.notes);
    }
    fn centre(p: &Prim) -> (f32, f32) {
        // the box's centre (a point average counts a closing point twice, and arcs' points unevenly)
        let avg = |ps: &[Pt]| { let (mut a, mut b) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN)); for q in ps { a = (a.0.min(q.x), a.1.min(q.y)); b = (b.0.max(q.x), b.1.max(q.y)) } ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0) };
        match p { Prim::Circ { c, .. } => (c.x, c.y), Prim::Seg { a, b, .. } => ((a.x + b.x) / 2.0, (a.y + b.y) / 2.0), Prim::Line { ps, .. } | Prim::Poly { ps, .. } | Prim::Tint { ps, .. } => avg(ps) }
    }
    /// The comparison on a real set (BACKPLANE_TEST_GERBERS, BACKPLANE_TEST_BOARD): what each layer came to, and how long it took.
    #[test] fn a_real_set_compared_with_its_board() {
        let (Ok(dir), Ok(pcb)) = (std::env::var("BACKPLANE_TEST_GERBERS"), std::env::var("BACKPLANE_TEST_BOARD")) else { eprintln!("skipped"); return };
        let r = read_set_in(Path::new(&dir), None);
        let b = std::fs::read(&pcb).unwrap(); let fs = super::super::sexpr::forms(&b).unwrap(); let bi = super::super::plotgen::board_items(&fs);
        let t = std::time::Instant::now();
        let (marks, layers) = compare::compare(&r.items, &bi);
        eprintln!("compared in {} ms", t.elapsed().as_millis());
        eprintln!("{} marks", marks.len());
        for l in &layers { eprintln!("  {}: {} differences", l.name, l.places.len()); for p in l.places.iter().take(12) { eprintln!("    {}: {} ({:.2} x {:.2} mm at {})", p.side(), p.what, p.b[2] - p.b[0], p.b[3] - p.b[1], compare::at_text(p.b)) } }
        if let Ok(at) = std::env::var("BACKPLANE_TEST_AT") {
            let (x, y) = at.split_once(',').map(|(a, b)| (a.parse::<f32>().unwrap(), b.parse::<f32>().unwrap())).unwrap();
            for i in bi.iter().filter(|i| { let c = centre(&i.prim); (c.0 - x).abs() < 1.5 && (c.1 - y).abs() < 1.5 }) { eprintln!("  board item layer {} {}: {:?}", i.layer, i.info, i.prim) }
            let bx = |p: &Prim| { let ps: Vec<Pt> = match p { Prim::Poly { ps, .. } | Prim::Line { ps, .. } | Prim::Tint { ps, .. } => ps.clone(), Prim::Seg { a, b, .. } => vec![*a, *b], Prim::Circ { c, .. } => vec![*c] }; ps.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |a, q| [a[0].min(q.x), a[1].min(q.y), a[2].max(q.x), a[3].max(q.y)]) };
            for i in r.items.iter().filter(|i| { let b = bx(&i.prim); b[0] <= x && x <= b[2] && b[1] <= y && y <= b[3] && (5..=12).contains(&i.layer) }) { let b = bx(&i.prim); eprintln!("  gerber item layer {} {} box {:?} pts {}", i.layer, i.info, b, match &i.prim { Prim::Poly { ps, .. } => ps.len(), _ => 0 }) }
            for i in bi.iter().filter(|i| { let b = bx(&i.prim); b[0] <= x && x <= b[2] && b[1] <= y && y <= b[3] && i.info.starts_with("zone") }) { eprintln!("  board zone layer {} {} box {:?} pts {}", i.layer, i.info, bx(&i.prim), match &i.prim { Prim::Poly { ps, .. } => ps.len(), _ => 0 }) }
        }
        if std::env::var("BACKPLANE_TEST_SAME").is_ok() { assert!(layers.iter().all(|l| l.places.is_empty()), "a fresh export differs from its board") }
    }
    #[test] fn plot_in_refuses_comparison_board_outside_project_root() {
        let base = crate::plat::tmp::dir("gerber-cmp-contain");
        let proj = base.join("proj");
        let mfg = proj.join("mfg");
        std::fs::create_dir_all(&mfg).unwrap();
        std::fs::write(mfg.join("in-F_Cu.gbr"), "%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,0.25*%\nD10*\nX0Y0D03*\nM02*\n").unwrap();
        std::fs::write(base.join("parent.kicad_pro"), "{}").unwrap();
        std::fs::write(base.join("parent.kicad_pcb"), "(kicad_pcb)").unwrap();
        let bad_cmp = cmp_path(&mfg.to_string_lossy(), &base.join("parent.kicad_pcb").to_string_lossy());
        assert!(matches!(plot_in(&bad_cmp, Some(&proj)), super::super::plotgen::Read::Fail(_)), "plot_in must refuse comparison board outside root");
        std::fs::write(proj.join("local.kicad_pro"), "{}").unwrap();
        std::fs::write(proj.join("local.kicad_pcb"), "(kicad_pcb)").unwrap();
        let good_cmp = cmp_path(&mfg.to_string_lossy(), &proj.join("local.kicad_pcb").to_string_lossy());
        assert!(matches!(plot_in(&good_cmp, Some(&proj)), super::super::plotgen::Read::Plot(_, _)), "plot_in allows comparison board inside root");
        // Unresolvable supplied root must fail closed (never fall back to unbounded read)
        let missing_root = base.join("does-not-exist");
        assert!(matches!(plot_in(&good_cmp, Some(&missing_root)), super::super::plotgen::Read::Fail(_)), "plot_in must fail closed when supplied root cannot be resolved");
        // Stamp polling is also bounded by project root when a watched directory is replaced by an outside symlink
        #[cfg(unix)]
        {
            let outside = base.join("outside-stamp");
            std::fs::create_dir_all(&outside).unwrap();
            std::fs::write(outside.join("ext-F_Cu.gbr"), "%FSLAX46Y46*%M02*\n").unwrap();
            let linked = proj.join("linked-mfg");
            std::os::unix::fs::symlink(&outside, &linked).unwrap();
            let empty_stamp = set_stamp_in(&base.join("empty-dir"), Some(&proj));
            assert_eq!(set_stamp_in(&linked, Some(&proj)), empty_stamp, "set_stamp_in must not enumerate files outside root");
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
