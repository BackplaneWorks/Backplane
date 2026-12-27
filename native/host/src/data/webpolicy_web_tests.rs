//! What the web client asks of the hub, held against what the hub lets a paired browser do: every request of web/src/methods.ts through the real
//! policy, every path the client names through the real browser listener, and every composer word the hub offers. A request that is always refused
//! is a button that does nothing, so it stands here with its reason or the test fails. An entry that is no longer sent, or no longer refused, fails too.
use super::{classify, policy, Policy};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Sent today and always refused: (the request as methods.ts writes it, why it stands here).
const REFUSED: &[(&str, &str)] = &[
    ("browser copy", "Browser pane, Ctrl+C: the key is pressed in the hub's browser instead, and nothing reaches the person's clipboard"),
    ("browser cut", "Browser pane, Ctrl+X: as copy"),
    ("browser open", "Browser pane, Retry with no page open: the pane then waits for ever"),
    ("browser viewport", "Browser pane: its size at every change, the refusal dropped"),
    ("dev.profile.web", "developer builds of the client only (docs/DEV-PROFILE.md)"),
    ("devices.page.act", "no button: the hub sends a browser its device rows without any"),
    ("enterprise", "Settings, Enterprise: not a data/1 method, so the card always says Not signed in"),
    ("home.move", "sidebar, Retry of a move: refused without a word, then the Machines page opens"),
    ("kicad.big", "3D viewer, Load it anyway: refused without a word"),
    ("notify.page.act", "Settings, Notifications: its switches"),
    ("onboard.act", "the first-run tour, which a browser never gets"),
    ("onboard.check", "as onboard.act"),
    ("onboard.view", "asked at every page open, the refusal dropped"),
    ("skill.page", "Settings, Agents: the page says Managed in the desktop app"),
    ("skill.page.act", "no button: skill.page is refused first"),
    ("thread.again", "no such method, and nothing offers it"),
];

/// Offered by the hub in `hello.commands` and `composer.complete`, refused by `composer.run`.
const REFUSED_WORDS: &[&str] = &["/secret"];

/// Every path of this hub the client names: (as it stands in the source up to a parameter, method, a request for it).
const PATHS: &[(&str, &str, &str)] = &[
    ("/assets/favicon-light.svg", "GET", "/assets/favicon-light.svg"),
    ("/assets/favicon.svg", "GET", "/assets/favicon.svg"),
    ("/assets/mesh-worker.js", "GET", "/assets/mesh-worker.js"),
    ("/assets/notify.mp3", "GET", "/assets/notify.mp3"),
    ("/assets/terminal.js", "GET", "/assets/terminal.js"),
    ("/assets/xterm.css", "GET", "/assets/xterm.css"),
    ("/attach", "POST", "/attach?thread=t1&key=k&name=a.png"),
    ("/auth/web/info", "GET", "/auth/web/info"),
    ("/auth/web/poll", "POST", "/auth/web/poll"),
    ("/auth/web/request", "POST", "/auth/web/request"),
    ("/blob/", "GET", "/blob/0000000000000000000000000000000000000000000000000000000000000000"),
    ("/bots/", "GET", "/bots/t1/screen.jpg"),
    ("/browser-download", "GET", "/browser-download?id=d1"),
    ("/file", "GET", "/file?path=%2Fnone"),
    ("/files/get", "GET", "/files/get?thread=t1&path=a.txt"),
    ("/files/zip", "GET", "/files/zip?thread=t1&path=a"),
    ("/ring/audio/", "GET", "/ring/audio/n0123456789abcdef?k=x"),
    ("/solidcraft-web/", "GET", "/solidcraft-web/?thread=t1&path=a.sc"),
    ("/voice/in", "POST", "/voice/in"),
    ("/wasm.html", "GET", "/wasm.html"),
    ("/webimg", "GET", "/webimg?url=x"),
    // the last one: it ends the pairing the others are asked with
    ("/auth/web/logout", "POST", "/auth/web/logout"),
];

/// Of those, the ones the browser listener does not serve.
const REFUSED_PATHS: &[(&str, &str)] = &[
    ("/browser-download", "Browser pane, Download ready: the link leads nowhere"),
    ("/files/zip", "Files, Download as Zip and Download all: the download fails without a word"),
    ("/wasm.html", "only from ?mode=wasm in the address: the demo page, not a page of the hub"),
];

/// In quotes like a path, and none: folders the streamer mode hides, and a word sent to the agent.
const NOT_PATHS: &[&str] = &["/compact", "/home/", "/users/"];

fn web_src() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src") }

/// The client's sources but methods.ts, without comment lines. The demo page (wasm.ts, browser-mode/) has no hub.
fn sources() -> String {
    fn walk(dir: &Path, out: &mut String) {
        let mut all: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
        all.sort();
        for p in all {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            if p.is_dir() {
                if name != "browser-mode" { walk(&p, out) }
            } else if name.ends_with(".ts") && !matches!(name.as_str(), "methods.ts" | "wasm.ts") {
                for line in std::fs::read_to_string(&p).unwrap().lines().filter(|l| !l.trim_start().starts_with(['*', '/'])) { out.push_str(line); out.push('\n') }
            }
        }
    }
    let mut out = String::new();
    walk(&web_src(), &mut out);
    assert!(out.len() > 1_000_000, "the web client's sources were not read");
    out
}

/// The requests of methods.ts: (what it is called here, method, its parameters). A line is `| "name"` or `| ["name", { key: "a" | "b"; key: true }]`;
/// each value of a key is a request of its own.
fn sent(text: &str) -> Vec<(String, String, Value)> {
    let mut out = vec![];
    for line in text.lines().filter_map(|l| l.trim().strip_prefix("| ")) {
        let line = line.trim_end_matches(';');
        if let Some(name) = line.strip_prefix('"').and_then(|l| l.strip_suffix('"')) {
            out.push((name.to_string(), name.to_string(), json!({})));
            continue;
        }
        let Some(shape) = line.strip_prefix("[\"").and_then(|l| l.strip_suffix(" }]")) else { continue };
        let (method, fields) = shape.split_once("\", { ").unwrap_or_else(|| panic!("a line of methods.ts this test cannot read: {line}"));
        let mut made: Vec<(String, Map<String, Value>)> = vec![(method.to_string(), Map::new())];
        for field in fields.split("; ") {
            let (key, values) = field.split_once(": ").unwrap_or_else(|| panic!("a field of methods.ts this test cannot read: {line}"));
            let mut next = vec![];
            for value in values.split(" | ") {
                let (said, value) = match value {
                    "string" => (String::new(), json!("x")),
                    "true" => (String::new(), json!(true)),
                    v => { let v = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or_else(|| panic!("a value of methods.ts this test cannot read: {line}")); (format!(" {v}"), json!(v)) }
                };
                for (name, params) in &made {
                    let mut params = params.clone();
                    params.insert(key.to_string(), value.clone());
                    next.push((format!("{name}{said}"), params));
                }
            }
            made = next;
        }
        out.extend(made.into_iter().map(|(name, params)| (name, method.to_string(), Value::Object(params))));
    }
    out
}

fn list() -> Vec<(String, String, Value)> { sent(&std::fs::read_to_string(web_src().join("methods.ts")).unwrap()) }

/// Every string in quotes of `text` that begins with `start`, up to its end or the first parameter.
fn quoted(text: &str, start: impl Fn(&str) -> bool) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (i, _) in text.match_indices(['"', '\'', '`']) {
        let rest = &text[i + 1..];
        if start(rest) {
            let end = rest.find(|c: char| matches!(c, '"' | '\'' | '`' | '?' | '$' | '\n') || c.is_whitespace()).unwrap_or(rest.len());
            out.insert(rest[..end].to_string());
        }
    }
    out
}

#[test]
fn a_browser_may_send_what_the_web_client_sends() {
    let list = list();
    assert!(list.len() > 150, "methods.ts was not read: {} requests", list.len());
    // `composer.run` is judged by its word: the words have a test of their own
    let refused: BTreeSet<&str> = list.iter().filter(|(_, m, p)| m != "composer.run" && policy(m, p) == Policy::Denied).map(|(n, ..)| n.as_str()).collect();
    let known: BTreeSet<&str> = REFUSED.iter().map(|(n, _)| *n).collect();
    let new: Vec<_> = refused.difference(&known).collect();
    assert!(new.is_empty(), "the hub always refuses a browser {new:?}: do not offer it, or say in REFUSED what the person sees");
    let old: Vec<_> = known.difference(&refused).collect();
    assert!(old.is_empty(), "no longer sent, or allowed now: take {old:?} out of REFUSED");
}

#[test]
fn the_web_clients_list_is_what_its_sources_send() {
    let (text, listed) = (sources(), list().into_iter().map(|(_, m, _)| m).collect::<BTreeSet<_>>());
    let names = quoted(&text, |s| s.starts_with(|c: char| c.is_ascii_lowercase()));
    let unsent: Vec<_> = listed.iter().filter(|m| !names.contains(*m)).collect();
    assert!(unsent.is_empty(), "in methods.ts and nowhere else: {unsent:?}");
    // a name given to `rpc` itself, and any quoted name the policy knows (a helper may stand between)
    let mut missing: BTreeSet<&str> = names.iter().map(String::as_str).filter(|n| n.contains('.') && classify(n, &Value::Null).is_some() && !listed.contains(*n)).collect();
    for call in text.split("rpc").skip(1) {
        let call = if call.starts_with('<') { call.split_once(">(").map_or("", |(_, r)| r) } else { call.strip_prefix('(').unwrap_or("") };
        if let Some((name, _)) = call.trim_start().strip_prefix('"').and_then(|r| r.split_once('"')) { if !listed.contains(name) { missing.insert(name); } }
    }
    assert!(missing.is_empty(), "sent by the web client and not in web/src/methods.ts: {missing:?}");
}

#[test]
fn a_browser_may_run_the_composer_words_the_hub_offers_it() {
    let refused: Vec<&str> = crate::session::slash_args::OWN.iter().map(|s| s.word).filter(|w| policy("composer.run", &json!({"text": w})) == Policy::Denied).collect();
    assert_eq!(refused, REFUSED_WORDS, "a word in the list that does nothing in a browser");
}

#[tokio::test]
async fn the_browser_listener_serves_the_paths_the_web_client_names() {
    use crate::hub::{Cfg, Hub};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let words: BTreeSet<&str> = crate::session::slash_args::OWN.iter().map(|s| s.word).chain(NOT_PATHS.iter().copied()).collect();
    let named: BTreeSet<String> = quoted(&sources(), |s| s.strip_prefix('/').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_lowercase()))).into_iter().filter(|p| !words.contains(p.as_str())).collect();
    assert_eq!(named, PATHS.iter().map(|(p, ..)| p.to_string()).collect::<BTreeSet<_>>(), "the paths in web/src (left) and PATHS (right)");

    let dir = crate::plat::tmp::dir("web-paths");
    std::fs::write(dir.join("token"), "tok").unwrap();
    std::fs::write(dir.join("events.jsonl"), "{\"$\":\"SettingSet\",\"key\":\"web.enabled\",\"value\":\"1\",\"at\":1}\n").unwrap();
    let cfg = Cfg { home: dir.to_path_buf(), version: "0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, std::sync::Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
    let (reg, _routes) = crate::net::start::open(&hub.cfg.home, "127.0.0.1", 0).unwrap();
    let (asked, poll) = reg.browser_request("person@example.com", "Test Browser").unwrap();
    assert!(reg.browser_decide(asked["id"].as_str().unwrap(), true));
    let session = reg.browser_wait("person@example.com", &poll).await.unwrap().unwrap();

    let mut refused = BTreeMap::new();
    for (path, method, target) in PATHS {
        let origin = if *method == "POST" { "Origin: https://desktop.example.test\r\nContent-Length: 2\r\n" } else { "" };
        let raw = format!("{method} {target} HTTP/1.1\r\nHost: desktop.example.test\r\nTailscale-User-Login: person@example.com\r\nCookie: __Host-bp_web={session}\r\n{origin}\r\n{}", if origin.is_empty() { "" } else { "{}" });
        let (mut client, server) = tokio::io::duplex(1 << 20);
        let hub = hub.clone();
        let served = tokio::spawn(async move { crate::net::listener::webingress::serve(hub, server, "desktop.example.test").await });
        client.write_all(raw.as_bytes()).await.unwrap();
        let mut reply = vec![];
        client.read_to_end(&mut reply).await.unwrap();
        let _ = served.await.unwrap();
        let reply = String::from_utf8_lossy(&reply);
        assert!(!reply.contains("\"unpaired\"") && !reply.contains("\"unauthorized\""), "{target} was asked without the pairing: {reply}");
        // a route that has not what was asked for says so in words; no route at all is an empty object
        if reply.starts_with("HTTP/1.1 404 ") && reply.ends_with("\r\n\r\n{}") { refused.insert(*path, *target); }
    }
    assert_eq!(refused.keys().copied().collect::<Vec<_>>(), REFUSED_PATHS.iter().map(|(p, _)| *p).collect::<Vec<_>>(), "the paths no browser gets (left) and REFUSED_PATHS (right)");
}

#[test]
fn a_shape_of_the_list_is_read_as_the_requests_it_stands_for() {
    let got = sent("export type X =\n  | \"thread.open\"\n  | [\"browser\", { op: \"toolbar\"; command: \"back\" | \"tabs\"; new: true }];\n");
    assert_eq!(got.iter().map(|(n, ..)| n.as_str()).collect::<Vec<_>>(), ["thread.open", "browser toolbar back", "browser toolbar tabs"]);
    assert_eq!(got[2].2, json!({"op":"toolbar","command":"tabs","new":true}));
}
