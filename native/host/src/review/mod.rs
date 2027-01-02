//! The automated design review (docs/design-review.md): one run of deterministic checkers over a project, each a findings source in
//! lane E's model (kicad/findings.rs): "drc" and "erc" (E's own runs, waited for when the scope needs them fresh), "fab" (the fab's
//! limits the DRC rules cannot say, and the DRC rules' fab section), "bom", "outputs", "assembly", "mech" (review/checks.rs). Agent-judged
//! checks (a datasheet against a footprint) are a separate class, never mixed in silently. A run is kept in the project as
//! `.backplane/design-review.json` (findings, what was skipped and why, the design's fingerprint) and written out as `.backplane/review.md`;
//! `order_review record` takes its verdict and must-changes from it, so the Buy flow rests on it. Published as info `review.<digest>`.
//! Triggers: policy.rs. Tool: `design_review {scope}`.
pub mod checks;
pub mod fresh;
pub mod kept;
pub mod judged;
pub mod markers;
pub mod stockdrc;
pub mod policy;

use crate::fab;
use crate::files::kicad::findings::{self as fd, Finding};
use crate::hub::Hub;
use serde_json::{json, Value};
use std::{path::{Path, PathBuf}, sync::Arc, time::{Duration, Instant}};

pub const FILE: &str = ".backplane/design-review.json";
/// The sources a deterministic run fills, in the order they are listed.
pub const SOURCES: &[&str] = &["drc", "erc", "stockdrc", "fab", "bom", "outputs", "assembly", "mech"];
/// A severity in the review's words: error must change, warning should, info is a note.
pub fn level(sev: &str) -> &'static str { match sev { "error" => "must change", "warning" => "should", "excluded" => "excluded", _ => "note" } }

/// The run as kept and published.
pub fn run_json(at: u64, scope: &str, fingerprint: &str, rev: &Value, findings: &[Finding], skipped: &[String], took_ms: u64) -> Value {
    // must-changes first, then the order the sources were checked in
    let mut sorted: Vec<&Finding> = findings.iter().collect(); sorted.sort_by_key(|f| fd::rank(&f.severity));
    let findings: Vec<Finding> = sorted.into_iter().cloned().collect(); let findings = &findings[..];
    let c = fd::counts(findings);
    let by: serde_json::Map<String, Value> = SOURCES.iter().map(|s| (s.to_string(), fd::counts(&findings.iter().filter(|f| f.source == *s).cloned().collect::<Vec<_>>()).to_json())).collect();
    json!({"at": at, "scope": scope, "fingerprint": fingerprint, "rev": rev, "took_ms": took_ms, "counts": c.to_json(), "by_source": by, "skipped": skipped,
        "verdict": if c.error > 0 { "issues" } else { "ok" }, "findings": findings.iter().map(fd::to_json).collect::<Vec<_>>()})
}
/// What the run says about trusting DRC (the stockdrc warning or note's title), for order_review's summary and review.md: "" none.
pub fn drc_note(run: &Value) -> String {
    run["findings"].as_array().into_iter().flatten().find(|f| f["source"] == stockdrc::SOURCE && (f["rule"] == stockdrc::RULE_WARN || f["rule"] == stockdrc::RULE_NOTE))
        .and_then(|f| f["title"].as_str()).unwrap_or("").to_string()
}
/// One line per must-change (for order_review's issues and the Buy gate), at most `n`.
pub fn must_lines(run: &Value, n: usize) -> Vec<String> {
    run["findings"].as_array().into_iter().flatten().chain(run["judged"]["findings"].as_array().into_iter().flatten()).filter(|f| f["severity"] == "error").map(|f| { let refs: Vec<&str> = f["anchors"].as_array().into_iter().flatten().filter_map(|a| a["reference"].as_str()).take(3).collect();
        let t = f["title"].as_str().unwrap_or(""); if refs.is_empty() || refs.iter().any(|r| t.contains(r)) { t.to_string() } else { format!("{}: {t}", refs.join(", ")) } }).take(n).collect()
}
/// What the run says of BOM lines that had no answer of the parts service (`parts`), in the person's words: "" when there are none. The
/// catalogs have each form (`i18n/*.msg`, `review.parts.*`), so every client says it in its language. It is no finding: nothing on the board is
/// to be changed for it, and the verdict and an order do not turn on it.
pub fn parts_line(run: &Value) -> String {
    let p = &run["parts"]; let (Some(n), Some(of)) = (p["open"].as_u64().filter(|n| *n > 0), p["of"].as_u64()) else { return String::new() };
    let why = match p["why"].as_str().unwrap_or("") { "busy" => "the service is busy", "refused" => "the service refused", "late" => "the service did not answer in time", _ => "the service did not answer" };
    format!("Parts not checked: {why}, {n} of {of} lines. This matters only if the fab places the parts.")
}
/// `.backplane/review.md` from a run: per severity the findings with where and the fix; what was skipped; the agent's own notes after.
pub fn md(run: &Value, notes: &str) -> String {
    let fs: Vec<&Value> = run["findings"].as_array().into_iter().flatten().collect();
    let mut s = format!("# Design review\n\n{} · scope {} · {} must change, {} should, {} notes\n", run["verdict"].as_str().unwrap_or(""), run["scope"].as_str().unwrap_or(""), run["counts"]["error"], run["counts"]["warning"], run["counts"]["info"]);
    { let n = drc_note(run); if !n.is_empty() { s.push_str(&format!("\nDRC: {n}.\n")) } }
    for n in run["not_run"].as_array().into_iter().flatten().filter_map(Value::as_str) { s.push_str(&format!("\n{n}.\n")) }
    { let n = parts_line(run); if !n.is_empty() { s.push_str(&format!("\n{n}\n")) } }
    if let Some(g) = run.get("gerber_iso").filter(|v| v.is_object()) {
        let verdict = g["verdict"].as_str().unwrap_or("");
        let set = g["set"].as_str().unwrap_or("");
        let src = g["netlist_source"].as_str().unwrap_or("");
        let pads = g["stats"]["pads"].as_u64().unwrap_or(0);
        let nets = g["stats"]["nets_schematic"].as_u64().unwrap_or(0);
        let sh = g["shorts"].as_array().map_or(0, Vec::len);
        let op = g["opens"].as_array().map_or(0, Vec::len);
        if verdict == "certified" {
            s.push_str(&format!("\nGerber netlist ({set}, {src}): certified · {pads} pads on {nets} nets.\n"));
        } else if !verdict.is_empty() {
            s.push_str(&format!("\nGerber netlist ({set}, {src}): {verdict} · {sh} short{}, {op} open{}.\n", if sh == 1 { "" } else { "s" }, if op == 1 { "" } else { "s" }));
        }
    }
    for (sev, head) in [("error", "Must change"), ("warning", "Should"), ("info", "Notes")] {
        let xs: Vec<&&Value> = fs.iter().filter(|f| f["severity"] == sev).collect();
        if xs.is_empty() { continue }
        s += &format!("\n## {head}\n\n");
        for f in xs {
            let at: Vec<String> = f["anchors"].as_array().into_iter().flatten().take(4).map(|a| a["reference"].as_str().filter(|x| !x.is_empty()).or(a["net"].as_str().filter(|x| !x.is_empty())).or(a["text"].as_str()).unwrap_or("").to_string()).filter(|x| !x.is_empty()).collect();
            s += &format!("- **{}** ({}{}){}{}\n", f["title"].as_str().unwrap_or(""), f["source"].as_str().unwrap_or(""), if at.is_empty() { String::new() } else { format!(": {}", at.join(", ")) },
                f["detail"].as_str().filter(|d| !d.is_empty()).map(|d| format!(" {d}")).unwrap_or_default(), f["fix"].as_str().filter(|d| !d.is_empty()).map(|d| format!(" Fix: {d}.")).unwrap_or_default());
        }
    }
    let j = &run["judged"];
    if j.is_object() {
        s += &format!("\n## Agent-judged (datasheets)\n\nChecked: {}. Not checked: {}.\n\n", j["checked"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default(), j["unchecked"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).filter(|x| !x.is_empty()).unwrap_or("none".into()));
        for f in j["findings"].as_array().into_iter().flatten() { s += &format!("- **{}** ({}) {}\n", f["title"].as_str().unwrap_or(""), level(f["severity"].as_str().unwrap_or("")), f["detail"].as_str().unwrap_or("")) }
    }
    let sk: Vec<&str> = run["skipped"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if !sk.is_empty() { s += "\n## Not checked\n\n"; for x in sk { s += &format!("- {x}\n") } }
    if !notes.trim().is_empty() { s += &format!("\n## The reviewer's notes\n\n{}\n", notes.trim()) }
    s
}

/// Everything a run reads that is not the hub's: the project's files.
fn read_files(root: &Path) -> (Vec<(String, String)>, String, String) {
    let files: Vec<(String, String)> = crate::settings::fab::find_fab(root).into_iter().map(|p| { let t = crate::plat::read_text(root.join(&p)).unwrap_or_default(); (p, t) }).collect();
    let f = crate::files::kicad::project::read(&root.to_string_lossy());
    (files, crate::plat::read_text(&f.pcb).unwrap_or_default(), f.pcb)
}
/// Findings that name a symbol by reference (the BOM's) get its KIID and sheet path from the schematic, so they show as markers on it.
fn place_symbols(fs: &mut [Finding], root: &str) {
    if !fs.iter().any(|f| f.anchors.iter().any(|a| a.doc == "sch" && a.uuid.is_empty() && !a.reference.is_empty())) { return }
    let p = crate::files::kicad::project::read(root);
    if p.sch.is_empty() { return }
    let project = Path::new(&p.pro).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let at = crate::files::kicad::bom::places(&project, &crate::files::kicad::bompanel::read_sheets(&p.sch));
    for a in fs.iter_mut().flat_map(|f| f.anchors.iter_mut()).filter(|a| a.doc == "sch" && a.uuid.is_empty()) {
        if let Some((u, s)) = at.get(&a.reference) { a.uuid = u.clone(); if a.sheet.is_empty() { a.sheet = s.clone() } }
    }
}
/// Select the target board’s own mfg/ outputs first, then its exports
/// under the project mfg/. Recency only breaks ties within a location.
fn newest_outputs_for(root: &Path, pcb: Option<&str>) -> (Option<checks::Outputs>, Option<(String, String)>) {
    use crate::files::kicad::gerber::names::{BoardIndex, canon_in};
    let Ok(bound) = crate::plat::fs::canonicalize(root) else { return (None, None) };
    let target = pcb.and_then(|p| canon_in(Path::new(p), &bound));
    if pcb.is_some() && target.is_none() { return (None, None) }
    let mut dirs = vec![];
    fn walk(d: &Path, bound: &Path, depth: usize, out: &mut Vec<(std::time::SystemTime, PathBuf)>) {
        let Some(dir) = canon_in(d, bound) else { return };
        let Ok(rd) = std::fs::read_dir(&dir) else { return };
        let mut newest = None;
        for e in rd.flatten() {
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() && depth > 0 { walk(&e.path(), bound, depth - 1, out) }
            if kind.is_file() && e.path().extension().is_some_and(|x| matches!(x.to_string_lossy().to_ascii_lowercase().as_str(), "gtl" | "gbr" | "gbl")) {
                newest = newest.max(e.metadata().and_then(|m| m.modified()).ok());
            }
        }
        if let Some(t) = newest { out.push((t, dir)) }
    }
    let local = target.as_deref().and_then(Path::parent).filter(|d| *d != bound);
    if let Some(dir) = local { walk(&dir.join("mfg"), &bound, 3, &mut dirs); }
    walk(&bound.join("mfg"), &bound, 3, &mut dirs);
    let mut index = BoardIndex::default();
    let chosen = dirs.into_iter()
        .filter(|(_, d)| target.as_ref().is_none_or(|p| index.resolve(d, Some(&bound)).as_ref() == Some(p)))
        .max_by_key(|(time, d)| (local.is_some_and(|dir| d.starts_with(dir)), *time, d.clone()));
    let Some((_, d)) = chosen else { return (None, None) };
    let rel = |p: &Path| p.strip_prefix(&bound).unwrap_or(p).to_string_lossy().replace('\\', "/");
    let names: Vec<String> = std::fs::read_dir(&d).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    let drills = names.iter().filter(|n| n.ends_with(".drl") || n.ends_with(".xln")).map(|n| (n.clone(), crate::plat::read_text(d.join(n)).unwrap_or_default())).collect();
    // the placement file: beside the Gerbers or one folder up (a CPL or -pos/-top-pos csv)
    let pos = [d.clone(), d.parent().map(Path::to_path_buf).unwrap_or_default()].iter().find_map(|dd| std::fs::read_dir(dd).ok()?.flatten().map(|e| e.path()).find(|p| { let n = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default(); n.ends_with(".csv") && (n.contains("cpl") || n.contains("pos")) }))
        .and_then(|p| Some((rel(&p), crate::plat::read_text(&p).ok()?)));
    (Some(checks::Outputs { dir: rel(&d), files: names, layers: fresh::layers_in(&d), drills }), pos)
}

/// The deterministic checkers that read only files (no kicad-cli): fab, bom, outputs, assembly, mech. `bom_lines` is the published BOM.
/// `server`: the order server, asked only for an order that wants an option it learned later ("": there is none to ask).
fn run_files(home: &Path, root: &Path, bom_lines: &[Value], for_order: bool, server: &str) -> (Vec<Finding>, Vec<String>) {
    let (fab_files, pcb, pcb_path) = read_files(root);
    let mut out: Vec<Finding> = vec![]; let mut skipped: Vec<String> = vec![];
    let c = fab::choice(root);
    let parsed: Vec<(String, Value)> = fab_files.iter().filter_map(|(p, t)| Some((p.clone(), serde_json::from_str::<Value>(t).ok()?))).collect();
    // Check every part before export, even when there is no board or fab profile.
    // Use the same contract as order_quote, which checks the exported manifest.
    if for_order {
        let mut offered = None;
        for (path, part) in &parsed {
            if part["order"] == false { continue }
            let kind = part["kind"].as_str().unwrap_or_default();
            let mut bad = crate::settings::order::unknown_fab_options(kind, &part["options"]);
            let later = crate::settings::order::later_options(kind, &part["options"]);
            if !later.is_empty() {
                match offered.get_or_insert_with(|| crate::settings::order::offered(home, server)) {
                    Ok(has) => bad.extend(later.iter().filter(|k| !has.iter().any(|h| h == *k)).map(|k| k.to_string())),
                    Err(why) => out.push(checks::finding(
                        "fab", "error", "fab_order_options_unknown",
                        format!("{path}: the order server could not be asked whether it takes these {kind} options: {}", later.join(", ")),
                        format!("{why}."),
                        vec![checks::file_anchor(path)],
                        "Run the order review again once the order server answers. Keep the requirement.",
                    )),
                }
            }
            if bad.is_empty() { continue }
            out.push(checks::finding(
                "fab", "error", "fab_order_options",
                format!("{path}: Buy it cannot quote these {kind} options: {}", bad.join(", ")),
                "The fab profile can describe requirements outside the order catalog.".into(),
                vec![checks::file_anchor(path)],
                "Check the option names against fab-spec. If a required process is unavailable, keep the requirement and contact the fab before ordering.",
            ));
        }
    }
    let board_fab = parsed.iter().find(|(_, j)| is_board(j));
    let u = if pcb.is_empty() { checks::Usage::default() } else { checks::usage(&pcb) };
    match fab::store::load(home, &c.fab) {
        Some(p) if !pcb_path.is_empty() => {
            if let Some((dru, plan)) = fab::drc_plan(root, &p, &c) { let rel = dru.strip_prefix(root).unwrap_or(&dru).to_string_lossy().into_owned(); out.extend(checks::drc_section(&plan, &std::fs::read_to_string(&dru).unwrap_or_default(), &rel)) }
            match board_fab { Some((path, j)) => out.extend(checks::fab_checks(&p, &c, j, path, &u)), None => skipped.push("Fab options and board size: the board has no fab file (<name>.fab.json) to check".into()) }
            let sel = fab::model::select(&p, &c.kind, &c.opts());
            let (o, pos) = newest_outputs_for(root, Some(&pcb_path));
            out.extend(checks::outputs(o.as_ref(), u.copper_layers, &sel));
            let assembled = c.kind == "pcb" && board_fab.map_or(false, |(_, j)| j["options"]["assemble"] != false);
            out.extend(checks::assembly(&u, pos.as_ref().map(|(n, t)| (n.as_str(), t.as_str())), assembled));
            if o.is_some() { skipped.push("Outputs against the board: a fresh export compared with mfg/ (on demand and before an order, not on save)".into()) }
        }
        Some(_) => skipped.push("Fab, outputs and assembly: no KiCad board in this project".into()),
        None => skipped.push(format!("Fab: no profile of the fab {:?}", c.fab)),
    }
    if !pcb_path.is_empty() || !bom_lines.is_empty() {
        let (f, s) = bom_checked(root, bom_lines, boards_of(board_fab.map(|b| &b.1)));
        out.extend(f); skipped.extend(s)
    }
    let (f, s) = checks::mech(&parsed); out.extend(f); skipped.extend(s);
    fd::assign_ids(&mut out);
    (out, skipped)
}

/// How many boards the BOM is checked for: the board's fab file's quantity, else 5.
fn boards_of(fab: Option<&Value>) -> u64 { fab.and_then(|j| j["qty"].as_u64()).unwrap_or(5) }
fn bom_checked(root: &Path, lines: &[Value], boards: u64) -> (Vec<Finding>, Vec<String>) {
    let (mut f, s) = checks::bom(lines, boards); place_symbols(&mut f, &root.to_string_lossy()); (f, s)
}
/// The BOM's part of `run_files` by itself.
fn bom_part(root: &Path, lines: &[Value]) -> (Vec<Finding>, Vec<String>) {
    let parsed: Vec<Value> = read_files(root).0.iter().filter_map(|(_, t)| serde_json::from_str(t).ok()).collect();
    let (mut f, s) = bom_checked(root, lines, boards_of(parsed.iter().find(|j| is_board(j)))); fd::assign_ids(&mut f); (f, s)
}
/// A fab file of a board that is ordered.
fn is_board(j: &Value) -> bool { fab::model::KINDS.contains(&j["kind"].as_str().unwrap_or("")) && j["order"] != false }

/// The newest outputs in mfg/ against a fresh export of the board (kicad-cli, into the hub's cache; review/fresh.rs): what differs makes
/// them out of date. What could not be compared is said; before an order (`order`) it is a finding, since nobody knows then how old the
/// files are.
pub async fn outputs_fresh(hub: &Arc<Hub>, root: &Path, order: bool) -> (Vec<Finding>, Vec<String>) {
    let pcb = crate::files::kicad::project::read(&root.to_string_lossy()).pcb;
    let (o, _) = {
        let r = root.to_path_buf();
        let p = (!pcb.is_empty()).then(|| pcb.clone());
        tokio::task::spawn_blocking(move || newest_outputs_for(&r, p.as_deref())).await.unwrap_or((None, None))
    };
    let Some(o) = o else { return (vec![], vec![]) };
    if pcb.is_empty() { return (vec![], vec!["Outputs against the board: no KiCad board to export from".into()]) }
    let cli = crate::files::kicad::ipc::runtime(hub).await.cli;
    let r = if cli.is_empty() { Err("there is no kicad-cli to export with".into()) } else {
        let tmp = hub.cfg.home.join("cache").join("review").join(crate::files::kicad::kserve::digest(&pcb)); let dir = root.join(&o.dir);
        tokio::task::spawn_blocking(move || against_board(&cli, &pcb, &tmp, &dir)).await.unwrap_or(Err("the comparison failed".into()))
    };
    outputs_said(&o.dir, r, order)
}
/// The comparison in the review's words.
fn outputs_said(dir: &str, r: Result<fresh::Found, String>, order: bool) -> (Vec<Finding>, Vec<String>) {
    const FIX: &str = "Export the Gerbers and drill files again from the saved board (a buy thread exports fresh ones when it orders)";
    let warn = |rule: &str, title: String, detail: &str| checks::finding("outputs", "warning", rule, title, detail.into(), vec![checks::file_anchor(dir)], FIX);
    let (differ, unknown) = match r { Ok(f) => (f.differ, f.unknown.iter().map(|u| format!("they were {u}")).collect::<Vec<_>>().join("; ")), Err(e) => (vec![], format!("the export to compare them with failed: {e}")) };
    let (mut fs, mut skipped) = (vec![], vec![]);
    if !differ.is_empty() { fs.push(warn("outputs_stale", format!("The outputs in {dir} are not of the saved board: {} differ", differ.join(", ")), "A fresh export of the saved board draws these differently: the board was changed after the files were made, or they were made with other options.")) }
    if !unknown.is_empty() {
        if order { fs.push(warn("outputs_unknown", format!("The age of the outputs in {dir} is not known: {unknown}"), "They could not be compared whole with a fresh export, so they may be older than the board.")) }
        else { skipped.push(format!("Outputs against the board: {dir} was not compared whole, so its age is not known: {unknown}")) }
    }
    (fs, skipped)
}
/// The set in `kept` against the board, each export made in `tmp`.
fn against_board(cli: &str, pcb: &str, tmp: &Path, kept: &Path) -> Result<fresh::Found, String> {
    if let Some(why) = crate::files::kicad::deeplayers::args_refused(cli, &[pcb]) { return Err(why) }
    let board = crate::plat::read_text(pcb).map_err(|e| e.to_string())?;
    let r = fresh::compare(&board, &fresh::read(kept), |args| {
        let _ = std::fs::remove_dir_all(tmp); std::fs::create_dir_all(tmp).map_err(|e| e.to_string())?;
        // (a folder for kicad-cli's drill export ends in a separator)
        let out = crate::proc::std_cmd(crate::proc::Kind::Local, cli).args(args).arg("-o").arg(tmp.join("")).arg(pcb).output().map_err(|e| e.to_string())?;
        if !out.status.success() { return Err(String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("kicad-cli failed").to_string()) }
        Ok(fresh::read(tmp))
    });
    let _ = std::fs::remove_dir_all(tmp);
    r
}

/// The longest a review waits for the parts service, counted from the review's start and for all parts together. The checks run meanwhile.
const PARTS_WAIT: Duration = Duration::from_secs(20);
/// What a review that stopped early left of `PARTS_WAIT`, by project, and when: the next one within a minute has it on top. Its lookups are
/// the same ones, still under way, so a slow service has as long for both reviews as if the first had waited to its end.
static LEFT: std::sync::Mutex<Vec<(String, Instant, Duration)>> = std::sync::Mutex::new(Vec::new());
const LEFT_FOR: Duration = Duration::from_secs(60);
fn leave(pro: &str, now: Instant, waited: Duration) {
    let mut m = LEFT.lock().unwrap_or_else(|e| e.into_inner()); m.retain(|x| x.0 != pro && now.duration_since(x.1) < LEFT_FOR);
    let left = PARTS_WAIT.saturating_sub(waited); if !left.is_zero() { m.push((pro.into(), now, left)) }
}
fn take_left(pro: &str, now: Instant) -> Duration {
    let mut m = LEFT.lock().unwrap_or_else(|e| e.into_inner()); let i = m.iter().position(|x| x.0 == pro);
    i.map(|i| m.remove(i)).filter(|x| now.duration_since(x.1) < LEFT_FOR).map_or(Duration::ZERO, |x| x.2)
}
/// How long to wait for the stock lookups: up to `PARTS_WAIT` after `from`, and as long as the checks beside it run (`done` turns true).
pub struct PartsWait { from: Instant, done: tokio::sync::watch::Receiver<bool> }
/// The BOM's lines looked up that have no answer: still being checked, or their lookup failed (a part the fab does not have is an answer, and
/// a parts search the person turned off is not a failure).
fn unanswered(bom: &Value) -> usize {
    bom["lines"].as_array().into_iter().flatten().filter(|l| match l["stock"]["status"].as_str() {
        Some("checking") => true,
        Some("unknown") => !l["stock"]["conflict"].is_object() && !matches!(l["stock"]["why"].as_str(), None | Some("not in the fab's stock" | "the parts search is turned off")),
        _ => false,
    }).count()
}
/// Why lines stayed without an answer, as the run keeps it (`parts_line`): silent, busy, refused or late. `why` is the wait's own word, `lines`
/// the BOM's: once every lookup has ended, their errors say it.
fn open_why(why: &str, lines: &Value) -> &'static str {
    match why {
        "a rate limit" => "busy", "it failed the calls" => "refused", "the time was up" => "late", "it did not answer" => "silent",
        _ if lines.as_array().into_iter().flatten().filter_map(|l| l["stock"]["why"].as_str()).any(crate::mcpx::health::timed_out) => "silent",
        _ => "refused",
    }
}
/// Whether the parts matter to the board's order: a rigid board (other kinds come bare) whose fab file does not say it comes bare. Whether the
/// fab places the parts of a rigid one is asked only after the review.
fn may_be_assembled(root: &Path) -> bool {
    let (fab_files, _, pcb) = read_files(root);
    let bare = fab_files.iter().filter_map(|(_, t)| serde_json::from_str::<Value>(t).ok()).any(|j| j["kind"] == "pcb" && j["order"] != false && j["options"]["assemble"] == false);
    !pcb.is_empty() && fab::choice(root).kind == "pcb" && !bare
}
/// The project's BOM lines as lane D's BOM publishes them (`mgmt.bom.<digest>`): asked for here whether or not a panel shows it (its
/// watch), and with `wait` waited for while its stock lookups are still being checked, less long when the service gives no sign
/// (`parts::no_answer`); without a published BOM, the lines read from the saved schematic (MPNs need no lookup). Never the parts service
/// from here: its lookups go on by themselves, and what they bring later is kept for the next review. With the lines, those without an answer
/// after the wait: {open, of, why}.
pub async fn bom_lines(hub: &Arc<Hub>, pro: &str, wait: Option<PartsWait>) -> (Vec<Value>, Option<Value>) {
    use crate::files::kicad::{bompanel, mgmt, parts};
    let key = mgmt::data_key("bom", pro);
    let want_sch = bompanel::sch_of(pro);
    let read = |hub: &Arc<Hub>| bompanel::review_data(pro, &want_sch).or_else(|| {
        let d = hub.info_now()[key.as_str()].as_str().and_then(|t| serde_json::from_str::<Value>(t).ok())?;
        let sch_ok = d["sch"].as_str().is_none_or(|s| s == want_sch);
        (sch_ok && d["more"].as_u64().unwrap_or(0) == 0).then(|| Arc::new(d))
    });
    bompanel::watch_project(hub.clone(), pro.to_string(), true).await;
    let mut open = None;
    if let Some(PartsWait { from, mut done }) = wait {
        let asked = Instant::now(); let limit = PARTS_WAIT + take_left(pro, asked);
        loop {
            let bom = read(hub);
            let why = if bom.as_ref().is_some_and(|v| v["checking"].as_u64().unwrap_or(0) == 0) { Some("the calls failed") }
                else { bom.as_ref().and_then(|_| parts::no_answer(asked)).or((from.elapsed() >= limit).then_some("the time was up")) }; // the truer word first
            let ended = *done.borrow_and_update();
            let checking = bom.as_ref().map_or(true, |v| v["checking"].as_u64().unwrap_or(0) > 0);
            if let (Some(why), true) = (why, ended || !checking) {
                let n = bom.as_deref().map_or(0, unanswered);
                if checking { leave(pro, Instant::now(), from.elapsed()) }
                if n > 0 {
                    let of = bom.as_ref().map_or(0, |v| v["lookups"].as_u64().unwrap_or(0));
                    eprintln!("review: the parts service left {n} of {of} BOM lines without an answer after {:.1} s: {why}", from.elapsed().as_secs_f32());
                    open = Some(json!({"open": n, "of": of, "why": open_why(why, bom.as_ref().map_or(&Value::Null, |v| &v["lines"]))}));
                }
                break
            }
            tokio::select! { _ = tokio::time::sleep(Duration::from_millis(500)) => {} _ = done.changed(), if !ended => {} }
        }
    }
    if let Some(v) = read(hub) { if let Some(ls) = v["lines"].as_array() { return (ls.clone(), open) } }
    let (p, sch) = (pro.to_string(), bompanel::sch_of(pro));
    (tokio::task::spawn_blocking(move || bompanel::lines(&bompanel::parts_now(&p, &sch).0)).await.unwrap_or_default(), open)
}

/// The longest a review waits for DRC and ERC (seconds). A test says less.
fn wait_secs() -> u64 { std::env::var("BACKPLANE_REVIEW_WAIT_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(300) }
/// A check of the files on disk: fresh, and not one KiCad ran on unsaved edits.
fn of_saved(s: &Value) -> bool { s["state"] == "fresh" && s["unsaved"] != true }
/// Why a check (its summary) is no check of the saved files, for the person.
fn why_not(s: &Value, waited: u64) -> String {
    let long = if waited % 60 == 0 { format!("{} minutes", waited / 60) } else { format!("{waited} seconds") };
    let reason = s["reason"].as_str().unwrap_or("").trim();
    match s["state"].as_str().unwrap_or("") {
        "deferred" if reason.starts_with(fd::LOW_MEMORY) => reason[fd::LOW_MEMORY.len()..].trim().trim_start_matches('(').trim_end_matches(')').into(),
        "failed" => if reason.is_empty() { "it failed".into() } else { reason.into() },
        "deferred" => format!("it was put off for {long} ({reason})"),
        "running" => format!("it had not ended after {long}"),
        _ if s["asked"] == true => format!("it had not started after {long}"),
        "fresh" => "it ran in KiCad, on unsaved edits".into(),
        _ => "the files were saved again before it ended".into(),
    }
}
/// Whether a check that is no check of the saved files yet is worth waiting for. One put off for memory is not, once it was asked for: what
/// is free seldom changes within minutes on a computer that small. `beside`: a check of this project ran at this look or the one before; what
/// it held may be free now, so the other is looked at again.
fn worth_waiting(sum: &Value, beside: bool) -> bool {
    ["drc", "erc"].iter().map(|k| &sum[*k]).any(|s| {
        let short = s["state"] == "deferred" && s["asked"] == true && s["reason"].as_str().unwrap_or("").starts_with(fd::LOW_MEMORY);
        !s.is_null() && !of_saved(s) && (s["asked"] == true || s["state"] == "running" || s["state"] == "deferred") && (beside || !short)
    })
}
/// A run in which DRC or ERC did not run is never "ok", whatever else it found.
fn verdict_of_unrun(v: &mut Value) { if v["not_run"].as_array().is_some_and(|a| !a.is_empty()) { v["verdict"] = json!("issues") } }
struct Checked { findings: Vec<Finding>, skipped: Vec<String>, not_run: Vec<String>, rev: Value }
/// The project's E-side DRC and ERC: their findings when they are of the files on disk now (`watch_now`, not the loop's last look), run by
/// kicad-cli on the saved files when they are not, and waited for (`wait_secs`). With them each one's revision, null for what did not run,
/// and what did not run, with why, one line each (`not_run`: an order does not pass on it).
async fn drc_erc(hub: &Arc<Hub>, pro: &str) -> Checked {
    use crate::files::kicad::checkrun as cr;
    let line = |k: &str, why: &str| format!("{} did not run on the saved {}: {why}", k.to_uppercase(), if k == "drc" { "board" } else { "schematic" });
    let mut c = Checked { findings: vec![], skipped: vec![], not_run: vec![], rev: json!({"drc": null, "erc": null}) };
    let mut sum = cr::watch_now(hub, pro).await.unwrap_or(Value::Null);
    if sum.is_null() {
        // (another CAD's project has no DRC or ERC here: it is said, and an order does not wait for one)
        if !pro.ends_with(".kicad_pro") { c.skipped.push("DRC and ERC: this project's checks could not be read".into()); return c }
        let f = crate::files::kicad::xprobe::files_of(pro).unwrap_or_default();
        for (k, doc) in [("drc", &f.pcb), ("erc", &f.sch)] { if !doc.is_empty() { c.not_run.push(line(k, "this project's checks could not be read")) } }
        c.skipped = c.not_run.clone(); return c
    }
    let each = |sum: &Value, f: &dyn Fn(&Value) -> bool| ["drc", "erc"].iter().any(|k| !sum[*k].is_null() && f(&sum[*k]));
    let waited = wait_secs();
    if each(&sum, &|s| !of_saved(s)) {
        let _ = cr::request(hub, "kicad.checks.run", &json!({"project": pro, "saved": true})).await;
        let end = std::time::Instant::now() + Duration::from_secs(waited); let mut ran = false;
        // until each has run or failed: one asked for is waited on however long the loop takes to start it
        while std::time::Instant::now() < end {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if let Ok(v) = cr::watch_now(hub, pro).await { if !v.is_null() { sum = v } }
            // a save took the place of the run asked for, and the one after it waits as a background run does: this one is asked for too
            if each(&sum, &|s| s["state"] == "deferred" && s["asked"] != true) { let _ = cr::request(hub, "kicad.checks.run", &json!({"project": pro, "saved": true})).await; }
            let runs = each(&sum, &|s| s["state"] == "running");
            if !worth_waiting(&sum, runs || std::mem::replace(&mut ran, runs)) { break }
        }
    }
    for k in ["drc", "erc"] {
        let s = &sum[k]; if s.is_null() { continue }
        if !of_saved(s) { c.not_run.push(line(k, &why_not(s, waited))); continue }
        // the findings with the summary they were listed under: both of one run
        match cr::request(hub, "kicad.checks.list", &json!({"project": pro, "source": k, "limit": 2000})).await {
            Ok(l) if l["findings"].is_array() && l["summary"][k]["unsaved"] != true => {
                c.rev[k] = l["summary"][k]["rev"].clone();
                c.findings.extend(l["findings"].as_array().into_iter().flatten().map(fd::from_json));
            }
            _ => c.not_run.push(line(k, "its result could not be read")),
        }
    }
    c.skipped = c.not_run.clone(); c
}

/// Exact-geometry (integer nanometre) Gerber-to-netlist isomorphism check for a project's newest Gerber set.
/// In `full` / `order` scope, exports the saved schematic's netlist via `kicad-cli` when available (checking pin swaps and missing pads
/// in addition to copper/polarity/drill faults); otherwise checks copper against the Gerbers' own X2 net attributes.
pub async fn outputs_iso(hub: &Arc<Hub>, root: &Path, use_schematic: bool) -> (Vec<Finding>, Vec<String>, Option<Value>) {
    use crate::files::kicad::gerber::{self, iso_verify};
    let proj = crate::files::kicad::project::read(&root.to_string_lossy());
    let set_dir = {
        let r = root.to_path_buf();
        let pcb = (!proj.pcb.is_empty()).then(|| proj.pcb.clone());
        tokio::task::spawn_blocking(move || {
            let (o, _) = newest_outputs_for(&r, pcb.as_deref());
            let canon_pcb = pcb.as_deref().and_then(|p| crate::plat::fs::canonicalize(Path::new(p)).ok());
            o.map(|o| r.join(o.dir))
                .or_else(|| gerber::default_set(&r).filter(|d| pcb.is_none() || (canon_pcb.is_some() && gerber::names::board_of_in(d, Some(&r)) == canon_pcb)))
        }).await.unwrap_or(None)
    };
    let Some(set_dir) = set_dir else { return (vec![], vec![], None) };
    let set_rel = set_dir.strip_prefix(root).unwrap_or(&set_dir).to_string_lossy().replace('\\', "/");
    let mut skipped: Vec<String> = vec![];
    let mut sch_net: Option<(iso_verify::Netlist, &'static str)> = None;
    let sch_path = proj.sch;
    if use_schematic && !sch_path.is_empty() {
        match crate::files::kicad::checkrun::export_netlist(hub, &sch_path).await {
            Ok(tmp_net) => {
                let text = std::fs::read_to_string(&tmp_net).ok();
                let _ = std::fs::remove_file(&tmp_net);
                if let Some(t) = text {
                    let parsed = iso_verify::Netlist::parse(&t);
                    if !parsed.pin_net.is_empty() { sch_net = Some((parsed, "schematic")); }
                }
            }
            Err(e) => skipped.push(format!("Outputs schematic netlist parity: {e} (checked copper against Gerber X2 net attributes instead)")),
        }
    } else if !use_schematic && !sch_path.is_empty() {
        skipped.push("Outputs schematic netlist parity: full/order review exports the schematic netlist (save scope checks Gerber copper against X2 net attributes)".into());
    }
    let root_buf = root.to_path_buf();
    let set_rel2 = set_rel.clone();
    let res = tokio::task::spawn_blocking(move || {
        let b = gerber::iso_board_in(&set_dir, Some(&root_buf));
        if b.layers.is_empty() { return Err(format!("Outputs netlist isomorphism: {set_rel2} has no copper Gerber layers")) }
        if !iso_verify::has_x2_pads(&b) {
            return Err(format!("Outputs netlist isomorphism: {set_rel2} has no Gerber X2 pad attributes (TO.P); re-export with X2 attributes enabled for exact short/open verification"));
        }
        let own;
        let (sch, src) = match &sch_net {
            Some((n, s)) => (n, *s),
            None => { own = iso_verify::Netlist::from_attrs(&b); (&own, "x2_attrs") }
        };
        let x = iso_verify::extract(&b);
        let r = iso_verify::verify_with(&b, &x, sch, None);
        let mut fs = crate::files::kicad::checkrun::iso_findings("outputs", &set_rel2, &r);
        fd::assign_ids(&mut fs);
        let summary = gerber::iso_report_json(&r, &set_rel2, src, b.off_grid);
        Ok((fs, summary))
    }).await;
    match res {
        Ok(Ok((fs, summary))) => (fs, skipped, Some(summary)),
        Ok(Err(why)) => { skipped.push(why); (vec![], skipped, None) }
        Err(_) => { skipped.push("Outputs netlist isomorphism: verification task failed".into()); (vec![], skipped, None) }
    }
}

/// Verify a Gerber output set with exact-geometry (nm) netlist isomorphism (`gerber_verify` MCP tool).
pub async fn verify_gerbers(
    hub: &Arc<Hub>,
    root: &Path,
    path: Option<&str>,
    netlist: Option<&str>,
    audit: Option<bool>,
) -> Result<Value, String> {
    use crate::files::kicad::gerber::{self, iso_verify};
    let canon_root = crate::plat::fs::canonicalize(root).map_err(|e| format!("cannot resolve project root: {e}"))?;
    let set_dir = match path.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let candidate = if Path::new(raw).is_absolute() { PathBuf::from(raw) } else { root.join(raw) };
            gerber::canon_in(&candidate, &canon_root).ok_or_else(|| format!("Gerber path {raw:?} is missing or outside the project folder"))?
        }
        None => {
            let r = root.to_path_buf();
            let found = tokio::task::spawn_blocking(move || gerber::default_set(&r)).await.unwrap_or(None);
            let p = found.ok_or_else(|| "no Gerber output folder found under mfg/ or gerbers/ in this project (pass `path` to specify one)".to_string())?;
            gerber::canon_in(&p, &canon_root).ok_or_else(|| "Gerber folder is outside the project root".to_string())?
        }
    };
    let set_rel = set_dir.strip_prefix(&canon_root).unwrap_or(&set_dir).to_string_lossy().replace('\\', "/");
    let mut netlist_note = String::new();
    let sch_net: Option<(iso_verify::Netlist, &'static str)> = match netlist.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let candidate = if Path::new(raw).is_absolute() { PathBuf::from(raw) } else { root.join(raw) };
            let canon_net = gerber::canon_in(&candidate, &canon_root).ok_or_else(|| format!("netlist path {raw:?} is missing or outside the project folder"))?;
            let text = std::fs::read_to_string(&canon_net).map_err(|e| format!("cannot read netlist {raw:?}: {e}"))?;
            Some((iso_verify::Netlist::parse(&text), "file"))
        }
        None => {
            let sch_path = crate::files::kicad::project::read(&root.to_string_lossy()).sch;
            if !sch_path.is_empty() {
                match crate::files::kicad::checkrun::export_netlist(hub, &sch_path).await {
                    Ok(tmp_net) => {
                        let text = std::fs::read_to_string(&tmp_net).ok();
                        let _ = std::fs::remove_file(&tmp_net);
                        text.map(|t| (iso_verify::Netlist::parse(&t), "schematic")).filter(|(n, _)| !n.pin_net.is_empty())
                    }
                    Err(e) => {
                        netlist_note = format!("schematic netlist export unavailable ({e}); verified against Gerber X2 net attributes");
                        None
                    }
                }
            } else {
                None
            }
        }
    };
    let root_buf = canon_root.clone();
    let set_rel2 = set_rel.clone();
    tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let b = gerber::iso_board_in(&set_dir, Some(&root_buf));
        if b.layers.is_empty() {
            return Ok(json!({"verdict": "skipped", "set": set_rel2, "reason": "no copper Gerber layers found in this folder"}));
        }
        if !iso_verify::has_x2_pads(&b) {
            return Ok(json!({"verdict": "skipped", "set": set_rel2, "reason": "Gerbers have no X2 pad attributes (TO.P); re-export with Gerber X2 attributes enabled for exact netlist isomorphism verification"}));
        }
        let own;
        let (sch, src) = match &sch_net {
            Some((n, s)) => (n, *s),
            None => { own = iso_verify::Netlist::from_attrs(&b); (&own, "x2_attrs") }
        };
        let x = iso_verify::extract(&b);
        let r = iso_verify::verify_with(&b, &x, sch, audit);
        let mut out = gerber::iso_report_json(&r, &set_rel2, src, b.off_grid);
        if !netlist_note.is_empty() { out["netlist_note"] = json!(netlist_note); }
        Ok(out)
    }).await.map_err(|_| "gerber verification failed".to_string())?
}

/// The design's files as they are on disk, none of them read: the stamps of all the fingerprint is of, and ERC's and DRC's revisions
/// (the project file and the rules are in those).
#[derive(PartialEq)]
struct OnDisk { files: String, revs: (String, String) }
fn on_disk(root: &Path) -> OnDisk {
    let files: Vec<PathBuf> = crate::settings::order::design_files(root).iter().chain(&crate::settings::order::rule_files(root)).map(|p| root.join(crate::plat::fs::name_from(&p[2..]))).collect();
    OnDisk { files: crate::files::kicad::checkrun::stamps(&files), revs: revs_now(root) }
}
fn revs_now(root: &Path) -> (String, String) {
    let pro = crate::files::kicad::project::read(&root.to_string_lossy()).pro;
    if pro.is_empty() { Default::default() } else { crate::files::kicad::checkrun::revs_now(&pro) }
}
/// Whether a run's DRC and ERC (`rev`; null: it had none) were of the files with these revisions.
fn rev_is(rev: &Value, (erc, drc): &(String, String)) -> bool {
    [("erc", erc), ("drc", drc)].iter().all(|(k, now)| rev[*k].as_str().map_or(true, |r| r.is_empty() || r == now.as_str()))
}
/// Said in a run whose design changed under it twice.
const CHANGED: &str = "The design was saved while the review ran, twice: this result is of no one version of it. Run the review again once the files are saved";

struct Gathered { findings: Vec<Finding>, skipped: Vec<String>, not_run: Option<Vec<String>>, rev: Value, iso: Option<Value>, parts: Option<Value> }
/// Fab.review.run: a run of the scope ("save": the file checks only; "full" and "order": DRC and ERC fresh too), kept, written and published.
/// Its fingerprint, findings and DRC and ERC revisions are of the same files: when they changed meanwhile it runs once more, and when they
/// changed again it is kept with no fingerprint, so nothing takes it for the design's review (`current`, order_review).
pub async fn run(hub: &Arc<Hub>, root: &Path, scope: &str) -> Result<Value, String> {
    let (t0, from) = (crate::hub::now_ms(), Instant::now());
    let pro = crate::files::kicad::project::read(&root.to_string_lossy()).pro;
    let failed = |_| "the review failed".to_string();
    let r = root.to_path_buf(); let mut before = tokio::task::spawn_blocking(move || on_disk(&r)).await.map_err(failed)?;
    let mut again = true;
    let (g, fp, same) = loop {
        let g = gather(hub, root, &pro, scope, from).await?;
        let r = root.to_path_buf(); let (fp, after) = tokio::task::spawn_blocking(move || (crate::settings::order::fingerprint(&r), on_disk(&r))).await.map_err(failed)?;
        let same = before == after && rev_is(&g.rev, &after.revs);
        if same || !std::mem::take(&mut again) { break (g, fp, same) }
        before = after;
    };
    let Gathered { findings: fs, mut skipped, not_run, rev, iso: iso_json, parts } = g;
    if !same { skipped.insert(0, CHANGED.into()) }
    let (r, scope2) = (root.to_path_buf(), scope.to_string());
    let v = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let mut v = run_json(crate::agents::now_s(), &scope2, if same { &fp } else { "" }, &rev, &fs, &skipped, crate::hub::now_ms() - t0);
        if let Some(iso) = iso_json { v["gerber_iso"] = iso; }
        if let Some(n) = not_run { v["not_run"] = json!(n); verdict_of_unrun(&mut v) }
        if let Some(p) = parts { v["parts"] = p }
        // the agent-judged section stays while the design is the one it judged
        if let Some(old) = crate::plat::read_text(r.join(FILE)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) { if old["judged"]["fingerprint"] == json!(fp) { v["judged"] = old["judged"].clone() } }
        keep(&r, &v)?;
        Ok(v)
    }).await.map_err(|_| "the review failed".to_string())??;
    if !pro.is_empty() { publish(hub, &pro, &v).await }
    Ok(v)
}
/// A run written into its project (not from a copy of the hub).
fn keep(root: &Path, v: &Value) -> Result<(), String> {
    if crate::copy::on() { return Ok(()) }
    let d = root.join(".backplane"); std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    std::fs::write(root.join(FILE), serde_json::to_string(v).unwrap_or_default() + "\n").map_err(|e| e.to_string())?;
    std::fs::write(d.join("review.md"), md(v, "")).map_err(|e| e.to_string())
}
fn review_info_text(v: &Value) -> String {
    let mut small = v.clone();
    if let Some(a) = small["findings"].as_array_mut() { a.truncate(300) }
    let text = small.to_string();
    if text.len() <= Hub::INFO_VALUE_BYTES { return text }
    if let Some(iso) = small.get_mut("gerber_iso") {
        if iso.to_string().len() > Hub::INFO_VALUE_BYTES / 4 {
            if let Some(o) = small.as_object_mut() { o.remove("gerber_iso"); }
        }
    }
    if let Some(rows) = small["findings"].as_array_mut().map(std::mem::take) {
        let mut used = small.to_string().len();
        let visible = small["findings"].as_array_mut().unwrap();
        for row in rows {
            used += row.to_string().len() + usize::from(!visible.is_empty());
            if used > Hub::INFO_VALUE_BYTES { break }
            visible.push(row);
        }
    }
    small.to_string()
}
async fn publish(hub: &Arc<Hub>, pro: &str, v: &Value) {
    let _ = hub.set_info(&info_key(pro), &review_info_text(v)).await;
    publish_checks(hub, pro, v).await;
}
/// A kept order review (`current`) some of whose parts had no answer: only its parts are asked for again, and its BOM findings made anew;
/// everything else stands, the design being the same. None when the design changed meanwhile: then it takes a whole run.
pub async fn parts_again(hub: &Arc<Hub>, root: &Path, run: &Value) -> Option<Value> {
    let from = Instant::now(); let pro = crate::files::kicad::project::read(&root.to_string_lossy()).pro; if pro.is_empty() { return None }
    let (_ended, done) = tokio::sync::watch::channel(true); // no checks run beside it
    let (lines, open) = bom_lines(hub, &pro, Some(PartsWait { from, done })).await;
    let (r, old) = (root.to_path_buf(), run.clone());
    let v = tokio::task::spawn_blocking(move || {
        if old["fingerprint"].as_str() != Some(crate::settings::order::fingerprint(&r).as_str()) { return None }
        let v = with_bom(&old, bom_part(&r, &lines), open, crate::agents::now_s()); keep(&r, &v).ok()?; Some(v)
    }).await.ok()??;
    publish(hub, &pro, &v).await;
    Some(v)
}
/// `run` with its BOM findings, its lines about the BOM and its unanswered parts replaced; counts and verdict follow.
fn with_bom(run: &Value, (bom, said): (Vec<Finding>, Vec<String>), open: Option<Value>, at: u64) -> Value {
    let old: Vec<Finding> = run["findings"].as_array().into_iter().flatten().map(fd::from_json).filter(|f| f.source != "bom").collect();
    // as a run lists them: DRC, ERC, the second DRC and the fab's rules, then the BOM (`run_json` puts the must-changes first)
    let (mut fs, rest): (Vec<Finding>, Vec<Finding>) = old.into_iter().partition(|f| ["drc", "erc", stockdrc::SOURCE, "fab"].contains(&f.source.as_str()));
    fs.extend(bom); fs.extend(rest);
    let was: Vec<String> = run["skipped"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    let i = was.iter().position(|s| s.starts_with("BOM")).unwrap_or(0);
    let mut skipped: Vec<String> = was[..i].to_vec(); skipped.extend(said); skipped.extend(was[i..].iter().filter(|s| !s.starts_with("BOM")).cloned());
    let new = run_json(at, "", "", &Value::Null, &fs, &skipped, 0);
    let mut v = run.clone(); for k in ["at", "counts", "by_source", "verdict", "findings", "skipped"] { v[k] = new[k].clone() }
    verdict_of_unrun(&mut v);
    match open { Some(p) => v["parts"] = p, None => { if let Some(o) = v.as_object_mut() { o.remove("parts"); } } }
    v
}
/// One pass over the design's sources, for `run`, which began at `from`. The parts are asked for at once and the checks run meanwhile, so a
/// slow parts service costs only what is left after them; the checks that read files follow once the parts' lines are there.
async fn gather(hub: &Arc<Hub>, root: &Path, pro: &str, scope: &str, from: Instant) -> Result<Gathered, String> {
    let for_order = scope == "order"; let save = scope == "save";
    let (ended, done) = tokio::sync::watch::channel(false);
    let files = async {
        let (lines, open) = if pro.is_empty() { (vec![], None) } else { bom_lines(hub, pro, (!save).then_some(PartsWait { from, done })).await };
        let (home, r) = (hub.cfg.home.clone(), root.to_path_buf());
        let server = if !for_order || hub.setting("order.enabled").await.as_deref() == Some("off") { String::new() }
            else { crate::settings::fab::server_of(&hub.setting("order.server").await.unwrap_or_default()) };
        tokio::task::spawn_blocking(move || (run_files(&home, &r, &lines, for_order, &server), open.filter(|_| may_be_assembled(&r)))).await.map_err(|_| "the review failed".to_string())
    };
    if save {
        let ((mut fs, mut skipped), _) = files.await?;
        if !pro.is_empty() {
            skipped.push("DRC and ERC: run beside the design (the Checks panel); a full review waits for them fresh".into());
            let pcb = crate::files::kicad::project::read(&root.to_string_lossy()).pcb;
            let (g, gs) = stockdrc::check(hub, pro, &pcb, None, false).await; fs.extend(g); skipped.extend(gs);
        }
        let (iso_fs, iso_skip, iso) = outputs_iso(hub, root, false).await;
        fs.extend(iso_fs); skipped.extend(iso_skip);
        skipped.push("Agent-judged checks (datasheets against footprints): on demand and before an order".into());
        return Ok(Gathered { findings: fs, skipped, not_run: None, rev: Value::Null, iso, parts: None })
    }
    let checks = async {
        let run = if pro.is_empty() { None } else {
            let c = drc_erc(hub, pro).await;
            // the runtime's DRC is compared only when it ran fresh (a DRC skipped is said in its `skipped`)
            let drc_fresh = !c.skipped.iter().any(|x| x.starts_with("DRC")) && !c.rev["drc"].is_null();
            let own: Vec<Finding> = c.findings.iter().filter(|f| f.source == "drc").cloned().collect();
            let pcb = crate::files::kicad::project::read(&root.to_string_lossy()).pcb;
            let stock = stockdrc::check(hub, pro, &pcb, drc_fresh.then_some(&own[..]), true).await;
            Some((c, stock, outputs_fresh(hub, root, for_order).await))
        };
        let iso = outputs_iso(hub, root, true).await;
        ended.send_replace(true);
        (run, iso)
    };
    // listed in one order whichever ended first: DRC and ERC, the second DRC, the files' checks, the outputs
    let (files, (run, (iso_fs, iso_skip, iso))) = tokio::join!(files, checks);
    let ((mut fs, mut skipped), parts) = files?;
    let (mut rev, mut not_run) = (Value::Null, vec![]);
    if let Some((c, (g, gs), (o, os))) = run {
        let mut d = c.findings; d.extend(g); d.extend(fs); d.extend(o); fs = d;
        skipped.extend(c.skipped); skipped.extend(gs); skipped.extend(os);
        skipped.retain(|x| !x.starts_with("Outputs against the board: a fresh export"));
        rev = c.rev; not_run = c.not_run;
    }
    fs.extend(iso_fs); skipped.extend(iso_skip);
    Ok(Gathered { findings: fs, skipped, not_run: Some(not_run), rev, iso, parts })
}
/// The run's sources in the one Checks list (lane E's, kicad/checkrun.rs): each source's findings, labelled, with the run's when, scope
/// and what that source could not check. DRC and ERC are E's own and are not set from here.
pub const LABELS: &[(&str, &str)] = &[(stockdrc::SOURCE, stockdrc::LABEL), ("fab", "Fab rules"), ("bom", "BOM"), ("outputs", "Outputs"), ("assembly", "Assembly"), ("mech", "Mechanical")];
pub async fn publish_checks(hub: &Arc<Hub>, pro: &str, run: &Value) {
    use crate::files::kicad::checkrun as cr;
    let _ = cr::request(hub, "kicad.checks.watch", &json!({"project": pro})).await;
    let all: Vec<Finding> = run["findings"].as_array().into_iter().flatten().map(fd::from_json).collect();
    let skipped: Vec<&str> = run["skipped"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    for (id, label) in LABELS {
        let fs: Vec<Finding> = all.iter().filter(|f| f.source == *id).cloned().collect();
        let mine: Vec<&&str> = skipped.iter().filter(|s| { let l = s.to_ascii_lowercase(); match *id { "fab" => l.starts_with("fab"), "bom" => l.starts_with("bom"), "outputs" => l.starts_with("outputs"), "assembly" => l.starts_with("assembly"), _ => l.contains(".fab.json") } }).collect();
        let meta = json!({"label": label, "review": {"at": run["at"], "scope": run["scope"], "verdict": run["verdict"], "skipped": mine, "parts_line": if *id == "bom" { parts_line(run) } else { String::new() }}});
        if let Err(e) = cr::set_findings(hub, pro, id, fs, meta).await { eprintln!("review: the Checks list did not take {id}: {e}") }
    }
    // the findings as markers in the open KiCad (bp.13), DRC and ERC left to KiCad's own
    let mine: Vec<Finding> = all.into_iter().filter(|f| f.source != "drc" && f.source != "erc").collect();
    markers::send(hub, pro, &mine).await;
}
pub fn info_key(pro: &str) -> String { format!("review.{}", crate::files::kicad::kserve::digest(pro)) }
/// The last run kept in the project, whatever design it was of: its summary (no findings).
pub fn last(root: &Path) -> Value {
    let Some(v) = crate::plat::read_text(root.join(FILE)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return Value::Null };
    json!({"at": v["at"], "scope": v["scope"], "verdict": v["verdict"], "counts": v["counts"], "by_source": v["by_source"], "skipped": v["skipped"], "not_run": v["not_run"], "took_ms": v["took_ms"], "parts_line": parts_line(&v)})
}
/// Only an order review checks the quote options. A newer save or full run cannot stand in for it.
fn kept_order(root: &Path, fingerprint: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(&crate::plat::read_text(root.join(FILE)).ok()?).ok()?;
    (v["scope"] == "order" && v["fingerprint"].as_str()? == fingerprint).then_some(v)
}
/// The kept order review, when it is of the design as it is now: by its fingerprint, and by the files its DRC and ERC ran on. A run kept
/// before both were taken of the same files can carry this design's fingerprint and an older design's DRC.
pub fn current(root: &Path) -> Option<Value> { kept_order(root, &crate::settings::order::fingerprint(root)).filter(|v| rev_is(&v["rev"], &revs_now(root)) && all_ran(v)) }
/// Whether DRC and ERC ran in a kept run, those the project has. One in which they did not is not answered from again: what was in the way
/// (no KiCad, no memory, a DRC of seven minutes) may be gone, and no file changes with that.
fn all_ran(v: &Value) -> bool { v["not_run"].as_array().is_some_and(Vec::is_empty) }

/// The tool's answer: the run's summary and its findings (the first `max`), each with its id, severity in the review's words, where and the fix.
pub fn answer(v: &Value, max: usize) -> Value {
    let fs: Vec<Value> = v["findings"].as_array().into_iter().flatten().take(max).map(|f| { let mut f = f.clone(); f["level"] = json!(level(f["severity"].as_str().unwrap_or(""))); f }).collect();
    let mut out = json!({"verdict": v["verdict"], "scope": v["scope"], "counts": v["counts"], "by_source": v["by_source"], "skipped": v["skipped"], "took_ms": v["took_ms"], "findings": fs,
        "more": v["findings"].as_array().map_or(0, |a| a.len().saturating_sub(max)), "written": [".backplane/review.md", FILE]});
    if v["not_run"].as_array().is_some_and(|a| !a.is_empty()) { out["not_run"] = v["not_run"].clone(); }
    { let p = parts_line(v); if !p.is_empty() { out["parts_not_checked"] = json!(p) } }
    if v["gerber_iso"].is_object() { out["gerber_iso"] = v["gerber_iso"].clone(); }
    out
}

/// The evidence an agent judges (scope "judged"): the parts worth checking against their datasheets, what to do, and how to answer.
pub async fn judged_evidence(root: &Path) -> Result<Value, String> {
    let r = root.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let f = crate::files::kicad::project::read(&r.to_string_lossy());
        if f.pro.is_empty() { return Err("this project has no KiCad project".into()) }
        let sch = crate::files::kicad::bompanel::sch_of(&f.pro);
        let sheets = crate::files::kicad::bompanel::read_sheets(&sch);
        let texts: Vec<String> = sheets.iter().map(|s| String::from_utf8_lossy(&s.text).into_owned()).collect();
        let parts = crate::files::kicad::bom::parts(&crate::files::kicad::bompanel::project_name(&f.pro), &sheets);
        let pcb = crate::plat::read_text(&f.pcb).unwrap_or_default();
        let (ev, more) = judged::evidence(&parts, &texts, &pcb, 24);
        Ok(json!({"scope": "judged", "parts": ev, "more": more, "how": judged::HOW, "answer_with": "design_review_judged {findings: [{reference, pin?, severity, title, detail, page, confidence, fix?}], checked: [references], unchecked: [references]}"}))
    }).await.map_err(|_| "failed".to_string())?
}
/// An agent's judged answer kept: in the run (its own section, for the design as it is now), review.md, and the Checks list as "judged".
pub async fn judged_record(hub: &Arc<Hub>, root: &Path, a: &Value) -> Result<Value, String> {
    if crate::copy::on() { return Err(crate::copy::HOME_ONLY.into()) }
    let mut fs = judged::findings_of(a)?; fd::assign_ids(&mut fs);
    let names = |k: &str| a[k].as_array().map(|x| x.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>()).unwrap_or_default();
    let (checked, unchecked) = (names("checked"), names("unchecked"));
    let (r, fs2, c2, u2) = (root.to_path_buf(), fs.clone(), checked.clone(), unchecked.clone());
    let v = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let fp = crate::settings::order::fingerprint(&r);
        let mut v = crate::plat::read_text(r.join(FILE)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(json!({"findings": [], "skipped": [], "counts": {}, "verdict": "ok"}));
        v["judged"] = json!({"at": crate::agents::now_s(), "fingerprint": fp, "findings": fs2.iter().map(fd::to_json).collect::<Vec<_>>(), "checked": c2, "unchecked": u2, "counts": fd::counts(&fs2).to_json()});
        std::fs::create_dir_all(r.join(".backplane")).map_err(|e| e.to_string())?;
        std::fs::write(r.join(FILE), serde_json::to_string(&v).unwrap_or_default() + "\n").map_err(|e| e.to_string())?;
        std::fs::write(r.join(".backplane/review.md"), md(&v, "")).map_err(|e| e.to_string())?;
        Ok(v)
    }).await.map_err(|_| "failed".to_string())??;
    let pro = crate::files::kicad::project::read(&root.to_string_lossy()).pro;
    if !pro.is_empty() {
        let _ = crate::files::kicad::checkrun::request(hub, "kicad.checks.watch", &json!({"project": pro})).await;
        let meta = json!({"label": "Datasheets", "judged": true, "checked": checked, "unchecked": unchecked});
        if let Err(e) = crate::files::kicad::checkrun::set_findings(hub, &pro, "judged", fs, meta).await { eprintln!("review: the Checks list did not take judged: {e}") }
    }
    Ok(json!({"recorded": true, "counts": v["judged"]["counts"], "checked": v["judged"]["checked"].as_array().map_or(0, Vec::len), "written": ".backplane/review.md"}))
}

pub struct Tools(pub Arc<Hub>);
pub const TOOL: &str = "design_review";
pub const JUDGED: &str = "design_review_judged";
pub const GERBER_VERIFY: &str = "gerber_verify";
pub fn gerber_verify_def() -> Value {
    json!({
        "name": GERBER_VERIFY,
        "description": "Verify a Gerber/Excellon fabrication output set with exact integer-nanometre copper-to-netlist isomorphism (spanning-forest connectedness and Farkas separation certificates). Detects sub-micron sliver shorts, clear-polarity (LPC) hairline cuts, unplated/missing vias, and schematic-vs-Gerber pin swaps that raster visual comparison misses. Returns verdict (certified|failed|inconclusive|skipped), exact integer nm and board-mm coordinates, net names, pad pairs, conductor crossing chains for shorts, island counts and gaps for opens, net ties, and missing pads.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Optional Gerber output folder path (relative to project root or absolute inside project). Defaults to the newest Gerber set under mfg/ or gerbers/."},
                "netlist": {"type": "string", "description": "Optional KiCad .net (or NET: R1.1 C2.2) netlist file inside the project. Defaults to exporting the project's saved schematic netlist via kicad-cli, falling back to Gerber X2 net attributes."},
                "audit": {"type": "boolean", "description": "If true, force the full quadratic Farkas separation audit even above 1500 conductors."}
            },
            "required": []
        }
    })
}
pub fn judged_def() -> Value {
    json!({"name": JUDGED, "description": "Record the agent-judged part of the design review (after design_review with scope \"judged\" handed you the parts and their evidence): each mismatch between a part's symbol or footprint and its datasheet, with the datasheet page it rests on and your confidence. They are kept apart from Backplane's deterministic findings, marked agent-judged, in .backplane/review.md and the Checks list.",
        "inputSchema": {"type": "object", "properties": {"findings": {"type": "array", "items": {"type": "object"}, "description": "[{reference, pin?, severity: must change|should|note, title, detail, page (datasheet page and table or figure), confidence (0-1), fix?}]; none when everything matched"},
            "checked": {"type": "array", "items": {"type": "string"}, "description": "the references you checked"}, "unchecked": {"type": "array", "items": {"type": "string"}, "description": "the references you could not check (no datasheet)"}}, "required": ["findings", "checked"]}})
}
pub fn tool_def() -> Value {
    json!({"name": TOOL, "description": "Run Backplane's design review of this project: deterministic checks, each finding with its severity (must change, should, note), where it is (references, nets, files) and how to fix it. Sources: drc and erc (KiCad's, waited for fresh), fab (the project's fab limits DRC rules cannot say: options, board size, the narrowest track and smallest via against the free and costs-more limits, and whether the DRC rules hold the fab's section), bom (MPNs; stock and lifecycle where the BOM has them), outputs (Gerbers and drill files in mfg/: layers, outline, drill sizes, plus exact integer-nanometre Gerber-to-netlist short/open isomorphism verification), assembly (sides, fiducials, the placement file), mech (fab files' own DFM results). It writes .backplane/review.md and keeps the run; order_review record then takes its verdict and must-changes. The verdict is issues, too, when DRC or ERC did not run (not_run says why): the design is then not checked, not clean. scope: full (default) or order (also checks each ordered part’s options against the quote catalog), or save (file checks only, quick); judged hands you the parts to check against their datasheets (symbol pins, footprint pads and pitch) with how to answer (design_review_judged): run it on request and before an order.",
        "inputSchema": {"type": "object", "properties": {"scope": {"type": "string", "description": "full (default), order, save or judged"}, "max": {"type": "number", "description": "findings in the answer (default 60); all are in .backplane/review.md"}}, "required": []}})
}
impl crate::agents::mcp::ToolSet for Tools {
    fn list(&self, _thread: &str) -> Vec<Value> { vec![tool_def(), judged_def(), gerber_verify_def()] }
    fn owns(&self, name: &str) -> bool { name == TOOL || name == JUDGED || name == GERBER_VERIFY }
    fn call<'a>(&'a self, thread: &'a str, name: &'a str, a: &'a Value) -> crate::api::Fut<'a, (bool, Value)> {
        Box::pin(async move {
            let Some(r) = crate::files::root_of(&self.0, thread).await else { return (false, json!({"error": "this thread has no project folder"})) };
            let root = match crate::files::reach::design_root(&r.to_string_lossy()).await { Ok(r) => PathBuf::from(r), Err(s) => return (false, json!({"error": s.to_string()})) };
            if name == GERBER_VERIFY {
                let path = a.get("path").and_then(Value::as_str);
                let netlist = a.get("netlist").and_then(Value::as_str);
                let audit = a.get("audit").and_then(Value::as_bool);
                return match verify_gerbers(&self.0, &root, path, netlist, audit).await { Ok(v) => (true, v), Err(e) => (false, json!({"error": e})) };
            }
            if name == JUDGED { return match judged_record(&self.0, &root, a).await { Ok(v) => (true, v), Err(e) => (false, json!({"error": e})) } }
            if a["scope"] == "judged" { return match judged_evidence(&root).await { Ok(v) => (true, v), Err(e) => (false, json!({"error": e})) } }
            let scope = match a["scope"].as_str().unwrap_or("") { "save" => "save", "order" => "order", _ => "full" };
            match run(&self.0, &root, scope).await { Ok(v) => (true, answer(&v, a["max"].as_u64().unwrap_or(60) as usize)), Err(e) => (false, json!({"error": e})) }
        })
    }
}
pub fn start(hub: &Arc<Hub>, ag: Option<&Arc<crate::agents::Agents>>) {
    if let Some(ag) = ag { ag.add_tools(Arc::new(Tools(hub.clone()))) }
    policy::start(hub);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn put(p: PathBuf, t: &str) { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, t).unwrap() }
    #[test]
    fn review_rigid_options_block_unsupported_requests_before_quote() {
        let root = crate::plat::tmp::dir("review-options");
        let home = crate::plat::tmp::dir("review-home");
        put(root.join("a.fab.json"), r#"{"kind":"pcb","options":{"layers":4,"finish":"enig"}}"#);
        put(root.join("b.fab.json"), r#"{"kind":"pcb","options":{"layers":4,"via_fill":"epoxy_filled","impedance":50,"impedance_tolerance_pct":10,"stackup":"example"}}"#);
        put(root.join("c.fab.json"), r#"{"kind":"hdi","options":{"via_fill":"epoxy_filled"}}"#);
        put(root.join("d.fab.json"), r#"{"kind":"pcb","order":false,"options":{"via_fill":"plugged"}}"#);
        let (ordinary, _) = run_files(&home, &root, &[], false, "");
        assert!(ordinary.iter().all(|f| f.rule != "fab_order_options"));
        // an order server that knows the later options has nothing against them; one that cannot be asked, or lacks them, does
        let server = |keys: &str| {
            let list = json!({"kinds": {"pcb": {"options": keys.split(' ').map(|k| json!({"key": k})).collect::<Vec<_>>()}}}).to_string();
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let url = format!("http://{}", l.local_addr().unwrap());
            std::thread::spawn(move || for mut c in l.incoming().flatten() { use std::io::{Read, Write}; let _ = c.read(&mut [0u8; 4096]);
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{list}", list.len()); });
            url
        };
        let rule = |s: &str| run_files(&home, &root, &[], true, s).0.iter().filter(|f| f.rule.starts_with("fab_order_options")).map(|f| f.rule.clone()).collect::<Vec<_>>();
        assert!(rule(&server("layers finish via_fill impedance impedance_tolerance_pct stackup")).is_empty());
        assert_eq!(rule(""), ["fab_order_options_unknown"]);
        let (fs, skipped) = run_files(&home, &root, &[], true, &server("layers finish"));
        let run = run_json(1, "order", "fp", &Value::Null, &fs, &skipped, 0);
        let mut cached = run.clone();
        cached["fingerprint"] = json!(crate::settings::order::fingerprint(&root));
        cached["not_run"] = json!([]);
        put(root.join(FILE), &cached.to_string());
        assert!(current(&root).is_some());
        cached["scope"] = json!("save");
        put(root.join(FILE), &cached.to_string());
        assert!(current(&root).is_none());
        let issues = must_lines(&run, 8);
        assert_eq!(issues.len(), 1, "{issues:?}");
        for key in ["b.fab.json", "via_fill", "impedance", "impedance_tolerance_pct", "stackup"] {
            assert!(issues[0].contains(key), "{issues:?}");
        }
    }
    #[test] fn only_a_check_put_off_for_memory_ends_the_wait() {
        let s = |state: &str, asked: bool, reason: &str| json!({"state": state, "asked": asked, "reason": reason});
        let low = || s("deferred", true, "low memory (it needs about 2.0 GB free and 0.6 GB is free)"); let sum = |d: Value, e: Value| json!({"drc": d, "erc": e});
        assert!(!worth_waiting(&sum(low(), low()), false)); assert!(!worth_waiting(&sum(low(), Value::Null), false), "no schematic");
        assert!(!worth_waiting(&sum(low(), s("fresh", false, "")), false)); assert!(!worth_waiting(&sum(low(), s("failed", false, "x")), false));
        assert!(worth_waiting(&sum(low(), s("fresh", false, "")), true), "the ERC that has just ended held memory: looked at once more");
        assert!(worth_waiting(&sum(low(), s("running", false, "")), true)); assert!(worth_waiting(&sum(low(), s("none", true, "")), false), "not started yet");
        for r in ["a DRC in KiCad is running", "another kicad-cli is running"] { assert!(worth_waiting(&sum(s("deferred", true, r), Value::Null), false), "{r}") }
        assert!(worth_waiting(&sum(s("deferred", false, "low memory (x)"), Value::Null), false), "a background run's: this one is asked for first");
        assert_eq!(why_not(&low(), 300), "it needs about 2.0 GB free and 0.6 GB is free"); assert_eq!(why_not(&s("deferred", true, "a DRC in KiCad is running"), 300), "it was put off for 5 minutes (a DRC in KiCad is running)");
    }
    #[test] fn a_run_without_drc_is_never_ok() {
        let mut v = run_json(1, "full", "fp", &Value::Null, &[], &[], 3); v["not_run"] = json!([]); verdict_of_unrun(&mut v); assert_eq!(v["verdict"], "ok");
        let line = "DRC did not run on the saved board: it needs about 2.0 GB free and 0.6 GB is free";
        v["not_run"] = json!([line]); verdict_of_unrun(&mut v); assert_eq!(v["verdict"], "issues"); assert_eq!((&answer(&v, 9)["verdict"], &answer(&v, 9)["not_run"]), (&json!("issues"), &json!([line])));
        assert!(md(&v, "").contains(&format!("\n{line}.\n"))); assert_eq!(with_bom(&v, (vec![], vec![]), None, 9)["verdict"], "issues", "new answers about parts do not make up for it");
    }
    #[test] fn parts_without_an_answer_are_said_beside_the_verdict_and_change_nothing_else() {
        let f = |src: &str, sev: &str, rule: &str| Finding { source: src.into(), severity: sev.into(), rule: rule.into(), id: format!("{src}:{rule}"), ..Default::default() };
        let fs = [f("drc", "warning", "d"), f("bom", "info", "old"), f("mech", "warning", "m")]; let sk: Vec<String> = ["Fab: x", "BOM stock: lookup pending for U1", "ERC y"].map(String::from).to_vec();
        let mut run = run_json(1, "order", "fp", &json!({"drc": "r"}), &fs, &sk, 3); run["not_run"] = json!([]); run["judged"] = json!({"kept": true}); assert_eq!(parts_line(&run), "");
        // each form is the catalogs' own
        let en = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../i18n/en.msg")).unwrap();
        for why in ["silent", "busy", "refused", "late"] {
            run["parts"] = json!({"open": 11, "of": 12, "why": why}); let msg = en.lines().find_map(|l| l.strip_prefix(&format!("review.parts.{why} = "))).unwrap();
            assert_eq!(parts_line(&run), msg.replace("{n}", "11").replace("{of}", "12"));
        }
        assert!(md(&run, "").contains(&parts_line(&run))); assert_eq!(answer(&run, 9)["parts_not_checked"], parts_line(&run)); assert_eq!((&run["verdict"], &run["not_run"]), (&json!("ok"), &json!([])));
        assert!(run["findings"].as_array().unwrap().iter().all(|f| !f["title"].as_str().unwrap().contains("Parts not")), "no finding");
        // asked again and answered: the BOM's findings and lines are the new ones, the rest stands
        let v = with_bom(&run, (vec![f("bom", "error", "out")], vec!["BOM stock: 1 lines not checked".into()]), None, 9);
        assert_eq!(v["findings"].as_array().unwrap().iter().map(|f| f["rule"].as_str().unwrap()).collect::<Vec<_>>(), ["out", "d", "m"]); assert_eq!(v["skipped"], json!(["Fab: x", "BOM stock: 1 lines not checked", "ERC y"]));
        assert_eq!((&v["verdict"], &v["counts"]["error"], &v["at"], &v["scope"], &v["fingerprint"], &v["rev"], &v["judged"]), (&json!("issues"), &json!(1), &json!(9), &json!("order"), &json!("fp"), &json!({"drc": "r"}), &json!({"kept": true}))); assert!(v["parts"].is_null() && parts_line(&v).is_empty());
        let silent = with_bom(&run, (vec![], vec!["BOM stock: lookup pending for U1".into()]), Some(json!({"open": 1, "of": 1, "why": "silent"})), 9); assert_eq!(silent["verdict"], "ok"); assert_eq!(silent["parts"]["open"], 1);
    }
    #[test] fn why_the_parts_had_no_answer() {
        let l = |w: &str| json!([{"stock": {"status": "unknown", "why": w}}]);
        for (why, lines, k) in [("a rate limit", Value::Null, "busy"), ("it failed the calls", Value::Null, "refused"), ("it did not answer", Value::Null, "silent"), ("the time was up", Value::Null, "late"),
            ("the calls failed", l("(28) Operation timed out after 30001 milliseconds"), "silent"), ("the calls failed", l("no answer in 45 s"), "silent"), ("the calls failed", l("it answered HTTP 500"), "refused")] { assert_eq!(open_why(why, &lines), k, "{why}") }
        // a part the fab does not have is an answer, and a search the person turned off is no failure
        let bom = |s: Value| json!({"lines": [{"stock": s}]});
        for (s, n) in [(json!({"status": "checking"}), 1), (json!({"status": "unknown", "why": "it answered HTTP 500"}), 1), (json!({"status": "unknown", "why": "not in the fab's stock"}), 0), (json!({"status": "unknown", "why": "the parts search is turned off"}), 0), (json!({"status": "in"}), 0), (Value::Null, 0)] { assert_eq!(unanswered(&bom(s.clone())), n, "{s}") }
    }
    #[test] fn parts_matter_only_to_a_board_the_fab_may_assemble() {
        let t = crate::plat::tmp::dir("review-assembled"); let r: &Path = &t; put(r.join("b/b.kicad_pro"), "{}"); put(r.join("b/b.kicad_pcb"), "(kicad_pcb)");
        let fab = |k: &str, o: Value| { put(r.join("b/b.fab.json"), &json!({"kind": k, "name": "B", "options": o}).to_string()); may_be_assembled(r) };
        assert!(may_be_assembled(r), "no fab file yet: a rigid board"); assert!(fab("pcb", json!({}))); assert!(!fab("pcb", json!({"assemble": false}))); assert!(!fab("aluminum", json!({}))); assert!(!fab("flex", json!({})));
        let t = crate::plat::tmp::dir("review-nopcb"); assert!(!may_be_assembled(&t));
    }
    #[test] fn a_review_that_stopped_early_leaves_its_time_to_the_next() {
        let t = Instant::now(); let s = Duration::from_secs; let (a, b) = ("/left/a.kicad_pro", "/left/b.kicad_pro");
        assert_eq!(take_left(a, t), s(0));
        leave(a, t, s(8)); assert_eq!(take_left(b, t), s(0), "another project's"); assert_eq!(take_left(a, t + s(5)), s(12)); assert_eq!(take_left(a, t + s(5)), s(0), "once");
        leave(a, t, s(25)); assert_eq!(take_left(a, t), s(0), "it waited to its end");
        leave(a, t, s(8)); assert_eq!(take_left(a, t + s(60)), s(0), "a minute later it starts as any other");
    }
    #[test] fn outputs_that_could_not_be_compared_are_a_finding_before_an_order_and_a_line_otherwise() {
        let found = |differ: &[&str], unknown: &[&str]| Ok(fresh::Found { differ: differ.iter().map(|s| s.to_string()).collect(), unknown: unknown.iter().map(|s| s.to_string()).collect(), same: 1 });
        let rules = |(f, s): (Vec<Finding>, Vec<String>)| (f.iter().map(|f| format!("{} {}", f.severity, f.rule)).collect::<Vec<_>>(), s.len());
        assert_eq!(rules(outputs_said("mfg/a", found(&[], &[]), true)), (vec![], 0));
        assert_eq!(rules(outputs_said("mfg/a", found(&["F.Cu"], &[]), false)), (vec!["warning outputs_stale".to_string()], 0));
        for r in [found(&[], &["made by KiCad 9.0.2"]), Err("no kicad-cli".to_string())] {
            assert_eq!(rules(outputs_said("mfg/a", r.clone(), true)), (vec!["warning outputs_unknown".to_string()], 0));
            let (f, s) = outputs_said("mfg/a", r, false); assert!(f.is_empty() && s.len() == 1 && s[0].starts_with("Outputs against the board: ") && s[0].contains("age is not known"), "{s:?}");
        }
    }
    #[test] fn a_renamed_layer_is_in_the_set_by_what_its_gerber_says() {
        let t = crate::plat::tmp::dir("review-layers"); let g = |f: &str| format!("%TF.GenerationSoftware,KiCad,Pcbnew,10*%\n%TF.FileFunction,{f}*%\n");
        for (n, f) in [("Top Layer", "Copper,L1,Top"), ("L2GND", "Copper,L2,Inr"), ("Bottom Layer", "Copper,L3,Bot"), ("Edge_Cuts", "Profile,NP"), ("Top Solder", "Soldermask,Top"), ("Bottom Solder", "Soldermask,Bot")] { put(t.join(format!("mfg/a/b-{n}.gbr")), &g(f)) }
        let missing = |n| checks::outputs(newest_outputs_for(&t, None).0.as_ref(), n, &[]).into_iter().find(|f| f.rule == "outputs_layers").map(|f| f.title);
        assert_eq!(missing(3), None);
        std::fs::remove_file(t.join("mfg/a/b-L2GND.gbr")).unwrap(); assert!(missing(3).unwrap().contains("In1.Cu"));
    }
    #[test] fn review_run_the_files_of_a_project_give_findings_by_source_and_say_what_they_skipped() {
        let t = crate::plat::tmp::dir("review-run"); let r: &Path = &t; let h = crate::plat::tmp::dir("review-home");
        put(r.join("b/b.kicad_pro"), r#"{"board":{"design_settings":{"rules":{"min_clearance":0.0}}},"net_settings":{"classes":[{"name":"Default","clearance":0.2}]}}"#);
        put(r.join("b/b.kicad_pcb"), "(kicad_pcb\n\t(general\n\t\t(thickness 1.6)\n\t)\n\t(layers\n\t\t(0 \"F.Cu\" signal)\n\t\t(2 \"B.Cu\" signal)\n\t)\n\t(segment\n\t\t(start 1 2)\n\t\t(end 3 4)\n\t\t(width 0.05)\n\t\t(layer \"F.Cu\")\n\t\t(net \"A\")\n\t)\n)\n");
        put(r.join("b/b.fab.json"), r#"{"kind":"pcb","name":"B","qty":5,"options":{"layers":2},"features":{"width_mm":30,"height_mm":20}}"#);
        put(r.join("mech/c.fab.json"), r#"{"kind":"3dp","name":"Case"}"#);
        let lines = vec![json!({"refs": ["R1"], "qty": 1, "mpn": "", "dnp": false})];
        let (fs, sk) = run_files(&h, r, &lines, false, "");
        let src = |s: &str| fs.iter().filter(|f| f.source == s).map(|f| f.rule.as_str()).collect::<Vec<_>>();
        assert!(src("fab").contains(&"fab_rules_section") && src("fab").contains(&"fab_limit"), "{:?}", src("fab"));
        assert_eq!(src("bom"), ["bom_no_mpn"]); assert_eq!(src("outputs"), ["outputs_none"]);
        assert!(fs.iter().all(|f| !f.id.is_empty() && f.id.starts_with(&f.source)), "ids from E's model");
        assert!(sk.iter().any(|s| s.contains("stock")) && sk.iter().any(|s| s.contains("walls")), "{sk:?}");
        let v = run_json(1, "save", "fp", &Value::Null, &fs, &sk, 3);
        assert_eq!(v["verdict"], "issues"); assert_eq!(v["by_source"]["bom"]["error"], 1);
        let lines = must_lines(&v, 8); assert!(lines.iter().any(|l| l.starts_with("R1: no manufacturer part number") || l.contains("R1")), "{lines:?}");
        let m = md(&v, "Checked by hand: the antenna keepout."); assert!(m.contains("## Must change") && m.contains("## Not checked") && m.contains("antenna keepout"), "{m}");
        assert_eq!(answer(&v, 1)["findings"].as_array().unwrap().len(), 1); assert_eq!(answer(&v, 1)["findings"][0]["level"], "must change");
    }
    #[test] fn review_info_text_fits_hub_info_limit() {
        let findings: Vec<Value> = (0..300).map(|i| json!({"id": format!("bom-{i}"), "severity": "error", "title": format!("Finding {i}"), "detail": "x".repeat(400)})).collect();
        let v = json!({"verdict": "issues", "counts": {"error": 300}, "findings": findings});
        let raw = review_info_text(&v);
        assert!(raw.len() <= Hub::INFO_VALUE_BYTES);
        let parsed: Value = serde_json::from_str(&raw).unwrap();
        let kept = parsed["findings"].as_array().unwrap().len();
        assert!(kept > 0 && kept < 300);
        assert_eq!(parsed["counts"]["error"], 300);
    }

    #[test] fn shared_stems_and_mixed_sets_do_not_override_board_identity() {
        let t = crate::plat::tmp::dir("review-shared-stem");
        put(t.join("main.kicad_pcb"), "(kicad_pcb)");
        let sub = t.join("sub/main.kicad_pcb");
        put(sub.clone(), "(kicad_pcb)");
        put(t.join("mfg/gerbers/main-F_Cu.gbr"), "G04*");
        assert!(newest_outputs_for(&t, Some(&sub.to_string_lossy())).0.is_none());
        put(t.join("mfg/gerbers/other-B_Cu.gbr"), "G04*");
        assert!(newest_outputs_for(&t, Some(&t.join("main.kicad_pcb").to_string_lossy())).0.is_none());
    }

    #[test] fn newest_outputs_for_matches_target_board_and_never_picks_wrong_board_gerbers() {
        let t = crate::plat::tmp::dir("review-multiboard-outputs");
        let root: &Path = &t;
        let g = "%TF.GenerationSoftware,KiCad,Pcbnew,10*%\n%TF.FileFunction,Copper,L1,Top*%\n";
        // Parent board at root with its own mfg/gerbers
        put(root.join("parent.kicad_pro"), "{}");
        let parent_pcb = root.join("parent.kicad_pcb");
        put(parent_pcb.clone(), "(kicad_pcb)");
        put(root.join("mfg/gerbers/parent-F_Cu.gbr"), g);

        // Sub-board in a nested folder without Gerbers yet: must NOT match parent's mfg/gerbers!
        let sub_dir = root.join("sub/prog_board");
        put(sub_dir.join("prog_board.kicad_pro"), "{}");
        let sub_pcb = sub_dir.join("prog_board.kicad_pcb");
        put(sub_pcb.clone(), "(kicad_pcb)");
        let (none_for_sub, _) = newest_outputs_for(root, Some(&sub_pcb.to_string_lossy()));
        assert!(none_for_sub.is_none(), "sub-board with no Gerbers must not fall back to parent board's mfg/gerbers: {:?}", none_for_sub.as_ref().map(|o| o.dir.as_str()));

        // Once sub-board exports to sub/prog_board/mfg/gerbers, it matches its own folder
        // even if parent's root mfg/gerbers is touched more recently.
        put(sub_dir.join("mfg/gerbers/prog_board-F_Cu.gbr"), g);
        std::thread::sleep(std::time::Duration::from_millis(20));
        put(root.join("mfg/gerbers/parent-B_Cu.gbr"), g);
        let (sub_out, _) = newest_outputs_for(root, Some(&sub_pcb.to_string_lossy()));
        assert_eq!(sub_out.as_ref().map(|o| o.dir.as_str()), Some("sub/prog_board/mfg/gerbers"));

        // Parent board with a newer sub-board export under root/mfg/prog_out still selects parent's mfg/gerbers!
        std::thread::sleep(std::time::Duration::from_millis(20));
        put(root.join("mfg/prog_out/prog_board-F_Cu.gbr"), g);
        let (parent_out, _) = newest_outputs_for(root, Some(&parent_pcb.to_string_lossy()));
        assert_eq!(parent_out.as_ref().map(|o| o.dir.as_str()), Some("mfg/gerbers"));
    }
}
