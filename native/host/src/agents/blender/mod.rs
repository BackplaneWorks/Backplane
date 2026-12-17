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
        "Replace all slots on matching mesh names (glob). Inspect first.",
        json!({"target":{"type":"string"},"material":material}),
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

struct Worker {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
    exe: PathBuf,
    selection: String,
    last: Instant,
    _lease: fs::File,
}
impl Worker {
    async fn start(root: &Path, dir: &Path, selection: String) -> Result<Self> {
        let (exe, _) = runtime::resolve(root, &selection).await?;
        fs::create_dir_all(dir)?;
        let lease = fs::File::create(dir.join("lease"))?;
        lease
            .try_lock()
            .map_err(|_| anyhow!("Scene busy in another hub"))?;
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
            _lease: lease,
        })
    }
    async fn exchange(&mut self, a: &Value) -> Result<Value> {
        let line = format!("{a}\n");
        self.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(line.as_bytes())
            .await?;
        while let Some(line) = self.lines.next_line().await? {
            if let Some(data) = line.strip_prefix("BP_RESULT ") {
                let mut response: Value = serde_json::from_str(data)?;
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
            p.parent()
                .context("No parent")?
                .canonicalize()?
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

async fn run(home: &Path, project: &Path, op: &str, mut a: Value) -> Result<Value> {
    validate(op, &a)?;
    ensure!(
        !crate::copy::on() || op == "library",
        "Blender is disabled on copied logs"
    );
    if op == "runtime" {
        return runtime::control(home, &a).await;
    }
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
    if matches!(op, "import" | "render" | "open") {
        let source = path(&root, &a, op)?;
        let ext = source
            .extension()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "step" | "stp" | "wrl") {
            let dst = dir.join("model.glb");
            a["path"] = json!(dst);
            a["native_mm_z"] = json!(true);
            let home = home.to_owned();
            tokio::task::spawn_blocking(move || convert(&home, &source, &dst)).await??;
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
    let mut value = timeout(
        Duration::from_secs(if op == "render" { 900 } else { 120 }),
        worker.exchange(&a),
    )
    .await
    .context("Blender timeout. Retry from checkpoint.")??;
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
pub async fn call(home: &Path, project: &str, name: &str, args: &Value) -> (bool, Value) {
    let args = if args.is_null() {
        json!({})
    } else {
        args.clone()
    };
    match run(
        home,
        Path::new(project),
        name.strip_prefix("blender_").unwrap_or(""),
        args,
    )
    .await
    {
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
        }
    }
    #[tokio::test]
    async fn scene_lock_is_per_scene() {
        let dir = crate::plat::tmp::dir("scene-lease");
        let lock = session(dir.path()).await;
        let _held = lock.lock().await;
        assert!(session(dir.path()).await.try_lock().is_err());
        assert!(session(&dir.path().join("other")).await.try_lock().is_ok());
    }
    #[tokio::test]
    async fn runtime_consent_and_selection() {
        let home = crate::plat::tmp::dir("blender-control");
        for args in [
            json!({"action":"install"}),
            json!({"action":"select","runtime":"managed"}),
            json!({"action":"select","runtime":"bad"}),
        ] {
            assert!(runtime::control(home.path(), &args).await.is_err());
        }
        assert_eq!(runtime::selection(&home.path().join("blender")), "auto");
    }
}
