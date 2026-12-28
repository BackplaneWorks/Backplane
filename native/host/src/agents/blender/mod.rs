//! Headless product shots. One single-flight worker per canonical project and scene.
//! Only acknowledged edits survive a worker restart via its atomic .blend file.
pub(crate) mod runtime;
use crate::{
    files::kicad::{pcb3d::models, stepglb},
    proc::{tokio_cmd, Kind},
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, LazyLock},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdout},
    sync::Mutex,
    time::{timeout, Instant},
};

const BRIDGE: &str = include_str!("bridge.py");
const LIB: &str = include_str!("library.json");
fn library() -> Value {
    serde_json::from_str(LIB).expect("embedded material library")
}
pub fn tools() -> Vec<Value> {
    let lib = library();
    let materials: Vec<_> = lib["materials"].as_object().unwrap().keys().collect();
    let mut result = Vec::new();
    let mut add = |name: &str, desc: &str, mut props: Value, required: &[&str]| {
        if !matches!(name, "runtime" | "library") {
            props["scene"] = json!({"type":"string","pattern":"^[a-zA-Z0-9_-]{1,64}$","description":"Persistent scene in this project, default main"});
        }
        result.push(json!({"name":format!("blender_{name}"),"description":desc,"annotations":{"readOnlyHint":matches!(name,"library"|"status"|"inspect")},"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false}}));
    };
    let material = json!({"type":"string","enum":materials});
    let stage = json!({"type":"string","enum":lib["stages"]});
    let focus = json!({"type":"string","description":"Optional mesh glob such as J1 * for an intentional detail crop"});
    let view = json!({"type":"string","enum":lib["views"]});
    add("runtime","Inspect download progress, install pinned LTS with consent, or select system/managed/auto.",json!({"action":{"type":"string","enum":["status","install","select"]},"runtime":{"type":"string","enum":["auto","system","managed"]},"consent":{"type":"boolean"}}),&[]);
    add(
        "library",
        "List built-in hardware finishes, stages and camera views, even before installation.",
        json!({}),
        &[],
    );
    add(
        "status",
        "Probe Blender version and active Cycles backend and devices.",
        json!({}),
        &[],
    );
    add("swatches","Create a labeled chart of every hardware finish in an empty scene. Render it square with view top.",json!({}), &[]);
    add("inspect","List meshes with world bounds in mm and material slots, camera, lights and render settings.",json!({}),&[]);
    add("import","Append a project STEP/STP, KiCad WRL, GLB/GLTF, STL or OBJ. Normalize to metres, ground and frame. Auto-finish KiCad layers.",json!({"path":{"type":"string"},"expect_refs":{"type":"string","description":"Space-separated expected component refs to check for missing models"},"reference":{"type":"string","description":"Mount this missing component on a KiCad board using its footprint origin. Use absolute board GLB coordinates."},"x_mm":{"type":"number"},"y_mm":{"type":"number"},"lift_mm":{"type":"number"},"side":{"type":"string","enum":["top","bottom"]},"rotation_deg":{"type":"number"},"units":{"type":"string","enum":["mm","m","inch"]},"mask":{"type":"string","enum":materials.iter().filter(|m|m.starts_with("mask_")).collect::<Vec<_>>()},"material":material,"stage":stage,"view":view}),&["path"]);
    add(
        "material",
        "Replace slots on mesh names matching a glob. Optionally filter by material name glob. Inspect first.",
        json!({"target":{"type":"string"},"material_match":{"type":"string"},"material":material}),
        &["target", "material"],
    );
    add(
        "stage",
        "Rebuild framing. studio for neutral color, dark for contrast, rim for metal edges, grid for 5 mm scale, macro for detail. Turntable angle in radians.",
        json!({"stage":stage,"view":view,"angle":{"type":"number"}}),
        &[],
    );
    add("exec","Trusted local Python only, unsandboxed. bpy supplied. Assign JSON-safe result. Scene rolls back on failure, external effects do not.",json!({"code":{"type":"string"}}),&["code"]);
    let size = json!({"type":"integer","minimum":64,"maximum":8192});
    add("render","Denoised Cycles PNG/JPEG or orbit MP4 (24 fps, default 96 frames) to a new project file. Returns absolute path, device and seconds. keep_camera preserves custom rigs.",json!({"path":{"type":"string"},"quality":{"type":"string","enum":["preview","final"]},"samples":{"type":"integer","minimum":1,"maximum":2048},"width":size,"height":size,"stage":stage,"view":view,"angle":{"type":"number"},"focus":focus,"context":{"type":"number","description":"Crop width multiplier for focus (1 to 10)"},"frames":{"type":"integer","minimum":4,"maximum":360},"keep_camera":{"type":"boolean"}}),&["path"]);
    add("open","Only on request. Launch Blender UI with an independent editable copy of this checkpoint at a new project .blend path.",json!({"path":{"type":"string"}}),&["path"]);
    result
}

/// Explicit `LOCK_UN` on drop so a concurrent `fork()` before `execve()` in another thread cannot hold the flock past drop.
struct Lease(fs::File);
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
struct Worker {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
    exe: PathBuf,
    selection: String,
    last: Instant,
    /// The request in flight denoises on the graphics card.
    gpu_denoise: bool,
    _lease: Lease,
}
impl Worker {
    async fn start(root: &Path, dir: &Path, selection: String) -> Result<Self> {
        let (exe, _) = runtime::resolve(root, &selection).await?;
        fs::create_dir_all(dir)?;
        let lease = fs::File::create(dir.join("lease"))?;
        lease
            .try_lock()
            .map_err(|_| anyhow!("Scene busy in another hub"))?;
        let lease = Lease(lease);
        fs::write(dir.join("bridge.py"), BRIDGE)?;
        fs::write(dir.join("library.json"), LIB)?;
        let mut cmd = tokio_cmd(Kind::Shell, &exe);
        // Scripts run as the local user. Do not pass provider credentials to them.
        for (name, _) in std::env::vars_os() {
            let key = name.to_string_lossy().to_ascii_uppercase();
            if ["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL"]
                .iter()
                .any(|s| key.contains(s))
            {
                cmd.env_remove(name);
            }
        }
        cmd.current_dir(dir)
            .args([
                "--background",
                "--factory-startup",
                "--disable-autoexec",
                "--python-exit-code",
                "1",
                "--python",
            ])
            .arg(dir.join("bridge.py"))
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(fs::File::create(dir.join("worker.log"))?))
            .kill_on_drop(true);
        let mut child = cmd.spawn()?;
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        Ok(Self {
            child,
            lines,
            exe,
            selection,
            last: Instant::now(),
            gpu_denoise: false,
            _lease: lease,
        })
    }
    async fn exchange(&mut self, a: &Value) -> Result<Value> {
        self.gpu_denoise = false;
        let line = format!("{a}\n");
        self.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(line.as_bytes())
            .await?;
        while let Some(line) = self.lines.next_line().await? {
            if line == "BP_GPU_DENOISE" {
                self.gpu_denoise = true;
            }
            if let Some(data) = line.strip_prefix("BP_RESULT ") {
                let mut response: Value = serde_json::from_str(data)?;
                if response["recoverable"] == true && response["error"].is_string() {
                    return Ok(response);
                }
                if let Some(e) = response["error"].as_str() {
                    bail!("{e}")
                }
                ensure!(response["ok"].is_object(), "Invalid worker response");
                return Ok(response["ok"].take());
            }
        }
        bail!("Blender exited unexpectedly. Retry from the last checkpoint.")
    }
}

type Slot = Arc<Mutex<Option<Worker>>>;
static SESSIONS: LazyLock<Mutex<HashMap<PathBuf, Slot>>> = LazyLock::new(Default::default);
async fn session(dir: &Path) -> Slot {
    let mut sessions = SESSIONS.lock().await;
    if let Some(slot) = sessions.get(dir) {
        return slot.clone();
    }
    let slot = Arc::new(Mutex::new(None));
    sessions.insert(dir.to_owned(), slot.clone());
    let key = dir.to_owned();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(120)).await;
            let mut map = SESSIONS.lock().await;
            let Some(slot) = map.get(&key) else { return };
            if Arc::strong_count(slot) == 1
                && slot.try_lock().is_ok_and(|w| {
                    w.as_ref()
                        .is_none_or(|s| s.last.elapsed() > Duration::from_secs(120))
                })
            {
                map.remove(&key);
                return;
            }
        }
    });
    slot
}
fn scene_name(a: &Value) -> Result<&str> {
    let name = a["scene"].as_str().unwrap_or("main");
    ensure!(
        !name.is_empty()
            && name.len() <= 64
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
        "Invalid scene name"
    );
    Ok(name)
}
/// Resolve each existing component before creating the next. Reject symlink escapes
/// even when the final directory does not exist yet.
fn output_dir(root: &Path, dir: &Path) -> Result<PathBuf> {
    let relative = dir.strip_prefix(root).context("Path escapes project")?;
    ensure!(
        relative
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_))),
        "Invalid output path"
    );
    let mut parent = root.to_owned();
    for component in relative.components() {
        let next = parent.join(component);
        if !next.try_exists()? {
            if let Err(e) = fs::create_dir(&next) {
                if e.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(e.into());
                }
            }
        }
        parent = next.canonicalize()?;
        ensure!(
            parent.starts_with(root) && parent.is_dir(),
            "Output directory escapes project"
        );
    }
    Ok(parent)
}
fn path(root: &Path, a: &Value, op: &str) -> Result<PathBuf> {
    let p = root.join(a["path"].as_str().context("Specify a path")?);
    let ext = p
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let p = match op {
        "import" => {
            ensure!(
                matches!(
                    ext.as_str(),
                    "step" | "stp" | "wrl" | "glb" | "gltf" | "obj" | "stl"
                ) && p.is_file(),
                "Unsupported or missing model"
            );
            p.canonicalize()?
        }
        _ => {
            ensure!(
                if op == "open" {
                    ext == "blend"
                } else {
                    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "mp4")
                },
                "Use .blend for open or .png/.jpg/.mp4 for render"
            );
            ensure!(p.symlink_metadata().is_err(), "Choose a new file");
            output_dir(root, p.parent().context("No parent")?)?
                .join(p.file_name().context("No filename")?)
        }
    };
    ensure!(p.starts_with(root), "Path escapes project");
    Ok(p)
}
fn convert(home: &Path, src: &Path, dst: &Path) -> Result<()> {
    if src.extension().unwrap().eq_ignore_ascii_case("wrl") {
        fs::write(
            dst,
            models::wrl_to_glb(&fs::read_to_string(src)?).map_err(anyhow::Error::msg)?,
        )?;
    } else {
        let r = stepglb::convert(
            &stepglb::machine(home),
            &src.to_string_lossy(),
            &dst.to_string_lossy(),
            None,
            false,
        );
        ensure!(r.code == 0 && dst.is_file(), "STEP conversion: {}", r.out);
    }
    Ok(())
}
fn validate(op: &str, a: &Value) -> Result<()> {
    if a.get("reference").is_some() {
        ensure!(
            a["x_mm"].is_number()
                && a["y_mm"].is_number()
                && a["reference"]
                    .as_str()
                    .is_some_and(|r| !r.trim().is_empty()),
            "Mounting a component requires a reference, x_mm and y_mm"
        );
    } else {
        ensure!(
            !["x_mm", "y_mm", "rotation_deg", "lift_mm", "side"]
                .iter()
                .any(|k| a.get(*k).is_some()),
            "Use reference when placing a component"
        );
    }
    if let Some(c) = a["context"].as_f64() {
        ensure!(
            a["focus"].is_string() && (1.0..=10.).contains(&c),
            "Specify focus and a context multiplier from 1 to 10"
        );
    }
    let defs = tools();
    let name = format!("blender_{op}");
    let schema = &defs
        .iter()
        .find(|t| t["name"] == name)
        .context("Unknown tool")?["inputSchema"];
    for key in schema["required"].as_array().unwrap() {
        ensure!(a.get(key.as_str().unwrap()).is_some(), "Missing {key}")
    }
    for (k, v) in a.as_object().context("Expected arguments object")? {
        let prop = &schema["properties"][k];
        let valid = match prop["type"].as_str() {
            Some("number") => v.is_number(),
            Some("string") => v.is_string(),
            Some("integer") => v.as_u64().is_some_and(|n| {
                n >= prop["minimum"].as_u64().unwrap() && n <= prop["maximum"].as_u64().unwrap()
            }),
            Some("boolean") => v.is_boolean(),
            _ => false,
        };
        ensure!(
            valid
                && prop["enum"]
                    .as_array()
                    .is_none_or(|options| options.contains(v)),
            "Invalid {k}"
        );
    }
    Ok(())
}

// A cancelled import may leave a blocking mesher in flight. Give it an
// exclusive directory so a retry cannot observe the previous conversion.
struct Converted(PathBuf);
impl Drop for Converted {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
async fn run(home: &Path, project: &Path, op: &str, mut a: Value) -> Result<Value> {
    validate(op, &a)?;
    ensure!(
        !crate::copy::on() || op == "library",
        "Blender is disabled on copied logs"
    );
    if op == "library" {
        return Ok(library());
    }
    ensure!(project.is_dir(), "Choose a project first");
    let root = project.canonicalize()?;
    let base = home.join("blender");
    let dir = base
        .join("scenes")
        .join(format!(
            "{:x}",
            Sha256::digest(root.as_os_str().as_encoded_bytes())
        ))
        .join(scene_name(&a)?);
    let slot = session(&dir).await;
    let mut state = slot.lock().await;
    let selection = runtime::selection(&base);
    if state
        .as_mut()
        .is_some_and(|w| w.selection != selection || w.child.try_wait().ok().flatten().is_some())
    {
        *state = None;
    }
    if state.is_none() {
        *state = Some(Worker::start(&base, &dir, selection).await?)
    }
    let mut output = None;
    let mut _converted = None;
    if matches!(op, "import" | "render" | "open") {
        let source = path(&root, &a, op)?;
        let ext = source
            .extension()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "step" | "stp" | "wrl") {
            let staged = Converted(stepglb::stage(
                &dir.join("model").to_string_lossy(),
                "import",
            )?);
            a["path"] = json!(staged.0.join("model.glb"));
            a["native_mm_z"] = json!(true);
            let home = home.to_owned();
            _converted = Some(
                tokio::task::spawn_blocking(move || -> Result<Converted> {
                    convert(&home, &source, &staged.0.join("model.glb"))?;
                    Ok(staged)
                })
                .await??,
            );
        } else if op == "render" {
            a["path"] = json!(dir.join(format!("image.{ext}")));
            output = Some(source);
        } else {
            a["path"] = json!(source);
        }
    }
    a["op"] = json!(if matches!(op, "status" | "open") {
        "inspect"
    } else {
        op
    });
    // Moving it out means cancellation, protocol errors and timeouts all drop and kill the worker.
    let mut worker = state.take().unwrap();
    let limit = Duration::from_secs(if op == "render" { 900 } else { 120 });
    let late = "Blender timeout. Retry from checkpoint.";
    let mut reply = timeout(limit, worker.exchange(&a)).await.context(late)?;
    if reply.is_err() && worker.gpu_denoise {
        // Out of graphics memory in the denoiser can break the GPU for the whole process.
        // Draw the checkpoint again in a fresh one that denoises on the CPU.
        let selection = worker.selection.clone();
        let _ = worker.child.kill().await;
        drop(worker);
        worker = Worker::start(&base, &dir, selection).await?;
        a["gpu_denoise"] = json!(false);
        reply = timeout(limit, worker.exchange(&a)).await.context(late)?;
    }
    let mut value = reply?;
    if let Some(message) = value["error"].as_str() {
        worker.last = Instant::now();
        *state = Some(worker);
        bail!("{message}")
    }
    // Commit only after parsing the complete reply, before letting the next request in.
    // A killed worker can leave a staged save, but never publish it.
    if !matches!(op, "status" | "inspect" | "open") {
        fs::rename(dir.join("scene.blend.next.blend"), dir.join("scene.blend"))?;
    }
    worker.last = Instant::now();
    let exe = worker.exe.clone();
    *state = Some(worker);
    if op == "status" {
        value.as_object_mut().unwrap().remove("objects");
        value["path"] = json!(exe);
    }
    if let Some(dst) = output {
        publish(Path::new(a["path"].as_str().unwrap()), &dst)?;
        value["bytes"] = json!(dst.metadata()?.len());
        value["path"] = json!(dst);
    }
    if op == "open" {
        let dst = Path::new(a["path"].as_str().unwrap());
        publish(&dir.join("scene.blend"), dst)?;
        let mut gui = tokio_cmd(Kind::Shell, exe)
            .arg("--disable-autoexec")
            .arg(dst)
            .spawn()?;
        tokio::spawn(async move {
            let _ = gui.wait().await;
        });
        return Ok(json!({"copy":dst}));
    }
    Ok(value)
}
fn publish(src: &Path, dst: &Path) -> Result<()> {
    let mut input = fs::File::open(src)?;
    let mut out = fs::File::create_new(dst)?;
    if let Err(e) = std::io::copy(&mut input, &mut out) {
        drop(out);
        let _ = fs::remove_file(dst);
        return Err(e.into());
    }
    Ok(())
}
pub async fn call(
    hub: &Arc<crate::hub::Hub>,
    project: &str,
    name: &str,
    args: &Value,
) -> (bool, Value) {
    let args = if args.is_null() {
        json!({})
    } else {
        args.clone()
    };
    let op = name.strip_prefix("blender_").unwrap_or("");
    let result = if op == "runtime" {
        match validate(op, &args) {
            Ok(()) => runtime::monitored(hub, &args).await,
            Err(e) => Err(e),
        }
    } else {
        run(&hub.cfg.home, Path::new(project), op, args).await
    };
    match result {
        Ok(v) => (true, v),
        Err(e) => (false, json!({"error":format!("{e:#}")})),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schemas_reject_internal_fields_and_limits() {
        for a in [
            json!({"path":"out.png","width":0}),
            json!({"path":"out.png","samples":5000}),
            json!({"path":"out.png","op":"exec"}),
            json!({"path":"out.png","stage":"bad"}),
        ] {
            assert!(validate("render", &a).is_err());
        }
        assert!(validate("import", &json!({"path":"part.stl","native_mm_z":true})).is_err());
        assert!(validate("material", &json!({"target":"*","material":"pa12_black"})).is_ok());
        for scene in ["", "/", "..", "a.b", "../b", "a\\b"] {
            assert!(scene_name(&json!({"scene":scene})).is_err())
        }
    }
    #[test]
    fn output_paths_and_copy_cannot_overwrite() {
        let temp = crate::plat::tmp::dir("scene-path");
        let root = temp.path().canonicalize().unwrap();
        let nested = path(&root, &json!({"path":"extra/renders/view.png"}), "render").unwrap();
        assert!(nested.parent().unwrap().is_dir());
        assert!(path(
            &root,
            &json!({"path":"invalid/../../outside/view.png"}),
            "render"
        )
        .is_err());
        assert!(!root.join("invalid").exists());
        let png = path(&root, &json!({"path":"test.png"}), "render").unwrap();
        assert!(path(&root, &json!({"path":"../x.jpg"}), "render").is_err());
        assert!(path(&root, &json!({"path":"a.py"}), "render").is_err());
        assert!(path(&root, &json!({"path":"a.png"}), "open").is_err());
        fs::write(&png, b"original").unwrap();
        assert!(publish(&png, &png).is_err());
        assert_eq!(fs::read(&png).unwrap(), b"original");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.parent().unwrap(), root.join("escape")).unwrap();
            assert!(path(&root, &json!({"path":"escape/test.png"}), "render").is_err());
            assert!(path(&root, &json!({"path":"escape/new/sub/test.png"}), "render").is_err());
        }
    }
    #[test]
    fn gpu_denoises_only_where_running_out_of_memory_is_seen() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/agents/blender");
        let Some(py) = ["python3", "/usr/bin/python3"].into_iter().find(|p| {
            std::process::Command::new(p)
                .arg("-V")
                .output()
                .is_ok_and(|o| o.status.success())
        }) else {
            eprintln!("skipped: no python3");
            return;
        };
        let out = std::process::Command::new(py)
            .arg("-I")
            .arg(dir.join("bridge_test.py"))
            .arg(dir.join("bridge.py"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).replace('\r', "");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let want = [
            "gpu told gpu/gpu OPTIX kept",
            "cpu cpu/cpu CPU kept",
            "old-blender gpu/cpu OPTIX kept",
            "one-tile told gpu/gpu OPTIX kept",
            "tiled gpu/cpu OPTIX kept",
            "failed-once told gpu/gpu error",
            "repeated gpu/cpu OPTIX kept",
            "repeated-gpu-out-of-memory gpu/cpu cpu/cpu CPU kept",
            "repeated-all-fail gpu/cpu cpu/cpu error",
        ];
        assert_eq!(said.lines().collect::<Vec<_>>(), want);
    }
    /// A stand-in Blender: `first` is what the first worker does once told to draw.
    #[cfg(unix)]
    async fn rendered(first: &str) -> (Result<Value>, String) {
        let temp = crate::plat::tmp::dir("blender-retry");
        let home = temp.path().join("home");
        let project = temp.path().join("project");
        fs::create_dir_all(&project).unwrap();
        let exe = runtime::binary(&home.join("blender").join(runtime::VERSION));
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        let log = temp.path().join("log");
        let script = format!(
            r#"#!/bin/sh
[ "$1" = --version ] && echo "Blender 4.5.10" && exit
read -r a
case "$a" in *'"gpu_denoise":false'*) cpu=1;; *) cpu=0;; esac
echo "cpu=$cpu" >> '{log}'
if [ $cpu = 0 ]; then {first}; fi
echo drawn > image.png
echo saved > scene.blend.next.blend
echo 'BP_RESULT {{"ok":{{}}}}'
read -r a
"#,
            log = log.display()
        );
        crate::plat::tmp::exe(&exe, script);
        fs::write(home.join("blender/selection"), "managed").unwrap();
        let out = run(&home, &project, "render", json!({"path":"a.png"})).await;
        (out, fs::read_to_string(log).unwrap())
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn a_failed_gpu_denoise_is_drawn_again_in_a_fresh_worker() {
        let failed = r#"echo 'BP_RESULT {"error":"illegal memory access"}'; exit 1"#;
        for first in [failed, "kill -9 $$"] {
            let (out, log) = rendered(&format!("echo BP_GPU_DENOISE; {first}")).await;
            assert!(out.unwrap()["bytes"].as_u64().unwrap() > 0);
            assert_eq!(log, "cpu=0\ncpu=1\n");
        }
        // Any other failure is reported at once, as is one that was not the denoiser's.
        let (out, log) = rendered(failed).await;
        assert!(out
            .unwrap_err()
            .to_string()
            .contains("illegal memory access"));
        assert_eq!(log, "cpu=0\n");
    }
    #[cfg(unix)]
    #[test]
    fn lease_drop_releases_flock_even_with_duplicate_fd() {
        let temp = crate::plat::tmp::dir("blender-lease");
        let path = temp.path().join("lease");
        let f = fs::File::create(&path).unwrap();
        f.try_lock().unwrap();
        // Simulate a concurrent fork() before execve() holding a duplicate fd to the open file description.
        let dup = f.try_clone().unwrap();
        let lease = Lease(f);
        drop(lease);
        let next = fs::File::create(&path).unwrap();
        next.try_lock().expect("LOCK_UN on Lease drop must release flock even while dup fd is open");
        let _ = next.unlock();
        drop(dup);
    }
}
