//! Grok's ACP (Agent Client Protocol: JSON-RPC over stdio), one process per turn: initialize, session/new (or session/load), session/prompt.
//! A port of src/core/acp. What the agent says is reported as Codex shapes (thread.started, item.completed, item.delta, tool.done,
//! turn.completed, turn.failed), which `Cx::codex_line` turns into events. Shared with opencode.rs and, for `update` and the permission
//! pieces, agy.rs. A permission request that goes to the person is the shape `{"type":"bp.ask","request":"<raw request line>"}`.
use serde_json::{json, Map, Value};

/// AcpTurn: what a turn needs.
#[derive(Clone, Debug, Default)]
pub struct AcpTurn { pub cwd: String, pub mcp: String, pub prompt: String, pub text: String, pub session: String, pub ask: bool, /** the full mcpServers (mcpx gen::acp); null: Backplane's own only */ pub servers: Value,
    /** the thread's model, set on the session before the prompt ("": the agent's own); grok's only, opencode sets its own */ pub model: String }
impl AcpTurn { pub fn servers(&self) -> Value { if self.servers.is_array() { self.servers.clone() } else { mcp(&self.mcp) } } }

/// Acp: the session id once known, the reply text so far, whether the turn ended, the tool calls currently active ("\n<id>\n" each),
/// completed tool-call ids ("\n<id>\n" each, cleared if a new `tool_call` reuses an id), pending tool calls waiting for `tool_call_update`,
/// and permission hints keyed by `toolCallId` (merged only when a matching `tool_call` / `tool_call_update` arrives; never flushed on their own).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Acp {
    pub sid: String, pub buf: String, pub done: bool, pub seen: String,
    pub finished_tools: String, pub pending_tools: Vec<(String, Value)>, pub perm_hints: Vec<(String, Value)>,
}
impl Acp {
    pub fn new() -> Acp { Acp::default() }
    pub fn open_now(&self) -> bool { !self.sid.is_empty() }
    pub fn is_seen(&self, id: &str) -> bool { !id.is_empty() && self.seen.contains(&mark(id)) }
    pub fn mark_seen(&mut self, id: &str) { if !id.is_empty() && !self.is_seen(id) { self.seen.push_str(&mark(id)); } }
    pub fn note_permission(&mut self, tc: &Value) { note_permission_hint(&self.seen, &mut self.pending_tools, &mut self.perm_hints, tc); }
    pub fn flush_pending(&mut self, cwd: &str) -> Vec<Value> { flush_pending_from(&mut self.seen, &mut self.pending_tools, cwd).0 }
}
fn mark(id: &str) -> String { format!("\n{id}\n") }
fn seen_has(seen: &str, id: &str) -> bool { !id.is_empty() && seen.contains(&mark(id)) }
fn seen_add(seen: &mut String, id: &str) { if !id.is_empty() && !seen_has(seen, id) { seen.push_str(&mark(id)); } }
fn seen_del(seen: &mut String, id: &str) { if !id.is_empty() && seen_has(seen, id) { *seen = seen.replace(&mark(id), ""); } }

pub fn note_permission_hint(seen: &str, pending: &mut Vec<(String, Value)>, perm_hints: &mut Vec<(String, Value)>, tc: &Value) {
    let id = s(tc, "toolCallId");
    if id.is_empty() || seen_has(seen, id) { return }
    if let Some((_, existing)) = pending.iter_mut().find(|(k, _)| k == id) {
        merge_tool_call(existing, tc);
    } else if let Some((_, existing)) = perm_hints.iter_mut().find(|(k, _)| k == id) {
        merge_tool_call(existing, tc);
    } else {
        perm_hints.push((id.to_string(), tc.clone()));
    }
}

pub fn flush_pending_from(seen: &mut String, pending: &mut Vec<(String, Value)>, cwd: &str) -> (Vec<Value>, Vec<String>) {
    let items = std::mem::take(pending);
    let mut out = Vec::with_capacity(items.len());
    let mut ids = Vec::with_capacity(items.len());
    for (id, tc) in items {
        if seen_has(seen, &id) { continue }
        seen_add(seen, &id);
        let sum = tool_summary(&tc, cwd);
        out.push(event("item.completed", json!({"item":{"type":"command_execution","id":id,"command":sum.text}})));
        if !id.is_empty() { ids.push(id); }
    }
    (out, ids)
}

/// AcpOut: lines to write, shapes to report (permission asks are `bp.ask` shapes).
#[derive(Debug, Default, PartialEq)]
pub struct Out { pub send: Vec<String>, pub shapes: Vec<Value> }

pub fn s<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
/// Acp.or / get_str: a present string field wins even when empty; the default only when the field is missing or not a string.
pub fn gs<'a>(v: &'a Value, k: &str, d: &'a str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or(d) }
pub fn or(a: &str, b: &str) -> String { if a.is_empty() { b.into() } else { a.into() } }

/// Acp.rpc
pub fn rpc(id: u64, method: &str, params: Value) -> String { json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string() }
/// Acp.event: `{"type":ty, ...kvs}`
pub fn event(ty: &str, kvs: Value) -> Value { let mut m = Map::new(); m.insert("type".into(), json!(ty)); if let Value::Object(o) = kvs { for (k, v) in o { m.insert(k, v); } } Value::Object(m) }
/// Acp.init: the first line of every turn.
pub fn init() -> String { rpc(1, "initialize", json!({"protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false}})) }
/// Acp.mcp
pub fn mcp(url: &str) -> Value { json!([{"type":"http","name":"backplane","url":url,"headers":[]}]) }
/// Acp.open: session/new, or session/load for the thread's own session.
pub fn open(t: &AcpTurn) -> String {
    if t.session.is_empty() { rpc(2, "session/new", json!({"cwd":t.cwd,"mcpServers":t.servers()})) }
    else { rpc(2, "session/load", json!({"sessionId":t.session,"cwd":t.cwd,"mcpServers":t.servers()})) }
}
fn say_rpc(sid: &str, text: &str) -> String { rpc(3, "session/prompt", json!({"sessionId":sid,"prompt":[{"type":"text","text":text}]})) }
/// Acp.say.k: a new session gets Backplane's instructions first.
pub fn say(fresh: bool, t: &AcpTurn, sid: &str) -> String {
    if fresh { say_rpc(sid, &format!("<backplane_instructions>\n{}\n</backplane_instructions>\n\n{}", t.prompt, t.text)) } else { say_rpc(sid, &t.text) }
}
pub fn failed(msg: &str) -> Value { event("turn.failed", json!({"message":msg})) }
/// Acp.hint: a sign-in problem says how to fix it.
pub fn hint(msg: &str) -> String { let l = msg.to_lowercase(); if l.contains("auth") || l.contains("login") { format!("{msg} (sign in once with `grok login`)") } else { msg.into() } }
/// Acp.error
pub fn error(o: &Value, default: &str) -> String { o.get("error").and_then(|e| e.get("message")).and_then(Value::as_str).unwrap_or(default).to_string() }
pub fn fail_in(a: &mut Acp, msg: &str, cwd: &str) -> Out {
    a.done = true;
    let mut shapes = a.flush_pending(cwd);
    shapes.push(failed(&hint(msg)));
    Out { send: vec![], shapes }
}

/// Acp.finished: any pending tool calls, the reply, then the turn's end.
#[cfg(test)]
pub fn finished_in(a: &mut Acp, cwd: &str) -> Vec<Value> { finished_with_in(a, &Value::Null, cwd) }
pub fn finished_with_in(a: &mut Acp, r: &Value, cwd: &str) -> Vec<Value> {
    a.done = true;
    let mut v = a.flush_pending(cwd);
    if !a.buf.is_empty() { v.push(event("item.completed", json!({"item":{"type":"agent_message","text":a.buf}}))) }
    prompt_end(&mut v, r, "The agent refused this request."); v
}
/// Acp.usage: what a prompt's answer says the turn used (ACP's `usage`, or grok's under `_meta`, with the model that ran it), this turn's own
/// (`turn: true`) in Codex's shape; None when it says nothing. Input counts what was read from the cache (grok: 23334 in, 1664 of them cached).
pub fn usage(r: &Value) -> Option<Value> {
    let m = r.get("_meta");
    let u = r.get("usage").filter(|u| u.is_object()).or_else(|| m.and_then(|m| m.get("usage")).filter(|u| u.is_object()))?;
    let g = |ks: &[&str]| ks.iter().find_map(|k| u.get(*k).and_then(Value::as_u64));
    let out = g(&["outputTokens"])?;
    let model = m.and_then(|m| m.get("modelId")).and_then(Value::as_str).unwrap_or("");
    Some(json!({"input_tokens":g(&["inputTokens"]).unwrap_or(0),"cached_input_tokens":g(&["cachedReadTokens"]).unwrap_or(0),"cache_write_input_tokens":g(&["cachedWriteTokens", "cacheCreationTokens"]).unwrap_or(0),
        "output_tokens":out,"reasoning_output_tokens":g(&["thoughtTokens", "reasoningTokens"]).unwrap_or(0),"turn":true,"model":model}))
}
/// Acp.finished with the prompt's answer: its usage rides on the terminal event (2026-11-15: grok and opencode threads recorded none).
pub fn finished_with(a: &mut Acp, r: &Value) -> Vec<Value> { finished_with_in(a, r, "") }
pub(super) fn prompt_end(v: &mut Vec<Value>, r: &Value, refusal: &str) {
    let mut end = match s(r, "stopReason") {
        "refusal" => failed(refusal),
        "cancelled" => failed("The agent cancelled this turn."),
        reason => {
            // A failed end can retry the original request after a transport warning.
            let notice = match reason {
                "max_turn_requests" => Some("The agent reached its request limit for this turn."),
                "max_tokens" => Some("The reply reached the model's output limit."),
                _ => None,
            };
            if let Some(msg) = notice { v.push(event("notice", json!({"message":msg}))) }
            event("turn.completed", json!({}))
        }
    };
    if let Some(u) = usage(r) { end["usage"] = u }
    v.push(end)
}
/// Acp.set_model: ACP's session/set_model (id 5).
pub fn set_model(sid: &str, model: &str) -> String { rpc(5, "session/set_model", json!({"sessionId":sid,"modelId":model})) }
/// Acp.opened: the session is open: the prompt, and the thread's session known.
pub fn opened(a: &mut Acp, t: &AcpTurn, sid: &str) -> Out {
    a.sid = sid.into();
    // grok 1.0.77 ignores `-m` (a session opens on its default, a loaded one on its own): the thread's model is set on the session, the prompt once it is taken
    let first = if t.model.is_empty() { say(t.session.is_empty(), t, sid) } else { set_model(sid, &t.model) };
    Out { send: vec![first], shapes: vec![event("thread.started", json!({"thread_id":sid}))] }
}
/// Acp.plan: an ACP plan's entries as todo items.
pub fn plan(es: &Value) -> Value { Value::Array(es.as_array().map(|a| a.iter().map(|e| json!({"text":s(e, "content"), "status": e.get("status").and_then(Value::as_str).unwrap_or("pending")})).collect()).unwrap_or_default()) }

/// Normalizes line endings and strips control characters (ESC, NUL, BEL, etc.) from a command string while keeping `\n` and `\t`.
pub fn sanitize_command(raw: &str) -> String {
    let norm = raw.replace("\r\n", "\n").replace('\r', "\n");
    let clean: String = norm.chars().filter(|&c| c == '\n' || c == '\t' || !c.is_control()).collect();
    clean.trim().to_string()
}

/// Whether `name` is a shell/command-execution tool name or ACP `execute` alias.
pub fn is_shell_name(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "execute" | "exec" | "shell" | "shell execute" | "shell_execute" | "shellexecute" | "shell-execute"
            | "bash" | "sh" | "zsh" | "fish" | "ksh" | "dash" | "pwsh" | "powershell" | "cmd"
            | "terminal" | "run_command" | "run command" | "run_shell_command" | "run_terminal_cmd" | "run terminal cmd"
            | "run" | "command" | "execute_command" | "execute command" | "exec_command"
            | "execute_shell" | "execute shell" | "execute_shell_command" | "shell_command" | "shell_cmd"
            | "bash_command" | "terminal_command" | "exec_shell"
    )
}

/// Whether `label` is a generic ACP tool kind or placeholder name that carries no arguments/command of its own.
pub fn is_generic_label(label: &str) -> bool {
    let low = label.trim().to_ascii_lowercase();
    is_shell_name(&low) || matches!(
        low.as_str(),
        "" | "read" | "edit" | "write" | "delete" | "move" | "search" | "think" | "fetch" | "other" | "tool"
    )
}

fn is_shell_bin(bin: &str) -> bool {
    let base = bin.rsplit(['/', '\\']).next().unwrap_or(bin).trim();
    let base = base.strip_suffix(".exe").or_else(|| base.strip_suffix(".EXE")).unwrap_or(base);
    matches!(base.to_ascii_lowercase().as_str(), "sh" | "bash" | "zsh" | "fish" | "ksh" | "dash" | "pwsh" | "powershell" | "cmd")
}

fn is_shell_dash_c(flag: &str) -> bool {
    matches!(flag, "-c" | "-lc" | "-cl" | "/c" | "/C" | "-Command" | "-command")
}

fn shell_quote_arg(p: &str) -> String {
    if p.is_empty() { return "''".to_string() }
    if p.chars().any(|c| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '$' | '`' | '(' | ')' | '<' | '>' | '*' | '?' | '[' | ']' | '{' | '}' | '~' | '#' | '"' | '\'' | '\\' | '!')) {
        format!("'{}'", p.replace('\'', "'\\''"))
    } else {
        p.to_string()
    }
}

fn argv_parts(arr: &[Value]) -> Vec<String> {
    arr.iter().filter_map(|v| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }).collect()
}

fn argv_to_command(arr: &[Value]) -> Option<String> {
    let parts = argv_parts(arr);
    if parts.is_empty() { return None }
    if parts.len() == 3 && is_shell_bin(&parts[0]) && is_shell_dash_c(&parts[1]) {
        let inner = sanitize_command(&parts[2]);
        if !inner.is_empty() { return Some(inner) }
    }
    let joined = parts.iter().map(|p| shell_quote_arg(p)).collect::<Vec<_>>().join(" ");
    let clean = sanitize_command(&joined);
    if clean.is_empty() { None } else { Some(clean) }
}

fn value_command(v: &Value) -> Option<String> {
    match v {
        Value::String(t) => { let c = sanitize_command(t); (!c.is_empty()).then_some(c) }
        Value::Array(arr) => argv_to_command(arr),
        _ => None,
    }
}

fn join_base_and_args(base: &str, args_val: &Value) -> Option<String> {
    match args_val {
        Value::Array(arr) => {
            let parts = argv_parts(arr);
            if parts.is_empty() { return None }
            if parts.len() == 2 && is_shell_bin(base) && is_shell_dash_c(&parts[0]) {
                let inner = sanitize_command(&parts[1]);
                if !inner.is_empty() { return Some(inner) }
            }
            let tail = sanitize_command(&parts.iter().map(|p| shell_quote_arg(p)).collect::<Vec<_>>().join(" "));
            if tail.is_empty() { None }
            else if base == tail || base.ends_with(&format!(" {tail}")) { Some(base.to_string()) }
            else { Some(format!("{base} {tail}")) }
        }
        Value::String(t) => {
            let tail = sanitize_command(t);
            if tail.is_empty() { None }
            else if base == tail || base.ends_with(&format!(" {tail}")) { Some(base.to_string()) }
            else { Some(format!("{base} {tail}")) }
        }
        _ => None,
    }
}

/// Extracts a shell command string from a tool's input object, JSON-encoded string, or argv array.
/// Always checks `command`/`cmd`/`CommandLine`/`command_line` (and joins `args`/`argv` when present alongside `command`/`cmd`).
/// When `is_shell` is true (shell/execute tools), also checks `script`/`code`/`argv`/`args`, bare arrays, and plain string input.
pub fn extract_command(raw: &Value, is_shell: bool) -> Option<String> {
    if let Value::String(t) = raw {
        let trimmed = t.trim();
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                if parsed.is_object() || parsed.is_array() { return extract_command(&parsed, is_shell) }
            }
        }
        return if is_shell && !trimmed.is_empty() { Some(sanitize_command(trimmed)) } else { None };
    }
    if let Value::Array(arr) = raw {
        return if is_shell { argv_to_command(arr) } else { None };
    }
    let obj = raw.as_object()?;
    for k in ["command", "cmd", "CommandLine", "command_line"] {
        if let Some(v) = obj.get(k) {
            if let Some(base) = value_command(v) {
                if v.is_string() {
                    if let Some(args_v) = obj.get("args").or_else(|| obj.get("argv")) {
                        if let Some(joined) = join_base_and_args(&base, args_v) { return Some(joined) }
                    }
                }
                return Some(base);
            }
        }
    }
    if is_shell {
        for k in ["script", "code", "argv", "args"] {
            if let Some(v) = obj.get(k) {
                if let Some(c) = value_command(v) { return Some(c) }
            }
        }
    }
    None
}

fn parse_raw_input(u: &Value) -> Value {
    match u.get("rawInput") {
        Some(Value::Object(m)) => Value::Object(m.clone()),
        Some(Value::Array(a)) => Value::Array(a.clone()),
        Some(Value::String(t)) => {
            let trimmed = t.trim();
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                    if v.is_object() || v.is_array() { return v }
                }
            }
            if trimmed.is_empty() { Value::Null } else { Value::String(trimmed.to_string()) }
        }
        _ => Value::Null,
    }
}

/// Strips `mcp__<server>__` from MCP tool names to match `present/thread.rs::short`.
pub fn short_tool_name(k: &str) -> String {
    match k.strip_prefix("mcp__") {
        Some(r) => match r.find("__") {
            Some(i) if !r[i + 2..].is_empty() => {
                let (server, tool) = (&r[..i], &r[i + 2..]);
                if server == "pcbparts" { format!("parts_{}", tool.split_once('_').map_or(tool, |x| x.1)) } else { tool.to_string() }
            }
            _ => k.to_string(),
        },
        None => k.to_string(),
    }
}

fn meta_tool_name(u: &Value) -> &str {
    let Some(m) = u.get("_meta").and_then(Value::as_object) else { return "" };
    for v in [
        m.get("toolName"),
        m.get("claudeCode").and_then(|c| c.get("toolName")),
        m.get("mcp").and_then(|c| c.get("tool")),
    ] {
        if let Some(t) = v.and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()) {
            return t;
        }
    }
    ""
}

fn extract_target(u: &Value, raw: &Value, cwd: &str) -> String {
    if let Value::Object(obj) = raw {
        for k in ["filePath", "file_path", "path", "target_file", "TargetFile", "AbsolutePath", "DirectoryPath", "SearchPath", "directory", "dir", "file"] {
            if let Some(v) = obj.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) {
                return super::opencode::rel(cwd, v);
            }
        }
        for k in ["pattern", "url", "Url", "query", "Query", "keyword", "q", "description", "subject"] {
            if let Some(v) = obj.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) {
                return sanitize_command(v);
            }
        }
        let srv = obj.get("ServerName").and_then(Value::as_str).map(str::trim).unwrap_or("");
        let tname = obj.get("ToolName").or_else(|| obj.get("tool")).or_else(|| obj.get("name")).and_then(Value::as_str).map(str::trim).unwrap_or("");
        if !tname.is_empty() {
            return if srv.is_empty() { short_tool_name(tname) } else { format!("{srv}.{}", short_tool_name(tname)) };
        }
    }
    if let Some(loc) = u.get("locations").and_then(Value::as_array).and_then(|l| l.first()).and_then(|l| l.get("path")).and_then(Value::as_str).map(str::trim).filter(|p| !p.is_empty()) {
        return super::opencode::rel(cwd, loc);
    }
    String::new()
}

fn is_non_empty_json(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
        _ => true,
    }
}

fn compact_raw_input(raw: &Value) -> Option<String> {
    let Value::Object(obj) = raw else { return None };
    let mut kept = Map::new();
    for (k, v) in obj {
        if matches!(k.as_str(), "cwd" | "working_directory" | "workdir" | "workingDirectory") { continue }
        if is_non_empty_json(v) { kept.insert(k.clone(), v.clone()); }
    }
    if kept.is_empty() { return None }
    let s = Value::Object(kept).to_string();
    let clipped: String = s.chars().take(200).collect();
    Some(if s.chars().count() > 200 { format!("{clipped}…") } else { clipped })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolSummary {
    pub text: String,
    /// True when the payload carried actual arguments/command/target (not merely a title or tool name).
    pub has_input: bool,
    /// True when the tool title/name itself is non-generic (e.g. "List files", "Run ls", "grep").
    pub head_specific: bool,
}

/// Formats an ACP `tool_call` / `tool_call_update` payload into a [`ToolSummary`].
pub fn tool_summary(u: &Value, cwd: &str) -> ToolSummary {
    let raw = parse_raw_input(u);
    let title = s(u, "title").trim();
    let name = s(u, "name").trim();
    let meta = meta_tool_name(u);
    let kind = s(u, "kind").trim();

    let (head, head_specific) = if !title.is_empty() && !is_generic_label(title) {
        (short_tool_name(title), true)
    } else if !name.is_empty() && !is_generic_label(name) {
        (short_tool_name(name), true)
    } else if !meta.is_empty() && !is_generic_label(meta) {
        (short_tool_name(meta), true)
    } else {
        let fallback = [title, name, meta, kind, "tool"].into_iter().find(|x| !x.is_empty()).unwrap_or("tool");
        (short_tool_name(fallback), false)
    };

    let explicit_non_shell = (!name.is_empty() && !is_generic_label(name))
        || (!meta.is_empty() && !is_generic_label(meta))
        || title.starts_with("mcp__");
    let is_exec = kind.eq_ignore_ascii_case("execute")
        || is_shell_name(title)
        || is_shell_name(name)
        || is_shell_name(meta)
        || is_shell_name(&head);

    if let Some(cmd) = extract_command(&raw, is_exec && !explicit_non_shell) {
        let text = if !explicit_non_shell && (is_exec || !head_specific) { cmd } else { super::opencode::say_k(&head, &cmd) };
        return ToolSummary { text, has_input: true, head_specific };
    }

    let target = extract_target(u, &raw, cwd);
    if !target.is_empty() {
        return ToolSummary { text: super::opencode::say_k(&head, &target), has_input: true, head_specific };
    }

    if !head_specific {
        if let Some(compact) = compact_raw_input(&raw) {
            return ToolSummary { text: super::opencode::say_k(&head, &compact), has_input: true, head_specific };
        }
    }

    ToolSummary { text: head, has_input: false, head_specific }
}

/// Merges fields from a later ACP `tool_call_update` / `request_permission.toolCall` into an earlier pending `tool_call`.
pub fn merge_tool_call(base: &mut Value, patch: &Value) {
    let Some(po) = patch.as_object() else { return };
    if !base.is_object() { *base = Value::Object(Map::new()); }
    let bo = base.as_object_mut().unwrap();
    for k in ["toolCallId", "name", "kind", "status"] {
        if let Some(v) = po.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) {
            bo.insert(k.into(), json!(v));
        }
    }
    if let Some(new_t) = po.get("title").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) {
        let old_t = bo.get("title").and_then(Value::as_str).unwrap_or("").trim();
        if old_t.is_empty() || is_generic_label(old_t) || !is_generic_label(new_t) {
            bo.insert("title".into(), json!(new_t));
        }
    }
    if let Some(locs) = po.get("locations").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        bo.insert("locations".into(), Value::Array(locs.clone()));
    }
    if let Some(pm) = po.get("_meta").and_then(Value::as_object) {
        let bm = bo.entry("_meta").or_insert_with(|| Value::Object(Map::new()));
        if let Some(bm) = bm.as_object_mut() {
            for (k, v) in pm { bm.insert(k.clone(), v.clone()); }
        }
    }
    if let Some(pr) = po.get("rawInput") {
        let parsed_patch = parse_raw_input(patch);
        match parsed_patch {
            Value::Object(pm) if !pm.is_empty() => {
                let mut merged = match parse_raw_input(&Value::Object(bo.clone())) {
                    Value::Object(bm) => bm,
                    _ => Map::new(),
                };
                for (k, v) in pm {
                    if is_non_empty_json(&v) || !merged.contains_key(&k) { merged.insert(k, v); }
                }
                bo.insert("rawInput".into(), Value::Object(merged));
            }
            Value::Array(pa) if !pa.is_empty() => { bo.insert("rawInput".into(), Value::Array(pa)); }
            Value::String(ps) if !ps.is_empty() => { bo.insert("rawInput".into(), Value::String(ps)); }
            _ if pr.is_object() && !bo.contains_key("rawInput") => { bo.insert("rawInput".into(), pr.clone()); }
            _ => {}
        }
    }
}

pub fn has_tool_fields(u: &Value) -> bool {
    !s(u, "title").trim().is_empty()
        || !s(u, "name").trim().is_empty()
        || !s(u, "kind").trim().is_empty()
        || !meta_tool_name(u).is_empty()
        || u.get("locations").and_then(Value::as_array).is_some_and(|a| !a.is_empty())
        || is_non_empty_json(&parse_raw_input(u))
}

/// Shared ACP `tool_call` / `tool_call_update` state transition for Grok, OpenCode, and Antigravity ACP.
/// Returns `(emitted_shapes, Option<(tool_call_id, is_done)>)` so callers like `agy` can track `open_tools`.
/// - When `wait_for_update` is true (OpenCode), `tool_call` without substantive input is always held until its update.
/// - Otherwise, `tool_call` with `status == "pending"` or a generic/shell title without input is held until an update supplies input,
///   starts running with a specific title, completes, or the turn finishes.
pub fn step_tool(
    seen: &mut String,
    finished_tools: &mut String,
    pending: &mut Vec<(String, Value)>,
    perm_hints: &mut Vec<(String, Value)>,
    u: &Value,
    cwd: &str,
    is_update: bool,
    wait_for_update: bool,
) -> (Vec<Value>, Option<(String, bool)>) {
    let id = s(u, "toolCallId");
    let status = s(u, "status");
    let done = matches!(status, "completed" | "failed");

    if !is_update && !id.is_empty() {
        // A new `tool_call` can reopen a previously finished call ID.
        seen_del(finished_tools, id);
    }

    if !id.is_empty() && seen_has(seen, id) {
        return if done {
            seen_del(seen, id);
            seen_add(finished_tools, id);
            (vec![event("tool.done", json!({"id": id}))], Some((id.to_string(), true)))
        } else {
            (vec![], None)
        };
    }

    if is_update && !id.is_empty() && seen_has(finished_tools, id) {
        // Ignore repeated updates for a call that already finished.
        return (vec![], None);
    }

    let existing_pos = (!id.is_empty()).then(|| pending.iter().position(|(k, _)| k == id)).flatten();
    if is_update && existing_pos.is_none() && !has_tool_fields(u) {
        return if done {
            if !id.is_empty() { seen_add(finished_tools, id); }
            (vec![event("tool.done", json!({"id": id}))], (!id.is_empty()).then(|| (id.to_string(), true)))
        } else {
            (vec![], None)
        };
    }

    let hint = (!id.is_empty())
        .then(|| perm_hints.iter().position(|(k, _)| k == id))
        .flatten()
        .map(|pos| perm_hints.remove(pos).1);

    let merged = if let Some(pos) = existing_pos {
        if let Some(h) = &hint { merge_tool_call(&mut pending[pos].1, h); }
        merge_tool_call(&mut pending[pos].1, u);
        pending[pos].1.clone()
    } else if let Some(mut base) = hint {
        merge_tool_call(&mut base, u);
        base
    } else {
        u.clone()
    };
    let sum = tool_summary(&merged, cwd);
    let ready = if is_update {
        sum.has_input || done || id.is_empty() || (status == "in_progress" && sum.head_specific)
    } else if wait_for_update {
        sum.has_input || done || id.is_empty()
    } else {
        sum.has_input || done || id.is_empty() || (status != "pending" && sum.head_specific)
    };

    if ready {
        if !id.is_empty() {
            pending.retain(|(k, _)| k != id);
            if done {
                seen_del(seen, id);
                seen_add(finished_tools, id);
            } else {
                seen_add(seen, id);
            }
        }
        let mut v = vec![event("item.completed", json!({"item":{"type":"command_execution","id":id,"command":sum.text}}))];
        if done && !id.is_empty() { v.push(event("tool.done", json!({"id": id}))); }
        let track = (!id.is_empty()).then(|| (id.to_string(), done));
        (v, track)
    } else {
        if existing_pos.is_none() && !id.is_empty() {
            pending.push((id.to_string(), merged));
        }
        (vec![], None)
    }
}

/// Acp.update.k: the four session updates (the caller checks the session is open).
pub fn update(a: &mut Acp, u: &Value) -> Vec<Value> { update_in(a, u, "") }

pub fn update_in(a: &mut Acp, u: &Value, cwd: &str) -> Vec<Value> { update_opts(a, u, cwd, false) }

pub fn update_opts(a: &mut Acp, u: &Value, cwd: &str, wait_for_update: bool) -> Vec<Value> {
    match s(u, "sessionUpdate") {
        "agent_message_chunk" => {
            let t = u.get("content").map(|c| s(c, "text")).unwrap_or("");
            // opencode speaks its step preambles ("Let me check…") as one chunk each, and its own UI draws each on a line of
            // its own; run together they read as one wall ("…with it.Let me verify…"). A chunk that opens a new sentence right
            // where the last one closed (closed punctuation, no space, an upper-case opener) is broken onto its own paragraph.
            let start = a.buf.len();
            if !t.is_empty() && !a.buf.is_empty() {
                let (last, first) = (a.buf.chars().last(), t.chars().next());
                if let (Some('.' | '!' | '?'), Some(c)) = (last, first) {
                    if c.is_uppercase() { a.buf.push_str("\n\n") }
                }
            }
            a.buf.push_str(t);
            vec![event("item.delta", json!({"text":&a.buf[start..]}))]
        }
        "tool_call" => step_tool(&mut a.seen, &mut a.finished_tools, &mut a.pending_tools, &mut a.perm_hints, u, cwd, false, wait_for_update).0,
        "plan" => vec![event("item.updated", json!({"item":{"type":"todo_list","items":plan(u.get("entries").unwrap_or(&Value::Null))}}))],
        "tool_call_update" => step_tool(&mut a.seen, &mut a.finished_tools, &mut a.pending_tools, &mut a.perm_hints, u, cwd, true, wait_for_update).0,
        _ => vec![],
    }
}

fn allow_first(os: &[Value], first: &str) -> String { os.iter().find(|o| s(o, "kind").starts_with("allow")).map(|o| gs(o, "optionId", first).to_string()).unwrap_or_else(|| first.into()) }
fn options(params: &Value) -> Vec<Value> { params.get("options").and_then(Value::as_array).cloned().unwrap_or_default() }
fn resp(id: &Value, result: Value) -> String { json!({"jsonrpc":"2.0","id":id,"result":result}).to_string() }
/// Acp.permit: the agent asks before a tool runs; in full access, allow at once (the first option that allows).
pub fn permit_auto(id: &Value, params: &Value) -> String {
    let os = options(params); let first = os.first().map(|o| s(o, "optionId")).unwrap_or("");
    resp(id, json!({"outcome":{"outcome":"selected","optionId":allow_first(&os, first)}}))
}
fn kind_find(os: &[Value], kind: &str) -> String { os.iter().find(|o| s(o, "kind") == kind).map(|o| s(o, "optionId").to_string()).unwrap_or_default() }
/// Acp.choose: "accept" picks allow-once, "session" allow-always, anything else a reject; none of that kind: "".
pub fn choose(answer: &str, os: &[Value]) -> String {
    let (ao, aa) = (kind_find(os, "allow_once"), kind_find(os, "allow_always"));
    match answer { "accept" => or(&ao, &aa), "session" => or(&aa, &ao), _ => or(&kind_find(os, "reject_once"), &kind_find(os, "reject_always")) }
}
/// Acp.permit.reply: the response line for a permission request, once the person answered (none of the kind: cancelled).
pub fn permit_reply(id: &Value, params: &Value, answer: &str) -> String {
    let opt = choose(answer, &options(params));
    resp(id, json!({"outcome": if opt.is_empty() { json!({"outcome":"cancelled"}) } else { json!({"outcome":"selected","optionId":opt}) }}))
}
/// Acp.permit.answer: the response for a parked request line.
pub fn permit_answer(body: &str, answer: &str) -> String {
    let o: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    permit_reply(o.get("id").unwrap_or(&Value::Null), o.get("params").unwrap_or(&Value::Null), answer)
}
/// Acp.tool: what a request asks to run (its kind, else its title): what "Allow for session" remembers.
pub fn tool(params: &Value) -> String { let tc = params.get("toolCall").unwrap_or(&Value::Null); or(gs(tc, "kind", ""), gs(tc, "title", "tool")) }
/// Acp.detail: a line for the approval card.
pub fn detail(params: &Value) -> String {
    let tc = params.get("toolCall").unwrap_or(&Value::Null); let raw = parse_raw_input(tc);
    let is_exec = s(tc, "kind").eq_ignore_ascii_case("execute") || is_shell_name(s(tc, "title"));
    if let Some(c) = extract_command(&raw, is_exec) { return c }
    let d = gs(&raw, "path", gs(&raw, "file_path", gs(&raw, "filePath", "")));
    or(d, &or(gs(tc, "title", ""), &tc.get("rawInput").unwrap_or(&Value::Null).to_string().chars().take(400).collect::<String>()))
}
/// Driver::ask_info for a `bp.ask` shape whose request is the raw line (a string): an approval card for an ACP session/request_permission.
pub fn ask_of(request: &Value) -> Option<super::AskInfo> {
    let o: Value = serde_json::from_str(request.as_str()?).ok()?; let p = o.get("params")?;
    Some(super::AskInfo { kind: "approval".into(), tool: tool(p), detail: detail(p), options: String::new() })
}
/// Driver::answer: the response line for the person's answer (accept | session | anything else declines).
pub fn answer_of(request: &Value, answer: &str) -> Vec<String> { match request.as_str() { Some(l) => vec![permit_answer(l, answer)], None => vec![] } }
/// A JSON-RPC id as `Ocp.id`/`Nat.read` read it: its digits as a number (0 when none, or a string id with none).
/// Acp.reply.k's id for Grok: Nat.read of the id's raw text (a number, or a string of digits; anything else 0).
pub fn nat_id(o: &Value) -> u64 {
    match o.get("id") { Some(Value::Number(n)) => n.as_u64().unwrap_or(0), Some(Value::String(t)) if !t.is_empty() && t.chars().all(|c| c.is_ascii_digit()) => t.parse().unwrap_or(0), _ => 0 }
}
/// Ocp.id: the digits of the id's text as a number (opencode).
pub fn num_id(o: &Value) -> u64 {
    let raw = match o.get("id") { Some(Value::Number(n)) => n.to_string(), Some(Value::String(t)) => t.clone(), _ => return 0 };
    raw.chars().filter_map(|c| c.to_digit(10)).fold(0u64, |a, d| a.saturating_mul(10).saturating_add(d as u64))
}
/// Acp.id: a request's id as JSON text, "" for a notification.
pub fn id_json(o: &Value) -> Option<Value> { o.get("id").filter(|v| !v.is_null()).cloned() }

/// Acp.permit.route: to the person (a `bp.ask` shape) or allowed at once.
fn permit_route(ask: bool, o: &Value) -> Out {
    if ask { Out { send: vec![], shapes: vec![json!({"type":"bp.ask","request":o.to_string()})] } }
    else { Out { send: vec![permit_auto(o.get("id").unwrap_or(&Value::Null), o.get("params").unwrap_or(&Value::Null))], shapes: vec![] } }
}
/// Acp.request.k for a request from the agent: its method decides.
pub fn request(a: &mut Acp, t: &AcpTurn, o: &Value) -> Out { request_opts(a, t, o, false) }

pub fn request_opts(a: &mut Acp, t: &AcpTurn, o: &Value, wait_for_update: bool) -> Out {
    match s(o, "method") {
        "session/update" => { if !a.open_now() { return Out::default() } // session/load replays the old conversation: only updates after the session is open belong to this turn
            Out { send: vec![], shapes: update_opts(a, o.get("params").and_then(|p| p.get("update")).unwrap_or(&Value::Null), &t.cwd, wait_for_update) } }
        "session/request_permission" => {
            if let Some(tc) = o.get("params").and_then(|p| p.get("toolCall")) { a.note_permission(tc); }
            permit_route(t.ask, o)
        }
        _ => Out { send: id_json(o).map(|id| vec![json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"not supported"}}).to_string()]).unwrap_or_default(), shapes: vec![] },
    }
}
/// Acp.reply.k: the answer to one of our requests.
fn reply(a: &mut Acp, t: &AcpTurn, o: &Value) -> Out {
    let ok = o.get("error").map_or(true, Value::is_null);
    if !ok { if nat_id(o) == 5 { return fail_in(a, &format!("grok could not switch this session to {}: {}", t.model, error(o, "refused")), &t.cwd) } return fail_in(a, &error(o, "grok failed"), &t.cwd) }
    match nat_id(o) {
        1 => Out { send: vec![open(t)], shapes: vec![] },
        2 => { let sid = o.get("result").and_then(|r| r.get("sessionId")).and_then(Value::as_str).unwrap_or(&t.session).to_string(); opened(a, t, &sid) }
        3 => Out { send: vec![], shapes: finished_with_in(a, o.get("result").unwrap_or(&Value::Null), &t.cwd) },
        5 => Out { send: vec![say(t.session.is_empty(), t, &a.sid.clone())], shapes: vec![] },
        _ => Out::default(),
    }
}
/// Acp.line: one line from the agent.
pub fn line(a: &mut Acp, t: &AcpTurn, o: &Value) -> Out {
    if !o.is_object() { return Out::default() }
    if !s(o, "method").is_empty() { request(a, t, o) } else { reply(a, t, o) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(sid: &str) -> AcpTurn { AcpTurn { cwd: "/tmp/p".into(), mcp: "http://127.0.0.1:1/mcp/t?token=x".into(), prompt: "RULES".into(), text: "hello".into(), session: sid.into(), ask: false, servers: Value::Null, model: String::new() } }
    fn ta(sid: &str) -> AcpTurn { AcpTurn { ask: true, ..t(sid) } }
    fn ln(a: &mut Acp, t: &AcpTurn, l: &str) -> Out { line(a, t, &serde_json::from_str(l).unwrap()) }
    fn outs(o: &Out) -> String { o.send.iter().cloned().chain(o.shapes.iter().map(|v| v.to_string())).collect::<Vec<_>>().join(" | ") }
    fn method(l: &str) -> String { serde_json::from_str::<Value>(l).ok().map(|v| s(&v, "method").to_string()).unwrap_or_default() }
    const BODY: &str = r#"{"jsonrpc":"2.0","id":"p9","method":"session/request_permission","params":{"toolCall":{"toolCallId":"c1","title":"List files","kind":"execute","rawInput":{"command":"ls -la"}},"options":[{"optionId":"no","kind":"reject_once"},{"optionId":"always","kind":"allow_always"},{"optionId":"yes","kind":"allow_once"}]}}"#;

    #[test] fn prompt_stops_keep_the_reply_and_distinguish_limits() {
        for reason in ["refusal", "cancelled", "max_turn_requests", "max_tokens"] {
            let mut a = Acp::new();
            a.buf = "part of the reply".into();
            let out = line(&mut a, &t(""), &json!({"id":3,"result":{"stopReason":reason}}));
            assert_eq!(out.shapes[0]["item"]["text"], "part of the reply");
            if reason.starts_with("max_") {
                assert_eq!(out.shapes[1]["type"], "notice");
                assert_eq!(out.shapes[2]["type"], "turn.completed");
            } else { assert_eq!(out.shapes[1]["type"], "turn.failed") }
            assert!(a.done);
        }
    }
    #[test] fn a_scripted_exchange_line_by_line() { // test/acp_test
        let tt = t(""); let mut a = Acp::new();
        assert_eq!(method(&init()), "initialize");
        let o1 = ln(&mut a, &tt, r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#); assert_eq!(method(&o1.send[0]), "session/new");
        let o2 = ln(&mut a, &tt, r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"S1"}}"#);
        assert!(o2.send[0].contains("session/prompt") && o2.send[0].contains("<backplane_instructions>\\nRULES"));
        assert_eq!(o2.shapes[0].to_string(), r#"{"type":"thread.started","thread_id":"S1"}"#);
        let u = |x: &str| format!(r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"S1","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"{x}"}}}}}}}}"#);
        assert_eq!(outs(&ln(&mut a, &tt, &u("Hi "))), r#"{"type":"item.delta","text":"Hi "}"#); ln(&mut a, &tt, &u("there"));
        let o5 = ln(&mut a, &tt, r#"{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}"#);
        assert_eq!(outs(&o5), r#"{"type":"item.completed","item":{"type":"agent_message","text":"Hi there"}} | {"type":"turn.completed"}"#); assert!(a.done);
    }
    #[test] fn streamed_paragraphs_match_the_saved_message() {
        let mut a = Acp::new();
        let mut live = String::new();
        for chunk in ["Café.", "Next", " step.", " Done."] {
            let rows = update(&mut a, &json!({"sessionUpdate":"agent_message_chunk","content":{"text":chunk}}));
            live.push_str(s(&rows[0], "text"));
        }
        assert_eq!(live, "Café.\n\nNext step. Done.");
        assert_eq!(finished_in(&mut a, "")[0]["item"]["text"], live);
    }
    #[test] fn resume_loads_and_replay_is_ignored() {
        let mut a = Acp::new(); let old = t("OLD");
        let ob = ln(&mut a, &old, r#"{"jsonrpc":"2.0","id":1,"result":{}}"#); assert_eq!(method(&ob.send[0]), "session/load");
        let orp = ln(&mut a, &old, r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"OLD","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"old"}}}}"#); assert_eq!(outs(&orp), "");
        let o = ln(&mut a, &old, r#"{"jsonrpc":"2.0","id":2,"result":{}}"#); assert!(!o.send[0].contains("<backplane_instructions>") && o.shapes[0]["thread_id"] == "OLD");
    }
    #[test] fn permissions_allow_at_once_or_go_to_the_person() {
        let req = r#"{"jsonrpc":"2.0","id":"p9","method":"session/request_permission","params":{"options":[{"optionId":"no","kind":"reject_once"},{"optionId":"yes","kind":"allow_once"}]}}"#;
        let mut a = Acp::new(); assert_eq!(outs(&ln(&mut a, &t(""), req)), r#"{"jsonrpc":"2.0","id":"p9","result":{"outcome":{"outcome":"selected","optionId":"yes"}}}"#);
        let q = ln(&mut a, &ta(""), BODY); assert!(q.send.is_empty()); assert_eq!(q.shapes[0]["type"], "bp.ask");
        assert_eq!(method(q.shapes[0]["request"].as_str().unwrap()), "session/request_permission");
        assert_eq!(ln(&mut a, &t(""), req).shapes.len(), 0, "full access never asks");
        assert_eq!(permit_answer(BODY, "accept"), r#"{"jsonrpc":"2.0","id":"p9","result":{"outcome":{"outcome":"selected","optionId":"yes"}}}"#);
        assert_eq!(permit_answer(BODY, "session"), r#"{"jsonrpc":"2.0","id":"p9","result":{"outcome":{"outcome":"selected","optionId":"always"}}}"#);
        assert_eq!(permit_answer(BODY, "decline"), r#"{"jsonrpc":"2.0","id":"p9","result":{"outcome":{"outcome":"selected","optionId":"no"}}}"#);
        assert_eq!(permit_answer(r#"{"id":4,"params":{"options":[{"optionId":"y","kind":"allow_once"}]}}"#, "decline"), r#"{"jsonrpc":"2.0","id":4,"result":{"outcome":{"outcome":"cancelled"}}}"#);
        let p: Value = serde_json::from_str(BODY).unwrap(); assert_eq!(tool(&p["params"]), "execute"); assert_eq!(detail(&p["params"]), "ls -la");
    }
    #[test] fn shell_execute_tool_calls_show_actual_command_across_shapes_and_updates() {
        let mut a = Acp { sid: "S1".into(), ..Default::default() };
        let tt = t("S1");
        let upd = |u: Value| json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"S1","update":u}});

        // 1. Bare kind="execute" / title="execute" / title="shell execute" / title="" / run_terminal_cmd with rawInput.command shows the command directly.
        for (id, title) in [("e1", Value::Null), ("e2", json!("")), ("e3", json!("execute")), ("e4", json!("shell execute")), ("e5", json!("shell_execute")), ("e6", json!("run_terminal_cmd")), ("e7", json!("Run command"))] {
            let mut u = json!({"sessionUpdate":"tool_call","toolCallId":id,"kind":"execute","rawInput":{"command":"kicad-cli sch erc ldo.kicad_sch"}});
            if !title.is_null() { u["title"] = title; }
            let o = line(&mut a, &tt, &upd(u));
            assert_eq!(o.shapes, vec![json!({"type":"item.completed","item":{"type":"command_execution","id":id,"command":"kicad-cli sch erc ldo.kicad_sch"}})], "{id}");
        }

        // 2. Alternative command keys, command+args joining, bare & stringified arrays, metachar quoting, and ESC/CRLF/NUL sanitization.
        assert_eq!(tool_summary(&json!({"kind":"execute","rawInput":{"cmd":"cargo test --offline"}}), "").text, "cargo test --offline");
        assert_eq!(tool_summary(&json!({"kind":"execute","rawInput":{"CommandLine":"pytest -q"}}), "").text, "pytest -q");
        assert_eq!(tool_summary(&json!({"kind":"execute","rawInput":{"command":"git","args":["push","--force"]}}), "").text, "git push --force");
        assert_eq!(tool_summary(&json!({"kind":"execute","rawInput":{"command":"./deploy.sh","args":["deploy"]}}), "").text, "./deploy.sh deploy");
        assert_eq!(tool_summary(&json!({"kind":"execute","rawInput":{"command":"srv","args":["--port",8080,"--tls",true]}}), "").text, "srv --port 8080 --tls true");
        assert_eq!(tool_summary(&json!({"kind":"execute","rawInput":{"command":"/bin/bash","args":["-lc","cargo test"]}}), "").text, "cargo test");
        assert_eq!(tool_summary(&json!({"kind":"execute","rawInput":["bash","-lc","cargo test"]}), "").text, "cargo test");
        assert_eq!(tool_summary(&json!({"kind":"execute","rawInput":"[\"bash\",\"-lc\",\"cargo test\"]"}), "").text, "cargo test");
        assert_eq!(tool_summary(&json!({"kind":"execute","rawInput":"{\"command\":\"git status\\r\\n\"}"}), "").text, "git status");
        assert_eq!(tool_summary(&json!({"kind":"execute","rawInput":{"argv":["/bin/bash","-lc","echo hi && pwd"]}}), "").text, "echo hi && pwd");
        assert_eq!(tool_summary(&json!({"kind":"execute","rawInput":{"args":["echo","a;b","$(x)"]}}), "").text, "echo 'a;b' '$(x)'");
        assert_eq!(tool_summary(&json!({"kind":"execute","rawInput":{"script":"set -e\r\n\x1b[31mecho a\0\necho b"}}), "").text, "set -e\n[31mecho a\necho b");
        // Approval card detail matches the same command+args and bare-array shapes.
        assert_eq!(detail(&json!({"toolCall":{"kind":"execute","rawInput":{"command":"git","args":["push","--force"]}}})), "git push --force");
        assert_eq!(detail(&json!({"toolCall":{"kind":"execute","rawInput":["bash","-lc","rm -rf build"]}})), "rm -rf build");
        // `_meta.toolName` of a shell alias doesn't duplicate the tool name prefix.
        assert_eq!(tool_summary(&json!({"kind":"execute","_meta":{"toolName":"run_terminal_cmd"},"rawInput":{"command":"cargo test"}}), "").text, "cargo test");

        // 3. Two-phase streaming: generic pending tool_call (and Grok's run_terminal_cmd / Run command) is held until tool_call_update supplies rawInput.command.
        for (id, title) in [("tw1", "execute"), ("tw2", "run_terminal_cmd"), ("tw3", "Run command")] {
            let o_pend = line(&mut a, &tt, &upd(json!({"sessionUpdate":"tool_call","toolCallId":id,"kind":"execute","title":title,"status":"pending","rawInput":{"cwd":"/tmp/p"}})));
            assert!(o_pend.shapes.is_empty(), "{id} pending waits for update");
            let o_prog = line(&mut a, &tt, &upd(json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":"in_progress","rawInput":{"command":"make build"}})));
            assert_eq!(o_prog.shapes, vec![json!({"type":"item.completed","item":{"type":"command_execution","id":id,"command":"make build"}})], "{id}");
            let o_done = line(&mut a, &tt, &upd(json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":"completed"})));
            assert_eq!(o_done.shapes, vec![json!({"type":"tool.done","id":id})], "{id}");
        }

        // 4. Repeated completed update does not duplicate; reused toolCallId on a new tool_call logs cleanly.
        assert!(line(&mut a, &tt, &upd(json!({"sessionUpdate":"tool_call_update","toolCallId":"tw1","status":"completed","rawInput":{"command":"make build"}}))).shapes.is_empty());
        let o_reuse = line(&mut a, &tt, &upd(json!({"sessionUpdate":"tool_call","toolCallId":"tw1","kind":"execute","rawInput":{"command":"pwd"}})));
        assert_eq!(o_reuse.shapes, vec![json!({"type":"item.completed","item":{"type":"command_execution","id":"tw1","command":"pwd"}})]);
        assert_eq!(line(&mut a, &tt, &upd(json!({"sessionUpdate":"tool_call_update","toolCallId":"tw1","status":"completed"}))).shapes, vec![json!({"type":"tool.done","id":"tw1"})]);

        // 5. Permission request enriches a pending tool_call (even if permission arrives before tool_call),
        //    and a declined permission request with no tool_call NEVER produces a tool row at turn end.
        assert!(line(&mut a, &tt, &upd(json!({"sessionUpdate":"tool_call","toolCallId":"pr1","kind":"execute","status":"pending"}))).shapes.is_empty());
        let perm = json!({"jsonrpc":"2.0","id":"p1","method":"session/request_permission","params":{"toolCall":{"toolCallId":"pr1","kind":"execute","rawInput":{"command":"rm -rf build"}},"options":[{"optionId":"y","kind":"allow_once"}]}});
        let _ = line(&mut a, &tt, &perm);
        let o_pr_done = line(&mut a, &tt, &upd(json!({"sessionUpdate":"tool_call_update","toolCallId":"pr1","status":"completed"})));
        assert_eq!(o_pr_done.shapes, vec![
            json!({"type":"item.completed","item":{"type":"command_execution","id":"pr1","command":"rm -rf build"}}),
            json!({"type":"tool.done","id":"pr1"}),
        ]);
        let perm_first = json!({"jsonrpc":"2.0","id":"p2","method":"session/request_permission","params":{"toolCall":{"toolCallId":"pr2","kind":"execute","rawInput":{"command":"git reset --hard"}},"options":[{"optionId":"y","kind":"allow_once"}]}});
        let _ = line(&mut a, &tt, &perm_first);
        let o_pr2 = line(&mut a, &tt, &upd(json!({"sessionUpdate":"tool_call","toolCallId":"pr2","kind":"execute","status":"pending"})));
        assert_eq!(o_pr2.shapes, vec![json!({"type":"item.completed","item":{"type":"command_execution","id":"pr2","command":"git reset --hard"}})]);
        let perm_declined = json!({"jsonrpc":"2.0","id":"p3","method":"session/request_permission","params":{"toolCall":{"toolCallId":"pr_declined","kind":"execute","rawInput":{"command":"rm -rf /important"}},"options":[{"optionId":"n","kind":"reject_once"}]}});
        let _ = line(&mut a, &ta("S1"), &perm_declined);

        // 6. MCP tools, target_file extraction, and no raw-JSON noise on specific titles.
        assert_eq!(
            tool_summary(&json!({"kind":"execute","title":"execute","name":"mcp__backplane__kicad_edit","rawInput":{"path":"/tmp/p/boards/ldo/ldo.kicad_sch"}}), "/tmp/p").text,
            "kicad_edit boards/ldo/ldo.kicad_sch"
        );
        assert_eq!(
            tool_summary(&json!({"kind":"execute","title":"mcp__backplane__kicad_code","rawInput":{"code":"print(1)"}}), "/tmp/p").text,
            "kicad_code"
        );
        assert_eq!(
            tool_summary(&json!({"kind":"read","title":"Read","rawInput":{"target_file":"/tmp/p/a.rs"}}), "/tmp/p").text,
            "Read a.rs"
        );
        assert_eq!(
            tool_summary(&json!({"kind":"other","title":"todowrite","rawInput":{"todos":[{"content":"a"}]}}), "/tmp/p").text,
            "todowrite"
        );
        // Unknown structured rawInput under generic kind="execute" still falls back to compact JSON.
        assert_eq!(
            tool_summary(&json!({"kind":"execute","rawInput":{"expression":"2+2","cwd":"/tmp/p"}}), "/tmp/p").text,
            "execute {\"expression\":\"2+2\"}"
        );

        // 7. Pending tool_call with no updates is flushed when the turn completes, while declined permission hints are NOT.
        assert!(line(&mut a, &tt, &upd(json!({"sessionUpdate":"tool_call","toolCallId":"fl1","kind":"execute","status":"pending"}))).shapes.is_empty());
        let end = line(&mut a, &tt, &json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}));
        assert_eq!(end.shapes, vec![
            json!({"type":"item.completed","item":{"type":"command_execution","id":"fl1","command":"execute"}}),
            json!({"type":"turn.completed"}),
        ]);
    }
}

/// Stand-in turns through the real actor (Agents on a temp Hub) against the events and the stand-in's input the JS hub produced for the same
/// stand-in (test/agents/standin-acp.sh), ids and clocks normalised.
/// Stand-in agents only: BACKPLANE_AGENTS-style, a script in a temp folder; no real CLI, credentials or model.
#[cfg(test)]
mod e2e {
    use super::*;
    use crate::{agents::{proc::Cli, Agents}, api::Caller, hub::{Cfg, Hub}, presenter::Canned};
    use std::{path::Path, sync::Arc, time::{Duration, Instant}};

    const STANDIN: &str = include_str!("../../../../../test/agents/standin-acp.sh");
    const TH: &str = "t1700000009-9";
    macro_rules! fx { ($n:literal) => { include_str!(concat!("../../../../../test/agents/fixtures/acp-", $n, ".json")) } }

    fn dir(name: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::canonical(&format!("acp-{name}")) } // canonical: macOS /var is /private/var
    fn script(d: &Path, name: &str, body: &str) { let p = d.join(name); crate::plat::tmp::exe(&p, body); }
    fn caller() -> Caller { Caller { gen: "1".into(), client: 1 } }
    async fn rpc(hub: &Arc<Hub>, m: &str, p: Value) -> Value { let h = hub.rpc_for(m).expect("handler"); h.call(hub, &caller(), &json!(7), m, &p).await.remove(0) }
    async fn log_from(hub: &Arc<Hub>, from: usize) -> Vec<Value> { hub.store.range(from, usize::MAX).unwrap().iter().filter_map(|l| serde_json::from_str(l).ok()).collect() }
    async fn until(hub: &Arc<Hub>, from: usize, secs: u64, f: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let end = Instant::now() + Duration::from_secs(secs);
        loop { let ev = log_from(hub, from).await; if f(&ev) || Instant::now() > end { return ev } tokio::time::sleep(Duration::from_millis(50)).await }
    }
    fn ended(ev: &[Value]) -> usize { ev.iter().filter(|e| e["$"] == "TurnChanged" && e["state"] != "running").count() }

    fn digits(s: &str) -> String { let mut o = String::new(); let mut run = false; for c in s.chars() { if c.is_ascii_digit() { if !run { o.push('N'); run = true } } else { run = false; o.push(c) } } o }
    /// `codex.rs` includes the timestamp in `{id}-{at}-{seq}` and drops the redundant `-{seq}` on `hub_id` (`c{at}-{seq}` vs JS's `c{at}-{seq}-{seq}`):
    /// collapse trailing `-N` runs on `msg`/`act` ids so Rust events and JS hub recordings compare on prefix and shape.
    fn norm_id(s: &str) -> String { let mut d = digits(s); while d.ends_with("-N-N") { d.truncate(d.len() - 2); } d }
    /// Ids and clocks only: `at`, the digits in ids, sessions, keys of per-message settings.
    fn norm(v: &Value) -> String {
        let setting = v["$"] == "SettingSet"; let skey = if setting { v["key"].as_str().unwrap_or("") } else { "" };
        let mut o = Map::new();
        for (k, x) in v.as_object().unwrap() {
            let nx = match (k.as_str(), x) {
                ("at", _) => json!(0),
                ("msg" | "act", Value::String(s)) => json!(norm_id(s)),
                ("id" | "session" | "key", Value::String(s)) => json!(digits(s)),
                ("value", Value::String(s)) if skey.starts_with("turn.from.") || skey.starts_with("tok.basis.") || skey.starts_with("failed.") => json!(digits(s)),
                _ => x.clone(),
            };
            o.insert(k.clone(), nx);
        }
        Value::Object(o).to_string()
    }
    fn core(ev: &[Value]) -> Vec<Value> {
        let policy = ["liveness.", "autosettle.", "alert.", "told.", "summary.at.", "star.nudge", "ride.given.", "prompt.pick.", "machine.id", "accounts.", "allowance.", "tz."];
        ev.iter().filter(|e| { let key = e["key"].as_str().unwrap_or(""); !policy.iter().any(|p| key.starts_with(p)) && !crate::agents::snapguard::is_guard_event(e) && (e.to_string().contains(TH) || key.starts_with("stopped.") || key.starts_with("failed.")) }).cloned().collect()
    }
    /// The stand-in's lines, normalised as the recorded ones are: the folder, the MCP address and the runtime prompt replaced; a pid in a session id.
    fn norm_in(l: &str) -> String {
        let Some(j) = l.strip_prefix("IN ") else { return digits(l) };
        let Ok(mut o) = serde_json::from_str::<Value>(j) else { return l.into() };
        if let Some(p) = o.get_mut("params") {
            if p.get("cwd").is_some() { p["cwd"] = json!("CWD") }
            if let Some(ms) = p.get_mut("mcpServers").and_then(Value::as_array_mut) { for m in ms { m["url"] = json!("MCP") } }
            if let Some(cs) = p.get_mut("prompt").and_then(Value::as_array_mut) { for c in cs { let t = c["text"].as_str().unwrap_or("").to_string(); if t.starts_with("<backplane_instructions>") { c["text"] = json!(format!("<I>{}", t.split("</backplane_instructions>").nth(1).unwrap_or(""))) } } }
        }
        format!("IN {}", digits(&serde_json::to_string(&o).unwrap()))
    }

    struct Run { events: Vec<Value>, fake: Vec<String> }
    /// One scenario: a thread on `prov` with `runtime` (and an old session), `msgs` sent in order (each after the last turn ended); for an ask, the answer.
    async fn run(prov: &str, name: &str, runtime: &str, model: &str, session: &str, env: &str, msgs: &[&str], answer: Option<&str>) -> Run {
        let sd = dir(&format!("{name}-bin")); let work = dir(&format!("{name}-work")); let home = dir(&format!("{name}-home")); let fake = home.join("fake.log");
        script(&sd, prov, &STANDIN.replacen('\n', &format!("\nexport FAKE_LOG='{}' {env}\n", crate::plat::fs::script_path(&fake)), 1));
        let mut log = format!("{{\"$\":\"ProjectCreated\",\"id\":\"p1700000000-1\",\"title\":\"fixture\",\"root\":{},\"at\":1700000000}}\n", serde_json::to_string(&work.to_string_lossy()).unwrap());
        log += &format!("{{\"$\":\"ThreadCreated\",\"id\":\"{TH}\",\"project\":\"p1700000000-1\",\"title\":\"Acp\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"{prov}\",\"model\":\"{model}\",\"at\":1700000005}}\n");
        if runtime != "full-access" { log += &format!("{{\"$\":\"ModesSet\",\"id\":\"{TH}\",\"runtime\":\"{runtime}\",\"interaction\":\"default\",\"model\":\"{model}\",\"at\":1700000006}}\n") }
        if !session.is_empty() { log += &format!("{{\"$\":\"SessionSet\",\"id\":\"{TH}\",\"session\":\"{session}\",\"at\":1700000007}}\n") }
        std::fs::write(home.join("events.jsonl"), &log).unwrap();
        let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let ag = Agents::start_with(hub.clone(), Cli::standin(&sd)).await.unwrap();
        let from = hub.store.len();
        for (i, m) in msgs.iter().enumerate() {
            assert_eq!(rpc(&hub, "turn.start", json!({"thread":TH,"text":m})).await["ok"], true);
            if let Some(a) = answer {
                let ev = until(&hub, from, 20, |ev| ev.iter().any(|e| e["$"] == "AskOpened")).await;
                let id = ev.iter().find(|e| e["$"] == "AskOpened").expect("the stand-in asked")["id"].as_str().unwrap().to_string();
                assert_eq!(rpc(&hub, "ask.answer", json!({"id":id,"answer":a})).await["ok"], true);
            }
            until(&hub, from, 30, |ev| ended(ev) > i).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            // and the turn's end captures (its checkpoint, a git commit) done: a next turn sent while one runs past 2 s says "Saving the last turn's
            // checkpoint…", an event the JS hub's fixture has not (Windows under the full suite's load, Nov 19)
            let ends = ag.ends_of(TH); let t = std::time::Instant::now();
            while ends.n.load(std::sync::atomic::Ordering::Relaxed) > 0 && t.elapsed() < Duration::from_secs(60) { tokio::time::sleep(Duration::from_millis(20)).await }
        }
        let events = log_from(&hub, from).await; ag.shutdown();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let fake = std::fs::read_to_string(&fake).unwrap_or_default().lines().map(str::to_string).collect();
        Run { events, fake }
    }
    fn expect(name: &str, r: &Run, fixture: &str) {
        let want: Value = serde_json::from_str(fixture).unwrap();
        let is_empty_retry_clear = |e: &Value| {
            e["$"] == "SettingSet"
                && e["value"].as_str() == Some("")
                && e["key"].as_str().is_some_and(|k| k.starts_with("restart.retry.") || k.starts_with("provider.resume."))
        };
        let (got, exp): (Vec<String>, Vec<String>) = (
            core(&r.events).iter().filter(|e| !is_empty_retry_clear(e)).map(norm).collect(),
            want["events"].as_array().unwrap().iter().filter(|e| !is_empty_retry_clear(e)).map(norm).collect(),
        );
        assert_eq!(got.len(), exp.len(), "{name}: event counts rust {} js {}\nrust:\n{}\njs:\n{}", got.len(), exp.len(), got.join("\n"), exp.join("\n"));
        for (i, (a, b)) in got.iter().zip(exp.iter()).enumerate() { assert_eq!(a, b, "{name}: event {i}") }
        let gi: Vec<String> = r.fake.iter().map(|l| norm_in(l)).collect(); let wi: Vec<String> = want["fake"].as_array().unwrap().iter().map(|l| norm_in(l.as_str().unwrap())).collect();
        assert_eq!(gi, wi, "{name}: what the stand-in received");
    }
    const NO_ENV: &str = "";
    #[tokio::test(flavor = "multi_thread")] async fn grok_turn_matches_the_js_hub() { let r = run("grok", "gt", "full-access", "", "", NO_ENV, &["hello"], None).await; expect("grok-turn", &r, fx!("grok-turn")) }
    #[tokio::test(flavor = "multi_thread")] async fn grok_resume_loads_the_session_each_turn() { let r = run("grok", "gr", "full-access", "", "old-session", NO_ENV, &["hello", "second"], None).await; expect("grok-resume", &r, fx!("grok-resume")) }
    #[tokio::test(flavor = "multi_thread")] async fn grok_asks_and_the_person_accepts() { let r = run("grok", "ga", "approval-required", "", "", NO_ENV, &["zqask please"], Some("accept")).await; expect("grok-ask-accept", &r, fx!("grok-ask-accept")) }
    #[tokio::test(flavor = "multi_thread")] async fn opencode_turn_matches_the_js_hub() { let r = run("opencode", "ot", "full-access", "", "", NO_ENV, &["hello"], None).await; expect("oc-turn", &r, fx!("oc-turn")) }
    #[tokio::test(flavor = "multi_thread")] async fn opencode_resumes_without_replay() { let r = run("opencode", "or", "full-access", "", "old-session", NO_ENV, &["hello", "second"], None).await; expect("oc-resume", &r, fx!("oc-resume")) }
    #[tokio::test(flavor = "multi_thread")] async fn opencode_opens_afresh_when_its_session_is_gone_and_says_so_once() { let r = run("opencode", "ol", "full-access", "", "old-session", "FAKE_LOST=1", &["hello"], None).await; expect("oc-lost", &r, fx!("oc-lost")) }
    #[tokio::test(flavor = "multi_thread")] async fn opencode_asks_for_edits_when_supervised() { let r = run("opencode", "oa", "approval-required", "", "", NO_ENV, &["zqask please"], Some("accept")).await; expect("oc-ask", &r, fx!("oc-ask")) }
}
