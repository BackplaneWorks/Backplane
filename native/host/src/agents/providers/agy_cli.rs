//! Google Antigravity through the person's own `agy` CLI (Antigravity CLI 1.4+), when Backplane's pinned `agy_acp_server` is not installed.
//! One process a turn, in print mode with JSON lines both ways:
//!   `agy --print= --input-format stream-json --output-format stream-json [--conversation ID] [--model M] [--effort E] [mode flags]`
//! stdin takes `{"event":"user","message":{"role":"user","content":TEXT}}`; stdout says `init` (the conversation), `step_update`s (the reply's
//! text_delta, tools ACTIVE then DONE) and `result` (SUCCESS or ERROR, usage, and the actions headless mode denied).
//! Sign-in is the CLI's own (its keyring): Backplane never reads a Google token, and the agent runs signed in as the person is in a terminal.
//!
//! The Backplane MCP server: agy reads MCP servers only from `~/.gemini/config/mcp_config.json` (no flag, no per-session file), and starts a stdio
//! server with its own environment. So `prepare` keeps `backplane` there (a stdio command that runs this hub's `--mcp-stdio` bridge on
//! `BACKPLANE_MCP_URL`), `pcbparts` as agy's own remote entry (`serverUrl`) while on in Settings > MCP servers, and every enabled in-scope
//! user-configured MCP server through `backplane-hub --mcp-run <id>` (agents/mcp.rs -> mcpx/run.rs), which resolves secrets and applies tool
//! filters without writing credentials or scoped URLs to disk. Outside Backplane `BACKPLANE_MCP_URL` is unset and the wrapper exits at once.
//!
//! Approvals: headless agy cannot ask, it denies what its mode does not allow and names it in `denied_actions`. Backplane's modes map to agy's:
//! supervised is agy's own review mode (with the person's allow rules in ~/.gemini/settings.json), accept edits `--mode accept-edits`, auto
//! `--mode auto`, full access `--dangerously-skip-permissions`; a denial is said on the thread with what to change.
use super::{TurnIn};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const MCP_NAME: &str = "backplane";
/// The stdio command agy starts for the `backplane` server: the hub's bridge when a Backplane turn started it, nothing otherwise.
pub const MCP_SH: &str = "[ -n \"$BACKPLANE_MCP_URL\" ] && [ -x \"$BACKPLANE_HUB_EXE\" ] && exec \"$BACKPLANE_HUB_EXE\" --mcp-stdio; exit 0";
pub fn mcp_entry() -> Value { json!({"command": "sh", "args": ["-c", MCP_SH]}) }
pub const PCBPARTS_NAME: &str = "pcbparts";
/// The `pcbparts` entry Backplane keeps: a remote server, in the form `agy mcp add pcbparts <url>` writes.
pub fn pcbparts_entry() -> Value { json!({"serverUrl": crate::mcpx::gen::PCBPARTS}) }
/// The stdio wrapper command agy starts for a user-configured MCP server `id`, exiting 0 outside Backplane turns.
pub fn mcp_run_sh(id: &str) -> String {
    format!("[ -n \"$BACKPLANE_MCP_URL\" ] && [ -x \"$BACKPLANE_HUB_EXE\" ] && exec \"$BACKPLANE_HUB_EXE\" --mcp-run {}; exit 0", crate::mcpx::gen::sh_quote(id))
}
/// The `mcpServers` entry for a user-configured MCP server bridged via `--mcp-run <id>`.
pub fn mcp_run_entry(id: &str) -> Value { json!({"command": "sh", "args": ["-c", mcp_run_sh(id)]}) }
/// Whether an `mcpServers` entry is a Backplane-managed `--mcp-run` wrapper entry (safe to update or remove).
pub fn is_managed_run_entry(v: &Value) -> bool {
    v.get("command").and_then(Value::as_str) == Some("sh")
        && v.get("args").and_then(Value::as_array).is_some_and(|a| {
            a.len() == 2
                && a[0].as_str() == Some("-c")
                && a[1].as_str().is_some_and(|s| s.contains("BACKPLANE_MCP_URL") && s.contains("--mcp-run"))
        })
}

/// How agy is started: `sh -c RUN agy ARGS...` (the hub resolves `sh`; agy is the person's own binary, run as it is). The variables named in
/// `BACKPLANE_AGY_UNSET` ([`storage_unset`]) and any stale `CHROME_CRASHPAD_PIPE_NAME` are taken out of its environment first.
pub const RUN: &str = "for v in $BACKPLANE_AGY_UNSET; do unset \"$v\"; done; unset BACKPLANE_AGY_UNSET CHROME_CRASHPAD_PIPE_NAME; exec \"$0\" \"$@\"";
pub const UNSET_VAR: &str = "BACKPLANE_AGY_UNSET";

// ---- Where agy's sign-in is ----
// agy 1.5 keeps its Google sign-in in one of two places. In an SSH session (SSH_CONNECTION, SSH_CLIENT or SSH_TTY set) it uses the token file
// alone ("Using file-based token storage because SSH session detected"); anywhere else a composite store, which moves the token into the OS
// keyring (the Secret Service) and leaves only its metadata in the file. A hub started from an SSH login hands those variables to every agy it
// runs, so on Nov 20 each refresh by the person's own agy in a desktop terminal emptied the file of its token and every Backplane turn after it
// said "You are not logged into Antigravity" (silent auth failed) until the person ran `agy` again in an SSH terminal, which wrote the file back.
// So each run uses the store that holds the sign-in now: the file when it holds one (a refresh token), the keyring otherwise, when there is
// a session bus to reach it. Backplane reads only whether the file has a refresh token, never a token's value, and never writes the file.
pub const SSH_VARS: [&str; 3] = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"];
/// agy's legacy / file-based token file under `home`.
pub fn token_file(home: &Path) -> PathBuf { home.join(".gemini/antigravity-cli/antigravity-oauth-token") }
/// Where agy 1.5.22+ writes its keyring sign-in scope marker (`credential-user-scope`), under Go's `os.UserConfigDir()`
/// (`antigravity`, plus capitalized `Antigravity` and `~/.gemini/antigravity*` fallbacks):
/// Linux `$XDG_CONFIG_HOME/{antigravity,Antigravity}` or `$HOME/.config/{antigravity,Antigravity}`,
/// macOS `$HOME/Library/Application Support/{antigravity,Antigravity}`,
/// Windows `%APPDATA%\{antigravity,Antigravity}` or `%USERPROFILE%\AppData\Roaming\{antigravity,Antigravity}`.
pub fn credential_scope_files_in(os: crate::plat::dirs::Os, home: &Path, env: crate::plat::dirs::Env) -> Vec<PathBuf> {
    use crate::plat::dirs::{join, win_abs, Os};
    let mut out = vec![];
    let mut push = |p: PathBuf| if !out.contains(&p) { out.push(p) };
    let env_abs = |k: &str| env(k).filter(|v| match os { Os::Windows => win_abs(v), _ => v.starts_with('/') });
    const DIRS: [&str; 2] = ["antigravity", "Antigravity"];
    match os {
        Os::Linux => {
            if let Some(x) = env_abs("XDG_CONFIG_HOME") {
                for d in DIRS { push(PathBuf::from(join(os, &x, &[d, "credential-user-scope"]))) }
            }
            if !home.as_os_str().is_empty() {
                for d in DIRS { push(home.join(".config").join(d).join("credential-user-scope")) }
            }
        }
        Os::Mac => {
            if !home.as_os_str().is_empty() {
                for d in DIRS {
                    push(home.join("Library/Application Support").join(d).join("credential-user-scope"));
                    push(home.join(".config").join(d).join("credential-user-scope"));
                }
            }
            if let Some(x) = env_abs("XDG_CONFIG_HOME") {
                for d in DIRS { push(PathBuf::from(join(os, &x, &[d, "credential-user-scope"]))) }
            }
        }
        Os::Windows => {
            if let Some(a) = env_abs("APPDATA") {
                for d in DIRS { push(PathBuf::from(join(os, &a, &[d, "credential-user-scope"]))) }
            }
            if !home.as_os_str().is_empty() {
                for d in DIRS { push(home.join("AppData").join("Roaming").join(d).join("credential-user-scope")) }
            }
        }
    }
    if !home.as_os_str().is_empty() {
        push(home.join(".gemini").join("antigravity").join("credential-user-scope"));
        push(home.join(".gemini").join("antigravity-cli").join("credential-user-scope"));
    }
    out
}
/// Whether `p` is a regular, non-empty file (guards against stray directories and 0-byte truncated token/scope files).
fn nonempty_file(p: &Path) -> bool { std::fs::metadata(p).ok().is_some_and(|m| m.is_file() && m.len() > 0) }
/// Whether agy has a sign-in on record under `home` / `env`: either the legacy/SSH token file or agy 1.5.22+'s keyring `credential-user-scope`.
pub fn has_sign_in_in(os: crate::plat::dirs::Os, home: &Path, env: crate::plat::dirs::Env) -> bool {
    (!home.as_os_str().is_empty() && nonempty_file(&token_file(home))) || credential_scope_files_in(os, home, env).iter().any(|p| nonempty_file(p))
}
/// Whether an `agy` command's stdout/stderr explicitly reports that the user is not signed in.
pub fn says_signed_out(out: &str, err: &str) -> bool {
    let t = format!("{out}\n{err}").to_lowercase();
    ["please sign in", "not signed in", "not logged in", "unauthenticated", "login required", "authentication required"]
        .iter()
        .any(|k| t.contains(k))
}
/// Whether the token file's text holds the sign-in itself (a non-empty `token.refresh_token`), rather than the metadata the keyring store leaves.
pub fn file_has_token(text: &str) -> bool {
    serde_json::from_str::<Value>(text).ok().and_then(|v| v.get("token")?.get("refresh_token")?.as_str().map(|t| !t.is_empty())).unwrap_or(false)
}
/// The variables to take out of agy's environment so it reads its sign-in where it is: the SSH ones when the file does not hold the sign-in
/// (`file`: its text, None when unreadable or missing) and a session bus can reach the keyring; none otherwise (agy decides as in a terminal).
pub fn storage_unset(file: Option<&str>, var: impl Fn(&str) -> Option<String>) -> Vec<&'static str> {
    let set = |k: &str| var(k).map_or(false, |v| !v.is_empty());
    if !SSH_VARS.iter().any(|k| set(k)) || !set("DBUS_SESSION_BUS_ADDRESS") || file.map_or(false, file_has_token) { return vec![] }
    SSH_VARS.to_vec()
}
/// [`storage_unset`] for this machine: the person's token file and the hub's environment.
pub fn storage_unset_here(home: &Path) -> Vec<&'static str> {
    storage_unset(std::fs::read_to_string(token_file(home)).ok().as_deref(), |k| std::env::var(k).ok())
}
/// Whether `agy` should be given `SSH_CONNECTION=backplane` so it reads the file-based token store:
/// true when the token file holds a refresh token (e.g. written during headless remote sign-in) and no SSH variable is already set.
pub fn storage_need_ssh(file: Option<&str>, var: impl Fn(&str) -> Option<String>) -> bool {
    let set = |k: &str| var(k).map_or(false, |v| !v.is_empty());
    file.map_or(false, file_has_token) && !SSH_VARS.iter().any(|k| set(k))
}
/// [`storage_need_ssh`] for this machine: the person's token file and the hub's environment.
pub fn storage_need_ssh_here(home: &Path) -> bool {
    storage_need_ssh(std::fs::read_to_string(token_file(home)).ok().as_deref(), |k| std::env::var(k).ok())
}

/// The person's agy, found where the hub finds provider CLIs (its PATH, the login shell's, ~/.local/bin, ...; `.exe`/`.cmd` on Windows). In tests only `BACKPLANE_TEST_AGY` or `<home>/test-agy`.
pub fn find() -> Option<PathBuf> {
    if cfg!(test) { return std::env::var_os("BACKPLANE_TEST_AGY").map(PathBuf::from).filter(|p| p.is_file()) }
    static FOUND: std::sync::OnceLock<std::sync::Mutex<Option<PathBuf>>> = std::sync::OnceLock::new();
    let cache = FOUND.get_or_init(Default::default);
    if let Some(p) = cache.lock().unwrap().as_ref() {
        if p.is_file() { return Some(p.clone()) }
    }
    let found = crate::agents::proc::find_in(crate::agents::proc::search_dirs(), "agy", cfg!(windows));
    if let Some(ref p) = found { *cache.lock().unwrap() = Some(p.clone()); }
    found
}
/// Like [`find`], also checking `<home>/test-agy` under `cfg!(test)` so parallel tests never mutate process-global env vars.
pub fn find_for(home: &Path) -> Option<PathBuf> {
    if cfg!(test) {
        let p = home.join("test-agy");
        if p.is_file() { return Some(p) }
    }
    find()
}
/// Where agy reads its MCP servers: `$HOME/.gemini/config/mcp_config.json` (the HOME the agent runs with).
pub fn mcp_config(home: &Path) -> PathBuf { home.join(".gemini/config/mcp_config.json") }

/// What `ensure_mcp` did: the entry was there, was written, or the file is not one Backplane can safely edit (said on the thread).
#[derive(Debug, PartialEq)]
pub enum Mcp { Had, Wrote, Skipped(String) }
/// Keeps `backplane`, `pcbparts` (while `pcbparts` is on), and Backplane-managed `--mcp-run` wrappers for `extra_ids` in agy's
/// `mcp_config.json`, removing stale Backplane-managed wrappers while leaving every user-owned server and unrelated key intact.
pub fn ensure_mcp(path: &Path, pcbparts: bool, extra_ids: &[String]) -> Mcp {
    static MCP_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = MCP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut o: Value = match std::fs::read_to_string(path) {
        Ok(t) if t.trim().is_empty() => json!({}),
        Ok(t) => match serde_json::from_str::<Value>(&t) { Ok(v) if v.is_object() => v, _ => return Mcp::Skipped(format!("{} is not plain JSON, so Backplane left it alone", path.display())) },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Mcp::Skipped(format!("cannot read {}: {e}", path.display())),
    };
    if !o.get("mcpServers").map_or(true, Value::is_object) { return Mcp::Skipped(format!("{} has an mcpServers that is not an object", path.display())) }
    let had_servers = o.get("mcpServers").is_some();
    let servers = o.as_object_mut().unwrap().entry("mcpServers").or_insert_with(|| json!({}));
    let ours = mcp_entry();
    let parts = servers.get(PCBPARTS_NAME).cloned();
    match servers.get(MCP_NAME) {
        Some(v) if *v != ours && !v.to_string().contains("BACKPLANE_MCP_URL") => return Mcp::Skipped(format!("{} already has a server named {MCP_NAME} of its own", path.display())),
        _ => {}
    }
    let before = servers.clone();
    let m = servers.as_object_mut().unwrap();
    if m.get(MCP_NAME) != Some(&ours) { m.insert(MCP_NAME.into(), ours); }
    match (&parts, pcbparts) { (None, true) => { m.insert(PCBPARTS_NAME.into(), pcbparts_entry()); } (Some(v), false) if *v == pcbparts_entry() => { m.remove(PCBPARTS_NAME); } _ => {} }
    let mut wanted: Vec<&str> = Vec::new();
    for id in extra_ids {
        let id = id.as_str();
        if id.is_empty() || id == MCP_NAME || id == PCBPARTS_NAME || wanted.contains(&id) { continue }
        wanted.push(id);
    }
    m.retain(|k, v| k == MCP_NAME || k == PCBPARTS_NAME || !is_managed_run_entry(v) || wanted.contains(&k.as_str()));
    for id in wanted {
        let want = mcp_run_entry(id);
        match m.get(id) {
            None => { m.insert(id.to_string(), want); }
            Some(v) if is_managed_run_entry(v) && *v != want => { m.insert(id.to_string(), want); }
            Some(_) => {}
        }
    }
    if had_servers && *servers == before { return Mcp::Had }
    let text = serde_json::to_string_pretty(&o).unwrap_or_default() + "\n";
    let dir = path.parent().unwrap_or(Path::new("."));
    let r = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let tmp = dir.join(format!(".mcp_config.json.bp.{}.{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::write(&tmp, &text)?; crate::plat::fs::rename(&tmp, path)
    })();
    match r { Ok(()) => Mcp::Wrote, Err(e) => Mcp::Skipped(format!("cannot write {}: {e}", path.display())) }
}

/// agy's flags for Backplane's permission mode.
pub fn mode_args(runtime: &str) -> Vec<String> {
    match runtime { "approval-required" => vec![], "auto-accept-edits" => vec!["--mode".into(), "accept-edits".into()], "auto" => vec!["--mode".into(), "auto".into()], _ => vec!["--dangerously-skip-permissions".into()] }
}
pub const EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
/// The nearest level `bs` offers to `want` on Backplane's scale (a tie goes to the lower).
pub fn nearest(want: &str, levels: &[String]) -> Option<String> {
    let at = |l: &str| super::agy::SCALE.iter().position(|x| *x == l).map(|i| i as i64);
    let w = at(want)?; levels.iter().filter_map(|l| at(l).map(|i| ((i - w).abs(), i, l.clone()))).min().map(|t| t.2)
}
/// The thread's model and effort as agy takes them: `--model <base>-<level>` when agy has the model as variants (effort "" is the medium one, or the
/// nearest it has; a level it lacks maps to the nearest), the model as given otherwise, and `--effort` only for agy's own default model or one it did not list.
pub fn resolve(model: &str, effort: &str, bases: &[super::agy::Base]) -> (Option<String>, Option<String>) {
    let eff = if EFFORTS.contains(&effort) { Some(effort.to_string()) } else { None };
    if model.is_empty() || model == "default" { return (None, eff) }
    let (b, own) = super::agy::split_variant(model);
    let found = bases.iter().find(|x| x.id == model).or_else(|| bases.iter().find(|x| x.id == b && own.is_some()));
    match found {
        Some(base) if !base.levels.is_empty() => {
            let want = if !effort.is_empty() && super::agy::SCALE.contains(&effort) { effort } else { own.unwrap_or("medium") };
            let pick = nearest(want, &base.levels).unwrap_or_else(|| base.levels[0].clone());
            (Some(format!("{}-{pick}", base.id)), None)
        }
        Some(base) => (Some(base.id.clone()), None),
        None => (Some(model.to_string()), if own.is_some() { None } else { eff }),
    }
}
/// The command line after `agy`.
pub fn args(a: &TurnIn, bases: &[super::agy::Base]) -> Vec<String> {
    let mut v: Vec<String> = ["--print=", "--input-format", "stream-json", "--output-format", "stream-json"].iter().map(|s| s.to_string()).collect();
    if !a.session.is_empty() { v.push("--conversation".into()); v.push(a.session.clone()) }
    let (m, e) = resolve(&a.model, &a.effort, bases);
    if let Some(m) = m { v.push("--model".into()); v.push(m) }
    if let Some(e) = e { v.push("--effort".into()); v.push(e) }
    v.extend(mode_args(&a.runtime)); v
}
/// The one input line: the person's text (Backplane's instructions first in a new conversation; image attachments named by path).
pub fn input(a: &TurnIn) -> String {
    let mut text = if a.session.is_empty() && !a.prompt.is_empty() { format!("<backplane_instructions>\n{}\n</backplane_instructions>\n\n{}", a.prompt, a.text) } else { a.text.clone() };
    for p in &a.images {
        if !a.text.contains(&format!("[attachment: {p}]")) { text.push_str(&format!("\n[attached image: {p}]")) }
    }
    json!({"event":"user","message":{"role":"user","content":text}}).to_string()
}

fn gs<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
fn n(v: &Value, k: &str) -> u64 { v.get(k).and_then(Value::as_u64).unwrap_or(0) }
fn ev(ty: &str, kvs: Value) -> Value { let mut m = serde_json::Map::new(); m.insert("type".into(), json!(ty)); if let Value::Object(o) = kvs { m.extend(o) } Value::Object(m) }

/// A tool step's one line: the tool and what it was given (its command, path or query), as the activity row shows it.
pub fn tool_line(info: &Value, name: &str) -> String {
    let p = info.get("parameters").unwrap_or(&Value::Null);
    let first = ["CommandLine", "AbsolutePath", "TargetFile", "DirectoryPath", "SearchPath", "Query", "Url", "Pattern", "ServerName"].iter().map(|k| gs(p, k)).find(|s| !s.is_empty());
    let mcp = { let (s, t) = (gs(p, "ServerName"), gs(p, "ToolName")); if t.is_empty() { String::new() } else if s.is_empty() { t.to_string() } else { format!("{s}.{t}") } };
    match (name, first) {
        ("run_command", Some(c)) => c.to_string(),
        (_, _) if !mcp.is_empty() => format!("{name} {mcp}"),
        (_, Some(x)) => format!("{name} {x}"),
        _ => name.to_string(),
    }
}
pub const QUOTA_MSG: &str = "Antigravity's quota for this Google account is used up. Backplane does not retry or move to another account: send again once it resets (agy usage shows it).";
pub const BROKEN_SIG_MSG: &str = "Antigravity's saved conversation can no longer be sent to the model (lost thinking signature). The next message will start a fresh Antigravity session.";
/// Whether `msg` reports an invalid/missing Claude thinking block signature in the saved Antigravity conversation (every later prompt on that `--conversation` fails the same way).
pub fn invalid_thinking_signature(msg: &str) -> bool {
    msg.contains(".thinking.signature: Field required") || msg.contains("Invalid `signature` in `thinking` block")
}
/// Whether `msg` reports an HTTP 404 / NOT_FOUND error (before the model answers: unknown/unentitled model; after the model already answered: transient edge error).
pub fn is_404(msg: &str) -> bool {
    let l = msg.to_lowercase();
    l.contains("error 404") || l.contains("(code 404)") || l.contains("status 404") || l.contains("http 404") || (l.contains("not_found") && l.contains("404"))
}
pub fn hint(msg: &str) -> String {
    let l = msg.to_lowercase();
    if ["429", "quota", "resource_exhausted", "rate limit", "rate-limit", "too many requests"].iter().any(|k| l.contains(k)) { return format!("{msg} ({QUOTA_MSG})") }
    if ["auth", "sign in", "signin", "login", "logged in", "credential", "no browser is available", "oauth", "token expired", "invalid token", "token revoked", "refresh token", "unauthorized", "401"].iter().any(|k| l.contains(k)) {
        format!("{msg} (sign in once by running `agy` in a terminal)")
    } else { msg.into() }
}
/// Said when headless agy denied something the thread's mode does not allow.
pub fn denied_note(xs: &[Value]) -> String {
    let names: Vec<String> = xs.iter().map(|x| { let d = gs(x, "display_name"); if d.is_empty() { gs(x, "action").to_string() } else { d.to_string() } }).filter(|s| !s.is_empty()).collect();
    format!("Antigravity was not allowed to: {}. agy cannot ask for approval when Backplane runs it, so switch the thread to Auto or Full access, or add an allow rule under permissions.allow in ~/.gemini/settings.json.", names.join(", "))
}

/// One turn's state: the conversation, the reply text of the step being written, whether the model has answered in this turn, any still-open tool calls, and whether the turn has ended.
#[derive(Debug, Default)]
pub struct St { pub session: String, /** the model init says runs the turn, its level taken off ("gemini-3.8-flash") */ pub model: String, pub step: i64, pub buf: String, pub done: bool, pub note: String, pub last_err: String, pub reached_model: bool, pub emitted_text: bool, pub open_tools: Vec<String> }

/// One stdout line from agy, as Codex shapes.
pub fn line(s: &mut St, o: &Value) -> Vec<Value> {
    let mut out = vec![];
    if let Value::String(l) = o { let l = l.trim(); if l.starts_with("error:") { s.last_err = l.trim_start_matches("error:").trim().to_string() } return out }
    match gs(o, "event") {
        "init" => {
            let c = gs(o, "conversation_id");
            if !c.is_empty() && c != s.session { s.session = c.into(); out.push(ev("thread.started", json!({"thread_id": c}))) }
            if let Some(m) = o.get("init").and_then(|i| i.get("model")).and_then(Value::as_str).filter(|m| !m.is_empty()) { s.model = super::agy::split_variant(m).0.to_string() }
            if !s.note.is_empty() { out.push(ev("notice", json!({"message": std::mem::take(&mut s.note)}))) }
        }
        "step_update" => {
            let u = o.get("step_update").unwrap_or(&Value::Null); let idx = u.get("step_index").and_then(Value::as_i64).unwrap_or(-1);
            let (state, ty) = (gs(u, "state"), gs(u, "step_type"));
            match ty {
                "agent_response" => {
                    s.reached_model = true;
                    if idx != s.step { flush(s, &mut out); s.step = idx }
                    let t = gs(u, "text_delta"); if !t.is_empty() { s.emitted_text = true; s.buf.push_str(t); out.push(ev("item.delta", json!({"text": t}))) }
                    if state == "DONE" { flush(s, &mut out) }
                }
                "tool" => {
                    s.reached_model = true;
                    flush(s, &mut out);
                    let id = format!("agy-{}-{idx}", if s.session.is_empty() { "s" } else { &s.session });
                    let info = u.get("tool_info").unwrap_or(&Value::Null); let name = { let x = gs(u, "tool_name"); if x.is_empty() { gs(info, "name") } else { x } };
                    match state {
                        "ACTIVE" => { if !s.open_tools.contains(&id) { s.open_tools.push(id.clone()) } out.push(ev("item.completed", json!({"item":{"type":"command_execution","id":id,"command":tool_line(info, name)}}))) }
                        "DONE" | "ERROR" | "FAILED" | "CANCELED" | "CANCELLED" => { s.open_tools.retain(|x| x != &id); out.push(ev("tool.done", json!({"id": id}))) }
                        _ => {}
                    }
                }
                "thinking" | "planner_response" => { s.reached_model = true; let t = gs(u, "text_delta"); if !t.is_empty() { out.push(ev("item.completed", json!({"item":{"type":"reasoning","text":t}}))) } }
                _ => {}
            }
        }
        "result" => {
            let r = o.get("result").unwrap_or(&Value::Null); flush(s, &mut out); s.done = true;
            for id in std::mem::take(&mut s.open_tools) { out.push(ev("tool.done", json!({"id": id}))) }
            let c = gs(r, "conversation_id"); if !c.is_empty() && c != s.session { s.session = c.into(); out.push(ev("thread.started", json!({"thread_id": c}))) }
            if let Some(xs) = r.get("denied_actions").and_then(Value::as_array).filter(|x| !x.is_empty()) { out.push(ev("notice", json!({"message": denied_note(xs)}))) }
            if gs(r, "status") == "SUCCESS" {
                if !s.emitted_text { let resp = gs(r, "response"); if !resp.trim().is_empty() { out.push(ev("item.completed", json!({"item":{"type":"agent_message","text":resp}}))) } }
                let u = r.get("usage").unwrap_or(&Value::Null);
                // agy --print= ... --conversation ID reports cumulative conversation usage (all turns in the conversation so far),
                // not per-turn deltas. Omit `"turn": true` so `codex_usage()` subtracts the session's running `tok_basis` and handles
                // compactions/resets without double-counting. agy counts cached reads apart from input, so input takes them in, as Codex does.
                out.push(ev("turn.completed", json!({"usage":{"input_tokens":n(u, "input_tokens") + n(u, "cache_read_tokens"),"cached_input_tokens":n(u, "cache_read_tokens"),"output_tokens":n(u, "output_tokens"),"reasoning_output_tokens":n(u, "thinking_tokens"),"model":s.model}})));
            } else {
                let e = { let e = gs(r, "error"); if !e.is_empty() { e.to_string() } else if !s.last_err.is_empty() { s.last_err.clone() } else { format!("Antigravity ended the turn: {}", { let st = gs(r, "status"); if st.is_empty() { "no result" } else { st } }) } };
                if invalid_thinking_signature(&e) {
                    if !s.session.is_empty() { s.session.clear(); out.push(ev("thread.started", json!({"thread_id": ""}))) }
                    out.push(ev("turn.failed", json!({"message": BROKEN_SIG_MSG})));
                } else if s.reached_model && is_404(&e) {
                    out.push(ev("turn.failed", json!({"message": format!("mid-turn 404 from Antigravity: {e}")})));
                } else {
                    out.push(ev("turn.failed", json!({"message": hint(&e)})));
                }
            }
        }
        _ => {}
    }
    out
}
fn flush(s: &mut St, out: &mut Vec<Value>) { if !s.buf.trim().is_empty() { out.push(ev("item.completed", json!({"item":{"type":"agent_message","text":std::mem::take(&mut s.buf)}}))) } s.buf.clear() }

#[cfg(test)]
mod tests {
    use super::*;
    fn j(s: &str) -> Value { serde_json::from_str(s).unwrap() }
    fn feed(s: &mut St, text: &str) -> Vec<String> { text.lines().filter(|l| !l.trim().is_empty()).flat_map(|l| line(s, &serde_json::from_str(l).unwrap_or(Value::String(l.into())))).map(|v| v.to_string()).collect() }
    fn ti(session: &str, runtime: &str) -> TurnIn { TurnIn { session: session.into(), runtime: runtime.into(), text: "hi".into(), prompt: "RULES".into(), model: "gemini-4-argon".into(), effort: "high".into(), ..Default::default() } }

    fn bases() -> Vec<super::super::agy::Base> { super::super::agy::fold(&super::super::agy::cli_models(include_str!("../../../../../test/fixtures/antigravity/cli-models.txt"))) }
    #[test] fn effort_picks_the_variant() {
        let b = bases(); let r = |m: &str, e: &str| resolve(m, e, &b);
        assert_eq!(r("gemini-4-carbon", "low"), (Some("gemini-4-carbon-low".into()), None));
        assert_eq!(r("gemini-4-carbon", "high"), (Some("gemini-4-carbon-high".into()), None));
        assert_eq!(r("gemini-4-carbon", ""), (Some("gemini-4-carbon-medium".into()), None), "auto is the medium variant");
        assert_eq!(r("gemini-4-carbon", "max"), (Some("gemini-4-carbon-high".into()), None), "a level agy lacks maps to the nearest");
        assert_eq!(r("gemini-4-carbon", "minimal"), (Some("gemini-4-carbon-low".into()), None));
        assert_eq!(r("gpt-oss-120b", "high"), (Some("gpt-oss-120b-medium".into()), None), "its one variant");
        assert_eq!(r("gemini-4-carbon-high", ""), (Some("gemini-4-carbon-high".into()), None), "a thread that kept a variant id keeps it");
        assert_eq!(r("gemini-4-carbon-high", "low"), (Some("gemini-4-carbon-low".into()), None), "and the effort picker moves it");
        assert_eq!(r("", "high"), (None, Some("high".into()))); assert_eq!(r("default", "auto"), (None, None));
        assert_eq!(r("new-model", "low"), (Some("new-model".into()), Some("low".into())), "a model agy did not list is passed as given");
        assert_eq!(resolve("gemini-4-carbon", "low", &[]), (Some("gemini-4-carbon".into()), Some("low".into())), "no list yet: as given");
    }
    #[test] fn args_mode_model_effort_resume() {
        assert_eq!(args(&ti("", "full-access"), &bases()), ["--print=", "--input-format", "stream-json", "--output-format", "stream-json", "--model", "gemini-4-argon-high", "--dangerously-skip-permissions"]);
        let v = args(&TurnIn { session: "C1".into(), runtime: "approval-required".into(), model: "default".into(), effort: "auto".into(), ..Default::default() }, &[]);
        assert_eq!(v[5..], ["--conversation", "C1"], "supervised adds no flag, the default model and an effort agy does not take are left out");
        assert_eq!(mode_args("auto-accept-edits"), ["--mode", "accept-edits"]); assert_eq!(mode_args("auto"), ["--mode", "auto"]); assert_eq!(mode_args(""), ["--dangerously-skip-permissions"]);
    }
    #[test] fn input_has_the_instructions_only_in_a_new_conversation() {
        let i = j(&input(&ti("", "auto"))); assert_eq!(i["event"], "user"); assert_eq!(i["message"]["role"], "user");
        assert!(i["message"]["content"].as_str().unwrap().starts_with("<backplane_instructions>\nRULES\n</backplane_instructions>\n\nhi"));
        assert_eq!(j(&input(&ti("C1", "auto")))["message"]["content"], "hi");
        let mut a = ti("C1", "auto"); a.images = vec!["/p/x.png".into()]; assert_eq!(j(&input(&a))["message"]["content"], "hi\n[attached image: /p/x.png]");
    }
    // test/fixtures/antigravity/cli-turn.jsonl: a real agy 1.4.2 turn (a command, then the reply)
    #[test] fn a_real_turn() {
        let mut s = St::default(); let got = feed(&mut s, include_str!("../../../../../test/fixtures/antigravity/cli-turn.jsonl"));
        assert_eq!(got[0], r#"{"type":"thread.started","thread_id":"e6a565ab-b096-4285-a77b-0e43cf2c73ed"}"#);
        assert!(got.contains(&r#"{"type":"item.completed","item":{"type":"command_execution","id":"agy-e6a565ab-b096-4285-a77b-0e43cf2c73ed-2","command":"ls"}}"#.to_string()), "{got:#?}");
        assert!(got.contains(&r#"{"type":"tool.done","id":"agy-e6a565ab-b096-4285-a77b-0e43cf2c73ed-2"}"#.to_string()));
        assert!(got.iter().filter(|l| l.contains("item.delta")).count() >= 3, "the reply streams");
        let msg: Vec<&String> = got.iter().filter(|l| l.contains("agent_message")).collect(); assert_eq!(msg.len(), 1); assert!(msg[0].contains("The files in the current directory"));
        assert_eq!(got.last().unwrap(), r#"{"type":"turn.completed","usage":{"input_tokens":16600,"cached_input_tokens":6166,"output_tokens":168,"reasoning_output_tokens":52,"model":""}}"#);
        assert!(s.done);
    }
    // test/fixtures/antigravity/cli-turn-1.5.5.jsonl: agy 1.5.5 (Nov 10), same flags and events as 1.4: a command, then the reply
    #[test] fn a_real_turn_on_1_5_5() {
        let mut s = St::default(); let got = feed(&mut s, include_str!("../../../../../test/fixtures/antigravity/cli-turn-1.5.5.jsonl"));
        assert!(got[0].starts_with(r#"{"type":"thread.started","thread_id":"#));
        assert!(got.iter().any(|l| l.contains("command_execution") && l.contains("ls")) && got.iter().any(|l| l.contains("tool.done")), "{got:#?}");
        assert!(got.iter().any(|l| l.contains("agent_message") && l.contains("DONE"))); assert!(got.last().unwrap().contains("turn.completed")); assert!(s.done);
    }
    #[test] fn a_resumed_turn_keeps_its_conversation_and_denials_are_said() {
        let mut s = St { session: "C1".into(), ..Default::default() };
        let got = feed(&mut s, r#"{"event":"init","conversation_id":"C1","init":{}}
{"event":"result","result":{"conversation_id":"C1","status":"SUCCESS","response":"","usage":{"input_tokens":5,"output_tokens":1},"denied_actions":[{"action":"command","display_name":"RunCommand"}]}}"#);
        assert!(!got.iter().any(|l| l.contains("thread.started")), "the thread's own conversation is kept");
        assert!(got[0].contains("not allowed to: RunCommand") && got[0].contains("\"notice\"")); assert!(got[1].contains("turn.completed"));
    }
    #[test] fn errors_fail_the_turn_with_a_way_on() {
        let mut s = St::default();
        let got = feed(&mut s, "error: not authenticated\n{\"event\":\"result\",\"result\":{\"status\":\"ERROR\",\"error\":\"\"}}");
        assert_eq!(got, [r#"{"type":"turn.failed","message":"not authenticated (sign in once by running `agy` in a terminal)"}"#]);
        let mut s = St::default(); let got = feed(&mut s, r#"{"event":"result","result":{"status":"ERROR","error":"Unknown model ID: x"}}"#);
        assert_eq!(got, [r#"{"type":"turn.failed","message":"Unknown model ID: x"}"#]);
    }
    #[test] fn quota_is_said_never_retried() {
        let mut s = St::default(); let got = feed(&mut s, r#"{"event":"result","result":{"status":"ERROR","error":"429 RESOURCE_EXHAUSTED"}}"#);
        assert_eq!(got.len(), 1); assert!(got[0].contains("turn.failed") && got[0].contains("does not retry or move to another account"));
    }
    /// Nov 11: agy's turn ended on Google draining a frontend. The failure it reports is one the hub reconnects on (settings/fallback.rs `transient`), never a sign-in hint.
    #[test] fn a_goaway_is_a_failure_the_hub_reconnects_on() {
        let mut s = St { session: "C1".into(), ..Default::default() };
        let got = feed(&mut s, r#"{"event":"step_update","step_update":{"conversation_id":"C1","step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"half a rep"}}
{"event":"result","result":{"conversation_id":"C1","status":"ERROR","error":"agent executor error: generating and executing: stream reading error: http2: server sent GOAWAY and closed the connection; LastStreamID=129, ErrCode=NO_ERROR, debug=\"server_shutting_down\""}}"#);
        let failed: Value = serde_json::from_str(got.last().unwrap()).unwrap(); assert_eq!(failed["type"], "turn.failed");
        assert!(crate::settings::fallback::transient(&failed).is_some(), "{failed}"); assert!(!failed["message"].as_str().unwrap().contains("sign in"));
    }
    #[test] fn tool_lines() {
        assert_eq!(tool_line(&j(r#"{"parameters":{"CommandLine":"ls -l"}}"#), "run_command"), "ls -l");
        assert_eq!(tool_line(&j(r#"{"parameters":{"ServerName":"backplane","ToolName":"thread_list"}}"#), "call_mcp_tool"), "call_mcp_tool backplane.thread_list");
        assert_eq!(tool_line(&j(r#"{"parameters":{"AbsolutePath":"/a/b"}}"#), "view_file"), "view_file /a/b"); assert_eq!(tool_line(&Value::Null, "wait"), "wait");
    }
    #[test] fn the_mcp_entry_is_kept_and_nothing_else_is_touched() {
        let d = super::super::muse::e2e::dir("agy-cli-mcp"); let p = mcp_config(&d);
        assert_eq!(ensure_mcp(&p, false, &[]), Mcp::Wrote); let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap(); assert_eq!(v["mcpServers"]["backplane"], mcp_entry());
        assert_eq!(ensure_mcp(&p, false, &[]), Mcp::Had); assert!(v["mcpServers"].get("pcbparts").is_none());
        std::fs::write(&p, r#"{"other":1,"mcpServers":{"aws":{"command":"uvx"},"backplane":{"command":"sh","args":["-c","old BACKPLANE_MCP_URL"]}}}"#).unwrap();
        assert_eq!(ensure_mcp(&p, false, &[]), Mcp::Wrote); let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["other"], 1); assert_eq!(v["mcpServers"]["aws"]["command"], "uvx"); assert_eq!(v["mcpServers"]["backplane"], mcp_entry());
        let keys: Vec<&String> = v["mcpServers"].as_object().unwrap().keys().collect(); assert_eq!(keys, ["aws", "backplane"], "the person's order is kept");
        std::fs::write(&p, r#"{"mcpServers":{"backplane":{"url":"https://mine"}}}"#).unwrap(); assert!(matches!(ensure_mcp(&p, true, &[]), Mcp::Skipped(w) if w.contains("of its own")));
        std::fs::write(&p, "{ // a comment\n}").unwrap(); assert!(matches!(ensure_mcp(&p, true, &[]), Mcp::Skipped(w) if w.contains("not plain JSON"))); assert_eq!(std::fs::read_to_string(&p).unwrap(), "{ // a comment\n}");
    }
    /// The bug: agy was given `backplane` only, so `call_mcp_tool pcbparts jlc_search` failed "tool jlc_search is not enabled for server pcbparts".
    #[test] fn pcbparts_is_kept_while_it_is_on_and_taken_out_when_it_is_off() {
        let d = super::super::muse::e2e::dir("agy-cli-pcbparts"); let p = mcp_config(&d);
        let read = || -> Value { serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap() };
        assert_eq!(ensure_mcp(&p, true, &[]), Mcp::Wrote); let v = read();
        assert_eq!(v["mcpServers"]["backplane"], mcp_entry()); assert_eq!(v["mcpServers"]["pcbparts"], json!({"serverUrl": "https://pcbparts.dev/mcp"}));
        assert_eq!(ensure_mcp(&p, true, &[]), Mcp::Had);
        // a file from before (backplane only) gains it at the next turn
        std::fs::write(&p, serde_json::to_string(&json!({"mcpServers": {"backplane": mcp_entry()}})).unwrap()).unwrap();
        assert_eq!(ensure_mcp(&p, true, &[]), Mcp::Wrote); assert_eq!(read()["mcpServers"]["pcbparts"], pcbparts_entry());
        // turned off in Settings: ours goes, backplane stays
        assert_eq!(ensure_mcp(&p, false, &[]), Mcp::Wrote); let v = read(); assert!(v["mcpServers"].get("pcbparts").is_none()); assert_eq!(v["mcpServers"]["backplane"], mcp_entry());
        assert_eq!(ensure_mcp(&p, false, &[]), Mcp::Had);
        // the person's own pcbparts (agy mcp add writes "disabled": false) is theirs, on or off
        let mine = json!({"disabled": false, "serverUrl": "https://pcbparts.dev/mcp"});
        std::fs::write(&p, serde_json::to_string(&json!({"mcpServers": {"backplane": mcp_entry(), "pcbparts": mine}})).unwrap()).unwrap();
        assert_eq!(ensure_mcp(&p, true, &[]), Mcp::Had); assert_eq!(ensure_mcp(&p, false, &[]), Mcp::Had); assert_eq!(read()["mcpServers"]["pcbparts"], mine);
        assert_eq!(std::fs::read_dir(p.parent().unwrap()).unwrap().count(), 1, "no temporary file is left");
    }
    #[test] fn user_configured_servers_are_wired_scoped_and_cleaned_up() {
        use crate::mcpx::model::{Kv, List, Server};
        let d = super::super::muse::e2e::dir("agy-cli-user-mcp");
        let p = mcp_config(&d);
        let read = || -> Value { serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap() };

        // Start with an unrelated user-configured server in mcp_config.json.
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, r#"{"mcpServers":{"aws":{"command":"uvx","args":["aws-mcp"]}}}"#).unwrap();

        let list = List {
            servers: vec![
                Server { id: "qrpedia".into(), transport: "http".into(), url: "https://qrpedia.com/mcp".into(), enabled: true, ..Default::default() },
                Server { id: "fetch".into(), transport: "stdio".into(), command: "uvx".into(), args: vec!["mcp-server-fetch".into()], env: vec![Kv::sec("API_KEY", "mcp-fetch-api_key", "")], enabled: true, ..Default::default() },
                Server { id: "github".into(), transport: "http".into(), url: "https://api.githubcopilot.com/mcp/".into(), headers: vec![Kv::sec("Authorization", "mcp-gh-pat", "Bearer ")], enabled: true, ..Default::default() },
                Server { id: "off-srv".into(), transport: "http".into(), url: "https://off.example/mcp".into(), enabled: false, ..Default::default() },
                Server { id: "claude-only".into(), transport: "http".into(), url: "https://claude.example/mcp".into(), enabled: true, providers: vec!["claude".into()], ..Default::default() },
                Server { id: "other-proj".into(), transport: "http".into(), url: "https://p2.example/mcp".into(), enabled: true, projects: vec!["p2".into()], ..Default::default() },
                Server { id: "bot-only".into(), transport: "http".into(), url: "https://bot.example/mcp".into(), enabled: true, bots: Some(vec!["bot2".into()]), ..Default::default() },
            ],
        };
        let ids: Vec<String> = list.for_thread("antigravity", "p1", "bot1").into_iter().map(|s| s.id.clone()).collect();
        assert_eq!(ids, ["qrpedia", "fetch", "github"]);

        assert_eq!(ensure_mcp(&p, true, &ids), Mcp::Wrote);
        let v = read();
        assert_eq!(v["mcpServers"]["aws"], json!({"command":"uvx","args":["aws-mcp"]}));
        assert_eq!(v["mcpServers"]["backplane"], mcp_entry());
        assert_eq!(v["mcpServers"]["pcbparts"], pcbparts_entry());
        assert_eq!(v["mcpServers"]["qrpedia"], mcp_run_entry("qrpedia"));
        assert_eq!(v["mcpServers"]["fetch"], mcp_run_entry("fetch"));
        assert_eq!(v["mcpServers"]["github"], mcp_run_entry("github"));
        for hidden in ["off-srv", "claude-only", "other-proj", "bot-only"] {
            assert!(v["mcpServers"].get(hidden).is_none(), "{hidden} must not be wired");
        }
        let raw = std::fs::read_to_string(&p).unwrap();
        assert!(!raw.contains("mcp-fetch-api_key") && !raw.contains("mcp-gh-pat") && !raw.contains("Bearer"), "no secret or vault name in mcp_config.json");
        assert!(!args(&ti("", "auto"), &[]).join(" ").contains("mcp-gh-pat"));
        assert_eq!(ensure_mcp(&p, true, &ids), Mcp::Had);

        // Bot scoping: a person's own thread (""), and bot2, get bot-only; bot1 does not.
        let person_ids: Vec<String> = list.for_thread("antigravity", "p1", "").into_iter().map(|s| s.id.clone()).collect();
        assert_eq!(person_ids, ["qrpedia", "fetch", "github", "bot-only"]);
        let bot2_ids: Vec<String> = list.for_thread("antigravity", "p1", "bot2").into_iter().map(|s| s.id.clone()).collect();
        assert_eq!(bot2_ids, ["qrpedia", "fetch", "github", "bot-only"]);

        // Disabling/filtering out qrpedia removes Backplane's managed entry, keeps fetch & aws.
        let reduced = vec!["fetch".to_string(), "github".to_string()];
        assert_eq!(ensure_mcp(&p, true, &reduced), Mcp::Wrote);
        let v = read();
        assert!(v["mcpServers"].get("qrpedia").is_none());
        assert_eq!(v["mcpServers"]["fetch"], mcp_run_entry("fetch"));
        assert_eq!(v["mcpServers"]["aws"], json!({"command":"uvx","args":["aws-mcp"]}));

        // User-owned entry with same name is never overwritten or removed.
        let mine = json!({"url": "https://mine.example/mcp"});
        std::fs::write(&p, serde_json::to_string(&json!({"mcpServers": {"backplane": mcp_entry(), "qrpedia": mine}})).unwrap()).unwrap();
        assert_eq!(ensure_mcp(&p, false, &["qrpedia".into()]), Mcp::Had);
        assert_eq!(read()["mcpServers"]["qrpedia"], mine);
        assert_eq!(ensure_mcp(&p, false, &[]), Mcp::Had);
        assert_eq!(read()["mcpServers"]["qrpedia"], mine);

        // Duplicate, empty, reserved, and project-* IDs are handled cleanly.
        assert_eq!(
            ensure_mcp(&p, false, &["".into(), "backplane".into(), "pcbparts".into(), "qrpedia".into(), "qrpedia".into(), "project-abc123".into()]),
            Mcp::Wrote
        );
        let v = read();
        assert_eq!(v["mcpServers"]["qrpedia"], mine);
        assert_eq!(v["mcpServers"]["project-abc123"], mcp_run_entry("project-abc123"));
        assert!(v["mcpServers"].get("").is_none());

        // Wrapper shell command is a no-op outside Backplane and passes --mcp-run inside Backplane.
        #[cfg(unix)]
        {
            let o = std::process::Command::new("sh").args(["-c", &mcp_run_sh("qrpedia")]).env_remove("BACKPLANE_MCP_URL").output().unwrap();
            assert!(o.status.success() && o.stdout.is_empty());
            let exe = d.join("hub");
            std::fs::write(&exe, "#!/bin/sh\necho \"run $* $BACKPLANE_MCP_URL\"\n").unwrap();
            { use crate::plat::fs::PermissionsExt; std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap(); }
            let o = std::process::Command::new("sh").args(["-c", &mcp_run_sh("qrpedia")]).env("BACKPLANE_MCP_URL", "http://u").env("BACKPLANE_HUB_EXE", &exe).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&o.stdout), "run --mcp-run qrpedia http://u\n");
        }
    }
    /// Nov 20: a hub started over SSH ran agy on the token file alone while the person's desktop agy kept the sign-in in the keyring, leaving the
    /// file with only metadata; every turn then failed "not logged into Antigravity". The file's structure here is agy 1.5.13's (token values made up).
    #[test] fn the_sign_in_is_read_where_it_is() {
        let full = r#"{"token":{"access_token":"a","token_type":"Bearer","refresh_token":"r","expiry":"2026-11-20T12:10:43-05:00","expires_in":3599},"auth_method":"consumer","id_token_email":"x@y.z"}"#;
        let meta = r#"{"token":{"token_type":"Bearer","expiry":"2026-11-20T12:10:43-05:00"},"auth_method":"consumer","id_token_email":"x@y.z"}"#;
        assert!(file_has_token(full)); assert!(!file_has_token(meta)); assert!(!file_has_token(r#"{"token":{"refresh_token":""}}"#)); assert!(!file_has_token("")); assert!(!file_has_token("not json"));
        let env = |vars: &'static [(&'static str, &'static str)]| move |k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        let ssh_bus: &[(&str, &str)] = &[("SSH_CONNECTION", "1 2 3 4"), ("SSH_TTY", "/dev/pts/1"), ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus")];
        assert_eq!(storage_unset(Some(meta), env(ssh_bus)), SSH_VARS, "the keyring holds it: agy runs as in a desktop terminal");
        assert_eq!(storage_unset(None, env(ssh_bus)), SSH_VARS, "no file at all: the keyring is the only place it can be");
        assert!(storage_unset(Some(full), env(ssh_bus)).is_empty(), "the file holds it: agy keeps reading the file, and never moves it into the keyring");
        assert!(storage_unset(Some(meta), env(&[("SSH_CLIENT", "1 2 3"), ("DBUS_SESSION_BUS_ADDRESS", "")])).is_empty(), "no session bus: no keyring to reach");
        assert!(storage_unset(Some(meta), env(&[("DBUS_SESSION_BUS_ADDRESS", "unix:x")])).is_empty(), "no SSH session: agy already uses its keyring");
        assert!(storage_need_ssh(Some(full), env(&[])), "headless file token with no SSH vars: set SSH_CONNECTION so agy reads the file");
        assert!(!storage_need_ssh(Some(full), env(ssh_bus)), "SSH var already set");
        assert!(!storage_need_ssh(Some(meta), env(&[])), "metadata only: do not force file store");
        assert!(!storage_need_ssh(None, env(&[])), "no token file");
        assert_eq!(token_file(Path::new("/h")), Path::new("/h/.gemini/antigravity-cli/antigravity-oauth-token"));
    }
    #[test] fn credential_scope_and_sign_in_ignore_empty_or_dir_markers() {
        use crate::plat::dirs::Os;
        let h = crate::plat::tmp::dir("agy-cli-scope-markers");
        assert!(!has_sign_in_in(Os::Linux, &h, &|_| None));
        // 0-byte token or scope file and directories must not count as signed in
        let tok = token_file(&h);
        std::fs::create_dir_all(tok.parent().unwrap()).unwrap();
        std::fs::write(&tok, "").unwrap();
        assert!(!has_sign_in_in(Os::Linux, &h, &|_| None), "0-byte token file is not a sign-in");
        let scope_dir = h.join(".config/antigravity/credential-user-scope");
        std::fs::create_dir_all(&scope_dir).unwrap();
        assert!(!has_sign_in_in(Os::Linux, &h, &|_| None), "directory is not a scope marker");
        std::fs::remove_dir(&scope_dir).unwrap();
        std::fs::write(&scope_dir, "").unwrap();
        assert!(!has_sign_in_in(Os::Linux, &h, &|_| None), "0-byte scope file is not a sign-in");
        // Capitalized Antigravity config folder on case-sensitive filesystems
        let cap = h.join(".config/Antigravity/credential-user-scope");
        std::fs::create_dir_all(cap.parent().unwrap()).unwrap();
        std::fs::write(&cap, "scope").unwrap();
        assert!(has_sign_in_in(Os::Linux, &h, &|_| None));
        // ~/.gemini/antigravity-cli/credential-user-scope fallback
        let h2 = crate::plat::tmp::dir("agy-cli-gemini-scope");
        let gs = h2.join(".gemini/antigravity-cli/credential-user-scope");
        std::fs::create_dir_all(gs.parent().unwrap()).unwrap();
        std::fs::write(&gs, "scope").unwrap();
        assert!(has_sign_in_in(Os::Mac, &h2, &|_| None));
        // says_signed_out
        assert!(says_signed_out("", "Error: Please sign in to view account usage."));
        assert!(says_signed_out("", "Error: not signed in; run 'agy login' to sign in"));
        assert!(says_signed_out("", "Error: unauthenticated"));
        assert!(!says_signed_out("Gemini Models\tWeekly Limit Remaining\t40%\t", ""));
        assert!(!says_signed_out("", "Error: unexpected argument \"usage\""));
    }
    #[test] fn the_runner_takes_the_named_variables_out() {
        let d = super::super::muse::e2e::dir("agy-cli-unset"); let exe = d.join("agy"); std::fs::write(&exe, "#!/bin/sh\necho \"[$SSH_CONNECTION][$SSH_TTY][$BACKPLANE_AGY_UNSET][$KEEP] $*\"\n").unwrap();
        { use crate::plat::fs::PermissionsExt; std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap(); }
        let run = |unset: &str| { let o = std::process::Command::new("sh").args(["-c", RUN]).arg(&exe).args(["--print=", "a b"]).env("SSH_CONNECTION", "c").env("SSH_TTY", "t").env("KEEP", "k").env(UNSET_VAR, unset).output().unwrap(); String::from_utf8_lossy(&o.stdout).into_owned() };
        assert_eq!(run(&SSH_VARS.join(" ")), "[][][][k] --print= a b\n");
        assert_eq!(run(""), "[c][t][][k] --print= a b\n", "nothing named: the environment is the hub's");
    }
    #[test] fn the_mcp_command_does_nothing_outside_backplane() {
        let o = std::process::Command::new("sh").args(["-c", MCP_SH]).env_remove("BACKPLANE_MCP_URL").output().unwrap(); assert!(o.status.success() && o.stdout.is_empty());
        let d = super::super::muse::e2e::dir("agy-cli-mcpsh"); let exe = d.join("hub"); std::fs::write(&exe, "#!/bin/sh\necho \"bridge $1 $BACKPLANE_MCP_URL\"\n").unwrap();
        { use crate::plat::fs::PermissionsExt; std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap(); }
        let o = std::process::Command::new("sh").args(["-c", MCP_SH]).env("BACKPLANE_MCP_URL", "http://u").env("BACKPLANE_HUB_EXE", &exe).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout), "bridge --mcp-stdio http://u\n");
    }
    /// T3 Code #39869: a 404 after the model already responded in this turn is a transient edge error; a 404 before any model step is not.
    #[test] fn mid_turn_404_is_transient_while_initial_404_is_not() {
        let mut s = St { session: "C1".into(), ..Default::default() };
        let pre = feed(&mut s, r#"{"event":"result","result":{"conversation_id":"C1","status":"ERROR","error":"NOT_FOUND (code 404): Model not found"}}"#);
        let pre_v: Value = serde_json::from_str(&pre[0]).unwrap();
        assert!(crate::settings::fallback::transient(&pre_v).is_none(), "initial 404 is not retried: {pre_v}");
        let mut s2 = St { session: "C1".into(), ..Default::default() };
        let mid = feed(&mut s2, r#"{"event":"step_update","step_update":{"conversation_id":"C1","step_index":1,"state":"ACTIVE","step_type":"agent_response","text_delta":"working..."}}
{"event":"result","result":{"conversation_id":"C1","status":"ERROR","error":"Error 404, Message: Requested entity was not found, Status: NOT_FOUND"}}"#);
        let mid_v: Value = serde_json::from_str(mid.last().unwrap()).unwrap();
        assert_eq!(mid_v["type"], "turn.failed");
        assert!(crate::settings::fallback::transient(&mid_v).is_some(), "mid-turn 404 reconnects: {mid_v}");
    }
    /// T3 Code #28889: a lost Claude thinking signature breaks the saved conversation; clearing the session lets the next turn start fresh.
    #[test] fn invalid_thinking_signature_clears_broken_session() {
        let mut s = St { session: "C-BROKEN".into(), ..Default::default() };
        let got = feed(&mut s, r#"{"event":"result","result":{"conversation_id":"C-BROKEN","status":"ERROR","error":"messages.4.content.0.thinking.signature: Field required"}}"#);
        assert_eq!(s.session, "");
        assert!(got.iter().any(|l| l == r#"{"type":"thread.started","thread_id":""}"#), "{got:#?}");
        assert!(got.last().unwrap().contains("lost thinking signature"), "{got:#?}");
        assert!(invalid_thinking_signature("messages.12.content.1: Invalid `signature` in `thinking` block"));
    }
    /// T3 Code #37537/#37377: open tool calls are closed when the turn finishes or fails without a tool DONE update.
    #[test] fn open_tools_close_on_result() {
        let mut s = St { session: "C1".into(), ..Default::default() };
        let got = feed(&mut s, r#"{"event":"step_update","step_update":{"conversation_id":"C1","step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"sleep 5"}}}}
{"event":"result","result":{"conversation_id":"C1","status":"ERROR","error":"interrupted"}}"#);
        assert!(got.contains(&r#"{"type":"tool.done","id":"agy-C1-2"}"#.to_string()), "{got:#?}");
        assert!(got.last().unwrap().contains("turn.failed"));
    }
    /// Context-full errors mention "token" and must not get a sign-in hint; "not logged in" and "No browser is available here" (T3 Code #36037) must get one.
    #[test] fn hint_does_not_misfire_on_token_count_and_catches_no_browser() {
        let ctx = "The input token count (1048977) exceeds the maximum number of tokens allowed (1048576).";
        assert_eq!(hint(ctx), ctx, "context-full is not a sign-in error");
        assert!(hint("You are not logged into Antigravity").contains("sign in once by running `agy`"));
        assert!(hint("No browser is available here. Run agy --login.").contains("sign in once by running `agy`"));
    }
    /// Non-streaming SUCCESS results fall back to `result.response` when no `text_delta` arrived.
    #[test] fn result_response_fallback_when_no_deltas_streamed() {
        let mut s = St { session: "C1".into(), ..Default::default() };
        let got = feed(&mut s, r#"{"event":"result","result":{"conversation_id":"C1","status":"SUCCESS","response":"Final answer","usage":{"input_tokens":10,"output_tokens":3}}}"#);
        assert!(got.iter().any(|l| l.contains("agent_message") && l.contains("Final answer")), "{got:#?}");
        assert!(got.last().unwrap().contains("turn.completed"));
    }
    /// T3 Code #26374: stale CHROME_CRASHPAD_PIPE_NAME is unset before launching agy.
    #[test] fn runner_unsets_crashpad_pipe() {
        let d = super::super::muse::e2e::dir("agy-cli-crashpad"); let exe = d.join("agy"); std::fs::write(&exe, "#!/bin/sh\necho \"[$CHROME_CRASHPAD_PIPE_NAME]\"\n").unwrap();
        { use crate::plat::fs::PermissionsExt; std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap(); }
        let o = std::process::Command::new("sh").args(["-c", RUN]).arg(&exe).env("CHROME_CRASHPAD_PIPE_NAME", "\\\\.\\pipe\\stale").env(UNSET_VAR, "").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout), "[]\n");
    }
    /// Stale `--conversation <uuid>` error from agy maps to `turn.failed` recognized by `session_gone`, and a cleared session starts fresh without `--conversation`.
    #[test] fn conversation_not_found_triggers_session_gone_and_fresh_args_omit_conversation() {
        let mut s = St { session: "1dc9129b-3d61-464e-9673-8010422a9e76".into(), ..Default::default() };
        let got = feed(&mut s, r#"{"event":"result","result":{"status":"ERROR","error":"conversation \"1dc9129b-3d61-464e-9673-8010422a9e76\" not found"}}"#);
        assert_eq!(got.len(), 1);
        let v: Value = serde_json::from_str(&got[0]).unwrap();
        assert_eq!(v["type"], "turn.failed");
        assert!(crate::agents::session_gone(v["message"].as_str().unwrap()), "{v}");
        let fresh_args = args(&ti("", "auto"), &[]);
        assert!(!fresh_args.iter().any(|a| a == "--conversation"), "fresh retry must not pass --conversation: {fresh_args:?}");
        let fresh_in = j(&input(&ti("", "auto")));
        assert!(fresh_in["message"]["content"].as_str().unwrap().contains("<backplane_instructions>"), "fresh retry includes instructions");
    }
}
