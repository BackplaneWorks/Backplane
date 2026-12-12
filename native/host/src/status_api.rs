//! Read-only, project-scoped status API for external tools (issue #2249).
//!
//! External integrations (e.g. ChatGPT MCP servers, dashboards, status widgets) need to check
//! whether Backplane threads are running, waiting on user input, failed, or finished — without
//! receiving the full hub pairing credential, without write access, and without reading any
//! conversation transcripts or filesystem paths.
//!
//! - **Token store**: `<home>/secrets/status-tokens-v1.json` (mode `0600`), storing only SHA-256
//!   digests of `bpst_<48-hex>` bearer tokens alongside their project ID allowlist. Plaintext
//!   tokens are returned once at creation time.
//! - **Management** (requires full hub pairing auth — Bearer or Cookie, never `?token=` and never
//!   a status token):
//!   - `POST /api/status/tokens` — `{name?, projects: [id, ...]}` → creates a scoped token.
//!   - `GET  /api/status/tokens` — lists active tokens (metadata only, never secrets).
//!   - `POST /api/status/tokens/revoke` — `{id}` → revokes a token immediately.
//!   - Matching WebSocket RPCs: `status.tokens.create`, `status.tokens.list`, `status.tokens.revoke`.
//! - **Read-only status** (`Authorization: Bearer bpst_...` only; GET only; never `?token=`):
//!   - `GET /api/status/v1/projects`
//!   - `GET /api/status/v1/threads[?project=<id>&includeArchived=1]`
//!   - `GET /api/status/v1/summary[?project=<id>&includeArchived=1]`
use crate::{
    api::{Caller, Fut, HttpHandler, HttpReply, RpcHandler},
    auth::{Auth, Req},
    hub::{now_ms, Hub},
    net::{botnet, owner, pairing},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

pub const TOKEN_PREFIX: &str = "bpst_";
pub const SCOPE_READ: &str = "status:read";
const MAX_TOKENS: usize = 128;
const MAX_NAME_LEN: usize = 128;
const LAST_USED_PERSIST_MS: u64 = 60_000;
const EXTRA_HEADERS: &str = "Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\n";

fn sha256_hex(s: &str) -> String { hex::encode(Sha256::digest(s.as_bytes())) }
fn ms(at: u64) -> u64 { if at < 100_000_000_000 { at * 1000 } else { at } }

fn json_reply(status: &'static str, body: &Value) -> HttpReply {
    HttpReply {
        status,
        ctype: "application/json".into(),
        extra: EXTRA_HEADERS.into(),
        body: body.to_string().into_bytes(),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenRecord {
    pub id: String,
    pub name: String,
    pub hash: String,
    pub projects: Vec<String>,
    pub created_at: u64,
    #[serde(default)]
    pub last_used_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<u64>,
}

impl TokenRecord {
    pub fn active(&self) -> bool { self.revoked_at.is_none() }
    pub fn allows_project(&self, project_id: &str) -> bool {
        self.projects.iter().any(|p| p == project_id)
    }
    fn public_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "scope": SCOPE_READ,
            "projects": self.projects,
            "createdAt": self.created_at,
            "lastUsedAt": self.last_used_at,
        })
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct TokenFile {
    version: u32,
    #[serde(default)]
    tokens: Vec<TokenRecord>,
}

pub struct TokenStore {
    path: PathBuf,
    inner: Mutex<TokenFile>,
}

impl TokenStore {
    pub fn load(home: &Path) -> Self {
        let path = home.join("secrets").join("status-tokens-v1.json");
        let file = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<TokenFile>(&raw).ok())
            .unwrap_or(TokenFile { version: 1, tokens: Vec::new() });
        Self { path, inner: Mutex::new(file) }
    }

    fn save_locked(&self, f: &TokenFile) -> Result<(), String> {
        if let Some(parent) = self.path.parent() { botnet::mkdir(parent); }
        let mut out = f.clone();
        out.version = 1;
        let text = serde_json::to_string_pretty(&out).map_err(|e| format!("serialize status tokens: {e}"))?;
        if !botnet::write_secret(&self.path, &text) {
            return Err("could not persist status tokens".into());
        }
        Ok(())
    }

    pub fn create(&self, name: &str, projects: Vec<String>, now: u64) -> Result<(TokenRecord, String), String> {
        let clean_name = name.trim();
        if clean_name.len() > MAX_NAME_LEN {
            return Err(format!("token name must be at most {MAX_NAME_LEN} characters"));
        }
        let clean_name = if clean_name.is_empty() { "status-token" } else { clean_name };

        let mut dedup: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for p in projects {
            let p = p.trim().to_string();
            if !p.is_empty() && seen.insert(p.clone()) { dedup.push(p); }
        }
        if dedup.is_empty() {
            return Err("projects must contain at least one project id".into());
        }

        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let active_count = g.tokens.iter().filter(|t| t.active()).count();
        if active_count >= MAX_TOKENS {
            return Err(format!("at most {MAX_TOKENS} active status tokens are allowed"));
        }

        let id = format!("st_{}", hex::encode(pairing::urandom(6)));
        let raw = format!("{TOKEN_PREFIX}{}", hex::encode(pairing::urandom(24)));
        let rec = TokenRecord {
            id,
            name: clean_name.to_string(),
            hash: sha256_hex(&raw),
            projects: dedup,
            created_at: now,
            last_used_at: 0,
            revoked_at: None,
        };
        g.tokens.push(rec.clone());
        if let Err(e) = self.save_locked(&g) {
            g.tokens.pop();
            return Err(e);
        }
        Ok((rec, raw))
    }

    pub fn list(&self) -> Vec<Value> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.tokens.iter().filter(|t| t.active()).map(TokenRecord::public_json).collect()
    }

    pub fn revoke(&self, id: &str, now: u64) -> Result<bool, String> {
        let id = id.trim();
        if id.is_empty() { return Ok(false); }
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let Some(rec) = g.tokens.iter_mut().find(|t| t.id == id && t.active()) else {
            return Ok(false);
        };
        rec.revoked_at = Some(now);
        self.save_locked(&g)?;
        Ok(true)
    }

    pub fn authenticate(&self, bearer: &str, now: u64) -> Option<TokenRecord> {
        if !bearer.starts_with(TOKEN_PREFIX) || bearer.len() < TOKEN_PREFIX.len() + 16 {
            return None;
        }
        let digest = sha256_hex(bearer);
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut matched: Option<usize> = None;
        for (i, t) in g.tokens.iter().enumerate() {
            if t.active() && owner::same(&t.hash, &digest) {
                matched = Some(i);
            }
        }
        let idx = matched?;
        let should_save = now.saturating_sub(g.tokens[idx].last_used_at) >= LAST_USED_PERSIST_MS;
        if should_save {
            g.tokens[idx].last_used_at = now;
            let _ = self.save_locked(&g);
        }
        Some(g.tokens[idx].clone())
    }
}

fn bearer_secret(req: &Req) -> Option<&str> {
    let h = req.header("authorization");
    h.strip_prefix("Bearer ").or_else(|| h.strip_prefix("bearer ")).map(str::trim).filter(|s| !s.is_empty())
}

/// Full hub pairing authentication for token management routes:
/// requires Bearer or Cookie equal to the hub/device credential + same-origin browser rules,
/// and explicitly refuses `?token=` query parameters.
fn hub_admin_allowed(hub: &Hub, req: &Req) -> bool {
    if !req.param("token").is_empty() { return false; }
    if !Auth::browser(req) { return false; }
    let has_bearer = !req.header("authorization").is_empty();
    let has_cookie = req.header("cookie").split(';').any(|c| c.trim().starts_with("bp_token="));
    (has_bearer || has_cookie) && hub.auth.allowed(req)
}

async fn validate_projects(hub: &Hub, projects: &[String]) -> Result<Vec<String>, String> {
    let mut clean: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for p in projects {
        let p = p.trim().to_string();
        if !p.is_empty() && seen.insert(p.clone()) { clean.push(p); }
    }
    if clean.is_empty() {
        return Err("projects must contain at least one project id".into());
    }
    let m = hub.model().await;
    for pid in &clean {
        if pid == crate::sidebar::SCRATCH || crate::sidebar::is_chats(pid) {
            return Err(format!("project '{pid}' cannot be scoped for status tokens"));
        }
        match m.projects.get(pid) {
            Some(meta) if !meta.removed => {}
            _ => return Err(format!("unknown or removed project: {pid}")),
        }
    }
    Ok(clean)
}

/// Strictly metadata-only snapshot for a scoped token (NO transcripts, previews, or filesystem paths).
async fn build_snapshot(
    hub: &Arc<Hub>,
    token: &TokenRecord,
    project_filter: Option<&str>,
    include_archived: bool,
) -> (Vec<Value>, Vec<Value>) {
    let allowed: HashSet<&str> = match project_filter {
        Some(p) => std::iter::once(p).collect(),
        None => token.projects.iter().map(String::as_str).collect(),
    };

    let asks = crate::data::open_ask_counts(hub);

    // Capture a lightweight copy from Model under a brief lock.
    let (proj_titles, raw_threads): (HashMap<String, String>, Vec<(String, String, String, String, bool, u64)>) = {
        let m = hub.model().await;
        let titles: HashMap<String, String> = m
            .projects
            .iter()
            .filter(|(id, p)| !p.removed && allowed.contains(id.as_str()))
            .map(|(id, p)| (id.clone(), p.title.clone()))
            .collect();
        let threads = m
            .threads
            .iter()
            .filter(|(tid, t)| {
                !t.deleted
                    && titles.contains_key(&t.project)
                    && !crate::data::run_hidden(tid)
            })
            .map(|(tid, t)| (tid.clone(), t.project.clone(), t.title.clone(), t.turn.clone(), t.archived, ms(t.activity.max(t.created))))
            .collect();
        (titles, threads)
    };

    // Read sidebar signal labels & settled flags in one brief policy-state pass (if initialized).
    let thread_ids: Vec<&str> = raw_threads.iter().map(|(id, ..)| id.as_str()).collect();
    let policy_info: HashMap<String, (String, bool)> = crate::statehost::with_state_of(hub, |st| {
        let sigs = crate::signal::index(st);
        let mut out = HashMap::with_capacity(thread_ids.len());
        for &tid in &thread_ids {
            let sig = sigs
                .get(tid)
                .map(|n| crate::signal::display_name(st, *n, tid).to_string())
                .unwrap_or_default();
            let settled = st.threads.get(tid).map_or(false, |t| crate::data::shelf_flags(t).1);
            out.insert(tid.to_string(), (sig, settled));
        }
        out
    })
    .or_else(|| {
        crate::statehost::policies().and_then(|p| {
            p.with_state(|st| {
                let sigs = crate::signal::index(st);
                let mut out = HashMap::with_capacity(thread_ids.len());
                for &tid in &thread_ids {
                    let sig = sigs
                        .get(tid)
                        .map(|n| crate::signal::display_name(st, *n, tid).to_string())
                        .unwrap_or_default();
                    let settled = st.threads.get(tid).map_or(false, |t| crate::data::shelf_flags(t).1);
                    out.insert(tid.to_string(), (sig, settled));
                }
                out
            })
        })
    })
    .unwrap_or_default();

    struct ProjAgg {
        title: String,
        thread_count: u64,
        running: u64,
        waiting: u64,
        updated_at: u64,
    }
    let mut aggs: HashMap<String, ProjAgg> = proj_titles
        .iter()
        .map(|(id, title)| {
            (
                id.clone(),
                ProjAgg { title: title.clone(), thread_count: 0, running: 0, waiting: 0, updated_at: 0 },
            )
        })
        .collect();

    let mut thread_rows: Vec<(u64, String, Value)> = Vec::new();
    for (tid, pid, title, turn, archived, updated_at) in raw_threads {
        let waiting = asks.get(&tid).copied().unwrap_or(0);
        let state = if waiting > 0 {
            "asking"
        } else {
            match turn.as_str() {
                "running" => "working",
                "failed" => "failed",
                _ => "idle",
            }
        };
        let (sig, settled) = policy_info.get(&tid).cloned().unwrap_or_default();
        let status = if !sig.is_empty() {
            sig
        } else if waiting > 0 {
            "waiting".to_string()
        } else if turn == "running" {
            "active".to_string()
        } else if settled {
            "settled".to_string()
        } else {
            String::new()
        };

        if let Some(agg) = aggs.get_mut(&pid) {
            if !archived {
                agg.thread_count += 1;
                if turn == "running" { agg.running += 1; }
                agg.waiting += waiting;
            }
            agg.updated_at = agg.updated_at.max(updated_at);
        }

        if archived && !include_archived { continue; }
        let project_title = proj_titles.get(&pid).cloned().unwrap_or_default();
        thread_rows.push((
            updated_at,
            tid.clone(),
            json!({
                "id": tid,
                "project": pid,
                "projectTitle": project_title,
                "title": title,
                "state": state,
                "status": status,
                "waiting": waiting,
                "archived": archived,
                "updatedAt": updated_at,
            }),
        ));
    }

    thread_rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let threads = thread_rows.into_iter().map(|(_, _, v)| v).collect();

    let mut proj_rows: Vec<(u64, String, Value)> = aggs
        .into_iter()
        .map(|(id, a)| {
            (
                a.updated_at,
                id.clone(),
                json!({
                    "id": id,
                    "title": a.title,
                    "threadCount": a.thread_count,
                    "running": a.running,
                    "waiting": a.waiting,
                    "updatedAt": a.updated_at,
                }),
            )
        })
        .collect();
    proj_rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let projects = proj_rows.into_iter().map(|(_, _, v)| v).collect();

    (projects, threads)
}

pub struct StatusRoutes {
    store: Arc<TokenStore>,
}

impl HttpHandler for StatusRoutes {
    fn routes(&self) -> &'static [&'static str] {
        &["/api/status/tokens", "/api/status/v1"]
    }
    fn own_auth(&self) -> bool { true }
    fn body_max(&self) -> usize { 65_536 }

    fn call<'a>(&'a self, hub: &'a Arc<Hub>, req: &'a Req) -> Fut<'a, HttpReply> {
        Box::pin(async move {
            let route = req.route();
            if route == "/api/status/tokens" || route == "/api/status/tokens/revoke" {
                if !hub_admin_allowed(hub, req) {
                    return json_reply("401 Unauthorized", &json!({"error": "pairing_required"}));
                }
                if route == "/api/status/tokens" && req.method == "GET" {
                    return json_reply("200 OK", &json!({"version": 1, "tokens": self.store.list()}));
                }
                if route == "/api/status/tokens" && req.method == "POST" {
                    let body: Value = match serde_json::from_slice(&req.body) {
                        Ok(v) => v,
                        Err(_) => return json_reply("400 Bad Request", &json!({"error": "invalid_json"})),
                    };
                    let name = body["name"].as_str().unwrap_or("");
                    let projects: Vec<String> = body["projects"]
                        .as_array()
                        .map(|xs| xs.iter().filter_map(Value::as_str).map(str::to_string).collect())
                        .unwrap_or_default();
                    let valid = match validate_projects(hub, &projects).await {
                        Ok(v) => v,
                        Err(e) => return json_reply("400 Bad Request", &json!({"error": e})),
                    };
                    return match self.store.create(name, valid, now_ms()) {
                        Ok((rec, raw)) => json_reply(
                            "200 OK",
                            &json!({
                                "id": rec.id,
                                "name": rec.name,
                                "scope": SCOPE_READ,
                                "projects": rec.projects,
                                "createdAt": rec.created_at,
                                "token": raw,
                            }),
                        ),
                        Err(e) => json_reply("400 Bad Request", &json!({"error": e})),
                    };
                }
                if route == "/api/status/tokens/revoke" && req.method == "POST" {
                    let body: Value = match serde_json::from_slice(&req.body) {
                        Ok(v) => v,
                        Err(_) => return json_reply("400 Bad Request", &json!({"error": "invalid_json"})),
                    };
                    let id = body["id"].as_str().unwrap_or("");
                    return match self.store.revoke(id, now_ms()) {
                        Ok(true) => json_reply("200 OK", &json!({"ok": true, "id": id})),
                        Ok(false) => json_reply("404 Not Found", &json!({"error": "token_not_found"})),
                        Err(e) => json_reply("500 Internal Server Error", &json!({"error": e})),
                    };
                }
                return json_reply("405 Method Not Allowed", &json!({"error": "method_not_allowed"}));
            }

            if route.starts_with("/api/status/v1/") {
                if req.method != "GET" {
                    return json_reply("405 Method Not Allowed", &json!({"error": "get_only"}));
                }
                if !req.param("token").is_empty() {
                    return json_reply("401 Unauthorized", &json!({"error": "query_token_not_allowed"}));
                }
                let Some(secret) = bearer_secret(req) else {
                    return json_reply("401 Unauthorized", &json!({"error": "status_token_required"}));
                };
                let Some(record) = self.store.authenticate(secret, now_ms()) else {
                    return json_reply("401 Unauthorized", &json!({"error": "invalid_status_token"}));
                };

                let project_q = req.param("project");
                let project_filter = if project_q.is_empty() {
                    None
                } else if !record.allows_project(&project_q) {
                    return json_reply("403 Forbidden", &json!({"error": "project_not_in_scope"}));
                } else {
                    Some(project_q.as_str())
                };
                let inc_q = req.param("includeArchived");
                let include_archived = inc_q == "1" || inc_q.eq_ignore_ascii_case("true");

                match route {
                    "/api/status/v1/projects" => {
                        let (projects, _) = build_snapshot(hub, &record, project_filter, false).await;
                        json_reply("200 OK", &json!({"version": 1, "scope": SCOPE_READ, "projects": projects}))
                    }
                    "/api/status/v1/threads" => {
                        let (_, threads) = build_snapshot(hub, &record, project_filter, include_archived).await;
                        json_reply("200 OK", &json!({"version": 1, "scope": SCOPE_READ, "threads": threads}))
                    }
                    "/api/status/v1/summary" => {
                        let (projects, threads) = build_snapshot(hub, &record, project_filter, include_archived).await;
                        json_reply(
                            "200 OK",
                            &json!({"version": 1, "scope": SCOPE_READ, "projects": projects, "threads": threads}),
                        )
                    }
                    _ => json_reply("404 Not Found", &json!({"error": "not_found"})),
                }
            } else {
                json_reply("404 Not Found", &json!({"error": "not_found"}))
            }
        })
    }
}

pub struct StatusRpc {
    store: Arc<TokenStore>,
}

impl RpcHandler for StatusRpc {
    fn methods(&self) -> &'static [&'static str] {
        &["status.tokens.create", "status.tokens.list", "status.tokens.revoke"]
    }

    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, params: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            match method {
                "status.tokens.list" => vec![json!({"t": "reply", "id": id, "ok": true, "tokens": self.store.list()})],
                "status.tokens.create" => {
                    let name = params["name"].as_str().unwrap_or("");
                    let projects: Vec<String> = params["projects"]
                        .as_array()
                        .map(|xs| xs.iter().filter_map(Value::as_str).map(str::to_string).collect())
                        .unwrap_or_default();
                    let valid = match validate_projects(hub, &projects).await {
                        Ok(v) => v,
                        Err(e) => return vec![json!({"t": "reply", "id": id, "ok": false, "error": e})],
                    };
                    match self.store.create(name, valid, now_ms()) {
                        Ok((rec, raw)) => vec![json!({
                            "t": "reply",
                            "id": id,
                            "ok": true,
                            "idToken": rec.id,
                            "name": rec.name,
                            "scope": SCOPE_READ,
                            "projects": rec.projects,
                            "createdAt": rec.created_at,
                            "token": raw,
                        })],
                        Err(e) => vec![json!({"t": "reply", "id": id, "ok": false, "error": e})],
                    }
                }
                "status.tokens.revoke" => {
                    let tid = params["id"].as_str().unwrap_or("");
                    match self.store.revoke(tid, now_ms()) {
                        Ok(true) => vec![json!({"t": "reply", "id": id, "ok": true, "revoked": tid})],
                        Ok(false) => vec![json!({"t": "reply", "id": id, "ok": false, "error": "token_not_found"})],
                        Err(e) => vec![json!({"t": "reply", "id": id, "ok": false, "error": e})],
                    }
                }
                _ => vec![json!({"t": "reply", "id": id, "ok": false, "error": "unknown method"})],
            }
        })
    }
}

pub fn start(hub: &Arc<Hub>) {
    let store = Arc::new(TokenStore::load(&hub.cfg.home));
    hub.register_http(Arc::new(StatusRoutes { store: store.clone() }));
    hub.register_rpc(Arc::new(StatusRpc { store }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
    };

    const HUB_TOKEN: &str = "hub-root-secret-0123456789abcdef";

    async fn http_call(port: u16, method: &str, path: &str, bearer: Option<&str>, body: Option<&str>) -> (u16, String, Value) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let payload = body.unwrap_or("");
        let auth = bearer.map(|b| format!("Authorization: Bearer {b}\r\n")).unwrap_or_default();
        let ct = if body.is_some() { "Content-Type: application/json\r\n" } else { "" };
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth}{ct}Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), s.read_to_end(&mut raw)).await;
        let text = String::from_utf8_lossy(&raw).into_owned();
        let (head, body_str) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let code = head.lines().next().unwrap_or("").split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        let parsed = serde_json::from_str::<Value>(body_str).unwrap_or_else(|_| Value::String(body_str.to_string()));
        (code, head.to_string(), parsed)
    }

    #[tokio::test]
    async fn scoped_status_api_enforces_project_scope_read_only_and_revocation() {
        let dir = crate::plat::tmp::dir("status-api");
        std::fs::write(dir.join("token"), HUB_TOKEN).unwrap();
        std::fs::write(dir.join("events.jsonl"), "").unwrap();
        let cfg = crate::hub::Cfg {
            home: dir.to_path_buf(),
            version: "0.16.5".into(),
            commit: "test".into(),
            listen: "127.0.0.1:0".into(),
            os: "linux".into(),
            arch: "x64".into(),
        };
        let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        start(&hub);
        hub.register_http(Arc::new(crate::settings::diagnostics_http::DiagnosticsJson));

        // Seed two projects, threads in multiple states, a secret message transcript, and an open ask.
        hub.commit_many(&[
            json!({"$": "ProjectCreated", "id": "p-alpha", "title": "Alpha PCB", "root": "/secret/path/alpha", "at": 1000}),
            json!({"$": "ProjectCreated", "id": "p-beta", "title": "Beta Secret", "root": "/secret/path/beta", "at": 1001}),
            json!({"$": "ThreadCreated", "id": "t-run", "project": "p-alpha", "title": "Route power", "env": "local", "branch": "main", "worktree": "", "provider": "claude", "model": "", "at": 1010}),
            json!({"$": "TurnChanged", "thread": "t-run", "state": "running", "at": 1020}),
            json!({"$": "MessagePosted", "thread": "t-run", "msg": "m1", "role": "user", "text": "TOP_SECRET_TRANSCRIPT_DO_NOT_LEAK", "at": 1021}),
            json!({"$": "ThreadCreated", "id": "t-ask", "project": "p-alpha", "title": "Fab approval", "env": "local", "branch": "main", "worktree": "", "provider": "claude", "model": "", "at": 1030}),
            json!({"$": "AskOpened", "id": "ask-1", "thread": "t-ask", "kind": "approval", "tool": "order_quote", "detail": "secret detail", "options": "", "at": 1031}),
            json!({"$": "ThreadCreated", "id": "t-beta", "project": "p-beta", "title": "Hidden thread", "env": "local", "branch": "main", "worktree": "", "provider": "claude", "model": "", "at": 1040}),
        ])
        .await
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        {
            let hub = hub.clone();
            tokio::spawn(async move {
                loop {
                    let Ok((s, _)) = listener.accept().await else { break };
                    let h = hub.clone();
                    tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; });
                }
            });
        }

        // 1. Token management requires full hub auth (no auth -> 401; ?token= -> 401).
        let (code, _, _) = http_call(port, "GET", "/api/status/tokens", None, None).await;
        assert_eq!(code, 401);
        let (code, _, _) = http_call(port, "GET", &format!("/api/status/tokens?token={HUB_TOKEN}"), None, None).await;
        assert_eq!(code, 401, "query token must be rejected on management routes");

        // 2. Creating a token with unknown project or empty projects fails with 400.
        let (code, _, _) = http_call(port, "POST", "/api/status/tokens", Some(HUB_TOKEN), Some(r#"{"name":"x","projects":[]}"#)).await;
        assert_eq!(code, 400);
        let (code, _, _) = http_call(port, "POST", "/api/status/tokens", Some(HUB_TOKEN), Some(r#"{"name":"x","projects":["no-such"]}"#)).await;
        assert_eq!(code, 400);

        // 3. Create a scoped token for p-alpha only.
        let (code, head, created) = http_call(
            port,
            "POST",
            "/api/status/tokens",
            Some(HUB_TOKEN),
            Some(r#"{"name":"chatgpt-watch","projects":["p-alpha"]}"#),
        )
        .await;
        assert_eq!(code, 200, "create failed: {created}");
        assert!(head.contains("Cache-Control: no-store"));
        let status_tok = created["token"].as_str().unwrap().to_string();
        let tok_id = created["id"].as_str().unwrap().to_string();
        assert!(status_tok.starts_with(TOKEN_PREFIX));
        assert_eq!(created["scope"], SCOPE_READ);

        // Token file on disk never stores the plaintext secret.
        let on_disk = std::fs::read_to_string(dir.join("secrets/status-tokens-v1.json")).unwrap();
        assert!(!on_disk.contains(&status_tok), "plaintext status token must never be stored on disk");

        // 4. Scoped token CANNOT access management routes or normal hub routes.
        let (code, _, _) = http_call(port, "GET", "/api/status/tokens", Some(&status_tok), None).await;
        assert_eq!(code, 401, "status token must not manage tokens");
        let (code, _, _) = http_call(port, "GET", "/debug/diagnostics.json", Some(&status_tok), None).await;
        assert_eq!(code, 401, "status token must not pass full hub auth");

        // 5. Full hub token is NOT accepted on /api/status/v1/* (only scoped bpst_ tokens), and ?token= is refused.
        let (code, _, _) = http_call(port, "GET", "/api/status/v1/summary", Some(HUB_TOKEN), None).await;
        assert_eq!(code, 401);
        let (code, _, _) = http_call(port, "GET", &format!("/api/status/v1/summary?token={status_tok}"), None, None).await;
        assert_eq!(code, 401, "query token must be rejected on status routes");
        let (code, _, _) = http_call(port, "POST", "/api/status/v1/summary", Some(&status_tok), Some("{}")).await;
        assert_eq!(code, 405, "status routes are read-only GET");

        // 6. Scoped token reads ONLY p-alpha metadata — zero p-beta, zero transcripts, zero root paths.
        let (code, head, summary) = http_call(port, "GET", "/api/status/v1/summary", Some(&status_tok), None).await;
        assert_eq!(code, 200, "summary failed: {summary}");
        assert!(head.contains("Cache-Control: no-store"));
        let raw_summary = summary.to_string();
        assert!(!raw_summary.contains("p-beta") && !raw_summary.contains("Beta Secret") && !raw_summary.contains("Hidden thread"), "must not leak out-of-scope project: {raw_summary}");
        assert!(!raw_summary.contains("TOP_SECRET_TRANSCRIPT_DO_NOT_LEAK"), "must never leak message transcripts");
        assert!(!raw_summary.contains("/secret/path/alpha"), "must never leak filesystem root paths");

        let projs = summary["projects"].as_array().unwrap();
        assert_eq!(projs.len(), 1);
        assert_eq!(projs[0]["id"], "p-alpha");
        assert_eq!(projs[0]["title"], "Alpha PCB");
        assert_eq!(projs[0]["threadCount"], 2);
        assert_eq!(projs[0]["running"], 1);
        assert_eq!(projs[0]["waiting"], 1);

        let threads = summary["threads"].as_array().unwrap();
        assert_eq!(threads.len(), 2);
        let t_ask = threads.iter().find(|t| t["id"] == "t-ask").unwrap();
        assert_eq!(t_ask["state"], "asking");
        assert_eq!(t_ask["waiting"], 1);
        let t_run = threads.iter().find(|t| t["id"] == "t-run").unwrap();
        assert_eq!(t_run["state"], "working");
        assert_eq!(t_run["waiting"], 0);

        // 7. Asking explicitly for out-of-scope project returns 403.
        let (code, _, body) = http_call(port, "GET", "/api/status/v1/threads?project=p-beta", Some(&status_tok), None).await;
        assert_eq!(code, 403);
        assert_eq!(body["error"], "project_not_in_scope");

        // 8. List tokens omits secrets.
        let (code, _, listed) = http_call(port, "GET", "/api/status/tokens", Some(HUB_TOKEN), None).await;
        assert_eq!(code, 200);
        assert!(!listed.to_string().contains(&status_tok));
        assert_eq!(listed["tokens"].as_array().unwrap().len(), 1);

        // 9. Revoking the token immediately blocks subsequent reads.
        let (code, _, _) = http_call(
            port,
            "POST",
            "/api/status/tokens/revoke",
            Some(HUB_TOKEN),
            Some(&json!({"id": tok_id}).to_string()),
        )
        .await;
        assert_eq!(code, 200);
        let (code, _, _) = http_call(port, "GET", "/api/status/v1/summary", Some(&status_tok), None).await;
        assert_eq!(code, 401, "revoked token must be rejected immediately");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
