//! American Embedded Dark & Light KiCad color themes.
//!
//! Parsed directly from the vendored upstream JSONs (`assets/kicad/colors/american-embedded-{dark,light}.json`)
//! from `American-Embedded/American_Embedded_KiCad_Repository` so viewer palettes and embedded KiCad
//! never drift from the official definitions.
use serde_json::Value;
use std::sync::LazyLock;

/// Theme filename stem for American Embedded Dark (`colors/american-embedded-dark.json`).
pub const DARK_THEME_NAME: &str = "american-embedded-dark";
/// Theme filename stem for American Embedded Light (`colors/american-embedded-light.json`).
pub const LIGHT_THEME_NAME: &str = "american-embedded-light";
/// KiCad fork dark override filename stem (`BACKPLANE_EMBED::COLOR_THEME_DARK`).
pub const BACKPLANE_DARK_ALIAS: &str = "backplane_dark";

/// Exact verbatim upstream JSON for American Embedded Dark.
pub const DARK_JSON: &str = include_str!("../../../../../assets/kicad/colors/american-embedded-dark.json");
/// Exact verbatim upstream JSON for American Embedded Light.
pub const LIGHT_JSON: &str = include_str!("../../../../../assets/kicad/colors/american-embedded-light.json");

/// The editor interface's own canvas colours (host kicad/shellui.rs): the same layers and roles on a near-black ground, saturated so a layer
/// is told from the next by its colour alone.
pub const STUDIO_THEME_NAME: &str = "backplane-studio";
pub const STUDIO_JSON: &str = include_str!("../../../../../assets/kicad/colors/backplane-studio.json");
/// A board layer's colour by the API's name for it ("BL_In2_Cu", "BL_F_SilkS"), in the "studio", "light" or (anything else) "dark" colours.
pub fn layer_color(colors: &str, layer: &str) -> Option<Rgba> {
    static V: LazyLock<[Value; 3]> = LazyLock::new(|| [STUDIO_JSON, LIGHT_JSON, DARK_JSON].map(|t| serde_json::from_str(t).expect("valid colours")));
    let v = &V[match colors { "studio" => 0, "light" => 1, _ => 2 }];
    let l = layer.trim_start_matches("BL_").to_ascii_lowercase();
    let c = match l.strip_suffix("_cu") { Some(c) => &v["board"]["copper"][c], None => &v["board"][l.as_str()] };
    parse_css_rgba(c.as_str()?)
}

/// A parsed `(0xRRGGBB, alpha_0_255)` color.
pub type Rgba = (u32, u32);

/// Parsed 2D viewer palette for one polarity (dark or light).
#[derive(Clone, Debug)]
pub struct Palette {
    pub board_bg: u32,
    pub sch_bg: u32,
    /// Board layer colors indexed by `board::layer_id` (0..=24).
    pub board: [Rgba; 25],
    /// Gerber layer colors indexed by `board::layer_id` (0..=24), showing fab/mask/paste/crtyd layers.
    pub gerber: [Rgba; 25],
    /// Schematic layer colors indexed by `schematic` layer constants (0..=23).
    pub sch: [Rgba; 24],
    /// Fallback color for unknown board/schematic layers (`dwgs_user` / `aux_items`).
    pub board_fallback: Rgba,
    pub sch_fallback: Rgba,
}

/// Parse KiCad's `"rgb(r, g, b)"` or `"rgba(r, g, b, a)"` color string into `(0xRRGGBB, alpha_0_255)`.
pub fn parse_css_rgba(s: &str) -> Option<Rgba> {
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
    let a: u32 = if has_alpha {
        let af: f64 = parts.next()?.parse().ok()?;
        (af.clamp(0.0, 1.0) * 255.0).round() as u32
    } else {
        255
    };
    Some(((r << 16) | (g << 8) | b, a))
}

fn pick(v: &Value, path: &[&str]) -> Rgba {
    let mut cur = v;
    for k in path {
        cur = &cur[*k];
    }
    cur.as_str()
        .and_then(parse_css_rgba)
        .unwrap_or_else(|| panic!("missing or invalid KiCad theme color at {}", path.join(".")))
}

fn with_alpha(c: Rgba, alpha: u32) -> Rgba {
    (c.0, alpha)
}

fn parse_palette(raw: &str) -> Palette {
    let v: Value = serde_json::from_str(raw).expect("valid American Embedded KiCad theme JSON");
    let board_bg = pick(&v, &["board", "background"]).0;
    let sch_bg = pick(&v, &["schematic", "background"]).0;

    // Board layers match `board::LAYERS`:
    // ["B.Fab", "B.CrtYd", "B.Paste", "B.SilkS", "B.Mask", "B.Cu",
    //  "In6.Cu", "In5.Cu", "In4.Cu", "In3.Cu", "In2.Cu", "In1.Cu",
    //  "F.Cu", "*.Cu", "F.Mask", "F.Paste", "F.SilkS", "F.CrtYd", "F.Fab",
    //  "Dwgs.User", "Cmts.User", "Margin", "Edge.Cuts", "via", "hole"]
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
    // Drill holes punch through pads to the board background.
    let hole = (board_bg, 255);

    // In the default 2D board view, Fab / CrtYd / Paste / Mask start hidden (alpha = 0) and
    // can be toggled on via the Layers panel, preserving Backplane's layer visibility defaults.
    let board = [
        with_alpha(b_fab, 0),    // 0  B.Fab
        with_alpha(b_crtyd, 0),  // 1  B.CrtYd
        with_alpha(b_paste, 0),  // 2  B.Paste
        b_silks,                 // 3  B.SilkS
        with_alpha(b_mask, 0),   // 4  B.Mask
        b_cu,                    // 5  B.Cu
        in6,                     // 6  In6.Cu
        in5,                     // 7  In5.Cu
        in4,                     // 8  In4.Cu
        in3,                     // 9  In3.Cu
        in2,                     // 10 In2.Cu
        in1,                     // 11 In1.Cu
        f_cu,                    // 12 F.Cu
        thru_pad,                // 13 *.Cu
        with_alpha(f_mask, 0),   // 14 F.Mask
        with_alpha(f_paste, 0),  // 15 F.Paste
        f_silks,                 // 16 F.SilkS
        with_alpha(f_crtyd, 0),  // 17 F.CrtYd
        with_alpha(f_fab, 0),    // 18 F.Fab
        with_alpha(dwgs, 150),   // 19 Dwgs.User
        with_alpha(cmts, 160),   // 20 Cmts.User
        with_alpha(margin, 180), // 21 Margin
        with_alpha(edge, 255),   // 22 Edge.Cuts
        with_alpha(via, 255),    // 23 via
        hole,                    // 24 hole
    ];

    let mut gerber = board;
    gerber[0] = with_alpha(b_fab, 120);
    gerber[1] = with_alpha(b_crtyd, 110);
    gerber[2] = b_paste;
    gerber[4] = b_mask;
    gerber[14] = f_mask;
    gerber[15] = f_paste;
    gerber[17] = with_alpha(f_crtyd, 110);
    gerber[18] = with_alpha(f_fab, 120);

    // Schematic layers match `schematic.rs` constants 0..=23.
    let sch = [
        pick(&v, &["schematic", "worksheet"]),         // 0  PAGE
        pick(&v, &["schematic", "sheet_background"]),  // 1  SHEET_FILL
        pick(&v, &["schematic", "component_body"]),    // 2  BODY_FILL
        pick(&v, &["schematic", "sheet"]),             // 3  SHEET
        pick(&v, &["schematic", "note"]),              // 4  GRAPHIC
        pick(&v, &["schematic", "note"]),              // 5  NOTE
        pick(&v, &["schematic", "component_outline"]), // 6  BODY
        pick(&v, &["schematic", "pin"]),               // 7  PIN
        pick(&v, &["schematic", "pin_name"]),          // 8  PIN_NAME
        pick(&v, &["schematic", "pin_number"]),        // 9  PIN_NUM
        pick(&v, &["schematic", "reference"]),         // 10 FIELD (Reference / Value)
        pick(&v, &["schematic", "fields"]),            // 11 FIELD_OTHER
        pick(&v, &["schematic", "bus"]),               // 12 BUS
        pick(&v, &["schematic", "bus_junction"]),      // 13 BUS_ENTRY
        pick(&v, &["schematic", "wire"]),              // 14 WIRE
        pick(&v, &["schematic", "no_connect"]),        // 15 NC
        pick(&v, &["schematic", "junction"]),          // 16 JUNCTION
        pick(&v, &["schematic", "label_local"]),       // 17 LABEL
        pick(&v, &["schematic", "label_global"]),      // 18 GLOBAL
        pick(&v, &["schematic", "label_hier"]),        // 19 HIER
        pick(&v, &["schematic", "sheet_name"]),        // 20 SHEET_NAME
        pick(&v, &["schematic", "sheet_filename"]),    // 21 SHEET_FILE
        pick(&v, &["schematic", "sheet_label"]),       // 22 SHEET_PIN
        pick(&v, &["schematic", "dnp_marker"]),        // 23 DNP
    ];

    Palette {
        board_bg,
        sch_bg,
        board,
        gerber,
        sch,
        board_fallback: with_alpha(dwgs, 90),
        sch_fallback: with_alpha(pick(&v, &["schematic", "aux_items"]), 200),
    }
}

static DARK: LazyLock<Palette> = LazyLock::new(|| parse_palette(DARK_JSON));
static LIGHT: LazyLock<Palette> = LazyLock::new(|| parse_palette(LIGHT_JSON));

/// Return the parsed American Embedded palette for `light` (`true` = Light, `false` = Dark).
pub fn palette(light: bool) -> &'static Palette {
    if light { &LIGHT } else { &DARK }
}

/// Board layer `(0xRRGGBB, alpha)` for `light` polarity.
pub fn board_look(light: bool, layer: u32) -> Rgba {
    let p = palette(light);
    p.board.get(layer as usize).copied().unwrap_or(p.board_fallback)
}

/// Gerber layer `(0xRRGGBB, alpha)` for `light` polarity.
pub fn gerber_look(light: bool, layer: u32) -> Rgba {
    let p = palette(light);
    p.gerber.get(layer as usize).copied().unwrap_or(p.board_fallback)
}

/// Schematic layer `(0xRRGGBB, alpha)` for `light` polarity.
pub fn schematic_look(light: bool, layer: u32) -> Rgba {
    let p = palette(light);
    p.sch.get(layer as usize).copied().unwrap_or(p.sch_fallback)
}

/// Canvas background `0xRRGGBB` for a plot kind (`1` = schematic, else board/gerber).
pub fn background(light: bool, kind: u32) -> u32 {
    let p = palette(light);
    if (kind & 7) == 1 { p.sch_bg } else { p.board_bg }
}

/// Return the theme name for Backplane's `"light"` / `"dark"` polarity.
pub fn theme_name(light: bool) -> &'static str {
    if light { LIGHT_THEME_NAME } else { DARK_THEME_NAME }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_exact_upstream_dark_and_light_colors() {
        let dark = palette(false);
        assert_eq!(dark.board_bg, 0x1e1e1e);
        assert_eq!(dark.sch_bg, 0x1e1e1e);
        assert_eq!(dark.board[12], (0xe07a5f, 191)); // F.Cu: rgba(224, 122, 95, 0.749)
        assert_eq!(dark.board[5], (0x7eb8da, 191));  // B.Cu: rgba(126, 184, 218, 0.749)
        assert_eq!(dark.board[11], (0x8fbcbb, 179)); // In1.Cu: rgba(143, 188, 187, 0.702)
        assert_eq!(dark.board[10], (0xd4a574, 179)); // In2.Cu: rgba(212, 165, 116, 0.702)
        assert_eq!(dark.board[16], (0xdcdcdc, 230)); // F.SilkS: rgba(220, 220, 220, 0.902)
        assert_eq!(dark.board[22], (0xc9a57c, 255)); // Edge.Cuts: rgb(201, 165, 124)
        assert_eq!(dark.board[24], (0x1e1e1e, 255)); // hole punches to dark background
        assert_eq!(dark.sch[6], (0xe07a5f, 255));    // component_outline
        assert_eq!(dark.sch[14], (0x8fbcbb, 255));   // wire
        assert_eq!(dark.sch[12], (0x7eb8da, 255));   // bus
        assert_eq!(dark.sch[17], (0xc8c8c8, 255));   // label_local

        let light = palette(true);
        assert_eq!(light.board_bg, 0xf5f5f5);
        assert_eq!(light.sch_bg, 0xf5f5f5);
        assert_eq!(light.board[12], (0xbf0a30, 191)); // F.Cu: rgba(191, 10, 48, 0.749)
        assert_eq!(light.board[5], (0x002868, 191));  // B.Cu: rgba(0, 40, 104, 0.749)
        assert_eq!(light.board[11], (0x3d7a7a, 179)); // In1.Cu: rgba(61, 122, 122, 0.702)
        assert_eq!(light.board[10], (0x8b6914, 179)); // In2.Cu: rgba(139, 105, 20, 0.702)
        assert_eq!(light.board[16], (0x282828, 230)); // F.SilkS: rgba(40, 40, 40, 0.902)
        assert_eq!(light.board[22], (0x8b6914, 255)); // Edge.Cuts: rgb(139, 105, 20)
        assert_eq!(light.board[24], (0xf5f5f5, 255)); // hole punches to light background
        assert_eq!(light.sch[6], (0xbf0a30, 255));    // component_outline
        assert_eq!(light.sch[14], (0x3d7a7a, 255));   // wire
        assert_eq!(light.sch[12], (0x002868, 255));   // bus
        assert_eq!(light.sch[17], (0x282828, 255));   // label_local
    }

    #[test]
    fn vendored_json_metadata_matches_upstream() {
        let d: Value = serde_json::from_str(DARK_JSON).unwrap();
        assert_eq!(d["meta"]["filename"], DARK_THEME_NAME);
        assert_eq!(d["meta"]["name"], "American Embedded Dark");
        let l: Value = serde_json::from_str(LIGHT_JSON).unwrap();
        assert_eq!(l["meta"]["filename"], LIGHT_THEME_NAME);
        assert_eq!(l["meta"]["name"], "American Embedded Light");
    }

    #[test]
    fn cross_client_tables_match_vendored_jsons() {
        // Compiled from both bp-kicad-core and the browser WASM crate.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors()
            .find(|p| p.join("web/src/viewers/ae-theme.ts").is_file()).expect("web theme in the source tree");
        let web = std::fs::read_to_string(root.join("web/src/viewers/ae-theme.ts")).unwrap();
        let ios = std::fs::read_to_string(root.join("mobile/ios/Backplane/AeTheme.swift")).unwrap();
        let android = std::fs::read_to_string(root.join("mobile/android/app/src/main/java/dev/backplane/mobile/AeTheme.kt")).unwrap();
        for (label, p) in [("dark", palette(false)), ("light", palette(true))] {
            for bg in [p.board_bg, p.sch_bg] {
                let hex = format!("0x{bg:06x}");
                assert!(web.contains(&hex), "web missing {label} bg {hex}");
                assert!(ios.contains(&hex), "ios missing {label} bg {hex}");
                assert!(android.contains(&hex), "android missing {label} bg {hex}");
            }
            for (idx, &(c, _)) in p.board.iter().enumerate() {
                let hex = format!("0x{c:06x}");
                assert!(web.contains(&hex), "web missing {label} board[{idx}] {hex}");
                assert!(ios.contains(&hex), "ios missing {label} board[{idx}] {hex}");
                assert!(android.contains(&hex), "android missing {label} board[{idx}] {hex}");
            }
            for (idx, &(c, _)) in p.sch.iter().enumerate() {
                let hex = format!("0x{c:06x}");
                assert!(web.contains(&hex), "web missing {label} sch[{idx}] {hex}");
                assert!(ios.contains(&hex), "ios missing {label} sch[{idx}] {hex}");
                assert!(android.contains(&hex), "android missing {label} sch[{idx}] {hex}");
            }
        }
    }
}
