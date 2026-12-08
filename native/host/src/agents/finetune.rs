//! Opt-in local fine-tune capture (`docs/fine-tune-capture.md`).
//!
//! Writes one append-only `<dir>/episodes/<UTC-date>/ep-<thread>-<seq>.episode.jsonl` bundle per
//! thread session plus `<dir>/index.jsonl`, capturing verbatim user/assistant messages, thinking
//! blocks, raw tool-call arguments, full tool outputs (tail-truncated at 256 KiB), environment
//! deltas (design commits, DRC/ERC checks, design reviews), and review comments.
//!
//! Off by default (`fine-tune.capture` != `"on"`). Nothing goes through the hub event store or
//! `wire_dict.rs`.

use crate::hub::Hub;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

pub const KEY_CAPTURE: &str = "fine-tune.capture";
pub const KEY_REDACT: &str = "fine-tune.capture.redact";
pub const KEY_DIR: &str = "fine-tune.capture.dir";
pub const KEY_AUTO_EXPORT: &str = "fine-tune.capture.auto_build";

/// Generous per-tool-output cap (256 KiB) matching `docs/fine-tune-capture.md`.
pub const MAX_TOOL_OUTPUT_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug)]
pub struct Config {
    pub enabled: bool,
    pub redact: bool,
    pub auto_export: bool,
    pub dir: PathBuf,
}

impl Config {
    pub async fn from_hub(hub: &Hub) -> Self {
        let on = hub.setting(KEY_CAPTURE).await.unwrap_or_default() == "on";
        let redact = hub.setting(KEY_REDACT).await.unwrap_or_default() != "off";
        let auto_export = hub.setting(KEY_AUTO_EXPORT).await.unwrap_or_default() != "off";
        let raw_dir = hub.setting(KEY_DIR).await.unwrap_or_default();
        let dir = if raw_dir.trim().is_empty() {
            hub.cfg.home.join("fine-tune")
        } else {
            PathBuf::from(raw_dir.trim())
        };
        Self { enabled: on, redact, auto_export, dir }
    }
}

pub struct TurnStartInfo<'a> {
    pub thread: &'a str,
    pub agent: &'a str,
    pub model: &'a str,
    pub provider: &'a str,
    pub harness: &'a str,
    pub project: &'a str,
    pub system_prompt: &'a str,
    pub user_text: &'a str,
    pub tools: Option<Vec<Value>>,
    pub at: u64,
}

#[derive(Clone, Debug)]
struct Episode {
    id: String,
    thread: String,
    agent: String,
    model: String,
    project: String,
    path: PathBuf,
    dir: PathBuf,
    turn: u64,
    turn_open: bool,
    last_usage: Option<(u64, u64)>,
    last_outcome: String,
    redact: bool,
    auto_export: bool,
    ended: bool,
}

#[derive(Default)]
pub struct Sink {
    inner: Mutex<SinkInner>,
    export_running: Arc<AtomicBool>,
    export_pending: Arc<AtomicBool>,
}

#[derive(Default)]
struct SinkInner {
    episodes: HashMap<String, Episode>,
    tools: HashMap<String, Vec<Value>>,
}

impl Sink {
    pub fn new() -> Self {
        Self::default()
    }

    /// Cache the normalized tool schema list for `thread` from MCP `tools/list`.
    pub fn set_tools(&self, thread: &str, raw_tools: &[Value]) {
        let normalized: Vec<Value> = raw_tools.iter().filter_map(normalize_tool).collect();
        if let Ok(mut g) = self.inner.lock() {
            g.tools.insert(thread.to_string(), normalized);
        }
    }

    /// Start a new turn on `thread` if capture is enabled. Lazily opens an episode file and writes
    /// `episode.start` on the first captured turn, then writes `turn.start` and `msg` (`role: "user"`).
    pub fn start_turn(&self, cfg: &Config, info: TurnStartInfo<'_>) {
        if !cfg.enabled || info.thread.is_empty() {
            return;
        }
        let Ok(mut g) = self.inner.lock() else { return };
        let cached_tools = g.tools.get(info.thread).cloned();
        let need_new = match g.episodes.get(info.thread) {
            Some(ep) => ep.ended || ep.dir != cfg.dir,
            None => true,
        };
        if need_new {
            let seq = next_episode_seq(&cfg.dir, info.thread);
            let safe = sanitize_id(info.thread);
            let ep_id = format!("ep-{safe}-{seq}");
            let day = utc_date(info.at);
            let ep_dir = cfg.dir.join("episodes").join(&day);
            let ep_path = ep_dir.join(format!("{ep_id}.episode.jsonl"));
            let tools = info
                .tools
                .as_ref()
                .map(|ts| ts.iter().filter_map(normalize_tool).collect::<Vec<_>>())
                .or(cached_tools)
                .unwrap_or_default();
            let start_rec = json!({
                "$": "episode.start",
                "at": utc_rfc3339(info.at),
                "episode": ep_id,
                "thread": info.thread,
                "agent": info.agent,
                "model": info.model,
                "provider": provider_vendor(info.provider),
                "harness": info.harness,
                "project": info.project,
                "system_prompt": info.system_prompt,
                "tools": tools,
            });
            if append_record(&ep_path, start_rec, cfg.redact).is_err() {
                return;
            }
            let _ = append_index(
                &cfg.dir,
                &json!({
                    "episode": ep_id,
                    "thread": info.thread,
                    "project": info.project,
                    "agent": info.agent,
                    "model": info.model,
                    "outcome": "running",
                    "path": format!("episodes/{day}/{ep_id}.episode.jsonl"),
                    "at": utc_rfc3339(info.at),
                }),
            );
            g.episodes.insert(
                info.thread.to_string(),
                Episode {
                    id: ep_id,
                    thread: info.thread.to_string(),
                    agent: info.agent.to_string(),
                    model: info.model.to_string(),
                    project: info.project.to_string(),
                    path: ep_path,
                    dir: cfg.dir.clone(),
                    turn: 0,
                    turn_open: false,
                    last_usage: None,
                    last_outcome: String::new(),
                    redact: cfg.redact,
                    auto_export: cfg.auto_export,
                    ended: false,
                },
            );
        }

        if let Some(ep) = g.episodes.get_mut(info.thread) {
            ep.redact = cfg.redact;
            ep.auto_export = cfg.auto_export;
            ep.turn += 1;
            ep.turn_open = true;
            ep.last_usage = None;
            let turn = ep.turn;
            let at = utc_rfc3339(info.at);
            let _ = append_record(
                &ep.path,
                json!({ "$": "turn.start", "at": at, "turn": turn }),
                ep.redact,
            );
            let _ = append_record(
                &ep.path,
                json!({
                    "$": "msg",
                    "at": at,
                    "turn": turn,
                    "role": "user",
                    "text": info.user_text,
                }),
                ep.redact,
            );
        }
    }

    /// Capture verbatim blocks from a Claude Code `stream-json` line (`agents/lines.rs` funnel).
    pub fn on_claude_line(&self, cfg: &Config, thread: &str, v: &Value, at: u64) {
        if !cfg.enabled || thread.is_empty() {
            return;
        }
        // Only capture main-agent lines here (subagent inner lines carry parent_tool_use_id).
        if !v.get("parent_tool_use_id").and_then(Value::as_str).unwrap_or("").is_empty() {
            return;
        }
        let Ok(mut g) = self.inner.lock() else { return };
        let Some(ep) = g.episodes.get_mut(thread) else { return };
        if ep.ended || ep.turn == 0 {
            return;
        }
        ep.redact = cfg.redact;
        let turn = ep.turn;
        let ts = utc_rfc3339(at);

        match v.get("type").and_then(Value::as_str).unwrap_or("") {
            "assistant" => {
                let Some(bs) = v
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_array)
                else {
                    return;
                };
                for b in bs {
                    match b.get("type").and_then(Value::as_str).unwrap_or("") {
                        "thinking" => {
                            let text = b.get("thinking").and_then(Value::as_str).unwrap_or("");
                            if !text.trim().is_empty() {
                                let _ = append_record(
                                    &ep.path,
                                    json!({
                                        "$": "thinking",
                                        "at": ts,
                                        "turn": turn,
                                        "final": false,
                                        "text": text,
                                    }),
                                    ep.redact,
                                );
                            }
                        }
                        "text" => {
                            let text = b.get("text").and_then(Value::as_str).unwrap_or("");
                            if !text.is_empty() {
                                let _ = append_record(
                                    &ep.path,
                                    json!({
                                        "$": "msg",
                                        "at": ts,
                                        "turn": turn,
                                        "role": "assistant",
                                        "text": text,
                                    }),
                                    ep.redact,
                                );
                            }
                        }
                        "tool_use" => {
                            let call_id = b.get("id").and_then(Value::as_str).unwrap_or("");
                            let name = b.get("name").and_then(Value::as_str).unwrap_or("tool");
                            let args = b.get("input").cloned().unwrap_or_else(|| json!({}));
                            let _ = append_record(
                                &ep.path,
                                json!({
                                    "$": "tool.call",
                                    "at": ts,
                                    "turn": turn,
                                    "call_id": call_id,
                                    "name": name,
                                    "args": args,
                                }),
                                ep.redact,
                            );
                        }
                        _ => {}
                    }
                }
            }
            "user" => {
                let Some(bs) = v
                    .get("message")
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_array)
                else {
                    return;
                };
                for b in bs {
                    if b.get("type").and_then(Value::as_str) != Some("tool_result") {
                        continue;
                    }
                    let call_id = b.get("tool_use_id").and_then(Value::as_str).unwrap_or("");
                    if call_id.is_empty() {
                        continue;
                    }
                    let is_err = b.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                    let raw_out = extract_content_text(b.get("content").unwrap_or(&Value::Null));
                    let (output, truncated) = tail_truncate(&raw_out, MAX_TOOL_OUTPUT_BYTES);
                    let _ = append_record(
                        &ep.path,
                        json!({
                            "$": "tool.result",
                            "at": ts,
                            "turn": turn,
                            "call_id": call_id,
                            "ok": !is_err,
                            "output": output,
                            "truncated": truncated,
                        }),
                        ep.redact,
                    );
                }
            }
            "result" => {
                if let Some(u) = v.get("usage") {
                    let inp = u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0)
                        + u.get("cache_read_input_tokens").and_then(Value::as_u64).unwrap_or(0)
                        + u.get("cache_creation_input_tokens").and_then(Value::as_u64).unwrap_or(0);
                    let out = u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
                    ep.last_usage = Some((inp, out));
                }
            }
            _ => {}
        }
    }

    /// Capture verbatim records from a Codex-shaped line (`agents/codex.rs` funnel — covers Codex,
    /// Grok, Muse, OpenCode, Antigravity, Pi, Oh My Pi, and OpenAI-compatible providers).
    pub fn on_codex_line(&self, cfg: &Config, thread: &str, v: &Value, at: u64) {
        if !cfg.enabled || thread.is_empty() {
            return;
        }
        let Ok(mut g) = self.inner.lock() else { return };
        let Some(ep) = g.episodes.get_mut(thread) else { return };
        if ep.ended || ep.turn == 0 {
            return;
        }
        ep.redact = cfg.redact;
        let turn = ep.turn;
        let ts = utc_rfc3339(at);

        match v.get("type").and_then(Value::as_str).unwrap_or("") {
            "item.completed" => {
                let Some(it) = v.get("item") else { return };
                let id = it.get("id").and_then(Value::as_str).unwrap_or("");
                match it.get("type").and_then(Value::as_str).unwrap_or("") {
                    "agent_message" => {
                        let text = it.get("text").and_then(Value::as_str).unwrap_or("");
                        if !text.is_empty() {
                            let _ = append_record(
                                &ep.path,
                                json!({
                                    "$": "msg",
                                    "at": ts,
                                    "turn": turn,
                                    "role": "assistant",
                                    "text": text,
                                }),
                                ep.redact,
                            );
                        }
                    }
                    "reasoning" => {
                        let text = it.get("text").and_then(Value::as_str).unwrap_or("");
                        if !text.trim().is_empty() {
                            let _ = append_record(
                                &ep.path,
                                json!({
                                    "$": "thinking",
                                    "at": ts,
                                    "turn": turn,
                                    "final": true,
                                    "text": text,
                                }),
                                ep.redact,
                            );
                        }
                    }
                    "command_execution" => {
                        let call_id = if id.is_empty() {
                            format!("cmd-{turn}-{at}")
                        } else {
                            id.to_string()
                        };
                        let cmd = it.get("command").and_then(Value::as_str).unwrap_or("");
                        let _ = append_record(
                            &ep.path,
                            json!({
                                "$": "tool.call",
                                "at": ts,
                                "turn": turn,
                                "call_id": call_id,
                                "name": "shell",
                                "args": { "command": cmd },
                            }),
                            ep.redact,
                        );
                        let raw_out = it
                            .get("aggregated_output")
                            .or_else(|| it.get("output"))
                            .map(extract_content_text)
                            .unwrap_or_default();
                        let exit_ok = it
                            .get("exit_code")
                            .and_then(Value::as_i64)
                            .map(|c| c == 0)
                            .unwrap_or_else(|| it.get("status").and_then(Value::as_str) != Some("failed"));
                        let (output, truncated) = tail_truncate(&raw_out, MAX_TOOL_OUTPUT_BYTES);
                        let _ = append_record(
                            &ep.path,
                            json!({
                                "$": "tool.result",
                                "at": ts,
                                "turn": turn,
                                "call_id": call_id,
                                "ok": exit_ok,
                                "output": output,
                                "truncated": truncated,
                            }),
                            ep.redact,
                        );
                    }
                    "mcp_tool_call" | "tool_call" => {
                        let call_id = if id.is_empty() {
                            format!("tool-{turn}-{at}")
                        } else {
                            id.to_string()
                        };
                        let name = it
                            .get("tool")
                            .or_else(|| it.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("tool");
                        let args = it
                            .get("arguments")
                            .or_else(|| it.get("args"))
                            .or_else(|| it.get("input"))
                            .cloned()
                            .unwrap_or_else(|| json!({}));
                        let _ = append_record(
                            &ep.path,
                            json!({
                                "$": "tool.call",
                                "at": ts,
                                "turn": turn,
                                "call_id": call_id,
                                "name": name,
                                "args": args,
                            }),
                            ep.redact,
                        );
                        let err_val = it.get("error").filter(|e| !e.is_null());
                        let ok = err_val.is_none()
                            && it.get("status").and_then(Value::as_str) != Some("failed");
                        let raw_out = if let Some(e) = err_val {
                            extract_content_text(e)
                        } else {
                            it.get("result")
                                .or_else(|| it.get("output"))
                                .map(extract_content_text)
                                .unwrap_or_default()
                        };
                        let (output, truncated) = tail_truncate(&raw_out, MAX_TOOL_OUTPUT_BYTES);
                        let _ = append_record(
                            &ep.path,
                            json!({
                                "$": "tool.result",
                                "at": ts,
                                "turn": turn,
                                "call_id": call_id,
                                "ok": ok,
                                "output": output,
                                "truncated": truncated,
                            }),
                            ep.redact,
                        );
                    }
                    "file_change" => {
                        let call_id = if id.is_empty() {
                            format!("edit-{turn}-{at}")
                        } else {
                            id.to_string()
                        };
                        let changes = it.get("changes").cloned().unwrap_or_else(|| json!([]));
                        let _ = append_record(
                            &ep.path,
                            json!({
                                "$": "tool.call",
                                "at": ts,
                                "turn": turn,
                                "call_id": call_id,
                                "name": "file_change",
                                "args": { "changes": changes },
                            }),
                            ep.redact,
                        );
                        let ok = it.get("status").and_then(Value::as_str) != Some("failed");
                        let _ = append_record(
                            &ep.path,
                            json!({
                                "$": "tool.result",
                                "at": ts,
                                "turn": turn,
                                "call_id": call_id,
                                "ok": ok,
                                "output": it.get("status").and_then(Value::as_str).unwrap_or("completed"),
                                "truncated": false,
                            }),
                            ep.redact,
                        );
                    }
                    _ => {}
                }
            }
            "turn.completed" => {
                if let Some(u) = v.get("usage") {
                    let inp = u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
                    let out = u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
                    ep.last_usage = Some((inp, out));
                }
            }
            _ => {}
        }
    }

    /// Record an environment delta (`design.commit`, `drc`, `erc`, `review`, etc.) on the thread's
    /// active episode.
    pub fn on_env_delta(&self, thread: &str, kind: &str, summary: Value, at: u64) {
        if thread.is_empty() {
            return;
        }
        let Ok(g) = self.inner.lock() else { return };
        let Some(ep) = g.episodes.get(thread) else { return };
        if ep.ended || ep.turn == 0 {
            return;
        }
        let _ = append_record(
            &ep.path,
            json!({
                "$": "env.delta",
                "at": utc_rfc3339(at),
                "turn": ep.turn,
                "kind": kind,
                "summary": summary,
            }),
            ep.redact,
        );
    }

    /// Record a review verdict / comment pinned to a checkpoint on the thread's active episode.
    pub fn on_review(
        &self,
        thread: &str,
        checkpoint: &str,
        verdict: Option<&str>,
        comment: Option<&str>,
        at: u64,
    ) {
        if thread.is_empty() {
            return;
        }
        let Ok(g) = self.inner.lock() else { return };
        let Some(ep) = g.episodes.get(thread) else { return };
        if ep.ended {
            return;
        }
        let _ = append_record(
            &ep.path,
            json!({
                "$": "review",
                "at": utc_rfc3339(at),
                "checkpoint": if checkpoint.is_empty() { "latest" } else { checkpoint },
                "verdict": verdict,
                "comment": comment,
            }),
            ep.redact,
        );
    }

    /// Close the active turn with its final state (`completed`, `failed`, or `interrupted`) and
    /// any captured token usage.
    pub fn end_turn(&self, thread: &str, state: &str, at: u64) {
        if thread.is_empty() {
            return;
        }
        let Ok(mut g) = self.inner.lock() else { return };
        let Some(ep) = g.episodes.get_mut(thread) else { return };
        if ep.ended || !ep.turn_open {
            return;
        }
        let norm_state = match state {
            "completed" | "failed" | "interrupted" => state,
            _ => "completed",
        };
        ep.turn_open = false;
        ep.last_outcome = norm_state.to_string();
        let mut rec = json!({
            "$": "turn.end",
            "at": utc_rfc3339(at),
            "turn": ep.turn,
            "state": norm_state,
        });
        if let Some((inp, out)) = ep.last_usage.take() {
            rec["usage"] = json!({ "input_tokens": inp, "output_tokens": out });
        }
        let _ = append_record(&ep.path, rec, ep.redact);
        let export_job = ep.auto_export.then(|| (ep.dir.clone(), ep.redact));
        drop(g);
        if let Some((dir, redact)) = export_job {
            self.schedule_materialize(dir, redact, at);
        }
    }

    /// Coalesced background rebuild of `<dir>/datasets/latest/` (SFT, thinking SFT, RFT clean
    /// turns, DPO preference pairs, focused PCB tool-use, rewards, and `manifest.json`).
    /// Never blocks the agent loop or UI; if multiple turns finish close together, at most one
    /// extra pass runs after the active pass finishes.
    pub fn schedule_materialize(&self, dir: PathBuf, redact: bool, at: u64) {
        if cfg!(test) {
            return;
        }
        self.export_pending.store(true, Ordering::SeqCst);
        if self
            .export_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let running = self.export_running.clone();
        let pending = self.export_pending.clone();
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            running.store(false, Ordering::SeqCst);
            return;
        };
        handle.spawn_blocking(move || {
            loop {
                pending.store(false, Ordering::SeqCst);
                let _ = super::finetune_export::materialize_all(&dir, redact, at);
                if !pending.load(Ordering::SeqCst) {
                    running.store(false, Ordering::SeqCst);
                    // Re-check in case another turn landed between the check and releasing `running`.
                    if !pending.load(Ordering::SeqCst)
                        || running
                            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                            .is_err()
                    {
                        break;
                    }
                }
            }
        });
    }

    /// Finalize an episode (`episode.end`) and append a completed index entry.
    pub fn end_episode(&self, thread: &str, outcome_override: Option<&str>, at: u64) {
        let Ok(mut g) = self.inner.lock() else { return };
        let Some(ep) = g.episodes.get_mut(thread) else { return };
        if ep.ended {
            return;
        }
        let outcome = outcome_override
            .filter(|s| matches!(*s, "completed" | "failed" | "interrupted"))
            .unwrap_or_else(|| {
                if ep.last_outcome.is_empty() {
                    "completed"
                } else {
                    ep.last_outcome.as_str()
                }
            })
            .to_string();
        ep.ended = true;
        let _ = append_record(
            &ep.path,
            json!({
                "$": "episode.end",
                "at": utc_rfc3339(at),
                "outcome": outcome,
                "human_rating": Value::Null,
            }),
            ep.redact,
        );
        let rel = ep
            .path
            .strip_prefix(&ep.dir)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| ep.path.to_string_lossy().replace('\\', "/"));
        let _ = append_index(
            &ep.dir,
            &json!({
                "episode": ep.id,
                "thread": ep.thread,
                "project": ep.project,
                "agent": ep.agent,
                "model": ep.model,
                "turns": ep.turn,
                "outcome": outcome,
                "path": rel,
                "at": utc_rfc3339(at),
            }),
        );
    }

    /// Finalize all open episodes on hub shutdown so every bundle terminates cleanly.
    pub fn close_all(&self, at: u64) {
        let threads: Vec<String> = self
            .inner
            .lock()
            .map(|g| g.episodes.keys().cloned().collect())
            .unwrap_or_default();
        for th in threads {
            self.end_episode(&th, None, at);
        }
    }
}

/// Normalize an MCP tool definition (`{name, description, inputSchema}` or `{name, description, parameters}`)
/// into the episode schema's `{name, description, parameters}` object.
fn normalize_tool(t: &Value) -> Option<Value> {
    let name = t.get("name").and_then(Value::as_str)?;
    if name.is_empty() {
        return None;
    }
    let desc = t.get("description").and_then(Value::as_str).unwrap_or("");
    let params = t
        .get("parameters")
        .or_else(|| t.get("inputSchema"))
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
    Some(json!({
        "name": name,
        "description": desc,
        "parameters": params,
    }))
}

fn provider_vendor(p: &str) -> &'static str {
    match p {
        "claude" => "anthropic",
        "codex" => "openai",
        "grok" => "xai",
        "agy" | "antigravity" => "google",
        "opencode" => "opencode",
        "muse" => "muse",
        "pi" => "pi",
        "omp" => "omp",
        _ => "custom",
    }
}

fn sanitize_id(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        "thread".into()
    } else {
        out
    }
}

/// Scan `<dir>/index.jsonl` (if present) for prior episodes of `thread` so sequence numbers always
/// advance monotonically across restarts.
fn next_episode_seq(dir: &Path, thread: &str) -> u64 {
    let idx = dir.join("index.jsonl");
    let Ok(txt) = fs::read_to_string(&idx) else {
        return 1;
    };
    let prefix = format!("ep-{}-", sanitize_id(thread));
    let mut max_seq = 0u64;
    for line in txt.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(ep) = v.get("episode").and_then(Value::as_str) {
            if let Some(rest) = ep.strip_prefix(&prefix) {
                if let Ok(n) = rest.parse::<u64>() {
                    max_seq = max_seq.max(n);
                }
            }
        }
    }
    max_seq + 1
}

fn extract_content_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Array(arr) => {
            let mut parts = Vec::new();
            for item in arr {
                if let Some(t) = item.get("text").and_then(Value::as_str) {
                    parts.push(t.to_string());
                } else if let Some(s) = item.as_str() {
                    parts.push(s.to_string());
                } else {
                    parts.push(item.to_string());
                }
            }
            parts.join("\n")
        }
        other => other.to_string(),
    }
}

/// UTF-8-safe tail truncation at `max_bytes`.
pub fn tail_truncate(s: &str, max_bytes: usize) -> (String, bool) {
    if s.len() <= max_bytes {
        return (s.to_string(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    (s[..end].to_string(), true)
}

/// Pattern-based secret scrubbing mirroring `tools/fine-tune/export_sft.py`.
pub fn redact_str(input: &str) -> String {
    let mut out = input.to_string();
    // 1. Key prefixes: sk-, ghp_/gho_/ghu_/ghs_/ghr_, AKIA, AIza
    out = scrub_prefix_token(&out, "sk-", 16, "sk-REDACTED");
    for pfx in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"] {
        out = scrub_prefix_token(&out, pfx, 20, "gh_REDACTED");
    }
    out = scrub_prefix_token(&out, "AKIA", 16, "AKIA-REDACTED");
    out = scrub_prefix_token(&out, "AIza", 20, "AIza-REDACTED");
    // 2. Bearer <token> (case-insensitive)
    out = scrub_header_token(&out, "bearer ", 16, "Bearer REDACTED");
    // 3. x-api-key: <token> (case-insensitive)
    out = scrub_header_token(&out, "x-api-key:", 6, "x-api-key: REDACTED");
    out
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

fn scrub_prefix_token(s: &str, prefix: &str, min_tail: usize, replacement: &str) -> String {
    let bytes = s.as_bytes();
    let pbytes = prefix.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        let boundary_ok = i == 0 || !is_token_char(bytes[i - 1]);
        if boundary_ok && bytes[i..].starts_with(pbytes) {
            let mut j = i + pbytes.len();
            while j < bytes.len() && is_token_char(bytes[j]) {
                j += 1;
            }
            if j - (i + pbytes.len()) >= min_tail {
                out.push_str(replacement);
                i = j;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn scrub_header_token(s: &str, label_lower: &str, min_tok: usize, replacement: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let lbytes = lower.as_bytes();
    let bytes = s.as_bytes();
    let pat = label_lower.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        let boundary_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if boundary_ok && lbytes[i..].starts_with(pat) {
            let mut k = i + pat.len();
            while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                k += 1;
            }
            let mut j = k;
            while j < bytes.len() && is_token_char(bytes[j]) {
                j += 1;
            }
            if j - k >= min_tok {
                out.push_str(replacement);
                i = j;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_value(v: Value) -> Value {
    match v {
        Value::String(s) => Value::String(redact_str(&s)),
        Value::Array(arr) => Value::Array(arr.into_iter().map(redact_value).collect()),
        Value::Object(map) => {
            Value::Object(map.into_iter().map(|(k, val)| (k, redact_value(val))).collect())
        }
        other => other,
    }
}

fn append_record(path: &Path, rec: Value, redact: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let rec = if redact { redact_value(rec) } else { rec };
    let mut line = serde_json::to_string(&rec).unwrap_or_default();
    line.push('\n');
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(line.as_bytes())
}

fn append_index(dir: &Path, entry: &Value) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut line = serde_json::to_string(entry).unwrap_or_default();
    line.push('\n');
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("index.jsonl"))?;
    f.write_all(line.as_bytes())
}

/// Howard Hinnant's civil_from_days: epoch seconds -> `(year, month, day, hour, min, sec)` in UTC.
fn utc_parts(epoch_s: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (epoch_s / 86_400) as i64;
    let rem = (epoch_s % 86_400) as u32;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m, d, hour, min, sec)
}

pub fn utc_date(epoch_s: u64) -> String {
    let (y, m, d, _, _, _) = utc_parts(epoch_s);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn utc_rfc3339(epoch_s: u64) -> String {
    let (y, m, d, h, mi, s) = utc_parts(epoch_s);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_in(dir: &Path, enabled: bool, redact: bool) -> Config {
        Config {
            enabled,
            redact,
            auto_export: false,
            dir: dir.to_path_buf(),
        }
    }

    #[test]
    fn off_by_default_writes_nothing() {
        let dir = crate::plat::tmp::dir("ft-off");
        let sink = Sink::new();
        let cfg = cfg_in(&dir, false, true);
        sink.start_turn(
            &cfg,
            TurnStartInfo {
                thread: "t1",
                agent: "claude",
                model: "claude-opus-4-6",
                provider: "claude",
                harness: "backplane/0.16.5",
                project: "demo",
                system_prompt: "sys",
                user_text: "hi",
                tools: None,
                at: 1_796_000_000,
            },
        );
        assert!(!dir.join("index.jsonl").exists());
        assert!(!dir.join("episodes").exists());
    }

    #[test]
    fn captures_full_claude_episode_with_redaction_and_deltas() {
        let dir = crate::plat::tmp::dir("ft-claude");
        let sink = Sink::new();
        let cfg = cfg_in(&dir, true, true);
        sink.set_tools(
            "t-demo",
            &[json!({
                "name": "kicad_edit",
                "description": "Edit KiCad board",
                "inputSchema": {"type": "object", "properties": {"ops": {"type": "array"}}}
            })],
        );
        sink.start_turn(
            &cfg,
            TurnStartInfo {
                thread: "t-demo",
                agent: "claude",
                model: "claude-opus-4-6",
                provider: "claude",
                harness: "backplane/0.16.5",
                project: "bga-board",
                system_prompt: "You are Backplane. Key sk-1234567890abcdef1234",
                user_text: "Tune lane 0 with Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
                tools: None,
                at: 1_764_538_812,
            },
        );
        sink.on_claude_line(
            &cfg,
            "t-demo",
            &json!({
                "type": "assistant",
                "message": {
                    "content": [
                        { "type": "thinking", "thinking": "Check via barrels first." },
                        { "type": "tool_use", "id": "call_1", "name": "kicad_edit", "input": { "ops": [{ "route": ["/DDR_DQ0"] }] } }
                    ]
                }
            }),
            1_764_538_815,
        );
        sink.on_claude_line(
            &cfg,
            "t-demo",
            &json!({
                "type": "user",
                "message": {
                    "content": [
                        { "type": "tool_result", "tool_use_id": "call_1", "is_error": false, "content": "routed 1 net" }
                    ]
                }
            }),
            1_764_538_817,
        );
        sink.on_env_delta("t-demo", "drc", json!({"errors": 0, "unconnected": 0}), 1_764_538_818);
        sink.on_claude_line(
            &cfg,
            "t-demo",
            &json!({
                "type": "assistant",
                "message": {
                    "content": [
                        { "type": "text", "text": "Lane 0 is tuned cleanly." }
                    ]
                }
            }),
            1_764_538_820,
        );
        sink.on_claude_line(
            &cfg,
            "t-demo",
            &json!({
                "type": "result",
                "usage": { "input_tokens": 1000, "cache_read_input_tokens": 200, "output_tokens": 150 }
            }),
            1_764_538_821,
        );
        sink.end_turn("t-demo", "completed", 1_764_538_821);
        sink.on_review("t-demo", "ckpt-1", Some("approve"), Some("Clean coils"), 1_764_538_830);
        sink.end_episode("t-demo", None, 1_764_538_831);

        let ep_file = dir
            .join("episodes")
            .join(utc_date(1_764_538_812))
            .join("ep-t-demo-1.episode.jsonl");
        let txt = fs::read_to_string(&ep_file).expect("episode file written");
        let recs: Vec<Value> = txt
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let kinds: Vec<&str> = recs.iter().map(|r| r["$"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            vec![
                "episode.start",
                "turn.start",
                "msg",
                "thinking",
                "tool.call",
                "tool.result",
                "env.delta",
                "msg",
                "turn.end",
                "review",
                "episode.end"
            ]
        );
        assert!(recs[0]["system_prompt"].as_str().unwrap().contains("sk-REDACTED"));
        assert!(!txt.contains("sk-1234567890abcdef1234"));
        assert!(recs[2]["text"].as_str().unwrap().contains("Bearer REDACTED"));
        assert_eq!(recs[0]["tools"][0]["name"], "kicad_edit");
        assert_eq!(recs[8]["usage"]["input_tokens"], 1200);
        assert_eq!(recs[8]["usage"]["output_tokens"], 150);
        assert!(dir.join("index.jsonl").exists());
    }

    #[test]
    fn captures_codex_shapes_and_truncates_large_output() {
        let dir = crate::plat::tmp::dir("ft-codex");
        let sink = Sink::new();
        let cfg = cfg_in(&dir, true, false);
        sink.start_turn(
            &cfg,
            TurnStartInfo {
                thread: "t-cx",
                agent: "codex",
                model: "gpt-5",
                provider: "codex",
                harness: "backplane/0.16.5",
                project: "proj",
                system_prompt: "sys",
                user_text: "run tests",
                tools: Some(vec![]),
                at: 1_764_538_812,
            },
        );
        let big = "x".repeat(MAX_TOOL_OUTPUT_BYTES + 1024);
        sink.on_codex_line(
            &cfg,
            "t-cx",
            &json!({ "type": "item.completed", "item": { "id": "r1", "type": "reasoning", "text": "Running cargo test" } }),
            1_764_538_813,
        );
        sink.on_codex_line(
            &cfg,
            "t-cx",
            &json!({ "type": "item.completed", "item": { "id": "c1", "type": "command_execution", "command": "cargo test", "exit_code": 0, "aggregated_output": big } }),
            1_764_538_814,
        );
        sink.on_codex_line(
            &cfg,
            "t-cx",
            &json!({ "type": "item.completed", "item": { "id": "m1", "type": "agent_message", "text": "All tests passed." } }),
            1_764_538_815,
        );
        sink.on_codex_line(
            &cfg,
            "t-cx",
            &json!({ "type": "turn.completed", "usage": { "input_tokens": 500, "output_tokens": 80 } }),
            1_764_538_816,
        );
        sink.end_turn("t-cx", "completed", 1_764_538_816);

        let ep_file = dir
            .join("episodes")
            .join(utc_date(1_764_538_812))
            .join("ep-t-cx-1.episode.jsonl");
        let recs: Vec<Value> = fs::read_to_string(&ep_file)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let tr = recs.iter().find(|r| r["$"] == "tool.result").unwrap();
        assert_eq!(tr["truncated"], true);
        assert_eq!(tr["output"].as_str().unwrap().len(), MAX_TOOL_OUTPUT_BYTES);
        let te = recs.iter().find(|r| r["$"] == "turn.end").unwrap();
        assert_eq!(te["usage"]["input_tokens"], 500);
    }

    #[test]
    fn utc_rfc3339_epoch_matches_calendar() {
        assert_eq!(utc_rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_rfc3339(1_764_538_812), "2025-11-30T21:40:12Z");
        assert_eq!(utc_date(1_764_538_812), "2025-11-30");
    }
}
