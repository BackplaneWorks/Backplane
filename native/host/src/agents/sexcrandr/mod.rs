//! Photoreal native PCB studio renderer (`sexcrandr` / UI name `SexyRendr`).
//!
//! Exposes `sexcrandr_status`, `sexcrandr_render`, and `sexcrandr_open` to agents, plus
//! `open_viewer` for the GPUI viewer toolbar's **SexyRendr** companion window button.
pub(crate) mod pane;
pub(crate) mod runtime;
pub(crate) mod mobile;
mod live;

use crate::{
    files::kicad::{canonical, ipc, project},
    hub::Hub,
    proc::{tokio_cmd, Kind},
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Component, Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    time::timeout,
};

pub const SHOTS: &[&str] = &[
    "hero", "closeup", "corner", "edge", "top", "bottom", "front", "back", "left", "right",
];
pub const STUDIOS: &[&str] = &["dark", "light", "kicad", "transparent"];
pub const MODES: &[&str] = &["pathtrace", "deferred"];
pub const HDRIS: &[&str] = &[
    "",
    "studio_small_09",
    "studio_kontrast_03",
    "ferndale_studio_11",
    "wooden_studio_09",
    "wooden_studio_15",
    "neon_photostudio",
    "aerodynamics_workshop",
    "machine_shop_02",
    "autoshop_01",
    "artist_workshop",
    "paul_lobe_haus",
    "venice_sunset",
    "shanghai_bund",
];

pub fn tools() -> Vec<Value> {
    let size = json!({"type":"integer","minimum":128,"maximum":4096});
    vec![
        json!({
            "name": "sexcrandr_status",
            "description": "Probe the native SexyRendr (sexcrandr) wgpu-native GPU Path Tracer & Deferred PCB studio renderer, shaders, kicad-cli, and available shots and HDRIs.",
            "annotations": {"readOnlyHint": true},
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": [],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sexcrandr_render",
            "description": "Render a photoreal Cycles-grade studio PNG of a KiCad PCB using native SexyRendr (wgpu-native Metal/Vulkan GPU 4-bounce MIS path tracer + OIDN v2.5.1, organic FR4 weave, solder fillets, procedural 3D fallbacks, macro bokeh DoF, Blender 5 AgX). Auto-detects the project's .kicad_pcb if pcb is omitted.",
            "annotations": {"readOnlyHint": false},
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pcb": {"type": "string", "description": "Optional path to a .kicad_pcb (relative to project or absolute inside project). Defaults to the project's PCB."},
                    "out": {"type": "string", "description": "Optional output PNG path under the project (default renders/<board>_<shot>.png)."},
                    "shot": {"type": "string", "enum": SHOTS, "description": "Camera preset (default hero)."},
                    "studio": {"type": "string", "enum": STUDIOS, "description": "Backdrop preset (default dark)."},
                    "hdri": {"type": "string", "enum": HDRIS, "description": "Optional bundled CC0 studio or environment HDRI name (empty = procedural 4-softbox studio)."},
                    "mode": {"type": "string", "enum": MODES, "description": "Render engine mode (default pathtrace: GPU multi-bounce MIS path tracer + OIDN; deferred: ultra-fast studio rasterizer)."},
                    "width": size,
                    "height": size,
                    "samples": {"type": "integer", "minimum": 1, "maximum": 256, "description": "Accumulation samples (default 32 for path tracing + OIDN, 64 for deferred; up to 256)."},
                    "ortho": {"type": "boolean", "description": "Orthographic projection (default false)."},
                    "dof": {"type": "boolean", "description": "Physical bokeh depth of field (default true)."},
                    "mat": {"type": "boolean", "description": "Sleek matte-black metric cutting mat tabletop with Backplane logo (default true). Set false for plain obsidian slate."},
                    "fstop": {"type": "number", "minimum": 1.4, "maximum": 64.0},
                    "focus_offset": {"type": "number", "minimum": -15.0, "maximum": 15.0, "description": "Optional fine focus nudge in mm."},
                    "focus_stack": {"type": "integer", "minimum": 1, "maximum": 11, "description": "Optional photographic focus-stack plane count (legacy Filament mode)."},
                    "exposure": {"type": "number", "minimum": -6.0, "maximum": 6.0},
                    "yaw": {"type": "number", "minimum": -360.0, "maximum": 360.0},
                    "pitch": {"type": "number", "minimum": -90.0, "maximum": 90.0},
                    "watermark": {"type": "boolean", "description": "Stamp bottom-left Backplane lockup and render specs (default false)."},
                    "force_prepare": {"type": "boolean", "description": "Force re-synthesizing board PBR textures and 3D fallbacks."}
                },
                "required": [],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sexcrandr_open",
            "description": "Launch the interactive native SexyRendr companion studio window (wgpu Metal/Vulkan + live progressive path tracer + Dear ImGui) detached on a KiCad PCB.",
            "annotations": {"readOnlyHint": false},
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pcb": {"type": "string", "description": "Optional path to a .kicad_pcb. Defaults to the project's PCB."},
                    "shot": {"type": "string", "enum": SHOTS},
                    "studio": {"type": "string", "enum": STUDIOS},
                    "hdri": {"type": "string", "enum": HDRIS},
                    "mat": {"type": "boolean", "description": "Sleek matte-black metric cutting mat tabletop (default true)."},
                    "width": size,
                    "height": size,
                    "force_prepare": {"type": "boolean"}
                },
                "required": [],
                "additionalProperties": false
            }
        }),
    ]
}

fn gpu_api_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Metal"
    } else if cfg!(windows) {
        "D3D12"
    } else {
        "Vulkan"
    }
}

fn backend_label(is_wgpu: bool, mode: &str) -> String {
    let api = gpu_api_label();
    if is_wgpu {
        if mode == "deferred" {
            format!("wgpu Deferred ({api})")
        } else {
            format!("wgpu Path Tracer + OIDN ({api})")
        }
    } else {
        format!("Google Filament ({api})")
    }
}

fn safe_rel_path(root: &Path, raw: &str) -> Result<PathBuf> {
    ensure!(root.is_absolute(), "Missing project root");
    let path = Path::new(raw);
    let rel = if path.is_absolute() {
        path.strip_prefix(root).context("Path escapes project root")?
    } else {
        path
    };
    ensure!(rel.file_name().is_some(), "Missing file name");
    let mut candidate = root.to_owned();
    for part in rel.components() {
        if part == Component::CurDir {
            continue;
        }
        ensure!(matches!(part, Component::Normal(_)), "Invalid project path");
        candidate.push(part);
        // Include the leaf and dangling links. New output directories may not exist yet.
        match fs::symlink_metadata(&candidate) {
            Ok(meta) => {
                ensure!(!meta.is_symlink(), "Linked render paths are not supported");
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    ensure!(meta.file_attributes() & 0x400 == 0, "Unexpected reparse point");
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(candidate)
}

fn resolve_pcb(project_root: &Path, explicit: Option<&str>) -> Result<PathBuf> {
    ensure!(project_root.is_absolute(), "Missing project root");
    let design = canonical::design_root(&project_root.to_string_lossy());
    let design = Path::new(&design);
    let pcb = if let Some(raw) = explicit.filter(|s| !s.trim().is_empty()) {
        if Path::new(raw).starts_with(project_root) {
            safe_rel_path(project_root, raw)?
        } else {
            safe_rel_path(design, raw)?
        }
    } else {
        let files = project::read(&design.to_string_lossy());
        ensure!(!files.pcb.is_empty(), "No KiCad board in the project");
        safe_rel_path(design, &files.pcb)?
    };
    ensure!(
        pcb.extension().and_then(|e| e.to_str()) == Some("kicad_pcb") && pcb.is_file(),
        "PCB file not found: {}", pcb.display()
    );
    Ok(pcb)
}

fn validate(op: &str, args: &Value) -> Result<()> {
    let obj = args.as_object().ok_or_else(|| anyhow!("Expected JSON object arguments"))?;
    if let Some(shot) = obj.get("shot").and_then(Value::as_str) {
        ensure!(SHOTS.contains(&shot), "Unknown shot preset: {shot}");
    }
    if let Some(studio) = obj.get("studio").and_then(Value::as_str) {
        ensure!(STUDIOS.contains(&studio), "Unknown studio backdrop: {studio}");
    }
    if let Some(hdri) = obj.get("hdri").and_then(Value::as_str) {
        ensure!(HDRIS.contains(&hdri), "Unknown studio HDRI: {hdri}");
    }
    if let Some(mode) = obj.get("mode").and_then(Value::as_str) {
        ensure!(MODES.contains(&mode), "Unknown render mode: {mode}");
    }
    for dim in ["width", "height"] {
        if let Some(v) = obj.get(dim).and_then(Value::as_i64) {
            ensure!((128..=4096).contains(&v), "{dim} must be between 128 and 4096");
        }
    }
    if let Some(spp) = obj.get("samples").and_then(Value::as_i64) {
        ensure!((1..=256).contains(&spp), "samples must be between 1 and 256");
    }
    if let Some(fs) = obj.get("focus_stack").and_then(Value::as_i64) {
        ensure!((1..=11).contains(&fs), "focus_stack must be between 1 and 11");
    }
    if op == "render" {
        if let Some(out) = obj.get("out").and_then(Value::as_str) {
            ensure!(
                out.to_ascii_lowercase().ends_with(".png"),
                "out path must end with .png"
            );
        }
    }
    Ok(())
}

/// Spawn the native SexyRendr interactive window detached (matches `kicad/open.rs`).
fn spawn_detached(
    hub: &Arc<Hub>,
    root: &Path,
    pcb: &Path,
    revision: &str,
    inst: &runtime::Installation,
    scene_json: &Path,
    shot: &str,
    studio: &str,
    hdri: &str,
    mat: bool,
    width: i64,
    height: i64,
) -> Result<u32> {
    let mut cmd = tokio_cmd(Kind::Local, &inst.bin);
    cmd.env("SEXCRANDR_ASSETS_DIR", &inst.assets)
        .arg("--scene")
        .arg(scene_json)
        .arg("--shot")
        .arg(shot)
        .arg("--studio")
        .arg(studio)
        .arg("--width")
        .arg(width.to_string())
        .arg("--height")
        .arg(height.to_string());
    if !hdri.is_empty() {
        cmd.arg("--hdri").arg(hdri);
    }
    if !mat {
        cmd.arg("--no-mat");
    }
    if let Some(parent) = scene_json.parent() {
        cmd.current_dir(parent);
    }
    if inst.is_wgpu {
        cmd.env("BACKPLANE_STUDIO_LIVE", "1").stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    crate::plat::proc::own_group_tokio(&mut cmd);
    let mut child = cmd.spawn()
        .with_context(|| format!("Could not start SexyRendr at {}", inst.bin.display()))?;
    let pid = child.id().context("Missing Studio PID")?;
    crate::plat::proc::adopt(pid, false);
    let hub = Arc::downgrade(hub);
    let (root, pcb, inst, mut revision) = (root.to_owned(), pcb.to_owned(), inst.clone(), revision.to_owned());
    tokio::spawn(async move {
        // A detached Studio has no client polling on its behalf. Stop
        // preparing immediately when the window exits. EOF leaves it usable
        // if the hub exits first.
        if let Some(mut pipe) = child.stdin.take() {
            let follow = async {
                use tokio::io::AsyncWriteExt;
                loop {
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    let Some(hub) = hub.upgrade() else { break };
                    let Ok(reply) = mobile::check_revision(&hub.cfg.home, &root, pcb.to_str(), &revision).await else { continue };
                    if reply["phase"] == "board" {
                        if pipe.write_all(b"0").await.is_err() { break }
                        revision.clear();
                    } else if reply["phase"] == "changed" {
                        let Ok((path, meta)) = ensure_scene(&hub, &inst, &pcb, false, None).await else {
                            revision = reply["revision"].as_str().unwrap_or_default().into();
                            continue;
                        };
                        let Some(path) = path.to_str().filter(|s| !s.contains(['\n','\r']) && s.len() < 16000) else { break };
                        if pipe.write_all(format!("load {path}\n1").as_bytes()).await.is_err() { break }
                        revision = meta["revision"].as_str().unwrap_or_default().into();
                    }
                }
            };
            tokio::select! { _ = child.wait() => return, _ = follow => () }
        }
        let _ = child.wait().await;
    });
    Ok(pid)
}

/// The parts a scene draws as simple shapes, having no 3D model of them: how many, and the first of them. Null when every part has its own.
fn standins(meta: &Value) -> Value {
    let refs: Vec<&str> = meta["standins"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if refs.is_empty() { Value::Null } else { json!({"count": refs.len(), "refs": refs.iter().take(12).collect::<Vec<_>>()}) }
}
/// The same as one line, worded as an export's missing parts.
fn standins_note(meta: &Value) -> Option<String> {
    let refs: Vec<&str> = meta["standins"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    (!refs.is_empty()).then(|| format!("{}. Simple shapes are drawn in their place", bp_kicad_core::release::missing_parts(&refs)))
}

/// A hub-owned PNG destination and a listener for a headless capture. Agent
/// calls keep their existing project-relative output and command arguments.
struct Capture<'a> {
    path: &'a Path,
    progress: &'a (dyn Fn(&str, u32, u32) + Sync),
    /// Told the revision of the scene it draws, once that is prepared.
    prepared: &'a (dyn Fn(&str) + Sync),
}

async fn ensure_scene(
    hub: &Arc<Hub>,
    inst: &runtime::Installation,
    pcb: &Path,
    force: bool,
    capture: Option<&Capture<'_>>,
) -> Result<(PathBuf, Value)> {
    let prep_cli = inst
        .prep_cli
        .as_deref()
        .ok_or_else(|| anyhow!("SexyRendr scene preparation helper not found beside hub"))?;
    let rt = ipc::runtime(hub).await;
    let meta = runtime::prepare_scene_with_progress(
        &hub.cfg.home, prep_cli, pcb, &rt.cli, force,
        |step, total, stage| {
            if let Some(c) = capture {
                let phase = if stage.starts_with("Loaded cached") { "cached" } else {
                    match step { 1 => "geometry", 2 => "parts", 3 => "maps", 4 => "solder", _ => "prepare" }
                };
                (c.progress)(phase, step, total);
            }
        },
    ).await?;
    let sj = PathBuf::from(
        meta["scene_json"]
            .as_str()
            .ok_or_else(|| anyhow!("Missing scene_json from preparation"))?,
    );
    Ok((sj, meta))
}

/// A photo's mode, width, height and samples: the asked ones, else the defaults.
fn photo_size<'a>(inst: &runtime::Installation, args: &'a Value) -> (&'a str, i64, i64, i64) {
    let int = |k: &str, d: i64| args.get(k).and_then(Value::as_i64).unwrap_or(d);
    let mode = args.get("mode").and_then(Value::as_str).unwrap_or("pathtrace");
    let samples = if inst.is_wgpu && mode == "pathtrace" { 32 } else { 64 };
    (mode, int("width", 1920), int("height", 1080), int("samples", samples))
}

/// The renderer's call for a photo of `scene_json`, but for which view and where to.
fn photo_cmd(inst: &runtime::Installation, scene_json: &Path, args: &Value) -> tokio::process::Command {
    let (mode, width, height, samples) = photo_size(inst, args);
    let flag = |k: &str, d: bool| args.get(k).and_then(Value::as_bool).unwrap_or(d);
    let mut cmd = tokio_cmd(Kind::Shell, &inst.bin);
    cmd.env("SEXCRANDR_ASSETS_DIR", &inst.assets)
        .arg("--headless")
        .arg("--scene")
        .arg(scene_json)
        .arg("--studio")
        .arg(args.get("studio").and_then(Value::as_str).unwrap_or("dark"))
        .arg("--width")
        .arg(width.to_string())
        .arg("--height")
        .arg(height.to_string())
        .arg("--samples")
        .arg(samples.to_string());
    if inst.is_wgpu {
        cmd.arg("--assets").arg(&inst.assets);
        if mode == "pathtrace" {
            cmd.arg("--pathtrace").arg("--oidn");
        }
    }
    if let Some(hdri) = args.get("hdri").and_then(Value::as_str).filter(|h| !h.is_empty()) {
        cmd.arg("--hdri").arg(hdri);
    }
    if flag("ortho", false) {
        cmd.arg("--ortho");
    }
    if !flag("dof", true) {
        cmd.arg("--no-dof");
    }
    if !flag("mat", true) {
        cmd.arg("--no-mat");
    }
    if !inst.is_wgpu {
        if let Some(fs) = args.get("focus_stack").and_then(Value::as_i64).filter(|&v| v > 1) {
            cmd.arg("--focus-stack").arg(fs.to_string());
        }
    }
    for (k, flag) in [
        ("fstop", "--fstop"),
        ("focus_offset", "--focus-offset"),
        ("exposure", "--exposure"),
        ("yaw", "--yaw"),
        ("pitch", "--pitch"),
    ] {
        if let Some(v) = args.get(k).and_then(Value::as_f64) {
            cmd.arg(flag).arg(format!("{v:.4}"));
        }
    }
    cmd
}

/// The views one renderer may draw one after another. The close-ups are not among them: each leaves its lens to the views after it.
const TOGETHER: &[&str] = &["hero", "top", "bottom", "front", "back", "left", "right"];

/// A folder that goes with its value.
struct Scratch(PathBuf);
impl Scratch {
    fn new(home: &Path) -> Result<Scratch> {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = home.join("cache/sexcrandr").join(format!("shots-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir)?;
        Ok(Scratch(dir))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Whether `path` is a PNG written to its end.
fn whole_png(path: &Path) -> bool {
    fs::read(path).is_ok_and(|b| b.starts_with(b"\x89PNG\r\n\x1a\n") && b.ends_with(b"IEND\xaeB`\x82"))
}

/// `shots` drawn by one renderer into `dir`, `<shot>.png` each. What is missing after it (a view that failed, those behind it, a renderer
/// that does not know `--shots`) is for the caller to draw alone. Err: no view came for `patience`, the renderer is stuck.
async fn draw_together(inst: &runtime::Installation, scene_json: &Path, args: &Value, shots: &[&str], dir: &Path, patience: Duration) -> Result<()> {
    let mut cmd = photo_cmd(inst, scene_json, args);
    cmd.arg("--shots").arg(shots.join(",")).arg("--out-dir").arg(dir);
    // a renderer that takes no `--out-dir` writes where it runs
    cmd.current_dir(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    let Ok(mut child) = cmd.spawn() else { return Ok(()) };
    let came = || shots.iter().filter(|s| dir.join(format!("{s}.png")).is_file()).count();
    let mut had = 0;
    while timeout(patience, child.wait()).await.is_err() {
        let now = came();
        ensure!(now > had, "SexyRendr render timed out after {}s", patience.as_secs());
        had = now;
    }
    Ok(())
}

/// Photos of one board from several views, in order, each as `sexcrandr_render` makes it (the same file under renders/, the same bytes): its
/// path and the scene's warning. One renderer draws them, so the program, the scene and the shaders start once. None when one cannot be had.
pub async fn photos(hub: &Arc<Hub>, project_dir: &str, args: &Value, shots: &[&str]) -> Option<Vec<(PathBuf, Value)>> {
    let mut made = std::collections::HashMap::new();
    let mut views = shots.to_vec();
    views.sort_unstable();
    views.dedup();
    if views.len() > 1 && views.iter().all(|s| TOGETHER.contains(s)) {
        made = photos_together(hub, Path::new(project_dir), args, &views).await.ok()?;
    }
    in_order(shots, made, |shot| async move {
        let mut args = args.clone();
        args["shot"] = json!(shot);
        let (ok, v) = call(hub, project_dir, "sexcrandr_render", &args).await;
        ok.then(|| Some((PathBuf::from(v["path"].as_str()?), v["warning"].clone()))).flatten()
    }).await
}

/// Every one of `shots` from `made`, else by `alone`, which stops at the first that fails.
async fn in_order<T: Clone, F: std::future::Future<Output = Option<T>>>(
    shots: &[&str], made: std::collections::HashMap<String, T>, alone: impl Fn(String) -> F,
) -> Option<Vec<T>> {
    let mut out = Vec::with_capacity(shots.len());
    for shot in shots {
        out.push(match made.get(*shot) { Some(t) => t.clone(), None => alone(shot.to_string()).await? });
    }
    Some(out)
}

async fn photos_together(hub: &Arc<Hub>, root: &Path, args: &Value, shots: &[&str]) -> Result<std::collections::HashMap<String, (PathBuf, Value)>> {
    validate("render", args)?;
    let mut made = std::collections::HashMap::new();
    let Some(inst) = runtime::probe(&hub.cfg.home).filter(|i| i.is_wgpu) else { return Ok(made) };
    let pcb = resolve_pcb(root, args.get("pcb").and_then(Value::as_str))?;
    let (scene_json, meta) = ensure_scene(hub, &inst, &pcb, false, None).await?;
    let warning = json!(standins_note(&meta));
    let Ok(scratch) = Scratch::new(&hub.cfg.home) else { return Ok(made) };
    draw_together(&inst, &scene_json, args, shots, &scratch.0, Duration::from_secs(180)).await?;
    for shot in shots {
        let from = scratch.0.join(format!("{shot}.png"));
        let to = safe_rel_path(root, &photo_name(&pcb, shot))?;
        if whole_png(&from) && to.parent().is_some_and(|d| fs::create_dir_all(d).is_ok()) && fs::copy(&from, &to).is_ok() {
            made.insert(shot.to_string(), (to, warning.clone()));
        }
    }
    Ok(made)
}

/// Where a board's photo from `shot` goes when nobody says, under the project.
fn photo_name(pcb: &Path, shot: &str) -> String {
    format!("renders/{}_{shot}.png", pcb.file_stem().and_then(|s| s.to_str()).unwrap_or("board"))
}

async fn run(
    hub: &Arc<Hub>, project_dir: &Path, op: &str, args: &Value, capture: Option<&Capture<'_>>,
) -> Result<Value> {
    validate(op, args)?;
    let inst = runtime::probe(&hub.cfg.home);
    if op == "status" {
        let rt = ipc::runtime(hub).await;
        let is_wgpu = inst.as_ref().map(|i| i.is_wgpu).unwrap_or(false);
        return Ok(json!({
            "available": inst.is_some(),
            "engine": if is_wgpu { "wgpu" } else { "filament" },
            "backend": backend_label(is_wgpu, "pathtrace"),
            "binary": inst.as_ref().map(|i| i.bin.display().to_string()),
            "assets": inst.as_ref().map(|i| i.assets.display().to_string()),
            "prep_cli": inst.as_ref().and_then(|i| i.prep_cli.as_ref()).map(|p| p.display().to_string()),
            "kicad_cli": if rt.cli.is_empty() { Value::Null } else { json!(rt.cli) },
            "modes": MODES,
            "shots": SHOTS,
            "studios": STUDIOS,
            "hdris": HDRIS.iter().filter(|h| !h.is_empty()).collect::<Vec<_>>(),
        }));
    }

    let inst = inst.ok_or_else(|| {
        anyhow!(
            "Native SexyRendr binary (`backplane-sexcrandr`) and compiled assets not found beside the hub. Build with `scripts/build-sexcrandr.sh` or set BACKPLANE_SEXCRANDR."
        )
    })?;

    let pcb = resolve_pcb(project_dir, args.get("pcb").and_then(Value::as_str))?;
    let shot = args.get("shot").and_then(Value::as_str).unwrap_or("hero");
    let studio = args.get("studio").and_then(Value::as_str).unwrap_or("dark");
    let hdri = args.get("hdri").and_then(Value::as_str).unwrap_or("");
    let force = args.get("force_prepare").and_then(Value::as_bool).unwrap_or(false);
    let (scene_json, prep_meta) = ensure_scene(hub, &inst, &pcb, force, capture).await?;

    if op == "open" {
        let width = args.get("width").and_then(Value::as_i64).unwrap_or(1600);
        let height = args.get("height").and_then(Value::as_i64).unwrap_or(1000);
        let mat = args.get("mat").and_then(Value::as_bool).unwrap_or(true);
        let pid = spawn_detached(
            hub, project_dir, &pcb, prep_meta["revision"].as_str().unwrap_or_default(),
            &inst, &scene_json, shot, studio, hdri, mat, width, height,
        )?;
        return Ok(json!({
            "opened": pcb.display().to_string(),
            "scene": scene_json.display().to_string(),
            "engine": if inst.is_wgpu { "wgpu" } else { "filament" },
            "backend": backend_label(inst.is_wgpu, "pathtrace"),
            "pid": pid,
            "warning": standins_note(&prep_meta),
        }));
    }

    if op == "render" {
        let (mode, width, height, samples) = photo_size(&inst, args);
        let watermark = args.get("watermark").and_then(Value::as_bool).unwrap_or(false);

        let default_out = photo_name(&pcb, shot);
        let out_raw = args
            .get("out")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&default_out);
        let out_path = match capture {
            Some(c) => c.path.to_owned(),
            None => safe_rel_path(project_dir, out_raw)?,
        };
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let started = Instant::now();
        let mut cmd = photo_cmd(&inst, &scene_json, args);
        cmd.arg("--shot").arg(shot).arg("--out").arg(&out_path);
        if let Some(c) = capture {
            (c.prepared)(prep_meta["revision"].as_str().unwrap_or_default());
            (c.progress)("render", 0, samples as u32);
            cmd.env("SEXCRANDR_PROGRESS", "1");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn()?;
        let mut lines = BufReader::new(child.stderr.take().context("Missing renderer stderr")?).lines();
        let mut errors = String::new();
        let status = timeout(Duration::from_secs(180), async {
            while let Some(line) = lines.next_line().await? {
                if let (Some(c), Some((step, total, stage))) = (capture, runtime::parse_stage_line(&line)) {
                    if matches!(stage.as_str(), "samples" | "denoise" | "encode") {
                        (c.progress)(&stage, step.min(total), total);
                        continue;
                    }
                }
                if errors.len() < 8192 {
                    errors.push_str(&line);
                    errors.push('\n');
                }
            }
            child.wait().await
        }).await.context("SexyRendr render timed out after 180s")??;
        ensure!(status.success() && out_path.is_file(), "SexyRendr render failed ({status}): {}", errors.trim());

        let renderer_label = format!("{}, {samples} spp", backend_label(inst.is_wgpu, mode));
        if watermark {
            if let Some(prep_cli) = &inst.prep_cli {
                let board_name = pcb
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("board.kicad_pcb");
                runtime::apply_watermark(
                    &hub.cfg.home,
                    prep_cli,
                    &out_path,
                    &scene_json,
                    board_name,
                    &renderer_label,
                    shot,
                )
                .await?;
            }
        }

        let elapsed_ms = started.elapsed().as_millis() as u64;
        return Ok(json!({
            "path": out_path.display().to_string(),
            "pcb": pcb.display().to_string(),
            "shot": shot,
            "studio": studio,
            "hdri": hdri,
            "width": width,
            "height": height,
            "samples": samples,
            "watermark": watermark,
            "renderer": renderer_label,
            "elapsed_ms": elapsed_ms,
            "revision": prep_meta["revision"],
            "warning": standins_note(&prep_meta),
            "standins": standins(&prep_meta),
            "board_size_mm": prep_meta["board_size_mm"],
            "layer_count": prep_meta["layer_count"],
        }));
    }

    bail!("Unknown sexcrandr operation: {op}")
}

pub async fn call(hub: &Arc<Hub>, project_dir: &str, name: &str, args: &Value) -> (bool, Value) {
    let args = if args.is_null() {
        json!({})
    } else {
        args.clone()
    };
    let op = name.strip_prefix("sexcrandr_").unwrap_or("");
    match run(hub, Path::new(project_dir), op, &args, None).await {
        Ok(v) => (true, v),
        Err(e) => (false, json!({"error": format!("{e:#}")})),
    }
}

/// RPC handler for `sexcrandr.open {thread, key}` triggered by the GPUI **SexyRendr** toolbar button.
pub async fn open_viewer(hub: &Arc<Hub>, thread: &str, key: &str) -> Result<String, String> {
    if crate::copy::on() {
        return Err("a copy of the log opens nothing".into());
    }
    let publish_launch = |hub: &Arc<Hub>, payload: Value| {
        let h = Arc::clone(hub);
        async move {
            let _ = h.set_info("sexcrandr.launch", &payload.to_string()).await;
        }
    };

    let inst = match runtime::probe(&hub.cfg.home) {
        Some(i) => i,
        None => {
            let msg = "SexyRendr (`backplane-sexcrandr`) is not installed beside the hub".to_string();
            publish_launch(hub, json!({"state":"failed","board":"","stage":"Installation missing","error":msg})).await;
            return Err(msg);
        }
    };
    let key = if key.is_empty() {
        crate::files::kicad::watch::viewer_state(thread).1["key"]
            .as_str()
            .unwrap_or("")
            .to_string()
    } else {
        key.to_string()
    };
    // A viewer key is supplied by the client. Only the thread decides the project root.
    let file = key.splitn(3, '|').nth(2).filter(|file| !file.is_empty());
    let root = crate::files::root_of(hub, thread).await;
    let (root, pcb) = match root.context("No project folder for this thread")
        .and_then(|root| resolve_pcb(&root, file).map(|pcb| (root, pcb)))
    {
        Ok(pcb) => pcb,
        Err(e) => {
            let msg = e.to_string();
            publish_launch(hub, json!({"state":"failed","board":"","stage":"Board not found","error":msg})).await;
            return Err(msg);
        }
    };

    let board_name = pcb
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("board.kicad_pcb")
        .to_string();

    publish_launch(
        hub,
        json!({
            "state": "running",
            "board": board_name,
            "stage": "Checking PCB cache & board metadata...",
            "step": 1,
            "total": 5
        }),
    )
    .await;

    let result = async {
        let (scene_json, revision, note) = if let Some(prep_cli) = &inst.prep_cli {
            let rt = ipc::runtime(hub).await;
            let hub_for_cb = Arc::clone(hub);
            let board_for_cb = board_name.clone();
            let meta = runtime::prepare_scene_with_progress(
                &hub.cfg.home,
                prep_cli,
                &pcb,
                &rt.cli,
                false,
                move |step, total, stage| {
                    let h = Arc::clone(&hub_for_cb);
                    let b = board_for_cb.clone();
                    tokio::spawn(async move {
                        let _ = h
                            .set_info(
                                "sexcrandr.launch",
                                &json!({
                                    "state": "running",
                                    "board": b,
                                    "stage": stage,
                                    "step": step,
                                    "total": total,
                                })
                                .to_string(),
                            )
                            .await;
                    });
                },
            )
            .await
            .map_err(|e| format!("{e:#}"))?;
            (PathBuf::from(
                meta["scene_json"]
                    .as_str()
                    .ok_or_else(|| "Missing scene_json from preparation".to_string())?,
            ), meta["revision"].as_str().unwrap_or_default().to_owned(), standins_note(&meta))
        } else {
            return Err("SexyRendr scene preparation helper (`sexcrandr-py/cli.py`) not found beside hub".into());
        };

        publish_launch(
            hub,
            json!({
                "state": "running",
                "board": board_name,
                "stage": "Launching SexyRendr studio window...",
                "step": 5,
                "total": 5
            }),
        )
        .await;

        spawn_detached(hub, &root, &pcb, &revision, &inst, &scene_json, "hero", "dark", "", true, 1600, 1000)
            .map_err(|e| format!("{e:#}"))?;
        Ok::<_, String>((pcb.display().to_string(), note))
    }
    .await;
    let note = result.as_ref().ok().and_then(|(_, n)| n.clone());
    let result = result.map(|(p, _)| p);

    match &result {
        Ok(_) => {
            publish_launch(
                hub,
                json!({
                    "state": "done",
                    "board": board_name,
                    "stage": "Opened in SexyRendr",
                    "step": 5,
                    "total": 5
                }),
            )
            .await;
            let h_clear = Arc::clone(hub);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(900)).await;
                let _ = h_clear.set_info("sexcrandr.launch", "").await;
            });
        }
        Err(why) => {
            publish_launch(
                hub,
                json!({
                    "state": "failed",
                    "board": board_name,
                    "stage": "Launch failed",
                    "error": why
                }),
            )
            .await;
        }
    }

    let now = crate::agents::now_ms();
    let (tone, summary) = match &result {
        Ok(_) => match note {
            Some(note) => ("warn", format!("Opened {board_name} in SexyRendr: {note}")),
            None => ("info", format!("Opened {board_name} in SexyRendr")),
        },
        Err(why) => ("warn", format!("SexyRendr: {why}")),
    };
    let _ = hub
        .commit(&json!({
            "$": "ActivityLogged",
            "thread": thread,
            "act": format!("sexcrandr-open:{now}"),
            "tone": tone,
            "kind": "kicad",
            "summary": summary,
            "at": now
        }))
        .await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemas_validate_shots_dims_and_reject_bad_inputs() {
        assert_eq!(tools().len(), 3);
        assert!(validate("render", &json!({"shot":"hero","width":1920,"height":1080,"samples":64})).is_ok());
        assert!(validate("render", &json!({"shot":"invalid"})).is_err());
        assert!(validate("render", &json!({"studio":"bogus"})).is_err());
        assert!(validate("render", &json!({"hdri":"missing_hdri"})).is_err());
        assert!(validate("render", &json!({"width":64})).is_err());
        assert!(validate("render", &json!({"samples":999})).is_err());
        assert!(validate("render", &json!({"out":"bad.jpg"})).is_err());
    }

    #[test]
    fn safe_rel_path_blocks_traversal() {
        let tmp = crate::plat::tmp::dir("sexcrandr-path");
        let root = tmp.path();
        assert!(safe_rel_path(root, "renders/hero.png").is_ok());
        assert!(safe_rel_path(root, "../escape.png").is_err());
        assert!(safe_rel_path(root, "/etc/passwd").is_err());
        assert!(safe_rel_path(root, &root.join("../escape.png").to_string_lossy()).is_err());
        assert!(safe_rel_path(root, &root.join("ok.png").to_string_lossy()).is_ok());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("..", root.join("renders")).unwrap();
            std::os::unix::fs::symlink("../missing.png", root.join("out.png")).unwrap();
            assert!(safe_rel_path(root, "renders/out.png").is_err());
            assert!(safe_rel_path(root, "out.png").is_err());
        }
    }

    /// A stand-in renderer that notes each start and "draws" a view as a PNG with the view's name in it. `shots`: what it does with `--shots`.
    #[cfg(unix)]
    fn stand_in(dir: &Path, shots: &str) -> runtime::Installation {
        let bin = dir.join("renderer");
        crate::plat::tmp::exe(&bin, format!(r#"#!/bin/sh
echo start >> "{0}/starts"
draw() {{ printf '\211PNG\r\n\032\n%s' "$1" > "$2"; [ -n "$3" ] || printf 'IEND\256B`\202' >> "$2"; }}
while [ $# -gt 0 ]; do case "$1" in --shots) shots=$2; shift;; --out-dir) into=$2; shift;; esac; shift; done
{shots}
"#, dir.display()));
        runtime::Installation { bin, assets: dir.to_owned(), prep_cli: None, is_wgpu: true }
    }

    /// What one renderer leaves of top, bottom and hero, and what is then drawn alone, in order.
    #[cfg(unix)]
    async fn three(shots: &str) -> (Vec<String>, Vec<String>, usize) {
        let tmp = crate::plat::tmp::dir("sexcrandr-shots");
        let into = Scratch::new(tmp.path()).unwrap();
        let inst = stand_in(tmp.path(), shots);
        let want = ["top", "bottom", "hero"];
        draw_together(&inst, Path::new("/scene.json"), &json!({}), &want, &into.0, Duration::from_secs(20)).await.unwrap();
        let made = want.iter().filter(|s| whole_png(&into.0.join(format!("{s}.png")))).map(|s| (s.to_string(), format!("together {s}"))).collect();
        let alone = std::sync::Mutex::new(vec![]);
        let all = in_order(&want, made, |s| { alone.lock().unwrap().push(s.clone()); async move { Some(format!("alone {s}")) } }).await.unwrap();
        let starts = fs::read_to_string(tmp.path().join("starts")).unwrap().lines().count();
        let dir = into.0.clone();
        drop(into);
        assert!(!dir.exists(), "the scratch folder stays");
        (all, alone.into_inner().unwrap(), starts)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn three_views_start_one_renderer_and_a_missing_one_is_drawn_alone() {
        let all = r#"for s in $(echo "$shots" | tr , ' '); do draw $s "$into/$s.png"; done"#;
        assert_eq!(three(all).await, (vec!["together top".into(), "together bottom".into(), "together hero".into()], vec![], 1));
        // the second view fails: the renderer stops there, and leaves half a file
        let fails = r#"draw top "$into/top.png"; draw bottom "$into/bottom.png" half; exit 5"#;
        assert_eq!(three(fails).await, (vec!["together top".into(), "alone bottom".into(), "alone hero".into()], vec!["bottom".into(), "hero".into()], 1));
        // one that does not know --shots draws its default where it runs, or refuses
        for old in [r#"draw hero sexcrandr_out.png"#, "exit 2"] {
            assert_eq!(three(old).await.1, ["top", "bottom", "hero"], "{old}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_stuck_renderer_is_given_up_and_a_slow_one_is_not() {
        let tmp = crate::plat::tmp::dir("sexcrandr-stuck");
        let run = |shots: &'static str| {
            let (dir, inst) = (Scratch::new(tmp.path()).unwrap(), stand_in(tmp.path(), shots));
            async move { draw_together(&inst, Path::new("/scene.json"), &json!({}), &["top", "hero"], &dir.0, Duration::from_millis(1500)).await }
        };
        assert!(run("exec sleep 30").await.is_err());
        assert!(run(r#"sleep 1; draw top "$into/top.png"; sleep 1; draw hero "$into/hero.png""#).await.is_ok());
    }

    #[tokio::test]
    async fn a_view_that_cannot_be_drawn_alone_ends_the_photos_and_equal_views_are_drawn_once() {
        let none = in_order(&["top", "hero"], [("top".to_string(), 1)].into(), |_| async { None }).await;
        assert_eq!(none, None);
        let twice = in_order(&["hero", "top", "hero"], [("hero".to_string(), 1), ("top".to_string(), 2)].into(), |_| async { None }).await;
        assert_eq!(twice, Some(vec![1, 2, 1]));
    }
}
