mod client;
mod window;

pub(crate) use client::*;
pub use window::{HeadlessScreen, enable_headless_windows, set_headless_scale};
