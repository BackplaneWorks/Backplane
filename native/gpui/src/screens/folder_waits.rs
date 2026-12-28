//! "Waiting for the project's folder…": a press that waits because the project's drive is gone or asleep. Only the hub knows that (files/reach.rs
//! `telling`): it says so of a request by its number, and when the wait is over. A hub that says nothing: no line, as before.
use serde_json::Value;
use std::collections::BTreeMap;

/// The presses that wait, by the number of their request: the thread and the project each is about.
#[derive(Default)] pub struct Waits(BTreeMap<u64, (String, String)>);

/// The presses; what a page reads by itself (Diff, a board, the files) says in its own pane that it loads.
fn press(m: &str) -> bool { matches!(m, "git.act" | "git.hunk" | "git.revert" | "thread.restore" | "project.push" | "file.open" | "term.open" | "files.op") }

impl Waits {
    /// The hub's word about a request; whether the line may have changed.
    pub fn told(&mut self, x: &Value) -> bool {
        let Some(id) = x["id"].as_u64() else { return false };
        if x["on"] != true { return self.0.remove(&id).is_some() }
        if !press(x["m"].as_str().unwrap_or("")) { return false }
        let s = |k: &str| x[k].as_str().unwrap_or("").to_string();
        self.0.insert(id, (s("thread"), s("project"))).is_none()
    }
    /// The line to the hub dropped: no answer comes any more.
    pub fn lost(&mut self) { self.0.clear() }
    /// Whether a press about the thread or the project page on show waits.
    pub fn on(&self, thread: &str, project: &str) -> bool {
        self.0.values().any(|(t, p)| if t.is_empty() { !p.is_empty() && p == project } else { t == thread })
    }
}

#[cfg(test)] mod tests {
    use super::*; use serde_json::json;
    fn say(id: u64, m: &str, thread: Value, project: Value, on: bool) -> Value { json!({"t": "folder.waits", "id": id, "m": m, "thread": thread, "project": project, "on": on}) }
    #[test] fn a_press_says_that_it_waits_where_it_was_made_until_its_wait_is_over() {
        let mut w = Waits::default();
        assert!(w.told(&say(1, "git.hunk", json!("t1"), Value::Null, true))); assert!(w.on("t1", "") && !w.on("t2", "") && !w.on("", ""));
        assert!(w.told(&say(2, "project.push", Value::Null, json!("p1"), true))); assert!(w.on("", "p1") && !w.on("", "p2") && !w.on("t2", ""));
        // two presses of one thread: the line stays for the one that still waits
        assert!(w.told(&say(3, "git.act", json!("t1"), Value::Null, true))); assert!(w.told(&say(1, "git.hunk", json!("t1"), Value::Null, false))); assert!(w.on("t1", ""));
        assert!(w.told(&say(3, "git.act", json!("t1"), Value::Null, false))); assert!(!w.on("t1", ""));
        // the line to the hub drops
        /* i18n-ok: test */ w.lost(); assert!(!w.on("", "p1")); assert!(!w.told(&say(2, "project.push", Value::Null, json!("p1"), false)), "nothing left to take away");
    }
    #[test] fn a_page_that_loads_says_so_itself() {
        let mut w = Waits::default();
        for m in ["git.diff", "git.review", "boards.list", "files.dir", "project.home", ""] { assert!(!w.told(&say(4, m, json!("t1"), json!("p1"), true)), "{m}"); }
        assert!(!w.on("t1", "p1"));
    }
}
