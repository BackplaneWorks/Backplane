#[path = "../winres.rs"]
mod winres;
use std::{env, fs, path::PathBuf};
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // the cef feature links libcef.so dynamically; the cef crate copies it beside the binary, so find it there (docs/browser-cef.md)
    // (Linux only: Windows finds libcef.dll beside the .exe by itself; macOS loads the framework at run time, viewers/cef.rs)
    if env::var_os("CARGO_FEATURE_CEF").is_some() && env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") { println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN"); }
    // Windows (MSVC): libcef.dll is delay-loaded, so a client whose runtime is missing still starts and its Browser tab says why and shows the hub's
    // frames; viewers/cef.rs checks the runtime and argv before any CEF call (a gnullvm cross build, scripts/windows-check.sh, builds without cef)
    if env::var_os("CARGO_FEATURE_CEF").is_some() && env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=backplane-gpui=/DELAYLOAD:libcef.dll");
    }
    // Windows: the window's main thread gets an 8 MB stack, as on Linux and macOS (Windows gives 1 MB): a debug build drawing Settings' MCP
    // servers page overflowed 1 MB and closed the window on CI's Windows sizes run (night n1128)
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") { println!("cargo:rustc-link-arg-bin=backplane-gpui=/STACK:8388608"); }
        else { println!("cargo:rustc-link-arg-bin=backplane-gpui=-Wl,--stack,8388608"); }
    }
    // Windows: the app's icon as resource 1, the one gpui gives its windows (LoadImageW(module, 1)); also what the taskbar, Alt+Tab and Explorer show;
    // and its VERSIONINFO (native/winres.rs; assets/icon/backplane.ico is made by scripts/icons.sh)
    winres::embed("backplane-gpui.exe", "Backplane");
    let css_path=PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../assets/web/style.css");
    println!("cargo:rerun-if-changed={}",css_path.display());
    let css=fs::read_to_string(css_path).unwrap();
    let mut theme=String::new();
    for (selector, name) in [(":root {","DARK"),("html.light, .app.light, .bub-move.light {","LIGHT")] {
        let block=css.split(selector).nth(1).unwrap().split('}').next().unwrap();
        theme.push_str(&format!("pub const {name}: &[(&str,u32)] = &[\n"));
        for line in block.lines() {
            if let Some((key,value))=line.trim().strip_prefix("--").and_then(|l|l.split_once(": #")) {
                let value=value.trim_end_matches(';');
                if value.len()==6 && value.chars().all(|c|c.is_ascii_hexdigit()) {theme.push_str(&format!("(\"{key}\",0x{value}),\n"));}
            }
        }
        theme.push_str("];\n");
    }
    let theme_path = PathBuf::from(env::var("OUT_DIR").unwrap()).join("theme.rs");
    if fs::read_to_string(&theme_path).ok().as_deref() != Some(theme.as_str()) {
        fs::write(&theme_path, theme).unwrap();
    }
}
