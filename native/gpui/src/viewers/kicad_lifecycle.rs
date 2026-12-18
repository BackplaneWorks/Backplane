//! Unified cross-platform host-pane lifecycle state machine and pure geometry/focus arbitration
//! shared across Linux (X11/XWayland), Windows (`WS_CHILD` HWND), and macOS (`embed-macos` pinned frame).
//!
//! All decisions here are pure and unit-tested on every host OS so platform backends stay thin and
//! consistent across `Embedded`, `Detached`, `Hidden`, and `Recovering`.

use super::native_child::{pane_rect_from_f32, sane_rect, MAX_COORD, R};
use serde_json::{json, Value};

/// Target desktop platform for lifecycle and arbitration rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Windows,
    MacOs,
}

impl Platform {
    pub const fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(windows)]
        {
            Self::Windows
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            Self::Linux
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Windows => "windows",
            Self::MacOs => "macos",
        }
    }
}

/// Top-level host-pane lifecycle state shared by Linux, Windows, and macOS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneLifecycle {
    /// KiCad frame is embedded and visible inside Backplane's split pane.
    Embedded,
    /// KiCad pane is detached (popped out into its own Backplane window, or unmounted back to Viewer).
    Detached(DetachedReason),
    /// KiCad session stays warm/attached, but its native surface is intentionally hidden.
    Hidden(HiddenReason),
    /// KiCad session is starting, reattaching, recovering from error/buried z-order, or awaiting close.
    Recovering(RecoverReason),
}

impl PaneLifecycle {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Embedded => "embedded",
            Self::Detached(_) => "detached",
            Self::Hidden(_) => "hidden",
            Self::Recovering(_) => "recovering",
        }
    }

    pub const fn is_embedded(self) -> bool {
        matches!(self, Self::Embedded)
    }

    pub const fn is_detached(self) -> bool {
        matches!(self, Self::Detached(_))
    }

    pub const fn is_hidden(self) -> bool {
        matches!(self, Self::Hidden(_))
    }

    pub const fn is_recovering(self) -> bool {
        matches!(self, Self::Recovering(_))
    }
}

/// Why the pane is in `Detached`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetachedReason {
    /// Explicitly popped out into a separate `KicadWindow` (instant re-dock available).
    PoppedOut,
    /// Detached back to the static Viewer (session kept warm in hub).
    Unmounted,
}

impl DetachedReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PoppedOut => "popped_out",
            Self::Unmounted => "unmounted",
        }
    }
}

/// Why the pane is in `Hidden`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HiddenReason {
    /// Switched to another tab/thread/viewer page (`!in_page`).
    OffPage,
    /// Saved-plot markup / comment-bar overlay owns exclusive input (PR #2600).
    MarkupOverlay,
    /// A Backplane modal, popover, palette, or menu overlaps the pane on macOS.
    CoveredByOverlay,
    /// Host window is minimized, hidden, or on another Space.
    HostNotVisible,
    /// Backplane is in native macOS full-screen Space (cross-process window cannot join).
    MacFullScreen,
    /// Another KiCad process holds the file lock and the pane is showing the lock prompt.
    LockPrompt,
}

impl HiddenReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OffPage => "off_page",
            Self::MarkupOverlay => "markup_overlay",
            Self::CoveredByOverlay => "covered_by_overlay",
            Self::HostNotVisible => "host_not_visible",
            Self::MacFullScreen => "mac_full_screen",
            Self::LockPrompt => "lock_prompt",
        }
    }
}

/// Why the pane is in `Recovering`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoverReason {
    Starting,
    WaitingClose,
    Adrift,
    Failed,
    ClosedUnexpectedly,
    Unresponsive,
    WindowsUnattached,
    MacBuried,
    StockWindows,
}

impl RecoverReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::WaitingClose => "waiting_close",
            Self::Adrift => "adrift",
            Self::Failed => "failed",
            Self::ClosedUnexpectedly => "closed_unexpectedly",
            Self::Unresponsive => "unresponsive",
            Self::WindowsUnattached => "windows_unattached",
            Self::MacBuried => "mac_buried",
            Self::StockWindows => "stock_windows",
        }
    }
}

/// Actionable recovery hint paired with a lifecycle diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryAction {
    None,
    Retry,
    PopOut,
    ReDock,
    OpenApp,
    ExitFullScreen,
}

impl RecoveryAction {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Retry => "retry",
            Self::PopOut => "pop_out",
            Self::ReDock => "re_dock",
            Self::OpenApp => "open_app",
            Self::ExitFullScreen => "exit_full_screen",
        }
    }
}

/// Structured fallback diagnostic emitted by the lifecycle state machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: &'static str,
    pub action: RecoveryAction,
}

/// Snapshot of pane + hub + window state fed into `PaneLifecycleMachine::reconcile`.
#[derive(Clone, Debug, Default)]
pub struct LifecycleInput {
    pub platform: Option<Platform>,
    pub attached: bool,
    pub has_container: bool,
    pub popped_out: bool,
    pub in_page: bool,
    pub host_visible: bool,
    pub markup_open: bool,
    pub covered_by_overlay: bool,
    pub mac_full: bool,
    pub mac_buried: bool,
    pub lock_asked: bool,
    pub have_frame: bool,
    pub adrift: bool,
    pub windows_unattached: bool,
    pub stock_windows: bool,
    pub closing_pid: bool,
    pub hub_state: String,
}

/// Result of one `reconcile` step, including side-effect directives for the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LifecycleTransition {
    pub prev: PaneLifecycle,
    pub current: PaneLifecycle,
    pub changed: bool,
    pub release_keyboard: bool,
    /// Whether to explicitly call `nc::focus(toplevel)` when releasing keyboard.
    /// False when the host window itself is not visible (minimized, Cmd+H, another Space) so we
    /// never yank macOS app activation back to Backplane behind the user's back.
    pub focus_host: bool,
    pub hide_native: bool,
    pub cancel_pending_handin: bool,
    pub diagnostic: Option<Diagnostic>,
}

/// Pure, stateful host-pane lifecycle machine owned by `KicadPane`.
#[derive(Clone, Debug)]
pub struct PaneLifecycleMachine {
    current: PaneLifecycle,
    transitions: u64,
    recover_entries: u64,
    diagnostic: Option<Diagnostic>,
}

impl Default for PaneLifecycleMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl PaneLifecycleMachine {
    pub fn new() -> Self {
        Self {
            current: PaneLifecycle::Recovering(RecoverReason::Starting),
            transitions: 0,
            recover_entries: 0,
            diagnostic: None,
        }
    }

    pub fn state(&self) -> PaneLifecycle {
        self.current
    }

    pub fn transitions(&self) -> u64 {
        self.transitions
    }

    pub fn recover_entries(&self) -> u64 {
        self.recover_entries
    }

    pub fn diagnostic(&self) -> Option<&Diagnostic> {
        self.diagnostic.as_ref()
    }

    /// Reconcile the lifecycle state from the current pane snapshot.
    ///
    /// Priority order (deterministic across all platforms):
    /// 1. Explicit detach (`popped_out`, or `!has_container && !attached` after unmount).
    /// 2. Explicit hide conditions (`markup_open` for PR #2600, `lock_asked`, `!in_page`,
    ///    `!host_visible`, macOS `mac_full`, macOS `covered_by_overlay`).
    /// 3. Recovery / error / starting states (`closing_pid`, `stock_windows`, `windows_unattached`,
    ///    `failed`, `closed_unexpectedly`, `unresponsive`, `adrift`, `mac_buried`, `!have_frame`).
    /// 4. `Embedded` when attached, on-page, visible, and holding a live frame.
    pub fn reconcile(&mut self, input: &LifecycleInput) -> LifecycleTransition {
        let plat = input.platform.unwrap_or_else(Platform::current);
        let (next, diagnostic) = Self::classify(plat, input);
        let prev = self.current;
        let changed = prev != next;
        if changed {
            self.current = next;
            self.transitions = self.transitions.saturating_add(1);
            if next.is_recovering() && !prev.is_recovering() {
                self.recover_entries = self.recover_entries.saturating_add(1);
            }
        }
        self.diagnostic = diagnostic.clone();

        let hide_native = matches!(
            next,
            PaneLifecycle::Hidden(_) | PaneLifecycle::Detached(DetachedReason::Unmounted)
        );
        let release_keyboard = changed
            && prev.is_embedded()
            && matches!(
                next,
                PaneLifecycle::Hidden(_)
                    | PaneLifecycle::Detached(DetachedReason::Unmounted)
                    | PaneLifecycle::Recovering(
                        RecoverReason::Failed
                            | RecoverReason::ClosedUnexpectedly
                            | RecoverReason::Unresponsive
                            | RecoverReason::WaitingClose
                            | RecoverReason::WindowsUnattached
                    )
            );
        let focus_host = release_keyboard
            && input.host_visible
            && !matches!(
                next,
                PaneLifecycle::Hidden(HiddenReason::HostNotVisible | HiddenReason::MacFullScreen)
            );
        let cancel_pending_handin = matches!(
            next,
            PaneLifecycle::Hidden(
                HiddenReason::OffPage
                    | HiddenReason::MarkupOverlay
                    | HiddenReason::CoveredByOverlay
                    | HiddenReason::HostNotVisible
                    | HiddenReason::MacFullScreen
                    | HiddenReason::LockPrompt
            ) | PaneLifecycle::Detached(DetachedReason::Unmounted)
        );

        LifecycleTransition {
            prev,
            current: next,
            changed,
            release_keyboard,
            focus_host,
            hide_native,
            cancel_pending_handin,
            diagnostic,
        }
    }

    fn classify(plat: Platform, i: &LifecycleInput) -> (PaneLifecycle, Option<Diagnostic>) {
        // 1. Detached states
        if i.popped_out {
            return (
                PaneLifecycle::Detached(DetachedReason::PoppedOut),
                Some(Diagnostic {
                    code: "detached_popped_out",
                    action: RecoveryAction::ReDock,
                }),
            );
        }
        if !i.has_container && i.attached && !i.in_page {
            return (PaneLifecycle::Detached(DetachedReason::Unmounted), None);
        }

        // 2. Intentional hide states (PR #2600 markup overlay takes highest precedence over native surface)
        if i.markup_open {
            return (PaneLifecycle::Hidden(HiddenReason::MarkupOverlay), None);
        }
        if i.lock_asked {
            return (PaneLifecycle::Hidden(HiddenReason::LockPrompt), None);
        }
        if !i.in_page {
            return (PaneLifecycle::Hidden(HiddenReason::OffPage), None);
        }
        if plat == Platform::MacOs && i.mac_full {
            return (
                PaneLifecycle::Hidden(HiddenReason::MacFullScreen),
                Some(Diagnostic {
                    code: "mac_full_screen",
                    action: RecoveryAction::PopOut,
                }),
            );
        }
        if !i.host_visible {
            return (PaneLifecycle::Hidden(HiddenReason::HostNotVisible), None);
        }
        if plat == Platform::MacOs && i.covered_by_overlay {
            return (PaneLifecycle::Hidden(HiddenReason::CoveredByOverlay), None);
        }

        // 3. Recovering / diagnostic states
        if i.closing_pid || i.hub_state == "closing" {
            return (
                PaneLifecycle::Recovering(RecoverReason::WaitingClose),
                Some(Diagnostic {
                    code: "waiting_close",
                    action: RecoveryAction::None,
                }),
            );
        }
        if plat == Platform::Windows && i.stock_windows {
            return (
                PaneLifecycle::Recovering(RecoverReason::StockWindows),
                Some(Diagnostic {
                    code: "stock_windows",
                    action: RecoveryAction::OpenApp,
                }),
            );
        }
        if plat == Platform::Windows && i.windows_unattached {
            return (
                PaneLifecycle::Recovering(RecoverReason::WindowsUnattached),
                Some(Diagnostic {
                    code: "windows_unattached",
                    action: RecoveryAction::OpenApp,
                }),
            );
        }
        match i.hub_state.as_str() {
            "failed" => {
                return (
                    PaneLifecycle::Recovering(RecoverReason::Failed),
                    Some(Diagnostic {
                        code: "start_failed",
                        action: RecoveryAction::Retry,
                    }),
                );
            }
            "closed_unexpectedly" => {
                return (
                    PaneLifecycle::Recovering(RecoverReason::ClosedUnexpectedly),
                    Some(Diagnostic {
                        code: "closed_unexpectedly",
                        action: RecoveryAction::Retry,
                    }),
                );
            }
            "unresponsive" => {
                return (
                    PaneLifecycle::Recovering(RecoverReason::Unresponsive),
                    Some(Diagnostic {
                        code: "unresponsive",
                        action: RecoveryAction::Retry,
                    }),
                );
            }
            "stopped" => {
                return (
                    PaneLifecycle::Recovering(RecoverReason::Starting),
                    Some(Diagnostic {
                        code: "stopped",
                        action: RecoveryAction::Retry,
                    }),
                );
            }
            _ => {}
        }
        if i.adrift {
            return (
                PaneLifecycle::Recovering(RecoverReason::Adrift),
                Some(Diagnostic {
                    code: "adrift_reattaching",
                    action: RecoveryAction::Retry,
                }),
            );
        }
        if plat == Platform::MacOs && i.mac_buried {
            return (
                PaneLifecycle::Recovering(RecoverReason::MacBuried),
                Some(Diagnostic {
                    code: "mac_zorder_buried",
                    action: RecoveryAction::PopOut,
                }),
            );
        }
        if !i.attached || !i.has_container || !i.have_frame {
            return (PaneLifecycle::Recovering(RecoverReason::Starting), None);
        }

        // 4. Embedded
        (PaneLifecycle::Embedded, None)
    }

    /// Serialize lifecycle & diagnostic state for `KicadPane::report()`.
    pub fn as_json(&self) -> Value {
        let detail = match self.current {
            PaneLifecycle::Embedded => Value::Null,
            PaneLifecycle::Detached(r) => json!(r.as_str()),
            PaneLifecycle::Hidden(r) => json!(r.as_str()),
            PaneLifecycle::Recovering(r) => json!(r.as_str()),
        };
        json!({
            "state": self.current.name(),
            "reason": detail,
            "transitions": self.transitions,
            "recover_entries": self.recover_entries,
            "diagnostic": self.diagnostic.as_ref().map(|d| json!({
                "code": d.code,
                "action": d.action.as_str(),
            })),
        })
    }
}

/// Pure cross-platform focus arbitration gate: whether KiCad is permitted to hold or acquire
/// keyboard focus right now. Preserves PR #2600 (markup/comment-bar exclusive input) and prevents
/// background/hidden/recovering panes from stealing Backplane composer focus.
pub fn should_accept_kicad_focus(
    lifecycle: PaneLifecycle,
    markup_open: bool,
    input_off: bool,
    in_page: bool,
) -> bool {
    if markup_open || input_off || !in_page {
        return false;
    }
    matches!(
        lifecycle,
        PaneLifecycle::Embedded | PaneLifecycle::Detached(DetachedReason::PoppedOut)
    )
}

/// macOS: convert a pane rectangle `pane_px` (physical pixels relative to contentView top-left)
/// into top-left-origin primary-display screen points for KiCad's `SetHostGeometry`.
///
/// Handles 1x, 2x Retina, fractional scales, and multi-monitor setups where secondary displays
/// sit to the left (negative X) or above (negative top-left Y) the primary display.
/// Returns `None` on non-finite inputs, invalid scale, or out-of-range coordinates.
pub fn mac_screen_rect_points(
    content_x: f64,
    content_y: f64,
    content_h: f64,
    primary_h: f64,
    pane_px: R,
    backing_scale: f64,
) -> Option<(i32, i32, i32, i32)> {
    if !(content_x.is_finite()
        && content_y.is_finite()
        && content_h.is_finite()
        && primary_h.is_finite()
        && backing_scale.is_finite()
        && primary_h > 0.0
        && backing_scale > 0.0)
    {
        return None;
    }
    let pane = sane_rect(pane_px)?;
    let scale = backing_scale.max(1.0);
    let top_y = primary_h - (content_y + content_h);
    let sx = (content_x + pane.x as f64 / scale).round();
    let sy = (top_y + pane.y as f64 / scale).round();
    let sright = (content_x + (pane.x as f64 + pane.w as f64) / scale).round();
    let sbottom = (top_y + (pane.y as f64 + pane.h as f64) / scale).round();
    let (sw, sh) = (sright - sx, sbottom - sy);
    let lim = MAX_COORD as f64;
    if sx.abs() >= lim || sy.abs() >= lim || sw <= 0.0 || sh <= 0.0 || sw >= lim || sh >= lim {
        return None;
    }
    Some((sx as i32, sy as i32, sw as i32, sh as i32))
}

/// macOS: whether any substantive Backplane overlay (popover, dropdown menu, context menu, palette,
/// or modal >= 12x12 pt) painted after the pane's own content intersects the pane.
///
/// Unlike Linux (`XShapeCombineRectangles`) and Windows (`SetWindowRgn`), macOS cannot punch holes
/// through another process's borderless window, so any Backplane popover/menu overlapping the pane
/// must hide KiCad's frame while open so the popover renders cleanly OVER the KiCad rect.
pub fn mac_overlay_intersects(pane: (f32, f32), over: &[(f32, f32)]) -> bool {
    pane.0 > 0.0
        && pane.1 > 0.0
        && over
            .iter()
            .any(|(w, h)| w.is_finite() && h.is_finite() && *w >= 12.0 && *h >= 12.0)
}

/// macOS: live pane rect to use during `mac_watch` window-move tracking.
/// Never returns a stale `last_pane_px` when the pane currently has no drawn hitbox (`!has_hitbox`).
pub fn mac_watch_live_rect(has_hitbox: bool, last_pane_px: Option<R>) -> Option<R> {
    if !has_hitbox {
        return None;
    }
    last_pane_px.and_then(sane_rect)
}

/// Windows Per-Monitor V2 DPI helper: convert logical GPUI bounds and a Win32 window DPI
/// (`GetDpiForWindow`, e.g. 96 = 100%, 120 = 125%, 144 = 150%, 192 = 200%) into a validated
/// physical pixel `R` for `SetWindowPos` / `BackplaneKiCadEmbedHolder`.
pub fn win_dpi_rect(
    logical_x: f32,
    logical_y: f32,
    logical_w: f32,
    logical_h: f32,
    window_dpi: u32,
) -> Option<R> {
    if window_dpi < 48 || window_dpi > 960 {
        return None;
    }
    let scale = window_dpi as f32 / 96.0;
    pane_rect_from_f32(logical_x, logical_y, logical_w, logical_h, scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_ready(platform: Platform) -> LifecycleInput {
        LifecycleInput {
            platform: Some(platform),
            attached: true,
            has_container: true,
            popped_out: false,
            in_page: true,
            host_visible: true,
            markup_open: false,
            covered_by_overlay: false,
            mac_full: false,
            mac_buried: false,
            lock_asked: false,
            have_frame: true,
            adrift: false,
            windows_unattached: false,
            stock_windows: false,
            closing_pid: false,
            hub_state: "ready".into(),
        }
    }

    #[test]
    fn lifecycle_embedded_hidden_embedded_across_all_platforms() {
        for plat in [Platform::Linux, Platform::Windows, Platform::MacOs] {
            let mut m = PaneLifecycleMachine::new();
            assert_eq!(m.state(), PaneLifecycle::Recovering(RecoverReason::Starting));

            let t1 = m.reconcile(&base_ready(plat));
            assert_eq!(t1.current, PaneLifecycle::Embedded);
            assert!(t1.changed);
            assert!(!t1.release_keyboard);
            assert!(!t1.hide_native);

            // Tab switch away -> Hidden(OffPage) and release keyboard
            let mut off = base_ready(plat);
            off.in_page = false;
            let t2 = m.reconcile(&off);
            assert_eq!(t2.current, PaneLifecycle::Hidden(HiddenReason::OffPage));
            assert!(t2.release_keyboard);
            assert!(t2.hide_native);
            assert!(t2.cancel_pending_handin);

            // Switch back -> Embedded
            let t3 = m.reconcile(&base_ready(plat));
            assert_eq!(t3.current, PaneLifecycle::Embedded);
            assert!(t3.changed);
            assert!(!t3.hide_native);
        }
    }

    #[test]
    fn lifecycle_markup_overlay_blocks_kicad_focus_pr2600() {
        for plat in [Platform::Linux, Platform::Windows, Platform::MacOs] {
            let mut m = PaneLifecycleMachine::new();
            m.reconcile(&base_ready(plat));

            let mut markup = base_ready(plat);
            markup.markup_open = true;
            let t = m.reconcile(&markup);
            assert_eq!(t.current, PaneLifecycle::Hidden(HiddenReason::MarkupOverlay));
            assert!(t.release_keyboard);
            assert!(t.hide_native);
            assert!(t.cancel_pending_handin);
            assert!(!should_accept_kicad_focus(t.current, true, false, true));
            assert!(!should_accept_kicad_focus(PaneLifecycle::Embedded, true, false, true));
            assert!(!should_accept_kicad_focus(PaneLifecycle::Embedded, false, true, true));
            assert!(should_accept_kicad_focus(PaneLifecycle::Embedded, false, false, true));
        }
    }

    #[test]
    fn lifecycle_detach_popout_and_redock() {
        let mut m = PaneLifecycleMachine::new();
        m.reconcile(&base_ready(Platform::MacOs));

        let mut popped = base_ready(Platform::MacOs);
        popped.popped_out = true;
        let t = m.reconcile(&popped);
        assert_eq!(t.current, PaneLifecycle::Detached(DetachedReason::PoppedOut));
        assert_eq!(t.diagnostic.as_ref().map(|d| d.action), Some(RecoveryAction::ReDock));
        assert!(should_accept_kicad_focus(t.current, false, false, true));

        let t2 = m.reconcile(&base_ready(Platform::MacOs));
        assert_eq!(t2.current, PaneLifecycle::Embedded);
        assert!(t2.diagnostic.is_none());
    }

    #[test]
    fn lifecycle_macos_overlay_fullscreen_and_buried_diagnostics() {
        let mut m = PaneLifecycleMachine::new();
        m.reconcile(&base_ready(Platform::MacOs));

        let mut ov = base_ready(Platform::MacOs);
        ov.covered_by_overlay = true;
        let t_ov = m.reconcile(&ov);
        assert_eq!(t_ov.current, PaneLifecycle::Hidden(HiddenReason::CoveredByOverlay));
        assert!(t_ov.hide_native);
        assert!(t_ov.release_keyboard);

        let mut fs = base_ready(Platform::MacOs);
        fs.mac_full = true;
        let t_fs = m.reconcile(&fs);
        assert_eq!(t_fs.current, PaneLifecycle::Hidden(HiddenReason::MacFullScreen));
        assert_eq!(t_fs.diagnostic.as_ref().map(|d| d.action), Some(RecoveryAction::PopOut));

        let mut buried = base_ready(Platform::MacOs);
        buried.mac_buried = true;
        let t_b = m.reconcile(&buried);
        assert_eq!(t_b.current, PaneLifecycle::Recovering(RecoverReason::MacBuried));
        assert_eq!(t_b.diagnostic.as_ref().map(|d| d.action), Some(RecoveryAction::PopOut));
    }

    #[test]
    fn lifecycle_windows_unattached_and_stock_diagnostics() {
        let mut m = PaneLifecycleMachine::new();
        let mut unattached = base_ready(Platform::Windows);
        unattached.have_frame = false;
        unattached.windows_unattached = true;
        let t = m.reconcile(&unattached);
        assert_eq!(t.current, PaneLifecycle::Recovering(RecoverReason::WindowsUnattached));
        assert_eq!(t.diagnostic.as_ref().map(|d| d.action), Some(RecoveryAction::OpenApp));

        let mut stock = base_ready(Platform::Windows);
        stock.stock_windows = true;
        let t2 = m.reconcile(&stock);
        assert_eq!(t2.current, PaneLifecycle::Recovering(RecoverReason::StockWindows));
        assert_eq!(t2.diagnostic.as_ref().map(|d| d.action), Some(RecoveryAction::OpenApp));
    }

    #[test]
    fn lifecycle_json_report_shape() {
        let mut m = PaneLifecycleMachine::new();
        m.reconcile(&base_ready(Platform::Linux));
        let j = m.as_json();
        assert_eq!(j["state"], "embedded");
        assert!(j["reason"].is_null());
        assert_eq!(j["transitions"], 1);
    }

    #[test]
    fn mac_screen_rect_points_retina_and_multimonitor() {
        // Primary 1440x900 display, 2x Retina, window content at (100, 100) height 700
        // top_y = 900 - (100 + 700) = 100
        // pane_px at (400, 120) 1200x1000 physical -> (200, 60) 600x500 points
        let r = mac_screen_rect_points(
            100.0,
            100.0,
            700.0,
            900.0,
            R { x: 400, y: 120, w: 1200, h: 1000 },
            2.0,
        );
        assert_eq!(r, Some((300, 160, 600, 500)));

        // Secondary display to the left of primary (negative X) and above primary (content_y > primary_h)
        let r_multi = mac_screen_rect_points(
            -1200.0,
            1000.0,
            600.0,
            900.0,
            R { x: 20, y: 40, w: 800, h: 600 },
            2.0,
        );
        // top_y = 900 - 1600 = -700; sx = -1200 + 10 = -1190; sy = -700 + 20 = -680
        assert_eq!(r_multi, Some((-1190, -680, 400, 300)));

        // Invalid inputs rejected
        assert_eq!(mac_screen_rect_points(f64::NAN, 0.0, 500.0, 900.0, R { x: 0, y: 0, w: 100, h: 100 }, 2.0), None);
        assert_eq!(mac_screen_rect_points(0.0, 0.0, 500.0, 0.0, R { x: 0, y: 0, w: 100, h: 100 }, 2.0), None);
        assert_eq!(mac_screen_rect_points(0.0, 0.0, 500.0, 900.0, R { x: 0, y: 0, w: 0, h: 100 }, 2.0), None);
    }

    #[test]
    fn mac_overlay_intersects_detects_popovers_and_menus() {
        assert!(!mac_overlay_intersects((800.0, 600.0), &[]));
        assert!(!mac_overlay_intersects((800.0, 600.0), &[(8.0, 8.0)]));
        assert!(mac_overlay_intersects((800.0, 600.0), &[(180.0, 220.0)]));
        assert!(mac_overlay_intersects((800.0, 600.0), &[(800.0, 600.0)]));
        assert!(!mac_overlay_intersects((0.0, 600.0), &[(180.0, 220.0)]));
    }

    #[test]
    fn win_dpi_rect_scales_per_monitor_v2() {
        // 100% (96 DPI)
        assert_eq!(
            win_dpi_rect(100.0, 50.0, 800.0, 600.0, 96),
            Some(R { x: 100, y: 50, w: 800, h: 600 })
        );
        // 125% (120 DPI) — edge-snapped: right = round((100+800)*1.25)=1125 -> 1125-125=1000; bottom = round((50+600)*1.25)=813 -> 813-63=750
        assert_eq!(
            win_dpi_rect(100.0, 50.0, 800.0, 600.0, 120),
            Some(R { x: 125, y: 63, w: 1000, h: 750 })
        );
        // Fractional seam check at 150% (144 DPI): adjacent panes [0, 333.33] and [333.33, 666.67] tile with 0px gap
        let left = win_dpi_rect(0.0, 0.0, 333.33, 200.0, 144).unwrap();
        let right = win_dpi_rect(333.33, 0.0, 333.34, 200.0, 144).unwrap();
        assert_eq!(left.x + left.w, right.x);
        // 150% (144 DPI)
        assert_eq!(
            win_dpi_rect(100.0, 50.0, 800.0, 600.0, 144),
            Some(R { x: 150, y: 75, w: 1200, h: 900 })
        );
        // 200% (192 DPI)
        assert_eq!(
            win_dpi_rect(100.0, 50.0, 800.0, 600.0, 192),
            Some(R { x: 200, y: 100, w: 1600, h: 1200 })
        );
        // Reject bogus DPI
        assert_eq!(win_dpi_rect(0.0, 0.0, 100.0, 100.0, 0), None);
        assert_eq!(win_dpi_rect(0.0, 0.0, 100.0, 100.0, 2000), None);
    }

    #[test]
    fn lifecycle_host_not_visible_releases_keys_without_yanking_host_focus() {
        let mut m = PaneLifecycleMachine::new();
        m.reconcile(&base_ready(Platform::MacOs));

        // Minimize / Space switch: release internal keyboard ownership, but NEVER focus_host
        let mut minimized = base_ready(Platform::MacOs);
        minimized.host_visible = false;
        let t = m.reconcile(&minimized);
        assert_eq!(t.current, PaneLifecycle::Hidden(HiddenReason::HostNotVisible));
        assert!(t.release_keyboard);
        assert!(!t.focus_host, "must not yank macOS activation when host is hidden/minimized");

        // Restore -> Embedded, then cover with Backplane overlay -> release_keyboard AND focus_host
        m.reconcile(&base_ready(Platform::MacOs));
        let mut covered = base_ready(Platform::MacOs);
        covered.covered_by_overlay = true;
        let t2 = m.reconcile(&covered);
        assert_eq!(t2.current, PaneLifecycle::Hidden(HiddenReason::CoveredByOverlay));
        assert!(t2.release_keyboard);
        assert!(t2.focus_host, "overlay on visible host should return focus to Backplane");
    }

    #[test]
    fn mac_watch_live_rect_never_returns_stale_rect_without_hitbox() {
        let valid = Some(R { x: 100, y: 80, w: 600, h: 500 });
        assert_eq!(mac_watch_live_rect(true, valid), valid);
        assert_eq!(mac_watch_live_rect(false, valid), None);
        assert_eq!(mac_watch_live_rect(true, None), None);
        assert_eq!(mac_watch_live_rect(true, Some(R { x: 0, y: 0, w: 0, h: 500 })), None);
    }
}
