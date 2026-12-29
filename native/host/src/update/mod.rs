//! The hub's side of updating itself from GitHub Releases: what may be installed (`rel`), and finding, fetching and staging it for the guard (`run`). The guard owns the swap, the health check and the fallback.
use crate::plat::proc::alive; // for `part.rs`, which the guard compiles too
pub mod rel;
pub mod run;
pub mod svc;
mod fold;
pub mod fleet;
pub mod boathub;
pub mod log_level;
pub(crate) mod bundles;
pub(crate) mod tsci;
