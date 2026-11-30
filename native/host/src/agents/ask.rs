//! Provider-agnostic interactive user-input question primitives (`ask_user`, and native
//! question tools like Claude's `AskUserQuestion`, Antigravity's `ask_question`, and Codex's
//! `request_user_input`).
//!
//! Encodes structured choice cards (single-select, multi-select, option descriptions, and
//! optional free-text "Other" input) into `AskOpened.options` JSON while remaining backwards
//! compatible with legacy newline-separated `options` strings.
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// The provider-agnostic Backplane MCP tool name for structured user questions.
pub const TOOL: &str = "ask_user";

/// Whether a tool name (MCP or provider-native via `permission_prompt`) is a structured
/// interactive user question rather than a binary tool-execution approval.
pub fn is_question_tool(tool: &str) -> bool {
    matches!(tool, TOOL | "AskUserQuestion" | "ask_question" | "request_user_input")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionSpec {
    pub v: u8,
    #[serde(default)]
    pub multi: bool,
    #[serde(default = "default_true")]
    pub other: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub header: String,
    #[serde(default)]
    pub choices: Vec<Choice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<String>,
}

fn default_true() -> bool { true }

impl QuestionSpec {
    pub fn encode(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Parse a stored `AskOpened.options` string as a structured `QuestionSpec`.
/// Returns `None` for legacy newline-separated option strings or unrelated JSON payloads.
pub fn parse_stored(options: &str) -> Option<QuestionSpec> {
    let trimmed = options.trim_start();
    if !trimmed.starts_with('{') { return None }
    let spec: QuestionSpec = serde_json::from_str(trimmed).ok()?;
    (spec.v == 1).then_some(spec)
}

fn sv<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn bool_any(v: &Value, keys: &[&str], default: bool) -> bool {
    for k in keys {
        if let Some(b) = v.get(*k).and_then(Value::as_bool) {
            return b;
        }
    }
    default
}

fn parse_choices(v: Option<&Value>) -> Vec<Choice> {
    let Some(arr) = v.and_then(Value::as_array) else { return vec![] };
    let mut out = Vec::new();
    for item in arr {
        let (label, description) = if let Some(s) = item.as_str() {
            (s.trim().to_string(), String::new())
        } else if let Some(o) = item.as_object() {
            let l = o.get("label").and_then(Value::as_str)
                .or_else(|| o.get("title").and_then(Value::as_str))
                .or_else(|| o.get("value").and_then(Value::as_str))
                .unwrap_or("")
                .trim()
                .to_string();
            let d = o.get("description").and_then(Value::as_str)
                .or_else(|| o.get("detail").and_then(Value::as_str))
                .unwrap_or("")
                .trim()
                .to_string();
            (l, d)
        } else {
            continue;
        };
        if !label.is_empty() && !out.iter().any(|c: &Choice| c.label == label) {
            out.push(Choice { label, description });
        }
    }
    out
}

/// Parse an `ask_user` / `AskUserQuestion` / `ask_question` / `request_user_input` tool input
/// into `(detail_text, QuestionSpec)`.
pub fn parse_input(input: &Value) -> Result<(String, QuestionSpec), String> {
    if let Some(qs) = input.get("questions").and_then(Value::as_array) {
        if qs.is_empty() {
            return Err("questions must contain at least one question".into());
        }
        if qs.len() == 1 {
            let q = &qs[0];
            let text = sv(q, "question").trim().to_string();
            if text.is_empty() {
                return Err("question text must not be empty".into());
            }
            let header = sv(q, "header").trim().to_string();
            let multi = bool_any(q, &["multi_select", "multiSelect", "is_multi_select"], false)
                || bool_any(input, &["multi_select", "multiSelect", "is_multi_select"], false);
            let other = bool_any(q, &["allow_other", "allowOther", "isOther"], bool_any(input, &["allow_other", "allowOther", "isOther"], true));
            let choices = parse_choices(q.get("options"));
            let spec = QuestionSpec {
                v: 1,
                multi: multi && !choices.is_empty(),
                other: other || choices.is_empty(),
                header,
                choices,
                questions: vec![text.clone()],
            };
            return Ok((text, spec));
        }

        // Multiple questions in one ask: render a clean numbered prompt with an inline reply box.
        let mut lines = Vec::with_capacity(qs.len() + 1);
        let mut q_texts = Vec::with_capacity(qs.len());
        for q in qs {
            let text = sv(q, "question").trim();
            if text.is_empty() { continue }
            q_texts.push(text.to_string());
            let cs = parse_choices(q.get("options"));
            let labels: Vec<&str> = cs.iter().map(|c| c.label.as_str()).collect();
            let descs: Vec<String> = cs.iter()
                .filter(|c| !c.description.is_empty())
                .map(|c| format!("{}: {}", c.label, c.description))
                .collect();
            let mut line = format!("{}. {}", q_texts.len(), text);
            if !labels.is_empty() {
                line.push_str(&format!(" ({})", labels.join(" / ")));
            }
            if !descs.is_empty() {
                line.push_str(&format!("\n   {}", descs.join("; ")));
            }
            lines.push(line);
        }
        if q_texts.is_empty() {
            return Err("questions must contain at least one non-empty question".into());
        }
        let header = sv(input, "header").trim().to_string();
        let detail = lines.join("\n");
        let spec = QuestionSpec {
            v: 1,
            multi: false,
            other: true,
            header,
            choices: vec![],
            questions: q_texts,
        };
        return Ok((detail, spec));
    }

    let text = sv(input, "question").trim().to_string();
    if text.is_empty() {
        return Err("provide `question` or `questions`".into());
    }
    let header = sv(input, "header").trim().to_string();
    let choices = parse_choices(input.get("options"));
    let multi = bool_any(input, &["multi_select", "multiSelect", "is_multi_select"], false) && !choices.is_empty();
    let other = bool_any(input, &["allow_other", "allowOther", "isOther"], true) || choices.is_empty();
    let spec = QuestionSpec {
        v: 1,
        multi,
        other,
        header,
        choices,
        questions: vec![text.clone()],
    };
    Ok((text, spec))
}

/// Hub setting key for in-progress multi-select toggles on an open ask.
pub fn sel_key(ask_id: &str) -> String { format!("ask.sel.{ask_id}") }

/// Parse a `toggle:<index>` action value.
pub fn sel_toggle(answer: &str) -> Option<usize> {
    answer.trim().strip_prefix("toggle:").and_then(|s| s.parse::<usize>().ok())
}

/// Parse stored comma-separated selected indices.
pub fn sel_indices(raw: &str) -> Vec<usize> {
    let mut out: Vec<usize> = raw.split(',').filter_map(|s| s.trim().parse::<usize>().ok()).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Flip one choice index in the stored comma-separated selected indices.
pub fn sel_flip(raw: &str, idx: usize) -> String {
    let mut out = sel_indices(raw);
    if let Some(pos) = out.iter().position(|&x| x == idx) {
        out.remove(pos);
    } else {
        out.push(idx);
        out.sort_unstable();
    }
    out.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",")
}

/// Build the final answer string when submitting a multi-select ask.
pub fn sel_submit_answer(choices: &[Choice], selected: &[usize], extra: &str) -> String {
    let mut parts: Vec<String> = choices.iter().enumerate()
        .filter(|(i, _)| selected.contains(i))
        .map(|(_, c)| c.label.clone())
        .collect();
    let extra = extra.trim();
    if !extra.is_empty() && !parts.iter().any(|p| p == extra) {
        parts.push(extra.to_string());
    }
    parts.join(", ")
}

/// Build the structured JSON tool result returned to an agent calling `ask_user`.
pub fn tool_result(spec: &QuestionSpec, answer: &str) -> Value {
    let trimmed = answer.trim();
    if trimmed.is_empty() {
        return json!({
            "answered": false,
            "dismissed": true,
            "answer": "",
            "selected": [],
            "answers": {}
        });
    }
    let selected: Vec<String> = if spec.multi {
        trimmed.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
    } else {
        vec![trimmed.to_string()]
    };
    let mut answers = Map::new();
    for q in &spec.questions {
        answers.insert(q.clone(), json!(trimmed));
    }
    json!({
        "answered": true,
        "dismissed": false,
        "answer": trimmed,
        "selected": selected,
        "answers": Value::Object(answers)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_single_question_with_descriptions_and_multi_select() {
        let input = json!({
            "question": "Which interfaces should the board expose?",
            "header": "Interfaces",
            "multi_select": true,
            "options": [
                {"label": "USB-C", "description": "Power + programming"},
                {"label": "SWD", "description": "10-pin Cortex debug"},
                "UART"
            ]
        });
        let (detail, spec) = parse_input(&input).unwrap();
        assert_eq!(detail, "Which interfaces should the board expose?");
        assert!(spec.multi && spec.other);
        assert_eq!(spec.header, "Interfaces");
        assert_eq!(spec.choices.len(), 3);
        assert_eq!(spec.choices[0].description, "Power + programming");
        assert_eq!(spec.choices[2], Choice { label: "UART".into(), description: String::new() });
        let roundtrip = parse_stored(&spec.encode()).unwrap();
        assert_eq!(roundtrip, spec);
    }

    #[test]
    fn parses_claude_antigravity_and_codex_question_shapes() {
        // Claude AskUserQuestion
        let claude = json!({"questions":[{"question":"Which regulator?","header":"Power","multiSelect":false,"options":[{"label":"Buck","description":"High efficiency"},{"label":"LDO","description":"Low noise"}]}]});
        let (d, s) = parse_input(&claude).unwrap();
        assert_eq!(d, "Which regulator?");
        assert_eq!(s.header, "Power");
        assert!(!s.multi);
        assert_eq!(s.choices.len(), 2);

        // Antigravity ask_question
        let agy = json!({"questions":[{"question":"Pick targets","options":["Linux","macOS"],"is_multi_select":true}]});
        let (d, s) = parse_input(&agy).unwrap();
        assert_eq!(d, "Pick targets");
        assert!(s.multi);
        assert_eq!(s.choices.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), ["Linux", "macOS"]);

        // Codex request_user_input
        let codex = json!({"questions":[{"id":"q1","header":"Board","question":"Layer count?","options":[{"label":"2-layer"},{"label":"4-layer"}],"isOther":true}]});
        let (d, s) = parse_input(&codex).unwrap();
        assert_eq!(d, "Layer count?");
        assert_eq!(s.header, "Board");
        assert!(s.other);
        assert_eq!(s.choices.len(), 2);
    }

    #[test]
    fn parses_multiple_questions_into_numbered_prompt() {
        let input = json!({"questions":[
            {"question":"Supply voltage?","options":[{"label":"3.3V"},{"label":"5V"}]},
            {"question":"Enclosure material?"}
        ]});
        let (detail, spec) = parse_input(&input).unwrap();
        assert!(detail.contains("1. Supply voltage? (3.3V / 5V)"));
        assert!(detail.contains("2. Enclosure material?"));
        assert!(spec.other && !spec.multi && spec.choices.is_empty());
        assert_eq!(spec.questions, ["Supply voltage?", "Enclosure material?"]);
    }

    #[test]
    fn legacy_plain_options_return_none_from_parse_stored() {
        assert!(parse_stored("").is_none());
        assert!(parse_stored("USB-C\nMicro").is_none());
        assert!(parse_stored(r#"{"items":[]}"#).is_none());
    }

    #[test]
    fn multi_select_toggle_and_submit_roundtrip() {
        let choices = vec![
            Choice { label: "USB-C".into(), description: String::new() },
            Choice { label: "SWD".into(), description: String::new() },
            Choice { label: "CAN".into(), description: String::new() },
        ];
        let s = sel_flip("", 2);
        assert_eq!(s, "2");
        let s = sel_flip(&s, 0);
        assert_eq!(s, "0,2");
        assert_eq!(sel_submit_answer(&choices, &sel_indices(&s), ""), "USB-C, CAN");
        assert_eq!(sel_submit_answer(&choices, &sel_indices(&s), "I2C"), "USB-C, CAN, I2C");
        let s = sel_flip(&s, 0);
        assert_eq!(s, "2");
        assert_eq!(sel_toggle("toggle:1"), Some(1));
        assert_eq!(sel_toggle("submit"), None);
    }

    #[test]
    fn tool_result_shapes_answered_and_dismissed() {
        let (_, spec) = parse_input(&json!({"question":"Pick?","multi_select":true,"options":["A","B"]})).unwrap();
        let r = tool_result(&spec, "A, B");
        assert_eq!(r["answered"], true);
        assert_eq!(r["dismissed"], false);
        assert_eq!(r["selected"], json!(["A", "B"]));
        assert_eq!(r["answers"]["Pick?"], "A, B");

        let d = tool_result(&spec, "   ");
        assert_eq!(d["answered"], false);
        assert_eq!(d["dismissed"], true);
        assert_eq!(d["selected"], json!([]));
    }
}
