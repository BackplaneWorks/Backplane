//! Generated from the existing web theme, rather than a second palette.
/* i18n-ok: css parsing and build checks */ include!(concat!(env!("OUT_DIR"), "/theme.rs"));
// Device colors are shared by all windows. Keep the hub's light/dark
// contract and inherit semantic colors (errors, diffs, etc.) from its pair.
use std::sync::atomic::{AtomicU8, Ordering};
static CHOICE: AtomicU8 = AtomicU8::new(0);

pub fn choose(name: &str) {
    CHOICE.store(match name { "night" => 1, "daylight" => 2, "warm" => 3, _ => 0 }, Ordering::Relaxed);
}

const SURFACES: [&str; 12] = [
    "bg", "panel", "raise", "line", "rule", "rail-rule", "text", "dim",
    "faint", "accent", "on-accent", "view",
];

const NIGHT: [u32;12] = [
    0x111820,0x19232e,0x20303b,0x34404e,0x425263,0x506273,0xf1f5fa,0xafbdcc,
    0x899eaf,0x76e0c3,0x0f2826,0x0f151c,
];
const DAYLIGHT: [u32;12] = [
    0xf3f6f7,0xffffff,0xe6efef,0xcbd6db,0xb7c9cd,0x9dafb6,0x1d3440,0x49606d,
    0x5c7079,0x066454,0xffffff,0xe0e9ed,
];
const WARM: [u32;12] = [
    0x201e1c,0x2a2825,0x36302a,0x4a433a,0x615549,0x786856,0xfff7e6,0xccbdac,
    0xae9e8d,0xfabc69,0x302110,0x181615,
];

fn surface(choice: u8, light: bool, name: &str) -> Option<u32> {
    let colors = match (choice, light) {
        (1, false) => &NIGHT, (2, true) => &DAYLIGHT, (3, false) => &WARM, _ => return None,
    };
    SURFACES.iter().position(|k| *k == name).map(|i| colors[i])
}

pub fn color(light: bool, name:&str)->gpui::Rgba {
    if let Some(value) = surface(CHOICE.load(Ordering::Relaxed), light, name) {
        return gpui::rgb(value)
    }
    let find=|palette:&[(&str,u32)]|palette.iter().find(|(k,_)|*k==name).map(|(_,v)|*v);
    // A token the light block does not redefine inherits :root, as in CSS.
    let value=if light {find(LIGHT).or_else(||find(DARK))} else {find(DARK)};
    gpui::rgb(value.unwrap_or(0xff00ff))
}

/// A device theme's page, card and accent as its tile in Settings shows them; the hub's own theme for "hub".
pub fn preview(name: &str, light: bool) -> [gpui::Rgba; 3] {
    let (choice, lit) = match name { "dark" => (0, false), "light" => (0, true), "night" => (1, false), "daylight" => (2, true), "warm" => (3, false), _ => return ["bg", "raise", "accent"].map(|k| color(light, k)) };
    let base = tokens(lit);
    ["bg", "raise", "accent"].map(|k| gpui::rgb(surface(choice, lit, k).or_else(|| base.iter().find(|(n, _)| *n == k).map(|(_, v)| *v)).unwrap_or(0xff00ff)))
}

/// Every token of a theme as the page resolves it: the light block over :root.
pub fn tokens(light: bool) -> Vec<(&'static str, u32)> {
    DARK.iter().map(|(k, d)| (*k, if light { LIGHT.iter().find(|(n, _)| n == k).map_or(*d, |(_, v)| *v) } else { *d })).collect()
}
#[cfg(test)] mod tests {
    use super::*;
    #[test]
    fn device_palettes_keep_text_legible_and_do_not_change_the_original_themes() {
        fn luminance(c: u32) -> f64 {
            let channel = |shift: u32| {
                let v = ((c >> shift) & 255) as f64 / 255.;
                if v <= 0.04045 { v/12.92 } else { ((v+0.055)/1.055).powf(2.4) }
            };
            0.2126*channel(16) + 0.7152*channel(8) + 0.0722*channel(0)
        }
        for (scheme, light) in [(1,false),(2,true),(3,false)] {
            let ratio = |a,b| {
                let x = luminance(surface(scheme,light,a).unwrap());
                let y = luminance(surface(scheme,light,b).unwrap());
                (x.max(y)+0.05)/(x.min(y)+0.05)
            };
            for bg in ["bg","panel","raise"] {
                for fg in ["text","dim","accent"] { assert!(ratio(bg,fg) >= 4.5); }
            }
            assert!(ratio("on-accent","accent") >= 4.5);
            for name in SURFACES {
                assert_eq!(surface(0, light, name), None);
                assert_eq!(surface(scheme, !light, name), None);
            }
            assert_eq!(surface(scheme, light, "bad"), None);
        }
    }

    /// Independent parser of src/web/style.css: every `--token: #rrggbb` of the two theme blocks must be in theme.rs exactly.
    fn block(css: &str, selector: &str) -> Vec<(String, u32)> {
        let body = css.split(selector).nth(1).unwrap().split('}').next().unwrap();
        body.lines().filter_map(|l| {
            let (k, v) = l.trim().strip_prefix("--")?.split_once(':')?;
            let v = v.trim().trim_end_matches(';');
            let hex = v.strip_prefix('#')?;
            (hex.len() == 6).then(|| (k.to_string(), u32::from_str_radix(hex, 16).unwrap()))
        }).collect()
    }
    #[test] fn tokens_equal_the_css() {
        let css = include_str!("../../../assets/web/style.css");
        /* i18n-ok: css parsing and build checks */ for (selector, palette, light) in [(":root {", DARK, false), ("html.light, .app.light, .bub-move.light {", LIGHT, true)] {
            let want = block(css, selector);
            /* i18n-ok: css parsing and build checks */ assert!(want.len() >= 17, "{selector}: parsed {} tokens", want.len());
            /* i18n-ok: css parsing and build checks */ for (k, v) in &want { assert_eq!(palette.iter().find(|(n, _)| n == k).map(|(_, v)| *v), Some(*v), "{selector} --{k}"); }
            /* i18n-ok: css parsing and build checks */ assert_eq!(palette.len(), want.len(), "{selector}: theme.rs has tokens the css lacks");
            let t = tokens(light);
            /* i18n-ok: css parsing and build checks */ for (k, v) in &want { assert_eq!(t.iter().find(|(n, _)| n == k).unwrap().1, *v, "tokens({light}) --{k}"); }
        }
    }
}
