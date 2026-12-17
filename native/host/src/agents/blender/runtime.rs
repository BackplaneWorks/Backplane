//! Optional process dependency. Selection is home-wide, independent of project files.
use crate::proc::{tokio_cmd, Kind};
use anyhow::{bail, ensure, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{process::Command, time::timeout};

const VERSION: &str = "4.5.10";
// blender-4.5.10.sha256 from release/Blender4.5, pinned independently of the transport.
fn archive() -> Result<(&'static str, &'static str)> {
    Ok(match (env::consts::OS, env::consts::ARCH) {
        ("linux", "x86_64") => (
            "linux-x64.tar.xz",
            "198a4248b38899af661aa9241cebd746394eaddbfafbeb53152440de80b118f7",
        ),
        ("macos", "aarch64") => (
            "macos-arm64.dmg",
            "cf3076fd531e74713f858830b558e71ffae7b26f104608c5c2cb2fc123535f16",
        ),
        ("macos", "x86_64") => (
            "macos-x64.dmg",
            "255cc3f2cfeeedd51f365b3bb68b8641d56001ab02ddb73b76ddeb41a9dd4dde",
        ),
        ("windows", "x86_64") => (
            "windows-x64.zip",
            "ef6d846b8015f47ade6df3f9322ce17419080a5d922fa562b6c966064fe30dce",
        ),
        ("windows", "aarch64") => (
            "windows-arm64.zip",
            "893f57312c1bfad9949acfafa46fbc84786bf3842189a7d6e5d20a5aa9e6680c",
        ),
        _ => bail!("No managed archive for this platform. Install Blender 4.5+ on PATH."),
    })
}
fn binary(root: &Path) -> PathBuf {
    root.join(if cfg!(windows) {
        "blender.exe"
    } else if cfg!(target_os = "macos") {
        "Blender.app/Contents/MacOS/Blender"
    } else {
        "blender"
    })
}
fn candidates() -> Vec<PathBuf> {
    let mut paths = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .map(|p| {
            p.join(if cfg!(windows) {
                "blender.exe"
            } else {
                "blender"
            })
        })
        .collect::<Vec<_>>();
    if cfg!(windows) {
        if let Some(root) = env::var_os("ProgramFiles") {
            let mut more: Vec<_> = fs::read_dir(PathBuf::from(root).join("Blender Foundation"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|d| binary(&d.path()))
                .collect();
            more.sort();
            paths.extend(more.into_iter().rev());
        }
    } else {
        paths.extend(
            [
                "/snap/bin/blender",
                "/Applications/Blender.app/Contents/MacOS/Blender",
            ]
            .map(PathBuf::from),
        );
    }
    paths
}
async fn output(c: &mut Command, secs: u64) -> Result<String> {
    let out = timeout(Duration::from_secs(secs), c.kill_on_drop(true).output()).await??;
    ensure!(
        out.status.success(),
        "Blender helper failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}
async fn probe(p: &Path) -> Result<String> {
    let s = output(tokio_cmd(Kind::Shell, p).arg("--version"), 12).await?;
    let version = s
        .lines()
        .find_map(|s| s.strip_prefix("Blender "))
        .unwrap_or("");
    let mut n = version.split('.').map(|s| s.parse::<u32>().unwrap_or(0));
    ensure!(
        (n.next(), n.next()) >= (Some(4), Some(5)),
        "Need Blender 4.5+, found {version}"
    );
    Ok(version.to_owned())
}
pub(super) async fn resolve(root: &Path, selection: &str) -> Result<(PathBuf, String)> {
    if selection != "managed" {
        for path in candidates().into_iter().filter(|p| p.is_file()) {
            if let Ok(version) = probe(&path).await {
                return Ok((path, version));
            }
        }
    }
    let p = binary(&root.join(VERSION));
    if selection != "system" && p.is_file() {
        return Ok((p.clone(), probe(&p).await?));
    }
    bail!("Blender 4.5+ unavailable for {selection}. Use blender_runtime install with consent or select auto.")
}
async fn extract(file: &Path, to: &Path) -> Result<()> {
    fs::create_dir(to)?;
    if cfg!(target_os = "macos") {
        let mount = to.with_extension("mount");
        output(
            tokio_cmd(Kind::Local, "/usr/bin/hdiutil")
                .args(["attach", "-readonly", "-nobrowse", "-mountpoint"])
                .arg(&mount)
                .arg(file),
            120,
        )
        .await?;
        let copied = output(
            tokio_cmd(Kind::Local, "/usr/bin/ditto")
                .arg(mount.join("Blender.app"))
                .arg(to.join("Blender.app")),
            300,
        )
        .await;
        output(
            tokio_cmd(Kind::Local, "/usr/bin/hdiutil")
                .arg("detach")
                .arg(mount),
            60,
        )
        .await?;
        copied?;
    } else {
        output(
            tokio_cmd(Kind::Local, "tar")
                .arg("-xf")
                .arg(file)
                .arg("-C")
                .arg(to)
                .arg("--strip-components=1"),
            300,
        )
        .await?;
    }
    Ok(())
}
fn verify(file: &Path, digest: &str) -> Result<()> {
    let mut hash = Sha256::new();
    std::io::copy(&mut fs::File::open(file)?, &mut hash)?;
    ensure!(
        format!("{:x}", hash.finalize()) == digest,
        "Blender archive SHA-256 mismatch"
    );
    Ok(())
}
async fn install(root: &Path) -> Result<()> {
    let dst = root.join(VERSION);
    if dst.exists() {
        probe(&binary(&dst)).await?;
        return Ok(());
    }
    let (suffix, digest) = archive()?;
    let file = root.join(format!("blender-{VERSION}-{suffix}"));
    let stage = root.join("extracting");
    let mut failure = String::new();
    for host in [
        "download.blender.org",
        "mirrors.dotsrc.org/blender",
        "ftp.halifax.rwth-aachen.de/blender",
    ] {
        let url = format!("https://{host}/release/Blender4.5/blender-{VERSION}-{suffix}");
        if let Err(e) = output(
            tokio_cmd(Kind::Net, "curl")
                .args([
                    "-q",
                    "-fsSL",
                    "--proto",
                    "=https",
                    "--connect-timeout",
                    "15",
                    "--max-time",
                    "900",
                    "-o",
                ])
                .arg(&file)
                .arg(url),
            910,
        )
        .await
        {
            failure = e.to_string();
            continue;
        }
        failure.clear();
        break;
    }
    ensure!(failure.is_empty(), "{failure}");
    let copy = file.clone();
    tokio::task::spawn_blocking(move || verify(&copy, digest)).await??;
    if stage.exists() {
        fs::remove_dir_all(&stage)?
    }
    extract(&file, &stage).await?;
    ensure!(
        probe(&binary(&stage)).await?.starts_with(VERSION),
        "Unexpected Blender version"
    );
    fs::rename(stage, dst)?;
    fs::remove_file(file)?;
    Ok(())
}
pub(super) fn selection(root: &Path) -> String {
    fs::read_to_string(root.join("selection")).unwrap_or_else(|_| "auto".into())
}
pub(crate) async fn control(home: &Path, a: &Value) -> Result<Value> {
    let root = home.join("blender");
    let action = a["action"].as_str().unwrap_or("status");
    let mut guard = None;
    if action != "status" {
        fs::create_dir_all(&root)?;
        let lock = fs::File::create(root.join("install.lock"))?;
        lock.try_lock()
            .map_err(|_| anyhow::anyhow!("Blender installation or selection in progress"))?;
        guard = Some(lock);
        match action {
            "install" => {
                ensure!(a["consent"] == true, "Confirm the Blender download first");
                install(&root).await?
            }
            "select" => {
                let mode = a["runtime"].as_str().unwrap_or("");
                ensure!(
                    matches!(mode, "system" | "managed" | "auto"),
                    "Choose system, managed or auto"
                );
                if mode != "auto" {
                    resolve(&root, mode).await?;
                }
                fs::write(root.join("selection.new"), mode)?;
                fs::rename(root.join("selection.new"), root.join("selection"))?;
            }
            _ => bail!("Unknown runtime action"),
        }
    }
    drop(guard);
    let mode = selection(&root);
    let bytes = archive()
        .ok()
        .and_then(|(suffix, _)| {
            root.join(format!("blender-{VERSION}-{suffix}"))
                .metadata()
                .ok()
        })
        .map(|m| m.len());
    let mut v = json!({"selection":mode,"lts":VERSION,"managed":binary(&root.join(VERSION)).is_file(),"download_bytes":bytes,"extracting":root.join("extracting").exists()});
    match resolve(&root, &mode).await {
        Ok((path, version)) => {
            v["path"] = json!(path);
            v["version"] = json!(version);
        }
        Err(e) => v["unavailable"] = json!(e.to_string()),
    }
    Ok(v)
}
#[test]
fn rejects_bad_digest() {
    assert!(verify(Path::new(file!()), "0000").is_err());
    if let Ok((_, hash)) = archive() {
        assert_eq!(hash.len(), 64)
    }
}

use crate::{
    api::{Caller, Fut, RpcHandler},
    hub::Hub,
};
use std::sync::Arc;

async fn notify(hub: &Arc<Hub>, v: &Value) {
    if hub.set_info("blender.runtime", &v.to_string()).await {
        hub.bump_views();
    }
}
pub(crate) async fn request(hub: &Arc<Hub>, p: &Value) -> Result<Value> {
    ensure!(!crate::copy::on(), "Blender is disabled on copied logs");
    if p["action"] == "install" {
        ensure!(p["consent"] == true, "Confirm the Blender download first");
        let h = hub.clone();
        let args = p.clone();
        tokio::spawn(async move {
            let installation = control(&h.cfg.home, &args);
            tokio::pin!(installation);
            let base = h.cfg.home.join("blender");
            let mut tick = tokio::time::interval(Duration::from_secs(2));
            loop {
                tokio::select! {
                    r=&mut installation=>{
                        notify(&h,&r.unwrap_or_else(|e|json!({"error":e.to_string()}))).await;
                        return
                    }
                    _=tick.tick()=>{
                        let done=archive().ok().and_then(|(suffix,_)|base.join(format!("blender-{VERSION}-{suffix}")).metadata().ok()).map_or(0,|m|m.len());
                        notify(&h,&json!({"running":true,"download_bytes":done,"extracting":base.join("extracting").exists()})).await;
                    }
                }
            }
        });
        return Ok(json!({"running":true}));
    }
    let v = control(&hub.cfg.home, p).await;
    match &v {
        Ok(status) => notify(hub, status).await,
        Err(e) => notify(hub, &json!({"error":e.to_string()})).await,
    }
    v
}
pub(crate) struct Rpc;
impl RpcHandler for Rpc {
    fn methods(&self) -> &'static [&'static str] {
        &["blender.runtime"]
    }
    fn call<'a>(
        &'a self,
        hub: &'a Arc<Hub>,
        _: &'a Caller,
        id: &'a Value,
        _: &'a str,
        p: &'a Value,
    ) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            vec![match request(hub, p).await {
                Ok(status) => json!({"t":"reply","id":id,"ok":true,"runtime":status}),
                Err(e) => json!({"t":"reply","id":id,"ok":false,"error":e.to_string()}),
            }]
        })
    }
}

#[tokio::test]
#[ignore = "downloads pinned LTS into a temporary home"]
async fn managed_install() {
    let home = crate::plat::tmp::dir("blender-managed");
    let status = control(home.path(), &json!({"action":"install","consent":true}))
        .await
        .unwrap();
    assert_eq!(status["managed"], true);
    let selected = control(home.path(), &json!({"action":"select","runtime":"managed"}))
        .await
        .unwrap();
    assert_eq!(
        selected["version"]
            .as_str()
            .unwrap()
            .split_whitespace()
            .next(),
        Some(VERSION)
    );
    let worker = super::run(home.path(), home.path(), "status", json!({}))
        .await
        .unwrap();
    eprintln!("managed {worker}");
    assert!(worker["version"].as_str().unwrap().starts_with(VERSION));
}
