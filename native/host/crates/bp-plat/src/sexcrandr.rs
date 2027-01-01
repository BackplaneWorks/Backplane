//! Where SexyRendr (`backplane-sexcrandr`) and its assets are. The hub, which prepares scenes and renders stills, and the desktop, which
//! runs the program in its own window, both ask here: a renderer one of them finds is the one the other starts.
use std::{
    env,
    ffi::OsStr,
    path::{Path, PathBuf},
};

const EXE: &str = if cfg!(windows) { "backplane-sexcrandr.exe" } else { "backplane-sexcrandr" };
const DEV_EXE: &str = if cfg!(windows) { "sexcrandr.exe" } else { "sexcrandr" };

fn own_dir() -> Option<PathBuf> {
    env::current_exe().ok()?.parent().map(Path::to_owned)
}

/// The program `BACKPLANE_SEXCRANDR` names, else the one beside this program, in the hub's `<home>/sexcrandr`, or on PATH.
pub fn find_binary(home: Option<&Path>) -> Option<PathBuf> {
    search(
        env::var_os("BACKPLANE_SEXCRANDR").as_deref(),
        own_dir().as_deref(),
        home,
        env::var_os("PATH").as_deref(),
    )
}

fn search(named: Option<&OsStr>, beside: Option<&Path>, home: Option<&Path>, path: Option<&OsStr>) -> Option<PathBuf> {
    // A name that is no file is passed over: the search goes on as if it were not set.
    if let Some(p) = named.map(Path::new).filter(|p| p.is_file()) {
        // the program runs in its scene's folder, where a relative name means another file
        return std::path::absolute(p).ok();
    }
    let installed = home.map(|h| h.join("sexcrandr"));
    let dirs = [beside, installed.as_deref()];
    let mut all = dirs.into_iter().flatten().flat_map(|d| [d.join(EXE), d.join(DEV_EXE)]);
    all.find(|p| p.is_file()).or_else(|| {
        env::split_paths(path?).filter(|d| d.is_absolute()).map(|d| d.join(EXE)).find(|p| p.is_file())
    })
}

/// The assets of the wgpu renderer, the one that embeds and streams.
pub fn is_wgpu_assets(dir: &Path) -> bool {
    dir.join("shaders").join("pathtrace.wgsl").is_file()
}

fn is_assets(dir: &Path) -> bool {
    // or of the older Filament one
    is_wgpu_assets(dir) || dir.join("board.filamat").is_file()
}

/// The assets folder for `bin`: what `SEXCRANDR_ASSETS_DIR` names, else beside `bin`, beside this program, or in `<home>/sexcrandr`.
pub fn find_assets(bin: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let named = env::var_os("SEXCRANDR_ASSETS_DIR").map(PathBuf::from);
    let own = own_dir();
    let beside = [bin.parent(), own.as_deref()];
    let found = named
        .into_iter()
        .chain(beside.into_iter().flatten().flat_map(|d| [d.join("sexcrandr-assets"), d.join("assets")]))
        .chain(home.map(|h| h.join("sexcrandr").join("assets")))
        .find(|d| is_assets(d))?;
    std::path::absolute(found).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn put(p: &Path) -> PathBuf {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "").unwrap();
        p.to_owned()
    }

    #[test]
    fn a_renderer_in_the_hubs_folder_is_found_without_one_beside_the_program() {
        let t = env::temp_dir().join(format!("bp-sexcrandr-{}", std::process::id()));
        let (app, home, bin) = (t.join("app"), t.join("home"), t.join("bin"));
        fs::create_dir_all(&app).unwrap();
        let path = env::join_paths([Path::new("relative"), &bin]).unwrap();
        let find = |named: Option<&Path>| search(named.map(Path::as_os_str), Some(&app), Some(&home), Some(&path));
        assert_eq!(find(None), None);
        let on_path = put(&bin.join(EXE));
        assert_eq!(find(None), Some(on_path));
        let installed = put(&home.join("sexcrandr").join(EXE));
        assert_eq!(find(None), Some(installed.clone()));
        assert_eq!(search(None, Some(&app), None, None), None, "no home known");
        put(&home.join("sexcrandr/assets/shaders/pathtrace.wgsl"));
        assert_eq!(find_assets(&installed, Some(&home)), Some(home.join("sexcrandr/assets")));
        let beside = put(&app.join(EXE));
        assert_eq!(find(None), Some(beside.clone()));
        assert_eq!(find(Some(&t.join("gone"))), Some(beside), "a name that is no file");
        let named = put(&t.join("named"));
        assert_eq!(find(Some(&named)), Some(named));
        fs::remove_dir_all(t).unwrap();
    }
}
