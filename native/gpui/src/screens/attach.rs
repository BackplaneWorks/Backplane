//! Attachments: paste, drop and the file picker upload a file with one `POST /attach` to the thread's hub (the
//! phones' way) and report the result as the view actions `attach-up` and `attach-end`. The hub keeps the
//! list; the composer draws the hub's `thread.attaching` chips, with the picture we hold for a preview,
//! and Remove is the action `detach`. Sending is the normal `send`: the hub adds the attached paths.
use super::{composer::ComposerEvent, image_tokens::{Batch, Receipts}};
use crate::{hub::Command, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::{collections::VecDeque, io::{Read, Write}, net::TcpStream, path::{Path, PathBuf}, sync::{Arc, Mutex}, time::Duration};
use tokio::sync::mpsc::Sender;

#[derive(Clone)]
pub struct Target { pub addr: String, pub token: String, pub tls: bool }

impl Target {
    /// `ws://host:port` (or wss://, a hub behind `tailscale serve`) and the token file's contents.
    pub fn from(hub: &str, token_file: &Path) -> Option<Self> {
        if !["ws://", "wss://", "http://", "https://"].iter().any(|p| hub.starts_with(p)) { return None }
        let (addr, tls) = crate::pairing::host_port(hub);
        let token = std::fs::read_to_string(token_file).ok()?.trim().to_string();
        (token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') && !token.is_empty()).then_some(Self { addr, token, tls })
    }
    /// A connection for one direct request.
    pub fn stream(&self) -> std::io::Result<crate::pairing::Stream> { crate::pairing::open(&self.addr, self.tls) }
    /// The hub's address as a URL.
    pub fn base(&self) -> String { format!("{}://{}", if self.tls { "https" } else { "http" }, self.addr) }
}

/// Percent-encode a query value.
pub fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The request head of a POST /attach, authenticating via `Authorization: Bearer`.
pub fn head(t: &Target, thread: &str, key: &str, name: &str, len: u64) -> String {
    let auth = if t.token.is_empty() {
        String::new()
    } else {
        /* i18n-ok: HTTP auth header */ format!("Authorization: Bearer {}\r\n", t.token)
    };
    let (param,id) = thread.strip_prefix("room:").map_or(("thread",thread), |r| ("room",r));
    /* i18n-ok: an HTTP request */ format!("POST /attach?{param}={}&key={}&name={} HTTP/1.1\r\nHost: {}\r\n{auth}Content-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        enc(id), enc(key), enc(name), t.addr, len)
}

/// The body of an HTTP response, de-chunked when the reply is `Transfer-Encoding: chunked`.
pub fn body_of(response: &str) -> String {
    let Some((head, body)) = response.split_once("\r\n\r\n") else { return String::new() };
    if !head.to_ascii_lowercase().contains("transfer-encoding: chunked") { return body.to_string(); }
    let (mut out, mut rest) = (String::new(), body);
    while let Some((size, tail)) = rest.split_once("\r\n") {
        let Ok(n) = usize::from_str_radix(size.split(';').next().unwrap_or("").trim(), 16) else { break };
        if n == 0 || tail.len() < n || !tail.is_char_boundary(n) { break; }
        out.push_str(&tail[..n]); rest = tail[n..].strip_prefix("\r\n").unwrap_or(&tail[n..]);
    }
    out
}

/// Read one HTTP response, stopping as soon as it is complete: by its Content-Length, by the last chunk, or at the end of the
/// stream. A hub that answers and keeps the connection open must not hold the upload (and the attach-end) for the read timeout.
pub fn read_response(s: &mut impl Read) -> std::io::Result<Vec<u8>> {
    let (mut buf, mut chunk) = (Vec::new(), [0u8; 4096]);
    loop {
        if complete(&buf) { return Ok(buf); }
        if buf.len() > (1 << 20) { return Ok(buf); }
        match s.read(&mut chunk) { Ok(0) => return Ok(buf), Ok(n) => buf.extend_from_slice(&chunk[..n]), Err(e) if !buf.is_empty() && matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Ok(buf), Err(e) => return Err(e) }
    }
}
fn complete(buf: &[u8]) -> bool {
    let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") else { return false };
    let head = String::from_utf8_lossy(&buf[..at]).to_ascii_lowercase();
    let body = &buf[at + 4..];
    if head.contains("transfer-encoding: chunked") { return body.ends_with(b"0\r\n\r\n"); }
    match head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()) { Some(n) => body.len() >= n, None => false }
}

pub enum Body { Bytes(Vec<u8>), File(PathBuf) }

pub const DEFAULT_CAP: u64 = 536_870_912;
pub const MAX_FILES: usize = 8;
const PREVIEW_MAX: u64 = 32 << 20;

/// Only report failures on the originating thread.
pub type Current = Arc<Mutex<String>>;

/// Runs on a thread of its own, never the UI's: announce, upload, report. Like the phones: `attach-up` first,
/// A successful upload is keyed by the originating thread even after a switch.
/// A failure only appears while that thread is visible. Blocking sends: a full queue waits, it does not lose the end.
fn upload_blocking(tx: &Sender<Command>, t: &Target, thread: &str, name: &str, body: Body, cap: u64, current: &Current, paths: &Receipts, previews: &Previews) {
    let size = match &body { Body::Bytes(b) => b.len() as u64, Body::File(p) => std::fs::metadata(p).map_or(0, |m| m.len()) };
    if size == 0 { return; }
    if thread.starts_with("room:") && size > cap {
        let _ = tx.blocking_send(Command::Action("attach-end".into(), json!({"thread":thread,"upload":true,"text":crate::i18n::tf("upload.cap", &[("mb", (cap >> 20).into())])}).to_string()));
        return;
    }
    let _ = tx.blocking_send(Command::Action("attach-up".into(), json!({"name": name, "size": size}).to_string()));
    if size > cap { return; }
    let key = format!("{:08x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u32));
    let run = || -> std::io::Result<String> {
        let mut s = t.stream()?; s.set_timeouts(Duration::from_secs(120))?;
        s.write_all(head(t, thread, &key, name, size).as_bytes())?;
        match &body {
            Body::Bytes(b) => s.write_all(b)?,
            // exactly `size` bytes: a file that grows or shrinks must not break the Content-Length
            Body::File(p) => { let n = std::io::copy(&mut std::fs::File::open(p)?.take(size), &mut s)?; if n != size { return Err(std::io::ErrorKind::UnexpectedEof.into()); } }
        }
        read_response(&mut s).map(|b| String::from_utf8_lossy(&b).into_owned())
    };
    let answer = run().ok().map(|r| body_of(&r)).filter(|b| serde_json::from_str::<Value>(b).is_ok())
        .unwrap_or_else(|| json!({"uiError": "upload.network", "thread": thread, "upload": true}).to_string());
    let on_screen = current.lock().map_or(false, |c| *c == thread);
    let reply = serde_json::from_str::<Value>(&answer).unwrap_or_default();
    let success = reply["thread"] == thread && reply["attached"].is_string();
    if on_screen || success {
        if let Some(path) = reply["attached"].as_str().map(str::to_owned) {
            if is_image(&path) {
                let ext = ext_of_name(&path);
                match &body {
                    Body::Bytes(bytes) => previews.add(&path, &ext, bytes),
                    Body::File(p) if size <= PREVIEW_MAX => {
                        if let Ok(bytes) = std::fs::read(p) { previews.add(&path, &ext, &bytes); }
                    }
                    _ => {}
                }
                paths.lock().unwrap().push(path);
            }
        }
    }
    let sent = (on_screen || success) && tx.blocking_send(Command::Action("attach-end".into(), answer.clone())).is_ok();
    // what happened to the upload's end, without the path's directory (a diagnostic line for the harness)
    eprintln!("GPUI_LOG {{\"attach_end\":{{\"sent\":{sent},\"thread_current\":{on_screen},\"answer_bytes\":{},\"ok\":{}}}}}", answer.len(), serde_json::from_str::<Value>(&answer).map_or(false, |v| v["attached"].is_string()));
}

#[cfg(test)]
fn upload(tx: Sender<Command>, t: Target, thread: String, name: String, body: Body, cap: u64, current: Current) {
    std::thread::spawn(move || upload_blocking(&tx, &t, &thread, &name, body, cap, &current, &Receipts::default(), &Previews::default()));
}

/// Previews of what was just attached, by full uploaded path (equal file names can have different bytes). Shared with the upload threads.
#[derive(Default, Clone)]
pub struct Previews { entries: Arc<Mutex<VecDeque<CachedPreview>>> }
struct CachedPreview {
    path: String,
    preview: Preview,
    // An upload may finish before it appears in the hub snapshot.
    seen_in: Option<String>,
    bytes: usize,
}
#[derive(Clone)]
struct Preview { original: Arc<Image>, thumb: Arc<Image> }
impl Previews {
    pub fn add(&self, name: &str, ext: &str, bytes: &[u8]) {
        let format = match ext { "png" => ImageFormat::Png, "jpg" | "jpeg" => ImageFormat::Jpeg, "gif" => ImageFormat::Gif, "webp" => ImageFormat::Webp, _ => return };
        if bytes.len() as u64 > PREVIEW_MAX { return; }
        let Some((w,h)) = super::images::dims(bytes) else { return };
        if u64::from(w)*u64::from(h) > 48_000_000 { return }
        let original = Arc::new(Image::from_bytes(format,bytes.to_vec()));
        // Crop before scaling. A 10:1 trace otherwise shrinks to 53 pixels high
        // and has to be enlarged again to fill even a 1x chip.
        let thumb = if w > 348 || h > 228 {
            let Ok(pic) = image::load_from_memory(bytes) else {return};
            let width = chip_width(w, h) as u32 * 3;
            // Crop the source first so extreme aspect ratios cannot allocate a huge intermediate.
            let cw = w.min((u64::from(h) * u64::from(width) / 228).max(1) as u32);
            let ch = h.min((u64::from(w) * 228 / u64::from(width)).max(1) as u32);
            let top = if h > w { 0 } else { (h-ch)/2 };
            let fit = pic.crop_imm((w-cw)/2, top, cw, ch)
                .resize_exact(width, 228, image::imageops::FilterType::Triangle);
            let mut out = std::io::Cursor::new(Vec::new());
            if fit.write_to(&mut out, image::ImageFormat::Png).is_err() {return}
            Arc::new(Image::from_bytes(ImageFormat::Png,out.into_inner()))
        } else { original.clone() };
        let Ok(mut entries) = self.entries.lock() else { return };
        let bytes = original.bytes.len() + if Arc::ptr_eq(&original, &thumb) { 0 } else { thumb.bytes.len() };
        entries.retain(|item| item.path != name);
        let mut total = bytes + entries.iter().map(|item| item.bytes).sum::<usize>();
        while entries.len() >= 32 || total > 128 << 20 {
            let Some(oldest) = entries.pop_front() else { return };
            total -= oldest.bytes;
        }
        entries.push_back(CachedPreview {
            path: name.into(), preview: Preview {original,thumb}, seen_in: None, bytes,
        });
    }
    fn get(&self, name: &str) -> Option<Preview> {
        self.entries.lock().ok()?.iter().find(|item| item.path == name).map(|item| item.preview.clone())
    }
    pub(super) fn detach(&self, path: &str) {
        if let Ok(mut entries) = self.entries.lock() { entries.retain(|item| item.path != path); }
    }
    /// Drop sent and remotely removed images only after the owning thread has shown them.
    /// Neither switching threads nor a snapshot racing an unfinished paste is a send.
    pub(super) fn reconcile(&self, thread: &str, paths: &[String]) {
        if thread.is_empty() { return; }
        if let Ok(mut entries) = self.entries.lock() {
            entries.retain_mut(|item| {
                if paths.contains(&item.path) {
                    if item.seen_in.is_none() { item.seen_in = Some(thread.to_owned()); }
                    true
                } else { item.seen_in.as_deref() != Some(thread) }
            });
        }
    }
}

pub fn room_target(bot: &Value) -> Option<String> {
    let id = bot["id"].as_str()?;
    (bot["kind"] == "room" && !id.is_empty()).then(|| format!("room:{}",raw_id(id)))
}
/// A thread's own id is the part after the last pipe in a qualified one.
pub fn raw_id(id: &str) -> &str { id.rsplit('|').next().unwrap_or(id) }

pub fn ext_of_name(name: &str) -> String { name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default() }
fn is_image(name: &str) -> bool { matches!(ext_of_name(name).as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp") }
pub fn pictures(thread: &Value) -> Vec<String> {
    thread["attaching"].as_array().into_iter().flatten().filter(|a| a["image"] == true).map(|a| string(a, "path")).collect()
}
pub fn is_video_ext(ext: &str) -> bool { matches!(ext, "mp4" | "mov" | "m4v" | "webm" | "3gp" | "mkv") }

/// Everything attaching needs; one call from main.rs per composer event.
pub struct Attacher {
    scroll: ScrollHandle,
    visible_count: std::cell::Cell<usize>,
    pub target: Option<Target>, pub previews: Previews, pub current: Current, pub batches: Vec<Batch>, pub removing: Vec<String> }
impl Attacher {
    pub fn new(target: Option<Target>) -> Self { Self { scroll: ScrollHandle::new(), visible_count: Default::default(), target, previews: Previews::default(), current: Arc::default(), batches: vec![], removing: vec![] } }
    pub fn show(&self, thread: &str) { if let Ok(mut c) = self.current.lock() { *c = raw_id(thread).to_string(); } }
    /// Whether something can be attached to `thread` now; Err is a sentence for the error line.
    pub fn ready(&self, thread: &str) -> Result<(), String> {
        if self.target.is_none() { return Err(crate::i18n::trs("Attachments need a hub on plain http://; this one is not.")); }
        if thread.is_empty() { return Err(crate::i18n::trs("Open a thread to attach a file.")); }
        Ok(())
    }
    /// Start the upload(s) for a composer event. Err is a sentence for the error line; the UI thread reads no file.
    pub fn event(&mut self, tx: &Sender<Command>, thread: &str, cap: u64, ev: &ComposerEvent, draft: &str, at: usize) -> Result<(), String> {
        self.ready(thread)?;
        let Some(t) = self.target.clone() else { return Ok(()) };
        // the hub's own id: a screen over several hubs names a thread "<hub>|<id>", and the hub (and `show`) know only the id
        let (tx, thread, previews, current) = (tx.clone(), raw_id(thread).to_string(), self.previews.clone(), self.current.clone());
        let receipts = Receipts::default();
        self.batches.retain(Batch::active);
        self.batches.push(Batch { thread: thread.clone(), at, draft: draft.to_owned(), paths: receipts.clone() });
        match ev {
            ComposerEvent::Image { bytes, ext } => {
                let (bytes, ext) = (bytes.clone(), *ext);
                std::thread::spawn(move || {
                    let (bytes, ext) = if matches!(ext, "bmp" | "tiff") {
                        let Ok(reader) = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format() else { return };
                        let Ok((w,h)) = reader.into_dimensions() else { return };
                        if u64::from(w)*u64::from(h) > 40_000_000 { return }
                        let Ok(pic) = image::load_from_memory(&bytes) else { return };
                        let mut out = std::io::Cursor::new(Vec::new());
                        if pic.write_to(&mut out, image::ImageFormat::Png).is_err() { return }
                        (out.into_inner(), "png")
                    } else { (bytes,ext) };
                    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                    let name = format!("pasted-{}-{}.{ext}", SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()));
                    upload_blocking(&tx, &t, &thread, &name, Body::Bytes(bytes), cap, &current, &receipts, &previews);
                });
                Ok(())
            }
            ComposerEvent::Drawing(rgba) => {
                let rgba = rgba.clone();
                std::thread::spawn(move || {
                    let Some(bytes) = super::pad::png(&rgba) else { return };
                    let name = format!("drawing-{}.png", super::pad::stamp());
                    upload_blocking(&tx, &t, &thread, &name, Body::Bytes(bytes), cap, &current, &receipts, &previews);
                });
                Ok(())
            }
            ComposerEvent::Files(paths) => {
                let skipped = paths.len().saturating_sub(MAX_FILES);
                let paths: Vec<PathBuf> = paths.iter().take(MAX_FILES).cloned().collect();
                std::thread::spawn(move || for p in paths {
                    let Ok(m) = std::fs::metadata(&p) else { continue };
                    if !m.is_file() { continue; }
                    let name = p.file_name().map_or("file".into(), |n| n.to_string_lossy().to_string());
                    upload_blocking(&tx, &t, &thread, &name, Body::File(p), cap, &current, &receipts, &previews);
                });
                if skipped > 0 { Err(crate::i18n::tf("gpui.attach.first", &[("max", MAX_FILES.into()), ("skipped", skipped.into())])) } else { Ok(()) }
            }
            ComposerEvent::RemoveImages(_) | ComposerEvent::Submit | ComposerEvent::SubmitBack | ComposerEvent::CopyTimeline | ComposerEvent::PopupMove(_) | ComposerEvent::PopupPick | ComposerEvent::SelectAllTimeline | ComposerEvent::Recall(_) => Ok(()),
        }
    }
}

/// Keep a full trace or portrait when possible. Crop only past the limits of the tray.
fn chip_width(w: u32, h: u32) -> f32 {
    (76. * w as f32 / h.max(1) as f32).round().clamp(96., 220.)
}

/// The chips above the composer: thumbnail (when we hold one) or a file mark, the name, and Remove.
pub fn chips(cx: &mut Context<Backplane>, light: bool, attacher: &Attacher, images: &super::images::Images, thread: &Value) -> Option<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    let items = thread["attaching"].as_array().cloned().unwrap_or_default();
    let uploading = string(thread, "uploading");
    let previous = attacher.visible_count.replace(items.len());
    if items.is_empty() && uploading.is_empty() { return None; }
    if items.len() > previous { attacher.scroll.scroll_to_item(items.len() - 1); }
    let mut row = div().id("att-row").track_scroll(&attacher.scroll).flex_1().min_w_0().overflow_x_scroll().flex().gap_2();
    let gallery = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    // Each picture carries its number, the one the agent is told it by (Image 1, Image 2, ...: agents/inputs.rs), in the order attached
    let mut pic_n = 0usize;
    for (i, it) in items.iter().enumerate() {
        let is_pic = it["image"].as_bool().unwrap_or(false); if is_pic { pic_n += 1 }
        let badge = is_pic.then(|| super::timeline::number_badge(light, pic_n));
        let (label, path) = (string(it, "label"), string(it, "path"));
        let url = string(it,"url");
        let thumb = if !is_pic || crate::streamer::is_on() { None } else {
            attacher.previews.get(&path).or_else(|| match images.get(attacher.target.as_ref(), &url) {
                super::images::Slot::Ready(img) => Some(Preview {original:img.clone(),thumb:img}),
                _=>None,
            })
        };
        let has_preview = thumb.is_some();
        let mark = match thumb {
            Some(Preview {original:img,thumb}) => {
                let shrunk = images.shrunk(&url);
                let tip = shrunk.or_else(||super::images::dims(&img.bytes)).map(|(w,h)|format!("{w}×{h} · {} KB", img.bytes.len().div_ceil(1024))).unwrap_or_else(||label.clone()); // i18n-ok: pixel dimensions and KB units
                let shown = super::images::Shown { img: img.clone(), name: label.clone(), file: path.clone(), src: attacher.target.clone().map(|t|(t,url)), shrunk };
                let width = shrunk.or_else(||super::images::dims(&img.bytes)).map_or(116., |(w,h)| chip_width(w,h));
                let group = SharedString::from(format!("att-preview-{i}"));
                let gallery = gallery.clone();
                gallery.borrow_mut().push(shown.clone());
                div().id(("att-preview", i)).group(group.clone()).relative().w(px(width)).h(px(76.)).overflow_hidden().flex_none().bg(c("raise")).cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.lightbox_open(shown.clone(), window, cx);
                        if let Some(lb) = this.screens.lightbox.as_mut() { lb.gallery = gallery.borrow().clone(); }
                    }))
                    .child(gpui::img(ImageSource::Image(thumb)).id(("att-img", i)).size_full().object_fit(ObjectFit::Cover)).children(badge)
                    .child(div().absolute().bottom_0().left_0().right_0().invisible().group_hover(group, |s| s.visible())
                        .bg(gpui::rgba(0x080a0dec)).text_color(gpui::white()).text_size(crate::scale::tpx(10.)).py_1().flex().justify_center().child(if width < 100. {tip.replace(" · ", "\n")} else {tip})).into_any_element()
            },
            /* i18n-ok: drawn through trs */ None => div().relative().children(badge).size(px(40.)).flex_shrink_0().flex().items_center().justify_center().bg(c("raise")).text_size(crate::scale::tpx(10.)).text_color(c("dim")).child(crate::i18n::trs(if it["image"].as_bool().unwrap_or(false) { "IMG" } else if is_video_ext(&ext_of_name(&label)) { "VIDEO" } else { "FILE" })).into_any_element(),
        };
        let number = pic_n;
        row = row.child(div().id(("att", i)).relative().flex_none().max_w_full().flex().items_center().when(!has_preview, |el| el.gap_2().pr_2()).border_1().border_color(c("line")).bg(c("panel")).text_size(crate::scale::tpx(12.))
            .child(mark).when(!has_preview, |el| el.child(crate::ui::icon_label().max_w(px(180.)).child(label)))
            .child(div().id(("att-x", i)).occlude().flex_none().size(px(20.)).flex().items_center().justify_center().text_size(crate::scale::tpx(16.)).cursor_pointer().text_color(c("dim")).when(has_preview, |el| el.absolute().right(px(2.)).top(px(2.)).bg(gpui::rgba(0x080a0dac)).text_color(gpui::white())).hover(|s| s.bg(c("bad")).text_color(gpui::white())).child("×")
                .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); if is_pic { this.remove_images(&[number], cx); } else { let _ = this.tx.try_send(Command::Action("detach".into(), path.clone())); cx.notify(); } }))));
    }
    if !uploading.is_empty() { row = row.child(crate::ui::flex_label().px_2().py_1().border_1().border_color(c("line")).text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(crate::i18n::tf("gpui.attach.uploading", &[("name", uploading.as_str().into())]))); }
    let mut tray = div().flex_none().w_full().min_w_0().flex().items_center().mt_2().gap_1();
    let scroll = &attacher.scroll;
    let overflow = scroll.max_offset().width;
    let arrow = |id: &'static str, label: &'static str, direction: f32| {
        let scroll = scroll.clone();
        div().id(id).flex_none().w(px(24.)).h(px(76.)).flex().justify_center().items_center()
            .cursor_pointer().bg(c("panel")).text_size(px(20.)).text_color(c("dim")) // a mark in a fixed box
            .hover(|s| s.bg(c("raise")).text_color(c("text"))).child(label)
            .on_click(cx.listener(move |_, _, _, cx| {
                let mut pos = scroll.offset();
                pos.x = (pos.x + scroll.bounds().size.width * direction * 0.75).clamp(-scroll.max_offset().width, px(0.));
                scroll.set_offset(pos);
                cx.notify();
            }))
    };
    let mut center = div().relative().flex_1().min_w_0().flex().child(row);
    if overflow > px(0.) {
        let fade = |angle| div().absolute().top_0().bottom_0().w(px(30.))
            .bg(linear_gradient(angle, linear_color_stop(c("bg"), 0.), linear_color_stop(gpui::rgba(0), 1.)));
        if scroll.offset().x < px(0.) { center = center.child(fade(90.).left_0()); }
        if -scroll.offset().x < overflow { center = center.child(fade(270.).right_0()); }
        tray = tray.child(arrow("att-back", "‹", 1.)).child(center).child(arrow("att-forward", "›", -1.));
    } else { tray = tray.child(center); }
    if pic_n > 1 {
        tray = tray.child(div().flex_none().px_1().text_size(crate::scale::tpx(11.)).text_color(c("dim"))
            .child(crate::i18n::tf("gpui.editor.images", &[("count", pic_n.into())])));
    }
    Some(tray.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test; // gpui::* also exports a `test` macro
    #[test] fn preview_fifo_expires_only_confirmed_drafts() {
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(8, 4).write_to(&mut out, image::ImageFormat::Png).unwrap();
        let cache = Previews::default();
        for n in 0..33 { cache.add(&n.to_string(), "png", out.get_ref()); }
        assert!(cache.get("0").is_none());
        assert!(cache.get("1").is_some());
        cache.reconcile("A", &[]);
        assert!(cache.get("32").is_some());
        cache.reconcile("A", &["32".into()]);
        cache.reconcile("B", &["31".into()]);
        assert!(cache.get("32").is_some());
        cache.reconcile("A", &[]);
        assert!(cache.get("32").is_none());
        assert!(cache.get("31").is_some());
        cache.detach("31");
        assert!(cache.get("31").is_none());
    }
    #[test] fn composer_thumbnails_keep_the_original_for_zoom() {
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(3840, 400).write_to(&mut out, image::ImageFormat::Png).unwrap();
        let p = Previews::default();
        p.add("capture.png","png",out.get_ref());
        let preview = p.get("capture.png").unwrap();
        assert_eq!(super::super::images::dims(&preview.original.bytes),Some((3840,400)));
        assert_eq!(super::super::images::dims(&preview.thumb.bytes),Some((660,228)));
        assert_eq!(preview.original.bytes.as_slice(), out.get_ref().as_slice());
        let mut tall = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(480, 1080).write_to(&mut tall, image::ImageFormat::Png).unwrap();
        p.add("phone.png","png",tall.get_ref());
        let phone = p.get("phone.png").unwrap();
        assert_eq!(super::super::images::dims(&phone.thumb.bytes),Some((288,228)));
        assert_eq!(super::super::images::dims(&phone.original.bytes),Some((480,1080)));
        p.add("broken.png","png",b"not an image");
        assert!(p.get("broken.png").is_none());
    }
    /// The failure found in the capped attach run: the screen's thread id was qualified, `show` stored the other form, the upload's end was
    /// held back as "another thread" and the POST named a thread the hub does not know.
    #[test] fn a_qualified_thread_id_is_the_same_thread() {
        assert_eq!(raw_id("127.0.0.1:3834|t1"), "t1"); assert_eq!(raw_id("t1"), "t1"); assert_eq!(raw_id(""), "");
        let a = Attacher::new(None); a.show("127.0.0.1:3834|t1");
        assert_eq!(*a.current.lock().unwrap(), "t1");
        let b = Attacher::new(None); b.show("t1"); assert_eq!(*b.current.lock().unwrap(), *a.current.lock().unwrap());
    }
    /// Opening a bot's chat after a thread never ran `thread_switch`: `current` kept the old thread and the upload's end was dropped (`thread_current:false`),
    /// so a pasted picture was saved but never attached. Every picture now names the thread on screen (glue.rs's `picture_arrived`); `show` must follow it each time.
    #[test] fn the_current_thread_follows_every_show() {
        let a = Attacher::new(None); a.show("t-kit"); a.show("h:1|t-miso");
        assert_eq!(*a.current.lock().unwrap(), "t-miso");
        let done = |thread: &str| *a.current.lock().unwrap() == thread; // upload_blocking's test of whether its thread is still the one shown
        assert!(done("t-miso") && !done("t-kit"));
    }
    #[test] fn the_request_head_is_a_post_with_length_and_an_encoded_name() {
        let t = Target { addr: "127.0.0.1:3799".into(), token: "tok".into(), tls: false };
        let h = head(&t, "t1", "0a0b0c0d", "my pic (1).png", 42);
        assert!(head(&Target{addr:"hub".into(),token:String::new(),tls:false}, "room:r1","k","x.png",3).starts_with("POST /attach?room=r1&"));
        assert!(h.starts_with("POST /attach?thread=t1&key=0a0b0c0d&name=my%20pic%20%281%29.png HTTP/1.1\r\n"), "{h}");
        assert!(h.contains("Authorization: Bearer tok\r\n") && !h.contains("token="), "{h}");
        assert!(h.contains("Content-Length: 42\r\n") && h.ends_with("\r\n\r\n") && h.contains("Host: 127.0.0.1:3799"));
    }
    #[test] fn target_needs_a_clean_token() {
        let d = crate::tmp::dir("gpui-att");
        let f = d.join("token"); std::fs::write(&f, "abc-123\n").unwrap();
        assert_eq!(Target::from("ws://h:1/", &f).unwrap().addr, "h:1");
        std::fs::write(&f, "bad token&x").unwrap(); assert!(Target::from("ws://h:1", &f).is_none());
    }
    #[test] fn answer_is_the_http_body() { assert_eq!(body_of("HTTP/1.1 200 OK\r\nA: b\r\n\r\n{\"attached\":\"/p\"}"), "{\"attached\":\"/p\"}"); }
    /// A hub that replies and then holds the connection open (HTTP keep-alive) must not stall the attach-end.
    #[test] fn the_reply_is_read_by_its_length_without_waiting_for_the_close() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let addr = l.local_addr().unwrap().to_string();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap(); let mut b = [0u8; 4096]; let _ = s.read(&mut b);
            let body = "{\"attached\":\"/p\"}"; write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}", body.len(), body).unwrap();
            let _ = done_rx.recv_timeout(Duration::from_secs(10));      // keeps the socket open
        });
        let mut s = TcpStream::connect(&addr).unwrap(); s.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap(); s.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
        let t0 = std::time::Instant::now(); let r = read_response(&mut s).unwrap();
        assert!(t0.elapsed() < Duration::from_secs(3), "waited for the close"); assert_eq!(body_of(&String::from_utf8_lossy(&r)), "{\"attached\":\"/p\"}");
        let _ = done_tx.send(()); server.join().unwrap();
    }
    #[test] fn completeness_by_length_chunks_and_partial_heads() {
        assert!(!complete(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nab")); assert!(complete(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nab"));
        assert!(complete(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n0\r\n\r\n")); assert!(!complete(b"HTTP/1.1 200 OK\r\nTransfer-Enc"));
    }
    #[test] fn a_chunked_answer_is_joined() {
        let r = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n7\r\n{\"att\":\r\n5\r\n\"/p\"}\r\n0\r\n\r\n";
        assert_eq!(body_of(r), "{\"att\":\"/p\"}".to_string());
    }
    /// A real round trip against a one-shot local server: the bytes after the head arrive intact.
    #[test] fn uploads_bytes_and_reports_attach_end() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let addr = l.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap(); let mut buf = Vec::new(); let mut chunk = [0u8; 4096];
            loop { let n = s.read(&mut chunk).unwrap(); buf.extend_from_slice(&chunk[..n]); if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") { if buf.len() >= p + 4 + 5 { break; } } }
            let text = String::from_utf8_lossy(&buf).to_string(); assert!(text.ends_with("hello"), "{text}");
            let body = "{\"attached\":\"/a/b.png\",\"thread\":\"t1\"}";
            write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        });
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let current: Current = Arc::new(Mutex::new("t1".into()));
        upload(tx, Target { addr, token: "t".into(), tls: false }, "t1".into(), "b.png".into(), Body::Bytes(b"hello".to_vec()), DEFAULT_CAP, current);
        let wait = |rx: &mut tokio::sync::mpsc::Receiver<Command>| { for _ in 0..200 { if let Ok(c) = rx.try_recv() { return c; } std::thread::sleep(Duration::from_millis(25)); } panic!("no command") };
        match wait(&mut rx) { Command::Action(a, v) => { assert_eq!(a, "attach-up"); assert!(v.contains("\"size\":5")); } c => panic!("{c:?}") }
        match wait(&mut rx) { Command::Action(a, v) => { assert_eq!(a, "attach-end"); assert!(v.contains("/a/b.png")); } c => panic!("{c:?}") }
        server.join().unwrap();
    }
    #[test] fn over_the_cap_announces_but_never_uploads_and_a_switch_drops_the_end() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let t = Target { addr: "127.0.0.1:1".into(), token: "t".into(), tls: false }; let cur: Current = Arc::new(Mutex::new("t1".into()));
        upload_blocking(&tx, &t, "t1", "big.bin", Body::Bytes(vec![1; 10]), 5, &cur, &Receipts::default(), &Previews::default());
        assert!(matches!(rx.try_recv(), Ok(Command::Action(a, _)) if a == "attach-up")); assert!(rx.try_recv().is_err(), "uploaded past the cap");
        *cur.lock().unwrap() = "t2".into();   // the person switched threads; the connection refuses, so it is the network error, but it is not delivered to t2
        upload_blocking(&tx, &t, "t1", "a.bin", Body::Bytes(vec![1; 3]), 100, &cur, &Receipts::default(), &Previews::default());
        assert!(matches!(rx.try_recv(), Ok(Command::Action(a, _)) if a == "attach-up")); assert!(rx.try_recv().is_err(), "attach-end leaked into another thread");
    }
    #[test] fn a_missing_target_or_thread_says_why_and_extra_files_are_counted() {
        let mut a = Attacher::new(None); let (tx, _rx) = tokio::sync::mpsc::channel(1);
        assert!(a.event(&tx, "t1", DEFAULT_CAP, &ComposerEvent::Files(vec![]), "", 0).unwrap_err().contains("plain http"));
        let mut a = Attacher::new(Some(Target { addr: "127.0.0.1:1".into(), token: "t".into(), tls: false }));
        assert!(a.event(&tx, "", DEFAULT_CAP, &ComposerEvent::Files(vec![]), "", 0).unwrap_err().contains("thread"));
        let many: Vec<PathBuf> = (0..11).map(|i| PathBuf::from(format!("/nonexistent/{i}"))).collect();
        assert!(a.event(&tx, "t1", DEFAULT_CAP, &ComposerEvent::Files(many), "", 0).unwrap_err().contains("3 more"));
    }
}
