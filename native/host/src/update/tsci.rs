//! A private tsci fallback. The app signs the hub containing the lockfile.
//! Never run a project package manager or change a user's global install.
use super::{bundles, svc};
use crate::{
    files::kicad::project,
    hub::Hub,
    proc::{self, Kind},
    solidcraft::runtime,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha512};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const VERSION: &str = "0.0.3362";
const PACKAGE: &str = include_str!("tsci/package.json");
const LOCK: &str = include_str!("tsci/bun.lock");
const BUN: &str = "1.4.4";
const SCRIPT: &str = "node_modules/tscircuit/cli.mjs";
const REGISTRY: &str = "https://registry.npmjs.org";
const INFO: &str = "tscircuit.install";

// @oven assets, SHA-512 over the compressed npm tarballs. Baseline x64
// supports CPUs without AVX2. Each version owns its interpreter too.
fn asset(os: &str, arch: &str) -> Option<(&'static str, &'static str)> {
    Some(match (os, arch) {
        ("linux", "x86_64") => ("linux-x64-baseline","FBU6T21NT+i+rESbi0Z8A8G5xN51c+WZ0v6pIjI6szSzOlqVNv64nf7FPnwNIyxKD1M7Wg5cEobLC/QbzCeLtA=="),
        ("linux", "aarch64") => ("linux-aarch64","ZTVtpf9zmHSBVPX1sBwe5agGb/rN34yPGg/Hby8e2Ax2uCUA2URZKlZH7qLntK7qaFJCMXh9v0GWNYN2zINz1w=="),
        ("macos", "x86_64") => ("darwin-x64","oKGcxLsvh4oHjAo28nPm8c/xN0o/OmGyj1IHYc94vprkWsW2hNg2keEZt5f40cI5Hvu4jDlSRTR0UNpv1UIAxw=="),
        ("macos", "aarch64") => ("darwin-aarch64","zW/hxwc8sJAILGwB5eTC4i48ouGXf0V4lrxmEOk3JIE6JkYVW1TZh1E2pIempqsezgW1sckTIIDudFON8bJ2Mw=="),
        ("windows", "x86_64") => ("windows-x64-baseline","c+169V+ole29sk5GpFuh6Q4uNwRDqu9tXZAVUYIsdfGZeiJeduQ030BkxHi3PmNpj7w/ec2+oO2okRFVFC9i1g=="),
        _ => return None,
    })
}

fn parent(home: &Path) -> PathBuf {
    runtime::parent(home).with_file_name("tscircuit")
}

pub fn bun(dir: &Path) -> PathBuf {
    dir.join(if cfg!(windows) {
        "package/bin/bun.exe"
    } else {
        "package/bin/bun"
    })
}

pub fn script(dir: &Path) -> PathBuf {
    dir.join(SCRIPT)
}

/// Resolution takes one immutable path for the whole job (including both
/// exports and the cache key). An update only affects subsequent jobs.
pub fn find(home: &Path) -> Option<PathBuf> {
    let base = parent(home);
    let versions = fs::read_dir(&base)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|v| v == VERSION || runtime::version_older(v, VERSION))
        .collect();
    runtime::newest_first(versions)
        .into_iter()
        .map(|v| base.join(v))
        .find(|dir| bun(dir).is_file() && script(dir).is_file() && dir.join("bun.lock").is_file())
}

fn verify(file: &Path, expected: &str) -> Result<(), String> {
    let mut digest = Sha512::new();
    let mut f = fs::File::open(file).map_err(|e| e.to_string())?;
    std::io::copy(&mut f, &mut digest).map_err(|e| e.to_string())?;
    if STANDARD.encode(digest.finalize()) != expected {
        return Err("Bun download failed its SHA-512 check".into());
    }
    Ok(())
}

async fn say(hub: &Hub, note: &str) {
    hub.set_info(INFO, &format!("tscircuit {VERSION} · {note}"))
        .await;
    hub.bump_views();
}

struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Only the parent lock holder touches .stage, including recovery from
/// an interrupted install. The package cache is private to this attempt.
fn stage(parent: &Path) -> Result<Stage, String> {
    let dir = parent.join(".stage");
    if dir.try_exists().map_err(|e| e.to_string())? {
        fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    fs::create_dir(&dir).map_err(|e| e.to_string())?;
    Ok(Stage(dir))
}

fn publish(dir: &Path, dest: &Path) -> Result<(), String> {
    if dest.symlink_metadata().is_ok() {
        return Err("The destination already exists. Keeping it unchanged".into());
    }
    if !bun(dir).is_file()
        || !script(dir).is_file()
        || fs::read_to_string(dir.join("bun.lock")).ok().as_deref() != Some(LOCK)
    {
        return Err("Incomplete tscircuit installation or changed lockfile".into());
    }
    fs::rename(dir, dest).map_err(|e| e.to_string())
}

async fn install(hub: &Hub, platform: &str, checksum: &'static str) -> Result<(), String> {
    let base = parent(&hub.cfg.home);
    let _lock = bundles::lock(&base)?;
    let dest = base.join(VERSION);
    if dest.symlink_metadata().is_ok() {
        return Err("The destination already exists. Keeping it unchanged".into());
    }
    say(hub, "Downloading and verifying Bun").await;
    let url = format!("{REGISTRY}/@oven/bun-{platform}/-/bun-{platform}-{BUN}.tgz");
    let stage = tokio::task::spawn_blocking(move || {
        let s = stage(&base)?;
        let archive = s.0.join("bun.tgz");
        let tool = s.0.join("tool");
        fs::create_dir(&tool).map_err(|e| e.to_string())?;
        svc::curl_for_feed(&url, REGISTRY, &archive, 128 << 20)?;
        verify(&archive, checksum)?;
        svc::tar(&archive, &tool)?;
        fs::write(tool.join("package.json"), PACKAGE).map_err(|e| e.to_string())?;
        fs::write(tool.join("bun.lock"), LOCK).map_err(|e| e.to_string())?;
        Ok::<_, String>(s)
    })
    .await
    .map_err(|e| e.to_string())??;
    let dir = stage.0.join("tool");
    say(hub, "Installing and verifying locked packages").await;
    let run = |kind| {
        let mut cmd = proc::tokio_cmd(kind, bun(&dir));
        cmd.current_dir(&dir)
            .kill_on_drop(true)
            .stdin(std::process::Stdio::null())
            .env_remove("BUN_OPTIONS")
            .env_remove("BUN_INSTALL_SKIP_VERIFY");
        cmd
    };
    let out = tokio::time::timeout(
        Duration::from_secs(900),
        run(Kind::Net)
            .args([
                "install",
                "--frozen-lockfile",
                "--ignore-scripts",
                "--registry",
                REGISTRY,
                "--cache-dir",
            ])
            .arg(stage.0.join("cache"))
            .output(),
    )
    .await
    .map_err(|_| "Package download timed out")?
    .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "Package verification or install failed ({})",
            out.status
        ));
    }
    say(hub, "Testing the compiler").await;
    let probe = tokio::time::timeout(
        Duration::from_secs(30),
        run(Kind::Local)
            .args(["--no-install", SCRIPT, "--version"])
            .output(),
    )
    .await
    .map_err(|_| "Compiler startup timed out")?
    .map_err(|e| e.to_string())?;
    if !probe.status.success() || String::from_utf8_lossy(&probe.stdout).trim() != VERSION {
        return Err("Compiler failed its version check".into());
    }
    tokio::task::spawn_blocking(move || {
        let result = publish(&dir, &dest);
        drop(stage);
        result
    })
    .await
    .map_err(|e| e.to_string())?
}

pub async fn refresh(hub: &Arc<Hub>, first_use: bool) {
    // Several panes can request their first export together. Share the
    // install, including a short cooldown after a network failure.
    static INSTALL: tokio::sync::Mutex<Option<(PathBuf, std::time::Instant)>> =
        tokio::sync::Mutex::const_new(None);
    let Some((platform, checksum)) = asset(std::env::consts::OS, std::env::consts::ARCH) else {
        return;
    };
    let mut failure = INSTALL.lock().await;
    if failure
        .as_ref()
        .is_some_and(|(home, at)| *home == hub.cfg.home && at.elapsed() < Duration::from_secs(60))
    {
        return;
    }
    let have = find(&hub.cfg.home);
    if have.as_ref().is_some_and(|dir| dir.ends_with(VERSION)) {
        return;
    }
    if have.is_none()
        && !first_use
        && hub.setting("eda.backend").await.as_deref() != Some("tscircuit")
    {
        return;
    }
    if !hub
        .setting("tscircuit.path")
        .await
        .unwrap_or_default()
        .is_empty()
        || project::cli_path(Path::new(""), "").is_some()
    {
        return;
    }
    match install(hub, platform, checksum).await {
        Ok(()) => {
            *failure = None;
            hub.set_info(INFO, "").await;
            hub.bump_views();
        }
        Err(why) => {
            *failure = Some((hub.cfg.home.clone(), std::time::Instant::now()));
            say(hub, &format!("Update failed. {why}")).await;
        }
    }
}

pub async fn prepare(hub: &Arc<Hub>, root: &str) -> String {
    let configured = hub.setting("tscircuit.path").await.unwrap_or_default();
    if configured.is_empty()
        && project::cli_path(Path::new(root), "").is_none()
        && find(&hub.cfg.home).is_none()
        && bundles::enabled(hub).await
    {
        // A client closing the first view must not cancel the install for
        // other viewers or release the lock while a blocking task still runs.
        let h = hub.clone();
        let _ = tokio::spawn(async move { refresh(&h, true).await }).await;
    }
    configured
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tool(dir: &Path, body: &str) {
        for path in [bun(dir), script(dir)] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        }
        fs::write(dir.join("bun.lock"), LOCK).unwrap();
    }

    #[test]
    fn release_pins_cover_all_platforms_and_every_package() {
        for (os, arch) in [
            ("linux", "x86_64"),
            ("linux", "aarch64"),
            ("macos", "aarch64"),
            ("macos", "x86_64"),
            ("windows", "x86_64"),
        ] {
            let (_, checksum) = asset(os, arch).unwrap();
            assert_eq!(STANDARD.decode(checksum).unwrap().len(), 64);
        }
        assert!(asset("windows", "arm").is_none());
        let package: serde_json::Value = serde_json::from_str(PACKAGE).unwrap();
        assert_eq!(package["dependencies"]["tscircuit"], VERSION);
        let mut count = 0;
        for line in LOCK.lines().filter(|l| l.contains("\": [\"")) {
            let integrity = line
                .rsplit_once("\"sha512-")
                .expect("all downloads must be pinned")
                .1
                .split('"')
                .next()
                .unwrap();
            assert_eq!(STANDARD.decode(integrity).unwrap().len(), 64);
            count += 1;
        }
        assert!(count > 100);
        assert!(LOCK.contains(&format!("\"tscircuit@{VERSION}\"")));
    }

    #[test]
    fn corrupt_download_or_incomplete_stage_keeps_last_good_version() {
        let h = crate::plat::tmp::dir("tsci-stage");
        let base = parent(&h);
        let old = base.join("0.0.99");
        tool(&old, "previous");
        let dest = base.join(VERSION);
        let s = stage(&base).unwrap();
        let archive = s.0.join("archive");
        fs::write(&archive, b"test").unwrap();
        let checksum = STANDARD.encode(Sha512::digest(b"test"));
        verify(&archive, &checksum).unwrap();
        fs::write(&archive, b"corrupted").unwrap();
        assert!(verify(&archive, &checksum).is_err());
        let dir = s.0.join("tool");
        tool(&dir, "new");
        fs::write(dir.join("bun.lock"), "changed").unwrap();
        assert!(publish(&dir, &dest).is_err());
        assert_eq!(find(&h), Some(old.clone()));
        assert!(!dest.exists());
        drop(s);
        assert!(!base.join(".stage").exists());
        assert_eq!(fs::read_to_string(bun(&old)).unwrap(), "previous");
    }

    #[test]
    fn publishing_selects_the_new_version_only_for_subsequent_jobs() {
        let h = crate::plat::tmp::dir("tsci-active");
        let base = parent(&h);
        for v in ["0.0.9", "0.0.10", "999.0.0", ".stage"] {
            tool(&base.join(v), v);
        }
        let active = find(&h).unwrap();
        assert_eq!(active, base.join("0.0.10"));
        let s = stage(&base).unwrap();
        let dir = s.0.join("tool");
        tool(&dir, "updated");
        let dest = base.join(VERSION);
        publish(&dir, &dest).unwrap();
        assert_eq!(find(&h), Some(dest.clone()));
        assert_eq!(fs::read_to_string(bun(&active)).unwrap(), "0.0.10");
        assert_eq!(fs::read_to_string(script(&active)).unwrap(), "0.0.10");
        tool(&dir, "replacement");
        assert!(publish(&dir, &dest).is_err());
        assert_eq!(fs::read_to_string(script(&dest)).unwrap(), "updated");
    }

    #[tokio::test]
    #[ignore = "downloads the actual release packages from npm"]
    async fn real_managed_export() {
        use crate::{files::kicad::tscircuit, hub::Cfg, presenter::Canned};
        let home = crate::plat::tmp::dir("tsci-real");
        let project = crate::plat::tmp::dir("tsci-board");
        let hub = Hub::start(
            Cfg {
                home: home.to_path_buf(),
                version: "1.0.0".into(),
                commit: "test".into(),
                listen: "x".into(),
                os: std::env::consts::OS.into(),
                arch: std::env::consts::ARCH.into(),
            },
            Arc::new(Canned {
                reply: serde_json::json!({}),
            }),
        )
        .await
        .unwrap();
        let (platform, checksum) = asset(std::env::consts::OS, std::env::consts::ARCH).unwrap();
        install(&hub, platform, checksum).await.unwrap();
        assert_eq!(find(&home), Some(parent(&home).join(VERSION)));
        let source = project.join("board.circuit.tsx");
        fs::write(&source, r#"export default () => <board width="20mm" height="10mm"><resistor name="R1" resistance="1k" footprint="0402"/></board>"#).unwrap();
        let out = tscircuit::artifact(
            &home,
            project.to_str().unwrap(),
            source.to_str().unwrap(),
            "rev",
            0,
            "",
        )
        .await
        .unwrap();
        assert!(fs::read_to_string(out).unwrap().contains("kicad_pcb"));
        assert!(!project.join("node_modules").exists());
    }
}
