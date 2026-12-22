//! The viewer's Files tab: a complete file browser. The hub owns the listing and the navigation (`fm-cd`, `fm-up`, `fm-open`, `fm`: the same view
//! actions the web sends); this module draws it (icons, breadcrumbs, filter, keyboard selection, right-click menu, drop zone), previews what the
//! hub opened (image, PDF page, text) and does the writes through the hub's `files.op` RPC (new folder, rename, delete, upload) and the downloads
//! through `/files/get` and `/files/zip`. Pure rules (filter, selection keys, names, paths) are first and tested; the element code only lays out.
use super::{attach::Target, composer::{Composer, ComposerEvent}, images::Slot, settings::Secret, viewer::{self, FileRow}};
use crate::{hub::Command, theme, Backplane};
use crate::i18n::{t, tf, trs};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, path::PathBuf};

#[cfg(target_os = "linux")]
mod xdnd;
pub mod video;
pub mod inspect;
mod picture;
/// The drag out of a Files row, per platform.
mod drag {
    use gpui::{prelude::*, *};
    /// What follows the pointer inside the window while the OS drag runs.
    pub struct Ghost(pub String);
    impl Render for Ghost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { div().px_2().py_1().text_size(crate::scale::tpx(12.)).bg(gpui::rgba(0x1a1e25e6)).text_color(gpui::rgb(0xd9dde4)).rounded(px(4.)).child(self.0.clone()) }
    }
    pub fn start(path: &std::path::Path, window: &mut Window, cx: &mut App) {
        let _ = (&path, &window, &cx);
        #[cfg(windows)]
        if let Some(hwnd) = crate::screens::detach::top_of(window) {
            use std::os::windows::ffi::OsStrExt;
            unsafe extern "C" { fn bp_files_drag_win(hwnd: *mut std::ffi::c_void, path: *const u16) -> i32; }
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            let r = unsafe { bp_files_drag_win(hwnd as usize as *mut _, wide.as_ptr()) };
            if r < 0 { eprintln!("GPUI_LOG {}", serde_json::json!({"files_drag": "shell", "hr": r})); }
        }
        #[cfg(target_os = "macos")]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            use std::os::unix::ffi::OsStrExt;
            unsafe extern "C" { fn bp_files_drag(view: *mut std::ffi::c_void, path: *const u8, len: usize) -> i8; }
            if let Ok(h) = HasWindowHandle::window_handle(window) { if let RawWindowHandle::AppKit(a) = h.as_raw() { let b = path.as_os_str().as_bytes(); unsafe { bp_files_drag(a.ns_view.as_ptr(), b.as_ptr(), b.len()); } } }
        }
        #[cfg(target_os = "linux")]
        if let Some(origin) = crate::screens::detach::top_of(window) {
            let path = path.to_path_buf();
            cx.background_executor().spawn(async move {
                let r = super::xdnd::drag(&path, origin as u32);
                if let Err(e) = r { eprintln!("GPUI_LOG {}", serde_json::json!({"files_drag": "xdnd", "error": e.to_string()})); }
            }).detach();
        }
    }
}

// Agent text can contain arbitrary paths. Resolve only files belonging to
// this local checkout. In particular a symlink must not export a private file.
fn drag_path(root: &str, path: &str) -> Option<PathBuf> {
    let root = std::path::Path::new(root);
    if !root.is_absolute() || path.is_empty() { return None }
    let abs = root.join(path);
    let rel = abs.strip_prefix(root).ok()?;
    if rel.as_os_str().is_empty() || rel.components().any(|c| matches!(c,std::path::Component::ParentDir)) { return None }
    abs.canonicalize().ok()?.starts_with(root.canonicalize().ok()?).then_some(abs)
}

pub(super) fn export_link(app: &Backplane, link: &super::md::Link, w: &mut Window, cx: &mut App) -> bool {
    use super::linkroute::{route,Route};
    if crate::streamer::active().is_some() { return false }
    match route(&link.href,link.file) {
        Route::File(path) if app.screens.elsewhere.is_none() && !thread_id(app).contains('~') => {
            let Some(p) = drag_path(app.data["thread"]["dragRoot"].as_str().unwrap_or(""),&super::linkroute::bare(&path)) else { return false };
            drag::start(&p,w,cx);
            true
        }
        #[cfg(target_os = "linux")]
        Route::Web(url) if url.starts_with("https://") || url.starts_with("http://") => {
            let Some(origin) = super::detach::top_of(w) else { return false };
            cx.background_executor().spawn(async move { let _ = xdnd::web(&url, origin as u32); }).detach();
            true
        }
        _ => false
    }
}

pub const MAX_ROWS: usize = 5000;
pub const MAX_TEXT: usize = 256 << 10;

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Mode { #[default] Browse, Rename(String), NewFolder, NewFile, Delete(String) }

#[derive(Clone, Debug)]
pub enum Text { Loading, Ready(String), Failed(String) }

#[derive(Default)]
struct PdfSession {
    hub: String,
    generation: u64,
    target: Option<Target>,
}

#[derive(Default)]
pub struct Pdf {
    pub path: String, pub page: u32, pub pages: u32, pub png: String, pub err: String, pub asked: bool,
    session: PdfSession,
    owner: String,
    pending: Option<u64>,
    cache_id: u64,
}

#[derive(Default)]
pub struct FilesUi {
    pub filter: Option<Entity<Composer>>, pub name: Option<Entity<Composer>>, pub focus: Option<FocusHandle>,
    /// The selected row, as an index into the *visible* rows (after the filter).
    pub sel: Option<usize>,
    pub menu: Option<(usize, Point<Pixels>)>,
    pub mode: Mode,
    pub status: String,
    pub editor_notice: Option<(bool, String)>,
    editor_notice_id: u64,
    pub scroll: ScrollHandle,
    /// The folder last drawn: a new one clears the selection and the filter.
    pub dir: String,
    pub texts: HashMap<String, Text>,
    pub pdf: Pdf,
    preview: picture::View,
    /// The preview's scroll (a note's `#` links move it).
    pub preview_scroll: ScrollHandle,
    /// The text file open in the editor (screens/codeedit.rs).
    pub doc: Option<super::codeedit::Doc>,
    /// The thread on show is a linked machine's (its id has `~`): no Reveal, no Open with the default app, no drag-out. Set by `sync`,
    /// so drawing never reads the app back while it renders.
    pub far: bool,
    drag_root: String,
    remote: bool,
    /// git's word on each path of the project (the hub's `files.git`, files/explore.rs `badges`): M changed, ? new, ! ignored, A, D, R, U,
    /// a folder holding a change •. Asked again whenever the listing on show changes (a save, a trash, the watcher).
    pub git: HashMap<String, String>,
    git_asked: u64,
    /// The video playing in the pane (filesui/video.rs), over the list.
    pub video: Option<video::Video>,
    /// Rich inspectors (CSV/TSV table, JSON tree, archive contents, hex/ASCII fallback).
    pub inspect: inspect::InspectState,
    /// The tree: folders open in place (their project paths) and their rows as the hub listed them (`files.tree`).
    /// The video picture's box as laid out (the frame is fitted into it).
    pub video_box: ScrollHandle,
    /// The folder the tree showed when a file below it (or a search hit) was opened: Back returns there, not to the file's own folder.
    pub back_to: Option<String>,
    pub open_dirs: HashSet<String>,
    pub kids: HashMap<String, Vec<FileRow>>,
    /// Every project file as a row (`files.tree` find), for a filter's search of the whole project; asked once per listing version.
    pub found: Option<Vec<FileRow>>,
    found_asked: bool,
    found_for: String,
}

// ------------------------------------------------------------------ pure rules

/// How well `q` matches a project path, best first: None when it does not. The name containing the text beats the path containing it,
/// which beats the letters in order (a fuzzy match: "mtrrs" finds firmware/src/motor.rs); an earlier and tighter match ranks higher.
pub fn fuzzy_score(path: &str, q: &str) -> Option<i64> {
    let (p, q) = (path.to_lowercase(), q.trim().to_lowercase());
    if q.is_empty() { return Some(0) }
    let name = p.rsplit('/').next().unwrap_or(&p);
    if let Some(i) = name.find(&q) { return Some(3_000_000 - i as i64 * 100 - name.len() as i64) }
    if let Some(i) = p.find(&q) { return Some(2_000_000 - i as i64 * 100 - p.len() as i64) }
    let (mut at, mut first, mut last) = (0usize, None, 0usize);
    for ch in q.chars() {
        let rest = &p[at..]; let j = rest.find(ch)?;
        let k = at + j; if first.is_none() { first = Some(k) } last = k; at = k + ch.len_utf8();
    }
    Some(1_000_000 - (last - first.unwrap_or(0)) as i64 * 50 - p.len() as i64)
}
/// The rows on show and each one's depth: with a filter, the whole project's files that match it (best first, at most 300; the folder
/// on show only, while the project's list has not come); without, the folder's rows with each open folder's rows under it.
/// A folder the hub would not list (`files.tree` refused, `{error, path}`): it closes again rather than stay open with no rows (F2), and
/// the words to say. A refusal naming no folder closes every open folder still waiting for its rows.
pub fn tree_refused(u: &mut FilesUi, v: &Value) -> String {
    match v["path"].as_str() {
        Some(p) => { u.open_dirs.remove(p); }
        None => { let kids = &u.kids; u.open_dirs.retain(|d| kids.contains_key(d)); }
    }
    let e = v["error"].as_str().unwrap_or("").trim();
    if e.is_empty() { trs("That folder could not be listed") } else { trs(e) }
}
pub fn listing(base: Vec<FileRow>, kids: &HashMap<String, Vec<FileRow>>, open: &HashSet<String>, found: Option<&Vec<FileRow>>, q: &str) -> (Vec<FileRow>, Vec<u16>) {
    if !q.trim().is_empty() {
        let pool: Vec<FileRow> = match found { Some(f) => f.clone(), None => base };
        let mut hits: Vec<(i64, FileRow)> = pool.into_iter().filter_map(|r| fuzzy_score(if r.value.is_empty() { &r.label } else { &r.value }, q).map(|s| (s, r))).collect();
        hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.value.cmp(&b.1.value)));
        let rows: Vec<FileRow> = hits.into_iter().take(300).map(|(_, r)| r).collect();
        let n = rows.len(); return (rows, vec![0; n])
    }
    fn add(out: &mut (Vec<FileRow>, Vec<u16>), rows: &[FileRow], d: u16, kids: &HashMap<String, Vec<FileRow>>, open: &HashSet<String>) {
        for r in rows {
            out.0.push(r.clone()); out.1.push(d);
            if r.kind == "folder" && d < 12 && open.contains(&r.value) { if let Some(k) = kids.get(&r.value) { add(out, k, d + 1, kids, open) } }
        }
    }
    let mut out = (vec![], vec![]); add(&mut out, &base, 0, kids, open); out
}

/// The rows a filter keeps, as indexes into `rows`: a case-insensitive substring of the name; an empty filter keeps all.
pub fn visible(rows: &[FileRow], q: &str) -> Vec<usize> {
    let q = q.trim().to_lowercase();
    rows.iter().enumerate().filter(|(_, r)| q.is_empty() || r.label.to_lowercase().contains(&q)).map(|(i, _)| i).collect()
}
/// The selection after a navigation key over `len` rows: up/down move by one (down from nothing takes the first), home/end the ends,
/// pageup/pagedown ten. Always inside the list; None for an empty one.
pub fn step(sel: Option<usize>, len: usize, key: &str) -> Option<usize> {
    if len == 0 { return None }
    let last = len - 1;
    Some(match (key, sel) {
        ("down", None) | ("home", _) => 0,
        ("up", None) | ("end", _) => last,
        ("down", Some(i)) => (i + 1).min(last),
        ("up", Some(i)) => i.saturating_sub(1),
        ("pagedown", Some(i)) => (i + 10).min(last),
        ("pageup", Some(i)) => i.saturating_sub(10),
        ("pagedown", None) => 9.min(last),
        ("pageup", None) => 0,
        (_, Some(i)) => i.min(last),
        (_, None) => return None,
    })
}
/// Returns the uppercased Windows reserved device name (e.g. `"AUX"`, `"COM1"`, `"LPT¹"`) if `n`
/// collides with a Win32 reserved device name, matching `native/host/src/files/fm.rs`.
pub fn win_device_stem(n: &str) -> Option<String> {
    let trimmed = n.trim_end_matches([' ', '.']);
    let base = trimmed.split('.').next().unwrap_or(trimmed);
    let stem = base.trim_end_matches(' ');
    let b = stem.as_bytes();
    if b.len() == 3
        && (b.eq_ignore_ascii_case(b"CON") // i18n-ok: Win32 reserved device name
            || b.eq_ignore_ascii_case(b"PRN") // i18n-ok: Win32 reserved device name
            || b.eq_ignore_ascii_case(b"AUX") // i18n-ok: Win32 reserved device name
            || b.eq_ignore_ascii_case(b"NUL")) // i18n-ok: Win32 reserved device name
    {
        return Some(stem.to_ascii_uppercase());
    }
    if b.len() >= 4 && (b[..3].eq_ignore_ascii_case(b"COM") || b[..3].eq_ignore_ascii_case(b"LPT")) { // i18n-ok: Win32 reserved device names
        let mut rest = stem[3..].chars();
        if let (Some(c), None) = (rest.next(), rest.next()) {
            if matches!(c, '0'..='9' | '\u{00B9}' | '\u{00B2}' | '\u{00B3}') {
                return Some(format!("{}{c}", stem[..3].to_ascii_uppercase()));
            }
        }
    }
    None
}
/// If `n` is invalid on Windows / Git for Windows, returns the localized explanation naming `n`.
pub fn win_name_error(n: &str) -> Option<String> {
    if n.is_empty() || n == "." || n == ".." { return None }
    if let Some(dev) = win_device_stem(n) {
        return Some(tf("gpui.b.files.win.reserved", &[("name", n.into()), ("device", dev.into())]));
    }
    if n.ends_with('.') || n.ends_with(' ') {
        return Some(tf("gpui.b.files.win.trailing", &[("name", n.into())]));
    }
    None
}
fn plain_part(n: &str) -> bool { !n.is_empty() && n != "." && n != ".." && !n.starts_with('.') && !n.contains(['/', '\\', '\0', '\n', '\t', '\r']) && n.len() <= 255 }
/// A name a new file or folder may have here: the hub's `plain_name` rule (one visible component)
/// plus Windows / Git for Windows filename compatibility.
pub fn valid_name(n: &str) -> bool {
    plain_part(n) && win_name_error(n).is_none()
}
/// The folder on show: the last breadcrumb's path ("" is the project root).
/// The folder of the project's manufacturing outputs, while the hub offers it (`mfg`: the project has mfg/ and the page is elsewhere).
pub fn mfg_of(files: &Value) -> Option<&str> { files["mfg"].as_str().filter(|m| !m.is_empty()) }
pub fn cur_dir(files: &Value) -> String { files["trail"].as_array().and_then(|t| t.last()).and_then(|c| c["value"].as_str()).unwrap_or("").to_string() }
pub fn join(dir: &str, name: &str) -> String { if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") } }
/// The Lucide icon for a row's kind and the colour token it takes.
pub fn glyph(kind: &str) -> (&'static str, &'static str) {
    match kind { "folder" => ("folder", "ok"), "board" => ("circuit-board", "accent"), "schematic" => ("cpu", "accent"), "3d" | "mech" | "cad" => ("box", "accent"),
        "image" => ("image", "text"), "pdf" | "text" => ("file-text", "text"), _ => ("file", "dim") }
}
/// The context menu of a row: (id, label).
pub fn menu_items(r: &FileRow) -> Vec<(&'static str, &'static str)> { menu_items_on(r, false).into_iter().filter(|x| x.0 != "sep").map(|x| (x.0, x.1)).collect() }
/// The context menu on a linked machine's project (`far`): Reveal and Open with the default app act on this computer's files only, so they are left out.
/// The row menu, grouped as the Web's (web/src/viewers/files-model.ts `menuFor`): open; this machine's file manager, default app and
/// download; the two paths; new, rename, duplicate; the Trash. `sep` separates groups; the third field is the key that does the same,
/// the fourth whether it can be pressed (a linked machine's file keeps Reveal and Open with Default App, greyed, labelled `remote`).
pub fn menu_items_on(r: &FileRow, far: bool) -> Vec<(&'static str, &'static str, &'static str, bool)> {
    let mut v = vec![];
    let is_cad = crate::viewers::solidcraft_pane::is_cad_file(&r.value) || crate::viewers::solidcraft_pane::is_cad_file(&r.label);
    let dir = r.kind == "folder";
    /* i18n-ok: drawn through trs */ if is_cad { v.push(("open", "Open in SolidCraft", "Enter", true)) }
    /* i18n-ok: drawn through trs */ else if dir { v.push(("open", "Open", "Enter", true)) }
    /* i18n-ok: drawn through trs */ else if !r.action.is_empty() { v.push(("open", "Open", "Enter", true)) }
    if !v.is_empty() { v.push(("sep", "", "", false)) }
    /* i18n-ok: drawn through trs */ if !dir { v.push(("editor", "Open in Editor", "", !far)); }
    /* i18n-ok: drawn through trs */ v.push(("reveal", reveal_label(), "", !far));
    /* i18n-ok: drawn through trs */ if !dir { v.push(("open-default", "Open with Default App", "", !far)); }
    /* i18n-ok: drawn through trs */ if !r.down().is_empty() { v.push(("download", if dir { "Download as Zip" } else { "Download" }, "", true)) }
    v.push(("sep", "", "", false));
    /* i18n-ok: drawn through trs */ if !far { v.push(("copy-abs", "Copy Path", "", true)); }
    /* i18n-ok: drawn through trs */ v.push(("copy", "Copy Relative Path", "", true));
    v.push(("sep", "", "", false));
    /* i18n-ok: drawn through trs */ v.push(("new-file", "New File…", "", true)); v.push(("new-folder", "New Folder…", "", true));
    /* i18n-ok: drawn through trs */ v.push(("rename", "Rename…", "F2", true)); v.push(("duplicate", "Duplicate", "", true));
    v.push(("sep", "", "", false));
    /* i18n-ok: drawn through trs */ v.push(("delete", "Move to Trash", "Del", true));
    v
}
/// Reveal's words on this computer's platform.
pub fn reveal_label() -> &'static str {
    /* i18n-ok: drawn through trs */ if cfg!(target_os = "macos") { "Reveal in Finder" } else if cfg!(windows) { "Show in File Explorer" } else { "Open in Folder" }
}
/// The decoded `path` of a `/img?path=…` url (the open file's absolute path).
pub fn path_of_url(url: &str) -> String {
    let q = url.split_once("path=").map_or("", |(_, r)| r.split('&').next().unwrap_or(""));
    let b = q.as_bytes(); let mut o = Vec::with_capacity(b.len()); let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 3 <= b.len() { if let Ok(x) = u8::from_str_radix(&q[i + 1..i + 3], 16) { o.push(x); i += 3; continue } }
        o.push(b[i]); i += 1;
    }
    String::from_utf8_lossy(&o).into_owned()
}
/// `name` made unique in `taken` by a " (n)" before its extension.
pub fn unique(name: &str, taken: &dyn Fn(&str) -> bool) -> String {
    if !taken(name) { return name.to_string() }
    let (stem, ext) = match name.rfind('.') { Some(i) if i > 0 => (&name[..i], &name[i..]), _ => (name, "") };
    /* i18n-ok: a file name */ (1..).map(|n| format!("{stem} ({n}){ext}")).find(|c| !taken(c)).unwrap()
}
/// A name the saver may write: no path parts.
pub fn save_name(n: &str) -> String { let n = n.rsplit(['/', '\\']).next().unwrap_or(""); let n = n.trim_start_matches('.'); if n.is_empty() { "download".into() } else { n.replace(['\0', '\n', '\r'], "_") } }

impl FileRow { pub fn down(&self) -> String { self.down.clone() } }

// ------------------------------------------------------------------ state, events

/// A git badge's colour token and its meaning (the tooltip): changed amber, new green, removed or in conflict red, ignored faint.
fn git_badge(b: &str) -> (&'static str, String) {
    match b { "M" | "R" => ("warn", trs("Modified")), "?" | "A" => ("ok", trs("Untracked")), "D" => ("bad", trs("Deleted")), "U" => ("bad", trs("Conflict")), "!" => ("faint", trs("Ignored by git")), _ => ("warn", trs("Holds changes")) }
}
/// A video the system's player plays (GPUI has no decoder of its own).
pub fn is_video(name: &str) -> bool { let l = name.to_ascii_lowercase(); [".mp4", ".mov", ".m4v", ".webm", ".mkv"].iter().any(|e| l.ends_with(e)) }
/// The whole project's files as rows, for the filter (once per project version; not for a linked machine's project).
fn ask_found(this: &mut Backplane) {
    if this.screens.files.found_asked || this.screens.files.far { return }
    this.screens.files.found_asked = true;
    let _ = this.tx.try_send(Command::Rpc("files.tree".into(), Secret(json!({"thread": thread_id(this), "find": true})), "files-tree"));
}
/// The folder a project path is in ("" at the top).
fn fm_parent(rel: &str) -> &str { rel.rsplit_once('/').map_or("", |(p, _)| p) }
fn thread_id_of(data: &Value) -> String { let t = data["thread"]["id"].as_str().unwrap_or(""); t.rsplit_once('|').map_or(t, |(_, i)| i).to_string() }
pub fn editor_button(cx: &mut Context<Backplane>, light: bool, path: String, line: u32, col: u32, compact: bool) -> AnyElement {
    editor_action(cx,light,path,line,col,compact,"editor")
}
pub fn editor_link_button(cx: &mut Context<Backplane>, light: bool, path: String) -> AnyElement {
    editor_action(cx,light,path,1,1,false,"editor-link")
}
fn editor_action(cx: &mut Context<Backplane>, light: bool, path: String, line: u32, col: u32, compact: bool, how: &'static str) -> AnyElement {
    let mut label = trs("Open in Editor");
    if how == "editor" && !compact { label.push_str(&format!("  :{line}:{col}")); }
    div().id(SharedString::from(format!("editor:{path}:{line}:{col}"))).flex_none().px_2().cursor_pointer()
        .when(!compact, |s| s.border_1().border_color(theme::color(light,"line")).bg(theme::color(light,"raise")))
        .text_color(theme::color(light,"accent")).hover(|s|s.text_color(theme::color(light,"text")))
        .tooltip(crate::keys::tip_raw(&label,"",light)).child(if compact {"↗".to_string()} else {format!("{label} ↗")}) // i18n-ok: localized label with launch icon
        .on_click(cx.listener(move |app,_,_,cx| {
            cx.stop_propagation();
            let p=json!({"thread":thread_id(app),"path":path,"how":how,"line":line.max(1),"col":col.max(1)});
            let _=app.tx.try_send(Command::Rpc("files.reveal".into(), Secret(p), "files-editor"));
        })).into_any_element()
}
fn thread_id(this: &Backplane) -> String { let t = this.data["thread"]["id"].as_str().unwrap_or(""); t.rsplit_once('|').map_or(t, |(_, i)| i).to_string() }
fn rows_now(this: &Backplane, cx: &App) -> (Vec<FileRow>, Vec<u16>, String) {
    let f = super::tile_pages::focused_files(&this.data["thread"]); let u = &this.screens.files;
    let (rows, depth) = listing(viewer::file_rows(f), &u.kids, &u.open_dirs, u.found.as_ref(), &filter_text(this, cx));
    (rows, depth, cur_dir(f))
}
fn filter_text(this: &Backplane, cx: &App) -> String { this.screens.files.filter.as_ref().map_or(String::new(), |f| f.read(cx).content.to_string()) }

/// Called each frame (glue.rs): make the fields once, reset on a new folder, start the fetch a preview needs.
pub fn sync(this: &mut Backplane, cx: &mut Context<Backplane>) {
    if this.screens.files.filter.is_none() {
        let f = cx.new(|cx| { let mut c = Composer::with_context(cx, "AskInput"); c.max_lines = 1.0; c });
        f.update(cx, |i, _| i.set_placeholder(&trs("Search files")));
        // typed text searches the whole project: its file list is asked for at the first letter (sync runs only when the hub's data
        // comes, so asking there waited for the next update)
        cx.observe(&f, |this, f, cx| { this.screens.files.sel = None; if !f.read(cx).content.trim().is_empty() { ask_found(this); } cx.notify(); }).detach();
        let n = cx.new(|cx| { let mut c = Composer::with_context(cx, "AskInput"); c.max_lines = 1.0; c });
        cx.subscribe(&n, |this, _, ev: &ComposerEvent, cx| if matches!(ev, ComposerEvent::Submit) { commit_name(this, cx); }).detach();
        this.screens.files.filter = Some(f); this.screens.files.name = Some(n); this.screens.files.focus = Some(cx.focus_handle());
    }
    this.screens.files.far = thread_id_of(&this.data).contains('~');
    this.screens.files.remote = this.screens.files.far || this.screens.elsewhere.is_some();
    this.screens.files.drag_root = if !this.screens.files.remote {
        this.data["thread"]["dragRoot"].as_str().unwrap_or("").to_owned()
    } else { String::new() };
    video::sync(this);
    {
        let f = super::tile_pages::focused_files(&this.data["thread"]);
        let sig = { use std::hash::{Hash, Hasher}; let mut h = std::collections::hash_map::DefaultHasher::new(); thread_id_of(&this.data).hash(&mut h); f["rows"].to_string().hash(&mut h); h.finish() };
        if f["rows"].is_array() && sig != this.screens.files.git_asked {
            this.screens.files.git_asked = sig;
            let _ = this.tx.try_send(Command::Rpc("files.git".into(), Secret(json!({"thread": thread_id(this)})), "files-git"));
            // the project changed (a save, a trash, the watcher): the open folders and the search list are asked for again (the old
            // list stays on show until the new one comes)
            this.screens.files.found_asked = false;
            if this.screens.files.found_for != thread_id_of(&this.data) { this.screens.files.found = None; }
            for d in this.screens.files.open_dirs.clone() { let _ = this.tx.try_send(Command::Rpc("files.tree".into(), Secret(json!({"thread": thread_id(this), "path": d})), "files-tree")); }
        }
        if this.screens.files.filter.as_ref().is_some_and(|f| !f.read(cx).content.trim().is_empty()) { ask_found(this); }
    }
    let viewer = &this.data["thread"]["viewer"];
    let open = viewer["open"].as_str().unwrap_or("").to_string();
    if open == "files" {
        let dir = cur_dir(super::tile_pages::focused_files(&this.data["thread"]));
        if dir != this.screens.files.dir { this.screens.files.dir = dir; this.screens.files.sel = None; this.screens.files.menu = None; this.screens.files.mode = Mode::Browse; this.screens.files.video = None; this.screens.files.inspect.binary = None;
            if let Some(f) = this.screens.files.filter.clone() { f.update(cx, |i, cx| i.set(String::new(), cx)); } }
    }
    let file = viewer["file"].clone();
    let url = file["url"].as_str().unwrap_or("").to_string();
    if open == "text" {
        let name = file["name"].as_str().unwrap_or("").to_string();
        let rel = file["rel"].as_str().filter(|r| !r.is_empty()).map(str::to_string).unwrap_or_else(|| join(&cur_dir(super::tile_pages::focused_files(&this.data["thread"])), &name));
        if !name.is_empty() { super::codeedit::open(this, &rel, cx); }
        super::codeedit::sync(this, cx);
    }
    // a picture (or a PDF's drawn page) is asked for here, before the frame's image poll looks (ui.rs): asked only while the tile draws, it
    // came after that look, and nothing drew again when it arrived ("Loading…" for good)
    let picture = if matches!(open.as_str(), "image" | "pdf") { url.as_str() } else { "" };
    this.screens.files.preview.show(&this.data["thread"], picture);
    this.screens.files.pdf.show(&this.data["thread"]);
    if open == "image" && !url.is_empty() { let _ = this.screens.images.get(this.screens.attacher.target.as_ref(), &url); }
    match open.as_str() {
        "text" if !url.is_empty() && !this.screens.files.texts.contains_key(&url) => fetch_text(this, url, cx),
        "pdf" if !url.is_empty() => {
            let pdf = &this.screens.files.pdf;
            if !pdf.asked { let page = pdf.page; ask_pdf(this, page); }
            else { pdf.prefetch(&this.screens.images); }
        }
        _ => {}
    }
}

impl Pdf {
    fn adjacent(&self, delta: i32) -> Option<u32> {
        let page = self.page.checked_add_signed(delta)?;
        // pdf.page accepts at most six digits.
        (1..=self.pages.min(999_999)).contains(&page).then_some(page)
    }

    pub(crate) fn disconnect(&mut self) { *self = Self::default(); }

    fn connect(&mut self, hub: &str, generation: u64, target: Option<Target>) {
        let (addr, tls) = crate::pairing::host_port(hub);
        let target = target.filter(|t| t.addr == addr && t.tls == tls);
        // A reconnect to the same hub keeps the reader's place. Even a completed
        // PNG belongs to the old socket, so ask again on the next picture.
        if self.session.hub != hub { self.disconnect(); }
        self.pending = None;
        self.asked = false;
        self.png.clear();
        self.err.clear();
        self.session = PdfSession { hub: hub.into(), generation, target };
    }

    fn show(&mut self, thread: &Value) {
        let owner = thread["id"].as_str().unwrap_or("");
        let viewer = &thread["viewer"];
        let path = if viewer["open"] == "pdf" { path_of_url(viewer["file"]["url"].as_str().unwrap_or("")) } else { String::new() };
        if self.owner != owner || (viewer["open"] == "pdf" && path != self.path) {
            let session = std::mem::take(&mut self.session);
            *self = Self { session, owner: owner.into(), path, page: 1, ..Default::default() };
        } else if path.is_empty() && self.pending.take().is_some() {
            // Keep the last sheet when returning to the same file, but retire its outstanding request.
            self.asked = false;
        }
    }

    fn current(&self, thread: &Value) -> bool {
        let viewer = &thread["viewer"];
        self.session.target.is_some() && self.owner.rsplit_once('|').is_some_and(|(hub, id)| hub == self.session.hub && !id.is_empty())
            && thread["id"] == self.owner && viewer["open"] == "pdf" && !self.path.is_empty()
            && path_of_url(viewer["file"]["url"].as_str().unwrap_or("")) == self.path
    }

    fn request(&mut self, page: u32) -> Command {
        let id = crate::hub::rpc_id();
        // Share warm sheets within this document, even on a quick reversal. A new
        // owner or socket starts with a fresh request id, even for the same PNG path.
        if !self.asked { self.cache_id = id; }
        self.pending = Some(id);
        self.asked = true;
        self.page = page;
        self.png.clear(); // never show the previous sheet under the new page number
        self.err.clear();
        Command::PdfPage {
            id, generation: self.session.generation, hub: self.session.hub.clone(),
            params: Secret(json!({"path": self.path, "page": page})),
        }
    }

    fn show_navigation(&self) -> bool { self.pages > 1 }

    pub(super) fn image_key(&self) -> String { format!("pdf:{}:{}", self.cache_id, self.png) }

    fn image(&self, images: &super::images::Images, key: &str) -> Slot {
        images.get_as(self.session.target.as_ref(), key, &format!("/img?path={}", super::attach::enc(&self.png)))
    }

    fn prefetch(&self, images: &super::images::Images) -> bool {
        if self.png.is_empty() || !self.err.is_empty() { return false }
        matches!(self.image(images, &self.image_key()), Slot::Loading)
    }

    /// None for stale events. A current reply starts the fetch before the cached viewer draws.
    fn load_reply(&mut self, x: &Value, thread: &Value, images: &super::images::Images) -> Option<bool> {
        if self.pending? != x["id"].as_u64()? || x["generation"] != self.session.generation
            || x["hub"] != self.session.hub || !self.current(thread) { return None }
        if x["ok"] != true {
            self.err = trs(&super::settings::reply_error(x));
        } else if !self.reply(&x["result"]) { return None }
        self.pending = None;
        Some(self.prefetch(images))
    }

    fn reply(&mut self, v: &Value) -> bool {
        // The hub returns both pdfPage and pdfPages as decimal strings, even for a numeric request.
        let number = |v: &Value| match v {
            Value::String(s) => s.parse::<u32>().ok(),
            _ => u32::try_from(v.as_u64()?).ok(),
        };
        if v["pdfPath"].as_str() != Some(self.path.as_str()) || number(&v["pdfPage"]) != Some(self.page) { return false }
        self.png = v["pdfPng"].as_str().unwrap_or("").to_string();
        self.err = v["pdfErr"].as_str().unwrap_or("").to_string();
        // A failed render omits the count. Keep the controls so the reader can go back.
        if let Some(n) = number(&v["pdfPages"]).filter(|&n| n >= self.page) { self.pages = n; }
        true
    }
}

/// The automatic home connection leaves the main attachment target on the chosen hub.
/// Use the matching home credential only for PDF images, including subsequent paints.
pub fn pdf_session(this: &mut Backplane, v: &Value) {
    let (Some(hub), Some(generation)) = (v["hub"].as_str(), v["generation"].as_u64()) else { return };
    let target = match this.screens.offers.on_home.as_deref() {
        Some(key) => crate::hubs::home_target().filter(|(k, ws, _)| k == key && crate::pairing::http_of(ws) == hub)
            .and_then(|(_, ws, file)| Target::from(&ws, &file)),
        None => this.screens.attacher.target.clone(),
    };
    this.screens.files.pdf.connect(hub, generation, target);
}

fn ask_pdf(this: &mut Backplane, page: u32) {
    let pdf = &mut this.screens.files.pdf;
    if !pdf.current(&this.data["thread"]) { return }
    if this.tx.try_send(pdf.request(page)).is_err() {
        pdf.pending = None;
        pdf.asked = false;
        pdf.err = trs("The hub is not reachable. Try again.");
    }
}

pub fn pdf_done(this: &mut Backplane, x: &Value, cx: &mut Context<Backplane>) {
    let Some(loading) = this.screens.files.pdf.load_reply(x, &this.data["thread"], &this.screens.images) else { return };
    if loading && !this.screens.img_poll {
        // A popout can paint Loading before the main window gets a frame. Arm the shared poll on the
        // main window so docking mid-fetch cannot drop it. Both windows observe Backplane.
        let (main, me) = (this.script_window, cx.entity());
        cx.defer(move |cx| {
            let _ = main.update(cx, |_, window, cx| me.update(cx, |this, cx| {
                if !this.screens.img_poll { this.screens.img_poll = true; super::timeline::poll(window, cx); }
            }));
        });
    }
    cx.notify();
}

fn fetch_text(this: &mut Backplane, url: String, cx: &mut Context<Backplane>) {
    this.screens.files.texts.insert(url.clone(), Text::Loading);
    /* i18n-ok: English kept, drawn through trs */ let Some(t) = this.screens.attacher.target.clone() else { this.screens.files.texts.insert(url, Text::Failed("no hub address".into())); return };
    cx.spawn(async move |weak, cx| {
        let u = url.clone();
        let r = cx.background_executor().spawn(async move { http_get(&t, &u, MAX_TEXT) }).await;
        let _ = weak.update(cx, |this, cx| { this.screens.files.texts.insert(url, match r { Ok(b) => Text::Ready(String::from_utf8_lossy(&b).into_owned()), Err(e) => Text::Failed(e) }); cx.notify(); });
    }).detach();
}
/// GET `url` on the hub with the token, at most `max` bytes. Its errors are English; where one is drawn it goes through the catalog.
pub fn http_get(t: &Target, url: &str, max: usize) -> Result<Vec<u8>, String> {
    /* i18n-ok: English kept, drawn through trs */ if !super::images::safe_url(url) { return Err("not a hub path".into()) }
    use std::io::{Read, Write};
    let mut s = t.stream().map_err(|e| e.to_string())?; s.set_timeouts(std::time::Duration::from_secs(60)).map_err(|e| e.to_string())?;
    s.write_all(super::images::request(t, url).as_bytes()).map_err(|e| e.to_string())?;
    let mut b = Vec::new(); s.take(max as u64 + 65536).read_to_end(&mut b).map_err(|e| e.to_string())?;
    /* i18n-ok: English kept, drawn through trs */ let (status, body) = super::images::split(&b).ok_or("the hub gave no answer")?;
    /* i18n-ok: English kept, drawn through trs */ if status != 200 { return Err(format!("the hub answered {status}")) }
    Ok(body[..body.len().min(max)].to_vec())
}

fn say(this: &mut Backplane, s: impl Into<String>, cx: &mut Context<Backplane>) { this.screens.files.status = s.into(); cx.notify(); }
fn refresh(this: &mut Backplane) { let dir = this.screens.files.dir.clone(); let _ = this.tx.try_send(Command::Action("fm-cd".into(), dir)); }
fn op(this: &mut Backplane, p: Value) {
    let mut p = p; p["thread"] = json!(thread_id(this));
    let _ = this.tx.try_send(Command::Rpc("files.op".into(), Secret(p), "files-op"));
}

/// A reply to one of our requests: `files-op` (ok: reload the folder; else say why).
pub fn rpc_done(this: &mut Backplane, tag: &str, ok: bool, why: &str, cx: &mut Context<Backplane>) {
    if super::codeedit::rpc_done(this, tag, ok, why, cx) { return }
    match tag {
        "files-video" => video::reply(this, ok, why, cx),
        "files-tree" => {
            let v: Value = serde_json::from_str(why).unwrap_or(Value::Null);
            if !ok { let why = tree_refused(&mut this.screens.files, &v); return say(this, why, cx) }
            let rows = viewer::file_rows(&v);
            if v["find"] == true { this.screens.files.found = Some(rows); this.screens.files.found_for = v["thread"].as_str().unwrap_or("").to_string(); } else if let Some(p) = v["path"].as_str() { this.screens.files.kids.insert(p.to_string(), rows); }
            cx.notify();
        }
        "files-git" => {
            let v: Value = serde_json::from_str(why).unwrap_or(Value::Null);
            this.screens.files.git = if ok { v["badges"].as_object().map(|m| m.iter().filter_map(|(k, b)| Some((k.clone(), b.as_str()?.to_string()))).collect()).unwrap_or_default() } else { HashMap::new() };
            cx.notify();
        }
        "files-editor" => {
            let files = &mut this.screens.files;
            let message = if ok {
                let result: Value = serde_json::from_str(why).unwrap_or_default();
                let mut parts = vec![trs("Opened on host desktop")];
                for key in ["location", "editor"] {
                    if let Some(v) = result[key].as_str().filter(|v| !v.is_empty()) { parts.push(v.to_owned()); }
                }
                parts.join(" · ")
            }
                else if why.is_empty() { trs("Could not start editor") } else { trs(why) };
            files.editor_notice = Some((ok, message));
            files.editor_notice_id += 1;
            let id = files.editor_notice_id;
            cx.spawn(async move |this, cx| {
                gpui::Timer::after(std::time::Duration::from_secs(if ok { 3 } else { 6 })).await;
                let _ = this.update(cx, |app, cx| {
                    if app.screens.files.editor_notice_id == id {
                        app.screens.files.editor_notice = None;
                        cx.notify();
                    }
                });
            }).detach();
            cx.notify();
        }
        "files-open" => { if !ok { say(this, trs(why), cx) } }
        "files-reveal" => { if ok { say(this, trs("Shown in the file manager"), cx) } else { say(this, trs(why), cx) } }
        "files-op" => {
            if ok { let v: Value = serde_json::from_str(why).unwrap_or(Value::Null); let o = v["op"].as_str().unwrap_or("");
                say(this, match o { "mkdir" => trs("Folder created"), "rename" => trs("Renamed"), "delete" => trs("Deleted"), "trash" => trs("Moved to the Trash"), "duplicate" => trs("Duplicated"), _ => trs("Uploaded") }, cx); refresh(this); }
            else { say(this, if why.is_empty() { trs("The hub refused") } else { trs(why) }, cx); }
        }
        _ => {}
    }
}

fn commit_name(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let Some(name) = this.screens.files.name.clone() else { return };
    let text = name.read(cx).content.trim().to_string();
    let dir = this.screens.files.dir.clone();
    match this.screens.files.mode.clone() {
        Mode::NewFile => {
            if !plain_part(&text) { return say(this, trs("A name is one plain name, not starting with a dot"), cx) }
            if let Some(why) = win_name_error(&text) { return say(this, why, cx) }
            op(this, json!({"op":"newfile","path":join(&dir, &text)}));
        }
        Mode::NewFolder => {
            if !plain_part(&text) { return say(this, trs("A folder name is one plain name, not starting with a dot"), cx) }
            if let Some(why) = win_name_error(&text) { return say(this, why, cx) }
            op(this, json!({"op":"mkdir","path":join(&dir, &text)}));
        }
        Mode::Rename(path) => {
            if !plain_part(&text) { return say(this, trs("A name is one plain name, not starting with a dot"), cx) }
            if let Some(why) = win_name_error(&text) { return say(this, why, cx) }
            op(this, json!({"op":"rename","path":path,"to":text}));
        }
        _ => return,
    }
    this.screens.files.mode = Mode::Browse; cx.notify();
}

/// Escape (the window's ClosePopup action runs before any key listener): while the Files page has the keys (its list, filter or name field focused) it clears the
/// filter, cancels a rename or a delete, or goes up a folder, and nothing else sees the key. True when it took it.
pub fn escape(this: &mut Backplane, window: &mut Window, cx: &mut Context<Backplane>) -> bool {
    if this.data["thread"]["viewer"]["open"].as_str() != Some("files") { return false }
    let f = &this.screens.files;
    let mine = f.focus.as_ref().map_or(false, |h| h.is_focused(window)) || f.filter.as_ref().map_or(false, |e| e.read(cx).focus_handle(cx).is_focused(window)) || f.name.as_ref().map_or(false, |e| e.read(cx).focus_handle(cx).is_focused(window));
    if !mine { return false }
    act(this, Do::Cancel, Some(window), cx);
    if let Some(h) = this.screens.files.focus.clone() { window.focus(&h); }
    true
}

/// A press the page can make; every one is also a script step (script.rs).
#[derive(Clone, Debug)]
pub enum Do { Open(usize), Up, Back, Download(usize), DownloadDir, Rename(usize), NewFolder, Delete(usize), ConfirmDelete, Copy(usize), Editor(usize), Reveal(usize, bool), Duplicate(usize), Upload(Vec<PathBuf>), PickUpload, Cancel, Select(usize), Key(String), Toggle(usize), CopyAbs(usize), NewFile }

pub fn act(this: &mut Backplane, d: Do, window: Option<&mut Window>, cx: &mut Context<Backplane>) {
    let (rows, depth, dir) = rows_now(this, cx);
    let vis: Vec<usize> = (0..rows.len()).collect();
    let row = |i: usize| vis.get(i).and_then(|&k| rows.get(k)).cloned();
    this.screens.files.menu = None;
    match d {
        // a folder opens or closes in place (its rows asked for again each time it opens; a linked machine's from that machine, net/farfiles.rs)
        Do::Toggle(i) => if let Some(r) = row(i) {
            if r.kind != "folder" { return }
            this.screens.files.sel = Some(i);
            if !this.screens.files.open_dirs.remove(&r.value) {
                this.screens.files.open_dirs.insert(r.value.clone());
                let _ = this.tx.try_send(Command::Rpc("files.tree".into(), Secret(json!({"thread": thread_id(this), "path": r.value})), "files-tree"));
            }
        },
        Do::Select(i) => { this.screens.files.sel = Some(i); if let Some(w) = window { if let Some(f) = &this.screens.files.focus { w.focus(f); } } }
        Do::Open(i) => if let Some(r) = row(i) {
            if r.kind != "folder" && fm_parent(&r.value) != dir { this.screens.files.back_to = Some(dir.clone()); }
            if !r.action.is_empty() { let _ = this.tx.try_send(Command::Action(r.action.clone(), r.value.clone())); }
            else if crate::viewers::solidcraft_pane::is_cad_file(&r.value) || crate::viewers::solidcraft_pane::is_cad_file(&r.label) {
                let path = if r.value.is_empty() { join(&dir, &r.label) } else { r.value.clone() };
                let _ = this.tx.try_send(Command::Action("view".into(), format!("mech\t{path}")));
            } else if is_video(&r.label) && !this.screens.files.far {
                // a render or a clip plays in the pane from frames the hub decodes (filesui/video.rs); the system player is one press away there
                let rel = if r.value.is_empty() { join(&dir, &r.label) } else { r.value.clone() }; this.screens.files.status.clear(); video::open(this, &rel, i, cx)
            } else if !r.down.is_empty() {
                let rel = if r.value.is_empty() { join(&dir, &r.label) } else { r.value.clone() };
                this.screens.files.status.clear();
                inspect::open_binary(this, &rel, &r.label, &r.down, cx);
            } else { say(this, tf("gpui.b.files.no.preview", &[("name", r.label.into())]), cx) }
        },
        Do::Up => { let _ = this.tx.try_send(Command::Action("fm-up".into(), String::new())); }
        Do::Back => { let _ = match this.screens.files.back_to.take() { Some(d) => this.tx.try_send(Command::Action("fm-cd".into(), d)), None => this.tx.try_send(Command::Action("fm".into(), String::new())) }; }
        Do::Download(i) => if let Some(r) = row(i) { download(this, r.down(), r.label.clone(), r.kind == "folder", cx) },
        Do::DownloadDir => { let f = super::tile_pages::focused_files(&this.data["thread"]); let url = f["zip"].as_str().unwrap_or("").to_string(); let n = f["zipName"].as_str().unwrap_or("project.zip").to_string(); download(this, url, n, true, cx) }
        Do::Rename(i) => if let Some(r) = row(i) { this.screens.files.mode = Mode::Rename(r.value.clone()); if let Some(n) = this.screens.files.name.clone() { n.update(cx, |x, cx| x.set(r.label.clone(), cx)); if let Some(w) = window { w.focus(&n.read(cx).focus_handle(cx)); } } },
        Do::NewFolder => { this.screens.files.mode = Mode::NewFolder; if let Some(n) = this.screens.files.name.clone() { n.update(cx, |x, cx| x.set(String::new(), cx)); if let Some(w) = window { w.focus(&n.read(cx).focus_handle(cx)); } } }
        Do::Delete(i) => if let Some(r) = row(i) { this.screens.files.mode = Mode::Delete(r.value.clone()) },
        // to the platform's Trash (the hub's `trash` op, files/explore.rs): recoverable, never a delete
        Do::ConfirmDelete => { if let Mode::Delete(p) = this.screens.files.mode.clone() { op(this, json!({"op":"trash","path":p})); } this.screens.files.mode = Mode::Browse; }
        Do::Editor(i) => if let Some(r) = row(i) {
            let params = json!({"path": r.value, "how":"editor", "thread":thread_id(this), "line":1, "col":1});
            let _ = this.tx.try_send(Command::Rpc("files.reveal".into(), Secret(params), "files-editor"));
        },
        Do::Reveal(i, open) => if let Some(r) = row(i) { let mut p = json!({"path": r.value, "how": if open { "open" } else { "reveal" }}); p["thread"] = json!(thread_id(this)); let _ = this.tx.try_send(Command::Rpc("files.reveal".into(), Secret(p), if open { "files-open" } else { "files-reveal" })); },
        Do::Duplicate(i) => if let Some(r) = row(i) { op(this, json!({"op":"duplicate","path":r.value})) },
        Do::CopyAbs(i) => if let Some(r) = row(i) {
            let root = super::tile_pages::focused_files(&this.data["thread"])["localRoot"].as_str().unwrap_or("").to_string();
            if root.is_empty() { return act(this, Do::Copy(i), window, cx) }
            let p = std::path::Path::new(&root).join(&r.value).to_string_lossy().into_owned();
            cx.write_to_clipboard(ClipboardItem::new_string(p.clone())); say(this, tf("gpui.b.files.copied", &[("path", p.into())]), cx)
        },
        Do::NewFile => { this.screens.files.mode = Mode::NewFile; if let Some(n) = this.screens.files.name.clone() { n.update(cx, |x, cx| x.set(String::new(), cx)); if let Some(w) = window { w.focus(&n.read(cx).focus_handle(cx)); } } }
        Do::Copy(i) => if let Some(r) = row(i) { cx.write_to_clipboard(ClipboardItem::new_string(r.value.clone())); say(this, tf("gpui.b.files.copied", &[("path", r.value.into())]), cx) },
        Do::PickUpload => { let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
            cx.spawn(async move |weak, cx| { if let Ok(Ok(Some(paths))) = rx.await { let _ = weak.update(cx, |this, cx| act(this, Do::Upload(paths), None, cx)); } }).detach(); }
        Do::Upload(paths) => upload(this, paths, &dir, cx),
        Do::Cancel => { if this.screens.files.mode != Mode::Browse { this.screens.files.mode = Mode::Browse } else if let Some(f) = this.screens.files.filter.clone() { if !f.read(cx).content.is_empty() { f.update(cx, |i, cx| i.set(String::new(), cx)); } else if !this.screens.files.dir.is_empty() { let _ = this.tx.try_send(Command::Action("fm-up".into(), String::new())); } } }
        Do::Key(k) if k == "name-ok" => return commit_name(this, cx),
        Do::Key(k) => {
            let sel = this.screens.files.sel;
            match k.as_str() {
                "up" | "down" | "home" | "end" | "pageup" | "pagedown" => { let n = step(sel, vis.len(), &k); this.screens.files.sel = n; if let Some(i) = n { this.screens.files.scroll.scroll_to_item(i); } }
                "enter" => if let Some(i) = sel { return act(this, Do::Open(i), window, cx) },
                // left closes the open folder picked (or goes to the one it is in, in the tree), else up a folder; right opens a folder in place
                "left" => if let Some(i) = sel {
                    let r = row(i);
                    if r.as_ref().is_some_and(|r| r.kind == "folder" && this.screens.files.open_dirs.contains(&r.value)) { return act(this, Do::Toggle(i), window, cx) }
                    if depth.get(i).copied().unwrap_or(0) > 0 { if let Some(p) = (0..i).rev().find(|&j| depth[j] < depth[i]) { this.screens.files.sel = Some(p); this.screens.files.scroll.scroll_to_item(p); return cx.notify() } }
                    return act(this, Do::Up, window, cx)
                } else { return act(this, Do::Up, window, cx) },
                "backspace" => return act(this, Do::Up, window, cx),
                "right" => if let Some(i) = sel { if row(i).is_some_and(|r| r.kind == "folder" && !this.screens.files.open_dirs.contains(&r.value)) { return act(this, Do::Toggle(i), window, cx) } },
                "delete" => if let Some(i) = sel { return act(this, Do::Delete(i), window, cx) },
                "f2" => if let Some(i) = sel { return act(this, Do::Rename(i), window, cx) },
                "escape" => return act(this, Do::Cancel, window, cx),
                "find" => { if let (Some(f), Some(w)) = (this.screens.files.filter.clone(), window) { w.focus(&f.read(cx).focus_handle(cx)); } }
                _ => {}
            }
        }
    }
    cx.notify();
}

/// Save `url` (a hub path) as a file in the downloads folder (never over a file), through the window's downloads (dlbar.rs: streamed, resumed
/// after errors, any size). The status line says where it went.
pub fn download(this: &mut Backplane, url: String, name: String, zip: bool, cx: &mut Context<Backplane>) {
    if this.screens.attacher.target.is_none() { return say(this, trs("No hub address to download from"), cx) }
    if url.is_empty() { return say(this, trs("This entry cannot be downloaded"), cx) }
    let mut file = save_name(&name); if zip && !file.to_lowercase().ends_with(".zip") { file.push_str(".zip") }
    say(this, tf("gpui.b.files.downloading", &[("file", (&file).into())]), cx);
    this.download(url, file, super::dlbar::From::Files, cx);
}
/// A Files download ended: the status line and the metric scripts read (its English words).
pub fn download_done(this: &mut Backplane, r: &Result<(PathBuf, u64), String>, cx: &mut Context<Backplane>) {
    /* i18n-ok: the metric's English */ let (m, ok) = match r { Ok((p, n)) => (format!("Saved {} ({} bytes)", p.display(), n), true), Err(e) => (format!("Download failed: {e}"), false) };
    let said = match r { Ok((p, n)) => tf("gpui.b.files.saved", &[("path", p.display().to_string().into()), ("n", (*n).into())]), Err(e) => tf("gpui.b.files.download.failed", &[("why", trs(e).into())]) };
    this.m("files_download", json!({"ok": ok, "message": m, "path": r.as_ref().ok().map(|(p, _)| p.display().to_string()), "bytes": r.as_ref().ok().map(|x| x.1)})); say(this, said, cx);
}

fn upload(this: &mut Backplane, paths: Vec<PathBuf>, dir: &str, cx: &mut Context<Backplane>) {
    let thread = thread_id(this); let dir = dir.to_string();
    say(this, tf("gpui.b.files.uploading", &[("n", paths.len().into())]), cx);
    cx.spawn(async move |weak, cx| {
        let read = cx.background_executor().spawn(async move {
            use base64::Engine;
            paths.into_iter().map(|p| { let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if !plain_part(&name) { return Err(tf("gpui.b.files.odd.name", &[("name", (&name).into())])) }
                if let Some(why) = win_name_error(&name) { return Err(why) }
                let md = std::fs::metadata(&p).map_err(|e| e.to_string())?; if !md.is_file() { return Err(tf("gpui.b.files.not.a.file", &[("name", (&name).into())])) }
                if md.len() > 24 << 20 { return Err(tf("gpui.b.files.too.big", &[("name", (&name).into())])) }
                let b = std::fs::read(&p).map_err(|e| e.to_string())?; Ok((name, base64::engine::general_purpose::STANDARD.encode(b))) }).collect::<Vec<Result<(String, String), String>>>()
        }).await;
        let _ = weak.update(cx, |this, cx| {
            for r in read { match r {
                Ok((name, data)) => { let _ = this.tx.try_send(Command::Rpc("files.op".into(), Secret(json!({"thread": thread, "op":"write", "path": join(&dir, &name), "data": data})), "files-op")); }
                Err(e) => say(this, e, cx),
            } }
        });
    }).detach();
}

// ------------------------------------------------------------------ elements

fn small_btn(cx: &mut Context<Backplane>, light: bool, id: &str, icon: &'static str, label: &str, d: Do) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    viewer::tall(div().id(SharedString::from(id.to_string()))).gap_1().px_2().text_size(crate::scale::tpx(12.)).text_color(c("dim")).cursor_pointer().hover(|s| s.bg(c("raise")).text_color(c("text")))
        .child(crate::art::icon(icon, 13., c("dim"))).child(label.to_string()) // (the label comes in the language in force)
        .on_click(cx.listener(move |this, _, w, cx| act(this, d.clone(), Some(w), cx))).into_any_element()
}

/// `actions`: the viewer pane's own controls (screens::viewer), at the end of the page's bar.
pub fn files_page(cx: &mut Context<Backplane>, light: bool, files: &Value, ui: &FilesUi, actions: super::pane_header::Header) -> AnyElement {
    prof!("ui.viewer.files");
    let bar = super::pane_header::pane_header(light, actions.identity, files_tools(cx, files), actions.controls);
    files_body(cx, light, files, ui, Some(bar))
}

pub(super) fn files_tools(cx: &Context<Backplane>, files: &Value) -> Vec<super::pane_header::Tool> {
    use super::pane_header::{Press, button, command};
    let trail = viewer::crumbs(files);
    let mut up = button(cx, "fm-up", trs("Up"), Press::File(Do::Up));
    up.enabled = trail.len() > 1;
    up.icon = Some("arrow-up");
    let mut tools = vec![up];
    for (i, cr) in trail.iter().enumerate().filter(|_| trail.len() > 1) {
        tools.push(command(cx, format!("crumb-{i}"), cr.shown(), i + 1 == trail.len(), &cr.action, cr.value.clone()));
    }
    for (id, icon, label, action) in [
        ("fm-new", "folder-plus", t("gpui.b.files.new"), Do::NewFolder),
        ("fm-upload", "arrow-up", trs("Upload"), Do::PickUpload),
        ("fm-zip", "download", trs("Zip"), Do::DownloadDir),
    ] {
        let mut tool = button(cx, id, label, Press::File(action));
        tool.icon = Some(icon);
        tools.push(tool);
    }
    // the project's manufacturing outputs (the hub's `mfg`: the folder to go to, given while the project has one)
    if let Some(m) = mfg_of(files) {
        let mut tool = command(cx, "fm-mfg".to_string(), t("gpui.dl.manufacturing"), false, "fm-cd", m.to_string());
        tool.icon = Some("folder");
        tools.push(tool);
    }
    tools
}

pub(super) fn files_body(cx: &mut Context<Backplane>, light: bool, files: &Value, ui: &FilesUi, bar: Option<AnyElement>) -> AnyElement {
    if let Some(doc) = ui.inspect.binary.as_ref() {
        return inspect::binary_page(cx, light, doc, &ui.inspect.scroll, div().into_any_element());
    }
    let standalone = bar.is_some();
    let c = |n: &str| theme::color(light, n);
    let q = ui.filter.as_ref().map(|f| f.read(cx).content.to_string()).unwrap_or_default();
    let (rows, depth) = listing(viewer::file_rows(files), &ui.kids, &ui.open_dirs, ui.found.as_ref(), &q);
    let vis: Vec<usize> = (0..rows.len()).collect();
    let focus = ui.focus.clone();
    let mut col = div().size_full().flex().flex_col().relative();
    if let Some(f) = focus.clone() { col = col.track_focus(&f); }
    col = col.key_context("FilesPage").on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
        let k = e.keystroke.key.as_str();
        let typing = |this: &Backplane| this.screens.files.filter.as_ref().map_or(false, |f| f.read(cx).focus_handle(cx).is_focused(w)) || this.screens.files.name.as_ref().map_or(false, |f| f.read(cx).focus_handle(cx).is_focused(w));
        if typing(this) { if k == "escape" { act(this, Do::Cancel, Some(w), cx); if let Some(f) = &this.screens.files.focus { w.focus(f); } } else if k == "down" { if let Some(f) = &this.screens.files.focus { w.focus(f); } act(this, Do::Key("down".into()), Some(w), cx); } return; }
        let m = &e.keystroke.modifiers;
        let key = if (m.control || m.platform) && k == "f" { "find".to_string() } else if m.control || m.alt || m.platform { return } else { k.to_string() };
        act(this, Do::Key(key), Some(w), cx);
    }));
    col = col.children(bar);
    // filter + status line
    let filt = div().flex().items_center().gap_2().px_3().py_1().border_b_1().border_color(c("line")).child(crate::art::icon("search", 13., c("dim")))
        .child(div().flex_1().min_w_0().px_2().py_1().border_1().border_color(c("line")).bg(c("panel")).text_size(crate::scale::tpx(12.)).children(ui.filter.clone()))
        .child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(if q.trim().is_empty() { tf("gpui.b.files.items", &[("n", rows.len().into())]) } else { tf("gpui.b.files.of", &[("shown", vis.len().into()), ("n", rows.len().into())]) }));
    let filt = filt.when(!q.is_empty(), |d| d.child(div().id("files-clear").flex().size(px(24.)).justify_center().items_center()
        .cursor_pointer().hover(|s|s.bg(c("raise"))).tooltip(crate::keys::tip(&t("gpui.preview.clearsearch"),"",light))
        .child(crate::art::icon("x",14.,c("dim")))
        .on_click(cx.listener(|app,_,w,cx| {
            if let Some(f) = app.screens.files.filter.clone() {
                f.update(cx,|field,cx|field.set(String::new(),cx));
                w.focus(&f.read(cx).focus_handle(cx));
            }
        }))));
    col = col.child(filt);
    match &ui.mode {
        Mode::Rename(_) | Mode::NewFolder | Mode::NewFile => {
            col = col.child(div().flex().items_center().gap_2().px_3().py_1().border_b_1().border_color(c("line")).bg(c("raise")).text_size(crate::scale::tpx(12.))
                .child(match ui.mode { Mode::NewFolder => trs("New folder"), Mode::NewFile => trs("New file"), _ => trs("Rename to") })
                .child(div().flex_1().min_w_0().px_2().py_1().border_1().border_color(c("accent")).bg(c("view")).children(ui.name.clone()))
                .child(small_btn(cx, light, "fm-name-ok", "plus", &trs("OK"), Do::Key("name-ok".into())))
                .child(small_btn(cx, light, "fm-name-cancel", "x", &trs("Cancel"), Do::Cancel)));
        }
        Mode::Delete(p) => {
            col = col.child(div().flex().items_center().gap_2().px_3().py_1().border_b_1().border_color(c("line")).bg(c("raise")).text_size(crate::scale::tpx(12.)).child(div().flex_1().min_w_0().child(tf("gpui.b.files.delete.ask", &[("path", p.into())])))
                .child(small_btn(cx, light, "fm-del-yes", "trash", &trs("Move to Trash"), Do::ConfirmDelete)).child(small_btn(cx, light, "fm-del-no", "x", &trs("Keep"), Do::Cancel)));
        }
        Mode::Browse => {}
    }
    if !ui.status.is_empty() { col = col.child(div().px_3().py_1().text_size(crate::scale::tpx(11.)).text_color(c("dim")).border_b_1().border_color(c("line")).child(ui.status.clone())); }
    // the rows: their own scroll pane
    let mut list = div().id("files-list").flex_1().min_h_0().overflow_y_scroll().track_scroll(&ui.scroll).flex().flex_col();
    for (n, &k) in vis.iter().take(MAX_ROWS).enumerate() {
        let r = &rows[k];
        let (ic, tok) = glyph(&r.kind);
        let on = ui.sel == Some(n);
        let (a_open, has_open) = (n, !r.action.is_empty() || crate::viewers::solidcraft_pane::is_cad_file(&r.value) || crate::viewers::solidcraft_pane::is_cad_file(&r.label));
        let (d, is_dir) = (depth.get(k).copied().unwrap_or(0) as f32, r.kind == "folder");
        let opened = is_dir && ui.open_dirs.contains(&r.value);
        let searching = !q.trim().is_empty();
        let row_el = div().id(SharedString::from(format!("file-{n}"))).flex().items_center().gap_2().pr_3().pl(px(8. + d * 16.)).py_1().cursor_pointer().hover(|s| s.bg(c("raise"))).border_l_2().border_color(if on { c("accent") } else { gpui::Rgba { a: 0., ..c("accent") } }).when(on, |d| d.bg(c("raise"))) /* every row keeps the bar's 2 px, so the picked one does not move */
            .child(div().flex_none().w(px(14.)).when(is_dir && !searching, |x| x.child(crate::art::icon(if opened { "chevron-down" } else { "chevron-right" }, 12., c("dim")))))
            .child(crate::art::icon(ic, 15., c(tok)))
            .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_color(c(if has_open || r.kind == "folder" { "text" } else { "dim" })).child(r.label.clone()))
            .children(ui.git.get(r.value.trim_end_matches('/')).map(|b| { let (tok, tip) = git_badge(b); div().flex_none().w(crate::scale::tpx(14.)).text_size(crate::scale::tpx(11.)).font_weight(FontWeight::BOLD).text_color(c(tok)).child(if b == "?" { "U".to_string() } else { b.clone() }).id(SharedString::from(format!("git-{n}"))).tooltip(crate::keys::tip_raw(&tip, "", light)) }))
            .when(!on || ui.remote, |d|d.child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(trs(&r.detail))))
            .when(on && !ui.remote, |d| {
                let rel = r.value.clone();
                let root = ui.drag_root.clone();
                d.child(editor_button(cx,light,rel.clone(),1,1,true)).child(div().id(("fm-quick-reveal",n)).px_2().flex().items_center().cursor_pointer()
                    .tooltip(crate::keys::tip(&trs(reveal_label()),"",light)).hover(|s|s.text_color(c("accent")))
                    .child(crate::art::icon("folder",15.,c("accent")))
                    .on_click(cx.listener(move |app,_,_,cx| {
                        cx.stop_propagation();
                        if app.screens.files.remote || root != app.screens.files.drag_root { return }
                        let p = json!({"path":rel, "how":"reveal", "thread":thread_id(app)});
                        let _ = app.tx.try_send(Command::Rpc("files.reveal".into(), Secret(p), "files-reveal"));
                    })))
            })
            .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                // a folder: one press opens or closes it in place, two enter it; a file: one press picks it, two (or a press on the picked one) open it
                if is_dir && !searching { if e.click_count() >= 2 { act(this, Do::Open(a_open), Some(w), cx) } else { act(this, Do::Toggle(a_open), Some(w), cx) } }
                else if e.click_count() >= 2 || this.screens.files.sel == Some(a_open) { act(this, Do::Open(a_open), Some(w), cx) } else { act(this, Do::Select(a_open), Some(w), cx) } }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, w, cx| { this.screens.files.sel = Some(a_open); this.screens.files.menu = Some((a_open, e.position)); if let Some(f) = &this.screens.files.focus { w.focus(f); } cx.notify(); }));
        // drag a row out to another app as the file itself (Participant #1's verified XDND source on X11, AppKit's dragging session on
        // macOS, the Shell's IDataObject/SHDoDragDrop on Windows): only a file of this machine's project (`localRoot`), never a linked one's
        let local = files["localRoot"].as_str().map(std::path::Path::new).filter(|root| !ui.remote && root.is_absolute() && !r.value.is_empty()
            && std::path::Path::new(&r.value).components().all(|p| matches!(p, std::path::Component::Normal(_))));
        let row_el = match local.and_then(|root| root.to_str()) {
            Some(root) => {
                let root = root.to_owned();
                row_el.on_drag(std::path::Path::new(&root).join(&r.value), move |path, _, window, cx| {
                    // Check at the start of the drag, not on every row while scrolling.
                    if let Some(abs) = path.to_str().and_then(|p| drag_path(&root,p)) {
                        drag::start(&abs, window, cx);
                    }
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    cx.new(|_| drag::Ghost(name))
                })
            }
            None => row_el,
        };
        list = list.child(row_el);
    }
    if rows.len() > MAX_ROWS { list = list.child(div().px_3().py_1().text_color(c("dim")).child(tf("gpui.b.files.more", &[("n", (rows.len() - MAX_ROWS).into())]))); }
    if vis.is_empty() { list = list.child(div().px_3().py_2().text_color(c("dim")).child(if files["ready"] == false { trs("Loading…") } else if !files["error"].as_str().unwrap_or("").is_empty() { trs(files["error"].as_str().unwrap_or("")) } else if rows.is_empty() { trs("Empty folder. Drop files here to upload.") } else { trs("Nothing matches") })); }
    list = list.on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| { this.m("files_drop", json!({"paths": paths.paths().iter().map(|p| p.display().to_string()).collect::<Vec<_>>()})); act(this, Do::Upload(paths.paths().to_vec()), None, cx) }));
    let list = if standalone { super::viewer::main_body(list) } else { list };
    col = col.child(div().flex_1().min_h_0().relative().flex().flex_col().child(list).child(super::scrollbar::bar("files-list", super::scrollbar::Src::Handle(ui.scroll.clone()), light)));
    if let Some((i, pos)) = ui.menu {
        if let Some(r) = vis.get(i).and_then(|&k| rows.get(k)) {
            let items = menu_items_on(r, ui.far);
            let menu = div().id("fm-menu").occlude().min_w(px(230.)).py_1().border_1().border_color(c("line")).bg(c("view")).shadow_md().text_size(crate::scale::tpx(12.))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| { this.screens.files.menu = None; cx.notify(); }))
                .children(items.into_iter().enumerate().map(|(n, (id, label, key, on))| {
                    if id == "sep" { return div().my_1().h(px(1.)).bg(c("line")).into_any_element() }
                    let hint = if !on && ui.far { trs("remote") } else { key.to_string() }; // i18n-ok: a key's name
                    let item = div().id(SharedString::from(format!("fm-menu-{id}-{n}"))).flex().items_center().gap_4().px_3().py_1()
                        .text_color(c(if !on { "faint" } else if id == "delete" { "bad" } else { "text" }))
                        .child(div().flex_1().child(trs(label))).child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(hint));
                    if !on { return item.into_any_element() }
                    item.cursor_pointer().hover(|s| s.bg(c("raise")))
                        .on_click(cx.listener(move |this, _, w, cx| { let d = match id { "open" => Do::Open(i), "download" => Do::Download(i), "rename" => Do::Rename(i), "copy" => Do::Copy(i), "copy-abs" => Do::CopyAbs(i), "editor" => Do::Editor(i), "reveal" => Do::Reveal(i, false), "open-default" => Do::Reveal(i, true), "duplicate" => Do::Duplicate(i), "new-file" => Do::NewFile, "new-folder" => Do::NewFolder, _ => Do::Delete(i) }; act(this, d, Some(w), cx) })).into_any_element()
                }));
            col = col.child(deferred(anchored().position(pos).snap_to_window_with_margin(px(8.)).child(menu)).with_priority(2));
        }
    }
    col.into_any_element()
}

/// GPUI adds the suffix only on overflow. Keep the revision and extension, and let the tools wrap before the name disappears.
fn preview_name(file: &Value, light: bool) -> Stateful<Div> {
    use unicode_segmentation::UnicodeSegmentation;
    let name = file["name"].as_str().unwrap_or("");
    let tip = match file["rel"].as_str().and_then(|p| p.rsplit_once('/')) {
        Some((dir, _)) => format!("{dir}/\n{name}"),
        None => name.to_string(),
    };
    // Prefer a whole trailing token (e.g. " D02.pdf") within the last eight to ten graphemes.
    let mut tail = name;
    for (n, (at, ch)) in name.grapheme_indices(true).rev().take(10).enumerate() {
        tail = &name[at..];
        if n >= 7 && matches!(ch, " " | "-" | "_") { break }
    }
    div().id("fm-preview-name").flex_1().min_w(crate::scale::tpx(108.)).overflow_hidden().whitespace_nowrap()
        .text_size(crate::scale::tpx(12.)).text_overflow(TextOverflow::Truncate(format!("…{tail}").into()))
        .tooltip(crate::keys::tip_raw(&tip, "", light)).child(name.to_string())
}

// Clamp the column on the horizontal flex axis before measuring its children.
// With max_w on a column directly under the scroll pane, Taffy measures text
// at the pane width, then wraps at 860px without reserving the additional lines.
pub(super) fn markdown_page() -> Div { div().w_full().min_w_0().flex().items_start() }
pub(super) fn markdown_column() -> Div {
    div().w_full().min_w_0().max_w(px(860.)).flex().flex_col().gap_3().p_4()
}

/// An image, PDF or text file the hub opened from the Files tab: a bar (Back, name, Download) over the preview.
pub fn preview_page(cx: &mut Context<Backplane>, reg: &super::timeline::Reg, parsed: &mut super::timeline::ParseCache, light: bool, open: &str, viewer: &Value, ui: &FilesUi, media: &super::media_copy::State, images: &super::images::Images, target: Option<&Target>, actions: AnyElement) -> AnyElement {
    prof!("ui.viewer.preview");
    let c = |n: &str| theme::color(light, n);
    let url = viewer["file"]["url"].as_str().unwrap_or("").to_string();
    let rel = viewer["file"]["rel"].as_str().unwrap_or("").to_owned();
    let far = ui.remote;
    let preview = div().size_full().flex().flex_col().on_mouse_down(MouseButton::Right,
        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
            use super::ctxmenu::*;
            if rel.is_empty() || this.data["thread"]["viewer"]["file"]["rel"] != rel { return }
            let mut items = vec![];
            let identity = json!([this.data["thread"]["id"],rel]).to_string();
            if !far && !thread_id(this).contains('~') {
                items.push(item(reveal_label(), PREVIEW_REVEAL, &identity, false)); // i18n-ok: translated menu
                items.push(item("Open with Default App", PREVIEW_OPEN, &identity, false)); // i18n-ok: translated menu
            }
            items.push(item("Copy Relative Path", LOCAL_COPY, &rel, false)); // i18n-ok: translated menu
            // Preserve a text selection's Copy action when the selection
            // also handled this right click.
            if let Some(menu) = this.screens.ctx.as_ref().filter(|m|m.at == e.position && m.probe == "ctx") {
                items.splice(0..0, menu.items.iter().cloned());
            }
            this.ctx_open(e.position, items, cx);
            if let Some(menu) = &mut this.screens.ctx { menu.probe = "preview"; }
            cx.stop_propagation();
        }));
    let mut name = preview_name(&viewer["file"], light);
    if !ui.drag_root.is_empty() {
        let root = ui.drag_root.clone();
        let path = viewer["file"]["rel"].as_str().unwrap_or("").to_owned();
        name = name.on_drag(path, move |p,_,window,cx| {
            if let Some(abs) = drag_path(&root,p) { drag::start(&abs,window,cx); }
            cx.new(|_| drag::Ghost(p.clone()))
        });
    }
    let mut bar = viewer::bar_wrap(light)
        .child(small_btn(cx, light, "fm-back", "chevron-left", &trs("Files"), Do::Back))
        .child(name);
    if let Some(rel) = viewer["file"]["rel"].as_str().filter(|s|!s.is_empty()) {
        let name = rel.rsplit(['/', '\\']).next().unwrap_or(rel);
        bar = bar.child(super::media_copy::actions(cx, light, media, format!("preview-{rel}"), rel.to_owned(), name.to_owned(), true));
        bar = bar.child(super::copyable::button(light,format!("preview-path-{rel}"),rel.to_owned(),
            super::copyable::Opts{word:false,always:true},cx).tooltip(crate::keys::tip(&t("gpui.preview.copypath"),"",light)));
    }
    let pdf_key;
    let raster = match open {
        "image" if !url.is_empty() => Some((url.as_str(), images.get(target, &url))),
        "pdf" if ui.pdf.err.is_empty() && !ui.pdf.png.is_empty() => {
            pdf_key = ui.pdf.image_key();
            Some((pdf_key.as_str(), ui.pdf.image(images, &pdf_key)))
        }
        _ => None,
    };
    if matches!(open, "image" | "pdf") {
        bar = bar.child(ui.preview.tools(cx, light, matches!(&raster, Some((_, Slot::Ready(_))))));
    }
    if open == "pdf" && ui.pdf.show_navigation() {
        let (prev, next) = (ui.pdf.adjacent(-1), ui.pdf.adjacent(1));
        let pages = div().flex_none().flex().items_center().gap(px(2.)).whitespace_nowrap()
            .child(viewer::tall(div().id("pdf-prev")).px(px(5.)).cursor_pointer().hover(|s| s.bg(c("raise"))).when(prev.is_none(), |d| d.opacity(0.35))
                .child(crate::art::icon("chevron-left", 14., c("dim")))
                .on_click(cx.listener(move |this, _, _, cx| { if let Some(page) = prev { ask_pdf(this, page); cx.notify(); } })))
            .child(div().px_1().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(format!("{} / {}", ui.pdf.page, ui.pdf.pages)))
            .child(viewer::tall(div().id("pdf-next")).px(px(5.)).cursor_pointer().hover(|s| s.bg(c("raise"))).when(next.is_none(), |d| d.opacity(0.35))
                .child(crate::art::icon("chevron-right", 14., c("dim")))
                .on_click(cx.listener(move |this, _, _, cx| { if let Some(page) = next { ask_pdf(this, page); cx.notify(); } })));
        bar = bar.child(pages);
    }
    let doc_ok = open == "text" && ui.doc.is_some();
    let rel_name = viewer["file"]["rel"].as_str().unwrap_or("");
    let is_json_doc = doc_ok && inspect::is_json(rel_name);
    if is_json_doc {
        bar = bar.child(inspect::mode_toggle(cx, light, ui.inspect.structured));
    }
    if doc_ok { if let Some(d) = ui.doc.as_ref() { for t in super::codeedit::tools(cx, light, d, ui.far) { bar = bar.child(t); } } }
    let bar = bar.child(actions);
    let failure = |why:&str| {
        let path = viewer["file"]["rel"].as_str().unwrap_or("").to_string();
        let wanted = url.clone();
        let file = viewer["file"]["name"].as_str().unwrap_or(&path).to_string();
        div().flex().flex_col().items_start().p_3().gap_2().text_color(c("bad"))
            .child(tf("gpui.preview.failed",&[("file",file.into())]))
            .when(!why.is_empty(),|d|d.child(trs(why)))
            .child(viewer::tall(div().id("preview-retry")).px_3().cursor_pointer()
                .text_color(c("text")).bg(c("raise")).hover(|s|s.bg(c("panel"))).child(trs("Retry"))
                .on_click(cx.listener(move |app,_,_,cx| {
                    let viewer = &app.data["thread"]["viewer"];
                    if viewer["file"]["url"].as_str().unwrap_or("") != wanted ||
                        viewer["file"]["rel"].as_str().unwrap_or("") != path { return }
                    if wanted.is_empty() {
                        if !path.is_empty() { app.go("fm-open",path.clone(),cx); }
                    } else if viewer["open"] == "pdf" {
                        app.screens.files.pdf.asked = false;
                        ask_pdf(app,app.screens.files.pdf.page.max(1));
                    } else if viewer["open"] == "image" {
                        app.screens.images.retry_failed(&wanted);
                        let _ = app.screens.images.get(app.screens.attacher.target.as_ref(),&wanted);
                    } else { fetch_text(app,wanted.clone(),cx); }
                    cx.notify();
                }))).into_any_element()
    };
    if let Some(why) = viewer["file"]["error"].as_str().filter(|s| !s.is_empty()) {
        return preview.child(bar).child(failure(why)).into_any_element();
    }
    if viewer["file"]["loading"] == true {
        return preview.child(bar).child(trs("Loading…")).into_any_element();
    }
    if let Some((key, slot)) = raster {
        if matches!(slot,Slot::Failed) { return preview.child(bar).child(failure("")).into_any_element() }
        let body = ui.preview.body(cx, light, images, key, slot);
        return preview.child(bar).child(body).into_any_element();
    }
    let body: AnyElement = match open {
        "text" if doc_ok => {
            let d = ui.doc.as_ref().unwrap();
            if is_json_doc && ui.inspect.structured && matches!(d.load, super::codeedit::Load::Ready) {
                let text = d.ed.read(cx).content.to_string();
                let body = inspect::json_view(cx, light, &text, &ui.inspect.collapsed, &ui.inspect.scroll);
                return preview.child(bar).child(div().flex_1().min_h_0().child(body)).into_any_element();
            }
            let rendered = (d.view == super::codeedit::View::Rendered && viewer["file"]["blocks"].as_array().map_or(false, |b| !b.is_empty())).then(|| {
                let blocks = viewer["file"]["blocks"].as_array().map(Vec::as_slice).unwrap_or_default();
                let parsed = parsed.doc(&format!("doc:file:{url}"), blocks);
                let doc = super::timeline::Doc { imgs: images, target };
                div().id("fm-md").size_full().overflow_y_scroll().track_scroll(&ui.preview_scroll).child(markdown_page().child(markdown_column().text_size(crate::scale::tpx(14.))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, e, w, cx| this.doc_down(e, w, cx)))
                    .on_mouse_move(cx.listener(|this, e, _, cx| this.doc_move(e, cx)))
                    .children(super::timeline::doc_blocks(cx, reg, light, &parsed, "file", &doc)))).into_any_element()
            });
            return preview.child(bar).child(div().flex_1().min_h_0().child(super::codeedit::body(cx, light, d, rendered))).into_any_element();
        }
        "pdf" if !ui.pdf.err.is_empty() => failure(&ui.pdf.err),
        "pdf" if ui.pdf.png.is_empty() => div().p_3().text_color(c("dim")).child(trs("Drawing the page…")).into_any_element(),
        _ if viewer["file"]["blocks"].as_array().map_or(false, |b| !b.is_empty()) => {
            // a Markdown note: the hub sent its nodes, drawn as the chat draws a reply
            let blocks = viewer["file"]["blocks"].as_array().map(Vec::as_slice).unwrap_or_default();
            let parsed = parsed.doc(&format!("doc:file:{url}"), blocks);
            let doc = super::timeline::Doc { imgs: images, target };
            div().flex().flex_col().gap_3().p_3().text_size(crate::scale::tpx(14.))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, e, w, cx| this.doc_down(e, w, cx)))
                .on_mouse_down(MouseButton::Right, cx.listener(|this, e, w, cx| this.doc_down(e, w, cx)))
                .on_mouse_move(cx.listener(|this, e, _, cx| this.doc_move(e, cx)))
                .children(super::timeline::doc_blocks(cx, reg, light, &parsed, "file", &doc)).into_any_element()
        }
        _ => match ui.texts.get(&url) {
            Some(Text::Ready(t)) => text_block(cx, reg, light, t),
            Some(Text::Failed(e)) => failure(e),
            _ => div().p_3().text_color(c("dim")).child(trs("Loading…")).into_any_element(),
        },
    };
    preview.child(bar).child(div().flex_1().min_h_0().relative().flex().flex_col()
        .child(super::viewer::main_body(div().id("fm-preview")).track_scroll(&ui.preview_scroll).flex_1().min_h_0().overflow_y_scroll().child(body))
        .child(super::scrollbar::bar("fm-preview", super::scrollbar::Src::Handle(ui.preview_scroll.clone()), light))).into_any_element()
}

/// Selectable text in the mono font for plain-text file previews.
fn text_block(cx: &mut Context<Backplane>, reg: &super::timeline::Reg, light: bool, t: &str) -> AnyElement {
    let body = t.lines().take(5000).collect::<Vec<_>>().join("\n");
    let spans = vec![super::md::Span { text: body, style: Default::default() }];
    div().flex().flex_col().p_3().text_size(crate::scale::tpx(12.))
        .on_mouse_down(MouseButton::Left, cx.listener(|this, e, w, cx| this.doc_down(e, w, cx)))
        .on_mouse_down(MouseButton::Right, cx.listener(|this, e, w, cx| this.doc_down(e, w, cx)))
        .on_mouse_move(cx.listener(|this, e, _, cx| this.doc_move(e, cx)))
        .child(super::timeline::text(reg, light, spans, super::timeline::Kind::Code))
        .into_any_element()
}

/// A script step `files`: "select:N", "open:N", "key:down", "filter:text", "new:name", "rename:N:name", "delete:N", "confirm_delete", "menu:N", "upload:PATH",
/// "download:N" (a row's index or its name), "zip", "copy:N", "up", "back", "cancel". N counts the visible rows.
pub fn script(this: &mut Backplane, spec: &str, cx: &mut Context<Backplane>) -> Result<(), String> {
    let (cmd, arg) = spec.split_once(':').unwrap_or((spec, ""));
    let idx = |a: &str, this: &Backplane, cx: &App| -> Result<usize, String> {
        if let Ok(n) = a.parse::<usize>() { return Ok(n) }
        let (rows, _, _) = rows_now(this, cx); let vis: Vec<usize> = (0..rows.len()).collect();
        /* i18n-ok: a script step's error, for the e2e driver */ vis.iter().position(|&k| rows[k].label == a).ok_or_else(|| format!("no row named {a}"))
    };
    match cmd {
        "select" => { let i = idx(arg, this, cx)?; act(this, Do::Select(i), None, cx) }
        "expand" => { let i = idx(arg, this, cx)?; act(this, Do::Toggle(i), None, cx) }
        "open" => { let i = idx(arg, this, cx)?; act(this, Do::Open(i), None, cx) }
        "key" => act(this, Do::Key(arg.to_string()), None, cx),
        /* i18n-ok: a script step's error */ "filter" => { let f = this.screens.files.filter.clone().ok_or("no filter field")?; f.update(cx, |i, cx| i.set(arg.to_string(), cx)); this.screens.files.sel = None; cx.notify() }
        /* i18n-ok: a script step's error */ "new" => { act(this, Do::NewFolder, None, cx); let n = this.screens.files.name.clone().ok_or("no name field")?; n.update(cx, |i, cx| i.set(arg.to_string(), cx)); commit_name(this, cx) }
        /* i18n-ok: a script step's error */ "rename" => { let (a, to) = arg.split_once(':').ok_or("rename:N:name")?; let i = idx(a, this, cx)?; act(this, Do::Rename(i), None, cx); let n = this.screens.files.name.clone().ok_or("no name field")?; n.update(cx, |x, cx| x.set(to.to_string(), cx)); commit_name(this, cx) }
        "delete" => { let i = idx(arg, this, cx)?; act(this, Do::Delete(i), None, cx) }
        "confirm_delete" => act(this, Do::ConfirmDelete, None, cx),
        "menu" => { let i = idx(arg, this, cx)?; /* at the row, as a right-click on it would: the list starts about 120 px down the pane, rows 28 px apart */ this.screens.files.menu = Some((i, point(px(960.), px(132. + 28. * i as f32)))); this.screens.files.sel = Some(i); cx.notify() }
        "upload" => act(this, Do::Upload(vec![PathBuf::from(arg)]), None, cx),
        "download" => { let i = idx(arg, this, cx)?; act(this, Do::Download(i), None, cx) }
        "zip" => act(this, Do::DownloadDir, None, cx),
        "copy" => { let i = idx(arg, this, cx)?; act(this, Do::Copy(i), None, cx) }
        /* i18n-ok: a script step's error */ "shot" => { let mut c = std::process::Command::new("import"); crate::launch::no_window(&mut c); let out = c.args(["-window", "root", arg]).status().map_err(|e| e.to_string())?; if !out.success() { return Err("import failed".into()) } }
        "up" => act(this, Do::Up, None, cx),
        "back" => act(this, Do::Back, None, cx),
        "cancel" => act(this, Do::Cancel, None, cx),
        "doc" => return super::codeedit::script(this, arg, cx),
        "video" => { let (c2, a2) = arg.split_once(':').unwrap_or((arg, "")); match c2 { "play" => video::play(this, true, cx), "pause" => video::play(this, false, cx), "seek" => video::seek(this, a2.parse().unwrap_or(0.), cx), "close" => video::close(this, cx), /* i18n-ok: a script step's error */ _ => return Err(format!("unknown video step {c2}")) } }
        /* i18n-ok: a script step's error */ _ => return Err(format!("unknown files step {cmd}")),
    }
    Ok(())
}

/// Format an image's dimensions and byte size for the GPUI preview header (`420 × 260 px · 2 KB`).
pub fn image_meta_line(dims: Option<(u32, u32)>, bytes: u64) -> String {
    let sz = if bytes == 0 {
        String::new()
    } else if bytes < 1024 {
        format!("{bytes} B") // i18n-ok: byte unit
    } else if bytes < 1024 * 1024 {
        format!("{} KB", (bytes + 512) / 1024) // i18n-ok: kilobyte unit
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0)) // i18n-ok: megabyte unit
    };
    match (dims, sz.is_empty()) {
        (Some((w, h)), false) => format!("{w} × {h} px · {sz}"), // i18n-ok: pixel dimensions and byte unit
        (Some((w, h)), true) => format!("{w} × {h} px"), // i18n-ok: pixel dimensions
        (None, false) => sz,
        (None, true) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[cfg(unix)]
    #[test]
    fn a_drag_cannot_follow_a_project_symlink_outside_the_checkout() {
        let root = crate::tmp::dir("bp-drag");
        let folder = root.join("project");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(root.join("private"), "outside").unwrap();
        std::os::unix::fs::symlink("../private", folder.join("link")).unwrap();
        assert_eq!(drag_path(folder.to_str().unwrap(), "link"), None);
    }
    #[test]
    fn drag_exports_only_existing_paths_in_the_checkout() {
        let dir = env!("CARGO_MANIFEST_DIR");
        assert_eq!(drag_path(dir, &super::super::linkroute::bare("Cargo.toml:23")),Some(PathBuf::from(dir).join("Cargo.toml")));
        assert_eq!(drag_path(dir, "../host/Cargo.toml"),None);
        assert_eq!(drag_path("", "/etc/hosts"),None);
        assert_eq!(drag_path(dir, "/etc/hosts"),None);
    }

    fn row(l: &str, k: &str) -> FileRow { FileRow { label: l.into(), action: if k == "folder" { "fm-cd".into() } else { "fm-open".into() }, value: l.into(), detail: String::new(), kind: k.into(), down: format!("/files/get?thread=t&path={l}"), } }
    #[test] fn the_filter_keeps_names_that_contain_the_text_in_any_case() {
        let rs = vec![row("Alpha.txt", "text"), row("beta", "folder"), row("gamma.kicad_pcb", "board")];
        assert_eq!(visible(&rs, ""), vec![0, 1, 2]); assert_eq!(visible(&rs, "A"), vec![0, 1, 2]); assert_eq!(visible(&rs, " KICAD "), vec![2]); assert_eq!(visible(&rs, "zzz"), Vec::<usize>::new());
    }
    #[test] fn arrow_keys_stay_inside_the_list() {
        assert_eq!(step(None, 3, "down"), Some(0)); assert_eq!(step(None, 3, "up"), Some(2)); assert_eq!(step(Some(2), 3, "down"), Some(2)); assert_eq!(step(Some(0), 3, "up"), Some(0));
        assert_eq!(step(Some(1), 5, "end"), Some(4)); assert_eq!(step(Some(4), 5, "home"), Some(0)); assert_eq!(step(Some(1), 50, "pagedown"), Some(11)); assert_eq!(step(Some(3), 50, "pageup"), Some(0));
        assert_eq!(step(Some(1), 0, "down"), None); assert_eq!(step(Some(9), 3, "x"), Some(2)); assert_eq!(step(None, 3, "x"), None);
    }
    #[test] fn names_follow_the_hubs_rule() {
        for n in ["a", "my file.txt", "x.kicad_pcb", "auxiliary.kicad_sch", "console.rs", "com10.txt"] { assert!(valid_name(n), "{n}") }
        for n in ["", ".", "..", ".env", "a/b", "a\\b", "a\tb", "a\nb"] { assert!(!valid_name(n), "{n:?}") }
        for n in ["aux.kicad_sch", "AUX", "con.tar.gz", "COM1.sch", "lpt9", "com0.txt", "com\u{00B9}.sch", "lpt\u{00B3}", "aux.", "aux .kicad_sch", "board.", "notes "] {
            assert!(!valid_name(n), "{n:?}");
            let why = win_name_error(n).unwrap_or_else(|| panic!("expected win_name_error for {n:?}"));
            assert!(why.contains(n) && why.contains("Windows"), "{n:?} -> {why}");
        }
        assert!(!valid_name(&"x".repeat(256)));
    }
    #[test] fn manufacturing_is_offered_only_while_the_hub_says_so() {
        assert_eq!(mfg_of(&serde_json::json!({"mfg": "mfg"})), Some("mfg")); assert_eq!(mfg_of(&serde_json::json!({"mfg": ""})), None); assert_eq!(mfg_of(&Value::Null), None);
    }
    #[test] fn the_folder_on_show_is_the_last_crumb() {
        let f: Value = serde_json::from_str(r#"{"trail":[{"label":"p","action":"fm-cd","value":""},{"label":"docs","action":"fm-cd","value":"docs"},{"label":"sub","action":"fm-cd","value":"docs/sub"}]}"#).unwrap();
        assert_eq!(cur_dir(&f), "docs/sub"); assert_eq!(cur_dir(&Value::Null), ""); assert_eq!(join("docs/sub", "a"), "docs/sub/a"); assert_eq!(join("", "a"), "a");
    }
    #[test] fn kinds_have_their_icons_and_menus_their_items() {
        assert_eq!(glyph("folder").0, "folder"); assert_eq!(glyph("board").0, "circuit-board"); assert_eq!(glyph("schematic").0, "cpu"); assert_eq!(glyph("3d").0, "box"); assert_eq!(glyph("image").0, "image"); assert_eq!(glyph("pdf").0, "file-text"); assert_eq!(glyph("").0, "file");
        let m: Vec<_> = menu_items(&row("d", "folder")).into_iter().map(|x| x.0).collect();
        assert_eq!(m, ["open", "reveal", "download", "copy-abs", "copy", "new-file", "new-folder", "rename", "duplicate", "delete"], "grouped as the Web's menu");
        // a linked machine's row: Reveal and Open with Default App stay, greyed (labelled remote); no absolute path here
        let far = menu_items_on(&row("f.txt", "text"), true);
        assert!(far.iter().any(|x| x.0 == "reveal" && !x.3) && far.iter().any(|x| x.0 == "open-default" && !x.3) && !far.iter().any(|x| x.0 == "copy-abs"));
        assert_eq!(far.iter().filter(|x| x.0 == "sep").count(), 4, "four groups separated");
        let mut r = row("f", "text"); r.action.clear(); r.down.clear(); let m: Vec<_> = menu_items(&r).into_iter().map(|x| x.0).collect();
        assert_eq!(m, ["editor", "reveal", "open-default", "copy-abs", "copy", "new-file", "new-folder", "rename", "duplicate", "delete"]);
        assert_eq!(menu_items(&r).last().unwrap().1, "Move to Trash");
        assert_eq!(menu_items(&row("d", "folder"))[2].1, "Download as Zip");
        assert_eq!(menu_items(&row("case.step", "mech"))[0], ("open", "Open in SolidCraft"));
        let mut sc = row("part.sc", "mech"); sc.action.clear();
        assert_eq!(menu_items(&sc)[0], ("open", "Open in SolidCraft"));
    }
    #[test] fn the_tree_nests_open_folders_and_the_filter_searches_the_whole_project() {
        let rs = vec![row("docs", "folder"), row("mfg", "folder"), row("README.md", "text")];
        let mut kids = HashMap::new(); kids.insert("docs".to_string(), vec![{ let mut r = row("a.txt", "text"); r.value = "docs/a.txt".into(); r }, { let mut r = row("deep", "folder"); r.value = "docs/deep".into(); r }]);
        let mut open = HashSet::new();
        assert_eq!(listing(rs.clone(), &kids, &open, None, "").1, vec![0, 0, 0], "closed: the folder's own rows");
        open.insert("docs".to_string());
        let (r, d) = listing(rs.clone(), &kids, &open, None, ""); assert_eq!(r.iter().map(|x| x.value.as_str()).collect::<Vec<_>>(), ["docs", "docs/a.txt", "docs/deep", "mfg", "README.md"]); assert_eq!(d, vec![0, 1, 1, 0, 0]);
        let found: Vec<FileRow> = ["mfg/bom.csv", "firmware/src/motor.rs", "docs/bom-notes.md", "boards/main/bom_old.txt"].iter().map(|p| { let mut r = row(p.rsplit('/').next().unwrap(), "text"); r.value = p.to_string(); r }).collect();
        let (r, d) = listing(rs.clone(), &kids, &open, Some(&found), "bom"); assert_eq!(r.iter().map(|x| x.value.as_str()).collect::<Vec<_>>(), ["mfg/bom.csv", "boards/main/bom_old.txt", "docs/bom-notes.md"], "the name holding it first, the shorter name first"); assert!(d.iter().all(|&x| x == 0));
        assert_eq!(listing(rs, &kids, &open, Some(&found), "mtrrs").0[0].value, "firmware/src/motor.rs", "letters in order find a path");
        assert!(fuzzy_score("a/b.rs", "zz").is_none()); assert!(fuzzy_score("x/bom.csv", "bom") > fuzzy_score("bom/x.csv", "bom"));
    }
    #[test] fn a_folder_the_hub_would_not_list_closes_and_says_why() {
        // F2: a refused `files.tree` left the folder open with no rows and no word; it closes, the others stay as they were
        let mut u = FilesUi::default();
        for d in ["mech", "docs", "docs/deep"] { u.open_dirs.insert(d.into()); }
        u.kids.insert("docs".into(), vec![row("a.txt", "text")]);
        let why = tree_refused(&mut u, &serde_json::json!({"error": "that folder is not in this project", "path": "mech"}));
        assert_eq!(why, "that folder is not in this project");
        assert!(!u.open_dirs.contains("mech") && u.open_dirs.contains("docs") && u.open_dirs.contains("docs/deep"));
        // no folder named: those still waiting for rows close, and the words are never empty
        let why = tree_refused(&mut u, &serde_json::json!({"error": ""}));
        assert_eq!(why, "That folder could not be listed");
        assert_eq!(u.open_dirs.iter().collect::<Vec<_>>(), [&"docs".to_string()]);
    }
    #[test] fn a_pdfs_path_comes_back_out_of_its_url() {
        assert_eq!(path_of_url("/img?path=%2Fhome%2Fh%2Fa%20b.pdf"), "/home/h/a b.pdf"); assert_eq!(path_of_url("/img?path=/x/y.pdf&z=1"), "/x/y.pdf"); assert_eq!(path_of_url("/nothing"), "");
    }
    #[test] fn pdf_page_requests_and_hub_results_go_from_one_to_two_and_back() {
        let mut pdf = Pdf::default();
        let mut thread = open_pdf(&mut pdf, "http://a.invalid:80", 1);
        thread["viewer"]["file"]["url"] = json!("/img?path=%2Fdocs%2Ftwo%20sheets.pdf");
        pdf.show(&thread);
        let images = crate::screens::images::Images::recording();
        let first = json!({"pdfPath":"/docs/two sheets.pdf","pdfPage":"1","pdfPng":"/pdf/1.png","pdfPages":"2"});
        let second = json!({"pdfPath":"/docs/two sheets.pdf","pdfPage":"2","pdfPng":"/pdf/2.png","pdfPages":"2"});
        for (page, result, png) in [(1, &first, "/pdf/1.png"), (2, &second, "/pdf/2.png"), (1, &first, "/pdf/1.png")] {
            let target = if !pdf.asked { 1 } else { pdf.adjacent(if page == 2 { 1 } else { -1 }).unwrap() };
            let Command::PdfPage { id, generation, hub, params: Secret(params) } = pdf.request(target) else { panic!() };
            assert_eq!(pdf.pending, Some(id));
            assert_eq!(params, json!({"path":"/docs/two sheets.pdf","page":page}));
            assert!(pdf.png.is_empty());
            let event = json!({"hub":hub,"generation":generation,"id":id,"ok":true,"result":result});
            assert_eq!(pdf.load_reply(&event, &thread, &images), Some(true));
            assert_eq!((pdf.page, pdf.pages, pdf.png.as_str()), (page, 2, png));
            assert_eq!(pdf.adjacent(-1), (page == 2).then_some(1));
            assert_eq!(pdf.adjacent(1), (page == 1).then_some(2));
        }
        assert_eq!(images.queued().len(), 2);
    }
    fn open_pdf(pdf: &mut Pdf, hub: &str, generation: u64) -> Value {
        let (addr, tls) = crate::pairing::host_port(hub);
        pdf.connect(hub, generation, Some(Target { addr, tls, token: String::new() }));
        let thread = json!({"id":format!("{hub}|t"),"viewer":{"open":"pdf","file":{"url":"/img?path=%2Fa.pdf"}}});
        pdf.show(&thread);
        assert!(pdf.current(&thread));
        thread
    }
    fn page_event(pdf: &mut Pdf, page: u32, png: &str) -> Value {
        let Command::PdfPage { id, generation, hub, params: Secret(params) } = pdf.request(page) else { panic!() };
        assert_eq!(params, json!({"path":"/a.pdf","page":page}));
        json!({"hub":hub,"generation":generation,"id":id,"ok":true,
            "result":{"pdfPath":pdf.path,"pdfPage":page.to_string(),"pdfPng":png,"pdfPages":"2"}})
    }
    #[test] fn pdf_cold_reply_starts_the_matching_image_before_the_viewer_draws() {
        let images = crate::screens::images::Images::recording();
        let mut pdf = Pdf::default();
        let thread = open_pdf(&mut pdf, "http://a.invalid:80", 1);
        let first = page_event(&mut pdf, 1, "/page 1.png");
        assert_eq!(pdf.load_reply(&first, &thread, &images), Some(true));
        assert!(images.loading() && matches!(images.peek(&pdf.image_key()), Some(Slot::Loading)));
        assert_eq!(images.queued()[0].1, "/img?path=%2Fpage%201.png");
        assert!(pdf.show_navigation());
        let mut second = page_event(&mut pdf, 2, "/page 2.png");
        assert_eq!(pdf.load_reply(&first, &thread, &images), None);
        second["result"]["pdfPath"] = json!("/other.pdf");
        assert_eq!(pdf.load_reply(&second, &thread, &images), None);
        assert_eq!(images.queued().len(), 1);
        second["result"] = json!({"pdfPath":pdf.path,"pdfPage":"2","pdfErr":"could not draw page 2"});
        assert_eq!(pdf.load_reply(&second, &thread, &images), Some(false));
        assert_eq!(pdf.err, "could not draw page 2");
        assert!(pdf.show_navigation() && images.queued().len() == 1);
        let retry = page_event(&mut pdf, 2, "/page 2.png");
        assert_eq!(pdf.load_reply(&retry, &thread, &images), Some(true));
        assert!(matches!(images.peek(&pdf.image_key()), Some(Slot::Loading)));
    }
    #[test] fn pdf_queued_page_and_refusal_cannot_follow_a_hub_switch() {
        let (a, b) = ("http://a.invalid:80", "https://b.invalid:443");
        let images = crate::screens::images::Images::recording();
        let mut pdf = Pdf::default();
        let old_thread = open_pdf(&mut pdf, a, 1);
        let late = page_event(&mut pdf, 1, "/only A.png");
        let mut refused = late.clone();
        refused["ok"] = json!(false);
        refused["error"] = json!({"message":"refused"});
        // Picker retargets before the socket acknowledges the switch, possibly with no new picture.
        pdf.disconnect();
        assert_eq!(pdf.load_reply(&late, &Value::Null, &images), None);
        assert_eq!(pdf.load_reply(&refused, &old_thread, &images), None);
        let thread = open_pdf(&mut pdf, b, 2);
        let live = page_event(&mut pdf, 1, "/only B.png");
        for stale in [&late, &refused] {
            assert_eq!(pdf.load_reply(stale, &thread, &images), None);
        }
        assert!(images.queued().is_empty() && pdf.png.is_empty() && pdf.err.is_empty() && pdf.pages == 0);
        assert_eq!(pdf.load_reply(&live, &thread, &images), Some(true));
        assert_eq!(pdf.load_reply(&refused, &thread, &images), None);
        assert_eq!((pdf.png.as_str(), pdf.pages, pdf.err.as_str()), ("/only B.png", 2, ""));
        assert_eq!(images.queued(), [(b.into(), "/img?path=%2Fonly%20B.png".into())]);
    }
    #[test] fn pdf_same_png_path_is_cached_per_owner_and_connection() {
        let images = crate::screens::images::Images::recording();
        let mut pdf = Pdf::default();
        for (generation, hub) in [(1, "http://a.invalid:80"), (2, "https://b.invalid:443")] {
            let thread = open_pdf(&mut pdf, hub, generation);
            let page = page_event(&mut pdf, 1, "/page.png");
            assert_eq!(pdf.load_reply(&page, &thread, &images), Some(true));
            assert!(pdf.prefetch(&images));
        }
        let other = json!({"id":"https://b.invalid:443|another","viewer":{"open":"pdf","file":{"url":"/img?path=%2Fa.pdf"}}});
        pdf.show(&other);
        let page = page_event(&mut pdf, 1, "/page.png");
        assert_eq!(pdf.load_reply(&page, &other, &images), Some(true));
        assert_eq!(images.queued(), [
            ("http://a.invalid:80".into(), "/img?path=%2Fpage.png".into()),
            ("https://b.invalid:443".into(), "/img?path=%2Fpage.png".into()),
            ("https://b.invalid:443".into(), "/img?path=%2Fpage.png".into()),
        ]);
    }
    #[test] fn pdf_replacement_socket_rejects_an_old_origin_or_generation() {
        let (a, b) = ("http://a.invalid:80", "https://b.invalid:443");
        let images = crate::screens::images::Images::recording();
        let mut pdf = Pdf::default();
        let thread = open_pdf(&mut pdf, a, 1);
        let late = page_event(&mut pdf, 1, "/a.png");
        // Failover can leave the chosen attachment target on A. It cannot serve a page from B.
        pdf.connect(b, 2, Some(Target { addr: "a.invalid:80".into(), tls: false, token: String::new() }));
        assert!(pdf.session.target.is_none());
        assert_eq!(pdf.load_reply(&late, &thread, &images), None);
        let thread = open_pdf(&mut pdf, b, 3);
        let live = page_event(&mut pdf, 1, "/now.png");
        let mut stale = live.clone();
        stale["generation"] = json!(2);
        assert_eq!(pdf.load_reply(&stale, &thread, &images), None);
        stale["generation"] = json!(3);
        stale["hub"] = json!(a);
        assert_eq!(pdf.load_reply(&stale, &thread, &images), None);
        assert!(images.queued().is_empty() && pdf.png.is_empty());
        assert_eq!(pdf.load_reply(&live, &thread, &images), Some(true));
        let next = page_event(&mut pdf, 2, "/next.png");
        let thread = open_pdf(&mut pdf, b, 4);
        assert_eq!((pdf.page, pdf.pages, pdf.asked), (2, 2, false));
        assert_eq!(pdf.load_reply(&next, &thread, &images), None);
        assert_eq!(images.queued(), [(b.into(), "/img?path=%2Fnow.png".into())]);
    }
    #[test] fn pdf_same_page_cannot_follow_an_owner_change_or_reopen() {
        let b = "https://b.invalid:443";
        let images = crate::screens::images::Images::recording();
        let mut pdf = Pdf::default();
        let mut thread = open_pdf(&mut pdf, b, 1);
        let before = page_event(&mut pdf, 1, "/before.png");
        thread["id"] = json!(format!("{b}|other"));
        assert_eq!(pdf.load_reply(&before, &thread, &images), None);
        pdf.show(&thread);
        let again = page_event(&mut pdf, 1, "/again.png");
        assert_eq!(pdf.load_reply(&before, &thread, &images), None);
        thread["viewer"]["open"] = json!("files");
        pdf.show(&thread);
        thread["viewer"]["open"] = json!("pdf");
        pdf.show(&thread);
        let mut live = page_event(&mut pdf, 1, "/now.png");
        assert_eq!(pdf.load_reply(&again, &thread, &images), None);
        assert!(images.queued().is_empty() && pdf.png.is_empty() && pdf.err.is_empty());
        live["ok"] = json!(false);
        live["error"] = json!({"message":"PDF_REFUSED"});
        assert_eq!(pdf.load_reply(&live, &thread, &images), Some(false));
        assert_eq!(pdf.err, "PDF_REFUSED");
        let retry = page_event(&mut pdf, 1, "/now.png");
        assert_eq!(pdf.load_reply(&live, &thread, &images), None);
        assert_eq!(pdf.load_reply(&retry, &thread, &images), Some(true));
        assert_eq!(images.queued(), [(b.into(), "/img?path=%2Fnow.png".into())]);
    }
    #[test] fn preview_overflow_keeps_the_revision_and_extension_in_a_narrow_bar() {
        fn style(mut el: impl Styled) -> Style {
            let mut s = Style::default();
            s.refine(el.style());
            s
        }
        for rev in ["C02.pdf", "D02.pdf", "Δ02.pdf", "X3045.pdf"] {
            let name = format!("KC-428 Sealed Pressure Carrier - Interface {rev}");
            let title = style(preview_name(&json!({"name":name, "rel":format!("Released/{name}")}), false));
            let Some(TextOverflow::Truncate(tail)) = &title.text.text_overflow else { panic!() };
            assert!(tail.starts_with('…') && tail.ends_with(rev));
            // Approximate the widths of Files, zoom, navigation and pane actions. The tools must wrap before the title collapses.
            for width in [340., 532., 596.] {
                let tool = |w| TestLayoutNode::Container { tag: None, style: style(div().w(px(w)).h(px(24.)).flex_none()), children: vec![] };
                let root = TestLayoutNode::Container { tag: None, style: style(viewer::bar_wrap(false)), children: vec![
                    tool(65.), TestLayoutNode::Container { tag: Some("name".into()), style: title.clone(), children: vec![] },
                    tool(130.), tool(88.), tool(76.),
                ] };
                let (_, parts) = compute_test_layout(root, size(AvailableSpace::Definite(px(width)), AvailableSpace::MinContent), px(16.));
                assert!(parts["name"].bounds.size.width >= crate::scale::tpx(108.));
            }
        }
    }
    #[test] fn pdf_late_replies_cannot_replace_the_requested_sheet() {
        let mut pdf = Pdf { path: "/a.pdf".into(), pages: 2, ..Default::default() };
        pdf.request(2);
        pdf.reply(&json!({"pdfPath":"/a.pdf","pdfPage":"2","pdfErr":"could not draw page 2"}));
        assert_eq!(pdf.err, "could not draw page 2");
        pdf.request(pdf.adjacent(-1).unwrap());
        assert!(pdf.err.is_empty());
        pdf.reply(&json!({"pdfPath":"/a.pdf","pdfPage":1,"pdfPng":"/1.png","pdfPages":2}));
        pdf.reply(&json!({"pdfPath":"/a.pdf","pdfPage":"2","pdfPng":"/2.png","pdfPages":"3"}));
        pdf.reply(&json!({"pdfPath":"/b.pdf","pdfPage":"1","pdfErr":"no such file"}));
        assert_eq!((pdf.page, pdf.pages, pdf.png.as_str(), pdf.err.as_str()), (1, 2, "/1.png", ""));
    }
    #[test] fn pdf_navigation_stays_within_the_document_and_hub_limits() {
        let mut pdf = Pdf { path: "/a.pdf".into(), page: 1, ..Default::default() };
        for n in [Value::Null, json!("0"), json!("-1"), json!("oops"), json!(4294967298u64), json!("4294967298")] {
            pdf.reply(&json!({"pdfPath":"/a.pdf","pdfPage":"1","pdfPng":"/1.png","pdfPages":n}));
            assert_eq!(pdf.pages, 0);
        }
        pdf.reply(&json!({"pdfPath":"/a.pdf","pdfPage":1,"pdfPng":"/1.png","pdfPages":1}));
        assert_eq!(pdf.pages, 1);
        assert!(!pdf.show_navigation());
        assert_eq!((pdf.adjacent(-1), pdf.adjacent(1)), (None, None));
        pdf.page = 999_999;
        pdf.pages = 1_000_000;
        assert_eq!(pdf.adjacent(1), None);
    }
    #[test] fn downloads_never_take_a_name_that_exists_or_a_path() {
        let taken = |n: &str| ["a.txt", "a (1).txt", "b"].contains(&n);
        assert_eq!(unique("a.txt", &taken), "a (2).txt"); assert_eq!(unique("c.txt", &taken), "c.txt"); assert_eq!(unique("b", &taken), "b (1)");
        assert_eq!(save_name("../../etc/passwd"), "passwd"); assert_eq!(save_name(".bashrc"), "bashrc"); assert_eq!(save_name(""), "download"); assert_eq!(save_name("dir/"), "download");
    }
    #[test] fn image_meta_formats_dims_and_size() {
        assert_eq!(image_meta_line(Some((420, 260)), 2048), "420 × 260 px · 2 KB");
        assert_eq!(image_meta_line(Some((800, 600)), 0), "800 × 600 px");
        assert_eq!(image_meta_line(None, 512), "512 B");
    }
}
