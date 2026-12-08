//! First-party external orchestrator bridge (#2105):
//!
//! 1. Hub-side instant query RPCs (`bridge.state`, `bridge.thread`) + loopback-only authenticated HTTP RPC
//!    endpoint (`POST /bridge/rpc`) so external orchestrators inspect projects, threads, messages, activities,
//!    and open approvals in milliseconds from the in-memory `Model` (zero full event-log replay, zero copied
//!    wire tables).
//! 2. First-party CLI (`backplane-hub ctl <subcommand>`) with cross-platform hub discovery (`hub.lock` + `token`),
//!    project lookup/registration by folder path, and structured exit codes (`0` done, `2` failed/interrupted,
//!    `3` still running / approval waiting, `1` error).
//! 3. Stdio MCP bridge (`backplane-hub --mcp-bridge`) exposing the same thread-delegation workflow to any
//!    external MCP client (T3 Code, Claude Code, Codex, Cursor, Gemini CLI, etc.).
use crate::{
    agents::Agents,
    api::{Body, Caller, Fut, HttpHandler, HttpReply, RpcHandler},
    auth::Req,
    hub::Hub,
    model,
};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const BRIDGE_BODY_MAX: usize = 512 << 10;
const ALLOWED_METHODS: &[&str] = &[
    "bridge.state",
    "bridge.thread",
    "project.add",
    "thread.create",
    "thread.modes",
    "thread.provider",
    "turn.start",
    "turn.interrupt",
    "ask.answer",
];

pub const CTL_USAGE: &str = "usage: backplane-hub ctl [--home DIR] [--port N] [--json] <command> ...\n\n\
  threads                                         list projects, threads, worktrees, turn states, open approvals\n\
  project-add <path> [--title T]                  register a local folder as a Backplane project\n\
  new <project-id-or-path> <title> [--local] [--model ID] [--provider P] [--register]\n\
                                                  create a thread (git worktree by default; --local uses project dir)\n\
  send <thread> <text...>                         queue a message and return immediately\n\
  wait <thread> [seconds]                         wait for the turn to settle (default 540s), then print reply/asks\n\
  ask <thread> <text...> [--wait S]               send, then wait (default 540s)\n\
  read <thread> [n]                               last n messages (default 6)\n\
  log <thread> [n]                                last n activity lines (default 20)\n\
  model <thread> <model-id>                       set model for the thread's next turn\n\
  stop <thread>                                   interrupt the running turn\n\
  answer <ask-id> accept|session|decline|<text>   answer an open approval or question\n\n\
exit codes: 0 completed/ok, 2 failed/interrupted, 3 still running or waiting on approval, 1 error\n";

pub const MCP_BRIDGE_USAGE: &str = "usage: backplane-hub --mcp-bridge [--home DIR] [--port N]\n\n\
  Runs a stdio MCP server bridged to the local Backplane hub (127.0.0.1) so external orchestrators\n\
  can create, drive, monitor, and answer Backplane threads without replaying the event log.\n";

// ---- hub-side instant RPCs & loopback HTTP bridge ----

struct BridgeRpc {
    ag: Option<Arc<Agents>>,
}

impl RpcHandler for BridgeRpc {
    fn methods(&self) -> &'static [&'static str] { &["bridge.state", "bridge.thread"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        let ag = self.ag.clone();
        Box::pin(async move {
            match method {
                "bridge.state" => {
                    let result = build_state(hub, ag.as_ref()).await;
                    vec![json!({"t": "reply", "id": id, "ok": true, "result": result})]
                }
                "bridge.thread" => {
                    let th = p.get("thread").and_then(Value::as_str).unwrap_or("");
                    let max_msgs = p.get("messages").and_then(Value::as_u64).unwrap_or(6).min(100) as usize;
                    let max_acts = p.get("activities").and_then(Value::as_u64).unwrap_or(20).min(200) as usize;
                    match build_thread(hub, ag.as_ref(), th, max_msgs, max_acts).await {
                        Ok(result) => vec![json!({"t": "reply", "id": id, "ok": true, "result": result})],
                        Err(e) => vec![json!({"t": "reply", "id": id, "ok": false, "error": e})],
                    }
                }
                _ => vec![json!({"t": "reply", "id": id, "ok": false, "error": "unknown method"})],
            }
        })
    }
}

async fn open_asks_for(ag: Option<&Arc<Agents>>, thread_filter: Option<&str>) -> Vec<Value> {
    let Some(ag) = ag else { return Vec::new() };
    let w = ag.world().await;
    let mut out: Vec<(String, Value)> = w.asks.iter()
        .filter(|(_, a)| thread_filter.map_or(true, |th| a.thread == th))
        .map(|(id, a)| (id.clone(), json!({
            "id": id, "thread": a.thread, "kind": a.kind, "tool": a.tool, "detail": a.detail, "options": a.options
        })))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.into_iter().map(|(_, v)| v).collect()
}

async fn build_state(hub: &Arc<Hub>, ag: Option<&Arc<Agents>>) -> Value {
    let (projects, threads) = {
        let m = hub.model().await;
        let mut ps: Vec<(String, Value)> = m.projects.iter()
            .filter(|(_, p)| !p.removed)
            .map(|(id, p)| (id.clone(), json!({"id": id, "title": p.title, "root": p.root})))
            .collect();
        ps.sort_by(|a, b| a.0.cmp(&b.0));
        let mut ts: Vec<(u64, String, Value)> = m.threads.iter()
            .filter(|(_, t)| !t.deleted)
            .map(|(id, t)| (t.activity, id.clone(), json!({
                "id": id,
                "project": t.project,
                "title": t.title,
                "env": t.env,
                "branch": t.branch,
                "worktree": t.worktree,
                "provider": t.provider,
                "model": t.model,
                "turn": t.turn,
                "pending": t.pending,
                "archived": t.archived,
                "activity": t.activity,
            })))
            .collect();
        ts.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        (
            ps.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
            ts.into_iter().map(|(_, _, v)| v).collect::<Vec<_>>(),
        )
    };
    let asks = open_asks_for(ag, None).await;
    json!({"projects": projects, "threads": threads, "asks": asks})
}

async fn build_thread(hub: &Arc<Hub>, ag: Option<&Arc<Agents>>, th: &str, max_msgs: usize, max_acts: usize) -> Result<Value, String> {
    if th.trim().is_empty() {
        return Err("thread is required".into());
    }
    let (meta, picks) = {
        let m = hub.model().await;
        let Some(t) = m.threads.get(th).filter(|t| !t.deleted).cloned() else {
            return Err(format!("unknown thread: {th}"));
        };
        let mut ents = Vec::new();
        let mut before = 0u64;
        let want = (max_msgs + max_acts).clamp(32, 256);
        // Walk recent pages in O(log N) until we have enough entries or reach the start.
        for _ in 0..8 {
            let p = m.page_picks(th, before, 32);
            if p.picks.is_empty() { break; }
            let oldest_ord = p.picks.iter().map(|e| e.ord as u64).min().unwrap_or(0);
            ents.extend(p.picks);
            if ents.len() >= want || p.below == 0 || oldest_ord <= 1 { break; }
            before = oldest_ord;
        }
        ents.sort_by_key(|e| (e.seq, e.ord));
        ents.dedup_by_key(|e| e.seq);
        (t, ents)
    };
    let rows = model::hydrate_rows(&hub.store, &picks, false).map_err(|e| e.to_string())?;
    let mut messages: Vec<Value> = rows.iter()
        .filter(|r| r.kind == "msg")
        .map(|r| json!({"msg": r.id, "role": r.role, "text": r.text, "at": r.at}))
        .collect();
    if messages.len() > max_msgs {
        messages = messages.split_off(messages.len() - max_msgs);
    }
    let mut activities: Vec<Value> = rows.iter()
        .filter(|r| r.kind != "msg")
        .map(|r| json!({"act": r.id, "tone": r.role, "kind": r.akind, "summary": r.text, "at": r.at}))
        .collect();
    if activities.len() > max_acts {
        activities = activities.split_off(activities.len() - max_acts);
    }
    let asks = open_asks_for(ag, Some(th)).await;
    Ok(json!({
        "thread": {
            "id": th,
            "project": meta.project,
            "title": meta.title,
            "env": meta.env,
            "branch": meta.branch,
            "worktree": meta.worktree,
            "provider": meta.provider,
            "model": meta.model,
            "turn": meta.turn,
            "pending": meta.pending,
            "archived": meta.archived,
            "activity": meta.activity,
        },
        "messages": messages,
        "activities": activities,
        "asks": asks,
    }))
}

struct BridgeHttp;

impl HttpHandler for BridgeHttp {
    fn routes(&self) -> &'static [&'static str] { &["/bridge/rpc"] }
    fn takes_body(&self) -> bool { true }
    fn call<'a>(&'a self, _hub: &'a Arc<Hub>, _req: &'a Req) -> Fut<'a, HttpReply> {
        Box::pin(async { HttpReply::text("405 Method Not Allowed", "use POST /bridge/rpc") })
    }
    fn call_body<'a>(&'a self, hub: &'a Arc<Hub>, req: &'a Req, mut body: Body<'a>) -> Fut<'a, HttpReply> {
        Box::pin(async move {
            if !req.peer.is_some_and(|p| p.ip().is_loopback()) {
                return HttpReply::text("403 Forbidden", "bridge RPC is loopback-only");
            }
            if body.len as usize > BRIDGE_BODY_MAX {
                return HttpReply::text("413 Payload Too Large", "bridge request body too large");
            }
            if body.proceed().await.is_err() {
                return HttpReply::text("400 Bad Request", "failed to accept body");
            }
            let mut raw = Vec::with_capacity(body.len as usize);
            if body.read_to_end(&mut raw).await.is_err() {
                return HttpReply::text("400 Bad Request", "failed to read body");
            }
            let Ok(v) = serde_json::from_slice::<Value>(&raw) else {
                return HttpReply::text("400 Bad Request", "invalid JSON");
            };
            let method = v.get("method").and_then(Value::as_str).unwrap_or("");
            if !ALLOWED_METHODS.contains(&method) {
                let err = json!({"ok": false, "error": format!("method not allowed on /bridge/rpc: {method}")}).to_string();
                return HttpReply { status: "403 Forbidden", ctype: "application/json".into(), extra: String::new(), body: err.into_bytes() };
            }
            let params = v.get("params").cloned().unwrap_or_else(|| json!({}));
            let Some(handler) = hub.rpc_for(method) else {
                let err = json!({"ok": false, "error": format!("method unavailable: {method}")}).to_string();
                return HttpReply { status: "503 Service Unavailable", ctype: "application/json".into(), extra: String::new(), body: err.into_bytes() };
            };
            let who = Caller { gen: "bridge".into(), client: 1 };
            let frames = handler.call(hub, &who, &json!(1), method, &params).await;
            let reply = frames.into_iter().find(|f| f["t"] == "reply").unwrap_or_else(|| json!({"ok": false, "error": "no reply"}));
            HttpReply::ok("application/json", reply.to_string().into_bytes())
        })
    }
}

/// Register the hub's instant orchestrator query RPCs and loopback HTTP bridge.
pub fn start(hub: &Arc<Hub>, ag: Option<&Arc<Agents>>) {
    hub.register_rpc(Arc::new(BridgeRpc { ag: ag.cloned() }));
    hub.register_http(Arc::new(BridgeHttp));
}

// ---- cross-platform hub discovery & loopback HTTP client ----

#[derive(Clone, Debug)]
pub struct HubTarget {
    pub home: PathBuf,
    pub port: u16,
    token: String,
}

/// Cross-platform candidate directories for Backplane's default hub home.
pub fn default_home_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(env_home) = std::env::var("BACKPLANE_HOME") {
        if !env_home.trim().is_empty() {
            out.push(PathBuf::from(env_home));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(h) = std::env::var_os("HOME").map(PathBuf::from) {
            out.push(h.join("Library").join("Application Support").join("Backplane").join("hub"));
            out.push(h.join(".backplane").join("hub"));
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(d) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            out.push(d.join("Backplane").join("hub"));
        }
        if let Some(d) = std::env::var_os("APPDATA").map(PathBuf::from) {
            out.push(d.join("Backplane").join("hub"));
        }
        if let Some(h) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            out.push(h.join(".backplane").join("hub"));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|s| !s.is_empty()).map(PathBuf::from) {
            out.push(xdg.join("Backplane").join("hub"));
        }
        if let Some(h) = std::env::var_os("HOME").map(PathBuf::from) {
            out.push(h.join(".local").join("share").join("Backplane").join("hub"));
            out.push(h.join(".backplane").join("hub"));
        }
    }
    out
}

/// Parse `<pid> <port> [flock]` from `hub.lock`.
pub fn parse_lock_port(contents: &str) -> Option<u16> {
    contents.split_whitespace().nth(1)?.parse::<u16>().ok().filter(|p| *p > 0)
}

pub fn discover_hub(home_override: Option<&Path>, port_override: Option<u16>) -> Result<HubTarget, String> {
    let home = match home_override {
        Some(h) => h.to_path_buf(),
        None => {
            let cands = default_home_candidates();
            cands.iter().find(|d| d.join("hub.lock").is_file() && d.join("token").is_file())
                .or_else(|| cands.iter().find(|d| d.join("token").is_file()))
                .cloned()
                .ok_or_else(|| "could not locate Backplane hub home (pass --home DIR or set BACKPLANE_HOME)".to_string())?
        }
    };
    let token = std::fs::read_to_string(home.join("token"))
        .map(|s| s.trim().to_string())
        .map_err(|_| format!("could not read hub token under {}; is Backplane running?", home.display()))?;
    if token.is_empty() {
        return Err(format!("hub token under {} is empty", home.display()));
    }
    let port = match port_override.or_else(|| std::env::var("BACKPLANE_PORT").ok().and_then(|s| s.parse().ok())) {
        Some(p) => p,
        None => {
            let lock = std::fs::read_to_string(home.join("hub.lock"))
                .map_err(|_| format!("could not read {}/hub.lock (pass --port N or start Backplane)", home.display()))?;
            parse_lock_port(&lock).ok_or_else(|| format!("invalid port in {}/hub.lock", home.display()))?
        }
    };
    Ok(HubTarget { home, port, token })
}

impl HubTarget {
    /// Call one allow-listed RPC on `http://127.0.0.1:<port>/bridge/rpc` with the hub Bearer token.
    pub async fn rpc(&self, method: &str, params: Value) -> Result<Value, String> {
        let payload = json!({"method": method, "params": params}).to_string();
        let req = format!(
            "POST /bridge/rpc HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            self.port, self.token, payload.len(), payload
        );
        let mut s = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(("127.0.0.1", self.port)))
            .await
            .map_err(|_| format!("timed out connecting to Backplane hub on 127.0.0.1:{}", self.port))?
            .map_err(|e| format!("cannot reach Backplane hub on 127.0.0.1:{}: {e}", self.port))?;
        let _ = s.set_nodelay(true);
        s.write_all(req.as_bytes()).await.map_err(|e| format!("bridge write failed: {e}"))?;
        let _ = s.shutdown().await;
        let mut raw = Vec::new();
        let read_res = tokio::time::timeout(Duration::from_secs(30), s.read_to_end(&mut raw))
            .await
            .map_err(|_| format!("{method}: timed out waiting for hub reply"))?;
        if let Err(e) = read_res {
            // `wire::serve` closes 401/411 refusals via `refused_close` without reading the POST body, which can
            // trigger a trailing TCP RST after the full HTTP refusal response has already arrived in `raw`.
            if !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                return Err(format!("{method}: failed reading hub reply: {e}"));
            }
        }
        let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
            return Err(format!("{method}: malformed HTTP reply from hub"));
        };
        let head = String::from_utf8_lossy(&raw[..pos]);
        let status = head.split_whitespace().nth(1).and_then(|c| c.parse::<u16>().ok()).unwrap_or(0);
        let body = String::from_utf8_lossy(&raw[pos + 4..]);
        if status == 401 {
            return Err("unauthorized: hub rejected token".into());
        }
        if status == 404 {
            return Err("this Backplane hub does not expose /bridge/rpc yet; update backplane-hub".into());
        }
        let v: Value = serde_json::from_str(&body)
            .map_err(|_| format!("{method}: HTTP {status}: {}", body.trim()))?;
        if status >= 400 || v["ok"] == false {
            let msg = v.get("error").map(|e| e.as_str().map(str::to_string).unwrap_or_else(|| e.to_string())).unwrap_or_else(|| format!("HTTP {status}"));
            return Err(format!("{method}: {msg}"));
        }
        Ok(v)
    }

    pub async fn resolve_project(&self, id_or_path: &str, register: bool) -> Result<String, String> {
        let state = self.rpc("bridge.state", json!({})).await?;
        let projects = state["result"]["projects"].as_array().cloned().unwrap_or_default();
        if let Some(found) = projects.iter().find(|p| p["id"].as_str() == Some(id_or_path)) {
            return Ok(found["id"].as_str().unwrap_or(id_or_path).to_string());
        }
        let target_norm = norm_path_str(id_or_path);
        if let Some(found) = projects.iter().find(|p| norm_path_str(p["root"].as_str().unwrap_or("")) == target_norm) {
            return Ok(found["id"].as_str().unwrap_or("").to_string());
        }
        if register && Path::new(id_or_path).is_dir() {
            let abs = norm_path_str(id_or_path);
            let added = self.rpc("project.add", json!({"path": abs})).await?;
            if let Some(pid) = added.get("id").or_else(|| added.pointer("/result/id")).and_then(Value::as_str) {
                return Ok(pid.to_string());
            }
            // Re-read state if project.add did not echo id directly
            let st2 = self.rpc("bridge.state", json!({})).await?;
            if let Some(found) = st2["result"]["projects"].as_array().into_iter().flatten().find(|p| norm_path_str(p["root"].as_str().unwrap_or("")) == abs) {
                if let Some(pid) = found["id"].as_str() {
                    return Ok(pid.to_string());
                }
            }
        }
        Err(format!("no project matching '{id_or_path}'. Run `backplane-hub ctl threads` or pass --register with a directory path."))
    }

    pub async fn wait_thread(&self, th: &str, seconds: u64, sent: bool) -> Result<(i32, Value), String> {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        let initial = self.rpc("bridge.thread", json!({"thread": th, "messages": 6, "activities": 5})).await?;
        let mut last = initial["result"].clone();
        let mut state = last["thread"]["turn"].as_str().unwrap_or("").to_string();
        let mut started = !sent && state == "running";
        let is_done = |s: &str| matches!(s, "completed" | "idle" | "");
        let is_bad = |s: &str| matches!(s, "failed" | "interrupted");

        if !sent && !started {
            let has_asks = !last["asks"].as_array().map_or(true, Vec::is_empty);
            let code = if has_asks { 3 } else if is_bad(&state) { 2 } else { 0 };
            return Ok((code, last));
        }

        while Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let cur = self.rpc("bridge.thread", json!({"thread": th, "messages": 6, "activities": 5})).await?;
            last = cur["result"].clone();
            state = last["thread"]["turn"].as_str().unwrap_or("").to_string();
            if state == "running" { started = true; }
            if !last["asks"].as_array().map_or(true, Vec::is_empty) {
                return Ok((3, last));
            }
            if started && (is_done(&state) || is_bad(&state)) {
                let code = if is_bad(&state) { 2 } else { 0 };
                return Ok((code, last));
            }
        }
        Ok((3, last))
    }
}

fn norm_path_str(p: &str) -> String {
    let pb = Path::new(p);
    let c = std::fs::canonicalize(pb).unwrap_or_else(|_| pb.to_path_buf());
    let s = c.to_string_lossy().into_owned();
    #[cfg(windows)]
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s).to_string();
    s.trim_end_matches(['/', '\\']).to_string()
}

// ---- first-party CLI (`backplane-hub ctl ...`) ----

fn format_wait_report(res: &Value) -> String {
    let mut out = String::new();
    let state = res["thread"]["turn"].as_str().unwrap_or("idle");
    out.push_str(&format!("turn: {}\n", if state.is_empty() { "idle" } else { state }));
    if let Some(msgs) = res["messages"].as_array() {
        if let Some(last_reply) = msgs.iter().rev().find(|m| m["role"].as_str() != Some("user")) {
            out.push_str(&format!("{}: {}\n", last_reply["role"].as_str().unwrap_or("assistant"), last_reply["text"].as_str().unwrap_or("")));
        }
    }
    if let Some(asks) = res["asks"].as_array() {
        for q in asks {
            out.push_str(&format!(
                "approval wanted, answer with: backplane-hub ctl answer {} accept|decline\n{}\n",
                q["id"].as_str().unwrap_or(""),
                q
            ));
        }
    }
    out
}

pub async fn ctl_cli(args: &[String]) -> i32 {
    let mut home: Option<PathBuf> = None;
    let mut port: Option<u16> = None;
    let mut as_json = false;
    let mut rest: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" if rest.is_empty() => { print!("{CTL_USAGE}"); return 0; }
            "--home" => {
                let Some(v) = args.get(i + 1) else { eprint!("--home requires a directory\n{CTL_USAGE}"); return 1; };
                home = Some(PathBuf::from(v)); i += 2;
            }
            "--port" => {
                let Some(v) = args.get(i + 1).and_then(|s| s.parse::<u16>().ok()) else { eprint!("--port requires a number\n{CTL_USAGE}"); return 1; };
                port = Some(v); i += 2;
            }
            "--json" => { as_json = true; i += 1; }
            other => { rest.push(other.to_string()); i += 1; }
        }
    }
    let Some(cmd) = rest.first().map(String::as_str) else {
        eprint!("{CTL_USAGE}");
        return 1;
    };
    let sub = &rest[1..];
    let target = match discover_hub(home.as_deref(), port) {
        Ok(t) => t,
        Err(e) => { eprintln!("backplane-hub ctl: {e}"); return 1; }
    };

    match cmd {
        "threads" => match target.rpc("bridge.state", json!({})).await {
            Ok(v) => {
                let r = &v["result"];
                if as_json {
                    println!("{}", serde_json::to_string_pretty(r).unwrap_or_else(|_| r.to_string()));
                } else {
                    println!("Projects:");
                    for p in r["projects"].as_array().into_iter().flatten() {
                        println!("  {}  {}  ({})", p["id"].as_str().unwrap_or(""), p["title"].as_str().unwrap_or(""), p["root"].as_str().unwrap_or(""));
                    }
                    println!("Threads:");
                    for t in r["threads"].as_array().into_iter().flatten() {
                        let turn = t["turn"].as_str().filter(|s| !s.is_empty()).unwrap_or("idle");
                        println!("  {}  [{}]  {}  ({} / {})", t["id"].as_str().unwrap_or(""), turn, t["title"].as_str().unwrap_or(""), t["project"].as_str().unwrap_or(""), t["model"].as_str().unwrap_or("default"));
                    }
                    if let Some(asks) = r["asks"].as_array().filter(|a| !a.is_empty()) {
                        println!("Open approvals:");
                        for q in asks {
                            println!("  {}  thread={}  tool={}  {}", q["id"].as_str().unwrap_or(""), q["thread"].as_str().unwrap_or(""), q["tool"].as_str().unwrap_or(""), q["detail"].as_str().unwrap_or(""));
                        }
                    }
                }
                0
            }
            Err(e) => { eprintln!("backplane-hub ctl: {e}"); 1 }
        },
        "project-add" => {
            let mut path = None;
            let mut title = String::new();
            let mut j = 0;
            while j < sub.len() {
                if sub[j] == "--title" {
                    if let Some(v) = sub.get(j + 1) { title = v.clone(); j += 2; continue; }
                } else if path.is_none() {
                    path = Some(sub[j].clone()); j += 1; continue;
                }
                j += 1;
            }
            let Some(p) = path else { eprintln!("usage: backplane-hub ctl project-add <path> [--title T]"); return 1; };
            let abs = norm_path_str(&p);
            let mut params = json!({"path": abs});
            if !title.is_empty() { params["title"] = json!(title); }
            match target.rpc("project.add", params).await {
                Ok(v) => {
                    if as_json { println!("{}", serde_json::to_string_pretty(&v).unwrap_or_else(|_| v.to_string())); }
                    else { println!("{}", v.get("id").or_else(|| v.pointer("/result/id")).and_then(Value::as_str).unwrap_or("ok")); }
                    0
                }
                Err(e) => { eprintln!("backplane-hub ctl: {e}"); 1 }
            }
        }
        "new" => {
            let mut local = false;
            let mut register = false;
            let mut model = String::new();
            let mut provider = String::new();
            let mut pos = Vec::new();
            let mut j = 0;
            while j < sub.len() {
                match sub[j].as_str() {
                    "--local" => { local = true; j += 1; }
                    "--register" => { register = true; j += 1; }
                    "--model" => { if let Some(v) = sub.get(j + 1) { model = v.clone(); j += 2; } else { eprintln!("--model requires a value"); return 1; } }
                    "--provider" => { if let Some(v) = sub.get(j + 1) { provider = v.clone(); j += 2; } else { eprintln!("--provider requires a value"); return 1; } }
                    s => { pos.push(s.to_string()); j += 1; }
                }
            }
            if pos.len() < 2 { eprintln!("usage: backplane-hub ctl new <project-id-or-path> <title> [--local] [--model ID] [--provider P] [--register]"); return 1; }
            let project_id = match target.resolve_project(&pos[0], register).await {
                Ok(id) => id,
                Err(e) => { eprintln!("backplane-hub ctl: {e}"); return 1; }
            };
            let title = pos[1..].join(" ");
            let mut params = json!({
                "project": project_id,
                "title": title,
                "env": if local { "local" } else { "worktree" }
            });
            if !provider.is_empty() { params["provider"] = json!(provider); }
            if !model.is_empty() { params["model"] = json!(model); }
            match target.rpc("thread.create", params).await {
                Ok(v) => {
                    let th = v.get("thread").or_else(|| v.get("id")).or_else(|| v.pointer("/result/thread")).and_then(Value::as_str).unwrap_or("").to_string();
                    if !th.is_empty() && !model.is_empty() {
                        let _ = target.rpc("thread.modes", json!({"thread": th, "model": model})).await;
                    }
                    if as_json { println!("{}", serde_json::to_string_pretty(&json!({"thread": th, "project": project_id})).unwrap()); }
                    else { println!("{th}"); }
                    0
                }
                Err(e) => { eprintln!("backplane-hub ctl: {e}"); 1 }
            }
        }
        "send" => {
            if sub.len() < 2 { eprintln!("usage: backplane-hub ctl send <thread> <text...>"); return 1; }
            let text = sub[1..].join(" ");
            match target.rpc("turn.start", json!({"thread": sub[0], "text": text})).await {
                Ok(v) => { if as_json { println!("{}", v); } else { println!("sent {}", sub[0]); } 0 }
                Err(e) => { eprintln!("backplane-hub ctl: {e}"); 1 }
            }
        }
        "wait" => {
            let Some(th) = sub.first() else { eprintln!("usage: backplane-hub ctl wait <thread> [seconds]"); return 1; };
            let secs = sub.get(1).and_then(|s| s.parse::<u64>().ok()).unwrap_or(540);
            match target.wait_thread(th, secs, false).await {
                Ok((code, res)) => {
                    if as_json { println!("{}", serde_json::to_string_pretty(&res).unwrap_or_else(|_| res.to_string())); }
                    else { print!("{}", format_wait_report(&res)); }
                    code
                }
                Err(e) => { eprintln!("backplane-hub ctl: {e}"); 1 }
            }
        }
        "ask" => {
            let mut wait_s = std::env::var("BP_WAIT_S").ok().and_then(|s| s.parse::<u64>().ok()).unwrap_or(540);
            let mut pos = Vec::new();
            let mut j = 0;
            while j < sub.len() {
                if sub[j] == "--wait" {
                    if let Some(v) = sub.get(j + 1).and_then(|s| s.parse::<u64>().ok()) { wait_s = v; j += 2; continue; }
                }
                pos.push(sub[j].clone()); j += 1;
            }
            if pos.len() < 2 { eprintln!("usage: backplane-hub ctl ask <thread> <text...> [--wait S]"); return 1; }
            let th = &pos[0];
            let text = pos[1..].join(" ");
            if let Err(e) = target.rpc("turn.start", json!({"thread": th, "text": text})).await {
                eprintln!("backplane-hub ctl: {e}");
                return 1;
            }
            match target.wait_thread(th, wait_s, true).await {
                Ok((code, res)) => {
                    if as_json { println!("{}", serde_json::to_string_pretty(&res).unwrap_or_else(|_| res.to_string())); }
                    else { print!("{}", format_wait_report(&res)); }
                    code
                }
                Err(e) => { eprintln!("backplane-hub ctl: {e}"); 1 }
            }
        }
        "read" => {
            let Some(th) = sub.first() else { eprintln!("usage: backplane-hub ctl read <thread> [n]"); return 1; };
            let n = sub.get(1).and_then(|s| s.parse::<u64>().ok()).unwrap_or(6);
            match target.rpc("bridge.thread", json!({"thread": th, "messages": n, "activities": 0})).await {
                Ok(v) => {
                    let msgs = &v["result"]["messages"];
                    if as_json { println!("{}", serde_json::to_string_pretty(msgs).unwrap_or_else(|_| msgs.to_string())); }
                    else {
                        for m in msgs.as_array().into_iter().flatten() {
                            println!("{}: {}", m["role"].as_str().unwrap_or(""), m["text"].as_str().unwrap_or(""));
                        }
                    }
                    0
                }
                Err(e) => { eprintln!("backplane-hub ctl: {e}"); 1 }
            }
        }
        "log" => {
            let Some(th) = sub.first() else { eprintln!("usage: backplane-hub ctl log <thread> [n]"); return 1; };
            let n = sub.get(1).and_then(|s| s.parse::<u64>().ok()).unwrap_or(20);
            match target.rpc("bridge.thread", json!({"thread": th, "messages": 0, "activities": n})).await {
                Ok(v) => {
                    let acts = &v["result"]["activities"];
                    if as_json { println!("{}", serde_json::to_string_pretty(acts).unwrap_or_else(|_| acts.to_string())); }
                    else {
                        for a in acts.as_array().into_iter().flatten() {
                            println!("[{}/{}] {}", a["tone"].as_str().unwrap_or(""), a["kind"].as_str().unwrap_or(""), a["summary"].as_str().unwrap_or(""));
                        }
                    }
                    0
                }
                Err(e) => { eprintln!("backplane-hub ctl: {e}"); 1 }
            }
        }
        "model" => {
            if sub.len() < 2 { eprintln!("usage: backplane-hub ctl model <thread> <model-id>"); return 1; }
            match target.rpc("thread.modes", json!({"thread": sub[0], "model": sub[1]})).await {
                Ok(v) => { if as_json { println!("{v}"); } else { println!("model set to {}", sub[1]); } 0 }
                Err(e) => { eprintln!("backplane-hub ctl: {e}"); 1 }
            }
        }
        "stop" => {
            let Some(th) = sub.first() else { eprintln!("usage: backplane-hub ctl stop <thread>"); return 1; };
            match target.rpc("turn.interrupt", json!({"thread": th})).await {
                Ok(v) => { if as_json { println!("{v}"); } else { println!("stopped {th}"); } 0 }
                Err(e) => { eprintln!("backplane-hub ctl: {e}"); 1 }
            }
        }
        "answer" => {
            if sub.len() < 2 { eprintln!("usage: backplane-hub ctl answer <ask-id> accept|session|decline|<text>"); return 1; }
            let answer = sub[1..].join(" ");
            match target.rpc("ask.answer", json!({"id": sub[0], "answer": answer})).await {
                Ok(v) => { if as_json { println!("{v}"); } else { println!("answered {}", sub[0]); } 0 }
                Err(e) => { eprintln!("backplane-hub ctl: {e}"); 1 }
            }
        }
        other => { eprintln!("unknown ctl command: {other}\n{CTL_USAGE}"); 1 }
    }
}

// ---- stdio MCP bridge (`backplane-hub --mcp-bridge`) ----

pub fn bridge_tool_defs() -> Vec<Value> {
    vec![
        json!({"name":"backplane_threads","description":"List Backplane projects, threads, worktrees, turn states, and open approvals.","inputSchema":{"type":"object","properties":{}}}),
        json!({"name":"backplane_project_add","description":"Register a local folder as a Backplane project.","inputSchema":{"type":"object","properties":{"path":{"type":"string"},"title":{"type":"string"}},"required":["path"]}}),
        json!({"name":"backplane_thread_new","description":"Create a Backplane thread in a project (by project ID or folder path; optional register=true to add the folder).","inputSchema":{"type":"object","properties":{"project":{"type":"string"},"title":{"type":"string"},"local":{"type":"boolean"},"model":{"type":"string"},"provider":{"type":"string"},"register":{"type":"boolean"}},"required":["project","title"]}}),
        json!({"name":"backplane_thread_send","description":"Send a message/brief to a Backplane thread and return immediately.","inputSchema":{"type":"object","properties":{"thread":{"type":"string"},"text":{"type":"string"}},"required":["thread","text"]}}),
        json!({"name":"backplane_thread_wait","description":"Wait for a Backplane thread's turn to settle (or surface open approvals).","inputSchema":{"type":"object","properties":{"thread":{"type":"string"},"seconds":{"type":"integer"}},"required":["thread"]}}),
        json!({"name":"backplane_thread_read","description":"Read the latest messages of a Backplane thread.","inputSchema":{"type":"object","properties":{"thread":{"type":"string"},"limit":{"type":"integer"}},"required":["thread"]}}),
        json!({"name":"backplane_thread_log","description":"Read the latest activity lines (tool calls, edits, git) of a Backplane thread.","inputSchema":{"type":"object","properties":{"thread":{"type":"string"},"limit":{"type":"integer"}},"required":["thread"]}}),
        json!({"name":"backplane_thread_model","description":"Change the model a Backplane thread uses from its next turn.","inputSchema":{"type":"object","properties":{"thread":{"type":"string"},"model":{"type":"string"}},"required":["thread","model"]}}),
        json!({"name":"backplane_thread_stop","description":"Interrupt a running Backplane thread turn.","inputSchema":{"type":"object","properties":{"thread":{"type":"string"}},"required":["thread"]}}),
        json!({"name":"backplane_ask_answer","description":"Answer an open approval or question ask on a Backplane thread (accept, session, decline, or text).","inputSchema":{"type":"object","properties":{"id":{"type":"string"},"answer":{"type":"string"}},"required":["id","answer"]}}),
    ]
}

fn mcp_ok(id: &Value, body: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":body.to_string()}],"isError":false}})
}
fn mcp_err(id: &Value, msg: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":json!({"error":msg}).to_string()}],"isError":true}})
}

pub async fn handle_mcp_bridge(target: &HubTarget, raw: &str) -> Option<Value> {
    let Ok(o) = serde_json::from_str::<Value>(raw) else {
        return Some(json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"parse error"}}));
    };
    let id = o.get("id").cloned().unwrap_or(Value::Null);
    let p = o.get("params").cloned().unwrap_or(Value::Null);
    let method = o.get("method").and_then(Value::as_str).unwrap_or("");
    match method {
        "initialize" => {
            let pv = p.get("protocolVersion").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("2025-06-18");
            Some(json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":pv,"capabilities":{"tools":{}},"serverInfo":{"name":"backplane-bridge","version":env!("CARGO_PKG_VERSION")}}}))
        }
        "ping" => Some(json!({"jsonrpc":"2.0","id":id,"result":{}})),
        "tools/list" => Some(json!({"jsonrpc":"2.0","id":id,"result":{"tools":bridge_tool_defs()}})),
        "tools/call" => {
            let name = p.get("name").and_then(Value::as_str).unwrap_or("");
            let a = p.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let res: Result<Value, String> = match name {
                "backplane_threads" => target.rpc("bridge.state", json!({})).await.map(|v| v["result"].clone()),
                "backplane_project_add" => {
                    let path = a["path"].as_str().unwrap_or("");
                    if path.trim().is_empty() { Err("path is required".into()) }
                    else {
                        let mut params = json!({"path": norm_path_str(path)});
                        if let Some(t) = a["title"].as_str().filter(|s| !s.is_empty()) { params["title"] = json!(t); }
                        target.rpc("project.add", params).await
                    }
                }
                "backplane_thread_new" => {
                    let proj = a["project"].as_str().unwrap_or("");
                    let title = a["title"].as_str().unwrap_or("");
                    if proj.is_empty() || title.is_empty() { Err("project and title are required".into()) }
                    else {
                        match target.resolve_project(proj, a["register"] == true).await {
                            Ok(pid) => {
                                let mut params = json!({"project": pid, "title": title, "env": if a["local"] == true { "local" } else { "worktree" }});
                                if let Some(pr) = a["provider"].as_str().filter(|s| !s.is_empty()) { params["provider"] = json!(pr); }
                                if let Some(mo) = a["model"].as_str().filter(|s| !s.is_empty()) { params["model"] = json!(mo); }
                                target.rpc("thread.create", params).await
                            }
                            Err(e) => Err(e),
                        }
                    }
                }
                "backplane_thread_send" => {
                    let (th, text) = (a["thread"].as_str().unwrap_or(""), a["text"].as_str().unwrap_or(""));
                    if th.is_empty() || text.is_empty() { Err("thread and text are required".into()) }
                    else { target.rpc("turn.start", json!({"thread": th, "text": text})).await }
                }
                "backplane_thread_wait" => {
                    let th = a["thread"].as_str().unwrap_or("");
                    let secs = a["seconds"].as_u64().unwrap_or(120).min(1800);
                    if th.is_empty() { Err("thread is required".into()) }
                    else { target.wait_thread(th, secs, false).await.map(|(code, mut v)| { if let Some(o) = v.as_object_mut() { o.insert("exit_code".into(), json!(code)); } v }) }
                }
                "backplane_thread_read" => {
                    let th = a["thread"].as_str().unwrap_or("");
                    let lim = a["limit"].as_u64().unwrap_or(6);
                    target.rpc("bridge.thread", json!({"thread": th, "messages": lim, "activities": 0})).await.map(|v| v["result"].clone())
                }
                "backplane_thread_log" => {
                    let th = a["thread"].as_str().unwrap_or("");
                    let lim = a["limit"].as_u64().unwrap_or(20);
                    target.rpc("bridge.thread", json!({"thread": th, "messages": 0, "activities": lim})).await.map(|v| v["result"].clone())
                }
                "backplane_thread_model" => {
                    let (th, mo) = (a["thread"].as_str().unwrap_or(""), a["model"].as_str().unwrap_or(""));
                    if th.is_empty() || mo.is_empty() { Err("thread and model are required".into()) }
                    else { target.rpc("thread.modes", json!({"thread": th, "model": mo})).await }
                }
                "backplane_thread_stop" => {
                    let th = a["thread"].as_str().unwrap_or("");
                    if th.is_empty() { Err("thread is required".into()) }
                    else { target.rpc("turn.interrupt", json!({"thread": th})).await }
                }
                "backplane_ask_answer" => {
                    let (aid, ans) = (a["id"].as_str().unwrap_or(""), a["answer"].as_str().unwrap_or(""));
                    if aid.is_empty() || ans.is_empty() { Err("id and answer are required".into()) }
                    else { target.rpc("ask.answer", json!({"id": aid, "answer": ans})).await }
                }
                other => Err(format!("unknown bridge tool: {other}")),
            };
            Some(match res { Ok(v) => mcp_ok(&id, v), Err(e) => mcp_err(&id, &e) })
        }
        m if m.starts_with("notifications/") || o.get("id").is_none() => None,
        m => Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":format!("method not found: {m}")}})),
    }
}

pub async fn mcp_cli(args: &[String]) -> i32 {
    let mut home: Option<PathBuf> = None;
    let mut port: Option<u16> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => { print!("{MCP_BRIDGE_USAGE}"); return 0; }
            "--home" => {
                let Some(v) = args.get(i + 1) else { eprint!("--home requires a directory\n{MCP_BRIDGE_USAGE}"); return 2; };
                home = Some(PathBuf::from(v)); i += 2;
            }
            "--port" => {
                let Some(v) = args.get(i + 1).and_then(|s| s.parse::<u16>().ok()) else { eprint!("--port requires a port\n{MCP_BRIDGE_USAGE}"); return 2; };
                port = Some(v); i += 2;
            }
            other => { eprint!("unknown flag: {other}\n{MCP_BRIDGE_USAGE}"); return 2; }
        }
    }
    let target = match discover_hub(home.as_deref(), port) {
        Ok(t) => Arc::new(t),
        Err(e) => { eprintln!("backplane-hub --mcp-bridge: {e}"); return 1; }
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() { break; }
        }
    });
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let mut handles = Vec::new();
    while let Some(line) = rx.recv().await {
        if line.trim().is_empty() { continue; }
        let t = target.clone();
        let o = out.clone();
        handles.push(tokio::spawn(async move {
            if let Some(reply) = handle_mcp_bridge(&t, &line).await {
                let s = reply.to_string();
                let mut g = o.lock().unwrap();
                let _ = writeln!(g, "{s}");
                let _ = g.flush();
            }
        }));
        handles.retain(|h: &tokio::task::JoinHandle<()>| !h.is_finished());
    }
    for h in handles { let _ = h.await; }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn parses_hub_lock_and_discovers_target_from_home() {
        assert_eq!(parse_lock_port("12345 3787 flock\n"), Some(3787));
        assert_eq!(parse_lock_port("99 4100\n"), Some(4100));
        assert_eq!(parse_lock_port("99 0\n"), None);
        assert_eq!(parse_lock_port(""), None);

        let d = crate::plat::tmp::dir("bridge-discover");
        std::fs::write(d.join("token"), "secret-tok\n").unwrap();
        std::fs::write(d.join("hub.lock"), "4242 51234 flock\n").unwrap();
        let t = discover_hub(Some(&d), None).unwrap();
        assert_eq!(t.port, 51234);
        assert_eq!(t.token, "secret-tok");
        let t_override = discover_hub(Some(&d), Some(9999)).unwrap();
        assert_eq!(t_override.port, 9999);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn bridge_http_instant_state_thread_create_wait_codes_and_mcp_bridge_end_to_end() {
        let top = crate::plat::tmp::dir("bridge-e2e");
        let home = top.join("home");
        let proj = top.join("pcb-repo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        let tok = "0123456789abcdef0123456789abcdef0123456789abcdef";
        std::fs::write(home.join("token"), tok).unwrap();
        let log = format!(
            "{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"Board\",\"root\":{},\"at\":1700000000}}\n\
             {{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"Layout\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"claude-opus-4-6\",\"at\":1700000001}}\n\
             {{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"m1\",\"role\":\"user\",\"text\":\"route SPI\",\"at\":1700000002}}\n\
             {{\"$\":\"ActivityLogged\",\"thread\":\"t1\",\"act\":\"a1\",\"tone\":\"tool\",\"kind\":\"kicad_edit\",\"summary\":\"routed 4 nets\",\"at\":1700000003}}\n\
             {{\"$\":\"MessagePosted\",\"thread\":\"t1\",\"msg\":\"m2\",\"role\":\"assistant\",\"text\":\"Done routing SPI.\",\"at\":1700000004}}\n\
             {{\"$\":\"TurnChanged\",\"thread\":\"t1\",\"state\":\"completed\",\"at\":1700000005}}\n\
             {{\"$\":\"ThreadCreated\",\"id\":\"t2\",\"project\":\"p1\",\"title\":\"Failed\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":1700000006}}\n\
             {{\"$\":\"TurnChanged\",\"thread\":\"t2\",\"state\":\"failed\",\"at\":1700000007}}\n",
            serde_json::to_string(&proj.to_string_lossy()).unwrap()
        );
        std::fs::write(home.join("events.jsonl"), log).unwrap();
        let hub = Hub::start(
            crate::hub::Cfg { home: home.clone(), version: "0.16.5".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        crate::commands::start(hub.clone());
        start(&hub, None);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(home.join("hub.lock"), format!("{} {} flock\n", std::process::id(), port)).unwrap();
        {
            let h = hub.clone();
            tokio::spawn(async move {
                loop {
                    let Ok((s, _)) = listener.accept().await else { break };
                    let h2 = h.clone();
                    tokio::spawn(async move { let _ = crate::wire::serve(h2, s).await; });
                }
            });
        }

        // 1. Auth required: wrong token is rejected with 401
        let bad = HubTarget { home: home.clone(), port, token: "wrong".into() };
        assert!(bad.rpc("bridge.state", json!({})).await.unwrap_err().contains("unauthorized"));

        // 2. Disallowed method is rejected with 403
        let target = discover_hub(Some(&home), None).unwrap();
        assert!(target.rpc("thread.delete", json!({"thread":"t1"})).await.unwrap_err().contains("not allowed"));

        // 3. Instant bridge.state returns projects + threads without event-log replay
        let st = target.rpc("bridge.state", json!({})).await.unwrap();
        assert_eq!(st["result"]["projects"].as_array().unwrap().len(), 1);
        assert_eq!(st["result"]["threads"].as_array().unwrap().len(), 2);

        // 4. Project lookup by path AND by ID
        assert_eq!(target.resolve_project("p1", false).await.unwrap(), "p1");
        assert_eq!(target.resolve_project(&proj.to_string_lossy(), false).await.unwrap(), "p1");

        // 5. bridge.thread reads messages and activities directly from Model/Store
        let td = target.rpc("bridge.thread", json!({"thread":"t1","messages":6,"activities":20})).await.unwrap();
        assert_eq!(td["result"]["messages"].as_array().unwrap().len(), 2);
        assert_eq!(td["result"]["activities"].as_array().unwrap().len(), 1);
        assert_eq!(td["result"]["messages"][1]["text"], "Done routing SPI.");

        // 6. Wait exit codes: completed -> 0, failed -> 2
        let (code_ok, rep_ok) = target.wait_thread("t1", 2, false).await.unwrap();
        assert_eq!(code_ok, 0);
        assert!(format_wait_report(&rep_ok).contains("Done routing SPI."));
        let (code_bad, _) = target.wait_thread("t2", 2, false).await.unwrap();
        assert_eq!(code_bad, 2);

        // 7. MCP bridge JSON-RPC: initialize, tools/list, backplane_threads, backplane_thread_new, backplane_thread_model
        let init = handle_mcp_bridge(&target, r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#).await.unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "backplane-bridge");
        let list = handle_mcp_bridge(&target, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).await.unwrap();
        let tnames: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        for want in ["backplane_threads", "backplane_project_add", "backplane_thread_new", "backplane_thread_send", "backplane_thread_wait", "backplane_thread_read", "backplane_thread_log", "backplane_thread_model", "backplane_thread_stop", "backplane_ask_answer"] {
            assert!(tnames.contains(&want), "missing bridge MCP tool {want}");
        }
        let created = handle_mcp_bridge(&target, &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"backplane_thread_new","arguments":{"project":proj.to_string_lossy(),"title":"Fab check","local":true}}}).to_string()).await.unwrap();
        assert_eq!(created["result"]["isError"], false, "{created}");
        let created_body: Value = serde_json::from_str(created["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        let new_tid = created_body.get("thread").or_else(|| created_body.get("id")).and_then(Value::as_str).unwrap().to_string();
        assert!(!new_tid.is_empty(), "{created_body}");

        let mod_res = handle_mcp_bridge(&target, &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"backplane_thread_model","arguments":{"thread":new_tid,"model":"claude-sonnet-4-6"}}}).to_string()).await.unwrap();
        assert_eq!(mod_res["result"]["isError"], false, "{mod_res}");
    }
}
