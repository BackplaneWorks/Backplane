//! What the studio's controls are set to, and what the renderer is told of it (`backplane-sexcrandr --serve`, one command a line). The defaults,
//! ranges and presets are those of native/sexcrandr/assets_src/ui_schema.json, which the renderer starts from; a test holds the two together.
//! Nothing here draws.
use serde_json::Value;
use std::collections::BTreeSet;

/// The menus of the tool bar. `More`: what a narrow pane has no room for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MenuKind {
    Main,
    Camera,
    Light,
    Show,
    Quality,
    More,
}

/// A number the renderer takes with `val`: its range, the step it moves in, and how it is written.
pub(crate) struct Dial {
    pub key: &'static str,
    pub name: &'static str,
    pub lo: f32,
    pub hi: f32,
    pub step: f32,
    pub places: usize,
    pub pre: &'static str,
    pub post: &'static str,
}

const fn dial(key: &'static str, name: &'static str, range: (f32, f32), step: f32, places: usize, pre: &'static str, post: &'static str) -> Dial {
    Dial { key, name, lo: range.0, hi: range.1, step, places, pre, post }
}

#[rustfmt::skip]
pub(crate) const DIALS: [Dial; 20] = [
    dial("env", "Env Intensity", (0., 2.5), 0.05, 2, "", ""), // i18n-ok: drawn through trs
    dial("rotation", "Env Rotation", (-180., 180.), 1., 0, "", "°"), // i18n-ok: drawn through trs
    dial("key", "Intensity", (0., 5.), 0.05, 2, "", ""), // i18n-ok: drawn through trs
    dial("exposure", "Exposure", (-3., 3.), 0.05, 2, "", " EV"), // i18n-ok: drawn through trs
    dial("ao", "AO Intensity", (0., 2.), 0.05, 2, "", ""), // i18n-ok: drawn through trs
    dial("samples", "PT Samples", (1., 128.), 1., 0, "", " spp"), // i18n-ok: drawn through trs
    dial("opacity", "Mask Opacity", (0., 100.), 1., 0, "", "%"), // i18n-ok: drawn through trs
    dial("relief", "Copper Relief", (0., 2.5), 0.05, 2, "", ""), // i18n-ok: drawn through trs
    dial("coat", "Clearcoat", (0., 1.5), 0.05, 2, "", ""), // i18n-ok: drawn through trs
    dial("rough", "Roughness", (0.4, 1.8), 0.05, 2, "", ""), // i18n-ok: drawn through trs
    dial("focal", "Focal Length", (24., 135.), 1., 0, "", " mm"), // i18n-ok: drawn through trs
    dial("aperture", "Aperture", (1.4, 32.), 0.1, 1, "f/", ""), // i18n-ok: drawn through trs
    dial("focusOffset", "Focus Nudge", (-15., 15.), 0.2, 1, "", " mm"), // i18n-ok: drawn through trs
    dial("minX", "Min", (0., 100.), 0.1, 1, "", "%"), // i18n-ok: drawn through trs
    dial("maxX", "Max", (0., 100.), 0.1, 1, "", "%"), // i18n-ok: drawn through trs
    dial("minY", "Min", (0., 100.), 0.1, 1, "", "%"), // i18n-ok: drawn through trs
    dial("maxY", "Max", (0., 100.), 0.1, 1, "", "%"), // i18n-ok: drawn through trs
    dial("minZ", "Min", (0., 100.), 0.1, 1, "", "%"), // i18n-ok: drawn through trs
    dial("maxZ", "Max", (0., 100.), 0.1, 1, "", "%"), // i18n-ok: drawn through trs
    dial("", "", (0., 1.), 1., 0, "", ""), // what an unknown key reads as
];

pub(crate) fn dial_of(key: &str) -> &'static Dial {
    DIALS.iter().find(|d| d.key == key).unwrap_or(&DIALS[DIALS.len() - 1])
}

#[rustfmt::skip]
pub(crate) const HDRIS: [&str; 14] = [
    "Studio Rig (Procedural)", "Studio Small 09 (Softbox)", "Studio Kontrast 03 (Crisp)", "Ferndale 11 (Dark Ceiling)", // i18n-ok: drawn through trs
    "Wooden Studio 15 (Soft Dark)", "Wooden Studio 09 (Red/Teal LED)", "Neon Photostudio (Moody)", "Aerodynamics Workshop (Env)", // i18n-ok: drawn through trs
    "Machine Shop (Env)", "Garage Workshop (Env)", "Sunlit Loft (Env)", "Glass Atrium (Env)", "Golden Hour Sunset (Env)", "Shanghai Night (Env)", // i18n-ok: drawn through trs
];
pub(crate) const BACKDROPS: [&str; 4] = ["Dark Obsidian", "Light Product", "KiCad Gradient", "Transparent"]; // i18n-ok: drawn through trs
pub(crate) const TONES: [&str; 3] = ["AgX Medium High Contrast", "ACES Filmic", "Khronos Neutral"]; // i18n-ok: drawn through trs
pub(crate) const RESOLUTIONS: [&str; 3] = ["1920 × 1080", "2400 × 1600", "3840 × 2160"];
/// A finish of the solder mask: its name, colour, clear coat and roughness.
#[rustfmt::skip]
pub(crate) const FINISHES: [(&str, &str, f32, f32); 9] = [
    ("Matte Black", "#22242a", 0.3, 1.45), ("Gloss Black", "#15171e", 1.35, 0.65), ("Green", "#105938", 1., 1.), // i18n-ok: drawn through trs
    ("Red", "#740d1c", 1., 1.), ("Blue", "#164f8a", 1., 1.), ("White", "#e9e9e4", 0.9, 1.1), // i18n-ok: drawn through trs
    ("Purple", "#4f2175", 1., 1.), ("Yellow", "#e07c00", 1., 1.), ("Custom tint", "#ffffff", 1., 1.), // i18n-ok: drawn through trs
];
/// The last finish: a colour of the person's own. White is the board's own colour, untinted.
pub(crate) const CUSTOM: usize = FINISHES.len() - 1;
pub(crate) const TINTS: [&str; 8] = ["#ffffff", "#0b5a5a", "#10233f", "#2f6f9f", "#b8480e", "#b83a78", "#6b7076", "#a07a45"];
/// The camera presets and the lens each one sets; the plain sides keep the lens there is.
#[rustfmt::skip]
pub(crate) const CAMERAS: [(&str, Option<f32>); 10] = [
    ("hero", Some(85.)), ("closeup", Some(105.)), ("corner", Some(105.)), ("edge", Some(100.)),
    ("top", None), ("bottom", None), ("front", None), ("back", None), ("left", None), ("right", None),
];

/// A part of the board, as the renderer's scene lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Part {
    pub name: String,
    pub value: String,
    pub footprint: String,
    pub layer: String,
    pub mount: String,
    pub dnp: bool,
    pub x: f32,
    pub y: f32,
    pub rot: f32,
}
impl Part {
    fn bottom(&self) -> bool {
        let l = self.layer.to_ascii_lowercase();
        l.starts_with("b.") || l.starts_with("bot") || l.starts_with("back")
    }
}

/// What the renderer says of the board it has (`meta`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SceneMeta {
    pub size: (f32, f32),
    pub layers: u32,
    pub adapter: String,
    pub parts: Vec<Part>,
}
impl SceneMeta {
    pub fn parse(json: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(json).ok().filter(Value::is_object)?;
        let n = |v: &Value| v.as_f64().filter(|n| n.is_finite()).unwrap_or(0.) as f32;
        let s = |v: &Value| v.as_str().unwrap_or("").to_string();
        let mut parts: Vec<Part> = v["components"].as_array().into_iter().flatten().filter(|p| p.is_object()).map(|p| Part {
            name: s(&p["ref"]), value: s(&p["val"]), footprint: s(&p["fp"]), layer: s(&p["layer"]), mount: s(&p["mount"]),
            dnp: p["dnp"].as_bool().unwrap_or(p["dnp"] == 1), x: n(&p["x"]), y: n(&p["y"]), rot: n(&p["rot"]),
        }).collect();
        // C2 before C10
        parts.sort_by_cached_key(|p| {
            let at = p.name.find(|c: char| c.is_ascii_digit()).unwrap_or(p.name.len());
            let digits: String = p.name[at..].chars().take_while(char::is_ascii_digit).collect();
            (p.name[..at].to_string(), digits.parse::<u64>().unwrap_or(0), p.name.clone())
        });
        Some(SceneMeta { size: (n(&v["board_x_mm"]), n(&v["board_z_mm"])), layers: v["layers"].as_u64().unwrap_or(0) as u32, adapter: s(&v["adapter"]), parts })
    }
    /// "84.0 × 54.0 mm (4L)"
    pub fn board(&self) -> String {
        if self.size.0 <= 0. || self.size.1 <= 0. { return String::new() }
        let layers = if self.layers > 0 { format!(" ({}L)", self.layers) } else { String::new() }; // i18n-ok: a count
        format!("{:.1} × {:.1} mm{layers}", self.size.0, self.size.1) // i18n-ok: units
    }
}

/// A slider the mouse has hold of, and what it stood at before.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Drag { pub key: &'static str, pub was: f32 }

/// Which side's parts are listed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Side { #[default] All, Top, Bottom }

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StudioState {
    // the renderer's settings
    pub bg: usize, pub hdri: usize, pub tone: usize, pub body: usize, pub finish: usize, pub resolution: usize,
    pub tint: String,
    pub flip: bool, pub turntable: bool, pub realtime: bool, pub ortho: bool, pub dof: bool, pub bloom: bool,
    pub components: bool, pub solder: bool, pub mask: bool, pub silk: bool, pub copper: bool, pub mat: bool, pub chrome_preview: bool,
    pub clip_x: bool, pub clip_y: bool, pub clip_z: bool, pub transparent: bool,
    pub env: f32, pub rotation: f32, pub key: f32, pub exposure: f32, pub ao: f32, pub samples: f32,
    pub opacity: f32, pub relief: f32, pub coat: f32, pub rough: f32,
    pub focal: f32, pub aperture: f32, pub focus_offset: f32,
    pub min_x: f32, pub max_x: f32, pub min_y: f32, pub max_y: f32, pub min_z: f32, pub max_z: f32,
    // the window's own
    /// The next press on the picture says what is to be sharp.
    pub click_focus: bool,
    pub open_menu: Option<MenuKind>,
    pub inspector: bool,
    pub inspector_tab: usize,
    pub part_filter: String,
    pub part_side: Side,
    /// An index into `meta.parts`.
    pub selected_part: Option<usize>,
    pub collapsed_sections: BTreeSet<String>,
    pub drag: Option<Drag>,
    // what the renderer said
    pub meta: Option<SceneMeta>,
    /// Samples so far, samples wanted, denoised.
    pub prog: Option<(u32, u32, bool)>,
}

impl Default for StudioState {
    fn default() -> Self {
        StudioState {
            bg: 0, hdri: 0, tone: 0, body: 0, finish: CUSTOM, resolution: 1,
            tint: FINISHES[CUSTOM].1.into(),
            flip: false, turntable: false, realtime: false, ortho: false, dof: true, bloom: true,
            components: true, solder: true, mask: true, silk: true, copper: false, mat: true, chrome_preview: false,
            clip_x: false, clip_y: false, clip_z: false, transparent: false,
            env: 0.6, rotation: 0., key: 1.95, exposure: 0., ao: 0.95, samples: 32.,
            opacity: 100., relief: 1.08, coat: 1., rough: 1.,
            focal: 85., aperture: 18., focus_offset: 0.,
            min_x: 0., max_x: 100., min_y: 0., max_y: 100., min_z: 0., max_z: 100.,
            click_focus: false, open_menu: None, inspector: false, inspector_tab: 0, part_filter: String::new(), part_side: Side::All,
            selected_part: None, collapsed_sections: BTreeSet::new(), drag: None, meta: None, prog: None,
        }
    }
}

/// The renderer's names for the fields: one list, a getter, a place to put the new value, and the names for a walk over them all.
macro_rules! keyed {
    ($get:ident, $put:ident, $all:ident, $t:ty; $($key:literal => $f:ident),* $(,)?) => {
        impl StudioState {
            pub const $all: &'static [&'static str] = &[$($key),*];
            pub fn $get(&self, key: &str) -> Option<$t> { Some(match key { $($key => self.$f,)* _ => return None }) }
            fn $put(&mut self, key: &str) -> Option<&mut $t> { Some(match key { $($key => &mut self.$f,)* _ => return None }) }
        }
    };
}
keyed!(flag_at, flag_mut, FLAGS, bool;
    "ortho" => ortho, "flip" => flip, "turntable" => turntable, "realtime" => realtime, "dof" => dof, "bloom" => bloom,
    "components" => components, "solder" => solder, "mask" => mask, "silk" => silk, "copper" => copper, "mat" => mat,
    "chromePreview" => chrome_preview, "clipX" => clip_x, "clipY" => clip_y, "clipZ" => clip_z, "transparent" => transparent);
keyed!(number_at, number_mut, NUMBERS, f32;
    "env" => env, "rotation" => rotation, "key" => key, "exposure" => exposure, "ao" => ao, "samples" => samples,
    "opacity" => opacity, "relief" => relief, "coat" => coat, "rough" => rough, "focal" => focal, "aperture" => aperture,
    "focusOffset" => focus_offset, "minX" => min_x, "maxX" => max_x, "minY" => min_y, "maxY" => max_y, "minZ" => min_z, "maxZ" => max_z);
keyed!(choice_at, choice_mut, CHOICES, usize; "bg" => bg, "hdri" => hdri, "tone" => tone, "body" => body, "resolution" => resolution);

fn hex(s: &str) -> Option<String> {
    let s = s.trim().trim_start_matches('#');
    (s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{}", s.to_ascii_lowercase()))
}

impl StudioState {
    pub fn flag(&self, key: &str) -> bool { self.flag_at(key).unwrap_or(false) }
    pub fn number(&self, key: &str) -> f32 { self.number_at(key).unwrap_or(0.) }
    pub fn choice(&self, key: &str) -> usize { self.choice_at(key).unwrap_or(0) }

    /// Each of these says what the renderer is to be told; None when nothing changed.
    pub fn set(&mut self, key: &str, on: bool) -> Option<String> {
        let f = self.flag_mut(key).filter(|f| **f != on)?;
        *f = on;
        Some(format!("set {key} {}", u8::from(on))) // i18n-ok: renderer protocol
    }
    pub fn toggle(&mut self, key: &str) -> Option<String> { let on = !self.flag(key); self.set(key, on) }
    pub fn choose(&mut self, key: &str, n: usize) -> Option<String> {
        let most = match key { "bg" => BACKDROPS.len(), "hdri" => HDRIS.len(), "tone" => TONES.len(), "body" => 3, _ => RESOLUTIONS.len() };
        let f = self.choice_mut(key).filter(|f| **f != n && n < most)?;
        *f = n;
        Some(format!("val {key} {n}")) // i18n-ok: renderer protocol
    }
    /// What a number may be now: its range, and for the ends of a cut the other end.
    fn range(&self, key: &str) -> (f32, f32) {
        let d = dial_of(key);
        match key {
            "minX" => (d.lo, self.max_x), "minY" => (d.lo, self.max_y), "minZ" => (d.lo, self.max_z),
            "maxX" => (self.min_x, d.hi), "maxY" => (self.min_y, d.hi), "maxZ" => (self.min_z, d.hi),
            _ => (d.lo, d.hi),
        }
    }
    /// A number put on its step and into its range.
    pub fn put(&mut self, key: &str, v: f32) -> Option<String> {
        let (d, (lo, hi)) = (dial_of(key), self.range(key));
        if !v.is_finite() { return None }
        // (+ 0. makes a -0 a 0)
        let v = ((v / d.step).round() * d.step).clamp(lo, hi) + 0.;
        self.put_raw(key, v)
    }
    /// As it was before a drag, or as the renderer starts: 1.08 is on no step.
    pub fn put_raw(&mut self, key: &str, v: f32) -> Option<String> {
        let f = self.number_mut(key).filter(|f| (**f - v).abs() > 1e-4)?;
        *f = v;
        Some(self.val(key))
    }
    fn val(&self, key: &str) -> String { format!("val {key} {:.*}", dial_of(key).places, self.number(key)) } // i18n-ok: renderer protocol
    pub fn reset(&mut self, key: &str) -> Option<String> {
        let to = if matches!(key, "coat" | "rough") { let f = FINISHES[self.finish]; if key == "coat" { f.2 } else { f.3 } } else { Self::default().number(key) };
        self.put_raw(key, to)
    }
    /// How far along its slider a number is, 0 to 1, and the number that far along.
    pub fn part(&self, key: &str) -> f32 { let d = dial_of(key); ((self.number(key) - d.lo) / (d.hi - d.lo)).clamp(0., 1.) }
    pub fn slide(&mut self, key: &str, part: f32) -> Option<String> { let d = dial_of(key); self.put(key, d.lo + part.clamp(0., 1.) * (d.hi - d.lo)) }
    pub fn shown(&self, key: &str) -> String {
        let d = dial_of(key);
        let n = format!("{:.*}", d.places, self.number(key));
        let n = if n.starts_with('-') && n.bytes().all(|b| matches!(b, b'-' | b'0' | b'.')) { &n[1..] } else { &n };
        format!("{}{n}{}", d.pre, d.post)
    }
    /// The tool bar's lens stop: "f/18", "f/2.8".
    pub fn stop(&self) -> String {
        if (self.aperture - self.aperture.round()).abs() < 0.05 { format!("f/{:.0}", self.aperture) } else { format!("f/{:.1}", self.aperture) }
    }

    fn wear(&mut self, n: usize) { let f = FINISHES[n]; (self.finish, self.tint, self.coat, self.rough) = (n, f.1.into(), f.2, f.3); }
    pub fn set_finish(&mut self, n: usize) -> Option<String> {
        if n >= FINISHES.len() { return None }
        self.wear(n);
        Some(format!("finish {n}")) // i18n-ok: renderer protocol
    }
    /// A colour of the person's own: "#rrggbb", or without the "#".
    pub fn set_tint(&mut self, code: &str) -> Option<String> {
        let code = hex(code).filter(|c| *c != self.tint)?;
        (self.finish, self.tint) = (CUSTOM, code);
        Some(format!("str tint {}", self.tint)) // i18n-ok: renderer protocol
    }

    /// Studio lit, copper only, hide board: one of the three.
    pub fn view(&self) -> usize { if self.body == 2 { 2 } else if self.copper { 1 } else { 0 } }
    pub fn set_view(&mut self, n: usize) -> Vec<String> { [self.set("copper", n == 1), self.choose("body", if n == 2 { 2 } else { 0 })].into_iter().flatten().collect() }
    /// Realtime, studio, ultra: one of the three.
    pub fn quality(&self) -> usize { if self.realtime { 0 } else if self.samples > 32. { 2 } else { 1 } }
    pub fn set_quality(&mut self, n: usize) -> Vec<String> {
        let samples = match n { 0 => None, 1 => self.put("samples", 32.), _ => self.put("samples", 96.) };
        [samples, self.set("realtime", n == 0)].into_iter().flatten().collect()
    }
    /// A camera preset, with what the renderer changes of its own accord for it.
    pub fn shot(&mut self, name: &str) -> Option<String> {
        let (name, lens) = CAMERAS.iter().find(|s| s.0 == name)?;
        (self.flip, self.turntable) = (*name == "bottom", false);
        if let Some(mm) = lens { self.focal = *mm; }
        Some(format!("shot {name}")) // i18n-ok: renderer protocol
    }
    /// The next press on the picture sets the focus. Depth of field goes on with it, or nothing would be seen of it.
    pub fn pick_focus(&mut self) -> Option<String> {
        self.click_focus = !self.click_focus;
        if self.click_focus { self.set("dof", true) } else { Some("set clickFocus 0".into()) } // i18n-ok: renderer protocol
    }
    /// The camera was turned or moved by hand: the renderer stops its turntable then. True when it was going.
    pub fn steered(&mut self) -> bool { std::mem::take(&mut self.turntable) }
    /// A press on the picture at `u`, `v` (0 to 1 from its top left) while a focus is picked.
    pub fn focus_at(&mut self, u: f32, v: f32) -> Option<String> {
        if !std::mem::take(&mut self.click_focus) { return None }
        Some(format!("clickfocus {:.4} {:.4}", u.clamp(0., 1.), v.clamp(0., 1.))) // i18n-ok: renderer protocol
    }
    pub fn focus_part(&mut self) -> Vec<String> {
        let Some((x, y, bottom)) = self.selected().map(|p| (p.x, p.y, p.bottom())) else { return Vec::new() };
        let mut out: Vec<String> = self.set("flip", bottom).into_iter().collect();
        out.push(format!("focus {x:.3} {y:.3}")); // i18n-ok: renderer protocol
        out
    }

    /// What a renderer that just started is told, so it stands where these controls do.
    pub fn replay(&self) -> Vec<String> {
        let (mut out, mut there) = (Vec::new(), Self::default());
        if self.finish != there.finish { out.extend(there.set_finish(self.finish)); }
        if self.tint != there.tint { out.extend(there.set_tint(&self.tint)); }
        for k in Self::CHOICES { out.extend(there.choose(k, self.choice(k))); }
        for k in Self::NUMBERS { out.extend(there.put_raw(k, self.number(k))); }
        for k in Self::FLAGS { out.extend(there.set(k, self.flag(k))); }
        out
    }

    /// A line of the renderer that these controls are to know of. False: it is not one.
    pub fn hear(&mut self, line: &str) -> bool {
        if let Some(json) = line.strip_prefix("meta ") {
            let Some(meta) = SceneMeta::parse(json) else { return true };
            // the same part stays chosen when the board is read again
            let was = self.selected().map(|p| p.name.clone());
            self.selected_part = was.and_then(|n| meta.parts.iter().position(|p| p.name == n));
            self.meta = Some(meta);
            return true;
        }
        let Some(rest) = line.strip_prefix("prog ") else { return false };
        let n: Vec<u32> = rest.split_whitespace().filter_map(|n| n.parse().ok()).collect();
        if let [done, of, clean] = n[..] { self.prog = Some((done, of, clean != 0)); }
        true
    }
    /// A picture came: made of `samples`, 0 for one drawn at once.
    pub fn drawn(&mut self, samples: u32) {
        match self.prog {
            _ if samples == 0 => self.prog = None,
            Some((n, ..)) if n >= samples => {}
            _ => self.prog = Some((samples, samples, false)),
        }
    }
    /// "12/32", "32 spp (OIDN)"; None while the pictures are drawn at once.
    pub fn progress(&self) -> Option<String> {
        let (n, of, clean) = self.prog.filter(|p| !self.realtime && p.0 > 0)?;
        Some(if n < of { format!("{n}/{of}") } else if clean { format!("{n} spp (OIDN)") } else { format!("{n} spp") }) // i18n-ok: units and a program's name
    }

    pub fn selected(&self) -> Option<&Part> { self.meta.as_ref()?.parts.get(self.selected_part?) }
    /// The parts the list shows, as places in `meta.parts`.
    pub fn listed(&self) -> Vec<usize> {
        let words = self.part_filter.to_lowercase();
        self.meta.iter().flat_map(|m| m.parts.iter().enumerate()).filter(|(_, p)| match self.part_side { Side::All => true, Side::Top => !p.bottom(), Side::Bottom => p.bottom() })
            .filter(|(_, p)| words.split_whitespace().all(|w| [&p.name, &p.value, &p.footprint].iter().any(|t| t.to_lowercase().contains(w)))).map(|(n, _)| n).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_controls_start_where_the_renderer_does() {
        let schema: Value = serde_json::from_str(include_str!("../../../../sexcrandr/assets_src/ui_schema.json")).unwrap();
        let (d, s) = (&schema["defaults"], StudioState::default());
        for k in StudioState::FLAGS { assert_eq!(d[*k], s.flag(k), "{k}"); }
        for k in StudioState::CHOICES { assert_eq!(d[*k], s.choice(k), "{k}"); }
        for k in StudioState::NUMBERS { assert!((d[*k].as_f64().unwrap() as f32 - s.number(k)).abs() < 1e-5, "{k}"); assert_eq!(dial_of(k).key, *k); }
        assert!(d["finish"] == s.finish && d["tint"] == s.tint.as_str());
        for (n, h) in HDRIS.iter().enumerate() { assert_eq!(schema["hdris"][n][0], *h); }
        assert_eq!(schema["hdris"].as_array().unwrap().len(), HDRIS.len());
        for (n, f) in FINISHES.iter().enumerate() {
            let g = &schema["finishes"][n];
            assert!(g[0] == f.0 && g[1] == f.1, "{}", f.0);
            assert!((g[2].as_f64().unwrap() as f32 - f.2).abs() < 1e-5 && (g[3].as_f64().unwrap() as f32 - f.3).abs() < 1e-5, "{}", f.0);
        }
        for (n, r) in RESOLUTIONS.iter().enumerate() { assert_eq!(format!("{} × {}", schema["resolutions"][n][0], schema["resolutions"][n][1]), *r); }
        for (name, lens) in CAMERAS { assert_eq!(schema["shots"][name][3].as_f64().map(|v| v as f32), lens, "{name}"); }
        // every slider there is has its range, step and words
        for tab in schema["tabs"].as_array().unwrap() {
            for row in tab["sections"].as_array().unwrap().iter().flat_map(|s| s.as_array().unwrap().iter().skip(1)).filter(|r| r[0] == "slider") {
                let k = row[1].as_str().unwrap();
                if matches!(k, "azimuth" | "elevation") { continue }
                let (dial, f) = (dial_of(k), |n: usize| row[n].as_f64().unwrap() as f32);
                assert_eq!((dial.name, dial.lo, dial.hi, dial.step, dial.post), (row[2].as_str().unwrap(), f(3), f(4), f(5), row[6].as_str().unwrap()), "{k}");
            }
        }
    }

    #[test]
    fn a_slider_stays_on_its_steps_and_in_its_range() {
        let mut s = StudioState::default();
        assert_eq!(s.slide("env", 2.).as_deref(), Some("val env 2.50"));
        assert_eq!(s.slide("env", 1.), None, "nothing changed, nothing said");
        assert_eq!(s.slide("aperture", -1.).as_deref(), Some("val aperture 1.4"));
        assert_eq!(s.slide("samples", 0.5).as_deref(), Some("val samples 65"));
        assert_eq!(s.put("exposure", 0.62).as_deref(), Some("val exposure 0.60"));
        assert_eq!((s.shown("exposure"), s.shown("aperture"), s.shown("opacity")), ("0.60 EV".into(), "f/1.4".into(), "100%".into()));
        assert_eq!(s.put("rotation", -44.6).as_deref(), Some("val rotation -45"));
        assert_eq!(s.shown("rotation"), "-45°");
        s.exposure = -0.0;
        assert_eq!(s.shown("exposure"), "0.00 EV");
        assert_eq!((s.put("focal", f32::NAN), s.put("nothing", 1.)), (None, None));
        // the ends of a cut do not pass each other
        assert_eq!(s.put("minX", 60.).as_deref(), Some("val minX 60.0"));
        assert_eq!(s.put("maxX", 20.).as_deref(), Some("val maxX 60.0"));
        assert!((s.part("maxX") - 0.6).abs() < 1e-5);
        assert_eq!(s.reset("maxX").as_deref(), Some("val maxX 100.0"));
        // a default that is on no step comes back exactly
        s.put("relief", 2.);
        assert_eq!(s.reset("relief").as_deref(), Some("val relief 1.08"));
        assert_eq!((s.stop(), { s.aperture = 18.; s.stop() }), ("f/1.4".into(), "f/18".into()));
    }

    #[test]
    fn a_finish_brings_its_colour_coat_and_roughness() {
        let mut s = StudioState::default();
        assert_eq!(s.set_finish(1).as_deref(), Some("finish 1"));
        assert_eq!((s.tint.as_str(), s.coat, s.rough), ("#15171e", 1.35, 0.65));
        s.put("coat", 0.2);
        assert_eq!(s.reset("coat").as_deref(), Some("val coat 1.35"), "a finish's own is what its slider goes back to");
        assert_eq!(s.set_tint("B8480E").as_deref(), Some("str tint #b8480e"));
        assert_eq!((s.finish, s.coat), (CUSTOM, 1.35));
        for bad in ["#b8480e", "red", "#12345", "#12345g", "é12345"] { assert_eq!(s.set_tint(bad), None, "{bad}"); }
        assert_eq!(s.set_finish(9), None);
    }

    #[test]
    fn menus_say_what_the_renderer_understands() {
        let mut s = StudioState::default();
        assert_eq!(s.toggle("chromePreview").as_deref(), Some("set chromePreview 1"));
        assert_eq!((s.choose("hdri", 13).as_deref(), s.choose("hdri", 14)), (Some("val hdri 13"), None));
        assert_eq!(s.set_view(1), ["set copper 1"]);
        assert_eq!(s.set_view(2), ["set copper 0", "val body 2"]);
        assert_eq!((s.view(), s.set_view(0), s.view()), (2, vec!["val body 0".to_string()], 0));
        assert_eq!(s.set_quality(0), ["set realtime 1"]);
        assert_eq!(s.set_quality(2), ["val samples 96", "set realtime 0"]);
        assert_eq!((s.quality(), s.set_quality(1), s.quality()), (2, vec!["val samples 32".to_string()], 1));
        s.turntable = true;
        assert_eq!(s.shot("bottom").as_deref(), Some("shot bottom"));
        assert_eq!((s.flip, s.turntable, s.focal), (true, false, 85.));
        s.shot("closeup");
        assert_eq!((s.flip, s.focal, s.shot("nowhere")), (false, 105., None));
        // a focus is picked once
        s.set("dof", false);
        assert_eq!(s.focus_at(0.5, 0.5), None);
        assert_eq!(s.pick_focus().as_deref(), Some("set dof 1"));
        assert_eq!(s.focus_at(0.25, 1.5).as_deref(), Some("clickfocus 0.2500 1.0000"));
        assert_eq!((s.click_focus, s.focus_at(0.5, 0.5)), (false, None));
        // picked and left again without a press: back to the renderer's own focus
        s.pick_focus();
        assert_eq!((s.pick_focus().as_deref(), s.click_focus), (Some("set clickFocus 0"), false));
        s.turntable = true;
        assert!(s.steered() && !s.turntable && !s.steered());
    }

    #[test]
    fn a_renderer_started_again_is_told_what_changed_and_no_more() {
        let mut s = StudioState::default();
        assert!(s.replay().is_empty());
        s.set_finish(0);
        s.put("coat", 0.5);
        s.toggle("silk");
        s.choose("bg", 1);
        s.put("minZ", 40.);
        assert_eq!(s.replay(), ["finish 0", "val bg 1", "val coat 0.50", "val minZ 40.0", "set silk 0"]);
        s.set_tint("#123456");
        assert_eq!(s.replay()[0], "str tint #123456");
    }

    #[test]
    fn the_board_and_its_parts_are_read_and_filtered() {
        let line = r#"meta {"board_x_mm":84,"board_z_mm":54.04,"layers":4,"adapter":"Apple M5 Pro","components":[
            {"ref":"C10","val":"100n","fp":"C_0402","layer":"F.Cu","mount":"smd","dnp":false,"x":1.5,"y":-2,"rot":90},
            {"ref":"C2","val":"10u","fp":"C_0805","layer":"B.Cu","mount":"smd","dnp":true,"x":3,"y":4,"rot":0}, 7,
            {"ref":"U1","val":"RP2040","fp":"QFN-56","layer":"F.Cu","mount":"smd","x":30.1234,"y":20,"rot":180}]}"#.replace('\n', "");
        let mut s = StudioState::default();
        assert!(s.hear(&line));
        let m = s.meta.clone().unwrap();
        assert_eq!((m.board().as_str(), m.adapter.as_str()), ("84.0 × 54.0 mm (4L)", "Apple M5 Pro"));
        assert_eq!(m.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["C2", "C10", "U1"]);
        assert!(m.parts[0].dnp && !m.parts[2].dnp);
        s.part_side = Side::Bottom;
        assert_eq!(s.listed(), [0]);
        s.part_side = Side::Top;
        s.part_filter = "qfn rp".into();
        assert_eq!(s.listed(), [2]);
        s.selected_part = Some(2);
        assert_eq!(s.focus_part(), ["focus 30.123 20.000"]);
        s.selected_part = Some(0);
        assert_eq!(s.focus_part(), ["set flip 1", "focus 3.000 4.000"]);
        assert!(s.flip);
        s.selected_part = Some(2);
        assert_eq!(s.focus_part(), ["set flip 0", "focus 30.123 20.000"]);
        assert!(!s.flip);
        // read again with a part less: the same one stays chosen; gone, none is
        assert!(s.hear(r#"meta {"components":[{"ref":"U1"}]}"#));
        assert_eq!((s.selected_part, s.meta.as_ref().unwrap().board()), (Some(0), String::new()));
        assert!(s.hear(r#"meta {"components":[]}"#) && s.selected_part.is_none());
        // what does not read leaves what was
        assert!(s.hear("meta {broken") && s.meta.is_some());
        assert!(!s.hear("loaded") && !s.hear("metadata"));
    }

    #[test]
    fn progress_reads_as_the_renderer_goes() {
        let mut s = StudioState::default();
        assert_eq!(s.progress(), None);
        assert!(s.hear("prog 12 32 0"));
        assert_eq!(s.progress().as_deref(), Some("12/32"));
        s.hear("prog 32 32 1");
        s.drawn(32);
        assert_eq!(s.progress().as_deref(), Some("32 spp (OIDN)"));
        assert!(s.hear("prog x y") && s.prog == Some((32, 32, true)));
        s.drawn(0);
        assert_eq!(s.progress(), None, "moved: drawn at once again");
        s.drawn(4);
        assert_eq!(s.progress().as_deref(), Some("4 spp"), "a renderer that says no progress");
        s.realtime = true;
        assert_eq!(s.progress(), None);
    }
}
