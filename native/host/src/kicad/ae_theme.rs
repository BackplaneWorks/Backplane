//! Embedded KiCad American Embedded Dark & Light theme installation and live config sync.
//!
//! Installs the exact vendored `american-embedded-dark.json` and `american-embedded-light.json`
//! (plus `backplane_dark.json`, which `BACKPLANE_EMBED::SetTheme(TM_DARK)` loads in Backplane
//! KiCad bp.9..bp.13+) into `<kicad_config>/<version>/colors/` across Linux, macOS, and Windows,
//! and keeps `appearance.color_theme` in KiCad's editor JSON configs synced with Backplane's
//! active light/dark polarity without clobbering any custom third-party theme the user chose.
use bp_kicad_core::ae_theme::{
    self, BACKPLANE_DARK_ALIAS, DARK_JSON, DARK_THEME_NAME, LIGHT_JSON, LIGHT_THEME_NAME,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// KiCad editor config files whose `appearance.color_theme` selects the canvas palette.
pub const EDITOR_CONFIGS: &[(&str, u32)] = &[
    ("pcbnew.json", 5),
    ("fpedit.json", 5),
    ("eeschema.json", 3),
    ("symbol_editor.json", 1),
    ("3d_viewer.json", 4),
    ("kicad.json", 1),
];

/// Theme names Backplane manages automatically. Any other non-empty theme name in a user's
/// KiCad config is treated as an explicit custom choice and left untouched.
pub fn is_managed_theme(name: &str) -> bool {
    matches!(
        name.trim(),
        "" | "_builtin_default"
            | "_builtin_classic"
            | BACKPLANE_DARK_ALIAS
            | DARK_THEME_NAME
            | LIGHT_THEME_NAME
            | ae_theme::STUDIO_THEME_NAME
    )
}

/// Build the `backplane_dark.json` alias payload: exact American Embedded Dark palette with
/// `meta.filename = "backplane_dark"` so Backplane KiCad's `COLOR_THEME_DARK` resolves to it.
pub fn backplane_dark_alias_json() -> String {
    let mut v: Value = serde_json::from_str(DARK_JSON).expect("valid DARK_JSON");
    if let Some(meta) = v.get_mut("meta").and_then(Value::as_object_mut) {
        meta.insert("filename".into(), json!(BACKPLANE_DARK_ALIAS));
        meta.insert("name".into(), json!("American Embedded Dark"));
    }
    serde_json::to_string_pretty(&v).unwrap_or_else(|_| DARK_JSON.to_string())
}

fn write_if_changed(path: &Path, content: &str) -> Result<bool, String> {
    if let Ok(existing) = std::fs::read_to_string(path) {
        if existing == content {
            return Ok(false);
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    }
    crate::ckpt::write_atomic(path, &[content.as_bytes()])
        .map_err(|e| format!("could not write {}: {e}", path.display()))?;
    Ok(true)
}

/// Install `american-embedded-dark.json`, `american-embedded-light.json`, and `backplane_dark.json`
/// into `<ver_dir>/colors/`. Returns how many files were written/updated.
pub fn install_color_themes(ver_dir: &Path) -> Result<usize, String> {
    let colors_dir = ver_dir.join("colors");
    std::fs::create_dir_all(&colors_dir)
        .map_err(|e| format!("could not create {}: {e}", colors_dir.display()))?;
    let mut changed = 0usize;
    if write_if_changed(&colors_dir.join(format!("{DARK_THEME_NAME}.json")), DARK_JSON)? {
        changed += 1;
    }
    if write_if_changed(&colors_dir.join(format!("{LIGHT_THEME_NAME}.json")), LIGHT_JSON)? {
        changed += 1;
    }
    let alias = backplane_dark_alias_json();
    if write_if_changed(&colors_dir.join(format!("{BACKPLANE_DARK_ALIAS}.json")), &alias)? {
        changed += 1;
    }
    Ok(changed)
}

/// Set `appearance.color_theme` in KiCad's editor config files inside `ver_dir` to the
/// American Embedded theme matching `light`. Existing custom third-party themes are preserved.
/// When `create_missing` is true, minimal valid config files are created if absent.
pub fn apply_editor_color_theme(ver_dir: &Path, light: bool, create_missing: bool) -> Result<usize, String> {
    let target = ae_theme::theme_name(light);
    let mut updated = 0usize;
    for &(filename, version) in EDITOR_CONFIGS {
        let path = ver_dir.join(filename);
        let mut doc = match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(v) if v.is_object() => v,
                _ => continue, // leave unrecognized/corrupt user file untouched
            },
            Err(_) if create_missing => json!({
                "meta": { "filename": filename, "version": version },
                "appearance": { "color_theme": target }
            }),
            Err(_) => continue,
        };
        let cur = doc
            .get("appearance")
            .and_then(|a| a.get("color_theme"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if !is_managed_theme(cur) {
            continue;
        }
        if cur == target && path.exists() {
            continue;
        }
        if !doc["appearance"].is_object() {
            doc["appearance"] = json!({});
        }
        doc["appearance"]["color_theme"] = json!(target);
        let pretty = serde_json::to_string_pretty(&doc).unwrap_or_default();
        if write_if_changed(&path, &pretty)? {
            updated += 1;
        }
    }
    Ok(updated)
}

/// Install the American Embedded color themes and sync KiCad's editor configs in `ver_dir`
/// for `mode` (`"light"` -> Light, `"dark"` or `""` -> Dark).
pub fn sync_dir_for_mode(ver_dir: &Path, mode: &str, create_missing: bool) -> Result<(), String> {
    let light = mode == "light";
    install_color_themes(ver_dir)?;
    apply_editor_color_theme(ver_dir, light, create_missing)?;
    Ok(())
}

static ENSURED_THEME_DIRS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

/// Memoized install of the American Embedded color themes into `ver_dir/colors/`.
/// Returns `true` when disk verification/installation ran, `false` when already verified in this process.
pub(crate) fn ensure_themes_installed_in_dir(ver_dir: &Path) -> bool {
    let cache = ENSURED_THEME_DIRS.get_or_init(Default::default);
    if cache.lock().unwrap().contains(ver_dir) {
        return false;
    }
    if install_color_themes(ver_dir).is_ok() {
        cache.lock().unwrap().insert(ver_dir.to_path_buf());
    }
    true
}

/// Ensure the American Embedded color theme JSONs (`american-embedded-dark.json`,
/// `american-embedded-light.json`, `backplane_dark.json`) exist in `<config_root>/<ver>/colors/`
/// without touching `eeschema.json`/`pcbnew.json` (safe while KiCad is running).
pub fn ensure_themes_installed(version: &str) {
    if crate::copy::on() {
        return;
    }
    let Some(root) = super::libtables::config_root() else { return };
    let ver = super::libtables::settings_version(version).unwrap_or_else(|| "10.99".into());
    let _ = ensure_themes_installed_in_dir(&root.join(ver));
}

/// The editor interface's own canvas colours (shellui.rs), installed the first time it is turned on.
pub fn ensure_studio_installed(version: &str) {
    if crate::copy::on() { return }
    let Some(root) = super::libtables::config_root() else { return };
    let ver = super::libtables::settings_version(version).unwrap_or_else(|| "10.99".into());
    let _ = write_if_changed(&root.join(ver).join("colors").join(format!("{}.json", ae_theme::STUDIO_THEME_NAME)), ae_theme::STUDIO_JSON);
}

/// Sync the active Backplane KiCad runtime's settings directory (`<config_root>/<major.minor>`)
/// on Linux (`~/.config/kicad` / `$XDG_CONFIG_HOME/kicad`), macOS (`~/Library/Preferences/kicad`),
/// or Windows (`%APPDATA%\kicad`), respecting `KICAD_CONFIG_HOME` and copy-mode guard.
pub fn sync_for_runtime(version: &str, mode: &str) {
    if crate::copy::on() {
        return;
    }
    let Some(root) = super::libtables::config_root() else { return };
    let ver = super::libtables::settings_version(version).unwrap_or_else(|| "10.99".into());
    let _ = sync_dir_for_mode(&root.join(ver), mode, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_managed_themes_and_preserves_custom_user_theme() {
        let tmp = crate::plat::tmp::dir("ae-theme");
        let ver_dir = tmp.join("10.99");
        std::fs::create_dir_all(&ver_dir).unwrap();
        // Default KiCad config with _builtin_default
        std::fs::write(
            ver_dir.join("eeschema.json"),
            r#"{"meta":{"filename":"eeschema.json","version":3},"appearance":{"color_theme":"_builtin_default"}}"#,
        )
        .unwrap();
        // User's custom third-party theme in pcbnew.json
        std::fs::write(
            ver_dir.join("pcbnew.json"),
            r#"{"meta":{"filename":"pcbnew.json","version":5},"appearance":{"color_theme":"my-custom-solarized"}}"#,
        )
        .unwrap();

        sync_dir_for_mode(&ver_dir, "dark", false).unwrap();
        let sch: Value = serde_json::from_str(&std::fs::read_to_string(ver_dir.join("eeschema.json")).unwrap()).unwrap();
        let pcb: Value = serde_json::from_str(&std::fs::read_to_string(ver_dir.join("pcbnew.json")).unwrap()).unwrap();
        assert_eq!(sch["appearance"]["color_theme"], DARK_THEME_NAME);
        assert_eq!(pcb["appearance"]["color_theme"], "my-custom-solarized");

        // Switch to light -> managed theme flips to american-embedded-light, custom stays untouched
        sync_dir_for_mode(&ver_dir, "light", false).unwrap();
        let sch2: Value = serde_json::from_str(&std::fs::read_to_string(ver_dir.join("eeschema.json")).unwrap()).unwrap();
        let pcb2: Value = serde_json::from_str(&std::fs::read_to_string(ver_dir.join("pcbnew.json")).unwrap()).unwrap();
        assert_eq!(sch2["appearance"]["color_theme"], LIGHT_THEME_NAME);
        assert_eq!(pcb2["appearance"]["color_theme"], "my-custom-solarized");

        // Switch back to dark
        sync_dir_for_mode(&ver_dir, "dark", false).unwrap();
        let sch3: Value = serde_json::from_str(&std::fs::read_to_string(ver_dir.join("eeschema.json")).unwrap()).unwrap();
        assert_eq!(sch3["appearance"]["color_theme"], DARK_THEME_NAME);
    }

    #[test]
    fn ensure_themes_installed_in_dir_memoizes_after_first_install() {
        let tmp = crate::plat::tmp::dir("ae-theme-memo");
        let ver_dir = tmp.join("10.99");
        assert!(ensure_themes_installed_in_dir(&ver_dir), "first call installs themes to disk");
        assert!(ver_dir.join("colors").join(format!("{DARK_THEME_NAME}.json")).exists());
        assert!(!ensure_themes_installed_in_dir(&ver_dir), "second call is memoized (no disk I/O)");
        let other = tmp.join("11.0");
        assert!(ensure_themes_installed_in_dir(&other), "distinct version dir installs once");
        assert!(!ensure_themes_installed_in_dir(&other));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
