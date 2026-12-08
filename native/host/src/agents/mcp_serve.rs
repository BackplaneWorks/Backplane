//! Standalone headless MCP server (`backplane-hub --mcp-serve`, #2101) and out-of-band human plan approval CLI
//! (`backplane-hub --plan-approve`).
//!
//! Exposes Backplane's KiCad editing/IPC/simulation tools (`kicad_edit`, `kicad_ipc`, `kicad_ipc_status`,
//! `kicad_sim`) and routing floorplanner tools (`plan_*`) directly to external MCP clients over stdio (or optional
//! loopback HTTP) without starting Backplane's agent threads, account managers, recovery, or KiCad auto-install.
//! Preserves document locks, git pre-edit snapshots, project allow-listing, and the rule that only a person approves
//! a routing plan (via `--plan-approve`, never via an MCP tool).
use super::{mcp, now_s, Agents};
use crate::{hub::{Cfg, Hub}, presenter::Canned};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub const SERVE_USAGE: &str = "usage: backplane-hub --mcp-serve --project DIR [--project DIR ...] [--kicad PATH] [--home DIR] [--http PORT]\n\n\
  --project DIR   Project directory allow-list (repeatable; at least one required)\n\
  --kicad PATH    Path to an installed kicad-cli binary (or set BACKPLANE_KICAD_CLI); never installs/updates\n\
  --home DIR      State directory for locks/logs (default: private ephemeral temp directory)\n\
  --http PORT     Serve loopback HTTP (127.0.0.1:PORT) instead of stdio NDJSON\n";

pub const APPROVE_USAGE: &str = "usage: backplane-hub --plan-approve BOARD.kicad_pcb [--layer LAYER] [--id ID ...] [--reject] [--kicad PATH] [--home DIR]\n\n\
  BOARD.kicad_pcb Board file whose routing plan to approve or reject as a human\n\
  --layer LAYER   Approve/reject a specific layer only\n\
  --id ID         Approve/reject specific corridor/plane/placement ID(s) (repeatable)\n\
  --reject        Reject instead of approve\n\
  --kicad PATH    Path to an installed kicad-cli binary (or set BACKPLANE_KICAD_CLI)\n\
  --home DIR      State directory (default: private ephemeral temp directory)\n";

const CORE_TOOLS: &[&str] = &["kicad_edit", "kicad_ipc", "kicad_ipc_status"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServeOpts {
    pub projects: Vec<PathBuf>,
    pub kicad: Option<PathBuf>,
    pub home: Option<PathBuf>,
    pub http_port: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApproveOpts {
    pub board: PathBuf,
    pub layer: String,
    pub ids: Vec<String>,
    pub approve: bool,
    pub kicad: Option<PathBuf>,
    pub home: Option<PathBuf>,
}

pub fn parse_serve_args(args: &[String]) -> Result<ServeOpts, (i32, String)> {
    let mut projects = Vec::new();
    let mut kicad = None;
    let mut home = None;
    let mut http_port = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => return Err((0, SERVE_USAGE.into())),
            "--project" | "-p" => {
                let v = args.get(i + 1).ok_or_else(|| (2, format!("--project requires a directory\n{SERVE_USAGE}")))?;
                projects.push(PathBuf::from(v));
                i += 2;
            }
            "--kicad" => {
                let v = args.get(i + 1).ok_or_else(|| (2, format!("--kicad requires a path\n{SERVE_USAGE}")))?;
                kicad = Some(PathBuf::from(v));
                i += 2;
            }
            "--home" => {
                let v = args.get(i + 1).ok_or_else(|| (2, format!("--home requires a directory\n{SERVE_USAGE}")))?;
                home = Some(PathBuf::from(v));
                i += 2;
            }
            "--http" => {
                let v = args.get(i + 1).ok_or_else(|| (2, format!("--http requires a port\n{SERVE_USAGE}")))?;
                let port = v.parse::<u16>().map_err(|_| (2, format!("invalid --http port: {v}\n{SERVE_USAGE}")))?;
                http_port = Some(port);
                i += 2;
            }
            other => return Err((2, format!("unknown flag: {other}\n{SERVE_USAGE}"))),
        }
    }
    if projects.is_empty() {
        return Err((2, format!("at least one --project DIR is required\n{SERVE_USAGE}")));
    }
    Ok(ServeOpts { projects, kicad, home, http_port })
}

pub fn parse_approve_args(args: &[String]) -> Result<ApproveOpts, (i32, String)> {
    let mut board = None;
    let mut layer = String::new();
    let mut ids = Vec::new();
    let mut approve = true;
    let mut kicad = None;
    let mut home = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => return Err((0, APPROVE_USAGE.into())),
            "--layer" => {
                let v = args.get(i + 1).ok_or_else(|| (2, format!("--layer requires a value\n{APPROVE_USAGE}")))?;
                layer = v.clone();
                i += 2;
            }
            "--id" => {
                let v = args.get(i + 1).ok_or_else(|| (2, format!("--id requires a value\n{APPROVE_USAGE}")))?;
                ids.push(v.clone());
                i += 2;
            }
            "--reject" => { approve = false; i += 1; }
            "--approve" => { approve = true; i += 1; }
            "--kicad" => {
                let v = args.get(i + 1).ok_or_else(|| (2, format!("--kicad requires a path\n{APPROVE_USAGE}")))?;
                kicad = Some(PathBuf::from(v));
                i += 2;
            }
            "--home" => {
                let v = args.get(i + 1).ok_or_else(|| (2, format!("--home requires a directory\n{APPROVE_USAGE}")))?;
                home = Some(PathBuf::from(v));
                i += 2;
            }
            s if s.starts_with('-') => return Err((2, format!("unknown flag: {s}\n{APPROVE_USAGE}"))),
            pos => {
                if board.is_some() { return Err((2, format!("unexpected positional argument: {pos}\n{APPROVE_USAGE}"))); }
                board = Some(PathBuf::from(pos));
                i += 1;
            }
        }
    }
    let board = board.ok_or_else(|| (2, format!("BOARD.kicad_pcb is required\n{APPROVE_USAGE}")))?;
    Ok(ApproveOpts { board, layer, ids, approve, kicad, home })
}

/// Normalize a path across platforms (dropping Windows verbatim `\\?\` prefixes so `starts_with` is uniform).
fn strip_verbatim(p: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(rest);
        }
    }
    p
}

/// Canonicalize an existing path, or canonicalize the deepest existing ancestor and append the remaining normal
/// components (refusing `..` components in non-existent tails).
fn canonical_best(p: &Path) -> Result<PathBuf, String> {
    if p.exists() {
        return std::fs::canonicalize(p).map(strip_verbatim).map_err(|e| format!("cannot resolve {}: {e}", p.display()));
    }
    let mut tail = Vec::new();
    let mut cur = p.to_path_buf();
    while !cur.exists() {
        let name = cur.file_name().ok_or_else(|| format!("path does not exist: {}", p.display()))?;
        tail.push(name.to_os_string());
        if !cur.pop() {
            return Err(format!("path does not exist: {}", p.display()));
        }
    }
    let mut base = std::fs::canonicalize(&cur).map(strip_verbatim).map_err(|e| format!("cannot resolve {}: {e}", cur.display()))?;
    for seg in tail.into_iter().rev() {
        let seg_p = Path::new(&seg);
        if seg_p.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(format!("path traversal is not allowed: {}", p.display()));
        }
        base.push(seg);
    }
    Ok(base)
}

/// Resolve `raw` against the allow-listed canonical project roots, returning `(resolved_abs_string, project_index)`.
/// Refuses paths outside the allow-list (including `..` traversals and symlinks escaping a root).
pub fn resolve_allowed_path(raw: &str, roots: &[PathBuf]) -> Result<(String, usize), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("path is required".into());
    }
    if roots.is_empty() {
        return Err("no project directories are allow-listed".into());
    }
    let candidate = {
        let p = Path::new(trimmed);
        if p.is_absolute() { p.to_path_buf() } else { roots[0].join(p) }
    };
    // Lexical check before filesystem resolution prevents tricky `..` in non-existent suffixes.
    let mut lex = PathBuf::new();
    for c in candidate.components() {
        match c {
            Component::ParentDir => { if !lex.pop() { return Err(format!("path escapes allowed project roots: {trimmed}")); } }
            Component::CurDir => {}
            other => lex.push(other.as_os_str()),
        }
    }
    let resolved = canonical_best(&lex)?;
    for (idx, root) in roots.iter().enumerate() {
        if resolved.starts_with(root) {
            return Ok((resolved.to_string_lossy().into_owned(), idx));
        }
    }
    Err(format!("path '{}' is outside the allow-listed --project directories", resolved.display()))
}

pub struct StandaloneServer {
    pub hub: Arc<Hub>,
    pub ag: Arc<Agents>,
    pub roots: Vec<PathBuf>,
    threads: Vec<String>,
    core_defs: Vec<Value>,
    _ephemeral: Option<crate::plat::tmp::TempDir>,
}

impl StandaloneServer {
    pub async fn start(opts: ServeOpts) -> anyhow::Result<Arc<Self>> {
        let mut roots = Vec::with_capacity(opts.projects.len());
        for p in &opts.projects {
            if !p.is_dir() {
                anyhow::bail!("--project directory does not exist or is not a folder: {}", p.display());
            }
            roots.push(strip_verbatim(std::fs::canonicalize(p)?));
        }
        let (home, ephemeral) = match opts.home {
            Some(dir) => { std::fs::create_dir_all(&dir)?; (dir, None) }
            None => {
                let d = crate::plat::tmp::dir("mcp-serve");
                (d.to_path_buf(), Some(d))
            }
        };
        let now = now_s();
        let mut log = String::new();
        let mut threads = Vec::with_capacity(roots.len());
        for (i, root) in roots.iter().enumerate() {
            let pid = format!("p-standalone-{i}");
            let tid = format!("standalone-{i}");
            let title = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| format!("project-{i}"));
            log.push_str(&json!({"$":"ProjectCreated","id":pid,"title":title,"root":root.to_string_lossy(),"at":now}).to_string());
            log.push('\n');
            log.push_str(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Standalone {title}"),"env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now}).to_string());
            log.push('\n');
            threads.push(tid);
        }
        if let Some(kicad) = &opts.kicad {
            log.push_str(&json!({"$":"SettingSet","key":"kicad.path","value":kicad.to_string_lossy(),"at":now}).to_string());
            log.push('\n');
        }
        let log_path = home.join("events.jsonl");
        if !log_path.exists() {
            std::fs::write(&log_path, &log)?;
        } else {
            let mut f = std::fs::OpenOptions::new().append(true).open(&log_path)?;
            f.write_all(log.as_bytes())?;
        }
        let hub = Hub::start(
            Cfg {
                home: home.clone(),
                version: env!("CARGO_PKG_VERSION").into(),
                commit: String::new(),
                listen: "standalone".into(),
                os: match std::env::consts::OS { "macos" => "darwin", o => o }.into(),
                arch: match std::env::consts::ARCH { "x86_64" => "x64", "aarch64" => "arm64", a => a }.into(),
            },
            Arc::new(Canned { reply: json!({}) }),
        ).await?;
        let ag = Agents::start_standalone(hub.clone()).await?;
        ag.add_tools(crate::plan::tools(&hub));

        let all: Value = serde_json::from_str(mcp::TOOLS_JSON)?;
        let core_defs: Vec<Value> = all["result"]["tools"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|t| t["name"].as_str().is_some_and(|n| CORE_TOOLS.contains(&n)))
            .collect();

        Ok(Arc::new(Self { hub, ag, roots, threads, core_defs, _ephemeral: ephemeral }))
    }

    pub async fn listed_tools(&self) -> Vec<Value> {
        let mut tools = self.core_defs.clone();
        if crate::files::kicad::ksim_tool::available(&self.ag).await {
            tools.push(crate::files::kicad::ksim_tool::def());
        }
        let th = self.threads.first().map(String::as_str).unwrap_or("standalone-0");
        for ts in self.ag.tool_sets() {
            tools.extend(ts.list(th));
        }
        tools
    }

    /// Handle one JSON-RPC 2.0 request line. Returns `None` for notifications.
    pub async fn handle(&self, raw: &str) -> Option<Value> {
        let Ok(o) = serde_json::from_str::<Value>(raw) else {
            return Some(mcp::error(&Value::Null, -32700, "parse error"));
        };
        let id = o.get("id").cloned().unwrap_or(Value::Null);
        let p = o.get("params").cloned().unwrap_or(Value::Null);
        let method = o.get("method").and_then(Value::as_str).unwrap_or("");
        match method {
            "initialize" => {
                let pv = p.get("protocolVersion").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("2025-06-18");
                Some(mcp::result(&id, json!({
                    "protocolVersion": pv,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "backplane-standalone", "version": self.hub.cfg.version}
                })))
            }
            "ping" => Some(mcp::result(&id, json!({}))),
            "tools/list" => Some(mcp::result(&id, json!({"tools": self.listed_tools().await}))),
            "tools/call" => Some(self.call_tool(&id, &p).await),
            m if m.starts_with("notifications/") || o.get("id").is_none() => None,
            m => Some(mcp::error(&id, -32601, &format!("method not found: {m}"))),
        }
    }

    async fn call_tool(&self, id: &Value, p: &Value) -> Value {
        let name = p.get("name").and_then(Value::as_str).unwrap_or("");
        let mut args = p.get("arguments").cloned().unwrap_or_else(|| json!({}));
        let is_plan = self.ag.tool_sets().iter().any(|ts| ts.owns(name));
        let is_core = CORE_TOOLS.contains(&name) || name == "kicad_sim";
        if !is_core && !is_plan {
            return mcp::result(id, mcp::shaped(false, &json!({"error": format!("tool '{name}' is not available in standalone --mcp-serve mode")})));
        }

        // Resolve and enforce the --project allow-list on path/pro arguments.
        let mut thread_idx = 0usize;
        let path_key = if args.get("path").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()) {
            Some("path")
        } else if is_plan && args.get("pro").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()) {
            Some("pro")
        } else {
            None
        };
        if let Some(key) = path_key {
            let raw = args[key].as_str().unwrap_or("");
            match resolve_allowed_path(raw, &self.roots) {
                Ok((resolved, idx)) => {
                    thread_idx = idx;
                    if let Some(obj) = args.as_object_mut() {
                        obj.insert(key.into(), json!(resolved));
                    }
                }
                Err(why) => return mcp::result(id, mcp::shaped(false, &json!({"error": why}))),
            }
        } else if is_core {
            return mcp::result(id, mcp::shaped(false, &json!({"error": format!("{name} requires a `path` inside an allow-listed --project directory")})));
        }
        let thread = self.threads.get(thread_idx).map(String::as_str).unwrap_or("standalone-0");

        let (ok, mut body) = match name {
            "kicad_edit" => self.ag.tool_kicad_edit(thread, &args).await,
            "kicad_ipc" => self.ag.tool_kicad_ipc(thread, &args).await,
            "kicad_ipc_status" => {
                let routed = crate::files::kicad::canonical::route(args["path"].as_str().unwrap_or(""));
                match crate::files::kicad::ipc::kicad_ipc_status_in(&self.hub, Some(thread), &routed).await {
                    Ok(v) => (true, v),
                    Err(e) => (false, json!({"error": e})),
                }
            }
            "kicad_sim" => self.ag.tool_kicad_sim(thread, &args).await,
            _ => {
                let ts = self.ag.tool_sets().into_iter().find(|s| s.owns(name));
                match ts {
                    Some(s) => s.call(thread, name, &args).await,
                    None => (false, json!({"error": format!("unknown tool: {name}")})),
                }
            }
        };

        // Keep the floorplanner's human-only approval rule explicit in standalone mode.
        if name == "plan_approve" {
            let board_hint = args["path"].as_str().or_else(|| args["pro"].as_str()).unwrap_or("<board.kicad_pcb>");
            let cmd = format!("backplane-hub --plan-approve {board_hint}");
            if let Some(obj) = body.as_object_mut() {
                obj.insert("cli_approve".into(), json!(cmd));
            }
        }
        mcp::result(id, mcp::shaped(ok, &body))
    }

    /// Run stdio NDJSON MCP loop until stdin reaches EOF.
    pub async fn run_stdio(self: Arc<Self>) -> anyhow::Result<()> {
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
            let srv = self.clone();
            let out = out.clone();
            handles.push(tokio::spawn(async move {
                if let Some(reply) = srv.handle(&line).await {
                    let s = reply.to_string();
                    let mut g = out.lock().unwrap();
                    let _ = writeln!(g, "{s}");
                    let _ = g.flush();
                }
            }));
            handles.retain(|h: &tokio::task::JoinHandle<()>| !h.is_finished());
        }
        for h in handles { let _ = h.await; }
        Ok(())
    }

    /// Serve loopback HTTP/1.1 JSON-RPC on `127.0.0.1:<port>`.
    pub async fn run_http(self: Arc<Self>, port: u16) -> anyhow::Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", port)).await?;
        let bound = listener.local_addr()?.port();
        eprintln!("backplane-hub --mcp-serve listening on http://127.0.0.1:{bound}/mcp");
        loop {
            let (sock, _) = listener.accept().await?;
            let srv = self.clone();
            tokio::spawn(async move { let _ = srv.serve_http_conn(sock).await; });
        }
    }

    pub async fn serve_http_conn(self: Arc<Self>, mut s: TcpStream) -> anyhow::Result<()> {
        let _ = s.set_nodelay(true);
        let mut buf = Vec::new();
        let mut tmp = [0u8; 8192];
        loop {
            let (head_len, method, clen, close) = loop {
                if !buf.is_empty() {
                    let mut hs = [httparse::EMPTY_HEADER; 64];
                    let mut r = httparse::Request::new(&mut hs);
                    match r.parse(&buf) {
                        Ok(httparse::Status::Complete(l)) => {
                            let cl = r.headers.iter().find(|h| h.name.eq_ignore_ascii_case("content-length")).and_then(|h| std::str::from_utf8(h.value).ok()).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                            let ch = r.headers.iter().find(|h| h.name.eq_ignore_ascii_case("connection")).and_then(|h| std::str::from_utf8(h.value).ok()).unwrap_or("");
                            let has_close = ch.split(',').any(|t| t.trim().eq_ignore_ascii_case("close"));
                            let keep = match r.version { Some(1) => !has_close, _ => ch.split(',').any(|t| t.trim().eq_ignore_ascii_case("keep-alive")) && !has_close };
                            break (l, r.method.unwrap_or("").to_string(), cl, !keep);
                        }
                        Ok(_) => {}
                        Err(_) => return Ok(()),
                    }
                }
                let n = match tokio::time::timeout(Duration::from_secs(60), s.read(&mut tmp)).await {
                    Ok(Ok(0)) | Err(_) => { let _ = s.shutdown().await; return Ok(()); }
                    Ok(Ok(n)) => n,
                    Ok(Err(e)) => return Err(e.into()),
                };
                buf.extend_from_slice(&tmp[..n]);
            };
            while buf.len() < head_len + clen {
                let n = tokio::time::timeout(Duration::from_secs(30), s.read(&mut tmp)).await??;
                if n == 0 { return Ok(()); }
                buf.extend_from_slice(&tmp[..n]);
            }
            let body = String::from_utf8_lossy(&buf[head_len..head_len + clen]).into_owned();
            buf.drain(..head_len + clen);
            let conn = if close { "Connection: close\r\n" } else { "Connection: keep-alive\r\nKeep-Alive: timeout=55\r\n" };
            let resp = if method != "POST" {
                let b = mcp::error(&Value::Null, -32600, "method not allowed: use POST").to_string();
                format!("HTTP/1.1 405 Method Not Allowed\r\nContent-Type: application/json\r\nAllow: POST\r\nContent-Length: {}\r\n{conn}\r\n{b}", b.len())
            } else {
                match self.handle(&body).await {
                    Some(v) => {
                        let b = v.to_string();
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{conn}\r\n{b}", b.len())
                    }
                    None => format!("HTTP/1.1 202 Accepted\r\nContent-Type: application/json\r\nContent-Length: 0\r\n{conn}\r\n"),
                }
            };
            s.write_all(resp.as_bytes()).await?;
            if close {
                let _ = s.shutdown().await;
                let mut sink = [0u8; 4096];
                let _ = tokio::time::timeout(Duration::from_millis(500), async { while matches!(s.read(&mut sink).await, Ok(n) if n > 0) {} }).await;
                return Ok(());
            }
        }
    }
}

pub async fn serve_cli(args: &[String]) -> i32 {
    let opts = match parse_serve_args(args) {
        Ok(o) => o,
        Err((code, msg)) => {
            if code == 0 { print!("{msg}"); } else { eprint!("{msg}"); }
            return code;
        }
    };
    let http_port = opts.http_port;
    let srv = match StandaloneServer::start(opts).await {
        Ok(s) => s,
        Err(e) => { eprintln!("backplane-hub --mcp-serve: {e:#}"); return 1; }
    };
    let r = match http_port {
        Some(port) => srv.clone().run_http(port).await,
        None => srv.clone().run_stdio().await,
    };
    srv.ag.shutdown();
    match r {
        Ok(()) => 0,
        Err(e) => { eprintln!("backplane-hub --mcp-serve: {e:#}"); 1 }
    }
}

/// Core implementation of human-only `--plan-approve`, returning JSON output on success.
pub async fn plan_approve_run(opts: ApproveOpts) -> Result<Value, String> {
    if !opts.board.is_file() {
        return Err(format!("board file does not exist: {}", opts.board.display()));
    }
    let pcb = strip_verbatim(std::fs::canonicalize(&opts.board).map_err(|e| e.to_string())?);
    let proj = pcb.parent().ok_or_else(|| "board path has no parent directory".to_string())?.to_path_buf();
    let (home, _ephemeral) = match opts.home {
        Some(dir) => { std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?; (dir, None) }
        None => { let d = crate::plat::tmp::dir("plan-approve"); (d.to_path_buf(), Some(d)) }
    };
    let now = now_s();
    let mut log = format!("{}\n", json!({"$":"ProjectCreated","id":"p-cli","title":"cli","root":proj.to_string_lossy(),"at":now}));
    if let Some(kicad) = &opts.kicad {
        log.push_str(&format!("{}\n", json!({"$":"SettingSet","key":"kicad.path","value":kicad.to_string_lossy(),"at":now})));
    }
    let log_path = home.join("events.jsonl");
    if !log_path.exists() {
        std::fs::write(&log_path, &log).map_err(|e| e.to_string())?;
    } else {
        let mut f = std::fs::OpenOptions::new().append(true).open(&log_path).map_err(|e| e.to_string())?;
        f.write_all(log.as_bytes()).map_err(|e| e.to_string())?;
    }
    let hub = Hub::start(
        Cfg {
            home,
            version: env!("CARGO_PKG_VERSION").into(),
            commit: String::new(),
            listen: "plan-approve".into(),
            os: match std::env::consts::OS { "macos" => "darwin", o => o }.into(),
            arch: match std::env::consts::ARCH { "x86_64" => "x64", "aarch64" => "arm64", a => a }.into(),
        },
        Arc::new(Canned { reply: json!({}) }),
    ).await.map_err(|e| e.to_string())?;
    crate::plan::approve(&hub, &pcb.to_string_lossy(), &opts.layer, &opts.ids, opts.approve).await
}

pub async fn plan_approve_cli(args: &[String]) -> i32 {
    let opts = match parse_approve_args(args) {
        Ok(o) => o,
        Err((code, msg)) => {
            if code == 0 { print!("{msg}"); } else { eprint!("{msg}"); }
            return code;
        }
    };
    match plan_approve_run(opts).await {
        Ok(v) => { println!("{}", serde_json::to_string_pretty(&v).unwrap_or_else(|_| v.to_string())); 0 }
        Err(e) => { eprintln!("backplane-hub --plan-approve: {e}"); 1 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parsers_validate_flags_and_required_arguments() {
        assert!(parse_serve_args(&[]).is_err());
        let ok = parse_serve_args(&[
            "--project".into(), "/a".into(), "-p".into(), "/b".into(),
            "--kicad".into(), "/opt/kicad-cli".into(), "--http".into(), "41234".into(),
        ]).unwrap();
        assert_eq!(ok.projects, vec![PathBuf::from("/a"), PathBuf::from("/b")]);
        assert_eq!(ok.kicad, Some(PathBuf::from("/opt/kicad-cli")));
        assert_eq!(ok.http_port, Some(41234));

        let ap = parse_approve_args(&[
            "board.kicad_pcb".into(), "--layer".into(), "F.Cu".into(),
            "--id".into(), "c1".into(), "--id".into(), "c2".into(), "--reject".into(),
        ]).unwrap();
        assert_eq!(ap.board, PathBuf::from("board.kicad_pcb"));
        assert_eq!(ap.layer, "F.Cu");
        assert_eq!(ap.ids, vec!["c1", "c2"]);
        assert!(!ap.approve);
    }

    #[test]
    fn allow_list_accepts_inside_roots_and_blocks_traversal_and_outside_paths() {
        let d = crate::plat::tmp::dir("mcp-serve-allow");
        let p1 = d.join("proj1");
        let p2 = d.join("proj2");
        let outside = d.join("outside");
        std::fs::create_dir_all(&p1).unwrap();
        std::fs::create_dir_all(&p2).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let b1 = p1.join("a.kicad_pcb");
        let b_out = outside.join("secret.kicad_pcb");
        std::fs::write(&b1, "(kicad_pcb)").unwrap();
        std::fs::write(&b_out, "(kicad_pcb)").unwrap();

        let roots = vec![
            strip_verbatim(std::fs::canonicalize(&p1).unwrap()),
            strip_verbatim(std::fs::canonicalize(&p2).unwrap()),
        ];
        // Absolute path inside proj1
        let (res, idx) = resolve_allowed_path(&b1.to_string_lossy(), &roots).unwrap();
        assert_eq!(idx, 0);
        assert!(res.ends_with("a.kicad_pcb"));
        // Relative path resolves against proj1
        let (rel, idx) = resolve_allowed_path("a.kicad_pcb", &roots).unwrap();
        assert_eq!(idx, 0);
        assert_eq!(rel, res);
        // Path inside proj2 resolves to index 1
        let (_, idx2) = resolve_allowed_path(&p2.join("new.kicad_pcb").to_string_lossy(), &roots).unwrap();
        assert_eq!(idx2, 1);
        // Outside path refused
        assert!(resolve_allowed_path(&b_out.to_string_lossy(), &roots).is_err());
        // Traversal refused
        assert!(resolve_allowed_path("../outside/secret.kicad_pcb", &roots).is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn standalone_mcp_serve_lists_kicad_and_plan_tools_blocks_outside_paths_and_keeps_human_plan_approval() {
        let d = crate::plat::tmp::dir("mcp-serve-e2e");
        let proj = d.join("boardproj");
        let outside = d.join("elsewhere");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let pcb = proj.join("b.kicad_pcb");
        std::fs::write(&pcb, crate::plan::auto::tests::board_text()).unwrap();
        let out_pcb = outside.join("nope.kicad_pcb");
        std::fs::write(&out_pcb, "(kicad_pcb)").unwrap();

        let srv = StandaloneServer::start(ServeOpts {
            projects: vec![proj.clone()],
            kicad: None,
            home: None,
            http_port: None,
        }).await.unwrap();

        // 1. initialize + ping + notification
        let init = srv.handle(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#).await.unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "backplane-standalone");
        assert!(srv.handle(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).await.is_none());
        let ping = srv.handle(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#).await.unwrap();
        assert_eq!(ping["result"], json!({}));

        // 2. tools/list exposes KiCad + plan_* tools, NEVER agent/thread/secret/terminal tools
        let list = srv.handle(r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#).await.unwrap();
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        for want in ["kicad_edit", "kicad_ipc", "kicad_ipc_status", "plan_get", "plan_propose", "plan_approve", "plan_route"] {
            assert!(names.contains(&want), "missing standalone tool {want}: {names:?}");
        }
        for forbidden in ["thread_send", "delegate_task", "secret_run", "terminal_open", "order_quote"] {
            assert!(!names.contains(&forbidden), "standalone mode must not expose {forbidden}");
        }

        // 3. Disallowed tool and outside-project path are refused cleanly
        let bad_tool = srv.handle(&json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"thread_send","arguments":{}}}).to_string()).await.unwrap();
        assert_eq!(bad_tool["result"]["isError"], true);
        let bad_path = srv.handle(&json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"kicad_ipc_status","arguments":{"path": out_pcb.to_string_lossy()}}}).to_string()).await.unwrap();
        assert_eq!(bad_path["result"]["isError"], true);
        assert!(bad_path["result"]["content"][0]["text"].as_str().unwrap().contains("outside the allow-listed"));

        // 4. Floorplanner human-only approval rule: write a saved .kicad_plan, confirm MCP plan_approve
        // NEVER approves it (and prints the CLI command), then human --plan-approve approves it on disk.
        let plan_file = pcb.with_extension("kicad_plan");
        std::fs::write(&plan_file, json!({
            "revision": 1,
            "layers": [{"layer": "F.Cu", "status": "proposed"}],
            "groups": [{"id": "g1", "nets": ["SIG1"], "status": "proposed"}],
            "corridors": [{"id": "c1", "layer": "F.Cu", "group": "g1", "status": "proposed", "path": [[0.0,0.0],[10.0,0.0]], "width": 0.2}],
            "planes": []
        }).to_string()).unwrap();

        let ask = srv.handle(&json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"plan_approve","arguments":{"path": pcb.to_string_lossy(), "summary": "Ready for review"}}}).to_string()).await.unwrap();
        let ask_txt = ask["result"]["content"][0]["text"].as_str().unwrap();
        assert!(ask_txt.contains("--plan-approve"), "plan_approve should tell human how to approve via CLI: {ask_txt}");
        // Still proposed on disk after MCP plan_approve!
        let still: Value = serde_json::from_str(&std::fs::read_to_string(&plan_file).unwrap()).unwrap();
        assert_eq!(still["corridors"][0]["status"], "proposed", "MCP plan_approve must never approve a plan itself");

        // Now human invokes --plan-approve CLI
        let approved = plan_approve_run(ApproveOpts {
            board: pcb.clone(),
            layer: String::new(),
            ids: vec!["c1".into()],
            approve: true,
            kicad: None,
            home: None,
        }).await.unwrap();
        assert_eq!(approved["saved"], true, "{approved}");
        let after: Value = serde_json::from_str(&std::fs::read_to_string(&plan_file).unwrap()).unwrap();
        assert_eq!(after["corridors"][0]["status"], "approved", "human --plan-approve must approve on disk");

        // 5. Loopback HTTP transport smoke on ephemeral port
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv_http = srv.clone();
        let task = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let _ = srv_http.serve_http_conn(sock).await;
        });
        let mut client = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req_body = r#"{"jsonrpc":"2.0","id":9,"method":"ping"}"#;
        client.write_all(format!("POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{req_body}", req_body.len()).as_bytes()).await.unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).await.unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK") && resp.contains("\"id\":9"), "{resp}");
        let _ = task.await;

        srv.ag.shutdown();
    }
}
