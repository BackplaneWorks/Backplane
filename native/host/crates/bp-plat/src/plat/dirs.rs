//! The person's folders, in each system's own terms: their home, the models cache and KiCad's settings. Pure functions of the OS and the
//! environment (`*_in`), so every system's answer is tested on every system; the plain functions read this process's.
//! Windows has no HOME and no /tmp: a POSIX path there means one thing to the hub (C:\tmp) and another to Git's shell (%TEMP%), so a value
//! that is not a Windows path (`C:\`, `C:/` or `\\host`) is ignored there, and nothing falls back to a `/tmp` literal (issue 1102).

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Os { Linux, Mac, Windows }
pub const OS: Os = if cfg!(windows) { Os::Windows } else if cfg!(target_os = "macos") { Os::Mac } else { Os::Linux };

/// The environment a function reads: a variable's value, None when unset or empty.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;
pub fn process_env(k: &str) -> Option<String> { std::env::var(k).ok().filter(|v| !v.is_empty()) }

/// A Windows path that names its drive or share: `C:\`, `C:/`, `\\host\share` (not `/tmp`, which each program reads its own way).
pub fn win_abs(p: &str) -> bool { let b = p.as_bytes(); p.starts_with("\\\\") || p.starts_with("//") || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\')) }
fn usable(os: Os, p: &str) -> bool { match os { Os::Windows => win_abs(p), _ => p.starts_with('/') } }
fn var(os: Os, env: Env, k: &str) -> Option<String> { env(k).filter(|v| usable(os, v)) }
/// Clean a Windows absolute directory path: trim surrounding whitespace and trailing slashes while preserving drive roots (`D:\`, `\\?\D:\`)
/// and requiring a complete server + share for UNC paths (`\\server\share` or `\\?\UNC\server\share`).
/// Verbatim extended-length paths (`\\?\...`) must use backslashes only, matching Windows verbatim path rules.
pub fn clean_win_dir(p: &str) -> Option<String> {
    let t = p.trim();
    if t.is_empty() { return None }
    let b = t.as_bytes();
    // Standard drive path: C:\... or C:/...
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\') {
        let trimmed = t.trim_end_matches(['/', '\\']);
        if trimmed.len() == 2 {
            return Some(format!("{trimmed}\\"));
        }
        return Some(trimmed.to_string());
    }
    // Extended-length Windows verbatim paths: \\?\D:\... or \\?\UNC\server\share... (backslashes only)
    if let Some(rest) = t.strip_prefix(r"\\?\") {
        if rest.contains('/') { return None }
        if rest.as_bytes().get(..4).is_some_and(|h| h.eq_ignore_ascii_case(b"UNC\\")) {
            let unc = &rest[4..];
            let mut parts = unc.split('\\');
            let server = parts.next().unwrap_or("");
            let share = parts.next().unwrap_or("");
            if server.is_empty() || share.is_empty() { return None }
            return Some(t.trim_end_matches('\\').to_string());
        }
        let rb = rest.as_bytes();
        if rb.len() >= 3 && rb[0].is_ascii_alphabetic() && rb[1] == b':' && rb[2] == b'\\' {
            let rtrim = rest.trim_end_matches('\\');
            if rtrim.len() == 2 {
                return Some(format!(r"\\?\{rtrim}\"));
            }
            return Some(format!(r"\\?\{rtrim}"));
        }
        return None;
    }
    // Plain UNC path: \\server\share... or //server/share... (reject bare \\, \\server, \\.\)
    if let Some(rest) = t.strip_prefix("\\\\").or_else(|| t.strip_prefix("//")) {
        if rest.starts_with(['.', '?']) { return None }
        let mut parts = rest.split(['\\', '/']);
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        if server.is_empty() || share.is_empty() { return None }
        let trimmed = t.trim_end_matches(['/', '\\']);
        return Some(trimmed.to_string());
    }
    None
}
/// `parts` under `base`, with the system's separator (a base that ends in one keeps it once).
pub fn join(os: Os, base: &str, parts: &[&str]) -> String {
    let sep = if os == Os::Windows { '\\' } else { '/' };
    let mut s = base.trim_end_matches(['/', '\\']).to_string();
    if s.is_empty() && base.starts_with(['/', '\\']) { s.push(sep) } // the root itself
    for p in parts { if !s.ends_with(sep) { s.push(sep) } s.push_str(p.trim_matches(['/', '\\'])) }
    s
}

/// The person's home folder: HOME; on Windows the user's own folder, USERPROFILE, then HOMEDRIVE+HOMEPATH, and HOME only when neither is set.
/// Windows programs (Explorer, Claude Code, Altium, KiCad) go by USERPROFILE; a HOME there is some other program's: Git's shell leaves a POSIX
/// one, and Cadence (OrCAD, Allegro) sets HOME to `%APPDATA%\SPB_Data` for the whole account, which put a new home under SPB_Data.
pub fn home_in(os: Os, env: Env) -> Option<String> {
    if os != Os::Windows { return var(os, env, "HOME") }
    var(os, env, "USERPROFILE").or_else(|| Some(format!("{}{}", env("HOMEDRIVE")?, env("HOMEPATH")?)).filter(|h| win_abs(h))).or_else(|| var(os, env, "HOME"))
}
pub fn home() -> Option<String> { home_in(OS, &process_env) }
/// `home`, or "" (a caller that joins it gets a relative path, never another folder's).
pub fn home_or_empty() -> String { home().unwrap_or_default() }

/// Default Windows install prefix: `BACKPLANE_PREFIX` when set to a Windows absolute path, else `%LOCALAPPDATA%\Backplane`.
pub fn win_prefix_in(env: Env) -> Option<String> {
    if let Some(p) = env("BACKPLANE_PREFIX").and_then(|v| clean_win_dir(&v)) {
        return Some(p);
    }
    env("LOCALAPPDATA")
        .and_then(|v| clean_win_dir(&v))
        .map(|l| join(Os::Windows, &l, &["Backplane"]))
}
pub fn win_prefix() -> Option<String> { win_prefix_in(&process_env) }

/// Windows install and managed-runtime root:
/// 1. `BACKPLANE_PREFIX` when set to a Windows absolute path (explicit override, matching Linux/macOS)
/// 2. `builds` when set to a Windows absolute path (the active guarded install's prefix, e.g. from `--install DIR`)
/// 3. `%LOCALAPPDATA%\Backplane` (the default)
pub fn win_local_root_in(env: Env, builds: Option<&str>) -> Option<String> {
    if let Some(p) = env("BACKPLANE_PREFIX").and_then(|v| clean_win_dir(&v)) {
        return Some(p);
    }
    if let Some(b) = builds.and_then(clean_win_dir) {
        return Some(b);
    }
    env("LOCALAPPDATA")
        .and_then(|v| clean_win_dir(&v))
        .map(|l| join(Os::Windows, &l, &["Backplane"]))
}
pub fn win_local_root() -> Option<String> {
    if crate::proc::in_test() { return None }
    let builds = process_env("BACKPLANE_BUILDS");
    win_local_root_in(&process_env, builds.as_deref())
}

/// Windows cache/profile folder for desktop client caches (CEF profile/runtime, studio scratch, picture disk):
/// `XDG_CACHE_HOME\backplane` when `XDG_CACHE_HOME` is a Windows absolute path, else [`win_local_root_in`],
/// else `<home>\.cache\backplane`.
pub fn win_cache_root_in(env: Env, builds: Option<&str>) -> Option<String> {
    if let Some(x) = env("XDG_CACHE_HOME").and_then(|v| clean_win_dir(&v)) {
        return Some(join(Os::Windows, &x, &["backplane"]));
    }
    win_local_root_in(env, builds)
        .or_else(|| home_in(Os::Windows, env).map(|h| join(Os::Windows, &h, &[".cache", "backplane"])))
}

/// Where converted 3D models are kept: `$XDG_CACHE_HOME/backplane-bend/models` when it is set, else the system's own cache folder:
/// Linux `~/.cache/backplane-bend/models` (XDG), macOS `~/Library/Caches/Backplane/models`, Windows `<win_local_root>\cache\models`
/// (`BACKPLANE_PREFIX`, else guarded install root, else `%LOCALAPPDATA%\Backplane\cache\models`).
/// With no such folder at all, `tmp` (the system's temp folder, `std::env::temp_dir`, native on every system).
pub fn models_cache_in(os: Os, env: Env, tmp: &str) -> String {
    let xdg = match os {
        Os::Windows => env("XDG_CACHE_HOME").and_then(|v| clean_win_dir(&v)),
        _ => var(os, env, "XDG_CACHE_HOME"),
    };
    if let Some(x) = xdg { return join(os, &x, &["backplane-bend", "models"]) }
    let home = home_in(os, env);
    match os {
        Os::Windows => match win_local_root_in(env, env("BACKPLANE_BUILDS").as_deref())
            .or_else(|| home.map(|h| join(os, &h, &["AppData", "Local", "Backplane"])))
        {
            Some(root) => join(os, &root, &["cache", "models"]),
            None => join(os, tmp, &["Backplane", "cache", "models"]),
        },
        Os::Mac => match home { Some(h) => join(os, &h, &["Library", "Caches", "Backplane", "models"]), None => join(os, tmp, &["backplane-bend", "models"]) },
        Os::Linux => match home { Some(h) => join(os, &h, &[".cache", "backplane-bend", "models"]), None => join(os, tmp, &["backplane-bend", "models"]) },
    }
}
pub fn models_cache() -> String {
    let tmp = std::env::temp_dir().to_string_lossy().into_owned();
    if crate::proc::in_test() && OS == Os::Windows {
        return join(Os::Windows, &tmp, &["Backplane", "cache", "models"]);
    }
    let env = |k: &str| {
        if crate::proc::in_test() && matches!(k, "BACKPLANE_BUILDS" | "BACKPLANE_PREFIX") { return None }
        process_env(k)
    };
    models_cache_in(OS, &env, &tmp)
}

/// The folders KiCad keeps its settings in (`<root>/<version>/kicad_common.json`), in the order they are read: `KICAD_CONFIG_HOME` (KiCad's own
/// override), `$XDG_CONFIG_HOME/kicad`, then the system's: Windows `%APPDATA%\kicad`; macOS `~/Library/Preferences/kicad`; Linux `~/.config/kicad`
/// and Flatpak's. Every system's are listed where it can have them (a Linux path is no use on Windows).
pub fn kicad_config_roots_in(os: Os, env: Env) -> Vec<String> {
    let mut v = vec![];
    if let Some(k) = var(os, env, "KICAD_CONFIG_HOME") { v.push(k) }
    if let Some(x) = var(os, env, "XDG_CONFIG_HOME") { v.push(join(os, &x, &["kicad"])) }
    let home = home_in(os, env);
    match os {
        Os::Windows => {
            if let Some(a) = var(os, env, "APPDATA").or_else(|| home.as_ref().map(|h| join(os, h, &["AppData", "Roaming"]))) { v.push(join(os, &a, &["kicad"])) }
        }
        Os::Mac => if let Some(h) = &home { v.push(join(os, h, &["Library", "Preferences", "kicad"])); v.push(join(os, h, &[".config", "kicad"])) },
        Os::Linux => if let Some(h) = &home { v.push(join(os, h, &[".config", "kicad"])); v.push(join(os, h, &[".var", "app", "org.kicad.KiCad", "config", "kicad"])) },
    }
    v.dedup();
    v
}
pub fn kicad_config_roots() -> Vec<String> { kicad_config_roots_in(OS, &process_env) }

/// Whether `p` is under the temp folder (`std::env::temp_dir()`, its real path when `TMPDIR` is a link, or on Unix the lane scratch
/// folder `BP_TMP` / `~/.cache/bp-tmp` from `scripts/lib-bptmp.sh`). Tests keep their hub homes there so they never touch `~/.backplane*`.
pub fn in_temp(p: &std::path::Path) -> bool {
    let td = std::env::temp_dir();
    if p.starts_with(&td) || super::fs::canonicalize(&td).is_ok_and(|c| p.starts_with(&c)) { return true }
    #[cfg(unix)] {
        if let Some(b) = std::env::var_os("BP_TMP").filter(|v| !v.is_empty()).map(std::path::PathBuf::from) {
            if p.starts_with(&b) || super::fs::canonicalize(&b).is_ok_and(|c| p.starts_with(&c)) { return true }
        }
        if let Some(h) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            let b = std::path::PathBuf::from(h).join(".cache").join("bp-tmp");
            if p.starts_with(&b) || super::fs::canonicalize(&b).is_ok_and(|c| p.starts_with(&c)) { return true }
        }
    }
    false
}

/// The version folder of KiCad's settings a `kicad-cli` belongs to ("10.99" for `.../kicad/10.99.0-bp.6/bin/kicad-cli.exe`, "9.0" for
/// `C:\Program Files\KiCad\9.0\bin\kicad-cli.exe`): its nearest folder named as a version, major.minor. None when no folder says (`/usr/bin`).
pub fn kicad_version_of(cli: &str) -> Option<String> {
    cli.rsplit(['/', '\\']).skip(1).find_map(|seg| {
        let mut it = seg.split(|c: char| !c.is_ascii_digit());
        let (a, b) = (it.next()?, it.next()?);
        let rest = &seg[a.len()..];
        (!a.is_empty() && !b.is_empty() && rest.starts_with('.')).then(|| format!("{a}.{b}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> { move |k| pairs.iter().find(|p| p.0 == k).map(|p| p.1.to_string()).filter(|v| !v.is_empty()) }
    const WIN: &[(&str, &str)] = &[("USERPROFILE", r"C:\Users\Ann Lee"), ("APPDATA", r"C:\Users\Ann Lee\AppData\Roaming"), ("LOCALAPPDATA", r"C:\Users\Ann Lee\AppData\Local")];

    #[test] fn windows_with_no_home_uses_its_own_folders_and_never_tmp() {
        let e = env(WIN);
        assert_eq!(home_in(Os::Windows, &e).as_deref(), Some(r"C:\Users\Ann Lee"));
        assert_eq!(models_cache_in(Os::Windows, &e, r"C:\Users\ANNLEE~1\AppData\Local\Temp"), r"C:\Users\Ann Lee\AppData\Local\Backplane\cache\models");
        assert_eq!(kicad_config_roots_in(Os::Windows, &e), [r"C:\Users\Ann Lee\AppData\Roaming\kicad"]);
        // nothing at all: the system's temp folder as it gave it, not /tmp
        let none = env(&[]);
        let c = models_cache_in(Os::Windows, &none, r"C:\Windows\Temp"); assert_eq!(c, r"C:\Windows\Temp\Backplane\cache\models"); assert!(!c.contains("/tmp"));
    }
    #[test] fn on_windows_another_programs_home_never_moves_the_persons_folder() {
        // Cadence sets HOME for the whole account; the user's folder is still USERPROFILE
        let e = env(&[("HOME", r"C:\Users\ann\AppData\Roaming\SPB_Data"), ("USERPROFILE", r"C:\Users\ann"), ("APPDATA", r"C:\Users\ann\AppData\Roaming")]);
        assert_eq!(home_in(Os::Windows, &e).as_deref(), Some(r"C:\Users\ann"));
        assert_eq!(home_in(Os::Windows, &env(&[("HOME", r"D:\home\ann")])).as_deref(), Some(r"D:\home\ann"), "HOME when Windows names no folder");
        assert_eq!(home_in(Os::Linux, &env(&[("HOME", "/home/ann"), ("USERPROFILE", r"C:\Users\ann")])).as_deref(), Some("/home/ann"));
    }
    #[test] fn linux_and_macos_keep_xdg_and_their_own_folders() {
        let e = env(&[("HOME", "/home/ann")]);
        assert_eq!(models_cache_in(Os::Linux, &e, "/tmp"), "/home/ann/.cache/backplane-bend/models", "Linux's cache is where it always was");
        assert_eq!(kicad_config_roots_in(Os::Linux, &e), ["/home/ann/.config/kicad", "/home/ann/.var/app/org.kicad.KiCad/config/kicad"]);
        assert_eq!(models_cache_in(Os::Mac, &env(&[("HOME", "/Users/ann")]), "/var/folders/x/T/"), "/Users/ann/Library/Caches/Backplane/models");
        assert_eq!(kicad_config_roots_in(Os::Mac, &env(&[("HOME", "/Users/ann")])), ["/Users/ann/Library/Preferences/kicad", "/Users/ann/.config/kicad"]);
        let e = env(&[("HOME", "/home/ann"), ("XDG_CACHE_HOME", "/c"), ("XDG_CONFIG_HOME", "/cfg/")]);
        assert_eq!(models_cache_in(Os::Linux, &e, "/tmp"), "/c/backplane-bend/models");
        assert_eq!(kicad_config_roots_in(Os::Linux, &e)[0], "/cfg/kicad");
        // no HOME: the temp folder the system gives, never a relative path
        assert_eq!(models_cache_in(Os::Linux, &env(&[]), "/tmp/"), "/tmp/backplane-bend/models");
        assert_eq!(models_cache_in(Os::Mac, &env(&[]), "/var/folders/x/T/"), "/var/folders/x/T/backplane-bend/models");
        assert!(kicad_config_roots_in(Os::Linux, &env(&[("XDG_CONFIG_HOME", "rel")])).is_empty(), "a relative folder is no folder");
        assert_eq!(join(Os::Linux, "/", &["a"]), "/a");
    }
    #[test] fn windows_prefix_and_local_root_honor_backplane_prefix_and_builds() {
        let base = env(WIN);
        assert_eq!(win_prefix_in(&base).as_deref(), Some(r"C:\Users\Ann Lee\AppData\Local\Backplane"));
        assert_eq!(win_local_root_in(&base, None).as_deref(), Some(r"C:\Users\Ann Lee\AppData\Local\Backplane"));

        // Explicit BACKPLANE_PREFIX overrides both builds and LOCALAPPDATA
        let with_pfx = env(&[
            ("LOCALAPPDATA", r"C:\Users\Ann Lee\AppData\Local"),
            ("BACKPLANE_PREFIX", r"  D:\Backplane\  "),
        ]);
        assert_eq!(win_prefix_in(&with_pfx).as_deref(), Some(r"D:\Backplane"));
        assert_eq!(win_local_root_in(&with_pfx, Some(r"E:\Guarded")).as_deref(), Some(r"D:\Backplane"));
        assert_eq!(models_cache_in(Os::Windows, &with_pfx, r"C:\Temp"), r"D:\Backplane\cache\models");

        // Drive roots, extended-length roots, and UNC shares are preserved
        assert_eq!(win_prefix_in(&env(&[("BACKPLANE_PREFIX", r"D:\")])).as_deref(), Some(r"D:\"));
        assert_eq!(win_prefix_in(&env(&[("BACKPLANE_PREFIX", "D:/")])).as_deref(), Some(r"D:\"));
        assert_eq!(models_cache_in(Os::Windows, &env(&[("BACKPLANE_PREFIX", r"D:\")]), r"C:\Temp"), r"D:\cache\models");
        assert_eq!(win_prefix_in(&env(&[("BACKPLANE_PREFIX", r"\\nas\share\Backplane\")])).as_deref(), Some(r"\\nas\share\Backplane"));
        assert_eq!(win_prefix_in(&env(&[("BACKPLANE_PREFIX", r"\\?\D:\")])).as_deref(), Some(r"\\?\D:\"));
        assert_eq!(win_prefix_in(&env(&[("BACKPLANE_PREFIX", r"\\?\D:\Backplane\")])).as_deref(), Some(r"\\?\D:\Backplane"));
        assert_eq!(win_prefix_in(&env(&[("BACKPLANE_PREFIX", r"\\?\D:\中文\")])).as_deref(), Some(r"\\?\D:\中文"));
        assert_eq!(win_prefix_in(&env(&[("BACKPLANE_PREFIX", r"\\?\UNC\nas\share\Backplane\")])).as_deref(), Some(r"\\?\UNC\nas\share\Backplane"));
        assert_eq!(win_prefix_in(&env(&[("BACKPLANE_PREFIX", r"\\?\UNC\nas\share\中文\")])).as_deref(), Some(r"\\?\UNC\nas\share\中文"));

        // Active guarded install prefix (from --install DIR / BACKPLANE_BUILDS) is used when BACKPLANE_PREFIX is unset
        assert_eq!(win_local_root_in(&base, Some(r"D:\CustomBP\")).as_deref(), Some(r"D:\CustomBP"));
        let with_builds = env(&[("LOCALAPPDATA", r"C:\Users\Ann Lee\AppData\Local"), ("BACKPLANE_BUILDS", r"D:\CustomBP")]);
        assert_eq!(models_cache_in(Os::Windows, &with_builds, r"C:\Temp"), r"D:\CustomBP\cache\models");

        // Invalid / POSIX / relative / incomplete UNC / forward-slash verbatim BACKPLANE_PREFIX values are ignored on Windows
        let bad_pfx = env(&[("LOCALAPPDATA", r"C:\Users\Ann Lee\AppData\Local"), ("BACKPLANE_PREFIX", "/d/Backplane")]);
        assert_eq!(win_prefix_in(&bad_pfx).as_deref(), Some(r"C:\Users\Ann Lee\AppData\Local\Backplane"));
        assert_eq!(win_local_root_in(&bad_pfx, Some(r"D:\Guarded")).as_deref(), Some(r"D:\Guarded"));
        for bad in ["relative\\dir", "D:relative", r"\\", "//", r"\\server", r"\\server\", r"\\?\", r"\\?\D:/bad", r"\\?\UNC\server", r"\\.\pipe\x"] {
            assert_eq!(win_prefix_in(&|k| (k == "BACKPLANE_PREFIX").then(|| bad.to_string())), None, "must reject {bad}");
        }

        // XDG_CACHE_HOME still beats BACKPLANE_PREFIX for caches on Windows
        let xdg_win = env(&[
            ("LOCALAPPDATA", r"C:\Users\Ann Lee\AppData\Local"),
            ("BACKPLANE_PREFIX", r"D:\Backplane"),
            ("XDG_CACHE_HOME", r"E:\Cache"),
        ]);
        assert_eq!(models_cache_in(Os::Windows, &xdg_win, r"C:\Temp"), r"E:\Cache\backplane-bend\models");
        assert_eq!(win_cache_root_in(&xdg_win, None).as_deref(), Some(r"E:\Cache\backplane"));
        assert_eq!(win_cache_root_in(&with_pfx, None).as_deref(), Some(r"D:\Backplane"));
        assert_eq!(win_cache_root_in(&base, Some(r"D:\CustomBP")).as_deref(), Some(r"D:\CustomBP"));
        assert_eq!(win_cache_root_in(&base, None).as_deref(), Some(r"C:\Users\Ann Lee\AppData\Local\Backplane"));
        assert_eq!(win_cache_root_in(&env(&[("USERPROFILE", r"C:\Users\Ann")]), None).as_deref(), Some(r"C:\Users\Ann\.cache\backplane"));

        // Linux and macOS caches are unaffected by BACKPLANE_PREFIX
        let unix = env(&[("HOME", "/home/ann"), ("BACKPLANE_PREFIX", "/opt/backplane")]);
        assert_eq!(models_cache_in(Os::Linux, &unix, "/tmp"), "/home/ann/.cache/backplane-bend/models");
        assert_eq!(models_cache_in(Os::Mac, &env(&[("HOME", "/Users/ann"), ("BACKPLANE_PREFIX", "/opt/backplane")]), "/tmp"), "/Users/ann/Library/Caches/Backplane/models");
    }
}
