//! Presentation only. Never authorize against the short list. Native lazy clients
//! retain the full catalog, as do unknown clients until their adapter is tested.
use serde_json::{json, Value};
use std::sync::LazyLock;

static SPEC: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("discovery.json")).expect("embedded discovery catalog")
});

pub fn compact(provider: &str) -> bool {
    matches!(provider, "pi" | "omp" | "grok" | "muse" | "opencode" | "deepseek")
}

pub const GUIDE: &str = "\nFor any unlisted Backplane tool, use tool_search with a keyword or its exact name (schema=true for full help), then tool_call with name and arguments. Other MCP servers keep their own tools.";

pub fn add(tools: &mut Vec<Value>) {
    if !tools.iter().any(|t| t["name"] == "harness_guide") {
        tools.push(super::harness_guide::tool_def());
    }
    tools.extend(SPEC["tools"].as_array().unwrap().iter().cloned());
}

// A separate parts server still advertises its own schemas. In that case
// defer two large tools and put the KiCad reference behind harness_guide.
pub fn initial(mut tools: Vec<Value>, kicad: bool, parts: bool) -> Vec<Value> {
    let core = if parts { "withParts" } else { "core" };
    tools.retain(|t| {
        SPEC[core].as_array().unwrap().contains(&t["name"])
            || matches!(name(t), "tool_search" | "tool_call" | "code_run" | "kicad_code") || super::neutron::owns(name(t))
    });
    super::harness_guide::shorten(&mut tools, kicad);
    if parts {
        for t in &mut tools {
            if let Some(help) = SPEC["partsHelp"].get(name(t)) {
                t["description"] = help.clone();
            }
        }
    }
    super::mcp::kicad_code::compact(&mut tools);
    tools
}

fn name(t: &Value) -> &str {
    t["name"].as_str().unwrap_or("")
}

// A provider can prompt for the wrapper before the hub checks thread visibility.
// Both checks resolve exactly one unqualified Backplane name and the same input.
pub(crate) fn call_target(a: &Value) -> Option<(&str, &Value)> {
    let n = name(a);
    (!matches!(n, "" | "tool_call" | "tool_search")
        && !n.starts_with("mcp__")
        && a["arguments"].is_object())
    .then_some((n, &a["arguments"]))
}

pub fn target<'a>(tools: &[Value], a: &'a Value) -> Option<&'a Value> {
    let (n, _) = call_target(a)?;
    tools.iter().any(|t| name(t) == n).then_some(a)
}

fn signature(t: &Value) -> Value {
    let schema = &t["inputSchema"];
    let props = schema["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, v)| {
            let required = schema["required"]
                .as_array()
                .is_some_and(|r| r.iter().any(|k| k.as_str() == Some(key.as_str())));
            format!(
                "{key}{}:{}",
                if required { "" } else { "?" },
                v["type"].as_str().unwrap_or("any")
            )
        })
        .collect::<Vec<_>>();
    let summary: String = t["description"]
        .as_str()
        .unwrap_or("")
        .chars()
        .take(140)
        .collect();
    json!({"name":name(t),"arguments":props,"summary":summary})
}

pub fn search(tools: &[Value], args: &Value) -> (bool, Value) {
    const PAGE: usize = 12;
    let Some(q) = args["query"].as_str().filter(|q| q.len() <= 256) else {
        return (
            false,
            json!({"error":"query must be a string of at most 256 bytes"}),
        );
    };
    let q = q
        .trim()
        .trim_start_matches("mcp__backplane__")
        .to_ascii_lowercase();
    if args["schema"] == true {
        return match tools.iter().find(|t| name(t) == q) {
            Some(t) => (true, t.clone()),
            None => (false, json!({"error":"unknown tool"})),
        };
    }
    let mut hits = Vec::new();
    for t in tools {
        let n = name(t);
        let score = if n == q {
            0
        } else if n.starts_with(&q) {
            1
        } else if n.contains(&q) {
            2
        } else {
            let desc = t["description"].as_str().unwrap_or("").to_ascii_lowercase();
            if !q
                .split_whitespace()
                .all(|w| n.contains(w) || desc.contains(w))
            {
                continue;
            }
            3
        };
        hits.push((score, n, t));
    }
    hits.sort_by_key(|&(score, n, _)| (score, n));
    let start = args["offset"]
        .as_u64()
        .unwrap_or_default()
        .min(hits.len() as u64) as usize;
    let end = (start + PAGE).min(hits.len());
    let page = hits[start..end]
        .iter()
        .map(|(_, _, t)| signature(t))
        .collect::<Vec<_>>();
    (
        true,
        json!({"matches": page, "nextOffset": (end < hits.len()).then_some(end)}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eager_clients_can_discover_every_omitted_schema_and_call_it() {
        for native in ["claude", "codex", "antigravity", "gemini", "unknown"] {
            assert!(!compact(native));
        }
        for provider in ["pi", "omp", "grok", "muse", "opencode", "deepseek"] {
            assert!(compact(provider));
        }
        let fixture: Value = serde_json::from_str(super::super::mcp::TOOLS_JSON).unwrap();
        let mut all = fixture["result"]["tools"].as_array().unwrap().clone();
        add(&mut all);
        for parts in [true, false] {
            let short = initial(all.clone(), true, parts);
            assert!(short.len() <= 17);
            assert!(short.iter().any(|t| name(t) == "tool_search"));
            assert!(short
                .iter()
                .any(|t| name(t) == "tool_call" && t["annotations"]["readOnlyHint"] != true));
            for t in &all {
                let n = name(t);
                if short.iter().any(|s| name(s) == n) {
                    continue;
                }
                assert_eq!(
                    search(&all, &json!({"query":n,"schema":true})),
                    (true, t.clone())
                );
                assert_eq!(search(&all, &json!({"query":n})).1["matches"][0]["name"], n);
                assert!(target(&all, &json!({"name":n,"arguments":{}})).is_some());
            }
            assert_eq!(search(&all, &json!({"query":""})).1["nextOffset"], 12);
            assert!(!search(&all, &json!({"query":"thread_","schema":true})).0);
        }
        for blocked in [
            "tool_call",
            "tool_search",
            "mcp__other__post",
            "hidden_example",
        ] {
            assert!(target(&all, &json!({"name":blocked,"arguments":{}})).is_none());
        }
    }
}
