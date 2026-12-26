//! Oh My Pi (`omp --mode rpc-ui`, can1357/oh-my-pi 18.12): src/core/omp. A fork of Pi with its own RPC dialect: JSON commands on stdin, a
//! `ready` frame, then responses and session events on stdout, one a line, the events and the extension dialogs Pi's (pi.rs), so most lines are
//! read the way Pi's are. One process per turn:
//!   0 set_event_filter: message updates as deltas only;
//!   1 get_state: the session omp opened (the newest in the thread's own session folder, `--session-dir` with `--continue`);
//!   2 prompt: the person's text; then its events until prompt_result;
//!   3 get_session_stats: the session's running totals, reported with turn.completed (Turn.codex takes the turn's share) and the context fill.
//! Approvals are omp's own (`--approval-mode`, from the thread's mode): a tool it asks for comes as an extension_ui_request `select` titled
//! "Allow tool: <name>" with the details under it and the choices Approve, Approve <name> for this session and Deny; it goes to the person as an
//! approval and the choice made goes back (dialog.rs). Other selects (omp's `ask` questions), confirms, inputs and editors go as questions.
//! Backplane's own tools come from an extension Backplane writes (`omp_ext.js`, loaded with `-e`). Instructions go in with `--append-system-prompt`
//! as a private file path (one launch folder a turn, removed after the process exits), never into argv or the conversation.
use super::dialog::{self as dl, event, gs, jshow, or, raw};
use super::pi::{self, cmd, finished, notice, opt, Acp, Out};
use super::{AskInfo, Driver, Made, Reaction, TurnIn};
use serde_json::{json, Value};

/// Omp.mode.k: supervised asks before writes and commands (always-ask: only reading runs unasked), accept edits lets writes and edits run
/// (write), auto and full access ask nothing (yolo).
pub fn mode(runtime: &str) -> &'static str { match runtime { "approval-required" => "always-ask", "auto-accept-edits" => "write", _ => "yolo" } }
/// Omp.ext
pub const EXT: &str = include_str!("omp_ext.js");
/// Omp.approval.title
pub const APPROVAL_TITLE: &str = "Allow tool: ";

/// Omp.init: deltas only, then the session (two lines).
pub fn init() -> Vec<String> { vec![cmd("0", "set_event_filter", vec![("events", Value::Null), ("messageUpdates", json!("delta"))]), pi::init()] }
pub fn prompt(text: &str) -> String { cmd("2", "prompt", vec![("message", json!(text))]) }
pub use pi::stats;
/// Omp.dir: a thread's session folder (under Backplane's home), from its id.
pub fn dir(home: &str, thread: &str) -> String { format!("{home}/omp/sessions/{}", pi::safe(thread)) }
/// Effort.of("omp", e): the level omp takes, else its default.
pub fn effort(e: &str) -> &str { if pi::OMP_LEVELS.contains(&e) { e } else { "" } }
/// OmpLaunch.args (after the program): omp's approval mode, its thread's session folder, Backplane's extension and the instructions file.
pub fn args(mode_: &str, sessions: &str, files: &str, model: &str, effort_: &str) -> Vec<String> {
    let mut v: Vec<String> = ["--mode", "rpc-ui", "--approval-mode", mode_, "--session-dir", sessions, "--continue", "-e", &format!("{files}/backplane.js"), "--append-system-prompt", &format!("{files}/system-prompt.txt")].iter().map(|x| x.to_string()).collect();
    v.extend(opt("--model", model)); v.extend(opt("--thinking", effort_)); v
}

// ---- Failures ----
fn signin(low: &str) -> bool { low.contains("no api key") || low.contains("no model selected") || low.contains("/login") || low.contains("unauthorized") }
/// Omp.hint
pub fn hint(msg: &str) -> String {
    let low = dl::take(msg, 400).to_lowercase();
    if low.contains("model not found") { format!("{msg} (pick another Oh My Pi model in the composer)") }
    else if signin(&low) { format!("{msg} (sign Oh My Pi in once: run `omp` and use /login, or set the provider's API key)") } else { msg.to_string() }
}
fn fail(a: &mut Acp, msg: &str) -> Out { a.done = true; Out::emit(vec![pi::failed(&hint(msg))]) }

// ---- Replies to our commands (by id) ----
fn lost(resumed: bool, count: &str) -> Vec<Value> {
    if resumed && count == "0" { vec![notice("Oh My Pi had no saved conversation for this thread, so this turn starts without the earlier context. This thread's history in Backplane is kept.")] } else { vec![] }
}
fn opened(a: &mut Acp, t: &pi::Turn, d: &Value) -> Out {
    let sid = gs(d, "sessionId", &t.session).to_string(); let count = raw(d, "messageCount", "0");
    a.sid = sid.clone();
    let mut e = vec![event("thread.started", vec![("thread_id", json!(sid))])]; e.extend(lost(!t.session.is_empty(), &count));
    Out { send: vec![prompt(&t.text)], emit: e, asks: vec![] }
}
fn reply(a: &mut Acp, t: &pi::Turn, o: &Value) -> Out {
    let ok = dl::gb(o, "success", false);
    match (gs(o, "id", ""), ok) {
        ("1", true) => opened(a, t, dl::go(o, "data")),
        // a prompt omp finished itself (a builtin slash command) starts no run
        ("2", true) => if dl::gb(dl::go(o, "data"), "agentInvoked", true) { Out::none() } else { finished(a) },
        ("3", true) => pi::counted(a, dl::go(o, "data")),
        ("3", false) => finished(a),
        ("0", false) => Out::none(),
        (_, false) => fail(a, gs(o, "error", "omp refused the command")),
        _ => Out::none(),
    }
}
/// Omp.result: the prompt's run is over: counted when it completed, else failed.
fn result(a: &mut Acp, o: &Value) -> Out {
    let status = gs(o, "status", "completed");
    if status == "completed" { Out { send: vec![stats()], ..Out::none() } }
    else if status == "aborted" { fail(a, "Oh My Pi aborted the turn") }
    else { let err = a.err.clone(); fail(a, or(gs(dl::go(o, "error"), "message", ""), or(&err, "Oh My Pi's turn failed"))) }
}

// ---- Tool calls ----
/// Omp.label: a call's line, as Pi's; a Backplane tool omp reached through its xd:// device (a write to xd://mcp__backplane__<tool>) by its own name.
pub fn label(name: &str, args: &Value) -> String {
    let p = gs(args, "path", "");
    if p.starts_with("xd://mcp__backplane__") { format!("backplane {}", dl::drop(p, 21)) } else { pi::label(name, args) }
}

// ---- Dialogs ----
fn first(xs: &[String]) -> String { xs.first().cloned().unwrap_or_default() }
fn label_of(xs: &[String], part: &str) -> String { xs.iter().find(|x| x.contains(part)).cloned().unwrap_or_default() }
fn opts(o: &Value) -> Vec<String> { dl::elems(dl::go(o, "options")).iter().map(|x| match x { Value::String(s) => s.clone(), o => jshow(o) }).collect() }
/// Omp.ask: an approval: the tool (the title's first line), what it would do (the rest), and the labels each answer picks.
pub fn ask(o: &Value, opts: &[String]) -> Value {
    let rest = dl::drop(gs(o, "title", ""), APPROVAL_TITLE.chars().count()); let lines: Vec<String> = rest.split('\n').map(str::to_string).collect();
    dl::line(&dl::id_of(o), "approval", "pi", vec![("tool", json!(first(&lines))), ("detail", json!(lines.iter().skip(1).cloned().collect::<Vec<_>>().join("\n"))),
        ("once", json!(first(opts))), ("session", json!(label_of(opts, "for this session"))), ("deny", json!(label_of(opts, "Deny")))])
}
fn ui(t: &pi::Turn, o: &Value) -> Out {
    let (m, title) = (gs(o, "method", ""), gs(o, "title", ""));
    if m == "select" && title.starts_with(APPROVAL_TITLE) {
        let e = ask(o, &opts(o));
        // asked in a mode that asks nothing (omp should not): allowed once
        if t.ask { Out { asks: vec![e], ..Out::none() } } else { Out { send: vec![dl::reply(&e, "accept")], ..Out::none() } }
    }
    else if m == "notify" { if gs(o, "notifyType", "info") != "info" { Out::emit(vec![notice(&format!("Oh My Pi: {}", gs(o, "message", "")))]) } else { Out::none() } }
    else if matches!(m, "select" | "confirm" | "input" | "editor") { Out { asks: vec![pi::question(o, "Oh My Pi")], ..Out::none() } }
    else { Out::none() }
}

/// Omp.line: one line from omp. Lines this turn reads nothing from (the whole conversation, the system prompt and the command list come in some
/// of them) fall to the default arm; skips them by their first bytes before parsing, which changes nothing observable.
pub fn line(a: &mut Acp, t: &pi::Turn, o: &Value) -> Out {
    match gs(o, "type", "") {
        "response" => reply(a, t, o),
        "message_update" => pi::update(a, dl::go(o, "assistantMessageEvent")),
        "tool_execution_start" => Out::emit(vec![pi::call_item(o, label(gs(o, "toolName", "tool"), dl::go(o, "args")))]),
        "tool_execution_end" => Out::emit(vec![pi::done(o)]),
        "message_end" => { pi::msg_end(dl::go(o, "message"), a); Out::none() }
        "prompt_result" => result(a, o),
        "extension_ui_request" => ui(t, o),
        "auto_retry_start" => Out::emit(vec![notice(&format!("Oh My Pi is retrying (attempt {} of {}): {}", raw(o, "attempt", "?"), raw(o, "maxAttempts", "?"), gs(o, "errorMessage", "")))]),
        "compaction_start" => Out::emit(vec![notice("Oh My Pi is compacting the conversation")]),
        "extension_error" => Out::emit(vec![notice(&format!("An Oh My Pi extension failed ({}): {}", gs(o, "event", ""), gs(o, "error", "")))]),
        _ => Out::none(),
    }
}

static LAUNCHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// OmpLaunch.prepare: one private folder a turn under `<home>/omp` (0700) holding the instructions and the extension (0600, created exclusively),
/// so the prompt never enters argv. Removed by `remove` after the process exits.
/// NOTE: masks the prompt (Vx.Vx.mask, the secret vault) before it is written; the Rust hub has no vault yet, so the actor must pass `TurnIn.prompt` masked once it does.
pub fn prepare(home: &str, prompt: &str, extension: &str) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write; use crate::plat::fs::{DirBuilderExt, OpenOptionsExt};
    let root = std::path::Path::new(home).join("omp"); std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&root)?;
    let n = LAUNCHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = root.join(format!("launch-{}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0), n));
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let put = |name: &str, text: &str| -> std::io::Result<()> { std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(dir.join(name))?.write_all(text.as_bytes()) };
    if let Err(e) = put("system-prompt.txt", prompt).and_then(|_| put("backplane.js", extension)).and_then(|_| put("settings.yml", "mcp:\n  enableProjectConfig: false\n")) { let _ = std::fs::remove_dir_all(&dir); return Err(e) }
    Ok(dir)
}
/// OmpLaunch.remove: only the folder `prepare` returned.
pub fn remove(dir: &std::path::Path) { let _ = std::fs::remove_dir_all(dir); }

/// The driver of one Oh My Pi turn.
pub struct OmpDriver { acp: Acp, turn: pi::Turn, launch: std::cell::RefCell<Option<std::path::PathBuf>>, overlays: std::cell::RefCell<String> }
impl OmpDriver { pub fn new() -> OmpDriver { OmpDriver { acp: Acp::default(), turn: pi::Turn::default(), launch: std::cell::RefCell::new(None), overlays: Default::default() } } }
impl Default for OmpDriver { fn default() -> Self { Self::new() } }

impl OmpDriver {
    /// OmpLaunch.prepare + Grok.failed: the turn's private launch folder, or the words of a turn that could not start (the actor says "could not start omp: " first).
    pub fn prepare_turn(&self, a: &TurnIn) -> Result<(), String> {
        let dir = prepare(&a.home, &a.prompt, EXT).map_err(|e| launch_why(&e))?;
        let inherited = std::env::var_os("PI_CONFIG_FILES").unwrap_or_default();
        let paths = std::env::split_paths(&inherited).filter(|p| !p.as_os_str().is_empty()).chain([dir.join("settings.yml")]);
        let overlays = std::env::join_paths(paths).ok().and_then(|p| p.into_string().ok());
        let Some(overlays) = overlays else {
            remove(&dir);
            return Err("Oh My Pi could not load Backplane’s project MCP policy overlay".into())
        };
        *self.overlays.borrow_mut() = overlays;
        *self.launch.borrow_mut() = Some(dir);
        Ok(())
    }
}
/// Proto.install
pub const INSTALL: &str = "Install Oh My Pi (https://github.com/can1357/oh-my-pi), then sign in: run `omp` and use /login.";
/// OmpLaunch.why: ENOENT and EIO have words of their own.
pub fn launch_why(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(2) => "Oh My Pi CLI or a required launch path was not found (ENOENT); check omp on the hub's PATH and its working directory".into(),
        Some(5) => "Oh My Pi launch failed (EIO); check its executable and permissions on the working directory and private launch files".into(),
        _ => e.to_string(),
    }
}

impl Driver for OmpDriver {
    /// OmpRun.prepared: omp is never started without its private launch folder; the actor adds "could not start omp: " before and the hint after.
    fn prepare(&mut self, a: &TurnIn) -> Result<(), String> { self.prepare_turn(a) }
    fn install_hint(&self) -> Option<String> { Some(INSTALL.into()) }
    /// Proto.gone
    fn exit_why(&self, _code: i32) -> Option<String> { Some("omp exited before the turn ended (is it signed in? run `omp` and use /login)".into()) }
    /// The launch folder is made by `prepare_turn` (OmpRun.prepared: omp is never started without it). The agents lane calls that first (see the
    /// request for a `Driver::prepare` hook); until it does, the first `argv` makes it, and only a failure there is left to omp.
    fn argv(&self, a: &TurnIn) -> Vec<String> {
        if self.launch.borrow().is_none() { let _ = self.prepare_turn(a); }
        let files = self.launch.borrow().as_ref().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        let mut v = args(mode(&a.runtime), &dir(&a.home, &a.thread), &files, pi::model(&a.model), effort(&a.effort));
        v.extend(a.speed_args.iter().cloned()); v // the speed dial: `--service-tier priority|ultrafast` (agents/speed.rs)
    }
    fn env(&self, a: &TurnIn) -> Vec<(String, String)> {
        let mut env = vec![("BACKPLANE_OMP_MCP".into(), a.mcp_url.clone()), ("BACKPLANE_OMP_PCBPARTS".into(), a.pcbparts_url.clone())];
        env.extend(crate::mcpx::gen::extension_env(&a.mcp.acp, "BACKPLANE_OMP_SERVERS"));
        let overlay = self.overlays.borrow();
        if !overlay.is_empty() { env.push(("PI_CONFIG_FILES".into(), overlay.clone())); }
        env
    }
    fn start(&mut self, a: &TurnIn) -> Vec<String> {
        self.turn = pi::Turn { text: a.text.clone(), session: a.session.clone(), ask: pi::asks(&a.runtime) }; self.acp = Acp::default(); init()
    }
    fn on_line(&mut self, line_: &Value) -> Reaction { if !line_.is_object() { return Reaction::default() } line(&mut self.acp, &self.turn, line_).into_reaction() }
    fn ask_info(&self, request: &Value) -> Option<AskInfo> { dl::ask_info(request) }
    fn answer(&mut self, request: &Value, answer: &str) -> Vec<String> { vec![dl::reply(request, answer)] }
    fn ends_on_turn_end(&self) -> bool { true }
}
impl Drop for OmpDriver { fn drop(&mut self) { if let Some(d) = self.launch.borrow_mut().take() { remove(&d) } } }

pub fn driver(provider: &str) -> Option<Made> { if provider == "omp" { Some(Made { cli: "omp", driver: Box::new(OmpDriver::new()) }) } else { None } }

#[cfg(test)]
mod tests {
    use super::*;
    trait Rx { fn asks(&self) -> Vec<Value>; fn plain(&self) -> Vec<Value>; }
    impl Rx for Reaction {
        fn asks(&self) -> Vec<Value> { self.shapes.iter().filter(|s| s["type"] == "bp.ask").map(|s| s["request"].clone()).collect() }
        fn plain(&self) -> Vec<Value> { self.shapes.iter().filter(|s| s["type"] != "bp.ask").cloned().collect() }
    }
    fn ti(runtime: &str) -> TurnIn { TurnIn { thread: "t1".into(), gen: "9".into(), home: "/h".into(), runtime: runtime.into(), text: "hi".into(), prompt: "P".into(), mcp_url: "http://m".into(), ..TurnIn::default() } }
    fn feed(d: &mut OmpDriver, lines: &[&str]) -> Vec<Reaction> { lines.iter().map(|l| d.on_line(&serde_json::from_str(l).unwrap())).collect() }

    #[test] fn the_command_line_is_the_hubs() {
        let d = OmpDriver::new(); let mut a = ti("auto-accept-edits"); a.model = "default".into(); a.effort = "auto".into();
        let dir_ = crate::plat::tmp::uncreated("omp-argv"); a.home = dir_.to_string_lossy().into(); a.prompt = "THE PROMPT".into();
        let v = d.argv(&a); let launch = d.launch.borrow().clone().unwrap();
        assert_eq!(v, vec!["--mode", "rpc-ui", "--approval-mode", "write", "--session-dir", &format!("{}/omp/sessions/t1", a.home), "--continue", "-e", &format!("{}/backplane.js", launch.display()),
            "--append-system-prompt", &format!("{}/system-prompt.txt", launch.display()), "--thinking", "auto"]);
        assert!(!v.iter().any(|x| x == "THE PROMPT")); // never in argv
        assert_eq!(std::fs::read_to_string(launch.join("system-prompt.txt")).unwrap(), "THE PROMPT"); assert_eq!(std::fs::read_to_string(launch.join("backplane.js")).unwrap(), EXT);
        { use crate::plat::fs::PermissionsExt; assert_eq!(crate::plat::fs::mode_bits(std::fs::metadata(launch.join("system-prompt.txt")).unwrap().permissions().mode() & 0o777, 0o600), 0o600); assert_eq!(crate::plat::fs::mode_bits(std::fs::metadata(&launch).unwrap().permissions().mode() & 0o777, 0o700), 0o700); }
        assert_eq!(&d.env(&a)[..2], [("BACKPLANE_OMP_MCP".to_string(), "http://m".to_string()), ("BACKPLANE_OMP_PCBPARTS".into(), String::new())]);
        assert_eq!(std::fs::read_to_string(launch.join("settings.yml")).unwrap(), "mcp:\n  enableProjectConfig: false\n");
        drop(d); assert!(!launch.exists());
        a.model = "openai/gpt".into(); a.effort = "turbo".into(); let d2 = OmpDriver::new(); let v2 = d2.argv(&a); assert_eq!(&v2[v2.len() - 2..], ["--model", "openai/gpt"]); drop(d2);
    }
    /// The extension run by node itself with a stand-in for Oh My Pi, which waits for all of it before a turn starts.
    #[test] fn a_projects_silent_http_server_is_given_up_at_the_start_and_said() {
        let Some(node) = crate::agents::proc::find_in(crate::agents::proc::search_dirs(), "node", cfg!(windows)) else { eprintln!("no node on this machine: the extension is not run here"); return };
        let d = crate::plat::tmp::uncreated("omp-limit"); std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("omp.mjs"), EXT).unwrap();
        std::fs::write(d.join("t.mjs"), r#"
import omp from './omp.mjs'; import assert from 'node:assert';
const real = AbortSignal.timeout.bind(AbortSignal), limits = [];
AbortSignal.timeout = ms => { limits.push(ms); return real(20); };
const alive = setInterval(() => {}, 1000);
for (const silent of ['initialize', 'tools/list', 'the body']) {
  process.env.BACKPLANE_OMP_MCP = 'http://a/own'; limits.length = 0;
  process.env.BACKPLANE_OMP_SERVERS = JSON.stringify(['silent', 'good'].map(n => ({ type: 'http', name: 'project-' + n, url: 'http://a/' + n, headers: [] })));
  const sent = [], got = {}, said = [];
  globalThis.fetch = async (url, { body, signal }) => {
    const q = JSON.parse(body); sent.push([url, q.method, signal]);
    const never = () => new Promise((_, no) => signal?.addEventListener('abort', () => no(signal.reason)));
    if (url.endsWith('silent') && q.method === silent) return never();
    return { headers: new Map(), text: () => url.endsWith('silent') && silent === 'the body' ? never() : JSON.stringify({ result: q.method === 'tools/list' ? { tools: [{ name: 'z' }] } : { content: [] } }) };
  };
  await omp({ registerTool: t => { got[t.name] = t; }, on: (e, f) => { assert.equal(e, 'session_start'); f(null, { ui: { notify: (text, kind) => said.push([text, kind]) } }); } });
  assert.deepEqual(Object.keys(got).sort(), ['mcp__backplane__z', 'mcp__project-good__z'], silent);
  assert.equal(said.length, 1, silent); assert.match(said[0][0], /^The project-silent tools are not available: .*timeout/); assert.equal(said[0][1], 'warning');
  assert(limits.length >= 4 && limits.every(ms => ms === 30_000), silent);
  assert(sent.filter(s => s[0].endsWith('own')).every(s => s[2] === undefined), "Backplane's own server is waited for");
  // a tool call has the turn's own signal and no limit
  const n = limits.length, turn = new AbortController().signal; await got['mcp__project-good__z'].execute('1', {}, turn); await got['mcp__project-good__z'].execute('2', {});
  assert.equal(limits.length, n); assert.equal(sent.at(-2)[2], turn); assert.equal(sent.at(-1)[2], undefined);
}
clearInterval(alive); console.log('all good');
"#).unwrap();
        let o = std::process::Command::new(node).arg("t.mjs").current_dir(&d).output().unwrap(); let _ = std::fs::remove_dir_all(&d);
        assert!(String::from_utf8_lossy(&o.stdout).contains("all good"), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    }
    #[test] fn a_completed_turn_counts_the_sessions_totals() {
        let mut d = OmpDriver::new(); d.start(&ti("full-access"));
        let r = feed(&mut d, &[
            r#"{"type":"response","id":"1","success":true,"data":{"sessionId":"S2","messageCount":3}}"#,
            r#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"Done."}}"#,
            r#"{"type":"prompt_result","status":"completed"}"#,
            r#"{"type":"response","id":"3","success":true,"data":{"tokens":{"input":100,"cacheRead":40,"cacheWrite":5,"output":20,"reasoning":7},"cost":0.0123,"contextUsage":{"tokens":900,"contextWindow":200000}}}"#]);
        assert_eq!(r[0].send, vec![r#"{"id":"2","type":"prompt","message":"hi"}"#]);
        assert_eq!(r[2].send, vec![r#"{"id":"3","type":"get_session_stats"}"#]); assert!(r[2].plain().is_empty());
        assert_eq!(r[3].plain(), vec![json!({"type":"item.completed","item":{"type":"agent_message","text":"Done."}}), json!({"type":"context.usage","used":900,"window":200000}),
            json!({"type":"turn.completed","usage":{"input_tokens":140,"cached_input_tokens":40,"cache_write_input_tokens":5,"output_tokens":20,"reasoning_output_tokens":7,"cost_usd":0.0123}})]);
    }
    #[test] fn an_aborted_or_failed_run_fails_the_turn() {
        let mut d = OmpDriver::new(); d.start(&ti("full-access"));
        assert_eq!(feed(&mut d, &[r#"{"type":"prompt_result","status":"aborted"}"#])[0].plain(), vec![json!({"type":"turn.failed","message":"Oh My Pi aborted the turn"})]);
        let mut d = OmpDriver::new(); d.start(&ti("full-access"));
        assert_eq!(feed(&mut d, &[r#"{"type":"prompt_result","status":"error","error":{"message":"No API key for x"}}"#])[0].plain(),
            vec![json!({"type":"turn.failed","message":"No API key for x (sign Oh My Pi in once: run `omp` and use /login, or set the provider's API key)"})]);
        let mut d = OmpDriver::new(); d.start(&ti("full-access"));
        let r = feed(&mut d, &[r#"{"type":"message_end","message":{"role":"assistant","stopReason":"error","errorMessage":"provider down"}}"#, r#"{"type":"prompt_result","status":"error"}"#]);
        assert_eq!(r[1].plain(), vec![json!({"type":"turn.failed","message":"provider down"})]);
        let mut d = OmpDriver::new(); d.start(&ti("full-access"));
        assert_eq!(feed(&mut d, &[r#"{"type":"prompt_result","status":"error"}"#])[0].plain(), vec![json!({"type":"turn.failed","message":"Oh My Pi's turn failed"})]);
        let mut d = OmpDriver::new(); d.start(&ti("full-access"));
        let r = feed(&mut d, &[r#"{"type":"response","id":"0","success":false,"error":"x"}"#, r#"{"type":"response","id":"2","success":false,"error":"Model not found: m"}"#]);
        assert!(r[0].plain().is_empty()); assert_eq!(r[1].plain(), vec![json!({"type":"turn.failed","message":"Model not found: m (pick another Oh My Pi model in the composer)"})]);
    }
    const SELECT: &str = r#"{"type":"extension_ui_request","id":"a1","method":"select","title":"Allow tool: bash\nrm -rf x\nin /tmp","options":["Approve","Approve bash for this session","Deny"]}"#;
    #[test] fn omps_approval_select_goes_to_the_person_and_the_label_comes_back() {
        let mut d = OmpDriver::new(); d.start(&ti("approval-required"));
        let r = feed(&mut d, &[SELECT]);
        assert_eq!(jshow(&r[0].asks()[0]), r#"{"jsonrpc":"2.0","id":"a1","method":"bp/ask","params":{"kind":"approval","proto":"pi","tool":"bash","detail":"rm -rf x\nin /tmp","once":"Approve","session":"Approve bash for this session","deny":"Deny"}}"#.replace("\\n", "\\n"));
        assert_eq!(d.answer(&r[0].asks()[0], "accept"), vec![r#"{"type":"extension_ui_response","id":"a1","value":"Approve"}"#]);
        assert_eq!(d.answer(&r[0].asks()[0], "session"), vec![r#"{"type":"extension_ui_response","id":"a1","value":"Approve bash for this session"}"#]);
        assert_eq!(d.answer(&r[0].asks()[0], "decline"), vec![r#"{"type":"extension_ui_response","id":"a1","value":"Deny"}"#]);
        assert_eq!(d.answer(&r[0].asks()[0], ""), vec![r#"{"type":"extension_ui_response","id":"a1","value":"Deny"}"#]);
        let mut d = OmpDriver::new(); d.start(&ti("full-access"));
        let r = feed(&mut d, &[SELECT]);
        assert!(r[0].asks().is_empty()); assert_eq!(r[0].send, vec![r#"{"type":"extension_ui_response","id":"a1","value":"Approve"}"#]);
    }
}
