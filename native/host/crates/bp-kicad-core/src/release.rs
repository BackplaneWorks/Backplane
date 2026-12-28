//! core/release in Rust: a tag's name, the plan of commands that build a release's outputs from KiCad's
//! templates (cad.rs), the manifest, the notes and the `gh release create` command. Pure. Laws `release_*`.
use super::bj::{self, J};
use super::cad;

/// Rel.badc: a character git refuses in a ref name, or whitespace and control characters
fn bad(c: char) -> bool { let u = c as u32; u <= 32 || u == 127 || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\') }
/// Release.valid
pub fn valid(t: &str) -> bool {
    !t.is_empty() && !t.chars().any(bad) && !t.contains("..") && !t.contains("@{") && !t.contains("//") && !t.contains("/.") && t != "@"
        && !t.starts_with('-') && !t.starts_with('/') && !t.starts_with('.') && !t.ends_with(".lock") && !t.ends_with('.') && !t.ends_with('/')
}
/// Release.object_valid: full Git object ids only; an empty refspec would delete a remote tag
pub fn object_valid(s: &str) -> bool { (s.len() == 40 || s.len() == 64) && s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) }

/// Release.stem: the file name without folder or extension
pub fn stem(path: &str) -> String {
    let base = path.rsplit(crate::plat::fs::SEPS).next().unwrap_or(""); let ps: Vec<&str> = base.split('.').collect();
    if ps.len() >= 2 { ps[..ps.len() - 1].join(".") } else { ps[0].to_string() }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Step { pub id: String, pub label: String, pub argv: Vec<String> }
/// Release.defaults: the ids of the outputs on by default
pub fn defaults() -> Vec<&'static str> { cad::OUTS.iter().filter(|o| o.on).map(|o| o.id).collect() }
/// Release.plan_at: the commands of the chosen outputs, in the tool's order, into `out`; those that need a file not given are left out
pub fn plan_at(ids: &[&str], out: &str, cli: &str, pcb: &str, sch: &str) -> Vec<Step> {
    let name = if pcb.is_empty() { stem(sch) } else { stem(pcb) };
    let vars = [("cli", cli), ("pcb", pcb), ("sch", sch), ("out", out), ("name", name.as_str())];
    cad::OUTS.iter().filter(|o| ids.contains(&o.id) && !(pcb.is_empty() && o.argv.contains(&"{pcb}")) && !(sch.is_empty() && o.argv.contains(&"{sch}")))
        .map(|o| Step { id: o.id.into(), label: o.label.into(), argv: cad::fill(o.argv, &vars) }).collect()
}
/// A drawing of the release's manufacturing drawing package
#[derive(Clone, Debug, PartialEq)]
pub struct Drawing { pub kind: &'static str, pub title: &'static str, pub file: String }
/// Release.drawing_kinds: the package in the order a fabricator reads it: (kind, title, the end of its file's name)
pub const DRAWINGS: [(&str, &str, &str); 4] = [
    ("fabrication", "Fabrication drawing", "-fabrication.pdf"), ("drill", "Drill drawing", "-drill.pdf"),
    ("assembly-top", "Assembly drawing, top", "-assembly-top.pdf"), ("assembly-bottom", "Assembly drawing, bottom", "-assembly-bottom.pdf"),
];
/// Release.drawing_path: where a drawing of the board `name` goes in the release's folder
pub fn drawing_path(name: &str, kind: &str) -> String { DRAWINGS.iter().find(|d| d.0 == kind).map(|d| format!("drawings/{name}{}", d.2)).unwrap_or_default() }
/// Release.drawings: the drawings among a release's files (those in drawings/), in the package's order
pub fn drawings(files: &[String]) -> Vec<Drawing> {
    DRAWINGS.iter().flat_map(|(kind, title, end)| files.iter().filter(move |f| f.strip_prefix("drawings/").map_or(false, |n| !n.contains('/') && n.len() > end.len() && n.ends_with(end))).map(move |f| Drawing { kind, title, file: f.clone() })).collect()
}
/// Release.manifest: `files` is every output; `drawings` names the drawing package among them; `openFabNotes` are the fabrication notes the
/// board does not answer (printed OPEN on the fabrication drawing, never defaulted); `exportWarnings` are what the exports warned of
pub fn manifest(tag: &str, commit: &str, date: &str, files: &[String], open: &[String], warnings: &[String]) -> String {
    let ds = drawings(files).iter().map(|d| J::obj(&[("kind", J::str(d.kind)), ("title", J::str(d.title)), ("file", J::str(&d.file))])).collect();
    J::obj(&[("tag", J::str(tag)), ("commit", J::str(commit)), ("date", J::str(date)), ("files", J::Arr(files.iter().map(|f| J::str(f)).collect())),
        ("drawings", J::Arr(ds)), ("openFabNotes", J::Arr(open.iter().map(|f| J::str(f)).collect())), ("exportWarnings", J::Arr(warnings.iter().map(|f| J::str(f)).collect()))]).show()
}
/// What an export that worked still warned of: a font that is not installed changes the text on the board, a part's 3D model that is
/// not found leaves the part out, and the command exits 0.
pub fn export_warnings(out: &str) -> Vec<String> {
    let mut found = said_warnings(out);
    found.extend(left_out(out));
    found
}
/// The parts a STEP or GLB was written without, as one line. KiCad says them in two lines each, and a board can have hundreds:
/// "Could not add 3D model for C1." then "File not found: ${KICAD6_3DMODEL_DIR}/a.3dshapes/b.wrl".
fn left_out(out: &str) -> Option<String> {
    let (mut parts, mut files): (Vec<&str>, Vec<(&str, usize)>) = (vec![], vec![]);
    let mut lines = out.lines().map(str::trim).peekable();
    while let Some(l) = lines.next() {
        let Some(part) = l.strip_prefix("Could not add 3D model for ") else { continue };
        let part = part.trim_end_matches('.');
        if !parts.contains(&part) { parts.push(part) }
        let Some(file) = lines.peek().and_then(|n| n.strip_prefix("File not found: ")) else { continue };
        let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
        match files.iter_mut().find(|f| f.0 == name) { Some(f) => f.1 += 1, None => files.push((name, 1)) }
    }
    if parts.is_empty() { return None }
    files.sort_by(|a, b| b.1.cmp(&a.1));
    let lost = if files.is_empty() { String::new() } else { format!(". Model files not found: {}", some(files.iter().map(|(f, n)| if *n > 1 { format!("{f} ({n} times)") } else { f.to_string() }).collect(), 5)) };
    Some(format!("{}{lost}", missing_parts(&parts)))
}
fn some(all: Vec<String>, most: usize) -> String { let more = all.len().saturating_sub(most); let shown = all.into_iter().take(most).collect::<Vec<_>>().join(", "); if more > 0 { format!("{shown} and {more} more") } else { shown } }
/// "the 3D model is missing 2 parts: C1, R4"
pub fn missing_parts(parts: &[&str]) -> String {
    format!("the 3D model is missing {} {}: {}", parts.len(), if parts.len() == 1 { "part" } else { "parts" }, some(parts.iter().map(|p| p.to_string()).collect(), 12))
}
/// The warnings an export says as such, each once.
pub fn said_warnings(out: &str) -> Vec<String> {
    let mut found: Vec<String> = vec![];
    for l in out.lines().map(str::trim) {
        // KiCad stamps the time in front: "04:54:39 AM: Font 'X' not found; substituting 'Y'."
        let said = if l.get(..8).is_some_and(|h| h.eq_ignore_ascii_case("warning:")) { l[8..].trim() } else if l.contains("not found; substituting") { l.find("Font '").map_or(l, |i| &l[i..]) } else { continue };
        if !said.is_empty() && !found.iter().any(|f| f == said) { found.push(said.to_string()) }
    }
    found
}
/// Release.warnings_md: those warnings on the Release page, above the files
pub fn warnings_md(warnings: &[String]) -> String {
    if warnings.is_empty() { return String::new() }
    format!("**Check before ordering**: the exports warned of this\n\n{}\n\n", warnings.iter().map(|w| format!("- {w}")).collect::<Vec<_>>().join("\n"))
}
/// Release.package_md: the drawing package as the Release page shows it: each drawing by its full path (a path opens it), then what is open
pub fn package_md(dir: &str, files: &[String], open: &[String]) -> String {
    let ds = drawings(files);
    if ds.is_empty() { return String::new() }
    let rows: Vec<String> = ds.iter().map(|d| format!("- {}: `{dir}/{}`", d.title, d.file)).collect();
    let open = if open.is_empty() { String::new() } else { format!("\n\nOpen fabrication notes, not in the board (agree them with the fabricator): {}.", open.join(", ")) };
    format!("**Drawings**\n\n{}{open}\n\n", rows.join("\n"))
}
/// Release.released_md: a release already made, from its folder and its manifest's text: the tag, the drawing package, the files. None when
/// the manifest does not read as one.
pub fn released_md(dir: &str, manifest: &str) -> Option<String> {
    let m = bj::parse(manifest)?;
    let (tag, commit) = (m.get_str("tag", ""), m.get_str("commit", ""));
    if tag.is_empty() { return None }
    let list = |k: &str| -> Vec<String> { m.get_obj(k).elems().iter().filter_map(|x| if let J::Str(s) = x { Some(s.clone()) } else { None }).collect() };
    let files = list("files");
    let rows: Vec<String> = files.iter().map(|f| format!("- `{f}`")).collect();
    Some(format!("# {tag}\n\nCommit `{commit}`, made {}.\n\n{}{}**Files** in `{dir}`\n\n{}", m.get_str("date", ""), warnings_md(&list("exportWarnings")), package_md(dir, &files, &list("openFabNotes")), rows.join("\n")))
}
fn sec(title: &str, body: &str) -> String { let b = bj::trim(body); if b.is_empty() { String::new() } else { format!("\n## {title}\n\n{b}\n") } }
/// Release.notes: the tag, the commit, what it is since the previous tag, the checks' summary and the BOM changes
pub fn notes(tag: &str, prev: &str, commit: &str, bom: &str, checks: &str) -> String {
    let since = if prev.is_empty() { "First release.".to_string() } else { format!("Changes since {prev}.") };
    format!("# {tag}\n\nCommit `{commit}`. {since}\n{}{}", sec("Checks", checks), sec("BOM changes", bom))
}
/// Release.gh
pub fn gh(tag: &str, notes: &str, files: &[String]) -> Vec<String> {
    let mut v: Vec<String> = ["gh", "release", "create", tag, "--title", tag, "--notes-file", notes, "--verify-tag"].iter().map(|s| s.to_string()).collect(); v.extend_from_slice(files); v
}
/// Release.command_error
pub fn command_error(label: &str, code: i32, output: &str) -> String {
    if code == 0 { return String::new() }
    let t = bj::trim(output);
    if t.is_empty() { format!("{label} failed (exit {code})") } else { format!("{label} failed (exit {code}): {}", bj::trim(&bj::take(output, 300))) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn tags_as_release_test_says() {
        for t in ["v1.2", "rev-A", "release/2026", "r7", "1", "v1.2-rc.1", "a.b"] { assert!(valid(t), "{t}") }
        for t in ["", "a b", "a..b", "-x", "x.lock", "a~b", "a^b", "a:b", "a?b", "a*b", "a[b", "a\\b", "@", "a@{b", "/x", "x/", "x.", "a//b", ".x", "a/.b", "a\tb", "a\nb"] { assert!(!valid(t), "{t:?}") }
        assert_eq!((stem("/r/a/board.kicad_pcb"), stem("x"), stem("a.b.kicad_sch"), stem("")), ("board".into(), "x".into(), "a.b".into(), "".into()));
    }
    #[test] fn plans_as_release_test_says() {
        assert_eq!(defaults(), ["gerbers", "drill", "cpl", "bom", "sch-pdf", "pcb-pdf", "asm-top", "asm-bottom", "step"]);
        let show = |ss: Vec<Step>| ss.iter().map(|s| format!("{}:{}", s.id, s.argv.join("|"))).collect::<Vec<_>>();
        let out = "/r/.backplane/releases/v1";
        let p = show(plan_at(&["gerbers", "bom", "cpl"], out, "kicad-cli", "/r/a.kicad_pcb", "/r/a.kicad_sch"));
        assert_eq!(p[0], "gerbers:kicad-cli|pcb|export|gerbers|-o|/r/.backplane/releases/v1/gerbers/|/r/a.kicad_pcb"); assert!(p[1].starts_with("cpl:") && p[2].starts_with("bom:") && p[2].contains("${QUANTITY}") && p[2].ends_with("-o|/r/.backplane/releases/v1/a-bom.csv|/r/a.kicad_sch"), "{p:?}");
        assert_eq!(show(plan_at(&["gerbers", "bom", "sch-pdf", "step"], out, "kicad-cli", "/r/a.kicad_pcb", "")).iter().map(|s| s.split(':').next().unwrap().to_string()).collect::<Vec<_>>(), ["gerbers", "step"]);
        assert_eq!(show(plan_at(&["cpl", "sch-pdf"], out, "kicad-cli", "", "/r/x.kicad_sch")), ["sch-pdf:kicad-cli|sch|export|pdf|-o|/r/.backplane/releases/v1/x-schematic.pdf|/r/x.kicad_sch"]);
        assert!(plan_at(&[], out, "kicad-cli", "/r/a.kicad_pcb", "").is_empty());
    }
    #[test] fn a_missing_font_is_told_though_the_export_worked() {
        let blood = "warning: font 'Lato' is not installed: drawn with the letters stored in the board, where KiCad picks another font";
        let w = export_warnings(&format!("{blood}\nPlotted to 'a.gbr'.\n{blood}\n04:54:39 AM: Font 'Lato' not found; substituting 'Noto Sans'.\n"));
        assert_eq!(w, [&blood[9..], "Font 'Lato' not found; substituting 'Noto Sans'."]);
        assert!(export_warnings("Plotted to 'a.gbr'.\nüüüüüü\n").is_empty());
        let md = released_md("/d", &manifest("v1", "c", "d", &["b.step".to_string()], &[], &w)).unwrap();
        assert!(md.contains("**Check before ordering**") && md.contains("- Font 'Lato' not found; substituting 'Noto Sans'."), "{md}");
    }
    #[test] fn parts_left_out_of_the_3d_model_are_told() {
        // as KiCad 17.4 and Blood say them for the video demo
        let mut log = String::new();
        for i in 1..=14 { log += &format!("Could not add 3D model for C{i}.\nFile not found: ${{KICAD6_3DMODEL_DIR}}/Resistor_SMD.3dshapes/R_1206_3216Metric.wrl\n") }
        log += "Could not add 3D model for U9.\nFile not found: C:\\models\\odd.step\nCould not add 3D model for J1.\nWarning: Board outline is malformed. Run DRC for a full analysis.\nSTEP file '/d/a.step' created.\n";
        assert_eq!(export_warnings(&log), ["Board outline is malformed. Run DRC for a full analysis.",
            "the 3D model is missing 16 parts: C1, C2, C3, C4, C5, C6, C7, C8, C9, C10, C11, C12 and 4 more. Model files not found: R_1206_3216Metric.wrl (14 times), odd.step"]);
        assert_eq!(export_warnings("Could not add 3D model for R1.\n"), ["the 3D model is missing 1 part: R1"]);
        assert!(export_warnings("STEP file '/d/a.step' created.\n").is_empty());
    }
    #[test] fn release_made_reads_back_from_its_manifest() {
        let files = ["a-bom.csv", "drawings/a-drill.pdf"].map(String::from);
        let md = released_md("/r/.backplane/releases/v1", &manifest("v1", "abc123", "2026-10-12T00:00:00Z", &files, &["Silkscreen".to_string()], &[])).unwrap();
        assert_eq!(md, "# v1\n\nCommit `abc123`, made 2026-10-12T00:00:00Z.\n\n**Drawings**\n\n- Drill drawing: `/r/.backplane/releases/v1/drawings/a-drill.pdf`\n\nOpen fabrication notes, not in the board (agree them with the fabricator): Silkscreen.\n\n**Files** in `/r/.backplane/releases/v1`\n\n- `a-bom.csv`\n- `drawings/a-drill.pdf`");
        // a manifest written before the drawing package has files only
        assert_eq!(released_md("/d", "{\"tag\":\"v0\",\"commit\":\"c\",\"date\":\"d\",\"files\":[\"x.step\"]}").unwrap(), "# v0\n\nCommit `c`, made d.\n\n**Files** in `/d`\n\n- `x.step`");
        assert_eq!((released_md("/d", "{}"), released_md("/d", "not json {")), (None, None));
    }
}
