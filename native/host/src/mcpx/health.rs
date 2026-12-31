//! The live check a card's Test runs (and `mcp_test`): start the server as an agent would, `initialize`, then list its tools, resources and
//! prompts. A stdio server runs here (the hub's machine, where its agents run); a remote one is reached with curl (streamable HTTP: POSTs with
//! the session id it gives; SSE: the event stream and the endpoint it names). What it said on stderr is kept, its last lines, for the card.
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

/// A server ready to start: env and headers with the vault's values put in.
#[derive(Clone, Debug, Default)]
pub struct Resolved { pub transport: String, pub command: String, pub args: Vec<String>, pub env: Vec<(String, String)>, pub cwd: String, pub url: String, pub headers: Vec<(String, String)> }

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Tool { pub name: String, #[serde(default)] pub description: String }
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Report {
    pub ok: bool, pub at: u64, pub ms: u64,
    #[serde(default)] pub server: String, #[serde(default)] pub version: String,
    #[serde(default)] pub tools: Vec<Tool>, #[serde(default)] pub resources: usize, #[serde(default)] pub prompts: usize,
    #[serde(default)] pub error: String, #[serde(default)] pub stderr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub http_status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub www_authenticate: Option<String>,
}
impl Report {
    /// Scrubs any secret values out of every server-controlled string in the report; returns true if anything changed.
    pub(super) fn mask_in_place(&mut self) -> bool {
        let mut changed = false;
        let mut scrub = |s: &mut String| {
            if s.is_empty() { return }
            let m = crate::settings::mask::mask(s);
            if m != *s { *s = m; changed = true; }
        };
        scrub(&mut self.server);
        scrub(&mut self.version);
        scrub(&mut self.error);
        scrub(&mut self.stderr);
        for t in &mut self.tools {
            scrub(&mut t.name);
            scrub(&mut t.description);
        }
        if let Some(w) = self.www_authenticate.as_mut() { scrub(w); }
        changed
    }
}

pub const TIMEOUT: Duration = Duration::from_secs(90); // a first `npx -y` or `uvx` downloads the package
const PROTO: &str = "2025-06-18";
fn init() -> Value { json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":PROTO,"capabilities":{},"clientInfo":{"name":"backplane-check","version":"1"}}}) }
fn req(id: u64, m: &str) -> Value { json!({"jsonrpc":"2.0","id":id,"method":m,"params":{}}) }

/// Fills a report from the answers to initialize (1), tools/list (2), resources/list (3), prompts/list (4).
pub fn digest(r: &mut Report, answers: &[Value]) {
    let by = |id: u64| answers.iter().find(|a| a["id"] == id);
    if let Some(a) = by(1) {
        if let Some(e) = a.get("error") { r.error = format!("initialize failed: {}", e["message"].as_str().unwrap_or("")); return }
        r.server = a.pointer("/result/serverInfo/name").and_then(Value::as_str).unwrap_or("").into(); r.version = a.pointer("/result/serverInfo/version").and_then(Value::as_str).unwrap_or("").into();
    } else { if r.error.is_empty() { r.error = "it did not answer initialize".into() } return }
    // A server can offer only resources or prompts. If it advertised tools, an
    // empty list is fine, but a disconnect or a malformed answer is not a list.
    if by(1).and_then(|a| a.pointer("/result/capabilities/tools")).is_some() {
        match by(2) {
            None => { r.error = "No answer to tools/list. Check that the server is still running, then press Test.".into(); return }
            Some(a) if a.get("error").is_none() && !a.pointer("/result/tools").is_some_and(Value::is_array) => {
                r.error = "Invalid answer to tools/list. Check the server version, then press Test.".into();
                return
            }
            _ => {}
        }
    }
    match by(2) { Some(a) if a.get("error").is_none() => r.tools = a.pointer("/result/tools").and_then(Value::as_array).into_iter().flatten().map(|t| Tool { name: t["name"].as_str().unwrap_or("").into(), description: t["description"].as_str().unwrap_or("").lines().next().unwrap_or("").chars().take(200).collect() }).collect(),
        Some(a) => { r.error = format!("tools/list failed: {}", a["error"]["message"].as_str().unwrap_or("")); return } None => {} }
    r.resources = by(3).and_then(|a| a.pointer("/result/resources")).and_then(Value::as_array).map_or(0, Vec::len);
    r.prompts = by(4).and_then(|a| a.pointer("/result/prompts")).and_then(Value::as_array).map_or(0, Vec::len);
    r.ok = true; r.error.clear();
}

pub async fn check(s: &Resolved, now: u64) -> Report {
    let t0 = Instant::now();
    let mut r = match s.transport.as_str() { "stdio" => stdio(s).await, "sse" => sse(s).await, _ => http(s).await };
    r.at = now; r.ms = t0.elapsed().as_millis() as u64; r
}

async fn stdio(s: &Resolved) -> Report {
    let mut r = Report::default();
    let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Shell, &s.command);
    c.args(&s.args).envs(s.env.iter().map(|(k, v)| (k.as_str(), v.as_str()))).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    if !s.cwd.is_empty() { c.current_dir(&s.cwd); }
    let mut ch = match c.spawn() { Ok(ch) => ch, Err(e) => { r.error = format!("could not start {}: {e}", s.command); return r } };
    let (mut cin, cout, mut cerr) = (ch.stdin.take().unwrap(), ch.stdout.take().unwrap(), ch.stderr.take().unwrap());
    let errt = tokio::spawn(async move {
        const CAP: usize = 1 << 20;
        let mut b = Vec::new();
        let _ = (&mut cerr).take(CAP as u64).read_to_end(&mut b).await;
        // If stderr hit the cap, drop any partial trailing line/chunk so a secret straddling the cap cannot be left half-masked.
        if b.len() >= CAP {
            if let Some(nl) = b.iter().rposition(|&c| c == b'\n') { b.truncate(nl); } else { b.clear(); }
        }
        String::from_utf8_lossy(&b).into_owned()
    });
    let mut answers = vec![];
    let run = async {
        let mut lines = BufReader::new(cout).lines();
        let send = |v: Value| format!("{v}\n");
        cin.write_all(send(init()).as_bytes()).await.ok()?;
        while let Ok(Some(l)) = lines.next_line().await {
            let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
            if v.get("method").is_some() { // a request of its own (roots/list, sampling): answered "not supported"
                if !v["id"].is_null() { let _ = cin.write_all(send(json!({"jsonrpc":"2.0","id":v["id"],"error":{"code":-32601,"message":"not supported"}})).as_bytes()).await; } continue }
            answers.push(v.clone());
            if v["id"] == 1 {
                if v.get("error").is_some() { break }
                let mut b = send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
                let caps = v.pointer("/result/capabilities").cloned().unwrap_or(json!({}));
                b.push_str(&send(req(2, "tools/list")));
                if caps.get("resources").is_some() { b.push_str(&send(req(3, "resources/list"))) }
                if caps.get("prompts").is_some() { b.push_str(&send(req(4, "prompts/list"))) }
                cin.write_all(b.as_bytes()).await.ok()?;
                let want: Vec<u64> = [Some(2), caps.get("resources").map(|_| 3), caps.get("prompts").map(|_| 4)].into_iter().flatten().collect();
                answers.retain(|a| a["id"] == 1); // what came before is kept, then the rest is waited for
                let mut have = vec![];
                while have.len() < want.len() { match lines.next_line().await { Ok(Some(l)) => { if let Ok(v) = serde_json::from_str::<Value>(&l) { if let Some(i) = v["id"].as_u64().filter(|i| want.contains(i)) { have.push(i); answers.push(v) } else if v.get("method").is_some() && !v["id"].is_null() { let _ = cin.write_all(send(json!({"jsonrpc":"2.0","id":v["id"],"error":{"code":-32601,"message":"not supported"}})).as_bytes()).await; } } } _ => break } }
                break
            }
        }
        Some(())
    };
    let timed_out = tokio::time::timeout(TIMEOUT, run).await.is_err();
    let _ = ch.start_kill(); let status = tokio::time::timeout(Duration::from_secs(3), ch.wait()).await.ok().and_then(|s| s.ok());
    r.stderr = tail(&crate::settings::mask::mask(&tokio::time::timeout(Duration::from_secs(2), errt).await.ok().and_then(|x| x.ok()).unwrap_or_default()));
    digest(&mut r, &answers);
    if timed_out && !r.ok { r.error = format!("no answer in {} s", TIMEOUT.as_secs()) }
    else if !r.ok && answers.is_empty() { r.error = match status.and_then(|s| s.code()) { Some(c) if c != 0 => format!("it exited with code {c} before it answered"), _ => "it closed its output without answering".into() } }
    r
}
/// The last lines of a stderr, 2000 characters at most.
pub fn tail(s: &str) -> String { let ls: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect(); let t = ls[ls.len().saturating_sub(12)..].join("\n"); let n = t.chars().count(); if n > 2000 { t.chars().skip(n - 2000).collect() } else { t } }

/// A curl config file (0600, in `plat::tmp::base()`, removed on drop) with the headers, so no header value is on a command line.
fn curl_cfg(s: &Resolved, extra: &[(String, String)]) -> std::io::Result<CurlCfgTmp> {
    let mut body = String::new();
    for (k, v) in s.headers.iter().chain(extra.iter()) { body.push_str(&format!("header = \"{}: {}\"\n", esc(k), esc(v))) }
    CurlCfgTmp::new("bp-mcpcheck", &body)
}
fn esc(s: &str) -> String { s.replace('\\', "\\\\").replace('"', "\\\"").replace(['\n', '\r'], " ") }

/// Shared temporary curl `-K` file helper for `mcpx/health.rs` and `mcpx/run.rs`.
/// Lives under `plat::tmp::base()` with `0700` dir and `0600` file from creation, named `<prefix>-<pid>-<rand>`
/// so leftovers from a killed hub or wrapper are swept safely at startup.
pub(super) struct CurlCfgTmp(pub std::path::PathBuf);
impl CurlCfgTmp {
    pub(super) fn new(prefix: &str, body: &str) -> std::io::Result<CurlCfgTmp> {
        use std::io::Write;
        let mut b = [0u8; 8];
        crate::plat::fs::random(&mut b)?;
        let base = crate::plat::tmp::base();
        std::fs::create_dir_all(&base)?;
        let d = base.join(format!("{prefix}-{}-{}", std::process::id(), hex::encode(b)));
        #[cfg(unix)] {
            use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
            std::fs::DirBuilder::new().mode(0o700).create(&d)?;
            let p = d.join("h");
            std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p)?.write_all(body.as_bytes())?;
            Ok(CurlCfgTmp(p))
        }
        #[cfg(not(unix))] {
            std::fs::create_dir_all(&d)?;
            let p = d.join("h");
            std::fs::write(&p, body)?;
            Ok(CurlCfgTmp(p))
        }
    }
}
impl Drop for CurlCfgTmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        if let Some(d) = self.0.parent() { let _ = std::fs::remove_dir(d); }
    }
}

/// Removes `bp-mcpcheck-*` and `bp-mcprun-*` leftovers left behind by a killed hub or wrapper process.
pub(super) fn sweep_curl_cfg_tmp() {
    sweep_curl_cfg_tmp_in(&crate::plat::tmp::base());
}

fn pid_definitely_dead(pid: u32) -> bool {
    if pid == 0 { return false }
    #[cfg(unix)] {
        // Only ESRCH proves the process is gone; EPERM means another user owns a live process.
        unsafe { libc::kill(pid as i32, 0) == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) }
    }
    #[cfg(not(unix))] { !crate::plat::proc::alive(pid) }
}

fn sweep_curl_cfg_tmp_in(dir: &std::path::Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let name = entry.file_name();
        let Some(s) = name.to_str() else { continue };
        let Some(rest) = s.strip_prefix("bp-mcpcheck-").or_else(|| s.strip_prefix("bp-mcprun-")) else { continue };
        // Only remove entries whose `<pid>-<rand>` owner is confirmed dead; skip legacy or uncertain names.
        let stale = rest
            .split_once('-')
            .and_then(|(pid_s, _)| pid_s.parse::<u32>().ok())
            .is_some_and(pid_definitely_dead);
        if stale { crate::plat::tmp::rm_tree(&entry.path()); }
    }
}
/// The JSON-RPC messages in an HTTP reply body: one JSON value, or SSE `data:` lines.
pub fn messages(body: &str) -> Vec<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(body.trim()) { return match v { Value::Array(a) => a, v => vec![v] } }
    let mut out = vec![]; let mut data = String::new();
    for l in body.lines().chain(std::iter::once("")) { let l = l.trim_end_matches('\r');
        if let Some(d) = l.strip_prefix("data:") { if !data.is_empty() { data.push('\n') } data.push_str(d.trim_start()) }
        else if l.is_empty() && !data.is_empty() { if let Ok(v) = serde_json::from_str::<Value>(&data) { out.push(v) } data.clear() } }
    out
}
/// One POST: (status, the session id it gave, optional WWW-Authenticate header, the messages).
async fn post(s: &Resolved, session: &str, body: &Value) -> Result<(u16, String, Option<String>, Vec<Value>), String> {
    let mut extra = vec![("Content-Type".to_string(), "application/json".to_string()), ("Accept".to_string(), "application/json, text/event-stream".to_string()), ("MCP-Protocol-Version".to_string(), PROTO.to_string())];
    if !session.is_empty() { extra.push(("Mcp-Session-Id".into(), session.into())) }
    let cfg = curl_cfg(s, &extra).map_err(|e| e.to_string())?;
    let o = crate::proc::tokio_cmd(crate::proc::Kind::Net, "curl").args(["-sS", "--max-time", "30", "--proto", "=https,http", "-D", "-", "-X", "POST", "--data-binary", "@-", "-K"]).arg(&cfg.0).arg("--url").arg(&s.url)
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true).spawn().map_err(|e| format!("could not run curl: {e}"))?;
    let mut o = o; if let Some(mut i) = o.stdin.take() { let _ = i.write_all(body.to_string().as_bytes()).await; }
    let out = o.wait_with_output().await.map_err(|e| e.to_string())?;
    if !out.status.success() { return Err(String::from_utf8_lossy(&out.stderr).trim().trim_start_matches("curl: ").to_string()) }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    // the last header block (a 100 Continue or a redirect comes first)
    let mut rest = text.as_str(); let mut head = "";
    while rest.starts_with("HTTP/") { match rest.split_once("\r\n\r\n") { Some((h, r)) => { head = h; rest = r } None => { head = rest; rest = ""; break } } }
    let code = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let sid = head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("mcp-session-id")).map(|(_, v)| v.trim().to_string())).unwrap_or_default();
    let www = head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("www-authenticate")).map(|(_, v)| v.trim().to_string()));
    Ok((code, sid, www, messages(rest)))
}
fn has_auth_header(s: &Resolved) -> bool {
    s.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("authorization") && !v.trim().is_empty())
}
fn probe_http_err(code: u16, has_auth: bool, is_sse: bool) -> String {
    match code {
        401 | 403 if has_auth => format!(
            "HTTP {code}: the hub test was rejected using the headers configured on this card. Check the Authorization header or vault secret; if this server uses OAuth sign-in in Codex or Claude, signed-in chats may still work (verify by calling a tool in chat)."
        ),
        401 | 403 => format!(
            "HTTP {code}: the hub test sent no Authorization header. For header-based auth, add an Authorization header from the vault. If this server uses OAuth sign-in in Codex or Claude, signed-in chats may still work (verify by calling a tool in chat)."
        ),
        404 => "404: no MCP server at that URL".into(),
        405 if is_sse => "405: that URL refused the SSE request".into(),
        405 => "405: that URL does not take MCP POSTs (try SSE)".into(),
        c => format!("it answered HTTP {c}"),
    }
}
fn call_http_err(code: u16) -> String {
    match code {
        401 | 403 => format!("HTTP {code}: unauthorized"),
        404 => "404: no MCP server at that URL".into(),
        405 => "405: that URL does not take MCP POSTs".into(),
        c => format!("it answered HTTP {c}"),
    }
}

async fn http(s: &Resolved) -> Report {
    let mut r = Report::default(); let mut answers = vec![]; let has_auth = has_auth_header(s);
    let mut auth_info: (Option<u16>, Option<String>) = (None, None);
    let go = async {
        let (code, sid, www, m) = post(s, "", &init()).await?;
        if !(200..300).contains(&code) { auth_info = (Some(code), www); return Err(probe_http_err(code, has_auth, false)) }
        answers.extend(m);
        let caps = answers.iter().find(|a| a["id"] == 1).and_then(|a| a.pointer("/result/capabilities")).cloned().unwrap_or(json!({}));
        if answers.iter().any(|a| a["id"] == 1 && a.get("error").is_some()) { return Ok(()) }
        if let Ok((401, _, www, _)) = post(s, &sid, &json!({"jsonrpc":"2.0","method":"notifications/initialized"})).await {
            auth_info = (Some(401), www);
            return Err(probe_http_err(401, has_auth, false))
        }
        for (id, m, need) in [(2, "tools/list", true), (3, "resources/list", caps.get("resources").is_some()), (4, "prompts/list", caps.get("prompts").is_some())] {
            if !need { continue } let (c, _, www2, mm) = post(s, &sid, &req(id, m)).await?; if (200..300).contains(&c) { answers.extend(mm) } else if id == 2 || c == 401 { auth_info = (Some(c), www2); return Err(probe_http_err(c, has_auth, false)) } }
        Ok::<(), String>(())
    };
    match tokio::time::timeout(TIMEOUT, go).await { Ok(Err(e)) => r.error = e, Err(_) => r.error = format!("no answer in {} s", TIMEOUT.as_secs()), Ok(Ok(())) => {} }
    r.http_status = auth_info.0; r.www_authenticate = auth_info.1;
    let e = r.error.clone(); digest(&mut r, &answers); if r.http_status == Some(401) { r.ok = false } if !e.is_empty() && !r.ok { r.error = e } r
}

/// The MCP sessions `call_tool` goes on with: (URL, session id, when it was opened), oldest first. The id is empty for a server that gives
/// none; what is kept is then only that initialize was done. One is kept once a call on it was answered.
struct Sessions(Vec<(String, String, Instant)>);
const SESSION_FOR: Duration = Duration::from_secs(30 * 60);
const SESSION_URLS: usize = 8;
impl Sessions {
    fn get(&mut self, url: &str) -> Option<String> { self.0.retain(|x| x.2.elapsed() < SESSION_FOR); self.0.iter().find(|x| x.0 == url).map(|x| x.1.clone()) }
    /// One already kept stays as old as it is.
    fn keep(&mut self, url: &str, sid: &str) {
        if self.get(url).as_deref() == Some(sid) { return }
        self.0.retain(|x| x.0 != url); self.0.push((url.into(), sid.into(), Instant::now()));
        if self.0.len() > SESSION_URLS { self.0.remove(0); }
    }
    /// This session is not used again; one another call opened meanwhile stays.
    fn forget(&mut self, url: &str, sid: &str) { self.0.retain(|x| x.0 != url || x.1 != sid) }
}
static SESSIONS: std::sync::Mutex<Sessions> = std::sync::Mutex::new(Sessions(Vec::new()));
fn sessions() -> std::sync::MutexGuard<'static, Sessions> { SESSIONS.lock().unwrap_or_else(|e| e.into_inner()) }
/// The server refused the call because it does not know the session: 404, or a 400 that says so.
fn session_unknown(code: u16, m: &[Value]) -> bool {
    code == 404 || (code == 400 && m.iter().filter_map(|a| a["error"]["message"].as_str().or(a["error"].as_str())).any(|t| { let t = t.to_ascii_lowercase(); t.contains("session") || t.contains("not initialized") }))
}
/// initialize and initialized: the session id, "" when the server gives none.
async fn open_session(s: &Resolved) -> Result<String, String> {
    let (code, sid, _, m) = send(s, "", &init()).await?; if code == 429 { return Err(rate_limited(&m)) } if !(200..300).contains(&code) { return Err(call_http_err(code)) }
    if let Some(e) = m.iter().find(|a| a["id"] == 1).and_then(|a| a.get("error")) { return Err(format!("initialize failed: {}", e["message"].as_str().unwrap_or(""))) }
    let _ = send(s, &sid, &json!({"jsonrpc":"2.0","method":"notifications/initialized"})).await;
    Ok(sid)
}

/// How a server took the calls of `call_tool` lately: when it last answered a request at all, how many calls in a row it failed (none of
/// them a rate limit or a tool's own error: those are answers), when the last of these was, and whether it ran out of time (silence, no refusal).
#[derive(Clone, Copy, Default, Debug)]
pub struct Reach { pub heard: Option<Instant>, pub failed: u32, pub failed_at: Option<Instant>, pub timed_out: bool }
/// Whether a call's error is that it ran out of time: curl's own (28, or its words) or `call_tool`'s.
pub fn timed_out(e: &str) -> bool { e.starts_with("(28)") || e.contains("timed out") || e.starts_with("no answer in") }
static REACH: std::sync::Mutex<Vec<(String, Reach)>> = std::sync::Mutex::new(Vec::new());
pub fn reach(url: &str) -> Reach { REACH.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|x| x.0 == url).map(|x| x.1).unwrap_or_default() }
fn note(url: &str, f: impl FnOnce(&mut Reach)) {
    let mut m = REACH.lock().unwrap_or_else(|e| e.into_inner());
    if !m.iter().any(|x| x.0 == url) { m.push((url.into(), Reach::default())); if m.len() > SESSION_URLS { m.remove(0); } }
    if let Some(x) = m.iter_mut().find(|x| x.0 == url) { f(&mut x.1) }
}
/// `post` for `call_tool`: an answer of whatever kind is noted.
async fn send(s: &Resolved, session: &str, body: &Value) -> Result<(u16, String, Option<String>, Vec<Value>), String> {
    let r = post(s, session, body).await; if r.is_ok() { note(&s.url, |r| r.heard = Some(Instant::now())) } r
}

/// One tool call on a streamable-HTTP server, as a client of its own (the hub's parts lookups, kicad/parts.rs): tools/call on the URL's kept
/// session, after initialize and initialized when there is none. A server that no longer knows the kept session is asked once more on a new
/// one; no other failure is sent again. The tool's result: its `structuredContent`, else its first text content parsed as JSON (or as a
/// string). Err on a JSON-RPC error, an `isError` result, or the transport's.
pub async fn call_tool(url: &str, tool: &str, args: &Value) -> Result<Value, String> {
    let s = Resolved { transport: "http".into(), url: url.into(), ..Default::default() };
    let call = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let go = async {
        let kept = sessions().get(url); let reused = kept.is_some();
        let mut sid = match kept { Some(k) => k, None => open_session(&s).await? };
        let mut got = send(&s, &sid, &call).await;
        if reused && matches!(&got, Ok((code, _, _, m)) if session_unknown(*code, m)) {
            sessions().forget(url, &sid);
            sid = open_session(&s).await?;
            got = send(&s, &sid, &call).await;
        }
        let r = match got {
            Err(e) => Err(e),
            Ok((429, _, _, m)) => return Err(rate_limited(&m)), // the session is as good as before
            Ok((code, _, _, _)) if !(200..300).contains(&code) => Err(call_http_err(code)),
            Ok((_, _, _, m)) => match m.into_iter().find(|a| a["id"] == 2) {
                Some(a) if a.get("error").is_none() => { sessions().keep(url, &sid); return Ok(tool_result(&a)) }
                Some(a) => Ok(tool_result(&a)),
                None => Err("no answer to tools/call".into()),
            },
        };
        sessions().forget(url, &sid); // whatever went wrong, the next call starts anew
        r
    };
    // Ok: the tool answered, an error of its own too; Err: the server or the way to it failed the call
    let r = tokio::time::timeout(std::time::Duration::from_secs(45), go).await.unwrap_or_else(|_| Err("no answer in 45 s".into()));
    match &r {
        Ok(_) => note(url, |x| x.failed = 0),
        Err(e) if retry_after(e).is_some() => {}
        Err(e) => note(url, |x| { x.failed += 1; x.failed_at = Some(Instant::now()); x.timed_out = timed_out(e) }),
    }
    r?
}
/// A 429's error: "429 retry_after=<s>", the seconds the server asked for (its body's `retry_after`, any depth; 60 when it gave none).
pub fn rate_limited(m: &[Value]) -> String {
    fn find(v: &Value) -> Option<u64> { match v { Value::Object(o) => o.get("retry_after").or(o.get("retryAfter")).and_then(|x| x.as_u64().or_else(|| x.as_f64().map(|f| f.ceil() as u64)).or_else(|| x.as_str().and_then(|s| s.parse().ok()))).or_else(|| o.values().find_map(find)), Value::Array(a) => a.iter().find_map(find), _ => None } }
    format!("429 retry_after={}", m.iter().find_map(find).unwrap_or(60))
}
/// The seconds a `rate_limited` error asks to wait, None for any other error.
pub fn retry_after(e: &str) -> Option<u64> { e.strip_prefix("429 retry_after=").and_then(|s| s.parse().ok()) }
/// A tools/call answer's value (see `call_tool`).
pub fn tool_result(a: &Value) -> Result<Value, String> {
    if let Some(e) = a.get("error") { return Err(e["message"].as_str().unwrap_or("error").to_string()) }
    let r = &a["result"];
    let text = r["content"].as_array().into_iter().flatten().find(|c| c["type"] == "text").and_then(|c| c["text"].as_str()).unwrap_or("");
    if r["isError"] == true { return Err(if text.is_empty() { "the tool failed".into() } else { crate::settings::mask::mask(text).chars().take(300).collect() }) }
    if r["structuredContent"].is_object() { return Ok(r["structuredContent"].clone()) }
    Ok(serde_json::from_str(text).unwrap_or_else(|_| json!(text)))
}

/// Reads HTTP response header blocks from `curl -D -` up to the final (non-1xx) blank line and returns `(status, www_authenticate)`.
async fn read_http_head<R: tokio::io::AsyncBufRead + Unpin>(lines: &mut tokio::io::Lines<R>) -> (Option<u16>, Option<String>) {
    let mut code = None;
    let mut www = None;
    while let Ok(Some(raw)) = lines.next_line().await {
        let l = raw.trim_end_matches('\r');
        if l.starts_with("HTTP/") {
            code = l.split_whitespace().nth(1).and_then(|c| c.parse::<u16>().ok());
            www = None;
            continue;
        }
        if let Some((k, v)) = l.split_once(':') {
            if k.trim().eq_ignore_ascii_case("www-authenticate") {
                www = Some(v.trim().to_string());
            }
        }
        if l.is_empty() {
            match code {
                Some(c) if (100..200).contains(&c) => { code = None; www = None; continue }
                _ => return (code, www),
            }
        }
    }
    (code, www)
}

/// The older SSE transport: GET the stream, wait for its `endpoint` event, POST there; the answers come on the stream.
async fn sse(s: &Resolved) -> Report {
    let mut r = Report::default(); let mut answers = vec![]; let has_auth = has_auth_header(s);
    let mut auth_info: (Option<u16>, Option<String>) = (None, None);
    let cfg = match curl_cfg(s, &[("Accept".into(), "text/event-stream".into())]) { Ok(c) => c, Err(e) => { r.error = e.to_string(); return r } };
    let mut ch = match crate::proc::tokio_cmd(crate::proc::Kind::Net, "curl").args(["-sSN", "-D", "-", "--max-time", "120", "--proto", "=https,http", "-K"]).arg(&cfg.0).arg("--url").arg(&s.url)
        .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true).spawn() { Ok(c) => c, Err(e) => { r.error = format!("could not run curl: {e}"); return r } };
    let mut lines = BufReader::new(ch.stdout.take().unwrap()).lines();
    let go = async {
        let (code_opt, www_opt) = read_http_head(&mut lines).await;
        if let Some(code) = code_opt {
            if !(200..300).contains(&code) { auth_info = (Some(code), www_opt); return Err(probe_http_err(code, has_auth, true)) }
        }
        let (mut ev, mut data) = (String::new(), String::new());
        let mut endpoint = String::new(); let mut want: Vec<u64> = vec![1]; let mut sent_rest = false;
        while let Ok(Some(l)) = lines.next_line().await {
            let l = l.trim_end_matches('\r').to_string();
            if let Some(e) = l.strip_prefix("event:") { ev = e.trim().into(); continue }
            if let Some(d) = l.strip_prefix("data:") { data.push_str(d.trim_start()); continue }
            if !l.is_empty() { continue }
            let (e, d) = (std::mem::take(&mut ev), std::mem::take(&mut data));
            if e == "endpoint" {
                endpoint = if d.starts_with("http") { d } else { let base: String = s.url.splitn(4, '/').take(3).collect::<Vec<_>>().join("/"); format!("{base}{}", if d.starts_with('/') { d } else { format!("/{d}") }) };
                let s2 = Resolved { url: endpoint.clone(), ..s.clone() };
                let (code, _, www2, _) = post(&s2, "", &init()).await?;
                if !(200..300).contains(&code) { auth_info = (Some(code), www2); return Err(probe_http_err(code, has_auth, true)) }
            } else if let Ok(v) = serde_json::from_str::<Value>(&d) {
                let id = v["id"].as_u64().unwrap_or(0); if !want.contains(&id) { continue } answers.push(v.clone()); want.retain(|x| *x != id);
                if id == 1 && !sent_rest { sent_rest = true; if v.get("error").is_some() { break }
                    let s2 = Resolved { url: endpoint.clone(), ..s.clone() };
                    if let Ok((401, _, www, _)) = post(&s2, "", &json!({"jsonrpc":"2.0","method":"notifications/initialized"})).await {
                        auth_info = (Some(401), www);
                        return Err(probe_http_err(401, has_auth, true))
                    }
                    let caps = v.pointer("/result/capabilities").cloned().unwrap_or(json!({}));
                    for (i, m, need) in [(2, "tools/list", true), (3, "resources/list", caps.get("resources").is_some()), (4, "prompts/list", caps.get("prompts").is_some())] {
                        if !need { continue }
                        let (code, _, www3, _) = post(&s2, "", &req(i, m)).await?;
                        if (200..300).contains(&code) { want.push(i) } else if i == 2 || code == 401 { auth_info = (Some(code), www3); return Err(probe_http_err(code, has_auth, true)) }
                    }
                }
                if want.is_empty() { break }
            }
        }
        if endpoint.is_empty() { return Err("the stream named no endpoint (is it an SSE server?)".to_string()) }
        Ok(())
    };
    match tokio::time::timeout(TIMEOUT, go).await { Ok(Err(e)) => r.error = e, Err(_) => r.error = format!("no answer in {} s", TIMEOUT.as_secs()), Ok(Ok(())) => {} }
    let _ = ch.start_kill();
    r.http_status = auth_info.0; r.www_authenticate = auth_info.1;
    let e = r.error.clone(); digest(&mut r, &answers); if r.http_status == Some(401) { r.ok = false } if !e.is_empty() && !r.ok { r.error = e } r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ready_needs_the_promised_tool_list() {
        let init = json!({"id":1,"result":{"capabilities":{"tools":{}}}});
        for answers in [vec![init.clone()], vec![init.clone(), json!({"id":2,"result":"oops"})]] {
            let mut r = Report::default();
            digest(&mut r, &answers);
            assert!(!r.ok && r.error.contains("tools/list"), "{r:?}");
        }
        for answers in [vec![json!({"id":1,"result":{"capabilities":{}}})], vec![init, json!({"id":2,"result":{"tools":[]}})]] {
            let mut r = Report::default();
            digest(&mut r, &answers);
            assert!(r.ok && r.tools.is_empty(), "{r:?}");
        }
    }

    /// A real stdio server, written here as a shell script: initialize, then tools/list with two tools.
    #[cfg(unix)] #[tokio::test] async fn a_stdio_server_is_started_and_listed() {
        let d = crate::plat::tmp::dir("mcpx-h"); let f = d.join("srv.sh");
        std::fs::write(&f, "#!/bin/sh\necho starting >&2\nwhile read -r l; do case \"$l\" in\n*'\"initialize\"'*) echo '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{\"tools\":{},\"prompts\":{}},\"serverInfo\":{\"name\":\"sh-srv\",\"version\":\"0.1\"}}}';;\n*tools/list*) echo '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{\"name\":\"a\"},{\"name\":\"b\"}]}}';;\n*prompts/list*) echo '{\"jsonrpc\":\"2.0\",\"id\":4,\"result\":{\"prompts\":[{\"name\":\"p\"}]}}';;\nesac; done\n").unwrap();
        let r = check(&Resolved { transport: "stdio".into(), command: "sh".into(), args: vec![f.to_string_lossy().into()], env: vec![("X".into(), "1".into())], ..Default::default() }, 5).await;
        assert!(r.ok, "{r:?}"); assert_eq!((r.server.as_str(), r.tools.len(), r.prompts), ("sh-srv", 2, 1)); assert_eq!(r.stderr, "starting"); assert_eq!(r.at, 5);
        let bad = check(&Resolved { transport: "stdio".into(), command: "sh".into(), args: vec!["-c".into(), "echo boom >&2; exit 3".into()], ..Default::default() }, 0).await;
        assert!(!bad.ok); assert!(bad.error.contains("code 3"), "{}", bad.error); assert_eq!(bad.stderr, "boom");
        let none = check(&Resolved { transport: "stdio".into(), command: "/nonexistent/x".into(), ..Default::default() }, 0).await; assert!(none.error.starts_with("could not start"));
    }
    /// A stand-in MCP server: what it was asked, the sessions it knows, and how it answers a call.
    #[cfg(unix)] #[derive(Default)]
    struct Mock { asked: Vec<(String, String)>, known: std::collections::HashSet<String>, given: usize, no_ids: bool, refuse: u16, call: Option<(u16, Value)>, slow: bool, drop_calls: bool }
    #[cfg(unix)]
    async fn mock(m: std::sync::Arc<std::sync::Mutex<Mock>>) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let url = format!("http://{}/mcp", l.local_addr().unwrap());
        tokio::spawn(async move { while let Ok((c, _)) = l.accept().await { let m = m.clone(); tokio::spawn(async move {
            let mut c = BufReader::new(c); let (mut n, mut sid) = (0, String::new());
            loop { let mut h = String::new(); if c.read_line(&mut h).await.unwrap_or(0) == 0 { return } let h = h.trim_end();
                if h.is_empty() { break }
                if let Some((k, v)) = h.split_once(':') { if k.eq_ignore_ascii_case("content-length") { n = v.trim().parse().unwrap() } if k.eq_ignore_ascii_case("mcp-session-id") { sid = v.trim().into() } } }
            let mut b = vec![0; n]; if c.read_exact(&mut b).await.is_err() { return }
            let q: Value = serde_json::from_slice(&b).unwrap(); let what = q["method"].as_str().unwrap().rsplit('/').next().unwrap().to_string();
            let (code, give, body) = { let mut m = m.lock().unwrap(); m.asked.push((what.clone(), sid.clone()));
                match what.as_str() {
                    "initialize" => { m.given += 1; let id = if m.no_ids { String::new() } else { format!("s{}", m.given) }; m.known.insert(id.clone()); (200, id, json!({"jsonrpc":"2.0","id":1,"result":{}})) }
                    "initialized" => (202, String::new(), Value::Null),
                    _ if m.drop_calls => return,
                    _ if m.refuse != 0 && !m.known.contains(&sid) => (m.refuse, String::new(), json!({"jsonrpc":"2.0","id":null,"error":{"code":-32000,"message":"Bad Request: No valid session ID provided"}})),
                    _ => { let (c, v) = m.call.clone().unwrap_or((200, json!({"result":{"structuredContent":{"on":sid}}}))); let mut v = v; v["jsonrpc"] = json!("2.0"); v["id"] = json!(2); (c, String::new(), v) }
                } };
            if m.lock().unwrap().slow { tokio::time::sleep(Duration::from_millis(150)).await }
            let (give, body) = (if give.is_empty() { give } else { format!("Mcp-Session-Id: {give}\r\n") }, if body.is_null() { String::new() } else { body.to_string() });
            let _ = c.get_mut().write_all(format!("HTTP/1.1 {code} X\r\nContent-Type: application/json\r\n{give}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
        }); } });
        url
    }
    #[cfg(unix)] fn asked(m: &std::sync::Mutex<Mock>) -> Vec<String> { std::mem::take(&mut m.lock().unwrap().asked).into_iter().map(|(w, s)| if s.is_empty() { w } else { format!("{w} {s}") }).collect() }
    #[cfg(unix)] #[tokio::test] async fn a_second_tool_call_is_one_request_on_the_kept_session() {
        let m = std::sync::Arc::new(std::sync::Mutex::new(Mock { refuse: 404, ..Default::default() })); let url = mock(m.clone()).await;
        let go = || async { call_tool(&url, "t", &json!({})).await };
        assert_eq!(go().await.unwrap()["on"], "s1"); assert_eq!(asked(&m), ["initialize", "initialized s1", "call s1"]);
        assert_eq!(go().await.unwrap()["on"], "s1"); assert_eq!(asked(&m), ["call s1"]);
        // the session forgotten (a server restarted, or its own time limit), told as 404 and as 400: a new one, the call once more
        for (code, on) in [(404, "s2"), (400, "s3")] {
            { let mut m = m.lock().unwrap(); m.known.clear(); m.refuse = code; }
            let old = format!("call s{}", on[1..].parse::<usize>().unwrap() - 1);
            assert_eq!(go().await.unwrap()["on"], on); assert_eq!(asked(&m), [old, "initialize".into(), format!("initialized {on}"), format!("call {on}")]);
        }
        // a 429 keeps its seconds and the session; an isError result keeps its words and the session
        m.lock().unwrap().call = Some((429, json!({"error":{"message":"slow down","data":{"retry_after":17}}})));
        assert_eq!(go().await.unwrap_err(), "429 retry_after=17"); assert_eq!(asked(&m), ["call s3"]);
        m.lock().unwrap().call = Some((200, json!({"result":{"isError":true,"content":[{"type":"text","text":"no such part"}]}})));
        assert_eq!(go().await.unwrap_err(), "no such part"); assert_eq!(asked(&m), ["call s3"]);
        // any other refusal is not sent again, and the next call starts anew
        for (code, body, why) in [(500, json!({}), "it answered HTTP 500"), (400, json!({"error":{"message":"bad arguments"}}), "it answered HTTP 400"), (200, json!({"error":{"message":"boom"}}), "boom")] {
            m.lock().unwrap().call = None; go().await.unwrap(); asked(&m);
            m.lock().unwrap().call = Some((code, body)); assert_eq!(go().await.unwrap_err(), why);
            let a = asked(&m); assert_eq!(a.len(), 1, "{a:?}"); assert!(sessions().get(&url).is_none());
        }
        // nor is a call the server took and never answered
        m.lock().unwrap().call = None; go().await.unwrap(); asked(&m);
        m.lock().unwrap().drop_calls = true; assert!(go().await.is_err()); assert_eq!(asked(&m).len(), 1);
        m.lock().unwrap().drop_calls = false; go().await.unwrap(); assert_eq!(asked(&m).len(), 3);
    }
    #[cfg(unix)] #[tokio::test] async fn failed_calls_in_a_row_are_counted_and_an_answer_starts_over() {
        let m = std::sync::Arc::new(std::sync::Mutex::new(Mock::default())); let url = mock(m.clone()).await;
        let go = || async { let _ = call_tool(&url, "t", &json!({})).await; reach(&url) };
        assert!(reach(&url).heard.is_none()); let r = go().await; assert!(r.heard.is_some() && r.failed == 0 && r.failed_at.is_none(), "{r:?}");
        m.lock().unwrap().call = Some((500, json!({}))); go().await; let r = go().await; assert_eq!(r.failed, 2); assert!(r.failed_at.is_some());
        // a rate limit is no failure and no success; a tool's own error is an answer
        m.lock().unwrap().call = Some((429, json!({}))); assert_eq!(go().await.failed, 2);
        m.lock().unwrap().call = Some((200, json!({"error":{"message":"boom"}}))); assert_eq!(go().await.failed, 0);
        // nobody there at all
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let gone = format!("http://{}/mcp", l.local_addr().unwrap()); drop(l);
        for _ in 0..2 { assert!(call_tool(&gone, "t", &json!({})).await.is_err()) } let r = reach(&gone); assert!(r.failed == 2 && r.heard.is_none() && !r.timed_out, "{r:?}");
        for (e, t) in [("(28) Operation timed out after 30001 milliseconds with 0 bytes received", true), ("no answer in 45 s", true), ("(7) Failed to connect", false), ("it answered HTTP 500", false), ("no answer to tools/call", false)] { assert_eq!(timed_out(e), t, "{e}") }
    }
    #[cfg(unix)] #[tokio::test] async fn a_server_without_session_ids_is_initialized_once() {
        let m = std::sync::Arc::new(std::sync::Mutex::new(Mock { no_ids: true, ..Default::default() })); let url = mock(m.clone()).await;
        for _ in 0..3 { assert_eq!(call_tool(&url, "t", &json!({})).await.unwrap()["on"], ""); }
        assert_eq!(asked(&m), ["initialize", "initialized", "call", "call", "call"]);
    }
    #[cfg(unix)] #[tokio::test] async fn calls_at_the_same_moment_do_not_break_each_others_session() {
        let m = std::sync::Arc::new(std::sync::Mutex::new(Mock { refuse: 404, slow: true, ..Default::default() })); let url = mock(m.clone()).await;
        let six = || async { let v: Vec<_> = (0..6).map(|_| { let u = url.clone(); tokio::spawn(async move { call_tool(&u, "t", &json!({})).await }) }).collect(); for h in v { h.await.unwrap().unwrap(); } };
        six().await; asked(&m); // none kept: each opens its own
        six().await; let a = asked(&m); assert_eq!(a.len(), 6, "{a:?}"); // one kept: all on it
        m.lock().unwrap().known.clear(); six().await; let a = asked(&m); // forgotten under all six
        assert!((7..=12).contains(&a.iter().filter(|x| x.starts_with("call")).count()), "each sent once more at most: {a:?}");
        six().await; assert_eq!(asked(&m).len(), 6);
    }
    #[test] fn kept_sessions_are_bounded() {
        let mut k = Sessions(vec![]);
        for i in 0..20 { k.keep(&format!("http://h/{i}"), "x"); assert!(k.0.len() <= SESSION_URLS); }
        k.keep("http://h/19", "y"); k.forget("http://h/19", "x"); assert_eq!(k.get("http://h/19").as_deref(), Some("y"), "another call's newer session stays");
        k.forget("http://h/19", "y"); assert!(k.get("http://h/19").is_none());
        if let Some(old) = Instant::now().checked_sub(SESSION_FOR) { k.0.push(("http://h/old".into(), "x".into(), old)); k.keep("http://h/old", "x"); assert!(k.0.last().unwrap().2 > old); k.0.last_mut().unwrap().2 = old; assert!(k.get("http://h/old").is_none()); }
    }
    /// Drives `curl` against a local TCP mock for HTTP 401, SSE GET 401, SSE POST 401, and `call_tool` 401.
    #[cfg(unix)] #[tokio::test] async fn http_and_sse_401_report_accurate_hub_test_message() {
        async fn read_req_line(s: &mut tokio::net::TcpStream) -> String {
            let mut buf = Vec::new();
            let mut tmp = [0u8; 512];
            let head_end = loop {
                if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break p + 4 }
                match s.read(&mut tmp).await { Ok(0) | Err(_) => return String::new(), Ok(n) => buf.extend_from_slice(&tmp[..n]) }
            };
            let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
            let clen = head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.trim().parse::<usize>().ok())).unwrap_or(0);
            while buf.len() < head_end + clen {
                match s.read(&mut tmp).await { Ok(0) | Err(_) => break, Ok(n) => buf.extend_from_slice(&tmp[..n]) }
            }
            head.lines().next().unwrap_or("").to_string()
        }
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else { break };
                tokio::spawn(async move {
                    let req_line = read_req_line(&mut s).await;
                    if req_line.starts_with("GET /sse-post-401 ") {
                        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\nevent: endpoint\ndata: /messages\n\n").await;
                        // keep stream open briefly until the client closes after the POST 401
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    } else {
                        let _ = s.write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                    }
                });
            }
        });
        let run = tokio::time::timeout(Duration::from_secs(15), async {
            let url = format!("{base}/mcp");
            let r_no_auth = check(&Resolved { transport: "http".into(), url: url.clone(), ..Default::default() }, 1).await;
            assert!(!r_no_auth.ok);
            assert!(r_no_auth.error.contains("HTTP 401") && r_no_auth.error.contains("sent no Authorization header") && r_no_auth.error.contains("OAuth sign-in"), "{}", r_no_auth.error);

            let r_with_auth = check(&Resolved { transport: "http".into(), url: url.clone(), headers: vec![("Authorization".into(), "Bearer bad".into())], ..Default::default() }, 2).await;
            assert!(!r_with_auth.ok);
            assert!(r_with_auth.error.contains("HTTP 401") && r_with_auth.error.contains("configured on this card") && r_with_auth.error.contains("OAuth sign-in"), "{}", r_with_auth.error);

            let r_sse_get = check(&Resolved { transport: "sse".into(), url: url.clone(), ..Default::default() }, 3).await;
            assert!(!r_sse_get.ok);
            assert!(r_sse_get.error.contains("HTTP 401") && r_sse_get.error.contains("sent no Authorization header") && r_sse_get.error.contains("OAuth sign-in"), "{}", r_sse_get.error);

            let r_sse_post = check(&Resolved { transport: "sse".into(), url: format!("{base}/sse-post-401"), ..Default::default() }, 4).await;
            assert!(!r_sse_post.ok);
            assert!(r_sse_post.error.contains("HTTP 401") && r_sse_post.error.contains("sent no Authorization header") && r_sse_post.error.contains("OAuth sign-in"), "{}", r_sse_post.error);

            let r_call = call_tool(&url, "ping", &json!({})).await.unwrap_err();
            assert_eq!(r_call, "HTTP 401: unauthorized");
        }).await;
        srv.abort();
        run.expect("401 probe test timed out");
    }

    #[test] fn curl_cfg_tmp_uses_plat_tmp_mode_0600_and_sweeps_dead_pids() {
        let tmp = CurlCfgTmp::new("bp-mcpcheck", "header = \"Authorization: Bearer secret\"\n").unwrap();
        assert!(tmp.0.starts_with(crate::plat::tmp::base()), "must live under plat::tmp::base(): {}", tmp.0.display());
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;
            let fmode = std::fs::metadata(&tmp.0).unwrap().permissions().mode() & 0o777;
            let dmode = std::fs::metadata(tmp.0.parent().unwrap()).unwrap().permissions().mode() & 0o777;
            assert_eq!(dmode, 0o700, "dir must be 0700");
            assert_eq!(fmode, 0o600, "file must be 0600");
        }
        let path = tmp.0.clone();
        drop(tmp);
        assert!(!path.exists() && !path.parent().unwrap().exists(), "Drop must remove file and dir");

        let box_dir = crate::plat::tmp::dir("mcp-sweep-test");
        let dead1 = box_dir.join("bp-mcpcheck-99999999-deadbeef");
        let dead2 = box_dir.join("bp-mcprun-99999999-deadbeef");
        let alive = box_dir.join(format!("bp-mcpcheck-{}-livecafe", std::process::id()));
        let legacy = box_dir.join("bp-mcpcheck-abcdef1234567890");
        for d in [&dead1, &dead2, &alive, &legacy] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("h"), "secret").unwrap();
        }
        sweep_curl_cfg_tmp_in(&box_dir);
        assert!(!dead1.exists(), "dead bp-mcpcheck leftover must be swept");
        assert!(!dead2.exists(), "dead bp-mcprun leftover must be swept");
        assert!(alive.exists(), "live process temp dir must not be swept");
        assert!(legacy.exists(), "legacy dir without pid (uncertain owner) must not be swept");
    }
}
