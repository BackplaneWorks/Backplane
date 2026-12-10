//! The viewers' mouse bindings as the person set them (Settings, Mouse and trackpad; the table is host/src/mouse.rs, shared by path). The hub's
//! data carries the three settings; `apply` keeps them here, so a viewer page, which holds no hub data, asks `plot()` or `solid()` on each event.
//! This is the one place a viewer learns what an input means: no viewer names a mouse button of its own (tests below grep for it).
use crate::mouse::{Button, Kind, Mods, Scheme};
use gpui::{Modifiers, MouseButton};
use std::sync::Mutex;

/// The three buttons a viewer listens to; the table decides what each does.
pub const BUTTONS: [MouseButton; 3] = [MouseButton::Left, MouseButton::Middle, MouseButton::Right];
static SET: Mutex<(String, String, bool, bool)> = Mutex::new((String::new(), String::new(), false, true));
/// What the Back and Forward buttons do (`mouse.nav`), from the same object.
static NAV: Mutex<crate::mouse::Nav> = Mutex::new(crate::mouse::Nav::History);

/// Take the hub's `mouse` object ({"2d", "3d", "invert", "natural", "nav"}); nothing there leaves what was.
pub fn apply(m: &serde_json::Value) {
    if !m.is_object() { return }
    if let Ok(mut s) = SET.lock() {
        *s = (
            m["2d"].as_str().unwrap_or("").to_string(),
            m["3d"].as_str().unwrap_or("").to_string(),
            crate::mouse::inverted(m["invert"].as_str().unwrap_or("")),
            crate::mouse::natural_scroll(m["natural"].as_str().unwrap_or("")),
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
pub fn scheme(kind: Kind) -> Scheme { let t = SET.lock().map(|s| if kind == Kind::Plot { s.0.clone() } else { s.1.clone() }).unwrap_or_default(); Scheme::parse(kind, &t) }
pub fn plot() -> Scheme { scheme(Kind::Plot) }
pub fn solid() -> Scheme { scheme(Kind::Solid) }
/// The person's zoom direction.
pub fn invert() -> bool { SET.lock().map_or(false, |s| s.2) }
/// Whether trackpad / scroll pan uses natural scroll direction (`true` by default, `false` when reversed).
pub fn natural_scroll() -> bool { SET.lock().map_or(true, |s| s.3) }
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
    use super::*;
    /// No viewer names a mouse button for itself: what a button does comes from the table. (Left is allowed where it is not a binding: a tool's own button.)
    #[test] fn the_viewers_name_no_middle_or_right_button_and_no_modifier_of_their_own() {
        for f in ["screens/plotview.rs", "viewers/solid.rs"] {
            let src = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(f)).unwrap();
            let body = src.split("#[cfg(test)]").next().unwrap();
            for bad in ["MouseButton::Middle", "MouseButton::Right", "modifiers.control", "modifiers.shift", "modifiers.alt", "e.modifiers.control"] { assert!(!body.contains(bad), "{f} handles {bad} itself: it goes through mousecfg"); }
            assert!(body.contains("mousecfg::"), "{f} reads the table");
        }
    }
    #[test] fn a_hub_object_sets_the_schemes() {
        apply(&serde_json::json!({"2d": "legacy", "3d": "kicad;wheel=pan", "invert": "on", "natural": "off"}));
        assert_eq!(plot().base, crate::mouse::Preset::Legacy); assert!(invert()); assert!(!natural_scroll());
        assert_eq!(solid().wheels[0], crate::mouse::Action::Pan);
        apply(&serde_json::json!({"2d": "", "3d": "", "invert": "", "natural": ""}));
        assert_eq!(plot().base, crate::mouse::Preset::Kicad); assert!(!invert()); assert!(natural_scroll());
        // the Back and Forward buttons: the history unless the hub says otherwise (an older hub sends no `nav`)
        assert_eq!(nav(), crate::mouse::Nav::History); assert!(nav_pages());
        apply(&serde_json::json!({"nav": "threads"})); assert_eq!(nav(), crate::mouse::Nav::Threads); assert!(nav_pages());
        apply(&serde_json::json!({"nav": "off"})); assert_eq!(nav(), crate::mouse::Nav::Off); assert!(!nav_pages());
        apply(&serde_json::Value::Null); assert_eq!(nav(), crate::mouse::Nav::Off, "no object leaves what was");
        apply(&serde_json::json!({})); assert_eq!(nav(), crate::mouse::Nav::History);
    }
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
}
