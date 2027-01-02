//! Viewer pages that are not the plot canvas: 3D / Mech (the hub's `solid` frames, on the GPU or else a CPU rasterizer, drawn as one image and
//! redrawn only on input) and the Browser tab (the hub's JPEG frames, polled only while the page exists). Each page is a gpui entity
//! (`Entity<SolidPage>`, `Entity<BrowserPage>`): screens::viewer hosts them with `.child(entity.clone())` next to `plot_page`.
pub mod ae_theme;
pub mod boards;
pub mod browser;
mod browser_shots;
mod browser_sight;
pub mod browser_tools;
pub mod browser_menu;
mod frame_menu;
pub mod chrome;
pub mod cef_focus;
#[cfg(feature = "cef")]
pub mod cef;
#[cfg(feature = "cef")]
pub mod cef_page;
#[cfg(feature = "cef")]
pub mod signin;
pub mod demo;
pub mod downloads;
pub mod layers;
#[cfg(target_os = "macos")]
mod layer_host;
#[cfg(target_os = "macos")]
pub mod kicad_link;
pub mod native_child;
pub mod studio;
pub mod kicad_lifecycle;
pub mod kicad_pane;
pub mod kicad_parts;
#[cfg(feature = "kicad-blood")]
pub mod kicad_blood_embed;
#[cfg(feature = "kicad-blood")]
mod kicad_blood_unsaved;
/// What ends with this process in the built-in KiCad editor, and saving it (closing.rs).
pub fn kicad_blood_unsaved(_cx: &mut gpui::App) -> Vec<std::path::PathBuf> { #[cfg(feature = "kicad-blood")] return kicad_blood_embed::unsaved(_cx); #[cfg(not(feature = "kicad-blood"))] vec![] }
pub fn kicad_blood_all_saved(_cx: &mut gpui::App) -> Result<(), String> { #[cfg(feature = "kicad-blood")] return kicad_blood_embed::save_all(_cx); #[cfg(not(feature = "kicad-blood"))] Ok(()) }
#[cfg(feature = "kicad-blood")]
pub mod kicad_blood_package;
pub mod solidcraft_pane;
pub mod system_page;
#[cfg(any(test, feature = "kicad-blood"))]
mod system_parts;
pub mod raster;
pub mod solid;
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub mod solid_gpu;
