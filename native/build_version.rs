//! The release baseline used for version comparisons. Dev cuts carry their exact
//! commit separately. Plain Cargo builds and release.yml use the package version.
pub const VERSION: &str = match option_env!("BACKPLANE_DEV_VERSION") {
    Some(v) if !v.is_empty() => v,
    _ => env!("CARGO_PKG_VERSION"),
};
