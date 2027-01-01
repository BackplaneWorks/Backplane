#[macro_use] #[path = "../../../../logline.rs"] mod logline;
pub mod ask;
pub mod copy;
pub mod pause;
pub mod plat;
pub mod proc;
pub mod sexcrandr;
#[cfg(any(target_os = "macos", windows, test))]
pub mod realgit;
#[cfg(test)]
#[path = "plat/tests.rs"]
mod plat_tests;
