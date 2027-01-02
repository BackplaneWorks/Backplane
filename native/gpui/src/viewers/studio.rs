//! PCB studio for the 3D and Split pages. The interactive process belongs to
//! this window, never the hub. A remote connection only asks for a capture.
use super::{kicad_pane, native_child as nc};
use crate::{
    Backplane,
    hub::Command,
    i18n::{t, trs},
    screens::{attach, images, media_copy},
    theme,
};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

// All desktop platforms share the GPUI toolbar, viewport and inspector.
mod inspector;
mod panel;
mod picture;
mod state;
mod stream;

/// Whether the renderer sends its pictures and its controls are drawn here, or it has a window of its own with its own controls.
const STREAMED: bool = cfg!(any(windows, target_os = "macos", target_os = "linux"));

pub(crate) const BRAND: &str = "SexyRendr"; // i18n-ok: product name
const PNG_OK: &str = "png ok"; // i18n-ok: renderer reply
const PNG: &str = "PNG"; // i18n-ok: file format
const SHOTS: &[&str] = &[
    "hero", "top", "bottom", "front", "right", "back", "left", "closeup", "edge", "corner",
];
static NEXT: AtomicU64 = AtomicU64::new(0x5352_0000_0000_0000);

// Use shared capture labels when present, including camera presets unique to the studio.
fn capture_label(name: &str, fallback: &str) -> String {
    crate::i18n::catalog()
        .message_in(
            &format!("sexcrandr.phone.{name}"),
            crate::i18n::active_lang(),
            &[],
        )
        .unwrap_or_else(|| fallback.to_owned())
}

fn shot_label(shot: &str) -> String {
    match shot {
        "hero" => t("viewer.c.view.iso"),
        "top" | "bottom" | "front" | "back" | "left" | "right" => {
            t(&format!("viewer.c.view.{shot}"))
        }
        _ => t(&format!("sexcrandr.shot.{shot}")),
    }
}

/// The home of the hub on this machine, for a hub that does not say its own with the scene.
fn hub_home() -> Option<PathBuf> {
    let saved = crate::hubs::local_target(&crate::hubs::load());
    saved.and_then(|(_, token)| crate::launch::home_of_token(&token))
}

type FileStamp = (PathBuf, bp_plat::plat::FileStamp);

fn unchanged(files: &[FileStamp]) -> bool {
    !files.is_empty()
        && files
            .iter()
            .all(|(path, expected)| bp_plat::plat::file_stamp(path).ok() == Some(*expected))
}

// Keep the two image actions visible together. Reserve space for More even
// when a split pane can only show those three buttons.
fn camera_count(labels: &[usize], width: f32, scale: f32) -> usize {
    let mut room = width - 16. - 3. * (16. * scale + 14.);
    labels
        .iter()
        .take_while(|&&chars| {
            room -= 24. + chars as f32 * 12. * scale;
            room >= 0.
        })
        .count()
}

fn copy_render(image: &Image, write: impl FnOnce(&Image) -> bool) -> bool {
    image.format == ImageFormat::Png
        && image.bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        && write(image)
}

// The renderer writes a single PNG here. Never accept paths from stdout.
struct ClipboardDir(PathBuf);

fn save_snapshot(png: &[u8]) -> std::io::Result<String> {
    let dir = std::env::var_os("BACKPLANE_GPUI_SNAP_DIR") // i18n-ok: process environment
        .map(PathBuf::from)
        .or_else(|| crate::plat::user_home().map(|h| h.join("Pictures/Backplane"))) // i18n-ok: original viewer directory
        .ok_or(std::io::ErrorKind::NotFound)?;
    std::fs::create_dir_all(&dir)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let name = format!("studio-{stamp}.png");
    let path = dir.join(&name);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    if let Err(error) = file.write_all(png) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(error);
    }
    Ok(name)
}

impl ClipboardDir {
    fn create() -> Option<Self> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).ok()?;
        let base = crate::plat::backplane_cache_dir()?;
        std::fs::create_dir_all(&base).ok()?;
        let dir = base.join(format!("studio-{:032x}", u128::from_le_bytes(bytes)));
        let builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            let mut builder = builder;
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder
        };
        builder.create(&dir).ok()?;
        Some(Self(dir))
    }
}
impl Drop for ClipboardDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.join("copy.png"));
        let _ = std::fs::remove_dir(&self.0);
    }
}

struct ChildPane {
    stream: stream::Stream,
    notice: Option<(Instant, String)>,
    status: String,
    bindings: String,
    dependencies: Arc<Vec<FileStamp>>,
    child: Child,
    commands: std::sync::mpsc::Sender<String>,
    ortho: bool,
    inspector: bool,
    view: String,
    generation: u64,
    scene: PathBuf,
    modified: bp_plat::plat::FileStamp,
    embedded: bool,
    /// The board its scene is of: kept warm over a change of board, it is not shown for another.
    board: String,
    /// It has drawn a picture of that board. Its window is there long before, while shaders and the scene load.
    drawn: bool,
    /// It says when it has (`present`, `loaded`): one from before those words is started anew for another board.
    says: bool,
    /// Since when its first picture of the board is waited for.
    waits: Instant,
    started: Instant,
    top: u64,
    container: u64,
    frame: Option<u64>,
    /// When its window was taken into the pane, and whether it has said a word by then or since (set where its output is read).
    adopted: Option<Instant>,
    heard: Arc<AtomicBool>,
    marker: Arc<Mutex<Option<HitboxId>>>,
    placed: Option<(nc::R, Vec<nc::R>)>,
    root: (i32, i32),
}
impl Drop for ChildPane {
    fn drop(&mut self) {
        let _ = self.child.kill();
        if self.container != 0 {
            nc::note_pane_on_screen(self.top, self.container, false);
            nc::discard_events_for(self.container);
            nc::destroy(self.container);
        }
        let _ = self.child.wait();
    }
}
impl ChildPane {
    fn ready(&self) -> bool {
        self.drawn && if STREAMED { self.stream.image.is_some() } else { self.frame.is_some() }
    }
    /// `home`: the hub's. The program and its assets are looked for as the hub does (bp_plat::sexcrandr).
    fn start(scene: &Path, home: Option<&Path>, cx: &mut Context<Backplane>) -> Option<Self> {
        let bin = bp_plat::sexcrandr::find_binary(home)?;
        let assets = bp_plat::sexcrandr::find_assets(&bin, home)
            .filter(|dir| bp_plat::sexcrandr::is_wgpu_assets(dir))?;
        if !scene.is_absolute() || !scene.is_file() {
            return None;
        }
        let mut cmd = bp_plat::proc::std_cmd(bp_plat::proc::Kind::Local, &bin);
        cmd.env("BACKPLANE_SEXCRANDR_EMBED", "1") // i18n-ok: child process environment
            .env("SEXCRANDR_ASSETS_DIR", assets) // i18n-ok: child process environment
            .env(
                "BACKPLANE_STUDIO_LABELS", // i18n-ok: child environment variable
                json!({
                    "realtime": t("sexcrandr.realtime"), "trace":t("sexcrandr.trace"),
                    "mat":t("sexcrandr.mat"), "dof":t("sexcrandr.dof"),
                    "studio":t("sexcrandr.studio"), "exposure":t("sexcrandr.exposure"), "aperture":t("sexcrandr.aperture"),
                    "light":t("settings.theme.light"),"dark":t("settings.theme.dark")
                })
                .to_string(),
            )
            .arg("--scene")
            .arg(scene)
            .args(["--width", "960", "--height", "640"])
            .current_dir(scene.parent()?)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::process::CommandExt;
            cmd.env("SDL_VIDEODRIVER", "x11"); // i18n-ok: SDL environment
            // X11 can reparent a surviving child back to the root after a crash.
            // Only async-signal-safe system calls are made between fork and exec.
            let parent = std::process::id();
            unsafe {
                cmd.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::getppid() as u32 != parent {
                        libc::_exit(1);
                    }
                    Ok(())
                });
            }
        }
        let clipboard = ClipboardDir::create();
        if let Some(dir) = &clipboard {
            cmd.env("BACKPLANE_STUDIO_COPY", dir.0.join("copy.png")); // i18n-ok: child environment
        } else {
            cmd.env_remove("BACKPLANE_STUDIO_COPY"); // i18n-ok: child environment
        }
        let stream = {
            if STREAMED {
                cmd.arg("--serve");
            }
            // pictures without JPEG: avoid JPEG on Windows and Linux; over a Mac's pipe a full-size one takes longer than the JPEG work it saves
            if cfg!(any(windows, target_os = "linux")) {
                cmd.arg("--raw");
            }
            stream::Stream {
                png: clipboard.as_ref().map(|d| d.0.join("copy.png")),
                ..Default::default()
            }
        };
        let export = stream.export.clone();
        let mut child = crate::launch::spawn_helper(&mut cmd).ok()?;
        let started = Instant::now();
        let mut pipe = child.stdin.take().expect("piped stdin");
        let output = child.stdout.take().expect("piped stdout");
        // A blocking save dialog or GPU upload must never stall the desktop.
        let (commands, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for cmd in rx {
                if pipe.write_all(cmd.as_bytes()).is_err() {
                    break;
                }
            }
        });
        let (sender, events) =
            async_channel::bounded(if STREAMED { 2 } else { 32 });
        let heard = Arc::new(AtomicBool::new(false));
        let hears = heard.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(output);
            while let Some(mut line) = (&mut reader).lines().next().and_then(Result::ok) {
                hears.store(true, Ordering::Relaxed);
                if picture::header(&line) {
                    let Some(data) = picture::read(&line, &mut reader) else {
                        break;
                    };
                    if sender.send_blocking((line, Some(data))).is_err() {
                        break;
                    }
                    continue;
                }
                let bytes = if matches!(line.as_str(), "copied" | "snapshot" | PNG_OK) {
                    clipboard.as_ref().and_then(|dir| {
                        let path = dir.0.join("copy.png");
                        let data = std::fs::read(&path).ok();
                        let _ = std::fs::remove_file(path);
                        data
                    })
                } else {
                    None
                };
                if line.starts_with("png ") {
                    let action = export.swap(0, Ordering::Relaxed);
                    line = match (line.as_str(), action) {
                        (PNG_OK, stream::SAVE) => "snapshot",
                        (PNG_OK, stream::COPY) => "copied",
                        _ => "failed",
                    }
                    .into();
                }
                if line == "snapshot" {
                    line = bytes
                        .as_deref()
                        .and_then(|png| save_snapshot(png).ok())
                        .map(|name| format!("saved:{name}"))
                        .unwrap_or_else(|| "failed".into());
                }
                if sender.send_blocking((line, bytes)).is_err() {
                    break;
                }
            }
        });
        cx.spawn(async move |weak, cx| {
            let mut last_frame = None;
            while let Ok((event, bytes)) = events.recv().await {
                let (event, bytes, picture) = if picture::header(&event) {
                    let Some(bytes) = bytes else { continue };
                    let line = event.clone();
                    let picture = cx
                        .background_executor()
                        .spawn(async move { picture::decode(&line, bytes) })
                        .await;
                    (event, None, picture)
                } else {
                    (event, bytes, None)
                };
                if !weak
                    .update(cx, |app, cx| {
                        let Some(p) = app
                            .screens
                            .studio
                            .child
                            .as_mut()
                            .filter(|p| p.started == started)
                        else {
                            return false;
                        };
                        {
                            // the next pictures are of the scene it was given last
                            p.drawn |= event == "loaded";
                            if let Some(image) = picture {
                                if !p.drawn {
                                    return true;
                                }
                                p.stream.image = Some(image.clone());
                                if let Some(old) = last_frame.replace(image) {
                                    cx.drop_image(old, None);
                                }
                                let fields: Vec<_> = event.split_whitespace().collect();
                                if let [_, _, _, _, samples, _, view] = fields.as_slice() {
                                    p.view = view.to_string();
                                    app.screens.studio.stage.state.drawn(samples.parse().unwrap_or(0));
                                    if std::env::var_os("BACKPLANE_STUDIO_TIMING").is_some() {
                                        eprintln!("GPUI Studio {event}");
                                    }
                                }
                                cx.notify();
                                return true;
                            }
                        }
                        if app.screens.studio.stage.state.hear(&event) {
                            cx.notify();
                            return true;
                        }
                        if event == "refresh" {
                            app.studio_action("refresh", cx);
                            return true;
                        }
                        if event == "escape" && !app.screens.studio.more && p.inspector {
                            let _ = p.commands.send("inspector\n".into());
                        }
                        if event == "dismiss" || event == "escape" {
                            app.screens.studio.more = false;
                            cx.notify();
                            return true;
                        }
                        if let Some(status) = event.strip_prefix("status ") {
                            p.status = if status == "rt" {
                                t("sexcrandr.realtime")
                            } else {
                                status.to_string()
                            };
                        }
                        if event.starts_with("saved:")
                            || matches!(event.as_str(), "copied" | "failed" | "busy")
                        {
                            let message = match (event.as_str(), bytes) {
                                ("copied", Some(bytes)) => {
                                    let image = Image::from_bytes(ImageFormat::Png, bytes);
                                    if copy_render(&image, |img| cx.try_write_image(img)) {
                                        t("sexcrandr.copied")
                                    } else {
                                        t("gpui.f.note.notcopied")
                                    }
                                }
                                (name, _) if name.starts_with("saved:") => {
                                    format!("{} {}", t("sexcrandr.saved"), &name[6..])
                                }
                                ("busy", _) => format!("{PNG} …"), // i18n-ok: file format and ellipsis
                                _ => t("notify.failed"),
                            };
                            let now = Instant::now();
                            p.notice = Some((now, message));
                            let duration = if event == "copied" {
                                Duration::from_millis(1800)
                            } else {
                                Duration::from_secs(4)
                            };
                            cx.spawn(async move |weak, cx| {
                                Timer::after(duration).await;
                                let _ = weak.update(cx, |app, cx| {
                                    if let Some(p) = app.screens.studio.child.as_mut() {
                                        if p.notice.as_ref().is_some_and(|(at, _)| *at == now) {
                                            p.notice = None;
                                            cx.notify();
                                        }
                                    }
                                });
                            })
                            .detach();
                        }
                        if let Some(state) = event.strip_prefix("state ") {
                            if let [ortho, inspector, view] =
                                state.split_whitespace().collect::<Vec<_>>().as_slice()
                            {
                                p.ortho = *ortho == "1";
                                p.inspector = *inspector == "1";
                                p.view = (*view).into();
                            }
                        }
                        p.embedded |= event == "window";
                        // `present` comes with the first picture of a scene, the other two with any
                        if !STREAMED && event == "present" {
                            (p.drawn, p.says) = (true, true);
                        } else if !p.says && (event.starts_with("status ") || event.starts_with("state ")) {
                            p.drawn = true;
                        }
                        if event == "window" || p.frame.is_none() {
                            p.tick();
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
            // GPUI's atlas outlives the pane. Release the final uploaded texture
            // even when the pane was closed before the renderer pipe drained.
            if let Some(image) = last_frame {
                let _ = cx.update(|app| app.drop_image(image, None));
            }
        })
        .detach();
        Some(Self {
            stream,
            notice: None,
            status: String::new(),
            bindings: String::new(),
            child,
            commands,
            started,
            ortho: false,
            inspector: false,
            view: String::new(),
            generation: 0,
            dependencies: Default::default(),
            scene: scene.to_owned(),
            modified: bp_plat::plat::file_stamp(scene).ok().flatten(),
            embedded: STREAMED,
            board: String::new(),
            drawn: STREAMED,
            says: STREAMED,
            waits: started,
            top: 0,
            container: 0,
            frame: None,
            adopted: None,
            heard,
            marker: Default::default(),
            placed: None,
            root: (i32::MIN, 0),
        })
    }

    fn bind(&mut self, window: &mut Window, cx: &mut Context<Backplane>) -> Option<()> {
        if STREAMED { return Some(()); }
        let top = kicad_pane::top_of(window)?;
        if top == self.top {
            return Some(());
        }
        let container = nc::container_for(top, "sexcrandr")?;
        if self.container != 0 && container != self.container {
            nc::note_pane_on_screen(self.top, self.container, false);
            nc::move_frames(self.container, container);
            nc::destroy(self.container);
        }
        self.top = top;
        self.container = container;
        self.placed = None;
        let weak = cx.entity().downgrade();
        window.on_frame_drawn(move |w, cx| {
            weak.update(cx, |app, _| {
                let Some(p) = app
                    .screens
                    .studio
                    .child
                    .as_mut()
                    .filter(|p| p.container == container && p.top == top)
                else {
                    return false;
                };
                p.place(w);
                true
            })
            .unwrap_or(false)
        });
        Some(())
    }

    fn place(&mut self, w: &Window) {
        let Some(frame) = self.frame else { return };
        let rect = |b: &Bounds<Pixels>| {
            nc::pane_rect_from_f32(
                b.origin.x.into(),
                b.origin.y.into(),
                b.size.width.into(),
                b.size.height.into(),
                w.scale_factor(),
            )
        };
        let at = self
            .marker
            .lock()
            .unwrap()
            .and_then(|id| w.hitbox_drawn_after(id))
            .and_then(|(b, over)| {
                let r = rect(&b)?;
                let over = over
                    .iter()
                    .filter_map(rect)
                    .filter(|o| *o == r || (o.w >= 12 && o.h >= 12))
                    .collect::<Vec<_>>();
                let keep = nc::cut(r, &over);
                (!keep.is_empty()).then_some((r, keep))
            });
        if at == self.placed {
            return;
        }
        nc::note_pane_on_screen(self.top, self.container, at.is_some());
        if let Some((r, keep)) = &at {
            nc::place_shaped(
                self.container,
                Some(*r),
                Some(frame),
                None,
                Some(keep),
                &mut self.root,
            );
        } else {
            nc::place(self.container, None, None, None, &mut self.root);
        }
        if at.is_some() != self.placed.is_some() {
            // out of sight it rests, but for the picture that is waited for
            let _ = self
                .commands
                .send(if at.is_some() || !self.drawn { "1" } else { "0" }.into());
        }
        self.placed = at;
    }

    fn tick(&mut self) -> bool {
        if !matches!(self.child.try_wait(), Ok(None)) {
            return false;
        }
        if self.frame.is_none() && self.container != 0 {
            self.frame = nc::adopt_window(self.child.id(), self.container, self.top)
                .first()
                .copied();
            // It draws its first picture unseen: until then the pane shows the picture before, or the regular view.
            if self.frame.is_some() {
                self.adopted = Some(Instant::now());
                let _ = self.commands.send("1".into());
            }
        }
        if self.container != 0 {
            nc::discard_events_for(self.container);
        }
        // A renderer from before it said anything, its window included: taken as drawn soon after its window is there.
        if mute(self.adopted, self.heard.load(Ordering::Relaxed)) {
            self.drawn = true;
        }
        // A software GPU can take longer to compile shaders before its first frame.
        let timeout = if cfg!(any(windows, target_os = "linux")) || self.frame.is_some() { 60 } else { 15 };
        self.ready() || self.waits.elapsed() < Duration::from_secs(timeout)
    }
}

/// How long a renderer may say nothing before it counts as one that never does.
const MUTE: Duration = Duration::from_secs(4);

/// Whether a renderer whose window the pane took in then is one that never says anything.
fn mute(adopted: Option<Instant>, heard: bool) -> bool {
    !heard && adopted.is_some_and(|at| at.elapsed() > MUTE)
}

#[derive(Default)]
pub struct Studio {
    thread: String,
    key: String,
    pcb: String,
    local: bool,
    child: Option<ChildPane>,
    job: String,
    request: u64,
    /// The last request for a scene: while it is `request`, the hub prepares one.
    scene: u64,
    /// The person's cancel until the hub answers it, which names the save that was being drawn: no check for a new one before.
    ended: u64,
    revision: Option<String>,
    checking: u64,
    pending_revision: Option<String>,
    missing: bool,
    checked: Option<Instant>,
    starts: std::collections::HashMap<u64, String>,
    force: bool,
    since: Option<Instant>,
    shot: usize,
    still: bool,
    high: bool,
    pub fallback: bool,
    /// The hub has no renderer at all (it is not part of the release), and whether the person pressed for it (`trouble`).
    absent: bool,
    pressed: bool,
    status: String,
    /// The streamed studio's controls: they outlive the renderer, and the next one is told of them.
    stage: panel::Stage,
    /// The last render ended without a picture, and what it was to be, and whether forced: Retry asks for that again.
    retry: bool,
    again: Option<(Ask, bool)>,
    forced: bool,
    /// The parts drawn as simple shapes, having no 3D model; empty when every part has its own.
    standins: String,
    /// Those of a picture on its way.
    coming: String,
    blob: String,
    /// What the picture `blob` was asked as, and the picture before it: that one stays on show until the next is here.
    drawn: Ask,
    before: Option<(String, Ask)>,
    /// The picture `blob` is on its way from the hub.
    loading: bool,
    /// SexyRendr draws this board, or is getting ready to. Otherwise the regular 3D view has the pane.
    on: bool,
    /// The hub has a renderer, so the choice is offered; `probing` is the request that asks. Kept when the board changes.
    offered: bool,
    probing: u64,
    /// The connection went before it was answered.
    unasked: bool,
    /// The boards (`here`) whose render was cancelled: coming back to one does not start another.
    stopped: std::collections::HashSet<String>,
    timer: u64,
    parked: Option<Instant>,
    width: f32,
    more: bool,
}

fn standins(r: &Value) -> String {
    let n = r["count"].as_u64().unwrap_or(0);
    if n == 0 {
        return String::new();
    }
    let refs: Vec<&str> = r["refs"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let more = if n > refs.len() as u64 { "…" } else { "" };
    let parts = format!("{}{more}", refs.join(", "));
    crate::i18n::tf("sexcrandr.standins", &[("n", n.into()), ("parts", parts.as_str().into())])
}

/// The corner's line: the renderer's status, which stays once a picture is done, and the parts drawn without a model.
fn badge(status: &str, standins: &str) -> String {
    [status, standins].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
}

fn pcb_key(key: &str) -> Option<&str> {
    let file = key.splitn(3, '|').nth(2)?;
    (file.is_empty() || file.to_ascii_lowercase().ends_with(".kicad_pcb")).then_some(key)
}

/// The tile name `studio_view` is asked with for the Render panel of the dock. // i18n-ok: an id
pub const DOCK: &str = "dock:render"; // i18n-ok: an id
/// The panel shows the project's own board whatever page is open; the hub finds the file.
fn dock_key(thread: &str) -> String { format!("render|{thread}|") } // i18n-ok: an id

const ASIDE: &str = "dock:3d"; // i18n-ok: an id

/// A detached tab isn't a viewer tile. Match the presenter's 3D key for the board
/// on screen, including any explicit file, so switching tabs keeps the same scene.
/// With no board key the hub resolves the project's board, as for the Render panel.
fn aside_key(v: &Value, thread: &str) -> String {
    if let Some(key) = v["key"].as_str().and_then(pcb_key)
        && let Some(("0" | "5", source)) = key.split_once('|')
    {
        return format!("2|{source}"); // i18n-ok: plot key
    }
    format!("aside|{thread}|") // i18n-ok: an id
}

/// Only one of the three surfaces may drive the window's renderer in a frame.
fn owns_studio(tile: Option<&str>, panel: bool, page: bool) -> bool {
    match tile {
        Some(DOCK) => panel,
        Some(ASIDE) => !panel && !page,
        _ => !panel,
    }
}

fn auto_render(tile: Option<&str>, choice: &str) -> bool {
    tile == Some(DOCK) || choice == "sexyrendr" // i18n-ok: stored setting
}

fn board_key(v: &Value) -> Option<&str> {
    let key = match v["open"].as_str()? {
        "3d" => v["key"].as_str()?,
        "split" => v["panes"][2]["key"].as_str()?,
        _ => return None,
    };
    pcb_key(key)
}

/// What a capture was asked as: a still of its own, in full size, and its camera.
type Ask = (bool, bool, usize);

/// What the 3D page draws for a board: the choice of renderer, and SexyRendr's picture when it has one. Without a picture the page
/// draws its regular 3D view.
#[derive(Default)]
pub struct Pane {
    pub choice: Option<AnyElement>,
    pub picture: Option<AnyElement>,
}

impl Studio {
    pub fn reclaim(&self, window: &Window) {
        if let Some(p) = &self.child {
            if p.container != 0 && nc::has_live_focus(p.container) {
                if let Some(top) = kicad_pane::top_of(window) {
                    nc::hand_back(top);
                }
            }
        }
    }

    pub fn rehome(&mut self, w: &mut Window, cx: &mut Context<Backplane>) {
        if let Some(p) = self.child.as_mut() {
            let _ = p.bind(w, cx);
        }
    }
    fn ask(&mut self, tx: &tokio::sync::mpsc::Sender<Command>, action: &str) {
        let tag = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = json!({"action":action,"thread":self.thread,"pcb":self.pcb,"job":self.job,
            "force":self.force,"shot":SHOTS[self.shot],"mode":"pathtrace","high":self.high});
        if tx
            .try_send(Command::Ask("sexcrandr.pane".into(), p, tag))
            .is_err()
        {
            self.fail();
            return;
        }
        if action == "start" {
            self.starts.insert(tag, self.thread.clone());
        }
        if matches!(action, "scene" | "start") {
            self.forced = std::mem::take(&mut self.force);
        }
        if action == "scene" {
            self.scene = tag;
        }
        self.request = tag;
        self.since = Some(Instant::now());
    }
    // A revision check never blocks camera commands or supersedes a render.
    // Its tag is retired on a new request, park, or board switch.
    fn watch(&mut self, tx: &tokio::sync::mpsc::Sender<Command>) {
        let Some(revision) = &self.revision else {
            return;
        };
        if self.request != 0
            // (an answer that never comes does not end the watch)
            || (self.ended != 0 && self.checked.is_none_or(|at| at.elapsed() < Duration::from_secs(10)))
            || (!self.job.is_empty() && self.blob.is_empty())
            || self.parked.is_some()
            || self.fallback
            || self.checked.is_some_and(|at| {
                at.elapsed() < Duration::from_millis(if self.checking == 0 { 550 } else { 5000 })
            })
        {
            return;
        }
        let tag = NEXT.fetch_add(1, Ordering::Relaxed);
        let args =
            json!({"action":"revision","revision":revision,"thread":self.thread,"pcb":self.pcb});
        if tx
            .try_send(Command::Ask("sexcrandr.pane".into(), args, tag))
            .is_ok()
        {
            self.checking = tag;
            self.checked = Some(Instant::now());
        }
    }

    fn watch_answer(&mut self, tx: &tokio::sync::mpsc::Sender<Command>, phase: &str) -> bool {
        self.checking = 0;
        match phase {
            "changed" => self.start(tx),
            "board" if !self.missing => {
                if !self.job.is_empty() {
                    self.ask(tx, "cancel");
                    self.request = 0;
                    self.job.clear();
                }
                self.retry = false;
                self.missing = true;
                self.revision = Some(String::new());
                self.status = t("android.viewer.noboard");
                self.blob.clear();
                self.before = None;
                if let Some(p) = &self.child {
                    *p.marker.lock().unwrap() = None;
                }
            }
            _ => return false,
        }
        true
    }

    fn retire_stale(
        &mut self,
        tx: &tokio::sync::mpsc::Sender<Command>,
        id: u64,
        reply: &Value,
    ) -> bool {
        let owner = self.starts.remove(&id);
        if self.request != id {
            if let (Some(thread), Some(job)) = (owner, reply["result"]["job"].as_str()) {
                let mut stale = Studio {
                    thread,
                    job: job.into(),
                    ..Default::default()
                };
                stale.ask(tx, "cancel");
            }
            return true;
        }
        false
    }
    /// Whether the 3D page says the renderer did not start: not when there is none to start, unless the person asked for it.
    pub fn trouble(&self) -> bool {
        self.fallback && (!self.absent || self.pressed)
    }
    /// A renderer that just started is put where the controls stand; what the last one said of its board is forgotten.
    fn greet(&mut self) {
        (self.stage.state.meta, self.stage.state.prog, self.stage.state.selected_part) = (None, None, None);
        if let Some(p) = self.child.as_ref().filter(|_| STREAMED) {
            for line in self.stage.state.replay() { let _ = p.commands.send(line + "\n"); }
        }
    }
    fn fail(&mut self) {
        self.child = None;
        self.request = 0;
        self.before = None;
        self.status.clear();
        self.fallback = true;
    }
    /// What was cancelled had prepared this save of the board: it is not taken for a new one.
    fn saw(&mut self, id: u64, reply: &Value) {
        if (id == self.ended || id == self.scene) && self.request == 0 && self.revision.is_some()
            && let Some(prepared) = reply["result"]["revision"].as_str()
        {
            self.revision = Some(prepared.into());
            self.checking = 0; // a check still out asked about the save before: its answer would start this one again
        }
        if id == self.ended {
            self.ended = 0;
        }
    }
    fn here(&self) -> String {
        format!("{}|{}", self.thread, self.key)
    }
    /// The hub stops what it does for this board: a capture, or a scene in preparation (a request without a job).
    fn stop(&mut self, tx: &tokio::sync::mpsc::Sender<Command>) -> u64 {
        let mut told = 0;
        if !self.job.is_empty() || (self.request != 0 && self.request == self.scene) {
            self.ask(tx, "cancel");
            told = self.request;
        }
        self.request = 0;
        self.ended = 0;
        self.job.clear();
        self.status.clear();
        self.retry = false;
        told
    }
    /// Back to the picture there was before the render that ended without one.
    fn restore(&mut self) {
        self.again = Some(((self.still, self.high, self.shot), self.forced || self.force));
        if self.child.as_ref().is_some_and(|p| p.board != self.key) {
            self.child = None;
        }
        if self.child.as_ref().is_some_and(ChildPane::ready) {
            (self.still, self.high) = (false, false);
            self.blob.clear();
        } else {
            if let Some((blob, drawn)) = self.before.take() {
                (self.blob, self.drawn) = (blob, drawn);
            }
            if !self.blob.is_empty() {
                (self.still, self.high, self.shot) = self.drawn;
            }
        }
    }
    /// A render ended without a picture, with the one before still there: why, and Retry.
    fn broke(&mut self, why: String) {
        self.job.clear();
        self.restore();
        self.status = why;
        self.retry = true;
    }
    /// The connection ended, and with it every answer still to come.
    fn lost(&mut self) {
        self.starts.clear();
        (self.checking, self.ended) = (0, 0);
        self.unasked |= std::mem::take(&mut self.probing) != 0;
        let waited = self.request != 0 || (!self.job.is_empty() && self.blob.is_empty());
        self.request = 0;
        self.job.clear();
        if self.on && !self.fallback && waited {
            self.broke(capture_label("error", &t("notify.failed")));
        }
    }
    /// Whether a render or its scene is under way: what Cancel ends.
    fn pending(&self) -> bool {
        self.on
            && !self.fallback
            && (self.request != 0
                || self.loading
                || (!self.job.is_empty() && self.blob.is_empty())
                || self.child.as_ref().is_some_and(|p| !p.ready()))
    }
    /// Cancel: the picture before this render stays, and a save it was for is not rendered again. With none, the regular view has the pane.
    fn cancel(&mut self, tx: &tokio::sync::mpsc::Sender<Command>) {
        let told = self.stop(tx);
        self.ended = told;
        self.checking = 0;
        self.fallback = false;
        if let Some(attempted) = self.pending_revision.take() {
            self.revision = Some(attempted);
        }
        self.checked = Some(Instant::now());
        if std::mem::take(&mut self.loading) {
            self.blob.clear();
        }
        self.restore();
        self.again = None;
        if self.blob.is_empty() && !self.child.as_ref().is_some_and(ChildPane::ready) {
            self.regular(tx);
            self.stopped.insert(self.here());
        }
    }
    /// The regular 3D view takes the pane.
    fn regular(&mut self, tx: &tokio::sync::mpsc::Sender<Command>) {
        self.stop(tx);
        (self.child, self.before, self.revision, self.pending_revision) = (None, None, None, None);
        self.blob.clear();
        self.standins.clear();
        (self.on, self.fallback, self.still, self.high, self.loading, self.missing, self.more) = Default::default();
        (self.checking, self.shot) = (0, 0);
        // the choice stays there, also when a render was the first thing the window asked of the hub
        if !self.offered && self.probing == 0 {
            self.probe(tx);
        }
    }
    /// Look after what runs: the program, a request without an answer, a capture's progress. False when there is nothing to look after.
    fn tick(&mut self, tx: &tokio::sync::mpsc::Sender<Command>) -> bool {
        if self.fallback || !self.on {
            return false;
        }
        if self.child.as_mut().is_some_and(|p| !p.tick()) {
            self.child = None;
            // a still being made does not need it
            if !self.still {
                self.fail();
                return true;
            }
        }
        if self.request != 0 {
            // an open view goes on while its next scene is made, however long that takes; the hub gives a preparation 5 minutes itself
            let patience = Duration::from_secs(if self.request == self.scene { 330 } else { 120 });
            if self.child.is_none() && self.since.is_some_and(|s| s.elapsed() > patience) {
                self.stop(tx);
                self.fail();
            }
        } else if !self.job.is_empty() && self.blob.is_empty() {
            self.ask(tx, "poll");
        } else {
            // a finished picture is still watched for a save of the board
            return self.child.is_some() || self.revision.is_some();
        }
        true
    }
    /// Ask whether the hub has a renderer, without starting one.
    fn probe(&mut self, tx: &tokio::sync::mpsc::Sender<Command>) {
        let tag = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = json!({"action":"status","quick":true,"thread":self.thread,"pcb":self.pcb});
        if tx.try_send(Command::Ask("sexcrandr.pane".into(), p, tag)).is_ok() {
            self.probing = tag;
        }
    }
    fn clear(&mut self, tx: &tokio::sync::mpsc::Sender<Command>) {
        self.stop(tx);
        // A start can finish after switching boards. Its reply still needs
        // the original owner to release the hub's single capture slot.
        let starts = std::mem::take(&mut self.starts);
        let stage = std::mem::take(&mut self.stage);
        let stopped = std::mem::take(&mut self.stopped);
        *self = Self {
            starts,
            stage,
            stopped,
            offered: self.offered,
            unasked: self.unasked,
            ..Default::default()
        };
    }
    /// Bind once per source, even when ownership moves between the page and its side tab.
    /// A parked renderer needs its dependencies checked before its picture can return.
    fn bind_board(&mut self, tx: &tokio::sync::mpsc::Sender<Command>, thread: &str, key: &str, local: bool, chosen: bool) -> Option<bool> {
        if self.parked.is_some() || self.key != key || self.thread != thread || self.local != local {
            // pressed while its board was not on the page: this is the page it was pressed for
            let asked = (self.thread.is_empty() && self.pressed).then_some((self.still, self.high, self.shot, self.force));
            let pressed = asked.is_some() || (self.parked.is_some() && self.pressed);
            let resume = self.parked.is_some() && self.key == key;
            let width = self.width;
            let warm = if local && self.local && self.thread == thread {
                self.child.take()
            } else {
                None
            };
            self.clear(tx);
            self.width = width;
            self.child = warm;
            self.thread = thread.into();
            self.key = key.into();
            self.local = local;
            self.pcb = key.splitn(3, '|').nth(2)?.into();
            (self.still, self.high, self.shot, self.force) = asked.unwrap_or_default();
            self.pressed = pressed;
            if pressed || (chosen && !self.stopped.contains(&self.here())) {
                self.start(tx);
            } else {
                self.child = None;
                self.probe(tx);
            }
            return Some(resume);
        }
        Some(false)
    }

    fn start(&mut self, tx: &tokio::sync::mpsc::Sender<Command>) {
        self.checking = 0;
        self.stop(tx);
        self.again = None;
        if !self.local {
            self.child = None;
        }
        self.on = true;
        self.stopped.remove(&self.here());
        let (blob, loading) = (std::mem::take(&mut self.blob), std::mem::take(&mut self.loading));
        // one that has not arrived yet was never on show
        if !blob.is_empty() && !loading {
            self.before = Some((blob, self.drawn));
        }
        self.fallback = false;
        self.absent = false;
        self.status = t("sexcrandr.starting");
        self.ask(
            tx,
            if self.local && !self.still {
                "scene"
            } else {
                "status"
            },
        );
    }
}

impl Backplane {
    pub(crate) fn studio_close(&mut self) {
        self.screens.studio.clear(&self.tx);
    }
    pub(crate) fn studio_leave_editor(&mut self, cx: &mut Context<Self>) {
        // Backplane-eCAD stays with its documents, out of sight, and is there again on the way back (`kicad_for`)
        if self.kicad_for(&self.data["thread"], cx).is_some_and(|p| !p.read(cx).is_native()) {
            self.kicad_view(cx);
        }
    }

    pub(crate) fn studio_action(&mut self, action: &str, cx: &mut Context<Self>) {
        let st = &mut self.screens.studio;
        if STREAMED && st.child.is_some()
            && let Some(act) = panel::act_of(action)
        {
            self.studio_act(act, cx);
            return;
        }
        if action == "more" {
            st.more = !st.more;
            if let Some(frame) = st.child.as_ref().and_then(|p| p.frame) {
                nc::focus(frame);
            }
            cx.notify();
            return;
        }
        st.more = false;
        let shown = self.studio_shown();
        // (the 3D page's choice: the Render panel's own start does not change it)
        if matches!(action, "regular" | "open") && !crate::screens::shell::render_docked(self) {
            let choice = if action == "open" { "sexyrendr" } else { "regular" }; // i18n-ok: stored setting
            if self.local.board_3d != choice {
                self.local.board_3d = choice.into();
                self.local.save();
            }
        }
        let st = &mut self.screens.studio;
        match action {
            "regular" => st.regular(&self.tx),
            "cancel" => st.cancel(&self.tx),
            _ => {}
        }
        if matches!(action, "regular" | "cancel") {
            cx.notify();
            return;
        }
        if SHOTS.contains(&action)
            || matches!(action, "fit" | "ortho" | "inspector" | "export" | "copy")
        {
            if let Some(p) = &mut st.child {
                let _ = p.commands.send(format!("{action}\n"));
                if let Some(frame) = p.frame {
                    nc::focus(frame);
                }
            } else if let Some(i) = SHOTS.iter().position(|&v| v == action) {
                st.shot = i;
                st.start(&self.tx);
            }
            cx.notify();
            return;
        }
        // in a panel of its own the editor stays where it is
        let docked = action != "png" && crate::screens::shell::render_docked(self);
        if !docked && !self.studio_beside_page() { self.studio_leave_editor(cx); }
        let st = &mut self.screens.studio;
        st.pressed = true;
        // chosen again where it already draws, or is about to: nothing to start
        if shown && action == "open" && st.on && !st.fallback && !st.retry && !(st.still && st.local) {
            cx.notify();
            return;
        }
        match action {
            "next" => st.shot = (st.shot + 1) % SHOTS.len(),
            "refresh" => {
                st.force = true;
                self.screens.images.retry();
            }
            "png" => {
                st.high = true;
                st.still = true;
            }
            "retry" => {
                if let Some(((still, high, shot), force)) = st.again.take() {
                    (st.still, st.high, st.shot, st.force) = (still, high, shot, force);
                }
            }
            _ => {
                st.high = false;
                st.still = false;
                st.shot = 0;
            }
        }
        if docked {
            if !st.thread.is_empty() { st.start(&self.tx); }
            cx.notify();
            return;
        }
        if shown {
            st.start(&self.tx);
        } else {
            let st = &mut self.screens.studio;
            // A live view kept for a quick return is taken up again. Anything else starts when the page draws its board.
            if !st.thread.is_empty() && (st.parked.is_none() || action == "png") {
                let asked = (st.still, st.high, st.shot, st.force);
                st.clear(&self.tx);
                (st.still, st.high, st.shot, st.force) = asked;
            }
            st.pressed = true;
            self.rail_press("view-kind", "3d", cx);
        }
        if self.screens.detach.window.is_some() {
            self.viewer_show_window(cx);
        }
        cx.notify();
    }

    pub(crate) fn studio_answer(&mut self, id: u64, reply: &Value, cx: &mut Context<Self>) -> bool {
        if id >> 48 != 0x5352 {
            return false;
        }
        let st = &mut self.screens.studio;
        if st.checking == id {
            st.pending_revision = reply["result"]["revision"].as_str().map(String::from);
            if st.watch_answer(&self.tx, reply["result"]["phase"].as_str().unwrap_or("")) {
                cx.notify();
            }
            return true;
        }
        let r = &reply["result"];
        let phase = r["phase"].as_str().unwrap_or_default();
        if st.probing == id {
            st.probing = 0;
            st.offered = phase == "ready";
            cx.notify();
            return true;
        }
        st.saw(id, reply);
        if st.retire_stale(&self.tx, id, reply) {
            return true;
        }
        st.request = 0;
        st.absent = r["absent"] == true;
        st.offered = !st.absent && (st.offered || matches!(phase, "ready" | "scene"));
        if let Some(job) = r["job"].as_str() {
            st.job = job.into();
        }
        if matches!(phase, "scene" | "done") {
            st.revision = r["revision"].as_str().map(String::from);
            let missing = standins(&r["standins"]);
            if phase == "scene" {
                st.standins = missing;
            } else {
                st.coming = missing;
            }
            st.missing = false;
            st.pending_revision = None;
        }
        match phase {
            "scene" if st.local && !st.still => {
                if st.pcb.is_empty()
                    && let Some(pcb) = r["pcb"].as_str()
                {
                    st.pcb = pcb.into();
                }
                let dependencies: Vec<FileStamp> =
                    serde_json::from_value(r["dependencies"].clone()).unwrap_or_default();
                let scene = r["scene"]
                    .as_str()
                    .map(Path::new)
                    .filter(|p| p.is_absolute() && p.is_file());
                let reused = scene
                    .and_then(Path::to_str)
                    .filter(|s| !s.contains(['\n', '\r']) && s.len() < 16000)
                    .zip(st.child.as_mut())
                    .is_some_and(|(s, p)| {
                        let path = Path::new(s);
                        let modified = bp_plat::plat::file_stamp(path).ok().flatten();
                        if p.scene == path
                            && modified.is_some()
                            && p.modified == modified
                            && *p.dependencies == dependencies
                        {
                            return true;
                        }
                        // Older companion builds have no control pipe.
                        if !p.embedded {
                            return false;
                        }
                        // For another board its picture is not shown until it says it has one of this.
                        if p.board != st.key {
                            if !p.says || !p.ready() {
                                return false;
                            }
                            (p.drawn, p.waits) = (false, Instant::now());
                            if STREAMED {
                                p.stream.image = None;
                            } else {
                                let _ = p.commands.send("1".into());
                            }
                        }
                        p.scene = path.into();
                        p.modified = modified;
                        p.commands.send(format!("load {s}\n")).is_ok() // i18n-ok: child IPC command
                    });
                if !reused {
                    let home = r["home"].as_str().map(PathBuf::from).or_else(hub_home);
                    st.child = scene.and_then(|path| ChildPane::start(path, home.as_deref(), cx));
                    st.greet();
                }
                if let Some(child) = &mut st.child {
                    child.generation = id;
                    child.board = st.key.clone();
                    child.dependencies = Arc::new(dependencies);
                } else {
                    st.still = true;
                    st.revision = None;
                    st.start(&self.tx);
                }
            }
            "" | "failed" | "board" if st.revision.is_some() => {
                // A save may race the exporter. Keep the session and its
                // controls alive. Retry on the next edit, not in a tight loop.
                if let Some(attempted) = st.pending_revision.take() {
                    st.revision = Some(attempted);
                }
                st.checked = Some(Instant::now());
                st.broke(capture_label("error", &t("notify.failed")));
            }
            _ if st.local && !st.still => {
                // Even loopback hubs may have a different filesystem or no
                // local scene. Give the headless API a chance before the mesh.
                st.still = true;
                st.start(&self.tx);
            }
            "ready" => st.ask(&self.tx, "start"),
            "done" => {
                st.status.clear();
                st.blob = r["blob"]
                    .as_str()
                    .filter(|s| {
                        s.strip_prefix("/blob/").is_some_and(|v| {
                            !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric())
                        })
                    })
                    .unwrap_or_default()
                    .into();
                st.drawn = (st.still, st.high, st.shot);
                st.loading = true;
                if st.blob.is_empty() {
                    st.broke(capture_label("error", &t("notify.failed")));
                }
            }
            "busy" => {
                st.broke(capture_label("busy", &t("gpui.keybinds.busy")));
            }
            "failed" | "unavailable" | "board" | "cancelled" | "" => st.fail(),
            _ if !st.job.is_empty() => {
                let mut label = match phase {
                    "parts" | "geometry" | "maps" | "solder" => t(&format!("sexcrandr.{phase}")),
                    "denoise" | "encode" => capture_label(phase, &t("mech.rendering")),
                    _ => capture_label("render", &t("mech.rendering")),
                };
                if let (Some(i), Some(n)) = (r["step"].as_u64(), r["total"].as_u64()) {
                    label.push_str(&format!(" {i}/{n}"));
                }
                // the save it draws: cancelled now, that one is not rendered again
                if let Some(prepared) = r["revision"].as_str() {
                    st.pending_revision = Some(prepared.into());
                }
                st.status = label;
            }
            _ => st.fail(),
        }
        cx.notify();
        true
    }

    fn studio_tick(&mut self, cx: &mut Context<Self>) {
        let st = &mut self.screens.studio;
        if st.timer != 0 {
            return;
        }
        let timer = NEXT.fetch_add(1, Ordering::Relaxed);
        st.timer = timer;
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                if !weak
                    .update(cx, |app, cx| {
                        let st = &mut app.screens.studio;
                        if st.timer != timer {
                            return false;
                        }
                        if st
                            .parked
                            .is_some_and(|at| at.elapsed() >= Duration::from_secs(12))
                        {
                            st.clear(&app.tx);
                            return false;
                        }
                        st.watch(&app.tx);
                        let was = (st.fallback, st.child.as_ref().is_some_and(ChildPane::ready));
                        let goes_on = st.tick(&app.tx);
                        if was != (st.fallback, st.child.as_ref().is_some_and(ChildPane::ready)) {
                            cx.notify();
                        }
                        if !goes_on {
                            st.timer = 0;
                            return false;
                        }
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn studio_beside_page(&self) -> bool {
        self.screens.shell.on && crate::screens::shell::on_show(self, "view:3d") // i18n-ok: a tab id
            && board_key(&self.data["thread"]["viewer"]).is_none()
            && !crate::screens::shell::render_docked(self)
    }

    /// Whether the page `v` has a 3D view of the board the studio is bound to; `seen`: one that is drawn, not behind a maximized tile.
    fn studio_has(&self, v: &Value, seen: bool) -> bool {
        let st = &self.screens.studio;
        if st.key.starts_with("render|") { // i18n-ok: an id
            return crate::screens::shell::render_docked(self);
        }
        if self.studio_beside_page() {
            return st.key == aside_key(v, &st.thread);
        }
        if crate::screens::viewer::is_tiled(v) {
            let max = v["layout"]["maximized"].as_str();
            v["tiles"].as_object().is_some_and(|tiles| {
                tiles.iter().any(|(id, row)| {
                    row["kind"] == "3d"
                        && (!seen || max.is_none_or(|m| m == id.as_str()))
                        && self.screens.plots.tile_keys(id).first() == Some(&st.key)
                })
            })
        } else {
            board_key(v) == Some(&st.key)
                && (!seen || v["open"] != "split" || crate::screens::viewer::split_visible().contains(&"3d"))
        }
    }

    /// Whether the studio's board is on the page now, so that a press acts there.
    fn studio_shown(&self) -> bool {
        let (st, th) = (&self.screens.studio, &self.data["thread"]);
        !st.thread.is_empty()
            && st.parked.is_none()
            && attach::raw_id(th["id"].as_str().unwrap_or("")) == st.thread
            && !th["diff"].is_object()
            && self.studio_has(&th["viewer"], true)
    }

    /// The connection to the hub ended.
    pub(crate) fn studio_lost(&mut self) {
        self.screens.studio.lost();
    }

    pub(crate) fn studio_sync(&mut self) {
        let st = &self.screens.studio;
        if st.thread.is_empty() {
            return;
        }
        let th = &self.data["thread"];
        let v = &th["viewer"];
        let active = self.studio_has(v, false);
        if attach::raw_id(th["id"].as_str().unwrap_or("")) != st.thread || th["diff"].is_object() {
            self.studio_close();
        } else if !active && st.parked.is_none() {
            // One bounded warm slot for quick tab switches. The normal
            // frame callback hides the native surface, and studio_tick
            // continues reaping the process until it expires.
            let st = &mut self.screens.studio;
            if let Some(p) = st.child.as_mut().filter(|p| p.ready() && st.request == 0) {
                st.checking = 0;
                p.generation = 0;
                *p.marker.lock().unwrap() = None;
                st.parked = Some(Instant::now());
                st.pressed = false;
            } else {
                self.studio_close();
            }
        }
    }

    pub(crate) fn studio_view(
        &mut self,
        tile: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Pane {
        if !owns_studio(tile, crate::screens::shell::render_docked(self), board_key(&self.data["thread"]["viewer"]).is_some()) {
            return Pane::default();
        }
        match self.studio_picture(tile, window, cx) {
            Some(picture) => Pane { choice: self.studio_choice(tile == Some(DOCK), cx), picture },
            None => Pane::default(),
        }
    }

    /// Never substitute the active mechanical part or a different project's model.
    pub(crate) fn studio_aside(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Pane {
        if !self.studio_beside_page() || self.data["thread"]["diff"].is_object() {
            return Pane::default();
        }
        let mut pane = self.studio_view(Some(ASIDE), window, cx);
        if pane.picture.is_none() {
            pane.picture = self.screens.solids.get(&self.screens.studio.key).cloned().map(|s| s.into_any_element());
        }
        pane
    }

    /// The Render panel (the shell's): always SexyRendr's picture, whatever the 3D page is set to, and where there is none, the way to ask for it.
    pub(crate) fn studio_docked(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Pane { choice, picture } = self.studio_view(Some(DOCK), window, cx);
        let st = &self.screens.studio;
        let show_start = !st.pending() && !(choice.is_some() && (st.trouble() || st.retry));
        let look = crate::screens::kit::Look::of(self.light());
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(choice)
            .child(div().flex_1().min_h_0().w_full().children(picture.or_else(|| show_start.then(|| {
                div()
                    .id("studio-retry")
                    .map(|d| look.key(d, false))
                    .px_2()
                    .py_1()
                    .text_size(crate::scale::tpx(12.))
                    .cursor_pointer()
                    .child(format!("{BRAND} · {}", t("tools.retry"))) // i18n-ok: the product's name before a word of the catalog
                    .on_click(cx.listener(|app, _, _, cx| app.studio_action("open", cx)))
                    .into_any_element()
            }))))
            .into_any_element()
    }

    /// The row over a board's 3D view, whoever draws it: which renderer, and what SexyRendr is doing with a way to stop it.
    fn studio_choice(&mut self, docked: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let light = self.light();
        let look = crate::screens::kit::Look::of(light);
        let st = &self.screens.studio;
        let trouble = st.trouble();
        let drawing = st.on && !st.fallback;
        if (docked || !st.offered) && !drawing && !trouble {
            return None;
        }
        let button = |cx: &mut Context<Self>, id: &'static str, label: String, active: bool| {
            div()
                .id(id)
                .when(crate::art::rects_on(), |d| {
                    d.relative().child(crate::art::probe_rect(format!("studio:{id}")))
                })
                .flex_none()
                .px_2()
                .py_1()
                .map(|d| look.key(d, active))
                .cursor_pointer()
                .child(label)
                .on_click(cx.listener(move |app, _, _, cx| app.studio_action(id, cx)))
        };
        let pending = st.pending();
        let retry = !pending && (trouble || st.retry);
        // the panel has no choice to offer, so its row is there only for what it says
        if docked && !pending && !retry && !st.missing {
            return None;
        }
        let say = if trouble {
            t("sexcrandr.failed")
        } else if pending || retry || st.missing {
            st.status.clone()
        } else {
            String::new()
        };
        let row = div()
            .id("studio-choice")
            .bg(look.tools())
            .flex_none()
            .w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .px_1()
            .py_1()
            .text_size(crate::scale::tpx(12.))
            .when(!docked, |d| {
                d.child(button(cx, "regular", t("sexcrandr.regular"), !drawing)).child(button(cx, "open", BRAND.into(), drawing))
            })
            .when(pending, |d| d.child(crate::screens::kit::squinner(light, "studio-3d", 14.)))
            .child(div().flex_1().min_w_0().px_1().truncate().text_color(look.c("dim")).child(say))
            .when(pending, |d| d.child(button(cx, "cancel", t("common.cancel"), false)))
            .when(retry, |d| d.child(button(cx, "retry", t("tools.retry"), false)));
        Some(row.into_any_element())
    }

    /// None: no board here. Some(None): the regular 3D view draws it, also while SexyRendr has nothing to show yet.
    fn studio_picture(
        &mut self,
        tile: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Option<AnyElement>> {
        let th = &self.data["thread"];
        let v = &th["viewer"];
        if tile.is_none()
            && v["open"] == "split"
            && !crate::screens::viewer::split_visible().contains(&"3d")
        {
            self.studio_close();
            return None;
        }
        let own;
        let key = if tile == Some(DOCK) {
            own = dock_key(attach::raw_id(th["id"].as_str()?));
            own.as_str()
        } else if tile == Some(ASIDE) {
            own = aside_key(v, attach::raw_id(th["id"].as_str()?));
            own.as_str()
        } else if let Some(id) = tile {
            pcb_key(self.screens.plots.tile_keys(id).first()?)?
        } else {
            board_key(v)?
        };
        let thread = attach::raw_id(th["id"].as_str()?);
        let target = self.screens.attacher.target.as_ref();
        let local = cfg!(any(target_os = "linux", windows, target_os = "macos"))
            && self.screens.offers.on_home.is_none()
            && target.is_some_and(|t| kicad_pane::local(Some(&t.addr), th))
            && (STREAMED || kicad_pane::top_of(window).is_some());
        let chosen = auto_render(tile, &self.local.board_3d);
        let light = self.light();
        let c = |n: &str| theme::color(light, n);
        let connected = self.status == "Connected"; // i18n-ok: protocol status
        let st = &mut self.screens.studio;
        let resume = st.bind_board(&self.tx, thread, key, local, chosen)?;
        if resume && let Some(p) = st.child.as_ref() {
            let files = p.dependencies.clone();
            let request = st.request;
            cx.spawn(async move |weak, cx| {
                if cx
                    .background_executor()
                    .spawn(async move { unchanged(&files) })
                    .await
                {
                    let _ = weak.update(cx, |app, cx| {
                        let st = &mut app.screens.studio;
                        if st.request == request
                            && let Some(p) = &mut st.child
                        {
                            p.generation = request;
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        if connected && std::mem::take(&mut st.unasked) && !st.on {
            st.probe(&self.tx);
        }
        let button = |cx: &mut Context<Self>, id: &'static str, label: String| {
            div()
                .id(id)
                .when(crate::art::rects_on(), |d| {
                    d.relative()
                        .child(crate::art::probe_rect(format!("studio:{id}")))
                })
                .max_w_full()
                .truncate()
                .px_2()
                .py_1()
                .cursor_pointer()
                .hover(|s| s.bg(c("raise")))
                .child(label)
                .on_click(cx.listener(move |app, _, _, cx| app.studio_action(id, cx)))
        };
        let mut panel = div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .text_size(crate::scale::tpx(12.))
            .text_color(c("dim"));
        if st.fallback || !st.on {
            return Some(None);
        }
        let mut still = None;
        let was_loading = std::mem::take(&mut st.loading);
        if !st.blob.is_empty() {
            match self.screens.images.get(target, &st.blob) {
                images::Slot::Ready(image) => {
                    still = Some((image, st.blob.clone(), st.drawn.2));
                    st.before = None;
                    st.child = None;
                    if was_loading {
                        st.standins = std::mem::take(&mut st.coming);
                        st.status.clear();
                    }
                }
                images::Slot::Failed => {
                    // forgotten, or the same picture made again would fail without being fetched
                    self.screens.images.retry();
                    st.blob.clear();
                    st.broke(capture_label("error", &t("notify.failed")));
                    cx.notify();
                }
                _ => {
                    st.loading = true;
                    st.status = capture_label("download", &t("gpui.c.solidcraft.downloading"));
                }
            }
        }
        if let Some(p) = st.child.as_mut() {
            if !STREAMED && p.bind(window, cx).is_none() {
                st.fail();
                return Some(None);
            }
            if p.frame.is_none() {
                p.tick();
            }
            if !st.missing && p.ready() && p.board == st.key && (p.generation != 0 || st.request == 0) {
                if !st.still {
                    st.before = None;
                }
                if STREAMED {
                    self.studio_tick(cx);
                    return Some(Some(self.studio_stage(window, cx)));
                }
                let marker = p.marker.clone();
                let scheme = crate::mousecfg::solid();
                let config = json!({"drag":scheme.drags.map(|a| a.name()),"wheel":scheme.wheels.map(|a| a.name()),"invert":crate::mousecfg::invert(),"scale":crate::scale::s()}).to_string();
                if config != p.bindings {
                    let _ = p.commands.send(format!("bindings {config}\n")); // i18n-ok: child IPC
                    p.bindings = config;
                }
                let badge = p
                    .notice
                    .as_ref()
                    .map(|(_, msg)| msg.clone())
                    .unwrap_or_else(|| badge(&p.status, &st.standins));
                let mut tools = vec![
                    ("fit", t("viewer.fit"), false),
                    ("inspector", t("sexcrandr.studio"), p.inspector),
                ];
                for &shot in &SHOTS[..7] {
                    tools.push((shot, shot_label(shot), p.view == shot));
                }
                tools.extend([
                    ("ortho", t("viewer.c.proj.ortho"), p.ortho),
                    ("refresh", trs("Refresh"), st.request != 0),
                ]);
                let lengths = tools
                    .iter()
                    .map(|(_, s, _)| s.chars().count())
                    .collect::<Vec<_>>();
                let n = camera_count(&lengths, st.width, crate::scale::s());
                // Reserve Studio early when measuring, then group visible camera tools.
                if n > 2 {
                    let studio = tools.remove(1);
                    tools.insert((n - 1).min(9), studio);
                }
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .py_1()
                    .overflow_hidden();
                let mut extra = div().flex().flex_wrap().gap_1().px_1().pb_1();
                for (idx, (id, label, active)) in tools.into_iter().enumerate() {
                    let tool = button(cx, id, label)
                        .flex_none()
                        .border_1()
                        .border_color(c(if active { "accent" } else { "line" }))
                        .text_color(c(if active { "accent" } else { "text" }));
                    if idx < n {
                        row = row.child(tool)
                    } else {
                        extra = extra.child(tool)
                    }
                }
                let weak = cx.entity().downgrade();
                panel = panel.child(
                    canvas(
                        move |bounds, _, cx| {
                            let w: f32 = bounds.size.width.into();
                            cx.defer(move |cx| {
                                let _ = weak.update(cx, |app, cx| {
                                    let st = &mut app.screens.studio;
                                    if (st.width - w).abs() > 0.5 {
                                        st.width = w;
                                        cx.notify();
                                    }
                                });
                            });
                        },
                        |_, _, _, _| {},
                    )
                    .w_full()
                    .h(px(0.)),
                );
                if n < lengths.len() {
                    row = row.child(
                        button(cx, "more", "…".into())
                            .px_1()
                            .flex_none()
                            .border_1()
                            .border_color(c(if st.more { "accent" } else { "line" })),
                    );
                }
                row = row.child(div().flex_1().min_w_0());
                for (id, icon, label) in [
                    ("export", "download", t("common.save")),
                    ("copy", "copy", t("common.copy")),
                ] {
                    row = row.child(
                        div()
                            .id(id)
                            .when(crate::art::rects_on(), |d| {
                                d.relative()
                                    .child(crate::art::probe_rect(format!("studio:{id}")))
                            })
                            .flex_none()
                            .p_1()
                            .cursor_pointer()
                            .border_1()
                            .border_color(c("line"))
                            .hover(|s| s.bg(c("raise")))
                            .tooltip(crate::keys::tip_raw(&format!("{label} {PNG}"), "", light)) // i18n-ok: localized action and PNG format
                            .child(crate::art::icon(icon, 16. * crate::scale::s(), c("text")))
                            .on_click(cx.listener(move |app, _, _, cx| app.studio_action(id, cx))),
                    );
                }
                let mut viewport = div()
                    .relative()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        canvas(
                            move |b, w, _| {
                                *marker.lock().unwrap() =
                                    Some(w.insert_hitbox(b, HitboxBehavior::Normal).id);
                            },
                            |_, _, _, _| {},
                        )
                        .size_full(),
                    );
                if !badge.is_empty() {
                    viewport = viewport.child(
                        div()
                            .id("studio-status")
                            .occlude()
                            .absolute()
                            .when(p.inspector && st.width < 540., |d| d.bottom(relative(0.47)))
                            .when(!(p.inspector && st.width < 540.), |d| d.bottom_1())
                            .max_w_full()
                            .truncate()
                            .left_1()
                            .bg(c("raise"))
                            .text_color(c("text"))
                            .px_2()
                            .py_1()
                            .child(badge),
                    );
                }
                if st.more && n < lengths.len() {
                    viewport = viewport.child(
                        extra
                            .id("studio-overflow")
                            .occlude()
                            .absolute()
                            .right_0()
                            .top_0()
                            .max_w_full()
                            .max_h_full()
                            .overflow_y_scroll()
                            .pt_1()
                            .bg(c("raise"))
                            .border_1()
                            .border_color(c("line"))
                            .on_mouse_down_out(cx.listener(|app, _, _, cx| {
                                app.screens.studio.more = false;
                                cx.notify();
                            })),
                    );
                }
                self.studio_tick(cx);
                return Some(Some(panel.child(row).child(viewport).into_any_element()));
            }
        }
        if still.is_none()
            && let Some((blob, (_, _, shot))) = &st.before
            && let images::Slot::Ready(image) = self.screens.images.get(target, blob)
        {
            still = Some((image, blob.clone(), *shot));
        }
        let Some((image, blob, shot)) = still.filter(|_| !st.missing) else {
            self.studio_tick(cx);
            return Some(None);
        };
        let mut bar = div().flex().items_center().flex_wrap().gap_1();
        if st.local {
            bar = bar.child(button(cx, "open", trs("3D")));
        }
        for &name in SHOTS {
            bar = bar.child(
                button(cx, name, shot_label(name))
                    .when(name == SHOTS[st.shot], |b| b.text_color(c("accent"))),
            );
        }
        bar = bar.child(button(cx, "refresh", trs("Refresh")));
        let save = images::Save {
            img: image.clone(),
            name: format!("{}.png", SHOTS[shot]),
            src: target.cloned().map(|t| (t, blob.clone())),
            shrunk: self.screens.images.shrunk(&blob).is_some(),
            sent: false,
        };
        let copy = save.clone();
        let key = format!("studio-{blob}");
        let label = media_copy::label(&self.screens.media_copy, &key);
        bar = bar
            .child(
                div()
                    .id("studio-save")
                    .max_w_full()
                    .truncate()
                    .px_2()
                    .cursor_pointer()
                    .child(format!("{} {}", t("common.save"), PNG))
                    .on_click(cx.listener(move |app, _, _, cx| app.save_image(save.clone(), cx))),
            )
            .child(
                div()
                    .id("studio-copy")
                    .max_w_full()
                    .truncate()
                    .tooltip(crate::keys::tip_raw(&t("image.copy"), "", light))
                    .px_2()
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let (save, key) = (copy.clone(), key.clone());
                        let images = this.screens.images.clone();
                        cx.spawn(async move |weak, cx| {
                            let original = cx
                                .background_executor()
                                .spawn(async move { images.original(&save) })
                                .await;
                            let _ = weak.update(cx, |app, cx| {
                                let ok = original
                                    .is_ok_and(|img| copy_render(&img, |image| cx.try_write_image(image)));
                                app.media_feedback(key, ok, cx);
                            });
                        })
                        .detach();
                    })),
            );
        let standins = st.standins.clone();
        self.studio_tick(cx);
        Some(Some(
            panel
                .child(bar)
                .child(img(image).flex_1().min_h_0().w_full().object_fit(ObjectFit::Contain))
                .when(!standins.is_empty(), |d| {
                    d.child(div().w_full().px_2().py_1().truncate().child(standins))
                })
                .into_any_element(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Instant, Studio, board_key, unchanged};
    use serde_json::json;
    #[test]
    fn a_raw_picture_is_drawn_byte_for_byte_and_a_jpeg_still_decodes() {
        use super::picture;
        use std::io::{Cursor, Read};
        let pixels: Vec<u8> = (0..3 * 2 * 4).map(|i| i as u8 * 9).collect();
        let head = "raw 24 3 2 0 1 custom";
        assert!(picture::header(head) && picture::header("frame 9 3 2 0 0 hero") && !picture::header("loaded"));
        // the next line is left where it is
        let mut pipe = Cursor::new([pixels.clone(), b"loaded\n".to_vec()].concat());
        let bytes = picture::read(head, &mut pipe).unwrap();
        let at = bytes.as_ptr();
        let image = picture::decode(head, bytes).unwrap();
        assert_eq!((image.size(0).width.0, image.size(0).height.0), (3, 2));
        assert_eq!(image.as_bytes(0), Some(&pixels[..]));
        assert_eq!(image.as_bytes(0).unwrap().as_ptr(), at, "copied");
        let mut rest = String::new();
        pipe.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "loaded\n");
        // cut short, of another size than it says, none, too many
        assert!(picture::read(head, &mut Cursor::new(vec![0; 23])).is_none());
        for bad in ["raw 24 3 3 0 1 custom", "raw 0 0 0 0 0 hero", "raw 16777220 2 2097152 0 0 hero", "raw 24", "raw x 3 2 0 0 hero"] {
            assert!(picture::read(bad, &mut Cursor::new(vec![0; 64])).is_none(), "{bad}");
        }
        // an older renderer answers with JPEG
        let mut jpeg = Vec::new();
        ::image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode(&[200; 27], 3, 3, ::image::ExtendedColorType::Rgb8).unwrap();
        let head = format!("frame {} 3 3 0 0 hero", jpeg.len());
        let bytes = picture::read(&head, &mut Cursor::new(jpeg)).unwrap();
        let image = picture::decode(&head, bytes).unwrap();
        assert_eq!(image.size(0).width.0, 3);
        assert!(image.as_bytes(0).unwrap().chunks(4).all(|p| p[3] == 255 && p[0].abs_diff(200) < 3));
    }
    #[test]
    fn parts_without_a_model_are_counted_and_named() {
        assert_eq!(super::standins(&json!(null)), "");
        assert_eq!(super::standins(&json!({"count":2,"refs":["C4","R1"]})), "No 3D model, drawn as simple shapes (2): C4, R1");
        let note = "No 3D model, drawn as simple shapes (1): C4";
        assert_eq!(super::badge("32 spp · OIDN", note), format!("32 spp · OIDN · {note}"));
        assert_eq!((super::badge("", note), super::badge("32 spp · OIDN", "")), (note.into(), "32 spp · OIDN".into()));
        assert!(super::standins(&json!({"count":14,"refs":["C4"]})).ends_with("(14): C4…"));
    }
    #[test]
    fn studio_copy_offers_only_the_exported_png_and_reports_rejection() {
        use gpui::{Image, ImageFormat};
        let bytes = include_bytes!("../../../../assets/icon/backplane-64.png").to_vec();
        let image = Image::from_bytes(ImageFormat::Png, bytes.clone());
        assert!(super::copy_render(&image, |img| {
            assert_eq!(img.bytes, bytes);
            #[cfg(target_os = "linux")]
            assert_eq!(
                gpui::linux_clipboard_offers(&gpui::ClipboardItem::new_image(img)),
                vec![("image/png", bytes)]
            );
            true
        }));
        assert!(!super::copy_render(&image, |_| false));
        let bad = Image::from_bytes(ImageFormat::Png, Vec::new());
        assert!(!super::copy_render(&bad, |_| panic!("empty render")));
    }

    #[test]
    fn studio_reserves_both_file_actions_before_camera_tools() {
        for scale in [0.8, 1., 1.25, 1.6] {
            for width in [150., 240., 320., 480., 960., 1600.] {
                let lengths = [3, 6, 3, 3, 6, 5, 5, 4, 4, 5, 7];
                let n = super::camera_count(&lengths, width, scale);
                let remaining = width
                    - lengths[..n]
                        .iter()
                        .map(|&len| 24. + len as f32 * 12. * scale)
                        .sum::<f32>();
                assert!(remaining >= 16. + 3. * (16. * scale + 14.) - 0.01);
            }
        }
    }

    #[test]
    fn only_validated_files_can_resume_a_parked_view() {
        assert!(!unchanged(&[]));
        let exe = std::env::current_exe().unwrap();
        assert!(!unchanged(&[(exe.clone(), None)]));
        assert!(!unchanged(&[(exe, Some((0, 0, 0, 0, 0)))]));
    }

    #[test]
    fn revision_watch_reloads_once_and_recovers_after_delete() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(5);
        let mut st = Studio {
            local: true,
            revision: Some("before".into()),
            ..Default::default()
        };
        st.watch(&tx);
        assert!(matches!(rx.try_recv(),Ok(Command::Ask(_,p,_)) if p["revision"]=="before"));
        assert!(!st.watch_answer(&tx, "current"));
        assert!(rx.try_recv().is_err());
        assert!(st.watch_answer(&tx, "board"));
        assert!(st.missing);
        assert!(st.watch_answer(&tx, "changed"));
        assert!(
            matches!(rx.try_recv(),Ok(Command::Ask(_,p,_)) if p["action"]=="scene" && p["force"]==false)
        );
        st.checked = None;
        st.watch(&tx);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn the_panel_then_page_then_side_tab_own_one_renderer() {
        use super::{ASIDE, DOCK, auto_render, owns_studio};
        for (panel, page, expected) in [
            (true, true, Some(DOCK)), (true, false, Some(DOCK)),
            (false, true, None), (false, false, Some(ASIDE)),
        ] {
            let owners: Vec<_> = [Some(DOCK), None, Some(ASIDE)].into_iter()
                .filter(|tile| (page || tile.is_some()) && owns_studio(*tile, panel, page))
                .collect();
            assert_eq!(owners, [expected]);
        }
        assert!(!auto_render(Some(ASIDE), "regular"));
        assert!(auto_render(Some(ASIDE), "sexyrendr"));
        assert!(auto_render(Some(DOCK), "regular"));
    }

    #[test]
    fn board_to_3d_and_back_keeps_the_scene_key() {
        use super::aside_key;
        for file in ["", "boards/a.kicad_pcb"] {
            let page = json!({"open":"3d","key":format!("2|root|{file}")});
            for kind in ["0", "5"] {
                let board = json!({"open":"board","key":format!("{kind}|root|{file}")});
                assert_eq!(aside_key(&board, "t"), board_key(&page).unwrap());
            }
        }
        let mech = json!({"open":"mech","key":"2|root|part.step"});
        assert_eq!(aside_key(&mech, "t"), "aside|t|");
        assert_ne!(aside_key(&mech, "t"), aside_key(&mech, "other"));
    }

    #[test]
    fn the_side_tab_and_page_share_a_pending_scene() {
        use super::{ASIDE, DOCK, aside_key, auto_render, dock_key, owns_studio};
        let board = json!({"open":"board","key":"0|root|a.kicad_pcb"});
        let page = json!({"open":"3d","key":"2|root|a.kicad_pcb"});
        for (choice, expected) in [("regular", "status"), ("sexyrendr", "scene")] {
            let (tx, mut rx) = tokio::sync::mpsc::channel(8);
            let mut st = Studio::default();
            for v in [&board, &page, &board] {
                let key = board_key(v);
                let tile = key.is_none().then_some(ASIDE);
                let source = key.map(str::to_owned).unwrap_or_else(|| aside_key(v, "t"));
                st.bind_board(&tx, "t", &source, true, auto_render(tile, choice)).unwrap();
            }
            assert_eq!(asked(&mut rx), [(expected.into(), "".into())]);
        }
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let mut st = Studio::default();
        for tile in [Some(ASIDE), Some(DOCK), None] {
            if owns_studio(tile, true, true) {
                let key = if tile == Some(DOCK) { dock_key("t") } else { aside_key(&board, "t") };
                st.bind_board(&tx, "t", &key, true, auto_render(tile, "sexyrendr")).unwrap();
            }
        }
        assert_eq!(asked(&mut rx), [("scene".into(), "".into())]);
    }

    #[test]
    fn split_uses_board_model_and_never_a_schematic_or_step() {
        let mut v = json!({"open":"split","panes":[{"key":"1|root|project.kicad_sch"},{"key":"0|root|a.kicad_pcb"},{"key":"2|root|a.kicad_pcb"}]});
        assert_eq!(board_key(&v), Some("2|root|a.kicad_pcb"));
        v["panes"][2]["key"] = json!("2|root|bracket.step");
        assert_eq!(board_key(&v), None);
        assert!(board_key(&json!({"open":"mech","key":"2|root|"})).is_none());
        assert!(board_key(&json!({"open":"3d","key":"2|root|"})).is_some());
    }

    #[test]
    fn a_renderer_that_is_not_installed_is_no_failure_until_it_is_asked_for() {
        let mut st = Studio::default();
        assert!(!st.trouble());
        st.fail();
        assert!(st.trouble(), "one that is there and did not start");
        st.absent = true;
        assert!(!st.trouble(), "none to start");
        st.pressed = true;
        assert!(st.trouble(), "the person pressed for it");
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        st.start(&tx);
        assert!(!st.trouble() && !st.absent, "a new start asks again");
    }

    fn asked(rx: &mut tokio::sync::mpsc::Receiver<Command>) -> Vec<(String, String)> {
        let mut all = vec![];
        while let Ok(Command::Ask(_, p, _)) = rx.try_recv() {
            all.push((p["action"].as_str().unwrap().into(), p["job"].as_str().unwrap_or("").into()));
        }
        all
    }

    #[test]
    fn a_first_render_that_is_cancelled_leaves_the_regular_view_and_does_not_come_back() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let mut st = Studio { thread: "t".into(), key: "2|root|a.kicad_pcb".into(), offered: true, ..Default::default() };
        st.probe(&tx);
        assert!(!st.on && !st.pending() && st.probing != 0);
        let Ok(Command::Ask(_, p, _)) = rx.try_recv() else { panic!() };
        assert_eq!((p["action"].as_str(), p["quick"].as_bool()), (Some("status"), Some(true)), "asks, starts nothing");
        st.start(&tx);
        assert!(st.on && st.pending());
        (st.request, st.job) = (0, "j1".into());
        assert!(st.pending());
        st.cancel(&tx);
        assert_eq!(asked(&mut rx), [("status".into(), "".into()), ("cancel".into(), "j1".into())]);
        assert!(!st.on && !st.pending() && !st.fallback && st.status.is_empty());
        assert!(st.stopped.contains(&st.here()));
        st.clear(&tx);
        // the first thing asked of the hub: whether it has a renderer is still to be learned, or the choice would go
        let mut new = Studio { thread: "n".into(), local: true, ..Default::default() };
        new.start(&tx);
        new.cancel(&tx);
        assert!(!new.on && new.probing != 0);
        asked(&mut rx);
        // another board's render does not forget it
        (st.thread, st.key) = ("t".into(), "2|root|b.kicad_pcb".into());
        st.start(&tx);
        st.clear(&tx);
        (st.thread, st.key) = ("t".into(), "2|root|a.kicad_pcb".into());
        assert!(st.offered && st.stopped.contains(&st.here()), "known when the person comes back");
        st.start(&tx);
        assert!(st.stopped.is_empty(), "asked for again");
        // a scene in preparation has no job: the hub is told all the same, and its late answer changes nothing
        asked(&mut rx);
        st.local = true;
        st.start(&tx);
        let scene = st.request;
        st.cancel(&tx);
        assert_eq!(asked(&mut rx), [("scene".into(), "".into()), ("cancel".into(), "".into())]);
        assert!(st.retire_stale(&tx, scene, &json!({"result":{"phase":"scene"}})));
        // so is one that another render or another board takes the place of
        st.start(&tx);
        st.still = true;
        st.start(&tx);
        assert_eq!(asked(&mut rx).iter().map(|a| a.0.as_str()).collect::<Vec<_>>(), ["scene", "cancel", "status"]);
        st.still = false;
        st.start(&tx);
        st.clear(&tx);
        assert_eq!(asked(&mut rx).iter().map(|a| a.0.as_str()).collect::<Vec<_>>(), ["scene", "cancel"]);
    }

    #[test]
    fn a_render_that_broke_keeps_the_picture_and_retry_asks_for_the_same_again() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let mut st = Studio { thread: "t".into(), on: true, blob: "/blob/a".into(), revision: Some("r1".into()), ..Default::default() };
        (st.shot, st.still, st.high) = (3, true, true);
        st.start(&tx);
        st.probe(&tx);
        assert!(st.pending() && !st.retry);
        st.lost();
        assert_eq!((st.blob.as_str(), st.shot, st.request, st.probing), ("/blob/a", 0, 0, 0));
        assert!(!st.pending() && st.retry && !st.status.is_empty() && st.unasked);
        assert_eq!(st.again, Some(((true, true, 3), false)));
        assert_eq!((st.still, st.high), (false, false), "as the picture on show");
        asked(&mut rx);
        st.start(&tx);
        assert!(!st.retry && st.again.is_none());
        st.cancel(&tx);
        assert!(!st.retry && st.again.is_none(), "a cancel is no failure");
        // a still on show stays one when the live view it was left for is cancelled
        st.drawn = (true, true, 3);
        (st.local, st.still, st.high, st.shot, st.force) = (true, false, false, 0, true);
        st.start(&tx);
        assert!(st.forced && !st.force && st.pending());
        st.cancel(&tx);
        assert_eq!((st.blob.as_str(), st.still, st.high, st.shot), ("/blob/a", true, true, 3));
        // with nothing under way the picture is not touched
        st.lost();
        assert!(!st.retry && st.blob == "/blob/a");
    }

    #[test]
    fn only_a_renderer_that_never_spoke_is_shown_unasked() {
        let long = Instant::now().checked_sub(super::MUTE * 2);
        assert!(super::mute(long, false));
        assert!(!super::mute(long, true), "a slow one says when it has drawn");
        assert!(!super::mute(Some(Instant::now()), false) && !super::mute(None, false), "counted from its window on, not from its start");
    }

    #[test]
    fn a_picture_stays_until_the_next_one_and_a_cancelled_save_is_not_rendered_again() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let mut st = Studio { thread: "t".into(), on: true, offered: true, blob: "/blob/a".into(), revision: Some("r1".into()), ..Default::default() };
        // another camera
        st.shot = 3;
        st.start(&tx);
        assert_eq!(st.before, Some(("/blob/a".into(), (false, false, 0))));
        st.start(&tx);
        assert_eq!(st.before, Some(("/blob/a".into(), (false, false, 0))), "a second press keeps it too");
        st.cancel(&tx);
        assert_eq!((st.blob.as_str(), st.shot, st.on), ("/blob/a", 0, true));
        // a picture on its way was never on show: the one before it stays the one to go back to
        st.shot = 3;
        st.start(&tx);
        (st.blob, st.drawn, st.loading) = ("/blob/b".into(), (false, false, 3), true);
        st.shot = 4;
        st.start(&tx);
        assert_eq!(st.before, Some(("/blob/a".into(), (false, false, 0))));
        st.cancel(&tx);
        assert_eq!((st.blob.as_str(), st.shot), ("/blob/a", 0));
        // a save of the board
        st.pending_revision = Some("r2".into());
        assert!(st.watch_answer(&tx, "changed"));
        st.cancel(&tx);
        assert_eq!((st.blob.as_str(), st.revision.as_deref(), st.ended), ("/blob/a", Some("r2"), 0), "the picture before is no render to end");
        asked(&mut rx);
        st.checked = None;
        st.watch(&tx);
        assert_eq!(asked(&mut rx), [("revision".into(), "".into())]);
        // the hub had prepared that save when the capture was cancelled: its answer says which one it is now
        st.job = "j".into();
        st.cancel(&tx);
        let ended = st.ended;
        st.saw(ended + 1000, &json!({"result":{"revision":"other"}}));
        st.checked = None;
        st.watch(&tx);
        assert_eq!((st.revision.as_deref(), asked(&mut rx)), (Some("r2"), vec![("cancel".into(), "j".into())]), "no check before the answer");
        st.saw(ended, &json!({"result":{"phase":"cancelled","revision":"r3"}}));
        assert_eq!((st.revision.as_deref(), st.ended), (Some("r3"), 0));
        // a check that went out while that answer was late asked about the save before: its answer is nobody's
        (st.ended, st.checking) = (ended, ended + 1);
        st.saw(ended, &json!({"result":{"phase":"cancelled","revision":"r4"}}));
        assert_eq!((st.revision.as_deref(), st.checking), (Some("r4"), 0));
        // the regular view, chosen
        st.regular(&tx);
        assert!(!st.on && st.blob.is_empty() && st.before.is_none() && !st.tick(&tx));
        st.checked = None;
        st.watch(&tx);
        assert!(asked(&mut rx).is_empty(), "nothing is watched for it");
    }

    #[test]
    fn late_start_is_cancelled_for_the_original_thread() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let mut studio = Studio {
            thread: "old".into(),
            ..Default::default()
        };
        studio.ask(&tx, "start");
        let Command::Ask(_, _, first) = rx.try_recv().unwrap() else {
            panic!()
        };
        studio.clear(&tx);
        studio.thread = "new".into();
        studio.ask(&tx, "start");
        let Command::Ask(_, _, second) = rx.try_recv().unwrap() else {
            panic!()
        };
        let reply = json!({"result":{"job":"abandoned"}});
        assert!(studio.retire_stale(&tx, first, &reply));
        let Command::Ask(_, args, _) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(args["action"], "cancel");
        assert_eq!(args["thread"], "old");
        assert_eq!(args["job"], "abandoned");
        assert_eq!(studio.request, second);
        assert!(!studio.retire_stale(&tx, second, &reply));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn remote_and_explicit_png_only_request_captures() {
        for (local, still, action) in [
            (true, false, "scene"),
            (true, true, "status"),
            (false, false, "status"),
            (false, true, "status"),
        ] {
            let (tx, mut rx) = tokio::sync::mpsc::channel(5);
            let mut studio = Studio {
                local,
                still,
                thread: "test".into(),
                ..Default::default()
            };
            studio.start(&tx);
            let Command::Ask(m, p, tag) = rx.try_recv().unwrap() else {
                panic!()
            };
            assert_eq!(m, "sexcrandr.pane");
            assert_eq!(p["action"], action);
            assert_eq!(tag, studio.request);
            studio.job = "job".into();
            studio.clear(&tx);
            let Command::Ask(_, p, _) = rx.try_recv().unwrap() else {
                panic!()
            };
            assert_eq!(p["action"], "cancel");
            assert_ne!(tag, studio.request);
        }
    }
}
