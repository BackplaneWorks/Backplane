//! `backplane cloud ...`, the program itself, against a stand-in for Backplane's cloud service on loopback: the control plane's HTTP routes
//! as the real server spells them (paths, JSON field names, bearer and PKCE rules), its desktop WebSocket and its mTLS relay listener. The
//! stand-in asserts what the real server requires of a client, so a request this program stops sending as the server expects fails here.
//! Nothing leaves this machine and no browser opens (`--no-browser`).
use axum::extract::ws::{Message as AxMsg, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

const BIN: &str = env!("CARGO_BIN_EXE_backplane");
const TOKEN: &str = "bpe_u_test_0123456789abcdef";
const VM: &str = "6f0c2a52-58a5-4b7b-9a51-2f6d9a3f1f10";
const MACHINE: &str = "0b9d7f3e-1c2a-4e5f-8a6b-7c8d9e0f1a2b";
const IDP: &str = "3d1f0a7c-9b8e-4c6d-a5f4-e3d2c1b0a998";

type Tx = mpsc::UnboundedSender<Vec<u8>>;

#[derive(Default)]
struct Seen {
    challenge: String,
    device_name: String,
    revoked: bool,
    link_bodies: Vec<Value>,
    unlink_bodies: Vec<Value>,
    link_status: u16,
    desktop_dials: Vec<String>,
    pairing_check: Option<Value>,
    user_agents: Vec<String>,
}

#[derive(Clone)]
struct Cloud {
    seen: Arc<Mutex<Seen>>,
    to_desktop: Arc<Mutex<Option<Tx>>>,
    to_machine: Arc<Mutex<Option<Tx>>>,
    ca: Arc<(rcgen::Certificate, rcgen::KeyPair)>,
    relay_port: u16,
}

fn bearer_ok(h: &HeaderMap) -> bool {
    h.get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {TOKEN}"))
}
fn no() -> Response {
    (StatusCode::UNAUTHORIZED, Json(json!({"error": {"code": "unauthorized"}}))).into_response()
}

async fn signup_config() -> Json<Value> {
    Json(json!({"enabled": true, "providers": ["google", "github"]}))
}
async fn providers(Query(q): Query<HashMap<String, String>>) -> Json<Value> {
    Json(if q.get("org").map(String::as_str) == Some("acme") { json!([{"id": IDP, "provider": "oidc", "displayName": "Acme SSO"}]) } else { json!([]) })
}
async fn desktop_token(State(c): State<Cloud>, h: HeaderMap, Json(b): Json<Value>) -> Response {
    let mut s = c.seen.lock().unwrap();
    s.user_agents.push(h.get("user-agent").and_then(|v| v.to_str().ok()).unwrap_or("").to_string());
    let verifier = b["codeVerifier"].as_str().unwrap_or("");
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    if b["code"] != "one-time-code" || challenge != s.challenge || verifier.len() < 43 {
        return no();
    }
    s.device_name = b["deviceName"].as_str().unwrap_or("").to_string();
    Json(json!({"token": TOKEN})).into_response()
}
async fn me(State(c): State<Cloud>, h: HeaderMap) -> Response {
    if !bearer_ok(&h) || c.seen.lock().unwrap().revoked {
        return no();
    }
    Json(json!({"userId": "u1", "email": "person@example.com", "tenantName": "Acme", "role": "member"})).into_response()
}
async fn vms(State(c): State<Cloud>, h: HeaderMap) -> Response {
    if !bearer_ok(&h) || c.seen.lock().unwrap().revoked {
        return no();
    }
    Json(json!([
        {"id": VM, "name": "work", "kind": "cloud", "managed": true, "state": "running", "tunnelState": "connected_mtls", "assignedUserId": "u1"},
        {"id": MACHINE, "name": "Desk", "kind": "desktop", "managed": false, "state": "running", "tunnelState": "connected_mtls", "assignedUserId": "u1"},
        {"id": "11111111-2222-4333-8444-555555555555", "name": "old", "kind": "cloud", "state": "terminated", "tunnelState": "offline", "assignedUserId": "u1"},
    ]))
    .into_response()
}
async fn logout(State(c): State<Cloud>, h: HeaderMap) -> Response {
    if !bearer_ok(&h) {
        return no();
    }
    c.seen.lock().unwrap().revoked = true;
    StatusCode::NO_CONTENT.into_response()
}
async fn link(State(c): State<Cloud>, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if !bearer_ok(&h) {
        return no();
    }
    let status = {
        let mut s = c.seen.lock().unwrap();
        s.link_bodies.push(b.clone());
        s.link_status
    };
    if status == 404 {
        return StatusCode::NOT_FOUND.into_response();
    }
    if status == 409 {
        return (StatusCode::CONFLICT, Json(json!({"error": {"reason": "unlinked", "message": "This desktop hub was unlinked in the portal"}}))).into_response();
    }
    let csr = b["csrPem"].as_str().unwrap_or("");
    let device = b["deviceId"].as_str().unwrap_or("");
    assert!((16..=64).contains(&device.len()), "deviceId {device:?}");
    let Ok(req) = rcgen::CertificateSigningRequestParams::from_pem(csr) else { return StatusCode::BAD_REQUEST.into_response() };
    let cert = req.signed_by(&c.ca.0, &c.ca.1).unwrap();
    Json(json!({
        "machine": {"id": MACHINE, "name": b["name"]},
        "certPem": cert.pem(),
        "caCertPem": c.ca.0.pem(),
        "expiresAt": "2099-01-01T00:00:00Z",
        "relayUrl": format!("wss://localhost:{}/v1/relay/{}/connect", c.relay_port, ["bo", "at"].concat()),
    }))
    .into_response()
}
async fn unlink(State(c): State<Cloud>, AxPath(id): AxPath<String>, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if !bearer_ok(&h) || id != MACHINE {
        return no();
    }
    c.seen.lock().unwrap().unlink_bodies.push(b);
    Json(json!({"ok": true})).into_response()
}
async fn pairing_start(h: HeaderMap) -> Response {
    if !bearer_ok(&h) {
        return no();
    }
    Json(json!({"id": "x1"})).into_response()
}
async fn pairing_state(Query(q): Query<HashMap<String, String>>, h: HeaderMap) -> Response {
    if !bearer_ok(&h) || q.get("id").map(String::as_str) != Some("x1") {
        return no();
    }
    Json(json!({"state": "code", "code": "UPY33MC2"})).into_response()
}
async fn pairing_check(State(c): State<Cloud>, h: HeaderMap, Json(b): Json<Value>) -> Response {
    if !bearer_ok(&h) {
        return no();
    }
    c.seen.lock().unwrap().pairing_check = Some(b);
    Json(json!({})).into_response()
}

/// One end of the relay: what it receives goes to the other end as it came.
async fn pipe(mine: &Mutex<Option<Tx>>, other: &Mutex<Option<Tx>>, mut send: impl FnMut(Vec<u8>) -> futures::future::BoxFuture<'static, bool>, mut recv: mpsc::UnboundedReceiver<Option<Vec<u8>>>) {
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    *mine.lock().unwrap() = Some(tx);
    loop {
        tokio::select! {
            out = rx.recv() => { let Some(b) = out else { break }; if !send(b).await { break } }
            inc = recv.recv() => match inc {
                Some(Some(b)) => { let to = other.lock().unwrap().clone(); if let Some(to) = to { let _ = to.send(b); } }
                _ => break,
            },
        }
    }
    *mine.lock().unwrap() = None;
}

async fn desktop_connect(State(c): State<Cloud>, AxPath(vm): AxPath<String>, Query(q): Query<HashMap<String, String>>, h: HeaderMap, ws: WebSocketUpgrade) -> Response {
    if !bearer_ok(&h) {
        return no();
    }
    if vm != VM {
        return StatusCode::NOT_FOUND.into_response();
    }
    c.seen.lock().unwrap().desktop_dials.push(q.get("wake").cloned().unwrap_or_default());
    ws.max_message_size(2 * 1024 * 1024).on_upgrade(move |sock: WebSocket| async move {
        let (tx, mut rx) = sock.split();
        let (itx, irx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(Ok(m)) = rx.next().await {
                match m {
                    AxMsg::Binary(b) => { let _ = itx.send(Some(b.to_vec())); }
                    AxMsg::Close(_) => break,
                    _ => {}
                }
            }
            let _ = itx.send(None);
        });
        let tx = Arc::new(tokio::sync::Mutex::new(tx));
        pipe(&c.to_desktop, &c.to_machine, move |b| { let tx = tx.clone(); Box::pin(async move { tx.lock().await.send(AxMsg::Binary(b.into())).await.is_ok() }) }, irx).await;
    })
}

/// The relay's listener for hubs: TLS 1.3, a client certificate the test CA signed, then a WebSocket.
async fn relay_listener(c: Cloud, listener: TcpListener) {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    roots.add(c.ca.0.der().clone()).unwrap();
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone()).build().unwrap();
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap().signed_by(&key, &c.ca.0, &c.ca.1).unwrap();
    let cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![cert.der().clone()], rustls_pki_types::PrivateKeyDer::try_from(key.serialize_der()).unwrap())
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
    loop {
        let Ok((tcp, _)) = listener.accept().await else { break };
        let (acceptor, c) = (acceptor.clone(), c.clone());
        tokio::spawn(async move {
            let Ok(tls) = acceptor.accept(tcp).await else { return };
            let Ok(ws) = tokio_tungstenite::accept_async(tls).await else { return };
            let (tx, mut rx) = ws.split();
            let (itx, irx) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                while let Some(Ok(m)) = rx.next().await {
                    match m {
                        tokio_tungstenite::tungstenite::Message::Binary(b) => { let _ = itx.send(Some(b.to_vec())); }
                        tokio_tungstenite::tungstenite::Message::Close(_) => break,
                        _ => {}
                    }
                }
                let _ = itx.send(None);
            });
            let tx = Arc::new(tokio::sync::Mutex::new(tx));
            pipe(&c.to_machine, &c.to_desktop, move |b| { let tx = tx.clone(); Box::pin(async move { tx.lock().await.send(tokio_tungstenite::tungstenite::Message::Binary(b.into())).await.is_ok() }) }, irx).await;
        });
    }
}

/// The stand-in: (its address, what it saw).
async fn cloud() -> (String, Cloud) {
    let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    p.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign, rcgen::KeyUsagePurpose::DigitalSignature];
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let ca = p.self_signed(&ca_key).unwrap();
    let relay = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let c = Cloud { seen: Arc::default(), to_desktop: Arc::default(), to_machine: Arc::default(), ca: Arc::new((ca, ca_key)), relay_port: relay.local_addr().unwrap().port() };
    c.seen.lock().unwrap().link_status = 200;
    tokio::spawn(relay_listener(c.clone(), relay));
    let app = Router::new()
        .route("/v1/signup/config", get(signup_config))
        .route("/v1/auth/providers", get(providers))
        .route("/v1/auth/desktop/token", post(desktop_token))
        .route("/v1/me", get(me))
        .route("/v1/vms", get(vms))
        .route("/v1/auth/logout", post(logout))
        .route("/v1/machines/desktop/link", post(link))
        .route("/v1/machines/desktop/{id}/unlink", post(unlink))
        .route("/v1/vms/{id}/pairing", post(pairing_start).get(pairing_state))
        .route("/v1/vms/{id}/pairing/check", axum::routing::put(pairing_check))
        .route("/v1/relay/desktop/connect/{vm}", get(desktop_connect))
        .with_state(c.clone());
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (url, c)
}

/// A hub on loopback: the two paths a peer may ask without a signature.
async fn hub(says: &'static str) -> String {
    let app = Router::new().route("/hello", get(move || async move { says })).route("/healthz", get(|| async { "ok" }));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    url
}

struct Home(PathBuf);
impl Home {
    fn new(tag: &str) -> Self {
        let base = std::env::var_os("BP_TMP").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let d = base.join(format!("bp-cloud-cli-{tag}-{}-{:x}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&d).unwrap();
        Home(d)
    }
    fn secret(&self) -> PathBuf {
        self.0.join("secrets").join("enterprise.json")
    }
    fn sign_in(&self, url: &str) {
        std::fs::create_dir_all(self.0.join("secrets")).unwrap();
        std::fs::write(self.secret(), json!({"url": url, "token": TOKEN, "org_slug": "acme"}).to_string()).unwrap();
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn cmd(home: &Path, args: &[&str]) -> tokio::process::Command {
    let mut c = tokio::process::Command::new(BIN);
    c.arg("cloud").args(args).arg("--home").arg(home).env_remove("BACKPLANE_HOME").env_remove("BP_HUB_TOKEN_FILE").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    c
}

/// Run to the end: (exit code, stdout, stderr).
async fn run(home: &Path, args: &[&str]) -> (i32, String, String) {
    let out = tokio::time::timeout(Duration::from_secs(60), cmd(home, args).output()).await.expect("the command ended").unwrap();
    (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// Nothing a person reads carries the sign-in, the old program's name or the cloud machines' internal name.
fn clean(what: &str, text: &str) {
    let low = text.to_ascii_lowercase();
    assert!(!text.contains(TOKEN), "{what} shows the sign-in: {text}");
    assert!(!low.contains(&["bo", "at"].concat()), "{what}: {text}");
    assert!(!low.contains(&["bp-ent", "-relay"].concat()), "{what}: {text}");
}

async fn get_until(url: &str, want: &str) -> String {
    let http = reqwest::Client::builder().timeout(Duration::from_secs(5)).build().unwrap();
    let mut last = String::new();
    for _ in 0..150 {
        match http.get(url).send().await {
            Ok(r) => {
                last = format!("{} {}", r.status().as_u16(), r.text().await.unwrap_or_default());
                if last.contains(want) {
                    return last;
                }
            }
            Err(e) => last = e.to_string(),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{url} never answered {want:?}; last: {last}");
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

#[tokio::test(flavor = "multi_thread")]
async fn login_status_logout_against_the_control_planes_routes() {
    let (url, c) = cloud().await;
    let home = Home::new("login");

    // single sign-on: the workspace's one provider is looked up, and the link is the server's oauth start
    let mut sso = cmd(&home.0, &["login", "--url", &url, "--org", "acme", "--no-browser"]).spawn().unwrap();
    let mut lines = BufReader::new(sso.stderr.take().unwrap()).lines();
    let sso_link = loop {
        let l = tokio::time::timeout(Duration::from_secs(20), lines.next_line()).await.unwrap().unwrap().expect("a sign-in link");
        if l.trim().starts_with("http") {
            break l.trim().to_string();
        }
    };
    let _ = sso.kill().await;
    let u = url::Url::parse(&sso_link).unwrap();
    assert_eq!(u.path(), "/v1/auth/oauth/start");
    let q: HashMap<String, String> = u.query_pairs().into_owned().collect();
    assert_eq!((q["org"].as_str(), q["idpId"].as_str()), ("acme", IDP));
    assert!(q.contains_key("desktopRedirect") && q.contains_key("desktopChallenge"));

    // an unknown provider is refused before any link is shown
    let (code, _, err) = run(&home.0, &["login", "--url", &url, "--provider", "microsoft", "--no-browser"]).await;
    assert_eq!(code, 1);
    assert!(err.contains("does not offer sign-in with microsoft"), "{err}");
    // a plain http server that is not this machine is refused
    let (code, _, err) = run(&home.0, &["login", "--url", "http://ent.example", "--no-browser"]).await;
    assert_eq!(code, 1);
    assert!(err.contains("must start with https://"), "{err}");

    // the browser flow: PKCE over a loopback listener
    let mut child = cmd(&home.0, &["login", "--url", &url, "--device-name", "Test desk", "--no-browser"]).spawn().unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap()).lines();
    let mut said = String::new();
    let link = loop {
        let l = tokio::time::timeout(Duration::from_secs(20), stderr.next_line()).await.unwrap().unwrap().expect("a sign-in link");
        said.push_str(&l);
        said.push('\n');
        if l.trim().starts_with("http") {
            break l.trim().to_string();
        }
    };
    let u = url::Url::parse(&link).unwrap();
    assert_eq!(u.path(), "/v1/signup/start");
    let q: HashMap<String, String> = u.query_pairs().into_owned().collect();
    assert_eq!((q["provider"].as_str(), q["intent"].as_str()), ("google", "login"));
    let redirect = url::Url::parse(&q["desktopRedirect"]).unwrap();
    assert_eq!((redirect.scheme(), redirect.host_str(), redirect.path()), ("http", Some("127.0.0.1"), "/callback"));
    assert_eq!(q["desktopChallenge"].len(), 43, "S256 challenge, base64url without padding");
    c.seen.lock().unwrap().challenge = q["desktopChallenge"].clone();
    // anything else on that port is not the sign-in
    let http = reqwest::Client::new();
    assert_eq!(http.get(format!("http://127.0.0.1:{}/favicon.ico", redirect.port().unwrap())).send().await.unwrap().status(), 404);
    let page = http.get(format!("{}?code=one-time-code", q["desktopRedirect"])).send().await.unwrap();
    assert_eq!(page.status(), 200);
    assert!(page.text().await.unwrap().contains("You're signed in"));
    let status = tokio::time::timeout(Duration::from_secs(30), child.wait()).await.unwrap().unwrap();
    let mut out = String::new();
    child.stdout.take().unwrap().read_to_string(&mut out).await.unwrap();
    while let Ok(Some(l)) = stderr.next_line().await {
        said.push_str(&l);
    }
    assert!(status.success(), "{out} {said}");
    assert!(out.starts_with("Signed in to Acme as person@example.com."), "{out}");
    clean("login output", &out);
    clean("login stderr", &said);
    {
        let s = c.seen.lock().unwrap();
        assert_eq!(s.device_name, "Test desk");
        assert_eq!(s.user_agents, ["backplane-desktop"]);
    }

    // the sign-in is where the hub reads it, owner-only
    let stored: Value = serde_json::from_str(&std::fs::read_to_string(home.secret()).unwrap()).unwrap();
    assert_eq!((stored["url"].as_str(), stored["token"].as_str()), (Some(url.as_str()), Some(TOKEN)));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(home.secret()).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(home.secret().parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
    }

    let (code, out, err) = run(&home.0, &["status"]).await;
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), format!("Signed in to Acme ({url}) as person@example.com.\nRemote hub work: running, online\nDesktop hub Desk: online"));
    clean("status", &out);

    let (code, out, _) = run(&home.0, &["logout"]).await;
    assert_eq!((code, out.trim()), (0, "Signed out: the token is revoked and forgotten."));
    assert!(c.seen.lock().unwrap().revoked);
    let stored: Value = serde_json::from_str(&std::fs::read_to_string(home.secret()).unwrap()).unwrap();
    assert!(stored.get("token").is_none() && stored["url"] == url.as_str(), "{stored}");
    let (_, out, _) = run(&home.0, &["status"]).await;
    assert_eq!(out.trim(), "Not signed in. Run `backplane cloud login`.");

    // a sign-in the server no longer accepts says what to do
    home.sign_in(&url);
    let (code, _, err) = run(&home.0, &["status"]).await;
    assert_eq!(code, 1);
    assert!(err.contains("the sign-in is no longer valid. Run `backplane cloud login` again"), "{err}");
    clean("revoked", &err);
}

/// Both halves of the relay with the real program at each end: `cloud link` holds a hub's mTLS tunnel, `cloud connect` reaches it from
/// another home through the control plane, and a request to connect's local address is answered by the linked hub.
#[tokio::test(flavor = "multi_thread")]
async fn link_and_connect_carry_a_request_end_to_end_and_unlink_cleans_up() {
    let (url, c) = cloud().await;
    let (linked, desk) = (Home::new("linked"), Home::new("desk"));
    linked.sign_in(&url);
    desk.sign_in(&url);
    let linked_hub = hub("hello from the linked hub").await;
    let desk_hub = hub("hello from the desk").await;

    let state = linked.0.join("secrets").join("enterprise-autolink");
    let mut link = cmd(&linked.0, &["link", "--json", "--name", "Desk", "--local-hub", &linked_hub]).spawn().unwrap();
    let mut events = BufReader::new(link.stdout.take().unwrap()).lines();
    let mut seen = vec![];
    while seen.last().map(String::as_str) != Some("connected") {
        let l = tokio::time::timeout(Duration::from_secs(30), events.next_line()).await.expect("link events").unwrap().expect("link still runs");
        clean("link event", &l);
        let v: Value = serde_json::from_str(&l).unwrap_or_else(|_| panic!("not JSON: {l}"));
        if v["event"] == "linked" {
            assert_eq!((v["machineId"].as_str(), v["machineName"].as_str(), v["certExpiresAt"].as_str()), (Some(MACHINE), Some("Desk"), Some("2099-01-01T00:00:00Z")));
        }
        seen.push(v["event"].as_str().unwrap().to_string());
    }
    assert_eq!(seen, ["linking", "linked", "connected"]);
    {
        let s = c.seen.lock().unwrap();
        let b = &s.link_bodies[0];
        assert!(b["csrPem"].as_str().unwrap().starts_with("-----BEGIN CERTIFICATE REQUEST-----"));
        assert_eq!(b["name"], "Desk");
        assert!(b.get("relink").is_none() && b.as_object().unwrap().len() == 3, "{b}");
    }
    // the key never left: it is here, owner-only, with the certificate the server signed
    for f in ["device.key", "device.crt", "ca.crt", "link.json", "device-id"] {
        assert!(state.join(f).is_file(), "{f}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(state.join(f)).unwrap().permissions().mode() & 0o777, 0o600, "{f}");
        }
    }
    let link_json = std::fs::read_to_string(state.join("link.json")).unwrap();
    assert!(!link_json.contains(TOKEN) && link_json.contains(MACHINE));

    // as the hub runs it: no lookup, the id given
    let door = format!("127.0.0.1:{}", free_port());
    let secret = desk.secret();
    let mut connect = cmd(&desk.0, &["connect", "--api-url", &url, "--vm", VM, "--token-file", secret.to_str().unwrap(), "--local-hub", &desk_hub, "--peer-listen", &door]).spawn().unwrap();
    let said = get_until(&format!("http://{door}/hello"), "hello from the linked hub").await;
    assert!(said.starts_with("200 "), "{said}");
    // only the peer surface crosses: anything else is refused at the door
    let http = reqwest::Client::new();
    assert_eq!(http.get(format!("http://{door}/v1/me")).send().await.unwrap().status().as_u16(), 403);
    assert_eq!(http.get(format!("http://{door}/hello?x=1")).send().await.unwrap().status().as_u16(), 403);
    assert_eq!(c.seen.lock().unwrap().desktop_dials, [""], "the first dial may wake a stopped hub");
    let _ = connect.kill().await;

    // as the hub runs it when a bridge reopens by itself: no dial may wake a stopped hub, not the first either
    let door = format!("127.0.0.1:{}", free_port());
    let mut connect = cmd(&desk.0, &["connect", "--no-wake", "--api-url", &url, "--vm", VM, "--token-file", secret.to_str().unwrap(), "--local-hub", &desk_hub, "--peer-listen", &door]).spawn().unwrap();
    get_until(&format!("http://{door}/hello"), "hello from the linked hub").await;
    assert_eq!(c.seen.lock().unwrap().desktop_dials, ["", "0"]);
    let _ = connect.kill().await;

    // as a person runs it: the stored sign-in, the hub picked by name, and --pair driving `backplane pair --join`
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let shim = desk.0.join("backplane-standin.sh");
        let args_file = desk.0.join("pair-args");
        std::fs::write(&shim, format!("#!/bin/sh\necho \"$@\" > '{}'\necho 'Check code 616010: it must be the same on the other machine'\"'\"'s request. Waiting for it to be approved there...'\necho 'Paired with work.'\n", args_file.display())).unwrap();
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        let door2 = format!("127.0.0.1:{}", free_port());
        let mut connect = cmd(&desk.0, &["connect", "--vm", "work", "--pair", "--local-hub", &desk_hub, "--peer-listen", &door2, "--backplane-bin", shim.to_str().unwrap()]).spawn().unwrap();
        let mut err = BufReader::new(connect.stderr.take().unwrap()).lines();
        let mut said = String::new();
        while !said.contains("now share projects") {
            let l = tokio::time::timeout(Duration::from_secs(60), err.next_line()).await.expect("connect --pair says how it went").unwrap().expect("connect still runs");
            said.push_str(&l);
            said.push('\n');
        }
        assert!(said.contains(&format!("Connecting to remote hub work through {url}. It is reachable on this machine at http://{door2}")), "{said}");
        assert!(said.contains("Paired with work. Your desktop and work now share projects, threads and bots."), "{said}");
        clean("connect --pair", &said);
        assert_eq!(c.seen.lock().unwrap().pairing_check, Some(json!({"id": "x1", "check": "616010"})));
        let ran = std::fs::read_to_string(&args_file).unwrap();
        assert_eq!(ran.trim(), format!("pair --join http://{door2} UPY33MC2 --over-link --home {}", desk.0.display()));
        get_until(&format!("http://{door2}/hello"), "hello from the linked hub").await;
        let _ = connect.kill().await;
    }

    // signed out while linked: the link stops for good, with the reason and its exit code
    let kept = std::fs::read_to_string(linked.secret()).unwrap();
    std::fs::write(linked.secret(), json!({"url": url}).to_string()).unwrap();
    let mut last = Value::Null;
    while last["event"] != "stopped" {
        let l = tokio::time::timeout(Duration::from_secs(30), events.next_line()).await.expect("link notices the sign-out").unwrap().expect("a stopped event");
        last = serde_json::from_str(&l).unwrap();
    }
    assert_eq!(last["reason"], "signed_out");
    assert_eq!(tokio::time::timeout(Duration::from_secs(10), link.wait()).await.unwrap().unwrap().code(), Some(3));

    // unlink tells the server this desktop signed out, deletes the key and keeps the device id
    std::fs::write(linked.secret(), kept).unwrap();
    let device = std::fs::read_to_string(state.join("device-id")).unwrap();
    let (code, out, err) = run(&linked.0, &["unlink"]).await;
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), "Unlinked: this desktop hub is removed from your account and its key is deleted.");
    assert_eq!(c.seen.lock().unwrap().unlink_bodies, [json!({"signOut": true})]);
    for f in ["device.key", "device.crt", "ca.crt", "link.json"] {
        assert!(!state.join(f).exists(), "{f}");
    }
    assert_eq!(std::fs::read_to_string(state.join("device-id")).unwrap(), device);
    let (code, out, _) = run(&linked.0, &["unlink", "--json"]).await;
    assert_eq!(code, 0);
    assert_eq!(serde_json::from_str::<Value>(out.trim()).unwrap(), json!({"event": "unlinked", "machineId": "", "server": false}));
}

/// The device id cannot be read: the server is asked nothing (a new id would be a second machine there), the reason is said, the file stays as
/// it is, and once it can be read the link goes on with it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_device_id_that_cannot_be_read_is_not_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let (url, c) = cloud().await;
    let home = Home::new("id-unread");
    home.sign_in(&url);
    let state = home.0.join("secrets").join("enterprise-autolink");
    let file = state.join("device-id");
    let mode = |m: u32| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(m)).unwrap();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(&file, "the-id-this-desktop-has-had\n").unwrap();
    mode(0o000);
    if std::fs::read(&file).is_ok() {
        return; // root reads everything
    }
    let mut link = cmd(&home.0, &["link", "--json", "--name", "Desk", "--local-hub", &hub("hello").await]).spawn().unwrap();
    let mut events = BufReader::new(link.stdout.take().unwrap()).lines();
    let mut seen = vec![];
    while seen.last().map(String::as_str) != Some("connected") {
        let l = tokio::time::timeout(Duration::from_secs(30), events.next_line()).await.expect("link events").unwrap().expect("link still runs");
        clean("link event", &l);
        let v: Value = serde_json::from_str(&l).unwrap();
        if v["event"] == "error" {
            let why = v["reason"].as_str().unwrap();
            assert!(why.starts_with("read ") && why.contains("device-id: "), "{why}");
            assert!(c.seen.lock().unwrap().link_bodies.is_empty());
            mode(0o600);
        }
        seen.push(v["event"].as_str().unwrap().to_string());
    }
    assert_eq!(seen, ["linking", "error", "linking", "linked", "connected"]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "the-id-this-desktop-has-had\n");
    let s = c.seen.lock().unwrap();
    assert_eq!(s.link_bodies.iter().map(|b| b["deviceId"].as_str().unwrap()).collect::<Vec<_>>(), ["the-id-this-desktop-has-had"]);
    drop(s);
    // a link that is current needs no id: started again without the right to read it, it connects and asks the server nothing
    let _ = link.kill().await;
    mode(0o000);
    let mut link = cmd(&home.0, &["link", "--json", "--name", "Desk", "--local-hub", &hub("hello").await]).spawn().unwrap();
    let mut events = BufReader::new(link.stdout.take().unwrap()).lines();
    let l = tokio::time::timeout(Duration::from_secs(30), events.next_line()).await.expect("link events").unwrap().expect("link still runs");
    assert_eq!(serde_json::from_str::<Value>(&l).unwrap()["event"], "connected", "{l}");
    assert_eq!(c.seen.lock().unwrap().link_bodies.len(), 1);
    let _ = link.kill().await;
}
