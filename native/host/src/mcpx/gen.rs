//! Each provider's MCP config, from the one list (docs/MCP.md "How agents get them"). Pure: the servers a thread gets, how the hub is reached and
//! the vault's values in, the config out (`codex_tool_limits` alone reads files: the person's own Codex config).
//!
//! A stdio server is always started through the hub's own wrapper (`backplane-hub --mcp-run <id>`, run.rs): it asks the hub for the command and
//! its env with the vault's values put in, hides the tools turned off and reports use and failure. So no secret is on a command line or in a
//! file, and every provider gets the same tool filter. A remote server is given to the provider natively; a secret header reaches it the
//! provider's own way: Claude's `headersHelper` (the wrapper prints the headers), Codex's `env_http_headers` (an env variable of the Codex
//! process, named so Codex keeps it from the shell it runs), and the ACP agents' `headers` (on the agent's stdin, never a command line).
use super::model::{Kv, Server};
use serde_json::{json, Map, Value};
use std::path::Path;

pub const PCBPARTS: &str = "https://pcbparts.dev/mcp";

/// How the hub is reached by what it starts: its own program and this agent process's Backplane MCP URL.
#[derive(Clone, Debug, Default)]
pub struct Ctx { pub exe: String, pub url: String, /** the parts server's address for this process; empty: it is off */ pub parts: String, /** a coordinator's chat (bots/own.rs): every server through the wrapper, which asks the hub before each call, so none is called past the limit of look-ups */ pub coordinates: bool }

pub type Vault<'a> = &'a dyn Fn(&str) -> Option<String>;
/// A header's value with its secret put in; None when the vault does not hold it.
fn private_header(server: &Server, kv: &Kv) -> bool {
    server.id.starts_with("project-") || kv.secret
}

pub fn value(kv: &Kv, vault: Vault) -> Option<String> { if kv.secret { vault(&kv.v).map(|x| format!("{}{x}", kv.pre)) } else { Some(kv.v.clone()) } }

/// The wrapper an agent starts for a stdio server: (command, args, env).
pub fn wrapper(s: &Server, c: &Ctx) -> (String, Vec<String>, Vec<(String, String)>) {
    (c.exe.clone(), vec!["--mcp-run".into(), s.id.clone()], vec![("BACKPLANE_MCP_URL".into(), c.url.clone())])
}
fn obj(kv: &[(String, String)]) -> Value { Value::Object(kv.iter().map(|(k, v)| (k.clone(), json!(v))).collect()) }
/// A word quoted for `sh -c` (Claude runs `headersHelper` through a shell).
pub fn sh_quote(s: &str) -> String { format!("'{}'", s.replace('\'', "'\\''")) }

/// True when a remote server uses Backplane-managed OAuth 2.0 and should run through the hub's `--mcp-run` wrapper
/// for transparent Bearer injection, proactive token refresh, and 401 in-thread sign-in retry.
fn uses_oauth_wrapper(s: &Server) -> bool {
    s.remote() && s.oauth.as_ref().map_or(false, |o| o.enabled)
}
/// Whether the provider connects to `s` itself, with no wrapper between.
fn native(s: &Server, c: &Ctx) -> bool { s.remote() && !uses_oauth_wrapper(s) && !c.coordinates }

/// Claude Code's `--mcp-config` JSON: Backplane's own, pcbparts, then the list.
pub fn claude(servers: &[&Server], c: &Ctx, vault: Vault) -> Value {
    let mut m = Map::new();
    m.insert("backplane".into(), json!({"type":"http","url":c.url}));
    if !c.parts.is_empty() { m.insert("pcbparts".into(), json!({"type":"http","url":c.parts})); }
    for s in servers {
        let v = if native(s, c) {
            let mut o = json!({"type": s.transport, "url": s.url});
            let plain: Vec<(String, String)> = s.headers.iter().filter(|k| !private_header(s, k)).map(|k| (k.k.clone(), k.v.clone())).collect();
            if !plain.is_empty() { o["headers"] = obj(&plain) }
            if s.headers.iter().any(|k| private_header(s, k)) { o["headersHelper"] = json!(format!("{} --mcp-headers {} {} {}", sh_quote(&c.exe), sh_quote(&s.id), sh_quote(&c.url), sh_quote(&s.url))) }
            let _ = vault; o
        } else { let (cmd, args, env) = wrapper(s, c); json!({"type":"stdio","command":cmd,"args":args,"env":obj(&env)}) };
        m.insert(s.id.clone(), v);
    }
    json!({"mcpServers": m})
}
/// The tools Claude is told not to use: a remote server's turned-off tools (a stdio server's are hidden by the wrapper).
pub fn claude_disallowed(servers: &[&Server]) -> Vec<String> { servers.iter().filter(|s| s.remote()).flat_map(|s| s.disabled_tools.iter().map(move |t| format!("mcp__{}__{t}", s.id))).collect() }

fn toml_str(s: &str) -> String { Value::String(s.to_string()).to_string() }
fn toml_arr(xs: &[String]) -> String { format!("[{}]", xs.iter().map(|x| toml_str(x)).collect::<Vec<_>>().join(",")) }
fn toml_tbl(kv: &[(String, String)]) -> String { format!("{{{}}}", kv.iter().map(|(k, v)| format!("{}={}", toml_str(k), toml_str(v))).collect::<Vec<_>>().join(",")) }
/// The env variable a Codex process carries a server's secret header in. "TOKEN" in it keeps it out of the commands Codex runs (its shell
/// environment policy's default excludes).
/// The name Codex's process carries the thread's url in ("TOKEN": kept out of the commands Codex runs); the wrapper reads it (mcpx/run.rs).
pub const CODEX_URL_VAR: &str = "BACKPLANE_MCP_URL_TOKEN";
/// Every variable an agent's process may carry its thread's key in (`?k=` of a hub address, or the key itself): whoever has it can call Backplane's
/// tools as that thread, so a person's own MCP server is started without them (run.rs). A provider's new one belongs here:
/// `every_variable_that_carries_the_threads_key_is_kept_from_a_persons_server` (agents/tests/parts.rs) reads each provider's `env`.
pub const KEY_VARS: &[&str] = &["BACKPLANE_MCP_URL", CODEX_URL_VAR, crate::agents::codex::BEARER_VAR,
    "BACKPLANE_PI_MCP", "BACKPLANE_PI_PCBPARTS", "BACKPLANE_PI_SERVERS", "BACKPLANE_OMP_MCP", "BACKPLANE_OMP_PCBPARTS", "BACKPLANE_OMP_SERVERS"];
pub fn codex_var(id: &str, i: usize) -> String { format!("BACKPLANE_MCP_{}_{i}_TOKEN", id.to_ascii_uppercase().replace('-', "_")) }
/// Codex's `-c` overrides for the list (Backplane's own and pcbparts are set by codex.rs), and the env the Codex process needs for secret headers.
/// A secret the vault does not hold is left out (the server then answers 401, which its card shows).
pub fn codex(servers: &[&Server], c: &Ctx, vault: Vault) -> (Vec<String>, Vec<(String, String)>) {
    let (mut a, mut env) = (vec![], vec![]);
    let mut set = |k: String, v: String| { a.push("-c".to_string()); a.push(format!("{k}={v}")) };
    for s in servers {
        let p = format!("mcp_servers.{}", s.id);
        if native(s, c) {
            set(format!("{p}.url"), toml_str(&s.url));
            let plain: Vec<(String, String)> = s.headers.iter().filter(|k| !private_header(s, k)).map(|k| (k.k.clone(), k.v.clone())).collect();
            if !plain.is_empty() { set(format!("{p}.http_headers"), toml_tbl(&plain)) }
            let mut envh = vec![];
            for (i, h) in s.headers.iter().filter(|k| private_header(s, k)).enumerate() { if let Some(v) = value(h, vault) { let var = codex_var(&s.id, i); envh.push((h.k.clone(), var.clone())); env.push((var, v)) } }
            if !envh.is_empty() { set(format!("{p}.env_http_headers"), toml_tbl(&envh)) }
            if !s.disabled_tools.is_empty() { set(format!("{p}.disabled_tools"), toml_arr(&s.disabled_tools)) }
        } else {
            let (cmd, args, e) = wrapper(s, c);
            set(format!("{p}.command"), toml_str(&cmd)); set(format!("{p}.args"), toml_arr(&args));
            // the wrapper's env holds the thread's key (its url): forwarded from Codex's own env by name, never written into the command line (F-009)
            let (own, secret): (Vec<_>, Vec<_>) = e.into_iter().partition(|(k, _)| k != "BACKPLANE_MCP_URL");
            if !own.is_empty() { set(format!("{p}.env"), toml_tbl(&own)) }
            if let Some((_, u)) = secret.into_iter().next() { set(format!("{p}.env_vars"), toml_arr(&[CODEX_URL_VAR.to_string()])); if !env.iter().any(|(k, _)| k == CODEX_URL_VAR) { env.push((CODEX_URL_VAR.to_string(), u)) } }
        }
        set(format!("{p}.startup_timeout_sec"), "60".into());
    }
    (a, env)
}

/// How long Codex waits for one call to a server of the list. Its own default is 300 s; a server that hangs should not hold a turn for a day either.
const CODEX_TOOL_SECS: u64 = 3600;
/// The person's own `tool_timeout_sec` for a server in a Codex config: None when they set none, Err when the file cannot be read or understood.
fn codex_own_limit(file: &Path, id: &str, name: &str) -> Result<Option<Value>, ()> {
    let text = match std::fs::read_to_string(file) { Ok(t) => t, Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None), Err(_) => return Err(()) };
    let v = super::toml::parse(&text).map_err(|_| ())?;
    let own = v["mcp_servers"].as_object().and_then(|m| m.get(id).or_else(|| m.get(name)).or_else(|| m.iter().find(|(k, _)| super::model::slug(k) == id).map(|(_, t)| t)));
    match own.and_then(|t| t.get("tool_timeout_sec")) { None => Ok(None), Some(n) if n.is_number() => Ok(Some(n.clone())), Some(_) => Err(()) }
}
/// `tool_timeout_sec` for each server of the list (`from`: its id, name and source): the person's own value from Codex's config, or from the Codex config it was
/// imported from, else [`CODEX_TOOL_SECS`]. The turn's profile outranks Codex's config.toml, so their value is written again here. Nothing where a file cannot be understood.
pub fn codex_tool_limits(from: &[[String; 3]], codex_home: &Path) -> Vec<String> {
    from.iter().filter_map(|[id, name, source]| {
        let mut files = vec![codex_home.join("config.toml")];
        if let Some(p) = source.strip_prefix("import:").filter(|p| p.ends_with(".toml")) { files.push(p.into()) }
        let mut own = None;
        for f in &files { if own.is_none() { own = codex_own_limit(f, id, name).ok()? } }
        Some(["-c".to_string(), format!("mcp_servers.{id}.tool_timeout_sec={}", own.unwrap_or(json!(CODEX_TOOL_SECS)))])
    }).flatten().collect()
}

/// `extra` (`-c` overrides) for a coordinator's chat: Codex also starts the servers of the person's own config.toml, which no wrapper counts, so those are
/// off there. One of the list that the person's config names too, as a remote server, is left out with it: Codex refuses a server with a url and a command.
pub fn codex_coordinates(extra: Vec<String>, codex_home: &Path) -> Vec<String> {
    let Some(own) = std::fs::read_to_string(codex_home.join("config.toml")).ok().and_then(|t| super::toml::parse(&t).ok()) else { return extra };
    let ours = |id: &str| { let p = format!("mcp_servers.{id}."); move |kv: &String| kv.starts_with(&p) };
    let (mut out, mut off) = (extra, vec![]);
    for (id, t) in own["mcp_servers"].as_object().into_iter().flatten().filter(|(id, _)| *id != "backplane") {
        if out.iter().any(ours(id)) {
            if t.get("url").is_none() { continue }
            let (mut kept, mut it) = (vec![], out.into_iter());
            while let Some(a) = it.next() { if a == "-c" { let kv = it.next().unwrap_or_default(); if !ours(id)(&kv) { kept.extend([a, kv]) } } else { kept.push(a) } }
            out = kept;
        }
        // a quoted key may hold anything; `=` would end the key where the profile is written (codex.rs profile_toml)
        off.extend(["-c".to_string(), format!("mcp_servers.{}.enabled=false", toml_str(id).replace('=', "\\u003D"))]);
    }
    out.extend(off); out
}

/// Unless the thread asks before acting (approval-required), Codex runs the list's tools without asking (`default_tools_approval_mode = "approve"`): the person added them in Backplane, and a
/// `codex exec` with approvals off otherwise refuses any tool not marked read-only ("MCP tool call requires approval, but approval policy is never").
pub fn codex_approve(ids: &[String], runtime: &str) -> Vec<String> {
    if runtime == "approval-required" { return vec![] } // `codex exec` cannot ask anyone: its approval policy is always never
    ids.iter().flat_map(|id| ["-c".to_string(), format!("mcp_servers.{id}.default_tools_approval_mode=\"approve\"")]).collect()
}

/// The ACP agents' `mcpServers` (session/new): Backplane's own, pcbparts, then the list; headers with their secrets put in (they go on the agent's stdin).
pub fn acp(servers: &[&Server], c: &Ctx, vault: Vault) -> Value {
    let nv = |kv: &[(String, String)]| Value::Array(kv.iter().map(|(k, v)| json!({"name":k,"value":v})).collect());
    let mut out = vec![json!({"type":"http","name":"backplane","url":c.url,"headers":[]})];
    if !c.parts.is_empty() { out.push(json!({"type":"http","name":"pcbparts","url":c.parts,"headers":[]})) }
    for s in servers {
        out.push(if native(s, c) {
            let hs: Vec<(String, String)> = s.headers.iter().filter_map(|h| value(h, vault).map(|v| (h.k.clone(), v))).collect();
            json!({"type": s.transport, "name": s.id, "url": s.url, "headers": nv(&hs)})
        } else { let (cmd, args, env) = wrapper(s, c); json!({"name": s.id, "command": cmd, "args": args, "env": nv(&env)}) });
    }
    Value::Array(out)
}

/// Provider extensions get ACP's normalized servers over the agent's private environment.
pub fn extension_env(acp: &Value, key: &str) -> Option<(String, String)> {
    let entries: Vec<_> = acp.as_array().into_iter().flatten()
        .filter(|s| s["name"].as_str().is_some_and(|n| n.starts_with("project-"))).collect();
    (!entries.is_empty()).then(|| (key.into(), json!(entries).to_string()))
}

/// What the list means for one thread, as a short hash: a long-lived agent (Claude) whose servers changed is started again at its next turn.
pub fn fingerprint(servers: &[&Server], pcbparts: bool) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new(); h.update(if pcbparts { b"p1" } else { b"p0" });
    for s in servers { h.update(serde_json::to_string(s).unwrap_or_default().as_bytes()); h.update(b"\n"); }
    hex::encode(&h.finalize()[..6])
}

#[cfg(test)]
mod tests {
    use super::*;
    fn c() -> Ctx { Ctx { exe: "/opt/bp/backplane-hub".into(), url: "http://127.0.0.1:9/mcp/t.1?k=K".into(), parts: "http://127.0.0.1:9/mcp/t.1/parts?k=K".into(), coordinates: false } }
    fn st() -> Server { Server { id: "fetch".into(), transport: "stdio".into(), command: "uvx".into(), args: vec!["mcp-server-fetch".into()], env: vec![Kv::sec("API_KEY", "mcp-fetch-api_key", "")], enabled: true, disabled_tools: vec!["x".into()], ..Default::default() } }
    fn rem() -> Server { Server { id: "gh".into(), transport: "http".into(), url: "https://api.githubcopilot.com/mcp/".into(), headers: vec![Kv::lit("X-Mode", "ro"), Kv::sec("Authorization", "mcp-gh-pat", "Bearer ")], enabled: true, disabled_tools: vec!["delete_repo".into()], ..Default::default() } }
    fn vault(n: &str) -> Option<String> { (n == "mcp-gh-pat").then(|| "ghp_SECRET".to_string()) }
    #[test] fn claude_gets_the_wrapper_for_stdio_and_a_helper_for_secret_headers() {
        let (a, b) = (st(), rem()); let v = claude(&[&a, &b], &c(), &vault);
        let m = v["mcpServers"].as_object().unwrap(); assert_eq!(m.keys().collect::<Vec<_>>(), ["backplane", "pcbparts", "fetch", "gh"]);
        assert_eq!(v["mcpServers"]["fetch"], json!({"type":"stdio","command":"/opt/bp/backplane-hub","args":["--mcp-run","fetch"],"env":{"BACKPLANE_MCP_URL":"http://127.0.0.1:9/mcp/t.1?k=K"}}));
        assert_eq!(v["mcpServers"]["gh"]["headers"], json!({"X-Mode":"ro"}));
        assert_eq!(v["mcpServers"]["gh"]["headersHelper"], "'/opt/bp/backplane-hub' --mcp-headers 'gh' 'http://127.0.0.1:9/mcp/t.1?k=K' 'https://api.githubcopilot.com/mcp/'");
        assert!(!v.to_string().contains("ghp_SECRET") && !v.to_string().contains("mcp-fetch-api_key"), "no secret and no vault name in Claude's config");
        assert_eq!(claude_disallowed(&[&a, &b]), ["mcp__gh__delete_repo"]);
        let off = claude(&[], &Ctx { parts: String::new(), ..c() }, &vault); assert_eq!(off["mcpServers"].as_object().unwrap().len(), 1);
    }
    #[test] fn a_coordinators_chat_reaches_every_server_through_the_wrapper() {
        let (a, b) = (st(), rem()); let c = Ctx { coordinates: true, parts: String::new(), ..c() };
        let v = claude(&[&a, &b], &c, &vault);
        for id in ["fetch", "gh"] { assert_eq!((v["mcpServers"][id]["command"].as_str(), v["mcpServers"][id]["args"].clone()), (Some("/opt/bp/backplane-hub"), json!(["--mcp-run", id])), "{v}") }
        let (args, env) = codex(&[&a, &b], &c, &vault); let all = args.join(" ");
        assert!(all.contains("mcp_servers.gh.command=") && !all.contains("mcp_servers.gh.url=") && !env.iter().any(|(_, v)| v.contains("ghp_SECRET")), "{all}");
        let acp = acp(&[&a, &b], &c, &vault);
        assert!(acp[2]["command"] == "/opt/bp/backplane-hub" && acp[2].get("url").is_none() && !acp.to_string().contains("ghp_SECRET"), "{acp}");
        // only Backplane's own address is given to be called with nothing between
        assert!(!v.to_string().contains("githubcopilot") && !all.contains("githubcopilot") && !acp.to_string().contains("githubcopilot"));
    }
    #[test] fn a_coordinators_codex_goes_without_the_servers_of_the_persons_own_config() {
        let d = crate::plat::tmp::dir("cx-own-off"); let c = Ctx { coordinates: true, ..c() };
        let given = codex(&[&st(), &rem()], &c, &vault).0;
        assert_eq!(codex_coordinates(given.clone(), &d), given, "no config of their own");
        std::fs::write(d.join("config.toml"), "[mcp_servers.fetch]\ncommand = \"x\"\n[mcp_servers.gh]\nurl = \"https://api.githubcopilot.com/mcp/\"\n[mcp_servers.\"My = Box\"]\nurl = \"https://box.example\"\n[mcp_servers.backplane]\nurl = \"x\"\n").unwrap();
        let text: String = codex_coordinates(given, &d).chunks(2).map(|x| { let (k, v) = x[1].split_once('=').unwrap(); format!("{k} = {v}\n") }).collect();
        let m = crate::mcpx::toml::parse(&text).unwrap_or_else(|e| panic!("{e}: {text}"))["mcp_servers"].clone();
        assert_eq!((m["fetch"]["command"].as_str(), m["fetch"].get("enabled")), (Some("/opt/bp/backplane-hub"), None), "theirs runs through the wrapper");
        assert_eq!((m["gh"].clone(), m["My = Box"].clone(), m.get("backplane")), (json!({"enabled": false}), json!({"enabled": false}), None), "{text}");
    }
    #[test] fn codex_gets_toml_overrides_and_its_secret_in_its_own_env() {
        let (a, b) = (st(), rem()); let (args, env) = codex(&[&a, &b], &c(), &vault);
        let kv: Vec<&String> = args.iter().skip(1).step_by(2).collect();
        assert!(args.iter().step_by(2).all(|x| x == "-c"));
        assert_eq!(kv, [
            "mcp_servers.fetch.command=\"/opt/bp/backplane-hub\"", "mcp_servers.fetch.args=[\"--mcp-run\",\"fetch\"]", "mcp_servers.fetch.env_vars=[\"BACKPLANE_MCP_URL_TOKEN\"]", "mcp_servers.fetch.startup_timeout_sec=60",
            "mcp_servers.gh.url=\"https://api.githubcopilot.com/mcp/\"", "mcp_servers.gh.http_headers={\"X-Mode\"=\"ro\"}", "mcp_servers.gh.env_http_headers={\"Authorization\"=\"BACKPLANE_MCP_GH_0_TOKEN\"}", "mcp_servers.gh.disabled_tools=[\"delete_repo\"]", "mcp_servers.gh.startup_timeout_sec=60"]);
        assert_eq!(env, vec![("BACKPLANE_MCP_URL_TOKEN".to_string(), "http://127.0.0.1:9/mcp/t.1?k=K".to_string()), ("BACKPLANE_MCP_GH_0_TOKEN".to_string(), "Bearer ghp_SECRET".to_string())]);
        assert!(!args.iter().any(|x| x.contains("k=K")), "the thread's key is in no argument (F-009): {args:?}");
        assert!(!args.join(" ").contains("ghp_SECRET"));
        for a in kv { let (_, v) = a.split_once('=').unwrap(); crate::mcpx::toml::parse(&format!("x = {v}\n")).unwrap_or_else(|e| panic!("{v}: {e}")); }
        let (_, env) = codex(&[&rem()], &c(), &|_| None); assert!(env.is_empty(), "a secret the vault lacks is left out");
        assert_eq!(codex_approve(&["gh".into()], ""), ["-c", "mcp_servers.gh.default_tools_approval_mode=\"approve\""]); assert!(codex_approve(&["gh".into()], "approval-required").is_empty());
    }
    #[test] fn project_configs_keep_credentials_out_of_provider_arguments() {
        let mut local = st();
        local.id = "project-test_stdio".into();
        let mut remote = rem();
        remote.id = "project-test_http".into();
        remote.headers.push(Kv::lit("X-Example-Key", "example-sensitive-value"));
        let servers = [&local, &remote];
        let claude_config = claude(&servers, &c(), &vault);
        assert!(claude_config["mcpServers"][&remote.id].get("headers").is_none());
        assert!(!claude_config.to_string().contains("example-sensitive-value"));
        let (argv, env) = codex(&servers, &c(), &vault);
        assert!(!argv.join(" ").contains("example-sensitive-value"));
        assert!(env.iter().any(|(_, v)| v == "example-sensitive-value"));
        let acp = acp(&servers, &c(), &vault);
        assert_eq!(acp[2]["args"], json!(["--mcp-run", local.id]));
        let (_, config) = extension_env(&acp, "BACKPLANE_TEST_SERVERS").unwrap();
        let extension: Value = serde_json::from_str(&config).unwrap();
        assert_eq!(extension.as_array().unwrap().len(), 2);
        assert_eq!(extension[0]["env"][0]["name"], "BACKPLANE_MCP_URL");
        assert_eq!(extension[1]["headers"][2]["value"], "example-sensitive-value");
    }
}
