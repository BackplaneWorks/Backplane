//! Read-only schema discovery and strict checks at the raw MCP boundary.
//! Never infer a registered handler from the presence of a protobuf type.
use super::{Schema, ANY, LIMIT};
use prost_reflect::{Kind, MessageDescriptor};
use serde_json::{json, Value};

fn kind_name(kind: Kind) -> String {
    match kind {
        Kind::Message(m) => m.full_name().into(),
        Kind::Enum(e) => e.full_name().into(),
        scalar => format!("{scalar:?}").to_ascii_lowercase(),
    }
}

fn fields(m: &MessageDescriptor) -> Value {
    let mut out = json!({});
    for f in m.fields() {
        let mut detail = json!({});
        let kind = match f.kind() {
            Kind::Message(entry) if f.is_map() => {
                detail["map_key"] = json!(kind_name(entry.map_entry_key_field().kind()));
                entry.map_entry_value_field().kind()
            }
            k => k,
        };
        if f.is_list() {
            detail["repeated"] = json!(true);
        }
        if let Some(o) = f.containing_oneof().filter(|o| !o.is_synthetic()) {
            detail["oneof"] = json!(o.name());
        }
        if let Kind::Enum(e) = &kind {
            detail["values"] = json!(e.values().map(|v| v.name().to_owned()).collect::<Vec<_>>());
        }
        detail["type"] = json!(kind_name(kind));
        out[f.name()] = detail;
    }
    out
}

// Proto identifiers are ASCII. Only compare plausible typos, with a small
// bounded row even for an arbitrarily long query from a client.
fn typo_distance(query: &str, full: &str) -> Option<usize> {
    let short = full.rsplit('.').next()?;
    if !(3..=80).contains(&query.len()) || query.len().abs_diff(short.len()) > 3 {
        return None;
    }
    let mut row: Vec<_> = (0..=query.len()).collect();
    for b in short.bytes() {
        let mut prev = row[0];
        row[0] += 1;
        for (i, a) in query.bytes().enumerate() {
            let old = row[i + 1];
            row[i + 1] = (prev + usize::from(!a.eq_ignore_ascii_case(&b))).min(1 + old.min(row[i]));
            prev = old;
        }
    }
    let d = row[query.len()];
    (d <= 3).then_some(d)
}

impl Schema {
    /// Exact short or qualified name, otherwise a substring search. A blank query
    /// indexes packages, so even large descriptor sets can be explored incrementally.
    pub fn describe(&self, query: &str) -> Value {
        let q = query.trim().trim_start_matches('.').to_ascii_lowercase();
        let mut out = json!({
            "schema": if self.full {"runtime"} else {"limited built-in (runtime descriptor unavailable)"},
            "hint":"Use describe with a full type for fields or enum values. Check kicad_ipc_status for runtime support. Descriptors include replies and data types too."
        });
        let mut names: Vec<_> = self
            .pool
            .all_messages()
            .filter(|m| !m.is_map_entry())
            .map(|m| m.full_name().to_owned())
            .chain(self.pool.all_enums().map(|e| e.full_name().to_owned()))
            .collect();
        names.sort_unstable();
        if q.is_empty() || q == "*" {
            let mut packages = std::collections::BTreeMap::new();
            for n in &names {
                *packages
                    .entry(n.rsplit_once('.').map_or("", |(p, _)| p).to_owned())
                    .or_insert(0usize) += 1;
            }
            out["groups"] = json!(packages);
            out["examples"] = json!([{"describe":"stackup"},{"describe":"GetItems"},{"describe":"kiapi.board.commands."}]);
            if q.is_empty() {
                return out;
            }
        }
        let exact: Vec<_> = names
            .iter()
            .filter(|n| {
                n.eq_ignore_ascii_case(&q)
                    || n.rsplit('.')
                        .next()
                        .is_some_and(|s| s.eq_ignore_ascii_case(&q))
            })
            .collect();
        if let [name] = exact.as_slice() {
            out["type"] = json!(name);
            if let Some(m) = self.pool.get_message_by_name(name) {
                out["fields"] = fields(&m);
                out["encoding"] = json!("Use the exact field names shown. Repeated fields take arrays, map_key denotes an object, oneof permits one member. Any takes @type plus its fields. Use $doc and $project with a board or schematic path.");
                // KiCad uses both GetFooResponse and FooResponse. These
                // are related descriptors, not a service-method declaration.
                for prefix in ["", "Get", "Set", "Update"] {
                    if let Some(stem) = m.name().strip_prefix(prefix) {
                        let response = format!("{}.{}Response", m.package_name(), stem);
                        if self.has_own(&response) {
                            out["related_type"] = json!(response);
                            break;
                        }
                    }
                }
            } else if let Some(e) = self.pool.get_enum_by_name(name) {
                let mut values = json!({});
                for v in e.values() {
                    values[v.name()] = json!(v.number());
                }
                out["values"] = values;
            }
        } else {
            let matches: Vec<_> = if exact.is_empty() {
                names
                    .iter()
                    .filter(|n| q == "*" || n.to_ascii_lowercase().contains(&q))
                    .collect()
            } else {
                exact
            };
            out["total"] = json!(matches.len());
            out["matches"] = json!(matches.iter().take(100).collect::<Vec<_>>());
            if matches.is_empty() {
                let mut near: Vec<_> = names
                    .iter()
                    .filter_map(|n| typo_distance(&q, n).map(|d| (d, n)))
                    .collect();
                near.sort_unstable();
                out["suggestions"] =
                    json!(near.into_iter().take(5).map(|(_, n)| n).collect::<Vec<_>>());
            }
            if matches.len() > 100 {
                out["narrow"] = json!("First 100 shown. Search a longer substring or full name.");
            }
        }
        out
    }

    /// Resolve additions to the API without waiting for full_type's shorthand table.
    pub fn raw_type(&self, name: &str) -> Result<String, Value> {
        let name = name.trim_start_matches('.');
        if self.has_own(name) || (self.message(name).is_some() && self.knows(name)) {
            return Ok(name.into());
        }
        let mut found = self
            .pool
            .all_messages()
            .filter(|m| m.name() == name && !m.is_map_entry());
        if let Some(m) = found.next() {
            if found.next().is_none() {
                return Ok(m.full_name().into());
            }
        }
        let mut report = self.describe(name.rsplit('.').next().unwrap_or(name));
        report["error"] = json!(format!(
            "Unknown or ambiguous KiCad IPC message {name:?}. Use the full type from describe."
        ));
        Err(report)
    }

    pub fn check_raw(&self, name: &str, value: &Value) -> Result<(), Value> {
        let ty = self.raw_type(name)?;
        let Some(m) = self.message(&ty) else {
            return Err(json!({"error":"Missing message descriptor","describe":ty}));
        };
        check_message(&m, value, "message", 0, false)
    }
}

fn check_message(
    m: &MessageDescriptor,
    value: &Value,
    path: &str,
    depth: usize,
    packed: bool,
) -> Result<(), Value> {
    let error = |why: String| json!({"error":format!("{path}: {why}"),"type":m.full_name(),"fields":fields(m)});
    if depth > LIMIT {
        return Err(error("max depth exceeded".into()));
    }
    let Some(object) = value.as_object() else {
        return Err(error("expected object".into()));
    };
    if m.full_name() == ANY && !packed {
        if let Some(url) = object.get("@type") {
            let name = url
                .as_str()
                .unwrap_or("")
                .rsplit('/')
                .next()
                .unwrap_or("")
                .trim_start_matches('.');
            let Some(inner) = m.parent_pool().get_message_by_name(name) else {
                return Err(error(format!(
                    "unknown @type {name:?}. Describe the item name for its full type."
                )));
            };
            return check_message(&inner, value, path, depth + 1, true);
        }
    }
    for (key, v) in object {
        if packed && key == "@type" {
            continue;
        }
        let Some(f) = m.get_field_by_name(key) else {
            return Err(error(format!(
                "unknown field {key:?}. Use exact proto field names."
            )));
        };
        if v.is_null() {
            continue;
        }
        let check = |kind: Kind, x: &Value, p: String| match kind {
            Kind::Message(inner) if !(x == "$doc" || x == "$project") => {
                check_message(&inner, x, &p, depth + 1, false)
            }
            Kind::Enum(e)
                if !x.as_str().is_some_and(|s| e.get_value_by_name(s).is_some())
                    && !x.as_i64().is_some_and(|n| i32::try_from(n).is_ok()) =>
            {
                Err(
                    json!({"error":format!("{p}: invalid {} value {x}",e.full_name()),"type":e.full_name(),
                    "values":e.values().map(|v|v.name().to_owned()).collect::<Vec<_>>()}),
                )
            }
            _ => Ok(()),
        };
        if f.is_list() {
            let Some(xs) = v.as_array() else {
                return Err(error(format!("{key} expects an array")));
            };
            for (i, x) in xs.iter().enumerate() {
                check(f.kind(), x, format!("{path}.{key}[{i}]"))?;
            }
        } else if f.is_map() {
            let Some(xs) = v.as_object() else {
                return Err(error(format!("{key} expects an object")));
            };
            if let Kind::Message(entry) = f.kind() {
                for (k, x) in xs {
                    check(
                        entry.map_entry_value_field().kind(),
                        x,
                        format!("{path}.{key}.{k}"),
                    )?;
                }
            }
        } else {
            check(f.kind(), v, format!("{path}.{key}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{builtin, from_bytes};
    use serde_json::json;

    #[test]
    fn discovery_distinguishes_types_from_capabilities() {
        let s = builtin();
        assert!(s.describe("")["schema"]
            .as_str()
            .unwrap()
            .contains("limited"));
        assert_eq!(
            s.raw_type("GetOpenDocumnts").unwrap_err()["suggestions"][0],
            "kiapi.common.commands.GetOpenDocuments"
        );
        let d = s.describe("getopendocuments");
        assert_eq!(d["type"], "kiapi.common.commands.GetOpenDocuments");
        assert_eq!(
            d["fields"]["type"]["type"],
            "kiapi.common.types.DocumentType"
        );
        assert_eq!(s.describe("DocumentType")["values"]["DOCTYPE_PCB"], 3);
        assert_eq!(
            s.describe("DocumentSpecifier")["fields"]["sheet_path"]["oneof"],
            "identifier"
        );
        assert_eq!(s.describe("SheetPath")["fields"]["path"]["repeated"], true);
        assert_eq!(s.describe("Stackup")["total"], 0);
        assert!(
            s.raw_type("RunAct").unwrap_err()["matches"]
                .as_array()
                .unwrap()
                .len()
                >= 2
        );
    }

    #[test]
    fn raw_validation_rejects_ignored_values_and_accepts_placeholders() {
        let s = builtin();
        let e = s
            .check_raw("GetOpenDocuments", &json!({"type":"PCB"}))
            .unwrap_err();
        assert!(e["values"]
            .as_array()
            .unwrap()
            .contains(&json!("DOCTYPE_PCB")));
        let e = s
            .check_raw(
                "SaveDocument",
                &json!({"document":{"boardFilename":"demo"}}),
            )
            .unwrap_err();
        assert_eq!(e["fields"]["board_filename"]["type"], "string");
        s.check_raw("SaveDocument", &json!({"document":"$doc"}))
            .unwrap();
        s.check_raw("GetOpenDocuments", &json!({"type":"DOCTYPE_PCB"}))
            .unwrap();
    }

    #[test]
    fn dynamic_names_and_nested_any() {
        let s = from_bytes(include_bytes!(
            "../../../../../../test/fixtures/kipc/api.desc"
        ))
        .unwrap();
        assert_eq!(s.raw_type("Track").unwrap(), "kiapi.board.commands.Track");
        assert_eq!(s.describe("Track")["fields"]["width"]["type"], "int64");
        let mut msg = json!({"items":[{"@type":"type.googleapis.com/kiapi.board.commands.Track","width":42}]});
        s.check_raw("GetItemsResponse", &msg).unwrap();
        msg["items"][0]["bad"] = json!(0);
        let e = s.check_raw("GetItemsResponse", &msg).unwrap_err();
        assert!(e["error"].as_str().unwrap().contains("items[0]"));
        assert!(e["fields"]["width"].is_object());
        msg["items"][0]["@type"] = json!("Unknown");
        assert!(s.check_raw("GetItemsResponse", &msg).unwrap_err()["error"]
            .as_str()
            .unwrap()
            .contains("unknown @type"));
    }

    #[test]
    fn runtime_board_discovery() {
        let Ok(file) = std::env::var("BACKPLANE_TEST_API_DESC") else {
            eprintln!("SKIPPED runtime_board_discovery: set BACKPLANE_TEST_API_DESC");
            return;
        };
        let s = from_bytes(&std::fs::read(file).unwrap()).unwrap();
        let name = s.raw_type("GetBoardStackup").unwrap();
        assert_eq!(name, "kiapi.board.commands.GetBoardStackup");
        assert_eq!(
            s.describe(&name)["fields"]["board"]["type"],
            "kiapi.common.types.DocumentSpecifier"
        );
        assert_eq!(
            s.describe(&name)["related_type"],
            "kiapi.board.commands.BoardStackupResponse"
        );
        s.check_raw(&name, &json!({"board":"$doc"})).unwrap();
        assert!(s.check_raw(&name, &json!({"document":"$doc"})).is_err());
        assert!(s.describe("stackup")["matches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == &name));
    }
}
