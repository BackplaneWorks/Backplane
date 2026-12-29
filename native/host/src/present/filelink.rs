//! A file clicked in a message or a note (`link-file`, and a `backplane://file/...` link): it opens INSIDE Backplane, never in the system's app.
//! The project that holds the file is found (the longest project folder it lies in); its thread is opened (the one on show when it is that
//! project's, else the project's newest), and the viewer tab that draws the file loads it: a board on Board, a schematic on Schematic, a
//! KiCad project on its board (else its schematic), a STEP, STP or GLB on Mech, a picture, PDF or note on Files; Gerbers on the project's Board.
//! A design file in no project (or a project with no thread yet) is drawn in the thread on show, scoped to that file (`allow`: the watch
//! takes that one file). Any other file outside every project goes to the system as before (`Os`). Pure but for `allow`.
use crate::state::State;
use serde_json::{json, Value};
use std::sync::Mutex;

/// What a file link does.
#[derive(Debug, PartialEq)]
pub enum Plan {
    /// open `thread` (its project unfolded) and run the viewer action `action` `value` there (`fm-open <rel>`, `view mech\t<path>`, `view board`)
    Open { thread: String, open: Vec<(String, bool)>, action: &'static str, value: String },
    /// a design file in no project: drawn in `thread` (the one on show) from its own path
    Scoped { thread: String, kind: &'static str, path: String },
    /// not a design file and in no project: the system opens it (the old way)
    Os(String),
    Note(&'static str),
}

pub use crate::md::links::design_kind;

/// The path a link names, absolute: `file://` and `%XX` taken off, a `:12`/`#L12` dropped, `~/` this home, a relative path from `base` (the
/// thread's folder). None when it is no path or a relative one has no base.
/// A `file://` address's path (what follows `file://`): `%XX` decoded, `localhost` taken off; on Windows `/C:/x` (from `file:///C:/x`) is `C:/x`.
pub fn url_path(r: &str) -> String { url_path_on(r, cfg!(windows)) }
fn url_path_on(r: &str, windows: bool) -> String {
    // Only local file URLs. A server authority must never become a relative
    // path under the current project, or cause a Windows network lookup.
    let raw = if r.get(..10).is_some_and(|h| h.eq_ignore_ascii_case("localhost/")) { &r[9..] } else { r };
    let p = crate::md::refs::unpct(raw);
    if !local_spelling_on(&p, windows) || !(p.starts_with('/') || p.starts_with("~/") || drive_path(&p)) {
        return String::new()
    }
    if windows && p.strip_prefix('/').is_some_and(drive_path) { p[1..].to_string() } else { p }
}

fn drive_path(p: &str) -> bool {
    matches!(p.as_bytes(), [a, b':', b'/' | b'\\', ..] if a.is_ascii_alphabetic())
}

/// Paths in chat are local to the owning hub. Don't probe network shares or
/// Windows device namespaces, including separator mixes after URL decoding.
pub(crate) fn local_spelling(p: &str) -> bool { local_spelling_on(p, cfg!(windows)) }
fn local_spelling_on(p: &str, windows: bool) -> bool {
    !p.chars().any(char::is_control)
        && !matches!(p.as_bytes(), [b'/' | b'\\', b'/' | b'\\', ..])
        && !p.starts_with('\\')
        && (windows || !(drive_path(p) || p.strip_prefix('/').is_some_and(drive_path)))
}
/// On Windows "\\" read as "/" (a path compared or split by "/"; one byte for one, so lengths and offsets stay); elsewhere unchanged.
fn fwd(s: &str) -> std::borrow::Cow<'_, str> { if cfg!(windows) && s.contains('\\') { s.replace('\\', "/").into() } else { s.into() } }
pub fn absolute(href: &str, base: &str, home: &str) -> Option<String> {
    let h = href.trim();
    let h = if h.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("file://")) {
        let rest = &h[7..];
        let (before_frag, frag) = match rest.split_once('#') {
            Some((a, f)) if f.starts_with('L') && f[1..].chars().next().is_some_and(|c| c.is_ascii_digit()) => (a, Some(f)),
            Some((a, _)) => (a, None),
            None => (rest, None),
        };
        let before_query = before_frag.split('?').next().unwrap_or(before_frag);
        let decoded = url_path(before_query);
        if decoded.is_empty() { return None }
        match frag { Some(f) => format!("{decoded}#{f}"), None => decoded }
    } else { h.to_string() };
    // Windows: "C:\\x\\y" and "C:/x/y" are one path, kept with "/" and its drive first ("C:/x/y", not "/C:/x/y")
    let (h, base, home) = (fwd(&h).into_owned(), fwd(base), fwd(home)); let (base, home) = (base.as_ref(), home.as_ref());
    if h.is_empty() || !local_spelling(&h) || h.contains("://") { return None }
    let (p, _) = crate::data::link::split_line(&h);
    if p.is_empty() || (cfg!(windows) && (p[if drive_path(p) { 2 } else { 0 }..].contains(':') || crate::files::fm::check_win_path(p).is_err())) { return None }
    let p = p.to_string();
    let abs = if let Some(r) = p.strip_prefix("~/") { if home.is_empty() { return None } format!("{}/{r}", home.trim_end_matches('/')) }
        else if crate::plat::fs::is_abs(&p) { p }
        else { if base.is_empty() { return None } format!("{}/{}", base.trim_end_matches('/'), p.trim_start_matches("./")) };
    let is_unc = cfg!(windows) && abs.starts_with("//");
    // `..` is resolved by words, never followed out by a link
    let mut parts: Vec<&str> = vec![];
    for x in abs.split('/') { match x { "" | "." => {}, ".." => { parts.pop(); }, x => parts.push(x) } }
    let drive = cfg!(windows) && parts.first().is_some_and(|d| d.len() == 2 && d.ends_with(':'));
    Some(if is_unc { format!("//{}", parts.join("/")) } else if drive { parts.join("/") } else { format!("/{}", parts.join("/")) })
}

/// Whether `path` lies below the folder `root` (on Windows in either spelling of the separator).
pub fn under(path: &str, root: &str) -> bool { let (path, root) = (fwd(path), fwd(root)); let r = root.trim_end_matches('/'); !r.is_empty() && path.len() > r.len() && path.starts_with(r) && path.as_bytes()[r.len()] == b'/' }
/// The project the path lies in (the deepest folder wins: a project inside another's folder is its own), with the path from its root.
pub fn owner<'a>(st: &'a State, path: &str) -> Option<(&'a str, String)> {
    if let Some((id, p)) = st.projects.iter().filter(|(id, p)| !p.removed && !id.contains('~') && under(path, &p.root)).max_by_key(|(_, p)| fwd(&p.root).trim_end_matches('/').len()) {
        return Some((id.as_str(), path[fwd(&p.root).trim_end_matches('/').len() + 1..].to_string()));
    }
    let real_path = std::fs::canonicalize(path).ok()?;
    st.projects.iter()
        .filter(|(id, p)| !p.removed && !id.contains('~') && !p.root.is_empty())
        .filter_map(|(id, p)| {
            let rr = std::fs::canonicalize(&p.root).ok()?;
            let rel = real_path.strip_prefix(&rr).ok()?;
            let rel_s = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
            if rel_s.is_empty() { None } else { Some((rr.components().count(), id.as_str(), rel_s)) }
        })
        .max_by_key(|(depth, _, _)| *depth)
        .map(|(_, id, rel)| (id, rel))
}
/// The folder a thread's files are from (its worktree's design root, else its project's).
/// Empty for bot threads, mailroom runs, unbound chats/scratch threads, and threads without a live project folder.
pub fn root_of(st: &State, sel: &str) -> String {
    if st.bot_threads_has(sel) || st.runs.contains_key(sel) { return String::new() }
    let Some(t) = st.threads.get(sel) else { return String::new() };
    if t.deleted || t.project.is_empty() || t.project == crate::sidebar::CHATS || t.project == crate::sidebar::SCRATCH {
        return String::new();
    }
    let Some(p) = st.projects.get(&t.project).filter(|p| !p.removed && !p.root.is_empty()) else {
        return String::new();
    };
    if !t.worktree.is_empty() { return crate::files::kicad::canonical::design_root(&t.worktree) }
    p.root.clone()
}
/// The thread a file of project `pid` opens in: the one on show when it is that project's, else the project's newest (pinned first).
pub fn thread_for(st: &State, pid: &str, sel: &str) -> Option<String> {
    if st.threads.get(sel).map_or(false, |t| t.project == pid && !t.deleted) { return Some(sel.to_string()) }
    st.threads.iter().filter(|(_, t)| t.project == pid && !t.archived && !t.deleted).max_by_key(|(i, t)| (t.pinned, t.activity, i.to_string())).map(|(i, _)| i.clone())
}

/// What a click on `href` opens, with `sel` the thread on show (its raw id). `exists` says whether a path is a file (the tests' world).
pub fn plan(st: &State, sel: &str, href: &str, home: &str, exists: &dyn Fn(&str) -> bool) -> Plan {
    let sel = if sel.contains('~') { "" } else { sel };
    let base = root_of(st, sel);
    let Some(path) = absolute(href, &base, home) else { return Plan::Note("That link does not open here.") };
    let name = path.rsplit('/').next().unwrap_or("");
    let kind = design_kind(name);
    let preview = crate::files::fm::preview(name);
    if let Some((pid, rel)) = owner(st, &path) {
        let open = vec![(format!("project-closed:{pid}"), false)];
        if let Some(thread) = thread_for(st, pid, sel) {
            let go = |action: &'static str, value: String| Plan::Open { thread: thread.clone(), open: open.clone(), action, value };
            return match kind {
                "board" | "schematic" => go("fm-open", rel),
                "model" => go("view", format!("mech\t{path}")),
                // a KiCad project: its board, else its schematic, else its folder
                "project" => { let stem = rel.strip_suffix(".kicad_pro").or_else(|| rel.strip_suffix(".KICAD_PRO")).unwrap_or(&rel).to_string();
                    // A symlink can make the canonical relative path longer than the link itself.
                    let Some(project) = st.projects.get(pid) else { return Plan::Os(path) };
                    let root = fwd(&project.root);
                    let root = root.trim_end_matches('/');
                    if exists(&format!("{root}/{stem}.kicad_pcb")) { go("fm-open", format!("{stem}.kicad_pcb")) }
                    else if exists(&format!("{root}/{stem}.kicad_sch")) { go("fm-open", format!("{stem}.kicad_sch")) }
                    else { go("fm-cd", crate::files::fm::parent(&rel)) } }
                // a Gerber or drill file: drawn itself on the Board page (kicad/gerber), as the Files tab opens it
                "gerber" => go("fm-open", rel),
                _ if !preview.is_empty() => go("fm-open", rel),
                _ => Plan::Os(path),
            }
        }
    }
    // in no project, or one with no thread yet: a design file is drawn in the thread on show, scoped to itself
    let owned = owner(st, &path).is_some();
    let scoped = match kind { "board" => "board", "schematic" => "schematic", "model" => "mech", "project" => {
            let stem = path.strip_suffix(".kicad_pro").unwrap_or(&path);
            if exists(&format!("{stem}.kicad_pcb")) { return scoped_plan(st, sel, "board", format!("{stem}.kicad_pcb"), owned) }
            if exists(&format!("{stem}.kicad_sch")) { return scoped_plan(st, sel, "schematic", format!("{stem}.kicad_sch"), owned) }
            return Plan::Note("That KiCad project has no board or schematic beside it.") }
        "gerber" => "board",
        _ => "" };
    if scoped.is_empty() { return Plan::Os(path) }
    scoped_plan(st, sel, scoped, path, owned)
}
fn scoped_plan(st: &State, sel: &str, kind: &'static str, path: String, owned: bool) -> Plan {
    if root_of(st, sel).is_empty() {
        return Plan::Note(if owned {
            "That project has no open thread yet; open a thread in it first."
        } else {
            "Open a thread first: that file is in no project here."
        });
    }
    Plan::Scoped { thread: sel.to_string(), kind, path }
}

pub use crate::md::links::{find_named, rel_exists_in_roots};

/// The desktop presenter has only a mirror. Translate an absolute path
/// lexically against that mirror, without probing this computer. The owner
/// validates containment again when serving the relative file.
pub(super) fn peer_relative(root: &str, href: &str) -> Option<String> {
    let windows = drive_path(root);
    let url = href.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("file://"));
    let input = if url { url_path_on(href[7..].split(['?', '#']).next()?, windows) }
        else { crate::data::link::split_line(href).0.to_string() };
    if root.is_empty() || !local_spelling_on(&input, windows) || input.starts_with("~/") { return None }
    let normalize = |s: &str| if windows { s.replace('\\', "/") } else { s.to_string() };
    let input = normalize(&input);
    let root = normalize(root);
    let root = root.trim_end_matches('/');
    let rel = if drive_path(&input) || input.starts_with('/') {
        let prefix = input.get(..root.len())?;
        if prefix != root && !(windows && prefix.eq_ignore_ascii_case(root)) { return None }
        input[root.len()..].strip_prefix('/')?
    } else { input.strip_prefix("./").unwrap_or(&input) };
    if !crate::files::fm::files_safe(rel) || rel.contains(':') || rel.split('/').any(|s| s.is_empty() || s == "." || s == "..")
        || (windows && crate::files::fm::check_win_path(rel).is_err()) { return None }
    Some(rel.to_string())
}

/// A `backplane://file/<project or thread id>/<path…>` link as a path: from that project's (or thread's) folder.
pub fn file_ref(st: &State, rest: &[String]) -> Option<String> {
    let (scope, path) = rest.split_first()?;
    if path.is_empty() || path.iter().any(|s| s.is_empty() || s == "." || s == ".." || s.contains(['/', '\\', '\0'])) { return None }
    let root = st.projects.get(scope).filter(|p| !p.removed).map(|p| p.root.clone()).or_else(|| Some(root_of(st, scope)).filter(|r| !r.is_empty()))?;
    Some(format!("{}/{}", root.trim_end_matches('/'), path.join("/")))
}

// ---- the files a person opened by a link, outside every project: the watch takes these (kicad/mod.rs `known_root`) ----
static OPENED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Normalize a path for `allow`/`allowed` comparison: for Windows drive/UNC paths, strip `\\?\` / `\\?\UNC\`
/// prefixes, normalize separators to `/`, drop trailing slashes (preserving `c:/`), and fold ASCII case.
/// POSIX paths keep backslashes, whitespace, and case intact (only dropping redundant trailing `/`).
pub(crate) fn allowed_key(path: &str) -> String {
    let trimmed = path.trim();
    let is_win = trimmed.starts_with(r"\\?\")
        || trimmed.starts_with(r"\\")
        || trimmed.starts_with("//")
        || (trimmed.len() >= 2 && trimmed.as_bytes()[0].is_ascii_alphabetic() && trimmed.as_bytes()[1] == b':');
    if !is_win {
        let mut norm = path.to_string();
        while norm.len() > 1 && norm.ends_with('/') { norm.pop(); }
        return norm;
    }
    let stripped = if let Some(rest) = trimmed.strip_prefix(r"\\?\UNC\").or_else(|| trimmed.strip_prefix(r"\\?\unc\")) {
        format!("//{rest}")
    } else if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        trimmed.to_string()
    };
    let mut norm = stripped.replace('\\', "/");
    while norm.len() > 1 && norm.ends_with('/') && !(norm.len() == 3 && norm.as_bytes()[1] == b':') {
        norm.pop();
    }
    norm.make_ascii_lowercase();
    norm
}
/// The watch may draw this file (the person clicked it); the newest 64 are kept.
pub fn allow(path: &str) {
    let key = allowed_key(path);
    if key.is_empty() { return }
    if let Ok(mut v) = OPENED.lock() {
        v.retain(|p| p != &key);
        v.push(key);
        let n = v.len();
        if n > 64 { v.drain(..n - 64); }
    }
}
pub fn allowed(path: &str) -> bool {
    let key = allowed_key(path);
    !key.is_empty() && OPENED.lock().map_or(false, |v| v.iter().any(|p| p == &key))
}

/// The session after a scoped open: `thread`'s viewer on `kind` with `path` its source, and the watch for it (Mech: the part is the path).
pub fn scoped_view(st: &State, hub: &str, session: &Value, kind: &str, path: &str) -> Option<super::viewer::ViewOut> {
    allow(path);
    if kind == "mech" { return super::viewer::view_action(st, hub, session, &format!("mech\t{path}")) }
    let sel = session["sel"].as_str().unwrap_or("");
    let root = root_of(st, sel); if root.is_empty() { return None }
    let n = if kind == "board" { "0" } else { "1" };
    let want = format!("{n}|{root}|{path}");
    let mut rid = session["rid"].as_u64().unwrap_or(0);
    let mut drafts = serde_json::Map::new();
    drafts.insert(format!("@view:{sel}"), json!(kind)); drafts.insert(format!("@view.file:{sel}"), json!(path)); drafts.insert(format!("@view.sheet:{sel}"), json!(""));
    for k in ["@pick", "@card", "@pick.rid"] { drafts.insert(k.into(), json!("")); }
    let mut before = vec![];
    if want != session["drafts"]["@view.at"].as_str().unwrap_or("") {
        let tree = if kind == "schematic" && !sel.contains('~') {
            super::viewer::owning_top(&root, &super::layout::sanitize_rel(&root, path))
        } else {
            String::new()
        };
        let p = json!({"kind": kind, "root": root, "path": path, "tree": tree});
        before.push(json!({"type": "send", "hub": hub, "text": json!({"id": rid, "m": "kicad.watch", "p": p}).to_string()}));
        rid += 1; drafts.insert("@view.at".into(), json!(want));
    }
    Some(super::viewer::ViewOut { patch: json!({"rid": rid, "drafts": drafts}), before, boards_look: false })
}

#[cfg(test)]
#[path = "filelink_tests.rs"]
mod tests;
