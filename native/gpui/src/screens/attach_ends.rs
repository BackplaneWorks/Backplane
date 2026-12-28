//! The files that wait above the box, for the hub's sake: it keeps them per connection, and a new one starts without any. What the hub of the last
//! connection listed, and an upload's end (`attach-end`) it did not answer, are told to the next one before anything else goes out. The hub
//! lists a path once however often it is told, so telling it again is safe, also a hub that is older.
use serde_json::{json, Value};

/// More than a person attaches; past it the oldest are given up.
const MOST: usize = 256;
#[derive(Clone, Copy, PartialEq, Debug)]
enum At { /** in the queue of commands */ Queued, /** as this request */ Sent(u64), /** goes as soon as a view is open */ Due }
struct End { thread: String, path: String, value: String, at: At, refused: bool }
#[derive(Default)]
pub struct Ends(Vec<End>, /** went with a message, or were taken off: a late answer can still list one, and it is not told again for that. With how often the hub was told to take it off */ Vec<(String, u8)>);

/// The thread and the path of a successful upload's end.
pub fn named(value: &str) -> Option<(String, String)> {
    let v: Value = serde_json::from_str(value).ok()?;
    let part = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    Some((part("thread")?, part("attached")?))
}
/// A session's lists of waiting files: `@att:<thread>`, a path a line.
fn listed(session: &Value) -> impl Iterator<Item = (&str, &str)> {
    session["drafts"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.strip_prefix("@att:")?, v.as_str()?)))
        .flat_map(|(thread, paths)| paths.lines().map(str::trim).filter(|p| !p.is_empty()).map(move |p| (thread, p)))
}

impl Ends {
    fn at(&mut self, thread: &str, path: &str) -> Option<&mut End> { self.0.iter_mut().find(|e| e.thread == thread && e.path == path) }
    fn put(&mut self, value: &str, at: At) {
        let Some((thread, path)) = named(value) else { return };
        self.1.retain(|(p, _)| *p != path);
        if let Some(e) = self.at(&thread, &path) { e.at = at; return }
        if self.0.len() >= MOST { self.0.remove(0); }
        self.0.push(End { thread, path, value: value.into(), at, refused: false });
    }
    /// It waits for a view, in the queue when that had room.
    pub fn waits(&mut self, value: &str, queued: bool) { self.put(value, if queued { At::Queued } else { At::Due }); }
    pub fn sent(&mut self, value: &str, request: u64) { self.put(value, At::Sent(request)); }
    /// The files `paths` went with a message that is on the window's own list: from here on they wait nowhere.
    pub fn went(&mut self, paths: &[String]) {
        self.0.retain(|e| !paths.contains(&e.path));
        self.1.retain(|(p, _)| !paths.contains(p)); self.1.extend(paths.iter().map(|p| (p.clone(), 0)));
        let over = self.1.len().saturating_sub(MOST); self.1.drain(..over);
    }
    /// A list of waiting files (a path a line) without those that went.
    pub fn waiting(&self, list: &str) -> String { list.lines().filter(|p| !self.1.iter().any(|(w, _)| w == p.trim())).collect::<Vec<_>>().join("\n") }
    /// One that went and that the hub still lists for the open thread: it is to be told (`detach`, which takes it off the session's list too), three times at most.
    pub fn stale(&self, session: &Value) -> Option<String> {
        if self.1.is_empty() { return None }
        let key = format!("@att:{}", session["sel"].as_str().filter(|s| !s.is_empty())?);
        session["drafts"][key].as_str()?.lines().map(str::trim).find(|p| self.1.iter().any(|(w, n)| w == p && *n < 3)).map(str::to_string)
    }
    /// `detach` of `path` goes out; `was`: the session listed it.
    pub fn detached(&mut self, path: String, was: bool) {
        if let Some((_, n)) = self.1.iter_mut().find(|(w, _)| *w == path) { *n = n.saturating_add(1); } else if was { self.went(&[path]); }
    }
    /// One is on its way or about to be: a message sent now could go without its file.
    pub fn telling(&self) -> bool { self.0.iter().any(|e| e.at != At::Queued) }
    /// The next one to tell.
    pub fn due(&self) -> Option<String> { self.0.iter().find(|e| e.at == At::Due).map(|e| e.value.clone()) }
    /// The hub answered `request`. Some(None): it did not take an end, which is told once more. Some(path): nor then, it is given up.
    pub fn answered(&mut self, request: u64, ok: bool) -> Option<Option<String>> {
        let i = self.0.iter().position(|e| e.at == At::Sent(request))?;
        if !ok && !self.0[i].refused { self.0[i].refused = true; self.0[i].at = At::Due; return Some(None) }
        let e = self.0.remove(i);
        (!ok).then_some(Some(e.path))
    }
    /// The connection ended; `session`: as its hub last had it.
    pub fn lost(&mut self, session: &Value) {
        let old = std::mem::take(&mut self.0);
        let gone: Vec<String> = self.1.iter().map(|(p, _)| p.clone()).collect();
        for (thread, path) in listed(session).filter(|(_, p)| !gone.iter().any(|g| g == p)) { self.put(&json!({"attached": path, "thread": thread}).to_string(), At::Due); }
        for e in old { self.put(&e.value, At::Due); }
    }
    /// The ends themselves, for the view that comes back to this hub.
    pub fn told(&self) -> Vec<&str> { self.0.iter().map(|e| e.value.as_str()).collect() }
    /// All that waits above a box, by thread: what the session lists, then what the hub is still to be told; not what went.
    pub fn above(&self, session: &Value) -> Value {
        let mut all = serde_json::Map::new();
        for (thread, path) in listed(session).filter(|(_, p)| !self.1.iter().any(|(w, _)| w == p)).chain(self.0.iter().map(|e| (e.thread.as_str(), e.path.as_str()))) {
            let Some(paths) = all.entry(thread).or_insert_with(|| json!([])).as_array_mut() else { continue };
            if !paths.iter().any(|p| p == path) { paths.push(json!(path)); }
        }
        Value::Object(all)
    }
    /// What the hub has not confirmed on this connection.
    pub fn open(&self) -> Vec<&str> { self.0.iter().map(|e| e.path.as_str()).collect() }
}

/// An answer that is not drawn still says which files wait: one that went with a message is not told again.
pub fn take_lists(session: &mut Value, answer: &Value) {
    let Some(new) = answer["drafts"].as_object() else { return };
    let Some(drafts) = session["drafts"].as_object_mut() else { return };
    drafts.retain(|k, _| !k.starts_with("@att:"));
    drafts.extend(new.iter().filter(|(k, _)| k.starts_with("@att:")).map(|(k, v)| (k.clone(), v.clone())));
}

/// The message `text` is on the window's list of unsent ones, with its files: they wait above the box no longer, whatever the hub's answer still says.
pub fn went(session: &mut Value, text: &str) {
    for (_, v) in session.get_mut("drafts").and_then(Value::as_object_mut).into_iter().flatten().filter(|(k, _)| k.starts_with("@att:")) {
        /* i18n-ok: the line that names a file */ let left: Vec<&str> = v.as_str().unwrap_or("").lines().filter(|p| !text.contains(&format!("[attachment: {}]", p.trim()))).collect();
        let left = left.join("\n"); *v = json!(left);
    }
}

/// `detach`: a file of the open thread or of a room went with a message, or was taken off. A connection lost before the hub's answer does not put it
/// above the box again. True: it was there.
pub fn taken_off(session: &mut Value, path: &str) -> bool {
    let (open, mut was) = (format!("@att:{}", session["sel"].as_str().unwrap_or("")), false);
    for (_, v) in session.get_mut("drafts").and_then(Value::as_object_mut).into_iter().flatten().filter(|(k, _)| k.starts_with("@att:room:") || **k == open) {
        let old = v.as_str().unwrap_or("");
        let left = old.lines().filter(|p| p.trim() != path).collect::<Vec<_>>().join("\n");
        was |= old.lines().any(|p| p.trim() == path); *v = json!(left);
    }
    was
}

/// A new connection's first picture has no files above the box yet: those that are being told again (`open`) stay as they were drawn.
pub fn keep(prev: &Value, now: &mut Value, open: &[&str]) {
    if open.is_empty() || !prev["id"].is_string() || prev["id"] != now["id"] { return }
    let Some(new) = now["attaching"].as_array_mut() else { return };
    let mut all: Vec<Value> = prev["attaching"].as_array().into_iter().flatten()
        .filter(|a| a["path"].as_str().is_some_and(|p| open.contains(&p)) && !new.iter().any(|n| n["path"] == a["path"])).cloned().collect();
    all.append(new);
    *new = all;
}

#[cfg(test)]
mod tests {
    use super::*;
    fn end(p: &str) -> String { json!({"attached": p, "thread": "t1"}).to_string() }
    #[test] fn a_lost_connection_tells_the_next_one_what_was_listed_and_what_was_not_answered() {
        let mut e = Ends::default();
        e.sent(&end("/answered"), 1); assert!(e.answered(1, true).is_none());
        e.sent(&end("/unanswered"), 2); e.waits(&end("/queued"), true); assert!(e.due().is_none() && e.telling());
        e.lost(&json!({"drafts": {"@att:t1": "/answered\n", "@att:t2": "", "t1": "/no"}}));
        assert_eq!(e.open(), ["/answered", "/unanswered", "/queued"], "in the order they were attached");
        for (n, p) in ["/answered", "/unanswered", "/queued"].iter().enumerate() {
            let v = e.due().unwrap(); assert_eq!(named(&v), Some(("t1".into(), p.to_string())));
            e.sent(&v, 10 + n as u64); assert!(e.answered(10 + n as u64, true).is_none());
        }
        assert!(e.due().is_none() && e.open().is_empty());
        e.waits(&end("/queued"), true); assert!(!e.telling(), "its own turn in the queue is not held up");
    }
    #[test] fn what_waits_is_listed_once_by_thread() {
        let mut e = Ends::default(); assert_eq!(e.above(&json!({})), json!({}));
        e.waits(&end("/a"), true); e.sent(&end("/new"), 1);
        let s = json!({"drafts": {"@att:t1": "/b\n/a", "@att:t2": "", "@att:room:r1": "x.png", "t1": "words"}});
        assert_eq!(e.above(&s), json!({"t1": ["/b", "/a", "/new"], "room:r1": ["x.png"]}));
        e.went(&["/a".into(), "/b".into()]); assert_eq!(e.above(&s), json!({"t1": ["/new"], "room:r1": ["x.png"]}), "with a message, whatever the hub still lists");
    }
    #[test] fn a_refused_end_is_told_once_more_and_then_given_up() {
        let mut e = Ends::default();
        e.sent(&end("/a"), 1); assert_eq!(e.answered(1, false), Some(None)); assert!(e.telling());
        let v = e.due().unwrap(); e.sent(&v, 2); assert_eq!(e.answered(2, false), Some(Some("/a".into())));
        assert!(e.due().is_none() && e.open().is_empty()); assert_eq!(e.answered(3, false), None, "not an end's request");
        e.sent(r#"{"uiError":"upload.network","thread":"t1","upload":true}"#, 4); assert!(e.open().is_empty(), "a failed upload is not told again");
    }
    #[test] fn a_picture_that_left_a_rooms_box_is_not_told_again() {
        let mut s = json!({"drafts": {"@att:room:r1": "a.png\nb.png", "@att:t1": "a.png"}});
        assert!(taken_off(&mut s, "a.png")); assert_eq!(s["drafts"], json!({"@att:room:r1": "b.png", "@att:t1": "a.png"}));
        let mut e = Ends::default(); e.lost(&s); assert_eq!(e.open(), ["b.png", "a.png"]);
        assert!(!taken_off(&mut s, "a.png") && !taken_off(&mut json!({}), "a.png"));
    }
    #[test] fn a_message_that_took_its_files_leaves_none_to_tell() {
        let mut s = json!({"drafts": {"@att:t1": "/a", "@att:t2": "/b", "t1": "typed"}});
        take_lists(&mut s, &json!({"drafts": {"@att:t1": "", "@att:t2": "/b", "t1": "older"}}));
        assert_eq!(s, json!({"drafts": {"@att:t1": "", "@att:t2": "/b", "t1": "typed"}}));
        let mut e = Ends::default(); e.lost(&s); assert_eq!(e.open(), ["/b"]);
    }
    #[test] fn a_listed_message_takes_its_own_files_only() {
        let mut s = json!({"drafts": {"@att:t1": "/a.png\n/later.png", "@att:t2": "/b.png", "t1": "/a.png"}});
        went(&mut s, "look\n\n[attachment: /a.png]");
        assert_eq!(s, json!({"drafts": {"@att:t1": "/later.png", "@att:t2": "/b.png", "t1": "/a.png"}}));
    }
    #[test] fn a_file_that_went_is_not_told_again_whatever_a_late_answer_lists() {
        let went = |e: &mut Ends| e.went(&["/a".into(), "/b".into()]);
        let mut e = Ends::default(); e.sent(&end("/a"), 1); went(&mut e); assert!(!e.telling());
        let late = || json!({"sel": "t1", "drafts": {"@att:t1": "/a\n/later\n/b", "@att:t2": "/b"}});
        let mut s = late();
        for p in ["/a", "/b"] { assert_eq!(e.stale(&s).as_deref(), Some(p)); let was = taken_off(&mut s, p); assert!(was); e.detached(p.into(), was); }
        assert_eq!(e.stale(&s), None);
        assert_eq!(s, json!({"sel": "t1", "drafts": {"@att:t1": "/later", "@att:t2": "/b"}}), "the open thread's: the hub takes one off there only");
        e.lost(&late()); assert_eq!(e.open(), ["/later"]);
        for _ in 0..2 { e.detached("/a".into(), true); } assert_eq!(e.stale(&late()), Some("/b".into()), "a hub that never takes it off is not asked for ever");
        // Edit puts it above the box again
        let mut e = Ends::default(); went(&mut e); e.sent(&end("/a"), 2);
        assert_eq!(e.stale(&late()), Some("/b".into())); e.lost(&late()); assert_eq!(e.open(), ["/a", "/later"]);
        assert_eq!(Ends::default().stale(&json!({})), None);
    }
    #[test] fn files_above_the_box_do_not_blink_while_they_are_told_again() {
        let at = |p: &str| json!({"path": p}); let prev = json!({"id": "t1", "attaching": [at("/a"), at("/sent"), at("/b")]});
        let mut now = json!({"id": "t1", "attaching": [at("/b"), at("/new")]});
        keep(&prev, &mut now, &["/a", "/b"]); assert_eq!(now["attaching"], json!([at("/a"), at("/b"), at("/new")]));
        let mut other = json!({"id": "t2", "attaching": []}); keep(&prev, &mut other, &["/a"]); assert_eq!(other["attaching"], json!([]));
    }
}
