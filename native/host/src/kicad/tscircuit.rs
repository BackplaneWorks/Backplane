//! Compile source designs away from the async viewer loop. Generated files stay in the host cache.
use std::{path::{Path, PathBuf}, time::Duration};
use sha2::{Digest, Sha256};

pub fn is_source(path: &str) -> bool {
    path.ends_with(".tsx") || Path::new(path).file_name().is_some_and(|name| name == "circuit.json")
}

pub async fn artifact(home: &Path, root: &str, source: &str, revision: &str, kind: u32, configured: &str) -> Result<PathBuf, String> {
    let format = match kind { 0 => "kicad_pcb", 1 => "kicad_sch", 2..=4 => "glb", _ => return Err("Unsupported circuit view".into()) };
    artifact_for(home, root, source, revision, format, configured).await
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
    let artifact = dir.join(name);
    if artifact.is_file() { return Ok(artifact) }
    // Several clients may open the board, schematic and 3D together. Publish one complete
    // Circuit JSON snapshot, then derive each view from exactly that compilation.
    static COMPILE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = COMPILE.lock().await;
    if artifact.is_file() { return Ok(artifact) }
    let stage = super::vrender::StageDir::new(&dir)?;
    let snapshot = dir.join("design.circuit.json");
    if !snapshot.is_file() {
        let temporary = stage.0.join("input.circuit.json");
        if source.extension().is_some_and(|ext| ext == "json") {
            tokio::fs::copy(&source, &temporary).await.map_err(|e| e.to_string())?;
        } else {
            export(&cli, &root, &source, "circuit-json", &temporary).await?;
        }
        tokio::fs::rename(&temporary, &snapshot).await.map_err(|e| e.to_string())?;
    }
    if format == "circuit-json" { return Ok(snapshot) }
    let output = stage.0.join(name);
    export(&cli, &root, &snapshot, format, &output).await?;
    tokio::fs::rename(output, &artifact).await.map_err(|e| e.to_string())?;
    Ok(artifact)
}

async fn export(cli: &Path, root: &Path, source: &Path, format: &str, output: &Path) -> Result<(), String> {
    let mut cmd = crate::proc::tokio_cmd(crate::proc::Kind::Shell, cli);
    cmd.current_dir(root).arg("export").arg(source)
        .args(["--disable-parts-engine", "--format", format, "--output"]).arg(output)
        .stdin(std::process::Stdio::null()).kill_on_drop(true);
    let result = tokio::time::timeout(Duration::from_secs(120), cmd.output()).await
        .map_err(|_| "tscircuit compilation exceeded two minutes".to_string())?
        .map_err(|e| format!("Cannot start tsci ({e}). Install with npm install tscircuit in the project."))?;
    if !result.status.success() {
        let error = String::from_utf8_lossy(&result.stderr);
        // Some CLI releases discard the location carried by Bun's parser. Reparse only the
        // failing entry (without bundling imports) so the viewer can identify the edit.
        if error.contains("Syntax Error") && source.extension().is_some_and(|ext| ext == "tsx") {
            let mut parser = crate::proc::tokio_cmd(crate::proc::Kind::Shell, "bun");
            parser.arg("build").arg(source).args(["--no-bundle", "--target", "bun", "--outdir"])
                .arg(output.parent().unwrap_or(root)).kill_on_drop(true);
            if let Ok(Ok(detail)) = tokio::time::timeout(Duration::from_secs(5), parser.output()).await {
                let detail = String::from_utf8_lossy(&detail.stderr);
                if let Some(location) = detail.lines().find_map(|l| l.trim().strip_prefix("at ")) {
                    let relative = location.strip_prefix(&*root.to_string_lossy()).unwrap_or(location).trim_start_matches(['/', '\\']);
                    let excerpt = detail.lines().find(|l| l.contains(" | ")).unwrap_or("");
                    return Err(format!("{relative}: Syntax error\n{excerpt}"))
                }
            }
        }
        let message = error.lines().rev().find(|s| !s.trim().is_empty()).unwrap_or("Compilation failed");
        return Err(format!("{}: {message}", source.file_name().unwrap_or_default().to_string_lossy()))
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires an installed tscircuit compiler in TSCI_TEST_CLI"]
    async fn real_tsx_and_json_render_as_native_plots() {
        let cli = std::env::var("TSCI_TEST_CLI").expect("path to tsci");
        let project = crate::plat::tmp::dir("tscircuit-project");
        let cache = crate::plat::tmp::dir("tscircuit-cache");
        let source = project.join("test.circuit.tsx");
        std::fs::write(&source, r#"export default () => <board width="20mm" height="10mm"><resistor name="R1" resistance="1k" footprint="0402"/></board>"#).unwrap();
        let root = project.to_str().unwrap();
        for kind in [0, 1, 2] {
            let output = artifact(&cache, root, source.to_str().unwrap(), "first", kind, &cli).await.unwrap();
            if kind == 2 {
                assert!(std::fs::read(output).unwrap().starts_with(b"glTF"));
            } else {
                match super::super::plotread::read_in(kind, output.to_str().unwrap(), None) {
                    super::super::plotgen::Read::Plot(p, _) => assert!(!p.cs.is_empty()),
                    _ => panic!("compiled file did not produce a plot"),
                }
                let json = project.join("circuit.json");
                std::fs::copy(output.with_file_name("design.circuit.json"), &json).unwrap();
                assert!(artifact(&cache, root, json.to_str().unwrap(), "json", kind, &cli).await.unwrap().is_file());
            }
        }
    }
}
