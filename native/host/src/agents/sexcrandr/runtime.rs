//! Companion binary, compiled asset, and scene-prep Python resolution for SexyRendr (`sexcrandr`).
use crate::proc::{tokio_cmd, Kind};
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    time::timeout,
};

#[derive(Clone, Debug)]
pub struct Installation {
    pub bin: PathBuf,
    pub assets: PathBuf,
    pub prep_cli: Option<PathBuf>,
    pub is_wgpu: bool,
}

fn exe_name() -> &'static str {
    if cfg!(windows) {
        "backplane-sexcrandr.exe"
    } else {
        "backplane-sexcrandr"
    }
}

fn dev_exe_name() -> &'static str {
    if cfg!(windows) {
        "sexcrandr.exe"
    } else {
        "sexcrandr"
    }
}

/// Find the companion `backplane-sexcrandr` binary beside the hub, in `<home>`, or via env override.
pub fn find_binary(home: &Path) -> Option<PathBuf> {
    if let Ok(p) = env::var("BACKPLANE_SEXCRANDR") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let mut cands = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join(exe_name()));
            cands.push(dir.join(dev_exe_name()));
        }
    }
    cands.push(home.join("sexcrandr").join(exe_name()));
    cands.push(home.join("sexcrandr").join(dev_exe_name()));
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            cands.push(dir.join(exe_name()));
        }
    }
    cands.into_iter().find(|p| p.is_file())
}

fn is_wgpu_assets(dir: &Path) -> bool {
    dir.join("shaders").join("pathtrace.wgsl").is_file()
}

fn is_valid_assets(dir: &Path) -> bool {
    is_wgpu_assets(dir) || dir.join("board.filamat").is_file()
}

/// Find the SexyRendr assets folder (`shaders/pathtrace.wgsl` for wgpu-native, or `board.filamat` for legacy Filament).
pub fn find_assets(bin: &Path, home: &Path) -> Option<PathBuf> {
    if let Ok(p) = env::var("SEXCRANDR_ASSETS_DIR") {
        let p = PathBuf::from(p);
        if is_valid_assets(&p) {
            return Some(p);
        }
    }
    let mut cands = Vec::new();
    if let Some(dir) = bin.parent() {
        cands.push(dir.join("sexcrandr-assets"));
        cands.push(dir.join("assets"));
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join("sexcrandr-assets"));
            cands.push(dir.join("assets"));
        }
    }
    cands.push(home.join("sexcrandr").join("assets"));
    cands.into_iter().find(|d| is_valid_assets(d))
}

/// Find the standalone `cli.py` scene-preparation helper shipped beside the hub or in `deploy/sexcrandr`.
pub fn find_prep_cli(home: &Path) -> Option<PathBuf> {
    if let Ok(p) = env::var("BACKPLANE_SEXCRANDR_PREP") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let mut cands = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            cands.push(dir.join("sexcrandr-py").join("cli.py"));
            cands.push(dir.join("deploy").join("sexcrandr").join("cli.py"));
        }
    }
    cands.push(home.join("sexcrandr").join("py").join("cli.py"));
    if let Ok(cwd) = env::current_dir() {
        cands.push(cwd.join("deploy").join("sexcrandr").join("cli.py"));
    }
    cands.into_iter().find(|p| p.is_file())
}

pub fn probe(home: &Path) -> Option<Installation> {
    let bin = find_binary(home)?;
    let assets = find_assets(&bin, home)?;
    let prep_cli = find_prep_cli(home);
    let is_wgpu = is_wgpu_assets(&assets);
    Some(Installation {
        bin,
        assets,
        prep_cli,
        is_wgpu,
    })
}

/// Find a Python interpreter (or `uv run`) capable of running scene preparation (`numpy`, `PIL`, `fitz`).
fn python_candidates(home: &Path) -> Vec<(PathBuf, Vec<String>)> {
    let mut out = Vec::new();
    if let Ok(py) = env::var("BACKPLANE_SEXCRANDR_PYTHON") {
        let p = PathBuf::from(py);
        if p.is_file() {
            out.push((p, vec![]));
        }
    }
    let venv_rel: &[&str] = if cfg!(windows) {
        &["sexcrandr-venv", "Scripts", "python.exe"]
    } else {
        &["sexcrandr-venv", "bin", "python"]
    };
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let mut p = dir.to_path_buf();
            for seg in venv_rel {
                p.push(seg);
            }
            if p.is_file() {
                out.push((p, vec![]));
            }
        }
    }
    {
        let mut p = home.join("sexcrandr");
        for seg in venv_rel {
            p.push(seg);
        }
        if p.is_file() {
            out.push((p, vec![]));
        }
    }
    if let Some(path_var) = env::var_os("PATH") {
        for name in if cfg!(windows) {
            &["python.exe", "python3.exe"][..]
        } else {
            &["python3", "python"][..]
        } {
            for dir in env::split_paths(&path_var) {
                let p = dir.join(name);
                if p.is_file() {
                    out.push((p, vec![]));
                    break;
                }
            }
        }
        let uv_name = if cfg!(windows) { "uv.exe" } else { "uv" };
        for dir in env::split_paths(&path_var) {
            let p = dir.join(uv_name);
            if p.is_file() {
                out.push((
                    p,
                    vec![
                        "run".into(),
                        "--no-project".into(),
                        "--with".into(),
                        "numpy".into(),
                        "--with".into(),
                        "pillow".into(),
                        "--with".into(),
                        "pymupdf".into(),
                        "python".into(),
                    ],
                ));
                break;
            }
        }
    }
    out
}

async fn resolve_python(home: &Path) -> Result<(PathBuf, Vec<String>)> {
    let mut last_err = String::new();
    for (exe, prefix) in python_candidates(home) {
        let mut cmd = tokio_cmd(Kind::Shell, &exe);
        cmd.args(&prefix)
            .args(["-c", "import numpy, PIL, fitz"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Ok(Ok(out)) = timeout(Duration::from_secs(30), cmd.output()).await {
            if out.status.success() {
                return Ok((exe, prefix));
            }
            last_err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        }
    }
    bail!(
        "No Python with numpy, pillow, and pymupdf found for SexyRendr scene preparation (set BACKPLANE_SEXCRANDR_PYTHON or install uv). {}",
        last_err
    )
}

/// Parse a `SEXCRANDR_STAGE:<step>/<total>:<message>` line emitted by `prepare.py`.
pub fn parse_stage_line(line: &str) -> Option<(u32, u32, String)> {
    let rest = line.trim().strip_prefix("SEXCRANDR_STAGE:")?;
    let (frac, msg) = rest.split_once(':')?;
    let (step_s, total_s) = frac.split_once('/')?;
    let step = step_s.trim().parse::<u32>().ok()?;
    let total = total_s.trim().parse::<u32>().ok()?.max(1);
    Some((step, total, msg.trim().to_string()))
}

/// Run the cached scene synthesizer (`cli.py prepare`) and return its JSON manifest summary,
/// streaming optional stage progress updates from stderr.
pub async fn prepare_scene_with_progress<F>(
    home: &Path,
    prep_cli: &Path,
    pcb: &Path,
    kicad_cli: &str,
    force: bool,
    mut on_stage: F,
) -> Result<Value>
where
    F: FnMut(u32, u32, String) + Send,
{
    let (py, prefix) = resolve_python(home).await?;
    let mut cmd = tokio_cmd(Kind::Shell, &py);
    cmd.args(&prefix)
        .arg(prep_cli)
        .arg("prepare")
        .arg("--pcb")
        .arg(pcb);
    if !kicad_cli.is_empty() {
        cmd.arg("--kicad-cli").arg(kicad_cli);
    }
    if force {
        cmd.arg("--force");
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .context("Failed to start SexyRendr scene preparation")?;
    let mut stdout_pipe = child.stdout.take().context("Missing stdout pipe")?;
    let stderr_pipe = child.stderr.take().context("Missing stderr pipe")?;

    let stdout_task = tokio::spawn(async move {
        let mut buf = String::new();
        let _ = stdout_pipe.read_to_string(&mut buf).await;
        buf
    });

    let mut stderr_lines = BufReader::new(stderr_pipe).lines();
    let mut stderr_all = String::new();
    let status = timeout(Duration::from_secs(300), async {
        while let Ok(Some(line)) = stderr_lines.next_line().await {
            if let Some((step, total, msg)) = parse_stage_line(&line) {
                on_stage(step, total, msg);
            } else {
                if !stderr_all.is_empty() {
                    stderr_all.push('\n');
                }
                stderr_all.push_str(&line);
            }
        }
        child.wait().await
    })
    .await
    .context("SexyRendr scene preparation timed out after 300s")??;

    let stdout = stdout_task.await.unwrap_or_default();
    ensure!(
        status.success(),
        "SexyRendr scene preparation failed ({}): {}",
        status,
        stderr_all.trim()
    );
    let line = stdout
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .with_context(|| format!("SexyRendr scene prep emitted no JSON summary: {stdout}"))?;
    serde_json::from_str(line).context("Invalid JSON from SexyRendr scene preparation")
}

/// Run the cached scene synthesizer (`cli.py prepare`) and return its JSON manifest summary.
pub async fn prepare_scene(
    home: &Path,
    prep_cli: &Path,
    pcb: &Path,
    kicad_cli: &str,
    force: bool,
) -> Result<Value> {
    prepare_scene_with_progress(home, prep_cli, pcb, kicad_cli, force, |_, _, _| {}).await
}

/// Apply the optional bottom-left Backplane watermark to a rendered PNG.
pub async fn apply_watermark(
    home: &Path,
    prep_cli: &Path,
    png: &Path,
    scene_json: &Path,
    board_name: &str,
    renderer: &str,
    shot: &str,
) -> Result<()> {
    let (py, prefix) = resolve_python(home).await?;
    let mut cmd = tokio_cmd(Kind::Shell, &py);
    cmd.args(&prefix)
        .arg(prep_cli)
        .arg("watermark")
        .arg("--png")
        .arg(png)
        .arg("--scene")
        .arg(scene_json)
        .arg("--board")
        .arg(board_name)
        .arg("--renderer")
        .arg(renderer)
        .arg("--shot")
        .arg(shot)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let out = timeout(Duration::from_secs(30), cmd.output())
        .await
        .context("SexyRendr watermark timed out")??;
    ensure!(
        out.status.success(),
        "SexyRendr watermark failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(())
}

/// Detect a cached `scene.json` already prepared next to `pcb` (for instant zero-prep opening when valid).
pub fn latest_cached_scene(pcb: &Path) -> Option<PathBuf> {
    let parent = pcb.parent()?;
    let cache = parent.join(".kicad-mcp").join("sexcrandr");
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in fs::read_dir(cache).ok()?.flatten() {
        let sj = entry.path().join("scene.json");
        if let Ok(meta) = fs::metadata(&sj) {
            if let Ok(mtime) = meta.modified() {
                if best.as_ref().is_none_or(|(t, _)| mtime > *t) {
                    best = Some((mtime, sj));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}
