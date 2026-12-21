//! The Backplane MCP server an agent is started with (`--mcp-config`): JSON-RPC over HTTP POST on a loopback port,
//! one URL per thread and process generation (`/mcp/<thread>.<gen>?k=<HMAC>`), as src/core/mcp and server's
//! Mcp.* do. Ported tools: permission_prompt (with its parked answer), thread_list, thread_read, thread_send,
//! thread_interrupt, thread_wait, thread_update (title), viewer_show, orchestrator_capabilities, kicad_ipc and kicad_ipc_status (the files stream's crate::files::kicad::ipc). Every other tool the JS hub
//! lists (delegation and tasks, work/wake/lock, secrets, terminals, browser, kicad_ipc, deploy, review, told, task board,
//! settings) is not listed here and answers "unknown tool": it belongs to the stream that owns that area.
//! tools/list is the JS hub's own definitions (fixtures/mcp-tools.json) for the tools implemented, plus the order tools, which depend on the thread (settings/order.rs).
mod gate;
mod human;
pub(crate) use human::{dismissed, publishing, waiting_for_person, PendingResult, Prompt};
#[cfg(test)]
pub(crate) mod registry;
#[cfg(test)]
pub use registry::Registered;
#[cfg(not(test))]
pub use ToolSet as Registered;
pub(crate) mod kicad_code;
pub(crate) mod pilot;
use super::{lines::hub_id, now_s, Agents};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{sync::{Arc, Weak}, time::Duration};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}, sync::{oneshot, Semaphore}};

/// A set of MCP tools another module serves (the bots' tools): listed per thread, called by name. Register it with `Agents::add_tools` (agents::handle()).
/// `list(thread)` is what that thread's agent is shown in addition to Backplane's own tools (Bots.list); `owns(name)` claims a name before the "unknown tool" arm
/// (after Backplane's own and the term tools); `call` answers with (ok, body): a String body is raw text, {"$content":[..]} a content array, anything else JSON text.
/// The stale-process gate, the secret masks (shaped()) and the ride block stay the agents module's.
pub trait ToolSet: Send + Sync {
    fn list(&self, thread: &str) -> Vec<Value>;
    fn owns(&self, name: &str) -> bool;
    fn call<'a>(&'a self, thread: &'a str, name: &'a str, a: &'a Value) -> crate::api::Fut<'a, (bool, Value)>;
}
/// What an altium_write result asks next: a sheet written is looked at and checked against KiStack's schematic rules (the tool lays nothing out).
pub fn altium_next(spec: &Value) -> Option<&'static str> {
    spec.get("schdoc").filter(|v| v.is_object()).map(|_| "Look at the sheet now (viewer_show) and check it against KiStack's kicad-schematic rules: signal left to right, power ports up and ground down, wires between nearby pins, parts spread over the sheet, no text over a part or another text. Fix what fails before the next step.")
}

/// Deterministic wall-of-labels lint for an `altium_write` `schdoc` spec.
pub fn altium_schdoc_lint(spec: &Value) -> Option<Value> {
    let schdoc = spec.get("schdoc")?.as_object()?;
    let parts = schdoc.get("place").and_then(Value::as_array).map_or(0, Vec::len);
    let label_connects = schdoc.get("connect").and_then(Value::as_array).map_or(0, |a| {
        a.iter().filter(|c| {
            let is_power = c.get("power").is_some_and(|p| !p.is_null() && *p != json!(false));
            let is_nc = c.get("net").and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case("NC"));
            !is_power && !is_nc
        }).count()
    });
    let labels = schdoc.get("labels").and_then(Value::as_array).map_or(0, Vec::len);
    let wires = schdoc.get("wires").and_then(Value::as_array).map_or(0, Vec::len);
    let net_stubs = label_connects + labels;
    if parts >= 3 && net_stubs >= 6 && (wires == 0 || (wires < parts && net_stubs > wires * 2)) {
        return Some(json!({
            "warnings": [
                format!("Wall-of-labels schematic pattern: placed {parts} parts with {net_stubs} connect/label entries ({label_connects} connect, {labels} labels) and only {wires} explicit wire(s). Follow KiStack's kicad-schematic skill: wire passives directly to IC pins with `wires`, group decoupling capacitors onto shared rails, box and label subcircuits, and reserve net labels for inter-block signals.")
            ],
            "stats": {"parts": parts, "connects": label_connects, "labels": labels, "wires": wires},
            "next": "Load and follow KiStack's kicad-schematic skill, replace floating pin labels on passives with direct wires, box subcircuits, and visually inspect the rendered sheet."
        }));
    }
    None
}
fn tscircuit_def() -> Value {
    json!({"name":"tscircuit_export","description":"Compile a project TSX or Circuit JSON file and return its cached export path. Gerbers include fabrication and assembly files.",
        "inputSchema":{"type":"object","properties":{"path":{"type":"string"},"format":{"type":"string","enum":["circuit-json","schematic-svg","pcb-svg","glb","gerbers","kicad_pcb","kicad_sch","kicad_zip"]}},"required":["path","format"]}})
}

pub const TOOLS_JSON: &str = include_str!("../../../../test/agents/fixtures/mcp-tools.json");
pub const IMPLEMENTED: &[&str] = &["orchestrator_capabilities", "model_list", "review_comment", "review_comments", "work_run", "work_watch", "work_list", "work_cancel", "work_unwatch", "lock_acquire", "lock_release", "lock_cancel", "lock_list", "account_list", "thread_launch", "machine_list", "delegate_task", "task_status", "task_cancel", "thread_list", "thread_read", "thread_send", "thread_reply", "thread_update", "thread_wait", "thread_interrupt", "thread_settle", "viewer_show", "viewer_render", "permission_prompt", "ask_user", "kicad_ipc", "kicad_edit", "kicad_ipc_status", "kicad_select", "kicad_bring_back", "altium_status", "altium_script", "altium_write", "terminal_open", "terminal_read", "terminal_send", "terminal_close", "preview_open", "preview_navigate", "preview_snapshot", "preview_click", "preview_type", "preview_press", "preview_scroll", "preview_evaluate", "preview_wait_for", "preview_resize", "preview_status", "secret_request", "secret_list", "secret_run", "settings_inspect", "settings_propose"];
const MAX_BODY: usize = 4 << 20;
const MAX_CONNS: usize = 256;
const MAX_PARKED_PER_THREAD: usize = 16;
const MAX_HEADERS: usize = 64;
const MAX_CHUNKED_RAW: usize = MAX_BODY * 2 + 65536;
const MAX_CLOSE_DRAIN: usize = 1 << 20;
const KEEP_ALIVE_IDLE_S: u64 = 65;
const KEEP_ALIVE_ADVERTISE_S: u64 = 55;

pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 { k[..32].copy_from_slice(&Sha256::digest(key)) } else { k[..key.len()].copy_from_slice(key) }
    let (mut i, mut o) = (k, k); for b in i.iter_mut() { *b ^= 0x36 } for b in o.iter_mut() { *b ^= 0x5c }
    let inner = Sha256::new().chain_update(i).chain_update(msg).finalize();
    Sha256::new().chain_update(o).chain_update(inner).finalize().into()
}
/// Auth.mcp.key: the key a thread's URL carries.
pub fn mcp_key(secret: &str, seg: &str) -> String { hex::encode(hmac_sha256(secret.as_bytes(), format!("mcp\n{seg}").as_bytes())) }
/// The token of an `Authorization: Bearer <token>` header value.
fn bearer_of(v: &str) -> Option<String> { let v = v.trim(); let (scheme, t) = v.split_once(' ')?; (scheme.eq_ignore_ascii_case("bearer") && !t.trim().is_empty()).then(|| t.trim().to_string()) }
fn same(a: &str, b: &str) -> bool { a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0 }

/// Mcp.result / Mcp.error / Mcp.content
pub fn result(id: &Value, r: Value) -> Value { json!({"jsonrpc":"2.0","id":id,"result":r}) }
pub fn error(id: &Value, code: i64, msg: &str) -> Value { json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}}) }
pub fn content(ok: bool, body: &Value) -> Value { let mut b = body.clone(); crate::settings::mask::json(&mut b); /* Mcp.masked */ json!({"content":[{"type":"text","text":b.to_string()}],"isError":!ok}) }

/// The text of a result that does not pass through `content`'s JSON masking (a terminal's screen, a page's text blocks): the one place a mask is applied to it.
/// The vault's mask (settings lane), as Hub.tagged / Mcp.masked apply it.
fn mask_text(s: &str) -> String { crate::settings::mask::mask(s) }
/// A tool body's shapes (term/tools.rs docs): a String is the raw text, {"$content":[blocks]} is the content array (text blocks masked, images as they are), anything else JSON text.
pub fn shaped(ok: bool, body: &Value) -> Value {
    match body {
        Value::String(s) => json!({"content":[{"type":"text","text":mask_text(s)}],"isError":!ok}),
        Value::Object(o) if o.contains_key("$content") => {
            let bs: Vec<Value> = o["$content"].as_array().cloned().unwrap_or_default().into_iter().map(|mut b| { if b["type"] == "text" { if let Some(t) = b["text"].as_str().map(mask_text) { b["text"] = json!(t) } } b }).collect();
            json!({"content":bs,"isError":!ok})
        }
        _ => content(ok, body),
    }
}
fn fail(msg: &str) -> (bool, Value) { (false, json!({"error":msg})) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AltiumTools { None, WriteOnly, All }

/// Which Altium MCP tools a project folder gets:
/// - Any folder with Altium files (pure Altium or mixed KiCad+Altium): all three (`altium_status`, `altium_script`, `altium_write`).
/// - Pure KiCad folder (KiCad files, no Altium files): none (even when Altium is installed).
/// - Empty/new folder (neither KiCad nor Altium files yet): all three when Altium is installed/running, else `altium_write` alone so any platform can create a `.PrjPcb` from scratch.
pub fn altium_tools_for(has_altium_files: bool, has_kicad_files: bool, altium_installed: bool) -> AltiumTools {
    if has_altium_files { AltiumTools::All }
    else if has_kicad_files { AltiumTools::None }
    else if altium_installed { AltiumTools::All }
    else { AltiumTools::WriteOnly }
}
/// Mark one listed tool as loaded up front (`_meta["anthropic/alwaysLoad"]`: Claude Code keeps its definition in the first request instead of behind its tool search).
pub fn always_load(tools: &mut [Value], name: &str) { if let Some(t) = tools.iter_mut().find(|t| t["name"] == name) { t["_meta"] = json!({"anthropic/alwaysLoad": true}) } }

/// Perm.*: the verdicts and the ask cards.
pub fn perm_text(v: &Value) -> Value { json!({"content":[{"type":"text","text":v.to_string()}]}) }
pub fn perm_allow(input: &Value) -> Value { json!({"behavior":"allow","updatedInput":input}) }
pub fn perm_deny(msg: &str) -> Value { json!({"behavior":"deny","message":msg}) }
pub const PLAN_NOTE: &str = "The client captured your proposed plan. Stop here and wait for the user's feedback or implementation request.";
fn sv<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
pub fn perm_detail(input: &Value) -> String {
    for k in ["command", "file_path", "url", "pattern"] { let x = sv(input, k); if !x.is_empty() { return x.to_string() } }
    input.to_string().chars().take(400).collect()
}
fn first_q(input: &Value) -> Value { input.get("questions").and_then(Value::as_array).and_then(|a| a.first()).cloned().unwrap_or(Value::Null) }
fn labels(os: &Value) -> Vec<String> { os.as_array().map(|a| a.iter().map(|o| o.get("label").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| o.to_string())).collect()).unwrap_or_default() }
fn described(os: &Value) -> Vec<String> { os.as_array().map(|a| a.iter().filter(|o| !sv(o, "description").is_empty()).map(|o| format!("{}: {}", sv(o, "label"), sv(o, "description"))).collect()).unwrap_or_default() }
pub fn perm_many(input: &Value) -> bool { input.get("questions").and_then(Value::as_array).map_or(0, Vec::len) > 1 }
pub fn perm_question(input: &Value) -> String { let q = first_q(input); let s = sv(&q, "question"); if s.is_empty() { sv(input, "question").to_string() } else { s.to_string() } }
pub fn perm_card(input: &Value) -> String {
    if perm_many(input) {
        let qs = input["questions"].as_array().unwrap();
        let lines: Vec<String> = qs.iter().enumerate().map(|(i, q)| { let os = q.get("options").cloned().unwrap_or(Value::Null); let ls = labels(&os); let ds = described(&os);
            format!("{}. {}{}{}", i + 1, sv(q, "question"), if ls.is_empty() { String::new() } else { format!(" ({})", ls.join(" / ")) }, if ds.is_empty() { String::new() } else { format!("\n   {}", ds.join("; ")) }) }).collect();
        format!("{}\nType your answers below, then answer with them.", lines.join("\n"))
    } else { let ds = described(&first_q(input).get("options").cloned().unwrap_or(Value::Null)); let q = perm_question(input); if ds.is_empty() { q } else { format!("{q}\n{}", ds.join("\n")) } }
}
pub fn perm_options(input: &Value) -> String { if perm_many(input) { String::new() } else { labels(&first_q(input).get("options").cloned().unwrap_or(Value::Null)).join("\n") } }
/// Perm.answers: the input with an "answers" object put first, every question keyed by its text.
pub fn perm_answers(input: &Value, answer: &str) -> Value {
    let mut answers = serde_json::Map::new();
    if perm_many(input) { for q in input["questions"].as_array().unwrap() { answers.insert(sv(q, "question").to_string(), json!(answer)); } } else { answers.insert(perm_question(input), json!(answer)); }
    let mut o = serde_json::Map::new(); o.insert("answers".into(), Value::Object(answers));
    if let Some(m) = input.as_object() { for (k, v) in m { if k != "answers" { o.insert(k.clone(), v.clone()); } } } else { return input.clone() }
    Value::Object(o)
}
/// Perm.verdict.k
pub fn perm_verdict(tool: &str, input: &Value, answer: &str) -> Value {
    if super::ask::is_question_tool(tool) { if answer.is_empty() { perm_deny("The user dismissed the question.") } else { perm_allow(&perm_answers(input, answer)) } }
    else if answer == "accept" || answer == "session" { perm_allow(input) } else { perm_deny("The user declined this tool call.") }
}
/// Ans.line: what the person decided, kept in the thread.
pub fn ans_line(kind: &str, tool: &str, q: &str, answer: &str) -> String {
    // the files' approval: one line, what was sent (its long list stays in the card that asked)
    if tool == "order_quote" { let first = q.lines().next().unwrap_or("").trim(); let what = first.strip_prefix("Send ").and_then(|r| r.split(" to Backplane").next()).unwrap_or(first);
        return if matches!(answer, "accept" | "session") { format!("Sent for a quote: {what}") } else { format!("Not sent: {what}") } }
    if kind == "input" { let first = q.lines().next().unwrap_or(q).chars().take(200).collect::<String>(); format!("{} → {}", first.trim(), if answer.trim().is_empty() { "dismissed" } else { answer.trim() }) }
    else { format!("{}: {tool} {}", match answer { "accept" => "Allowed", "session" => "Allowed for this session", _ => "Denied" }, q.chars().take(160).collect::<String>()) }
}

/// `BP_MCP_TRACE=<file>`: one line per step of each MCP connection (accepted, head, dispatch, answer, written, closed; an early EOF, a refusal) appended to the file (#1287). Off when unset.
static TRACE: std::sync::OnceLock<Option<std::sync::Mutex<std::fs::File>>> = std::sync::OnceLock::new();
static CID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
fn trace_file() -> Option<&'static std::sync::Mutex<std::fs::File>> { TRACE.get_or_init(|| std::env::var_os("BP_MCP_TRACE").and_then(|p| std::fs::OpenOptions::new().create(true).append(true).open(p).ok()).map(std::sync::Mutex::new)).as_ref() }
/// Whether the trace is on: a line costly to build is built only then.
fn tracing() -> bool { trace_file().is_some() }
pub fn trace(port: u16, cid: u64, what: &str) {
    if let Some(f) = trace_file() { use std::io::Write; let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0); let _ = writeln!(f.lock().unwrap(), "{ms} pid={} port={port} c{cid} {what}", std::process::id()); }
}
/// Half-close the write side and drain until peer EOF (bounded in time and bytes) so closing the socket never emits a
/// Windows Winsock TCP `RST` over an unread HTTP response still sitting in the client's receive buffer (#2240).
async fn finish_close(s: &mut TcpStream) {
    let _ = s.shutdown().await;
    let mut sink = [0u8; 4096];
    let mut drained = 0usize;
    let _ = tokio::time::timeout(Duration::from_millis(500), async {
        while drained < MAX_CLOSE_DRAIN {
            match s.read(&mut sink).await {
                Ok(n) if n > 0 => drained = drained.saturating_add(n),
                _ => break,
            }
        }
    }).await;
}

#[derive(Debug, PartialEq, Eq)]
enum ChunkErr { TooLarge, Bad }

/// Incremental RFC 9112 §7.1 `Transfer-Encoding: chunked` decoder so multi-read bodies decode in O(N).
#[derive(Default)]
struct ChunkDecoder {
    pos: usize,
    out: Vec<u8>,
    in_trailers: bool,
    trailer_start: usize,
}

impl ChunkDecoder {
    /// Advance decoding over `data` (which starts at the beginning of the chunked body).
    /// Returns `Ok(Some(consumed))` when complete (decoded bytes in `self.out`), `Ok(None)` when more bytes are needed,
    /// or `Err(ChunkErr)` if malformed or larger than `max_body`.
    fn feed(&mut self, data: &[u8], max_body: usize) -> Result<Option<usize>, ChunkErr> {
        loop {
            if self.in_trailers {
                if self.pos.saturating_sub(self.trailer_start) > 8192 { return Err(ChunkErr::Bad); }
                if self.pos + 2 > data.len() { return Ok(None); }
                if &data[self.pos..self.pos + 2] == b"\r\n" { return Ok(Some(self.pos + 2)); }
                let Some(t_rel) = data[self.pos..].windows(2).position(|w| w == b"\r\n") else {
                    if data.len().saturating_sub(self.trailer_start) > 8192 { return Err(ChunkErr::Bad); }
                    return Ok(None);
                };
                self.pos += t_rel + 2;
                continue;
            }
            let Some(rel) = data[self.pos..].windows(2).position(|w| w == b"\r\n") else {
                if data.len().saturating_sub(self.pos) > 1024 { return Err(ChunkErr::Bad); }
                return Ok(None);
            };
            let line = std::str::from_utf8(&data[self.pos..self.pos + rel]).map_err(|_| ChunkErr::Bad)?;
            let hex_str = line.split(';').next().unwrap_or("").trim();
            if hex_str.is_empty() || !hex_str.bytes().all(|b| b.is_ascii_hexdigit()) { return Err(ChunkErr::Bad); }
            let sz = usize::from_str_radix(hex_str, 16).map_err(|_| ChunkErr::Bad)?;
            let chunk_start = self.pos + rel + 2;
            if sz == 0 {
                self.pos = chunk_start;
                self.in_trailers = true;
                self.trailer_start = chunk_start;
                continue;
            }
            if self.out.len().checked_add(sz).map_or(true, |n| n > max_body) { return Err(ChunkErr::TooLarge); }
            let Some(end) = chunk_start.checked_add(sz).and_then(|n| n.checked_add(2)) else { return Err(ChunkErr::TooLarge); };
            if data.len() < end { return Ok(None); }
            if &data[chunk_start + sz..end] != b"\r\n" { return Err(ChunkErr::Bad); }
            self.out.extend_from_slice(&data[chunk_start..chunk_start + sz]);
            self.pos = end;
        }
    }
}

#[cfg(test)]
fn decode_chunked(data: &[u8], max_body: usize) -> Result<Option<(Vec<u8>, usize)>, ChunkErr> {
    let mut dec = ChunkDecoder::default();
    Ok(dec.feed(data, max_body)?.map(|consumed| (dec.out, consumed)))
}
/// Every connection is taken (MAX_CONNS): the caller is told so (503 and a JSON-RPC error) instead of a connection closed with nothing said (#1287).
async fn busy(mut s: TcpStream) { let b = error(&Value::Null, -32000, "the hub is busy: too many MCP calls at once; nothing was done, ask again").to_string();
    let _ = tokio::time::timeout(Duration::from_secs(5), s.write_all(format!("HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nRetry-After: 1\r\nConnection: close\r\n\r\n{b}", b.len()).as_bytes())).await; let _ = s.shutdown().await;
    let mut sink = [0u8; 4096]; let _ = tokio::time::timeout(Duration::from_secs(2), async { while matches!(s.read(&mut sink).await, Ok(n) if n > 0) {} }).await; } // the request read and dropped, so the close sends no reset over the answer
pub(super) enum Permission {
    Reply(Value),
    Ask(Value),
}

pub struct Parked { pub thread: String, pub tool: String, pub input: Value, pub id: Value, pub tx: oneshot::Sender<String> }

pub struct Mcp { pub port: u16, pub(crate) secret: String, ag: Weak<Agents>, tools: Vec<Value>, sem: Arc<Semaphore> }

impl Mcp {
    pub async fn start(ag: &Arc<Agents>) -> anyhow::Result<Arc<Mcp>> {
        // The endpoint survives a hub restart: an ACP session is given its MCP URL once, at session/new, and a resume
        // (session/load) never re-sends it — so a new port or secret would leave every resumed session's tools 401ing
        // forever (Nov 30: a restart mid-job killed the running thread's kicad_edit and the agent fell back to editing
        // the board as text). Port and secret are kept in <home>/mcp/endpoint.json and reused; only when the recorded
        // port cannot be bound (another process took it) does the endpoint move, and the file says so.
        let home = ag.hub.cfg.home.clone();
        let file = home.join("mcp").join("endpoint.json");
        let saved: Value = tokio::task::spawn_blocking(move || std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)).await.unwrap_or(Value::Null);
        let want_port = saved["port"].as_u64().and_then(|p| u16::try_from(p).ok()).unwrap_or(0);
        let mut secret = saved["secret"].as_str().filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())).map(str::to_string);
        // a restart that follows a stop within milliseconds can race the old listener's release: the saved port is tried a few
        // times before the endpoint moves (a moved endpoint is a resumed session's tools dead, never taken lightly)
        let mut l = None;
        if want_port != 0 {
            for _ in 0..10 {
                match tokio::net::TcpListener::bind(("127.0.0.1", want_port)).await {
                    Ok(x) => { l = Some(x); break }
                    Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
                }
            }
        }
        if l.is_none() { let mut b = [0u8; 32]; crate::plat::fs::random(&mut b)?; secret = Some(hex::encode(b)); }
        let secret = match secret { Some(s) => s, None => { let mut b = [0u8; 32]; crate::plat::fs::random(&mut b)?; hex::encode(b) } };
        let l = match l { Some(l) => l, None => TcpListener::bind("127.0.0.1:0").await? };
        let port = l.local_addr()?.port();
        let all: Value = serde_json::from_str(TOOLS_JSON)?;
        let tools: Vec<Value> = all["result"]["tools"].as_array().cloned().unwrap_or_default().into_iter().filter(|t| IMPLEMENTED.contains(&sv(t, "name"))).collect();
        let m = Arc::new(Mcp { port, secret, ag: Arc::downgrade(ag), tools, sem: Arc::new(Semaphore::new(MAX_CONNS)) });
        if m.port != want_port || saved["secret"].as_str() != Some(m.secret.as_str()) {
            let (file, body) = (home.join("mcp").join("endpoint.json"), json!({"port": m.port, "secret": m.secret}).to_string());
            let _ = tokio::task::spawn_blocking(move || { let _ = std::fs::create_dir_all(file.parent().unwrap_or(std::path::Path::new("."))); let _ = std::fs::write(&file, body); }).await;
        }
        let mm = m.clone();
        tokio::spawn(async move { loop { let (s, _) = match l.accept().await { Ok(x) => x, Err(e) => { trace(port, 0, &format!("accept error {e}")); continue } }; let cid = CID.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1; trace(port, cid, &format!("accepted ({} free)", mm.sem.available_permits())); let Ok(p) = mm.sem.clone().try_acquire_owned() else { trace(port, cid, "busy: 503"); tokio::spawn(busy(s)); continue }; let m2 = mm.clone(); tokio::spawn(async move { let t0 = std::time::Instant::now(); let r = m2.conn(s, cid).await; trace(port, cid, &format!("closed after {}ms: {:?}", t0.elapsed().as_millis(), r.as_ref().err())); drop(p) }); } });
        Ok(m)
    }
    pub fn seg(thread: &str, gen: &str) -> String { if gen.is_empty() { thread.to_string() } else { format!("{thread}.{gen}") } }
    /// The thread's endpoint without its key, and the key (sent as `Authorization: Bearer`): what a command line may carry and what it may not (F-009).
    pub fn bare_url(&self, thread: &str, gen: &str) -> String { format!("http://127.0.0.1:{}/mcp/{}", self.port, Mcp::seg(thread, gen)) }
    pub fn key(&self, thread: &str, gen: &str) -> String { mcp_key(&self.secret, &Mcp::seg(thread, gen)) }
    /// Hub.mcp_url.g
    pub fn url(&self, thread: &str, gen: &str) -> String { let seg = Mcp::seg(thread, gen); format!("http://127.0.0.1:{}/mcp/{seg}?k={}", self.port, mcp_key(&self.secret, &seg)) }

    async fn conn(self: Arc<Self>, mut s: TcpStream, cid: u64) -> anyhow::Result<()> {
        let port = self.port;
        let _ = s.set_nodelay(true);
        let mut buf: Vec<u8> = Vec::new(); let mut tmp = [0u8; 8192];
        let mut req_n: u64 = 0;
        let reply = |status: &str, body: &str, close: bool, extra: &str| {
            let conn_hdrs = if close {
                "Connection: close\r\n".to_string()
            } else {
                format!("Connection: keep-alive\r\nKeep-Alive: timeout={KEEP_ALIVE_ADVERTISE_S}\r\n")
            };
            format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-cache\r\n{extra}{conn_hdrs}\r\n{body}", body.len())
        };
        loop {
            let idle = if req_n == 0 { Duration::from_secs(30) } else { Duration::from_secs(KEEP_ALIVE_IDLE_S) };
            let (head_len, method, target, clen, chunked, expect_100, bearer, close) = loop {
                if !buf.is_empty() {
                    let mut hs = [httparse::EMPTY_HEADER; MAX_HEADERS]; let mut r = httparse::Request::new(&mut hs);
                    match r.parse(&buf) {
                        Ok(httparse::Status::Complete(l)) => {
                            let chunked = r.headers.iter().filter(|h| h.name.eq_ignore_ascii_case("transfer-encoding")).filter_map(|h| std::str::from_utf8(h.value).ok()).any(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case("chunked")));
                            let mut has_cl = false;
                            let mut cl: Option<usize> = None;
                            let mut bad_cl = false;
                            for h in r.headers.iter().filter(|h| h.name.eq_ignore_ascii_case("content-length")) {
                                has_cl = true;
                                match std::str::from_utf8(h.value).ok().and_then(|v| v.trim().parse::<usize>().ok()) {
                                    Some(n) if cl.map_or(true, |prev| prev == n) => cl = Some(n),
                                    _ => { bad_cl = true; break }
                                }
                            }
                            if !chunked && bad_cl {
                                trace(port, cid, "400 bad content-length");
                                let _ = tokio::time::timeout(Duration::from_secs(5), s.write_all(reply("400 Bad Request", &error(&Value::Null, -32600, "invalid Content-Length header").to_string(), true, "").as_bytes())).await;
                                finish_close(&mut s).await;
                                return Ok(())
                            }
                            let expect_100 = r.version == Some(1) && r.headers.iter().filter(|h| h.name.eq_ignore_ascii_case("expect")).filter_map(|h| std::str::from_utf8(h.value).ok()).any(|v| v.trim().eq_ignore_ascii_case("100-continue"));
                            let bearer = r.headers.iter().find(|h| h.name.eq_ignore_ascii_case("authorization")).and_then(|h| std::str::from_utf8(h.value).ok()).and_then(bearer_of).unwrap_or_default();
                            let mut has_close = chunked && has_cl; // RFC 9112 §6.3: close after response when both TE and CL are sent
                            let mut has_keep = false;
                            for h in r.headers.iter().filter(|h| h.name.eq_ignore_ascii_case("connection")) {
                                if let Ok(v) = std::str::from_utf8(h.value) {
                                    for t in v.split(',') {
                                        let t = t.trim();
                                        if t.eq_ignore_ascii_case("close") { has_close = true; }
                                        else if t.eq_ignore_ascii_case("keep-alive") { has_keep = true; }
                                    }
                                }
                            }
                            // RFC 9112 §9.3: HTTP/1.1 is persistent by default unless `Connection: close` is sent.
                            let keep_alive = match r.version { Some(1) => !has_close, _ => has_keep && !has_close };
                            break (l, r.method.unwrap_or("").to_string(), r.path.unwrap_or("").to_string(), cl.unwrap_or(0), chunked, expect_100, bearer, !keep_alive)
                        }
                        Ok(_) => {}
                        Err(httparse::Error::TooManyHeaders) => {
                            trace(port, cid, "431 too many headers");
                            let _ = tokio::time::timeout(Duration::from_secs(5), s.write_all(reply("431 Request Header Fields Too Large", &error(&Value::Null, -32600, "too many request headers").to_string(), true, "").as_bytes())).await;
                            finish_close(&mut s).await;
                            return Ok(())
                        }
                        Err(e) => {
                            trace(port, cid, &format!("BAD HEAD {e}"));
                            let _ = tokio::time::timeout(Duration::from_secs(5), s.write_all(reply("400 Bad Request", &error(&Value::Null, -32600, "malformed HTTP request").to_string(), true, "").as_bytes())).await;
                            finish_close(&mut s).await;
                            return Ok(())
                        }
                    }
                    if buf.len() > 16384 && !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        trace(port, cid, "431 headers too large");
                        let _ = tokio::time::timeout(Duration::from_secs(5), s.write_all(reply("431 Request Header Fields Too Large", &error(&Value::Null, -32600, "request headers too large").to_string(), true, "").as_bytes())).await;
                        finish_close(&mut s).await;
                        return Ok(())
                    }
                }
                let n = match tokio::time::timeout(idle, s.read(&mut tmp)).await {
                    Ok(Ok(n)) => n,
                    Ok(Err(e)) => return Err(e.into()),
                    Err(_) if req_n > 0 && buf.is_empty() => { let _ = s.shutdown().await; return Ok(()) }
                    Err(e) => return Err(e.into()),
                };
                if n == 0 {
                    if req_n == 0 || !buf.is_empty() { trace(port, cid, &format!("EOF in head after {} bytes", buf.len())); }
                    return Ok(())
                }
                buf.extend_from_slice(&tmp[..n]);
            };
            req_n += 1;
            trace(port, cid, &format!("head {method} {} clen={clen} chunked={chunked} close={close} got={}", target.split('?').next().unwrap_or(""), buf.len() - head_len));
            let (path, query) = target.split_once('?').unwrap_or((&target, ""));
            let seg = path.strip_prefix("/mcp/").unwrap_or("");
            // the key rides in `Authorization: Bearer` (Codex: its argv never carries it, F-009) or, for a client that can only hold a URL, in `?k=`
            let k = if bearer.is_empty() { query.split('&').find_map(|p| p.strip_prefix("k=")).unwrap_or("") } else { bearer.as_str() };
            if seg.is_empty() || !same(k, &mcp_key(&self.secret, seg)) {
                trace(port, cid, &format!("401 seg={seg} keylen={}", k.len()));
                let _ = tokio::time::timeout(Duration::from_secs(5), s.write_all(reply("401 Unauthorized", &error(&Value::Null, -32001, "unauthorized: this MCP URL's key is not the thread's").to_string(), true, "").as_bytes())).await;
                finish_close(&mut s).await;
                return Ok(())
            }
            if !chunked && clen > MAX_BODY {
                trace(port, cid, &format!("413 clen={clen}"));
                let _ = tokio::time::timeout(Duration::from_secs(5), s.write_all(reply("413 Payload Too Large", &error(&Value::Null, -32600, "the request is too large").to_string(), true, "").as_bytes())).await;
                finish_close(&mut s).await;
                return Ok(())
            }
            if expect_100 && method == "POST" {
                let _ = tokio::time::timeout(Duration::from_secs(5), s.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")).await;
            }
            let body = if chunked {
                let mut dec = ChunkDecoder::default();
                loop {
                    match dec.feed(&buf[head_len..], MAX_BODY) {
                        Ok(Some(consumed)) => {
                            buf.drain(..head_len + consumed);
                            break String::from_utf8_lossy(&dec.out).into_owned();
                        }
                        Ok(None) => {
                            if buf.len().saturating_sub(head_len) > MAX_CHUNKED_RAW {
                                trace(port, cid, "413 chunked raw cap");
                                let _ = tokio::time::timeout(Duration::from_secs(5), s.write_all(reply("413 Payload Too Large", &error(&Value::Null, -32600, "the request is too large").to_string(), true, "").as_bytes())).await;
                                finish_close(&mut s).await;
                                return Ok(())
                            }
                            let n = tokio::time::timeout(Duration::from_secs(30), s.read(&mut tmp)).await??;
                            if n == 0 { trace(port, cid, &format!("EOF in chunked body after {} bytes", buf.len() - head_len)); return Ok(()) }
                            buf.extend_from_slice(&tmp[..n]);
                        }
                        Err(ChunkErr::TooLarge) => {
                            trace(port, cid, "413 chunked");
                            let _ = tokio::time::timeout(Duration::from_secs(5), s.write_all(reply("413 Payload Too Large", &error(&Value::Null, -32600, "the request is too large").to_string(), true, "").as_bytes())).await;
                            finish_close(&mut s).await;
                            return Ok(())
                        }
                        Err(ChunkErr::Bad) => {
                            trace(port, cid, "400 bad chunked body");
                            let _ = tokio::time::timeout(Duration::from_secs(5), s.write_all(reply("400 Bad Request", &error(&Value::Null, -32600, "malformed chunked request body").to_string(), true, "").as_bytes())).await;
                            finish_close(&mut s).await;
                            return Ok(())
                        }
                    }
                }
            } else {
                while buf.len() < head_len + clen { let n = tokio::time::timeout(Duration::from_secs(30), s.read(&mut tmp)).await??; if n == 0 { trace(port, cid, &format!("EOF in body at {}/{clen}", buf.len() - head_len)); return Ok(()) } buf.extend_from_slice(&tmp[..n]) }
                let b = String::from_utf8_lossy(&buf[head_len..head_len + clen]).into_owned();
                buf.drain(..head_len + clen);
                b
            };
            if method != "POST" {
                // MCP Streamable HTTP clients probe GET (SSE stream) or DELETE (session end): answer 405 Method Not Allowed instead of 401 so they do not treat the server as unauthorized/disconnected.
                trace(port, cid, &format!("405 {method} seg={seg}"));
                let msg = if method == "HEAD" { String::new() } else { error(&Value::Null, -32600, "method not allowed: use POST").to_string() };
                if let Err(e) = s.write_all(reply("405 Method Not Allowed", &msg, close, "Allow: POST\r\n").as_bytes()).await { trace(port, cid, &format!("WRITE FAILED {e}")); return Err(e.into()) }
                if close { finish_close(&mut s).await; return Ok(()) }
                continue;
            }
            let (thread, gen) = seg.split_once('.').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((seg.to_string(), String::new()));
            if tracing() { let o: Value = serde_json::from_str(&body).unwrap_or(Value::Null); trace(port, cid, &format!("dispatch {seg} {} {}", sv(&o, "method"), o.pointer("/params/name").and_then(Value::as_str).unwrap_or(""))); }
            let t0 = std::time::Instant::now();
            let out = self.handle(&thread, &gen, &body, &mut s).await;
            let txt = match &out { Some(v) => reply("200 OK", &v.to_string(), close, ""), None => reply("202 Accepted", "", close, "") };
            if tracing() { trace(port, cid, &format!("answer after {}ms: {}", t0.elapsed().as_millis(), match &out { Some(v) => format!("200 {}b {}", v.to_string().len(), v.to_string().chars().take(160).collect::<String>()), None => "202 (none)".into() })); }
            if let Err(e) = s.write_all(txt.as_bytes()).await { trace(port, cid, &format!("WRITE FAILED {e}")); return Err(e.into()) }
            trace(port, cid, "written");
            if close { finish_close(&mut s).await; return Ok(()) }
        }
    }

    /// The initial provider payload. Discovery and authorization use the complete
    /// thread-specific catalog, including tools omitted from this projection.
    pub async fn list_tools(&self, ag: &Arc<Agents>, thread: &str) -> Vec<Value> {
        let (tools, compact, kicad) = self.catalog(ag, thread).await;
        if !compact { return tools }
        let parts = match crate::mcpx::svc::get() { Some(m) => m.pcbparts().await, None => true };
        super::discovery::initial(tools, kicad, parts)
    }

    async fn catalog(&self, ag: &Arc<Agents>, thread: &str) -> (Vec<Value>, bool, bool) {
        let mut tools = self.tools.clone();
        if let Some(driver) = crate::term::driver::get(&ag.hub) {
            let owner = crate::term::driver::browser_owner(&ag.hub, thread);
            if !driver.task_block(&owner).await.is_empty() { tools.extend(crate::term::teach::replay_tools()); }
        }
        tools.extend(crate::settings::order::listed(ag, thread).await);
        for s in ag.tool_sets() { tools.extend(s.list(thread)) }
        let (cwd, tier, is_bot, th_hw, th_title, compact) = {
            let w = ag.world().await;
            let cwd = w.cwd(thread);
            let t = w.threads.get(thread);
            let (prov, raw_model, th_hw, th_title) = t
                .map(|t| (t.provider.clone(), t.model.clone(), t.hardware_intent, t.title.clone()))
                .unwrap_or_default();
            let model = crate::settings::models::sanitize_model_now(&prov, &raw_model);
            let tier = super::tier::ModelTier::classify(&prov, &model, &w.setting(super::tier::SETTING_TIER), &w.setting(super::tier::SETTING_FRONTIER_MODELS));
            let is_bot = !w.bot(thread).is_empty();
            (cwd, tier, is_bot, th_hw, th_title, super::discovery::compact(&prov))
        };
        let (alt_tools, has_design, has_ki, has_alt, has_mech, alt_inst, greenfield, hw_intent) = if cwd.is_empty() {
            (AltiumTools::None, false, false, false, false, false, false, th_hw || super::prompt::has_hardware_intent(&th_title))
        } else {
            let main = crate::files::kicad::canonical::main_of(&cwd);
            let altium_override = ag.host.altium_installed;
            let cad = if let Some(c) = super::prompt::read_cad_cached(&main) {
                c
            } else {
                let m = main.clone();
                tokio::task::spawn_blocking(move || super::prompt::read_cad(&m)).await.unwrap_or_else(|_| super::prompt::CadProjects { canonical: Default::default(), kicad: vec![], altium: vec![] })
            };
            let has_alt = cad.has_altium();
            let has_ki = cad.has_kicad();
            let (has_mech, greenfield, intent_hw) = {
                let m = main.clone();
                tokio::task::spawn_blocking(move || {
                    (
                        super::prompt::has_mech_files(&m),
                        !is_bot && super::prompt::is_greenfield_project(&m),
                        super::prompt::intent_md_has_hardware_intent(&m),
                    )
                }).await.unwrap_or((false, false, false))
            };
            let hw_intent = th_hw || intent_hw || super::prompt::has_hardware_intent(&th_title);
            let installed = if has_alt || has_ki { false } else {
                altium_override.unwrap_or_else(crate::files::altium::live::installed)
            };
            let at = altium_tools_for(has_alt, has_ki, installed);
            let hd = if !cad.canonical.pcb.is_empty() || !cad.canonical.sch.is_empty() {
                true
            } else if main != cwd {
                let c2 = if let Some(c) = super::prompt::read_cad_cached(&cwd) { c } else {
                    let cw = cwd.clone();
                    tokio::task::spawn_blocking(move || super::prompt::read_cad(&cw)).await.unwrap_or_else(|_| super::prompt::CadProjects { canonical: Default::default(), kicad: vec![], altium: vec![] })
                };
                !c2.canonical.pcb.is_empty() || !c2.canonical.sch.is_empty()
            } else { false };
            (at, hd, has_ki, has_alt, has_mech, installed, greenfield, hw_intent)
        };
        let hardware_active = has_ki || has_alt || has_mech || greenfield || hw_intent;
        let kicad_active = has_ki || (!has_alt && hardware_active);
        let project = cwd.clone();
        if !project.is_empty() && tokio::task::spawn_blocking(move || crate::files::kicad::project::circuit_entry(std::path::Path::new(&project)).is_some()).await.unwrap_or(false) {
            tools.push(tscircuit_def());
        }
        match alt_tools {
            AltiumTools::All => {}
            AltiumTools::WriteOnly => tools.retain(|t| { let n = sv(t, "name"); !n.starts_with("altium_") || n == "altium_write" }),
            AltiumTools::None => tools.retain(|t| !sv(t, "name").starts_with("altium_")),
        }
        // a thread of a project with a board/schematic, or a greenfield/hardware-intent thread, gets `kicad_edit` and `viewer_render` eagerly
        if has_design || greenfield || hw_intent { always_load(&mut tools, "kicad_edit"); always_load(&mut tools, "viewer_render"); }
        if has_design {
            // and `kicad_sim` (kicad/ksim.rs) where the KiCad runtime simulates
            if crate::files::kicad::ksim_tool::available(ag).await { tools.push(crate::files::kicad::ksim_tool::def()) } }
        // SolidCraft's tools (agents/solidcad.rs): all of them where the project has something mechanical (or nothing yet), else the two entry tools
        if let Some(cad) = super::solidcad::get() { cad.filter(thread, &mut tools).await }
        tools.extend(super::blender::tools());
        tools.extend(super::sexcrandr::tools());
        // Frontier tier: progressive disclosure (`harness_guide`), omit dead CAD tools on pure software projects, keep full hardware tools on CAD/greenfield/hardware-intent threads
        if tier.is_frontier() { super::harness_guide::compact_tools_for_frontier(&mut tools, kicad_active, has_alt, has_mech || hardware_active, alt_inst); }
        if pilot::enabled(ag).await { tools.push(pilot::definition()); }
        if kicad_code::enabled(ag).await && tools.iter().any(|t| t["name"] == "kicad_edit") {
            tools.push(kicad_code::definition());
            always_load(&mut tools, "kicad_code");
        }
        if compact { super::discovery::add(&mut tools); }
        if !compact { kicad_code::compact(&mut tools); }
        (tools, compact, kicad_active)
    }

    /// Mcp.text: one JSON-RPC message from an agent of `thread`; None: a notification (no reply).
    pub async fn handle(&self, thread: &str, gen: &str, body: &str, sock: &mut TcpStream) -> Option<Value> {
        let Ok(o) = serde_json::from_str::<Value>(body) else { return Some(error(&Value::Null, -32700, "parse error")) };
        let id = o.get("id").cloned().unwrap_or(Value::Null); let p = o.get("params").cloned().unwrap_or(Value::Null);
        let Some(ag) = self.ag.upgrade() else { return o.get("id").map(|_| error(&id, -32000, "the hub's agents are not running: nothing was done")) }; // a request is answered, never left empty
        match sv(&o, "method") {
            "initialize" => { let pv = if sv(&p, "protocolVersion").is_empty() { "2025-06-18" } else { sv(&p, "protocolVersion") }; Some(result(&id, json!({"protocolVersion":pv,"capabilities":{"tools":{}},"serverInfo":{"name":"backplane","version":ag.hub.cfg.version},"instructions":"Backplane hardware & workspace tools. Required for hardware/CAD tasks: KiCad PCB/schematic editing (kicad_edit, kicad_ipc, kicad_ipc_status, kicad_select), SolidCraft 3D parametric CAD (solidcraft_*), SexyRendr photoreal PCB renders (sexcrandr_*, read sexcrandr), Blender product shots (blender_*, read blender-render), visual rendering & viewer (viewer_render, viewer_show), domain guides (harness_guide), plus threads, terminals, secrets, and browser preview."}))) }
            "tools/list" => { let tools = self.list_tools(&ag, thread).await; Some(result(&id, json!({"tools":tools}))) }
            "tools/call" => self.call(&ag, thread, gen, &id, &p, sock).await,
            "ping" => Some(result(&id, json!({}))),
            // the stdio wrapper and Claude's headersHelper for the thread's own MCP servers (mcpx/run.rs): never listed as tools, answered only to this agent process
            m if m.starts_with("backplane/mcp_") => {
                let Some(x) = crate::mcpx::svc::get() else { return Some(error(&id, -32000, "MCP is not running on this hub")) };
                if !gen.is_empty() && ag.gen_of(thread).map_or(true, |g| g != gen) && m != "backplane/mcp_used" && m != "backplane/mcp_failed" { return Some(error(&id, -32000, "stale process: this agent process is no longer the thread's")) }
                let sid = sv(&p, "id");
                let r = match m { "backplane/mcp_spec" => x.spec(thread, sid).await, "backplane/mcp_headers" => x.headers(thread, sid).await,
                    "backplane/mcp_auth_refresh" => x.auth_for_call(thread, &p, !gen.is_empty()).await,
                    "backplane/mcp_used" => { x.used(sid, sv(&p, "tool"), p["ok"] != false, sv(&p, "error")); Ok(json!({})) }
                    "backplane/mcp_failed" => { x.failed(sid, sv(&p, "error"), sv(&p, "stderr")); Ok(json!({})) }
                    _ => Err("unknown method".to_string()) };
                Some(match r { Ok(v) => result(&id, v), Err(e) => error(&id, -32000, &e) })
            }
            // a notification (no id) gets no reply (202); a request for a method this server does not have gets JSON-RPC's error, never an empty answer (#1287)
            m if m.starts_with("notifications/") || o.get("id").is_none() => None,
            m => Some(error(&id, -32601, &format!("method not found: {m}"))),
        }
    }

    async fn call(&self, ag: &Arc<Agents>, thread: &str, gen: &str, id: &Value, p: &Value, sock: &mut TcpStream) -> Option<Value> {
        // Resolve once before every rule, permission, mailroom, remote and write
        // check. No recursive dispatch and no separate execution path.
        let (discovery, compact, _) = self.catalog(ag, thread).await;
        let p = if sv(p, "name") == "tool_call" && compact {
            let Some(target) = super::discovery::target(&discovery, &p["arguments"]) else {
                return Some(result(id, shaped(false, &json!({"error":"unknown tool"}))))
            };
            target
        } else { p };
        let name = sv(p, "name");
        let mut a = p.get("arguments").cloned().unwrap_or(Value::Null);
        let caller = gate::Caller { server:self, ag, thread, gen };
        if let Err(d) = caller.authorize(name, &mut a, &discovery, None).await {
            let reason = d.body.as_str().unwrap_or_else(|| sv(&d.body, "error"));
            if name == "permission_prompt" { return Some(result(id, perm_text(&perm_deny(reason)))) }
            let mut body = if matches!(name, "thread_launch" | "delegate_task") && matches!(d.code, Some("enterprise_provider_blocked" | "enterprise_model_blocked")) {
                ag.launch_error(&a, sv(&a, "provider"), reason.to_string()).await
            } else { d.body };
            if let Some(code) = d.code { body["errorCode"] = json!(code); }
            return Some(result(id, shaped(false, &body)));
        }
        if name == "permission_prompt" {
            let verdict = match Self::permission(ag, thread, &a).await {
                Permission::Reply(v) => v,
                Permission::Ask(ev) if !gen.is_empty() => {
                    let (agent, request) = (ag.clone(), id.clone());
                    let (ok, body) = human::interactive(ag, thread, gen, name, async move {
                        let input = &a["input"];
                        match agent.wait_for_answer(ev, input.clone(), request).await {
                            Ok(answer) => (true, perm_verdict(sv(&a, "tool_name"), input, &answer)),
                            Err(e) => fail(&e),
                        }
                    }).await;
                    return Some(result(id, shaped(ok, &body)));
                }
                Permission::Ask(ev) => {
                    let input = &a["input"];
                    tokio::select! {
                        r = ag.wait_for_answer(ev, input.clone(), id.clone()) => match r {
                            Ok(answer) => perm_verdict(sv(&a, "tool_name"), input, &answer),
                            Err(e) => perm_deny(&e),
                        },
                        _ = disconnected(sock) => return None,
                    }
                }
            };
            return Some(result(id, perm_text(&verdict)))
        }
        if name == super::ask::TOOL {
            let (agent, th, request) = (ag.clone(), thread.to_owned(), id.clone());
            let call = async move { Self::ask_user(&agent, &th, &request, &a).await };
            let (ok, body) = if gen.is_empty() {
                tokio::select! {
                    r = call => r,
                    _ = disconnected(sock) => return None,
                }
            } else { human::interactive(ag, thread, gen, name, call).await };
            let mut res = result(id, shaped(ok, &body));
            if let Some(block) = ag.ride_take(thread).await {
                if let Some(arr) = res.pointer_mut("/result/content").and_then(Value::as_array_mut) {
                    arr.push(json!({"type":"text","text":block}));
                }
            }
            return Some(res)
        }
        // a thread or a machine elsewhere (agents/far.rs): asked there, as a signed request, only over a link that is one of the owner's own
        if let Some((ok, body)) = ag.far_route(thread, name, &a).await { return Some(result(id, shaped(ok, &body))) }
        // a tool that needs a local thing (a board, a file of a project) asked by a thread of no project here: what it names is on another machine (agents/far.rs)
        if let Some(why) = ag.not_here(thread, name, &a).await { return Some(result(id, shaped(false, &json!({"error": why})))) }
        let (ok, body) = match name {
            "kicad_code" => kicad_code::run(&caller, &a, sock).await,
            "code_run" => pilot::run(&caller, &a, sock).await,
            n if gate::local_read(n) => caller.read(n, &a).await,
            "tool_search" => super::discovery::search(&discovery, &a),
            super::harness_guide::TOOL_NAME => super::harness_guide::call(ag, thread, &a).await,
            n if n.starts_with("blender_") => { let cwd = ag.world().await.cwd(thread); super::blender::call(&ag.hub, &cwd, name, &a).await },
            n if n.starts_with("sexcrandr_") => { let cwd = ag.world().await.cwd(thread); super::sexcrandr::call(&ag.hub, &cwd, name, &a).await },
            "machine_list" => ag.tool_machines(thread).await,
            "orchestrator_capabilities" => ag.tool_caps(thread).await,
            // the exact model ids and efforts per agent, so a loose name ("sol6.2medium") is never passed on as a model (settings/model_find.rs)
            "model_list" => (true, crate::settings::model_find::listing(&crate::settings::models::info_value(), sv(&a, "provider"), sv(&a, "query"))),
            "review_comment" => ag.tool_review_comment(thread, &a).await,
            "review_comments" => ag.tool_review_comments(thread).await,
            "work_run" => ag.tool_work_run(thread, &a).await,
            "work_watch" => ag.tool_work_watch(thread, &a).await,
            "work_list" => ag.tool_work_list(thread).await,
            "work_cancel" => ag.tool_work_cancel(thread, &a).await,
            "work_unwatch" => ag.tool_work_unwatch(thread, &a).await,
            "account_list" => ag.tool_accounts(thread, &a).await,
            "lock_acquire" => ag.tool_lock_acquire(thread, &a).await,
            "lock_release" => ag.tool_lock_release(thread, &a).await,
            "lock_cancel" => ag.tool_lock_cancel(thread, &a).await,
            "lock_list" => ag.tool_lock_list().await,
            "thread_launch" => ag.tool_launch(thread, &a).await,
            "delegate_task" => ag.tool_delegate(thread, &a).await,
            "task_status" => ag.tool_task_status(thread, &a).await,
            "task_cancel" => ag.tool_task_cancel(thread, &a).await,
            "thread_send" => ag.tool_send(thread, &a).await,
            "thread_reply" => ag.tool_reply(thread, &a).await, // #1304: said to the person now, in the thread, while the turn goes on
            "thread_update" => ag.tool_update(thread, &a).await,
            "thread_wait" => ag.tool_wait(thread, &a).await,
            "thread_interrupt" => ag.tool_interrupt(thread, &a).await,
            "thread_settle" => ag.tool_settle(thread, &a).await,
            // main's canonical copy, one holder for writes (taken when free; the holder is named to any other); a saved document is committed straight to main (agents/design.rs)
            "kicad_ipc" => ag.tool_kicad_ipc(thread, &a).await,
            "kicad_edit" => ag.tool_kicad_edit(thread, &a).await,
            // (a simulation may run for minutes: when the agent hangs up, its turn interrupted, the call is dropped, and a run that is
            // out is stopped in KiCad by the drop (ksim::Running) instead of running on to its limit with nobody to answer)
            "kicad_sim" => { let run = ag.tool_kicad_sim(thread, &a); tokio::pin!(run); let mut probe = [0u8; 1];
                loop { tokio::select! { r = &mut run => break r, r = sock.read(&mut probe) => if matches!(r, Ok(0) | Err(_)) { return None } } } }
            "kicad_bring_back" => ag.tool_bring_back(thread, &a).await,
            // the person's KiCad (and Backplane's viewers) select what the agent names (kicad/xprobe.rs), as a reference clicked in the chat does
            "kicad_select" => { let mut p = a.clone(); p["project"] = json!(crate::files::kicad::canonical::route(sv(&a, "path"))); match crate::files::kicad::xprobe::select(&ag.hub, &p).await { Ok(v) => (true, v), Err(e) => fail(&e) } }
            // the person's running Altium Designer (Windows): a DelphiScript run in it (altium/live.rs)
            "altium_status" => match crate::files::altium::live::run(crate::files::altium::live::STATUS_SCRIPT, 30).await {
                Ok(r) if r.ok => (true, json!({"running": true, "status": r.output})),
                Ok(r) => (false, r.json()),
                Err(e) => fail(&e) },
            "altium_script" => {
                let t = a.get("timeout").and_then(Value::as_u64).unwrap_or(60).clamp(5, 600) as u32;
                match crate::files::altium::live::run(sv(&a, "script"), t).await { Ok(r) => (r.ok, r.json()), Err(e) => fail(&e) } }
            // Altium files written directly, no Altium needed (altium/write): the thread's project folder (main's copy for design
            // files), a sheet's lock as a direct write takes it, the turn's snapshot first
            "altium_write" => {
                let Some(root) = crate::files::root_of(&ag.hub, thread).await else { return Some(result(id, shaped(false, &json!({"error":"this thread has no project folder"})))) };
                let root = root.to_string_lossy().into_owned();
                let targets = crate::files::altium::write::spec::targets(&a);
                let base = crate::files::kicad::canonical::direct(&root, targets.first().map(|s| s.as_str()).unwrap_or("x.SchDoc")).0;
                let mut gate = None;
                for t in &targets {
                    if let Some(doc) = ag.files_doc(thread, t).await { if let Err(why) = ag.doc_gate(thread, &doc).await { gate = Some(why); break } }
                }
                if gate.is_none() { let ts: Vec<&str> = targets.iter().map(|s| s.as_str()).collect(); gate = ag.files_write_guard(thread, &ts).await.err(); }
                match gate {
                    Some(why) => fail(&why),
                    None => {
                        // a document the person's Altium has open: refused with unsaved edits, else closed now and reopened after
                        let paths = crate::files::altium::write::spec::target_paths(&a, std::path::Path::new(&base));
                        // one Altium session from the check to the reopen: no script runs between the close and the write
                        let live = crate::files::altium::live::session(120).await;
                        match live {
                            Err(why) => fail(&why),
                            Ok(ss) => match crate::files::altium::live::before_write(&ss, &paths).await {
                                Err(why) => fail(&why),
                                Ok(open) => {
                                    let spec = a.clone();
                                    let ran = tokio::task::spawn_blocking(move || crate::files::altium::write::spec::run(&spec, std::path::Path::new(&base))).await;
                                    match ran {
                                        Ok(Ok((v, _written))) => { let added = crate::files::altium::write::spec::project_added(&v); let mut out = crate::files::altium::live::after_write(&ss, v, &open, &added).await; if let (Some(n), Some(o)) = (altium_next(&a), out.as_object_mut()) { o.insert("next".into(), json!(n)); } if let (Some(lint), Some(o)) = (altium_schdoc_lint(&a), out.as_object_mut()) { o.insert("schematic_lint".into(), lint); } (true, out) }
                                        Ok(Err(e)) => { let _ = crate::files::altium::live::after_write(&ss, json!({}), &open, &[]).await; fail(&e) }
                                        Err(e) => { let _ = crate::files::altium::live::after_write(&ss, json!({}), &open, &[]).await; fail(&e.to_string()) }
                                    }
                                }
                            },
                        }
                    }
                }
            }
            "kicad_ipc_status" => match crate::files::kicad::ipc::kicad_ipc_status_in(&ag.hub, Some(thread), &crate::files::kicad::canonical::route(sv(&a, "path"))).await { Ok(v) => (true, v), Err(e) => fail(&e) },
            "kicad_export10" => crate::files::export10::mcp(&ag.hub, &crate::files::kicad::canonical::route(sv(&a, "path")), a.get("force").and_then(Value::as_bool).unwrap_or(false)).await,
            "settings_inspect" => crate::settings::proposal::tool_inspect(&ag.hub, &ag.host.models).await,
            "settings_propose" => { let now = now_s(); let id = hub_id("settings", now, ag.seq_n()); crate::settings::proposal::tool_propose(ag, thread, &ag.host.models, &a, now, &id).await }
            "secret_request" => crate::settings::secret::tool_request(&ag.hub, thread, &a).await,
            "secret_list" => crate::settings::secret::tool_list(),
            "secret_run" => { let cwd = ag.world().await.cwd(thread); crate::settings::secret::tool_run(thread, &cwd, &a).await }
            "order_review" | "order_ask" | "order_quote" | "order_status" | "order_cancel" => crate::settings::order::call(ag, thread, name, &a).await,
            "task_pause" => {
                let (hub, th) = (ag.hub.clone(), thread.to_owned());
                human::interactive(ag, thread, gen, name, async move {
                    crate::term::tools::call(&hub, &th, "task_pause", &a).await.unwrap_or_else(|| fail("unknown tool"))
                }).await
            }
            n if crate::term::tools::NAMES.contains(&n) => crate::term::tools::call(&ag.hub, thread, n, &a).await.unwrap_or_else(|| fail("unknown tool")),
            "viewer_show" => if a.get("render").and_then(Value::as_bool) == Some(true) { ag.viewer_show_and_render(thread, &a).await } else { ag.viewer_show(thread, sv(&a, "path"), sv(&a, "kind"), true, true).await },
            "tscircuit_export" => {
                let root = ag.world().await.cwd(thread);
                let path = std::path::Path::new(&root).join(sv(&a, "path"));
                let path = path.to_string_lossy();
                let revision = crate::files::kicad::tscircuit::project_revision(&root).await;
                let cli = crate::update::tsci::prepare(&ag.hub, &root).await;
                let result = match revision {
                    Ok(rev) => crate::files::kicad::tscircuit::artifact_for(&ag.hub.cfg.home, &root, &path, &rev, sv(&a, "format"), &cli).await,
                    Err(error) => Err(error),
                };
                match result {
                    Ok(file) => match crate::files::kicad::tscircuit::checks(&file).await {
                        Ok(checks) => (true, json!({"path": file, "checks": checks})),
                        Err(error) => (false, json!({"path":file, "error":error})),
                    },
                    Err(error) => (false, json!({"error":error})),
                }
            }
            "viewer_render" => ag.viewer_render(thread, &a).await,
            n if ag.tool_sets().iter().any(|s| s.owns(n)) => {
                // a board or schematic written/renamed/deleted directly holds its document's lock and refuses over unsaved KiCad edits
                let gate = if matches!(n, "files_write" | "files_rename" | "files_delete") {
                    let mut g = None;
                    for field in ["path", "to"] {
                        let rel = sv(&a, field);
                        if !rel.is_empty() {
                            if let Some(doc) = ag.files_doc(thread, rel).await {
                                if let Err(why) = ag.doc_gate(thread, &doc).await { g = Some(why); break }
                            }
                        }
                    }
                    g
                } else { None };
                // #1163: a write of the project's files is snapshotted first (the turn's first), and refused for a design file in a review (snapguard.rs)
                let gate = match gate { Some(g) => Some(g), None if matches!(n, "files_write" | "files_mkdir" | "files_rename" | "files_delete") => ag.files_write_guard(thread, &[sv(&a, "path"), sv(&a, "to")]).await.err(), None => None };
                match gate { Some(why) => fail(&why), None => {
                    let s = ag.tool_sets().into_iter().find(|s| s.owns(n)).unwrap();
                    let (th, tool) = (thread.to_owned(), n.to_owned());
                    human::interactive(ag, thread, gen, n, async move { s.call(&th, &tool, &a).await }).await
                } }
            }
            _ => fail("unknown tool"),
        };
        let mut res = result(id, shaped(ok, &body));
        if let Some(block) = ag.ride_take(thread).await { if let Some(a) = res.pointer_mut("/result/content").and_then(Value::as_array_mut) { a.push(json!({"type":"text","text":block})) } }
        Some(res)
    }

    /// Claude's control stream uses the same policy, mailroom, grants and card
    /// as a direct permission_prompt. No per-tool MCP clock runs on this path.
    pub(super) async fn claude_permission(&self, ag: &Arc<Agents>, thread: &str, mut a: Value) -> Permission {
        let gen = ag.gen_of(thread).unwrap_or_default();
        let caller = gate::Caller { server: self, ag, thread, gen: &gen };
        let (catalog, _, _) = self.catalog(ag, thread).await;
        if let Err(d) = caller.authorize("permission_prompt", &mut a, &catalog, None).await {
            return Permission::Reply(perm_deny(d.body.as_str().unwrap_or_else(|| sv(&d.body, "error"))));
        }
        Self::permission(ag, thread, &a).await
    }

    async fn permission(ag: &Arc<Agents>, thread: &str, a: &Value) -> Permission {
        if let Some(m) = ag.mailroom() {
            if let Some(v) = m.permit(thread, sv(a, "tool_name"), &a["input"]).await { return Permission::Reply(v) }
        }
        let tool = sv(a, "tool_name").to_string(); let input = a.get("input").cloned().unwrap_or(Value::Null);
        let now = now_s(); let ask = hub_id("q", now, ag.seq_n());
        let (kind, detail, options) = if super::ask::is_question_tool(&tool) {
            match super::ask::parse_input(&input) {
                Ok((d, spec)) => ("input", d, spec.encode()),
                Err(_) => ("input", perm_card(&input), perm_options(&input)),
            }
        } else if tool == "ExitPlanMode" {
            ("plan", sv(&input, "plan").to_string(), String::new())
        } else {
            ("approval", perm_detail(&input), String::new())
        };
        let (session_allowed, thread_project) = {
            let w = ag.world().await;
            let s_ok = !crate::google::tools::never_auto_approve(&tool) && w.sessions.contains(&(thread.to_string(), tool.clone()));
            let proj = w
                .threads
                .get(thread)
                .map(|t| t.project.clone())
                .filter(|s| !s.trim().is_empty());
            (s_ok, proj)
        };
        if kind == "approval"
            && !crate::google::tools::never_auto_approve(&tool)
            && (session_allowed
                || crate::present::bot_tasks::has_active_timebox_grant(
                    &ag.hub.cfg.home,
                    thread,
                    thread_project.as_deref(),
                    &tool,
                    crate::hub::now_ms(),
                ))
        { // Perm.session_ok: allowed for this session or active time-boxed/project grant
            return Permission::Reply(perm_allow(&input)) }
        let ev = json!({"$":"AskOpened","id":ask,"thread":thread,"kind":kind,"tool":tool,"detail":detail,"options":options,"at":now});
        if kind == "plan" {
            let pend = ag.pending_ev(thread, 1, "", now).await;
            let mut evs = vec![ev, pend];
            let was_once = { let w = ag.world().await; !w.setting(&format!("plan.once.{thread}")).is_empty() };
            if was_once { evs.push(json!({"$":"SettingSet","key":format!("plan.ask.once.{ask}"),"value":"1","at":now})); }
            ag.commit_events(evs).await;
            return Permission::Reply(perm_deny(PLAN_NOTE))
        }
        Permission::Ask(ev)
    }

    async fn ask_user(ag: &Arc<Agents>, thread: &str, id: &Value, a: &Value) -> (bool, Value) {
        let (detail, spec) = match super::ask::parse_input(a) {
            Ok(x) => x,
            Err(why) => return fail(&why),
        };
        let now = now_s();
        let ask = hub_id("q", now, ag.seq_n());
        let ev = json!({"$":"AskOpened","id":ask,"thread":thread,"kind":"input","tool":super::ask::TOOL,"detail":detail,"options":spec.encode(),"at":now});
        match ag.wait_for_answer(ev, a.clone(), id.clone()).await {
            Ok(answer) => (true, super::ask::tool_result(&spec, &answer)),
            Err(e) => fail(&e),
        }
    }
}

async fn disconnected(sock: &mut TcpStream) {
    let mut probe = [0u8; 1];
    while matches!(sock.read(&mut probe).await, Ok(1)) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn hmac_sha256_matches_the_rfc_4231_vectors() {
        assert_eq!(hex::encode(hmac_sha256(&[0x0b; 20], b"Hi There")), "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
        assert_eq!(hex::encode(hmac_sha256(b"Jefe", b"what do ya want for nothing?")), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        assert_eq!(hex::encode(hmac_sha256(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First")), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }
    #[test] fn a_bearer_header_carries_the_key() { assert_eq!(bearer_of("Bearer abc").as_deref(), Some("abc")); assert_eq!(bearer_of("bearer  abc ").as_deref(), Some("abc")); assert!(bearer_of("Basic abc").is_none() && bearer_of("Bearer").is_none() && bearer_of("Bearer ").is_none()); }
    #[test] fn the_url_key_belongs_to_one_thread_and_generation() { let a = mcp_key("s", "t1.g1"); assert_eq!(a.len(), 64); assert_ne!(a, mcp_key("s", "t1.g2")); assert_ne!(a, mcp_key("t", "t1.g1")); assert!(same(&a, &mcp_key("s", "t1.g1")) && !same(&a, &a[..63])); }
    #[test] fn verdicts_follow_the_answer() {
        let input = json!({"command":"rm x"});
        assert_eq!(perm_verdict("Bash", &input, "accept"), perm_allow(&input)); assert_eq!(perm_verdict("Bash", &input, "session"), perm_allow(&input)); assert_eq!(perm_verdict("Bash", &input, "decline"), perm_deny("The user declined this tool call."));
        let q = json!({"questions":[{"question":"Which port?","options":[{"label":"USB-C","description":"reversible"},{"label":"Micro"}]}]});
        assert_eq!(perm_verdict("AskUserQuestion", &q, ""), perm_deny("The user dismissed the question."));
        let v = perm_verdict("AskUserQuestion", &q, "USB-C"); assert_eq!(v["updatedInput"]["answers"]["Which port?"], "USB-C"); assert_eq!(v["updatedInput"].as_object().unwrap().keys().next().unwrap(), "answers", "answers go first");
    }
    #[test] fn ask_cards_say_the_question_and_describe_each_option() {
        let q = json!({"questions":[{"question":"Which port?","options":[{"label":"USB-C","description":"reversible"},{"label":"Micro"}]}]});
        assert_eq!(perm_card(&q), "Which port?\nUSB-C: reversible"); assert_eq!(perm_options(&q), "USB-C\nMicro");
        let many = json!({"questions":[{"question":"A?","options":[{"label":"x"},{"label":"y"}]},{"question":"B?"}]});
        assert_eq!(perm_card(&many), "1. A? (x / y)\n2. B?\nType your answers below, then answer with them."); assert_eq!(perm_options(&many), "");
        assert_eq!(perm_answers(&many, "ok")["answers"], json!({"A?":"ok","B?":"ok"}));
    }
    #[test] fn approval_details_prefer_the_command() { assert_eq!(perm_detail(&json!({"file_path":"/a","command":"ls"})), "ls"); assert_eq!(perm_detail(&json!({"url":"u"})), "u"); assert_eq!(perm_detail(&json!({"x":1})), "{\"x\":1}"); }
    #[test] fn decisions_stay_in_the_thread() {
        assert_eq!(ans_line("approval", "Bash", "ls -la", "accept"), "Allowed: Bash ls -la"); assert_eq!(ans_line("approval", "Bash", "ls", "session"), "Allowed for this session: Bash ls"); assert_eq!(ans_line("approval", "Bash", "ls", "decline"), "Denied: Bash ls");
        assert_eq!(ans_line("approval", "order_quote", "Send 13 files from mfg/1 to Backplane's quote service? They are kept only to make what you order.\nShips to US (GA) · Main ×5\n\na.gbr", "accept"), "Sent for a quote: 13 files from mfg/1");
        assert_eq!(ans_line("approval", "order_quote", "Send 1 file from mfg/1 to Backplane's quote service?", "decline"), "Not sent: 1 file from mfg/1");
        assert_eq!(ans_line("input", "AskUserQuestion", "Which?\nUSB-C: x", " USB-C "), "Which? → USB-C"); assert_eq!(ans_line("input", "t", "Q", " "), "Q → dismissed");
    }
    #[test] fn the_tool_list_is_the_js_hubs_for_every_tool_we_serve() {
        let all: Value = serde_json::from_str(TOOLS_JSON).unwrap(); let names: Vec<&str> = all["result"]["tools"].as_array().unwrap().iter().map(|t| sv(t, "name")).collect();
        for n in IMPLEMENTED { assert!(names.contains(n), "{n} is not a tool the JS hub lists") }
        let ke = all["result"]["tools"].as_array().unwrap().iter().find(|t| sv(t, "name") == "kicad_edit").unwrap();
        let desc = sv(ke, "description");
        assert!(desc.contains("load and follow the matching KiStack skill") && desc.contains("kistack:kicad-schematic"), "{desc}");
        assert!(!desc.contains("do not read or render the sheet to find room or to check the result"), "{desc}");
        for op in ["reload_library", "import_netlist", "page_settings", "title_block", "place_board", "place_footprint", "revert", "close", "pins", "localsym", "plan_check", "plan_apply", "audit", "nets", "render", "kicad-schematic-capture"] {
            assert!(desc.contains(op), "kicad_edit description should document `{op}`");
        }
    }
    #[test] fn altium_schdoc_lint_flags_wall_of_labels_and_stays_quiet_when_wired() {
        let wall = json!({
            "schdoc": {
                "path": "Main.SchDoc",
                "place": [
                    {"symbol": "MCU", "designator": "U1", "at": [1000, 1000]},
                    {"symbol": "RES", "designator": "R1", "at": [2000, 1000]},
                    {"symbol": "CAP", "designator": "C1", "at": [3000, 1000]}
                ],
                "connect": [
                    {"pin": "U1.1", "net": "VCC"},
                    {"pin": "U1.2", "net": "GND"},
                    {"pin": "U1.3", "net": "SDA"},
                    {"pin": "U1.4", "net": "SCL"},
                    {"pin": "R1.1", "net": "SDA"},
                    {"pin": "C1.1", "net": "VCC"}
                ],
                "wires": []
            }
        });
        let lint = altium_schdoc_lint(&wall).expect("wall-of-labels schdoc should trigger lint");
        assert!(lint["warnings"][0].as_str().unwrap().contains("Wall-of-labels schematic pattern"), "{lint}");
        assert_eq!(lint["stats"]["parts"], 3);
        assert_eq!(lint["stats"]["wires"], 0);

        let wired = json!({
            "schdoc": {
                "path": "Main.SchDoc",
                "place": [
                    {"symbol": "MCU", "designator": "U1", "at": [1000, 1000]},
                    {"symbol": "RES", "designator": "R1", "at": [1500, 1000]},
                    {"symbol": "CAP", "designator": "C1", "at": [1500, 800]}
                ],
                "connect": [
                    {"pin": "U1.1", "net": "VCC", "power": true},
                    {"pin": "U1.2", "net": "GND", "power": true}
                ],
                "wires": [
                    [[1200, 1000], [1400, 1000]],
                    [[1200, 900], [1400, 900]],
                    [[1500, 900], [1500, 850]]
                ]
            }
        });
        assert!(altium_schdoc_lint(&wired).is_none());

        let power_only = json!({
            "schdoc": {
                "path": "Power.SchDoc",
                "place": [
                    {"symbol": "LDO", "designator": "U1", "at": [1000, 1000]},
                    {"symbol": "CAP", "designator": "C1", "at": [1500, 1000]},
                    {"symbol": "CAP", "designator": "C2", "at": [2000, 1000]}
                ],
                "connect": [
                    {"pin": "U1.1", "net": "VIN", "power": true},
                    {"pin": "U1.2", "net": "GND", "power": true},
                    {"pin": "U1.3", "net": "+3V3", "power": "bar"},
                    {"pin": "U1.4", "net": "NC"},
                    {"pin": "C1.1", "net": "+3V3", "power": true},
                    {"pin": "C1.2", "net": "GND", "power": true},
                    {"pin": "C2.1", "net": "VIN", "power": true},
                    {"pin": "C2.2", "net": "GND", "power": true}
                ],
                "wires": []
            }
        });
        assert!(altium_schdoc_lint(&power_only).is_none(), "power/NC connects should not trigger wall-of-labels");
    }
    #[test] fn altium_tools_policy_covers_empty_kicad_altium_and_mixed_folders() {
        assert_eq!(altium_tools_for(false, false, false), AltiumTools::WriteOnly);
        assert_eq!(altium_tools_for(false, false, true), AltiumTools::All);
        assert_eq!(altium_tools_for(false, true, false), AltiumTools::None);
        assert_eq!(altium_tools_for(false, true, true), AltiumTools::None);
        assert_eq!(altium_tools_for(true, false, false), AltiumTools::All);
        assert_eq!(altium_tools_for(true, false, true), AltiumTools::All);
        assert_eq!(altium_tools_for(true, true, false), AltiumTools::All);
        assert_eq!(altium_tools_for(true, true, true), AltiumTools::All);
    }
    #[test] fn decode_chunked_handles_chunks_extensions_trailers_partial_and_limits() {
        let framed = b"5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\n\r\n";
        let mut with_extra = framed.to_vec();
        with_extra.extend_from_slice(b"EXTRA");
        assert_eq!(decode_chunked(&with_extra, 1024), Ok(Some((b"hello world".to_vec(), framed.len()))));
        let trailed = b"2\r\nok\r\n0\r\nX-Trailer: 1\r\n\r\n";
        assert_eq!(decode_chunked(trailed, 1024), Ok(Some((b"ok".to_vec(), trailed.len()))));
        assert_eq!(decode_chunked(b"5\r\nhel", 1024), Ok(None));
        assert_eq!(decode_chunked(b"5\r\nhello\r\n0\r\n", 1024), Ok(None));
        assert_eq!(decode_chunked(b"10\r\n0123456789abcdef\r\n0\r\n\r\n", 8), Err(ChunkErr::TooLarge));
        assert_eq!(decode_chunked(b"zz\r\n", 1024), Err(ChunkErr::Bad));
        assert_eq!(decode_chunked(b"+5\r\nhello\r\n0\r\n\r\n", 1024), Err(ChunkErr::Bad));
        assert_eq!(decode_chunked(b"2\r\nabXX", 1024), Err(ChunkErr::Bad));
        let mut huge_trailers = b"0\r\n".to_vec();
        for _ in 0..1000 { huge_trailers.extend_from_slice(b"X-T: 1234567890\r\n"); }
        huge_trailers.extend_from_slice(b"\r\n");
        assert_eq!(decode_chunked(&huge_trailers, 1024), Err(ChunkErr::Bad));
    }

    async fn read_http_response(s: &mut TcpStream, buf: &mut Vec<u8>) -> (u16, String, String) {
        let mut tmp = [0u8; 4096];
        let head_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break pos + 4 }
            let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut tmp)).await.expect("response head timeout").expect("response head read");
            assert!(n > 0, "unexpected EOF reading HTTP response head");
            buf.extend_from_slice(&tmp[..n]);
        };
        let head = String::from_utf8_lossy(&buf[..head_end - 4]).into_owned();
        let status = head.split_whitespace().nth(1).and_then(|c| c.parse::<u16>().ok()).unwrap_or(0);
        let clen = head.lines().skip(1).find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten()
        }).unwrap_or(0);
        while buf.len() < head_end + clen {
            let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut tmp)).await.expect("response body timeout").expect("response body read");
            assert!(n > 0, "unexpected EOF reading HTTP response body");
            buf.extend_from_slice(&tmp[..n]);
        }
        let body = String::from_utf8_lossy(&buf[head_end..head_end + clen]).into_owned();
        buf.drain(..head_end + clen);
        (status, head, body)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mcp_http_keep_alive_chunked_method_and_graceful_close() {
        let tmp = crate::plat::tmp::dir("mcp-http-2240");
        let home = tmp.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let t1 = "t1700000001-2";
        let log = format!(
            "{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"W\",\"root\":{},\"at\":1700000000}}\n\
             {{\"$\":\"ThreadCreated\",\"id\":\"{t1}\",\"project\":\"p1\",\"title\":\"T\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000001}}\n",
            serde_json::to_string(&tmp.to_string_lossy()).unwrap()
        );
        std::fs::write(home.join("events.jsonl"), log).unwrap();
        let hub = crate::hub::Hub::start(
            crate::hub::Cfg { home: home.clone(), version: "0.1.0-test".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let ag = Agents::start_with(hub, super::super::Cli::standin(&tmp)).await.unwrap();
        let m = ag.mcp.get().unwrap();
        let url = m.url(t1, "");
        let path = format!("/{}", url.splitn(4, '/').nth(3).unwrap());

        // Single HTTP/1.1 connection reused across: default keep-alive (no Connection header), chunked + >32 headers,
        // authenticated GET (405 Method Not Allowed, not 401), Expect: 100-continue, and final Connection: close.
        let mut s = TcpStream::connect(("127.0.0.1", m.port)).await.unwrap();
        let mut rbuf = Vec::new();
        let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        s.write_all(format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{ping}", ping.len()).as_bytes()).await.unwrap();
        let (st1, h1, b1) = read_http_response(&mut s, &mut rbuf).await;
        assert_eq!(st1, 200);
        assert!(h1.to_ascii_lowercase().contains("connection: keep-alive"), "HTTP/1.1 defaults to keep-alive: {h1}");
        assert!(h1.to_ascii_lowercase().contains("keep-alive: timeout=55"), "advertises keep-alive timeout: {h1}");
        assert!(b1.contains("\"result\":{}"), "{b1}");

        // Request 2 on same socket: Transfer-Encoding: chunked + 40 headers (> old 32 cap)
        let mut extra_hdrs = String::new();
        for i in 0..40 { extra_hdrs.push_str(&format!("X-Custom-{i}: val{i}\r\n")); }
        let p1 = &ping[..15];
        let p2 = &ping[15..];
        let chunked = format!("{:x}\r\n{p1}\r\n{:x};ext=1\r\n{p2}\r\n0\r\n\r\n", p1.len(), p2.len());
        s.write_all(format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n{extra_hdrs}Transfer-Encoding: chunked\r\n\r\n{chunked}").as_bytes()).await.unwrap();
        let (st2, _h2, b2) = read_http_response(&mut s, &mut rbuf).await;
        assert_eq!(st2, 200, "chunked + >32 headers should succeed: {b2}");
        assert!(b2.contains("\"result\":{}"), "{b2}");

        // Request 3 on same socket: authenticated GET (Streamable HTTP SSE probe) -> 405 Method Not Allowed, stays alive
        s.write_all(format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\n\r\n").as_bytes()).await.unwrap();
        let (st3, h3, _b3) = read_http_response(&mut s, &mut rbuf).await;
        assert_eq!(st3, 405, "authenticated GET must return 405, not 401: {h3}");
        assert!(h3.to_ascii_lowercase().contains("allow: post"), "{h3}");

        // Request 4 on same socket: Expect: 100-continue -> receives 100 then 200 OK
        s.write_all(format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nExpect: 100-continue\r\nContent-Length: {}\r\n\r\n", ping.len()).as_bytes()).await.unwrap();
        let (st_c, _, _) = read_http_response(&mut s, &mut rbuf).await;
        assert_eq!(st_c, 100, "Expect: 100-continue should answer 100 Continue");
        s.write_all(ping.as_bytes()).await.unwrap();
        let (st_after, _, b_after) = read_http_response(&mut s, &mut rbuf).await;
        assert_eq!(st_after, 200);
        assert!(b_after.contains("\"result\":{}"), "{b_after}");

        // Request 5 on same socket: final POST with Connection: close -> 200 OK and clean EOF (no ECONNRESET)
        s.write_all(format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ping}", ping.len()).as_bytes()).await.unwrap();
        let (st4, h4, b4) = read_http_response(&mut s, &mut rbuf).await;
        assert_eq!(st4, 200);
        assert!(h4.to_ascii_lowercase().contains("connection: close"), "{h4}");
        assert!(b4.contains("\"result\":{}"), "{b4}");
        let mut tail = [0u8; 64];
        assert_eq!(s.read(&mut tail).await.expect("clean EOF without ECONNRESET"), 0);

        // Unauthenticated GET / still returns 401 cleanly (no reset)
        let mut s_unauth = TcpStream::connect(("127.0.0.1", m.port)).await.unwrap();
        s_unauth.write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").await.unwrap();
        let mut out = String::new();
        s_unauth.read_to_string(&mut out).await.expect("401 should close cleanly without ECONNRESET");
        assert!(out.starts_with("HTTP/1.1 401"), "{out}");

        // Invalid Content-Length returns 400 cleanly; >64 headers returns 431 cleanly
        let mut s_badcl = TcpStream::connect(("127.0.0.1", m.port)).await.unwrap();
        s_badcl.write_all(format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: nope\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        let mut r_badcl = String::new();
        s_badcl.read_to_string(&mut r_badcl).await.expect("400 should close cleanly");
        assert!(r_badcl.starts_with("HTTP/1.1 400"), "{r_badcl}");

        let mut too_many = String::new();
        for i in 0..70 { too_many.push_str(&format!("X-H-{i}: v\r\n")); }
        let mut s_431 = TcpStream::connect(("127.0.0.1", m.port)).await.unwrap();
        s_431.write_all(format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{too_many}Content-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        let mut r_431 = String::new();
        s_431.read_to_string(&mut r_431).await.expect("431 should close cleanly");
        assert!(r_431.starts_with("HTTP/1.1 431"), "{r_431}");

        // Rapid Connection: close burst + 413 with trailing body bytes never drop with ECONNRESET
        for _ in 0..25 {
            let mut sc = TcpStream::connect(("127.0.0.1", m.port)).await.unwrap();
            sc.write_all(format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ping}", ping.len()).as_bytes()).await.unwrap();
            let mut resp = String::new();
            sc.read_to_string(&mut resp).await.expect("rapid close must not reset");
            assert!(resp.starts_with("HTTP/1.1 200") && resp.contains("\"result\":{}"), "{resp}");
        }
        let mut s413 = TcpStream::connect(("127.0.0.1", m.port)).await.unwrap();
        let _ = s413.write_all(format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 99999999\r\nConnection: close\r\n\r\n{}", "x".repeat(4096)).as_bytes()).await;
        let mut r413 = String::new();
        s413.read_to_string(&mut r413).await.expect("413 with trailing bytes must not reset over answer");
        assert!(r413.starts_with("HTTP/1.1 413"), "{r413}");

        ag.shutdown();
    }
}

#[cfg(test)] mod shape_tests {
    use super::*;
    #[test] fn a_string_body_is_the_raw_text_and_a_content_body_keeps_its_blocks() {
        assert_eq!(shaped(true, &json!("line1\nline2"))["content"][0]["text"], "line1\nline2");
        let r = shaped(true, &json!({"$content":[{"type":"text","text":"hi"},{"type":"image","data":"AAA","mimeType":"image/png"}]}));
        assert_eq!(r["content"][0]["text"], "hi"); assert_eq!(r["content"][1]["data"], "AAA"); assert_eq!(r["isError"], false);
        assert_eq!(shaped(false, &json!({"error":"x"}))["content"][0]["text"], "{\"error\":\"x\"}");
    }
}
