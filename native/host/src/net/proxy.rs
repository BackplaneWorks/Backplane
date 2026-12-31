//! Peer WebSocket and parts HTTP connections. Race only handshakes, never
//! application requests. A route hint lives only until this hub exits.
use std::{collections::HashSet, future::Future, sync::{LazyLock, Mutex}, time::Duration};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{io, net::IpAddr};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpStream};
use tokio_tungstenite::{tungstenite::http::uri::Authority, MaybeTlsStream};

pub(crate) type Transport = MaybeTlsStream<TcpStream>;

fn excluded(host: &str, list: &str) -> bool {
    let host = host.trim_end_matches('.');
    let ip = host.parse::<IpAddr>().ok();
    if host.eq_ignore_ascii_case("localhost") || ip.is_some_and(|i| i.is_loopback()) || list.trim() == "*" {
        return true;
    }
    list.split([',', ' ']).filter(|s| !s.is_empty()).any(|entry| {
        if let Some(ip) = ip {
            let (net, bits) = match entry.split_once('/') {
                None => return entry.parse::<IpAddr>() == Ok(ip),
                Some((net, bits)) => (net.parse::<IpAddr>(), bits.parse::<u32>()),
            };
            return match (ip, net, bits) {
                (IpAddr::V4(a), Ok(IpAddr::V4(b)), Ok(n @ 1..=32)) => (u32::from(a) ^ u32::from(b)).leading_zeros() >= n,
                (IpAddr::V6(a), Ok(IpAddr::V6(b)), Ok(n @ 1..=128)) => (u128::from(a) ^ u128::from(b)).leading_zeros() >= n,
                _ => false,
            };
        }
        let name = entry.trim_start_matches('.').trim_end_matches('.');
        let Some(pos) = host.len().checked_sub(name.len()) else { return false };
        !name.is_empty() && (pos == 0 || host.as_bytes()[pos - 1] == b'.')
            && host.get(pos..).is_some_and(|s| s.eq_ignore_ascii_case(name))
    })
}

fn route(host: &str, tls: bool, env: impl Fn(&str) -> Option<String>, tailnet: impl FnOnce() -> bool) -> Option<String> {
    // As in curl, never interpret the CGI HTTP_PROXY header as configuration.
    let get = |key: &str| env(key).filter(|s| !s.is_empty());
    let url = if tls { get("https_proxy").or_else(|| get("HTTPS_PROXY")) } else { get("http_proxy") }
        .or_else(|| get("all_proxy")).or_else(|| get("ALL_PROXY"))?;
    // A SOCKS proxy (or an unknown scheme) leaves the existing direct client alone.
    if url.split_once("://").is_some_and(|(s, _)| !s.eq_ignore_ascii_case("http") && !s.eq_ignore_ascii_case("https")) {
        return None;
    }
    let skip = get("no_proxy").or_else(|| get("NO_PROXY")).unwrap_or_default();
    if excluded(host, &skip) || (host.trim_end_matches('.').to_ascii_lowercase().ends_with(".ts.net") && tailnet()) {
        return None;
    }
    Some(url)
}

fn bad_proxy() -> io::Error { io::Error::other("invalid or unsupported network proxy") }

// The URL and its user info never go into errors, logs or the destination request.
fn basic(raw: &str) -> io::Result<String> {
    let mut bytes = Vec::new();
    let mut input = raw.bytes();
    while let Some(b) = input.next() {
        if b == b'%' {
            let mut hex = || input.next().and_then(|c| (c as char).to_digit(16)).ok_or_else(bad_proxy);
            bytes.push((hex()? * 16 + hex()?) as u8);
        } else { bytes.push(b); }
    }
    if !raw.contains(':') { bytes.push(b':'); }
    Ok(STANDARD.encode(bytes))
}

pub(crate) fn configured(host: &str, tls: bool) -> Option<String> {
    route(host, tls, |k| std::env::var(k).ok(), crate::proc::has_tailnet_interface)
}

// Peer sockets could always reach the home network directly. Choose that
// route before dialing. No DNS lookup of a public name to decide this.
// A local proxy may be the only way to resolve a userspace tailnet name.
// With a tailnet interface, route() already excluded those names.
fn private_peer(host: &str, proxy: &str) -> bool {
    const PRIVATE: &str = "10.0.0.0/8,172.16.0.0/12,192.168.0.0/16,100.64.0.0/10,169.254.0.0/16,fc00::/7,fe80::/10,.local";
    if !host.trim_end_matches('.').contains(['.', ':']) || excluded(host, PRIVATE) { return true }
    if !host.trim_end_matches('.').to_ascii_lowercase().ends_with(".ts.net") { return false }
    let addr = proxy.split_once("://").map_or(proxy, |(_, server)| server);
    let server = addr.trim_end_matches('/').rsplit('@').next().unwrap_or("");
    !server.parse::<Authority>().is_ok_and(|a| excluded(a.host().trim_matches(['[', ']']), ""))
}

pub(super) fn peer_proxy(host: &str, tls: bool) -> Option<String> {
    configured(host, tls).filter(|url| !private_peer(host, url))
}

// Direct is the default, so only keep destinations where the proxy won.
// Never store the proxy URL or credentials. A refusal ends only its own
// attempt. If both fail the proxy can explain a refusal or a sign-in page.
static PROXIED: LazyLock<Mutex<HashSet<(String, u16)>>> = LazyLock::new(Default::default);

pub(crate) async fn dial<T, E, F>(
    host: &str, port: u16, proxy: Option<String>, limit: Duration,
    direct: impl Future<Output = Result<TcpStream, E>>, handshake: impl Fn(Transport) -> F,
) -> Result<T, E>
where E: From<io::Error>, F: Future<Output = Result<T, E>> {
    if crate::copy::on() { return Err(io::Error::other("a hub on a copied log cannot open a connection").into()) }
    let until = tokio::time::Instant::now() + limit;
    let timeout = || E::from(io::Error::new(io::ErrorKind::TimedOut, format!("no connection in {} s", limit.as_secs())));
    let local = async {
        tokio::time::timeout_at(until, async {
            let tcp = direct.await?;
            let _ = tcp.set_nodelay(true);
            handshake(Transport::Plain(tcp)).await
        }).await.map_err(|_| timeout())?
    };
    let Some(url) = proxy else { return local.await };
    let via = async {
        tokio::time::timeout_at(until, async {
            let stream = tunnel(&url, host, port).await?;
            handshake(stream).await
        }).await.map_err(|_| timeout())?
    };
    let key = (host.to_ascii_lowercase(), port);
    let proxy_first = PROXIED.lock().unwrap().contains(&key);
    let (conn, proxied) = race(proxy_first, local, via).await?;
    if proxied != proxy_first {
        let mut saved = PROXIED.lock().unwrap();
        if proxied {
            if saved.len() >= 256 { saved.clear() }
            saved.insert(key);
        } else { saved.remove(&key); }
    }
    Ok(conn)
}

async fn race<T, E>(
    proxy_first: bool, direct: impl Future<Output = Result<T, E>>, proxy: impl Future<Output = Result<T, E>>,
) -> Result<(T, bool), E> {
    tokio::pin!(direct, proxy);
    // An immediate error starts the other route immediately. A silent
    // first attempt keeps its chance until the common deadline.
    let delay = Duration::from_secs(3);
    if proxy_first {
        if let Ok(result) = tokio::time::timeout(delay, &mut proxy).await {
            return match result {
                Ok(v) => Ok((v, true)),
                Err(reason) => direct.await.map(|v| (v, false)).map_err(|_| reason),
            };
        }
    } else if let Ok(result) = tokio::time::timeout(delay, &mut direct).await {
        return match result {
            Ok(v) => Ok((v, false)),
            Err(_) => proxy.await.map(|v| (v, true)),
        };
    }
    tokio::select! {
        result = &mut direct => match result {
            Ok(v) => Ok((v, false)),
            Err(_) => proxy.await.map(|v| (v, true)),
        },
        result = &mut proxy => match result {
            Ok(v) => Ok((v, true)),
            Err(reason) => direct.await.map(|v| (v, false)).map_err(|_| reason),
        }
    }
}

async fn tunnel(url: &str, host: &str, port: u16) -> io::Result<Transport> {
    let (scheme, address) = url.split_once("://").unwrap_or(("http", url));
    let secure = scheme.eq_ignore_ascii_case("https");
    if !secure && !scheme.eq_ignore_ascii_case("http") { return Err(bad_proxy()) }
    if address.len() > 8192 { return Err(bad_proxy()) }
    let address = address.trim_end_matches('/');
    if address.contains(['/', '?', '#', '\\']) { return Err(bad_proxy()) }
    let (auth, server) = match address.rsplit_once('@') {
        Some((raw, server)) => (format!("Proxy-Authorization: Basic {}\r\n", basic(raw)?), server),
        None => (String::new(), address),
    };
    let server: Authority = server.parse().map_err(|_| bad_proxy())?;
    if server.host().is_empty() { return Err(bad_proxy()) }
    let name = server.host().trim_start_matches('[').trim_end_matches(']');
    if name.is_empty() { return Err(bad_proxy()) }
    let proxy_port = if server.host() != server.as_str() { server.port_u16().ok_or_else(bad_proxy)? }
        else if secure { 443 } else { 1080 };
    let dest = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
    if host.is_empty() || host.contains('@') || dest.parse::<Authority>().is_err() { return Err(io::Error::other("invalid destination")) }
    let tcp = TcpStream::connect((name, proxy_port)).await.map_err(|_| io::Error::other("cannot reach the network proxy"))?;
    let _ = tcp.set_nodelay(true);
    let mut conn = if secure {
        let cfg = tokio::task::spawn_blocking(super::peerws::default_tls_config).await.map_err(|_| bad_proxy())?;
        let name = rustls::pki_types::ServerName::try_from(name.to_owned()).map_err(|_| bad_proxy())?;
        let stream = tokio_rustls::TlsConnector::from(cfg).connect(name, tcp).await
            .map_err(|_| io::Error::other("secure connection to the network proxy failed"))?;
        MaybeTlsStream::Rustls(stream)
    } else { MaybeTlsStream::Plain(tcp) };
    conn.write_all(format!("CONNECT {dest} HTTP/1.1\r\nHost: {dest}\r\n{auth}\r\n").as_bytes()).await?;
    conn.flush().await?;
    // Both protocols wait for us to speak first. Never send an upgrade or
    // service request into a proxy's login page, even if it says 200.
    let mut buf = vec![0u8; 16384];
    let mut used = 0usize;
    loop {
        let n = conn.read(&mut buf[used..]).await?;
        if n == 0 { return Err(io::Error::other("incomplete or oversized proxy reply")) }
        let from = used.saturating_sub(3);
        used += n;
        if !buf[from..used].windows(4).any(|w| w == b"\r\n\r\n") { continue }
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut r = httparse::Response::new(&mut headers);
        let parsed = r.parse(&buf[..used]);
        if r.code == Some(407) { return Err(io::Error::other("the network proxy requires sign-in")) }
        if r.code == Some(200) && r.headers.iter().any(|h| h.name.eq_ignore_ascii_case("content-type") && h.value.get(..9).is_some_and(|s| s.eq_ignore_ascii_case(b"text/html"))) {
            return Err(io::Error::other("the network proxy returned a web page instead of a connection"));
        }
        if !matches!(parsed, Ok(httparse::Status::Complete(end)) if end == used) || r.code != Some(200) {
            return Err(io::Error::other("the network proxy refused the connection"));
        }
        return Ok(conn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;
    // The host is synthetic. Only this loopback address can be contacted.
    async fn dial_peer(host: &str, port: u16, proxy: Option<String>, addr: std::net::SocketAddr) -> io::Result<Transport> {
        dial(host, port, proxy.filter(|url| !private_peer(host, url)), Duration::from_secs(5),
            TcpStream::connect(addr), |s| async { Ok(s) }).await
    }

    #[test]
    fn proxy_choice_matches_curl_and_keeps_userspace_tailscale() {
        let env = |k: &str| Some(match k {
            "https_proxy" => "secure", "HTTPS_PROXY" => "second", "HTTP_PROXY" => "unused",
            "ALL_PROXY" => "all", "no_proxy" => "example.test,10.0.0.0/8,2001:db8::/32",
            "NO_PROXY" => "*", _ => return None,
        }.to_owned());
        for host in ["127.0.0.1", "localhost", "::1", "example.test", "a.example.TEST.", "10.1.2.3", "2001:db8::1"] {
            assert!(route(host, true, env, || false).is_none());
        }
        for host in ["notexample.test", "11.0.0.1", "2001:db9::1", "box.tail.ts.net"] {
            assert_eq!(route(host, true, env, || false).as_deref(), Some("secure"));
            assert_eq!(route(host, false, env, || false).as_deref(), Some("all"));
        }
        assert!(route("box.tail.ts.net", true, env, || true).is_none());
        assert!(route("outside.test", true, |k| Some(if k == "NO_PROXY" { "*" } else if k == "no_proxy" { "" } else { "p" }.into()), || false).is_none());
        assert!(route("outside.test", false, |k| (k == "HTTP_PROXY").then(|| "p".into()), || false).is_none());
    }

    #[test]
    fn private_peer_routes_preserve_userspace_tailscale() {
        for host in ["10.1.2.3", "192.168.1.1", "172.31.255.255", "100.64.0.1", "100.127.255.255",
                     "fd7a:115c:a1e0::1", "fe80::2", "lab.LOCAL.", "box.lab.ts.net", "workstation"] {
            assert!(private_peer(host, "http://company.invalid:8080"), "{host}");
        }
        for host in ["100.63.255.255", "100.128.0.1", "172.32.0.1", "box.notlocal", "lab.local.invalid", "badts.net"] {
            assert!(!private_peer(host, "http://company.invalid:8080"), "{host}");
        }
        for proxy in ["127.0.0.1:1234", "http://[::1]:1234", "http://test:test@localhost:1234/"] {
            assert!(!private_peer("box.lab.ts.net", proxy));
        }
    }

    #[tokio::test]
    async fn private_peer_stays_connected_beside_a_refusing_proxy() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        tokio::time::timeout(Duration::from_secs(5), async {
            let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let env = |k: &str| (k == "http_proxy").then(|| format!("http://{}", proxy.local_addr().unwrap()));
            let peer = TcpListener::bind("127.0.0.1:0").await.unwrap();
            // Supply the private address's local test endpoint in place of DNS.
            let addr = peer.local_addr().unwrap();
            let url = route("public.invalid", false, env, || false).unwrap();
            let (refused, _) = tokio::join!(tunnel(&url, "public.invalid", addr.port()), async {
                let (mut s, _) = proxy.accept().await.unwrap();
                assert!(read_head(&mut s).await.starts_with("CONNECT public.invalid:"));
                s.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await.unwrap();
            });
            assert!(refused.is_err());
            let server = tokio::spawn(async move {
                let (s, _) = peer.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
                for _ in 0..2 {
                    let msg = ws.next().await.unwrap().unwrap();
                    ws.send(msg).await.unwrap();
                }
            });
            let s = dial_peer("192.168.1.5", addr.port(), route("192.168.1.5", false, env, || false), addr).await.unwrap();
            let (mut ws, _) = tokio_tungstenite::client_async(format!("ws://192.168.1.5:{}/far/ws", addr.port()), s).await.unwrap();
            for word in ["first", "second"] {
                let msg = Message::Text(word.into());
                ws.send(msg.clone()).await.unwrap();
                assert_eq!(ws.next().await.unwrap().unwrap(), msg);
            }
            server.await.unwrap();
            assert!(tokio::time::timeout(Duration::from_millis(100), proxy.accept()).await.is_err());
        }).await.unwrap();
    }

    async fn direct_still_works(scheme: &str) {
        let dead = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let host = "working.invalid";
        let env = |k: &str| (k == "ALL_PROXY").then(|| format!("{scheme}://{dead}"));
        let proxy = route(host, false, env, || false);
        assert_eq!(proxy.is_some(), scheme == "http");
        let conn = dial_peer(host, addr.port(), proxy, addr).await.unwrap();
        let (mut client, mut server) = (conn, listener.accept().await.unwrap().0);
        client.write_all(b"ok").await.unwrap();
        assert_eq!(server.read_u16().await.unwrap(), u16::from_be_bytes(*b"ok"));
    }

    #[tokio::test]
    async fn working_direct_socket_survives_a_dead_proxy() { direct_still_works("http").await }

    #[tokio::test]
    async fn working_direct_socket_survives_a_socks_proxy() { direct_still_works("socks5").await }

    #[tokio::test]
    async fn dropped_direct_then_remembered_tunnel_then_direct_again() {
        use std::time::Instant;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}");
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut s, _) = listener.accept().await.unwrap();
                assert!(read_head(&mut s).await.starts_with("CONNECT dropped.invalid:"));
                s.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
                tokio_tungstenite::accept_async(s).await.unwrap();
            }
            let (mut s, _) = listener.accept().await.unwrap();
            assert!(read_head(&mut s).await.starts_with("CONNECT dropped.invalid:"));
            s.write_all(b"HTTP/1.1 407 Sign in\r\n\r\n").await.unwrap();
            listener
        });
        let attempts = std::cell::Cell::new(0);
        for n in 1..=2 {
            let started = Instant::now();
            // A dropped SYN gives the caller no result while CONNECT is in flight.
            let silent = async {
                attempts.set(attempts.get() + 1);
                std::future::pending::<io::Result<TcpStream>>().await
            };
            dial("dropped.invalid", addr.port(), Some(url.clone()), Duration::from_secs(8), silent, |s| async move {
                tokio_tungstenite::client_async("ws://dropped.invalid/far/ws", s).await.map_err(io::Error::other)
            }).await.unwrap();
            eprintln!("R127 dropped direct, call {n}, through WS upgrade {:?}, direct attempts {}", started.elapsed(), attempts.get());
            assert_eq!(attempts.get(), 1);
            if n == 1 { assert!(started.elapsed() >= Duration::from_secs(3)); }
        }
        let direct = TcpListener::bind("127.0.0.1:0").await.unwrap();
        for _ in 0..2 {
            let tcp = TcpStream::connect(direct.local_addr().unwrap());
            dial("dropped.invalid", addr.port(), Some(url.clone()), Duration::from_secs(5), tcp,
                 |s| async { Ok(s) }).await.unwrap();
            direct.accept().await.unwrap();
        }
        let listener = tokio::time::timeout(Duration::from_secs(1), server).await.unwrap().unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(100), listener.accept()).await.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn slow_handshake_can_still_win_after_a_proxy_refusal() {
        let start = tokio::time::Instant::now();
        let direct = async { tokio::time::sleep(Duration::from_secs(4)).await; Ok("peer") };
        let proxy = async {
            assert!((3000..3010).contains(&start.elapsed().as_millis()));
            Err("407")
        };
        assert_eq!(race(false, direct, proxy).await, Ok(("peer", false)));
        for cached in [true, false] {
            assert_eq!(race(cached, async { Err::<(), _>("no route") }, async { Err("407") }).await, Err("407"));
        }
        assert!((4000..4010).contains(&start.elapsed().as_millis()));
    }

    async fn read_head(stream: &mut TcpStream) -> String {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            assert!(head.len() < 4096);
            head.push(stream.read_u8().await.unwrap());
        }
        String::from_utf8(head).unwrap()
    }

    #[tokio::test]
    async fn proxy_tunnel_carries_an_upgrade_without_forwarding_proxy_credentials() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://test:a%40b@{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let head = read_head(&mut s).await;
            assert!(head.starts_with("CONNECT peer.invalid:80 HTTP/1.1\r\nHost: peer.invalid:80\r\n"));
            assert!(head.contains(&format!("Proxy-Authorization: Basic {}\r\n", STANDARD.encode("test:a@b"))));
            s.write_all(b"HTTP/1.1 200 Connection established\r\n\r").await.unwrap();
            tokio::task::yield_now().await;
            s.write_all(b"\n").await.unwrap();
            use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
            let _ws = tokio_tungstenite::accept_hdr_async(s, |r: &Request, answer: Response| {
                assert_eq!(r.uri().path(), "/far/ws");
                assert!(!r.headers().contains_key("proxy-authorization"));
                Ok(answer)
            }).await.unwrap();
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            let s = tunnel(&url, "peer.invalid", 80).await.unwrap();
            let _ws = tokio_tungstenite::client_async("ws://peer.invalid/far/ws", s).await.unwrap();
            server.await.unwrap();
        }).await.unwrap();
    }

    // Separate processes so neither the proxy nor the copy flag affects another test.
    #[tokio::test]
    async fn parts_proxy_probe() {
        let Ok(mode) = std::env::var("BP_TEST_PARTS_PROXY") else { return };
        let copied = mode == "copy";
        assert_eq!(crate::copy::on(), copied);
        let parts = crate::mcpx::remote::Remote::new("https://parts.invalid/mcp").unwrap();
        let err = parts.about().await.unwrap_err().to_string();
        if copied {
            assert!(err.contains("copied log"));
            assert!(dial("peer.invalid", 443, None, Duration::from_secs(1),
                async { panic!("no copy dial") }, |s| async { Ok::<_, io::Error>(s) }).await.is_err());
        } else {
            assert!(err.contains("proxy requires sign-in") && !err.contains("private"));
        }
    }

    #[tokio::test]
    async fn parts_use_connect_and_a_copy_sends_nothing() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = format!("http://{}", listener.local_addr().unwrap());
        let serving = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let request = read_head(&mut s).await;
            assert!(request.starts_with("CONNECT parts.invalid:443 HTTP/1.1"));
            s.write_all(b"HTTP/1.1 407 private\r\n\r\n").await.unwrap();
            listener
        });
        for mode in ["normal", "copy"] {
            let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, std::env::current_exe().unwrap());
            c.args(["--exact", "net::proxy::tests::parts_proxy_probe", "--test-threads=1"])
                .env("BP_TEST_PARTS_PROXY", mode).env("BACKPLANE_COPY", if mode == "copy" { "1" } else { "0" })
                .env("https_proxy", &proxy).env("HTTPS_PROXY", &proxy).env_remove("no_proxy").env_remove("NO_PROXY");
            let output = tokio::task::spawn_blocking(move || c.output()).await.unwrap().unwrap();
            assert!(output.status.success() && String::from_utf8_lossy(&output.stdout).contains("parts_proxy_probe ... ok"),
                "{mode}: {}", String::from_utf8_lossy(&output.stdout));
        }
        let listener = tokio::time::timeout(Duration::from_secs(3), serving).await.unwrap().unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(100), listener.accept()).await.is_err());
    }

    #[tokio::test]
    async fn proxy_refusal_is_final_and_private() {
        for response in [
            "HTTP/1.1 407 private\r\n\r\n", "HTTP/1.1 403 private\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n",
            "HTTP/1.1 200 incomplete",
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://test:private@{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut s, _) = listener.accept().await.unwrap();
                assert!(read_head(&mut s).await.starts_with("CONNECT [2001:db8::1]:443 "));
                s.write_all(response.as_bytes()).await.unwrap();
                s.shutdown().await.unwrap();
                let mut rest = Vec::new();
                s.read_to_end(&mut rest).await.unwrap();
                assert!(rest.is_empty());
            });
            let direct = async { Err(io::Error::other("direct failed")) };
            let err = dial("2001:db8::1", 443, Some(url), Duration::from_secs(5), direct,
                |s| async { Ok(s) }).await.unwrap_err();
            assert!(!err.to_string().contains("private"));
            assert_eq!(err.to_string().contains("sign-in"), response.contains("407"));
            assert_eq!(err.to_string().contains("web page"), response.contains("text/html"));
            assert_eq!(err.to_string().contains("refused"), response.contains("403"));
            server.await.unwrap();
        }
        for invalid in ["socks5://user:private@x", "http://user:private@x:bad", "http://user:%zz@x"] {
            assert_eq!(tunnel(invalid, "peer.invalid", 443).await.unwrap_err().to_string(), "invalid or unsupported network proxy");
        }
    }
}
