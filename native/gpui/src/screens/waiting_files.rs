//! The files that wait above a box survive a restart: one small file (0600) beside the drafts, `{"<thread>": ["<path on the hub>", ...]}`, a room as
//! `room:<id>`. The hub keeps this list per connection only, and the words with their "[Image 1]" are kept in the drafts, so a restart left the
//! words without their picture. Written at each change (not at each key), on a thread of its own; no file while nothing waits.
//!
//! Two windows can be open on one home (a start by hand), so the list belongs to one of them: the one that holds `gpui-files.lock`, until it ends.
//! Another neither draws what waits in the first nor writes over its list; what waits in that one is kept once the first has closed.
use serde_json::{Map, Value};
use std::{fs::File, path::{Path, PathBuf}, sync::{mpsc, Mutex, OnceLock}, time::Duration};

pub const NAME: &str = "gpui-files.json";
const MAX_FILE: u64 = 1 << 20;

/// Anything unreadable is no list at all (and kept: keepfile.rs).
pub fn read(path: &Path) -> Vec<(String, Vec<String>)> {
    let all: Map<String, Value> = crate::keepfile::read(path, MAX_FILE);
    all.into_iter().filter(|(thread, _)| !thread.is_empty()).map(|(thread, paths)| {
        let paths = paths.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::trim).filter(|p| !p.is_empty() && !p.contains('\n')).map(str::to_string).collect();
        (thread, paths)
    }).filter(|(_, paths): &(String, Vec<String>)| !paths.is_empty()).collect()
}

/// `read`, without what is in a message on the window's own list (unsent.rs, beside it): the window can close between the press and the next list here.
pub fn above(path: &Path) -> Vec<(String, Vec<String>)> {
    use super::unsent::{split, Unsent, FILES};
    let mut all = read(path);
    if all.is_empty() { return all }
    let of = path.file_name().and_then(|f| f.to_str()).and_then(|f| f.strip_suffix(NAME)).unwrap_or("");
    let went: Vec<String> = FILES.iter().flat_map(|n| Unsent::open(path.with_file_name(format!("{of}{n}"))).items)
        .flat_map(|i| split(&i.text).1.into_iter().map(str::to_string).chain(i.attachments.iter().cloned()).collect::<Vec<_>>()).collect();
    for (_, paths) in &mut all { paths.retain(|p| !went.contains(p)); }
    all.retain(|(_, paths)| !paths.is_empty()); all
}

/// Through a temp file, so a crash never leaves half a list.
fn save(path: &Path, files: &Value) {
    if !crate::keepfile::may_write(path) { return }
    if files.as_object().is_none_or(Map::is_empty) { let _ = std::fs::remove_file(path); return }
    let text = files.to_string();
    if text.len() as u64 > MAX_FILE { return }
    let tmp = path.with_extension("tmp");
    let ok = {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new(); o.write(true).create(true).truncate(true);
        #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; o.mode(0o600); }
        o.open(&tmp).and_then(|mut f| { f.write_all(text.as_bytes())?; f.sync_all() }).is_ok() && crate::plat::make_private(&tmp).is_ok()
    };
    if ok { let _ = std::fs::rename(tmp, path); }
}

enum Msg { Save(PathBuf, Value), Flush(mpsc::Sender<()>) }
static WRITER: OnceLock<Mutex<mpsc::Sender<Msg>>> = OnceLock::new();
fn send(m: Msg) -> bool {
    let tx = WRITER.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || for m in rx { match m { Msg::Save(path, files) => save(&path, &files), Msg::Flush(ack) => { let _ = ack.send(()); } } });
        Mutex::new(tx)
    });
    tx.lock().is_ok_and(|tx| tx.send(m).is_ok())
}
/// The lists this window has, with their locks, and those it had when it was about to end. The system gives a lock back when the process ends, however it does.
struct Lists { held: Vec<(PathBuf, File)>, closed: Vec<PathBuf> }
static LISTS: Mutex<Lists> = Mutex::new(Lists { held: Vec::new(), closed: Vec::new() });
fn lists() -> std::sync::MutexGuard<'static, Lists> { LISTS.lock().unwrap_or_else(|e| e.into_inner()) }
/// Whether this window has the list now.
pub fn ours(path: &Path) -> bool { lists().held.iter().any(|(p, _)| p == path) }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Whose { /** this window's already */ Ours, /** free until now, and this window's from here on */ Taken, /** another window's */ Theirs }
pub fn take(path: &Path) -> Whose {
    let mut all = lists();
    if all.held.iter().any(|(p, _)| p == path) { return Whose::Ours }
    if all.closed.iter().any(|p| p == path) { return Whose::Theirs } // this window is ending: the next one's
    let mut o = std::fs::OpenOptions::new(); o.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; o.mode(0o600); }
    match o.open(path.with_extension("lock")) { Ok(f) if f.try_lock().is_ok() => { all.held.push((path.to_path_buf(), f)); Whose::Taken } _ => Whose::Theirs }
}
/// Kept from now on, in the order of the calls, by the window that has the list. `rest`: what another window left there, which stays in it.
pub fn keep(path: &Path, files: &Value, rest: &[(String, Vec<String>)]) {
    let has = lists(); // (until it is handed over: a close in between waits for it)
    if !has.held.iter().any(|(p, _)| p == path) { return }
    let mut all = files.as_object().cloned().unwrap_or_default();
    for (thread, paths) in rest {
        let Some(have) = all.entry(thread.as_str()).or_insert_with(|| Value::Array(vec![])).as_array_mut() else { continue };
        for p in paths { if !have.iter().any(|h| h == p) { have.push(p.as_str().into()); } }
    }
    send(Msg::Save(path.to_path_buf(), Value::Object(all)));
}
/// This window ends: the lists are on the disk, and the next one may have them.
pub fn close() { close_those(|_| true) }
/// Said, not only dropped: a program that is being started has a copy of the open file until it runs, and the lock would stay as long as that.
fn give_back(f: File) { let _ = f.unlock(); }
fn close_those(which: impl Fn(&Path) -> bool) {
    let mut all = lists(); flush();
    let (gone, held) = std::mem::take(&mut all.held).into_iter().partition(|(p, _)| which(p)); all.held = held;
    all.closed.extend(gone.into_iter().map(|(p, f): (PathBuf, File)| { give_back(f); p }));
}
/// It did not end after all (no restart: another window is open, the program could not be started). It has its lists again, but for one another window took.
pub fn stay() { stay_those(|_| true) }
fn stay_those(which: impl Fn(&Path) -> bool) {
    let back: Vec<PathBuf>; { let mut all = lists(); let (b, closed) = std::mem::take(&mut all.closed).into_iter().partition(|p| which(p)); back = b; all.closed = closed; }
    for p in back { take(&p); }
}
/// Waits (up to a second) until all of it is on the disk. The tests of a run share one writer, on a busy disk.
fn flush() {
    let most = Duration::from_secs(if cfg!(test) { 30 } else { 1 });
    let (ack, done) = mpsc::channel(); if WRITER.get().is_some() && send(Msg::Flush(ack)) { let _ = done.recv_timeout(most); }
}

/// What `close` does, for one list: the tests of a run share the process.
#[cfg(test)] pub fn release(path: &Path) { flush(); let mut all = lists(); if let Some(i) = all.held.iter().position(|(p, _)| p == path) { give_back(all.held.remove(i).1); } all.closed.retain(|p| p != path); }
/// `close` and `stay` for one list.
#[cfg(test)] pub fn close_one(path: &Path) { close_those(|p| p == path) }
#[cfg(test)] pub fn stay_one(path: &Path) { stay_those(|p| p == path) }

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test] fn the_list_is_there_again_and_no_file_is_left_when_nothing_waits() {
        let d = crate::tmp::dir("waiting-files"); let f = d.join(NAME);
        assert!(read(&f).is_empty()); assert_eq!((take(&f), take(&f)), (Whose::Taken, Whose::Ours));
        keep(&f, &json!({"t1": ["/a/1-one two.png", "/a/2-b.pdf"], "room:r1": ["abc.png"]}), &[]); flush();
        let mut all = read(&f); all.sort();
        assert_eq!(all, [("room:r1".to_string(), vec!["abc.png".to_string()]), ("t1".to_string(), vec!["/a/1-one two.png".to_string(), "/a/2-b.pdf".to_string()])]);
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600); }
        keep(&f, &json!({}), &[]); flush(); assert!(!f.exists()); release(&f);
    }
    #[test] fn a_damaged_list_is_kept_beside_the_new_one() {
        let d = crate::tmp::dir("waiting-kept"); let f = d.join(NAME); let bad = "{\"t1\":[\"/a/1";
        for files in [json!({"t2": ["/a/2.png"]}), json!({})] {
            std::fs::write(&f, bad).unwrap(); assert!(read(&f).is_empty()); save(&f, &files);
            assert_eq!(f.exists(), files != json!({})); assert_eq!(std::fs::read_to_string(crate::keepfile::kept_as(&f)).unwrap(), bad);
        }
    }
    /// Another window is another process: here a lock of its own on the same file, which the system holds apart in the same way.
    #[test] fn the_list_is_one_windows_only() {
        let d = crate::tmp::dir("waiting-two"); let f = d.join(NAME);
        let other = File::create(f.with_extension("lock")).unwrap(); other.try_lock().unwrap();
        std::fs::write(&f, r#"{"t1": ["/theirs.png"]}"#).unwrap();
        assert_eq!(take(&f), Whose::Theirs); keep(&f, &json!({}), &[]); flush();
        assert_eq!(read(&f), [("t1".to_string(), vec!["/theirs.png".to_string()])], "not written over");
        give_back(other);
        assert_eq!(take(&f), Whose::Taken, "it closed"); let rest = read(&f);
        keep(&f, &json!({"t1": ["/ours.png"], "t2": ["/b.png"]}), &rest); flush();
        let mut all = read(&f); all.sort();
        assert_eq!(all, [("t1".to_string(), vec!["/ours.png".to_string(), "/theirs.png".to_string()]), ("t2".to_string(), vec!["/b.png".to_string()])]);
        release(&f); keep(&f, &json!({}), &[]); flush(); assert!(f.exists(), "a window that closed writes no more");
    }
    /// Enter without a line, then the window closes: the picture is in the message that waits, and not above the box as well.
    #[test] fn what_is_in_a_message_that_waits_is_not_above_the_box_too() {
        use crate::screens::unsent::{Unsent, FILES};
        let d = crate::tmp::dir("waiting-sent");
        for of in ["", "a_1."] {
            let f = d.join(format!("{of}{NAME}")); std::fs::write(&f, r#"{"room:r1":["abc.png"],"t1":["/a/1-red.png","/a/2-b.pdf"],"t2":["/a/3-c.png"]}"#).unwrap();
            assert_eq!(above(&f).len(), 3);
            Unsent::open(d.join(format!("{of}{}", FILES[0]))).push("t1", "look\n\n[attachment: /a/1-red.png]", 1);
            Unsent::open(d.join(format!("{of}{}", FILES[1]))).push_room("r1", "", vec!["abc.png".into()], 2);
            let mut all = above(&f); all.sort();
            assert_eq!(all, [("t1".to_string(), vec!["/a/2-b.pdf".to_string()]), ("t2".to_string(), vec!["/a/3-c.png".to_string()])]);
        }
    }
    /// A program started at the moment the window closes has a copy of the open file until it runs (`try_clone` is one): the next window gets the list all the same.
    #[test] fn a_list_given_back_is_free_at_once() {
        let d = crate::tmp::dir("waiting-copy"); let f = d.join(NAME); let next = || File::create(f.with_extension("lock")).unwrap().try_lock().is_ok();
        assert_eq!(take(&f), Whose::Taken); assert!(!next());
        let copy = lists().held.iter().find(|(p, _)| *p == f).unwrap().1.try_clone().unwrap();
        close_one(&f); assert!(next()); drop(copy); release(&f);
    }
    #[test] fn a_broken_list_is_none() {
        let d = crate::tmp::dir("waiting-broken"); let f = d.join(NAME);
        for text in ["", "{\"t1\": [\"/a", "[1]", "{\"t1\": \"/a\", \"\": [\"/b\"], \"t2\": [1, \"\", \"x\\ny\"]}"] { std::fs::write(&f, text).unwrap(); assert!(read(&f).is_empty(), "{text}"); }
        std::fs::write(&f, vec![b' '; MAX_FILE as usize + 1]).unwrap(); assert!(read(&f).is_empty());
    }
}
