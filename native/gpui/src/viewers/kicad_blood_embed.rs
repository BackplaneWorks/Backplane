//! Native zero-wxWidgets Backplane-eCAD+GPUI embedded viewer adapter for Backplane (`--features kicad-blood`).
//!
//! Replaces `kicad_pane.rs`'s X11/Win32/macOS wxWidgets window-reparenting and XShape hole-cutting
//! with a direct GPUI `Entity<KicadBloodPane>` drawn inside Backplane's own scene graph and wired
//! to `kicad-blood-gpui`'s in-process 10x IPC bridge.

use gpui::{AnyElement, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, Window, div, px};
use kicad_blood_gpui::{
    editors::{
        gerbview::GerbView,
        keymap::Command,
        pane::{KicadBloodPane, Options, comment::CommentKey, graphics::GraphicsNotice, tabs::Leaves},
    },
    theme::{Theme, ThemePreset},
    ui::EditorMode,
};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

pub(super) fn available(settings: &serde_json::Value, project: &str) -> bool {
    openable(project) && enabled(settings)
}

fn openable(project: &str) -> bool {
    matches!(
        Path::new(project).extension().and_then(|e| e.to_str()),
        Some("kicad_pro" | "kicad_pcb" | "kicad_sch")
    )
}

fn off(settings: &serde_json::Value) -> bool {
    settings["kicad.engine"] == "legacy"
        || settings["kicad"]["engine"] == "legacy"
        || std::env::var("BACKPLANE_KICAD_ENGINE").as_deref() == Ok("legacy")
}

pub(super) fn enabled(settings: &serde_json::Value) -> bool {
    if off(settings) {
        return false;
    }
    look().is_ok()
}

/// Why the built-in editor cannot open this design although a package for it is installed: said in the pane. None when it can, when it
/// is off, and when there is no package (the hub offers one).
pub(super) fn trouble(settings: &serde_json::Value, project: &str) -> Option<String> {
    if !openable(project) || off(settings) {
        return None;
    }
    look().err().flatten()
}

/// Whether the editor's library is there: found once, it stays. A failure holds for `AGAIN` only, as the package may be installed while this
/// runs: `kicad_warm` asks at every update of the thread, on the UI thread, and a look reads files.
#[derive(Default)]
struct Kept(Option<(Instant, Result<(), Option<String>>)>);
const AGAIN: Duration = Duration::from_secs(2);
static KEPT: Mutex<Kept> = Mutex::new(Kept(None));

impl Kept {
    fn ask(
        &mut self,
        now: Instant,
        find: impl FnOnce() -> Result<(), Option<String>>,
    ) -> Result<(), Option<String>> {
        match &self.0 {
            Some((at, kept)) if kept.is_ok() || now.saturating_duration_since(*at) < AGAIN => {
                kept.clone()
            }
            _ => {
                let found = find();
                self.0 = Some((Instant::now().max(now), found.clone()));
                found
            }
        }
    }
    fn again(&mut self) {
        self.0.take_if(|(_, kept)| kept.is_err());
    }
}

fn look() -> Result<(), Option<String>> {
    let found = KEPT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .ask(Instant::now(), find_library);
    if found.is_ok() {
        // "Open in GerbView" was offered by a KiCad this editor now stands in for
        super::kicad_pane::GERBVIEW.store(false, std::sync::atomic::Ordering::Relaxed);
    }
    found
}

/// The editor's library was found at an earlier question; this looks at nothing.
pub(super) fn found() -> bool {
    matches!(KEPT.lock().unwrap_or_else(|e| e.into_inner()).0, Some((_, Ok(()))))
}

/// The next question looks at once: the person pressed Edit, or an install finished.
pub(super) fn look_again() {
    KEPT.lock().unwrap_or_else(|e| e.into_inner()).again();
}

/// The library loaded once, to see that it has every call.
fn find_library() -> Result<(), Option<String>> {
    // SAFETY: same trusted application library and generated ABI as the editor.
    // Resolve all symbols before taking over the legacy launch path.
    let load = || unsafe { kicad_blood_sys::load() }.map(drop);
    if load().is_ok() {
        return Ok(());
    }
    use super::kicad_blood_package::{COMMIT, Package, find, folders};
    match find(&folders(), COMMIT) {
        Package::Here(dir) => kicad_blood_sys::use_installed(dir).and_then(|_| load()).map_err(|e| {
            eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_blood": "not loaded", "why": e}));
            Some(crate::i18n::tf("gpui.c.kicad.package.broken", &[("why", e.into())]))
        }),
        Package::Other(version) => Err(Some(crate::i18n::tf("gpui.c.kicad.package.other", &[("version", version.into())]))),
        Package::None => Err(None),
    }
}

fn document(project: &Path, kind: &str) -> PathBuf {
    plain(project).with_extension(if kind == "SCH" {
        "kicad_sch"
    } else {
        "kicad_pcb"
    })
}

/// A path without the `\\?\` that Windows' canonical paths begin with: Blood takes `\` for `/` and then finds no drive in it,
/// and the hub names documents without it.
fn plain(path: &Path) -> PathBuf {
    let Some(s) = path.to_str() else {
        return path.into();
    };
    if let Some(share) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{share}").into()
    } else {
        s.strip_prefix(r"\\?\").unwrap_or(s).into()
    }
}

fn canonical_project(project: &Path) -> PathBuf {
    let path = project.with_extension("kicad_pro");
    path.canonicalize()
        .or_else(|_| {
            path.parent()
                .unwrap_or(Path::new("."))
                .canonicalize()
                .map(|p| p.join(path.file_name().unwrap()))
        })
        .unwrap_or(path)
}

#[cfg(unix)]
#[path = "../../../ecad_socket.rs"]
mod ecad_socket;

#[cfg(unix)]
fn socket(project: &Path) -> Option<PathBuf> {
    use std::os::unix::{ffi::OsStrExt, fs::FileTypeExt, net::UnixStream};
    let dir = match ecad_socket::folder(true) {
        Ok(dir) => dir?,
        // The hub finds the same, and keeps agents from the files.
        Err(why) => {
            eprintln!("GPUI_LOG {}", serde_json::json!({"kicad_blood": "no socket", "why": why}));
            return None;
        }
    };
    let hash = project_hash(project.as_os_str().as_bytes());
    let path = dir.join(format!("{hash:016x}.sock"));
    // The bridge removes stale sockets on startup. Never replace another
    // running desktop's listener or a non-socket file.
    if let Ok(m) = path.symlink_metadata() {
        if !m.file_type().is_socket()
            || !matches!(UnixStream::connect(&path), Err(e) if e.kind()==std::io::ErrorKind::ConnectionRefused)
        {
            return None;
        }
    }
    Some(path)
}

fn project_hash(path: &[u8]) -> u64 {
    path.iter().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
    })
}

// The hub hashes the canonical .kicad_pro path including the Windows
// verbatim prefix. Both transports prepend the named pipe namespace.
#[cfg(any(windows, test))]
fn project_pipe(project: &Path) -> Option<PathBuf> {
    let hash = project_hash(project.to_str()?.as_bytes());
    Some(format!("backplane-blood-{hash:016x}").into())
}

#[cfg(windows)]
fn socket(project: &Path) -> Option<PathBuf> {
    project_pipe(project)
}

#[cfg(test)]
#[test]
fn many_updates_without_a_package_look_once_in_two_seconds() {
    let (mut kept, looks, start) = (Kept::default(), std::cell::Cell::new(0), Instant::now());
    let ask = |kept: &mut Kept, ms: u64, found: Result<(), Option<String>>| {
        kept.ask(start + Duration::from_millis(ms), || {
            looks.set(looks.get() + 1);
            found
        })
    };
    let other = || Err(Some("another commit's".to_string())); // i18n-ok: a test's words
    for ms in 0..1900 {
        assert_eq!(ask(&mut kept, ms, other()), other());
    }
    assert_eq!(looks.get(), 1);
    // the wait over: one more look, then quiet again
    for ms in 2100..4000 {
        assert_eq!(ask(&mut kept, ms, Err(None)), Err(None));
    }
    assert_eq!(looks.get(), 2);
    // Edit, or an install that finished: looked for at once, and what is found stays
    kept.again();
    for ms in [4000, 4001, 90_000] {
        assert_eq!(ask(&mut kept, ms, Ok(())), Ok(()));
    }
    kept.again();
    assert_eq!(ask(&mut kept, 200_000, Err(None)), Ok(()));
    assert_eq!(looks.get(), 3);
}

#[cfg(test)]
#[test]
fn pipe_matches_canonical_windows_project() {
    let path = Path::new(r"\\?\C:\PCB Demo\board.kicad_pro"); // i18n-ok: a test path
    assert_eq!(
        project_pipe(path).as_deref(),
        Some(Path::new("backplane-blood-d0fe25ad03af2027"))
    );
}

#[cfg(test)]
#[test]
fn documents_open_without_the_verbatim_prefix() {
    // i18n-ok: test paths
    for (path, want) in [
        (r"\\?\C:\PCB Demo\board", r"C:\PCB Demo\board"), // i18n-ok: Windows test paths
        (r"\\?\UNC\nas\pcb\board", r"\\nas\pcb\board"),
        (r"C:\pcb\board", r"C:\pcb\board"), // i18n-ok: Windows test paths
        ("/home/x/board", "/home/x/board"),
    ] {
        assert_eq!(plain(Path::new(path)), Path::new(want));
    }
    let project = Path::new(r"\\?\C:\pcb\board.kicad_pro"); // i18n-ok: a test path
    assert_eq!(document(project, "SCH"), Path::new(r"C:\pcb\board.kicad_sch")); // i18n-ok: a test path
}

#[cfg(not(any(unix, windows)))]
fn socket(_: &Path) -> Option<PathBuf> {
    None
}

// Keep documents with unsaved work alive across View/Edit and project switches.
#[derive(Default)]
struct Editors(std::collections::HashMap<PathBuf, Entity<KicadBloodEmbedView>>);
impl gpui::Global for Editors {}

/// Every file with changes that end with this process (kicad_blood_unsaved.rs).
pub(super) fn unsaved(cx: &mut gpui::App) -> Vec<PathBuf> {
    let mut all = super::kicad_blood_unsaved::unsaved(&open_editors(cx), cx);
    all.extend(super::system_page::unsaved(cx));
    all
}
pub(super) fn save_all(cx: &mut gpui::App) -> Result<(), String> {
    // both are tried; the first that failed is told
    let editors = super::kicad_blood_unsaved::save_all(&open_editors(cx), cx);
    editors.and(super::system_page::save_all(cx))
}
/// The editors on screen, and those kept after their pane went. A project is named as the editor names it.
fn open_editors(cx: &mut gpui::App) -> Vec<super::kicad_blood_unsaved::Open> {
    let views: Vec<_> = cx.default_global::<Editors>().0.iter().map(|(p, v)| (document(p, "SCH").with_extension("kicad_pro"), v.clone())).collect(); // i18n-ok: the hub's name for an editor
    views.into_iter().map(|(p, v)| (p, v.read(cx).pane.clone())).collect()
}

#[cfg(any(unix, windows))]
pub(crate) fn local_hub(addr: Option<&str>, thread: &serde_json::Value) -> Option<u32> {
    let (host, port) = addr?.rsplit_once(':')?;
    if !matches!(host, "localhost" | "127.0.0.1" | "[::1]")
        || port.parse::<u16>().ok()? == 0
        || super::kicad_pane::is_far_thread(thread)
        || thread["viewer"]["kicadEngine"] == "legacy"
    {
        return None;
    }
    let pid = thread["viewer"]["kicadHubPid"].as_u64()?;
    (1..=i32::MAX as u64).contains(&pid).then_some(pid as u32)
}

// All embedded panes share one document desk. Its registration is idempotent
// and preserves existing NNG connections until the hub changes or disconnects.
#[cfg(any(unix, windows))]
pub(crate) fn set_hub(pid: Option<u32>, _cx: &mut gpui::App) {
    kicad_blood_gpui::ipc::set_trusted_hub_pid(pid);
}

#[cfg(all(test, any(unix, windows)))]
#[test]
fn takeover_requires_a_local_session() {
    let mut thread = serde_json::json!({"id":"local|t","viewer":{"kicadHubPid":123}});
    let addr = Some("127.0.0.1:3799");
    assert_eq!(local_hub(addr, &thread), Some(123));
    for bad in [
        None,
        Some("host:3799"),
        Some("localhost"),
        Some(":3799"),
        Some("127.0.0.1:0"),
    ] {
        assert_eq!(local_hub(bad, &thread), None);
    }
    thread["id"] = "host~t".into();
    assert_eq!(local_hub(addr, &thread), None);
    thread["id"] = "t".into();
    for bad in [0, -1, i64::MAX] {
        thread["viewer"]["kicadHubPid"] = bad.into();
        assert_eq!(local_hub(addr, &thread), None);
    }
}

pub(super) fn acquire(
    project: &str,
    kind: &str,
    window: &mut Window,
    cx: &mut Context<super::kicad_pane::KicadPane>,
) -> Entity<KicadBloodEmbedView> {
    let project = canonical_project(Path::new(project));
    // A clean editor can close with its last container. Retain modified
    // documents so that View/Edit can never discard work.
    let key = project.clone();
    cx.on_release(move |_, cx| {
        let Some(view) = cx.default_global::<Editors>().0.get(&key).cloned() else {
            return;
        };
        let pane = view.read(cx).pane.clone();
        // `unsaved` is of what its tabs show: an agent may have changed a sheet that nobody opened
        if pane.update(cx, |p, cx| p.unsaved(cx)).is_empty() && !super::kicad_blood_unsaved::kept_by_engine(&document(&key, "SCH")) { // i18n-ok: the hub's name for an editor
            cx.default_global::<Editors>().0.remove(&key);
        }
    })
    .detach();
    if let Some(view) = cx.default_global::<Editors>().0.get(&project) {
        return view.clone();
    }
    let path = document(&project, kind);
    let previous = window.focused(cx);
    let pane = cx.new(|cx| {
        KicadBloodPane::new(
            Options {
                started: Instant::now(),
                path: Some(path),
                socket: socket(&project),
                timings: false,
            },
            window,
            cx,
        )
    });
    if let Some(handle) = previous {
        handle.focus(window);
    } else {
        window.blur();
    }
    let view = cx.new(|cx| KicadBloodEmbedView::new(pane, project.clone(), kind, false, cx));
    cx.default_global::<Editors>()
        .0
        .insert(project, view.clone());
    view
}

/// The schematic or the board of this editor in `window`, one of its own. Both share the documents.
pub(super) fn part(main: &Entity<KicadBloodEmbedView>, kind: &str, window: &mut Window, cx: &mut gpui::App) -> Result<Entity<KicadBloodEmbedView>, String> {
    let (pane, project, light) = { let v = main.read(cx); (v.pane.clone(), v.project.clone(), v.light) };
    let pane = pane.update(cx, |p, cx| p.open_apart(document(&project, kind), window, cx))?;
    Ok(cx.new(|cx| KicadBloodEmbedView::new(pane, project, kind, light, cx)))
}
/// The editor of a `part` back in `main`, which `home` draws.
pub(super) fn take_back(main: &Entity<KicadBloodEmbedView>, part: &Entity<KicadBloodEmbedView>, kind: &str, home: gpui::AnyWindowHandle, cx: &mut gpui::App) {
    let to = main.update(cx, |v, cx| {
        v.current = kind.into();
        if !v.opened.contains(&v.current) { v.opened.push(v.current.clone()); }
        cx.notify();
        v.pane.clone()
    });
    let from = part.read(cx).pane.clone();
    let _ = home.update(cx, |_, window, cx| KicadBloodPane::dock(&to, &from, window, cx));
}

/// The editor's theme under Backplane's: of its two dark ones, the one the person chose in it.
fn preset_for(light: bool, chosen: ThemePreset) -> ThemePreset {
    match (light, chosen.is_light()) {
        (true, _) => ThemePreset::BackplaneLight,
        (false, true) => ThemePreset::BackplaneDark,
        (false, false) => chosen,
    }
}
#[cfg(test)]
#[test]
fn kicad_blood_wears_backplanes_theme() {
    use ThemePreset::{BackplaneDark, BackplaneLight, KicadDefaultDark};
    for chosen in ThemePreset::ALL { assert_eq!(preset_for(true, chosen), BackplaneLight); }
    for (chosen, worn) in [(BackplaneLight, BackplaneDark), (BackplaneDark, BackplaneDark), (KicadDefaultDark, KicadDefaultDark)] {
        assert_eq!(preset_for(false, chosen), worn);
    }
}

impl KicadBloodEmbedView {
    fn new(pane: Entity<KicadBloodPane>, project: PathBuf, kind: &str, light: bool, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&pane, |_, _, key: &CommentKey, cx| cx.emit(Told::Comment(frame_of(&key.document))))
            .detach();
        // Told once, with the first frame.
        cx.subscribe(&pane, |view: &mut KicadBloodEmbedView, _, n: &GraphicsNotice, cx| {
            view.notice = Some(super::kicad_pane::notice_words(&n.title, &n.detail));
            cx.emit(Told::Notice);
        })
        .detach();
        cx.subscribe(&pane, |_, _, _: &Leaves, cx| cx.emit(Told::Leaves)).detach();
        KicadBloodEmbedView {
            pane,
            project,
            current: kind.into(),
            opened: vec![kind.into()],
            gerbers: None,
            unread: Vec::new(),
            light,
            notice: None,
        }
    }
}

/// What the editor tells the pane that shows it.
pub(super) enum Told {
    /// Its comment key was pressed, in this frame.
    Comment(&'static str),
    /// `notice` is new.
    Notice,
    /// Nothing is left in it to show: a `part` goes back.
    Leaves,
}
impl gpui::EventEmitter<Told> for KicadBloodEmbedView {}

/// The hub's name for the editor of a document.
fn frame_of(document: &Path) -> &'static str {
    if document.extension().is_some_and(|e| e == "kicad_sch") {
        "SCH" // i18n-ok: the hub's name for an editor
    } else {
        "PCB" // i18n-ok: the hub's name for an editor
    }
}

pub struct KicadBloodEmbedView {
    pane: Entity<KicadBloodPane>,
    project: PathBuf,
    current: String,
    opened: Vec<String>,
    /// The editor's Gerber viewer with the set last opened. Drawn here, over the whole pane as KiCad's GerbView is: the editor itself
    /// would put it beside the board.
    gerbers: Option<Entity<GerbView>>,
    /// What of that set could not be read, a line for each file, until the person dismisses it: over the Gerbers, where it has the room to be read.
    unread: Vec<String>,
    light: bool,
    /// What draws it instead of a graphics card, until the person dismisses it.
    pub(super) notice: Option<String>,
}

impl KicadBloodEmbedView {
    pub(super) fn show(
        &mut self,
        kind: &str,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if kind == GERBERS {
            // the page under them is kept as it is
            self.current = kind.into();
        }
        if self.current != kind {
            let mode = match kind {
                "SCH" => EditorMode::Schematic,
                "PCB" => EditorMode::Pcb,
                "SYMBOL_EDITOR" => EditorMode::Symbol,
                "FOOTPRINT_EDITOR" => EditorMode::Footprint,
                _ => return,
            };
            self.current = kind.into();
            if matches!(mode, EditorMode::Schematic | EditorMode::Pcb)
                && !self.opened.contains(&self.current)
            {
                self.opened.push(self.current.clone());
                self.pane
                    .update(cx, |p, cx| p.open(document(&self.project, kind), None, cx));
            } else {
                self.pane
                    .update(cx, |p, cx| p.run(Command::Page(mode), window, cx));
            }
        }
        let handle = match self.shown_gerbers() {
            Some(view) => view.focus_handle(cx),
            None => self.pane.read(cx).focus_handle(),
        };
        if focus {
            window.passive_during_draw(&handle, false);
            handle.focus(window);
        }
        window.passive_during_draw(&handle, true);
    }

    /// A Gerber set (its job file, or its files) in the Gerber viewer, in place of the set there.
    pub(super) fn open_gerbers(&mut self, files: &[String], light: bool, cx: &mut Context<Self>) {
        let files: Vec<PathBuf> = files.iter().map(|f| plain(Path::new(f))).collect();
        let (loaded, errors) = match &self.gerbers {
            Some(view) => view.update(cx, |v, cx| v.replace_files(&files, cx)),
            None => {
                let (view, loaded, errors) = GerbView::open_files_entity(&files, cx);
                self.gerbers = Some(view);
                (loaded, errors)
            }
        };
        self.gerbers_theme(light, cx);
        eprintln!("GPUI_LOG {}", serde_json::json!({"gerbview": "opened", "loaded": loaded.len(), "failed": errors}));
        self.unread = gerbers_unread(&errors).into_iter().map(|(file, why)| crate::i18n::tf("gpui.c.gerbers.unread", &[("file", file.into()), ("why", why.into())])).collect();
        cx.notify();
    }

    /// Backplane's theme, on the editor with all its windows and on the Gerber viewer. The hub tells it only to a KiCad that is a program of its own.
    pub(super) fn dress(&mut self, light: bool, cx: &mut Context<Self>) {
        let theme = Theme::from_preset(preset_for(light, Theme::default().preset));
        self.pane.update(cx, |p, cx| p.set_theme(theme, cx));
        self.gerbers_theme(light, cx);
    }

    fn gerbers_theme(&mut self, light: bool, cx: &mut Context<Self>) {
        self.light = light;
        let theme = Theme::from_preset(if light { ThemePreset::BackplaneLight } else { ThemePreset::BackplaneDark });
        if let Some(view) = &self.gerbers {
            view.update(cx, |v, cx| v.set_theme(theme, cx));
        }
    }

    /// Whether a Gerber set was opened: its tab stays, as that of a frame KiCad has.
    pub(super) fn has_gerbers(&self) -> bool {
        self.gerbers.is_some()
    }

    fn unread_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.unread.is_empty() { return None }
        let c = |n: &str| crate::theme::color(self.light, n);
        let lines = self.unread.iter().map(|line| div().child(line.clone()));
        Some(crate::ui::with_rect(div().id("gerbers-unread"), || "gerbers:unread".to_string())
            .flex_shrink_0().flex().items_start().gap_2().px_2().py_1().bg(c("panel")).border_b_1().border_color(c("rule")).text_size(crate::scale::tpx(11.)).text_color(c("warn"))
            .child(div().id("gerbers-unread-lines").flex_1().min_w_0().max_h(px(96.)).overflow_y_scroll().children(lines))
            .child(crate::ui::with_rect(div().id("gerbers-unread-x"), || "gerbers:unread-dismiss".to_string()).px_1().cursor_pointer().child("×")
                .tooltip(crate::keys::tip(&crate::i18n::trs("Dismiss"), "", self.light))
                .on_click(cx.listener(|view, _, _, cx| { view.unread.clear(); cx.notify(); })))
            .into_any_element())
    }

    /// The Gerber viewer, while its tab is the one shown.
    fn shown_gerbers(&self) -> Option<&Entity<GerbView>> {
        self.gerbers.as_ref().filter(|_| self.current == GERBERS)
    }
}

/// The hub's name for the Gerber viewer.
pub(super) const GERBERS: &str = "GERBVIEW"; // i18n-ok: wire frame kind

/// The files of a Gerber set that the viewer could not read, each with its reason. A job says those of its files in one text.
fn gerbers_unread(errors: &[(String, String)]) -> Vec<(String, String)> {
    let name = |file: &str| Path::new(file).file_name().map_or_else(|| file.to_owned(), |n| n.to_string_lossy().into_owned());
    errors.iter().flat_map(|(file, why)| {
        let own: Option<Vec<_>> = why.split("; ").map(|one| one.split_once(": ").map(|(f, w)| (name(f), w.to_owned()))).collect();
        own.filter(|_| file.ends_with(".gbrjob") && !why.contains(file.as_str())).unwrap_or_else(|| vec![(name(file), why.clone())])
    }).collect()
}

impl Render for KicadBloodEmbedView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown: AnyElement = match self.shown_gerbers() {
            Some(view) => div().size_full().flex().flex_col().children(self.unread_row(cx)).child(div().flex_1().min_h_0().child(view.clone())).into_any_element(),
            None => self.pane.clone().into_any_element(),
        };
        // i18n-ok: GPUI key context for the focused editor and its dialogs
        div().key_context("BloodEditor").size_full().child(shown)
    }
}

#[cfg(test)]
mod tests {
    use kicad_blood_gpui::ipc::{IpcBridge, IpcCommand};
    use std::time::{Duration, Instant};

    #[test]
    fn in_process_ipc_bridge_works_inside_backplane_gpui() {
        let bridge = IpcBridge::in_process();
        let client = bridge.in_process_client();
        let handle =
            std::thread::spawn(move || client.call(IpcCommand::Ping, Duration::from_secs(2)));
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            let reqs = bridge.drain_requests();
            if !reqs.is_empty() {
                reqs.into_iter()
                    .next()
                    .unwrap()
                    .reply_ok(serde_json::json!({"pong": true, "embed": "backplane-gpui"}));
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let reply = handle
            .join()
            .unwrap()
            .expect("receive in-process IPC reply");
        assert_eq!(reply["pong"], true);
        assert_eq!(reply["embed"], "backplane-gpui");
    }
}

#[cfg(test)]
#[test]
fn a_gerber_set_that_was_not_read_is_told_of() {
    let said = |errors: &[(&str, &str)]| gerbers_unread(&errors.iter().map(|(f, why)| (f.to_string(), why.to_string())).collect::<Vec<_>>());
    let is = |lines: &[(&str, &str)]| lines.iter().map(|(f, why)| (f.to_string(), why.to_string())).collect::<Vec<_>>();
    assert_eq!(said(&[]), is(&[]));
    assert_eq!(said(&[("/g/a.gbr", "no such file"), ("/g/b.drl", "line 3: unknown code")]), is(&[("a.gbr", "no such file"), ("b.drl", "line 3: unknown code")])); // i18n-ok: a test's words
    // a job names the file, which is what matters
    assert_eq!(said(&[("/g/j.gbrjob", "a.gbr: no such file; sub/my b.gbr: not a Gerber file")]), is(&[("a.gbr", "no such file"), ("my b.gbr", "not a Gerber file")])); // i18n-ok: a test's words
    assert_eq!(said(&[("/g/j.gbrjob", "Cannot read /g/j.gbrjob: denied")]), is(&[("j.gbrjob", "Cannot read /g/j.gbrjob: denied")])); // i18n-ok: a test's words
}

#[cfg(test)]
#[test]
fn paths_keep_the_design_stem_and_legacy_override() {
    let project = Path::new("boards/control.rev1.kicad_pro");
    assert_eq!(
        document(project, "SCH"),
        Path::new("boards/control.rev1.kicad_sch")
    );
    assert_eq!(
        document(project, "PCB"),
        Path::new("boards/control.rev1.kicad_pcb")
    );
    assert!(!available(
        &serde_json::json!({"kicad.engine":"legacy"}),
        project.to_str().unwrap()
    ));
    assert!(!available(&serde_json::Value::Null, "boards"));
}

/// Visual smoke driver for an isolated X server. Supply a scratch copy of a
/// board/schematic via BACKPLANE_BLOOD_FIXTURE. No live hub or agent required.
#[cfg(all(test, target_os = "linux"))]
#[test]
#[ignore = "requires isolated display and Blood runtime"]
fn embedded_window() {
    use super::kicad_pane::{KicadPane, ShowBy};
    use gpui::{Application, Bounds, WindowBounds, WindowOptions, px, size};
    let path = std::env::var("BACKPLANE_BLOOD_FIXTURE").unwrap();
    assert!(available(&serde_json::Value::Null, &path));
    let page = if path.ends_with(".kicad_sch") {
        "schematic"
    } else {
        "board"
    };
    Application::new()
        .with_assets(crate::art::Assets)
        .run(move |cx| {
            #[cfg(unix)]
            set_hub(
                std::env::var("BACKPLANE_TEST_HUB_PID")
                    .ok()
                    .map(|v| v.parse().unwrap()),
                cx,
            );
            let bounds = Bounds::centered(None, size(px(1500.), px(950.)), cx);
            let (tx, mut rx) = tokio::sync::mpsc::channel(4);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|cx| {
                        KicadPane::new(
                            cx,
                            path,
                            String::new(),
                            String::new(),
                            page.into(),
                            page.into(),
                            tx,
                            ShowBy::Deliberate,
                            true,
                        )
                    })
                },
            )
            .unwrap();
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(
                        std::env::var("BACKPLANE_BLOOD_FIXTURE_SECS")
                            .ok()
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(10),
                    ))
                    .await;
                cx.update(|cx| {
                    assert!(rx.try_recv().is_err());
                    assert_eq!(cx.global::<Editors>().0.len(), 1);
                    cx.quit();
                })
                .unwrap();
            })
            .detach();
        });
}
