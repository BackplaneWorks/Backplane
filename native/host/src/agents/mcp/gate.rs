//! The thread's MCP authorization boundary, including provider-native callers.
//! The guest can only submit names and argument objects. It never provides
//! identity, origin, catalog, policy state or counters.
use super::{fail, sv, Agents, Mcp};
use crate::{enterprise::policy, settings::mask};
use serde_json::{json, Value};
use std::sync::Arc;

pub(super) struct Caller<'a> {
    #[cfg_attr(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))), allow(dead_code))]
    pub server: &'a Mcp,
    pub ag: &'a Arc<Agents>,
    pub thread: &'a str,
    pub gen: &'a str,
}

#[derive(Default)]
pub(super) struct Budget {
    pub calls: usize,
    #[cfg_attr(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))), allow(dead_code))]
    pub bytes: usize,
}

pub(super) struct Denial {
    pub body: Value,
    pub code: Option<&'static str>,
}

impl Denial {
    fn new(reason: &str) -> Self {
        Self {
            body: json!({"error":reason}),
            code: None,
        }
    }
}

pub(super) fn local_read(name: &str) -> bool {
    matches!(
        name,
        "files_list" | "files_read" | "thread_list" | "thread_read"
    )
}

// Narrow the argument language before dispatch. No offsets, partial secret
// reads, remote routing, aliases, project overrides or variable-length slices.
fn pilot_args(name: &str, args: &Value) -> bool {
    let Some(obj) = args.as_object() else {
        return false;
    };
    match name {
        "thread_list" => obj.iter().all(|(k, v)| match k.as_str() { "limit" => v.as_u64().is_some_and(|n| (1..=40).contains(&n)), "offset" => v.is_u64(), "query" | "turn" => v.is_string(), "settled" => v.is_boolean(), _ => false }),
        "thread_read" => {
            obj.keys()
                .all(|k| matches!(k.as_str(), "threadId" | "limit"))
                && obj
                    .get("threadId")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty() && !s.contains('~'))
                && obj
                    .get("limit")
                    .is_none_or(|n| n.as_u64().is_some_and(|n| (1..=40).contains(&n)))
        }
        "files_list" | "files_read" => {
            let path = sv(args, "path");
            path.len() <= 4096
                && obj.keys().all(|k| k == "path")
                && obj.get("path").is_none_or(Value::is_string)
                && (name == "files_list" || !path.is_empty())
                && !path.contains(['\\', ':', '\0'])
                && !path.starts_with('/')
                && !path.split('/').any(|s| s.starts_with('.'))
                && !crate::files::ops::read_forbidden(path)
        }
        _ => false,
    }
}

impl Caller<'_> {
    pub fn current(&self) -> bool {
        !self.gen.is_empty() && self.ag.gen_of(self.thread).as_deref() == Some(self.gen)
    }

    pub async fn authorize(
        &self,
        name: &str,
        args: &mut Value,
        catalog: &[Value],
        budget: Option<&mut Budget>,
    ) -> Result<(), Denial> {
        let nested = budget.is_some();
        // 1. Count attempts, including denials, before any dispatch.
        if let Some(b) = budget {
            b.calls += 1;
            if b.calls > 64 {
                return Err(Denial::new("call budget exhausted"));
            }
        }
        // 2. Existing direct clients may finish a few status reads on shutdown.
        // No such exception for scripts, including the outer executor.
        let status = matches!(
            name,
            "account_list"
                | "orchestrator_capabilities"
                | "model_list"
                | "thread_list"
                | "thread_read"
                | "thread_wait"
                | "thread_wait_now"
        );
        let kicad = name == "kicad_code";
        let strict = nested || name == "code_run" || kicad;
        if (strict || !self.gen.is_empty() && !status) && !self.current() {
            return Err(Denial::new(
                "stale process: this agent process is no longer the thread's",
            ));
        }
        // 3. The full thread catalog, never the startup projection.
        if !nested && name == "code_run" && !super::pilot::SUPPORTED {
            return Err(Denial::new(
                "Code Mode sandbox unavailable on this platform",
            ));
        }
        if !catalog.iter().any(|t| sv(t, "name") == name) {
            return Err(Denial::new("unknown tool"));
        }
        // 4/5. No external MCP, remote, parts, prompt, write or recursive route.
        if nested && (!local_read(name) || !pilot_args(name, args)) {
            return Err(Denial::new("not a local pilot read"));
        }
        let ag = self.ag;
        let is_running = !strict || ag.world().await.running(self.thread);
        if strict
            && (!is_running
                || if kicad {
                    !super::kicad_code::enabled(ag).await
                } else {
                    !super::pilot::enabled(ag).await
                })
        {
            return Err(Denial::new("Code Mode is disabled or the turn ended"));
        }
        // Codex exec has no interactive approval transport. Enforce its
        // read-only mode here too, including native composition requests.
        let codex_read_only = {
            let w = ag.world().await;
            w.threads
                .get(self.thread)
                .is_some_and(|t| t.provider == "codex" && t.runtime == "approval-required")
        };
        if codex_read_only
            && !local_read(name)
            && !catalog
                .iter()
                .any(|t| sv(t, "name") == name && t["annotations"]["readOnlyHint"] == true)
        {
            return Err(Denial::new("this tool needs approval"));
        }
        let rule = if name == "permission_prompt" {
            sv(args, "tool_name")
        } else {
            name
        };
        let why = ag.rule_refusal(self.thread, rule).await;
        if !why.is_empty() {
            return Err(Denial {
                body: json!(why),
                code: None,
            });
        }
        // A coordinator's chat stays free (bots/own.rs): long work is refused with the one launch that does it. `rule`: the tool a
        // permission prompt asks for, so an agent program's own shell or web tool does not pass through the prompt.
        if let Some(body) = ag.coordinator_refusal(self.thread, rule).await {
            return Err(Denial { body, code: None });
        }
        // 6. Re-read policy on every call, even within one evaluation.
        let home = &ag.hub.cfg.home;
        let check = if name == "permission_prompt" {
            policy::check_permission_prompt(home, rule, &args["input"])
        } else {
            policy::check_tool(home, name, args)
        };
        if let Err(d) = check {
            return Err(Denial {
                body: json!({"error": d.message}),
                code: Some(d.code),
            });
        }
        // 7. Redact both directions at the worker boundary. Never redirect
        // access to a different path or thread because masking changed a key.
        if strict {
            let original = args.clone();
            mask::json(args);
            if original != *args {
                return Err(Denial::new("redacted argument"));
            }
        }
        if name != "permission_prompt" {
            if let Some(m) = ag.mailroom() {
                if let Some((_, body)) = m.gate(self.thread, name, args).await {
                    return Err(Denial { body, code: None });
                }
            }
        }
        if strict && !self.current() {
            return Err(Denial::new("stale process"));
        }
        Ok(())
    }

    // The entire read dispatcher, shared with ordinary calls. No fallthrough
    // from this function into the mutating or forwarding dispatchers.
    pub async fn read(&self, name: &str, args: &Value) -> (bool, Value) {
        match name {
            "thread_list" => self.ag.tool_list(self.thread, args).await,
            "thread_read" => self.ag.tool_read(self.thread, args).await,
            "files_list" | "files_read" => {
                let tools = self.ag.tool_sets();
                let Some(files) = tools.iter().find(|s| s.owns(name)) else {
                    return fail("unknown tool");
                };
                files.call(self.thread, name, args).await
            }
            _ => fail("unknown tool"),
        }
    }

    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
    pub async fn nested(
        &self,
        name: &str,
        mut args: Value,
        budget: &mut Budget,
    ) -> Result<Value, &'static str> {
        let (catalog, _, _) = self.server.catalog(self.ag, self.thread, crate::files::reach::SOON).await;
        if let Err(d) = self
            .authorize(name, &mut args, &catalog, Some(budget))
            .await
        {
            return Err(if d.body["error"] == "unknown tool" {
                "unknown tool"
            } else {
                "call refused"
            });
        }
        if name == "files_read" {
            args["max"] = json!(65537);
        }
        let (ok, mut body) = self.read(name, &args).await;
        if !ok
            || body["truncated"] == true
            || name == "files_read" && sv(&body, "text").len() > 65536
        {
            return Err("read failed or too large");
        }
        mask::json(&mut body);
        // 8. Only the outer MCP response may take the person's steering mail.
        Ok(body)
    }
}
