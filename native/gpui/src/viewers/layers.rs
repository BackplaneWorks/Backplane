//! Board and schematic layers as the hub decides them (viewer.off / dim / lift bit masks, viewer.layerList rows): which chunks are drawn, which
//! dimmed to a quarter, which one last. The phones and the web draw exactly this from the same fields (core/layers `Lyr.masks`, Plot.kt
//! `shown`/`dimmed`/`lift`). The client never decides a mask: a row press or Ctrl+H is a view action and the hub's next picture carries the new masks.
use crate::{hub::Command, i18n::trs, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::collections::BTreeMap;

pub const DIM: f32 = 0.25;
/// Deeper dim alpha for Net-Color / Neon PDN mode so 4+ stacked inner pours do not wash out the focused layer.
pub const DIM_NET: f32 = 0.08;
pub const NO_LIFT: u32 = 255;

/// Whether a plot frame is rendered in host Cadence Allegro Net-Color / PDN mode (`5|...`).
pub fn is_net_color(frame_key: &str) -> bool { frame_key.starts_with("5|") }

/// Whether a plot supports toggling Net-Color / PDN mode (live Boards — not Schematics or Gerber sets).
pub fn supports_net_color(frame_key: &str, gerbers: bool) -> bool {
    !gerbers && (frame_key.starts_with("0|") || frame_key.starts_with("5|"))
}

/// Compact Cadence Allegro Net-Color / PDN legend entries matching host `plotgen::NET_PALETTE`.
/* i18n-ok: technical electrical rail and bus abbreviations */
pub const NET_LEGEND: &[(u32, &str)] = &[(0x1e78ff, "GND"), (0xffe600, "+5V/PWR"), (0xff1e90, "+3V3"), (0x39ff14, "1.35/1.8V"), (0xff8c32, "CORE"), (0xb24bff, "VREF"), (0x00ffa6, "SW/REG"), (0xff2438, "CLK/DQS"), (0x00f0ff, "DATA"), (0x00d4b8, "ADDR")]; // i18n-ok: electrical net abbreviations

/// Floating Net-Color / PDN legend HUD chip shown at the bottom-right of the board canvas while Net-Color mode is active.
pub fn net_legend_el() -> AnyElement {
    let items = NET_LEGEND.iter().map(|&(col, label)| {
        div().flex().items_center().gap_1()
            .child(div().size(px(8.)).rounded(px(1.)).bg(rgb(col)))
            .child(div().text_size(crate::scale::tpx(10.)).text_color(rgb(0xd8e4ee)).child(label))
    });
    div().id("net-color-legend").absolute().right_2().bottom_2().flex().flex_wrap().items_center().gap_x_2().gap_y_1()
        .max_w(px(440.)).px_2().py_1().border_1().border_color(rgb(0x1e2c3a)).bg(rgba(0x080c12d8))
        .children(items)
        .child(div().ml_1().text_size(crate::scale::tpx(10.)).text_color(rgb(0x6c8499)).child("[N]")) // i18n-ok: shortcut hint
        .into_any_element()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Masks { pub off: u32, pub dim: u32, pub lift: u32 }
impl Default for Masks { fn default() -> Self { Masks { off: 0, dim: 0, lift: NO_LIFT } } }
/// The masks of `thread.viewer`.
pub fn masks(viewer: &Value) -> Masks {
    let g = |k: &str, d: u64| viewer[k].as_u64().unwrap_or(d) as u32;
    Masks { off: g("off", 0), dim: g("dim", 0), lift: g("lift", NO_LIFT as u64) }
}
/// The layers a comparison on this page keeps its marks to (0 every layer): the hub's `viewer.layerBits`.
pub fn bits(viewer: &Value) -> u32 { viewer["layerBits"].as_u64().unwrap_or(0) as u32 }
/// Whether Ctrl+H has a plot to act on: Board, Schematic or Split on show (a 3D mesh has no layers, and an open Diff covers the page).
pub fn cycles(thread: &Value) -> bool { !thread["diff"].is_object() && matches!(thread["viewer"]["open"].as_str(), Some("board" | "schematic" | "split")) }
/// The layers a plot has, a bit each (a layer outside 0..31 has none): the hub starts the focus on the first of them with art.
pub fn present_bits(layers: impl IntoIterator<Item = u32>) -> u32 { layers.into_iter().filter(|l| *l < 32).fold(0, |a, l| a | 1 << l) }
/// Ctrl+H's value: the pane it is for ("schematic" on Split; empty otherwise), then the plot's layers.
/* i18n-ok: an action value */ pub fn cycle_value(schematic: bool, present: u32) -> String { format!("{} {present}", if schematic { "schematic" } else { "" }) }
fn bit(mask: u32, layer: u32) -> bool { layer < 32 && (mask >> layer) & 1 == 1 }

/// What to draw and in which order, for chunks whose layers are `layers` (paint order): (index, opacity factor). Hidden layers are left out
/// (a layer outside 0..31 is always shown), dimmed ones drawn at `DIM` (or `dim_alpha` via `plan_with_dim`), the lifted layer after all the others.
pub fn plan(layers: &[u32], m: &Masks) -> Vec<(usize, f32)> {
    plan_with_dim(layers, m, DIM)
}
/// Same as `plan` with an explicit dimmed-layer opacity factor (e.g. `DIM_NET` in Neon/Nets mode so inner copper pours stay quiet).
pub fn plan_with_dim(layers: &[u32], m: &Masks, dim_alpha: f32) -> Vec<(usize, f32)> {
    let shown = |l: u32| !bit(m.off, l);
    let f = |l: u32| if bit(m.dim, l) { dim_alpha } else { 1.0 };
    let mut out: Vec<(usize, f32)> = Vec::with_capacity(layers.len());
    for lifted in [false, true] {
        for (i, l) in layers.iter().enumerate() { let l = *l; if shown(l) && (l == m.lift) == lifted { out.push((i, f(l))); } }
    }
    out
}
/// Whether a layer row is an inner copper layer (`In1.Cu`, `In2.Cu`, ...).
pub fn is_inner_copper(name: &str) -> bool {
    name.starts_with("In") && name.ends_with(".Cu") && name.len() > 5 && name[2..name.len() - 3].chars().all(|c| c.is_ascii_digit())
}
/// Inner copper layers in `rows` that need toggling to hide all (if any is currently on) or show all (if all are currently hidden): `(any_on, layer_ids)`.
pub fn inner_copper_toggle(rows: &[Row]) -> Option<(bool, Vec<u32>)> {
    let inner: Vec<&Row> = rows.iter().filter(|r| is_inner_copper(&r.name)).collect();
    if inner.is_empty() { return None }
    let any_on = inner.iter().any(|r| r.on);
    let targets: Vec<u32> = inner.into_iter().filter(|r| r.on == any_on).map(|r| r.layer).collect();
    Some((any_on, targets))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row { pub layer: u32, pub name: String, pub on: bool, pub active: bool, pub color: u32 }
#[derive(Clone, Debug, PartialEq)]
pub struct Strip { pub head: String, pub mode: u32, pub modes: bool, pub reset: bool, pub present: u32, pub rows: Vec<Row> }
/// The Layers menu: only the layers this plot has (as the phones list them), in the hub's (KiCad's) order, a comparison's marks after, each in the colour the plot draws it (`present`: layer to colour).
pub fn strip(viewer: &Value, present: &BTreeMap<u32, u32>) -> Strip {
    let rows = viewer["layerList"].as_array().into_iter().flatten().chain(viewer["layerMarks"].as_array().into_iter().flatten()).filter_map(|r| {
        let layer = r["layer"].as_u64()? as u32;
        present.get(&layer).map(|color| Row { layer, name: r["name"].as_str().unwrap_or("").to_string(), on: r["on"].as_bool().unwrap_or(true), active: r["active"].as_bool().unwrap_or(false), color: *color })
    }).collect();
    /* i18n-ok: drawn through trs (strip_el) */ let head = viewer["layerHead"].as_str().filter(|h| !h.is_empty()).unwrap_or("Layers").to_string();
    Strip { head, mode: viewer["layerMode"].as_u64().unwrap_or(0) as u32, modes: viewer["layerModes"].as_bool().unwrap_or(false), reset: viewer["layerReset"].as_bool().unwrap_or(false), present: present_bits(present.keys().copied()), rows }
}

/// The Layers button and, while open, its menu: All/Dim/Only (a board), a swatch per layer in its colour (show or hide it), its name (make it the active layer,
/// again: all back), Reset layers while anything differs. Stays open so several layers can be turned on and off in a row. The button is lit while a layer stands out; `key` is the focus key, for its tooltip.
pub fn toggle(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let pv = &mut this.screens.plots[0];
    if !pv.layers_open && crate::screens::popover::just_shut("layers") { return; }
    pv.layers_open = !pv.layers_open;
    cx.notify();
}

/// Escape while the Layers panel is open shuts it (main.rs's ClosePopup). True when it took the key.
pub fn escape(this: &mut Backplane, cx: &mut Context<Backplane>) -> bool {
    let layout = &this.data["thread"]["viewer"]["layout"];
    let slot = layout["focus"].as_str().and_then(|id| this.screens.plots.tile_slot(id)).filter(|_| crate::screens::viewer::is_tiled(&this.data["thread"]["viewer"])).unwrap_or(0);
    if !this.screens.plots[slot].layers_open { return false }
    this.screens.plots[slot].layers_open = false; cx.notify(); true
}
/// The open Layers panel: absolute over the canvas (the button row keeps its height, so the canvas never jumps), its own scroll past `max_h`.
pub fn panel_el(cx: &mut Context<Backplane>, slot: usize, light: bool, s: &Strip, open: bool, show_net_toggle: bool, net_color: bool, cap: f32, scroll: &ScrollHandle) -> Option<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    if !open || s.rows.is_empty() { return None; }
    // a cap of 0: as tall as the pane lets it be before it scrolls
    let mh: Length = if cap > 0. { px(cap).into() } else { relative(0.96).into() };
    let mut panel = div().id("layers-panel").absolute().top(px(4.)).left(px(12.)).max_h(mh).overflow_y_scroll().track_scroll(scroll).flex().flex_col().gap_1().p_2().border_1().border_color(c("line")).bg(c("panel")).occlude()
        // a press outside shuts it (presses inside keep it open, so several layers can be turned in a row); Escape shuts it too (`escape`)
        .on_mouse_down_out(cx.listener(move |this, _, _, cx| { this.screens.plots[slot].layers_open = false; crate::screens::popover::shut("layers"); cx.notify(); }));
    if s.modes {
        let present = s.present;
        let nets_pill = show_net_toggle.then(|| {
            let d = div().id("layer-mode-nets").px_2().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1();
            (if net_color { d.bg(rgb(0x00f0ff)).text_color(rgb(0x000000)).border_color(rgb(0x00f0ff)) } else { d.border_color(c("line")).hover(|s| s.bg(c("raise"))) })
                .tooltip(crate::keys::tip("Net & power-rail color mode (Cadence Allegro PDN view)", "N", light)) // i18n-ok: technical PDN mode tooltip
                .child("Nets") // i18n-ok: short technical toggle label
                .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("view-net-color".into(), String::new())); cx.notify(); }))
        });
        /* i18n-ok: drawn through trs */ panel = panel.child(div().flex().gap_1().children(["All", "Dim", "Only"].iter().enumerate().map(|(i, label)| {
            let on = s.mode == i as u32; let d = div().id(SharedString::from(format!("layer-mode-{i}"))).px_2().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1();
            (if on { d.bg(c("accent")).text_color(c("on-accent")).border_color(c("accent")) } else { d.border_color(c("line")).hover(|s| s.bg(c("raise"))) }).child(trs(label))
                /* i18n-ok: an action value */ .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("view-layer-mode".into(), format!("{i} {present}"))); cx.notify(); }))
        })).children(nets_pill));
    }
    for r in &s.rows {
        let (l, on, active, name) = (r.layer, r.on, r.active, r.name.clone());
        let tip_vis = if on { "Hide layer" } else { "Show layer" }; // i18n-ok: short layer visibility tooltip
        let tip_focus = "Focus this layer (click again to clear)"; // i18n-ok: short layer focus tooltip
        panel = panel.child(div().flex().items_center().justify_between().gap_2().px_1().rounded(px(2.)).text_size(crate::scale::tpx(12.))
            .when(active, |d| d.bg(c("raise")))
            .hover(|s| s.bg(c("raise")))
            .child(div().flex().items_center().gap_2().flex_1().min_w_0()
                .child(div().id(SharedString::from(format!("layer-box-{l}"))).size(px(12.)).border_1().border_color(c("line")).cursor_pointer().bg(swatch(r.color, on))
                    .tooltip(crate::keys::tip(tip_vis, "", light))
                    .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("view-layer".into(), l.to_string())); cx.notify(); })))
                .child(div().id(SharedString::from(format!("layer-name-{l}"))).flex_1().cursor_pointer().text_color(if active { c("accent") } else if on { c("text") } else { c("faint") }).child(name)
                    .tooltip(crate::keys::tip(tip_focus, "", light))
                    .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("view-layer-pick".into(), l.to_string())); cx.notify(); }))))
            .child(div().id(SharedString::from(format!("layer-eye-{l}"))).px_1().rounded(px(2.)).cursor_pointer()
                .text_size(crate::scale::tpx(10.))
                .text_color(if on { c("muted") } else { c("faint") })
                .hover(|s| s.text_color(c("text")).bg(c("bg")))
                .tooltip(crate::keys::tip(tip_vis, "", light))
                .child(if on { "Hide" } else { "Show" }) // i18n-ok: compact per-layer visibility toggle
                .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("view-layer".into(), l.to_string())); cx.notify(); }))));
    }
    let inner_btn = inner_copper_toggle(&s.rows).map(|(any_on, targets)| {
        let label = if any_on { "Hide inner" } else { "Show inner" }; // i18n-ok: compact inner-copper toggle
        let tip_inner = "Toggle all inner copper layers (In*.Cu) at once"; // i18n-ok: short technical tooltip
        div().id("layers-toggle-inner").px_1().border_1().border_color(c("line")).text_size(crate::scale::tpx(11.)).cursor_pointer()
            .text_color(if any_on { c("text") } else { c("accent") })
            .hover(|s| s.bg(c("raise")))
            .tooltip(crate::keys::tip(tip_inner, "", light))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                for l in &targets { let _ = this.tx.try_send(Command::Action("view-layer".into(), l.to_string())); }
                cx.notify();
            }))
    });
    if s.reset || inner_btn.is_some() {
        panel = panel.child(div().flex().items_center().justify_between().gap_2().pt_1()
            .children(inner_btn)
            .when(s.reset, |d| d.child(div().id("layers-reset").text_size(crate::scale::tpx(12.)).cursor_pointer().text_color(c("accent")).child(trs("Reset layers"))
                .on_click(cx.listener(|this, _, _, cx| { let _ = this.tx.try_send(Command::Action("view-layers-reset".into(), String::new())); cx.notify(); })))));
    }
    Some(panel.into_any_element())
}
/// A layer's swatch: its colour, faint while the layer is off (Side.layer's 50 of 255).
fn swatch(color: u32, on: bool) -> Rgba { rgba((color & 0xffffff) << 8 | if on { 0xff } else { 50 }) }

#[cfg(test)]
mod tests {
    use super::{masks, Masks};
    use serde_json::json;
    
    #[test] fn masks_default_to_everything_shown_nothing_lifted() {
        assert_eq!(masks(&json!({})), Masks::default());
        assert_eq!(masks(&json!({"off": 5, "dim": 2, "lift": 7})), Masks { off: 5, dim: 2, lift: 7 });
    }
    #[test] fn neon_dim_uses_deeper_alpha_and_inner_copper_toggle_targets_in_layers() {
        use super::{inner_copper_toggle, is_inner_copper, plan_with_dim, Row, DIM, DIM_NET};
        let m = Masks { off: 0, dim: 0b0110, lift: 0 };
        assert_eq!(plan_with_dim(&[0, 1, 2], &m, DIM_NET), vec![(1, DIM_NET), (2, DIM_NET), (0, 1.0)]);
        assert!(DIM_NET < DIM && DIM_NET > 0.0);
        assert!(is_inner_copper("In1.Cu") && is_inner_copper("In4.Cu") && !is_inner_copper("F.Cu") && !is_inner_copper("In.Cu"));
        let rows = vec![
            Row { layer: 0, name: "F.Cu".into(), on: true, active: false, color: 1 },
            Row { layer: 1, name: "In1.Cu".into(), on: true, active: false, color: 2 },
            Row { layer: 2, name: "In2.Cu".into(), on: false, active: false, color: 3 },
            Row { layer: 3, name: "In3.Cu".into(), on: true, active: false, color: 4 },
            Row { layer: 4, name: "B.Cu".into(), on: true, active: false, color: 5 },
        ];
        // Any inner layer on -> hides only the ones currently on
        assert_eq!(inner_copper_toggle(&rows), Some((true, vec![1, 3])));
        // All inner layers off -> shows all inner layers back
        let all_off: Vec<Row> = rows.into_iter().map(|mut r| { if is_inner_copper(&r.name) { r.on = false; } r }).collect();
        assert_eq!(inner_copper_toggle(&all_off), Some((false, vec![1, 2, 3])));
        // 2-layer board -> no inner toggle
        let two_layer = vec![Row { layer: 0, name: "F.Cu".into(), on: true, active: false, color: 1 }];
        assert_eq!(inner_copper_toggle(&two_layer), None);
    }
}
