//! KiCad Code Mode. The worker sees a JSON snapshot, never a capability.
//! Only the host builds IPC operations, after the worker has been reaped.
use super::{gate::Caller, pilot, sv, Agents};
use crate::{
    files::kicad::{canonical, coedit, embed, ipc, schematic, sexpr},
    settings::mask,
};
use serde_json::{json, Value};
use std::{collections::HashSet, path::Path};
use tokio::net::TcpStream;

pub(crate) const SETTING: &str = "labs.kicad_code";
pub(crate) const SETTING_VALUES: &[&str] = if pilot::SUPPORTED { &["on", "off"] } else { &["off"] };
const NAME: &str = "kicad_code";
const BOARD: &[&str] = &["footprint", "pad", "track", "via", "arc", "zone", "net"];
const SCHEMATIC: &[&str] = &["symbol", "wire", "label", "junction", "no_connect"];
type Result<T> = std::result::Result<T, Value>;
fn err(msg: &str) -> Value {
    json!({"error":msg})
}

pub(super) async fn enabled(ag: &Agents) -> bool {
    pilot::SUPPORTED && ag.hub.setting(SETTING).await.as_deref() == Some("on")
}

pub(super) fn definition() -> Value {
    json!({"name":NAME,
        "description":"KiCad beta. Run a sandboxed JS function body on rows from kicad_edit. No I/O or tool calls. Absolute .kicad_pcb or root .kicad_sch path with same-stem .kicad_pro, read maps kinds to find filters (ref, net, layer, name). Symbol and footprint include fields. Reads use same-stem sibling for opposite document. Example read:{symbol:{ref:'R*'}}, code:'return {value:rows.symbol.length, edits:rows.symbol.map(s=>({id:s.id, fields:{Batch:'A'}}))}'. Preview by default. apply:true writes up to 64 unique items in path in one kicad_edit batch. Use describe:true alone for types and limits. Follow KiStack and check person before editing.",
        "inputSchema":{"type":"object","additionalProperties":false,"properties":{
            "path":{"type":"string"},"read":{"type":"object","maxProperties":8},
            "code":{"type":"string","maxLength":32768},"apply":{"type":"boolean"},"describe":{"type":"boolean"}
        }}
    })
}

// Keep the normal entry point. Its full reference is already served on demand.
pub(crate) fn compact(tools: &mut [Value]) {
    if tools.iter().any(|t| t["name"] == NAME) {
        if let Some(t) = tools.iter_mut().find(|t| t["name"] == "kicad_edit") {
            t["description"]=json!("Read or edit KiCad through native IPC. Use harness_guide(topic:'kicad') for KiStack and full syntax, or ops:[{describe:true}]. Use kicad_code for multi-step queries and property batches. Respect person selections, check deferred notices and verify saves.");
        }
    }
}

fn help() -> Value {
    json!({"read":{"pcb":BOARD,"sch":SCHEMATIC,"filters":["ref","net","name","layer"]},
        "types": include_str!("kicad_code.d.ts"),
        "rows":"One array per requested kind, as in kicad_edit {describe:'kinds'}. Net rows are strings. Use narrow filters on large designs. ref accepts a glob or up to 64 globs. Partial snapshots are refused.",
        "limits":"8 queries, 32 KiB each of code and result, 5 s JS, 64 edits. One edit per ID in the primary document. Custom fields are writable only on symbols. No raw IPC, file access, imports, deletion or save override.",
        "example":{"read":{"track":{"net":"GND"}},"code":"return {edits: rows.track.filter(t=>t.width<0.25).map(t=>({id:t.id,width:0.25}))}"}})
}

fn checked_path(root: &Path, path: &str) -> Result<String> {
    const BAD: &str =
        "expected an existing board or root schematic inside this project, without links";
    let p = Path::new(path);
    if !p.is_absolute()
        || !root.is_absolute()
        || root.parent().is_none()
        || !(path.ends_with(".kicad_pcb") || path.ends_with(".kicad_sch"))
        || !p.starts_with(root)
        || p.components()
            .any(|s| matches!(s, std::path::Component::ParentDir))
        || p.strip_prefix(root)
            .unwrap()
            .components()
            .any(|s| s.as_os_str().to_string_lossy().starts_with('.'))
        || p.canonicalize().ok().as_deref() != Some(p)
        || !p.is_file()
        || canonical::route(path) != path
    {
        return Err(err(BAD));
    }
    let pro = ipc::pro_of(path);
    if Path::new(&pro) != p.with_extension("kicad_pro")
        || !Path::new(&pro).is_file()
        || Path::new(&pro).is_symlink()
    {
        return Err(err(
            "expected the same-stem .kicad_pro in this folder, without links",
        ));
    }
    Ok(path.into())
}

// A save or parity check can follow a schematic's child sheets. Reject
// unresolved paths, links and external files before opening the project.
// This is a read-only walk using the hub's KiCad parser.
async fn hierarchy(root: &Path, path: &str) -> Result<()> {
    let root = root.to_owned();
    let sch = Path::new(path).with_extension("kicad_sch");
    let bad = || err("schematic hierarchy is too large, unreadable or outside this project");
    tokio::task::spawn_blocking(move || {
        if !sch.is_symlink() && matches!(sch.try_exists(), Ok(false)) {
            return Ok(());
        }
        let mut todo = vec![sch];
        let mut visited = HashSet::new();
        let mut remaining = 64u64 << 20;
        while let Some(p) = todo.pop() {
            if !visited.insert(p.clone()) {
                continue;
            }
            if visited.len() > 256
                || !p.starts_with(&root)
                || p.strip_prefix(&root)
                    .unwrap()
                    .components()
                    .any(|s| s.as_os_str().to_string_lossy().starts_with('.'))
                || p.canonicalize().ok().as_deref() != Some(p.as_path())
                || !p.is_file()
            {
                return Err(bad());
            }
            remaining = remaining
                .checked_sub(p.metadata().map_err(|_| bad())?.len())
                .ok_or_else(bad)?;
            let text = std::fs::read(&p).map_err(|_| bad())?;
            for sheet in sexpr::parse(&text).all("sheet") {
                let name = schematic::sheet_prop(sheet, "Sheetfile", "Sheet file");
                if !name.ends_with(".kicad_sch") || name.contains(['$', '%', '\\']) {
                    return Err(bad());
                }
                todo.push(p.parent().unwrap().join(name));
            }
        }
        Ok(())
    })
    .await
    .map_err(|_| bad())?
}

fn queries(read: &Value, path: &str) -> Result<Vec<(String, String, Value)>> {
    let q = read
        .as_object()
        .filter(|o| (1..=8).contains(&o.len()))
        .ok_or_else(|| err("read needs 1–8 kind/filter entries"))?;
    q.iter()
        .map(|(k, f)| {
            let board = BOARD.contains(&k.as_str());
            if !board && !SCHEMATIC.contains(&k.as_str()) {
                return Err(err("unknown read kind, see describe:true"));
            }
            let Some(filter) = f.as_object() else {
                return Err(err("each read filter must be an object"));
            };
            for (key, v) in filter {
                let valid = match key.as_str() {
                    "ref" => matches!(k.as_str(), "footprint" | "symbol" | "pad"),
                    "name" => matches!(k.as_str(), "net" | "zone"),
                    "net" => matches!(k.as_str(), "track" | "arc" | "via" | "zone" | "pad"),
                    "layer" => matches!(k.as_str(), "track" | "arc" | "footprint"),
                    _ => false,
                };
                let pattern =
                    |v: &Value| v.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 128);
                let refs = key == "ref"
                    && v.as_array()
                        .is_some_and(|a| (1..=64).contains(&a.len()) && a.iter().all(pattern));
                if !valid || !(pattern(v) || refs) {
                    return Err(err(&format!("invalid {k} filter {key}")));
                }
            }
            let mut find = f.clone();
            find["kind"] = json!(k);
            if matches!(k.as_str(), "symbol" | "footprint") {
                find["fields"] = json!(true);
            }
            let file =
                Path::new(path).with_extension(if board { "kicad_pcb" } else { "kicad_sch" });
            Ok((k.clone(), file.to_string_lossy().into_owned(), find))
        })
        .collect()
}

// An exact ID is the only selector the script can produce. Never splice guest
// data into the outer argument object or let it select a verb/command.
fn plan(snapshot: &Value, edits: &Value, board: bool) -> Result<Vec<Value>> {
    let list = edits
        .as_array()
        .filter(|a| a.len() <= 64)
        .ok_or_else(|| err("edits must be an array of up to 64 changes"))?;
    let mut used = HashSet::new();
    list.iter()
        .enumerate()
        .map(|(i, e)| {
            let bad = |msg: &str| json!({"error":msg,"stage":"plan","edit":i});
            let id = sv(e, "id");
            if id.is_empty() || id.contains(['*', '?']) || !used.insert(id) {
                return Err(bad("missing, wildcard or duplicate id"));
            }
            let mut kinds = (if board { BOARD } else { SCHEMATIC })
                .iter()
                .flat_map(|&k| {
                    snapshot[k]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(move |r| sv(r, "id") == id)
                        .map(move |_| k)
                });
            let kind = kinds
                .next()
                .ok_or_else(|| bad("id was not read from the target document"))?;
            if kinds.next().is_some() {
                return Err(bad("ambiguous id"));
            }
            let mut op = json!({"set":{"kind":kind,"id":id}});
            let text = |s: &Value| {
                s.as_str()
                    .is_some_and(|x| x.len() <= 512 && !x.contains('\0'))
            };
            for (key, v) in e.as_object().unwrap() {
                let valid = match (kind, key.as_str()) {
                    (_, "id") => continue,
                    ("symbol" | "footprint", "value") | ("zone", "name") => text(v),
                    ("symbol", "fields") => v.as_object().is_some_and(|o| {
                        !o.is_empty()
                            && o.iter().all(|(k, s)| {
                                !k.trim().is_empty()
                                    && s.as_str().is_some_and(|s| !s.is_empty())
                                    && k.len() <= 80
                                    && !k.contains('\0')
                                    && !matches!(
                                        k.to_ascii_lowercase().as_str(),
                                        "reference"
                                            | "value"
                                            | "footprint"
                                            | "datasheet"
                                            | "description"
                                    )
                                    && text(s)
                            })
                    }),
                    ("footprint", "at") => v.as_array().is_some_and(|a| {
                        a.len() == 2
                            && a.iter()
                                .all(|n| n.as_f64().is_some_and(|x| x.abs() <= 2000.0))
                    }),
                    ("footprint", "rot") => v.as_f64().is_some_and(|x| x.abs() <= 360.0),
                    ("track", "width") | ("zone", "clearance" | "min_width") => {
                        v.as_f64().is_some_and(|n| (0.000001..=100.0).contains(&n))
                    }
                    ("zone", "priority") => v.as_u64().is_some_and(|n| n <= i32::MAX as u64),
                    _ => false,
                };
                if !valid {
                    return Err(bad(&format!("invalid or unsupported {kind}.{key}")));
                }
                op[key] = v.clone();
            }
            if op.as_object().unwrap().len() == 1 {
                return Err(bad("no changes specified"));
            }
            Ok(op)
        })
        .collect()
}

// kicad_edit accepts an any-of ID selector. Coalesce equal assignments on
// disjoint IDs, keeping the original operations for per-item verification.
fn batch(ops: &[Value]) -> Vec<Value> {
    let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
    for mut op in ops.iter().cloned() {
        let id = op["set"]["id"].take();
        match groups.iter_mut().find(|(key, _)| *key == op) {
            Some((_, ids)) => ids.push(id),
            None => groups.push((op, vec![id])),
        }
    }
    groups
        .into_iter()
        .map(|(mut op, mut ids)| {
            op["set"]["id"] = if ids.len() == 1 {
                ids.pop().unwrap()
            } else {
                Value::Array(ids)
            };
            op
        })
        .collect()
}

// Verify the requested subset, including every property. Do not repeat
// the original filters because an edit may have changed a filter key.
fn confirms(expected: &Value, actual: &Value) -> bool {
    match (expected, actual) {
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| confirms(x, y))
        }
        (Value::Object(a), Value::Object(b)) => a
            .iter()
            .all(|(k, v)| b.get(k).is_some_and(|w| confirms(v, w))),
        (Value::Number(a), Value::Number(b)) => a
            .as_f64()
            .zip(b.as_f64())
            .is_some_and(|(x, y)| (x - y).abs() <= 0.0000005),
        _ => expected == actual,
    }
}

fn confirmed(ops: &[Value], rows: &Value) -> bool {
    ops.iter().all(|op| {
        let sel = &op["set"];
        let mut found = rows[sv(sel, "kind")]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| row["id"] == sel["id"]);
        let Some(row) = found.next() else {
            return false;
        };
        found.next().is_none()
            && op
                .as_object()
                .unwrap()
                .iter()
                .all(|(k, v)| k == "set" || confirms(v, &row[k]))
    })
}

async fn call(c: &Caller<'_>, root: &Path, path: &str, name: &str, mut a: Value) -> Result<Value> {
    checked_path(root, path)?;
    let (catalog, _, _) = c.server.catalog(c.ag, c.thread).await;
    c.authorize(NAME, &mut json!({}), &catalog, None)
        .await
        .map_err(|d| d.body)?;
    c.authorize(name, &mut a, &catalog, None)
        .await
        .map_err(|d| d.body)?;
    if !c.current() || !enabled(c.ag).await || !c.ag.world().await.running(c.thread) {
        return Err(err("KiCad Code Mode cancelled"));
    }
    let mut masked = a.clone();
    mask::json(&mut masked);
    if a != masked {
        return Err(err("redacted argument"));
    }
    let (ok, r) = match name {
        "kicad_edit" => c.ag.tool_kicad_edit(c.thread, &a).await,
        "kicad_ipc" => c.ag.tool_kicad_ipc(c.thread, &a).await,
        _ => return Err(err("unknown tool")),
    };
    if ok {
        Ok(r)
    } else {
        Err(r)
    }
}

async fn snapshot(
    c: &Caller<'_>,
    root: &Path,
    q: &[(String, String, Value)],
) -> Result<(Value, Value)> {
    let mut rows = json!({});
    let mut person = Value::Null;
    for (k, file, find) in q {
        let r = call(
            c,
            root,
            file,
            "kicad_edit",
            json!({"path":file,"ops":[{"find":find}]}),
        )
        .await?;
        if !r["person"].is_null() {
            person = r["person"].clone();
        }
        let found = &r["results"][0];
        let items = &found[if k == "net" { "nets" } else { "rows" }];
        if !r["truncated"].is_null()
            || !found["truncated"].is_null()
            || !items.is_array()
            || items
                .as_array()
                .unwrap()
                .iter()
                .any(|v| !v["truncated"].is_null())
        {
            return Err(err(&format!(
                "incomplete {k} snapshot, narrow the filter or use kicad_edit"
            )));
        }
        rows[k] = items.clone();
    }
    let mut masked = rows.clone();
    mask::json(&mut masked);
    if rows != masked {
        return Err(err("redacted snapshot"));
    }
    Ok((rows, person))
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
async fn execute(c: &Caller<'_>, a: &Value, sock: &TcpStream) -> Result<Value> {
    if a == &json!({"describe":true}) {
        return Ok(help());
    }
    if !a.as_object().is_some_and(|o| {
        o.keys()
            .all(|k| matches!(k.as_str(), "path" | "read" | "code" | "apply"))
    }) || a.get("apply").is_some_and(|v| !v.is_boolean())
    {
        return Err(err("expected path, read, code and optional apply boolean"));
    }
    let code = a["code"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 32768)
        .ok_or_else(|| err("expected 1–32768 bytes of code"))?;
    let cwd = c.ag.world().await.cwd(c.thread);
    let root = canonical::main_of(&cwd);
    let root = Path::new(&root);
    let path = checked_path(root, sv(a, "path"))?;
    let q = queries(&a["read"], &path)?;
    hierarchy(root, &path).await?;
    let (rows, person) = snapshot(c, root, &q).await?;
    let v = pilot::linux::run(c, code, sock, Some(&rows))
        .await
        .map_err(err)?;
    if v.get("error").is_some() {
        return Err(v);
    }
    let result = &v["value"];
    if !result
        .as_object()
        .is_some_and(|o| !o.is_empty() && o.keys().all(|k| matches!(k.as_str(), "value" | "edits")))
    {
        return Err(err("return {value, edits?}, see describe:true"));
    }
    let ops = plan(
        &rows,
        result.get("edits").unwrap_or(&json!([])),
        path.ends_with(".kicad_pcb"),
    )?;
    let mut reply = json!({"value":result["value"]});
    if !person.is_null() {
        reply["person"] = person.clone();
    }
    if a["apply"] != true || ops.is_empty() {
        if !ops.is_empty() {
            reply["preview"] = json!(ops);
        }
        return Ok(reply);
    }
    let pro = ipc::pro_of(&path);
    if crate::agents::design::raw_commit_open(&pro) {
        return Err(err("finish the open IPC commit first"));
    }
    c.ag.kicad_gate_take(c.thread, &path, NAME)
        .await
        .map_err(|e| err(&e))?;
    hierarchy(root, &path).await?;
    let (fresh, now) = snapshot(c, root, &q).await?;
    if !person.is_null()
        || !now.is_null()
        || coedit::person_now(&pro).is_some()
        || embed::unsaved_update(&pro, |u| u).person
    {
        return Err(
            json!({"error":"Person active. Ask before editing. Use direct tools after confirmation.","person":if now.is_null(){person}else{now}}),
        );
    }
    if rows != fresh {
        return Err(err("stale snapshot, re-read before applying"));
    }
    let mut probe = [0; 1];
    if tokio::time::timeout(std::time::Duration::from_millis(1), sock.peek(&mut probe))
        .await
        .is_ok()
    {
        return Err(err("client disconnected or unexpected input"));
    }
    // No cancellation race against a native commit. Forward the entire save,
    // check and undo outcome, including failures after a partial commit.
    let grouped = batch(&ops);
    let r = call(
        c,
        root,
        &path,
        "kicad_edit",
        json!({"path":path,"ops":grouped}),
    )
    .await?;
    let deferred = r["results"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|x| x["deferred"].as_u64().unwrap_or(0) > 0);
    if deferred {
        let notices = call(
            c,
            root,
            &path,
            "kicad_ipc",
            json!({"path":path,"type":"kiapi.backplane.coedit.GetNotices","message":{}}),
        )
        .await
        .unwrap_or_else(|e| e);
        return Err(
            json!({"error":"Deferred. Inspect GetNotices and re-read before retrying.","notices":notices,"edit":r}),
        );
    }
    if r["saved"] != path
        || !r["truncated"].is_null()
        || r["results"].as_array().map(Vec::len) != Some(grouped.len())
    {
        return Err(
            json!({"error":"Save or result unconfirmed. Inspect before retrying.","edit":r}),
        );
    }
    let mut verify = Vec::new();
    for &kind in SCHEMATIC.iter().chain(BOARD) {
        let ids: Vec<_> = ops
            .iter()
            .filter(|op| op["set"]["kind"] == kind)
            .map(|op| &op["set"]["id"])
            .collect();
        if !ids.is_empty() {
            verify.push((
                kind.to_string(),
                path.clone(),
                json!({"kind":kind,"id":ids,"fields":true}),
            ));
        }
    }
    match snapshot(c, root, &verify).await {
        Ok((saved, _)) if confirmed(&ops, &saved) => {}
        other => {
            return Err(
                json!({"error":"Saved, but readback failed. Inspect before retrying.","cause":other.err(),"edit":r}),
            )
        }
    }
    reply["verified"] = json!(ops.len());
    reply["edit"] = r;
    Ok(reply)
}

pub(super) async fn run(c: &Caller<'_>, a: &Value, sock: &TcpStream) -> (bool, Value) {
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    {
        match execute(c, a, sock).await {
            Ok(v) => (true, v),
            Err(v) => (false, v),
        }
    }
    #[cfg(not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )))]
    {
        let _ = (c, a, sock);
        super::fail("KiCad Code Mode sandbox unavailable")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_queries_and_exact_ids() {
        let reads = queries(
            &json!({"zone":{},"symbol":{"ref":"R*"}}),
            "/work/a.kicad_pcb",
        )
        .unwrap();
        assert!(reads
            .iter()
            .any(|(_, p, q)| p == "/work/a.kicad_sch" && q["fields"] == true));
        for bad in [
            json!({"ipc":{}}),
            json!({"symbol":{"raw":true}}),
            json!({"footprint":{"ref":[]}}),
            json!({"symbol":{"ref":["R*",42]}}),
            json!({"zone":{"path":"x"}}),
            json!({}),
        ] {
            assert!(queries(&bad, "/work/a.kicad_pcb").is_err());
        }
        let rows = json!({"symbol":[{"id":"s"}],"footprint":[{"id":"f","fields":{"MPN":"old"}}],"track":[{"id":"t"}],"zone":[{"id":"z"}]});
        let edits = json!([{"id":"f","value":"fixture","at":[1,2]},{"id":"t","width":0.2},{"id":"z","priority":3}]);
        let ops = plan(&rows, &edits, true).unwrap();
        assert_eq!(ops[1], json!({"set":{"kind":"track","id":"t"},"width":0.2}));
        assert_eq!(ops.len(), 3);
        assert!(!confirmed(&ops, &rows));
        let mut after = json!({"footprint":[edits[0]],"track":[edits[1]],"zone":[edits[2]]});
        assert!(confirmed(&ops, &after));
        after["footprint"][0]["value"] = json!("old");
        assert!(!confirmed(&ops, &after));
        for bad in [
            json!({"id":"*","width":1}),
            json!({"id":"s","value":"wrong document"}),
            json!({"id":"t","raw":{}}),
            json!({"id":"f","save":true}),
            json!({"id":"f","fields":{"NewProperty":"test"}}),
            json!({"id":"f","fields":{"MPN":"new"}}),
            json!({"id":"f","fields":{"Reference":"R2"}}),
            json!({"id":"f","person_seen":true}),
            json!({"id":"t","ipc":{}}),
            json!({"id":"f","footprint":"x"}),
            json!({"id":"z","width":1}),
            json!({"id":"t","width":-1}),
            json!({"id":"t","width":0.12}),
            json!({"id":"f","at":[0,null]}),
        ] {
            let e = plan(&rows, &json!([{"id":"t","width":1},bad]), true).unwrap_err();
            assert_eq!(e["edit"], 1, "{bad}");
        }
        assert!(plan(&rows, &json!(vec![json!({}); 65]), true).is_err());
    }

    #[test]
    fn grouping_preserves_kind_and_exact_targets() {
        let rows = json!({"symbol":[{"id":"a"},{"id":"b"},{"id":"c"}]});
        let ops=plan(&rows,&json!([{"id":"a","fields":{"Batch":"A"}},{"id":"b","value":"X"},{"id":"c","fields":{"Batch":"A"}}]),false).unwrap();
        let grouped = batch(&ops);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0]["set"]["id"], json!(["a", "c"]));
        assert_eq!(grouped[1], ops[1]);
        assert_eq!(ops[0]["set"]["id"], "a");
    }

    #[test]
    fn disabled_keeps_ordinary_help() {
        let mut tools = vec![json!({"name":"kicad_edit","description":"original"})];
        compact(&mut tools);
        assert_eq!(tools[0]["description"], "original");
        tools.push(definition());
        compact(&mut tools);
        assert!(sv(&tools[0], "description").contains("harness_guide"));
        assert!(sv(&help(), "types").contains("type Edit"));
    }
}
