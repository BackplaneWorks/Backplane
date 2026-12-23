//! Compile source designs away from the async viewer loop. Generated files stay in the host cache.
use std::{path::{Path, PathBuf}, time::Duration};
use sha2::{Digest, Sha256};

pub fn is_source(path: &str) -> bool {
    path.ends_with(".tsx") || Path::new(path).file_name().is_some_and(|name| name == "circuit.json")
}

pub async fn project_revision(root: &str) -> Result<String, String> {
    let root = PathBuf::from(root);
    tokio::task::spawn_blocking(move || super::tscircuit_inputs::revision(&root))
        .await.map_err(|error| error.to_string())
}

pub async fn artifact(home: &Path, root: &str, source: &str, revision: &str, kind: u32, configured: &str) -> Result<PathBuf, String> {
    let format = match kind { 0 => "kicad_pcb", 1 => "kicad_sch", 2..=4 => "glb", _ => return Err("Unsupported circuit view".into()) };
    artifact_for(home, root, source, revision, format, configured).await
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Cli {
    Direct(PathBuf),
    Managed(PathBuf),
    BunX(PathBuf),
    Bunx(PathBuf),
}

impl Cli {
    fn path(&self) -> &Path {
        match self {
            Cli::Managed(p) | Cli::Direct(p) | Cli::BunX(p) | Cli::Bunx(p) => p,
        }
    }
}

fn resolve_cli_with(
    found_cli: Option<PathBuf>,
    configured: &str,
    found_bun: Option<PathBuf>,
    found_bunx: Option<PathBuf>,
) -> Result<Cli, String> {
    if let Some(path) = found_cli {
        return Ok(Cli::Direct(path));
    }
    if !configured.is_empty() {
        return Err("Configured tsci executable was not found. Check Settings → Editors.".into());
    }
    // Prefer `bun x --no-install tscircuit` over `bunx`: works identically on all OSes and avoids
    // Windows `.cmd`/`.ps1` shim issues when `bun.exe` is installed without `bunx.exe`.
    if let Some(bun) = found_bun {
        return Ok(Cli::BunX(bun));
    }
    if let Some(bunx) = found_bunx {
        return Ok(Cli::Bunx(bunx));
    }
    Ok(Cli::Bunx(PathBuf::from("bunx")))
}

async fn canonicalize_clean(path: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(path);
    tokio::task::spawn_blocking(move || crate::plat::fs::canonicalize(&p))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

async fn rename_atomic(from: PathBuf, to: PathBuf) -> Result<(), String> {
    tokio::task::spawn_blocking(move || crate::plat::fs::rename(&from, &to))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

fn strip_root_prefix(location: &str, root: &Path) -> String {
    let loc_norm = location.replace('\\', "/");
    let root_norm = root.to_string_lossy().replace('\\', "/");
    let root_trimmed = root_norm.trim_end_matches('/');
    let stripped = if cfg!(windows) {
        if loc_norm.len() >= root_trimmed.len()
            && loc_norm[..root_trimmed.len()].eq_ignore_ascii_case(root_trimmed)
        {
            &loc_norm[root_trimmed.len()..]
        } else {
            &loc_norm
        }
    } else {
        loc_norm.strip_prefix(root_trimmed).unwrap_or(&loc_norm)
    };
    stripped.trim_start_matches(['/', '\\']).to_string()
}

pub async fn artifact_for(home: &Path, root: &str, source: &str, revision: &str, format: &str, configured: &str) -> Result<PathBuf, String> {
    let name = match format {
        "circuit-json" => "design.circuit.json",
        "schematic-svg" => "schematic.svg",
        "pcb-svg" => "pcb.svg",
        "gerbers" => "fabrication.zip",
        "glb" => "design.glb",
        "kicad_pcb" => "design.kicad_pcb",
        "kicad_sch" => "design.kicad_sch",
        "kicad_zip" => "kicad.zip",
        _ => return Err("Unsupported tscircuit export format".into()),
    };
    if !is_source(source) && !source.ends_with(".circuit.json") { return Err("Expected a TSX entry or Circuit JSON file".into()) }
    // Use plat::fs::canonicalize so Windows paths do not carry a `\\?\` verbatim UNC prefix that
    // breaks cmd.exe `.cmd` shims, Bun/Node relative module resolution, and error path stripping.
    let source = canonicalize_clean(source).await?;
    let root = canonicalize_clean(root).await?;
    if !source.starts_with(&root) { return Err("Circuit source is outside the project".into()) }
    let direct = super::project::cli_path(&root, configured);
    let managed = if direct.is_none() && configured.is_empty() { crate::update::tsci::find(home) } else { None };
    let cli = match managed {
        Some(dir) => Cli::Managed(dir),
        None => resolve_cli_with(direct, configured, super::project::bun_path(), super::project::bunx_path())?,
    };
    let mut digest = Sha256::new();
    for field in [source.as_os_str().as_encoded_bytes(), revision.as_bytes(), cli.path().as_os_str().as_encoded_bytes()] {
        digest.update(field.len().to_le_bytes());
        digest.update(field);
    }
    let dir = home.join("cache/tscircuit").join(format!("{:x}", digest.finalize()));
    tokio::fs::create_dir_all(&dir).await.map_err(|e| e.to_string())?;
    let artifact = dir.join(name);
    if artifact.is_file() { return Ok(artifact) }
    // Several clients may open the board, schematic and 3D together. Publish one complete
    // Circuit JSON snapshot, then derive each view from exactly that compilation.
    type Locks = std::collections::HashMap<PathBuf, std::sync::Weak<tokio::sync::Mutex<()>>>;
    static LOCKS: std::sync::OnceLock<std::sync::Mutex<Locks>> = std::sync::OnceLock::new();
    let lock = {
        let mut locks = LOCKS.get_or_init(Default::default).lock().unwrap();
        locks.retain(|_, lock| lock.strong_count() > 0);
        let entry = locks.entry(dir.clone()).or_default();
        entry.upgrade().unwrap_or_else(|| { let lock = std::sync::Arc::new(tokio::sync::Mutex::new(())); *entry = std::sync::Arc::downgrade(&lock); lock })
    };
    let _guard = lock.lock().await;
    if artifact.is_file() { return Ok(artifact) }
    let stage = super::vrender::StageDir::new(&dir)?;
    let snapshot = dir.join("design.circuit.json");
    if !snapshot.is_file() {
        let temporary = stage.0.join("input.circuit.json");
        if source.extension().is_some_and(|ext| ext == "json") {
            tokio::fs::copy(&source, &temporary).await.map_err(|e| e.to_string())?;
        } else {
            export(&cli, &root, &source, "json", &temporary).await?;
        }
        rename_atomic(temporary, snapshot.clone()).await?;
    }
    if format == "circuit-json" { return Ok(snapshot) }
    let output = stage.0.join(name);
    export(&cli, &root, &snapshot, format, &output).await?;
    rename_atomic(output, artifact.clone()).await?;
    Ok(artifact)
}

/// Read the compiler's own check records from the snapshot used for this export.
pub async fn checks(artifact: &Path) -> Result<serde_json::Value, String> {
    let path = artifact.with_file_name("design.circuit.json");
    tokio::task::spawn_blocking(move || {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let records: Vec<serde_json::Value> = serde_json::from_reader(std::io::BufReader::new(file)).map_err(|e| e.to_string())?;
        let mut errors = Vec::new();
        let mut warnings = Vec::new();
        for record in records {
            let kind = record["type"].as_str().unwrap_or("");
            if kind.ends_with("_error") { errors.push(record); }
            else if kind.ends_with("_warning") { warnings.push(record); }
        }
        Ok(serde_json::json!({"errors":errors,"warnings":warnings}))
    }).await.map_err(|e| e.to_string())?
}

async fn export(cli: &Cli, root: &Path, source: &Path, format: &str, output: &Path) -> Result<(), String> {
    let exe = match cli {
        Cli::Managed(dir) => crate::update::tsci::bun(dir),
        _ => cli.path().to_path_buf(),
    };
    let mut cmd = crate::proc::tokio_cmd(crate::proc::Kind::Shell, exe);
    match cli {
        Cli::Managed(dir) => {
            cmd.env("NODE_PATH", dir.join("node_modules"))
                .arg("--no-install").arg(crate::update::tsci::script(dir));
        }
        Cli::Direct(_) => {}
        Cli::BunX(_) => { cmd.args(["x", "--no-install", "tscircuit"]); }
        Cli::Bunx(_) => { cmd.args(["--no-install", "tscircuit"]); }
    }
    cmd.current_dir(root).arg("export").arg(source)
        .args(["--disable-parts-engine", "--format", format, "--output"]).arg(output)
        .stdin(std::process::Stdio::null()).kill_on_drop(true);
    let result = tokio::time::timeout(Duration::from_secs(120), cmd.output()).await
        .map_err(|_| "tscircuit compilation exceeded two minutes".to_string())?
        .map_err(|e| format!("Cannot start tsci ({e}). Install with npm install tscircuit in the project."))?;
    if !result.status.success() {
        let error = String::from_utf8_lossy(&result.stderr);
        let stdout = String::from_utf8_lossy(&result.stdout);
        // Some CLI releases discard the location carried by Bun's parser. Reparse only the
        // failing entry (without bundling imports) so the viewer can identify the edit.
        if (error.contains("Syntax Error") || stdout.contains("Syntax Error"))
            && source.extension().is_some_and(|ext| ext == "tsx")
        {
            let bun = match cli {
                Cli::Managed(dir) => crate::update::tsci::bun(dir),
                _ => super::project::bun_path().unwrap_or_else(|| PathBuf::from("bun")),
            };
            let mut parser = crate::proc::tokio_cmd(crate::proc::Kind::Shell, bun);
            parser.arg("build").arg(source).args(["--no-bundle", "--target", "bun", "--outdir"])
                .arg(output.parent().unwrap_or(root)).kill_on_drop(true);
            if let Ok(Ok(detail)) = tokio::time::timeout(Duration::from_secs(5), parser.output()).await {
                let detail = String::from_utf8_lossy(&detail.stderr);
                if let Some(location) = detail.lines().find_map(|l| l.trim().strip_prefix("at ")) {
                    let relative = strip_root_prefix(location, root);
                    let excerpt = detail.lines().find(|l| l.contains(" | ")).unwrap_or("");
                    let column = relative.rsplit(':').next().and_then(|v| v.parse::<usize>().ok()).unwrap_or(1);
                    let gutter = excerpt.find(" | ").map_or(0, |i| i + 3);
                    let offset = gutter + column.saturating_sub(1).min(excerpt.chars().count());
                    return Err(format!("{relative}: Syntax error\n{excerpt}\n{}^", " ".repeat(offset)))
                }
            }
        }
        let message = error.lines().rev().find(|s| !s.trim().is_empty())
            .or_else(|| stdout.lines().rev().find(|s| !s.trim().is_empty()))
            .unwrap_or("Compilation failed");
        return Err(format!("{}: {message}", source.file_name().unwrap_or_default().to_string_lossy()))
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn export_refuses_an_entry_outside_the_project() {
        let parent = crate::plat::tmp::dir("circuit-boundary");
        let root = parent.join("project");
        std::fs::create_dir(&root).unwrap();
        let outside = parent.join("other.tsx");
        std::fs::write(&outside, "").unwrap();
        let error = artifact(&parent, root.to_str().unwrap(), outside.to_str().unwrap(), "rev", 0, "").await.unwrap_err();
        assert!(error.contains("outside the project"));
    }

}
