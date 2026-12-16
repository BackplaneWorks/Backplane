//! Each control keeps a single line. At widths below the combined button
//! minima the composer grows by whole rows, keeping Send and Stop usable.
use gpui::{prelude::*, px, Styled};

pub fn row() -> gpui::Div { crate::ui::action_row().w_full().relative().gap_2() }

/// The row's button height in px.
pub const H: f32 = 32.;
/// A button of the row: the row's height, its content centred vertically. (Width is the caller's: the model chip grows, the rest fit.)
pub fn fit<E: Styled>(e: E) -> E { e.h(px(H)).flex().items_center().whitespace_nowrap() }

#[cfg(test)]
mod tests { use super::*; use core::prelude::v1::test; #[test] fn one_height() { assert_eq!(H, 32.); } }
