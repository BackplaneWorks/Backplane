//! The smaller Files-tab and Mechanical-tab requests: `file.open` (a file link opened or shown on the hub's own machine),
//! `pdf.page` (a PDF page drawn by poppler for the window), `mech.list` and `mech.render` (server's FileJob, PdfJob,
//! Mech.list, Mech.render). The shell text is hub's (scripts/*.sh, extracted by test/files/extract_scripts.py);
//! `mech.render` draws in this process (kicad/render.rs), one render at a time.
use super::{fm, git::proc_ro};
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub};
use serde_json::{json, Value};
use std::sync::Arc;

#[cfg(all(target_os = "macos", not(test)))]
const FILE_OPEN: &str = include_str!("scripts/file_open.sh");
#[cfg(all(target_os = "macos", not(test)))]
const FILE_REVEAL: &str = include_str!("scripts/file_reveal.sh");
const PDF: &str = include_str!("scripts/pdf.sh");
const RESOLVE: &str = include_str!("scripts/resolve.sh");
/// a render takes seconds of every core and memory for the whole model: one at a time, the next waits
static RENDER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

/// Mech.error: "" when the render worked, else the renderer’s `backplane-hub --render:` line, else its first 300 chars.
pub fn mech_error(code: i32, out: &str) -> String {
    if code == 0 { return String::new() }
    let text = out.trim();
    let fallback = if text.is_empty() { format!("backplane-hub --render failed (exit {code})") } else { text.chars().take(300).collect() };
    text.split('\n').map(str::trim).find(|l| l.starts_with("backplane-hub --render:") || l.starts_with("backplane --render:")).map(|l| l.chars().take(300).collect()).unwrap_or(fallback)
}
/// PdfJob.why
fn pdf_why(out: &str) -> String { if out.contains("nopoppler") { "PDFs show here with poppler's pdftoppm (the poppler or poppler-utils package)".into() } else { out.trim().into() } }

/// A path as a message link gives it, as the opener wants it: from the thread's folder when relative, without a `:line[:col]` tail when the file
/// is not named that way. `~/` and absolute paths stay as they are.
pub fn link_path(path: &str, root: &str) -> String {
    let is_abs_or_home = |p: &str| p == "~" || p.starts_with("~/") || p.starts_with("~\\") || p.starts_with('/') || crate::plat::dirs::win_abs(p);
    let abs = |p: &str| if is_abs_or_home(p) { p.to_string() } else { format!("{}/{}", root.trim_end_matches(['/', '\\']), p.trim_start_matches("./").trim_start_matches(".\\")) };
    let full = abs(path);
    let exists = |p: &str| {
        let q = if p == "~" {
            crate::plat::dirs::home().unwrap_or_default()
        } else if let Some(r) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
            crate::plat::dirs::home().map(|h| format!("{}/{r}", h.trim_end_matches(['/', '\\']))).unwrap_or_default()
        } else {
            p.to_string()
        };
        !q.is_empty() && std::fs::symlink_metadata(q).is_ok()
    };
    let mut cut = full.as_str();
    while !exists(cut) {
        let Some((head, tail)) = cut.rsplit_once(':') else { return full };
        if tail.is_empty() || !tail.bytes().all(|b| b.is_ascii_digit()) { return full }
        cut = head;
    }
    cut.to_string()
}

/// Normalize a Windows folder or file path for `explorer.exe`: expands `~`, converts `/` to `\`,
/// strips `\\?\` / `\\?\UNC\` verbatim prefixes, collapses duplicate separators (preserving leading `\\`),
/// and trims trailing backslashes except on a drive root like `C:\`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn normalize_win_path(path: &str, home: Option<&str>) -> String {
    let expanded = if let Some(h) = home.filter(|h| !h.is_empty()) {
        let base = h.trim_end_matches(['/', '\\']);
        if path == "~" {
            if base.len() == 2 && base.as_bytes()[1] == b':' { format!("{base}\\") } else { base.to_string() }
        } else if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
            format!("{base}\\{rest}")
        } else {
            path.to_string()
        }
    } else {
        path.to_string()
    };
    let slashed = expanded.replace('/', "\\");
    let stripped = if let Some(rest) = slashed.strip_prefix(r"\\?\") {
        if rest.get(..4).is_some_and(|u| u.eq_ignore_ascii_case(r"UNC\")) {
            format!(r"\\{}", &rest[4..])
        } else if rest.as_bytes().get(1) == Some(&b':') && rest.as_bytes()[0].is_ascii_alphabetic() {
            rest.to_string()
        } else {
            slashed
        }
    } else {
        slashed
    };
    let mut collapsed = String::with_capacity(stripped.len());
    let mut rest = stripped.as_str();
    if rest.starts_with(r"\\") {
        collapsed.push_str(r"\\");
        rest = rest.trim_start_matches('\\');
    }
    let mut prev_sep = false;
    for ch in rest.chars() {
        if ch == '\\' {
            if !prev_sep { collapsed.push('\\'); }
            prev_sep = true;
        } else {
            prev_sep = false;
            collapsed.push(ch);
        }
    }
    if collapsed == r"\\" { return r"\\".to_string() }
    if collapsed == r"\" { return r"\".to_string() }
    let trimmed = collapsed.trim_end_matches('\\');
    let tb = trimmed.as_bytes();
    if tb.len() == 2 && tb[0].is_ascii_alphabetic() && tb[1] == b':' && collapsed.as_bytes().get(2) == Some(&b'\\') {
        format!("{trimmed}\\")
    } else {
        trimmed.to_string()
    }
}

/// Resolve the full path to `explorer.exe` from `SystemRoot`/`WINDIR`, falling back to `"explorer.exe"`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn win_explorer_exe(system_root: Option<&str>) -> String {
    match system_root.map(str::trim).filter(|r| !r.is_empty()) {
        Some(r) => {
            let norm = r.replace('/', "\\");
            let base = norm.trim_end_matches('\\');
            if base.is_empty() { "explorer.exe".to_string() } else { format!("{base}\\explorer.exe") }
        }
        None => "explorer.exe".to_string(),
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_win_drive_root(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
}

#[cfg_attr(not(windows), allow(dead_code))]
fn quote_win_arg(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    let mut bs = 0usize;
    for ch in s.chars() {
        if ch == '\\' {
            bs += 1;
        } else if ch == '"' {
            for _ in 0..(bs * 2 + 1) { out.push('\\'); }
            bs = 0;
            out.push('"');
        } else {
            for _ in 0..bs { out.push('\\'); }
            bs = 0;
            out.push(ch);
        }
    }
    for _ in 0..(bs * 2) { out.push('\\'); }
    out.push('"');
    out
}

/// Format the raw command-line argument passed to `explorer.exe` for opening or revealing `path`.
/// Uses `/select,"<path>"` (or unquoted `<drive>:\`) so Explorer handles spaces and commas without
/// Rust's `Command::arg` wrapping `/select,` inside the quotes.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn win_explorer_raw_arg(path: &str, home: Option<&str>, reveal: bool) -> String {
    let norm = normalize_win_path(path, home);
    if is_win_drive_root(&norm) {
        if reveal { format!("/select,{norm}") } else { norm }
    } else {
        let q = quote_win_arg(&norm);
        if reveal { format!("/select,{q}") } else { q }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_win_executable(path: &str) -> bool {
    let base = path.rsplit(['\\', '/']).next().unwrap_or(path).trim_end_matches([' ', '.']);
    let Some((_, ext)) = base.rsplit_once('.') else { return false };
    const EXTS: &[&str] = &[
        "exe", "bat", "cmd", "com", "msi", "msp", "msu", "ps1", "psm1", "psd1",
        "vbs", "vbe", "js", "jse", "wsf", "wsh", "scr", "pif", "hta", "lnk",
        "url", "reg", "msc", "cpl", "inf", "jar",
    ];
    EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e))
}

/// Validate and format the `explorer.exe` raw argument for opening or revealing `path`.
/// Non-directory files with executable/script/shortcut extensions are forced to `/select,"..."`
/// so `how == "open"` on a message link never executes an arbitrary file.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn win_explorer_open_arg(path: &str, home: Option<&str>, reveal: bool, is_dir: bool) -> Result<String, String> {
    let norm = normalize_win_path(path, home);
    if norm.is_empty() {
        return Err("No such file: ".into());
    }
    if norm.contains('\0') || norm.contains('"') {
        return Err(format!("bad path: {norm}"));
    }
    let effective_reveal = reveal || (!is_dir && is_win_executable(&norm));
    Ok(win_explorer_raw_arg(&norm, None, effective_reveal))
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RecordedOpen {
    pub resolved: String,
    pub reveal: bool,
    pub program: String,
    pub args: Vec<String>,
}

#[cfg(test)]
static RECORDED_OPENS: std::sync::Mutex<Vec<RecordedOpen>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
fn record_open(entry: RecordedOpen) {
    RECORDED_OPENS.lock().unwrap().push(entry);
}

/// Drain recorded `file.open` / `files.reveal` dispatches whose resolved path contains `needle`
/// (e.g. a test's unique temp folder), leaving parallel tests' records untouched.
#[cfg(test)]
pub(crate) fn take_recorded_opens_containing(needle: &str) -> Vec<RecordedOpen> {
    let mut guard = RECORDED_OPENS.lock().unwrap();
    let mut matched = Vec::new();
    let mut i = 0;
    while i < guard.len() {
        if guard[i].resolved.contains(needle) {
            matched.push(guard.remove(i));
        } else {
            i += 1;
        }
    }
    matched
}

#[cfg(windows)]
pub(super) fn open_on_windows(path: &str, reveal: bool) -> Result<(), String> {
    let norm = normalize_win_path(path, crate::plat::dirs::home().as_deref());
    if norm.is_empty() {
        return Err("No such file: ".into());
    }
    if norm.contains('\0') || norm.contains('"') {
        return Err(format!("bad path: {norm}"));
    }
    let meta = std::fs::metadata(&norm)
        .or_else(|_| std::fs::symlink_metadata(&norm))
        .map_err(|_| format!("No such file: {norm}"))?;
    let is_dir = meta.is_dir();
    if let Ok(custom) = std::env::var("BACKPLANE_OPEN") {
        if !custom.is_empty() {
            // Mirror file_reveal.sh's fallback when revealing a file by passing its parent directory.
            let target = if reveal && !is_dir {
                std::path::Path::new(&norm)
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| norm.clone())
            } else {
                norm.clone()
            };
            #[cfg(test)]
            {
                record_open(RecordedOpen {
                    resolved: norm,
                    reveal,
                    program: custom,
                    args: vec![target],
                });
                return Ok(());
            }
            #[cfg(not(test))]
            {
                let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, &custom);
                c.arg(&target)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                return c.spawn().map(|_| ()).map_err(|e| format!("could not open {norm}: {e}"));
            }
        }
    }
    let sys_root = std::env::var("SystemRoot").ok().or_else(|| std::env::var("WINDIR").ok());
    let candidate = win_explorer_exe(sys_root.as_deref());
    let exe = if std::path::Path::new(&candidate).is_file() { candidate } else { "explorer.exe".to_string() };
    let raw = win_explorer_open_arg(&norm, None, reveal, is_dir)?;
    #[cfg(test)]
    {
        record_open(RecordedOpen {
            resolved: norm,
            reveal,
            program: exe,
            args: vec![raw],
        });
        return Ok(());
    }
    #[cfg(not(test))]
    {
        let mut c = crate::proc::std_cmd(crate::proc::Kind::Local, &exe);
        use std::os::windows::process::CommandExt;
        // explorer.exe is a GUI process; clear std_cmd's default CREATE_NO_WINDOW so its window opens normally.
        c.creation_flags(0);
        c.raw_arg(&raw);
        c.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        c.spawn().map(|_| ()).map_err(|e| format!("could not open {norm}: {e}"))
    }
}

/// Pure core of POSIX `file.open` validation (Linux and macOS), parameterized on the existence probe
/// so POSIX path semantics (`~/`, relative-to-`/`, error contracts) are tested identically on every OS.
#[cfg_attr(windows, allow(dead_code))]
fn validate_posix_open_with(
    path: &str,
    home: Option<&str>,
    require_display: bool,
    has_display: bool,
    exists: impl FnOnce(&str) -> bool,
) -> Result<String, String> {
    let expanded = if let Some(rest) = path.strip_prefix("~/") {
        let h = home.unwrap_or("");
        format!("{h}/{rest}")
    } else {
        path.to_string()
    };
    let resolved = if expanded.starts_with('/') { expanded } else { format!("/{expanded}") };
    if !exists(&resolved) {
        return Err(format!("No such file: {resolved}"));
    }
    if require_display && !has_display {
        return Err("No desktop on this machine to open it on".into());
    }
    Ok(resolved)
}

/// Pure core of `validate_linux_open`, parameterized on the existence probe so POSIX path
/// semantics (`~/`, relative-to-`/`, error contracts) are tested identically on every OS.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn validate_linux_open_with(
    path: &str,
    home: Option<&str>,
    has_display: bool,
    exists: impl FnOnce(&str) -> bool,
) -> Result<String, String> {
    validate_posix_open_with(path, home, true, has_display, exists)
}

/// Validate and resolve a `file.open` path on Linux/Unix (matching `file_open.sh`/`file_reveal.sh`):
/// expands `~/`, resolves relative paths against `/`, verifies existence, and checks `DISPLAY`/`WAYLAND_DISPLAY`.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
pub fn validate_linux_open(path: &str, home: Option<&str>, has_display: bool) -> Result<String, String> {
    validate_linux_open_with(path, home, has_display, |p| std::path::Path::new(p).exists())
}

/// Validate and resolve a `file.open` path on macOS (matching `file_open.sh`/`file_reveal.sh`):
/// expands `~/`, resolves relative paths against `/`, and verifies existence (no X11/Wayland check).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn validate_macos_open(path: &str, home: Option<&str>) -> Result<String, String> {
    validate_posix_open_with(path, home, false, true, |p| std::path::Path::new(p).exists())
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn macos_open_args(resolved: &str, reveal: bool) -> Vec<String> {
    if reveal {
        vec!["-R".into(), resolved.into()]
    } else {
        vec![resolved.into()]
    }
}

#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn encode_file_uri_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        match ch {
            '%' => out.push_str("%25"),
            ' ' => out.push_str("%20"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
pub fn linux_reveal_dbus_args(resolved: &str) -> Vec<String> {
    let uri = format!("file://{}", encode_file_uri_path(resolved));
    vec![
        "--session".into(),
        "--print-reply".into(),
        "--reply-timeout=3000".into(),
        "--dest=org.freedesktop.FileManager1".into(),
        "--type=method_call".into(),
        "/org/freedesktop/FileManager1".into(),
        "org.freedesktop.FileManager1.ShowItems".into(),
        format!("array:string:{uri}"),
        "string:".into(),
    ]
}

#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
pub fn linux_open_target(resolved: &str, reveal: bool) -> String {
    if reveal {
        std::path::Path::new(resolved)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".to_string())
    } else {
        resolved.to_string()
    }
}

/// Build the primary Linux command (`dbus-send` for reveal, else `BACKPLANE_OPEN` or `xdg-open`)
/// and its argv for `resolved`.
#[cfg(test)]
pub fn linux_primary_open_cmd(resolved: &str, reveal: bool, custom_opener: Option<&str>) -> (String, Vec<String>) {
    let opener = custom_opener.filter(|v| !v.is_empty()).unwrap_or("xdg-open").to_string();
    if reveal {
        ("dbus-send".into(), linux_reveal_dbus_args(resolved))
    } else {
        (opener, vec![linux_open_target(resolved, false)])
    }
}

/// Spawn the desktop opener/revealer detached on Linux so `rpc.file.open` returns immediately
/// after synchronous validation instead of blocking on D-Bus (`ShowItems`, up to 3 s) or pipe EOF.
/// Under `#[cfg(test)]`, records the planned invocation instead of invoking `dbus-send` or `xdg-open`
/// so tests never open real desktop file manager windows.
#[cfg(all(unix, not(target_os = "macos")))]
fn spawn_linux_open(resolved: String, reveal: bool) {
    let custom = std::env::var("BACKPLANE_OPEN").ok().filter(|v| !v.is_empty());
    #[cfg(test)]
    {
        let (program, args) = linux_primary_open_cmd(&resolved, reveal, custom.as_deref());
        record_open(RecordedOpen { resolved, reveal, program, args });
        return;
    }
    #[cfg(not(test))]
    {
        let opener = custom.unwrap_or_else(|| "xdg-open".into());
        tokio::spawn(async move {
            if reveal {
                let mut dbus = crate::proc::tokio_cmd(crate::proc::Kind::Local, "dbus-send");
                dbus.args(linux_reveal_dbus_args(&resolved))
                    .current_dir("/")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                if dbus.status().await.is_ok_and(|s| s.success()) {
                    return;
                }
                let parent = linux_open_target(&resolved, true);
                let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, &opener);
                c.arg(&parent)
                    .current_dir("/")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                if let Ok(mut child) = c.spawn() {
                    let _ = child.wait().await;
                }
            } else {
                let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Local, &opener);
                c.arg(&resolved)
                    .current_dir("/")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                if let Ok(mut child) = c.spawn() {
                    let _ = child.wait().await;
                }
            }
        });
    }
}

pub struct Misc;
impl RpcHandler for Misc {
    fn methods(&self) -> &'static [&'static str] { &["file.open", "pdf.page", "mech.list", "mech.render", "mech.tab", "history.resolve", "boards.list", "files.list", "kicad.components"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let reply = |ok: bool, r: Value| vec![json!({"t":"reply","id":id,"ok":ok,"result":r})];
            match method {
                // the + and - of the Mechanical tab's list (solidcraft/mechtab.rs)
                "mech.tab" => match crate::solidcraft::mechtab::person(hub, p).await { Ok(v) => reply(true, v), Err(e) => reply(false, json!({"text":e})) },
                "file.open" => {
                    // a hub on a copied log acts outside its home nowhere
                    if std::env::var("BACKPLANE_COPY").as_deref() == Ok("1") { return reply(false, json!({"text":"refused: this hub runs on a copy of a log"})) }
                    let mut path = s("path"); if path.contains('\0') { return reply(false, json!({"text":"bad path"})) }
                    // a link in a message names a path from the thread's folder, maybe with a `:line` after it
                    let thread = s("thread");
                    if !thread.is_empty() { if let Some(root) = super::root_of(hub, &thread).await {
                        if let Err(silent) = super::reach::ask(&root.to_string_lossy()).await { return vec![silent.reply(id, &thread)] }
                        path = link_path(&path, &root.to_string_lossy()) } }
                    let reveal = s("how") == "reveal";
                    #[cfg(windows)]
                    {
                        let res = tokio::task::spawn_blocking(move || open_on_windows(&path, reveal)).await
                            .unwrap_or_else(|e| Err(format!("could not open folder: {e}")));
                        match res {
                            Ok(()) => reply(true, json!({"text":""})),
                            Err(e) => reply(false, json!({"text":e})),
                        }
                    }
                    #[cfg(all(unix, not(target_os = "macos")))]
                    {
                        let home = std::env::var("HOME").ok();
                        let has_display = !std::env::var("DISPLAY").unwrap_or_default().is_empty()
                            || !std::env::var("WAYLAND_DISPLAY").unwrap_or_default().is_empty();
                        match validate_linux_open(&path, home.as_deref(), has_display) {
                            Ok(resolved) => {
                                spawn_linux_open(resolved, reveal);
                                reply(true, json!({"text":""}))
                            }
                            Err(e) => reply(false, json!({"text":e})),
                        }
                    }
                    #[cfg(target_os = "macos")]
                    {
                        #[cfg(test)]
                        {
                            let home = std::env::var("HOME").ok();
                            match validate_macos_open(&path, home.as_deref()) {
                                Ok(resolved) => {
                                    let args = macos_open_args(&resolved, reveal);
                                    record_open(RecordedOpen {
                                        resolved,
                                        reveal,
                                        program: "open".into(),
                                        args,
                                    });
                                    reply(true, json!({"text":""}))
                                }
                                Err(e) => reply(false, json!({"text":e})),
                            }
                        }
                        #[cfg(not(test))]
                        {
                            let script = if reveal { FILE_REVEAL } else { FILE_OPEN };
                            let r = super::git::proc("sh", &["-c", script, "sh", &path], "/", &[]).await;
                            if r.code == 0 { reply(true, json!({"text":""})) } else { reply(false, json!({"text":r.out.trim()})) }
                        }
                    }
                }
                "pdf.page" => {
                    let path = s("path"); let page = match p.get("page") { Some(Value::Number(n)) => n.to_string(), Some(Value::String(x)) => x.clone(), _ => "1".into() };
                    let ok_page = !page.is_empty() && page.len() <= 6 && page.bytes().all(|b| b.is_ascii_digit());
                    if !(crate::plat::fs::is_abs(&path) && path.to_lowercase().ends_with(".pdf")) || path.contains('\0') || !ok_page {
                        return reply(true, json!({"pdfPath":path,"pdfPage":page,"pdfErr":"not a PDF path"}))
                    }
                    let dir = hub.cfg.home.join("pdf");
                    let dpi = p.get("dpi").and_then(Value::as_u64).map(|d| d.clamp(72, 300)).unwrap_or(150).to_string();
                    let r = proc_ro("sh", &["-c", PDF, "sh", &path, &page, &dir.to_string_lossy(), &dpi], "/", &[]).await;
                    if r.code == 0 {
                        let mut it = r.out.split('\t'); let png = it.next().unwrap_or("").to_string(); let pages = it.next().unwrap_or("0").trim().to_string();
                        reply(true, json!({"pdfPath":path,"pdfPage":page,"pdfPng":png,"pdfPages":pages}))
                    } else { reply(true, json!({"pdfPath":path,"pdfPage":page,"pdfErr":pdf_why(&r.out)})) }
                }
                "history.resolve" => { // RvJob.resolve: a commit, branch or tag typed in, as the commit it names
                    let (thread, side, rf) = (s("thread"), s("side"), s("ref"));
                    let Some(cwd_p) = super::root_of(hub, &thread).await else { return vec![super::threadpath::refusal(id)] };
                    let cwd = cwd_p.to_string_lossy().into_owned();
                    let err = |why: String| reply(false, json!({"error":why}));
                    if rf.is_empty() || rf.starts_with('-') || rf.contains('\0') { return err(format!("no commit, branch or tag named {rf}")) }
                    if let Err(silent) = super::reach::ask(&cwd).await { let mut r = silent.reply(id, &thread); r["result"]["error"] = json!(silent.to_string()); return vec![r] }
                    let r = proc_ro("sh", &["-c", RESOLVE, "sh", &cwd, &rf], "/", &[]).await;
                    if r.code == 0 { let ls: Vec<&str> = r.out.split('\n').collect(); let at = |i: usize| ls.get(i).map(|x| x.trim()).unwrap_or("");
                        reply(true, json!({"resolved":{"thread":thread,"side":side,"ref":rf,"commit":at(0),"git":at(1),"top":at(2)}})) }
                    else { err(if r.out.trim().is_empty() { format!("could not resolve {rf}") } else { r.out.trim().to_string() }) }
                }
                // the Files search's list (filelist.rs): the project's first 3,000 files, with `more: true` when there are more; with `q`, the
                // best matches among all of them, and `q` again so a late answer is known
                "files.list" => {
                    let thread = s("thread");
                    // `pane` (the Files tab's search, files.tree find): the folder the tab lists, a hardware project's main checkout (mod.rs pane_root)
                    let root = if p.get("pane") == Some(&Value::Bool(true)) { super::pane_root(hub, &thread).await } else { super::root_of(hub, &thread).await };
                    let Some(cwd_p) = root else { return vec![super::threadpath::refusal(id)] };
                    let cwd = cwd_p.to_string_lossy().into_owned();
                    let q = s("q");
                    if let Err(silent) = super::reach::ask(&cwd).await { return vec![silent.reply(id, &thread)] }
                    if !q.trim().is_empty() {
                        return match super::filelist::list(&cwd, &q).await { Ok((files, _)) => reply(true, json!({"files":files,"thread":thread,"q":q})), Err(why) => reply(false, json!({"text":why})) }
                    }
                    match super::filelist::list(&cwd, "").await {
                        Ok((files, more)) => { let mut r = json!({"files":files,"thread":thread}); if more { r["more"] = json!(true); } reply(true, r) }
                        Err(why) => reply(false, json!({"text":why})),
                    }
                }
                // jobs the Rust hub does not run yet: the folder is resolved first (a thread without one is refused as everywhere), then they say so
                "kicad.components" => {
                    if super::root_of(hub, &s("thread")).await.is_none() { return vec![super::threadpath::refusal(id)] }
                    // kicad.components and kicad.renderAsset are called by the web viewer only (src/web/viewer-rpc.js); no GPUI, iOS or Android client sends them
                    vec![json!({"t":"reply","id":id,"ok":false,"error":format!("{method} is served to the web viewer only; this hub has none")})]
                }
                "boards.list" => { // BoardsJob: the project's boards read again, as the card finds them
                    let thread = s("thread");
                    let Some(cwd_p) = super::root_of(hub, &thread).await else { return vec![super::threadpath::refusal(id)] };
                    // a hardware project's boards are in its main checkout: the thread's code worktree holds none of them (design files stay
                    // on main, kicad/canonical.rs), so the list read there was empty and the picker showed only the default board
                    let folder = cwd_p.to_string_lossy().into_owned();
                    let read = super::reach::apart(&folder.clone(), move || async move {
                        let cwd = crate::files::kicad::canonical::design_root(&folder);
                        let found = crate::files::kicad::boards::find(std::path::Path::new(&cwd));
                        let f = crate::files::kicad::project::read(&cwd); // Od.pcb: the folder's own board, from its root
                        let bd = crate::files::kicad::boards::default_board(&cwd, &f.pcb);
                        let list = crate::files::kicad::boards::pick(&found, &bd);
                        let at = std::path::Path::new(&cwd);
                        let systems = crate::files::kicad::system::wire(at, &crate::files::kicad::system::systems(at, &crate::files::kicad::system::found(at)));
                        (cwd, bd, list, systems)
                    }).await;
                    let (cwd, bd, list, systems) = match read { Ok(r) => r, Err(silent) => return vec![silent.reply(id, &thread)] };
                    let mut out = json!({"thread":thread,"board_list":list,"board_default":bd,"systems":systems});
                    if p["activeBoard"] == true {
                        let active = crate::files::kicad::histsteps::active_board(hub, &thread, &cwd, &list).await;
                        out["activeBoard"] = json!(active);
                    }
                    reply(true, out)
                }
                _ => { // mech.list, mech.render
                    let thread = s("thread");
                    let Some(cwd_p) = super::root_of(hub, &thread).await else { return vec![super::threadpath::refusal(id)] };
                    let cwd = match super::reach::design_root(&cwd_p.to_string_lossy()).await { Ok(c) => c, Err(silent) => return vec![silent.reply(id, &thread)] };
                    let (mut rendered, mut err) = (String::new(), String::new());
                    if method == "mech.render" {
                        // mech.render writes renders/<part>.<view>.png into the project's folder: outside a copy's home, so a copy is told, not run
                        if crate::copy::on() { return reply(false, json!({"text":crate::copy::HOME_ONLY})) }
                        let path = s("path");
                        // the model to draw lies in the project: a path from its root, or an absolute path under it
                        // Hub.folder.path.ok, then Mech.render.at: a path from the root or absolute under it, and a model that really lies inside (no link out)
                        if !super::threadpath::path_in(&cwd, &path) { return vec![json!({"t":"reply","id":id,"ok":false,"error":"that path is not in this project"})] }
                        let rel = path.strip_prefix(&format!("{cwd}/")).unwrap_or(&path);
                        if fm::contained(std::path::Path::new(&cwd), rel).is_none() { return reply(false, json!({"text":"that model is unavailable or outside this project"})) }
                        let (code, out) = {
                            let _one = RENDER.acquire().await.ok();
                            let (m, c, home) = (path.clone(), cwd.clone(), hub.cfg.home.clone());
                            let r = tokio::task::spawn_blocking(move || { use crate::files::kicad::{render, stepglb};
                                let r = std::panic::catch_unwind(|| render::run(&[m.as_str()], &c, &stepglb::machine(&home)));
                                #[cfg(all(target_os = "linux", target_env = "gnu"))] unsafe { libc::malloc_trim(0); }
                                r }).await;
                            match r { Ok(Ok(r)) => (r.code, r.out), _ => (1, "backplane-hub --render: the renderer stopped".to_string()) }
                        };
                        err = mech_error(code, &out); rendered = path;
                    }
                    let l = super::mech_list::run(&cwd).await;
                    let cfg = { let r = cwd.clone(); tokio::task::spawn_blocking(move || crate::present::viewer::mech_primary(&r)).await.unwrap_or_default() };
                    // the catalog (solidcraft/catalog.rs): what each file is, read from the designs' links, and the file on show (`path`, the
                    // client's choice; else the project's default), the same picture GPUI's Mech page gets as `viewer.mech`
                    let (cr, th, chosen) = (cwd.clone(), thread.clone(), crate::present::viewer::rel_in(&cwd, &s("path")));
                    let catalog = tokio::task::spawn_blocking(move || { let ps = crate::present::viewer::parts_of(&cr, &th, &chosen); crate::present::viewer::mech_json(&cr, &th, &ps, &chosen) }).await.unwrap_or(Value::Null);
                    if method == "mech.render" { reply(true, json!({"mech":l.out,"root":cwd,"thread":thread,"rendered":rendered,"error":err,"primary":cfg,"catalog":catalog})) }
                    else if l.code == 0 { reply(true, json!({"mech":l.out,"root":cwd,"thread":thread,"primary":cfg,"catalog":catalog})) } else { reply(false, json!({"text":l.out})) }
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn render_errors_keep_the_detail_from_both_program_names() {
        for name in ["backplane-hub", "backplane"] {
            let detail = format!("{name} --render: could not write view.png");
            assert_eq!(mech_error(1, &format!("loader message\n{detail}\nfailed")), detail);
        }
        assert_eq!(mech_error(1, ""), "backplane-hub --render failed (exit 1)");
        assert_eq!(mech_error(0, "loader message"), "");
    }

    #[test] fn win_explorer_open_arg_guards_executables_and_bad_paths() {
        assert!(win_explorer_open_arg("", None, false, true).unwrap_err().contains("No such file"));
        assert!(win_explorer_open_arg(r#"C:\Users\person\bad"dir"#, None, false, true).unwrap_err().contains("bad path"));
        assert!(win_explorer_open_arg("C:\\Users\\person\\bad\0dir", None, false, true).unwrap_err().contains("bad path"));
        for p in [r"C:\proj\mfg\x.bat", r"C:\a\run.EXE", r"C:\a\script.ps1", r"C:\a\shortcut.lnk"] {
            let expected = format!(r#"/select,"{p}""#);
            assert_eq!(win_explorer_open_arg(p, None, false, false).unwrap(), expected, "{p}");
        }
        assert_eq!(win_explorer_open_arg(r"C:\a\dir.exe", None, false, true).unwrap(), r#""C:\a\dir.exe""#);
        assert_eq!(win_explorer_open_arg(r"C:\a\board.pdf", None, false, false).unwrap(), r#""C:\a\board.pdf""#);
        assert_eq!(win_explorer_open_arg(r"C:\a\img.png", None, false, false).unwrap(), r#""C:\a\img.png""#);
        assert_eq!(win_explorer_open_arg(r"C:\a\img.png", None, true, false).unwrap(), r#"/select,"C:\a\img.png""#);
    }

    #[test] fn validate_linux_open_preserves_error_contracts_and_tilde_expansion() {
        let ok_file = "/home/user/doc.txt";
        let exists = |p: &str| p == ok_file || p == "/doc.txt" || p == "/rel/doc.txt";
        assert_eq!(validate_linux_open_with(ok_file, None, true, exists).unwrap(), ok_file);
        assert_eq!(
            validate_linux_open_with("~/doc.txt", Some("/home/user"), true, exists).unwrap(),
            ok_file
        );
        assert_eq!(validate_linux_open_with("~/doc.txt", None, true, exists).unwrap(), "/doc.txt");
        assert_eq!(validate_linux_open_with("rel/doc.txt", None, true, exists).unwrap(), "/rel/doc.txt");
        assert_eq!(
            validate_linux_open_with(ok_file, None, false, exists).unwrap_err(),
            "No desktop on this machine to open it on"
        );
        assert_eq!(
            validate_linux_open_with("/home/user/nope.txt", None, true, exists).unwrap_err(),
            "No such file: /home/user/nope.txt"
        );
        assert_eq!(
            validate_linux_open_with("/home/user/nope.txt", None, false, exists).unwrap_err(),
            "No such file: /home/user/nope.txt"
        );
    }

    #[cfg(unix)]
    #[test] fn validate_linux_open_checks_real_filesystem_on_unix() {
        let dir = crate::plat::tmp::dir("file-open-linux");
        let f = dir.join("doc.txt");
        std::fs::write(&f, "hi").unwrap();
        let f_str = f.to_string_lossy().into_owned();
        assert_eq!(validate_linux_open(&f_str, None, true).unwrap(), f_str);
        assert_eq!(
            validate_linux_open("~/doc.txt", Some(&dir.to_string_lossy()), true).unwrap(),
            f_str
        );
        assert_eq!(
            validate_linux_open(&f_str, None, false).unwrap_err(),
            "No desktop on this machine to open it on"
        );
        let missing = dir.join("nope.txt");
        let missing_str = missing.to_string_lossy().into_owned();
        assert_eq!(
            validate_linux_open(&missing_str, None, true).unwrap_err(),
            format!("No such file: {missing_str}")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test] fn linux_and_macos_open_argument_construction() {
        let path = "/home/user/My Board #1?v=100%/a.kicad_pcb";
        let (prog, args) = linux_primary_open_cmd(path, true, None);
        assert_eq!(prog, "dbus-send");
        assert!(args.iter().any(|a| a == "--dest=org.freedesktop.FileManager1"));
        assert!(args.iter().any(|a| a == "org.freedesktop.FileManager1.ShowItems"));
        assert!(args.iter().any(|a| a == "array:string:file:///home/user/My%20Board%20%231%3Fv=100%25/a.kicad_pcb"), "{args:?}");
        assert_eq!(linux_open_target(path, true), "/home/user/My Board #1?v=100%");
        assert_eq!(linux_open_target(path, false), path);
        assert_eq!(linux_primary_open_cmd(path, false, None), ("xdg-open".into(), vec![path.into()]));
        assert_eq!(linux_primary_open_cmd(path, false, Some("/tmp/my-open")), ("/tmp/my-open".into(), vec![path.into()]));

        assert_eq!(macos_open_args(path, true), vec!["-R".to_string(), path.to_string()]);
        assert_eq!(macos_open_args(path, false), vec![path.to_string()]);
        assert_eq!(
            validate_posix_open_with("~/doc.txt", Some("/Users/user"), false, false, |p| p == "/Users/user/doc.txt").unwrap(),
            "/Users/user/doc.txt"
        );
        assert_eq!(
            validate_posix_open_with("/Users/user/missing", None, false, false, |_| false).unwrap_err(),
            "No such file: /Users/user/missing"
        );
    }
}
