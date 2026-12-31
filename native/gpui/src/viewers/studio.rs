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
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

#[cfg(any(windows, target_os = "macos", test))]
mod picture;
#[cfg(any(windows, target_os = "macos"))]
mod stream;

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

// Atomic saves may briefly remove the name. Two consecutive misses, one
// poll apart, retire the scene and ask the hub to resolve the board again.
fn executable() -> Option<PathBuf> {
    let mut bin = std::env::current_exe().ok()?;
    bin.set_file_name(if cfg!(windows) {
        "backplane-sexcrandr.exe"
    } else {
        "backplane-sexcrandr"
    });
    let bin = std::env::var_os("BACKPLANE_SEXCRANDR")
        .map(PathBuf::from)
        .unwrap_or(bin);
    (bin.is_absolute() && bin.is_file()).then_some(bin)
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
        let base = crate::plat::cache_base()?.join("backplane");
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
    #[cfg(any(windows, target_os = "macos"))]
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
    started: Instant,
    top: u64,
    container: u64,
    frame: Option<u64>,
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
        #[cfg(any(windows, target_os = "macos"))]
        {
            self.stream.image.is_some()
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            self.frame.is_some()
        }
    }
    fn start(scene: &Path, cx: &mut Context<Backplane>) -> Option<Self> {
        let bin = executable()?;
        if !scene.is_absolute() || !scene.is_file() {
            return None;
        }
        let mut cmd = bp_plat::proc::std_cmd(bp_plat::proc::Kind::Local, &bin);
        cmd.env("BACKPLANE_SEXCRANDR_EMBED", "1") // i18n-ok: child process environment
            .env(
                "SEXCRANDR_ASSETS_DIR", // i18n-ok: child process environment
                bin.parent()?.join("sexcrandr-assets"),
            )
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
        #[cfg(any(windows, target_os = "macos"))]
        let stream = {
            cmd.arg("--serve");
            // pictures without JPEG: faster over a Windows pipe; over a Mac's pipe a full-size one takes longer than the JPEG work it saves
            if cfg!(windows) {
                cmd.arg("--raw");
            }
            stream::Stream {
                png: clipboard.as_ref().map(|d| d.0.join("copy.png")),
                dof: true,
                mat: true,
                aperture: 180,
                ..Default::default()
            }
        };
        #[cfg(any(windows, target_os = "macos"))]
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
            async_channel::bounded(if cfg!(any(windows, target_os = "macos")) { 2 } else { 32 });
        std::thread::spawn(move || {
            let mut reader = BufReader::new(output);
            while let Some(mut line) = (&mut reader).lines().next().and_then(Result::ok) {
                #[cfg(any(windows, target_os = "macos"))]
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
                #[cfg(any(windows, target_os = "macos"))]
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
            #[cfg(any(windows, target_os = "macos"))]
            let mut last_frame = None;
            while let Ok((event, bytes)) = events.recv().await {
                #[cfg(any(windows, target_os = "macos"))]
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
                        #[cfg(any(windows, target_os = "macos"))]
                        {
                            if let Some(image) = picture {
                                p.stream.image = Some(image.clone());
                                if let Some(old) = last_frame.replace(image) {
                                    cx.drop_image(old, None);
                                }
                                let fields: Vec<_> = event.split_whitespace().collect();
                                if let [_, _, _, _, samples, ortho, view] = fields.as_slice() {
                                    p.ortho = *ortho == "1";
                                    p.view = view.to_string();
                                    p.status = if *samples == "0" {
                                        t("sexcrandr.realtime")
                                    } else {
                                        String::new()
                                    };
                                    if std::env::var_os("BACKPLANE_STUDIO_TIMING").is_some() {
                                        eprintln!("GPUI Studio {event}");
                                    }
                                }
                                cx.notify();
                                return true;
                            }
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
            #[cfg(any(windows, target_os = "macos"))]
            if let Some(image) = last_frame {
                let _ = cx.update(|app| app.drop_image(image, None));
            }
        })
        .detach();
        Some(Self {
            #[cfg(any(windows, target_os = "macos"))]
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
            embedded: cfg!(any(windows, target_os = "macos")),
            top: 0,
            container: 0,
            frame: None,
            marker: Default::default(),
            placed: None,
            root: (i32::MIN, 0),
        })
    }

    fn bind(&mut self, window: &mut Window, cx: &mut Context<Backplane>) -> Option<()> {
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
            let _ = self
                .commands
                .send(if at.is_some() { "1" } else { "0" }.into());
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
        }
        if self.container != 0 {
            nc::discard_events_for(self.container);
        }
        // A software GPU can take longer to compile shaders before its first frame.
        let timeout = if cfg!(windows) { 60 } else { 15 };
        self.ready() || self.started.elapsed() < Duration::from_secs(timeout)
    }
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
    /// The parts drawn as simple shapes, having no 3D model; empty when every part has its own.
    standins: String,
    blob: String,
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

fn board_key(v: &Value) -> Option<&str> {
    let key = match v["open"].as_str()? {
        "3d" => v["key"].as_str()?,
        "split" => v["panes"][2]["key"].as_str()?,
        _ => return None,
    };
    pcb_key(key)
}

pub fn retry(cx: &mut Context<Backplane>) -> AnyElement {
    div()
        .id("studio-retry")
        .max_w_full()
        .whitespace_normal()
        .px_2()
        .text_size(crate::scale::tpx(11.))
        .cursor_pointer()
        .child(format!("{} · {}", t("sexcrandr.failed"), t("tools.retry")))
        .on_click(cx.listener(|app, _, _, cx| app.studio_action("open", cx)))
        .into_any_element()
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
        if action == "scene" {
            self.force = false;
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
                self.missing = true;
                self.revision = Some(String::new());
                self.status = t("android.viewer.noboard");
                self.blob.clear();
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
    fn fail(&mut self) {
        self.child = None;
        self.request = 0;
        self.status.clear();
        self.fallback = true;
    }
    fn clear(&mut self, tx: &tokio::sync::mpsc::Sender<Command>) {
        if !self.job.is_empty() {
            self.ask(tx, "cancel");
        }
        // A start can finish after switching boards. Its reply still needs
        // the original owner to release the hub's single capture slot.
        let starts = std::mem::take(&mut self.starts);
        *self = Self {
            starts,
            ..Default::default()
        };
    }
    fn start(&mut self, tx: &tokio::sync::mpsc::Sender<Command>) {
        self.checking = 0;
        if !self.job.is_empty() {
            self.ask(tx, "cancel");
            self.job.clear();
        }
        if self.still || !self.local {
            self.child = None;
        }
        self.blob.clear();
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
        if self.kicad_for(&self.data["thread"], cx).is_some() {
            self.kicad_view(cx);
        }
    }

    pub(crate) fn studio_action(&mut self, action: &str, cx: &mut Context<Self>) {
        let st = &mut self.screens.studio;
        #[cfg(any(windows, target_os = "macos"))]
        if matches!(
            action,
            "dof" | "mat" | "light" | "dark" | "realtime" | "trace" | "ev-" | "ev+" | "f-" | "f+"
        ) && let Some(p) = &mut st.child
        {
            p.stream_action(action);
            cx.notify();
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
        if SHOTS.contains(&action)
            || matches!(action, "fit" | "ortho" | "inspector" | "export" | "copy")
        {
            if let Some(p) = &mut st.child {
                #[cfg(any(windows, target_os = "macos"))]
                p.stream_action(action);
                #[cfg(not(any(windows, target_os = "macos")))]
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
        self.studio_leave_editor(cx);
        let st = &mut self.screens.studio;
        st.pressed = true;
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
            _ => {
                st.high = false;
                st.still = false;
                st.shot = 0;
            }
        }
        if !matches!(
            self.data["thread"]["viewer"]["open"].as_str(),
            Some("3d" | "split")
        ) || (self.data["thread"]["viewer"]["open"] == "split"
            && (action == "open" || !crate::screens::viewer::split_visible().contains(&"3d")))
        {
            self.rail_press("view-kind", "3d", cx);
        } else if !st.thread.is_empty() {
            if action != "open" || st.child.is_none() {
                st.start(&self.tx);
            }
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
        if st.retire_stale(&self.tx, id, reply) {
            return true;
        }
        st.request = 0;
        let r = &reply["result"];
        st.absent = r["absent"] == true;
        let phase = r["phase"].as_str().unwrap_or_default();
        if let Some(job) = r["job"].as_str() {
            st.job = job.into();
        }
        if matches!(phase, "scene" | "done") {
            st.revision = r["revision"].as_str().map(String::from);
            st.standins = standins(&r["standins"]);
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
                        p.scene = path.into();
                        p.modified = modified;
                        p.commands.send(format!("load {s}\n")).is_ok() // i18n-ok: child IPC command
                    });
                if !reused {
                    st.child = scene.and_then(|path| ChildPane::start(path, cx));
                }
                if let Some(child) = &mut st.child {
                    child.generation = id;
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
                st.job.clear();
                st.checked = Some(Instant::now());
                st.status = capture_label("error", &t("notify.failed"));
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
                if st.blob.is_empty() {
                    st.fail();
                }
            }
            "busy" => st.status = capture_label("busy", &t("gpui.keybinds.busy")),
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
                        if let Some(p) = st.child.as_mut() {
                            let pending = !p.ready();
                            if !p.tick() {
                                st.fail();
                                cx.notify();
                            } else if pending && p.ready() {
                                cx.notify();
                            }
                        } else if st.request != 0 {
                            if st
                                .since
                                .is_some_and(|s| s.elapsed() > Duration::from_secs(120))
                            {
                                st.fail();
                                cx.notify();
                            }
                        } else if st.revision.is_some()
                            && !st.fallback
                            && (st.job.is_empty() || !st.blob.is_empty())
                        {
                            // Keep watching a completed capture, including on macOS.
                        } else if !st.job.is_empty() && !st.fallback && st.blob.is_empty() {
                            st.ask(&app.tx, "poll");
                        } else {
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

    pub(crate) fn studio_sync(&mut self) {
        let st = &self.screens.studio;
        if st.thread.is_empty() {
            return;
        }
        let th = &self.data["thread"];
        let v = &th["viewer"];
        let active = if crate::screens::viewer::is_tiled(v) {
            v["tiles"].as_object().is_some_and(|tiles| {
                tiles.iter().any(|(id, row)| {
                    row["kind"] == "3d" && self.screens.plots.tile_keys(id).first() == Some(&st.key)
                })
            })
        } else {
            board_key(v) == Some(&st.key)
        };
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
    ) -> Option<AnyElement> {
        let th = &self.data["thread"];
        let v = &th["viewer"];
        if tile.is_none()
            && v["open"] == "split"
            && !crate::screens::viewer::split_visible().contains(&"3d")
        {
            self.studio_close();
            return None;
        }
        let key = if let Some(id) = tile {
            pcb_key(self.screens.plots.tile_keys(id).first()?)?
        } else {
            board_key(v)?
        };
        let thread = attach::raw_id(th["id"].as_str()?);
        let target = self.screens.attacher.target.as_ref();
        let local = cfg!(any(target_os = "linux", windows, target_os = "macos"))
            && self.screens.offers.on_home.is_none()
            && target.is_some_and(|t| kicad_pane::local(Some(&t.addr), th))
            && kicad_pane::top_of(window).is_some()
            && executable().is_some();
        let light = self.light();
        let c = |n: &str| theme::color(light, n);
        let st = &mut self.screens.studio;
        if st.parked.is_some() || st.key != key || st.thread != thread || st.local != local {
            let png = st.thread.is_empty() && st.high;
            let pressed = st.thread.is_empty() && st.pressed;
            let resume = st.parked.is_some() && st.key == key;
            let width = st.width;
            let warm = if local && st.local && st.thread == thread {
                st.child.take()
            } else {
                None
            };
            st.clear(&self.tx);
            st.width = width;
            st.child = warm;
            st.thread = thread.into();
            st.key = key.into();
            st.local = local;
            st.pcb = key.splitn(3, '|').nth(2)?.into();
            st.still = png;
            st.high = png;
            st.pressed = pressed;
            st.start(&self.tx);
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
        if st.fallback {
            return None;
        }
        if let Some(p) = st.child.as_mut() {
            #[cfg(not(any(windows, target_os = "macos")))]
            if p.bind(window, cx).is_none() {
                st.fail();
                return None;
            }
            if p.frame.is_none() {
                p.tick();
            }
            if !st.missing && p.ready() && (p.generation != 0 || st.request == 0) {
                #[cfg(not(any(windows, target_os = "macos")))]
                let marker = p.marker.clone();
                let scheme = crate::mousecfg::solid();
                let config = json!({"drag":scheme.drags.map(|a| a.name()),"wheel":scheme.wheels.map(|a| a.name()),"invert":crate::mousecfg::invert(),"scale":crate::scale::s()}).to_string();
                if !cfg!(any(windows, target_os = "macos")) && config != p.bindings {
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
                #[cfg(any(windows, target_os = "macos"))]
                let mut viewport = p.surface(cx);
                #[cfg(not(any(windows, target_os = "macos")))]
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
                #[cfg(any(windows, target_os = "macos"))]
                if p.inspector {
                    let mut controls = div()
                        .id("studio-options")
                        .absolute()
                        .right_0()
                        .bottom_0()
                        .max_h_full()
                        .overflow_y_scroll()
                        .bg(c("raise"))
                        .occlude()
                        .flex()
                        .flex_col()
                        .p_2()
                        .gap_1();
                    for options in [
                        [
                            ("realtime", "sexcrandr.realtime", p.stream.realtime),
                            ("trace", "sexcrandr.trace", !p.stream.realtime),
                        ],
                        [
                            ("dark", "settings.theme.dark", !p.stream.light),
                            ("light", "settings.theme.light", p.stream.light),
                        ],
                        [
                            ("mat", "sexcrandr.mat", p.stream.mat),
                            ("dof", "sexcrandr.dof", p.stream.dof),
                        ],
                    ] {
                        let mut choices = div().flex().gap_1();
                        for (id, key, active) in options {
                            choices = choices.child(
                                button(cx, id, t(key)).when(active, |d| d.text_color(c("accent"))),
                            );
                        }
                        controls = controls.child(choices);
                    }
                    for (key, value, minus, plus) in [
                        ("sexcrandr.exposure", p.stream.exposure, "ev-", "ev+"),
                        ("sexcrandr.aperture", p.stream.aperture, "f-", "f+"),
                    ] {
                        controls = controls.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(t(key))
                                .child(div().flex_1())
                                .child(button(cx, minus, "−".into()))
                                .child(format!("{:.1}", value as f32 / 10.))
                                .child(button(cx, plus, "+".into())),
                        );
                    }
                    viewport = viewport.child(controls);
                }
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
                return Some(panel.child(row).child(viewport).into_any_element());
            }
        }
        if st.still || !st.local {
            let mut bar = div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap_1()
                .child(div().max_w_full().truncate().child(BRAND));
            if st.local {
                bar = bar.child(button(cx, "open", trs("3D")));
            }
            if st.request == 0 && (st.job.is_empty() || !st.blob.is_empty()) {
                for &shot in SHOTS {
                    bar = bar.child(
                        button(cx, shot, shot_label(shot))
                            .when(shot == SHOTS[st.shot], |b| b.text_color(c("accent"))),
                    );
                }
                bar = bar.child(button(cx, "refresh", trs("Refresh")));
            }
            if !st.blob.is_empty() {
                match self.screens.images.get(target, &st.blob) {
                    images::Slot::Ready(image) => {
                        let save = images::Save {
                            img: image.clone(),
                            name: format!("{}.png", SHOTS[st.shot]),
                            src: target.cloned().map(|t| (t, st.blob.clone())),
                            shrunk: self.screens.images.shrunk(&st.blob).is_some(),
                            sent: false,
                        };
                        let copy = save.clone();
                        let key = format!("studio-{}", st.blob);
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
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.save_image(save.clone(), cx)
                                    })),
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
                                                let ok = original.is_ok_and(|img| {
                                                    copy_render(&img, |image| {
                                                        cx.try_write_image(image)
                                                    })
                                                });
                                                app.media_feedback(key, ok, cx);
                                            });
                                        })
                                        .detach();
                                    })),
                            );
                        return Some(
                            panel
                                .child(bar)
                                .child(
                                    img(image)
                                        .flex_1()
                                        .min_h_0()
                                        .w_full()
                                        .object_fit(ObjectFit::Contain),
                                )
                                .when(!st.standins.is_empty(), |d| {
                                    d.child(div().w_full().px_2().py_1().truncate().child(st.standins.clone()))
                                })
                                .into_any_element(),
                        );
                    }
                    images::Slot::Failed => {
                        st.fail();
                        return None;
                    }
                    _ => st.status = capture_label("download", &t("gpui.c.solidcraft.downloading")),
                }
            }
            panel = panel.child(bar);
        }
        let status = st.status.clone();
        self.studio_tick(cx);
        Some(
            panel
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .min_w_0()
                        .w_full()
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .px_2()
                                .text_center()
                                .whitespace_normal()
                                .child(status),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Studio, board_key, unchanged};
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
