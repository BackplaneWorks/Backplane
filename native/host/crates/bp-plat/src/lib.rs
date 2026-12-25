pub mod copy;
pub mod plat;
pub mod proc;
#[cfg(any(target_os = "macos", windows, test))]
pub mod realgit;
#[cfg(test)]
#[path = "plat/tests.rs"]
mod plat_tests;
