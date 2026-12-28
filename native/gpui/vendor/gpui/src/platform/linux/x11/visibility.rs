//! Whether a window can be seen, and how often it draws when it cannot (Backplane patch, PATCH.md).
//!
//! Only the X server's own answers count: `map_state` (the window and every ancestor mapped) and VisibilityNotify's FullyObscured. A window
//! manager's hint (`_NET_WM_STATE_HIDDEN`) does not: one that sets it wrongly would slow a window the person is looking at.
//!
//! A hidden window does not stop altogether: frames carry work that is not drawing (the client tells the hub it lost the focus from `render`).
use std::time::Duration;

/// What is known about one window. Starts as visible: a window is only believed hidden on an answer that says so.
#[derive(Clone, Copy, Debug)]
pub struct X11Sight {
    viewable: bool,
    obscured: bool,
}

impl Default for X11Sight {
    fn default() -> Self {
        Self { viewable: true, obscured: false }
    }
}

impl X11Sight {
    /// Whether a pixel of the window may be on a screen.
    pub fn seen(&self) -> bool {
        self.viewable && !self.obscured
    }

    /// The server's `map_state`; `None` when it could not be asked, which counts as visible.
    pub fn set_viewable(&mut self, viewable: Option<bool>) {
        self.viewable = viewable.unwrap_or(true);
    }

    /// VisibilityNotify. The server sends one each time the window becomes viewable, so an old answer never outlives a hidden spell.
    /// Also called with `false` when the person's input or an Expose reached the window: it is on screen, whatever was said before.
    pub fn set_obscured(&mut self, obscured: bool) {
        self.obscured = obscured;
    }
}

/// How long a hidden window waits for its next tick, after `ticks` of them. The first come soon, so what the change itself brought (the
/// focus lost) and the first frames of a window opened out of sight are not a second late each. On each tick the server is asked again
/// whether the window can be seen, so no lost event can keep it hidden for longer than this.
pub fn x11_hidden_wait(ticks: u32) -> Duration {
    Duration::from_millis(if ticks < 3 { 100 } else { 1000 })
}
