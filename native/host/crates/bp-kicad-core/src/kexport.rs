//! core/kexport in Rust: where a KiCad 10 copy of a project goes (<home>/exports/...), what kicad-cli's compatibility report says,
//! which words the person consented to, the flags that consent allows, and which folder may be cleared. Pure. Laws `kexport_*`.
use super::{bj::{self, J}, sexpr::{self, Sx}};

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Report { pub lower: Vec<String>, pub drop: Vec<String>, pub block: Vec<String>, pub kept: Vec<String>, pub skip: Vec<String>, /** in the copy, and not drawn by KiCad 10 */ pub undrawn: Vec<String> }
#[derive(Clone, Debug, PartialEq)]
pub struct Paths { pub base: String, pub output: String, pub report: String }

/// KX.hash: FNV over the code points
fn hash(s: &str, h: u32) -> u32 { s.chars().fold(h, |h, c| (h ^ c as u32).wrapping_mul(16777619)) }
/// KX.name: the project's stem
pub fn name(pro: &str) -> String { let f = pro.rsplit(crate::plat::fs::SEPS).next().unwrap_or("project.kicad_pro"); bj::take(f, bj::len(f).saturating_sub(10)) }
/// KX.slug: names in managed paths hold only ASCII letters, numbers, '-' and '_'
pub fn slug(s: &str) -> String { s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect() }
/// KX.paths
pub fn paths(home: &str, pro: &str) -> Paths {
    let base = format!("{home}/exports/{}-{}-{}", slug(&name(pro)), hash(pro, 2166136261), hash(pro, 131));
    Paths { output: format!("{base}/kicad10/"), report: format!("{base}/report.json"), base }
}
/// KX.report: unknown categories need consent
pub fn report(j: &J) -> Report {
    let mut r = Report::default();
    for e in j.get_obj("entries").elems() {
        let text = format!("{}: {} ({})", e.get_str("feature", "Unknown feature"), e.get_str("detail", ""), e.raw("count", "1"));
        match e.get_str("category", "unknown") {
            "lower" => r.lower.push(text), "drop" => r.drop.push(text), "block" => r.block.push(text), "keep" | "kept" => r.kept.push(text), "skip" => r.skip.push(text), "undrawn" => r.undrawn.push(text),
            cat => r.block.push(format!("Unknown report category {cat}: {text}")),
        }
    }
    r
}
/// KX.valid
pub fn valid(j: &J) -> bool { matches!(j.get("entries"), Some(J::Arr(_))) }
impl Report {
    /// Whether the copy differs from the project: files left out or kept beside it are no change of the design.
    pub fn changes(&self) -> bool { !(self.lower.is_empty() && self.drop.is_empty() && self.block.is_empty()) }
    /// KX.block, KX.empty
    pub fn blocked(&self) -> bool { !self.block.is_empty() }
    pub fn empty(&self) -> bool { self.lower.is_empty() && self.drop.is_empty() && self.block.is_empty() && self.kept.is_empty() && self.skip.is_empty() && self.undrawn.is_empty() }
}
/// KX.flags: nothing without consent; `omit` leaves out what can only be approximated
pub fn flags(anyway: bool, omit: bool) -> Vec<&'static str> { if !anyway { vec![] } else if omit { vec!["--force", "--drop-approximations"] } else { vec!["--force"] } }
/// KX.safe: the lexical guard; the IO boundary also checks physical ancestry and refuses links
pub fn safe(base: &str) -> bool {
    base.starts_with('/') && base.contains("/exports/") && !base.contains("/../") && !base.contains("/./") && !base.contains("//") && !base.ends_with('/') && !base.ends_with("/..")
}
/// KX.may_clear
pub fn may_clear(base: &str, marker: bool) -> bool { marker && safe(base) }
/// KX.within: the base is one managed folder under this home
pub fn within(home: &str, base: &str) -> bool {
    let prefix = format!("{home}/exports/");
    let leaf = bj::drop(base, bj::len(&prefix));
    base.starts_with(&prefix) && !leaf.is_empty() && leaf == slug(&leaf)
}
/// KX.clear.allowed
pub fn clear_allowed(inside: bool, base: &str, marker: bool) -> bool { inside && may_clear(base, marker) }
/// KX.may_clear_in
pub fn may_clear_in(home: &str, base: &str, marker: bool) -> bool { clear_allowed(within(home, base), base, marker) }
/// The report in groups, as it is shown: a label and its lines, none that is empty.
pub fn groups(r: &Report) -> Vec<(&'static str, &Vec<String>)> {
    [("Changed for KiCad 10", &r.lower), ("Removed", &r.drop), ("Can't be kept", &r.block), ("Drawn differently by KiCad 10", &r.undrawn), ("Kept beside the copy", &r.kept), ("Not part of this project, left out", &r.skip)].into_iter().filter(|(_, xs)| !xs.is_empty()).collect()
}
/// KX.lines
pub fn lines(r: &Report) -> Vec<String> { groups(r).into_iter().flat_map(|(label, xs)| std::iter::once(label.to_string()).chain(xs.iter().cloned())).collect() }
/// What KiCad 10.0.8 does not draw of the hatched fills it reads and keeps: the symbols with one in the unit and body style that is placed (never
/// in PDF and SVG; on screen only in rectangles and circles), and the polygons on the sheets themselves (nowhere). An ellipse becomes a
/// polygon, or is left out with `omit`.
pub fn hatched(sheets: &[&[u8]], omit: bool) -> (usize, usize) {
    fn filled(x: &Sx, omit: bool) -> bool { x.get("fill").attr("type").ends_with("hatch") && !(omit && x.name().starts_with("ellipse")) }
    let one = |s: &str| if s.is_empty() { "1".to_string() } else { s.to_string() };
    let (mut symbols, mut polygons) = (0, 0);
    for b in sheets {
        if !b.windows(5).any(|w| w == b"hatch") { continue }
        let root = sexpr::parse(b); let library = root.get("lib_symbols");
        polygons += root.args().iter().filter(|x| matches!(x.name(), "polyline" | "ellipse") && filled(x, omit)).count();
        symbols += root.all("symbol").filter(|s| {
            let key = Some(s.attr("lib_name")).filter(|n| !n.is_empty()).unwrap_or(s.attr("lib_id"));
            let (unit, style) = (one(s.attr("unit")), one(Some(s.attr("body_style")).filter(|n| !n.is_empty()).unwrap_or(s.attr("convert"))));
            let Some(l) = library.all("symbol").find(|l| l.arg(0) == key) else { return false };
            l.all("symbol").filter(|u| {
                let mut at = u.arg(0).rsplit('_'); let (b, n) = (at.next().unwrap_or(""), at.next().unwrap_or(""));
                (n == "0" || n == unit) && (b == "0" || b == style)
            }).any(|u| u.args().iter().any(|x| filled(x, omit)))
        }).count();
    }
    (symbols, polygons)
}
/// The report with what KiCad 10 keeps and does not draw, which kicad-cli's report does not say.
pub fn with_hatched(report: J, (symbols, polygons): (usize, usize)) -> J {
    let entry = |feature: &str, detail: &str, n: usize| J::obj(&[("category", J::str("undrawn")), ("feature", J::str(feature)), ("detail", J::str(detail)), ("count", J::Num(n.to_string()))]);
    let mut more = vec![];
    if symbols > 0 { more.push(entry("Hatched fills in symbols", "They stay in the copy, but KiCad 10 doesn't draw them in PDF and SVG files. Polygons and ellipses also lose the hatching on screen.", symbols)); }
    if polygons > 0 { more.push(entry("Hatched polygons and ellipses on the sheet", "The fill stays in the copy, but KiCad 10 doesn't draw the hatching.", polygons)); }
    match report {
        J::Obj(f) if !more.is_empty() => J::Obj(f.into_iter().map(|(k, v)| match v { J::Arr(mut a) if k == "entries" => { a.append(&mut more); (k, J::Arr(a)) } v => (k, v) }).collect()),
        r => r,
    }
}
/// KX.signature: consent follows the relevant report entries, ignoring future metadata
pub fn signature(j: &J) -> String { J::Arr(lines(&report(j)).into_iter().map(J::Str).collect()).show() }
/// KX.success
pub fn success(path: &str) -> String { format!("Exported a KiCad 10 copy to {path}. Changes made there don't come back into this project.") }
/// Said with the report, before anyone agrees to the export, and not again after it.
pub const CHECKS: &str = "KiCad 10 checks some things differently, so its ERC and DRC can show other findings on the same design.";

#[cfg(test)]
mod tests {
    use super::*;
    fn obj(s: &str) -> J { bj::parse(s).unwrap_or(J::Null) }
    fn sample() -> J { obj(r#"{"entries":[{"category":"lower","feature":"Text","detail":"Converted","count":2},{"category":"drop","feature":"Data","detail":"Removed","count":1},{"category":"keep","feature":"Companion","detail":"board.backplane.json","count":1}],"future":true}"#) }
    fn blocked() -> Report { report(&obj(r#"{"entries":[{"category":"block","feature":"Line endings","detail":"Not representable","count":1}]}"#)) }
    fn rep(l: &[&str], d: &[&str], b: &[&str]) -> Report { let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect(); Report { lower: v(l), drop: v(d), block: v(b), ..Default::default() } }
    #[test] fn kexport_no_unconsented_force() { for r in [Report::default(), blocked(), report(&sample()), rep(&["a"], &["b"], &["c"])] { assert!(flags(false, r.blocked()).is_empty()) } }
    #[test] fn hatching_kicad_10_does_not_draw_is_counted() {
        let fill = |k: &str, t: &str| format!("({k} (fill (type {t}) (color 0 0 0 0)))");
        let sheet = format!(r#"(kicad_sch (lib_symbols (symbol "A:x" (symbol "x_1_1" {}) (symbol "x_2_1" {}) (symbol "x_1_2" {})) (symbol "x_1" (symbol "x_1_0_1" {})) (symbol "A:plain" (symbol "plain_1_1" {})))
            (symbol (lib_id "A:x") (unit 1)) (symbol (lib_id "A:x") (unit 2)) (symbol (lib_id "A:x") (unit 1) (body_style 2)) (symbol (lib_name "x_1") (lib_id "A:x") (unit 3)) (symbol (lib_id "A:plain") (unit 1))
            {} {} {} {})"#, fill("rectangle", "hatch"), fill("rectangle", "outline"), fill("ellipse", "cross_hatch"), fill("circle", "reverse_hatch"), fill("rectangle", "background"),
            fill("polyline", "cross_hatch"), fill("ellipse", "hatch"), fill("rectangle", "hatch"), fill("polyline", "none"));
        assert_eq!(hatched(&[sheet.as_bytes()], false), (3, 2)); assert_eq!(hatched(&[sheet.as_bytes()], true), (2, 1)); assert_eq!(hatched(&[b"(kicad_sch)", b""], false), (0, 0));
        let r = with_hatched(obj(r#"{"entries":[],"x":1}"#), (3, 0)); assert!(!report(&r).changes() && !report(&r).blocked() && !report(&r).empty());
        assert_eq!(lines(&report(&r)), ["Drawn differently by KiCad 10", "Hatched fills in symbols: They stay in the copy, but KiCad 10 doesn't draw them in PDF and SVG files. Polygons and ellipses also lose the hatching on screen. (3)"]);
        assert_ne!(signature(&r), signature(&obj(r#"{"entries":[]}"#))); assert_eq!(with_hatched(sample(), (0, 0)), sample());
    }
    #[test] fn as_kexport_test_says() {
        assert_eq!(name("/design/My Board.kicad_pro"), "My Board");
        let p = paths("/tmp/bp", "/design/My Board.kicad_pro");
        assert!(p.base.starts_with("/tmp/bp/exports/My-Board-")); assert_eq!(p.output, format!("{}/kicad10/", p.base)); assert_eq!(p.report, format!("{}/report.json", p.base));
        assert_ne!(paths("/tmp/bp", "/a/x.kicad_pro").base, paths("/tmp/bp", "/b/x.kicad_pro").base);
        assert!(report(&obj(r#"{"entries":[]}"#)).empty()); assert!(!valid(&obj(r#"{"future":[]}"#))); assert!(valid(&sample()));
        assert_eq!(lines(&report(&sample())).join("|"), "Changed for KiCad 10|Text: Converted (2)|Removed|Data: Removed (1)|Kept beside the copy|Companion: board.backplane.json (1)");
        assert_eq!(signature(&sample()), signature(&obj(r#"{"entries":[{"category":"lower","feature":"Text","detail":"Converted","count":2},{"category":"drop","feature":"Data","detail":"Removed","count":1},{"category":"keep","feature":"Companion","detail":"board.backplane.json","count":1}],"timestamp":99}"#)));
        assert!(report(&obj(r#"{"entries":[{"category":"future"}]}"#)).blocked()); assert!(blocked().blocked());
        assert!(flags(false, true).is_empty()); assert_eq!(flags(true, false), ["--force"]); assert_eq!(flags(true, true), ["--force", "--drop-approximations"]);
        // a file of another project in the folder: told, and no reason to drop approximations
        let skipped = report(&obj(r#"{"entries":[{"category":"skip","feature":"old.kicad_pcb","detail":"Not this project's board","count":1}]}"#));
        assert!(!skipped.blocked() && !skipped.changes() && report(&sample()).changes()); assert_eq!(flags(true, false), ["--force"]); assert_eq!(lines(&skipped)[0], "Not part of this project, left out");
        assert!(!may_clear(&p.base, false)); assert!(may_clear(&p.base, true)); assert!(!may_clear("/tmp/design", true)); assert!(!may_clear("/tmp/bp/exports/../design", true));
        assert!(!may_clear_in("/tmp/home", "/elsewhere/exports/x", true)); assert!(!may_clear_in("/tmp/home", "/tmp/home/exports/x/y", true)); assert!(!may_clear("/", true));
        assert!(may_clear_in("/tmp/home", "/tmp/home/exports/My-Board-1-2", true));
        assert_eq!(success("/copy/"), "Exported a KiCad 10 copy to /copy/. Changes made there don't come back into this project.");
    }
}
