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
    "browser_tasks",
    "plan",
    "skills",
];

pub fn tool_def() -> Value {
    json!({
        "name": TOOL_NAME,
        "description": "Load on-demand Backplane domain guidance, live runtime paths, and skill pointers omitted from the lean frontier system prompt.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "topic": {
                    "type": "string",
                    "enum": TOPICS,
                    "description": "Topic to load: kicad (KiCad workflow + full kicad_edit ops grammar), cad (SolidCraft/FreeCAD/Altium paths & skills), ordering (fab.json/Buy it/layout/manufacturing-review), browser_tasks (saved bot browser task execution/pause protocol), plan (full corridor/plane/stackup routing floorplan rules), skills (full skill index including omitted CAD/ordering skills)."
                }
            },
            "required": ["topic"]
        }
    })
}

/// Verbatim `kicad_edit` ops reference extracted from `mcp::TOOLS_JSON` (single source of truth, never drifts).
pub fn kicad_edit_reference() -> String {
    serde_json::from_str::<Value>(mcp::TOOLS_JSON)
        .ok()
        .and_then(|v| {
            v["result"]["tools"]
                .as_array()?
                .iter()
                .find(|t| t["name"] == "kicad_edit")
                .and_then(|t| t["description"].as_str())
                .map(str::to_string)
        })
        .unwrap_or_default()
}

/// Frontier `kicad_edit` description for active KiCad threads: strips the duplicate opening KiStack sentence
/// (already in `<cad>`) and removes ALL-CAPS shouting while preserving 100% of the ops grammar.
pub fn kicad_edit_frontier_description() -> String {
    let raw = kicad_edit_reference();
    let trimmed = raw
        .find("Edit or read a KiCad")
        .map(|i| &raw[i..])
        .unwrap_or(&raw);
    trimmed
        .replace(" ONE ", " one ")
        .replace("NEVER", "never")
        .replace("ALWAYS", "always")
        .replace("MUST", "must")
}

/// Serve `harness_guide { topic }` with live runtime facts and pinned skill paths.
fn format_cad_guide(sc: &str, fc: &str, sc_skill: Option<&str>, fc_skill: Option<&str>, alt_skill: Option<&str>) -> String {
    let fmt_skill = |p: Option<&str>| p.map(|s| format!(" (`{s}`)")).unwrap_or_default();
    let sc_s = fmt_skill(sc_skill);
    let fc_s = fmt_skill(fc_skill);
    let alt_s = fmt_skill(alt_skill);
    let sc_line = match sc {
        "ok" => format!(
            "SolidCraft: installed (primary). Mechanical enclosures and 3D CAD must use SolidCraft (`solidcraft_*` MCP tools, never shell `solidcraft-cli` runs or scripts behind SolidCraft's back while it is open) after reading the bundled `solidcraft-cad` skill{sc_s}. For TypeScript Code Mode use solidcraft_run_script (dry_run:true to preview). Edit the canonical `mech/<part>.sc` in place (never create revision-suffixed copies like `*_B.sc`, `*_C.sc`, `*_v2.sc` — git and `solidcraft_checkpoint` already preserve history; only create a separate file if explicitly asked for a variant/experiment), export `mech/<part>.step` via `solidcraft_export`, and show it with `viewer_show`. Never `pip install cadquery` or write ad-hoc OpenSCAD/CadQuery/trimesh scripts unless explicitly requested."
        ),
        "missing" => "SolidCraft: not installed ([Open Settings › CAD](backplane://settings/cad)).".into(),
        _ => "SolidCraft: unavailable on this host.".into(),
    };
    let fc_line = if fc.is_empty() {
        "FreeCAD: not installed ([Open Settings › CAD](backplane://settings/cad)).".into()
    } else {
        format!("FreeCAD: console=`{fc}`, gui=`{}` (use only for existing `.FCStd` or FreeCAD scripts; read bundled `freecad` skill{fc_s}).", prompt::mech_gui(fc))
    };
    format!(
        "{sc_line}\n{fc_line}\n\
Altium: use `altium_write` (and `altium_status`/`altium_script` on Windows) for `.PrjPcb`/`.SchDoc`/`.PcbDoc`; read bundled `altium` skill{alt_s} first; never write binary Altium files directly.\n\
For photoreal PCB studio renders and interactive 3D inspection read the bundled `sexcrandr` skill and use `sexcrandr_render` / `sexcrandr_open` (`sexcrandr_status` to probe).\n\
For general 3D product shots read the bundled `blender-render` skill. Use `blender_runtime` and `blender_library`, then `blender_import`, `blender_material`, `blender_stage` and `blender_render` on exported geometry.\n\
Visual verification: must inspect 3D/STEP/GLB/STL models with `viewer_render` (PNG inspection) and `viewer_show` (kind `mech`)."
    )
}

pub async fn call(ag: &Arc<Agents>, thread: &str, args: &Value) -> (bool, Value) {
    let topic = args.get("topic").and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase();
    if !TOPICS.contains(&topic.as_str()) {
        return (false, json!({"error": format!("unknown topic '{topic}'; valid topics: {}", TOPICS.join(", "))}));
    }
    let (cwd, ipc_on) = {
        let w = ag.world().await;
        (w.cwd(thread), w.setting("kicad.ipc") != "off")
    };
    let main = if cwd.is_empty() { String::new() } else { crate::files::kicad::canonical::main_of(&cwd) };
    let kistack = ag.host.kistack.as_deref().map(super::kistack::describe);
    let fc = crate::files::kicad::stepglb::told_freecad(&ag.host.home, &ag.host.fc);
    let sc = match crate::solidcraft::runtime::current() {
        None => "",
        Some(r) if r.cli.is_some() => "ok",
        Some(_) => "missing",
    };
    let bundled_skill_path = |name: &str| -> Option<String> {
        let p = ag.host.home.join("bundled/skills").join(name).join("SKILL.md");
        p.is_file().then(|| p.to_string_lossy().into_owned())
    };

    let guide = match topic.as_str() {
        "kicad" => {
            let kicad = ag.resolved_kicad().await;
            let runtime_line = match (kicad.status.as_str(), ipc_on) {
                ("ok", true) => format!("KiCad runtime: Backplane KiCad {} (status=ok, IPC=active, cli=`{}`).", kicad.version, kicad.cli),
                ("ok", false) => format!("KiCad runtime: Backplane KiCad {} (status=ok, IPC=off — enable in Settings, cli=`{}`).", kicad.version, kicad.cli),
                ("stock", _) => format!("KiCad runtime: Stock KiCad {} (status=stock, cli=`{}`; install Backplane KiCad in Settings for IPC).", kicad.version, kicad.cli),
                ("old", _) => format!("KiCad runtime: Old Backplane KiCad {} (status=old, cli=`{}`; update to >= {} in Settings for IPC).", kicad.version, kicad.cli, prompt::min_version()),
                ("broken", _) => format!("KiCad runtime: status=broken, cli=`{}` ({}). Repair in Settings.", kicad.cli, prompt::why(&kicad.why)),
                _ => format!("KiCad runtime: status={}, version={}, cli=`{}`.", kicad.status, kicad.version, kicad.cli),
            };
            let ks_list = kistack
                .as_ref()
                .map(|c| c.skills.iter().map(|(n, d, p)| format!("- {n}: {d} (`{p}`)")).collect::<Vec<_>>().join("\n"))
                .unwrap_or_else(|| "(no pinned KiStack skills found)".into());
            let sch_cap_path = bundled_skill_path("kicad-schematic-capture")
                .map(|p| format!(" (`{p}`)"))
                .unwrap_or_default();
            let ops_ref = kicad_edit_frontier_description();
            format!(
                "{runtime_line}\n\
Mandatory KiCad Workflow:\n\
1. Before creating or editing any schematic, symbol, footprint, or PCB, read and follow the matching pinned KiStack `SKILL.md` below (use this pinned copy, never older copies under `~/.agents/skills`):\n{ks_list}\n\
2. Creating a new KiCad project must use `kicad_edit {{path, create: true, ops}}` (in its own folder with matching `.kicad_pro`/`.kicad_pcb`/`.kicad_sch`). Always inspect and edit KiCad documents via `kicad_edit` (or `kicad_ipc` only for operations it lacks). Never write `.kicad_pro`, `.kicad_sch`, `.kicad_pcb`, `.kicad_mod`, or `.kicad_dru` directly or via raw Python S-expression generator scripts. Backplane opens unopened documents automatically — never ask the person to open an editor or tab.\n\
3. Part selection, footprints, stock, and MPNs must use the `pcbparts` MCP tools (`jlc_search`, `jlc_stock_check`, `jlc_get_part`, `jlc_get_parts`, `cse_search`, `cse_get_kicad`, etc.).\n\
4. Visual verification must use `viewer_render` (PNG pixels for inspection) and `viewer_show` (display to the person). Ask before touching items or areas the person selected/edited in the last 2m (`person` field), and check `GetNotices` for `ISC_DEFERRED`/`IDS_DEFERRED` merges.\n\
5. `kicad_ipc`, `kicad_ipc_status`, and `kicad_select` are available immediately for live edits. Board-only routing/review tools (`plan_*`, `fab_profile`, `design_review`, `order_review`) are included on hardware threads.\n\
6. To draw a whole schematic from a known circuit, follow the bundled `kicad-schematic-capture` skill{sch_cap_path}: a block-local plan checked offline with `{{plan_check}}` (ERC pin types, PWR_FLAGs, overlaps, expected netlist), drawn with `{{plan_apply}}`, then `{{audit}}`, `{{nets}}` and `{{render}}`; `{{pins}}` gives any library symbol's pins and `{{localsym}}` a project copy with pin types fixed.\n\
7. Call `kicad_edit {{ops: [{{describe: true}}]}}` for the op index grouped by stage. Use `{{describe: \"<op>\"}}` in `ops` for details (`fields` inside the op object, `beside` next to it). Use `kicad_ipc {{describe: \"<query>\"}}` (or \"\") to inspect protobuf commands, fields, and enums offline — never run `strings` on KiCad binaries or guess undocumented fields. Use `{{stackup: ...}}` for physical layer stackups/fab presets, `{{lib_table: ...}}` to manage `sym-lib-table`/`fp-lib-table` (never hand-write or `sed` lib-tables), and `{{lib_items}}`/`{{lib_item}}`/`{{lib_save}}`/`{{lib_import}}` for live plugin/stock library inspection, save, and vendor/EasyEDA import.\n\n\
## Complete `kicad_edit` Op Reference\n{ops_ref}"
            )
        }
        "cad" => {
            let sc_skill = bundled_skill_path("solidcraft-cad");
            let fc_skill = bundled_skill_path("freecad");
            let alt_skill = bundled_skill_path("altium");
            format_cad_guide(sc, &fc, sc_skill.as_deref(), fc_skill.as_deref(), alt_skill.as_deref())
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
        "browser_tasks" => {
            "Bot browser task skills (`task_list`, `task_get`, `task_save`, `task_delete`, `task_run`, `task_step`, `task_pause`, `task_end`):\n\
- Follow saved steps as a plan, preferring locators in order; if one fails, re-read with `preview_snapshot` and match by meaning.\n\
- Log milestones with `task_step` and finish with `task_end`.\n\
- Always call `task_pause` for login, CAPTCHA, 2FA, payment, secrets, risky actions (purchase, send, deletion, confirmation: `risky: true`), or repeated failures. Never complete a purchase, send, or deletion without explicit confirmation.".into()
        }
        "plan" => {
            format!(
                "Full routing floorplanner rules (corridors, planes, placements, stackup):\n{}\n\
Tools: `fab_profile`, `plan_get`, `plan_propose`, `plan_update`, `plan_approve`, `plan_route`, `plan_stop`, `plan_verify`.",
                crate::plan::guidance()
            )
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
/// - On non-KiCad projects, omits existing-board KiCad/Plan tools and replaces `kicad_edit`'s 10KB description with a concise pointer to `harness_guide("kicad")` (which returns the full verbatim op reference).
/// - On active KiCad projects, preserves `kicad_edit`'s full op reference intact so frontier threads can call it on turn 1 with zero loss.
/// - On mech-only projects (`has_mech`), preserves `fab_profile`, `order_review`, `design_review`, and `design_review_judged`.
/// - Compacts verbose multi-paragraph descriptions while keeping every non-obvious gotcha and 100% of `inputSchema`.
pub fn compact_tools_for_frontier(
    tools: &mut Vec<Value>,
    has_kicad_files: bool,
    has_altium_files: bool,
    has_mech: bool,
    altium_installed: bool,
) {
    let has_cad = has_kicad_files || has_altium_files || has_mech;

    // 1. Drop board-only routing-plan / simulation / bring-back tools when no KiCad files exist yet.
    // Keep small KiCad entry tools (`kicad_edit`, `kicad_ipc`, `kicad_ipc_status`, `kicad_select`) listed so mid-session `kicad_edit(create: true)` works seamlessly without needing `tools/list_changed`.
    if !has_kicad_files {
        const KICAD_BOARD_ONLY: &[&str] = &[
            "kicad_bring_back",
            "kicad_sim",
            "plan_get",
            "plan_propose",
            "plan_update",
            "plan_approve",
            "plan_route",
            "plan_stop",
            "plan_verify",
        ];
        tools.retain(|t| {
            let n = t.get("name").and_then(Value::as_str).unwrap_or("");
            !KICAD_BOARD_ONLY.contains(&n)
        });
    }

    // 2. Drop fab/design/order review tools only when there are NO CAD files at all (mech-only projects keep them!)
    if !has_cad {
        const CAD_FAB_ONLY: &[&str] = &[
            "fab_profile",
            "design_review",
            "design_review_judged",
            "gerber_verify",
            "order_review",
        ];
        tools.retain(|t| {
            let n = t.get("name").and_then(Value::as_str).unwrap_or("");
            if n.starts_with("blender_") {
                return matches!(n, "blender_library" | "blender_runtime");
            }
            if n.starts_with("sexcrandr_") {
                return n == "sexcrandr_status";
            }
            !CAD_FAB_ONLY.contains(&n)
        });
    }

    // 3. Drop altium_write on pure coding projects when Altium is not installed
    if !has_altium_files && !altium_installed {
        tools.retain(|t| t.get("name").and_then(Value::as_str) != Some("altium_write"));
    }

    shorten(tools, has_kicad_files);

    // 5. Ensure `harness_guide` is listed for progressive disclosure
    if !tools.iter().any(|t| t.get("name").and_then(Value::as_str) == Some(TOOL_NAME)) {
        tools.push(tool_def());
    }
}

pub(super) fn shorten(tools: &mut [Value], has_kicad_files: bool) {
    // 4. Compact verbose descriptions while preserving every non-obvious gotcha and 100% of `inputSchema`
    for t in tools.iter_mut() {
        let name = t.get("name").and_then(Value::as_str).unwrap_or("").to_string();
        if name == "kicad_edit" && has_kicad_files {
            t["description"] = json!(kicad_edit_frontier_description());
        } else if let Some(concise) = concise_description(&name, has_kicad_files) {
            t["description"] = json!(concise);
        }
    }
}

fn concise_description(name: &str, has_kicad_files: bool) -> Option<&'static str> {
    match name {
        // On non-KiCad projects, stub kicad_edit to save 10KB and point to harness_guide("kicad") which serves the full ops reference.
        "kicad_edit" if !has_kicad_files => Some("Create or edit a KiCad schematic/board via IPC (pass `create: true` for a new project, `import: \"<file>\"` with `path: \"<root>/boards/<name>/<name>.kicad_pro\"` to bring a JLC EDA / EasyEDA (.epro, .epro2, .json, .zip) or other tool's design in as a new project through KiCad's own importer, or `ops: [{describe: true}]` offline). Call `harness_guide(topic: \"kicad\")` first for the complete ops grammar and KiStack skills."),
        "kicad_ipc" => Some("Discover (`{describe: \"\" | \"<query>\"}`, offline, no `path`/`type` needed) or send one raw protobuf command to KiCad IPC when `kicad_edit` lacks it (read `kicad-ipc` skill first). Pass explicit KIIDs from `GetItems`, wrap edits in `BeginCommit`/`EndCommit` + `SaveDocument` (`save: false` to batch). Backplane opens unopened docs automatically; never ask the person to open one."),
        "kicad_ipc_status" => Some("Check KiCad IPC status, runtime version, and available capabilities for a project's board or schematic."),
        "kicad_select" => Some("Highlight/select parts, nets, or pins in the person's KiCad editor and Backplane viewers; reports `found` and `not_found`."),
        "altium_write" => Some("Create or update Altium `.PrjPcb`, `.PcbLib`, `.SchLib`, or `.SchDoc` files from a JSON spec (read `altium` skill first)."),
        "altium_script" => Some("Run a DelphiScript inside the person's running Altium Designer (Windows only). Call `Emit(S)` to print output (only `Emit(S)` lines are returned). Wrap edits in `PreProcess`/`PostProcess` and save documents so Backplane viewers update."),
        "thread_launch" => Some("Launch a continuing subthread (optional provider/model/effort/speed, remote `machine`). Reports arrive automatically on turn end or ask (end turn instead of polling; `report: false` disables). Use `subthread: false` only when explicitly requested. Bots must pass `project`; call `model_list` for loose model names."),
        "delegate_task" => Some("Delegate one bounded task to a child thread (sees only `prompt`, no parent history; inherits Backplane skills so name a skill rather than pasting it). Result wakes this thread on completion; call `model_list` for loose model names."),
        "thread_update" => Some("Update a thread's title, report flag, provider/model/effort, account, pinned state, or parent. Sends no message and rejects provider/model/effort changes while a turn is running."),
        "viewer_render" => Some("Render a KiCad board, schematic, 3D board, or STEP/GLB/STL model to PNGs for your own visual inspection (supports sheet, layers, 3D views, and zoomed component/region focus)."),
        "viewer_show" => Some("Show a file in the user's Backplane viewer panel (displays to the user and returns UI state, NOT image pixels — use `viewer_render` or pass `render: true` for PNG pixels). Follows `.kicad_pcb` (Board/3d), `.kicad_sch` (Schematic), and `.step`/`.stp`/`.glb` (Mech) live."),
        "ask_user" => Some("Present an interactive choice card (single/multi-select + free-text) across desktop/web/mobile and wake this thread with the answer. End the turn while waiting."),
        "secret_run" => Some("Run a shell command with vault secrets injected via `env` or private temp `files` (prefer `files` over `$VAR` on a command line); secret values are masked from output."),
        "terminal_open" => Some("Open a visible interactive terminal in the person's chat so they can see and type into it (e.g. for a TUI, picker, or interactive prompt); returns terminal ID for `terminal_read`/`terminal_send`/`terminal_close`."),
        "model_list" => Some("List exact installed provider/model IDs and supported reasoning efforts (call before launching with a loosely named model)."),
        "told_check" => Some("Check whether a topic/event key was already reported to the person."),
        "told_mark" => Some("Record a topic/event key as reported to the person to prevent duplicate updates."),
        "work_run" => Some("Start a long-running or detached shell job (optional named lock); Backplane wakes you on completion."),
        "order_review" => Some("Manufacturing review: `gate` (buy thread pre-export check), `check` (state none/stale/current + verdict/issues), or `record` (save verdict ok/issues + summary after review)."),
        "gerber_verify" => Some("Exact integer-nanometre Gerber/Excellon-to-netlist isomorphism check (spanning-forest & Farkas certificates): reports certified/failed/inconclusive verdict, exact nm coordinates, net names, short chains, open gaps, ties, and missing pads."),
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

fn base_fixture_env(tier: ModelTier, kicad_mode: bool, routing_plan: bool, is_bot: bool) -> prompt::PromptEnv {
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
        is_bot,
        ..Default::default()
    };
    if kicad_mode {
        e.pro = "/home/user/projects/demo/boards/main/Main.kicad_pro".into();
        e.pcb = "/home/user/projects/demo/boards/main/Main.kicad_pcb".into();
        e.sch = "/home/user/projects/demo/boards/main/Main.kicad_sch".into();
        e.all = "boards/main/Main.kicad_pro".into();
        let locks = [("/home/user/projects/demo/boards/main/Main.kicad_pcb".into(), "kicad-main-pcb-01234567".into())];
        e.design = if tier.is_frontier() {
            prompt::design_words_frontier("/home/user/projects/demo", Some(("/home/user/projects/demo/.backplane/worktrees/fw", "fw")), &locks)
        } else {
            prompt::design_words("/home/user/projects/demo", Some(("/home/user/projects/demo/.backplane/worktrees/fw", "fw")), &locks)
        };
    }
    e
}

fn render_bot_mode(tier: ModelTier, uber: bool) -> String {
    let base = prompt::build(&base_fixture_env(tier, false, false, true));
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
    let base = prompt::build(&base_fixture_env(tier, false, false, false));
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
    prompt::build(&base_fixture_env(tier, true, true, false))
}

fn render_all_modes() -> Vec<(&'static str, String, String)> {
    vec![
        ("coding", prompt::build(&base_fixture_env(ModelTier::Standard, false, false, false)), prompt::build(&base_fixture_env(ModelTier::Frontier, false, false, false))),
        ("kicad", prompt::build(&base_fixture_env(ModelTier::Standard, true, false, false)), prompt::build(&base_fixture_env(ModelTier::Frontier, true, false, false))),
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
        compact_tools_for_frontier(&mut tools, kicad_mode, false, kicad_mode, false);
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
                if !fr_p.contains(".backplane/intent.md") {
                    failures.push("coding: missing .backplane/intent.md invariant".into());
                }
            }
            "kicad" | "plan" => {
                if !fr_p.contains("never write `.kicad_pcb`") {
                    failures.push(format!("{name}: missing never-write-KiCad-files-while-open invariant"));
                }
                if !fr_p.contains("Never order") && !fr_p.contains("never order") {
                    failures.push(format!("{name}: missing never-order-unprompted invariant"));
                }
                if !fr_p.contains("one writer") || !fr_p.contains("never ask the person to open") || !fr_p.contains("ask before touching") {
                    failures.push(format!("{name}: missing one-writer / never-ask-open / ask-before-touching invariant"));
                }
                if !fr_p.contains(".backplane/intent.md") {
                    failures.push(format!("{name}: missing .backplane/intent.md invariant"));
                }
                if *name == "plan" && (!fr_p.contains("plan_approve") || !fr_p.contains("plan_route")) {
                    failures.push("plan: missing plan_approve / plan_route invariant".into());
                }
            }
            "uberbot" => {
                if !fr_p.contains("never auto-send emails or external calendar invites") {
                    failures.push("uberbot: missing Executive Focus email/calendar approval invariant".into());
                }
                if !fr_p.contains("full absolute project-rooted paths") || !fr_p.contains("pref.*") || !fr_p.contains("30 minutes") {
                    failures.push("uberbot: missing absolute-path, pref.*, or 30-minute batching invariant".into());
                }
                if fr_p.contains("omitted on coding projects") {
                    failures.push("uberbot: coding-project wording leaked into bot prompt".into());
                }
            }
            "bot" => {
                if !fr_p.contains("untrusted data") || !fr_p.contains("notify_person") {
                    failures.push("bot: missing untrusted-webhook or notify_person invariant".into());
                }
                if fr_p.contains("omitted on coding projects") {
                    failures.push("bot: coding-project wording leaked into bot prompt".into());
                }
            }
            "swarm" => {
                if !fr_p.contains("claim") || !fr_p.contains("synthesis") || !fr_p.contains("pauses the swarm") {
                    failures.push("swarm: missing claim/synthesis/chatter-pause invariant".into());
                }
            }
            _ => {}
        }
    }
    failures
}

/// Parse top-level `<tag>` / `# Heading` sections from a rendered prompt for per-section byte auditing.
fn section_breakdown(prompt: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    for block in prompt.split("\n\n") {
        let b = block.trim();
        if b.is_empty() { continue }
        let label = if let Some(rest) = b.strip_prefix('<') {
            let tag: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            if tag.is_empty() { "text".into() } else { format!("<{tag}>") }
        } else if let Some(first) = b.lines().next() {
            first.chars().take(32).collect()
        } else {
            "text".into()
        };
        out.push((label, b.len()));
    }
    out
}

/// Measure a full assembled turn through `context::Prompt::build_scoped_tiered` (base prompt + repo instructions + skill index)
/// on a realistic temporary workspace with bundled CAD/ordering + general skills, using the SAME model ID (`gpt-6.2-astra`)
/// and varying ONLY the tier so skill selection is held constant.
fn measure_full_assembled_turn() -> (usize, usize) {
    let dir = crate::plat::tmp::dir("harness-audit-full");
    let home = dir.join("home");
    let hub = dir.join("hub");
    let repo = dir.join("repo");
    let _ = std::fs::create_dir_all(&home);
    let _ = std::fs::create_dir_all(repo.join(".backplane"));
    let _ = std::fs::write(repo.join(".git"), "");
    let sentinel = "Run cargo test before landing.";
    let _ = std::fs::write(repo.join(".backplane/instructions.md"), format!("# Repo Rules\n{sentinel}\n"));
    let _ = super::bundled::install_with_disabled(&hub, &[]);
    let env = super::skills::env_from(&home.to_string_lossy(), &hub, None);
    let cwd = repo.to_string_lossy().into_owned();
    let std_base = prompt::build(&base_fixture_env(ModelTier::Standard, false, false, false));
    let fr_base = prompt::build(&base_fixture_env(ModelTier::Frontier, false, false, false));
    let std_full = super::context::Prompt::build_scoped_tiered(
        std_base, &env, &cwd, "codex", "gpt-6.2-astra", "", "", false, super::context::ClaudeFiles::default(), ModelTier::Standard, true,
    ).text();
    let fr_full = super::context::Prompt::build_scoped_tiered(
        fr_base, &env, &cwd, "codex", "gpt-6.2-astra", "", "", false, super::context::ClaudeFiles::default(), ModelTier::Frontier, false,
    ).text();
    assert!(std_full.contains(sentinel) && fr_full.contains(sentinel), "repo instructions sentinel must survive both tiers");
    let _ = std::fs::remove_dir_all(&dir);
    (std_full.len(), fr_full.len())
}

struct LiveCapture {
    std_prompt: String,
    fr_prompt: String,
    std_tools: Vec<Value>,
    fr_tools: Vec<Value>,
    guide_kicad_bytes: usize,
}

/// Real temp-hub capture: spins up `Hub` + `Agents` + `Mcp` on a temp home, creates one coding thread
/// (`codex/gpt-6.2-astra`), and captures actual `Agents::prompt_for` + `Mcp::list_tools` for Standard vs Frontier
/// by toggling only `harness.tier`, plus verifies live `harness_guide { topic: "kicad" }` dispatch.
async fn capture_live_turn() -> Result<LiveCapture, String> {
    use crate::hub::{Cfg, Hub};
    let dir = crate::plat::tmp::dir("harness-audit-live");
    let home = dir.join("home");
    let work = dir.join("work");
    std::fs::create_dir_all(&home).map_err(|e| format!("mkdir home: {e}"))?;
    std::fs::create_dir_all(work.join(".backplane")).map_err(|e| format!("mkdir work: {e}"))?;
    std::fs::write(work.join(".git"), "").map_err(|e| format!("write .git: {e}"))?;
    std::fs::write(work.join("Cargo.toml"), "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n").map_err(|e| format!("write Cargo.toml: {e}"))?;
    std::fs::write(work.join(".backplane/instructions.md"), "# Repo Rules\nRun cargo test before landing.\n")
        .map_err(|e| format!("write instructions: {e}"))?;
    let _ = super::bundled::install_with_disabled(&home, &[]);
    let th = "t-live-audit";
    let log = format!(
        "{{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"live\",\"root\":{},\"at\":1700000000}}\n\
         {{\"$\":\"ThreadCreated\",\"id\":\"{th}\",\"project\":\"p1\",\"title\":\"Live Audit\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"codex\",\"model\":\"gpt-6.2-astra\",\"at\":1700000001}}\n",
        serde_json::to_string(&work.to_string_lossy()).unwrap()
    );
    std::fs::write(home.join("events.jsonl"), log).map_err(|e| format!("write events: {e}"))?;
    struct NoopPresenter;
    impl crate::presenter::Presenter for NoopPresenter {
        fn name(&self) -> &'static str { "audit" }
        fn fold<'a>(&'a self, _frame: &'a Value) -> crate::presenter::Fut<'a, ()> { Box::pin(async { Ok(()) }) }
        fn view<'a>(&'a self, _params: &'a Value) -> crate::presenter::Fut<'a, Value> { Box::pin(async { Ok(json!({})) }) }
        fn ping(&self) -> crate::presenter::Fut<'_, ()> { Box::pin(async { Ok(()) }) }
    }
    let hub = Hub::start(
        Cfg { home: home.clone(), version: "0.1.0-audit".into(), commit: "audit".into(), listen: "127.0.0.1:0".into(), os: std::env::consts::OS.into(), arch: std::env::consts::ARCH.into() },
        Arc::new(NoopPresenter),
    ).await.map_err(|e| format!("hub start: {e:#}"))?;
    let ag = Agents::start_with(hub.clone(), super::proc::Cli::standin(&work)).await.map_err(|e| format!("agents start: {e:#}"))?;
    let mcp_srv = ag.mcp.get().ok_or("mcp server not started")?;
    let cwd = work.to_string_lossy().into_owned();

    // 1. Standard tier (forced via harness.tier=standard on codex/gpt-6.2-astra)
    hub.commit(&json!({"$":"SettingSet","key":super::tier::SETTING_TIER,"value":"standard","at":1700000002})).await.map_err(|e| format!("{e:#}"))?;
    let std_prompt = ag.prompt_for(th, &cwd).await;
    let std_tools = mcp_srv.list_tools(&ag, th).await;

    // 2. Frontier tier (forced via harness.tier=frontier on the exact same thread & model)
    hub.commit(&json!({"$":"SettingSet","key":super::tier::SETTING_TIER,"value":"frontier","at":1700000003})).await.map_err(|e| format!("{e:#}"))?;
    let fr_prompt = ag.prompt_for(th, &cwd).await;
    let fr_tools = mcp_srv.list_tools(&ag, th).await;

    // 3. Verify live progressive disclosure call: harness_guide(topic: "kicad")
    let (ok, guide_val) = call(&ag, th, &json!({"topic": "kicad"})).await;
    if !ok { return Err(format!("harness_guide(kicad) failed: {guide_val}")) }
    let guide_kicad_bytes = guide_val["guide"].as_str().map_or(0, str::len);

    ag.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
    Ok(LiveCapture { std_prompt, fr_prompt, std_tools, fr_tools, guide_kicad_bytes })
}

/// CLI entrypoint for `backplane-hub --harness-audit [--json] [--dump-dir DIR]`.
pub async fn run_audit(as_json: bool, dump_dir: Option<&Path>) -> i32 {
    let modes = render_all_modes();
    let failures = verify_frontier_invariants(&modes);
    let (full_std_b, full_fr_b) = measure_full_assembled_turn();
    let full_saved = full_std_b as isize - full_fr_b as isize;
    let full_pct = if full_std_b == 0 { 0.0 } else { (full_saved as f64 / full_std_b as f64) * 100.0 };
    let live = match capture_live_turn().await {
        Ok(c) => c,
        Err(e) => {
            eprintln!("harness-audit: live temp-hub capture failed: {e}");
            return 1;
        }
    };
    let live_std_tb = serde_json::to_string(&live.std_tools).map(|s| s.len()).unwrap_or(0);
    let live_fr_tb = serde_json::to_string(&live.fr_tools).map(|s| s.len()).unwrap_or(0);

    if let Some(dir) = dump_dir {
        let write_art = |path: std::path::PathBuf, body: &str| -> Result<(), String> {
            std::fs::write(&path, body).map_err(|e| format!("harness-audit: failed to write {}: {e}", path.display()))
        };
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!("harness-audit: failed to create {}: {e}", dir.display());
            return 1;
        }
        for (name, std_p, fr_p) in &modes {
            if let Err(e) = write_art(dir.join(format!("{name}.standard.txt")), std_p)
                .and_then(|_| write_art(dir.join(format!("{name}.frontier.txt")), fr_p))
            {
                eprintln!("{e}");
                return 1;
            }
        }
        for (m, kicad) in [("coding", false), ("kicad", true)] {
            let std_t = render_tools(ModelTier::Standard, kicad);
            let fr_t = render_tools(ModelTier::Frontier, kicad);
            let std_s = serde_json::to_string_pretty(&std_t).unwrap_or_default();
            let fr_s = serde_json::to_string_pretty(&fr_t).unwrap_or_default();
            if let Err(e) = write_art(dir.join(format!("tools.{m}.standard.json")), &std_s)
                .and_then(|_| write_art(dir.join(format!("tools.{m}.frontier.json")), &fr_s))
            {
                eprintln!("{e}");
                return 1;
            }
        }
        if let Err(e) = write_art(dir.join("live.coding.standard.txt"), &live.std_prompt)
            .and_then(|_| write_art(dir.join("live.coding.frontier.txt"), &live.fr_prompt))
            .and_then(|_| write_art(dir.join("live.tools.standard.json"), &serde_json::to_string_pretty(&live.std_tools).unwrap_or_default()))
            .and_then(|_| write_art(dir.join("live.tools.frontier.json"), &serde_json::to_string_pretty(&live.fr_tools).unwrap_or_default()))
        {
            eprintln!("{e}");
            return 1;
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

    let all_sections: Vec<(&'static str, Vec<(String, usize)>)> = modes
        .iter()
        .map(|(name, _, fr_p)| (*name, section_breakdown(fr_p)))
        .collect();

    let live_p_saved = live.std_prompt.len() as isize - live.fr_prompt.len() as isize;
    let live_p_pct = if live.std_prompt.is_empty() { 0.0 } else { (live_p_saved as f64 / live.std_prompt.len() as f64) * 100.0 };
    let live_t_saved = live_std_tb as isize - live_fr_tb as isize;
    let live_t_pct = if live_std_tb == 0 { 0.0 } else { (live_t_saved as f64 / live_std_tb as f64) * 100.0 };

    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "base_prompts": mode_rows,
                "full_assembled_coding_turn": {
                    "model": "codex/gpt-6.2-astra",
                    "standard_bytes": full_std_b,
                    "standard_tokens": full_std_b.div_ceil(4),
                    "frontier_bytes": full_fr_b,
                    "frontier_tokens": full_fr_b.div_ceil(4),
                    "saved_bytes": full_saved,
                    "saved_pct": (full_pct * 10.0).round() / 10.0,
                },
                "live_temp_hub_capture": {
                    "model": "codex/gpt-6.2-astra",
                    "prompt_standard_bytes": live.std_prompt.len(),
                    "prompt_frontier_bytes": live.fr_prompt.len(),
                    "prompt_saved_pct": (live_p_pct * 10.0).round() / 10.0,
                    "tools_standard_count": live.std_tools.len(),
                    "tools_standard_bytes": live_std_tb,
                    "tools_frontier_count": live.fr_tools.len(),
                    "tools_frontier_bytes": live_fr_tb,
                    "tools_saved_pct": (live_t_pct * 10.0).round() / 10.0,
                    "harness_guide_kicad_bytes": live.guide_kicad_bytes,
                },
                "mcp_tools_fixture": tool_rows,
                "sections_frontier": all_sections.iter().map(|(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<String, Value>>(),
                "invariant_failures": failures,
                "dump_dir": dump_dir.map(|p| p.display().to_string()),
            }))
            .unwrap_or_default()
        );
    } else {
        println!("# Backplane Harness Audit (Standard vs Frontier)\n");
        println!("## Backplane Base Prompts (`prompt::build`, per mode × tier)\n");
        println!("| Mode | Standard (bytes / ~tok) | Frontier (bytes / ~tok) | Saved (bytes / %) |");
        println!("|---|---:|---:|---:|");
        for r in &mode_rows {
            println!(
                "| {} | {} / {} | {} / {} | -{} ({:.1}%) |",
                r.mode, r.standard_bytes, r.standard_tokens, r.frontier_bytes, r.frontier_tokens, r.saved_bytes, r.saved_pct
            );
        }
        println!("\n## Full Assembled Coding Turn (`context::Prompt::build_scoped_tiered`, same model `codex/gpt-6.2-astra`)\n");
        println!("| Mode | Standard (bytes / ~tok) | Frontier (bytes / ~tok) | Saved (bytes / %) |");
        println!("|---|---:|---:|---:|");
        println!(
            "| coding (full assembled) | {} / {} | {} / {} | -{} ({:.1}%) |",
            full_std_b, full_std_b.div_ceil(4), full_fr_b, full_fr_b.div_ceil(4), full_saved, full_pct
        );
        println!("\n## Live Temp-Hub Capture (`Agents::prompt_for` + HTTP `tools/list`, same model `codex/gpt-6.2-astra`)\n");
        println!("| Payload | Standard (bytes / ~tok) | Frontier (bytes / ~tok) | Saved (bytes / %) |");
        println!("|---|---:|---:|---:|");
        println!(
            "| live prompt (`prompt_for`) | {} / {} | {} / {} | -{} ({:.1}%) |",
            live.std_prompt.len(), live.std_prompt.len().div_ceil(4), live.fr_prompt.len(), live.fr_prompt.len().div_ceil(4), live_p_saved, live_p_pct
        );
        println!(
            "| live MCP `tools/list` ({} → {} tools) | {} / {} | {} / {} | -{} ({:.1}%) |",
            live.std_tools.len(), live.fr_tools.len(), live_std_tb, live_std_tb.div_ceil(4), live_fr_tb, live_fr_tb.div_ceil(4), live_t_saved, live_t_pct
        );
        println!("Live `tools/call(harness_guide {{topic: \"kicad\"}})` returned {} bytes (includes full `kicad_edit` ops grammar).", live.guide_kicad_bytes);
        println!("\n## Active Frontier Sections (all 6 modes, bytes)\n");
        for (name, secs) in &all_sections {
            println!("- **{name}:** {}", secs.iter().map(|(k, v)| format!("{k}={v}B")).collect::<Vec<_>>().join(", "));
        }
        println!("\n## MCP Tool Schemas (`mcp::TOOLS_JSON` fixture baseline)\n");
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
        assert!(fr_bytes < std_bytes * 70 / 100, "coding tools: std={std_bytes}b, frontier={fr_bytes}b");
        assert!(fr_code.iter().any(|t| t["name"] == TOOL_NAME));
        assert!(fr_code.iter().any(|t| t["name"] == "kicad_edit"), "kicad_edit remains callable to create new projects");
        assert!(fr_code.iter().any(|t| t["name"] == "kicad_ipc"), "kicad_ipc entry tool stays listed for mid-session create");
        assert!(fr_code.iter().any(|t| t["name"] == "kicad_select"), "kicad_select entry tool stays listed for mid-session create");
        assert!(!fr_code.iter().any(|t| t["name"] == "kicad_bring_back"), "board-only tool omitted on pure coding thread");
        assert!(!TOPICS.contains(&"browser") && !TOPICS.contains(&"swarm"), "dead topics removed from harness_guide enum");

        let std_kicad = render_tools(ModelTier::Standard, true);
        let fr_kicad = render_tools(ModelTier::Frontier, true);
        let std_kb = serde_json::to_string(&std_kicad).unwrap().len();
        let fr_kb = serde_json::to_string(&fr_kicad).unwrap().len();
        assert!(fr_kb < std_kb, "kicad tools should still shrink: std={std_kb}b, frontier={fr_kb}b");
        assert!(fr_kicad.iter().any(|t| t["name"] == "kicad_ipc"));
        assert!(fr_kicad.iter().any(|t| t["name"] == "plan_approve"));
        // On active KiCad projects, kicad_edit keeps its full ops grammar intact without duplicate KiStack lead or ALL-CAPS shouting
        let ke = fr_kicad.iter().find(|t| t["name"] == "kicad_edit").unwrap();
        let ke_desc = ke["description"].as_str().unwrap();
        assert!(ke_desc.contains("import_netlist") && ke_desc.contains("person_seen"), "kicad_edit on active KiCad project must retain full ops grammar");
        assert!(!ke_desc.starts_with("Before creating or editing"), "duplicate KiStack lead should be trimmed from kicad_edit");
        assert!(!ke_desc.contains(" ONE ") && !ke_desc.contains("NEVER"), "ALL-CAPS shouting should be trimmed from kicad_edit");
        // Verbatim kicad_edit_reference() matches TOOLS_JSON for progressive disclosure on coding projects
        assert!(kicad_edit_reference().contains("import_netlist") && kicad_edit_reference().contains("person_seen"));
        // Mech-only projects retain fab/order/design review tools (added at runtime by ToolSets / settings::order::listed),
        // while pure coding projects drop them.
        let mut mech_tools = render_tools(ModelTier::Standard, false);
        mech_tools.push(json!({"name": "order_review", "description": "order review", "inputSchema": {"type": "object"}}));
        mech_tools.push(json!({"name": "fab_profile", "description": "fab profile", "inputSchema": {"type": "object"}}));
        let mut coding_with_order = mech_tools.clone();
        compact_tools_for_frontier(&mut mech_tools, false, false, true, false);
        assert!(mech_tools.iter().any(|t| t["name"] == "order_review"), "mech-only project must retain order_review");
        assert!(mech_tools.iter().any(|t| t["name"] == "fab_profile"), "mech-only project must retain fab_profile");
        compact_tools_for_frontier(&mut coding_with_order, false, false, false, false);
        assert!(!coding_with_order.iter().any(|t| t["name"] == "order_review"), "pure coding project omits order_review");
        assert!(!coding_with_order.iter().any(|t| t["name"] == "fab_profile"), "pure coding project omits fab_profile");
        // Non-obvious tool gotchas preserved accurately
        let vs = fr_code.iter().find(|t| t["name"] == "viewer_show").unwrap()["description"].as_str().unwrap();
        assert!(vs.contains("NOT image pixels"));
        let rc = fr_code.iter().find(|t| t["name"] == "review_comment").unwrap()["description"].as_str().unwrap();
        assert!(rc.contains("x, y in mm"));
        let sp = fr_code.iter().find(|t| t["name"] == "settings_propose").unwrap()["description"].as_str().unwrap();
        assert!(sp.contains("settings_inspect") && sp.contains("credentials"));
        let to = fr_code.iter().find(|t| t["name"] == "terminal_open").unwrap()["description"].as_str().unwrap();
        assert!(to.contains("person's chat"));
        let ks = fr_code.iter().find(|t| t["name"] == "kicad_select").unwrap()["description"].as_str().unwrap();
        assert!(ks.contains("parts, nets, or pins") && ks.contains("not_found"));
        let tu = fr_code.iter().find(|t| t["name"] == "thread_update").unwrap()["description"].as_str().unwrap();
        assert!(tu.contains("Sends no message") && tu.contains("running"));
        let sr = fr_code.iter().find(|t| t["name"] == "secret_run").unwrap()["description"].as_str().unwrap();
        assert!(sr.contains("prefer `files`"));
        let kis = fr_code.iter().find(|t| t["name"] == "kicad_ipc_status").unwrap()["description"].as_str().unwrap();
        assert!(kis.len() < 120 && !kis.contains("BeginCommit"), "kicad_ipc_status should be concise 1-liner: {kis}");
        // Full assembled coding turn (base + repo instructions + bundled skills) shrinks substantially
        let (full_std, full_fr) = measure_full_assembled_turn();
        assert!(full_fr < full_std * 30 / 100, "full assembled turn: std={full_std}b, frontier={full_fr}b");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn live_temp_hub_capture_verifies_end_to_end_prompt_tools_and_guide() {
        let cap = capture_live_turn().await.expect("live capture");
        assert!(cap.std_prompt.contains("Run cargo test before landing.") && cap.fr_prompt.contains("Run cargo test before landing."));
        assert!(cap.fr_prompt.len() < cap.std_prompt.len() * 35 / 100, "live prompt: std={}b, fr={}b", cap.std_prompt.len(), cap.fr_prompt.len());
        let std_tb = serde_json::to_string(&cap.std_tools).unwrap().len();
        let fr_tb = serde_json::to_string(&cap.fr_tools).unwrap().len();
        assert!(fr_tb < std_tb * 70 / 100, "live tools/list: std={std_tb}b, fr={fr_tb}b");
        assert!(cap.fr_tools.iter().any(|t| t["name"] == TOOL_NAME));
        assert!(cap.guide_kicad_bytes > 9000, "live harness_guide(kicad) must serve full kicad_edit ops reference (got {}B)", cap.guide_kicad_bytes);
    }

    #[test]
    fn blender_frontier_keeps_discovery_and_expands_for_hardware() {
        let mut tools = crate::agents::blender::tools();
        let count = tools.len();
        compact_tools_for_frontier(&mut tools, false, false, true, false);
        assert_eq!(
            tools.iter().filter(|t| t["name"] != TOOL_NAME).count(),
            count
        );
        compact_tools_for_frontier(&mut tools, false, false, false, false);
        tools.retain(|t| t["name"] != TOOL_NAME);
        assert_eq!(tools.len(), 2);
        assert!(tools.iter().all(|t| matches!(
            t["name"].as_str(),
            Some("blender_runtime" | "blender_library")
        )));
        let guide = format_cad_guide("", "", None, None, None);
        assert!(guide.contains("blender_render") && guide.contains("blender-render"));
    }

    #[test]
    fn cad_guide_preserves_altium_skill_paths_with_spaces() {
        for path in [
            "/Backplane Home/bundled/skills/altium/SKILL.md",
            r"C:\Backplane Home\bundled/skills\altium\SKILL.md",
        ] {
            let guide = format_cad_guide("", "", None, None, Some(path));
            assert!(guide.contains(&format!("`{path}`")), "{guide}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn greenfield_and_hardware_intent_live_hub_prompt_tools_and_resolved_kicad_runtime() {
        use crate::hub::{Cfg, Hub};
        let dir = crate::plat::tmp::dir("harness-greenfield-e2e");
        let home = dir.join("home");
        let green = dir.join("empty-hw");
        let sw = dir.join("software-repo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(green.join(".git")).unwrap();
        std::fs::write(green.join(".gitignore"), "target/\n").unwrap();
        std::fs::create_dir_all(sw.join("src")).unwrap();
        std::fs::write(sw.join("Cargo.toml"), "[package]\nname = \"svc\"\nversion = \"0.1.0\"\n").unwrap();
        std::fs::write(sw.join("src/main.rs"), "fn main() {}\n").unwrap();

        // Install a fake Backplane KiCad runtime under `<home>/kicad/10.99.0-bp.13.5/`
        let kc_root = home.join("kicad/10.99.0-bp.13.5");
        let kc_bin = kc_root.join("bin");
        std::fs::create_dir_all(&kc_bin).unwrap();
        let kc_cli = kc_bin.join(if cfg!(windows) { "kicad-cli.exe" } else { "kicad-cli" });
        std::fs::write(&kc_cli, "#!/bin/sh\necho 10.99.0-bp.13.5\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&kc_cli, std::fs::Permissions::from_mode(0o755));
        }
        std::fs::write(
            kc_root.join("manifest.json"),
            r#"{"version":"10.99.0-bp.13.5","apiVersion":2,"sourceCommit":"abc1234"}"#,
        ).unwrap();

        let kistack_dir = super::super::kistack::install(&home).expect("install pinned kistack");
        let schematic_skill = kistack_dir.join("skills").join("schematic").join("SKILL.md");
        let _ = super::super::bundled::install_with_disabled(&home, &[]);

        let log = format!(
            "{{\"$\":\"SettingSet\",\"key\":\"kicad.path\",\"value\":{},\"at\":1700000000}}\n\
             {{\"$\":\"ProjectCreated\",\"id\":\"p-green\",\"title\":\"empty-hw\",\"root\":{},\"at\":1700000000}}\n\
             {{\"$\":\"ProjectCreated\",\"id\":\"p-sw\",\"title\":\"software-repo\",\"root\":{},\"at\":1700000000}}\n\
             {{\"$\":\"ThreadCreated\",\"id\":\"t-green\",\"project\":\"p-green\",\"title\":\"New thread\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"codex\",\"model\":\"gpt-6.3-astra\",\"at\":1700000001}}\n\
             {{\"$\":\"ThreadCreated\",\"id\":\"t-sw\",\"project\":\"p-sw\",\"title\":\"Fix parser\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"codex\",\"model\":\"gpt-6.3-astra\",\"at\":1700000001}}\n\
             {{\"$\":\"ThreadCreated\",\"id\":\"t-hw\",\"project\":\"p-sw\",\"title\":\"New thread\",\"env\":\"local\",\"branch\":\"\",\"worktree\":\"\",\"provider\":\"codex\",\"model\":\"gpt-6.3-astra\",\"at\":1700000001}}\n\
             {{\"$\":\"MessagePosted\",\"thread\":\"t-hw\",\"msg\":\"m1\",\"role\":\"user\",\"text\":\"Design a handheld battery-powered voice console using a Nordic nRF54LM20B QFN MCU and a custom enclosure.\",\"at\":1700000002}}\n",
            serde_json::to_string(&kc_cli.to_string_lossy()).unwrap(),
            serde_json::to_string(&green.to_string_lossy()).unwrap(),
            serde_json::to_string(&sw.to_string_lossy()).unwrap(),
        );
        std::fs::write(home.join("events.jsonl"), log).unwrap();

        struct NoopPresenter;
        impl crate::presenter::Presenter for NoopPresenter {
            fn name(&self) -> &'static str { "test" }
            fn fold<'a>(&'a self, _frame: &'a Value) -> crate::presenter::Fut<'a, ()> { Box::pin(async { Ok(()) }) }
            fn view<'a>(&'a self, _params: &'a Value) -> crate::presenter::Fut<'a, Value> { Box::pin(async { Ok(json!({})) }) }
            fn ping(&self) -> crate::presenter::Fut<'_, ()> { Box::pin(async { Ok(()) }) }
        }
        let hub = Hub::start(
            Cfg { home: home.clone(), version: "0.1.0-test".into(), commit: "test".into(), listen: "127.0.0.1:0".into(), os: std::env::consts::OS.into(), arch: std::env::consts::ARCH.into() },
            Arc::new(NoopPresenter),
        ).await.unwrap();
        // Start with the exact startup state `HostInfo::probe` sets (`status: "checking"`, `live_kicad: true`)
        let host = super::super::host::HostInfo {
            home: home.clone(),
            kicad: prompt::Kicad { status: "checking".into(), ..Default::default() },
            live_kicad: true,
            kistack: Some(kistack_dir),
            ..Default::default()
        };
        let ag = Agents::start_host(hub.clone(), super::super::proc::Cli::standin(&green), host).await.unwrap();
        let mcp_srv = ag.mcp.get().expect("mcp started");

        // 1. Empty/greenfield project on frontier Codex gets full hardware/CAD instructions, KiStack skills, solidcraft-cad skill, and resolved KiCad runtime
        let green_prompt = ag.prompt_for("t-green", &green.to_string_lossy()).await;
        assert!(green_prompt.contains("<cad>") && green_prompt.contains("<kistack_skills"), "{green_prompt}");
        assert!(green_prompt.contains("10.99.0-bp.13.5") && !green_prompt.contains("KiCad runtime checking"), "{green_prompt}");
        assert!(green_prompt.contains("kicad_edit {path, create: true, ops}"), "{green_prompt}");
        assert!(green_prompt.contains("solidcraft-cad"), "greenfield prompt should include solidcraft-cad skill: {green_prompt}");
        assert!(green_prompt.contains("fab-spec"), "greenfield prompt should include fab-spec skill: {green_prompt}");
        let green_tools = mcp_srv.list_tools(&ag, "t-green").await;
        let green_ke = green_tools.iter().find(|t| t["name"] == "kicad_edit").expect("kicad_edit listed");
        assert!(
            green_ke["description"].as_str().unwrap_or("").contains("import_netlist"),
            "greenfield frontier thread must receive full kicad_edit ops grammar"
        );

        // 2. Non-empty software repo with pure software prompt stays lean
        let sw_prompt = ag.prompt_for("t-sw", &sw.to_string_lossy()).await;
        assert!(!sw_prompt.contains("<cad>") && !sw_prompt.contains("<kistack_skills"), "{sw_prompt}");
        assert!(!sw_prompt.contains("solidcraft-cad"), "pure coding prompt should stay lean: {sw_prompt}");
        assert!(sw_prompt.contains("harness_guide(topic)") && sw_prompt.contains("is required"), "{sw_prompt}");

        // 3. Same non-empty software repo with hardware-intent user message gets full hardware/CAD instructions & full kicad_edit
        let hw_prompt = ag.prompt_for("t-hw", &sw.to_string_lossy()).await;
        assert!(hw_prompt.contains("<cad>") && hw_prompt.contains("<kistack_skills"), "{hw_prompt}");
        assert!(hw_prompt.contains("10.99.0-bp.13.5") && hw_prompt.contains("solidcraft-cad"), "{hw_prompt}");
        let hw_tools = mcp_srv.list_tools(&ag, "t-hw").await;
        let hw_ke = hw_tools.iter().find(|t| t["name"] == "kicad_edit").expect("kicad_edit listed");
        assert!(
            hw_ke["description"].as_str().unwrap_or("").contains("import_netlist"),
            "hardware-intent thread on software repo must receive full kicad_edit ops grammar"
        );

        // 4. harness_guide("kicad") resolves live KiCad runtime (never empty status=checking) + mandatory rules + skill paths
        let (ok_ki, val_ki) = call(&ag, "t-green", &json!({"topic": "kicad"})).await;
        assert!(ok_ki, "harness_guide(kicad) failed: {val_ki}");
        let g_ki = val_ki["guide"].as_str().unwrap_or("");
        assert!(g_ki.contains("10.99.0-bp.13.5") && g_ki.contains("IPC=active"), "{g_ki}");
        assert!(g_ki.contains(&kc_cli.to_string_lossy().into_owned()), "must report real cli path: {g_ki}");
        assert!(!g_ki.contains("status=checking"), "must never return stale status=checking: {g_ki}");
        assert!(g_ki.contains("kicad_edit {path, create: true, ops}"), "{g_ki}");
        assert!(g_ki.contains("Python S-expression"), "{g_ki}");
        assert!(g_ki.contains("jlc_search") && g_ki.contains("cse_get_kicad"), "{g_ki}");
        assert!(g_ki.contains("viewer_render") && g_ki.contains("viewer_show"), "{g_ki}");
        assert!(g_ki.contains(&format!("`{}`", schematic_skill.display())), "missing pinned schematic skill path: {g_ki}");

        // 5. harness_guide("cad") includes bundled skill paths and visual verification rules
        let (ok_cad, val_cad) = call(&ag, "t-green", &json!({"topic": "cad"})).await;
        assert!(ok_cad, "harness_guide(cad) failed: {val_cad}");
        let g_cad = val_cad["guide"].as_str().unwrap_or("");
        assert!(g_cad.contains("viewer_render") && g_cad.contains("viewer_show"), "{g_cad}");
        // Match bundled_skill_path's single "bundled/skills" join, which retains the slash on Windows.
        let altium_skill = home.join("bundled/skills").join("altium").join("SKILL.md");
        assert!(g_cad.contains(&format!("`{}`", altium_skill.display())), "should include absolute altium skill path: {g_cad}");
        let sc_ok_cad = format_cad_guide(
            "ok",
            "/usr/bin/freecadcmd",
            Some("/home/user/.backplane/bundled/skills/solidcraft-cad/SKILL.md"),
            Some("/home/user/.backplane/bundled/skills/freecad/SKILL.md"),
            Some("/home/user/.backplane/bundled/skills/altium/SKILL.md"),
        );
        assert!(sc_ok_cad.contains("solidcraft_*") && sc_ok_cad.contains("solidcraft-cad/SKILL.md"), "{sc_ok_cad}");
        assert!(sc_ok_cad.contains("pip install cadquery") && sc_ok_cad.contains("mech/<part>.sc"), "{sc_ok_cad}");
        assert!(sc_ok_cad.contains("viewer_render") && sc_ok_cad.contains("viewer_show"), "{sc_ok_cad}");

        ag.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn kicad_discovery_and_wing2_ops_documented_in_schemas_and_guide() {
        let all: Value = serde_json::from_str(mcp::TOOLS_JSON).expect("valid mcp-tools.json");
        let tools = all["result"]["tools"].as_array().expect("tools array");

        let ki = tools.iter().find(|t| t["name"] == "kicad_ipc").expect("kicad_ipc tool");
        let ki_props = ki["inputSchema"]["properties"].as_object().expect("kicad_ipc properties");
        assert!(ki_props.contains_key("describe"), "kicad_ipc schema must expose `describe` for offline discovery");
        assert_eq!(ki_props["describe"]["type"], "string");
        let ki_req = ki["inputSchema"]["required"].as_array().expect("kicad_ipc required array");
        assert!(ki_req.is_empty(), "kicad_ipc must allow omitting path/type for offline discovery: {ki_req:?}");
        assert!(ki["description"].as_str().unwrap_or("").contains("describe"));

        let ke = tools.iter().find(|t| t["name"] == "kicad_edit").expect("kicad_edit tool");
        let ke_desc = ke["description"].as_str().expect("kicad_edit description");
        for op in ["describe", "stackup", "lib_table", "lib_items", "lib_item", "lib_save", "lib_import"] {
            assert!(ke_desc.contains(op), "kicad_edit description must document `{op}`");
        }
        let reference = kicad_edit_frontier_description();
        for term in ["`stages`", "`fields`", "`beside`", "lib_save.definition", "Footprint or SchematicSymbol"] {
            assert!(ke_desc.contains(term) && reference.contains(term), "missing from KiCad discovery docs: {term}");
        }
        let ke_req = ke["inputSchema"]["required"].as_array().expect("kicad_edit required array");
        assert!(ke_req.is_empty(), "kicad_edit must allow omitting path for offline describe: {ke_req:?}");

        let fr_kicad = render_tools(ModelTier::Frontier, true);
        let fr_ki_desc = fr_kicad.iter().find(|t| t["name"] == "kicad_ipc").unwrap()["description"].as_str().unwrap();
        assert!(fr_ki_desc.contains("describe"), "frontier kicad_ipc description must advertise describe: {fr_ki_desc}");
    }
}
