#[cfg(target_os = "macos")]
mod apple_compat;
mod blade_atlas;
mod blade_context;
mod blade_renderer;
#[cfg(target_os = "linux")]
mod kept_vertices;

#[cfg(target_os = "macos")]
pub(crate) use apple_compat::*;
pub(crate) use blade_atlas::*;
pub(crate) use blade_context::*;
#[cfg(target_os = "linux")]
pub use blade_context::{init_gpu_with_vk_driver_fallback, on_gpu_init_failure, set_vk_driver_files_auto_narrowed};
pub(crate) use blade_renderer::*;
