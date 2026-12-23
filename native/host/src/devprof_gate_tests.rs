//! dev-profile never reaches a nightly or release (docs/DEV-PROFILE.md): the feature is off by default in both apps, no workflow or release
//! script turns it on, release.yml (and so nightly.yml, which builds through it) refuses a binary carrying the marker, and a default build
//! really has none of it: this very test binary is scanned for the marker.
use std::path::Path;
fn root() -> &'static Path { Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap() }
/// On Windows even two separate literals can land side by side in .rdata. Restore the hyphens only at run time.
fn marker() -> String { std::hint::black_box("backplane_dev_profile_enabled").replace('_', "-") }
fn read(p: &str) -> String { std::fs::read_to_string(root().join(p)).unwrap_or_else(|e| panic!("{p}: {e}")) }

#[test] fn no_workflow_or_release_script_turns_it_on_and_release_refuses_it() {
    let mut files: Vec<_> = std::fs::read_dir(root().join(".github/workflows")).unwrap().flatten().map(|e| e.path()).collect();
    files.extend(std::fs::read_dir(root().join("scripts")).unwrap().flatten().map(|e| e.path()).filter(|p| { let n = p.file_name().unwrap().to_string_lossy(); n.starts_with("release") || n.starts_with("land") || n == "main-build.sh" }));
    for f in &files {
        let t = std::fs::read_to_string(f).unwrap_or_default();
        for l in t.lines().filter(|l| !l.trim_start().starts_with('#')) {
            assert!(!(l.contains("--features") && l.contains("dev-profile")) && !l.contains("BACKPLANE_DEV_PROFILE=1"), "{}: {l}", f.display());
        }
    }
    // the web client: its profiler is compiled in only by `build.ts --dev-profile`, into web/dist-dev-profile (ignored by git), never web/dist
    let build = read("web/build.ts");
    assert!(build.contains("__BP_DEV_PROFILE__: DEV_PROFILE ? \"true\" : \"false\"") && build.contains("\"dist-dev-profile\" : \"dist\""), "web/build.ts defines the flag and keeps the dev bundle apart");
    let web_mark = ["bp-dev-profile-web", "-enabled"].concat();
    assert!(!read("web/dist/assets/app.js").contains(&web_mark), "the shipped web bundle has no profiler");
    assert!(read(".gitignore").lines().any(|l| l.trim() == "web/dist-dev-profile/"));
    let rel = read(".github/workflows/release.yml");
    assert!(rel.contains("scripts/check-no-dev-profile.sh \"native/host/target/release/backplane-hub") && rel.contains("native/gpui/target/release/backplane-gpui"), "release.yml scans the hub and the window");
    assert!(read(".github/workflows/nightly.yml").contains("uses: ./.github/workflows/release.yml"), "nightly builds through release.yml, so its guard covers nightlies");
    assert!(read("scripts/check-no-dev-profile.sh").contains(&marker()));
}
fn has_marker(bytes: &[u8]) -> bool {
    let marker = marker(); let marker = marker.as_bytes();
    memchr::memmem::find(bytes, marker).is_some()
}
/// The binary these tests run in was built with the same features as the hub: without dev-profile it holds no trace of the profiler.
#[test] fn this_build_carries_the_marker_only_with_the_feature() {
    let me = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    let has = has_marker(&me);
    assert_eq!(has, cfg!(feature = "dev-profile"), "marker present: {has}");
    #[cfg(feature = "dev-profile")] assert!(bp_prof::enabled());
}
