//! server/botnet's peer side: names and ids, secrets kept as files under <home>/secrets/peers, signed
//! requests out (curl with the signed headers on stdin and the body from a 0600 file, so a secret never reaches
//! argv or a log), and verifying signed requests in. Nothing here talks to the hub.
use super::sign;
use std::{path::{Path, PathBuf}, process::Stdio};
use tokio::io::AsyncWriteExt;

/// A reply from a peer: curl printed the body, then a line with the status code. Code 0: no request was made.
pub struct Resp { pub code: u16, pub body: String }

fn idc(c: char) -> bool { c.is_ascii_alphanumeric() || c == '-' || c == '_' }
/// An id that may name a file: letters, digits, - and _ (no dots, no slashes), 1 to 80 of them.
pub fn safe(id: &str) -> bool { !id.is_empty() && id.chars().count() <= 80 && id.chars().all(idc) }
/// A name another machine told us, kept to letters, digits, . - _ (so it can never hide an @ or a path), at most 40.
pub fn clean(s: &str) -> String { s.chars().filter(|c| idc(*c) || *c == '.').take(40).collect() }
/// An address we may send to: http(s), printable, no spaces, not too long.
pub fn url_ok(u: &str) -> bool { (u.starts_with("http://") || u.starts_with("https://")) && u.chars().count() <= 300 && u.chars().all(|c| (c as u32) > 32 && (c as u32) < 127) }
pub fn url_base(u: &str) -> &str { u.strip_suffix('/').unwrap_or(u) }

pub fn peer_path(home: &Path, id: &str) -> PathBuf { home.join("secrets/peers").join(id) }
pub fn mkdir(path: &Path) { use crate::plat::fs::DirBuilderExt; let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path); }
/// A file only its owner reads (0600, set before anything is written).
pub fn write_secret(path: &Path, text: &str) -> bool { write_secret_bytes(path, text.as_bytes()) }
pub fn write_secret_bytes(path: &Path, bytes: &[u8]) -> bool {
    use std::io::Write; use crate::plat::fs::OpenOptionsExt;
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let ok = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).and_then(|mut f| f.write_all(bytes).and_then(|_| f.sync_all())).is_ok();
    ok && crate::plat::fs::rename(&tmp, path).is_ok()
}
/// 64 hex digits: 32 random bytes.
pub fn fresh_secret() -> String { hex::encode(super::pairing::urandom(32)) }
/// A linked machine's secret, kept as {"secret": hex}.
pub fn peer_save(home: &Path, id: &str, secret: &str) -> bool {
    if !safe(id) { return false }
    mkdir(&home.join("secrets")); mkdir(&home.join("secrets/peers"));
    write_secret(&peer_path(home, id), &serde_json::json!({"secret": secret}).to_string())
}
/// A linked machine's secret; "" when there is none.
pub fn peer_secret(home: &Path, id: &str) -> String {
    if !safe(id) { return String::new() }
    std::fs::read_to_string(peer_path(home, id)).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|j| j["secret"].as_str().map(str::to_string)).unwrap_or_default()
}
pub fn peer_forget(home: &Path, id: &str) { if safe(id) { let _ = std::fs::remove_file(peer_path(home, id)); } }

/// Bn.check for a linked machine's request: the replay key of a genuine one ("" when it is not): fresh, matching,
/// compared in constant time. `key` names what was signed for (the peer id).
pub fn check_peer(secret: &str, now: u64, key: &str, ts: &str, sig: &str, body: &str) -> String {
    if secret.is_empty() || sig.is_empty() { return String::new() }
    let Some(ts) = (!ts.is_empty() && ts.bytes().all(|b| b.is_ascii_digit())).then(|| ts.parse::<u64>().ok()).flatten() else { return String::new() };
    if sign::check(secret, now, ts, body, sig) { format!("{key}:s:{sig}") } else { String::new() }
}

pub fn headers(peer: &str, now: u64, sig: &str) -> String {
    format!("X-Backplane-Peer: {peer}\nX-Backplane-Timestamp: {now}\nX-Backplane-Signature: {sig}\nContent-Type: application/json\n")
}
/// No redirects, http(s) only, bounded time and size; POST sends the body from `file`.
pub fn args(post_file: Option<&Path>, url: &str) -> Vec<String> {
    let mut a: Vec<String> = ["-sS", "--proto", "=http,https", "-m", "15", "--max-filesize", "1048576", "-X", if post_file.is_some() { "POST" } else { "GET" }, "-H", "@-"].map(String::from).into();
    if let Some(f) = post_file { a.push("--data-binary".into()); a.push(format!("@{}", f.display())) }
    a.extend(["-w", "\n%{http_code} %header{retry-after}", "--url"].map(String::from)); a.push(url.into()); a
}
/// Under the text of a 429 that says how long to wait: this and the seconds.
pub(super) const RETRY_AFTER: &str = "Retry-After: ";
fn parse_resp(out: &[u8]) -> Resp {
    let t = String::from_utf8_lossy(out); let t = t.as_ref();
    let Some((body, end)) = t.rsplit_once('\n') else { return Resp { code: 0, body: t.to_string() } };
    // (a curl from before `%header{}` prints that as it stands)
    let (code, wait) = end.trim().split_once(' ').unwrap_or((end.trim(), ""));
    let code = code.parse().unwrap_or(0); let mut body = body.to_string();
    if code == 429 { if let Ok(s) = wait.trim().parse::<u64>() { body += &format!("\n{RETRY_AFTER}{s}") } }
    Resp { code, body }
}
// Only advertise on direct signed POSTs. Tunnel replies are UTF-8 JSON,
// and older hubs may answer an offer with the original uncompressed body.
pub(super) const ENCODINGS: &str = "bp-rows1, gzip";
pub(super) fn encoding_offer() -> String { format!("Accept-Encoding: {ENCODINGS}\n") }
pub(super) fn peer_response(out: &[u8]) -> Resp {
    let rows = out.starts_with(super::peerpack::ROW_MAGIC);
    if !rows && !out.starts_with(&[0x1f, 0x8b]) { return parse_resp(out) }
    use std::io::Read;
    let bad = || Resp { code: 0, body: String::new() };
    let Some(at) = out.iter().rposition(|&x| x == b'\n') else { return bad() };
    let mut body = if rows {
        let Some(bytes) = super::peerpack::read_http_rows(&out[..at]) else { return bad() };
        bytes
    } else {
        let mut decoder = flate2::bufread::GzDecoder::new(&out[..at]);
        let mut bytes = Vec::new();
        if (&mut decoder).take((1 << 20) + 1).read_to_end(&mut bytes).is_err()
            || !decoder.into_inner().is_empty() { return bad() }
        bytes
    };
    if body.len() > 1 << 20 || std::str::from_utf8(&body).is_err() { return bad() }
    body.extend_from_slice(&out[at..]);
    parse_resp(&body)
}

/// Encode only a successful JSON response on an authenticated owner route.
/// Keep the original reply when the coded body and headers cannot save any bytes.
pub(crate) fn compress_reply(r: &mut crate::api::HttpReply, accept: &str) {
    if !matches!(accept, "gzip" | ENCODINGS) || r.status != "200 OK" || r.ctype != "application/json"
        || !(512..=1<<20).contains(&r.body.len()) || !r.extra.is_empty() { return }
    use std::io::Write;
    let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    if z.write_all(&r.body).is_err() { return }
    let Ok(mut compressed) = z.finish() else { return };
    let mut headers = "Content-Encoding: gzip\r\nVary: Accept-Encoding\r\n";
    if accept == ENCODINGS {
        let row_headers = "Content-Encoding: bp-rows1\r\nVary: Accept-Encoding\r\n";
        if let Some(rows) = super::peerpack::http_rows(&r.body) {
            if rows.len() + row_headers.len() < compressed.len() + headers.len() {
                headers = row_headers;
                compressed = rows;
            }
        }
    }
    if compressed.len() + headers.len() < r.body.len() {
        r.extra = headers.into();
        r.body = compressed;
    }
}

/// curl with its headers on stdin; stderr dropped; none from a hub on a copied log.
pub async fn curl(args: Vec<String>, headers: String) -> Resp {
    if super::super::copy::on() { return Resp { code: 0, body: "a hub on a copied log does not run curl".into() } }
    let Ok(mut c) = crate::proc::tokio_cmd(crate::proc::Kind::Net, "curl").args(&args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn() else { return Resp { code: 0, body: "curl is not installed".into() } };
    if let Some(mut i) = c.stdin.take() { let _ = i.write_all(headers.as_bytes()).await; }
    match c.wait_with_output().await { Ok(o) if headers.ends_with(&encoding_offer()) => peer_response(&o.stdout), Ok(o) => parse_resp(&o.stdout), Err(_) => Resp { code: 0, body: String::new() } }
}
/// A request to a linked machine, signed with its secret (POST with the body, or GET over the empty body); code 0
/// when it could not be made.
pub async fn signed(home: &Path, url: &str, peer: &str, secret: &str, now: u64, path: &str, post: bool, body: &str) -> Resp {
    if !url_ok(url) || secret.is_empty() { return Resp { code: 0, body: "no secret, or not an http address".into() } }
    // persistent hub-to-hub binary WS (net/peerws.rs): zero curl, zero temp file, zero fsync when connected
    if post && matches!(path, "/far/rpc" | "/far/push" | "/far/log") {
        if let Some((code, body)) = super::peerws::call(home, peer, path, body).await { return Resp { code, body } }
    }
    web(home, url, peer, secret, now, path, post, body).await
}
/// Curl reads this private file once. Keep it until the request finishes or is cancelled.
/// Only persistent secrets need write_secret's sync and rename.
struct BodyFile(PathBuf);
impl Drop for BodyFile {
    fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); }
}

fn create_body(path: PathBuf, write: impl FnOnce(std::fs::File) -> std::io::Result<()>) -> std::io::Result<BodyFile> {
    use crate::plat::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
    let guard = BodyFile(path); // Only remove a file we created, including after a short write.
    write(file)?; // The writer closes the file before curl opens it, including on Windows.
    Ok(guard)
}

fn body_file(home: &Path, body: &str) -> Result<BodyFile, Resp> {
    use std::io::Write;
    let dir = home.join("secrets/tmp");
    mkdir(&dir);
    let path = dir.join(hex::encode(super::pairing::urandom(8)));
    create_body(path, |mut f| f.write_all(body.as_bytes()))
        .map_err(|_| Resp { code: 0, body: "could not keep the body".into() })
}

/// `signed` without the socket: sent once.
pub async fn web(home: &Path, url: &str, peer: &str, secret: &str, now: u64, path: &str, post: bool, body: &str) -> Resp {
    if !url_ok(url) || secret.is_empty() { return Resp { code: 0, body: "no secret, or not an http address".into() } }
    let target = format!("{}{path}", url_base(url));
    let sig = sign::header(secret, now, body);
    // a linked machine this hub cannot reach, polling it (net/alwayson/tunnel.rs): the call goes back over its poll instead
    if path != "/far/tunnel" {
        if let Some((code, body)) = super::alwayson::tunnel::ends().call(peer, if post { "POST" } else { "GET" }, path, &headers(peer, now, &sig), if post { body } else { "" }).await { return Resp { code, body } }
    }
    if !post { return curl(args(None, &target), headers(peer, now, &sig)).await }
    let file = match body_file(home, body) { Ok(f) => f, Err(r) => return r };
    let mut h = headers(peer, now, &sig);
    if matches!(path, "/far/rpc" | "/far/log" | "/far/push") { h.push_str(&encoding_offer()); }
    curl(args(Some(&file.0), &target), h).await
}
/// A signed request to a peer whose secret is in its file.
pub async fn to_peer(home: &Path, url: &str, peer: &str, now: u64, path: &str, post: bool, body: &str) -> Resp {
    signed(home, url, peer, &peer_secret(home, peer), now, path, post, body).await
}
/// An unsigned POST of a JSON body (the pairing request and its poll: a machine code, not a signature, admits them); code 0
/// when it could not be made.
pub async fn post_json(home: &Path, url: &str, body: &str) -> Resp {
    if !url_ok(url) { return Resp { code: 0, body: "not an http address".into() } }
    let file = match body_file(home, body) { Ok(f) => f, Err(r) => return r };
    let mut a = args(Some(&file.0), url); a.insert(a.len() - 2, "-m".into()); a.insert(a.len() - 2, "10".into());
    curl(a, "Content-Type: application/json\n".into()).await
}

/// Where other machines reach this hub: BACKPLANE_URL when set, else (when tailnet is enabled) its MagicDNS name on the tailnet (the hub listens there
/// on the same port) or the https address `tailscale serve` gives a hub listening only on loopback, else its listen address.
pub async fn url_here(tailnet: bool, host: &str, port: u16) -> String {
    url_here_with(&std::env::var("BACKPLANE_URL").unwrap_or_default(), tailnet, host, port, tailscale_dns, || served_url(port)).await
}
async fn url_here_with<D, DFut, S, SFut>(env: &str, tailnet: bool, host: &str, port: u16, fetch_dns: D, fetch_serve: S) -> String
where
    D: FnOnce() -> DFut,
    DFut: std::future::Future<Output = String>,
    S: FnOnce() -> SFut,
    SFut: std::future::Future<Output = String>,
{
    let dns = if env.trim().is_empty() && tailnet { fetch_dns().await } else { String::new() };
    let serve = if env.trim().is_empty() && tailnet && dns.is_empty() && super::machines::loopback(&format!("http://{host}")) { fetch_serve().await } else { String::new() };
    choose_url(env, tailnet, &dns, &serve, host, port)
}
/// The pure choice of `url_here`: `env` BACKPLANE_URL, `dns` the MagicDNS name ("" none), `serve` the https address `tailscale serve` maps to this port ("" none).
pub fn choose_url(env: &str, tailnet: bool, dns: &str, serve: &str, host: &str, port: u16) -> String {
    if !env.trim().is_empty() { return env.trim().to_string() }
    if tailnet && !dns.is_empty() { return format!("http://{dns}:{port}") }
    if tailnet && !serve.is_empty() { return serve.to_string() }
    format!("http://{host}:{port}")
}
/// The https address `tailscale serve` has for this port ("" when none, or no tailscale); asked at most every 30 seconds.
pub(crate) async fn served_url(port: u16) -> String {
    if crate::copy::on() { return String::new() }
    static LAST: std::sync::Mutex<Option<(std::time::Instant, u16, String)>> = std::sync::Mutex::new(None);
    if let Some((t, p, u)) = LAST.lock().unwrap().clone() { if p == port && t.elapsed() < std::time::Duration::from_secs(30) { return u } }
    let out = tokio::time::timeout(std::time::Duration::from_secs(5), crate::proc::tokio_cmd(crate::proc::Kind::Net, "tailscale").args(["serve", "status", "--json"]).stderr(Stdio::null()).kill_on_drop(true).output()).await;
    let u = match out { Ok(Ok(o)) if o.status.success() => super::tailnet::serve(&String::from_utf8_lossy(&o.stdout), &port.to_string()), _ => String::new() };
    *LAST.lock().unwrap() = Some((std::time::Instant::now(), port, u.clone())); u
}
/// Self.DNSName of `tailscale status --json`, without the trailing dot; "" when there is none.
pub async fn tailscale_dns() -> String {
    if crate::copy::on() { return String::new() }
    let Ok(o) = tokio::time::timeout(std::time::Duration::from_secs(5), crate::proc::tokio_cmd(crate::proc::Kind::Net, "tailscale").args(["status", "--json"]).stderr(Stdio::null()).kill_on_drop(true).output()).await else { return String::new() };
    let Ok(o) = o else { return String::new() };
    serde_json::from_slice::<serde_json::Value>(&o.stdout).ok().and_then(|j| j["Self"]["DNSName"].as_str().map(|s| s.trim_end_matches('.').to_string())).unwrap_or_default()
}
fn name_with(env: Option<&str>, host: impl FnOnce() -> String) -> String {
    if let Some(e) = env.map(str::trim).filter(|e| !e.is_empty()) { return clean(e) }
    clean(&host())
}
/// This machine's name for others: BACKPLANE_NAME, else its host name (read in-process, never spawning `hostname`:
/// `GET /` and `GET /pair` call this on every request, #1607).
pub async fn name() -> String { name_now() }
pub(crate) fn name_now() -> String {
    name_with(std::env::var("BACKPLANE_NAME").ok().as_deref(), crate::plat::hub::hostname)
}

/// An unsigned POST with no body (tests: a route that must refuse it).
#[cfg(test)]
pub async fn plain(url: &str) -> Resp {
    if !url_ok(url) { return Resp { code: 0, body: "not an http address".into() } }
    let a = ["-sS", "--proto", "=http,https", "-m", "15", "--max-filesize", "65536", "-X", "POST", "-H", "@-", "-w", "\n%{http_code}", "--url"].map(String::from).into_iter().chain([url.to_string()]).collect();
    curl(a, "Content-Length: 0\n".into()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(tag: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("botnet-{tag}")) }

    #[test] fn peer_secrets_are_files_only_the_owner_reads() {
        use crate::plat::fs::PermissionsExt;
        let h = tmp("sec"); let s = fresh_secret();
        assert_eq!(s.len(), 64);
        assert!(peer_save(&h, "p1", &s) && !peer_save(&h, "../p1", &s));
        assert_eq!(peer_secret(&h, "p1"), s);
        assert_eq!(crate::plat::fs::mode_bits(std::fs::metadata(peer_path(&h, "p1")).unwrap().permissions().mode() & 0o777, 0o600), 0o600);
        assert_eq!(crate::plat::fs::mode_bits(std::fs::metadata(h.join("secrets/peers")).unwrap().permissions().mode() & 0o777, 0o700), 0o700);
        assert_eq!(peer_secret(&h, "../p1"), "");
        peer_forget(&h, "p1"); assert_eq!(peer_secret(&h, "p1"), "");
    }
    #[test] fn peer_save_still_replaces_via_the_durable_writer() {
        let home = tmp("replace");
        assert!(peer_save(&home, "p1", "old"));
        // Block write_secret_bytes' staging file. A direct write would overwrite the old secret.
        let stage = peer_path(&home, "p1").with_extension(format!("tmp{}", std::process::id()));
        std::fs::create_dir(&stage).unwrap();
        assert!(!peer_save(&home, "p1", "new"));
        assert_eq!(peer_secret(&home, "p1"), "old");
        std::fs::remove_dir(stage).unwrap();
        assert!(peer_save(&home, "p1", "new"));
        assert_eq!(peer_secret(&home, "p1"), "new");
    }

    #[test] fn body_is_private_complete_closed_and_removed_on_drop() {
        let home = tmp("body");
        for text in ["", "first\0second\nπ", &"x".repeat(1 << 20)] {
            let body = body_file(&home, text).ok().unwrap();
            let path = body.0.clone();
            #[cfg(unix)] {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            }
            #[cfg(windows)] {
                use std::os::windows::fs::OpenOptionsExt;
                drop(std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap());
            }
            assert_eq!(std::fs::read(&path).unwrap(), text.as_bytes());
            drop(body);
            assert!(!path.exists());
        }
    }

    #[test] fn failed_body_write_removes_only_its_own_file() {
        use std::io::Write;
        let home = tmp("short");
        let path = home.join("body");
        assert!(create_body(path.clone(), |mut f| {
            f.write_all(b"partial")?;
            Err(std::io::ErrorKind::StorageFull.into())
        }).is_err());
        assert!(!path.exists());
        std::fs::write(&path, b"existing").unwrap();
        assert!(create_body(path.clone(), |_| panic!("collision")).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"existing");
    }

    #[tokio::test] async fn body_failure_stops_both_posts_before_curl() {
        let home = tmp("blocked");
        std::fs::write(home.join("secrets"), b"blocked").unwrap();
        let url = "http://127.0.0.1:1";
        for r in [post_json(&home, url, "x").await, web(&home, url, "peer", "test", 1, "/far/rpc", true, "x").await] {
            assert_eq!((r.code, r.body.as_str()), (0, "could not keep the body"));
        }
    }

    #[tokio::test] async fn curl_reads_body_and_cleanup_survives_failure_and_cancellation() {
        use tokio::io::AsyncReadExt;
        let home = tmp("post");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let count = || std::fs::read_dir(home.join("secrets/tmp")).unwrap().count();
        for signed in [false, true] {
            for outcome in ["success", "disconnect", "cancel"] {
                let call = async {
                    if signed { web(&home, &url, "peer", "test", 1, "/far/rpc", true, "payload").await }
                    else { post_json(&home, &url, "payload").await }
                };
                let receive = async {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut request = Vec::new();
                    while !request.ends_with(b"\r\n\r\npayload") {
                        assert_ne!(socket.read_buf(&mut request).await.unwrap(), 0);
                    }
                    assert_eq!(count(), 1);
                    if outcome == "success" {
                        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").await.unwrap();
                    }
                    socket
                };
                let mut call = Box::pin(call);
                let socket = tokio::select! {
                    socket = receive => socket,
                    _ = &mut call => panic!("curl ended before the body arrived"),
                };
                if outcome == "cancel" { drop(call); }
                else {
                    drop(socket);
                    assert_eq!(call.await.code, if outcome == "success" { 200 } else { 0 });
                }
                assert_eq!(count(), 0, "{outcome}");
            }
        }
    }
    #[test] fn bot_check_peer_accepts_only_fresh_matching_signatures() {
        let s = fresh_secret(); let body = "{\"a\":1}";
        let sig = sign::header(&s, 1000, body);
        assert_eq!(check_peer(&s, 1000, "p1", "1000", &sig, body), format!("p1:s:{sig}"));
        assert_eq!(check_peer(&s, 1400, "p1", "1000", &sig, body), "", "stale");
        assert_eq!(check_peer(&s, 1000, "p1", "1000", &sig, "{}"), "", "another body");
        assert_eq!(check_peer("", 1000, "p1", "1000", &sig, body), "", "no secret lets nothing in");
        assert_eq!(check_peer(&s, 1000, "p1", "1000", "", body), "");
        assert_eq!(check_peer(&s, 1000, "p1", "10x0", &sig, body), "", "a timestamp that is not digits");
        assert_eq!(check_peer(&s, 1000, "p1", "", &sig, body), "");
    }
    #[test] fn a_429_keeps_how_long_it_says_to_wait() {
        let r = |o: &str| { let r = parse_resp(o.as_bytes()); (r.code, r.body) };
        assert_eq!(r("busy\n429 30"), (429, "busy\nRetry-After: 30".into())); assert_eq!(r("busy\n429 "), (429, "busy".into()));
        assert_eq!(r("busy\n429 %header{retry-after}"), (429, "busy".into())); assert_eq!(r("{}\n200 "), (200, "{}".into())); assert_eq!(r("{}\n503 5"), (503, "{}".into()));
    }
    #[test] fn bot_curl_args_keep_secrets_off_argv() {
        let a = args(Some(Path::new("/h/secrets/tmp/x")), "http://h:1/far/rpc");
        assert!(a.contains(&"@-".to_string()) && a.contains(&"--data-binary".to_string()) && a.contains(&"@/h/secrets/tmp/x".to_string()));
        assert_eq!(a.last().unwrap(), "http://h:1/far/rpc");
        assert!(!a.iter().any(|x| x.contains("sha256=") || x.contains("X-Backplane")));
        assert_eq!(headers("p1", 5, "sha256=ab"), "X-Backplane-Peer: p1\nX-Backplane-Timestamp: 5\nX-Backplane-Signature: sha256=ab\nContent-Type: application/json\n");
        assert!(args(None, "http://h").contains(&"GET".to_string()));
    }
}
