//! Automatic local dataset materializer for Backplane fine-tune capture.
//!
//! Reads all `<dir>/episodes/**/*.episode.jsonl` bundles and atomically writes trainer-ready
//! datasets into `<dir>/datasets/latest/`:
//! - `sft/{train,val}.jsonl`           — OpenAI `messages` + `tools` superset (non-thinking)
//! - `sft_thinking/{train,val}.jsonl`  — OpenAI `messages` + `tools` with `<think>...</think>`
//! - `sft_clean_turns/{train,val}.jsonl` — Rejection-sampled (RFT) clean per-turn windows
//! - `dpo/{train,val}.jsonl`           — TRL DPO/ORPO preference pairs (`drc_recovery`, `human_correction`, `review_verdict`)
//! - `tool_use/{train,val}.jsonl`      — Focused single-step PCB/KiCad tool-selection examples
//! - `rewards/episodes.jsonl`          — Per-episode objective hardware reward vectors
//! - `manifest.json`                   — Live dataset stats, tool histogram, reward summary, and training recipes

use super::finetune::{redact_str, utc_rfc3339};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const DEFAULT_SYSTEM_PROMPT: &str =
    "You are a hardware and PCB design engineer working inside Backplane with KiCad IPC tools, tscircuit autorouting/length-tuning, visual rendering, and automated DRC/ERC design review.";

/// Max character budget for a windowed per-turn SFT sample (~24k tokens, fits 32k QLoRA runs).
const MAX_TURN_WINDOW_CHARS: usize = 96_000;
/// Max character budget for a DPO prompt prefix.
const MAX_DPO_PROMPT_CHARS: usize = 8_000;
/// Max character budget for a single tool output inside windowed/focused samples.
const MAX_WINDOW_TOOL_OUT_CHARS: usize = 6_000;

#[derive(Clone, Debug, Default)]
pub struct MaterializeStats {
    pub episodes_total: usize,
    pub episodes_usable: usize,
    pub turns_total: usize,
    pub sft_train: usize,
    pub sft_val: usize,
    pub sft_thinking_train: usize,
    pub sft_clean_turns_train: usize,
    pub sft_clean_turns_val: usize,
    pub dpo_train: usize,
    pub dpo_val: usize,
    pub dpo_drc_recovery: usize,
    pub dpo_human_correction: usize,
    pub dpo_review_verdict: usize,
    pub tool_use_train: usize,
    pub tool_use_val: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Clone, Debug)]
struct TurnData {
    turn: u64,
    user_text: String,
    events: Vec<Value>,
    state: String,
    input_tokens: u64,
    output_tokens: u64,
    drc_deltas: Vec<DrcDelta>,
    tool_calls: usize,
    tool_errors: usize,
}

#[derive(Clone, Debug)]
struct DrcDelta {
    kind: String,
    left: Option<u64>,
    new_count: usize,
    gone_count: u64,
    call_id: Option<String>,
    summary: Value,
}

#[derive(Clone, Debug)]
struct EpisodeReward {
    episode: String,
    thread: String,
    project: String,
    agent: String,
    model: String,
    outcome: String,
    turns: usize,
    tool_calls: usize,
    tool_errors: usize,
    drc_start_left: Option<u64>,
    drc_end_left: Option<u64>,
    drc_regressions: usize,
    drc_clean_edits: usize,
    human_corrections: usize,
    review_approvals: usize,
    input_tokens: u64,
    output_tokens: u64,
    composite_reward: f64,
}

/// Rebuild `<dir>/datasets/latest/` from all episode bundles under `<dir>/episodes/`.
pub fn materialize_all(dir: &Path, redact: bool, now_s: u64) -> Result<MaterializeStats, String> {
    let ep_files = collect_episode_files(&dir.join("episodes"));
    let mut stats = MaterializeStats {
        episodes_total: ep_files.len(),
        ..Default::default()
    };

    let mut sft_rows: Vec<(String, Value)> = Vec::new();
    let mut sft_think_rows: Vec<(String, Value)> = Vec::new();
    let mut clean_turn_rows: Vec<(String, Value)> = Vec::new();
    let mut dpo_rows: Vec<(String, Value)> = Vec::new();
    let mut tool_use_rows: Vec<(String, Value)> = Vec::new();
    let mut reward_rows: Vec<Value> = Vec::new();
    let mut tool_hist: BTreeMap<String, usize> = BTreeMap::new();
    let mut projects: BTreeMap<String, usize> = BTreeMap::new();
    let mut models: BTreeMap<String, usize> = BTreeMap::new();

    for path in &ep_files {
        let recs = read_jsonl(path);
        let Some(start) = recs.iter().find(|r| r.get("$").and_then(Value::as_str) == Some("episode.start")) else {
            continue;
        };
        let ep_id = start.get("episode").and_then(Value::as_str).unwrap_or("ep-unknown").to_string();
        let thread = start.get("thread").and_then(Value::as_str).unwrap_or("").to_string();
        let project = start.get("project").and_then(Value::as_str).unwrap_or("unknown").to_string();
        let agent = start.get("agent").and_then(Value::as_str).unwrap_or("unknown").to_string();
        let model = start.get("model").and_then(Value::as_str).unwrap_or("unknown").to_string();
        let raw_sys = start.get("system_prompt").and_then(Value::as_str).unwrap_or("");
        let sys_prompt = if raw_sys.trim().is_empty() {
            DEFAULT_SYSTEM_PROMPT.to_string()
        } else {
            clean_text(raw_sys, redact)
        };
        let tools: Vec<Value> = start
            .get("tools")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|t| clean_value(t, redact))
            .collect();

        // Parse episode into structured turns + reviews + outcome.
        let (turns, reviews, explicit_outcome) = parse_turns(&recs, redact, &mut tool_hist);
        if turns.is_empty() {
            continue;
        }

        // Compute objective reward signals for this episode.
        let reward = compute_reward(
            &ep_id, &thread, &project, &agent, &model, &turns, &reviews, explicit_outcome.as_deref(),
        );
        stats.episodes_usable += 1;
        stats.turns_total += reward.turns;
        stats.input_tokens += reward.input_tokens;
        stats.output_tokens += reward.output_tokens;
        *projects.entry(project.clone()).or_default() += 1;
        *models.entry(model.clone()).or_default() += 1;

        reward_rows.push(json!({
            "episode": reward.episode,
            "thread": reward.thread,
            "project": reward.project,
            "agent": reward.agent,
            "model": reward.model,
            "outcome": reward.outcome,
            "turns": reward.turns,
            "tool_calls": reward.tool_calls,
            "tool_errors": reward.tool_errors,
            "drc_start_left": reward.drc_start_left,
            "drc_end_left": reward.drc_end_left,
            "drc_regressions": reward.drc_regressions,
            "drc_clean_edits": reward.drc_clean_edits,
            "human_corrections": reward.human_corrections,
            "review_approvals": reward.review_approvals,
            "usage": {
                "input_tokens": reward.input_tokens,
                "output_tokens": reward.output_tokens
            },
            "composite_reward": (reward.composite_reward * 1000.0).round() / 1000.0
        }));

        // 1 & 2. Full-episode SFT (non-thinking + thinking variants) with strict message pairing.
        if let Some(msgs) = build_episode_messages(&sys_prompt, &turns, false) {
            let mut row = json!({ "messages": msgs });
            if !tools.is_empty() {
                row["tools"] = Value::Array(tools.clone());
            }
            sft_rows.push((ep_id.clone(), row));
        }
        if let Some(msgs) = build_episode_messages(&sys_prompt, &turns, true) {
            let mut row = json!({ "messages": msgs });
            if !tools.is_empty() {
                row["tools"] = Value::Array(tools.clone());
            }
            sft_think_rows.push((ep_id.clone(), row));
        }

        // 3. Rejection-sampled (RFT) clean per-turn windows (fits consumer GPUs & skips bad turns).
        for row in build_clean_turn_samples(&sys_prompt, &tools, &turns) {
            clean_turn_rows.push((ep_id.clone(), row));
        }

        // 4. DPO / ORPO preference pairs (DRC recovery + human corrections + review verdicts).
        let pairs = mine_dpo_pairs(&ep_id, &sys_prompt, &turns, &reviews);
        for (src, pair) in pairs {
            match src {
                "drc_recovery" => stats.dpo_drc_recovery += 1,
                "human_correction" => stats.dpo_human_correction += 1,
                "review_verdict" => stats.dpo_review_verdict += 1,
                _ => {}
            }
            dpo_rows.push((ep_id.clone(), pair));
        }

        // 5. Focused PCB/KiCad single-step tool-use samples.
        for row in build_tool_use_samples(&sys_prompt, &tools, &turns) {
            tool_use_rows.push((ep_id.clone(), row));
        }
    }

    // Deterministic episode-level train/val split (never splits turns of one episode across train/val).
    let val_eps = select_val_episodes(
        &reward_rows
            .iter()
            .filter_map(|r| r.get("episode").and_then(Value::as_str).map(str::to_string))
            .collect::<Vec<_>>(),
    );

    let out_root = dir.join("datasets").join("latest");
    let (s_tr, s_va) = write_split(&out_root.join("sft"), &sft_rows, &val_eps)?;
    let (st_tr, _) = write_split(&out_root.join("sft_thinking"), &sft_think_rows, &val_eps)?;
    let (ct_tr, ct_va) = write_split(&out_root.join("sft_clean_turns"), &clean_turn_rows, &val_eps)?;
    let (d_tr, d_va) = write_split(&out_root.join("dpo"), &dpo_rows, &val_eps)?;
    let (tu_tr, tu_va) = write_split(&out_root.join("tool_use"), &tool_use_rows, &val_eps)?;

    stats.sft_train = s_tr;
    stats.sft_val = s_va;
    stats.sft_thinking_train = st_tr;
    stats.sft_clean_turns_train = ct_tr;
    stats.sft_clean_turns_val = ct_va;
    stats.dpo_train = d_tr;
    stats.dpo_val = d_va;
    stats.tool_use_train = tu_tr;
    stats.tool_use_val = tu_va;

    write_jsonl_atomic(&out_root.join("rewards").join("episodes.jsonl"), &reward_rows)?;

    let avg_reward = if reward_rows.is_empty() {
        0.0
    } else {
        let sum: f64 = reward_rows
            .iter()
            .filter_map(|r| r.get("composite_reward").and_then(Value::as_f64))
            .sum();
        ((sum / reward_rows.len() as f64) * 1000.0).round() / 1000.0
    };

    let manifest = json!({
        "generated_at": utc_rfc3339(now_s),
        "format": "openai-messages-superset + trl-dpo",
        "redacted": redact,
        "episodes_total": stats.episodes_total,
        "episodes_usable": stats.episodes_usable,
        "turns_total": stats.turns_total,
        "avg_composite_reward": avg_reward,
        "tokens": {
            "input_tokens": stats.input_tokens,
            "output_tokens": stats.output_tokens
        },
        "datasets": {
            "sft": { "train": stats.sft_train, "val": stats.sft_val, "path": "sft/train.jsonl" },
            "sft_thinking": { "train": stats.sft_thinking_train, "val": sft_think_rows.len().saturating_sub(stats.sft_thinking_train), "path": "sft_thinking/train.jsonl" },
            "sft_clean_turns": { "train": stats.sft_clean_turns_train, "val": stats.sft_clean_turns_val, "path": "sft_clean_turns/train.jsonl" },
            "dpo": {
                "train": stats.dpo_train,
                "val": stats.dpo_val,
                "path": "dpo/train.jsonl",
                "breakdown": {
                    "drc_recovery": stats.dpo_drc_recovery,
                    "human_correction": stats.dpo_human_correction,
                    "review_verdict": stats.dpo_review_verdict
                }
            },
            "tool_use": { "train": stats.tool_use_train, "val": stats.tool_use_val, "path": "tool_use/train.jsonl" },
            "rewards": { "episodes": reward_rows.len(), "path": "rewards/episodes.jsonl" }
        },
        "projects": projects,
        "models": models,
        "top_tools": top_k_map(&tool_hist, 20),
        "recommended_training_loop": {
            "stage_1_rft_sft": "Train QLoRA SFT on sft_clean_turns/train.jsonl + tool_use/train.jsonl (mix 20-30% general coding/reasoning replay to preserve generalist capability).",
            "stage_2_dpo": "Run DPO / ORPO on dpo/train.jsonl to suppress DRC regressions and repeat layout mistakes learned from human corrections.",
            "stage_3_eval": "Serve the new LoRA checkpoint over OpenAI-compatible API, select it in Backplane, run next week's boards with fine-tune.capture=on, and repeat."
        }
    });
    write_json_pretty_atomic(&out_root.join("manifest.json"), &manifest)?;

    Ok(stats)
}

fn collect_episode_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for ent in rd.flatten() {
            let p = ent.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".episode.jsonl"))
            {
                out.push(p);
            }
        }
    }
    walk(root, &mut out);
    out.sort();
    out
}

fn read_jsonl(path: &Path) -> Vec<Value> {
    let Ok(txt) = fs::read_to_string(path) else {
        return Vec::new();
    };
    txt.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect()
}

fn parse_turns(
    recs: &[Value],
    redact: bool,
    tool_hist: &mut BTreeMap<String, usize>,
) -> (Vec<TurnData>, Vec<Value>, Option<String>) {
    let mut turns: Vec<TurnData> = Vec::new();
    let mut by_turn_idx: HashMap<u64, usize> = HashMap::new();
    let mut reviews: Vec<Value> = Vec::new();
    let mut explicit_outcome: Option<String> = None;
    let mut last_call_id: Option<String> = None;

    let ensure_turn = |tnum: u64, turns: &mut Vec<TurnData>, by_turn_idx: &mut HashMap<u64, usize>| -> usize {
        if let Some(&idx) = by_turn_idx.get(&tnum) {
            return idx;
        }
        let idx = turns.len();
        turns.push(TurnData {
            turn: tnum,
            user_text: String::new(),
            events: Vec::new(),
            state: "completed".into(),
            input_tokens: 0,
            output_tokens: 0,
            drc_deltas: Vec::new(),
            tool_calls: 0,
            tool_errors: 0,
        });
        by_turn_idx.insert(tnum, idx);
        idx
    };

    for raw in recs {
        let kind = raw.get("$").and_then(Value::as_str).unwrap_or("");
        match kind {
            "turn.start" => {
                let tnum = raw.get("turn").and_then(Value::as_u64).unwrap_or(1);
                ensure_turn(tnum, &mut turns, &mut by_turn_idx);
            }
            "msg" => {
                let tnum = raw.get("turn").and_then(Value::as_u64).unwrap_or(1);
                let idx = ensure_turn(tnum, &mut turns, &mut by_turn_idx);
                let role = raw.get("role").and_then(Value::as_str).unwrap_or("");
                let text = clean_text(raw.get("text").and_then(Value::as_str).unwrap_or(""), redact);
                if role == "user" {
                    if turns[idx].user_text.is_empty() {
                        turns[idx].user_text = text.clone();
                    } else if !text.is_empty() {
                        turns[idx].user_text.push_str("\n\n");
                        turns[idx].user_text.push_str(&text);
                    }
                }
                turns[idx].events.push(json!({ "$": "msg", "role": role, "text": text }));
            }
            "thinking" => {
                let tnum = raw.get("turn").and_then(Value::as_u64).unwrap_or(1);
                let idx = ensure_turn(tnum, &mut turns, &mut by_turn_idx);
                let text = clean_text(raw.get("text").and_then(Value::as_str).unwrap_or(""), redact);
                if !text.trim().is_empty() {
                    turns[idx].events.push(json!({ "$": "thinking", "text": text }));
                }
            }
            "tool.call" => {
                let tnum = raw.get("turn").and_then(Value::as_u64).unwrap_or(1);
                let idx = ensure_turn(tnum, &mut turns, &mut by_turn_idx);
                let name = raw.get("name").and_then(Value::as_str).unwrap_or("tool").to_string();
                let cid = raw.get("call_id").and_then(Value::as_str).unwrap_or("").to_string();
                let args = clean_value(raw.get("args").cloned().unwrap_or_else(|| json!({})), redact);
                let short_name = name.rsplit("__").next().unwrap_or(&name).to_string();
                *tool_hist.entry(short_name).or_default() += 1;
                turns[idx].tool_calls += 1;
                last_call_id = Some(cid.clone());
                turns[idx].events.push(json!({ "$": "tool.call", "call_id": cid, "name": name, "args": args }));
            }
            "tool.result" => {
                let tnum = raw.get("turn").and_then(Value::as_u64).unwrap_or(1);
                let idx = ensure_turn(tnum, &mut turns, &mut by_turn_idx);
                let cid = raw.get("call_id").and_then(Value::as_str).unwrap_or("").to_string();
                let ok = raw.get("ok").and_then(Value::as_bool).unwrap_or(true);
                let out = clean_text(raw.get("output").and_then(Value::as_str).unwrap_or(""), redact);
                if !ok {
                    turns[idx].tool_errors += 1;
                }
                last_call_id = Some(cid.clone());
                turns[idx].events.push(json!({ "$": "tool.result", "call_id": cid, "ok": ok, "output": out }));
            }
            "env.delta" => {
                let tnum = raw.get("turn").and_then(Value::as_u64).unwrap_or(1);
                let idx = ensure_turn(tnum, &mut turns, &mut by_turn_idx);
                let dk = raw.get("kind").and_then(Value::as_str).unwrap_or("").to_string();
                let summary = clean_value(raw.get("summary").cloned().unwrap_or(Value::Null), redact);
                if dk == "drc" || dk == "erc" {
                    let left = summary.get("left").and_then(Value::as_u64);
                    let new_count = summary.get("new").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
                    let gone_count = summary.get("gone").and_then(Value::as_u64).unwrap_or(0);
                    turns[idx].drc_deltas.push(DrcDelta {
                        kind: dk,
                        left,
                        new_count,
                        gone_count,
                        call_id: last_call_id.clone(),
                        summary,
                    });
                }
            }
            "turn.end" => {
                let tnum = raw.get("turn").and_then(Value::as_u64).unwrap_or(1);
                let idx = ensure_turn(tnum, &mut turns, &mut by_turn_idx);
                if let Some(st) = raw.get("state").and_then(Value::as_str) {
                    turns[idx].state = st.to_string();
                }
                if let Some(u) = raw.get("usage") {
                    turns[idx].input_tokens += u.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
                    turns[idx].output_tokens += u.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
                }
            }
            "review" => {
                reviews.push(clean_value(raw.clone(), redact));
            }
            "episode.end" => {
                if let Some(o) = raw.get("outcome").and_then(Value::as_str) {
                    explicit_outcome = Some(o.to_string());
                }
            }
            _ => {}
        }
    }

    turns.sort_by_key(|t| t.turn);
    (turns, reviews, explicit_outcome)
}

fn compute_reward(
    episode: &str,
    thread: &str,
    project: &str,
    agent: &str,
    model: &str,
    turns: &[TurnData],
    reviews: &[Value],
    explicit_outcome: Option<&str>,
) -> EpisodeReward {
    let mut tool_calls = 0usize;
    let mut tool_errors = 0usize;
    let mut drc_start_left: Option<u64> = None;
    let mut drc_end_left: Option<u64> = None;
    let mut drc_regressions = 0usize;
    let mut drc_clean_edits = 0usize;
    let mut human_corrections = 0usize;
    let mut input_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut bad_state: Option<String> = None;

    for (i, t) in turns.iter().enumerate() {
        tool_calls += t.tool_calls;
        tool_errors += t.tool_errors;
        input_tokens += t.input_tokens;
        output_tokens += t.output_tokens;
        if matches!(t.state.as_str(), "failed" | "interrupted") {
            bad_state = Some(t.state.clone());
        }
        if i > 0 && is_human_correction(&t.user_text) {
            human_corrections += 1;
        }
        for d in &t.drc_deltas {
            if let Some(l) = d.left {
                if drc_start_left.is_none() {
                    drc_start_left = Some(l);
                }
                drc_end_left = Some(l);
            }
            if d.new_count > 0 {
                drc_regressions += 1;
            } else {
                drc_clean_edits += 1;
            }
        }
    }

    let review_approvals = reviews
        .iter()
        .filter(|r| {
            r.get("verdict")
                .and_then(Value::as_str)
                .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "approve" | "approved" | "accept" | "accepted" | "resolve"))
        })
        .count();

    let outcome = bad_state
        .or_else(|| explicit_outcome.map(str::to_string))
        .unwrap_or_else(|| "completed".into());

    // Composite objective reward in [0.0, 1.0]:
    // - 0.30 completion
    // - 0.25 tool success rate
    // - 0.30 DRC cleanliness & net improvement
    // - 0.15 low correction / review approval bonus
    let r_comp = if outcome == "completed" { 1.0 } else { 0.2 };
    let r_tool = if tool_calls == 0 {
        1.0
    } else {
        1.0 - (tool_errors as f64 / tool_calls as f64).min(1.0)
    };
    let drc_total = drc_regressions + drc_clean_edits;
    let r_drc = if drc_total == 0 {
        0.7
    } else {
        let clean_ratio = drc_clean_edits as f64 / drc_total as f64;
        let improve = match (drc_start_left, drc_end_left) {
            (Some(s), Some(e)) if e == 0 => 1.0,
            (Some(s), Some(e)) if s > 0 && e < s => ((s - e) as f64 / s as f64).min(1.0),
            (Some(s), Some(e)) if e == s => 0.6,
            _ => 0.3,
        };
        0.5 * clean_ratio + 0.5 * improve
    };
    let corr_pen = (human_corrections as f64 / turns.len().max(1) as f64).min(1.0);
    let r_human = ((1.0 - 0.6 * corr_pen) + if review_approvals > 0 { 0.2 } else { 0.0 }).clamp(0.0, 1.0);

    let composite_reward = (0.30 * r_comp + 0.25 * r_tool + 0.30 * r_drc + 0.15 * r_human).clamp(0.0, 1.0);

    EpisodeReward {
        episode: episode.to_string(),
        thread: thread.to_string(),
        project: project.to_string(),
        agent: agent.to_string(),
        model: model.to_string(),
        outcome,
        turns: turns.len(),
        tool_calls,
        tool_errors,
        drc_start_left,
        drc_end_left,
        drc_regressions,
        drc_clean_edits,
        human_corrections,
        review_approvals,
        input_tokens,
        output_tokens,
        composite_reward,
    }
}

/// Build strictly valid OpenAI `messages` (matching every `tool_call_id` 1:1 with `role:"tool"`).
fn build_episode_messages(sys_prompt: &str, turns: &[TurnData], inline_thinking: bool) -> Option<Vec<Value>> {
    let mut events: Vec<&Value> = Vec::new();
    for t in turns {
        for e in &t.events {
            events.push(e);
        }
    }
    build_messages_from_events(sys_prompt, None, &events, inline_thinking, None)
}

fn build_messages_from_events(
    sys_prompt: &str,
    user_prefix: Option<&str>,
    events: &[&Value],
    inline_thinking: bool,
    max_tool_out_chars: Option<usize>,
) -> Option<Vec<Value>> {
    let mut messages: Vec<Value> = vec![json!({ "role": "system", "content": sys_prompt })];
    let mut pending_think = String::new();
    let mut pending_assistant_text = String::new();
    let mut pending_calls: Vec<Value> = Vec::new();
    let mut pending_call_ids: HashSet<String> = HashSet::new();
    let mut results_by_id: HashMap<String, String> = HashMap::new();
    let mut prefix_applied = false;

    let flush_assistant_text_only = |msgs: &mut Vec<Value>, think: &mut String, text: &mut String| {
        let mut content = String::new();
        if inline_thinking && !think.trim().is_empty() {
            content.push_str("<think>\n");
            content.push_str(think.trim());
            content.push_str("\n</think>\n");
        }
        if !text.is_empty() {
            content.push_str(text);
        }
        think.clear();
        text.clear();
        if !content.trim().is_empty() {
            msgs.push(json!({ "role": "assistant", "content": content }));
        }
    };

    let flush_tool_group = |msgs: &mut Vec<Value>,
                            think: &mut String,
                            text: &mut String,
                            calls: &mut Vec<Value>,
                            call_ids: &mut HashSet<String>,
                            results: &mut HashMap<String, String>| {
        if calls.is_empty() {
            return;
        }
        // Keep only calls that received a matching tool.result so chat templates never reject dangling tool_calls.
        let matched: Vec<Value> = calls
            .drain(..)
            .filter(|c| {
                c.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| results.contains_key(id))
            })
            .collect();
        call_ids.clear();
        if matched.is_empty() {
            results.clear();
            return;
        }
        let mut content = String::new();
        if inline_thinking && !think.trim().is_empty() {
            content.push_str("<think>\n");
            content.push_str(think.trim());
            content.push_str("\n</think>\n");
        }
        if !text.is_empty() {
            content.push_str(text);
        }
        think.clear();
        text.clear();
        msgs.push(json!({
            "role": "assistant",
            "content": content,
            "tool_calls": matched
        }));
        for c in msgs.last().and_then(|m| m.get("tool_calls")).and_then(Value::as_array).cloned().unwrap_or_default() {
            if let Some(cid) = c.get("id").and_then(Value::as_str) {
                let out = results.remove(cid).unwrap_or_default();
                msgs.push(json!({
                    "role": "tool",
                    "tool_call_id": cid,
                    "content": out
                }));
            }
        }
        results.clear();
    };

    for e in events {
        let kind = e.get("$").and_then(Value::as_str).unwrap_or("");
        match kind {
            "thinking" => {
                if !pending_calls.is_empty() && !results_by_id.is_empty() {
                    flush_tool_group(&mut messages, &mut pending_think, &mut pending_assistant_text, &mut pending_calls, &mut pending_call_ids, &mut results_by_id);
                }
                if inline_thinking {
                    let t = e.get("text").and_then(Value::as_str).unwrap_or("");
                    if !t.is_empty() {
                        if !pending_think.is_empty() {
                            pending_think.push('\n');
                        }
                        pending_think.push_str(t);
                    }
                }
            }
            "msg" => {
                let role = e.get("role").and_then(Value::as_str).unwrap_or("");
                let text = e.get("text").and_then(Value::as_str).unwrap_or("");
                if role == "user" {
                    flush_tool_group(&mut messages, &mut pending_think, &mut pending_assistant_text, &mut pending_calls, &mut pending_call_ids, &mut results_by_id);
                    flush_assistant_text_only(&mut messages, &mut pending_think, &mut pending_assistant_text);
                    let full_user = if !prefix_applied {
                        prefix_applied = true;
                        match user_prefix {
                            Some(p) if !p.is_empty() => format!("{p}\n\n{text}"),
                            _ => text.to_string(),
                        }
                    } else {
                        text.to_string()
                    };
                    if full_user.trim().is_empty() {
                        continue;
                    }
                    // Merge consecutive user turns cleanly.
                    if messages.last().and_then(|m| m.get("role")).and_then(Value::as_str) == Some("user") {
                        if let Some(prev) = messages.last_mut().and_then(|m| m.get_mut("content")) {
                            let merged = format!("{}\n\n{}", prev.as_str().unwrap_or(""), full_user);
                            *prev = Value::String(merged);
                        }
                    } else {
                        messages.push(json!({ "role": "user", "content": full_user }));
                    }
                } else if role == "assistant" {
                    if !pending_calls.is_empty() && !results_by_id.is_empty() {
                        flush_tool_group(&mut messages, &mut pending_think, &mut pending_assistant_text, &mut pending_calls, &mut pending_call_ids, &mut results_by_id);
                    }
                    if !text.is_empty() {
                        if !pending_assistant_text.is_empty() {
                            pending_assistant_text.push('\n');
                        }
                        pending_assistant_text.push_str(text);
                    }
                }
            }
            "tool.call" => {
                if !pending_calls.is_empty() && !results_by_id.is_empty() {
                    flush_tool_group(&mut messages, &mut pending_think, &mut pending_assistant_text, &mut pending_calls, &mut pending_call_ids, &mut results_by_id);
                }
                let cid = e.get("call_id").and_then(Value::as_str).unwrap_or("").to_string();
                let name = e.get("name").and_then(Value::as_str).unwrap_or("tool");
                if cid.is_empty() || pending_call_ids.contains(&cid) {
                    continue;
                }
                let args_str = match e.get("args") {
                    Some(Value::String(s)) if serde_json::from_str::<Value>(s).is_ok() => s.clone(),
                    Some(v) if !v.is_null() => serde_json::to_string(v).unwrap_or_else(|_| "{}".into()),
                    _ => "{}".into(),
                };
                pending_call_ids.insert(cid.clone());
                pending_calls.push(json!({
                    "id": cid,
                    "type": "function",
                    "function": {
                        "name": name,
                        "arguments": args_str
                    }
                }));
            }
            "tool.result" => {
                let cid = e.get("call_id").and_then(Value::as_str).unwrap_or("");
                if cid.is_empty() || !pending_call_ids.contains(cid) {
                    continue;
                }
                let raw_out = e.get("output").and_then(Value::as_str).unwrap_or("");
                let out = match max_tool_out_chars {
                    Some(cap) => clip_middle(raw_out, cap),
                    None => raw_out.to_string(),
                };
                results_by_id.insert(cid.to_string(), out);
                if results_by_id.len() == pending_call_ids.len() {
                    flush_tool_group(&mut messages, &mut pending_think, &mut pending_assistant_text, &mut pending_calls, &mut pending_call_ids, &mut results_by_id);
                }
            }
            _ => {}
        }
    }

    flush_tool_group(&mut messages, &mut pending_think, &mut pending_assistant_text, &mut pending_calls, &mut pending_call_ids, &mut results_by_id);
    flush_assistant_text_only(&mut messages, &mut pending_think, &mut pending_assistant_text);

    // Must end on a final assistant message (no trailing user or dangling tool message).
    while let Some(last) = messages.last() {
        let role = last.get("role").and_then(Value::as_str).unwrap_or("");
        let has_tc = last.get("tool_calls").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
        if role == "assistant" && !has_tc {
            break;
        }
        messages.pop();
    }

    let has_user = messages.iter().any(|m| m.get("role").and_then(Value::as_str) == Some("user"));
    let has_asst = messages.iter().any(|m| m.get("role").and_then(Value::as_str) == Some("assistant"));
    if !has_user || !has_asst {
        return None;
    }
    Some(messages)
}

/// Rejection-sampled (RFT) clean per-turn SFT windows: keeps ONLY completed turns with no DRC
/// regressions, high tool success rate, and no immediate human correction in the next turn.
fn build_clean_turn_samples(sys_prompt: &str, tools: &[Value], turns: &[TurnData]) -> Vec<Value> {
    let mut out = Vec::new();
    let mut prior_notes: Vec<String> = Vec::new();

    for (i, t) in turns.iter().enumerate() {
        let next_corrected = turns
            .get(i + 1)
            .is_some_and(|nt| is_human_correction(&nt.user_text));
        let drc_clean = t.drc_deltas.iter().all(|d| d.new_count == 0);
        let tools_ok = t.tool_calls == 0 || (t.tool_errors * 3 <= t.tool_calls);
        let is_clean = t.state == "completed"
            && drc_clean
            && tools_ok
            && !next_corrected
            && !t.user_text.trim().is_empty()
            && !is_synthetic_user_prompt(&t.user_text);

        if is_clean {
            let prefix = if prior_notes.is_empty() {
                None
            } else {
                let tail: Vec<&str> = prior_notes.iter().rev().take(4).rev().map(String::as_str).collect();
                Some(format!("[Session context from prior turns:\n- {}\n]", tail.join("\n- ")))
            };
            let ev_refs: Vec<&Value> = t.events.iter().collect();
            if let Some(msgs) = build_messages_from_events(
                sys_prompt,
                prefix.as_deref(),
                &ev_refs,
                true,
                Some(MAX_WINDOW_TOOL_OUT_CHARS),
            ) {
                let est_chars: usize = msgs.iter().map(|m| m.to_string().len()).sum();
                if est_chars <= MAX_TURN_WINDOW_CHARS {
                    let mut row = json!({ "messages": msgs });
                    if !tools.is_empty() {
                        row["tools"] = Value::Array(tools.to_vec());
                    }
                    out.push(row);
                }
            }
        }

        // Record concise summary for subsequent turn context windows.
        let last_drc = t
            .drc_deltas
            .last()
            .and_then(|d| d.left.map(|l| format!("DRC left={l}")))
            .unwrap_or_default();
        let u_snip = clip_end(t.user_text.trim(), 140);
        if !u_snip.is_empty() {
            prior_notes.push(format!(
                "Turn {}: \"{}\" (tools={}, errs={}{})",
                t.turn,
                u_snip.replace('\n', " "),
                t.tool_calls,
                t.tool_errors,
                if last_drc.is_empty() { String::new() } else { format!(", {last_drc}") }
            ));
        }
    }
    out
}

/// Automatically mine TRL DPO / ORPO preference pairs (`prompt`, `chosen`, `rejected`) from:
/// 1. `drc_recovery`: a `kicad_edit` that introduced DRC/ERC errors vs. the later clean edit that fixed them.
/// 2. `human_correction`: an assistant turn that triggered a corrective user message vs. the improved follow-up.
/// 3. `review_verdict`: a turn criticized by a review comment vs. the turn after resolution/approval.
fn mine_dpo_pairs(
    ep_id: &str,
    sys_prompt: &str,
    turns: &[TurnData],
    reviews: &[Value],
) -> Vec<(&'static str, Value)> {
    let mut pairs: Vec<(&'static str, Value)> = Vec::new();

    // 1. DRC regression -> recovery pairs (pure RLVR signal from KiCad DRC/ERC).
    let mut calls_by_id: HashMap<String, Value> = HashMap::new();
    for t in turns {
        for e in &t.events {
            if e.get("$").and_then(Value::as_str) == Some("tool.call") {
                if let Some(cid) = e.get("call_id").and_then(Value::as_str) {
                    calls_by_id.insert(cid.to_string(), e.clone());
                }
            }
        }
    }

    for t in turns {
        if t.drc_deltas.len() < 2 {
            continue;
        }
        let mut bad_delta: Option<&DrcDelta> = None;
        for d in &t.drc_deltas {
            if d.new_count > 0 {
                bad_delta = Some(d);
            } else if let Some(bad) = bad_delta {
                if d.gone_count > 0 && d.new_count == 0 {
                    if let (Some(bad_cid), Some(good_cid)) = (bad.call_id.as_deref(), d.call_id.as_deref()) {
                        if let (Some(bad_call), Some(good_call)) = (calls_by_id.get(bad_cid), calls_by_id.get(good_cid)) {
                            let prompt = vec![
                                json!({ "role": "system", "content": clip_end(sys_prompt, 2400) }),
                                json!({ "role": "user", "content": clip_end(&t.user_text, MAX_DPO_PROMPT_CHARS) }),
                            ];
                            let rej = assistant_tool_call_msg(bad_call);
                            let cho = assistant_tool_call_msg(good_call);
                            if rej != cho {
                                pairs.push((
                                    "drc_recovery",
                                    json!({
                                        "prompt": prompt,
                                        "chosen": [cho],
                                        "rejected": [rej],
                                        "source": "drc_recovery",
                                        "signal": {
                                            "episode": ep_id,
                                            "turn": t.turn,
                                            "kind": d.kind,
                                            "rejected_drc_new": bad.new_count,
                                            "rejected_drc_left": bad.left,
                                            "chosen_drc_gone": d.gone_count,
                                            "chosen_drc_left": d.left,
                                            "rejected_summary": bad.summary
                                        }
                                    }),
                                ));
                            }
                        }
                    }
                    bad_delta = None;
                }
            }
        }
    }

    // 2. Human mid-session correction pairs (turn k rejected -> turn k+1 chosen).
    for i in 0..turns.len().saturating_sub(1) {
        let prev = &turns[i];
        let next = &turns[i + 1];
        if !is_human_correction(&next.user_text) || is_synthetic_user_prompt(&prev.user_text) {
            continue;
        }
        let Some(prev_reply) = final_assistant_text(prev) else { continue };
        let Some(next_reply) = final_assistant_text(next) else { continue };
        if prev_reply == next_reply || prev.user_text.trim().is_empty() {
            continue;
        }
        let prompt = vec![
            json!({ "role": "system", "content": clip_end(sys_prompt, 2400) }),
            json!({ "role": "user", "content": clip_end(&prev.user_text, MAX_DPO_PROMPT_CHARS) }),
        ];
        pairs.push((
            "human_correction",
            json!({
                "prompt": prompt,
                "chosen": [{ "role": "assistant", "content": clip_end(&next_reply, 6000) }],
                "rejected": [{ "role": "assistant", "content": clip_end(&prev_reply, 6000) }],
                "source": "human_correction",
                "signal": {
                    "episode": ep_id,
                    "turn_rejected": prev.turn,
                    "turn_chosen": next.turn,
                    "human_feedback": clip_end(&next.user_text, 2000)
                }
            }),
        ));
    }

    // 3. Review verdict pairs (when an episode carries both a critique comment and an approval/resolve).
    let critique = reviews.iter().find(|r| {
        r.get("verdict")
            .and_then(Value::as_str)
            .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "add" | "reject" | "request_changes" | "issues"))
    });
    let approved = reviews.iter().rev().find(|r| {
        r.get("verdict")
            .and_then(Value::as_str)
            .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "approve" | "approved" | "accept" | "accepted" | "resolve"))
    });
    if let (Some(cr), Some(ap)) = (critique, approved) {
        if turns.len() >= 2 {
            if let (Some(first_reply), Some(last_reply)) = (final_assistant_text(&turns[0]), final_assistant_text(turns.last().unwrap())) {
                if first_reply != last_reply && !turns[0].user_text.trim().is_empty() {
                    pairs.push((
                        "review_verdict",
                        json!({
                            "prompt": [
                                { "role": "system", "content": clip_end(sys_prompt, 2400) },
                                { "role": "user", "content": clip_end(&turns[0].user_text, MAX_DPO_PROMPT_CHARS) }
                            ],
                            "chosen": [{ "role": "assistant", "content": clip_end(&last_reply, 6000) }],
                            "rejected": [{ "role": "assistant", "content": clip_end(&first_reply, 6000) }],
                            "source": "review_verdict",
                            "signal": {
                                "episode": ep_id,
                                "critique_comment": cr.get("comment").cloned().unwrap_or(Value::Null),
                                "approved_checkpoint": ap.get("checkpoint").cloned().unwrap_or(Value::Null)
                            }
                        }),
                    ));
                }
            }
        }
    }

    pairs
}

/// Focused single-step PCB/KiCad tool-selection examples so smaller models rapidly learn exact
/// Backplane tool invocations (`kicad_edit`, `mode: "tune"`, `viewer_render`, `design_review`, `kicad_sim`).
fn build_tool_use_samples(sys_prompt: &str, tools: &[Value], turns: &[TurnData]) -> Vec<Value> {
    const PCB_TOOLS: &[&str] = &[
        "kicad_edit",
        "kicad_ipc",
        "kicad_ipc_status",
        "kicad_sim",
        "kicad_select",
        "board_from_schematic",
        "board_render",
        "outline_report",
        "checkpoint",
        "restore",
        "copy_items",
        "drc_diff",
        "viewer_render",
        "viewer_show",
        "design_review",
    ];
    let mut out = Vec::new();
    for t in turns {
        if t.user_text.trim().is_empty() {
            continue;
        }
        let bad_cids: HashSet<&str> = t
            .drc_deltas
            .iter()
            .filter(|d| d.new_count > 0)
            .filter_map(|d| d.call_id.as_deref())
            .collect();
        let mut results_ok: HashMap<&str, &str> = HashMap::new();
        for e in &t.events {
            if e.get("$").and_then(Value::as_str) == Some("tool.result")
                && e.get("ok").and_then(Value::as_bool) == Some(true)
            {
                if let Some(cid) = e.get("call_id").and_then(Value::as_str) {
                    results_ok.insert(cid, e.get("output").and_then(Value::as_str).unwrap_or(""));
                }
            }
        }

        let mut last_think = String::new();
        for (idx, e) in t.events.iter().enumerate() {
            match e.get("$").and_then(Value::as_str).unwrap_or("") {
                "thinking" => {
                    last_think = e.get("text").and_then(Value::as_str).unwrap_or("").to_string();
                }
                "tool.call" => {
                    let name = e.get("name").and_then(Value::as_str).unwrap_or("");
                    let short = name.rsplit("__").next().unwrap_or(name);
                    if !PCB_TOOLS.contains(&short) {
                        continue;
                    }
                    let cid = e.get("call_id").and_then(Value::as_str).unwrap_or("");
                    if cid.is_empty() || bad_cids.contains(cid) {
                        continue;
                    }
                    let Some(&res_out) = results_ok.get(cid) else { continue };
                    let follow_text = t.events[idx + 1..]
                        .iter()
                        .find_map(|ne| {
                            (ne.get("$").and_then(Value::as_str) == Some("msg")
                                && ne.get("role").and_then(Value::as_str) == Some("assistant"))
                            .then(|| ne.get("text").and_then(Value::as_str).unwrap_or(""))
                            .filter(|s| !s.trim().is_empty())
                        })
                        .unwrap_or("Tool call completed cleanly.");

                    let args_str = match e.get("args") {
                        Some(Value::String(s)) if serde_json::from_str::<Value>(s).is_ok() => s.clone(),
                        Some(v) if !v.is_null() => serde_json::to_string(v).unwrap_or_else(|_| "{}".into()),
                        _ => "{}".into(),
                    };
                    let mut asst_content = String::new();
                    if !last_think.trim().is_empty() {
                        asst_content = format!("<think>\n{}\n</think>\n", clip_end(last_think.trim(), 1800));
                    }
                    let msgs = vec![
                        json!({ "role": "system", "content": clip_end(sys_prompt, 3000) }),
                        json!({ "role": "user", "content": clip_end(&t.user_text, 4000) }),
                        json!({
                            "role": "assistant",
                            "content": asst_content,
                            "tool_calls": [{
                                "id": cid,
                                "type": "function",
                                "function": { "name": name, "arguments": args_str }
                            }]
                        }),
                        json!({
                            "role": "tool",
                            "tool_call_id": cid,
                            "content": clip_middle(res_out, 4000)
                        }),
                        json!({
                            "role": "assistant",
                            "content": clip_end(follow_text, 2000)
                        }),
                    ];
                    let mut row = json!({ "messages": msgs });
                    if !tools.is_empty() {
                        row["tools"] = Value::Array(tools.to_vec());
                    }
                    out.push(row);
                    last_think.clear();
                }
                _ => {}
            }
        }
    }
    out
}

fn assistant_tool_call_msg(call: &Value) -> Value {
    let cid = call.get("call_id").and_then(Value::as_str).unwrap_or("call_1");
    let name = call.get("name").and_then(Value::as_str).unwrap_or("kicad_edit");
    let args_str = match call.get("args") {
        Some(Value::String(s)) if serde_json::from_str::<Value>(s).is_ok() => s.clone(),
        Some(v) if !v.is_null() => serde_json::to_string(v).unwrap_or_else(|_| "{}".into()),
        _ => "{}".into(),
    };
    json!({
        "role": "assistant",
        "content": "",
        "tool_calls": [{
            "id": cid,
            "type": "function",
            "function": { "name": name, "arguments": args_str }
        }]
    })
}

fn final_assistant_text(t: &TurnData) -> Option<String> {
    t.events
        .iter()
        .rev()
        .find_map(|e| {
            (e.get("$").and_then(Value::as_str) == Some("msg")
                && e.get("role").and_then(Value::as_str) == Some("assistant"))
            .then(|| e.get("text").and_then(Value::as_str).unwrap_or("").trim().to_string())
            .filter(|s| !s.is_empty())
        })
}

/// Detect synthetic runtime-injected user messages (context compaction summaries,
/// `<sent_while_you_work>` status interrupts, `<system-reminder>` wrappers) so they
/// do not pollute human-correction DPO pairs or clean-turn SFT samples.
pub fn is_synthetic_user_prompt(text: &str) -> bool {
    let trimmed = text.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("this session is being continued from a previous conversation")
        || lower.starts_with("<sent_while_you_work>")
        || lower.starts_with("<system-reminder>")
        || lower.starts_with("<local-command-caveat>")
        || lower.starts_with("<command-name>")
        || lower.starts_with("[request interrupted by user")
}

/// Detect whether a follow-up user message represents corrective design/engineering feedback.
pub fn is_human_correction(text: &str) -> bool {
    if is_synthetic_user_prompt(text) {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    if lower.trim().len() < 8 {
        return false;
    }
    const CUES: &[&str] = &[
        "wrong",
        "instead",
        "actually",
        "reverted",
        "short",
        "bypass",
        "bypassed",
        "duplicate",
        "still out of spec",
        "outside spec",
        "didn't change",
        "did not change",
        "don't ",
        "do not ",
        "should be",
        "better if",
        "too close",
        "too far",
        "lost its connection",
        "disconnected",
        "broken",
        "bug",
        "failed",
        "crap",
        "fix it",
        "orient",
        "not what",
        "remaining issue",
    ];
    CUES.iter().any(|c| lower.contains(c))
}

fn select_val_episodes(episodes: &[String]) -> HashSet<String> {
    let mut val = HashSet::new();
    if episodes.len() < 4 {
        return val;
    }
    let want = ((episodes.len() as f64) * 0.10).round().max(1.0) as usize;
    let mut ranked: Vec<(u64, &String)> = episodes.iter().map(|e| (fnv1a64(e.as_bytes()), e)).collect();
    ranked.sort_by_key(|&(h, _)| h);
    for (_, ep) in ranked.into_iter().take(want) {
        val.insert(ep.clone());
    }
    val
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn write_split(dir: &Path, rows: &[(String, Value)], val_eps: &HashSet<String>) -> Result<(usize, usize), String> {
    let mut train = Vec::new();
    let mut val = Vec::new();
    for (ep, row) in rows {
        if val_eps.contains(ep) {
            val.push(row.clone());
        } else {
            train.push(row.clone());
        }
    }
    write_jsonl_atomic(&dir.join("train.jsonl"), &train)?;
    write_jsonl_atomic(&dir.join("val.jsonl"), &val)?;
    Ok((train.len(), val.len()))
}

fn write_jsonl_atomic(path: &Path, rows: &[Value]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create dir {}: {e}", parent.display()))?;
    }
    let mut buf = String::new();
    for r in rows {
        if let Ok(s) = serde_json::to_string(r) {
            buf.push_str(&s);
            buf.push('\n');
        }
    }
    let tmp = path.with_extension("jsonl.tmp");
    fs::write(&tmp, buf.as_bytes()).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    let _ = fs::remove_file(path);
    fs::rename(&tmp, path).map_err(|e| format!("rename {}: {e}", path.display()))?;
    Ok(())
}

fn write_json_pretty_atomic(path: &Path, val: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create dir {}: {e}", parent.display()))?;
    }
    let txt = serde_json::to_string_pretty(val).map_err(|e| format!("serialize json: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, txt.as_bytes()).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    let _ = fs::remove_file(path);
    fs::rename(&tmp, path).map_err(|e| format!("rename {}: {e}", path.display()))?;
    Ok(())
}

fn top_k_map(m: &BTreeMap<String, usize>, k: usize) -> Value {
    let mut pairs: Vec<(&String, &usize)> = m.iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let mut obj = Map::new();
    for (name, count) in pairs.into_iter().take(k) {
        obj.insert(name.clone(), json!(count));
    }
    Value::Object(obj)
}

fn normalize_home_paths(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Match C:\Users\<name> or C:/Users/<name> or /Users/<name> or /home/<name>
        let matched = if i + 9 < bytes.len()
            && bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && (bytes[i + 2] == b'\\' || bytes[i + 2] == b'/')
            && s[i + 3..].to_ascii_lowercase().starts_with("users")
            && bytes.get(i + 8).is_some_and(|&c| c == b'\\' || c == b'/')
        {
            Some(i + 9)
        } else if s[i..].starts_with("/Users/") {
            Some(i + 7)
        } else if s[i..].starts_with("/home/") {
            Some(i + 6)
        } else {
            None
        };
        if let Some(start_user) = matched {
            let mut j = start_user;
            while j < bytes.len()
                && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'_' | b'-' | b'.'))
            {
                j += 1;
            }
            if j > start_user {
                out.push_str("/home/user");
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

fn clean_text(s: &str, redact: bool) -> String {
    if !redact {
        return s.to_string();
    }
    normalize_home_paths(&redact_str(s))
}

fn clean_value(v: Value, redact: bool) -> Value {
    if !redact {
        return v;
    }
    match v {
        Value::String(s) => Value::String(clean_text(&s, true)),
        Value::Array(a) => Value::Array(a.into_iter().map(|x| clean_value(x, true)).collect()),
        Value::Object(m) => Value::Object(m.into_iter().map(|(k, x)| (k, clean_value(x, true))).collect()),
        other => other,
    }
}

fn clip_end(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

fn clip_middle(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes || max_bytes < 64 {
        return clip_end(s, max_bytes);
    }
    let half = (max_bytes - 32) / 2;
    let mut h_end = half;
    while h_end > 0 && !s.is_char_boundary(h_end) {
        h_end -= 1;
    }
    let mut t_start = s.len().saturating_sub(half);
    while t_start < s.len() && !s.is_char_boundary(t_start) {
        t_start += 1;
    }
    format!("{}\n...[truncated]...\n{}", &s[..h_end], &s[t_start..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::finetune::{Config, Sink, TurnStartInfo};

    #[test]
    fn materializes_sft_clean_turns_dpo_tool_use_and_rewards() {
        let dir = crate::plat::tmp::dir("ft-mat");
        let sink = Sink::new();
        let cfg = Config { enabled: true, redact: true, auto_export: false, dir: dir.to_path_buf() };
        sink.set_tools("t-pcb", &[json!({
            "name": "kicad_edit",
            "description": "Edit KiCad PCB",
            "inputSchema": {"type": "object", "properties": {"ops": {"type": "array"}}}
        })]);

        // Turn 1: introduces a DRC error then fixes it -> produces a drc_recovery DPO pair
        sink.start_turn(&cfg, TurnStartInfo {
            thread: "t-pcb", agent: "claude", model: "claude-opus-4-6", provider: "claude",
            harness: "backplane/0.16.5", project: "ddr3-board",
            system_prompt: "You are a PCB engineer.",
            user_text: "Route and length-match DDR3 lane 0.",
            tools: None, at: 1_764_538_800,
        });
        sink.on_claude_line(&cfg, "t-pcb", &json!({
            "type": "assistant",
            "message": {"content": [
                {"type": "thinking", "thinking": "First try placing U2 horizontally."},
                {"type": "tool_use", "id": "c_bad", "name": "kicad_edit", "input": {"ops": [{"move": "U2", "to": [10, 10]}]}}
            ]}
        }), 1_764_538_801);
        sink.on_claude_line(&cfg, "t-pcb", &json!({
            "type": "user",
            "message": {"content": [{"type": "tool_result", "tool_use_id": "c_bad", "is_error": false, "content": "{\"ok\":true}"}]}
        }), 1_764_538_802);
        sink.on_env_delta("t-pcb", "drc", json!({"new": ["clearance: U2 / U1"], "left": 5, "gone": 0}), 1_764_538_803);

        sink.on_claude_line(&cfg, "t-pcb", &json!({
            "type": "assistant",
            "message": {"content": [
                {"type": "thinking", "thinking": "That violated clearance. Move U2 vertically with meander margin."},
                {"type": "tool_use", "id": "c_good", "name": "kicad_edit", "input": {"ops": [{"move": "U2", "to": [10, 22]}]}}
            ]}
        }), 1_764_538_804);
        sink.on_claude_line(&cfg, "t-pcb", &json!({
            "type": "user",
            "message": {"content": [{"type": "tool_result", "tool_use_id": "c_good", "is_error": false, "content": "{\"ok\":true}"}]}
        }), 1_764_538_805);
        sink.on_env_delta("t-pcb", "drc", json!({"new": [], "left": 0, "gone": 5}), 1_764_538_806);
        sink.on_claude_line(&cfg, "t-pcb", &json!({
            "type": "assistant",
            "message": {"content": [{"type": "text", "text": "Placed U2 horizontally and routed lane 0."}]}
        }), 1_764_538_807);
        sink.on_claude_line(&cfg, "t-pcb", &json!({"type":"result","usage":{"input_tokens":500,"output_tokens":100}}), 1_764_538_808);
        sink.end_turn("t-pcb", "completed", 1_764_538_808);

        // Turn 2: human corrects orientation -> produces a human_correction DPO pair AND a clean RFT turn!
        sink.start_turn(&cfg, TurnStartInfo {
            thread: "t-pcb", agent: "claude", model: "claude-opus-4-6", provider: "claude",
            harness: "backplane/0.16.5", project: "ddr3-board",
            system_prompt: "You are a PCB engineer.",
            user_text: "Actually it would be better if you stack U2 and U3 vertically next to U1 instead of horizontally so meanders have room.",
            tools: None, at: 1_764_538_820,
        });
        sink.on_claude_line(&cfg, "t-pcb", &json!({
            "type": "assistant",
            "message": {"content": [
                {"type": "thinking", "thinking": "Stacking U2/U3 vertically gives equal bus distance and clean meander corridors."},
                {"type": "tool_use", "id": "c_stack", "name": "kicad_edit", "input": {"ops": [{"route": ["/DDR_DQ0"], "engine": "tscircuit", "mode": "tune"}]}},
            ]}
        }), 1_764_538_822);
        sink.on_claude_line(&cfg, "t-pcb", &json!({
            "type": "user",
            "message": {"content": [{"type": "tool_result", "tool_use_id": "c_stack", "is_error": false, "content": "{\"routed\":[{\"net\":\"/DDR_DQ0\",\"length\":24.1}]}"}]}
        }), 1_764_538_824);
        sink.on_env_delta("t-pcb", "drc", json!({"new": [], "left": 0, "gone": 0}), 1_764_538_825);
        sink.on_claude_line(&cfg, "t-pcb", &json!({
            "type": "assistant",
            "message": {"content": [{"type": "text", "text": "Stacked U2 and U3 vertically with clean meander corridors; DRC is 0 errors."}]}
        }), 1_764_538_826);
        sink.on_claude_line(&cfg, "t-pcb", &json!({"type":"result","usage":{"input_tokens":700,"output_tokens":140}}), 1_764_538_827);
        sink.end_turn("t-pcb", "completed", 1_764_538_827);
        sink.end_episode("t-pcb", None, 1_764_538_828);

        let st = materialize_all(&dir, true, 1_764_538_830).expect("materialize succeeded");
        assert_eq!(st.episodes_usable, 1);
        assert_eq!(st.sft_train, 1);
        assert_eq!(st.sft_thinking_train, 1);
        assert_eq!(st.sft_clean_turns_train, 1, "turn 2 is clean; turn 1 had DRC regression + human correction");
        assert_eq!(st.dpo_drc_recovery, 1);
        assert_eq!(st.dpo_human_correction, 1);
        assert_eq!(st.dpo_train, 2);
        assert_eq!(st.tool_use_train, 2, "c_good and c_stack are DRC-clean; c_bad is excluded");

        // Verify strict 1:1 tool_call_id pairing in sft/train.jsonl
        let sft_lines = read_jsonl(&dir.join("datasets/latest/sft/train.jsonl"));
        assert_eq!(sft_lines.len(), 1);
        let msgs = sft_lines[0]["messages"].as_array().unwrap();
        assert_eq!(msgs.first().unwrap()["role"], "system");
        assert_eq!(msgs.last().unwrap()["role"], "assistant");
        for w in msgs.windows(2) {
            if let Some(tcs) = w[0].get("tool_calls").and_then(Value::as_array) {
                assert_eq!(w[1]["role"], "tool");
                assert_eq!(w[1]["tool_call_id"], tcs[0]["id"]);
            }
        }
        assert!(dir.join("datasets/latest/manifest.json").exists());
    }

    #[test]
    fn synthetic_runtime_prompts_are_not_human_corrections() {
        assert!(!is_human_correction(
            "This session is being continued from a previous conversation that ran out of context. The wrong layout was fixed instead."
        ));
        assert!(!is_human_correction(
            "<sent_while_you_work> The person sent this message while you work: did it fail or get broken?"
        ));
        assert!(!is_human_correction(
            "<system-reminder>Do not forget to check for bugs.</system-reminder>"
        ));
        assert!(is_human_correction(
            "Actually it would be better if you put U2 and U7 stacked vertically next to U1 instead."
        ));
    }
}
