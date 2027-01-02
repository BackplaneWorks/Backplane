//! Windows: a release unpacked from its zip installs itself where the guard can look after it (updates, restarts, rollback), when the person says so.
//! The layout is install.sh's: `<prefix>/builds/<tag>/` (the whole release), `<prefix>/CURRENT` (the tag), `<prefix>/backplane.exe` (the guard,
//! which with no arguments opens CURRENT's app: the Start-menu shortcut points at it, so it survives updates). `<prefix>` is
//! `BACKPLANE_PREFIX` when set to a Windows absolute path, else `%LOCALAPPDATA%\Backplane`. Uninstalling is docs/install.md's.
#[cfg(any(windows, test))]
use std::path::{Path, PathBuf};

/// What an unpacked release has beside its client: the guard, the hub and the commit it was built from.
#[cfg(windows)]
/* i18n-ok: file and env names */ pub const RELEASE_FILES: [&str; 3] = ["backplane.exe", "backplane-hub.exe", "COMMIT"];

/// Whether to ask: a client started with no `--url` (`pending`), not already run by a guard, not pointed at a hub by `BACKPLANE_HUB_BIN`
/// (a test or a dev run), from a folder that is an unpacked release (`has` says which files are beside it), and not already in `<prefix>/builds`.
#[cfg(windows)]
pub fn offer(pending: bool, guarded: bool, hub_bin_env: bool, under_prefix: bool, has: impl Fn(&str) -> bool) -> bool {
    pending && !guarded && !hub_bin_env && !under_prefix && RELEASE_FILES.iter().all(|f| has(f))
}

/// `--install [DIR]`, the headless install (CI, scripts): no question, DIR or the default prefix. None when the arguments ask for none.
#[cfg(windows)]
pub fn install_arg(args: &[String]) -> Option<Option<PathBuf>> {
    match args.get(1).map(String::as_str) { Some("--install") => Some(args.get(2).filter(|d| !d.starts_with("--")).map(PathBuf::from)), _ => None }
}

/// The tag of this build's folder: `v` and the release version (the updater names its builds the same way).
/* i18n-ok: file and env names */ pub fn tag() -> String { format!("v{}", crate::build_version::VERSION) }

/// Canonicalize `p` or, when it does not exist yet, its nearest existing ancestor plus the remaining components.
#[cfg(any(windows, test))]
fn resolve_for_compare(p: &Path) -> PathBuf {
    if let Ok(c) = bp_plat::plat::fs::canonicalize(p) { return c }
    let mut tail = Vec::new();
    let mut cur = p;
    while let Some(name) = cur.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else { break };
        cur = parent;
        if let Ok(mut c) = bp_plat::plat::fs::canonicalize(cur) {
            for seg in tail.into_iter().rev() { c.push(seg); }
            return c;
        }
    }
    p.to_path_buf()
}

/// Normalize a path string for Windows-aware equality/prefix comparison (unify separators, trim trailing slashes except drive roots, lowercase on Windows).
#[cfg(any(windows, test))]
fn norm_cmp(p: &Path, case_insensitive: bool) -> String {
    let raw = p.to_string_lossy();
    let mut s = raw.replace('/', "\\");
    let trimmed = s.trim_end_matches('\\');
    s = if trimmed.len() == 2 && trimmed.as_bytes()[0].is_ascii_alphabetic() && trimmed.as_bytes()[1] == b':' {
        format!("{trimmed}\\")
    } else if trimmed.is_empty() && raw.starts_with(['/', '\\']) {
        "\\".into()
    } else {
        trimmed.to_string()
    };
    if case_insensitive { s.to_ascii_lowercase() } else { s }
}

/// Whether `a` and `b` name the same directory (case-insensitive and separator-insensitive on Windows).
#[cfg(any(windows, test))]
fn path_eq(a: &Path, b: &Path, windows: bool) -> bool {
    norm_cmp(&resolve_for_compare(a), windows) == norm_cmp(&resolve_for_compare(b), windows)
}

/// Whether `candidate` is equal to or inside `root` (prevents recursive self-copy when installing into the extracted release folder).
#[cfg(any(windows, test))]
fn path_same_or_inside(candidate: &Path, root: &Path, windows: bool) -> bool {
    let c = norm_cmp(&resolve_for_compare(candidate), windows);
    let r = norm_cmp(&resolve_for_compare(root), windows);
    if c == r { return true }
    if r.ends_with('\\') { return c.starts_with(&r) }
    c.starts_with(&format!("{r}\\"))
}

/// Lays the release in `src` out under `prefix` and answers the installed client. The build is copied beside `builds/<tag>` and renamed into
/// place (whole or not at all); an existing `builds/<tag>` is kept. The guard is replaced by rename (Windows lets a running program be renamed,
/// not overwritten). CURRENT is written only when there is none: a later version on an installed machine moves through the guard
/// (`backplane hub update`), which checks it and can go back.
#[cfg(any(windows, test))]
pub fn install(src: &Path, prefix: &Path, tag: &str) -> std::io::Result<PathBuf> {
    let builds = prefix.join("builds");
    let dest = builds.join(tag);
    let tmp = builds.join(format!(".install-{}-{}", tag, std::process::id()));
    if path_same_or_inside(prefix, src, cfg!(windows))
        || path_same_or_inside(&builds, src, cfg!(windows))
        || path_same_or_inside(&dest, src, cfg!(windows))
        || path_same_or_inside(&tmp, src, cfg!(windows))
        || path_same_or_inside(src, &dest, cfg!(windows))
        || path_same_or_inside(src, &tmp, cfg!(windows))
    {
        /* i18n-ok: install error */ return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "install folder cannot overlap the extracted release folder"));
    }
    std::fs::create_dir_all(&builds)?;
    if !dest.join("backplane-gpui.exe").is_file() {
        let _ = std::fs::remove_dir_all(&tmp);
        // Another attempt gets another PID. Return the space now, especially on a full disk.
        if let Err(e) = copy_tree(src, &tmp).and_then(|()| {
            let _ = std::fs::remove_dir_all(&dest);
            std::fs::rename(&tmp, &dest)
        }) {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
    }
    let guard = prefix.join("backplane.exe");
    let fresh = prefix.join(format!(".backplane-{}.exe", std::process::id()));
    if let Err(e) = std::fs::copy(dest.join("backplane.exe"), &fresh) {
        let _ = std::fs::remove_file(&fresh);
        return Err(e);
    }
    let _ = std::fs::remove_file(prefix.join("backplane.exe.old"));
    // A previous install may still be running from backplane.exe.old. Use the
    // same disposable names as guard refresh, which collects them later.
    let old = prefix.join(format!(".backplane-{}.exe.old", std::process::id()));
    let replacing = guard.exists();
    if replacing {
        let _ = std::fs::remove_file(&old);
        if let Err(e) = std::fs::rename(&guard, &old) {
            let _ = std::fs::remove_file(&fresh);
            return Err(e);
        }
    }
    if let Err(e) = std::fs::rename(&fresh, &guard) {
        if replacing { let _ = std::fs::rename(&old, &guard); }
        let _ = std::fs::remove_file(&fresh);
        return Err(e);
    }
    if replacing { let _ = std::fs::remove_file(&old); }
    /* i18n-ok: file and env names */ let current = prefix.join("CURRENT");
    if !current.is_file() { let t = prefix.join(".CURRENT.tmp"); std::fs::write(&t, format!("{tag}\n"))?; std::fs::rename(&t, &current)?; }
    // nothing here moves CURRENT: no one has started this build yet. The note names it, and is tried with a way back: by the app's next launch
    // where its hub is on another machine, by the guard where it runs the hub here (appkeep.rs; `hand_over` tells a running one).
    let cur = crate::appkeep::current(prefix);
    if !cur.is_empty() && crate::appkeep::newer(tag, &cur) {
        crate::appkeep::set_manual_next(prefix, tag)?;
    }
    Ok(dest.join("backplane-gpui.exe"))
}

/// How the noted build reaches the guard of the hub on this computer.
#[cfg(any(windows, test))]
#[derive(Debug, PartialEq)]
pub enum HandOver { Nothing, Ask, AtStart }
/// `home`: this computer's hub, None when the app uses one on another machine. Only the guard that runs its hub from `prefix` is ever spoken to.
#[cfg(any(windows, test))]
pub fn hand_over(prefix: &Path, tag: &str, home: Option<&Path>) -> HandOver {
    let Some(home) = home else { return HandOver::Nothing };
    if crate::appkeep::noted(prefix, &crate::appkeep::current(prefix)).as_deref() != Some(tag) { return HandOver::Nothing }
    /* i18n-ok: file names */ let started = std::fs::read_to_string(home.join("guard").join("launch.json")).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
    let Some(builds) = started.as_ref().and_then(|v| v["builds"].as_str()).filter(|s| !s.is_empty()) else { return HandOver::Nothing };
    if !path_eq(Path::new(builds), prefix, cfg!(windows)) { return HandOver::Nothing }
    // written for a running guard as well: it, and the request with it, may end before the build is proven (the PC restarts)
    let kept = crate::appkeep::set_start_home(prefix, home).is_ok();
    if crate::launch::guard_running(home) { HandOver::Ask } else if kept { HandOver::AtStart } else { HandOver::Nothing }
}
/// The home the app would open here, None when its hub is on another machine.
#[cfg(windows)]
fn local_home() -> Option<PathBuf> {
    if let Some(h) = std::env::var_os("BACKPLANE_HOME").filter(|h| !h.is_empty()) { return Some(h.into()) }
    let list = crate::hubs::load();
    if list.first().is_some_and(|h| !h.is_local()) { return None }
    if let Some((_, token)) = crate::hubs::local_target(&list) { return crate::launch::home_of_token(&token) }
    let saved = crate::launch::load();
    if !saved.url.is_empty() { return None }
    if saved.home.is_empty() { crate::launch::default_here() } else { Some(saved.home.into()) }
}
/// Asks the running guard for the update (it goes back if the build fails). It waits for running turns by itself; Setup waits half a minute at most.
#[cfg(windows)]
fn ask_guard(prefix: &Path, tag: &str, home: &Path) {
    use std::process::Stdio;
    let mut c = std::process::Command::new(crate::appkeep::guard_of(prefix, tag));
    /* i18n-ok: CLI arguments */ c.args(["hub", "update", tag, "--when-idle", "--home"]).arg(home).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    crate::launch::detached(&mut c);
    let status = || std::fs::read_to_string(home.join("guard").join("status.json")).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).unwrap_or_default(); // i18n-ok: status file
    let before = status()["hubPid"].clone();
    let Ok(mut child) = c.spawn() else { return };
    // it stays until the build is proven (a minute); here only until its hub answers, so that the app opens onto a hub that runs
    // (the status names the new build a moment before the old hub ends, so its process must be another one)
    let runs = || { let v = status(); v["build"] == tag && v["state"] == "running" && v["hubPid"].as_u64().is_some_and(|p| p != 0) && v["hubPid"] != before };
    for _ in 0..300 { if !matches!(child.try_wait(), Ok(None)) || runs() { return } std::thread::sleep(std::time::Duration::from_millis(100)); }
}

#[cfg(any(windows, test))]
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?; let t = e.file_type()?;
        if t.is_symlink() { continue } // a release has none; never follow one out of the folder
        if t.is_dir() { copy_tree(&e.path(), &to.join(e.file_name()))? } else { std::fs::copy(e.path(), to.join(e.file_name()))?; }
    }
    Ok(())
}

/// Default Windows install prefix: `BACKPLANE_PREFIX` when set to a Windows absolute path, else `%LOCALAPPDATA%\Backplane`.
#[cfg(any(windows, test))]
pub fn default_prefix_in(env: bp_plat::plat::dirs::Env) -> Option<PathBuf> {
    crate::plat::win_prefix_in(env)
}
#[cfg(windows)]
fn default_prefix() -> Option<PathBuf> {
    default_prefix_in(&bp_plat::plat::dirs::process_env)
}

/// Validate and normalize an explicit Windows `--install DIR` argument using the same rules as `BACKPLANE_PREFIX`.
#[cfg(any(windows, test))]
pub fn clean_install_dir(raw: &Path) -> Result<PathBuf, String> {
    let s = raw.to_string_lossy();
    bp_plat::plat::dirs::clean_win_dir(&s)
        .map(PathBuf::from)
        /* i18n-ok: CLI error before window opens */ .ok_or_else(|| format!("--install: invalid Windows directory path: {}", s.trim()))
}

/// Whether `--install [DIR]` should update the Start-menu entry: when no explicit DIR was given (using `BACKPLANE_PREFIX` or
/// `%LOCALAPPDATA%\Backplane`), or when the explicit DIR matches the default `%LOCALAPPDATA%\Backplane` install.
#[cfg(any(windows, test))]
pub fn should_create_shortcut(explicit_dir: Option<&Path>, prefix: &Path, local_default: Option<&Path>) -> bool {
    explicit_dir.is_none() || local_default.is_some_and(|d| path_eq(d, prefix, true))
}

/// `backplane-gpui.exe --install [DIR]`: lay this unpacked release out in DIR (default `BACKPLANE_PREFIX` or `%LOCALAPPDATA%\Backplane`,
/// which also gets the Start-menu entry) with no question, print the installed client's path and end: 0 done, 2 not an unpacked release, 1 the copy failed.
/// Then `DIR\backplane.exe hub run --home H --port N --builds DIR -- --foreground` starts the guard for a home, as the client would.
#[cfg(windows)]
pub fn headless(dir: Option<PathBuf>) -> i32 {
    let Ok(me) = std::env::current_exe() else { return 1 };
    let Some(src) = me.parent() else { return 1 };
    if !RELEASE_FILES.iter().all(|f| src.join(f).is_file()) { eprintln!("--install: {} is not an unpacked release (it needs {})", src.display(), RELEASE_FILES.join(", ")); return 2 }
    let clean_dir = match dir.as_deref().map(clean_install_dir) {
        Some(Ok(p)) => Some(p),
        Some(Err(why)) => { eprintln!("{why}"); return 2 }
        None => None,
    };
    let default = default_prefix();
    let local_default = std::env::var_os("LOCALAPPDATA").filter(|p| !p.is_empty()).map(|p| PathBuf::from(p).join("Backplane"));
    let Some(prefix) = clean_dir.clone().or(default) else { eprintln!("--install: no folder given, no BACKPLANE_PREFIX and no LOCALAPPDATA"); return 2 };
    match install(src, &prefix, &tag()) {
        Ok(app) => {
            if should_create_shortcut(clean_dir.as_deref(), &prefix, local_default.as_deref()) { shortcut(&prefix) }
            let (t, home) = (tag(), local_home());
            if let (HandOver::Ask, Some(h)) = (hand_over(&prefix, &t, home.as_deref()), &home) { ask_guard(&prefix, &t, h) }
            println!("{}", app.display());
            0
        }
        Err(e) => { eprintln!("--install: {e}"); 1 }
    }
}

/// Prepare a tracked trial before spawning a manually installed newer build (`maybe_install`), acquiring an exclusive `clients.lock` and
/// ensuring no live trial or guard owns the prefix. Keeps `clients.lock` held until the child's PID is recorded or cleaned up.
#[cfg(any(windows, test))]
pub(crate) fn prepare_upgrade_trial(prefix: &Path, tag: &str) -> Option<(String, std::fs::File)> {
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(prefix.join("clients.lock")).ok()?;
    lock.try_lock().ok()?;
    let cur = crate::appkeep::current(prefix);
    if cur.is_empty() || !crate::appkeep::newer(tag, &cur) { return None; }
    let nonce = format!("inst-{}-{}", std::process::id(), crate::appkeep::now());
    crate::appkeep::begin_if_no_live_trial(prefix, tag, &cur, std::process::id(), &nonce).ok()?;
    Some((nonce, lock))
}

/// Windows, before the window opens: when `offer` says so, ask; on Install, install and start the installed client with the same arguments.
/// Answers true when this process should end (the installed one runs). Not now, or a failed install, runs this one as it is.
#[cfg(windows)]
pub fn maybe_install(pending: bool) -> bool {
    let Ok(me) = std::env::current_exe() else { return false };
    let Some(dir) = me.parent() else { return false };
    let Some(prefix) = default_prefix() else { return false };
    let under = path_same_or_inside(dir, &prefix.join("builds"), true);
    let guarded = crate::launch::guarded_install(&me).is_some();
    if !offer(pending, guarded, std::env::var_os("BACKPLANE_HUB_BIN").is_some(), under, |f| dir.join(f).is_file()) { return false }
    if !ask(&prefix) { return false }
    let t = tag();
    let app = match install(dir, &prefix, &t) {
        Ok(a) => a,
        Err(e) => { say(&crate::i18n::tf("gpui.install.failed", &[("dir", prefix.display().to_string().into()), ("why", e.to_string().into())])); return false }
    };
    shortcut(&prefix);
    use std::os::windows::process::CommandExt;
    let held = prepare_upgrade_trial(&prefix, &t);
    let mut cmd = std::process::Command::new(&app);
    cmd.args(std::env::args_os().skip(1)).creation_flags(0x0000_0200);
    if let Some((ref n, _)) = held { cmd.env(crate::selfupdate::TRIAL_ENV, n); }
    match cmd.spawn() {
        Ok(child) => {
            if let Some((ref n, lock)) = held {
                crate::appkeep::update_trial_pid(&prefix, &t, n, child.id());
                drop(lock);
            }
            true
        }
        Err(_) => {
            if let Some((ref n, lock)) = held {
                crate::appkeep::forget_if_nonce(&prefix, n);
                drop(lock);
            }
            false
        }
    }
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }

/// One question with two buttons, Install and Not now (a task dialog: comctl32 v6, which gpui's manifest asks for).
#[cfg(windows)]
fn ask(prefix: &Path) -> bool {
    use windows_sys::Win32::UI::Controls::{TaskDialogIndirect, TASKDIALOGCONFIG, TASKDIALOG_BUTTON};
    let (title, main, body) = (wide("Backplane"), wide(&crate::i18n::tf("gpui.install.ask", &[("dir", prefix.display().to_string().into())])), wide(&crate::i18n::trs("Needed for updates. Not now runs it from this folder and asks again next time.")));
    let (b1, b2) = (wide(&crate::i18n::trs("Install")), wide(&crate::i18n::trs("Not now")));
    let buttons = [TASKDIALOG_BUTTON { nButtonID: 100, pszButtonText: b1.as_ptr() }, TASKDIALOG_BUTTON { nButtonID: 101, pszButtonText: b2.as_ptr() }];
    let mut c: TASKDIALOGCONFIG = unsafe { std::mem::zeroed() };
    c.cbSize = std::mem::size_of::<TASKDIALOGCONFIG>() as u32;
    c.pszWindowTitle = title.as_ptr(); c.pszMainInstruction = main.as_ptr(); c.pszContent = body.as_ptr();
    c.cButtons = buttons.len() as u32; c.pButtons = buttons.as_ptr(); c.nDefaultButton = 100;
    let mut pressed = 0i32;
    let hr = unsafe { TaskDialogIndirect(&c, &mut pressed, std::ptr::null_mut(), std::ptr::null_mut()) };
    hr == 0 && pressed == 100
}

#[cfg(windows)]
fn say(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_OK};
    let (t, m) = (wide("Backplane"), wide(text));
    unsafe { MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), MB_OK); }
}

/// The Start-menu entry: `<prefix>\backplane.exe` (the guard opens CURRENT's app), started minimised so its console stays out of sight.
#[cfg(windows)]
fn shortcut(prefix: &Path) {
    let Some(appdata) = std::env::var_os("APPDATA") else { return };
    /* i18n-ok: file and env names */ let lnk = PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\Backplane.lnk");
    let q = |p: &Path| p.display().to_string().replace('\'', "''");
    /* i18n-ok: a PowerShell command */ let ps = format!("$s = (New-Object -ComObject WScript.Shell).CreateShortcut('{}'); $s.TargetPath = '{}'; $s.WorkingDirectory = '{}'; $s.WindowStyle = 7; $s.IconLocation = '{},0'; $s.Description = 'Backplane'; $s.Save()",
        q(&lnk), q(&prefix.join("backplane.exe")), q(prefix), q(&prefix.join("backplane.exe")));
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    let _ = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &ps]) // i18n-ok: PowerShell CLI args
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .status();
}

#[cfg(windows)]
fn contains_ci(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle))
}

#[cfg(windows)]
fn contains_utf16le_ci(haystack: &[u8], needle: &str) -> bool {
    let pat: Vec<u8> = needle.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    if pat.is_empty() { return false }
    haystack.windows(pat.len()).any(|w| {
        w.chunks_exact(2).zip(pat.chunks_exact(2)).all(|(a, b)| {
            let ca = u16::from_le_bytes([a[0], a[1]]);
            let cb = u16::from_le_bytes([b[0], b[1]]);
            if ca < 128 && cb < 128 { (ca as u8).eq_ignore_ascii_case(&(cb as u8)) } else { ca == cb }
        })
    })
}

/// Fast pre-filter on raw `.lnk` bytes: true when the shortcut still references a versioned `builds\` path or `backplane-gpui`
/// (from pre-#1228 installs) so already-migrated `<prefix>\backplane.exe,0` shortcuts never spawn PowerShell.
#[cfg(windows)]
pub fn shortcut_bytes_need_icon_repair(raw: &[u8]) -> bool {
    for pat in ["\\builds\\", "backplane-gpui"] { // i18n-ok: Windows shortcut byte signature
        if contains_ci(raw, pat.as_bytes()) || contains_utf16le_ci(raw, pat) { return true }
    }
    false
}

/// Chooses `<prefix>\backplane.exe` when it embeds an icon (survives future upgrades), else falls back to `current_exe` when it does.
#[cfg(windows)]
pub fn choose_icon_exe(guard: PathBuf, guard_has: bool, app: PathBuf, app_has: bool) -> Option<PathBuf> {
    if guard_has { Some(guard) } else if app_has { Some(app) } else { None }
}

/// PowerShell snippet that updates `Backplane.lnk` `IconLocation` only if `TargetPath` points to `<prefix>\backplane.exe`.
#[cfg(windows)]
pub fn shortcut_icon_repair_ps(lnk: &Path, prefix: &Path, icon_exe: &Path) -> String {
    let q = |p: &Path| p.display().to_string().replace('\'', "''");
    let guard = prefix.join("backplane.exe"); // i18n-ok: Windows binary name
    let want_icon = format!("{},0", q(icon_exe)); // i18n-ok: Windows icon location
    // The shell hands back TargetPath in its own spelling: a prefix written with an 8.3 short name (C:\Users\RUNNER~1\...) comes back long, so the
    // two are also compared as the file system's short paths (the same file either way) before the shortcut is said to be someone else's.
    format!("$lnk = '{}'; $guard = '{}'; $want = '{}'; $sh = New-Object -ComObject WScript.Shell; $s = $sh.CreateShortcut($lnk); $same = $s.TargetPath -ieq $guard; if (-not $same) {{ try {{ $fs = New-Object -ComObject Scripting.FileSystemObject; $same = $fs.GetFile($s.TargetPath).ShortPath -ieq $fs.GetFile($guard).ShortPath }} catch {{ $same = $false }} }}; if ($same -and $s.IconLocation -ine $want) {{ $s.IconLocation = $want; $s.Save() }}", q(lnk), q(&guard), want_icon) // i18n-ok: PowerShell shortcut migration
}

#[cfg(windows)]
fn exe_has_icon(path: &Path) -> bool {
    if !path.is_file() { return false }
    let w: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
    let n = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PrivateExtractIconsW(w.as_ptr(), 0, 32, 32, std::ptr::null_mut(), std::ptr::null_mut(), 0, 0) };
    n > 0 && n != u32::MAX
}

/// Repairs a legacy Start-menu `Backplane.lnk` whose `IconLocation` still points into `builds\...` (or `backplane-gpui.exe`).
#[cfg(windows)]
pub fn repair_start_menu_shortcut_in(appdata: &Path, prefix: &Path, current_exe: &Path) -> bool {
    let lnk = appdata.join("Microsoft").join("Windows").join("Start Menu").join("Programs").join("Backplane.lnk"); // i18n-ok: Windows Start Menu path
    let Ok(raw) = std::fs::read(&lnk) else { return false };
    if !shortcut_bytes_need_icon_repair(&raw) { return false }
    let Some(icon_exe) = choose_icon_exe(prefix.join("backplane.exe"), exe_has_icon(&prefix.join("backplane.exe")), current_exe.to_path_buf(), exe_has_icon(current_exe)) else { return false }; // i18n-ok: Windows binary name
    let ps = shortcut_icon_repair_ps(&lnk, prefix, &icon_exe);
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &ps]) // i18n-ok: PowerShell CLI args
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .status()
        .is_ok_and(|s| s.success())
}

/// Background self-heal on Windows when running from an installed `CURRENT` build: refreshes a stale `<prefix>\backplane.exe`
/// (e.g. upgraded from a pre-#1228/#1672 guard) and migrates any legacy Start-menu shortcut pointing at deleted/iconless builds.
#[cfg(windows)]
pub fn heal_installed_guard_and_shortcut() {
    let Ok(me) = std::env::current_exe() else { return };
    let Some((_, prefix)) = crate::launch::guarded_install(&me) else { return };
    let Some(tag) = me.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()) else { return };
    let appdata = std::env::var_os("APPDATA").filter(|p| !p.is_empty()).map(PathBuf::from);
    let _ = std::thread::Builder::new().name("win-shortcut-repair".into()).spawn(move || { // i18n-ok: thread name
        if crate::appkeep::current(&prefix) == tag {
            crate::appkeep::refresh_guard(&prefix, &tag);
        }
        if let Some(appdata) = appdata {
            repair_start_menu_shortcut_in(&appdata, &prefix, &me);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> crate::tmp::TempDir { crate::tmp::dir(&format!("inst-{n}")) }
    /// Tries until it works, 10 s at most: a program another test starts just then has a copy of every open file until it runs, and with it a lock dropped here.
    fn soon<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
        for _ in 0..1000 { if let Some(x) = f() { return x } std::thread::sleep(std::time::Duration::from_millis(10)); }
        panic!("not within 10 s: {what}")
    }

    #[test] fn a_failed_copy_gives_back_its_staging_folder() {
        let (src, pre) = (tmp("missing-source"), tmp("failed-copy"));
        std::fs::create_dir_all(pre.join("builds/v1")).unwrap();
        std::fs::write(pre.join("CURRENT"), "v1").unwrap();
        let e = install(&src.join("gone"), &pre, "v2").unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
        assert_eq!(std::fs::read_dir(pre.join("builds")).unwrap().count(), 1);
        assert!(pre.join("builds/v1").is_dir());
        assert_eq!(std::fs::read_to_string(pre.join("CURRENT")).unwrap(), "v1");
    }
    #[test] fn the_install_is_install_sh_s_layout_and_keeps_what_is_there() {
        let (src, pre) = (tmp("src"), tmp("pre"));
        for f in ["backplane-gpui.exe", "backplane-hub.exe", "backplane.exe", "COMMIT"] { std::fs::write(src.join(f), f).unwrap(); }
        std::fs::create_dir_all(src.join("assets/icon")).unwrap(); std::fs::write(src.join("assets/icon/a.svg"), "svg").unwrap();
        std::fs::create_dir_all(src.join("licenses/rust")).unwrap(); std::fs::write(src.join("licenses/rust/hub.txt"), "notices").unwrap();
        let app = install(&src, &pre, "v0.15.0").unwrap();
        assert_eq!(app, pre.join("builds/v0.15.0/backplane-gpui.exe")); assert!(app.is_file());
        assert_eq!(std::fs::read_to_string(pre.join("builds/v0.15.0/assets/icon/a.svg")).unwrap(), "svg");
        assert_eq!(std::fs::read_to_string(pre.join("builds/v0.15.0/licenses/rust/hub.txt")).unwrap(), "notices", "the notices come with the build (Settings > About names them)");
        assert_eq!(std::fs::read_to_string(pre.join("backplane.exe")).unwrap(), "backplane.exe");
        assert_eq!(std::fs::read_to_string(pre.join("CURRENT")).unwrap(), "v0.15.0\n");
        // An earlier guard still occupies the fixed backup name.
        std::fs::create_dir(pre.join("backplane.exe.old")).unwrap();
        // a second release: its build is added, the guard replaced, CURRENT left to the guard to move
        std::fs::write(src.join("backplane.exe"), "guard 2").unwrap();
        install(&src, &pre, "v0.15.1").unwrap();
        assert!(pre.join("builds/v0.15.1/backplane-gpui.exe").is_file() && pre.join("builds/v0.15.0/backplane-gpui.exe").is_file());
        assert_eq!(std::fs::read_to_string(pre.join("backplane.exe")).unwrap(), "guard 2");
        assert_eq!(std::fs::read_to_string(pre.join("CURRENT")).unwrap(), "v0.15.0\n", "the guard moves CURRENT, after its health check");
        assert_eq!(crate::appkeep::next(&pre), "v0.15.1", "or, with no guard, the app's next launch tries it");
        let left: Vec<String> = std::fs::read_dir(pre.join("builds")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(left.iter().all(|n| !n.starts_with('.')), "no scratch left: {left:?}");
        #[cfg(windows)] assert!(crate::launch::guarded_install(&app).is_some(), "the installed client is run by the guard");
        let _ = (std::fs::remove_dir_all(&src), std::fs::remove_dir_all(&pre));
    }
    #[test] fn upgrade_trial_respects_guard_lock_and_promotes_without_guard() {
        let (src, pre) = (tmp("upg-src"), tmp("upg-pre"));
        for f in ["backplane-gpui.exe", "backplane-hub.exe", "backplane.exe", "COMMIT"] { std::fs::write(src.join(f), f).unwrap(); }
        install(&src, &pre, "v0.15.0").unwrap();
        assert_eq!(crate::appkeep::current(&pre), "v0.15.0");

        // When a guard holds .guard.lock, the installer leaves the note and nothing else: no app moves under a guard
        let lock = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(pre.join(".guard.lock")).unwrap();
        lock.lock_shared().unwrap();
        install(&src, &pre, "v0.16.0").unwrap();
        assert_eq!(crate::appkeep::next(&pre), "v0.16.0"); assert_eq!(crate::appkeep::current(&pre), "v0.15.0"); assert!(crate::appkeep::trial(&pre).is_none());
        assert!(prepare_upgrade_trial(&pre, "v0.16.0").is_none());
        drop(lock);

        // Without a guard, manual install writes manual next; while another window holds clients.lock, prepare_upgrade_trial defers
        soon("the install without a guard names the next version", || { install(&src, &pre, "v0.16.0").unwrap(); (crate::appkeep::next(&pre) == "v0.16.0").then_some(()) });
        assert!(crate::appkeep::is_manual_next(&pre, "v0.16.0"));
        let shared = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(pre.join("clients.lock")).unwrap();
        shared.lock_shared().unwrap();
        assert!(prepare_upgrade_trial(&pre, "v0.16.0").is_none(), "shared clients.lock blocks upgrade trial handoff");
        drop(shared);

        // With no competing window or guard, prepares a tracked trial and promotes cleanly
        let (nonce, held_lock) = soon("a trial once no window holds the lock", || prepare_upgrade_trial(&pre, "v0.16.0"));
        drop(held_lock);
        assert_eq!(crate::appkeep::opened(&pre, "v0.16.0", Some(&nonce)), Some("v0.16.0".into()));
        assert_eq!(crate::appkeep::current(&pre), "v0.16.0");
    }

    #[test] fn setup_speaks_only_to_the_guard_of_this_install() {
        let (src, pre, home) = (tmp("ho-src"), tmp("ho-pre"), tmp("ho-home"));
        for f in ["backplane-gpui.exe", "backplane-gpui", "backplane-hub.exe", "backplane.exe", "backplane", "COMMIT"] { std::fs::write(src.join(f), f).unwrap(); }
        let to = |p: &Path| { std::fs::create_dir_all(home.join("guard")).unwrap(); std::fs::write(home.join("guard/launch.json"), serde_json::json!({"builds": p}).to_string()).unwrap(); };
        install(&src, &pre, "v0.15.0").unwrap(); to(&pre);
        assert_eq!(hand_over(&pre, "v0.15.0", Some(&home)), HandOver::Nothing, "a first install has nothing to hand over");
        assert!(!pre.join("app-update").join("manual").exists());
        install(&src, &pre, "v0.16.0").unwrap();
        assert_eq!(hand_over(&pre, "v0.16.0", None), HandOver::Nothing, "a hub on another machine");
        to(&src); assert_eq!(hand_over(&pre, "v0.16.0", Some(&home)), HandOver::Nothing, "another install's hub is left alone");
        assert!(crate::appkeep::start_home(&pre).is_none());
        to(&pre); assert_eq!(hand_over(&pre, "v0.16.0", Some(&home)), HandOver::AtStart);
        assert_eq!(crate::appkeep::start_home(&pre).as_deref(), Some(&*home));
        let lock = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(home.join("guard/lock")).unwrap(); lock.lock().unwrap();
        std::fs::remove_file(pre.join("app-update/start-home")).unwrap();
        assert_eq!(hand_over(&pre, "v0.16.0", Some(&home)), HandOver::Ask);
        assert_eq!(crate::appkeep::start_home(&pre).as_deref(), Some(&*home), "a PC restarted before the build is proven finds it again");
        assert_eq!(crate::appkeep::current(&pre), "v0.15.0", "only a proven build becomes CURRENT");
        crate::appkeep::mark_bad(&pre, "v0.16.0", "x"); assert_eq!(hand_over(&pre, "v0.16.0", Some(&home)), HandOver::Nothing);
    }

    #[test] fn default_prefix_and_shortcut_honor_backplane_prefix() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| {
            pairs.iter().find(|p| p.0 == k).map(|p| p.1.to_string()).filter(|v| !v.is_empty())
        };
        assert_eq!(default_prefix_in(&env(&[("LOCALAPPDATA", r"C:\Users\Ann\AppData\Local")])), Some(PathBuf::from(r"C:\Users\Ann\AppData\Local\Backplane")));
        assert_eq!(default_prefix_in(&env(&[("LOCALAPPDATA", r"C:\Users\Ann\AppData\Local"), ("BACKPLANE_PREFIX", r"D:\Backplane\")])), Some(PathBuf::from(r"D:\Backplane")));
        assert_eq!(default_prefix_in(&env(&[("LOCALAPPDATA", r"C:\Users\Ann\AppData\Local"), ("BACKPLANE_PREFIX", "/d/Backplane")])), Some(PathBuf::from(r"C:\Users\Ann\AppData\Local\Backplane")));

        let local_default = Path::new(r"C:\Users\Ann\AppData\Local\Backplane");
        assert!(should_create_shortcut(None, Path::new(r"D:\Backplane"), Some(local_default)), "headless --install without DIR honors BACKPLANE_PREFIX and creates shortcut");
        assert!(!should_create_shortcut(Some(Path::new(r"D:\Backplane")), Path::new(r"D:\Backplane"), Some(local_default)), "explicit --install DIR skips Start-menu shortcut");
        assert!(should_create_shortcut(Some(local_default), local_default, Some(local_default)), "explicit default LOCALAPPDATA\\Backplane keeps shortcut behavior");
        assert!(should_create_shortcut(Some(Path::new(r"c:\users\ann\appdata\local\backplane\")), Path::new(r"c:\users\ann\appdata\local\backplane"), Some(local_default)), "case/slash differences on Windows still match default");

        // Explicit --install DIR validation mirrors BACKPLANE_PREFIX
        assert_eq!(clean_install_dir(Path::new(r"  D:\Backplane\  ")).unwrap(), PathBuf::from(r"D:\Backplane"));
        assert_eq!(clean_install_dir(Path::new(r"\\nas\share\bp\")).unwrap(), PathBuf::from(r"\\nas\share\bp"));
        for bad in ["relative\\dir", "D:rel", "/d/Backplane", r"\\server", "   "] {
            assert!(clean_install_dir(Path::new(bad)).is_err(), "must reject --install {bad}");
        }

        // Installing into, beneath, or as the parent of builds/ over the extracted release folder is refused before creating builds/
        let src = tmp("self-nest");
        for f in ["backplane-gpui.exe", "backplane-hub.exe", "backplane.exe", "COMMIT"] { std::fs::write(src.join(f), f).unwrap(); }
        let e1 = install(&src, &src, "v0.15.0").unwrap_err();
        assert_eq!(e1.kind(), std::io::ErrorKind::InvalidInput);
        assert!(!src.join("builds").exists(), "must not create builds/ inside src");
        let e2 = install(&src, &src.join("nested"), "v0.15.0").unwrap_err();
        assert_eq!(e2.kind(), std::io::ErrorKind::InvalidInput);
        assert!(!src.join("nested").exists(), "must not create nested prefix inside src");
        let builds_src = src.join("builds");
        std::fs::create_dir_all(&builds_src).unwrap();
        for f in ["backplane-gpui.exe", "backplane-hub.exe", "backplane.exe", "COMMIT"] { std::fs::write(builds_src.join(f), f).unwrap(); }
        let e3 = install(&builds_src, &src, "v0.15.0").unwrap_err();
        assert_eq!(e3.kind(), std::io::ErrorKind::InvalidInput);
        assert!(!builds_src.join("v0.15.0").exists(), "must not copy src=prefix/builds into prefix/builds/<tag>");
        let unpacked_inside_dest = src.join("builds/v0.15.0/unpacked");
        std::fs::create_dir_all(&unpacked_inside_dest).unwrap();
        for f in ["backplane-gpui.exe", "backplane-hub.exe", "backplane.exe", "COMMIT"] { std::fs::write(unpacked_inside_dest.join(f), f).unwrap(); }
        let e4 = install(&unpacked_inside_dest, &src, "v0.15.0").unwrap_err();
        assert_eq!(e4.kind(), std::io::ErrorKind::InvalidInput);
        assert!(unpacked_inside_dest.join("backplane-gpui.exe").is_file(), "must not delete src inside dest");
        let _ = std::fs::remove_dir_all(&src);
    }
}
