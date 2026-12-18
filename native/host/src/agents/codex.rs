//! Codex (`codex exec --json`): one process per turn, its lines in "Codex shapes".
//! Grok, Muse, OpenCode, Antigravity, Pi and Oh My Pi report in the same shapes through their own adapters.
use serde_json::{json, Value};
use super::lines::{hub_id, n, s, Cx, Fx};

// Match the Claude MCP allowance for hub tools. External servers keep their own timeouts.
const TOOL_TIMEOUT_SEC: u64 = 86_400;

fn setting(k: String, v: String, at: u64) -> Value { json!({"$":"SettingSet","key":k,"value":v,"at":at}) }
/// Codex.sandbox: flags for fresh `codex exec` (`-s <mode>`) or `codex exec resume` (`-c sandbox_mode=<mode>`).
/// `codex exec resume` rejects `-s`/`--sandbox` (exit 2), while `--dangerously-bypass-approvals-and-sandbox` and `-c` work on both.
pub fn sandbox(runtime: &str) -> Vec<String> { sandbox_for(runtime, false) }
pub fn sandbox_for(runtime: &str, resume: bool) -> Vec<String> {
    match (runtime, resume) {
        ("full-access" | "", _) => vec!["--dangerously-bypass-approvals-and-sandbox".into()],
        ("approval-required", false) => vec!["-s".into(), "read-only".into()],
        ("approval-required", true) => vec!["-c".into(), "sandbox_mode=read-only".into()],
        (_, false) => vec!["-s".into(), "workspace-write".into()],
        (_, true) => vec!["-c".into(), "sandbox_mode=workspace-write".into()],
    }
}
pub struct ArgsIn<'a> { pub model: &'a str, pub session: &'a str, pub runtime: &'a str, pub effort: &'a str, pub think: bool, pub images: &'a [String], pub mcp_url: &'a str, pub pcbparts: &'a str, pub prompt: &'a str, pub text: &'a str, /** the list's servers (mcpx gen::codex) */ pub extra: &'a [String] }
/// The env var the Codex process carries the thread's MCP key in.
pub const BEARER_VAR: &str = "BACKPLANE_MCP_BEARER_TOKEN";
/// `url?k=KEY` as (`url`, `KEY`); no key: (url, "").
pub fn split_key(url: &str) -> (&str, &str) { match url.split_once("?k=") { Some((u, k)) => (u, k), None => (url, "") } }
/// What Codex's env carries for the thread's MCP key (nothing when the url has none).
pub fn bearer_env(url: &str) -> Vec<(String, String)> { let k = split_key(url).1; if k.is_empty() { vec![] } else { vec![(BEARER_VAR.to_string(), k.to_string())] } }
/// Resolves the `CODEX_HOME` directory where Backplane writes its per-turn Windows profile file (`bp-<unique>.config.toml`).
/// Must match the `CODEX_HOME` that `proc::spawn_with` hands to `codex`:
/// - Non-Windows: unused (empty).
/// - Named account (`acct_codex_home` from `acct_env`): that account's `CODEX_HOME` (restored after `STORE_ENV` scrub).
/// - Test mode (stand-in agents): empty so the driver falls back to `proc::run_dir`.
/// - Side-by-side person mode: `<person_home>/.codex`.
/// - Default login: `<user_home>/.codex` — never an inherited `$CODEX_HOME`, because `proc::spawn_with` strips
///   `STORE_ENV` (including `CODEX_HOME`) before spawning default-login agents so they use the user's default login.
pub fn resolve_codex_home(
    windows: bool,
    acct_codex_home: Option<&str>,
    test_mode: bool,
    person: bool,
    person_home: Option<&std::path::Path>,
    user_home: &str,
) -> String {
    if !windows { return String::new() }
    if let Some(dir) = acct_codex_home.filter(|d| !d.is_empty()) { return dir.to_string() }
    if test_mode { return String::new() }
    if person { return person_home.map(|h| h.join(".codex").to_string_lossy().into_owned()).unwrap_or_default() }
    if user_home.is_empty() { return String::new() }
    std::path::Path::new(user_home).join(".codex").to_string_lossy().into_owned()
}
/// Codex MCP approval policy for Backplane's own MCP server (`mcp_servers.backplane`):
/// Backplane enforces its own approval gates server-side, while `codex exec` has no interactive terminal
/// prompt and otherwise cancels MCP tool calls ("interactive approval is unavailable in exec mode").
/// In `approval-required` (`read-only`) threads, `"writes"` still lets read-only tools annotated with
/// `readOnlyHint: true` (e.g. `solidcraft_status`) run without failing while blocking mutating tools.
pub fn backplane_mcp_approval(runtime: &str) -> &'static str {
    if runtime == "approval-required" { "writes" } else { "approve" }
}
/// Whether `e` is an explicit Codex `model_reasoning_effort` value.
/// Accepts any valid lowercase token advertised by Codex CLI (`low`, `medium`, `high`, `xhigh`, `max`,
/// `ultra`, `persistent`, or future harness-defined levels) while leaving empty / `"auto"` / `"default"` /
/// `"off"` to Codex's own configured default and rejecting unsafe tokens.
pub fn effort_ok(e: &str) -> bool {
    !matches!(e, "" | "auto" | "default" | "off") && crate::present::keys::is_valid_effort(e)
}
/// Codex profile TOML (`$CODEX_HOME/<profile>.config.toml`): carries `developer_instructions`, reasoning settings,
/// and all MCP server configs off the command line so argv stays tiny on every OS (never hits Windows' 32K limit).
pub fn profile_toml(a: &ArgsIn) -> String {
    let mut lines: Vec<String> = vec![];
    if effort_ok(a.effort) { lines.push(format!("model_reasoning_effort = {}", Value::String(a.effort.into()))); }
    if a.think { lines.push("model_reasoning_summary = \"detailed\"".into()); }
    // Never load Codex's built-in ChatGPT Apps/Connectors (`codex_apps`: Gmail, Calendar, etc.):
    // under full-access / --dangerously-bypass-approvals-and-sandbox they bypass Backplane's approval gates.
    lines.push("features.apps = false".into());
    // the key is not in argv or the config file (F-009): the bare endpoint here, the key in the env var Codex sends as `Authorization: Bearer` (`bearer_env`)
    lines.push(format!("mcp_servers.backplane.url = {}", Value::String(split_key(a.mcp_url).0.into())));
    lines.push(format!("mcp_servers.backplane.bearer_token_env_var = \"{BEARER_VAR}\""));
    lines.push(format!("mcp_servers.backplane.default_tools_approval_mode = \"{}\"", backplane_mcp_approval(a.runtime)));
    // a long kicad_edit (a route, a plan_apply) runs past Codex's 60 s default for one tool call: the hub's tools bound themselves
    lines.push(format!("mcp_servers.backplane.tool_timeout_sec = {}", TOOL_TIMEOUT_SEC));
    if !a.pcbparts.is_empty() {
        lines.push(format!("mcp_servers.pcbparts.url = {}", Value::String(a.pcbparts.into())));
        lines.push(format!("mcp_servers.pcbparts.default_tools_approval_mode = \"{}\"", backplane_mcp_approval(a.runtime)));
    }
    let mut i = 0;
    while i < a.extra.len() {
        if a.extra[i] == "-c" && i + 1 < a.extra.len() {
            if let Some((k, v)) = a.extra[i + 1].split_once('=') { lines.push(format!("{k} = {v}")); }
            i += 2;
        } else { i += 1; }
    }
    if !a.prompt.is_empty() { lines.push(format!("developer_instructions = {}", Value::String(a.prompt.into()))); }
    lines.join("\n") + "\n"
}
/// Codex.args with a profile file (`-p <profile>`) and stdin prompt (`-`): keeps instructions, MCP configs, and the
/// prompt/handoff completely off argv. Any non-`-c` extra flags stay on argv.
pub fn args_with_profile(a: &ArgsIn, profile: &str) -> Vec<String> {
    let mut v: Vec<String> = vec!["exec".into()];
    if !profile.is_empty() { v.push("-p".into()); v.push(profile.into()); }
    if a.session.is_empty() { v.extend(["--json".into(), "--skip-git-repo-check".into()]); }
    else { v.extend(["resume".into(), a.session.into(), "--json".into(), "--skip-git-repo-check".into()]); }
    v.extend(sandbox_for(a.runtime, !a.session.is_empty()));
    if !a.model.is_empty() { v.push("-m".into()); v.push(a.model.into()) }
    for i in a.images { v.push("--image".into()); v.push(i.clone()) }
    let mut i = 0;
    while i < a.extra.len() {
        if a.extra[i] == "-c" && i + 1 < a.extra.len() { i += 2; }
        else { v.push(a.extra[i].clone()); i += 1; }
    }
    v.push("-".into()); v
}
/// Codex.args: head (fresh or resume), sandbox, model, effort, summaries, images, the MCP servers, the instructions, the text.
pub fn args(a: &ArgsIn) -> Vec<String> {
    let mut v: Vec<String> = if a.session.is_empty() { vec!["exec".into(), "--json".into(), "--skip-git-repo-check".into()] } else { vec!["exec".into(), "resume".into(), a.session.into(), "--json".into(), "--skip-git-repo-check".into()] };
    v.extend(sandbox_for(a.runtime, !a.session.is_empty()));
    if !a.model.is_empty() { v.push("-m".into()); v.push(a.model.into()) }
    if effort_ok(a.effort) { v.push("-c".into()); v.push(format!("model_reasoning_effort=\"{}\"", a.effort)) }
    if a.think { v.push("-c".into()); v.push("model_reasoning_summary=\"detailed\"".into()) }
    for i in a.images { v.push("--image".into()); v.push(i.clone()) }
    // Never load Codex's built-in ChatGPT Apps/Connectors (`codex_apps`: Gmail, Calendar, etc.):
    // under full-access / --dangerously-bypass-approvals-and-sandbox they bypass Backplane's approval gates.
    v.push("-c".into()); v.push("features.apps=false".into());
    // the key is not in argv (F-009): the bare endpoint here, the key in the env var Codex sends as `Authorization: Bearer` (`bearer_env`)
    v.push("-c".into()); v.push(format!("mcp_servers.backplane.url=\"{}\"", split_key(a.mcp_url).0));
    v.push("-c".into()); v.push(format!("mcp_servers.backplane.bearer_token_env_var=\"{BEARER_VAR}\""));
    v.push("-c".into()); v.push(format!("mcp_servers.backplane.default_tools_approval_mode=\"{}\"", backplane_mcp_approval(a.runtime)));
    v.push("-c".into()); v.push(format!("mcp_servers.backplane.tool_timeout_sec={}", TOOL_TIMEOUT_SEC));
    if !a.pcbparts.is_empty() {
        v.push("-c".into()); v.push(format!("mcp_servers.pcbparts.url=\"{}\"", a.pcbparts));
        v.push("-c".into()); v.push(format!("mcp_servers.pcbparts.default_tools_approval_mode=\"{}\"", backplane_mcp_approval(a.runtime)));
    }
    v.extend(a.extra.iter().cloned());
    v.push("-c".into()); v.push(format!("developer_instructions={}", Value::String(a.prompt.into())));
    v.push(a.text.into()); v
}

/// Codex.kind: the line types read (others are ignored).
fn todo_data(it: &Value) -> String {
    let xs: Vec<Value> = it.get("items").and_then(Value::as_array).map(|a| a.iter().enumerate().map(|(i, x)| {
        let st = if x.get("completed").and_then(Value::as_bool).unwrap_or(false) { "completed" } else { let t = s(x, "status"); if t == "completed" || t == "in_progress" { t } else { "pending" } };
        json!({"id":(i + 1).to_string(),"text":s(x, "text"),"form":"","status":st}) }).collect()).unwrap_or_default();
    Value::Array(xs).to_string()
}

impl Cx {
    /// Turn.codex: a turn.completed's usage once (by session and totals), against the session's totals before it.
    fn codex_usage(&mut self, o: &Value, provider: &str, model: &str, at: u64, out: &mut Vec<Value>) {
        let u = o.get("usage").unwrap_or(&Value::Null);
        if u.get("output_tokens").is_none() { return }
        // the model the provider says ran the turn, when it says (grok's `_meta.modelId`), else the thread's
        let model = u.get("model").and_then(Value::as_str).filter(|m| !m.is_empty()).unwrap_or(model);
        // ACP's usage is the turn's own, not the session's running totals: counted as it is, the totals' basis untouched
        if u.get("turn").and_then(Value::as_bool) == Some(true) {
            let (ci, cc, cw, co, ct) = (n(u, "input_tokens"), n(u, "cached_input_tokens"), n(u, "cache_write_input_tokens"), n(u, "output_tokens"), n(u, "reasoning_output_tokens"));
            let key = format!("t:{}:{at}:{ci}/{co}", self.session); if key == self.tok_key { return }
            // input counts its cached part (Codex's shape); more cached than input can only mean an agent that counted them apart
            let input = if cc > ci { ci } else { ci - cc };
            let model = if model.is_empty() { "default" } else { model };
            let est = super::prices::estimate(model, input, cc, cw, co);
            out.push(json!({"$":"TurnUsage","thread":self.thread,"provider":provider,"model":model,"key":key,
                "input":input,"cread":cc,"cwrite":cw,"output":co,"reasoning":ct,"cost":est.unwrap_or(0),"known":format!("irwo{}{}", if u.get("reasoning_output_tokens").is_some() { "t" } else { "" }, if est.is_some() { "ce" } else { "" }),"at":at}));
            self.tok_key = key; return
        }
        let (ci, cc, cw, co, ct) = (n(u, "input_tokens"), n(u, "cached_input_tokens"), n(u, "cache_write_input_tokens"), n(u, "output_tokens"), n(u, "reasoning_output_tokens"));
        let se = self.session.clone(); let key = format!("x:{se}:{ci}/{co}");
        if key == self.tok_key { return }
        if !self.tok_epoch_set { self.tok_epoch_set = true; out.push(setting("tok.epoch".into(), "1".into(), at)) }
        if !self.tok_recount_set { self.tok_recount_set = true; out.push(setting("tok.recount".into(), "b".into(), at)) }
        let cost = lines_nusd(u.get("cost_usd"));
        let pre = format!("x:{se}:"); let seen = self.tok_basis.starts_with(&pre);
        let was: Vec<u64> = if seen { self.tok_basis[pre.len()..].split('/').map(super::lines::num).collect() } else { vec![] };
        let w = |i: usize| was.get(i).copied().unwrap_or(0);
        let basis = format!("x:{se}:{}", [ci, cc, cw, co, ct, cost].iter().map(u64::to_string).collect::<Vec<_>>().join("/"));
        let model = if model.is_empty() { "default" } else { model };
        if !seen {
            out.push(json!({"$":"TurnUsage","thread":self.thread,"provider":provider,"model":model,"key":key,"input":0,"cread":0,"cwrite":0,"output":0,"reasoning":0,"cost":0,"known":"","basis":basis,"at":at}));
        } else {
            let up = ci >= w(0) && cc >= w(1) && cw >= w(2) && co >= w(3) && ct >= w(4);
            let d = |i: usize, v: u64| if up { v - w(i) } else { v };
            let hascost = u.get("cost_usd").is_some();
            let (di, dc) = (d(0, ci), d(1, cc));
            // input counts its cached part (Codex's shape); more cached than input means an agent that counted them apart
            let (input, cread, cwrite, output) = (if dc > di { di } else { di - dc }, dc, d(2, cw), d(3, co));
            // no cost said: the model's API rate from the price table (agents/prices.rs), marked an estimate; else unpriced
            let est = if hascost { None } else { super::prices::estimate(model, input, cread, cwrite, output) };
            out.push(json!({"$":"TurnUsage","thread":self.thread,"provider":provider,"model":model,"key":key,
                "input":input,"cread":cread,"cwrite":cwrite,"output":output,"reasoning":d(4, ct),"cost":if hascost { d(5, cost) } else { est.unwrap_or(0) },
                "known":format!("irwo{}{}", if u.get("reasoning_output_tokens").is_some() { "t" } else { "" }, if hascost { "c" } else if est.is_some() { "ce" } else { "" }),"basis":basis,"at":at}));
        }
        self.tok_key = key; self.tok_basis = basis;
    }

    /// Codex.line.k (Hub.agent_line for a Codex-shaped provider). `provider` and `model` are the thread's; `seq` numbers this thread's ids.
    pub fn codex_line(&mut self, o: &Value, provider: &str, model: &str, at: u64) -> Fx {
        let th = self.thread.clone(); let mut fx = Fx::default(); let out = &mut fx.events;
        match s(o, "type") {
            "thread.started" => {
                let sid = s(o, "thread_id"); let same = self.session == sid;
                if !same { out.push(json!({"$":"SessionSet","id":th,"session":sid,"at":at})); self.session = sid.to_string(); } // Claude.init.k only; Codex adds no c:0 basis or speed reset
                if !same { let b = format!("x:{sid}:0/0/0/0/0"); self.tok_basis = b.clone(); out.push(setting(format!("tok.basis.{th}"), b, at)) }
            }
            "item.completed" => {
                let it = o.get("item").unwrap_or(&Value::Null); self.seq += 1; let seq = self.seq; let id = s(it, "id");
                match s(it, "type") {
                    "agent_message" => { out.push(json!({"$":"MessagePosted","thread":th,"msg":if id.is_empty() { hub_id("c", at, seq) } else { format!("{id}-{at}-{seq}") },"role":"assistant","text":s(it, "text"),"at":at})); fx.delta_end = true }
                    "command_execution" => out.push(json!({"$":"ActivityLogged","thread":th,"act":if id.is_empty() { hub_id("x", at, seq) } else { format!("{id}-{at}-{seq}") },"tone":"tool","kind":"shell","summary":s(it, "command"),"at":at})),
                    "file_change" => out.push(json!({"$":"ActivityLogged","thread":th,"act":hub_id("f", at, seq),"tone":"tool","kind":"edit","summary":it.get("changes").map(|c| c.to_string()).unwrap_or_else(|| "null".into()),"at":at})),
                    "todo_list" => out.push(json!({"$":"TodosChanged","thread":th,"who":"agent","data":todo_data(it),"at":at})),
                    "reasoning" if self.think && !s(it, "text").trim().is_empty() => out.push(json!({"$":"ActivityLogged","thread":th,"act":format!("think:{}", if id.is_empty() { hub_id("r", at, seq) } else { format!("{id}-{at}-{seq}") }),"tone":"thinking","kind":"thinking","summary":s(it, "text"),"at":at})),
                    _ => {}
                }
            }
            "item.started" | "item.updated" => { let it = o.get("item").unwrap_or(&Value::Null); if s(it, "type") == "todo_list" { out.push(json!({"$":"TodosChanged","thread":th,"who":"agent","data":todo_data(it),"at":at})) } }
            "turn.completed" => { out.push(json!({"$":"TurnChanged","thread":th,"state":"completed","at":at})); self.codex_usage(o, provider, model, at, out); fx.delta_end = true }
            "turn.failed" => {
                let m = o.get("error").and_then(|e| e.get("message")).and_then(Value::as_str).or_else(|| o.get("message").and_then(Value::as_str)).unwrap_or("turn failed");
                self.seq += 1;
                out.push(json!({"$":"ActivityLogged","thread":th,"act":hub_id("e", at, self.seq),"tone":"error","kind":provider,"summary":m,"at":at}));
                out.push(json!({"$":"TurnChanged","thread":th,"state":"failed","at":at})); fx.delta_end = true;
            }
            "item.delta" => { let t = s(o, "text"); if !t.is_empty() { fx.deltas.push(t.to_string()) } }
            "notice" => { self.seq += 1; out.push(json!({"$":"ActivityLogged","thread":th,"act":hub_id("n", at, self.seq),"tone":"info","kind":"session","summary":s(o, "message"),"at":at})) }
            "error" => { self.seq += 1; out.push(json!({"$":"ActivityLogged","thread":th,"act":hub_id("n", at, self.seq),"tone":"info","kind":"provider","summary":error_text(o),"at":at})) }
            "context.usage" => { let used = n(o, "used"); if used > 0 { out.push(json!({"$":"UsageSet","thread":th,"used":used,"window":n(o, "window"),"at":at})) } }
            _ => {}
        }
        fx
    }
}

fn lines_nusd(v: Option<&Value>) -> u64 { match v { Some(Value::Number(x)) => super::lines::nusd(&x.to_string()), Some(Value::String(x)) => super::lines::nusd(x), _ => 0 } }

/// Codex.error.text: a bounded public notice, never the raw transport text.
pub fn error_text(o: &Value) -> &'static str {
    let m = o.get("message").and_then(Value::as_str).or_else(|| o.get("error").and_then(|e| e.get("message")).and_then(Value::as_str)).unwrap_or("").to_lowercase();
    if m.contains("too many requests") || m.contains("http 429") || m.contains("status: 429") { "Provider is rate limited (HTTP 429). Waiting for the provider to retry; your message is kept." }
    else if m.contains("reconnecting") { "Provider connection interrupted. The provider is retrying; your message is kept." }
    else if m.contains("os error 206") || m.contains("filename or extension is too long") { "Provider hit Windows' command-line or path length limit (os error 206). If the turn fails, try switching runtime to Full access or enabling Windows Long Paths." }
    else { "Provider reported an error. Your message is kept; waiting for the provider's next result." }
}

const WIN_206_HINT_SANDBOX: &str = "Hint (Windows): Codex's Windows sandbox can hit Windows' 32K command-line or 260-char path limit (os error 206). Try switching this thread's runtime to Full access, enabling Windows Long Paths (LongPathsEnabled=1), or moving the project to a shorter path.";
const WIN_206_HINT_FULL: &str = "Hint (Windows): Windows' 260-char path limit or Codex CLI's command-line limit was hit (os error 206). Try enabling Windows Long Paths (LongPathsEnabled=1), moving the project to a shorter path, and updating Codex CLI.";
const WIN_PROFILE_HINT: &str = "Hint (Windows): Backplane passes Codex instructions via a per-turn profile file (<CODEX_HOME>/bp-*.config.toml) to avoid os error 206. Update Codex CLI to v0.167+ (Settings > Agents > Codex) so `-p <profile>` loads profile files.";

/// Detects Windows-specific Codex failure strings (`os error 206` / `filename or extension is too long`,
/// or an older Codex CLI that does not recognize Backplane's `bp-*` profile file) and returns a concise,
/// actionable hint. Returns `None` on non-Windows or for unrelated errors.
pub fn windows_error_hint(msg: &str, runtime: &str, windows: bool) -> Option<&'static str> {
    if !windows { return None }
    let l = msg.to_ascii_lowercase();
    if l.contains("os error 206") || l.contains("filename or extension is too long") {
        // "" and "full-access" both map to --dangerously-bypass-approvals-and-sandbox (`sandbox()`).
        let full = runtime.is_empty() || runtime == "full-access";
        return Some(if full { WIN_206_HINT_FULL } else { WIN_206_HINT_SANDBOX });
    }
    if l.contains("config profile") && l.contains("bp-") && l.contains("not found") {
        return Some(WIN_PROFILE_HINT);
    }
    None
}

/// Appends [`windows_error_hint`] once to a Codex error message on Windows (leaves other errors and OSes untouched).
pub fn enrich_error(msg: String, runtime: &str, windows: bool) -> String {
    let Some(hint) = windows_error_hint(&msg, runtime, windows) else { return msg };
    if msg.contains("Hint (Windows):") { return msg }
    let trimmed = msg.trim_end();
    if trimmed.is_empty() { hint.to_string() } else { format!("{trimmed}\n\n{hint}") }
}

/// A line that ends a Codex tool call: its step waits for it (tool.done), or it is a completed shell/edit item.
pub fn step_for(o: &Value) -> Option<String> {
    match s(o, "type") { "tool.done" => Some(s(o, "id").to_string()).filter(|x| !x.is_empty()), _ => None }
}

// ---- Riding mail: a message for a running Codex turn waits as the setting `ride.<thread>` ----
fn ride_entries(v: &str) -> Vec<(String, String, bool)> {
    serde_json::from_str::<Value>(v).ok().and_then(|j| j.as_array().map(|a| a.iter().map(|x| {
        let id = s(x, "id").to_string();
        let quiet = x.get("quiet").and_then(Value::as_bool).unwrap_or(false) || id.starts_with("told:");
        (id, s(x, "text").to_string(), quiet)
    }).collect())).unwrap_or_default()
}
fn ride_show_entries(xs: &[(String, String, bool)]) -> String {
    if xs.is_empty() { return String::new() }
    Value::Array(xs.iter().map(|(i, t, q)| if *q { json!({"id":i,"text":t,"quiet":true}) } else { json!({"id":i,"text":t}) }).collect()).to_string()
}
pub fn ride_read(v: &str) -> Vec<(String, String)> {
    ride_entries(v).into_iter().map(|(i, t, _)| (i, t)).collect()
}
pub fn ride_show(xs: &[(String, String)]) -> String {
    if xs.is_empty() { String::new() } else { Value::Array(xs.iter().map(|(i, t)| json!({"id":i,"text":t})).collect()).to_string() }
}
/// Whether the waiting ride carries at least one wake-worthy entry (not solely quiet context notes like `told:` or `ride_note`).
pub fn ride_wakes(v: &str) -> bool { ride_entries(v).iter().any(|(_, _, quiet)| !*quiet) }
/// Ride.add: once (a message already there is not added again). The mailroom's `told:` notes (bots/mail/escalate.rs `private_tell`: "your private mailroom just told
/// the person this") fold into ONE waiting entry, the newest's id: they start no turn, so before Nov 20 they waited until the person wrote and arrived 110 and 41 at a time.
pub fn ride_add(v: &str, id: &str, text: &str) -> String { ride_add_k(v, id, text, id.starts_with("told:")) }
/// Ride.add with explicit quietness: `quiet` entries wait for the next Backplane tool result or the next real turn and never start a turn on their own.
pub fn ride_add_k(v: &str, id: &str, text: &str, quiet: bool) -> String {
    let mut xs = ride_entries(v); if xs.iter().any(|(i, _, _)| i == id) { return ride_show_entries(&xs) }
    if !id.starts_with("told:") { xs.push((id.into(), text.into(), quiet)); return ride_show_entries(&xs) }
    let (mut earlier, mut told) = (0, vec![]);
    for t in xs.iter().filter(|(i, _, _)| i.starts_with("told:")).map(|(_, t, _)| t.as_str()).chain([text]) { let (n, mut ys) = told_items(t); earlier += n; told.append(&mut ys) }
    xs.retain(|(i, _, _)| !i.starts_with("told:"));
    let text = if told.len() == 1 && earlier == 0 { text.to_string() } else { told_fold(earlier, &told) };
    xs.push((id.into(), text, true)); ride_show_entries(&xs)
}
const TOLD_HEAD: &str = "[Backplane] Your private mailroom told the person these in your conversation since your last turn. They are on screen there, and no phone alert went out: only your notify_person reaches their phone, so call it if they must know now. Do not repeat them otherwise, take them into account. If you have nothing to add, end with an empty reply.";
const TOLD_KEEP: usize = 8;
/// a told note's earlier count and told text(s): a single note's body after its first blank line, a folded note's items
fn told_items(t: &str) -> (usize, Vec<String>) {
    let Some(r) = t.strip_prefix(TOLD_HEAD) else { return (0, vec![t.split_once("\n\n").map_or(t, |(_, b)| b).trim().to_string()]) };
    let mut n = 0; let mut out = vec![];
    for x in r.split("\n\n- ").map(str::trim) {
        if let Some(c) = x.strip_prefix("(and ").and_then(|c| c.split(' ').next()).and_then(|c| c.parse::<usize>().ok()) { n = c } else if !x.is_empty() { out.push(x.to_string()) }
    }
    (n, out)
}
fn told_fold(earlier: usize, xs: &[String]) -> String {
    let skip = xs.len().saturating_sub(TOLD_KEEP); let one = |x: &String| x.chars().take(600).collect::<String>().replace("\n\n", "\n");
    let more = if earlier + skip > 0 { format!("\n\n- (and {} earlier, in your conversation)", earlier + skip) } else { String::new() };
    format!("{TOLD_HEAD}{more}\n\n{}", xs[skip..].iter().map(|x| format!("- {}", one(x))).collect::<Vec<_>>().join("\n\n"))
}

pub fn ride_input(v: &str) -> String { ride_read(v).into_iter().map(|(_, t)| t).collect::<Vec<_>>().join("\n\n") }
pub fn ride_block(v: &str) -> String {
    format!("[Backplane] Incoming messages, sent to you while this turn ran. Each is shown to you once; take them into account now:\n\n{}", ride_read(v).into_iter().map(|(_, t)| t).collect::<Vec<_>>().join("\n\n---\n\n"))
}
/// Ride.done: the ride emptied, and the log told how much went where.
pub fn ride_done(th: &str, v: &str, into: &str, at: u64) -> Vec<Value> {
    let xs = ride_read(v); let last = xs.last().map(|x| x.0.clone()).unwrap_or_default();
    vec![setting(format!("ride.{th}"), String::new(), at), json!({"$":"ActivityLogged","thread":th,"act":format!("ride:{last}"),"tone":"info","kind":"ride","summary":format!("Delivered {into}: {} waiting message(s)", xs.len()),"at":at})]
}
pub fn ride_last(v: &str) -> String { ride_read(v).last().map(|x| x.0.clone()).unwrap_or_default() }

#[cfg(test)]
mod tests {
    use super::*;
    fn ev(l: &str) -> Value { serde_json::from_str(l).unwrap() }
    #[test] fn codex_argv_has_no_mcp_key_but_its_env_does() {
        let canary = "CANARY0123456789abcdef"; let url = format!("http://127.0.0.1:9/mcp/t1.2?k={canary}");
        let a = ArgsIn { model: "m", session: "", runtime: "auto", effort: "", think: false, images: &[], mcp_url: &url, pcbparts: "https://p", prompt: "P", text: "hi", extra: &[] };
        let v = args(&a); assert!(!v.iter().any(|x| x.contains(canary) || x.contains("?k=")), "{v:?}");
        assert!(v.contains(&"mcp_servers.backplane.url=\"http://127.0.0.1:9/mcp/t1.2\"".to_string()) && v.contains(&format!("mcp_servers.backplane.bearer_token_env_var=\"{BEARER_VAR}\"")));
        assert_eq!(bearer_env(&url), vec![(BEARER_VAR.to_string(), canary.to_string())]); assert!(bearer_env("http://u").is_empty());
    }
    #[test] fn args_fresh_and_resumed() {
        let a = ArgsIn { model: "m", session: "", runtime: "auto", effort: "high", think: true, images: &["/i.png".into()], mcp_url: "http://u", pcbparts: "https://p", prompt: "P\"q", text: "hi", extra: &[] };
        let v = args(&a); assert_eq!(&v[..3], ["exec", "--json", "--skip-git-repo-check"]); assert_eq!(v.last().unwrap(), "hi");
        assert!(v.windows(2).any(|w| w == ["-s", "workspace-write"])); assert!(v.windows(2).any(|w| w == ["-m", "m"])); assert!(v.windows(2).any(|w| w == ["--image", "/i.png"]));
        assert!(v.contains(&"developer_instructions=\"P\\\"q\"".to_string())); assert!(v.contains(&"mcp_servers.backplane.url=\"http://u\"".to_string()));
        assert!(v.windows(2).any(|w| w == ["-c", "mcp_servers.backplane.tool_timeout_sec=86400"]), "Codex's 60 s default would cut a long kicad_edit: {v:?}");
        assert!(v.windows(2).any(|w| w == ["-c", "features.apps=false"]), "codex args must disable built-in apps connector: {v:?}");
        let b = args(&ArgsIn { session: "S", runtime: "full-access", ..a }); assert_eq!(&b[..5], ["exec", "resume", "S", "--json", "--skip-git-repo-check"]); assert!(b.contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));
        assert!(b.windows(2).any(|w| w == ["-c", "features.apps=false"]), "resumed full-access codex args must disable built-in apps connector: {b:?}");
        // Windows profile mode: instructions and MCP config live in the profile TOML, prompt on stdin (`-`)
        let vp = args_with_profile(&a, "bp-1"); assert_eq!(&vp[..5], ["exec", "-p", "bp-1", "--json", "--skip-git-repo-check"]); assert_eq!(vp.last().unwrap(), "-");
        assert!(!vp.iter().any(|x| x.contains("developer_instructions") || x.contains("mcp_servers") || x == "hi"), "{vp:?}");
        let bp = args_with_profile(&ArgsIn { session: "S", runtime: "full-access", ..a }, "bp-2"); assert_eq!(&bp[..7], ["exec", "-p", "bp-2", "resume", "S", "--json", "--skip-git-repo-check"]);
        let toml = profile_toml(&a); assert!(toml.contains("developer_instructions = \"P\\\"q\"") && toml.contains("mcp_servers.backplane.url = \"http://u\"") && toml.contains("model_reasoning_effort = \"high\"") && toml.contains("features.apps = false") && toml.contains("mcp_servers.backplane.tool_timeout_sec = 86400"));
    }
    #[test] fn codex_passes_all_valid_effort_levels_and_skips_defaults_and_unsafe_tokens() {
        let base = ArgsIn { model: "gpt-6.3-astra", session: "", runtime: "auto", effort: "", think: false, images: &[], mcp_url: "http://u", pcbparts: "", prompt: "P", text: "hi", extra: &[] };
        for eff in ["low", "medium", "high", "xhigh", "max", "ultra", "persistent", "deep_think"] {
            let a = ArgsIn { effort: eff, ..base };
            assert!(args(&a).windows(2).any(|w| w == ["-c", &format!("model_reasoning_effort=\"{eff}\"")]), "args should pass {eff}");
            assert!(profile_toml(&a).contains(&format!("model_reasoning_effort = \"{eff}\"")), "profile_toml should pass {eff}");
        }
        for skip in ["", "auto", "default", "off", "HIGH", "high\nfoo", "a b"] {
            let a = ArgsIn { effort: skip, ..base };
            assert!(!args(&a).iter().any(|x| x.contains("model_reasoning_effort")), "args should omit {skip:?}");
            assert!(!profile_toml(&a).contains("model_reasoning_effort"), "profile_toml should omit {skip:?}");
        }
    }
    #[test] fn backplane_mcp_approval_prevents_exec_mode_cancellation() {
        let base = ArgsIn { model: "m", session: "", runtime: "auto-accept-edits", effort: "", think: false, images: &[], mcp_url: "http://u", pcbparts: "https://p", prompt: "P", text: "hi", extra: &[] };
        for rt in ["auto-accept-edits", "auto", "full-access", ""] {
            let a = ArgsIn { runtime: rt, ..base };
            let v = args(&a);
            assert!(v.windows(2).any(|w| w == ["-c", "mcp_servers.backplane.default_tools_approval_mode=\"approve\""]), "args runtime={rt:?}: {v:?}");
            assert!(v.windows(2).any(|w| w == ["-c", "mcp_servers.pcbparts.default_tools_approval_mode=\"approve\""]), "args pcbparts runtime={rt:?}: {v:?}");
            let toml = profile_toml(&a);
            assert!(toml.contains("mcp_servers.backplane.default_tools_approval_mode = \"approve\""), "toml runtime={rt:?}: {toml}");
            assert!(toml.contains("mcp_servers.pcbparts.default_tools_approval_mode = \"approve\""), "toml pcbparts runtime={rt:?}: {toml}");
        }
        let ro = ArgsIn { runtime: "approval-required", ..base };
        assert!(args(&ro).windows(2).any(|w| w == ["-c", "mcp_servers.backplane.default_tools_approval_mode=\"writes\""]));
        assert!(profile_toml(&ro).contains("mcp_servers.backplane.default_tools_approval_mode = \"writes\""));
    }
    #[test] fn resume_never_passes_short_sandbox_flag_and_preserves_sandbox_mode() {
        let base = ArgsIn { model: "m", session: "S", runtime: "auto-accept-edits", effort: "high", think: false, images: &[], mcp_url: "http://u", pcbparts: "", prompt: "P", text: "follow up", extra: &[] };
        let cases: &[(&str, &[&str], &[&str])] = &[
            ("auto-accept-edits", &["-s", "workspace-write"], &["-c", "sandbox_mode=workspace-write"]),
            ("auto", &["-s", "workspace-write"], &["-c", "sandbox_mode=workspace-write"]),
            ("approval-required", &["-s", "read-only"], &["-c", "sandbox_mode=read-only"]),
            ("full-access", &["--dangerously-bypass-approvals-and-sandbox"], &["--dangerously-bypass-approvals-and-sandbox"]),
            ("", &["--dangerously-bypass-approvals-and-sandbox"], &["--dangerously-bypass-approvals-and-sandbox"]),
        ];
        for &(rt, want_fresh, want_resume) in cases {
            let fresh = ArgsIn { session: "", runtime: rt, ..base };
            let resumed = ArgsIn { session: "S", runtime: rt, ..base };
            for (kind, v) in [("args", args(&fresh)), ("args_with_profile", args_with_profile(&fresh, "bp-1"))] {
                assert!(v.windows(want_fresh.len()).any(|w| w == want_fresh), "fresh {kind} runtime={rt:?} missing {want_fresh:?}: {v:?}");
            }
            for (kind, v) in [("args", args(&resumed)), ("args_with_profile", args_with_profile(&resumed, "bp-2"))] {
                let rpos = v.iter().position(|x| x == "resume").unwrap_or_else(|| panic!("{kind} missing resume: {v:?}"));
                let after = &v[rpos + 1..];
                assert!(!after.iter().any(|x| x == "-s" || x == "--sandbox"), "resumed {kind} runtime={rt:?} must not pass -s/--sandbox after resume: {v:?}");
                assert!(after.windows(want_resume.len()).any(|w| w == want_resume), "resumed {kind} runtime={rt:?} missing {want_resume:?}: {v:?}");
                if kind == "args_with_profile" {
                    assert!(!v.iter().any(|x| x.contains('"')), "profile argv must stay quote-free for Windows sh launchers: {v:?}");
                }
            }
        }
    }
    #[test] fn a_turn_in_codex_shapes() {
        let mut c = Cx::new("t1"); c.running = true;
        let a = c.codex_line(&ev(r#"{"type":"thread.started","thread_id":"S1"}"#), "codex", "m", 10);
        assert_eq!(a.events[0]["$"], "SessionSet"); assert!(a.events.iter().any(|e| e["key"] == "tok.basis.t1" && e["value"] == "x:S1:0/0/0/0/0"));
        let b = c.codex_line(&ev(r#"{"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"hello"}}"#), "codex", "m", 11);
        assert_eq!(b.events[0]["msg"], "i1-11-1"); assert!(b.delta_end);
        let sh = c.codex_line(&ev(r#"{"type":"item.completed","item":{"id":"i2","type":"command_execution","command":"ls"}}"#), "codex", "m", 12);
        assert_eq!(sh.events[0]["kind"], "shell"); assert_eq!(sh.events[0]["act"], "i2-12-2");
        // Separate turns that reuse Codex's per-turn `item_0` get distinct message ids
        let mut c2 = Cx::new("t1");
        let b2 = c2.codex_line(&ev(r#"{"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"next turn"}}"#), "codex", "m", 25);
        assert_ne!(b.events[0]["msg"], b2.events[0]["msg"]);
        let d = c.codex_line(&ev(r#"{"type":"item.delta","text":"he"}"#), "codex", "m", 12); assert_eq!(d.deltas, vec!["he"]);
        let t = c.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":40,"output_tokens":10}}"#), "codex", "m", 13);
        assert_eq!(t.events[0]["state"], "completed"); let u = t.events.iter().find(|e| e["$"] == "TurnUsage").unwrap();
        assert_eq!((u["input"].as_u64(), u["cread"].as_u64(), u["output"].as_u64()), (Some(60), Some(40), Some(10)));
        assert_eq!(u["basis"], "x:S1:100/40/0/10/0/0");
        let t2 = c.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":250,"cached_input_tokens":100,"output_tokens":30}}"#), "codex", "m", 14);
        let u2 = t2.events.iter().find(|e| e["$"] == "TurnUsage").unwrap(); assert_eq!((u2["input"].as_u64(), u2["cread"].as_u64(), u2["output"].as_u64()), (Some(90), Some(60), Some(20)));
        let same = c.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":250,"cached_input_tokens":100,"output_tokens":30}}"#), "codex", "m", 15);
        assert!(same.events.iter().all(|e| e["$"] != "TurnUsage"), "the same totals count once");
    }
    // Antigravity says tokens and no cost: a model in the price table (agents/prices.rs) is priced and marked an estimate, any other stays unpriced
    #[test] fn an_antigravity_turn_is_priced_from_the_table_and_an_unknown_model_is_not() {
        let mut c = Cx::new("t1"); c.running = true; c.session = "A1".into();
        let u = |o: &Fx| o.events.iter().find(|e| e["$"] == "TurnUsage").cloned().unwrap();
        // 1M in (400k of it cached), 100k out of which 30k thought: 600k x $3 + 400k x $0.15 + 100k x $15 = $3.36 (the built-in table: no list read in a test)
        let t = c.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":1000000,"cached_input_tokens":400000,"output_tokens":100000,"reasoning_output_tokens":30000,"turn":true,"model":""}}"#), "antigravity", "gemini-4-neon", 20);
        let e = u(&t); assert_eq!((e["input"].as_u64(), e["cread"].as_u64(), e["output"].as_u64(), e["reasoning"].as_u64()), (Some(600_000), Some(400_000), Some(100_000), Some(30_000)));
        assert_eq!(e["cost"], 3_360_000_000u64, "reasoning is in output, priced once"); assert_eq!(e["known"], "irwotce");
        let t = c.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":5000,"cached_input_tokens":0,"output_tokens":100,"reasoning_output_tokens":0,"turn":true,"model":"gemini-pro-orchestrator-7"}}"#), "antigravity", "gemini-4-neon", 21);
        let e = u(&t); assert_eq!(e["model"], "gemini-pro-orchestrator-7"); assert_eq!(e["cost"], 0); assert_eq!(e["known"], "irwot", "no price known: no cost, no c");
        // agy's CLI counts cached reads apart from input: more cached than input is never subtracted to nothing
        let t = c.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":2214,"cached_input_tokens":6166,"output_tokens":110,"turn":true,"model":""}}"#), "antigravity", "gemini-4-hydrogen", 22);
        assert_eq!(u(&t)["input"], 2214);
        // Codex (session totals): a priced model gets an estimate, an unpriced one none
        let mut x = Cx::new("t2"); x.running = true;
        x.codex_line(&ev(r#"{"type":"thread.started","thread_id":"S1"}"#), "codex", "gpt-6.1-terra", 1);
        let e = u(&x.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":1000,"cached_input_tokens":0,"output_tokens":1000}}"#), "codex", "gpt-6.1-terra", 2));
        assert_eq!((e["cost"].as_u64(), e["known"].as_str()), (Some(6_000_000), Some("irwoce")));
        let mut y = Cx::new("t3"); y.running = true;
        y.codex_line(&ev(r#"{"type":"thread.started","thread_id":"S2"}"#), "codex", "gpt-5.6-codex", 1);
        let e = u(&y.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":1000,"cached_input_tokens":0,"output_tokens":1000}}"#), "codex", "gpt-5.6-codex", 2));
        assert_eq!((e["cost"].as_u64(), e["known"].as_str()), (Some(0), Some("irwo")));
    }
    #[test] fn antigravity_cli_cumulative_usage_emits_true_per_turn_deltas_and_handles_resets() {
        let mut c = Cx::new("t-agy"); c.running = true;
        let u = |o: &Fx| o.events.iter().find(|e| e["$"] == "TurnUsage").cloned().unwrap();
        // Turn 1: fresh agy conversation starts at 0 basis
        c.codex_line(&ev(r#"{"type":"thread.started","thread_id":"agy-conv-1"}"#), "antigravity", "gemini-4-neon", 10);
        let t1 = u(&c.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":100000,"cached_input_tokens":80000,"output_tokens":1000,"reasoning_output_tokens":200,"model":"gemini-4-neon"}}"#), "antigravity", "gemini-4-neon", 11));
        assert_eq!((t1["input"].as_u64(), t1["cread"].as_u64(), t1["output"].as_u64(), t1["reasoning"].as_u64()), (Some(20_000), Some(80_000), Some(1_000), Some(200)));
        // Turn 2: cumulative conversation totals grow -> only the delta is emitted (not 250k!)
        let t2 = u(&c.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":250000,"cached_input_tokens":210000,"output_tokens":2500,"reasoning_output_tokens":500,"model":"gemini-4-neon"}}"#), "antigravity", "gemini-4-neon", 12));
        assert_eq!((t2["input"].as_u64(), t2["cread"].as_u64(), t2["output"].as_u64(), t2["reasoning"].as_u64()), (Some(20_000), Some(130_000), Some(1_500), Some(300)));
        // Turn 3: compaction / reset drops counters -> takes new reading directly without negative deltas
        let t3 = u(&c.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":40000,"cached_input_tokens":30000,"output_tokens":600,"reasoning_output_tokens":100,"model":"gemini-4-neon"}}"#), "antigravity", "gemini-4-neon", 13));
        assert_eq!((t3["input"].as_u64(), t3["cread"].as_u64(), t3["output"].as_u64(), t3["reasoning"].as_u64()), (Some(10_000), Some(30_000), Some(600), Some(100)));
        // Pre-fix resumed conversation with no x:<sid>: basis yet -> records baseline with 0 tokens (never adds 920M!), then Turn N+1 gets exact delta
        let mut r = Cx::new("t-resumed"); r.running = true; r.session = "legacy-conv".into();
        let b0 = u(&r.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":917598479,"cached_input_tokens":855562078,"output_tokens":2004635,"model":"gemini-4-neon"}}"#), "antigravity", "gemini-4-neon", 20));
        assert_eq!((b0["input"].as_u64(), b0["cread"].as_u64(), b0["output"].as_u64(), b0["known"].as_str()), (Some(0), Some(0), Some(0), Some("")));
        let b1 = u(&r.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":919075863,"cached_input_tokens":857019777,"output_tokens":2012495,"model":"gemini-4-neon"}}"#), "antigravity", "gemini-4-neon", 21));
        assert_eq!((b1["input"].as_u64(), b1["cread"].as_u64(), b1["output"].as_u64()), (Some(19_685), Some(1_457_699), Some(7_860)));
        // Separate (non-inclusive) cumulative input < cached_input never zeroes out input via saturating_sub
        let mut sep = Cx::new("t-sep"); sep.running = true;
        sep.codex_line(&ev(r#"{"type":"thread.started","thread_id":"sep-1"}"#), "antigravity", "gemini-4-neon", 30);
        let s1 = u(&sep.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":5000,"cached_input_tokens":80000,"output_tokens":200,"model":"gemini-4-neon"}}"#), "antigravity", "gemini-4-neon", 31));
        assert_eq!((s1["input"].as_u64(), s1["cread"].as_u64()), (Some(5_000), Some(80_000)));
        let s2 = u(&sep.codex_line(&ev(r#"{"type":"turn.completed","usage":{"input_tokens":7500,"cached_input_tokens":150000,"output_tokens":500,"model":"gemini-4-neon"}}"#), "antigravity", "gemini-4-neon", 32));
        assert_eq!((s2["input"].as_u64(), s2["cread"].as_u64()), (Some(2_500), Some(70_000)));
    }
    #[test] fn failures_todos_notices() {
        let mut c = Cx::new("t1");
        let f = c.codex_line(&ev(r#"{"type":"turn.failed","error":{"message":"boom"}}"#), "codex", "m", 1);
        assert_eq!(f.events[0]["summary"], "boom"); assert_eq!(f.events[0]["kind"], "codex"); assert_eq!(f.events[1]["state"], "failed");
        let t = c.codex_line(&ev(r#"{"type":"item.started","item":{"type":"todo_list","items":[{"text":"a","completed":true},{"text":"b","completed":false}]}}"#), "codex", "m", 2);
        assert_eq!(t.events[0]["data"], r#"[{"id":"1","text":"a","form":"","status":"completed"},{"id":"2","text":"b","form":"","status":"pending"}]"#);
        let e = c.codex_line(&ev(r#"{"type":"error","message":"HTTP 429 slow down"}"#), "codex", "m", 3); assert!(e.events[0]["summary"].as_str().unwrap().contains("rate limited"));
        assert!(!e.events[0]["summary"].as_str().unwrap().contains("slow down"));
        let e206 = c.codex_line(&ev(r#"{"type":"error","message":"failed to load AGENTS.md: The filename or extension is too long. (os error 206)"}"#), "codex", "m", 4);
        assert!(e206.events[0]["summary"].as_str().unwrap().contains("os error 206") && e206.events[0]["summary"].as_str().unwrap().contains("Full access"));
        let u = c.codex_line(&ev(r#"{"type":"context.usage","used":5,"window":100}"#), "codex", "m", 5); assert_eq!(u.events[0]["used"], 5);
    }
    #[test] fn resolve_codex_home_matches_spawn_env_on_windows() {
        use std::path::Path;
        // Non-Windows: profile files are not used
        assert_eq!(resolve_codex_home(false, Some("C:/acct"), false, false, None, "C:/Users/me"), "");
        // Named account: uses the account's own CODEX_HOME (restored by proc::spawn_with after STORE_ENV scrub)
        assert_eq!(resolve_codex_home(true, Some("C:/bp/accounts/codex-1"), false, false, None, "C:/Users/me"), "C:/bp/accounts/codex-1");
        // Test mode without named account: empty so driver falls back to run_dir
        assert_eq!(resolve_codex_home(true, None, true, false, None, "C:/Users/me"), "");
        // Side-by-side person mode: person_home/.codex (or empty if unavailable)
        assert_eq!(resolve_codex_home(true, None, false, true, Some(Path::new("/person")), "/user"), Path::new("/person").join(".codex").to_string_lossy());
        assert_eq!(resolve_codex_home(true, None, false, true, None, "/user"), "");
        // Default login: always user_home/.codex (never an inherited CODEX_HOME stripped by STORE_ENV)
        assert_eq!(resolve_codex_home(true, None, false, false, None, "/user"), Path::new("/user").join(".codex").to_string_lossy());
        assert_eq!(resolve_codex_home(true, Some(""), false, false, None, "/user"), Path::new("/user").join(".codex").to_string_lossy());
        assert_eq!(resolve_codex_home(true, None, false, false, None, ""), "");
    }
    #[test] fn windows_codex_error_hints_cover_206_and_profile_compat() {
        // Sandboxed runtimes (auto / approval-required): recommend Full access + LongPaths + shorter path
        let auto_msg = enrich_error("failed to load AGENTS.md: The filename or extension is too long. (os error 206)".into(), "auto", true);
        assert!(auto_msg.contains("Full access") && auto_msg.contains("LongPathsEnabled=1"), "{auto_msg}");
        let appr_msg = enrich_error("The filename or extension is too long.".into(), "approval-required", true);
        assert!(appr_msg.contains("Full access") && appr_msg.contains("Hint (Windows):"), "{appr_msg}");
        // Full-access / empty runtime: does not redundantly suggest switching to Full access
        let full_msg = enrich_error("os error 206".into(), "full-access", true);
        assert!(full_msg.contains("LongPathsEnabled=1") && !full_msg.contains("Full access"), "{full_msg}");
        let empty_rt = enrich_error("os error 206".into(), "", true);
        assert!(empty_rt.contains("LongPathsEnabled=1") && !empty_rt.contains("Full access"), "{empty_rt}");
        // Older Codex CLI that does not recognize bp-*.config.toml profile files
        let prof_msg = enrich_error("codex exited before the turn ended (exit 1): Error: config profile `bp-123-0` not found".into(), "auto", true);
        assert!(prof_msg.contains("v0.167+") && prof_msg.contains("bp-*.config.toml"), "{prof_msg}");
        // Unrelated profile name or non-206 error stays untouched
        assert_eq!(enrich_error("Error: config profile `custom` not found".into(), "auto", true), "Error: config profile `custom` not found");
        assert_eq!(enrich_error("network timeout".into(), "auto", true), "network timeout");
        // Idempotent (never appends twice) and never alters non-Windows errors
        assert_eq!(enrich_error(auto_msg.clone(), "auto", true), auto_msg);
        assert_eq!(enrich_error("os error 206".into(), "auto", false), "os error 206");
    }
    #[test] fn the_ride_holds_each_message_once_and_empties() {
        let v = ride_add("", "m1", "one"); let v = ride_add(&v, "m2", "two"); assert_eq!(ride_add(&v, "m1", "again"), v);
        assert_eq!(ride_input(&v), "one\n\ntwo"); assert!(ride_block(&v).ends_with("one\n\n---\n\ntwo"));
        let d = ride_done("t", &v, "into the running turn", 5); assert_eq!(d[0]["value"], ""); assert_eq!(d[1]["act"], "ride:m2"); assert_eq!(d[1]["summary"], "Delivered into the running turn: 2 waiting message(s)");
    }
}

#[cfg(test)]
mod laws {
    use super::*;
    #[test] fn ride_kept() { assert_eq!(ride_input(&ride_add("", "m1", "hi")), "hi") }
    #[test] fn the_mailrooms_told_notes_wait_as_one_entry_however_many_come() {
        let note = |i: usize| format!("[Backplane] Your private mailroom just told the person this in your conversation (key k{i}). It is on screen.\n\nLanded on main: PR #{i}.");
        let mut v = ride_add("", "m1", "a person's message");
        for i in 0..41 { v = ride_add(&v, &format!("told:tell:{i}"), &note(i)) }
        let xs = ride_read(&v); assert_eq!(xs.len(), 2, "the person's message and one told entry: {xs:?}");
        assert_eq!(xs[1].0, "told:tell:40", "the newest's id");
        assert!(xs[1].1.starts_with(TOLD_HEAD) && xs[1].1.contains("Landed on main: PR #40.") && xs[1].1.contains("PR #33.") && !xs[1].1.contains("PR #32."), "{}", xs[1].1);
        assert!(xs[1].1.contains("(and 33 earlier, in your conversation)"), "{}", xs[1].1);
        let one = ride_add("", "told:tell:x", &note(7)); assert_eq!(ride_read(&one)[0].1, note(7), "a single note is kept as it came");
        assert_eq!(ride_add(&v, "told:tell:40", "again"), v, "once per id");
        assert!(!ride_wakes(&one), "a lone told note never wakes a thread");
        assert!(ride_wakes(&v), "a ride with a non-quiet entry still wakes");
    }
    #[test] fn quiet_ride_notes_never_wake_including_legacy_told_entries() {
        assert!(!ride_wakes(""));
        assert!(ride_wakes("[{}]"), "legacy unflagged entry wakes");
        let legacy_told = r#"[{"id":"told:tell:1","text":"[Backplane] told"}]"#;
        assert!(!ride_wakes(legacy_told), "persisted told: entries without quiet flag still do not wake");
        let q = ride_add_k("", "kicad-notice-1", "board changed", true);
        assert!(!ride_wakes(&q), "explicit quiet ride_note does not wake");
        let q2 = ride_add_k(&q, "told:tell:2", "[Backplane] mailroom\n\nFinished: X", true);
        assert!(!ride_wakes(&q2), "multiple quiet entries do not wake");
        let mixed = ride_add_k(&q2, "room:r1:p1", "peer post", false);
        assert!(ride_wakes(&mixed), "adding a wake-worthy entry flips ride_wakes to true");
        assert_eq!(ride_read(&mixed).len(), 3);
    }
    #[test] fn ride_taken_empties() { let d = ride_done("t1", &ride_add("", "m1", "hi"), "into the running turn", 6); assert_eq!(d[0]["key"], "ride.t1"); assert_eq!(d[0]["value"], "") }
    #[test] fn ride_carries_block() { assert!(ride_block(&ride_add("", "m1", "hi")).contains("hi")) }
    #[test] fn codex_error_notice_kind() { let mut c = Cx::new("t"); let fx = c.codex_line(&json!({"type":"error","message":"x"}), "codex", "", 1); assert_eq!(fx.events[0]["kind"], "provider"); assert_eq!(fx.events[0]["tone"], "info"); assert!(fx.events.iter().all(|e| e["$"] == "ActivityLogged"), "codex_error_notice_no_effects") }
}
