//! How a path is spelled in a message: `file://` addresses decoded, and only paths of this machine (no network share, no device name). Pure.

/// A `file://` address's path (what follows `file://`): `%XX` decoded, `localhost` taken off; on Windows `/C:/x` (from `file:///C:/x`) is `C:/x`.
pub(crate) fn url_path(r: &str) -> String { url_path_on(r, cfg!(windows)) }
pub(crate) fn url_path_on(r: &str, windows: bool) -> String {
    // Only local file URLs. A server authority must never become a relative
    // path under the current project, or cause a Windows network lookup.
    let raw = if r.get(..10).is_some_and(|h| h.eq_ignore_ascii_case("localhost/")) { &r[9..] } else { r };
    let p = crate::md::refs::unpct(raw);
    if !local_spelling_on(&p, windows) || !(p.starts_with('/') || p.starts_with("~/") || drive_path(&p)) {
        return String::new()
    }
    if windows && p.strip_prefix('/').is_some_and(drive_path) { p[1..].to_string() } else { p }
}

pub(crate) fn drive_path(p: &str) -> bool {
    matches!(p.as_bytes(), [a, b':', b'/' | b'\\', ..] if a.is_ascii_alphabetic())
}

/// Paths in chat are local to the owning hub. Don't probe network shares or
/// Windows device namespaces, including separator mixes after URL decoding.
pub(crate) fn local_spelling(p: &str) -> bool { local_spelling_on(p, cfg!(windows)) }
pub(crate) fn local_spelling_on(p: &str, windows: bool) -> bool {
    !p.chars().any(char::is_control)
        && !matches!(p.as_bytes(), [b'/' | b'\\', b'/' | b'\\', ..])
        && !p.starts_with('\\')
        && (windows || !(drive_path(p) || p.strip_prefix('/').is_some_and(drive_path)))
}
