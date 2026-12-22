//! American Embedded Dark & Light KiCad color themes for GPUI 2D viewers.
//!
//! Parsed directly from the vendored upstream JSONs (`assets/kicad/colors/american-embedded-{dark,light}.json`)
//! so GPUI's schematic, PCB, and Gerber viewers match embedded KiCad and switch live between
//! Dark and Light with zero round-trip latency and zero drift from upstream.
use gpui::{rgb, Hsla, Rgba};
use serde_json::Value;
use std::sync::LazyLock;

const DARK_JSON: &str = include_str!("../../../../assets/kicad/colors/american-embedded-dark.json");
const LIGHT_JSON: &str = include_str!("../../../../assets/kicad/colors/american-embedded-light.json");

#[derive(Clone, Debug)]
pub struct Palette {
    pub board_bg: u32,
    pub sch_bg: u32,
    /// Board layer `(0xRRGGBB, alpha_0_1)` indexed by `board::layer_id` (0..=24).
    pub board: [(u32, f32); 25],
    /// Gerber layer `(0xRRGGBB, alpha_0_1)` indexed by `board::layer_id` (0..=24).
    pub gerber: [(u32, f32); 25],
    /// Schematic layer `(0xRRGGBB, alpha_0_1)` indexed by `schematic` layer constants (0..=23).
    pub sch: [(u32, f32); 24],
    pub board_fallback: (u32, f32),
    pub sch_fallback: (u32, f32),
}

fn parse_css_rgba(s: &str) -> Option<(u32, f32)> {
    let s = s.trim();
    let (inner, has_alpha) = if let Some(r) = s.strip_prefix("rgba(").and_then(|x| x.strip_suffix(')')) {
        (r, true)
    } else if let Some(r) = s.strip_prefix("rgb(").and_then(|x| x.strip_suffix(')')) {
        (r, false)
    } else {
        return None;
    };
    let mut parts = inner.split(',').map(str::trim);
    let r: u32 = parts.next()?.parse::<u8>().ok()? as u32;
    let g: u32 = parts.next()?.parse::<u8>().ok()? as u32;
    let b: u32 = parts.next()?.parse::<u8>().ok()? as u32;
    let a: f32 = if has_alpha {
        parts.next()?.parse::<f32>().ok()?.clamp(0.0, 1.0)
    } else {
        1.0
    };
    Some(((r << 16) | (g << 8) | b, a))
}

fn pick(v: &Value, path: &[&str]) -> (u32, f32) {
    let mut cur = v;
    for k in path {
        cur = &cur[*k];
    }
    cur.as_str()
        .and_then(parse_css_rgba)
        .unwrap_or_else(|| panic!("missing or invalid KiCad theme color at {}", path.join(".")))
}

fn parse_palette(raw: &str) -> Palette {
    let v: Value = serde_json::from_str(raw).expect("valid American Embedded KiCad theme JSON");
    let board_bg = pick(&v, &["board", "background"]).0;
    let sch_bg = pick(&v, &["schematic", "background"]).0;

    let b_fab = pick(&v, &["board", "b_fab"]);
    let b_crtyd = pick(&v, &["board", "b_crtyd"]);
    let b_paste = pick(&v, &["board", "b_paste"]);
    let b_silks = pick(&v, &["board", "b_silks"]);
    let b_mask = pick(&v, &["board", "b_mask"]);
    let b_cu = pick(&v, &["board", "copper", "b"]);
    let in6 = pick(&v, &["board", "copper", "in6"]);
    let in5 = pick(&v, &["board", "copper", "in5"]);
    let in4 = pick(&v, &["board", "copper", "in4"]);
    let in3 = pick(&v, &["board", "copper", "in3"]);
    let in2 = pick(&v, &["board", "copper", "in2"]);
    let in1 = pick(&v, &["board", "copper", "in1"]);
    let f_cu = pick(&v, &["board", "copper", "f"]);
    let thru_pad = pick(&v, &["board", "pad_through_hole"]);
    let f_mask = pick(&v, &["board", "f_mask"]);
    let f_paste = pick(&v, &["board", "f_paste"]);
    let f_silks = pick(&v, &["board", "f_silks"]);
    let f_crtyd = pick(&v, &["board", "f_crtyd"]);
    let f_fab = pick(&v, &["board", "f_fab"]);
    let dwgs = pick(&v, &["board", "dwgs_user"]);
    let cmts = pick(&v, &["board", "cmts_user"]);
    let margin = pick(&v, &["board", "margin"]);
    let edge = pick(&v, &["board", "edge_cuts"]);
    let via = pick(&v, &["board", "via_through"]);
    let hole = (board_bg, 1.0);

    let board = [
        (b_fab.0, 0.0),
        (b_crtyd.0, 0.0),
        (b_paste.0, 0.0),
        b_silks,
        (b_mask.0, 0.0),
        b_cu,
        in6,
        in5,
        in4,
        in3,
        in2,
        in1,
        f_cu,
        thru_pad,
        (f_mask.0, 0.0),
        (f_paste.0, 0.0),
        f_silks,
        (f_crtyd.0, 0.0),
        (f_fab.0, 0.0),
        (dwgs.0, 150.0 / 255.0),
        (cmts.0, 160.0 / 255.0),
        (margin.0, 180.0 / 255.0),
        (edge.0, 1.0),
        (via.0, 1.0),
        hole,
    ];

    let mut gerber = board;
    gerber[0] = (b_fab.0, 120.0 / 255.0);
    gerber[1] = (b_crtyd.0, 110.0 / 255.0);
    gerber[2] = b_paste;
    gerber[4] = b_mask;
    gerber[14] = f_mask;
    gerber[15] = f_paste;
    gerber[17] = (f_crtyd.0, 110.0 / 255.0);
    gerber[18] = (f_fab.0, 120.0 / 255.0);

    let sch = [
        pick(&v, &["schematic", "worksheet"]),
        pick(&v, &["schematic", "sheet_background"]),
        pick(&v, &["schematic", "component_body"]),
        pick(&v, &["schematic", "sheet"]),
        pick(&v, &["schematic", "note"]),
        pick(&v, &["schematic", "note"]),
        pick(&v, &["schematic", "component_outline"]),
        pick(&v, &["schematic", "pin"]),
        pick(&v, &["schematic", "pin_name"]),
        pick(&v, &["schematic", "pin_number"]),
        pick(&v, &["schematic", "reference"]),
        pick(&v, &["schematic", "fields"]),
        pick(&v, &["schematic", "bus"]),
        pick(&v, &["schematic", "bus_junction"]),
        pick(&v, &["schematic", "wire"]),
        pick(&v, &["schematic", "no_connect"]),
        pick(&v, &["schematic", "junction"]),
        pick(&v, &["schematic", "label_local"]),
        pick(&v, &["schematic", "label_global"]),
        pick(&v, &["schematic", "label_hier"]),
        pick(&v, &["schematic", "sheet_name"]),
        pick(&v, &["schematic", "sheet_filename"]),
        pick(&v, &["schematic", "sheet_label"]),
        pick(&v, &["schematic", "dnp_marker"]),
    ];

    Palette {
        board_bg,
        sch_bg,
        board,
        gerber,
        sch,
        board_fallback: (dwgs.0, 90.0 / 255.0),
        sch_fallback: (pick(&v, &["schematic", "aux_items"]).0, 200.0 / 255.0),
    }
}

static DARK: LazyLock<Palette> = LazyLock::new(|| parse_palette(DARK_JSON));
static LIGHT: LazyLock<Palette> = LazyLock::new(|| parse_palette(LIGHT_JSON));

pub fn palette(light: bool) -> &'static Palette {
    if light { &LIGHT } else { &DARK }
}

/// Extract plot kind from a frame key (`"<kind>|..."`, e.g. `"0|..."` board, `"1|..."` schematic,
/// `"2|..."` gerber, `"8|..."` / `"9|..."` / `"10|..."` diff).
pub fn frame_kind(frame_key: &str) -> u32 {
    frame_key.split('|').next().and_then(|s| s.parse().ok()).unwrap_or(0)
}

/// Canvas background color for a 2D plot frame (`board.background` or `schematic.background`).
pub fn canvas_bg(light: bool, frame_key: &str) -> Rgba {
    let p = palette(light);
    let kind = frame_kind(frame_key) & 7;
    rgb(if kind == 1 { p.sch_bg } else { p.board_bg })
}

/// Resolve the rendered color for a chunk in `frame_key` under `light` polarity.
///
/// - File colors and custom tints (`own == true`) and diff markers (layers 26..=28 on diff frames) keep
///   their chunk-specific color.
/// - Standard board, schematic, and gerber layers resolve directly from the American Embedded
///   Light or Dark palette so Dark <-> Light switching is instant with zero re-plot round-trip.
pub fn chunk_color(
    light: bool,
    frame_key: &str,
    layer: u32,
    chunk_rgb: u32,
    chunk_alpha: f32,
    own: bool,
    factor: f32,
) -> Hsla {
    let kind = frame_kind(frame_key);
    let is_diff = kind >= 8;
    let base_kind = kind & 7;
    let (hex, alpha) = if own || (is_diff && (26..=28).contains(&layer)) {
        (chunk_rgb, chunk_alpha)
    } else if is_diff && base_kind == 2 {
        // Gerber diff base layers stay muted grey under the colored diff tints.
        (chunk_rgb, chunk_alpha)
    } else {
        let p = palette(light);
        let (c, a) = match base_kind {
            1 => p.sch.get(layer as usize).copied().unwrap_or(p.sch_fallback),
            2 => p.gerber.get(layer as usize).copied().unwrap_or(p.board_fallback),
            _ => p.board.get(layer as usize).copied().unwrap_or(p.board_fallback),
        };
        // Preserve the chunk's alpha if the layer was explicitly toggled on from alpha=0 or dimmed by diff.
        let eff_a = if is_diff {
            a / 3.0
        } else if a == 0.0 && chunk_alpha > 0.0 {
            chunk_alpha
        } else {
            a
        };
        (c, eff_a)
    };
    let mut r = rgb(hex);
    r.a = (alpha * factor).clamp(0.0, 1.0);
    r.into()
}

/// Layer swatch RGB (`0xRRGGBB`) for the Layers panel in `light` polarity.
pub fn layer_swatch_rgb(light: bool, frame_key: &str, layer: u32, fallback: u32) -> u32 {
    let base_kind = frame_kind(frame_key) & 7;
    let p = palette(light);
    match base_kind {
        1 => p.sch.get(layer as usize).map(|x| x.0).unwrap_or(fallback),
        2 => p.gerber.get(layer as usize).map(|x| x.0).unwrap_or(fallback),
        _ => p.board.get(layer as usize).map(|x| x.0).unwrap_or(fallback),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_and_light_palettes_match_american_embedded_jsons() {
        assert_eq!(palette(false).board_bg, 0x1e1e1e);
        assert_eq!(palette(true).board_bg, 0xf5f5f5);
        assert_eq!(palette(false).board[12].0, 0xe07a5f);
        assert_eq!(palette(true).board[12].0, 0xbf0a30);
        assert_eq!(palette(false).board[5].0, 0x7eb8da);
        assert_eq!(palette(true).board[5].0, 0x002868);
        assert_eq!(palette(false).sch[14].0, 0x8fbcbb);
        assert_eq!(palette(true).sch[14].0, 0x3d7a7a);
        assert_eq!(palette(false).sch[6].0, 0xe07a5f);
        assert_eq!(palette(true).sch[6].0, 0xbf0a30);
    }

    #[test]
    fn chunk_color_switches_polarity_and_preserves_own_tints() {
        let dark_fcu = chunk_color(false, "0|/p/a.kicad_pcb", 12, 0x000000, 0.75, false, 1.0);
        let light_fcu = chunk_color(true, "0|/p/a.kicad_pcb", 12, 0x000000, 0.75, false, 1.0);
        assert_ne!(dark_fcu, light_fcu);
        let own_dark = chunk_color(false, "0|/p/a.kicad_pcb", 12, 0x123456, 0.5, true, 1.0);
        let own_light = chunk_color(true, "0|/p/a.kicad_pcb", 12, 0x123456, 0.5, true, 1.0);
        assert_eq!(own_dark, own_light);
    }
}
