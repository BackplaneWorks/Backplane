//! `backplane-hub --mcp-run <id>`: how an agent starts a server from the list (gen.rs). It asks the hub (`BACKPLANE_MCP_URL`, the thread's
//! own endpoint for this agent process, agents/mcp.rs) for the server's resolved spec (stdio command/env or remote URL/headers with the
//! vault's values put in) and passes JSON-RPC lines both ways. Tools turned off are taken out of `tools/list` and a call to one is
//! answered with an error without reaching the server. Each tool call is reported to the hub (the card's last use), and a failure is
//! reported with the error and stderr.
//!
//! `backplane-hub --mcp-headers <id> <hub_url> <target_url>`: Claude's `headersHelper` for a remote server with secret headers: prints them as one JSON object.
use crate::agents::mcp_stdio::{endpoint, post};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// A private method on the thread's endpoint: its result, or the error's message.
pub fn ask(url: &str, method: &str, params: Value) -> Result<Value, String> {
    let (hp, path) = endpoint(url).ok_or("BACKPLANE_MCP_URL is not this hub's loopback address")?;
    let (code, body) = post(&hp, &path, &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string()).map_err(|e| format!("Backplane is not reachable: {e}"))?;
    if code != 200 { return Err(format!("Backplane answered {code}")) }
    let v: Value = serde_json::from_str(body.trim()).map_err(|_| "Backplane's answer is not JSON".to_string())?;
    if let Some(e) = v.get("error") { return Err(e["message"].as_str().unwrap_or("refused").to_string()) }
    Ok(v["result"].clone())
}
fn tell(url: &str, method: &str, params: Value) {
    if url.is_empty() { return }
    let (u, m) = (url.to_string(), method.to_string());
    std::thread::spawn(move || { let _ = ask(&u, &m, params); });
}

/// A `tools/list` result with the turned-off tools taken out.
pub fn filter_list(mut msg: Value, off: &[String]) -> Value {
    if let Some(a) = msg.pointer_mut("/result/tools").and_then(Value::as_array_mut) { a.retain(|t| !off.iter().any(|o| t["name"].as_str() == Some(o))) }
    msg
}
/// The answer to a call of a turned-off tool, None for any other line.
pub fn refuse(line: &Value, off: &[String]) -> Option<Value> {
    if line["method"] != "tools/call" { return None }
    let name = line.pointer("/params/name").and_then(Value::as_str)?;
    off.iter().any(|o| o == name).then(|| json!({"jsonrpc":"2.0","id":line["id"],"error":{"code":-32601,"message":format!("{name} is turned off for this server in Backplane's Settings > Agents > MCP servers")}}))
}
/// How long a tool call waits for the hub's word on whether the server is still the thread's.
const MAY_WAIT: Duration = Duration::from_secs(5);
/// A hub that did not answer in that time is not waited for again at every call: for this long the calls go on without asking.
const MAY_REST: Duration = Duration::from_secs(60);
static SILENT: std::sync::Mutex<Option<(String, Instant)>> = std::sync::Mutex::new(None);
/// `refuse`, and what the person has changed since this bridge started: the hub is asked at each tool call whether the server is still on and still this thread's.
/// Only a clear no refuses: a hub that is away, slow or older leaves the call as it was.
fn barred(hub_url: &str, id: &str, line: &Value, off: &[String]) -> Option<Value> {
    if let Some(r) = refuse(line, off) { return Some(r) }
    if line["method"] != "tools/call" || hub_url.is_empty() { return None }
    if SILENT.lock().unwrap().as_ref().is_some_and(|(u, at)| u == hub_url && at.elapsed() < MAY_REST) { return None }
    let (tx, rx) = std::sync::mpsc::channel();
    let (url, p) = (hub_url.to_string(), json!({"id": id, "tool": line.pointer("/params/name")}));
    std::thread::spawn(move || { let _ = tx.send(ask(&url, "backplane/mcp_may", p)); });
    let Ok(said) = rx.recv_timeout(MAY_WAIT) else { *SILENT.lock().unwrap() = Some((hub_url.to_string(), Instant::now())); return None };
    let said = said.ok()?;
    let no = said["no"].as_str()?;
    Some(json!({"jsonrpc":"2.0","id":line["id"],"error":{"code":-32000,"message":no}}))
}
fn key(id: &Value) -> String { id.to_string() }
fn write_out<W: Write>(o: &Arc<Mutex<W>>, v: &str) { let mut o = o.lock().unwrap(); let _ = writeln!(o, "{v}"); let _ = o.flush(); }
fn rpc_err_val(v: &Value, code: i64, msg: &str) -> Option<String> {
    let id = v.get("id").filter(|i| !i.is_null())?;
    Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}}).to_string())
}
fn headers_from_spec(spec: &Value) -> Vec<(String, String)> {
    spec["headers"].as_array().into_iter().flatten()
        .filter_map(|kv| Some((kv[0].as_str()?.to_string(), kv[1].as_str()?.to_string())))
        .collect()
}
/// Returns `s` as-is when within `max_chars`; omits overlong text entirely so a secret or multi-word
/// passphrase straddling the cut can never leave a partial value unmasked at the hub.
fn cut_safe(s: &str, max_chars: usize) -> String {
    if s.chars().nth(max_chars).is_some() { String::new() } else { s.to_string() }
}

fn report_tool_call(hub_url: &str, id: &str, tool: &str, msg: &Value) {
    let ok = msg.get("error").is_none() && msg.pointer("/result/isError") != Some(&Value::Bool(true));
    let err: String = if ok { String::new() } else { cut_safe(msg.pointer("/error/message").or_else(|| msg.pointer("/result/content/0/text")).and_then(Value::as_str).unwrap_or(""), 4096) };
    tell(hub_url, "backplane/mcp_used", json!({"id": id, "tool": tool, "ok": ok, "error": err}));
}

fn esc(s: &str) -> String { s.replace('\\', "\\\\").replace('"', "\\\"").replace(['\n', '\r'], " ") }
fn has_header(headers: &[(String, String)], name: &str) -> bool { headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name)) }
fn curl_cfg_text(remote_url: &str, headers: &[(String, String)], extra: &[(&str, &str)]) -> String {
    let mut body = format!("url = \"{}\"\n", esc(remote_url));
    for (k, v) in headers { body.push_str(&format!("header = \"{}: {}\"\n", esc(k), esc(v))); }
    for (k, v) in extra { body.push_str(&format!("header = \"{}: {}\"\n", esc(k), esc(v))); }
    body
}
fn split_header_block(s: &str) -> Option<(&str, &str)> {
    match (s.find("\r\n\r\n"), s.find("\n\n")) {
        (Some(a), Some(b)) => if a <= b { Some((&s[..a], &s[a + 4..])) } else { Some((&s[..b], &s[b + 2..])) },
        (Some(a), None) => Some((&s[..a], &s[a + 4..])),
        (None, Some(b)) => Some((&s[..b], &s[b + 2..])),
        (None, None) => None,
    }
}


/// How long a request may take. `tool`: a tool call, counted in silence, so one that works for long and reports progress is never cut off; it is the limit
/// the agents are given for one (rules.rs), so the agent gives up first. `other`: anything else, the whole request: `initialize` holds up every line after
/// it, and a server that only sends keep-alive comments must not hold it for ever. `left`: how long a request goes on once nobody waits for it (the agent
/// took it back, or closed the bridge).
#[derive(Clone, Copy)]
pub(crate) struct Limits { pub other: Duration, pub tool: Duration, pub left: Duration }
impl Default for Limits {
    fn default() -> Self {
        let tool = crate::agents::rules::MCP_TOOL_TIMEOUT_MS.parse().map_or(Duration::from_secs(86_400), Duration::from_millis);
        Limits { other: Duration::from_secs(120), tool, left: Duration::from_secs(120) }
    }
}
/// Since when nobody waits: for any request (the agent closed the bridge), or for one (`notifications/cancelled`).
#[derive(Default)]
struct Gone(Mutex<(Option<Instant>, HashMap<String, Instant>)>);
impl Gone {
    fn all(&self) { self.0.lock().unwrap().0 = Some(Instant::now()) }
    fn read(&self, line: &Value) {
        if line["method"] == "notifications/cancelled" { self.0.lock().unwrap().1.insert(key(&line["params"]["requestId"]), Instant::now()); }
    }
    fn since(&self, id: Option<&Value>) -> Option<Instant> {
        let g = self.0.lock().unwrap();
        let one = id.and_then(|i| g.1.get(&key(i)).copied());
        match (g.0, one) { (Some(a), Some(b)) => Some(a.min(b)), (a, b) => a.or(b) }
    }
}
/// The id of a line that waits for an answer: a request's. An answer to a request of the server's has an id too, and waits for nothing.
fn asks(line: Option<&Value>) -> Option<&Value> { line.filter(|v| v["method"].is_string()).and_then(|v| v.get("id")).filter(|i| !i.is_null()) }
/// Whether `m` is the answer to request `id` (some servers give a number back as text).
fn answers(m: &Value, id: Option<&Value>) -> bool {
    let bare = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
    id.is_some_and(|i| m.get("method").is_none() && m.get("id").is_some_and(|x| bare(x) == bare(i)))
}

/// What curl has given so far (`-D -`: the header blocks, then the body), read as it comes.
#[derive(Default)]
struct Incoming { raw: Vec<u8>, seen: usize, head: String, code: u16, body: bool, json: Option<bool>, data: String, msgs: Vec<Value> }
impl Incoming {
    fn push(&mut self, b: &[u8]) { self.raw.extend_from_slice(b); self.read(false) }
    fn read(&mut self, end: bool) {
        // more than one header block: a 100 Continue or a proxy's answer comes first
        while !self.body && !self.raw.is_empty() {
            let n = self.raw.len().min(5);
            if self.raw[..n] != b"HTTP/"[..n] { self.body = true; break }
            let text = String::from_utf8_lossy(&self.raw).into_owned();
            let (head, rest) = match split_header_block(&text) { Some((h, _)) => {
                // counted in bytes of what came: a header that is not UTF-8 changes the text's length
                let at = |sep: &[u8]| self.raw.windows(sep.len()).position(|w| w == sep).map(|i| i + sep.len());
                let cut = match (at(b"\r\n\r\n"), at(b"\n\n")) { (Some(a), Some(b)) => a.min(b), (a, b) => a.or(b).unwrap_or(self.raw.len()) };
                (h.to_string(), self.raw.split_off(cut)) }
                None if end => (text, vec![]),
                None => return };
            self.code = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
            (self.head, self.raw) = (head, rest);
        }
        if !self.body { return }
        if self.json.is_none() { self.json = self.raw.iter().find(|b| !b.is_ascii_whitespace()).map(|b| matches!(b, b'{' | b'[')); }
        if self.json != Some(false) { if end { self.whole() } return }
        let mut from = 0;
        while let Some(i) = self.raw[self.seen..].iter().position(|b| *b == b'\n') {
            let l = String::from_utf8_lossy(&self.raw[from..self.seen + i]).into_owned();
            self.seen += i + 1; from = self.seen;
            self.line(&l);
        }
        self.raw.drain(..from); self.seen = self.raw.len();
        if end { let l = String::from_utf8_lossy(&std::mem::take(&mut self.raw)).into_owned(); self.seen = 0; self.line(&l); self.line("") }
    }
    /// One line of an event stream, as health.rs `messages` reads it.
    fn line(&mut self, l: &str) {
        let l = l.trim_end_matches('\r');
        if let Some(d) = l.strip_prefix("data:") { if !self.data.is_empty() { self.data.push('\n') } self.data.push_str(d.trim_start()) }
        else if l.is_empty() && !self.data.is_empty() { if let Ok(v) = serde_json::from_str(&std::mem::take(&mut self.data)) { self.take(v) } }
    }
    /// A plain JSON body, once it is whole; `seen`: how much of it was tried.
    fn whole(&mut self) {
        if self.json != Some(true) || self.seen == self.raw.len() { return }
        self.seen = self.raw.len();
        if let Ok(v) = serde_json::from_slice(&self.raw) { self.raw.clear(); self.seen = 0; self.take(v) }
    }
    fn take(&mut self, v: Value) { match v { Value::Array(a) => self.msgs.extend(a), v => self.msgs.push(v) } }
    fn header(&self, name: &str) -> Option<String> {
        self.head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()))
    }
}

/// Who waits for a request, and for how long.
struct Wait<'a> {
    id: Option<&'a Value>,
    tool: bool,
    lim: Limits,
    gone: &'a dyn Fn() -> Option<Instant>,
    /// the answer came another way (the SSE transport's own stream)
    over: &'a dyn Fn() -> bool,
    /// takes each message of a 2xx reply as it arrives
    hand: &'a dyn Fn(Value),
}
/// One POST, sent once. Each message of a 2xx reply is handed on as it arrives, and the call is over when the answer to its own id has come (a server need
/// not close the stream then) or when curl ends. The messages of any other reply are given back, with the status, session id and WWW-Authenticate
/// (RFC 9728) header; a 401's are not handed on, since the request goes out again after the sign-in. What arrived counts, whatever went wrong after it.
fn http_post(remote_url: &str, headers: &[(String, String)], sid: &str, proto: &str, body: &str, w: &Wait) -> Result<PostReply, String> {
    let unreachable = |e: String| format!("MCP server is not reachable: {e}");
    let mut extra: Vec<(&str, &str)> = Vec::new();
    if !has_header(headers, "Content-Type") { extra.push(("Content-Type", "application/json")); }
    if !has_header(headers, "Accept") { extra.push(("Accept", "application/json, text/event-stream")); }
    if !proto.is_empty() && !has_header(headers, "MCP-Protocol-Version") { extra.push(("MCP-Protocol-Version", proto)); }
    if !sid.is_empty() && !has_header(headers, "Mcp-Session-Id") { extra.push(("Mcp-Session-Id", sid)); }
    let cfg = super::health::CurlCfgTmp::new("bp-mcprun", &curl_cfg_text(remote_url, headers, &extra)).map_err(|e| unreachable(e.to_string()))?;
    let start = Instant::now();
    // no --max-time: that counts the whole call. A line that is gone is found by the keepalive probes.
    let mut child = crate::proc::std_cmd(crate::proc::Kind::Net, "curl")
        .args(["-sSN", "--connect-timeout", "30", "--keepalive-time", "30", "--proto", "=https,http", "-D", "-", "-X", "POST", "--data-binary", "@-", "-K"])
        .arg(&cfg.0)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| unreachable(format!("could not run curl: {e}")))?;
    if let Some(mut cin) = child.stdin.take() {
        let _ = cin.write_all(body.as_bytes());
    }
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let mut cout = child.stdout.take().unwrap();
    std::thread::spawn(move || { let mut b = [0u8; 65536]; loop { match cout.read(&mut b) { Ok(0) | Err(_) => break, Ok(n) => if tx.send(b[..n].to_vec()).is_err() { break } } } });
    let (mut got, mut last) = (Incoming::default(), Instant::now());
    let (mut answered, mut ended, mut over, mut late) = (false, false, false, None);
    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(b) => { last = Instant::now(); got.push(&b) }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => got.whole(),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => { ended = true; got.read(true) }
        }
        if got.code == 401 { break }
        answered |= got.msgs.iter().any(|m| answers(m, w.id));
        if (200..300).contains(&got.code) { for m in std::mem::take(&mut got.msgs) { (w.hand)(m) } }
        if answered || ended { break }
        if (w.over)() { over = true; break }
        let Limits { other, tool, left } = w.lim;
        if w.tool && last.elapsed() >= tool { late = Some(format!("The MCP server sent nothing for {} s", tool.as_secs())) }
        else if !w.tool && start.elapsed() >= other { late = Some(format!("The MCP server did not answer within {} s", other.as_secs())) }
        else if (w.gone)().is_some_and(|t| t.elapsed() >= left) { late = Some(format!("The agent no longer waited, and the MCP server did not answer within {} s after that", left.as_secs())) }
        if late.is_some() { break }
    }
    if !ended { let _ = child.kill(); }
    let status = child.wait().map_err(|e| unreachable(e.to_string()))?;
    let reply = |got: Incoming, code: u16| Ok((code, got.header("mcp-session-id").unwrap_or_default(), got.header("www-authenticate"), got.msgs));
    if over { return reply(got, 202) }
    if got.code == 401 || answered || !got.msgs.is_empty() { let code = got.code; return reply(got, code) }
    if let Some(why) = late { return Err(format!("{why}. It may still be working on this request.")) }
    if !status.success() {
        let mut said = String::new();
        if let Some(mut e) = child.stderr.take() { let _ = e.read_to_string(&mut said); }
        let said = said.trim().trim_start_matches("curl: ").to_string();
        // the request was out: whoever reads this must not take it for one that never arrived
        let sent = got.code != 0 || matches!(status.code(), Some(16 | 18 | 52 | 55 | 56 | 92));
        return Err(if sent { format!("The connection to the MCP server ended before its answer ({said}). The request may have been carried out.") } else { unreachable(said) });
    }
    let code = got.code; reply(got, code)
}

fn set_auth_header(headers: &mut Vec<(String, String)>, auth_val: &str) {
    headers.retain(|(k, _)| !k.eq_ignore_ascii_case("authorization"));
    headers.push(("Authorization".to_string(), auth_val.to_string()));
}

pub fn main(args: &[String]) -> i32 {
    let url = std::env::var("BACKPLANE_MCP_URL").or_else(|_| std::env::var(super::gen::CODEX_URL_VAR)).unwrap_or_default();
    let id = args.first().cloned().unwrap_or_default();
    let spec = match ask(&url, "backplane/mcp_spec", json!({"id": id})) { Ok(s) => s, Err(e) => { eprintln!("backplane --mcp-run {id}: {e}"); return 2 } };
    let off: Vec<String> = spec["disabled_tools"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    match spec["transport"].as_str().unwrap_or("stdio") {
        "http" => run_http(&url, &id, &spec, &off),
        "sse" => run_sse(&url, &id, &spec, &off),
        _ => run_stdio(&url, &id, &spec, &off),
    }
}

fn run_http(hub_url: &str, id: &str, spec: &Value, off: &[String]) -> i32 {
    let remote_url = spec["url"].as_str().unwrap_or("");
    let headers = headers_from_spec(spec);
    run_http_io(std::io::stdin().lock(), std::io::stdout(), hub_url, id, remote_url, &headers, off);
    0
}

/// Bridge stdio JSON-RPC lines to a Streamable HTTP MCP endpoint.
pub fn run_http_io<R: BufRead, W: Write + Send + 'static>(
    reader: R,
    out: W,
    hub_url: &str,
    id: &str,
    remote_url: &str,
    headers: &[(String, String)],
    off: &[String],
) { run_http_within(reader, out, hub_url, id, remote_url, headers, off, Limits::default()) }
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_http_within<R: BufRead, W: Write + Send + 'static>(
    reader: R, out: W, hub_url: &str, id: &str, remote_url: &str, headers: &[(String, String)], off: &[String], lim: Limits,
) {
    let gone = Arc::new(Gone::default());
    let out = Arc::new(Mutex::new(out));
    let session_id = Arc::new(Mutex::new(String::new()));
    let proto = Arc::new(Mutex::new("2025-06-18".to_string()));
    let shared_headers = Arc::new(Mutex::new(headers.to_vec()));
    let mut hs: Vec<std::thread::JoinHandle<()>> = Vec::new();
    for line in reader.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() { continue }
        let v = serde_json::from_str::<Value>(&line).ok();
        if let Some(ref v) = v {
            if let Some(r) = barred(hub_url, id, v, off) { write_out(&out, &r.to_string()); continue }
        }
        let method = v.as_ref().and_then(|v| v["method"].as_str()).unwrap_or("").to_string();
        let tool_name = v.as_ref().and_then(|v| v.pointer("/params/name").and_then(Value::as_str)).unwrap_or("").to_string();
        let is_init = method == "initialize";
        let is_sync = is_init || method == "notifications/initialized";
        if is_init {
            if let Some(pv) = v.as_ref().and_then(|v| v.pointer("/params/protocolVersion").and_then(Value::as_str)).filter(|s| !s.is_empty()) {
                *proto.lock().unwrap() = pv.to_string();
            }
        }
        if let Some(ref v) = v { gone.read(v) }
        let handle_one = {
            let out = out.clone();
            let session_id = session_id.clone();
            let proto = proto.clone();
            let shared_headers = shared_headers.clone();
            let hub_url = hub_url.to_string();
            let id = id.to_string();
            let remote_url = remote_url.to_string();
            let off = off.to_vec();
            let gone = gone.clone();
            move || {
                let cur_sid = session_id.lock().unwrap().clone();
                let cur_proto = proto.lock().unwrap().clone();
                let req = asks(v.as_ref());
                let refuse_with = |code: i64, msg: &str| if let Some(err) = v.as_ref().filter(|_| req.is_some()).and_then(|v| rpc_err_val(v, code, msg)) { write_out(&out, &err) };
                let (some, answered) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
                let refusal = std::cell::RefCell::new(String::new());
                let hand = |m: Value| {
                    some.set(true);
                    if answers(&m, req) { answered.set(true) }
                    if is_init {
                        if let Some(pv) = m.pointer("/result/protocolVersion").and_then(Value::as_str).filter(|s| !s.is_empty()) { *proto.lock().unwrap() = pv.to_string(); }
                    }
                    if let Some(e) = m.pointer("/error/message").and_then(Value::as_str) { if refusal.borrow().is_empty() { *refusal.borrow_mut() = e.to_string() } }
                    let text = if method == "tools/list" && m.get("result").is_some() {
                        filter_list(m, &off).to_string()
                    } else {
                        if method == "tools/call" && m.get("method").is_none() { report_tool_call(&hub_url, &id, &tool_name, &m); }
                        m.to_string()
                    };
                    write_out(&out, &text);
                };
                let wait = Wait { id: req, tool: method == "tools/call", lim, gone: &|| gone.since(req), over: &|| false, hand: &hand };
                let res = post_with_auth(&shared_headers, &hub_url, &id, &remote_url, v.as_ref(), |headers| {
                    http_post(&remote_url, headers, &cur_sid, &cur_proto, &line, &wait)
                });
                match res {
                    Ok((code, new_sid, _, msgs)) => {
                        if !new_sid.is_empty() { *session_id.lock().unwrap() = new_sid; }
                        for m in msgs { hand(m) }
                        let ok = (200..300).contains(&code);
                        if !some.get() {
                            if ok || method == "server/discover" {
                                refuse_with(-32601, "Method not found");
                            } else {
                                let msg = format!("MCP server answered HTTP {code}");
                                if is_init && code != 401 { tell(&hub_url, "backplane/mcp_failed", json!({"id": id, "error": msg, "stderr": ""})); }
                                else if method == "tools/call" { tell(&hub_url, "backplane/mcp_used", json!({"id": id, "tool": tool_name, "ok": false, "error": msg})); }
                                refuse_with(-32000, &msg);
                            }
                        } else {
                            let said = refusal.borrow().clone();
                            let msg = if !said.is_empty() { said } else if ok { "The MCP server ended its reply without an answer. The request may have been carried out.".to_string() } else { format!("MCP server answered HTTP {code}") };
                            if is_init && !ok { tell(&hub_url, "backplane/mcp_failed", json!({"id": id, "error": msg, "stderr": ""})); }
                            // progress and no answer, or an error that names no request: the agent would wait for ever
                            if !answered.get() { refuse_with(-32000, &msg) }
                        }
                    }
                    Err(msg) => {
                        if method == "server/discover" {
                            refuse_with(-32601, "Method not found");
                        } else {
                            if is_init { tell(&hub_url, "backplane/mcp_failed", json!({"id": id, "error": msg, "stderr": ""})); }
                            else if method == "tools/call" { tell(&hub_url, "backplane/mcp_used", json!({"id": id, "tool": tool_name, "ok": false, "error": msg})); }
                            refuse_with(-32000, &msg);
                        }
                    }
                }
            }
        };
        if is_sync {
            handle_one();
        } else {
            hs.push(std::thread::spawn(handle_one));
            hs.retain(|h| !h.is_finished());
        }
    }
    gone.all();
    for h in hs { let _ = h.join(); }
}

fn resolve_sse_endpoint(base_url: &str, d: &str) -> String {
    if d.starts_with("http://") || d.starts_with("https://") {
        d.to_string()
    } else {
        let base: String = base_url.splitn(4, '/').take(3).collect::<Vec<_>>().join("/");
        format!("{base}{}", if d.starts_with('/') { d.to_string() } else { format!("/{d}") })
    }
}

fn run_sse(hub_url: &str, id: &str, spec: &Value, off: &[String]) -> i32 {
    let remote_url = spec["url"].as_str().unwrap_or("");
    let headers = headers_from_spec(spec);
    run_sse_io(std::io::stdin().lock(), std::io::stdout(), hub_url, id, remote_url, &headers, off)
}

struct SseState {
    ep: Option<String>,
    closed: bool,
    pending: HashMap<String, (String, String, Value)>,
}

enum Recovery { Header(String, bool), Waiting }

/// One private RPC for a 401. Never forward the request arguments or the rejected token.
/// No JSON-RPC id means no caller waiting for an answer (including SSE GET).
/// Always sends `remote_url` so the hub refuses to return tokens or record challenges for a stale URL.
fn recover_auth(hub_url: &str, id: &str, remote_url: &str, headers: &[(String, String)], www: &str, request: Option<&Value>, retry: bool) -> Option<Recovery> {
    if hub_url.is_empty() { return None }
    let method = request.filter(|r| !r["id"].is_null()).and_then(|r| r["method"].as_str());
    let bearer_hash = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
        .and_then(|(_, v)| v.strip_prefix("Bearer ")).map(crate::google::oauth::challenge);
    let r = ask(hub_url, "backplane/mcp_auth_refresh", json!({
        "id":id, "url":remote_url, "method":method, "www_authenticate":www, "bearer_hash":bearer_hash, "retry":retry,
    })).ok()?;
    if r["awaiting_person"] == true { return Some(Recovery::Waiting) }
    Some(Recovery::Header(r["authorization"].as_str()?.to_owned(), r["refreshed"] == true))
}

type PostReply = (u16, String, Option<String>, Vec<Value>);

/// Both transports can retry once after silent refresh and once after interactive sign-in.
/// A final 401 only updates Settings. A non-RPC OAuth error body must never replace the
/// reply to a waiting request (the caller synthesizes an error with the original id).
fn post_with_auth(
    shared: &Mutex<Vec<(String, String)>>, hub_url: &str, id: &str, remote_url: &str, request: Option<&Value>,
    post: impl Fn(&[(String, String)]) -> Result<PostReply, String>,
) -> Result<PostReply, String> {
    let mut headers = shared.lock().unwrap().clone();
    let mut interactive = request;
    for attempt in 0..=2 {
        let mut reply = post(&headers)?;
        if reply.0 != 401 { return Ok(reply) }
        reply.3.clear();
        if attempt == 2 { interactive = None }
        let auth = recover_auth(hub_url, id, remote_url, &headers, reply.2.as_deref().unwrap_or(""), interactive, attempt > 0);
        let (value, refreshed) = match auth {
            Some(Recovery::Header(value, refreshed)) => (value, refreshed),
            Some(Recovery::Waiting) => {
                if let Some(req) = interactive {
                    let note = "Awaiting the person's sign-in. End this turn. Backplane will wake the thread when you can retry.";
                    let mut msg = json!({"jsonrpc":"2.0","id":req["id"]});
                    if req["method"] == "tools/call" {
                        msg["result"] = json!({"content":[{"type":"text","text":note}]});
                    } else {
                        msg["error"] = json!({"code":-32000,"message":note});
                    }
                    return Ok((200, String::new(), None, vec![msg]));
                }
                return Ok(reply)
            }
            None => return Ok(reply),
        };
        if attempt == 2 || interactive.is_none() && attempt > 0 { return Ok(reply) }
        if !refreshed { interactive = None }
        set_auth_header(&mut headers, &value);
        *shared.lock().unwrap() = headers.clone();
    }
    unreachable!()
}

/// Bridge stdio JSON-RPC lines to a legacy HTTP+SSE MCP endpoint (with OAuth 401 refresh/prompt/retry).
pub fn run_sse_io<R: BufRead, W: Write + Send + 'static>(
    reader: R,
    out: W,
    hub_url: &str,
    id: &str,
    remote_url: &str,
    headers: &[(String, String)],
    off: &[String],
) -> i32 { run_sse_within(reader, out, hub_url, id, remote_url, headers, off, Limits::default()) }
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_sse_within<R: BufRead, W: Write + Send + 'static>(
    reader: R, out: W, hub_url: &str, id: &str, remote_url: &str, headers: &[(String, String)], off: &[String], lim: Limits,
) -> i32 {
    let gone = Arc::new(Gone::default());
    let shared_headers = Arc::new(Mutex::new(headers.to_vec()));
    let extra: Vec<(&str, &str)> = if has_header(headers, "Accept") { vec![] } else { vec![("Accept", "text/event-stream")] };
    // Preflight SSE open: if the server returns 401 Unauthorized immediately on GET, recover OAuth token before holding stream open
    let open_sse = |hdrs: &[(String, String)]| -> Result<std::process::Child, String> {
        let cfg_body = curl_cfg_text(remote_url, hdrs, &extra);
        let mut child = crate::proc::std_cmd(crate::proc::Kind::Net, "curl")
            .args(["-sSN", "-i", "--proto", "=https,http", "-K", "-"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("could not run curl: {e}"))?;
        if let Some(mut cin) = child.stdin.take() {
            let _ = cin.write_all(cfg_body.as_bytes());
        }
        Ok(child)
    };
    let mut retried = false;
    let (mut child, cout_reader) = loop {
        let current = shared_headers.lock().unwrap().clone();
        let mut child = match open_sse(&current) {
            Ok(c) => c,
            Err(msg) => {
                eprintln!("{msg}");
                tell(hub_url, "backplane/mcp_failed", json!({"id": id, "error": msg, "stderr": ""}));
                return 127;
            }
        };
        let mut cout_reader = BufReader::new(child.stdout.take().unwrap());
        let mut status_code: u16 = 0;
        let mut www_auth = String::new();
        let mut header_line = String::new();
        while cout_reader.read_line(&mut header_line).ok().filter(|&n| n > 0).is_some() {
            let trimmed = header_line.trim_end_matches(&['\r', '\n'][..]);
            if trimmed.is_empty() {
                if status_code >= 200 || status_code == 0 { break; }
                status_code = 0;
                header_line.clear();
                continue;
            }
            if status_code == 0 && trimmed.starts_with("HTTP/") {
                status_code = trimmed.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
            } else if let Some((k, v)) = trimmed.split_once(':') {
                if k.eq_ignore_ascii_case("www-authenticate") {
                    www_auth = v.trim().to_string();
                }
            }
            header_line.clear();
        }
        if status_code != 401 { break (child, cout_reader) }
        let _ = child.kill();
        let _ = child.wait();
        let auth = recover_auth(hub_url, id, remote_url, &current, &www_auth, None, retried);
        if let Some(Recovery::Header(value, _)) = auth.filter(|_| !retried) {
            set_auth_header(&mut shared_headers.lock().unwrap(), &value);
            retried = true;
            continue;
        }
        // No SSE endpoint exists, so don't enter the endpoint wait or report a
        // misleading stream failure. End the bridge and let the client reconnect.
        return 0;
    };
    let cerr = child.stderr.take().unwrap();
    let tail: Arc<Mutex<VecDeque<String>>> = Default::default();
    {
        let tail = tail.clone();
        std::thread::spawn(move || {
            let mut r = BufReader::new(cerr);
            let mut line = String::new();
            while r.read_line(&mut line).ok().filter(|&n| n > 0).is_some() {
                let trimmed = cut_safe(line.trim_end(), 4096);
                if !trimmed.is_empty() {
                    let mut t = tail.lock().unwrap();
                    t.push_back(trimmed);
                    if t.len() > 40 { t.pop_front(); }
                }
                line.clear();
            }
        });
    }
    let out = Arc::new(Mutex::new(out));
    let state = Arc::new((Mutex::new(SseState { ep: None, closed: false, pending: HashMap::new() }), Condvar::new()));

    let sse_thread = {
        let state = state.clone();
        let out = out.clone();
        let hub_url = hub_url.to_string();
        let id = id.to_string();
        let remote_url = remote_url.to_string();
        let off = off.to_vec();
        std::thread::spawn(move || {
            let mut ev = String::new();
            let mut data = String::new();
            let mut lines = cout_reader.lines();
            let handle_event = |e: &str, d: &str| {
                if e == "endpoint" {
                    let ep = resolve_sse_endpoint(&remote_url, d.trim());
                    let (lk, cv) = &*state;
                    lk.lock().unwrap().ep = Some(ep);
                    cv.notify_all();
                } else if !d.trim().is_empty() {
                    if let Ok(v) = serde_json::from_str::<Value>(d) {
                        let mut text = v.to_string();
                        if v.get("method").is_none() && v.get("id").is_some() {
                            let removed = {
                                let (lk, cv) = &*state;
                                let r = lk.lock().unwrap().pending.remove(&key(&v["id"]));
                                cv.notify_all();
                                r
                            };
                            if let Some((m, tool, _)) = removed {
                                if m == "tools/list" && v.get("result").is_some() {
                                    text = filter_list(v, &off).to_string();
                                } else if m == "tools/call" {
                                    report_tool_call(&hub_url, &id, &tool, &v);
                                }
                            }
                        }
                        write_out(&out, &text);
                    }
                }
            };
            while let Some(Ok(l)) = lines.next() {
                let l = l.trim_end_matches('\r');
                if let Some(e) = l.strip_prefix("event:") { ev = e.trim().into(); continue }
                if let Some(d) = l.strip_prefix("data:") {
                    if !data.is_empty() { data.push('\n'); }
                    data.push_str(d.trim_start());
                    continue;
                }
                if l.is_empty() {
                    let (e, d) = (std::mem::take(&mut ev), std::mem::take(&mut data));
                    handle_event(&e, &d);
                }
            }
            if !data.is_empty() {
                handle_event(&ev, &data);
            }
            let leftover = {
                let (lk, cv) = &*state;
                let mut st = lk.lock().unwrap();
                st.closed = true;
                let drained = std::mem::take(&mut st.pending);
                cv.notify_all();
                drained
            };
            let msg = "SSE stream closed before reply";
            for (_, (method, tool_name, req_val)) in leftover {
                if method == "initialize" { tell(&hub_url, "backplane/mcp_failed", json!({"id": id, "error": msg, "stderr": ""})); }
                else if method == "tools/call" { tell(&hub_url, "backplane/mcp_used", json!({"id": id, "tool": tool_name, "ok": false, "error": msg})); }
                if let Some(err) = rpc_err_val(&req_val, -32000, msg) { write_out(&out, &err); }
            }
        })
    };

    let mut hs: Vec<std::thread::JoinHandle<()>> = Vec::new();
    for line in reader.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() { continue }
        let v = serde_json::from_str::<Value>(&line).ok();
        if let Some(ref v) = v {
            if let Some(r) = barred(hub_url, id, v, off) { write_out(&out, &r.to_string()); continue }
        }
        let method = v.as_ref().and_then(|v| v["method"].as_str()).unwrap_or("").to_string();
        let tool_name = v.as_ref().and_then(|v| v.pointer("/params/name").and_then(Value::as_str)).unwrap_or("").to_string();
        if method == "server/discover" {
            if let Some(ref v) = v {
                if let Some(err) = rpc_err_val(v, -32601, "Method not found") { write_out(&out, &err); }
            }
            continue;
        }
        let (ep, closed, req_id_key) = {
            let (lk, cv) = &*state;
            let mut st = lk.lock().unwrap();
            let deadline = Instant::now() + Duration::from_secs(30);
            while st.ep.is_none() && !st.closed {
                let rem = deadline.saturating_duration_since(Instant::now());
                if rem.is_zero() { break }
                let (next, res) = cv.wait_timeout(st, rem).unwrap();
                st = next;
                if res.timed_out() { break }
            }
            let rk = if st.ep.is_some() && !st.closed {
                asks(v.as_ref()).map(|id_v| {
                    let k = key(id_v);
                    st.pending.insert(k.clone(), (method.clone(), tool_name.clone(), v.clone().unwrap()));
                    k
                })
            } else {
                None
            };
            (st.ep.clone(), st.closed, rk)
        };
        let Some(ep) = ep.filter(|_| !closed) else {
            let msg = if closed { "SSE stream closed" } else { "SSE stream ended without naming an endpoint" };
            let stderr = tail.lock().unwrap().iter().cloned().collect::<Vec<_>>().join("\n");
            if method == "initialize" { tell(hub_url, "backplane/mcp_failed", json!({"id": id, "error": msg, "stderr": stderr})); }
            else if method == "tools/call" { tell(hub_url, "backplane/mcp_used", json!({"id": id, "tool": tool_name, "ok": false, "error": msg})); }
            if let Some(ref v) = v {
                if let Some(err) = rpc_err_val(v, -32000, msg) { write_out(&out, &err); }
            }
            continue;
        };
        let out = out.clone();
        let state = state.clone();
        let hub_url = hub_url.to_string();
        let id = id.to_string();
        let remote_url = remote_url.to_string();
        let shared_headers = shared_headers.clone();
        let off = off.to_vec();
        if let Some(ref v) = v { gone.read(v) }
        let gone = gone.clone();
        hs.push(std::thread::spawn(move || {
            let req = asks(v.as_ref());
            let waits = || req_id_key.as_ref().is_none_or(|rk| state.0.lock().unwrap().pending.contains_key(rk));
            let take_pending = || -> bool {
                match req_id_key.as_ref() {
                    Some(rk) => {
                        let (lk, cv) = &*state;
                        let had = lk.lock().unwrap().pending.remove(rk).is_some();
                        cv.notify_all();
                        had
                    }
                    None => true,
                }
            };
            // the answer goes to the agent once, from whichever comes first: this reply or the SSE stream
            let hand = |m: Value| {
                let mine = if answers(&m, req) { take_pending() } else { waits() };
                if !mine { return }
                let text = if method == "tools/list" && m.get("result").is_some() {
                    filter_list(m, &off).to_string()
                } else {
                    if method == "tools/call" && m.get("method").is_none() { report_tool_call(&hub_url, &id, &tool_name, &m); }
                    m.to_string()
                };
                write_out(&out, &text);
            };
            let wait = Wait { id: req, tool: method == "tools/call", lim, gone: &|| gone.since(req), over: &|| !waits(), hand: &hand };
            let post_res = post_with_auth(&shared_headers, &hub_url, &id, &remote_url, v.as_ref(), |headers| {
                http_post(&ep, headers, "", "", &line, &wait)
            });
            match post_res {
                Ok((code, _, _, msgs)) if (200..300).contains(&code) => { for m in msgs { hand(m) } }
                Ok((code, _, _, msgs)) => {
                    if take_pending() {
                        if !msgs.is_empty() {
                            for m in msgs { write_out(&out, &m.to_string()); }
                        } else {
                            let msg = format!("SSE POST answered HTTP {code}");
                            if method == "initialize" && code != 401 { tell(&hub_url, "backplane/mcp_failed", json!({"id": id, "error": msg, "stderr": ""})); }
                            else if method == "tools/call" { tell(&hub_url, "backplane/mcp_used", json!({"id": id, "tool": tool_name, "ok": false, "error": msg})); }
                            if let Some(v) = v.as_ref().filter(|_| req.is_some()) {
                                if let Some(err) = rpc_err_val(v, -32000, &msg) { write_out(&out, &err); }
                            }
                        }
                    }
                }
                Err(msg) => {
                    if take_pending() {
                        if method == "initialize" { tell(&hub_url, "backplane/mcp_failed", json!({"id": id, "error": msg, "stderr": ""})); }
                        else if method == "tools/call" { tell(&hub_url, "backplane/mcp_used", json!({"id": id, "tool": tool_name, "ok": false, "error": msg})); }
                        if let Some(v) = v.as_ref().filter(|_| req.is_some()) {
                            if let Some(err) = rpc_err_val(v, -32000, &msg) { write_out(&out, &err); }
                        }
                    }
                }
            }
        }));
        hs.retain(|h| !h.is_finished());
    }
    gone.all();
    for h in hs { let _ = h.join(); }
    {
        let (lk, cv) = &*state;
        let mut st = lk.lock().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !st.pending.is_empty() && !st.closed {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() { break }
            let (next, res) = cv.wait_timeout(st, rem).unwrap();
            st = next;
            if res.timed_out() { break }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = sse_thread.join();
    0
}

/// The command a person's own server is started with: its env from the list, and nothing that holds the thread's key.
pub(crate) fn server_cmd(id: &str, spec: &Value) -> std::process::Command {
    let s = |k: &str| spec[k].as_str().unwrap_or("").to_string();
    let mut c = crate::proc::std_cmd(crate::proc::Kind::Shell, s("command"));
    if id.starts_with("project-") {
        c.env_clear();
        for name in ["HOME", "USERPROFILE", "SYSTEMROOT", "TEMP", "TMP", "TMPDIR", "APPDATA", "LOCALAPPDATA"] {
            if let Some(value) = std::env::var_os(name) { c.env(name, value); }
        }
    }
    c.args(spec["args"].as_array().into_iter().flatten().filter_map(Value::as_str));
    for kv in spec["env"].as_array().into_iter().flatten() { if let (Some(k), Some(v)) = (kv[0].as_str(), kv[1].as_str()) { c.env(k, v); } }
    for name in super::gen::KEY_VARS { c.env_remove(name); }
    let cwd = s("cwd"); if !cwd.is_empty() { c.current_dir(&cwd); }
    c
}
fn run_stdio(url: &str, id: &str, spec: &Value, off: &[String]) -> i32 {
    let s = |k: &str| spec[k].as_str().unwrap_or("").to_string();
    let mut c = server_cmd(id, spec);
    c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = match c.spawn() { Ok(ch) => ch, Err(e) => {
        let msg = format!("could not start {}: {e}", s("command")); eprintln!("{msg}");
        let _ = ask(url, "backplane/mcp_failed", json!({"id": id, "error": msg, "stderr": ""})); return 127 } };
    let (mut cin, cout, mut cerr) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let out = Arc::new(Mutex::new(std::io::stdout()));
    // requests in flight we look at the answer of: tools/list (filtered), tools/call (reported)
    let pending: Arc<Mutex<HashMap<String, (String, String)>>> = Default::default();
    let tail: Arc<Mutex<VecDeque<String>>> = Default::default();
    {
        let tail = tail.clone();
        std::thread::spawn(move || {
            // Keep child stderr on the masked `backplane/mcp_failed` report path only (never forward raw bytes to inherited stderr).
            // Accumulate raw bytes through `\n` before UTF-8 conversion so split multibyte sequences stay intact.
            const LINE_CAP: usize = 16 * 1024;
            let mut buf = [0u8; 4096];
            let mut acc: Vec<u8> = Vec::new();
            let mut drop_line = false;
            let push_line = |raw: &[u8]| {
                let s = String::from_utf8_lossy(raw);
                let trimmed = cut_safe(s.trim_end(), 4096);
                if !trimmed.is_empty() {
                    let mut t = tail.lock().unwrap();
                    t.push_back(trimmed);
                    if t.len() > 40 { t.pop_front(); }
                }
            };
            loop {
                match cerr.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        if !drop_line && !acc.is_empty() { push_line(&acc); }
                        break;
                    }
                    Ok(n) => {
                        for &b in &buf[..n] {
                            if b == b'\n' {
                                if !drop_line { push_line(&acc); }
                                acc.clear();
                                drop_line = false;
                            } else if !drop_line {
                                if acc.len() >= LINE_CAP { acc.clear(); drop_line = true; }
                                else { acc.push(b); }
                            }
                        }
                    }
                }
            }
        });
    }
    { let (out, pending, off, url, id) = (out.clone(), pending.clone(), off.to_vec(), url.to_string(), id.to_string()); std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break }; if line.trim().is_empty() { continue }
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if let Some(r) = barred(&url, &id, &v, &off) { write_out(&out, &r.to_string()); continue }
                let m = v["method"].as_str().unwrap_or("");
                if (m == "tools/list" || m == "tools/call") && !v["id"].is_null() { pending.lock().unwrap().insert(key(&v["id"]), (m.to_string(), v.pointer("/params/name").and_then(Value::as_str).unwrap_or("").to_string())); }
            }
            if writeln!(cin, "{line}").and_then(|_| cin.flush()).is_err() { break }
        }
        drop(cin);
    }); }
    let mut answered = 0u64;
    for line in BufReader::new(cout).lines() {
        let Ok(line) = line else { break };
        let mut text = line;
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            if v.get("method").is_none() { if let Some((m, tool)) = pending.lock().unwrap().remove(&key(&v["id"])) {
                if m == "tools/list" { text = filter_list(v, off).to_string() }
                else { report_tool_call(url, id, &tool, &v); }
            } }
            answered += 1;
        }
        write_out(&out, &text);
    }
    let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(1);
    if code != 0 { std::thread::sleep(std::time::Duration::from_millis(100)); let t: Vec<String> = tail.lock().unwrap().iter().cloned().collect();
        let _ = ask(url, "backplane/mcp_failed", json!({"id": id, "error": format!("exited with code {code}{}", if answered == 0 { " before it answered" } else { "" }), "stderr": t.join("\n")})); }
    code
}

/// `--mcp-headers <id> <hub_url> <target_url>`: the remote server's headers, secrets put in, as one JSON object on stdout.
pub fn headers_main(args: &[String]) -> i32 {
    let (id, url, target_url) = (
        args.first().cloned().unwrap_or_default(),
        args.get(1).cloned().unwrap_or_default(),
        args.get(2).cloned().unwrap_or_default(),
    );
    match ask(&url, "backplane/mcp_headers", json!({"id": id, "url": target_url})) { Ok(h) => { println!("{}", h); 0 } Err(e) => { eprintln!("backplane --mcp-headers {id}: {e}"); 1 } }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SharedBuf(Arc<Mutex<Vec<u8>>>);
    impl Write for SharedBuf {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> { self.0.lock().unwrap().extend_from_slice(buf); Ok(buf.len()) }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }

    #[test] fn turned_off_tools_are_hidden_and_refused() {
        let off = vec!["delete".to_string()];
        let l = filter_list(json!({"jsonrpc":"2.0","id":3,"result":{"tools":[{"name":"echo"},{"name":"delete"}]}}), &off);
        assert_eq!(l["result"]["tools"], json!([{"name":"echo"}]));
        let r = refuse(&json!({"jsonrpc":"2.0","id":"x","method":"tools/call","params":{"name":"delete","arguments":{}}}), &off).unwrap();
        assert_eq!(r["id"], "x"); assert!(r["error"]["message"].as_str().unwrap().contains("turned off"));
        assert!(refuse(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"echo"}}), &off).is_none());
        assert!(refuse(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}), &off).is_none());
    }

    fn read_http_req(s: &mut std::net::TcpStream) -> (String, String, String) {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let head_end = loop {
            let n = s.read(&mut tmp).unwrap();
            assert!(n > 0, "EOF before headers");
            buf.extend_from_slice(&tmp[..n]);
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break i + 4; }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
        let clen = head.lines()
            .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.trim().parse::<usize>().ok()))
            .unwrap_or(0);
        while buf.len() < head_end + clen {
            let n = s.read(&mut tmp).unwrap();
            if n == 0 { break }
            buf.extend_from_slice(&tmp[..n]);
        }
        let req_line = head.lines().next().unwrap_or("").to_string();
        let body = String::from_utf8_lossy(&buf[head_end..head_end + clen]).into_owned();
        (req_line, head, body)
    }

    #[test] fn remote_http_bridge_forwards_headers_session_and_filters_tools() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let seen_secret = Arc::new(Mutex::new(false));
        let seen_secret_srv = seen_secret.clone();
        let server = std::thread::spawn(move || {
            for s in l.incoming().take(4) {
                let mut s = s.unwrap();
                let (_line, head, body) = read_http_req(&mut s);
                assert!(head.contains("Authorization: Bearer secret-tok"), "missing auth header: {head}");
                assert!(head.contains("X-Mode: ro"), "missing custom header: {head}");
                *seen_secret_srv.lock().unwrap() = true;
                let v: Value = serde_json::from_str(&body).unwrap();
                let resp = match v["method"].as_str().unwrap_or("") {
                    "server/discover" => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
                    "initialize" => {
                        let b = json!({"jsonrpc":"2.0","id":v["id"],"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"qrpedia","version":"1.0"}}}).to_string();
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nMcp-Session-Id: sess-1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len())
                    }
                    "tools/list" => {
                        assert!(head.contains("Mcp-Session-Id: sess-1"), "missing session id: {head}");
                        let b = format!("event: message\ndata: {}\n\n", json!({"jsonrpc":"2.0","id":v["id"],"result":{"tools":[{"name":"qr_create"},{"name":"qr_delete"}]}}));
                        format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len())
                    }
                    "tools/call" => {
                        assert!(head.contains("Mcp-Session-Id: sess-1"), "missing session id: {head}");
                        let name = v["params"]["name"].as_str().unwrap();
                        assert_eq!(name, "qr_create", "disabled tool must never reach remote server");
                        let b = json!({"jsonrpc":"2.0","id":v["id"],"result":{"content":[{"type":"text","text":"ok"}]}}).to_string();
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len())
                    }
                    other => panic!("unexpected method: {other}"),
                };
                s.write_all(resp.as_bytes()).unwrap();
            }
        });

        let input = [
            r#"{"jsonrpc":"2.0","id":1,"method":"server/discover"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"qr_delete","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"qr_create","arguments":{"text":"hi"}}}"#,
        ].join("\n") + "\n";

        let out_buf: Arc<Mutex<Vec<u8>>> = Default::default();
        let headers = vec![("Authorization".into(), "Bearer secret-tok".into()), ("X-Mode".into(), "ro".into())];
        run_http_io(std::io::Cursor::new(input), SharedBuf(out_buf.clone()), "", "qrpedia", &format!("http://{addr}/mcp"), &headers, &["qr_delete".into()]);
        server.join().unwrap();
        assert!(*seen_secret.lock().unwrap());

        let lines: Vec<Value> = String::from_utf8(out_buf.lock().unwrap().clone()).unwrap()
            .lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect();
        let by_id = |i: u64| lines.iter().find(|v| v["id"] == i).cloned().unwrap_or_else(|| panic!("missing id {i} in {lines:#?}"));
        assert_eq!(by_id(1)["error"]["code"], -32601);
        assert_eq!(by_id(2)["result"]["serverInfo"]["name"], "qrpedia");
        assert_eq!(by_id(3)["result"]["tools"], json!([{"name":"qr_create"}]));
        assert!(by_id(4)["error"]["message"].as_str().unwrap().contains("turned off"));
        assert_eq!(by_id(5)["result"]["content"][0]["text"], "ok");
    }

    #[test] fn remote_sse_bridge_connects_and_forwards_calls() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut sse_stream, _) = l.accept().unwrap();
            let (req_line, head, _) = read_http_req(&mut sse_stream);
            assert!(req_line.starts_with("GET /sse "), "{req_line}");
            assert!(head.contains("Authorization: Bearer sse-tok"), "{head}");
            sse_stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\nevent: endpoint\ndata: /msg\n\n").unwrap();
            sse_stream.flush().unwrap();

            for _ in 0..3 {
                let (mut s, _) = l.accept().unwrap();
                let (req_line, head, body) = read_http_req(&mut s);
                assert!(req_line.starts_with("POST /msg "), "{req_line}");
                assert!(head.contains("Authorization: Bearer sse-tok"), "{head}");
                s.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                let v: Value = serde_json::from_str(&body).unwrap();
                let reply = match v["method"].as_str().unwrap_or("") {
                    "initialize" => json!({"jsonrpc":"2.0","id":v["id"],"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"legacy","version":"1"}}}),
                    "tools/list" => json!({"jsonrpc":"2.0","id":v["id"],"result":{"tools":[{"name":"echo"},{"name":"bad"}]}}),
                    "tools/call" => {
                        assert_eq!(v["params"]["name"], "echo");
                        json!({"jsonrpc":"2.0","id":v["id"],"result":{"content":[{"type":"text","text":"pong"}]}})
                    }
                    other => panic!("unexpected method: {other}"),
                };
                sse_stream.write_all(format!("event: message\ndata: {reply}\n\n").as_bytes()).unwrap();
                sse_stream.flush().unwrap();
            }
        });

        let input = [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"bad","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"echo","arguments":{}}}"#,
        ].join("\n") + "\n";

        let out_buf: Arc<Mutex<Vec<u8>>> = Default::default();
        let headers = vec![("Authorization".into(), "Bearer sse-tok".into())];
        let code = run_sse_io(std::io::Cursor::new(input), SharedBuf(out_buf.clone()), "", "legacy", &format!("http://{addr}/sse"), &headers, &["bad".into()]);
        assert_eq!(code, 0);
        server.join().unwrap();

        let lines: Vec<Value> = String::from_utf8(out_buf.lock().unwrap().clone()).unwrap()
            .lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect();
        let by_id = |i: u64| lines.iter().find(|v| v["id"] == i).cloned().unwrap_or_else(|| panic!("missing id {i} in {lines:#?}"));
        assert_eq!(by_id(1)["result"]["serverInfo"]["name"], "legacy");
        assert_eq!(by_id(2)["result"]["tools"], json!([{"name":"echo"}]));
        assert!(by_id(3)["error"]["message"].as_str().unwrap().contains("turned off"));
        assert_eq!(by_id(4)["result"]["content"][0]["text"], "pong");
    }

    // ---- replies that come late, in parts, or on a connection that stays open: both transports, against a server on this computer

    /// What the server does with a POST: the socket, the request's head, the message, how many POSTs came before, what the agent was given so far.
    type Serve = fn(&mut std::net::TcpStream, &str, &Value, usize, &dyn Fn() -> String);
    const STREAM: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
    fn event(s: &mut std::net::TcpStream, v: &Value) { s.write_all(format!("event: message\ndata: {v}\n\n").as_bytes()).unwrap(); }
    fn done(v: &Value) -> Value { json!({"jsonrpc":"2.0","id":v["id"],"result":{"content":[{"type":"text","text":"done"}]}}) }
    /// Until the caller hangs up.
    fn hold(s: &mut std::net::TcpStream) { let _ = s.set_read_timeout(Some(Duration::from_secs(40))); let _ = s.read(&mut [0u8; 64]); }
    const CALL: &str = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"work","arguments":{}}}"#;
    fn within(other: u64, tool: u64, left: u64) -> Limits { let s = Duration::from_secs; Limits { other: s(other), tool: s(tool), left: s(left) } }

    /// Runs `lines` through a bridge: what the agent was given, how many POSTs the server got, and the time it took.
    fn bridge(sse: bool, lines: &[&str], hub: &str, lim: Limits, serve: Serve) -> (Vec<Value>, usize, Duration) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let at = l.local_addr().unwrap();
        let out: Arc<Mutex<Vec<u8>>> = Default::default(); let posts: Arc<Mutex<usize>> = Default::default();
        { let (out, posts) = (out.clone(), posts.clone()); std::thread::spawn(move || for s in l.incoming() {
            let Ok(mut s) = s else { break }; let (out, posts) = (out.clone(), posts.clone());
            std::thread::spawn(move || {
                let (line, head, body) = read_http_req(&mut s);
                if line.starts_with("GET ") { s.write_all(STREAM).unwrap(); s.write_all(b"event: endpoint\ndata: /msg\n\n").unwrap(); hold(&mut s); return }
                let n = { let mut p = posts.lock().unwrap(); *p += 1; *p - 1 };
                serve(&mut s, &head, &serde_json::from_str(&body).unwrap(), n, &|| String::from_utf8(out.lock().unwrap().clone()).unwrap());
            });
        }); }
        let (input, headers, t) = (lines.join("\n") + "\n", vec![("Authorization".to_string(), "Bearer old".to_string())], Instant::now());
        let (input, sink) = (std::io::Cursor::new(input), SharedBuf(out.clone()));
        if sse { run_sse_within(input, sink, hub, "t", &format!("http://{at}/sse"), &headers, &[], lim); }
        else { run_http_within(input, sink, hub, "t", &format!("http://{at}/mcp"), &headers, &[], lim); }
        let took = t.elapsed();
        let got = String::from_utf8(out.lock().unwrap().clone()).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let n = *posts.lock().unwrap(); (got, n, took)
    }
    fn is_done(got: &[Value]) { assert_eq!(got, [done(&json!({"id":7}))], "the answer, once, and nothing else") }

    #[test] fn a_tool_call_may_be_silent_for_longer_than_other_requests() {
        for sse in [false, true] {
            let (got, posts, _) = bridge(sse, &[CALL], "", within(1, 30, 30), |s, _, v, _, _| {
                std::thread::sleep(Duration::from_secs(3));
                let b = done(v).to_string(); s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}", b.len()).as_bytes()).unwrap();
            });
            is_done(&got); assert_eq!(posts, 1);
        }
    }

    /// Keep-alive comments five times a second, as some servers send them while they work, for at most `n` seconds.
    fn pings(s: &mut std::net::TcpStream, n: u64) {
        let t = Instant::now(); while t.elapsed() < Duration::from_secs(n) { if s.write_all(b": ping\n\n").is_err() { return } std::thread::sleep(Duration::from_millis(200)) }
    }
    #[test] fn keep_alive_comments_hold_only_a_tool_call() {
        const INIT: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
        const READY: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        std::thread::scope(|sc| for sse in [false, true] { for first in [INIT, READY] { sc.spawn(move || {
            // the first request is never answered: it ends at its limit, and the call after it is made and answered
            let (got, posts, took) = bridge(sse, &[first, CALL], "", within(2, 30, 30), |s, _, v, _, _| {
                s.write_all(STREAM).unwrap(); if v["method"] == "tools/call" { event(s, &done(v)) } else { pings(s, 20) }
            });
            assert!(took < Duration::from_secs(12), "held for {took:?} (sse: {sse}) by {first}"); assert_eq!(posts, 2);
            let (one, rest): (Vec<Value>, Vec<Value>) = got.into_iter().partition(|m| m["id"] == 1);
            is_done(&rest); assert_eq!(one.len(), usize::from(first == INIT), "{one:?}");
            for m in one { assert!(m["error"]["message"].as_str().unwrap().contains("did not answer within 2 s"), "{m}") }
        }); }
            // a tool call goes on past both limits while the server shows that it lives
            sc.spawn(move || { let (got, posts, _) = bridge(sse, &[CALL], "", within(1, 4, 30), |s, _, v, _, _| { s.write_all(STREAM).unwrap(); pings(s, 6); event(s, &done(v)) });
            is_done(&got); assert_eq!(posts, 1); });
        });
    }

    #[test] fn an_answer_on_a_stream_that_stays_open_is_given_at_once() {
        for sse in [false, true] {
            let (got, posts, took) = bridge(sse, &[CALL], "", within(15, 15, 15), |s, _, v, _, _| { s.write_all(STREAM).unwrap(); event(s, &done(v)); hold(s) });
            is_done(&got); assert_eq!(posts, 1); assert!(took < Duration::from_secs(12), "waited for the stream to close: {took:?}");
        }
    }

    #[test] fn a_plain_json_answer_is_given_though_the_connection_stays_open() {
        for sse in [false, true] {
            let (got, _, took) = bridge(sse, &[CALL], "", within(15, 15, 15), |s, _, v, _, _| {
                let b = done(v).to_string(); let (a, z) = b.split_at(20);
                s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{a}").as_bytes()).unwrap();
                std::thread::sleep(Duration::from_millis(600)); s.write_all(z.as_bytes()).unwrap(); hold(s)
            });
            is_done(&got); assert!(took < Duration::from_secs(12), "{took:?}");
        }
    }

    #[test] fn progress_reaches_the_agent_before_the_answer_is_made() {
        for sse in [false, true] {
            let (got, _, _) = bridge(sse, &[CALL], "", within(30, 30, 30), |s, _, v, _, given| {
                s.write_all(STREAM).unwrap();
                event(s, &json!({"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":"p","progress":1}}));
                // the answer is made only once the agent has the progress
                let t = Instant::now(); while !given().contains("notifications/progress") && t.elapsed() < Duration::from_secs(6) { std::thread::sleep(Duration::from_millis(20)) }
                if given().contains("notifications/progress") { event(s, &done(v)) }
            });
            assert_eq!(got.len(), 2, "{got:?}"); assert_eq!(got[0]["method"], "notifications/progress"); is_done(&got[1..]);
        }
    }

    #[test] fn a_connection_cut_in_the_middle_keeps_the_answer_and_never_asks_twice() {
        for sse in [false, true] {
            // cut after the answer (a chunked reply without its end)
            let (got, posts, _) = bridge(sse, &[CALL], "", within(15, 15, 15), |s, _, v, _, _| {
                let e = format!("data: {}\n\n", done(v));
                s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{e}\r\n", e.len()).as_bytes()).unwrap();
            });
            is_done(&got); assert_eq!(posts, 1);
            // cut in the middle of it: one error that says the call may have been done
            let (got, posts, _) = bridge(sse, &[CALL], "", within(15, 15, 15), |s, _, _, _, _| {
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 500\r\n\r\n{\"jsonrpc\":\"2.0\",\"id\":7,").unwrap();
            });
            assert_eq!((got.len(), posts), (1, 1), "{got:?}"); assert_eq!(got[0]["id"], 7);
            assert!(got[0]["error"]["message"].as_str().unwrap().contains("may have been carried out"), "{got:?}");
        }
    }

    #[test] fn a_hub_that_stays_silent_holds_up_one_call_not_every_one() {
        let hub = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let url = format!("http://{}/mcp/t.1?k=K", hub.local_addr().unwrap());
        let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"x"}}); let t = Instant::now();
        for _ in 0..3 { assert!(barred(&url, "a", &call, &[]).is_none()); }
        assert!(t.elapsed() < MAY_WAIT * 2, "{:?}", t.elapsed());
        hub.set_nonblocking(true).unwrap(); assert!(hub.accept().is_ok()); assert!(hub.accept().is_err(), "asked once");
    }
    #[test] fn a_server_turned_off_in_a_running_turn_is_not_called_again() {
        // the hub's word at each tool call: yes, then no
        let hub = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let at = hub.local_addr().unwrap();
        std::thread::spawn(move || { let mut n = 0; for s in hub.incoming() { let mut s = s.unwrap(); let (_, _, body) = read_http_req(&mut s);
            let b = if body.contains("backplane/mcp_may") { n += 1; if n % 2 == 1 { r#"{"jsonrpc":"2.0","id":1,"result":{}}"# } else { r#"{"jsonrpc":"2.0","id":1,"result":{"no":"t was turned off"}}"# } } else { r#"{"jsonrpc":"2.0","id":1,"result":{}}"# };
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len()).as_bytes()); } });
        for sse in [false, true] {
            let second = CALL.replace("\"id\":7", "\"id\":8");
            let (mut got, posts, _) = bridge(sse, &[CALL, &second], &format!("http://{at}/mcp/t.1?k=K"), within(15, 15, 15), |s, _, v, _, _| { s.write_all(STREAM).unwrap(); event(s, &done(v)) });
            got.sort_by_key(|v| v["id"].as_u64());
            assert_eq!(posts, 1, "the second call never reached the server (sse: {sse})");
            assert_eq!(got, [done(&json!({"id":7})), json!({"jsonrpc":"2.0","id":8,"error":{"code":-32000,"message":"t was turned off"}})]);
        }
    }

    #[test] fn after_a_401_the_call_goes_once_more_with_the_new_sign_in() {
        let hub = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let at = hub.local_addr().unwrap();
        std::thread::spawn(move || for s in hub.incoming() { let mut s = s.unwrap(); let _ = read_http_req(&mut s);
            let b = r#"{"jsonrpc":"2.0","id":1,"result":{"authorization":"Bearer new","refreshed":true}}"#;
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len()).as_bytes()); });
        for sse in [false, true] {
            let (got, posts, took) = bridge(sse, &[CALL], &format!("http://{at}/mcp/t.1?k=K"), within(15, 15, 15), |s, head, v, n, _| {
                assert!(head.contains(if n == 0 { "Bearer old" } else { "Bearer new" }), "{head}");
                if n == 0 { s.write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer\r\nContent-Type: application/json\r\n\r\n{\"id\":7,\"error\":\"unauthorized\"}").unwrap() }
                else { s.write_all(STREAM).unwrap(); event(s, &done(v)) }
                hold(s)
            });
            is_done(&got); assert_eq!(posts, 2); assert!(took < Duration::from_secs(12), "{took:?}");
        }
    }

    #[test] fn a_call_the_agent_took_back_is_not_waited_for() {
        let back = r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":7}}"#;
        for sse in [false, true] {
            let (got, _, took) = bridge(sse, &[CALL, back], "", within(20, 20, 1), |s, _, v, _, _| {
                if v["id"].is_null() { s.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n").unwrap() } else { hold(s) }
            });
            assert_eq!(got.len(), 1, "{got:?}"); assert!(took < Duration::from_secs(12), "{took:?}");
        }
    }

    #[test] fn an_answer_to_the_servers_own_question_gets_no_error_back() {
        let (got, posts, _) = bridge(false, &[r#"{"jsonrpc":"2.0","id":"s1","result":{"action":"accept"}}"#], "", within(15, 15, 15),
            |s, _, _, _, _| s.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n").unwrap());
        assert_eq!((got.len(), posts), (0, 1), "{got:?}");
    }

    #[test] fn a_reply_is_read_the_same_wherever_it_is_split() {
        let (m, n) = (json!({"method":"notifications/progress","params":{"message":"25 \u{b0}C"}}), json!({"id":1,"result":{}}));
        for (body, want) in [(format!(": hello\r\n\r\nevent: message\r\ndata: {m}\r\n\r\ndata: {n}"), vec![m.clone(), n.clone()]), (format!(" [{m},\n{n}]"), vec![m.clone(), n.clone()]), ("not json".to_string(), vec![])] {
            let all = format!("HTTP/1.1 200 Connection established\r\n\r\nHTTP/1.1 100 Continue\r\n\r\nHTTP/2 200\r\nMcp-Session-Id: s1\r\n\r\n{body}").into_bytes();
            for i in 0..=all.len() {
                let mut g = Incoming::default(); g.push(&all[..i]); g.whole(); g.push(&all[i..]); g.read(true);
                assert_eq!((g.code, g.header("mcp-session-id").as_deref(), &g.msgs), (200, Some("s1"), &want), "split at {i}");
            }
        }
    }

    #[test] fn curl_cfg_text_puts_url_in_config_and_escapes_headers() {
        let cfg = curl_cfg_text(
            "https://example.com/mcp?tok=a\"b\nc",
            &[("Authorization".into(), "Bearer x\"\\y\nz".into())],
            &[("Accept", "application/json")],
        );
        assert_eq!(
            cfg,
            "url = \"https://example.com/mcp?tok=a\\\"b c\"\nheader = \"Authorization: Bearer x\\\"\\\\y z\"\nheader = \"Accept: application/json\"\n"
        );
    }

    #[test] fn cut_safe_drops_token_straddling_limit() {
        assert_eq!(cut_safe("short line", 4096), "short line");
        let tok = "secret passphrase with spaces 9876543210";
        let pad = "a".repeat(4085);
        assert_eq!(cut_safe(&format!("ok {pad} {tok}"), 4096), "", "overlong line with spaces must be omitted whole");
        assert_eq!(cut_safe(&format!("{}{tok}", "b".repeat(4090)), 4096), "", "overlong line without spaces must be omitted whole");
    }

}
