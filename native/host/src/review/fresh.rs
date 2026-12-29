//! The files in mfg/ against the saved board: a fresh export compared layer by layer, and hole by hole. The files may have been made two
//! ways: with kicad-cli's own options (the Buy it skill's commands: GERBERS and DRILL below, which its text must hold), or with the plot
//! settings kept in the board (KiCad's Plot dialog). The second is tried only when the first does not match whole, always as Gerber, even
//! when the board was last plotted as PDF. Differences count against the way that comes closest. What could not be compared (another
//! KiCad, other options, another origin) is said, and never taken for up to date.
use crate::files::kicad::gerber::excellon::{self, Hole};
use std::collections::HashMap;

/// How the Buy it skill exports (its SKILL.md holds these very words: a test compares them), so the review looks for the same files.
pub const GERBERS: &str = "pcb export gerbers";
pub const DRILL: &str = "pcb export drill --format excellon --excellon-units mm --excellon-separate-th";
/// The layers compared; the others (silkscreen, paste, fabrication) are not exported for it.
const LAYERS: [&str; 2] = ["--layers", "*.Cu,*.Mask,Edge.Cuts"];
/// A file's name and text.
pub type File = (String, String);

/// What the comparison found: the layers that differ, why something could not be compared, and how many layers were compared whole.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found { pub differ: Vec<String>, pub unknown: Vec<String>, pub same: usize }

/// A Gerber's layer as the board names it: by its X2 function (also written as a comment when X2 is off; a renamed layer has its own file
/// name), else by KiCad's file name or the Protel extension. None for a layer that is not compared.
pub fn layer(name: &str, text: &str) -> Option<String> {
    let ext = name.rsplit_once('.').map(|x| x.1.to_ascii_lowercase()).unwrap_or_default();
    if matches!(ext.as_str(), "drl" | "xln" | "gbrjob" | "csv" | "pdf" | "txt" | "zip") { return None }
    if let Some(f) = text.lines().take(40).find_map(|l| l.split("TF.FileFunction,").nth(1)) {
        let p: Vec<&str> = f.trim_end_matches(['%', '*']).split(',').collect();
        return match p[0] {
            "Copper" => match (p.get(2).copied(), p.get(1).and_then(|l| l.strip_prefix('L')?.parse::<u32>().ok())) { (Some("Top"), _) => Some("F.Cu".into()), (Some("Bot"), _) => Some("B.Cu".into()), (_, Some(n)) if n > 1 => Some(format!("In{}.Cu", n - 1)), _ => None },
            "Soldermask" => Some(if p.contains(&"Bot") { "B.Mask" } else { "F.Mask" }.into()),
            "Profile" => Some("Edge.Cuts".into()),
            _ => None,
        };
    }
    let stem = name.rsplit_once('.').map_or(name, |x| x.0); let key = stem.rsplit_once('-').map_or(stem, |x| x.1);
    let inner = |n: &str| n.parse::<u32>().ok().filter(|n| *n > 0).map(|n| format!("In{n}.Cu"));
    match key {
        "F_Cu" | "B_Cu" | "F_Mask" | "B_Mask" | "Edge_Cuts" => return Some(key.replace('_', ".")),
        _ => if let Some(l) = key.strip_prefix("In").and_then(|k| k.strip_suffix("_Cu")).and_then(inner) { return Some(l) }
    }
    match ext.as_str() { "gtl" => Some("F.Cu".into()), "gbl" => Some("B.Cu".into()), "gts" => Some("F.Mask".into()), "gbs" => Some("B.Mask".into()), "gm1" | "gko" => Some("Edge.Cuts".into()), e => e.strip_prefix('g').and_then(inner) }
}
/// The KiCad that wrote a Gerber: its version, however the attributes were written; "" when no KiCad says so.
fn version(t: &str) -> String {
    let head = || t.lines().take(40);
    head().find_map(|l| l.split("GenerationSoftware,KiCad,Pcbnew,").nth(1)).map(|v| v.trim_end_matches(['%', '*']).to_string())
        .or_else(|| head().find_map(|l| l.split("Created by KiCad (PCBNEW ").nth(1)?.split(')').next().map(str::to_string))).unwrap_or_default()
}
/// Coordinate format and units: lines are comparable only between Gerbers that share them.
fn format(t: &str) -> Vec<&str> { t.lines().filter(|l| l.starts_with("%FS") || l.starts_with("%MO")).collect() }
/// The options that show in a set as a whole: X2 attributes (as such, as comments, none), nets on the copper, aperture macros.
fn style(set: &[(String, &str)]) -> (u8, bool, bool) {
    let any = |f: &dyn Fn(&str) -> bool| set.iter().any(|(_, t)| t.lines().any(|l| f(l)));
    (if any(&|l| l.starts_with("%TF.")) { 2 } else if any(&|l| l.starts_with("G04 #@! TF.")) { 1 } else { 0 }, any(&|l| l.contains("TO.N,")), any(&|l| l.starts_with("%AM")))
}
/// The drawing alone: no dates, comments, program or project name.
fn body(t: &str) -> impl Iterator<Item = &str> { t.lines().filter(|l| !l.starts_with("G04") && !["TF.CreationDate", "TF.GenerationSoftware", "TF.ProjectId"].iter().any(|k| l.contains(k))) }
/// The points of a drawing, in its own units and order.
fn points(t: &str) -> Vec<(i64, i64)> {
    let (mut x, mut y, mut v) = (0, 0, vec![]);
    for l in t.lines().filter(|l| l.starts_with(['X', 'Y']) && ["D01*", "D02*", "D03*"].iter().any(|d| l.ends_with(d))) {
        let word = |k: char| l.split_once(k).and_then(|(_, r)| r[..r.find(|c: char| c != '-' && !c.is_ascii_digit()).unwrap_or(r.len())].parse::<i64>().ok());
        x = word('X').unwrap_or(x); y = word('Y').unwrap_or(y); v.push((x, y));
    }
    v
}
/// Whether two outlines are the same drawing at another place.
fn moved(a: &str, b: &str) -> bool {
    let (a, b) = (points(a), points(b));
    let Some((p, q)) = a.first().zip(b.first()) else { return false };
    let d = (q.0 - p.0, q.1 - p.1);
    d != (0, 0) && a.len() == b.len() && a.iter().zip(&b).all(|(p, q)| (q.0 - p.0, q.1 - p.1) == d)
}

/// The set in mfg/ against one export.
#[derive(Default)]
struct Way { same: Vec<String>, differ: Vec<String>, unlike: Vec<String>, why: Vec<String>, gone: Vec<String> }
impl Way { fn whole(&self) -> bool { !self.same.is_empty() && self.differ.is_empty() && self.unlike.is_empty() && self.gone.is_empty() && self.why.is_empty() } }
fn layers(files: &[File]) -> Vec<(String, &str)> { files.iter().filter_map(|(n, t)| Some((layer(n, t)?, t.as_str()))).collect() }
/// `gone`: a layer the export lacks is no longer on the board (else that export just leaves it out).
fn against(fresh: &[File], kept: &[File], gone: bool) -> Way {
    let (a, b) = (layers(fresh), layers(kept)); let mut w = Way::default();
    let of = |key: &str| a.iter().find(|(k, _)| k == key).map(|x| x.1);
    let options = style(&a) != style(&b);
    let shifted = b.iter().any(|(k, t)| k == "Edge.Cuts" && of(k).is_some_and(|f| format(f) == format(t) && moved(f, t)));
    let mut old = String::new(); let mut other = options;
    for (key, k) in &b {
        let key = key.clone();
        let Some(f) = of(&key) else { if gone { w.gone.push(key) } else { w.unlike.push(key) } continue };
        if version(f) != version(k) {
            old = version(k); if old.is_empty() { old = "another program".into() } else { old = format!("KiCad {old}") }
            // another KiCad's apertures and fills are its own: only the outline's points say something
            let sorted = |t: &str| { let mut p = points(t); p.sort_unstable(); p };
            if key == "Edge.Cuts" && format(f) == format(k) && !shifted && sorted(f) != sorted(k) { w.differ.push(key) } else { w.unlike.push(key) }
        }
        else if format(f) != format(k) { other = true; w.unlike.push(key) }
        else if options || shifted { w.unlike.push(key) }
        else if body(f).eq(body(k)) { w.same.push(key) } else { w.differ.push(key) }
    }
    if !old.is_empty() { w.why.push(format!("made by {old}, whose drawings differ from this KiCad's, so only the outline and the holes could be compared")) }
    else if shifted { w.why.push("drawn from another origin than the board's".into()) }
    else if other { w.why.push("made with other Gerber options than the board's".into()) }
    w
}

/// A hole: its place (a slot's two ends, ordered) and size in nm, and whether it is plated (None: its file does not say).
#[derive(Clone, Copy, Debug)]
struct H { a: (i64, i64), b: (i64, i64), d: i64, plated: Option<bool>, span: Option<(u32, u32)> }
/// Every hole of a set of Excellon files, whatever their units and however they are split; Err names a file that could not be read whole.
fn holes(files: &[File]) -> Result<Vec<H>, String> {
    let nm = |v: f64| (v * 1e6).round() as i64; let mut v = vec![];
    for (name, t) in files {
        let d = excellon::parse(t);
        if !d.errors.is_empty() || (d.holes.is_empty() && !t.contains("M48")) { return Err(format!("the drill file {name} could not be read whole")) }
        let fallback = d.file_plating(name);
        v.extend(d.holes.iter().map(|(h, _, tool)| {
            let (a, b, dia) = match h { Hole::Drill { c, d } => (*c, *c, *d), Hole::Slot { a, b, d } => (*a, *b, *d) };
            let (a, b) = ((nm(a.0), nm(a.1)), (nm(b.0), nm(b.1)));
            H { a: a.min(b), b: a.max(b), d: nm(dia), plated: tool.or(fallback), span: d.span }
        }));
    }
    Ok(v)
}
/// Whether two sets of holes are the same with `kept` moved by `by` (3 µm: files in inches round to 2.54 µm).
fn same_holes(fresh: &[H], kept: &[H], by: (i64, i64)) -> bool {
    const TOL: i64 = 3_000; const CELL: i64 = 10_000;
    if fresh.len() != kept.len() { return false }
    let near = |p: (i64, i64), q: (i64, i64)| (p.0 - q.0).abs() <= TOL && (p.1 - q.1).abs() <= TOL;
    let mut at: HashMap<(i64, i64), Vec<&H>> = HashMap::new();
    for h in fresh { at.entry((h.a.0.div_euclid(CELL), h.a.1.div_euclid(CELL))).or_default().push(h) }
    kept.iter().all(|k| {
        let mv = |p: (i64, i64)| (p.0 - by.0, p.1 - by.1); let (p, q) = (mv(k.a), mv(k.b)); let c = (p.0.div_euclid(CELL), p.1.div_euclid(CELL));
        (-1..=1).flat_map(|i| (-1..=1).map(move |j| (c.0 + i, c.1 + j))).any(|c| at.get_mut(&c).is_some_and(|v| {
            // (a slot's ends can come in either order when rounding makes them level)
            let hit = v.iter().position(|h| ((near(h.a, p) && near(h.b, q)) || (near(h.a, q) && near(h.b, p)))
                && (h.d - k.d).abs() <= TOL && (h.plated.is_none() || k.plated.is_none() || h.plated == k.plated)
                && (h.span.is_none() || k.span.is_none() || h.span == k.span));
            hit.map(|i| v.swap_remove(i)).is_some()
        }))
    })
}
fn corner(v: &[H]) -> (i64, i64) { (v.iter().map(|h| h.a.0).min().unwrap_or(0), v.iter().map(|h| h.a.1.min(h.b.1)).min().unwrap_or(0)) }

/// The board's kept plot settings.
struct Plot<'a>(&'a str);
impl<'a> Plot<'a> {
    fn of(board: &'a str) -> Self { Plot(board.find("(pcbplotparams").map_or("", |i| { let t = &board[i..]; t.find("(outputdirectory").map_or(t, |e| &t[..e]) })) }
    fn get(&self, key: &str) -> &'a str { let k = format!("({key} "); self.0.find(&k).map_or("", |i| { let t = &self.0[i + k.len()..]; t[..t.find(')').unwrap_or(0)].trim() }) }
    /// The layers drawn on every other one, as kicad-cli takes them.
    fn common(&self) -> Vec<String> {
        const ODD: [&str; 14] = ["F.Mask", "B.Mask", "F.SilkS", "B.SilkS", "F.Adhes", "B.Adhes", "F.Paste", "B.Paste", "Dwgs.User", "Cmts.User", "Eco1.User", "Eco2.User", "Edge.Cuts", "Margin"];
        let words: Vec<u32> = self.get("plot_on_all_layers_selection").trim_start_matches("0x").split('_').filter_map(|w| u32::from_str_radix(w, 16).ok()).collect();
        // (four words: KiCad 9's numbering and later; an older board's is another)
        if words.len() != 4 { return vec![] }
        (0..64usize).filter(|b| words[3 - b / 32] >> (b % 32) & 1 == 1).filter_map(|b| match b { 0 => Some("F.Cu".into()), 2 => Some("B.Cu".into()), b if b % 2 == 0 => Some(format!("In{}.Cu", b / 2 - 1)), b => ODD.get(b / 2).map(|s| s.to_string()) }).collect()
    }
    /// The export with the board's settings, as Gerber; None when it would draw what kicad-cli's own options draw.
    fn args(&self) -> Option<Vec<String>> {
        let yes = |k: &str| self.get(k) == "yes"; let mut a: Vec<String> = vec![];
        if self.get("usegerberattributes") == "no" { a.push("--no-x2".into()) }
        if self.get("usegerberadvancedattributes") == "no" { a.push("--no-netlist".into()) }
        if yes("disableapertmacros") { a.push("--disable-aperture-macros".into()) }
        if yes("useauxorigin") { a.push("--use-drill-file-origin".into()) }
        if yes("plotframeref") { a.push("--include-border-title".into()) }
        if self.get("gerberprecision") == "5" { a.extend(["--precision".into(), "5".into()]) }
        let c = self.common(); if !c.is_empty() { a.extend(["--common-layers".into(), c.join(",")]) }
        if self.get("outputformat") == "1" {
            let set = |k: &str, plain: f64| self.get(k).parse::<f64>().is_ok_and(|v| v != plain);
            let all = self.get("plot_on_all_layers_selection").chars().any(|c| !matches!(c, '0' | 'x' | '_'));
            return (!a.is_empty() || all || yes("plotinvisibletext") || set("dashed_line_dash_ratio", 12.0) || set("dashed_line_gap_ratio", 3.0)).then(|| vec!["--board-plot-params".into()])
        }
        if a.is_empty() { return None }
        a.extend(LAYERS.map(String::from)); Some(a)
    }
}
/// The board's drill and place origin, as an offset of Gerber coordinates (nm).
fn origin(board: &str) -> (i64, i64) {
    let v: Vec<f64> = board.split_once("(aux_axis_origin ").and_then(|(_, t)| t.split(')').next()).unwrap_or("").split_whitespace().filter_map(|x| x.parse().ok()).collect();
    match v[..] { [x, y] => ((-x * 1e6).round() as i64, (y * 1e6).round() as i64), _ => (0, 0) }
}

/// The files of a set in mfg/ (`kept`) against the board (its text). `export` runs kicad-cli with these arguments and answers its files.
pub fn compare(board: &str, kept: &[File], mut export: impl FnMut(&[String]) -> Result<Vec<File>, String>) -> Result<Found, String> {
    let words = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
    let mut a = words(GERBERS); a.extend(LAYERS.map(String::from));
    let mut way = against(&export(&a)?, kept, true); let mut aux = false;
    let plot = Plot::of(board); let whole = way.whole(); let gone = std::mem::take(&mut way.gone);
    if !whole { if let Some(own) = plot.args() {
        let mut a = words(GERBERS); a.extend(own);
        let w = against(&export(&a)?, kept, false);
        // the closest way: the one that could compare the most, then with the most alike
        let rank = |w: &Way| (w.same.len() + w.differ.len(), w.same.len());
        if rank(&w) > rank(&way) { aux = plot.get("useauxorigin") == "yes"; way = w }
    } }
    // (a layer no longer on the board counts whichever way is closest)
    way.unlike.retain(|l| !gone.contains(l));
    let mut out = Found { same: way.same.len(), differ: way.differ, unknown: way.why };
    out.differ.extend(gone);
    if layers(kept).is_empty() { out.unknown.push("with no layer that could be recognised".into()) }
    else if out.unknown.is_empty() && !way.unlike.is_empty() { out.unknown.push(format!("with layers the board's plot settings leave out ({})", way.unlike.join(", "))) }
    let drills: Vec<File> = kept.iter().filter(|(n, _)| is_drill(n)).cloned().collect();
    if !drills.is_empty() {
        let fresh = holes(&export(&words(DRILL))?.into_iter().filter(|(n, _)| is_drill(n)).collect::<Vec<_>>())?;
        match holes(&drills) {
            Err(e) => out.unknown.push(format!("not wholly readable: {e}")),
            Ok(k) => {
                let (o, known) = (origin(board), out.same > 0); let at = if aux { o } else { (0, 0) };
                let (f, c) = (corner(&fresh), corner(&k));
                if same_holes(&fresh, &k, at) || (!known && same_holes(&fresh, &k, o)) {}
                else if !same_holes(&fresh, &k, (c.0 - f.0, c.1 - f.1)) { out.differ.push("the holes".into()) }
                else if known { out.differ.push("the holes (drawn from another origin than the Gerbers)".into()) }
                else { out.unknown.push("with holes drawn from another origin than the board's".into()) }
            }
        }
    }
    Ok(out)
}
pub fn is_drill(n: &str) -> bool { n.ends_with(".drl") || n.ends_with(".xln") }
/// A folder's Gerbers (the compared layers) and drill files.
pub fn read(d: &std::path::Path) -> Vec<File> {
    std::fs::read_dir(d).map(|r| r.flatten().filter_map(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        if ["gbrjob", "csv", "pdf", "zip", "step"].iter().any(|x| n.to_ascii_lowercase().ends_with(&format!(".{x}"))) || !e.path().is_file() { return None }
        let t = String::from_utf8_lossy(&std::fs::read(e.path()).ok()?).into_owned();
        (is_drill(&n) || layer(&n, &t).is_some()).then_some((n, t))
    }).collect()).unwrap_or_default()
}
/// The layers a folder's Gerbers are, by what each says at its start: for files whose names do not tell.
pub fn layers_in(d: &std::path::Path) -> Vec<String> {
    use std::io::Read;
    std::fs::read_dir(d).map(|r| r.flatten().filter_map(|e| {
        let mut b = vec![]; std::fs::File::open(e.path()).ok()?.take(4096).read_to_end(&mut b).ok()?;
        layer(&e.file_name().to_string_lossy(), &String::from_utf8_lossy(&b))
    }).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    /// How a set is made: X2 attributes, their nets, digits, KiCad, origin (mm), extension by layer or .gbr, the first track's width.
    #[derive(Clone)]
    struct Set { x2: bool, nets: bool, digits: u32, kicad: &'static str, at: i64, wide: f64, fill: i64, extra: &'static str }
    const PLAIN: Set = Set { x2: true, nets: true, digits: 6, kicad: "10.99.0-bp.17.4", at: 0, wide: 0.2, fill: 5, extra: "" };
    fn gerber(s: &Set, function: &str, draw: &str) -> String {
        let q = |t: &str| if s.x2 { format!("%{t}*%\n") } else { format!("G04 #@! {t}*\n") };
        format!("{}{}{}{}%FSLAX4{d}Y4{d}*%\nG04 Created by KiCad (PCBNEW {}) date 2026-12-26 12:00:00*\n%MOMM*%\n{}{draw}{}M02*\n", q(&format!("TF.GenerationSoftware,KiCad,Pcbnew,{}", s.kicad)), q("TF.CreationDate,2026-12-26T12:00:00"), q("TF.ProjectId,a,b,rev"), q(&format!("TF.FileFunction,{function}")),
            s.kicad, if s.nets && function.starts_with("Copper") { q("TO.N,GND") } else { String::new() }, s.extra, d = s.digits)
    }
    fn gerbers(s: &Set) -> Vec<File> {
        let k = 10i64.pow(s.digits); let p = |x: i64, y: i64, d: &str| format!("X{}Y{}D0{d}*\n", (x + s.at) * k, (y - s.at) * k);
        let track = format!("%ADD10C,{:.6}*%\nD10*\n{}{}", s.wide, p(1, -1, "2"), p(9, -1, "1"));
        let fill = format!("G36*\n{}{}{}G37*\n", p(1, -2, "2"), p(s.fill, -2, "1"), p(1, -4, "1"));
        let edge = format!("{}{}{}", p(0, 0, "2"), p(10, 0, "1"), p(10, -10, "1"));
        vec![("b-Top Layer.gtl".into(), gerber(s, "Copper,L1,Top", &track)), ("b-L2GND.g1".into(), gerber(s, "Copper,L2,Inr", &fill)), ("b-B_Cu.gbl".into(), gerber(s, "Copper,L3,Bot", &p(3, -3, "3"))),
            ("b-F_Mask.gts".into(), gerber(s, "Soldermask,Top", &p(3, -3, "3"))), ("b-Edge_Cuts.gm1".into(), gerber(s, "Profile,NP", &edge))]
    }
    const PTH: &str = "M48\n; #@! TF.FileFunction,Plated,1,3,PTH\nFMAT,2\nMETRIC\nT1C0.300\nT2C1.000\n%\nG90\nG05\nT1\nX142.29Y-100.25\nX142.75Y-81.0\nT2\nX150.0Y-90.0G85X150.0Y-92.0\nM30\n";
    const NPTH: &str = "M48\n; #@! TF.FileFunction,NonPlated,1,3,NPTH\nFMAT,2\nMETRIC\nT1C1.500\n%\nG90\nG05\nT1\nX130.0Y-70.0\nM30\n";
    /// The same holes in inches, in one file, the slot routed the other way round.
    const INCH: &str = "M48\n; #@! TF.FileFunction,MixedPlating,1,3\nFMAT,2\nINCH\nT1C0.0118\nT2C0.0394\nT3C0.0591\n%\nG90\nG05\nT1\nX5.602Y-3.9469\nX5.6201Y-3.189\nT2\nG00X5.9055Y-3.622\nM15\nG01X5.9055Y-3.5433\nM16\nT3\nX5.1181Y-2.7559\nM30\n";
    fn drills() -> Vec<File> { vec![("b-PTH.drl".into(), PTH.into()), ("b-NPTH.drl".into(), NPTH.into())] }
    fn board(plot: &str) -> String { format!("(kicad_pcb\n(setup\n(aux_axis_origin 100 50)\n(pcbplotparams\n{plot}\n(outputdirectory \"\")\n)\n)\n)") }
    const OWN: &str = "(usegerberattributes no)(useauxorigin yes)(outputformat 1)";
    fn own() -> Set { Set { x2: false, at: 7, ..PLAIN } }
    /// The comparison of `kept` with a board that exports `now` plainly and `own` with its settings; with the arguments of every export.
    fn run(plot: &str, kept: &[File], now: &Set, own: &Set) -> (Found, Vec<String>) {
        let mut asked = vec![];
        let f = compare(&board(plot), kept, |a| {
            asked.push(a.join(" "));
            Ok(if a[2] == "drill" { drills() } else if a.join(" ") == format!("{GERBERS} {}", LAYERS.join(" ")) { gerbers(now) } else { gerbers(own) })
        }).unwrap();
        (f, asked)
    }
    fn differ(f: &Found) -> Vec<&str> { f.differ.iter().map(String::as_str).collect() }

    #[test] fn fresh_files_are_quiet_made_either_way_and_the_second_export_runs_only_when_needed() {
        let (f, asked) = run(OWN, &gerbers(&PLAIN), &PLAIN, &own());
        assert_eq!(f, Found { same: 5, ..Default::default() }, "the skill's files, renamed layers among them"); assert_eq!(asked.len(), 1);
        let (f, asked) = run(OWN, &gerbers(&own()), &PLAIN, &own());
        assert_eq!(f, Found { same: 5, ..Default::default() }, "the board's own settings: X2 off, another origin"); assert_eq!(asked[1], format!("{GERBERS} --board-plot-params"));
    }
    #[test] fn a_change_is_noticed_on_its_layer_only_whichever_way_the_files_were_made() {
        let wide = |s: Set| Set { wide: 0.3, ..s }; let filled = |s: Set| Set { fill: 6, ..s };
        for kept in [PLAIN, own()] {
            let (f, _) = run(OWN, &gerbers(&kept), &wide(PLAIN), &wide(own())); assert_eq!((differ(&f), f.unknown.len(), f.same), (vec!["F.Cu"], 0, 4));
            let (f, _) = run(OWN, &gerbers(&kept), &filled(PLAIN), &filled(own())); assert_eq!((differ(&f), f.unknown.len()), (vec!["In1.Cu"], 0), "one zone refilled");
        }
        // a board whose settings draw what the plain export draws is exported once
        let (f, asked) = run("(usegerberattributes yes)(outputformat 1)", &gerbers(&PLAIN), &wide(PLAIN), &PLAIN); assert_eq!((differ(&f), asked.len()), (vec!["F.Cu"], 1));
    }
    #[test] fn a_board_last_plotted_as_pdf_is_exported_as_gerber() {
        let pdf = "(plot_on_all_layers_selection 0x00000000_00000000_00000000_02000000)(usegerberattributes no)(usegerberadvancedattributes no)(plotframeref yes)(outputformat 4)";
        let s = Set { x2: false, nets: false, ..PLAIN };
        let (f, asked) = run(pdf, &gerbers(&s), &PLAIN, &s);
        assert_eq!(f, Found { same: 5, ..Default::default() });
        assert_eq!(asked[1], format!("{GERBERS} --no-x2 --no-netlist --include-border-title --common-layers Edge.Cuts {}", LAYERS.join(" ")));
        let (f, _) = run(pdf, &gerbers(&s), &Set { wide: 0.3, ..PLAIN }, &Set { wide: 0.3, ..s.clone() }); assert_eq!(differ(&f), ["F.Cu"]);
    }
    #[test] fn what_cannot_be_compared_is_said_and_is_never_a_difference() {
        let says = |kept: Set, w: &str| { let (f, _) = run(OWN, &gerbers(&kept), &PLAIN, &own()); assert!(f.differ.is_empty() && f.unknown.len() == 1 && f.unknown[0].contains(w), "{w}: {f:?}") };
        says(Set { kicad: "9.0.2", wide: 0.3, ..PLAIN }, "made by KiCad 9.0.2");
        says(Set { digits: 5, ..PLAIN }, "other Gerber options"); says(Set { nets: false, ..PLAIN }, "other Gerber options");
        says(Set { extra: "%AMMacro1*%\n", ..PLAIN }, "other Gerber options"); says(Set { at: 3, ..PLAIN }, "another origin");
        // another KiCad's outline still tells
        let mut old = gerbers(&Set { kicad: "9.0.2", ..PLAIN }); old[4].1 = old[4].1.replace("X10000000Y-10000000", "X10000000Y-12000000");
        let (f, _) = run(OWN, &old, &PLAIN, &own()); assert_eq!((differ(&f), f.unknown.len()), (vec!["Edge.Cuts"], 1));
        // files that are no Gerbers, and an export that failed
        let (f, _) = run(OWN, &[("b-F_Cu.gtl".into(), "%PDF-1.5\n".into())], &PLAIN, &own()); assert!(!f.unknown.is_empty() && f.same == 0, "{f:?}");
        assert!(compare(&board(OWN), &gerbers(&PLAIN), |_| Err("no".into())).is_err());
    }
    #[test] fn a_layer_missing_in_the_set_or_gone_from_the_board() {
        let mut k = gerbers(&PLAIN); k.remove(1);
        let (f, _) = run(OWN, &k, &PLAIN, &own()); assert_eq!((f.same, f.differ.len(), f.unknown.len()), (4, 0, 0), "what is missing is the outputs check's to say (checks.rs)");
        k.push(("b-In7_Cu.g7".into(), gerber(&PLAIN, "Copper,L8,Inr", ""))); let (f, _) = run(OWN, &k, &PLAIN, &own()); assert_eq!(differ(&f), ["In7.Cu"]);
    }
    #[test] fn holes_compare_whatever_the_units_and_files_and_a_changed_one_is_noticed() {
        let with = |d: Vec<File>, s: &Set| { let mut k = gerbers(s); k.extend(d); run(OWN, &k, &PLAIN, &own()).0 };
        let quiet = Found { same: 5, ..Default::default() }; let one = |t: String| vec![("b.drl".to_string(), t)];
        assert_eq!(with(drills(), &PLAIN), quiet); assert_eq!(with(one(INCH.into()), &PLAIN), quiet, "inches, one file, a routed slot");
        let marked = INCH.replace("T3C", "; #@! TA.AperFunction,NonPlated,NPTH,ComponentDrill\nT3C");
        assert_eq!(with(one(marked.clone()), &PLAIN), quiet);
        assert_eq!(differ(&with(one(marked.replace("NonPlated", "Plated")), &PLAIN)), ["the holes"]);
        assert_eq!(differ(&with(one(INCH.replace("MixedPlating,1,3", "MixedPlating,1,2")), &PLAIN)), ["the holes"]);
        assert_eq!(with(one(INCH.replace("MixedPlating,1,3", "MixedPlating,3,1")), &PLAIN), quiet);
        // the drill origin of the board (100, 50) with the Gerbers' own way
        let at = |t: &str| t.replace("X142.29Y-100.25", "X42.29Y-50.25").replace("X142.75Y-81.0", "X42.75Y-31.0").replace("X150.0Y-90.0G85X150.0Y-92.0", "X50.0Y-40.0G85X50.0Y-42.0").replace("X130.0Y-70.0", "X30.0Y-20.0");
        let there = || vec![("b-PTH.drl".to_string(), at(PTH)), ("b-NPTH.drl".to_string(), at(NPTH))];
        assert_eq!(with(there(), &own()), quiet);
        assert!(with(there(), &PLAIN).differ[0].contains("another origin than the Gerbers"));
        for (a, b) in [("C0.300", "C0.350"), ("X142.75", "X142.85"), ("X142.75Y-81.0\n", "")] { assert_eq!(differ(&with(vec![("b-PTH.drl".into(), PTH.replace(a, b)), drills().remove(1)], &PLAIN)), ["the holes"], "{a}") }
        assert_eq!(differ(&with(vec![("b-PTH.drl".into(), PTH.into()), ("b-NPTH.drl".into(), NPTH.replace("NonPlated", "Plated"))], &PLAIN)), ["the holes"], "plated now");
        assert!(with(one("M48\nMETRIC\nT1C0.3\n%\nT1\nXabc\nM30\n".into()), &PLAIN).unknown[0].contains("b.drl"));
    }
    #[test] fn the_buy_skill_exports_with_the_options_the_review_compares_with() {
        let t = include_str!("../../../../deploy/skills/backplane-buy/SKILL.md");
        for c in [GERBERS, DRILL] { assert!(t.contains(&format!("`kicad-cli {c} -o <folder>/ <board>`")), "{c}") }
    }
}
