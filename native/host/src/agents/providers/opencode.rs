//! opencode over ACP (`env OPENCODE_CONFIG_CONTENT=... opencode acp`): src/core/opencode (Ocp.*, Ocm.*) and server's Oc.*.
//! Grok's translator (acp.rs) with what opencode does its own way: session/resume (no replay), a lost session opened afresh and told once
//! (a `notice` shape), a tool call logged once at its first tool_call_update named by what it works on, the thread's model set on the session
//! (ids 5 fresh / 15 resumed) before the prompt, opencode's own failure hints. Request ids: 1 initialize, 2 session/new or resume, 7 session/new
//! after a lost session, 5/15 the model, 3 the prompt.
use super::acp::{self, Acp, AcpTurn, Out};
use super::{Driver, Made, Reaction, TurnIn};
use serde_json::{json, Map, Value};

#[derive(Clone, Debug, Default)]
pub struct OcpTurn { pub acp: AcpTurn, pub model: String }

/// Ocp.picked: "" and "default" are opencode's own.
pub fn picked(m: &str) -> bool { !m.is_empty() && m != "default" }
fn set_model(id: u64, sid: &str, model: &str) -> String { acp::rpc(id, "session/set_config_option", json!({"sessionId":sid,"configId":"model","value":model})) }
fn new_rpc(id: u64, cwd: &str, mcp: Value) -> String { acp::rpc(id, "session/new", json!({"cwd":cwd,"mcpServers":mcp})) }
/// Ocp.open: a new session, or the thread's own resumed.
pub fn open(t: &AcpTurn) -> String {
    if t.session.is_empty() { new_rpc(2, &t.cwd, t.servers()) } else { acp::rpc(2, "session/resume", json!({"sessionId":t.session,"cwd":t.cwd,"mcpServers":t.servers()})) }
}
/// Ocp.rel: a path in the thread's folder, from it.
pub fn rel(cwd: &str, p: &str) -> String {
    if cwd.is_empty() { return p.into() }
    // Windows: the folder as the agent may write it too (C:/x, or /c/x from Git's shell)
    for c in crate::plat::fs::path_forms(cwd) { if p.starts_with(&format!("{c}/")) { return p[c.len() + 1..].to_string() } }
    p.into()
}

fn signin(low: &str) -> bool { low.contains("auth") || low.contains("login") || low.contains("no models are available") || low.contains("api key") }
/// Ocp.hint: the reason, and how to fix it when that is known.
pub fn hint(msg: &str) -> String {
    let low = msg.to_lowercase();
    if low.contains("model not found") { format!("{msg} (pick another opencode model in the composer)") }
    else if low.contains("insufficient account funds") { format!("{msg} (the model's provider refused for its account's balance or quota: top it up, or pick another opencode model in the composer)") }
    else if low.contains("provider authentication required") { format!("{msg} (the model's provider refused opencode's sign-in, as an expired OAuth sign-in does: run `opencode auth login` for that provider; with no model picked, opencode's configured default agent chose it)") }
    else if signin(&low) { format!("{msg} (sign in once with `opencode auth login`)") } else { msg.into() }
}
/// Ocp.lost: opencode no longer has the session, or it was made in another folder.
pub fn lost(msg: &str) -> bool { msg.contains("session not found") || msg.contains("does not belong to cwd") }
fn fail(a: &mut Acp, msg: &str, cwd: &str) -> Out {
    a.done = true;
    let mut shapes = a.flush_pending(cwd);
    shapes.push(acp::failed(&hint(msg)));
    Out { send: vec![], shapes }
}
fn err(o: &Value) -> String { acp::error(o, "opencode failed") }

fn opened(fresh: bool, a: &mut Acp, t: &OcpTurn, sid: &str) -> Out {
    a.sid = sid.into();
    let next = if picked(&t.model) { set_model(if fresh { 5 } else { 15 }, sid, &t.model) } else { acp::say(fresh, &t.acp, sid) };
    Out { send: vec![next], shapes: vec![acp::event("thread.started", json!({"thread_id":sid}))] }
}
/// Ocp.renewed.msg
pub fn renewed_msg(old: &str) -> String { format!("opencode could not resume its session {old}, so it started a new one without the earlier conversation. This thread's history in Backplane is kept.") }

fn reply(a: &mut Acp, t: &OcpTurn, o: &Value) -> Out {
    let ok = o.get("error").map_or(true, Value::is_null); let id = acp::num_id(o);
    let sid_of = |d: &str| o.get("result").and_then(|r| r.get("sessionId")).and_then(Value::as_str).unwrap_or(d).to_string();
    match (id, ok) {
        (1, true) => Out { send: vec![open(&t.acp)], shapes: vec![] },
        (2, true) => { let sid = sid_of(&t.acp.session); opened(t.acp.session.is_empty(), a, t, &sid) }
        (2, false) => if !t.acp.session.is_empty() && lost(&err(o)) { Out { send: vec![new_rpc(7, &t.acp.cwd, t.acp.servers())], shapes: vec![] } } else { fail(a, &err(o), &t.acp.cwd) },
        (5, true) | (15, true) => Out { send: vec![acp::say(id == 5, &t.acp, &a.sid)], shapes: vec![] },
        (5, false) | (15, false) => fail(a, &format!("opencode refused the model {}: {}", t.model, err(o)), &t.acp.cwd),
        (7, true) => { let sid = sid_of(""); let mut r = opened(true, a, t, &sid); r.shapes.push(acp::event("notice", json!({"message":renewed_msg(&t.acp.session)}))); r }
        (3, true) => Out { send: vec![], shapes: acp::finished_with_in(a, o.get("result").unwrap_or(&Value::Null), &t.acp.cwd) },
        (_, false) => fail(a, &err(o), &t.acp.cwd),
        _ => Out::default(),
    }
}

/// Ocp.say.k: the tool's title (a shell's is its command) and what it works on, unless the title already says it.
pub fn say_k(title: &str, what: &str) -> String { if what.is_empty() || title.contains(what) { title.into() } else { format!("{title} {what}") } }

/// Ocp.line: one line from opencode.
pub fn line(a: &mut Acp, t: &OcpTurn, o: &Value) -> Out {
    if !o.is_object() { return Out::default() }
    if acp::s(o, "method").is_empty() { return reply(a, t, o) }
    acp::request_opts(a, &t.acp, o, true)
}

/// Oc.perm / Oc.config / Oc.args: the model and permissions as config (no flag takes them).
pub fn config(model: &str, runtime: &str) -> String {
    let perm = match runtime { "approval-required" => "ask", "auto-accept-edits" => "edit", _ => "allow" };
    let mut m = Map::new(); if picked(model) { m.insert("model".into(), json!(model)); }
    m.insert("permission".into(), json!({"edit": if perm == "ask" { "ask" } else { "allow" }, "bash": if perm == "allow" { "allow" } else { "ask" }, "webfetch": if perm == "allow" { "allow" } else { "ask" }}));
    Value::Object(m).to_string()
}
pub const GONE: &str = "opencode exited before the turn ended (is it signed in? run `opencode auth login`)";
pub const INSTALL: &str = "Install opencode (https://opencode.ai), then sign in with `opencode auth login`.";

pub struct OcDriver { pub turn: OcpTurn, pub a: Acp }
impl OcDriver { pub fn new() -> OcDriver { OcDriver { turn: OcpTurn::default(), a: Acp::new() } } }
impl Driver for OcDriver {
    fn argv(&self, _: &TurnIn) -> Vec<String> { vec!["acp".into()] }
    fn env(&self, a: &TurnIn) -> Vec<(String, String)> { vec![("OPENCODE_CONFIG_CONTENT".into(), config(&a.model, &a.runtime))] }
    fn start(&mut self, a: &TurnIn) -> Vec<String> {
        self.turn = OcpTurn { acp: AcpTurn { cwd: a.cwd.clone(), mcp: a.mcp_url.clone(), prompt: a.prompt.clone(), text: a.text.clone(), session: a.session.clone(), ask: super::grok::asks(&a.runtime), servers: a.mcp.acp.clone() , model: String::new() }, model: a.model.clone() };
        vec![acp::init()]
    }
    fn on_line(&mut self, l: &Value) -> Reaction { let o = line(&mut self.a, &self.turn, l); Reaction { send: o.send, shapes: o.shapes } }
    fn ask_info(&self, r: &Value) -> Option<super::AskInfo> { acp::ask_of(r) }
    fn answer(&mut self, r: &Value, answer: &str) -> Vec<String> { acp::answer_of(r, answer) }
    fn ends_on_turn_end(&self) -> bool { true }
    fn exit_why(&self, _code: i32) -> Option<String> { Some(GONE.into()) } // Proto.gone; the actor adds (exit N | signal N), OOM wording and the stderr tail (Exit.say)
    fn install_hint(&self) -> Option<String> { Some(INSTALL.into()) }
}
pub fn driver(provider: &str) -> Option<Made> { if provider == "opencode" { Some(Made { cli: "opencode", driver: Box::new(OcDriver::new()) }) } else { None } }

// ---- Models (Ocm.*): what Settings and the picker show ----
fn cols(l: &str) -> Vec<&str> { l.split('\t').collect() }
fn mid(l: &str) -> &str { cols(l)[0] }
fn mrest(l: &str) -> String { cols(l)[1..].join(" ") }
/// Ocm.model: "provider/model", a name after a tab allowed.
pub fn is_model(l: &str) -> bool { !l.starts_with('!') && mid(l).contains('/') && !mid(l).contains(' ') }
/// Ocm.models
pub fn models(out: &str) -> Vec<String> { out.lines().filter(|l| is_model(l)).map(|l| mid(l).to_string()).collect() }
/// Ocm.labels: a label per model that has a name.
pub fn labels(out: &str) -> Value {
    let mut m = Map::new(); m.insert("default".into(), json!("opencode's configured default"));
    for l in out.lines().filter(|l| is_model(l) && !mrest(l).is_empty()) { m.insert(mid(l).into(), json!(mrest(l))); }
    Value::Object(m)
}
fn failed_line(out: &str) -> &str { out.lines().find(|l| l.starts_with("!exit ")).unwrap_or("") }
/// Ocm.why: why listing failed, from "!exit <code>\t<said>".
pub fn why(f: &str) -> String {
    let rest = &f[6.min(f.len())..]; let c = mid(rest); let said = mrest(rest).trim().to_string();
    if matches!(c, "124" | "137" | "143") { "timed out listing models".into() } else { format!("could not list models (`opencode models` exited {c}{})", if said.is_empty() { String::new() } else { format!(": {said}") }) }
}
/// Ocm.auth: the sign-ins opencode keeps, "OpenAI (OAuth)" each.
pub fn auth(out: &str) -> Vec<String> {
    out.lines().filter(|l| l.starts_with("!auth\t")).map(|l| { let r = &l[6..]; let rs = mrest(r); format!("{}{}", mid(r), if rs.is_empty() { String::new() } else { format!(" ({rs})") }) }).collect()
}
fn count(n: usize) -> String { format!("{n} {}", if n == 1 { "model" } else { "models" }) }
/// Ocm.state: the models and sign-ins, or why there are none.
pub fn state(out: &str) -> String {
    let f = failed_line(out); if !f.is_empty() { return why(f) }
    let n = models(out).len(); let xs = auth(out);
    if n == 0 { "lists no models: sign in with `opencode auth login`".into() } else { format!("{} · {}", count(n), if xs.is_empty() { "no sign-ins".to_string() } else { format!("sign-ins: {}", xs.join(", ")) }) }
}
/// Ocm.problem: the problem alone ("" when models were listed).
pub fn problem(out: &str) -> String { if models(out).is_empty() { state(out) } else { String::new() } }
/// Ocm.cli: the line Settings shows ("" when opencode is not installed).
pub fn cli(version: &str, out: &str) -> String { if version.is_empty() { String::new() } else { format!("{version} · {}", state(out)) } }
/// Ocm.about
pub fn about(version: &str, out: &str) -> Value { json!({"cli":cli(version, out),"version":version,"labels":labels(out),"error": if version.is_empty() { String::new() } else { problem(out) }}) }
/// Ocm.patch: the models info with opencode's part read again; every other key (and every other provider's about) kept.
pub fn patch(j: &Value, out: &str) -> Value {
    let mut m = Map::new(); if let Some(o) = j.as_object() { for (k, v) in o { if k != "opencode" && k != "about" { m.insert(k.clone(), v.clone()); } } }
    m.insert("opencode".into(), json!(models(out)));
    let mut ab = Map::new(); if let Some(o) = j.get("about").and_then(Value::as_object) { for (k, v) in o { if k != "opencode" { ab.insert(k.clone(), v.clone()); } } }
    let old = j.get("about").and_then(|a| a.get("opencode")).unwrap_or(&Value::Null);
    let ver = old.get("version").and_then(Value::as_str).or_else(|| old.get("cli").and_then(Value::as_str)).unwrap_or("");
    ab.insert("opencode".into(), about(ver, out)); m.insert("about".into(), Value::Object(ab)); Value::Object(m)
}
/// Port.tmo: `tmo SECS CMD...` (timeout(1), gtimeout, or a perl supervisor).
pub(super) const TMO: &str = r#"tmo() { t=$1; shift; if command -v timeout >/dev/null 2>&1; then timeout -k 1 "$t" "$@"; elif command -v gtimeout >/dev/null 2>&1; then gtimeout -k 1 "$t" "$@"; else perl -e 'use POSIX qw(setpgid); my $t=shift; my $p=fork; defined($p) or exit 125; if (!$p) { setpgid(0,0)==0 or exit 125; exec {$ARGV[0]} @ARGV; exit 127; } setpgid($p,$p); my $stop=sub { my ($sig,$code)=@_; kill $sig,-$p; sleep 1; kill "KILL",-$p; waitpid($p,0); exit $code; }; $SIG{ALRM}=sub { $stop->("TERM",124); }; $SIG{HUP}=sub { $stop->("HUP",129); }; $SIG{INT}=sub { $stop->("INT",130); }; $SIG{QUIT}=sub { $stop->("QUIT",131); }; $SIG{TERM}=sub { $stop->("TERM",143); }; alarm $t; my $r; do { $r=waitpid($p,0); } while ($r<0 && $!{EINTR}); my $s=$?; alarm 0; exit($r<0 ? 125 : ($s & 127) ? 128+($s & 127) : $s >> 8);' "$t" "$@"; fi; }; "#;
/// Oc.models.sh: the listing script (run with `sh -c`): each model, "!exit <code>\t<last error>" on failure, "!auth\t<provider>\t<method>" per sign-in.
pub fn models_sh() -> String {
    format!("{TMO}{}", r#"command -v opencode >/dev/null || exit 0; f=$(mktemp); e=$(mktemp); tmo 30 opencode models > "$f" 2> "$e"; c=$?; grep -E '^[A-Za-z0-9][^ ]*/[^ ]*$' "$f"; [ "$c" -eq 0 ] || printf '!exit %s\t%s\n' "$c" "$(grep -v '^[[:space:]]*$' "$e" | tail -n 1 | sed 's/^[[:space:]]*//' | tr -d '\t' | cut -c1-200)"; tmo 15 opencode auth list 2>/dev/null | awk -F '  +' '{sub(/[[:space:]]+$/, "")} NF >= 3 && $NF == "stored" {printf "!auth\t%s\t%s\n", $1, $2}'; rm -f "$f" "$e"; exit 0"#)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn turn(sid: &str, model: &str, ask: bool) -> OcpTurn { OcpTurn { acp: AcpTurn { cwd: "/tmp/p".into(), mcp: "http://127.0.0.1:1/mcp/t?token=x".into(), prompt: "RULES".into(), text: "hello".into(), session: sid.into(), ask, servers: Value::Null , model: String::new() }, model: model.into() } }
    fn ln(a: &mut Acp, t: &OcpTurn, l: &str) -> Out { line(a, t, &serde_json::from_str(l).unwrap()) }
    fn emits(o: &Out) -> String { o.shapes.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(" | ") }
    fn sends(o: &Out) -> String { o.send.join(" | ") }
    fn outs(o: &Out) -> String { o.send.iter().cloned().chain(o.shapes.iter().map(|v| v.to_string())).collect::<Vec<_>>().join(" | ") }
    fn method(l: &str) -> String { serde_json::from_str::<Value>(l).ok().map(|v| acp::s(&v, "method").to_string()).unwrap_or_default() }
    fn rid(l: &str) -> String { serde_json::from_str::<Value>(l).ok().and_then(|v| v.get("id").map(|i| i.to_string())).unwrap_or_default() }
    const INIT: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"sessionCapabilities":{"resume":{}}}}}"#;
    const LOST: &str = "{\"type\":\"notice\",\"message\":\"opencode could not resume its session S0, so it started a new one without the earlier conversation. This thread's history in Backplane is kept.\"}";

    #[test] fn resume_without_replay_and_a_new_session() { // test/opencode_test
        let (old, new) = (turn("S0", "", false), turn("", "", false)); let mut a0 = Acp::new();
        assert_eq!(method(&sends(&ln(&mut a0, &old, INIT))), "session/resume"); assert!(sends(&ln(&mut a0, &old, INIT)).contains(r#""sessionId":"S0""#));
        assert_eq!(method(&sends(&ln(&mut a0, &new, INIT))), "session/new");
        let r2 = ln(&mut a0, &old, r#"{"jsonrpc":"2.0","id":2,"result":{"configOptions":[]}}"#);
        assert_eq!(method(&sends(&r2)), "session/prompt"); assert!(!outs(&r2).contains("<backplane_instructions>")); assert!(outs(&r2).contains(r#"{"type":"thread.started","thread_id":"S0"}"#)); assert!(!outs(&r2).contains(r#""type":"notice""#));
        let mut a = Acp::new(); let n2 = ln(&mut a, &new, r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"S1"}}"#);
        assert!(outs(&n2).contains("<backplane_instructions>\\nRULES")); assert!(outs(&n2).contains(r#"{"type":"thread.started","thread_id":"S1"}"#));
    }
    #[test] fn a_lost_session_opens_afresh_and_is_told_once() {
        let old = turn("S0", "", false); let mut a = Acp::new();
        for e in [r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32602,"message":"session not found: S0"}}"#, r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32602,"message":"session S0 does not belong to cwd: /tmp/p"}}"#] {
            let mut a = Acp::new(); let l = ln(&mut a, &old, e); assert_eq!(method(&sends(&l)), "session/new"); assert_eq!(rid(&sends(&l)), "7"); assert!(!a.done); assert_eq!(emits(&l), "");
        }
        let n = ln(&mut a, &old, r#"{"jsonrpc":"2.0","id":7,"result":{"sessionId":"S2"}}"#);
        assert!(outs(&n).contains("<backplane_instructions>\\nRULES")); assert_eq!(emits(&n), format!("{{\"type\":\"thread.started\",\"thread_id\":\"S2\"}} | {LOST}"));
        let mut b = Acp::new(); assert_eq!(emits(&ln(&mut b, &old, r#"{"jsonrpc":"2.0","id":7,"error":{"code":-32000,"message":"No models are available"}}"#)), r#"{"type":"turn.failed","message":"No models are available (sign in once with `opencode auth login`)"}"#);
        let mut c = Acp::new(); let boom = ln(&mut c, &old, r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32603,"message":"boom"}}"#); assert_eq!(outs(&boom), r#"{"type":"turn.failed","message":"boom"}"#); assert!(c.done);
        let mut d = Acp::new(); assert_eq!(method(&outs(&ln(&mut d, &turn("", "", false), r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32602,"message":"session not found: S0"}}"#))), "", "a fresh session is never renewed");
    }
    #[test] fn a_permission_request_goes_to_the_person() {
        let mut a = Acp { sid: "S0".into(), ..Default::default() };
        let o = ln(&mut a, &turn("S0", "", true), r#"{"jsonrpc":"2.0","id":0,"method":"session/request_permission","params":{"sessionId":"S0","toolCall":{"toolCallId":"c4","title":"src/a","kind":"edit","rawInput":{"filePath":"/tmp/p/src/a"}},"options":[{"optionId":"once","kind":"allow_once","name":"Allow once"},{"optionId":"always","kind":"allow_always","name":"Always allow"},{"optionId":"reject","kind":"reject_once","name":"Reject"}]}}"#);
        let req: Value = serde_json::from_str(o.shapes[0]["request"].as_str().unwrap()).unwrap();
        assert_eq!(acp::s(&req, "method"), "session/request_permission"); assert_eq!(acp::detail(&req["params"]), "/tmp/p/src/a");
    }
    #[test] fn rel_is_inside_the_threads_folder_only() { assert_eq!(rel("/tmp/p", "/tmp/p/x"), "x"); assert_eq!(rel("/tmp/p", "/tmp/pq/x"), "/tmp/pq/x"); }
    #[test] fn the_config_carries_the_model_and_permissions() {
        assert_eq!(config("m/x", "approval-required"), r#"{"model":"m/x","permission":{"edit":"ask","bash":"ask","webfetch":"ask"}}"#);
        assert_eq!(config("", "auto-accept-edits"), r#"{"permission":{"edit":"allow","bash":"ask","webfetch":"ask"}}"#);
        assert_eq!(config("default", "full-access"), r#"{"permission":{"edit":"allow","bash":"allow","webfetch":"allow"}}"#);
    }

    // ---- the laws: each a Rust test named after it ----
    #[test] fn shell_execute_updates_extract_command_from_raw_input() {
        let mut a = Acp { sid: "S0".into(), ..Default::default() };
        let tt = turn("S0", "", false);
        let u = |v: Value| serde_json::json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"S0","update":v}}).to_string();
        assert_eq!(emits(&ln(&mut a, &tt, &u(json!({"sessionUpdate":"tool_call","toolCallId":"s1","title":"execute","kind":"execute","status":"pending","rawInput":{"cwd":"/tmp/p"}})))), "");
        assert_eq!(
            emits(&ln(&mut a, &tt, &u(json!({"sessionUpdate":"tool_call_update","toolCallId":"s1","status":"in_progress","kind":"execute","title":"execute","rawInput":{"command":"cargo test --offline"}})))),
            r#"{"type":"item.completed","item":{"type":"command_execution","id":"s1","command":"cargo test --offline"}}"#
        );
        assert_eq!(emits(&ln(&mut a, &tt, &u(json!({"sessionUpdate":"tool_call_update","toolCallId":"s1","status":"completed"})))), r#"{"type":"tool.done","id":"s1"}"#);
        // Eager tool_call with rawInput.command logs immediately and is not lost if update omits rawInput.
        assert_eq!(
            emits(&ln(&mut a, &tt, &u(json!({"sessionUpdate":"tool_call","toolCallId":"s2","kind":"execute","rawInput":{"command":"git diff --stat"}})))),
            r#"{"type":"item.completed","item":{"type":"command_execution","id":"s2","command":"git diff --stat"}}"#
        );
        assert_eq!(emits(&ln(&mut a, &tt, &u(json!({"sessionUpdate":"tool_call_update","toolCallId":"s2","status":"completed"})))), r#"{"type":"tool.done","id":"s2"}"#);
        // OpenCode non-generic titles with empty rawInput on tool_call wait for tool_call_update so arguments are never lost.
        for (id, title, raw, want) in [
            ("g1", "grep", json!({"pattern":"foo"}), "grep foo"),
            ("g2", "glob", json!({"pattern":"**/*.rs"}), "glob **/*.rs"),
            ("g3", "webfetch", json!({"url":"https://example.com"}), "webfetch https://example.com"),
            ("g4", "backplane_kicad_edit", json!({"path":"/tmp/p/a.kicad_sch"}), "backplane_kicad_edit a.kicad_sch"),
        ] {
            assert_eq!(emits(&ln(&mut a, &tt, &u(json!({"sessionUpdate":"tool_call","toolCallId":id,"title":title,"status":"pending","rawInput":{}})))), "", "{id} must wait for update");
            assert_eq!(
                emits(&ln(&mut a, &tt, &u(json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":"in_progress","title":title,"rawInput":raw})))),
                format!(r#"{{"type":"item.completed","item":{{"type":"command_execution","id":"{id}","command":"{want}"}}}}"#),
                "{id}"
            );
            assert_eq!(emits(&ln(&mut a, &tt, &u(json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":"completed"})))), format!(r#"{{"type":"tool.done","id":"{id}"}}"#));
        }
    }
}
