//! A 3D source read to a plot. A .glb is its own model; a board's is exported by the
//! runtime's kicad-cli and a STEP's meshed by a host tool (kicad/stepglb.rs), each cached by the exact revision of the source and moved
//! into the cache only when it worked. Kinds: 2 a board with its parts, 3 bare, 4 with its outer copper too.
#[path = "solidread/plot_disk.rs"]
mod plot_disk;
use super::plot::Plot;
use super::stepglb::{self, Mesher, Ran};
use bp_kicad_core::stepfast;
use super::{glb, plotgen, sexpr, solid};

#[derive(Debug)]
pub struct Got { pub code: i32, pub text: String, pub plot: Option<std::sync::Arc<Plot>> }
fn fail(text: String) -> Got { Got { code: 3, text, plot: None } }

/// Pv.is_step
pub fn is_step(p: &str) -> bool { [".step", ".stp", ".STEP", ".STP"].iter().any(|e| p.ends_with(e)) }
/// A multi-board 3D assembly: its boards, placed by their connectors, become one STEP (the engine's `multiboard export-step`), meshed as any other.
pub fn is_assembly(p: &str) -> bool { p.ends_with(".kicad_mbasm") }
/// The board files an assembly places, each once, as absolute paths.
pub fn assembly_boards(path: &str) -> Vec<std::path::PathBuf> {
    let Ok(b) = std::fs::read(path) else { return vec![] };
    if sexpr::forms(&b).is_none() { return vec![] }
    let base = std::path::Path::new(path).parent().unwrap_or(std::path::Path::new(""));
    let mut out: Vec<std::path::PathBuf> = vec![];
    for i in sexpr::parse(&b).all("board_instance") {
        let named = i.attr("pcb").trim();
        if named.is_empty() { continue }
        let named = if cfg!(windows) { named.to_owned() } else { named.replace('\\', "/") };
        let p = base.join(named);
        if !out.contains(&p) { out.push(p) }
    }
    out
}
/// Why an assembly is not drawn for a project in `root`: a board of it lies outside, links followed. None when all are inside, or there is no root.
pub fn assembly_refusal(root: &str, path: &str) -> Option<String> {
    let root = crate::plat::fs::canonicalize(std::path::Path::new(root)).ok().filter(|_| !root.is_empty())?;
    let out = assembly_boards(path).into_iter().find(|b| crate::plat::fs::canonicalize(b).is_ok_and(|b| !b.starts_with(&root)))?;
    Some(format!("{} is outside this project's folder, so the assembly is not shown. Move the board into the project or open the project that holds both.", out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))
}
/// SolidCraft designs and non-STEP/GLB CAD/mesh files supported by the desktop SolidCraft pane.
pub fn is_other_cad(p: &str) -> bool {
    let l = p.to_ascii_lowercase();
    [".sc", ".solidcraft", ".iges", ".igs", ".stl", ".3mf", ".obj"].iter().any(|e| l.len() > e.len() && l.ends_with(e))
}
/// Hook registered by the hub (`solidcraft::start`) so `solidread` uses the hub's managed runtime + child env
/// without forcing `bp-plot` (standalone test/plot binary) to link `crate::solidcraft`.
/// (the program, the arguments before its own, its variables) for a file to read and a folder to write in.
pub type SolidCraftRun = (std::path::PathBuf, Vec<std::ffi::OsString>, Vec<(&'static str, std::ffi::OsString)>);
pub type SolidCraftHook = Box<dyn Fn(&std::path::Path, &std::path::Path) -> Option<SolidCraftRun> + Send + Sync>;
static SOLIDCRAFT_HOOK: std::sync::OnceLock<SolidCraftHook> = std::sync::OnceLock::new();
#[allow(dead_code)] // bp-plot builds this module without crate::solidcraft
pub fn set_solidcraft_hook(f: SolidCraftHook) { let _ = SOLIDCRAFT_HOOK.set(f); }

/// Numeric dot-parts version parser matching `solidcraft::runtime`: rejects dot-folders (`.partial`, `.install-*`) and non-version dirs (`settings`, `data`, `control`).
pub fn parse_version(name: &str) -> Option<Vec<u32>> {
    if name.is_empty() || name.starts_with('.') { return None }
    name.split('.').map(|s| (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<u32>().ok()).flatten()).collect::<Option<Vec<u32>>>().filter(|v| !v.is_empty())
}

fn managed_parent_in(windows: bool, env: crate::plat::dirs::Env, builds: Option<&str>, home: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    if windows {
        if let Some(root) = crate::plat::dirs::win_local_root_in(env, builds) {
            return Some(std::path::PathBuf::from(root).join("solidcraft"));
        }
    }
    home.map(|h| h.join("solidcraft"))
}

fn managed_parent(home: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
    #[cfg(test)] { return home.map(|h| h.join("solidcraft")) }
    #[cfg(not(test))]
    managed_parent_in(cfg!(windows), &crate::plat::dirs::process_env, crate::plat::dirs::process_env("BACKPLANE_BUILDS").as_deref(), home)
}

/// Fallback `solidcraft-cli` lookup + isolated env for `bp-plot` (the hub supplies these via `set_solidcraft_hook`).
fn solidcraft_run(file: &std::path::Path, stage: &std::path::Path) -> Option<SolidCraftRun> {
    if let Some(hook) = SOLIDCRAFT_HOOK.get() {
        if let Some(res) = hook(file, stage) { return Some(res) }
    }
    let exe = if cfg!(windows) { "solidcraft-cli.exe" } else { "solidcraft-cli" };
    let env_cli = std::env::var_os("BACKPLANE_SOLIDCRAFT").filter(|v| !v.is_empty()).and_then(|v| {
        let p = std::path::PathBuf::from(&v);
        [p.join(exe), p.join("bin").join(exe)].into_iter().find(|c| c.is_file())
    });
    let home = std::env::var_os("BACKPLANE_HOME").filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    let managed_cli = managed_parent(home.as_deref()).and_then(|parent| {
        let mut vers: Vec<(Vec<u32>, std::path::PathBuf)> = std::fs::read_dir(&parent).ok()?.flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| parse_version(&e.file_name().to_string_lossy()).map(|v| (v, e.path())))
            .collect();
        vers.sort_by(|a, b| b.0.cmp(&a.0));
        vers.into_iter().find_map(|(_, d)| [d.join("bin").join(exe), d.join(exe)].into_iter().find(|c| c.is_file()))
    });
    let path_cli = std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(exe)).find(|c| c.is_file()));
    let cli = env_cli.or(managed_cli).or(path_cli)?;
    // Always keep SolidCraft recovery/logs out of the user's real ~/.local/share/solidcraft.
    let data_base = home.map(|h| h.join("solidcraft")).unwrap_or_else(|| stage.join("solidcraft-data"));
    let envs = vec![
        ("SOLIDCRAFT_SETTINGS_DIR", data_base.join("settings").into_os_string()),
        ("SOLIDCRAFT_CONTROL_DIR", data_base.join("control").into_os_string()),
        ("XDG_DATA_HOME", data_base.join("data").into_os_string()),
    ];
    Some((cli, vec![], envs))
}

/// A SolidCraft design (the other CAD files of `is_other_cad` have no timeline).
pub fn is_design(p: &str) -> bool { let l = p.to_ascii_lowercase(); [".sc", ".solidcraft"].iter().any(|e| l.len() > e.len() && l.ends_with(e)) }
/// The script a conversion runs: the model as a GLB, then its timeline, which names the features that failed.
fn cad_script(glb: &std::path::Path) -> String {
    serde_json::json!([
        {"command": "file.export", "params": {"path": glb.to_string_lossy()}},
        {"command": "document.inspect", "params": {"measure": false, "sketches": false, "timeline": "summary", "bodies": "names", "joints": false}},
    ]).to_string()
}
/// What a conversion's answer (`cad_script`'s results) says of features that failed: the model goes out without them, so the view says so.
/// None when it is not that answer.
fn cad_note(out: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(out).ok()?;
    let bad: Vec<String> = v.get(1)?.get("timeline")?.as_array()?.iter()
        .filter_map(|f| Some(format!("{} failed: {}", f.get("name").and_then(|n| n.as_str()).unwrap_or("A feature"), f.get("error")?.as_str()?))).collect();
    Some(bad.join("\n"))
}
/// One conversion of a model at a time: who comes second waits, then finds it in the cache.
struct Converting(String);
static CONVERTING: (std::sync::Mutex<Vec<String>>, std::sync::Condvar) = (std::sync::Mutex::new(vec![]), std::sync::Condvar::new());
impl Converting {
    fn turn(out: &str) -> Converting {
        let mut g = CONVERTING.0.lock().unwrap_or_else(|e| e.into_inner());
        while g.iter().any(|o| o == out) { g = CONVERTING.1.wait(g).unwrap_or_else(|e| e.into_inner()) }
        g.push(out.to_string()); Converting(out.to_string())
    }
}
impl Drop for Converting {
    fn drop(&mut self) { CONVERTING.0.lock().unwrap_or_else(|e| e.into_inner()).retain(|o| *o != self.0); CONVERTING.1.notify_all() }
}

/// Convert `.sc`/`.solidcraft` and non-STEP CAD/mesh files straight to a cached GLB via bounded `solidcraft-cli run` for Mobile/Web 3D viewing.
/// `ahead`: nobody waits for it, so it runs nice.
fn cad_to_cached_glb(path: &str, ahead: bool) -> Option<String> {
    use sha2::{Digest, Sha256};
    static CAD_KEYS: std::sync::Mutex<Option<std::collections::HashMap<(String, String), String>>> = std::sync::Mutex::new(None);
    let rev = revision(path);
    let hash = if !rev.is_empty() {
        let key = (path.to_string(), rev);
        let hit = {
            CAD_KEYS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .and_then(|m| m.get(&key).cloned())
        };
        if let Some(hit) = hit {
            hit
        } else {
            let bytes = std::fs::read(path).ok()?;
            let h: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
            let mut g = CAD_KEYS.lock().unwrap_or_else(|e| e.into_inner());
            let m = g.get_or_insert_with(Default::default);
            if m.len() > 4096 { m.clear(); }
            m.insert(key, h.clone());
            h
        }
    } else {
        let bytes = std::fs::read(path).ok()?;
        Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect()
    };
    let dir = stepglb::cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    let glb_path = in_dir(&dir, &format!("sc-{hash}.glb"));
    if stepglb::have(&glb_path) { return Some(glb_path) }
    let _turn = Converting::turn(&glb_path);
    if stepglb::have(&glb_path) { return Some(glb_path) }
    let stage = stepglb::stage(&glb_path, "sc-").ok()?;
    let Some((cli, before, sc_env)) = solidcraft_run(std::path::Path::new(path), &stage) else {
        let _ = std::fs::remove_dir_all(&stage);
        return None;
    };
    let tmp_glb = stage.join("model.glb");
    let run = |args: &[&std::ffi::OsStr]| {
        let nice = ahead && cfg!(unix);
        let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, if nice { std::path::Path::new("nice") } else { cli.as_path() });
        if nice { c.args(["-n", "10"]).arg(&cli); }
        c.args(&before).arg("run").args(args)
            .envs(sc_env.iter().map(|(k, v)| (*k, v)))
            .env("SOLIDCRAFT_NO_TELEMETRY", "1")
            .env("SOLIDCRAFT_UPDATE_CHECK", "0")
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY");
        // the mesh of a big assembly takes gigabytes and minutes: it dies with the hub (Linux: when the thread that started it ends)
        #[cfg(target_os = "linux")]
        unsafe { use std::os::unix::process::CommandExt; c.pre_exec(|| { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL); Ok(()) }); }
        crate::proc::probe_output(c, std::time::Duration::from_secs(120))
    };
    // Only the model is wanted. A plain `run --in --out` also checks and measures every body (volume, area, inertia), over half
    // the processor time of a design of 150 bodies: `--results` prints the script's answers instead, `--validation off` leaves the checks out, and `--allow-errors` the
    // measuring that looks for bodies it cannot measure. That last one also lets a design with a failed feature through: `cad_note` names it.
    let script = stage.join("export.json");
    let os = std::ffi::OsStr::new;
    // On small inputs the timeline query costs more than checking the bodies.
    // A normal export refuses failed features. Retry those through the script
    // so partial designs still get the failing feature's name. Never retry a timeout.
    let plain = || run(&[os("--in"), os(path), os("--out"), tmp_glb.as_os_str()]);
    let small = std::fs::metadata(path).is_ok_and(|m| m.len() <= 128 << 10);
    let valid = |o: &std::process::Output| o.status.success() && stepglb::have(&tmp_glb.to_string_lossy());
    let convert = || -> Option<String> {
        if small {
            if valid(&plain()?) { return Some(String::new()) }
            let _ = std::fs::remove_file(&tmp_glb);
        }
        std::fs::write(&script, cad_script(&tmp_glb)).ok()?;
        let out = run(&[script.as_os_str(), os("--in"), os(path), os("--quiet"), os("--results"), os("--validation"), os("off"), os("--allow-errors")])?;
        if valid(&out) {
            if let Some(note) = cad_note(&out.stdout) { return Some(note) }
        }
        // Older CLIs may not support the script options.
        if small { return None }
        let _ = std::fs::remove_file(&tmp_glb);
        plain().filter(valid).map(|_| String::new())
    };
    if let Some(note) = convert() {
        if !note.is_empty() { plotgen::write_infos(&format!("{glb_path}.note"), &note) }
        let _ = crate::plat::fs::rename(&tmp_glb, &glb_path);
    }
    let _ = std::fs::remove_dir_all(&stage);
    stepglb::have(&glb_path).then_some(glb_path)
}
/// FS.revision with Pv.cache.revision: the exact revision of a file as a name ("" when it has none)
fn revision(path: &str) -> String {
    use crate::plat::fs::MetadataExt;
    let one = |p: &std::path::Path| match std::fs::metadata(p) { Ok(m) => format!("{}.{}.{}.{}.{}.{}.{}", m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec()), Err(_) => String::new() };
    let own = one(std::path::Path::new(path));
    if own.is_empty() || !is_assembly(path) { return own }
    // an assembly's model is as old as its boards: theirs hashed, as a name holds only so many letters
    let boards: Vec<String> = assembly_boards(path).iter().map(|b| one(b)).collect();
    format!("{own}.{:08x}", stepglb::fnv(&boards.join("|")))
}
/// `name` in the folder `dir`, with the system's separator (a Windows cache is `C:\\...\\models\\name`, one path to the hub and its tools alike)
fn in_dir(dir: &str, name: &str) -> String { std::path::Path::new(dir).join(name).to_string_lossy().into_owned() }
#[path = "solidread/step_cache.rs"]
mod step_cache;

/// Board exports depend on the revision and export recipe.
fn cached(dir: &str, path: &str, rev: &str, bare: bool, full: bool) -> String {
    let name = if is_assembly(path) { format!("assembly-v1-{}.{rev}.glb", stepglb::fnv(path)) }
        else if full { format!("board-full-outer-v1-{}{}.{rev}.glb", if bare { "bare-" } else { "parts-" }, stepglb::fnv(path)) }
        else { format!("board-{}.{rev}.glb", stepglb::fnv(&format!("{}{path}", if bare { "bare3|" } else { "parts3|" }))) };
    in_dir(dir, &name)
}
pub fn glb_of(kind: u32, path: &str) -> String { glb_at(kind, path, None) }
/// A STEP shares its mesh with identical copies using the same converter and detail.
/// Unreadable or changing inputs have no cache path.
pub fn glb_at(kind: u32, path: &str, fine: Option<[f64; 6]>) -> String {
    if path.to_ascii_lowercase().ends_with(".glb") { return path.to_string() }
    let dir = stepglb::cache_dir();
    if is_step(path) {
        return step_cache::model(&dir, path, fine.map_or(stepglb::NORMAL, stepglb::Detail::refined)).unwrap_or_default()
    }
    cached(&dir, path, &revision(path), kind == 3, kind == 4)
}

fn mesh_step(path: &str, out: &str, tools: &[Mesher], detail: stepglb::Detail, on: Option<&mut dyn FnMut(Streamed)>) -> Option<Ran> {
    if out.is_empty() { return Some(Ran { code: 3, out: format!("Could not read {path} as STEP") }) }
    step_cache::produce(out, || export(true, false, false, path, out, "", tools, detail, on))
}

pub(super) fn render_step(dir: &str, path: &str, tools: &[Mesher]) -> Result<String, String> {
    let out = step_cache::model(dir, path, stepglb::NORMAL).ok_or_else(|| format!("Could not read {path} as STEP"))?;
    if let Some(r) = mesh_step(path, &out, tools, stepglb::NORMAL, None) {
        if r.code != 0 { return Err(r.out.trim().to_owned()) }
    }
    Ok(out)
}
/// Pv.solid.known: the size of a model's GLB when it is already there, else 0
pub fn known(kind: u32, path: &str) -> u64 { std::fs::metadata(glb_of(kind, path)).map(|m| m.len()).unwrap_or(0) }

/// Pv.glb.flags: compact board meshes keep pads, mask and silk (the phone draws copper from its plot); the original model exports outer
/// routing, zones and real via cuts
pub fn flags(bare: bool, full: bool, out: &str, path: &str) -> Vec<String> {
    let mut a: Vec<&str> = vec!["pcb", "export", "glb", if bare { "--no-components" } else { "--subst-models" }, "--include-pads", "--include-soldermask", "--include-silkscreen"];
    if full { a.extend(["--include-tracks", "--include-zones", "--cut-vias-in-body"]) }
    a.extend(["-f", "-o", out, path]);
    a.into_iter().map(str::to_string).collect()
}
/// Pv.missing and Pv.missing.note: how many parts kicad-cli found no 3D model for, said so a bare board does not look like a bug
pub fn missing_note(log: &str) -> String {
    let n = log.lines().filter(|l| l.starts_with("Could not add 3D model")).count();
    if n == 0 { return String::new() }
    format!("{n} {} no 3D model on the hub's machine (KiCad's 3D library is not installed there, or the paths are wrong)", if n == 1 { "part has" } else { "parts have" })
}
/// What a board's export left out or warned of, for its watchers: the parts with no 3D model, then each warning on a line of its own
fn board_note(log: &str) -> String {
    let mut note: Vec<String> = Some(missing_note(log)).filter(|n| !n.is_empty()).into_iter().collect();
    note.extend(bp_kicad_core::release::said_warnings(log));
    note.join("\n")
}
/// A cached model's note. The export says it once (`log`); the model comes from the cache from then on (None), so it is kept beside it.
fn kept_note(glb: &str, log: Option<&str>) -> String {
    let at = format!("{glb}.note");
    let Some(log) = log else { return std::fs::read_to_string(at).unwrap_or_default() };
    let note = board_note(log);
    if note.is_empty() { let _ = std::fs::remove_file(at); } else { plotgen::write_infos(&at, &note) }
    note
}
/// The staged export's file name: the board's own, because kicad-cli writes its output's stem as the model's `pcb_name`, which names the
/// board's layers (`<pcb_name>_soldermask`...). Other characters than a file name's plain ones become `_`.
pub fn stage_name(path: &str) -> String {
    let stem = std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let stem: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).collect();
    format!("{}.glb", if stem.is_empty() { "model" } else { &stem })
}
/// Pv.glb.staged: the export, in a folder of its own, promoted to `out` only when it worked; the folder goes either way
fn export(step: bool, bare: bool, full: bool, path: &str, out: &str, cli: &str, tools: &[Mesher], detail: stepglb::Detail, on: Option<&mut dyn FnMut(Streamed)>) -> Ran {
    if is_assembly(path) && cli.is_empty() { return Ran { code: 127, out: "a multi-board assembly needs Backplane-eCAD on this machine: install it in Settings, KiCad".into() } }
    if !step && cli.is_empty() { return Ran { code: 127, out: "KiCad is not installed on this machine (no kicad-cli): get it from kicad.org/download or its package manager".into() } }
    if let Some(why) = super::deeplayers::args_refused(cli, &[path]) { return Ran { code: 2, out: why } }
    if let Some(d) = std::path::Path::new(out).parent() { let _ = std::fs::create_dir_all(d); }
    let Ok(dir) = stepglb::stage(out, "export-") else { return Ran { code: 3, out: "Unable to create model staging directory".into() } };
    let stage = dir.join(stage_name(path)); let at = stage.to_string_lossy().into_owned();
    let r = if step {
        // each batch read as it is said (its file goes when the tool is done) and given on as the model's triangles
        let nice = on.is_none(); // throttle background conversions only
        let mut on = on;
        let mut each = |e: stepglb::Event| if let Some(f) = on.as_mut() { match e {
            stepglb::Event::Of { leaves, .. } => f(Streamed::Of(leaves)),
            stepglb::Event::Part { leaves, glb, .. } => if let Some((tris, faces, same)) = std::fs::read(&glb).ok().and_then(|b| part_tris(&b)) { f(Streamed::Part { tris, faces, same, leaves }) },
        } };
        stepglb::convert_streaming(tools, path, &at, Some(detail), nice, Some(&mut each))
    } else if is_assembly(path) {
        let solid = dir.join("assembly.step").to_string_lossy().into_owned();
        let made = stepglb::run_merged(&[cli, "multiboard", "export-step", "-o", &solid, path], true, &super::blood::model_env(cli));
        if made.code != 0 { made } else {
            let meshed = stepglb::convert_streaming(tools, &solid, &at, Some(detail), true, None);
            if meshed.code != 0 { meshed } else { Ran { code: 0, out: made.out } } // what the export warned of is the model's note
        }
    } else {
        let a = flags(bare, full, &at, path);
        let mut argv = vec![cli]; argv.extend(a.iter().map(String::as_str));
        stepglb::run_merged(&argv, true, &super::blood::model_env(cli))
    };
    // An edit during conversion must never publish the next revision under the old digest.
    let r = if step && r.code == 0 && std::path::Path::new(out).parent().and_then(|d| step_cache::model(d.to_str()?, path, detail)).as_deref() != Some(out) {
        Ran { code: 3, out: format!("{path} changed during conversion") }
    } else { stepglb::publish(r, &stage, out) };
    let _ = std::fs::remove_dir_all(&dir);
    r
}
/// What a STEP's conversion gives as it goes: how many placed solids it has, then a batch of them meshed (triangles as `plot_of`'s, in
/// metres and upright, not thinned), in the order they were done. The whole model comes after, as always.
#[derive(Debug)]
pub enum Streamed { Of(u32), Part { tris: Vec<glb::Tri3>, faces: Vec<u8>, same: Vec<PartSame>, leaves: u32 } }
/// A batch's equal solids: their triangles once, as `Part`'s, and their places as a part frame's.
#[derive(Debug)]
pub struct PartSame { pub tris: Vec<glb::Tri3>, pub faces: Vec<u8>, pub at: Vec<[f32; 12]> }
/// A streamed batch's GLB as triangles in the axes and units of the STEP's whole model (`plot_of`), and its faces' runs, its equal
/// solids apart; None when it has none.
pub fn part_tris(bytes: &[u8]) -> Option<(Vec<glb::Tri3>, Vec<u8>, Vec<PartSame>)> {
    let (mut ts, mut faces, same) = glb::tris_same(bytes).ok()?;
    if ts.is_empty() { return None }
    let one = |mut ts: Vec<glb::Tri3>, faces: &[u32]| { solid::metres(&mut ts); solid::upright(&mut ts); let runs = solid::face_runs(faces, ts.len()); (ts, runs) };
    for s in same.iter().rev() {
        let r = s.first..s.first + s.tris.len() * s.at.len();
        if !faces.is_empty() { faces.drain(r.clone()); }
        ts.drain(r);
    }
    let same = same.into_iter().map(|s| { let (tris, faces) = one(s.tris, &s.faces); PartSame { tris, faces, at: s.at.iter().map(|m| solid::place(m, 1.0)).collect() } }).collect();
    let (ts, runs) = one(ts, &faces);
    Some((ts, runs, same))
}
/// Pv.solid.parse, without the cached text: a model's plot from its GLB
#[allow(dead_code)] // bp-plot and the tests; the hub reads through `read_streaming`
pub fn plot_of(bytes: &[u8], step: bool) -> Result<Plot, glb::TooBig> { plot_as(bytes, step, false, false) }
/// `plot_of`; `cad`: a design's own mesh (`cad_to_cached_glb`), kept exact while it fits as a STEP's is; `fine`: a zoomed STEP's, too
/// big rather than thinned (`solid::fit` would make all of it coarser than at rest).
fn plot_as(bytes: &[u8], step: bool, cad: bool, fine: bool) -> Result<Plot, glb::TooBig> {
    let (mut ts, mut faces, same) = glb::tris_same(bytes)?;
    if fine && ts.len() > solid::STEP_TRIS { return Err(glb::TooBig) }
    if step && ts.len() <= solid::STEP_TRIS && !same.is_empty() {
        if let Some(so) = solid::short(ts, faces, &same) { return Ok(solid::plot(Some(so))) }
        (ts, faces, _) = glb::tris_same(bytes)?; // too little to gain: as a file without places, read again rather than held twice
    }
    if step { solid::metres(&mut ts); solid::upright(&mut ts) } // a part from STEP stands Z up, in metres
    else if glb::is_circuit_json_glb(bytes) { solid::metres(&mut ts) } // circuit-json-to-gltf exports Y up in millimetres
    // a STEP is sent as meshed while it fits (the grid of `thin` made small holes in big assemblies jagged), with its B-rep faces when
    // its mesher said them and nothing was thinned; a board as always
    // (a board's thinned model within STEP_TRIS too: one read past its size limit on the person's word goes out in one frame)
    let ts = if step || cad { solid::fit(ts, solid::STEP_TRIS) } else { solid::fit(solid::thin(ts), solid::STEP_TRIS) };
    let runs = if step { solid::face_runs(&faces, ts.len()) } else { vec![] };
    let mut so = solid::of(&ts); if let Some(s) = so.as_mut() { s.faces = runs }
    Ok(solid::plot(so))
}
/// A STEP smaller than this has no rough picture first: its model is there as soon.
pub const ROUGH_FROM: u64 = 256 << 10;
/// A STEP's rough first picture (stepfast.rs), in the form and axes of its model. Never cached, and never what anything is measured on.
pub fn rough_plot(path: &str, most: usize, stop: &std::sync::atomic::AtomicBool) -> Result<Plot, String> {
    let b = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut r = stepfast::rough(&b, stepfast::Detail { most: most.min(stepfast::FIRST.most), ..stepfast::FIRST }, stop)?;
    drop(b);
    if !r.same.is_empty() { if let Some(so) = solid::short(r.tris.clone(), r.faces.clone(), &r.same) { return Ok(solid::plot(Some(so))) } }
    solid::metres(&mut r.tris); solid::upright(&mut r.tris);
    let mut so = solid::of(&r.tris); if let Some(s) = so.as_mut() { s.faces = solid::face_runs(&r.faces, r.tris.len()) }
    Ok(solid::plot(so))
}
/// The biggest design file converted unasked: one of 15 MB takes about 2 GB of memory while it is.
const WARM_DESIGN: u64 = 16 << 20;
/// A STEP part (or a SolidCraft design) meshed into the models cache ahead of its showing (Mech's read-ahead): whether it was meshed now, or a
/// design is in the cache (false: already there, neither of them, too big a file to mesh unasked, or it failed; a failure is meshed, and said, when the part is shown).
pub fn warm(path: &str, tools: &[Mesher]) -> bool {
    let size = std::fs::metadata(path).map_or(u64::MAX, |m| m.len());
    if is_design(path) { return size <= WARM_DESIGN && cad_to_cached_glb(path, true).is_some() }
    if !is_step(path) || size > 48 << 20 { return false }
    let out = glb_of(2, path);
    mesh_step(path, &out, tools, stepglb::NORMAL, None).is_some_and(|r| r.code == 0)
}
/// Bounded in-memory LRU cache of decoded `Plot`s keyed by `(glb_path, file_revision, step)`.
/// Eliminates repeated GLB disk reads, glTF parsing, decimation, and zigzag encoding on warm reopens
/// and A→B→A switches while invalidating automatically whenever the GLB's filesystem revision changes.
const PLOT_CACHE_MAX_ENTRIES: usize = 16;
const PLOT_CACHE_MAX_BYTES: usize = 64 << 20;

struct CachedPlot {
    key: (String, String, bool),
    bytes: usize,
    plot: std::sync::Arc<Plot>,
}

fn plot_cache() -> &'static std::sync::Mutex<Vec<CachedPlot>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Vec<CachedPlot>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn plot_approx_bytes(p: &Plot) -> usize {
    p.solid.as_ref().map_or(0, |s| s.d.len() + s.faces.len() + s.short.as_ref().map_or(0, |s| s.d.len() + s.faces.len() + s.same.len()))
        + p.cs.iter().map(|c| c.d.len()).sum::<usize>()
        + 256
}

fn plot_cache_get(out: &str, rev: &str, step: bool) -> Option<std::sync::Arc<Plot>> {
    if rev.is_empty() { return None }
    let mut g = plot_cache().lock().unwrap_or_else(|e| e.into_inner());
    let idx = g.iter().position(|e| e.key.0 == out && e.key.1 == rev && e.key.2 == step)?;
    let entry = g.remove(idx);
    let cloned = entry.plot.clone();
    g.push(entry); // MRU at tail
    Some(cloned)
}

fn plot_cache_put(out: &str, rev: &str, step: bool, plot: std::sync::Arc<Plot>) {
    if rev.is_empty() { return }
    let bytes = plot_approx_bytes(&plot);
    if bytes > PLOT_CACHE_MAX_BYTES { return }
    let mut g = plot_cache().lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|e| !(e.key.0 == out && e.key.2 == step));
    g.push(CachedPlot { key: (out.to_string(), rev.to_string(), step), bytes, plot });
    let mut total: usize = g.iter().map(|e| e.bytes).sum();
    while g.len() > PLOT_CACHE_MAX_ENTRIES || (total > PLOT_CACHE_MAX_BYTES && g.len() > 1) {
        let old = g.remove(0);
        total = total.saturating_sub(old.bytes);
    }
}

/// `read`, a STEP not meshed yet streaming its parts to `on` while it is (a cached one, a board or a GLB says nothing there). `fine`: a
/// STEP refined around that box (its solids there meshed finer: `stepglb::Detail::refined`), kept as a mesh of its own. `asked`: the
/// person asked for this model past the size limit (`solid::fits_asked`).
pub fn read_streaming(kind: u32, path: &str, cli: &str, tools: &[Mesher], infos: &str, fine: Option<[f64; 6]>, asked: bool, on: Option<&mut dyn FnMut(Streamed)>) -> Got {
    let mut isglb = path.to_ascii_lowercase().ends_with(".glb");
    let mut model_path = path.to_string();
    let step = is_step(path);
    let cad = !isglb && !step && is_other_cad(path);
    if cad {
        if let Some(converted) = cad_to_cached_glb(path, false) {
            model_path = converted;
            isglb = true;
        } else {
            let name = std::path::Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path);
            return fail(format!("{name} opens in Backplane Desktop's SolidCraft pane; install SolidCraft or export .step/.glb for phone/web 3D viewing"));
        }
    }
    let out = glb_at(kind, &model_path, fine);
    let detail = fine.map_or(stepglb::NORMAL, stepglb::Detail::refined);
    let made = !isglb && !stepglb::have(&out);
    let r = if !made { Ran::default() } else if step { mesh_step(path, &out, tools, detail, on).unwrap_or_default() } else { export(false, kind == 3, kind == 4, &model_path, &out, cli, tools, detail, on) };
    if r.code != 0 { return fail(format!("3D export failed: {}", r.out.trim().chars().take(600).collect::<String>())) }
    let note = if cad { std::fs::read_to_string(format!("{out}.note")).unwrap_or_default() }
        else if isglb || step { String::new() } else { kept_note(&out, made.then_some(r.out.as_str())) };
    // Reopening a model usually leaves the info file empty. Still clear a previous warning.
    if !note.is_empty() || !std::fs::metadata(infos).is_ok_and(|m| m.is_file() && m.len() == 0) {
        plotgen::write_infos(infos, &note);
    }
    let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    if !solid::fits_asked(size, step || cad, asked) { return fail(solid::big_for(size, step || cad, asked)) }
    let mut out_rev = revision(&out);
    // A design keeps more detail than a direct watch of its exported GLB. Separate both cache recipes.
    if cad && !out_rev.is_empty() { out_rev.insert_str(0, "cad:"); }
    if let Some(cached_plot) = plot_cache_get(&out, &out_rev, step) {
        return Got { code: 0, text: String::new(), plot: Some(cached_plot) };
    }
    // Small models cost less to decode than to stage and publish a second file.
    let disk = (size >= 256 << 10 && !out_rev.is_empty()).then(|| plot_disk::Slot::new(&out, &out_rev, step));
    if let Some(p) = disk.as_ref().and_then(plot_disk::Slot::load) {
        let p = std::sync::Arc::new(p);
        plot_cache_put(&out, &out_rev, step, p.clone());
        return Got { code: 0, text: String::new(), plot: Some(p) };
    }
    let decoded = plot_as(&std::fs::read(&out).unwrap_or_default(), step, cad, fine.is_some());
    // Release large decode buffers once. Trimming every allocator arena on
    // a memory-cache hit stalls other readers and frees no triangle storage.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    if size >= 256 << 10 { unsafe { libc::malloc_trim(0); } }
    match decoded {
        Ok(p) => {
            let p = std::sync::Arc::new(p);
            plot_cache_put(&out, &out_rev, step, p.clone());
            if let Some(slot) = disk { slot.enqueue(p.clone()); }
            Got { code: 0, text: String::new(), plot: Some(p) }
        }
        Err(_) => fail(solid::big_for(size, step || cad, asked)),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    #[test] fn a_model_is_cached_by_its_exact_revision_and_recipe() {
        let r = "1.2.3.4.5.6.7";
        let c = |n: String| in_dir("/c", &n);
        assert_eq!(cached("/c", "/p/b.kicad_pcb", r, false, false), c(format!("board-{}.{r}.glb", stepglb::fnv("parts3|/p/b.kicad_pcb"))));
        assert_eq!(cached("/c", "/p/b.kicad_pcb", r, true, false), c(format!("board-{}.{r}.glb", stepglb::fnv("bare3|/p/b.kicad_pcb"))));
        assert_eq!(cached("/c", "/p/b.kicad_pcb", r, false, true), c(format!("board-full-outer-v1-parts-{}.{r}.glb", stepglb::fnv("/p/b.kicad_pcb"))));
        assert_eq!(glb_of(2, "/p/own.glb"), "/p/own.glb");
    }
    #[test] fn a_failed_feature_of_a_design_is_named_and_another_answer_is_none() {
        let out = |tl: &str| format!(r#"[{{"bytes":1780,"format":"Glb"}},{{"name":"bad","timeline":{tl}}}]"#);
        assert_eq!(cad_note(out(r#"[{"id":1,"name":"Box1"},{"id":2,"name":"Fillet1","error":"too large"},{"id":3,"name":"Hole1","error":null}]"#).as_bytes()).as_deref(), Some("Fillet1 failed: too large"));
        assert_eq!(cad_note(out("[]").as_bytes()).as_deref(), Some(""));
        for other in ["", "not json", "[]", r#"[{"bytes":1}]"#, r#"{"error":{"step":2},"results":[{},{}]}"#] { assert_eq!(cad_note(other.as_bytes()), None, "{other}") }
        assert!(is_design("a/B.SC") && is_design("x.solidcraft") && !is_design(".sc") && !is_design("a.step") && !is_design("a.stl"));
    }
    #[test] fn a_designs_mesh_is_kept_exact_where_another_glb_is_thinned() {
        let b = step_glb(&places(3), true);
        let (cad, other) = (plot_as(&b, false, true, false).unwrap().solid.unwrap(), plot_as(&b, false, false, false).unwrap().solid.unwrap());
        assert_eq!((cad.n, cad.d.clone()), solid::part_mesh(&glb::tris(&b).unwrap()));
        assert_ne!(cad.d, other.d);
    }
    #[test] fn one_model_is_converted_once_at_a_time() {
        let (n, most) = (std::sync::atomic::AtomicUsize::new(0), std::sync::atomic::AtomicUsize::new(0));
        use std::sync::atomic::Ordering::SeqCst;
        std::thread::scope(|s| for _ in 0..4 { s.spawn(|| { let _t = Converting::turn("solidread-test"); most.fetch_max(n.fetch_add(1, SeqCst) + 1, SeqCst); std::thread::sleep(std::time::Duration::from_millis(5)); n.fetch_sub(1, SeqCst); }); });
        assert_eq!(most.load(SeqCst), 1);
        let _other = (Converting::turn("solidread-a"), Converting::turn("solidread-b"));
    }
    fn assembly(d: &std::path::Path, boards: &[&str]) -> String {
        let p = d.join("s.kicad_mbasm");
        let each: String = boards.iter().enumerate().map(|(i, b)| format!("(board_instance \"b{i}\" (pcb \"{b}\"))")).collect();
        std::fs::write(&p, format!("(kicad_mbasm (version 1) {each})")).unwrap(); p.to_string_lossy().into_owned()
    }
    #[test] fn an_assembly_is_made_again_when_one_of_its_boards_changes() {
        let d = work("mbasm"); std::fs::create_dir(d.join("a")).unwrap();
        std::fs::write(d.join("a/a.kicad_pcb"), "one").unwrap(); std::fs::write(d.join("b.kicad_pcb"), "one").unwrap();
        let p = assembly(&d, &["a/a.kicad_pcb", "b.kicad_pcb", "a\\\\a.kicad_pcb"]);
        assert_eq!(assembly_boards(&p).len(), 2, "a board placed twice counts once");
        let was = glb_of(2, &p);
        assert_eq!(was, glb_of(2, &p));
        std::fs::write(d.join("b.kicad_pcb"), "changed").unwrap();
        assert_ne!(was, glb_of(2, &p));
    }
    #[test] fn an_assembly_with_a_board_outside_the_project_is_refused_by_name() {
        let d = work("mbasm-out"); std::fs::create_dir(d.join("p")).unwrap();
        std::fs::write(d.join("far.kicad_pcb"), "x").unwrap(); std::fs::write(d.join("p/in.kicad_pcb"), "x").unwrap();
        let root = d.join("p"); let r = root.to_string_lossy().into_owned();
        assert_eq!(assembly_refusal(&r, &assembly(&root, &["in.kicad_pcb", "gone.kicad_pcb"])), None);
        assert!(assembly_refusal(&r, &assembly(&root, &["in.kicad_pcb", "../far.kicad_pcb"])).unwrap().contains("far.kicad_pcb"));
    }
    #[test] fn without_the_engine_an_assembly_says_what_it_needs() {
        let d = work("mbasm-none"); let p = assembly(&d, &["b.kicad_pcb"]);
        let g = read_streaming(2, &p, "", &[], &d.join("i").to_string_lossy(), None, false, None);
        assert!(g.code == 3 && g.text.contains("Backplane-eCAD"), "{g:?}");
    }
    #[test] fn renders_reuse_the_viewers_mesh_across_worktrees() {
        let d = work("step-render");
        let dir = d.to_str().unwrap();
        let a = d.join("a.step");
        let b = d.join("b.step");
        std::fs::write(&a, b"ISO-10303-21; lid").unwrap();
        std::fs::copy(&a, &b).unwrap();
        let mesh = step_cache::model(dir, a.to_str().unwrap(), stepglb::NORMAL).unwrap();
        std::fs::write(&mesh, b"glb").unwrap();
        assert_eq!(render_step(dir, b.to_str().unwrap(), &[]).unwrap(), mesh);
    }
    #[test] fn what_a_boards_export_warned_of_is_still_told_when_the_model_comes_from_the_cache() {
        let d = work("note"); let out = d.join("board-1.glb").to_string_lossy().into_owned();
        let log = "Could not add 3D model for C1.\nFile not found: a.wrl\nWarning: the flexible layers are not in this file\n";
        let want = "1 part has no 3D model on the hub's machine (KiCad's 3D library is not installed there, or the paths are wrong)\nthe flexible layers are not in this file";
        assert_eq!(kept_note(&out, None), "", "a model cached before notes were kept");
        assert_eq!(kept_note(&out, Some(log)), want);
        assert_eq!(kept_note(&out, None), want, "from the cache");
        assert_eq!((kept_note(&out, Some("GLB file created.\n")), kept_note(&out, None)), (String::new(), String::new()), "made again with nothing to warn of");
    }
    fn work(tag: &str) -> crate::plat::tmp::TempDir { crate::plat::tmp::dir(&format!("solidread-{tag}")) }
    #[test] fn a_model_reopen_clears_old_warnings_and_keeps_an_empty_info_file() {
        let d = work("warnings");
        let (model, infos) = (d.join("m.glb"), d.join("model.info"));
        std::fs::write(&model, step_glb(&places(1), true)).unwrap();
        std::fs::write(&infos, "old warning").unwrap();
        let read = || read_streaming(2, &model.to_string_lossy(), "", &[], &infos.to_string_lossy(), None, false, None);
        assert_eq!(read().code, 0);
        assert_eq!(std::fs::read(&infos).unwrap(), b"");
        let rev = revision(&infos.to_string_lossy());
        assert_eq!(read().code, 0);
        assert_eq!(revision(&infos.to_string_lossy()), rev);
    }
    #[test] fn a_glb_too_big_is_refused_saying_so_and_garbage_is_no_model() {
        let d = work("big"); let f = d.join("m.glb"); let infos = d.join("i").to_string_lossy().into_owned();
        let big = vec![0u8; solid::MOST as usize + 1]; std::fs::write(&f, &big).unwrap();
        let p = f.to_string_lossy();
        let g = read_streaming(2, &p, "", &[], &infos, None, false, None); assert_eq!((g.code, g.text.as_str()), (3, "This 3D model is too big to show here (13 MB; the hub reads models up to 12 MB)"));
        let g = read_streaming(2, &p, "", &[], &infos, None, true, None); assert_eq!(g.code, 0, "asked for: read past the limit ({})", g.text);
        std::fs::write(&f, b"not a model").unwrap();
        let g = read_streaming(2, &p, "", &[], &infos, None, false, None); assert_eq!(g.code, 0); let pl = g.plot.unwrap(); assert_eq!((pl.solid.as_ref(), pl.thick), (None, 0));
    }
    /// A STEP's GLB as backplane-step2glb writes it: a plate alone, then a curved solid of two colours at `at` (column-major), its mesh
    /// once with a node a place, or (`flat`) once a place.
    fn step_glb(at: &[[f64; 16]], flat: bool) -> Vec<u8> {
        let plate = [[0.0f32, 0., 0.], [40., 0., 0.], [0., 25., 0.013]];
        let ring: Vec<[f32; 3]> = (0..60).map(|i| { let a = i as f32 * 0.1; [2.75 * a.cos(), 2.75 * a.sin(), if i % 2 == 0 { 0. } else { 3.0417 }] }).collect();
        let mut bin: Vec<u8> = plate.iter().chain(&ring).flatten().flat_map(|x| x.to_le_bytes()).collect();
        let (vp, vr, ip) = (36, ring.len() * 12, bin.len());
        bin.extend([0u32, 1, 2].iter().flat_map(|x| x.to_le_bytes()));
        let ix = |a: u32, b: u32| (a..b - 2).flat_map(|k| if k % 2 == 0 { [k, k + 1, k + 2] } else { [k + 1, k, k + 2] }).flat_map(u32::to_le_bytes).collect::<Vec<u8>>();
        let (one, two) = (ix(0, 30), ix(30, 60)); let (i1, i2) = (bin.len(), bin.len() + one.len()); bin.extend(&one); bin.extend(&two);
        let mesh = r#"{"primitives":[{"attributes":{"POSITION":2},"indices":3,"material":1,"extras":{"faces":[0,16]}},{"attributes":{"POSITION":2},"indices":4,"material":2,"extras":{"faces":[30]}}]}"#;
        let nodes: Vec<String> = at.iter().enumerate().map(|(k, m)| format!(r#"{{"mesh":{},"matrix":{m:?}}}"#, if flat { k + 1 } else { 1 })).collect();
        glb::tests::glb(&format!(r#"{{"asset":{{"generator":"backplane-step2glb (OpenCascade)"}},"scene":0,"scenes":[{{"nodes":[{}]}}],"nodes":[{{"mesh":0}},{}],
          "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1,"material":0,"extras":{{"faces":[0]}}}}]}},{}],
          "materials":[{{"pbrMetallicRoughness":{{"baseColorFactor":[1,0,0,1]}}}},{{"pbrMetallicRoughness":{{"baseColorFactor":[0,1,0,1]}}}},{{"pbrMetallicRoughness":{{"baseColorFactor":[0,0,1,1]}}}}],
          "bufferViews":[{{"byteOffset":0,"byteLength":{vp}}},{{"byteOffset":{ip},"byteLength":12}},{{"byteOffset":{vp},"byteLength":{vr}}},{{"byteOffset":{i1},"byteLength":{}}},{{"byteOffset":{i2},"byteLength":{}}}],
          "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},{{"bufferView":1,"componentType":5125,"count":3,"type":"SCALAR"}},{{"bufferView":2,"componentType":5126,"count":60,"type":"VEC3"}},{{"bufferView":3,"componentType":5125,"count":{},"type":"SCALAR"}},{{"bufferView":4,"componentType":5125,"count":{},"type":"SCALAR"}}]}}"#,
            (0..=at.len()).map(|k| k.to_string()).collect::<Vec<_>>().join(","), nodes.join(","), vec![mesh; if flat { at.len() } else { 1 }].join(","), one.len(), two.len(), one.len() / 4, two.len() / 4), &bin)
    }
    /// A meshed STEP for a test's stand-in mesher to write.
    /// A GLB of one triangle more than a STEP's model goes out with.
    pub(crate) fn past_most() -> Vec<u8> {
        let n = (solid::STEP_TRIS + 1) * 3; let mut bin = Vec::with_capacity(n * 12);
        for i in 0..n { let (t, k) = ((i / 3) as f32, i % 3); for v in [t % 800.0 + (k == 1) as u8 as f32, (t / 800.0).floor() + (k == 2) as u8 as f32, 0.0] { bin.extend(v.to_le_bytes()) } }
        glb::tests::glb(&format!(r#"{{"asset":{{"version":"2.0"}},"scenes":[{{"nodes":[0]}}],"scene":0,"nodes":[{{"mesh":0}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":{n},"type":"VEC3"}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":{0}}}],"buffers":[{{"byteLength":{0}}}]}}"#, bin.len()), &bin)
    }
    #[test] fn a_zoomed_model_past_what_goes_out_is_refused_not_thinned() {
        let b = past_most();
        assert!(plot_as(&b, true, false, true).is_err());
        let at_rest = plot_as(&b, true, false, false).unwrap().solid.unwrap(); assert!(at_rest.n as usize <= solid::STEP_TRIS);
        assert!(plot_as(&two_bodies(), true, false, true).is_ok());
    }
    pub(crate) fn two_bodies() -> Vec<u8> { step_glb(&places(2), false) }
    pub(crate) fn three_bodies() -> Vec<u8> { step_glb(&places(3), false) }
    /// Turned about a skew axis and moved; every fifth mirrored too.
    fn places(n: usize) -> Vec<[f64; 16]> {
        (0..n).map(|i| { let (s, c) = (i as f64 * 0.37).sin_cos(); let (r, q) = (0.6f64, 0.8f64); let f = if i % 5 == 4 { -1.0 } else { 1.0 };
            [c * f, s * r * f, s * q * f, 0., -s, c * r, c * q, 0., 0., -q, r, 0., i as f64 * 8.0037, (i % 7) as f64 * -3.3, 0.5, 1.] }).collect()
    }
    #[test]
    fn plot_disk_preserves_faces_and_instances_and_rejects_stale_or_corrupt_records() {
        let dir = work("plot-disk");
        let file = dir.join("slot");
        let slot = |rev, step| {
            let mut s = plot_disk::Slot::new("part.glb", rev, step);
            s.file = file.to_string_lossy().into_owned(); // force a collision in this temporary cache
            s
        };
        let current = slot("1", true);
        assert!(current.load().is_none());
        for flat in [true, false] {
            let plot = plot_of(&step_glb(&places(40), flat), true).unwrap();
            current.store(&plot);
            assert_eq!(current.load(), Some(plot));
            assert!(slot("2", true).load().is_none());
            assert!(slot("1", false).load().is_none());
        }
        let mut bytes = std::fs::read(&file).unwrap();
        bytes[64] ^= 1;
        std::fs::write(&file, &bytes).unwrap();
        assert!(current.load().is_none());
        std::fs::write(&file, &bytes[..35]).unwrap();
        assert!(current.load().is_none());
    }
    fn corners(so: &super::super::plot::Solid) -> Vec<(u32, [i32; 9])> {
        let (mut at, mut c, mut p) = (0, 0u32, [0i32; 3]);
        let mut next = || { let (mut z, mut s) = (0u32, 0); loop { let b = so.d[at]; at += 1; z |= ((b & 127) as u32) << s; s += 7; if b & 128 == 0 { return z } } };
        (0..so.n).map(|_| { c ^= next(); (c, std::array::from_fn(|k| { let z = next(); p[k % 3] += ((z >> 1) as i32) ^ -((z & 1) as i32); p[k % 3] })) }).collect()
    }
    #[test] fn equal_solids_go_once_and_make_the_triangles_colours_and_faces_there_were() {
        let at = places(40);
        let (now, was) = (plot_of(&step_glb(&at, false), true).unwrap().solid.unwrap(), plot_of(&step_glb(&at, true), true).unwrap().solid.unwrap());
        assert!(was.short.is_none(), "forty meshes: nothing to write once");
        assert_eq!((now.n, was.n), (1 + 40 * 56, 1 + 40 * 56));
        assert_eq!(now.faces, was.faces);
        for ((ca, a), (cb, b)) in corners(&now).iter().zip(corners(&was)) { assert!(*ca == cb && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 1), "a corner moved more than 10 um: {a:?} {b:?}") }
        assert!(now.b.iter().zip(was.b).all(|(x, y)| (*x as i32 - y as i32).abs() <= 1), "{:?} {:?}", now.b, was.b);
        let s = now.short.as_ref().unwrap();
        assert_eq!(super::super::plot::unfold(s, 10_000), Some((now.n, now.d.clone(), now.faces.clone())), "a client that unfolds it holds the same bytes");
        assert!((s.d.len() + s.same.len()) * 3 < now.d.len(), "{} + {} of {}", s.d.len(), s.same.len(), now.d.len());
        // two places of a small solid are not worth it, and a board or a GLB is left as it is
        assert!(plot_of(&step_glb(&at[..1], false), true).unwrap().solid.unwrap().short.is_none());
        assert!(plot_of(&step_glb(&at, false), false).unwrap().solid.unwrap().short.is_none());
    }
    #[test] fn a_step_with_too_little_to_gain_is_the_mesh_it_was() {
        // the plate, one triangle, at eight places in a row between solids of their own: a place is more bytes than the triangle
        let mut b = step_glb(&places(12), true);
        for k in 2..10 { let (from, to) = (format!(r#"{{"mesh":{k},"#), r#"{"mesh":0,"#); let i = b.windows(10).position(|w| w == from.as_bytes()).unwrap(); b[i..i + 10].copy_from_slice(to.as_bytes()) }
        let (mut ts, _, same) = glb::tris_same(&b).unwrap(); assert_eq!(same.iter().map(|s| s.at.len()).collect::<Vec<_>>(), [8]);
        solid::metres(&mut ts); solid::upright(&mut ts);
        let so = plot_of(&b, true).unwrap().solid.unwrap();
        assert!(so.short.is_none()); assert_eq!((so.n, so.d), solid::part_mesh(&ts), "every triangle in its order, to the byte");
    }
    #[test] fn a_streamed_batch_gives_its_equal_solids_once_with_their_places() {
        let at = places(6);
        let (tris, faces, same) = part_tris(&step_glb(&at, false)).unwrap();
        assert_eq!((tris.len(), faces.as_slice(), same.len(), same[0].tris.len(), same[0].at.len()), (1, &[1u8][..], 1, 56, 6));
        let whole = plot_of(&step_glb(&at, true), true).unwrap().solid.unwrap();
        let want = &corners(&whole)[1..];
        for (k, m) in same[0].at.iter().enumerate() { for (j, (t, color)) in solid::ints(&same[0].tris).enumerate() {
            let (c, w) = &want[k * 56 + j]; assert_eq!(color, *c);
            for v in 0..3 { for r in 0..3 { let x = (0..3).map(|a| m[4 * r + a] * t[3 * v + a] as f32).sum::<f32>() + m[4 * r + 3]; assert!((x - w[3 * v + r] as f32).abs() <= 1.6, "{x} {}", w[3 * v + r]) } }
        } }
        let (tris, _, same) = part_tris(&step_glb(&at, true)).unwrap();
        assert_eq!((tris.len(), same.len()), (1 + 6 * 56, 0));
    }
    #[test] fn solidread_managed_parent_honors_windows_prefix_and_builds() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| {
            pairs.iter().find(|p| p.0 == k).map(|p| p.1.to_string()).filter(|v| !v.is_empty())
        };
        let home = std::path::Path::new("/h/hub");
        let with_pfx = env(&[("LOCALAPPDATA", r"C:\Users\Ann\AppData\Local"), ("BACKPLANE_PREFIX", r"D:\Backplane")]);
        assert_eq!(managed_parent_in(true, &with_pfx, None, None), Some(std::path::PathBuf::from(r"D:\Backplane").join("solidcraft")));
        let default_win = env(&[("LOCALAPPDATA", r"C:\Users\Ann\AppData\Local")]);
        assert_eq!(managed_parent_in(true, &default_win, Some(r"E:\BP"), Some(home)), Some(std::path::PathBuf::from(r"E:\BP").join("solidcraft")));
        assert_eq!(managed_parent_in(true, &default_win, None, Some(home)), Some(std::path::PathBuf::from(r"C:\Users\Ann\AppData\Local\Backplane").join("solidcraft")));
        assert_eq!(managed_parent_in(false, &with_pfx, None, Some(home)), Some(home.join("solidcraft")));
        assert_eq!(managed_parent_in(false, &with_pfx, None, None), None);
    }
}
