//! Drafts per thread survive a restart: one small JSON file (0600; drafts can hold pasted secrets) beside the
//! token, and a second one for the long texts that go over its limits. Pure load/save plus one background writer that debounces keystrokes and flushes on request.
use super::attach::raw_id;
use std::{collections::HashMap, path::{Path, PathBuf}, sync::mpsc, time::Duration};

pub const MAX_BYTES: usize = 256 * 1024;
const MAX_ONE: usize = 64 * 1024;
const MAX_FILE: u64 = 2 * MAX_BYTES as u64;
const DEBOUNCE: Duration = Duration::from_millis(400);
const RETRY: Duration = Duration::from_secs(2);
/// The long texts (over MAX_ONE, or past MAX_BYTES) have a file of their own: an older window throws a drafts file over MAX_FILE away whole, and
/// it knows nothing of this one. They were kept nowhere, and a restart lost them.
const MAX_LONG: usize = 16 << 20;
fn long_path(path: &Path) -> PathBuf { path.with_extension("long.json") }
type Drafts = HashMap<String, String>;
fn read(path: &Path, max: usize) -> Drafts {
    crate::keepfile::read(path, max as u64)
}

/// Written into the short file at each save under the empty name, which every older window drops: a short file without it was last written by one.
const MARK: &str = "1";
/// The short texts, the long ones, and whether the files need putting in order before a save. Bounded: a file over the limit, or a draft over one
/// limit, is ignored rather than loaded. A thread in both: an older window, which cannot see the long text, had a new one typed there, and both
/// are the person's: the short one, an empty line, the long one. With the mark a crash between our own writes left it, and the short one counts.
fn files(path: &Path) -> (Drafts, Drafts, bool) {
    let mut short = read(path, MAX_FILE as usize); let older = !short.is_empty() && short.remove("").is_none();
    short.retain(|k, v| !k.is_empty() && v.len() <= MAX_ONE); let mut short = normalize(short);
    let mut long = read(&long_path(path), 2 * MAX_LONG); long.retain(|k, _| !k.is_empty());
    if older { for (k, t) in long.iter_mut() { if let Some(v) = short.remove(k) {
        // (joined already, by a save that did not get to the short file)
        if *t != v && !t.strip_prefix(v.as_str()).is_some_and(|r| r.starts_with("\n\n")) { *t = format!("{v}\n\n{t}"); }
    } } }
    let n = long.len(); long.retain(|k, _| !short.contains_key(k));
    let untidy = older || long.len() != n;
    (short, long, untidy)
}
pub fn load(path: &Path) -> HashMap<String, String> { let (short, mut m, _) = files(path); m.extend(short); normalize(m) }

/// Drafts saved before the client always used the thread's own id carry `<hub>|<id>` keys as well: strip them. When both forms hold a draft the
/// longer is kept (a draft being typed grows; the file has no times to say which was last), ties go to the plain key.
pub fn normalize(m: HashMap<String, String>) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    // qualified keys first, plain ones after: a plain key wins a tie (`>=`), the longer text wins otherwise
    let mut keys: Vec<&String> = m.keys().collect(); keys.sort_by_key(|k| (!k.contains('|'), (*k).clone()));
    for k in keys {
        let (r, v) = (raw_id(k).to_string(), m[k].clone());
        if out.get(&r).map_or(true, |old| v.len() >= old.len()) { out.insert(r, v); }
    }
    out
}

/// Switching threads: the draft in the box is saved under the thread being left (by its own id) and the target's draft is returned.
/// What the box holds for the thread being left: the box's text, or over a project's page (`page_open`) that thread's own saved draft (the
/// box held the page's text, which is no draft of it: it came back as that thread's draft after a page's Send).
pub fn leaving(map: &HashMap<String, String>, old: &str, box_now: &str, page_open: bool) -> String {
    if page_open { map.get(raw_id(old)).cloned().unwrap_or_default() } else { box_now.to_string() }
}
pub fn switch(map: &mut HashMap<String, String>, old: &str, new: &str, current: &str) -> String {
    let o = raw_id(old);
    if !o.is_empty() { if current.trim().is_empty() { map.remove(o); } else { map.insert(o.to_string(), current.to_string()); } }
    map.get(raw_id(new)).cloned().unwrap_or_default()
}

/// The list's own words, typed with no thread open: kept under this name over a change of hub. No thread's id has a colon (a room's words are under
/// `room:<id>`), and a window that does not know it keeps the text as it keeps any thread's.
pub const LIST: &str = "list:";
/// More words for the list: before the ones it has already, an empty line between (as `files` joins two texts). What to write under `LIST`, None for blank ones.
pub fn list_words(map: &HashMap<String, String>, words: &str) -> Option<String> {
    if words.trim().is_empty() { return None }
    Some(match map.get(LIST).filter(|had| !had.trim().is_empty()) { Some(had) => format!("{words}\n\n{had}"), None => words.to_string() })
}

/// The list's words in the file (`had`) with one window's own put before them, or taken out again. Two windows on one hub have one such name between them.
fn list_with(had: &str, add: bool, words: &str) -> String {
    let (first, last) = (format!("{words}\n\n"), format!("\n\n{words}"));
    if add { return if had.trim().is_empty() { words.into() } else if had == words || had.starts_with(&first) { had.into() } else { first + had } }
    if had == words { return String::new() }
    had.strip_prefix(&first).or_else(|| had.strip_suffix(&last)).map_or_else(|| had.replacen(&(last + "\n\n"), "\n\n", 1), str::to_string)
}

/// The list after a refused thread: whose words the box still holds, and how they were left there (without the marks of the thread's pictures).
pub struct RefusedList { pub thread: String, left: String, /** the thread's saved draft from before an edit on the list took its place */ original: Option<String> }
impl RefusedList {
    pub fn new(thread: &str, left: &str) -> Self { Self { thread: raw_id(thread).to_string(), left: left.to_string(), original: None } }
    /// An emptied box is no edit: Send empties it too.
    pub fn edited(&self, text: &str) -> bool { !text.trim().is_empty() && text != self.left }
    /// Puts the edited text in `map` as the thread's draft, or its original back once the box holds no edit. The draft to write, None when nothing changed.
    pub fn keep(&mut self, map: &mut HashMap<String, String>, text: &str) -> Option<String> {
        let now = map.get(&self.thread).cloned().unwrap_or_default();
        let next = if self.edited(text) { text.to_string() } else { self.original.take()? };
        if self.edited(text) && self.original.is_none() { self.original = Some(now.clone()); }
        if next == now { return None }
        if next.is_empty() { map.remove(&self.thread); } else { map.insert(self.thread.clone(), next.clone()); }
        Some(next)
    }
}

/// A hub picture named `selected` as the active thread (startup, or a hub-driven switch such as opening a bot):
/// returns `Some(next_box_text)` when the composer box must be updated, or `None` when it stays as is.
pub fn on_picture(map: &mut HashMap<String, String>, prev: &str, selected: &str, box_now: &str, page_open: bool) -> Option<String> {
    let new = raw_id(selected);
    if new.is_empty() { return None; }
    let old = raw_id(prev);
    if old.is_empty() {
        if box_now.is_empty() { return map.get(new).cloned().filter(|d| !d.is_empty()); }
        return None;
    }
    if old == new || page_open { return None; }
    Some(switch(map, old, new, box_now))
}

/// Which drafts are kept: not blank, none over MAX_ONE, and in key order while the total stays within MAX_BYTES.
pub fn kept(drafts: &HashMap<String, String>) -> Vec<(&String, &String)> {
    let mut all: Vec<_> = drafts.iter().filter(|(k, v)| !k.is_empty() && !v.trim().is_empty() && v.len() <= MAX_ONE).collect();
    all.sort();
    let mut total = 0usize;
    all.into_iter().filter(|(_, v)| if total + v.len() <= MAX_BYTES { total += v.len(); true } else { false }).collect()
}

/// The texts `kept` leaves out, in key order while their total stays within MAX_LONG.
fn long(drafts: &Drafts) -> Vec<(&String, &String)> {
    let short: std::collections::HashSet<&String> = kept(drafts).into_iter().map(|(k, _)| k).collect();
    let mut all: Vec<_> = drafts.iter().filter(|(k, v)| !k.is_empty() && !v.trim().is_empty() && !short.contains(k)).collect();
    all.sort();
    let mut total = 0usize;
    all.into_iter().filter(|(_, v)| if total + v.len() <= MAX_LONG { total += v.len(); true } else { false }).collect()
}

/// Both files, so that a crash after any of the writes leaves every thread its text from before or the new one, whole: first the long file with
/// its old texts still in it, then the short one, then the long one without what is no longer long. A write that fails ends it there.
#[cfg(test)] pub fn save(path: &Path, drafts: &HashMap<String, String>) -> bool { save_on(files(path), path, drafts) }
/// What this window changed (an empty text: sent or cleared), on what the files have now: when two windows are open, the other's words stay.
/// `list`: the list's words put away (true) and taken back, in turn.
fn save_changes(path: &Path, changes: &Drafts, list: &[(bool, String)]) -> bool {
    let _lock = crate::keepfile::locked(path);
    let on = files(path); let mut all = on.1.clone(); all.extend(on.0.clone()); let mut all = normalize(all);
    for (k, v) in changes { if v.is_empty() { all.remove(k); } else { all.insert(k.clone(), v.clone()); } }
    for (add, words) in list { let now = list_with(all.get(LIST).map_or("", String::as_str), *add, words); if now.is_empty() { all.remove(LIST); } else { all.insert(LIST.into(), now); } }
    save_on(on, path, &all)
}
/// False: not all of it is on the disk.
fn save_on((short, mut now, untidy): (Drafts, Drafts, bool), path: &Path, drafts: &Drafts) -> bool {
    let (kept, long, lp) = (kept(drafts), long(drafts), long_path(path));
    let mark = (String::new(), MARK.to_string()); let marked = [(&mark.0, &mark.1)];
    if !(crate::keepfile::may_write(path) && crate::keepfile::may_write(&lp)) { return false }
    if untidy && !(write(&lp, &now) && write(path, short.iter().chain(marked))) { return false }
    if long.iter().any(|(k, v)| now.get(*k) != Some(*v)) {
        for (k, v) in &long { now.insert((*k).clone(), (*v).clone()); }
        if !write(&lp, &now) { return false }
    }
    if !write(path, kept.into_iter().chain(marked)) { return false }
    if long.is_empty() { let _ = std::fs::remove_file(&lp); true } else { long.len() == now.len() || write(&lp, long) }
}

/// Write through a temp file (mode 0600) so a crash never leaves half a file.
fn write<'a>(path: &Path, drafts: impl IntoIterator<Item = (&'a String, &'a String)>) -> bool {
    let map: HashMap<_, _> = drafts.into_iter().collect();
    let Ok(text) = serde_json::to_string(&map) else { return false };
    let tmp = crate::keepfile::temp(path);
    let ok = {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new(); o.write(true).create(true).truncate(true);
        #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; o.mode(0o600); }
        o.open(&tmp).and_then(|mut f| { f.write_all(text.as_bytes())?; f.sync_all() }).is_ok() && crate::plat::make_private(&tmp).is_ok()
    };
    ok && std::fs::rename(tmp, path).is_ok()
}

enum Msg { Set(String, String), List(bool, String), Flush(mpsc::Sender<()>), Retarget(PathBuf, mpsc::Sender<()>) }

/// One background writer: `set` is cheap, the file is written after DEBOUNCE of quiet, `flush` writes now. What could not be written is tried again every RETRY.
pub struct Writer { tx: mpsc::Sender<Msg>, /** the room whose words the post box holds now (shown.rs): what they are kept under */ pub post_of: String }
impl Writer {
    pub fn start(mut path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel::<Msg>();
        std::thread::spawn(move || {
            let mut changes = (Drafts::new(), Vec::new()); let mut wait = DEBOUNCE;
            let put = |path: &Path, (texts, list): &mut (Drafts, Vec<(bool, String)>)| {
                if texts.is_empty() && list.is_empty() { return DEBOUNCE }
                if save_changes(path, texts, list) { texts.clear(); list.clear(); DEBOUNCE } else { RETRY }
            };
            loop {
                match rx.recv_timeout(wait) {
                    Ok(Msg::Set(k, v)) => { changes.0.insert(raw_id(&k).to_string(), v); wait = DEBOUNCE; }
                    Ok(Msg::List(add, words)) => { changes.1.push((add, words)); wait = DEBOUNCE; }
                    Ok(Msg::Flush(ack)) => { wait = put(&path, &mut changes); let _ = ack.send(()); }
                    Ok(Msg::Retarget(next_path, ack)) => {
                        put(&path, &mut changes); changes = Default::default(); wait = DEBOUNCE; // (another hub's threads: not for the next file)
                        path = next_path;
                        let _ = ack.send(());
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => wait = put(&path, &mut changes),
                    Err(mpsc::RecvTimeoutError::Disconnected) => { put(&path, &mut changes); return; }
                }
            }
        });
        Self { tx, post_of: String::new() }
    }
    pub fn set(&self, thread: &str, text: &str) { let _ = self.tx.send(Msg::Set(thread.to_string(), text.to_string())); }
    /// The list's words: put away before what the file has under `LIST` (another window's stay), and taken out of it again.
    pub fn list_put(&self, words: &str) { let _ = self.tx.send(Msg::List(true, words.to_string())); }
    pub fn list_taken(&self, words: &str) { let _ = self.tx.send(Msg::List(false, words.to_string())); }
    /// The writer acknowledges one save attempt, including a failure queued for retry.
    fn request_flush(&self) -> mpsc::Receiver<()> {
        let (ack, done) = mpsc::channel();
        let _ = self.tx.send(Msg::Flush(ack));
        done
    }
    /// Write what is pending now, without waiting.
    pub fn kick(&self) { drop(self.request_flush()); }
    /// Give the writer up to a second to finish before returning to the window.
    pub fn flush(&self) { let _ = self.request_flush().recv_timeout(Duration::from_secs(1)); }
    /// Switch to another hub's drafts file (flushing the current hub's pending writes first).
    pub fn retarget(&self, next_path: PathBuf) {
        let (a, r) = mpsc::channel();
        if self.tx.send(Msg::Retarget(next_path, a)).is_ok() { let _ = r.recv_timeout(Duration::from_secs(1)); }
    }
}

#[cfg(test)]
mod tests {
    #[test] fn a_project_pages_text_is_no_draft_of_the_thread_under_it() {
        let mut m = HashMap::new(); m.insert("t1".to_string(), "half a thought".to_string());
        assert_eq!(leaving(&m, "h|t1", "page send check one", true), "half a thought", "the page's text is not the thread's");
        assert_eq!(leaving(&m, "h|t1", "typed here", false), "typed here", "the thread's own box");
        assert_eq!(leaving(&m, "t2", "page text", true), "", "a thread with no draft keeps none");
        let cur = leaving(&m, "t1", "page send check one", true); let shown = switch(&mut m, "t1", "t9", &cur);
        assert_eq!((m.get("t1").map(String::as_str), shown.as_str()), (Some("half a thought"), ""));
    }
    use super::*;
    impl Writer {
        // A disk assertion or the other window's edit depends on the writer's reply.
        // The UI can return before that reply when the disk is slow.
        pub(crate) fn flush_and_wait(&self) { self.request_flush().recv().expect("draft writer stopped before replying"); }
    }
    fn dir(n: &str) -> crate::tmp::TempDir { crate::tmp::dir(&format!("gpui-drafts-{n}")) }
    #[cfg(target_os = "linux")]
    #[test] fn on_the_list_after_a_refused_thread_nothing_is_selected_and_the_words_stay() {
        let home = dir("list-home");
        let o = crate::screens::size_matrix::child("screens::drafts::tests::to_the_list_in_a_window", &home)
            .env("BACKPLANE_GPUI_LOCAL", home.join("picker/local.json")).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    #[cfg(target_os = "linux")]
    #[test] #[ignore = "opens a window: on_the_list_after_a_refused_thread_nothing_is_selected_and_the_words_stay runs it in a home of its own"]
    fn to_the_list_in_a_window() {
        use gpui::AppContext as _;
        use crate::{hub::Event, hubs, screens::hubpick};
        gpui::enable_headless_windows();
        let source = dir("list");
        let token = source.join("token");
        std::fs::write(&token, "standin").unwrap();
        let mut local = hubs::Hub::local();
        local.origin = "http://127.0.0.1:3891".into();
        local.token_file = token.to_string_lossy().into_owned();
        let picker = crate::pairing::dir().unwrap();
        assert_eq!(picker, PathBuf::from(std::env::var_os("BACKPLANE_HOME").unwrap()).join("picker"));
        hubs::save_list(&picker, &[local]).unwrap();
        let remote = "http://127.0.0.1:3892";
        let key = hubs::Hub::remote(remote).key;
        hubs::add_in(&picker, remote, "standin", false).unwrap();
        gpui::Application::headless().with_assets(crate::art::Assets).run(move |cx| {
            crate::art::load_fonts(cx);
            let window = cx.open_window(Default::default(), move |w, cx| cx.new(|cx| { let mut a = crate::screens::text_bounds::test_app(w, cx, token); (a.pair, a.usable) = (None, true); a })).unwrap();
            window.update(cx, |a, _, cx| {
                a.input.update(cx, |i, cx| i.set("already typing".into(), cx)); // i18n-ok: test
                let shown = serde_json::json!({"shown": {"thread": {"id": "t1", "entries": [], "attaching": [{"path": "/a.png", "image": true}]}}});
                a.receive(Event::Picture(shown.clone(), Default::default()), cx);
                assert_eq!(a.input.read(cx).content.to_string(), "already typing"); // i18n-ok: test
                a.input.update(cx, |i, cx| i.set("see [Image 1] here".into(), cx)); // i18n-ok: test
                a.to_list("t2", cx); assert_eq!(a.selected, "t1", "another thread was pressed meanwhile");
                assert_eq!(a.input.read(cx).content.to_string(), "see [Image 1] here"); // i18n-ok: test
                a.to_list("t1", cx); assert_eq!(a.selected, "");
                assert_eq!(a.input.read(cx).content.to_string(), "see here", "the thread's picture is not the next chat's"); // i18n-ok: test
                // A link opens by hub picture, without a sidebar selection.
                a.drafts.insert("t2".into(), "other draft".into()); // i18n-ok: test
                for (id, expected) in [("t2", "other draft"), ("t3", "")] { // i18n-ok: test
                    let shown = serde_json::json!({"shown": {"thread": {"id": id, "entries": []}}});
                    a.receive(crate::hub::Event::Picture(shown, Default::default()), cx);
                    assert_eq!(a.selected, id);
                    assert_eq!(a.input.read(cx).content.to_string(), expected);
                    if id == "t2" { a.to_list("t2", cx); }
                }
                assert_eq!(a.drafts["t1"], "see [Image 1] here"); // i18n-ok: test
                assert_eq!(a.drafts["t2"], "other draft"); // i18n-ok: test

                // The picker switches before Using arrives. Leave a real marked draft on disk.
                let picture = |id: &str| Event::Picture(serde_json::json!({"shown": {"thread": {"id": id, "entries": []}}}), Default::default());
                // Exercise the picker and cache, with the socket worker replaced by a sink.
                let (tx, _commands) = tokio::sync::mpsc::channel(64);
                a.tx = tx;
                a.receive(Event::Picture(shown, Default::default()), cx);
                a.to_list("t1", cx);
                assert_eq!(a.input.read(cx).content.to_string(), "see here"); // i18n-ok: test
                a.screens.pending_draft = Some(("old".into(), 3)); // i18n-ok: test
                hubpick::act(a, hubpick::Act::Use(key.clone()), cx);
                a.screens.drafts.flush_and_wait();
                assert_eq!(a.hubs[0].key, key);
                assert!(a.input.read(cx).content.is_empty(), "carried text crossed hubs");
                assert!(a.screens.pending_draft.is_none());
                assert_eq!(load(&source.join("gpui-drafts.json"))["t1"], "see [Image 1] here"); // i18n-ok: test
                assert!(!a.drafts.contains_key("t1"));
                a.input.update(cx, |i, cx| i.set("fresh".into(), cx)); // i18n-ok: test
                a.receive(Event::Using(None), cx);
                a.receive(picture("new"), cx);
                assert_eq!(a.input.read(cx).content.to_string(), "fresh"); // i18n-ok: test

                // Return through the cached screen, taken on the list before its own picture came. The untouched box restores this hub's draft.
                a.to_list("new", cx);
                hubpick::act(a, hubpick::Act::Use(hubs::LOCAL.into()), cx);
                a.screens.drafts.flush_and_wait();
                assert!(a.data.is_object() && a.data["thread"]["id"].is_null() && a.selected.is_empty(), "the refused thread came back with the cached list");
                assert!(a.input.read(cx).content.is_empty());
                a.receive(Event::Using(None), cx);
                a.receive(picture("t2"), cx);
                assert_eq!(a.input.read(cx).content.to_string(), "other draft"); // i18n-ok: test

                // Failover and return as the worker tells them: the other hub's address and token file, no picker action before.
                let (here, there) = (source.join("gpui-drafts.json"), crate::screens::place::beside_credential(&hubs::credential_saved(&key).unwrap(), "gpui-drafts.json"));
                let failover = |a: &mut crate::Backplane, cx: &mut gpui::Context<crate::Backplane>| a.receive(Event::Moved(Some(key.clone()), crate::pairing::ws_of(remote), hubs::credential_saved(&key).unwrap(), true), cx);
                let back = |a: &mut crate::Backplane, cx: &mut gpui::Context<crate::Backplane>| a.receive(Event::Moved(None, crate::pairing::ws_of("http://127.0.0.1:3891"), source.join("token"), false), cx);
                a.to_list("t2", cx);
                failover(a, cx);
                a.screens.drafts.flush_and_wait();
                assert!(a.input.read(cx).content.is_empty());
                a.receive(picture("blank"), cx);
                assert!(a.input.read(cx).content.is_empty());
                a.input.update(cx, |i, cx| i.set("away".into(), cx)); // i18n-ok: test
                a.to_list("blank", cx);
                back(a, cx);
                a.screens.drafts.flush_and_wait();
                assert!(a.input.read(cx).content.is_empty());
                assert_eq!((&load(&here)["t2"][..], &load(&there)["blank"][..]), ("other draft", "away")); // i18n-ok: test
                assert!(!load(&here).contains_key("blank") && !load(&there).contains_key("t2"));
                a.input.update(cx, |i, cx| i.set("back".into(), cx)); // i18n-ok: test
                a.receive(picture("t2"), cx);
                assert_eq!(a.input.read(cx).content.to_string(), "back"); // i18n-ok: test

                // The person edits the words on the list, then leaves it each way there is. Every way is tried before the test fails.
                let (marked, left, edited) = ("see [Image 1] here", "see here", "see here, and more"); // i18n-ok: test
                let refuse = |a: &mut crate::Backplane, id: &str, text: &str, cx: &mut gpui::Context<crate::Backplane>| {
                    let shown = serde_json::json!({"shown": {"thread": {"id": id, "entries": [], "attaching": [{"path": "/a.png", "image": true}]}}});
                    a.receive(Event::Picture(shown, Default::default()), cx);
                    a.input.update(cx, |i, cx| i.set(marked.into(), cx));
                    a.to_list(id, cx);
                    assert!(a.selected.is_empty());
                    assert_eq!(a.input.read(cx).content.to_string(), left);
                    a.input.update(cx, |i, cx| i.set(text.into(), cx));
                };
                let field = |a: &crate::Backplane, cx: &gpui::Context<crate::Backplane>| a.input.read(cx).content.to_string();
                let file = source.join("gpui-drafts.json");
                let kept = |a: &crate::Backplane, id: &str, text: &str| {
                    a.screens.drafts.flush_and_wait();
                    a.drafts.get(id).is_some_and(|d| d == text) && load(&file).get(id).is_some_and(|d| d == text)
                };
                // Over a hub change the edited words are the list's, on the hub they were typed on, and the refused thread has its original again.
                let list = |a: &mut crate::Backplane, cx: &mut gpui::Context<crate::Backplane>| a.receive(Event::Picture(serde_json::json!({"shown": {"projects": []}}), Default::default()), cx);
                let passed = |a: &crate::Backplane, id: &str, words: &str, on: &Path, other: &Path| {
                    a.screens.drafts.flush_and_wait();
                    let (on, other) = (load(on), load(other));
                    assert!(!other.contains_key(id) && !other.values().any(|t| t.contains(words)), "edited list text in the other hub's file");
                    on.get(LIST).is_some_and(|t| t == words) && on.get(id).is_some_and(|t| t == marked)
                };
                let returned = |a: &mut crate::Backplane, words: &str, on: &Path, cx: &mut gpui::Context<crate::Backplane>| {
                    list(a, cx); a.screens.drafts.flush_and_wait();
                    field(a, cx) == words && !a.drafts.contains_key(LIST) && !load(on).contains_key(LIST)
                };
                let (before_over, before_back, before_pick) = ("see here, before the failover", "see here, before the return", "see here, before the picker"); // i18n-ok: test
                let mut lost = Vec::new();

                refuse(a, "e-failover", before_over, cx);
                failover(a, cx);
                a.screens.drafts.flush_and_wait();
                // also once threads of the other hub are on show
                a.receive(picture("next"), cx); a.receive(picture("after"), cx);
                if !passed(a, "e-failover", before_over, &here, &there) { lost.push("failover"); } // i18n-ok: test
                refuse(a, "e-return", before_back, cx);
                back(a, cx);
                a.screens.drafts.flush_and_wait();
                if !passed(a, "e-return", before_back, &there, &here) { lost.push("return"); } // i18n-ok: test
                if !returned(a, before_over, &here, cx) { lost.push("failover, back in the box"); } // i18n-ok: test

                a.drafts.insert("own".into(), "own draft".into()); // i18n-ok: test
                for (id, to, own, way) in [("e-link", "own", "own draft", "link"), ("e-link-blank", "none", "", "link to a blank thread")] { // i18n-ok: test
                    refuse(a, id, edited, cx);
                    a.receive(picture(to), cx);
                    assert_eq!((a.selected.as_str(), field(a, cx).as_str()), (to, own));
                    if !kept(a, id, edited) { lost.push(way); }
                }
                for (id, to, own, way) in [("e-row", "own", "own draft", "sidebar"), ("e-row-blank", "none", "", "sidebar to a blank thread")] { // i18n-ok: test
                    refuse(a, id, edited, cx);
                    a.select_id(to.into(), cx);
                    assert_eq!((a.selected.as_str(), field(a, cx).as_str()), (to, own));
                    if !kept(a, id, edited) { lost.push(way); }
                }

                refuse(a, "e-picker", before_pick, cx);
                hubpick::act(a, hubpick::Act::Use(key.clone()), cx);
                a.screens.drafts.flush_and_wait();
                a.receive(Event::Using(None), cx);
                if !passed(a, "e-picker", before_pick, &here, &there) { lost.push("picker"); } // i18n-ok: test
                if !returned(a, before_back, &there, cx) { lost.push("return, back in the box"); } // i18n-ok: test
                hubpick::act(a, hubpick::Act::Use(hubs::LOCAL.into()), cx);
                a.screens.drafts.flush_and_wait();
                a.receive(Event::Using(None), cx);
                if !returned(a, before_pick, &here, cx) { lost.push("picker, back in the box"); } // i18n-ok: test

                refuse(a, "e-page", edited, cx);
                a.open_project("p1".into(), cx);
                assert!(field(a, cx).is_empty(), "the page's box is its own");
                if !kept(a, "e-page", edited) { lost.push("project page"); } // i18n-ok: test
                a.project_page = None;

                // Typed and still there: on disk, as in a thread, for a window that is closed now.
                refuse(a, "e-quit", edited, cx);
                a.draft_changed(edited);
                if !kept(a, "e-quit", edited) { lost.push("closing the window"); } // i18n-ok: test
                // Typed back to what was left, or emptied (as Send does): the saved original counts again, with its mark.
                a.draft_changed(left);
                assert!(kept(a, "e-quit", marked));
                a.draft_changed(edited);
                a.input.update(cx, |i, cx| i.set(String::new(), cx));
                a.select_id("own".into(), cx);
                assert!(kept(a, "e-quit", marked));
                assert_eq!(field(a, cx), "own draft"); // i18n-ok: test

                // Not touched: the original stays under its thread, by a link and by the sidebar.
                refuse(a, "u-link", left, cx);
                a.receive(picture("none"), cx);
                assert!(field(a, cx).is_empty() && kept(a, "u-link", marked));
                refuse(a, "u-row", left, cx);
                a.select_id("own".into(), cx);
                assert!(field(a, cx) == "own draft" && kept(a, "u-row", marked)); // i18n-ok: test

                // The refused thread left an empty box, and words of the list wait: they come into it, and are not the thread's.
                a.receive(picture("u-blank"), cx);
                a.input.update(cx, |i, cx| i.set(String::new(), cx));
                a.to_list("u-blank", cx);
                a.drafts.insert(LIST.into(), "of the list".into()); // i18n-ok: test
                list(a, cx);
                assert_eq!(field(a, cx), "of the list"); // i18n-ok: test
                a.receive(picture("none"), cx);
                if a.drafts.contains_key("u-blank") { lost.push("the list's words under the refused thread"); } // i18n-ok: test
                assert!(lost.is_empty(), "edited list text, wrong: {}", lost.join(", "));
                let made = |id: &str| Event::Data("composer-launch", serde_json::json!({"ok":true,"result":{"thread":id}}));
                for draft in ["sent", "edited"] {
                    a.select_id("source".into(), cx);
                    a.screens.projects.launching = Some(("source".into(), None, "sent".into()));
                    a.input.update(cx, |i,cx| i.set(draft.into(),cx));
                    a.select_id("other".into(), cx);
                    a.receive(made("new"),cx);
                    assert_eq!(a.selected, "other");
                    assert_eq!(a.drafts.get("source").map(String::as_str), (draft != "sent").then_some(draft));
                }
                a.screens.projects.launching = Some(("other".into(), None, "sent".into()));
                a.receive(made("link~new"),cx);
                assert!(a.screens.projects.made.is_some());
                a.open_project("p1".into(), cx);
                a.data["projects"] = serde_json::json!([{"threads":[{"id":"link~new"}]}]);
                a.adopt_new(cx);
                assert_eq!(a.project_page.as_deref(), Some("p1"));
                assert!(a.screens.projects.made.is_none());

                // A slash popup waiting for one more key must not keep eating Enter after reconnect.
                let old = || crate::screens::PopupFast { thread: String::new(), draft: "/s".into(), caret: 2,
                    seq: 5, position: serde_json::Value::Null, rows: vec![serde_json::json!({"word":"/spawn"})] };
                a.status = "Connected".into();
                a.screens.popup_seq = 6;
                a.screens.popup_fast = Some(old());
                assert!(a.popup_held("", "/stop", 5).is_some());
                a.receive(Event::Error("gone".into()), cx);
                a.receive(Event::Status("Connected".into()), cx);
                assert!(a.popup_held("", "/stop", 5).is_none());
                a.screens.popup_fast = Some(old());
                let (closed, receiver) = tokio::sync::mpsc::channel(1);
                drop(receiver);
                a.tx = closed;
                a.send_draft("/stop".into(), cx);
                assert!(a.popup_held("", "/stop", 5).is_none());
            }).unwrap();
            std::process::exit(0);
        });
    }
    #[test] fn drafts_round_trip_and_blank_ones_are_dropped() {
        let d = dir("rt"); let f = d.join("drafts.json");
        let mut m = HashMap::new(); m.insert("t1".to_string(), "line one\nline two 😀".to_string()); m.insert("t2".into(), "  \n".into()); m.insert("".into(), "x".into());
        save(&f, &m);
        let back = load(&f);
        assert_eq!(back.len(), 1); assert_eq!(back["t1"], "line one\nline two 😀");
        assert!(load(&d.join("none.json")).is_empty());
    }
    #[test] fn a_draft_survives_a_switch_away_and_back_after_a_hub_set_selection() {
        // the selection was set by the hub's picture, in its qualified form; the person types, switches to t2 and back
        let mut map = HashMap::new();
        let back_at_t2 = switch(&mut map, "127.0.0.1:3834|t1", "t2", "hello world"); assert_eq!(back_at_t2, "");
        let back_at_t1 = switch(&mut map, "t2", "127.0.0.1:3834|t1", ""); assert_eq!(back_at_t1, "hello world", "the draft written under the qualified form must come back");
        assert!(!map.contains_key("127.0.0.1:3834|t1"), "one form only"); assert_eq!(map["t1"], "hello world");
        // a cleared box forgets the draft
        let _ = switch(&mut map, "t1", "t2", "  "); assert!(!map.contains_key("t1"));
    }
    #[test] fn saved_drafts_under_qualified_keys_are_not_lost_on_load() {
        let mut m = HashMap::new();
        m.insert("h:1|t1".to_string(), "typed under the hub id".to_string()); m.insert("t2".into(), "plain".into());
        m.insert("t3".to_string(), "short".to_string()); m.insert("h:1|t3".to_string(), "the longer one is kept".to_string());
        let n = normalize(m);
        assert_eq!(n["t1"], "typed under the hub id"); assert_eq!(n["t2"], "plain"); assert_eq!(n["t3"], "the longer one is kept"); assert!(n.keys().all(|k| !k.contains('|')));
        let mut tie = HashMap::new(); tie.insert("h|x".to_string(), "aaaa".to_string()); tie.insert("x".to_string(), "bbbb".to_string()); assert_eq!(normalize(tie)["x"], "bbbb", "a tie goes to the plain key");
    }
    #[test] fn the_lists_words_are_kept_like_a_threads_and_never_dropped() {
        assert_eq!(raw_id(LIST), LIST);
        let d = dir("words"); let f = d.join("drafts.json"); let mut m = HashMap::from([("t1".to_string(), "a thread's".to_string())]);
        assert_eq!(list_words(&m, " \n"), None);
        for (words, all) in [("one", "one"), ("two", "two\n\none"), ("two", "two\n\ntwo\n\none")] { // i18n-ok: test
            let kept = list_words(&m, words).unwrap(); assert_eq!(kept, all); m.insert(LIST.into(), kept);
        }
        save(&f, &m); assert_eq!(load(&f), m);
        // a window that does not know the name loads it, types in a thread and writes both, without the mark
        let mut old = load(&f); old.insert("t1".into(), "more".into()); write(&f, &old); assert_eq!(load(&f), old); // i18n-ok: test
        // a text too long for the short file as well
        m.insert(LIST.into(), "g".repeat(MAX_ONE + 1)); save(&f, &m); assert_eq!(load(&f), m);
    }
    #[test] fn one_huge_draft_does_not_drop_the_others() {
        let mut m = HashMap::new(); m.insert("a".to_string(), "x".repeat(MAX_ONE + 1)); m.insert("b".into(), "ok".into()); m.insert("c".into(), "y".repeat(MAX_ONE));
        for i in 0..6 { m.insert(format!("d{i}"), "z".repeat(MAX_ONE)); }
        let k = kept(&m);
        assert!(k.iter().all(|(_, v)| v.len() <= MAX_ONE)); assert!(k.iter().any(|(k, _)| *k == "b"));
        assert!(k.iter().map(|(_, v)| v.len()).sum::<usize>() <= MAX_BYTES);
    }
    #[test] fn a_long_text_comes_back_after_a_restart_and_an_older_windows_file_stays_small() {
        let d = dir("long"); let f = d.join("k.gpui-drafts.json"); let text = "a pasted log\n".repeat(80_000);
        let mut m = HashMap::new(); m.insert("t1".to_string(), text.clone()); m.insert("t2".into(), "short".into());
        save(&f, &m); let back = load(&f);
        assert!(back["t1"] == text && back["t2"] == "short");
        assert!(std::fs::metadata(&f).unwrap().len() < 100, "what an older window reads");
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; assert_eq!(std::fs::metadata(long_path(&f)).unwrap().permissions().mode() & 0o777, 0o600); }
        // cut down to a line, then sent: nothing of the long text is left
        m.insert("t1".into(), "a line".into()); save(&f, &m); assert_eq!(load(&f)["t1"], "a line"); assert!(!long_path(&f).exists());
        m.remove("t1"); save(&f, &m); assert!(!load(&f).contains_key("t1"));
    }
    #[test] fn a_text_moving_between_the_files_is_never_in_none() {
        let d = dir("move"); let f = d.join("drafts.json"); let t = |s: &str| HashMap::from([("t1".to_string(), s.to_string())]);
        // a kill in the middle of a write leaves half a temp file beside the good ones
        save(&f, &t(&"g".repeat(MAX_ONE + 1))); std::fs::write(long_path(&f).with_extension("tmp"), "{\"t1\":\"gg").unwrap(); std::fs::write(f.with_extension("tmp"), "{").unwrap();
        assert_eq!(load(&f)["t1"], "g".repeat(MAX_ONE + 1));
        // as a kill between our two writes leaves them (the short file has the mark): the text in both, the short one is taken, nothing is joined
        save(&f, &t(&"x".repeat(MAX_ONE + 1))); assert_eq!(load(&f)["t1"].len(), MAX_ONE + 1);
        write(&f, &HashMap::from([("t1".to_string(), "cut".to_string()), (String::new(), MARK.to_string())])); assert_eq!(load(&f)["t1"], "cut");
        // the long text a kill left behind does not come back when the thread's text is sent
        save(&f, &HashMap::new()); assert!(load(&f).is_empty() && !long_path(&f).exists());
    }
    #[test] fn a_short_text_an_older_window_wrote_is_put_before_the_long_one() {
        let d = dir("older"); let f = d.join("drafts.json"); let long = "g".repeat(MAX_ONE + 1);
        let pair = |a: &str, b: &str| HashMap::from([("t1".to_string(), a.to_string()), ("t2".to_string(), b.to_string())]);
        save(&f, &pair(&long, "short")); assert_eq!(load(&f), pair(&long, "short"));
        // what an older window leaves: its own texts and no mark
        write(&f, &pair("typed later", "short 2")); let both = format!("typed later\n\n{long}");
        assert_eq!(load(&f), pair(&both, "short 2")); assert_eq!(load(&f), pair(&both, "short 2"), "reading changes nothing");
        // a kill after the long file was put in order and before the short one was: not joined twice
        write(&long_path(&f), &HashMap::from([("t1".to_string(), both.clone())])); assert_eq!(load(&f), pair(&both, "short 2"));
        save(&f, &pair(&both, "short 3")); assert_eq!(load(&f), pair(&both, "short 3"));
        // the same once more, and the older window's text for a thread with no long one is just that thread's
        write(&f, &pair("again", "short 4")); assert_eq!(load(&f), pair(&format!("again\n\n{both}"), "short 4"));
        // drafts from before this version, and one of them grows: a kill after the long file leaves the text from before, not both
        let g = d.join("old.json"); write(&g, &pair("before", "x")); save(&g, &pair("before", "y"));
        write(&long_path(&g), &HashMap::from([("t1".to_string(), long.clone())])); assert_eq!(load(&g), pair("before", "y"));
    }
    #[test] fn the_file_is_private_and_load_is_bounded() {
        let d = dir("perm"); let f = d.join("drafts.json");
        let mut m = HashMap::new(); m.insert("t".to_string(), "secret".to_string()); save(&f, &m);
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600); }
        std::fs::write(&f, vec![b' '; MAX_FILE as usize + 10]).unwrap(); assert!(load(&f).is_empty());
    }
    #[test] fn the_writer_debounces_and_flushes() {
        let d = dir("w"); let f = d.join("drafts.json");
        let w = Writer::start(f.clone());
        for i in 0..50 { w.set("t1", &format!("draft {i}")); }
        assert!(!f.exists(), "written before the debounce");
        w.flush_and_wait(); assert_eq!(load(&f)["t1"], "draft 49");
        w.set("t1", ""); w.flush_and_wait(); assert!(load(&f).is_empty());
        let _ = std::fs::remove_dir_all(d);
    }
    #[test] fn two_windows_keep_each_others_words() {
        let d = dir("two"); let f = d.join("drafts.json"); let long = "g".repeat(MAX_ONE + 1); save(&f, &HashMap::from([("t0".to_string(), "before".to_string())]));
        let (a, b) = (Writer::start(f.clone()), Writer::start(f.clone()));
        a.set("h:1|t1", "in the first"); a.set("t3", &long); a.flush_and_wait(); b.set("t2", "in the second"); b.flush_and_wait();
        assert_eq!(load(&f), HashMap::from([("t0", "before"), ("t1", "in the first"), ("t2", "in the second"), ("t3", long.as_str())].map(|(k, v)| (k.to_string(), v.to_string()))));
        // sent in one, it does not come back with the other's next word
        a.set("t1", ""); a.set("t3", ""); a.flush_and_wait(); b.set("t2", "more"); b.flush_and_wait();
        assert_eq!(load(&f), HashMap::from([("t0", "before"), ("t2", "more")].map(|(k, v)| (k.to_string(), v.to_string())))); assert!(!long_path(&f).exists());
    }
    #[test] fn two_windows_keep_each_others_list_words() {
        let d = dir("two-lists"); let f = d.join("drafts.json"); let (a, b) = (Writer::start(f.clone()), Writer::start(f.clone())); let list = || load(&f).remove(LIST);
        a.list_put("one"); a.flush_and_wait(); b.list_put("two"); b.flush_and_wait(); assert_eq!(list().as_deref(), Some("two\n\none"));
        b.list_put("two"); b.flush_and_wait(); assert_eq!(list().as_deref(), Some("two\n\none"), "a save done again adds nothing");
        a.list_put("three"); a.flush_and_wait(); b.list_taken("two"); b.flush_and_wait(); assert_eq!(list().as_deref(), Some("three\n\none"), "from the middle");
        b.list_taken("two"); b.flush_and_wait(); assert_eq!(list().as_deref(), Some("three\n\none"), "not there: nothing goes");
        a.list_taken("one"); a.flush_and_wait(); assert_eq!(list().as_deref(), Some("three")); a.list_taken("three"); a.flush_and_wait(); assert_eq!(list(), None);
    }
    #[test] fn what_cannot_be_taken_in_is_not_written_over() {
        let d = dir("kept"); let f = d.join("drafts.json"); let bad = "{\"t1\":\"half a th";
        std::fs::write(&f, bad).unwrap(); assert!(load(&f).is_empty());
        let w = Writer::start(f.clone()); w.set("t2", "new"); w.flush_and_wait();
        assert_eq!(load(&f)["t2"], "new"); assert_eq!(std::fs::read_to_string(crate::keepfile::kept_as(&f)).unwrap(), bad);
        // not readable (a folder is not, on any system): nothing is written; once it is, both are there, without another key
        let g = d.join("held.json"); std::fs::create_dir(&g).unwrap(); assert!(load(&g).is_empty());
        let w = Writer::start(g.clone()); w.set("t2", "new"); w.flush_and_wait(); assert!(g.is_dir());
        let good = d.join("good.json"); save(&good, &HashMap::from([("t1".to_string(), "there".to_string())])); std::fs::remove_dir(&g).unwrap(); std::fs::rename(&good, &g).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(30); while load(&g).len() < 2 && std::time::Instant::now() < until { std::thread::sleep(Duration::from_millis(50)); }
        assert_eq!((load(&g)["t1"].as_str(), load(&g)["t2"].as_str()), ("there", "new"));
    }
    #[test] fn retarget_flushes_old_hub_and_writes_new_hub_separately() {
        let d = dir("retarget");
        let fa = d.join("hub-a.gpui-drafts.json");
        let fb = d.join("hub-b.gpui-drafts.json");
        let w = Writer::start(fa.clone());
        w.set("tA", "draft on hub A");
        w.retarget(fb.clone());
        w.flush_and_wait();
        assert_eq!(load(&fa).get("tA").map(String::as_str), Some("draft on hub A"), "old hub flushed before retarget");
        w.set("tB", "draft on hub B");
        w.flush_and_wait();
        assert_eq!(load(&fa).get("tB"), None, "hub B draft never leaks into hub A file");
        assert_eq!(load(&fb).get("tB").map(String::as_str), Some("draft on hub B"));
        let _ = std::fs::remove_dir_all(d);
    }
    #[test] fn switching_between_bots_via_picture_isolates_and_preserves_drafts() {
        let mut map = HashMap::new();
        // Startup on Bub with no saved draft leaves box alone
        assert_eq!(on_picture(&mut map, "", "bot-bub", "", false), None);
        // Same-bot picture while typing leaves box alone
        assert_eq!(on_picture(&mut map, "bot-bub", "bot-bub", "draft for bub", false), None);
        // Bub -> Investor-Buddy: saves Bub's draft, gives Investor-Buddy a clean empty box
        assert_eq!(on_picture(&mut map, "bot-bub", "bot-investor", "draft for bub", false), Some(String::new()));
        assert_eq!(map.get("bot-bub").map(String::as_str), Some("draft for bub"));
        assert_eq!(map.get("bot-investor"), None);
        // Investor-Buddy -> Email-Whipper: saves Investor-Buddy's draft, gives Email-Whipper empty box
        assert_eq!(on_picture(&mut map, "bot-investor", "bot-email", "check Q4 deck", false), Some(String::new()));
        assert_eq!(map.get("bot-investor").map(String::as_str), Some("check Q4 deck"));
        // Email-Whipper (left empty) -> Bub: restores Bub's draft without leaking into Email-Whipper
        assert_eq!(on_picture(&mut map, "bot-email", "bot-bub", "   ", false), Some("draft for bub".to_string()));
        assert_eq!(map.get("bot-email"), None);
        // Bub -> Investor-Buddy (qualified hub id): restores Investor-Buddy's draft
        assert_eq!(on_picture(&mut map, "bot-bub", "127.0.0.1:3834|bot-investor", "draft for bub v2", false), Some("check Q4 deck".to_string()));
        assert_eq!(map.get("bot-bub").map(String::as_str), Some("draft for bub v2"));
        // Project page open: background picture never clobbers the project page's box or saves page text as bot draft
        assert_eq!(on_picture(&mut map, "bot-investor", "bot-email", "project page text", true), None);
        assert_eq!(map.get("bot-investor").map(String::as_str), Some("check Q4 deck"));
        // Startup with saved draft restores it only when box is empty
        assert_eq!(on_picture(&mut map, "", "bot-bub", "", false), Some("draft for bub v2".to_string()));
        assert_eq!(on_picture(&mut map, "", "bot-bub", "already typing", false), None);
    }
}
