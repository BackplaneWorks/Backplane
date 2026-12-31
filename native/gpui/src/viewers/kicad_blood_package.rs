//! The KiCad package the hub installs, as the Desktop's built-in editor finds it: Blood's library in `<hub home>/kicad/<version>/bin`.
//! Only a package built from the commit the editor was built from is loaded: the two speak one C ABI, and its version number has not
//! moved with every change. Looked for on this computer's own disk, never where a hub says (a hub may be another machine's).
use std::path::{Path, PathBuf};

/// The commit of Backplane-eCAD in this program (build.rs, from Cargo.toml).
pub const COMMIT: &str = env!("BACKPLANE_BLOOD_COMMIT"); // i18n-ok: a build variable

#[derive(Debug, PartialEq, Clone)]
pub enum Package {
    /// Its folder of programs and the library.
    Here(PathBuf),
    /// Packages of other commits only: the newest one's version.
    Other(String),
    None,
}

/// Where hubs of this computer install KiCad (matching the hub's `kicad/install.rs` `managed_parent_in`).
pub fn folders_in(
    windows: bool,
    env: bp_plat::plat::dirs::Env,
    guarded_prefix: Option<&str>,
    fallback_homes: Vec<PathBuf>,
) -> Vec<PathBuf> {
    if windows {
        if let Some(root) = bp_plat::plat::dirs::win_local_root_in(env, guarded_prefix) {
            return vec![PathBuf::from(root).join("kicad")];
        }
    }
    fallback_homes.into_iter().filter(|h| h.is_absolute()).map(|h| h.join("kicad")).collect()
}

pub fn folders() -> Vec<PathBuf> {
    if cfg!(test) { return Vec::new() }
    /* i18n-ok: env name */ let builds = crate::plat::guarded_prefix().or_else(|| bp_plat::plat::dirs::process_env("BACKPLANE_BUILDS"));
    if cfg!(windows) {
        if let Some(root) = bp_plat::plat::dirs::win_local_root_in(&bp_plat::plat::dirs::process_env, builds.as_deref()) {
            return vec![PathBuf::from(root).join("kicad")];
        }
    }
    let saved = crate::launch::load().home;
    let homes = match std::env::var_os("BACKPLANE_HOME").filter(|h| !h.is_empty()) {
        Some(home) => vec![PathBuf::from(home)],
        None => [
            crate::hubs::local_target(&crate::hubs::load()).and_then(|(_, token)| crate::launch::home_of_token(&token)),
            (!saved.is_empty()).then(|| saved.into()),
            crate::launch::default_here(),
        ]
        .into_iter()
        .flatten()
        .collect(),
    };
    folders_in(cfg!(windows), &bp_plat::plat::dirs::process_env, builds.as_deref(), homes)
}

fn newer(version: &str) -> Vec<u64> {
    version.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect()
}

/// The package for `commit` in `folders`. An install is unpacked in a dot folder and moved into place whole, so those are passed over, and
/// so is a folder without its manifest or library.
pub fn find(folders: &[PathBuf], commit: &str) -> Package {
    let mut seen: Vec<(bool, Vec<u64>, String, PathBuf)> = folders
        .iter()
        .filter_map(|f| std::fs::read_dir(f).ok())
        .flat_map(|d| d.flatten())
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| read(&e.path(), commit))
        .collect();
    seen.sort();
    match seen.pop() {
        Some((true, _, _, bin)) => Package::Here(bin),
        Some((false, _, version, _)) => Package::Other(version),
        None => Package::None,
    }
}

fn read(dir: &Path, commit: &str) -> Option<(bool, Vec<u64>, String, PathBuf)> {
    let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).ok()?).ok()?;
    if manifest["engine"] != "blood" {
        return None;
    }
    let bin = dir.join("bin");
    let library = format!("{}kicad_blood{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX);
    if !std::fs::metadata(bin.join(library)).is_ok_and(|m| m.is_file() && m.len() > 0) {
        return None;
    }
    let version = manifest["version"].as_str()?.to_owned();
    Some((manifest["sourceCommit"] == commit, newer(&version), version, bin))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, name: &str, commit: &str, library: bool) -> PathBuf {
        let bin = root.join(name).join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let manifest = serde_json::json!({"engine": "blood", "version": name.trim_start_matches(".install-"), "sourceCommit": commit});
        std::fs::write(root.join(name).join("manifest.json"), manifest.to_string()).unwrap();
        if library {
            let name = format!("{}kicad_blood{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX);
            std::fs::write(bin.join(name), "x").unwrap();
        }
        bin
    }

    #[test]
    fn only_a_whole_package_of_this_commit_is_loaded() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let look = || find(&[root.join("nowhere"), root.to_owned()], "abc");
        assert_eq!(look(), Package::None, "no package");
        put(root, ".install-10.99.0-bp.18.0", "abc", true);
        put(root, "10.99.0-bp.18.2", "abc", false);
        std::fs::create_dir(root.join("10.99.0-bp.18.3")).unwrap();
        assert_eq!(look(), Package::None, "half-written ones");
        put(root, "10.99.0-bp.9.0", "old", true);
        put(root, "10.99.0-bp.18.0", "other", true);
        assert_eq!(look(), Package::Other("10.99.0-bp.18.0".into()));
        // installed while the program runs: the next look finds it, a newer package of another commit or not
        let ours = put(root, "10.99.0-bp.17.0", "abc", true);
        assert_eq!(look(), Package::Here(ours));
        let newest = put(root, "10.99.0-bp.17.10", "abc", true);
        assert_eq!(look(), Package::Here(newest));
    }

    #[test]
    fn a_kicad_that_is_not_blood_is_not_a_package_for_the_editor() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("10.99.0-bp.17.4");
        put(tmp.path(), "10.99.0-bp.17.4", "abc", true);
        std::fs::write(dir.join("manifest.json"), r#"{"version":"10.99.0-bp.17.4","sourceCommit":"abc"}"#).unwrap();
        assert_eq!(find(&[tmp.path().to_owned()], "abc"), Package::None);
    }

    #[test]
    fn the_commit_is_a_whole_hash() {
        assert!(COMMIT.len() == 40 && COMMIT.bytes().all(|b| b.is_ascii_hexdigit()), "{COMMIT}");
    }

    #[test]
    fn folders_honor_windows_prefix_and_guarded_install() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| {
            pairs.iter().find(|p| p.0 == k).map(|p| p.1.to_string()).filter(|v| !v.is_empty())
        };
        let default_win = env(&[("LOCALAPPDATA", r"C:\Users\Ann\AppData\Local")]);
        let with_pfx = env(&[("LOCALAPPDATA", r"C:\Users\Ann\AppData\Local"), ("BACKPLANE_PREFIX", r"D:\Backplane")]);
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("hub");
        let homes = vec![home.clone()];
        assert_eq!(folders_in(true, &default_win, None, homes.clone()), vec![PathBuf::from(r"C:\Users\Ann\AppData\Local\Backplane").join("kicad")]);
        assert_eq!(folders_in(true, &default_win, Some(r"E:\Guarded"), homes.clone()), vec![PathBuf::from(r"E:\Guarded").join("kicad")]);
        assert_eq!(folders_in(true, &with_pfx, Some(r"E:\Guarded"), homes.clone()), vec![PathBuf::from(r"D:\Backplane").join("kicad")]);
        assert_eq!(folders_in(true, &env(&[]), None, homes.clone()), vec![home.join("kicad")]);
        assert_eq!(folders_in(false, &with_pfx, Some(r"E:\Guarded"), homes), vec![home.join("kicad")]);
    }
}
