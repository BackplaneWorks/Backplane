//! #1228: every Windows executable carries the logo (icon group 1) and a VERSIONINFO; the Start-menu shortcut names an exe that has it.

fn read(rel: &str) -> String { std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}")) }

#[test]
fn every_windows_exe_embeds_icon_and_versioninfo() {
    for (script, exe) in [("build.rs", "backplane-hub.exe"), ("../gpui/build.rs", "backplane-gpui.exe"), ("../guard/build.rs", "backplane.exe")] {
        let s = read(script);
        assert!(s.contains("mod winres;") && s.contains(&format!("winres::embed(\"{exe}\"")), "{script} must embed the icon and VERSIONINFO of {exe}");
    }
    for manifest in ["Cargo.toml", "../gpui/Cargo.toml", "../guard/Cargo.toml"] {
        assert!(read(manifest).contains("embed-resource"), "{manifest}: build-dependency embed-resource");
    }
    assert!(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icon/backplane.ico").is_file());
}

