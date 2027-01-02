//! Another program's windows inside the client's (the embedded KiCad editors, docs/embedded-editors.md): a container window of ours in the client's
//! window, the program's frames made its children, one of them mapped over the pane and the rest unmapped. Unlike the Browser's Chromium
//! (viewers/cef_native.rs, the same process), these windows belong to another process, so everything here goes through X11 or async Win32 calls.
//! - On X11, the container has the screen's default (24-bit) visual: gpui's window has a 32-bit one, and GL canvases made under it are refused.
//!   On Windows, the container is a `WS_CHILD` HWND under gpui's top-level HWND (with `WS_CLIPCHILDREN` on the parent), and all geometry/visibility
//!   changes use `SWP_ASYNCWINDOWPOS` / `ShowWindowAsync` so a hung KiCad never blocks gpui's thread.
//! - Stock KiCad on Linux makes its frames as top-levels: `adopt` withdraws them from the window manager and reparents them into the container.
//!   The fork's `--embedded` makes them in the container from the start, so `adopt` finds nothing to do. On Windows, only the fork is embedded.
//! - Overlays (the palette, menus) are drawn by gpui under the container; `holes` cuts them out of the container's shape (`shape_rectangles` / `SetWindowRgn`).
#![allow(dead_code)]

/// A rectangle in the client window's physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct R { pub x: i32, pub y: i32, pub w: i32, pub h: i32 }

/// #1185: upper bound on physical coordinates/dimensions sent to an embedded KiCad container or frame (matches host `geomguard::LIMIT`).
pub const MAX_COORD: i32 = 20_000;
/// Initial hidden size for a newly created container before the first `place()` (matches KiCad's `CreateHolder` 800x600 so `fitToParent`/`PrepareFrame` never shrinks a frame to 1x1).
pub const INIT_CONTAINER_W: i32 = 800;
pub const INIT_CONTAINER_H: i32 = 600;

/// Validate a physical pane rectangle before applying it to a container or child frame.
pub fn sane_rect(r: R) -> Option<R> {
    (r.w > 0 && r.h > 0 && r.w < MAX_COORD && r.h < MAX_COORD && r.x > -MAX_COORD && r.x < MAX_COORD && r.y > -MAX_COORD && r.y < MAX_COORD).then_some(r)
}

/// What lies around KiCad's drawing canvas inside its frame, px: its panels, message strip, notices and whatever bars it still shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Insets { pub l: i32, pub t: i32, pub r: i32, pub b: i32 }
impl Insets {
    /// Believable: the canvas inside its frame, and no side wider than a panel can be (a frame caught between two layouts says anything).
    pub fn sane(&self) -> bool { [self.l, self.t, self.r, self.b].iter().all(|v| (0..=1600).contains(v)) }

    /// X11 sees the canvas, but the frame draws the notice itself. A strip above
    /// the canvas wider than a thin scaled border can be a native warning.
    /// Keep the full width too: the text and dismiss button can span both side panels.
    pub fn crop(self) -> Self {
        if self.t > 4 { Self::default() } else { self }
    }
}
/// The canvas fit (screens/shell.rs) moves KiCad's panels outside the pane unless
/// its native notice area needs the whole frame. None disables fitting altogether.
static FIT: std::sync::Mutex<Option<std::collections::HashMap<u64, Insets>>> = std::sync::Mutex::new(None);
/// Turn the canvas fit on or off; true when that changed something (the frame is then placed again).
pub fn fit_switch(on: bool) -> bool {
    let mut f = FIT.lock().unwrap_or_else(|e| e.into_inner());
    if on == f.is_some() { return false }
    *f = on.then(Default::default); true
}
/// Frame `k`'s applied crop; true when they differ from those in use.
pub fn fit_set(k: u64, i: Insets) -> bool {
    let mut f = FIT.lock().unwrap_or_else(|e| e.into_inner());
    let Some(m) = f.as_mut() else { return false };
    if m.len() > 64 { m.clear(); }
    m.insert(k, i) != Some(i)
}
pub fn fit_of(k: u64) -> Insets { FIT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&k).copied()).unwrap_or_default() }
/// Where frame `k` goes for a pane at `at` of `size`: over it exactly, or around it by the frame's insets.
pub fn fitted_at(k: u64, at: (i32, i32), size: (u32, u32)) -> (i32, i32, u32, u32) {
    let i = fit_of(k);
    (at.0 - i.l, at.1 - i.t, size.0 + (i.l + i.r) as u32, size.1 + (i.t + i.b) as u32)
}

/// Convert logical GPUI bounds and scale factor into a validated physical `R`, edge-snapping
/// right/bottom (`round((x + w) * s) - rx`) to eliminate 1px seams at fractional DPI (125%/150%/175%),
/// while rejecting NaN, infinity, non-positive scale/size, and out-of-range coordinates.
pub fn pane_rect_from_f32(x: f32, y: f32, w: f32, h: f32, scale: f32) -> Option<R> {
    if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && scale.is_finite() && scale > 0.0) {
        return None;
    }
    let s = scale as f64;
    let rx = (x as f64 * s).round();
    let ry = (y as f64 * s).round();
    let rright = ((x as f64 + w as f64) * s).round();
    let rbottom = ((y as f64 + h as f64) * s).round();
    let (rw, rh) = (rright - rx, rbottom - ry);
    let lim = MAX_COORD as f64;
    if rx.abs() >= lim || ry.abs() >= lim || rw <= 0.0 || rh <= 0.0 || rw >= lim || rh >= lim {
        return None;
    }
    sane_rect(R { x: rx as i32, y: ry as i32, w: rw as i32, h: rh as i32 })
}

/// Windows: center position `(x, y)` for a floating KiCad dialog over `owner` `(left, top, right, bottom)` using raw `dialog`
/// `(left, top, right, bottom)` bounds, or `None` when `owner` is minimized/off-screen or dimensions overflow/are out of range.
pub fn dialog_center_pos(owner: (i32, i32, i32, i32), dialog: (i32, i32, i32, i32)) -> Option<(i32, i32)> {
    let (l, t, r, b) = owner;
    let (dl, dt, dr, db) = dialog;
    let (ow, oh) = (r.checked_sub(l)?, b.checked_sub(t)?);
    let (dw, dh) = (dr.checked_sub(dl)?, db.checked_sub(dt)?);
    if l <= -MAX_COORD || t <= -MAX_COORD || l >= MAX_COORD || t >= MAX_COORD
        || ow <= 0 || oh <= 0 || ow >= MAX_COORD || oh >= MAX_COORD
        || dw <= 0 || dh <= 0 || dw >= MAX_COORD || dh >= MAX_COORD
    {
        return None;
    }
    Some((l + (ow - dw) / 2, t + (oh - dh) / 2))
}

/// The kind of an editor frame from its title, for stock KiCad (the fork reports kinds itself), named as the hub and the fork's embed IPC name
/// them: `PCB`, `SCH`, `PCB_3D`, `SYMBOL_EDITOR`, `FOOTPRINT_EDITOR`, or `MANAGER` (the project manager, hosting the editors; never shown).
pub fn kind_of_title(title: &str) -> &'static str {
    let t = title.trim_start_matches('*');
    let last = t.rsplit(['—', '-']).next().unwrap_or(t).trim();
    match last {
        "PCB Editor" => "PCB", // i18n-ok: stock KiCad frame titles and wire frame kinds
        "Schematic Editor" => "SCH", // i18n-ok: stock KiCad frame titles and wire frame kinds
        "3D Viewer" => "PCB_3D", // i18n-ok: stock KiCad frame titles and wire frame kinds
        "Symbol Editor" => "SYMBOL_EDITOR", // i18n-ok: stock KiCad frame titles and wire frame kinds
        "Footprint Editor" => "FOOTPRINT_EDITOR", // i18n-ok: stock KiCad frame titles and wire frame kinds
        "Gerber Viewer" | "GerbView" => "GERBVIEW", // i18n-ok: stock KiCad frame titles and wire frame kinds
        "EM Simulator (openEMS)" => "EM_SIMULATOR", // i18n-ok: KiCad frame title and wire frame kind
        "SPICE Simulator" | "Simulator" => "SIMULATOR", // i18n-ok: KiCad frame titles and wire frame kinds
        _ if t.starts_with("3D Viewer") => "PCB_3D", // i18n-ok: stock KiCad frame titles and wire frame kinds
        _ => "MANAGER", // i18n-ok: wire frame kind
    }
}

/// How stock KiCad is asked for an editor it has not opened: (the kind of frame to press it in, keysym, X modifier mask). KiCad 10.0's own
/// shortcuts: Ctrl+P (PCB), Ctrl+E (schematic), Ctrl+L (symbols), Ctrl+F (footprints) in the project manager; Alt+3 (3D) in the PCB editor.
pub fn stock_opener(want: &str) -> Option<(&'static str, u32, u16)> {
    match want { "PCB" => Some(("MANAGER", 0x70, 4)), "SCH" => Some(("MANAGER", 0x65, 4)), "SYMBOL_EDITOR" => Some(("MANAGER", 0x6c, 4)), "FOOTPRINT_EDITOR" => Some(("MANAGER", 0x66, 4)), "PCB_3D" => Some(("PCB", 0x33, 8)), _ => None } // i18n-ok: wire frame kinds
}

/// The rectangles of `pane` left when `over` (in the same coordinates) are cut out of it, relative to the pane's top-left: at most four per
/// overlay, slicing top and bottom bands first. Overlays outside the pane cut nothing.
pub fn cut(pane: R, over: &[R]) -> Vec<R> {
    let mut keep = vec![R { x: 0, y: 0, w: pane.w, h: pane.h }];
    for o in over {
        let o = R { x: o.x - pane.x, y: o.y - pane.y, w: o.w, h: o.h };
        let mut next = Vec::new();
        for k in keep {
            let (x0, y0, x1, y1) = (o.x.max(k.x), o.y.max(k.y), (o.x + o.w).min(k.x + k.w), (o.y + o.h).min(k.y + k.h));
            if x0 >= x1 || y0 >= y1 { next.push(k); continue }
            if y0 > k.y { next.push(R { x: k.x, y: k.y, w: k.w, h: y0 - k.y }); }
            if y1 < k.y + k.h { next.push(R { x: k.x, y: y1, w: k.w, h: k.y + k.h - y1 }); }
            if x0 > k.x { next.push(R { x: k.x, y: y0, w: x0 - k.x, h: y1 - y0 }); }
            if x1 < k.x + k.w { next.push(R { x: x1, y: y0, w: k.x + k.w - x1, h: y1 - y0 }); }
        }
        keep = next;
    }
    keep
}

/// What the editor's side sent the client (`events`).
#[derive(Clone, Debug, PartialEq)]
pub enum Ev { /** Ctrl+`: the keyboard back to the client */ Escape, /** a button press over the unfocused container (replayed to KiCad) */ Click, /** Windows: a press the input shield took; the hand-in is already done there and the press replayed, so the pane only notes KiCad has the keys (a second hand-in after the replay moved KiCad's focus off the canvas mid right-click and its context menu never opened, run SB3) */ ShieldClick, /** a reserved chord, as gpui names a keystroke */ Key(String), /** KiCad took the keyboard on a click into this frame */ Focus(u64) }

/// Drain queued native events belonging to `container` or `toplevel` (plus untagged `0` entries), leaving other panes' events queued.
pub(crate) fn take_events_for(queue: &mut Vec<(u64, Ev)>, container: u64, toplevel: u64) -> Vec<Ev> {
    let mut taken = Vec::new();
    let mut kept = Vec::new();
    for (w, ev) in queue.drain(..) {
        if w == 0 || (container != 0 && w == container) || (toplevel != 0 && w == toplevel) {
            taken.push(ev);
        } else {
            kept.push((w, ev));
        }
    }
    *queue = kept;
    taken
}

/// Discard queued native events tagged for `container` when that pane is off-page, without touching other panes' events.
pub(crate) fn discard_events_for_container(queue: &mut Vec<(u64, Ev)>, container: u64) {
    if container == 0 {
        return;
    }
    queue.retain(|(w, _)| *w != container);
}

/// A reserved chord from `_BACKPLANE_KEY` (an X keysym and modifier mask) as gpui's keystroke text: `ctrl-k`, `ctrl-shift-tab`, `ctrl-``.
pub fn chord(keysym: u32, mods: u32) -> Option<String> {
    let key = match keysym { 0x20..=0x7e => char::from_u32(keysym)?.to_ascii_lowercase().to_string(), 0xff09 | 0xfe20 /* ISO_Left_Tab: GTK's Shift+Tab */ => "tab".into(), 0xff0d => "enter".into(), 0xff1b => "escape".into(), _ => return None };
    let mut s = String::new();
    if mods & 4 != 0 { s.push_str("ctrl-"); } if mods & 8 != 0 { s.push_str("alt-"); } if mods & 0x40 != 0 { s.push_str("super-"); } if mods & 1 != 0 { s.push_str("shift-"); }
    Some(s + &key)
}

/// Default reserved chord index from Windows `WM_APP + 0x102` (`wParam = aData[3]`, index in `BACKPLANE_EMBED::m_reserved`).
pub fn reserved_chord_index(idx: usize) -> Option<&'static str> {
    match idx {
        0 => Some("ctrl-k"), // i18n-ok: gpui keystroke
        1 => Some("ctrl-j"), // i18n-ok: gpui keystroke
        2 => Some("ctrl-tab"), // i18n-ok: gpui keystroke
        3 => Some("ctrl-shift-tab"), // i18n-ok: gpui keystroke
        4 => Some("ctrl-`"), // i18n-ok: gpui keystroke
        5 => Some("ctrl-;"), // i18n-ok: gpui keystroke (a comment: host kicad/comment.rs RESERVED)
        6 => Some("alt-shift-b"), // i18n-ok: gpui keystroke (the management panels: BOM, Checks, Lifecycle, Fab; host kicad/comment.rs RESERVED)
        7 => Some("alt-shift-c"), // i18n-ok: gpui keystroke
        8 => Some("alt-shift-l"), // i18n-ok: gpui keystroke
        9 => Some("alt-shift-f"), // i18n-ok: gpui keystroke
        // macOS: Cmd+H (#1198), at 10 only where ';' is index 63 (host kicad/comment.rs `reserved`); mac_chord makes it cmd-h
        10 if cfg!(target_os = "macos") => Some("ctrl-h"), // i18n-ok: gpui keystroke
        10 => Some(";"), // i18n-ok: gpui keystroke (bp.13: KiCad's own comment key, host kicad/comment.rs `reserved`)
        63 => Some(";"), // i18n-ok: gpui keystroke (KiCad's comment key handed over, bp.13 batch 5 "comment-key-63": a fixed index no reserved chord takes)
        _ => None,
    }
}

/// Windows: whether a visible top-level window of KiCad's is a floating dialog that `dialogs` owns and centres over Backplane's window:
/// not a child, with a real caption (both WS_CAPTION bits: WS_BORDER|WS_DLGFRAME), and never a popup menu (#32768) or a tooltip.
/// A popup menu is WS_POPUP|WS_BORDER (one caption bit): taking it for a dialog re-owned and re-centred KiCad's right-click menu,
/// which moved it off the cursor or closed it at once.
/// Style bits stripped when adopting a standalone top-level Win32 window (e.g. SolidCraft) into an embedded child container,
/// including `WS_MAXIMIZE` and `WS_MINIMIZE` so a zoomed/minimized child cannot overflow or disappear inside the pane.
pub const WIN_ADOPT_STRIP_STYLE: u32 =
    0x00C0_0000 // WS_CAPTION
    | 0x0004_0000 // WS_THICKFRAME
    | 0x0002_0000 // WS_MINIMIZEBOX
    | 0x0001_0000 // WS_MAXIMIZEBOX
    | 0x0008_0000 // WS_SYSMENU
    | 0x8000_0000 // WS_POPUP
    | 0x0080_0000 // WS_BORDER
    | 0x0100_0000 // WS_MAXIMIZE
    | 0x2000_0000; // WS_MINIMIZE
pub const WIN_CHILD_STYLE: u32 = 0x4000_0000; // WS_CHILD
pub const WIN_CLIPSIBLINGS_STYLE: u32 = 0x0400_0000; // WS_CLIPSIBLINGS
pub const WIN_MAXIMIZE_STYLE: u32 = 0x0100_0000; // WS_MAXIMIZE
pub const WIN_MINIMIZE_STYLE: u32 = 0x2000_0000; // WS_MINIMIZE

/// Compute the target Win32 `GWL_STYLE` for an adopted embedded child HWND.
pub fn adopted_child_style(style: u32) -> u32 {
    (style & !WIN_ADOPT_STRIP_STYLE) | WIN_CHILD_STYLE | WIN_CLIPSIBLINGS_STYLE
}

/// Whether an embedded Win32 child HWND needs to be restored/repositioned to fill `(0, 0, target_w, target_h)`.
pub fn child_needs_resync(rect: R, target_w: i32, target_h: i32, style: u32) -> bool {
    (style & (WIN_MAXIMIZE_STYLE | WIN_MINIMIZE_STYLE)) != 0
        || (rect.x, rect.y, rect.w, rect.h) != (0, 0, target_w, target_h)
}

pub fn floating_dialog(style: u32, class: &str) -> bool {
    const WS_CHILD: u32 = 0x4000_0000;
    const WS_CAPTION: u32 = 0x00C0_0000;
    if style & WS_CHILD != 0 || style & WS_CAPTION != WS_CAPTION { return false }
    !matches!(class, "#32768" | "tooltips_class32") // i18n-ok: Win32 window class names
}

/// Windows (#1801): what `dialogs()` should do with a visible floating dialog of KiCad's, given its `GW_OWNER` chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogOwnerAction {
    /// Re-own the dialog to Backplane's `toplevel` and centre it over `toplevel` on first sight.
    ReownAndCenter,
    /// Already directly owned by Backplane's `toplevel`: keep its owner and centre it over `toplevel` on first sight.
    KeepOwnerAndCenter,
    /// Nested under another visible floating dialog of the same process (or already transitively owned by `toplevel`):
    /// leave both its owner and position untouched so Win32's modal owner chain, Z-order, and owner re-enable on close stay intact.
    LeaveNested,
}

/// Summary of one window along a dialog's `GW_OWNER` chain (excluding the dialog itself).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnerNode {
    pub hwnd: u64,
    pub same_pid: bool,
    pub visible_floating_dialog: bool,
}

/// Windows (#1801): decide how `dialogs()` handles a floating dialog from its `GW_OWNER` chain (immediate owner first).
/// Nested modal dialogs (e.g. Footprint Properties -> Select 3D Model / Windows file picker / "Use relative path?")
/// must keep their parent dialog as `GW_OWNER`: overwriting `GWLP_HWNDPARENT` to Backplane's `toplevel` detaches the
/// child modal from its disabled parent dialog, letting it fall behind the disabled parent or breaking modal owner
/// re-enable/activation on close so the parent dialog locks up and cannot be closed.
pub fn dialog_owner_action(toplevel: u64, owners: &[OwnerNode]) -> DialogOwnerAction {
    let Some(first) = owners.first() else {
        return DialogOwnerAction::ReownAndCenter;
    };
    if first.hwnd == toplevel {
        return DialogOwnerAction::KeepOwnerAndCenter;
    }
    if owners.iter().any(|o| o.hwnd == toplevel || (o.same_pid && o.visible_floating_dialog)) {
        return DialogOwnerAction::LeaveNested;
    }
    DialogOwnerAction::ReownAndCenter
}

/// A frame the container holds: its window, its title as the program last set it, and its kind.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame { pub window: u64, pub title: String, pub kind: &'static str }

/// Which top-levels have a KiCad pane's frame on screen now (the pane in the page, its frame placed): the Linux focus proxy is used only
/// there. Elsewhere nothing of KiCad is under the pointer, the descendant rule cannot give it a key, and the focus stays where GPUI and the
/// Browser tab put it, as before #1505 (a click into the Browser's page with a pane hidden in the window was moved off the page).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// Keyed by the top-level and, within it, by the native child (a pane's container; the Browser's page can register its own): the
/// top-level counts as on screen while any of its children is.
#[derive(Debug, Default)]
pub(crate) struct PaneScreens(std::collections::HashMap<u64, std::collections::HashSet<u64>>);
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl PaneScreens {
    /// Child `child` of top-level `top` on screen or not: true when this brings the top-level on screen (none of its children was; the
    /// redirect resumes: a focus left on the top-level itself moves to its proxy)
    pub(crate) fn set(&mut self, top: u64, child: u64, on: bool) -> bool {
        let was = self.on(top);
        if on { self.0.entry(top).or_default().insert(child); } else if let Some(s) = self.0.get_mut(&top) { s.remove(&child); if s.is_empty() { self.0.remove(&top); } }
        !was && self.on(top)
    }
    pub(crate) fn on(&self, top: u64) -> bool { self.0.get(&top).is_some_and(|s| !s.is_empty()) }
}

/// The Linux focus proxy's redirect cap (#1519): at most `per` redirects of the focus to the proxy within `span`; one more starts a rest of
/// `rest` with the focus left on the top-level, and when the rest has run out one re-check is due (the pane's tick moves a focus still
/// left on the top-level to the proxy again, counted as the next burst's first). Pure, so its cycle is tested on every platform.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[derive(Debug)]
pub(crate) struct RedirectCap { per: u32, span: std::time::Duration, rest: std::time::Duration, start: Option<std::time::Instant>, n: u32, rest_until: Option<std::time::Instant>, recheck_due: bool }
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl RedirectCap {
    pub(crate) const fn new(per: u32, span: std::time::Duration, rest: std::time::Duration) -> Self {
        RedirectCap { per, span, rest, start: None, n: 0, rest_until: None, recheck_due: false }
    }
    /// A redirect asked for at `now`: allowed, or refused (resting, or this one tripped the cap; then true is never answered before the
    /// rest has run out). Returns (allowed, tripped now).
    pub(crate) fn allow(&mut self, now: std::time::Instant) -> (bool, bool) {
        if let Some(r) = self.rest_until { if now < r { return (false, false) } self.rest_until = None; self.start = None; self.n = 0; }
        if self.start.is_none_or(|s| now.duration_since(s) > self.span) { self.start = Some(now); self.n = 0; }
        self.n += 1;
        if self.n > self.per { self.rest_until = Some(now + self.rest); self.recheck_due = true; return (false, true) }
        (true, false)
    }
    /// Milliseconds to the next recovery check, or an indefinite wait with no recovery pending.
    #[cfg(target_os = "linux")]
    fn recheck_timeout(&self, now: std::time::Instant) -> i32 {
        if !self.recheck_due { return -1 }
        let remaining = self.rest_until.map_or(std::time::Duration::ZERO, |until| until.saturating_duration_since(now));
        remaining.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32
    }
    /// True once when a rest has run out, then false until the cap trips again.
    pub(crate) fn recheck(&mut self, now: std::time::Instant) -> bool {
        if !self.recheck_due || self.rest_until.is_some_and(|r| now < r) { return false }
        self.recheck_due = false;
        true
    }
}

/// How many sampled BGRA pixels of a picture are painted (neither black nor the placeholder's ground); 0 under four distinct colours.
#[cfg(any(target_os = "linux", windows))]
fn lit_pixels(bgra: &[u8]) -> usize {
    let mut lit = 0usize;
    let mut buckets = std::collections::HashSet::new();
    for p in bgra.chunks(4).step_by(97) {
        if p.len() < 3 { continue }
        let (b, g, r) = (p[0], p[1], p[2]);
        let is_placeholder = r <= 12 && (8..=28).contains(&g) && (20..=52).contains(&b);
        if (b > 24 || g > 24 || r > 24) && !is_placeholder {
            lit += 1;
            buckets.insert((b >> 4, g >> 4, r >> 4));
        }
    }
    if buckets.len() >= 4 { lit } else { 0 }
}

/// The windows under `root`: each child but `skip`, then its children, then theirs, `deep` levels down, before the next child. `kids` answers the children
/// of many windows at once and is asked once a level, however many windows there are.
#[cfg(target_os = "linux")]
fn below(root: u32, skip: u32, deep: usize, kids: &dyn Fn(&[u32]) -> Vec<Vec<u32>>) -> Vec<u32> {
    // of each child: all found so far, and where its last level begins
    let mut tops: Vec<(Vec<u32>, usize)> = kids(&[root]).concat().into_iter().filter(|w| *w != skip).map(|w| (vec![w], 0)).collect();
    for _ in 0..deep {
        let last: Vec<u32> = tops.iter().flat_map(|(ws, at)| ws[*at..].iter().copied()).collect(); if last.is_empty() { break }
        let mut found = kids(&last).into_iter();
        for (ws, at) in &mut tops { let n = ws.len() - *at; *at = ws.len(); ws.extend(found.by_ref().take(n).flatten()); }
    }
    tops.into_iter().flat_map(|(ws, _)| ws).collect()
}

#[cfg(target_os = "linux")]
mod sandbox;
#[cfg(target_os = "linux")]
mod imp {
    use super::{Frame, R};
    use std::{os::{fd::AsRawFd, unix::net::UnixDatagram}, sync::{Arc, Mutex, MutexGuard, OnceLock, atomic::{AtomicBool, Ordering}}, time::Instant};
    use x11rb::{connection::Connection, protocol::{shape::{self, ConnectionExt as _}, xproto::*}, rust_connection::RustConnection, wrapper::ConnectionExt as _};

    static SCREEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    /// One connection of our own (gpui's is not ours to use).
    fn conn() -> Option<MutexGuard<'static, Option<RustConnection>>> {
        static C: OnceLock<Mutex<Option<RustConnection>>> = OnceLock::new();
        let g = C.get_or_init(|| Mutex::new(match RustConnection::connect(None) {
            Ok((c, n)) => { SCREEN.store(n, std::sync::atomic::Ordering::Relaxed); Some(c) }
            Err(e) => { eprintln!("GPUI_LOG {{\"kicad_x11\":{}}}", serde_json::Value::String(e.to_string())); None }
        })).lock().ok()?;
        g.is_some().then_some(g)
    }
    fn root(c: &RustConnection) -> Option<Window> { c.setup().roots.get(SCREEN.load(std::sync::atomic::Ordering::Relaxed)).map(|s| s.root) }
    /// An atom's number, asked of the server once per name (a round trip each time otherwise). Atoms belong to the X server, and every
    /// connection here is to the one `$DISPLAY` (`conn`'s, made once and kept), so a number once known stays right; a failed ask is not kept.
    fn atom(c: &RustConnection, n: &str) -> u32 {
        static ATOMS: OnceLock<Mutex<std::collections::HashMap<String, u32>>> = OnceLock::new();
        let cache = ATOMS.get_or_init(Default::default);
        if let Some(&a) = cache.lock().ok().as_ref().and_then(|m| m.get(n)) { return a }
        let a = c.intern_atom(false, n.as_bytes()).ok().and_then(|r| r.reply().ok()).map_or(0, |r| r.atom);
        if a != 0 { if let Ok(mut m) = cache.lock() { m.insert(n.to_string(), a); } }
        a
    }
    fn prop32(c: &RustConnection, w: Window, p: u32, t: impl Into<u32>) -> Vec<u32> {
        c.get_property(false, w, p, t.into(), 0, 64).ok().and_then(|r| r.reply().ok()).and_then(|r| r.value32().map(|v| v.collect())).unwrap_or_default()
    }
    fn title(c: &RustConnection, w: Window) -> String {
        let (name, utf8) = (atom(c, "_NET_WM_NAME"), atom(c, "UTF8_STRING")); // i18n-ok: X11 atom names
        let get = |p: u32, t: u32| c.get_property(false, w, p, t, 0, 1024).ok().and_then(|r| r.reply().ok()).map(|r| String::from_utf8_lossy(&r.value).into_owned()).filter(|s| !s.is_empty());
        get(name, utf8).or_else(|| get(u32::from(AtomEnum::WM_NAME), u32::from(AtomEnum::STRING))).unwrap_or_default()
    }

    /// A window of ours in the client's window `parent`, with the screen's default visual, unmapped until `place` maps it.
    pub fn container(parent: u64) -> Option<u64> {
        let parent = parent as u32;
        let g = conn()?; let c = g.as_ref().unwrap();
        let scr = c.setup().roots.get(SCREEN.load(std::sync::atomic::Ordering::Relaxed))?;
        let id = c.generate_id().ok()?;
        c.create_window(scr.root_depth, id, parent, 0, 0, super::INIT_CONTAINER_W as u16, super::INIT_CONTAINER_H as u16, 0, WindowClass::INPUT_OUTPUT, scr.root_visual,
            &CreateWindowAux::new().background_pixmap(x11rb::NONE).border_pixel(scr.black_pixel).colormap(scr.default_colormap)
                .event_mask(EventMask::SUBSTRUCTURE_NOTIFY)).ok()?.check().ok()?;
        let _ = c.flush(); containers().lock().unwrap().insert(id);
        // Keep a second subscription for the pane's pump if the watcher is unavailable.
        let mask = c.get_window_attributes(parent).ok().and_then(|r| r.reply().ok()).map_or(EventMask::NO_EVENT, |a| a.your_event_mask);
        let _ = c.change_window_attributes(parent, &ChangeWindowAttributesAux::new().event_mask(mask | EventMask::FOCUS_CHANGE));
        focus_proxy(c, parent);
        Some(id as u64)
    }
    pub fn container_for(parent: u64, _key: &str) -> Option<u64> { container(parent) }
    /// Per top-level that holds a pane: a window of ours that is not an ancestor of KiCad's frame, holding the X focus while Backplane has
    /// the keyboard. With the focus on the top-level itself, core X gave every key to the window under the pointer when that was inside it,
    /// and KiCad's frame is (the top-level > our container > KiCad): typing in the composer with the pointer resting over the pane ran KiCad's
    /// hotkeys (the right-rail lead's gate a2; as long as the pane has been embedded on Linux). Focused here, the keys go to this window,
    /// which GPUI made and reads as the top-level's own (a key never propagates above the focus window); GPUI's window stays active (a
    /// FocusOut with detail Inferior is not a deactivation: client.rs). InputOnly, 1x1, outside the window: never under the pointer.
    fn proxies() -> &'static Mutex<std::collections::HashMap<u32, u32>> { static P: OnceLock<Mutex<std::collections::HashMap<u32, u32>>> = OnceLock::new(); P.get_or_init(Default::default) }
    fn focus_proxy(c: &RustConnection, top: u32) -> Option<u32> {
        if let Some(p) = proxies().lock().unwrap().get(&top).copied() { return Some(p) }
        // GPUI's own (vendor gpui PATCH.md, x11 `key_proxy`): it reads the keys, since a key never propagates above the focus window
        let id = prop32(c, top, atom(c, "_BACKPLANE_KEY_PROXY"), AtomEnum::WINDOW).first().copied().filter(|&p| p != 0)?;
        // the top-level's focus changes come to the focus watcher's connection too (each client selects its own): a focus put on it (the
        // window manager, GPUI's activate) moves on to the proxy at once (watch_focus)
        proxies().lock().unwrap().insert(top, id);
        watch_focus(top);
        // The top-level can already have focus when a child attaches, with no FocusIn to come.
        redirect_focus(c, Some(top));
        let _ = c.flush();
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_focus_proxy": id, "top": top})); }
        Some(id)
    }
    /// The focus watcher: a connection and a thread of their own, FocusChange selected on every top-level with a proxy, for every native
    /// child (a KiCad pane's container, the Browser's page): the focus put on a top-level itself (the window manager on a click or
    /// activation, GPUI's activate) goes on to its proxy at once, while a child is on screen there (pane_on_screen). Not when it went into a
    /// child (the proxy, KiCad, the Browser's Chromium). Also while the pane still says KiCad has the keys: a click outside the pane that the
    /// window manager answers by focusing the top-level (openbox, xfwm4) comes before GPUI has handled the click, and in that gap (4-40 ms
    /// measured) a key over the pane went to KiCad (the race, 1 of 20 on a real desktop). The pane reads its keys from the X focus
    /// (has_focus of its container), and a focus on the top-level or on its proxy reads the same there; a hand-in that follows focuses
    /// KiCad's frame from either. Its own thread, not the pane's wake thread: a window with only the Browser has no pane to wake, and the
    /// thread waits on nothing but these events (the wake thread also reads the pane's own).
    struct FocusWatcher {
        connection: Arc<RustConnection>,
        wake: UnixDatagram,
    }
    static WATCHER: OnceLock<Option<FocusWatcher>> = OnceLock::new();
    static WATCHER_RUNNING: AtomicBool = AtomicBool::new(false);

    fn watcher_error(stage: &str, error: impl std::fmt::Display) {
        eprintln!("GPUI_LOG {}", serde_json::json!({"native_focus_watcher": stage, "error": error.to_string()}));
    }

    impl FocusWatcher {
        fn start() -> Result<Self, Box<dyn std::error::Error>> {
            let connection = Arc::new(RustConnection::connect(None)?.0);
            let (wake, notices) = UnixDatagram::pair()?;
            wake.set_nonblocking(true)?;
            let receiver = connection.clone();
            WATCHER_RUNNING.store(true, Ordering::Release);
            let thread = std::thread::Builder::new().name("x11-focus-proxy".into()).spawn(move || {
                let result = watch_focus_events(&receiver, &notices);
                WATCHER_RUNNING.store(false, Ordering::Release);
                watcher_error("stopped", result);
                // FocusIn may already have been consumed by the pump before the failure.
                if let Some(g) = conn() {
                    redirect_focus(g.as_ref().unwrap(), None);
                }
            });
            if let Err(error) = thread {
                WATCHER_RUNNING.store(false, Ordering::Release);
                return Err(error.into());
            }
            Ok(Self { connection, wake })
        }
    }

    fn watch_focus_events(c: &RustConnection, notices: &UnixDatagram) -> Box<dyn std::error::Error> {
        let mut fds = [
            libc::pollfd { fd: c.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: notices.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        loop {
            let timeout = {
                let mut cap = CAP.lock().unwrap_or_else(|e| e.into_inner());
                let now = Instant::now();
                let timeout = cap.recheck_timeout(now);
                let due = cap.recheck(now);
                drop(cap);
                if due { redirect_focus(c, None); }
                timeout
            };
            match c.poll_for_event() {
                Ok(Some(x11rb::protocol::Event::FocusIn(f))) => { redirect_focus(c, Some(f.event)); }
                Ok(Some(_)) => {}
                Err(error) => return error.into(),
                Ok(None) => {
                    if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) } < 0 {
                        let error = std::io::Error::last_os_error();
                        if error.kind() == std::io::ErrorKind::Interrupted { continue }
                        return error.into();
                    }
                    if fds[1].revents & libc::POLLIN != 0 {
                        if let Err(error) = notices.recv(&mut [0]) { return error.into() }
                    }
                }
            }
        }
    }

    fn watch_focus(top: u32) {
        let Some(watcher) = WATCHER.get_or_init(|| match FocusWatcher::start() {
            Ok(watcher) => Some(watcher),
            Err(error) => { watcher_error("failed to start", error); None } // i18n-ok: structured diagnostic log
        }) else { return };
        let result = watcher.connection.change_window_attributes(top,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::FOCUS_CHANGE));
        let error = match result {
            Ok(request) => request.check().err().map(|e| e.to_string()),
            Err(error) => Some(error.to_string()),
        };
        if let Some(error) = error { watcher_error("could not subscribe", error); } // i18n-ok: structured diagnostic log
        // The checked request can queue events in x11rb while draining the socket.
        let _ = watcher.wake.send(&[0]);
    }

    // The event may have been queued before focus moved elsewhere. With no event (cap recovery),
    // look up the top-level that actually holds focus, across all registered native children.
    fn redirect_focus(c: &RustConnection, event_top: Option<u32>) {
        let proxy_for = |top| proxies().lock().unwrap().get(&top).copied().filter(|_| pane_on_screen(top));
        let event_proxy = event_top.and_then(proxy_for);
        if event_top.is_some() && event_proxy.is_none() { return }
        with_server_grab(c, || {
            let Some(focus) = c.get_input_focus().ok().and_then(|request| request.reply().ok()).map(|r| r.focus) else { return };
            if event_top.is_some_and(|top| top != focus) { return }
            if let Some(proxy) = event_proxy.or_else(|| proxy_for(focus)).filter(|_| redirect_allowed()) {
                let _ = c.set_input_focus(InputFocus::PARENT, proxy, x11rb::CURRENT_TIME);
            }
        });
    }

    // A focus check and its SetInputFocus are one operation with respect to other X clients.
    fn with_server_grab(c: &RustConnection, operation: impl FnOnce()) {
        if c.grab_server().is_err() { return }
        operation();
        let _ = c.ungrab_server();
        let _ = c.flush();
    }

    /// Native children that are not a KiCad pane's container (the Browser's page: cef_native), per top-level: the proxy is kept while any is.
    fn others() -> &'static Mutex<std::collections::HashMap<u32, std::collections::HashSet<u64>>> { static O: OnceLock<Mutex<std::collections::HashMap<u32, std::collections::HashSet<u64>>>> = OnceLock::new(); O.get_or_init(Default::default) }
    /// A native child `child` of ours (not KiCad's) made in top-level `top`: the top-level's proxy found and watched, as for a pane.
    /// It counts as on screen once `note_pane_on_screen(top, child, true)` says so.
    pub fn adopt_child(top: u64, child: u64) {
        others().lock().unwrap().entry(top as u32).or_default().insert(child);
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap(); focus_proxy(c, top as u32);
    }
    /// That child gone: off screen, and the proxy dropped when nothing else of ours is in the top-level.
    pub fn release_child(top: u64, child: u64) {
        note_pane_on_screen(top, child, false);
        let top = top as u32;
        let empty = { let mut o = others().lock().unwrap(); if let Some(s) = o.get_mut(&top) { s.remove(&child); if s.is_empty() { o.remove(&top); } } !o.contains_key(&top) };
        if !empty { return }
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        let parent_of = |w: u32| c.query_tree(w).ok().and_then(|q| q.reply().ok()).map(|t| t.parent);
        let ours = containers().lock().unwrap().iter().copied().collect::<Vec<_>>();
        // The watcher can keep its FocusChange selection until X destroys the top-level. Without a proxy it ignores those events.
        if !ours.into_iter().any(|o| parent_of(o) == Some(top)) { proxies().lock().unwrap().remove(&top); }
    }
    /// Return the keyboard only from this Browser container. Serialize the ownership check
    /// and the focus change on the X server so a click in another window cannot intervene.
    #[cfg(feature = "cef")]
    pub fn focus_home(top: u64, container: u64) {
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        let w = home_of(top as u32);
        with_server_grab(c, || {
            if focus_in(c, container as u32) {
                let _ = c.set_input_focus(InputFocus::PARENT, w, x11rb::CURRENT_TIME);
            }
        });
    }
    /// The redirect, at most REDIRECTS_PER within REDIRECT_SPAN: a window manager that puts the focus back on the top-level
    /// each time it moves (none seen; the review's guard) gets the proxy a few times, then the top-level is left focused for REDIRECT_REST,
    /// said once, instead of the two of them trading the focus as fast as the X server allows
    const REDIRECTS_PER: u32 = 4;
    const REDIRECT_SPAN: std::time::Duration = std::time::Duration::from_millis(100);
    const REDIRECT_REST: std::time::Duration = std::time::Duration::from_secs(1);
    static CAP: Mutex<super::RedirectCap> = Mutex::new(super::RedirectCap::new(REDIRECTS_PER, REDIRECT_SPAN, REDIRECT_REST));
    fn redirect_allowed() -> bool {
        let (ok, tripped) = CAP.lock().unwrap_or_else(|e| e.into_inner()).allow(std::time::Instant::now());
        if tripped {
            // The cap can also trip on the UI thread as a native child comes on screen.
            // Interrupt the watcher's indefinite wait so it schedules the recovery.
            if let Some(Some(watcher)) = WATCHER.get() { let _ = watcher.wake.send(&[0]); }
            eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_focus_proxy_rest": {"redirects": REDIRECTS_PER, "within_ms": REDIRECT_SPAN.as_millis() as u64, "rest_ms": REDIRECT_REST.as_millis() as u64}})); }
        ok
    }
    static SCREENS: std::sync::LazyLock<Mutex<super::PaneScreens>> = std::sync::LazyLock::new(Default::default);
    fn pane_on_screen(top: u32) -> bool { SCREENS.lock().unwrap_or_else(|e| e.into_inner()).on(top as u64) }
    /// Whether a pane's frame (`child`: its container) is on screen in top-level `top` (in the page, placed), from the pane's placement,
    /// tick, rehome, detach() and Drop. Coming on screen with the focus on the top-level itself and Backplane holding the keys, the focus moves to the proxy (the redirect resumes)
    pub fn note_pane_on_screen(top: u64, child: u64, on: bool) {
        if top == 0 { return }
        let came = SCREENS.lock().unwrap_or_else(|e| e.into_inner()).set(top, child, on);
        if !came { return }
        // Check actual X focus. A pane's last tick may report keys after it closes,
        // and a pane in another window says nothing about this top-level.
        if let Some(g) = conn() { redirect_focus(g.as_ref().unwrap(), Some(top as u32)); }
    }
    /// The window the keyboard goes to when it is Backplane's in top-level `w`: its focus proxy while a pane's frame is on screen there,
    /// else `w` itself
    fn home_of(w: u32) -> u32 { if !pane_on_screen(w) { return w } proxies().lock().unwrap().get(&w).copied().unwrap_or(w) }
    /// Every child of `old` (stock KiCad's frames, or the fork's holder) moved into `new`, unmapped where it was not shown: a pane moved to
    /// another window (popped out, or back in) takes KiCad with it, its state untouched.
    pub fn move_frames(old: u64, new: u64) {
        let (old, new) = (old as u32, new as u32);
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        let kids = c.query_tree(old).ok().and_then(|r| r.reply().ok()).map(|t| t.children).unwrap_or_default();
        for k in kids { let _ = c.reparent_window(k, new, 0, 0); }
        let _ = c.flush();
    }
    /// KiCad's frames that are out of its holder, each in the container of a window of its own (kicad_pane.rs `part`), and the holder it
    /// goes back into.
    static PARTS: Mutex<Vec<(u32, u32, u32)>> = Mutex::new(Vec::new());
    fn parent_of(c: &RustConnection, w: u32) -> Option<u32> { c.query_tree(w).ok().and_then(|q| q.reply().ok()).map(|t| t.parent) }
    /// KiCad's `frame` moved out of its `holder` into `container`, unmapped (`place` maps it). It is in our save-set meanwhile, as the
    /// holder is: a client that dies leaves it on the root and KiCad with it. True when it had to be moved.
    pub fn take_frame(frame: u64, holder: u64, container: u64) -> bool {
        let (f, h, to) = (frame as u32, holder as u32, container as u32);
        {
            let Some(g) = conn() else { return false }; let c = g.as_ref().unwrap();
            if parent_of(c, f).is_none_or(|p| p == to) { return false }
            let _ = c.unmap_window(f); let _ = c.reparent_window(f, to, 0, 0); let _ = c.flush();
        }
        save_set(f, true);
        let mut parts = PARTS.lock().unwrap(); parts.retain(|p| p.0 != f); parts.push((f, to, h));
        true
    }
    /// KiCad's `frame` back in its `holder`, unmapped, when it is anywhere else.
    pub fn give_frame(frame: u64, holder: u64) -> bool {
        let (f, h) = (frame as u32, holder as u32);
        PARTS.lock().unwrap().retain(|p| p.0 != f);
        if h == 0 { return false }
        {
            let Some(g) = conn() else { return false }; let c = g.as_ref().unwrap();
            if parent_of(c, f).is_none_or(|p| p == h) || parent_of(c, h).is_none() { return false }
            let _ = c.unmap_window(f); let _ = c.reparent_window(f, h, 0, 0); let _ = c.flush();
        }
        save_set(f, false);
        true
    }
    /// The container a message about `frame` is for: KiCad sends them all to the one its holder is in.
    fn container_of(frame: u32, sent_to: u32) -> u64 { PARTS.lock().unwrap().iter().find(|p| p.0 == frame).map_or(sent_to, |p| p.1).into() }
    /// The keyboard is in a frame of KiCad's in another window of ours than `container`.
    pub fn focus_in_other_part(container: u64) -> bool {
        let Some(g) = conn() else { return false }; let c = g.as_ref().unwrap();
        let all: Vec<u32> = containers().lock().unwrap().iter().copied().filter(|x| u64::from(*x) != container).collect();
        all.into_iter().any(|x| focus_in(c, x))
    }
    /// Every container this client made for an editor (container / container_for), until it is destroyed: `release_holders(None)` at quit.
    fn containers() -> &'static std::sync::Mutex<std::collections::HashSet<u32>> { static C: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<u32>>> = std::sync::OnceLock::new(); C.get_or_init(Default::default) }
    /// KiCad's holder (every child) out of `container` (None: every container of this client) before anything can destroy it: unmapped,
    /// moved to the root, and done in the X server (a round trip) when this returns. A container destroyed with the holder inside took
    /// KiCad's own windows with it, and GDK's next request on one got BadWindow: KiCad _exit(1) (bp.13), SIGSEGV (bp.12.4) (the fork embed
    /// thread under gdb, Nov 16). The fork sees the reparent to the root, parks its frames and says ET_DETACHED: no round trip to KiCad
    /// (a hung KiCad is covered too). Nothing of KiCad's is destroyed or closed: only its parent changes.
    pub fn release_holders(container: Option<u64>) {
        // a frame in a window of its own goes with its holder
        let parts: Vec<_> = PARTS.lock().unwrap().iter().copied().filter(|p| container.is_none_or(|x| u64::from(p.1) == x)).collect();
        for (f, _, h) in parts { give_frame(f.into(), h.into()); }
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        let Some(r) = root(c) else { return };
        let list: Vec<u32> = match container { Some(x) => vec![x as u32], None => containers().lock().unwrap().iter().copied().collect() };
        let kids = |w: u32| c.query_tree(w).ok().and_then(|q| q.reply().ok()).map(|t| t.children).unwrap_or_default();
        for w in &list { for k in kids(*w) { let _ = c.unmap_window(k); let _ = c.reparent_window(k, r, -10000, -10000); } }
        // a reply after the requests above comes after they are done
        let _ = c.get_input_focus().ok().and_then(|q| q.reply().ok());
        for w in &list {
            let left = kids(*w);
            debug_assert!(left.is_empty(), "container {w} still holds {left:?}"); // i18n-ok: a debug assertion, never drawn
            if !left.is_empty() { eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_holder_left_in": w, "children": left})); }
        }
    }
    /// The one way a container goes: never with KiCad's holder in it (release_holders first).
    pub fn destroy(container: u64) {
        release_holders(Some(container));
        let container = container as u32;
        containers().lock().unwrap().remove(&container);
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        // the last container in its top-level gone: no pane there any more, so no proxy kept for it (the focus is left where it is: on the
        // proxy, GPUI reads its keys as before; a later focus on the top-level stays there, as in a window that never had a pane)
        let parent_of = |w: u32| c.query_tree(w).ok().and_then(|q| q.reply().ok()).map(|t| t.parent);
        if let Some(top) = parent_of(container) {
            let others = containers().lock().unwrap().iter().copied().collect::<Vec<_>>();
            let browser = self::others().lock().unwrap().contains_key(&top);
            if !browser && !others.into_iter().any(|o| parent_of(o) == Some(top)) { proxies().lock().unwrap().remove(&top); }
        }
        let _ = c.allow_events(Allow::REPLAY_POINTER, x11rb::CURRENT_TIME);
        let _ = c.ungrab_button(ButtonIndex::ANY, container, ModMask::ANY);
        let _ = c.destroy_window(container); let _ = c.flush();
    }

    /// Subscribe on a separate connection owned by this pane. No extra thread, no
    /// desktop events left on the shared focus connection after the pane closes.
    /// Drain before discovery so a window arriving during a scan invalidates it.
    #[derive(Default)]
    pub struct DesktopWatch {
        observer: Option<RustConnection>,
        pane: (u32, u64, u64),
        last_scan: Option<Instant>,
    }

    fn scan_due(age: std::time::Duration, dragging: bool) -> bool {
        // Don't walk the desktop on a timer in the middle of a short drag.
        // Root events still win immediately. Bound the delay on a stuck button.
        age.as_secs() >= if dragging { 4 } else { 1 }
    }

    impl DesktopWatch {
        fn subscribe(container: Window) -> Option<RustConnection> {
            let (c, n) = RustConnection::connect(None).ok()?;
            let root = c.setup().roots.get(n)?.root;
            for w in [root, container] {
                c.change_window_attributes(w, &ChangeWindowAttributesAux::new()
                    .event_mask(EventMask::SUBSTRUCTURE_NOTIFY)).ok()?.check().ok()?;
            }
            Some(c)
        }

        /// First flag requests desktop discovery, second refreshes the pane's
        /// frame list. Child changes never need a desktop search by themselves.
        pub fn poll(&mut self, pid: u32, container: u64, top: u64, attached: bool, dragging: bool) -> (bool, bool) {
            use x11rb::protocol::Event;
            let now = Instant::now();
            if self.observer.is_none() || self.pane != (pid, container, top) {
                self.observer = Self::subscribe(container as Window);
                self.pane = (pid, container, top);
                self.last_scan = None;
            }
            let Some(observer) = &self.observer else { return (true, true) };
            let mut scan = !attached || self.last_scan.is_none_or(|at| scan_due(now.duration_since(at), dragging));
            let mut refresh = false;
            loop {
                let parent = match observer.poll_for_event() {
                    Ok(Some(Event::CreateNotify(e))) => e.parent,
                    Ok(Some(Event::MapNotify(e))) => e.event,
                    Ok(Some(Event::ReparentNotify(e))) => e.event,
                    Ok(Some(Event::UnmapNotify(e))) => e.event,
                    Ok(Some(Event::DestroyNotify(e))) => e.event,
                    Ok(Some(_)) => continue, // geometry is checked separately
                    Ok(None) => break,
                    Err(_) => { self.observer = None; return (true, true) }
                };
                if parent == container as Window { refresh = true } else { scan = true }
            }
            if scan { self.last_scan = Some(now); }
            (scan, refresh || scan)
        }
    }

    #[test]
    fn desktop_reconciliation_yields_to_drag_but_has_a_deadline() {
        use std::time::Duration;
        assert!(!scan_due(Duration::from_millis(999), false));
        assert!(scan_due(Duration::from_secs(1), false));
        assert!(!scan_due(Duration::from_secs(2), true));
        assert!(scan_due(Duration::from_secs(4), true));
    }

    /// Ask for the PID of the whole level together. Only the matching
    /// program's windows need synchronous attributes, hints and geometry.
    fn adoption_candidates(c: &RustConnection, root: Window, pid: u32) -> (Vec<Window>, Vec<Window>) {
        let mut visible = Vec::new();
        let mut parked = Vec::new();
        for w in windows_of(c, root, 0, 1, pid, atom(c, "_NET_WM_PID")) {
            let Some(at) = c.get_window_attributes(w).ok().and_then(|r| r.reply().ok()) else { continue };
            if at.override_redirect { continue }
            let list = match at.map_state {
                MapState::VIEWABLE => &mut visible,
                // Only directly on the root, left by destroy or the XFixes save-set.
                MapState::UNMAPPED if c.query_tree(w).ok().and_then(|r| r.reply().ok()).is_some_and(|t| t.parent == root) => &mut parked,
                _ => continue,
            };
            if !prop32(c, w, u32::from(AtomEnum::WM_TRANSIENT_FOR), AtomEnum::WINDOW).is_empty() { continue }
            let Some(geo) = c.get_geometry(w).ok().and_then(|r| r.reply().ok()) else { continue };
            if geo.width >= 100 && geo.height >= 100 { list.push(w); }
        }
        (visible, parked)
    }

    /// Stock KiCad, in two steps a tick apart: every new top-level frame of `pid` is first withdrawn from the window manager (unmapped, and a
    /// synthetic UnmapNotify to the root as ICCCM 4.1.4 asks, so a tiling one gives its space back); once the window manager has let go of it
    /// (at least 150 ms later: it puts an unmanaged window back on the root, so reparenting at once lost the race to i3), it is reparented,
    /// unmapped, into `container` with its minimum size cleared. Answers the windows reparented now.
    pub fn adopt(pid: u32, container: u64, toplevel: u64) -> Vec<u64> {
        use x11rb::protocol::xfixes::{self, ConnectionExt as _};
        let (container, toplevel) = (container as u32, toplevel as u32);
        static WITHDRAWN: Mutex<Vec<(u32, u32, Instant)>> = Mutex::new(Vec::new());
        let Some(g) = conn() else { return vec![] }; let c = g.as_ref().unwrap();
        let Some(root) = root(c) else { return vec![] };
        dialogs_over(c, pid, container, toplevel);
        let (found, parked) = adoption_candidates(c, root, pid);
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() && !found.is_empty() { eprintln!("GPUI_LOG {{\"kicad_adopt\":{{\"pid\":{pid},\"found\":{found:?}}}}}"); }
        let mut wd = WITHDRAWN.lock().unwrap();
        for w in found {
            if wd.iter().any(|(x, owner, _)| *x == w && *owner == pid) { continue }
            let _ = c.unmap_window(w);
            let ev = UnmapNotifyEvent { response_type: UNMAP_NOTIFY_EVENT, sequence: 0, event: root, window: w, from_configure: false };
            let _ = c.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ev);
            wd.push((w, pid, Instant::now()));
        }
        let mut took = Vec::new();
        let _ = c.xfixes_query_version(5, 0).ok().and_then(|r| r.reply().ok());
        for w in parked {
            if wd.iter().any(|(x, owner, _)| *x == w && *owner == pid) { continue }
            let _ = c.change_property32(PropMode::REPLACE, w, AtomEnum::WM_NORMAL_HINTS, AtomEnum::WM_SIZE_HINTS, &[0u32; 18]);
            let _ = c.reparent_window(w, container, 0, 0);
            let _ = c.xfixes_change_save_set(xfixes::SaveSetMode::INSERT, xfixes::SaveSetTarget::ROOT, xfixes::SaveSetMapping::UNMAP, w);
            let _ = c.change_window_attributes(w, &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY));
            took.push(w as u64);
        }
        wd.retain_mut(|(w, owner, at)| {
            // Another pane can tick between withdrawal and reparenting.
            // Never move its frame here, even when both timers have expired.
            if *owner != pid { return at.elapsed().as_secs() < 30 }
            if at.elapsed() < std::time::Duration::from_millis(150) { return true }
            let Some(t) = c.query_tree(*w).ok().and_then(|r| r.reply().ok()) else { return false }; // gone
            if t.parent == container { return false }
            if !is_of(c, *w, atom(c, "_NET_WM_PID"), pid) { return false }
            let viewable = c.get_window_attributes(*w).ok().and_then(|r| r.reply().ok()).map_or(false, |a| a.map_state == MapState::VIEWABLE);
            if viewable { // KiCad showed it again (it raises frames while opening a project): withdrawn again, and another wait
                let _ = c.unmap_window(*w);
                let ev = UnmapNotifyEvent { response_type: UNMAP_NOTIFY_EVENT, sequence: 0, event: root, window: *w, from_configure: false };
                let _ = c.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ev);
                *at = std::time::Instant::now(); return true
            }
            let _ = c.change_property32(PropMode::REPLACE, *w, AtomEnum::WM_NORMAL_HINTS, AtomEnum::WM_SIZE_HINTS, &[0u32; 18]);
            let _ = c.reparent_window(*w, container, 0, 0);
            let _ = c.xfixes_change_save_set(xfixes::SaveSetMode::INSERT, xfixes::SaveSetTarget::ROOT, xfixes::SaveSetMapping::UNMAP, *w);
            let _ = c.change_window_attributes(*w, &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY));
            took.push(*w as u64); false
        });
        let _ = c.flush();
        took
    }
    pub fn adopt_window(pid: u32, container: u64, toplevel: u64) -> Vec<u64> { adopt(pid, container, toplevel) }

    /// The windows of `pid` on the desktop: the root's children but `skip`, and `deep` levels below each. The pane looks
    /// 25 times a second, so the questions of a level go out together and are waited for once, not once a window (60 framed windows: 477 waits a look).
    fn windows_of(c: &RustConnection, root: Window, skip: Window, deep: usize, pid: u32, pid_atom: u32) -> Vec<Window> {
        let kids = |ws: &[Window]| -> Vec<Vec<Window>> {
            let asked: Vec<_> = ws.iter().map(|w| c.query_tree(*w).ok()).collect();
            asked.into_iter().map(|r| r.and_then(|r| r.reply().ok()).map(|t| t.children).unwrap_or_default()).collect()
        };
        let ws = super::below(root, skip, deep, &kids);
        let asked: Vec<_> = ws.iter().map(|w| c.get_property(false, *w, pid_atom, AtomEnum::CARDINAL, 0, 64).ok()).collect();
        let said: Vec<Option<u32>> = asked.into_iter().map(|r| r.and_then(|r| r.reply().ok()).and_then(|r| r.value32().and_then(|mut v| v.next()))).collect();
        let inside = sandboxed(pid);
        ws.into_iter().zip(said).filter_map(|(w, said)| owns(c, w, said, pid, inside).then_some(w)).collect()
    }
    /// Whether a window whose _NET_WM_PID is `said` is the program `pid`'s. One in a Flatpak sandbox writes its number in there (2, as
    /// every other such program does), so the X server is asked which process the window's connection is from.
    fn owns(c: &RustConnection, w: Window, said: Option<u32>, pid: u32, inside: Option<super::sandbox::Inside>) -> bool {
        use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
        if said == Some(pid) { return true }
        let Some(i) = inside.filter(|i| said == Some(i.there)) else { return false };
        c.res_query_client_ids(&[ClientIdSpec { client: w, mask: ClientIdMask::LOCAL_CLIENT_PID }]).ok().and_then(|r| r.reply().ok())
            .is_some_and(|r| r.ids.iter().any(|x| x.value.first() == Some(&i.here)))
    }
    fn sandboxed(pid: u32) -> Option<super::sandbox::Inside> { super::sandbox::inside(pid) }
    /// [`owns`] for one window, its property read.
    fn is_of(c: &RustConnection, w: Window, pid_atom: u32, pid: u32) -> bool {
        owns(c, w, prop32(c, w, pid_atom, AtomEnum::CARDINAL).first().copied(), pid, sandboxed(pid))
    }

    /// The program's dialogs (top-levels transient for one of its frames, which the window manager no longer knows) made transient for the
    /// client's top-level instead, so they stay above Backplane and are centred on it.
    fn dialogs_over(c: &RustConnection, pid: u32, container: u32, toplevel: u32) {
        let Some(root) = root(c) else { return };
        let pid_atom = atom(c, "_NET_WM_PID");
        let ours = frame_windows(c, container);
        for w in windows_of(c, root, toplevel, 2, pid, pid_atom) {
            let t = prop32(c, w, u32::from(AtomEnum::WM_TRANSIENT_FOR), AtomEnum::WINDOW);
            if t.first().map_or(false, |f| ours.contains(f)) {
                let _ = c.change_property32(PropMode::REPLACE, w, AtomEnum::WM_TRANSIENT_FOR, AtomEnum::WINDOW, &[toplevel]);
            }
        }
    }
    pub fn dialogs(pid: u32, container: u64, toplevel: u64) {
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        dialogs_over(c, pid, container as u32, toplevel as u32);
        let _ = c.flush();
    }
    /// The program's dialogs that came up since the last call (KiCad's load-time notices, its questions), each moved once to the middle of
    /// `over` (the pane, in root coordinates), so what KiCad asks shows where its editor is, not in the middle of the screen. Answers the
    /// titles of the program's dialogs on screen now: a modal one stops KiCad's API (no events, no pings), so this is how Backplane knows.
    pub fn centre_dialogs(pid: u32, over: R) -> Vec<String> {
        static DONE: Mutex<Vec<u32>> = Mutex::new(Vec::new());
        let mut open = Vec::new(); let mut seen_now = Vec::new();
        let Some(g) = conn() else { return open }; let c = g.as_ref().unwrap();
        let Some(root) = root(c) else { return open };
        let pid_atom = atom(c, "_NET_WM_PID"); // i18n-ok: X11 atom name
        let mut done = DONE.lock().unwrap();
        let mut moved = false;
        for w in windows_of(c, root, 0, 1, pid, pid_atom) {
            if prop32(c, w, u32::from(AtomEnum::WM_TRANSIENT_FOR), AtomEnum::WINDOW).is_empty() { continue }
            let Some(at) = c.get_window_attributes(w).ok().and_then(|r| r.reply().ok()) else { continue };
            if at.override_redirect || at.map_state != MapState::VIEWABLE { continue }
            open.push(title(c, w)); seen_now.push(w);
            if done.contains(&w) || over.w <= 0 { continue }
            let Some(geo) = c.get_geometry(w).ok().and_then(|r| r.reply().ok()) else { continue };
            let (x, y) = (over.x + (over.w - geo.width as i32) / 2, over.y + (over.h - geo.height as i32) / 2);
            let _ = c.configure_window(w, &ConfigureWindowAux::new().x(x.max(0)).y(y.max(0)));
            done.push(w); moved = true;
        }
        if done.len() > 256 { done.drain(..128); }
        if moved { let _ = c.flush(); }
        // the dialogs that became viewable since the last call (a dialog shown again counts again): take_new_dialogs
        let mut on = DIALOGS_ON.lock().unwrap();
        NEW_DIALOGS.lock().unwrap().extend(seen_now.iter().filter(|w| !on.contains(w)).map(|w| *w as u64));
        *on = seen_now;
        open
    }
    /// The program's dialogs on screen now (viewable top-levels of `pid` with WM_TRANSIENT_FOR), in stacking order, the top last.
    pub fn open_dialogs(pid: u32) -> Vec<u64> {
        let mut out = Vec::new();
        if pid == 0 { return out }
        let Some(g) = conn() else { return out }; let c = g.as_ref().unwrap();
        let Some(root) = root(c) else { return out };
        let pid_atom = atom(c, "_NET_WM_PID"); // i18n-ok: X11 atom name
        for w in windows_of(c, root, 0, 1, pid, pid_atom) {
            if prop32(c, w, u32::from(AtomEnum::WM_TRANSIENT_FOR), AtomEnum::WINDOW).is_empty() { continue }
            let Some(at) = c.get_window_attributes(w).ok().and_then(|r| r.reply().ok()) else { continue };
            if !at.override_redirect && at.map_state == MapState::VIEWABLE { out.push(w as u64); }
        }
        out
    }
    static DIALOGS_ON: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    static NEW_DIALOGS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    /// The program's dialogs that came up since the last take, in the order seen (centre_dialogs finds them).
    pub fn take_new_dialogs() -> Vec<u64> { std::mem::take(&mut *NEW_DIALOGS.lock().unwrap()) }
    /// A KiCad dialog given the keyboard as a window the person brought up: the window manager asked to activate it (_NET_ACTIVE_WINDOW,
    /// source 2, so a manager's focus-stealing rules let it through: i3 and mutter honour it) and X's focus set on it once it is viewable.
    /// A dialog that maps while the keyboard is in KiCad was, at times, never given it (the journey order of real_use's focus journey, 2 of
    /// 5 runs on i3: X focus stayed on the frame behind it and Escape reached the editor).
    #[track_caller]
    pub fn activate(w: u64) {
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {{\"kicad_activate\":{w},\"at\":\"{}\"}}", std::panic::Location::caller()); }
        let w = w as u32;
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        let Some(root) = root(c) else { return };
        let active = atom(c, "_NET_ACTIVE_WINDOW"); // i18n-ok: X11 atom name
        // the X server's time now, not CurrentTime: a window manager that weighs activations by their time (mutter's focus-stealing
        // prevention) must see this as the newest thing the person did; CurrentTime only where the time cannot be had
        let t = server_time().unwrap_or(x11rb::CURRENT_TIME);
        let ev = ClientMessageEvent::new(32, w, active, [2u32, t, 0, 0, 0]);
        let _ = c.send_event(false, root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, ev);
        let viewable = c.get_window_attributes(w).ok().and_then(|r| r.reply().ok()).map_or(false, |a| a.map_state == MapState::VIEWABLE);
        if viewable { let _ = c.set_input_focus(InputFocus::PARENT, w, t); }
        let _ = c.flush();
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {{\"kicad_activate_time\":{t}}}"); }
    }
    /// The X server's time now (ICCCM: a zero-length property appended to a window of ours, and the PropertyNotify it causes), on a connection
    /// of its own so the client's event reader never takes the event; None when it does not come within 200 ms.
    pub fn server_time() -> Option<u32> {
        let (c, n) = RustConnection::connect(None).ok()?;
        let root = c.setup().roots.get(n)?.root;
        let w = c.generate_id().ok()?;
        c.create_window(0, w, root, -10, -10, 1, 1, 0, WindowClass::INPUT_ONLY, x11rb::COPY_FROM_PARENT, &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE)).ok()?;
        let a = c.intern_atom(false, b"_BACKPLANE_TIME").ok()?.reply().ok()?.atom; // i18n-ok: X11 atom name
        c.change_property8(PropMode::APPEND, w, a, AtomEnum::STRING, &[]).ok()?;
        c.flush().ok()?;
        let until = std::time::Instant::now() + std::time::Duration::from_millis(200);
        let mut got = None;
        while got.is_none() && std::time::Instant::now() < until {
            match c.poll_for_event() {
                Ok(Some(x11rb::protocol::Event::PropertyNotify(e))) if e.window == w => got = Some(e.time),
                Ok(Some(_)) => {}
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(1)),
                Err(_) => break,
            }
        }
        let _ = c.destroy_window(w); let _ = c.flush();
        got
    }

    /// The frames in the container: its children, or (the fork) the children of KiCad's holder window, an override-redirect child of the container.
    fn frame_windows(c: &RustConnection, container: u32) -> Vec<Window> {
        let kids = |w: Window| c.query_tree(w).ok().and_then(|r| r.reply().ok()).map(|t| t.children).unwrap_or_default();
        let mut out = Vec::new();
        for k in kids(container) {
            let holder = c.get_window_attributes(k).ok().and_then(|r| r.reply().ok()).map_or(false, |a| a.override_redirect);
            if holder { out.extend(kids(k)); } else { out.push(k); }
        }
        out
    }
    /// The fork's holder in our save-set: if the client dies, the X server moves it to the root instead of destroying KiCad's windows with ours.
    /// XFixes' form (to the root, unmapped): with a reparenting window manager the core save-set would put the holder in the manager's frame,
    /// which it then destroys, and KiCad with it (bp.8, BACKPLANE_EMBED.md).
    pub fn keep(holder: u64) { save_set(holder as u32, true) }
    fn save_set(w: u32, on: bool) {
        use x11rb::protocol::xfixes::{self, ConnectionExt as _};
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        let _ = c.xfixes_query_version(5, 0).ok().and_then(|r| r.reply().ok());
        let _ = c.xfixes_change_save_set(if on { xfixes::SaveSetMode::INSERT } else { xfixes::SaveSetMode::DELETE }, xfixes::SaveSetTarget::ROOT, xfixes::SaveSetMapping::UNMAP, w);
        let _ = c.flush();
    }

    /// The container's children now (adopted, or made there by the fork), with their titles and kinds.
    pub fn frames(container: u64) -> Vec<Frame> {
        let Some(g) = conn() else { return vec![] }; let c = g.as_ref().unwrap();
        frame_windows(c, container as u32).into_iter().map(|w| { let t = title(c, w); Frame { window: w as u64, kind: super::kind_of_title(&t), title: t } }).collect()
    }

    /// The container over the pane at `r` with `show` (one of its children) filling it, or the container unmapped (`r` None).
    /// In stock mode (`managed` None), `place` maps `show` and unmaps siblings; in fork mode (`managed` Some), GTK3 owns frame map state via
    /// `ShowFrame`/`HideFrame` (calling external `XMapWindow` before `GTKShowFromOnIdle` trips `gtk_window_map_event` -> `gdk_window_hide`),
    /// so `place` only configures `show` and sends a synthetic `ConfigureNotify` to update root coords and wake `bp.8`'s GDK event loop.
    /// bp.9's local map: `place` where the client maps `show` and unmaps the other frames in `mine` (shown by KiCad once); a frame KiCad has
    /// never shown is left to it (its first show goes through KiCad, for GTK).
    pub fn place_local(container: u64, r: Option<R>, show: Option<u64>, mine: &[u64], last_root: &mut (i32, i32)) {
        place(container, r, show, Some(mine), last_root);
        if r.is_none() { return }
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        // no frame of background between two editors: the one coming has no X background (it and its canvases), goes on top and is mapped
        // before the others are unmapped, so the old editor's pixels stay on screen until the new one has drawn over them
        if let Some(k) = show.filter(|k| mine.contains(k)) {
            keep_pixels(c, k as u32, 3);
            let _ = c.configure_window(k as u32, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
            let _ = c.map_window(k as u32);
        }
        for k in mine { if Some(*k) != show { let _ = c.unmap_window(*k as u32); } }
        let _ = c.flush();
    }
    /// What each KiCad frame was last told of its place on screen (its root position and size, by synthetic ConfigureNotify): a
    /// reparented wx frame does not learn its root position by itself, and wxGTK places its popups, context menus, tooltips and combo
    /// drop-downs from it. A frame is told again whenever that differs from what it was told: the first time it is shown (a new frame,
    /// one adopted, one of a KiCad started again: `told_reset`), when the pane or Backplane's window moved (`sync_root`, and `place`),
    /// when it is resized, and when it is shown again after the root position changed while another frame was on show (`show_local`).
    /// The same place again is not told (rail-round4: one ConfigureNotify per placement, three per Board<->Schematic switch).
    static TOLD: std::sync::Mutex<Option<std::collections::HashMap<u32, (i32, i32, u32, u32)>>> = std::sync::Mutex::new(None);
    /// Tell frame `k` it is at `at` (root x, y, width, height) unless that is what it was last told; true when it was told (flushed).
    fn tell(c: &RustConnection, k: Window, at: (i32, i32, u32, u32), why: &str) -> bool {
        { let mut t = TOLD.lock().unwrap(); let m = t.get_or_insert_with(Default::default);
          if m.get(&k) == Some(&at) { return false }
          if m.len() > 256 { m.clear(); }
          m.insert(k, at); }
        // BACKPLANE_KICAD_DEBUG: each synthetic ConfigureNotify sent, with why: placed (a placement whose place differs from the told
        // one: new, moved, resized), moved / resized (sync_root), shown (a frame shown again at a place it was not told)
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
            eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_place_notify": [at.0, at.1, at.2, at.3], "frame": k, "why": why, "at_ms": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)}));
        }
        let ev = ConfigureNotifyEvent { response_type: CONFIGURE_NOTIFY_EVENT, sequence: 0, event: k, window: k, above_sibling: x11rb::NONE,
            x: at.0 as i16, y: at.1 as i16, width: at.2 as u16, height: at.3 as u16, border_width: 0, override_redirect: false };
        let _ = c.send_event(false, k, EventMask::STRUCTURE_NOTIFY, ev);
        let _ = c.flush();
        true
    }
    /// Another KiCad (a restart): every frame is told its place again.
    pub fn told_reset() { *TOLD.lock().unwrap() = None; }
    /// A re-place at the rect the container already has (a tab switch, the frames poll, the hub's echo of it): `show` mapped and raised
    /// over the others (unmapped), as place_local does, with no configure; told its place only if it was not told this one. False when
    /// there was nothing to do: `show` already viewable and every other frame of ours unmapped (the frames poll's and the hub's re-place
    /// after a switch): then no request but those reads goes out.
    pub fn show_local(container: u64, show: Option<u64>, mine: &[u64]) -> bool {
        let Some(g) = conn() else { return false }; let c = g.as_ref().unwrap();
        let state = |w: u64| c.get_window_attributes(w as u32).ok().and_then(|q| q.reply().ok()).map(|a| a.map_state);
        let size = c.get_geometry(container as u32).ok().and_then(|q| q.reply().ok()).map(|g| (g.width as u32, g.height as u32));
        if let Some(k) = show.filter(|k| mine.contains(k)) {
            if state(k) == Some(MapState::VIEWABLE) && mine.iter().filter(|o| **o != k).all(|o| state(*o) == Some(MapState::UNMAPPED)) {
                // nothing to map; still told its place if it differs from the one it was told (KiCad mapped this frame itself after
                // the window moved while another was on show: its popups would open at the old place). TOLD dedupes: usually nothing
                if let (Some(root), Some((w, h))) = (root(c), size) {
                    if let Some(t) = c.translate_coordinates(container as u32, root, 0, 0).ok().and_then(|q| q.reply().ok()) { tell(c, k as u32, super::fitted_at(k, (t.dst_x as i32, t.dst_y as i32), (w, h)), "shown"); }
                }
                return false
            }
        }
        if let Some(k) = show.filter(|k| mine.contains(k)) {
            // a frame never shown at this size (one shown here for the first time) is sized to the container; one already so is not touched
            if let (Some((w, h)), Some(fg)) = (size, c.get_geometry(k as u32).ok().and_then(|q| q.reply().ok())) {
                let (fx, fy, fw, fh) = super::fitted_at(k, (0, 0), (w, h));
                if (fg.x as i32, fg.y as i32, fg.width as u32, fg.height as u32) != (fx, fy, fw, fh) {
                    let _ = c.configure_window(k as u32, &ConfigureWindowAux::new().x(fx).y(fy).width(fw).height(fh).border_width(0));
                }
            }
            keep_pixels(c, k as u32, 3);
            let _ = c.configure_window(k as u32, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
            let _ = c.map_window(k as u32);
        }
        for k in mine { if Some(*k) != show { let _ = c.unmap_window(*k as u32); } }
        let _ = c.flush();
        let (Some(k), Some(root), Some((w, h))) = (show, root(c), size) else { return true };
        let Some(t) = c.translate_coordinates(container as u32, root, 0, 0).ok().and_then(|q| q.reply().ok()) else { return true };
        tell(c, k as u32, super::fitted_at(k, (t.dst_x as i32, t.dst_y as i32), (w, h)), "shown");
        true
    }
    /// `w` and its windows `depth` levels down keep what is on screen under them until they draw (no X background is painted on map or
    /// expose): what the person sees between a map and KiCad's first paint is the last good picture, never a flash of background.
    fn keep_pixels(c: &RustConnection, w: Window, depth: u32) {
        let _ = c.change_window_attributes(w, &ChangeWindowAttributesAux::new().background_pixmap(x11rb::NONE));
        if depth == 0 { return }
        for k in c.query_tree(w).ok().and_then(|r| r.reply().ok()).map(|t| t.children).unwrap_or_default() { keep_pixels(c, k, depth - 1); }
    }
    fn place_impl(container: u64, r: Option<R>, show: Option<u64>, managed: Option<&[u64]>, shape_keep: Option<Option<&[R]>>, last_root: &mut (i32, i32)) {
        let container = container as u32;
        let show = show.map(|x| x as u32);
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        let Some(r) = r.and_then(super::sane_rect) else { let _ = c.unmap_window(container); let _ = c.flush(); return };
        let (w, h) = (r.w.max(1) as u32, r.h.max(1) as u32);
        let _ = c.configure_window(container, &ConfigureWindowAux::new().x(r.x).y(r.y).width(w).height(h));
        if let Some(keep) = shape_keep {
            match keep {
                Some(k) => {
                    let rs: Vec<Rectangle> = k.iter().map(|r| Rectangle { x: r.x as i16, y: r.y as i16, width: r.w.max(0) as u16, height: r.h.max(0) as u16 }).collect();
                    let _ = c.shape_rectangles(shape::SO::SET, shape::SK::BOUNDING, ClipOrdering::UNSORTED, container, 0, 0, &rs);
                }
                None => {
                    let _ = c.shape_mask(shape::SO::SET, shape::SK::BOUNDING, container, 0, 0, x11rb::NONE);
                }
            }
        }
        if let Some(t) = c.query_tree(container).ok().and_then(|q| q.reply().ok()) {
            for k in t.children {
                if c.get_window_attributes(k).ok().and_then(|q| q.reply().ok()).map_or(false, |a| a.override_redirect) {
                    let _ = c.configure_window(k, &ConfigureWindowAux::new().x(0).y(0).width(w).height(h).border_width(0));
                    if show.is_some() { let _ = c.map_window(k); }
                }
            }
        }
        for k in frame_windows(c, container) {
            if managed.map_or(false, |m| !m.contains(&(k as u64))) { continue }
            if Some(k) == show {
                let (fx, fy, fw, fh) = super::fitted_at(k as u64, (0, 0), (w, h));
                let _ = c.configure_window(k, &ConfigureWindowAux::new().x(fx).y(fy).width(fw).height(fh).border_width(0));
                if managed.is_none() { let _ = c.map_window(k); }
            } else if managed.is_none() {
                let _ = c.unmap_window(k);
            }
        }
        if show.is_some() { let _ = c.map_window(container); } else { let _ = c.unmap_window(container); }
        if let (Some(k), Some(root)) = (show, root(c)) {
            if let Some(t) = c.translate_coordinates(container, root, 0, 0).ok().and_then(|r| r.reply().ok()) {
                *last_root = (t.dst_x as i32, t.dst_y as i32);
                tell(c, k, super::fitted_at(k as u64, (t.dst_x as i32, t.dst_y as i32), (w, h)), "placed");
            }
        }
        let _ = c.flush();
    }
    pub fn place(container: u64, r: Option<R>, show: Option<u64>, managed: Option<&[u64]>, last_root: &mut (i32, i32)) {
        place_impl(container, r, show, managed, None, last_root);
    }
    /// Configure `container` and apply its XShape `keep` mask in the same X11 request batch before flushing.
    pub fn place_shaped_x11(container: u64, r: Option<R>, show: Option<u64>, managed: Option<&[u64]>, keep: Option<&[R]>, last_root: &mut (i32, i32)) {
        place_impl(container, r, show, managed, Some(keep), last_root);
    }

    /// Set `CWBackPixel` on `w` and its immediate child windows (depth 2) so X11 `miWindowExposures`
    /// atomically fills newly exposed resize/reflow strips instead of leaving stale framebuffer pixels.
    pub fn set_bg_pixel_x11(w: u64, rgb: u32) {
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        fn apply(c: &RustConnection, w: Window, rgb: u32, depth: u32) {
            let px = match c.get_geometry(w).ok().and_then(|r| r.reply().ok()).map(|g| g.depth) {
                Some(32) => 0xff00_0000 | (rgb & 0x00ff_ffff),
                _ => rgb & 0x00ff_ffff,
            };
            let _ = c.change_window_attributes(
                w,
                &ChangeWindowAttributesAux::new()
                    .background_pixel(px)
                    .bit_gravity(Gravity::NORTH_WEST),
            );
            if depth == 0 { return }
            for k in c.query_tree(w).ok().and_then(|r| r.reply().ok()).map(|t| t.children).unwrap_or_default() {
                apply(c, k, rgb, depth - 1);
            }
        }
        apply(c, w as u32, rgb, 2);
        let _ = c.flush();
    }

    /// Where KiCad's drawing canvas is inside its frame `k`, as what lies around it (left, top, right, bottom, px), and the frame's size: the
    /// canvas is the largest mapped window of the frame itself (KiCad draws every panel, bar and strip into the frame's own window, only the
    /// OpenGL canvas has one of its own). None while there is none (a frame still loading, a 3D view without its canvas).
    pub fn canvas_insets(k: u64) -> Option<(super::Insets, (i32, i32))> {
        let g = conn()?; let c = g.as_ref()?;
        let f = c.get_geometry(k as u32).ok()?.reply().ok()?;
        let (fw, fh) = (f.width as i32, f.height as i32);
        let best = c.query_tree(k as u32).ok()?.reply().ok()?.children.into_iter()
            .filter(|w| c.get_window_attributes(*w).ok().and_then(|q| q.reply().ok()).is_some_and(|a| a.map_state == MapState::VIEWABLE))
            .filter_map(|w| c.get_geometry(w).ok()?.reply().ok())
            .max_by_key(|g| g.width as u32 * g.height as u32).filter(|g| g.width > 64 && g.height > 64)?;
        let (x, y, w, h) = (best.x as i32, best.y as i32, best.width as i32, best.height as i32);
        Some((super::Insets { l: x, t: y, r: fw - x - w, b: fh - y - h }, (fw, fh)))
    }

    /// Re-check the container's root coordinates and `show`'s geometry (e.g. on a pure WM top-level move, or right after GTK's deferred
    /// `gtk_widget_show` maps `show` at its own default size) and sync `show` to `(0, 0, w, h)` + current root position.
    pub fn sync_root(container: u64, r: R, show: u64, last_root: &mut (i32, i32)) {
        let Some(r) = super::sane_rect(r) else { return };
        let (container, show) = (container as u32, show as u32);
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        let (uw, uh) = (r.w.max(1) as u32, r.h.max(1) as u32);
        let (fx, fy, fw, fh) = super::fitted_at(show as u64, (0, 0), (uw, uh));
        let mut resized = false;
        if c.get_window_attributes(show).ok().and_then(|q| q.reply().ok()).map_or(false, |a| a.map_state == MapState::VIEWABLE) {
            if let Some(geo) = c.get_geometry(show).ok().and_then(|q| q.reply().ok()) {
                if (geo.x as i32, geo.y as i32, geo.width as u32, geo.height as u32) != (fx, fy, fw, fh) {
                    let _ = c.configure_window(show, &ConfigureWindowAux::new().x(fx).y(fy).width(fw).height(fh).border_width(0));
                    resized = true;
                }
            }
        }
        let Some(root) = root(c) else { if resized { let _ = c.flush(); } return };
        let Some(t) = c.translate_coordinates(container, root, 0, 0).ok().and_then(|q| q.reply().ok()) else { if resized { let _ = c.flush(); } return };
        let at = (t.dst_x as i32, t.dst_y as i32);
        if resized || at != *last_root {
            *last_root = at;
            if !tell(c, show, super::fitted_at(show as u64, (t.dst_x as i32, t.dst_y as i32), (uw, uh)), if resized { "resized" } else { "moved" }) && resized { let _ = c.flush(); }
        }
    }

    /// The container's shape: the pane minus `keep`'s complement (the rectangles `cut` left), or whole again (`keep` None).
    pub fn holes(container: u64, keep: Option<&[R]>) {
        let container = container as u32;
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        match keep {
            Some(k) => { let rs: Vec<Rectangle> = k.iter().map(|r| Rectangle { x: r.x as i16, y: r.y as i16, width: r.w.max(0) as u16, height: r.h.max(0) as u16 }).collect();
                         let _ = c.shape_rectangles(shape::SO::SET, shape::SK::BOUNDING, ClipOrdering::UNSORTED, container, 0, 0, &rs); }
            None => { let _ = c.shape_mask(shape::SO::SET, shape::SK::BOUNDING, container, 0, 0, x11rb::NONE); }
        }
        let _ = c.flush();
    }

    /// An explicit hand-back to the client's window (a host chord pressed in the editor): as `focus` here.
    #[track_caller]
    pub fn hand_back(w: u64) { focus(w) }
    /// X11: no activation takes the keys back after a close: hand in at once
    pub fn activated_after_close(_main: u64, _popped: u64) -> bool { true }
    pub fn keep_focus(_top: u64) -> bool { false }
    /// Whether KiCad has the keyboard now (the pane's tick). Its change to Backplane moves a focus left on a top-level to its proxy; the
    /// focus watcher's redirect does not wait for it
    static PANE_KEYS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    pub fn note_pane_keys(kicad: bool) {
        // (called every tick: only a change to Backplane's keyboard looks at the focus)
        let was = PANE_KEYS.swap(kicad, std::sync::atomic::Ordering::SeqCst);
        // a rest of the redirect cap run out with Backplane holding the keyboard: a focus still on a top-level goes to its proxy (else the
        // cap would leave #1505's fault in place until the next focus change)
        if !kicad && !WATCHER_RUNNING.load(Ordering::Acquire)
            && CAP.lock().unwrap_or_else(|e| e.into_inner()).recheck(Instant::now())
        {
            if let Some(g) = conn() { redirect_focus(g.as_ref().unwrap(), None); }
            return;
        }
        // A pane can release the keyboard with focus already on the top-level.
        if kicad || !was { return }
        if let Some(g) = conn() { redirect_focus(g.as_ref().unwrap(), None); }
    }
    /// Windows only (the F3 input shield): Linux has its button grab (grab_click).
    pub fn shield(_container: u64, _on: bool) {}
    pub fn shield_tick(_container: u64, _shown: Option<u64>) {}
    pub fn backplane_press_ms_ago() -> u64 { u64::MAX }
    pub fn keys_really_backplanes(_container: u64) -> bool { true }
    pub fn focus_debug(_container: u64) -> serde_json::Value { serde_json::Value::Null }
    /// Windows only (an invisible KiCad window taking the foreground): never so here.
    pub fn invisible_kicad_foreground(_frame: u64) -> Option<(u64, String)> { None }
    /// Whether `frame` and its container are both visible now (Windows re-posts an opening focus request on that): always so here.
    pub fn frame_visible(_container: u64, _frame: u64) -> bool { true }
    /// The keyboard to `w` (a frame), when it is viewable.
    #[track_caller]
    pub fn focus(w: u64) {
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {{\"kicad_focus\":{w},\"at\":\"{}\"}}", std::panic::Location::caller()); }
        let w = home_of(w as u32);
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        let viewable = c.get_window_attributes(w).ok().and_then(|r| r.reply().ok()).map_or(false, |a| a.map_state == MapState::VIEWABLE);
        if viewable { let _ = c.set_input_focus(InputFocus::PARENT, w, x11rb::CURRENT_TIME); let _ = c.flush(); }
    }
    fn host_has_keys(focus: u32, top: u32, home: u32) -> bool {
        focus > 1 && (focus == top || focus == home)
    }

    /// Repair a click or dialog close that the WM redirected to our top-level
    /// (possibly already redirected again to its proxy). A queued request must
    /// never take the keyboard from another app, dialog or native child.
    pub fn restore_from_host(top: u64, frame: u64) -> bool {
        let Some(g) = conn() else { return false };
        let c = g.as_ref().unwrap();
        let (top, frame) = (top as u32, frame as u32);
        let home = home_of(top);
        let mut sent = false;
        with_server_grab(c, || {
            let Some(focus) = c.get_input_focus().ok().and_then(|q| q.reply().ok()) else { return };
            if host_has_keys(focus.focus, top, home)
                && c.get_window_attributes(frame).ok().and_then(|q| q.reply().ok()).is_some_and(|a| a.map_state == MapState::VIEWABLE)
            {
                sent = c.set_input_focus(InputFocus::PARENT, frame, x11rb::CURRENT_TIME).is_ok();
            }
        });
        sent
    }

    /// Pointer input over the container off (`off`) or back: while Backplane's own window over the editor has the keyboard, X would hand every key
    /// to KiCad when the pointer rests over it (keys go to the window under the pointer when it is inside the focus window), so its input region
    /// is emptied for that while; the editor stays drawn.
    fn input_off_set() -> &'static Mutex<std::collections::HashSet<u64>> {
        static S: OnceLock<Mutex<std::collections::HashSet<u64>>> = OnceLock::new();
        S.get_or_init(Default::default)
    }
    pub fn is_input_off(container: u64) -> bool {
        input_off_set().lock().map_or(false, |s| s.contains(&container))
    }
    pub fn dpi_generation() -> u64 { 0 }
    pub fn window_dpi(_hwnd: u64) -> Option<u32> { None }
    pub fn input_off(container: u64, off: bool) {
        if let Ok(mut s) = input_off_set().lock() {
            if off { s.insert(container); } else { s.remove(&container); }
        }
        let container = container as u32;
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        let _ = if off { c.shape_rectangles(shape::SO::SET, shape::SK::INPUT, ClipOrdering::UNSORTED, container, 0, 0, &[]) } else { c.shape_mask(shape::SO::SET, shape::SK::INPUT, container, 0, 0, x11rb::NONE) };
        let _ = c.flush();
    }
    /// Our connection's socket: readable when an event (a ClientMessage KiCad sends the container) is waiting.
    pub fn conn_fd() -> Option<i32> { use std::os::fd::AsRawFd; let g = conn()?; Some(g.as_ref()?.stream().as_raw_fd()) }
    /// Whether the ';' key is down now (the comment chord held: hold to talk). X11's own state, so a fake release of key repeat reads as held.
    pub fn semicolon_held() -> Option<bool> {
        static KC: OnceLock<u8> = OnceLock::new();
        let g = conn()?; let c = g.as_ref()?;
        let kc = *KC.get_or_init(|| {
            let (min, max) = (c.setup().min_keycode, c.setup().max_keycode);
            c.get_keyboard_mapping(min, max - min + 1).ok().and_then(|r| r.reply().ok()).and_then(|m| {
                let per = m.keysyms_per_keycode.max(1) as usize;
                m.keysyms.chunks(per).position(|k| k.contains(&0x3b)).map(|i| min + i as u8)
            }).unwrap_or(0)
        });
        if kc == 0 { return None }
        let keys = c.query_keymap().ok()?.reply().ok()?.keys;
        Some(keys[kc as usize / 8] & (1 << (kc % 8)) != 0)
    }
    /// Resolve the editor and dialog from the same focus sample. The usual
    /// focused winit frame needs no tree walk. On a foreign focus, pipeline
    /// the ownership and parent queries instead of walking the ancestors twice.
    pub fn pane_focus(container: u64, frame: u64, pid: u32) -> (bool, bool) {
        let Some(g) = conn() else { return (false, false) };
        let c = g.as_ref().unwrap();
        let Some(mut w) = c.get_input_focus().ok().and_then(|r| r.reply().ok()).map(|f| f.focus)
            else { return (false, false) };
        let root = root(c).unwrap_or(0);
        let mut ours = false;
        for _ in 0..32 {
            if w == root || w <= 1 { break }
            if w as u64 == container || w as u64 == frame { return (true, false) }
            let tree = c.query_tree(w).ok();
            if !ours && pid != 0 {
                ours = is_of(c, w, atom(c, "_NET_WM_PID"), pid);
            }
            let Some(parent) = tree.and_then(|r| r.reply().ok()) else { break };
            w = parent.parent;
        }
        (false, ours)
    }

    /// Whether the X keyboard focus is in a top-level window of the program `pid` (a KiCad dialog: its own top-level, outside the pane):
    /// the keyboard is KiCad's there, never taken back to the frame or to Backplane while it is.
    pub fn focus_in_pid(pid: u32) -> bool { focused_pid_window(pid).is_some() }

    /// The actual KiCad window holding focus, so we can distinguish a dialog
    /// closing from the user switching apps while it remains open.
    pub fn focused_pid_window(pid: u32) -> Option<u64> {
        if pid == 0 { return None }
        let g = conn()?;
        let c = g.as_ref()?;
        let mut w = c.get_input_focus().ok()?.reply().ok()?.focus;
        let pid_atom = atom(c, "_NET_WM_PID");
        let root = root(c).unwrap_or(0);
        for _ in 0..32 {
            if w == root || w <= 1 { return None }
            if is_of(c, w, pid_atom, pid) { return Some(w.into()) }
            w = c.query_tree(w).ok()?.reply().ok()?.parent;
        }
        None
    }
    /// Whether the X keyboard focus is in `container` (on one of its frames or their windows): the editor has the keys.
    pub fn has_focus(container: u64) -> bool {
        let Some(g) = conn() else { return false };
        focus_in(g.as_ref().unwrap(), container as u32)
    }
    /// Strict live focus check for placement decisions (same as `has_focus` on X11).
    pub fn has_live_focus(container: u64) -> bool { has_focus(container) }

    fn focus_in(c: &RustConnection, container: u32) -> bool {
        if container <= 1 { return false }
        let Some(mut w) = c.get_input_focus().ok().and_then(|r| r.reply().ok()).map(|f| f.focus) else { return false };
        let root = root(c).unwrap_or(0);
        for _ in 0..32 { if w == container { return true } if w == root || w == 0 || w == 1 { return false }
            match c.query_tree(w).ok().and_then(|r| r.reply().ok()) { Some(t) => w = t.parent, None => return false } }
        false
    }
    /// Whether the pointer is over another top-level window than `w`'s (a KiCad dialog, or another program's window, over the editor):
    /// a press there is not the editor's however the pane lies under it (under mutter the dialog takes the keyboard only as the press
    /// ends, and the editor took it back on the release: Escape never reached the Plot or DRC dialog, editors e2e)
    pub fn pointer_on_other_window(w: u64) -> bool {
        let Some(g) = conn() else { return false }; let Some(c) = g.as_ref() else { return false };
        let root = c.setup().roots[0].root;
        let Some(under) = c.query_pointer(root).ok().and_then(|r| r.reply().ok()).map(|p| p.child) else { return false };
        if under == x11rb::NONE { return false }
        let mut t = w as u32;
        for _ in 0..30 {
            let Some(q) = c.query_tree(t).ok().and_then(|r| r.reply().ok()) else { return false };
            if q.parent == root || q.parent == x11rb::NONE { break }
            t = q.parent;
        }
        under != t
    }
    /// Query the host's immediate child under the pointer. X applies the container's
    /// bounding and input shapes here, so a press on a GPUI overlay (such as the
    /// comment field) belongs to the host even inside the editor's rectangle.
    pub fn button_over(top: u64, container: u64, _frame: u64) -> Option<bool> {
        let g = conn()?; let c = g.as_ref().unwrap();
        let p = c.query_pointer(top as u32).ok()?.reply().ok()?;
        let down = u16::from(p.mask) & (u16::from(KeyButMask::BUTTON1) | u16::from(KeyButMask::BUTTON2) | u16::from(KeyButMask::BUTTON3)) != 0;
        down.then_some(p.same_screen && p.child == container as u32)
    }
    /// Passive button grab on `container` while unfocused so even a short click transfers X input focus and replays cleanly to KiCad.
    pub fn grab_click(container: u64, on: bool) {
        let container = container as u32;
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        if on {
            let _ = c.grab_button(false, container, EventMask::BUTTON_PRESS, GrabMode::SYNC, GrabMode::ASYNC, x11rb::NONE, x11rb::NONE, ButtonIndex::ANY, ModMask::ANY);
        } else {
            // a press the grab froze goes on to KiCad (replayed), never dropped: the click that gave KiCad the keyboard is also KiCad's click
            let _ = c.allow_events(Allow::REPLAY_POINTER, x11rb::CURRENT_TIME);
            let _ = c.ungrab_button(ButtonIndex::ANY, container, ModMask::ANY);
        }
        let _ = c.flush();
    }
    /// Ctrl+` (the escape chord) grabbed on the client's top-level while the editor has the keyboard, so pressing it there comes to us
    /// (`escape_pressed`) and not to KiCad; ungrabbed otherwise, so the client's own keys are untouched. With and without Caps and Num Lock.
    pub fn grab_escape(top: u64, on: bool) {
        let top = top as u32;
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        // Ctrl+` (the keyboard back), and the management panels' Alt+Shift+B/C/L/F (host kicad/comment.rs RESERVED): caught here even when
        // KiCad's own hand-off (_BACKPLANE_KEY) does not see the key
        let alt_shift = u16::from(ModMask::M1) | u16::from(ModMask::SHIFT);
        // and Backplane's own chords (Ctrl+K, Ctrl+J, Ctrl+Tab, Ctrl+Shift+Tab, Ctrl+;): a reserved key reaches Backplane even when KiCad's
        // hand-off misses it (a runtime without the fork's popup keys, a frame KiCad has not focused)
        let (ctrl, ctrl_shift) = (u16::from(ModMask::CONTROL), u16::from(ModMask::CONTROL) | u16::from(ModMask::SHIFT));
        for (keysym, base) in [(0x60u32, ctrl), (0x62, alt_shift), (0x63, alt_shift), (0x6c, alt_shift), (0x66, alt_shift),
                               (0x6b, ctrl), (0x6a, ctrl), (0xff09, ctrl), (0xff09, ctrl_shift), (0x3b, ctrl), (0x2c, ctrl)] {
            let Some(kc) = keycode(c, keysym) else { continue };
            for extra in [0u16, u16::from(ModMask::LOCK), u16::from(ModMask::M2), u16::from(ModMask::LOCK) | u16::from(ModMask::M2)] {
                let mods = ModMask::from(base | extra);
                let _ = if on { c.grab_key(true, top, mods, kc, GrabMode::ASYNC, GrabMode::ASYNC) } else { c.ungrab_key(kc, top, mods) };
            }
        }
        let _ = c.flush();
    }
    fn keycode(c: &RustConnection, keysym: u32) -> Option<u8> {
        let s = c.setup(); let (lo, hi) = (s.min_keycode, s.max_keycode);
        let m = c.get_keyboard_mapping(lo, hi - lo + 1).ok()?.reply().ok()?;
        let per = m.keysyms_per_keycode as usize;
        m.keysyms.chunks(per.max(1)).position(|k| k.contains(&keysym)).map(|i| lo + i as u8)
    }
    fn pane_fallback_top(watcher_running: bool, top: u32) -> Option<u32> {
        (!watcher_running).then_some(top)
    }

    #[cfg(test)]
    mod focus_watcher_tests {
        use super::*;
        use std::time::Duration;

        #[test]
        fn watcher_waits_for_and_recovers_from_each_cap_rest() {
            let ms = Duration::from_millis;
            let now = Instant::now();
            let mut cap = super::super::RedirectCap::new(1, ms(100), ms(1000));
            assert_eq!(cap.recheck_timeout(now), -1);
            for start in [now, now + ms(1010)] {
                assert_eq!(cap.allow(start), (true, false));
                assert_eq!(cap.allow(start + ms(5)), (false, true));
                assert_eq!(cap.recheck_timeout(start + ms(6)), 999);
                assert_eq!(cap.recheck_timeout(start + ms(1005)), 0);
                assert!(cap.recheck(start + ms(1005)));
                assert_eq!(cap.recheck_timeout(start + ms(1005)), -1);
                assert!(!cap.recheck(start + ms(1006)));
            }
        }

    }

    /// What came to our own connection since the last call (drained): the grabbed escape chord, and the fork's ClientMessages to the container
    /// (`_BACKPLANE_KEY`: a reserved chord pressed in KiCad, as a gpui keystroke; `_BACKPLANE_FOCUS`: a click gave KiCad the keyboard).
    /// What our connection read for the pane and it has not taken yet (`pump` fills it, `events` empties it).
    static PENDING: Mutex<Vec<(u64, super::Ev)>> = Mutex::new(Vec::new());
    /// Reads every event waiting on our connection, keeping the pane's (a key KiCad hands back, a click, KiCad taking the keyboard) for `events`
    /// and dropping the rest; true when it kept one. The socket is empty after it, so the pane's wake thread (kicad_pane) sleeps in poll until
    /// something new comes: woken only for the pane's own events, never by noise it never reads (that spun the main thread for seconds).
    pub fn pump() -> bool {
        let Some(g) = conn() else { return false }; let c = g.as_ref().unwrap();
        let (key, focus) = (atom(c, "_BACKPLANE_KEY"), atom(c, "_BACKPLANE_FOCUS"));
        let mut out = Vec::new();
        while let Ok(Some(e)) = c.poll_for_event() {
            match e {
                // a grabbed chord (grab_escape): Ctrl+` gives the keyboard back, any other is a reserved chord for the client
                x11rb::protocol::Event::KeyPress(k) => {
                    let sym = c.get_keyboard_mapping(k.detail, 1).ok().and_then(|r| r.reply().ok()).and_then(|m| m.keysyms.first().copied()).unwrap_or(0x60);
                    let ev = match super::chord(sym, u16::from(k.state) as u32 & (1 | 4 | 8 | 0x40)) { Some(ch) if ch != "ctrl-`" => super::Ev::Key(ch), _ => super::Ev::Escape };
                    out.push((k.event as u64, ev));
                }
                x11rb::protocol::Event::ButtonPress(b) => {
                    let _ = c.allow_events(Allow::REPLAY_POINTER, b.time);
                    out.push((b.event as u64, super::Ev::Click));
                }
                x11rb::protocol::Event::FocusIn(f) => {
                    if let Some(top) = pane_fallback_top(WATCHER_RUNNING.load(Ordering::Acquire), f.event) {
                        redirect_focus(c, Some(top));
                    }
                }
                x11rb::protocol::Event::ClientMessage(m) if m.format == 32 => {
                    let d = m.data.as_data32();
                    if m.type_ == key { if let Some(k) = super::chord(d[1], d[2]) { out.push((container_of(d[0], m.window), if k == "ctrl-`" { super::Ev::Escape } else { super::Ev::Key(k) })); } }
                    else if m.type_ == focus { out.push((container_of(d[0], m.window), super::Ev::Focus(d[0] as u64))); }
                }
                _ => {}
            }
        }
        let _ = c.flush();
        drop(g);
        let kept = !out.is_empty();
        if kept { PENDING.lock().unwrap_or_else(|e| e.into_inner()).extend(out); }
        kept
    }
    pub fn events_for(container: u64, toplevel: u64) -> Vec<super::Ev> {
        pump();
        let mut q = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        super::take_events_for(&mut q, container, toplevel)
    }
    pub fn discard_events_for(container: u64) {
        pump();
        let mut q = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        super::discard_events_for_container(&mut q, container);
    }
    /// A key pressed and released in `w` by a synthetic event (no real input): how stock KiCad, which has no IPC to open an editor, is asked
    /// to (Ctrl+P in its project manager opens the PCB editor, even unmapped). `keysym` an X keysym, `mods` an X modifier mask.
    pub fn poke(w: u64, keysym: u32, mods: u16) {
        let w = w as u32;
        let Some(g) = conn() else { return }; let c = g.as_ref().unwrap();
        let (Some(kc), Some(root)) = (keycode(c, keysym), root(c)) else { return };
        for (t, mask) in [(KEY_PRESS_EVENT, EventMask::KEY_PRESS), (KEY_RELEASE_EVENT, EventMask::KEY_RELEASE)] {
            let ev = KeyPressEvent { response_type: t, detail: kc, sequence: 0, time: x11rb::CURRENT_TIME, root, event: w, child: x11rb::NONE, root_x: 0, root_y: 0, event_x: 0, event_y: 0, state: KeyButMask::from(mods), same_screen: true };
            let _ = c.send_event(true, w, mask, ev);
        }
        let _ = c.flush();
    }
    /// Whether `w` is mapped (viewable), and nothing else: what the pane's own checks need, without `report`'s read of the window's pixels.
    pub fn mapped(w: u64) -> Option<bool> {
        let g = conn()?; let c = g.as_ref().unwrap();
        Some(c.get_window_attributes(w as u32).ok()?.reply().ok()?.map_state == MapState::VIEWABLE)
    }
    /// Where `w` is in its parent and whether it is mapped, and how many sampled pixels are painted (excluding black and the placeholder background): what the e2e report says.
    pub fn report(w: u64) -> Option<(R, bool, usize)> {
        let w = w as u32;
        let g = conn()?; let c = g.as_ref().unwrap();
        let geo = c.get_geometry(w).ok()?.reply().ok()?;
        drop(g);
        // the same visibility the pane's own checks read (`mapped`): one rule, never two
        let mapped = mapped(w as u64)?;
        let g = conn()?; let c = g.as_ref().unwrap();
        let painted = if mapped {
            c.get_image(ImageFormat::Z_PIXMAP, w, 0, 0, geo.width, geo.height, !0).ok().and_then(|r| r.reply().ok()).map_or(0, |img| super::lit_pixels(&img.data))
        } else { 0 };
        Some((R { x: geo.x as i32, y: geo.y as i32, w: geo.width as i32, h: geo.height as i32 }, mapped, painted))
    }

    /// Extra X11 geometry/shape/ancestry details for `w`: `(depth, (root_x, root_y), shape_rects, in_tree)`.
    pub fn window_meta(w: u64, container: Option<u64>, toplevel: u64) -> Option<(u8, (i32, i32), usize, bool)> {
        let (w, container, toplevel) = (w as u32, container.map(|x| x as u32), toplevel as u32);
        let g = conn()?; let c = g.as_ref().unwrap();
        let geo = c.get_geometry(w).ok()?.reply().ok()?;
        let root_id = root(c).unwrap_or(0);
        let rpos = if root_id != 0 {
            c.translate_coordinates(w, root_id, 0, 0).ok().and_then(|q| q.reply().ok()).map_or((0, 0), |t| (t.dst_x as i32, t.dst_y as i32))
        } else { (0, 0) };
        let shape_rects = c.shape_get_rectangles(w, shape::SK::BOUNDING).ok().and_then(|q| q.reply().ok()).map_or(1, |r| r.rectangles.len());
        let mut saw_cont = container.map_or(true, |ct| ct == w);
        let mut saw_top = toplevel == 0 || w == toplevel;
        let mut cur = w;
        for _ in 0..16 {
            if saw_cont && saw_top { break }
            if cur == 0 || cur == root_id { break }
            let Some(t) = c.query_tree(cur).ok().and_then(|q| q.reply().ok()) else { break };
            cur = t.parent;
            if Some(cur) == container { saw_cont = true; }
            if cur == toplevel { saw_top = true; }
        }
        Some((geo.depth, rpos, shape_rects, saw_cont && saw_top))
    }
}

/// #1343: the placements of KiCad's windows that Windows runs off Backplane's UI thread (imp's `placer`). On Windows a KiCad frame is a
/// child of our container, so the two threads' input queues are joined and even `SWP_ASYNCWINDOWPOS` from the UI thread waits for KiCad's
/// UI thread (a DRC: 9.5 s of Backplane drawing nothing). The queue is pure: per window only the latest placement is kept, a hide or a
/// dead window cancels what is queued for it, and a placement is checked against the window's state when it runs (`still_ours`).
pub mod placeq {
    use std::collections::{HashMap, VecDeque};
    /// One SetWindowPos for a KiCad window, as the UI thread would have made it: same rect, insert-after and flags.
    #[derive(Clone, Debug, PartialEq)]
    pub struct Job { pub hwnd: u64, pub after: u64, pub x: i32, pub y: i32, pub w: i32, pub h: i32, pub flags: u32,
        /// KiCad's process the window belonged to when the placement was asked; `parent`: the container it must still be inside (0: none)
        pub pid: u32, pub parent: u64, pub seq: u64 }
    #[derive(Default)]
    pub struct Q { jobs: HashMap<u64, Job>, order: VecDeque<u64>, seq: u64,
        /// the worker is to end once its queue is empty: its pane's container went away, or it was idle for a while (a new placement clears it)
        pub stop: bool }
    impl Q {
        /// Queue a placement: a newer one for the same window replaces the older, preserving `SWP_FRAMECHANGED` if queued.
        pub fn push(&mut self, mut j: Job) {
            const SWP_FRAMECHANGED: u32 = 0x0020;
            self.stop = false; self.seq += 1; j.seq = self.seq;
            if let Some(prev) = self.jobs.insert(j.hwnd, j.clone()) {
                if (prev.flags & SWP_FRAMECHANGED) != 0 {
                    if let Some(cur) = self.jobs.get_mut(&j.hwnd) { cur.flags |= SWP_FRAMECHANGED; }
                }
            } else {
                self.order.push_back(j.hwnd);
            }
        }
        /// The window was hidden, destroyed or left the pane: what is queued for it is dropped (a placement asked before a hide loses).
        pub fn cancel(&mut self, hwnd: u64) { if self.jobs.remove(&hwnd).is_some() { self.order.retain(|&h| h != hwnd) } }
        /// Every queued placement inside `parent` (a container going away), dropped.
        pub fn cancel_parent(&mut self, parent: u64) { let gone: Vec<u64> = self.jobs.values().filter(|j| j.parent == parent).map(|j| j.hwnd).collect(); for h in gone { self.cancel(h) } }
        /// The next placement to run, oldest window first.
        pub fn take(&mut self) -> Option<Job> { while let Some(h) = self.order.pop_front() { if let Some(j) = self.jobs.remove(&h) { return Some(j) } } None }
        pub fn len(&self) -> usize { self.jobs.len() }
    }
    /// A worker's loop: runs placements as they come (`run`), and ends once told to stop (or idle for `idle`) with nothing queued, when
    /// `try_exit` agrees: it takes its entry out of the workers' map under that map's lock and finds the queue still empty, so a placement
    /// queued meanwhile (which is pushed under the same lock) is never left to a worker that has gone.
    pub fn work(w: &(std::sync::Mutex<Q>, std::sync::Condvar), idle: std::time::Duration, mut run: impl FnMut(Job), try_exit: impl Fn() -> bool) {
        loop {
            let job = {
                let (q, cv) = w; let mut g = q.lock().unwrap();
                loop {
                    if let Some(j) = g.take() { break Some(j) }
                    if g.stop { break None }
                    let (ng, to) = cv.wait_timeout(g, idle).unwrap(); g = ng;
                    if to.timed_out() && g.len() == 0 { g.stop = true; }
                }
            };
            match job { Some(j) => run(j), None => if try_exit() { return } }
        }
    }
    /// Whether a queued placement still applies when it runs: the window exists, still belongs to the KiCad process it was asked for
    /// (a recycled handle is never touched), and is still inside its container when it had one.
    pub fn still_ours(j: &Job, is_window: bool, owner_pid: u32, in_parent: bool) -> bool { is_window && owner_pid == j.pid && (j.parent == 0 || in_parent) }
}

/// #1403: the keyboard handed back to Backplane's window off the UI thread (imp's `focuser`). On Windows `SetFocus` on our top-level must
/// send WM_KILLFOCUS to the KiCad window that has the keyboard; KiCad's frame is a child of our container, so the two threads' input is
/// joined and that send waits for KiCad's UI thread: leaving the pane during its DRC froze Backplane until the DRC ended (12 s). The
/// request state is pure: the latest wanted keyboard owner wins, at most one call is in flight per worker, and a worker stuck on a KiCad
/// that never answers is left behind (a new one serves the next request).
pub mod focusq {
    use std::time::{Duration, Instant};
    /// Who is to have the keyboard: our window (`activate`: also made the foreground, an explicit hand-back) or KiCad's frame (a hand-in,
    /// posted to KiCad on the UI thread as before: it never waits).
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum To { Ours { window: u64, activate: bool }, Kicad { target: u64, pid: u32 } }
    /// What a worker does after its call returned (`Q::returned`).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Returned {
        /// its hand-back is still the latest request: where the keyboard went is recorded (FOCUS_ESCAPED); a stale one records nothing
        pub record: bool,
        /// apply the latest hand-back once more (a hand-in KiCad had queued took the keyboard back meanwhile)
        pub again: bool,
        /// a hand-in asked while its call was in flight, which its call then undid (the keyboard ended ours): post it to KiCad again (the
        /// window, and the KiCad process it must still belong to)
        pub hand_in: Option<(u64, u32)>,
    }
    #[derive(Default)]
    pub struct Q {
        seq: u64,
        /// the latest request and its number
        pub latest: Option<(u64, To)>,
        /// the newest hand-back a worker has taken
        pub taken: u64,
        /// the current worker's generation, whether one runs, and since when its call has been in flight
        pub era: u64, pub running: bool, pub busy_since: Option<Instant>,
        /// workers left behind on a KiCad that does not answer (they end when it does, or is killed)
        pub stuck: u32,
        /// the hand-back applied once more already (a hand-in KiCad had queued took the keyboard back): never more than once
        pub retried: u64,
    }
    /// Whether KiCad's own focus notice (it took the keyboard) is a hand-in to note: only after a press in the pane that came after the last
    /// hand-back was asked for (ms clocks). KiCad freed from a DRC takes the keyboard from an older queued activate too and says so: noted,
    /// it would void the hand-back's one retry and leave the keys in KiCad against the person's last act. Pure.
    pub fn focus_notice_is_hand_in(press_at_ms: u64, hand_back_asked_ms: u64) -> bool { press_at_ms >= hand_back_asked_ms }
    /// How long a call may be in flight before a new request gets a new worker; at most this many are ever left behind.
    pub const STUCK_AFTER: Duration = Duration::from_secs(2);
    pub const MAX_STUCK: u32 = 3;
    impl Q {
        /// A request. For a hand-back: whether a worker is to be started (none runs, or the running one is stuck: it is left behind, its
        /// generation retired, and it applies nothing when it returns), and the generation it serves.
        pub fn ask(&mut self, to: To, now: Instant) -> Option<u64> {
            self.seq += 1; self.latest = Some((self.seq, to));
            if !matches!(to, To::Ours { .. }) { return None }
            let stuck = self.busy_since.is_some_and(|t| now.duration_since(t) >= STUCK_AFTER);
            if self.running && !stuck { return None }
            if self.running && stuck { if self.stuck >= MAX_STUCK { return None } self.stuck += 1; }
            self.era += 1; self.running = true; self.busy_since = None;
            Some(self.era)
        }
        /// The worker of generation `era` looks for work: the newest hand-back not taken yet (it becomes in flight), or None (nothing to do,
        /// or it was retired).
        pub fn take(&mut self, era: u64, now: Instant) -> Option<(u64, u64, bool)> {
            if era != self.era { return None }
            match self.latest {
                Some((s, To::Ours { window, activate })) if s > self.taken => { self.taken = s; self.busy_since = Some(now); Some((s, window, activate)) }
                _ => None,
            }
        }
        /// The worker's call returned. `focus_ours`: the keyboard is in our window's thread now. Whether to apply the latest hand-back
        /// again: a hand-in KiCad had queued before it (its WM_ACTIVATE, handled after our WM_KILLFOCUS) took the keyboard back meanwhile,
        /// and the person still wants it in Backplane. A hand-in asked after it wins: nothing more.
        /// `seq`: the hand-back it applied. A retired worker (left behind) does nothing here: it is counted off once, when it ends.
        pub fn returned(&mut self, era: u64, seq: u64, focus_ours: bool) -> Returned {
            if era != self.era { return Returned::default() }
            self.busy_since = None;
            match self.latest {
                Some((s, To::Ours { .. })) if s == seq => {
                    let again = !focus_ours && self.retried != s;
                    if again { self.retried = s; self.taken = s.saturating_sub(1); }
                    Returned { record: true, again, hand_in: None }
                }
                // (never a target of 0: PostMessageW(NULL) posts to the calling thread; a hand-in by a press has nothing to post)
                Some((s, To::Kicad { target, pid })) if s > seq && focus_ours && target != 0 => Returned { record: false, again: false, hand_in: Some((target, pid)) },
                _ => Returned::default(),
            }
        }
        /// The worker of `era` ends (idle): a later hand-back starts another.
        pub fn ended(&mut self, era: u64) { if era == self.era { self.running = false; self.busy_since = None; } else { self.stuck = self.stuck.saturating_sub(1) } }
    }
}

#[cfg(windows)]
mod imp {
    /// The canvas fit is measured on X11 only so far: here KiCad's frame fills the pane.
    pub fn canvas_insets(_k: u64) -> Option<(super::Insets, (i32, i32))> { None }
    use super::{Ev, Frame, R};
    use std::{collections::{HashMap, HashSet}, ptr::null_mut, sync::{atomic::{AtomicBool, AtomicU64, Ordering}, Mutex, OnceLock}};
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            CombineRgn, CreateCompatibleBitmap, CreateCompatibleDC, CreateRectRgn, CreateSolidBrush,
            DeleteDC, DeleteObject, GetRegionData, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, RGNDATA, RGN_OR,
            SRCCOPY,
        },
        System::Threading::{GetCurrentThreadId},
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, VkKeyScanW, MOD_CONTROL,
                MOD_NOREPEAT, VK_OEM_3,
            },
            WindowsAndMessaging::{
                GetCursorPos, GetSystemMetrics, LoadCursorW, RegisterClassExW, GA_PARENT, GA_ROOT, GUITHREADINFO, GWLP_HWNDPARENT,
                GWL_STYLE, GW_CHILD, GW_OWNER, IDC_ARROW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
                SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE,
                SWP_NOZORDER, SW_HIDE, SW_SHOWNA, WM_ACTIVATE, WM_APP, WM_HOTKEY, WM_LBUTTONDOWN, WM_MBUTTONDOWN,
                WM_MOUSEACTIVATE, WM_PARENTNOTIFY, WM_RBUTTONDOWN, WNDCLASSEXW,
                WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    };

    /// #1343's probe (BACKPLANE_KICAD_DEBUG=1 only): every Win32 call this module makes goes through a wrapper (`w32p`) that notes the call
    /// in progress; a watchdog thread logs a call still running after 200 ms (`kicad_stuck`), and each such call's total when it returns
    /// (`kicad_stuck_done`), so a freeze of Backplane's window names the call it is in. BP_KICAD_NO_ATTACH=1 (an A/B switch for the same
    /// runs): AttachThreadInput is never called. Neither is on in normal use.
    mod probe {
        use std::{cell::Cell, sync::{atomic::{AtomicBool, AtomicU64, Ordering}, Mutex, OnceLock}, time::Instant};
        fn on() -> bool { static O: OnceLock<bool> = OnceLock::new(); *O.get_or_init(|| std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some()) }
        /// the threshold a returned call is logged at (ms; BP_KICAD_STUCK_MS, default 200; a measurement run uses a lower one, e.g. 30)
        fn at_ms() -> u64 { static O: OnceLock<u64> = OnceLock::new(); *O.get_or_init(|| std::env::var("BP_KICAD_STUCK_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(200)) }
        pub fn no_attach() -> bool { static O: OnceLock<bool> = OnceLock::new(); *O.get_or_init(|| std::env::var("BP_KICAD_NO_ATTACH").is_ok_and(|v| v == "1")) }
        thread_local! { static DEPTH: Cell<u32> = const { Cell::new(0) }; }
        /// the outermost call in progress
        /// (call, where, hwnd, flags, thread, since, sequence)
        /// per thread (the UI thread, #1343's placement workers): the outermost call in progress
        static CUR: Mutex<Vec<(&'static str, &'static std::panic::Location<'static>, u64, u64, u32, Instant, u64)>> = Mutex::new(Vec::new());
        static SEQ: AtomicU64 = AtomicU64::new(0);
        static REPORTED: Mutex<Vec<u64>> = Mutex::new(Vec::new());
        static DOG: AtomicBool = AtomicBool::new(false);
        fn tid() -> u32 { unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() } }
        pub struct G(Option<(&'static str, &'static std::panic::Location<'static>, u64, u64, u64, Instant)>);
        /// the window's owner (process, thread): a read of window state, no message
        fn owner(h: u64) -> (u32, u32) {
            if h == 0 { return (0, 0) }
            let mut pid = 0u32; let t = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(h as usize as _, &mut pid) }; (pid, t)
        }
        fn line(call: &str, at: &std::panic::Location, hwnd: u64, flags: u64, ms: u64, thread: u32) -> serde_json::Value {
            let (pid, wt) = owner(hwnd);
            let name = NAMES.lock().unwrap().get(&thread).cloned().unwrap_or_default();
            serde_json::json!({"call": call, "at": at.to_string(), "hwnd": hwnd, "owner_pid": pid, "owner_thread": wt, "our_pid": std::process::id(), "flags": flags, "ms": ms, "thread": thread, "thread_name": name, "epoch_ms": crate::screens::kcomment::epoch_ms() as u64})
        }
        /// each calling thread's name ("main" for the UI thread, "kicad-focus", "kicad-placer"), noted at its first probed call
        static NAMES: std::sync::LazyLock<Mutex<std::collections::HashMap<u32, String>>> = std::sync::LazyLock::new(Default::default);
        thread_local! { static NAMED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
        pub fn enter(call: &'static str, at: &'static std::panic::Location<'static>, hwnd: u64, flags: u64) -> G {
            if !on() { return G(None) }
            let outer = DEPTH.with(|d| { let n = d.get(); d.set(n + 1); n == 0 });
            if !outer { return G(None) }
            if !DOG.swap(true, Ordering::SeqCst) { std::thread::spawn(watchdog); }
            if !NAMED.with(|n| n.replace(true)) { NAMES.lock().unwrap().insert(tid(), std::thread::current().name().unwrap_or("?").to_string()); }
            let (seq, at, where_) = (SEQ.fetch_add(1, Ordering::SeqCst) + 1, Instant::now(), at);
            { let mut c = CUR.lock().unwrap(); let me = tid(); c.retain(|x| x.4 != me); c.push((call, where_, hwnd, flags, me, at, seq)); }
            G(Some((call, where_, hwnd, flags, seq, at)))
        }
        impl Drop for G {
            fn drop(&mut self) {
                if !on() { return }
                DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
                let Some((call, where_, hwnd, flags, seq, at)) = self.0 else { return };
                let ms = at.elapsed().as_millis() as u64;
                { let mut c = CUR.lock().unwrap(); c.retain(|x| x.6 != seq); }
                if ms >= at_ms() { eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_stuck_done": line(call, where_, hwnd, flags, ms, tid())})); }
            }
        }
        fn watchdog() {
            loop {
                std::thread::sleep(std::time::Duration::from_millis(50));
                let c = CUR.lock().unwrap().clone();
                REPORTED.lock().unwrap().retain(|s| c.iter().any(|x| x.6 == *s));
                for (call, where_, hwnd, flags, thread, at, seq) in c {
                    let ms = at.elapsed().as_millis() as u64;
                    if ms >= at_ms().max(200) && { let mut r = REPORTED.lock().unwrap(); !r.contains(&seq) && { r.push(seq); true } } {
                        eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_stuck": line(call, where_, hwnd, flags, ms, thread)}));
                    }
                }
            }
        }
    }
    /// The Win32 calls of this module, each through #1343's probe (above); same names and signatures as windows-sys's.
    #[allow(non_snake_case, clippy::too_many_arguments, dead_code)]
    mod w32p {
        use windows_sys::Win32::{Graphics::Gdi::*, UI::WindowsAndMessaging::*, UI::Input::KeyboardAndMouse::*};
    #[inline] #[track_caller] pub unsafe fn AttachThreadInput(idattach: u32, idattachto: u32, fattach: windows_sys::core::BOOL) -> windows_sys::core::BOOL { let _g = super::probe::enter("AttachThreadInput", std::panic::Location::caller(), 0, 0); if super::probe::no_attach() { return 1 } unsafe { windows_sys::Win32::System::Threading::AttachThreadInput(idattach, idattachto, fattach) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn BitBlt(hdc: HDC, x: i32, y: i32, cx: i32, cy: i32, hdcsrc: HDC, x1: i32, y1: i32, rop: ROP_CODE) -> windows_sys::core::BOOL { let _g = super::probe::enter("BitBlt", std::panic::Location::caller(), 0, 0); unsafe { windows_sys::Win32::Graphics::Gdi::BitBlt(hdc, x, y, cx, cy, hdcsrc, x1, y1, rop) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn ClientToScreen(hwnd: windows_sys::Win32::Foundation::HWND, lppoint: *mut windows_sys::Win32::Foundation::POINT) -> windows_sys::core::BOOL { let _g = super::probe::enter("ClientToScreen", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::Graphics::Gdi::ClientToScreen(hwnd, lppoint) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn CreateWindowExW(dwexstyle: WINDOW_EX_STYLE, lpclassname: windows_sys::core::PCWSTR, lpwindowname: windows_sys::core::PCWSTR, dwstyle: WINDOW_STYLE, x: i32, y: i32, nwidth: i32, nheight: i32, hwndparent: windows_sys::Win32::Foundation::HWND, hmenu: HMENU, hinstance: windows_sys::Win32::Foundation::HINSTANCE, lpparam: *const core::ffi::c_void) -> windows_sys::Win32::Foundation::HWND { let _g = super::probe::enter("CreateWindowExW", std::panic::Location::caller(), 0, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::CreateWindowExW(dwexstyle, lpclassname, lpwindowname, dwstyle, x, y, nwidth, nheight, hwndparent, hmenu, hinstance, lpparam) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn DefWindowProcW(hwnd: windows_sys::Win32::Foundation::HWND, msg: u32, wparam: windows_sys::Win32::Foundation::WPARAM, lparam: windows_sys::Win32::Foundation::LPARAM) -> windows_sys::Win32::Foundation::LRESULT { let _g = super::probe::enter("DefWindowProcW", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DefWindowProcW(hwnd, msg, wparam, lparam) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn DestroyWindow(hwnd: windows_sys::Win32::Foundation::HWND) -> windows_sys::core::BOOL { let _g = super::probe::enter("DestroyWindow", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn EnumChildWindows(hwndparent: windows_sys::Win32::Foundation::HWND, lpenumfunc: WNDENUMPROC, lparam: windows_sys::Win32::Foundation::LPARAM) -> windows_sys::core::BOOL { let _g = super::probe::enter("EnumChildWindows", std::panic::Location::caller(), hwndparent as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::EnumChildWindows(hwndparent, lpenumfunc, lparam) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn EnumWindows(lpenumfunc: WNDENUMPROC, lparam: windows_sys::Win32::Foundation::LPARAM) -> windows_sys::core::BOOL { let _g = super::probe::enter("EnumWindows", std::panic::Location::caller(), 0, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::EnumWindows(lpenumfunc, lparam) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn GetAncestor(hwnd: windows_sys::Win32::Foundation::HWND, gaflags: GET_ANCESTOR_FLAGS) -> windows_sys::Win32::Foundation::HWND { let _g = super::probe::enter("GetAncestor", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetAncestor(hwnd, gaflags) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn GetCapture() -> windows_sys::Win32::Foundation::HWND { let _g = super::probe::enter("GetCapture", std::panic::Location::caller(), 0, 0); unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetCapture() } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn GetClassNameW(hwnd: windows_sys::Win32::Foundation::HWND, lpclassname: windows_sys::core::PWSTR, nmaxcount: i32) -> i32 { let _g = super::probe::enter("GetClassNameW", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW(hwnd, lpclassname, nmaxcount) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn GetDC(hwnd: windows_sys::Win32::Foundation::HWND) -> HDC { let _g = super::probe::enter("GetDC", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::Graphics::Gdi::GetDC(hwnd) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn GetDIBits(hdc: HDC, hbm: HBITMAP, start: u32, clines: u32, lpvbits: *mut core::ffi::c_void, lpbmi: *mut BITMAPINFO, usage: DIB_USAGE) -> i32 { let _g = super::probe::enter("GetDIBits", std::panic::Location::caller(), 0, 0); unsafe { windows_sys::Win32::Graphics::Gdi::GetDIBits(hdc, hbm, start, clines, lpvbits, lpbmi, usage) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn GetForegroundWindow() -> windows_sys::Win32::Foundation::HWND { let _g = super::probe::enter("GetForegroundWindow", std::panic::Location::caller(), 0, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn GetGUIThreadInfo(idthread: u32, pgui: *mut GUITHREADINFO) -> windows_sys::core::BOOL { let _g = super::probe::enter("GetGUIThreadInfo", std::panic::Location::caller(), 0, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetGUIThreadInfo(idthread, pgui) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn GetWindow(hwnd: windows_sys::Win32::Foundation::HWND, ucmd: GET_WINDOW_CMD) -> windows_sys::Win32::Foundation::HWND { let _g = super::probe::enter("GetWindow", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindow(hwnd, ucmd) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn GetWindowLongPtrW(hwnd: windows_sys::Win32::Foundation::HWND, nindex: WINDOW_LONG_PTR_INDEX) -> isize { let _g = super::probe::enter("GetWindowLongPtrW", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, nindex) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn GetWindowRect(hwnd: windows_sys::Win32::Foundation::HWND, lprect: *mut windows_sys::Win32::Foundation::RECT) -> windows_sys::core::BOOL { let _g = super::probe::enter("GetWindowRect", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, lprect) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn GetWindowRgn(hwnd: windows_sys::Win32::Foundation::HWND, hrgn: HRGN) -> GDI_REGION_TYPE { let _g = super::probe::enter("GetWindowRgn", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::Graphics::Gdi::GetWindowRgn(hwnd, hrgn) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn GetWindowThreadProcessId(hwnd: windows_sys::Win32::Foundation::HWND, lpdwprocessid: *mut u32) -> u32 { let _g = super::probe::enter("GetWindowThreadProcessId", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd, lpdwprocessid) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn InternalGetWindowText(hwnd: windows_sys::Win32::Foundation::HWND, pstring: windows_sys::core::PWSTR, cchmaxcount: i32) -> i32 { let _g = super::probe::enter("InternalGetWindowText", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::InternalGetWindowText(hwnd, pstring, cchmaxcount) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn IsChild(hwndparent: windows_sys::Win32::Foundation::HWND, hwnd: windows_sys::Win32::Foundation::HWND) -> windows_sys::core::BOOL { let _g = super::probe::enter("IsChild", std::panic::Location::caller(), hwndparent as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsChild(hwndparent, hwnd) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn IsWindow(hwnd: windows_sys::Win32::Foundation::HWND) -> windows_sys::core::BOOL { let _g = super::probe::enter("IsWindow", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(hwnd) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn IsWindowVisible(hwnd: windows_sys::Win32::Foundation::HWND) -> windows_sys::core::BOOL { let _g = super::probe::enter("IsWindowVisible", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn PostMessageW(hwnd: windows_sys::Win32::Foundation::HWND, msg: u32, wparam: windows_sys::Win32::Foundation::WPARAM, lparam: windows_sys::Win32::Foundation::LPARAM) -> windows_sys::core::BOOL { let _g = super::probe::enter("PostMessageW", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(hwnd, msg, wparam, lparam) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn RegisterHotKey(hwnd: windows_sys::Win32::Foundation::HWND, id: i32, fsmodifiers: HOT_KEY_MODIFIERS, vk: u32) -> windows_sys::core::BOOL { let _g = super::probe::enter("RegisterHotKey", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::RegisterHotKey(hwnd, id, fsmodifiers, vk) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn ReleaseCapture() -> windows_sys::core::BOOL { let _g = super::probe::enter("ReleaseCapture", std::panic::Location::caller(), 0, 0); unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture() } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn ReleaseDC(hwnd: windows_sys::Win32::Foundation::HWND, hdc: HDC) -> i32 { let _g = super::probe::enter("ReleaseDC", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::Graphics::Gdi::ReleaseDC(hwnd, hdc) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn ScreenToClient(hwnd: windows_sys::Win32::Foundation::HWND, lppoint: *mut windows_sys::Win32::Foundation::POINT) -> windows_sys::core::BOOL { let _g = super::probe::enter("ScreenToClient", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::Graphics::Gdi::ScreenToClient(hwnd, lppoint) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn SetCapture(hwnd: windows_sys::Win32::Foundation::HWND) -> windows_sys::Win32::Foundation::HWND { let _g = super::probe::enter("SetCapture", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::SetCapture(hwnd) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn SetFocus(hwnd: windows_sys::Win32::Foundation::HWND) -> windows_sys::Win32::Foundation::HWND { let _g = super::probe::enter("SetFocus", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(hwnd) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn SetForegroundWindow(hwnd: windows_sys::Win32::Foundation::HWND) -> windows_sys::core::BOOL { let _g = super::probe::enter("SetForegroundWindow", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow(hwnd) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn SetLayeredWindowAttributes(hwnd: windows_sys::Win32::Foundation::HWND, crkey: windows_sys::Win32::Foundation::COLORREF, balpha: u8, dwflags: LAYERED_WINDOW_ATTRIBUTES_FLAGS) -> windows_sys::core::BOOL { let _g = super::probe::enter("SetLayeredWindowAttributes", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetLayeredWindowAttributes(hwnd, crkey, balpha, dwflags) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn SetParent(hwndchild: windows_sys::Win32::Foundation::HWND, hwndnewparent: windows_sys::Win32::Foundation::HWND) -> windows_sys::Win32::Foundation::HWND { let _g = super::probe::enter("SetParent", std::panic::Location::caller(), hwndchild as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetParent(hwndchild, hwndnewparent) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn SetWindowLongPtrW(hwnd: windows_sys::Win32::Foundation::HWND, nindex: WINDOW_LONG_PTR_INDEX, dwnewlong: isize) -> isize { let _g = super::probe::enter("SetWindowLongPtrW", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(hwnd, nindex, dwnewlong) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn SetWindowPos(hwnd: windows_sys::Win32::Foundation::HWND, hwndinsertafter: windows_sys::Win32::Foundation::HWND, x: i32, y: i32, cx: i32, cy: i32, uflags: SET_WINDOW_POS_FLAGS) -> windows_sys::core::BOOL { let _g = super::probe::enter("SetWindowPos", std::panic::Location::caller(), hwnd as usize as u64, uflags as u64); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetWindowPos(hwnd, hwndinsertafter, x, y, cx, cy, uflags) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn SetWindowRgn(hwnd: windows_sys::Win32::Foundation::HWND, hrgn: HRGN, bredraw: windows_sys::core::BOOL) -> i32 { let _g = super::probe::enter("SetWindowRgn", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::Graphics::Gdi::SetWindowRgn(hwnd, hrgn, bredraw) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn ShowWindow(hwnd: windows_sys::Win32::Foundation::HWND, ncmdshow: SHOW_WINDOW_CMD) -> windows_sys::core::BOOL { let _g = super::probe::enter("ShowWindow", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd, ncmdshow) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn ShowWindowAsync(hwnd: windows_sys::Win32::Foundation::HWND, ncmdshow: SHOW_WINDOW_CMD) -> windows_sys::core::BOOL { let _g = super::probe::enter("ShowWindowAsync", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::ShowWindowAsync(hwnd, ncmdshow) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn UnregisterHotKey(hwnd: windows_sys::Win32::Foundation::HWND, id: i32) -> windows_sys::core::BOOL { let _g = super::probe::enter("UnregisterHotKey", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey(hwnd, id) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn ValidateRect(hwnd: windows_sys::Win32::Foundation::HWND, lprect: *const windows_sys::Win32::Foundation::RECT) -> windows_sys::core::BOOL { let _g = super::probe::enter("ValidateRect", std::panic::Location::caller(), hwnd as usize as u64, 0); unsafe { windows_sys::Win32::Graphics::Gdi::ValidateRect(hwnd, lprect) } } // i18n-ok: a Win32 call name for the debug probe
    #[inline] #[track_caller] pub unsafe fn WindowFromPoint(point: windows_sys::Win32::Foundation::POINT) -> windows_sys::Win32::Foundation::HWND { let _g = super::probe::enter("WindowFromPoint", std::panic::Location::caller(), 0, 0); unsafe { windows_sys::Win32::UI::WindowsAndMessaging::WindowFromPoint(point) } } // i18n-ok: a Win32 call name for the debug probe
    }
    use self::w32p::{AttachThreadInput, BitBlt, ClientToScreen, CreateWindowExW, DefWindowProcW, DestroyWindow, EnumChildWindows, EnumWindows, GetAncestor, GetCapture, GetClassNameW, GetDC, GetDIBits, GetForegroundWindow, GetGUIThreadInfo, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowRgn, GetWindowThreadProcessId, InternalGetWindowText, IsChild, IsWindow, IsWindowVisible, PostMessageW, RegisterHotKey, ReleaseCapture, ReleaseDC, ScreenToClient, SetCapture, SetFocus, SetForegroundWindow, SetLayeredWindowAttributes, SetParent, SetWindowLongPtrW, SetWindowPos, SetWindowRgn, ShowWindow, ShowWindowAsync, UnregisterHotKey, ValidateRect, WindowFromPoint};
    /// #1343: KiCad windows' placements, run by a worker thread per KiCad UI thread (it owns no windows, so its input queue is never
    /// joined to KiCad's and SWP_ASYNCWINDOWPOS really posts). If one ever waited, only that KiCad's windows wait behind it (they could
    /// not move before KiCad is free anyway); Backplane's UI thread never does. The probe covers the worker's calls too.
    /// #1403: the keyboard handed back to our window by a worker thread (focusq): `SetFocus` there waits for KiCad's UI thread when KiCad
    /// is busy, so it never runs on Backplane's. The worker joins our UI thread's input only for the call (AttachThreadInput, detached on
    /// every path), holds no lock while it waits, and one stuck on a KiCad that never answers is left behind for a new one.
    mod focuser {
        use super::super::focusq::{Q, To};
        use std::{sync::{Condvar, Mutex, OnceLock}, time::{Duration, Instant}};
        use windows_sys::Win32::UI::WindowsAndMessaging::GUITHREADINFO;
        fn st() -> &'static (Mutex<Q>, Condvar) { static S: OnceLock<(Mutex<Q>, Condvar)> = OnceLock::new(); S.get_or_init(Default::default) }
        const IDLE: Duration = Duration::from_secs(10);
        fn dbg() -> bool { std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() }
        /// A hand-in to KiCad (posted on the UI thread as before): noted, so a hand-back still in flight does not pull the keyboard out after.
        pub fn kicad(target: u64) {
            let mut pid = 0u32;
            if target != 0 { unsafe { super::GetWindowThreadProcessId(super::hwnd(target), &mut pid); } }
            let (q, cv) = st(); q.lock().unwrap().ask(To::Kicad { target, pid }, Instant::now()); cv.notify_all();
        }
        /// The keyboard to our window `w` (`activate`: made the foreground too), from `ui` (Backplane's UI thread id).
        pub fn ours(w: u64, activate: bool, ui: u32) {
            let (q, cv) = st();
            super::HANDBACK_ASKED_AT.store(super::mono_ms().max(1), std::sync::atomic::Ordering::SeqCst);
            let spawn = q.lock().unwrap().ask(To::Ours { window: w, activate }, Instant::now());
            if let Some(era) = spawn { std::thread::Builder::new().name("kicad-focus".into()).spawn(move || worker(era, ui)).ok(); }
            cv.notify_all();
        }
        fn worker(era: u64, ui: u32) {
            let (q, cv) = st();
            loop {
                let job = {
                    let mut g = q.lock().unwrap();
                    loop {
                        if g.era != era { break None }
                        if let Some(j) = g.take(era, Instant::now()) { break Some(j) }
                        let (ng, to) = cv.wait_timeout(g, IDLE).unwrap(); g = ng;
                        if to.timed_out() && g.era == era && g.latest.is_some_and(|(s, x)| !matches!(x, To::Ours { .. }) || s <= g.taken) { g.ended(era); return }
                    }
                };
                let Some((seq, w, activate)) = job else { q.lock().unwrap().ended(era); return };
                let t0 = Instant::now();
                let (ours, escaped) = unsafe { apply(w, activate, ui) };
                let r = {
                    let mut g = q.lock().unwrap();
                    let r = g.returned(era, seq, ours);
                    // recorded only by the latest request's call, under the lock (a stale one woke after a hand-in and said "escaped")
                    if r.record { super::FOCUS_ESCAPED.store(escaped, std::sync::atomic::Ordering::SeqCst); }
                    // a hand-in that came while the call was in flight, which the call undid: posted to KiCad again, under the lock (a post
                    // never waits), only to a window that still exists and is another process's (KiCad's), never our own
                    if let Some((t, kpid)) = r.hand_in {
                        let h = super::hwnd(t);
                        let mut pid = 0u32;
                        // still the same KiCad's window (its handle not reused by another process since)
                        let live = unsafe { super::IsWindow(h) } != 0 && unsafe { super::GetWindowThreadProcessId(h, &mut pid) } != 0 && pid == kpid && pid != std::process::id();
                        if live { unsafe { super::PostMessageW(h, super::WM_ACTIVATE, 1, 0); } }
                    }
                    r
                };
                if dbg() { eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_hand_back_done": {"seq": seq, "window": w, "ms": t0.elapsed().as_millis() as u64, "focus_ours": ours, "again": r.again, "recorded": r.record, "hand_in_again": r.hand_in}})); }
                if r.again { cv.notify_all(); }
            }
        }
        /// One hand-back: our thread's input joined for the call, SetFocus (and SetForegroundWindow for an explicit one), detached; whether
        /// the keyboard is in our UI thread's windows after. Nothing is held while it waits.
        unsafe fn apply(w: u64, activate: bool, ui: u32) -> (bool, bool) {
            let h = super::hwnd(w);
            if unsafe { super::IsWindow(h) } == 0 { return (true, false) }
            let me = unsafe { super::GetCurrentThreadId() };
            let joined = unsafe { super::AttachThreadInput(me, ui, 1) } != 0;
            if activate {
                let ok = unsafe { super::SetForegroundWindow(h) };
                if dbg() { eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_hand_back": {"window": w, "activated": ok != 0}})); }
            }
            if joined { unsafe { super::SetFocus(h); } }
            let mut gti = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..unsafe { std::mem::zeroed() } };
            let focus_tid = if unsafe { super::GetGUIThreadInfo(0, &mut gti) } != 0 && !gti.hwndFocus.is_null() { unsafe { super::GetWindowThreadProcessId(gti.hwndFocus, std::ptr::null_mut()) } } else { 0 };
            if joined { unsafe { super::AttachThreadInput(me, ui, 0); } }
            (focus_tid == 0 || focus_tid == ui, focus_tid != 0 && focus_tid != ui)
        }
    }
    mod placer {
        use super::super::placeq::{still_ours, Job, Q};
        use std::{collections::HashMap, sync::{Arc, Condvar, Mutex, OnceLock}};
        type W = Arc<(Mutex<Q>, Condvar)>;
        /// the workers, by KiCad's UI thread id
        fn workers() -> &'static Mutex<HashMap<u32, W>> { static M: OnceLock<Mutex<HashMap<u32, W>>> = OnceLock::new(); M.get_or_init(Default::default) }
        fn owner(h: u64) -> (u32, u32) { let mut pid = 0u32; let t = unsafe { super::GetWindowThreadProcessId(super::hwnd(h), &mut pid) }; (pid, t) }
        /// how long a worker with nothing to do stays: it ends after, and the next placement for its KiCad starts another
        const IDLE: std::time::Duration = std::time::Duration::from_secs(10);
        fn worker(tid: u32, w: W) {
            let w2 = w.clone();
            super::super::placeq::work(&w, IDLE, run, move || {
                // under the map's lock (set_pos pushes under it too): gone only with nothing queued
                let mut m = workers().lock().unwrap();
                let mut g = w2.0.lock().unwrap();
                if g.len() > 0 { g.stop = false; return false }
                if m.get(&tid).is_some_and(|x| Arc::ptr_eq(x, &w2)) { m.remove(&tid); }
                if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_placer_ended": {"kicad_thread": tid}})); }
                true
            });
        }
        fn run(j: Job) {
            {
                let h = super::hwnd(j.hwnd);
                let ok = unsafe { super::IsWindow(h) != 0 };
                let (pid, _) = if ok { owner(j.hwnd) } else { (0, 0) };
                let inside = j.parent != 0 && ok && unsafe { super::IsChild(super::hwnd(j.parent), h) != 0 };
                if !still_ours(&j, ok, pid, inside) {
                    if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() { eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_place_dropped": {"window": j.hwnd, "alive": ok, "pid": pid, "want_pid": j.pid, "inside": inside}})); }
                    return
                }
                unsafe {
                    if j.parent != 0 && (j.flags & windows_sys::Win32::UI::WindowsAndMessaging::SWP_FRAMECHANGED) != 0 {
                        let st = super::GetWindowLongPtrW(h, super::GWL_STYLE) as u32;
                        if (st & (super::super::WIN_MAXIMIZE_STYLE | super::super::WIN_MINIMIZE_STYLE)) != 0 {
                            let cleared = st & !(super::super::WIN_MAXIMIZE_STYLE | super::super::WIN_MINIMIZE_STYLE);
                            super::SetWindowLongPtrW(h, super::GWL_STYLE, cleared as isize);
                        }
                    }
                    super::SetWindowPos(h, super::hwnd(j.after), j.x, j.y, j.w, j.h, j.flags);
                }
            }
        }
        /// Queue `SetWindowPos(hwnd, after, x, y, w, h, flags)` for a KiCad window (`parent`: the container it must still be in, 0 none).
        /// A window of our own process is placed here and now, as before.
        #[track_caller]
        pub fn set_pos(hwnd: u64, after: u64, x: i32, y: i32, w: i32, h: i32, flags: u32, parent: u64) {
            let (pid, tid) = owner(hwnd);
            if pid == 0 || pid == std::process::id() { unsafe { super::SetWindowPos(super::hwnd(hwnd), super::hwnd(after), x, y, w, h, flags); } return }
            // pushed under the map's lock: a worker ending (its exit takes the same lock) never leaves this placement behind
            let mut m = workers().lock().unwrap();
            let wk = m.entry(tid).or_insert_with(|| { let w: W = Arc::new((Mutex::new(Q::default()), Condvar::new())); let w2 = w.clone(); std::thread::Builder::new().name("kicad-placer".into()).spawn(move || worker(tid, w2)).ok(); w }).clone();
            wk.0.lock().unwrap().push(Job { hwnd, after, x, y, w, h, flags, pid, parent, seq: 0 });
            wk.1.notify_one();
            drop(m);
        }
        /// A KiCad window hidden or leaving: any placement queued for it is dropped.
        pub fn cancel(hwnd: u64) { for w in workers().lock().unwrap().values() { w.0.lock().unwrap().cancel(hwnd) } }
        /// A container going away (the pane dropped, detached): everything queued inside it is dropped.
        /// The pane's container destroyed: its placements dropped, and a worker left with nothing queued ends now.
        pub fn cancel_parent(parent: u64) { for w in workers().lock().unwrap().values() { let mut q = w.0.lock().unwrap(); q.cancel_parent(parent); if q.len() == 0 { q.stop = true; w.1.notify_one(); } } }
    }



    const WM_BP_FOCUS: u32 = WM_APP + 0x101;
    const WM_BP_KEY: u32 = WM_APP + 0x102;
    const WM_DPICHANGED_AFTERPARENT: u32 = 0x02E3;
    const ESC_HOTKEY_ID: i32 = 1;

    fn hwnd(w: u64) -> HWND { w as usize as HWND }
    fn id_of(h: HWND) -> u64 { h as usize as u64 }
    fn mono_ms() -> u64 {
        static T0: OnceLock<std::time::Instant> = OnceLock::new();
        T0.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
    }

    fn events_q() -> &'static Mutex<Vec<(u64, Ev)>> { static Q: OnceLock<Mutex<Vec<(u64, Ev)>>> = OnceLock::new(); Q.get_or_init(Default::default) }
    fn containers_map() -> &'static Mutex<HashMap<String, u64>> { static M: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new(); M.get_or_init(Default::default) }
    fn centered_dialogs() -> &'static Mutex<HashSet<u64>> { static D: OnceLock<Mutex<HashSet<u64>>> = OnceLock::new(); D.get_or_init(Default::default) }

    static ACTIVE_CONTAINER: AtomicU64 = AtomicU64::new(0);
    static HOTKEY_HWND: AtomicU64 = AtomicU64::new(0);
    static ATTACHED_TID: AtomicU64 = AtomicU64::new(0);
    static CLICK_GRACE_UNTIL: AtomicU64 = AtomicU64::new(0);
    /// The container of the click that the grace is for: another one never takes it as its own.
    static CLICK_GRACE_IN: AtomicU64 = AtomicU64::new(0);
    static FOCUS_ESCAPED: AtomicBool = AtomicBool::new(false);
    static CHILD_FOCUSED: AtomicBool = AtomicBool::new(false);
    static DPI_GEN: AtomicU64 = AtomicU64::new(0);
    fn input_off_set() -> &'static Mutex<HashSet<u64>> {
        static S: OnceLock<Mutex<HashSet<u64>>> = OnceLock::new();
        S.get_or_init(Default::default)
    }
    pub fn is_input_off(container: u64) -> bool {
        input_off_set().lock().map_or(false, |s| s.contains(&container))
    }
    pub fn dpi_generation() -> u64 { DPI_GEN.load(Ordering::SeqCst) }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetDpiForWindow(hwnd: HWND) -> u32;
    }
    /// Per-Monitor V2 DPI of `w` (`96` = 100%, `120` = 125%, `144` = 150%, `192` = 200%).
    pub fn window_dpi(w: u64) -> Option<u32> {
        let h = hwnd(w);
        if h.is_null() || unsafe { IsWindow(h) } == 0 { return None }
        let dpi = unsafe { GetDpiForWindow(h) };
        (48..=960).contains(&dpi).then_some(dpi)
    }
    /// When an explicit hand-back last made gpui's window the keyboard's (`hand_back`): a KiCad focus notice still in flight then
    /// (sent for a focus request KiCad accepted just before) is stale and must not attach the queues and take the keyboard back
    /// (opening-focus run Bp-7f4: Ctrl+K opened the palette, a late notice gave KiCad the keys, the typing reached the board).
    static HANDED_BACK_AT: AtomicU64 = AtomicU64::new(0);
    /// When a button last went down in the pane (the container's WM_PARENTNOTIFY / WM_MOUSEACTIVATE): a focus notice after a press
    /// that followed the hand-back is the click's own, never stale (opening-focus run B5: a canvas click 0.5 s after Ctrl+` lost
    /// its notice to a time-only rule).
    static PANE_PRESS_AT: AtomicU64 = AtomicU64::new(0);
    /// when a hand-back was last asked for (focuser::ours): KiCad's focus notice is a hand-in only after a press in the pane since
    static HANDBACK_ASKED_AT: AtomicU64 = AtomicU64::new(0);
    /// The pane's view of who has the keys (true: KiCad's shown editor), noted each tick, for the reclaim's decision.
    static PANE_KEYS: AtomicBool = AtomicBool::new(false);
    pub fn note_pane_keys(kicad: bool) { PANE_KEYS.store(kicad, Ordering::SeqCst); }
    pub fn note_pane_on_screen(_top: u64, _child: u64, _on: bool) {}
    /// When a button last went down in Backplane's own window outside the pane (`button_over`): the person taking the
    /// keys to Backplane, as opposed to focus drifting there on its own (a pre-warmed frame's activation ending).
    static BACKPLANE_PRESS_AT: AtomicU64 = AtomicU64::new(0);
    pub fn backplane_press_ms_ago() -> u64 { mono_ms().saturating_sub(BACKPLANE_PRESS_AT.load(Ordering::SeqCst)) }
    /// The frames Backplane has handed the keys to: past their cold construction, so `has_focus`'s reclaim (for wxMSW
    /// focusing a canvas by itself while a frame is built) never undoes a hand-in Backplane asked for (the editor tab's was)
    fn handed_in() -> &'static Mutex<HashSet<u64>> { static S: OnceLock<Mutex<HashSet<u64>>> = OnceLock::new(); S.get_or_init(Default::default) }

    unsafe fn in_child_focus(c: HWND) -> bool {
        if c.is_null() || unsafe { IsWindow(c) } == 0 { return false }
        let mut gti = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..unsafe { std::mem::zeroed() } };
        if unsafe { GetGUIThreadInfo(0, &mut gti) } == 0 || gti.hwndFocus.is_null() { return false }
        gti.hwndFocus == c || unsafe { IsChild(c, gti.hwndFocus) } != 0
    }

    unsafe fn attach_visible_child_queue(container: HWND) {
        let cur = unsafe { GetCurrentThreadId() };
        for f in frames(id_of(container)) {
            let kh = hwnd(f.window);
            if unsafe { IsWindowVisible(kh) } != 0 {
                let ctid = unsafe { GetWindowThreadProcessId(kh, null_mut()) };
                if ctid != 0 && ctid != cur {
                    ATTACHED_TID.store(ctid as u64, Ordering::SeqCst);
                    unsafe { AttachThreadInput(cur, ctid, 1); }
                    return;
                }
            }
        }
    }

    unsafe fn handle_child_mouse_down(container: HWND, button_msg: u32) {
        if is_input_off(id_of(container)) { return }
        PANE_PRESS_AT.store(mono_ms(), Ordering::SeqCst);
        let already = unsafe { in_child_focus(container) };
        // a press in KiCad's frame is a hand-in too: noted in the hand-back queue (nothing to post again: target 0)
        focuser::kicad(0);
        FOCUS_ESCAPED.store(false, Ordering::SeqCst);
        CHILD_FOCUSED.store(true, Ordering::SeqCst);
        unsafe { attach_visible_child_queue(container); }
        if button_msg == WM_RBUTTONDOWN || already {
            if let Ok(mut q) = events_q().lock() { q.push((id_of(container), Ev::Focus(0))); }
            return;
        }
        let now = mono_ms();
        if now >= CLICK_GRACE_UNTIL.load(Ordering::SeqCst) {
            CLICK_GRACE_UNTIL.store(now + 500, Ordering::SeqCst);
            CLICK_GRACE_IN.store(id_of(container), Ordering::SeqCst);
            if let Ok(mut q) = events_q().lock() { q.push((id_of(container), Ev::Click)); }
        }
    }

    unsafe extern "system" fn wndproc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            WM_DPICHANGED_AFTERPARENT => {
                DPI_GEN.fetch_add(1, Ordering::SeqCst);
                unsafe { DefWindowProcW(h, msg, wparam, lparam) }
            }
            WM_BP_FOCUS => {
                if is_input_off(id_of(h)) {
                    return 0;
                }
                // `bp.8` casts the 32-bit kernel HWND handle through `long` (`i32`) on Win64; zero-extend via `u32`.
                let fw = (lparam as u32) as u64;
                let back = HANDED_BACK_AT.load(Ordering::SeqCst);
                let since = mono_ms().saturating_sub(back);
                if since < 1000 && PANE_PRESS_AT.load(Ordering::SeqCst) < back {
                    if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
                        eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_focus_notice_ignored": {"frame": fw, "ms_after_hand_back": since}}));
                    }
                    return 0;
                }
                // KiCad took the keyboard on a click into its frame: a hand-in, noted in the hand-back queue, but only when a press in the pane
                // came after the last hand-back was asked for. KiCad freed from a DRC also takes the keyboard from an older queued activate and
                // says so: noted, that would have voided the hand-back's one retry and left the keys in KiCad against the person's last act
                if super::focusq::focus_notice_is_hand_in(PANE_PRESS_AT.load(Ordering::SeqCst), HANDBACK_ASKED_AT.load(Ordering::SeqCst)) { focuser::kicad(fw); }
                FOCUS_ESCAPED.store(false, Ordering::SeqCst);
                CHILD_FOCUSED.store(true, Ordering::SeqCst);
                if fw != 0 {
                    let ctid = unsafe { GetWindowThreadProcessId(hwnd(fw), null_mut()) };
                    let cur = unsafe { GetCurrentThreadId() };
                    if ctid != 0 && ctid != cur {
                        ATTACHED_TID.store(ctid as u64, Ordering::SeqCst);
                        unsafe { AttachThreadInput(cur, ctid, 1); }
                    }
                }
                if let Ok(mut q) = events_q().lock() { q.push((container_of(fw, id_of(h)), Ev::Focus(fw))); }
                0
            }
            WM_MOUSEACTIVATE => {
                let mouse_msg = ((lparam as usize) >> 16) as u32 & 0xffff;
                if matches!(mouse_msg, WM_LBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONDOWN) {
                    unsafe { handle_child_mouse_down(h, mouse_msg); }
                }
                unsafe { DefWindowProcW(h, msg, wparam, lparam) }
            }
            WM_PARENTNOTIFY => {
                let ev = (wparam & 0xffff) as u32;
                if matches!(ev, WM_LBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONDOWN) {
                    unsafe { handle_child_mouse_down(h, ev); }
                }
                unsafe { DefWindowProcW(h, msg, wparam, lparam) }
            }
            WM_BP_KEY => {
                if let Some(k) = super::reserved_chord_index(wparam) {
                    CHILD_FOCUSED.store(false, Ordering::SeqCst);
                    CLICK_GRACE_UNTIL.store(0, Ordering::SeqCst);
                    if let Ok(mut q) = events_q().lock() {
                        q.push((container_of((lparam as u32) as u64, id_of(h)), if k == "ctrl-`" { Ev::Escape } else { Ev::Key(k.to_string()) })); // i18n-ok: gpui keystroke
                    }
                }
                0
            }
            WM_HOTKEY if wparam as i32 == ESC_HOTKEY_ID => {
                CHILD_FOCUSED.store(false, Ordering::SeqCst);
                CLICK_GRACE_UNTIL.store(0, Ordering::SeqCst);
                if let Ok(mut q) = events_q().lock() { q.push((id_of(h), Ev::Escape)); }
                0
            }
            _ => unsafe { DefWindowProcW(h, msg, wparam, lparam) },
        }
    }

    fn class_name() -> &'static [u16] {
        static CLS: OnceLock<Vec<u16>> = OnceLock::new();
        CLS.get_or_init(|| {
            let mut n: Vec<u16> = "BackplaneKicadContainer".encode_utf16().chain(std::iter::once(0)).collect(); // i18n-ok: Win32 window class name
            unsafe {
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    style: 0,
                    lpfnWndProc: Some(wndproc),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: null_mut(),
                    hIcon: null_mut(),
                    hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                    // Matte surface (#0d0e10) in Win32 COLORREF (`0x00BBGGRR`)
                    hbrBackground: CreateSolidBrush(0x0010_0e0d),
                    lpszMenuName: null_mut(),
                    lpszClassName: n.as_mut_ptr(),
                    hIconSm: null_mut(),
                };
                RegisterClassExW(&wc);
            }
            n
        })
    }

    /// Ensure `WS_CLIPCHILDREN` on gpui's `parent` HWND and create (or reuse) the hidden child container HWND for `(parent, key)`.
    unsafe fn parking_parent() -> HWND {
        static P: AtomicU64 = AtomicU64::new(0);
        let cur = P.load(Ordering::SeqCst);
        if cur != 0 && unsafe { IsWindow(hwnd(cur)) } != 0 { return hwnd(cur) }
        let cls = class_name();
        let w = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                cls.as_ptr(),
                null_mut(),
                WS_POPUP | WS_CLIPCHILDREN,
                -32000, -32000, 1, 1,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if !w.is_null() { P.store(id_of(w), Ordering::SeqCst); }
        w
    }

    /// Create or reuse the `WS_CHILD` container HWND for `key`, moving it into `parent` (`SetParent` on GPUI's own thread)
    /// when `parent` changes (Pop out / Pop back in). Keeping one container per project avoids `DestroyWindow` on a closing
    /// pop-out window taking KiCad's `WS_CHILD` frames with it and keeps `bp.8`/`bp.9`'s `m_holder` valid.
    pub fn container_for(parent: u64, key: &str) -> Option<u64> {
        unsafe {
            let p = hwnd(parent);
            if p.is_null() || IsWindow(p) == 0 { return None }
            let st = GetWindowLongPtrW(p, GWL_STYLE);
            if (st & WS_CLIPCHILDREN as isize) == 0 {
                SetWindowLongPtrW(p, GWL_STYLE, st | WS_CLIPCHILDREN as isize);
            }
            if !key.is_empty() {
                if let Ok(mut map) = containers_map().lock() {
                    if let Some(&existing) = map.get(key) {
                        let eh = hwnd(existing);
                        if IsWindow(eh) != 0 {
                            if GetAncestor(eh, GA_PARENT) != p {
                                SetWindowRgn(eh, null_mut(), 0);
                                placer::cancel(id_of(eh));
                                ShowWindowAsync(eh, SW_HIDE);
                                SetParent(eh, p);
                            }
                            CHILD_FOCUSED.store(false, Ordering::SeqCst);
                            ACTIVE_CONTAINER.store(existing, Ordering::SeqCst);
                            return Some(existing);
                        }
                        map.remove(key);
                    }
                }
            }
            let cls = class_name();
            let c = CreateWindowExW(
                0,
                cls.as_ptr(),
                null_mut(),
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0, 0, super::INIT_CONTAINER_W, super::INIT_CONTAINER_H,
                p,
                null_mut(),
                null_mut(),
                null_mut(),
            );
            if c.is_null() { return None }
            let cid = id_of(c);
            if let Ok(mut set) = all_containers().lock() { set.insert(cid); }
            CHILD_FOCUSED.store(false, Ordering::SeqCst);
            ACTIVE_CONTAINER.store(cid, Ordering::SeqCst);
            if !key.is_empty() {
                if let Ok(mut map) = containers_map().lock() {
                    map.insert(key.to_string(), cid);
                }
            }
            Some(cid)
        }
    }

    /// Park `old` (when distinct from `new`) under an immortal off-screen host HWND so closing a pop-out window never destroys it.
    pub fn move_frames(old: u64, new: u64) {
        ACTIVE_CONTAINER.store(new, Ordering::SeqCst);
        if old == 0 || old == new { return }
        if let Ok(mut map) = containers_map().lock() {
            map.retain(|_, &mut v| v != old);
        }
        unsafe {
            let oh = hwnd(old);
            if !oh.is_null() && IsWindow(oh) != 0 {
                SetWindowRgn(oh, null_mut(), 0);
                placer::cancel(id_of(oh));
                ShowWindowAsync(oh, SW_HIDE);
                let park = parking_parent();
                if !park.is_null() && GetAncestor(oh, GA_PARENT) != park {
                    SetParent(oh, park);
                }
            }
        }
    }

    /// KiCad's frames that are out of its holder, each in the container of a window of its own (kicad_pane.rs `part`), and the holder it
    /// goes back into.
    static PARTS: Mutex<Vec<(u64, u64, u64)>> = Mutex::new(Vec::new());
    /// The container that `w` is in, or 0.
    fn container_above(w: HWND) -> u64 {
        let all = all_containers().lock().map(|s| s.clone()).unwrap_or_default();
        let mut at = w;
        for _ in 0..32 {
            if at.is_null() || all.contains(&id_of(at)) { break }
            at = unsafe { GetAncestor(at, GA_PARENT) };
        }
        if all.contains(&id_of(at)) { id_of(at) } else { 0 }
    }
    fn put_frame(frame: u64, to: u64) -> bool {
        let (f, t) = (hwnd(frame), hwnd(to));
        unsafe {
            if f.is_null() || t.is_null() || IsWindow(f) == 0 || IsWindow(t) == 0 || GetAncestor(f, GA_PARENT) == t { return false }
            placer::cancel(frame);
            SetParent(f, t);
        }
        true
    }
    /// KiCad's `frame` moved out of its `holder` into `container`. True when it had to be moved.
    pub fn take_frame(frame: u64, holder: u64, container: u64) -> bool {
        if !put_frame(frame, container) { return false }
        if let Ok(mut parts) = PARTS.lock() { parts.retain(|p| p.0 != frame); parts.push((frame, container, holder)); }
        true
    }
    /// KiCad's `frame` back in its `holder`, when it is anywhere else.
    pub fn give_frame(frame: u64, holder: u64) -> bool {
        if let Ok(mut parts) = PARTS.lock() { parts.retain(|p| p.0 != frame); }
        put_frame(frame, holder)
    }
    /// The container a message about `frame` is for: KiCad sends them all to the one its holder is in.
    fn container_of(frame: u64, sent_to: u64) -> u64 { PARTS.lock().ok().and_then(|p| p.iter().find(|p| p.0 == frame).map(|p| p.1)).unwrap_or(sent_to) }
    /// The keyboard is in a frame of KiCad's in another window of ours than `container`.
    pub fn focus_in_other_part(container: u64) -> bool {
        let all: Vec<u64> = all_containers().lock().map(|s| s.iter().copied().filter(|x| *x != container).collect()).unwrap_or_default();
        all.into_iter().any(|x| unsafe { in_child_focus(hwnd(x)) })
    }
    /// The one container that the input shield covers and the escape key is registered for: the last one placed, or the one the pointer
    /// went to since. True when that is `container`.
    fn made_active(container: u64) -> bool {
        let active = ACTIVE_CONTAINER.load(Ordering::SeqCst);
        if active == container { return true }
        let c = hwnd(container);
        let mut pt = POINT::default();
        let mut rc = RECT::default();
        let over = unsafe {
            GetCursorPos(&mut pt) != 0 && IsWindowVisible(c) != 0 && GetWindowRect(c, &mut rc) != 0
                && (rc.left..rc.right).contains(&pt.x) && (rc.top..rc.bottom).contains(&pt.y)
                && GetAncestor(WindowFromPoint(pt), GA_ROOT) == GetAncestor(c, GA_ROOT)
        };
        // a press that waits for its frame stays with the container it was made in
        if !over || replay_q().lock().is_ok_and(|q| q.is_some()) { return false }
        shield(active, false);
        ACTIVE_CONTAINER.store(container, Ordering::SeqCst);
        true
    }

    /// Every container this client made (`container_for`), parked ones included: what `release_holders(None)` walks.
    fn all_containers() -> &'static Mutex<HashSet<u64>> { static S: OnceLock<Mutex<HashSet<u64>>> = OnceLock::new(); S.get_or_init(Default::default) }

    /// KiCad's holder out of `container` (or out of every container, None) before anything can destroy it: a destroyed parent HWND destroys
    /// its child HWNDs, KiCad's cross-process ones too, and KiCad then dies with whatever was not saved (the lead, Nov 16; X11 the same:
    /// lane B). Each direct child of another process is hidden and made top-level (SetParent NULL): KiCad's frames live on, unseen, and the
    /// next attach puts the holder under its new container. Lane B's one rule for both platforms: release_holders runs first in destroy,
    /// in the window's close (before_exit) and in the app's quit hook.
    pub fn release_holders(container: Option<u64>) {
        // a frame in a window of its own goes with its holder
        let parts: Vec<_> = PARTS.lock().map(|p| p.iter().copied().filter(|p| container.is_none_or(|c| p.1 == c)).collect()).unwrap_or_default();
        for (frame, _, holder) in parts { give_frame(frame, holder); }
        let list: Vec<u64> = match container {
            Some(c) => vec![c],
            None => all_containers().lock().map(|s| s.iter().copied().collect()).unwrap_or_default(),
        };
        let me = std::process::id();
        for c in list {
            placer::cancel_parent(c);
            let ch = hwnd(c);
            if ch.is_null() || unsafe { IsWindow(ch) } == 0 { continue }
            let mut kids = vec![];
            let mut k = unsafe { GetWindow(ch, windows_sys::Win32::UI::WindowsAndMessaging::GW_CHILD) };
            while !k.is_null() {
                let mut pid = 0u32;
                unsafe { GetWindowThreadProcessId(k, &mut pid); }
                if pid != 0 && pid != me { kids.push(k) }
                k = unsafe { GetWindow(k, windows_sys::Win32::UI::WindowsAndMessaging::GW_HWNDNEXT) };
            }
            for k in kids {
                unsafe {
                    placer::cancel(id_of(k));
                    ShowWindowAsync(k, SW_HIDE);
                    SetParent(k, null_mut());
                }
                if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
                    eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_holder_released": {"container": c, "holder": id_of(k), "parent_now": id_of(unsafe { GetAncestor(k, GA_PARENT) })}}));
                }
            }
        }
    }

    /// Hide and park `container` without ever calling `DestroyWindow` or `SetParent(NULL)` on KiCad's cross-process child frames.
    pub fn destroy(container: u64) {
        placer::cancel_parent(container);
        unregister_escape();
        CHILD_FOCUSED.store(false, Ordering::SeqCst);
        if let Ok(mut s) = input_off_set().lock() { s.remove(&container); }
        SHIELD_STABLE.store(0, Ordering::SeqCst);
        if SHIELD_ON.swap(false, Ordering::SeqCst) {
            let s = hwnd(SHIELD.load(Ordering::SeqCst));
            if !s.is_null() && unsafe { IsWindow(s) } != 0 {
                unsafe { ShowWindowAsync(s, SW_HIDE); }
            }
        }
        if ACTIVE_CONTAINER.load(Ordering::SeqCst) == container {
            ACTIVE_CONTAINER.store(0, Ordering::SeqCst);
        }
        unsafe {
            let c = hwnd(container);
            if !c.is_null() && IsWindow(c) != 0 {
                SetWindowRgn(c, null_mut(), 0);
                ShowWindowAsync(c, SW_HIDE);
                let park = parking_parent();
                if !park.is_null() && GetAncestor(c, GA_PARENT) != park {
                    SetParent(c, park);
                }
            }
        }
    }

    /// Stock cross-process top-level adoption is never used on Windows for KiCad (fork only).
    pub fn adopt(_pid: u32, _container: u64, _toplevel: u64) -> Vec<u64> { vec![] }

    /// Adopt a standalone Win32 GUI application's main top-level window (e.g. SolidCraft) into `container`.
    /// Strips top-level window chrome, converts it to `WS_CHILD`, and reparents it under `container` so
    /// `frames(container)` and `place_shaped` manage it cleanly inside Backplane's pane.
    pub fn adopt_window(pid: u32, container: u64, toplevel: u64) -> Vec<u64> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, SW_SHOWNA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER, WS_CHILD,
            WS_EX_APPWINDOW, WS_EX_CLIENTEDGE, WS_EX_TOOLWINDOW, WS_EX_WINDOWEDGE,
        };
        if pid == 0 || container == 0 { return vec![] }
        let c = hwnd(container);
        let top = hwnd(toplevel);
        if c.is_null() || unsafe { IsWindow(c) } == 0 { return vec![] }
        struct Ctx { pid: u32, container: HWND, toplevel: HWND, found: Vec<HWND> }
        unsafe extern "system" fn cb(w: HWND, l: LPARAM) -> i32 {
            let ctx = unsafe { &mut *(l as *mut Ctx) };
            if w == ctx.container || w == ctx.toplevel { return 1 }
            let mut wpid = 0u32;
            unsafe { GetWindowThreadProcessId(w, &mut wpid); }
            if wpid != ctx.pid { return 1 }
            let st = unsafe { GetWindowLongPtrW(w, GWL_STYLE) } as u32;
            if (st & WS_CHILD) != 0 { return 1 }
            if !unsafe { GetWindow(w, GW_OWNER) }.is_null() { return 1 }
            let ex = unsafe { GetWindowLongPtrW(w, GWL_EXSTYLE) } as u32;
            if (ex & WS_EX_TOOLWINDOW) != 0 { return 1 }
            let mut cls = [0u16; 64];
            let cn = unsafe { GetClassNameW(w, cls.as_mut_ptr(), cls.len() as i32) }.max(0) as usize;
            let cls_s = String::from_utf16_lossy(&cls[..cn]);
            if matches!(cls_s.as_str(), "IME" | "MSCTFIME UI" | "Default IME" | "GDI+ Hook Window Class" | "CicMarshalWndClass") { // i18n-ok: Win32 IME / GDI+ system window class names
                return 1;
            }
            let mut title_buf = [0u16; 256];
            let tn = unsafe { InternalGetWindowText(w, title_buf.as_mut_ptr(), title_buf.len() as i32) }.max(0) as usize;
            let title = String::from_utf16_lossy(&title_buf[..tn]);
            let mut r = RECT::default();
            let has_rect = unsafe { GetWindowRect(w, &mut r) } != 0;
            let (rw, rh) = if has_rect { (r.right - r.left, r.bottom - r.top) } else { (0, 0) };
            let vis = unsafe { IsWindowVisible(w) } != 0;
            let looks_main = !title.trim().is_empty() && (vis || (rw >= 120 && rh >= 120) || title.to_ascii_lowercase().contains("solidcraft"));
            if looks_main {
                ctx.found.push(w);
            }
            1
        }
        let mut ctx = Ctx { pid, container: c, toplevel: top, found: Vec::new() };
        unsafe { EnumWindows(Some(cb), &mut ctx as *mut Ctx as LPARAM); }
        let mut cr = RECT::default();
        let (cw, ch) = if unsafe { GetWindowRect(c, &mut cr) } != 0 {
            ((cr.right - cr.left).max(100), (cr.bottom - cr.top).max(100))
        } else {
            (super::INIT_CONTAINER_W, super::INIT_CONTAINER_H)
        };
        let mut took = Vec::new();
        for w in ctx.found {
            unsafe {
                let st = GetWindowLongPtrW(w, GWL_STYLE) as u32;
                let new_st = super::adopted_child_style(st);
                SetWindowLongPtrW(w, GWL_STYLE, new_st as isize);
                let ex = GetWindowLongPtrW(w, GWL_EXSTYLE) as u32;
                let new_ex = ex & !(WS_EX_APPWINDOW | WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE);
                SetWindowLongPtrW(w, GWL_EXSTYLE, new_ex as isize);
                SetParent(w, c);
                if GetAncestor(w, GA_PARENT) != c {
                    SetWindowLongPtrW(w, GWL_STYLE, st as isize);
                    SetWindowLongPtrW(w, GWL_EXSTYLE, ex as isize);
                    continue;
                }
                // Route through `placer::set_pos` without `SWP_ASYNCWINDOWPOS` so the dedicated background placer thread
                // applies `(0, 0, cw, ch)` + `SWP_FRAMECHANGED` synchronously on the child without blocking GPUI's UI thread
                // or letting cross-process async placement be dropped/overridden by pre-reparent desktop coordinates.
                placer::set_pos(
                    id_of(w),
                    0,
                    0,
                    0,
                    cw,
                    ch,
                    SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE,
                    container,
                );
                ShowWindowAsync(w, SW_SHOWNA);
                took.push(id_of(w));
            }
        }
        took
    }
    /// The titles of KiCad's own dialogs on screen now (`floating_dialog`: captioned, non-child, visible top-levels of `pid`, not one parked
    /// off-screen), the one in front last. Windows has no X11 transient-for to read, and a runtime without `embed-dialog-events` posts no
    /// ET_DIALOG_OPENED: the pane tells the hub these (`editor.kicad.dialogs`), so a modal box (no GPU: "Could not use OpenGL, falling back
    /// to software rendering", bp.10 to bp.13 batch 14, rel016 Nov 16) is said in the strip ("KiCad is asking: ...") and KiCad, whose modal
    /// loop leaves pings unanswered, is not called "not responding". Placement stays `dialogs`' (owned by Backplane's window, centred).
    pub fn centre_dialogs(pid: u32, _over: R) -> Vec<String> {
        if pid == 0 { return vec![] }
        struct Ctx { pid: u32, out: Vec<String> }
        unsafe extern "system" fn cb(w: HWND, l: LPARAM) -> i32 {
            let ctx = unsafe { &mut *(l as *mut Ctx) };
            let mut wpid = 0u32;
            unsafe { GetWindowThreadProcessId(w, &mut wpid); }
            if wpid != ctx.pid || unsafe { IsWindowVisible(w) } == 0 { return 1 }
            let st = unsafe { GetWindowLongPtrW(w, GWL_STYLE) } as u32;
            let mut cls = [0u16; 64];
            let cn = unsafe { GetClassNameW(w, cls.as_mut_ptr(), cls.len() as i32) }.max(0) as usize;
            if !super::floating_dialog(st, &String::from_utf16_lossy(&cls[..cn])) { return 1 }
            let mut r = RECT::default();
            if unsafe { GetWindowRect(w, &mut r) } != 0 && (r.left <= -10000 || r.top <= -10000) { return 1 }
            let mut t = [0u16; 256];
            let n = unsafe { InternalGetWindowText(w, t.as_mut_ptr(), t.len() as i32) }.max(0) as usize;
            let title = String::from_utf16_lossy(&t[..n]);
            if !title.trim().is_empty() { ctx.out.push(title) }
            1
        }
        let mut ctx = Ctx { pid, out: vec![] };
        unsafe { EnumWindows(Some(cb), &mut ctx as *mut Ctx as LPARAM); }
        ctx.out.reverse(); // EnumWindows goes front to back: the one in front last, as the pane reads it
        ctx.out
    }
    /// Windows: the dialogs' activation is Windows' own (its foreground rules; the F5 guards), never this.
    pub fn take_new_dialogs() -> Vec<u64> { vec![] }
    pub fn activate(_w: u64) {}
    pub fn open_dialogs(_pid: u32) -> Vec<u64> { vec![] }

    /// Own and centre primary floating KiCad dialogs (`floating_dialog`: captioned, non-child top-levels of `pid`, never menus or tooltips)
    /// over Backplane's `toplevel` HWND asynchronously, leaving nested modal dialogs owned by another visible dialog untouched (#1801).
    pub fn dialogs(pid: u32, container: u64, toplevel: u64) {
        if pid == 0 || toplevel == 0 { return }
        struct Ctx { pid: u32, container: HWND, toplevel: HWND }
        unsafe extern "system" fn cb(w: HWND, l: LPARAM) -> i32 {
            let ctx = unsafe { &*(l as *const Ctx) };
            if w == ctx.toplevel || w == ctx.container { return 1 }
            let mut wpid = 0u32;
            unsafe { GetWindowThreadProcessId(w, &mut wpid); }
            if wpid != ctx.pid { return 1 }
            if unsafe { IsWindowVisible(w) } == 0 { return 1 }
            let st = unsafe { GetWindowLongPtrW(w, GWL_STYLE) } as u32;
            let mut cls = [0u16; 64];
            let cn = unsafe { GetClassNameW(w, cls.as_mut_ptr(), cls.len() as i32) }.max(0) as usize;
            if !super::floating_dialog(st, &String::from_utf16_lossy(&cls[..cn])) { return 1 }
            let mut dr = RECT::default();
            if unsafe { GetWindowRect(w, &mut dr) } != 0 && (dr.left <= -super::MAX_COORD || dr.top <= -super::MAX_COORD) {
                return 1;
            }
            let mut owners = Vec::new();
            let mut cur = unsafe { GetWindow(w, GW_OWNER) };
            for _ in 0..16 {
                if cur.is_null() || cur == w { break }
                let cid = id_of(cur);
                if owners.iter().any(|o: &super::OwnerNode| o.hwnd == cid) { break }
                let mut opid = 0u32;
                unsafe { GetWindowThreadProcessId(cur, &mut opid); }
                let same_pid = opid == ctx.pid;
                let visible_floating_dialog = if same_pid && unsafe { IsWindowVisible(cur) } != 0 {
                    let ost = unsafe { GetWindowLongPtrW(cur, GWL_STYLE) } as u32;
                    let mut ocls = [0u16; 64];
                    let ocn = unsafe { GetClassNameW(cur, ocls.as_mut_ptr(), ocls.len() as i32) }.max(0) as usize;
                    let mut orc = RECT::default();
                    let on_screen = unsafe { GetWindowRect(cur, &mut orc) } == 0
                        || (orc.left > -super::MAX_COORD && orc.top > -super::MAX_COORD);
                    on_screen && super::floating_dialog(ost, &String::from_utf16_lossy(&ocls[..ocn]))
                } else {
                    false
                };
                owners.push(super::OwnerNode { hwnd: cid, same_pid, visible_floating_dialog });
                if cur == ctx.toplevel { break }
                cur = unsafe { GetWindow(cur, GW_OWNER) };
            }
            match super::dialog_owner_action(id_of(ctx.toplevel), &owners) {
                super::DialogOwnerAction::LeaveNested => return 1,
                super::DialogOwnerAction::ReownAndCenter => {
                    unsafe { SetWindowLongPtrW(w, GWLP_HWNDPARENT, ctx.toplevel as isize); }
                }
                super::DialogOwnerAction::KeepOwnerAndCenter => {}
            }
            let wid = id_of(w);
            let first_seen = centered_dialogs().lock().map_or(false, |mut s| s.insert(wid));
            if first_seen {
                let mut tr = RECT::default();
                if unsafe { GetWindowRect(ctx.toplevel, &mut tr) != 0 && GetWindowRect(w, &mut dr) != 0 } {
                    if let Some((x, y)) = super::dialog_center_pos((tr.left, tr.top, tr.right, tr.bottom), (dr.left, dr.top, dr.right, dr.bottom)) {
                        placer::set_pos(id_of(w), 0, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS, 0);
                    }
                }
            }
            1
        }
        let ctx = Ctx { pid, container: hwnd(container), toplevel: hwnd(toplevel) };
        unsafe { EnumWindows(Some(cb), &ctx as *const Ctx as LPARAM); }
        if let Ok(mut set) = centered_dialogs().lock() {
            set.retain(|&wid| unsafe { IsWindow(hwnd(wid)) != 0 && IsWindowVisible(hwnd(wid)) != 0 });
        }
    }

    /// `WS_CHILD` frames inside `container` (direct children on bp.8/bp.9, or children of KiCad's `BackplaneKiCadEmbedHolder` on bp.11+),
    /// reading titles via `InternalGetWindowText` (kernel read, never sends `WM_GETTEXT`).
    pub fn frames(container: u64) -> Vec<Frame> {
        let c = hwnd(container);
        if c.is_null() || unsafe { IsWindow(c) } == 0 { return vec![] }
        struct Ctx { parent: HWND, holders: Vec<HWND>, out: Vec<Frame> }
        unsafe extern "system" fn cb(w: HWND, l: LPARAM) -> i32 {
            let ctx = unsafe { &mut *(l as *mut Ctx) };
            let p = unsafe { GetAncestor(w, GA_PARENT) };
            if p == ctx.parent {
                let mut cls = [0u16; 64];
                let cn = unsafe { GetClassNameW(w, cls.as_mut_ptr(), cls.len() as i32) };
                if cn > 0 && String::from_utf16_lossy(&cls[..cn as usize]) == "BackplaneKiCadEmbedHolder" { // i18n-ok: Win32 window class name
                    ctx.holders.push(w);
                    return 1;
                }
            } else if !ctx.holders.contains(&p) {
                return 1;
            }
            let mut buf = [0u16; 512];
            let n = unsafe { InternalGetWindowText(w, buf.as_mut_ptr(), buf.len() as i32) };
            let t = if n > 0 { String::from_utf16_lossy(&buf[..n as usize]) } else { String::new() };
            ctx.out.push(Frame { window: id_of(w), kind: super::kind_of_title(&t), title: t });
            1
        }
        let mut ctx = Ctx { parent: c, holders: Vec::new(), out: Vec::new() };
        unsafe { EnumChildWindows(c, Some(cb), &mut ctx as *mut Ctx as LPARAM); }
        ctx.out
    }

    /// Position/size/show `container` and its child frames strictly via `SWP_ASYNCWINDOWPOS` and `ShowWindowAsync`.
    /// bp.9's local map: toggle `SW_SHOWNA`/`SW_HIDE` asynchronously on frames KiCad has already shown once (`mine`).
    pub fn place_local(container: u64, r: Option<R>, show: Option<u64>, mine: &[u64], last_root: &mut (i32, i32)) {
        place(container, r, show, Some(mine), last_root);
        if r.is_none() { return }
        for &k in mine {
            let kh = hwnd(k);
            if !kh.is_null() && unsafe { IsWindow(kh) } != 0 {
                if Some(k) != show { placer::cancel(k); }
                unsafe { ShowWindowAsync(kh, if Some(k) == show { SW_SHOWNA } else { SW_HIDE }); }
            }
        }
    }
    /// Direct `BackplaneKiCadEmbedHolder` child HWNDs inside `container` (kept synced to `(0, 0, w, h)` on resize/DPI changes).
    fn holders_in(container: u64) -> Vec<u64> {
        let c = hwnd(container);
        if c.is_null() || unsafe { IsWindow(c) } == 0 { return vec![] }
        let mut out = Vec::new();
        let mut k = unsafe { GetWindow(c, GW_CHILD) };
        while !k.is_null() {
            let mut cls = [0u16; 64];
            let cn = unsafe { GetClassNameW(k, cls.as_mut_ptr(), cls.len() as i32) };
            if cn > 0 && String::from_utf16_lossy(&cls[..cn as usize]) == "BackplaneKiCadEmbedHolder" { // i18n-ok: Win32 window class name
                out.push(id_of(k));
            }
            k = unsafe { GetWindow(k, windows_sys::Win32::UI::WindowsAndMessaging::GW_HWNDNEXT) };
        }
        out
    }

    pub fn place(container: u64, r: Option<R>, show: Option<u64>, managed: Option<&[u64]>, last_root: &mut (i32, i32)) {
        let c = hwnd(container);
        if c.is_null() || unsafe { IsWindow(c) } == 0 { return }
        ACTIVE_CONTAINER.store(container, Ordering::SeqCst);
        let Some(r) = r.and_then(super::sane_rect) else {
            unsafe { ShowWindowAsync(c, SW_HIDE); }
            if SHIELD_ON.load(Ordering::SeqCst) {
                unsafe { ShowWindowAsync(hwnd(SHIELD.load(Ordering::SeqCst)), SW_HIDE); }
            }
            return;
        };
        let (w, h) = (r.w.max(1), r.h.max(1));
        unsafe {
            SetWindowPos(c, null_mut(), r.x, r.y, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS);
            for holder in holders_in(container) {
                placer::set_pos(holder, 0, 0, 0, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS, container);
            }
            for f in frames(container) {
                if managed.map_or(false, |m| !m.contains(&f.window)) { continue }
                let kh = hwnd(f.window);
                if Some(f.window) == show {
                    placer::set_pos(f.window, 0, 0, 0, w, h, SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS, container);
                    if managed.is_none() { ShowWindowAsync(kh, SW_SHOWNA); }
                } else if managed.is_none() {
                    placer::cancel(f.window);
                    ShowWindowAsync(kh, SW_HIDE);
                }
            }
            ShowWindowAsync(c, if show.is_some() { SW_SHOWNA } else { SW_HIDE });
            if show.is_some() { shield_follow(c); } else if SHIELD_ON.load(Ordering::SeqCst) { ShowWindowAsync(hwnd(SHIELD.load(Ordering::SeqCst)), SW_HIDE); }
            let mut rc = RECT::default();
            if GetWindowRect(c, &mut rc) != 0 { *last_root = (rc.left, rc.top); }
        }
    }

    /// Keep `show` (and its `BackplaneKiCadEmbedHolder`) sized to `(0, 0, w, h)` asynchronously (e.g. right after KiCad's `ShowFrame` reveals a frame at its default size or after a Per-Monitor V2 DPI change).
    pub fn sync_root(container: u64, r: R, show: u64, last_root: &mut (i32, i32)) {
        let Some(r) = super::sane_rect(r) else { return };
        let (c, s) = (hwnd(container), hwnd(show));
        if c.is_null() || s.is_null() { return }
        let (w, h) = (r.w.max(1), r.h.max(1));
        unsafe {
            for holder in holders_in(container) {
                if let Some((hr, _)) = geometry(holder) {
                    if (hr.x, hr.y, hr.w, hr.h) != (0, 0, w, h) {
                        placer::set_pos(holder, 0, 0, 0, w, h, SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS, container);
                    }
                }
            }
            if IsWindowVisible(s) != 0 {
                if let Some((sr, _)) = geometry(show) {
                    let st = GetWindowLongPtrW(s, GWL_STYLE) as u32;
                    if super::child_needs_resync(sr, w, h, st) {
                        placer::set_pos(
                            show,
                            0,
                            0,
                            0,
                            w,
                            h,
                            windows_sys::Win32::UI::WindowsAndMessaging::SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE,
                            container,
                        );
                    }
                }
            }
            let mut rc = RECT::default();
            if GetWindowRect(c, &mut rc) != 0 { *last_root = (rc.left, rc.top); }
        }
    }

    /// Punch overlay holes in `container` using `SetWindowRgn` (system owns the region handle once `SetWindowRgn` succeeds).
    pub fn holes(container: u64, keep: Option<&[R]>) {
        let c = hwnd(container);
        if c.is_null() || unsafe { IsWindow(c) } == 0 { return }
        unsafe {
            match keep {
                None => { SetWindowRgn(c, null_mut(), 1); }
                Some(rs) => {
                    let acc = CreateRectRgn(0, 0, 0, 0);
                    if acc.is_null() { return }
                    for r in rs {
                        let tmp = CreateRectRgn(r.x, r.y, r.x + r.w.max(0), r.y + r.h.max(0));
                        if !tmp.is_null() {
                            CombineRgn(acc, acc, tmp, RGN_OR);
                            DeleteObject(tmp);
                        }
                    }
                    if SetWindowRgn(c, acc, 1) == 0 {
                        DeleteObject(acc);
                    }
                }
            }
            shield_follow(c);
        }
    }

    unsafe fn focus_target_in_frame(frame: HWND) -> HWND {
        struct Best { best: HWND, area: i64 }
        unsafe extern "system" fn cb(w: HWND, l: LPARAM) -> i32 {
            let b = unsafe { &mut *(l as *mut Best) };
            if unsafe { IsWindowVisible(w) } == 0 { return 1 }
            // Pick the largest visible leaf child HWND (the GAL / 3D canvas), never an AUI container wxPanel
            // whose wxControlContainer redirects WM_SETFOCUS to its first toolbar Edit box.
            if !unsafe { GetWindow(w, GW_CHILD) }.is_null() { return 1 }
            let mut rc = RECT::default();
            if unsafe { GetWindowRect(w, &mut rc) } != 0 {
                let area = ((rc.right - rc.left).max(0) as i64) * ((rc.bottom - rc.top).max(0) as i64);
                if area > b.area { b.best = w; b.area = area; }
            }
            1
        }
        let mut best = Best { best: frame, area: 0 };
        unsafe { EnumChildWindows(frame, Some(cb), &mut best as *mut Best as LPARAM); }
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) } != 0 {
            let hit = unsafe { WindowFromPoint(pt) };
            if !hit.is_null() && hit != frame && unsafe { IsChild(frame, hit) } != 0 {
                let mut cls = [0u16; 64];
                let n = unsafe { GetClassNameW(hit, cls.as_mut_ptr(), cls.len() as i32) };
                if n > 0 {
                    let name = String::from_utf16_lossy(&cls[..n as usize]);
                    if name.eq_ignore_ascii_case("Edit") || name.eq_ignore_ascii_case("ComboBox") { // i18n-ok: Win32 window class name
                        return hit;
                    }
                }
            }
        }
        best.best
    }

    /// Focus `w` without ever making a synchronous Win32 call into KiCad's thread:
    /// - When `w` is KiCad's child frame (`target_tid != cur`), attach the foreground input queue and `PostMessageW(target, WM_ACTIVATE, 1, 0)`
    ///   so `DefWindowProcW` on KiCad's own UI thread calls `::SetFocus` directly on the clicked canvas/control asynchronously. Posted before
    ///   the frame is visible it is lost (the pane re-posts it once shown: kicad_pane `refocus`).
    /// - When `w` is gpui's top-level window (`target_tid == cur`), detach thread input queues first so `SetFocus(h)` never sends synchronous
    ///   `WM_KILLFOCUS` into KiCad (staying instant even when KiCad is `NtSuspendProcess`-frozen and preserving KiCad's `m_lostFocus` state).
    #[track_caller]
    pub fn focus(w: u64) { focus_with(w, false) }
    /// An explicit hand-back to gpui's window (Ctrl+` or another host chord pressed in KiCad, also while KiCad is frozen):
    /// as `focus`, and the host window is activated too. KiCad's frame can be the active foreground window, where `SetFocus`
    /// alone moves only our background queue's focus and the keys keep going to KiCad. Never used for the reclaims of an
    /// opening or a pointer leaving the pane: activating there took the foreground from the editor just opened.
    /// F5: the foreground window when it is one of KiCad's (`frame`'s process) that nobody can see: hidden, or parked
    /// off-screen (a pre-warmed editor: wx-shown, natively unmapped at -30000). Its id and title. A visible KiCad popup
    /// or dialog never matches. Window-state reads only, no message to KiCad.
    pub fn invisible_kicad_foreground(frame: u64) -> Option<(u64, String)> {
        unsafe {
            let fg = GetForegroundWindow();
            let f = hwnd(frame);
            if fg.is_null() || f.is_null() || fg == f || IsChild(fg, f) != 0 || IsChild(f, fg) != 0 { return None }
            let (mut a, mut b) = (0u32, 0u32);
            GetWindowThreadProcessId(fg, &mut a);
            GetWindowThreadProcessId(f, &mut b);
            if a == 0 || a != b { return None }
            let mut rc = RECT::default();
            let off = GetWindowRect(fg, &mut rc) != 0 && (rc.right <= -10000 || rc.bottom <= -10000);
            if IsWindowVisible(fg) != 0 && !off { return None }
            let mut t = [0u16; 160];
            let n = InternalGetWindowText(fg, t.as_mut_ptr(), t.len() as i32);
            let title = String::from_utf16_lossy(&t[..n.max(0) as usize]);
            // a window owned by the shown editor's window tree (its dialogs, including nested modal dialogs such as
            // Footprint Properties -> Select 3D Model, before they are on screen) is the editor's, not a stray
            // (steal_key on 6700963e18, Nov 15: the guard took the keys back over it). A pre-warmed frame is never owned by the shown one.
            let owner = GetWindow(fg, GW_OWNER);
            let frame_root = GetAncestor(f, GA_ROOT);
            let owner_root = if owner.is_null() { null_mut() } else { GetAncestor(owner, GA_ROOT) };
            let mut owned_by_shown = false;
            let mut cur = owner;
            for _ in 0..16 {
                if cur.is_null() || cur == fg { break }
                let cur_root = GetAncestor(cur, GA_ROOT);
                if cur == f || IsChild(f, cur) != 0 || cur_root == frame_root || cur == frame_root {
                    owned_by_shown = true;
                    break;
                }
                cur = GetWindow(cur, GW_OWNER);
            }
            if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
                let mut cls = [0u16; 64];
                let cn = GetClassNameW(fg, cls.as_mut_ptr(), cls.len() as i32).max(0) as usize;
                eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_stray_candidate": {"window": id_of(fg), "title": title, "class": String::from_utf16_lossy(&cls[..cn]),
                    "visible": IsWindowVisible(fg) != 0, "rect": [rc.left, rc.top, rc.right, rc.bottom], "owner": id_of(owner), "owner_root": id_of(owner_root),
                    "frame_root": id_of(frame_root), "owned_by_shown": owned_by_shown}}));
            }
            if owned_by_shown && std::env::var("BP_TEST_GUARD_OLD").map_or(true, |v| v != "1") { return None }
            Some((id_of(fg), title))
        }
    }
    #[track_caller]
    pub fn hand_back(w: u64) { HANDED_BACK_AT.store(mono_ms().max(1), Ordering::SeqCst); focus_with(w, true) }
    /// After the popped-out window was closed by its X: it is gone and Windows has made Backplane's main window the
    /// foreground (the activation that otherwise takes the keys back from a hand-in made before it)
    /// Backplane's window in front with no window of its thread holding the keyboard (`GetGUIThreadInfo`: no focus): typed keys
    /// went nowhere. Seen on Windows after Ctrl+K from KiCad and a jump to a thread without the editor (the editor's window hidden
    /// with the focus last inside it, bp-win Nov 16, 4 of 5): the keyboard to Backplane's own window. Never while KiCad has it.
    pub fn keep_focus(top: u64) -> bool {
        unsafe {
            let h = hwnd(top);
            if h.is_null() || GetForegroundWindow() != h { return false }
            let mut gti = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..std::mem::zeroed() };
            if GetGUIThreadInfo(GetWindowThreadProcessId(h, null_mut()), &mut gti) == 0 || !gti.hwndFocus.is_null() { return false }
            SetFocus(h);
            if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
                eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_focus_restored": {"window": top, "why": "foreground with no focus"}}));
            }
            true
        }
    }
    pub fn activated_after_close(main: u64, popped: u64) -> bool {
        unsafe { IsWindow(hwnd(popped)) == 0 && GetForegroundWindow() == hwnd(main) }
    }
    /// Whether `frame` and `container` are both visible (each with every ancestor): a read of window state, no message to KiCad.
    pub fn frame_visible(container: u64, frame: u64) -> bool {
        let (c, f) = (hwnd(container), hwnd(frame));
        !c.is_null() && !f.is_null() && unsafe { IsWindowVisible(c) != 0 && IsWindowVisible(f) != 0 }
    }
    #[track_caller]
    fn focus_with(w: u64, activate: bool) {
        let h = hwnd(w);
        if h.is_null() { return }
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
            eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_focus_call": {"window": w, "hand_back": activate, "at": std::panic::Location::caller().to_string()}}));
        }
        unsafe {
            let cur = GetCurrentThreadId();
            let target_tid = GetWindowThreadProcessId(h, null_mut());
            if target_tid != 0 && target_tid != cur {
                if let Ok(mut set) = handed_in().lock() { set.insert(w); }
                // the hand-in noted first: a hand-back worker returning now records nothing and pulls nothing (focusq)
                let target = focus_target_in_frame(h);
                focuser::kicad(target as usize as u64);
                FOCUS_ESCAPED.store(false, Ordering::SeqCst);
                CHILD_FOCUSED.store(true, Ordering::SeqCst);
                CLICK_GRACE_UNTIL.store(mono_ms() + 500, Ordering::SeqCst);
                CLICK_GRACE_IN.store(container_above(h), Ordering::SeqCst);
                ATTACHED_TID.store(target_tid as u64, Ordering::SeqCst);
                AttachThreadInput(cur, target_tid, 1);
                PostMessageW(target, WM_ACTIVATE, 1, 0);
                return;
            }
            CHILD_FOCUSED.store(false, Ordering::SeqCst);
            CLICK_GRACE_UNTIL.store(0, Ordering::SeqCst);
            let prev_tid = ATTACHED_TID.swap(0, Ordering::SeqCst) as u32;
            if prev_tid != 0 && prev_tid != cur {
                AttachThreadInput(prev_tid, cur, 0);
                AttachThreadInput(cur, prev_tid, 0);
            }
            let mut gti = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..std::mem::zeroed() };
            if GetGUIThreadInfo(0, &mut gti) != 0 && !gti.hwndFocus.is_null() {
                let focus_tid = GetWindowThreadProcessId(gti.hwndFocus, null_mut());
                if focus_tid != 0 && focus_tid != cur {
                    AttachThreadInput(focus_tid, cur, 0);
                    AttachThreadInput(cur, focus_tid, 0);
                }
            }
            // #1403: SetFocus (and, for an explicit hand-back, SetForegroundWindow: after detaching, never a foreign HWND) by the focus worker:
            // it waits for KiCad's UI thread when KiCad is busy (its DRC), and Backplane's never does
            focuser::ours(w, activate, cur);
        }
    }

    pub fn conn_fd() -> Option<i32> { None }
    /// Suppress KiCad container input while Backplane holds exclusive input (PR #2600 comment-bar / palette lend).
    /// Keeps the container painted behind the transparent input shield (matching X11 `shape::SK::INPUT`), dropping
    /// stray clicks in `shield_proc` and suppressing `WM_BP_FOCUS` so KiCad cannot activate or steal composer focus.
    pub fn input_off(container: u64, off: bool) {
        if let Ok(mut s) = input_off_set().lock() {
            if off { s.insert(container); } else { s.remove(&container); }
        }
        if off {
            if let Ok(mut rq) = replay_q().lock() { *rq = None; }
            shield_set(container, true);
        }
    }
    /// Whether the ';' key (VK_OEM_1 on a US layout) is down now: the comment chord held.
    pub fn semicolon_held() -> Option<bool> { Some(unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0xBA) } as u16 & 0x8000 != 0) }
    /// Whether keyboard focus in the foreground thread currently belongs to a window of process `pid` (e.g. a floating KiCad dialog).
    /// Read-only kernel query: never sends synchronous messages to KiCad's UI thread.
    pub fn focus_in_pid(pid: u32) -> bool {
        if pid == 0 { return false }
        unsafe {
            let mut gti = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..std::mem::zeroed() };
            if GetGUIThreadInfo(0, &mut gti) == 0 || gti.hwndFocus.is_null() { return false }
            let mut fpid = 0u32;
            GetWindowThreadProcessId(gti.hwndFocus, &mut fpid);
            fpid == pid
        }
    }
    /// Whether keyboard focus in the active foreground queue is inside `container`.
    pub fn has_focus(container: u64) -> bool {
        if FOCUS_ESCAPED.load(Ordering::SeqCst) { return false }
        let c = hwnd(container);
        if c.is_null() || unsafe { IsWindow(c) } == 0 { return false }
        unsafe {
            if in_child_focus(c) {
                // only during a frame's cold construction: a frame Backplane has handed the keys to is past it
                let mut gti = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..std::mem::zeroed() };
                let focused = if GetGUIThreadInfo(0, &mut gti) != 0 { gti.hwndFocus } else { null_mut() };
                let handed = handed_in().lock().map(|set| frames(container).iter().any(|f| set.contains(&f.window)
                    && (hwnd(f.window) == focused || IsChild(hwnd(f.window), focused) != 0))).unwrap_or(false);
                // a frame nobody can see (a pre-warmed editor, hidden or parked off-screen) that took the focus: reclaiming it to
                // gpui's window while KiCad had the keys gave Backplane KiCad's keys with nobody clicking (runs S9o, E14:
                // native_child focus(top) right after the F5 guard's re-post)
                let in_unseen_frame = frames(container).iter().map(|f| hwnd(f.window)).any(|fw| {
                    (fw == focused || IsChild(fw, focused) != 0) && {
                        let mut rc = RECT::default();
                        IsWindowVisible(fw) == 0 || (GetWindowRect(fw, &mut rc) != 0 && (rc.right <= -10000 || rc.bottom <= -10000))
                    }
                });
                // by who had the keys before the steal (the pane's view, noted each tick): Backplane had them -> the reclaim
                // gives them back to Backplane, as it always did; the shown editor had them -> no reclaim, the F5 guard
                // re-posts the hand-in to it
                let kicad_had_them = PANE_KEYS.load(Ordering::SeqCst);
                if !CHILD_FOCUSED.load(Ordering::SeqCst) && !handed && !(in_unseen_frame && kicad_had_them) {
                    // wxMSW calls ::SetFocus(canvasHwnd) during cold frame construction even when ShowFrame(focus=false);
                    // reclaim focus back to GPUI's top-level HWND so opening an editor never steals the keyboard before a click.
                    let top = GetAncestor(c, GA_PARENT);
                    if !top.is_null() { focus(id_of(top)); }
                    return false;
                }
                return true;
            }
            if CHILD_FOCUSED.load(Ordering::SeqCst) && mono_ms() < CLICK_GRACE_UNTIL.load(Ordering::SeqCst) && CLICK_GRACE_IN.load(Ordering::SeqCst) == container {
                return true;
            }
            let mut gti = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..std::mem::zeroed() };
            if GetGUIThreadInfo(0, &mut gti) != 0 {
                let top = GetAncestor(c, GA_PARENT);
                if !top.is_null() && gti.hwndFocus == top {
                    CHILD_FOCUSED.store(false, Ordering::SeqCst);
                }
            }
            false
        }
    }
    /// Strict live foreground focus check for placement decisions: unlike `has_focus`, never returns
    /// true on `CLICK_GRACE_UNTIL` when the foreground queue's focus is outside `container`, and does
    /// not perform `has_focus`'s cold-construction reclaim side effect.
    pub fn has_live_focus(container: u64) -> bool {
        if FOCUS_ESCAPED.load(Ordering::SeqCst) { return false }
        let c = hwnd(container);
        if c.is_null() || unsafe { IsWindow(c) } == 0 { return false }
        unsafe { in_child_focus(c) }
    }

    /// Windows: the press handler reads the window under the pointer already (WindowFromPoint); never so here.
    pub fn pointer_on_other_window(_w: u64) -> bool { false }
    /// When a mouse button is down inside Backplane's top-level window outside `container` (including inside a `SetWindowRgn` hole),
    /// return `Some(false)` so gpui reclaims keyboard focus. Left/middle clicks inside `container` return `Some(true)`; dialogs stay untouched.
    pub fn button_over(_top: u64, _container: u64, w: u64) -> Option<bool> {
        unsafe {
            let l_or_m = [0x01, 0x04].iter().any(|k| (GetAsyncKeyState(*k) as u16 & 0x8000) != 0);
            let r_down = (GetAsyncKeyState(0x02) as u16 & 0x8000) != 0;
            if !l_or_m && !r_down { return None }
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt) == 0 { return None }
            let hit = WindowFromPoint(pt);
            if hit.is_null() { return None }
            let top = GetAncestor(hwnd(w), GA_ROOT);
            if top.is_null() { return None }
            let mut c = GetAncestor(hwnd(w), GA_PARENT);
            while !c.is_null() && c != top {
                let next = GetAncestor(c, GA_PARENT);
                if next == top { break }
                c = next;
            }
            if c.is_null() || c == top { return None }
            let in_cont = hit == c || IsChild(c, hit) != 0;
            let in_top = hit == top || IsChild(top, hit) != 0;
            if in_cont {
                if l_or_m { Some(true) } else { None }
            } else if in_top {
                BACKPLANE_PRESS_AT.store(mono_ms(), Ordering::SeqCst);
                CHILD_FOCUSED.store(false, Ordering::SeqCst);
                CLICK_GRACE_UNTIL.store(0, Ordering::SeqCst);
                Some(false)
            } else {
                None
            }
        }
    }

    pub fn grab_click(_container: u64, _on: bool) {}
    /// F3: while Backplane has the keys, a never-painting input shield over the pane (a child of Backplane's own top-level,
    /// on its own thread, above the KiCad container, with the container's holes). A click on the pane then lands on
    /// Backplane's own window, so Backplane keeps the foreground by construction (a click on KiCad's window left no foreground
    /// window, runs F1/Hc: Windows dropped activation at the press, and SetForegroundWindow from Backplane was refused,
    /// run Hd); the shield hides itself and the pane hands KiCad the keys. It never touches KiCad's thread. Stage 1: that
    /// first click is consumed (it gives the keys; it does not reach KiCad).
    static SHIELD: AtomicU64 = AtomicU64::new(0);
    static SHIELD_ON: AtomicBool = AtomicBool::new(false);
    fn shield_class() -> &'static [u16] {
        static CLS: OnceLock<Vec<u16>> = OnceLock::new();
        CLS.get_or_init(|| {
            let mut n: Vec<u16> = "BackplaneKicadShield".encode_utf16().chain(std::iter::once(0)).collect(); // i18n-ok: Win32 window class name
            unsafe {
                let wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, style: 0, lpfnWndProc: Some(shield_proc), cbClsExtra: 0,
                    cbWndExtra: 0, hInstance: null_mut(), hIcon: null_mut(), hCursor: LoadCursorW(null_mut(), IDC_ARROW), hbrBackground: null_mut(),
                    lpszMenuName: null_mut(), lpszClassName: n.as_mut_ptr(), hIconSm: null_mut() };
                RegisterClassExW(&wc);
            }
            n
        })
    }
    unsafe extern "system" fn shield_proc(h: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        use windows_sys::Win32::UI::WindowsAndMessaging::{WM_PAINT, WM_ERASEBKGND};
        match msg {
            WM_LBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONDOWN => {
                // While Backplane holds exclusive input (`input_off`), absorb stray clicks over the painted KiCad canvas
                // without hiding the shield or activating KiCad's cross-process HWND (PR #2600 parity).
                let active_c = ACTIVE_CONTAINER.load(Ordering::SeqCst);
                if is_input_off(active_c) {
                    return 0;
                }
                // Stage 2: one click both hands KiCad the keys and acts. Hidden at once (on this thread, so the replayed
                // press below can never land on the shield again), the hand-in done here (queues attached, focus posted:
                // no wait on KiCad), then the same button pressed again with SendInput at the same point: KiCad gets the
                // whole click (and a drag that started here) with the queues already attached, as a click in its own
                // window would be. The physical release that follows goes to KiCad too.
                SHIELD_ON.store(false, Ordering::SeqCst);
                unsafe { ShowWindow(h, SW_HIDE); }
                PANE_PRESS_AT.store(mono_ms(), Ordering::SeqCst);
                let frame = shown_frame(hwnd(ACTIVE_CONTAINER.load(Ordering::SeqCst)));
                if !frame.is_null() { focus(id_of(frame)); }
                // the replay waits for KiCad's shown editor to really have the focus (replay_tick): pressed straight after the
                // hand-in, 1 in 5 presses reached the canvas before its focus change and did nothing (runs ST2, ST3)
                let mut pt = POINT::default();
                unsafe { GetCursorPos(&mut pt); }
                // capture on the shield (our thread, button down over our window): a release that comes before the replay
                // is routed here, in order, never to KiCad ahead of the replayed down (run SB2: up before down, no menu)
                unsafe { SetCapture(h); }
                if let Ok(mut r) = replay_q().lock() { *r = Some(Replay { msg, x: pt.x, y: pt.y, at: mono_ms(), frame: id_of(frame), released: false, capture_lost: false, ready_ticks: 0 }); }
                if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
                    let fg = unsafe { GetForegroundWindow() };
                    eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_shield_click": {"button": msg, "foreground": id_of(fg), "replay_pending": true, "frame": id_of(frame)}}));
                }
                if let Ok(mut q) = events_q().lock() { q.push((ACTIVE_CONTAINER.load(Ordering::SeqCst), Ev::ShieldClick)); }
                0
            }
            // a release on the shield: the press it belongs to was replayed into KiCad, so the release should have gone there
            // too (the shield hides on the press); logged to find where a right click's menu went (stage 2, run SB3)
            0x0202 | 0x0205 | 0x0208 /* WM_LBUTTONUP, WM_RBUTTONUP, WM_MBUTTONUP */ => {
                // the release of the press still waiting to be replayed (capture brought it here): the replay is then a whole
                // click, down and up, and KiCad never sees this release on its own
                let pending = replay_q().lock().ok().and_then(|mut q| q.as_mut().map(|r| { if r.msg + 1 == msg { r.released = true; } r.msg }));
                if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
                    eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_shield_up": {"msg": msg, "pending_press": pending, "shield_on": SHIELD_ON.load(Ordering::SeqCst)}}));
                }
                0
            }
            // capture taken from the shield before the replay (hidden, an activation, KiCad's own capture): the release may
            // now go to KiCad by itself, so the replay goes by the button's state then (logged, to see if it happens)
            0x0215 /* WM_CAPTURECHANGED */ => {
                let pending = replay_q().lock().ok().and_then(|mut q| q.as_mut().map(|r| { r.capture_lost = true; r.msg }));
                if pending.is_some() && std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() {
                    eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_capture_lost": {"pending_press": pending, "new_owner": lparam as usize as u64}}));
                }
                0
            }
            // the wheel over the pane while Backplane has the keys goes on to KiCad's canvas (screen coordinates, as sent)
            0x020A | 0x020E /* WM_MOUSEWHEEL, WM_MOUSEHWHEEL */ => {
                let frame = shown_frame(hwnd(ACTIVE_CONTAINER.load(Ordering::SeqCst)));
                if !frame.is_null() { unsafe { PostMessageW(focus_target_in_frame(frame), msg, wparam, lparam); } }
                0
            }
            // hover: the pointer moving over the pane goes on to KiCad's canvas in its own coordinates, so KiCad still
            // follows the cursor (status bar coordinates, hover highlight) while Backplane has the keys
            0x0200 /* WM_MOUSEMOVE */ => {
                let frame = shown_frame(hwnd(ACTIVE_CONTAINER.load(Ordering::SeqCst)));
                if !frame.is_null() {
                    let canvas = unsafe { focus_target_in_frame(frame) };
                    let mut pt = POINT { x: (lparam & 0xffff) as i16 as i32, y: ((lparam >> 16) & 0xffff) as i16 as i32 };
                    unsafe {
                        ClientToScreen(h, &mut pt);
                        ScreenToClient(canvas, &mut pt);
                        PostMessageW(canvas, msg, wparam, ((pt.y as u16 as isize) << 16) | (pt.x as u16 as isize));
                    }
                }
                0
            }
            WM_PAINT => { unsafe { ValidateRect(h, std::ptr::null()); } 0 }
            WM_ERASEBKGND => 1,
            _ => unsafe { DefWindowProcW(h, msg, wparam, lparam) },
        }
    }
    /// The editor frame on show in `container` (its visible frame), or null.
    fn shown_frame(container: HWND) -> HWND {
        if container.is_null() { return null_mut() }
        frames(id_of(container)).iter().map(|f| hwnd(f.window)).find(|&k| unsafe { IsWindowVisible(k) } != 0).unwrap_or(null_mut())
    }
    /// The shield over `container` (same rect in the parent, same holes, just above it), when on.
    unsafe fn shield_follow(container: HWND) {
        if !SHIELD_ON.load(Ordering::SeqCst) { return }
        let s = hwnd(SHIELD.load(Ordering::SeqCst));
        if s.is_null() || container.is_null() || unsafe { IsWindow(s) } == 0 { return }
        let parent = unsafe { GetAncestor(container, GA_PARENT) };
        let mut rc = RECT::default();
        if unsafe { GetWindowRect(container, &mut rc) } == 0 { return }
        let mut tl = POINT { x: rc.left, y: rc.top };
        unsafe { ScreenToClient(parent, &mut tl); }
        let (w, hh) = (rc.right - rc.left, rc.bottom - rc.top);
        unsafe {
            // the container's holes (gpui's overlays drawn over the pane) stay clickable through the shield too
            let rgn = CreateRectRgn(0, 0, 0, 0);
            let kind = GetWindowRgn(container, rgn);
            if kind == 0 /* ERROR: no region */ { DeleteObject(rgn); SetWindowRgn(s, null_mut(), 0); } else if SetWindowRgn(s, rgn, 0) == 0 { DeleteObject(rgn); }
            // just above the container: inserted after the window above it (or at the top)
            let above = GetWindow(container, 3 /* GW_HWNDPREV */);
            let after = if above.is_null() || above == s { null_mut() /* HWND_TOP */ } else { above };
            SetWindowPos(s, after, tl.x, tl.y, w, hh, SWP_NOACTIVATE | 0x0040 /* SWP_SHOWWINDOW */);
        }
    }
    /// Debug: what has_focus sees (foreground, the foreground queue's focus and its class, the hand-in flags).
    pub fn focus_debug(container: u64) -> serde_json::Value {
        unsafe {
            let c = hwnd(container);
            let mut g = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..std::mem::zeroed() };
            let ok = GetGUIThreadInfo(0, &mut g) != 0;
            let mut cls = [0u16; 64];
            let k = if ok && !g.hwndFocus.is_null() { GetClassNameW(g.hwndFocus, cls.as_mut_ptr(), 64) } else { 0 };
            serde_json::json!({"foreground": id_of(GetForegroundWindow()),
                "focus": if ok { id_of(g.hwndFocus) } else { 0 }, "focus_class": String::from_utf16_lossy(&cls[..k.max(0) as usize]),
                "in_child": in_child_focus(c), "child_focused": CHILD_FOCUSED.load(Ordering::SeqCst), "escaped": FOCUS_ESCAPED.load(Ordering::SeqCst),
                "grace_left_ms": CLICK_GRACE_UNTIL.load(Ordering::SeqCst).saturating_sub(mono_ms())})
        }
    }
    static SHIELD_STABLE: AtomicU64 = AtomicU64::new(0);
    /// Windows' own answer, a read with no message to KiCad: gpui's thread owns the foreground window and the foreground
    /// queue's focus is not inside the KiCad container.
    pub fn keys_really_backplanes(container: u64) -> bool { keys_really_ours(hwnd(container)) }
    fn keys_really_ours(container: HWND) -> bool {
        unsafe {
            let fg = GetForegroundWindow();
            if fg.is_null() || GetWindowThreadProcessId(fg, null_mut()) != GetCurrentThreadId() { return false }
            let mut g = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..std::mem::zeroed() };
            if GetGUIThreadInfo(0, &mut g) == 0 { return false }
            g.hwndFocus.is_null() || (g.hwndFocus != container && IsChild(container, g.hwndFocus) == 0)
        }
    }
    /// KiCad's shown editor really has the keys: the foreground queue's focus is inside `shown` (the editor on show), not
    /// merely inside the container, which also holds the hidden pre-warmed frames: focus in one of those (a pre-warm steal)
    /// is not "KiCad has the keys", the same reading as the F5 guard (a read, no message to KiCad).
    fn kicad_has_keys(shown: HWND) -> bool {
        if shown.is_null() { return false }
        unsafe {
            let mut g = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..std::mem::zeroed() };
            GetGUIThreadInfo(0, &mut g) != 0 && !g.hwndFocus.is_null() && (g.hwndFocus == shown || IsChild(shown, g.hwndFocus) != 0)
        }
    }
    /// Each pane tick (40 ms), with the pane on show in fork mode (`enabled`): the shield is down exactly while KiCad really
    /// has the keys (dropped at once when focus is seen inside KiCad) and up otherwise, after two ticks of agreement:
    /// Backplane having them, or another application in front (run AW1, case 3: back from Notepad by a click straight on
    /// the canvas left no foreground window, F3 by another route). A click on it is then always a click on Backplane's own
    /// window, which Windows activates; the pane's flag never decides it, so a wrong flag cannot eat a click.
    /// A press the shield took, to be replayed into KiCad once its shown editor has the focus (stage 2).
    struct Replay { msg: u32, x: i32, y: i32, at: u64, frame: u64, released: bool, capture_lost: bool, ready_ticks: u8 }
    fn replay_q() -> &'static Mutex<Option<Replay>> { static Q: OnceLock<Mutex<Option<Replay>>> = OnceLock::new(); Q.get_or_init(Default::default) }
    /// bp-win, Nov 15: from the composer the editor had the focus 42-50 ms after the press (33 replays); from another
    /// application (Notepad) Windows' activation takes longer, and two presses waited 255 and 290 ms and were dropped at
    /// 250. With capture holding the release a longer wait costs nothing in ordering.
    const REPLAY_WAIT_MS: u64 = 600;
    /// Each tick: the pending press goes to KiCad once its shown editor has the focus, at the point it was pressed (a drag
    /// starts where the person pressed; the real moves follow). Still held: the down alone (the physical release ends it).
    /// Already released: down and up together, so KiCad never keeps a down with no up. Focus not there within 250 ms: the
    /// press is dropped (consumed, as in stage 1) rather than landing late on whatever is under the pointer.
    fn replay_tick() {
        let Some(mut r) = replay_q().lock().ok().and_then(|mut q| q.take()) else { return };
        let waited = mono_ms().saturating_sub(r.at);
        let debug = std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some();
        let release_capture = || unsafe {
            let s = hwnd(SHIELD.load(Ordering::SeqCst));
            if !s.is_null() && GetCapture() == s {
                ReleaseCapture();
            }
        };
        // The real state, as the shield reads it: the system foreground is Backplane's own top-level and the foreground
        // queue's focus is inside the shown editor, on two ticks running. kicad_has_keys alone reads KiCad's thread focus,
        // which is stale while another application was in front: from Notepad the replay fired 0-2 ms after the press,
        // during Windows' activation, and the click was swallowed (s2-click20 "from other_app", 4 of 20).
        let top = unsafe { GetAncestor(hwnd(ACTIVE_CONTAINER.load(Ordering::SeqCst)), GA_ROOT) };
        let fg = unsafe { GetForegroundWindow() };
        let ready_now = !top.is_null() && fg == top && kicad_has_keys(hwnd(r.frame));
        r.ready_ticks = if ready_now { r.ready_ticks.saturating_add(1) } else { 0 };
        if r.ready_ticks < 2 {
            if waited > REPLAY_WAIT_MS {
                release_capture();
                if debug { eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_replay": {"path": "dropped", "waited_ms": waited, "button": r.msg, "released": r.released}})); }
            } else if let Ok(mut q) = replay_q().lock() { *q = Some(r); }
            return;
        }
        // Posted to the window under the press, in its own coordinates, before capture is let go: posted messages are read
        // before input, so KiCad has this down before any later move or release of the same button. Nothing is injected,
        // so the button's state is the person's alone. Released while waiting (capture brought the release to the shield):
        // down and up. Still held: the down; the person's moves and release then go to KiCad in order (a drag works).
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        let (up_msg, vk, mk) = match r.msg { WM_LBUTTONDOWN => (0x0202u32, 0x01, 0x0001usize), WM_MBUTTONDOWN => (0x0208, 0x04, 0x0010), _ => (0x0205, 0x02, 0x0002) };
        let frame = hwnd(r.frame);
        let mut target = unsafe { WindowFromPoint(POINT { x: r.x, y: r.y }) };
        let in_frame = { let mut w = target; let mut hit = false; while !w.is_null() { if w == frame { hit = true; break } w = unsafe { GetAncestor(w, GA_PARENT) }; } hit };
        if !in_frame { target = unsafe { focus_target_in_frame(frame) }; }
        let held = !r.released && unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000 != 0;
        let mut pt = POINT { x: r.x, y: r.y };
        unsafe { ScreenToClient(target, &mut pt); }
        let lp = ((pt.y as u16 as usize) << 16 | pt.x as u16 as usize) as LPARAM;
        unsafe {
            PostMessageW(target, r.msg, mk as WPARAM, lp);
            if !held { PostMessageW(target, up_msg, 0, lp); }
        }
        release_capture();
        if debug {
            let cls = { let mut b = [0u16; 64]; let n = unsafe { GetClassNameW(target, b.as_mut_ptr(), 64) }; String::from_utf16_lossy(&b[..n.max(0) as usize]) };
            eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_replay": {"path": if held { "posted-down" } else { "posted-click" }, "waited_ms": waited, "button": r.msg,
                "released_while_waiting": r.released, "capture_lost": r.capture_lost, "target": id_of(target), "target_class": cls, "under_in_frame": in_frame}}));
        }
    }
    pub fn shield_tick(container: u64, shown: Option<u64>) {
        if !made_active(container) { return }
        replay_tick();
        let c = hwnd(container);
        if c.is_null() || unsafe { IsWindow(c) } == 0 { return }
        let up = shown.is_some() && unsafe { IsWindowVisible(c) } != 0 && !kicad_has_keys(hwnd(shown.unwrap_or(0)));
        if up {
            let n = SHIELD_STABLE.fetch_add(1, Ordering::SeqCst) + 1;
            if n >= 2 && !SHIELD_ON.load(Ordering::SeqCst) { shield_set(container, true); }
        } else {
            SHIELD_STABLE.store(0, Ordering::SeqCst);
            if SHIELD_ON.load(Ordering::SeqCst) { shield_set(container, false); }
        }
    }
    /// The pane gave KiCad the keys (`on` false): the shield drops at once; raising it is `shield_tick`'s alone.
    pub fn shield(container: u64, on: bool) {
        if !on { SHIELD_STABLE.store(0, Ordering::SeqCst); shield_set(container, false); }
    }
    fn shield_set(container: u64, on: bool) {
        let c = hwnd(container);
        if c.is_null() || unsafe { IsWindow(c) } == 0 { return }
        let was = SHIELD_ON.swap(on, Ordering::SeqCst);
        unsafe {
            let parent = GetAncestor(c, GA_PARENT);
            let mut s = hwnd(SHIELD.load(Ordering::SeqCst));
            if on && (s.is_null() || IsWindow(s) == 0 || GetAncestor(s, GA_PARENT) != parent) {
                if !s.is_null() && IsWindow(s) != 0 { DestroyWindow(s); }
                s = CreateWindowExW(windows_sys::Win32::UI::WindowsAndMessaging::WS_EX_LAYERED | WS_EX_NOACTIVATE, shield_class().as_ptr(), null_mut(),
                    WS_CHILD | WS_CLIPSIBLINGS, 0, 0, 1, 1, parent, null_mut(), null_mut(), null_mut());
                if s.is_null() { SHIELD_ON.store(false, Ordering::SeqCst); return }
                // alpha 1 of 255: nothing seen, every click still hits it
                SetLayeredWindowAttributes(s, 0, 1, windows_sys::Win32::UI::WindowsAndMessaging::LWA_ALPHA);
                SHIELD.store(id_of(s), Ordering::SeqCst);
            }
            if on { shield_follow(c); } else if !s.is_null() && was { ShowWindowAsync(s, SW_HIDE); }
        }
        if std::env::var_os("BACKPLANE_KICAD_DEBUG").is_some() && was != on {
            eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_shield": on}));
        }
    }


    fn unregister_escape() {
        let prev = HOTKEY_HWND.swap(0, Ordering::SeqCst);
        if prev != 0 {
            unsafe { UnregisterHotKey(hwnd(prev), ESC_HOTKEY_ID); }
        }
    }

    /// Register `Ctrl+`` on the active container while KiCad holds keyboard focus so `WM_HOTKEY` rescues focus even if KiCad's UI thread is hung.
    pub fn grab_escape(top: u64, on: bool) {
        let in_top = |c: u64| unsafe { id_of(GetAncestor(hwnd(c), GA_ROOT)) == top };
        if !on {
            // not the key of another window, where KiCad has the keyboard now
            let at = HOTKEY_HWND.load(Ordering::SeqCst);
            if at == 0 || in_top(at) || !unsafe { in_child_focus(hwnd(at)) } { unregister_escape(); }
            return;
        }
        let active = ACTIVE_CONTAINER.load(Ordering::SeqCst);
        let c = if in_top(active) { active } else {
            all_containers().lock().ok().and_then(|s| s.iter().copied().find(|c| in_top(*c) && unsafe { IsWindowVisible(hwnd(*c)) } != 0)).unwrap_or(active)
        };
        if c == 0 { return }
        let cur = HOTKEY_HWND.load(Ordering::SeqCst);
        if cur == c { return }
        unregister_escape();
        unsafe {
            let scan = VkKeyScanW('`' as u16);
            let vk = if scan != -1 && ((scan as u16) & 0xff00) == 0 { ((scan as u16) & 0xff) as u32 } else { VK_OEM_3 as u32 };
            if RegisterHotKey(hwnd(c), ESC_HOTKEY_ID, MOD_CONTROL | MOD_NOREPEAT, vk) != 0 {
                HOTKEY_HWND.store(c, Ordering::SeqCst);
            }
        }
    }

    pub fn events_for(container: u64, toplevel: u64) -> Vec<Ev> {
        events_q().lock().map_or_else(|_| Vec::new(), |mut q| super::take_events_for(&mut q, container, toplevel))
    }
    pub fn discard_events_for(container: u64) {
        if let Ok(mut q) = events_q().lock() {
            super::discard_events_for_container(&mut q, container);
        }
    }

    pub fn poke(_w: u64, _keysym: u32, _mods: u16) {}
    pub fn keep(_holder: u64) {}

    fn geometry(w: u64) -> Option<(R, bool)> {
        let h = hwnd(w);
        if h.is_null() || unsafe { IsWindow(h) } == 0 { return None }
        unsafe {
            let mut rc = RECT::default();
            if GetWindowRect(h, &mut rc) == 0 { return None }
            let parent = GetAncestor(h, GA_PARENT);
            let mut pt = POINT { x: rc.left, y: rc.top };
            if !parent.is_null() { ScreenToClient(parent, &mut pt); }
            Some((R { x: pt.x, y: pt.y, w: rc.right - rc.left, h: rc.bottom - rc.top }, IsWindowVisible(h) != 0))
        }
    }

    fn sample_painted(h: HWND) -> usize {
        unsafe {
            let mut rc = RECT::default();
            if GetWindowRect(h, &mut rc) == 0 { return 0 }
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            let x0 = rc.left.max(vx);
            let y0 = rc.top.max(vy);
            let x1 = rc.right.min(vx + vw);
            let y1 = rc.bottom.min(vy + vh);
            let (w, ht) = (x1 - x0, y1 - y0);
            if w <= 4 || ht <= 4 { return 0 }
            let sdc = GetDC(null_mut());
            if sdc.is_null() { return 0 }
            let mdc = CreateCompatibleDC(sdc);
            let bmp = CreateCompatibleBitmap(sdc, w, ht);
            if mdc.is_null() || bmp.is_null() {
                if !bmp.is_null() { DeleteObject(bmp); }
                if !mdc.is_null() { DeleteDC(mdc); }
                ReleaseDC(null_mut(), sdc);
                return 0;
            }
            let old = SelectObject(mdc, bmp);
            let ok = BitBlt(mdc, 0, 0, w, ht, sdc, x0, y0, SRCCOPY) != 0;
            let mut lit = 0usize;
            if ok {
                let mut bi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w,
                        biHeight: -ht,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB,
                        ..std::mem::zeroed()
                    },
                    ..std::mem::zeroed()
                };
                let mut px = vec![0u8; (w as usize) * (ht as usize) * 4];
                let lines = GetDIBits(mdc, bmp, 0, ht as u32, px.as_mut_ptr() as *mut _, &mut bi, DIB_RGB_COLORS);
                if lines > 0 { lit = super::lit_pixels(&px); }
            }
            SelectObject(mdc, old);
            DeleteObject(bmp);
            DeleteDC(mdc);
            ReleaseDC(null_mut(), sdc);
            lit
        }
    }

    /// Whether `w` (and its ancestors) is visible, and nothing else: what the pane's own checks need, without `report`'s screen read
    /// (a BitBlt of the screen under the frame, ~200 ms while KiCad is busy: #1403).
    pub fn mapped(w: u64) -> Option<bool> { geometry(w).map(|(_, v)| v) }
    pub fn report(w: u64) -> Option<(R, bool, usize)> {
        let (r, vis) = geometry(w)?;
        let painted = if vis { sample_painted(hwnd(w)) } else { 0 };
        Some((r, vis, painted))
    }

    pub fn window_meta(w: u64, container: Option<u64>, toplevel: u64) -> Option<(u8, (i32, i32), usize, bool)> {
        let h = hwnd(w);
        if h.is_null() || unsafe { IsWindow(h) } == 0 { return None }
        unsafe {
            let mut rc = RECT::default();
            if GetWindowRect(h, &mut rc) == 0 { return None }
            let rgn = CreateRectRgn(0, 0, 0, 0);
            let shape_rects = if !rgn.is_null() {
                let kind = GetWindowRgn(h, rgn);
                let n = if kind == 0 {
                    1
                } else {
                    let sz = GetRegionData(rgn, 0, null_mut());
                    if sz >= std::mem::size_of::<RGNDATA>() as u32 {
                        let mut buf = vec![0u8; sz as usize];
                        if GetRegionData(rgn, sz, buf.as_mut_ptr() as *mut RGNDATA) != 0 {
                            (*(buf.as_ptr() as *const RGNDATA)).rdh.nCount as usize
                        } else { 1 }
                    } else { 0 }
                };
                DeleteObject(rgn);
                n
            } else { 1 };

            let mut saw_cont = container.map_or(true, |ct| ct == w);
            let mut saw_top = toplevel == 0 || w == toplevel;
            let mut cur = h;
            for _ in 0..16 {
                if saw_cont && saw_top { break }
                if cur.is_null() { break }
                if (GetWindowLongPtrW(cur, GWL_STYLE) as u32 & WS_CHILD) == 0 { break }
                cur = GetAncestor(cur, GA_PARENT);
                let cid = id_of(cur);
                if Some(cid) == container { saw_cont = true; }
                if cid == toplevel { saw_top = true; }
            }
            // Depth bit encodes `WS_CLIPCHILDREN` check readiness (`32` on DWM; `toplevel` carries `WS_CLIPCHILDREN`).
            Some((32, (rc.left, rc.top), shape_rects, saw_cont && saw_top))
        }
    }
}

// macOS: KiCad's frames stay its own borderless windows over the pane (fork capability embed-macos)
#[cfg(target_os = "macos")]
#[path = "native_child_mac.rs"]
mod imp;

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
mod imp {
    /// The canvas fit is measured on X11 only so far: here KiCad's frame fills the pane.
    pub fn canvas_insets(_k: u64) -> Option<(super::Insets, (i32, i32))> { None }
    use super::{Frame, R};
    pub fn take_frame(_frame: u64, _holder: u64, _container: u64) -> bool { false }
    pub fn give_frame(_frame: u64, _holder: u64) -> bool { false }
    pub fn focus_in_other_part(_container: u64) -> bool { false }
    pub fn container_for(_parent: u64, _key: &str) -> Option<u64> { None }
    pub fn move_frames(_old: u64, _new: u64) {}
    pub fn destroy(_container: u64) {}
    pub fn release_holders(_container: Option<u64>) {}
    pub fn adopt(_pid: u32, _container: u64, _toplevel: u64) -> Vec<u64> { vec![] }
    pub fn adopt_window(_pid: u32, _container: u64, _toplevel: u64) -> Vec<u64> { vec![] }
    pub fn dialogs(_pid: u32, _container: u64, _toplevel: u64) {}
    pub fn centre_dialogs(_pid: u32, _over: super::R) -> Vec<String> { vec![] }
    pub fn take_new_dialogs() -> Vec<u64> { vec![] }
    pub fn activate(_w: u64) {}
    pub fn open_dialogs(_pid: u32) -> Vec<u64> { vec![] }
    pub fn frames(_container: u64) -> Vec<Frame> { vec![] }
    pub fn place(_container: u64, _r: Option<R>, _show: Option<u64>, _managed: Option<&[u64]>, _last_root: &mut (i32, i32)) {}
    pub fn place_local(_container: u64, _r: Option<R>, _show: Option<u64>, _mine: &[u64], _last_root: &mut (i32, i32)) {}
    pub fn sync_root(_container: u64, _r: R, _show: u64, _last_root: &mut (i32, i32)) {}
    pub fn holes(_container: u64, _keep: Option<&[R]>) {}
    pub fn focus(_w: u64) {}
    pub fn hand_back(_w: u64) {}
    pub fn activated_after_close(_main: u64, _popped: u64) -> bool { true }
    pub fn keep_focus(_top: u64) -> bool { false }
    pub fn note_pane_keys(_kicad: bool) {}
    pub fn note_pane_on_screen(_top: u64, _child: u64, _on: bool) {}
    pub fn shield(_container: u64, _on: bool) {}
    pub fn shield_tick(_container: u64, _shown: Option<u64>) {}
    pub fn backplane_press_ms_ago() -> u64 { u64::MAX }
    pub fn keys_really_backplanes(_container: u64) -> bool { true }
    pub fn focus_debug(_container: u64) -> serde_json::Value { serde_json::Value::Null }
    pub fn invisible_kicad_foreground(_frame: u64) -> Option<(u64, String)> { None }
    pub fn frame_visible(_container: u64, _frame: u64) -> bool { true }
    pub fn conn_fd() -> Option<i32> { None }
    pub fn pump() -> bool { false }
    pub fn input_off(_container: u64, _off: bool) {}
    pub fn is_input_off(_container: u64) -> bool { false }
    pub fn dpi_generation() -> u64 { 0 }
    pub fn window_dpi(_hwnd: u64) -> Option<u32> { None }
    /// Unknown here: the window's own key-up decides.
    pub fn semicolon_held() -> Option<bool> { None }
    pub fn has_focus(_container: u64) -> bool { false }
    pub fn has_live_focus(_container: u64) -> bool { false }
    pub fn focus_in_pid(_pid: u32) -> bool { false }
    pub fn pointer_on_other_window(_w: u64) -> bool { false }
    pub fn button_over(_top: u64, _container: u64, _w: u64) -> Option<bool> { None }
    pub fn grab_click(_container: u64, _on: bool) {}

    pub fn grab_escape(_top: u64, _on: bool) {}
    pub fn events_for(_container: u64, _toplevel: u64) -> Vec<super::Ev> { vec![] }
    pub fn discard_events_for(_container: u64) {}
    pub fn poke(_w: u64, _keysym: u32, _mods: u16) {}
    pub fn keep(_holder: u64) {}
    pub fn report(_w: u64) -> Option<(R, bool, usize)> { None }
    pub fn mapped(_w: u64) -> Option<bool> { None }
    pub fn window_meta(_w: u64, _container: Option<u64>, _toplevel: u64) -> Option<(u8, (i32, i32), usize, bool)> { None }
}

pub use imp::*;

#[cfg(not(target_os = "linux"))]
pub fn restore_from_host(_top: u64, frame: u64) -> bool { focus(frame); true }

#[cfg(target_os = "linux")]
pub fn place_shaped(container: u64, r: Option<R>, show: Option<u64>, managed: Option<&[u64]>, keep: Option<&[R]>, last_root: &mut (i32, i32)) {
    imp::place_shaped_x11(container, r, show, managed, keep, last_root);
}

#[cfg(not(target_os = "linux"))]
pub fn place_shaped(container: u64, r: Option<R>, show: Option<u64>, managed: Option<&[u64]>, keep: Option<&[R]>, last_root: &mut (i32, i32)) {
    place(container, r, show, managed, last_root);
    holes(container, keep);
}

#[cfg(target_os = "linux")]
pub fn set_bg_pixel(w: u64, rgb: u32) {
    imp::set_bg_pixel_x11(w, rgb);
}

#[cfg(not(target_os = "linux"))]
pub fn set_bg_pixel(_w: u64, _rgb: u32) {}

#[cfg(test)]
mod tests {
    /// 60 windows as a window manager frames them (frame, client, two inside), one of them Backplane's: the order the lookup had window by window, in one ask a level.
    #[cfg(target_os = "linux")]
    #[test] fn the_desktops_windows_are_asked_for_once_a_level_and_come_in_the_same_order() {
        let tree = |w: u32| -> Vec<u32> { match w { 1 => (1..=60).map(|i| i * 100).collect(), w if w == 700 => vec![], w if w % 100 == 0 => vec![w + 1, w + 2], w if w % 100 == 1 => vec![w + 10, w + 11], _ => vec![] } };
        for (skip, deep, asks) in [(0, 1, 2), (0, 2, 3), (500, 2, 3)] {
            let n = std::cell::Cell::new(0);
            let got = super::below(1, skip, deep, &|ws: &[u32]| { n.set(n.get() + 1); ws.iter().map(|w| tree(*w)).collect() });
            let mut want = vec![];
            for a in tree(1).into_iter().filter(|a| *a != skip) {
                let l1 = tree(a); let l2: Vec<u32> = if deep == 2 { l1.iter().flat_map(|b| tree(*b)).collect() } else { vec![] };
                want.push(a); want.extend(l1); want.extend(l2);
            }
            assert_eq!((got, n.get()), (want, asks), "without {skip}, {deep} deep");
        }
        assert!(super::below(1, 0, 2, &|ws: &[u32]| vec![vec![]; ws.len()]).is_empty(), "an empty desktop");
    }
    #[test] fn a_hand_back_collapses_to_the_latest_wanted_owner() {
        use super::focusq::{Q, To, STUCK_AFTER, MAX_STUCK};
        use std::time::{Duration, Instant};
        let ours = |w| To::Ours { window: w, activate: false };
        let t0 = Instant::now();
        // two hand-backs while one is in flight: one call at a time, the newest applied next
        let mut q = Q::default();
        let g = q.ask(ours(1), t0).expect("a worker for the first hand-back");
        assert_eq!(q.take(g, t0), Some((1, 1, false)));
        assert_eq!(q.ask(ours(2), t0), None, "in flight: no second worker"); assert_eq!(q.ask(ours(3), t0), None);
        assert!(!q.returned(g, 1, true).again);
        assert_eq!(q.take(g, t0), Some((3, 3, false)), "the latest only (2 collapsed into 3)");
        assert!(!q.returned(g, 3, true).again); assert_eq!(q.take(g, t0), None);
        // leave the pane during a DRC (hand-back in flight), click back into it before the DRC ends: KiCad keeps the keyboard
        let mut q = Q::default();
        let g = q.ask(ours(1), t0).unwrap(); q.take(g, t0).unwrap();
        q.ask(To::Kicad { target: 9, pid: 7 }, t0);
        let r = q.returned(g, 1, true);
        assert!(!r.again, "the stale hand-back pulls nothing out after the hand-in");
        assert!(!r.record, "and records nothing about where the keyboard is (the review's A)");
        assert_eq!(r.hand_in, Some((9, 7)), "its call took the keyboard from the hand-in: posted to KiCad again (the review's B)");
        // a hand-in by a press into KiCad's frame (target 0): noted, so the stale call records nothing, and nothing is posted to 0
        let mut q = Q::default();
        let g = q.ask(ours(1), t0).unwrap(); q.take(g, t0).unwrap();
        q.ask(To::Kicad { target: 0, pid: 0 }, t0);
        let r = q.returned(g, 1, true);
        assert!(!r.record && !r.again && r.hand_in.is_none(), "never a re-post to a target of 0 (PostMessageW(NULL) is the caller's own queue)");
        assert_eq!(q.take(g, t0), None);
        // the reverse: a hand-in KiCad had queued takes the keyboard back after our hand-back: applied once more, then never again
        let mut q = Q::default();
        q.ask(To::Kicad { target: 9, pid: 7 }, t0);
        let g = q.ask(ours(1), t0).unwrap(); q.take(g, t0).unwrap();
        assert!(q.returned(g, 2, false).again, "the keyboard not ours after the call: once more");
        assert_eq!(q.take(g, t0), Some((2, 1, false)));
        assert!(!q.returned(g, 2, false).again, "never a loop");
        // a KiCad that never answers: after STUCK_AFTER a new request gets a new worker, the old one applies nothing when it returns
        let mut q = Q::default();
        let e1 = q.ask(ours(1), t0).unwrap(); q.take(e1, t0).unwrap();
        let later = t0 + STUCK_AFTER + Duration::from_millis(1);
        let e2 = q.ask(ours(2), later).expect("a new worker past the stuck one");
        assert_ne!(e1, e2); assert_eq!(q.take(e1, later), None, "the old generation takes nothing");
        assert_eq!(q.take(e2, later), Some((2, 2, false)));
        assert_eq!(q.returned(e1, 1, true), Default::default(), "the stuck one returning (KiCad killed) applies and records nothing");
        q.ended(e1); assert_eq!(q.stuck, 0, "and is let go");
        // never more than MAX_STUCK left behind
        let mut q = Q::default(); let mut t = t0; let g = q.ask(ours(1), t).unwrap(); q.take(g, t).unwrap();
        for i in 0..MAX_STUCK + 2 { t += STUCK_AFTER + Duration::from_millis(1); if let Some(g) = q.ask(ours(10 + i as u64), t) { q.take(g, t); } }
        assert!(q.stuck <= MAX_STUCK);
        // the review's C: three left behind, one of them returns and ends: counted off once, not twice
        let mut q = Q::default(); let mut t = t0; let mut gens = vec![];
        let g = q.ask(ours(1), t).unwrap(); q.take(g, t).unwrap(); gens.push(g);
        for i in 0..MAX_STUCK { t += STUCK_AFTER + Duration::from_millis(1); let g = q.ask(ours(10 + i as u64), t).unwrap(); q.take(g, t).unwrap(); gens.push(g); }
        assert_eq!(q.stuck, MAX_STUCK);
        let old = gens[0];
        q.returned(old, 1, true); q.ended(old);
        assert_eq!(q.stuck, MAX_STUCK - 1, "one left-behind worker ending is one fewer");
        // idle: the worker ends, the next hand-back starts another
        let mut q = Q::default(); let g = q.ask(ours(1), t0).unwrap(); q.take(g, t0); q.returned(g, 1, true); q.ended(g);
        assert!(q.ask(ours(2), t0).is_some());
    }
    #[test] fn a_kicad_windows_placements_keep_only_the_latest_and_a_hide_drops_them() {
        use super::placeq::{still_ours, Job, Q};
        let j = |h: u64, w: i32| Job { hwnd: h, after: 0, x: 0, y: 0, w, h: 10, flags: 0, pid: 7, parent: 1, seq: 0 };
        let mut q = Q::default();
        q.push(j(100, 10)); q.push(j(200, 20)); q.push(j(100, 30));
        assert_eq!(q.len(), 2, "one per window");
        assert_eq!(q.take().map(|x| (x.hwnd, x.w)), Some((100, 30)), "the latest rect, the window queued first");
        q.push(j(100, 40)); q.cancel(100);
        assert_eq!(q.take().map(|x| x.hwnd), Some(200), "a hide drops what was queued for that window");
        assert!(q.take().is_none());
        q.push(j(300, 1)); q.push(Job { parent: 2, ..j(400, 1) }); q.cancel_parent(1);
        assert_eq!(q.take().map(|x| x.hwnd), Some(400), "a container going away drops only its own");
        let k = j(500, 1);
        assert!(still_ours(&k, true, 7, true));
        assert!(!still_ours(&k, false, 7, true), "a dead window is never touched");
        assert!(!still_ours(&k, true, 8, true), "a recycled handle of another process is never touched");
        assert!(!still_ours(&k, true, 7, false), "a window no longer in its container (re-parented away) is left alone");
        assert!(still_ours(&Job { parent: 0, ..k }, true, 7, false), "a dialog (no container) only needs to be alive and KiCad's");
    }
    use super::*;
    /// KiCad's right-click menu (WS_POPUP|WS_VISIBLE|WS_CLIPSIBLINGS|WS_BORDER, class #32768) was taken for a dialog and re-centred.
    #[test] fn only_captioned_top_levels_are_dialogs_and_menus_never_are() {
        let dialog = 0x94C8_0000; // WS_POPUP|WS_VISIBLE|WS_CLIPSIBLINGS|WS_CAPTION|WS_SYSMENU
        assert!(floating_dialog(dialog, "#32770") && floating_dialog(dialog, "wxWindowNR"));
        assert!(!floating_dialog(0x9480_0000, "#32768"), "a popup menu: one caption bit");
        assert!(!floating_dialog(0x9480_0000, "wxWindowNR"), "a bordered wx popup: one caption bit");
        assert!(!floating_dialog(dialog, "#32768") && !floating_dialog(dialog, "tooltips_class32"), "menus and tooltips by class");
        assert!(!floating_dialog(dialog | 0x4000_0000, "wxWindowNR"), "a child");
    }

    /// #1801: nested modal dialogs (e.g. Footprint Properties -> Select 3D Model / file picker / relative-path prompt)
    /// must keep their parent dialog as GW_OWNER instead of being re-owned to Backplane's toplevel.
    #[test] fn nested_modal_dialogs_keep_their_owner_chain() {
        let toplevel = 100;
        let hidden_manager = OwnerNode { hwnd: 200, same_pid: true, visible_floating_dialog: false };
        let fp_props = OwnerNode { hwnd: 300, same_pid: true, visible_floating_dialog: true };
        let select_3d = OwnerNode { hwnd: 400, same_pid: true, visible_floating_dialog: true };
        let top_node = OwnerNode { hwnd: toplevel, same_pid: false, visible_floating_dialog: false };
        let hidden_helper = OwnerNode { hwnd: 500, same_pid: true, visible_floating_dialog: false };

        assert_eq!(dialog_owner_action(toplevel, &[]), DialogOwnerAction::ReownAndCenter, "unowned primary dialog");
        assert_eq!(dialog_owner_action(toplevel, &[hidden_manager]), DialogOwnerAction::ReownAndCenter, "dialog owned by hidden KiCad manager");
        assert_eq!(dialog_owner_action(toplevel, &[top_node]), DialogOwnerAction::KeepOwnerAndCenter, "primary dialog already owned by Backplane toplevel");
        assert_eq!(dialog_owner_action(toplevel, &[fp_props, top_node]), DialogOwnerAction::LeaveNested, "nested 3D model dialog owned by Footprint Properties");
        assert_eq!(dialog_owner_action(toplevel, &[fp_props]), DialogOwnerAction::LeaveNested, "nested dialog visited before parent is re-owned");
        assert_eq!(dialog_owner_action(toplevel, &[select_3d, fp_props, top_node]), DialogOwnerAction::LeaveNested, "3-level nested prompt (e.g. Use relative path?)");
        assert_eq!(dialog_owner_action(toplevel, &[hidden_helper, top_node]), DialogOwnerAction::LeaveNested, "dialog owned via hidden helper already under toplevel");
    }
    #[test] fn the_canvas_fit_places_the_frame_around_the_pane_and_off_is_exactly_the_pane() {
        assert_eq!(fitted_at(7, (3, 4), (800, 600)), (3, 4, 800, 600), "off");
        assert!(fit_switch(true) && !fit_switch(true));
        assert_eq!(fitted_at(7, (0, 0), (800, 600)), (0, 0, 800, 600), "on, nothing measured yet");
        let i = Insets { l: 306, t: 1, r: 234, b: 38 };
        assert!(i.sane() && fit_set(7, i) && !fit_set(7, i));
        assert_eq!(fitted_at(7, (0, 0), (800, 600)), (-306, -1, 1340, 639));
        for t in [24, 40, 96] {
            let notice = Insets { t, ..i };
            assert!(fit_set(7, notice.crop()));
            assert_eq!(fitted_at(7, (3, 4), (800, 600)), (3, 4, 800, 600), "the full native warning fits");
            assert!(!fit_set(7, Insets { l: 1, ..notice }.crop()), "side panel changes keep the same frame");
            assert!(fit_set(7, i.crop()));
            assert_eq!(fitted_at(7, (0, 0), (800, 600)), (-306, -1, 1340, 639), "dismissal restores the canvas fit");
        }
        assert_eq!(fitted_at(8, (0, 0), (800, 600)), (0, 0, 800, 600), "another frame is measured by itself");
        assert!(!Insets { l: -4, ..i }.sane() && !Insets { r: 4000, ..i }.sane());
        assert!(fit_switch(false)); assert!(!fit_set(7, i), "off: nothing is kept");
        assert_eq!(fitted_at(7, (0, 0), (800, 600)), (0, 0, 800, 600));
    }
    #[test] fn overlays_cut_holes_and_nothing_else() {
        let pane = R { x: 100, y: 50, w: 400, h: 300 };
        assert_eq!(cut(pane, &[]), vec![R { x: 0, y: 0, w: 400, h: 300 }]);
        assert_eq!(cut(pane, &[R { x: 0, y: 0, w: 50, h: 40 }]), vec![R { x: 0, y: 0, w: 400, h: 300 }], "outside the pane");
        let k = cut(pane, &[R { x: 200, y: 100, w: 100, h: 100 }]);
        let area: i32 = k.iter().map(|r| r.w * r.h).sum();
        assert_eq!(area, 400 * 300 - 100 * 100);
        for r in &k { assert!(!(r.x < 200 && r.x + r.w > 100 && r.y < 150 && r.y + r.h > 50), "{r:?} overlaps the hole"); }
        let all = cut(pane, &[R { x: 0, y: 0, w: 1000, h: 1000 }]);
        assert!(all.is_empty(), "covered whole");
    }
    #[test] fn pane_geometry_and_dialog_centering_reject_invalid_or_offscreen_rects() {
        assert_eq!(sane_rect(R { x: 100, y: 50, w: 800, h: 600 }), Some(R { x: 100, y: 50, w: 800, h: 600 }));
        assert_eq!(sane_rect(R { x: 0, y: 0, w: 10, h: 10 }), Some(R { x: 0, y: 0, w: 10, h: 10 }));
        assert_eq!(sane_rect(R { x: -1920, y: -100, w: 1200, h: 900 }), Some(R { x: -1920, y: -100, w: 1200, h: 900 }));
        assert_eq!(sane_rect(R { x: 0, y: 0, w: 0, h: 600 }), None);
        assert_eq!(sane_rect(R { x: 0, y: 0, w: 800, h: -5 }), None);
        assert_eq!(sane_rect(R { x: -32000, y: 10, w: 800, h: 600 }), None);
        assert_eq!(sane_rect(R { x: i32::MIN, y: i32::MIN, w: 800, h: 600 }), None);
        assert_eq!(sane_rect(R { x: 10, y: 10, w: 20_000, h: 600 }), None);

        assert_eq!(pane_rect_from_f32(10.0, 20.0, 500.0, 400.0, 1.5), Some(R { x: 15, y: 30, w: 750, h: 600 }));
        assert_eq!(pane_rect_from_f32(f32::NAN, 0.0, 500.0, 400.0, 1.0), None);
        assert_eq!(pane_rect_from_f32(f32::INFINITY, 0.0, 500.0, 400.0, 1.0), None);
        assert_eq!(pane_rect_from_f32(0.0, 0.0, f32::INFINITY, 400.0, 1.0), None);
        assert_eq!(pane_rect_from_f32(0.0, 0.0, 500.0, 400.0, 0.0), None);
        assert_eq!(pane_rect_from_f32(0.0, 0.0, 500.0, 400.0, -1.0), None);
        assert_eq!(pane_rect_from_f32(-32000.0, -32000.0, 500.0, 400.0, 1.0), None);
        assert_eq!(pane_rect_from_f32(0.0, 0.0, 1e9, 400.0, 1.0), None);

        assert_eq!(dialog_center_pos((100, 100, 1100, 900), (0, 0, 400, 300)), Some((400, 350)));
        assert_eq!(dialog_center_pos((-1920, 0, 0, 1080), (10, 20, 410, 320)), Some((-1160, 390)), "multi-monitor negative x");
        assert_eq!(dialog_center_pos((-11_520, 0, -7_680, 2_160), (0, 0, 400, 300)), Some((-9_800, 930)), "far-left multi-monitor owner");
        assert_eq!(dialog_center_pos((-32000, -32000, -31840, -31970), (0, 0, 400, 300)), None, "Windows minimized toplevel");
        assert_eq!(dialog_center_pos((i32::MIN, i32::MIN, 0, 0), (0, 0, 400, 300)), None);
        assert_eq!(dialog_center_pos((100, 100, 1100, 900), (i32::MIN, 0, 0, 100)), None);
        assert_eq!(dialog_center_pos((100, 100, 100, 900), (0, 0, 400, 300)), None);
        assert_eq!(dialog_center_pos((100, 100, 1100, 900), (0, 0, 0, 300)), None);
        assert_eq!(dialog_center_pos((100, 100, 30000, 900), (0, 0, 400, 300)), None);
    }

    #[test]
    fn container_scoped_events_isolate_and_discard_per_pane() {
        let mut q = vec![
            (10, Ev::Click),
            (20, Ev::Focus(99)),
            (100, Ev::Escape),
            (200, Ev::Key("ctrl-k".into())),
            (0, Ev::ShieldClick),
        ];
        // Off-page container 10 discards only container 10's events; container 20 and toplevel 200 keep theirs.
        discard_events_for_container(&mut q, 10);
        assert_eq!(q.len(), 4);
        assert_eq!(
            take_events_for(&mut q, 20, 200),
            vec![Ev::Focus(99), Ev::Key("ctrl-k".into()), Ev::ShieldClick]
        );
        // Only toplevel 100's escape remains.
        assert_eq!(q, vec![(100, Ev::Escape)]);
        assert_eq!(take_events_for(&mut q, 10, 100), vec![Ev::Escape]);
        assert!(q.is_empty());
    }

    #[test]
    fn adopted_child_style_and_resync_handle_maximize_minimize_and_offscreen_origin() {
        // Standalone maximized top-level window (WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_MAXIMIZE)
        let maximized_top = 0x11CF_0000;
        let child = adopted_child_style(maximized_top);
        assert_ne!(child & WIN_CHILD_STYLE, 0, "must set WS_CHILD");
        assert_ne!(child & WIN_CLIPSIBLINGS_STYLE, 0, "must set WS_CLIPSIBLINGS");
        assert_eq!(child & WIN_ADOPT_STRIP_STYLE, 0, "must strip chrome, WS_MAXIMIZE, and WS_MINIMIZE");
        assert_ne!(child & 0x1000_0000, 0, "preserves WS_VISIBLE");

        let exact = R { x: 0, y: 0, w: 1200, h: 900 };
        assert!(!child_needs_resync(exact, 1200, 900, child));
        assert!(child_needs_resync(R { x: 0, y: 0, w: 800, h: 600 }, 1200, 900, child), "stuck at 800x600 init rect");
        assert!(child_needs_resync(R { x: 1600, y: 286, w: 960, h: 600 }, 1301, 1267, child), "offscreen pre-reparent desktop offset");
        assert!(child_needs_resync(exact, 1200, 900, child | WIN_MAXIMIZE_STYLE), "inner maximize must trigger resync");
        assert!(child_needs_resync(exact, 1200, 900, child | WIN_MINIMIZE_STYLE), "minimized child must trigger resync");
    }
}
