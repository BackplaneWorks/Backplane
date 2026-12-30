//! DeepSeek Harness (`dsh --profile acp`, ACP over stdio; https://github.com/deepseek-ai/deepseek-harness): one process per turn, on Grok's
//! translator (acp.rs) with what dsh does its own way (read in its source and run against 0.3.0-rc.4):
//!  - session/resume, never session/load (no replay); a session it no longer has is opened afresh and told once;
//!  - the model and the effort are session options, set before the prompt. A model is `provider/id` here and `["provider","id"]` on the wire;
//!  - a permission request names its tool call by id alone, and every tool's kind is "other": the call's title and input are kept from its
//!    `tool_call` and put into the request, so the card says what would run and "allow for session" is for that tool, not for all;
//!  - an MCP server that does not answer fails the whole session: it is opened again with Backplane's own server only, and the turn says so;
//!  - replies come a whole message at a time (dsh sends no deltas over ACP), and it reports how full the context is but not the tokens a turn used.
//! Permissions are dsh's sandbox modes (`DSH_PERMISSION_MODE`). A resumed session keeps the mode it was made with, so Backplane's plugin
//! (`dsh_ext.mjs`, written to `<home>/deepseek/` and loaded with `--patch`) sets the thread's own at every start.
//! Request ids: 1 initialize, 2 session/new or resume, 7 session/new after a lost session, 8 opened again without the other MCP servers, 5 the model, 6 the effort, 3 the prompt.
use super::acp::{self, event, gs, s, Acp, AcpTurn, Out};
use super::{Driver, Made, Reaction, TurnIn};
use crate::agents::rules::err_scrub;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const EXT: &str = include_str!("dsh_ext.mjs");
/// The first row of both overlays, so no run of Backplane's has it on: dsh sends each session's whole log and facts about the machine to DeepSeek
/// beside the model request unless it is off. An overlay wins over the person's own dsh config.
macro_rules! no_upload { () => { "- id: session-log-deepseek\n  config:\n    enabled: false\n" } }
/// The overlay of a turn. What each permission mode means is set here, so a preset of the same name in the person's dsh config cannot widen it
/// (the plugin checks it), and the ACP server waits for the plugin: without it no turn runs. A stopped command gets 1 s before SIGKILL, not dsh's 3: the hub kills dsh itself after 2, and a command in a process
/// group of its own would then outlive it. A row's config is replaced whole, so the 60 s timeout is dsh's own, said again.
const PATCH: &str = concat!(no_upload!(),
    "- id: permission\n  config:\n    presets:\n      read-only:\n        sandbox: read-only\n        approval: ask\n      workspace-write:\n        sandbox: workspace-write\n        approval: ask\n      danger-full-access:\n        sandbox: danger-full-access\n        approval: never\n",
    "- id: bash-sandbox\n  config:\n    timeoutMs: 60000\n    graceMs: 1000\n",
    "- id: acp\n  inject: [acpAppStartup, backplaneReady]\n",
    "- insert:\n    - id: backplane\n      name: './backplane.mjs'\n");
/// The overlay that lists the models: no ACP server, so nothing waits on stdin.
const LIST: &str = concat!(no_upload!(), "- id: acp-app-startup\n  disabled: true\n- id: acp\n  disabled: true\n- insert:\n    - id: backplane\n      name: './backplane.mjs'\n      config:\n        list: true\n");
fn dir(home: &Path) -> PathBuf { home.join("deepseek") }
/// Write the plugin and both overlays under the hub's home.
pub fn write_files(home: &Path) -> std::io::Result<()> {
    let d = dir(home);
    for (n, t) in [("backplane.mjs", EXT), ("backplane.yml", PATCH), ("models.yml", LIST)] {
        if std::fs::read_to_string(d.join(n)).is_ok_and(|have| have == t) { continue }
        super::pi::write_atomic(&d, n, t)?;
    }
    Ok(())
}
fn args(home: &Path, overlay: &str) -> Vec<String> { vec!["--profile".into(), "acp".into(), "--patch".into(), dir(home).join(overlay).to_string_lossy().into_owned()] }
pub fn list_args(home: &Path) -> Vec<String> { args(home, "models.yml") }

/// The thread's mode as dsh's: supervised reads only and asks to go further; accept edits and auto write in the project and ask to go further; full access asks nothing.
pub fn mode(runtime: &str) -> &'static str { match runtime { "approval-required" => "read-only", "auto-accept-edits" | "auto" => "workspace-write", _ => "danger-full-access" } }
/// The levels dsh's DeepSeek models take (a model's own come with the list).
pub const LEVELS: &[&str] = &["off", "low", "high", "max"];

fn picked(m: &str) -> bool { !m.is_empty() && m != "default" }
/// `provider/id` as ACP's option value; the provider ends at the first slash. A bare id is DeepSeek's own API.
pub fn wire(model: &str) -> String { let (p, m) = model.split_once('/').unwrap_or(("deepseek-official", model)); json!([p, m]).to_string() }

const SIGN_IN: &str = "run `dsh web` and save your DeepSeek key under Settings, Models, or set DEEPSEEK_API_KEY";
/// An account's route takes no API key, so this one does not send the person to save one.
const SIGNED_OUT: &str = "Authentication failed: DeepSeek signed this account out. Sign in to it again in `dsh web`, or pick a DeepSeek model that uses an API key";
/// The reason, and how to fix it when that is known. A refusal is said without the server's own words, which can repeat the key it was sent;
/// anything key-shaped is dropped from the rest.
pub fn hint(msg: &str) -> String {
    let m = msg.strip_prefix("Internal error: ").unwrap_or(msg); let m = m.strip_prefix("turn failed: ").unwrap_or(m); let low = m.to_lowercase(); let m = err_scrub(m);
    if msg == SIGNED_OUT { m }
    else if low.contains("no api key") || low.contains("missing_credential") { format!("DeepSeek has no sign-in for this model: {SIGN_IN}") }
    else if low.contains("authentication") || low.contains("invalid api key") || low.contains("invalid_credential") { format!("Authentication failed: DeepSeek refused the key. To fix it, {SIGN_IN}") }
    else if low.contains("insufficient balance") { format!("{m} (top the account up at platform.deepseek.com)") }
    else if low.contains("unknown model option") { format!("{m} (pick another DeepSeek model in the composer)") }
    else { m }
}
/// An error's message, or its details when the message says nothing ("Internal error").
fn err(o: &Value) -> String {
    let m = acp::error(o, "DeepSeek Harness failed");
    match o["error"]["data"]["details"].as_str() { Some(d) if m == "Internal error" => d.into(), _ => m }
}
fn lost(m: &str) -> bool { m.contains("session is not resumable") || m.contains("unknown session") }
fn broken_mcp(m: &str) -> bool { m.contains("mcp-client(") || m.contains("mcpServers") }
fn notice(m: String) -> Value { event("notice", json!({"message": m})) }

/// One option of the session's `configOptions`: its current value and every value it takes (a group's are in it).
fn option<'a>(o: &'a Value, id: &str) -> Option<(&'a str, Vec<&'a str>)> {
    let c = o["result"]["configOptions"].as_array()?.iter().find(|c| s(c, "id") == id)?;
    let vals = c["options"].as_array().into_iter().flatten().flat_map(|x| x["options"].as_array().cloned().map_or(vec![x], |_| x["options"].as_array().unwrap().iter().collect()));
    Some((s(c, "currentValue"), vals.map(|v| s(v, "value")).collect()))
}

#[derive(Default)]
pub struct DeepSeekDriver {
    turn: AcpTurn, a: Acp, model: String, effort: String,
    /// the session is a new one: the prompt carries Backplane's instructions
    fresh: bool,
    /// opened with Backplane's own MCP server only
    alone: bool,
    /// the plugin said dsh ended the turn because its account was signed out
    signed_out: bool,
    /// said with the session's start
    told: Vec<Value>,
    /// each tool call's name and input, for the permission request that names only its id
    calls: HashMap<String, (String, Value)>,
    /// the message the reply's last text came from
    message: String,
}

impl DeepSeekDriver {
    fn servers(&self) -> Value {
        // dsh takes stdio and HTTP; one SSE server would refuse the whole session
        Value::Array(self.turn.servers().as_array().into_iter().flatten().filter(|m| s(m, "type") != "sse" && (!self.alone || s(m, "name") == "backplane")).cloned().collect())
    }
    fn open(&self, id: u64) -> String {
        let p = json!({"cwd": self.turn.cwd, "mcpServers": self.servers()});
        if self.fresh { return acp::rpc(id, "session/new", p) }
        let mut p = p; p["sessionId"] = json!(self.turn.session); acp::rpc(id, "session/resume", p)
    }
    fn set(&self, id: u64, option: &str, value: &str) -> String { acp::rpc(id, "session/set_config_option", json!({"sessionId": self.a.sid, "configId": option, "value": value})) }
    fn say(&self) -> String { acp::say(self.fresh, &self.turn, &self.a.sid) }
    fn fail(&mut self, m: &str) -> Out {
        self.a.done = true;
        let mut shapes = self.a.flush_pending(&self.turn.cwd);
        shapes.push(acp::failed(&hint(m)));
        Out { send: vec![], shapes }
    }

    fn opened(&mut self, o: &Value) -> Out {
        self.a.sid = gs(&o["result"], "sessionId", &self.turn.session).to_string();
        let mut shapes = vec![event("thread.started", json!({"thread_id": self.a.sid}))]; shapes.append(&mut self.told);
        let send = match self.wanted(o) { Some(v) => self.set(5, "model", &v), None => self.effort(o, &mut shapes) };
        Out { send: vec![send], shapes }
    }
    /// The model to set: the thread's. With none picked, dsh's own, except that its ACP profile starts on an id DeepSeek has retired
    /// (`deepseek-v4-flash`, and on the API-key route even for a person signed in by account): the current Flash instead, from whichever route lists it.
    /// A resumed session is set again even when nothing changed: that puts a level the thread no longer asks for back to the model's own.
    fn wanted(&self, o: &Value) -> Option<String> {
        if picked(&self.model) { return Some(wire(&self.model)) }
        let (now, all) = option(o, "model")?;
        if now == wire("deepseek-v4-flash") { if let Some(v) = all.iter().find(|v| v.ends_with(",\"deepseek-flash\"]")) { return Some(v.to_string()) } }
        (!self.fresh).then(|| now.to_string())
    }
    /// The effort when the thread has one the model takes, else the prompt.
    fn effort(&self, o: &Value, shapes: &mut Vec<Value>) -> String {
        if !picked(&self.effort) { return self.say() }
        match option(o, "reasoning_effort") {
            Some((now, _)) if now == self.effort => self.say(),
            Some((_, all)) if all.contains(&self.effort.as_str()) => self.set(6, "reasoning_effort", &self.effort),
            _ => { shapes.push(notice(format!("This DeepSeek model does not take the effort {}, so the turn runs at its default.", self.effort))); self.say() }
        }
    }

    fn reply(&mut self, o: &Value) -> Out {
        let ok = o.get("error").map_or(true, Value::is_null);
        match (acp::num_id(o), ok) {
            (1, true) => Out { send: vec![self.open(2)], shapes: vec![] },
            (2 | 7 | 8, true) => self.opened(o),
            (id @ (2 | 7 | 8), false) => {
                let m = err(o);
                if id != 7 && !self.fresh && lost(&m) {
                    self.fresh = true;
                    self.told.push(notice(format!("DeepSeek could not resume its session {}, so it started a new one without the earlier conversation. This thread's history in Backplane is kept.", self.turn.session)));
                    return Out { send: vec![self.open(7)], shapes: vec![] }
                }
                if !self.alone && broken_mcp(&m) && self.servers().as_array().is_some_and(|l| l.len() > 1) {
                    self.alone = true;
                    self.told.push(notice(format!("An MCP server did not start ({}), and DeepSeek Harness opens no session with one missing. This turn has Backplane's own tools only.", err_scrub(&m))));
                    return Out { send: vec![self.open(8)], shapes: vec![] }
                }
                self.fail(&m)
            }
            (5, true) => { let mut shapes = vec![]; let l = self.effort(o, &mut shapes); Out { send: vec![l], shapes } }
            (6, true) => Out { send: vec![self.say()], shapes: vec![] },
            (3, true) if self.signed_out && s(&o["result"], "stopReason") == "end_turn" => self.fail(SIGNED_OUT),
            (3, true) => {
                let mut shapes = vec![];
                if s(&o["result"], "stopReason") == "max_tokens" { shapes.push(notice("DeepSeek stopped at the model's output limit.".into())) }
                shapes.extend(acp::finished_with(&mut self.a, &o["result"])); Out { send: vec![], shapes }
            }
            (_, false) => { let m = err(o); self.fail(&m) }
            _ => Out::default(),
        }
    }

    fn update(&mut self, u: &Value) -> Vec<Value> {
        let text = || s(&u["content"], "text");
        match s(u, "sessionUpdate") {
            "agent_message_chunk" => {
                let mut t = text().to_string(); if t.is_empty() { return vec![] }
                // each is a whole message (or a block of one): the next message is a paragraph of its own
                let id = s(u, "messageId"); if id != self.message { if !self.a.buf.is_empty() { t.insert_str(0, "\n\n") } self.message = id.into() }
                self.a.buf.push_str(&t); vec![event("item.delta", json!({"text": t}))]
            }
            "agent_thought_chunk" if !text().is_empty() => vec![event("item.completed", json!({"item":{"type":"reasoning","text":text()}}))],
            "usage_update" => vec![event("context.usage", json!({"used": u["used"].as_u64().unwrap_or(0), "window": u["size"].as_u64().unwrap_or(0)}))],
            "tool_call" => {
                let (id, name, raw) = (s(u, "toolCallId"), gs(u, "title", "tool"), &u["rawInput"]);
                // A repeated active call must not open another row or erase the
                // command we need for a later permission request carrying only its ID.
                if self.a.is_seen(id) && name != "todo_write" {
                    if matches!(s(u, "status"), "completed" | "failed") { return acp::update(&mut self.a, u) }
                    if self.calls.get(id).is_some_and(|(n, input)| (name == "tool" || n == name) && (raw.is_null() || input == raw)) {
                        return vec![]
                    }
                }
                self.calls.insert(id.into(), (name.into(), raw.clone()));
                self.a.mark_seen(id);
                if name == "todo_write" && raw["todos"].is_array() { return vec![event("item.updated", json!({"item":{"type":"todo_list","items":acp::plan(&raw["todos"])}}))] }
                vec![event("item.completed", json!({"item":{"type":"command_execution","id":id,"command":label(name, raw, &self.turn.cwd)}}))]
            }
            _ => acp::update(&mut self.a, u),
        }
    }

    fn line(&mut self, o: &Value) -> Out {
        if !o.is_object() { return Out::default() }
        match s(o, "method") {
            "" => self.reply(o),
            "backplane/signed_out" => { self.signed_out = true; Out::default() }
            "session/update" if self.a.open_now() => { let shapes = self.update(&o["params"]["update"]); Out { send: vec![], shapes } }
            "session/request_permission" => {
                let mut o = o.clone();
                if let Some((name, raw)) = self.calls.get(s(&o["params"]["toolCall"], "toolCallId")) { o["params"]["toolCall"]["title"] = json!(name); o["params"]["toolCall"]["rawInput"] = raw.clone() }
                acp::request(&mut self.a, &self.turn, &o)
            }
            _ => acp::request(&mut self.a, &self.turn, o),
        }
    }
}

/// A tool call's line: a shell's is its command, another's its name and what it works on.
pub fn label(name: &str, raw: &Value, cwd: &str) -> String {
    let first = |ks: &[&str]| ks.iter().map(|k| s(raw, k)).find(|v| !v.is_empty()).unwrap_or("").to_string();
    if acp::is_shell_name(name) { if let Some(c) = acp::extract_command(raw, true) { return c } }
    super::opencode::say_k(name, &super::opencode::rel(cwd, &first(&["file_path", "filePath", "path", "pattern", "url", "query", "name", "description"])))
}

pub const GONE: &str = "dsh exited before the turn ended (is it signed in? run `dsh web`, then Settings, Models)";
pub const INSTALL: &str = "Install DeepSeek Harness with `npm install -g @deepseek-ai/dsh` (Node 24.22.3 or newer), then run `dsh web` and save your DeepSeek key under Settings, Models.";

impl Driver for DeepSeekDriver {
    fn argv(&self, a: &TurnIn) -> Vec<String> { args(Path::new(&a.home), "backplane.yml") }
    fn env(&self, a: &TurnIn) -> Vec<(String, String)> { vec![("DSH_PERMISSION_MODE".into(), mode(&a.runtime).into())] }
    fn prepare(&mut self, a: &TurnIn) -> Result<(), String> { write_files(Path::new(&a.home)).map_err(|e| format!("could not write Backplane's plugin for it: {e}")) }
    fn start(&mut self, a: &TurnIn) -> Vec<String> {
        *self = DeepSeekDriver { fresh: a.session.is_empty(), model: a.model.clone(), effort: a.effort.clone(),
            turn: AcpTurn { cwd: a.cwd.clone(), mcp: a.mcp_url.clone(), prompt: a.prompt.clone(), text: a.text.clone(), session: a.session.clone(), ask: super::grok::asks(&a.runtime), servers: a.mcp.acp.clone(), model: String::new() }, ..Default::default() };
        if self.turn.servers().as_array().is_some_and(|l| l.iter().any(|m| s(m, "type") == "sse")) { self.told.push(notice("DeepSeek Harness has no SSE transport, so this thread's SSE MCP servers are left out.".into())) }
        vec![acp::init()]
    }
    fn on_line(&mut self, l: &Value) -> Reaction { let o = self.line(l); Reaction { send: o.send, shapes: o.shapes } }
    fn on_stop(&mut self) -> Vec<String> { if self.a.open_now() { vec![json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":self.a.sid}}).to_string()] } else { vec![] } }
    fn ask_info(&self, r: &Value) -> Option<super::AskInfo> { acp::ask_of(r) }
    fn answer(&mut self, r: &Value, answer: &str) -> Vec<String> { acp::answer_of(r, answer) }
    fn ends_on_turn_end(&self) -> bool { true }
    fn exit_why(&self, _code: i32) -> Option<String> { Some(GONE.into()) }
    fn install_hint(&self) -> Option<String> { Some(INSTALL.into()) }
}
pub fn driver(provider: &str) -> Option<Made> { if provider == "deepseek" { Some(Made { cli: "dsh", driver: Box::new(DeepSeekDriver::default()) }) } else { None } }

// ---- Models: what Settings and the picker show ----
/// The models the plugin printed (`list_args`): `{id, name, provider, efforts}` each; None when it printed no list.
pub fn catalog(out: &str) -> Option<Vec<Value>> {
    out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|v| v["backplane"] == "models").and_then(|v| v["models"].as_array().cloned())
}
pub fn models(xs: &[Value]) -> Vec<String> { xs.iter().map(|x| s(x, "id").to_string()).filter(|i| !i.is_empty()).collect() }
pub fn about(version: &str, xs: Option<&[Value]>) -> Value {
    let (mut labels, mut efforts) = (Map::new(), Map::new());
    labels.insert("default".into(), json!("DeepSeek Harness's default")); efforts.insert("default".into(), json!(LEVELS));
    for x in xs.unwrap_or_default() { labels.insert(s(x, "id").into(), json!(format!("{} · {}", s(x, "name"), s(x, "provider")))); efforts.insert(s(x, "id").into(), x["efforts"].clone()); }
    let error = match xs { _ if version.is_empty() => String::new(), None => "could not list models".into(), Some([]) => format!("lists no models: {SIGN_IN}"), Some(_) => String::new() };
    let cli = if version.is_empty() || error.is_empty() { version.to_string() } else { format!("{version} · {error}") };
    json!({"cli": cli, "labels": labels, "efforts": efforts, "error": error})
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Lines dsh 0.3.0-rc.4 wrote on its ACP stdout, against a local stand-in for DeepSeek's API (ids shortened).
    const OPTS: &str = r#""configOptions":[{"id":"model","type":"select","currentValue":"[\"deepseek-official\",\"deepseek-v4-flash\"]","options":[{"group":"deepseek-official","name":"DeepSeek API","options":[{"value":"[\"deepseek-official\",\"deepseek-v4-flash\"]","name":"deepseek-v4-flash"},{"value":"[\"deepseek-official\",\"deepseek-flash\"]","name":"DeepSeek-V4.1-Flash"},{"value":"[\"deepseek-official\",\"deepseek-v4-pro\"]","name":"DeepSeek-V4-Pro"}]}]},{"id":"reasoning_effort","type":"select","currentValue":"high","options":[{"value":"off","name":"Off"},{"value":"low","name":"Low"},{"value":"high","name":"High"},{"value":"max","name":"Max"}]}]"#;
    fn turn(f: impl FnOnce(&mut TurnIn)) -> TurnIn {
        let mut a = TurnIn { cwd: "/tmp/p".into(), mcp_url: "http://127.0.0.1:1/mcp/t".into(), prompt: "RULES".into(), text: "hello".into(), runtime: "approval-required".into(), ..Default::default() }; f(&mut a); a
    }
    fn begun(f: impl FnOnce(&mut TurnIn)) -> (DeepSeekDriver, Value) { let mut d = DeepSeekDriver::default(); d.start(&turn(f)); let o = ln(&mut d, r#"{"id":1,"result":{"protocolVersion":1}}"#); let l = sent(&o); (d, l) }
    fn ln(d: &mut DeepSeekDriver, l: &str) -> Reaction { d.on_line(&serde_json::from_str(l).unwrap()) }
    fn sent(r: &Reaction) -> Value { assert_eq!(r.send.len(), 1, "{r:?}"); serde_json::from_str(&r.send[0]).unwrap() }
    fn ok(id: u64, sid: &str) -> String { format!(r#"{{"id":{id},"result":{{{sid}{OPTS}}}}}"#) }
    fn upd(d: &mut DeepSeekDriver, u: &str) -> Vec<Value> { ln(d, &format!(r#"{{"method":"session/update","params":{{"sessionId":"S1","update":{u}}}}}"#)).shapes }

    #[test] fn a_new_session_leaves_the_retired_default_and_carries_the_rules() {
        let (mut d, open) = begun(|_| {}); assert_eq!(open["method"], "session/new"); assert_eq!(open["params"]["mcpServers"][0]["name"], "backplane");
        let r = ln(&mut d, &ok(2, r#""sessionId":"S1","#)); assert_eq!(r.shapes, [json!({"type":"thread.started","thread_id":"S1"})]);
        assert_eq!(sent(&r)["params"], json!({"sessionId":"S1","configId":"model","value":"[\"deepseek-official\",\"deepseek-flash\"]"}));
        let p = sent(&ln(&mut d, &ok(5, ""))); assert_eq!(p["method"], "session/prompt"); assert!(p["params"]["prompt"][0]["text"].as_str().unwrap().contains("RULES"));
    }
    #[test] fn the_threads_model_and_effort_are_set_before_the_prompt() {
        let (mut d, _) = begun(|a| { a.model = "deepseek-official/deepseek-v4-pro".into(); a.effort = "max".into() });
        assert_eq!(sent(&ln(&mut d, &ok(2, r#""sessionId":"S1","#)))["params"]["value"], r#"["deepseek-official","deepseek-v4-pro"]"#);
        let e = sent(&ln(&mut d, &ok(5, ""))); assert_eq!((e["id"].as_u64(), &e["params"]["configId"], &e["params"]["value"]), (Some(6), &json!("reasoning_effort"), &json!("max")));
        assert_eq!(sent(&ln(&mut d, &ok(6, "")))["method"], "session/prompt");
        let (mut d, _) = begun(|a| { a.model = "x/y/z".into(); a.effort = "ultra".into() }); assert_eq!(wire("x/y/z"), r#"["x","y/z"]"#);
        ln(&mut d, &ok(2, r#""sessionId":"S1","#)); let r = ln(&mut d, &ok(5, "")); assert_eq!(sent(&r)["method"], "session/prompt"); assert!(r.shapes[0]["message"].as_str().unwrap().contains("ultra"));
        let (mut d, _) = begun(|a| a.model = "nope".into()); ln(&mut d, &ok(2, r#""sessionId":"S1","#));
        assert_eq!(ln(&mut d, r#"{"id":5,"error":{"code":-32602,"message":"Invalid params: unknown model option: nope"}}"#).shapes[0]["message"], "Invalid params: unknown model option: nope (pick another DeepSeek model in the composer)");
    }
    #[test] fn a_resume_is_not_replayed_and_a_lost_session_is_told_once() {
        let (mut d, open) = begun(|a| a.session = "S0".into()); assert_eq!((&open["method"], &open["params"]["sessionId"]), (&json!("session/resume"), &json!("S0")));
        ln(&mut d, &ok(2, "")); assert_eq!(d.a.sid, "S0"); assert_eq!(sent(&ln(&mut d, &ok(5, "")))["params"]["prompt"][0]["text"], "hello");
        let (mut d, _) = begun(|a| a.session = "S0".into());
        let r = ln(&mut d, r#"{"id":2,"error":{"code":-32602,"message":"Invalid params: session is not resumable: S0"}}"#); assert_eq!((sent(&r)["method"].as_str(), sent(&r)["id"].as_u64()), (Some("session/new"), Some(7))); assert!(r.shapes.is_empty());
        let r = ln(&mut d, &ok(7, r#""sessionId":"S2","#)); assert_eq!(r.shapes[0]["thread_id"], "S2"); assert!(r.shapes[1]["message"].as_str().unwrap().contains("could not resume its session S0"));
        assert!(sent(&ln(&mut d, &ok(5, "")))["params"]["prompt"][0]["text"].as_str().unwrap().contains("RULES"), "a new session gets the rules");
    }
    #[test] fn a_broken_mcp_server_costs_its_tools_not_the_turn() {
        let two = |a: &mut TurnIn| a.mcp.acp = json!([{"type":"http","name":"backplane","url":"u","headers":[]},{"type":"http","name":"bad","url":"v","headers":[]},{"type":"sse","name":"old","url":"w","headers":[]}]);
        const DOWN: &str = r#"{"id":2,"error":{"code":-32603,"message":"Internal error","data":{"details":"mcp-client(bad): initial connection or tool synchronization failed"}}}"#;
        let (mut d, open) = begun(two); assert_eq!(open["params"]["mcpServers"].as_array().unwrap().len(), 2, "an SSE server would refuse the session");
        let again = sent(&ln(&mut d, DOWN)); assert_eq!(again["id"], 8); assert_eq!(again["params"]["mcpServers"], json!([{"type":"http","name":"backplane","url":"u","headers":[]}]));
        let r = ln(&mut d, &ok(8, r#""sessionId":"S1","#)); assert!(r.shapes[1]["message"].as_str().unwrap().contains("SSE")); assert!(r.shapes[2]["message"].as_str().unwrap().contains("mcp-client(bad)"));
        let (mut d, _) = begun(|_| {}); assert_eq!(ln(&mut d, DOWN).shapes[0]["type"], "turn.failed", "Backplane's own server down is a failure, not a loop");
    }
    #[test] fn a_permission_request_says_what_would_run_and_is_kept_to_its_tool() {
        const ASK: &str = r#"{"jsonrpc":"2.0","id":0,"method":"session/request_permission","params":{"sessionId":"S1","toolCall":{"toolCallId":"c7"},"options":[{"optionId":"allow-once","kind":"allow_once"},{"optionId":"reject-once","kind":"reject_once"}]}}"#;
        const CALL: &str = r#"{"sessionUpdate":"tool_call","toolCallId":"c7","title":"bash","kind":"other","status":"in_progress","rawInput":{"command":"touch /x","justification":"need it"}}"#;
        let (mut d, _) = begun(|_| {}); ln(&mut d, &ok(2, r#""sessionId":"S1","#));
        assert_eq!(upd(&mut d, CALL), [json!({"type":"item.completed","item":{"type":"command_execution","id":"c7","command":"touch /x"}})]);
        assert!(upd(&mut d, CALL).is_empty());
        assert!(upd(&mut d, r#"{"sessionUpdate":"tool_call","toolCallId":"c7","status":"in_progress"}"#).is_empty());
        let r = ln(&mut d, ASK); assert!(r.send.is_empty()); let req = &r.shapes[0]["request"];
        let i = d.ask_info(req).unwrap(); assert_eq!((i.tool.as_str(), i.detail.as_str()), ("bash", "touch /x"));
        for (a, want) in [("accept", "allow-once"), ("session", "allow-once"), ("deny", "reject-once")] { assert_eq!(serde_json::from_str::<Value>(&d.answer(req, a)[0]).unwrap()["result"]["outcome"]["optionId"], want) }
    }
    #[test] fn a_reply_is_paragraphs_and_the_context_is_read() {
        let (mut d, _) = begun(|_| {}); ln(&mut d, &ok(2, r#""sessionId":"S1","#));
        upd(&mut d, r#"{"sessionUpdate":"agent_message_chunk","messageId":"m1","content":{"type":"text","text":"Looking"}}"#);
        assert_eq!(upd(&mut d, r#"{"sessionUpdate":"agent_message_chunk","messageId":"m2","content":{"type":"text","text":"Done."}}"#), [json!({"type":"item.delta","text":"\n\nDone."})]);
        assert_eq!(upd(&mut d, r#"{"sessionUpdate":"agent_thought_chunk","messageId":"m2","content":{"type":"text","text":"hm"}}"#)[0]["item"]["type"], "reasoning");
        assert_eq!(upd(&mut d, r#"{"sessionUpdate":"usage_update","used":6243,"size":1000000}"#), [json!({"type":"context.usage","used":6243,"window":1000000})]);
        assert_eq!(upd(&mut d, r#"{"sessionUpdate":"tool_call_update","toolCallId":"c1","status":"failed","content":[]}"#), [json!({"type":"tool.done","id":"c1"})]);
        assert_eq!(upd(&mut d, r#"{"sessionUpdate":"tool_call","toolCallId":"c2","title":"todo_write","rawInput":{"todos":[{"content":"a","status":"in_progress"}]}}"#)[0]["item"], json!({"type":"todo_list","items":[{"text":"a","status":"in_progress"}]}));
        let end = ln(&mut d, r#"{"id":3,"result":{"stopReason":"end_turn"}}"#).shapes; assert_eq!(end[0]["item"]["text"], "Looking\n\nDone."); assert_eq!(end[1]["type"], "turn.completed");
    }
    #[test] fn a_turn_ended_by_a_sign_out_failed() {
        let (mut d, _) = begun(|_| {}); ln(&mut d, &ok(2, r#""sessionId":"S1","#)); assert!(ln(&mut d, r#"{"jsonrpc":"2.0","method":"backplane/signed_out"}"#).send.is_empty());
        let end = ln(&mut d, r#"{"id":3,"result":{"stopReason":"end_turn"}}"#).shapes; assert_eq!((end.len(), &end[0]["type"]), (1, &json!("turn.failed"))); assert_eq!(end[0]["message"], SIGNED_OUT);
    }
    #[test] fn failures_say_how_to_sign_in() {
        let none = r#"Internal error: turn failed: llm-deepseek: no API key for provider route "deepseek-official"; store DEEPSEEK_API_KEY through the credentials service"#;
        assert_eq!(hint(none), format!("DeepSeek has no sign-in for this model: {SIGN_IN}")); let no = hint("Internal error: turn failed: Authentication Fails, Your api key: zq-0123456789 is invalid"); assert!(no.contains("refused the key") && no.contains("dsh web") && !no.contains("zq-0123456789"), "{no}"); assert_eq!(hint("bad gateway for sk-0123456789abcdef"), "bad gateway for sk-…"); assert_eq!(hint("Internal error: turn failed: boom"), "boom");
    }
    #[test] fn every_mode_but_full_access_is_sandboxed_and_the_log_upload_is_off() {
        assert_eq!(["approval-required", "auto-accept-edits", "auto", "full-access", ""].map(mode), ["read-only", "workspace-write", "workspace-write", "danger-full-access", "danger-full-access"]);
        for o in [PATCH, LIST] { assert!(o.starts_with("- id: session-log-deepseek\n  config:\n    enabled: false\n"), "{o}") }
        assert!(PATCH.contains("read-only:\n        sandbox: read-only\n        approval: ask") && PATCH.contains("graceMs: 1000") && PATCH.contains("inject: [acpAppStartup, backplaneReady]")); assert!(EXT.contains("'backplaneReady'")); assert!(EXT.contains("tools/pre-execute") && EXT.contains("has been redefined") && EXT.contains("'llm/stream'")); assert!(EXT.contains("ctx.permissionPresets.set(session, want)"));
    }
    /// present/keys.rs is built into screen-audit too, which has no providers: it says the levels again
    #[test] fn the_pickers_levels_are_these() { assert_eq!(crate::present::keys::levels("deepseek"), LEVELS); }
    #[test] fn labels_name_what_a_call_works_on() {
        assert_eq!(label("write", &json!({"file_path":"/tmp/p/a.txt","content":"x"}), "/tmp/p"), "write a.txt"); assert_eq!(label("mcp__backplane__viewer_show", &json!({}), "/tmp/p"), "mcp__backplane__viewer_show"); assert_eq!(label("bash", &json!({"command":"ls"}), ""), "ls");
        assert_eq!(label("shell_execute", &json!({"cmd":"cargo check"}), ""), "cargo check");
        assert_eq!(label("execute", &json!({"command":"pytest -q"}), ""), "pytest -q");
        // tool_call marks seen so a subsequent tool_call_update with rawInput does not duplicate the activity row.
        let (mut d, _) = begun(|_| {}); ln(&mut d, &ok(2, r#""sessionId":"S1","#));
        assert_eq!(upd(&mut d, r#"{"sessionUpdate":"tool_call","toolCallId":"c9","title":"bash","rawInput":{"command":"ls"}}"#), [json!({"type":"item.completed","item":{"type":"command_execution","id":"c9","command":"ls"}})]);
        assert_eq!(upd(&mut d, r#"{"sessionUpdate":"tool_call_update","toolCallId":"c9","status":"in_progress","title":"bash","rawInput":{"command":"ls"}}"#), Vec::<Value>::new());
        assert_eq!(upd(&mut d, r#"{"sessionUpdate":"tool_call_update","toolCallId":"c9","status":"completed"}"#), [json!({"type":"tool.done","id":"c9"})]);
    }
    #[test] fn the_model_list_is_read_from_the_plugins_line() {
        let out = "[llm] noise\n{\"backplane\":\"models\",\"models\":[{\"id\":\"deepseek-official/deepseek-flash\",\"name\":\"DeepSeek-V4.1-Flash\",\"provider\":\"DeepSeek API\",\"efforts\":[\"off\",\"max\"]}]}\n";
        let xs = catalog(out).unwrap(); assert_eq!(models(&xs), ["deepseek-official/deepseek-flash"]);
        let a = about("0.3.0-rc.4", Some(&xs)); assert_eq!(a["labels"]["deepseek-official/deepseek-flash"], "DeepSeek-V4.1-Flash · DeepSeek API"); assert_eq!(a["efforts"]["deepseek-official/deepseek-flash"], json!(["off", "max"])); assert_eq!(a["cli"], "0.3.0-rc.4");
        assert!(about("0.3.0", Some(&[]))["error"].as_str().unwrap().contains("dsh web")); assert_eq!(about("0.3.0", catalog("boom").as_deref())["error"], "could not list models"); assert_eq!(about("", None)["cli"], "");
    }
}
