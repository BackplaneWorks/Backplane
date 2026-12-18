//! The client supplies only a project location. A command can come only from desktop preferences.
#[path = "editor_choices.rs"]
mod choices;
use choices::{find, EDITORS};
use serde_json::Value;
use std::{path::PathBuf, process::Stdio};

pub fn location(raw: &str) -> (String, u64, u64) {
    let decoded = raw
        .strip_prefix("file://")
        .map(crate::present::filelink::url_path)
        .unwrap_or_else(|| raw.to_owned());
    let (path, line) = crate::data::link::split_line(&decoded);
    let suffix = &decoded[path.len()..];
    let col = suffix
        .strip_prefix(':')
        .and_then(|s| s.split_once(':'))
        .or_else(|| suffix.strip_prefix("#L").and_then(|s| s.split_once('C')))
        .and_then(|(_, c)| c.parse().ok())
        .unwrap_or(1);
    (path.to_owned(), line.max(1), col)
}

fn preference() -> String {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    #[cfg(windows)]
    let base = base.or_else(|| std::env::var_os("APPDATA").map(PathBuf::from));
    let base = base.or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    std::env::var_os("BACKPLANE_GPUI_LOCAL")
        .map(PathBuf::from)
        .or_else(|| base.map(|d| d.join("backplane-gpui/local-settings.json")))
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v["editor"].as_str().map(String::from))
        .or_else(|| std::env::var("BACKPLANE_EDITOR").ok())
        .unwrap_or_default()
}

fn arguments(
    template: &str,
    path: &str,
    line: u64,
    col: u64,
    folder: bool,
) -> Result<Vec<String>, String> {
    let name = template
        .split_whitespace()
        .next()
        .ok_or("Choose an editor")?;
    if !EDITORS.iter().any(|(id, _)| *id == name) {
        return Err("Unknown editor".into());
    }
    if folder {
        // Validate custom flags even for the project test. Folder opens omit coordinates.
        if template != name {
            arguments(template, path, line, col, false)?;
        }
        return Ok(vec![path.to_owned()]);
    }
    let loc = format!("{path}:{line}:{col}");
    if template != name {
        let mut args = Vec::new();
        let mut seen = false;
        for word in template.split_whitespace().skip(1) {
            args.push(match word {
                "{path}:{line}:{col}" => {
                    seen = true;
                    loc.clone()
                }
                "{path}:{line}" => {
                    seen = true;
                    format!("{path}:{line}")
                }
                "{path}" => {
                    seen = true;
                    path.to_owned()
                }
                "{line}" => line.to_string(),
                "+{line}" => format!("+{line}"),
                "{col}" => col.to_string(),
                "--goto" | "-g" | "-r" | "-n" | "--reuse-window" | "--new-window" => {
                    word.to_owned()
                }
                _ => return Err("Unsupported editor argument".into()),
            });
        }
        if !seen {
            return Err("Include {path} in the editor command".into());
        }
        return Ok(args);
    }
    Ok(match name {
        "zed" | "subl" => vec![loc],
        "nvim" => vec![
            format!("+call cursor({line},{col})"),
            "--".into(),
            path.into(),
        ],
        _ => vec!["--goto".into(), loc],
    })
}

/// Each terminal receives an argv vector. Never use an option that parses a command string.
fn terminal_args(name: &str, nvim: &str, mut args: Vec<String>) -> Vec<String> {
    args.insert(0, nvim.to_owned());
    let prefix: &[&str] = match name {
        "kitty" | "foot" | "wt" => &[],
        "wezterm" => &["start", "--"],
        "gnome-terminal" => &["--"],
        _ => &["-e"],
    };
    args.splice(0..0, prefix.iter().map(|s| s.to_string()));
    args
}

/// The remote UI may show the resolved editor, never the custom argv or binary location.
pub fn selected_name() -> Option<&'static str> {
    let pref = preference();
    if pref == "system" {
        return Some("System default");
    }
    let name = pref.split_whitespace().next().unwrap_or("auto");
    EDITORS
        .iter()
        .find(|(id, _)| (name == "auto" || name == *id) && find(id).is_some())
        .map(|e| e.1)
}

pub fn launch(path: PathBuf, line: u64, col: u64) -> Result<bool, String> {
    if std::env::var("BACKPLANE_COPY").as_deref() == Ok("1") {
        return Err("Editor launch disabled on a copy".into());
    }
    let pref = preference();
    if pref == "system" {
        return Ok(false);
    }
    let template = if pref.is_empty() || pref == "auto" {
        EDITORS
            .iter()
            .find(|(id, _)| find(id).is_some())
            .map(|e| e.0)
            .ok_or("No editor found. Check Settings → General.")?
    } else {
        pref.trim()
    };
    let path_str = path.to_str().ok_or("Invalid file name")?;
    let mut args = arguments(template, path_str, line, col, path.is_dir())?;
    let name = template.split_whitespace().next().unwrap_or_default();
    let mut exe = find(name).ok_or("Preferred editor not installed")?;
    if name == "nvim" {
        let term = [
            "wezterm",
            "kitty",
            "alacritty",
            "ghostty",
            "foot",
            "gnome-terminal",
            "konsole",
            "x-terminal-emulator",
            "wt",
        ]
        .into_iter()
        .find_map(|t| find(t).map(|p| (t, p)))
        .ok_or("No supported terminal installed")?;
        // Windows Terminal parses semicolons as additional commands, even inside argv.
        if term.0 == "wt" && (path_str.contains(';') || exe.to_string_lossy().contains(';')) {
            return Err("This filename is unsupported by Windows Terminal".into());
        }
        args = terminal_args(term.0, exe.to_str().ok_or("Invalid terminal path")?, args);
        exe = term.1;
    }
    let mut cmd = crate::proc::std_cmd(crate::proc::Kind::Local, exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Could not launch editor: {e}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(true)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_arguments_keep_paths_literal() {
        let file = "/scope/ADC µs; $(echo nope).rs";
        let args = arguments("nvim +{line} {path}", file, 42, 9, false).unwrap();
        assert_eq!(args, ["+42", file]);
        for (term, prefix) in [
            ("ghostty", "-e"),
            ("konsole", "-e"),
            ("gnome-terminal", "--"),
        ] {
            assert_eq!(
                terminal_args(term, "/bin/nvim", args.clone()),
                [prefix, "/bin/nvim", "+42", file]
            );
        }
        assert_eq!(
            terminal_args("foot", "/bin/nvim", args.clone()),
            ["/bin/nvim", "+42", file]
        );
        assert_eq!(
            terminal_args("wezterm", "/bin/nvim", args),
            ["start", "--", "/bin/nvim", "+42", file]
        );
    }
    #[test]
    fn locations() {
        assert_eq!(
            location("file:///src/some%20file.rs:12:4"),
            ("/src/some file.rs".into(), 12, 4)
        );
        assert_eq!(location("src/a.rs#L12C9"), ("src/a.rs".into(), 12, 9));
        assert_eq!(location("src/a.rs:4"), ("src/a.rs".into(), 4, 1));
    }
    #[test]
    fn literal_filenames() {
        let path = "/project/a '$(touch nope); {line} & b.rs";
        assert_eq!(
            arguments("code", path, 42, 9, false).unwrap(),
            ["--goto", &format!("{path}:42:9")]
        );
        assert_eq!(
            arguments("zed {path}:{line}:{col}", path, 42, 9, false).unwrap(),
            [format!("{path}:42:9")]
        );
        assert_eq!(
            arguments("nvim", path, 42, 9, false).unwrap(),
            ["+call cursor(42,9)", "--", path]
        );
        assert_eq!(arguments("cursor", path, 42, 9, true).unwrap(), [path]);
        for bad in [
            "sh -c {path}",
            "code --install-extension {path}",
            "zed ; {path}",
        ] {
            assert!(arguments(bad, path, 1, 1, false).is_err());
            assert!(arguments(bad, path, 1, 1, true).is_err());
        }
    }
}
