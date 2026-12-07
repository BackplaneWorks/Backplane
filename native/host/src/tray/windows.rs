//! Windows native Win32 system tray backend (`Shell_NotifyIconW` + hidden top-level window + `TrackPopupMenuEx`).
//!
//! Uses a top-level hidden window (NOT `HWND_MESSAGE`) so Windows delivers the `TaskbarCreated`
//! broadcast when `explorer.exe` restarts, allowing automatic tray icon re-registration.
use super::icons::{render_bgra_premul, BarTheme};
use super::state::{MenuAction, MenuItem, TraySnapshot};
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ};
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetWindowLongPtrW,
    PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow,
    SetWindowLongPtrW, TrackPopupMenuEx, TranslateMessage, CREATESTRUCTW, GWLP_USERDATA, HICON,
    HMENU, ICONINFO, MF_DISABLED, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    MSG, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_CONTEXTMENU, WM_CREATE,
    WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_SETTINGCHANGE, WNDCLASSEXW,
    WS_OVERLAPPEDWINDOW,
};

const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_UPDATE: u32 = WM_APP + 2;
const WM_APP_QUIT: u32 = WM_APP + 3;
const TRAY_UID: u32 = 0x4250_5452; // "BPTR"
// Win32 shellapi.h: NINF_KEY = 0x1, NIN_KEYSELECT = (NIN_SELECT | NINF_KEY) = WM_USER + 1.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

struct Shared {
    snap: TraySnapshot,
    hwnd: isize,
    stop: bool,
}

pub struct WindowsTray {
    shared: Arc<Mutex<Shared>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl WindowsTray {
    pub fn start(
        initial: TraySnapshot,
        action_tx: mpsc::UnboundedSender<MenuAction>,
    ) -> Option<Self> {
        let shared = Arc::new(Mutex::new(Shared { snap: initial, hwnd: 0, stop: false }));
        let shared_bg = shared.clone();
        let handle = std::thread::Builder::new()
            .name("bp-tray-win".into())
            .spawn(move || run_win_loop(shared_bg, action_tx))
            .ok()?;
        Some(Self { shared, thread: Mutex::new(Some(handle)) })
    }

    pub fn update(&self, snap: TraySnapshot) {
        let hwnd = {
            let mut g = self.shared.lock().unwrap();
            g.snap = snap;
            g.hwnd
        };
        if hwnd != 0 {
            unsafe {
                PostMessageW(hwnd as HWND, WM_APP_UPDATE, 0, 0);
            }
        }
    }

    pub fn shutdown(&self) {
        let hwnd = {
            let mut g = self.shared.lock().unwrap();
            g.stop = true;
            g.hwnd
        };
        if hwnd != 0 {
            unsafe {
                PostMessageW(hwnd as HWND, WM_APP_QUIT, 0, 0);
            }
        }
        if let Some(h) = self.thread.lock().unwrap().take() {
            let _ = h.join();
        }
    }
}

struct WndState {
    shared: Arc<Mutex<Shared>>,
    action_tx: mpsc::UnboundedSender<MenuAction>,
    taskbar_created: u32,
    hicon: HICON,
    added: bool,
    v4: bool,
    theme: BarTheme,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayClick {
    Open,
    ContextMenu,
}

/// Under `NOTIFYICON_VERSION_4`, Windows sends `WM_LBUTTONUP` followed by `NIN_SELECT` for a single
/// left-click, and `WM_RBUTTONUP` followed by `WM_CONTEXTMENU` for a single right-click. Matching
/// both fires `OpenApp` twice and re-opens the popup menu immediately after dismissal. Only fall
/// back to `WM_LBUTTONUP` / `WM_RBUTTONUP` if `NIM_SETVERSION` fails.
fn classify_tray_event(ev: u32, v4: bool) -> Option<TrayClick> {
    match ev {
        NIN_SELECT | NIN_KEYSELECT => Some(TrayClick::Open),
        WM_CONTEXTMENU => Some(TrayClick::ContextMenu),
        WM_LBUTTONUP if !v4 => Some(TrayClick::Open),
        WM_RBUTTONUP if !v4 => Some(TrayClick::ContextMenu),
        _ => None,
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn detect_taskbar_theme() -> BarTheme {
    unsafe {
        let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        let value = wide("SystemUsesLightTheme");
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return BarTheme::Dark;
        }
        let mut data: u32 = 0;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let rc = RegQueryValueExW(
            hkey,
            value.as_ptr(),
            null_mut(),
            null_mut(),
            &mut data as *mut u32 as *mut u8,
            &mut size,
        );
        RegCloseKey(hkey);
        if rc == 0 && data != 0 {
            BarTheme::Light
        } else {
            BarTheme::Dark
        }
    }
}

fn tray_icon_px() -> u32 {
    let dpi = unsafe { GetDpiForSystem() };
    match dpi {
        0..=108 => 16,
        109..=132 => 20,
        133..=168 => 24,
        _ => 32,
    }
}

fn create_hicon(snap: &TraySnapshot, theme: BarTheme) -> HICON {
    let sz = tray_icon_px();
    let bgra = render_bgra_premul(snap.status, sz, theme);
    unsafe {
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = sz as i32;
        bmi.bmiHeader.biHeight = -(sz as i32); // top-down DIB
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;

        let mut bits: *mut c_void = null_mut();
        let hbm_color: HBITMAP = CreateDIBSection(null_mut(), &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if hbm_color.is_null() || bits.is_null() {
            return null_mut();
        }
        std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits as *mut u8, bgra.len());

        let hbm_mask: HBITMAP = CreateBitmap(sz as i32, sz as i32, 1, 1, null());
        let ii = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let hicon = CreateIconIndirect(&ii);
        DeleteObject(hbm_color as _);
        if !hbm_mask.is_null() {
            DeleteObject(hbm_mask as _);
        }
        hicon
    }
}

fn fill_nid(hwnd: HWND, hicon: HICON, tooltip: &str) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_UID;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    nid.uCallbackMessage = WM_APP_TRAY;
    nid.hIcon = hicon;
    nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    let tip: Vec<u16> = tooltip.encode_utf16().take(nid.szTip.len() - 1).collect();
    nid.szTip[..tip.len()].copy_from_slice(&tip);
    nid
}

unsafe fn sync_icon(hwnd: HWND, st: &mut WndState, force_readd: bool) {
    let snap = st.shared.lock().unwrap().snap.clone();
    if !snap.enabled {
        if st.added {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = TRAY_UID;
            Shell_NotifyIconW(NIM_DELETE, &nid);
            st.added = false;
        }
        return;
    }

    let new_icon = create_hicon(&snap, st.theme);
    let old_icon = st.hicon;
    if !new_icon.is_null() {
        st.hicon = new_icon;
    }
    let nid = fill_nid(hwnd, st.hicon, &snap.tooltip());
    if !st.added || force_readd {
        if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
            st.v4 = Shell_NotifyIconW(NIM_SETVERSION, &nid) != 0;
            st.added = true;
        }
    } else {
        Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
    if !old_icon.is_null() && old_icon != st.hicon {
        DestroyIcon(old_icon);
    }
}

unsafe fn show_context_menu(hwnd: HWND, st: &WndState) {
    let snap = st.shared.lock().unwrap().snap.clone();
    let hmenu: HMENU = CreatePopupMenu();
    if hmenu.is_null() {
        return;
    }
    let mut actions: Vec<(u32, MenuAction)> = Vec::new();
    let mut next_id = 100u32;
    for item in snap.menu_items() {
        match item {
            MenuItem::Header(text) | MenuItem::Subtitle(text) => {
                let w = wide(&text);
                AppendMenuW(hmenu, MF_STRING | MF_GRAYED | MF_DISABLED, 0, w.as_ptr());
            }
            MenuItem::Separator => {
                AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
            }
            MenuItem::Action { id, label, enabled } => {
                let cmd = next_id;
                next_id += 1;
                let w = wide(&label);
                let flags = MF_STRING | if enabled { 0 } else { MF_GRAYED | MF_DISABLED };
                AppendMenuW(hmenu, flags, cmd as usize, w.as_ptr());
                actions.push((cmd, id));
            }
        }
    }

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    // Required Win32 tray idiom so clicking outside dismisses the menu cleanly.
    SetForegroundWindow(hwnd);
    let chosen = TrackPopupMenuEx(
        hmenu,
        TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_RETURNCMD,
        pt.x,
        pt.y,
        hwnd,
        null(),
    ) as u32;
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(hmenu);

    if chosen != 0 {
        if let Some((_, act)) = actions.into_iter().find(|(c, _)| *c == chosen) {
            let _ = st.action_tx.send(act);
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lparam as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return 0;
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WndState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &mut *ptr;

    if st.taskbar_created != 0 && msg == st.taskbar_created {
        // Explorer restarted: re-register the tray icon.
        sync_icon(hwnd, st, true);
        return 0;
    }

    match msg {
        WM_APP_TRAY => {
            let ev = (lparam & 0xFFFF) as u32;
            match classify_tray_event(ev, st.v4) {
                Some(TrayClick::Open) => {
                    let _ = st.action_tx.send(MenuAction::OpenApp);
                }
                Some(TrayClick::ContextMenu) => {
                    show_context_menu(hwnd, st);
                }
                None => {}
            }
            0
        }
        WM_APP_UPDATE => {
            sync_icon(hwnd, st, false);
            0
        }
        WM_SETTINGCHANGE => {
            let next_theme = detect_taskbar_theme();
            if next_theme != st.theme {
                st.theme = next_theme;
                sync_icon(hwnd, st, false);
            }
            0
        }
        WM_APP_QUIT => {
            if st.added {
                let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
                nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = hwnd;
                nid.uID = TRAY_UID;
                Shell_NotifyIconW(NIM_DELETE, &nid);
                st.added = false;
            }
            if !st.hicon.is_null() {
                DestroyIcon(st.hicon);
                st.hicon = null_mut();
            }
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            st.shared.lock().unwrap().hwnd = 0;
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn run_win_loop(shared: Arc<Mutex<Shared>>, action_tx: mpsc::UnboundedSender<MenuAction>) {
    unsafe {
        let hinst = GetModuleHandleW(null());
        let class_name = wide("BackplaneHubTrayWindow");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: null_mut(),
        };
        if RegisterClassExW(&wc) == 0 && GetLastError() != 1410 /* ERROR_CLASS_ALREADY_EXISTS */ {
            return;
        }

        let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        let state = Box::new(WndState {
            shared: shared.clone(),
            action_tx,
            taskbar_created,
            hicon: null_mut(),
            added: false,
            v4: false,
            theme: detect_taskbar_theme(),
        });
        let state_ptr = Box::into_raw(state);

        // Top-level hidden window (NOT HWND_MESSAGE) so TaskbarCreated broadcasts reach us.
        let title = wide("Backplane");
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinst,
            state_ptr as *const c_void,
        );
        if hwnd.is_null() {
            drop(Box::from_raw(state_ptr));
            return;
        }
        let stop_early = {
            let mut g = shared.lock().unwrap();
            if g.stop {
                true
            } else {
                g.hwnd = hwnd as isize;
                false
            }
        };
        if stop_early {
            DestroyWindow(hwnd);
            drop(Box::from_raw(state_ptr));
            return;
        }
        sync_icon(hwnd, &mut *state_ptr, true);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        // Clean up heap state after message loop exits.
        let st = Box::from_raw(state_ptr);
        if st.added {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = TRAY_UID;
            Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        if !st.hicon.is_null() {
            DestroyIcon(st.hicon);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v4_tray_events_do_not_double_fire_open_or_context_menu() {
        // Under NOTIFYICON_VERSION_4, a single left-click emits WM_LBUTTONUP then NIN_SELECT,
        // and a single right-click emits WM_RBUTTONUP then WM_CONTEXTMENU.
        assert_eq!(classify_tray_event(WM_LBUTTONUP, true), None);
        assert_eq!(classify_tray_event(NIN_SELECT, true), Some(TrayClick::Open));
        assert_eq!(classify_tray_event(NIN_KEYSELECT, true), Some(TrayClick::Open));
        assert_eq!(classify_tray_event(WM_RBUTTONUP, true), None);
        assert_eq!(classify_tray_event(WM_CONTEXTMENU, true), Some(TrayClick::ContextMenu));

        // Legacy fallback when NIM_SETVERSION failed still responds to WM_*BUTTONUP.
        assert_eq!(classify_tray_event(WM_LBUTTONUP, false), Some(TrayClick::Open));
        assert_eq!(classify_tray_event(WM_RBUTTONUP, false), Some(TrayClick::ContextMenu));
    }
}
