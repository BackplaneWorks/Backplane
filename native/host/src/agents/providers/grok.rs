//! Grok (`grok agent stdio`, ACP): server's Grok.args/Grok.perm/Grok.asks/Grok.go and MS.Proto's PAcp (see acp.rs for the protocol).
//! One process per turn: initialize, session/new or session/load, session/prompt; the turn's end ends the process (the actor does).
//! Stop is `AgentStop` alone (law interrupt_grok_stops): no session/cancel is written.
use super::acp::{self, Acp, AcpTurn};
use super::{Driver, Made, Reaction, TurnIn};
use serde_json::Value;

/// Effort.args for grok: `--reasoning-effort <e>` for low, medium, high; none for the default.
pub fn effort_args(e: &str) -> Vec<String> { if ["low", "medium", "high"].contains(&e) { vec!["--reasoning-effort".into(), e.into()] } else { vec![] } }
/// Grok.perm
pub fn perm(runtime: &str) -> Vec<String> {
    let v: &[&str] = match runtime { "approval-required" => &["--permission-mode", "default", "agent"], "auto-accept-edits" => &["--permission-mode", "acceptEdits", "agent"], "auto" => &["--permission-mode", "auto", "agent"], _ => &["agent", "--always-approve"] };
    v.iter().map(|x| x.to_string()).collect()
}
/// Grok.args: the permission mode, the model (when named), the effort, `stdio`.
pub fn args(runtime: &str, model: &str, effort: &str) -> Vec<String> {
    let mut v = perm(runtime); if !model.is_empty() { v.push("-m".into()); v.push(model.into()) } v.extend(effort_args(effort)); v.push("stdio".into()); v
}
/// What a company's policy takes away, ahead of `agent`: Grok holds a `--deny` rule in every mode, also with `--always-approve`, and in the sessions its agents open.
/// The model's own service runs the web search, where a rule does not reach: `--disable-web-search` takes that tool out (and the page fetch with it).
/// `--disallowed-tools` does nothing for `agent stdio`.
pub fn denied_args(d: &super::Denied) -> Vec<String> {
    let mut v = vec![];
    for (no, rule) in [(d.shell, "Bash"), (d.write, "Edit"), (d.search, "WebSearch"), (d.fetch, "WebFetch")] { if no { v.push("--deny".to_string()); v.push(rule.into()) } }
    if d.search { v.push("--disable-web-search".into()) }
    v
}
/// Grok.asks: whether tool requests go to the person (every mode but full access).
pub fn asks(runtime: &str) -> bool { matches!(runtime, "approval-required" | "auto-accept-edits" | "auto") }
/// MS.Proto.gone / install for grok
pub const GONE: &str = "grok exited before the turn ended (is it signed in? run `grok login`)";
pub const INSTALL: &str = "Install Grok Build with `curl -fsSL https://x.ai/cli/install.sh | bash`, then `grok login`.";

pub struct GrokDriver { pub turn: AcpTurn, pub a: Acp }
impl GrokDriver { pub fn new() -> GrokDriver { GrokDriver { turn: AcpTurn::default(), a: Acp::new() } } }
impl Driver for GrokDriver {
    fn prepare(&mut self, a: &TurnIn) -> Result<(), String> {
        if let Some(path) = crate::mcpx::project::ambient_conflict(&a.cwd, "grok", false) {
            return Err(format!("Grok can start project MCP servers outside Backplane’s approval. This runtime cannot safely open {}", path.display()))
        }
        Ok(())
    }
    fn env(&self, _a: &TurnIn) -> Vec<(String, String)> {
        vec![("GROK_MCP_RECURSIVE_CONFIG_WATCH".into(), "false".into())]
    }
    fn argv(&self, a: &TurnIn) -> Vec<String> { [denied_args(&a.denied), args(&a.runtime, &a.model, &a.effort)].concat() }
    fn start(&mut self, a: &TurnIn) -> Vec<String> {
        self.turn = AcpTurn { cwd: a.cwd.clone(), mcp: a.mcp_url.clone(), prompt: a.prompt.clone(), text: a.text.clone(), session: a.session.clone(), ask: asks(&a.runtime), servers: a.mcp.acp.clone(), model: if a.model == "default" { String::new() } else { a.model.clone() } };
        vec![acp::init()]
    }
    fn on_line(&mut self, line: &Value) -> Reaction { let o = acp::line(&mut self.a, &self.turn, line); Reaction { send: o.send, shapes: o.shapes } }
    fn ask_info(&self, r: &Value) -> Option<super::AskInfo> { acp::ask_of(r) }
    fn answer(&mut self, r: &Value, answer: &str) -> Vec<String> { acp::answer_of(r, answer) }
    fn ends_on_turn_end(&self) -> bool { true }
    fn exit_why(&self, _code: i32) -> Option<String> { Some(GONE.into()) } // Proto.gone; the actor adds (exit N | signal N), OOM wording and the stderr tail (Exit.say)
    fn install_hint(&self) -> Option<String> { Some(INSTALL.into()) }
}
pub fn driver(provider: &str) -> Option<Made> { if provider == "grok" { Some(Made { cli: "grok", driver: Box::new(GrokDriver::new()) }) } else { None } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn the_first_line_is_initialize_and_a_turn_through_the_driver_ends() {
        let a = TurnIn { thread: "t".into(), cwd: "/tmp/p".into(), runtime: "full-access".into(), text: "hi".into(), prompt: "R".into(), mcp_url: "http://u".into(), ..Default::default() };
        let mut d = GrokDriver::new(); let st = d.start(&a); assert_eq!(st.len(), 1); assert!(st[0].contains(r#""method":"initialize""#));
        let r = d.on_line(&serde_json::json!({"jsonrpc":"2.0","id":1,"result":{}})); assert!(r.send[0].contains("session/new") && r.send[0].contains(r#""url":"http://u""#));
        d.on_line(&serde_json::json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"S"}})); assert!(!d.a.done);
        let e = d.on_line(&serde_json::json!({"jsonrpc":"2.0","id":3,"result":{}})); assert_eq!(e.shapes.last().unwrap()["type"], "turn.completed"); assert!(d.a.done);
    }
}
