//! macOS native `NSStatusItem` + `NSMenu` backend via direct Objective-C runtime & AppKit FFI.
//!
//! Runs `NSApplication` on the real OS main thread with `NSApplicationActivationPolicyAccessory`
//! (no Dock icon), while the Tokio hub runtime runs on a background thread. Degrades silently
//! with zero AppKit initialization when headless / SSH / no Aqua GUI session (`CGSessionCopyCurrentDictionary`
//! returns NULL) or when `--no-tray` / `--headless` is passed.
use super::icons::{png_bytes, BarTheme};
use super::state::{MenuAction, MenuItem, TraySnapshot, TrayStatus};
use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr::null_mut;
use std::sync::{Mutex, OnceLock};
use tokio::sync::mpsc;

type Id = *mut c_void;
type Sel = *mut c_void;
type Class = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct NSSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NSPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NSRect {
    origin: NSPoint,
    size: NSSize,
}

#[link(name = "objc")]
extern "C" {
    fn objc_getClass(name: *const c_char) -> Class;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    fn objc_allocateClassPair(superclass: Class, name: *const c_char, extra_bytes: usize) -> Class;
    fn objc_registerClassPair(cls: Class);
    fn class_addMethod(cls: Class, name: Sel, imp: *const c_void, types: *const c_char) -> bool;
}

#[link(name = "AppKit", kind = "framework")]
extern "C" {}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGSessionCopyCurrentDictionary() -> *const c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: *const c_void);
}

fn cls(name: &str) -> Class {
    let c = CString::new(name).unwrap();
    unsafe { objc_getClass(c.as_ptr()) }
}

fn sel(name: &str) -> Sel {
    let c = CString::new(name).unwrap();
    unsafe { sel_registerName(c.as_ptr()) }
}

#[inline]
fn msg_send_ptr() -> *const c_void {
    objc_msgSend as unsafe extern "C" fn() as *const c_void
}

unsafe fn msg0(obj: Id, s: Sel) -> Id {
    let f: unsafe extern "C" fn(Id, Sel) -> Id = std::mem::transmute(msg_send_ptr());
    f(obj, s)
}

unsafe fn msg0_void(obj: Id, s: Sel) {
    let f: unsafe extern "C" fn(Id, Sel) = std::mem::transmute(msg_send_ptr());
    f(obj, s);
}

unsafe fn msg1_id(obj: Id, s: Sel, a1: Id) -> Id {
    let f: unsafe extern "C" fn(Id, Sel, Id) -> Id = std::mem::transmute(msg_send_ptr());
    f(obj, s, a1)
}

unsafe fn msg1_void(obj: Id, s: Sel, a1: Id) {
    let f: unsafe extern "C" fn(Id, Sel, Id) = std::mem::transmute(msg_send_ptr());
    f(obj, s, a1);
}

unsafe fn msg1_bool(obj: Id, s: Sel, a1: bool) {
    let f: unsafe extern "C" fn(Id, Sel, bool) = std::mem::transmute(msg_send_ptr());
    f(obj, s, a1);
}

unsafe fn msg1_isize(obj: Id, s: Sel, a1: isize) {
    let f: unsafe extern "C" fn(Id, Sel, isize) = std::mem::transmute(msg_send_ptr());
    f(obj, s, a1);
}

unsafe fn msg1_usize(obj: Id, s: Sel, a1: usize) {
    let f: unsafe extern "C" fn(Id, Sel, usize) = std::mem::transmute(msg_send_ptr());
    f(obj, s, a1);
}

unsafe fn msg0_rect(obj: Id, s: Sel) -> NSRect {
    #[cfg(target_arch = "aarch64")]
    {
        let f: unsafe extern "C" fn(Id, Sel) -> NSRect = std::mem::transmute(msg_send_ptr());
        f(obj, s)
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        extern "C" {
            fn objc_msgSend_stret(ret: *mut NSRect, obj: Id, s: Sel);
        }
        let mut r = NSRect { origin: NSPoint { x: 0.0, y: 0.0 }, size: NSSize { width: 0.0, height: 0.0 } };
        objc_msgSend_stret(&mut r, obj, s);
        r
    }
}

unsafe fn msg0_size(obj: Id, s: Sel) -> NSSize {
    let f: unsafe extern "C" fn(Id, Sel) -> NSSize = std::mem::transmute(msg_send_ptr());
    f(obj, s)
}

unsafe fn msg1_f64(obj: Id, s: Sel, a1: f64) -> Id {
    let f: unsafe extern "C" fn(Id, Sel, f64) -> Id = std::mem::transmute(msg_send_ptr());
    f(obj, s, a1)
}

unsafe fn msg1_size(obj: Id, s: Sel, a1: NSSize) {
    let f: unsafe extern "C" fn(Id, Sel, NSSize) = std::mem::transmute(msg_send_ptr());
    f(obj, s, a1);
}

unsafe fn nsstring(s: &str) -> Id {
    let c = CString::new(s).unwrap_or_else(|_| CString::new("").unwrap());
    let f: unsafe extern "C" fn(Class, Sel, *const c_char) -> Id =
        std::mem::transmute(msg_send_ptr());
    f(cls("NSString"), sel("stringWithUTF8String:"), c.as_ptr())
}

/// Returns `true` when this macOS process has an active Aqua WindowServer GUI session.
pub fn has_gui_session() -> bool {
    if std::env::var_os("BACKPLANE_TRAY_SELFTEST_DIR").is_some() {
        return true;
    }
    unsafe {
        let dict = CGSessionCopyCurrentDictionary();
        if dict.is_null() {
            return false;
        }
        CFRelease(dict);
        true
    }
}

struct AppState {
    snap: TraySnapshot,
    actions: Vec<MenuAction>,
    action_tx: Option<mpsc::UnboundedSender<MenuAction>>,
    target: usize,
    status_item: usize,
    stopped: bool,
    app_stopped: bool,
}

static STATE: OnceLock<Mutex<AppState>> = OnceLock::new();

fn state() -> &'static Mutex<AppState> {
    STATE.get_or_init(|| {
        Mutex::new(AppState {
            snap: TraySnapshot::default(),
            actions: Vec::new(),
            action_tx: None,
            target: 0,
            status_item: 0,
            stopped: false,
            app_stopped: false,
        })
    })
}

/// Called from `main()` on macOS when the tray should own the OS main thread.
/// Runs `hub_entry` on a background thread and runs `[NSApp run]` on the OS main thread.
pub fn run_main_thread(hub_entry: impl FnOnce() + Send + 'static) {
    // Initialize AppKit on the main thread before spawning the hub thread.
    unsafe {
        let pool = msg0(msg0(cls("NSAutoreleasePool"), sel("alloc")), sel("init"));
        let app = msg0(cls("NSApplication"), sel("sharedApplication"));
        // NSApplicationActivationPolicyAccessory = 1 (menu bar icon, no Dock icon)
        msg1_isize(app, sel("setActivationPolicy:"), 1);

        let target = create_target_instance();
        {
            let mut st = state().lock().unwrap();
            st.target = target as usize;
        }

        // Observe macOS Light/Dark appearance changes so colored badge icons re-tint immediately.
        let dnc = msg0(cls("NSDistributedNotificationCenter"), sel("defaultCenter"));
        let f_obs: unsafe extern "C" fn(Id, Sel, Id, Sel, Id, Id) =
            std::mem::transmute(msg_send_ptr());
        f_obs(
            dnc,
            sel("addObserver:selector:name:object:"),
            target,
            sel("appearanceChanged:"),
            nsstring("AppleInterfaceThemeChangedNotification"),
            null_mut(),
        );

        let _ = std::thread::Builder::new()
            .name("bp-hub-main".into())
            .spawn(hub_entry);

        msg0_void(app, sel("run"));
        msg0_void(pool, sel("drain"));
    }
}

pub struct MacTray;

impl MacTray {
    pub fn start(
        initial: TraySnapshot,
        action_tx: mpsc::UnboundedSender<MenuAction>,
    ) -> Option<Self> {
        let target = {
            let mut st = state().lock().unwrap();
            if st.target == 0 || st.stopped {
                return None;
            }
            st.snap = initial;
            st.action_tx = Some(action_tx);
            st.target
        };
        dispatch_on_main(target as Id, "refreshTray:", false);
        Some(Self)
    }

    pub fn update(&self, snap: TraySnapshot) {
        let target = {
            let mut st = state().lock().unwrap();
            if st.target == 0 || st.stopped {
                return;
            }
            st.snap = snap;
            st.target
        };
        dispatch_on_main(target as Id, "refreshTray:", false);
    }

    pub fn shutdown(&self) {
        remove_status_item();
    }
}

/// Remove the menu bar icon without stopping `[NSApp run]`.
///
/// Called from `restarting::on_exit()` before `kicad::embed::shutdown_all()`,
/// `solidcraft::embed::shutdown_all()`, and `agents::proc::shutdown_all()` so the main thread
/// stays parked in `[NSApp run]` instead of returning from `main()` and terminating the process
/// before child process groups finish shutting down (#2617).
pub fn remove_status_item() {
    let target = {
        let mut st = state().lock().unwrap();
        if st.target == 0 || st.stopped {
            return;
        }
        st.stopped = true;
        st.target
    };
    dispatch_on_main(target as Id, "removeTray:", true);
}

/// Remove the menu bar icon (if still present) and stop `[NSApp run]` when `hub_main` returns.
pub fn shutdown_appkit() {
    let target = {
        let mut st = state().lock().unwrap();
        if st.target == 0 || st.app_stopped {
            return;
        }
        st.stopped = true;
        st.app_stopped = true;
        st.target
    };
    dispatch_on_main(target as Id, "shutdownTray:", true);
}

fn dispatch_on_main(target: Id, selector: &str, wait: bool) {
    unsafe {
        let f: unsafe extern "C" fn(Id, Sel, Sel, Id, bool) =
            std::mem::transmute(msg_send_ptr());
        f(
            target,
            sel("performSelectorOnMainThread:withObject:waitUntilDone:"),
            sel(selector),
            null_mut(),
            wait,
        );
    }
}

unsafe fn create_target_instance() -> Id {
    let cls_name = CString::new("BPTrayTarget").unwrap();
    let mut c = objc_getClass(cls_name.as_ptr());
    if c.is_null() {
        c = objc_allocateClassPair(cls("NSObject"), cls_name.as_ptr(), 0);
        let sig = CString::new("v@:@").unwrap();
        let imp_ptr = |f: extern "C" fn(Id, Sel, Id)| f as *const c_void;
        class_addMethod(c, sel("menuItemClicked:"), imp_ptr(imp_menu_clicked), sig.as_ptr());
        class_addMethod(c, sel("refreshTray:"), imp_ptr(imp_refresh_tray), sig.as_ptr());
        class_addMethod(c, sel("appearanceChanged:"), imp_ptr(imp_refresh_tray), sig.as_ptr());
        class_addMethod(c, sel("menuNeedsUpdate:"), imp_ptr(imp_menu_needs_update), sig.as_ptr());
        class_addMethod(c, sel("removeTray:"), imp_ptr(imp_remove_tray), sig.as_ptr());
        class_addMethod(c, sel("shutdownTray:"), imp_ptr(imp_shutdown_tray), sig.as_ptr());
        let kvo_sig = CString::new("v@:@@@?").unwrap();
        let kvo_ptr = imp_kvo_appearance as extern "C" fn(Id, Sel, Id, Id, Id, *mut c_void) as *const c_void;
        class_addMethod(c, sel("observeValueForKeyPath:ofObject:change:context:"), kvo_ptr, kvo_sig.as_ptr());
        objc_registerClassPair(c);
    }
    msg0(msg0(c, sel("alloc")), sel("init"))
}

extern "C" fn imp_menu_clicked(_self: Id, _cmd: Sel, sender: Id) {
    unsafe {
        let f_tag: unsafe extern "C" fn(Id, Sel) -> isize =
            std::mem::transmute(msg_send_ptr());
        let tag = f_tag(sender, sel("tag"));
        if tag <= 0 {
            return;
        }
        let idx = (tag - 1) as usize;
        let st = state().lock().unwrap();
        if let (Some(act), Some(tx)) = (st.actions.get(idx).cloned(), st.action_tx.as_ref()) {
            let _ = tx.send(act);
        }
    }
}

extern "C" fn imp_menu_needs_update(_self: Id, _cmd: Sel, _menu: Id) {
    unsafe {
        let (snap, item_ptr) = {
            let st = state().lock().unwrap();
            if st.stopped {
                return;
            }
            (st.snap.clone(), st.status_item as Id)
        };
        if !item_ptr.is_null() {
            let button = msg0(item_ptr, sel("button"));
            if !button.is_null() {
                apply_button_image(button, &snap);
            }
        }
    }
}

extern "C" fn imp_kvo_appearance(
    _self: Id,
    _cmd: Sel,
    _key_path: Id,
    _object: Id,
    _change: Id,
    _context: *mut c_void,
) {
    unsafe {
        let (snap, item_ptr) = {
            let st = state().lock().unwrap();
            if st.stopped {
                return;
            }
            (st.snap.clone(), st.status_item as Id)
        };
        if !item_ptr.is_null() {
            let button = msg0(item_ptr, sel("button"));
            if !button.is_null() {
                apply_button_image(button, &snap);
            }
        }
    }
}

/// Build a crisp 22×22pt multi-representation `NSImage` containing BOTH the exact 22px (@1x)
/// and 44px (@2x Retina) `NSBitmapImageRep` assets from `assets/tray/` — zero non-integer resampling.
unsafe fn apply_button_image(button: Id, snap: &TraySnapshot) {
    let is_dark = detect_dark_bar(button);
    let (theme, is_template) = match snap.status {
        TrayStatus::Idle => (BarTheme::Template, true),
        _ if is_dark => (BarTheme::Dark, false),
        _ => (BarTheme::Light, false),
    };
    let pt_size = NSSize { width: 22.0, height: 22.0 };
    let f_init_size: unsafe extern "C" fn(Id, Sel, NSSize) -> Id = std::mem::transmute(msg_send_ptr());
    let img = f_init_size(msg0(cls("NSImage"), sel("alloc")), sel("initWithSize:"), pt_size);
    if img.is_null() {
        return;
    }
    let f_data: unsafe extern "C" fn(Class, Sel, *const c_void, usize) -> Id =
        std::mem::transmute(msg_send_ptr());
    for px in [22u32, 44u32] {
        let png = png_bytes(snap.status, px, theme);
        let nsdata = f_data(cls("NSData"), sel("dataWithBytes:length:"), png.as_ptr() as *const c_void, png.len());
        let rep = msg1_id(msg0(cls("NSBitmapImageRep"), sel("alloc")), sel("initWithData:"), nsdata);
        if !rep.is_null() {
            msg1_size(rep, sel("setSize:"), pt_size);
            msg1_void(img, sel("addRepresentation:"), rep);
            msg0_void(rep, sel("release"));
        }
    }
    msg1_bool(img, sel("setTemplate:"), is_template);
    // NSImageOnly = 1 (centered with no title gap), NSImageScaleNone = 2 (exact 1x/2x integer pixels).
    msg1_usize(button, sel("setImagePosition:"), 1);
    msg1_usize(button, sel("setImageScaling:"), 2);
    msg1_void(button, sel("setImage:"), img);
    msg0_void(img, sel("release"));
    msg1_void(button, sel("setToolTip:"), nsstring(&snap.tooltip()));
}

unsafe fn detach_kvo(item_ptr: Id, target: Id) {
    if item_ptr.is_null() || target.is_null() {
        return;
    }
    let button = msg0(item_ptr, sel("button"));
    if !button.is_null() {
        let f_rem: unsafe extern "C" fn(Id, Sel, Id, Id) = std::mem::transmute(msg_send_ptr());
        f_rem(button, sel("removeObserver:forKeyPath:"), target, nsstring("effectiveAppearance"));
    }
}

extern "C" fn imp_refresh_tray(_self: Id, _cmd: Sel, _arg: Id) {
    unsafe {
        let (snap, target, mut item_ptr) = {
            let st = state().lock().unwrap();
            if st.stopped {
                return;
            }
            (st.snap.clone(), st.target as Id, st.status_item as Id)
        };

        let bar = msg0(cls("NSStatusBar"), sel("systemStatusBar"));
        if !snap.enabled {
            if !item_ptr.is_null() {
                detach_kvo(item_ptr, target);
                msg1_void(bar, sel("removeStatusItem:"), item_ptr);
                msg0_void(item_ptr, sel("release"));
                state().lock().unwrap().status_item = 0;
            }
            return;
        }

        if item_ptr.is_null() {
            // NSVariableStatusItemLength = -1.0
            item_ptr = msg1_f64(bar, sel("statusItemWithLength:"), -1.0);
            msg0(item_ptr, sel("retain"));
            let btn = msg0(item_ptr, sel("button"));
            if !btn.is_null() {
                // Observe effectiveAppearance via KVO so wallpaper/menu-bar luminance flips re-tint immediately.
                let f_add: unsafe extern "C" fn(Id, Sel, Id, Id, usize, *mut c_void) =
                    std::mem::transmute(msg_send_ptr());
                f_add(btn, sel("addObserver:forKeyPath:options:context:"), target, nsstring("effectiveAppearance"), 0, null_mut());
            }
            state().lock().unwrap().status_item = item_ptr as usize;
        }

        let button = msg0(item_ptr, sel("button"));
        if !button.is_null() {
            apply_button_image(button, &snap);
        }

        // Rebuild native NSMenu from the canonical shared menu schema.
        let menu = msg0(msg0(cls("NSMenu"), sel("alloc")), sel("init"));
        msg1_bool(menu, sel("setAutoenablesItems:"), false);
        msg1_void(menu, sel("setDelegate:"), target);
        let mut actions = Vec::new();
        for item in snap.menu_items() {
            match item {
                MenuItem::Header(text) | MenuItem::Subtitle(text) => {
                    let mi = make_menu_item(&text, null_mut(), null_mut(), 0, false, false);
                    msg1_void(menu, sel("addItem:"), mi);
                    msg0_void(mi, sel("release"));
                }
                MenuItem::Separator => {
                    let sep = msg0(cls("NSMenuItem"), sel("separatorItem"));
                    msg1_void(menu, sel("addItem:"), sep);
                }
                MenuItem::Action { id, label, enabled } => {
                    actions.push(id);
                    let tag = actions.len() as isize;
                    let mi = make_menu_item(&label, target, sel("menuItemClicked:"), tag, enabled, false);
                    msg1_void(menu, sel("addItem:"), mi);
                    msg0_void(mi, sel("release"));
                }
            }
        }
        state().lock().unwrap().actions = actions;
        msg1_void(item_ptr, sel("setMenu:"), menu);
        maybe_run_selftest(button, menu);
        msg0_void(menu, sel("release"));
    }
}

/// Optional live in-process verification (`BACKPLANE_TRAY_SELFTEST_DIR`): captures the real
/// `NSStatusBarButton` via `cacheDisplayInRect:toBitmapImageRep:` under Dark & Light appearance,
/// dumps the live `NSMenu` items, and fires a real menu item action.
unsafe fn maybe_run_selftest(button: Id, menu: Id) {
    static RAN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Ok(dir) = std::env::var("BACKPLANE_TRAY_SELFTEST_DIR") else { return };
    if dir.trim().is_empty() || RAN.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let _ = std::fs::create_dir_all(&dir);

    // 1. Dump live NSMenu items directly from AppKit's NSMenu.itemArray
    let items = msg0(menu, sel("itemArray"));
    let f_count: unsafe extern "C" fn(Id, Sel) -> usize = std::mem::transmute(msg_send_ptr());
    let f_at: unsafe extern "C" fn(Id, Sel, usize) -> Id = std::mem::transmute(msg_send_ptr());
    let f_bool: unsafe extern "C" fn(Id, Sel) -> bool = std::mem::transmute(msg_send_ptr());
    let f_utf8: unsafe extern "C" fn(Id, Sel) -> *const c_char = std::mem::transmute(msg_send_ptr());
    let count = f_count(items, sel("count"));
    let mut dump = String::new();
    let mut open_idx: Option<isize> = None;
    for i in 0..count {
        let mi = f_at(items, sel("objectAtIndex:"), i);
        let is_sep = f_bool(mi, sel("isSeparatorItem"));
        let enabled = f_bool(mi, sel("isEnabled"));
        let title_ns = msg0(mi, sel("title"));
        let title_ptr = if title_ns.is_null() { std::ptr::null() } else { f_utf8(title_ns, sel("UTF8String")) };
        let title = if title_ptr.is_null() { String::new() } else { CStr::from_ptr(title_ptr).to_string_lossy().into_owned() };
        if is_sep {
            dump.push_str(&format!("{i}: --- (separator)\n"));
        } else {
            dump.push_str(&format!("{i}: [{}] {}\n", if enabled { "enabled" } else { "disabled" }, title));
            if title == "Open Backplane" {
                open_idx = Some(i as isize);
            }
        }
    }
    let _ = std::fs::write(format!("{dir}/macos-live-menu.txt"), &dump);

    // 2. Capture the live NSStatusBarButton at its real laid-out bounds (no forced setFrame:)
    // under Dark and Light NSAppearance via cacheDisplayInRect:toBitmapImageRep:
    if !button.is_null() {
        msg0_void(button, sel("layoutSubtreeIfNeeded"));
        let bounds = msg0_rect(button, sel("bounds"));
        let img = msg0(button, sel("image"));
        let img_sz = if img.is_null() {
            NSSize { width: 0.0, height: 0.0 }
        } else {
            msg0_size(img, sel("size"))
        };
        let _ = std::fs::write(
            format!("{dir}/macos-live-bounds.txt"),
            format!(
                "button.bounds=({:.1},{:.1},{:.1},{:.1}) image.size=({:.1},{:.1})\n",
                bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height, img_sz.width, img_sz.height
            ),
        );
        let rect = if bounds.size.width >= 1.0 && bounds.size.height >= 1.0 {
            bounds
        } else {
            NSRect { origin: NSPoint { x: 0.0, y: 0.0 }, size: NSSize { width: 32.0, height: 24.0 } }
        };
        let f_rep: unsafe extern "C" fn(Id, Sel, NSRect) -> Id = std::mem::transmute(msg_send_ptr());
        let f_cache: unsafe extern "C" fn(Id, Sel, NSRect, Id) = std::mem::transmute(msg_send_ptr());
        let f_png: unsafe extern "C" fn(Id, Sel, usize, Id) -> Id = std::mem::transmute(msg_send_ptr());
        let f_bytes: unsafe extern "C" fn(Id, Sel) -> *const u8 = std::mem::transmute(msg_send_ptr());
        let f_len: unsafe extern "C" fn(Id, Sel) -> usize = std::mem::transmute(msg_send_ptr());
        let f_app_named: unsafe extern "C" fn(Class, Sel, Id) -> Id = std::mem::transmute(msg_send_ptr());
        for (tag, app_name) in [("dark", "NSAppearanceNameDarkAqua"), ("light", "NSAppearanceNameAqua")] {
            let app = f_app_named(cls("NSAppearance"), sel("appearanceNamed:"), nsstring(app_name));
            if !app.is_null() {
                // Triggers KVO `effectiveAppearance` -> `apply_button_image` through the real production code path.
                msg1_void(button, sel("setAppearance:"), app);
            }
            let rep = f_rep(button, sel("bitmapImageRepForCachingDisplayInRect:"), rect);
            if !rep.is_null() {
                f_cache(button, sel("cacheDisplayInRect:toBitmapImageRep:"), rect, rep);
                // NSBitmapImageFileTypePNG = 4
                let data = f_png(rep, sel("representationUsingType:properties:"), 4, null_mut());
                if !data.is_null() {
                    let ptr = f_bytes(data, sel("bytes"));
                    let len = f_len(data, sel("length"));
                    if !ptr.is_null() && len > 0 {
                        let slice = std::slice::from_raw_parts(ptr, len);
                        let _ = std::fs::write(format!("{dir}/macos-live-button-{tag}.png"), slice);
                    }
                }
            }
        }
    }

    // 3. Fire a real NSMenu action through AppKit (`performActionForItemAtIndex:`)
    if let Some(idx) = open_idx {
        msg1_isize(menu, sel("performActionForItemAtIndex:"), idx);
        let _ = std::fs::write(format!("{dir}/macos-live-action.txt"), format!("performed NSMenu item {idx} (Open Backplane)\n"));
    }
}

unsafe fn remove_status_item_on_main() {
    let (item_ptr, target) = {
        let mut st = state().lock().unwrap();
        let p = st.status_item as Id;
        st.status_item = 0;
        (p, st.target as Id)
    };
    if !item_ptr.is_null() {
        detach_kvo(item_ptr, target);
        let bar = msg0(cls("NSStatusBar"), sel("systemStatusBar"));
        msg1_void(bar, sel("removeStatusItem:"), item_ptr);
        msg0_void(item_ptr, sel("release"));
    }
}

extern "C" fn imp_remove_tray(_self: Id, _cmd: Sel, _arg: Id) {
    unsafe {
        remove_status_item_on_main();
    }
}

extern "C" fn imp_shutdown_tray(_self: Id, _cmd: Sel, _arg: Id) {
    unsafe {
        remove_status_item_on_main();
        let app = msg0(cls("NSApplication"), sel("sharedApplication"));
        msg1_void(app, sel("stop:"), null_mut());
        // Wake the runloop immediately with an application-defined NSEvent.
        let f_ev: unsafe extern "C" fn(Class, Sel, usize, NSPoint, usize, f64, isize, Id, i16, isize, isize) -> Id =
            std::mem::transmute(msg_send_ptr());
        let ev = f_ev(
            cls("NSEvent"),
            sel("otherEventWithType:location:modifierFlags:timestamp:windowNumber:context:subtype:data1:data2:"),
            15, // NSEventTypeApplicationDefined
            NSPoint { x: 0.0, y: 0.0 },
            0,
            0.0,
            0,
            null_mut(),
            0,
            0,
            0,
        );
        if !ev.is_null() {
            let f_post: unsafe extern "C" fn(Id, Sel, Id, bool) =
                std::mem::transmute(msg_send_ptr());
            f_post(app, sel("postEvent:atStart:"), ev, true);
        }
    }
}

unsafe fn detect_dark_bar(button: Id) -> bool {
    let app = msg0(button, sel("effectiveAppearance"));
    if app.is_null() {
        return true;
    }
    let name = msg0(app, sel("name"));
    if name.is_null() {
        return true;
    }
    let f_utf8: unsafe extern "C" fn(Id, Sel) -> *const c_char =
        std::mem::transmute(msg_send_ptr());
    let ptr = f_utf8(name, sel("UTF8String"));
    if ptr.is_null() {
        return true;
    }
    CStr::from_ptr(ptr).to_string_lossy().contains("Dark")
}

unsafe fn make_menu_item(title: &str, target: Id, action: Sel, tag: isize, enabled: bool, checked: bool) -> Id {
    let f_init: unsafe extern "C" fn(Id, Sel, Id, Sel, Id) -> Id =
        std::mem::transmute(msg_send_ptr());
    let mi = f_init(
        msg0(cls("NSMenuItem"), sel("alloc")),
        sel("initWithTitle:action:keyEquivalent:"),
        nsstring(title),
        action,
        nsstring(""),
    );
    if !target.is_null() {
        msg1_void(mi, sel("setTarget:"), target);
    }
    msg1_isize(mi, sel("setTag:"), tag);
    msg1_bool(mi, sel("setEnabled:"), enabled);
    if checked {
        msg1_isize(mi, sel("setState:"), 1); // NSControlStateValueOn
    }
    mi
}
