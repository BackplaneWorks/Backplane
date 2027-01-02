//! Generated from the existing web theme, rather than a second palette.
/* i18n-ok: css parsing and build checks */ include!(concat!(env!("OUT_DIR"), "/theme.rs"));
// How the app looks is data: a `Skin` says some or all of it (colours, contrast, depth, corners, spacing, tabs, typefaces), over the one it starts
// from. The built-in ones are themes/*.json; a person's own are the same files in `themes/` beside this device's settings, read again when they
// change; what is changed in the Theme panel (screens/themes.rs) is one more Skin over the chosen theme, kept in local.rs. One `Theme` is resolved
// from those and read by everything that draws. The hub's light / dark contract stands, and what a theme leaves out it inherits from its pair.
use gpui::{Hsla, Rgba, SharedString, Styled};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::{Path, PathBuf}, sync::{Arc, LazyLock, Mutex, RwLock}};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Skin {
    /* i18n-ok: serde */ #[serde(skip_serializing_if = "String::is_empty")] pub name: String,
    /// the theme this one starts from ("": the plain dark or light one)
    /* i18n-ok: serde */ #[serde(skip_serializing_if = "String::is_empty")] pub base: String,
    /// light or dark; neither: as the hub is
    #[serde(skip_serializing_if = "Option::is_none")] pub light: Option<bool>, // i18n-ok: serde
    /// any of the tokens of assets/web/style.css, "#rrggbb"
    #[serde(skip_serializing_if = "BTreeMap::is_empty")] pub colors: BTreeMap<String, String>, // i18n-ok: serde
    /// how far lines, raised things and words stand off the panels (1: as the colours are), and all surfaces lighter or darker by this much
    #[serde(skip_serializing_if = "Option::is_none")] pub contrast: Option<f32>, #[serde(skip_serializing_if = "Option::is_none")] pub surface: Option<f32>, // i18n-ok: serde
    /// the primitives: how much relief they have (0: flat with a line round them), the radius of their corners and the space between panels in
    /// px, how tall rows are, and how brightly a panel's own edge is lit
    #[serde(skip_serializing_if = "Option::is_none")] pub depth: Option<f32>, #[serde(skip_serializing_if = "Option::is_none")] pub corners: Option<f32>, #[serde(skip_serializing_if = "Option::is_none")] pub gap: Option<f32>, #[serde(skip_serializing_if = "Option::is_none")] pub density: Option<f32>, #[serde(skip_serializing_if = "Option::is_none")] pub edge: Option<f32>, // i18n-ok: serde
    /// the same relief one place at a time, over `depth`: any of FINE by its name
    #[serde(skip_serializing_if = "BTreeMap::is_empty")] pub relief: BTreeMap<String, f32>, // i18n-ok: serde
    /// "raised" or "underline"
    #[serde(skip_serializing_if = "Option::is_none")] pub tabs: Option<String>, // i18n-ok: serde
    /// who draws the primitives: one of KITS (screens/kit.rs; "": the plain bevel)
    #[serde(skip_serializing_if = "Option::is_none")] pub kit: Option<String>, // i18n-ok: serde
    /// the typefaces of the text and of bars, tabs and headings ("": the font chosen in Settings; the text's own)
    #[serde(skip_serializing_if = "Option::is_none")] pub font: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] pub heads: Option<String>, // i18n-ok: serde
    /// the colours KiCad draws a dark board in: "studio" or "classic"
    #[serde(skip_serializing_if = "Option::is_none")] pub board: Option<String>, // i18n-ok: serde
}
/// The painters there are beside the plain one, each a file in screens/kit/.
pub const KITS: [&str; 5] = ["keycap", "glass", "wire", "soft", "ink"]; // i18n-ok: ids
/// The numbers of a Skin: name, least, most, and what it is when no theme says.
pub const DIALS: [(&str, f32, f32, f32); 7] = [("contrast", 0.6, 1.6, 1.), ("surface", -0.08, 0.2, 0.), ("depth", 0., 1.5, 0.), ("corners", 0., 9., 0.), ("gap", 1., 10., 1.), ("density", 0.85, 1.3, 1.), ("edge", 0., 1., 0.)];
macro_rules! fine { ($($(#[$m:meta])* $f:ident = $d:expr),* $(,)?) => {
    /// Where the light falls, place by place. `_top` and `_low`: the two ends of a surface, in steps of lightness from the panel's (the same
    /// twice: no gradient). Those of what is on say how much accent is in it. What a theme leaves out is as Workbench has it.
    #[derive(Clone, Copy, Debug, PartialEq)] pub struct Fine { $($(#[$m])* pub $f: f32),* }
    impl Default for Fine { fn default() -> Fine { Fine { $($f: $d),* } } }
    pub const FINE: &[&str] = &[$(stringify!($f)),*];
    impl Fine { fn of(m: &BTreeMap<String, f32>) -> Fine { let d = Fine::default(); Fine { $($f: m.get(stringify!($f)).copied().filter(|v| v.is_finite()).unwrap_or(d.$f).clamp(-1., 12.)),* } } }
} }
fine! {
    bar_top = 0.037, bar_low = -0.016, tools_top = 0.044, tools_low = 0.044, strip_top = 0.056, strip_low = 0.022, sect_top = 0.036, sect_low = 0.036,
    /// the tab on show: its face, its line of accent (px thick, px in from the sides, 1: along its foot), its subtle accent wash (0 to 1), and its corners in px
    tab_top = 0.105, tab_low = 0., tab_line = 2., tab_inset = 0., tab_foot = 0., tab_glow = 0., tab_round = 0.,
    /// a line between tabs, 0 to 1
    tab_part = 0.,
    key_top = 0.125, key_low = 0.066, key_lit = 0.19, call_top = 0.07, call_low = -0.03, call_lit = 0.2,
    /// what is on, on a button; `on_rise`: how far its own ground stands over the window's; `on_ink`: its words in the accent, 0 to 1
    on_top = 0.46, on_low = 0.31, on_lit = 0.75, on_edge = 0., on_rise = 0., on_ink = 0.,
    /// the same for a chosen row, with a bar of accent at its left in px
    row_top = 0.46, row_low = 0.31, row_bar = 0., row_rise = 0.,
    /// how far a slider is
    fill_top = 0.46, fill_low = 0.31,
    /// a field: how much darker its top is than its foot; the line round things to press, from the theme's own line to black; the shadow under them
    well_dip = 0., seam = 1., drop = 0.,
    /// what shows between panels, from the divider's colour to black, and a line round each panel
    gutter = 1., frame = 0.,
}
/// The colours the Theme panel offers, by what they are for.
pub const EDITABLE: [(&str, &str); 14] = [("bg", "Window"), ("panel", "Panels"), ("raise", "Raised"), ("view", "Fields"), ("line", "Lines"), ("rule", "Dividers"), ("text", "Text"), ("dim", "Quiet text"), ("faint", "Faint text"), ("accent", "Accent"), ("on-accent", "Text on accent"), ("ok", "Good"), ("warn", "Warning"), ("bad", "Error")]; // i18n-ok: drawn through trs
const SURFACES: [&str; 7] = ["bg", "panel", "raise", "line", "rule", "rail-rule", "view"];

impl Skin {
    fn dial_mut(&mut self, k: &str) -> Option<&mut Option<f32>> { Some(match k { "contrast" => &mut self.contrast, "surface" => &mut self.surface, "depth" => &mut self.depth, "corners" => &mut self.corners, "gap" => &mut self.gap, "density" => &mut self.density, "edge" => &mut self.edge, _ => return None }) }
    fn dial(&self, k: &str) -> f32 { let (_, lo, hi, d) = *DIALS.iter().find(|x| x.0 == k).unwrap_or(&("", 0., 0., 0.)); self.clone().dial_mut(k).and_then(|v| *v).filter(|v| v.is_finite()).unwrap_or(d).clamp(lo, hi) }
    /// This one with everything `top` says over it.
    fn under(mut self, top: &Skin) -> Skin {
        macro_rules! over { ($($f:ident)*) => { $( if top.$f.is_some() { self.$f = top.$f.clone(); } )* } }
        over!(light contrast surface depth corners gap density edge tabs kit font heads board);
        if !top.name.is_empty() { self.name = top.name.clone(); } self.base = top.base.clone();
        // another accent has its own lettering, unless it is said too
        if top.colors.contains_key("accent") && !top.colors.contains_key("on-accent") { self.colors.remove("on-accent"); if let Some(a) = top.colors.get("accent").and_then(|a| hex(a)) { self.colors.insert("on-accent".into(), text_of(on(a))); } }
        self.relief.extend(top.relief.iter().map(|(k, v)| (k.clone(), *v))); self.colors.extend(top.colors.iter().map(|(k, v)| (k.clone(), v.clone()))); self
    }
    /// One thing changed, by name ("" takes it back to the theme's). False for a name or value there is not.
    pub fn put(&mut self, key: &str, value: &str) -> bool {
        if let Some(t) = key.strip_prefix("color:") {
            if !DARK.iter().any(|(k, _)| *k == t) { return false }
            if value.is_empty() { self.colors.remove(t); return true }
            let Some(c) = hex(value) else { return false }; self.colors.insert(t.into(), text_of(c)); return true
        }
        if let Some((_, lo, hi, _)) = DIALS.iter().find(|d| d.0 == key) {
            let v = if value.is_empty() { None } else { let Some(v) = value.parse::<f32>().ok().filter(|v| v.is_finite()) else { return false }; Some((v.clamp(*lo, *hi) * 1000.).round() / 1000.) };
            *self.dial_mut(key).unwrap() = v; return true
        }
        let v = (!value.is_empty()).then(|| value.to_string());
        match key {
            "tabs" if matches!(value, "" | "raised" | "underline") => self.tabs = v, "board" if matches!(value, "" | "studio" | "classic") => self.board = v,
            "kit" if value.is_empty() || KITS.contains(&value) => self.kit = v,
            "font" if value.is_empty() || crate::local::FONTS.iter().any(|(k, _)| *k == value) => self.font = v,
            // "text": as the text is
            "heads" if value == "text" => self.heads = Some(String::new()), "heads" if value.is_empty() || crate::local::FONTS.iter().any(|(k, _)| *k == value) => self.heads = v,
            _ => return false,
        }
        true
    }
}
fn hex(s: &str) -> Option<u32> { let h = s.trim().trim_start_matches('#'); (h.len() == 6).then(|| u32::from_str_radix(h, 16).ok()).flatten() }
fn text_of(c: u32) -> String { format!("#{c:06x}") } // i18n-ok: a colour
/// A colour as its "#rrggbb".
pub fn code(c: Rgba) -> String { text_of(num(c)) }
fn num(c: Rgba) -> u32 { let b = |v: f32| (v * 255.).round().clamp(0., 255.) as u32; b(c.r) << 16 | b(c.g) << 8 | b(c.b) }
fn hsl(c: u32) -> Hsla { gpui::rgb(c).into() }
fn back(h: Hsla) -> u32 { num(h.into()) }
fn luminance(c: u32) -> f64 { let ch = |s: u32| { let v = ((c >> s) & 255) as f64 / 255.; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } }; 0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0) }
fn ratio(a: u32, b: u32) -> f64 { let (x, y) = (luminance(a), luminance(b)); (x.max(y) + 0.05) / (x.min(y) + 0.05) }
/// What can be read on `accent`.
fn on(accent: u32) -> u32 { let dark = back(Hsla { l: 0.05, ..hsl(accent) }); if ratio(dark, accent) >= ratio(0xffffff, accent) { dark } else { 0xffffff } }

/// Curated accent palette shared by Settings, the Theme panel, and the Studio app icon.
pub const ACCENTS: [(&str, &str, u32); 8] = [
    ("orange", "Orange", 0xff6a00), // i18n-ok: drawn through trs
    ("amber", "Amber", 0xffc000),   // i18n-ok: drawn through trs
    ("red", "Red", 0xff2a3c),       // i18n-ok: drawn through trs
    ("pink", "Pink", 0xff2494),     // i18n-ok: drawn through trs
    ("purple", "Purple", 0x963cff), // i18n-ok: drawn through trs
    ("blue", "Blue", 0x148aff),     // i18n-ok: drawn through trs
    ("cyan", "Cyan", 0x00e0ff),     // i18n-ok: drawn through trs
    ("green", "Green", 0x00e866),   // i18n-ok: drawn through trs
];

/// Resolves an accent choice (preset id like `"blue"` or `"#rrggbb"`) to its RGB value; `""` returns `None` (the theme's own).
pub fn accent_rgb(choice: &str) -> Option<u32> {
    if choice.is_empty() { return None }
    if let Some((_, _, c)) = ACCENTS.iter().find(|(id, _, _)| *id == choice) { return Some(*c) }
    hex(choice)
}
pub fn known_accent(choice: &str) -> bool { choice.is_empty() || accent_rgb(choice).is_some() }
/// The accent in force as it was chosen, `0xrrggbb`: what is drawn with it may be darker or lighter, to be read on the theme's panels (`palette`).
pub fn active_accent_rgb(light: bool) -> u32 {
    let t = now(); t.skin.colors.get("accent").filter(|_| t.skin.light.is_none_or(|l| l == light)).and_then(|a| hex(a)).unwrap_or_else(|| num(color(light, "accent")))
}
/// The colour an accent choice stands for under the theme in force: `""` is the theme's own.
pub fn accent_swatch(choice: &str, light: bool) -> u32 { accent_rgb(choice).unwrap_or_else(|| now().own[light as usize]) }

/// Maps retired built-in theme variant IDs to the locked-in Workbench (`cockpit`) or `light` theme so existing user configs migrate cleanly.
pub fn migrate_id(id: &str) -> Option<&'static str> {
    match id {
        "matte" | "chassis" | "steel" | "graphite" | "neon" | "keycap" | "glass" | "wire" | "soft" => Some("cockpit"),
        "ink" => Some("light"),
        _ => None,
    }
}

// The themes there are -----------------------------------------------------------------------------------------------------------

const BUILTIN: [(&str, &str); 8] = [
    ("hub", include_str!("themes/hub.json")),
    ("cockpit", include_str!("themes/cockpit.json")),
    ("dark", include_str!("themes/dark.json")),
    ("light", include_str!("themes/light.json")),
    ("night", include_str!("themes/night.json")),
    ("daylight", include_str!("themes/daylight.json")),
    ("warm", include_str!("themes/warm.json")),
    ("contrast", include_str!("themes/contrast.json")),
];
static BUILT: LazyLock<Vec<(&'static str, Skin)>> = LazyLock::new(|| BUILTIN.iter().map(|(k, t)| (*k, serde_json::from_str(t).unwrap_or_default())).collect());
/// The person's own, by file name without its end; one that cannot be read says why.
#[derive(Default)]
struct Files { sig: Vec<(PathBuf, u64, Option<std::time::SystemTime>)>, all: Vec<(String, Result<Skin, String>)> }
static FILES: LazyLock<Mutex<Files>> = LazyLock::new(Default::default);
pub fn dir() -> Option<PathBuf> { Some(crate::local::path()?.parent()?.join("themes")) }
/// The person's theme files read again if one came, went or changed. True when so.
pub fn rescan() -> bool { dir().is_some_and(|d| rescan_in(&d)) }
fn rescan_in(d: &Path) -> bool {
    let mut sig: Vec<_> = std::fs::read_dir(d).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "json")).filter_map(|e| { let m = e.metadata().ok()?; Some((e.path(), m.len(), m.modified().ok())) }).filter(|(_, n, _)| *n < 65536).collect(); // i18n-ok: a file's end
    sig.sort(); sig.truncate(100); let mut f = FILES.lock().unwrap_or_else(|e| e.into_inner()); if f.sig == sig { return false }
    f.all = sig.iter().map(|(p, ..)| (p.file_stem().unwrap_or_default().to_string_lossy().into_owned(), std::fs::read_to_string(p).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<Skin>(&t).map_err(|e| e.to_string())))).collect(); f.sig = sig; true
}
fn file(id: &str) -> Option<Skin> { FILES.lock().unwrap_or_else(|e| e.into_inner()).all.iter().find(|(k, _)| k == id).and_then(|(_, s)| s.clone().ok()) }
/// The files that are no theme, each with why.
pub fn broken() -> Vec<(String, String)> { FILES.lock().unwrap_or_else(|e| e.into_inner()).all.iter().filter_map(|(k, s)| Some((format!("{k}.json"), s.as_ref().err()?.clone()))).collect() }
fn own(id: &str) -> Option<Skin> { match id.strip_prefix("file:") { Some(f) => file(f), None => BUILT.iter().find(|(k, _)| *k == id).map(|(_, s)| s.clone()) } }
/// Every theme: its id and name, the built-in ones first (their names are drawn through trs).
pub fn list() -> Vec<(String, String)> {
    let mut v: Vec<_> = BUILT.iter().map(|(k, s)| (k.to_string(), s.name.clone())).collect();
    v.extend(FILES.lock().unwrap_or_else(|e| e.into_inner()).all.iter().filter_map(|(k, s)| { let s = s.as_ref().ok()?; Some((format!("file:{k}"), if s.name.is_empty() { k.clone() } else { s.name.chars().take(40).collect() })) })); v
}
/// A theme's id as it may stand in the settings: a file that is away for now is still the person's choice.
pub fn known(id: &str) -> bool { BUILTIN.iter().any(|(k, _)| *k == id) || id.strip_prefix("file:").is_some_and(|f| !f.is_empty() && f.len() < 200 && !f.contains(['/', '\\'])) }
/// The whole of theme `id`, with all it starts from under it.
fn whole(id: &str) -> Skin {
    let mut chain = vec![]; let mut at = id.to_string();
    while chain.len() < 8 && !at.is_empty() { let Some(s) = own(&at).or_else(|| own(&format!("file:{at}"))) else { break }; at = s.base.clone(); chain.push(s); }
    if chain.is_empty() { chain.push(own("hub").unwrap_or_default()); }
    let mut out = Skin::default(); for s in chain.iter().rev() { out = out.under(s); } out
}
pub fn brings_font(id: &str) -> bool { whole(id).font.is_some_and(|f| !f.is_empty()) }
/// Whether theme `id` is light or dark; None: as the hub is.
pub fn polarity(id: &str) -> Option<bool> { static P: LazyLock<BTreeMap<&str, Option<bool>>> = LazyLock::new(|| BUILTIN.iter().map(|(k, _)| (*k, whole(k).light)).collect()); match P.get(id) { Some(p) => *p, None => whole(id).light } }

// The one in force ---------------------------------------------------------------------------------------------------------------

/// How the primitives are drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Style { pub depth: f32, pub corners: f32, pub gap: f32, pub density: f32, pub edge: f32, pub underline: bool, pub studio_board: bool, pub kit: &'static str, pub fine: Fine }
#[derive(Debug, Default)]
struct Theme { dark: Vec<(&'static str, u32)>, light: Vec<(&'static str, u32)>, style: Style, font: SharedString, heads: SharedString, skin: Skin, /** the theme's own accent, dark and light, under whichever was chosen */ own: [u32; 2] }
static NOW: LazyLock<RwLock<Arc<Theme>>> = LazyLock::new(|| RwLock::new(Arc::new(resolve(whole("hub")))));
fn now() -> Arc<Theme> { NOW.read().unwrap_or_else(|e| e.into_inner()).clone() }

/// The colours of `s` in one polarity. The other one of a theme that has one is the plain one (a window told to be light by the command line).
fn palette(s: &Skin, light: bool) -> Vec<(&'static str, u32)> {
    let mut v = tokens(light); if s.light.is_some_and(|l| l != light) { return v }
    for (k, c) in v.iter_mut() { if let Some(x) = s.colors.get(*k).and_then(|x| hex(x)) { *c = x; } }
    let (lift, by) = (s.dial("surface"), s.dial("contrast")); if lift == 0. && by == 1. { accent_reads(s, &mut v); return v }
    let get = |v: &[(&str, u32)], k: &str| v.iter().find(|x| x.0 == k).map_or(0, |x| x.1);
    let was = hsl(get(&v, "panel")).l; let base = (was + lift).clamp(0., 1.);
    for (k, c) in v.iter_mut() {
        let mut h = hsl(*c); let away = h.l - was;
        // the ground words stand on moves with them, so what was read on it still is
        if SURFACES.contains(k) { h.l = (base + away * by).clamp(0., 1.); } else if matches!(*k, "text" | "dim" | "faint") { h.l = if by >= 1. { h.l + ((if light { 0. } else { 1. }) - h.l) * (by - 1.) } else { base + away * by }; } else { continue }
        *c = back(h);
    }
    // a ground lifted so far that neither white nor black words read on it goes back until they do
    for k in ["panel", "bg", "raise"] { if let Some((_, c)) = v.iter_mut().find(|x| x.0 == k) { let mut h = hsl(*c); while ratio(if light { 0 } else { 0xffffff }, *c) < 4.6 && h.l > 0.02 && h.l < 0.98 { h.l += if light { 0.01 } else { -0.01 }; *c = back(h); } } }
    let grounds = [get(&v, "panel"), get(&v, "bg"), get(&v, "raise")];
    for (k, least) in [("text", 4.5), ("dim", 3.), ("faint", 2.)] { if let Some((_, c)) = v.iter_mut().find(|x| x.0 == k) { *c = readable(*c, &grounds, least); } }
    accent_reads(s, &mut v); v
}
/// An accent somebody chose is also small words and icons on the panels (amber on white is 1.6 to 1): its lightness moves until it reads there,
/// and its own lettering goes with it. The plain light and dark accents are the web page's and stay as they are.
fn accent_reads(s: &Skin, v: &mut [(&'static str, u32)]) {
    if !s.colors.contains_key("accent") { return }
    let get = |v: &[(&'static str, u32)], k: &str| v.iter().find(|x| x.0 == k).map_or(0, |x| x.1);
    let was = get(v, "accent"); let c = readable(was, &["panel", "bg", "raise"].map(|k| get(v, k)), 4.5); if c == was { return }
    let ink = if ratio(get(v, "on-accent"), c) >= 4.5 { get(v, "on-accent") } else { on(c) };
    for (k, x) in v.iter_mut() { match *k { "accent" => *x = c, "on-accent" => *x = ink, _ => {} } }
}
/// `c`, moved towards white or black until it reads on every one of `on`.
fn readable(c: u32, on: &[u32], least: f64) -> u32 {
    let worst = |c: u32| on.iter().map(|g| ratio(c, *g)).fold(f64::MAX, f64::min); if worst(c) >= least { return c }
    let up = worst(0xffffff) >= worst(0); let mut h = hsl(c); for _ in 0..50 { h.l = (h.l + if up { 0.02 } else { -0.02 }).clamp(0., 1.); if worst(back(h)) >= least { break } } back(h)
}
fn own_accent(s: &Skin, light: bool) -> u32 { palette(s, light).iter().find(|x| x.0 == "accent").map_or(0, |x| x.1) }
fn resolve(s: Skin) -> Theme {
    let style = Style { depth: s.dial("depth"), corners: s.dial("corners"), gap: s.dial("gap").round(), density: s.dial("density"), edge: s.dial("edge"), underline: s.tabs.as_deref() == Some("underline"), studio_board: s.board.as_deref() == Some("studio"), kit: KITS.iter().find(|k| s.kit.as_deref() == Some(**k)).copied().unwrap_or(""), fine: Fine::of(&s.relief) };
    let face = |f: &Option<String>| f.as_ref().map(|f| f.trim().chars().take(80).collect::<String>()).unwrap_or_default().into();
    Theme { dark: palette(&s, false), light: palette(&s, true), style, font: face(&s.font), heads: face(&s.heads), own: [false, true].map(|l| own_accent(&s, l)), skin: s }
}
/// Theme `id` with the optional device accent and the person's changes over it is the one everything is drawn in from now on.
pub fn choose(id: &str, changes: Option<&Skin>) { choose_with_accent(id, "", changes); }
pub fn choose_with_accent(id: &str, accent: &str, changes: Option<&Skin>) {
    let mut s = whole(id); let own = [false, true].map(|l| own_accent(&s, l));
    if let Some(rgb) = accent_rgb(accent) {
        let mut a = Skin::default();
        a.colors.insert("accent".into(), text_of(rgb));
        s = s.under(&a);
    }
    if let Some(c) = changes { s = s.under(c); }
    *NOW.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(Theme { own, ..resolve(s) });
}
pub fn style() -> Style { NOW.read().unwrap_or_else(|e| e.into_inner()).style }
/// The theme's own typeface for text, if it brings one.
pub fn font() -> Option<SharedString> { Some(now().font.clone()).filter(|f| !f.is_empty()) }
/// `e` in the lettering of bars, tabs and headings.
pub fn heads<E: Styled>(e: E) -> E { let h = now().heads.clone(); if h.is_empty() { e } else { e.font_family(h) } }
/// `n` px of corner where the theme's are 3.
pub fn round(n: f32) -> gpui::Pixels { gpui::px(n * style().corners / 3.) }
/// The ground of a panel, and of a small thing on it: a flat theme's panels are the window itself, with lines between.
pub fn ground() -> &'static str { if style().depth < 0.1 { "bg" } else { "panel" } }
pub fn chip() -> &'static str { if style().depth < 0.1 { "panel" } else { "raise" } }
/// What the Theme panel shows as it is now: one number, one word.
pub fn dial(k: &str) -> f32 { now().skin.dial(k) }
pub fn word(k: &str) -> String { let t = now(); let s = &t.skin; match k { "tabs" => s.tabs.clone(), "kit" => s.kit.clone(), "board" => s.board.clone(), "font" => s.font.clone(), "heads" => s.heads.clone(), _ => None }.unwrap_or_default() }

static LIGHT_NOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn set_light_now(light: bool) { LIGHT_NOW.store(light, std::sync::atomic::Ordering::Relaxed); }
/// Live UI surface colour (`panel`) matching the current window's polarity (used by native host layers behind KiCad).
pub fn surface_color() -> Rgba { color(LIGHT_NOW.load(std::sync::atomic::Ordering::Relaxed), "panel") }

pub fn color(light: bool, name: &str) -> Rgba {
    let t = NOW.read().unwrap_or_else(|e| e.into_inner()); let v = if light { &t.light } else { &t.dark };
    gpui::rgb(v.iter().find(|(k, _)| *k == name).map_or(0xff00ff, |(_, v)| *v))
}

/// A device theme's page, card and accent as its tile in Settings shows them; the hub's own theme for "hub".
pub fn preview(name: &str, light: bool) -> [Rgba; 3] {
    let s = whole(name); let v = palette(&s, s.light.unwrap_or(light));
    ["bg", "raise", "accent"].map(|k| gpui::rgb(v.iter().find(|x| x.0 == k).map_or(0xff00ff, |x| x.1)))
}

/// `changes` over theme `id`, kept as a file of the person's own: into the file itself when `id` is one and `over`, else a new one. Its id.
pub fn save(id: &str, changes: &Skin, over: bool) -> Result<String, String> { save_in(&dir().ok_or("no place for settings")?, id, changes, over) } // i18n-ok: a log's word
fn save_in(d: &Path, id: &str, changes: &Skin, over: bool) -> Result<String, String> {
    let mut s = changes.clone(); let mut at = None;
    if let Some(f) = id.strip_prefix("file:").filter(|_| over) { let was = file(f).ok_or("the file is gone")?; let (n, b) = (was.name.clone(), was.base.clone()); s = was.under(changes); s.name = n; s.base = b; at = Some(f.to_string()); } else { s.base = id.into(); } // i18n-ok: a log's word
    let stem = at.unwrap_or_else(|| { let n = (1..).find(|n| !d.join(format!("my-theme-{n}.json")).exists()).unwrap_or(1); s.name = format!("{} {n}", crate::i18n::trs("My theme")); format!("my-theme-{n}") });
    let p = d.join(format!("{stem}.json")); let tmp = p.with_extension("tmp"); // i18n-ok: a file's end
    std::fs::create_dir_all(d).and_then(|()| std::fs::write(&tmp, serde_json::to_string_pretty(&s).unwrap_or_default() + "\n")).and_then(|()| std::fs::rename(&tmp, &p)).map_err(|e| e.to_string())?;
    // (written twice in a moment, at the same length: read again whatever its time says)
    FILES.lock().unwrap_or_else(|e| e.into_inner()).sig.clear(); rescan_in(d); Ok(format!("file:{stem}"))
}

/// Every token of a theme as the page resolves it: the light block over :root.
pub fn tokens(light: bool) -> Vec<(&'static str, u32)> {
    DARK.iter().map(|(k, d)| (*k, if light { LIGHT.iter().find(|(n, _)| n == k).map_or(*d, |(_, v)| *v) } else { *d })).collect()
}
#[cfg(test)] mod tests {
    use super::*;
    fn at(v: &[(&'static str, u32)], k: &str) -> u32 { v.iter().find(|x| x.0 == k).unwrap().1 }
    #[test] fn the_built_in_themes_are_whole_and_their_text_reads() {
        for (id, text) in BUILTIN {
            let s: Skin = serde_json::from_str(text).unwrap_or_else(|e| panic!("{id}: {e}")); assert!(!s.name.is_empty(), "{id}"); // i18n-ok: a test
            let v: serde_json::Value = serde_json::from_str(text).unwrap(); let again = serde_json::to_value(&s).unwrap(); assert_eq!(v.as_object().unwrap().len(), again.as_object().unwrap().len(), "{id}: every key is one there is"); // i18n-ok: a test
            for (k, c) in &s.colors { assert!(DARK.iter().any(|(n, _)| n == k) && hex(c).is_some(), "{id} {k}"); } // i18n-ok: a test
            for k in s.relief.keys() { assert!(FINE.contains(&k.as_str()), "{id} {k}"); } // i18n-ok: a test
            let s = whole(id); for l in [false, true] { if s.light.is_some_and(|x| x != l) { continue } let p = palette(&s, l);
                for g in ["bg", "panel", "raise"] { for (t, least) in [("text", 7.), ("dim", 4.5)] { assert!(ratio(at(&p, t), at(&p, g)) >= least || (id == "hub" || id == "light" || id == "dark"), "{id} {t} on {g}"); } } // i18n-ok: a test
                assert!(ratio(at(&p, "on-accent"), at(&p, "accent")) >= 4.5, "{id}"); } // i18n-ok: a test
        }
        // the plain ones are the web page's, to the last one
        for id in ["hub", "dark"] { assert_eq!(palette(&whole(id), false), tokens(false)); } for id in ["hub", "light"] { assert_eq!(palette(&whole(id), true), tokens(true)); } // i18n-ok: a test
        assert_eq!((polarity("hub"), polarity("cockpit"), polarity("light")), (None, Some(false), Some(true))); // i18n-ok: a test
        for (id, _, rgb) in ACCENTS {
            assert_eq!(accent_rgb(id), Some(rgb), "{id}"); // i18n-ok: a test
            assert!(ratio(on(rgb), rgb) >= 4.5, "accent {id} ({rgb:06x}) lettering contrast"); // i18n-ok: a test
        }
        assert_eq!(migrate_id("matte"), Some("cockpit")); // i18n-ok: a test
        assert_eq!(migrate_id("ink"), Some("light")); // i18n-ok: a test
        // Every theme an earlier release offered stays what the person chose.
        for id in ["hub", "dark", "light", "night", "daylight", "warm"] { assert!(known(id) && migrate_id(id).is_none(), "{id}"); } // i18n-ok: a test
        assert_eq!((polarity("night"), polarity("daylight"), polarity("warm")), (Some(false), Some(true), Some(false))); // i18n-ok: a test
        assert_eq!(migrate_id("cockpit"), None); // i18n-ok: a test
    }
    #[test] fn a_chosen_accent_reads_on_every_theme() {
        for (id, _) in BUILTIN { for light in [false, true] { let t = whole(id); if t.light.is_some_and(|l| l != light) { continue } for (name, _, rgb) in ACCENTS {
            let mut a = Skin::default(); a.colors.insert("accent".into(), text_of(rgb)); let p = palette(&t.clone().under(&a), light); // i18n-ok: a test
            for g in ["bg", "panel", "raise"] { let r = ratio(at(&p, "accent"), at(&p, g)); assert!(r >= 4.5, "{name} in {id} on {g}: {r:.2}"); } // i18n-ok: a test
            assert!(ratio(at(&p, "on-accent"), at(&p, "accent")) >= 4.5, "{name} in {id}: its lettering"); // i18n-ok: a test
        } } }
        // one that reads already is drawn as it was chosen
        let mut a = Skin::default(); a.colors.insert("accent".into(), "#ff6a00".into()); assert_eq!(at(&palette(&whole("dark").under(&a), false), "accent"), 0xff6a00); // i18n-ok: a test
    }
    #[test] fn a_dark_theme_leaves_a_light_window_alone() { assert_eq!(palette(&whole("cockpit"), true), tokens(true)); } // i18n-ok: a test
    #[test] fn whatever_the_sliders_say_the_text_can_be_read() {
        for (id, _) in BUILTIN { for up in [-0.08f32, 0., 0.1, 0.2] { for by in [0.6f32, 1., 1.6] {
            let mut c = Skin::default(); assert!(c.put("surface", &up.to_string()) && c.put("contrast", &by.to_string())); let s = whole(id).under(&c); let l = s.light.unwrap_or(false); let p = palette(&s, l); // i18n-ok: a test
            for g in ["bg", "panel", "raise"] { assert!(ratio(at(&p, "text"), at(&p, g)) >= 4.4, "{id} {up} {by} {g}: {:06x} on {:06x}", at(&p, "text"), at(&p, g)); } // i18n-ok: a test
        } } }
    }
    #[test] fn a_change_lies_over_the_theme_and_can_be_taken_back() {
        let mut c = Skin::default(); assert!(c.put("color:accent", "00ff88") && c.put("depth", "0.5") && c.put("tabs", "underline") && c.put("corners", "99") && c.put("heads", "text")); // i18n-ok: a test
        for (k, v) in [("color:nope", "ffffff"), ("color:bg", "red"), ("depth", "deep"), ("tabs", "round"), ("font", "Comic"), ("nope", "1"), ("depth", "NaN")] { assert!(!c.put(k, v), "{k}"); } // i18n-ok: a test
        let s = whole("cockpit").under(&c); let p = palette(&s, false); assert_eq!(at(&p, "accent"), 0x00ff88); assert!(ratio(at(&p, "on-accent"), 0x00ff88) > 7., "lettering of its own"); assert_eq!(at(&p, "panel"), 0x0d0e10); // i18n-ok: a test
        let t = resolve(s); assert_eq!((t.style.depth, t.style.corners, t.style.underline, t.font.as_ref(), t.heads.as_ref()), (0.5, 9., true, "Roboto", "")); // i18n-ok: a test
        for k in ["color:accent", "depth", "tabs", "corners", "heads"] { assert!(c.put(k, "")); } assert_eq!(c, Skin::default()); // i18n-ok: a test
    }
    #[test] fn a_theme_of_ones_own_is_a_file_read_again_when_it_changes() {
        let d = crate::tmp::file("theme-files", "x"); let d = d.parent().unwrap().join("themes"); let mut c = Skin::default(); c.put("color:accent", "#12ab34"); c.put("gap", "6"); // i18n-ok: a test
        let id = save_in(&d, "cockpit", &c, false).unwrap(); assert_eq!(id, "file:my-theme-1"); assert!(known(&id) && list().iter().any(|(k, _)| *k == id)); // i18n-ok: a test
        let s = whole(&id); assert_eq!((s.gap, s.depth, polarity(&id)), (Some(6.), Some(1.), Some(false))); assert_eq!(s.colors["accent"], "#12ab34"); // i18n-ok: a test
        let mut c = Skin::default(); c.put("gap", "2"); assert_eq!(save_in(&d, &id, &c, true).unwrap(), id); let s = whole(&id); assert_eq!((s.gap, s.colors["accent"].as_str(), s.depth), (Some(2.), "#12ab34", Some(1.))); // i18n-ok: a test
        assert!(!rescan_in(&d)); std::fs::write(d.join("bad.json"), "{").unwrap(); std::fs::write(d.join("loop.json"), r#"{"base":"file:loop","gap":3}"#).unwrap(); assert!(rescan_in(&d)); // i18n-ok: a test
        assert_eq!(broken()[0].0, "bad.json"); assert_eq!(whole("file:loop").gap, Some(3.)); assert_eq!(whole("file:gone"), whole("hub"), "a file that is away: the plain one"); assert!(!known("file:../x") && !known("argon")); // i18n-ok: a test
        let _ = std::fs::remove_dir_all(&d);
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
