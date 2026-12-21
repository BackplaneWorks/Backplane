//! Which agents are installed and what models each offers (0.14's Models.detect, src/server/server.bend): the `models` info the composer's picker,
//! Settings > Agents and the `&` mentions read. Each CLI is asked the way 0.14 asked it, read-only and with no model turn:
//!   claude: an `initialize` control request (`claude -p --strict-mcp-config --input-format stream-json`), answered before any model is called;
//!   codex: its own cache (`~/.codex/models_cache.json`); grok: `grok models`; muse: `muse serve`'s model/list; opencode: `opencode models` and
//!   `opencode auth list`; pi: `pi --list-models` (offline); omp: `omp models --json`; antigravity: what is installed under the home.
//! The window opens before any of this: the hub serves the list it found last time (`<home>/models.cache`) and probes after it, then every
//! 15 minutes; a list that changed is cached, pushed and every view is drawn again (`Hub::bump_views`). A copy of a real log probes nothing.
//! The parsers are pure and tested; `detect` is the only part that runs programs (through proc.rs, as agents).
use crate::agents::providers::{agy, muse, opencode};
use crate::hub::Hub;
use crate::proc::{self, Kind};
use serde_json::{json, Map, Value};
use std::{path::{Path, PathBuf}, sync::Arc, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

/// A control request must never start the user's MCP servers. Real turns use their own tool configuration.
pub(super) const CLAUDE_PROBE: &[&str] = &["-p", "--strict-mcp-config", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"];

/// 0.14's Models.every(): the full detection's period.
const EVERY: Duration = Duration::from_secs(900);

// ---- the parsers (pure) ----

/// The probe's `initialize` answer: its models ([] when it failed or the CLI is too old to answer).
pub fn claude_listed(out: &str) -> Vec<Value> {
    out.lines().filter(|l| l.contains("\"control_response\"")).find_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
        .and_then(|v| v["response"]["response"]["models"].as_array().cloned()).unwrap_or_default()
}
/// A Claude id's family and version: "claude-fable-5-2" -> ("fable", [5, 2]); None for a dated id, an alias or another shape.
fn claude_version(id: &str) -> Option<(&str, Vec<u32>)> {
    let mut p = id.strip_prefix("claude-")?.split('-'); let fam = p.next()?;
    if !["opus", "sonnet", "haiku", "fable"].contains(&fam) { return None }
    let v = p.map(|x| if x.len() < 4 { x.parse().ok() } else { None }).collect::<Option<Vec<u32>>>()?;
    if v.is_empty() { None } else { Some((fam, v)) }
}
/// The CLI's own model rows plus the newest model of each family that the API lists (`GET /v1/models`, `api`) and the CLI's list lacks: a CLI release lags a model
/// the account already has (Fable 5.2 was usable on Claude Code 2.1.321, which listed only 5.1). The new row follows its family's newest row and takes its
/// efforts, description and a `[1m]` suffix; the CLI's rows are untouched. A family the CLI does not list is not added (no efforts are known for it).
pub fn claude_extend(mut xs: Vec<Value>, api: &Value) -> Vec<Value> {
    let Some(ids) = api["data"].as_array() else { return xs };
    let mut add: Vec<(usize, Value)> = vec![];
    for fam in ["fable", "opus", "sonnet", "haiku"] {
        let best = xs.iter().enumerate().filter_map(|(i, o)| claude_version(gs(o, "resolvedModel")).filter(|(f, _)| *f == fam).map(|(_, v)| (v, i))).max_by(|a, b| a.0.cmp(&b.0));
        let Some((have, at)) = best else { continue };
        let newer = ids.iter().filter_map(|o| { let id = gs(o, "id"); claude_version(id).filter(|(f, v)| *f == fam && *v > have).map(|(_, v)| (v, o.clone())) }).max_by(|a, b| a.0.cmp(&b.0));
        let Some((_, o)) = newer else { continue };
        let (id, row) = (gs(&o, "id").to_string(), &xs[at]);
        let name = { let d = gs(&o, "display_name"); d.strip_prefix("Claude ").unwrap_or(d).to_string() };
        let suffix = if gs(row, "value").ends_with("[1m]") { "[1m]" } else { "" };
        let mut n = row.clone();
        n["value"] = json!(format!("{id}{suffix}")); n["resolvedModel"] = json!(id); n["displayName"] = json!(if name.is_empty() { id.clone() } else { name });
        add.push((at + 1, n));
    }
    for (at, n) in add.into_iter().rev() { xs.insert(at.min(xs.len()), n) }
    xs
}
fn gs<'a>(o: &'a Value, k: &str) -> &'a str { o.get(k).and_then(Value::as_str).unwrap_or("") }
/// At most this many of a gateway's models are offered (OpenRouter lists hundreds; the catalog travels in every accounts snapshot).
pub const GATEWAY_MAX_MODELS: usize = 200;
/// A gateway account's catalog (`{id, label, efforts}` rows, accounts_io.rs `GATEWAY`): the gateway's own models list (`api`, `GET <base>/v1/models`: OpenRouter's
/// `{data:[{id, name, supported_parameters}]}` or the Anthropic API's `{data:[{id, display_name}]}`), in its order, leaving out a model the gateway says takes no tools
/// (Claude Code cannot work without them); each row labelled "Name · id" and taking the efforts Claude Code lists for that id (`cli`: its `initialize` models), none
/// otherwise. The gateway's list is the one that counts: Claude Code 2.1.333 with gateway discovery on asks the gateway's `/v1/models` but still answers `initialize`
/// with its own aliases only. A gateway that lists nothing: Claude Code's own rows as they are (not its "default").
pub fn gateway_catalog(cli: &[Value], api: &Value) -> Vec<Value> {
    let efforts = |id: &str| cli.iter().find(|o| gs(o, "value") == id).and_then(|o| o.get("supportedEffortLevels").and_then(Value::as_array)).map(|a| a.iter().filter_map(Value::as_str).take(12).map(|e| json!(e)).collect::<Vec<_>>()).unwrap_or_default();
    let tidy = |t: &str| t.chars().filter(|c| !c.is_control()).take(96).collect::<String>().trim().to_string();
    let listed: Vec<Value> = api["data"].as_array().into_iter().flatten().filter_map(|o| {
        let id = tidy(gs(o, "id"));
        if id.is_empty() || id.len() > 96 || id.contains(char::is_whitespace) { return None }
        if o.get("supported_parameters").and_then(Value::as_array).map_or(false, |ps| !ps.iter().any(|p| p == "tools")) { return None }
        let name = tidy(if gs(o, "name").is_empty() { gs(o, "display_name") } else { gs(o, "name") });
        Some(json!({"id":id,"label":if name.is_empty() || name == id { id.clone() } else { format!("{name} \u{b7} {id}") },"efforts":efforts(&id)}))
    }).take(GATEWAY_MAX_MODELS).collect();
    if !listed.is_empty() { return listed }
    cli.iter().filter(|o| !gs(o, "value").is_empty() && gs(o, "value") != "default").take(GATEWAY_MAX_MODELS).map(|o| {
        let (v, d) = (tidy(gs(o, "value")), tidy(gs(o, "displayName")));
        json!({"id":v,"label":if d.is_empty() || d == v { v.clone() } else { format!("{d} \u{b7} {v}") },"efforts":efforts(gs(o, "value"))})
    }).collect()
}
/// Claude.values: what a thread may pick ("default" is the picker's own first row).
pub fn claude_models(xs: &[Value]) -> Vec<String> {
    if xs.is_empty() { return super::models::CLAUDE.iter().map(|s| s.to_string()).collect() }
    xs.iter().map(|o| gs(o, "value")).filter(|v| !v.is_empty() && *v != "default").map(str::to_string).collect()
}
/// Claude.about: "Opus 5.5 · claude-opus-5-5" a model (its description when the value is the full name), and the efforts each takes (none for a model without).
pub fn claude_about(cli: &str, xs: &[Value]) -> Value {
    if xs.is_empty() { let mut a = super::models::about()["claude"].clone(); a["cli"] = json!(cli); return a }
    let (mut labels, mut efforts) = (Map::new(), Map::new());
    for o in xs {
        let v = gs(o, "value"); if v.is_empty() { continue }
        let tail = if v == gs(o, "resolvedModel") { gs(o, "description") } else { gs(o, "resolvedModel") };
        let name = { let d = gs(o, "displayName"); if d.is_empty() { v } else { d } };
        labels.insert(v.into(), json!(if tail.is_empty() { name.to_string() } else { format!("{name} · {tail}") }));
        efforts.insert(v.into(), o.get("supportedEffortLevels").cloned().filter(Value::is_array).unwrap_or(json!([])));
    }
    json!({"cli": cli, "labels": labels, "efforts": efforts})
}
/// Codex's cached list ({"models": [{"slug", "visibility", "display_name", "description", "supported_reasoning_levels"}]}): the listed slugs.
pub fn codex_models(text: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    v["models"].as_array().into_iter().flatten().filter(|o| o.get("visibility").and_then(Value::as_str).unwrap_or("list") == "list").map(|o| gs(o, "slug")).filter(|s| !s.is_empty()).map(str::to_string).collect()
}
/// About.codex: "GPT-6.1-Sol · Latest workhorse model..." a model, the reasoning levels each takes, and any descriptions Codex gives for them.
pub fn codex_about(cli: &str, text: &str) -> Value {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let (mut labels, mut efforts, mut effort_notes, mut speeds) = (Map::new(), Map::new(), Map::new(), Map::new());
    let (mut default_efforts, mut default_notes) = (Vec::<String>::new(), Map::new());
    labels.insert("default".into(), json!("Codex's configured default"));
    for o in v["models"].as_array().into_iter().flatten() {
        let s = gs(o, "slug"); if s.is_empty() { continue }
        let listed = o.get("visibility").and_then(Value::as_str).unwrap_or("list") == "list";
        labels.insert(s.into(), json!([gs(o, "display_name"), gs(o, "description")].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")));
        if let Some(ls) = o.get("supported_reasoning_levels").and_then(Value::as_array) {
            let mut m_effs = Vec::new();
            let mut m_notes = Map::new();
            for l in ls {
                let eff = gs(l, "effort");
                if eff.is_empty() { continue }
                m_effs.push(json!(eff));
                if listed && !default_efforts.iter().any(|x| x == eff) { default_efforts.push(eff.to_string()); }
                let desc = gs(l, "description").trim();
                if !desc.is_empty() {
                    m_notes.insert(eff.into(), json!(desc));
                    if listed && !default_notes.contains_key(eff) { default_notes.insert(eff.into(), json!(desc)); }
                }
            }
            efforts.insert(s.into(), Value::Array(m_effs));
            if !m_notes.is_empty() { effort_notes.insert(s.into(), Value::Object(m_notes)); }
        }
        // the speed tiers this account's catalog offers the model (agents/speed.rs): `additional_speed_tiers` ["fast", "ultrafast"], or a `service_tiers` row by that id
        let tiers: Vec<Value> = crate::agents::speed::MODES.iter().filter(|m| o["additional_speed_tiers"].as_array().map_or(false, |a| a.iter().any(|x| x == *m))
            || o["service_tiers"].as_array().map_or(false, |a| a.iter().any(|x| x["id"] == **m))).map(|m| json!(m)).collect();
        if !tiers.is_empty() { speeds.insert(s.into(), Value::Array(tiers)); }
    }
    if !default_efforts.is_empty() { efforts.insert("default".into(), json!(default_efforts)); }
    if !default_notes.is_empty() { effort_notes.insert("default".into(), Value::Object(default_notes)); }
    let mut out = json!({"cli": cli, "labels": labels, "efforts": efforts, "speeds": speeds});
    if !effort_notes.is_empty() { out["effort_notes"] = Value::Object(effort_notes); }
    out
}
fn bullet(l: &str) -> Option<&str> { let t = l.trim(); t.strip_prefix("* ").or_else(|| t.strip_prefix("- ")).and_then(|r| r.split(' ').next()).filter(|s| !s.is_empty()) }
/// `grok models`: "  * grok-4.6 (default)" / "  - grok-4.5" lines.
pub fn grok_models(out: &str) -> Vec<String> { out.lines().filter_map(bullet).map(str::to_string).collect() }
pub fn grok_about(cli: &str, out: &str) -> Value {
    let mut labels = Map::new();
    if !grok_models(out).is_empty() { labels.insert("default".into(), json!("Grok's own default")); }
    for l in out.lines() { if let Some(s) = bullet(l) { labels.insert(s.into(), json!(if l.contains("(default)") { "Grok's default model" } else { "Grok" })); } }
    json!({"cli": cli, "labels": labels})
}
/// `opencode auth list`'s rows ("Name  method  stored") as the listing script's "!auth\t<name>\t<method>" lines.
pub fn opencode_auth(out: &str) -> String {
    out.lines().filter_map(|l| { let l = l.trim_end(); let f: Vec<&str> = l.split("  ").map(str::trim).filter(|x| !x.is_empty()).collect();
        (f.len() >= 3 && f[f.len() - 1] == "stored").then(|| format!("!auth\t{}\t{}\n", f[0], f[1])) }).collect()
}
/// `opencode models`' stdout as the listing script keeps it: "provider/model" lines only.
pub fn opencode_lines(out: &str) -> String { out.lines().map(str::trim_end).filter(|l| !l.is_empty() && !l.contains(' ') && l.contains('/') && l.chars().next().map_or(false, |c| c.is_ascii_alphanumeric())).map(|l| format!("{l}\n")).collect() }
/// `pi --list-models`: "provider model context max-out thinking images" rows after a header, here (id, thinks).
pub fn pi_rows(out: &str) -> Vec<(String, bool)> {
    out.lines().skip(1).filter_map(|l| { let f: Vec<&str> = l.split_whitespace().collect(); (f.len() >= 6).then(|| (format!("{}/{}", f[0], f[1]), f[4] == "yes")) }).collect()
}
pub fn pi_about(cli: &str, rows: &[(String, bool)]) -> Value {
    let pi_levels = crate::agents::providers::pi::PI_LEVELS;
    let mut efforts = Map::new(); efforts.insert("default".into(), json!(pi_levels));
    for (id, thinks) in rows { efforts.insert(id.clone(), if *thinks { json!(pi_levels) } else { json!([]) }); }
    json!({"cli": cli, "labels": {"default": "Pi's configured default"}, "efforts": efforts})
}
/// `omp models --json`: each model's selector "provider/id", its name and the thinking levels it takes (null: none); its sessions also take off and auto.
pub fn omp_list(out: &str) -> Vec<Value> { serde_json::from_str::<Value>(out).ok().and_then(|v| v["models"].as_array().cloned()).unwrap_or_default() }
pub fn omp_about(cli: &str, xs: &[Value]) -> Value {
    let (mut labels, mut efforts) = (Map::new(), Map::new());
    labels.insert("default".into(), json!("Oh My Pi's configured default")); efforts.insert("default".into(), json!(crate::agents::providers::pi::OMP_LEVELS));
    for o in xs {
        let s = gs(o, "selector"); if s.is_empty() { continue }
        labels.insert(s.into(), json!(format!("{} · {s}", gs(o, "name"))));
        let th = o.get("thinking").and_then(Value::as_array).map(|a| { let mut v = vec![json!("off"), json!("auto")]; v.extend(a.iter().cloned()); Value::Array(v) }).unwrap_or(json!([]));
        efforts.insert(s.into(), th);
    }
    json!({"cli": cli, "labels": labels, "efforts": efforts})
}
/// The first line of `--version`.
pub fn version_line(out: &str) -> String { out.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(80).collect() }

/// Everything one detection found, before it is turned into the info.
#[derive(Default)]
pub struct Found {
    pub claude: Option<(String, Vec<Value>)>, pub codex: Option<(String, String)>, pub grok: Option<(String, String)>, pub muse: Option<(String, Vec<Value>)>,
    pub opencode: Option<(String, String)>, pub pi: Option<(String, Vec<(String, bool)>)>, pub omp: Option<(String, Vec<Value>)>, pub agy: agy::Info,
}
/// Models.found: the `models` info (a JSON text) from what was found: None is an agent that is not installed.
pub fn info_of(f: &Found) -> String {
    let base = super::models::about();
    let none = |p: &str| { let mut a = base[p].clone(); a["cli"] = json!(""); a };
    let (cl, cla) = match &f.claude { Some((v, xs)) => (claude_models(xs), claude_about(v, xs)), None => (super::models::CLAUDE.iter().map(|s| s.to_string()).collect(), none("claude")) };
    let (cx, cxa) = match &f.codex { Some((v, t)) => (codex_models(t), codex_about(v, t)), None => (vec![], none("codex")) };
    let (gk, gka) = match &f.grok { Some((v, o)) => (grok_models(o), grok_about(v, o)), None => (vec![], none("grok")) };
    let (ms, msa) = match &f.muse { Some((v, xs)) => (muse::models(xs), json!({"cli": v, "labels": muse::about(xs)})), None => (vec![], none("muse")) };
    let (oc, oca) = match &f.opencode { Some((v, o)) => (opencode::models(o), opencode::about(v, o)), None => (vec![], opencode::about("", "")) };
    let (pi, pia) = match &f.pi { Some((v, rows)) => (rows.iter().map(|r| r.0.clone()).collect(), pi_about(v, rows)), None => (vec![], none("pi")) };
    let (om, oma) = match &f.omp { Some((v, xs)) => (xs.iter().map(|o| gs(o, "selector").to_string()).filter(|s| !s.is_empty()).collect(), omp_about(v, xs)), None => (vec![], none("omp")) };
    let mut info = json!({"claude": cl, "codex": cx, "grok": gk, "muse": ms, "antigravity": agy::info_models(&f.agy), "opencode": oc, "pi": pi, "omp": om, "agy": agy::info_json(&f.agy), "probed": true,
        "about": {"claude": cla, "codex": cxa, "grok": gka, "muse": msa, "antigravity": agy::info_about(&f.agy), "opencode": oca, "pi": pia, "omp": oma}});
    super::agent_versions::mark(&mut info); // each found CLI's version against the supported ones
    info.to_string()
}

/// The models cache's text (0.14's Cache.of: the list's JSON on the first line; the prompt's text after it, unused here) and back.
pub fn cache_text(info: &str) -> String { format!("{}\n", info.replace('\n', "")) }
pub fn cache_read(text: &str) -> Option<String> {
    let first = text.lines().next()?.trim();
    serde_json::from_str::<Value>(first).ok().filter(|v| v["claude"].is_array() && v["about"].is_object()).map(|_| first.to_string())
}

// ---- running the CLIs ----

/// A program's exit code and stdout, None when it could not start or ran out of time (it is killed then).
async fn run(cmd: &Path, args: &[&str], env: &[(&str, &str)], path: Option<&std::ffi::OsStr>, limit: Duration) -> Option<(i32, String, String)> {
    run_unset(cmd, args, env, &[], path, limit).await
}
/// On Windows, unwrap npm `.cmd` / `#!/bin/sh` shims directly to their target `.exe` or `node.exe <script>` so probes never go through `cmd.exe` or `sh.exe`.
fn unshim_cmd(cmd: &Path) -> (PathBuf, Vec<String>) {
    if cfg!(windows) {
        if let Some((prog, pre)) = crate::agents::proc::unshim(cmd, &|| crate::agents::proc::find_in(crate::agents::proc::search_dirs(), "node", true)) {
            return (prog, pre);
        }
    }
    (cmd.to_path_buf(), vec![])
}
/// [`run`] with `unset` taken out of the child's environment (used for `agy models` so an SSH-started hub reads a keyring sign-in).
async fn run_unset(cmd: &Path, args: &[&str], env: &[(&str, &str)], unset: &[&str], path: Option<&std::ffi::OsStr>, limit: Duration) -> Option<(i32, String, String)> {
    let (prog, pre) = unshim_cmd(cmd);
    let mut c = proc::tokio_cmd_probe(Kind::Agent, &prog);
    if let Some(p) = path { c.env("PATH", p); }
    for k in unset { c.env_remove(k); }
    c.args(&pre).args(args).envs(env.iter().copied()).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let child = tokio::time::timeout(limit, proc::spawn_off_worker(c)).await.ok()?.ok()?;
    let out = tokio::time::timeout(limit, child.wait_with_output()).await.ok()?.ok()?;
    Some((out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned()))
}
/// The CLI's version line. A CLI that was found but whose `--version` fails is still installed (Settings shows why): only a CLI not found is "not installed".
async fn version(cmd: &Path, path: Option<&std::ffi::OsStr>) -> String { version_or_why(cmd, run(cmd, &["--version"], &[], path, Duration::from_secs(10)).await) }
/// version: the first line of a good answer, else the path and why it did not answer (the last line it wrote on stderr, its exit code).
pub fn version_or_why(cmd: &Path, r: Option<(i32, String, String)>) -> String {
    let why = match r {
        Some((0, o, _)) if !version_line(&o).is_empty() => return version_line(&o),
        Some((0, _, e)) => { let l = version_line(&e); if !l.is_empty() { return l } "it printed no version".to_string() } // some CLIs print their version on stderr
        Some((c, _, e)) => { let l = e.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("").chars().take(160).collect::<String>(); if l.is_empty() { format!("exit {c}") } else { format!("exit {c}: {l}") } }
        None => "it did not start or answer in time".to_string(),
    };
    format!("{} (--version failed: {why})", cmd.display())
}
/// A program fed `lines` on stdin, read until a line `done` says is the answer (or its output ends): the lines read.
/// Closes stdin and waits up to `grace` for the child to exit cleanly (draining stdout) before killing it.
async fn ask(cmd: &Path, args: &[&str], lines: &[&str], done: fn(&str) -> bool, path: Option<&std::ffi::OsStr>, limit: Duration, grace: Duration) -> String {
    let (prog, pre) = unshim_cmd(cmd);
    let mut c = proc::tokio_cmd_probe(Kind::Agent, &prog);
    if let Some(p) = path { c.env("PATH", p); }
    c.args(&pre).args(args).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true);
    let Ok(mut child) = proc::spawn_off_worker(c).await else { return String::new() };
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        proc::kill_wait(child, Duration::from_secs(2)).await;
        return String::new();
    };
    let mut out = String::new();
    let mut reader = tokio::io::BufReader::new(stdout);
    let _ = tokio::time::timeout(limit, async {
        for l in lines { if stdin.write_all(format!("{l}\n").as_bytes()).await.is_err() { return } }
        let _ = stdin.flush().await; drop(stdin);
        let mut line = String::new();
        loop {
            line.clear();
            let Ok(n) = reader.read_line(&mut line).await else { break };
            if n == 0 { break }
            let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
            let hit = done(trimmed);
            out.push_str(trimmed);
            out.push('\n');
            if hit { return }
        }
    }).await;
    proc::finish_or_kill_draining(child, reader, grace, Duration::from_secs(2)).await;
    out
}

fn codex_cache_path() -> PathBuf {
    std::env::var_os("CODEX_HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(crate::plat::dirs::home_or_empty()).join(".codex")).join("models_cache.json")
}

/// Models.detect: every agent at once; one that is not installed (or blocked: a stand-in folder without it) is None.
pub async fn detect(home: &Path) -> Found {
    let cli = crate::agents::proc::Cli::from_env();
    detect_with(home, &cli).await
}
async fn detect_with(home: &Path, cli: &crate::agents::proc::Cli) -> Found {
    let path = cli.child_path();
    let p_env = path.as_deref();
    let at = |n: &str| cli.resolve(n).ok();
    let claude = async { let p = at("claude")?; let v = version(&p, p_env).await;
        let out = ask(&p, CLAUDE_PROBE, &[r#"{"type":"control_request","request_id":"models","request":{"subtype":"initialize"}}"#],
            |l| l.contains("\"control_response\""), p_env, Duration::from_secs(30), Duration::from_secs(15)).await;
        let api = if cli.test_mode() {
            Value::Null
        } else {
            match super::claude_usage::default_dir() {
                Some(d) => super::claude_usage::api_models(&d, &super::claude_usage::curl_models()).await,
                None => Value::Null,
            }
        };
        Some((v, claude_extend(claude_listed(&out), &api))) };
    let codex = async { let p = at("codex")?; let v = version(&p, p_env).await; Some((v, std::fs::read_to_string(codex_cache_path()).unwrap_or_default())) };
    let grok = async { let p = at("grok")?; let v = version(&p, p_env).await; let o = run(&p, &["models"], &[], p_env, Duration::from_secs(15)).await.filter(|r| r.0 == 0).map_or(String::new(), |r| r.1); Some((v, o)) };
    let muse = async { let p = at("muse")?; let v = version(&p, p_env).await;
        let out = ask(&p, &["serve", "--no-session-log"], &[r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"backplane","version":"1"}}}"#,
            r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#, r#"{"jsonrpc":"2.0","id":2,"method":"model/list","params":{}}"#],
            |l| l.contains("\"id\":2"), p_env, Duration::from_secs(15), Duration::from_secs(2)).await;
        Some((v, muse::catalog(&out))) };
    let oc = async { let p = at("opencode")?; let v = version(&p, p_env).await;
        let mut out = match run(&p, &["models"], &[], p_env, Duration::from_secs(30)).await {
            Some((0, o, _)) => opencode_lines(&o),
            Some((c, o, e)) => format!("{}!exit {c}\t{}\n", opencode_lines(&o), e.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("").replace('\t', "").chars().take(200).collect::<String>()),
            None => "!exit 124\ttimed out\n".to_string(),
        };
        if let Some((_, a, _)) = run(&p, &["auth", "list"], &[], p_env, Duration::from_secs(15)).await { out.push_str(&opencode_auth(&a)); }
        Some((v, out)) };
    let pi = async { let p = at("pi")?; let v = version(&p, p_env).await; let o = run(&p, &["--list-models"], &[("PI_OFFLINE", "1")], p_env, Duration::from_secs(30)).await.map_or(String::new(), |r| r.1); Some((v, pi_rows(&o))) };
    let omp = async { let p = at("omp")?; let v = version(&p, p_env).await; let o = run(&p, &["models", "--json"], &[], p_env, Duration::from_secs(30)).await.map_or(String::new(), |r| r.1); Some((v, omp_list(&o))) };
    let ag = async {
        let root = agy::root(&home.to_string_lossy());
        let mut i = agy::probe_dir(Path::new(&root));
        // no pinned agent: turns run the person's agy CLI (providers/agy_cli.rs), so the picker lists it and the models it offers this sign-in
        if i.have.is_empty() { if let Some(p) = at("agy") {
            let user_home = std::path::PathBuf::from(crate::plat::dirs::home_or_empty());
            let unset = crate::agents::providers::agy_cli::storage_unset_here(&user_home);
            let mut env: Vec<(&str, &str)> = vec![("AGY_CLI_DISABLE_AUTO_UPDATE", "1")];
            if crate::agents::providers::agy_cli::storage_need_ssh_here(&user_home) { env.push(("SSH_CONNECTION", "backplane")); }
            i.cli = version(&p, p_env).await;
            i.cli_models = run_unset(&p, &["models"], &env, &unset, p_env, Duration::from_secs(30)).await.filter(|r| r.0 == 0).map_or(vec![], |r| agy::cli_models(&r.1));
            // the driver maps a thread's model and effort to agy's variant id from this list (kept only when agy listed something)
            if !i.cli_models.is_empty() { let _ = std::fs::create_dir_all(&root); let _ = std::fs::write(agy::bases_path(&home.to_string_lossy()), agy::bases_json(&agy::fold(&i.cli_models))); } } }
        i };
    let (claude, codex, grok, muse, opencode, pi, omp, agy) = tokio::join!(claude, codex, grok, muse, oc, pi, omp, ag);
    Found { claude, codex, grok, muse, opencode, pi, omp, agy }
}

/// One detection: a list that differs from the one in force is cached, pushed to every client and every view is drawn again. Answers whether it changed.
pub async fn refresh(hub: &Arc<Hub>) -> bool {
    super::tools_install::repair_codex_soon(hub);
    let info = info_of(&detect(&hub.cfg.home).await);
    let first_scan = !super::models::probed_here();
    let changed = super::models::set_live(&info);
    // Mark live scan completed only after updating live models so callers never combine probed_here with stale cache data.
    super::models::mark_probed();
    if !changed {
        if first_scan {
            crate::net::peerws::announce_models(&hub.cfg.home, &super::models::info());
            super::provider_notice::publish(hub).await;
            hub.bump_views();
        }
        return false;
    }
    let _ = std::fs::write(hub.cfg.home.join("models.cache.part"), cache_text(&info)).and_then(|_| crate::plat::fs::rename(hub.cfg.home.join("models.cache.part"), hub.cfg.home.join("models.cache")));
    let live_info = super::models::info();
    hub.push_all(&json!({"t":"info","info":{"models":&live_info,"models.all":super::models::all()}}));
    crate::net::peerws::announce_models(&hub.cfg.home, &live_info);
    super::provider_notice::publish(hub).await;
    hub.bump_views();
    // a thread made before its agent was found (onboarding's first thread, on Claude, with only Codex installed) moves to one that is here
    if let Some(h) = hub.rpc_for("agents.fresh") { let _ = h.call(hub, &crate::api::Caller { gen: String::new(), client: 0 }, &json!(0), "agents.fresh", &json!({})).await; }
    true
}

/// A detection now, off the caller's path: after an install, a setup check or a sign-in, so the picker agrees with Settings at once instead of at the next
/// 15-minute round (0.16.0: Codex installed by setup showed "not installed" in the picker while Settings had it connected). Asks made while one runs
/// are folded into one more run after it.
pub fn refresh_soon(hub: &Arc<Hub>) {
    use std::sync::atomic::{AtomicU8, Ordering::SeqCst};
    static STATE: AtomicU8 = AtomicU8::new(0); // 0 idle, 1 running, 2 running and asked again
    if !super::models::live() { return }
    if STATE.fetch_update(SeqCst, SeqCst, |s| Some(if s == 0 { 1 } else { 2 })).unwrap_or(0) != 0 { return }
    let hub = hub.clone();
    tokio::spawn(async move {
        loop {
            let changed = refresh(&hub).await;
            if changed { eprintln!("models: detected again (changed)"); }
            if STATE.fetch_update(SeqCst, SeqCst, |s| Some(if s == 2 { 1 } else { 0 })).unwrap_or(0) != 2 { break }
        }
    });
}

/// At start: the list found last time at once, then a detection (after the window is up) and one every 15 minutes. A copy of a real log with no stand-ins probes nothing.
pub fn start(hub: Arc<Hub>) {
    let cached = std::fs::read_to_string(hub.cfg.home.join("models.cache")).ok().as_deref().and_then(cache_read);
    if let Some(i) = &cached {
        // Warm the picker cache at startup, but keep negative notices/send guards quiet until this process's live scan completes.
        super::models::set_live(i);
    }
    if crate::copy::on() && std::env::var("BACKPLANE_AGENTS").map_or(true, |d| d.is_empty()) { return }
    super::models::set_detects();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        loop { let t = std::time::Instant::now(); let changed = refresh(&hub).await; eprintln!("models: detected in {} ms{}", t.elapsed().as_millis(), if changed { " (changed)" } else { "" }); tokio::time::sleep(EVERY).await; }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    const CLAUDE: &str = r#"{"type":"system"}
{"type":"control_response","response":{"subtype":"success","request_id":"models","response":{"models":[{"value":"default","resolvedModel":"claude-opus-5-5","displayName":"Default (recommended)","description":"Opus 5.5","supportedEffortLevels":["low","medium","high","xhigh","max"]},{"value":"opus","resolvedModel":"claude-opus-5-5","displayName":"Opus 5.5","description":"For complex work","supportedEffortLevels":["low","medium","high","xhigh","max"]},{"value":"claude-fable-5-1","resolvedModel":"claude-fable-5-1","displayName":"Fable 5.1","description":"For your toughest challenges","supportedEffortLevels":["low","high"]},{"value":"haiku","resolvedModel":"claude-haiku-4-5","displayName":"Haiku 4.5","description":"Fastest"}]}}}"#;
    #[test] fn claude_lists_its_models_with_labels_and_efforts_and_falls_back_to_the_aliases() {
        let xs = claude_listed(CLAUDE);
        assert_eq!(claude_models(&xs), ["opus", "claude-fable-5-1", "haiku"], "default is the picker's own first row");
        let a = claude_about("2.1.0 (Claude Code)", &xs);
        assert_eq!(a["labels"]["opus"], "Opus 5.5 · claude-opus-5-5"); assert_eq!(a["labels"]["claude-fable-5-1"], "Fable 5.1 · For your toughest challenges", "a full name gets its description");
        assert_eq!(a["efforts"]["default"], json!(["low","medium","high","xhigh","max"])); assert_eq!(a["efforts"]["haiku"], json!([]), "a model without effort takes none");
        assert_eq!(claude_models(&claude_listed("")), ["fable", "opus", "sonnet", "haiku"], "a CLI that cannot say: the known aliases");
        assert_eq!(claude_about("x", &[])["labels"]["opus"], "Opus 5.5 · claude-opus-5-5");
    }
    #[test] fn a_model_the_api_lists_and_the_cli_lacks_is_added_after_its_family() {
        let xs = claude_listed(CLAUDE);
        let api = json!({"data":[{"id":"claude-fable-5-2","display_name":"Claude Fable 5.2"},{"id":"claude-fable-5-1"},{"id":"claude-fable-5"},{"id":"claude-opus-5-5"},{"id":"claude-opus-4-8"},{"id":"claude-haiku-4-5-20251001"},{"id":"claude-sonnet-5-6","display_name":"Claude Sonnet 5.6"}]});
        let ys = claude_extend(xs.clone(), &api);
        assert_eq!(claude_models(&ys), ["opus", "claude-fable-5-1", "claude-fable-5-2", "haiku"], "sonnet is not in the CLI list: not added");
        let a = claude_about("/x/claude", &ys);
        assert_eq!(a["labels"]["claude-fable-5-2"], "Fable 5.2 · For your toughest challenges"); assert_eq!(a["efforts"]["claude-fable-5-2"], json!(["low","high"]));
        assert_eq!(claude_extend(xs.clone(), &Value::Null), xs, "no API answer: the CLI's list as it is");
        let one = claude_extend(claude_listed(&CLAUDE.replace("\"value\":\"claude-fable-5-1\"", "\"value\":\"claude-fable-5-1[1m]\"")), &api);
        assert_eq!(claude_models(&one), ["opus", "claude-fable-5-1[1m]", "claude-fable-5-2[1m]", "haiku"], "the [1m] of the family's row carries over");
    }
    #[test] fn codex_reads_its_cache_and_hides_what_it_hides() {
        let t = r#"{"models":[{"slug":"gpt-6.1-sol","visibility":"list","display_name":"GPT-6.1-Sol","description":"Latest workhorse","supported_reasoning_levels":[{"effort":"low","description":"Fast"},{"effort":"high","description":"Deep"}]},{"slug":"gpt-6.3-astra","visibility":"list","display_name":"GPT-6.3-Astra","description":"Frontier","supported_reasoning_levels":[{"effort":"low","description":"Fast"},{"effort":"ultra","description":"Maximum reasoning with automatic task delegation"},{"effort":"persistent","description":"Keep working on long-running tasks"}]},{"slug":"gpt-reserve","visibility":"hide","display_name":"R","supported_reasoning_levels":[{"effort":"secret","description":"Hidden"}]}]}"#;
        assert_eq!(codex_models(t), ["gpt-6.1-sol", "gpt-6.3-astra"]); let a = codex_about("codex 1.2", t);
        assert_eq!(a["labels"]["gpt-6.1-sol"], "GPT-6.1-Sol · Latest workhorse"); assert_eq!(a["labels"]["default"], "Codex's configured default");
        assert_eq!(a["efforts"]["gpt-6.1-sol"], json!(["low", "high"]));
        assert_eq!(a["efforts"]["gpt-6.3-astra"], json!(["low", "ultra", "persistent"]));
        assert_eq!(a["efforts"]["default"], json!(["low", "high", "ultra", "persistent"]), "default takes ordered union of listed models only");
        assert_eq!(a["effort_notes"]["gpt-6.3-astra"]["persistent"], "Keep working on long-running tasks");
        assert_eq!(a["effort_notes"]["default"]["ultra"], "Maximum reasoning with automatic task delegation");
        assert!(a["effort_notes"]["default"].get("secret").is_none());
        assert!(codex_models("not json").is_empty());
        assert!(a["speeds"].get("gpt-6.1-sol").is_none(), "a model with no speed tier takes Normal only");
        // the account's catalog: Fast by `additional_speed_tiers`, UltraFast by a `service_tiers` row
        let t = r#"{"models":[{"slug":"gpt-6.1-sol","visibility":"list","service_tiers":[{"id":"priority","name":"Fast"},{"id":"ultrafast","name":"Ultrafast"}],"additional_speed_tiers":["fast"]},{"slug":"gpt-6-luna","visibility":"list","service_tiers":[{"id":"priority","name":"Fast"}],"additional_speed_tiers":["fast"]}]}"#;
        let a = codex_about("codex 1.2", t); assert_eq!(a["speeds"]["gpt-6.1-sol"], json!(["fast", "ultrafast"])); assert_eq!(a["speeds"]["gpt-6-luna"], json!(["fast"]));
    }
    #[test] fn grok_reads_its_bullets() {
        let o = "You are not authenticated.\n\nDefault model: grok-4.6\n\nAvailable models:\n  - grok-4.7\n  * grok-4.6 (default)\n  - grok-4.5\n";
        assert_eq!(grok_models(o), ["grok-4.7", "grok-4.6", "grok-4.5"]); let a = grok_about("1.0", o);
        assert_eq!(a["labels"]["grok-4.6"], "Grok's default model"); assert_eq!(a["labels"]["grok-4.7"], "Grok"); assert_eq!(a["labels"]["default"], "Grok's own default");
    }
    #[test] fn opencode_keeps_model_lines_and_stored_sign_ins() {
        assert_eq!(opencode_lines("opencode/big-pickle\nnot a model\nanthropic/claude-x\n\n"), "opencode/big-pickle\nanthropic/claude-x\n");
        assert_eq!(opencode_auth("OpenAI      oauth      stored\nAnthropic   api   missing\n"), "!auth\tOpenAI\toauth\n");
        let out = format!("{}{}", opencode_lines("opencode/a\n"), opencode_auth("OpenAI  oauth  stored\n")); assert_eq!(opencode::models(&out), ["opencode/a"]);
    }
    #[test] fn pi_and_omp_list_their_models_and_thinking() {
        let rows = pi_rows("provider model context max-out thinking images\nanthropic claude-x 1M 128K yes yes\nopenai small 1M 128K no no\nshort row\n");
        assert_eq!(rows, [("anthropic/claude-x".to_string(), true), ("openai/small".to_string(), false)]);
        let a = pi_about("pi 1.4", &rows); assert_eq!(a["efforts"]["openai/small"], json!([])); assert_eq!(a["efforts"]["anthropic/claude-x"], json!(["off", "minimal", "low", "medium", "high", "xhigh", "max"]));
        let xs = omp_list(r#"{"models":[{"selector":"openai-codex/gpt-5","name":"GPT-5","thinking":["low","high"]},{"selector":"x/y","name":"Y","thinking":null}]}"#);
        let a = omp_about("omp 2", &xs); assert_eq!(a["labels"]["openai-codex/gpt-5"], "GPT-5 · openai-codex/gpt-5"); assert_eq!(a["efforts"]["openai-codex/gpt-5"], json!(["off", "auto", "low", "high"])); assert_eq!(a["efforts"]["default"], json!(["off", "auto", "minimal", "low", "medium", "high", "xhigh", "max"])); assert_eq!(a["efforts"]["x/y"], json!([]));
    }
    #[test] fn the_info_says_what_is_installed_and_the_cache_reads_back() {
        let none = info_of(&Found::default()); let v: Value = serde_json::from_str(&none).unwrap();
        assert_eq!(v["claude"], json!(["fable", "opus", "sonnet", "haiku"])); assert_eq!(v["codex"], json!([])); assert_eq!(v["about"]["codex"]["cli"], ""); assert_eq!(v["about"]["opencode"]["cli"], ""); assert_eq!(v["probed"], true, "the agents were asked: an empty cli is one not installed");
        let f = Found { codex: Some(("codex 1".into(), r#"{"models":[{"slug":"g","visibility":"list"}]}"#.into())), claude: Some(("c 2".into(), claude_listed(CLAUDE))), ..Default::default() };
        let v: Value = serde_json::from_str(&info_of(&f)).unwrap(); assert_eq!(v["codex"], json!(["g"])); assert_eq!(v["about"]["codex"]["cli"], "codex 1"); assert_eq!(v["claude"][0], "opus");
        let i = info_of(&f); assert_eq!(cache_read(&cache_text(&i)).as_deref(), Some(i.as_str())); assert_eq!(cache_read("{}\n"), None); assert_eq!(cache_read(""), None);
    }
    #[cfg(unix)] #[tokio::test] async fn ask_waits_for_graceful_exit_before_killing() {
        use crate::plat::fs::PermissionsExt as _;
        let dir = crate::plat::tmp::dir("probe-grace");
        let prog = dir.join("claude");
        let marker = dir.join("refresh.done");
        let pidf = dir.join("hang.pid");
        let clean = format!("#!/bin/sh\nread line\necho '{{\"type\":\"control_response\",\"response\":{{\"request_id\":\"models\",\"subtype\":\"success\",\"response\":{{\"models\":[{{\"value\":\"opus\"}}]}}}}}}'\nsleep 0.25\nprintf ok > '{}'\n", marker.display());
        std::fs::write(&prog, clean).unwrap();
        std::fs::set_permissions(&prog, std::fs::Permissions::from_mode(0o755)).unwrap();
        let out = ask(&prog, &[], &["{}"], |l| l.contains("\"control_response\""), None, Duration::from_secs(10), Duration::from_secs(5)).await;
        assert_eq!(claude_listed(&out).len(), 1);
        assert!(marker.exists(), "ask should wait for clean exit after stdin closes");

        let hang = format!("#!/bin/sh\necho $$ > '{}'\nread line\necho '{{\"type\":\"control_response\",\"response\":{{\"request_id\":\"models\",\"subtype\":\"success\",\"response\":{{\"models\":[{{\"value\":\"opus\"}}]}}}}}}'\nexec sleep 30\n", pidf.display());
        std::fs::write(&prog, hang).unwrap();
        let t0 = std::time::Instant::now();
        let out = ask(&prog, &[], &["{}"], |l| l.contains("\"control_response\""), None, Duration::from_secs(10), Duration::from_millis(300)).await;
        assert_eq!(claude_listed(&out).len(), 1);
        assert!(t0.elapsed() < Duration::from_secs(5), "hung child killed after grace: {:?}", t0.elapsed());
        let pid: u32 = std::fs::read_to_string(&pidf).unwrap().trim().parse().unwrap();
        let gone = std::time::Instant::now() + Duration::from_secs(5);
        while crate::plat::proc::alive(pid) && std::time::Instant::now() < gone { tokio::time::sleep(Duration::from_millis(20)).await }
        assert!(!crate::plat::proc::alive(pid), "hung child was killed and reaped");

        let timeout_marker = dir.join("timeout-grace.done");
        let slow = format!("#!/bin/sh\ncat >/dev/null\nsleep 0.15\nprintf ok > '{}'\n", timeout_marker.display());
        std::fs::write(&prog, slow).unwrap();
        let out = ask(&prog, &[], &["{}"], |l| l.contains("\"control_response\""), None, Duration::from_millis(200), Duration::from_secs(5)).await;
        assert!(out.is_empty());
        assert!(timeout_marker.exists(), "read timeout still grants grace after stdin closes");
        assert!(CLAUDE_PROBE.contains(&"--strict-mcp-config"), "Claude probe must suppress user MCP servers");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[cfg(unix)] #[tokio::test] async fn detect_passes_strict_mcp_config_to_claude_probe() {
        use crate::plat::fs::PermissionsExt as _;
        let dir = crate::plat::tmp::dir("probe-strict-mcp");
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let argv_file = dir.join("claude.argv");
        let prog = bin.join("claude");
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo '2.1.345 (Claude Code)'; exit 0; fi\nprintf '%s\\n' \"$@\" > '{}'\nread line\necho '{{\"type\":\"control_response\",\"response\":{{\"request_id\":\"models\",\"subtype\":\"success\",\"response\":{{\"models\":[{{\"value\":\"opus\",\"resolvedModel\":\"claude-opus-5-5\",\"displayName\":\"Opus 5.5\"}}]}}}}}}'\n",
            argv_file.display(),
        );
        std::fs::write(&prog, script).unwrap();
        std::fs::set_permissions(&prog, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cli = crate::agents::proc::Cli::standin(&bin);
        let found = detect_with(&dir, &cli).await;
        let (ver, models) = found.claude.expect("claude detected");
        assert_eq!(ver, "2.1.345 (Claude Code)");
        assert_eq!(claude_models(&models), ["opus"]);
        let argv: Vec<String> = std::fs::read_to_string(&argv_file).unwrap().lines().map(str::to_string).collect();
        assert!(argv.iter().any(|a| a == "--strict-mcp-config"), "expected --strict-mcp-config in {argv:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test] fn a_gateways_catalog_is_its_own_list_with_tools_labelled_and_the_clis_efforts() {
        let cli = vec![json!({"value":"default","displayName":"Default"}), json!({"value":"openai/gpt-6","displayName":"GPT-6","supportedEffortLevels":["low","high"]})];
        // OpenRouter's shape: name, supported_parameters (a model without tools is no use to Claude Code)
        let or = json!({"data":[{"id":"openai/gpt-6","name":"OpenAI: GPT-6","supported_parameters":["tools"]},{"id":"x/chat-only","name":"Chat","supported_parameters":["temperature"]},{"id":"z-ai/glm-5","name":"Z.ai: GLM 5"}]});
        assert_eq!(gateway_catalog(&cli, &or), [json!({"id":"openai/gpt-6","label":"OpenAI: GPT-6 \u{b7} openai/gpt-6","efforts":["low","high"]}), json!({"id":"z-ai/glm-5","label":"Z.ai: GLM 5 \u{b7} z-ai/glm-5","efforts":[]})]);
        // the Anthropic API's shape: display_name, no parameters said
        let an = json!({"data":[{"id":"claude-opus-5-5","display_name":"Claude Opus 5.5","type":"model"},{"id":"bad id","display_name":"x"},{"id":""}]});
        assert_eq!(gateway_catalog(&[], &an), [json!({"id":"claude-opus-5-5","label":"Claude Opus 5.5 \u{b7} claude-opus-5-5","efforts":[]})]);
        // a gateway that lists nothing: Claude Code's own rows, never its "default"
        assert_eq!(gateway_catalog(&cli, &Value::Null), [json!({"id":"openai/gpt-6","label":"GPT-6 \u{b7} openai/gpt-6","efforts":["low","high"]})]);
        assert!(gateway_catalog(&[], &json!({"data":[]})).is_empty());
        let many = json!({"data":(0..500).map(|i| json!({"id":format!("v/m{i}")})).collect::<Vec<_>>()});
        assert_eq!(gateway_catalog(&[], &many).len(), GATEWAY_MAX_MODELS, "OpenRouter's hundreds are cut to what a picker and a snapshot can carry");
    }
}
