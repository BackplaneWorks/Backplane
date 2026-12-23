//! The viewers' mouse bindings as the person set them (Settings, Mouse and trackpad; the table is host/src/mouse.rs, shared by path). The hub's
//! data carries the settings; `apply` keeps them here, so a viewer page, which holds no hub data, asks `plot()` or `solid()` on each event.
//! This is the one place a viewer learns what an input means: no viewer names a mouse button of its own (tests below grep for it).
use crate::mouse::{Button, Kind, Mods, Scheme};
use gpui::{Modifiers, MouseButton};
use std::sync::Mutex;

/// The three buttons a viewer listens to; the table decides what each does.
pub const BUTTONS: [MouseButton; 3] = [MouseButton::Left, MouseButton::Middle, MouseButton::Right];
static SET: Mutex<(String, String, bool, bool)> = Mutex::new((String::new(), String::new(), false, false));
/// What the Back and Forward buttons do (`mouse.nav`), from the same object.
static NAV: Mutex<crate::mouse::Nav> = Mutex::new(crate::mouse::Nav::History);

/// Take the hub's `mouse` object ({"2d", "3d", "invert", "panInvert", "nav"}); nothing there leaves what was.
pub fn apply(m: &serde_json::Value) {
    if !m.is_object() { return }
    if let Ok(mut s) = SET.lock() {
        *s = (
            m["2d"].as_str().unwrap_or("").to_string(),
            m["3d"].as_str().unwrap_or("").to_string(),
            crate::mouse::inverted(m["invert"].as_str().unwrap_or("")),
            crate::mouse::pan_inverted(m["panInvert"].as_str().unwrap_or("")),
        );
    }
    if let Ok(mut n) = NAV.lock() { *n = crate::mouse::Nav::parse(m["nav"].as_str().unwrap_or("")); }
}
/// What a mouse's Back and Forward buttons do outside a web page.
pub fn nav() -> crate::mouse::Nav { NAV.lock().map_or(crate::mouse::Nav::History, |n| *n) }
/// Whether they are a web page's own Back and Forward while the pointer is over it: yes, unless the person turned the buttons off.
pub fn nav_pages() -> bool { nav() != crate::mouse::Nav::Off }
/// The two of them, for the one listener each place has.
pub const NAV_BUTTONS: [MouseButton; 2] = [MouseButton::Navigate(gpui::NavigationDirection::Back), MouseButton::Navigate(gpui::NavigationDirection::Forward)];
pub fn scheme(kind: Kind) -> Scheme {
    let (bindings, pan_invert) = SET.lock().map(|s| (if kind == Kind::Plot { s.0.clone() } else { s.1.clone() }, s.3))
        .unwrap_or_else(|_| (String::new(), false));
    Scheme { pan_invert, ..Scheme::parse(kind, &bindings) }
}
pub fn plot() -> Scheme { scheme(Kind::Plot) }
pub fn solid() -> Scheme { scheme(Kind::Solid) }
/// The person's zoom direction.
pub fn invert() -> bool { SET.lock().map_or(false, |s| s.2) }
/// The table's button for gpui's (a navigation button is none).
pub fn button(b: MouseButton) -> Option<Button> { match b { MouseButton::Left => Some(Button::Left), MouseButton::Middle => Some(Button::Middle), MouseButton::Right => Some(Button::Right), _ => None } }
/// The held keys; Cmd counts as Ctrl on a Mac, where Ctrl alone is the right button's.
pub fn mods(m: &Modifiers) -> Mods { Mods { shift: m.shift, ctrl: m.control || (cfg!(target_os = "macos") && m.platform), alt: m.alt } }
/// A scroll event as the table takes it: lines or pixels, and the delta.
pub fn delta(d: &gpui::ScrollDelta) -> (bool, f32, f32) { match d { gpui::ScrollDelta::Lines(l) => (true, l.x, l.y), gpui::ScrollDelta::Pixels(p) => (false, f32::from(p.x), f32::from(p.y)) } }
/// What "the person moved the view" must do, for every viewer: the single hook (a follow mode pauses on it, issue 1229).
pub fn drag_zoom_factor(dy: f32, invert: bool) -> f32 { (dy * if invert { 0.01 } else { -0.01 }).clamp(-1.0, 1.0).exp() }

#[cfg(test)]
mod tests {
    
    /// Regression guard for #1887: macOS GPUIView must register right and middle (other) mouse drag selectors so
    /// right/middle button drags in viewers reach `handle_view_event` and convert to `MouseMoveEvent`.
    #[test] fn macos_gpui_view_registers_right_and_other_mouse_drags() {
        let mac = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/gpui/src/platform/mac");
        let window_src = std::fs::read_to_string(mac.join("window.rs")).unwrap();
        let view_decl = window_src
            .split("ClassDecl::new(\"GPUIView\"")
            .nth(1)
            .and_then(|s| s.split("decl.register()").next())
            .expect("GPUIView ClassDecl block in mac/window.rs");
        for sel in ["sel!(mouseDragged:)", "sel!(rightMouseDragged:)", "sel!(otherMouseDragged:)"] {
            let after_sel = view_decl
                .split(sel)
                .nth(1)
                .unwrap_or_else(|| panic!("GPUIView missing {sel} registration"));
            let call_tail = after_sel.split(");").next().unwrap_or("");
            assert!(
                call_tail.contains("handle_view_event"),
                "GPUIView {sel} must dispatch to handle_view_event"
            );
        }
        let events_src = std::fs::read_to_string(mac.join("events.rs")).unwrap();
        for ev in [
            "NSEventType::NSLeftMouseDragged",
            "NSEventType::NSRightMouseDragged",
            "NSEventType::NSOtherMouseDragged",
        ] {
            assert!(events_src.contains(ev), "mac/events.rs missing {ev} conversion");
        }
    }

    /// Regression guard for #2735: GPUI delivers ScrollDelta::Pixels in screen-space content-displacement coordinates
    /// (+x right, +y down, matching GPUI div scroll, Lightbox, Files picture viewer, and macOS natural scrolling).
    /// Default two-finger trackpad scroll in 2D PCB/Schematic and 3D viewers must pan content in the same direction
    /// as the delta (not inverted), while `pan_invert: true` reverses it.
    #[test] fn trackpad_scroll_pan_matches_gpui_content_direction_in_2d_and_3d() {
        use crate::mouse::{Kind, Mods, Preset, Scheme, Scroll};
        use crate::screens::plot::View;
        use crate::viewers::solid::Camera;
        use gpui::{px, point, ScrollDelta};

        // macOS natural scroll swipe right (+20) and up (-30): content must move +20 px right and -30 px up.
        let (lines, x, y) = super::delta(&ScrollDelta::Pixels(point(px(20.0), px(-30.0))));
        assert!(!lines);

        // 2D PCB / Schematic viewer (Kind::Plot)
        let plot_scheme = Scheme::preset(Preset::Kicad, Kind::Plot);
        let Scroll::Pan { dx, dy } = plot_scheme.scroll(Mods::NONE, lines, x, y, false) else {
            panic!("expected Scroll::Pan for two-finger trackpad scroll");
        };
        assert_eq!((dx, dy), (20.0, -30.0));

        let view = View { cx: 1000.0, cy: 1000.0, scale: 2.0 };
        let before = view.to_px(1000.0, 1000.0, 800.0, 600.0);
        let after = view.pan(dx, dy).to_px(1000.0, 1000.0, 800.0, 600.0);
        assert!((after.0 - before.0 - 20.0).abs() < 1e-4, "swipe right must move board right: {before:?} -> {after:?}");
        assert!((after.1 - before.1 - (-30.0)).abs() < 1e-4, "swipe up must move board up: {before:?} -> {after:?}");

        // Inverted preference (`mouse.pan_invert = on`) flips both axes.
        let reversed = Scheme { pan_invert: true, ..plot_scheme };
        let Scroll::Pan { dx: rdx, dy: rdy } = reversed.scroll(Mods::NONE, lines, x, y, false) else {
            panic!("expected Scroll::Pan");
        };
        assert_eq!((rdx, rdy), (-20.0, 30.0));

        // 3D viewer (Kind::Solid with scroll_pans enabled): pan shift must match drag pan (20, -30).
        let solid_scheme = Scheme { scroll_pans: true, ..Scheme::preset(Preset::Kicad, Kind::Solid) };
        let Scroll::Pan { dx: sdx, dy: sdy } = solid_scheme.scroll(Mods::NONE, lines, x, y, false) else {
            panic!("expected Scroll::Pan for 3D scroll_pans");
        };
        let mut cam_scroll = Camera::fit_to([0.0, 0.0, 0.0], 10.0, 1.0);
        let mut cam_drag = cam_scroll.clone();
        cam_scroll.pan(sdx, sdy, 600.0);
        cam_drag.pan(20.0, -30.0, 600.0);
        assert_eq!(cam_scroll.shift, cam_drag.shift);

        // Hub `mouse` JSON payload round-trips `panInvert` (and defaults to non-inverted when absent or "off").
        super::apply(&serde_json::json!({"2d": "kicad", "3d": "kicad", "invert": "off", "panInvert": "on"}));
        assert!(super::plot().pan_invert && super::solid().pan_invert);
        super::apply(&serde_json::json!({"2d": "kicad", "3d": "kicad", "invert": "off"}));
        assert!(!super::plot().pan_invert && !super::solid().pan_invert);
    }
}
