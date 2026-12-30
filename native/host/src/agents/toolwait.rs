//! An automatic message for a running turn of Codex or Antigravity waits for the tool call that runs.
//!
//! Both take nothing into a running turn: it is stopped and started again with the message (`Actor::steer_as`), and a tool call that ran is killed, its work lost ("aborted by
//! user"). For the person's own message that is right. A notice of Backplane, or another thread's message, waits until no call is open (`ride.<thread>`, so a restart keeps it)
//! and then goes as before, all that waited in one stop. A result of a Backplane tool takes it along earlier, with no stop at all.
//!
//! What is open comes from the provider's own events. Nothing is remembered past the turn: its end starts the next one with what waits.
use serde_json::Value;
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// How long another thread's message waits: a server or a `tail -f` in the foreground must not hold back "stop, wrong way" for ever. Backplane's own notices have no limit.
pub const THREAD_MAX_MS: u64 = 600_000;
/// What the sender is told.
pub const NOTE: &str = "The agent is running a command, and your message does not stop it: it waits for the end of that command, 10 minutes at most, and then reaches the agent. thread_interrupt stops the turn at once.";
/// Codex 0.179.0 reports a call's end before its result is in the session file: stopped at once, the next process read "aborted by user" in 2 of 4 runs; 50 ms to 1 s later in 0 of 20.
pub const SETTLE: Duration = Duration::from_millis(500);

fn waits(provider: &str) -> bool { matches!(provider, "codex" | "antigravity") }
/// Backplane's own notice (the end of watched work, a task's result, a wake), not another's message.
pub fn own(role: &str, origin: Option<(&str, &str)>) -> bool { role == "system" || origin.is_some_and(|(f, k)| f == "backplane" || matches!(k, "system" | "task" | "wake")) }

#[derive(Default)]
pub struct Tools { open: HashSet<String>, /** since when none is */ over: Option<Instant>, held: Vec<(String, Option<Instant>)> }
impl Tools {
    /// One of the driver's shapes. Codex says `item.started` and `item.completed`; Antigravity's driver says `item.completed` as a call starts and `tool.done` as it ends.
    pub fn see(&mut self, provider: &str, v: &Value) {
        let (ty, it) = (v["type"].as_str().unwrap_or(""), &v["item"]); let id = it["id"].as_str().or(v["id"].as_str()).unwrap_or(""); if id.is_empty() { return }
        let call = !matches!(it["type"].as_str().unwrap_or(""), "" | "todo_list" | "reasoning" | "agent_message" | "error");
        match (provider, ty) {
            ("codex", "item.started") | ("antigravity", "item.completed") if call => { self.open.insert(id.into()); self.over = None; }
            ("codex", "item.completed") | ("antigravity", "tool.done") => if self.open.remove(id) && self.open.is_empty() { self.over = Some(Instant::now()) },
            _ => {}
        }
    }
    /// Whether an automatic message waits now: a call is open, or its result is being saved.
    pub fn holds(&self, provider: &str) -> bool { waits(provider) && (!self.open.is_empty() || self.over.is_some_and(|t| t.elapsed() < SETTLE)) }
    pub fn hold(&mut self, id: &str, limit: Option<Duration>) { self.held.push((id.into(), limit.map(|d| Instant::now() + d))) }
    /// It was not stored: it does not wait.
    pub fn unhold(&mut self, id: &str) { self.held.retain(|h| h.0 != id) }
    pub fn ids(&self) -> String { self.held.iter().map(|h| h.0.as_str()).collect::<Vec<_>>().join(" ") }
    pub fn holding(&self) -> bool { !self.held.is_empty() }
    /// When what waits must go.
    pub fn due(&self) -> Option<Instant> {
        if self.held.is_empty() { return None }
        if self.open.is_empty() { return Some(self.over.map_or_else(Instant::now, |t| t + SETTLE)) }
        self.held.iter().filter_map(|h| h.1).min()
    }
    /// What waited goes now: in a stop, or with a Backplane tool's result.
    pub fn taken(&mut self) { self.held.clear() }
    pub fn clear(&mut self) { *self = Tools::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn item(ty: &str, kind: &str, id: &str) -> Value { json!({"type":ty,"item":{"type":kind,"id":id}}) }
    #[test] fn a_call_is_open_between_the_providers_own_two_events() {
        for (p, a, z) in [("codex", item("item.started", "command_execution", "1"), item("item.completed", "command_execution", "1")), ("antigravity", item("item.completed", "command_execution", "1"), json!({"type":"tool.done","id":"1"}))] {
            let mut t = Tools::default(); assert!(!t.holds(p)); t.see(p, &a); assert!(t.holds(p)); t.hold("m1", None); assert_eq!(t.due(), None, "{p}: a notice has no limit"); t.hold("m2", Some(Duration::from_secs(9))); assert_eq!(t.ids(), "m1 m2");
            let left = t.due().unwrap() - Instant::now(); assert!(left > Duration::from_secs(8), "{p}: the limit counts while the call runs");
            t.see(p, &z); let left = t.due().unwrap().saturating_duration_since(Instant::now()); assert!(left <= SETTLE && left > Duration::ZERO, "{p}: once its result is saved"); t.taken(); assert!(!t.holding() && t.due().is_none());
        }
    }
    #[test] fn two_calls_at_once_must_both_end_and_what_is_no_call_does_not_count() {
        let mut t = Tools::default(); for id in ["1", "2"] { t.see("codex", &item("item.started", "mcp_tool_call", id)) } t.hold("m", None); t.see("codex", &item("item.completed", "mcp_tool_call", "1")); assert!(t.due().is_none()); t.see("codex", &item("item.completed", "mcp_tool_call", "2")); assert!(t.due().is_some());
        let mut t = Tools::default(); for k in ["todo_list", "reasoning", "agent_message", "error"] { t.see("codex", &item("item.started", k, "9")) } t.see("codex", &item("item.completed", "command_execution", "never started")); assert!(!t.holds("codex"));
    }
    /// Claude reads a message in place (arrive.rs); the others stop and start again at once, as before.
    #[test] fn no_other_provider_holds_a_message_back() {
        for p in ["claude", "grok", "muse", "opencode", "pi", "omp", "deepseek"] { let mut t = Tools::default(); for ty in ["item.started", "item.completed"] { t.see(p, &item(ty, "command_execution", "1")) } assert!(!t.holds(p), "{p}") }
    }
    #[test] fn backplanes_own_notices_have_no_limit() {
        assert!(own("system", None) && own("system", Some(("backplane", "system"))) && own("user", Some(("t2", "wake"))) && own("system", Some(("t2", "task"))));
        for k in ["thread", "launch", "bot", "mail"] { assert!(!own("user", Some(("t2", k))), "{k}") }
    }
}
