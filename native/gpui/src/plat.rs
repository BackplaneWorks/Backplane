//! The little the client does differently on Unix (Linux, macOS) and Windows. On Unix each item is the call it always made.

/// This process's CPU time (user + system) and peak resident memory, in ms and MB.
#[cfg(unix)]
pub fn usage() -> (f64, f64) {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let tv = |t: libc::timeval| t.tv_sec as f64 * 1000.0 + t.tv_usec as f64 / 1000.0;
    (tv(u.ru_utime) + tv(u.ru_stime), u.ru_maxrss as f64 / if cfg!(target_os = "macos") { 1048576.0 } else { 1024.0 })
}
#[cfg(windows)]
pub fn usage() -> (f64, f64) {
    use windows_sys::Win32::{Foundation::FILETIME, System::{ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS}, Threading::{GetCurrentProcess, GetProcessTimes}}};
    unsafe {
        let z = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; let (mut c, mut e, mut k, mut u) = (z, z, z, z);
        let ms = |t: FILETIME| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f64 / 10_000.0;
        let cpu = if GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) != 0 { ms(k) + ms(u) } else { 0.0 };
        let mut m: PROCESS_MEMORY_COUNTERS = std::mem::zeroed(); m.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let peak = if GetProcessMemoryInfo(GetCurrentProcess(), &mut m, m.cb) != 0 { m.PeakWorkingSetSize as f64 / 1048576.0 } else { 0.0 };
        (cpu, peak)
    }
}

/// Local time now: (year, month 1-12, day, hour, minute, second).
#[cfg(unix)]
pub fn local_now() -> (i32, i32, i32, i32, i32, i32) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as libc::time_t;
    // SAFETY: both pointers are to live locals; localtime_r writes only to `tm`.
    let tm = unsafe { let mut tm: libc::tm = std::mem::zeroed(); libc::localtime_r(&secs, &mut tm); tm };
    (tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
}
/// Local (hour 0-23, minute 0-59) for a unix timestamp in milliseconds.
#[cfg(unix)]
pub fn local_hm(ms: i64) -> (u32, u32) {
    let secs = ms.div_euclid(1000) as libc::time_t;
    // SAFETY: both pointers are to live locals; localtime_r writes only to `tm`.
    let tm = unsafe { let mut tm: libc::tm = std::mem::zeroed(); libc::localtime_r(&secs, &mut tm); tm };
    (tm.tm_hour.clamp(0, 23) as u32, tm.tm_min.clamp(0, 59) as u32)
}
#[cfg(windows)]
pub fn local_now() -> (i32, i32, i32, i32, i32, i32) {
    let t = unsafe { let mut t = std::mem::zeroed(); windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t); t };
    (t.wYear as i32, t.wMonth as i32, t.wDay as i32, t.wHour as i32, t.wMinute as i32, t.wSecond as i32)
}
/// Local (hour 0-23, minute 0-59) for a unix timestamp in milliseconds.
#[cfg(windows)]
pub fn local_hm(ms: i64) -> (u32, u32) {
    // Derive the current local UTC offset from GetLocalTime vs GetSystemTime (both in Win32_System_SystemInformation).
    let (lt, ut) = unsafe {
        let mut lt = std::mem::zeroed();
        let mut ut = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut lt);
        windows_sys::Win32::System::SystemInformation::GetSystemTime(&mut ut);
        (lt, ut)
    };
    let mut off_min = (lt.wHour as i64 * 60 + lt.wMinute as i64) - (ut.wHour as i64 * 60 + ut.wMinute as i64);
    if off_min > 720 { off_min -= 1440; } else if off_min < -720 { off_min += 1440; }
    let mins = (ms.div_euclid(60_000) + off_min).rem_euclid(1440);
    ((mins / 60) as u32, (mins % 60) as u32)
}

/// A folder only this user may enter (0700). Windows: the user's profile folders are already private.
pub fn private_dir(p: &std::path::Path) -> bool {
    #[cfg(unix)] { use std::os::unix::fs::{DirBuilderExt, PermissionsExt}; std::fs::DirBuilder::new().recursive(true).mode(0o700).create(p).is_ok() && std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).is_ok() }
    #[cfg(windows)] { std::fs::create_dir_all(p).is_ok() }
}
/// Create or truncate a file only this user may read (0600; Windows: make_private).
pub fn private_file(p: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new(); o.write(true).create(true).truncate(true);
    #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; o.mode(0o600); }
    let f = o.open(p)?; make_private(p)?; Ok(f)
}
/// Windows: the file's access is this user, SYSTEM and Administrators, full control, nothing inherited (a protected DACL). A file under
/// %APPDATA% gets that from its folder anyway; one written elsewhere (a settings folder the person chose) inherited Users and Authenticated Users.
/// Unix: the mode the file was opened with (0600) already says it.
pub fn make_private(p: &std::path::Path) -> std::io::Result<()> {
    #[cfg(windows)] { win_acl::user_only(p) }
    #[cfg(not(windows))] { let _ = p; Ok(()) }
}
#[cfg(windows)]
mod win_acl {
    use windows_sys::Win32::{Foundation::{CloseHandle, LocalFree, HANDLE}, Security::{Authorization::*, *}, System::Threading::{GetCurrentProcess, OpenProcessToken}};
    fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }
    /// The current user's SID as text (S-1-5-21-...).
    fn user_sid() -> std::io::Result<String> {
        unsafe {
            let mut tok: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 { return Err(std::io::Error::last_os_error()) }
            let mut buf = vec![0u8; 512]; let mut len = 0u32;
            let ok = GetTokenInformation(tok, TokenUser, buf.as_mut_ptr() as _, buf.len() as u32, &mut len); CloseHandle(tok);
            if ok == 0 { return Err(std::io::Error::last_os_error()) }
            let tu = &*(buf.as_ptr() as *const TOKEN_USER);
            let mut s: windows_sys::core::PWSTR = std::ptr::null_mut();
            if ConvertSidToStringSidW(tu.User.Sid, &mut s) == 0 { return Err(std::io::Error::last_os_error()) }
            let n = (0..).take_while(|&i| *s.add(i) != 0).count();
            let out = String::from_utf16_lossy(std::slice::from_raw_parts(s, n)); LocalFree(s as _); Ok(out)
        }
    }
    pub fn user_only(p: &std::path::Path) -> std::io::Result<()> {
        /* i18n-ok: Windows ACL and stderr before the window opens */ let sddl = wide(&format!("D:P(A;;FA;;;{})(A;;FA;;;SY)(A;;FA;;;BA)", user_sid()?));
        unsafe {
            let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) == 0 { return Err(std::io::Error::last_os_error()) }
            let (mut present, mut defaulted, mut dacl) = (0, 0, std::ptr::null_mut());
            let got = GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted);
            let path = wide(&p.to_string_lossy());
            let r = if got == 0 { Err(std::io::Error::last_os_error()) } else {
                match SetNamedSecurityInfoW(path.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), dacl, std::ptr::null()) { 0 => Ok(()), e => Err(std::io::Error::from_raw_os_error(e as i32)) }
            };
            LocalFree(sd as _); r
        }
    }
    #[cfg(test)]
    mod tests {
        /// A file written in a folder that lets every user read: after make_private only the user, SYSTEM and Administrators are on it, none inherited.
        #[test] fn a_private_file_lists_only_the_user_system_and_administrators() {
            let d = crate::tmp::dir("acl");
            let f = d.join("x.token"); std::fs::write(&f, "secret").unwrap();
            super::user_only(&f).unwrap();
            let out = std::process::Command::new("icacls").arg(&f).output().unwrap(); let t = String::from_utf8_lossy(&out.stdout).to_string();
            let user = std::env::var("USERNAME").unwrap();
            assert!(t.contains(&user) && t.contains("NT AUTHORITY\\SYSTEM") && t.contains("BUILTIN\\Administrators"), "{t}");
            /* i18n-ok: Windows ACL and stderr before the window opens */ for wide in ["Users:", "Everyone", "Authenticated Users", "(I)"] { assert!(!t.contains(wide), "{wide} on a private file: {t}") }
            /* i18n-ok: Windows ACL and stderr before the window opens */ assert_eq!(std::fs::read_to_string(&f).unwrap(), "secret", "still the user's to read");
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

/// The user's own folder: $HOME (Windows: %USERPROFILE%, and HOME only when that is not set: a HOME there is another program's,
/// Git's shell's or Cadence's `%APPDATA%\SPB_Data`, which made setup offer a data folder and a first project under SPB_Data).
pub fn user_home() -> Option<std::path::PathBuf> {
    let get = |k: &str| std::env::var_os(k).filter(|h| !h.is_empty());
    pick_home(cfg!(windows), get("HOME"), get("USERPROFILE")).map(std::path::PathBuf::from)
}
fn pick_home(windows: bool, home: Option<std::ffi::OsString>, profile: Option<std::ffi::OsString>) -> Option<std::ffi::OsString> {
    if windows { profile.or(home) } else { home }
}
/// Where this device's settings live: $XDG_CONFIG_HOME, else ~/.config (Windows: %APPDATA%).
pub fn config_base() -> Option<std::path::PathBuf> {
    let x = std::env::var_os("XDG_CONFIG_HOME").filter(|p| !p.is_empty()).map(std::path::PathBuf::from);
    #[cfg(windows)] let x = x.or_else(|| std::env::var_os("APPDATA").filter(|p| !p.is_empty()).map(std::path::PathBuf::from));
    x.or_else(|| user_home().map(|h| h.join(".config")))
}
/// Where caches live: $XDG_CACHE_HOME, else ~/.cache (Windows: %LOCALAPPDATA%).
pub fn cache_base() -> Option<std::path::PathBuf> {
    let x = std::env::var_os("XDG_CACHE_HOME").map(std::path::PathBuf::from);
    #[cfg(windows)] let x = x.or_else(|| std::env::var_os("LOCALAPPDATA").filter(|p| !p.is_empty()).map(std::path::PathBuf::from));
    x.or_else(|| user_home().map(|h| h.join(".cache")))
}

/// Why this window cannot open on Linux's displays, when it cannot: it draws through X11 only (gpui's `x11` feature), so a Wayland session without Xwayland
/// (`WAYLAND_DISPLAY` and no `DISPLAY`) is said plainly instead of gpui's panic ("neither DISPLAY nor WAYLAND_DISPLAY is set").
pub fn display_problem(display: Option<&str>, wayland: Option<&str>) -> Option<String> {
    if !cfg!(target_os = "linux") || display.map_or(false, |d| !d.is_empty()) { return None }
    Some(match wayland.filter(|w| !w.is_empty()) {
        /* i18n-ok: Windows ACL and stderr before the window opens */ Some(w) => format!("Backplane's window draws through X11 and this Wayland session ({w}) has no X server: DISPLAY is not set. Enable Xwayland (most compositors start it on demand; sway: `xwayland enable`) and start Backplane from the session, or set DISPLAY."),
        /* i18n-ok: Windows ACL and stderr before the window opens */ None => "No display: neither DISPLAY nor WAYLAND_DISPLAY is set. Start Backplane from a desktop session (an X server or Xwayland).".into(),
    })
}
#[cfg(test)]
mod display_tests {
    #[test] fn a_wayland_session_without_xwayland_is_said_not_panicked() {
        if !cfg!(target_os = "linux") { return }
        assert_eq!(super::display_problem(Some(":0"), Some("wayland-1")), None);
        assert!(super::display_problem(None, Some("wayland-1")).unwrap().contains("Xwayland"));
        assert!(super::display_problem(Some(""), None).unwrap().contains("No display"));
    }
}

/// Per-window X11 RandR monitor matching and scale-factor precedence (#2610).
#[cfg(all(test, target_os = "linux"))]
mod x11_scale_tests {
    use gpui::{
        X11EnvScale, X11Monitor, X11Rect, X11ScalePolicy, fallback_x11_randr_scale,
        match_x11_monitor, parse_x11_env_scale, resolve_x11_initial_scale,
        resolve_x11_scale_policy, resolve_x11_window_scale, x11_dpi_factor,
    };

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 1e-4,
            "expected scale ~{expected}, got {actual}"
        );
    }

    /// Issue #2610 layout: internal HiDPI laptop panel listed first with no primary output,
    /// followed by two 1x-class external displays.
    fn issue_2610_monitors() -> Vec<X11Monitor> {
        vec![
            X11Monitor {
                rect: X11Rect { x: 0, y: 0, width: 3024, height: 1964 },
                width_mm: 302,
                height_mm: 196,
                primary: false,
            },
            X11Monitor {
                rect: X11Rect { x: 3024, y: 0, width: 1920, height: 1080 },
                width_mm: 510,
                height_mm: 290,
                primary: false,
            },
            X11Monitor {
                rect: X11Rect { x: 4944, y: 0, width: 2560, height: 1440 },
                width_mm: 600,
                height_mm: 340,
                primary: false,
            },
        ]
    }

    #[test]
    fn hidpi_first_without_primary_resolves_each_external_display_independently() {
        let monitors = issue_2610_monitors();
        let policy = resolve_x11_scale_policy(X11EnvScale::Unset, None);
        assert_eq!(policy, X11ScalePolicy::Randr);

        let internal_expected = 32.0 / 12.0; // ~2.6667x for 3024x1964 @ 302x196mm
        let ext_1440_expected = 13.0 / 12.0; // ~1.0833x for 2560x1440 @ 600x340mm
        assert_close(x11_dpi_factor((3024, 1964), (302, 196)), internal_expected);
        assert_close(x11_dpi_factor((1920, 1080), (510, 290)), 1.0);
        assert_close(x11_dpi_factor((2560, 1440), (600, 340)), ext_1440_expected);

        let on_1080 = X11Rect { x: 3100, y: 40, width: 1400, height: 900 };
        let on_1440 = X11Rect { x: 5100, y: 80, width: 1600, height: 1000 };
        let on_internal = X11Rect { x: 100, y: 100, width: 1800, height: 1200 };

        assert_eq!(match_x11_monitor(&monitors, on_1080), Some(1));
        assert_eq!(match_x11_monitor(&monitors, on_1440), Some(2));
        assert_eq!(match_x11_monitor(&monitors, on_internal), Some(0));

        assert_close(resolve_x11_window_scale(policy, &monitors, Some(on_1080)), 1.0);
        assert_close(resolve_x11_window_scale(policy, &monitors, Some(on_1440)), ext_1440_expected);
        assert_close(resolve_x11_window_scale(policy, &monitors, Some(on_internal)), internal_expected);
    }

    #[test]
    fn moving_window_between_2x_and_1x_outputs_updates_scale_by_overlap() {
        let monitors = vec![
            // Exact 2x panel: 2880x1800 @ 381x238mm (~192 DPI -> 2.0x)
            X11Monitor {
                rect: X11Rect { x: 0, y: 0, width: 2880, height: 1800 },
                width_mm: 381,
                height_mm: 238,
                primary: false,
            },
            // Exact 1x monitor to the right: 1920x1080 @ 510x290mm (~96 DPI -> 1.0x)
            X11Monitor {
                rect: X11Rect { x: 2880, y: 0, width: 1920, height: 1080 },
                width_mm: 510,
                height_mm: 290,
                primary: false,
            },
        ];
        let policy = X11ScalePolicy::Randr;

        // Starts on 2x panel.
        let win_2x = X11Rect { x: 200, y: 100, width: 1200, height: 800 };
        assert_close(resolve_x11_window_scale(policy, &monitors, Some(win_2x)), 2.0);

        // Straddling boundary, mostly on 2x (700px on 2x, 500px on 1x).
        let mostly_2x = X11Rect { x: 2180, y: 100, width: 1200, height: 800 };
        assert_close(resolve_x11_window_scale(policy, &monitors, Some(mostly_2x)), 2.0);

        // Crosses midpoint onto 1x (400px on 2x, 800px on 1x).
        let mostly_1x = X11Rect { x: 2480, y: 100, width: 1200, height: 800 };
        assert_close(resolve_x11_window_scale(policy, &monitors, Some(mostly_1x)), 1.0);

        // Fully on 1x monitor.
        let win_1x = X11Rect { x: 3000, y: 100, width: 1200, height: 800 };
        assert_close(resolve_x11_window_scale(policy, &monitors, Some(win_1x)), 1.0);

        // Moved back onto 2x panel.
        assert_close(resolve_x11_window_scale(policy, &monitors, Some(win_2x)), 2.0);

        // Off-screen dead space below the shorter 1x monitor still picks nearest (1x).
        let below_1x = X11Rect { x: 3200, y: 1200, width: 800, height: 500 };
        assert_close(resolve_x11_window_scale(policy, &monitors, Some(below_1x)), 1.0);
    }

    #[test]
    fn negative_monitor_coordinates_and_zero_mm_edid_are_handled_safely() {
        let monitors = vec![
            // HiDPI laptop at origin.
            X11Monitor {
                rect: X11Rect { x: 0, y: 0, width: 3024, height: 1964 },
                width_mm: 302,
                height_mm: 196,
                primary: false,
            },
            // External 1x monitor placed to the LEFT (negative x).
            X11Monitor {
                rect: X11Rect { x: -1920, y: 0, width: 1920, height: 1080 },
                width_mm: 510,
                height_mm: 290,
                primary: false,
            },
            // External display above with missing EDID physical size (0x0 mm).
            X11Monitor {
                rect: X11Rect { x: 0, y: -1080, width: 1920, height: 1080 },
                width_mm: 0,
                height_mm: 0,
                primary: false,
            },
        ];
        let policy = X11ScalePolicy::Randr;

        let on_left = X11Rect { x: -1600, y: 50, width: 1200, height: 800 };
        assert_eq!(match_x11_monitor(&monitors, on_left), Some(1));
        assert_close(resolve_x11_window_scale(policy, &monitors, Some(on_left)), 1.0);

        // Window on the 0x0mm output must fall back to 1.0, NOT borrow the HiDPI panel's ~2.67x.
        let on_unknown_mm = X11Rect { x: 100, y: -900, width: 1200, height: 800 };
        assert_eq!(match_x11_monitor(&monitors, on_unknown_mm), Some(2));
        assert_close(resolve_x11_window_scale(policy, &monitors, Some(on_unknown_mm)), 1.0);
    }

    #[test]
    fn unmapped_initial_scale_prefers_parent_then_pointer_then_fallback() {
        let mut monitors = issue_2610_monitors();
        let policy = X11ScalePolicy::Randr;

        // Pointer on 1080p external picks 1.0 even though HiDPI laptop is first and no primary is set.
        assert_close(resolve_x11_initial_scale(policy, &monitors, None, Some((3500, 400))), 1.0);

        // Parent window scale wins over pointer position (dialog inherits parent's monitor scale).
        assert_close(resolve_x11_initial_scale(policy, &monitors, Some(1.0), Some((200, 200))), 1.0);
        assert_close(resolve_x11_initial_scale(policy, &monitors, Some(2.0), Some((3500, 400))), 2.0);

        // Without parent or pointer inside any monitor, falls back to primary if marked, else first valid.
        assert_close(fallback_x11_randr_scale(&monitors), 32.0 / 12.0);
        monitors[1].primary = true;
        assert_close(fallback_x11_randr_scale(&monitors), 1.0);
        assert_close(resolve_x11_initial_scale(policy, &monitors, None, Some((-500, -500))), 1.0);
        assert_close(resolve_x11_initial_scale(policy, &[], None, None), 1.0);
    }

    #[test]
    fn env_override_and_xft_dpi_precedence() {
        let monitors = issue_2610_monitors();
        let on_internal = X11Rect { x: 100, y: 100, width: 1600, height: 1000 };
        let on_1080 = X11Rect { x: 3100, y: 40, width: 1400, height: 900 };

        // Parsing GPUI_X11_SCALE_FACTOR (including whitespace trimming and non-finite rejections).
        assert_eq!(parse_x11_env_scale(None), Ok(X11EnvScale::Unset));
        assert_eq!(parse_x11_env_scale(Some("")), Ok(X11EnvScale::Unset));
        assert_eq!(parse_x11_env_scale(Some("   ")), Ok(X11EnvScale::Unset));
        assert_eq!(parse_x11_env_scale(Some("randr")), Ok(X11EnvScale::Randr));
        assert_eq!(parse_x11_env_scale(Some("  RANDR\n")), Ok(X11EnvScale::Randr));
        assert_eq!(parse_x11_env_scale(Some(" 1.5 ")), Ok(X11EnvScale::Fixed(1.5)));
        assert!(parse_x11_env_scale(Some("0")).is_err());
        assert!(parse_x11_env_scale(Some("-2")).is_err());
        assert!(parse_x11_env_scale(Some("NaN")).is_err());
        assert!(parse_x11_env_scale(Some("inf")).is_err());
        assert!(parse_x11_env_scale(Some("-inf")).is_err());
        assert!(parse_x11_env_scale(Some("invalid")).is_err());

        // Numeric GPUI_X11_SCALE_FACTOR overrides Xft.dpi and RandR on every monitor.
        let fixed = resolve_x11_scale_policy(X11EnvScale::Fixed(1.25), Some(192.0));
        assert_eq!(fixed, X11ScalePolicy::Fixed(1.25));
        assert_close(resolve_x11_window_scale(fixed, &monitors, Some(on_internal)), 1.25);
        assert_close(resolve_x11_window_scale(fixed, &monitors, Some(on_1080)), 1.25);
        assert_close(resolve_x11_initial_scale(fixed, &monitors, Some(2.0), Some((3500, 400))), 1.25);

        // GPUI_X11_SCALE_FACTOR=randr ignores Xft.dpi and uses per-window RandR.
        let forced_randr = resolve_x11_scale_policy(X11EnvScale::Randr, Some(192.0));
        assert_eq!(forced_randr, X11ScalePolicy::Randr);
        assert_close(resolve_x11_window_scale(forced_randr, &monitors, Some(on_1080)), 1.0);

        // Unset env + valid Xft.dpi uses Xft.dpi / 96.0; invalid Xft.dpi falls through to RandR.
        assert_eq!(
            resolve_x11_scale_policy(X11EnvScale::Unset, Some(144.0)),
            X11ScalePolicy::Fixed(1.5)
        );
        assert_eq!(
            resolve_x11_scale_policy(X11EnvScale::Unset, Some(0.0)),
            X11ScalePolicy::Randr
        );
        assert_eq!(
            resolve_x11_scale_policy(X11EnvScale::Unset, Some(-96.0)),
            X11ScalePolicy::Randr
        );
        assert_eq!(
            resolve_x11_scale_policy(X11EnvScale::Unset, Some(f32::NAN)),
            X11ScalePolicy::Randr
        );
    }

    #[test]
    fn tie_breaking_mirrored_oversized_zero_size_and_nearest_primary() {
        let m_left = X11Monitor {
            rect: X11Rect { x: 0, y: 0, width: 1920, height: 1080 },
            width_mm: 510,
            height_mm: 290,
            primary: false,
        };
        let m_right_primary = X11Monitor {
            rect: X11Rect { x: 1920, y: 0, width: 1920, height: 1080 },
            width_mm: 254,
            height_mm: 143,
            primary: true,
        };

        // Exact 50/50 overlap across the boundary: center sits at x=1920 (half-open belongs to right).
        let exact_half = X11Rect { x: 1420, y: 100, width: 1000, height: 600 };
        assert_eq!(match_x11_monitor(&[m_left, m_right_primary], exact_half), Some(1));

        // Mirrored outputs with identical rects: primary wins for both window match and pointer.
        let mirrored_a = X11Monitor {
            rect: X11Rect { x: 0, y: 0, width: 1920, height: 1080 },
            width_mm: 254,
            height_mm: 143,
            primary: false,
        };
        let mirrored_b_primary = X11Monitor {
            rect: X11Rect { x: 0, y: 0, width: 1920, height: 1080 },
            width_mm: 510,
            height_mm: 290,
            primary: true,
        };
        let win = X11Rect { x: 100, y: 100, width: 800, height: 600 };
        assert_eq!(match_x11_monitor(&[mirrored_a, mirrored_b_primary], win), Some(1));
        assert_close(
            resolve_x11_initial_scale(
                X11ScalePolicy::Randr,
                &[mirrored_a, mirrored_b_primary],
                None,
                Some((500, 500)),
            ),
            1.0,
        );

        // Mirrored outputs with no primary: deterministic list order picks index 0.
        let mirrored_b_non_primary = X11Monitor { primary: false, ..mirrored_b_primary };
        assert_eq!(match_x11_monitor(&[mirrored_a, mirrored_b_non_primary], win), Some(0));

        // Window larger than every monitor matches the monitor with the largest overlap area.
        let m_big = X11Monitor {
            rect: X11Rect { x: 1920, y: 0, width: 2560, height: 1440 },
            width_mm: 600,
            height_mm: 340,
            primary: false,
        };
        let huge = X11Rect { x: -500, y: -500, width: 6000, height: 3000 };
        assert_eq!(match_x11_monitor(&[m_left, m_big], huge), Some(1));

        // 0x0 window (point query) inside right monitor matches it.
        let zero_win = X11Rect { x: 2000, y: 500, width: 0, height: 0 };
        assert_eq!(match_x11_monitor(&[m_left, m_right_primary], zero_win), Some(1));

        // Off-screen equidistant tie between left and right monitors prefers primary.
        let equidistant = X11Rect { x: 1919, y: 1500, width: 2, height: 2 };
        assert_eq!(match_x11_monitor(&[m_left, m_right_primary], equidistant), Some(1));
        let m_left_primary = X11Monitor { primary: true, ..m_left };
        let m_right_non_primary = X11Monitor { primary: false, ..m_right_primary };
        assert_eq!(match_x11_monitor(&[m_left_primary, m_right_non_primary], equidistant), Some(0));
    }
}

/// The system asks for less motion: the cats' arrival and letter changes are then a plain fade (screens/catpick.rs). Read once, off the
/// render path: GNOME's enable-animations (Linux), Reduce motion (macOS, com.apple.universalaccess), client-area animations off (Windows).
/// `BACKPLANE_REDUCE_MOTION=1` or `=0` decides it instead (the checks and recordings set it).
pub fn reduce_motion() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| match std::env::var("BACKPLANE_REDUCE_MOTION").as_deref() { Ok("1") => true, Ok("0") => false, _ => system_reduce_motion() })
}
#[cfg(target_os = "linux")]
fn system_reduce_motion() -> bool {
    std::process::Command::new("gsettings").args(["get", "org.gnome.desktop.interface", "enable-animations"]).output()
        .map_or(false, |o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "false")
}
#[cfg(target_os = "macos")]
fn system_reduce_motion() -> bool {
    std::process::Command::new("defaults").args(["read", "com.apple.universalaccess", "reduceMotion"]).output()
        .map_or(false, |o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "1")
}
#[cfg(target_os = "windows")]
fn system_reduce_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION};
    let mut on: i32 = 1;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL to the pointer given
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut i32 as *mut core::ffi::c_void, 0) };
    ok != 0 && on == 0
}
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn system_reduce_motion() -> bool { false }

/// macOS: Backplane.app's launcher (deploy/mac/launcher.c) execs this client with `CFProcessPath` naming the app's program, so the main bundle is
/// Backplane.app (its name, icon and usage descriptions). Fixes that bundle in CoreFoundation, then clears the variable: what this client starts (the
/// hub, agents, KiCad, CEF's helpers) must find its own bundle. The app's path stays in `BACKPLANE_APP` for the words about folder access.
#[cfg(target_os = "macos")]
pub fn adopt_app_bundle() {
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" { fn CFBundleGetMainBundle() -> *const std::ffi::c_void; }
    /* i18n-ok: environment names */ let Some(p) = std::env::var_os("CFProcessPath") else { return };
    unsafe { CFBundleGetMainBundle(); }
    // <app>/Contents/MacOS/Backplane -> <app>
    if let Some(app) = std::path::Path::new(&p).ancestors().nth(3) { unsafe { std::env::set_var("BACKPLANE_APP", app) } }
    unsafe { std::env::remove_var("CFProcessPath") }
}

#[cfg(test)]
mod home_tests {
    /// Windows goes by the user's folder whatever HOME says (Cadence sets it to %APPDATA%\SPB_Data); elsewhere HOME is the home.
    #[test] fn on_windows_the_users_folder_wins_over_another_programs_home() {
        let s = |x: &str| Some(std::ffi::OsString::from(x));
        assert_eq!(super::pick_home(true, s(r"C:\Users\ann\AppData\Roaming\SPB_Data"), s(r"C:\Users\ann")), s(r"C:\Users\ann"));
        assert_eq!(super::pick_home(true, s(r"D:\home"), None), s(r"D:\home"), "HOME when Windows names no folder");
        assert_eq!(super::pick_home(false, s("/home/ann"), s(r"C:\Users\ann")), s("/home/ann"));
        assert_eq!(super::pick_home(false, None, s(r"C:\Users\ann")), None);
    }
}
