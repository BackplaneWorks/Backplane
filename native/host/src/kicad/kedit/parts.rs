//! Query the running editor's library adapter, including non-native plugin libraries.
//! Unlike offline lib_inspect/lib_search these see exactly what KiCad can place.
use super::{pad_rows, text2, text3, xy, Call, C, FIND_CHARS, ROWS};
use serde_json::{json, Value};

fn kind(board: bool) -> &'static str {
    if board {
        "LT_FOOTPRINT"
    } else {
        "LT_SYMBOL"
    }
}

fn name(s: &str) -> bool {
    !s.trim().is_empty()
        && !matches!(s, "." | "..")
        && !s.contains([':', '/', '\\'])
        && !s.chars().any(char::is_control)
}

fn split_id<'a>(arg: &'a Value, field: &str) -> Result<(&'a str, &'a str), String> {
    arg[field]
        .as_str()
        .and_then(|s| s.split_once(':'))
        .filter(|(nick, entry)| name(nick) && name(entry))
        .ok_or_else(|| {
            format!("{field} must be Library:Name (registered nickname and entry, no file paths)")
        })
}

pub(super) fn validate(v: &str, arg: &Value, board: bool) -> Result<(), String> {
    let keys: &[&str] = match v {
        "lib_items" => &["library", "query", "limit", "offset"],
        "lib_item" => &["id", "limit", "offset"],
        "lib_import" => &[
            "library",
            "source_path",
            "source_text",
            "source_library",
            "source_plugin_type",
            "names",
            "rename",
            "overwrite",
            "dry_run",
        ],
        "lib_save" => &["id", "from", "definition", "overwrite", "footprint_id"],
        _ => return Err(format!("unknown library op {v}")),
    };
    let fields = keys.join(", ");
    let obj = arg
        .as_object()
        .ok_or_else(|| format!("{v} takes an object with keys {fields}"))?;
    for key in obj.keys() {
        if !keys.contains(&key.as_str()) {
            return Err(format!("{v}.{key} is unknown. Valid keys are {fields}"));
        }
    }
    if obj
        .get("limit")
        .is_some_and(|n| !matches!(n.as_u64(), Some(1..=200)))
    {
        return Err(format!("{v}.limit must be an integer from 1 to 200"));
    }
    if obj
        .get("offset")
        .is_some_and(|n| n.as_u64().and_then(|i| usize::try_from(i).ok()).is_none())
    {
        return Err(format!("{v}.offset must be a non-negative integer"));
    }
    if v == "lib_items" {
        if !arg["library"].as_str().is_some_and(name)
            || obj.get("query").is_some_and(|q| !q.is_string())
        {
            return Err(
                "lib_items requires a library nickname and accepts an optional query substring"
                    .into(),
            );
        }
        return Ok(());
    }
    if v == "lib_import" {
        if !arg["library"].as_str().is_some_and(name) {
            return Err("lib_import.library requires a project library nickname".into());
        }
        let sources = ["source_path", "source_text", "source_library"];
        if sources.iter().filter(|key| obj.contains_key(**key)).count() != 1
            || sources
                .iter()
                .chain(["source_plugin_type"].iter())
                .any(|key| {
                    obj.get(*key)
                        .is_some_and(|s| !s.as_str().is_some_and(|v| !v.trim().is_empty()))
                })
        {
            return Err("lib_import needs exactly one non-empty source_path, source_text or source_library. Optional source_plugin_type comes from GetLibraryPluginTypes.".into());
        }
        for k in ["overwrite", "dry_run"] {
            if obj.get(k).is_some_and(|v| !v.is_boolean()) {
                return Err(format!("lib_import.{k} must be true or false"));
            }
        }
        if obj.get("names").is_some_and(|a| {
            !a.as_array()
                .is_some_and(|ns| !ns.is_empty() && ns.iter().all(|s| s.as_str().is_some_and(name)))
        }) {
            return Err(
                "lib_import.names must be a non-empty list of entry names. Omit it to import all."
                    .into(),
            );
        }
        if obj.get("rename").is_some_and(|v| {
            !v.as_object().is_some_and(|map| {
                map.iter()
                    .all(|(k, v)| name(k) && v.as_str().is_some_and(name))
            })
        }) {
            return Err(
                "lib_import.rename maps source entry names to destination entry names".into(),
            );
        }
        return Ok(());
    }
    split_id(arg, "id")?;
    if v == "lib_save" {
        if obj.get("overwrite").is_some_and(|x| !x.is_boolean()) {
            return Err("lib_save.overwrite must be true or false (default false)".into());
        }
        if ["from", "definition", "footprint_id"]
            .iter()
            .filter(|k| obj.contains_key(**k))
            .count()
            != 1
        {
            return Err("lib_save needs exactly one source: from (Library:Name), definition (IPC object), or footprint_id (board footprint UUID)".into());
        }
        if obj.contains_key("from") {
            split_id(arg, "from")?;
        } else if obj.contains_key("definition") {
            let d = &arg["definition"];
            let expected = definition_type(board);
            if !d.is_object()
                || d.get("@type").is_some_and(|t| t != expected)
                || !d["items"].is_array()
            {
                return Err(format!(
                    "lib_save.definition must be a {expected} object with an items array"
                ));
            }
        } else if !board
            || !arg["footprint_id"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty())
        {
            return Err("lib_save.footprint_id takes the footprint UUID from a board find".into());
        }
    }
    Ok(())
}

fn page(mut out: Value, arg: &Value, key: &str, rows: Vec<Value>) -> Value {
    let offset = arg["offset"].as_u64().unwrap_or(0) as usize;
    let limit = arg["limit"].as_u64().unwrap_or(ROWS as u64) as usize;
    let total = rows.len();
    let mut budget = FIND_CHARS;
    let page: Vec<Value> = rows
        .into_iter()
        .skip(offset)
        .take(limit)
        .take_while(|row| {
            let bytes = row.to_string().len();
            if budget != FIND_CHARS && bytes > budget {
                return false;
            }
            budget = budget.saturating_sub(bytes + 1);
            true
        })
        .collect();
    out["total"] = json!(total);
    out["offset"] = json!(offset);
    if offset + page.len() < total {
        out["next_offset"] = json!(offset + page.len());
    }
    out[key] = Value::Array(page);
    out
}

fn inspect(arg: &Value, board: bool, def: Value) -> Value {
    let items = || def["items"].as_array().into_iter().flatten();
    if board {
        let models: Vec<_> = items().filter_map(|it| it["filename"].as_str()).collect();
        let out = json!({"id":arg["id"],"kind":"footprint","units":"mm","models":models,
                         "description":text3(&def["description_field"])});
        let mut fp = json!({});
        fp["definition"] = def;
        let mut pads = pad_rows(&fp);
        for row in &mut pads {
            if let Some(fields) = row.as_object_mut() {
                for k in ["ref", "net", "pin", "id"] {
                    fields.remove(k);
                }
            }
        }
        page(out, arg, "pads", pads)
    } else {
        let pins =
            items()
                .filter_map(|child| {
                    let pin = &child["item"];
                    pin["@type"].as_str()?.ends_with(".SchematicPin").then(|| json!({
                "number":pin["number"],"name":pin["name"],"at":xy(&pin["position"]),
                "orientation":pin["orientation"],"electrical_type":pin["electrical_type"],
                "unit":child["unit"]["unit"].as_u64().unwrap_or(0),
                "body_style":child["body_style"]["style"].as_u64().unwrap_or(0)
            }))
                })
                .collect();
        page(
            json!({"id":arg["id"],"kind":"symbol","units":"mm",
             "unit_count":def["unit_count"],"footprint":text2(&def["footprint_field"]),
             "description":text2(&def["description_field"]),"filters":def["footprint_filters"]}),
            arg,
            "pins",
            pins,
        )
    }
}

async fn rpc(c: &dyn Call, command: &str, msg: Value) -> Result<Value, String> {
    c.call(command,msg).await.map_err(|e| {
        if ["unknown command", "no API schema", "AS_UNHANDLED", "AS_UNIMPLEMENTED"].iter().any(|s| e.contains(s)) {
            format!("{command} unavailable in this KiCad runtime. Check kicad_ipc describe or update the runtime. Native libraries also support offline lib_search/lib_inspect. {e}")
        } else { format!("{command}: {e}") }
    })
}

async fn get(
    c: &dyn Call,
    doc: &Value,
    board: bool,
    (nick, entry): (&str, &str),
) -> Result<Value, String> {
    let mut r = rpc(c,&format!("{C}GetItemsFromLibrary"),json!({
        "document":doc,"type":kind(board),"item_ids":[{"library_nickname":nick,"entry_name":entry}]
    })).await.map_err(|e| format!("{nick}:{entry}: {e}. Check lib_items for the exact entry name and reload_library if recently added."))?;
    let ty = if board {
        ".Footprint"
    } else {
        ".SchematicSymbol"
    };
    if !r["items"][0]["@type"]
        .as_str()
        .is_some_and(|s| s.ends_with(ty))
    {
        return Err(format!(
            "Expected {ty} for {nick}:{entry}. Check library type and load status."
        ));
    }
    Ok(r["items"][0].take())
}

pub(super) async fn run(
    c: &dyn Call,
    doc: &Value,
    board: bool,
    v: &str,
    arg: &Value,
) -> Result<Value, String> {
    validate(v, arg, board)?;
    match v {
        "lib_items" => {
            let nick = &arg["library"];
            let r = rpc(
                c,
                &format!("{C}GetLibraryItems"),
                json!({"type":kind(board),"nickname":[nick]}),
            )
            .await?;
            let query = arg["query"].as_str().unwrap_or("").to_lowercase();
            let mut names: Vec<_> = r["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|it| it["library_nickname"] == *nick)
                .filter_map(|it| it["entry_name"].as_str())
                .filter(|name| name.to_lowercase().contains(&query))
                .collect();
            names.sort_unstable();
            let ids = names
                .into_iter()
                .map(|s| json!(format!("{}:{s}", nick.as_str().unwrap())))
                .collect();
            let mut out = page(json!({"library":nick}), arg, "ids", ids);
            if out["total"] == 0 && r["items"].as_array().is_none_or(Vec::is_empty) {
                out["hint"] = json!("No loaded entries. Check lib_table nickname, plugin type and URI, then reload_library.");
            }
            Ok(out)
        }
        "lib_item" => Ok(inspect(
            arg,
            board,
            get(c, doc, board, split_id(arg, "id")?).await?,
        )),
        _ => save(c, doc, board, arg).await,
    }
}

async fn save(c: &dyn Call, doc: &Value, board: bool, arg: &Value) -> Result<Value, String> {
    let (nick, entry) = if arg.get("library").is_some() {
        (arg["library"].as_str().unwrap(), "")
    } else {
        split_id(arg, "id")?
    };
    // The board write-back API accepts a path too. Keep the high-level op unambiguously
    // nickname-based and never fall through to a global library of the same name.
    if nick.contains("${")
        || nick.to_ascii_lowercase().ends_with(".pretty")
        || nick != nick.trim()
        || entry != entry.trim()
    {
        return Err(
            "lib_save.id needs a registered nickname and an entry name without surrounding spaces"
                .into(),
        );
    }
    let table = rpc(
        c,
        &format!("{C}GetLibraryTable"),
        json!({"type":kind(board),"scope":"LTS_PROJECT"}),
    )
    .await?;
    if let Some(msg) = table["table"]["error_message"]
        .as_str()
        .filter(|s| !s.is_empty())
    {
        return Err(format!("Cannot use project library table: {msg}"));
    }
    let row = table["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["nickname"] == nick)
        .ok_or_else(|| {
            format!("No project library {nick}. Create or register it with lib_table first.")
        })?;
    if row["disabled"] == true || row["scope"] == "LTS_GLOBAL" {
        return Err(format!("Enable {nick} in the project library table first."));
    }
    let overwrite = arg["overwrite"].as_bool().unwrap_or(false);
    if arg.get("library").is_some() {
        let mut msg = arg.clone();
        msg["type"] = json!(kind(board));
        return author(c, "kiapi.backplane.ImportLibraryItems", msg).await;
    }
    if let Some(source) = arg.get("from") {
        let (src, old) = split_id(arg, "from")?;
        let mut msg = json!({"type":kind(board),"library":nick,"source_library":src,"names":[old],"overwrite":overwrite});
        if old != entry {
            msg["rename"] = json!({(old):entry});
        }
        let mut result = author(c, "kiapi.backplane.ImportLibraryItems", msg).await?;
        result["from"] = source.clone();
        return Ok(result);
    }
    if let Some(d) = arg.get("definition") {
        let mut definition = d.clone();
        definition["@type"] = json!(definition_type(board));
        definition["id"] = json!({"library_nickname":nick,"entry_name":entry});
        return author(
            c,
            "kiapi.backplane.SaveLibraryItems",
            json!({
                "type":kind(board),"library":nick,"items":[definition],"overwrite":overwrite
            }),
        )
        .await;
    }
    let result = rpc(
        c,
        "kiapi.backplane.SaveFootprintToLibrary",
        json!({
            "board":doc, "footprint_id":{"value":arg["footprint_id"]}, "library":nick, "name":entry,
            "overwrite":overwrite, "create_library_if_missing":false, "relink_board_footprint":false
        }),
    )
    .await?;
    if result["already_exists"] == true {
        return Err(format!(
            "{} already exists. Set overwrite:true only to replace that entry.",
            arg["id"]
        ));
    }
    if result["saved"] != true {
        return Err(format!(
            "KiCad did not confirm saving {}: {result}",
            arg["id"]
        ));
    }
    Ok(json!({"id":arg["id"],"saved":true,"file_path":result["file_path"]}))
}

fn definition_type(board: bool) -> &'static str {
    if board {
        "type.googleapis.com/kiapi.board.types.Footprint"
    } else {
        "type.googleapis.com/kiapi.schematic.types.SchematicSymbol"
    }
}

/// Success at the transport layer does not imply success for any item.
/// Preserve every status (including partial writes) and the plugin warnings.
async fn author(c: &dyn Call, ty: &str, msg: Value) -> Result<Value, String> {
    let dry = msg["dry_run"] == true;
    let expected = if dry { "LIS_WOULD_SAVE" } else { "LIS_SAVED" };
    let mut result = rpc(c, ty, msg).await?;
    let rows = result["items"]
        .as_array()
        .ok_or_else(|| format!("{ty} returned no item outcomes: {result}"))?;
    let (count, total) = (rows.iter().filter(|it| it["status"] == expected).count(), rows.len());
    if total == 0 || count != total {
        let hint = if rows.iter().any(|it| it["status"] == "LIS_EXISTS") {
            " Set overwrite:true only to replace existing entries."
        } else {
            ""
        };
        // what was not done comes first: a long answer may be cut at its end
        if let Some(rows) = result["items"].as_array_mut() {
            rows.sort_by_key(|it| it["status"] == expected);
        }
        return Err(format!(
            "{ty}: {count}/{total} {expected}.{hint} {result}"
        ));
    }
    result[if dry { "would_save" } else { "saved" }] = json!(count);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::super::Fut;
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Mock {
        replies: Mutex<VecDeque<Result<Value, String>>>,
        calls: Mutex<Vec<(String, Value)>>,
    }
    impl Mock {
        fn new(replies: Vec<Value>) -> Self {
            Self {
                replies: Mutex::new(replies.into_iter().map(Ok).collect()),
                ..Self::default()
            }
        }
    }
    impl Call for Mock {
        fn call<'a>(&'a self, ty: &'a str, msg: Value) -> Fut<'a> {
            self.calls.lock().unwrap().push((ty.to_owned(), msg));
            Box::pin(async {
                self.replies
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("unexpected IPC call")
            })
        }
    }
    #[tokio::test]
    async fn board_writeback_does_not_relink_or_overwrite() {
        let c = Mock::new(vec![
            json!({"rows":[{"nickname":"Local"}]}),
            json!({"already_exists":true}),
        ]);
        let err = run(
            &c,
            &json!({"type":"DOCTYPE_PCB"}),
            true,
            "lib_save",
            &json!({"id":"Local:Socket","footprint_id":"abc"}),
        )
        .await
        .unwrap_err();
        assert!(err.contains("overwrite:true"));
        let calls = c.calls.lock().unwrap();
        assert_eq!(calls[0].1["scope"], "LTS_PROJECT");
        assert_eq!(calls[1].0, "kiapi.backplane.SaveFootprintToLibrary");
        assert_eq!(calls[1].1["footprint_id"], json!({"value":"abc"}));
        assert_eq!(calls[1].1["relink_board_footprint"], false);
        assert_eq!(calls[1].1["overwrite"], false);
    }
    /// Some of the symbols asked for are refused: the call is an error that gives every one of them with its reason.
    #[tokio::test]
    async fn a_partly_refused_copy_is_an_error_that_names_each_refused_part() {
        let c = Mock::new(vec![
            json!({"rows":[{"nickname":"Local"}]}),
            json!({"items":[
                {"id":{"library_nickname":"Local","entry_name":"R"},"source_name":"R","status":"LIS_SAVED"},
                {"id":{"library_nickname":"Local","entry_name":"E"},"source_name":"E","status":"LIS_FAILED","message":"has an ellipse"},
                {"id":{"library_nickname":"Local","entry_name":"T"},"source_name":"T","status":"LIS_FAILED","message":"has a table"},
            ]}),
        ]);
        let err = run(&c, &Value::Null, false, "lib_import", &json!({"library":"Local","source_library":"Vendor","names":["R","E","T"]}))
            .await
            .unwrap_err();
        assert!(err.contains("1/3 LIS_SAVED"), "{err}");
        for (name, why) in [("E", "has an ellipse"), ("T", "has a table")] {
            let (name, why) = (err.find(&format!("\"source_name\":\"{name}\"")), err.find(why));
            assert!(name.is_some() && why.is_some() && name.max(why) < err.find("\"source_name\":\"R\""), "{err}");
        }
    }
    #[tokio::test]
    async fn missing_project_library_or_missing_rpc_stops_before_writing() {
        let c = Mock::new(vec![json!({})]);
        let err = run(
            &c,
            &Value::Null,
            true,
            "lib_save",
            &json!({"id":"Local:X","from":"Vendor:Y"}),
        )
        .await
        .unwrap_err();
        assert!(err.contains("lib_table"));
        c.replies
            .lock()
            .unwrap()
            .push_back(Err("AS_UNHANDLED".into()));
        let err = run(
            &c,
            &Value::Null,
            true,
            "lib_item",
            &json!({"id":"Vendor:Y"}),
        )
        .await
        .unwrap_err();
        assert!(err.contains("GetItemsFromLibrary") && err.contains("describe"));
    }

}
