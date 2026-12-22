//! Assemble Backplane’s system prompt from runtime facts and skill entry points.
use super::prompt_text as T;

/// What the host learned of KiCad: status ok|stock|old|broken|checking|missing, the CLI path, version, commit, why it broke.
#[derive(Clone, Debug, Default)]
pub struct Kicad { pub status: String, pub cli: String, pub version: String, pub commit: String, pub why: String }

/// Everything Hub.prompt reads, given by the hub that discovered it (FreeCAD, the KiCad runtime, the models line, secrets, settings).
#[derive(Clone, Debug)]
pub struct PromptEnv {
    pub fc: String, pub render: String, pub kicad: Kicad, pub kicad_ipc: bool, pub models: String, pub may_delegate: bool, pub orders_on: bool,
    /// The person turned on Plan before routing (plan/mod.rs `SETTING`).
    pub routing_plan: bool,
    pub root: String, pub pro: String, pub pcb: String, pub sch: String, pub all: String, pub altium_projects: Vec<String>,
    pub altium_installed: bool,
    /// Where this thread's design files and code go, and the document locks (`design_words`).
    pub design: String,
    pub keys: String, pub machines: String, pub buy: bool, pub lang: String,
    /// Backplane's own skills (bundled.rs): (name, description, SKILL.md path)
    pub skills: Vec<(String, String, String)>,
    /// KiStack's copy the agents get (kistack.rs); None when the hub has none, and then no prompt claims it
    pub kistack: Option<crate::agents::kistack::Copy>,
    /// SolidCraft on this machine (solidcraft/runtime.rs): "ok" names its tools and skill, "missing" says where it is installed, "" says nothing
    pub solidcraft: &'static str,
    /// Model tier: Standard keeps full legacy scaffolding; Frontier renders the unhobbled prompt with progressive disclosure.
    pub tier: super::tier::ModelTier,
    /// Whether the project has mechanical CAD files (`mech/`, `.sc`, `.FCStd`, `.step`/`.stp`).
    pub has_mech: bool,
    /// Whether this thread belongs to a persistent bot/uberbot (adjusts `<on_demand>` wording).
    pub is_bot: bool,
    /// Whether the project directory is empty/greenfield (no source files yet; non-bot threads).
    pub greenfield: bool,
    /// Whether the user's prompt, thread title, or `.backplane/intent.md` indicates hardware/PCB/CAD work.
    pub hardware_intent: bool,
}
impl Default for PromptEnv {
    fn default() -> Self { PromptEnv { fc: String::new(), render: String::new(), kicad: Kicad { status: "missing".into(), ..Default::default() }, kicad_ipc: true, models: String::new(), may_delegate: true, orders_on: true, routing_plan: false,
        root: String::new(), pro: String::new(), pcb: String::new(), sch: String::new(), all: String::new(), altium_projects: vec![], altium_installed: false, design: String::new(), keys: String::new(), machines: String::new(), buy: false, lang: String::new(), skills: vec![], kistack: None, solidcraft: "", tier: super::tier::ModelTier::Standard, has_mech: false, is_bot: false, greenfield: false, hardware_intent: false } }
}

/// Detect whether `root` contains mechanical CAD artifacts (`mech/` directory or `.sc`/`.FCStd`/`.step`/`.stp` files).
pub fn has_mech_files(root: &str) -> bool {
    let p = std::path::Path::new(root);
    if p.join("mech").is_dir() { return true }
    let Ok(rd) = std::fs::read_dir(p) else { return false };
    for e in rd.flatten() {
        let name = e.file_name();
        let low = name.to_string_lossy().to_ascii_lowercase();
        if low.ends_with(".sc") || low.ends_with(".fcstd") || low.ends_with(".step") || low.ends_with(".stp") {
            return true;
        }
    }
    false
}

/// Boilerplate root docs/meta files that do not disqualify an otherwise empty greenfield project.
fn is_greenfield_boilerplate(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "readme"
            | "readme.md"
            | "readme.txt"
            | "readme.rst"
            | "license"
            | "license.md"
            | "license.txt"
            | "copying"
            | "agents.md"
            | "agents.override.md"
            | "claude.md"
            | "claude.local.md"
            | "gemini.md"
    )
}

/// Detect whether `root` is an empty/greenfield project directory (exists on disk and has no
/// non-hidden, non-boilerplate source files up to depth 2). Synthetic/non-existent paths return `false`.
pub fn is_greenfield_project(root: &str) -> bool {
    if root.is_empty() { return false }
    let p = std::path::Path::new(root);
    if !p.is_dir() { return false }
    fn has_real_file(dir: &std::path::Path, depth: u8) -> bool {
        let Ok(rd) = std::fs::read_dir(dir) else { return false };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            if name.starts_with('.') { continue }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if depth < 2 && has_real_file(&e.path(), depth + 1) {
                    return true;
                }
            } else if depth > 0 || !is_greenfield_boilerplate(&name) {
                return true;
            }
        }
        false
    }
    !has_real_file(p, 0)
}

/// Re-exported from `agents::world` so `AGENTS` fold stamps cover hardware-intent latching cleanly.
pub use super::world::has_hardware_intent;

/// Check whether `<root>/.backplane/intent.md` indicates hardware/CAD intent (bounded read).
pub fn intent_md_has_hardware_intent(root: &str) -> bool {
    if root.is_empty() { return false }
    let path = std::path::Path::new(root).join(".backplane/intent.md");
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    use std::io::Read;
    let mut buf = Vec::new();
    if f.take(8192).read_to_end(&mut buf).is_err() { return false }
    let text = String::from_utf8_lossy(&buf);
    has_hardware_intent(&text)
}

/// Prompt.runtime
pub fn runtime(harness: &str) -> String { let r = T::PROMPT_RUNTIME; format!("{}{}{}{}{}", r[0], harness, r[1], r[2], r[3]).trim_end().to_string() }

/// Prompt.mech.gui: FreeCAD's GUI program beside its console one.
pub fn mech_gui(fc: &str) -> String {
    let cut = |n: usize, add: &str| format!("{}{add}", &fc[..fc.len() - n]);
    if fc.ends_with("FreeCADCmd.exe") || fc.ends_with("freecadcmd.exe") { return cut(14, "FreeCAD.exe") }
    if fc.ends_with("/Resources/bin/freecadcmd") { cut(25, "/MacOS/FreeCAD") } else if fc.ends_with("freecadcmd") { cut(10, "freecad") } else if fc.ends_with("FreeCADCmd") { cut(10, "FreeCAD") } else { fc.to_string() }
}
/// What an agent is told of SolidCraft when its program is here (agents/solidcad.rs serves the tools).
pub const SOLIDCRAFT: &str = "<backplane_solidcraft>\nKeep the Mech picker focused on top-level assemblies. Update an existing entry when the assembly changes. Only when asked to show another existing model, add its project-relative catalog path to the mechShow array in .backplane.json, preserving all other settings, then use viewer_show (kind mech). Never create, move or delete CAD files just to curate Mech.\nSolidCraft is this machine's parametric CAD editor and the desktop's 3D pane: `.sc` designs and STEP, IGES, STL, 3MF, OBJ and GLB files open in it (`viewer_show`).\nModel and edit parts with the backplane tools `solidcraft_*` (SolidCraft's own MCP tools, run and supervised by Backplane) and follow the bundled `solidcraft-cad` skill: read it before the first call. When SolidCraft is open in the person's pane, `solidcraft_*` tools act live on the design in that window.\n- Edit the canonical `mech/<part>.sc` file in place. Prefer working in the canonical `.sc` file directly (and export `mech/<part>.step` via `solidcraft_export`, then show it with `viewer_show`). Never create revision-suffixed copies (`*_B.sc`, `*_C.sc`, `*_D.sc`, `*_v2.sc`) to preserve prior versions — git and `solidcraft_checkpoint` already preserve history. Only create a separate named file if the person explicitly asks for an alternate variant or experiment.\n- Always use the `solidcraft_*` MCP tools, never shell `solidcraft-cli` runs, to create and edit designs so edits land live in the person's open SolidCraft pane. Never write `.sc` files behind SolidCraft's back with `solidcraft-cli` or scripts while SolidCraft is open.\nNever `pip install cadquery` or write ad-hoc OpenSCAD/trimesh scripts for enclosures or mechanical parts unless explicitly requested. Use FreeCAD only for what needs it (an existing `.FCStd` or FreeCAD script).\n</backplane_solidcraft>";
/// SolidCraft is not installed here: where the person installs it (one click, Backplane's own pinned copy).
pub const SOLIDCRAFT_MISSING: &str = "<backplane_solidcraft>\nSolidCraft, Backplane's CAD editor and desktop 3D pane (`.sc`, STEP, STL, 3MF), is not installed on this machine, so the `solidcraft_*` modelling tools answer with an error. For a task that needs it, tell the person and offer this link on its own line:\n[Open Settings › CAD](backplane://settings/cad)\nOpening a CAD file in the viewer offers the same install.\n</backplane_solidcraft>";
/// Prompt.mech
pub fn mech(fc: &str, render: &str) -> String {
    let setup = if fc.is_empty() {
        "For tasks that require FreeCAD, tell the person it is missing and offer this link on its own line:\n[Open Settings › CAD](backplane://settings/cad)".to_string()
    } else {
        format!("FreeCAD GUI: `{}`. Console: `{fc}`.", mech_gui(fc))
    };
    let renderer = if render.is_empty() { String::new() } else { format!(" Optional renderer: `{render}` with `--render`.") };
    format!("<backplane_mechanical>\nKeep the Mech picker focused on top-level assemblies. Update an existing entry when the assembly changes. Only when asked to show another existing model, add its project-relative catalog path to the mechShow array in .backplane.json, preserving all other settings, then use viewer_show (kind mech). Never create, move or delete CAD files just to curate Mech.\nFor mechanical work, use FreeCAD in `mech/` and follow the bundled `freecad` skill.\nShow the saved STEP with `viewer_show` (kind `mech`), or render PNG views for your own inspection with `viewer_render`.{renderer}\n{setup}\n</backplane_mechanical>")
}

/// #2410: a run called "Done" on a clean board that was not the board asked for (another MCU, twice the fan headers, no USB-C, regulator or
/// sensor). ERC/DRC say the files are clean, not that the request is met: before it reports a design finished the agent checks the request item
/// by item against what it saved, ends with that list, and names every unmet or substituted item instead of calling the work done.
pub const DONE_CHECK: &str = "Done means what the person asked for exists. Before you report a design finished, save it, list each thing they asked for (named parts and MCU, counts such as headers or channels, connectors, rails and regulators, sensors, protection, where the files go) and check each against the saved design read back with its own tools (KiCad: `kicad_edit` `{find: {kind: \"symbol\"}}` or `{kind: \"footprint\"}`), not from memory. End your reply with that list, each item met, or not met and why. ERC/DRC clean is not done. Never swap a named part, change a count or drop an item without the person's OK: ask with `ask_user` first, also when a part cannot be had, and until they answer list that item as not met. While any item is unmet, say the work is not done and what remains; never call it done.";
/// #2410: a bot's (the assistant's) folder is its own workspace; a design asked for in a project belongs in that project.
pub const BOT_WORKSPACE: &str = "This folder is your bot's own workspace, not one of the person's projects. A design they ask for in a project (a `%project` reference, or a project they name) is built in that project: launch a thread there (`thread_launch` with its `project`), which commits its design files, instead of writing them from here. Build here only when they ask for it here, and name the folder used in your reply.";
pub fn min_version() -> &'static str { "10.99.0-bp.4" }
pub fn why(text: &str) -> String { text.lines().next().unwrap_or("").trim().chars().take(160).collect() }

pub fn kicad(k: &Kicad, ipc: bool) -> String {
    let status = match (k.status.as_str(), ipc) {
        ("ok", true) => format!("Backplane KiCad {}. Load and follow the matching KiStack skill (`kistack:<name>` or its SKILL.md in `<kistack_skills>`) before creating or editing any schematic, symbol, footprint, or board, then start edits with `kicad_edit`. If `kicad_edit` lacks an operation, read the bundled `kicad-ipc` skill and use `kicad_ipc_status` for live commands.", k.version),
        ("ok", false) => "KiCad IPC is turned off. Enable it in Settings for document work.".into(),
        ("stock", _) => "Install Backplane KiCad from Settings to use editing IPC.".into(),
        ("old", _) => format!("Update Backplane KiCad from Settings for editing IPC (minimum {}).", min_version()),
        ("broken", _) => format!("The selected KiCad CLI doesn't run ({}). Repair it in Settings.", why(&k.why)),
        ("checking", _) => "Backplane is checking the KiCad runtime.".into(),
        _ => "KiCad isn't installed. Install Backplane KiCad from Settings.".into(),
    };
    let cli = match k.status.as_str() {
        "ok" | "stock" | "old" => format!(" Use the selected CLI `{}` for exports and standalone ERC/DRC (`sch erc`, `pcb drc`). `kicad-cli` on your PATH and `$BACKPLANE_KICAD_CLI` select the same runtime.", k.cli),
        _ => String::new(),
    };
    format!("<kicad_runtime>{status}{cli}</kicad_runtime>")
}

/// Prompt.path / project.k / projects / project
fn path(label: &str, p: &str) -> String { if p.is_empty() { String::new() } else { let t = T::PROMPT_PATH; format!("{}{label}{}{p}{}", t[1], t[2], t[3]) } }
pub fn project(root: &str, pro: &str, pcb: &str, sch: &str, all: &str) -> String { project_locked(root, pro, pcb, sch, all, "") }
/// `design`: where design files and code go and the documents' locks (`design_words`), after the files.
pub fn project_locked(root: &str, pro: &str, pcb: &str, sch: &str, all: &str, design: &str) -> String {
    if crate::files::kicad::tscircuit::is_source(pro) {
        return format!("<backplane_project>Project root: `{root}`. The tscircuit entry is `{pro}`. Edit the TypeScript design in this project. Use viewer_show or viewer_render with kind board, schematic, or 3d. Use tscircuit_export to inspect Circuit JSON, generate SVG previews, or export Gerbers with BOM and pick-and-place files.</backplane_project>")
    }
    let (p, k, ps) = (T::PROMPT_PROJECT, T::PROMPT_PROJECT_K, T::PROMPT_PROJECTS);
    let held = if design.is_empty() { String::new() } else { format!(" {design}") };
    let body = if pro.is_empty() && pcb.is_empty() && sch.is_empty() { k[0].to_string() } else { format!("{}{}{}{}{}{held}", k[1], path(&k[2], pro), path(&k[3], pcb), path(&k[4], sch), k[5]) };
    let ls: Vec<&str> = all.lines().collect();
    let several = if ls.len() > 1 { let l = T::PROMPT_LIST; format!("{}{}{}", ps[0], ls.iter().map(|x| format!("{}{x}{}", l[1], l[2])).collect::<String>(), ps[1]) } else { String::new() };
    format!("{}{root}{}{body}{several}{}", p[0], p[1], p[2])
}
/// Prompt.orchestration / background
pub fn orchestration(may: bool, models: &str) -> String { let (k, o) = (T::PROMPT_ORCHESTRATION_K, T::PROMPT_ORCHESTRATION); if may { format!("{}{}{models}{}{}", o[0], k[0], k[1], o[1]) } else { format!("{}{}{}", o[0], k[2], o[1]) } }
pub fn background() -> &'static str { T::PROMPT_BACKGROUND[0] }
/// Order.prompt.project.k
pub fn order_project(on: bool) -> String {
    let (k, i, l, f) = (T::ORDER_PROMPT_PROJECT_K, T::ORDER_PROMPT_INTENT[0], T::ORDER_PROMPT_LAYOUT[0], T::ORDER_PROMPT_FAB[0]);
    if on { format!("{}{i}{}{l}{}{f}{}{}{}{}", k[0], k[1], k[2], k[3], T::ORDER_PROMPT_ON[0], k[4], T::ORDER_PROMPT_REVIEW[0]) }
    else { format!("{}{i}{}{l}{}{}", k[5], k[6], k[7], T::ORDER_PROMPT_OFF[0]) }
}
/// Sec.prompt: the secrets block, names only
pub fn secrets(names: &[String]) -> String {
    let t = T::SEC_PROMPT; let set = if names.is_empty() { t[1].to_string() } else { format!("{}{}{}", t[2], names.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", "), t[4]) };
    format!("{}{set}{}{}", t[0], t[5], t[6])
}
/// Keys.name: an environment variable name (upper case, `_` for anything else, a leading digit gets a `_`), at most 64 characters.
pub fn key_name(raw: &str) -> String {
    let s: String = raw.trim().chars().take(64).map(|c| { let u = c.to_ascii_uppercase(); if u.is_ascii_uppercase() || u.is_ascii_digit() || u == '_' { u } else { '_' } }).collect();
    if s.chars().next().map_or(false, |c| c.is_ascii_digit()) { format!("_{s}") } else { s }
}
/// Keys.names: the names an api.env file sets, in its order (blank lines, comments and anything else are none).
pub fn key_names(text: &str) -> Vec<String> {
    text.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| { let mut p = l.trim().split('='); let n = p.next()?; p.next()?; if !n.is_empty() && key_name(n) == n { Some(n.to_string()) } else { None } }).collect()
}
fn shell_quote(s: &str) -> String { format!("'{}'", s.split('\'').collect::<Vec<_>>().join("'\\''")) }
/// Keys.prompt: the api_keys block (names only, never the file); nothing when there are none.
pub fn api_keys(path: &str, names: &[String]) -> String {
    if names.is_empty() { return String::new() }
    let k = T::KEYS_PROMPT_K; let list = names.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ");
    format!("{}{path}{}{list}{}{}{}{}{}{}{}{}{}{}", k[1], k[2], k[3], k[4], shell_quote(path), k[5], names.first().map_or("NAME", |s| s.as_str()), k[7], k[8], k[9], shell_quote(path), k[10])
}

/// Prompt.lang
pub fn lang_line(setting: &str) -> &'static str { match setting { "ja" => T::PROMPT_LANG_K[0], "en" => T::PROMPT_LANG_K[1], "es" => PROMPT_LANG_ES, _ => "" } }
/// Prompt.lang for Spanish (prompt_text.rs is generated and has ja and en only).
const PROMPT_LANG_ES: &str = "Reply in Spanish (español) unless the person writes in another language or asks otherwise. Keep code, commands, paths and identifiers as they are.";

/// The backplane_skills block: one line per bundled skill, its SKILL.md named, so any provider can read it.
pub fn bundled_skills(ss: &[(String, String, String)]) -> String {
    let (b, l) = (T::PROMPT_BUNDLED, T::PROMPT_SKILL_LINE);
    format!("{}{}{}", b[0], ss.iter().map(|(n, d, p)| format!("{}{n}{}{d}{}{p}{}", l[0], l[1], l[2], l[3])).collect::<Vec<_>>().join("\n"), b[1])
}
/// The kistack_skills block: KiStack's copy, each skill and its SKILL.md, and that it is the one to use. Every provider gets it;
/// Claude (`--plugin-dir`, as `kistack:<name>`) and Pi (`--skill`) also load the same folder as skills of their own.
pub fn kistack_skills(c: &crate::agents::kistack::Copy) -> String {
    let l = T::PROMPT_SKILL_LINE;
    let which = if c.pinned { format!("pinned with this Backplane (KiStack commit {})", &c.rev[..12.min(c.rev.len())]) } else { format!("from BACKPLANE_KISTACK (KiStack {})", if c.rev.is_empty() { "of no recorded commit" } else { &c.rev }) };
    let list = c.skills.iter().map(|(n, d, p)| format!("{}{n}{}{d}{}{p}{}", l[0], l[1], l[2], l[3])).collect::<Vec<_>>().join("\n");
    format!("<kistack_skills>MANDATORY: Use KiStack as the default skill set for KiCad work and apply its CAD design rules in Altium. Before creating or editing any KiCad schematic, symbol, footprint, or PCB layout (including in a new project with no KiCad files yet), load and follow the matching KiStack skill — in Claude via the Skill loader (`kistack:<name>`, e.g. `kistack:kicad-schematic`, `kistack:kicad-symbol`, `kistack:kicad-footprint`, `kistack:kicad-layout`, `kistack:kicad-pcb`, `kistack:kicad-bom`, `kistack:kicad-export`), or by reading its pinned SKILL.md below. Do not bypass KiStack skills with ad-hoc scripts or wall-of-labels bulk pin dumps, and use this pinned copy rather than any older personal copy (such as under `~/.agents/skills`). This copy is {which} at `{}`.\n{list}</kistack_skills>", c.dir)
}
/// Where a hardware thread's work goes. `code`: its code worktree and branch when it works in the
/// main checkout ("" for a thread still in an older worktree); `locks`: (document, its lock).
pub fn design_words(main: &str, code: Option<(&str, &str)>, locks: &[(String, String)]) -> String {
    let ls = locks.iter().map(|(d, l)| format!("`{}`: `{l}`", d.rsplit('/').next().unwrap_or(d))).collect::<Vec<_>>().join(", ");
    let one = if ls.is_empty() { String::new() } else { format!(" Document locks ({ls}): Automatically acquired by IPC and released when your turn ends.") };
    match code {
        Some((wt, branch)) => format!("Design files (KiCad boards, schematics, projects, symbol and footprint libraries, 3D models, mech/, mfg/, fab files) live in the main checkout, `{main}`, your working folder: edit them there. Backplane commits them straight to main at the end of each turn and on each SaveDocument, and pushes when main has an upstream. Code (firmware, src/, scripts, docs, build files) goes in your worktree `{wt}` on branch `{branch}`, never in the main checkout: cd there for code, which lands on main the normal way. That worktree has no design files.{one}"),
        None => format!("These live once, in the project's main checkout `{main}`: never edit a worktree copy of them; code stays in your worktree.{one}"),
    }
}
/// Compact `design_words` for Frontier tier (no duplicate lock sentence).
pub fn design_words_frontier(main: &str, code: Option<(&str, &str)>, locks: &[(String, String)]) -> String {
    let ls = locks.iter().map(|(d, l)| format!("`{}`: `{l}`", d.rsplit('/').next().unwrap_or(d))).collect::<Vec<_>>().join(", ");
    let one = if ls.is_empty() { String::new() } else { format!(" Document locks ({ls}) auto-acquire via IPC and release on turn end.") };
    match code {
        Some((wt, branch)) => format!("Design files (KiCad, libraries, 3D, `mech/`, `mfg/`, fab files) live in main checkout `{main}` (auto-committed on save/turn end); code/firmware/docs go in worktree `{wt}` (branch `{branch}`).{one}"),
        None => format!("Design files live in main checkout `{main}` (never edit worktree copies); code stays in your worktree.{one}"),
    }
}
/// Case-insensitive because Altium projects commonly use the .PrjPcb spelling.
pub fn is_altium(pro: &str) -> bool { pro.to_ascii_lowercase().ends_with(".prjpcb") }

#[derive(Clone)]
pub struct CadProjects {
    pub canonical: crate::files::kicad::project::Files,
    pub kicad: Vec<String>,
    pub altium: Vec<String>,
}

impl CadProjects {
    pub fn has_altium(&self) -> bool { is_altium(&self.canonical.pro) || !self.altium.is_empty() }
    pub fn has_kicad(&self) -> bool {
        !self.kicad.is_empty() || self.canonical.pro.ends_with(".kicad_pro") || self.canonical.pcb.ends_with(".kicad_pcb") || self.canonical.sch.ends_with(".kicad_sch")
    }
}

static CAD_CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, (u128, u128, u64), CadProjects)>>> = std::sync::OnceLock::new();
const CAD_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(2);

fn dir_entries_hash(p: &std::path::Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let Ok(rd) = std::fs::read_dir(p) else { return 0 };
    let (mut acc, mut n) = (0u64, 0u64);
    for e in rd.flatten() {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        e.file_name().hash(&mut h);
        acc ^= h.finish();
        n += 1;
    }
    acc ^ n.rotate_left(32)
}

fn cad_stamp(root: &str) -> (u128, u128, u64) {
    let p = std::path::Path::new(root);
    (crate::plat::fs::change_stamp(p), crate::plat::fs::change_stamp(&p.join(".backplane.json")), dir_entries_hash(p) ^ crate::files::kicad::project::backend_gen().rotate_left(17))
}

/// Fast-path lookup for cached CAD project discovery without spawning a blocking task.
pub fn read_cad_cached(root: &str) -> Option<CadProjects> {
    let stamp = cad_stamp(root);
    let now = std::time::Instant::now();
    let cache = CAD_CACHE.get()?.lock().unwrap();
    let (at, prev, cad) = cache.get(root)?;
    if now.saturating_duration_since(*at) < CAD_CACHE_TTL && *prev == stamp {
        Some(cad.clone())
    } else {
        None
    }
}

pub fn read_cad(root: &str) -> CadProjects {
    let stamp = cad_stamp(root);
    let now = std::time::Instant::now();
    let cache = CAD_CACHE.get_or_init(Default::default);
    if let Some((at, prev, cad)) = cache.lock().unwrap().get(root) {
        if now.saturating_duration_since(*at) < CAD_CACHE_TTL && *prev == stamp {
            return cad.clone();
        }
    }
    use crate::files::kicad::project;
    let canonical = project::read(root);
    let kicad = if project::is_altium(&canonical) { project::found(std::path::Path::new(root)) } else { canonical.all.clone() };
    // When project::read found neither a KiCad project nor an Altium project, it already ran altium_found and saw none.
    let altium = if canonical.pro.is_empty() && canonical.all.is_empty() {
        vec![]
    } else {
        project::altium_found(std::path::Path::new(root))
    };
    let cad = CadProjects { canonical, kicad, altium };
    let mut g = cache.lock().unwrap();
    if g.len() > 64 { g.clear(); }
    g.insert(root.to_string(), (now, stamp, cad.clone()));
    cad
}

pub fn altium(windows: bool) -> String {
    let write = "New projects (.PrjPcb, created when missing), footprints (.PcbLib), symbols (.SchLib) and schematic sheets, and parts, wires, labels and power ports added to a sheet, are written with the backplane tool altium_write: a JSON spec, no Altium needed, the result read back.";
    let reach = if windows { format!("{write} Everything else goes through the person's running Altium Designer with the backplane tools altium_status (what Altium has open; call it first) and altium_script (a DelphiScript run inside Altium: Emit(S) prints a line; errors come back as results). If Altium is not running, either tool starts it and waits for it (about a minute): never ask the person to open Altium. Altium's own dialogs that a recipe opens are worked by the hub (BpExpect); any other box is left for the person and named in the result's `dialogs`: say what it is, and ask the person only when your script cannot avoid it. Before either, read the bundled `altium` skill's SKILL.md completely: its recipes are tested against Altium and show how to open a project and documents by path, read and edit schematics and boards, run ERC and DRC, and save.") }
        else { format!("{write} Read the bundled `altium` skill's SKILL.md first. Altium Designer itself runs on Windows and this hub is not on Windows, so altium_script cannot reach it here: board edits, ERC and DRC need Altium on a Windows machine; say so when a change needs it.") };
    format!("<backplane_altium>Use Altium tools for .PrjPcb, .SchDoc and .PcbDoc files. The .PrjPcb lists the schematic sheets (.SchDoc) and the board (.PcbDoc); libraries are .SchLib/.PcbLib/.IntLib. These are binary files: never write them with scripts of your own or any other tool than altium_write, and never ask the person to close Altium. {reach} Address every document by its full path (never the focused document: the person may be working in another), wrap edits in PreProcess/PostProcess so the person can undo them in Altium, and save each document right after each change that matters (the ECO, placement, routing), before any other step: unsaved work is lost if a box or a closed document interrupts (Backplane's Board and Schematic viewers draw the saved files, and Backplane commits them to main at each turn's end); then show it with viewer_show. Update the board from the schematic yourself with the skill's pcb_update_from_sch.pas recipe: never ask the person to run Update PCB or redo any step a script can do; ask them only for what no script can reach, such as online part downloads. Keep each script small: inspect, change, verify by reading back. </backplane_altium>")
}
const PLACEMENT: &str = "For new, unrouted KiCad boards default to model-guided Rust bp-placement unless directed otherwise. Follow layout-placement to plan the floorplan. Move and save mechanical anchors and key ICs, then use `kicad_edit` (`{describe: \"place_board\"}`) with fixed refs, keepouts and critical pin links to place the rest. Check DRC, both faces and routing access. Use KiStack for unsupported cases and local edits.";

/// Hub.prompt.base then Prompt.lang.add
pub fn build(e: &PromptEnv) -> String {
    if e.tier.is_frontier() {
        return build_frontier(e);
    }
    let canonical_altium = is_altium(&e.pro);
    let has_altium_files = canonical_altium || !e.altium_projects.is_empty();
    let kicad_board = e.pcb.ends_with(".kicad_pcb");
    let kicad_schematic = e.sch.ends_with(".kicad_sch");
    let has_kicad_files = !e.all.is_empty() || e.pro.ends_with(".kicad_pro") || kicad_board || kicad_schematic;
    let alt = has_altium_files || (!has_kicad_files && e.altium_installed);
    let canonical_tscircuit = crate::files::kicad::tscircuit::is_source(&e.pro);
    let has_kicad = (!canonical_tscircuit && (!has_altium_files || has_kicad_files)) || has_kicad_files;

    let mut blocks = vec![runtime("Backplane"), T::PROMPT_USER_INPUT.into()];
    if has_kicad { blocks.push(T::PROMPT_BOARD[0].into()); }
    blocks.push(mech(&e.fc, &e.render));
    match e.solidcraft { "ok" => blocks.push(SOLIDCRAFT.into()), "missing" => blocks.push(SOLIDCRAFT_MISSING.into()), _ => {} }
    if has_kicad { blocks.push(kicad(&e.kicad, e.kicad_ipc)); }
    if alt {
        blocks.push(altium(cfg!(windows)));
        let canonical = if canonical_altium {
            format!(" Canonical project: `{}` (Altium).{}{}", e.pro, path("board", &e.pcb), path("schematic", &e.sch))
        } else { String::new() };
        let files = e.altium_projects.iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join(", ");
        let files = if files.is_empty() { String::new() } else { format!(" Altium project files: {files}.") };
        let no_prj = if has_altium_files { "" } else { " No Altium project (.PrjPcb) yet (`altium_write` creates one when missing)." };
        blocks.push(format!("<backplane_cad_projects>Main checkout: `{}`.{canonical}{files}{no_prj}{}</backplane_cad_projects>", e.root,
            if has_kicad { " Use KiCad tools for .kicad_* files and Altium tools for .PrjPcb, .SchDoc and .PcbDoc files." } else { "" }));
    }
    if canonical_tscircuit {
        blocks.push(project_locked(&e.root, &e.pro, &e.pcb, &e.sch, &e.all, &e.design));
        if has_kicad_files && !e.all.is_empty() {
            blocks.push(format!("Additional KiCad project files (relative to the main checkout):\n{}", e.all));
        }
    } else if has_kicad && !canonical_altium {
        blocks.push(project_locked(&e.root, &e.pro, &e.pcb, &e.sch, &e.all, &e.design));
    } else if has_kicad && !e.all.is_empty() {
        blocks.push(format!("Additional KiCad project files (relative to the main checkout):\n{}", e.all));
    }
    if e.is_bot { blocks.push(format!("<backplane_bot_workspace>{BOT_WORKSPACE}</backplane_bot_workspace>")); }
    blocks.push(format!("<backplane_done>{DONE_CHECK}</backplane_done>"));
    blocks.extend([orchestration(e.may_delegate, &e.models), background().into(), order_project(e.orders_on)]);
    let mac_note = macos_privacy(cfg!(target_os = "macos"));
    if !mac_note.is_empty() { blocks.push(mac_note.into()); }
    let mut s = blocks.join("\n\n");
    if let Some(k) = e.kistack.as_ref().filter(|k| !k.skills.is_empty()) { s += "\n\n"; s += &kistack_skills(k) }
    if !e.skills.is_empty() { s += "\n\n"; s += &bundled_skills(&e.skills) }
    if !e.keys.is_empty() { s += "\n\n"; s += &e.keys }
    if !e.machines.is_empty() { s += "\n\n"; s += &e.machines }
    if has_kicad && e.kicad.status == "ok" && e.kicad_ipc {
        s += "\n\n";
        s += PLACEMENT;
        let runtime = crate::files::kicad::ipc::read_runtime(std::path::Path::new(&e.kicad.cli));
        if kicad_board && crate::plan::plans(&e.kicad.status, &e.kicad.version, &runtime.caps) {
            s += "\n\n";
            s += &if e.routing_plan { crate::plan::guidance() } else { crate::plan::guidance_off().to_string() };
        }
        if kicad_schematic && runtime.caps.iter().any(|c| c == crate::files::kicad::ksim::CAP) {
            s += "\n\n";
            s += T::PROMPT_SIM;
        }
    }
    if e.buy { s += "\n\n"; s += T::ORDER_PROMPT_BUY[0]; }
    let l = lang_line(&e.lang); if l.is_empty() { s } else { s + "\n" + l }
}

/// Concise, conflict-free frontier prompt with progressive disclosure for inactive domains.
/// Preserves every hard invariant (security, secrets, approvals, one-writer KiCad IPC, never-order, worktrees).
fn build_frontier(e: &PromptEnv) -> String {
    let canonical_altium = is_altium(&e.pro);
    let has_altium_files = canonical_altium || !e.altium_projects.is_empty();
    let kicad_board = e.pcb.ends_with(".kicad_pcb");
    let kicad_schematic = e.sch.ends_with(".kicad_sch");
    let has_kicad_files = !e.all.is_empty() || e.pro.ends_with(".kicad_pro") || kicad_board || kicad_schematic;
    let canonical_tscircuit = crate::files::kicad::tscircuit::is_source(&e.pro);
    let has_cad = has_kicad_files || has_altium_files || canonical_tscircuit || e.has_mech;
    let include_hardware = has_cad || (!e.is_bot && e.greenfield) || e.hardware_intent;
    let include_kicad = has_kicad_files || (!canonical_tscircuit && !has_altium_files && include_hardware);
    let include_mech = e.has_mech || has_kicad_files || has_altium_files || include_hardware;

    let mut blocks: Vec<String> = Vec::new();

    // 1. Runtime, UI interaction, images, and browser (single unified block, zero duplication)
    blocks.push(
        "<runtime>Backplane harness. After `wake_on`, `work_run`, or delegation, end your turn instead of polling. \
Embed images/videos by writing their absolute path on its own line (no spaces). \
Use `ask_user` for structured choices/trade-offs instead of plain-text numbered lists. \
Live browser: `preview_*` tools (`preview_snapshot` first, act by ref).</runtime>".into(),
    );

    // 2. Project root & active CAD/hardware context (included on CAD repos, empty/greenfield projects, and hardware-intent turns; omitted on pure coding repos)
    if include_hardware {
        let mut cad_lines: Vec<String> = vec![format!("Project root: `{}`.", e.root)];
        if e.is_bot { cad_lines.push(BOT_WORKSPACE.into()); }
        if canonical_tscircuit {
            cad_lines.push(format!(
                "tscircuit entry: `{}`. Edit TypeScript directly; inspect with `viewer_show`/`viewer_render` and export with `tscircuit_export`.",
                e.pro
            ));
        } else if include_kicad {
            if has_kicad_files {
                let mut files = Vec::new();
                if !e.pro.is_empty() { files.push(format!("project `{}`", e.pro)); }
                if !e.pcb.is_empty() { files.push(format!("board `{}`", e.pcb)); }
                if !e.sch.is_empty() { files.push(format!("schematic `{}`", e.sch)); }
                if !files.is_empty() {
                    cad_lines.push(format!("Canonical KiCad: {}.", files.join(", ")));
                }
                let ls: Vec<&str> = e.all.lines().collect();
                if ls.len() > 1 {
                    cad_lines.push(format!("All KiCad projects: {}. Keep canonical unless asked.", ls.join(", ")));
                }
                if !e.design.is_empty() {
                    cad_lines.push(e.design.clone());
                } else {
                    cad_lines.push("Design files live in main checkout (auto-committed on save/turn end); code/firmware/docs stay in your worktree. Document locks auto-acquire via IPC and release on turn end.".into());
                }
            } else {
                cad_lines.push(
                    "New KiCad project: create it with `kicad_edit {path, create: true, ops}` in its own folder (e.g. `boards/<name>/<name>.kicad_pro`).".into(),
                );
                if !e.design.is_empty() {
                    cad_lines.push(e.design.clone());
                }
            }
            let k_status = match (e.kicad.status.as_str(), e.kicad_ipc) {
                ("ok", true) => format!("KiCad {} (CLI `{}`; IPC active).", e.kicad.version, e.kicad.cli),
                ("ok", false) => format!("KiCad {} (CLI `{}`; IPC off — enable in Settings).", e.kicad.version, e.kicad.cli),
                ("stock", _) => format!("Stock KiCad (CLI `{}`; install Backplane KiCad in Settings for IPC).", e.kicad.cli),
                ("old", _) => format!("Old KiCad (CLI `{}`; update to ≥{} in Settings for IPC).", e.kicad.cli, min_version()),
                ("broken", _) => format!("KiCad CLI broken ({}); repair in Settings.", why(&e.kicad.why)),
                ("checking", _) => "KiCad runtime checking.".into(),
                _ => "KiCad not installed (Settings).".into(),
            };
            cad_lines.push(k_status);
            cad_lines.push(
                "KiCad hard rules: always create/edit KiCad projects with `kicad_edit` (`create: true` for new projects) or `kicad_ipc`; \
never write `.kicad_pcb`/`.kicad_sch`/`.kicad_pro`/`.kicad_mod`/`.kicad_dru` directly or via Python S-expression scripts; \
one writer per document; ask before touching items/areas the person selected or edited in the last 2m (`person` field).".into(),
            );
            cad_lines.push(
                "KiCad workflow: read and follow the matching pinned KiStack `SKILL.md` in `<kistack_skills>` before creating/editing schematics, symbols, footprints, or boards (never older copies under `~/.agents/skills`); \
use `pcbparts` MCP tools (`jlc_search`, `jlc_stock_check`, `jlc_get_part`, `cse_search`, `cse_get_kicad`) for parts, footprints, stock, and MPNs; \
Backplane opens unopened docs automatically (never ask the person to open an editor/tab); check `GetNotices` for `ISC_DEFERRED`/`IDS_DEFERRED` merges; \
save milestones and inspect visually with `viewer_render`/`viewer_show`.".into(),
            );
        }
        if include_kicad && e.kicad.status == "ok" && e.kicad_ipc { cad_lines.push(PLACEMENT.into()); }
        if has_altium_files {
            let mut line = format!("Altium projects: {}. Use `altium_write`", if e.altium_projects.is_empty() { e.pro.clone() } else { e.altium_projects.join(", ") });
            if cfg!(windows) {
                line.push_str(" or `altium_status`/`altium_script` (full paths, PreProcess/PostProcess, save after edits).");
            } else {
                line.push_str(" (board edits/ERC/DRC require Altium on Windows).");
            }
            line.push_str(" Read the `altium` skill first; never write binary Altium files directly.");
            cad_lines.push(line);
        }
        // Mechanical CAD (conflict-free: SolidCraft primary when installed, FreeCAD fallback for .FCStd/scripts)
        if include_mech {
            match e.solidcraft {
                "ok" => {
                    let fc = if e.fc.is_empty() { String::new() } else { format!(" FreeCAD (`{}`) only for existing `.FCStd`/scripts.", e.fc) };
                    cad_lines.push(format!("Mechanical CAD: use SolidCraft (`solidcraft_*` MCP tools after reading `solidcraft-cad` skill — never shell `solidcraft-cli` or scripts behind SolidCraft's back while it is open). Edit the canonical `mech/<part>.sc` in place (never create revision-suffixed copies like `*_B.sc`, `*_C.sc`, `*_v2.sc` — git and `solidcraft_checkpoint` preserve history; only create a separate file if explicitly asked for a variant), export `mech/<part>.step` via `solidcraft_export`, and verify with `viewer_render`/`viewer_show`. Never `pip install cadquery` or use ad-hoc OpenSCAD/trimesh scripts unless explicitly requested.{fc}"));
                }
                "missing" => {
                    cad_lines.push("Mechanical CAD: SolidCraft not installed ([Open Settings › CAD](backplane://settings/cad)); FreeCAD fallback in `mech/` (`freecad` skill).".into());
                }
                _ if e.has_mech => {
                    let fc = if e.fc.is_empty() { "FreeCAD missing ([Open Settings › CAD](backplane://settings/cad)).".into() } else { format!("FreeCAD console: `{}` (`freecad` skill).", e.fc) };
                    cad_lines.push(format!("Mechanical CAD: `mech/` — {fc}"));
                }
                _ => {}
            }
        }
        cad_lines.push(DONE_CHECK.into());
        // Project intent, layout, and ordering invariants (concise, only on hardware/CAD projects)
        cad_lines.push(
            "Project files: update `.backplane/intent.md` (`# Goal`, `# Parts`, `# Notes`; no progress/todos) inline only when goals, parts, or constraints change. \
Layout: `boards/<name>/`, `mech/`, `extra/` (never ordered), `mfg/` (generated); offer once before reorganizing.".into(),
        );
        if e.orders_on {
            cad_lines.push(
                "Ordering: Buy it in the thread header handles quotes/orders. Never order, upload/fill manufacturer sites, launch a thread to order, or ask for payment details unprompted; \
only pay or work a fab site when explicitly asked (and within the person's stated limits if card details are provided). \
Use `jlc_search`/`jlc_stock_check`/`jlc_get_part`/`cse_search`/`cse_get_kicad` for parts, set `MPN` on BOM lines, maintain `<name>.fab.json` (`fab-spec` skill), and refer to the manufacturer as \"the fab\" / \"the fab's stock\" (never by brand name).".into(),
            );
        } else {
            cad_lines.push("Ordering is off (Settings → Ordering).".into());
        }
        blocks.push(format!("<cad>\n{}\n</cad>", cad_lines.join("\n")));
    } else if !e.is_bot {
        blocks.push(format!(
            "<project>Project root: `{}`. Update `.backplane/intent.md` (`# Goal`, `# Parts`, `# Notes`; no progress/todos) inline only when the person states a new goal, part, or constraint. {DONE_CHECK}</project>",
            e.root
        ));
    } else {
        // a bot's hardware request may use no word `has_hardware_intent` knows, or reach a process started on a chat turn: both rules ride every bot prompt
        blocks.push(format!("<project>Project root: `{}`. {BOT_WORKSPACE} {DONE_CHECK}</project>", e.root));
    }

    // 3. Orchestration & background work (single crisp block)
    let orch = if e.may_delegate {
        let models = if e.models.is_empty() { String::new() } else { format!(" Models: {}.", e.models) };
        format!(
            "<orchestration>Delegate via `thread_launch` (continuing) or `delegate_task` (bounded); never spawn provider-native subagents. \
Use `model_list` to resolve loose model names. Remote machines (`machine_list`): pass `machine` to `thread_list`/`thread_launch`; remote thread IDs have form `<link>~<id>`.{models} \
Background jobs: `work_run`/`work_watch` with optional named locks (`lock_acquire`/`lock_release`).</orchestration>"
        )
    } else {
        "<orchestration>At delegation depth limit: complete the task yourself. Background jobs: `work_run`/`work_watch`.</orchestration>".into()
    };
    blocks.push(orch);

    // 4. Secrets / API keys (preserve all hard security invariants, compact form)
    if !e.keys.is_empty() {
        blocks.push(compact_keys_block(&e.keys));
    }

    // 5. Paired machines (already compact)
    if !e.machines.is_empty() {
        blocks.push(e.machines.clone());
    }

    // 6. macOS TCC privacy guardrail (OS-specific hard invariant, compact on frontier)
    let mac_note = macos_privacy_for_tier(cfg!(target_os = "macos"), e.tier);
    if !mac_note.is_empty() {
        blocks.push(mac_note.into());
    }

    // 7. Active KiCad routing plan & simulation (only when KiCad board/sch + runtime supports it)
    if has_kicad_files && e.kicad.status == "ok" && e.kicad_ipc {
        let runtime = crate::files::kicad::ipc::read_runtime(std::path::Path::new(&e.kicad.cli));
        if kicad_board && crate::plan::plans(&e.kicad.status, &e.kicad.version, &runtime.caps) {
            blocks.push(crate::plan::guidance_for_tier(e.tier, e.routing_plan));
        }
        if kicad_schematic && runtime.caps.iter().any(|c| c == crate::files::kicad::ksim::CAP) {
            blocks.push(T::PROMPT_SIM.into());
        }
    }

    // 8. KiStack skills (on KiCad/Altium, greenfield, and hardware-intent threads; pinned paths beat stale user copies)
    if include_kicad || has_altium_files {
        if let Some(k) = e.kistack.as_ref().filter(|k| !k.skills.is_empty()) {
            let list = k.skills.iter().map(|(n, _, p)| format!("- {n}: `{p}`")).collect::<Vec<_>>().join("\n");
            blocks.push(format!(
                "<kistack_skills root=\"{}\">\nRead and follow the matching pinned SKILL.md before creating or editing any KiCad schematic, symbol, footprint, or PCB (use this pinned copy, never older copies under `~/.agents/skills`):\n{list}\n</kistack_skills>",
                k.dir
            ));
        }
    }

    // 9. Bundled skills if explicitly passed
    if !e.skills.is_empty() {
        let list = e.skills.iter().map(|(n, d, p)| format!("- {n}: {d} (`{p}`)")).collect::<Vec<_>>().join("\n");
        blocks.push(format!("<backplane_skills>\n{list}\n</backplane_skills>"));
    }

    // 10. Progressive disclosure trigger (only topics that add detail in this mode, with unambiguous hardware requirement on coding repos)
    if include_hardware {
        if has_kicad_files && e.routing_plan {
            blocks.push("<on_demand>Call `harness_guide(topic)` if you need: `plan` (full corridor/plane floorplan rules), `ordering` (fab-spec/manufacturing-review details), `skills` (full skill index).</on_demand>".into());
        } else if include_kicad && !has_kicad_files {
            blocks.push("<on_demand>Call `harness_guide(topic)` if you need: `kicad` (full `kicad_edit` op ref & schematic capture guide), `cad` (SolidCraft/FreeCAD/Altium details), `ordering` (fab-spec/manufacturing-review details), `skills` (full skill index).</on_demand>".into());
        } else {
            blocks.push("<on_demand>Call `harness_guide(topic)` if you need: `ordering` (fab-spec/manufacturing-review details), `skills` (full skill index).</on_demand>".into());
        }
    } else if e.is_bot {
        blocks.push("<on_demand>Call `harness_guide(topic)` when needed — required before any KiCad, PCB/schematic, mechanical CAD, or ordering work (never bypass Backplane tools with ad-hoc scripts): `browser_tasks` (saved browser task protocol), `kicad` (KiCad workflow, KiStack skills, `kicad_edit` op ref), `cad` (SolidCraft/FreeCAD/Altium), `ordering` (fab.json/Buy it), `skills` (omitted CAD/ordering skills).</on_demand>".into());
    } else {
        blocks.push("<on_demand>If the task involves KiCad, PCB/schematic design, mechanical CAD/enclosures, or fabrication/ordering, calling `harness_guide(topic)` first and using Backplane's native tools (`kicad_edit`, `solidcraft_*`, `pcbparts`, `viewer_render`/`viewer_show`) is required — never bypass them with ad-hoc scripts. Topics: `kicad` (KiCad workflow, pinned KiStack skills, `kicad_edit` op ref), `cad` (SolidCraft/FreeCAD/Altium), `ordering` (fab.json/Buy it/layout), `skills` (omitted CAD/ordering skills).</on_demand>".into());
    }

    // 11. Buy thread workflow
    if e.buy {
        blocks.push(T::ORDER_PROMPT_BUY[0].into());
    }

    let s = blocks.join("\n\n");
    let l = lang_line(&e.lang);
    if l.is_empty() { s } else { format!("{s}\n{l}") }
}

/// Compact `<secrets>` / `<api_keys>` for frontier tier while preserving every security invariant and key name.
fn compact_keys_block(raw: &str) -> String {
    let mut parts = Vec::new();
    // Preserve <api_keys> verbatim if present (rare, contains shell sourcing recipe)
    if let Some(start) = raw.find("<api_keys>") {
        if let Some(end) = raw.find("</api_keys>") {
            parts.push(raw[start..end + "</api_keys>".len()].to_string());
        }
    }
    if let Some(start) = raw.find("<secrets>") {
        if let Some(end) = raw.find("</secrets>") {
            let inner = &raw[start + "<secrets>".len()..end];
            let set_part = if let Some(i) = inner.find("Set now: ") {
                let rest = &inner[i + "Set now: ".len()..];
                let list = rest.split(". ").next().unwrap_or("");
                format!("Set: {list}. ")
            } else {
                "None set. ".into()
            };
            parts.push(format!(
                "<secrets>Vault secrets (opaque to you). {set_part}Use only via `secret_run` (`env`/`files`, output masked). Never ask to paste secrets in chat or write values to files/commands/messages; call `secret_request {{name, purpose}}` and end your turn.</secrets>"
            ));
        }
    }
    if parts.is_empty() { raw.to_string() } else { parts.join("\n\n") }
}

/// Prompt guidance injected on macOS so agents never run unfiltered recursive searches over `$HOME`
/// (e.g. `find ~`, `rg ~`, `ls -R ~`) that descend into `~/Pictures/Photos Library.photoslibrary`
/// or `~/Library/Application Support/AddressBook` and trigger macOS TCC popups blamed on `Backplane.app`.
pub fn macos_privacy(is_macos: bool) -> &'static str {
    if !is_macos { return "" }
    "<macos_privacy>\nOn macOS, never run unfiltered recursive searches over `$HOME` (such as `find ~`, `rg ~`, or `ls -R ~`): traversing `~/Pictures`, `~/Library`, `~/Music`, `~/Movies`, `~/Desktop`, `~/Documents`, or `~/Downloads` triggers macOS Photo Library, Contacts, and Files & Folders privacy prompts attributed to `Backplane.app`. Search the specific config or app folder (for example `~/.config`, `~/Library/Application Support/<AppName>`, or the project folder) or explicitly prune `~/Library`, `~/Pictures`, `~/Movies`, `~/Music`, and `*.photoslibrary`.\n</macos_privacy>"
}

/// Model-tier-aware macOS TCC privacy guardrail.
pub fn macos_privacy_for_tier(is_macos: bool, tier: super::tier::ModelTier) -> &'static str {
    if !is_macos { return "" }
    if !tier.is_frontier() { return macos_privacy(true) }
    "<macos_privacy>On macOS, never run unfiltered recursive searches over `$HOME` (`find ~`, `rg ~`, `ls -R ~`): target a specific folder (e.g. `~/.config` or the project) or prune `~/Library`, `~/Pictures`, `~/Music`, `~/Movies`, `~/Desktop`, `~/Documents`, `~/Downloads`, and `*.photoslibrary` to avoid TCC prompts.</macos_privacy>"
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    #[test] fn macos_privacy_guidance_warns_against_unfiltered_home_scans() {
        assert_eq!(macos_privacy(false), "");
        let m = macos_privacy(true);
        assert!(m.contains("<macos_privacy>") && m.contains("find ~") && m.contains("~/Library") && m.contains("*.photoslibrary"));
    }
    #[test] fn mixed_cad_discovery_agrees_with_the_canonical_viewer() {
        let r = crate::plat::tmp::dir("in-mixed-cad");
        let touch = |p: std::path::PathBuf| { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, "x").unwrap() };
        touch(r.join("boards/modern/Board.kicad_pro"));
        touch(r.join("boards/modern/Board.kicad_pcb"));
        touch(r.join("legacy/Board.PrjPcb"));
        touch(r.join(".backplane/worktrees/shadow/Shadow.PrjPcb"));
        let root = r.to_str().unwrap();
        let f = read_cad(root);
        assert!(f.canonical.pro.ends_with("Board.kicad_pro"));
        assert_eq!(f.kicad, ["boards/modern/Board.kicad_pro"]);
        assert_eq!(f.altium, ["legacy/Board.PrjPcb"]);
        std::fs::write(r.join(".backplane.json"), r#"{"project":"legacy/Board.PrjPcb"}"#).unwrap();
        let f = read_cad(root);
        assert!(f.canonical.pro.ends_with("Board.PrjPcb"));
        assert_eq!(f.kicad, ["boards/modern/Board.kicad_pro"]);
        assert_eq!(f.altium, ["legacy/Board.PrjPcb"]);
    }
    #[test] fn cad_guidance_follows_the_project_formats() {
        let mut e = PromptEnv { root: "/project".into(), pro: "/project/Board.PrjPcb".into(), pcb: "/project/Board.PcbDoc".into(), ..Default::default() };
        let s = build(&e);
        assert!(s.contains("<backplane_altium>") && !s.contains("<kicad_runtime>"));
        assert!(s.contains("Canonical project: `/project/Board.PrjPcb`"));
        e.all = "boards/Board.kicad_pro".into();
        let s = build(&e);
        assert!(s.contains("<backplane_altium>") && s.contains("<kicad_runtime>"));
        assert!(s.contains("Additional KiCad project files") && s.contains("Canonical project: `/project/Board.PrjPcb`"));
        e.pro = "/project/boards/Board.kicad_pro".into();
        e.altium_projects = vec!["legacy/Board.PrjPcb".into()];
        let s = build(&e);
        assert!(s.contains("<backplane_kicad_board_editing>") && s.contains("<backplane_altium>"));
        assert!(s.contains("project: `/project/boards/Board.kicad_pro`") && s.contains("`legacy/Board.PrjPcb`"));
        e.altium_projects.clear();
        assert!(!build(&e).contains("<backplane_altium>"));
    }
    #[test] fn empty_folder_with_altium_installed_gets_altium_and_kicad_guidance() {
        let e = PromptEnv { root: "/project".into(), ..Default::default() };
        let s = build(&e);
        assert!(!s.contains("<backplane_altium>") && s.contains("<kicad_runtime>"));

        let e = PromptEnv { root: "/project".into(), altium_installed: true, ..Default::default() };
        let s = build(&e);
        assert!(s.contains("<backplane_altium>"), "{s}");
        assert!(s.contains(".PrjPcb, created when missing"), "{s}");
        assert!(s.contains("<backplane_cad_projects>") && s.contains("No Altium project (.PrjPcb) yet (`altium_write` creates one when missing)."), "{s}");
        assert!(s.contains("<backplane_kicad_board_editing>") && s.contains("<kicad_runtime>") && s.contains("<backplane_project>"), "{s}");

        let e = PromptEnv { root: "/project".into(), pro: "/project/boards/Board.kicad_pro".into(), altium_installed: true, ..Default::default() };
        let s = build(&e);
        assert!(!s.contains("<backplane_altium>") && !s.contains("<backplane_cad_projects>"), "{s}");
    }
    #[test] fn cad_projects_flags_bare_kicad_pcb_and_empty_folder() {
        let r = crate::plat::tmp::dir("cad-flags");
        std::fs::create_dir_all(&r).unwrap();
        let root = r.to_str().unwrap();
        let empty = read_cad(root);
        assert!(!empty.has_altium() && !empty.has_kicad());

        std::fs::write(r.join("Bare.kicad_pcb"), "(kicad_pcb)").unwrap();
        let bare = read_cad(root);
        assert!(!bare.has_altium() && bare.has_kicad());
    }
    const GOLD: &str = include_str!("../../../../test/agents/fixtures/argv-default.json");
    pub fn gold() -> (String, serde_json::Value) { let a: Vec<String> = serde_json::from_str(GOLD).unwrap(); let i = a.iter().position(|x| x == "--append-system-prompt").unwrap(); (a[i + 1].clone(), serde_json::json!(a)) }
    pub fn gold_env() -> PromptEnv {
        PromptEnv { fc: "/home/h/.local/bin/freecadcmd".into(), render: "/home/h/Documents/i2cjak/backplane-gpui/build/gpui/backplane-serve-current".into(),
            kicad: Kicad { status: "stock".into(), cli: "/home/h/.local/bin/kicad-cli".into(), version: "10.0.7".into(), ..Default::default() }, kicad_ipc: true,
            models: "claude (fable, opus, sonnet, haiku); codex (gpt-6.1-sol, gpt-6-astra, gpt-6.1-terra, gpt-6-sol, gpt-6-luna, gpt-5.6-sol, gpt-5.6-terra, gpt-5.6-luna)".into(),
            root: "/home/h/Documents/i2cjak/backplane-gpui/build/gpui/results/agents/argv2/work/fixroot".into(), keys: secrets(&[]), ..Default::default() }
    }
    #[test] fn assembled_prompt_matches_the_golden_fixture() {
        let (want, _) = gold(); let got = build(&gold_env());
        // the fixture is the prompt of every platform; macOS adds its own note (tested above), taken out here before the two are compared
        let note = macos_privacy(cfg!(target_os = "macos")); let got = if note.is_empty() { got } else { got.replacen(&format!("\n\n{note}"), "", 1) };
        if got != want { let i = got.chars().zip(want.chars()).position(|(a, b)| a != b).unwrap_or(got.len().min(want.len())); panic!("differs at {i} (assembled {} bytes, fixture {}):\nassembled …{}\nfixture   …{}", got.len(), want.len(), got.chars().skip(i.saturating_sub(40)).take(120).collect::<String>(), want.chars().skip(i.saturating_sub(40)).take(120).collect::<String>()) }
    }
    #[test] fn guided_placement_is_default_on_both_kicad_prompt_tiers() {
        use crate::agents::tier::ModelTier;
        for tier in [ModelTier::Standard, ModelTier::Frontier] {
            let mut e = PromptEnv { tier, pcb: "/p/b.kicad_pcb".into(), ..Default::default() };
            e.kicad.status = "ok".into();
            assert_eq!(build(&e).matches("place_board").count(), 1);
            e.kicad_ipc = false;
            assert!(!build(&e).contains("place_board"));
        }
    }
    #[test] fn kicad_words_follow_the_status() {
        let k = |s: &str| Kicad { status: s.into(), cli: "/k".into(), version: "1".into(), commit: "abc".into(), why: "no\nmore".into() };
        assert!(kicad(&k("ok"), true).contains("`kicad_ipc_status`"));
        assert!(kicad(&k("ok"), true).contains("Load and follow the matching KiStack skill") && kicad(&k("ok"), true).contains("then start edits with `kicad_edit`"));
        assert!(kicad(&k("ok"), false).contains("turned off")); assert!(kicad(&k("broken"), true).contains("doesn't run (no)"));
        { let mut e = PromptEnv { pcb: "/p/b.kicad_pcb".into(), ..Default::default() }; e.kicad.status = "ok".into(); e.kicad.version = "10.99.0-bp.11".into(); assert!(build(&e).contains("<backplane_routing_plan>"));
            assert!(build(&e).contains("Plan before routing is off") && !build(&e).contains("plan_approve"), "off unless the person turns it on: route as asked");
            e.routing_plan = true; assert!(build(&e).contains("plan_approve") && !build(&e).contains("is off")); e.routing_plan = false; e.kicad.version = "10.99.0-bp.10".into(); assert!(!build(&e).contains("<backplane_routing_plan>"), "the plan API came with bp.11"); e.kicad.status = "stock".into(); assert!(!build(&e).contains("<backplane_routing_plan>"), "stock KiCad has no plan API"); }
        assert!(kicad(&k("missing"), true).contains("isn't installed")); assert!(kicad(&k("old"), true).contains(min_version()));
    }
    #[test] fn project_lists_the_files_it_has() {
        let p = project("/r", "a.kicad_pro", "a.kicad_pcb", "", "a.kicad_pro\nb/b.kicad_pro");
        assert!(p.contains("canonical KiCad files:\n- project: `a.kicad_pro`\n- board: `a.kicad_pcb`\nWork on these")); assert!(p.contains("several KiCad projects") && p.contains("\n- `b/b.kicad_pro`"));
        assert!(project("/r", "", "", "", "").contains("No KiCad project was found"));
        let locks = vec![("/r/a.kicad_pcb".to_string(), "kicad-a-pcb-01234567".to_string())];
        let p = project_locked("/r", "a.kicad_pro", "a.kicad_pcb", "", "", &design_words("/r", Some(("/r/.backplane/worktrees/x", "backplane/x")), &locks));
        assert!(p.contains("your working folder") && p.contains("`/r/.backplane/worktrees/x` on branch `backplane/x`") && p.contains("`a.kicad_pcb`: `kicad-a-pcb-01234567`") && p.contains("released when your turn ends"), "{p}");
        assert!(design_words("/r", None, &locks).contains("never edit a worktree copy"));
    }
    #[test] fn a_delegated_task_at_the_depth_limit_may_not_delegate() { assert!(orchestration(false, "m").contains("depth limit") && !orchestration(false, "m").contains("Models available")); }
    #[test] fn solidcraft_is_named_only_where_its_program_is() {
        let mut e = gold_env(); assert!(!build(&e).contains("backplane_solidcraft"));
        e.solidcraft = "missing"; let s = build(&e); assert!(s.contains("not installed on this machine") && s.contains("backplane://settings/cad"), "{s}");
        e.solidcraft = "ok"; let s = build(&e);
        assert!(s.contains("<backplane_solidcraft>") && s.contains("`solidcraft-cad` skill") && s.find("<backplane_mechanical>") < s.find("<backplane_solidcraft>"), "{s}");
        assert!(s.contains("Edit the canonical `mech/<part>.sc` file in place"), "{s}");
        assert!(s.contains("Never create revision-suffixed copies") && s.contains("`solidcraft_checkpoint`"), "{s}");
        assert!(s.contains("never shell `solidcraft-cli`") && s.contains("Never write `.sc` files behind SolidCraft's back"), "{s}");
        // Frontier CAD prompt preserves the same canonical in-place and MCP-not-CLI rules
        e.tier = crate::agents::tier::ModelTier::Frontier;
        e.has_mech = true;
        let fr = build(&e);
        assert!(fr.contains("never shell `solidcraft-cli`") && fr.contains("Edit the canonical `mech/<part>.sc` in place") && fr.contains("revision-suffixed copies"), "{fr}");
    }
    #[test] fn the_bundled_skills_are_named_with_their_files() {
        let mut e = gold_env(); e.skills = vec![("sendcutsend".into(), "Design parts for SendCutSend.".into(), "/h/bundled/skills/sendcutsend/SKILL.md".into())];
        let s = build(&e);
        assert!(s.contains("<backplane_skills>Backplane's own skills, for every agent whatever its provider: before work one of them covers, read its SKILL.md completely and follow it.\n- sendcutsend: Design parts for SendCutSend. Read \"/h/bundled/skills/sendcutsend/SKILL.md\"</backplane_skills>"), "{s}");
        assert!(!build(&gold_env()).contains("<backplane_skills>"));
        assert!(order_project(true).contains("`manufacturing-review`"));
    }
    #[test] fn kistack_is_named_with_its_files_only_when_the_agent_has_it() {
        let e = gold_env(); let s = build(&e);
        assert!(!s.contains("</kistack_skills>"));
        let mut e = e;
        e.kistack = Some(crate::agents::kistack::Copy { dir: "/skills/kistack".into(), rev: crate::agents::kistack::REV.into(), pinned: true,
            skills: vec![("kicad-schematic".into(), "Draw schematics.".into(), "/skills/kistack/schematic/SKILL.md".into())] });
        let s = build(&e);
        assert!(s.contains("MANDATORY: Use KiStack as the default skill set") && s.contains("kistack:kicad-schematic") && s.contains("/skills/kistack/schematic/SKILL.md"));
        assert!(s.contains("including in a new project with no KiCad files yet"), "{s}");
        assert!(s.contains("load and follow the matching KiStack skill"), "PROMPT_BOARD should mandate KiStack before kicad_edit");
    }
    #[test] fn buy_workflow_is_loaded_on_demand() {
        let mut e = gold_env();
        assert!(!build(&e).contains("<backplane_buy>"));
        e.buy = true;
        e.lang = "en".into();
        let s = build(&e);
        assert!(s.contains(T::ORDER_PROMPT_BUY[0]) && !s.contains("manifest.json"));
        assert!(s.ends_with("Keep code, commands, paths and identifiers as they are."));
    }
    #[test] fn api_key_names_are_read_from_the_file_and_the_block_never_holds_a_value() {
        let names = key_names("# c\nOPENAI_API_KEY='sk-secret'\n\nbad name=1\n1X=2\nLONE\nGH_TOKEN='a=b'\n"); assert_eq!(names, ["OPENAI_API_KEY", "GH_TOKEN"]);
        let b = api_keys("/h/secrets/api.env", &names); assert!(b.starts_with("<api_keys>The user keeps API keys for you in `/h/secrets/api.env` (`NAME='value'` lines): `OPENAI_API_KEY`, `GH_TOKEN`. ")); assert!(b.contains("set -a; . '/h/secrets/api.env'; set +a") && b.contains("Bearer $OPENAI_API_KEY") && b.ends_with("</api_keys>")); assert!(!b.contains("sk-secret"));
        assert_eq!(api_keys("/p", &[]), ""); assert!(api_keys("/it's", &["A".into()]).contains("'/it'\\''s'"));
        assert_eq!(key_name("my-key"), "MY_KEY"); assert_eq!(key_name("9a"), "_9A");
    }
    #[test] fn background_work_bounds_external_clis_and_looks_in_the_project_first() { let b = background(); assert!(b.contains("`node_modules/.bin`") && b.contains("`npx --no-install <tool>`") && b.contains("time limit") && b.contains("prints nothing"), "{b}"); assert!(build(&gold_env()).contains(b), "every agent gets it"); }
    #[test] fn secrets_name_what_is_set() { assert!(secrets(&["a".into(), "b".into()]).contains("Set now: `a`, `b`. ")); assert!(secrets(&[]).contains("None is set yet. ")); }
    #[test] fn the_freecad_gui_sits_beside_the_console_program() { assert_eq!(mech_gui("/x/freecadcmd"), "/x/freecad"); assert_eq!(mech_gui("/a/Resources/bin/freecadcmd"), "/a/MacOS/FreeCAD"); assert_eq!(mech_gui("C:\\F\\FreeCADCmd.exe"), "C:\\F\\FreeCAD.exe"); }

    #[test] fn greenfield_project_detection_distinguishes_empty_from_software_repos() {
        assert!(!is_greenfield_project(""));
        assert!(!is_greenfield_project("/nonexistent/synthetic/demo"));

        let empty = crate::plat::tmp::dir("greenfield-empty");
        std::fs::create_dir_all(empty.join(".git")).unwrap();
        std::fs::create_dir_all(empty.join(".backplane")).unwrap();
        std::fs::create_dir_all(empty.join("docs")).unwrap();
        std::fs::write(empty.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(empty.join("README.md"), "# New Project\n").unwrap();
        assert!(is_greenfield_project(&empty.to_string_lossy()));

        std::fs::write(empty.join("Cargo.toml"), "[package]\nname = \"app\"\n").unwrap();
        assert!(!is_greenfield_project(&empty.to_string_lossy()));

        let nested = crate::plat::tmp::dir("greenfield-nested-src");
        std::fs::create_dir_all(nested.join("src")).unwrap();
        std::fs::write(nested.join("src/main.rs"), "fn main() {}\n").unwrap();
        assert!(!is_greenfield_project(&nested.to_string_lossy()));
    }

    #[test] fn hardware_intent_detection_catches_neutral_hardware_prompts_and_ignores_software_prompts() {
        // Neutral hardware prompt that never names KiCad, KiStack, SolidCraft, or pcbparts
        assert!(has_hardware_intent(
            "Design a complete, handheld, battery-powered AI-agent voice console from scratch. \
             Main MCU: Nordic nRF54LM20B (QFN package). Cellular: Nordic nRF9151 SiP."
        ));
        assert!(has_hardware_intent("Build a 4-layer USB-C breakout PCB with STM32H7 and decoupling caps"));
        assert!(has_hardware_intent("Model a 3D-printable enclosure with M3 mounting holes and standoffs"));
        assert!(has_hardware_intent("Check the BOM and pick an in-stock LDO regulator with an MPN"));
        assert!(has_hardware_intent("Wire the I2C sensor and pull-up resistor to the header"));

        // Pure software prompts stay false (no false positives from words like cascade, simple, spin, SOC 2)
        assert!(!has_hardware_intent("Fix the memory leak in native/host/src/agents/mod.rs and run cargo test"));
        assert!(!has_hardware_intent("Add a dark mode toggle and cascade styles on the React settings page"));
        assert!(!has_hardware_intent("Write a simple Python script to parse CSV logs and spin up a worker"));
        assert!(!has_hardware_intent("Audit SOC 2 compliance and optimize the PostgreSQL query plan"));
        assert!(!has_hardware_intent("Update README.md and GitHub Actions workflow"));
    }

    #[test] fn frontier_greenfield_and_hardware_intent_include_mandatory_cad_rules_while_coding_stays_lean() {
        let base_env = || PromptEnv {
            root: "/home/user/projects/demo".into(),
            kicad: Kicad {
                status: "ok".into(),
                cli: "/home/user/.backplane/kicad/10.99.0-bp.13.5/bin/kicad-cli".into(),
                version: "10.99.0-bp.13.5".into(),
                commit: "bp135".into(),
                why: String::new(),
            },
            kicad_ipc: true,
            kistack: Some(crate::agents::kistack::Copy {
                dir: "/home/user/.backplane/kistack".into(),
                rev: "c42eda61158c".into(),
                pinned: true,
                skills: vec![
                    ("kicad-schematic".into(), "Draw schematics.".into(), "/home/user/.backplane/kistack/skills/schematic/SKILL.md".into()),
                    ("kicad-layout".into(), "Layout boards.".into(), "/home/user/.backplane/kistack/skills/layout/SKILL.md".into()),
                ],
            }),
            solidcraft: "ok",
            tier: super::super::tier::ModelTier::Frontier,
            ..Default::default()
        };

        // 1. Greenfield empty project gets full hardware/CAD instructions and <kistack_skills>
        let mut green = base_env();
        green.greenfield = true;
        let gs = build(&green);
        assert!(gs.contains("<cad>") && gs.contains("<kistack_skills"), "{gs}");
        assert!(gs.contains("10.99.0-bp.13.5") && gs.contains("IPC active"), "{gs}");
        assert!(gs.contains("kicad_edit {path, create: true, ops}"), "{gs}");
        assert!(gs.contains("Python S-expression"), "{gs}");
        assert!(gs.contains("jlc_search") && gs.contains("cse_get_kicad"), "{gs}");
        assert!(gs.contains("solidcraft_*") && gs.contains("pip install cadquery"), "{gs}");
        assert!(gs.contains("viewer_render") && gs.contains("viewer_show"), "{gs}");
        assert!(gs.contains("/home/user/.backplane/kistack/skills/schematic/SKILL.md"), "{gs}");

        // 2. Non-empty software repo with hardware-intent prompt also gets full hardware/CAD instructions
        let mut hw = base_env();
        hw.hardware_intent = true;
        let hs = build(&hw);
        assert!(hs.contains("<cad>") && hs.contains("<kistack_skills") && hs.contains("solidcraft_*"), "{hs}");

        // 3. Pure software repo stays lean, with unambiguous required <on_demand> guidance
        let coding = base_env();
        let cs = build(&coding);
        assert!(!cs.contains("<cad>") && !cs.contains("<kistack_skills"), "{cs}");
        assert!(cs.contains("harness_guide(topic)") && cs.contains("is required"), "{cs}");
        assert!(cs.contains("kicad_edit") && cs.contains("solidcraft_*") && cs.contains("pcbparts"), "{cs}");

        // 4. Bot on greenfield dir without hardware intent stays lean
        let mut bot = base_env();
        bot.is_bot = true;
        bot.greenfield = true;
        let bs = build(&bot);
        assert!(!bs.contains("<cad>") && !bs.contains("<kistack_skills"), "{bs}");
    }
    /// #2410: an assistant thread built an Arduino board with six fan headers where an RP2040 board with three, USB-C, a 3.3 V regulator and a
    /// temperature sensor was asked for, in its own worktree, and called it done because ERC/DRC were clean.
    #[test] fn hardware_prompts_check_the_request_before_done_and_bots_build_in_the_named_project() {
        let std_env = gold_env();
        let mut fr_hw = gold_env(); fr_hw.tier = super::super::tier::ModelTier::Frontier; fr_hw.hardware_intent = true;
        for (name, e) in [("standard", &std_env), ("frontier", &fr_hw)] {
            let p = build(e);
            assert!(p.contains(DONE_CHECK), "{name}: {p}");
            assert!(!p.contains(BOT_WORKSPACE), "{name}: a project thread is not told it is in a bot workspace");
        }
        assert!(DONE_CHECK.contains("ERC/DRC clean is not done") && DONE_CHECK.contains("not from memory") && DONE_CHECK.contains("`ask_user` first, also when a part cannot be had") && DONE_CHECK.contains("list that item as not met") && DONE_CHECK.contains("never call it done"));
        assert!(DONE_CHECK.contains("{find: {kind: \"symbol\"}}"), "names a read-back op kicad_edit has");
        let (mut std_bot, mut fr_bot) = (gold_env(), fr_hw.clone()); std_bot.is_bot = true; fr_bot.is_bot = true;
        for (name, e) in [("standard", &std_bot), ("frontier", &fr_bot)] {
            let p = build(e);
            assert!(p.contains(BOT_WORKSPACE) && p.contains(DONE_CHECK), "{name}: {p}");
        }
        // in the frontier `<cad>` block, the bot line comes straight after the root it qualifies, ahead of "New KiCad project: create it ..."
        let p = build(&fr_bot); let (root, bot, new) = (p.find("Project root:").unwrap(), p.find(BOT_WORKSPACE).unwrap(), p.find("New KiCad project").unwrap());
        assert!(root < bot && bot < new, "{p}");
        assert!(BOT_WORKSPACE.contains("`thread_launch` with its `project`") && BOT_WORKSPACE.contains("name the folder used"));
        // without a hardware word (or on a process started for a chat turn) a frontier bot still has both, and a project thread the done rule
        let mut fr_chat_bot = fr_bot.clone(); fr_chat_bot.hardware_intent = false;
        let p = build(&fr_chat_bot); assert!(!p.contains("<cad>") && p.contains(BOT_WORKSPACE) && p.contains(DONE_CHECK), "{p}");
        let mut fr_chat = fr_hw.clone(); fr_chat.hardware_intent = false;
        let p = build(&fr_chat); assert!(!p.contains("<cad>") && !p.contains(BOT_WORKSPACE) && p.contains(DONE_CHECK), "{p}");
    }
}
