//! Self-hosted SolidCraft Web (`solidcraft-web` WASM): pinned release fetch/verify, streaming HTTP serving,
//! pre-seeded embedded preferences, OPFS/VFS file bridge, and guarded save-back to the project folder.
use super::runtime;
use crate::{
    api::{Caller, Fut, HttpReply, RpcHandler},
    auth::Req,
    files::{fm, kicad::install as ki, ops},
    hub::Hub,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Pinned `solidcraft-web` release asset from `tangency-labs/solidcraft` v0.80.0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebPin {
    pub version: &'static str,
    pub asset: &'static str,
    pub root: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

pub const WEB_PIN: WebPin = WebPin {
    version: runtime::VERSION,
    asset: "solidcraft-web-0.80.0.zip",
    root: "solidcraft-web-0.80.0",
    sha256: "9bd8fc9ad4ae25ae430c7a0963d482872bd76d6ef725406c2aa81fb12a5ba731",
    size: 126_395_997,
};

/// Unpacked bundle cap (the 0.80.0 bundle unpacks well under 768 MiB).
pub const WEB_UNZIP_CAP: u64 = 768 << 20;

/// Where managed web bundles live: `<home>/solidcraft/web` (or `<BACKPLANE_PREFIX>\solidcraft\web`, falling back to `%LOCALAPPDATA%\Backplane\solidcraft\web`, on Windows).
pub fn web_parent(home: &Path) -> PathBuf {
    runtime::parent(home).join("web")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebBundle {
    pub dir: PathBuf,
    pub version: String,
    pub source: &'static str,
    pub js: String,
    pub wasm: String,
    pub css: String,
    pub worker: String,
}

/// Discovers the optional Form CAD compute worker loader under `workers/<64-hex>/`.
pub fn discover_worker(dir: &Path) -> String {
    let workers_dir = dir.join("workers");
    let Ok(entries) = std::fs::read_dir(&workers_dir) else {
        return String::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.len() != 64 || !name.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            continue;
        }
        let sub = entry.path();
        let complete = [
            "solidcraft-compute-worker_loader.js",
            "solidcraft-compute-worker.js",
            "solidcraft-compute-worker_bg.wasm",
        ]
        .iter()
        .all(|f| std::fs::symlink_metadata(sub.join(f)).is_ok_and(|m| m.file_type().is_file() && m.len() > 0));
        if complete {
            found.push(format!("workers/{name}/solidcraft-compute-worker_loader.js"));
        }
    }
    found.sort();
    if found.len() == 1 {
        found.into_iter().next().unwrap_or_default()
    } else {
        String::new()
    }
}

/// Discovers the hashed entry JS, WASM, and optional loading CSS inside an unpacked `solidcraft-web` folder.
pub fn discover_assets(dir: &Path) -> Option<(String, String, String)> {
    if !dir.join("index.html").is_file() {
        return None;
    }
    let mut js = Vec::new();
    let mut wasm = Vec::new();
    let mut css = Vec::new();
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_file() {
            continue;
        }
        let Ok(md) = entry.metadata() else { continue };
        if md.len() == 0 {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("solidcraft-web-") && name.ends_with(".js") {
            js.push(name);
        } else if name.starts_with("solidcraft-web-") && name.ends_with("_bg.wasm") {
            wasm.push(name);
        } else if name.starts_with("loading-") && name.ends_with(".css") {
            css.push(name);
        }
    }
    js.sort();
    wasm.sort();
    css.sort();
    if js.len() != 1 || wasm.len() != 1 {
        return None;
    }
    Some((
        js.into_iter().next()?,
        wasm.into_iter().next()?,
        css.into_iter().next().unwrap_or_default(),
    ))
}

fn serving() -> &'static Mutex<HashMap<PathBuf, WebBundle>> {
    static SERVING: OnceLock<Mutex<HashMap<PathBuf, WebBundle>>> = OnceLock::new();
    SERVING.get_or_init(Default::default)
}
fn serving_bundle(home: &Path) -> Option<WebBundle> {
    let mut serving = serving().lock().unwrap();
    if let Some(bundle) = serving.get(home) { return Some(bundle.clone()) }
    let bundle = find(home)?;
    serving.insert(home.to_owned(), bundle.clone());
    Some(bundle)
}

/// Resolves an installed `solidcraft-web` bundle for `home` (`BACKPLANE_SOLIDCRAFT_WEB`, then `<web_parent>/<version>`).
pub fn find(home: &Path) -> Option<WebBundle> {
    let over = std::env::var_os("BACKPLANE_SOLIDCRAFT_WEB")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    if let Some(dir) = over {
        if let Some((js, wasm, css)) = discover_assets(&dir) {
            let worker = discover_worker(&dir);
            return Some(WebBundle {
                dir,
                version: WEB_PIN.version.to_string(),
                source: "env",
                js,
                wasm,
                css,
                worker,
            });
        }
    }
    let parent = web_parent(home);
    let versions: Vec<String> = std::fs::read_dir(&parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .collect();
    for v in runtime::newest_first(versions) {
        let dir = parent.join(&v);
        if let Some((js, wasm, css)) = discover_assets(&dir) {
            let worker = discover_worker(&dir);
            return Some(WebBundle {
                dir,
                version: v,
                source: "managed",
                js,
                wasm,
                css,
                worker,
            });
        }
    }
    None
}

#[derive(Clone, Debug, Default)]
struct InstallState {
    running: bool,
    state: String,
    note: String,
    done: u64,
    total: u64,
}

fn installs() -> &'static Mutex<HashMap<PathBuf, InstallState>> {
    static MAP: OnceLock<Mutex<HashMap<PathBuf, InstallState>>> = OnceLock::new();
    MAP.get_or_init(Default::default)
}

fn get_install_state(home: &Path) -> InstallState {
    installs()
        .lock()
        .unwrap()
        .get(home)
        .cloned()
        .unwrap_or_else(|| InstallState {
            total: WEB_PIN.size,
            ..Default::default()
        })
}

fn set_install_state(home: &Path, next: InstallState) {
    installs().lock().unwrap().insert(home.to_path_buf(), next);
}

pub fn running(home: &Path) -> bool {
    installs()
        .lock()
        .unwrap()
        .get(home)
        .is_some_and(|s| s.running)
}

/// JSON picture returned by `solidcraft.web.status` and published to `solidcraft.web`.
pub fn status_json(home: &Path) -> Value {
    let found = find(home);
    let st = get_install_state(home);
    let folder = web_parent(home);
    json!({
        "installed": found.is_some(),
        "version": found.as_ref().map_or(WEB_PIN.version, |b| b.version.as_str()),
        "source": found.as_ref().map_or("", |b| b.source),
        "available": true,
        "size": WEB_PIN.size,
        "from": runtime::FROM,
        "folder": folder.to_string_lossy(),
        "installing": st.running,
        "copy": crate::copy::on(),
        "install": {
            "state": st.state,
            "note": st.note,
            "done": st.done,
            "total": if st.total == 0 { WEB_PIN.size } else { st.total },
        }
    })
}

pub async fn publish(hub: &Arc<Hub>) -> Value {
    let home = hub.cfg.home.clone();
    let v = tokio::task::spawn_blocking(move || status_json(&home))
        .await
        .unwrap_or_else(|_| json!({"installed": false}));
    hub.set_info("solidcraft.web", &v.to_string()).await;
    v
}

// ---- Download, verify, unpack, place --------------------------------------------------------------------------------------------

pub fn check_pin(p: &WebPin) -> Result<(), String> {
    let name = |s: &str| {
        !s.is_empty()
            && s.len() < 100
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
    };
    if !name(p.asset)
        || !name(p.root)
        || !p.asset.contains(p.version)
        || !p.asset.ends_with(".zip")
    {
        return Err("Invalid SolidCraft Web archive name".into());
    }
    if p.sha256.len() != 64
        || !p
            .sha256
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    {
        return Err("Invalid SolidCraft Web pinned digest".into());
    }
    if p.size == 0 {
        return Err("Invalid SolidCraft Web archive size".into());
    }
    Ok(())
}

/// Whether a managed `solidcraft-web` bundle is older than `target` and should be upgraded.
pub fn needs_upgrade(found: Option<&WebBundle>, target: &str) -> bool {
    found.is_some_and(|b| b.source == "managed" && runtime::version_older(&b.version, target))
}

pub fn refusal(consent: bool, is_running: bool, installed: bool, copy: bool) -> Option<String> {
    if copy {
        return Some("This is a copy of a hub: it installs nothing".into());
    }
    if !consent {
        return Some("Installing SolidCraft Web needs the person's consent".into());
    }
    if is_running {
        return Some("SolidCraft Web is already being installed".into());
    }
    if installed {
        return Some("SolidCraft Web is already installed".into());
    }
    None
}

fn sc(e: String) -> String {
    e.replace("Backplane KiCad", "SolidCraft Web")
        .replace("KiCad", "SolidCraft Web")
}

/// Validates an unpacked `solidcraft-web` stage directory and moves it atomically into `<parent>/<version>`.
pub fn place_web(unpack: &Path, parent: &Path, p: &WebPin) -> Result<PathBuf, String> {
    let root = unpack.join(p.root);
    if !root.is_dir() {
        return Err("SolidCraft Web archive layout is not the expected one".into());
    }
    ki::links_inside(unpack, &root).map_err(sc)?;
    if discover_assets(&root).is_none() {
        return Err("SolidCraft Web archive is incomplete (index/js/wasm missing)".into());
    }
    let dir = parent.join(p.version);
    if dir.symlink_metadata().is_ok() {
        return Err(format!(
            "{} already exists; the installation there is kept",
            dir.display()
        ));
    }
    std::fs::rename(&root, &dir)
        .map_err(|e| format!("Could not move SolidCraft Web into {}: {e}", dir.display()))?;
    Ok(dir)
}

struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Downloads, verifies against `WEB_PIN.sha256` and `SHA256SUMS.txt`, unpacks, and places `solidcraft-web`.
pub async fn fetch(
    base: &str,
    parent: &Path,
    p: &WebPin,
    mut say: impl FnMut(&str, u64, u64),
) -> Result<PathBuf, String> {
    check_pin(p)?;
    let _lock = crate::update::bundles::lock(parent)?;
    let t = ki::tools().map_err(sc)?;
    std::fs::create_dir_all(parent.join(".partial"))
        .map_err(|e| format!("Could not make {}: {e}", parent.display()))?;
    let log = parent.join(".install.log");
    let stage = Stage(parent.join(format!(
        ".install-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    )));
    std::fs::create_dir(&stage.0).map_err(|e| e.to_string())?;
    let pkg = parent.join(".partial").join(p.asset);
    let gp = match &t.get {
        ki::Getter::Curl(x) | ki::Getter::Wget(x) => x.clone(),
    };
    let have = |f: &Path| std::fs::metadata(f).map_or(0, |m| m.len());
    let args = |url: &str, to: &Path| {
        let a = ki::get_args(&t.get, url, to);
        if url.starts_with("http://") {
            a.into_iter()
                .filter(|x| !matches!(x.as_str(), "--proto" | "=https" | "--tlsv1.2" | "--https-only"))
                .collect()
        } else {
            a
        }
    };
    say("Downloading", have(&pkg), p.size);
    if have(&pkg) != p.size {
        if have(&pkg) > p.size {
            let _ = std::fs::remove_file(&pkg);
        }
        let mut ok = Err(String::new());
        for _ in 0..3 {
            ok = ki::tool(&gp, &args(&format!("{base}{}", p.asset), &pkg), &log, || {
                say("Downloading", have(&pkg), p.size)
            })
            .await;
            if ok.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        if let Err(why) = ok {
            return Err(format!(
                "The download stopped ({})",
                if why.is_empty() {
                    "no answer".to_string()
                } else {
                    why
                }
            ));
        }
    }
    let sums = stage.0.join("SUMS");
    ki::tool(&gp, &args(&format!("{base}SHA256SUMS.txt"), &sums), &log, || {})
        .await
        .map_err(|_| format!("Could not download {base}SHA256SUMS.txt"))?;
    say("Checking", p.size, p.size);
    let sums_text = std::fs::read_to_string(&sums).unwrap_or_default();
    let want = ki::sum_for(&sums_text, p.asset).unwrap_or_default();
    let pk = pkg.to_path_buf();
    let got = tokio::task::spawn_blocking(move || ki::sha256_file(&pk))
        .await
        .map_err(|e| e.to_string())??;
    if want != got || got != p.sha256 {
        let _ = std::fs::remove_file(&pkg);
        return Err("SolidCraft Web archive checksum mismatch (the download was removed)".into());
    }
    say("Unpacking", p.size, p.size);
    let unpack = stage.0.join("unpack");
    std::fs::create_dir(&unpack).map_err(|e| e.to_string())?;
    let (z, r, u) = (pkg.to_path_buf(), p.root.to_string(), unpack.clone());
    tokio::task::spawn_blocking(move || ki::unzip_capped(&z, &r, &u, WEB_UNZIP_CAP))
        .await
        .map_err(|e| e.to_string())?
        .map_err(sc)?;
    let (u, par) = (unpack, parent.to_path_buf());
    let pin = p.clone();
    let dir = tokio::task::spawn_blocking(move || place_web(&u, &par, &pin))
        .await
        .map_err(|e| e.to_string())??;
    let _ = std::fs::remove_file(&pkg);
    let _ = std::fs::remove_dir(parent.join(".partial"));
    Ok(dir)
}

async fn say_install(hub: &Arc<Hub>, running_now: bool, state: &str, note: &str, done: u64, total: u64) {
    set_install_state(
        &hub.cfg.home,
        InstallState {
            running: running_now,
            state: state.to_string(),
            note: note.to_string(),
            done,
            total,
        },
    );
    hub.set_info(
        "solidcraft.web.install",
        &json!({"state": state, "note": note, "version": WEB_PIN.version, "done": done, "total": total}).to_string(),
    )
    .await;
    publish(hub).await;
    hub.bump_views();
}

pub async fn install(hub: &Arc<Hub>, consent: bool) -> Result<Value, String> {
    let home = hub.cfg.home.clone();
    let installed = {
        let h = home.clone();
        tokio::task::spawn_blocking(move || {
            let found = find(&h);
            found.is_some() && !needs_upgrade(found.as_ref(), WEB_PIN.version)
        })
        .await
        .unwrap_or(false)
    };
    {
        let mut map = installs().lock().unwrap();
        let entry = map.entry(home.clone()).or_insert_with(|| InstallState {
            total: WEB_PIN.size,
            ..Default::default()
        });
        if let Some(why) = refusal(consent, entry.running, installed, crate::copy::on()) {
            return Err(why);
        }
        entry.running = true;
        entry.state = "running".into();
        entry.note = "Downloading".into();
        entry.done = 0;
        entry.total = WEB_PIN.size;
    }
    say_install(hub, true, "running", "Downloading", 0, WEB_PIN.size).await;
    let hub2 = hub.clone();
    tokio::spawn(async move {
        let par = web_parent(&hub2.cfg.home);
        let base = runtime::base_url(std::env::var("BACKPLANE_SOLIDCRAFT_FEED").ok().as_deref());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, u64, u64)>();
        let h_prog = hub2.clone();
        let teller = tokio::spawn(async move {
            let mut last = (String::new(), 0u64, std::time::Instant::now());
            while let Some((s, d, t)) = rx.recv().await {
                if s != last.0 || (d != last.1 && last.2.elapsed().as_millis() >= 700) {
                    say_install(&h_prog, true, "running", &s, d, t).await;
                    last = (s, d, std::time::Instant::now());
                }
            }
        });
        let r = fetch(&base, &par, &WEB_PIN, |s, d, t| {
            let _ = tx.send((s.to_string(), d, t));
        })
        .await;
        drop(tx);
        let _ = teller.await;
        match r {
            Ok(dir) => {
                eprintln!("solidcraft-web: installed in {}", dir.display());
                if let Some((js, wasm, _)) = discover_assets(&dir) {
                    let cache_dir = par.join(".gz-cache");
                    let d2 = dir.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        for rel in [wasm, js] {
                            let src = d2.join(&rel);
                            if let Ok(lm) = std::fs::symlink_metadata(&src) {
                                let mtime = lm
                                    .modified()
                                    .ok()
                                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                    .map_or(0, |d| d.as_nanos());
                                let _ = ensure_gzip(&cache_dir, &src, WEB_PIN.version, &rel, lm.len(), mtime);
                            }
                        }
                    })
                    .await;
                }
                let note = if serving().lock().unwrap().get(&hub2.cfg.home).is_some_and(|b| b.dir != dir) {
                    "Verified. Available after Backplane restarts"
                } else { "" };
                say_install(&hub2, false, "done", note, WEB_PIN.size, WEB_PIN.size).await;
            }
            Err(why) => {
                eprintln!("solidcraft-web: install failed: {why}");
                say_install(&hub2, false, "failed", &why, 0, WEB_PIN.size).await;
            }
        }
    });
    Ok(status_json(&hub.cfg.home))
}

// ---- Self-hosted HTML + JS bridge -----------------------------------------------------------------------------------------------

pub const SC_WEB_SECURITY_HEADERS: &str = concat!(
    "Content-Security-Policy: default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; ",
    "style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; font-src 'self' data:; ",
    "connect-src 'self' blob: data:; worker-src 'self' blob:; child-src 'self' blob:; ",
    "object-src 'none'; frame-ancestors 'self'; base-uri 'self'; form-action 'self'\r\n",
    "X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n",
    "Cross-Origin-Resource-Policy: same-origin\r\n",
);

fn html_escape(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '&' => "&amp;".into(),
            '<' => "&lt;".into(),
            '>' => "&gt;".into(),
            '"' => "&quot;".into(),
            '\'' => "&#39;".into(),
            _ => c.to_string(),
        })
        .collect()
}

/// Self-hosted HTML shell for `solidcraft-web`: zero `solidcraft.io` calls, no upstream `sw.js`, no inline script. The app (0.64+)
/// finds its own glue and wasm through the `modulepreload` and `preload` links to hand them to its Form CAD worker (`compute-worker.js`).
/// Keep the worker's link metadata, but suppress automatic fetch. The boot
/// script starts the download when it can't borrow an existing module.
pub fn render_index_html(b: &WebBundle) -> String {
    let css_link = if b.css.is_empty() {
        String::new()
    } else {
        format!(
            "  <link rel=\"stylesheet\" href=\"./{}\">\n",
            html_escape(&b.css)
        )
    };
    let worker_meta = if b.worker.is_empty() {
        String::new()
    } else {
        format!(
            "  <meta name=\"solidcraft-compute-worker\" content=\"./{}\">\n",
            html_escape(&b.worker)
        )
    };
    let js_esc = html_escape(&b.js);
    let wasm_esc = html_escape(&b.wasm);
    format!(
        "<!DOCTYPE html>\n\
<html lang=\"en\">\n\
<head>\n\
  <meta charset=\"utf-8\">\n\
  <meta name=\"viewport\" content=\"width=device-width, initial-scale=1, maximum-scale=1, user-scalable=no\">\n\
  <meta name=\"referrer\" content=\"no-referrer\">\n\
  <title>SolidCraft Web (Self-Hosted)</title>\n\
{css_link}\
  <style>\n\
    html, body {{ margin: 0; padding: 0; width: 100%; height: 100%; overflow: hidden; background: #262930; }}\n\
    #solidcraft_canvas {{ width: 100%; height: 100%; display: block; touch-action: none; }}\n\
  </style>\n\
  <link rel=\"modulepreload\" href=\"./{js_esc}\">\n\
  <link rel=\"preload\" media=\"not all\" href=\"./{wasm_esc}\" as=\"fetch\" type=\"application/wasm\" crossorigin=\"anonymous\">\n\
{worker_meta}\
</head>\n\
<body>\n\
  <canvas id=\"solidcraft_canvas\"></canvas>\n\
  <div id=\"solidcraft_loading\" role=\"status\"><img src=\"./loading-logo.svg\" alt=\"\"><span class=\"sr-only\">Loading SolidCraft&hellip;</span></div>\n\
  <script type=\"module\" src=\"./bp-boot.js\"></script>\n\
</body>\n\
</html>\n"
    )
}

/// Generates `/solidcraft-web/bp-boot.js`: pre-seeds prefs, bridges `/files/get` & `/solidcraft-web/save` via OPFS/localStorage,
/// and communicates with Web UI (`postMessage`) and Mobile WebViews (`webkit`/`BackplaneBridge`).
pub fn render_boot_js(b: &WebBundle) -> String {
    let step_xml = include_str!("../../../../web/src/browser-mode/step-xml.js");
    let js_json = serde_json::to_string(&format!("./{}", b.js)).unwrap_or_else(|_| "\"./solidcraft-web.js\"".into());
    let wasm_json = serde_json::to_string(&format!("./{}", b.wasm)).unwrap_or_else(|_| "\"./solidcraft-web_bg.wasm\"".into());
    format!(
        r#"window.__bpSolidCraftBootStarted = true;
{step_xml}
const JS_ENTRY = {js_json};
const WASM_ENTRY = {wasm_json};
const DESIGN_EXTS = new Set([".sc", ".solidcraft"]);
const CAD_EXTS = new Set([".sc", ".solidcraft", ".step", ".stp", ".osd", ".stl", ".3mf", ".iges", ".igs", ".obj", ".glb"]);

const params = new URLSearchParams(window.location.search);
let currentThread = params.get("thread") || "";
let currentPath = params.get("path") || "";
const initialTheme = params.get("theme") || "";
let readOnly = params.get("readonly") === "1";
const INSTANCE_ID = Math.random().toString(36).slice(2, 10);
const STALE_BRIDGE_MS = 60 * 60 * 1000;
let fatalBootError = "";
let fatalBootAt = 0;

function recordBootError(msg) {{
  const text = String(msg || "").trim();
  if (!text || fatalBootError) return;
  if (/panicked at|RuntimeError|unreachable|WebGPU|wgpu|Out of memory|memory access out of bounds/i.test(text)) {{
    fatalBootError = text;
    fatalBootAt = performance.now();
  }}
}}

window.addEventListener("error", (ev) => {{
  if (ev.target && ev.target !== window) return;
  recordBootError(ev.message || (ev.error && ev.error.message) || "");
}});
window.addEventListener("unhandledrejection", (ev) => {{
  const r = ev.reason;
  recordBootError((r && (r.message || r.stack)) || String(r || ""));
}});

function bridgeTs(name, prefix) {{
  if (!name.startsWith(prefix)) return 0;
  const rest = name.slice(prefix.length);
  const ts = parseInt(rest.split("-")[0], 10);
  return Number.isFinite(ts) ? ts : 0;
}}

function notifyHost(msg) {{
  try {{
    if (window.parent && window.parent !== window) {{
      window.parent.postMessage(msg, window.location.origin);
    }}
  }} catch {{}}
  try {{
    window.webkit?.messageHandlers?.backplane?.postMessage(msg);
  }} catch {{}}
  try {{
    window.BackplaneBridge?.postMessage(JSON.stringify(msg));
  }} catch {{}}
}}

function reportStage(stage, detail = "", done = 0, total = 0) {{
  notifyHost({{ type: "bp:solidcraft:stage", stage, detail, done, total }});
}}

function seedPrefs(theme) {{
  try {{
    const raw = window.localStorage.getItem("solidcraft.prefs");
    let parsed = {{}};
    if (raw) {{
      try {{ parsed = JSON.parse(raw) || {{}}; }} catch {{ parsed = {{}}; }}
    }}
    const prev = (parsed && typeof parsed.preferences === "object" && parsed.preferences) || {{}};
    parsed.preferences = {{
      ...prev,
      ask_import_options: false,
      show_discord_button: false,
      show_donate_button: false,
      check_updates: false,
      usage_statistics: false,
      show_home_on_startup: false,
      recover_after_browser_leave: false,
      keep_unsaved_in_browser: false,
      ...(theme === "light" || theme === "dark" ? {{ viewport_theme: theme }} : {{}}),
    }};
    window.localStorage.setItem("solidcraft.prefs", JSON.stringify(parsed));
    window.localStorage.setItem("usage_statistics", JSON.stringify({{ install_id: "", notice_ok: true, days: {{}}, forget: [] }}));
  }} catch {{}}
}}

function extOf(p) {{
  for (const suffix of [".step.gz", ".stp.gz"]) if (p.toLowerCase().endsWith(suffix)) return suffix;
  const i = p.lastIndexOf(".");
  return i >= 0 ? p.slice(i).toLowerCase() : "";
}}

function baseOf(p) {{
  const s = p.replace(/\\/g, "/");
  const i = s.lastIndexOf("/");
  return i >= 0 ? s.slice(i + 1) : s;
}}

function safeOpfsName(prefix, path) {{
  const base = baseOf(path) || "part.sc";
  const ext = extOf(base);
  const stem = (ext ? base.slice(0, -ext.length) : base).replace(/[^a-zA-Z0-9._-]/g, "_").slice(0, 48) || "part";
  return `${{prefix}}${{stem}}${{ext || ".sc"}}`;
}}

function encodeLocalBytes(bytes) {{
  try {{
    const text = new TextDecoder("utf-8", {{ fatal: true }}).decode(bytes);
    return "t" + text;
  }} catch {{
    const hex = new Array(bytes.length);
    for (let i = 0; i < bytes.length; i++) {{
      hex[i] = bytes[i].toString(16).padStart(2, "0");
    }}
    return "x" + hex.join("");
  }}
}}

function decodeLocalBytes(raw) {{
  if (typeof raw !== "string" || !raw) return null;
  if (raw[0] === "t") return new TextEncoder().encode(raw.slice(1));
  if (raw[0] === "x") {{
    const hex = raw.slice(1);
    const out = new Uint8Array(Math.floor(hex.length / 2));
    for (let i = 0; i < out.length; i++) {{
      out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16) || 0;
    }}
    return out;
  }}
  return null;
}}

async function opfsRoot() {{
  if (!navigator.storage || typeof navigator.storage.getDirectory !== "function") return null;
  try {{
    return await navigator.storage.getDirectory();
  }} catch {{
    return null;
  }}
}}

async function clearBridgeFiles() {{
  const cutoff = Date.now() - STALE_BRIDGE_MS;
  const isStaleBridge = (n) => {{
    const t = bridgeTs(n, "bp-active-") || bridgeTs(n, "bp-save-");
    return t > 0 && t < cutoff;
  }};
  const dir = await opfsRoot();
  if (dir) {{
    try {{
      for await (const [name] of dir.entries()) {{
        if (isStaleBridge(name)) {{
          await dir.removeEntry(name).catch(() => {{}});
        }}
      }}
    }} catch {{}}
  }}
  try {{
    const toRemove = [];
    for (let i = 0; i < window.localStorage.length; i++) {{
      const k = window.localStorage.key(i);
      if (!k || !k.startsWith("solidcraft.file.")) continue;
      const name = k.slice("solidcraft.file.".length);
      if (isStaleBridge(name)) toRemove.push(k);
    }}
    for (const k of toRemove) window.localStorage.removeItem(k);
  }} catch {{}}
}}

async function writeOpfsViaWorker(name, bytes) {{
  const workerSrc = `self.onmessage = async (ev) => {{
    try {{
      const root = await navigator.storage.getDirectory();
      const fh = await root.getFileHandle(ev.data.name, {{ create: true }});
      if (typeof fh.createSyncAccessHandle !== "function") {{
        throw new Error("no createSyncAccessHandle");
      }}
      const access = await fh.createSyncAccessHandle();
      try {{
        access.truncate(0);
        access.write(ev.data.bytes, {{ at: 0 }});
        access.flush();
      }} finally {{
        access.close();
      }}
      self.postMessage({{ ok: true }});
    }} catch (err) {{
      self.postMessage({{ ok: false, error: err instanceof Error ? err.message : String(err) }});
    }}
  }};`;
  const blobUrl = URL.createObjectURL(new Blob([workerSrc], {{ type: "application/javascript" }}));
  try {{
    await new Promise((resolve, reject) => {{
      const w = new Worker(blobUrl);
      const copy = new Uint8Array(bytes);
      w.onmessage = (ev) => {{
        w.terminate();
        if (ev.data && ev.data.ok) resolve();
        else reject(new Error((ev.data && ev.data.error) || "OPFS worker write failed"));
      }};
      w.onerror = (ev) => {{
        w.terminate();
        reject(new Error(ev.message || "OPFS worker error"));
      }};
      w.postMessage({{ name, bytes: copy }}, [copy.buffer]);
    }});
  }} finally {{
    URL.revokeObjectURL(blobUrl);
  }}
}}

// Staged files stay, and their names held, until the frame closes or turns to another design.
let staged = [];
function whileStaged(remove) {{
  let release;
  const over = new Promise((done) => {{
    release = done;
    window.addEventListener("pagehide", (ev) => {{ if (!ev.persisted) done(); }});
  }});
  const gone = over.then(remove).catch(() => {{}});
  staged.push({{ release, gone }});
  return gone;
}}
async function releaseStaged() {{
  const old = staged;
  staged = [];
  for (const s of old) s.release();
  await Promise.all(old.map((s) => s.gone));
}}

// The design is staged under its own name when no other frame holds that name, so SolidCraft's tab and tree say the file's name, not
// a staging name (building on Participant #1's basename staging); the name is held until the frame closes. Another frame on a file of
// the same name gets the unique staging name.
async function stageProjectFile(path, bytes) {{
  const name = baseOf(path);
  const fallback = safeOpfsName(`bp-active-${{Date.now()}}-${{INSTANCE_ID}}-`, path);
  if (!navigator.locks || !name || /[\/\\]/.test(name)) {{
    await writeBridgeFile(fallback, bytes);
    return fallback;
  }}
  return new Promise((resolve, reject) => {{
    navigator.locks.request("backplane-cad:" + name, {{ ifAvailable: true }}, async (lock) => {{
      const key = lock ? name : fallback;
      try {{ await writeBridgeFile(key, bytes); }} catch (err) {{ reject(err); return; }}
      resolve(key);
      if (!lock) return;
      await whileStaged(() => removeBridgeFile(key));
    }}).catch(reject);
  }});
}}

// The files the design links (`links`: [name as the design writes it, project path], from the hub's catalog), staged beside it under
// those names so SolidCraft resolves its links as on disk instead of marking every occurrence missing. A name another frame holds, or
// one already there, is left as it is; each is removed when the frame closes.
async function stageLinkedFiles(thread, mainName, links) {{
  if (!Array.isArray(links) || !links.length || !navigator.locks) return;
  let done = 0;
  for (const pair of links.slice(0, 200)) {{
    const [name, rel] = Array.isArray(pair) ? pair : [];
    if (typeof name !== "string" || typeof rel !== "string" || !name || name === mainName || /[\/\\]/.test(name)) continue;
    reportStage("links", name, done, links.length);
    await new Promise((resolve) => {{
      navigator.locks.request("backplane-cad:" + name, {{ ifAvailable: true }}, async (lock) => {{
        if (!lock || (await readBridgeEntry(name))) {{ resolve(); return; }}
        try {{ await writeBridgeFile(name, await fetchProjectFile(thread, rel)); }} catch {{ resolve(); return; }}
        const held = whileStaged(() => removeBridgeFile(name));
        resolve();
        await held;
      }}).catch(() => resolve());
    }});
    done++;
  }}
}}

async function writeBridgeFile(name, bytes) {{
  const dir = await opfsRoot();
  if (dir) {{
    try {{
      const fh = await dir.getFileHandle(name, {{ create: true }});
      if (typeof fh.createWritable === "function") {{
        const w = await fh.createWritable();
        await w.write(bytes);
        await w.close();
        return;
      }}
      if (typeof Worker === "function") {{
        await writeOpfsViaWorker(name, bytes);
        return;
      }}
    }} catch {{
      await dir.removeEntry(name).catch(() => {{}});
    }}
  }}
  window.localStorage.setItem("solidcraft.file." + name, encodeLocalBytes(bytes));
}}

async function readBridgeEntry(name) {{
  const dir = await opfsRoot();
  if (dir) {{
    try {{
      const fh = await dir.getFileHandle(name, {{ create: false }});
      const file = await fh.getFile();
      const buf = await file.arrayBuffer();
      return {{ bytes: new Uint8Array(buf), stamp: file.lastModified || 0 }};
    }} catch {{}}
  }}
  const raw = decodeLocalBytes(window.localStorage.getItem("solidcraft.file." + name));
  return raw ? {{ bytes: raw, stamp: 0 }} : null;
}}

async function removeBridgeFile(name) {{
  const dir = await opfsRoot();
  if (dir) {{
    await dir.removeEntry(name).catch(() => {{}});
  }}
  try {{
    window.localStorage.removeItem("solidcraft.file." + name);
  }} catch {{}}
}}

async function fetchProjectFile(thread, path) {{
  const url = `/files/get?thread=${{encodeURIComponent(thread)}}&path=${{encodeURIComponent(path)}}`;
  const resp = await fetch(url, {{ credentials: "same-origin" }});
  if (!resp.ok) {{
    if (resp.status === 404) throw new DOMException(`File not found: ${{path}}`, "NotFoundError");
    throw new Error(`Could not load ${{path}} (HTTP ${{resp.status}})`);
  }}
  return new Uint8Array(await resp.arrayBuffer());
}}

function readLoadingFailure() {{
  const el = document.getElementById("solidcraft_loading");
  if (!el) return "";
  const p = el.querySelector("p");
  if (p) {{
    return (el.innerText || el.textContent || "").trim();
  }}
  const txt = (el.textContent || "").trim();
  return /failed to start/i.test(txt) ? txt : "";
}}

function tryWebGLFallback(reason) {{
  if (params.has("webgl") || params.get("bp_gl_retry") === "1") return false;
  if (!navigator.gpu) return false;
  notifyHost({{ type: "bp:solidcraft:diag", level: "fallback", message: `Retrying with WebGL2 after: ${{reason}}` }});
  const nextUrl = new URL(window.location.href);
  nextUrl.searchParams.set("webgl", "1");
  nextUrl.searchParams.set("bp_gl_retry", "1");
  window.location.replace(nextUrl.toString());
  return true;
}}

async function waitForApi(timeoutMs = 45000) {{
  const deadline = performance.now() + timeoutMs;
  while (performance.now() < deadline) {{
    if (window.solidcraft && typeof window.solidcraft.execute === "function" && typeof window.solidcraft.request === "function") {{
      return window.solidcraft;
    }}
    const loadErr = readLoadingFailure();
    if (loadErr) throw new Error(loadErr);
    if (fatalBootError && performance.now() - fatalBootAt >= 1500) throw new Error(fatalBootError);
    await new Promise((r) => setTimeout(r, 50));
  }}
  const finalErr = readLoadingFailure() || fatalBootError;
  throw new Error(finalErr ? `SolidCraft Web API timed out (${{finalErr}})` : "SolidCraft Web API timed out");
}}

async function openStagedOpfs(api, opfsName, timeoutMs = 15000, folder = "/opfs/") {{
  const deadline = performance.now() + timeoutMs;
  let lastErr = null;
  while (performance.now() < deadline) {{
    try {{
      await api.execute("doc.open", {{ path: `${{folder}}${{opfsName}}` }});
      return;
    }} catch (err) {{
      lastErr = err;
      await new Promise((r) => setTimeout(r, 100));
    }}
  }}
  throw lastErr || new Error("Timed out opening staged CAD file");
}}

async function applyEmbeddedPrefs(api, theme) {{
  const prefs = {{
    ask_import_options: false,
    show_discord_button: false,
    show_donate_button: false,
    check_updates: false,
    usage_statistics: false,
    show_home_on_startup: false,
  }};
  if (theme === "light" || theme === "dark") prefs.viewport_theme = theme;
  await Promise.race([
    api.request("ui.prefs", prefs).catch(() => {{}}),
    new Promise((r) => setTimeout(r, 3000)),
  ]);
}}

async function waitForExportedBytes(saveName, timeoutMs = 10000) {{
  const deadline = performance.now() + timeoutMs;
  let lastLen = -1;
  let lastStamp = -1;
  while (performance.now() < deadline) {{
    const entry = await readBridgeEntry(saveName);
    if (entry && entry.bytes.byteLength > 0) {{
      if (entry.bytes.byteLength === lastLen && entry.stamp === lastStamp) {{
        return entry.bytes;
      }}
      lastLen = entry.bytes.byteLength;
      lastStamp = entry.stamp;
      await new Promise((r) => setTimeout(r, 150));
      continue;
    }}
    await new Promise((r) => setTimeout(r, 80));
  }}
  const finalEntry = await readBridgeEntry(saveName);
  return finalEntry && finalEntry.bytes.byteLength > 0 && finalEntry.bytes.byteLength === lastLen ? finalEntry.bytes : null;
}}

let saving = false;

async function saveCurrent() {{
  if (saving) return;
  if (readOnly) {{
    notifyHost({{ type: "bp:solidcraft:error", op: "save", error: "Read-only copy: edits cannot be saved." }});
    return;
  }}
  if (!currentThread || !currentPath) {{
    notifyHost({{ type: "bp:solidcraft:error", op: "save", error: "No project CAD file is open." }});
    return;
  }}
  const ext = extOf(currentPath);
  if (!CAD_EXTS.has(ext)) {{
    notifyHost({{ type: "bp:solidcraft:error", op: "save", error: `Unsupported CAD extension: ${{ext}}` }});
    return;
  }}
  saving = true;
  notifyHost({{ type: "bp:solidcraft:saving", thread: currentThread, path: currentPath }});
  const saveName = safeOpfsName(`bp-save-${{Date.now()}}-${{INSTANCE_ID}}-`, currentPath);
  try {{
    const api = await waitForApi(5000);
    let rev = null;
    try {{
      const r = await api.request("document.revision", {{}});
      if (r && typeof r.revision === "number") rev = r.revision;
    }} catch {{}}
    if (DESIGN_EXTS.has(ext)) {{
      await api.execute("file.save_as", {{ path: `/opfs/${{saveName}}`, overwrite: true }});
    }} else {{
      await api.execute("file.export", {{ path: `/opfs/${{saveName}}` }});
    }}
    let bytes = await waitForExportedBytes(saveName, 10000);
    if (!bytes && DESIGN_EXTS.has(ext)) {{
      const exp = await api.request("document.export", {{}});
      if (exp && typeof exp.text === "string") {{
        bytes = new TextEncoder().encode(exp.text);
        if (typeof exp.revision === "number") rev = exp.revision;
      }}
    }}
    if (!bytes || bytes.byteLength === 0) {{
      throw new Error("SolidCraft produced an empty file");
    }}
    const url = `/solidcraft-web/save?thread=${{encodeURIComponent(currentThread)}}&path=${{encodeURIComponent(currentPath)}}`;
    const resp = await fetch(url, {{
      method: "POST",
      credentials: "same-origin",
      headers: {{ "Content-Type": "application/octet-stream" }},
      body: bytes,
    }});
    let payload = null;
    try {{ payload = await resp.json(); }} catch {{}}
    if (!resp.ok || payload?.ok !== true || payload.path !== currentPath || payload.size !== bytes.byteLength) {{
      throw new Error(payload?.error || `Could not confirm the save (HTTP ${{resp.status}})`);
    }}
    if (DESIGN_EXTS.has(ext) && typeof rev === "number") {{
      await api.request("document.saved", {{ revision: rev }}).catch(() => {{}});
      await noteSaved(api);
    }}
    notifyHost({{ type: "bp:solidcraft:saved", thread: currentThread, path: currentPath, size: bytes.byteLength }});
  }} catch (err) {{
    notifyHost({{ type: "bp:solidcraft:error", op: "save", error: err instanceof Error ? err.message : String(err) }});
  }} finally {{
    saving = false;
    await removeBridgeFile(saveName);
  }}
}}

// The one design this frame opened, as SolidCraft had it right after: {{id, revision}}. Null while none is known to be on show.
let shown = null;

async function tabs(api) {{
  const list = await api.execute("document.list", {{}});
  const docs = list?.documents ?? list?.result?.documents;
  if (!Array.isArray(docs)) throw new Error("no list of open designs");
  return docs;
}}
async function noteShown(api) {{
  shown = null;
  try {{
    const doc = (await tabs(api)).find((d) => d.active === true);
    const rev = await api.request("document.revision", {{}});
    if (doc?.document_id && rev?.document_id === doc.document_id && typeof rev.revision === "number") {{
      shown = {{ id: doc.document_id, revision: rev.revision }};
    }}
  }} catch {{}}
}}

// Saved whole, the design is as good as just opened. The revision is read before the saved mark: an edit in between shows in either.
async function noteSaved(api) {{
  shown = null;
  try {{
    const rev = await api.request("document.revision", {{}});
    const doc = (await tabs(api)).find((d) => d.active === true);
    if (doc?.document_id && rev?.document_id === doc.document_id && doc.dirty === false && typeof rev.revision === "number") {{
      shown = {{ id: doc.document_id, revision: rev.revision }};
    }}
  }} catch {{}}
}}

// A whole new frame for the file: a new engine, and what SolidCraft had open goes with the old one.
function reopenFrame(thread, path, ro, links) {{
  const nextUrl = new URL(window.location.href);
  nextUrl.searchParams.set("thread", thread);
  nextUrl.searchParams.set("path", path);
  if (ro) nextUrl.searchParams.set("readonly", "1");
  else nextUrl.searchParams.delete("readonly");
  if (links.length) nextUrl.searchParams.set("links", JSON.stringify(links.slice(0, 200)));
  else nextUrl.searchParams.delete("links");
  window.location.replace(nextUrl.toString());
}}

// The file in the engine that already runs. False or an error: it has to be a new frame. So it is unless the only design open is the
// one this frame opened and nobody touched it, and for a design with links or a STEP XML assembly, whose other files are staged at boot.
async function openWarm(api, thread, path, links) {{
  if (extOf(path) === ".stpx" || links.length || !shown) return false;
  const untouched = async () => {{
    const open = await tabs(api);
    const rev = await api.request("document.revision", {{}});
    return open.length === 1 && open[0].document_id === shown.id && rev?.document_id === shown.id && rev.revision === shown.revision;
  }};
  if (!(await untouched())) return false;
  reportStage("fetch", baseOf(path));
  const bytes = await fetchProjectFile(thread, path);
  if (!(await untouched())) return false; // edited while the file came
  reportStage("open", baseOf(path));
  const old = shown.id;
  shown = null;
  // The old one is closed first: a STEP file is opened, not inserted into what was there; a file of the same name is read again; and
  // Save, which writes the design in front to this frame's path, can never write the old one there. (Discard: an untouched import
  // counts as unsaved.)
  await api.execute("document.close", {{ document_id: old, discard: true }});
  const left = (await tabs(api)).map((d) => d.document_id);
  if (left.includes(old)) return false;
  // SolidCraft reads the browser's storage once, at its start. A file that comes later comes as one dropped on the page.
  const files = new DataTransfer();
  files.items.add(new File([bytes], baseOf(path)));
  document.getElementById("solidcraft_canvas").dispatchEvent(new DragEvent("drop", {{ dataTransfer: files, bubbles: true, cancelable: true }}));
  // The drop opens it; asking for it too says when it is there, or why not.
  await openStagedOpfs(api, baseOf(path), 5000, "/upload/");
  const now = await tabs(api);
  const front = now.find((d) => d.active === true)?.document_id;
  if (!front || left.includes(front)) return false;
  for (const d of now) if (d.document_id !== front) await api.execute("document.close", {{ document_id: d.document_id, discard: true, then_activate: front }});
  if ((await tabs(api)).length !== 1) return false;
  await releaseStaged();
  await api.request("ui.view", {{ view: "fit", animate: false }}).catch(() => {{}});
  await noteShown(api);
  return true;
}}

let booted = false;
let opening = false;
// `asked`: {{readonly, links}} of the file; without them (the phone apps' own call) this frame's stay as they are.
async function openAnother(thread, path, asked) {{
  if (!thread || !path) return;
  const ro = typeof asked?.readonly === "boolean" ? asked.readonly : readOnly;
  const links = Array.isArray(asked?.links) ? asked.links : [];
  const t0 = performance.now();
  // Neither half of a save nor half of another open: the frame starts over for this file.
  if (!booted || opening || saving) {{ reopenFrame(thread, path, ro, links); return; }}
  opening = true;
  // No path while the engine turns: a save in between has nowhere to go.
  currentPath = "";
  try {{
    // A page that is not drawn answers nothing: never wait for it without an end.
    const late = new Promise((resolve) => setTimeout(() => resolve(false), 60000));
    if (await Promise.race([openWarm(await waitForApi(5000), thread, path, links), late])) {{
      currentThread = thread;
      currentPath = path;
      readOnly = ro;
      notifyHost({{ type: "bp:solidcraft:ready", thread, path, warning: "", loadMs: Math.round(performance.now() - t0) }});
      return;
    }}
  }} catch {{
  }} finally {{
    opening = false;
  }}
  reopenFrame(thread, path, ro, links);
}}

window.__bpSolidCraft = {{
  save: saveCurrent,
  fit: async () => {{
    try {{
      const api = await waitForApi(5000);
      await api.request("ui.view", {{ view: "fit", animate: false }});
    }} catch {{}}
  }},
  setTheme: async (light) => {{
    const theme = light ? "light" : "dark";
    seedPrefs(theme);
    try {{
      const api = await waitForApi(5000);
      await api.request("ui.prefs", {{ viewport_theme: theme }});
    }} catch {{}}
  }},
  open: openAnother,
}};

window.addEventListener("message", (ev) => {{
  if (ev.origin !== window.location.origin) return;
  const d = ev.data;
  if (!d || typeof d !== "object") return;
  switch (d.type) {{
    case "bp:solidcraft:save":
      void saveCurrent();
      break;
    case "bp:solidcraft:fit":
      void window.__bpSolidCraft.fit();
      break;
    case "bp:solidcraft:theme":
      void window.__bpSolidCraft.setTheme(Boolean(d.light));
      break;
    case "bp:solidcraft:open":
      if (typeof d.thread === "string" && typeof d.path === "string") {{
        void openAnother(d.thread, d.path, d);
      }}
      break;
  }}
}});

window.addEventListener("keydown", (ev) => {{
  if ((ev.ctrlKey || ev.metaKey) && !ev.altKey && ev.key.toLowerCase() === "s") {{
    ev.preventDefault();
    ev.stopPropagation();
    void saveCurrent();
  }}
}}, true);

// Only the immutable engine belongs here. Never keep a document or an authenticated URL.
async function fetchWasmWithProgress() {{
  const size = 8 * 1024 * 1024;
  const part = i => WASM_ENTRY + "?part=" + i;
  let cache;
  try {{
    if (/\/solidcraft-web-[a-f0-9]+_bg\.wasm$/.test(WASM_ENTRY) && window.caches) {{
      cache = await caches.open("bp-solidcraft-engine");
      const hit = await cache.match(WASM_ENTRY);
      if (hit) {{
        const length = Number(await hit.text());
        if (Number.isSafeInteger(length) && length > 0 && length <= 1024 ** 3) {{
          const chunks = [];
          for (let i = 0; i * size < length; i++) {{
            const body = await cache.match(part(i));
            if (!body) break;
            const chunk = await body.blob();
            if (chunk.size !== Math.min(size, length - i * size)) break;
            chunks.push(chunk);
          }}
          const blob = new Blob(chunks, {{ type: "application/wasm" }});
          if (blob.size === length) {{
            reportStage("wasm", "", length, length);
            return new Response(blob);
          }}
        }}
        await cache.delete(WASM_ENTRY);
      }}
    }}
  }} catch {{ cache = null; }}
  const resp = await fetch(WASM_ENTRY, {{ credentials: "same-origin" }});
  if (!resp.ok) {{
    throw new Error(`Could not load SolidCraft WASM (HTTP ${{resp.status}})`);
  }}
  const totalHeader = Number(resp.headers.get("X-Uncompressed-Length")) || Number(resp.headers.get("Content-Length")) || 0;
  if (!resp.body || typeof ReadableStream !== "function" || typeof Response !== "function") {{
    return resp;
  }}
  // Feed the compiler and storage together. A cloned fetch can buffer the
  // whole decoded module when either consumer falls behind.
  const length = Number(resp.headers.get("X-Uncompressed-Length"));
  if (resp.status !== 200 || resp.redirected || !Number.isSafeInteger(length) || length <= 0 || length > 1024 ** 3) cache = null;
  const pending = [];
  // Sample the first 8 MiB. On loopback, persisting a decoded engine
  // costs more than downloading it. Avoid penalizing these opens.
  let sampling = length >= size;
  let chunks = [], bytes = 0, index = 0;
  function flush() {{
    try {{
      const key = part(index++);
      const response = new Response(new Blob(chunks));
      pending.push(cache.put(key, response).catch(() => {{ cache = null; }}));
    }} catch {{ cache = null; }}
    chunks = [];
    bytes = 0;
  }}
  // The length is the commit marker. Every part must exist with the
  // expected size before a later open can use any of them.
  async function publish() {{
    if (bytes) flush();
    await Promise.all(pending);
    if (!cache) return;
    await cache.put(WASM_ENTRY, new Response(String(length)));
    const key = new URL(WASM_ENTRY, location.href);
    for (const req of await cache.keys()) if (new URL(req.url).pathname !== key.pathname) await cache.delete(req);
  }}
  const reader = resp.body.getReader();
  const started = performance.now();
  let done = 0;
  let lastReport = 0;
  const stream = new ReadableStream({{
    async pull(controller) {{
      const {{ value, done: eof }} = await reader.read();
      if (eof) {{
        if (cache && done === length) publish().catch(() => {{}});
        reportStage("wasm", "", done, totalHeader || done);
        controller.close();
        return;
      }}
      done += value.byteLength;
      const now = performance.now();
      if (now - lastReport >= 150) {{
        lastReport = now;
        reportStage("wasm", "", done, totalHeader);
      }}
      if (done > length) cache = null;
      if (cache && sampling && done >= size) {{
        sampling = false;
        if (now - started < 100) {{
          chunks = [];
          cache = null;
        }}
      }}
      let rest = value;
      while (cache && rest.length) {{
        const n = Math.min(size - bytes, rest.length);
        chunks.push(rest.subarray(0, n));
        rest = rest.subarray(n);
        bytes += n;
        if (bytes === size) {{
          flush();
          // At most four 8 MiB writes in flight.
          if (pending.length >= 4) await pending.shift();
        }}
      }}
      controller.enqueue(value);
    }},
    cancel(reason) {{
      return reader.cancel(reason);
    }}
  }});
  return new Response(stream, {{ status: resp.status, headers: {{ "Content-Type": "application/wasm" }} }});
}}

// The compiled code is immutable. Each frame still runs its own glue,
// WebAssembly.Instance, memory, workers, document, canvas and save bridge.
// Only live siblings may supply code. Nothing on the parent pins a closed
// frame (or its linear memory). Never share an unhashed development build.
async function engineInput() {{
  if (window === window.parent || !/\/solidcraft-web-[a-f0-9]+_bg\.wasm$/.test(WASM_ENTRY) ||
      typeof WebAssembly.compileStreaming !== "function" || typeof structuredClone !== "function") {{
    return fetchWasmWithProgress();
  }}
  const key = new URL(WASM_ENTRY, location.href).href;
  for (let i = 0; i < parent.frames.length; i++) {{
    const other = parent.frames[i];
    if (other === window) continue;
    try {{
      if (other.location.pathname !== location.pathname) continue;
      const entry = other.__bpSolidCraftModule;
      if (entry?.key !== key) continue;
      // Clone into this realm, without keeping the sibling's promise alive.
      // A removed iframe can stop running JS without rejecting its promises.
      // Bound the wait from the consumer's own realm.
      let timer;
      let module;
      try {{
        const timeout = new Promise((resolve) => {{ timer = setTimeout(resolve, 10000); }});
        module = structuredClone(await Promise.race([entry.compiled, timeout]));
      }} finally {{
        clearTimeout(timer);
      }}
      if (!(module instanceof WebAssembly.Module)) continue;
      window.__bpSolidCraftModule = {{ key, compiled: Promise.resolve(module) }};
      return module;
    }} catch {{
      // Cross-origin sibling, failed download, navigation or no module cloning.
    }}
  }}
  const compiled = WebAssembly.compileStreaming(fetchWasmWithProgress());
  window.__bpSolidCraftModule = {{ key, compiled }};
  try {{
    return await compiled;
  }} catch (error) {{
    delete window.__bpSolidCraftModule;
    throw error;
  }}
}}

function sliceView(view) {{
  return new Uint8Array(view.buffer, view.byteOffset, view.byteLength).slice();
}}

function normalizeWriteChunk(chunk) {{
  if (ArrayBuffer.isView(chunk)) {{
    if (chunk.byteOffset !== 0 || chunk.byteLength !== chunk.buffer.byteLength) {{
      return sliceView(chunk);
    }}
    return chunk;
  }}
  if (chunk && typeof chunk === "object" && ArrayBuffer.isView(chunk.data)) {{
    const d = chunk.data;
    if (d.byteOffset !== 0 || d.byteLength !== d.buffer.byteLength) {{
      return Object.assign({{}}, chunk, {{ data: sliceView(d) }});
    }}
  }}
  return chunk;
}}

// iOS WebKit's FileSystemWritableFileStream.write ignores ArrayBufferView.byteOffset/byteLength
// and writes the entire backing 100+ MB WASM heap ArrayBuffer unless sliced to a tight buffer.
function patchWritableProto(proto) {{
  if (!proto || typeof proto.write !== "function" || proto.__bpSlicePatched) return;
  const origWrite = proto.write;
  proto.write = function (data) {{
    return origWrite.call(this, normalizeWriteChunk(data));
  }};
  proto.__bpSlicePatched = true;
}}

if (typeof FileSystemWritableFileStream === "function") {{
  patchWritableProto(FileSystemWritableFileStream.prototype);
}}
if (typeof FileSystemFileHandle === "function" && typeof FileSystemFileHandle.prototype?.createWritable === "function") {{
  const origCreateWritable = FileSystemFileHandle.prototype.createWritable;
  FileSystemFileHandle.prototype.createWritable = async function (...args) {{
    const writable = await origCreateWritable.apply(this, args);
    try {{ patchWritableProto(Object.getPrototypeOf(writable)); }} catch {{}}
    return writable;
  }};
}}

(async () => {{
  const stagedParts = [];
  const cleanupParts = () => Promise.all(stagedParts.splice(0).map(removeBridgeFile));
  const onHide = (ev) => {{ if (!ev.persisted) void cleanupParts(); }};
  window.addEventListener("pagehide", onHide);
  const t0 = performance.now();
  try {{
    const caps = {{
      isSecureContext: Boolean(window.isSecureContext),
      hasWebGPU: Boolean(navigator.gpu),
      hasOPFS: Boolean(navigator.storage && typeof navigator.storage.getDirectory === "function"),
      hasWorker: typeof Worker === "function",
    }};
    notifyHost({{ type: "bp:solidcraft:diag", level: "caps", message: JSON.stringify(caps) }});
    // Start the engine download alongside staging, as the former preload did.
    // Observe failures immediately, then surface them at the usual init stage.
    const engine = Promise.all([import(JS_ENTRY), engineInput()]);
    engine.catch(() => {{}});
    seedPrefs(initialTheme);
    await clearBridgeFiles();

    let stagedName = "";
    let warning = "";
    let preloadError = "";
    if (currentThread && currentPath) {{
      reportStage("fetch", baseOf(currentPath));
      try {{
        let bytes = await fetchProjectFile(currentThread, currentPath);
        if (extOf(currentPath) === ".stpx") {{
          bytes = await stageStepXml(bytes, currentPath, `bp-active-${{Date.now()}}-${{INSTANCE_ID}}-`, async (temp, file) => {{
            const part = await fetchProjectFile(currentThread, file);
            stagedParts.push(temp);
            await writeBridgeFile(temp, part);
          }}, message => {{ warning = message; console.warn(message); }});
        }}
        stagedName = await stageProjectFile(currentPath, bytes);
        let links = [];
        try {{ links = JSON.parse(params.get("links") || "[]"); }} catch {{ links = []; }}
        await stageLinkedFiles(currentThread, stagedName === baseOf(currentPath) ? stagedName : "", links);
      }} catch (err) {{
        preloadError = err instanceof Error ? err.message : String(err);
      }}
    }}

    reportStage("engine");
    const [mod, input] = await engine;
    reportStage("init");
    const wasm = await mod.default({{ module_or_path: input }});
    window.wasmBindings = mod;
    window.dispatchEvent(new CustomEvent("TrunkApplicationStarted", {{ detail: {{ wasm }} }}));
    let api;
    try {{
      api = await waitForApi();
    }} catch (err) {{
      // Navigation can tear down this context before finally runs.
      await cleanupParts();
      if (tryWebGLFallback(err.message)) return;
      throw err;
    }}
    await applyEmbeddedPrefs(api, initialTheme);
    if (stagedName) {{
      reportStage("open", baseOf(currentPath));
      await openStagedOpfs(api, stagedName, 15000);
      await api.request("ui.view", {{ view: "fit", animate: false }}).catch(() => {{}});
      if (stagedName.startsWith("bp-active-")) await removeBridgeFile(stagedName);
    }} else if (preloadError) {{
      notifyHost({{ type: "bp:solidcraft:error", op: "open", error: preloadError }});
    }}
    if (stagedName) await noteShown(api);
    booted = true;
    notifyHost({{
      type: "bp:solidcraft:ready",
      thread: currentThread,
      path: currentPath,
      warning,
      loadMs: Math.round(performance.now() - t0),
    }});
  }} catch (err) {{
    // A damaged engine can have the right length. Give the next open a fresh download.
    try {{ window.caches?.delete("bp-solidcraft-engine").catch(() => {{}}); }} catch {{}}
    notifyHost({{
      type: "bp:solidcraft:error",
      op: "boot",
      error: err instanceof Error ? err.message : String(err),
    }});
  }} finally {{
    window.removeEventListener("pagehide", onHide);
    await cleanupParts();
  }}
}})();
"#
    )
}

// ---- HTTP serving & save-back ---------------------------------------------------------------------------------------------------

fn mime_for(rel: &str) -> (&'static str, bool) {
    let lower = rel.to_ascii_lowercase();
    if lower.ends_with(".wasm") {
        ("application/wasm", true)
    } else if lower.ends_with(".js") || lower.ends_with(".mjs") {
        ("application/javascript; charset=utf-8", true)
    } else if lower.ends_with(".css") {
        ("text/css; charset=utf-8", true)
    } else if lower.ends_with(".html") {
        ("text/html; charset=utf-8", false)
    } else if lower.ends_with(".svg") {
        ("image/svg+xml", true)
    } else if lower.ends_with(".png") {
        ("image/png", true)
    } else if lower.ends_with(".ttf") {
        ("font/ttf", true)
    } else if lower.ends_with(".otf") {
        ("font/otf", true)
    } else if lower.ends_with(".woff2") {
        ("font/woff2", true)
    } else if lower.ends_with(".json") || lower.ends_with(".webmanifest") {
        ("application/json; charset=utf-8", false)
    } else if lower.ends_with(".txt") || lower.ends_with(".md") {
        ("text/plain; charset=utf-8", false)
    } else {
        ("application/octet-stream", false)
    }
}

async fn write_http_text<W: AsyncWrite + Unpin>(
    w: &mut W,
    status: &str,
    ctype: &str,
    extra: &str,
    body: &[u8],
    head_only: bool,
) -> std::io::Result<()> {
    let payload = if head_only { &[][..] } else { body };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: private, no-store\r\nConnection: close\r\n{SC_WEB_SECURITY_HEADERS}{extra}\r\n",
        body.len()
    );
    w.write_all(head.as_bytes()).await?;
    if !payload.is_empty() {
        w.write_all(payload).await?;
    }
    w.flush().await
}

pub(crate) fn accepts_gzip(req: &Req) -> bool {
    req.header("accept-encoding").split(',').any(|part| {
        let mut tokens = part.trim().split(';');
        let Some(enc) = tokens.next().map(str::trim) else {
            return false;
        };
        if !enc.eq_ignore_ascii_case("gzip") {
            return false;
        }
        !tokens.any(|param| {
            param
                .trim()
                .strip_prefix("q=")
                .or_else(|| param.trim().strip_prefix("Q="))
                .and_then(|q| q.trim().parse::<f32>().ok())
                .is_some_and(|v| v <= 0.0)
        })
    })
}

fn gzip_eligible(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    lower.ends_with(".wasm")
        || lower.ends_with(".js")
        || lower.ends_with(".mjs")
        || lower.ends_with(".css")
        || lower.ends_with(".svg")
}

fn gz_locks() -> &'static Mutex<HashMap<PathBuf, Arc<Mutex<()>>>> {
    static MAP: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    MAP.get_or_init(Default::default)
}

fn ensure_gzip(
    cache_dir: &Path,
    src: &Path,
    version: &str,
    rel: &str,
    raw_len: u64,
    mtime: u128,
) -> Option<(PathBuf, u64)> {
    let safe_key: String = rel
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let out = cache_dir
        .join(version)
        .join(format!("{safe_key}.{raw_len}.{mtime}.gz"));
    if let Ok(m) = std::fs::metadata(&out) {
        if m.len() > 0 {
            return Some((out, m.len()));
        }
    }
    let lock = {
        let mut map = gz_locks().lock().unwrap();
        map.entry(out.clone())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    };
    let _guard = lock.lock().unwrap();
    if let Ok(m) = std::fs::metadata(&out) {
        if m.len() > 0 {
            return Some((out, m.len()));
        }
    }
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).ok()?;
    }
    let tmp = cache_dir
        .join(version)
        .join(format!(".{safe_key}.{}.tmp", std::process::id()));
    let mut input = std::fs::File::open(src).ok()?;
    let tmp_file = std::fs::File::create(&tmp).ok()?;
    let mut enc = flate2::write::GzEncoder::new(
        std::io::BufWriter::new(tmp_file),
        flate2::Compression::new(4),
    );
    if std::io::copy(&mut input, &mut enc).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    let Ok(writer) = enc.finish() else {
        let _ = std::fs::remove_file(&tmp);
        return None;
    };
    if std::io::Write::flush(&mut { writer }).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    if std::fs::rename(&tmp, &out).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    let gz_len = std::fs::metadata(&out).ok()?.len();
    (gz_len > 0).then_some((out, gz_len))
}

/// Returns a `Set-Cookie: bp_token=...` header when the request authenticated via `Authorization: Bearer`
/// (and does not already send a matching `bp_token` cookie), so embedded WebViews get subresource/fetch cookies.
pub fn cookie_bootstrap_header(req: &Req) -> String {
    let Some(tok) = crate::auth::Auth::bearer(req) else {
        return String::new();
    };
    if !tok
        .bytes()
        .all(|b| (0x21..=0x7e).contains(&b) && b != b';' && b != b',')
    {
        return String::new();
    }
    if crate::auth::Auth::bp_token_cookie(req) == Some(tok) {
        return String::new();
    }
    let secure = if req.header("x-forwarded-proto").eq_ignore_ascii_case("https") {
        "; Secure"
    } else {
        ""
    };
    format!("Set-Cookie: bp_token={tok}; Path=/; HttpOnly; SameSite=Strict{secure}\r\n")
}

/// Streams `/solidcraft-web` and `/solidcraft-web/*` directly off disk (so the full `.wasm` is never buffered in RAM).
pub async fn serve_asset<W: AsyncWrite + Unpin>(
    hub: &Arc<Hub>,
    w: &mut W,
    req: &Req,
) -> std::io::Result<()> {
    serve_asset_with(hub, w, req, "").await
}

pub async fn serve_asset_with<W: AsyncWrite + Unpin>(
    hub: &Arc<Hub>,
    w: &mut W,
    req: &Req,
    extra_headers: &str,
) -> std::io::Result<()> {
    let head_only = req.method == "HEAD";
    if req.method != "GET" && !head_only {
        return write_http_text(
            w,
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            "",
            b"GET or HEAD only",
            false,
        )
        .await;
    }
    let route = req.route();
    if route == "/solidcraft-web" {
        let query = req
            .target
            .split_once('?')
            .map(|(_, q)| format!("?{q}"))
            .unwrap_or_default();
        let head = format!(
            "HTTP/1.1 302 Found\r\nLocation: /solidcraft-web/{query}\r\nContent-Length: 0\r\nCache-Control: private, no-store\r\nConnection: close\r\n{SC_WEB_SECURITY_HEADERS}{extra_headers}\r\n"
        );
        w.write_all(head.as_bytes()).await?;
        return w.flush().await;
    }
    let home = hub.cfg.home.clone();
    // The page requests its hashed JS, worker and WASM separately. Once a
    // page has been served keep its asset tree stable until hub restart.
    let Some(bundle) = tokio::task::spawn_blocking(move || serving_bundle(&home))
        .await
        .ok()
        .flatten()
    else {
        return write_http_text(
            w,
            "404 Not Found",
            "text/plain; charset=utf-8",
            "",
            b"SolidCraft Web is not installed on this hub",
            head_only,
        )
        .await;
    };
    let rel = route.strip_prefix("/solidcraft-web/").unwrap_or("");
    if rel.is_empty() || rel == "index.html" {
        let html = render_index_html(&bundle);
        return write_http_text(
            w,
            "200 OK",
            "text/html; charset=utf-8",
            extra_headers,
            html.as_bytes(),
            head_only,
        )
        .await;
    }
    if rel == "bp-boot.js" {
        let js = render_boot_js(&bundle);
        return write_http_text(
            w,
            "200 OK",
            "application/javascript; charset=utf-8",
            "",
            js.as_bytes(),
            head_only,
        )
        .await;
    }
    if rel == "sw.js" {
        return write_http_text(
            w,
            "404 Not Found",
            "text/plain; charset=utf-8",
            "",
            b"not found",
            head_only,
        )
        .await;
    }
    if !fm::files_safe(rel) || rel.split('/').any(|p| p.starts_with('.')) {
        return write_http_text(
            w,
            "400 Bad Request",
            "text/plain; charset=utf-8",
            "",
            b"invalid asset path",
            head_only,
        )
        .await;
    }
    let dir = bundle.dir.clone();
    let rel_owned = rel.to_string();
    let want_gz = gzip_eligible(rel) && accepts_gzip(req);
    let cache_dir = web_parent(&hub.cfg.home).join(".gz-cache");
    let found = tokio::task::spawn_blocking(move || -> Option<(PathBuf, u64, u64, String, bool)> {
        let real = fm::contained(&dir, &rel_owned)?;
        let root_real = crate::plat::fs::canonicalize(&dir).ok()?;
        if !real.starts_with(&root_real) {
            return None;
        }
        let lm = std::fs::symlink_metadata(&real).ok()?;
        if !lm.file_type().is_file() {
            return None;
        }
        let raw_len = lm.len();
        let mtime = lm
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        if want_gz {
            if let Some((gz_path, gz_len)) =
                ensure_gzip(&cache_dir, &real, &bundle.version, &rel_owned, raw_len, mtime)
            {
                let etag = format!("\"sc-{}-{raw_len}-{mtime}-gz\"", bundle.version);
                return Some((gz_path, gz_len, raw_len, etag, true));
            }
        }
        let etag = format!("\"sc-{}-{raw_len}-{mtime}\"", bundle.version);
        Some((real, raw_len, raw_len, etag, false))
    })
    .await
    .ok()
    .flatten();
    let Some((real, len, raw_len, etag, is_gz)) = found else {
        return write_http_text(
            w,
            "404 Not Found",
            "text/plain; charset=utf-8",
            "",
            b"not found",
            head_only,
        )
        .await;
    };
    let (ctype, immutable) = mime_for(rel);
    let cache = if immutable {
        "Cache-Control: private, max-age=31536000, immutable\r\n"
    } else {
        "Cache-Control: private, no-cache\r\n"
    };
    let enc_hdr = if is_gz {
        "Content-Encoding: gzip\r\nVary: Accept-Encoding\r\n"
    } else {
        ""
    };
    let raw_len_hdr = format!("X-Uncompressed-Length: {raw_len}\r\n");
    if req.header("if-none-match").trim() == etag {
        let vary_hdr = if is_gz { "Vary: Accept-Encoding\r\n" } else { "" };
        let head = format!(
            "HTTP/1.1 304 Not Modified\r\nETag: {etag}\r\n{cache}{vary_hdr}{raw_len_hdr}Connection: close\r\n{SC_WEB_SECURITY_HEADERS}\r\n"
        );
        w.write_all(head.as_bytes()).await?;
        return w.flush().await;
    }
    let mut file = match tokio::fs::File::open(&real).await {
        Ok(f) => f,
        Err(_) => {
            return write_http_text(
                w,
                "404 Not Found",
                "text/plain; charset=utf-8",
                "",
                b"not found",
                head_only,
            )
            .await
        }
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {len}\r\nETag: {etag}\r\n{cache}{enc_hdr}{raw_len_hdr}Connection: close\r\n{SC_WEB_SECURITY_HEADERS}\r\n"
    );
    w.write_all(head.as_bytes()).await?;
    if !head_only && len > 0 {
        let mut buf = vec![0u8; 64 * 1024];
        let mut left = len;
        while left > 0 {
            let take = left.min(buf.len() as u64) as usize;
            let n = file.read(&mut buf[..take]).await?;
            if n == 0 {
                break;
            }
            w.write_all(&buf[..n]).await?;
            left -= n as u64;
        }
    }
    w.flush().await
}

fn save_reply(status: &'static str, v: Value) -> HttpReply {
    HttpReply {
        status,
        ctype: "application/json".into(),
        extra: format!("Cache-Control: private, no-store\r\n{SC_WEB_SECURITY_HEADERS}"),
        body: v.to_string().into_bytes(),
    }
}

/// Saves edited CAD bytes back to `<design_root>/<path>` with `BACKPLANE_COPY`, path containment,
/// CAD extension check, and `Agents::files_write_guard`.
pub async fn handle_save(hub: &Arc<Hub>, req: &Req, body: Vec<u8>) -> HttpReply {
    let ag = crate::agents::handle();
    handle_save_with(hub, ag.as_ref(), req, body).await
}

pub(crate) async fn handle_save_with(
    hub: &Arc<Hub>,
    ag: Option<&Arc<crate::agents::Agents>>,
    req: &Req,
    body: Vec<u8>,
) -> HttpReply {
    if crate::copy::on() {
        return save_reply(
            "403 Forbidden",
            json!({"ok": false, "error": crate::copy::HOME_ONLY}),
        );
    }
    if body.is_empty() {
        return save_reply(
            "400 Bad Request",
            json!({"ok": false, "error": "empty CAD payload"}),
        );
    }
    if body.len() > ops::MAX_WRITE {
        return save_reply(
            "413 Payload Too Large",
            json!({"ok": false, "error": format!("file exceeds {} MB limit", ops::MAX_WRITE >> 20)}),
        );
    }
    let thread = fm::from_uri(&req.param("thread"));
    let rel = fm::from_uri(&req.param("path"));
    if thread.is_empty() || rel.is_empty() || !fm::files_safe(&rel) {
        return save_reply(
            "400 Bad Request",
            json!({"ok": false, "error": "that path is not in this project"}),
        );
    }
    let last = fm::last(&rel).to_string();
    let parent_rel = fm::parent(&rel);
    if !ops::plain_name(&last)
        || parent_rel.split('/').any(|p| p.starts_with('.'))
        || ops::zip_within(&rel)
        || !super::is_cad(&rel) || super::is_packed_step(&rel) || rel.to_ascii_lowercase().ends_with(".stpx")
    {
        return save_reply(
            "400 Bad Request",
            json!({"ok": false, "error": "that file is not an editable CAD path"}),
        );
    }
    let Some(raw_root) = crate::files::root_of(hub, &thread).await else {
        return save_reply(
            "404 Not Found",
            json!({"ok": false, "error": "no such thread"}),
        );
    };
    let root = PathBuf::from(crate::files::kicad::canonical::design_root(
        &raw_root.to_string_lossy(),
    ));
    if let Some(ag) = ag {
        if let Err(why) = ag.files_write_guard(&thread, &[&rel]).await {
            return save_reply("403 Forbidden", json!({"ok": false, "error": why}));
        }
    }
    // Use the same lock order as remote pushes. A browser save must not race a script's
    // temporary changes or leave the next headless edit working from an old .sc file.
    let written = [root.join(&rel)];
    let cad = match crate::agents::solidcad::get() {
        Some(cad) => cad.lock_external(&root).await,
        None => None,
    };
    if let Some(session) = &cad {
        if session.unsaved_for(&written).await.is_some() {
            return save_reply("409 Conflict", json!({"ok":false, "error":"SolidCraft is busy or has unsaved changes. Save them before retrying."}));
        }
    }
    let project = root.to_string_lossy().into_owned();
    let size = body.len();
    let rel_clone = rel.clone();
    let rel_check = rel.clone();
    let write_res = tokio::task::spawn_blocking(move || -> Result<(), String> {
        let dir = fm::contained(&root, &parent_rel).ok_or_else(|| "folder is not in this project".to_string())?;
        let root_real = crate::plat::fs::canonicalize(&root).map_err(|_| "project folder unavailable".to_string())?;
        if !dir.starts_with(&root_real) {
            return Err("that path is not in this project".into());
        }
        let target = dir.join(&last);
        if let Ok(lm) = std::fs::symlink_metadata(&target) {
            if !lm.file_type().is_file() {
                return Err("target is not a regular file".into());
            }
        } else {
            fm::check_win_path(&rel_check)?;
        }
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let tmp = dir.join(format!(".bp-sc-save-{}-{nonce}", std::process::id()));
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        let write_ok = std::io::Write::write_all(&mut f, &body).and_then(|()| f.sync_all());
        drop(f);
        if let Err(e) = write_ok {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        if let Err(e) = crate::plat::fs::rename(&tmp, &target) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        Ok(())
    })
    .await;
    match write_res {
        Ok(Ok(())) => {
            if let Some(session) = cad { session.reload_written(&written).await; }
            super::catalog::forget(&project);
            let _ = super::embed::refresh_if_changed(hub, &project, &written[0].to_string_lossy()).await;
            save_reply("200 OK", json!({"ok": true, "path": rel_clone, "size": size}))
        }
        Ok(Err(why)) => save_reply("403 Forbidden", json!({"ok": false, "error": why})),
        Err(_) => save_reply(
            "500 Internal Server Error",
            json!({"ok": false, "error": "cannot write file"}),
        ),
    }
}

// ---- RPC handler ----------------------------------------------------------------------------------------------------------------

pub struct WebRpc;

impl RpcHandler for WebRpc {
    fn methods(&self) -> &'static [&'static str] {
        &["solidcraft.web.status", "solidcraft.web.install"]
    }
    fn call<'a>(
        &'a self,
        hub: &'a Arc<Hub>,
        _who: &'a Caller,
        id: &'a Value,
        method: &'a str,
        p: &'a Value,
    ) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            match method {
                "solidcraft.web.status" => {
                    let home = hub.cfg.home.clone();
                    let v = tokio::task::spawn_blocking(move || status_json(&home))
                        .await
                        .unwrap_or_else(|_| json!({"installed": false}));
                    vec![json!({"t": "reply", "id": id, "ok": true, "result": v})]
                }
                "solidcraft.web.install" => {
                    let consent = p["consent"].as_bool().unwrap_or(false);
                    match install(hub, consent).await {
                        Ok(v) => vec![json!({"t": "reply", "id": id, "ok": true, "result": v})],
                        Err(why) => vec![json!({"t": "reply", "id": id, "ok": false, "error": why})],
                    }
                }
                _ => vec![json!({"t": "reply", "id": id, "ok": false, "error": "unknown method"})],
            }
        })
    }
}

pub fn start(hub: &Arc<Hub>) {
    hub.register_rpc(Arc::new(WebRpc));
    let hub = hub.clone();
    tokio::spawn(async move { publish(&hub).await; });
}

pub(crate) async fn upgrade(hub: &Arc<Hub>) {
    let home = hub.cfg.home.clone();
    if running(&home) || std::env::var_os("BACKPLANE_SOLIDCRAFT_WEB").is_some_and(|v| !v.is_empty()) { return }
    let old = tokio::task::spawn_blocking(move || needs_upgrade(find(&home).as_ref(), WEB_PIN.version)).await;
    if matches!(old, Ok(true)) { let _ = install(hub, true).await; }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{agents::Agents, hub::Cfg, presenter::Canned};

    fn make_bundle(dir: &Path) {
        std::fs::create_dir_all(dir.join("fonts")).unwrap();
        std::fs::write(dir.join("index.html"), "<html></html>").unwrap();
        std::fs::write(dir.join("solidcraft-web-abc123.js"), "export default async function(){}").unwrap();
        std::fs::write(dir.join("solidcraft-web-abc123_bg.wasm"), b"\x00asm\x01\x00\x00\x00").unwrap();
        std::fs::write(dir.join("loading-111.css"), "body{}").unwrap();
        std::fs::write(dir.join("loading-logo.svg"), "<svg></svg>").unwrap();
        std::fs::write(dir.join("sw.js"), "// upstream sw").unwrap();
    }

    #[tokio::test]
    async fn serve_asset_streams_wasm_with_mime_and_blocks_traversal_and_sw() {
        let d = crate::plat::tmp::dir("sc-web-serve");
        let home = d.join("home");
        let bundle_dir = web_parent(&home).join(WEB_PIN.version);
        make_bundle(&bundle_dir);
        let worker_hash = "c0683560cb48ff374ffb63ed8fd299e9f564acf5659db19c2c5edc9469457cc0";
        let worker_dir = bundle_dir.join("workers").join(worker_hash);
        std::fs::create_dir_all(&worker_dir).unwrap();
        std::fs::write(worker_dir.join("solidcraft-compute-worker_loader.js"), "import init from './solidcraft-compute-worker.js';await init();").unwrap();
        std::fs::write(worker_dir.join("solidcraft-compute-worker.js"), "export default async function(){}").unwrap();
        std::fs::write(worker_dir.join("solidcraft-compute-worker_bg.wasm"), b"\x00asm\x01\x00\x00\x00").unwrap();
        let hub = Hub::start(
            Cfg { home: home.clone(), version: "0.1".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();

        let ask = |target: String, hdrs: Vec<(String, String)>, extra: String| {
            let hub = hub.clone();
            async move {
                let (mut client, mut server) = tokio::io::duplex(64 * 1024);
                let req = Req::new("GET", &target, hdrs);
                let srv = tokio::spawn(async move { serve_asset_with(&hub, &mut server, &req, &extra).await });
                let mut resp = Vec::new();
                client.read_to_end(&mut resp).await.unwrap();
                srv.await.unwrap().unwrap();
                resp
            }
        };

        let r302 = String::from_utf8_lossy(&ask("/solidcraft-web?thread=t1".into(), vec![], String::new()).await).into_owned();
        assert!(r302.starts_with("HTTP/1.1 302 Found") && r302.contains("Location: /solidcraft-web/?thread=t1"));
        assert!(!r302.contains("Set-Cookie:"));

        let bearer_req = Req::new("GET", "/solidcraft-web/?thread=t1", vec![
            ("Authorization".into(), "Bearer tok123".into()),
            ("X-Forwarded-Proto".into(), "https".into()),
        ]);
        let boot_cookie = cookie_bootstrap_header(&bearer_req);
        assert_eq!(boot_cookie, "Set-Cookie: bp_token=tok123; Path=/; HttpOnly; SameSite=Strict; Secure\r\n");
        let index_with_cookie = String::from_utf8_lossy(&ask("/solidcraft-web/?thread=t1".into(), vec![], boot_cookie.clone()).await).into_owned();
        assert!(index_with_cookie.starts_with("HTTP/1.1 200 OK") && index_with_cookie.contains(&boot_cookie));
        let r302_with_cookie = String::from_utf8_lossy(&ask("/solidcraft-web?thread=t1".into(), vec![], boot_cookie.clone()).await).into_owned();
        assert!(r302_with_cookie.starts_with("HTTP/1.1 302 Found") && r302_with_cookie.contains(&boot_cookie));

        // Unsafe characters in Bearer token must not produce a Set-Cookie header; matching cookie skips re-issue.
        assert_eq!(cookie_bootstrap_header(&Req::new("GET", "/solidcraft-web/", vec![("Authorization".into(), "Bearer bad;token".into())])), "");
        assert_eq!(cookie_bootstrap_header(&Req::new("GET", "/solidcraft-web/", vec![("Authorization".into(), "Bearer tok123".into()), ("Cookie".into(), "bp_token=tok123".into())])), "");

        let index = String::from_utf8_lossy(&ask("/solidcraft-web/?thread=t1".into(), vec![], String::new()).await).into_owned();
        assert!(index.starts_with("HTTP/1.1 200 OK") && index.contains("solidcraft-web-abc123.js") && index.contains("bp-boot.js") && !index.contains("solidcraft.io"));
        let boot = String::from_utf8_lossy(&ask("/solidcraft-web/bp-boot.js".into(), vec![], String::new()).await).into_owned();
        assert!(boot.starts_with("HTTP/1.1 200 OK") && boot.contains("solidcraft-web-abc123_bg.wasm") && boot.contains("waitForExportedBytes"));

        assert!(boot.contains("payload?.ok !== true || payload.path !== currentPath || payload.size !== bytes.byteLength"));

        let wasm_raw = ask("/solidcraft-web/solidcraft-web-abc123_bg.wasm".into(), vec![], String::new()).await;
        let split = wasm_raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let wasm_head = String::from_utf8_lossy(&wasm_raw[..split]);
        assert!(wasm_head.starts_with("HTTP/1.1 200 OK"), "{wasm_head}");
        assert!(wasm_head.contains("Content-Type: application/wasm"), "{wasm_head}");
        assert!(wasm_head.contains("X-Uncompressed-Length: 8\r\n"), "{wasm_head}");
        assert!(!wasm_head.contains("Content-Encoding: gzip"), "{wasm_head}");
        assert_eq!(&wasm_raw[split + 4..], b"\x00asm\x01\x00\x00\x00");

        let etag = wasm_head.lines().find_map(|l| l.strip_prefix("ETag: ")).unwrap().trim().to_string();
        let r304 = String::from_utf8_lossy(&ask("/solidcraft-web/solidcraft-web-abc123_bg.wasm".into(), vec![("If-None-Match".into(), etag)], String::new()).await).into_owned();
        assert!(r304.starts_with("HTTP/1.1 304 Not Modified"), "{r304}");

        let wasm_gz = ask(
            "/solidcraft-web/solidcraft-web-abc123_bg.wasm".into(),
            vec![("Accept-Encoding".into(), "gzip, deflate, br".into())],
            String::new(),
        )
        .await;
        let gz_split = wasm_gz.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let gz_head = String::from_utf8_lossy(&wasm_gz[..gz_split]);
        assert!(gz_head.starts_with("HTTP/1.1 200 OK"), "{gz_head}");
        assert!(gz_head.contains("Content-Encoding: gzip\r\n"), "{gz_head}");
        assert!(gz_head.contains("Vary: Accept-Encoding\r\n"), "{gz_head}");
        assert!(gz_head.contains("X-Uncompressed-Length: 8\r\n"), "{gz_head}");
        let mut dec = flate2::read::GzDecoder::new(&wasm_gz[gz_split + 4..]);
        let mut plain = Vec::new();
        std::io::Read::read_to_end(&mut dec, &mut plain).unwrap();
        assert_eq!(plain, b"\x00asm\x01\x00\x00\x00");

        let gz_etag = gz_head.lines().find_map(|l| l.strip_prefix("ETag: ")).unwrap().trim().to_string();
        assert!(gz_etag.contains("-gz\""), "{gz_etag}");
        let gz_304 = String::from_utf8_lossy(
            &ask(
                "/solidcraft-web/solidcraft-web-abc123_bg.wasm".into(),
                vec![
                    ("Accept-Encoding".into(), "gzip".into()),
                    ("If-None-Match".into(), gz_etag),
                ],
                String::new(),
            )
            .await,
        )
        .into_owned();
        assert!(gz_304.starts_with("HTTP/1.1 304 Not Modified"), "{gz_304}");

        assert!(String::from_utf8_lossy(&ask("/solidcraft-web/sw.js".into(), vec![], String::new()).await).starts_with("HTTP/1.1 404"));
        assert!(String::from_utf8_lossy(&ask("/solidcraft-web/../index.html".into(), vec![], String::new()).await).starts_with("HTTP/1.1 400"));

        let worker_loader = String::from_utf8_lossy(
            &ask(
                format!("/solidcraft-web/workers/{worker_hash}/solidcraft-compute-worker_loader.js"),
                vec![],
                String::new(),
            )
            .await,
        )
        .into_owned();
        assert!(worker_loader.starts_with("HTTP/1.1 200 OK"), "{worker_loader}");
        assert!(worker_loader.contains("Content-Type: application/javascript; charset=utf-8"), "{worker_loader}");
        let worker_js = String::from_utf8_lossy(
            &ask(
                format!("/solidcraft-web/workers/{worker_hash}/solidcraft-compute-worker.js"),
                vec![],
                String::new(),
            )
            .await,
        )
        .into_owned();
        assert!(worker_js.starts_with("HTTP/1.1 200 OK"), "{worker_js}");
        assert!(worker_js.contains("Content-Type: application/javascript; charset=utf-8"), "{worker_js}");
        let worker_wasm = ask(
            format!("/solidcraft-web/workers/{worker_hash}/solidcraft-compute-worker_bg.wasm"),
            vec![("Accept-Encoding".into(), "gzip".into())],
            String::new(),
        )
        .await;
        let ww_split = worker_wasm.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let ww_head = String::from_utf8_lossy(&worker_wasm[..ww_split]);
        assert!(ww_head.starts_with("HTTP/1.1 200 OK"), "{ww_head}");
        assert!(ww_head.contains("Content-Type: application/wasm"), "{ww_head}");
        assert!(ww_head.contains("Content-Encoding: gzip\r\n"), "{ww_head}");
        assert!(ww_head.contains("X-Uncompressed-Length: 8\r\n"), "{ww_head}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn handle_save_writes_atomically_and_obeys_write_guard() {
        let d = crate::plat::tmp::dir("sc-web-save");
        let (home, proj) = (d.join("home"), d.join("proj"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(proj.join("mech")).unwrap();
        std::fs::write(proj.join("mech/part.sc"), b"old").unwrap();
        let hub = Hub::start(
            Cfg { home: home.clone(), version: "0.1".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let ag = Agents::start(hub.clone()).await.unwrap();
        hub.commit_many(&[
            json!({"$": "ProjectCreated", "id": "p1", "title": "P", "root": proj, "at": 1}),
            json!({"$": "ThreadCreated", "id": "t1", "project": "p1", "title": "T", "env": "local", "branch": "", "worktree": "", "provider": "claude", "model": "", "at": 2}),
        ]).await.unwrap();

        let req = Req::new("POST", "/solidcraft-web/save?thread=t1&path=mech%2Fpart.sc", vec![]);
        let ok_rep = handle_save_with(&hub, Some(&ag), &req, b"new-sc-bytes".to_vec()).await;
        assert_eq!(ok_rep.status, "200 OK");
        assert_eq!(std::fs::read(proj.join("mech/part.sc")).unwrap(), b"new-sc-bytes");

        for file in ["part.STPX", "part.step.gz", "part.STPZ"] {
            let url = format!("/solidcraft-web/save?thread=t1&path=mech%2F{file}");
            let refused = handle_save_with(&hub, Some(&ag), &Req::new("POST", &url, vec![]), b"plain STEP".to_vec()).await;
            assert_eq!(refused.status, "400 Bad Request");
            assert!(!proj.join("mech").join(file).exists());
        }
        // Non-CAD extension & traversal refused
        let bad_ext = handle_save_with(&hub, Some(&ag), &Req::new("POST", "/solidcraft-web/save?thread=t1&path=run.sh", vec![]), b"echo".to_vec()).await;
        assert_eq!(bad_ext.status, "400 Bad Request");
        let bad_trav = handle_save_with(&hub, Some(&ag), &Req::new("POST", "/solidcraft-web/save?thread=t1&path=..%2Fescape.sc", vec![]), b"x".to_vec()).await;
        assert_eq!(bad_trav.status, "400 Bad Request");
        // Windows reserved filename refused on create
        let bad_win = handle_save_with(&hub, Some(&ag), &Req::new("POST", "/solidcraft-web/save?thread=t1&path=mech%2Faux.sc", vec![]), b"x".to_vec()).await;
        assert_ne!(bad_win.status, "200 OK");
        assert!(String::from_utf8_lossy(&bad_win.body).contains("AUX"), "{}", String::from_utf8_lossy(&bad_win.body));
        assert!(!proj.join("mech/aux.sc").exists());

        // Review mode blocks design write via files_write_guard
        ag.review_set("t1", true).await.unwrap();
        let rev_rep = handle_save_with(&hub, Some(&ag), &req, b"blocked".to_vec()).await;
        assert_eq!(rev_rep.status, "403 Forbidden");
        assert_eq!(std::fs::read(proj.join("mech/part.sc")).unwrap(), b"new-sc-bytes");
    }
}
