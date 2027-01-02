//! The always-on Boat against stand-ins: Boat's sign-in and API (a small HTTP server here), and the public door in front of a real hub.
use super::*;
use crate::{hub::Cfg, presenter::Canned};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn dir(tag: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("aon-{tag}")) }
/// `ok` asked every 50 ms until it says yes, for 60 s: only a fault takes that long, however slow the box.
async fn until(ok: impl Fn() -> bool) -> bool { for _ in 0..1200 { if ok() { return true } tokio::time::sleep(std::time::Duration::from_millis(50)).await } ok() }
/// A signed call that goes over `peer`'s poll is taken by the poll held at that moment, which it wakes. The first call says little (that poll may have been
/// about to end). Each one after it meets a poll just begun: if nothing woke it, it would be held for `HOLD`, and the call given up after 3 s with
/// no answer (code 0). A slow box may do that to one call, not to all of them.
async fn wakes_the_held_poll(home: &std::path::Path, url: &str, peer: &str, secret: &str, path: &str, body: &str, answer: &str) {
    let mut took = vec![];
    for n in 0..6 {
        assert!(until(|| tunnel::ends().live(peer)).await, "it polls again");
        tokio::time::sleep(std::time::Duration::from_millis(300)).await; // a poll looks at the calls once as it begins: it is held by now
        let t = std::time::Instant::now();
        let r = crate::net::botnet::signed(home, url, peer, secret, crate::hub::now_ms() / 1000, path, true, body).await;
        assert!((r.code, r.body.as_str()) == (200, answer) || r.code == 0, "call {n}: {} {}", r.code, r.body);
        if n > 0 && r.code == 200 && t.elapsed() < std::time::Duration::from_secs(3) { return }
        took.push((r.code, t.elapsed()));
    }
    panic!("no call woke the poll that was held: {took:?}");
}


/// The pairing machinery on a test hub as `net::start::start_full` wires it (registry, /auth routes, the machine pairing routes), without its
/// process-wide parts (the far mirrors, `farfiles::bind`, the peering globals), which other tests expect to find unset.
fn wire_net(hub: &Arc<Hub>) -> Arc<crate::net::routes::AuthRoutes> {
    struct W(Arc<crate::net::routes::AuthRoutes>);
    impl crate::api::AuthRoute for W {
        fn handle(&self, req: &crate::auth::Req, client: u64) -> Option<crate::api::AuthOutcome> { self.0.handle(req, client).map(|o| crate::api::AuthOutcome { reply: o.reply, close: o.close, unpeer: o.unpeer }) }
        fn unpeer(&self, _link: &str) {}
    }
    let (reg, routes) = crate::net::start::open(&hub.cfg.home, "127.0.0.1", 1).unwrap();
    let table = crate::net::peers::PeerTable::new();
    let peering = Arc::new(crate::net::peering::Peering::new(hub.cfg.home.clone(), reg.clone(), table, routes.clone(), false, "127.0.0.1", 1));
    hub.register_http(Arc::new(crate::net::peerhttp::PeerRoutes(peering)));
    hub.set_pairing(reg, Arc::new(W(routes.clone())));
    routes
}

/// The public door: a stranger reaching the Boat's public address gets the pairing pages, /healthz and the routes that check their own
/// signature or secret, and a 401 everywhere else: /ws, the phone data API, every registered route; the hub token passes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_public_door_refuses_every_unauthenticated_request_but_pairing_health_and_self_checked_routes() {
    let home = dir("door");
    std::fs::write(home.join("token"), "doortoken0123456789").unwrap();
    let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let _routes = wire_net(&hub);
    crate::voice::session::start(&hub);
    hub.register_http(Arc::new(crate::settings::diagnostics_http::DiagnosticsJson));
    hub.register_http(Arc::new(crate::guard::Routes));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
    tokio::spawn(public::accept(hub.clone(), l));
    async fn ask(port: u16, req: String) -> u16 {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = Vec::with_capacity(256);
        let mut buf = [0u8; 256];
        let _ = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                match s.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        out.extend_from_slice(&buf[..n]);
                        if out.windows(2).any(|w| w == b"\r\n") { break }
                    }
                }
            }
        }).await;
        String::from_utf8_lossy(&out).split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
    }
    let get = |p: &str, extra: &str| format!("GET {p} HTTP/1.1\r\nHost: abc-3798.on.boat.dev\r\n{extra}Connection: close\r\n\r\n");
    let post = |p: &str| format!("POST {p} HTTP/1.1\r\nHost: abc-3798.on.boat.dev\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}");
    let ws = |q: &str, extra: &str| format!("GET /ws{q} HTTP/1.1\r\nHost: abc-3798.on.boat.dev\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n{extra}\r\n");
    // the sockets: the wire, the views, the phone data API (and so every RPC over them), without and with a wrong credential
    for q in ["", "?data=1", "?data=1&enc=json", "?view=1&mobile=1", "?token=nope", "?data=1&token=0123456789abcdef0123456789abcdef"] {
        assert_eq!(ask(port, ws(q, "")).await, 401, "/ws{q}");
    }
    assert_eq!(ask(port, ws("", "Cookie: bp_token=wrong\r\n")).await, 401);
    // every registered route, GET and POST, with no credential
    let routes = hub.http_routes();
    assert!(routes.len() >= 5 && routes.contains(&"/bots/pair") && routes.contains(&"/voice/in"), "{routes:?}");
    for r in routes.iter().chain(["/bots/pair/local", "/client/capabilities", "/mcp/t1", "/nonexistent"].iter()) {
        let sub = format!("{r}/x1");
        for p in [r.to_string(), sub] {
            for code in [ask(port, get(&p, "")).await, ask(port, post(&p)).await] {
                assert!(!(200..300).contains(&code), "{p} answered {code} to a stranger");
                if !public::open_route(&p) { assert_eq!(code, 401, "{p}: refused at the door") }
            }
        }
    }
    // the far RPC unsigned, and a forged signature: refused by its own check
    assert!(!(200..300).contains(&ask(port, format!("POST /far/rpc HTTP/1.1\r\nHost: h\r\nX-Backplane-Peer: p1\r\nX-Backplane-Timestamp: 1\r\nX-Backplane-Signature: ab\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}")).await));
    // what a stranger may see: health (without the build), the landing page, /hello
    { let h = ask(port, get("/healthz", "")).await; assert!(h == 200 || h == 503, "health answers (503 while a test hub is not booted): {h}"); }
    assert_eq!(ask(port, get("/", "")).await, 200);
    // the hub's own credential passes the door (the same request, now with the token, is no longer a 401)
    assert_ne!(ask(port, get("/hub/status", "Authorization: Bearer doortoken0123456789\r\n")).await, 401);
    assert_ne!(ask(port, ws("", "Authorization: Bearer doortoken0123456789\r\n")).await, 401);
}

/// Pairing through the public door keeps its limits: a machine code works once, and ten tries a minute hub-wide, right or wrong.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pairing_through_the_public_door_is_one_time_and_rate_limited() {
    let home = dir("doorpair");
    std::fs::write(home.join("token"), "doortoken0123456789").unwrap();
    let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap();
    let routes = wire_net(&hub);
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let port = l.local_addr().unwrap().port();
    tokio::spawn(public::accept(hub.clone(), l));
    async fn claim(port: u16, code: &str) -> (u16, String) {
        let body = json!({"code": code, "name": "stranger", "url": "http://127.0.0.1:9", "check": "123456"}).to_string();
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(format!("POST /bots/pair/request HTTP/1.1\r\nHost: abc-3798.on.boat.dev\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        let mut out = vec![]; let _ = tokio::time::timeout(std::time::Duration::from_secs(10), s.read_to_end(&mut out)).await;
        let t = String::from_utf8_lossy(&out).to_string();
        (t.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0), t)
    }
    let made = routes.reg.machine_code("p0123456789abcdef");
    let code = made["code"].as_str().unwrap().to_string();
    let (c1, _) = claim(port, &code).await; assert_eq!(c1, 200, "the code works through the door");
    let (c2, t2) = claim(port, &code).await; assert_eq!(c2, 403, "and only once"); assert!(t2.contains("used already"), "{t2}");
    let mut last = (0, String::new());
    for i in 0..10 { last = claim(port, &format!("WRONG{i:03}")).await; if last.0 == 429 { break } }
    assert_eq!(last.0, 429, "ten tries a minute, right or wrong: {}", last.1);
    let made2 = routes.reg.machine_code("pfedcba9876543210");
    assert_eq!(claim(port, made2["code"].as_str().unwrap()).await.0, 429, "even the right code waits out the minute");
}

/// The reverse link: hub A, reachable only on its own loopback (B is given an address for it that answers nothing), polls hub B through B's
/// public door; B's signed call to A goes back over the poll and is answered within a few seconds, with A's own signature check applied.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hub_nobody_can_reach_gets_its_calls_over_its_own_poll_within_seconds() {
    use crate::api::{HttpHandler, HttpReply};
    let (peer, secret) = ("ptunnel0123456789", "ab".repeat(32));
    let mk = |tag: &'static str| async move {
        let home = dir(tag); std::fs::write(home.join("token"), "tunneltoken0123456789").unwrap();
        let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        (Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap(), home)
    };
    let ((a, _ha), (b, _hb)) = (mk("tun-a").await, mk("tun-b").await);
    // B: the always-on end, its door, the tunnel route for the one verified link
    let s2 = secret.clone();
    b.register_http(Arc::new(tunnel::Route { secret_of: Arc::new(move |p: &str| (p == "ptunnel0123456789").then(|| s2.clone())), home: b.cfg.home.clone() }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let door = l.local_addr().unwrap().port();
    tokio::spawn(public::accept(b.clone(), l));
    // A: a route that checks the link's signature as every far route does, and answers with what it was sent
    struct Echo(String);
    impl HttpHandler for Echo {
        fn routes(&self) -> &'static [&'static str] { &["/tunnel-echo"] }
        fn own_auth(&self) -> bool { true }
        fn call<'a>(&'a self, _h: &'a Arc<Hub>, r: &'a crate::auth::Req) -> Fut<'a, HttpReply> { Box::pin(async move {
            let ok = crate::net::sign::check(&self.0, crate::hub::now_ms() / 1000, r.header("x-backplane-timestamp").parse().unwrap_or(0), &String::from_utf8_lossy(&r.body), r.header("x-backplane-signature"));
            if !ok || r.trusted { return HttpReply::text("401 Unauthorized", "unsigned, or a trusted socket") }
            HttpReply::text("200 OK", &format!("echo:{}", String::from_utf8_lossy(&r.body)))
        }) }
    }
    a.register_http(Arc::new(Echo(secret.clone())));
    let (s3, door_url) = (secret.clone(), format!("http://127.0.0.1:{door}"));
    tunnel::start(&a, Arc::new(move || vec![(peer.to_string(), door_url.clone(), s3.clone())]), Arc::new(|| Box::pin(async { "http://127.0.0.1:9".to_string() })));
    assert!(until(|| tunnel::ends().live(peer)).await, "A is polling B");
    // B calls A at an address that answers nothing: it goes over the poll
    // (answered by A, its signature checked there, on an untrusted socket)
    wakes_the_held_poll(&b.cfg.home, "http://127.0.0.1:9", peer, &secret, "/tunnel-echo", r#"{"x":1}"#, r#"echo:{"x":1}"#).await;
    // a forged signature, and a call signed with the wrong secret, are refused at A
    // (0: no answer at all, on a slow box the call can miss the poll. Asked again, for 60 s)
    let (t, mut bad) = (std::time::Instant::now(), 0);
    while bad == 0 && t.elapsed().as_secs() < 60 { until(|| tunnel::ends().live(peer)).await; bad = crate::net::botnet::signed(&b.cfg.home, "http://127.0.0.1:9", peer, &"cd".repeat(32), crate::hub::now_ms() / 1000, "/tunnel-echo", true, "{}").await.code; }
    assert_eq!(bad, 401);
    // a poll that is not a verified link's, or unsigned, is refused at B's door
    async fn post(port: u16, hs: &str, body: &str) -> u16 {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(format!("POST /far/tunnel HTTP/1.1\r\nHost: h\r\n{hs}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        let mut out = vec![]; let _ = s.read_to_end(&mut out).await; String::from_utf8_lossy(&out).split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
    }
    let ts = crate::hub::now_ms() / 1000; let body = r#"{"wait":false}"#;
    assert_eq!(post(door, "", body).await, 401, "unsigned");
    assert_eq!(post(door, &format!("X-Backplane-Peer: pother0123456789\r\nX-Backplane-Timestamp: {ts}\r\nX-Backplane-Signature: {}\r\n", crate::net::sign::header(&secret, ts, body)), body).await, 401, "not a verified link");
    assert_eq!(post(door, &format!("X-Backplane-Peer: {peer}\r\nX-Backplane-Timestamp: {ts}\r\nX-Backplane-Signature: {}\r\n", crate::net::sign::header(&secret, ts, body)), body).await, 200, "the link itself");
    // a link that is not polling: None, the caller goes directly
    assert!(tunnel::ends().call("pnobody0123456789", "GET", "/x", "", "").await.is_none());
}

/// What a polling hub says it has in hand: nothing at first, a call it took for as long as that runs here, and nothing again once its answer is delivered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_poll_names_the_calls_that_are_in_hand() {
    use crate::api::{HttpHandler, HttpReply};
    let hub_of = |tag: &'static str| async move {
        let home = dir(tag); std::fs::write(home.join("token"), format!("token-{tag}-0123456789")).unwrap();
        let cfg = Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        (Hub::start(cfg, Arc::new(Canned { reply: json!({}) })).await.unwrap(), home)
    };
    let ((a, _ha), (b, _hb)) = (hub_of("got-a").await, hub_of("got-b").await);
    // B only writes down what comes, and gives the first poll a call
    #[derive(Default)] struct Book(std::sync::Mutex<Vec<Value>>);
    struct End(Arc<Book>);
    impl HttpHandler for End {
        fn routes(&self) -> &'static [&'static str] { &["/far/tunnel"] }
        fn own_auth(&self) -> bool { true }
        fn call<'a>(&'a self, _h: &'a Arc<Hub>, r: &'a crate::auth::Req) -> Fut<'a, HttpReply> { Box::pin(async move {
            let p: Value = serde_json::from_slice(&r.body).unwrap(); let first = { let mut g = self.0.0.lock().unwrap(); g.push(p.clone()); g.len() == 1 };
            if !first { tokio::time::sleep(std::time::Duration::from_millis(100)).await }
            let requests = if first { json!([{"id": 7, "method": "POST", "path": "/slow", "headers": [], "body": ""}]) } else { json!([]) };
            HttpReply { status: "200 OK", ctype: "application/json".into(), extra: String::new(), body: json!({"requests": requests}).to_string().into_bytes() }
        }) }
    }
    // A runs it until it is let go
    struct Slow(Arc<tokio::sync::Semaphore>);
    impl HttpHandler for Slow {
        fn routes(&self) -> &'static [&'static str] { &["/slow"] }
        fn own_auth(&self) -> bool { true }
        fn call<'a>(&'a self, _h: &'a Arc<Hub>, _r: &'a crate::auth::Req) -> Fut<'a, HttpReply> { Box::pin(async move { let _ = self.0.acquire().await.unwrap(); HttpReply::text("200 OK", "done") }) }
    }
    let (book, go) = (Arc::new(Book::default()), Arc::new(tokio::sync::Semaphore::new(0)));
    b.register_http(Arc::new(End(book.clone()))); a.register_http(Arc::new(Slow(go.clone())));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let door = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    tokio::spawn(public::accept(b.clone(), l));
    tunnel::start(&a, Arc::new(move || vec![("pgot0123456789abc".to_string(), door.clone(), "ab".repeat(32))]), Arc::new(|| Box::pin(async { "http://127.0.0.1:9".to_string() })));
    let polls = || book.0.lock().unwrap().iter().filter(|p| p["wait"] == true).map(|p| p["got"].clone()).collect::<Vec<_>>();
    assert!(until(|| polls().len() >= 3).await); let p = polls(); assert_eq!(p[0], json!([]), "a new hub has nothing in hand"); assert!(p[1..].iter().all(|g| *g == json!([7])), "{p:?}");
    go.add_permits(1);
    assert!(until(|| polls().last() == Some(&json!([]))).await, "answered: no longer in hand");
    assert_eq!(book.0.lock().unwrap().iter().filter(|p| p["replies"][0]["id"] == 7 && p["replies"][0]["code"] == 200).count(), 1, "and it ran once");
}

/// One-way linking: hub A is reachable only on its own loopback (no tailnet, no BACKPLANE_URL), hub B only on its public door. A pairs with
/// B's code through the door: it announces "reach me over my reverse link" (peering::TUNNEL_URL) instead of a loopback address B could never
/// use, the pairing is approved on B, A joins, and A's poll carries B's calls to A from then on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_loopback_only_hub_links_to_a_public_door_and_is_reached_over_its_own_poll() {
    use crate::api::{HttpHandler, HttpReply};
    use crate::net::{peering::{Peering, TUNNEL_URL}, peers::PeerTable};
    async fn hub_of(tag: &str) -> (Arc<Hub>, crate::plat::tmp::TempDir) {
        let home = dir(tag); std::fs::write(home.join("token"), format!("token-{tag}-0123456789")).unwrap();
        (Hub::start(Cfg { home: home.to_path_buf(), version: "0.15.0".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap(), home)
    }
    struct W(Arc<crate::net::routes::AuthRoutes>);
    impl crate::api::AuthRoute for W {
        fn handle(&self, req: &crate::auth::Req, client: u64) -> Option<crate::api::AuthOutcome> { self.0.handle(req, client).map(|o| crate::api::AuthOutcome { reply: o.reply, close: o.close, unpeer: o.unpeer }) }
        fn unpeer(&self, _link: &str) {}
    }
    /// The pairing machinery and the reverse link on `hub`, announcing `host:port` as its own address.
    async fn wire(hub: &Arc<Hub>, host: &str, port: u16) -> Arc<Peering> {
        let (reg, routes) = crate::net::start::open(&hub.cfg.home, host, port).unwrap();
        let table = PeerTable::new(); table.start(hub).await;
        let p = Arc::new(Peering::new(hub.cfg.home.clone(), reg.clone(), table, routes.clone(), false, host, port));
        hub.register_http(Arc::new(crate::net::peerhttp::PeerRoutes(p.clone())));
        hub.set_pairing(reg, Arc::new(W(routes)));
        tunnel::install(hub, p.clone());
        // the far requests both ways (/far/rpc and the router that asks), as farhttp_start wires them, without its process-wide parts
        let store = crate::net::farstore::FarStore::open(&hub.cfg.home).unwrap();
        let sync = crate::net::farsync::FarSync::new(store, p.clone());
        hub.register_http(Arc::new(crate::net::rpc::RpcRoutes(sync.clone())));
        hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sync, false)));
        // what the machine finder publishes once it has run (this machine, nobody found): a link it could never list must still be the owner's
        p.routes.machines(json!({"self": {"name": "me", "url": format!("http://{host}:{port}"), "domain": ""}, "peers": []}), vec![]);
        p
    }
    // B advertises a test name for the local door. Windows cannot connect to the wildcard address.
    let door_host = if cfg!(windows) { "localhost." } else { "0.0.0.0" };
    let (b, _hb) = hub_of("ow-b").await;
    let lb = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let door = lb.local_addr().unwrap().port();
    tokio::spawn(public::accept(b.clone(), lb));
    let pb = wire(&b, door_host, door).await;
    // A: this computer's hub, on its loopback only
    let (a, _ha) = hub_of("ow-a").await;
    let la = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let pa_port = la.local_addr().unwrap().port();
    { let a = a.clone(); tokio::spawn(async move { loop { let Ok((s, _)) = la.accept().await else { return }; let h = a.clone(); tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; }); } }); }
    let pa = wire(&a, "127.0.0.1", pa_port).await;
    struct Echo;
    impl HttpHandler for Echo {
        fn routes(&self) -> &'static [&'static str] { &["/oneway-echo"] }
        fn own_auth(&self) -> bool { true }
        fn call<'a>(&'a self, _h: &'a Arc<Hub>, r: &'a crate::auth::Req) -> Fut<'a, HttpReply> { Box::pin(async move { HttpReply::text("200 OK", &format!("A got {}", String::from_utf8_lossy(&r.body))) }) }
    }
    a.register_http(Arc::new(Echo));
    // B makes a code; A pairs through B's door; B approves A's request (its check code matches)
    let code = pb.make_code().await.unwrap()["code"].as_str().unwrap().to_string();
    let (attempt, check) = pa.pair_with(&a, &format!("http://{door_host}:{door}"), &code).await.expect("a loopback-only hub pairs with a hub that takes the reverse link");
    let asked = || pb.page_data()["requests"].as_array().and_then(|rs| rs.iter().find(|r| r["check"] == check.as_str()).and_then(|r| r["id"].as_str().map(str::to_string)));
    assert!(until(|| asked().is_some()).await, "B sees A's request"); let req = asked().unwrap();
    pb.approve(&b, &req).await.unwrap();
    until(|| pa.attempt(&attempt)["state"] != "waiting").await;
    assert_eq!(pa.attempt(&attempt)["state"], "linked", "{}", pa.attempt(&attempt));
    // B keeps A as "over its reverse link", never a loopback address
    let link = pb.table.with(|t| t.live().into_iter().next().map(|x| (x.id, x.url))).expect("B holds the link");
    assert_eq!(link.1, TUNNEL_URL);
    assert!(pa.table.with(|t| t.live().iter().any(|x| x.url == format!("http://{door_host}:{door}"))), "A holds B by its door");
    // A polls B; B's signed call to A goes over it
    assert!(until(|| tunnel::ends().live(&link.0)).await, "A polls B over the link it just made");
    let secret = crate::net::botnet::peer_secret(&b.cfg.home, &link.0);
    wakes_the_held_poll(&b.cfg.home, TUNNEL_URL, &link.0, &secret, "/oneway-echo", "hello", "A got hello").await;
    // the requests each end asks of the other (sign in there, the move check) find it the owner's own, both ways: never the 403 an older
    // Backplane answers (lane T's run-a: "that machine runs an older Backplane", "runs a Backplane without the move check")
    // (0 is no answer at all: on a slow box a call can miss the poll, and the machine counts as away for a moment. Asked again, for 60 s)
    async fn answered(h: &Arc<Hub>, link: &str, m: &str) -> (u16, String) {
        let t = std::time::Instant::now();
        loop { let r = h.far_raw(link, m, &json!({"providers": []})).await; if r.0 != 0 || t.elapsed().as_secs() >= 60 { return r } tokio::time::sleep(std::time::Duration::from_millis(100)).await }
    }
    let link_on_a = pa.table.with(|t| t.live().into_iter().next().map(|x| x.id)).unwrap();
    for m in ["signin.state", "home.ready"] {
        let (code, text) = answered(&a, &link_on_a, m).await;
        assert_eq!(code, 200, "A to B {m}: {code} {text}");
        let (code, text) = answered(&b, &link.0, m).await;
        assert_eq!(code, 200, "B to A {m}, over A's poll: {code} {text}");
    }
    // a hub that does not take the reverse link (an older build: no /far/tunnel) is still refused, as before
    let e = crate::net::peering::announce(&a.cfg.home, &format!("http://127.0.0.1:{pa_port}"), "http://0.0.0.0:9").await.unwrap_err();
    assert!(e.contains("loopback"), "{e}");
}


#[test]
fn retrying_the_same_create_reuses_its_request_key() {
    let sh = Shared::default();
    let mut o = Opts::default();
    let first = sh.create_key(&o);
    assert_eq!(sh.create_key(&o), first);
    o.size = "larger".into();
    let next = sh.create_key(&o);
    assert_ne!(first, next);
    sh.st.lock().unwrap().creating = None;
    assert_ne!(sh.create_key(&o), next);
}

#[test]
fn only_uncertain_creates_keep_the_request_key() {
    let sh = Shared::default();
    let o = Opts::default();
    for code in ["000", "500", "503", "408", "409", "402", "422", "429"] {
        let key = sh.create_key(&o);
        assert!(sh.created(boat::Resp { code: code.into(), ..Default::default() }).is_err());
        assert_eq!(key == sh.create_key(&o), !matches!(code, "402" | "422" | "429"), "{code}");
    }
}

#[test]
fn repeated_uncertain_create_checks_for_the_machine_before_rotating() {
    let sh = Shared::default();
    let o = Opts::default();
    let key = sh.create_key(&o);
    for expected in [false, true] {
        assert!(sh.created(boat::Resp { code: "503".into(), ..Default::default() }).is_err());
        assert_eq!(sh.check_create(), expected);
    }
    let mut list = json!({"ok":true,"type":"sandbox.list","sandboxes":[],"pageInfo":{"nextCursor":"more"}});
    for bad in [Value::Null, json!({"ok":false}), list.clone()] {
        assert!(sh.recover_create(&key, &o.name, &bad).is_none());
        assert_eq!(sh.create_key(&o), key);
    }
    list["pageInfo"] = json!({"nextCursor":null});
    list["sandboxes"] = json!([{"name":o.name,"id":"vm1","labels":{"bp_request":"other"}}]);
    assert!(sh.recover_create(&key, &o.name, &list).is_none());
    assert_eq!(sh.create_key(&o), key);
    list["sandboxes"][0]["labels"]["bp_request"] = json!(key);
    assert_eq!(sh.recover_create(&key, &o.name, &list).unwrap()["id"], "vm1");
    list["sandboxes"] = json!([]);
    assert!(sh.recover_create(&key, &o.name, &list).is_none());
    assert_ne!(sh.create_key(&o), key);
    assert!(!sh.check_create());
}

#[test]
fn choosing_an_always_on_machine_says_that_the_assistant_stays() {
    let linked = json!([{"id": "p1", "name": "box", "url": "http://x:1", "state": "paired"}]);
    let notes = |picked: Value| rows::other_rows(&picked, &linked, &|k| k.to_string(), &|_| String::new()).iter().map(|r| r["note"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>().join("\n");
    let says = "Uberbot stays where it runs until you move it.";
    assert!(notes(json!({"link": "p1", "name": "box", "server": true})).contains(says) && !notes(Value::Null).contains(says));
    assert!(rows::stays_on_row(true, false)["note"].as_str().unwrap().contains(says));
    let account = rows::account_rows(&json!({"account": {"email": "w@example.com"}}));
    assert!(account[0]["note"].as_str().unwrap().contains("a Cloud VM keeps running and costing"), "{account:?}");
}
