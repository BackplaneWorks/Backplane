//! What the web client asks of the hub, held against what the hub lets a paired browser do: every request of web/src/methods.ts through the real
//! policy, every path the client names through the real browser listener, and every composer word the hub offers. A request that is always refused
//! is a button that does nothing, so it stands here with its reason or the test fails. An entry that is no longer sent, or no longer refused, fails too.
use super::{classify, policy, Policy};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Sent today and always refused: (the request as methods.ts writes it, why it stands here).
const REFUSED: &[(&str, &str)] = &[
    ("dev.profile.web", "developer builds of the client only (docs/DEV-PROFILE.md)"),
    ("notify.page.act", "Settings, Notifications: the sound and its volume; the page says why under the rows"),
    ("onboard.act", "the first-run setup, which a browser never gets"),
    ("onboard.view", "asked at every page open, the refusal dropped"),
];

/// The composer's words `composer.run` refuses a browser: it gets them marked in `hello.commands` and not at all from `composer.complete`.
const REFUSED_WORDS: &[&str] = &["/secret"];

/// Every path of this hub the client names: (as it stands in the source up to a parameter, method, a request for it).
const PATHS: &[(&str, &str, &str)] = &[
    ("/assets/addproject.js", "GET", "/assets/addproject.js"),
    ("/assets/cat-lounge.js", "GET", "/assets/cat-lounge.js"),
    ("/assets/editor.js", "GET", "/assets/editor.js"),
    ("/assets/favicon-light.svg", "GET", "/assets/favicon-light.svg"),
    ("/assets/favicon.svg", "GET", "/assets/favicon.svg"),
    ("/assets/favorite-models-menu.js", "GET", "/assets/favorite-models-menu.js"),
    ("/assets/model-deck-sheet.js", "GET", "/assets/model-deck-sheet.js"),
    ("/assets/mesh-worker.js", "GET", "/assets/mesh-worker.js"),
    ("/assets/mgmt.js", "GET", "/assets/mgmt.js"),
    ("/assets/notify.mp3", "GET", "/assets/notify.mp3"),
    ("/assets/onboard.js", "GET", "/assets/onboard.js"),
    ("/assets/settings.js", "GET", "/assets/settings.js"),
    ("/assets/swarm.js", "GET", "/assets/swarm.js"),
    ("/assets/terminal.js", "GET", "/assets/terminal.js"),
    ("/assets/tool-", "GET", "/assets/tool-kicad.svg"),
    ("/assets/usage-chart.js", "GET", "/assets/usage-chart.js"),
    ("/assets/usage-popover.js", "GET", "/assets/usage-popover.js"),
    ("/assets/viewer-pane.js", "GET", "/assets/viewer-pane.js"),
    ("/assets/viewer-pane.css", "GET", "/assets/viewer-pane.css"),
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
    let marked = |v: &Value| v.as_array().unwrap().iter().filter(|w| w["refused"] == true).map(|w| w["word"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let words = super::browser_words(crate::session::composer::words());
    assert_eq!(marked(&words), REFUSED_WORDS);
    assert!(marked(&crate::session::composer::words()).is_empty(), "the phones and the desktop get the words as they are");
    let all = words.as_array().unwrap().iter().map(|w| json!({"word": w["word"]})).chain([json!({"word":"claude/opus"}), json!({"word":"/work/test"})]).collect::<Vec<_>>();
    let offered = super::browser_complete(json!({"items": all, "hint": ""}));
    let offered: Vec<&str> = offered["items"].as_array().unwrap().iter().map(|i| i["word"].as_str().unwrap()).collect();
    assert_eq!(offered.len(), all.len() - REFUSED_WORDS.len(), "{offered:?}");
    for w in offered.iter().filter(|w| crate::session::slash_args::lookup(w).is_some()) {
        assert_ne!(policy("composer.run", &json!({"text": w})), Policy::Denied, "{w}: offered to a browser and refused");
    }
}

#[tokio::test]
async fn the_browser_listener_serves_the_paths_the_web_client_names() {
    use crate::hub::{Cfg, Hub};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let words: BTreeSet<&str> = crate::session::slash_args::OWN.iter().map(|s| s.word).chain(NOT_PATHS.iter().copied()).collect();
    let text = sources();
    // `assetUrl("terminal.js")` names a file beside the running script: /assets/~<hash>/terminal.js, which is served as /assets/terminal.js is
    let beside = text.split("assetUrl(\"").skip(1).filter_map(|r| r.split_once('"')).map(|(name, _)| format!("/assets/{name}"));
    // and so does `chunk<What>("onboard.js")` (lazy-chunk.ts), which asks for the file when it is first needed
    let lazy = text.split("chunk<").skip(1).filter_map(|r| r.lines().next()?.split_once(">(\"")?.1.split_once('"')).map(|(name, _)| format!("/assets/{name}"));
    let named: BTreeSet<String> = quoted(&text, |s| s.strip_prefix('/').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_lowercase()))).into_iter().filter(|p| !words.contains(p.as_str())).chain(beside).chain(lazy).collect();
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

// ---- the phones ---------------------------------------------------------------------------------------------------------------
// A paired phone is not judged by the browser's policy: what it sends either has an arm in data/*.rs or is refused as unknown. And a button whose word
// the hub made up itself (a prompt's, a menu's) is sent back as that word, so the request it goes to has to take it.
// Both lists hold what was refused when the test was written; an entry whose repair has landed may go.

/// Sent by a phone app, and no request of the hub's.
const PHONE_REFUSED: &[(&str, &str)] = &[("thread.restore", "Restore to before this, on the person's own message: the refusal as text, nothing restored")];

/// Handed out by the hub and refused by the request it goes to: (request, word, what the person sees).
const WORDS_REFUSED: &[(&str, &str, &str)] = &[
    ("thread.budget", "budget-raise", "Usage sheet: nothing on a phone, the refusal in a browser"),
    ("thread.budget", "budget-unlimited", "as budget-raise"),
    ("thread.budget", "budget-default", "as budget-raise"),
    ("thread.budget", "budget-stop", "the browser's pause card"),
    ("thread.quota", "quota-continue", "the browser's pause card"),
    ("thread.quota", "quota-stop", "as quota-continue"),
    ("thread.act", "file", "thread menu, Move to folder…"),
    ("thread.act", "unfile", "thread menu, Remove from folder"),
];
/// Of the thread menu's words, those the phones answer with a list of their own (SectionMenu.swift and DataSections.kt `isMove`).
const PHONE_LISTS: &[&str] = &["move", "move_machine"];

/// The files of `dir` that end in `end`, their comment lines left out, as one text.
fn code_of(dir: &Path, end: &str, out: &mut String) {
    let mut all: Vec<_> = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())).map(|e| e.unwrap().path()).collect();
    all.sort();
    for p in all {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if p.is_dir() { if name != "Tests" { code_of(&p, end, out) } }
        else if name.ends_with(end) { for line in std::fs::read_to_string(&p).unwrap().lines().filter(|l| !l.trim_start().starts_with(['*', '/'])) { out.push_str(line); out.push('\n') } }
    }
}

/// The text between the quote that opens at the start of `s` and the next one, and what follows it.
fn in_quotes(s: &str) -> Option<(&str, &str)> { s.strip_prefix('"')?.split_once('"') }
fn is_name(s: &str) -> bool { s.starts_with(|c: char| c.is_ascii_lowercase()) && s.chars().all(|c| c.is_ascii_alphabetic() || c == '.' || c == '_') }

#[test]
fn the_hub_knows_every_request_the_phone_apps_send() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // the arms of the data API's matches: a name before `|`, `=>` or `if`, or after `|`; and the families (`m if m.starts_with("clone.")`)
    let (mut hub, mut known, mut families) = (String::new(), BTreeSet::new(), vec![]);
    let mut files: Vec<_> = std::fs::read_dir(root.join("native/host/src/data")).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    for f in files.iter().filter(|f| { let n = f.file_name().unwrap().to_string_lossy(); n.ends_with(".rs") && !n.contains("test") && !n.contains("webpolicy") }) {
        for line in std::fs::read_to_string(f).unwrap().lines().filter(|l| !l.trim_start().starts_with("//")) { hub.push_str(line); hub.push('\n') }
    }
    for (i, _) in hub.match_indices('"') {
        let Some((name, after)) = in_quotes(&hub[i..]) else { continue };
        if !is_name(name) { continue }
        let (before, after) = (hub[..i].trim_end(), after.trim_start());
        if after.starts_with('|') || after.starts_with("=>") || after.starts_with("if ") || before.ends_with('|') { known.insert(name); }
        if name.ends_with('.') && before.ends_with("starts_with(") { families.push(name); }
    }
    assert!(known.len() > 300 && families.contains(&"clone."), "the data API's arms were not read: {} names, {families:?}", known.len());

    let mut new = vec![];
    for (app, dir, end) in [("iPhone", "mobile/ios", ".swift"), ("Android", "mobile/android/app/src/main", ".kt")] {
        let mut text = String::new();
        code_of(&root.join(dir), end, &mut text);
        let sent: BTreeSet<&str> = text.match_indices("call(").filter_map(|(i, m)| in_quotes(text[i + m.len()..].trim_start())).map(|(n, _)| n).filter(|n| n.contains('.') && is_name(n)).collect();
        assert!(sent.len() > 150, "the {app} app's sources were not read: {} requests", sent.len());
        new.extend(sent.into_iter().filter(|n| !known.contains(n) && !families.iter().any(|f| n.starts_with(f)) && !PHONE_REFUSED.iter().any(|(k, _)| k == n)).map(|n| format!("{app} {n}")));
    }
    assert!(new.is_empty(), "no request of the hub's: {new:?}. Give it an arm in data/, or say in PHONE_REFUSED what the person sees");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_takes_the_words_the_hub_puts_on_its_buttons() {
    use crate::agents::{budget, quota, Agents};
    use crate::hub::{Cfg, Conn, Hub};
    use crate::present::sections::{FOLDER_DEF, FOLDER_NAME, FOLDER_OF};
    let (home, bin) = (crate::plat::tmp::dir("phone-words"), crate::plat::tmp::dir("phone-words-bin"));
    std::fs::write(home.join("token"), "tok").unwrap();
    std::fs::write(home.join("events.jsonl"), concat!(
        r#"{"$":"ProjectCreated","id":"p1","title":"alpha","root":"/tmp/alpha","at":1700000000}"#, "\n",
        r#"{"$":"ThreadCreated","id":"t1","project":"p1","title":"First","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1700000010}"#, "\n")).unwrap();
    let cfg = Cfg { home: home.to_path_buf(), version: "0".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() };
    let hub = Hub::start(cfg, std::sync::Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
    let agents = Agents::start_with(hub.clone(), crate::agents::proc::Cli::standin(&bin)).await.unwrap();
    let pol = crate::statehost::start_unshared(hub.clone());
    for _ in 0..500 { if pol.booted() { break } tokio::time::sleep(std::time::Duration::from_millis(10)).await; }

    let mut words: Vec<(&str, String, Value)> = vec![];
    let mut take = |m: &'static str, v: Value| for b in v["buttons"].as_array().unwrap_or_else(|| panic!("{m} hands out no buttons: {v}")) { words.push((m, b["action"].as_str().unwrap().to_string(), b["value"].clone())) };
    take("thread.budget", budget::picture(&budget::paused_value(6, 5, 1), "0.000000005", "", 6));
    take("thread.budget", budget::usage_summary("5", "10", 0));
    take("thread.quota", quota::picture(&json!({"window":"five_hour","used_pct":95,"resets_at":0,"at":1}).to_string(), "90", "", "", 1, &|_| String::new()));
    // the thread menu, of a thread in a folder: a phone sends the row's own id
    let rows = |v: &Value| v["sections"].as_array().unwrap().iter().flat_map(|x| x["rows"].as_array().cloned().unwrap_or_default()).collect::<Vec<_>>();
    let key = rows(&crate::data::sidebar_sections_at(&hub, &json!({"open":[]}), 1_700_000_050).unwrap()).iter().find(|r| r["title"] == "alpha").unwrap()["key"].as_str().unwrap().to_string();
    for (k, v) in [(format!("{FOLDER_DEF}f1"), json!({"p":key,"at":1}).to_string()), (format!("{FOLDER_NAME}f1"), "Power".into()), (format!("{FOLDER_OF}t1"), "f1".into())] {
        hub.commit(&json!({"$":"SettingSet","key":k,"value":v,"at":1_700_000_040})).await.unwrap();
    }
    let all = rows(&crate::data::sidebar_sections_at(&hub, &json!({"open":[]}), 1_700_000_050).unwrap());
    let filed = all.iter().flat_map(|r| r["folders"].as_array().cloned().unwrap_or_default()).flat_map(|f| f["threads"].as_array().cloned().unwrap_or_default()).next().expect("the thread is in its folder");
    for item in filed["menu"].as_array().unwrap() {
        let id = item["id"].as_str().unwrap();
        if !PHONE_LISTS.contains(&id) { words.push(("thread.act", id.to_string(), Value::Null)) }
    }
    assert!(words.iter().any(|w| w.1 == "budget-default") && words.iter().any(|w| w.1 == "quota-stop") && words.iter().any(|w| w.1 == "unfile"), "{words:?}");

    let mut c = Conn { local_view_socket: false, sent: vec![], client: 0, gen: String::new(), view_id: String::new(), target: Value::Null, cbor: false, lastrev: 0 };
    let mut new = vec![];
    for (m, word, value) in &words {
        let r = crate::data::ext::call(&hub, &mut c, m, &json!({"thread":"t1","action":word,"value":value}), false).await.unwrap();
        // the request does not know the word; any other answer (the thread's own commands are not started here) is about something else
        let refused = r.as_ref().is_err_and(|e| e.to_string().contains("action:"));
        if refused && !WORDS_REFUSED.iter().any(|(q, w, _)| q == m && w == word) { new.push(format!("{m} {word}: {r:?}")) }
    }
    agents.shutdown();
    assert!(new.is_empty(), "the hub refuses its own buttons: {new:#?}");
}
