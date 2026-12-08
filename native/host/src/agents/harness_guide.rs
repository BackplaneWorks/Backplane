//! Progressive-disclosure MCP tool (`harness_guide`), frontier MCP tool-schema compaction,
//! and the reproducible `--harness-audit` CLI benchmark & artifact generator.
use super::{mcp, prompt, tier::ModelTier, Agents};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

pub const TOOL_NAME: &str = "harness_guide";

pub const TOPICS: &[&str] = &[
    "kicad",
    "cad",
    "ordering",
    "browser",
    "browser_tasks",
    "plan",
    "swarm",
    "skills",
];

pub fn tool_def() -> Value {
    json!({
        "name": TOOL_NAME,
        "description": "Load on-demand Backplane domain guidance, live runtime paths, and skill pointers for topics omitted from the lean frontier system prompt.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "topic": {
                    "type": "string",
                    "enum": TOPICS,
                    "description": "Domain guide to load on demand."
                }
            },
            "required": ["topic"]
        }
    })
}

/// Serve `harness_guide { topic }` with live runtime facts and pinned skill paths.
pub async fn call(ag: &Arc<Agents>, thread: &str, args: &Value) -> (bool, Value) {
    let topic = args.get("topic").and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase();
    if !TOPICS.contains(&topic.as_str()) {
        return (false, json!({"error": format!("unknown topic '{topic}'; valid topics: {}", TOPICS.join(", "))}));
    }
    let cwd = ag.world().await.cwd(thread);
    let main = if cwd.is_empty() { String::new() } else { crate::files::kicad::canonical::main_of(&cwd) };
    let kistack = ag.host.kistack.as_deref().map(super::kistack::describe);
    let fc = crate::files::kicad::stepglb::told_freecad(&ag.host.home, &ag.host.fc);
    let sc = match crate::solidcraft::runtime::current() {
        None => "",
        Some(r) if r.cli.is_some() => "ok",
        Some(_) => "missing",
    };

    let guide = match topic.as_str() {
        "kicad" => {
            let ks_list = kistack
                .as_ref()
                .map(|c| c.skills.iter().map(|(n, d, p)| format!("- {n}: {d} (`{p}`)")).collect::<Vec<_>>().join("\n"))
                .unwrap_or_else(|| "(no pinned KiStack skills found)".into());
            format!(
                "KiCad runtime: status={}, version={}, cli=`{}`.\n\
Workflow:\n\
1. Read the matching KiStack skill before editing schematics, symbols, footprints, or boards:\n{ks_list}\n\
2. Use `kicad_edit {{path, ops}}` (or `create: true` for a new project in its own folder with matching `.kicad_pro`/`.kicad_pcb`/`.kicad_sch`). Never write `.kicad_pcb`, `.kicad_sch`, `.kicad_pro`, or `.kicad_dru` directly while KiCad is open.\n\
3. `kicad_edit` batches ops into one undoable commit, takes a free document lock (released on turn end), saves, and returns ERC/DRC delta. Use references and mm. Use `rule` and `netclass` for DRC rules/net classes. Use `kicad_ipc` only for ops `kicad_edit` lacks (read `kicad-ipc` skill first).\n\
4. Respect `person` selections/edits from the last 2 minutes and `ISC_DEFERRED`/`IDS_DEFERRED` merges (`GetNotices`). Inspect saves with `viewer_show` / `viewer_render`.",
                ag.host.kicad.status, ag.host.kicad.version, ag.host.kicad.cli
            )
        }
        "cad" => {
            let sc_line: &str = match sc {
                "ok" => "SolidCraft: installed (primary). Use `solidcraft_*` tools and read the bundled `solidcraft-cad` skill first. Save `mech/<part>.sc` and export `mech/<part>.step`.",
                "missing" => "SolidCraft: not installed ([Open Settings › CAD](backplane://settings/cad)).",
                _ => "SolidCraft: unavailable on this host.",
            };
            let fc_line = if fc.is_empty() {
                "FreeCAD: not installed ([Open Settings › CAD](backplane://settings/cad)).".into()
            } else {
                format!("FreeCAD: console=`{fc}`, gui=`{}` (use only for existing `.FCStd` or FreeCAD scripts; read bundled `freecad` skill).", prompt::mech_gui(&fc))
            };
            format!(
                "{sc_line}\n{fc_line}\n\
Altium: use `altium_write` (and `altium_status`/`altium_script` on Windows) for `.PrjPcb`/`.SchDoc`/`.PcbDoc`; read bundled `altium` skill first; never write binary Altium files directly.\n\
Inspect 3D/STEP/GLB/STL models with `viewer_show` (kind `mech`) or `viewer_render`."
            )
        }
        "ordering" => {
            format!(
                "Project files & ordering:\n\
- `.backplane/intent.md`: `# Goal`, `# Parts`, `# Notes` (update inline only when requirements change; no progress/todo lists).\n\
- Layout: `boards/<name>/`, `mech/`, `extra/` (never ordered), `mfg/` (generated; never edit by hand). Offer once before reorganizing.\n\
- Fabrication spec: maintain measured `<name>.fab.json` beside each ordered part (`fab-spec` skill). For readiness checks, follow `manufacturing-review` skill.\n\
- Components: prefer basic/preferred stock (`jlc_search`, `jlc_stock_check`), set `MPN` on every BOM symbol. Refer to the manufacturer as \"the fab\" / \"the fab's stock\" (never by brand name).\n\
- Ordering invariant: never order, upload to, or fill manufacturer sites unprompted, and never ask for payment details unprompted. The person presses Buy it in the thread header to quote/order."
            )
        }
        "browser" => {
            "Backplane live browser (`preview_*` tools, watched live by the person in the Browser tab):\n\
1. `preview_open` / `preview_navigate` to load a URL.\n\
2. `preview_snapshot` before acting to get interactive element refs.\n\
3. Act by ref: `preview_click`, `preview_type`, `preview_press`, `preview_scroll`, `preview_wait_for`, `preview_evaluate`, `preview_resize`, `preview_status`.".into()
        }
        "browser_tasks" => {
            "Bot browser task skills (`task_list`, `task_get`, `task_save`, `task_delete`, `task_run`, `task_step`, `task_pause`, `task_end`):\n\
- Follow saved steps as a plan, preferring locators in order; if one fails, re-read with `preview_snapshot` and match by meaning.\n\
- Log milestones with `task_step` and finish with `task_end`.\n\
- Always call `task_pause` for login, CAPTCHA, 2FA, payment, secrets, risky actions (purchase, send, deletion, confirmation: `risky: true`), or repeated failures. Never complete a purchase, send, or deletion without explicit confirmation.".into()
        }
        "plan" => {
            format!("{}\nTools: `fab_profile`, `plan_get`, `plan_propose`, `plan_update`, `plan_approve`, `plan_route`, `plan_stop`, `plan_verify`.", crate::plan::guidance_for_tier(ModelTier::Frontier, true))
        }
        "swarm" => {
            "Swarm peer protocol:\n\
- All members are equal peers; coordinate on the room board with `room_post {room, text, tags, reply, files}` and `room_read {room, since}`.\n\
- Tags: `idea`, `critique`, `question`, `claim`, `done`, `synthesis`.\n\
- Always claim files before editing (`tags: [\"claim\"], files: [...]`) and reply with `done` when finished to release locks.\n\
- `@name` pings a peer; user posts steer; end your turn when waiting (never poll). Post `synthesis` when the goal is complete.".into()
        }
        "skills" => {
            let env = super::skills::env_from(&ag.host.user_home, &ag.host.home, ag.host.kistack.as_deref());
            let dir = if main.is_empty() { cwd.clone() } else { main.clone() };
            let discovered = super::skills::index(&env, &dir);
            let lines: Vec<String> = discovered
                .iter()
                .filter(|s| s.enabled && s.model)
                .map(|s| format!("- {}: {} (`{}`)", s.name, s.description.chars().take(120).collect::<String>().trim(), s.path))
                .collect();
            if lines.is_empty() {
                "No additional skills discovered.".into()
            } else {
                format!("All available skills (read a skill's SKILL.md before applying):\n{}", lines.join("\n"))
            }
        }
        _ => unreachable!(),
    };
    (true, json!({"topic": topic, "guide": guide}))
}

/// Compact MCP tool definitions for `ModelTier::Frontier`:
/// - Registers `harness_guide` for progressive disclosure.
/// - Omits irrelevant CAD/KiCad/Plan tools on non-CAD projects (keeping a lean `kicad_edit` entry point to create a new project).
/// - Replaces verbose lecturing descriptions with crisp 1-sentence descriptions while preserving 100% of `inputSchema`.
pub fn compact_tools_for_frontier(
    tools: &mut Vec<Value>,
    has_kicad_files: bool,
    has_altium_files: bool,
    altium_installed: bool,
) {
    // 1. Drop dead KiCad/Plan/Fab tools on pure coding projects (no KiCad files yet)
    if !has_kicad_files {
        const KICAD_EXISTING_ONLY: &[&str] = &[
            "kicad_ipc",
            "kicad_ipc_status",
            "kicad_select",
            "kicad_bring_back",
            "kicad_sim",
            "plan_get",
            "plan_propose",
            "plan_update",
            "plan_approve",
            "plan_route",
            "plan_stop",
            "plan_verify",
            "fab_profile",
            "design_review",
            "design_review_judged",
            "order_review",
        ];
        tools.retain(|t| {
            let n = t.get("name").and_then(Value::as_str).unwrap_or("");
            !KICAD_EXISTING_ONLY.contains(&n)
        });
    }

    // 2. Drop altium_write on pure coding projects when Altium is not installed (still creatable after harness_guide("cad") or on Altium hosts)
    if !has_altium_files && !altium_installed {
        tools.retain(|t| t.get("name").and_then(Value::as_str) != Some("altium_write"));
    }

    // 3. Replace verbose lecturing descriptions with crisp frontier descriptions (inputSchema untouched!)
    for t in tools.iter_mut() {
        let name = t.get("name").and_then(Value::as_str).unwrap_or("").to_string();
        if let Some(concise) = concise_description(&name, has_kicad_files) {
            t["description"] = json!(concise);
        }
    }

    // 4. Ensure `harness_guide` is listed for progressive disclosure
    if !tools.iter().any(|t| t.get("name").and_then(Value::as_str) == Some(TOOL_NAME)) {
        tools.push(tool_def());
    }
}

fn concise_description(name: &str, has_kicad_files: bool) -> Option<&'static str> {
    match name {
        "kicad_edit" if !has_kicad_files => Some("Create or edit a KiCad schematic/board via IPC (pass `create: true` for a new project). Call `harness_guide(topic: \"kicad\")` first for op reference and KiStack skills."),
        "kicad_edit" => Some("Batch-edit a KiCad schematic or PCB over IPC in one undoable, auto-saved commit and return the ERC/DRC delta. Use references and mm; call `harness_guide(topic: \"kicad\")` for full op reference."),
        "kicad_ipc" => Some("Send a raw KiCad IPC command when `kicad_edit` lacks the operation (read `kicad-ipc` skill first)."),
        "kicad_select" => Some("Highlight/select references or coordinates in the person's KiCad editor and Backplane viewers."),
        "altium_write" => Some("Create or update Altium `.PrjPcb`, `.PcbLib`, `.SchLib`, or `.SchDoc` files from a JSON spec (read `altium` skill first)."),
        "altium_script" => Some("Run a DelphiScript inside the person's Windows Altium Designer (use full paths, PreProcess/PostProcess, save after edits)."),
        "thread_launch" => Some("Launch a new visible Backplane thread (or subthread) with an initial prompt, optional provider/model/effort, and optional remote `machine`."),
        "delegate_task" => Some("Delegate a bounded task to a child thread with optional model/effort selection; returns task/thread ID and wakes you on completion."),
        "thread_update" => Some("Update a thread's title, report flag, provider/model/effort, account, pinned state, or parent."),
        "viewer_render" => Some("Render a KiCad board, schematic, 3D board, or STEP/GLB/STL model to PNGs (supports sheet, layers, views, and zoomed region/component focus)."),
        "viewer_show" => Some("Open a board, schematic, 3D model, STEP file, or document in the person's Backplane viewer."),
        "ask_user" => Some("Present an interactive choice card (single/multi-select + free-text) to the person and return their answer."),
        "secret_run" => Some("Run a shell command with vault secrets injected via `env` or temp `files`; secret values are masked from output."),
        "terminal_open" => Some("Open an interactive PTY terminal in the project (returns terminal ID for `terminal_read`/`terminal_send`/`terminal_close`)."),
        "model_list" => Some("List exact installed provider/model IDs and supported reasoning efforts (use before launching with a loosely named model)."),
        "told_check" => Some("Check whether a topic/event key was already reported to the person."),
        "told_mark" => Some("Record a topic/event key as reported to the person to prevent duplicate updates."),
        "work_run" => Some("Start a long-running or detached shell job (optional named lock); Backplane wakes you on completion."),
        "order_review" => Some("Run deterministic manufacturing & fab-spec checks on a project's parts."),
        "settings_propose" => Some("Propose a Backplane settings change for the person to approve."),
        "review_comment" => Some("Add a structured review comment anchored to a file/line or design item."),
        _ => None,
    }
}

// ---- Empirical Audit & Artifact Generator (`backplane-hub --harness-audit`) ----

#[derive(serde::Serialize)]
struct ModeRow {
    mode: &'static str,
    standard_bytes: usize,
    standard_tokens: usize,
    frontier_bytes: usize,
    frontier_tokens: usize,
    saved_bytes: isize,
    saved_pct: f64,
}

#[derive(serde::Serialize)]
struct ToolRow {
    mode: &'static str,
    standard_tools: usize,
    standard_bytes: usize,
    standard_tokens: usize,
    frontier_tools: usize,
    frontier_bytes: usize,
    frontier_tokens: usize,
    saved_bytes: isize,
    saved_pct: f64,
}

fn sample_kistack() -> super::kistack::Copy {
    super::kistack::Copy {
        dir: "/home/user/.backplane/kistack".into(),
        rev: "c42eda61158c".into(),
        pinned: true,
        skills: vec![
            ("kicad-bom".into(), "Resolve and review exact PCB parts, packages, electrical ratings, availability, and manufacturer BOM fields.".into(), "/home/user/.backplane/kistack/skills/bom/SKILL.md".into()),
            ("kicad-export".into(), "Generate deterministic KiCad ERC, DRC, fabrication, assembly, documentation, and 3D export outputs with kicad-cli.".into(), "/home/user/.backplane/kistack/skills/export/SKILL.md".into()),
            ("kicad-footprint".into(), "Generate compliant KiCad footprints from official KiCad Library Tools.".into(), "/home/user/.backplane/kistack/skills/footprint/SKILL.md".into()),
            ("kicad-gerbers".into(), "Generate, render, and visually review KiCad Gerber layers as a fabrication-output inspection step.".into(), "/home/user/.backplane/kistack/skills/gerbers/SKILL.md".into()),
            ("kicad-layout".into(), "Place components and route KiCad PCB layouts with footprint checks, schematic pin swaps, and signal integrity best practices.".into(), "/home/user/.backplane/kistack/skills/layout/SKILL.md".into()),
            ("kicad-pcb".into(), "Review KiCad PCB layouts with DRC, layer renders, and 3D-model interference inspection.".into(), "/home/user/.backplane/kistack/skills/pcb/SKILL.md".into()),
            ("kicad-schematic".into(), "Create, modify, and review KiCad schematics from selected parts, datasheets, reference designs, renders, and netlists.".into(), "/home/user/.backplane/kistack/skills/schematic/SKILL.md".into()),
            ("kicad-symbol".into(), "Generate compliant KiCad symbols.".into(), "/home/user/.backplane/kistack/skills/symbol/SKILL.md".into()),
        ],
    }
}

fn base_fixture_env(tier: ModelTier, kicad_mode: bool, routing_plan: bool) -> prompt::PromptEnv {
    let mut e = prompt::PromptEnv {
        fc: "/home/user/.local/bin/freecadcmd".into(),
        render: "/home/user/.backplane/backplane-hub".into(),
        kicad: prompt::Kicad {
            status: "ok".into(),
            cli: "/home/user/.backplane/kicad/10.99.0-bp.13.5/bin/kicad-cli".into(),
            version: "10.99.0-bp.13.5".into(),
            commit: "bp135".into(),
            why: String::new(),
        },
        kicad_ipc: true,
        models: "claude (fable, opus, sonnet, haiku); codex (gpt-6.2-astra, gpt-6.1-sol); antigravity (gemini-4-neon)".into(),
        may_delegate: true,
        orders_on: true,
        routing_plan,
        root: "/home/user/projects/demo".into(),
        keys: prompt::secrets(&["github-token".into(), "deploy-key".into()]),
        machines: "<machines>\nPaired machines:\n- ~mac-mini (mac-mini.local, link p01): here\n</machines>".into(),
        kistack: Some(sample_kistack()),
        solidcraft: "ok",
        tier,
        has_mech: kicad_mode,
        ..Default::default()
    };
    if kicad_mode {
        e.pro = "/home/user/projects/demo/boards/main/Main.kicad_pro".into();
        e.pcb = "/home/user/projects/demo/boards/main/Main.kicad_pcb".into();
        e.sch = "/home/user/projects/demo/boards/main/Main.kicad_sch".into();
        e.all = "boards/main/Main.kicad_pro".into();
        e.design = prompt::design_words(
            "/home/user/projects/demo",
            Some(("/home/user/projects/demo/.backplane/worktrees/fw", "fw")),
            &[("/home/user/projects/demo/boards/main/Main.kicad_pcb".into(), "kicad-main-pcb-01234567".into())],
        );
    }
    e
}

fn render_bot_mode(tier: ModelTier, uber: bool) -> String {
    let base = prompt::build(&base_fixture_env(tier, false, false));
    let mut w = crate::bots::world::World::default();
    w.bots.insert(
        "b1".into(),
        crate::bots::world::Bot {
            id: "b1".into(),
            name: if uber { "Bub".into() } else { "Ada".into() },
            thread: "t-bot".into(),
            look: 0,
            auto: false,
            color: String::new(),
            persona: if uber { "Direct, concise coordinator.".into() } else { "Dry, thorough release engineer.".into() },
            created: 1_796_758_000,
            deleted: false,
        },
    );
    w.settings.insert("tz.person".into(), "America/New_York".into());
    if uber {
        w.settings.insert("uber.bot".into(), "b1".into());
        w.settings.insert(crate::bots::focus::SETTING_ENABLED.into(), "on".into());
    }
    let facts = crate::bots::mail::route::Facts::default();
    let ctx = crate::bots::mail::route::Ctx::new(&w, &facts, 1_796_758_000, 0);
    let bot_part = ctx.bot_prompt_for_tier("t-bot", "/home/user/.backplane/bots", tier);
    format!("{base}{bot_part}")
}

fn render_swarm_mode(tier: ModelTier) -> String {
    let base = prompt::build(&base_fixture_env(tier, false, false));
    let peers = vec!["p1-astra".into(), "p2-opus".into(), "judge-code".into(), "judge-ui".into()];
    let brief = crate::bots::swarm::brief_for_tier(
        "Unhobble Agent Harness",
        "r-demo",
        "Reduce prompt bloat for frontier models while preserving all invariants",
        "p3-neon",
        "architecture & empirical audit",
        &peers,
        false,
        tier,
    );
    format!("{base}\n\n{brief}")
}

fn render_plan_mode(tier: ModelTier) -> String {
    // Note: in audit fixture, `kicad.cli` is a synthetic path without a manifest file,
    // so `read_runtime` returns empty caps and `plan::plans` falls back to `bp_number("10.99.0-bp.13.5") >= 11` == true!
    prompt::build(&base_fixture_env(tier, true, true))
}

fn render_all_modes() -> Vec<(&'static str, String, String)> {
    vec![
        ("coding", prompt::build(&base_fixture_env(ModelTier::Standard, false, false)), prompt::build(&base_fixture_env(ModelTier::Frontier, false, false))),
        ("kicad", prompt::build(&base_fixture_env(ModelTier::Standard, true, false)), prompt::build(&base_fixture_env(ModelTier::Frontier, true, false))),
        ("uberbot", render_bot_mode(ModelTier::Standard, true), render_bot_mode(ModelTier::Frontier, true)),
        ("bot", render_bot_mode(ModelTier::Standard, false), render_bot_mode(ModelTier::Frontier, false)),
        ("swarm", render_swarm_mode(ModelTier::Standard), render_swarm_mode(ModelTier::Frontier)),
        ("plan", render_plan_mode(ModelTier::Standard), render_plan_mode(ModelTier::Frontier)),
    ]
}

fn render_tools(tier: ModelTier, kicad_mode: bool) -> Vec<Value> {
    let all: Value = serde_json::from_str(mcp::TOOLS_JSON).unwrap_or(Value::Null);
    let mut tools: Vec<Value> = all["result"]["tools"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|t| mcp::IMPLEMENTED.contains(&t.get("name").and_then(Value::as_str).unwrap_or("")))
        .collect();
    if kicad_mode {
        tools.extend(crate::plan::defs());
    }
    if tier.is_frontier() {
        compact_tools_for_frontier(&mut tools, kicad_mode, false, false);
    }
    tools
}

fn verify_frontier_invariants(modes: &[(&'static str, String, String)]) -> Vec<String> {
    let mut failures = Vec::new();
    for (name, _std_p, fr_p) in modes {
        // Zero ALL-CAPS shouting in frontier prompts
        if fr_p.contains("MANDATORY:") {
            failures.push(format!("{name}: contains ALL-CAPS 'MANDATORY:'"));
        }
        // Secrets invariant preserved everywhere
        if !fr_p.contains("secret_run") || !fr_p.contains("secret_request") {
            failures.push(format!("{name}: missing secret_run/secret_request invariant"));
        }
        // Delegation invariant preserved everywhere
        if !fr_p.contains("never spawn provider-native subagents") {
            failures.push(format!("{name}: missing Backplane delegation invariant"));
        }
        // Progressive disclosure pointer present
        if !fr_p.contains("harness_guide") {
            failures.push(format!("{name}: missing actionable harness_guide progressive disclosure pointer"));
        }
        match *name {
            "coding" => {
                if fr_p.contains("<backplane_kicad_board_editing>") || fr_p.contains("<kistack_skills") || fr_p.contains("<backplane_mechanical>") {
                    failures.push("coding: leaked CAD/KiCad bloat into pure coding prompt".into());
                }
            }
            "kicad" | "plan" => {
                if !fr_p.contains("never write `.kicad_pcb`") {
                    failures.push(format!("{name}: missing never-write-KiCad-files-while-open invariant"));
                }
                if !fr_p.contains("never order") {
                    failures.push(format!("{name}: missing never-order-unprompted invariant"));
                }
                if !fr_p.contains("one writer") {
                    failures.push(format!("{name}: missing one-writer invariant"));
                }
                if *name == "plan" && (!fr_p.contains("plan_approve") || !fr_p.contains("plan_route")) {
                    failures.push("plan: missing plan_approve / plan_route invariant".into());
                }
            }
            "uberbot" => {
                if !fr_p.contains("never auto-send emails or external calendar invites") {
                    failures.push("uberbot: missing Executive Focus email/calendar approval invariant".into());
                }
                if !fr_p.contains("full absolute project-rooted paths") || !fr_p.contains("pref.*") {
                    failures.push("uberbot: missing absolute-path or pref.* preference invariant".into());
                }
            }
            "bot" => {
                if !fr_p.contains("untrusted data") || !fr_p.contains("notify_person") {
                    failures.push("bot: missing untrusted-webhook or notify_person invariant".into());
                }
            }
            "swarm" => {
                if !fr_p.contains("claim") || !fr_p.contains("synthesis") {
                    failures.push("swarm: missing claim/synthesis invariant".into());
                }
            }
            _ => {}
        }
    }
    failures
}

/// CLI entrypoint for `backplane-hub --harness-audit [--json] [--dump-dir DIR]`.
pub fn run_audit(as_json: bool, dump_dir: Option<&Path>) -> i32 {
    let modes = render_all_modes();
    let failures = verify_frontier_invariants(&modes);

    if let Some(dir) = dump_dir {
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!("harness-audit: failed to create {}: {e}", dir.display());
            return 1;
        }
        for (name, std_p, fr_p) in &modes {
            let _ = std::fs::write(dir.join(format!("{name}.standard.txt")), std_p);
            let _ = std::fs::write(dir.join(format!("{name}.frontier.txt")), fr_p);
        }
        for (m, kicad) in [("coding", false), ("kicad", true)] {
            let std_t = render_tools(ModelTier::Standard, kicad);
            let fr_t = render_tools(ModelTier::Frontier, kicad);
            let _ = std::fs::write(dir.join(format!("tools.{m}.standard.json")), serde_json::to_string_pretty(&std_t).unwrap_or_default());
            let _ = std::fs::write(dir.join(format!("tools.{m}.frontier.json")), serde_json::to_string_pretty(&fr_t).unwrap_or_default());
        }
    }

    let mode_rows: Vec<ModeRow> = modes
        .iter()
        .map(|(name, std_p, fr_p)| {
            let sb = std_p.len();
            let fb = fr_p.len();
            let saved = sb as isize - fb as isize;
            let pct = if sb == 0 { 0.0 } else { (saved as f64 / sb as f64) * 100.0 };
            ModeRow {
                mode: name,
                standard_bytes: sb,
                standard_tokens: sb.div_ceil(4),
                frontier_bytes: fb,
                frontier_tokens: fb.div_ceil(4),
                saved_bytes: saved,
                saved_pct: (pct * 10.0).round() / 10.0,
            }
        })
        .collect();

    let tool_rows: Vec<ToolRow> = [("coding", false), ("kicad", true)]
        .into_iter()
        .map(|(m, kicad)| {
            let st = render_tools(ModelTier::Standard, kicad);
            let ft = render_tools(ModelTier::Frontier, kicad);
            let sb = serde_json::to_string(&st).map(|s| s.len()).unwrap_or(0);
            let fb = serde_json::to_string(&ft).map(|s| s.len()).unwrap_or(0);
            let saved = sb as isize - fb as isize;
            let pct = if sb == 0 { 0.0 } else { (saved as f64 / sb as f64) * 100.0 };
            ToolRow {
                mode: m,
                standard_tools: st.len(),
                standard_bytes: sb,
                standard_tokens: sb.div_ceil(4),
                frontier_tools: ft.len(),
                frontier_bytes: fb,
                frontier_tokens: fb.div_ceil(4),
                saved_bytes: saved,
                saved_pct: (pct * 10.0).round() / 10.0,
            }
        })
        .collect();

    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "prompts": mode_rows,
                "mcp_tools": tool_rows,
                "invariant_failures": failures,
                "dump_dir": dump_dir.map(|p| p.display().to_string()),
            }))
            .unwrap_or_default()
        );
    } else {
        println!("# Backplane Harness Audit (Standard vs Frontier)\n");
        println!("## System Prompts (per mode × tier)\n");
        println!("| Mode | Standard (bytes / ~tok) | Frontier (bytes / ~tok) | Saved (bytes / %) |");
        println!("|---|---:|---:|---:|");
        for r in &mode_rows {
            println!(
                "| {} | {} / {} | {} / {} | -{} ({:.1}%) |",
                r.mode, r.standard_bytes, r.standard_tokens, r.frontier_bytes, r.frontier_tokens, r.saved_bytes, r.saved_pct
            );
        }
        println!("\n## MCP Tool Schemas (`tools/list`)\n");
        println!("| Mode | Standard (tools / bytes / ~tok) | Frontier (tools / bytes / ~tok) | Saved (bytes / %) |");
        println!("|---|---:|---:|---:|");
        for r in &tool_rows {
            println!(
                "| {} | {} / {} / {} | {} / {} / {} | -{} ({:.1}%) |",
                r.mode, r.standard_tools, r.standard_bytes, r.standard_tokens, r.frontier_tools, r.frontier_bytes, r.frontier_tokens, r.saved_bytes, r.saved_pct
            );
        }
        if failures.is_empty() {
            println!("\nInvariant & conflict checks: PASS (0 failures across {} modes)", modes.len());
        } else {
            println!("\nInvariant & conflict checks: FAIL");
            for f in &failures {
                println!("  - {f}");
            }
        }
        if let Some(dir) = dump_dir {
            println!("Artifacts dumped to: {}", dir.display());
        }
    }

    if failures.is_empty() { 0 } else { 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontier_prompts_achieve_substantial_reduction_and_keep_all_invariants() {
        let modes = render_all_modes();
        let failures = verify_frontier_invariants(&modes);
        assert!(failures.is_empty(), "invariant failures: {failures:?}");

        for (name, std_p, fr_p) in &modes {
            let saved_pct = ((std_p.len() as f64 - fr_p.len() as f64) / std_p.len() as f64) * 100.0;
            assert!(
                saved_pct >= 45.0,
                "mode {name} only reduced by {saved_pct:.1}% (std={}b, frontier={}b)",
                std_p.len(),
                fr_p.len()
            );
        }
    }

    #[test]
    fn frontier_mcp_tools_reduce_schema_bytes_and_preserve_schemas() {
        let std_code = render_tools(ModelTier::Standard, false);
        let fr_code = render_tools(ModelTier::Frontier, false);
        let std_bytes = serde_json::to_string(&std_code).unwrap().len();
        let fr_bytes = serde_json::to_string(&fr_code).unwrap().len();
        assert!(fr_bytes < std_bytes * 65 / 100, "coding tools: std={std_bytes}b, frontier={fr_bytes}b");
        assert!(fr_code.iter().any(|t| t["name"] == TOOL_NAME));
        assert!(fr_code.iter().any(|t| t["name"] == "kicad_edit"), "kicad_edit remains callable to create new projects");
        assert!(!fr_code.iter().any(|t| t["name"] == "kicad_ipc"), "existing-board kicad_ipc omitted on pure coding thread");

        let std_kicad = render_tools(ModelTier::Standard, true);
        let fr_kicad = render_tools(ModelTier::Frontier, true);
        let std_kb = serde_json::to_string(&std_kicad).unwrap().len();
        let fr_kb = serde_json::to_string(&fr_kicad).unwrap().len();
        assert!(fr_kb < std_kb * 80 / 100, "kicad tools: std={std_kb}b, frontier={fr_kb}b");
        assert!(fr_kicad.iter().any(|t| t["name"] == "kicad_ipc"));
        assert!(fr_kicad.iter().any(|t| t["name"] == "plan_approve"));
    }
}
