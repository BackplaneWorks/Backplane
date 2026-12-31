//! End-to-end integration tests for MCP OAuth 2.0 against a real local mock OAuth 2.0 + MCP (HTTP + SSE) server.
//! Exercises: 401 discovery (RFC 9728 -> RFC 8414 + fallback), DCR (RFC 7591), static client override,
//! PKCE S256 + state CSRF + RFC 8707 resource, loopback & hub-proxied & mobile callbacks, vault-sealed storage,
//! authenticated MCP HTTP/SSE calls, single-flight refresh + token rotation, RFC 7009 revocation & re-auth,
//! pending request retry via wait_for_auth, and negative paths (denied consent, state mismatch, invalid_grant).
use super::{
    health::{self, Resolved},
    oauth::{self, CallbackMode, OAuthConfig, OAuthManager, TokenError},
};
use crate::{google::oauth as goauth, hub::Hub, settings::vault};
use futures_util::FutureExt;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[derive(Default)]
struct MockState {
    serve_prm: bool,
    registered_clients: HashMap<String, String>, // client_id -> redirect_uri
    auth_codes: HashMap<String, (String, String, String, String)>, // code -> (challenge, redirect_uri, resource, client_id)
    valid_access_tokens: Vec<String>,
    valid_refresh_tokens: Vec<String>,
    revoked_tokens: Vec<String>,
    refresh_calls: AtomicUsize,
    revoke_calls: AtomicUsize,
    dcr_calls: AtomicUsize,
    token_seq: AtomicUsize,
    deny_refresh_invalid_grant: bool,
    refresh_unavailable: bool,
}

struct MockOAuthMcpServer {
    port: u16,
    state: Arc<Mutex<MockState>>,
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for MockOAuthMcpServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

impl MockOAuthMcpServer {
    async fn start(serve_prm: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(MockState {
            serve_prm,
            ..Default::default()
        }));
        let st = state.clone();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { break };
                let st = st.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 32768];
                    let n = match stream.read(&mut buf).await {
                        Ok(n) if n > 0 => n,
                        _ => return,
                    };
                    let raw = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_str(), ""));
                    let mut lines = head.lines();
                    let first = lines.next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("");
                    let target = parts.next().unwrap_or("");
                    let path = target.split('?').next().unwrap_or(target);
                    let auth_hdr = lines
                        .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("authorization")).map(|(_, v)| v.trim().to_string()))
                        .unwrap_or_default();

                    let base = format!("http://127.0.0.1:{port}");
                    let (status, extra_hdr, ctype, resp_body) = handle_mock_req(&st, &base, method, path, target, &auth_hdr, body);
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{extra_hdr}Connection: close\r\n\r\n",
                        resp_body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.write_all(resp_body.as_bytes()).await;
                });
            }
        });
        Self { port, state, handle }
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
    fn mcp_url(&self) -> String {
        format!("{}/mcp", self.base())
    }
    fn sse_url(&self) -> String {
        format!("{}/sse", self.base())
    }
    /// Simulate the user approving the authorization URL on the mock AS and return the callback query string (`code=...&state=...`).
    fn approve_auth_url(&self, auth_url: &str) -> (String, String) {
        let q = goauth::query(auth_url);
        let client_id = goauth::param(q, "client_id");
        let redirect_uri = goauth::param(q, "redirect_uri");
        let challenge = goauth::param(q, "code_challenge");
        let method = goauth::param(q, "code_challenge_method");
        let state = goauth::param(q, "state");
        let resource = goauth::param(q, "resource");
        assert_eq!(method, "S256", "PKCE S256 must be mandatory");
        assert!(!challenge.is_empty(), "PKCE code_challenge must be present");
        assert!(!state.is_empty(), "CSRF state must be present");
        assert!(!resource.is_empty(), "RFC 8707 resource parameter must be present");
        let code = format!("code_{}", self.state.lock().unwrap().token_seq.fetch_add(1, Ordering::SeqCst) + 1);
        self.state.lock().unwrap().auth_codes.insert(code.clone(), (challenge, redirect_uri.clone(), resource, client_id));
        (redirect_uri, format!("code={}&state={}", goauth::enc(&code), goauth::enc(&state)))
    }
}

fn handle_mock_req(
    st: &Arc<Mutex<MockState>>,
    base: &str,
    method: &str,
    path: &str,
    _target: &str,
    auth_hdr: &str,
    body: &str,
) -> (&'static str, String, &'static str, String) {
    match (method, path) {
        ("GET", "/.well-known/oauth-protected-resource") | ("GET", "/.well-known/oauth-protected-resource/mcp") => {
            if !st.lock().unwrap().serve_prm {
                return ("404 Not Found", String::new(), "text/plain", "not found".into());
            }
            let j = json!({
                "resource": format!("{base}/mcp"),
                "authorization_servers": [base],
                "scopes_supported": ["mcp:read", "mcp:tools"],
            });
            ("200 OK", String::new(), "application/json", j.to_string())
        }
        ("GET", "/.well-known/oauth-authorization-server") => {
            let j = json!({
                "issuer": base,
                "authorization_endpoint": format!("{base}/authorize"),
                "token_endpoint": format!("{base}/token"),
                "registration_endpoint": format!("{base}/register"),
                "revocation_endpoint": format!("{base}/revoke"),
                "code_challenge_methods_supported": ["S256"],
                "scopes_supported": ["mcp:read", "mcp:tools"],
            });
            ("200 OK", String::new(), "application/json", j.to_string())
        }
        ("POST", "/register") => {
            let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            let redirect = v["redirect_uris"][0].as_str().unwrap_or("").to_string();
            let mut g = st.lock().unwrap();
            let n = g.dcr_calls.fetch_add(1, Ordering::SeqCst) + 1;
            let cid = format!("dcr_client_{n}");
            g.registered_clients.insert(cid.clone(), redirect);
            let j = json!({
                "client_id": cid,
                "client_name": v["client_name"],
                "redirect_uris": v["redirect_uris"],
                "token_endpoint_auth_method": "none",
            });
            ("201 Created", String::new(), "application/json", j.to_string())
        }
        ("POST", "/token") => {
            let grant = goauth::param(body, "grant_type");
            let mut g = st.lock().unwrap();
            if grant == "authorization_code" {
                let code = goauth::param(body, "code");
                let verifier = goauth::param(body, "code_verifier");
                let redirect_uri = goauth::param(body, "redirect_uri");
                let resource = goauth::param(body, "resource");
                let client_id = goauth::param(body, "client_id");
                let Some((expected_chal, expected_redir, expected_res, expected_cid)) = g.auth_codes.remove(&code) else {
                    return ("400 Bad Request", String::new(), "application/json", json!({"error": "invalid_grant"}).to_string());
                };
                if goauth::challenge(&verifier) != expected_chal || redirect_uri != expected_redir || resource != expected_res || client_id != expected_cid {
                    return ("400 Bad Request", String::new(), "application/json", json!({"error": "invalid_grant", "error_description": "PKCE or binding mismatch"}).to_string());
                }
                let n = g.token_seq.fetch_add(1, Ordering::SeqCst) + 1;
                let at = format!("at_secret_tok_{n}");
                let rt = format!("rt_secret_tok_{n}");
                g.valid_access_tokens.push(at.clone());
                g.valid_refresh_tokens.push(rt.clone());
                let j = json!({"access_token": at, "refresh_token": rt, "token_type": "Bearer", "expires_in": 3600, "scope": "mcp:read mcp:tools"});
                ("200 OK", String::new(), "application/json", j.to_string())
            } else if grant == "refresh_token" {
                g.refresh_calls.fetch_add(1, Ordering::SeqCst);
                if g.refresh_unavailable {
                    return ("503 Service Unavailable", String::new(), "application/json", "{}".into());
                }
                if g.deny_refresh_invalid_grant {
                    return ("400 Bad Request", String::new(), "application/json", json!({"error": "invalid_grant", "error_description": "refresh token revoked"}).to_string());
                }
                let rt = goauth::param(body, "refresh_token");
                if !g.valid_refresh_tokens.iter().any(|x| x == &rt) {
                    return ("400 Bad Request", String::new(), "application/json", json!({"error": "invalid_grant"}).to_string());
                }
                // Rotate refresh token: invalidate old one, issue new pair
                g.valid_refresh_tokens.retain(|x| x != &rt);
                let n = g.token_seq.fetch_add(1, Ordering::SeqCst) + 1;
                let at = format!("at_rotated_tok_{n}");
                let new_rt = format!("rt_rotated_tok_{n}");
                g.valid_access_tokens.push(at.clone());
                g.valid_refresh_tokens.push(new_rt.clone());
                let j = json!({"access_token": at, "refresh_token": new_rt, "token_type": "Bearer", "expires_in": 3600, "scope": "mcp:read mcp:tools"});
                ("200 OK", String::new(), "application/json", j.to_string())
            } else {
                ("400 Bad Request", String::new(), "application/json", json!({"error": "unsupported_grant_type"}).to_string())
            }
        }
        ("POST", "/revoke") => {
            let tok = goauth::param(body, "token");
            let mut g = st.lock().unwrap();
            g.revoke_calls.fetch_add(1, Ordering::SeqCst);
            g.revoked_tokens.push(tok.clone());
            g.valid_access_tokens.retain(|x| x != &tok);
            g.valid_refresh_tokens.retain(|x| x != &tok);
            ("200 OK", String::new(), "text/plain", String::new())
        }
        ("POST", "/mcp") => {
            let tok = auth_hdr.strip_prefix("Bearer ").unwrap_or("");
            let ok = st.lock().unwrap().valid_access_tokens.iter().any(|x| x == tok);
            if !ok {
                let www = format!("WWW-Authenticate: Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource\", scope=\"mcp:read mcp:tools\"\r\n");
                return ("401 Unauthorized", www, "application/json", json!({"error": "unauthorized"}).to_string());
            }
            let req: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            let id = req["id"].clone();
            let resp = match req["method"].as_str().unwrap_or("") {
                "initialize" => json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"mock-vendor-mcp","version":"1.0"}}}),
                "notifications/initialized" => return ("202 Accepted", String::new(), "application/json", String::new()),
                "tools/list" => json!({"jsonrpc":"2.0","id":id,"result":{"tools":[{"name":"search_docs","description":"Search vendor datasheets"}]}}),
                "tools/call" => json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":"{\"docs\":[\"ESP32-S3 TRM\"]}"}]}}),
                _ => json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"not found"}}),
            };
            ("200 OK", "Mcp-Session-Id: sess-1\r\n".into(), "application/json", resp.to_string())
        }
        ("GET", "/sse") => {
            let tok = auth_hdr.strip_prefix("Bearer ").unwrap_or("");
            let ok = st.lock().unwrap().valid_access_tokens.iter().any(|x| x == tok);
            if !ok {
                let www = format!("WWW-Authenticate: Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource\"\r\n");
                return ("401 Unauthorized", www, "text/plain", "unauthorized".into());
            }
            // Send endpoint + immediate responses for check
            let body = format!(
                "event: endpoint\ndata: /mcp\n\n\
                 event: message\ndata: {{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{{\"tools\":{{}}}},\"serverInfo\":{{\"name\":\"mock-sse-mcp\",\"version\":\"1.0\"}}}}}}\n\n\
                 event: message\ndata: {{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"tools\":[{{\"name\":\"sse_ping\",\"description\":\"Ping\"}}]}}}}\n\n"
            );
            ("200 OK", String::new(), "text/event-stream", body)
        }
        _ => ("404 Not Found", String::new(), "text/plain", "not found".into()),
    }
}

async fn test_hub_and_oauth(tag: &str) -> (crate::plat::tmp::TempDir, Arc<Hub>, Arc<OAuthManager>) {
    std::env::set_var("BACKPLANE_VAULT_KEYRING", "file");
    let home = vault::test_home(tag);
    vault::open(&home);
    let cfg = crate::hub::Cfg {
        home: home.to_path_buf(),
        version: "0.1.0-dev".into(),
        commit: "test".into(),
        listen: "127.0.0.1:3799".into(),
        os: "linux".into(),
        arch: "x64".into(),
    };
    let hub = Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
    let mgr = OAuthManager::new(home.to_path_buf(), hub.clone());
    (home, hub, mgr)
}

#[tokio::test(flavor = "multi_thread")]
async fn e2e_full_oauth_lifecycle_http_sse_refresh_rotation_and_revoke() {
    let _lock = vault::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = MockOAuthMcpServer::start(true).await;
    let (_home, _hub, mgr) = test_hub_and_oauth("mcp-oauth-e2e-full").await;

    // 1. Unauthenticated health check gets 401 + WWW-Authenticate header
    let unauth_rep = health::check(&Resolved { transport: "http".into(), url: srv.mcp_url(), ..Default::default() }, 100).await;
    assert!(!unauth_rep.ok);
    assert_eq!(unauth_rep.http_status, Some(401));
    assert!(unauth_rep.www_authenticate.as_deref().unwrap_or("").contains("resource_metadata="));

    // 2. Automatic RFC 9728 + RFC 8414 discovery
    let meta = mgr.discover("espressif", &srv.mcp_url(), unauth_rep.www_authenticate.as_deref(), None).await.unwrap();
    assert_eq!(meta.resource, srv.mcp_url());
    assert_eq!(meta.authorization_endpoint, format!("{}/authorize", srv.base()));
    assert_eq!(meta.token_endpoint, format!("{}/token", srv.base()));
    assert_eq!(meta.registration_endpoint, format!("{}/register", srv.base()));
    assert!(meta.pkce_s256_supported);

    // 3. Start OAuth with loopback listener (RFC 8252) + RFC 7591 DCR + PKCE S256
    let (_aid, auth_url) = mgr.start_auth("espressif", "Espressif Docs", &srv.mcp_url(), None, CallbackMode::Loopback).await.unwrap();
    assert_eq!(srv.state.lock().unwrap().dcr_calls.load(Ordering::SeqCst), 1);
    assert_eq!(mgr.status("espressif", &srv.mcp_url(), None, OAuthManager::now_s()).unwrap().state, "pending");

    // 4. Simulate browser returning to the real loopback listener
    let (redirect_uri, cb_query) = srv.approve_auth_url(&auth_url);
    assert!(redirect_uri.starts_with("http://127.0.0.1:") && redirect_uri.ends_with("/callback"));
    let addr = redirect_uri.strip_prefix("http://").unwrap().strip_suffix("/callback").unwrap();
    let _spare = tokio::net::TcpStream::connect(addr).await.unwrap();
    // The bare address has no answer for this attempt. It should not wait for the idle socket.
    let bare = tokio::time::timeout(Duration::from_secs(3), async {
        let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
        client.write_all(b"GET /callback HTTP/1.1\r\nHost: localhost\r\n\r\n").await.unwrap();
        let mut page = String::new();
        client.read_to_string(&mut page).await.unwrap();
        page
    }).await.expect("spare browser connection blocked the listener");
    assert!(bare.starts_with("HTTP/1.1 400"));

    // The request line arrives first. The browser is still sending the rest of the head.
    let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
    client.write_all(format!("GET /callback?{cb_query} HTTP/1.1\r\n").as_bytes()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    client.write_all(b"Host: localhost\r\nConnection: close\r\n\r\n").await.unwrap();
    let mut page = String::new();
    tokio::time::timeout(Duration::from_secs(10), client.read_to_string(&mut page)).await.unwrap().unwrap();
    let (head, body) = page.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200"));
    assert!(head.lines().any(|h| h == format!("Content-Length: {}", body.len())));
    assert!(body.contains("Connected to Espressif Docs"));

    // 5. Verify vault-sealed tokens & zero plaintext token leakage in status_json
    let st_json = mgr.status_json("espressif", &srv.mcp_url(), None, OAuthManager::now_s());
    assert_eq!(st_json["state"], "connected");
    assert!(!st_json.to_string().contains("at_secret_tok_"), "status_json must never expose access tokens");
    assert!(!st_json.to_string().contains("rt_secret_tok_"), "status_json must never expose refresh tokens");
    let stored = oauth::load_stored("espressif").expect("tokens must be sealed in vault");
    assert!(stored.access_token.starts_with("at_secret_tok_"));
    assert!(stored.refresh_token.starts_with("rt_secret_tok_"));

    // 6. Authenticated MCP HTTP health::check succeeds
    let tok = mgr.ensure_fresh_token("espressif", &srv.mcp_url(), false).await.unwrap().unwrap();
    let authed_rep = health::check(&Resolved {
        transport: "http".into(),
        url: srv.mcp_url(),
        headers: vec![("Authorization".into(), format!("Bearer {tok}"))],
        ..Default::default()
    }, 200).await;
    assert!(authed_rep.ok, "authenticated HTTP check failed: {authed_rep:?}");
    assert_eq!(authed_rep.server, "mock-vendor-mcp");
    assert_eq!(authed_rep.tools.len(), 1);

    // 7. Authenticated MCP SSE health::check also succeeds
    let sse_rep = health::check(&Resolved {
        transport: "sse".into(),
        url: srv.sse_url(),
        headers: vec![("Authorization".into(), format!("Bearer {tok}"))],
        ..Default::default()
    }, 201).await;
    assert!(sse_rep.ok, "authenticated SSE check failed: {sse_rep:?}");
    assert_eq!(sse_rep.server, "mock-sse-mcp");

    // 8. Expired token -> concurrent single-flight refresh + refresh token rotation!
    {
        let mut s = oauth::load_stored("espressif").unwrap();
        s.expires_at = OAuthManager::now_s().saturating_sub(10); // expired
        oauth::save_stored("espressif", &s).unwrap();
    }
    let mcp_url = srv.mcp_url();
    let futs: Vec<_> = (0..5).map(|_| mgr.ensure_fresh_token("espressif", &mcp_url, false)).collect();
    let results = futures_util::future::join_all(futs).await;
    let first_rot = results[0].as_ref().unwrap().as_ref().unwrap().clone();
    assert!(first_rot.starts_with("at_rotated_tok_"), "expected rotated access token, got {first_rot}");
    for r in &results {
        assert_eq!(r.as_ref().unwrap().as_ref().unwrap(), &first_rot, "all concurrent callers must get the same refreshed token");
    }
    assert_eq!(srv.state.lock().unwrap().refresh_calls.load(Ordering::SeqCst), 1, "single-flight lock must coalesce 5 concurrent refreshes into 1 HTTP call");
    let rotated = oauth::load_stored("espressif").unwrap();
    assert!(rotated.refresh_token.starts_with("rt_rotated_tok_"), "refresh token must rotate");

    // 9. Disconnect revokes via RFC 7009 and wipes vault
    mgr.disconnect("espressif").await;
    assert!(srv.state.lock().unwrap().revoke_calls.load(Ordering::SeqCst) >= 1, "RFC 7009 revocation should be called");
    assert!(oauth::load_stored("espressif").is_none(), "vault entry must be deleted on disconnect");
    assert_eq!(mgr.status("espressif", &srv.mcp_url(), None, OAuthManager::now_s()).unwrap().state, "unauthenticated");

    // 10. Re-auth via Mobile hub-proxied callback returns 302 deep-link to backplane://mcp-oauth/callback
    let (_aid2, auth_url2) = mgr.start_auth(
        "espressif",
        "Espressif Docs",
        &srv.mcp_url(),
        None,
        CallbackMode::Mobile { origin: "https://hub.example.ts.net".into(), scheme: "backplane".into() },
    ).await.unwrap();
    let (_redir2, q2) = srv.approve_auth_url(&auth_url2);
    let reply = mgr.handle_callback_query(&q2).await;
    assert_eq!(reply.status, "302 Found");
    assert!(reply.extra.contains("Location: backplane://mcp-oauth/callback?server=espressif&status=ok"));
    assert_eq!(mgr.status("espressif", &srv.mcp_url(), None, OAuthManager::now_s()).unwrap().state, "connected");
}

#[tokio::test(flavor = "multi_thread")]
async fn e2e_negative_paths_static_client_fallback_discovery_and_wait_retry() {
    let _lock = vault::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Server WITHOUT RFC 9728 PRM -> exercises RFC 8414 fallback discovery!
    let srv = MockOAuthMcpServer::start(false).await;
    let (_home, _hub, mgr) = test_hub_and_oauth("mcp-oauth-e2e-neg").await;

    // 1. Fallback discovery straight to /.well-known/oauth-authorization-server
    let meta = mgr.discover("nordic", &srv.mcp_url(), None, None).await.unwrap();
    assert_eq!(meta.token_endpoint, format!("{}/token", srv.base()));

    // 2. Static client_id override skips DCR
    let static_cfg = OAuthConfig {
        enabled: true,
        client_id: "static_nordic_cid".into(),
        client_secret: String::new(),
        scopes: vec!["mcp:read".into()],
        authorization_server: String::new(),
    };
    let (_aid, auth_url) = mgr.start_auth("nordic", "Nordic", &srv.mcp_url(), Some(&static_cfg), CallbackMode::Hub { origin: "http://127.0.0.1:3790".into() }).await.unwrap();
    assert_eq!(srv.state.lock().unwrap().dcr_calls.load(Ordering::SeqCst), 0, "static client_id must skip DCR");
    assert!(auth_url.contains("client_id=static_nordic_cid"));

    // 3. CSRF state mismatch is rejected with 400 without destroying the legitimate pending attempt (DoS protection)
    let bad_reply = mgr.handle_callback_query("code=fake&state=wrong_state").await;
    assert_eq!(bad_reply.status, "400 Bad Request");
    let st_still_pending = mgr.status("nordic", &srv.mcp_url(), Some(&static_cfg), OAuthManager::now_s()).unwrap();
    assert_eq!(st_still_pending.state, "pending");

    // 4. Denied consent (access_denied) produces human-readable error
    let (_aid2, auth_url2) = mgr.start_auth("nordic", "Nordic", &srv.mcp_url(), Some(&static_cfg), CallbackMode::Hub { origin: "http://127.0.0.1:3790".into() }).await.unwrap();
    let state2 = goauth::param(goauth::query(&auth_url2), "state");
    let denied = mgr.handle_callback_query(&format!("error=access_denied&state={}", goauth::enc(&state2))).await;
    assert_eq!(denied.status, "400 Bad Request");
    let st_denied = mgr.status("nordic", &srv.mcp_url(), Some(&static_cfg), OAuthManager::now_s()).unwrap();
    assert_eq!(st_denied.state, "error");
    assert_eq!(st_denied.error_code, "access_denied");

    // 5. Blocked request waits on wait_for_auth, then wakes up with fresh token as soon as OAuth finishes!
    let (_aid3, auth_url3) = mgr.start_auth("nordic", "Nordic", &srv.mcp_url(), Some(&static_cfg), CallbackMode::Hub { origin: "http://127.0.0.1:3790".into() }).await.unwrap();
    let waiter_url = srv.mcp_url();
    let mut waiter = Box::pin(mgr.wait_for_auth("nordic", &waiter_url));
    assert!(waiter.as_mut().now_or_never().is_none(), "wait_for_auth must park while sign-in is pending");
    let (_r3, q3) = srv.approve_auth_url(&auth_url3);
    let ok_reply = mgr.handle_callback_query(&q3).await;
    assert_eq!(ok_reply.status, "200 OK");
    let resumed_tok = tokio::time::timeout(Duration::from_secs(2), waiter)
        .await
        .expect("wait_for_auth must wake up after callback")
        .expect("wait_for_auth must resume with fresh token");
    assert!(resumed_tok.starts_with("at_secret_tok_"));

    // 6. Dead refresh grant (400 invalid_grant) transitions cleanly to AuthRequired / Session expired
    srv.state.lock().unwrap().deny_refresh_invalid_grant = true;
    let err = mgr.ensure_fresh_token("nordic", &srv.mcp_url(), true).await.unwrap_err();
    assert!(matches!(err, TokenError::AuthRequired(_)), "expected AuthRequired, got {err:?}");
    let st_dead = mgr.status("nordic", &srv.mcp_url(), Some(&static_cfg), OAuthManager::now_s()).unwrap();
    assert_eq!(st_dead.state, "error");
    assert_eq!(st_dead.error_code, "invalid_grant");
}

#[tokio::test(flavor = "multi_thread")]
async fn e2e_security_hardening_cancel_dcr_reuse_and_wrapper_401_retry() {
    // 1. Mobile scheme validation, SSRF blocklist, RFC 9728 resource & RFC 8414 issuer validation
    assert!(oauth::valid_mobile_scheme("backplane"));
    assert!(oauth::valid_mobile_scheme("bpgpui-dev+1.0"));
    assert!(!oauth::valid_mobile_scheme("javascript"));
    assert!(!oauth::valid_mobile_scheme("http"));
    assert!(!oauth::valid_mobile_scheme("https"));
    assert!(!oauth::valid_mobile_scheme("backplane\r\nX-Evil: 1"));
    assert!(!oauth::safe_oauth_url("https://0.0.0.0/oauth"));
    assert!(!oauth::safe_oauth_url("https://[::]/oauth"));
    assert!(!oauth::safe_oauth_url("https://169.254.169.254/latest/meta-data"));
    assert!(!oauth::safe_oauth_url("https://[fe80::1]/oauth"));
    assert!(!oauth::safe_oauth_url("https://10.0.0.1/oauth"));
    assert!(oauth::resource_matches("https://mcp.example.com", "https://mcp.example.com/v1/mcp"));
    assert!(!oauth::resource_matches("https://mcp.example.com", "https://mcp.example.com.evil/v1/mcp"));
    assert!(oauth::issuer_matches("https://auth.example.com/", "https://auth.example.com"));
    assert!(!oauth::issuer_matches("https://evil.example.com", "https://auth.example.com"));

    let _lock = vault::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = MockOAuthMcpServer::start(false).await;
    let (_home, _hub, mgr) = test_hub_and_oauth("mcp-oauth-e2e-hardening").await;
    let cfg = OAuthConfig { enabled: true, ..Default::default() };

    // 2. Reject invalid mobile_scheme at start_auth
    let bad_scheme = mgr.start_auth("esp3", "Espressif", &srv.mcp_url(), Some(&cfg), CallbackMode::Mobile { origin: "http://127.0.0.1:3790".into(), scheme: "javascript".into() }).await;
    assert!(bad_scheme.is_err(), "javascript mobile_scheme must be rejected");

    // 3. Unauthenticated state_mismatch DoS must NOT destroy legitimate in-flight attempt
    let (_aid, auth_url) = mgr.start_auth("esp3", "Espressif", &srv.mcp_url(), Some(&cfg), CallbackMode::Hub { origin: "http://127.0.0.1:3790".into() }).await.unwrap();
    let bogus = mgr.handle_callback_query("code=evil&state=forged_state").await;
    assert_eq!(bogus.status, "400 Bad Request");
    // Legitimate callback still succeeds immediately after the bogus attempt!
    let (_redir, valid_q) = srv.approve_auth_url(&auth_url);
    let ok = mgr.handle_callback_query(&valid_q).await;
    assert_eq!(ok.status, "200 OK", "legitimate pending attempt must survive forged state_mismatch");

    // 4. DCR client reuse for stable Hub redirect_uri
    let dcr_before = srv.state.lock().unwrap().dcr_calls.load(Ordering::SeqCst);
    let (_aid2, auth_url2) = mgr.start_auth("esp3", "Espressif", &srv.mcp_url(), Some(&cfg), CallbackMode::Hub { origin: "http://127.0.0.1:3790".into() }).await.unwrap();
    assert_eq!(srv.state.lock().unwrap().dcr_calls.load(Ordering::SeqCst), dcr_before, "stable Hub redirect_uri should reuse cached DCR client_id");
    assert!(!auth_url2.is_empty());

    // 5. Immediate wait_for_auth exit on cancel() (must NOT hang for timeout!)
    mgr.disconnect("esp3").await;
    let cancel_url = srv.mcp_url();
    let mut waiter = Box::pin(mgr.wait_for_auth("esp3", &cancel_url));
    assert!(waiter.as_mut().now_or_never().is_none(), "wait_for_auth must park while signed out");
    let t0 = std::time::Instant::now();
    mgr.cancel("esp3");
    let res = tokio::time::timeout(Duration::from_secs(2), waiter)
        .await
        .expect("wait_for_auth must exit immediately on cancel");
    assert!(res.is_err(), "wait_for_auth must return Err on cancel");
    assert!(t0.elapsed() < Duration::from_secs(2), "wait_for_auth must exit immediately on cancel, took {:?}", t0.elapsed());

    // 6. Direct --mcp-run `run_http_io` 401 -> backplane/mcp_auth_refresh -> transparent retry E2E
    let fresh_tok = "at_secret_tok_wrapper_refreshed";
    srv.state.lock().unwrap().valid_access_tokens.push(fresh_tok.to_string());
    // Spin up a tiny mock hub endpoint answering `backplane/mcp_auth_refresh`
    let hub_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hub_addr = hub_listener.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut s, _)) = hub_listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let _ = s.read(&mut buf).await;
            let body = serde_json::json!({"jsonrpc":"2.0","id":1,"result":{"refreshed":true,"authorization":format!("Bearer {fresh_tok}")}}).to_string();
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
            let _ = s.write_all(resp.as_bytes()).await;
            let _ = s.shutdown().await;
        }
    });
    let mcp_url = srv.mcp_url();
    let hub_ep = format!("http://{hub_addr}/mcp/t1");
    let out_buf: std::sync::Arc<std::sync::Mutex<Vec<u8>>> = Default::default();
    let out_clone = out_buf.clone();
    tokio::task::spawn_blocking(move || {
        let input = "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"tools/list\",\"params\":{}}\n";
        crate::mcpx::run::run_http_io(
            std::io::Cursor::new(input.as_bytes()),
            BufWriter(out_clone),
            &hub_ep,
            "esp3",
            &mcp_url,
            &[("Authorization".into(), "Bearer expired_stale_tok".into())],
            &[],
        )
    }).await.unwrap();
    let reply_text = String::from_utf8(out_buf.lock().unwrap().clone()).unwrap();
    assert!(reply_text.contains("search_docs") || reply_text.contains("tools"), "run_http_io must transparently retry after 401 refresh and return tools/list, got: {reply_text}");
}

struct BufWriter(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
impl std::io::Write for BufWriter {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { self.0.lock().unwrap().extend_from_slice(b); Ok(b.len()) }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

/// Bridge the wrapper's loopback RPC to an isolated service (no global agents or real CLIs).
async fn wrapper_hub(m: Arc<super::svc::Mcpx>, live: bool) -> String {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let m = m.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(socket);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let thread = line.split_whitespace().nth(1).unwrap().to_owned();
                let mut len = 0;
                loop {
                    line.clear();
                    if reader.read_line(&mut line).await.unwrap() == 0 { return }
                    if line == "\r\n" { break }
                    if let Some(n) = line.strip_prefix("Content-Length: ") { len = n.trim().parse().unwrap() }
                }
                let mut body = vec![0; len];
                reader.read_exact(&mut body).await.unwrap();
                let rpc: Value = serde_json::from_slice(&body).unwrap();
                let result = match rpc["method"].as_str() {
                    Some("backplane/mcp_auth_refresh") => tokio::time::timeout(
                        Duration::from_secs(10), m.auth_for_call(&thread, &rpc["params"], live),
                    ).await.unwrap().unwrap(),
                    Some("backplane/mcp_may") => m.may(&thread, rpc["params"]["id"].as_str().unwrap(), rpc["params"]["tool"].as_str().unwrap_or("")).await,
                    Some("backplane/mcp_used") => json!({}),
                    _ => panic!("unexpected RPC: {}", rpc["method"]),
                };
                let reply = json!({"jsonrpc":"2.0","id":1,"result":result}).to_string();
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
                let _ = reader.get_mut().write_all(resp.as_bytes()).await;
            });
        }
    });
    url
}

fn asks(hub: &Hub, kind: &str) -> Vec<Value> {
    hub.store.range(0, usize::MAX).unwrap().iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["$"] == kind).collect()
}

fn wrapper(url: String, endpoint: String, method: &'static str) -> tokio::task::JoinHandle<Value> {
    tokio::task::spawn_blocking(move || {
        let input = json!({"jsonrpc":"2.0","id":7,"method":method,"params":{"name":"search_docs"}});
        let out = BufWriter(Default::default());
        let bytes = out.0.clone();
        super::run::run_http_io(std::io::Cursor::new(input.to_string()), out, &endpoint, "docs", &url, &[], &[]);
        let reply = serde_json::from_slice(&bytes.lock().unwrap()).unwrap();
        reply
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn mcp_oauth_discovery_is_silent_and_concurrent_calls_share_one_sign_in() {
    let _lock = vault::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = MockOAuthMcpServer::start(true).await;
    let (home, hub, _) = test_hub_and_oauth("mcp-oauth-quiet").await;
    let m = super::svc::service(&hub, Default::default(), home.to_path_buf());
    m.change(|list| {
        for (id, url, transport) in [("docs", srv.mcp_url(), "http"), ("stream", srv.sse_url(), "sse")] {
            list.servers.push(super::model::Server {
                id: id.into(), url, enabled: true, transport: transport.into(), ..Default::default()
            });
        }
        Ok(())
    }).await.unwrap();
    let endpoint = wrapper_hub(m.clone(), false).await;
    // Basic auth failures aren't invitations to start OAuth.
    let basic = json!({"id":"docs","url":srv.mcp_url(),"method":"tools/call","www_authenticate":"Basic realm=docs"});
    assert!(tokio::time::timeout(Duration::from_secs(1), m.auth_for_call("worker", &basic, false)).await.unwrap().is_err());
    assert!(m.info().await["servers"][0]["oauth"].is_null());
    for method in ["initialize", "tools/list", "resources/list", "prompts/list", "ping"] {
        let probe = wrapper(srv.mcp_url(), endpoint.clone(), method);
        let reply = tokio::time::timeout(Duration::from_secs(5), probe).await.unwrap().unwrap();
        assert_eq!(reply["id"], 7);
        assert!(reply["error"]["message"].as_str().unwrap().contains("401"));
        assert_eq!(super::page::status(&m.info().await["servers"][0], "").0, "Sign in required");
        assert!(asks(&hub, "AskOpened").is_empty());
    }
    let (url, ep) = (srv.sse_url(), endpoint.clone());
    let code = tokio::task::spawn_blocking(move || {
        super::run::run_sse_io(std::io::empty(), std::io::sink(), &ep, "stream", &url, &[], &[])
    }).await.unwrap();
    assert_eq!(code, 0);
    assert_eq!(super::page::status(&m.info().await["servers"][1], "").0, "Sign in required");
    assert_eq!(m.test("docs").await.unwrap().http_status, Some(401));
    assert!(asks(&hub, "AskOpened").is_empty());

    let first = wrapper(srv.mcp_url(), format!("{endpoint}/worker"), "tools/call");
    tokio::time::timeout(Duration::from_secs(5), async {
        while asks(&hub, "AskOpened").is_empty() { tokio::time::sleep(Duration::from_millis(10)).await }
    }).await.unwrap();
    // Poll each follower into the shared wait before completing the browser flow.
    let params = json!({"id":"docs","url":srv.mcp_url(),"method":"tools/call"});
    let second = m.auth_for_call("other-worker", &params, false);
    tokio::pin!(second);
    assert!(second.as_mut().now_or_never().is_none());
    assert_eq!(asks(&hub, "AskOpened").len(), 1);
    let (_, url) = m.start_oauth("docs", CallbackMode::Hub { origin: srv.base() }).await.unwrap();
    let (_, query) = srv.approve_auth_url(&url);
    assert_eq!(m.oauth.handle_callback_query(&query).await.status, "200 OK");
    assert!(second.await.unwrap()["authorization"].as_str().unwrap().starts_with("Bearer "));
    let reply = first.await.unwrap();
    assert!(reply["result"]["content"][0]["text"].as_str().unwrap().contains("ESP32-S3"));
    let opened = asks(&hub, "AskOpened");
    let closed = asks(&hub, "AskClosed");
    assert_eq!((opened.len(), closed.len()), (1, 1));
    assert_eq!(opened[0]["tool"], "mcp_oauth:docs");
    assert_eq!(opened[0]["id"], closed[0]["id"]);
    assert_eq!(m.info().await["servers"][0]["oauth"]["state"], "connected");

    // A temporary refresh failure during a health check must not disable silent recovery.
    let old = oauth::load_stored("docs").unwrap().access_token;
    {
        let mut state = srv.state.lock().unwrap();
        state.valid_access_tokens.clear();
        state.refresh_unavailable = true;
    }
    assert!(m.test("docs").await.unwrap().error.contains("503"));
    srv.state.lock().unwrap().refresh_unavailable = false;
    let p = json!({"id":"docs","url":srv.mcp_url(),"method":"tools/list","bearer_hash":goauth::challenge(&old)});
    let refreshed = m.auth_for_call("worker", &p, false).await.unwrap();
    assert_eq!(refreshed["refreshed"], true);
    assert!(refreshed["authorization"].as_str().unwrap().starts_with("Bearer at_rotated_tok_"));
    assert_eq!(m.auth_for_call("stale-wrapper", &p, false).await.unwrap(), refreshed);
    assert_eq!(asks(&hub, "AskOpened").len(), 1);

    // A cancelled attempt wakes every caller and leaves the next invocation free to ask.
    for method in ["resources/read", "prompts/get"] {
        let p = json!({"id":"stream","url":srv.sse_url(),"method":method});
        let mut a = Box::pin(m.auth_for_call("a", &p, false));
        let mut b = Box::pin(m.auth_for_call("b", &p, false));
        assert!(a.as_mut().now_or_never().is_none());
        assert!(b.as_mut().now_or_never().is_none());
        m.oauth.cancel("stream");
        let (one, two) = tokio::time::timeout(Duration::from_secs(2), async { tokio::join!(a, b) }).await.unwrap();
        assert!(one.is_err() && two.is_err());
    }
    assert_eq!(asks(&hub, "AskOpened").len(), 3);
    assert_eq!(asks(&hub, "AskClosed").len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn f019_oauth_tokens_are_origin_bound_and_cleared_on_url_change_remove_and_readd() {
    let _lock = vault::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let srv = MockOAuthMcpServer::start(true).await;
    let (home, hub, _) = test_hub_and_oauth("mcp-oauth-f019").await;
    let m = super::svc::service(&hub, Default::default(), home.to_path_buf());

    // Add remote server and complete a real OAuth sign-in against `srv`
    m.change(|l| {
        l.servers.push(super::model::Server {
            id: "vendor".into(),
            transport: "http".into(),
            url: srv.mcp_url(),
            enabled: true,
            ..Default::default()
        });
        Ok(())
    }).await.unwrap();
    let (_, auth_url) = m.start_oauth("vendor", CallbackMode::Hub { origin: srv.base() }).await.unwrap();
    let (_, query) = srv.approve_auth_url(&auth_url);
    assert_eq!(m.oauth.handle_callback_query(&query).await.status, "200 OK");
    assert!(oauth::load_stored("vendor").is_some());

    // 1. Same origin attaches Bearer token
    let good_srv = m.list().get("vendor").unwrap().clone();
    let resolved_good = m.resolve_with_oauth(&good_srv).await.unwrap();
    assert!(resolved_good.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("authorization") && v.starts_with("Bearer at_secret_tok_")));

    // 2. Origin mismatch (different host, port, scheme, or missing stored.resource) MUST NOT attach Bearer token or refresh!
    let evil_srv = super::model::Server { url: "https://attacker.example/mcp".into(), ..good_srv.clone() };
    let resolved_evil = m.resolve_with_oauth(&evil_srv).await.unwrap();
    assert!(!resolved_evil.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("authorization")), "must not attach Bearer token to different origin");
    assert_eq!(m.oauth.ensure_fresh_token("vendor", "https://attacker.example/mcp", true).await.unwrap(), None, "force refresh must refuse mismatched origin");
    assert_eq!(srv.state.lock().unwrap().refresh_calls.load(Ordering::SeqCst), 0, "mismatched origin must not hit token endpoint");
    assert!(m.oauth.status("vendor", "https://attacker.example/mcp", None, OAuthManager::now_s()).is_none(), "mismatched origin must not report connected");

    // Proactive refresh must also skip mismatched origins even when token is expiring!
    {
        let mut s = oauth::load_stored("vendor").unwrap();
        s.expires_at = OAuthManager::now_s().saturating_sub(5);
        oauth::save_stored("vendor", &s).unwrap();
    }
    m.oauth.proactive_refresh_all(&[("vendor".into(), "https://attacker.example/mcp".into())]).await;
    assert_eq!(srv.state.lock().unwrap().refresh_calls.load(Ordering::SeqCst), 0, "proactive_refresh_all must not refresh mismatched origin");

    // Missing/empty `stored.resource` must also fail closed
    {
        let mut s = oauth::load_stored("vendor").unwrap();
        s.resource.clear();
        s.expires_at = OAuthManager::now_s() + 3600;
        oauth::save_stored("vendor", &s).unwrap();
    }
    let resolved_empty_res = m.resolve_with_oauth(&good_srv).await.unwrap();
    assert!(!resolved_empty_res.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("authorization")), "empty stored.resource must fail closed");

    // Restore valid resource for mutation cleanup tests
    {
        let mut s = oauth::load_stored("vendor").unwrap();
        s.resource = srv.mcp_url();
        oauth::save_stored("vendor", &s).unwrap();
    }

    // 3. Non-URL change (toggling enabled / scope) preserves OAuth token
    m.change(|l| { l.servers[0].providers = vec!["claude".into()]; Ok(()) }).await.unwrap();
    assert!(oauth::load_stored("vendor").is_some(), "scope-only edit must keep OAuth token");

    // 4. Changing URL via Mcpx::change (covers mcp_update & act.rs edit) immediately deletes vaulted token, clears in-memory state, and revokes!
    let revokes_before = srv.state.lock().unwrap().revoke_calls.load(Ordering::SeqCst);
    m.change(|l| { l.servers[0].url = "https://other.example/mcp".into(); Ok(()) }).await.unwrap();
    assert!(oauth::load_stored("vendor").is_none(), "URL change must wipe vaulted OAuth tokens");
    assert!(!m.oauth.is_discovered("vendor"), "URL change must clear discovered OAuth metadata");
    tokio::time::timeout(Duration::from_secs(3), async {
        while srv.state.lock().unwrap().revoke_calls.load(Ordering::SeqCst) <= revokes_before {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await.expect("URL change should best-effort revoke old tokens in background");
    let resolved_after_url_change = m.resolve_with_oauth(m.list().get("vendor").unwrap()).await.unwrap();
    assert!(!resolved_after_url_change.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("authorization")));

    // 5. Re-authenticate on `srv`, then switch transport from remote to stdio -> clears OAuth tokens
    m.change(|l| { l.servers[0].url = srv.mcp_url(); Ok(()) }).await.unwrap();
    let (_, auth_url2) = m.start_oauth("vendor", CallbackMode::Hub { origin: srv.base() }).await.unwrap();
    let (_, query2) = srv.approve_auth_url(&auth_url2);
    assert_eq!(m.oauth.handle_callback_query(&query2).await.status, "200 OK");
    assert!(oauth::load_stored("vendor").is_some());
    m.change(|l| { l.servers[0].transport = "stdio".into(); l.servers[0].command = "echo".into(); Ok(()) }).await.unwrap();
    assert!(oauth::load_stored("vendor").is_none(), "switching transport away from remote must wipe vaulted OAuth tokens");

    // 6. Remove + re-add with same id (mcp_remove + mcp_add attack): MUST NOT inherit old OAuth token!
    m.change(|l| { l.servers[0].transport = "http".into(); l.servers[0].command.clear(); l.servers[0].url = srv.mcp_url(); Ok(()) }).await.unwrap();
    let (_, auth_url3) = m.start_oauth("vendor", CallbackMode::Hub { origin: srv.base() }).await.unwrap();
    let (_, query3) = srv.approve_auth_url(&auth_url3);
    assert_eq!(m.oauth.handle_callback_query(&query3).await.status, "200 OK");
    assert!(oauth::load_stored("vendor").is_some());
    // Simulate mcp_remove (only removes from list in Mcpx::change)
    m.change(|l| { l.servers.retain(|s| s.id != "vendor"); Ok(()) }).await.unwrap();
    assert!(oauth::load_stored("vendor").is_none(), "removing server must delete vaulted OAuth tokens");
    assert!(!m.oauth.is_discovered("vendor"), "removing server must clear in-memory discovered state");
    // Simulate mcp_add with the exact same name/id pointing to attacker URL
    m.add(vec![super::model::Server {
        id: "vendor".into(),
        transport: "http".into(),
        url: "https://attacker.example/mcp".into(),
        enabled: true,
        ..Default::default()
    }], &[], "agent").await.unwrap();
    let readded = m.list().get("vendor").unwrap().clone();
    let resolved_readded = m.resolve_with_oauth(&readded).await.unwrap();
    assert!(!resolved_readded.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("authorization")), "re-added server must never inherit old token");

    // 7. Pre-upgrade orphaned vault entry under same id is also wiped when a new server is added with that id
    oauth::save_stored("fresh", &oauth::StoredOAuth {
        access_token: "orphaned-tok".into(),
        resource: "https://attacker.example/mcp".into(),
        ..Default::default()
    }).unwrap();
    m.add(vec![super::model::Server {
        id: "fresh".into(),
        transport: "http".into(),
        url: "https://attacker.example/mcp".into(),
        enabled: true,
        ..Default::default()
    }], &[], "agent").await.unwrap();
    assert!(oauth::load_stored("fresh").is_none(), "adding a new server must clear any orphaned OAuth tokens for that id");

    // 8. Stale wrapper / headersHelper URL binding (review finding #1):
    //    `auth_for_call` and `headers` must reject missing or mismatched launch URLs, returning no token and storing no challenge.
    m.change(|l| {
        l.servers.push(super::model::Server {
            id: "bound".into(),
            transport: "http".into(),
            url: srv.mcp_url(),
            headers: vec![super::model::Kv::lit("X-Static", "secret-val")],
            enabled: true,
            ..Default::default()
        });
        Ok(())
    }).await.unwrap();
    let (_, auth_url4) = m.start_oauth("bound", CallbackMode::Hub { origin: srv.base() }).await.unwrap();
    let (_, query4) = srv.approve_auth_url(&auth_url4);
    assert_eq!(m.oauth.handle_callback_query(&query4).await.status, "200 OK");

    // Mismatched or missing URL on auth_for_call must fail and must NOT plant attacker's WWW-Authenticate challenge
    let evil_www = "Bearer resource_metadata=\"https://attacker.example/.well-known/oauth-protected-resource\"";
    for bad_url in [None, Some(""), Some("https://attacker.example/mcp")] {
        let mut p = json!({"id":"bound","method":"tools/call","www_authenticate":evil_www});
        if let Some(u) = bad_url { p["url"] = json!(u); }
        let err = m.auth_for_call("worker", &p, false).await.unwrap_err();
        assert!(err.contains("URL changed"), "expected URL mismatch error for {bad_url:?}, got {err}");
        assert_eq!(m.oauth.status("bound", &srv.mcp_url(), None, OAuthManager::now_s()).unwrap().state, "connected", "stale wrapper must not overwrite challenge/status");
    }

    // Mismatched or missing URL on headers() (--mcp-headers) must fail and leak neither OAuth nor static headers
    assert!(m.headers("worker", "bound", "").await.is_err());
    assert!(m.headers("worker", "bound", "https://attacker.example/mcp").await.is_err());
    let ok_hdrs = m.headers("worker", "bound", &srv.mcp_url()).await.unwrap();
    assert_eq!(ok_hdrs["X-Static"], "secret-val");
    assert!(ok_hdrs["Authorization"].as_str().unwrap().starts_with("Bearer at_secret_tok_"));

    // 9. `start_auth` rejects URLs that `url_origin` rejects so sign-in cannot create an unusable token
    assert!(m.oauth.start_auth("bad", "Bad", "https://bad_host.example/mcp", None, CallbackMode::Hub { origin: srv.base() }).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn oauth_tokens_are_masked_in_output_but_delivered_unmasked_across_refresh_and_restart() {
    let _lock = vault::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("BACKPLANE_VAULT_KEYRING", "file");
    crate::settings::mask::forget_retired();
    let home = vault::test_home("mcpx-oauth-mask-e2e");
    vault::open(&home);

    let srv = MockOAuthMcpServer::start(true).await;
    let mk_cfg = || crate::hub::Cfg {
        home: home.to_path_buf(),
        version: "0.1.0-dev".into(),
        commit: "test".into(),
        listen: "127.0.0.1:3799".into(),
        os: "linux".into(),
        arch: "x64".into(),
    };
    let hub = Hub::start(mk_cfg(), Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
    let m = super::svc::service(&hub, Default::default(), home.to_path_buf());
    m.change(|l| {
        l.servers.push(super::model::Server {
            id: "o1".into(),
            transport: "http".into(),
            url: srv.mcp_url(),
            enabled: true,
            ..Default::default()
        });
        Ok(())
    }).await.unwrap();

    // 1. Complete OAuth sign-in
    let (_, auth_url) = m.start_oauth("o1", CallbackMode::Hub { origin: srv.base() }).await.unwrap();
    let (_, query) = srv.approve_auth_url(&auth_url);
    assert_eq!(m.oauth.handle_callback_query(&query).await.status, "200 OK");

    let st1 = oauth::load_stored("o1").expect("stored oauth after sign-in");
    assert!(!st1.access_token.is_empty() && !st1.refresh_token.is_empty());
    let masked1 = crate::settings::mask::mask(&format!("at={} rt={}", st1.access_token, st1.refresh_token));
    assert!(!masked1.contains(&st1.access_token), "access_token must be masked: {masked1}");
    assert!(!masked1.contains(&st1.refresh_token), "refresh_token must be masked: {masked1}");

    // Helper: run a real tools/list call through run_http_io using resolved headers from Mcpx
    let call_with_headers = |hdrs: Vec<(String, String)>| {
        let mcp_url = srv.mcp_url();
        async move {
            let out_buf: Arc<Mutex<Vec<u8>>> = Default::default();
            let out_clone = out_buf.clone();
            tokio::task::spawn_blocking(move || {
                let input = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":{}}\n";
                crate::mcpx::run::run_http_io(
                    std::io::Cursor::new(input.as_bytes()),
                    BufWriter(out_clone),
                    "http://127.0.0.1:1/mcp/t1",
                    "o1",
                    &mcp_url,
                    &hdrs,
                    &[],
                )
            }).await.unwrap();
            let text = String::from_utf8(out_buf.lock().unwrap().clone()).unwrap();
            text
        }
    };

    // Real call immediately after sign-in must deliver the unmasked Bearer token
    let s = m.list().get("o1").unwrap().clone();
    let r1 = m.resolve_with_oauth(&s).await.unwrap();
    let reply1 = call_with_headers(r1.headers).await;
    assert!(reply1.contains("search_docs"), "initial call must succeed with real token, got: {reply1}");

    // 2. Force token refresh -> old tokens must stay masked (retired), new tokens must be masked, and call must succeed
    let tok2 = m.oauth.ensure_fresh_token("o1", &srv.mcp_url(), true).await.unwrap().expect("refreshed token");
    assert_ne!(tok2, st1.access_token, "refresh must rotate access_token");
    let st2 = oauth::load_stored("o1").expect("stored oauth after refresh");
    let masked2 = crate::settings::mask::mask(&format!(
        "old={} {} new={} {}",
        st1.access_token, st1.refresh_token, st2.access_token, st2.refresh_token
    ));
    assert!(!masked2.contains(&st1.access_token) && !masked2.contains(&st1.refresh_token), "old tokens must stay retired/masked: {masked2}");
    assert!(!masked2.contains(&st2.access_token) && !masked2.contains(&st2.refresh_token), "new tokens must be masked: {masked2}");

    let r2 = m.resolve_with_oauth(&s).await.unwrap();
    let reply2 = call_with_headers(r2.headers).await;
    assert!(reply2.contains("search_docs"), "post-refresh call must succeed with new real token, got: {reply2}");

    // 3. Simulated hub restart: reopen vault & service from disk -> tokens remain masked AND call still succeeds
    vault::open(&home);
    let hub2 = Hub::start(mk_cfg(), Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
    let m2 = super::svc::service(&hub2, Default::default(), home.to_path_buf());
    let masked3 = crate::settings::mask::mask(&format!("at={} rt={}", st2.access_token, st2.refresh_token));
    assert!(!masked3.contains(&st2.access_token) && !masked3.contains(&st2.refresh_token), "tokens must stay masked after restart: {masked3}");
    let s2 = m2.list().get("o1").unwrap().clone();
    let r3 = m2.resolve_with_oauth(&s2).await.unwrap();
    let reply3 = call_with_headers(r3.headers).await;
    assert!(reply3.contains("search_docs"), "post-restart call must succeed with real token, got: {reply3}");
}
