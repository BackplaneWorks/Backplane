//! Shared by desktop Settings and the hub. Only native executables from absolute search roots.
use std::path::PathBuf;
pub const EDITORS: &[(&str, &str)] = &[
    ("zed", "Zed"),
    ("code", "VS Code"),
    ("code-insiders", "VS Code Insiders"),
    ("cursor", "Cursor"),
    ("windsurf", "Windsurf"),
    ("subl", "Sublime Text"),
    ("nvim", "Neovim"),
];
pub fn find(name: &str) -> Option<PathBuf> {
    let binary = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    let dirs: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .collect();
    #[cfg(unix)]
    let dirs = {
        let mut dirs = dirs;
        dirs.extend(
            [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/usr/bin",
                "/snap/bin",
            ]
            .map(PathBuf::from),
        );
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join(".local/bin"));
        }
        dirs
    };
    let mut paths: Vec<_> = dirs.iter().map(|d| d.join(&binary)).collect();
    #[cfg(target_os = "macos")]
    for (id, app, cli) in [
        ("zed", "Zed", "MacOS/cli"),
        ("wezterm", "WezTerm", "MacOS/wezterm"),
        ("kitty", "kitty", "MacOS/kitty"),
        ("alacritty", "Alacritty", "MacOS/alacritty"),
        ("ghostty", "Ghostty", "MacOS/ghostty"),
        ("code", "Visual Studio Code", "Resources/app/bin/code"),
        (
            "code-insiders",
            "Visual Studio Code - Insiders",
            "Resources/app/bin/code",
        ),
        ("cursor", "Cursor", "Resources/app/bin/cursor"),
        ("windsurf", "Windsurf", "Resources/app/bin/windsurf"),
        ("subl", "Sublime Text", "SharedSupport/bin/subl"),
    ] {
        if name == id {
            let bundle = format!("Applications/{app}.app/Contents/{cli}");
            paths.push(PathBuf::from("/").join(&bundle));
            if let Some(home) = std::env::var_os("HOME") {
                paths.push(PathBuf::from(home).join(&bundle));
            }
        }
    }
    #[cfg(windows)]
    for root in ["LOCALAPPDATA", "ProgramFiles"]
        .into_iter()
        .filter_map(std::env::var_os)
    {
        for (id, exe) in [
            ("code", "Microsoft VS Code/Code.exe"),
            (
                "code-insiders",
                "Microsoft VS Code Insiders/Code - Insiders.exe",
            ),
            ("cursor", "cursor/Cursor.exe"),
            ("windsurf", "Windsurf/Windsurf.exe"),
            ("subl", "Sublime Text/sublime_text.exe"),
            ("zed", "Zed/zed.exe"),
        ] {
            if name == id {
                paths.push(PathBuf::from(&root).join("Programs").join(exe));
                paths.push(PathBuf::from(&root).join(exe));
            }
        }
    }
    if name == "zed" {
        paths.extend(dirs.iter().map(|d| d.join("zeditor")));
    }
    paths.into_iter().find(|p| {
        if !p.is_absolute() || !p.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            return p
                .metadata()
                .is_ok_and(|m| m.permissions().mode() & 0o111 != 0);
        }
        #[cfg(not(unix))]
        {
            true
        }
    })
}
