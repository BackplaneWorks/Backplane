//! Attachments: paste, drop and the file picker upload a file with one `POST /attach` to the thread's hub (the
//! phones' way) and report the result as the view actions `attach-up` and `attach-end`. The hub keeps the
//! list; the composer draws the hub's `thread.attaching` chips, with the picture we hold for a preview,
//! and Remove is the action `detach`. Sending is the normal `send`: the hub adds the attached paths.
use super::{composer::ComposerEvent, image_tokens::{Batch, Going, Receipts}, images::{Held, Images, Making}};
use crate::{hub::Command, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::{collections::VecDeque, io::{Read, Write}, path::{Path, PathBuf}, sync::{atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, mpsc, Arc, Mutex}, time::Duration};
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

/// A picture's bytes are shared with its preview and the thread that makes it.
pub enum Body { Bytes(Arc<Image>), File(PathBuf) }

pub const DEFAULT_CAP: u64 = 536_870_912;
pub const MAX_FILES: usize = 8;
/// The largest picture file drawn from what the window holds.
const PREVIEW_MAX: u64 = 64 << 20;

/// Only report failures on the originating thread.
pub type Current = Arc<Mutex<String>>;

/// Files that did not get to the hub, each as a line for the person, under its thread: said once that thread is on show (glue.rs `say_lost`).
pub type Lost = Arc<Mutex<Vec<(String, String)>>>;
/// The hub's own sentences (host files/attach.rs): in English, as it answers them, until the catalog has them.
const IMAGES_HERE: &str = "Images go to threads on this machine only."; // i18n-ok: drawn through trs by `elsewhere`
const FILES_HERE: &str = "Files go to threads on this machine only."; // i18n-ok: drawn through trs by `elsewhere`
/// Why `thread` takes no files: it is on a linked machine, and they stay on this one. (A room's pictures are carried there.)
pub fn elsewhere(thread: &str, pictures: bool) -> Option<String> {
    let thread = raw_id(thread);
    (thread.contains('~') && !thread.starts_with("room:"))
        .then(|| crate::i18n::trs(if pictures { IMAGES_HERE } else { FILES_HERE }))
}
/// The hub's reason, in the person's language where it has a name.
fn why(answer: &Value) -> String {
    let named = answer["uiError"].as_str().filter(|id| id.starts_with("upload.")).map(|id| (id, crate::i18n::tf(id, &[("mb", answer["uiDetail"].as_str().unwrap_or("").into())])));
    match named { Some((id, text)) if text != id => text, _ => answer["text"].as_str().filter(|t| !t.is_empty()).map_or_else(|| crate::i18n::t("upload.failed"), crate::i18n::trs) }
}

/// One paste's, drop's or drawing's uploads.
struct Uploads { tx: Sender<Command>, t: Target, thread: String, cap: u64, current: Current, lost: Lost, failed: Arc<AtomicBool>, paths: Receipts, going: Arc<Mutex<Vec<Going>>>, previews: Previews, images: Images }
/// A file of it. `held`: its picture, sent once the preview is there.
struct Up { id: String, name: String, body: Body, held: Option<mpsc::Receiver<Held>> }

impl Uploads {
    /// The previews are made on a thread beside the uploads, from the bytes in hand, and drawn as each is there.
    fn run(&self, files: Vec<(String, Body)>, making: Making) {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let mut todo = Vec::new();
        let ups: Vec<Up> = files.into_iter().map(|(name, body)| {
            let id = format!("up:{}", SERIAL.fetch_add(1, Relaxed));
            let size = size_of(&body).unwrap_or(0);
            let held = (is_image(&name) && size > 0 && size <= PREVIEW_MAX.min(self.cap)).then(|| {
                let (tx, rx) = mpsc::channel();
                let from = match &body { Body::Bytes(i) => Body::Bytes(i.clone()), Body::File(p) => Body::File(p.clone()) };
                self.going.lock().unwrap().push(Going { id: id.clone(), name: name.clone(), path: None });
                todo.push((id.clone(), ext_of_name(&name), from, tx));
                rx
            });
            Up { id, name, body, held }
        }).collect();
        if !todo.is_empty() {
            let (previews, images) = (self.previews.clone(), self.images.clone());
            std::thread::spawn(move || for (id, ext, from, tx) in todo {
                /// A large picture takes up to 200 MB while it is decoded: one at a time.
                static ONE: Mutex<()> = Mutex::new(());
                let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
                let Some(img) = original(&ext, from) else { continue };
                let Some(pic) = previews.make(&id, &img) else { continue };
                making.made();
                images.hold(&id, &img, pic, |held| { let _ = tx.send(held); });
            });
        } else { drop(making); }
        for up in ups { self.upload(up); }
    }

    /// Runs on a thread of its own, never the UI's: announce, upload, report. Like the phones: `attach-up` first,
    /// A successful upload is keyed by the originating thread even after a switch.
    /// A file that does not get there is named with its reason (`lose`). Blocking sends: a full queue waits, it does not lose the end.
    fn upload(&self, up: Up) {
        let Self { tx, t, thread, cap, current, .. } = self;
        let Up { id, name, body, held } = up;
        let size = match size_of(&body) {
            None => return self.lose(&id, &name, &crate::i18n::trs("This file could not be read.")),
            Some(0) => return self.lose(&id, &name, &crate::i18n::trs("empty")),
            Some(n) if n > *cap => return self.lose(&id, &name, &crate::i18n::tf("upload.cap", &[("mb", (cap >> 20).into())])),
            Some(n) => n,
        };
        let _ = tx.blocking_send(Command::Action("attach-up".into(), json!({"name": name, "size": size}).to_string()));
        let key = format!("{:08x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u32));
        let run = || -> std::io::Result<String> {
            let mut s = t.stream()?; s.set_timeouts(Duration::from_secs(120))?;
            s.write_all(head(t, thread, &key, &name, size).as_bytes())?;
            match &body {
                Body::Bytes(i) => s.write_all(&i.bytes)?,
                // exactly `size` bytes: a file that grows or shrinks must not break the Content-Length
                Body::File(p) => { let n = std::io::copy(&mut std::fs::File::open(p)?.take(size), &mut s)?; if n != size { return Err(std::io::ErrorKind::UnexpectedEof.into()); } }
            }
            read_response(&mut s).map(|b| String::from_utf8_lossy(&b).into_owned())
        };
        let answer = run().ok().map(|r| body_of(&r)).filter(|b| serde_json::from_str::<Value>(b).is_ok())
            .unwrap_or_else(|| json!({"uiError": "upload.network", "thread": thread, "upload": true}).to_string());
        // the hub lists the picture only once the window can draw it from here
        let held = held.and_then(|h| h.recv().ok());
        let on_screen = current.lock().map_or(false, |c| *c == *thread);
        let reply = serde_json::from_str::<Value>(&answer).unwrap_or_default();
        let success = reply["thread"] == *thread && reply["attached"].is_string();
        let path = reply["attached"].as_str().filter(|_| on_screen || success);
        // a room keeps a picture under another address, which it says only once it is sent
        let unused = match (held, path) {
            (Some(held), Some(path)) if !thread.starts_with("room:") => { self.images.uploaded(t, held, path); None }
            (held, _) => held,
        };
        match path {
            Some(path) => {
                self.previews.name(&id, path);
                if !thread.starts_with("room:") || is_image(path) { self.paths.lock().unwrap().push(path.to_owned()); }
                for g in self.going.lock().unwrap().iter_mut().filter(|g| g.id == id) { g.path = Some(path.to_owned()); }
            }
            None => self.lose(&id, &name, &why(&reply)),
        }
        let sent = path.is_some() && tx.blocking_send(Command::Action("attach-end".into(), answer.clone())).is_ok();
        if let Some(held) = unused { self.images.not_uploaded(held); }
        // what happened to the upload's end, without the path's directory (a diagnostic line for the harness)
        eprintln!("GPUI_LOG {{\"attach_end\":{{\"sent\":{sent},\"thread_current\":{on_screen},\"answer_bytes\":{},\"ok\":{}}}}}", answer.len(), serde_json::from_str::<Value>(&answer).map_or(false, |v| v["attached"].is_string()));
    }

    /// The file is on its way no longer, and the person reads which and why. The end without a path takes the hub's "Uploading" away.
    fn lose(&self, id: &str, name: &str, why: &str) {
        self.previews.detach(id);
        self.going.lock().unwrap().retain(|g| g.id != id);
        self.lose_line(format!("{name}: {why}")); // i18n-ok: a join
    }
    fn lose_line(&self, line: String) {
        self.lost.lock().unwrap().push((self.thread.clone(), line));
        self.failed.store(true, Relaxed);
        let _ = self.tx.blocking_send(Command::Action("attach-end".into(), json!({"thread": self.thread}).to_string()));
    }
}
/// None: there is no such file (or it is a folder).
fn size_of(body: &Body) -> Option<u64> { match body { Body::Bytes(i) => Some(i.bytes.len() as u64), Body::File(p) => std::fs::metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len()) } }
fn original(ext: &str, from: Body) -> Option<Arc<Image>> {
    match from { Body::Bytes(i) => Some(i), Body::File(p) => { let format = format_of(ext)?; Some(Arc::new(Image::from_bytes(format, std::fs::read(p).ok()?))) } }
}
fn format_of(ext: &str) -> Option<ImageFormat> {
    Some(match ext { "png" => ImageFormat::Png, "jpg" | "jpeg" => ImageFormat::Jpeg, "gif" => ImageFormat::Gif, "webp" => ImageFormat::Webp, _ => return None })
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
    /// Make the preview of `original` and keep it as `name`. Some: it is there, with the picture decoded where it had to be.
    fn make(&self, name: &str, original: &Arc<Image>) -> Option<Option<image::DynamicImage>> {
        let bytes = &original.bytes;
        if bytes.len() as u64 > PREVIEW_MAX { return None; }
        let (w,h) = super::images::dims(bytes)?;
        if u64::from(w)*u64::from(h) > 48_000_000 { return None }
        let mut whole = None;
        // Crop before scaling. A 10:1 trace otherwise shrinks to 53 pixels high
        // and has to be enlarged again to fill even a 1x chip.
        let thumb = if w > 348 || h > 228 {
            let pic = whole.insert(image::load_from_memory(bytes).ok()?);
            let width = chip_width(w, h) as u32 * 3;
            // Crop the source first so extreme aspect ratios cannot allocate a huge intermediate.
            let cw = w.min((u64::from(h) * u64::from(width) / 228).max(1) as u32);
            let ch = h.min((u64::from(w) * 228 / u64::from(width)).max(1) as u32);
            let top = if h > w { 0 } else { (h-ch)/2 };
            let fit = pic.crop_imm((w-cw)/2, top, cw, ch)
                .resize_exact(width, 228, image::imageops::FilterType::Triangle);
            let mut out = std::io::Cursor::new(Vec::new());
            fit.write_to(&mut out, image::ImageFormat::Png).ok()?;
            Arc::new(Image::from_bytes(ImageFormat::Png,out.into_inner()))
        } else { original.clone() };
        let mut entries = self.entries.lock().ok()?;
        let bytes = original.bytes.len() + if Arc::ptr_eq(original, &thumb) { 0 } else { thumb.bytes.len() };
        entries.retain(|item| item.path != name);
        let mut total = bytes + entries.iter().map(|item| item.bytes).sum::<usize>();
        while entries.len() >= 32 || total > 128 << 20 {
            let oldest = entries.pop_front()?;
            total -= oldest.bytes;
        }
        entries.push_back(CachedPreview {
            path: name.into(), preview: Preview {original:original.clone(),thumb}, seen_in: None, bytes,
        });
        Some(whole)
    }
    /// The picture kept as `from` is the hub's file `to` now.
    fn name(&self, from: &str, to: &str) {
        if let Ok(mut entries) = self.entries.lock() { for item in entries.iter_mut().filter(|item| item.path == from) { item.path = to.into(); } }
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
pub(super) fn is_image(name: &str) -> bool { matches!(ext_of_name(name).as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp") }
pub fn pictures(thread: &Value) -> Vec<String> {
    thread["attaching"].as_array().into_iter().flatten().filter(|a| a["image"] == true).map(|a| string(a, "path")).collect()
}
/// Every file above the box, by its path at the hub.
pub fn paths(thread: &Value) -> Vec<String> { thread["attaching"].as_array().into_iter().flatten().map(|a| string(a, "path")).filter(|p| !p.is_empty()).collect() }
/// The words, then the line that names each file, as the hub writes a message with files.
pub fn with_files(text: &str, files: &[String]) -> String {
    if files.is_empty() { return text.into() }
    /* i18n-ok: the line that names a file */ let lines: Vec<String> = files.iter().map(|p| format!("[attachment: {p}]")).collect();
    [text.trim_end(), &lines.join("\n")].join("\n\n")
}
pub fn is_video_ext(ext: &str) -> bool { matches!(ext, "mp4" | "mov" | "m4v" | "webm" | "3gp" | "mkv") }

/// Everything attaching needs; one call from main.rs per composer event.
pub struct Attacher {
    scroll: ScrollHandle,
    visible_count: std::cell::Cell<usize>,
    pub target: Option<Target>, pub previews: Previews, pub current: Current, pub lost: Lost, /** the line last said of lost files: the next goes after it */ pub said: String, pub batches: Vec<Batch>, pub removing: Vec<String>,
    /** the message the last one sent from here answers: the hub shows it over the box until it was told */ pub replied: String,
    /// What waits above every box, by thread (attach_ends.rs `above`), and the files told to a hub again, which may be gone from it by now.
    pub waiting: Value, pub again: Vec<String> }
impl Attacher {
    pub fn new(target: Option<Target>) -> Self { Self { scroll: ScrollHandle::new(), visible_count: Default::default(), target, previews: Previews::default(), current: Arc::default(), lost: Lost::default(), said: String::new(), batches: vec![], removing: vec![], replied: String::new(), waiting: Value::Null, again: vec![] } }
    pub fn show(&self, thread: &str) { if let Ok(mut c) = self.current.lock() { *c = raw_id(thread).to_string(); } }
    /// The hub will not list the uploaded file `path`: nothing waits for it any longer.
    pub fn give_up(&mut self, path: &str) {
        for b in &self.batches { b.paths.lock().unwrap().retain(|p| p != path); }
        self.batches.retain(Batch::pending);
        self.previews.detach(path);
    }
    /// The files of `thread` as the hub lists them, while it has not said so itself.
    pub fn listed(&self, thread: &str) -> Value {
        Value::Array(self.waiting[raw_id(thread)].as_array().into_iter().flatten().filter_map(Value::as_str).map(chip).collect())
    }
    /// These went with a message: they stand above no box, also before the connection's side has said so.
    pub fn went(&mut self, files: &[String]) {
        for paths in self.waiting.as_object_mut().into_iter().flat_map(|m| m.values_mut()).filter_map(Value::as_array_mut) { paths.retain(|p| !files.iter().any(|f| p == f.as_str())); }
    }
    /// What is to be said of files that did not get to `thread`; it is said once.
    pub fn take_lost(&self, thread: &str) -> Option<String> {
        let mut lost = self.lost.lock().unwrap();
        let (here, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut *lost).into_iter().partition(|(t, _)| t == thread);
        *lost = rest;
        (!here.is_empty()).then(|| here.into_iter().map(|(_, line)| line).collect::<Vec<_>>().join(" \u{b7} "))
    }
    /// Whether something can be attached to `thread` now; Err is a sentence for the error line.
    pub fn ready(&self, thread: &str) -> Result<(), String> {
        if self.target.is_none() { return Err(crate::i18n::trs("Attachments need a hub on plain http://; this one is not.")); }
        if thread.is_empty() { return Err(crate::i18n::trs("Open a thread to attach a file.")); }
        Ok(())
    }
    /// Start the upload(s) for a composer event. Err is a sentence for the error line; the UI thread reads no file.
    pub fn event(&mut self, tx: &Sender<Command>, images: &Images, thread: &str, cap: u64, ev: &ComposerEvent, draft: &str, at: usize) -> Result<(), String> {
        self.ready(thread)?;
        let pictures = match ev { ComposerEvent::Files(paths) => paths.iter().all(|p| is_image(&p.to_string_lossy())), _ => true };
        if let Some(why) = elsewhere(thread, pictures) { return Err(why); }
        let Some(t) = self.target.clone() else { return Ok(()) };
        // the hub's own id: a screen over several hubs names a thread "<hub>|<id>", and the hub (and `show`) know only the id
        let thread = raw_id(thread).to_string();
        self.batches.retain(Batch::pending);
        let up = Uploads { tx: tx.clone(), t, thread: thread.clone(), cap, current: self.current.clone(), lost: self.lost.clone(), failed: Default::default(), paths: Default::default(), going: Default::default(), previews: self.previews.clone(), images: images.clone() };
        self.batches.push(Batch { thread, at, draft: draft.to_owned(), paths: up.paths.clone(), going: up.going.clone(), lost: up.failed.clone() });
        match ev {
            ComposerEvent::Image { bytes, ext } => {
                let (bytes, ext, making) = (bytes.clone(), *ext, images.making());
                std::thread::spawn(move || {
                    let png = || {
                        let (w,h) = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format().ok()?.into_dimensions().ok()?;
                        if u64::from(w)*u64::from(h) > 40_000_000 { return None }
                        let mut out = std::io::Cursor::new(Vec::new());
                        image::load_from_memory(&bytes).ok()?.write_to(&mut out, image::ImageFormat::Png).ok()?;
                        Some(out.into_inner())
                    };
                    let (bytes, ext) = if matches!(ext, "bmp" | "tiff") {
                        let Some(png) = png() else { return up.lose_line(crate::i18n::trs("That picture could not be read.")) };
                        (png, "png")
                    } else { (bytes,ext) };
                    static SERIAL: AtomicU64 = AtomicU64::new(0);
                    let name = format!("pasted-{}-{}.{ext}", SERIAL.fetch_add(1, Relaxed), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()));
                    let Some(format) = format_of(ext) else { return };
                    up.run(vec![(name, Body::Bytes(Arc::new(Image::from_bytes(format, bytes))))], making);
                });
                Ok(())
            }
            ComposerEvent::Drawing(rgba) => {
                let (rgba, making) = (rgba.clone(), images.making());
                std::thread::spawn(move || {
                    let Some(bytes) = super::pad::png(&rgba) else { return };
                    let name = format!("drawing-{}.png", super::pad::stamp());
                    up.run(vec![(name, Body::Bytes(Arc::new(Image::from_bytes(ImageFormat::Png, bytes))))], making);
                });
                Ok(())
            }
            ComposerEvent::Files(paths) => {
                let skipped = paths.len().saturating_sub(MAX_FILES);
                let paths: Vec<PathBuf> = paths.iter().take(MAX_FILES).cloned().collect();
                let making = images.making();
                std::thread::spawn(move || up.run(paths.into_iter()
                    .map(|p| (p.file_name().map_or("file".into(), |n| n.to_string_lossy().to_string()), Body::File(p))).collect(), making));
                if skipped > 0 { Err(crate::i18n::tf("gpui.attach.first", &[("max", MAX_FILES.into()), ("skipped", skipped.into())])) } else { Ok(()) }
            }
            ComposerEvent::RemoveImages(_) | ComposerEvent::Submit | ComposerEvent::SubmitBack | ComposerEvent::CopyTimeline | ComposerEvent::PopupMove(_) | ComposerEvent::PopupPick | ComposerEvent::SelectAllTimeline | ComposerEvent::Recall(_) => Ok(()),
        }
    }
}

/// As the hub draws a file in a thread's list (host present/thread.rs `chip`).
fn chip(path: &str) -> Value {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let label = base.split_once('-').map_or(base, |(_, name)| name);
    json!({"label": label, "path": path, "image": matches!(ext_of_name(base).as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp"), "url": super::images::uploaded_url(path)})
}
/// Whether the hub says that the file is no longer there. One it does not serve (no picture or text) and a hub that does not answer say nothing.
pub fn gone(t: &Target, path: &str) -> bool {
    let ask = || -> std::io::Result<Vec<u8>> {
        let mut s = t.stream()?; s.set_timeouts(Duration::from_secs(10))?;
        // a byte is enough
        /* i18n-ok: an HTTP header */ s.write_all(super::images::request(t, &super::images::uploaded_url(path)).replacen("Connection:", "Range: bytes=0-0\r\nConnection:", 1).as_bytes())?;
        read_response(&mut s)
    };
    /* i18n-ok: the hub's answer */ ask().is_ok_and(|r| super::images::split(&r).is_some_and(|(status, body)| status == 404 && body == b"not found"))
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
    let owner = room_target(thread).unwrap_or_else(|| raw_id(&string(thread, "id")).to_string());
    // what the window holds of pictures the hub does not list yet
    let going: Vec<(String, Preview)> = attacher.batches.iter().filter(|b| b.thread == owner && !crate::streamer::is_on()).flat_map(|b| b.going())
        .filter(|(at, _)| !items.iter().any(|it| it["path"] == at.as_str())).filter_map(|(at, name)| Some((name, attacher.previews.get(&at)?))).collect();
    let count = items.len() + going.len();
    let previous = attacher.visible_count.replace(count);
    if count == 0 && uploading.is_empty() { return None; }
    if count > previous { attacher.scroll.scroll_to_item(count - 1); }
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
                let shown = super::images::Shown { img: img.clone(), name: label.clone(), file: path.clone(), src: attacher.target.clone().map(|t|(t,url)), shrunk, sent: true };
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
    let drawn = going.iter().any(|(name, _)| *name == uploading);
    for (i, (name, Preview {original, thumb})) in going.into_iter().enumerate() {
        let width = super::images::dims(&original.bytes).map_or(116., |(w,h)| chip_width(w,h));
        let shown = super::images::Shown { img: original, name: name.clone(), file: name, src: None, shrunk: None, sent: true };
        row = row.child(div().id(("att-going", i)).relative().flex_none().w(px(width)).h(px(76.)).overflow_hidden().border_1().border_color(c("line")).bg(c("raise")).cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| this.lightbox_open(shown.clone(), window, cx)))
            .child(gpui::img(ImageSource::Image(thumb)).id(("att-going-img", i)).size_full().object_fit(ObjectFit::Cover).opacity(0.55))
            .child(div().absolute().bottom_0().left_0().right_0().bg(gpui::rgba(0x080a0dec)).text_color(gpui::white()).text_size(crate::scale::tpx(10.)).py_1().flex().justify_center()
                .child(crate::i18n::t("gpui.attach.going"))));
    }
    if !uploading.is_empty() && !drawn { row = row.child(crate::ui::flex_label().px_2().py_1().border_1().border_color(c("line")).text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(crate::i18n::tf("gpui.attach.uploading", &[("name", uploading.as_str().into())]))); }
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
    #[test] fn a_launch_names_every_file_above_the_box() {
        let files = paths(&serde_json::json!({"attaching": [{"path": "/a/k-p.png", "image": true}, {"path": "/a/k-d.pdf", "image": false}]}));
        assert_eq!(with_files("/spawn p opus look ", &files), "/spawn p opus look\n\n[attachment: /a/k-p.png]\n[attachment: /a/k-d.pdf]"); // i18n-ok: test
        assert_eq!(with_files("/spawn p opus look ", &paths(&Value::Null)), "/spawn p opus look ", "no files: the words as they are"); // i18n-ok: test
    }
    #[test] fn only_the_hubs_own_word_says_that_a_file_is_gone() {
        for (status, body, is) in [("404 Not Found", "not found", true), ("404 Not Found", "not an image", false), ("206 Partial Content", "x", false), ("500 Internal Server Error", "not found", false)] { // i18n-ok: test
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let addr = l.local_addr().unwrap().to_string();
            let srv = std::thread::spawn(move || {
                let (mut s, _) = l.accept().unwrap(); let mut b = [0u8; 2048]; let n = s.read(&mut b).unwrap_or(0);
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()); // i18n-ok: test
                String::from_utf8_lossy(&b[..n]).into_owned()
            });
            assert_eq!(gone(&Target { addr, token: "t".into(), tls: false }, "/a/k1-one two.png"), is, "{status} {body}");
            let asked = srv.join().unwrap();
            assert!(asked.starts_with("GET /img?path=/a/k1-one%20two.png HTTP/1.1\r\n") && asked.contains("\r\nRange: bytes=0-0\r\nConnection: close\r\n\r\n"), "{asked}"); // i18n-ok: test
        }
        assert!(!gone(&Target { addr: "127.0.0.1:1".into(), token: "t".into(), tls: false }, "/a.png"), "a hub that does not answer says nothing"); // i18n-ok: test
    }
    #[test] fn a_loading_threads_files_are_drawn_as_the_hub_draws_them() {
        let mut a = Attacher::new(None); assert_eq!(a.listed("t1"), json!([]));
        a.waiting = json!({"t1": ["/a/k1-my-board.png", "/a/k2-notes.pdf"]});
        assert_eq!(a.listed("h|t1"), json!([{"label": "my-board.png", "path": "/a/k1-my-board.png", "image": true, "url": "/img?path=/a/k1-my-board.png"},
            {"label": "notes.pdf", "path": "/a/k2-notes.pdf", "image": false, "url": "/img?path=/a/k2-notes.pdf"}]));
        assert_eq!(a.listed("t2"), json!([]));
    }
    use core::prelude::v1::test; // gpui::* also exports a `test` macro
    fn uploads(tx: Sender<Command>, t: Target, cap: u64, current: Current) -> Uploads {
        Uploads { tx, t, thread: "t1".into(), cap, current, lost: Default::default(), failed: Default::default(), paths: Default::default(), going: Default::default(), previews: Default::default(), images: Default::default() }
    }
    fn bytes(b: &[u8]) -> Body { Body::Bytes(Arc::new(Image::from_bytes(ImageFormat::Png, b.to_vec()))) }
    /// A picture of `w` x `h` with content no two pixels of which are alike, as a PNG.
    fn noise(w: u32, h: u32) -> Vec<u8> {
        let mut x = 1u32; let pic = image::RgbImage::from_fn(w, h, |_, _| { x = x.wrapping_mul(1664525).wrapping_add(1013904223); image::Rgb([(x >> 8) as u8, (x >> 16) as u8, (x >> 24) as u8]) });
        let mut out = std::io::Cursor::new(Vec::new()); pic.write_to(&mut out, image::ImageFormat::Png).unwrap(); out.into_inner()
    }
    /// The hub takes the upload only when told to: the preview is there before. Afterwards it hangs up on whoever asks for the picture, counted.
    #[test] fn the_preview_does_not_wait_for_the_upload_and_the_message_asks_the_hub_for_nothing() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let addr = l.local_addr().unwrap().to_string();
        let (go, wait) = mpsc::channel::<()>(); let asked = Arc::new(AtomicU64::new(0)); let n = asked.clone();
        let file = "/home/user/attachments/t1/k-a b.png";
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap(); wait.recv().unwrap();
            let (mut buf, mut chunk) = (Vec::new(), [0u8; 65536]);
            while !complete(&buf) { let n = s.read(&mut chunk).unwrap(); assert!(n > 0); buf.extend_from_slice(&chunk[..n]); }
            let body = json!({"attached": file, "thread": "t1"}).to_string();
            write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            for _ in l.incoming() { n.fetch_add(1, Relaxed); }
        });
        let until = |what: &str, f: &dyn Fn() -> bool| { for _ in 0..2000 { if f() { return } std::thread::sleep(Duration::from_millis(5)); } panic!("{what}") };
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let t = Target { addr, token: "t".into(), tls: false };
        let up = uploads(tx, t.clone(), DEFAULT_CAP, Arc::new(Mutex::new("t1".into())));
        let (previews, images, going, paths) = (up.previews.clone(), up.images.clone(), up.going.clone(), up.paths.clone());
        let batch = Batch { thread: "t1".into(), at: 0, draft: String::new(), paths, going, lost: Default::default() };
        let png = noise(1200, 900); let sent = png.clone();
        let done = images.done(); let making = images.making();
        assert!(images.loading(), "the poll that draws it runs");
        let work = std::thread::spawn(move || up.run(vec![("a b.png".into(), Body::Bytes(Arc::new(Image::from_bytes(ImageFormat::Png, png))))], making));
        until("no preview while the hub takes nothing", &|| batch.going().first().is_some_and(|(at, _)| previews.get(at).is_some()));
        assert!(images.done() > done, "it is drawn without anything else happening");
        go.send(()).unwrap(); work.join().unwrap();
        until("no end", &|| !images.loading());
        assert!(matches!(rx.try_recv(), Ok(Command::Action(a, _)) if a == "attach-up")); assert!(matches!(rx.try_recv(), Ok(Command::Action(a, v)) if a == "attach-end" && v.contains("k-a b.png")));
        assert_eq!(batch.going(), [(file.to_string(), "a b.png".to_string())]); assert!(previews.get(file).is_some());
        batch.paths.lock().unwrap().clear(); assert!(batch.going().is_empty(), "the hub lists it: drawn once");
        // the message
        let url = "/img?path=/home/user/attachments/t1/k-a%20b.png";
        until("the message's picture", &|| !matches!(images.get_kept(Some(&t), url), super::super::images::Slot::Loading));
        let key = super::super::images::shown_key(url);
        assert_eq!(images.shrunk(&key), Some((1200, 900)));
        assert_eq!(images.decoded(&key).unwrap().size(0).width.0, 480);
        let save = super::super::images::Save { img: previews.get(file).unwrap().thumb, name: "a".into(), src: Some((t.clone(), url.into())), shrunk: true, sent: true };
        assert!(images.original(&save).unwrap().bytes == sent, "saved and enlarged as it was pasted");
        assert_eq!(asked.load(Relaxed), 0, "requests after the upload");
    }
    #[test] fn a_file_the_hub_will_not_list_does_not_hold_up_the_box() {
        let mut a = Attacher::new(None);
        for p in ["/a.png", "/b.png"] { a.batches.push(Batch { thread: "t1".into(), at: 0, draft: String::new(), paths: Arc::new(Mutex::new(vec![p.into()])), going: Default::default(), lost: Default::default() }); }
        a.give_up("/a.png"); assert_eq!(a.batches.len(), 1); assert!(a.batches[0].active());
        a.give_up("/b.png"); assert!(a.batches.is_empty());
    }
    #[cfg(target_os = "linux")]
    #[test] fn a_room_posts_once_the_hub_lists_the_picture() {
        let o = crate::screens::size_matrix::child("screens::attach::tests::a_rooms_picture_in_a_window", &crate::tmp::dir("room-picture-home")).output().unwrap();
        assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("ALL SAID"), "{}\n{}", o.status, String::from_utf8_lossy(&o.stderr));
    }
    /// The picture of a room's page names no thread: its upload stayed on its way for ever, and Enter and Send did nothing.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "opens a window: a_room_posts_once_the_hub_lists_the_picture runs it in a home of its own"]
    fn a_rooms_picture_in_a_window() {
        gpui::enable_headless_windows();
        let token_file = crate::tmp::dir("room-picture").join("unused");
        Application::headless().run(move |cx| {
            let window = cx.open_window(WindowOptions::default(), move |w, cx| cx.new(|cx| {
                let mut a = crate::screens::text_bounds::test_app(w, cx, token_file); (a.pair, a.usable) = (None, true); a
            })).unwrap();
            window.update(cx, |a, _, cx| {
                let (tx, _rx) = tokio::sync::mpsc::channel(256); a.tx = tx;
                let page = |a: &mut crate::Backplane, listed: Value, cx: &mut Context<crate::Backplane>| {
                    let shown = json!({"thread": {"id": ""}, "bot": {"kind": "room", "id": "r1", "name": "Lab", "posts": [], "attaching": listed, "uploading": ""}});
                    a.receive(crate::hub::Event::Picture(json!({"shown": shown}), Default::default()), cx);
                    crate::screens::settings::sync(a, cx);
                };
                let press = |a: &mut crate::Backplane, cx: &mut Context<crate::Backplane>| {
                    crate::screens::bots::send_post(a, "rpost", "room-post", cx);
                    a.screens.fields["rpost"].input.read(cx).content.to_string()
                };
                page(a, json!([]), cx);
                a.screens.fields["rpost"].input.clone().update(cx, |i, cx| i.set("look".into(), cx));
                a.screens.attacher.batches.push(Batch { thread: "room:r1".into(), at: 0, draft: String::new(), paths: Arc::new(Mutex::new(vec!["abc.png".into()])), going: Default::default(), lost: Default::default() });
                assert_eq!(press(a, cx), "look", "the hub does not list the picture yet: the post waits in the box");
                page(a, json!([{"path": "abc.png", "name": "abc.png", "image": true}]), cx);
                assert_eq!(press(a, cx), "", "it does: the post goes");
            }).unwrap();
            println!("ALL SAID");
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
    }
    #[test] fn a_failed_upload_leaves_no_picture_behind() {
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        let up = uploads(tx, Target { addr: "127.0.0.1:1".into(), token: "t".into(), tls: false }, DEFAULT_CAP, Arc::new(Mutex::new("t1".into())));
        up.run(vec![("a.png".into(), Body::Bytes(Arc::new(Image::from_bytes(ImageFormat::Png, noise(400, 300)))))], up.images.making());
        assert!(up.going.lock().unwrap().is_empty() && up.previews.entries.lock().unwrap().is_empty() && up.paths.lock().unwrap().is_empty());
    }
    /// The next command ends an upload without a file: the hub takes its "Uploading" away.
    fn ended(rx: &mut tokio::sync::mpsc::Receiver<Command>) -> bool {
        matches!(rx.try_recv(), Ok(Command::Action(a, v)) if a == "attach-end" && serde_json::from_str::<Value>(&v).unwrap() == json!({"thread": "t1"}))
    }
    /// An empty one, one that is gone, a folder and one that is too big each used to be left out without a word.
    #[test] fn a_file_that_does_not_go_up_is_named_with_its_reason() {
        let d = crate::tmp::dir("att-lost"); let at = |n: &str| d.join(n);
        std::fs::write(at("empty.txt"), b"").unwrap(); std::fs::create_dir(at("parts")).unwrap(); std::fs::write(at("big.step"), b"123456").unwrap(); // i18n-ok: test
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let up = uploads(tx, Target { addr: "127.0.0.1:1".into(), token: "t".into(), tls: false }, 5, Arc::new(Mutex::new("t1".into())));
        let lost = up.lost.clone(); let failed = up.failed.clone();
        up.run(["empty.txt", "gone.pdf", "parts", "big.step"].map(|n| (n.to_string(), Body::File(at(n)))).into(), up.images.making());
        let lines: Vec<String> = lost.lock().unwrap().iter().map(|(t, l)| { assert_eq!(t, "t1"); l.clone() }).collect();
        assert_eq!(lines, ["empty.txt: empty", "gone.pdf: This file could not be read.", "parts: This file could not be read.", "big.step: attachments are limited to 0 MB"]); // i18n-ok: test
        assert!(failed.load(Relaxed));
        for _ in 0..4 { assert!(ended(&mut rx)); } assert!(rx.try_recv().is_err(), "none was announced"); // i18n-ok: test
        let mut a = Attacher::new(None); a.lost = lost;
        assert_eq!(a.take_lost("t2"), None); assert_eq!(a.take_lost("t1").unwrap(), lines.join(" \u{b7} ")); assert_eq!(a.take_lost("t1"), None, "said once"); // i18n-ok: test
    }
    #[test] fn the_hubs_reason_is_said_in_words() {
        let hub = |v: Value| why(&v);
        assert_eq!(hub(json!({"uiError": "upload.cap", "uiDetail": "512", "text": "x"})), "attachments are limited to 512 MB"); // i18n-ok: test
        assert_eq!(hub(json!({"uiError": "upload.network"})), "the upload did not reach the hub"); // i18n-ok: test
        assert_eq!(hub(json!({"text": "No space left on device", "uiError": "upload.new"})), "No space left on device"); // i18n-ok: test
        assert_eq!(hub(json!({})), "the upload failed"); // i18n-ok: test
    }
    /// A linked machine's thread: the hub has no folder for it, and the file was gone without a word while the words went out.
    #[test] fn a_linked_machines_thread_refuses_a_file_at_once() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8); let images = Images::default();
        let mut a = Attacher::new(Some(Target { addr: "127.0.0.1:1".into(), token: "t".into(), tls: false }));
        let picture = ComposerEvent::Image { bytes: noise(8, 8), ext: "png" };
        let mut put = |thread: &str, ev: &ComposerEvent| a.event(&tx, &images, thread, DEFAULT_CAP, ev, "see", 3).map(|()| a.batches.len());
        for th in ["lap~t1", "hub|lap~t1"] {
            assert_eq!(put(th, &picture).unwrap_err(), "Images go to threads on this machine only."); // i18n-ok: test
            assert_eq!(put(th, &ComposerEvent::Files(vec!["/x/a.png".into(), "/x/b.jpg".into()])).unwrap_err(), "Images go to threads on this machine only."); // i18n-ok: test
            assert_eq!(put(th, &ComposerEvent::Files(vec!["/x/a.png".into(), "/x/b.step".into()])).unwrap_err(), "Files go to threads on this machine only."); // i18n-ok: test
        }
        assert!(rx.try_recv().is_err(), "nothing is on its way"); // i18n-ok: test
        assert_eq!(put("room:lap~r1", &picture), Ok(1), "a room's pictures are carried there"); // i18n-ok: test
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn a_message_stays_when_its_file_did_not_go_up() {
        let o = crate::screens::size_matrix::child("screens::attach::tests::a_lost_file_in_a_window", &crate::tmp::dir("lost-file-child")).output().unwrap();
        assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("ALL SAID"), "{}\n{}", o.status, String::from_utf8_lossy(&o.stderr));
    }
    /// Send pressed the moment the upload failed, and a spoken "send" that waited for it: the words stay in the box, and the line names the file.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "opens a window: a_message_stays_when_its_file_did_not_go_up runs it in a home of its own"]
    fn a_lost_file_in_a_window() {
        gpui::enable_headless_windows();
        let token_file = crate::tmp::dir("lost-file").join("unused");
        Application::headless().run(move |cx| {
            let window = cx.open_window(WindowOptions::default(), move |w, cx| cx.new(|cx| {
                let mut a = crate::screens::text_bounds::test_app(w, cx, token_file); (a.pair, a.usable) = (None, true); a
            })).unwrap();
            let going = window.update(cx, |a, _, cx| {
                let (tx, _rx) = tokio::sync::mpsc::channel(256); a.tx = tx; a.status = "Connected".into(); // i18n-ok: test
                let shown = json!({"thread": {"id": "t1", "entries": [], "attaching": []}});
                a.receive(crate::hub::Event::Picture(json!({"shown": shown}), Default::default()), cx);
                let sent = a.screens.unsent.items.len();
                a.input.update(cx, |i, cx| i.set("see the sheet".into(), cx));
                a.screens.attacher.lost.lock().unwrap().push(("t2".into(), "other.pdf: the upload failed".into())); // i18n-ok: test
                a.screens.attacher.lost.lock().unwrap().push(("t1".into(), "a.pdf: the upload failed".into())); // i18n-ok: test
                a.do_send(cx);
                assert_eq!((a.input.read(cx).content.as_str(), a.error.as_str()), ("see the sheet", "a.pdf: the upload failed"));
                a.screens.attacher.lost.lock().unwrap().push(("t1".into(), "b.pdf: the upload failed".into())); // i18n-ok: test
                a.receive(crate::hub::Event::Data("attach-failed", Value::Null), cx);
                assert_eq!(a.error, "a.pdf: the upload failed \u{b7} b.pdf: the upload failed", "both are named"); // i18n-ok: test
                // spoken, while a file is on its way
                let paths = Arc::new(Mutex::new(Vec::new())); let lost = Arc::new(AtomicBool::new(false));
                a.screens.attacher.batches.push(Batch { thread: "t1".into(), at: 0, draft: String::new(), paths: paths.clone(), going: Default::default(), lost: lost.clone() });
                a.voice_command("t1", &json!({"cmd": "send", "cut": 0}), cx);
                assert_eq!(a.input.read(cx).content.as_str(), "", "it waits for the file"); // i18n-ok: test
                assert_eq!(a.screens.unsent.items.len(), sent);
                a.screens.attacher.lost.lock().unwrap().push(("t1".into(), "c.pdf: the upload failed".into())); lost.store(true, Relaxed); // i18n-ok: test
                drop(paths); sent
            }).unwrap();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_millis(600)).await;
                window.update(cx, |a, _, cx| {
                    assert_eq!(a.input.read(cx).content.as_str(), "see the sheet"); // i18n-ok: test
                    assert!(a.error.ends_with("c.pdf: the upload failed"), "{}", a.error); // i18n-ok: test
                    assert_eq!(a.screens.unsent.items.len(), going, "nothing went out without its file"); // i18n-ok: test
                    println!("ALL SAID");
                }).unwrap();
                cx.update(|cx| cx.quit())
            }).detach();
        });
    }
    /// Its preview was asked for while it was there; it was empty when its turn to upload came.
    #[test] fn a_file_gone_before_its_turn_is_not_on_its_way() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let up = uploads(tx, Target { addr: "127.0.0.1:1".into(), token: "t".into(), tls: false }, DEFAULT_CAP, Arc::new(Mutex::new("t1".into())));
        let batch = Batch { thread: "t1".into(), at: 0, draft: String::new(), paths: up.paths.clone(), going: up.going.clone(), lost: up.failed.clone() };
        up.going.lock().unwrap().push(Going { id: "up:x".into(), name: "a.png".into(), path: None });
        assert_eq!(batch.going().len(), 1, "on its way while the uploads run");
        up.upload(Up { id: "up:x".into(), name: "a.png".into(), body: bytes(b""), held: None });
        assert_eq!(*up.lost.lock().unwrap(), [("t1".to_string(), "a.png: empty".to_string())]); // i18n-ok: test
        drop(up); assert!(ended(&mut rx) && rx.try_recv().is_err(), "nothing was announced or sent"); // i18n-ok: test
        assert!(!batch.active() && batch.going().is_empty());
    }
    #[test] fn preview_fifo_expires_only_confirmed_drafts() {
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(8, 4).write_to(&mut out, image::ImageFormat::Png).unwrap();
        let cache = Previews::default();
        let pic = Arc::new(Image::from_bytes(ImageFormat::Png, out.into_inner()));
        for n in 0..33 { cache.make(&n.to_string(), &pic).unwrap(); }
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
    /// A real round trip against a one-shot local server: the bytes after the head arrive intact.
    #[test] fn uploads_bytes_and_reports_attach_end() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); let addr = l.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap(); let mut buf = Vec::new(); let mut chunk = [0u8; 4096];
            loop { let n = s.read(&mut chunk).unwrap(); buf.extend_from_slice(&chunk[..n]); if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") { if buf.len() >= p + 4 + 5 { break; } } }
            let text = String::from_utf8_lossy(&buf).to_string(); assert!(text.ends_with("hello"), "{text}");
            let body = "{\"attached\":\"/a/b.pdf\",\"thread\":\"t1\"}";
            write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        });
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let current: Current = Arc::new(Mutex::new("t1".into()));
        let up = uploads(tx, Target { addr, token: "t".into(), tls: false }, DEFAULT_CAP, current);
        let batch = Batch { thread: "t1".into(), at: 0, draft: String::new(), paths: up.paths.clone(), going: up.going.clone(), lost: up.failed.clone() };
        let worker = std::thread::spawn(move || up.run(vec![("b.pdf".into(), bytes(b"hello"))], up.images.making()));
        let wait = |rx: &mut tokio::sync::mpsc::Receiver<Command>| { for _ in 0..200 { if let Ok(c) = rx.try_recv() { return c; } std::thread::sleep(Duration::from_millis(25)); } panic!("no command") };
        match wait(&mut rx) { Command::Action(a, v) => { assert_eq!(a, "attach-up"); assert!(v.contains("\"size\":5")); } c => panic!("{c:?}") }
        match wait(&mut rx) { Command::Action(a, v) => { assert_eq!(a, "attach-end"); assert!(v.contains("/a/b.pdf")); } c => panic!("{c:?}") }
        server.join().unwrap(); worker.join().unwrap();
        assert!(batch.pending());
        assert!(!batch.active());
        let mut a = Attacher::new(None);
        a.batches.push(batch);
        a.give_up("/a/b.pdf");
        assert!(a.batches.is_empty());
    }
    #[test] fn over_the_cap_never_uploads_and_a_switch_keeps_the_reason() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let t = Target { addr: "127.0.0.1:1".into(), token: "t".into(), tls: false }; let cur: Current = Arc::new(Mutex::new("t1".into()));
        let up = uploads(tx.clone(), t.clone(), 5, cur.clone()); up.run(vec![("big.bin".into(), bytes(&[1; 10]))], up.images.making());
        assert!(ended(&mut rx)); assert!(rx.try_recv().is_err(), "uploaded past the cap");
        *cur.lock().unwrap() = "t2".into();   // the person switched threads; the connection refuses, so it is the network error, which waits for t1
        let up = uploads(tx, t, 100, cur.clone()); let lost = up.lost.clone(); up.run(vec![("a.bin".into(), bytes(&[1; 3]))], up.images.making());
        assert!(matches!(rx.try_recv(), Ok(Command::Action(a, _)) if a == "attach-up")); assert!(ended(&mut rx) && rx.try_recv().is_err());
        assert_eq!(*lost.lock().unwrap(), [("t1".to_string(), "a.bin: the upload did not reach the hub".to_string())]); // i18n-ok: test
    }
}
