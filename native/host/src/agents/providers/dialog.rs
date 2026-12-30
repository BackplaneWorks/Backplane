//! Agents' dialogs: asks a runner hands the hub that are neither ACP permission requests
//! nor Muse approvals: Pi's and Oh My Pi's extension dialogs, and ACP form elicitations. Each is one envelope line, method `bp/ask`,
//! with what the approval or question card shows and what the answer must be written back as.
//!
//! params: kind "approval" | "question"; proto "pi" (Pi's extension_ui_response) | "elicit" (an ACP elicitation's result); tool (an approval's
//! tool: what "Allow for session" remembers); detail (what the card says); options (a question's choices, one a line); key (an
//! elicitation's field); bool (the answer is yes or no); once, session, deny (an approval's labels). id: the agent's request id, as it came.
//!
//! Also here, shared by the Pi and Oh My Pi drivers: the JSON reading helpers that behave as `J.Json.get_*` (absent or mistyped -> the
//! default) and `jshow`, `J.Json.show` (compact, only `"`, `\` and control characters escaped, a number as written).
use serde_json::{json, Map, Value};

// ---- J.Json reading ----
/// J.Json.get_str: the string at `k`, else `d`.
pub fn gs<'a>(o: &'a Value, k: &str, d: &'a str) -> &'a str { o.get(k).and_then(Value::as_str).unwrap_or(d) }
/// J.Json.get_bool.
pub fn gb(o: &Value, k: &str, d: bool) -> bool { o.get(k).and_then(Value::as_bool).unwrap_or(d) }
/// J.Json.get_obj: the value at `k`, else null.
pub fn go<'a>(o: &'a Value, k: &str) -> &'a Value { o.get(k).unwrap_or(&Value::Null) }
/// J.Json.as_raw of `get`: a number's text as written, a string as it is, else `d`.
pub fn raw(o: &Value, k: &str, d: &str) -> String { match o.get(k) { Some(Value::Number(n)) => n.to_string(), Some(Value::String(s)) => s.clone(), _ => d.to_string() } }
/// J.Json.get_nat: `Nat.read` of the raw text (digits only), else `d`.
pub fn gn(o: &Value, k: &str, d: u64) -> u64 { let r = raw(o, k, ""); if !r.is_empty() && r.bytes().all(|c| c.is_ascii_digit()) { r.parse().unwrap_or(d) } else { d } }
/// J.Json.elems: an array's items, else none.
pub fn elems(o: &Value) -> &[Value] { o.as_array().map(Vec::as_slice).unwrap_or(&[]) }
/// Acp.or: `a` unless it is empty.
pub fn or<'a>(a: &'a str, b: &'a str) -> &'a str { if a.is_empty() { b } else { a } }
/// String.take, by characters.
pub fn take(s: &str, n: usize) -> String { s.chars().take(n).collect() }
/// String.drop, by characters.
pub fn drop(s: &str, n: usize) -> String { s.chars().skip(n).collect() }
/// A number as written (`Json.Num{raw}`); text that is no number becomes 0.
pub fn num(raw: &str) -> Value { serde_json::from_str::<Value>(raw).ok().filter(Value::is_number).unwrap_or_else(|| json!(0)) }

// ---- J.Json.show ----
/// J.Json.show.
pub fn jshow(v: &Value) -> String { crate::state::fam::json::show(v) }
/// An object from pairs, in order (J.Json.obj).
pub fn obj(kvs: Vec<(&str, Value)>) -> Value { let mut m = Map::new(); for (k, v) in kvs { m.insert(k.to_string(), v); } Value::Object(m) }
/// Acp.event: `{"type": ty, ...kvs}` as a line.
pub fn event(ty: &str, kvs: Vec<(&str, Value)>) -> Value { let mut v = vec![("type", json!(ty))]; v.extend(kvs); obj(v) }

// ---- Dlg ----
/// Dlg.line: the envelope for an ask.
pub fn line(id: &Value, kind: &str, proto: &str, kvs: Vec<(&str, Value)>) -> Value {
    let mut p = vec![("kind", json!(kind)), ("proto", json!(proto))]; p.extend(kvs);
    obj(vec![("jsonrpc", json!("2.0")), ("id", id.clone()), ("method", json!("bp/ask")), ("params", obj(p))])
}
/// Dlg.id: the request's id as it came (null when absent).
pub fn id_of(o: &Value) -> Value { o.get("id").cloned().unwrap_or(Value::Null) }
/// Dlg.approval.
pub fn is_approval(p: &Value) -> bool { gs(p, "kind", "") == "approval" }
/// Dlg.tool.
pub fn tool(p: &Value) -> &str { gs(p, "tool", "tool") }
/// Dlg.detail.
pub fn detail(p: &Value) -> &str { gs(p, "detail", "") }
/// Dlg.options.
pub fn options(p: &Value) -> &str { gs(p, "options", "") }
/// Dlg.allows: the person allowed it (once or for the session). Only an allow answers yes: a declined or dismissed approval never runs the tool.
pub fn allows(answer: &str) -> bool { answer == "accept" || answer == "session" }
/// Dlg.yes: a yes-or-no question's answer.
pub fn yes(answer: &str) -> bool { answer == "Yes" || answer == "yes" || allows(answer) }

fn pi_line(id: &Value, kv: (&str, Value)) -> String { jshow(&obj(vec![("type", json!("extension_ui_response")), ("id", id.clone()), kv])) }
/// Dlg.label: the label an approval's answer picks: allow for the session (else once), allow once, or deny.
pub fn label(p: &Value, answer: &str) -> String {
    if answer == "session" { or(gs(p, "session", ""), gs(p, "once", "")).to_string() }
    else if answer == "accept" { gs(p, "once", "").to_string() }
    else { gs(p, "deny", "Deny").to_string() }
}
fn pi_reply(approval: bool, p: &Value, id: &Value, answer: &str) -> String {
    if approval {
        // an approval Pi's extension asked as a confirm: yes or no; one Oh My Pi asked as a select (its choices in once, session, deny): the label the answer picks
        if gs(p, "once", "").is_empty() { pi_line(id, ("confirmed", json!(allows(answer)))) } else { pi_line(id, ("value", json!(label(p, answer)))) }
    } else if answer.is_empty() { pi_line(id, ("cancelled", json!(true))) } // dismissed cancels the dialog
    else if gb(p, "bool", false) { pi_line(id, ("confirmed", json!(yes(answer)))) }
    else { pi_line(id, ("value", json!(answer))) }
}
fn result(id: &Value, r: Value) -> String { jshow(&obj(vec![("jsonrpc", json!("2.0")), ("id", id.clone()), ("result", r)])) }
fn accept(key: &str, v: Value) -> Value { obj(vec![("action", json!("accept")), ("content", obj(vec![(key, v)]))]) }
fn elicit_reply(approval: bool, p: &Value, id: &Value, answer: &str) -> String {
    let key = gs(p, "key", "value");
    if approval { result(id, accept(key, json!(label(p, answer)))) }
    else if answer.is_empty() { result(id, obj(vec![("action", json!("cancel"))])) }
    else if gb(p, "bool", false) { result(id, accept(key, json!(yes(answer)))) }
    else { result(id, accept(key, json!(answer))) }
}
/// Dlg.reply: the agent's line for a parked envelope, once the person answered ("accept", "session", anything else declines; a question's
/// answer is its text, "" when dismissed).
pub fn reply(body: &Value, answer: &str) -> String {
    let p = go(body, "params"); let id = id_of(body);
    if gs(p, "proto", "") == "pi" { pi_reply(is_approval(p), p, &id, answer) } else { elicit_reply(is_approval(p), p, &id, answer) }
}

/// Bp.permit: what the hub does with an envelope. An approval already allowed for the session in this thread (`session_ok`, Perm.session_ok over
/// the open and closed asks) is allowed again at once and the agent's line returned; otherwise it opens an ask (AskOpened kind "approval", or
/// "input" with its choices for a question) and the envelope waits, parked, for the answer (`reply`).
#[derive(Debug, PartialEq)]
pub enum Permit { Reply(String), Open { kind: &'static str, tool: String, detail: String, options: String } }
pub fn permit(envelope: &Value, session_ok: bool) -> Permit {
    let p = go(envelope, "params");
    if is_approval(p) {
        if session_ok { Permit::Reply(reply(envelope, "accept")) }
        else { Permit::Open { kind: "approval", tool: tool(p).into(), detail: detail(p).into(), options: String::new() } }
    } else { Permit::Open { kind: "input", tool: tool(p).into(), detail: detail(p).into(), options: options(p).into() } }
}

/// Driver::ask_info: the card for an envelope (the Open case of `permit`); the actor answers a session-allowed approval itself.
pub fn ask_info(envelope: &Value) -> Option<super::AskInfo> {
    match permit(envelope, false) { Permit::Open { kind, tool, detail, options } => Some(super::AskInfo { kind: kind.into(), tool, detail, options }), Permit::Reply(_) => None }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pi_approval() -> Value { line(&json!("e1"), "approval", "pi", vec![("tool", json!("bash")), ("detail", json!("ls"))]) }

    // law dialog_decline_denies / dialog_dismissed_denies / dialog_session_allows
    #[test] fn dialog_decline_denies() { assert!(!allows("decline")) }

    #[test] fn a_question_answers_its_text_a_yes_no_a_bool_and_a_dismissal_cancels() {
        let q = line(&json!("q"), "question", "pi", vec![("tool", json!("Pi")), ("detail", json!("Sure?")), ("options", json!("Yes\nNo")), ("bool", json!(true))]);
        assert_eq!(reply(&q, "Yes"), r#"{"type":"extension_ui_response","id":"q","confirmed":true}"#);
        assert_eq!(reply(&q, "No"), r#"{"type":"extension_ui_response","id":"q","confirmed":false}"#);
        assert_eq!(reply(&q, ""), r#"{"type":"extension_ui_response","id":"q","cancelled":true}"#);
        let s = line(&json!("s"), "question", "pi", vec![("tool", json!("Pi")), ("options", json!("a\nb"))]);
        assert_eq!(reply(&s, "b"), r#"{"type":"extension_ui_response","id":"s","value":"b"}"#);
    }
    #[test] fn an_approval_allowed_for_the_session_is_allowed_again_and_a_question_always_opens() {
        assert_eq!(permit(&pi_approval(), true), Permit::Reply(r#"{"type":"extension_ui_response","id":"e1","confirmed":true}"#.into()));
        assert_eq!(permit(&pi_approval(), false), Permit::Open { kind: "approval", tool: "bash".into(), detail: "ls".into(), options: String::new() });
        let q = line(&json!("q"), "question", "pi", vec![("tool", json!("Pi")), ("detail", json!("Pick")), ("options", json!("a\nb"))]);
        assert_eq!(permit(&q, true), Permit::Open { kind: "input", tool: "Pi".into(), detail: "Pick".into(), options: "a\nb".into() });
    }
}

/// End to end, stand-ins only: a Pi or Oh My Pi turn through the real actor against a real Hub on a temp home, its log compared event for event with the
/// one the JS hub wrote for the same stand-in (test/agents/prov-pi/fixtures/js-*.jsonl),
/// ids and clocks normalised. Settings and bookkeeping the JS hub also writes are not compared; the thread's messages, turn, activity, asks, session and usage are.
#[cfg(test)]
mod e2e {
    use crate::{agents::{proc::Cli, Agents}, api::Caller, hub::{Cfg, Hub}, presenter::Canned};
    use serde_json::{json, Value};
    use std::{path::Path, sync::Arc, time::{Duration, Instant}};
    const T1: &str = "t1700000001-2";
    const PI: &str = include_str!("../../../../../test/agents/prov-pi/standin-pi.sh");
    const OMP: &str = include_str!("../../../../../test/agents/prov-pi/standin-omp.sh");

    fn dir(name: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("pi-{name}")) }
    fn script(d: &Path, name: &str, body: &str) { let p = d.join(name); crate::plat::tmp::exe(&p, body); }
    /// Ids and clocks: a run of 3+ digits is N, and a hub's own counter after a dash (`m17N-150`, `c9-171`) is S.
    fn digits(s: &str) -> String {
        let b: Vec<char> = s.chars().collect(); let mut o = String::new(); let mut i = 0;
        while i < b.len() {
            if b[i] == '-' && i + 1 < b.len() && b[i + 1].is_ascii_digit() { o.push_str("-S"); i += 1; while i < b.len() && b[i].is_ascii_digit() { i += 1 } continue }
            if b[i].is_ascii_digit() { let mut j = i; while j < b.len() && b[j].is_ascii_digit() { j += 1 } if j - i >= 3 { o.push('N') } else { o.extend(&b[i..j]) } i = j; continue }
            o.push(b[i]); i += 1;
        }
        o
    }
    /// `codex.rs` includes the timestamp in `{id}-{at}-{seq}` and drops the redundant `-{seq}` on `hub_id` (`c{at}-{seq}` vs JS's `c{at}-{seq}-{seq}`):
    /// collapse trailing `-S` runs on `msg`/`act` ids so Rust events and JS hub recordings compare on prefix and shape.
    fn norm_id(s: &str) -> String { let mut d = digits(s); while d.ends_with("-S-S") { d.truncate(d.len() - 2); } d }
    const KEEP: &[&str] = &["MessagePosted", "TurnChanged", "ActivityLogged", "AskOpened", "AskClosed", "SessionSet", "UsageSet", "TurnUsage", "PendingChanged"];
    fn core(ev: &[Value]) -> Vec<String> {
        ev.iter().filter(|e| !crate::agents::snapguard::is_guard_event(e) && KEEP.contains(&e["$"].as_str().unwrap_or("")) && e["thread"].as_str().map_or(true, |t| t == T1) && !(e["$"] == "MessagePosted" && e["role"] == "user" && false))
            .map(|e| {
                let mut e = e.clone();
                if let Some(o) = e.as_object_mut() {
                    o.remove("at");
                    for k in ["msg", "act"] {
                        if let Some(Value::String(s)) = o.get(k) { let n = norm_id(s); o.insert(k.into(), Value::String(n)); }
                    }
                }
                digits(&e.to_string())
            }).collect()
    }
    /// One scene: provider, stand-in, runtime, message, the answer to give an ask (None: no ask), the JS hub's events.
    async fn scene(prov: &str, standin: &str, runtime: &str, msg: &str, answer: Option<&str>, js: &str) {
        let sd = dir(&format!("{prov}-{runtime}-bin")); script(&sd, prov, standin);
        for n in ["claude", "codex", "grok", "muse", "pi", "omp"] { if n != prov { script(&sd, n, "#!/bin/sh\nexit 1\n") } }
        let home = dir(&format!("{prov}-{runtime}-{}-home", msg.len())); let work = dir(&format!("{prov}-{runtime}-{}-work", msg.len()));
        let log = format!("{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"fixture\",\"root\":{},\"at\":1700000000}}\n{{\"$\":\"ThreadCreated\",\"id\":\"{T1}\",\"project\":\"p1\",\"title\":\"Fixture 0\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"{prov}\",\"model\":\"\",\"at\":1700000001}}\n{{\"$\":\"ModesSet\",\"id\":\"{T1}\",\"runtime\":\"{runtime}\",\"interaction\":\"default\",\"model\":\"\",\"at\":1700000002}}\n",
            serde_json::to_string(&work.to_string_lossy()).unwrap());
        std::fs::write(home.join("events.jsonl"), log).unwrap();
        let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
        let ag = Agents::start_with(hub.clone(), Cli::standin(&sd)).await.unwrap();
        let from = hub.store.len();
        let rpc = |m: &'static str, p: Value| { let hub = hub.clone(); async move { let h = hub.rpc_for(m).expect("handler"); h.call(&hub, &Caller { gen: "1".into(), client: 1 }, &json!(7), m, &p).await.remove(0) } };
        let events = || { let hub = hub.clone(); async move { hub.store.range(from, usize::MAX).unwrap().iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect::<Vec<_>>() } };
        assert_eq!(rpc("turn.start", json!({"thread":T1,"text":msg})).await["ok"], true);
        let wait = |f: fn(&[Value]) -> bool| { let events = events.clone(); async move { let end = Instant::now() + Duration::from_secs(30); loop { let ev = events().await; if f(&ev) || Instant::now() > end { return ev } tokio::time::sleep(Duration::from_millis(50)).await } } };
        if let Some(a) = answer {
            let ev = wait(|ev| ev.iter().any(|e| e["$"] == "AskOpened")).await;
            let id = ev.iter().find(|e| e["$"] == "AskOpened").unwrap_or_else(|| panic!("the ask opened; events so far: {:?}", ev))["id"].clone();
            assert_eq!(rpc("ask.answer", json!({"id":id,"answer":a})).await["ok"], true);
        }
        let ev = wait(|ev| ev.iter().any(|e| e["$"] == "TurnChanged" && (e["state"] == "completed" || e["state"] == "failed"))).await;
        tokio::time::sleep(Duration::from_millis(800)).await; let ev = if ev.is_empty() { ev } else { events().await }; ag.shutdown();
        let want: Vec<Value> = js.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        let (g, w) = (core(&ev), core(&want));
        eprintln!("rust events for {prov} {msg:?}:\n{}", g.join("\n"));
        for (i, (a, b)) in g.iter().zip(w.iter()).enumerate() { assert_eq!(a, b, "event {i} of {} (rust) / {} (js)", g.len(), w.len()) }
        assert_eq!(g.len(), w.len(), "counts; extra rust: {:?}; extra js: {:?}", g.iter().skip(w.len()).collect::<Vec<_>>(), w.iter().skip(g.len()).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(&home);
    }
    macro_rules! fx { ($n:literal) => { include_str!(concat!("../../../../../test/agents/prov-pi/fixtures/", $n)) } }
    /// A dialog of Pi's or Oh My Pi's put away: its extension reads "cancelled", which says nothing to the model, so the model is told in words, once.
    #[tokio::test(flavor = "multi_thread")] async fn a_dismissed_dialog_is_cancelled_and_its_agent_is_told_to_go_on() {
        const OMP_ASK: &str = "#!/bin/sh\nsay() { printf '%s\\n' \"$1\"; }\nsay '{\"type\":\"ready\"}'\nwhile IFS= read -r line; do\n  echo \"IN $line\" >> \"$FAKE_LOG\"\n  case \"$line\" in\n    *'\"type\":\"get_state\"'*) say '{\"id\":\"1\",\"type\":\"response\",\"command\":\"get_state\",\"success\":true,\"data\":{\"sessionId\":\"o1\",\"messageCount\":0}}' ;;\n    *zqquest*) say '{\"type\":\"extension_ui_request\",\"id\":\"x1\",\"method\":\"select\",\"title\":\"Which branch?\",\"options\":[\"main\",\"dev\"]}'; IFS= read -r resp; echo \"IN $resp\" >> \"$FAKE_LOG\"; say '{\"type\":\"prompt_result\",\"status\":\"aborted\"}' ;;\n    *'\"type\":\"prompt\"'*) say '{\"type\":\"prompt_result\",\"status\":\"completed\"}' ;;\n  esac\ndone\n";
        for (prov, body) in [("pi", PI), ("omp", OMP_ASK)] {
            let (sd, home, work) = (dir(&format!("{prov}-dismiss-bin")), dir(&format!("{prov}-dismiss-home")), dir(&format!("{prov}-dismiss-work")));
            let heard = sd.join("heard.log"); script(&sd, prov, &body.replacen('\n', &format!("\nFAKE_LOG='{}'\n", heard.display()), 1));
            let log = format!("{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"fixture\",\"root\":{},\"at\":1700000000}}\n{{\"$\":\"ThreadCreated\",\"id\":\"{T1}\",\"project\":\"p1\",\"title\":\"Fixture 0\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"{prov}\",\"model\":\"\",\"at\":1700000001}}\n",
                serde_json::to_string(&work.to_string_lossy()).unwrap());
            std::fs::write(home.join("events.jsonl"), log).unwrap();
            let hub = Hub::start(Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(Canned { reply: json!({}) })).await.unwrap();
            let ag = Agents::start_with(hub.clone(), Cli::standin(&sd)).await.unwrap();
            let events = || hub.store.range(0, usize::MAX).unwrap().iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()).collect::<Vec<_>>();
            let words = || std::fs::read_to_string(&heard).unwrap_or_default();
            let h = hub.rpc_for("turn.start").expect("handler");
            assert_eq!(h.call(&hub, &Caller { gen: "1".into(), client: 1 }, &json!(7), "turn.start", &json!({"thread":T1,"text":"zqquest"})).await.remove(0)["ok"], true);
            let end = Instant::now() + Duration::from_secs(30);
            let id = loop { if let Some(e) = events().iter().find(|e| e["$"] == "AskOpened") { break e["id"].as_str().unwrap().to_string() } assert!(Instant::now() < end, "{prov}: no card"); tokio::time::sleep(Duration::from_millis(50)).await };
            ag.answer(&id, "").await.unwrap(); ag.answer(&id, "").await.unwrap();
            assert_eq!(events().iter().filter(|e| e["$"] == "AskClosed" && e["id"] == id.as_str() && e["answer"] == "").count(), 1, "{prov}: closed at once, once");
            while !words().contains("The person dismissed this question") { assert!(Instant::now() < end, "{prov}: never told; it heard {}", words()); tokio::time::sleep(Duration::from_millis(50)).await }
            tokio::time::sleep(Duration::from_millis(500)).await;
            let w = words(); assert!(w.contains(r#""cancelled":true"#), "{prov}: {w}");
            assert_eq!(w.matches("The person dismissed this question").count(), 1, "{prov}: {w}"); assert!(w.contains("not approval") && w.contains("Which branch?"), "{prov}: {w}");
            ag.shutdown();
        }
    }
    #[tokio::test(flavor = "multi_thread")] async fn pi_turn_matches_the_js_hub() { scene("pi", PI, "full-access", "hello pi", None, fx!("js-pi-turn.jsonl")).await }
    #[tokio::test(flavor = "multi_thread")] async fn pi_declined_tool_matches_the_js_hub() { scene("pi", PI, "approval-required", "zqask go", Some("decline"), fx!("js-pi-askdeny.jsonl")).await }
    #[tokio::test(flavor = "multi_thread")] async fn omp_turn_matches_the_js_hub() { scene("omp", OMP, "full-access", "hello omp", None, fx!("js-omp-turn.jsonl")).await }
    #[tokio::test(flavor = "multi_thread")] async fn omp_declined_tool_matches_the_js_hub() { scene("omp", OMP, "approval-required", "zqask go", Some("decline"), fx!("js-omp-askdeny.jsonl")).await }
}
