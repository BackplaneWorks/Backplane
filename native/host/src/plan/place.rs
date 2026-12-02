//! Component groups (placement zones) of the floorplan: which parts belong together and where on the board they go, with the person's
//! lock and judgement. They are the hub's, kept beside the board as `<board>.kicad_floorplan` (`{revision, placements: [{id, name, color,
//! parts, bounds: [x0, y0, x1, y1], locked, status, note, author, edited}]}`), because the plan file (`<board>.kicad_plan`) is KiCad's
//! and knows corridors and planes only. Ops are the plan's own (`plan.update`, `plan_update`): `add` kind `placement`, `set`, `delete`,
//! `status`, and `merge {ids}` / `split {id, parts}`. A locked group is the person's: an agent's op on it is refused. Pure but for
//! `read`/`write`. Laws `plan_place_*`.
use serde_json::{json, Value};
use std::{collections::HashMap, path::{Path, PathBuf}};

pub const EXT: &str = "kicad_floorplan";
pub fn file(pcb: &str) -> PathBuf { Path::new(pcb).with_extension(EXT) }
fn is_link(f: &Path) -> bool { std::fs::symlink_metadata(f).is_ok_and(|m| m.file_type().is_symlink()) }
/// The saved groups document (`{revision, placements}`), None without one.
pub fn read(pcb: &str) -> Option<Value> {
    let f = file(pcb);
    if is_link(&f) { return None }
    let v: Value = serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok()?;
    v["placements"].is_array().then_some(v)
}
pub fn write(pcb: &str, doc: &Value) -> Result<(), String> {
    let f = file(pcb);
    if is_link(&f) { return Err("refusing to write the floorplan through a symlink".into()) }
    let tmp = f.with_extension(format!("{EXT}.{}.tmp", std::process::id()));
    let txt = serde_json::to_string_pretty(doc).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, txt).and_then(|_| crate::plat::fs::rename(&tmp, &f)).map_err(|e| { let _ = std::fs::remove_file(&tmp); e.to_string() })
}

fn st<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn r3(v: f64) -> f64 { (v * 1000.0).round() / 1000.0 }
fn bounds_of(v: &Value) -> Result<[f64; 4], String> {
    let a = v.as_array().filter(|a| a.len() == 4).ok_or("bounds must be [x0, y0, x1, y1]")?;
    let f: Vec<f64> = a.iter().map(|x| x.as_f64().unwrap_or(f64::NAN)).collect();
    if f.iter().any(|x| !x.is_finite()) { return Err("bounds must be finite".into()) }
    let b = [f[0].min(f[2]), f[1].min(f[3]), f[0].max(f[2]), f[1].max(f[3])];
    if b[2] - b[0] < 0.2 || b[3] - b[1] < 0.2 { return Err("bounds must be at least 0.2 mm on each side".into()) }
    Ok([r3(b[0]), r3(b[1]), r3(b[2]), r3(b[3])])
}
fn parts_of(v: &Value) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = vec![];
    for p in v.as_array().ok_or("parts must be an array of references")? {
        let r = p.as_str().map(str::trim).filter(|r| !r.is_empty()).ok_or("parts must be references")?;
        if !out.iter().any(|x| x == r) { out.push(r.to_string()) }
    }
    Ok(out)
}
fn union(boxes: &HashMap<String, [f64; 4]>, parts: &[String]) -> Option<[f64; 4]> {
    let mut b: Option<[f64; 4]> = None;
    for x in parts.iter().filter_map(|p| boxes.get(p)) { b = Some(b.map_or(*x, |b| [b[0].min(x[0]), b[1].min(x[1]), b[2].max(x[2]), b[3].max(x[3])])) }
    b.map(|b| [r3(b[0] - 0.6), r3(b[1] - 0.6), r3(b[2] + 0.6), r3(b[3] + 0.6)])
}
fn new_id(list: &[Value], name: &str) -> String {
    let base: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect::<String>().trim_matches('-').to_string();
    let base = if base.is_empty() { "group".to_string() } else { base };
    let mut id = format!("pg-{base}"); let mut n = 2;
    while list.iter().any(|p| st(p, "id") == id) { id = format!("pg-{base}-{n}"); n += 1 }
    id
}
/// Whether an op is about component groups (the rest are the plan's own, KiCad's).
pub fn is_op(op: &Value, list: &[Value]) -> bool {
    let has = |id: &str| !id.is_empty() && (id.starts_with("pg-") || list.iter().any(|p| st(p, "id") == id));
    match st(op, "op") {
        "add" => op["kind"] == "placement",
        "merge" | "split" => true,
        "set" | "delete" | "status" => has(st(op, "id")),
        _ => false,
    }
}
/// Apply one op to the groups. `person`: the person's op (an agent's is refused on a locked group and never sets a lock or a
/// judgement). `boxes`: the board's parts, for the bounds of a merged or split group. Answers the ids touched.
pub fn apply(list: &mut Vec<Value>, op: &Value, person: bool, boxes: &HashMap<String, [f64; 4]>) -> Result<Vec<String>, String> {
    let who = if person { "person" } else { "agent" };
    let locked = |p: &Value| !person && p["locked"] == true;
    let find = |list: &Vec<Value>, id: &str| list.iter().position(|p| st(p, "id") == id).ok_or_else(|| format!("no such group: {id}"));
    match st(op, "op") {
        "add" => {
            let it = &op["item"];
            let name = st(it, "name").trim();
            let parts = if it["parts"].is_null() { vec![] } else { parts_of(&it["parts"])? };
            let bounds = if it["bounds"].is_null() { union(boxes, &parts).ok_or("a group needs bounds, or parts that are on the board")? } else { bounds_of(&it["bounds"])? };
            let id = match st(it, "id") { "" => new_id(list, if name.is_empty() { "group" } else { name }), x if list.iter().any(|p| st(p, "id") == x) => return Err(format!("group {x} exists")), x => x.to_string() };
            // a part is in one group: taken out of the others (never out of a locked one by an agent)
            for p in list.iter_mut() {
                let Some(ps) = p["parts"].as_array() else { continue };
                if !ps.iter().any(|x| parts.iter().any(|n| x == n.as_str())) { continue }
                if !person && p["locked"] == true { return Err(format!("{} is locked by the person: its parts stay", st(p, "id"))) }
                p["parts"] = json!(ps.iter().filter(|x| !parts.iter().any(|n| *x == n.as_str())).cloned().collect::<Vec<_>>());
            }
            let mut v = json!({"id": id, "name": if name.is_empty() { id.trim_start_matches("pg-") } else { name }, "color": it["color"].as_str().unwrap_or("#7aa2f7"), "parts": parts, "bounds": bounds,
                "locked": person && it["locked"] == true, "status": "proposed", "author": who});
            if let Some(n) = it["note"].as_str().filter(|n| !n.trim().is_empty()) { v["note"] = json!(n.trim()) }
            list.push(v);
            Ok(vec![id])
        }
        "set" => {
            let i = find(list, st(op, "id"))?;
            if locked(&list[i]) { return Err(format!("{} is locked by the person", st(op, "id"))) }
            let f = op["fields"].as_object().or_else(|| op.as_object()).ok_or("set needs fields")?;
            let mut n = 0;
            for (k, v) in f {
                match k.as_str() {
                    "bounds" => list[i]["bounds"] = json!(bounds_of(v)?),
                    "parts" => {
                        let parts = parts_of(v)?;
                        for (j, p) in list.iter_mut().enumerate() {
                            if j == i { continue }
                            let Some(ps) = p["parts"].as_array() else { continue };
                            if !ps.iter().any(|x| parts.iter().any(|n| x == n.as_str())) { continue }
                            if !person && p["locked"] == true { return Err(format!("{} is locked by the person: its parts stay", st(p, "id"))) }
                            p["parts"] = json!(ps.iter().filter(|x| !parts.iter().any(|n| *x == n.as_str())).cloned().collect::<Vec<_>>());
                        }
                        list[i]["parts"] = json!(parts)
                    }
                    "name" => { let s = v.as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or("name cannot be empty")?; list[i]["name"] = json!(s) }
                    "color" | "note" => list[i][k.as_str()] = json!(v.as_str().unwrap_or("").trim()),
                    "locked" => { if !person { return Err("only the person locks a group".into()) } list[i]["locked"] = json!(v.as_bool().ok_or("locked must be a boolean")?) }
                    "op" | "id" | "fields" => continue,
                    other => return Err(format!("a group has no field '{other}'")),
                }
                n += 1;
            }
            if n == 0 { return Err("set op has no supported fields".into()) }
            list[i]["author"] = json!(who);
            if person { list[i]["edited"] = json!(true) } else if list[i]["status"] != "proposed" { list[i]["status"] = json!("proposed") }
            Ok(vec![st(op, "id").to_string()])
        }
        "status" => {
            if !person { return Err("only the person judges a group".into()) }
            let i = find(list, st(op, "id"))?;
            let s = st(op, "status");
            if !matches!(s, "proposed" | "approved" | "rejected") { return Err("status must be proposed, approved or rejected".into()) }
            list[i]["status"] = json!(s);
            Ok(vec![st(op, "id").to_string()])
        }
        "delete" => {
            let i = find(list, st(op, "id"))?;
            if locked(&list[i]) { return Err(format!("{} is locked by the person", st(op, "id"))) }
            list.remove(i);
            Ok(vec![st(op, "id").to_string()])
        }
        "merge" => {
            let ids: Vec<&str> = op["ids"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            if ids.len() < 2 { return Err("merge needs two or more group ids".into()) }
            let ix: Vec<usize> = ids.iter().map(|id| find(list, id)).collect::<Result<_, _>>()?;
            if ix.iter().any(|i| locked(&list[*i])) { return Err("a locked group is the person's: not merged".into()) }
            let mut parts: Vec<Value> = vec![]; let mut b = bounds_of(&list[ix[0]]["bounds"])?;
            for i in &ix {
                for p in list[*i]["parts"].as_array().into_iter().flatten() { if !parts.contains(p) { parts.push(p.clone()) } }
                let x = bounds_of(&list[*i]["bounds"])?; b = [b[0].min(x[0]), b[1].min(x[1]), b[2].max(x[2]), b[3].max(x[3])];
            }
            let keep = ix[0];
            list[keep]["parts"] = json!(parts); list[keep]["bounds"] = json!(b); list[keep]["author"] = json!(who);
            if let Some(n) = op["name"].as_str().map(str::trim).filter(|n| !n.is_empty()) { list[keep]["name"] = json!(n) }
            if person { list[keep]["edited"] = json!(true) } else { list[keep]["status"] = json!("proposed") }
            let gone: Vec<String> = ids[1..].iter().map(|s| s.to_string()).collect();
            list.retain(|p| !gone.iter().any(|g| st(p, "id") == g));
            Ok(ids.iter().map(|s| s.to_string()).collect())
        }
        "split" => {
            let i = find(list, st(op, "id"))?;
            if locked(&list[i]) { return Err(format!("{} is locked by the person", st(op, "id"))) }
            let out = parts_of(&op["parts"])?;
            let have: Vec<String> = list[i]["parts"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
            if out.is_empty() || out.iter().any(|p| !have.contains(p)) { return Err("split needs parts that are in the group".into()) }
            let rest: Vec<String> = have.iter().filter(|p| !out.contains(p)).cloned().collect();
            if rest.is_empty() { return Err("split leaves the group empty: rename it instead".into()) }
            let old = bounds_of(&list[i]["bounds"])?;
            let nb = if op["bounds"].is_null() { union(boxes, &out).unwrap_or([old[0], old[1], r3((old[0] + old[2]) * 0.5), old[3]]) } else { bounds_of(&op["bounds"])? };
            list[i]["parts"] = json!(rest);
            if let Some(b) = union(boxes, &rest) { list[i]["bounds"] = json!(b) }
            list[i]["author"] = json!(who);
            if person { list[i]["edited"] = json!(true) } else { list[i]["status"] = json!("proposed") }
            let name = op["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).map(str::to_string).unwrap_or_else(|| out[0].clone());
            let id = new_id(list, &name);
            let color = list[i]["color"].clone();
            list.push(json!({"id": id, "name": name, "color": color, "parts": out, "bounds": nb, "locked": false, "status": "proposed", "author": who}));
            Ok(vec![st(op, "id").to_string(), id])
        }
        other => Err(format!("unsupported group op '{other}'")),
    }
}
/// The person's judgement of groups: `ids` (those that are groups), or with none every group. Answers the ids changed.
pub fn judge(list: &mut [Value], ids: &[String], yes: bool) -> Vec<String> {
    let mut out = vec![];
    for p in list.iter_mut() {
        if !ids.is_empty() && !ids.iter().any(|i| st(p, "id") == i) { continue }
        p["status"] = json!(if yes { "approved" } else { "rejected" });
        out.push(st(p, "id").to_string());
    }
    out
}
/// The state a group is drawn in (as a corridor's): proposed, edited (by the person), approved, rejected.
pub fn state(p: &Value) -> &'static str {
    match st(p, "status") { "approved" => "approved", "rejected" => "rejected", _ if p["edited"] == true => "edited", _ => "proposed" }
}
/// The parts that are not where their group says: outside its bounds (their centre), or in a group but not on the board.
pub fn check(list: &[Value], boxes: &HashMap<String, [f64; 4]>) -> Vec<Value> {
    let mut out = vec![];
    for p in list.iter().filter(|p| st(p, "status") != "rejected") {
        let Ok(b) = bounds_of(&p["bounds"]) else { continue };
        for r in p["parts"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            match boxes.get(r) {
                None => out.push(json!({"group": p["id"], "part": r, "problem": "not on the board"})),
                Some(x) => {
                    let (cx, cy) = ((x[0] + x[2]) * 0.5, (x[1] + x[3]) * 0.5);
                    if cx < b[0] || cx > b[2] || cy < b[1] || cy > b[3] { out.push(json!({"group": p["id"], "part": r, "problem": "outside its group", "at": [r3(cx), r3(cy)], "bounds": b})) }
                }
            }
        }
    }
    out
}
/// What changed in the groups between two readings, in the words of `plan::diff`.
pub fn diff(old: &Value, new: &Value) -> Vec<Value> {
    let empty = vec![];
    let (a, b) = (old.as_array().unwrap_or(&empty), new.as_array().unwrap_or(&empty));
    let mut out = vec![];
    for n in b {
        let id = st(n, "id");
        match a.iter().find(|o| st(o, "id") == id) {
            None => out.push(json!({"id": id, "kind": "placement", "change": "added", "status": n["status"], "author": n["author"]})),
            Some(o) => {
                if o["status"] != n["status"] { out.push(json!({"id": id, "kind": "placement", "change": "status", "from": o["status"], "to": n["status"]})) }
                if o["locked"] != n["locked"] { out.push(json!({"id": id, "kind": "placement", "change": if n["locked"] == true { "locked" } else { "unlocked" }})) }
                let moved = o["bounds"] != n["bounds"]; let parts = o["parts"] != n["parts"];
                if moved || parts || o["name"] != n["name"] {
                    let mut c = json!({"id": id, "kind": "placement", "change": if st(n, "author") == "person" { "edited by the person" } else { "changed" }});
                    if moved { c["bounds"] = n["bounds"].clone() } if parts { c["parts"] = n["parts"].clone() } if o["name"] != n["name"] { c["name"] = n["name"].clone() }
                    out.push(c)
                }
            }
        }
    }
    for o in a { if !b.iter().any(|n| st(n, "id") == st(o, "id")) { out.push(json!({"id": st(o, "id"), "kind": "placement", "change": "removed"})) } }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn boxes() -> HashMap<String, [f64; 4]> { [("U1", [10.0, 10.0, 14.0, 14.0]), ("C1", [15.0, 10.0, 16.0, 11.0]), ("J1", [40.0, 10.0, 44.0, 20.0]), ("R1", [30.0, 30.0, 31.0, 31.0])].into_iter().map(|(k, v)| (k.to_string(), v)).collect() }
    fn two() -> Vec<Value> {
        let mut l = vec![];
        apply(&mut l, &json!({"op": "add", "kind": "placement", "item": {"name": "MCU", "parts": ["U1", "C1"]}}), false, &boxes()).unwrap();
        apply(&mut l, &json!({"op": "add", "kind": "placement", "item": {"id": "pg-usb", "name": "USB", "parts": ["J1"], "bounds": [39, 9, 45, 21]}}), false, &boxes()).unwrap();
        l
    }
    #[test] fn plan_place_adds_groups_with_bounds_from_their_parts() {
        let l = two();
        assert_eq!((st(&l[0], "id"), l[0]["bounds"].clone(), st(&l[0], "author")), ("pg-mcu", json!([9.4, 9.4, 16.6, 14.6]), "agent"));
        assert_eq!(l[1]["bounds"], json!([39.0, 9.0, 45.0, 21.0]));
        let mut l2 = l.clone();
        assert!(apply(&mut l2, &json!({"op": "add", "kind": "placement", "item": {"id": "pg-usb", "bounds": [0, 0, 1, 1]}}), true, &boxes()).is_err(), "an id is one group");
        assert!(apply(&mut l2, &json!({"op": "add", "kind": "placement", "item": {"name": "x"}}), true, &boxes()).is_err(), "no bounds and no parts");
        // a part moves to the group that takes it
        apply(&mut l2, &json!({"op": "add", "kind": "placement", "item": {"name": "Caps", "parts": ["C1"]}}), true, &boxes()).unwrap();
        assert_eq!((l2[0]["parts"].clone(), l2[2]["parts"].clone()), (json!(["U1"]), json!(["C1"])));
    }
    #[test] fn plan_place_the_persons_lock_wins_over_an_agent() {
        let mut l = two();
        apply(&mut l, &json!({"op": "set", "id": "pg-mcu", "fields": {"bounds": [20, 20, 5, 5], "locked": true}}), true, &boxes()).unwrap();
        assert_eq!((l[0]["bounds"].clone(), l[0]["locked"].clone(), l[0]["edited"].clone(), state(&l[0])), (json!([5.0, 5.0, 20.0, 20.0]), json!(true), json!(true), "edited"));
        for op in [json!({"op": "set", "id": "pg-mcu", "fields": {"bounds": [0, 0, 9, 9]}}), json!({"op": "delete", "id": "pg-mcu"}), json!({"op": "merge", "ids": ["pg-usb", "pg-mcu"]}),
            json!({"op": "split", "id": "pg-mcu", "parts": ["C1"]}), json!({"op": "add", "kind": "placement", "item": {"name": "steal", "parts": ["C1"]}})] {
            assert!(apply(&mut l, &op, false, &boxes()).is_err(), "an agent's {op} on a locked group is refused");
        }
        assert!(apply(&mut l, &json!({"op": "set", "id": "pg-usb", "fields": {"locked": true}}), false, &boxes()).is_err(), "only the person locks");
        assert!(apply(&mut l, &json!({"op": "status", "id": "pg-usb", "status": "approved"}), false, &boxes()).is_err(), "only the person judges");
        // an agent's change to an approved group asks again
        judge(&mut l, &["pg-usb".into()], true); assert_eq!(state(&l[1]), "approved");
        apply(&mut l, &json!({"op": "set", "id": "pg-usb", "fields": {"bounds": [38, 8, 46, 22]}}), false, &boxes()).unwrap();
        assert_eq!(st(&l[1], "status"), "proposed");
        assert!(apply(&mut l, &json!({"op": "set", "id": "pg-usb", "fields": {"bounds": [0, 0, 0.1, 5]}}), true, &boxes()).is_err(), "a sliver is no group");
    }
    #[test] fn plan_place_merges_and_splits() {
        let mut l = two();
        let t = apply(&mut l, &json!({"op": "split", "id": "pg-mcu", "parts": ["C1"], "name": "Decoupling"}), true, &boxes()).unwrap();
        assert_eq!(t, ["pg-mcu", "pg-decoupling"]);
        assert_eq!((l[0]["parts"].clone(), l[0]["bounds"].clone(), l[2]["parts"].clone(), l[2]["bounds"].clone()), (json!(["U1"]), json!([9.4, 9.4, 14.6, 14.6]), json!(["C1"]), json!([14.4, 9.4, 16.6, 11.6])));
        assert!(apply(&mut l, &json!({"op": "split", "id": "pg-mcu", "parts": ["U1"]}), true, &boxes()).is_err(), "nothing would be left");
        apply(&mut l, &json!({"op": "merge", "ids": ["pg-mcu", "pg-decoupling", "pg-usb"], "name": "All"}), true, &boxes()).unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!((l[0]["name"].clone(), l[0]["parts"].clone(), l[0]["bounds"].clone()), (json!("All"), json!(["U1", "C1", "J1"]), json!([9.4, 9.0, 45.0, 21.0])));
    }
    #[test] fn plan_place_knows_its_ops_from_the_plans() {
        let l = two();
        assert!(is_op(&json!({"op": "add", "kind": "placement", "item": {}}), &l));
        assert!(is_op(&json!({"op": "set", "id": "pg-usb", "fields": {}}), &l) && is_op(&json!({"op": "delete", "id": "pg-new"}), &[]));
        assert!(!is_op(&json!({"op": "add", "kind": "plane", "item": {}}), &l) && !is_op(&json!({"op": "set", "id": "c-1", "fields": {}}), &l) && !is_op(&json!({"op": "note", "text": "x"}), &l));
    }
    #[test] fn plan_place_checks_parts_against_their_groups() {
        let mut l = two();
        assert!(check(&l, &boxes()).is_empty());
        apply(&mut l, &json!({"op": "set", "id": "pg-usb", "fields": {"parts": ["J1", "R1", "X9"]}}), true, &boxes()).unwrap();
        let c = check(&l, &boxes());
        assert_eq!(c.iter().map(|x| (x["part"].as_str().unwrap(), x["problem"].as_str().unwrap())).collect::<Vec<_>>(), [("R1", "outside its group"), ("X9", "not on the board")]);
    }
    #[test] fn plan_place_says_what_changed() {
        let a = two(); let mut b = a.clone();
        apply(&mut b, &json!({"op": "set", "id": "pg-mcu", "fields": {"bounds": [1, 1, 9, 9], "locked": true}}), true, &boxes()).unwrap();
        judge(&mut b, &["pg-usb".into()], false);
        apply(&mut b, &json!({"op": "add", "kind": "placement", "item": {"name": "New", "bounds": [0, 0, 2, 2]}}), true, &boxes()).unwrap();
        let d = diff(&json!(a), &json!(b));
        let has = |id: &str, ch: &str| d.iter().any(|x| x["id"] == id && x["change"] == ch);
        assert!(has("pg-mcu", "locked") && has("pg-mcu", "edited by the person") && has("pg-usb", "status") && has("pg-new", "added"), "{d:?}");
        assert!(diff(&json!(b), &json!(a)).iter().any(|x| x["id"] == "pg-new" && x["change"] == "removed"));
        assert!(diff(&json!(a), &json!(a)).is_empty());
    }
    #[test] fn plan_place_keeps_the_groups_beside_the_board() {
        let d = std::env::temp_dir().join(format!("bp-place-{}", std::process::id())); std::fs::create_dir_all(&d).unwrap();
        let pcb = d.join("b.kicad_pcb").to_string_lossy().into_owned();
        assert!(read(&pcb).is_none());
        write(&pcb, &json!({"revision": 1, "placements": two()})).unwrap();
        assert_eq!(read(&pcb).unwrap()["placements"].as_array().unwrap().len(), 2);
        assert!(file(&pcb).ends_with("b.kicad_floorplan"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
