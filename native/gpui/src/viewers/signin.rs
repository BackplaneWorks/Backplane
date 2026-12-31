//! Signing in to a site with the person's own browser, for the embedded Chromium (docs/browser-gpui-cef.md, "Signing in").
//!
//! Google refuses its sign-in page in every embedded browser, and CEF is one. The embedded page does not pretend to be Chrome to get past that.
//! The site opens in the Chrome, Edge, Brave or Chromium installed here, in a profile of Backplane's own (never the person's everyday one). The
//! person signs in there and closes the window. Then that site's cookies and local storage, and nothing of Google's, go into the embedded engine.
//! Both sides are asked over their DevTools port on loopback.
use serde_json::{json, Map, Value};
use std::{path::{Path, PathBuf}, process::{Child, Command}, sync::{atomic::{AtomicBool, Ordering}, Arc}, time::{Duration, Instant}};

/// The host of a web address, lower case, without user, port or path.
pub fn host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    let h = if authority.starts_with('[') { authority.split_inclusive(']').next()? } else { authority.split(':').next()? };
    (!h.is_empty()).then(|| h.to_ascii_lowercase())
}
/// The part of a host its sites share (`passport.example.com` → `example.com`, `shop.example.co.uk` → `example.co.uk`); an address stays whole.
pub fn base(host: &str) -> String {
    let l: Vec<&str> = host.split('.').collect();
    if host.starts_with('[') || l.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit())) { return host.into() }
    let two_part = l.len() > 2 && l[l.len() - 1].len() == 2 && matches!(l[l.len() - 2], "co" | "com" | "net" | "org" | "gov" | "edu" | "ac" | "ne" | "or" | "go" | "gob" | "nom");
    l[l.len().saturating_sub(if two_part { 3 } else { 2 })..].join(".")
}
#[derive(Debug, PartialEq)]
pub enum Return { Stay, Open { focus: bool } }

/// Judge only the site showing at completion. Redirects and reloads are normal during sign-in.
pub fn on_return(before: &str, current: &str, site: &str, source_selected: bool) -> Return {
    let Some(now) = host(current).map(|h| base(&h)) else { return Return::Stay };
    if now == site || host(before).is_some_and(|h| base(&h) == now) {
        Return::Open { focus: source_selected }
    } else { Return::Stay }
}

fn within(host: &str, base: &str) -> bool { host == base || host.strip_suffix(base).is_some_and(|h| h.ends_with('.')) }
/// Google's own sites: their session stays in the browser it was made in.
pub fn google(host: &str) -> bool {
    let b = base(host);
    b.starts_with("google.") || matches!(b.as_str(), "youtube.com" | "gmail.com" | "googleusercontent.com" | "googleapis.com")
}
/// Google's sign-in page, the one that refuses an embedded browser.
pub fn refuses(url: &str) -> bool { host(url).as_deref() == Some("accounts.google.com") }

/// A browser that can be asked for a site's session.
#[derive(Clone, Debug, PartialEq)]
pub struct Installed { pub name: &'static str, pub path: PathBuf }
/// The first one installed, or `BACKPLANE_SIGNIN_BROWSER`.
pub fn installed() -> Option<Installed> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    /* i18n-ok: product names */ if let Some(path) = env("BACKPLANE_SIGNIN_BROWSER") { return Some(Installed { name: "Chrome", path }) }
    let mut at: Vec<(&'static str, PathBuf)> = Vec::new();
    if cfg!(windows) {
        for (name, tail) in [("Chrome", "Google/Chrome/Application/chrome.exe"), ("Edge", "Microsoft/Edge/Application/msedge.exe"), ("Brave", "BraveSoftware/Brave-Browser/Application/brave.exe"), ("Chromium", "Chromium/Application/chrome.exe")] { // i18n-ok: product names
            for root in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] { if let Some(r) = env(root) { at.push((name, r.join(tail))); } } // i18n-ok: a folder
        }
    } else if cfg!(target_os = "macos") {
        for (name, app) in [("Chrome", "Google Chrome"), ("Edge", "Microsoft Edge"), ("Brave", "Brave Browser"), ("Chromium", "Chromium")] { // i18n-ok: product names
            for root in [Some(PathBuf::from("/Applications")), crate::plat::user_home().map(|h| h.join("Applications"))].into_iter().flatten() { at.push((name, root.join(format!("{app}.app/Contents/MacOS/{app}")))); } // i18n-ok: a folder
        }
    } else {
        let path = std::env::var_os("PATH").unwrap_or_default();
        for (name, bin) in [("Chrome", "google-chrome-stable"), ("Chrome", "google-chrome"), ("Edge", "microsoft-edge-stable"), ("Edge", "microsoft-edge"), ("Brave", "brave-browser"), ("Brave", "brave"), ("Chromium", "chromium"), ("Chromium", "chromium-browser")] { // i18n-ok: product names
            at.extend(std::env::split_paths(&path).map(|d| (name, d.join(bin))));
        }
    }
    at.into_iter().find(|(_, p)| p.is_file() && !snap(p)).map(|(name, path)| Installed { name, path })
}
/// `installed`, looked up once: for a line drawn on every frame.
pub fn installed_once() -> Option<&'static Installed> { static AT: std::sync::OnceLock<Option<Installed>> = std::sync::OnceLock::new(); AT.get_or_init(installed).as_ref() }
/// A snap may not use a profile in a hidden folder (Ubuntu's `chromium`, and the script `chromium-browser` that starts it).
fn snap(p: &Path) -> bool {
    p.canonicalize().is_ok_and(|r| r.ends_with("snap")) || p.starts_with("/snap")
        || std::fs::metadata(p).is_ok_and(|m| m.len() < 8192) && std::fs::read_to_string(p).is_ok_and(|t| t.contains("/snap/"))
}

/// What came back: the site's cookies, each origin's local storage, and the last page of the site that was open.
#[derive(Default, Debug, Clone)]
pub struct Session { pub cookies: Vec<Value>, pub storage: Map<String, Value>, pub url: String }
#[derive(Debug, PartialEq)]
pub enum Failed { /** the browser did not open, or gave the page to a sign-in window that is already open */ NoWindow, Cancelled, Engine }

/// The cookies of the site `base` among all of the profile's.
fn of_site(all: &Value, base: &str) -> Vec<Value> {
    all["cookies"].as_array().into_iter().flatten().filter(|c| c["domain"].as_str().is_some_and(|d| within(d.trim_start_matches('.'), base))).cloned().collect()
}
/// A cookie as `Storage.getCookies` tells it, as `Storage.setCookies` takes it. One for a single host is set by address: with a domain it would go
/// to the subdomains too, and a `__Host-` cookie would be refused.
fn to_set(c: &Value) -> Value {
    let mut o = Map::new();
    for k in ["name", "value", "path", "secure", "httpOnly", "sameSite", "priority", "sourceScheme", "sourcePort", "partitionKey"] { if let Some(v) = c.get(k).filter(|v| !v.is_null()) { o.insert(k.into(), v.clone()); } }
    if let Some(t) = c["expires"].as_f64().filter(|t| *t > 0.) { if c["session"] != true { o.insert("expires".into(), t.into()); } }
    let d = c["domain"].as_str().unwrap_or("");
    if d.starts_with('.') { o.insert("domain".into(), d.into()); }
    else { let scheme = if c["secure"] == true { "https" } else { "http" }; o.insert("url".into(), format!("{scheme}://{d}{}", c["path"].as_str().unwrap_or("/")).into()); }
    Value::Object(o)
}
/// Run in each new page of the tab while the session is put in: an origin's own entries, before its scripts read them.
fn storage_script(storage: &Map<String, Value>) -> String {
    format!("(()=>{{const e=({})[location.origin];if(e)for(const[k,v]of e)try{{localStorage.setItem(k,v)}}catch{{}}}})()", Value::Object(storage.clone())) // i18n-ok: script
}

type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
/// One DevTools connection to a whole browser.
struct Cdp { sock: Socket, id: u64 }
impl Cdp {
    async fn open(port: u16) -> Option<Cdp> {
        let v = super::cef::devtools_json(port, "/json/version").await?;
        let (sock, _) = tokio_tungstenite::connect_async(v["webSocketDebuggerUrl"].as_str()?).await.ok()?;
        Some(Cdp { sock, id: 0 })
    }
    /// None: the browser is gone. A refusal, or no answer in time (a page behind its own dialog), is null.
    async fn call(&mut self, method: &str, params: Value, session: Option<&str>) -> Option<Value> {
        use futures_util::{SinkExt, StreamExt};
        self.id += 1; let id = self.id;
        let mut m = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session { m["sessionId"] = s.into(); }
        self.sock.send(tokio_tungstenite::tungstenite::Message::Text(m.to_string().into())).await.ok()?;
        let end = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            let Ok(got) = tokio::time::timeout_at(end, self.sock.next()).await else { return Some(Value::Null) };
            let v: Value = serde_json::from_str(got?.ok()?.to_text().unwrap_or("")).unwrap_or_default();
            if v["id"] == id { return Some(v["result"].clone()) }
        }
    }
    async fn attach(&mut self, target: &str) -> Option<String> {
        self.call("Target.attachToTarget", json!({"targetId": target, "flatten": true}), None).await?["sessionId"].as_str().map(String::from) // i18n-ok: DevTools
    }
}

/// Reads the site's session about twice a second until the person has closed the window (or every tab of it, where that leaves the program open).
async fn read(port: u16, child: &mut Child, base: &str, stop: &AtomicBool) -> Result<Session, Failed> {
    let opened = Instant::now();
    let mut c = loop {
        if stop.load(Ordering::Relaxed) { let _ = child.kill(); return Err(Failed::Cancelled) }
        if let Some(c) = Cdp::open(port).await { break c }
        if opened.elapsed() > Duration::from_secs(30) || child.try_wait().ok().flatten().is_some() { let _ = child.kill(); return Err(Failed::NoWindow) }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    let (mut got, mut seen, mut sessions) = (Session::default(), false, std::collections::HashMap::<String, String>::new());
    loop {
        if stop.load(Ordering::Relaxed) { c.call("Browser.close", json!({}), None).await; return Err(Failed::Cancelled) } // i18n-ok: DevTools
        let Some(targets) = c.call("Target.getTargets", json!({}), None).await else { break }; // i18n-ok: DevTools
        let pages: Vec<(String, String)> = targets["targetInfos"].as_array().into_iter().flatten().filter(|t| t["type"] == "page")
            .filter_map(|t| Some((t["targetId"].as_str()?.to_string(), t["url"].as_str()?.to_string()))).collect();
        if pages.is_empty() && targets["targetInfos"].is_array() && seen { c.call("Browser.close", json!({}), None).await; break } // i18n-ok: DevTools
        seen |= !pages.is_empty();
        let Some(all) = c.call("Storage.getCookies", json!({}), None).await else { break }; // i18n-ok: DevTools
        if all["cookies"].is_array() { got.cookies = of_site(&all, base); }
        // the site's own pages only: nothing is run in a page of Google's or anyone else's
        for (target, url) in pages.into_iter().filter(|(_, u)| host(u).is_some_and(|h| within(&h, base))) {
            got.url = url;
            let session = match sessions.get(&target) { Some(s) => s.clone(), None => { let Some(s) = c.attach(&target).await else { continue }; sessions.insert(target, s.clone()); s } };
            let Some(r) = c.call("Runtime.evaluate", json!({"expression": "JSON.stringify([location.origin,Object.entries(localStorage)])", "returnByValue": true}), Some(&session)).await else { return Ok(got) }; // i18n-ok: DevTools
            if let Some([Value::String(origin), entries]) = r["result"]["value"].as_str().and_then(|s| serde_json::from_str::<[Value; 2]>(s).ok()) {
                if host(&origin).is_some_and(|h| within(&h, base)) { got.storage.insert(origin, entries); }
            }
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    Ok(got)
}
/// Prepare the engine. Only the window can decide whether to navigate the tab.
async fn put(port: u16, target: &str, s: &Session) -> Option<(usize, Option<Cdp>)> {
    let mut c = Cdp::open(port).await?;
    let mut n = 0;
    // one at a time: a single cookie the engine refuses would refuse them all
    for k in &s.cookies { if c.call("Storage.setCookies", json!({"cookies": [to_set(k)]}), None).await?.is_object() { n += 1; } } // i18n-ok: DevTools
    if target.is_empty() { return Some((n, None)) }
    let session = c.attach(target).await?;
    c.call("Page.enable", json!({}), Some(&session)).await?; // i18n-ok: DevTools
    c.call("Page.addScriptToEvaluateOnNewDocument", json!({"source": storage_script(&s.storage)}), Some(&session)).await?; // i18n-ok: DevTools
    Some((n, Some(c)))
}

/// A sign-in under way.
pub struct Going { pub name: &'static str, pub base: String, stop: Arc<AtomicBool>, pub opened: std::sync::mpsc::Sender<()> }
impl Going { pub fn cancel(&self) { self.stop.store(true, Ordering::Relaxed); } }
impl Drop for Going { fn drop(&mut self) { self.cancel(); } }

fn command(b: &Installed, profile: &Path, port: u16, url: &str) -> Command {
    let mut c = Command::new(&b.path);
    crate::launch::detached(&mut c);
    c.arg(format!("--user-data-dir={}", profile.display())).arg(format!("--remote-debugging-port={port}")).args(["--no-first-run", "--no-default-browser-check", "--new-window"]).arg(url);
    // the embedded engine's libraries are not this browser's
    c.env_remove("LD_LIBRARY_PATH").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()); // i18n-ok: an env name
    c
}
/// Opens `url` in `b` and, once the person closed it, puts the site's session into the engine at `engine`, in the tab `target`.
/// The window receives the count and page, and acknowledges only a navigation it accepted.
pub fn start(b: Installed, url: String, engine: u16, target: String) -> (Going, async_channel::Receiver<Result<(usize, String), Failed>>) {
    let (tx, rx) = async_channel::bounded(1);
    let stop = Arc::new(AtomicBool::new(false));
    let (opened, ack) = std::sync::mpsc::channel();
    let going = Going { opened, name: b.name, base: base(&host(&url).unwrap_or_default()), stop: stop.clone() };
    let site = going.base.clone();
    std::thread::spawn(move || {
        let result = (|| {
            let profile = super::cef::profile_dir().with_file_name("signin-profile"); // i18n-ok: a folder name
            if site.is_empty() || !crate::plat::private_dir(&profile) { return Err(Failed::NoWindow) }
            let port = super::cef::free_port();
            let mut child = crate::launch::spawn_helper(&mut command(&b, &profile, port, &url)).map_err(|_| Failed::NoWindow)?;
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| Failed::Engine)?;
            let got = rt.block_on(read(port, &mut child, &site, &stop));
            std::thread::spawn(move || { let _ = child.wait(); });
            let got = got?;
            if stop.load(Ordering::Relaxed) { return Err(Failed::Cancelled) }
            let page = if got.url.is_empty() { url } else { got.url.clone() };
            let (n, connection) = rt.block_on(put(engine, &target, &got)).ok_or(Failed::Engine)?;
            // Keep the script alive through redirects only if the window opened the page.
            if tx.send_blocking(Ok((n, page))).is_ok() && connection.is_some() && ack.recv().is_ok() {
                std::thread::sleep(Duration::from_secs(3));
            }
            Ok(())
        })();
        if let Err(e) = result { let _ = tx.send_blocking(Err(e)); }
    });
    (going, rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn return_only_to_the_original_or_requested_site_and_respect_the_selected_tab() {
        use Return::{Open, Stay};
        let decide = |url, selected| on_return("https://login.example.co.uk/start", url, "store.test", selected);
        assert_eq!(decide("https://login.example.co.uk/start#next", true), Open { focus: true });
        assert_eq!(decide("https://checkout.example.co.uk/", false), Open { focus: false });
        assert_eq!(decide("https://www.store.test/account", true), Open { focus: true });
        assert_eq!(decide("https://store.test/", false), Open { focus: false });
        assert_eq!(decide("https://other.co.uk/form", true), Stay);
        assert_eq!(decide("https://store.test.example.org/", false), Stay);
        assert_eq!(decide("about:blank", true), Stay);
    }
    #[test] fn a_site_is_its_registrable_name() {
        assert_eq!(host("https://u:p@Passport.Example.com:8443/#/login?x=https://b.io").as_deref(), Some("passport.example.com"));
        assert_eq!(host("http://[::1]:80/a").as_deref(), Some("[::1]")); assert_eq!(host("about:blank"), None); assert_eq!(host("https:///x"), None);
        for (h, b) in [("passport.example.com", "example.com"), ("example.com", "example.com"), ("shop.example.co.uk", "example.co.uk"), ("localhost", "localhost"), ("127.0.0.1", "127.0.0.1"), ("a.b.io", "b.io"), ("t.co", "t.co")] { assert_eq!(base(h), b, "{h}"); }
        assert!(within("a.example.com", "example.com") && within("example.com", "example.com") && !within("badexample.com", "example.com"));
    }
    #[test] fn google_is_known_and_a_lookalike_is_not() {
        for h in ["accounts.google.com", "docs.google.com", "www.google.co.uk", "www.youtube.com"] { assert!(google(h), "{h}"); }
        for h in ["google.example.com", "notgoogle.com", "accounts.google.com.evil.io"] { assert!(!google(h), "{h}"); }
        assert!(refuses("https://accounts.google.com/v3/signin/identifier?x=1") && !refuses("https://example.com/?u=https://accounts.google.com/"));
    }
    #[test] fn only_the_sites_cookies_come_over() {
        let all = json!({"cookies": [{"name": "a", "domain": ".example.com"}, {"name": "b", "domain": "www.example.com"}, {"name": "SID", "domain": ".google.com"}, {"name": "c", "domain": ".notexample.com"}]});
        assert_eq!(of_site(&all, "example.com").iter().map(|c| c["name"].as_str().unwrap()).collect::<Vec<_>>(), ["a", "b"]);
    }
    #[test] fn a_cookie_keeps_its_reach_and_its_life() {
        let host_only = to_set(&json!({"name": "__Host-s", "value": "1", "domain": "www.example.com", "path": "/", "secure": true, "httpOnly": true, "session": true, "expires": -1, "size": 9}));
        assert_eq!(host_only, json!({"name": "__Host-s", "value": "1", "path": "/", "secure": true, "httpOnly": true, "url": "https://www.example.com/"}));
        let wide = to_set(&json!({"name": "s", "value": "1", "domain": ".example.com", "path": "/", "secure": false, "session": false, "expires": 1900000000.5}));
        assert_eq!(wide["domain"], ".example.com"); assert_eq!(wide["expires"], 1900000000.5); assert!(wide.get("url").is_none());
    }
    #[test] fn a_snap_is_passed_over() {
        let d = crate::tmp::dir("signin-snap");
        std::fs::write(d.join("chromium-browser"), "#!/bin/sh\nexec /snap/bin/chromium \"$@\"\n").unwrap(); std::fs::write(d.join("chrome"), "#!/bin/sh\nexec /opt/chrome \"$@\"\n").unwrap();
        assert!(snap(&d.join("chromium-browser"))); assert!(!snap(&d.join("chrome")));
    }
}
