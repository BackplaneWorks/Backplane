//! Each checkpoint's stamp: a hash of the code its fold is made of (`src/fold_inputs.rs`). Done here so that only the numbers reach the binary, never the source.
#[path = "src/fold_inputs.rs"]
mod fold_inputs;
#[path = "../winres.rs"]
mod winres;
use std::{env, fs, path::Path};

fn write_if_changed(path: &Path, content: &str) {
    if fs::read_to_string(path).ok().as_deref() == Some(content) {
        return;
    }
    fs::write(path, content).unwrap();
}

// Build a separate executable. Embedding it keeps the hub and jail at the same
// revision in dev cuts and release archives. No runtime package or PATH lookup.
fn build_worker() {
    println!("cargo:rerun-if-changed=cm-jail");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux")
        || !matches!(env::var("CARGO_CFG_TARGET_ARCH").as_deref(), Ok("x86_64" | "aarch64"))
    {
        return;
    }
    let out = std::path::PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let bridge = fs::read_to_string("cm-jail/bridge.js").unwrap();
    write_if_changed(&out.join("bridge.h"), &format!("{bridge:?}"));
    let mut cc = cc::Build::new();
    let status = cc.opt_level(2).debug(false).warnings(false)
        .get_compiler().to_command()
        .args(["-DNDEBUG", "-fvisibility=hidden", "-fstack-protector-strong", "-fPIE",
               "-pie", "-Wl,-z,relro,-z,now", "-Icm-jail/quickjs", "-I"])
        .arg(&out)
        .args(["cm-jail/worker.c", "cm-jail/quickjs/quickjs.c", "cm-jail/quickjs/dtoa.c",
               "cm-jail/quickjs/libregexp.c", "cm-jail/quickjs/libunicode.c", "-lm", "-pthread", "-o"])
        .arg(out.join("cm-jail")).status().expect("compile cm-jail");
    assert!(status.success(), "cm-jail build failed");
}

/// The browser client's files (net/webingress.rs `static_asset`), compressed here once instead of per request: `$OUT_DIR/web/<file>.gz`, and
/// `<file>.etag`, a tag of the plain content. Weak, because one tag stands for the plain and the compressed form.
fn web_assets() {
    use sha2::Digest;
    use std::io::Write;
    let (dist, out) = (Path::new("../../web/dist/assets"), Path::new(&env::var("OUT_DIR").unwrap()).join("web/assets"));
    fs::create_dir_all(&out).unwrap();
    for name in ["app.js", "mesh-worker.js", "terminal.js", "editor.js", "kicad-editor.js", "solid3d.js", "usage-chart.js", "viewer-pane.js", "pair.js", "style.css", "xterm.css", "favicon.svg", "favicon-light.svg", "notify.mp3"] {
        println!("cargo:rerun-if-changed=../../web/dist/assets/{name}");
        let plain = fs::read(dist.join(name)).unwrap_or_else(|e| panic!("web/dist/assets/{name}: {e}"));
        let hash: String = sha2::Sha256::digest(&plain)[..16].iter().map(|b| format!("{b:02x}")).collect();
        fs::write(out.join(format!("{name}.etag")), format!("W/\"{hash}\"")).unwrap();
        if name.ends_with(".mp3") { continue } // compressed already
        let mut gz = flate2::write::GzEncoder::new(vec![], flate2::Compression::best());
        gz.write_all(&plain).unwrap();
        fs::write(out.join(format!("{name}.gz")), gz.finish().unwrap()).unwrap();
    }
}

fn main() {
    println!("cargo::rustc-check-cfg=cfg(tokio_unstable)");
    build_worker();
    web_assets();
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/fold_inputs.rs");
    println!("cargo:rerun-if-changed=Cargo.lock");
    println!("cargo:rerun-if-changed=Cargo.toml");
    let deps = fold_inputs::deps(&fs::read_to_string("Cargo.lock").unwrap(), &fs::read_to_string("Cargo.toml").unwrap());
    let mut out = String::new();
    for (name, _, _) in fold_inputs::FOLDS {
        let files = fold_inputs::inputs(name);
        let texts: Vec<String> = files
            .iter()
            .map(|f| {
                println!("cargo:rerun-if-changed=src/{f}");
                fs::read_to_string(Path::new("src").join(f)).unwrap_or_else(|e| panic!("{f}: {e}"))
            })
            .collect();
        out.push_str(&format!("pub const {name}: u64 = {};\n", fold_inputs::stamp(texts.iter().chain([&deps]).map(String::as_str))));
    }
    write_if_changed(&Path::new(&env::var("OUT_DIR").unwrap()).join("fold_stamps.rs"), &out);
    // Windows: the logo and VERSIONINFO of backplane-hub.exe (and every other binary of this crate)
    winres::embed("backplane-hub.exe", "Backplane hub");
}
