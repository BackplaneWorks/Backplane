//! GET /webimg?url=: a picture a document shows from the web (a README's badges and screenshots), fetched by the hub and kept on its disk, so
//! every client draws it from the hub as it draws a file's (`/img`) and the web is asked once a day, not on every page. Only pictures come back
//! (PNG, JPEG, GIF, WebP, SVG by their first bytes); an address on this machine or its network is refused, as is anything but http(s).
use crate::{api::{Fut, HttpHandler, HttpReply}, auth::Req, hub::Hub};
use sha2::{Digest, Sha256};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs},
    path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicU64, Ordering}},
    time::{Duration, Instant, SystemTime},
};

pub const MAX_BYTES: u64 = 16 << 20;
const MAX_URL_LEN: usize = 4096;
const MAX_REDIRECTS: usize = 5;
const TOTAL_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_HEADER_BYTES: u64 = 64 << 10;
/// A kept picture is fresh this long; after it, it is fetched again and the old copy served if the web does not answer.
const FRESH: Duration = Duration::from_secs(24 * 3600);
/// A failed fetch is not tried again for this long.
const FAILED: Duration = Duration::from_secs(10 * 60);
/// The most kept, oldest dropped first.
const KEEP_BYTES: u64 = 256 << 20;

static NEXT_TMP: AtomicU64 = AtomicU64::new(1);

const PROXY_ENV_VARS: &[&str] = &[
    "http_proxy", "HTTP_PROXY",
    "https_proxy", "HTTPS_PROXY",
    "all_proxy", "ALL_PROXY",
    "no_proxy", "NO_PROXY",
];

fn err(status: &'static str, msg: &str) -> HttpReply {
    HttpReply {
        status,
        ctype: "text/plain; charset=utf-8".into(),
        extra: format!("Cache-Control: private, no-store\r\n{}", super::serve::MEDIA_SECURITY_HEADERS),
        body: msg.as_bytes().to_vec(),
    }
}

pub struct WebImg;
impl HttpHandler for WebImg {
    fn routes(&self) -> &'static [&'static str] { &["/webimg"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, req: &'a Req) -> Fut<'a, HttpReply> {
        Box::pin(async move {
            let url = super::fm::from_uri(&req.param("url"));
            if !allowed(&url) { return err("400 Bad Request", "not a web picture") }
            let dir = hub.cfg.home.join("cache").join("webimg");
            match tokio::task::spawn_blocking(move || get(&dir, &url)).await {
                Ok(Some((ct, body))) => HttpReply {
                    status: "200 OK",
                    ctype: ct.into(),
                    extra: format!("Cache-Control: private, max-age=86400\r\n{}", super::serve::MEDIA_SECURITY_HEADERS),
                    body,
                },
                _ => err("404 Not Found", "the picture could not be fetched"),
            }
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scheme { Http, Https }

impl Scheme {
    fn as_str(self) -> &'static str {
        match self { Self::Http => "http", Self::Https => "https" }
    }
    fn default_port(self) -> u16 {
        match self { Self::Http => 80, Self::Https => 443 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Host {
    Ip(IpAddr),
    Domain(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedUrl {
    scheme: Scheme,
    host: Host,
    port: u16,
    path: String,
    query: Option<String>,
}

impl ParsedUrl {
    fn authority(&self) -> String {
        let host_s = match &self.host {
            Host::Ip(IpAddr::V6(v6)) => format!("[{v6}]"),
            Host::Ip(IpAddr::V4(v4)) => v4.to_string(),
            Host::Domain(d) => d.clone(),
        };
        if self.port == self.scheme.default_port() {
            host_s
        } else {
            format!("{host_s}:{}", self.port)
        }
    }

    fn request_url(&self) -> String {
        match &self.query {
            Some(q) => format!("{}://{}{}{q}", self.scheme.as_str(), self.authority(), self.path),
            None => format!("{}://{}{}", self.scheme.as_str(), self.authority(), self.path),
        }
    }
}

/// True only for globally routable public IPv4 and IPv6 addresses.
/// Rejects loopback, private/RFC 1918, CGNAT/Tailscale, link-local/metadata, `0.0.0.0/8`,
/// multicast, reserved/broadcast, documentation, benchmarking, ULA, IPv4-mapped IPv6,
/// NAT64 (`64:ff9b::/96` & `64:ff9b:1::/48`), IPv4-compatible (`::/96`), Teredo, and 6to4.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => is_public_v4(v),
        IpAddr::V6(v) => is_public_v6(v),
    }
}

fn is_public_v4(v: Ipv4Addr) -> bool {
    let [a, b, c, _] = v.octets();
    !(a == 0 // 0.0.0.0/8 "this network" & unspecified (RFC 1122)
        || a == 10 // 10.0.0.0/8 private (RFC 1918)
        || (a == 100 && (64..=127).contains(&b)) // 100.64.0.0/10 CGNAT / Tailscale (RFC 6598)
        || a == 127 // 127.0.0.0/8 loopback (RFC 1122)
        || (a == 169 && b == 254) // 169.254.0.0/16 link-local / cloud metadata (RFC 3927)
        || (a == 172 && (16..=31).contains(&b)) // 172.16.0.0/12 private (RFC 1918)
        || (a == 192 && b == 0 && c == 0) // 192.0.0.0/24 IETF protocol assignments (RFC 6890)
        || (a == 192 && b == 0 && c == 2) // 192.0.2.0/24 TEST-NET-1 documentation (RFC 5737)
        || (a == 192 && b == 88 && c == 99) // 192.88.99.0/24 deprecated 6to4 relay (RFC 7526)
        || (a == 192 && b == 168) // 192.168.0.0/16 private (RFC 1918)
        || (a == 198 && (b == 18 || b == 19)) // 198.18.0.0/15 benchmarking (RFC 2544)
        || (a == 198 && b == 51 && c == 100) // 198.51.100.0/24 TEST-NET-2 documentation (RFC 5737)
        || (a == 203 && b == 0 && c == 113) // 203.0.113.0/24 TEST-NET-3 documentation (RFC 5737)
        || a >= 224) // 224.0.0.0/4 multicast + 240.0.0.0/4 reserved + 255.255.255.255 broadcast
}

fn is_public_v6(v: Ipv6Addr) -> bool {
    // Unpack IPv4-mapped IPv6 (::ffff:0:0/96) explicitly; non-globally-routable per RFC 6890.
    if v.to_ipv4_mapped().is_some() {
        return false;
    }
    let s = v.segments();
    // NAT64 well-known prefix (64:ff9b::/96, RFC 6052) and local-use (64:ff9b:1::/48, RFC 8215).
    if s[0] == 0x0064 && s[1] == 0xff9b && (s[2..6] == [0, 0, 0, 0] || s[2] == 0x0001) {
        return false;
    }
    // Deprecated IPv4-compatible (::/96) and IPv4-translated (::ffff:0:0:0/96).
    if s[0..6] == [0, 0, 0, 0, 0, 0] || (s[0..4] == [0, 0, 0, 0] && s[4] == 0xffff && s[5] == 0) {
        return false;
    }
    // Only IANA Global Unicast (2000::/3) is globally routable. This excludes loopback (::1),
    // unspecified (::), ULA (fc00::/7), link-local (fe80::/10), site-local (fec0::/10),
    // multicast (ff00::/8), discard-only (100::/64), SRv6 (5f00::/16), and unallocated space.
    if (s[0] & 0xe000) != 0x2000 {
        return false;
    }
    // Exclude non-public special-purpose sub-ranges within 2000::/3 (RFC 6890 / IANA):
    // - 2001::/23      IETF protocol assignments (Teredo 2001::/32, benchmarking 2001:2::/48, ORCHID)
    // - 2001:db8::/32  Documentation (RFC 3849)
    // - 2002::/16      6to4 (RFC 3056, embeds IPv4)
    // - 3fff::/20      Documentation (RFC 9637)
    if s[0] == 0x2001 && ((s[1] & 0xfe00) == 0x0000 || s[1] == 0x0db8) {
        return false;
    }
    if s[0] == 0x2002 {
        return false;
    }
    if s[0] == 0x3fff && (s[1] & 0xf000) == 0x0000 {
        return false;
    }
    true
}

fn has_bad_url_chars(s: &str) -> bool {
    s.bytes().any(|b| b <= 0x20 || b == 0x7f) || s.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn parse_port(s: &str) -> Option<u16> {
    if s.is_empty() || s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u16>().ok().filter(|&p| p > 0)
}

/// True if a label could be parsed as a numeric component by `inet_aton` / WHATWG IPv4 parsing
/// (decimal digits, octal with leading 0, or `0x`/`0X` hex digits).
fn is_ipv4_numeric_label(label: &str) -> bool {
    if label.is_empty() {
        return false;
    }
    if label.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    if let Some(hex) = label.strip_prefix("0x").or_else(|| label.strip_prefix("0X")) {
        return !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    false
}

/// Parse and strictly validate an http(s) URL without performing DNS resolution.
/// Rejects non-http(s) schemes, control/whitespace, userinfo, backslashes/percent-encoding in authority,
/// IPv6 zone IDs, invalid ports, trailing/leading/empty host labels, non-canonical IPv4 literals,
/// private/local hostnames, and non-public IP literals.
fn parse_url(url: &str) -> Option<ParsedUrl> {
    if url.is_empty() || url.len() > MAX_URL_LEN || has_bad_url_chars(url) {
        return None;
    }
    let (scheme, rest) = if url.len() >= 8 && url.is_char_boundary(8) && url[..8].eq_ignore_ascii_case("https://") {
        (Scheme::Https, &url[8..])
    } else if url.len() >= 7 && url.is_char_boundary(7) && url[..7].eq_ignore_ascii_case("http://") {
        (Scheme::Http, &url[7..])
    } else {
        return None;
    };

    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let auth = &rest[..auth_end];
    let tail = &rest[auth_end..];
    if auth.is_empty() || auth.contains('@') || auth.contains('\\') || auth.contains('%') {
        return None;
    }

    let (host, port) = if let Some(after_open) = auth.strip_prefix('[') {
        let close = after_open.find(']')?;
        let ip_str = &after_open[..close];
        let after_close = &after_open[close + 1..];
        if ip_str.is_empty() || ip_str.contains('[') || ip_str.contains(']') {
            return None;
        }
        let port = if after_close.is_empty() {
            scheme.default_port()
        } else if let Some(p) = after_close.strip_prefix(':') {
            parse_port(p)?
        } else {
            return None;
        };
        let v6 = ip_str.parse::<Ipv6Addr>().ok()?;
        if !is_public_ip(IpAddr::V6(v6)) {
            return None;
        }
        (Host::Ip(IpAddr::V6(v6)), port)
    } else {
        if auth.contains('[') || auth.contains(']') {
            return None;
        }
        let (host_raw, port) = match auth.split_once(':') {
            None => (auth, scheme.default_port()),
            Some((h, p)) => {
                if p.contains(':') {
                    return None;
                }
                (h, parse_port(p)?)
            }
        };
        let host_lc = host_raw.to_ascii_lowercase();
        // Reject empty, leading/trailing dots, empty labels (".."), non-ASCII (IDNA confusables),
        // and any character outside standard ASCII hostname characters.
        if host_lc.is_empty()
            || host_lc.starts_with('.')
            || host_lc.ends_with('.')
            || host_lc.contains("..")
            || !host_lc.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
        {
            return None;
        }
        // Reject single-label hosts and local/private DNS suffixes.
        if !host_lc.contains('.')
            || host_lc == "localhost"
            || host_lc.ends_with(".localhost")
            || host_lc.ends_with(".local")
            || host_lc.ends_with(".internal")
            || host_lc.ends_with(".ts.net")
            || host_lc.ends_with(".home.arpa")
        {
            return None;
        }
        // Canonical dotted-quad IPv4 literal: parse and check is_public_ip.
        if let Ok(v4) = host_lc.parse::<Ipv4Addr>() {
            if v4.to_string() != host_lc {
                return None;
            }
            if !is_public_ip(IpAddr::V4(v4)) {
                return None;
            }
            (Host::Ip(IpAddr::V4(v4)), port)
        } else {
            // Reject non-canonical IPv4 literals (short-form like 127.1 / 127.0.1, octal 0177.0.0.1,
            // hex 0x7f.0.0.1 / 0x7f.1) and any host whose final label is numeric (no public TLD is numeric).
            let labels: Vec<&str> = host_lc.split('.').collect();
            if labels.iter().any(|l| l.is_empty() || l.starts_with('-') || l.ends_with('-')) {
                return None;
            }
            if labels.iter().all(|l| is_ipv4_numeric_label(l))
                || labels.last().is_some_and(|l| is_ipv4_numeric_label(l))
            {
                return None;
            }
            (Host::Domain(host_lc), port)
        }
    };

    // Strip #fragment (never sent on the wire) and split path/query.
    let no_frag = tail.split('#').next().unwrap_or("");
    let (path, query) = match no_frag.find('?') {
        Some(q) => {
            let p = &no_frag[..q];
            (if p.is_empty() { "/".to_string() } else { p.to_string() }, Some(no_frag[q..].to_string()))
        }
        None => (if no_frag.is_empty() { "/".to_string() } else { no_frag.to_string() }, None),
    };

    Some(ParsedUrl { scheme, host, port, path, query })
}

/// An http(s) address with a host that is not this machine or its private network, and nothing that could leave the request line.
pub fn allowed(url: &str) -> bool {
    parse_url(url).is_some()
}

/// RFC 3986 section 5.2.4 dot-segment removal (preserves internal empty segments such as `//` in paths).
fn remove_dot_segments(input: &str) -> String {
    let mut s = input;
    let mut out: Vec<&str> = Vec::new();
    while !s.is_empty() {
        if let Some(r) = s.strip_prefix("../") {
            s = r;
        } else if let Some(r) = s.strip_prefix("./") {
            s = r;
        } else if s.starts_with("/./") {
            s = &s[2..];
        } else if s == "/." {
            s = "/";
        } else if s.starts_with("/../") {
            s = &s[3..];
            out.pop();
        } else if s == "/.." {
            s = "/";
            out.pop();
        } else if s == "." || s == ".." {
            s = "";
        } else {
            let start = usize::from(s.starts_with('/'));
            let end = s[start..].find('/').map_or(s.len(), |i| start + i);
            out.push(&s[..end]);
            s = &s[end..];
        }
    }
    let joined: String = out.concat();
    if joined.is_empty() { "/".into() } else { joined }
}

fn has_scheme_prefix(s: &str) -> bool {
    let Some(colon) = s.find(':') else { return false };
    let prefix = &s[..colon];
    let mut bytes = prefix.bytes();
    let Some(first) = bytes.next() else { return false };
    first.is_ascii_alphabetic() && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

/// Resolve a redirect `Location` header value against the current hop URL.
/// The returned URL string must still be re-validated with `parse_url` and DNS resolution.
fn resolve_location(base: &ParsedUrl, location: &str) -> Option<String> {
    if location.is_empty() || location.len() > MAX_URL_LEN || has_bad_url_chars(location) {
        return None;
    }
    // Absolute URI with an explicit scheme (http:, https:, file:, ftp:, ...): let parse_url decide.
    if has_scheme_prefix(location) {
        return Some(location.to_string());
    }
    // Reject backslash-prefixed / `/\` forms that cause parser differentials across clients.
    if location.starts_with('\\') || location.starts_with("/\\") {
        return None;
    }
    // Scheme-relative URL (`//host/path`).
    if location.starts_with("//") {
        return Some(format!("{}:{location}", base.scheme.as_str()));
    }
    let no_frag = location.split('#').next().unwrap_or("");
    if no_frag.is_empty() {
        return Some(base.request_url());
    }
    if no_frag.starts_with('?') {
        return Some(format!("{}://{}{}{no_frag}", base.scheme.as_str(), base.authority(), base.path));
    }
    let (rel_path, query) = match no_frag.find('?') {
        Some(q) => (&no_frag[..q], &no_frag[q..]),
        None => (no_frag, ""),
    };
    let merged = if rel_path.starts_with('/') {
        rel_path.to_string()
    } else {
        let dir = match base.path.rfind('/') {
            Some(i) => &base.path[..=i],
            None => "/",
        };
        format!("{dir}{rel_path}")
    };
    let norm = remove_dot_segments(&merged);
    Some(format!("{}://{}{}{query}", base.scheme.as_str(), base.authority(), norm))
}

/// Extract the `Location` header from the final HTTP response block dumped by `curl -D`.
/// Returns `Err(())` if the dump is malformed, has no HTTP status line, or has duplicate `Location` headers.
fn parse_redirect_location(hdr: &[u8]) -> Result<Option<String>, ()> {
    let mut saw_status = false;
    let mut location: Option<String> = None;
    let mut dup_location = false;
    for raw_line in hdr.split(|&b| b == b'\n') {
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if line.len() >= 5 && line[..5].eq_ignore_ascii_case(b"http/") {
            // New HTTP response block (e.g. after 100 Continue / 103 Early Hints).
            saw_status = true;
            location = None;
            dup_location = false;
            continue;
        }
        if !saw_status || line.is_empty() {
            continue;
        }
        if let Some(colon) = line.iter().position(|&b| b == b':') {
            let name = &line[..colon];
            if name.eq_ignore_ascii_case(b"location") {
                if location.is_some() {
                    dup_location = true;
                }
                let val = trim_http_ows(&line[colon + 1..]);
                let s = std::str::from_utf8(val).map_err(|_| ())?;
                location = Some(s.to_string());
            }
        }
    }
    if !saw_status || dup_location {
        return Err(());
    }
    Ok(location)
}

fn trim_http_ows(mut b: &[u8]) -> &[u8] {
    while let Some(&first) = b.first() {
        if first == b' ' || first == b'\t' { b = &b[1..]; } else { break }
    }
    while let Some(&last) = b.last() {
        if last == b' ' || last == b'\t' { b = &b[..b.len() - 1]; } else { break }
    }
    b
}

/// The content type of a picture by its first bytes; None for anything else (an error page is no picture).
pub fn kind(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0x89, b'P', b'N', b'G']) { return Some("image/png") }
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) { return Some("image/jpeg") }
    if b.starts_with(b"GIF8") { return Some("image/gif") }
    if b.len() > 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" { return Some("image/webp") }
    let head = String::from_utf8_lossy(&b[..b.len().min(1024)]).to_ascii_lowercase();
    let head = head.trim_start_matches('\u{feff}').trim_start();
    if (head.starts_with("<svg") || head.starts_with("<?xml") || head.starts_with("<!--") || head.starts_with("<!doctype svg")) && head.contains("<svg") { return Some("image/svg+xml") }
    None
}

fn key(url: &str) -> String { let h = Sha256::digest(url.as_bytes()); h.iter().take(16).map(|b| format!("{b:02x}")).collect() }
fn age(p: &Path) -> Option<Duration> { std::fs::metadata(p).ok()?.modified().ok().and_then(|m| SystemTime::now().duration_since(m).ok()) }

/// The picture, kept or fetched.
fn get(dir: &Path, url: &str) -> Option<(&'static str, Vec<u8>)> {
    get_with(dir, url, fetch)
}

fn get_with(dir: &Path, url: &str, do_fetch: impl Fn(&Path, &str) -> Option<Vec<u8>>) -> Option<(&'static str, Vec<u8>)> {
    let _ = std::fs::create_dir_all(dir);
    let (file, fail) = (dir.join(key(url)), dir.join(format!("{}.failed", key(url))));
    let kept = std::fs::read(&file).ok().and_then(|b| kind(&b).map(|k| (k, b)));
    if kept.is_some() && age(&file).map_or(false, |a| a < FRESH) { return kept }
    if age(&fail).map_or(false, |a| a < FAILED) { return kept }
    match do_fetch(dir, url) {
        Some(b) => {
            let Some(k) = kind(&b) else {
                let _ = std::fs::write(&fail, b"");
                return kept;
            };
            let tmp = dir.join(format!("{}.{}.{}.part", key(url), std::process::id(), NEXT_TMP.fetch_add(1, Ordering::Relaxed)));
            if std::fs::write(&tmp, &b).is_ok() {
                if std::fs::rename(&tmp, &file).is_err() {
                    let _ = std::fs::remove_file(&tmp);
                }
            } else {
                let _ = std::fs::remove_file(&tmp);
            }
            let _ = std::fs::remove_file(&fail);
            trim(dir);
            Some((k, b))
        }
        None => { let _ = std::fs::write(&fail, b""); kept }
    }
}

struct DropFile(PathBuf);
impl Drop for DropFile {
    fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); }
}

fn system_resolve(host: &str, port: u16) -> Option<Vec<IpAddr>> {
    let iter = (host, port).to_socket_addrs().ok()?;
    let mut ips = Vec::new();
    for sa in iter {
        let ip = sa.ip();
        if !ips.contains(&ip) {
            ips.push(ip);
        }
    }
    Some(ips)
}

/// Validate a URL syntactically, resolve its hostname once (if not a literal IP), and fail closed if
/// resolution returns no addresses or if ANY returned IP is non-public.
fn validate_and_resolve(
    url: &str,
    resolve: &dyn Fn(&str, u16) -> Option<Vec<IpAddr>>,
) -> Option<(ParsedUrl, Vec<IpAddr>)> {
    let parsed = parse_url(url)?;
    match &parsed.host {
        Host::Ip(_) => Some((parsed, Vec::new())),
        Host::Domain(domain) => {
            let ips = resolve(domain, parsed.port)?;
            if ips.is_empty() || !ips.iter().all(|&ip| is_public_ip(ip)) {
                return None;
            }
            Some((parsed, ips))
        }
    }
}

/// Format a single pinned IP for curl `--resolve host:port:ip` (brackets required for IPv6).
/// Using a single IP per `--resolve` avoids the curl < 7.59 comma-list fail-open bug.
fn format_resolve_arg(host: &str, port: u16, ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => format!("{host}:{port}:{v4}"),
        IpAddr::V6(v6) => format!("{host}:{port}:[{v6}]"),
    }
}

/// Pick up to one IPv4 and one IPv6 candidate (IPv4 preferred) from a single already-validated DNS result.
fn select_pin_candidates(ips: &[IpAddr]) -> Vec<IpAddr> {
    let mut out = Vec::with_capacity(2);
    if let Some(&v4) = ips.iter().find(|ip| ip.is_ipv4()) {
        out.push(v4);
    }
    if let Some(&v6) = ips.iter().find(|ip| ip.is_ipv6()) {
        out.push(v6);
    }
    out
}

/// Parse curl `-w "%{http_code} %{remote_ip}"` output.
fn parse_curl_meta(stdout: &[u8]) -> Option<(u16, IpAddr)> {
    let s = std::str::from_utf8(stdout).ok()?.trim();
    let (code_s, ip_s) = s.split_once(' ')?;
    let code: u16 = code_s.parse().ok()?;
    let ip: IpAddr = ip_s.trim().trim_start_matches('[').trim_end_matches(']').parse().ok()?;
    Some((code, ip))
}

/// Fetch through curl (proc Kind::Net: a copy of a real log reaches no web) with Rust-controlled redirects:
/// - No `-L` (`--max-redirs 0`); redirects (up to MAX_REDIRECTS) are resolved and re-validated in Rust.
/// - Single DNS resolution per hop in Rust, failing closed if any returned IP is non-public, pinned via
///   single-IP `--resolve` (compatible with curl >= 7.21.3) and verified against curl's `%{remote_ip}`.
/// - Proxy env vars stripped and `--noproxy *` passed so `--resolve` cannot be bypassed by a proxy.
/// - Overall timeout budget shared across all hops, at most MAX_BYTES, headers dumped separately from body.
fn fetch(dir: &Path, url: &str) -> Option<Vec<u8>> {
    fetch_with(dir, url, TOTAL_TIMEOUT, &system_resolve, None)
}

fn fetch_with(
    dir: &Path,
    url: &str,
    total_timeout: Duration,
    resolve: &dyn Fn(&str, u16) -> Option<Vec<IpAddr>>,
    connect_remap: Option<&dyn Fn(&ParsedUrl, &[IpAddr]) -> Vec<IpAddr>>,
) -> Option<Vec<u8>> {
    let deadline = Instant::now() + total_timeout;
    let mut cur_url = url.to_string();

    for hop in 0..=MAX_REDIRECTS {
        let (parsed, resolved_ips) = validate_and_resolve(&cur_url, resolve)?;
        let req_url = parsed.request_url();

        // Build per-hop candidate targets: for domains, up to one V4 + one V6 from the single DNS lookup;
        // for literal IPs, the single validated literal IP (no --resolve needed).
        let candidates: Vec<(Option<String>, IpAddr)> = match &parsed.host {
            Host::Ip(ip) => vec![(None, *ip)],
            Host::Domain(domain) => {
                let pin_ips = match connect_remap {
                    Some(f) => f(&parsed, &resolved_ips),
                    None => select_pin_candidates(&resolved_ips),
                };
                if pin_ips.is_empty() {
                    return None;
                }
                pin_ips.into_iter().map(|ip| (Some(format_resolve_arg(domain, parsed.port, ip)), ip)).collect()
            }
        };

        let mut hop_result: Option<(u16, DropFile, DropFile)> = None;
        for (idx, (resolve_arg, expected_ip)) in candidates.iter().enumerate() {
            let rem = deadline.checked_duration_since(Instant::now())?;
            if rem.is_zero() {
                return None;
            }
            let seq = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let k = key(&cur_url);
            let body_guard = DropFile(dir.join(format!("{k}.{pid}.{seq}.dl")));
            let hdr_guard = DropFile(dir.join(format!("{k}.{pid}.{seq}.hdr")));
            let timeout_s = format!("{:.3}", rem.as_secs_f64().max(0.1));

            let mut cmd = crate::proc::std_cmd(crate::proc::Kind::Net, "curl");
            for var in PROXY_ENV_VARS {
                cmd.env_remove(var);
            }
            cmd.args([
                "-q", // must be first: ignore ~/.curlrc
                "-g", // disable URL globbing
                "-sS",
                "--max-redirs", "0",
                "--proto", "=http,https",
                "--proto-redir", "=http,https",
                "--noproxy", "*",
                "--connect-timeout", &timeout_s,
                "--max-time", &timeout_s,
                "--max-filesize", &MAX_BYTES.to_string(),
                "-A", "Backplane",
            ]);
            if let Some(res) = resolve_arg {
                cmd.arg("--resolve").arg(res);
            }
            cmd.arg("-D").arg(&hdr_guard.0)
                .arg("-o").arg(&body_guard.0)
                .arg("-w").arg("%{http_code} %{remote_ip}")
                .arg("--").arg(&req_url)
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());

            let out = cmd.output().ok()?;
            if !out.status.success() {
                // Retry with the other address family from the same DNS lookup only on connect failure (exit 7).
                if out.status.code() == Some(7) && idx + 1 < candidates.len() {
                    continue;
                }
                return None;
            }
            let (code, remote_ip) = parse_curl_meta(&out.stdout)?;
            if remote_ip != *expected_ip {
                return None;
            }
            hop_result = Some((code, body_guard, hdr_guard));
            break;
        }

        let (code, body_guard, hdr_guard) = hop_result?;
        match code {
            200 => {
                let meta = std::fs::metadata(&body_guard.0).ok()?;
                if meta.len() == 0 || meta.len() > MAX_BYTES {
                    return None;
                }
                let b = std::fs::read(&body_guard.0).ok()?;
                return (!b.is_empty() && (b.len() as u64) <= MAX_BYTES).then_some(b);
            }
            301 | 302 | 303 | 307 | 308 => {
                if hop >= MAX_REDIRECTS {
                    return None;
                }
                let hmeta = std::fs::metadata(&hdr_guard.0).ok()?;
                if hmeta.len() > MAX_HEADER_BYTES {
                    return None;
                }
                let hbytes = std::fs::read(&hdr_guard.0).ok()?;
                let loc = parse_redirect_location(&hbytes).ok()??;
                cur_url = resolve_location(&parsed, &loc)?;
            }
            _ => return None,
        }
    }
    None
}

/// Keep the folder under KEEP_BYTES, the least recently fetched first.
fn trim(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = rd.flatten().filter_map(|e| { let m = e.metadata().ok()?; Some((m.modified().ok()?, m.len(), e.path())) }).collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= KEEP_BYTES { return }
    files.sort();
    for (_, n, p) in files { if total <= KEEP_BYTES { break } if std::fs::remove_file(&p).is_ok() { total -= n } }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, atomic::AtomicUsize},
    };

    const SAMPLE_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";

    fn spawn_test_server(
        handler: impl Fn(&str) -> (u16, Vec<(String, String)>, Vec<u8>) + Send + Sync + 'static,
    ) -> (u16, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = Arc::clone(&hits);
        let handler = Arc::new(handler);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let hits_c = Arc::clone(&hits_bg);
                let handler_c = Arc::clone(&handler);
                std::thread::spawn(move || {
                    let mut stream = stream;
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 4096];
                    let Ok(n) = stream.read(&mut buf) else { return };
                    if n == 0 { return; }
                    hits_c.fetch_add(1, Ordering::SeqCst);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/");
                    let (status, headers, body) = handler_c(path);
                    let reason = match status {
                        200 => "OK",
                        301 => "Moved Permanently",
                        302 => "Found",
                        303 => "See Other",
                        307 => "Temporary Redirect",
                        308 => "Permanent Redirect",
                        _ => "Error",
                    };
                    let mut resp = format!("HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
                    for (k, v) in headers {
                        resp.push_str(&format!("{k}: {v}\r\n"));
                    }
                    resp.push_str("\r\n");
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(&body);
                });
            }
        });
        (port, hits)
    }

    #[test]
    fn only_public_web_addresses() {
        for ok in [
            "https://img.shields.io/badge/x-y-green.svg",
            "http://example.com/a.png?x=1",
            "https://raw.githubusercontent.com/o/r/main/a.png",
            "https://1.1.1.1/a.png",
            "https://[2606:4700:4700::1111]/a.png",
            "https://example.com:8443/a.png#frag",
            "HTTPS://EXAMPLE.COM/Case/Path.PNG",
        ] {
            assert!(allowed(ok), "expected allowed: {ok}");
        }
        for bad in [
            "file:///etc/passwd",
            "ftp://x.io/a",
            "https://localhost/a",
            "https://localhost./a",
            "https://sub.localhost/a",
            "https://box.local/a",
            "https://box.local./a",
            "https://svc.internal/a",
            "https://nas.home.arpa/a",
            "http://127.0.0.1/a",
            "http://127.0.0.1./a",
            "http://192.168.1.1/x",
            "http://10.0.0.2/",
            "http://172.16.0.1/",
            "http://[::1]/",
            "http://169.254.169.254/latest",
            "http://100.101.1.2/",
            "https://box.tail1234.ts.net/x",
            "http://router/",
            "https://u:p@x.io/",
            "https://x.io/a b",
            "https://x.io/a\r\nHost: y",
            "javascript:alert(1)",
            // Non-canonical IPv4 literals
            "http://127.1/a.png",
            "http://127.0.1/a.png",
            "http://0x7f.0.0.1/a.png",
            "http://0x7f.1/a.png",
            "http://0177.0.0.1/a.png",
            "http://0177.00.00.01/a.png",
            "http://2130706433/a.png",
            "http://0x7f000001/a.png",
            "http://127.0.0.0x1/a.png",
            "http://001.001.001.001/a.png",
            // IPv4-mapped IPv6, NAT64, IPv4-compatible, non-public IPv4/IPv6 ranges, zone IDs
            "http://[::ffff:127.0.0.1]/a.png",
            "http://[::ffff:169.254.169.254]/a.png",
            "http://[::ffff:10.0.0.1]/a.png",
            "http://[::ffff:7f00:1]/a.png",
            "http://[::ffff:1.1.1.1]/a.png",
            "http://[64:ff9b::127.0.0.1]/a.png",
            "http://[64:ff9b:1::1]/a.png",
            "http://[::127.0.0.1]/a.png",
            "http://0.1.2.3/a.png",
            "http://0.0.0.0/a.png",
            "http://224.0.0.1/a.png",
            "http://240.0.0.1/a.png",
            "http://255.255.255.255/a.png",
            "http://192.0.2.1/a.png",
            "http://198.18.0.1/a.png",
            "http://[ff02::1]/a.png",
            "http://[fe80::1%25eth0]/a.png",
            "http://[fe80::1%eth0]/a.png",
            "http://[fc00::1]/a.png",
            "http://[2001:db8::1]/a.png",
            "http://[2001:2::1]/a.png",
            "http://[2002:7f00:1::1]/a.png",
            // Invalid ports, authority smuggling, trailing/empty labels
            "http://example.com:/a.png",
            "http://example.com:0/a.png",
            "http://example.com:080/a.png",
            "http://example.com:99999/a.png",
            "http://example.com:80abc/a.png",
            "http://[2606:4700:4700::1111]:/a.png",
            "http://[2606:4700:4700::1111]foo/a.png",
            "http://example.com\\@127.0.0.1/a.png",
            "http://%31%32%37.0.0.1/a.png",
            "http://.example.com/a.png",
            "http://example..com/a.png",
            "http://example.com./a.png",
            // Unicode / IDNA confusables (full-width dot / digits)
            "http://127\u{3002}0\u{3002}0\u{3002}1/a.png",
            "http://\u{ff11}\u{ff12}\u{ff17}.0.0.1/a.png",
        ] {
            assert!(!allowed(bad), "expected rejected: {bad}");
        }
    }

    #[test]
    fn is_public_ip_checks_all_special_ranges() {
        for ok in ["1.1.1.1", "8.8.8.8", "93.184.216.34", "140.82.112.4", "2606:4700:4700::1111", "2001:4860:4860::8888", "2a04:4e42::644"] {
            assert!(is_public_ip(ok.parse().unwrap()), "expected public: {ok}");
        }
        for bad in [
            "0.0.0.0", "0.1.2.3", "10.0.0.1", "100.64.0.1", "100.127.255.254",
            "127.0.0.1", "127.255.255.254", "169.254.169.254", "172.16.0.1", "172.31.255.254",
            "192.0.0.1", "192.0.2.1", "192.88.99.1", "192.168.0.1",
            "198.18.0.1", "198.19.255.254", "198.51.100.1", "203.0.113.1",
            "224.0.0.1", "239.255.255.250", "240.0.0.1", "255.255.255.255",
            "::", "::1", "::127.0.0.1", "::1.1.1.1",
            "::ffff:127.0.0.1", "::ffff:169.254.169.254", "::ffff:10.0.0.1", "::ffff:7f00:1", "::ffff:1.1.1.1",
            "::ffff:0:127.0.0.1",
            "64:ff9b::127.0.0.1", "64:ff9b::1.1.1.1", "64:ff9b:1::1",
            "100::1", "fc00::1", "fd12:3456::1", "fe80::1", "fec0::1", "ff02::1",
            "2001::1", "2001:2::1", "2001:10::1", "2001:20::1", "2001:db8::1", "2002:7f00:1::1", "3fff::1",
        ] {
            assert!(!is_public_ip(bad.parse().unwrap()), "expected non-public: {bad}");
        }
    }

    #[test]
    fn pictures_by_their_bytes() {
        assert_eq!(kind(b"\x89PNG\r\n"), Some("image/png"));
        assert_eq!(kind(b"<?xml version=\"1.0\"?><svg xmlns=\"\">"), Some("image/svg+xml"));
        assert_eq!(kind(b"<svg width=\"1\"/>"), Some("image/svg+xml"));
        assert_eq!(kind(b"<!DOCTYPE html><html>"), None);
        assert_eq!(kind(b""), None);
    }

    #[test]
    fn a_kept_picture_is_served_without_the_web_and_a_kept_failure_is_not_retried() {
        let d = crate::plat::tmp::dir("webimg");
        let url = "https://example.invalid/a.png";
        std::fs::write(d.join(key(url)), b"\x89PNG\r\n\x1a\n....").unwrap();
        assert_eq!(get(&d, url).map(|x| x.0), Some("image/png"));
        let other = "https://example.invalid/b.png";
        std::fs::write(d.join(format!("{}.failed", key(other))), b"").unwrap();
        assert_eq!(get(&d, other), None, "a recent failure is not fetched again");
    }

    #[test]
    fn resolver_rejects_mixed_public_and_private_or_v4_mapped_v6_before_curl() {
        let (_port, hits) = spawn_test_server(|_| (200, vec![], SAMPLE_PNG.to_vec()));
        let dir = crate::plat::tmp::dir("webimg-dns-reject");
        let public_ip: IpAddr = "93.184.216.34".parse().unwrap();

        // Mix of public + loopback IP -> must fail closed before connecting.
        let mixed = |_h: &str, _p: u16| Some(vec![public_ip, IpAddr::V4(Ipv4Addr::LOCALHOST)]);
        let remap = |_u: &ParsedUrl, _ips: &[IpAddr]| vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];
        assert!(fetch_with(&dir, &format!("http://mixed.example:{_port}/a.png"), TOTAL_TIMEOUT, &mixed, Some(&remap)).is_none());

        // IPv4-mapped IPv6 loopback -> must fail closed before connecting.
        let v4mapped = |_h: &str, _p: u16| Some(vec!["::ffff:127.0.0.1".parse().unwrap()]);
        assert!(fetch_with(&dir, &format!("http://mapped.example:{_port}/a.png"), TOTAL_TIMEOUT, &v4mapped, Some(&remap)).is_none());

        // NAT64 embedded private IP -> must fail closed before connecting.
        let nat64 = |_h: &str, _p: u16| Some(vec!["64:ff9b::169.254.169.254".parse().unwrap()]);
        assert!(fetch_with(&dir, &format!("http://nat64.example:{_port}/a.png"), TOTAL_TIMEOUT, &nat64, Some(&remap)).is_none());

        // Empty DNS result -> must fail closed before connecting.
        let empty = |_h: &str, _p: u16| Some(vec![]);
        assert!(fetch_with(&dir, &format!("http://empty.example:{_port}/a.png"), TOTAL_TIMEOUT, &empty, Some(&remap)).is_none());

        assert_eq!(hits.load(Ordering::SeqCst), 0, "curl must never run when DNS validation fails");
    }

    #[test]
    fn redirect_to_loopback_private_or_non_http_is_blocked_before_connecting() {
        let (secret_port, secret_hits) = spawn_test_server(|_| (200, vec![], SAMPLE_PNG.to_vec()));
        let (pub_port, pub_hits) = spawn_test_server(move |path| match path {
            "/to-loopback" => (302, vec![("Location".into(), format!("http://127.0.0.1:{secret_port}/secret.png"))], vec![]),
            "/to-scheme-rel-loopback" => (302, vec![("Location".into(), format!("//127.0.0.1:{secret_port}/secret.png"))], vec![]),
            "/to-v4mapped" => (307, vec![("Location".into(), format!("http://[::ffff:127.0.0.1]:{secret_port}/secret.png"))], vec![]),
            "/to-noncanon" => (301, vec![("Location".into(), format!("http://127.1:{secret_port}/secret.png"))], vec![]),
            "/to-file" => (302, vec![("Location".into(), "file:///etc/passwd".into())], vec![]),
            "/to-private-dns" => (302, vec![("Location".into(), format!("http://internal.example:{secret_port}/secret.png"))], vec![]),
            "/to-backslash" => (302, vec![("Location".into(), format!("/\\127.0.0.1:{secret_port}/secret.png"))], vec![]),
            _ => (404, vec![], vec![]),
        });

        let dir = crate::plat::tmp::dir("webimg-redir-block");
        let public_ip: IpAddr = "93.184.216.34".parse().unwrap();
        let resolve = move |host: &str, _port: u16| match host {
            "public.example" => Some(vec![public_ip]),
            "internal.example" => Some(vec![public_ip, IpAddr::V4(Ipv4Addr::LOCALHOST)]),
            _ => None,
        };
        let remap = |_u: &ParsedUrl, _ips: &[IpAddr]| vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];

        for path in [
            "/to-loopback",
            "/to-scheme-rel-loopback",
            "/to-v4mapped",
            "/to-noncanon",
            "/to-file",
            "/to-private-dns",
            "/to-backslash",
        ] {
            let url = format!("http://public.example:{pub_port}{path}");
            assert!(
                fetch_with(&dir, &url, TOTAL_TIMEOUT, &resolve, Some(&remap)).is_none(),
                "redirect {path} must be blocked"
            );
        }

        assert_eq!(pub_hits.load(Ordering::SeqCst), 7, "initial public hops should have been hit");
        assert_eq!(secret_hits.load(Ordering::SeqCst), 0, "forbidden target must receive 0 requests");
    }

    #[test]
    fn multi_hop_valid_redirects_succeed_and_over_five_hops_fail_closed() {
        let final_hits = Arc::new(AtomicUsize::new(0));
        let final_hits_srv = Arc::clone(&final_hits);
        let (port, _hits) = spawn_test_server(move |path| match path {
            // 3 valid hops (relative, dot-segment, absolute path) -> 200 PNG
            "/dir/start" => (302, vec![("Location".into(), "step2?ok=1".into())], vec![]),
            "/dir/step2?ok=1" => (307, vec![("Location".into(), "../step3/pic".into())], vec![]),
            "/step3/pic" => (301, vec![("Location".into(), "/final.png".into())], vec![]),
            "/final.png" => (200, vec![("Content-Type".into(), "image/png".into())], SAMPLE_PNG.to_vec()),
            // Exactly 5 redirects -> succeeds
            "/h0" => (302, vec![("Location".into(), "/h1".into())], vec![]),
            "/h1" => (302, vec![("Location".into(), "/h2".into())], vec![]),
            "/h2" => (302, vec![("Location".into(), "/h3".into())], vec![]),
            "/h3" => (302, vec![("Location".into(), "/h4".into())], vec![]),
            "/h4" => (302, vec![("Location".into(), "/h5".into())], vec![]),
            "/h5" => (200, vec![], SAMPLE_PNG.to_vec()),
            // 6 redirects -> must fail closed before reaching /too-many-final.png
            "/m0" => (302, vec![("Location".into(), "/m1".into())], vec![]),
            "/m1" => (302, vec![("Location".into(), "/m2".into())], vec![]),
            "/m2" => (302, vec![("Location".into(), "/m3".into())], vec![]),
            "/m3" => (302, vec![("Location".into(), "/m4".into())], vec![]),
            "/m4" => (302, vec![("Location".into(), "/m5".into())], vec![]),
            "/m5" => (302, vec![("Location".into(), "/too-many-final.png".into())], vec![]),
            "/too-many-final.png" => {
                final_hits_srv.fetch_add(1, Ordering::SeqCst);
                (200, vec![], SAMPLE_PNG.to_vec())
            }
            _ => (404, vec![], vec![]),
        });

        let dir = crate::plat::tmp::dir("webimg-redir-ok");
        let public_ip: IpAddr = "93.184.216.34".parse().unwrap();
        let resolve = move |host: &str, _p: u16| (host == "public.example").then(|| vec![public_ip]);
        let remap = |_u: &ParsedUrl, _ips: &[IpAddr]| vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];

        // 3 hops via get_with: caches result and returns PNG bytes without any header bytes mixed in.
        let url_3 = format!("http://public.example:{port}/dir/start");
        let fetched = get_with(&dir, &url_3, |d, u| fetch_with(d, u, TOTAL_TIMEOUT, &resolve, Some(&remap)));
        assert_eq!(fetched, Some(("image/png", SAMPLE_PNG.to_vec())));
        assert_eq!(std::fs::read(dir.join(key(&url_3))).unwrap(), SAMPLE_PNG);

        // Exactly 5 redirects still succeeds.
        let url_5 = format!("http://public.example:{port}/h0");
        assert_eq!(
            fetch_with(&dir, &url_5, TOTAL_TIMEOUT, &resolve, Some(&remap)),
            Some(SAMPLE_PNG.to_vec())
        );

        // 6 redirects fails closed before hitting the 6th target.
        let url_6 = format!("http://public.example:{port}/m0");
        assert!(fetch_with(&dir, &url_6, TOTAL_TIMEOUT, &resolve, Some(&remap)).is_none());
        assert_eq!(final_hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn webimg_serves_hardened_media_headers_on_cached_svg_and_multi_hop_cached_png() {
        let dir = crate::plat::tmp::dir("webimg-http");
        let cache = dir.join("cache").join("webimg");
        std::fs::create_dir_all(&cache).unwrap();
        let url = "https://example.invalid/badge.svg";
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>";
        std::fs::write(cache.join(key(url)), svg).unwrap();

        // Also populate cache through a real 2-hop redirect fetch and verify WebImg serves it with MEDIA_SECURITY_HEADERS.
        let (port, _) = spawn_test_server(|path| match path {
            "/r1" => (302, vec![("Location".into(), "/r2".into())], vec![]),
            "/r2" => (200, vec![], SAMPLE_PNG.to_vec()),
            _ => (404, vec![], vec![]),
        });
        let redir_url = format!("http://public.example:{port}/r1");
        let public_ip: IpAddr = "93.184.216.34".parse().unwrap();
        let resolve = move |host: &str, _p: u16| (host == "public.example").then(|| vec![public_ip]);
        let remap = |_u: &ParsedUrl, _ips: &[IpAddr]| vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];
        let got = get_with(&cache, &redir_url, |d, u| fetch_with(d, u, TOTAL_TIMEOUT, &resolve, Some(&remap)));
        assert_eq!(got, Some(("image/png", SAMPLE_PNG.to_vec())));

        let hub = Hub::start(
            crate::hub::Cfg { home: dir.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: serde_json::json!({}) }),
        ).await.unwrap();

        let req = Req::new("GET", &format!("/webimg?url={url}"), vec![]);
        let rep = WebImg.call(&hub, &req).await;
        assert_eq!(rep.status, "200 OK");
        assert_eq!(rep.ctype, "image/svg+xml");
        assert!(rep.extra.contains("Cache-Control: private, max-age=86400\r\n"), "{}", rep.extra);
        assert!(rep.extra.contains(crate::files::serve::MEDIA_SECURITY_HEADERS), "{}", rep.extra);

        let req2 = Req::new("GET", &format!("/webimg?url={redir_url}"), vec![]);
        let rep2 = WebImg.call(&hub, &req2).await;
        assert_eq!(rep2.status, "200 OK");
        assert_eq!(rep2.ctype, "image/png");
        assert_eq!(rep2.body, SAMPLE_PNG);
        assert!(rep2.extra.contains("Cache-Control: private, max-age=86400\r\n"), "{}", rep2.extra);
        assert!(rep2.extra.contains(crate::files::serve::MEDIA_SECURITY_HEADERS), "{}", rep2.extra);
    }

    #[test]
    fn resolve_location_and_header_parser_edge_cases() {
        let base = parse_url("https://example.com:8443/a/b/c.png?x=1").unwrap();
        assert_eq!(resolve_location(&base, "/d.png").as_deref(), Some("https://example.com:8443/d.png"));
        assert_eq!(resolve_location(&base, "../d.png?y=2#frag").as_deref(), Some("https://example.com:8443/a/d.png?y=2"));
        assert_eq!(resolve_location(&base, "e.png").as_deref(), Some("https://example.com:8443/a/b/e.png"));
        assert_eq!(resolve_location(&base, "?z=3").as_deref(), Some("https://example.com:8443/a/b/c.png?z=3"));
        assert_eq!(resolve_location(&base, "//cdn.example.com/x.png").as_deref(), Some("https://cdn.example.com/x.png"));
        assert_eq!(resolve_location(&base, "file:///etc/passwd").as_deref(), Some("file:///etc/passwd"));
        assert!(resolve_location(&base, "/\\127.0.0.1/x").is_none());
        assert!(resolve_location(&base, "\\127.0.0.1/x").is_none());
        assert!(resolve_location(&base, "https://example.com/a b").is_none());

        // 100 Continue followed by 302 Found: takes Location from the final response block.
        let hdr = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 302 Found\r\nLocation:  /ok.png \r\n\r\n";
        assert_eq!(parse_redirect_location(hdr), Ok(Some("/ok.png".into())));

        // Duplicate Location headers fail closed.
        let dup = b"HTTP/1.1 302 Found\r\nLocation: /a.png\r\nLocation: http://127.0.0.1/b.png\r\n\r\n";
        assert!(parse_redirect_location(dup).is_err());

        // IPv6 --resolve formatting brackets IPv6 addresses and pins a single IP per entry.
        assert_eq!(
            format_resolve_arg("example.com", 443, "2606:4700:4700::1111".parse().unwrap()),
            "example.com:443:[2606:4700:4700::1111]"
        );
        assert_eq!(
            format_resolve_arg("example.com", 80, "1.1.1.1".parse().unwrap()),
            "example.com:80:1.1.1.1"
        );
        assert_eq!(
            parse_curl_meta(b"200 93.184.216.34"),
            Some((200, "93.184.216.34".parse().unwrap()))
        );
        assert_eq!(
            parse_curl_meta(b"302 2606:4700:4700::1111\n"),
            Some((302, "2606:4700:4700::1111".parse().unwrap()))
        );
        assert!(parse_curl_meta(b"200 ").is_none());

        // Direct dot-segment normalization edge cases.
        assert_eq!(remove_dot_segments("/a/b/../../../c"), "/c");
        assert_eq!(remove_dot_segments("/a/b/.."), "/a/");
        assert_eq!(remove_dot_segments("/fit/https://foo.com/a.png"), "/fit/https://foo.com/a.png");
    }

    #[test]
    fn ipv6_pinning_and_malformed_redirect_responses_work_end_to_end() {
        let dir = crate::plat::tmp::dir("webimg-v6-and-edge");
        let public_v6: IpAddr = "2606:4700:4700::1111".parse().unwrap();

        // Bind a real IPv6 loopback listener (skip cleanly if host has no IPv6 loopback).
        if let Ok(listener) = TcpListener::bind("[::1]:0") {
            let port6 = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = [0u8; 2048];
                    let _ = stream.read(&mut buf);
                    let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", SAMPLE_PNG.len());
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(SAMPLE_PNG);
                }
            });
            let resolve6 = move |host: &str, _p: u16| (host == "v6.example").then(|| vec![public_v6]);
            let remap6 = |_u: &ParsedUrl, _ips: &[IpAddr]| vec![IpAddr::V6(Ipv6Addr::LOCALHOST)];
            let url6 = format!("http://v6.example:{port6}/pic.png");
            assert_eq!(fetch_with(&dir, &url6, TOTAL_TIMEOUT, &resolve6, Some(&remap6)), Some(SAMPLE_PNG.to_vec()));
        }

        // Missing Location and duplicate Location from a real server must fail closed.
        let (port, _) = spawn_test_server(|path| match path {
            "/no-loc" => (302, vec![], vec![]),
            "/dup-loc" => (302, vec![("Location".into(), "/ok.png".into()), ("Location".into(), "/other.png".into())], vec![]),
            "/slow" => { std::thread::sleep(Duration::from_millis(600)); (302, vec![("Location".into(), "/slow".into())], vec![]) }
            _ => (200, vec![], SAMPLE_PNG.to_vec()),
        });
        let public_ip: IpAddr = "93.184.216.34".parse().unwrap();
        let resolve = move |host: &str, _p: u16| (host == "public.example").then(|| vec![public_ip]);
        let remap = |_u: &ParsedUrl, _ips: &[IpAddr]| vec![IpAddr::V4(Ipv4Addr::LOCALHOST)];

        assert!(fetch_with(&dir, &format!("http://public.example:{port}/no-loc"), TOTAL_TIMEOUT, &resolve, Some(&remap)).is_none());
        assert!(fetch_with(&dir, &format!("http://public.example:{port}/dup-loc"), TOTAL_TIMEOUT, &resolve, Some(&remap)).is_none());

        // Overall timeout budget across hops (not reset per hop).
        let t0 = Instant::now();
        assert!(fetch_with(&dir, &format!("http://public.example:{port}/slow"), Duration::from_millis(400), &resolve, Some(&remap)).is_none());
        assert!(t0.elapsed() < Duration::from_secs(2), "timeout budget should bound total fetch time");
    }
}
