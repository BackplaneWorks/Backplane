//! Request checks shared by all dedicated HTTPS ingress transports.
//! Production accepts the proxy's Tailscale-User-Login assertion over a Unix socket in
//! a 0700 directory reserved for its Tailscale backend. A loopback TCP backend is forbidden.
//! Same-user processes already have access to the native hub token and fall inside the local
//! trust boundary. Directory permissions alone cannot identify the proxy among those processes.
//! Before reading headers, the production transport must check OS peer credentials where available
//! against the expected proxy child or dedicated system tailscaled identity and reject strangers.
//! The login still requires a paired device cookie for protected data and native approval for enrollment.
use crate::auth::Req;

/// The transport supplies its configured public authority and verifies the
/// identity of the incoming connection before passing the request here.
pub(crate) struct BrowserIngress<'a> {
    pub authority: &'a str,
    pub verified_login: &'a str,
}

fn single_header<'a>(req: &'a Req, name: &str) -> Option<&'a str> {
    let mut values = req.headers.iter().filter(|(key, _)| key.eq_ignore_ascii_case(name));
    let value = values.next()?.1.as_str();
    values.next().is_none().then_some(value)
}

impl BrowserIngress<'_> {
    pub(crate) fn accepts(&self, req: &Req, upgrade: bool) -> bool {
        if self.verified_login.is_empty() || self.authority.is_empty()
            || single_header(req, "host") != Some(self.authority)
        {
            return false;
        }
        let needs_origin = upgrade || req.method != "GET";
        let mut origins = req.headers.iter().filter(|(key, _)| key.eq_ignore_ascii_case("origin"));
        match origins.next() {
            None => !needs_origin,
            Some((_, value)) => origins.next().is_none()
                && value.strip_prefix("https://") == Some(self.authority),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_recording_is_a_protected_asset_by_its_own_id_only() {
        assert!(super::is_protected_asset("/ring/audio/n0123456789abcdef") && super::is_protected_asset("/ring/audio/n0123456789abcdef.m4a"));
        for no in ["/ring/audio/", "/ring/audio/../x", "/ring/audio/n0123456789ABCDEF", "/ring/audio/n0123456789abcdef/x", "/ring/hook", "/ring"] { assert!(!super::is_protected_asset(no), "{no}"); }
        assert!(super::is_protected_asset("/bots/t1/screen.jpg"));
        assert!(super::is_protected_asset("/bots/p1~t1/screen.jpg"));
        assert!(super::is_protected_asset("/bots/p1%7Et1/screen.jpg"));
        for no in ["/bots//screen.jpg", "/bots/../screen.jpg", "/bots/a~b~c/screen.jpg", "/bots/~t1/screen.jpg", "/bots/p1~/screen.jpg"] {
            assert!(!super::is_protected_asset(no), "{no}");
        }
        assert!(super::SECURITY_HEADERS.contains("media-src 'self'"), "the page may play a recording from its own origin, and from nowhere else");
    }
    #[test]
    fn terminal_lazy_assets_require_paired_session() {
        for path in ["/assets/terminal.js", "/assets/xterm.css", "/assets/editor.js", "/assets/kicad-editor.js", "/assets/solid3d.js", "/assets/usage-chart.js", "/assets/cat-lounge.js", "/assets/viewer-pane.js", "/assets/viewer-pane.css", "/assets/mark-hand.js", "/assets/settings.js", "/assets/mgmt.js", "/assets/swarm.js", "/assets/addproject.js", "/assets/favorite-models-menu.js", "/assets/model-deck-sheet.js", "/assets/onboard.js", "/assets/usage-popover.js", "/assets/i18n-es.js", "/assets/i18n-ja.js"] {
            assert!(static_asset(path, false).is_none(), "{path} must require pairing");
            assert!(static_asset(path, true).is_some(), "{path} must be served when paired");
        }
    }
    /// A chunk split out of app.js, or a picture, that is not on the allowlist 404s on a real hub, and the page that wanted it stays empty.
    #[test]
    fn every_built_script_and_picture_is_served_when_paired() {
        for e in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/dist/assets")).unwrap() {
            let name = e.unwrap().file_name().into_string().unwrap();
            // wasm.js belongs to wasm.html, which the hub does not serve
            if (name.ends_with(".js") && name != "wasm.js") || name.ends_with(".svg") {
                assert!(static_asset(&format!("/assets/{name}"), true).is_some(), "/assets/{name} is built but not served");
                let ver = static_asset(&format!("/assets/~{BUNDLE_HASH}/{name}"), true);
                assert!(ver.as_ref().is_some_and(|a| a.immutable), "/assets/~{BUNDLE_HASH}/{name} must be served immutable");
            }
        }
    }

    /// A page load without the session cookie (another site's link, a page WebKit restored) gets the pairing page; that page's own
    /// request carries the cookie and is told the browser is paired. Not so without the cookie, for another login, or once revoked.
    #[tokio::test]
    async fn the_pairing_page_learns_that_its_browser_is_paired() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = crate::plat::tmp::dir("webingress-resume");
        std::fs::write(dir.join("token"), "tok").unwrap();
        std::fs::write(dir.join("events.jsonl"), "{\"$\":\"SettingSet\",\"key\":\"web.enabled\",\"value\":\"1\",\"at\":1}\n").unwrap();
        let cfg = crate::hub::Cfg { home: dir.to_path_buf(), version: "0.16.4".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = crate::hub::Hub::start(cfg, std::sync::Arc::new(crate::presenter::Canned { reply: serde_json::json!({}) })).await.unwrap();
        let (reg, _routes) = crate::net::start::open(&hub.cfg.home, "127.0.0.1", 0).unwrap();
        let (asked, poll) = reg.browser_request("person@example.com", "Test Browser").unwrap();
        assert!(reg.browser_decide(asked["id"].as_str().unwrap(), true));
        let session = reg.browser_wait("person@example.com", &poll).await.unwrap().unwrap();
        let cookie = format!("Cookie: __Host-bp_web={session}\r\n");
        let get = |path: &str, login: &str, extra: &str| {
            let (hub, raw) = (hub.clone(), format!("GET {path} HTTP/1.1\r\nHost: desktop.example.test\r\nTailscale-User-Login: {login}\r\n{extra}\r\n"));
            async move {
                let (mut client, server) = tokio::io::duplex(256 * 1024);
                let served = tokio::spawn(async move { serve(hub, server, "desktop.example.test").await });
                client.write_all(raw.as_bytes()).await.unwrap();
                let mut reply = String::new();
                client.read_to_string(&mut reply).await.unwrap();
                served.await.unwrap().unwrap();
                assert!(reply.starts_with("HTTP/1.1 200 "), "{reply}");
                reply.split_once("\r\n\r\n").unwrap().1.to_owned()
            }
        };
        let info = |login: &'static str, extra: String| { let reply = get("/auth/web/info", login, &extra); async move { serde_json::from_str::<serde_json::Value>(&reply.await).unwrap() } };
        assert!(get("/", "person@example.com", "").await.contains("id=\"pair-root\""));
        let known = info("person@example.com", cookie.clone()).await;
        assert_eq!(known, serde_json::json!({"address":"https://desktop.example.test", "paired":true}));
        assert!(!get("/", "person@example.com", &cookie).await.contains("id=\"pair-root\""));
        assert_eq!(info("person@example.com", String::new()).await["paired"], false);
        assert_eq!(info("second@example.com", cookie.clone()).await["paired"], false);
        let id = reg.list()["devices"].as_array().unwrap().iter().find(|d| d["kind"] == "browser").unwrap()["id"].as_str().unwrap().to_owned();
        assert_eq!(reg.revoke(&id)["ok"], true);
        assert_eq!(info("person@example.com", cookie).await["paired"], false);
    }

    /// Through the real request path: what a browser downloads on a first and a repeat load, after an update, and when it is not paired.
    #[tokio::test]
    async fn client_files_are_compressed_and_revalidated_for_a_paired_browser_only() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = crate::plat::tmp::dir("webingress-static");
        std::fs::write(dir.join("token"), "tok").unwrap();
        std::fs::write(dir.join("events.jsonl"), "{\"$\":\"SettingSet\",\"key\":\"web.enabled\",\"value\":\"1\",\"at\":1}\n").unwrap();
        let cfg = crate::hub::Cfg { home: dir.to_path_buf(), version: "0.16.4".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
        let hub = crate::hub::Hub::start(cfg, std::sync::Arc::new(crate::presenter::Canned { reply: serde_json::json!({}) })).await.unwrap();
        let (reg, _routes) = crate::net::start::open(&hub.cfg.home, "127.0.0.1", 0).unwrap();
        let (asked, poll) = reg.browser_request("person@example.com", "Test Browser").unwrap();
        assert!(reg.browser_decide(asked["id"].as_str().unwrap(), true));
        let session = reg.browser_wait("person@example.com", &poll).await.unwrap().unwrap();
        let cookie = format!("Cookie: __Host-bp_web={session}\r\n");
        // (status and headers, body)
        let get = |method: &'static str, path: &str, extra: String| {
            let (hub, raw) = (hub.clone(), format!("{method} {path} HTTP/1.1\r\nHost: desktop.example.test\r\nTailscale-User-Login: person@example.com\r\n{extra}\r\n"));
            async move {
                let (mut client, server) = tokio::io::duplex(64 * 1024);
                let served = tokio::spawn(async move { serve(hub, server, "desktop.example.test").await });
                client.write_all(raw.as_bytes()).await.unwrap();
                let mut reply = vec![];
                client.read_to_end(&mut reply).await.unwrap();
                served.await.unwrap().unwrap();
                let end = reply.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                (String::from_utf8(reply[..end].to_vec()).unwrap(), reply[end..].to_vec())
            }
        };
        let field = |head: &str, name: &str| head.lines().find_map(|l| l.strip_prefix(name).and_then(|v| v.strip_prefix(": "))).map(str::to_owned);
        let security = SECURITY_HEADERS.split("\r\n").filter(|l| !l.is_empty() && !l.starts_with("Cache-Control")).collect::<Vec<_>>();
        assert_eq!(security.len(), 3);
        const BROWSER: &str = "Accept-Encoding: gzip, deflate, br, zstd\r\n";

        let (mut first, mut again) = (0, 0);
        for path in ["/", "/assets/style.css", "/assets/app.js", "/assets/favicon.svg", "/assets/terminal.js", "/assets/editor.js", "/assets/viewer-pane.js", "/assets/viewer-pane.css", "/assets/mark-hand.js", "/assets/settings.js", "/assets/mgmt.js", "/assets/swarm.js", "/assets/addproject.js", "/assets/favorite-models-menu.js", "/assets/model-deck-sheet.js", "/assets/onboard.js", "/assets/usage-popover.js", "/assets/i18n-es.js", "/assets/i18n-ja.js", "/assets/mesh-worker.js", "/assets/xterm.css", "/assets/pair.js", "/assets/notify.mp3"] {
            let plain = static_asset(path, true).unwrap().plain;
            let (head, body) = get("GET", path, format!("{cookie}{BROWSER}")).await;
            assert!(head.starts_with("HTTP/1.1 200 "), "{path}: {head}");
            assert_eq!(field(&head, "Content-Length").unwrap(), body.len().to_string(), "{path}");
            first += body.len();
            for line in &security { assert!(head.contains(line), "{path} lost {line}"); }
            if path == "/" {
                // paired and unpaired browsers get different pages here: never kept, no tag
                assert!(head.contains("Cache-Control: private, no-store\r\n") && field(&head, "ETag").is_none(), "{head}");
                assert_eq!(body, plain);
                again += body.len();
                continue;
            }
            assert!(head.contains("Cache-Control: private, no-cache\r\n") && head.contains("Vary: Accept-Encoding\r\n"), "{path}: {head}");
            if path.ends_with(".mp3") {
                assert!(field(&head, "Content-Encoding").is_none() && body == plain);
            } else {
                assert_eq!(field(&head, "Content-Encoding").as_deref(), Some("gzip"), "{path}");
                let mut out = vec![];
                std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&body[..]), &mut out).unwrap();
                assert!(out == plain, "{path}: other bytes after gzip");
            }
            let etag = field(&head, "ETag").unwrap();

            // a client that takes no gzip gets the plain file, under the same tag
            for accept in ["", "Accept-Encoding: br\r\n", "Accept-Encoding: gzip;q=0\r\n", "Accept-Encoding: identity;q=1, *;q=0\r\n"] {
                let (head, body) = get("GET", path, format!("{cookie}{accept}")).await;
                assert!(head.starts_with("HTTP/1.1 200 ") && field(&head, "Content-Encoding").is_none() && body == plain, "{path} {accept}: {head}");
                assert!(head.contains("Vary: Accept-Encoding\r\n") && field(&head, "ETag").as_ref() == Some(&etag), "{path} {accept}: {head}");
            }

            // a repeat load: no body, the same security headers
            for tag in [etag.clone(), etag.trim_start_matches("W/").to_owned(), format!("\"other\", {etag}")] {
                let (head, body) = get("GET", path, format!("{cookie}{BROWSER}If-None-Match: {tag}\r\n")).await;
                assert!(head.starts_with("HTTP/1.1 304 ") && body.is_empty(), "{path}: {head}");
                assert!(head.contains("Cache-Control: private, no-cache\r\n") && head.contains("Vary: Accept-Encoding\r\n") && field(&head, "ETag").as_ref() == Some(&etag), "{path}: {head}");
                for line in &security { assert!(head.contains(line), "{path}: a 304 lost {line}"); }
                again += body.len();
            }
            // the first load after an update: the kept tag is another content's
            let (head, _) = get("GET", path, format!("{cookie}{BROWSER}If-None-Match: W/\"00000000000000000000000000000000\"\r\n")).await;
            assert!(head.starts_with("HTTP/1.1 200 "), "{path}: {head}");

            // not paired: a tag it once had confirms nothing, and none is named
            if static_asset(path, false).is_none() {
                for tag in ["", &format!("If-None-Match: {etag}\r\n"), "If-None-Match: *\r\n"] {
                    let (head, body) = get("GET", path, format!("{BROWSER}{tag}")).await;
                    assert!(head.starts_with("HTTP/1.1 401 ") && field(&head, "ETag").is_none() && head.contains("Cache-Control: private, no-store\r\n"), "{path}: {head}");
                    assert_eq!(body, br#"{"state":"unpaired"}"#);
                }
            }
            // HEAD was never served here
            assert!(get("HEAD", path, format!("{cookie}If-None-Match: {etag}\r\n")).await.0.starts_with("HTTP/1.1 401 "));
        }
        assert!(first < 975_000, "every file once: {first} bytes"); // compressed, all of them: each has its own limit in web_dist_tests
        assert!(again < 1_000, "every file again: {again} bytes");

        // versioned asset folder `/assets/~<hash>/<name>`: current hash is immutable, old hash is no-cache, garbage is 404, unpaired is 401
        let prefix = format!("/assets/~{BUNDLE_HASH}/");
        let (root_head, root_body) = get("GET", "/", format!("{cookie}{BROWSER}")).await;
        let root_html = String::from_utf8(root_body).unwrap();
        assert!(root_head.contains("Cache-Control: private, no-store\r\n") && field(&root_head, "ETag").is_none());
        for f in ["app.js", "style.css", "favicon.svg"] {
            assert!(root_html.contains(&format!("{prefix}{f}")), "index.html must reference {prefix}{f}: {root_html}");
        }
        let ver_app = format!("{prefix}app.js");
        let (vh, vb) = get("GET", &ver_app, format!("{cookie}{BROWSER}")).await;
        assert!(vh.starts_with("HTTP/1.1 200 ") && vh.contains("Cache-Control: private, max-age=31536000, immutable\r\n") && vh.contains("Vary: Accept-Encoding\r\n"), "{vh}");
        let v_etag = field(&vh, "ETag").unwrap();
        assert!(!vb.is_empty());
        let (vh304, vb304) = get("GET", &ver_app, format!("{cookie}{BROWSER}If-None-Match: {v_etag}\r\n")).await;
        assert!(vh304.starts_with("HTTP/1.1 304 ") && vb304.is_empty() && vh304.contains("Cache-Control: private, max-age=31536000, immutable\r\n") && field(&vh304, "ETag").as_ref() == Some(&v_etag), "{vh304}");
        for line in &security { assert!(vh304.contains(line), "versioned 304 lost {line}"); }

        // old hash: serves current file with private, no-cache (not immutable)
        let old_hash = if BUNDLE_HASH == "0000000000000000" { "1111111111111111" } else { "0000000000000000" };
        let old_app = format!("/assets/~{old_hash}/app.js");
        let (oh, ob) = get("GET", &old_app, format!("{cookie}{BROWSER}")).await;
        assert!(oh.starts_with("HTTP/1.1 200 ") && oh.contains("Cache-Control: private, no-cache\r\n") && !oh.contains("immutable") && ob == vb, "{oh}");
        let (oh304, ob304) = get("GET", &old_app, format!("{cookie}{BROWSER}If-None-Match: {v_etag}\r\n")).await;
        assert!(oh304.starts_with("HTTP/1.1 304 ") && ob304.is_empty() && oh304.contains("Cache-Control: private, no-cache\r\n"), "{oh304}");

        // open page over an update: old-hash i18n-ja.js and viewer-pane.css still resolve with no-cache
        for name in ["i18n-ja.js", "viewer-pane.css"] {
            let (h, b) = get("GET", &format!("/assets/~{old_hash}/{name}"), format!("{cookie}{BROWSER}")).await;
            assert!(h.starts_with("HTTP/1.1 200 ") && h.contains("Cache-Control: private, no-cache\r\n") && !h.contains("immutable") && !b.is_empty(), "{name}: {h}");
        }

        // English index.html has no sidecar i18n script; Spanish browser (Accept-Language or bp_locale cookie) gets i18n-es.js before app.js
        assert!(!root_html.contains("i18n-es.js") && !root_html.contains("i18n-ja.js"), "English page must not inject i18n sidecar: {root_html}");
        let (_, es_body) = get("GET", "/", format!("{cookie}{BROWSER}Accept-Language: es-ES,es;q=0.9\r\n")).await;
        let es_html = String::from_utf8(es_body).unwrap();
        let es_pos = es_html.find(&format!("<script src=\"{prefix}i18n-es.js\"></script>")).expect("Spanish Accept-Language must inject i18n-es.js");
        let app_pos = es_html.find(&format!("<script type=\"module\" src=\"{prefix}app.js\"></script>")).expect("app.js tag");
        assert!(es_pos < app_pos, "i18n-es.js must appear before app.js");
        // the hub's own setting goes before the browser's language, and this browser's choice before both
        hub.commit(&serde_json::json!({"$":"SettingSet","key":"ui.lang","value":"en","at":2})).await.unwrap();
        let (_, en_body) = get("GET", "/", format!("{cookie}{BROWSER}Accept-Language: es-ES,es;q=0.9\r\n")).await;
        assert!(!String::from_utf8(en_body).unwrap().contains("i18n-es.js"));
        let (_, es_c_body) = get("GET", "/", format!("{}; bp_locale=es\r\n{BROWSER}", cookie.trim_end())).await;
        assert!(String::from_utf8(es_c_body).unwrap().contains(&format!("{prefix}i18n-es.js")));

        // garbage under /assets/~...: 404 when paired
        for bad in ["/assets/~/app.js", "/assets/~nothex/app.js", "/assets/~deadbeef/a/app.js", "/assets/~deadbeef/nope.js", &format!("/assets/~{BUNDLE_HASH}/../app.js")] {
            let (bh, _) = get("GET", bad, format!("{cookie}{BROWSER}")).await;
            assert!(bh.starts_with("HTTP/1.1 404 "), "{bad} must be 404: {bh}");
        }

        // unpaired on versioned app.js (current or old hash): 401 no-store, no ETag
        for p in [&ver_app, &old_app] {
            for extra in ["", &format!("If-None-Match: {v_etag}\r\n")] {
                let (uh, _) = get("GET", p, format!("{BROWSER}{extra}")).await;
                assert!(uh.starts_with("HTTP/1.1 401 ") && uh.contains("Cache-Control: private, no-store\r\n") && field(&uh, "ETag").is_none(), "{p}: {uh}");
            }
        }

        // unpaired, then reloaded: the pairing page, and the app's files are refused though the browser holds their tags
        let device = reg.list()["devices"].as_array().unwrap().iter().find(|d| d["kind"] == "browser").unwrap()["id"].as_str().unwrap().to_owned();
        assert_eq!(reg.revoke(&device)["ok"], true);
        let (head, body) = get("GET", "/", format!("{cookie}{BROWSER}")).await;
        assert!(head.starts_with("HTTP/1.1 200 ") && head.contains("Cache-Control: private, no-store\r\n") && body == static_asset("/", false).unwrap().plain, "{head}");
        let pair_html = String::from_utf8(body).unwrap();
        for f in ["pair.js", "style.css", "favicon.svg"] {
            assert!(pair_html.contains(&format!("{prefix}{f}")), "pair.html must reference {prefix}{f}: {pair_html}");
        }
        let tag = static_asset("/assets/app.js", true).unwrap().etag.unwrap();
        assert!(get("GET", "/assets/app.js", format!("{cookie}If-None-Match: {tag}\r\n")).await.0.starts_with("HTTP/1.1 401 "));
        assert!(get("GET", &ver_app, format!("{cookie}If-None-Match: {v_etag}\r\n")).await.0.starts_with("HTTP/1.1 401 "));
    }

    #[test]
    fn a_changed_file_gets_another_tag() {
        let tags = ["app.js", "style.css", "terminal.js", "editor.js", "mesh-worker.js", "xterm.css", "pair.js", "favicon.svg", "notify.mp3"]
            .map(|name| static_asset(&format!("/assets/{name}"), true).unwrap());
        for a in &tags {
            use sha2::Digest;
            assert_eq!(a.etag.unwrap(), format!("W/\"{}\"", hex::encode(&sha2::Sha256::digest(a.plain)[..16])), "the tag is the content's hash");
        }
    }

    #[tokio::test]
    async fn ws_upgrade_targets_enforce_exact_allowlist_and_auth() {
        use futures_util::{SinkExt, StreamExt};
        use serde_json::{json, Value};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};

        let dir = crate::plat::tmp::dir("webingress-ws-targets");
        std::fs::write(dir.join("token"), "tok").unwrap();
        std::fs::write(
            dir.join("events.jsonl"),
            "{\"$\":\"SettingSet\",\"key\":\"web.enabled\",\"value\":\"1\",\"at\":1700000040}\n",
        )
        .unwrap();
        let cfg = crate::hub::Cfg {
            home: dir.to_path_buf(),
            version: "0.16.4".into(),
            commit: "test".into(),
            listen: "127.0.0.1:0".into(),
            os: "linux".into(),
            arch: "x64".into(),
        };
        let hub = crate::hub::Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) }))
            .await
            .unwrap();
        let (reg, _routes) = crate::net::start::open(&hub.cfg.home, "127.0.0.1", 0).unwrap();
        let (req_json, poll_cookie) = reg.browser_request("person@example.com", "Test Browser").unwrap();
        assert!(reg.browser_decide(req_json["id"].as_str().unwrap(), true));
        let session_cookie = reg.browser_wait("person@example.com", &poll_cookie).await.unwrap().unwrap();
        let authority = "web.example.test:8443";

        let raw_status = |target: String, cookie: Option<String>| {
            let hub = hub.clone();
            async move {
                let (mut client, server) = tokio::io::duplex(16 * 1024);
                let srv = tokio::spawn(async move { serve(hub, server, authority).await });
                let mut req = format!(
                    "GET {target} HTTP/1.1\r\nHost: {authority}\r\nOrigin: https://{authority}\r\n\
                     Tailscale-User-Login: person@example.com\r\nConnection: Upgrade\r\n\
                     Upgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
                     Sec-WebSocket-Version: 13\r\n"
                );
                if let Some(c) = cookie {
                    req.push_str(&format!("Cookie: __Host-bp_web={c}\r\n"));
                }
                req.push_str("\r\n");
                client.write_all(req.as_bytes()).await.unwrap();
                let mut resp = Vec::new();
                client.read_to_end(&mut resp).await.unwrap();
                let _ = srv.await;
                let text = String::from_utf8_lossy(&resp);
                text.lines().next().unwrap_or("").to_owned()
            }
        };

        for target in ["/ws?data=1&enc=json", "/ws?data=1&enc=json&z=deflate"] {
            // Unpaired upgrade must get 401 on both exact URLs.
            let status = raw_status(target.to_owned(), None).await;
            assert!(status.starts_with("HTTP/1.1 401 "), "{target} unpaired: got {status}");

            // Paired upgrade must succeed and answer data/1 RPC: as it is, or (`z=deflate`, docs/PHONE-DATA.md Compression) a plain hello naming the codec, then raw DEFLATE.
            let (client_io, server_io) = tokio::io::duplex(64 * 1024);
            let h2 = hub.clone();
            let srv = tokio::spawn(async move { serve(h2, server_io, authority).await });
            let mut ws_req = format!("ws://{authority}{target}").into_client_request().unwrap();
            let headers = ws_req.headers_mut();
            headers.insert("Origin", format!("https://{authority}").parse().unwrap());
            headers.insert("Tailscale-User-Login", "person@example.com".parse().unwrap());
            headers.insert("Cookie", format!("__Host-bp_web={session_cookie}").parse().unwrap());
            let (mut ws, _) = tokio_tungstenite::client_async(ws_req, client_io).await.unwrap();
            let hello: Value = serde_json::from_str(&ws.next().await.unwrap().unwrap().into_text().unwrap()).unwrap();
            assert_eq!(hello["t"], "hello", "{target}: expected hello frame");
            let deflate = target.ends_with("&z=deflate");
            assert_eq!(hello["z"].as_str(), deflate.then_some("deflate"), "{target}: the hello names the codec only when it was asked for");
            ws.send(Message::Text(json!({"id":1,"m":"projects.list","p":{}}).to_string().into())).await.unwrap();
            let mut z = flate2::Decompress::new(false);
            let reply: Value = loop {
                let v: Value = match ws.next().await.unwrap().unwrap() {
                    Message::Text(t) if !deflate => serde_json::from_str(t.as_str()).unwrap(),
                    Message::Binary(b) if deflate => {
                        let mut out = Vec::with_capacity(b.len() * 8 + 1024); let start = z.total_in();
                        loop { let done = (z.total_in() - start) as usize; if out.capacity() - out.len() < 64 { out.reserve(out.capacity()) }
                            z.decompress_vec(&b[done..], &mut out, flate2::FlushDecompress::Sync).unwrap(); if (z.total_in() - start) as usize == b.len() && out.len() < out.capacity() { break } }
                        serde_json::from_slice(&out).unwrap()
                    }
                    m => panic!("{target}: a frame of the wrong kind: {m:?}"),
                };
                if v["t"] == "reply" { break v }
            };
            assert_eq!(reply["t"], "reply", "{target}: expected data/1 reply");
            assert_eq!(reply["id"], 1);
            assert_eq!(reply["ok"], true);
            let _ = ws.close(None).await;
            let _ = tokio::time::timeout(std::time::Duration::from_secs(1), srv).await;
        }

        // Unknown query parameters must still be refused with 404 even when paired.
        for bad in [
            "/ws?data=1&enc=json&z=deflate&extra=1",
            "/ws?data=1&enc=json&z=gzip",
            "/ws?data=1&enc=cbor",
        ] {
            let status = raw_status(bad.to_owned(), Some(session_cookie.clone())).await;
            assert!(status.starts_with("HTTP/1.1 404 "), "{bad} must be refused, got {status}");
        }
    }

    // the file routes on the browser ingress (files/share.rs): a paired browser only, a share's token alone is not enough, nothing stored,
    // a revoked browser refused on its next request (a conditional or ranged one too), and only project files, never the far copies or extra roots
    #[tokio::test]
    async fn web_access_turned_off_ends_an_upload_and_a_download_under_way() {
        use crate::{hub::{Cfg, Hub}, presenter};
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let top = crate::plat::tmp::canonical("ingress-off"); let (home, proj) = (top.join("home"), top.join("proj"));
        std::fs::create_dir_all(&proj).unwrap(); std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("token"), "roottoken").unwrap();
        let log = [serde_json::json!({"$":"ProjectCreated","id":"p1","title":"p","root":proj,"at":1}),
            serde_json::json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"x","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":2}),
            serde_json::json!({"$":"SettingSet","key":"web.enabled","value":"1","at":3})].map(|e| e.to_string()).join("\n") + "\n";
        std::fs::write(home.join("events.jsonl"), log).unwrap();
        const SIZE: usize = 4 << 20;
        std::fs::write(proj.join("big.bin"), vec![7u8; SIZE]).unwrap();
        let cfg = Cfg { home: home.clone(), version: "0".into(), commit: "c".into(), listen: "127.0.0.1:1".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, std::sync::Arc::new(presenter::Canned { reply: serde_json::json!({"remoteReady":false,"cmds":[],"session":{}}) })).await.unwrap();
        let (reg, _routes) = crate::net::start::open(&home, "127.0.0.1", 1).unwrap();
        let (login, authority) = ("person@example.com", "web.example.ts.net:8443");
        let (req, pair) = reg.browser_request(login, "Browser").unwrap();
        assert!(reg.browser_decide(req["id"].as_str().unwrap(), true));
        let cookie = reg.browser_wait(login, &pair).await.unwrap().unwrap();
        let open = |head: String| { let (hub, cookie) = (hub.clone(), cookie.clone()); async move {
            let (mut a, b) = tokio::io::duplex(1 << 16);
            let t = tokio::spawn(async move { let _ = serve(hub, b, authority).await; });
            a.write_all(format!("{head} HTTP/1.1\r\nHost: {authority}\r\nOrigin: https://{authority}\r\nTailscale-User-Login: {login}\r\nCookie: __Host-bp_web={cookie}\r\n").as_bytes()).await.unwrap();
            (a, t) } };
        let (mut down, down_end) = open("GET /files/get?thread=t1&path=big.bin".into()).await;
        down.write_all(b"\r\n").await.unwrap();
        let mut first = [0u8; 12]; down.read_exact(&mut first).await.unwrap(); assert_eq!(&first, b"HTTP/1.1 200");
        let (mut up, up_end) = open("POST /attach?thread=t1&key=k1&name=a.bin".into()).await;
        up.write_all(format!("Content-Length: {}\r\n\r\n", 100_000).as_bytes()).await.unwrap(); up.write_all(&[1u8; 40_000]).await.unwrap();
        let stored = || std::fs::read_dir(crate::files::attach::dir(&home, "t1")).map_or(0, |d| d.count());
        for _ in 0..200 { if stored() == 1 { break } tokio::time::sleep(Duration::from_millis(20)).await } assert_eq!(stored(), 1, "the upload is under way");
        hub.commit(&serde_json::json!({"$":"SettingSet","key":"web.enabled","value":"0","at":4})).await.unwrap();
        // both end by themselves: the one waits for the browser to read, the other for it to send
        tokio::time::timeout(Duration::from_secs(5), async { down_end.await.unwrap(); up_end.await.unwrap() }).await.expect("a request under way went on after web access was turned off");
        let mut rest = vec![]; let _ = down.read_to_end(&mut rest).await; assert!(rest.len() < SIZE / 2, "the rest of the file was not sent: {}", rest.len());
        let mut said = vec![]; let _ = up.read_to_end(&mut said).await; assert!(!String::from_utf8_lossy(&said).contains("200 OK")); assert_eq!(stored(), 0, "nothing of the upload is kept");
        // and a new request finds nothing
        let (mut new, _t) = open("GET /files/get?thread=t1&path=big.bin".into()).await; new.write_all(b"\r\n").await.unwrap();
        let mut out = vec![]; new.read_to_end(&mut out).await.unwrap(); assert!(out.starts_with(b"HTTP/1.1 404"), "{}", String::from_utf8_lossy(&out));
    }

    #[tokio::test]
    async fn file_routes_answer_a_paired_browser_only() {
        use crate::{hub::{Cfg, Hub}, presenter};
        let top = crate::plat::tmp::canonical("ingress-files"); let (home, proj) = (top.join("home"), top.join("proj"));
        std::fs::create_dir_all(proj.join("mfg")).unwrap(); std::fs::create_dir_all(home.join("far-files/L")).unwrap();
        std::fs::write(home.join("token"), "roottoken").unwrap();
        std::fs::write(home.join("events.jsonl"), format!("{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"p\",\"root\":{:?},\"at\":1}}\n{{\"$\":\"SettingSet\",\"key\":\"web.enabled\",\"value\":\"1\",\"at\":1}}\n", proj.to_string_lossy())).unwrap();
        std::fs::write(proj.join("mfg/bom.csv"), b"a,b\n").unwrap(); std::fs::write(proj.join("page.html"), b"<script>x</script>").unwrap();
        std::fs::write(home.join("far-files/L/x.zip"), b"far").unwrap();
        let cfg = Cfg { home: home.clone(), version: "0".into(), commit: "c".into(), listen: "127.0.0.1:1".into(), os: "linux".into(), arch: "x64".into() };
        let hub = Hub::start(cfg, std::sync::Arc::new(presenter::Canned { reply: serde_json::json!({"remoteReady":false,"cmds":[],"session":{}}) })).await.unwrap();
        let (reg, _routes) = crate::net::start::open(&home, "127.0.0.1", 1).unwrap();
        let login = "person@example.com";
        let (req, pair) = reg.browser_request(login, "Browser").unwrap();
        assert!(reg.browser_decide(req["id"].as_str().unwrap(), true));
        let cookie = reg.browser_wait(login, &pair).await.unwrap().unwrap();
        let authority = "web.example.ts.net:8443";
        let ask = |target: String, extra: String| { let hub = hub.clone(); async move {
            let (mut a, b) = tokio::io::duplex(1 << 20);
            let t = tokio::spawn(async move { serve(hub, b, authority).await });
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            a.write_all(format!("GET {target} HTTP/1.1\r\nHost: {authority}\r\nTailscale-User-Login: {login}\r\n{extra}\r\n").as_bytes()).await.unwrap();
            let mut out = vec![]; a.read_to_end(&mut out).await.unwrap(); let _ = t.await;
            let i = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(out.len());
            (String::from_utf8_lossy(&out[..i]).into_owned(), out[(i + 4).min(out.len())..].to_vec()) } };
        let c = format!("Cookie: __Host-bp_web={cookie}\r\n");
        let enc = |p: &std::path::Path| p.to_string_lossy().replace('/', "%2F");
        let bom = format!("/file?path={}", enc(&proj.join("mfg/bom.csv")));
        assert!(ask(bom.clone(), String::new()).await.0.starts_with("HTTP/1.1 401"), "unpaired");
        let head = |target: String, extra: String| { let hub = hub.clone(); async move {
            let (mut a, b) = tokio::io::duplex(1 << 20);
            let t = tokio::spawn(async move { serve(hub, b, authority).await });
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            // (the ingress asks every method but GET for its one exact Origin)
            a.write_all(format!("HEAD {target} HTTP/1.1\r\nHost: {authority}\r\nOrigin: https://{authority}\r\nTailscale-User-Login: {login}\r\n{extra}\r\n").as_bytes()).await.unwrap();
            let mut out = vec![]; a.read_to_end(&mut out).await.unwrap(); let _ = t.await; String::from_utf8_lossy(&out).into_owned() } };
        let missing = format!("/file?path={}", enc(&proj.join("none.csv")));
        let (h1, h2) = (head(bom.clone(), String::new()).await, head(missing.clone(), String::new()).await);
        assert!(h1.contains("sandbox") && h1.contains("Cross-Origin-Resource-Policy: same-origin") && h1.contains("Referrer-Policy: no-referrer") && h1.contains("nosniff"), "the unpaired 401 carries the file routes' guards: {h1}");
        assert!(h1.starts_with("HTTP/1.1 401") && h1.contains("unpaired") && h1 == h2, "HEAD unpaired: 401 alike for a file that is there and one that is not: {h1}");
        let h = head(bom.clone(), format!("Cookie: __Host-bp_web={cookie}\r\n")).await;
        assert!(h.starts_with("HTTP/1.1 200") && h.contains("Content-Length: 4") && h.ends_with("\r\n\r\n"), "HEAD paired: the headers, no body: {h}");
        let (h, b) = ask(bom.clone(), c.clone()).await;
        assert!(h.starts_with("HTTP/1.1 200") && b == b"a,b\n", "{h}");
        for need in ["Cache-Control: private, no-store", "sandbox", "Cross-Origin-Resource-Policy: same-origin", "Referrer-Policy: no-referrer", "nosniff"] { assert!(h.contains(need), "{need}: {h}") }
        let (h, _) = ask(format!("/file?path={}&inline=1", enc(&proj.join("page.html"))), c.clone()).await;
        assert!(h.contains("Content-Disposition: attachment") && h.contains("application/octet-stream"), "html is never inline at our origin: {h}");
        assert!(ask(format!("/file?path={}", enc(&home.join("far-files/L/x.zip"))), c.clone()).await.0.starts_with("HTTP/1.1 403"), "not the far copies for a browser");
        assert!(ask(format!("/files/get?thread=project-home-p1&path=mfg%2Fbom.csv"), c.clone()).await.0.starts_with("HTTP/1.1 200"));
        let made = crate::files::share::create(&hub, "t1", &serde_json::json!({"path": proj.join("mfg/bom.csv").to_string_lossy()})).await.unwrap();
        let link = made["link"].as_str().unwrap().to_string();
        assert!(ask(link.clone(), String::new()).await.0.starts_with("HTTP/1.1 401"), "a share's token is no credential on the browser ingress");
        let (h, _) = ask(link.clone(), c.clone()).await; assert!(h.starts_with("HTTP/1.1 200") && h.contains("no-store"), "{h}");
        std::fs::write(proj.join(".env"), b"K=1").unwrap();
        assert!(ask("/files/get?thread=project-home-p1&path=.env".into(), c.clone()).await.0.starts_with("HTTP/1.1 403"), "the Files tab's download keeps the secret rule");
        // taken back: the next part of a download is refused as well
        let part = format!("{c}Range: bytes=2-3\r\n");
        let (h, b) = ask(link.clone(), part.clone()).await; assert!(h.starts_with("HTTP/1.1 206") && b == b"b\n", "{h}");
        crate::files::share::sweep(&hub, made["id"].as_str()).await.unwrap();
        let (h, b) = ask(link.clone(), part.clone()).await; assert!(h.starts_with("HTTP/1.1 404") && String::from_utf8_lossy(&b).contains("this link has ended"), "{h}");
        // run out: the same, before any sweep
        let short = crate::files::share::create(&hub, "t1", &serde_json::json!({"path": proj.join("mfg/bom.csv").to_string_lossy()})).await.unwrap();
        let short_link = short["link"].as_str().unwrap().to_string();
        assert!(ask(short_link.clone(), part.clone()).await.0.starts_with("HTTP/1.1 206"));
        crate::files::share::end_for_test(&home, short["id"].as_str().unwrap());
        let (h, b) = ask(short_link, part).await; assert!(h.starts_with("HTTP/1.1 404") && String::from_utf8_lossy(&b).contains("this link has ended"), "{h}");
        // a share a native client may open, of a file the browser may not reach: the browser gets the intersection
        let far = crate::files::share::create(&hub, "t1", &serde_json::json!({"path": home.join("far-files/L/x.zip").to_string_lossy()})).await.unwrap();
        assert!(ask(far["link"].as_str().unwrap().to_string(), c.clone()).await.0.starts_with("HTTP/1.1 403"), "a share opens to a browser only within the browser's roots");
        // /blob/<sha256>: unpaired -> 401; paired -> 200 with ETag + immutable private cache + hardened sandbox CSP; If-None-Match -> 304
        hub.register_http(std::sync::Arc::new(crate::files::blob::BlobHttp));
        hub.register_http(std::sync::Arc::new(crate::files::webimg::WebImg));
        let sha = crate::files::blob::register_bytes(&home, proj.join("mfg/bom.csv"), "text/csv", b"a,b\n");
        let blob_route = format!("/blob/{sha}");
        let (uh_blob, _) = ask(blob_route.clone(), String::new()).await;
        assert!(uh_blob.starts_with("HTTP/1.1 401"), "unpaired /blob must be 401: {uh_blob}");
        for need in ["sandbox", "Referrer-Policy: no-referrer", "X-Content-Type-Options: nosniff", "Cross-Origin-Resource-Policy: same-origin"] {
            assert!(uh_blob.contains(need), "unpaired /blob missing {need}: {uh_blob}");
        }
        assert!(!uh_blob.contains("script-src 'self'"), "unpaired /blob must not carry app CSP: {uh_blob}");
        let (bh, bb) = ask(blob_route.clone(), c.clone()).await;
        assert!(bh.starts_with("HTTP/1.1 200") && bb == b"a,b\n", "paired /blob: {bh}");
        assert!(bh.contains("Cache-Control: private, max-age=31536000, immutable"), "immutable private cache: {bh}");
        assert!(!bh.contains("Cache-Control: public"), "never public cache: {bh}");
        assert!(bh.contains("Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; sandbox"), "sandbox CSP: {bh}");
        assert!(!bh.contains("script-src 'self'"), "blob must not carry app CSP: {bh}");
        assert!(bh.contains("Referrer-Policy: no-referrer"), "referrer policy: {bh}");
        assert!(bh.contains("X-Content-Type-Options: nosniff"), "nosniff: {bh}");
        assert!(bh.contains("Cross-Origin-Resource-Policy: same-origin"), "corp header: {bh}");
        let blob_etag = bh.lines().find_map(|l| l.strip_prefix("ETag: ").map(str::trim).map(str::to_string)).expect("ETag on /blob");
        let (bh304, bb304) = ask(blob_route.clone(), format!("{c}If-None-Match: {blob_etag}\r\n")).await;
        assert!(bh304.starts_with("HTTP/1.1 304") && bb304.is_empty(), "304 on /blob: {bh304}");
        assert!(!bh304.to_ascii_lowercase().contains("content-length:"), "304 must omit Content-Length: {bh304}");
        assert!(bh304.contains("Cache-Control: private, max-age=31536000, immutable"), "304 private immutable: {bh304}");
        assert!(bh304.contains("Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; sandbox"), "304 sandbox CSP: {bh304}");
        assert!(bh304.contains("Referrer-Policy: no-referrer"), "304 referrer policy: {bh304}");
        assert!(bh304.contains("X-Content-Type-Options: nosniff"), "304 nosniff: {bh304}");
        let head_blob = head(blob_route.clone(), c.clone()).await;
        for bad_hdr in [
            ask("/blob/not-a-hash".into(), c.clone()).await.0,
            head_blob.clone(),
        ] {
            assert!(bad_hdr.starts_with("HTTP/1.1 404"), "bad/HEAD /blob must be 404: {bad_hdr}");
            assert!(bad_hdr.contains("sandbox") && bad_hdr.contains("Referrer-Policy: no-referrer") && bad_hdr.contains("X-Content-Type-Options: nosniff"), "{bad_hdr}");
            assert!(!bad_hdr.contains("script-src 'self'"), "404 /blob must not carry app CSP: {bad_hdr}");
        }
        assert!(head_blob.ends_with("\r\n\r\n"), "HEAD /blob must be bodyless: {head_blob}");
        let unauth_files_get = ask("/files/get?thread=project-home-p1&path=mfg%2Fbom.csv".into(), String::new()).await.0;
        assert!(unauth_files_get.starts_with("HTTP/1.1 401"), "{unauth_files_get}");
        for need in ["sandbox", "Referrer-Policy: no-referrer", "X-Content-Type-Options: nosniff", "Cross-Origin-Resource-Policy: same-origin"] {
            assert!(unauth_files_get.contains(need), "unpaired /files/get missing {need}: {unauth_files_get}");
        }
        assert!(!unauth_files_get.contains("script-src 'self'"), "unpaired /files/get must not carry app CSP: {unauth_files_get}");

        let svg_bytes = b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>";
        let svg_path = proj.join("mfg/evil.svg");
        std::fs::write(&svg_path, svg_bytes).unwrap();
        // README badges: an img can decode the SVG, direct navigation still downloads it.
        let (h, b) = ask("/files/get?thread=project-home-p1&path=mfg%2Fevil.svg&inline=1".into(), c.clone()).await;
        assert!(h.contains("image/svg+xml") && h.contains("Content-Disposition: attachment") && h.contains("sandbox") && b == svg_bytes, "{h}");
        let remote = "/webimg?url=https%3A%2F%2Flocalhost%2Fbadge.svg";
        assert!(ask(remote.into(), String::new()).await.0.starts_with("HTTP/1.1 401"));
        let (h, _) = ask(remote.into(), c.clone()).await;
        assert!(h.starts_with("HTTP/1.1 400") && h.contains("sandbox"), "the paired browser uses the document image handler's URL checks: {h}");
        let svg_sha = crate::files::blob::register_bytes(&home, svg_path, "image/svg+xml", svg_bytes);
        let (svg_h, svg_b) = ask(format!("/blob/{svg_sha}"), c.clone()).await;
        assert!(svg_h.starts_with("HTTP/1.1 200") && svg_b == svg_bytes, "paired svg /blob: {svg_h}");
        assert!(svg_h.contains("Cache-Control: private, max-age=31536000, immutable"), "{svg_h}");
        assert!(svg_h.contains("Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; sandbox"), "{svg_h}");
        assert!(!svg_h.contains("script-src 'self'"), "{svg_h}");
        assert!(svg_h.contains("Referrer-Policy: no-referrer"), "{svg_h}");
        assert!(svg_h.contains("X-Content-Type-Options: nosniff"), "{svg_h}");
        assert!(svg_h.contains("Content-Disposition: attachment"), "{svg_h}");

        let tag = ask(bom.clone(), c.clone()).await.0.lines().find_map(|l| l.strip_prefix("ETag: ").map(str::to_string)).unwrap();
        let device = reg.list()["devices"].as_array().unwrap().iter().find(|d| d["kind"] == "browser").unwrap()["id"].as_str().unwrap().to_string();
        assert_eq!(reg.revoke(&device)["ok"], true);
        for extra in [String::new(), format!("If-None-Match: {tag}\r\n"), format!("Range: bytes=1-\r\nIf-Range: {tag}\r\n")] {
            assert!(ask(bom.clone(), format!("{c}{extra}")).await.0.starts_with("HTTP/1.1 401"), "a revoked browser: {extra:?}");
        }
        drop(hub);
    }

    #[test]
    fn unix_proxy_requires_each_forwarded_field_once() {
        let authority = "bp.example.test:8443";
        let request = Req::new("POST", "/", vec![("Host".into(), "localhost".into()),
            ("X-Forwarded-Host".into(), authority.into()), ("X-Forwarded-Proto".into(), "https".into())]);
        for i in 0..3 {
            let mut duplicate = request.clone();
            duplicate.headers.push(request.headers[i].clone());
            assert!(!normalize_unix_authority(&mut duplicate, authority));
            let mut wrong = request.clone();
            wrong.headers[i].1 = "other".into();
            assert!(!normalize_unix_authority(&mut wrong, authority));
        }
        let mut req = request;
        assert!(normalize_unix_authority(&mut req, authority));
        let ingress = BrowserIngress { authority, verified_login: "person@example.com" };
        assert!(!ingress.accepts(&req, false));
        req.headers.push(("Origin".into(), format!("https://{authority}")));
        assert!(ingress.accepts(&req, false));
    }

    #[test]
    fn csrf_sensitive_operations_require_one_exact_https_origin() {
        let ingress = BrowserIngress { authority: "web.example.test:8443", verified_login: "person@example.com" };
        for (method, upgrade) in [("POST", false), ("GET", true)] {
            let mut request = Req::new(method, "/", vec![("Host".into(), ingress.authority.into())]);
            assert!(!ingress.accepts(&request, upgrade));
            for origin in ["http://web.example.test:8443", "https://web.example.test", "null"] {
                request.headers.truncate(1);
                request.headers.push(("Origin".into(), origin.into()));
                assert!(!ingress.accepts(&request, upgrade));
            }
            request.headers.truncate(1);
            request.headers.push(("Origin".into(), "https://web.example.test:8443".into()));
            assert!(ingress.accepts(&request, upgrade));
            request.headers.push(request.headers[1].clone());
            assert!(!ingress.accepts(&request, upgrade));
        }
    }

    #[test]
    fn loopback_proxy_normalizes_authority_and_rejects_mismatch() {
        let authority = "bp.example.ts.net:8443";
        for host in ["127.0.0.1:49231", "localhost:49231", authority] {
            let mut req = Req::new(
                "GET",
                "/",
                vec![
                    ("Host".into(), host.into()),
                    ("X-Forwarded-Host".into(), authority.into()),
                    ("X-Forwarded-Proto".into(), "https".into()),
                ],
            );
            assert!(normalize_proxy_authority(&mut req, authority, ProxyMode::Loopback(49231)), "{host}");
            assert_eq!(single_header(&req, "host"), Some(authority));
        }
        for bad_host in ["127.0.0.1:9999", "evil.example.com", "localhost"] {
            let mut req = Req::new(
                "GET",
                "/",
                vec![
                    ("Host".into(), bad_host.into()),
                    ("X-Forwarded-Host".into(), authority.into()),
                    ("X-Forwarded-Proto".into(), "https".into()),
                ],
            );
            assert!(!normalize_proxy_authority(&mut req, authority, ProxyMode::Loopback(49231)), "{bad_host}");
        }
    }

    #[tokio::test]
    async fn loopback_proxy_verifies_setup_probe_and_enforces_pairing_and_funnel_rejection() {
        use serde_json::json;
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = crate::plat::tmp::dir("webingress-loopback");
        std::fs::write(dir.join("token"), "tok").unwrap();
        std::fs::write(
            dir.join("events.jsonl"),
            "{\"$\":\"SettingSet\",\"key\":\"web.enabled\",\"value\":\"1\",\"at\":1700000040}\n",
        )
        .unwrap();
        let cfg = crate::hub::Cfg {
            home: dir.to_path_buf(),
            version: "0.16.4".into(),
            commit: "test".into(),
            listen: "127.0.0.1:0".into(),
            os: "windows".into(),
            arch: "x64".into(),
        };
        let hub = crate::hub::Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) }))
            .await
            .unwrap();
        let (reg, _routes) = crate::net::start::open(&hub.cfg.home, "127.0.0.1", 0).unwrap();
        let authority = "bp.example.ts.net:8443";
        let backend_port = 49231u16;

        let send_loopback = |raw_req: String| {
            let hub = hub.clone();
            async move {
                let (mut client, server) = tokio::io::duplex(16 * 1024);
                let srv = tokio::spawn(async move { serve_loopback(hub, server, authority, backend_port).await });
                client.write_all(raw_req.as_bytes()).await.unwrap();
                let mut resp = Vec::new();
                client.read_to_end(&mut resp).await.unwrap();
                let _ = srv.await;
                String::from_utf8_lossy(&resp).into_owned()
            }
        };

        // Direct mode must not answer setup probe
        let probe = super::super::webprobe::Probe::start(&hub.cfg.home, authority);
        let nonce = probe.header().trim_start_matches("X-Backplane-Setup: ").trim().to_owned();
        let (mut client, server) = tokio::io::duplex(8 * 1024);
        let h2 = hub.clone();
        let srv = tokio::spawn(async move { serve(h2, server, authority).await });
        client
            .write_all(
                format!(
                    "GET /auth/web/setup HTTP/1.1\r\nHost: {authority}\r\nX-Backplane-Setup: {nonce}\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut direct_resp = Vec::new();
        client.read_to_end(&mut direct_resp).await.unwrap();
        let _ = srv.await;
        assert!(String::from_utf8_lossy(&direct_resp).starts_with("HTTP/1.1 404 "));
        assert!(!probe.consumed());

        // Funnel header on setup probe must be rejected and must not consume nonce
        let funnel_resp = send_loopback(format!(
            "GET /auth/web/setup HTTP/1.1\r\nHost: 127.0.0.1:{backend_port}\r\n\
             X-Forwarded-Host: {authority}\r\nX-Forwarded-Proto: https\r\n\
             Tailscale-Funnel-Request: true\r\nX-Backplane-Setup: {nonce}\r\n\r\n"
        ))
        .await;
        assert!(funnel_resp.starts_with("HTTP/1.1 404 "), "{funnel_resp}");
        assert!(!probe.consumed());

        // Valid loopback setup probe passes once, then fails on replay
        let ok_resp = send_loopback(format!(
            "GET /auth/web/setup HTTP/1.1\r\nHost: 127.0.0.1:{backend_port}\r\n\
             X-Forwarded-Host: {authority}\r\nX-Forwarded-Proto: https\r\n\
             X-Backplane-Setup: {nonce}\r\n\r\n"
        ))
        .await;
        assert!(ok_resp.starts_with("HTTP/1.1 204 "), "{ok_resp}");
        assert!(probe.consumed());
        let replay_resp = send_loopback(format!(
            "GET /auth/web/setup HTTP/1.1\r\nHost: 127.0.0.1:{backend_port}\r\n\
             X-Forwarded-Host: {authority}\r\nX-Forwarded-Proto: https\r\n\
             X-Backplane-Setup: {nonce}\r\n\r\n"
        ))
        .await;
        assert!(replay_resp.starts_with("HTTP/1.1 404 "), "{replay_resp}");

        // Funnel header on regular route is rejected with 401
        let regular_funnel = send_loopback(format!(
            "GET /auth/web/info HTTP/1.1\r\nHost: 127.0.0.1:{backend_port}\r\n\
             X-Forwarded-Host: {authority}\r\nX-Forwarded-Proto: https\r\n\
             Tailscale-User-Login: person@example.com\r\nTailscale-Funnel-Request: 1\r\n\r\n"
        ))
        .await;
        assert!(regular_funnel.starts_with("HTTP/1.1 401 "), "{regular_funnel}");

        // Unpaired /assets/app.js is 401; paired succeeds
        let unpaired = send_loopback(format!(
            "GET /assets/app.js HTTP/1.1\r\nHost: 127.0.0.1:{backend_port}\r\n\
             X-Forwarded-Host: {authority}\r\nX-Forwarded-Proto: https\r\n\
             Tailscale-User-Login: person@example.com\r\n\r\n"
        ))
        .await;
        assert!(unpaired.starts_with("HTTP/1.1 401 "), "{unpaired}");

        let (req_json, poll_cookie) = reg.browser_request("person@example.com", "Win Browser").unwrap();
        assert!(reg.browser_decide(req_json["id"].as_str().unwrap(), true));
        let session_cookie = reg.browser_wait("person@example.com", &poll_cookie).await.unwrap().unwrap();
        let paired = send_loopback(format!(
            "GET /assets/app.js HTTP/1.1\r\nHost: 127.0.0.1:{backend_port}\r\n\
             X-Forwarded-Host: {authority}\r\nX-Forwarded-Proto: https\r\n\
             Tailscale-User-Login: person@example.com\r\nCookie: __Host-bp_web={session_cookie}\r\n\r\n"
        ))
        .await;
        assert!(paired.starts_with("HTTP/1.1 200 "), "{paired}");

        // SolidCraft Web routes: unpaired is 401, paired when absent is 404, paired when present is 200, CSP allows frame-src 'self'
        assert!(SECURITY_HEADERS.contains("frame-src 'self'"));
        let sc_unpaired = send_loopback(format!(
            "GET /solidcraft-web/ HTTP/1.1\r\nHost: 127.0.0.1:{backend_port}\r\n\
             X-Forwarded-Host: {authority}\r\nX-Forwarded-Proto: https\r\n\
             Tailscale-User-Login: person@example.com\r\n\r\n"
        ))
        .await;
        assert!(sc_unpaired.starts_with("HTTP/1.1 401 "), "{sc_unpaired}");
        let sc_absent = send_loopback(format!(
            "GET /solidcraft-web/ HTTP/1.1\r\nHost: 127.0.0.1:{backend_port}\r\n\
             X-Forwarded-Host: {authority}\r\nX-Forwarded-Proto: https\r\n\
             Tailscale-User-Login: person@example.com\r\nCookie: __Host-bp_web={session_cookie}\r\n\r\n"
        ))
        .await;
        assert!(sc_absent.starts_with("HTTP/1.1 404 "), "{sc_absent}");
        let sc_dir = crate::solidcraft::web::web_parent(&hub.cfg.home).join(crate::solidcraft::web::WEB_PIN.version);
        std::fs::create_dir_all(&sc_dir).unwrap();
        std::fs::write(sc_dir.join("index.html"), "<html></html>").unwrap();
        std::fs::write(sc_dir.join("solidcraft-web-test.js"), "export default async function(){}").unwrap();
        std::fs::write(sc_dir.join("solidcraft-web-test_bg.wasm"), b"\x00asm\x01\x00\x00\x00").unwrap();
        let sc_present = send_loopback(format!(
            "GET /solidcraft-web/ HTTP/1.1\r\nHost: 127.0.0.1:{backend_port}\r\n\
             X-Forwarded-Host: {authority}\r\nX-Forwarded-Proto: https\r\n\
             Tailscale-User-Login: person@example.com\r\nCookie: __Host-bp_web={session_cookie}\r\n\r\n"
        ))
        .await;
        assert!(sc_present.starts_with("HTTP/1.1 200 "), "{sc_present}");
    }

    #[tokio::test]
    async fn solidcraft_web_routes_enforce_auth_csp_gzip_worker_and_save() {
        use serde_json::json;
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let top = crate::plat::tmp::canonical("webingress-sc-web");
        let (home, proj) = (top.join("home"), top.join("proj"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(proj.join("mech")).unwrap();
        std::fs::write(proj.join("mech/part.sc"), b"initial-sc-data").unwrap();
        std::fs::write(home.join("token"), "tok").unwrap();
        std::fs::write(
            home.join("events.jsonl"),
            format!(
                "{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"P\",\"root\":{:?},\"at\":1}}\n\
                 {{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"T\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"claude\",\"model\":\"\",\"at\":2}}\n\
                 {{\"$\":\"SettingSet\",\"key\":\"web.enabled\",\"value\":\"1\",\"at\":3}}\n",
                proj.to_string_lossy()
            ),
        )
        .unwrap();

        let cfg = crate::hub::Cfg {
            home: home.clone(),
            version: "0.16.4".into(),
            commit: "test".into(),
            listen: "127.0.0.1:0".into(),
            os: "linux".into(),
            arch: "x64".into(),
        };
        let hub = crate::hub::Hub::start(cfg, Arc::new(crate::presenter::Canned { reply: json!({}) }))
            .await
            .unwrap();
        let (reg, _routes) = crate::net::start::open(&hub.cfg.home, "127.0.0.1", 0).unwrap();
        let (req_json, poll_cookie) = reg.browser_request("person@example.com", "Test Browser").unwrap();
        assert!(reg.browser_decide(req_json["id"].as_str().unwrap(), true));
        let session_cookie = reg.browser_wait("person@example.com", &poll_cookie).await.unwrap().unwrap();
        let authority = "desktop.example.test:8444";

        let worker_hash = "c0683560cb48ff374ffb63ed8fd299e9f564acf5659db19c2c5edc9469457cc0";
        let sc_dir = crate::solidcraft::web::web_parent(&hub.cfg.home).join(crate::solidcraft::web::WEB_PIN.version);
        let worker_dir = sc_dir.join("workers").join(worker_hash);
        std::fs::create_dir_all(&worker_dir).unwrap();
        std::fs::write(sc_dir.join("index.html"), "<html></html>").unwrap();
        std::fs::write(sc_dir.join("solidcraft-web-test.js"), "export default async function(){}").unwrap();
        std::fs::write(sc_dir.join("solidcraft-web-test_bg.wasm"), b"\x00asm\x01\x00\x00\x00").unwrap();
        std::fs::write(worker_dir.join("solidcraft-compute-worker_loader.js"), "import init from './solidcraft-compute-worker.js';await init();").unwrap();
        std::fs::write(worker_dir.join("solidcraft-compute-worker.js"), "export default async function(){}").unwrap();
        std::fs::write(worker_dir.join("solidcraft-compute-worker_bg.wasm"), b"\x00asm\x01\x00\x00\x00").unwrap();

        let send_bytes = |raw: Vec<u8>| {
            let hub = hub.clone();
            async move {
                let (mut client, server) = tokio::io::duplex(64 * 1024);
                let srv = tokio::spawn(async move { serve(hub, server, authority).await });
                client.write_all(&raw).await.unwrap();
                let mut resp = Vec::new();
                client.read_to_end(&mut resp).await.unwrap();
                let _ = srv.await;
                resp
            }
        };
        let split_resp = |resp: Vec<u8>| -> (String, Vec<u8>) {
            let idx = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(resp.len());
            (
                String::from_utf8_lossy(&resp[..idx]).into_owned(),
                resp[(idx + 4).min(resp.len())..].to_vec(),
            )
        };

        // 1. Unpaired requests are 401
        for raw in [
            format!("GET /solidcraft-web/ HTTP/1.1\r\nHost: {authority}\r\nTailscale-User-Login: person@example.com\r\n\r\n"),
            format!("GET /solidcraft-web/bp-boot.js HTTP/1.1\r\nHost: {authority}\r\nTailscale-User-Login: person@example.com\r\n\r\n"),
            format!("POST /solidcraft-web/save?thread=t1&path=mech%2Fpart.sc HTTP/1.1\r\nHost: {authority}\r\nOrigin: https://{authority}\r\nTailscale-User-Login: person@example.com\r\nContent-Length: 3\r\n\r\nabc"),
        ] {
            let (head, _) = split_resp(send_bytes(raw.into_bytes()).await);
            assert!(head.starts_with("HTTP/1.1 401 "), "{head}");
        }

        // 2. Paired GET /solidcraft-web/ serves self-hosted shell with CSP, worker meta, and bp-boot.js
        let (idx_head, idx_body) = split_resp(
            send_bytes(
                format!(
                    "GET /solidcraft-web/?thread=t1&path=mech%2Fpart.sc HTTP/1.1\r\nHost: {authority}\r\n\
                     Tailscale-User-Login: person@example.com\r\nCookie: __Host-bp_web={session_cookie}\r\n\r\n"
                )
                .into_bytes(),
            )
            .await,
        );
        assert!(idx_head.starts_with("HTTP/1.1 200 "), "{idx_head}");
        for expected in [
            "'wasm-unsafe-eval'",
            "worker-src 'self' blob:",
            "connect-src 'self' blob: data:",
            "frame-ancestors 'self'",
        ] {
            assert!(idx_head.contains(expected), "missing CSP token {expected}: {idx_head}");
        }
        let idx_str = String::from_utf8_lossy(&idx_body);
        assert!(idx_str.contains("./bp-boot.js"), "{idx_str}");
        assert!(
            idx_str.contains(&format!("<meta name=\"solidcraft-compute-worker\" content=\"./workers/{worker_hash}/solidcraft-compute-worker_loader.js\">")),
            "{idx_str}"
        );

        // 3. Paired GET /solidcraft-web/bp-boot.js returns JS MIME
        let (boot_head, boot_body) = split_resp(
            send_bytes(
                format!(
                    "GET /solidcraft-web/bp-boot.js HTTP/1.1\r\nHost: {authority}\r\n\
                     Tailscale-User-Login: person@example.com\r\nCookie: __Host-bp_web={session_cookie}\r\n\r\n"
                )
                .into_bytes(),
            )
            .await,
        );
        assert!(boot_head.starts_with("HTTP/1.1 200 ") && boot_head.contains("application/javascript"), "{boot_head}");
        assert!(String::from_utf8_lossy(&boot_body).contains("solidcraft-web-test_bg.wasm"));

        // 4. Paired GET .wasm with Accept-Encoding: gzip returns valid gzipped WASM + X-Uncompressed-Length
        let (wasm_head, wasm_body) = split_resp(
            send_bytes(
                format!(
                    "GET /solidcraft-web/solidcraft-web-test_bg.wasm HTTP/1.1\r\nHost: {authority}\r\n\
                     Accept-Encoding: gzip, br\r\nTailscale-User-Login: person@example.com\r\n\
                     Cookie: __Host-bp_web={session_cookie}\r\n\r\n"
                )
                .into_bytes(),
            )
            .await,
        );
        assert!(wasm_head.starts_with("HTTP/1.1 200 "), "{wasm_head}");
        assert!(wasm_head.contains("Content-Type: application/wasm"), "{wasm_head}");
        assert!(wasm_head.contains("Content-Encoding: gzip\r\n"), "{wasm_head}");
        assert!(wasm_head.contains("X-Uncompressed-Length: 8\r\n"), "{wasm_head}");
        let mut dec = flate2::read::GzDecoder::new(&wasm_body[..]);
        let mut plain = Vec::new();
        std::io::Read::read_to_end(&mut dec, &mut plain).unwrap();
        assert_eq!(plain, b"\x00asm\x01\x00\x00\x00");

        // 5. Paired GET worker loader returns 200 JS
        let (wk_head, _) = split_resp(
            send_bytes(
                format!(
                    "GET /solidcraft-web/workers/{worker_hash}/solidcraft-compute-worker_loader.js HTTP/1.1\r\nHost: {authority}\r\n\
                     Tailscale-User-Login: person@example.com\r\nCookie: __Host-bp_web={session_cookie}\r\n\r\n"
                )
                .into_bytes(),
            )
            .await,
        );
        assert!(wk_head.starts_with("HTTP/1.1 200 ") && wk_head.contains("application/javascript"), "{wk_head}");

        // 6. Paired GET /files/get loads mech/part.sc
        let (get_head, get_body) = split_resp(
            send_bytes(
                format!(
                    "GET /files/get?thread=t1&path=mech%2Fpart.sc HTTP/1.1\r\nHost: {authority}\r\n\
                     Tailscale-User-Login: person@example.com\r\nCookie: __Host-bp_web={session_cookie}\r\n\r\n"
                )
                .into_bytes(),
            )
            .await,
        );
        assert!(get_head.starts_with("HTTP/1.1 200 "), "{get_head}");
        assert_eq!(get_body, b"initial-sc-data");

        // 7. POST /solidcraft-web/save CSRF Origin enforcement, valid save, and traversal/ext rejection
        let (no_origin_head, _) = split_resp(
            send_bytes(
                format!(
                    "POST /solidcraft-web/save?thread=t1&path=mech%2Fpart.sc HTTP/1.1\r\nHost: {authority}\r\n\
                     Tailscale-User-Login: person@example.com\r\nCookie: __Host-bp_web={session_cookie}\r\nContent-Length: 3\r\n\r\nbad"
                )
                .into_bytes(),
            )
            .await,
        );
        assert!(no_origin_head.starts_with("HTTP/1.1 401 "), "{no_origin_head}");

        let (save_head, save_body) = split_resp(
            send_bytes(
                format!(
                    "POST /solidcraft-web/save?thread=t1&path=mech%2Fpart.sc HTTP/1.1\r\nHost: {authority}\r\n\
                     Origin: https://{authority}\r\nTailscale-User-Login: person@example.com\r\n\
                     Cookie: __Host-bp_web={session_cookie}\r\nContent-Length: 14\r\n\r\nupdated-sc-bin"
                )
                .into_bytes(),
            )
            .await,
        );
        assert!(save_head.starts_with("HTTP/1.1 200 "), "{save_head}");
        let save_json: serde_json::Value = serde_json::from_slice(&save_body).unwrap();
        assert_eq!(save_json["ok"], true);
        assert_eq!(std::fs::read(proj.join("mech/part.sc")).unwrap(), b"updated-sc-bin");

        for bad_path in ["..%2Fescape.sc", "run.sh"] {
            let (bad_head, _) = split_resp(
                send_bytes(
                    format!(
                        "POST /solidcraft-web/save?thread=t1&path={bad_path} HTTP/1.1\r\nHost: {authority}\r\n\
                         Origin: https://{authority}\r\nTailscale-User-Login: person@example.com\r\n\
                         Cookie: __Host-bp_web={session_cookie}\r\nContent-Length: 3\r\n\r\nbad"
                    )
                    .into_bytes(),
                )
                .await,
            );
            assert!(bad_head.starts_with("HTTP/1.1 400 "), "{bad_path}: {bad_head}");
        }

        // 8. Browser revoked while save body is in flight must be rejected with 401 and must not overwrite file
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        let h_rev = hub.clone();
        let srv = tokio::spawn(async move { serve(h_rev, server, authority).await });
        client
            .write_all(
                format!(
                    "POST /solidcraft-web/save?thread=t1&path=mech%2Fpart.sc HTTP/1.1\r\nHost: {authority}\r\n\
                     Origin: https://{authority}\r\nTailscale-User-Login: person@example.com\r\n\
                     Cookie: __Host-bp_web={session_cookie}\r\nContent-Length: 10\r\n\r\nhello"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        // Give serve_request a moment to parse headers and enter read_exact_body, then revoke before sending remaining bytes
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let device_id = reg.list()["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["kind"] == "browser")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(reg.revoke(&device_id)["ok"], true);
        client.write_all(b"world").await.unwrap();
        let mut rev_resp = Vec::new();
        client.read_to_end(&mut rev_resp).await.unwrap();
        let _ = srv.await;
        let (rev_head, _) = split_resp(rev_resp);
        assert!(rev_head.starts_with("HTTP/1.1 401 "), "revoked mid-upload must be 401: {rev_head}");
        assert_eq!(
            std::fs::read(proj.join("mech/part.sc")).unwrap(),
            b"updated-sc-bin",
            "revoked mid-upload must not overwrite file"
        );
    }

    #[tokio::test]
    async fn read_exact_body_rejects_lying_content_length_without_full_allocation() {
        use std::time::Duration;
        // Empty stream claiming 24 MiB must fail cleanly on EOF without allocating 24 MiB.
        let mut empty = std::io::Cursor::new(Vec::<u8>::new());
        let err = read_exact_body(&mut empty, Vec::new(), 24 << 20, Duration::from_secs(1))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("truncated"), "{err}");

        // Pre-buffered exact body returns immediately without reading.
        let mut empty2 = std::io::Cursor::new(Vec::<u8>::new());
        let got = read_exact_body(&mut empty2, b"hello".to_vec(), 5, Duration::from_secs(1))
            .await
            .unwrap();
        assert_eq!(got, b"hello");

        // Split buffered + stream body succeeds and stops at exact length.
        let mut rest = std::io::Cursor::new(b"world-extra".to_vec());
        let got = read_exact_body(&mut rest, b"hello-".to_vec(), 11, Duration::from_secs(1))
            .await
            .unwrap();
        assert_eq!(got, b"hello-world");
    }
    #[tokio::test]
    async fn a_body_that_comes_in_pieces_is_told_of_piece_by_piece() {
        use tokio::io::AsyncWriteExt;
        let n = std::sync::atomic::AtomicUsize::new(0); let heard = || { n.fetch_add(1, std::sync::atomic::Ordering::SeqCst); };
        let (mut far, mut near) = tokio::io::duplex(64);
        let read = async { read_exact_body(&mut Heard(&mut near, heard), Vec::new(), 4, std::time::Duration::from_secs(60)).await.unwrap() };
        let write = async { for (i, b) in b"abcd".iter().enumerate() { far.write_all(&[*b]).await.unwrap(); while n.load(std::sync::atomic::Ordering::SeqCst) <= i { tokio::task::yield_now().await } } };
        assert_eq!(tokio::join!(read, write).0, b"abcd");
    }

}

const SECURITY_HEADERS: &str = concat!(
    "Cache-Control: private, no-store\r\n",
    "Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; ",
    "img-src 'self' blob: data:; media-src 'self'; font-src 'self'; worker-src 'self'; connect-src 'self'; ",
    "frame-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'\r\n",
    "X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n",
);

fn json_response(status: &str, body: serde_json::Value, extra: &str) -> Vec<u8> {
    crate::wire::response_for(status, "application/json", &format!("{SECURITY_HEADERS}{extra}"), body.to_string().as_bytes())
}

fn is_blob_path(route: &str) -> bool {
    route == "/blob" || route.starts_with("/blob/")
}

fn is_media_route(route: &str) -> bool {
    is_blob_path(route) || is_protected_asset(route)
}

fn asset_json_response(status: &str, body: serde_json::Value) -> Vec<u8> {
    crate::wire::response_for(
        status,
        "application/json",
        &format!(
            "Cache-Control: private, no-store\r\n{}Cross-Origin-Resource-Policy: same-origin\r\n",
            crate::files::serve::MEDIA_SECURITY_HEADERS
        ),
        body.to_string().as_bytes(),
    )
}

fn cookie_header(name: &str, value: &str, seconds: u32) -> String {
    format!("Set-Cookie: {name}={value}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={seconds}\r\n")
}

fn poll_cookie(req: &Req) -> Option<&str> {
    let mut cookies = single_header(req, "cookie")?.split(';')
        .filter_map(|field| field.trim().strip_prefix("__Host-bp_web_pair="));
    let cookie = cookies.next()?;
    cookies.next().is_none().then_some(cookie)
}

async fn pair_response(hub: &crate::hub::Hub, req: &Req, login: &str) -> Vec<u8> {
    use serde_json::json;
    let Some(registry) = crate::net::start::registry(&hub.cfg.home) else {
        return json_response("503 Service Unavailable", json!({"state":"unavailable"}), "");
    };
    let error = match req.route() {
        "/auth/web/request" => {
            let input = serde_json::from_slice::<serde_json::Value>(&req.body).ok();
            let Some(name) = input.as_ref().and_then(|v| v["name"].as_str()) else {
                return json_response("400 Bad Request", json!({"state":"invalid_request"}), "");
            };
            match registry.browser_request(login, name) {
                Ok((request, cookie)) => return json_response("200 OK", request, &cookie_header("__Host-bp_web_pair", &cookie, 120)),
                Err(error) => error,
            }
        }
        "/auth/web/poll" => {
            match registry.browser_wait(login, poll_cookie(req).unwrap_or("")).await {
                Ok(Some(cookie)) => {
                    if hub.setting("web.enabled").await.as_deref() != Some("1") {
                        return json_response("404 Not Found", json!({"state":"disabled"}), "");
                    }
                    let headers = cookie_header("__Host-bp_web", &cookie, 90 * 86400)
                        + &cookie_header("__Host-bp_web_pair", "", 0);
                    return json_response("200 OK", json!({"state":"approved"}), &headers);
                }
                Ok(None) => return json_response("202 Accepted", json!({"state":"pending"}), ""),
                Err(error) => error,
            }
        }
        "/auth/web/logout" => {
            let Some(device) = crate::auth::browser_device(&registry, req, login) else {
                return json_response("401 Unauthorized", json!({"state":"unpaired"}), "");
            };
            let result = registry.revoke(&device);
            hub.close_clients(&crate::net::routes::revoked("revoke", &result).0);
            if result["ok"] == true {
                return json_response("200 OK", json!({"state":"revoked"}), &cookie_header("__Host-bp_web", "", 0));
            }
            "storage_unavailable"
        }
        _ => return json_response("404 Not Found", json!({}), ""),
    };
    let status = match error {
        "rate_limited" => "429 Too Many Requests",
        "denied" | "expired" | "unknown_request" | "unverified_peer" => "401 Unauthorized",
        _ => "503 Service Unavailable",
    };
    let headers = if req.route() == "/auth/web/poll" && matches!(error, "expired" | "denied" | "unknown_request") {
        cookie_header("__Host-bp_web_pair", "", 0)
    } else {
        String::new()
    };
    json_response(status, json!({"state":error}), &headers)
}

/// A request on a listener with no proxy in front, for the tests.
#[cfg(test)]
pub(crate) async fn serve<S>(hub: std::sync::Arc<crate::hub::Hub>, stream: S, authority: &str)
    -> anyhow::Result<()>
where S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {
    serve_request(hub, stream, authority, ProxyMode::Direct).await
}

/// Called only after the transport authenticates the Unix peer.
#[cfg(unix)]
pub(crate) async fn serve_unix(hub: std::sync::Arc<crate::hub::Hub>, stream: tokio::net::UnixStream, authority: &str) -> anyhow::Result<()> {
    serve_request(hub, stream, authority, ProxyMode::Unix).await
}

/// Called only after the transport verifies the loopback proxy peer.
pub(crate) async fn serve_loopback<S>(
    hub: std::sync::Arc<crate::hub::Hub>,
    stream: S,
    authority: &str,
    backend_port: u16,
) -> anyhow::Result<()>
where S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {
    serve_request(hub, stream, authority, ProxyMode::Loopback(backend_port)).await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProxyMode {
    Direct,
    #[cfg_attr(not(unix), allow(dead_code))]
    Unix,
    Loopback(u16),
}

fn starts_with_ignore_ascii_case(haystack: &str, prefix: &str) -> bool {
    haystack.len() >= prefix.len()
        && haystack.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

fn is_svg_content_type(ctype: &str) -> bool {
    ctype
        .split(';')
        .next()
        .is_some_and(|media| media.trim().eq_ignore_ascii_case("image/svg+xml"))
}

fn is_loopback_host(host: &str, port: u16) -> bool {
    let Some(rest) = host.strip_prefix("127.0.0.1:").or_else(|| host.strip_prefix("localhost:")) else {
        return false;
    };
    !rest.is_empty()
        && (rest.len() == 1 || !rest.starts_with('0'))
        && rest.bytes().all(|b| b.is_ascii_digit())
        && rest.parse::<u16>().ok() == Some(port)
}

/// A reader that tells of each arrival.
struct Heard<'a, R, F>(&'a mut R, F);
impl<R: tokio::io::AsyncRead + Unpin, F: Fn() + Unpin> tokio::io::AsyncRead for Heard<'_, R, F> {
    fn poll_read(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>, buf: &mut tokio::io::ReadBuf<'_>) -> std::task::Poll<std::io::Result<()>> {
        let had = buf.filled().len(); let r = std::pin::Pin::new(&mut *self.0).poll_read(cx, buf);
        if buf.filled().len() > had { (self.1)() }
        r
    }
}

/// A browser's connection that ends when web access is turned off while a request on it is under way: an upload, a download, a picture still being fetched.
/// The live page (`/ws`) asks before every frame itself, and pairing answers in its own words: `free` leaves those alone.
#[derive(Default)]
struct Access { off: std::sync::atomic::AtomicBool, free: std::sync::atomic::AtomicBool }
impl Access {
    fn gone(&self) -> Option<std::io::Error> {
        use std::sync::atomic::Ordering::Relaxed;
        (self.off.load(Relaxed) && !self.free.load(Relaxed)).then(|| std::io::Error::new(std::io::ErrorKind::ConnectionAborted, "web access was turned off"))
    }
}
struct WhileOn<S>(S, std::sync::Arc<Access>);
impl<S: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for WhileOn<S> {
    fn poll_read(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>, buf: &mut tokio::io::ReadBuf<'_>) -> std::task::Poll<std::io::Result<()>> {
        if let Some(e) = self.1.gone() { return std::task::Poll::Ready(Err(e)) }
        std::pin::Pin::new(&mut self.0).poll_read(cx, buf)
    }
}
impl<S: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for WhileOn<S> {
    fn poll_write(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>, buf: &[u8]) -> std::task::Poll<std::io::Result<usize>> {
        if let Some(e) = self.1.gone() { return std::task::Poll::Ready(Err(e)) }
        std::pin::Pin::new(&mut self.0).poll_write(cx, buf)
    }
    fn poll_flush(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> { std::pin::Pin::new(&mut self.0).poll_flush(cx) }
    fn poll_shutdown(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> { std::pin::Pin::new(&mut self.0).poll_shutdown(cx) }
}
/// Every road of the browser's listener: the request, and beside it the switch. A request that began with web access off is answered as ever (404).
async fn serve_request<S>(hub: std::sync::Arc<crate::hub::Hub>, stream: S, authority: &str, mode: ProxyMode) -> anyhow::Result<()>
where S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {
    let access = std::sync::Arc::new(Access::default());
    let mut changes = hub.subscribe();
    let switched = async {
        if hub.setting("web.enabled").await.as_deref() != Some("1") { return std::future::pending::<()>().await }
        while !matches!(changes.recv().await, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
            if hub.setting("web.enabled").await.as_deref() != Some("1") { access.off.store(true, std::sync::atomic::Ordering::Relaxed); break }
        }
        // the request is polled again in this same wake: its next read or write ends it
        std::future::pending::<()>().await
    };
    tokio::select! { biased; _ = switched => Ok(()), r = Box::pin(answer_request(hub.clone(), WhileOn(stream, access.clone()), authority, mode, &access)) => r }
}

async fn read_exact_body<R>(
    reader: &mut R,
    mut body: Vec<u8>,
    len: usize,
    timeout: std::time::Duration,
) -> anyhow::Result<Vec<u8>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    if body.len() > len {
        anyhow::bail!("request body exceeds content-length");
    }
    let remaining = len - body.len();
    if remaining == 0 {
        return Ok(body);
    }
    body.reserve(remaining.min(64 * 1024));
    let mut limited = reader.take(remaining as u64);
    tokio::time::timeout(timeout, limited.read_to_end(&mut body)).await??;
    if body.len() != len {
        anyhow::bail!("truncated request body");
    }
    Ok(body)
}

fn normalize_proxy_authority(req: &mut Req, authority: &str, mode: ProxyMode) -> bool {
    let host_ok = match mode {
        ProxyMode::Direct => return true,
        ProxyMode::Unix => single_header(req, "host") == Some("localhost"),
        ProxyMode::Loopback(port) => single_header(req, "host")
            .is_some_and(|h| h == authority || is_loopback_host(h, port)),
    };
    if !host_ok
        || single_header(req, "x-forwarded-host") != Some(authority)
        || single_header(req, "x-forwarded-proto") != Some("https")
    {
        return false;
    }
    for (name, value) in &mut req.headers {
        if name.eq_ignore_ascii_case("host") { *value = authority.to_owned(); }
    }
    true
}

#[cfg(test)]
fn normalize_unix_authority(req: &mut Req, authority: &str) -> bool {
    normalize_proxy_authority(req, authority, ProxyMode::Unix)
}

async fn answer_request<S>(hub: std::sync::Arc<crate::hub::Hub>, stream: S, authority: &str, mode: ProxyMode, access: &Access)
    -> anyhow::Result<()>
where S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use serde_json::json;
    use std::time::Duration;
    let (mut reader, mut writer) = tokio::io::split(stream);
    let mut bytes = Vec::with_capacity(2048);
    let parsed = tokio::time::timeout(Duration::from_secs(5), async {
        let mut chunk = [0u8; 2048];
        while bytes.len() < 16384 {
            let n = reader.read(&mut chunk).await?;
            if n == 0 { break }
            bytes.extend_from_slice(&chunk[..n]);
            let mut headers = [httparse::EMPTY_HEADER; 64];
            let mut http = httparse::Request::new(&mut headers);
            if let httparse::Status::Complete(end) = http.parse(&bytes)? {
                let headers = http.headers.iter().map(|h| Ok((h.name.to_owned(), std::str::from_utf8(h.value)?.to_owned())))
                    .collect::<anyhow::Result<Vec<_>>>()?;
                return Ok((end, Req::new(http.method.unwrap_or(""), http.path.unwrap_or(""), headers)));
            }
        }
        anyhow::bail!("invalid browser request")
    }).await??;
    let (end, mut req) = parsed;
    let login = single_header(&req, "tailscale-user-login").unwrap_or("").to_owned();
    let ingress = BrowserIngress { authority, verified_login: &login };
    let upgrade = req.route() == "/ws";
    access.free.store(upgrade || req.route().starts_with("/auth/web/"), std::sync::atomic::Ordering::Relaxed);
    let media_route = is_media_route(req.route());
    let is_head = req.method == "HEAD";
    let route_json = |status: &str, body: serde_json::Value| {
        if media_route {
            if is_head {
                crate::wire::response_for(
                    status,
                    "application/json",
                    &format!(
                        "Cache-Control: private, no-store\r\n{}Cross-Origin-Resource-Policy: same-origin\r\n",
                        crate::files::serve::MEDIA_SECURITY_HEADERS
                    ),
                    &[],
                )
            } else {
                asset_json_response(status, body)
            }
        } else {
            json_response(status, body, "")
        }
    };
    let reply = if hub.setting("web.enabled").await.as_deref() != Some("1") {
        route_json("404 Not Found", json!({}))
    } else if req.route() == "/auth/web/setup" {
        let ok = mode != ProxyMode::Direct
            && req.method == "GET"
            && req.target == "/auth/web/setup"
            && normalize_proxy_authority(&mut req, authority, mode)
            && !req.headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("tailscale-funnel-request"))
            && single_header(&req, "x-backplane-setup").is_some_and(|n|
                super::webprobe::consume(&hub.cfg.home, authority, n));
        crate::wire::response_for(if ok { "204 No Content" } else { "404 Not Found" }, "text/plain", SECURITY_HEADERS, &[])
    } else if req.headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("tailscale-funnel-request"))
        || !normalize_proxy_authority(&mut req, authority, mode)
        || !ingress.accepts(&req, upgrade)
        || login == "tagged-devices" {
        route_json("401 Unauthorized", json!({"state":"unauthorized"}))
    } else if req.target.split_once('?').is_some_and(|(_, query)| query.split('&').any(|field| {
        let key = field.split('=').next().unwrap_or("");
        crate::files::fm::from_uri(key).eq_ignore_ascii_case("token")
    })) {
        route_json("400 Bad Request", json!({"state":"invalid_request"}))
    } else if req.method == "GET" && req.target == "/auth/web/info" {
        // `paired`: the pairing page asks from its own origin, where the browser does send the SameSite=Strict session cookie it left out
        // of the page load (a link from another site, a page WebKit restored): web/src/pair-resume.ts
        let paired = crate::net::start::registry(&hub.cfg.home)
            .and_then(|r| crate::auth::browser_device(&r, &req, &login)).is_some();
        json_response("200 OK", json!({"address":format!("https://{authority}"), "paired":paired}), "")
    } else if upgrade && req.method == "GET" && is_browser_ws_target(&req.target) {
        let registry = crate::net::start::registry(&hub.cfg.home);
        if let Some(device_id) = registry.and_then(|r| crate::auth::browser_device(&r, &req, &login)) {
            let stream = tokio::io::join(std::io::Cursor::new(bytes).chain(reader), writer);
            // `z=deflate`: its frames compressed (docs/PHONE-DATA.md, Compression; the browser inflates with DecompressionStream("deflate-raw"))
            let z = if req.target.ends_with("&z=deflate") { Some("deflate") } else { None };
            return crate::data::socket_with_z(hub, stream, true, crate::data::Principal::Browser { device_id }, authority.into(), z).await;
        }
        json_response("401 Unauthorized", json!({"state":"unpaired"}), "")
    } else if matches!(req.method.as_str(), "GET" | "HEAD") && (req.route() == "/file" || req.route() == "/files/get" || req.route().starts_with("/s/")) {
        // a project's file, and a share: to a paired browser only (a share's token is no credential here; an unpaired browser reaches
        // nothing but pairing), streamed and ranged, never inline as anything that runs, never stored (files/share.rs `Who::Browser`)
        let device = crate::net::start::registry(&hub.cfg.home).and_then(|r| crate::auth::browser_device(&r, &req, &login));
        if device.is_none() {
            asset_json_response("401 Unauthorized", json!({"state":"unpaired"}))
        } else {
            use crate::files::share::{serve_file, serve_files_get, serve_share, Who};
            let r = match req.route() { "/file" => serve_file(&hub, &mut writer, Who::Browser, &req).await, "/files/get" => serve_files_get(&hub, &mut writer, Who::Browser, &req).await, _ => serve_share(&hub, &mut writer, Who::Browser, &format!("browser:{}", device.as_deref().unwrap_or("")), &req).await };
            if r.is_ok() { writer.shutdown().await.ok(); }
            return Ok(());
        }
    } else if matches!(req.method.as_str(), "GET" | "HEAD") && (req.route() == "/solidcraft-web" || req.route().starts_with("/solidcraft-web/")) {
        let device = crate::net::start::registry(&hub.cfg.home).and_then(|r| crate::auth::browser_device(&r, &req, &login));
        if device.is_none() {
            asset_json_response("401 Unauthorized", json!({"state":"unpaired"}))
        } else {
            if crate::solidcraft::web::serve_asset(&hub, &mut writer, &req).await.is_ok() {
                writer.shutdown().await.ok();
            }
            return Ok(());
        }
    } else if matches!(req.method.as_str(), "POST" | "PUT") && req.route() == "/solidcraft-web/save" {
        let registry = crate::net::start::registry(&hub.cfg.home);
        let device = registry.as_ref().and_then(|r| crate::auth::browser_device(r, &req, &login));
        let size = single_header(&req, "content-length").and_then(|v| v.parse::<usize>().ok());
        if let (Some(device), Some(reg)) = (device, registry) {
            if req.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("transfer-encoding")) || size.is_none() {
                asset_json_response("411 Length Required", json!({"ok":false,"error":"Content-Length required"}))
            } else if let Some(len) = size.filter(|&n| n <= crate::files::ops::MAX_WRITE && n >= bytes.len() - end) {
                let body = read_exact_body(&mut reader, bytes.split_off(end), len, Duration::from_secs(30)).await?;
                if hub.setting("web.enabled").await.as_deref() != Some("1")
                    || crate::auth::browser_device(&reg, &req, &login).as_ref() != Some(&device)
                {
                    asset_json_response("401 Unauthorized", json!({"state":"unpaired"}))
                } else {
                    let r = crate::solidcraft::web::handle_save(&hub, &req, body).await;
                    crate::wire::response_for(r.status, &r.ctype, &r.extra, &r.body)
                }
            } else if size.is_some_and(|n| n > crate::files::ops::MAX_WRITE) {
                asset_json_response("413 Payload Too Large", json!({"ok":false,"error":"file too large"}))
            } else {
                asset_json_response("400 Bad Request", json!({"ok":false,"error":"invalid request"}))
            }
        } else {
            asset_json_response("401 Unauthorized", json!({"state":"unpaired"}))
        }
    } else if req.method == "POST" && req.route() == "/attach" {
        let device = crate::net::start::registry(&hub.cfg.home).and_then(|r| crate::auth::browser_device(&r, &req, &login));
        let size = single_header(&req, "content-length").and_then(|v| v.parse::<u64>().ok());
        if device.is_none() {
            asset_json_response("401 Unauthorized", json!({"state":"unpaired"}))
        } else if req.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("transfer-encoding")) {
            asset_json_response("411 Length Required", json!({"ok":false,"error":"Content-Length required"}))
        } else if let Some(len) = size {
            let thread = crate::files::fm::from_uri(&req.param("thread"));
            let key = crate::files::fm::from_uri(&req.param("key"));
            let name = crate::files::fm::from_uri(&req.param("name"));
            let known = !thread.is_empty() && hub.model().await.threads.get(&thread).map_or(false, |t| !t.deleted);
            let lim = hub.setting(crate::files::attach::KEY).await.unwrap_or_default();
            let cap = crate::files::attach::max_bytes(&lim).min(crate::api::STREAM_MAX);
            if !known {
                asset_json_response("404 Not Found", crate::files::attach::failed_plain(&thread, crate::files::attach::no_folder(&thread)))
            } else if len > cap {
                asset_json_response("413 Payload Too Large", crate::files::attach::failure(&thread, "upload.cap", &(cap / 1048576).to_string()))
            } else if (bytes.len() - end) as u64 > len {
                asset_json_response("400 Bad Request", crate::files::attach::failed_plain(&thread, "invalid request"))
            } else {
                let mut stream = (&bytes[end..]).chain(&mut reader);
                let param = |k: &str| crate::files::fm::from_uri(&req.param(k));
                let (status, v) = if crate::files::waiting::asked(param) { crate::files::waiting::receive(&hub.cfg.home, param, len, &mut stream).await } else { crate::files::attach::receive(&hub.cfg.home, &thread, &key, &name, len, &lim, crate::api::STREAM_MAX, &mut stream).await };
                asset_json_response(status, v)
            }
        } else {
            asset_json_response("411 Length Required", json!({"ok":false,"error":"Content-Length required"}))
        }
    } else if req.method == "GET" && (req.target == "/" || req.target.starts_with("/assets/")) {
        let paired = crate::net::start::registry(&hub.cfg.home)
            .and_then(|r| crate::auth::browser_device(&r, &req, &login)).is_some();
        match static_asset(&req.target, paired) {
            Some(asset) if paired && req.target == "/" => {
                let hub_lang = hub.setting("ui.lang").await.unwrap_or_default();
                if let Some(lang) = page_locale(&req, &hub_lang) {
                    let body = inject_i18n_script(asset.plain, lang);
                    crate::wire::response_for("200 OK", asset.mime, SECURITY_HEADERS, body.as_bytes())
                } else {
                    asset.reply(&req)
                }
            }
            Some(asset) => asset.reply(&req),
            None if !paired => json_response("401 Unauthorized", json!({"state":"unpaired"}), ""),
            None => json_response("404 Not Found", json!({}), ""),
        }
    } else if req.method == "GET" && is_protected_asset(req.route()) {
        let registry = crate::net::start::registry(&hub.cfg.home);
        if registry.and_then(|r| crate::auth::browser_device(&r, &req, &login)).is_none() {
            asset_json_response("401 Unauthorized", json!({"state":"unpaired"}))
        } else {
            let result = if let Some(handler) = hub.http_for(req.route()) {
                handler.call(&hub, &req).await
            } else if req.route() == "/message-image" {
                crate::files::imgroutes::snapshot_response(&hub, &req, None).await
            } else {
                crate::api::HttpReply::text("404 Not Found", "Unavailable")
            };
            // Only carry the content disposition (and ETag for immutable /blob/ assets) from the underlying resource.
            let is_blob = req.route().starts_with("/blob/");
            let cache = if is_blob && matches!(result.status, "200 OK" | "304 Not Modified") {
                "Cache-Control: private, max-age=31536000, immutable\r\n"
            } else {
                "Cache-Control: private, no-store\r\n"
            };
            let mut headers = format!(
                "{cache}{}Cross-Origin-Resource-Policy: same-origin\r\n",
                crate::files::serve::MEDIA_SECURITY_HEADERS
            );
            let is_svg = is_svg_content_type(&result.ctype);
            let is_ring = req.route().starts_with("/ring/audio/");
            for line in result.extra.lines() {
                let trimmed = line.trim_end();
                if (!is_svg && starts_with_ignore_ascii_case(trimmed, "content-disposition:"))
                    || (is_blob && starts_with_ignore_ascii_case(trimmed, "etag:"))
                    || (is_ring
                        && (starts_with_ignore_ascii_case(trimmed, "accept-ranges:")
                            || starts_with_ignore_ascii_case(trimmed, "content-range:")))
                {
                    headers.push_str(trimmed);
                    headers.push_str("\r\n");
                }
            }
            if is_svg {
                headers.push_str("Content-Disposition: attachment\r\n");
            }
            crate::wire::response_for(result.status, &result.ctype, &headers, &result.body)
        }
    } else if req.method == "POST" && req.target == "/voice/in" {
        let registry = crate::net::start::registry(&hub.cfg.home);
        let device = registry.as_ref().and_then(|r| crate::auth::browser_device(r, &req, &login));
        let size = single_header(&req, "content-length").and_then(|v| v.parse::<usize>().ok());
        let status = if let (Some(device), Some(reg)) = (device, registry) {
            if size.is_some_and(|n| n > 1 << 20) { "413 Payload Too Large" }
            else if let Some(len) = size.filter(|&n| n >= bytes.len() - end
                && !req.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("transfer-encoding"))) {
                // each byte counts as sound that arrives, not only the whole piece: a slow line is not a dead one
                let first = std::sync::atomic::AtomicBool::new(true);
                let heard = || if let (Some(v), Some(key)) = (hub.voice_service.get(), single_header(&req, "x-voice-session")) { v.browser_heard(&device, key, first.swap(false, std::sync::atomic::Ordering::Relaxed)) };
                let came = bytes.split_off(end); if !came.is_empty() { heard() }
                let body = read_exact_body(&mut Heard(&mut reader, heard), came, len, Duration::from_secs(5)).await?;
                if hub.setting("web.enabled").await.as_deref() != Some("1")
                    || crate::auth::browser_device(&reg, &req, &login).as_ref() != Some(&device) { "401 Unauthorized" }
                else if let (Some(service), Some(key)) = (hub.voice_service.get(), single_header(&req, "x-voice-session")) {
                    let end_audio = single_header(&req, "x-voice-end") == Some("1");
                    match service.browser_chunk(&device, key, body, end_audio) {
                        Ok(client) => {
                            let activity = crate::data::webpolicy::policy("POST /voice/in", &serde_json::Value::Null)
                                == crate::data::webpolicy::Policy::Activity;
                            reg.browser_connection(&device, client, activity);
                            "200 OK"
                        }
                        Err(status) => status,
                    }
                } else { "403 Forbidden" }
            } else { "400 Bad Request" }
        } else { "401 Unauthorized" };
        json_response(status, json!({}), "")
    } else if req.method == "POST" && req.target == req.route() && req.route().starts_with("/auth/web/") {
        let size = single_header(&req, "content-length").and_then(|v| v.parse::<usize>().ok());
        if let Some(len) = size.filter(|&n| n <= 4096 && n >= bytes.len() - end
            && !req.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("transfer-encoding"))) {
            req.body = read_exact_body(&mut reader, bytes.split_off(end), len, Duration::from_secs(5)).await?;
            pair_response(&hub, &req, &login).await
        } else {
            json_response("400 Bad Request", json!({"state":"invalid_request"}), "")
        }
    } else {
        route_json("404 Not Found", json!({}))
    };
    writer.write_all(&reply).await?;
    writer.shutdown().await?;
    Ok(())
}

fn is_browser_ws_target(target: &str) -> bool {
    matches!(target, "/ws?data=1&enc=json" | "/ws?data=1&enc=json&z=deflate")
}

fn is_protected_asset(path: &str) -> bool {
    matches!(path, "/files/get" | "/message-image" | "/webimg") ||
        path.strip_prefix("/blob/").is_some_and(|h| h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))) ||
        // a ring recording (Settings › Ring): its handler still wants the link's own key (bots/ring.rs `RingAudio`)
        path.strip_prefix("/ring/audio/").is_some_and(|id| crate::voice::ringbox::id_ok(id.trim_end_matches(".m4a"))) ||
        path.strip_prefix("/bots/").and_then(|p| p.strip_suffix("/screen.jpg"))
            .is_some_and(|id| {
                let decoded = crate::term::driver::decode_owner(id);
                let ok_part = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
                match decoded.split_once('~') {
                    Some((l, t)) => ok_part(l) && ok_part(t),
                    None => ok_part(&decoded),
                }
            })
}

/// Single content hash across all embedded web assets (build.rs `web_assets`).
const BUNDLE_HASH: &str = include_str!(concat!(env!("OUT_DIR"), "/web/bundle.hash"));

/// One of the client's own files. They hold nothing of the person's, so a browser may keep them.
struct Asset {
    mime: &'static str,
    plain: &'static [u8],
    gz: Option<&'static [u8]>,
    /// Of the plain content. None: never kept (`/`, which is another page once the browser is unpaired).
    etag: Option<&'static str>,
    /// True only for `/assets/~<BUNDLE_HASH>/<name>` from embedded build outputs (never disk dev-profile).
    immutable: bool,
}

impl Asset {
    /// Only for a caller that passed `static_asset`'s pairing check: a 304 confirms a tag. `immutable` is set only when
    /// the request named the current bundle hash folder; plain `/assets/<name>` and old hashes stay `no-cache`.
    fn reply(&self, req: &Req) -> Vec<u8> {
        let Some(etag) = self.etag else {
            return crate::wire::response_for("200 OK", self.mime, SECURITY_HEADERS, self.plain);
        };
        let cc = if self.immutable { "private, max-age=31536000, immutable" } else { "private, no-cache" };
        let headers = SECURITY_HEADERS.replacen("private, no-store", cc, 1)
            + &format!("ETag: {etag}\r\nVary: Accept-Encoding\r\n");
        let opaque = |tag: &str| tag.trim().trim_start_matches("W/").to_owned();
        if req.header("if-none-match").split(',').any(|tag| opaque(tag) == opaque(etag)) {
            return crate::wire::response_for("304 Not Modified", self.mime, &headers, &[]);
        }
        match self.gz.filter(|_| crate::solidcraft::web::accepts_gzip(req)) {
            Some(gz) => crate::wire::response_for("200 OK", self.mime, &format!("{headers}Content-Encoding: gzip\r\n"), gz),
            None => crate::wire::response_for("200 OK", self.mime, &headers, self.plain),
        }
    }
}

fn norm_non_en_locale(raw: &str) -> Option<&'static str> {
    let low = raw.trim().to_ascii_lowercase();
    if low.starts_with("ja") { Some("ja") }
    else if low.starts_with("es") { Some("es") }
    else { None }
}

/// Resolve non-English catalog to inject into index.html: browser `bp_locale` cookie -> hub `ui.lang` -> `Accept-Language`.
/// Returns `None` for English so English pages take the untouched `asset.reply(&req)` path.
fn page_locale(req: &crate::auth::Req, hub_lang: &str) -> Option<&'static str> {
    for part in req.header("cookie").split(';') {
        if let Some((k, v)) = part.trim().split_once('=') {
            if k.trim() == "bp_locale" {
                let low = v.trim().to_ascii_lowercase();
                if low.starts_with("en") { return None; }
                if let Some(l) = norm_non_en_locale(&low) { return Some(l); }
            }
        }
    }
    if !hub_lang.is_empty() {
        let low = hub_lang.trim().to_ascii_lowercase();
        if low.starts_with("en") { return None; }
        if let Some(l) = norm_non_en_locale(&low) { return Some(l); }
    }
    for part in req.header("accept-language").split(',') {
        let tag = part.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        if tag.starts_with("en") { return None; }
        if let Some(l) = norm_non_en_locale(&tag) { return Some(l); }
    }
    None
}

/// Inject versioned `<script src="/assets/~<hash>/i18n-<lang>.js"></script>` immediately before `app.js`.
fn inject_i18n_script(plain: &[u8], lang: &str) -> String {
    let html = String::from_utf8_lossy(plain);
    let app_tag = format!("<script type=\"module\" src=\"/assets/~{BUNDLE_HASH}/app.js\"></script>");
    let i18n_tag = format!("<script src=\"/assets/~{BUNDLE_HASH}/i18n-{lang}.js\"></script>\n  {app_tag}");
    html.replacen(&app_tag, &i18n_tag, 1)
}

/// Parse `/` or `/assets/<name>` or `/assets/~<hex>/<name>` into `(canonical_path, is_current_bundle_hash)`.
fn parse_asset_path(path: &str) -> Option<(std::borrow::Cow<'_, str>, bool)> {
    if path == "/" {
        return Some((std::borrow::Cow::Borrowed("/"), false));
    }
    if let Some(rest) = path.strip_prefix("/assets/~") {
        let (h, name) = rest.split_once('/')?;
        if h.is_empty() || !h.bytes().all(|b| b.is_ascii_hexdigit()) || name.is_empty() || name.contains('/') {
            return None;
        }
        return Some((std::borrow::Cow::Owned(format!("/assets/{name}")), h == BUNDLE_HASH));
    }
    if path.starts_with("/assets/") {
        return Some((std::borrow::Cow::Borrowed(path), false));
    }
    None
}

fn static_asset(path: &str, paired: bool) -> Option<Asset> {
    let (canonical, immutable) = parse_asset_path(path)?;
    let out = static_asset_built(&canonical, paired, immutable);
    // a dev-profile hub serves the web client's dev-profile bundle (web/dist-dev-profile/, `bun web/build.ts --dev-profile`) when there is one
    // always non-immutable so disk edits are never pinned behind an embedded bundle hash
    prof_only! { if let Some(built) = &out { if let Some(dev) = crate::devprof::web_asset(&canonical) {
        return Some(Asset { mime: built.mime, plain: &dev.plain, gz: built.gz.map(|_| &dev.gz[..]), etag: Some(&dev.etag), immutable: false })
    } } }
    out
}
fn static_asset_built(path: &str, paired: bool, immutable: bool) -> Option<Asset> {
    macro_rules! plain {
        ($path:literal) => { include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/dist/", $path)) }
    }
    // the compressed form and the tag: build.rs `web_assets`
    macro_rules! etag {
        ($path:literal) => { Some(include_str!(concat!(env!("OUT_DIR"), "/web/", $path, ".etag"))) }
    }
    macro_rules! asset {
        ($mime:literal, $path:literal) => {
            Some(Asset { mime: $mime, plain: plain!($path), gz: Some(include_bytes!(concat!(env!("OUT_DIR"), "/web/", $path, ".gz"))), etag: etag!($path), immutable })
        }
    }
    macro_rules! page {
        ($path:literal) => { Some(Asset { mime: "text/html; charset=utf-8", plain: include_bytes!(concat!(env!("OUT_DIR"), "/web/", $path)), gz: None, etag: None, immutable: false }) }
    }
    match path {
        "/" if paired => page!("index.html"),
        "/" => page!("pair.html"),
        "/assets/pair.js" => asset!("application/javascript", "assets/pair.js"),
        "/assets/app.js" if paired => asset!("application/javascript", "assets/app.js"),
        "/assets/mesh-worker.js" if paired => asset!("application/javascript", "assets/mesh-worker.js"),
        "/assets/terminal.js" if paired => asset!("application/javascript", "assets/terminal.js"),
        // the Files page's editor (CodeMirror 6, MIT), loaded when a text file first opens
        "/assets/editor.js" if paired => asset!("application/javascript", "assets/editor.js"),
        // the KiCad editor and the mechanical 3D viewer, loaded when one first opens
        "/assets/kicad-editor.js" if paired => asset!("application/javascript", "assets/kicad-editor.js"),
        "/assets/solid3d.js" if paired => asset!("application/javascript", "assets/solid3d.js"),
        // the usage charts of Settings, Accounts, loaded when that page first opens
        "/assets/usage-chart.js" if paired => asset!("application/javascript", "assets/usage-chart.js"),
        "/assets/cat-lounge.js" if paired => asset!("application/javascript", "assets/cat-lounge.js"),
        // the viewer pane (board, schematic, 3D, Files, Diff, Review, Browser), loaded when one first opens
        "/assets/viewer-pane.js" if paired => asset!("application/javascript", "assets/viewer-pane.js"),
        "/assets/viewer-pane.css" if paired => asset!("text/css", "assets/viewer-pane.css"),
        // A phone's modes and marks over the design viewers, loaded with the first of them that opens there
        "/assets/mark-hand.js" if paired => asset!("application/javascript", "assets/mark-hand.js"),
        // Settings modal and its sub-pages, prefetched on idle or loaded on first press
        "/assets/settings.js" if paired => asset!("application/javascript", "assets/settings.js"),
        // Management strip and Plan floorplanner canvas, prefetched on idle or loaded when needed
        "/assets/mgmt.js" if paired => asset!("application/javascript", "assets/mgmt.js"),
        // Swarm board view, prefetched on idle or loaded when a swarm room is opened
        "/assets/swarm.js" if paired => asset!("application/javascript", "assets/swarm.js"),
        // Add project dialog (Open folder / Clone from git), prefetched on idle or loaded on first press
        "/assets/addproject.js" if paired => asset!("application/javascript", "assets/addproject.js"),
        // The favorites a long press on the composer's model shows, prefetched on idle
        "/assets/favorite-models-menu.js" if paired => asset!("application/javascript", "assets/favorite-models-menu.js"),
        "/assets/model-deck-sheet.js" if paired => asset!("application/javascript", "assets/model-deck-sheet.js"),
        // Setup's pages, loaded when the hub has a setup to show or to continue
        "/assets/onboard.js" if paired => asset!("application/javascript", "assets/onboard.js"),
        // The message box's usage panel, prefetched on idle or loaded on first press
        "/assets/usage-popover.js" if paired => asset!("application/javascript", "assets/usage-popover.js"),
        // Non-English catalogs injected into index.html in parallel with app.js
        "/assets/i18n-es.js" if paired => asset!("application/javascript", "assets/i18n-es.js"),
        "/assets/i18n-ja.js" if paired => asset!("application/javascript", "assets/i18n-ja.js"),
        "/assets/xterm.css" if paired => asset!("text/css", "assets/xterm.css"),
        "/assets/style.css" => asset!("text/css", "assets/style.css"),
        "/assets/favicon.svg" => asset!("image/svg+xml", "assets/favicon.svg"),
        "/assets/favicon-light.svg" => asset!("image/svg+xml", "assets/favicon-light.svg"),
        // the design tools' logos in setup's first step
        "/assets/tool-kicad.svg" if paired => asset!("image/svg+xml", "assets/tool-kicad.svg"),
        "/assets/tool-kicad-blood.svg" if paired => asset!("image/svg+xml", "assets/tool-kicad-blood.svg"),
        "/assets/tool-tscircuit.svg" if paired => asset!("image/svg+xml", "assets/tool-tscircuit.svg"),
        "/assets/tool-solidcraft.svg" if paired => asset!("image/svg+xml", "assets/tool-solidcraft.svg"),
        "/assets/tool-freecad.svg" if paired => asset!("image/svg+xml", "assets/tool-freecad.svg"),
        "/assets/notify.mp3" => Some(Asset { mime: "audio/mpeg", plain: plain!("assets/notify.mp3"), gz: None, etag: etag!("assets/notify.mp3"), immutable }),
        _ => None,
    }
}

#[cfg(all(test, unix))]
static FIXTURE_AUTHORITY: std::sync::OnceLock<String> = std::sync::OnceLock::new();

#[cfg(all(test, unix))]
pub(crate) fn start_fixture_proxy(hub: &std::sync::Arc<crate::hub::Hub>) -> anyhow::Result<()> {
    let Some(authority) = FIXTURE_AUTHORITY.get() else { return Ok(()) };
    std::fs::write(hub.cfg.home.join("fixture-http-routes.json"), serde_json::to_vec(&hub.http_routes())?)?;
    let value = std::env::var("BP_WEB_MASK_FIXTURE")?;
    anyhow::ensure!(std::env::var("BACKPLANE_VAULT_KEYRING").as_deref() == Ok("file"));
    anyhow::ensure!(crate::settings::vault::put("browser-fixture", &value, "Synthetic masking test", "fixture") == "ok");
    let marker = format!("Mask check: {value}");
    let listener = tokio::net::UnixListener::bind(hub.cfg.home.join("browser.sock"))?;
    let hub = hub.clone();
    tokio::spawn(async move {
        hub.commit(&serde_json::json!({"$":"MessagePosted","thread":"t1","msg":"mask-check",
            "role":"assistant","text":marker,"at":1700000100})).await.expect("fixture entry");
        while let Ok((stream, _)) = listener.accept().await {
            let hub = hub.clone();
            tokio::spawn(async move { let _ = serve(hub, stream, authority).await; });
        }
    });
    Ok(())
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "started by the test/web browser rig"]
async fn isolated_browser_hub() {
    use std::path::PathBuf;
    assert!(std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none());
    let root = PathBuf::from(std::env::var_os("BP_WEB_FIXTURE").expect("test/web rig directory"));
    let home = root.join("hub");
    std::fs::create_dir(&home).expect("new hub home");
    if std::env::var_os("BP_WEB_STREAMER_FIXTURE").is_some() {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        use std::io::Write;
        let accounts = home.join("providers/accounts-v1");
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&accounts).unwrap();
        let mut profiles = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600)
            .open(accounts.join("profiles.json")).unwrap();
        let seed = serde_json::json!({"version":1,"profiles":[{
            "id":"0b1c2d3e-4f50-6172-8394-a5b6c7d8e9f0","provider":"claude","label":"sam-design","epoch":1
        }]});
        profiles.write_all(seed.to_string().as_bytes()).unwrap();
    }
    if let Ok(url) = std::env::var("BP_WEB_ENTERPRISE_URL") {
        // Only the opt-in test process can seed this new home. Restrict its
        // synthetic credential to the fixture's ephemeral loopback listener.
        let port = url.strip_prefix("http://127.0.0.1:").and_then(|p| p.parse::<u16>().ok()).unwrap();
        assert!(port >= 3799);
        crate::net::enterprise_hub::write_credentials(&home, &url, "bpe_u_browser_fixture").unwrap();
    }
    let port = std::env::var("BP_WEB_NATIVE_PORT").unwrap().parse::<u16>().unwrap();
    let tls = std::env::var("BP_WEB_TLS_PORT").unwrap().parse::<u16>().unwrap();
    assert!(port >= 3799 && tls >= 3799 && port != tls);
    assert_eq!(PathBuf::from(std::env::var_os("BACKPLANE_AGENTS").unwrap()), root.join("agents"));
    FIXTURE_AUTHORITY.set(format!("backplane.example.test:{tls}")).unwrap();
    let project = root.join("project");
    assert!(project.join("ecc83-pp.kicad_pro").is_file());
    std::fs::write(project.join("sample.txt"), "Backplane fixture").unwrap();
    if let Ok(seed) = std::env::var("BP_WEB_SEED_EVENTS") {
        std::fs::copy(seed, home.join("events.jsonl")).expect("seed events.jsonl");
        // a long log in a home the hub did not make is taken for a copy of a real hub's, unless the test says it made this one up
        if std::env::var_os("BP_WEB_SEED_MADE_UP").is_some() { crate::copy::mark(&home) }
    } else {
        let mut log = [
            serde_json::json!({"$":"ProjectCreated","id":"p1","title":"Browser fixture","root":project,"at":1700000000}),
            serde_json::json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"Browser test","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000001}),
        ].map(|e| e.to_string()).join("\n") + "\n";
        for i in 0..45 {
            let entry = serde_json::json!({"$":"MessagePosted","thread":"t1","msg":format!("history-{i}"),
                "role":"assistant","text":format!("History entry {i}"),"at":1700000010+i});
            log.push_str(&entry.to_string());
            log.push('\n');
        }
        std::fs::write(home.join("events.jsonl"), log).unwrap();
    }
    crate::run(crate::Args { window: None, home, port, host: "127.0.0.1".into(), version: "test".into(),
        commit: "test".into(), tailscale: false, https: false }).await.unwrap();
}
