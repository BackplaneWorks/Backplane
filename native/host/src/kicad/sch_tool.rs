//! `kicad_edit`'s schematic capture ops (docs/kicad-edit.md, "Schematic capture"). Six run without opening the document in KiCad and
//! are answered on their own: `pins` (a library symbol's pins and body, placed), `localsym` (a project copy of a symbol with pin types
//! changed), `plan_check` (a whole-schematic plan checked offline), `audit` (the saved sheets' geometry and KiCad's ERC), `nets`
//! (KiCad's netlist against what is expected) and `render` (the sheet and each block as PNGs). `plan_apply` is expanded here into
//! ordinary ops (clear, add, set, ipc) that run in the call's one commit, refused while the plan has findings.
use super::sch_audit as au;
use super::sch_plan::{self as sp, Plan};
use super::sch_sym::{self as ss, Libs, U};
use crate::hub::Hub;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const OFFLINE: [&str; 6] = ["pins", "localsym", "plan_check", "audit", "nets", "render"];
/// The op's verb when it is one of the offline ops.
pub fn offline_verb(op: &Value) -> Option<&'static str> { let o = op.as_object()?; OFFLINE.iter().find(|v| o.contains_key(**v)).copied() }
pub fn has_plan_apply(ops: &Value) -> bool { ops.as_array().is_some_and(|a| a.iter().any(|o| o.get("plan_apply").is_some())) }

/// The project folder of a schematic path, and the installed symbol folders of the KiCad runtime at `root`.
pub fn libs_for(path: &str, runtime_root: &str) -> Libs {
    let project = Path::new(path).parent();
    let installed: Vec<PathBuf> = ["share/kicad/symbols", "share/kicad/backplane-library", "SharedSupport/symbols", "Contents/SharedSupport/symbols"].iter().map(|d| Path::new(runtime_root).join(d)).chain(["/usr/share/kicad/symbols", "/usr/local/share/kicad/symbols"].iter().map(PathBuf::from)).collect();
    Libs::new(project, &installed)
}

/// A plan given inline, or the absolute path of its JSON file.
pub fn load_plan(v: &Value) -> Result<Value, String> {
    match v {
        Value::Object(_) => Ok(v.clone()),
        Value::String(p) => { let t = std::fs::read_to_string(p).map_err(|e| format!("plan {p}: {e}"))?; serde_json::from_str(&t).map_err(|e| format!("plan {p}: {e}")) }
        _ => Err("plan: the plan object, or the absolute path of its .json file".into()),
    }
}
/// The expected netlist: text lines `NAME: REF.PIN ...`, the path of a file of them, or {name: [pins]}.
pub fn load_expect(v: &Value) -> Result<Option<Vec<(String, Vec<String>)>>, String> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if !s.contains('\n') && Path::new(s.trim()).is_file() => {
            let t = std::fs::read_to_string(s.trim()).map_err(|e| format!("expect {s}: {e}"))?; au::read_expect(&json!(t)).map(Some) }
        _ => au::read_expect(v).map(Some),
    }
}

/// The plan's findings, in the plan's own units (block-local where the blocks carry their content).
fn plan_report(plan: &Plan, f: &[au::Finding], max: usize) -> Value {
    let f: Vec<au::Finding> = f.iter().map(|x| au::Finding { message: sp::to_units(&x.message, plan), ..x.clone() }).collect();
    au::report(&f, max, &|p| plan.place_of(((p.0 * 100.0).round() / 100.0, (p.1 * 100.0).round() / 100.0)))
}

/// The `plan_check` op: everything wrong with a plan, found without KiCad.
pub fn plan_check(libs: &Libs, v: &Value) -> Result<Value, String> {
    let data = load_plan(if v["plan"].is_null() { v } else { &v["plan"] })?;
    let expect = load_expect(&v["expect"])?; let partial = v["partial"].as_bool() == Some(true);
    let mut plan = Plan::new(&data, libs, false);
    let (f, nets) = sp::findings(&mut plan, expect.as_deref(), partial);
    let hard = f.iter().filter(|x| !x.advice).count();
    let parts = plan.m.symbols.iter().filter(|s| !s.power).count();
    let mut out = plan_report(&plan, &f, v["max"].as_u64().unwrap_or(0) as usize);
    out["clean"] = json!(hard == 0);
    out["stats"] = json!({"parts": parts, "power_symbols": plan.powers.len(), "wire_segments": plan.m.wires.len(), "labels": plan.m.labels.len(), "no_connects": plan.m.noconn.len(), "blocks": plan.blocks.len(), "junctions": plan.m.junctions.len(),
        "paper": plan.paper, "sheet_units": [(plan.m.page.0 / U).round(), (plan.m.page.1 / U).round()]});
    if !plan.rows.is_null() { out["rows"] = plan.rows.clone() }
    if v["layout"].as_bool() == Some(true) { let u = |v: f64| (v / U).round() as i64; out["blocks"] = json!(plan.local.iter().map(|(b, _, _, t)| json!({"title": t, "box": [u(b.x0), u(b.y0), u(b.x1), u(b.y1)], "size": [u(b.x1 - b.x0), u(b.y1 - b.y0)]})).collect::<Vec<_>>()) }
    if v["nets"].as_bool() == Some(true) { out["nets"] = json!(nets.iter().filter(|(n, ps)| ps.len() > 1 || !au::auto_name(n)).map(|(n, ps)| format!("{n}: {}", ps.join(" "))).collect::<Vec<_>>()) }
    out["summary"] = json!(if hard > 0 { format!("{hard} finding(s){}: fix the plan and check again", if f.len() > hard { format!(" and {} advice", f.len() - hard) } else { String::new() }) }
        else if partial { format!("PLAN CLEAN SO FAR ({parts} parts drawn; partial compares only those). Add the next block, then check without partial.") }
        else { format!("PLAN CLEAN: 0 findings{}{}. Next: {{plan_apply: {{plan, expect}}}}", if f.is_empty() { String::new() } else { format!(" ({} advice: fix what a small move cures)", f.len()) }, if expect.is_some() { "; the netlist matches" } else { " (no expect given: the netlist was not compared)" }) });
    Ok(out)
}

/// `plan_apply` turned into the ops that draw the plan: the old drawing cleared first (`clear`, default true, when the sheet has
/// anything on it), page and title block set when the file is not being created (`create` then carries them). Refused, with the
/// findings, while the plan has any (`force: true` draws it anyway). Answers the ops and the settings a `create: true` takes.
pub fn plan_apply(libs: &Libs, v: &Value, existing: Option<&[u8]>) -> Result<(Vec<Value>, Value), Value> {
    let data = load_plan(if v["plan"].is_null() { v } else { &v["plan"] }).map_err(|e| json!({"error": e}))?;
    let expect = load_expect(&v["expect"]).map_err(|e| json!({"error": e}))?;
    let mut plan = Plan::new(&data, libs, false);
    let (f, _) = sp::findings(&mut plan, expect.as_deref(), false);
    let hard: Vec<au::Finding> = f.into_iter().filter(|x| !x.advice).collect();
    if !plan.errors.is_empty() || (!hard.is_empty() && v["force"].as_bool() != Some(true)) {
        let mut r = plan_report(&plan, &hard, 30);
        r["error"] = json!(format!("NOT APPLIED: the plan has {} finding(s); fix the plan until {{plan_check}} is clean (or pass force: true to draw it as it is). Nothing was changed.", hard.len()));
        return Err(r)
    }
    let mut settings = json!({"paper": plan.paper});
    for k in ["title", "rev", "company", "date", "comments"] { if !data[k].is_null() { settings[k] = data[k].clone() } }
    if settings["date"].is_null() { settings["date"] = json!(today()) }
    let mut ops = vec![];
    if let Some(text) = existing {
        if v["clear"].as_bool() != Some(false) { ops.extend(sp::clear_ops(text)) }
        ops.push(json!({"page_settings": {"size": plan.paper, "orientation": "landscape"}}));
        let mut tb = json!({}); for k in ["title", "rev", "company", "date", "comments"] { if !settings[k].is_null() { tb[k] = settings[k].clone() } }
        ops.push(json!({"title_block": tb}));
    }
    ops.extend(sp::ops(&plan));
    Ok((ops, settings))
}
fn today() -> String {
    let d = (crate::hub::now_ms() / 86_400_000) as i64;
    // days since 1970-01-01 to a civil date (Howard Hinnant's algorithm)
    let z = d + 719_468; let era = z.div_euclid(146_097); let doe = z - era * 146_097; let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); let mp = (5 * doy + 2) / 153; let day = doy - (153 * mp + 2) / 5 + 1; let month = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{month:02}-{day:02}", yoe + era * 400 + i64::from(month <= 2))
}

/// The call's arguments with each `plan_apply` replaced by its ops; a `create: true` takes the plan's paper and title block.
pub fn expand(a: &Value, libs: &Libs, existing: Option<&[u8]>) -> Result<Value, Value> {
    let mut out = a.clone(); let mut new_ops = vec![];
    for op in a["ops"].as_array().into_iter().flatten() {
        let Some(v) = op.get("plan_apply") else { new_ops.push(op.clone()); continue };
        let (ops, settings) = plan_apply(libs, v, existing)?;
        if a["create"] == json!(true) { out["create"] = settings }
        new_ops.extend(ops);
    }
    out["ops"] = json!(new_ops);
    if out["message"].is_null() { out["message"] = json!("Draw the schematic plan") }
    Ok(out)
}

/// The answer to a call of offline ops only: one result per op.
pub async fn offline(hub: &Arc<Hub>, path: &str, ops: &[Value]) -> (bool, Value) {
    let rt = super::ipc::runtime(hub).await;
    let (root, _) = super::vrender::resolve_root_schematic(Path::new(path)); let root = root.to_string_lossy().into_owned();
    let mut results = vec![]; let mut ok = true; let mut pictures: Vec<String> = vec![];
    for op in ops {
        let verb = offline_verb(op).unwrap_or("");
        let v = op[verb].clone();
        let r: Result<Value, String> = match verb {
            "pins" | "plan_check" | "localsym" => { let (p, rr, verb, v) = (path.to_string(), rt.root.clone(), verb, v.clone());
                tokio::task::spawn_blocking(move || { let libs = libs_for(&p, &rr);
                    match verb { "pins" => ss::pins_op(&libs, &v), "plan_check" => plan_check(&libs, &v),
                        _ => ss::localsym_op(&libs, Path::new(&p).parent().unwrap_or(Path::new("/")), &v) } }).await.unwrap_or_else(|e| Err(e.to_string())) }
            "audit" => {
                if !Path::new(&root).is_file() { Err(format!("{root} is not there: audit reads the saved schematic")) } else {
                    let erc = if v["erc"].as_bool() == Some(false) { None } else { Some(super::checkrun::report_of(hub, path).await.ok_or_else(|| if rt.cli.is_empty() { "KiCad is not installed on this machine (no kicad-cli)".to_string() } else { "kicad-cli sch erc gave no report".to_string() })) };
                    let (r, max) = (root.clone(), v["max"].as_u64().unwrap_or(0) as usize);
                    tokio::task::spawn_blocking(move || au::audit_answer(&r, erc, max)).await.map_err(|e| e.to_string()) } }
            "nets" => match load_expect(&v["expect"]) { Err(e) => Err(e), Ok(expect) => match super::checkrun::export_netlist(hub, path).await {
                Err(e) => Err(e), Ok(tmp) => { let b = std::fs::read(&tmp).unwrap_or_default(); let _ = std::fs::remove_file(&tmp);
                    let (comps, nets) = au::read_netlist(&b); Ok(au::nets_answer(&comps, &nets, expect.as_deref())) } } },
            "render" => render(hub, &root, &v).await.map(|(r, p)| { pictures.extend(p); r }),
            _ => Err("not an offline op".into()),
        };
        match r { Ok(x) => results.push(x), Err(e) => { ok = false; results.push(json!({"error": e})) } }
    }
    let mut out = json!({"results": results, "saved": false, "served_by": Value::Null, "note": "read only: nothing was opened in KiCad or changed (localsym writes the project's symbol library)"});
    if ops.iter().any(|o| offline_verb(o) == Some("localsym")) { out["note"] = json!("localsym wrote the project's symbol library and sym-lib-table; nothing was opened in KiCad") }
    // pictures asked for inline come back as images, as viewer_render's
    if !pictures.is_empty() && ops.iter().all(|o| o["render"]["inline"].as_bool() != Some(false)) {
        let mut meta = out.clone(); meta["paths"] = json!(pictures);
        return super::vrender::build_mcp_content(meta, true)
    }
    (ok, out)
}

/// The `render` op: the whole sheet, and each block rectangle (and each `boxes` [x, y, w, h] mm) zoomed, as PNGs from kicad-cli.
async fn render(hub: &Arc<Hub>, root: &str, v: &Value) -> Result<(Value, Vec<String>), String> {
    if !Path::new(root).is_file() { return Err(format!("{root} is not there: render reads the saved schematic")) }
    let mut asks: Vec<(String, Value)> = vec![("sheet".into(), json!({"kind": "schematic", "inline": false}))];
    if let Some(d) = v["dpi"].as_f64() { asks[0].1["dpi"] = json!(d) }
    if v["blocks"].as_bool() != Some(false) {
        let r = root.to_string();
        let boxes = tokio::task::spawn_blocking(move || std::fs::read(&r).map(|b| au::block_boxes(&au::sheet(&r, &b))).unwrap_or_default()).await.unwrap_or_default();
        for (n, x, y, w, h) in boxes { asks.push((n, json!({"kind": "schematic", "inline": false, "margin_mm": 0, "focus": {"x_mm": x, "y_mm": y, "w_mm": w, "h_mm": h}}))) }
    }
    for (i, b) in v["boxes"].as_array().into_iter().flatten().enumerate() {
        let n = |k: usize| b[k].as_f64().unwrap_or(0.0);
        asks.push((format!("box-{}", i + 1), json!({"kind": "schematic", "inline": false, "margin_mm": 0, "focus": {"x_mm": n(0), "y_mm": n(1), "w_mm": n(2).max(1.0), "h_mm": n(3).max(1.0)}})));
    }
    let (mut rows, mut all) = (vec![], vec![]);
    for (name, a) in asks {
        match super::vrender::render_inner(hub, root, &a).await {
            Ok((meta, _)) => { let paths: Vec<String> = meta["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_string)).collect(); all.extend(paths.clone()); rows.push(json!({"name": name, "paths": paths})) }
            Err(e) => rows.push(json!({"name": name, "error": e})),
        }
    }
    Ok((json!({"render": rows, "next": "look at every picture: placement, spacing, text over text or wires, power symbols, net colours; fix the plan, not the sheet"}), all))
}
