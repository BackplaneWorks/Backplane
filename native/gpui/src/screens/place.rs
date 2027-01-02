//! Where the person is, kept across a relaunch: the view the hub last drew (its target and session: thread, panel, viewer, folds), where the
//! reader was in the thread on screen, and the sidebar. That reading place counts only for a window back at once (`SAME_VISIT`): any other opening of a thread shows its newest message. One small file (0600) beside the token, like the drafts, which stay in their own file and out of this one.
//! Written a moment after each change, and on quit; SIGTERM quits cleanly, so a new build taking over loses nothing (scripts/dev-reload.sh).
//! A scripted run starts clean and saves nothing, unless BACKPLANE_GPUI_PLACE=1 asks for it (the reload test).
use crate::{hub::Config, Backplane};
use gpui::Context;
use serde_json::{json, Map, Value};
use super::browser_reveal::Seen;
use std::{collections::HashMap, path::{Path, PathBuf}, sync::{atomic::{AtomicBool, Ordering}, mpsc, Mutex, OnceLock}, time::Duration};

const MAX_FILE: u64 = 1 << 20;
const MAX_SESSION: usize = 256 * 1024;
/// A window back within this of the last one's end (an update, a new build) is the same visit: the reader is where they were.
const SAME_VISIT: Duration = Duration::from_secs(60);
const DEBOUNCE: Duration = Duration::from_millis(300);
/// How often the window's own part (scroll, sidebar) is looked at. No frame is asked for: nothing is drawn unless something else changed.
const LOOK: Duration = Duration::from_millis(500);
/// A thread's place: the row at the top of the list and the px scrolled into it. A row stays itself however many rows land above it or are measured.
pub type RowPlace = (String, f32);

#[derive(Clone, Debug, PartialEq)]
pub struct Place { pub target: Value, pub session: Value, /** the thread on screen and the reader's place in it; none at its end */ pub at: Option<(String, RowPlace)>, pub sidebar: bool, /** the Browser shows each thread's window answered (browser_reveal.rs) */ pub browser: HashMap<String, Seen> }
impl Default for Place { fn default() -> Self { Self { target: Value::Null, session: Value::Null, at: None, sidebar: true, browser: HashMap::new() } } }

/// The session as kept: drafts live in gpui-drafts.json, the request id is the hub's to count afresh, and a session too big to keep loses its scratch.
pub fn kept_session(session: &Value) -> Value {
    let Some(o) = session.as_object() else { return Value::Null };
    let mut s: Map<String, Value> = o.iter().filter(|(k, _)| !["drafts", "rid"].contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    if serde_json::to_string(&s).map_or(true, |t| t.len() > MAX_SESSION) { s.remove("info"); }
    Value::Object(s)
}

/// A session to open with: what was kept, with the fields every session has.
pub fn opened_session(kept: &Value, rid: u64) -> Value {
    let mut s = json!({"sel": "", "rid": rid, "drafts": {}, "open": {}, "adding": false, "panel": false, "info": {}});
    for (k, v) in kept.as_object().into_iter().flatten() { s[k] = v.clone(); }
    s["rid"] = json!(rid); s["drafts"] = json!({}); s
}

/// Bounded, and anything unreadable is no place at all: the client opens as it does on a first run.
pub fn load(path: &Path) -> Option<Place> {
    if std::fs::metadata(path).ok()?.len() > MAX_FILE { return None; }
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    if v["version"] != 2 || !v["target"].is_object() || !v["session"].is_object() { return None; }
    let at = v["at"].as_object().and_then(|o| Some((o["thread"].as_str()?.to_string(), (o["row"].as_str()?.to_string(), o["px"].as_f64().filter(|y| y.is_finite())? as f32))));
    Some(Place { target: v["target"].clone(), session: v["session"].clone(), at, sidebar: v["sidebar"].as_bool().unwrap_or(true),
        browser: v["browser"].as_object().into_iter().flatten().filter_map(|(k, s)| Some((k.clone(), (s[0].as_u64()?, s[1].as_bool()?)))).take(super::browser_reveal::MAX).collect() })
}

/// Through a temp file (0600: a session can name what the person was looking at), so a crash never leaves half a file.
pub fn save(path: &Path, p: &Place) {
    if p.target.is_null() { return; }
    let at = p.at.as_ref().map(|(thread, (row, y))| json!({"thread": thread, "row": row, "px": y}));
    let Ok(text) = serde_json::to_string(&json!({"version": 2, "target": p.target, "session": p.session, "at": at, "sidebar": p.sidebar, "browser": p.browser})) else { return };
    if text.len() as u64 > MAX_FILE { return; }
    let tmp = path.with_extension("tmp");
    let ok = {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new(); o.write(true).create(true).truncate(true);
        #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; o.mode(0o600); }
        o.open(&tmp).and_then(|mut f| f.write_all(text.as_bytes())).is_ok() && crate::plat::make_private(&tmp).is_ok()
    };
    if ok { let _ = std::fs::rename(tmp, path); }
}

enum Msg { View(Value, Value), Window(Option<(String, RowPlace)>, bool, Option<HashMap<String, Seen>>), Flush(mpsc::Sender<()>), Retarget(PathBuf, Place, mpsc::Sender<()>) }

/// The background writer: a note is cheap, the file is written after DEBOUNCE of quiet.
struct Writer { tx: Mutex<mpsc::Sender<Msg>> }
impl Writer {
    fn start(mut path: PathBuf, mut place: Place) -> Self {
        let (tx, rx) = mpsc::channel::<Msg>();
        std::thread::Builder::new().name("place".into()).spawn(move || {
            let mut dirty = false;
            loop {
                match rx.recv_timeout(DEBOUNCE) {
                    Ok(Msg::View(t, s)) => { let s = kept_session(&s); if t != place.target || s != place.session { place.target = t; place.session = s; dirty = true; } }
                    Ok(Msg::Window(o, b, seen)) => {
                        if o != place.at || b != place.sidebar { place.at = o; place.sidebar = b; dirty = true; }
                        if let Some(s) = seen.filter(|s| *s != place.browser) { place.browser = s; dirty = true; }
                    }
                    // the window's end: written whether or not it changed, the file's time says when (`same_visit`)
                    Ok(Msg::Flush(ack)) => { save(&path, &place); dirty = false; let _ = ack.send(()); }
                    Ok(Msg::Retarget(next_path, next_place, ack)) => {
                        if dirty { save(&path, &place); dirty = false; }
                        path = next_path; place = next_place;
                        let _ = ack.send(());
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => { if dirty { save(&path, &place); dirty = false; } }
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        }).expect("place writer");
        Self { tx: Mutex::new(tx) }
    }
    fn send(&self, m: Msg) -> bool { self.tx.lock().map_or(false, |t| t.send(m).is_ok()) }
    fn flush(&self) { let (a, r) = mpsc::channel(); if self.send(Msg::Flush(a)) { let _ = r.recv_timeout(Duration::from_secs(1)); } }
    fn retarget(&self, next_path: PathBuf, next_place: Place) {
        let (a, r) = mpsc::channel();
        if self.send(Msg::Retarget(next_path, next_place, a)) { let _ = r.recv_timeout(Duration::from_secs(1)); }
    }
}

/// A file kept beside the hub's credential. A paired hub's credential is `hubs/<key>.token`, shared folder: its files carry the hub's key
/// (`hubs/<key>.gpui-place.json`), so one hub's saved place (a bot or thread of that hub) is never opened on another.
pub fn beside_credential(token_file: &Path, name: &str) -> PathBuf {
    let in_hubs = token_file.parent().and_then(|d| d.file_name()).is_some_and(|d| d == "hubs");
    match (in_hubs, token_file.file_stem().and_then(|s| s.to_str())) {
        (true, Some(stem)) => token_file.with_file_name(format!("{stem}.{name}")),
        _ => token_file.with_file_name(name),
    }
}

static WRITER: OnceLock<Writer> = OnceLock::new();
/// What was saved, until each part has been handed over: the view to the hub worker, the rest to the window.
static SAVED_VIEW: Mutex<Option<(Value, Value)>> = Mutex::new(None);
static SAVED_WINDOW: Mutex<Option<(Option<(String, RowPlace)>, bool)>> = Mutex::new(None);
static SAVED_BROWSER: Mutex<Option<HashMap<String, Seen>>> = Mutex::new(None);
static TERM: AtomicBool = AtomicBool::new(false);

fn same_visit(path: &Path) -> bool {
    std::fs::metadata(path).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|gone| gone < SAME_VISIT))
}

/// Called once, before the hub worker starts.
pub fn open(config: &Config) {
    if config.script.is_some() && std::env::var_os("BACKPLANE_GPUI_PLACE").is_none() { return; }
    let path = beside_credential(&config.token_file, "gpui-place.json");
    let mut saved = load(&path);
    if !same_visit(&path) { if let Some(p) = &mut saved { p.at = None; } }
    if let Some(p) = &saved {
        eprintln!("GPUI_LOG {}", json!({"place": {"target": p.target["kind"], "at": p.at.is_some(), "sidebar": p.sidebar}}));
        if let Ok(mut v) = SAVED_VIEW.lock() { *v = Some((p.target.clone(), p.session.clone())); }
        if let Ok(mut w) = SAVED_WINDOW.lock() { *w = Some((p.at.clone(), p.sidebar)); }
        if let Ok(mut b) = SAVED_BROWSER.lock() { *b = Some(p.browser.clone()); }
    }
    let _ = WRITER.set(Writer::start(path, saved.unwrap_or_default()));
}
/// Switch the place writer to another hub's credential folder (in-process hub switch): flushes the old hub's place
/// first so hub B's thread ids are never written into hub A's `gpui-place.json`.
pub fn retarget(token_file: &Path) {
    let path = beside_credential(token_file, "gpui-place.json");
    let mut saved = load(&path);
    if let Some(p) = &mut saved { p.at = None; } // going to another hub opens its thread
    if let Ok(mut v) = SAVED_VIEW.lock() { *v = saved.as_ref().map(|p| (p.target.clone(), p.session.clone())); }
    if let Ok(mut w) = SAVED_WINDOW.lock() { *w = saved.as_ref().map(|p| (p.at.clone(), p.sidebar)); }
    if let Ok(mut b) = SAVED_BROWSER.lock() { *b = saved.as_ref().map(|p| p.browser.clone()); }
    if let Some(w) = WRITER.get() { w.retarget(path, saved.unwrap_or_default()); }
}
/// The hub worker's first view: the target and session to open with.
pub fn take_view() -> Option<(Value, Value)> { SAVED_VIEW.lock().ok()?.take() }
/// The Browser shows answered before (screens/browser_reveal.rs).
pub fn take_browser() -> HashMap<String, Seen> { SAVED_BROWSER.lock().ok().and_then(|mut b| b.take()).unwrap_or_default() }
/// The hub answered a view: this is where the person is now.
pub fn note_view(target: &Value, session: &Value) { if let Some(w) = WRITER.get() { w.send(Msg::View(target.clone(), session.clone())); } }

#[cfg(unix)] fn on_term() {
    unsafe extern "C" { fn signal(signum: i32, handler: usize) -> usize; }
    const SIGTERM: i32 = 15;
    extern "C" fn term(_: i32) { TERM.store(true, Ordering::SeqCst); unsafe { signal(SIGTERM, 0); } } // a second TERM ends a window too stuck to quit
    unsafe { signal(SIGTERM, term as extern "C" fn(i32) as usize); }
}
#[cfg(not(unix))] fn on_term() {}

/// The window's half: look at the scroll and sidebar now and then, save on quit, and quit on SIGTERM (after the question about unsaved
/// KiCad work, when there is some: a second TERM then ends it at once).
pub fn watch(cx: &mut Context<Backplane>) {
    if WRITER.get().is_none() { return; }
    on_term();
    cx.on_app_quit(|this, _| { this.place_note(); if let Some(w) = WRITER.get() { w.flush(); } async {} }).detach();
    cx.spawn(async move |weak, cx| {
        let mut asked = false;
        loop {
            cx.background_executor().timer(LOOK).await;
            if weak.update(cx, |this, _| this.place_note()).is_err() { break; }
            if TERM.swap(false, Ordering::SeqCst) {
                if cx.update(|cx| { let free = crate::closing::free(cx, |cx| cx.quit()); if free { cx.quit() } free }).unwrap_or(true) { break; }
                asked = true;
            } else if asked && !crate::closing::asking() { on_term(); asked = false; } // they stayed: the next one asks again
        }
    }).detach();
}

/// The place to keep for a thread, from the row at the top of its list: none past the last row, its end, so it opens at its end.
pub fn kept_place(rows: &[Value], top: usize, px: f32) -> Option<RowPlace> { rows.get(top).map(|r| (r["id"].as_str().unwrap_or("").to_string(), px)) }

impl Backplane {
    /// A thread's picture landed. The first after a start brings the reader's place back, when it is the thread they were in.
    pub(crate) fn place_restore(&mut self, raw: &str) {
        let Some((at, sidebar)) = SAVED_WINDOW.lock().ok().and_then(|mut w| w.take()) else { return };
        self.ui_epoch += 1; // (the sidebar is this device's setting now, local.rs)
        let place = at.filter(|(thread, _)| thread == raw).map(|(_, p)| p);
        let row = place.as_ref().map(|(r, _)| r.clone());
        self.timeline_start(raw, place);
        self.m("place", json!({"thread": raw, "row": row, "sidebar": sidebar}));
    }
    fn place_note(&mut self) {
        let Some(w) = WRITER.get() else { return };
        if self.screens.seeking.is_some() { return; } // the place is on its way back; the list is not at it yet
        let at = if self.selected.is_empty() { None } else { self.timeline_place().map(|p| (self.selected.clone(), p)) };
        w.send(Msg::Window(at, self.sidebar_open, self.screens.browser_reveal.kept()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(n: &str) -> crate::tmp::TempFile { crate::tmp::file(&format!("gpui-place-{n}"), "gpui-place.json") }
    #[test] fn each_paired_hub_keeps_its_own_place() {
        let (a, b, local) = (Path::new("/c/hubs/desk.ts.net_3797.token"), Path::new("/c/hubs/other_3797.token"), Path::new("/h/home/token"));
        assert_ne!(beside_credential(a, "gpui-place.json"), beside_credential(b, "gpui-place.json"));
        assert_eq!(beside_credential(a, "gpui-place.json"), Path::new("/c/hubs/desk.ts.net_3797.gpui-place.json"));
        assert_eq!(beside_credential(local, "gpui-place.json"), Path::new("/h/home/gpui-place.json"));
    }
    fn place() -> Place {
        Place { target: json!({"kind": "thread", "id": "t1"}), session: json!({"sel": "t1", "panel": true, "open": {"fold:a": "1"}, "info": {"view.kind:t1": "board"}}), at: Some(("t1".into(), ("m7".into(), 12.5))), sidebar: false, browser: HashMap::from([("t1".to_string(), (5, true))]) }
    }
    #[test] fn drafts_never_reach_the_file() {
        let s = kept_session(&json!({"sel": "t1", "rid": 9, "drafts": {"t1": "a pasted secret"}, "panel": true}));
        assert_eq!(s, json!({"sel": "t1", "panel": true}));
        let f = file("dr"); save(&f, &Place { session: s, ..place() }); assert!(!std::fs::read_to_string(&f).unwrap().contains("secret"));
    }
    #[test] fn a_huge_session_loses_its_scratch_and_keeps_the_thread() {
        let s = kept_session(&json!({"sel": "t1", "info": {"x": "y".repeat(MAX_SESSION + 1)}}));
        assert_eq!(s, json!({"sel": "t1"}));
    }
    #[test] fn a_place_comes_back_as_it_was_and_one_from_before_the_browser_shows_loads() {
        let f = file("whole"); save(&f, &place()); assert_eq!(load(&f), Some(place()));
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap(); v.as_object_mut().unwrap().remove("browser");
        std::fs::write(&f, v.to_string()).unwrap(); assert_eq!(load(&f), Some(Place { browser: HashMap::new(), ..place() }));
    }
    #[test] fn the_reading_place_is_for_a_window_back_at_once() {
        let f = file("visit"); let w = Writer::start(f.to_path_buf(), place());
        w.flush(); assert!(same_visit(&f), "written at the window's end though nothing changed");
        let old = std::time::SystemTime::now() - SAME_VISIT - Duration::from_secs(1);
        std::fs::File::options().write(true).open(&f).unwrap().set_modified(old).unwrap();
        assert!(!same_visit(&f));
        // the places per thread of a file from before are not read: each of those threads opens at its end
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap(); v.as_object_mut().unwrap().remove("at"); v["offsets"] = json!({"t1": {"row": "m7", "px": 1.0}});
        std::fs::write(&f, v.to_string()).unwrap(); assert_eq!(load(&f).unwrap().at, None);
    }
    #[test] fn a_bad_file_is_no_place() {
        let f = file("bad");
        for text in ["", "not json", "{}", r#"{"version":3,"target":{},"session":{}}"#, r#"{"version":2,"target":null,"session":{}}"#, r#"{"version":1,"target":{"kind":"thread"},"session":{},"offsets":{"t1":-640.5}}"#] { std::fs::write(&f, text).unwrap(); assert_eq!(load(&f), None, "{text}"); }
        std::fs::write(&f, vec![b' '; MAX_FILE as usize + 1]).unwrap(); assert_eq!(load(&f), None);
        assert_eq!(load(&file("none").with_file_name("absent.json")), None);
    }
    #[test] fn retarget_flushes_old_hub_and_isolates_new_hub_place() {
        let fa = file("retarget-a");
        let fb = fa.with_file_name("retarget-b.json");
        let w = Writer::start(fa.to_path_buf(), Place::default());
        w.send(Msg::View(json!({"kind": "thread", "id": "tA"}), json!({"sel": "tA"})));
        w.retarget(fb.clone(), Place::default());
        assert_eq!(load(&fa).unwrap().target["id"], "tA", "old hub place flushed before switch");
        w.send(Msg::View(json!({"kind": "thread", "id": "tB"}), json!({"sel": "tB"})));
        w.flush();
        assert_eq!(load(&fa).unwrap().target["id"], "tA", "hub B place never overwrites hub A");
        assert_eq!(load(&fb).unwrap().target["id"], "tB");
        drop(w);
    }
}
