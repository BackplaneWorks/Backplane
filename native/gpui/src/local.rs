//! Settings that belong to this device: kept in a file beside the client's other per-device state, read at start, written when one changes, and
//! NEVER sent to the hub (nothing in this file builds a `Command`; the hub-wide settings are the hub's, shown apart in the dialog).
//! Path: `$BACKPLANE_GPUI_LOCAL` (tests), else `$XDG_CONFIG_HOME/backplane-gpui/local-settings.json`, else `~/.config/backplane-gpui/...`.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

/// The 3D viewers' background (Mech and 3D board share it): follow the theme, or light, dark, or a colour of the person's own (docs/VIEWER-BACKGROUND.md).
/* i18n-ok: labels the settings page draws through tr */ pub const VIEWER_BGS: [(&str, &str); 4] = [("auto", "Auto"), ("light", "Light"), ("dark", "Dark"), ("custom", "Custom")];
/// Which renderer draws the 3D view: Auto keeps light models on integrated graphics and migrates heavy ones to a dedicated GPU when available.
/* i18n-ok: labels the settings page draws through tr */ pub const SOLID_RENDERERS: [(&str, &str); 4] = [("auto", "Auto"), ("dedicated", "Dedicated GPU"), ("integrated", "Integrated GPU"), ("cpu", "CPU")];
/* i18n-ok: labels the settings page draws through tr; colour names */ pub const VIEWER_BG_SWATCHES: [(&str, u32); 8] = [("Slate", 0x8a94a6), ("Graphite", 0x5a5f66), ("Sand", 0xd9cfb8), ("Sky", 0xa9c7e8), ("Mint", 0xa8d8c0), ("Rose", 0xe2b4bd), ("Plum", 0x6b5b7b), ("Navy", 0x2f4468)];
/* i18n-ok: labels the settings page draws through tr; font names */ pub const FONTS: [(&str, &str); 5] = [("JetBrains Mono", "JetBrains Mono"), ("Noto Sans Mono CJK JP", "Noto Sans Mono"), (".SystemUIFont", "System UI"), ("Roboto", "Roboto"), ("DINish", "DINish")];
/* i18n-ok: labels the settings page draws through tr; font names */ pub const VIEWS: [(&str, &str); 2] = [("last", "Where I left off"), ("list", "The thread list")];
/// This device's app's release channels (`update::rel::channel`'s names): stable, beta, or nightly.
pub const APP_CHANNELS: [&str; 3] = ["stable", "beta", "nightly"];
pub const TEXT_PCT: (u32, u32, u32) = (80, 160, 5);   // min, max, step (the slider's stops)
/// Every text size the slider can stop at.
#[cfg(test)] pub fn text_sizes() -> impl Iterator<Item = u32> { (TEXT_PCT.0..=TEXT_PCT.1).step_by(TEXT_PCT.2 as usize) }
/// The sidebar's width: Settings steps it by 24 px; a drag of its right edge sets 200 to 480 px (screens/viewer.rs `clamp_side`), kept as it is.
pub const SIDEBAR_PX: (u32, u32, u32) = (180, 480, 24);
/// The viewer pane's width: 0 is the default (VIEWER_PX_DEFAULT); a drag on its left edge sets it, a double click puts it back.
pub const VIEWER_PX: (u32, u32) = (380, 3200);
pub const VIEWER_PX_DEFAULT: u32 = 700;
/// Keystrokes a shortcut can be set to (a pick, not free text: a bad keystroke would unbind the action).
pub const KEYS: [&str; 8] = ["enter", "ctrl-enter", "escape", "ctrl-b", "ctrl-k", "ctrl-shift-b", "ctrl-shift-k", "alt-s"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Local {
    /// The interface language: "auto" (the system's), "en", "ja" or "es" (`i18n::CHOICES`).
    pub lang: String,
    /// Per-machine, per-project overrides. Hiding a model never touches the design.
    pub mech_shelf: BTreeMap<String, BTreeMap<String,bool>>,
    pub theme: String, pub viewer_bg: String, pub viewer_bg_rgb: u32, pub solid_renderer: String, pub text_pct: u32, pub font: String, pub sidebar_px: u32, pub viewer_px: u32, pub sidebar_open: bool,
    /// The Diff page in one column or two ("split"): this device's choice, kept across restarts ("": not chosen, the hub's).
    pub diff_mode: String,
    pub editor: String, pub notifications: bool, pub default_view: String, pub shortcuts: BTreeMap<String, String>,
    /// Starred models ("provider/model"), listed first in the model menu; kept on this device.
    pub favs: Vec<String>,
    /// Split's panes put away on this device ("sch", "pcb", "3d" words, as 0.14's split.hide) and where its two dividers sit
    /// (the schematic's share beside the board and 3D, the board's share beside the 3D; 0 is the default).
    pub split_hide: String, pub split_main: f32, pub split_side: f32,
    /// Streamer mode (streamer.rs): on by the person's switch; and whether it turns on by itself while the screen is shared (a portal /
    /// PipeWire screen cast, where the platform can tell) or while a known recording app runs (an opt-in guess).
    pub streamer: bool, pub streamer_share: bool, pub streamer_apps: bool,
    /// the Backplane KiCad update put off with "Not now": "<version>|<epoch s>" (offered again a day later, or a newer one at once)
    pub kicad_update_later: String,
    /// The release channel of this device's own app, where it updates itself (a hub on another machine: selfupdate.rs): "" follows the hub's own
    /// `update.channel` (the default, so the two move together), or stable, beta or nightly for this computer alone.
    pub app_channel: String,
    /// The sidebar's tab on show (Focus, Projects, Crew: screens/sidetabs.rs), so the window opens on the one the person left
    pub side_tab: String,
    /// The viewer in a window of its own (screens/detach.rs): whether it was out when the app last closed (it opens out again), and where that
    /// window was (x, y, width, height in logical px, and 1 when maximized; empty: never placed), kept across docking and restarts.
    pub viewer_detached: bool, pub viewer_window: Vec<f32>,
    /// Backplane's own editor interface around KiCad's canvas (screens/shell.rs) instead of the Classic window; the theme it was turned on
    /// over, given back when it is turned off ("": none kept)
    pub editor_shell: bool, pub shell_was: Vec<String>,
    /// what the person changed about a theme in the Theme panel, by the theme's id (theme.rs)
    pub tweaks: BTreeMap<String, crate::theme::Skin>,
    /// where that interface has its panels (screens/docking.rs, as it writes them; "": its own layout)
    pub dock: String,
}
impl Default for Local {
    fn default() -> Self { Local { tweaks: BTreeMap::new(), dock: String::new(), editor_shell: false, shell_was: Vec::new(), diff_mode: String::new(), mech_shelf: Default::default(), lang: "auto".into(), theme: "hub".into(), viewer_bg: "auto".into(), viewer_bg_rgb: VIEWER_BG_SWATCHES[0].1, solid_renderer: "auto".into(), text_pct: 100, font: FONTS[0].0.into(), sidebar_px: 264, viewer_px: 0, sidebar_open: true, editor: String::new(), notifications: true, default_view: "last".into(), favs: vec![], shortcuts: BTreeMap::new(), split_hide: String::new(), split_main: 0., split_side: 0., streamer: false, streamer_share: true, streamer_apps: false, kicad_update_later: String::new(), app_channel: String::new(), side_tab: String::new(), viewer_detached: false, viewer_window: Vec::new() } }
}

pub fn path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("BACKPLANE_GPUI_LOCAL").filter(|p| !p.is_empty()) { return Some(p.into()) }
    let base = crate::plat::config_base()?;
    Some(base.join("backplane-gpui/local-settings.json"))
}

fn step(v: u32, dir: i32, (lo, hi, by): (u32, u32, u32)) -> u32 { (if dir < 0 { v.saturating_sub(by) } else { v + by }).clamp(lo, hi) }
/// `v` at the nearest stop of a range (`lo` + a whole number of steps), within it.
pub fn snap(v: u32, (lo, hi, by): (u32, u32, u32)) -> u32 { (lo + (v.clamp(lo, hi) - lo + by / 2) / by * by).min(hi) }
fn cycle<'a>(list: &[(&'a str, &str)], now: &str) -> &'a str { let i = list.iter().position(|(k, _)| *k == now).map_or(0, |i| i + 1); list[i % list.len()].0 }

impl Local {
    /// Read from `path`; a missing or damaged file is the defaults, and values out of range are brought into range.
    pub fn read(path: &std::path::Path) -> Local {
        let mut l: Local = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        l.text_pct = l.text_pct.clamp(TEXT_PCT.0, TEXT_PCT.1); l.sidebar_px = l.sidebar_px.clamp(SIDEBAR_PX.0, SIDEBAR_PX.1);
        if l.viewer_px != 0 { l.viewer_px = l.viewer_px.clamp(VIEWER_PX.0, VIEWER_PX.1); }
        if !crate::i18n::CHOICES.iter().any(|(k, _)| *k == l.lang) { l.lang = "auto".into() }
        if !l.app_channel.is_empty() && !APP_CHANNELS.contains(&l.app_channel.as_str()) { l.app_channel = String::new() }
        if !crate::theme::known(&l.theme) { l.theme = "hub".into() }
        if !VIEWER_BGS.iter().any(|(k, _)| *k == l.viewer_bg) { l.viewer_bg = "auto".into() }
        l.viewer_bg_rgb &= 0xff_ffff;
        if !SOLID_RENDERERS.iter().any(|(k, _)| *k == l.solid_renderer) { l.solid_renderer = "auto".into() }
        if !VIEWS.iter().any(|(k, _)| *k == l.default_view) { l.default_view = "last".into() }
        if l.font.is_empty() { l.font = FONTS[0].0.into() }
        for r in [&mut l.split_main, &mut l.split_side] { if !(r.is_finite() && *r > 0. && *r < 1.) { *r = 0. } }
        if !(l.viewer_window.len() == 5 && l.viewer_window.iter().all(|v| v.is_finite()) && l.viewer_window[2] >= 200. && l.viewer_window[3] >= 150.) { l.viewer_window.clear(); }
        l.shortcuts.retain(|a, k| crate::keys::rebindable(a) && crate::keys::storable(a, k));
        l
    }
    /// What the app starts with; the language, 3D renderer, and desktop notifications toggle in force are set from it here, once.
    pub fn load() -> Local { let l = path().map(|p| Local::read(&p)).unwrap_or_default(); crate::i18n::set_choice(&l.lang); crate::viewers::solid::set_renderer_choice(&l.solid_renderer); crate::screens::desk::set_enabled(l.notifications); l }
    /// Written beside and renamed; a failure is said once on stderr and changes nothing else.
    pub fn save(&self) { if let Some(p) = path() { self.save_to(&p) } }
    pub fn save_to(&self, p: &std::path::Path) {
        let r = (|| -> std::io::Result<()> {
            if let Some(d) = p.parent() { std::fs::create_dir_all(d)?; }
            let tmp = p.with_extension(format!("tmp{}", std::process::id()));
            std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(std::io::Error::from)?)?; std::fs::rename(&tmp, p)
        })();
        if let Err(e) = r { eprintln!("local settings not saved: {e}") }
    }
    pub fn key(&self, action: &str) -> String { self.shortcuts.get(action).cloned().or_else(|| crate::keys::find(action).map(|x| x.key.to_string())).unwrap_or_default() }
    /// Apply a change by name (the dialog's buttons are `local:<name>` with a value). False for a name or value this layer does not know.
    pub fn set(&mut self, name: &str, value: &str) -> bool {
        match name {
            "lang" if crate::i18n::CHOICES.iter().any(|(k, _)| *k == value) => self.lang = value.into(),
            "theme" if crate::theme::known(value) => self.theme = value.into(),
            // "<what>=<value>" of the theme in force (theme.rs Skin::put; nothing after the "=": the theme's own again), or everything
            "tweak" => { let Some((k, v)) = value.split_once('=') else { return false }; let mut t = self.tweaks.get(&self.theme).cloned().unwrap_or_default(); if !t.put(k, v) { return false } self.tweak(t); }
            "theme-reset" => { self.tweaks.remove(&self.theme); }
            "viewer-bg" if VIEWER_BGS.iter().any(|(k, _)| *k == value) => self.viewer_bg = value.into(),
            "solid-renderer" if SOLID_RENDERERS.iter().any(|(k, _)| *k == value) => self.solid_renderer = value.into(),
            "viewer-bg-color" => { let Ok(c) = u32::from_str_radix(value.trim_start_matches('#'), 16) else { return false }; if value.trim_start_matches('#').len() != 6 { return false } self.viewer_bg_rgb = c; self.viewer_bg = "custom".into(); }
            "viewer-bg-shade" => { // a step lighter ("+") or darker ("-") of the custom colour
                let k = if value == "-" { 0.9 } else { 1.0 / 0.9 };
                let c = self.viewer_bg_rgb; self.viewer_bg_rgb = [16, 8, 0].iter().fold(0u32, |a, sh| a | ((((c >> sh) & 255) as f32 * k).round().clamp(0.0, 255.0) as u32) << sh); self.viewer_bg = "custom".into();
            }
            // "-"/"+" a step, or a percentage (the slider), snapped to a stop and kept in the range
            "text" => self.text_pct = match value { "-" | "+" => step(self.text_pct, if value == "-" { -1 } else { 1 }, TEXT_PCT), v => { let Ok(n) = v.parse::<u32>() else { return false }; snap(n, TEXT_PCT) } },
            "text-reset" => self.text_pct = 100,
            // (a theme that brings a typeface gives way to the one chosen here)
            "font" if FONTS.iter().any(|(k, _)| *k == value) => { self.font = value.into(); if crate::theme::brings_font(&self.theme) { let mut t = self.tweaks.get(&self.theme).cloned().unwrap_or_default(); t.put("font", value); self.tweak(t); } }
            // turned on it brings its own theme, once: the one the person had comes back with Classic, unless they chose another meanwhile
            "editor-shell" if matches!(value, "on" | "off") => {
                let on = value == "on";
                if on && !self.editor_shell { self.shell_was = vec![self.theme.clone()]; self.theme = "cockpit".into(); }
                if !on && self.editor_shell { if let Some(t) = self.shell_was.first() { if self.theme == "cockpit" { self.theme = t.clone(); } } self.shell_was.clear(); }
                self.editor_shell = on;
            }
            "sidebar-width" => self.sidebar_px = step(self.sidebar_px, if value == "-" { -1 } else { 1 }, SIDEBAR_PX),
            "sidebar-open" => self.sidebar_open = value == "on",
            "notifications" => self.notifications = value == "on",
            "streamer" => self.streamer = if value == "toggle" { !self.streamer } else { value == "on" },
            "streamer-share" => self.streamer_share = value == "on",
            "streamer-apps" => self.streamer_apps = value == "on",
            "editor" => self.editor = value.into(),
            "default-view" if VIEWS.iter().any(|(k, _)| *k == value) => self.default_view = value.into(),
            "app-channel" if value.is_empty() || APP_CHANNELS.contains(&value) => self.app_channel = value.into(),
            "shortcut" => { // "<action>\u{1f}<key>" (a key typed in Settings, or one of its old choices: `keys::storable`), or just "<action>" to take the next key in the list
                let (a, k) = value.split_once('\u{1f}').unwrap_or((value, ""));
                if !crate::keys::rebindable(a) { return false }
                let ch = crate::keys::choices(a); let key = if k.is_empty() { let now = self.key(a); ch[(ch.iter().position(|x| *x == now).map_or(0, |i| i + 1)) % ch.len()].clone() } else if crate::keys::storable(a, k) { k.to_string() } else { return false };
                self.shortcuts.insert(a.into(), key);
            }
            // one shortcut back to its default (its Reset in Settings), or all of them
            "shortcut-reset" if crate::keys::rebindable(value) => { self.shortcuts.remove(value); }
            "shortcuts-reset" => self.shortcuts.clear(),
            "fav" if !value.is_empty() && value.len() < 200 => { if let Some(i) = self.favs.iter().position(|f| f == value) { self.favs.remove(i); } else { self.favs.push(value.into()); self.favs.truncate(200); } }
            _ => return false,
        }
        true
    }
    /// The 3D viewers' background for the theme now (`light`: the resolved theme).
    pub fn viewer_backdrop(&self, light: bool) -> crate::viewers::raster::Backdrop { crate::viewers::raster::Backdrop::resolve(&self.viewer_bg, self.viewer_bg_rgb, light) }
    /// The 3D renderer choice for this device.
    pub fn renderer_mode(&self) -> crate::viewers::solid::RendererMode { crate::viewers::solid::RendererMode::parse(&self.solid_renderer) }
    pub fn font_label(&self) -> &str { FONTS.iter().find(|(k, _)| *k == self.font).map_or(FONTS[0].1, |(_, l)| l) }
    /// Whether the picture is light: this device's choice, else the hub's.
pub fn light(&self, hub_light: bool) -> bool { crate::theme::polarity(&self.theme).unwrap_or(hub_light) }
    fn tweak(&mut self, t: crate::theme::Skin) { if t == Default::default() { self.tweaks.remove(&self.theme); } else { self.tweaks.insert(self.theme.clone(), t); } }
    /// The theme chosen, with what was changed about it, is the one in force.
    pub fn dress(&self) { crate::theme::choose(&self.theme, self.tweaks.get(&self.theme)) }
    /// The typeface text is set in: the theme's, or the one chosen here.
    pub fn face(&self) -> gpui::SharedString { crate::theme::font().unwrap_or_else(|| self.font.clone().into()) }
}
pub fn next_font(now: &str) -> &'static str { cycle(&FONTS, now) }

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> crate::tmp::TempFile { crate::tmp::file(&format!("local-{n}"), "local.json") }
    #[test] fn defaults_are_a_working_client_and_a_damaged_file_is_the_defaults() {
        let p = tmp("dmg"); std::fs::write(&p, b"{ not json").unwrap(); assert_eq!(Local::read(&p), Local::default());
        assert_eq!(Local::read(&tmp("none")), Local::default());
    }
    #[test] fn the_language_is_a_choice_of_the_three_and_anything_else_is_automatic() {
        let mut l = Local::default(); assert_eq!(l.lang, "auto");
        assert!(l.set("lang", "ja") && l.lang == "ja"); assert!(l.set("lang", "es") && l.lang == "es"); assert!(l.set("lang", "en") && l.lang == "en"); assert!(!l.set("lang", "fr") && l.lang == "en", "a language the client has not is refused");
        let p = tmp("lang"); std::fs::write(&p, br#"{"lang":"klingon"}"#).unwrap(); assert_eq!(Local::read(&p).lang, "auto");
        std::fs::write(&p, br#"{"lang":"ja"}"#).unwrap(); assert_eq!(Local::read(&p).lang, "ja");
    }
    #[test]
    fn new_devices_use_the_bundled_font_and_existing_font_choices_survive() {
        let p = tmp("device-colors");
        let mut l = Local::default();
        assert_eq!(l.font, crate::art::MONO);
        assert!(l.set("font", "Noto Sans Mono CJK JP"));
        for (scheme, light) in [("night",false), ("warm",false), ("daylight",true), ("dark",false), ("light",true)] {
            assert!(l.set("theme", scheme));
            l.save_to(&p);
            let restored = Local::read(&p);
            assert_eq!(restored.font, "Noto Sans Mono CJK JP");
            assert_eq!(restored.theme, scheme);
            assert_eq!(restored.light(!light), light);
        }
    }
    #[test] fn a_change_survives_a_save_and_a_read_and_values_out_of_range_are_brought_in() {
        let p = tmp("rt");
        let mut l = Local::default(); assert!(l.set("theme", "light")); assert!(l.set("text", "+")); assert!(l.set("sidebar-width", "-")); assert!(l.set("notifications", "off")); assert!(l.set("shortcut", "sidebar\u{1f}alt-s")); l.save_to(&p);
        let back = Local::read(&p); assert_eq!(back, l); assert_eq!((back.text_pct, back.sidebar_px, back.key("sidebar")), (105, 240, "alt-s".to_string()));
        std::fs::write(&p, br#"{"text_pct":9999,"sidebar_px":1,"theme":"argon","shortcuts":{"send":"q","nope":"enter","close":"ctrl-b","models":"ctrl-shift-y","new":"secondary-q"}}"#).unwrap();
        let b = Local::read(&p); assert_eq!((b.text_pct, b.sidebar_px, b.theme.as_str()), (160, 180, "hub")); assert_eq!(b.key("send"), "enter", "a key that cannot be a shortcut is the default"); assert_eq!(b.key("close"), "ctrl-b", "an old stored choice still loads");
        assert_eq!(b.key("models"), "ctrl-shift-y", "a typed chord loads"); assert_eq!(b.key("new"), crate::keys::find("new").unwrap().key, "one not spelt as typed keys are is the default");
    }
    #[test] fn unknown_names_and_values_change_nothing() {
        let mut l = Local::default(); let before = l.clone();
        assert!(!l.set("theme", "argon") && !l.set("font", "Comic") && !l.set("shortcut", "send\u{1f}q") && !l.set("shortcut-reset", "projects") && !l.set("shortcut", "nope") && !l.set("nope", "x")); assert_eq!(l, before);
        assert!(l.set("app-channel", "nightly") && l.app_channel == "nightly");
        assert!(l.set("app-channel", "") && l.app_channel.is_empty());
        assert!(!l.set("app-channel", "canary") && l.app_channel.is_empty());
        let p_ch = tmp("appch");
        std::fs::write(&p_ch, br#"{"app_channel":"canary"}"#).unwrap(); assert_eq!(Local::read(&p_ch).app_channel, "");
        std::fs::write(&p_ch, br#"{"app_channel":"beta"}"#).unwrap(); assert_eq!(Local::read(&p_ch).app_channel, "beta");
    }
    #[test] fn the_viewer_background_follows_the_theme_or_the_choice() {
        let mut l = Local::default(); use crate::viewers::raster::Backdrop as B;
        assert_eq!((l.viewer_backdrop(true), l.viewer_backdrop(false)), (B::LIGHT, B::DARK), "auto follows the theme");
        assert!(l.set("viewer-bg", "light")); assert_eq!(l.viewer_backdrop(false), B::LIGHT); assert!(l.set("viewer-bg", "dark")); assert_eq!(l.viewer_backdrop(true), B::DARK);
        assert!(l.set("viewer-bg-color", "#c8a000")); assert_eq!(l.viewer_bg, "custom");
        let b = l.viewer_backdrop(false); assert_eq!((b.top, b.bottom), ([0xc8, 0xa0, 0x00], [176, 141, 0]));
        assert!(!l.set("viewer-bg-color", "zzzzzz") && !l.set("viewer-bg-color", "fff") && !l.set("viewer-bg", "neon"));
        l.viewer_bg_rgb = 0x808080; assert!(l.set("viewer-bg-shade", "+")); assert!(l.viewer_bg_rgb & 255 > 0x80); assert!(l.set("viewer-bg-shade", "-")); assert!(l.set("viewer-bg-shade", "-")); assert!(l.viewer_bg_rgb & 255 < 0x80);
        let p = tmp("vbg"); l.save_to(&p); assert_eq!(Local::read(&p), l); std::fs::write(&p, br#"{"viewer_bg":"neon","viewer_bg_rgb":4294967295}"#).unwrap(); let r = Local::read(&p); assert_eq!((r.viewer_bg.as_str(), r.viewer_bg_rgb), ("auto", 0xffffff)); let _ = std::fs::remove_file(&p);
    }
    #[test] fn the_3d_renderer_defaults_to_auto_and_rejects_unknown_values() {
        let mut l = Local::default();
        assert_eq!(l.solid_renderer, "auto");
        assert_eq!(l.renderer_mode(), crate::viewers::solid::RendererMode::Auto);
        assert!(l.set("solid-renderer", "dedicated") && l.renderer_mode() == crate::viewers::solid::RendererMode::Dedicated);
        assert!(l.set("solid-renderer", "integrated") && l.renderer_mode() == crate::viewers::solid::RendererMode::Integrated);
        assert!(l.set("solid-renderer", "cpu") && l.renderer_mode() == crate::viewers::solid::RendererMode::Cpu);
        assert!(!l.set("solid-renderer", "quantum") && l.solid_renderer == "cpu");
        let p = tmp("sren");
        std::fs::write(&p, br#"{"solid_renderer":"warp"}"#).unwrap(); assert_eq!(Local::read(&p).solid_renderer, "auto");
        std::fs::write(&p, br#"{"solid_renderer":"dedicated"}"#).unwrap(); assert_eq!(Local::read(&p).solid_renderer, "dedicated");
        let _ = std::fs::remove_file(&p);
    }
    #[test] fn steps_stop_at_the_ends_and_the_font_cycles() {
        let mut l = Local::default(); for _ in 0..20 { l.set("text", "+"); } assert_eq!(l.text_pct, 160); for _ in 0..20 { l.set("text", "-"); } assert_eq!(l.text_pct, 80);
        for (v, want) in [("100", 100), ("123", 125), ("122", 120), ("9999", 160), ("0", 80), ("157", 155), ("158", 160)] { assert!(l.set("text", v)); assert_eq!(l.text_pct, want, "{v}"); }
        assert!(!l.set("text", "big"), "not a number, no change"); assert_eq!(l.text_pct, 160);
        assert_eq!(next_font(FONTS[FONTS.len() - 1].0), FONTS[0].0);
        assert!(Local { theme: "light".into(), ..Default::default() }.light(false) && !Local { theme: "dark".into(), ..Default::default() }.light(true) && Local::default().light(true));
    }
    /// Local settings stay on the device: this module builds no hub command and imports none.
    #[test] fn this_module_never_talks_to_the_hub() {
        let src = include_str!("local.rs"); let code = src.split("#[cfg(test)]").next().unwrap();
        for word in ["Command", "tx.try_send", "hub::"] { assert!(!code.replace("NEVER sent to the hub (nothing in this file builds a `Command`;", "").contains(word), "{word}"); }
    }
}
