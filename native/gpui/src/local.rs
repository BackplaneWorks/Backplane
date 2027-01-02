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
    pub theme: String,
    /// Accent colour override (`""` = the theme's own, or an id from `theme::ACCENTS`, or `#rrggbb`).
    pub accent: String,
    /// Customizable app icon style (`appicon::ICONS`: `"auto"` uses Studio icon in Studio mode and Classic otherwise).
    pub app_icon: String,
    pub viewer_bg: String, pub viewer_bg_rgb: u32, pub solid_renderer: String, /** who draws a board on the 3D page: "regular", or "sexyrendr" once the person chose it (viewers/studio.rs) */ pub board_3d: String, pub text_pct: u32, pub font: String, pub sidebar_px: u32, pub viewer_px: u32, pub sidebar_open: bool,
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
    /// Where the schematic's and the board's own windows were, by kind, in the same form.
    pub editor_windows: std::collections::BTreeMap<String, Vec<f32>>,
    /// Backplane's own editor interface around KiCad's canvas (screens/shell.rs) instead of the Classic window; the theme it was turned on
    /// over, given back when it is turned off ("": none kept)
    pub editor_shell: bool, pub shell_was: Vec<String>,
    /// Studio or Classic was chosen in Settings: without that the app opens in Studio (`first_studio`)
    pub shell_said: bool,
    /// Studio came by itself and the theme was never chosen: Workbench is put on once the hub has said that it is dark (`first_theme`); kept in the file, for an app closed before that
    pub theme_waits: bool,
    /// the splash screen when the app starts in Studio (screens/splash.rs)
    pub splash: bool,
    /// what the person changed about a theme in the Theme panel, by the theme's id (theme.rs)
    pub tweaks: BTreeMap<String, crate::theme::Skin>,
    /// where that interface has its panels (screens/docking.rs, as it writes them; "": its own layout)
    pub dock: String,
}
impl Default for Local {
    fn default() -> Self { Local { tweaks: BTreeMap::new(), dock: String::new(), editor_shell: false, shell_said: false, theme_waits: false, splash: true, shell_was: Vec::new(), diff_mode: String::new(), mech_shelf: Default::default(), lang: "auto".into(), theme: "hub".into(), accent: String::new(), app_icon: "auto".into(), viewer_bg: "auto".into(), viewer_bg_rgb: VIEWER_BG_SWATCHES[0].1, solid_renderer: "auto".into(), board_3d: "regular".into(), text_pct: 100, font: FONTS[0].0.into(), sidebar_px: 264, viewer_px: 0, sidebar_open: true, editor: String::new(), notifications: true, default_view: "last".into(), favs: vec![], shortcuts: BTreeMap::new(), split_hide: String::new(), split_main: 0., split_side: 0., streamer: false, streamer_share: true, streamer_apps: false, kicad_update_later: String::new(), app_channel: String::new(), side_tab: String::new(), viewer_detached: false, viewer_window: Vec::new(), editor_windows: Default::default() } }
}

pub fn path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("BACKPLANE_GPUI_LOCAL").filter(|p| !p.is_empty()) { return Some(p.into()) }
    let base = crate::plat::config_base()?;
    Some(base.join("backplane-gpui/local-settings.json"))
}

fn step(v: u32, dir: i32, (lo, hi, by): (u32, u32, u32)) -> u32 { (if dir < 0 { v.saturating_sub(by) } else { v + by }).clamp(lo, hi) }
/// `v` at the nearest stop of a range (`lo` + a whole number of steps), within it.
pub fn snap(v: u32, (lo, hi, by): (u32, u32, u32)) -> u32 { (lo + (v.clamp(lo, hi) - lo + by / 2) / by * by).min(hi) }

type Fields = serde_json::Map<String, serde_json::Value>;
fn fields(l: &Local) -> Fields { serde_json::to_value(l).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default() }
/// The settings as this window last had them in step with each file: what differs from them now, it changed.
fn known() -> std::sync::MutexGuard<'static, BTreeMap<PathBuf, Fields>> {
    static KNOWN: std::sync::Mutex<BTreeMap<PathBuf, Fields>> = std::sync::Mutex::new(BTreeMap::new());
    KNOWN.lock().unwrap_or_else(|e| e.into_inner())
}
/// The file's fields as they are; one that is no `Local` is as damaged here as it is for `read`.
#[derive(Default)]
struct File(Fields);
impl<'de> Deserialize<'de> for File {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let f = Fields::deserialize(d)?; Local::deserialize(serde_json::Value::Object(f.clone())).map_err(serde::de::Error::custom)?; Ok(File(f))
    }
}

impl Local {
    /// Read from `path`; a missing or damaged file is the defaults, and values out of range are brought into range.
    pub fn read(path: &std::path::Path) -> Local {
        let mut l: Local = crate::keepfile::read(path, u64::MAX);
        l.text_pct = l.text_pct.clamp(TEXT_PCT.0, TEXT_PCT.1); l.sidebar_px = l.sidebar_px.clamp(SIDEBAR_PX.0, SIDEBAR_PX.1);
        if l.viewer_px != 0 { l.viewer_px = l.viewer_px.clamp(VIEWER_PX.0, VIEWER_PX.1); }
        if !crate::i18n::CHOICES.iter().any(|(k, _)| *k == l.lang) { l.lang = "auto".into() }
        if !l.app_channel.is_empty() && !APP_CHANNELS.contains(&l.app_channel.as_str()) { l.app_channel = String::new() }
        if let Some(to) = crate::theme::migrate_id(&l.theme) {
            if let Some(t) = l.tweaks.remove(&l.theme) { l.tweaks.entry(to.into()).or_insert(t); }
            l.theme = to.into();
        }
        if !crate::theme::known(&l.theme) { l.theme = "hub".into() }
        if !crate::theme::known_accent(&l.accent) { l.accent.clear() }
        if l.app_icon == "solder" { l.app_icon = "enig-green".into() }
        if !crate::appicon::known(&l.app_icon) { l.app_icon = "auto".into() }
        if !VIEWER_BGS.iter().any(|(k, _)| *k == l.viewer_bg) { l.viewer_bg = "auto".into() }
        l.viewer_bg_rgb &= 0xff_ffff;
        if !SOLID_RENDERERS.iter().any(|(k, _)| *k == l.solid_renderer) { l.solid_renderer = "auto".into() }
        if l.board_3d != "sexyrendr" { l.board_3d = "regular".into() }
        if !VIEWS.iter().any(|(k, _)| *k == l.default_view) { l.default_view = "last".into() }
        if l.font.is_empty() { l.font = FONTS[0].0.into() }
        for r in [&mut l.split_main, &mut l.split_side] { if !(r.is_finite() && *r > 0. && *r < 1.) { *r = 0. } }
        if !(l.viewer_window.len() == 5 && l.viewer_window.iter().all(|v| v.is_finite()) && l.viewer_window[2] >= 200. && l.viewer_window[3] >= 150.) { l.viewer_window.clear(); }
        l.shortcuts.retain(|a, k| crate::keys::rebindable(a) && crate::keys::storable(a, k));
        l
    }
    /// Studio for who never said which interface they want. A theme they chose stays; the plain one gives way in `first_theme`.
    fn first_studio(mut self) -> Local {
        if self.shell_said || self.editor_shell { return self }
        self.editor_shell = true; self.shell_was = vec![self.theme.clone()]; self.theme_waits = self.theme == "hub" && !self.tweaks.contains_key("hub"); self
    }
    /// The hub's own light or dark is known: Workbench, which is dark, for the plain theme on a dark hub; who has the hub light keeps it light. True when it changed.
    pub fn first_theme(&mut self, hub_light: bool) -> bool {
        if !std::mem::take(&mut self.theme_waits) || hub_light || self.theme != "hub" { return false }
        self.theme = "cockpit".into(); true
    }
    /// A fresh install's settings, which Settings compares this device's with.
    pub fn fresh() -> Local { let mut l = Local::default().first_studio(); l.first_theme(false); l }
    /// What the app starts with; the language, 3D renderer, and desktop notifications toggle in force are set from it here, once.
    pub fn load() -> Local { let l = path().map(|p| { let l = Local::read(&p); known().entry(p).or_insert_with(|| fields(&l)); l }).unwrap_or_default().first_studio(); crate::i18n::set_choice(&l.lang); crate::viewers::solid::set_renderer_choice(&l.solid_renderer); crate::screens::desk::set_enabled(l.notifications); l }
    /// Written soon, off the window's thread (screens/small_files.rs); a failure is said once on stderr and changes nothing else.
    pub fn save(&self) { if let Some(p) = path() { self.save_soon(p); } }
    fn save_soon(&self, p: PathBuf) { let l = self.clone(); crate::screens::small_files::soon(&p.clone(), move || l.save_to(&p)); }
    /// In the file when it returns true: for what reads it there next.
    pub fn try_save(&self) -> bool { path().is_some_and(|p| self.save_now(p)) }
    fn save_now(&self, p: PathBuf) -> bool { let l = self.clone(); crate::screens::small_files::now(&p.clone(), move || l.save_to(&p)) }
    /// Written beside and renamed: the fields this window changed, on what the file has now, so when two windows are open neither puts the other's back.
    pub fn save_to(&self, p: &std::path::Path) -> bool {
        #[cfg(test)] crate::screens::small_files::count();
        let r = (|| -> std::io::Result<()> {
            if let Some(d) = p.parent() { std::fs::create_dir_all(d)?; }
            let _lock = crate::keepfile::locked(p);
            let (mine, File(mut all)) = (fields(self), crate::keepfile::read(p, u64::MAX));
            if !crate::keepfile::may_write(p) { return Err(std::io::ErrorKind::PermissionDenied.into()) }
            let mut known = known(); let had = known.get(p).filter(|_| !all.is_empty());
            for (k, v) in &mine { if had.is_none_or(|h| h.get(k) != Some(v)) { all.insert(k.clone(), v.clone()); } }
            let tmp = crate::keepfile::temp(p);
            std::fs::write(&tmp, serde_json::to_vec_pretty(&all).map_err(std::io::Error::from)?)?; std::fs::rename(&tmp, p)?;
            known.insert(p.into(), mine); Ok(())
        })();
        if let Err(e) = r { eprintln!("local settings not saved: {e}"); return false; }
        true
    }
    pub fn key(&self, action: &str) -> String { self.shortcuts.get(action).cloned().or_else(|| crate::keys::find(action).map(|x| x.key.to_string())).unwrap_or_default() }
    /// Apply a change by name (the dialog's buttons are `local:<name>` with a value). False for a name or value this layer does not know.
    pub fn set(&mut self, name: &str, value: &str) -> bool {
        match name {
            "lang" if crate::i18n::CHOICES.iter().any(|(k, _)| *k == value) => self.lang = value.into(),
            "theme" if crate::theme::known(value) => { self.theme = value.into(); self.theme_waits = false; }
            "accent" if crate::theme::known_accent(value) => {
                self.accent = value.into();
                // Clear any per-theme accent tweak so the chosen accent takes effect immediately.
                if let Some(t) = self.tweaks.get_mut(&self.theme) {
                    t.colors.remove("accent");
                    t.colors.remove("on-accent");
                    if *t == Default::default() { self.tweaks.remove(&self.theme); }
                }
            }
            "app-icon" if crate::appicon::known(value) => self.app_icon = value.into(),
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
                self.editor_shell = on; self.shell_said = true; self.theme_waits = false;
            }
            "sidebar-width" => self.sidebar_px = step(self.sidebar_px, if value == "-" { -1 } else { 1 }, SIDEBAR_PX),
            "sidebar-open" => self.sidebar_open = value == "on",
            "splash" if matches!(value, "on" | "off") => self.splash = value == "on",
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
    /// Whether the picture is light: this device's choice, else the hub's.
pub fn light(&self, hub_light: bool) -> bool { crate::theme::polarity(&self.theme).unwrap_or(hub_light) }
    fn tweak(&mut self, t: crate::theme::Skin) { if t == Default::default() { self.tweaks.remove(&self.theme); } else { self.tweaks.insert(self.theme.clone(), t); } }
    /// The accents to choose from, and which one is in force: the theme's own first (""), then the presets. None is lit for a colour of the person's own.
    pub fn accents(&self) -> Vec<(&'static str, &'static str, bool)> {
        let mine = self.tweaks.get(&self.theme).and_then(|t| t.colors.get("accent")); // set in the Theme panel: over the choice here
        let on = |id: &str| mine.map_or(self.accent == id, |m| crate::theme::accent_rgb(id).is_some_and(|c| crate::theme::accent_rgb(m) == Some(c)));
        /* i18n-ok: drawn through trs */ std::iter::once(("", "Theme")).chain(crate::theme::ACCENTS.iter().map(|a| (a.0, a.1))).map(|(id, name)| (id, name, on(id))).collect()
    }
    /// The theme chosen, with the device accent and what was changed about it, is the one in force.
    pub fn dress(&self) { crate::theme::choose_with_accent(&self.theme, &self.accent, self.tweaks.get(&self.theme)) }
    /// Updates the host OS app icon (Dock icon on macOS) to match `app_icon`, `editor_shell`, and the resolved accent.
    pub fn apply_icon(&self) { crate::appicon::apply(self) }
    /// The typeface text is set in: the theme's, or the one chosen here.
    pub fn face(&self) -> gpui::SharedString { crate::theme::font().unwrap_or_else(|| self.font.clone().into()) }
}

/// Only for effects that need the file first and leave Local unchanged.
/// Keep the old second attempt if the early write failed.
pub fn save_before_effect<T>(state: &mut T, mut save: impl FnMut(&T) -> bool, effect: impl FnOnce(&mut T)) {
    let saved = save(state);
    effect(state);
    if !saved { save(state); }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tmp(n: &str) -> crate::tmp::TempFile { crate::tmp::file(&format!("local-{n}"), "local.json") }
    #[test]
    fn studio_comes_by_itself_only_to_who_never_chose() {
        let start = |json: &str| serde_json::from_str::<Local>(json).unwrap().first_studio();
        // never chose anything: Studio, in Workbench on a dark hub and as light as before on a light one
        let mut a = start("{}"); assert!(a.editor_shell && !a.first_theme(true)); assert_eq!(a.theme, "hub"); assert!(!a.first_theme(false), "asked once");
        let mut a = start("{}"); assert!(a.first_theme(false)); assert_eq!(a.theme, "cockpit");
        // back to Classic gives the theme back, and it stays Classic at the next start
        assert!(a.set("editor-shell", "off")); assert_eq!((a.editor_shell, a.theme.as_str()), (false, "hub"));
        let again = start(&serde_json::to_string(&a).unwrap()); assert!(!again.editor_shell); assert_eq!(again.theme, "hub");
        // a theme that was chosen stays, and so does one chosen before the hub was heard from
        let mut w = start(r#"{"theme":"warm"}"#); assert!(w.editor_shell && !w.first_theme(false)); assert_eq!(w.theme, "warm");
        let mut h = start("{}"); assert!(h.set("theme", "hub")); assert!(!h.first_theme(false)); assert_eq!(h.theme, "hub");
        // closed before the hub was heard from: still asked at the next start, and only once
        let mut again = start(&serde_json::to_string(&start("{}")).unwrap()); assert!(again.editor_shell && again.theme_waits && again.first_theme(false)); assert_eq!(again.theme, "cockpit");
        let mut done = start(&serde_json::to_string(&again).unwrap()); assert!(!done.theme_waits && !done.first_theme(false)); assert_eq!(done.theme, "cockpit");
        // Studio that was on already is left as it is
        let s = start(r#"{"editor_shell":true,"theme":"night","shell_was":["dark"]}"#); assert_eq!((s.theme.as_str(), s.shell_was, s.theme_waits), ("night", vec!["dark".to_string()], false));
        let f = Local::fresh(); assert!(f.editor_shell); assert_eq!(f.theme, "cockpit");
    }
    #[test]
    fn save_before_effect_counts_and_retries_a_failed_write() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("local.json");
        let staging = file.with_extension(format!("tmp{}", std::process::id()));
        let mut settings = Local::default();
        for fail in [false, true] {
            settings.streamer = !settings.streamer;
            if fail { std::fs::create_dir(&staging).unwrap(); }
            let mut attempts = 0;
            save_before_effect(&mut settings, |local| {
                attempts += 1;
                local.save_to(&file)
            }, |local| {
                assert_eq!(Local::read(&file).streamer, local.streamer ^ fail);
                if fail { std::fs::remove_dir(&staging).unwrap(); }
            });
            assert_eq!(attempts, if fail { 2 } else { 1 });
            assert_eq!(Local::read(&file), settings);
        }
    }
    #[test] fn a_board_is_drawn_by_the_regular_3d_view_until_the_person_chooses() {
        let dir = tempfile::tempdir().unwrap(); let file = dir.path().join("local.json");
        assert_eq!(Local::default().board_3d, "regular"); assert_eq!(Local::read(&file).board_3d, "regular");
        let l = Local { board_3d: "sexyrendr".into(), ..Default::default() }; assert!(l.save_to(&file)); assert_eq!(Local::read(&file).board_3d, "sexyrendr");
        std::fs::write(&file, r#"{"board_3d":"other"}"#).unwrap(); assert_eq!(Local::read(&file).board_3d, "regular");
    }
    #[test] fn the_window_writes_no_file_itself_and_the_last_change_is_kept() {
        use crate::screens::small_files::{flush, HERE};
        let p = tmp("soon"); let mut l = Local::default();
        for px in [200, 300, 400] { l.sidebar_px = px; l.save_soon(p.to_path_buf()); }
        flush(); assert_eq!(Local::read(&p).sidebar_px, 400);
        l.streamer = true; assert!(l.save_now(p.to_path_buf())); assert!(Local::read(&p).streamer, "there at once");
        assert_eq!(HERE.with(|n| n.get()), 0);
    }
    #[test] fn defaults_are_a_working_client_and_a_damaged_file_is_the_defaults() {
        let p = tmp("dmg"); std::fs::write(&p, b"{ not json").unwrap(); assert_eq!(Local::read(&p), Local::default());
        assert_eq!(Local::read(&tmp("none")), Local::default());
    }
    #[test] fn two_windows_keep_each_others_settings_and_a_damaged_file_is_kept() {
        let d = crate::tmp::dir("local-two"); let p = d.join("local.json");
        let mut a = Local::default(); a.sidebar_px = 300; assert!(a.save_to(&p));
        // the other window (another process, so not in `known`) changes the theme and a shortcut; this one still has the old ones
        let mut b = Local::read(&p); b.theme = "light".into(); b.shortcuts.insert("sidebar".into(), "alt-s".into()); std::fs::write(&p, serde_json::to_vec(&b).unwrap()).unwrap();
        a.sidebar_px = 324; assert!(a.save_to(&p));
        let now = Local::read(&p); assert_eq!((now.sidebar_px, now.theme.as_str(), now.key("sidebar").as_str()), (324, "light", "alt-s"));
        a.theme = "dark".into(); assert!(a.save_to(&p)); assert_eq!(Local::read(&p).theme, "dark", "changed here, it is this window's");
        for bad in ["{ not json", r#"{"text_pct":"big"}"#] {
            std::fs::write(&p, bad).unwrap(); assert_eq!(Local::read(&p), Local::default());
            assert!(a.save_to(&p)); assert_eq!(Local::read(&p), a, "all of it"); assert_eq!(std::fs::read_to_string(crate::keepfile::kept_as(&p)).unwrap(), bad);
        }
    }
    #[test] fn a_change_survives_a_save_and_a_read_and_values_out_of_range_are_brought_in() {
        let p = tmp("rt");
        let mut l = Local::default(); assert!(l.set("theme", "light")); assert!(l.set("text", "+")); assert!(l.set("sidebar-width", "-")); assert!(l.set("notifications", "off")); assert!(l.set("shortcut", "sidebar\u{1f}alt-s")); l.save_to(&p);
        let back = Local::read(&p); assert_eq!(back, l); assert_eq!((back.text_pct, back.sidebar_px, back.key("sidebar")), (105, 240, "alt-s".to_string()));
        std::fs::write(&p, br#"{"text_pct":9999,"sidebar_px":1,"theme":"argon","shortcuts":{"send":"q","nope":"enter","close":"ctrl-b","models":"ctrl-shift-y","new":"secondary-q"}}"#).unwrap();
        let b = Local::read(&p); assert_eq!((b.text_pct, b.sidebar_px, b.theme.as_str()), (160, 180, "hub")); assert_eq!(b.key("send"), "enter", "a key that cannot be a shortcut is the default"); assert_eq!(b.key("close"), "ctrl-b", "an old stored choice still loads");
        assert_eq!(b.key("models"), "ctrl-shift-y", "a typed chord loads"); assert_eq!(b.key("new"), crate::keys::find("new").unwrap().key, "one not spelt as typed keys are is the default");
        // Retired theme variants migrate cleanly to Workbench (cockpit) or Light, and accent + app-icon round-trip.
        std::fs::write(&p, br#"{"theme":"matte","accent":"blue","app_icon":"solder"}"#).unwrap();
        let m = Local::read(&p);
        assert_eq!((m.theme.as_str(), m.accent.as_str(), m.app_icon.as_str()), ("cockpit", "blue", "enig-green"));
        let mut a = m;
        let lit = |l: &Local| l.accents().into_iter().filter(|x| x.2).map(|x| x.0).collect::<Vec<_>>();
        assert!(a.set("theme", "light") && a.set("accent", "orange")); assert_eq!((a.accent.as_str(), lit(&a)), ("orange", vec!["orange"]), "orange is orange in a theme whose own is blue");
        assert!(a.set("accent", "")); assert_eq!(lit(&a), [""], "the theme's own again");
        assert!(a.set("tweak", "color:accent=#148aff")); assert_eq!(lit(&a), ["blue"]); assert!(a.set("tweak", "color:accent=#123456")); assert!(lit(&a).is_empty());
        assert!(a.set("app-icon", "enig-black") && a.app_icon == "enig-black");
        assert!(!a.set("app-icon", "unknown"));
    }
}
