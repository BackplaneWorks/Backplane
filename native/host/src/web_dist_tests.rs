//! Gate test: fails when committed `web/dist` is stale against `web/src`, `assets/web/style.css`,
//! or `i18n/*.msg`. Runs in pure Rust without requiring `bun` on build/release machines.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("native/host sits two levels below repo root")
        .to_path_buf()
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn sha256_hex(path: &Path) -> String {
    let bytes = fs::read(path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    sha256_bytes(&bytes)
}

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            walk_files(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

#[test]
fn web_dist_is_fresh_and_meets_csp_and_size_budget() {
    let root = repo_root();
    let dist = root.join("web/dist");
    let manifest_path = dist.join("manifest.json");
    let manifest_raw = fs::read_to_string(&manifest_path)
        .expect("web/dist/manifest.json missing — run scripts/build-web.sh");
    let manifest: Value =
        serde_json::from_str(&manifest_raw).expect("web/dist/manifest.json must be valid JSON");

    // 1. Every recorded input must match its SHA-256 on disk.
    let inputs = manifest["inputs"]
        .as_object()
        .expect("manifest.inputs must be an object");
    assert!(!inputs.is_empty(), "manifest.inputs must not be empty");
    for (rel, expected) in inputs {
        let want = expected.as_str().expect("input hash must be a string");
        let full = root.join(rel);
        assert!(
            full.is_file(),
            "web/dist is stale: recorded input {rel} no longer exists (run scripts/build-web.sh)"
        );
        let got = sha256_hex(&full);
        assert_eq!(
            got, want,
            "web/dist is stale: {rel} changed since last build (run scripts/build-web.sh)"
        );
    }

    // 1b. Shared CSS base tokens (assets/web/style.css before its first button state: web/build.ts extractBaseTokens) must match.
    let style_raw = fs::read_to_string(root.join("assets/web/style.css"))
        .expect("missing assets/web/style.css");
    let tokens_block: String = style_raw
        .lines()
        .take_while(|l| !l.starts_with("button:hover"))
        .collect::<Vec<_>>()
        .join("\n");
    let want_tokens = manifest["styleTokensSha256"]
        .as_str()
        .expect("manifest.styleTokensSha256 must be a string");
    assert_eq!(
        sha256_bytes(tokens_block.as_bytes()),
        want_tokens,
        "web/dist is stale: assets/web/style.css base tokens changed (run scripts/build-web.sh)"
    );

    // 1c. Filtered i18n subset for keys used by web/src must match i18n/{en,es,ja}.msg.
    let i18n_keys: Vec<&str> = manifest["i18nKeys"]
        .as_array()
        .expect("manifest.i18nKeys must be an array")
        .iter()
        .map(|v| v.as_str().expect("i18n key must be a string"))
        .collect();
    let mut catalogs = serde_json::Map::new();
    for lang in ["en", "es", "ja"] {
        let mut parsed = std::collections::HashMap::<String, String>::new();
        if let Ok(raw) = fs::read_to_string(root.join(format!("i18n/{lang}.msg"))) {
            for line in raw.lines() {
                let t = line.trim();
                if t.is_empty() || t.starts_with('#') {
                    continue;
                }
                if let Some((k, v)) = t.split_once('=') {
                    let k = k.trim();
                    if !k.is_empty() {
                        parsed.insert(k.to_string(), v.trim().to_string());
                    }
                }
            }
        }
        let mut filtered = serde_json::Map::new();
        for k in &i18n_keys {
            if let Some(v) = parsed.get(*k) {
                filtered.insert((*k).to_string(), Value::String(v.clone()));
            }
        }
        catalogs.insert(lang.to_string(), Value::Object(filtered));
    }
    let i18n_source = format!(
        "export const CATALOGS: Record<string, Record<string, string>> = {};\n",
        serde_json::to_string(&Value::Object(catalogs)).unwrap()
    );
    let want_i18n = manifest["i18nSubsetSha256"]
        .as_str()
        .expect("manifest.i18nSubsetSha256 must be a string");
    assert_eq!(
        sha256_bytes(i18n_source.as_bytes()),
        want_i18n,
        "web/dist is stale: web i18n keys changed in i18n/*.msg (run scripts/build-web.sh)"
    );

    // 2. Every file under web/src/** and web/vendor/** must be recorded in manifest.inputs.
    let mut src_files = Vec::new();
    walk_files(&root.join("web/src"), &mut src_files);
    walk_files(&root.join("web/vendor"), &mut src_files);
    for full in src_files {
        let rel = full
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        assert!(
            inputs.contains_key(&rel),
            "web/dist is stale: new source/vendor file {rel} is not in web/dist/manifest.json (run scripts/build-web.sh)"
        );
    }
    assert!(
        inputs.contains_key("web/build.ts"),
        "web/dist/manifest.json must record web/build.ts so build-time rewrites cannot drift"
    );

    // 3. Every recorded output must exist in web/dist and match its SHA-256, with no extra files.
    let outputs = manifest["outputs"]
        .as_object()
        .expect("manifest.outputs must be an object");
    let mut dist_files = Vec::new();
    walk_files(&dist, &mut dist_files);
    let mut actual_outputs = BTreeSet::new();
    for full in dist_files {
        let rel = full
            .strip_prefix(&dist)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if rel == "manifest.json" {
            continue;
        }
        actual_outputs.insert(rel);
    }
    for (rel, info) in outputs {
        let want = info["sha256"]
            .as_str()
            .expect("output sha256 must be a string");
        let full = dist.join(rel);
        assert!(
            full.is_file(),
            "web/dist missing recorded output {rel} (run scripts/build-web.sh)"
        );
        let got = sha256_hex(&full);
        assert_eq!(
            got, want,
            "web/dist output {rel} does not match manifest.json (run scripts/build-web.sh)"
        );
        assert!(actual_outputs.remove(rel));
    }
    assert!(
        actual_outputs.is_empty(),
        "unexpected unrecorded files in web/dist: {actual_outputs:?}"
    );

    // 4. Size budget: JS + CSS <= 455 KB gzipped: kept tight near what a page loads at its start (~450 KB),
    //    so that the next large part becomes a chunk too instead of filling the room.
    //    The Files editor (assets/editor.js: CodeMirror 6 and its merge view, imported only when a file is opened),
    //    the usage charts (assets/usage-chart.js, imported only when Settings, Accounts is opened),
    //    the cat lounge (assets/cat-lounge.js, imported only when its paw is pressed),
    //    the viewer pane (assets/viewer-pane.js, imported only when a pane is opened beside the thread),
    //    a phone's modes and marks over the design viewers (assets/mark-hand.js, imported when one of them opens on a phone)
    //    and the standalone Browser WASM app (assets/wasm.js + assets/wasm.css, loaded only by wasm.html) are not
    //    part of what a normal hub page loads; each has a budget of its own, so none grows unnoticed.
    let gz = manifest["totalAssetGzipBytes"]
        .as_u64()
        .expect("totalAssetGzipBytes must be a number");
    let editor = manifest["outputs"]["assets/editor.js"]["gzipBytes"].as_u64().unwrap_or(0);
    let kicad_editor = manifest["outputs"]["assets/kicad-editor.js"]["gzipBytes"].as_u64().unwrap_or(0);
    let solid3d = manifest["outputs"]["assets/solid3d.js"]["gzipBytes"].as_u64().unwrap_or(0);
    let wasm = manifest["outputs"]["assets/wasm.js"]["gzipBytes"].as_u64().unwrap_or(0)
        + manifest["outputs"]["assets/wasm.css"]["gzipBytes"].as_u64().unwrap_or(0);
    let charts = manifest["outputs"]["assets/usage-chart.js"]["gzipBytes"].as_u64().unwrap_or(0);
    let lounge = manifest["outputs"]["assets/cat-lounge.js"]["gzipBytes"].as_u64().unwrap_or(0);
    let viewer = manifest["outputs"]["assets/viewer-pane.js"]["gzipBytes"].as_u64().expect("the lazy viewer pane chunk");
    let viewer_css = manifest["outputs"]["assets/viewer-pane.css"]["gzipBytes"].as_u64().expect("the lazy viewer pane css");
    let mark_hand = manifest["outputs"]["assets/mark-hand.js"]["gzipBytes"].as_u64().expect("the lazy phone marks chunk");
    let settings = manifest["outputs"]["assets/settings.js"]["gzipBytes"].as_u64().expect("the lazy settings chunk");
    let mgmt = manifest["outputs"]["assets/mgmt.js"]["gzipBytes"].as_u64().expect("the lazy mgmt chunk");
    let swarm = manifest["outputs"]["assets/swarm.js"]["gzipBytes"].as_u64().expect("the lazy swarm chunk");
    let addproject = manifest["outputs"]["assets/addproject.js"]["gzipBytes"].as_u64().expect("the lazy addproject chunk");
    let onboard = manifest["outputs"]["assets/onboard.js"]["gzipBytes"].as_u64().expect("the lazy setup chunk");
    let usage = manifest["outputs"]["assets/usage-popover.js"]["gzipBytes"].as_u64().expect("the lazy usage panel chunk");
    let favorites = manifest["outputs"]["assets/favorite-models-menu.js"]["gzipBytes"].as_u64().expect("the lazy favorites chunk");
    let deck = manifest["outputs"]["assets/model-deck-sheet.js"]["gzipBytes"].as_u64().expect("the lazy phone model picker chunk");
    let i18n_es = manifest["outputs"]["assets/i18n-es.js"]["gzipBytes"].as_u64().expect("the es catalog");
    let i18n_ja = manifest["outputs"]["assets/i18n-ja.js"]["gzipBytes"].as_u64().expect("the ja catalog");
    assert!(
        gz - editor - kicad_editor - solid3d - wasm - charts - lounge - viewer - viewer_css - mark_hand - settings - mgmt - swarm - addproject - onboard - usage - favorites - deck - i18n_es - i18n_ja <= 365 * 1024,
        "web bundle exceeds the 365 KB gz budget: {} bytes (editor {editor}, kicad-editor {kicad_editor}, solid3d {solid3d}, wasm {wasm}, charts {charts}, lounge {lounge}, viewer {viewer}, viewer_css {viewer_css}, mark_hand {mark_hand}, settings {settings}, mgmt {mgmt}, swarm {swarm}, addproject {addproject}, onboard {onboard}, usage {usage}, favorites {favorites}, deck {deck}, i18n_es {i18n_es}, i18n_ja {i18n_ja})",
        gz - editor - kicad_editor - solid3d - wasm - charts - lounge - viewer - viewer_css - mark_hand - settings - mgmt - swarm - addproject - onboard - usage - favorites - deck - i18n_es - i18n_ja
    );
    assert!(viewer <= 84 * 1024, "the lazy viewer pane chunk exceeds its 84 KB gz budget: {viewer} bytes");
    assert!(viewer_css <= 14 * 1024, "the lazy viewer pane css exceeds its 14 KB gz budget: {viewer_css} bytes");
    assert!(mark_hand <= 12 * 1024, "the lazy phone marks chunk exceeds its 12 KB gz budget: {mark_hand} bytes");
    assert!(settings <= 52 * 1024, "the lazy settings chunk exceeds its 52 KB gz budget: {settings} bytes");
    assert!(mgmt <= 38 * 1024, "the lazy mgmt chunk exceeds its 38 KB gz budget: {mgmt} bytes");
    assert!(swarm <= 12 * 1024, "the lazy swarm chunk exceeds its 12 KB gz budget: {swarm} bytes");
    assert!(addproject <= 8 * 1024, "the lazy addproject chunk exceeds its 8 KB gz budget: {addproject} bytes");
    assert!(onboard <= 14 * 1024, "the lazy setup chunk exceeds its 14 KB gz budget: {onboard} bytes");
    assert!(usage <= 6 * 1024, "the lazy usage panel chunk exceeds its 6 KB gz budget: {usage} bytes");
    assert!(favorites <= 4 * 1024, "the lazy favorites chunk exceeds its 4 KB gz budget: {favorites} bytes");
    assert!(deck <= 10 * 1024, "the lazy phone model picker chunk exceeds its 10 KB gz budget: {deck} bytes");
    assert!(i18n_es <= 24 * 1024, "the es catalog exceeds its 24 KB gz budget: {i18n_es} bytes");
    assert!(i18n_ja <= 24 * 1024, "the ja catalog exceeds its 24 KB gz budget: {i18n_ja} bytes");
    assert!(lounge <= 15 * 1024, "the lazy cat lounge chunk exceeds its 15 KB gz budget: {lounge} bytes");
    assert!(charts <= 8 * 1024, "the lazy usage charts chunk exceeds its 8 KB gz budget: {charts} bytes");
    assert!(editor <= 320 * 1024, "the lazy Files editor chunk exceeds its 320 KB gz budget: {editor} bytes");
    assert!(kicad_editor <= 64 * 1024, "the lazy KiCad editor chunk exceeds its 64 KB gz budget: {kicad_editor} bytes");
    assert!(solid3d <= 32 * 1024, "the lazy Solid3D chunk exceeds its 32 KB gz budget: {solid3d} bytes");
    assert!(wasm <= 64 * 1024, "the standalone Browser WASM bundle exceeds its 64 KB gz budget: {wasm} bytes");

    // 5. S8 CSP guard: HTML shells must contain no inline scripts or inline style attributes.
    for html_name in ["index.html", "pair.html"] {
        let html = fs::read_to_string(dist.join(html_name))
            .unwrap_or_else(|e| panic!("missing {html_name}: {e}"));
        let lower = html.to_ascii_lowercase();
        assert!(
            !lower.contains("style="),
            "{html_name} must not contain inline style= attributes"
        );
        for chunk in lower.split("<script").skip(1) {
            let tag_end = chunk.find('>').expect("unclosed <script tag");
            let open_tag = &chunk[..tag_end];
            assert!(
                open_tag.contains("src="),
                "{html_name} must not contain inline <script> blocks"
            );
            let rest = &chunk[tag_end + 1..];
            let close = rest.find("</script>").expect("unclosed </script>");
            assert!(
                rest[..close].trim().is_empty(),
                "{html_name} <script> tag must have empty body"
            );
        }
    }

    // 6. S8 CSP guard for lazy terminal chunk: vendored xterm rewrite must leave no
    //    inline-style writes (`createElement("style")`, `setAttribute("style", ...)`,
    //    or `.style.cssText`) that strict `style-src 'self'` would block.
    let term_js = fs::read_to_string(dist.join("assets/terminal.js"))
        .expect("missing web/dist/assets/terminal.js");
    for forbidden in [
        "createElement(\"style\")",
        "createElement('style')",
        "setAttribute(\"style\"",
        "setAttribute('style'",
        ".style.cssText",
        "style=",
    ] {
        assert!(
            !term_js.contains(forbidden),
            "web/dist/assets/terminal.js must not contain CSP-blocked inline style pattern: {forbidden}"
        );
    }
}
