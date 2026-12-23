//! The side-by-side notice: one line under the top bar while the hub says it is serving a copy (`sideBySide`, in /hello and the view's info).
//! Nothing is drawn without the flag. Square corners, theme tokens only.
use crate::theme;
use gpui::{prelude::*, *};
use serde_json::Value;

/// The words, exactly as agreed with the switch-over lane.
pub const TEXT: &str = /* i18n-ok: the English words; drawn through tr */ "This is a copy of your data. Agents you start here run in your real project folders: their file changes are real, and going back does not undo them. Nothing else runs by itself.";
/// The strip's height in px.
pub const H: f32 = 36.;

fn truthy(v: &Value) -> bool { match v { Value::Bool(b) => *b, Value::String(s) => matches!(s.as_str(), "1" | "true" | "on" | "yes"), Value::Number(n) => n.as_u64() == Some(1), _ => false } }
/// Whether the hub says this is a side-by-side copy: the picture's own `sideBySide`, or the view info key of that name.
pub fn side_by_side(data: &Value) -> bool { truthy(&data["sideBySide"]) || truthy(&data["info"]["sideBySide"]) }

/// The strip, or nothing.
pub fn view(light: bool, data: &Value) -> Option<AnyElement> {
    if !side_by_side(data) { return None; }
    let c = |n: &str| theme::color(light, n);
    Some(div().id("side-by-side").h(px(H)).flex_shrink_0().w_full().flex().items_center().px_3().bg(c("raise")).border_b_1().border_color(c("line")).text_size(crate::scale::tpx(11.)).line_height(crate::scale::tpx(15.)).text_color(c("text")).overflow_hidden()
        .child(crate::i18n::trs(TEXT)).into_any_element())
}

