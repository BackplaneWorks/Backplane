//! Compile source designs away from the async viewer loop. Generated files stay in the host cache.
use std::{path::{Path, PathBuf}, time::Duration};
use sha2::{Digest, Sha256};

pub fn is_source(path: &str) -> bool {
    path.ends_with(".tsx") || Path::new(path).file_name().is_some_and(|name| name == "circuit.json")
}

pub async fn artifact(home: &Path, root: &str, source: &str, revision: &str, kind: u32, configured: &str) -> Result<PathBuf, String> {
    let format = match kind { 0 => "kicad_pcb", 1 => "kicad_sch", 2..=4 => "glb", _ => return Err("Unsupported circuit view".into()) };
    let source = tokio::fs::canonicalize(source).await.map_err(|e| e.to_string())?;
    let root = tokio::fs::canonicalize(root).await.map_err(|e| e.to_string())?;
    if !source.starts_with(&root) { return Err("Circuit source is outside the project".into()) }
    let local = root.join("node_modules/.bin/tsci");
    let cli = if !configured.is_empty() { PathBuf::from(configured) } else if local.is_file() { local } else { PathBuf::from("tsci") };
    let mut digest = Sha256::new();
    for field in [source.as_os_str().as_encoded_bytes(), revision.as_bytes(), cli.as_os_str().as_encoded_bytes()] {
        digest.update(field.len().to_le_bytes());
        digest.update(field);
    }
    let dir = home.join("cache/tscircuit").join(format!("{:x}", digest.finalize()));
    tokio::fs::create_dir_all(&dir).await.map_err(|e| e.to_string())?;
    let artifact = dir.join(format!("design.{format}"));
    if artifact.is_file() { return Ok(artifact) }
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let output = dir.join(format!("building-{}-{next}.{format}", std::process::id()));
    let mut cmd = crate::proc::tokio_cmd(crate::proc::Kind::Shell, cli);
    cmd.current_dir(&root).arg("export").arg(&source)
        .args(["--disable-parts-engine", "--format", format, "--output"]).arg(&output)
        .stdin(std::process::Stdio::null()).kill_on_drop(true);
    let result = tokio::time::timeout(Duration::from_secs(120), cmd.output()).await
        .map_err(|_| "tscircuit compilation exceeded two minutes".to_string())?
        .map_err(|e| format!("Cannot start tsci ({e}). Install with npm install tscircuit in the project."))?;
    if !result.status.success() {
        let error = String::from_utf8_lossy(&result.stderr);
        let message = error.lines().rev().find(|s| !s.trim().is_empty()).unwrap_or("Compilation failed");
        return Err(format!("{}: {message}", source.file_name().unwrap_or_default().to_string_lossy()))
    }
    tokio::fs::rename(output, &artifact).await.map_err(|e| e.to_string())?;
    Ok(artifact)
}
