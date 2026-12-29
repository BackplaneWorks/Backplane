//! Codex: the reference driver. `codex exec --json` takes nothing of variable size on its command line, on any OS: instructions and MCP
//! config go in a private per-turn profile file (`$CODEX_HOME/bp-<unique>.config.toml`, removed when the turn ends) and the prompt/handoff
//! goes over stdin (`-`). On Windows, CreateProcessW caps the whole command line at 32,767 characters (os error 206); on Linux one argument
//! may be at most 128 KiB (MAX_ARG_STRLEN) and all of them with the environment about 2 MiB, past which execve fails with E2BIG
//! ("Argument list too long", os error 7), as a Bub turn with its memory and project index did when its instructions were an argument.
use super::{Driver, Made, Reaction, TurnIn};
use serde_json::Value;
use crate::agents::{codex as c, proc};

pub struct CodexDriver { profile: Option<String>, profile_file: Option<proc::RunFile> }
impl CodexDriver {
    pub fn new() -> Self { Self { profile: None, profile_file: None } }
    fn extra(a: &TurnIn) -> Vec<String> { [a.mcp.codex_args.clone(), crate::mcpx::gen::codex_approve(&a.mcp.ids, &a.runtime), a.speed_args.clone(), if a.no_store { vec!["-c".into(), "mcp_oauth_credentials_store=\"file\"".into()] } else { vec![] }].concat() }
    fn args_in<'a>(a: &'a TurnIn, extra: &'a [String]) -> c::ArgsIn<'a> {
        c::ArgsIn { model: &a.model, session: &a.session, runtime: &a.runtime, effort: &a.effort, think: a.think, images: &a.images, mcp_url: &a.mcp_url, pcbparts: &a.pcbparts_url, prompt: &a.prompt, extra }
    }
}
impl Default for CodexDriver { fn default() -> Self { Self::new() } }
impl Driver for CodexDriver {
    fn prepare(&mut self, a: &TurnIn) -> Result<(), String> {
        let extra = Self::extra(a);
        let toml = c::profile_toml(&Self::args_in(a, &extra));
        let dir = if !a.codex_home.is_empty() { std::path::PathBuf::from(&a.codex_home) } else { proc::run_dir(std::path::Path::new(&a.home)) };
        let name = format!("bp-{}", proc::unique());
        let file = proc::RunFile::private_in(&dir, &format!("{name}.config.toml"), &toml).map_err(|e| format!("could not write Codex profile config: {e}"))?;
        self.profile = Some(name);
        self.profile_file = Some(file);
        Ok(())
    }
    /// `prepare` names the profile; without it (never in a turn: the actor fails one whose `prepare` failed) the profile flag is left out,
    /// and still nothing of variable size goes on the command line
    fn argv(&self, a: &TurnIn) -> Vec<String> {
        let extra = Self::extra(a);
        c::args_with_profile(&Self::args_in(a, &extra), self.profile.as_deref().unwrap_or(""))
    }
    /// a remote server's secret headers (mcpx gen::codex: env_http_headers)
    fn env(&self, a: &TurnIn) -> Vec<(String, String)> { [a.mcp.codex_env.clone(), c::bearer_env(&a.mcp_url)].concat() }
    /// the prompt over stdin (`-`); never empty, as `codex exec -` refuses "No prompt provided via stdin"
    fn start(&mut self, a: &TurnIn) -> Vec<String> { vec![if a.text.is_empty() { " ".into() } else { a.text.clone() }] }
    fn on_line(&mut self, line: &Value) -> Reaction { if line.is_object() { Reaction { send: vec![], shapes: vec![line.clone()] } } else { Reaction::default() } }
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
