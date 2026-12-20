//! Who may connect: the hub's pairing token (<home>/token) or a paired device's credential
//! (devices-v1.json), exactly as core/auth and effects/pairing.js decide it.
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Req {
    pub method: String, pub target: String, pub headers: Vec<(String, String)>,
    /// the request body, read by the hub only for POSTs to routes that decide for themselves (`own_auth`, /auth/*): at most `BODY_MAX`
    pub body: Vec<u8>,
    /// the accepted socket's peer (owner trust asks the tailnet about this address); None in tests
    pub peer: Option<std::net::SocketAddr>,
    /// The socket's peer is the owner's own device (decided by the tailnet listener's whois) or loopback. NEVER a credential by itself:
    /// handlers still apply owner_pair / owner_peer / the credential.
    pub trusted: bool,
}
/// The most body bytes the hub reads for a request (/far bodies reach 256 KB).
pub const BODY_MAX: usize = 1 << 20;
impl Req {
    pub fn new(method: &str, target: &str, headers: Vec<(String, String)>) -> Req { Req { method: method.into(), target: target.into(), headers, body: vec![], peer: None, trusted: false } }
    pub fn header(&self, name: &str) -> &str {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str()).unwrap_or("")
    }
    pub fn route(&self) -> &str { self.target.split('?').next().unwrap_or("") }
    pub fn param(&self, name: &str) -> String {
        // H.Http.param: the segment after the first '?' up to the next '?' (a second '?' ends the query)
        self.target.split('?').nth(1).unwrap_or("").split('&')
            .find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v.to_string())).unwrap_or_default()
    }
}

/// Browser-only authentication after the caller has verified the ingress, Host and Origin.
pub fn browser_device(reg: &crate::net::pairing::Registry, req: &Req, verified_login: &str) -> Option<String> {
    let mut values = req.headers.iter().filter(|(name, _)| name.eq_ignore_ascii_case("cookie"))
        .flat_map(|(_, header)| header.split(';'))
        .filter_map(|part| part.trim().strip_prefix("__Host-bp_web="));
    let token = values.next()?;
    if values.next().is_some() { return None }
    reg.browser_verify(verified_login, token, None, false)
}

/// JS `!!d.revoked`: anything but false, null, 0, "" and a missing field is revoked ("yes", 1, [] ...). Never narrower than the JS rule.
fn truthy(v: &serde_json::Value) -> bool {
    use serde_json::Value::*;
    match v { Null => false, Bool(b) => *b, Number(n) => n.as_f64().map_or(true, |f| f != 0.0 && !f.is_nan()), String(s) => !s.is_empty(), _ => true }
}

fn same(a: &str, b: &str) -> bool {
    // constant time over equal lengths
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}
fn digest(x: &str) -> String { hex::encode(Sha256::digest(x.as_bytes())) }

fn single_header<'a>(r: &'a Req, name: &str) -> Option<&'a str> {
    let mut it = r.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case(name));
    let v = it.next()?.1.as_str();
    it.next().is_none().then_some(v)
}

fn origin_matches_authority(origin_lower: &str, authority: &str, scheme: &str) -> bool {
    let a = authority.to_ascii_lowercase();
    if a.is_empty() {
        return false;
    }
    if origin_lower == format!("{scheme}://{a}") {
        return true;
    }
    let default_port = match scheme {
        "http" => ":80",
        "https" => ":443",
        _ => return false,
    };
    if let Some(bare) = a.strip_suffix(default_port) {
        !bare.is_empty() && origin_lower == format!("{scheme}://{bare}")
    } else {
        origin_lower == format!("{scheme}://{a}{default_port}")
    }
}

/// Which credential transports an HTTP route accepts alongside browser origin checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpAuth {
    /// Root or paired device token via `Authorization: Bearer`, `Cookie: bp_token=`, or `?token=`.
    Standard,
    /// Root or paired device token via `Authorization: Bearer` or `Cookie: bp_token=` (never `?token=`).
    HeaderOrCookie,
    /// Root or paired device token strictly via `Authorization: Bearer` (no `?token=` or `Cookie`).
    BearerOnly,
}

/// Verified caller credential returned by `Auth::authenticate`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthGrant {
    pub token: String,
    pub is_root: bool,
}

enum CookieToken<'a> {
    Absent,
    One(&'a str),
    Duplicate,
}

fn extract_bp_token<'a>(headers: &'a [(String, String)]) -> CookieToken<'a> {
    let mut values = headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        .flat_map(|(_, h)| h.split(';'))
        .filter_map(|part| part.trim().strip_prefix("bp_token="));
    let Some(first) = values.next() else {
        return CookieToken::Absent;
    };
    if values.next().is_some() {
        return CookieToken::Duplicate;
    }
    if first.is_empty() {
        CookieToken::Absent
    } else {
        CookieToken::One(first)
    }
}

pub struct Auth { root: String, devices: Vec<(String, bool)>, pairing: std::sync::OnceLock<std::sync::Arc<dyn crate::api::Pairing>> }
impl Auth {
    pub fn load(home: &Path) -> Auth {
        let root = std::fs::read_to_string(home.join("token")).unwrap_or_default().trim().to_string();
        let mut devices = Vec::new();
        if let Ok(text) = std::fs::read_to_string(home.join("devices-v1.json")) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                for d in v["devices"].as_array().into_iter().flatten() {
                    if let Some(h) = d["hash"].as_str() { devices.push((h.to_string(), truthy(&d["revoked"]))) }
                }
            }
        }
        Auth { root, devices, pairing: Default::default() }
    }
    /// From now on the pairing registry decides which device credentials hold (devices-v1.json is no longer read).
    pub fn set_pairing(&self, p: std::sync::Arc<dyn crate::api::Pairing>) { let _ = self.pairing.set(p); }
    /// Extract a non-empty Bearer token from a single `Authorization` header value (RFC 6750/9110: scheme is ASCII case-insensitive).
    pub fn bearer_from_header(header: &str) -> Option<&str> {
        let (scheme, rest) = header.split_once(' ')?;
        (scheme.eq_ignore_ascii_case("bearer") && !rest.is_empty()).then_some(rest)
    }
    fn has_bearer_scheme(header: &str) -> bool {
        header.split_once(' ').is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
    }
    /// Extract a single `Authorization: Bearer <token>` from `r`. Returns `None` if absent, non-Bearer, empty, or duplicated.
    pub fn bearer(r: &Req) -> Option<&str> {
        single_header(r, "authorization").and_then(Self::bearer_from_header)
    }
    /// Extract a single non-empty `bp_token` cookie value across all `Cookie` headers.
    /// Returns `None` if absent, empty, or duplicated (only `Path=/` `bp_token` cookies are issued).
    pub fn bp_token_from_headers(headers: &[(String, String)]) -> Option<&str> {
        match extract_bp_token(headers) {
            CookieToken::One(v) => Some(v),
            CookieToken::Absent | CookieToken::Duplicate => None,
        }
    }
    /// Extract a single non-empty `bp_token` cookie value from `r`.
    pub fn bp_token_cookie(r: &Req) -> Option<&str> {
        Self::bp_token_from_headers(&r.headers)
    }
    /// Extract a non-empty `?token=` query parameter from `r`.
    pub fn query_token(r: &Req) -> Option<String> {
        let t = r.param("token");
        (!t.is_empty()).then_some(t)
    }
    /// Shared credential extraction from raw headers and target (`Authorization: Bearer`, else `bp_token` cookie, else `?token=`).
    /// Fails closed (returns `""`) on duplicate `Authorization` headers, empty `Bearer `, or duplicate `bp_token` cookies.
    pub fn credential_from_parts(headers: &[(String, String)], target: &str) -> String {
        if headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("authorization")).count() > 1 {
            return String::new();
        }
        if let Some((_, auth)) = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("authorization")) {
            if Self::has_bearer_scheme(auth) {
                return Self::bearer_from_header(auth).unwrap_or("").to_string();
            }
        }
        match extract_bp_token(headers) {
            CookieToken::One(c) => return c.to_string(),
            CookieToken::Duplicate => return String::new(),
            CookieToken::Absent => {}
        }
        crate::net::owner::param(target, "token")
    }
    /// The credential a request presents: `Authorization: Bearer`, else `bp_token` cookie, else `?token=`.
    pub fn credential(r: &Req) -> String {
        Self::credential_from_parts(&r.headers, &r.target)
    }
    pub fn with_root(root: &str) -> Auth { Auth { root: root.to_string(), devices: vec![], pairing: Default::default() } }
    /// Origin is absent (a native client) or the host's own (or a trusted loopback tailscale-serve HTTPS proxy's
    /// X-Forwarded-Host); a cross-site fetch is refused.
    pub fn browser(r: &Req) -> bool {
        if r.header("sec-fetch-site").eq_ignore_ascii_case("cross-site") {
            return false;
        }
        let mut origins = r.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("origin"));
        let Some((_, raw_origin)) = origins.next() else {
            return true;
        };
        if origins.next().is_some() {
            return false;
        }
        let o = raw_origin.to_ascii_lowercase();
        if o.is_empty() {
            return true;
        }
        let Some(host) = single_header(r, "host") else {
            return false;
        };
        if !host.is_empty()
            && (origin_matches_authority(&o, host, "http") || origin_matches_authority(&o, host, "https"))
        {
            return true;
        }
        r.trusted
            && crate::net::owner::local_host(&host.to_ascii_lowercase())
            && r.header("tailscale-funnel-request").is_empty()
            && single_header(r, "tailscale-user-login").is_some_and(|u| !u.is_empty())
            && single_header(r, "x-forwarded-proto").is_some_and(|p| p.eq_ignore_ascii_case("https"))
            && single_header(r, "x-forwarded-host").is_some_and(|xfh| origin_matches_authority(&o, xfh, "https"))
    }
    /// Verify `secret` against the hub's root token (`<home>/token`) or a live paired device's 32-hex credential
    /// (from the live `pairing::Registry`, or `devices-v1.json` loaded at startup).
    fn verify_secret(&self, secret: &str) -> Option<AuthGrant> {
        if self.root.is_empty() || secret.is_empty() {
            return None;
        }
        if same(&self.root, secret) {
            return Some(AuthGrant { token: self.root.clone(), is_root: true });
        }
        if secret.len() != 32 || !secret.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return None;
        }
        if let Some(p) = self.pairing.get() {
            return p.holds(secret).then(|| AuthGrant { token: secret.to_string(), is_root: false });
        }
        let d = digest(secret);
        self.devices
            .iter()
            .any(|(h, revoked)| !*revoked && same(h, &d))
            .then(|| AuthGrant { token: secret.to_string(), is_root: false })
    }
    /// Single shared HTTP authentication validator: checks browser origin rules, extracts the credential
    /// permitted by `mode`, and verifies it against both the hub root token and paired device tokens.
    pub fn authenticate(&self, r: &Req, mode: HttpAuth) -> Option<AuthGrant> {
        if self.root.is_empty() || !Self::browser(r) {
            return None;
        }
        // Fail closed on duplicate Authorization headers.
        if r.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("authorization")).count() > 1 {
            return None;
        }
        let secret: std::borrow::Cow<'_, str> = match mode {
            HttpAuth::BearerOnly => {
                if !r.param("token").is_empty()
                    || r.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("cookie"))
                {
                    return None;
                }
                std::borrow::Cow::Borrowed(Self::bearer(r)?)
            }
            HttpAuth::HeaderOrCookie => {
                if let Some(auth) = single_header(r, "authorization") {
                    if Self::has_bearer_scheme(auth) {
                        std::borrow::Cow::Borrowed(Self::bearer_from_header(auth)?)
                    } else {
                        std::borrow::Cow::Borrowed(Self::bp_token_cookie(r)?)
                    }
                } else {
                    std::borrow::Cow::Borrowed(Self::bp_token_cookie(r)?)
                }
            }
            HttpAuth::Standard => {
                if let Some(auth) = single_header(r, "authorization") {
                    if Self::has_bearer_scheme(auth) {
                        std::borrow::Cow::Borrowed(Self::bearer_from_header(auth)?)
                    } else {
                        match extract_bp_token(&r.headers) {
                            CookieToken::One(c) => std::borrow::Cow::Borrowed(c),
                            CookieToken::Duplicate => return None,
                            CookieToken::Absent => std::borrow::Cow::Owned(Self::query_token(r)?),
                        }
                    }
                } else {
                    match extract_bp_token(&r.headers) {
                        CookieToken::One(c) => std::borrow::Cow::Borrowed(c),
                        CookieToken::Duplicate => return None,
                        CookieToken::Absent => std::borrow::Cow::Owned(Self::query_token(r)?),
                    }
                }
            }
        };
        self.verify_secret(secret.as_ref())
    }
    /// Auth.allowed: browser rules, then a root or paired device credential via Bearer, `bp_token` cookie, or `?token=`.
    pub fn allowed(&self, r: &Req) -> bool {
        self.authenticate(r, HttpAuth::Standard).is_some()
    }
    /// Auth.cache_request: GET, browser rules, and a root or paired device credential via Bearer or `bp_token` cookie (never `?token=`).
    pub fn paired_request(&self, r: &Req) -> bool {
        r.method == "GET" && self.authenticate(r, HttpAuth::HeaderOrCookie).is_some()
    }
    /// Strict bearer-only authentication (browser rules + root or paired device `Authorization: Bearer`, no `?token=` or `Cookie`).
    pub fn bearer_allowed(&self, r: &Req) -> bool {
        self.authenticate(r, HttpAuth::BearerOnly).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn req(target: &str, hs: &[(&str, &str)]) -> Req { Req::new("GET", target, hs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()) }
    fn h(k: &str, v: &str) -> (&'static str, String) { (Box::leak(k.to_string().into_boxed_str()), v.to_string()) }
    fn with(hs: &[(&str, &str)], path: &str) -> Req { req(path, hs) }
    // laws auth_* of LAWS, stated over many paths and tokens
    #[test] fn auth_foreign_origin_denied() {
        for path in ["/ws", "/ws?token=secret", "/x?token=t&y=1", ""] { for token in ["secret", "t", "", "a b"] {
            let a = Auth::with_root(token);
            assert!(!a.allowed(&with(&[("origin", "https://foreign.example"), ("host", "localhost:3787")], path))); } }
    }
    #[test] fn auth_empty_remote_token_denied() { assert!(!Auth::with_root("").allowed(&with(&[], "/ws?token="))); }
    #[test] fn auth_cookie_prefix_denied() { assert!(!Auth::with_root("secret").allowed(&with(&[("cookie", "bp_token=secret-extra")], "/ws"))); }
    #[test] fn auth_loopback_host_needs_token() { assert!(!Auth::with_root("secret").allowed(&with(&[("host", "127.0.0.1:3787")], "/ws"))); }
    #[test] fn auth_localhost_needs_token() { assert!(!Auth::with_root("secret").allowed(&with(&[("host", "localhost:3787")], "/mcp/t1"))); }
    #[test] fn auth_no_host_needs_token() { assert!(!Auth::with_root("secret").allowed(&with(&[], "/ws"))); }
    #[test] fn auth_loopback_with_token() { assert!(Auth::with_root("secret").allowed(&with(&[("host", "127.0.0.1:3787")], "/ws?token=secret"))); let _ = h; }
    #[test] fn token_forms() {
        let a = Auth::with_root("tok123");
        assert!(a.allowed(&req("/ws?token=tok123", &[]))); assert!(a.allowed(&req("/ws", &[("Authorization", "Bearer tok123")])));
        assert!(a.allowed(&req("/ws", &[("Cookie", "x=1; bp_token=tok123")])));
        assert!(!a.allowed(&req("/ws?token=nope", &[]))); assert!(!a.allowed(&req("/ws", &[])));
    }
    #[test] fn an_empty_token_admits_nobody() { let a = Auth::with_root(""); assert!(!a.allowed(&req("/ws?token=", &[]))); assert!(!a.allowed(&req("/ws", &[]))); }
    #[test] fn browser_rules() {
        let a = Auth::with_root("t");
        assert!(!a.allowed(&req("/ws?token=t", &[("Origin", "http://evil.example"), ("Host", "hub:1")])));
        assert!(a.allowed(&req("/ws?token=t", &[("Origin", "http://hub:1"), ("Host", "hub:1")])));
        assert!(!a.allowed(&req("/ws?token=t", &[("Sec-Fetch-Site", "cross-site")])));
    }
    #[test] fn tailscale_serve_proxy_origin_rules() {
        let a = Auth::with_root("tok");
        let make = |trusted: bool, headers: &[(&str, &str)]| {
            let mut r = req("/solidcraft-web/bp-boot.js", headers);
            r.trusted = trusted;
            r
        };
        let valid = [
            ("Host", "127.0.0.1:3797"),
            ("X-Forwarded-Host", "node.tail.ts.net:8451"),
            ("X-Forwarded-Proto", "https"),
            ("Tailscale-User-Login", "person@example.com"),
            ("Origin", "https://node.tail.ts.net:8451"),
            ("Sec-Fetch-Site", "same-origin"),
            ("Cookie", "bp_token=tok"),
        ];
        assert!(a.allowed(&make(true, &valid)));
        // Default :443 port normalization between Origin and X-Forwarded-Host
        let valid_443 = [
            ("Host", "localhost:3797"),
            ("X-Forwarded-Host", "node.tail.ts.net:443"),
            ("X-Forwarded-Proto", "https"),
            ("Tailscale-User-Login", "person@example.com"),
            ("Origin", "https://node.tail.ts.net"),
            ("Cookie", "bp_token=tok"),
        ];
        assert!(a.allowed(&make(true, &valid_443)));

        // Untrusted socket must be denied
        assert!(!a.allowed(&make(false, &valid)));
        // Foreign Origin must be denied
        let mut wrong_origin = valid;
        wrong_origin[4] = ("Origin", "https://evil.example");
        assert!(!a.allowed(&make(true, &wrong_origin)));
        // Funnel requests must be denied
        let mut funnel = valid.to_vec();
        funnel.push(("Tailscale-Funnel-Request", "true"));
        assert!(!a.allowed(&make(true, &funnel)));
        // Missing Tailscale-User-Login must be denied
        let no_login: Vec<_> = valid.iter().copied().filter(|(k, _)| *k != "Tailscale-User-Login").collect();
        assert!(!a.allowed(&make(true, &no_login)));
        // Non-HTTPS X-Forwarded-Proto must be denied
        let mut http_proto = valid;
        http_proto[2] = ("X-Forwarded-Proto", "http");
        assert!(!a.allowed(&make(true, &http_proto)));
        // Duplicate X-Forwarded-Host must be denied
        let mut dup_xfh = valid.to_vec();
        dup_xfh.push(("X-Forwarded-Host", "evil.example"));
        assert!(!a.allowed(&make(true, &dup_xfh)));
        // Sec-Fetch-Site: cross-site must be denied
        let mut cross_site = valid;
        cross_site[5] = ("Sec-Fetch-Site", "cross-site");
        assert!(!a.allowed(&make(true, &cross_site)));
    }
    #[test] fn capability_takes_no_query_token() {
        let a = Auth::with_root("t");
        assert!(!a.paired_request(&req("/client/capabilities?token=t", &[]))); assert!(a.paired_request(&req("/client/capabilities", &[("Authorization", "Bearer t")])));
    }
    #[test] fn paired_device() {
        let dev = "0123456789abcdef0123456789abcdef";
        let mut a = Auth::with_root("root"); a.devices.push((digest(dev), false));
        assert!(a.allowed(&req(&format!("/ws?token={dev}"), &[]))); a.devices[0].1 = true; assert!(!a.allowed(&req(&format!("/ws?token={dev}"), &[])));
    }

    // the registry, once installed, decides every device credential; the root token keeps working; nothing else does
    struct Held(&'static str);
    impl crate::api::Pairing for Held {
        fn holds(&self, token: &str) -> bool { token == self.0 }
        fn resolve(&self, token: &str, _c: u64, _r: &str) -> String { if token == self.0 { token.into() } else { String::new() } }
        fn active(&self, _c: u64) -> bool { true }
        fn forget(&self, _c: u64) {}
    }
    #[test] fn the_pairing_registry_decides_device_credentials_and_nothing_else_passes() {
        let dev = "0123456789abcdef0123456789abcdef"; let other = "fedcba9876543210fedcba9876543210";
        let a = Auth::with_root("roottoken"); a.set_pairing(std::sync::Arc::new(Held(dev)));
        let get = |tok: &str| req("/x", &[("authorization", &format!("Bearer {tok}"))]);
        assert!(a.allowed(&get("roottoken")), "the hub token holds");
        assert!(a.allowed(&get(dev)), "a held device credential holds");
        assert!(!a.allowed(&get(other)), "a well-formed credential nobody holds is denied");
        assert!(!a.allowed(&get("not-hex")), "a malformed credential is denied");
        assert!(!a.allowed(&req("/x", &[])), "no credential is denied");
        assert!(!a.allowed(&req("/x", &[("authorization", &format!("Bearer {dev}")), ("origin", "http://evil.example"), ("host", "h:1")])), "a foreign origin is denied");
    }

    #[test] fn a_paired_device_passes_the_paired_request_check_with_its_bearer_or_cookie_never_its_query_token() {
        let dev = "0123456789abcdef0123456789abcdef"; let other = "fedcba9876543210fedcba9876543210";
        let a = Auth::with_root("roottoken"); a.set_pairing(std::sync::Arc::new(Held(dev)));
        let bearer = |t: &str| req("/client/capabilities", &[("Authorization", &format!("Bearer {t}"))]);
        assert!(a.paired_request(&bearer(dev)), "a held device's bearer");
        assert!(a.paired_request(&req("/client/capabilities", &[("Cookie", &format!("bp_token={dev}"))])), "a held device's cookie");
        assert!(a.paired_request(&bearer("roottoken")), "the hub token still holds");
        assert!(!a.paired_request(&req(&format!("/client/capabilities?token={dev}"), &[])), "never ?token=");
        assert!(!a.paired_request(&bearer(other)), "a credential nobody holds (revoked or unknown)");
        assert!(!a.paired_request(&bearer("not-hex")) && !a.paired_request(&req("/client/capabilities", &[])), "malformed or none");
        assert!(!a.paired_request(&req("/client/capabilities", &[("Authorization", &format!("Bearer {dev}")), ("Origin", "http://evil.example"), ("Host", "h:1")])), "a foreign origin");
        let mut post = bearer(dev); post.method = "POST".into(); assert!(!a.paired_request(&post), "GET only");
    }
    #[test] fn revoked_is_read_as_javascript_truthiness_not_only_true() {
        use serde_json::json;
        for v in [json!(true), json!(1), json!("yes"), json!("false"), json!([]), json!({}), json!(-1), json!(0.5)] { assert!(truthy(&v), "{v}") }
        for v in [json!(false), json!(null), json!(0), json!(""), json!(0.0)] { assert!(!truthy(&v), "{v}") }
        // end to end through load(): a device whose revoked field is 1 or "yes" is not admitted
        let dir = crate::plat::tmp::dir("auth-rev");
        let tok = "0123456789abcdef0123456789abcdef"; let hash = hex::encode(Sha256::digest(tok.as_bytes()));
        std::fs::write(dir.join("token"), "roottoken").unwrap();
        for (revoked, admitted) in [("false", true), ("null", true), ("0", true), ("1", false), ("\"yes\"", false), ("true", false)] {
            std::fs::write(dir.join("devices-v1.json"), format!("{{\"devices\":[{{\"hash\":\"{hash}\",\"revoked\":{revoked}}}]}}")).unwrap();
            let a = Auth::load(&dir);
            assert_eq!(a.allowed(&req("/x", &[("authorization", &format!("Bearer {tok}"))])), admitted, "revoked = {revoked}");
        }
    }
    #[test] fn param_is_the_second_question_mark_segment() {
        assert_eq!(r_param_check("/ws?token=abc?x=1&y=2", "token"), "abc");
        assert_eq!(r_param_check("/ws?token=abc?x=1&y=2", "x"), "");
        assert_eq!(req("/ws?a=1&token=t", &[]).param("token"), "t");
        assert_eq!(req("/ws", &[]).param("token"), "");
        assert_eq!(req("?token=z", &[]).param("token"), "z");
    }
    fn r_param_check(t: &str, k: &str) -> String { req(t, &[]).param(k) }

    #[test] fn authenticate_modes_and_header_hardening() {
        let dir = crate::plat::tmp::dir("auth-modes");
        let root = "root-secret-token";
        let dev = "0123456789abcdef0123456789abcdef";
        let rev = "fedcba9876543210fedcba9876543210";
        std::fs::write(dir.join("token"), root).unwrap();
        std::fs::write(
            dir.join("devices-v1.json"),
            serde_json::json!({
                "devices": [
                    {"hash": digest(dev), "revoked": false},
                    {"hash": digest(rev), "revoked": true},
                ]
            })
            .to_string(),
        )
        .unwrap();
        let a = Auth::load(&dir);

        // Root & paired device grants identify root vs paired device cleanly across all modes.
        let g_root = a.authenticate(&req("/x", &[("Authorization", &format!("Bearer {root}"))]), HttpAuth::Standard).unwrap();
        assert_eq!(g_root, AuthGrant { token: root.into(), is_root: true });
        let g_dev = a.authenticate(&req("/x", &[("Authorization", &format!("bearer {dev}"))]), HttpAuth::Standard).unwrap();
        assert_eq!(g_dev, AuthGrant { token: dev.into(), is_root: false });
        assert!(a.authenticate(&req("/x", &[("Authorization", &format!("BEARER {dev}"))]), HttpAuth::BearerOnly).is_some());

        // BearerOnly rejects query token and cookies even with valid Authorization header.
        assert!(!a.bearer_allowed(&req(&format!("/x?token={dev}"), &[("Authorization", &format!("Bearer {dev}"))])));
        assert!(!a.bearer_allowed(&req("/x", &[("Authorization", &format!("Bearer {dev}")), ("Cookie", "other=1")])));
        assert!(a.bearer_allowed(&req("/x", &[("Authorization", &format!("Bearer {dev}"))])));

        // HeaderOrCookie accepts Bearer and Cookie, rejects ?token=.
        assert!(a.authenticate(&req("/x", &[("Cookie", &format!("bp_token={dev}"))]), HttpAuth::HeaderOrCookie).is_some());
        assert!(a.authenticate(&req(&format!("/x?token={dev}"), &[]), HttpAuth::HeaderOrCookie).is_none());

        // Revoked, empty Bearer (must not fall back to ?token=), duplicate Authorization, and duplicate bp_token cookies fail closed.
        assert!(a.authenticate(&req("/x", &[("Authorization", &format!("Bearer {rev}"))]), HttpAuth::Standard).is_none());
        assert!(a.authenticate(&req(&format!("/x?token={root}"), &[("Authorization", "Bearer ")]), HttpAuth::Standard).is_none());
        assert!(a.authenticate(&req("/x", &[("Authorization", "Bearer wrong"), ("Authorization", &format!("Bearer {root}"))]), HttpAuth::Standard).is_none());
        assert!(a.authenticate(&req("/x", &[("Cookie", &format!("bp_token=wrong; bp_token={root}"))]), HttpAuth::Standard).is_none());
        assert!(a.authenticate(&req(&format!("/x?token={root}"), &[("Cookie", &format!("bp_token=wrong; bp_token={root}"))]), HttpAuth::Standard).is_none());
    }
}
