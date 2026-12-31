//! The BOM management panel (docs/MANAGEMENT.md): the project's schematic as BOM lines, live with the design, published as info
//! `mgmt.bom.<digest>` for the desktop and the phones.
//!
//! Where the parts come from (`source`): "kicad" while the project's GUI KiCad has its schematic open (GetItems KOT_SCH_SYMBOL over its API,
//! once a second: an edit in the editor, or an agent's through it, shows without a save), else "file" (the saved schematic and every sheet it
//! reaches, read again when any of them changes on disk: their stamps are polled twice a second). Either while a client has shown the project
//! in the last half hour.
//!
//! Published: {badge: {n, tone}, source, at, parts, missing_mpn, dnp, lines: [{id, refs, qty, value, footprint, mpn, mfr, fab, dnp}]}.
//! `id` is the line's first reference (what an edit names); `fab` is the fab's part number field (`LCSC`). The badge counts the lines
//! the manufacturing review would stop on (no MPN), once some line has an MPN or a fab number, as bom::rules does.
use super::{bom, mgmt, parts, plotread, watch};
use crate::hub::Hub;
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet, VecDeque}, sync::{Arc, Mutex, OnceLock, Weak}, time::{Duration, Instant}};

/// How long a project stays watched after a client last showed it.
const WATCH_FOR: Duration = Duration::from_secs(30 * 60);
const POLL: Duration = Duration::from_millis(500);
/// A GUI KiCad's schematic is read every this many polls (1 s).
const LIVE_EVERY: u64 = 2;
/// While the root sheet is absent, still pick up a changed fab quantity every 10 s.
const MISSING_FULL_EVERY: u64 = 20;
const MAX_SHEETS: usize = 64;
/// Lines past this are not sent (the info value's bound); `more` says how many were left out.
const MAX_LINES: usize = 400;

/// Every reference on a line shares its sourcing fields, including blank assignments.
pub fn lines(ps: &[bom::Part]) -> Vec<Value> {
    bom::group(ps).into_iter().map(|l| {
        let first = l.refs.first().cloned().unwrap_or_default();
        json!({"id": first, "refs": l.refs, "qty": l.qty, "value": l.value, "footprint": l.footprint, "mpn": l.mpn, "mfr": l.mfr, "fab": l.fab, "dnp": l.dnp})
    }).collect()
}
/// Lines that need an MPN: none until some line has an MPN or a fab number (a BOM nobody has started on is not a hundred warnings);
/// DNP lines are not ordered, so they need none.
pub fn missing_mpn(ls: &[Value]) -> usize {
    let started = ls.iter().any(|l| l["dnp"] != true && lookup_key(l).is_some());
    if !started { return 0 }
    ls.iter().filter(|l| l["dnp"] != true && field(l, "mpn").is_empty()).count()
}
fn field<'a>(l: &'a Value, k: &str) -> &'a str { l[k].as_str().unwrap_or("").trim() }
fn lookup_key(l: &Value) -> Option<String> { parts::key_of(field(l, "fab"), field(l, "mpn")) }
/// An MPN lookup can resolve to the same catalogue item as an explicit LCSC assignment.
pub(crate) fn stock_key(l: &Value) -> Option<String> {
    parts::key_of(field(&l["stock"], "fab"), "").or_else(|| lookup_key(l))
}
pub(super) fn line_mfr(l: &Value) -> &str {
    let m = field(l, "mfr");
    if m.is_empty() { field(&l["stock"], "mfr") } else { m }
}
/// An exact stock count for the wrong orderable part is no evidence of availability.
fn quote_conflict(l: &Value, q: &parts::Quote, boards: u64) -> Option<Value> {
    if q.missing || !q.err.is_empty() { return None }
    let (fab, mpn) = (field(l, "fab"), field(l, "mpn"));
    let mfr = field(l, "mfr");
    let (field_name, asked, got) = if !fab.is_empty() && !q.fab.trim().is_empty() && !fab.eq_ignore_ascii_case(q.fab.trim()) {
        ("LCSC", fab, q.fab.trim())
    } else if !mpn.is_empty() && !q.model.trim().is_empty() && !parts::same_mpn(mpn, q.model.trim()) {
        ("MPN", mpn, q.model.trim())
    } else if !mfr.is_empty() && !q.mfr.trim().is_empty() && !parts::same_maker(mfr, &q.mfr) {
        ("manufacturer", mfr, q.mfr.trim())
    } else { return None };
    let need = l["qty"].as_u64().unwrap_or(1).saturating_mul(boards.max(1));
    Some(json!({"status":"unknown", "why":format!("catalogue returned {got} for {field_name} {asked}"),
        "conflict":{"field":field_name, "asked":asked, "got":got}, "need":need, "at":q.at}))
}
/// A single order code cannot specify two different models. Ignore formatting differences
/// already accepted by the catalogue search and leave unassigned parts to the missing MPN check.
pub fn conflicting_mpns(ls: &[Value]) -> Vec<(String, Vec<&Value>)> {
    let mut by_fab = std::collections::BTreeMap::<_, Vec<_>>::new();
    for l in ls.iter().filter(|l| l["dnp"] != true && !field(l, "mpn").is_empty()) {
        let mut fab = field(l, "fab");
        if fab.is_empty() { fab = field(&l["stock"], "fab") }
        if !fab.is_empty() { by_fab.entry(fab.to_ascii_uppercase()).or_default().push(l) }
    }
    by_fab.into_iter().filter(|(_, group)| {
        let first = field(group[0], "mpn");
        group.iter().skip(1).any(|l| !parts::same_mpn(first, field(l, "mpn")))
    }).collect()
}
/// Pre-flight fab assembly readiness summary across non-DNP BOM lines: stock blockers, unassigned part numbers, and Basic/Preferred vs Extended counts.
pub fn readiness(ls: &[Value], missing_mpn: usize) -> Value {
    let (mut total, mut in_stock, mut low, mut out, mut unknown, mut checking, mut unassigned) = (0usize, 0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    let (mut basic, mut preferred, mut extended) = (0usize, 0usize, 0usize);
    let mut extended_parts = HashSet::new();
    for l in ls {
        if l["dnp"] == true { continue }
        total += 1;
        let has_id = !l["mpn"].as_str().unwrap_or("").trim().is_empty() || !l["fab"].as_str().unwrap_or("").trim().is_empty();
        if !has_id { unassigned += 1; continue }
        match l["stock"]["status"].as_str().unwrap_or("") {
            "in" => in_stock += 1,
            "low" => low += 1,
            "out" => out += 1,
            "unknown" => unknown += 1,
            "checking" => checking += 1,
            _ => unknown += 1,
        }
        match l["stock"]["class"].as_str().unwrap_or("") {
            "basic" => basic += 1,
            "preferred" => preferred += 1,
            "extended" => { extended += 1; extended_parts.insert(stock_key(l)); }
            _ => {}
        }
    }
    let conflicts = conflicting_mpns(ls).len();
    let issues = out + low + unknown + unassigned + conflicts;
    let ready = total > 0 && checking == 0 && out == 0 && unknown == 0 && unassigned == 0 && missing_mpn == 0 && conflicts == 0;
    json!({
        "total": total, "in_stock": in_stock, "low": low, "out": out, "unknown": unknown,
        "checking": checking, "unassigned": unassigned, "missing_mpn": missing_mpn,
        "basic": basic, "preferred": preferred, "extended": extended,
        "extended_fee_est": extended_parts.len() * 3, "conflicts": conflicts, "issues": issues, "ready": ready,
    })
}
/// The panel's data for a set of parts. `boards`: how many boards are made (the fab file's qty); `quote`: the fab's stock for a lookup key
/// (kicad/parts.rs), None while it is being checked. Each line that can be looked up carries `stock` (parts::line_stock) for its quantity
/// across every populated line drawing from that stock pool. Cost is still per board.
pub fn data(ps: &[bom::Part], source: &str, at: u64, boards: u64, quote: &dyn Fn(&str) -> Option<parts::Quote>) -> Value {
    let mut ls = lines(ps);
    let miss = missing_mpn(&ls);
    let dnp = ls.iter().filter(|l| l["dnp"] == true).count();
    let (mut out, mut checking, mut looked, mut priced, mut cost) = (0usize, 0usize, 0usize, 0usize, 0f64);
    let mut quotes = HashMap::new();
    let mut pools = std::collections::BTreeMap::<String, Vec<(usize, String)>>::new();
    let mut mismatches = 0;
    for (i, l) in ls.iter_mut().enumerate().filter(|(_, l)| l["dnp"] != true) {
        let Some(k) = lookup_key(l) else { continue };
        looked += 1;
        l["key"] = json!(k);
        let q = quotes.entry(k.clone()).or_insert_with(|| quote(&k));
        let answer = q.as_ref().filter(|q| !q.missing && q.err.is_empty());
        if let Some(conflict) = answer.and_then(|q| quote_conflict(l, q, boards)) {
            l["stock"] = conflict;
            mismatches += 1;
            continue
        }
        let pool = answer.and_then(|q| parts::key_of(&q.fab, "")).unwrap_or_else(|| k.clone());
        pools.entry(pool).or_default().push((i, k));
    }
    for (pool, mut rows) in pools {
        // Catalogue and MPN lookups refresh independently. A newer negative answer
        // supersedes a stale hit. At equal times prefer the direct lookup.
        let best = rows.iter().filter_map(|(_, k)| {
            quotes[k].as_ref().map(|q| ((q.at, k == &pool, k), q))
        }).max_by_key(|(rank, _)| *rank).map(|(_, q)| q);
        let mut need = 0u64;
        rows.retain(|(i, _)| {
            let l = &mut ls[*i];
            if let Some(conflict) = best.and_then(|q| quote_conflict(l, q, boards)) {
                l["stock"] = conflict;
                mismatches += 1;
                return false
            }
            need = need.saturating_add(l["qty"].as_u64().unwrap_or(1).saturating_mul(boards.max(1)));
            true
        });
        for (i, k) in rows {
            let l = &mut ls[i];
            // A pending direct lookup stays pending even if another key claims this code.
            let selected = quotes[&k].as_ref().and(best);
            let mut st = parts::line_stock(selected, need);
            if let Some(q) = selected.filter(|q| !q.missing && q.err.is_empty()) {
                if !q.model.is_empty() { st["model"] = json!(q.model); }
                if !q.mfr.is_empty() { st["mfr"] = json!(q.mfr); }
            }
            match st["status"].as_str().unwrap_or("") { "out" => out += 1, "checking" => checking += 1, _ => {} }
            if let Some(p) = st["price"].as_f64() { priced += 1; cost += p * l["qty"].as_u64().unwrap_or(1) as f64; }
            l["stock"] = st;
        }
    }
    // Lifecycle histories are keyed by the supplier code. A disputed model must never
    // register a distributor reading under the other model's key.
    let ambiguous: HashSet<_> = conflicting_mpns(&ls).into_iter().map(|(fab, _)| fab).collect();
    if !ambiguous.is_empty() {
        for l in &mut ls {
            let fab = field(l, "fab");
            let fab = if fab.is_empty() { field(&l["stock"], "fab") } else { fab };
            if ambiguous.contains(&fab.to_ascii_uppercase()) { l["ambiguous_mpn"] = json!(true) }
        }
    }
    let ready = readiness(&ls, miss);
    let more = ls.len().saturating_sub(MAX_LINES);
    let conflicts = ready["conflicts"].as_u64().unwrap_or(0) as usize + mismatches;
    let n = miss + out + conflicts;
    json!({"badge": {"n": n, "tone": if out + conflicts > 0 { "bad" } else if n > 0 { "warn" } else { "" }}, "source": source, "at": at, "parts": ps.len(), "lines": ls,
        "missing_mpn": miss, "out": out, "checking": checking, "dnp": dnp, "more": more, "boards": boards.max(1), "lookups": looked, "priced": priced, "paused": checking > 0 && parts::paused(), "cost": (cost * 10000.0).round() / 10000.0, "stock_note": STOCK_NOTE, "readiness": ready})
}
/// Where the stock and prices come from, said under the panel's top row on every client (parts.rs: one parts catalogue, by MCP); other distributors are the
/// agent's, by their API keys. Names no fab.
pub const STOCK_NOTE: &str = "Stock and prices come from one distributor's catalogue. To check others, add their API keys in Settings › API keys and ask your agent.";
pub(super) fn lifecycle_key(l: &Value) -> Option<&str> {
    if l["stock"]["conflict"].is_object() || l["ambiguous_mpn"] == true { return None }
    let key = l["key"].as_str()?;
    let mpn = field(l, "mpn");
    // A supplier code is a different namespace. Wait until the catalogue confirms
    // that the MPN being enrolled actually belongs to that code.
    if key.starts_with("fab:") && !mpn.is_empty() && !parts::same_mpn(mpn, field(&l["stock"], "model")) { return None }
    Some(key)
}
/// A line's `lifecycle` {status: active|nrnd|eol|unknown, words (the distributor's own), source, checked} from its part's history, and
/// `library` {class: basic|preferred|extended, checked} from its stock answer; neither when the part was never checked.
pub fn annotate(l: &mut Value, hist: &HashMap<String, Vec<Value>>) {
    if !l["key"].is_string() { return }
    let key = lifecycle_key(l);
    let ss = key.and_then(|key| hist.get(key)).map(Vec::as_slice).unwrap_or(&[]);
    let valid = |s: &&Value| super::parthist::life_matches(s, key.unwrap_or(""), field(l, "mpn"), line_mfr(l));
    // the latest reading that said something (a distributor that states none does not undo another's word), else the latest reading
    let said = ss.iter().rev().filter(valid).find(|s| s["life_at"].is_u64() && s["lifecycle"].as_str().map_or(false, |w| !w.is_empty()));
    if let Some(r) = said.or_else(|| ss.iter().rev().filter(valid).find(|s| s["life_at"].is_u64())) {
        let words = r["lifecycle"].as_str().unwrap_or("");
        l["lifecycle"] = json!({"status": super::lifepanel::lifecycle_of(words), "words": words, "source": r["source"].as_str().unwrap_or("mouser"), "checked": r["life_at"]});
    }
    let st = &l["stock"];
    if let (Some(c), Some(at)) = (st["class"].as_str().filter(|c| !c.is_empty()), st["at"].as_u64()) { l["library"] = json!({"class": c, "checked": at}); }
    if let Some(at) = l["stock"]["at"].as_u64() { l["stock"]["checked"] = json!(at); }
}
/// How many boards the project makes: the `qty` of the first ordered board fab file (`<name>.fab.json`, a board kind with `order != false`) in the project, else 1.
pub fn boards_of(pro: &str) -> u64 {
    let Some(dir) = std::path::Path::new(pro).parent() else { return 1 };
    crate::settings::fab::find_fab(dir).into_iter()
        .filter_map(|rel| serde_json::from_str::<Value>(&crate::plat::read_text(dir.join(rel)).ok()?).ok())
        .find(|v| crate::fab::model::KINDS.contains(&v["kind"].as_str().unwrap_or("")) && v["order"] != false)
        .and_then(|v| v["qty"].as_u64()).filter(|q| *q > 0).unwrap_or(1)
}

/// The schematic files of a project: its root sheet and every sheet it reaches (once each, at most MAX_SHEETS), with their bytes.
pub fn read_sheets(root: &str) -> Vec<bom::Sheet> {
    let (mut todo, mut seen, mut out): (VecDeque<String>, HashSet<String>, Vec<bom::Sheet>) = (
        VecDeque::from([root.to_string()]),
        HashSet::from([plotread::sheet_key(root)]),
        vec![],
    );
    while let Some(p) = todo.pop_front() {
        if out.len() >= MAX_SHEETS { break }
        let Ok(bs) = crate::plat::read_file(&p) else { continue };
        for (_, f) in plotread::kids(&p, &bs).sheets {
            if seen.insert(plotread::sheet_key(&f)) { todo.push_back(f) }
        }
        out.push(bom::Sheet { path: p, text: bs });
    }
    out
}
// Live from the GUI KiCad ----------------------------------------------------------------------------------------------

fn txt(f: &Value) -> String { let t = f["text"]["text"].as_str().unwrap_or(""); if t == "~" { String::new() } else { t.to_string() } }
/// One `SchematicSymbolInstance` (GetItems' JSON, the .proto's field names) as a BOM part; None for a power symbol or flag.
pub fn part_of_item(it: &Value) -> Option<bom::Part> {
    let reference = txt(&it["reference_field"]);
    if reference.is_empty() || reference.starts_with('#') { return None }
    let mut fields: Vec<bom::Fld> = vec![bom::Fld { k: "Reference".into(), v: reference.clone() }, bom::Fld { k: "Value".into(), v: txt(&it["value_field"]) }, bom::Fld { k: "Footprint".into(), v: txt(&it["footprint_field"]) }];
    fields.extend(it["user_fields"].as_array().into_iter().flatten().map(|f| bom::Fld { k: f["name"].as_str().unwrap_or("").to_string(), v: txt(f) }));
    let get = |names: &[&str]| names.iter().find_map(|n| fields.iter().find(|f| f.k.eq_ignore_ascii_case(n)).map(|f| f.v.clone()).filter(|v| !v.is_empty())).unwrap_or_default();
    let a = &it["attributes"];
    Some(bom::Part { reference, value: txt(&it["value_field"]), footprint: txt(&it["footprint_field"]),
        mpn: get(&bom::MPN), mfr: get(&["manufacturer", "mfr"]),
        fields: fields.iter().filter(|f| matches!(f.k.to_ascii_lowercase().as_str(), "lcsc" | "mouser" | "digikey") && !f.v.is_empty()).cloned().collect(),
        dnp: a["do_not_populate"].as_bool().unwrap_or(false), inbom: !a["exclude_from_bill_of_materials"].as_bool().unwrap_or(false),
        lib: String::new(), sheet: String::new(), unit: it["unit"]["unit"].as_u64().unwrap_or(1) as u128 })
}
fn doc_matches_sch(doc: &Value, pro: &str, sch: &str) -> bool {
    let sch_path = std::path::Path::new(sch);
    let sch_stem = sch_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let sch_file = sch_path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    let sch_dir = sch_path.parent().and_then(|p| p.to_str()).unwrap_or("").replace('\\', "/");
    let sch_dir = sch_dir.trim_end_matches('/');
    let mut has_file = false;
    if let Some(f) = doc["schematic_filename"].as_str().or(doc["board_filename"].as_str()).filter(|s| !s.is_empty()) {
        has_file = true;
        let base = f.rsplit(['/', '\\']).next().unwrap_or(f);
        if base != sch_file { return false }
    }
    let proj_name = doc["project"]["name"].as_str().unwrap_or("").trim();
    let proj_path = doc["project"]["path"].as_str().unwrap_or("").trim().replace('\\', "/");
    let proj_path = proj_path.trim_end_matches('/');
    if !proj_name.is_empty() && !sch_stem.is_empty() && proj_name != sch_stem { return false }
    if !proj_path.is_empty() && !sch_dir.is_empty() && proj_path != sch_dir { return false }
    // When KiCad reports no filename or project name (including path-only metadata),
    // only accept it for the project's default schematic.
    if !has_file && proj_name.is_empty() {
        let default_sch = std::path::Path::new(pro).with_extension("kicad_sch");
        return default_sch.to_string_lossy() == sch;
    }
    true
}
enum LiveRead { Busy, Parts(Vec<bom::Part>), None }
async fn live_read(pro: &str, sch: &str) -> LiveRead {
    let Some(gui) = super::embed::gui_route(pro) else { return LiveRead::None };
    let docs = super::embed::gui_call(&gui, "kiapi.common.commands.GetOpenDocuments", json!({"type": "DOCTYPE_SCHEMATIC"})).await;
    let doc = match super::embed::open_docs(&docs) {
        super::embed::OpenDocs::Busy(_) => return LiveRead::Busy,
        super::embed::OpenDocs::Docs(d) => match d.into_iter().find(|doc| doc_matches_sch(doc, pro, sch)) { Some(doc) => doc, None => return LiveRead::None },
        _ => return LiveRead::None,
    };
    let r = super::embed::gui_call(&gui, "kiapi.common.commands.GetItems", json!({"header": {"document": doc}, "types": ["KOT_SCH_SYMBOL"]})).await;
    if r["ok"] != true { return LiveRead::None }
    let Some(items) = r["message"]["items"].as_array() else { return LiveRead::None };
    // a multi-unit part is one part (its first unit), as in the files
    let mut seen = HashSet::new();
    let ps: Vec<bom::Part> = items.iter().filter_map(part_of_item).filter(|p| p.inbom && seen.insert(p.reference.clone())).collect();
    if ps.is_empty() { LiveRead::None } else { LiveRead::Parts(ps) }
}

/// A project's name for its symbols' instances: the `.kicad_pro`'s stem.
pub fn project_name(pro: &str) -> String { std::path::Path::new(pro).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() }
fn stamps(paths: &[String]) -> Vec<watch::Stamp> { paths.iter().map(|p| watch::stamp(p)).collect() }

struct Watched {
    sch: String, seen: Instant, paths: Vec<String>, stamps: Vec<watch::Stamp>, last: Arc<Value>, ps: Vec<bom::Part>, source: String,
    turn: Arc<tokio::sync::Mutex<()>>,
}
static W: OnceLock<Mutex<HashMap<String, Watched>>> = OnceLock::new();
fn w() -> &'static Mutex<HashMap<String, Watched>> { W.get_or_init(Default::default) }
static HUB: Mutex<Option<Weak<Hub>>> = Mutex::new(None);

/// An old stock response must not replace a newer edit after a disk read. Only calls for
/// the same project wait for each other. Never hold the watch registry across an await.
async fn turn(pro: &str) -> Option<tokio::sync::OwnedMutexGuard<()>> {
    let turn = w().lock().unwrap().get(pro)?.turn.clone();
    Some(turn.lock_owned().await)
}

/// The review must see the same snapshot as the panel, including rows past the wire limit,
/// and only for the currently selected root schematic.
pub fn review_data(pro: &str, sch: &str) -> Option<Arc<Value>> {
    w().lock().unwrap().get(pro).filter(|x| x.sch == sch && x.last.is_object()).map(|x| x.last.clone())
}

fn limit_panel(d: &mut Value) {
    if let Some(ls) = d["lines"].as_array_mut() { ls.truncate(MAX_LINES) }
}

/// The parts of a project now, from its files.
pub fn parts_now(pro: &str, sch: &str) -> (Vec<bom::Part>, Vec<String>) {
    let shs = read_sheets(sch);
    let paths = shs.iter().map(|s| s.path.clone()).collect();
    (bom::parts(&project_name(pro), &shs), paths)
}
/// Read and publish a project's BOM now: from the GUI KiCad when it has the schematic open (its unsaved edits too), else from the files.
/// Published only when it changed (the time it was read aside).
pub async fn refresh(hub: &Arc<Hub>, pro: &str) {
    let Some(_turn) = turn(pro).await else { return };
    refresh_current(hub, pro).await;
}
async fn refresh_current(hub: &Arc<Hub>, pro: &str) {
    let Some((sch, known, old, prev_source)) = w().lock().unwrap().get(pro).map(|x| (x.sch.clone(), x.paths.clone(), x.stamps.clone(), x.source.clone())) else { return };
    // a busy KiCad (a task running) may hold the schematic with unsaved edits: what is shown stays, never swapped for the files
    let live = match live_read(pro, &sch).await { LiveRead::Busy => return, LiveRead::Parts(l) => Some(l), LiveRead::None => None };
    // check stamps and read files off the async runtime; skip re-parsing unchanged files when already showing "file"
    let need_file_fallback = live.is_none() && prev_source != "file";
    let files = {
        let (p2, s2) = (pro.to_string(), sch.clone());
        tokio::task::spawn_blocking(move || {
            let changed = known.first() != Some(&s2) || stamps(&known) != old;
            if changed || need_file_fallback {
                let (ps, paths) = parts_now(&p2, &s2);
                let new_stamps = stamps(&paths);
                Some((ps, paths, new_stamps))
            } else { None }
        }).await.ok().flatten()
    };
    let next = match (live, files) {
        (Some(l), f) => Some((l, "kicad", f.map(|(_, paths, st)| (paths, st)))),
        (None, Some((f, paths, st))) => Some((f, "file", Some((paths, st)))),
        (None, None) => None,
    };
    if let Some((ps, source, meta)) = next {
        if let Some(x) = w().lock().unwrap().get_mut(pro) {
            if let Some((paths, st)) = meta { x.paths = paths; x.stamps = st; }
            x.ps = ps; x.source = source.into();
        }
    }
    publish_current(hub, pro).await;
}
/// Publish a project's BOM from the parts last read (again when a stock answer came in), when it changed (the time it was read aside).
pub async fn publish(hub: &Arc<Hub>, pro: &str) {
    let Some(_turn) = turn(pro).await else { return };
    publish_current(hub, pro).await;
}
async fn publish_current(hub: &Arc<Hub>, pro: &str) {
    let Some((sch, ps, source)) = w().lock().unwrap().get(pro).map(|x| (x.sch.clone(), x.ps.clone(), x.source.clone())) else { return };
    let (p2, boards) = (pro.to_string(), { let p = pro.to_string(); tokio::task::spawn_blocking(move || boards_of(&p)).await.unwrap_or(1) });
    let mut d = data(&ps, &source, 0, boards, &|k| parts::quote(k));
    d["sch"] = json!(sch);
    let mut seen = HashSet::new();
    let keys: Vec<String> = d["lines"].as_array().into_iter().flatten().filter_map(|l| l["key"].as_str()).filter(|k| seen.insert(*k)).map(str::to_string).collect();
    parts::want(&keys);
    // each line's lifecycle and library class with when they were checked (the design review reads them here, never the parts search)
    let home = hub.cfg.home.clone(); let ks = keys.clone();
    let hist: HashMap<String, Vec<Value>> = tokio::task::spawn_blocking(move || ks.into_iter().map(|k| { let v = super::parthist::read(&home, &k); (k, v) }).collect()).await.unwrap_or_default();
    if let Some(ls) = d["lines"].as_array_mut() { for l in ls.iter_mut() { annotate(l, &hist) } }
    let same = { let mut m = w().lock().unwrap(); match m.get_mut(&p2) { Some(x) => {
        let same = *x.last == d;
        if !same { x.last = Arc::new(d.clone()) }
        same
    } None => true } };
    // the lifecycle panel follows each BOM read and each stock answer (its history moved), even when the BOM's own data did not
    super::lifepanel::publish(hub, pro, &d, &hist).await;
    if same && hub.info_now()[mgmt::data_key("bom", pro)].is_string() { return }
    limit_panel(&mut d);
    d["at"] = json!(super::ipc::now_s());
    mgmt::publish(hub, "bom", pro, d).await;
}

/// All non-DNP lookup keys currently known for `pro` (used by `mgmt.bom.recheck`).
pub fn project_keys(pro: &str) -> Vec<String> {
    let ps = w().lock().unwrap().get(pro).map(|x| x.ps.clone()).unwrap_or_else(|| parts_now(pro, &sch_of(pro)).0);
    let mut keys = Vec::new();
    for l in lines(&ps) {
        if l["dnp"] == true { continue }
        if let Some(k) = parts::key_of(l["fab"].as_str().unwrap_or(""), l["mpn"].as_str().unwrap_or("")) {
            if !keys.contains(&k) { keys.push(k); }
        }
    }
    keys
}
/// The project's root schematic.
pub fn sch_of(pro: &str) -> String {
    let sch = super::project::read(std::path::Path::new(pro).parent().and_then(|p| p.to_str()).unwrap_or("")).sch;
    if sch.is_empty() { std::path::Path::new(pro).with_extension("kicad_sch").to_string_lossy().into_owned() } else { sch }
}

pub struct BomPanel;
impl mgmt::Panel for BomPanel {
    fn id(&self) -> &'static str { "bom" }
    fn label(&self) -> &'static str { "BOM" }
    fn watch(&self, hub: &Arc<Hub>, pro: &str) {
        tokio::spawn(watch_project(hub.clone(), pro.to_string(), false));
    }
}

/// A review waits for registration and its first read. A panel can return immediately.
pub async fn watch_project(hub: Arc<Hub>, pro: String, refresh_now: bool) {
    let dir = super::canonical::folder_of(&pro).to_string();
    let _ = crate::files::reach::apart(&dir, move || async move {
        let turn = {
            let mut m = w().lock().unwrap();
            let e = m.entry(pro.clone()).or_insert_with(|| Watched {
                sch: String::new(), seen: Instant::now(), paths: vec![], stamps: vec![],
                last: Arc::new(Value::Null), ps: vec![], source: String::new(), turn: Default::default(),
            });
            e.seen = Instant::now();
            e.turn.clone()
        };
        // Read the selected root inside this project's turn, so a delayed read cannot
        // restore the previous root or its stamps after a project configuration change.
        let _turn = turn.lock().await;
        let sch = sch_of(&pro);
        let published_sch = hub.info_now()[mgmt::data_key("bom", &pro)].as_str()
            .and_then(|t| serde_json::from_str::<Value>(t).ok())
            .and_then(|v| v["sch"].as_str().map(str::to_string));
        let (fresh, root_changed) = {
            let mut m = w().lock().unwrap();
            let Some(e) = m.get_mut(&pro) else { return };
            let root_changed = (!e.sch.is_empty() && e.sch != sch)
                || published_sch.as_deref().is_some_and(|s| s != sch);
            if e.sch != sch {
                e.sch = sch;
                e.paths.clear(); e.ps.clear(); e.source.clear();
                e.last = Arc::new(Value::Null);
            }
            (e.paths.is_empty(), root_changed)
        };
        if root_changed {
            // Invalidate the published panel copy so a busy KiCad cannot leave the previous
            // schematic's BOM visible as a fallback for review or clients.
            hub.set_info(&mgmt::data_key("bom", &pro), "").await;
            hub.set_info(&mgmt::data_key("life", &pro), "").await;
        }
        if refresh_now || fresh || !hub.info_now()[mgmt::data_key("bom", &pro)].is_string() { refresh_current(&hub, &pro).await }
    }).await;
}

/// A missing root leaves no stamps. Once its empty file BOM has been published, probe just the
/// root on ordinary polls. A returning sheet, uncertain metadata or a live editor needs a full read.
fn retry_missing(sch: &str, tick: u64, gui: impl FnOnce() -> bool) -> bool {
    tick % MISSING_FULL_EVERY == 0 || !matches!(std::path::Path::new(sch).try_exists(), Ok(false)) || gui()
}

pub fn start(hub: &Arc<Hub>) {
    *HUB.lock().unwrap() = Some(Arc::downgrade(hub));
    mgmt::register(Arc::new(BomPanel));
    hub.register_rpc(Arc::new(super::bomedit::BomEditRpc));
    tokio::spawn(async move {
        let (mut tick, mut gen): (u64, u64) = (0, 0);
        loop {
            tokio::time::sleep(POLL).await; tick += 1;
            // a stock answer came in: every watched BOM shows it
            if parts::generation() != gen {
                gen = parts::generation();
                let hub = HUB.lock().unwrap().as_ref().and_then(Weak::upgrade);
                if let Some(hub) = hub { let ks: Vec<String> = w().lock().unwrap().keys().cloned().collect(); for k in ks { publish(&hub, &k).await } }
            }
            let Some(hub) = HUB.lock().unwrap().as_ref().and_then(Weak::upgrade) else { return };
            let live = tick % LIVE_EVERY == 0;
            let snap: Vec<_> = {
                let mut m = w().lock().unwrap();
                m.retain(|_, x| x.seen.elapsed() < WATCH_FOR || Arc::strong_count(&x.turn) > 1);
                m.iter().map(|(k, x)| {
                    let missing = (x.paths.is_empty() && x.source == "file" && x.last.is_object()).then(|| x.sch.clone());
                    (k.clone(), x.paths.clone(), x.stamps.clone(), missing)
                }).collect()
            };
            for (pro, paths, old, missing) in snap {
                // each project's folder is asked first, and looked at on a thread that may wait: one that does not answer is passed over at once until it does
                let (hub, dir) = (hub.clone(), super::canonical::folder_of(&pro).to_string());
                let _ = crate::files::reach::apart(&dir, move || async move {
                    if let Some(sch) = missing {
                        if !retry_missing(&sch, tick, || super::embed::gui_route(&pro).is_some()) { return }
                    }
                    if paths.is_empty() || live && super::embed::gui_route(&pro).is_some() || stamps(&paths) != old { refresh(&hub, &pro).await }
                }).await;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_missing_sheet_skips_repeated_scans_but_returns_on_the_next_poll() {
        let dir = crate::plat::tmp::canonical("bom-missing");
        let file = dir.join("root.txt");
        let root = file.to_str().unwrap();
        assert_eq!((1..=12).filter(|&tick| retry_missing(root, tick, || false)).count(), 0);
        assert_eq!((1..=40).filter(|&tick| retry_missing(root, tick, || false)).count(), 2);
        assert!(retry_missing(root, 1, || true), "unsaved GUI edits still count");
        std::fs::write(&file, "returned").unwrap();
        for tick in 1..=MISSING_FULL_EVERY {
            assert!(retry_missing(root, tick, || false), "returned at tick {tick}");
        }
    }

    fn part(r: &str, v: &str, f: &str, mpn: &str, fab: &str, dnp: bool) -> bom::Part {
        bom::Part { reference: r.into(), value: v.into(), footprint: f.into(), mpn: mpn.into(), mfr: String::new(), fields: if fab.is_empty() { vec![] } else { vec![bom::Fld { k: "LCSC".into(), v: fab.into() }] }, dnp, inbom: true, lib: String::new(), sheet: String::new(), unit: 1 }
    }
    #[test] fn lines_carry_their_stock_and_the_badge_counts_what_cannot_be_ordered() {
        let ps = vec![part("R1", "10k", "0603", "RC1", "", false), part("R2", "10k", "0603", "RC1", "", false), part("C1", "1u", "0402", "", "C5", false), part("U1", "X", "QFN", "", "", false), part("R9", "0R", "0402", "RC9", "", true)];
        let q = |k: &str| match k { "mpn:RC1" => Some(parts::Quote { stock: 1000, breaks: vec![(1, 0.01), (100, 0.005)], class: "basic".into(), ..Default::default() }), "fab:C5" => Some(parts::Quote { stock: 3, breaks: vec![(1, 0.2)], ..Default::default() }), _ => None };
        let d = data(&ps, "file", 0, 10, &q);
        let by = |id: &str| d["lines"].as_array().unwrap().iter().find(|l| l["id"] == id).unwrap().clone();
        assert_eq!(by("R1")["stock"]["status"], "in"); assert_eq!(by("R1")["stock"]["need"], 20); assert_eq!(by("R1")["stock"]["price"], 0.01);
        assert_eq!(by("C1")["stock"]["status"], "out", "3 in stock, 10 needed"); assert_eq!(by("C1")["key"], "fab:C5");
        assert!(by("U1")["stock"].is_null(), "nothing to look up"); assert!(by("R9")["stock"].is_null(), "DNP is not ordered");
        assert_eq!((d["out"].as_u64(), d["missing_mpn"].as_u64(), d["badge"]["n"].as_u64(), d["badge"]["tone"].as_str()), (Some(1), Some(2), Some(3), Some("bad")));
        assert_eq!(d["stock_note"], STOCK_NOTE, "every client says where stock comes from");
        assert_eq!((d["boards"].as_u64(), d["lookups"].as_u64(), d["priced"].as_u64(), d["cost"].as_f64()), (Some(10), Some(2), Some(2), Some(0.22)));
        let checking = data(&ps, "file", 0, 1, &|_| None); assert_eq!(checking["checking"].as_u64(), Some(2));
    }
    #[test] fn grouped_parts_keep_their_own_maker_and_fab_number() {
        let mut ps = vec![
            part("R10", "10k", "0603", "RC1", "C10", false),
            part("R4", "10k", "0603", "RC1", "C10", false),
            part("R3", "10k", "0603", "RC1", "C20", false),
            part("R2", "10k", "0603", "RC1", " c10 ", false),
            part("R1", "10k", "0603", "RC1", "", false),
        ];
        ps[1].mfr = "Other maker".into();
        let d = data(&ps, "file", 0, 5, &|k| Some(parts::Quote {
            stock: if k == "fab:C20" { 0 } else { 200 }, ..Default::default()
        }));
        let ls = d["lines"].as_array().unwrap();
        assert_eq!(ls.iter().map(|l| &l["refs"]).collect::<Vec<_>>(), [&json!(["R1"]), &json!(["R2","R10"]), &json!(["R3"]), &json!(["R4"])]);
        assert_eq!(ls[0]["key"], "mpn:RC1");
        assert_eq!(ls[1]["key"], "fab:C10");
        assert_eq!(ls[2]["stock"]["status"], "out");
        assert_eq!(ls[3]["mfr"], "Other maker");
        assert_eq!(d["readiness"]["ready"], false);
        let expected = lines(&ps);
        ps.reverse();
        assert_eq!(lines(&ps), expected);
    }
    #[test] fn one_stock_pool_and_price_break_across_bom_lines() {
        let ps = [
            part("C1", "0.1u", "0402", "CAP1", "C10", false),
            part("C2", "100n", "0402", "CAP1", "C10", false),
            part("C3", "100n", "0402", "CAP1", "", false),
            part("C4", "100n", "0402", "CAP1", "C10", true),
        ];
        let d = data(&ps, "file", 0, 5, &|_| Some(parts::Quote {
            fab: "C10".into(), stock: 12, breaks: vec![(1, 0.02), (15, 0.01)],
            class: "extended".into(), ..Default::default()
        }));
        for l in &d["lines"].as_array().unwrap()[..3] {
            assert_eq!(l["stock"]["need"], 15);
            assert_eq!(l["stock"]["status"], "out");
            assert_eq!(l["stock"]["price"], 0.01);
        }
        assert!(d["lines"][3]["stock"].is_null());
        assert_eq!(d["cost"], 0.03);
        assert_eq!(d["readiness"]["extended_fee_est"], 3);
        assert_eq!(d["readiness"]["ready"], false);
    }
    #[test] fn aliases_share_the_latest_quote_with_a_stable_tie_break() {
        for direct_index in [0, 1] {
            let mut ps = [part("C1", "100n", "0402", "CAP1", "", false), part("C2", "0.1u", "0402", "CAP1", "", false)];
            ps[direct_index].fields.push(bom::Fld { k: "LCSC".into(), v: "C10".into() });
            for timestamp in [10, 20] {
                let d = data(&ps, "file", 0, 1, &|key| Some(parts::Quote { fab: "C10".into(), model: "CAP1".into(),
                    stock: if key == "fab:C10" { 0 } else { 100 }, at: if key == "fab:C10" { 10 } else { timestamp },
                    breaks: vec![(1, if key == "fab:C10" { 0.20 } else { 0.10 })], ..Default::default() }));
                let ls = d["lines"].as_array().unwrap();
                assert_eq!(ls[0]["stock"], ls[1]["stock"]);
                assert_eq!(ls[0]["stock"]["need"], 2);
                assert_eq!(ls[0]["stock"]["at"], timestamp);
                assert_eq!(d["cost"], if timestamp == 10 { 0.40 } else { 0.20 });
                assert_eq!(d["readiness"]["ready"], timestamp == 20);
            }
        }
    }
    #[test] fn a_stale_mpn_hit_cannot_overrule_a_newer_missing_supplier_code() {
        let ps = [part("C1", "100n", "0402", "CAP1", "C10", false), part("C2", "0.1u", "0402", "CAP1", "", false)];
        for answer in [None, Some(parts::Quote { missing:true, at:20, ..Default::default() }),
                       Some(parts::Quote { err:"offline".into(), at:20, ..Default::default() })] {
            let d = data(&ps, "file", 0, 1, &|k| if k == "fab:C10" { answer.clone() } else {
                Some(parts::Quote { fab:"C10".into(), model:"CAP1".into(), stock:100, at:10, ..Default::default() })
            });
            assert_eq!(d["readiness"]["ready"], false);
            assert_eq!(d["lines"][0]["stock"]["status"], if answer.is_none() { "checking" } else { "unknown" });
        }
    }
    #[test] fn a_supplier_number_cannot_silently_replace_the_schematic_part() {
        let ps = [part("U1", "LDO", "SOT-23", "LDO-33", "C12", false)];
        let quote = |model: &str| parts::Quote { fab: "C12".into(), model: model.into(),
            stock: 100, breaks: vec![(1, 0.5)], ..Default::default() };
        let good = data(&ps, "file", 0, 1, &|_| Some(quote("ldo 33")));
        assert_eq!(good["readiness"]["ready"], true);
        let bad = data(&ps, "file", 0, 1, &|_| Some(quote("LDO-18")));
        assert_eq!(bad["readiness"]["ready"], false);
        assert_eq!(bad["lines"][0]["stock"]["conflict"]["got"], "LDO-18");
        assert_eq!(bad["badge"]["tone"], "bad");
        assert_eq!(bad["priced"], 0);
        let (fs, _) = crate::review::checks::bom(bad["lines"].as_array().unwrap(), 1);
        assert_eq!(fs[0].rule, "bom_catalog_mpn");
        assert_eq!(fs[0].anchors[0].reference, "U1");
        let wrong_item = data(&ps, "file", 0, 1, &|_| Some(parts::Quote { fab: "C123".into(), ..quote("LDO-33") }));
        assert_eq!(wrong_item["priced"], 0);
        let (fs, _) = crate::review::checks::bom(wrong_item["lines"].as_array().unwrap(), 1);
        assert_eq!(fs[0].rule, "bom_catalog_fab");
        assert!(fs[0].detail.contains("C123"));
        let mpn_only = [part("U1", "LDO", "SOT-23", "LDO-33", "", false)];
        assert_eq!(data(&mpn_only, "file", 0, 1, &|_| Some(quote("LDO-18")))["priced"], 0);
    }
    #[test] fn review_includes_parts_past_the_panel_limit() {
        let mut ps: Vec<_> = (1..=MAX_LINES).map(|i| part(&format!("R{i}"), "10k", "0603", &format!("M{i}"), "", false)).collect();
        ps.push(part("U1", "IC", "SOIC-8", "", "", false));
        let full = data(&ps, "file", 0, 1, &|_| None);
        let mut panel = full.clone();
        limit_panel(&mut panel);
        assert_eq!(panel["lines"].as_array().unwrap().len(), MAX_LINES);
        assert_eq!(panel["more"], 1);
        assert_eq!(panel["missing_mpn"], 1);
        let (fs, _) = crate::review::checks::bom(full["lines"].as_array().unwrap(), 1);
        assert_eq!(fs[0].rule, "bom_no_mpn");
        assert_eq!(fs[0].anchors[0].reference, "U1");
    }
    #[test] fn cyclic_sheets_terminate_and_visit_each_sheet_once() {
        let d = crate::plat::tmp::dir("bomcycle"); let a = d.join("a.kicad_sch"); let b = d.join("b.kicad_sch");
        std::fs::write(&a, "(kicad_sch (version 20250114) (sheet (at 0 0) (size 10 10) (uuid \"s1\") (property \"Sheetname\" \"B\" (at 0 0 0)) (property \"Sheetfile\" \"b.kicad_sch\" (at 0 0 0))))").unwrap();
        std::fs::write(&b, "(kicad_sch (version 20250114) (sheet (at 0 0) (size 10 10) (uuid \"s2\") (property \"Sheetname\" \"A\" (at 0 0 0)) (property \"Sheetfile\" \"a.kicad_sch\" (at 0 0 0))))").unwrap();
        let shs = read_sheets(a.to_str().unwrap());
        assert_eq!(shs.len(), 2);
        assert_eq!(std::path::Path::new(&shs[0].path), a.as_path());
        assert_eq!(std::path::Path::new(&shs[1].path), b.as_path());
    }
    #[test] fn a_part_number_alone_does_not_distinguish_the_makers_of_a_555() {
        let v: Value = serde_json::from_str(include_str!("parts_fixtures/batch.json")).unwrap();
        let q = parts::pick(&v["results"][2], "NE555DR", 10).unwrap();
        assert_eq!((&*q.fab, &*q.mfr), ("C7593", "Texas Instruments"));
        let mut p = part("U1", "555", "SOIC8", "NE555DR", "C7593", false);
        for (maker, ready) in [("TI",true), ("Texas Instruments",true), ("TECH PUBLIC",false)] {
            p.mfr = maker.into();
            let d = data(std::slice::from_ref(&p), "file", 0, 1, &|_| Some(q.clone()));
            assert_eq!(d["readiness"]["ready"], ready);
            if !ready {
                assert_eq!(d["priced"], 0);
                let (fs, _) = crate::review::checks::bom(d["lines"].as_array().unwrap(), 1);
                assert_eq!((&*fs[0].rule, &*fs[0].severity), ("bom_catalog_mfr", "warning"));
            }
        }
    }
    #[test] fn unrelated_lifecycle_history_is_not_given_to_a_disputed_part() {
        let mut l = json!({"key":"fab:C1","stock":{"conflict":{"got":"Other"},"at":11}});
        let hist = HashMap::from([("fab:C1".into(), vec![json!({"life_at":10,"lifecycle":"Active"})])]);
        annotate(&mut l, &hist);
        assert!(l["lifecycle"].is_null());
        assert_eq!(l["stock"]["checked"], 11);
        let ps = [part("U1","A","Q","M1","C1",false), part("U2","B","Q","M2","C1",false)];
        let d = data(&ps, "file", 0, 1, &|_| None);
        assert!(d["lines"].as_array().unwrap().iter().all(|l| lifecycle_key(l).is_none()));
        let pending = data(&ps[..1], "file", 0, 1, &|_| None);
        assert!(lifecycle_key(&pending["lines"][0]).is_none());
        let mut checked = data(&ps[..1], "file", 0, 1, &|_| Some(parts::Quote { model:"M1".into(), fab:"C1".into(), ..Default::default() }));
        let mut hist = HashMap::from([("fab:C1".into(), vec![json!({"life_at":10,"life_mpn":"M2","lifecycle":"Obsolete"})])]);
        annotate(&mut checked["lines"][0], &hist);
        assert!(checked["lines"][0]["lifecycle"].is_null());
        hist.get_mut("fab:C1").unwrap().push(json!({"life_at":11,"life_mpn":"M1","lifecycle":"Active"}));
        annotate(&mut checked["lines"][0], &hist);
        assert_eq!(checked["lines"][0]["lifecycle"]["status"], "active");
    }
    #[tokio::test] async fn a_cold_review_and_lifecycle_see_parts_past_the_panel_limit() {
        let d = crate::plat::tmp::dir("bom-rows");
        let (home, root) = (d.join("hub"), d.join("board"));
        for dir in [&home, &root] { std::fs::create_dir_all(dir).unwrap() }
        let path = root.join("a.kicad_pro");
        let pro = path.to_str().unwrap();
        std::fs::write(pro, "{}").unwrap();
        let mut sch = String::from("(kicad_sch\n");
        for i in 0..=MAX_LINES {
            let (r, m) = if i == MAX_LINES { ("U1".into(), "TEST-EOL") } else { (format!("R{}", i + 1), "TEST-OTHER") };
            sch.push_str(&format!(r#"(symbol (lib_id "Test:Part") (at 0 0 0) (unit 1) (in_bom yes)
                (property "Reference" "{r}") (property "Value" "V{i}") (property "MPN" "{m}"))
"#));
        }
        std::fs::write(root.join("a.kicad_sch"), sch + ")").unwrap();
        let key = parts::key_of("", "TEST-EOL").unwrap();
        super::super::parthist::append(&home, &key, &json!({"key":key, "at":17, "life_at":17, "lifecycle":"Obsolete"}));
        let cfg = crate::hub::Cfg { home, version:"0".into(), commit:"c".into(), listen:"127.0.0.1:0".into(), os:"linux".into(), arch:"x64".into() };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let (lines, _) = crate::review::bom_lines(&hub, pro, None).await;
        assert_eq!(lines.len(), MAX_LINES + 1);
        assert_eq!(lines[MAX_LINES]["lifecycle"]["status"], "eol");
        let info = hub.info_now();
        for (id, field) in [("bom", "lines"), ("life", "parts")] {
            let raw = info[mgmt::data_key(id, pro)].as_str().unwrap();
            assert!(raw.len() <= Hub::INFO_VALUE_BYTES);
            let panel: Value = serde_json::from_str(raw).unwrap();
            let n = panel[field].as_array().unwrap().len();
            assert!(n > 0 && n < MAX_LINES);
            assert_eq!(panel["more"], lines.len() - n);
            if id == "life" {
                assert_eq!(panel["counts"]["eol"], 1);
                assert_eq!(panel[field][0]["id"], "U1");
            }
        }
        // An in-flight publication finishes first. The queued review has to read
        // the newly selected root, even though the first file has unchanged stamps.
        let guard = turn(pro).await.unwrap();
        let h = hub.clone();
        let p = pro.to_string();
        let old = tokio::spawn(async move { publish(&h, &p).await });
        tokio::task::yield_now().await;
        assert!(!old.is_finished());
        std::fs::write(root.join("b.kicad_sch"), r#"(kicad_sch (symbol (lib_id "Test:B") (unit 1) (in_bom yes) (property "Reference" "U2")))"#).unwrap();
        std::fs::write(root.join(".backplane.json"), r#"{"schematic":"b.kicad_sch"}"#).unwrap();
        drop(guard);
        let (_, (next, _)) = tokio::join!(old, crate::review::bom_lines(&hub, pro, None));
        assert_eq!(next.len(), 1);
        assert_eq!(next[0]["id"], "U2");
        let b_sch = sch_of(pro);
        assert_eq!(review_data(pro, &b_sch).unwrap()["lines"][0]["id"], "U2");
        assert!(review_data(pro, "other.kicad_sch").is_none());
        // After watch expiry removes the in-memory entry, a root change must still invalidate
        // the stale published hub-info snapshot rather than serving the previous schematic.
        w().lock().unwrap().remove(pro);
        std::fs::write(root.join("c.kicad_sch"), r#"(kicad_sch (symbol (lib_id "Test:C") (unit 1) (in_bom yes) (property "Reference" "U3")))"#).unwrap();
        std::fs::write(root.join(".backplane.json"), r#"{"schematic":"c.kicad_sch"}"#).unwrap();
        let (after_expiry, _) = crate::review::bom_lines(&hub, pro, None).await;
        assert_eq!(after_expiry.len(), 1);
        assert_eq!(after_expiry[0]["id"], "U3");
        w().lock().unwrap().remove(pro);
    }
    #[test] fn boards_of_skips_excluded_prototypes_and_finds_nested_board() {
        let d = crate::plat::tmp::dir("bom-boards");
        std::fs::create_dir_all(d.join("boards/main")).unwrap();
        let pro = d.join("proj.kicad_pro");
        std::fs::write(&pro, "{}").unwrap();
        std::fs::write(d.join("a-proto.fab.json"), r#"{"kind":"pcb","order":false,"qty":1}"#).unwrap();
        std::fs::write(d.join("boards/main/main.fab.json"), r#"{"kind":"pcb","qty":10}"#).unwrap();
        assert_eq!(boards_of(pro.to_str().unwrap()), 10);
    }
    #[test] fn live_doc_matching_rejects_previous_schematic_root() {
        let doc_a = json!({"type": "DOCTYPE_SCHEMATIC", "project": {"name": "a", "path": "/proj"}});
        assert!(doc_matches_sch(&doc_a, "/proj/a.kicad_pro", "/proj/a.kicad_sch"));
        assert!(!doc_matches_sch(&doc_a, "/proj/a.kicad_pro", "/proj/b.kicad_sch"));
        assert!(!doc_matches_sch(&doc_a, "/proj/a.kicad_pro", "/other/a.kicad_sch"));
        let bare = json!({"type": "DOCTYPE_SCHEMATIC"});
        assert!(doc_matches_sch(&bare, "/proj/a.kicad_pro", "/proj/a.kicad_sch"));
        assert!(!doc_matches_sch(&bare, "/proj/a.kicad_pro", "/proj/b.kicad_sch"));
        let path_only = json!({"type": "DOCTYPE_SCHEMATIC", "project": {"path": "/proj"}});
        assert!(doc_matches_sch(&path_only, "/proj/a.kicad_pro", "/proj/a.kicad_sch"));
        assert!(!doc_matches_sch(&path_only, "/proj/a.kicad_pro", "/proj/b.kicad_sch"));
    }
}
