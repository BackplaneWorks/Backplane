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
    async fn export_checks_keep_compiler_details() {
        let root = crate::plat::tmp::dir("circuit-checks");
        std::fs::write(root.join("design.circuit.json"), r#"[{"type":"pcb_board"},{"type":"pcb_trace_error","message":"unrouted"},{"type":"source_warning","source_component_id":"r1"}]"#).unwrap();
        let result = checks(&root.join("fabrication.zip")).await.unwrap();
        assert_eq!(result["errors"][0]["message"], "unrouted");
        assert_eq!(result["warnings"][0]["source_component_id"], "r1");
        assert_eq!(result["errors"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn accepts_tsx_and_circuit_json() {
        assert!(is_source("src/index.tsx"));
        assert!(is_source("design/circuit.json"));
        assert!(!is_source("package.json"));
        assert!(!is_source("board.kicad_pcb"));
    }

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

    #[test]
    fn strip_root_prefix_handles_mixed_separators() {
        assert_eq!(strip_root_prefix("/tmp/proj/src/board.tsx:12:4", Path::new("/tmp/proj")), "src/board.tsx:12:4");
        assert_eq!(strip_root_prefix(r"C:\proj\src\board.tsx:12:4", Path::new(r"C:\proj")), "src/board.tsx:12:4");
        assert_eq!(strip_root_prefix("C:/proj/src/board.tsx:12:4", Path::new(r"C:\proj")), "src/board.tsx:12:4");
    }

    #[test]
    fn resolve_cli_prefers_direct_then_bun_x_then_bunx() {
        assert_eq!(
            resolve_cli_with(Some(PathBuf::from("/p/tsci")), "", Some(PathBuf::from("/p/bun")), Some(PathBuf::from("/p/bunx"))),
            Ok(Cli::Direct(PathBuf::from("/p/tsci")))
        );
        assert_eq!(
            resolve_cli_with(None, "", Some(PathBuf::from("/p/bun")), Some(PathBuf::from("/p/bunx"))),
            Ok(Cli::BunX(PathBuf::from("/p/bun")))
        );
        assert_eq!(
            resolve_cli_with(None, "", None, Some(PathBuf::from("/p/bunx"))),
            Ok(Cli::Bunx(PathBuf::from("/p/bunx")))
        );
        assert!(resolve_cli_with(None, "/missing/tsci", Some(PathBuf::from("/p/bun")), None).is_err());
    }

    #[tokio::test]
    async fn canonicalize_clean_strips_windows_verbatim_prefix() {
        let dir = crate::plat::tmp::dir("circuit-canon");
        let file = dir.join("board.circuit.tsx");
        std::fs::write(&file, "").unwrap();
        let got = canonicalize_clean(file.to_str().unwrap()).await.unwrap();
        let s = got.to_string_lossy();
        assert!(!s.starts_with(r"\\?\"), "canonical path must not keep Windows verbatim prefix: {s}");
    }

    #[tokio::test]
    #[ignore = "requires an installed tscircuit compiler in TSCI_TEST_CLI"]
    async fn real_tsx_and_json_render_as_native_plots() {
        let cli = std::env::var("TSCI_TEST_CLI").expect("path to tsci");
        let project = crate::plat::tmp::dir("tscircuit-project");
        let cache = crate::plat::tmp::dir("tscircuit-cache");
        let source = project.join("test.circuit.tsx");
        std::fs::write(&source, r#"export default () => <board width="20mm" height="10mm"><resistor name="R1" resistance="1k" footprint="0402"/></board>"#).unwrap();
        let root = project.to_str().unwrap();
        let module = project.join("passive.ts");
        std::fs::write(&module, "export const value = '1k'").unwrap();
        std::fs::write(&source, r#"import {value} from "./passive"; export default () => <board width="20mm" height="10mm"><resistor name="R1" resistance={value} footprint="0402"/></board>"#).unwrap();
        for (value, expected) in [("1k",1000.), ("20k",20000.)] {
            std::fs::write(&module, format!("export const value = '{value}'")).unwrap();
            let rev = super::super::tscircuit_inputs::revision(&project);
            let json_path = artifact_for(&cache, root, source.to_str().unwrap(), &rev, "circuit-json", &cli).await.unwrap();
            let circuit: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(json_path).unwrap()).unwrap();
            assert!(circuit.iter().any(|part| part["resistance"].as_f64() == Some(expected)));
            assert_eq!(super::super::tscircuit_inputs::revision(&project), rev, "a compile must not invalidate its own inputs");
        }
        for kind in [0, 1, 2] {
            let output = artifact(&cache, root, source.to_str().unwrap(), "first", kind, &cli).await.unwrap();
            if kind == 2 {
                let bytes = std::fs::read(&output).unwrap();
                assert!(bytes.starts_with(b"glTF"));
                let tris = super::super::glb::tris(&bytes).expect("glb::tris parses tsci GLB");
                assert!(!tris.is_empty(), "tsci GLB should contain renderable triangles");
                let solid = super::super::solid::of(&tris).expect("solid::of encodes tsci GLB");
                assert!(solid.n > 0);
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
