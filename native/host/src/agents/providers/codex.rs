//! Codex: the reference driver. `codex exec --json` takes nothing of variable size on its command line, on any OS: instructions and MCP
//! config go in a private per-turn profile file (`$CODEX_HOME/bp-<unique>.config.toml`, removed when the turn ends) and the prompt/handoff
//! goes over stdin (`-`). On Windows, CreateProcessW caps the whole command line at 32,767 characters (os error 206); on Linux one argument
//! may be at most 128 KiB (MAX_ARG_STRLEN) and all of them with the environment about 2 MiB, past which execve fails with E2BIG
//! ("Argument list too long", os error 7), as a Bub turn with its memory and project index did when its instructions were an argument.
use super::{codex_tier as tier, Driver, Made, Reaction, TurnIn};
use serde_json::Value;
use crate::agents::{codex as c, proc};

/// `tier`: how this turn gets its speed (codex_tier.rs); `forks`: the conversation it forks for it, until the new one has said its id
pub struct CodexDriver { profile: Option<String>, profile_file: Option<proc::RunFile>, tier: tier::Plan, forks: String }
impl CodexDriver {
    pub fn new() -> Self { Self { profile: None, profile_file: None, tier: Default::default(), forks: String::new() } }
    fn extra(a: &TurnIn) -> Vec<String> { [a.mcp.codex_args.clone(), crate::mcpx::gen::codex_approve(&a.mcp.ids, &a.runtime), if a.no_store { vec!["-c".into(), "mcp_oauth_credentials_store=\"file\"".into()] } else { vec![] }].concat() }
    fn args_in<'a>(a: &'a TurnIn, extra: &'a [String]) -> c::ArgsIn<'a> {
        c::ArgsIn { model: &a.model, session: &a.session, fork: false, runtime: &a.runtime, effort: &a.effort, think: a.think, images: &a.images, mcp_url: &a.mcp_url, pcbparts: &a.pcbparts_url, prompt: &a.prompt, extra, denied: a.denied }
    }
}
impl Default for CodexDriver { fn default() -> Self { Self::new() } }
impl Driver for CodexDriver {
    fn prepare(&mut self, a: &TurnIn) -> Result<(), String> {
        let mut extra = Self::extra(a);
        let dir = if !a.codex_home.is_empty() { std::path::PathBuf::from(&a.codex_home) } else { proc::run_dir(std::path::Path::new(&a.home)) };
        extra.extend(crate::mcpx::gen::codex_tool_limits(&a.mcp.codex_from, &dir));
        if a.mcp.coordinates { extra = crate::mcpx::gen::codex_coordinates(extra, &dir); }
        let toml = c::profile_toml(&Self::args_in(a, &extra));
        let name = format!("bp-{}", proc::unique());
        let file = proc::RunFile::private_in(&dir, &format!("{name}.config.toml"), &toml).map_err(|e| format!("could not write Codex profile config: {e}"))?;
        self.tier = tier::plan(&a.session, &a.speed_args, &dir);
        self.forks = if self.tier.fork { a.session.clone() } else { String::new() };
        self.profile = Some(name);
        self.profile_file = Some(file);
        Ok(())
    }
    /// `prepare` names the profile; without it (never in a turn: the actor fails one whose `prepare` failed) the profile flag is left out,
    /// and still nothing of variable size goes on the command line
    fn argv(&self, a: &TurnIn) -> Vec<String> {
        let extra = Self::extra(a);
        let mut v = c::args_with_profile(&c::ArgsIn { fork: self.tier.fork, ..Self::args_in(a, &extra) }, self.profile.as_deref().unwrap_or(""));
        let at = v.len() - 1; v.splice(at..at, self.tier.args.iter().cloned()); v // ahead of the `-`
    }
    /// a remote server's secret headers (mcpx gen::codex: env_http_headers)
    fn env(&self, a: &TurnIn) -> Vec<(String, String)> { [a.mcp.codex_env.clone(), c::bearer_env(&a.mcp_url)].concat() }
    /// the prompt over stdin (`-`); never empty, as `codex exec -` refuses "No prompt provided via stdin"
    fn start(&mut self, a: &TurnIn) -> Vec<String> { vec![if a.text.is_empty() { " ".into() } else { a.text.clone() }] }
    fn on_line(&mut self, line: &Value) -> Reaction {
        if !line.is_object() { return Reaction::default() }
        let mut line = line.clone();
        if line["type"] == "thread.started" {
            // (agents/codex.rs: where this turn's running totals go on from)
            if !self.tier.totals.is_empty() { line["totals"] = Value::String(std::mem::take(&mut self.tier.totals)); }
            if !self.forks.is_empty() { tier::made(line["thread_id"].as_str().unwrap_or(""), &self.tier.tier); line["forked_from"] = Value::String(std::mem::take(&mut self.forks)); }
        }
        Reaction { send: vec![], shapes: vec![line] }
    }
    fn closes_stdin(&self) -> bool { true }
    fn speaks_first(&self) -> bool { true }
    fn take_files(&mut self) -> Vec<proc::RunFile> { self.profile_file.take().into_iter().collect() }
}
pub fn driver(provider: &str) -> Option<Made> { if provider == "codex" { Some(Made { cli: "codex", driver: Box::new(CodexDriver::new()) }) } else { None } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn only_a_second_start_is_told_not_to_ask_the_password_store() {
        let has = |no_store| CodexDriver::extra(&TurnIn { no_store, ..Default::default() }).join(" ").contains("mcp_oauth_credentials_store=\"file\""); assert!(has(true) && !has(false));
    }
    #[test] fn a_listed_servers_tool_has_an_hour_unless_the_person_set_a_limit() {
        let d = crate::plat::tmp::dir("cx-tool-limit"); let (home, other) = (d.join("codex"), d.join("other.toml")); std::fs::create_dir_all(&home).unwrap();
        let from: Vec<[String; 3]> = [("fetch", "Fetch", ""), ("quick", "quick", ""), ("long", "long", ""), ("my-box", "My Box", ""), ("moved", "Moved", &format!("import:{}", other.display()))].iter().map(|(i, n, s)| [i.to_string(), n.to_string(), s.to_string()]).collect();
        let limits = || {
            let a = TurnIn { codex_home: home.to_string_lossy().into(), mcp: crate::mcpx::svc::Launch { codex_from: from.clone(), ..Default::default() }, ..Default::default() };
            let mut dr = CodexDriver::new(); dr.prepare(&a).unwrap();
            let v = crate::mcpx::toml::parse(&std::fs::read_to_string(home.join(format!("{}.config.toml", dr.profile.as_ref().unwrap()))).unwrap()).unwrap();
            from.iter().map(|[id, ..]| v["mcp_servers"][id]["tool_timeout_sec"].clone()).collect::<Vec<Value>>()
        };
        assert_eq!(limits(), vec![serde_json::json!(3600); 5], "no config of the person's at all");
        std::fs::write(home.join("config.toml"), "[mcp_servers.fetch]\ncommand = \"x\"\n[mcp_servers.quick]\ncommand = \"x\"\ntool_timeout_sec = 30\n[mcp_servers.long]\ncommand = \"x\"\ntool_timeout_sec = 7200.5\n[mcp_servers.\"My Box\"]\ncommand = \"x\"\ntool_timeout_sec = 45\n").unwrap();
        std::fs::write(&other, "[mcp_servers.Moved]\ncommand = \"x\"\ntool_timeout_sec = 20\n").unwrap();
        assert_eq!(limits(), [serde_json::json!(3600), serde_json::json!(30), serde_json::json!(7200.5), serde_json::json!(45), serde_json::json!(20)], "theirs stays, also when smaller");
        std::fs::write(home.join("config.toml"), "what is this\n").unwrap();
        assert_eq!(limits(), vec![Value::Null; 5], "a config that cannot be read may hold a limit: none is set over it");
    }
    #[test] fn a_codex_exit_keeps_its_scrubbed_stderr_and_gains_the_windows_hints() {
        // the driver has no exit words of its own: the exit row is rules::exit_why_stderr (agents/mod.rs `gone`), then codex::enrich_error
        assert!(CodexDriver::new().exit_why(1).is_none());
        let msg = crate::agents::rules::exit_why_stderr(1, "Error: config profile `bp-9-0` not found token=SECRET123");
        assert!(msg.contains("agent exited with code 1") && msg.contains("bp-9-0") && !msg.contains("SECRET123"), "{msg}");
        let enriched = c::enrich_error(msg, "auto", true);
        assert!(enriched.contains("v0.167+"), "{enriched}");
        let e206 = c::enrich_error(crate::agents::rules::exit_why_stderr(1, "The filename or extension is too long. (os error 206)"), "auto", true);
        assert!(e206.contains("os error 206") && e206.contains("Full access"), "{e206}");
    }
}
