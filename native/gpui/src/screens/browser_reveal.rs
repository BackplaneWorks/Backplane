//! When a thread's Browser opens by itself, and which page it opens. Pure: the hub's tabs info (`browser.tabs.<owner>`) says when an agent last
//! showed the page (`shown`), so a window that comes to the thread later opens its Browser too; the push at the call itself (`view`) reaches only
//! the window that shows the thread then. A Browser the person left in a thread stays shut there until they open it again.
use serde_json::Value;
use std::collections::HashMap;

pub const MAX: usize = 256;

fn read(tabs: &str) -> Value { serde_json::from_str(tabs).unwrap_or(Value::Null) }
/// When an agent last showed the page (ms), 0 for never or a hub that does not say.
pub fn shown(tabs: &str) -> u64 { read(tabs)["shown"].as_u64().unwrap_or(0) }
fn url_of(v: &Value) -> Option<String> {
    let u = v["tabs"].as_array()?.iter().find(|t| t["active"] == true)?["url"].as_str()?;
    (u.starts_with("https://") || u.starts_with("http://")).then(|| u.to_string())
}
/// The web page the owner's browser has open, none for a blank one.
pub fn page(tabs: &str) -> Option<String> { url_of(&read(tabs)) }
/// Whether a waiting question's card offers the Browser: a page is open and the pane is not on it.
pub fn offered(tabs: &str, open: bool) -> bool { !open && page(tabs).is_some() }

/// What is kept for a thread: the last show its window answered, and whether the person left the Browser there.
pub type Seen = (u64, bool);
#[derive(Default)]
pub struct Reveal {
    seen: HashMap<String, Seen>,
    /// the thread on screen and whether its Browser was open in the last picture
    at: (String, bool),
    /// an agent moved the viewer to another page: the Browser going away is not the person's doing
    moved: bool,
    pub loaded: bool,
}
impl Reveal {
    pub fn load(&mut self, kept: HashMap<String, Seen>) { if !self.loaded { self.seen = kept; self.loaded = true; } }
    pub fn kept(&self) -> Option<HashMap<String, Seen>> { self.loaded.then(|| self.seen.clone()) }
    pub fn left(&self, owner: &str) -> bool { self.seen.get(owner).is_some_and(|s| s.1) }
    /// An agent showed another page of the thread on screen.
    pub fn agent_moved(&mut self) { self.moved = self.at.1; }
    /// The thread on screen with its tabs info, and whether its Browser is open: true when it is to open now (once for each show).
    pub fn step(&mut self, owner: &str, tabs: &str, open: bool) -> bool {
        if owner.is_empty() { return false }
        let was = self.at.0 == owner && self.at.1;
        self.at = (owner.to_string(), open);
        let moved = if was && !open { std::mem::take(&mut self.moved) } else { false };
        let n = shown(tabs);
        let (seen, mut left) = self.seen.get(owner).copied().unwrap_or((0, false));
        if open { left = false } else if was && !moved { left = true }
        let go = n > seen && !open && !left;
        let next = (n.max(seen), left);
        if next != (0, false) && next != (seen, self.left(owner)) {
            if self.seen.len() >= MAX && !self.seen.contains_key(owner) {
                if let Some(k) = self.seen.iter().min_by_key(|(_, s)| s.0).map(|(k, _)| k.clone()) { self.seen.remove(&k); }
            }
            self.seen.insert(owner.to_string(), next);
        }
        go
    }
}

/// The embedded browser and the hub's helper (viewers/cef_page.rs), from the tabs info. The page's first tab opens the page the agent has, and a
/// helper that started again with a page of its own is followed.
#[cfg_attr(not(feature = "cef"), allow(dead_code))]
#[derive(Default)]
pub struct Binding { bound: bool, page: Option<String> }
#[cfg_attr(not(feature = "cef"), allow(dead_code))]
impl Binding {
    /// Whether the helper has said that it drives this window's own page.
    pub fn bound(&self) -> bool { self.bound }
    /// What the first tab opens.
    pub fn first(&self, start: &str) -> String { self.page.clone().unwrap_or_else(|| start.to_string()) }
    /// The tabs info came. The address of the agent's page when the helper, which drove this window's page, now has another: to open here.
    pub fn heard(&mut self, tabs: &str) -> Option<String> {
        let v = read(tabs);
        self.page = url_of(&v);
        if v["parked"] == true { return None }
        if v["external"] == true { self.bound = true; return None }
        // (a helper from before `external` says nothing; a blank page is about to go somewhere)
        if v["external"] != false || !self.bound || self.page.is_none() { return None }
        self.bound = false;
        self.page.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const JLC: &str = "https://fab.example/sign-in";
    fn tabs(shown: u64, url: &str) -> String { json!({"event": "tabs", "page": "t1", "shown": shown, "external": false, "tabs": [{"url": url, "active": true}]}).to_string() }

    #[test] fn a_page_shown_while_another_thread_was_on_screen_opens_when_the_person_comes() {
        let mut r = Reveal::default();
        assert!(!r.step("t2", "", false));
        assert!(r.step("t1", &tabs(5, JLC), false), "the thread is opened: its Browser opens");
        assert!(!r.step("t1", &tabs(5, JLC), false), "asked for once, whatever the hub answered");
        assert!(!r.step("t1", &tabs(5, JLC), true));
        assert!(!r.step("t1", &tabs(9, JLC), true), "open already");
        assert!(!r.step("t2", "", false)); assert!(!r.step("t1", &tabs(9, JLC), true));
    }
    #[test] fn a_browser_the_person_left_stays_shut_until_they_open_it_again() {
        let mut r = Reveal::default();
        assert!(!r.step("t1", &tabs(5, JLC), true));
        assert!(!r.step("t1", &tabs(5, JLC), false), "closed by the person"); assert!(r.left("t1"));
        assert!(!r.step("t1", &tabs(8, JLC), false), "another show does not bring it back");
        assert!(r.step("t2", &tabs(8, JLC), false), "only in that thread");
        assert!(!r.step("t1", &tabs(8, JLC), true), "opened again"); assert!(!r.left("t1"));
        // the thread left with its Browser open: nothing was dismissed
        assert!(!r.step("t2", "", false)); assert!(!r.step("t1", &tabs(8, JLC), false)); assert!(r.step("t1", &tabs(9, JLC), false));
    }
    #[test] fn an_agent_moving_the_viewer_is_not_the_person_leaving() {
        let mut r = Reveal::default();
        r.step("t1", &tabs(5, JLC), true); r.agent_moved(); r.step("t1", &tabs(5, JLC), false);
        assert!(!r.left("t1")); assert!(r.step("t1", &tabs(6, JLC), false));
        let mut r = Reveal::default();
        r.step("t1", &tabs(5, JLC), false); r.agent_moved(); // no Browser was open: nothing to remember
        r.step("t1", &tabs(5, JLC), true); r.step("t1", &tabs(5, JLC), false); assert!(r.left("t1"));
    }
    #[test] fn what_was_seen_outlives_the_window_and_is_bounded() {
        let mut r = Reveal::default();
        assert!(r.kept().is_none(), "nothing is written over the file before it was read");
        r.load(HashMap::from([("t1".to_string(), (5, true)), ("t3".to_string(), (5, false))]));
        assert!(!r.step("t1", &tabs(6, JLC), false)); assert!(!r.step("t3", &tabs(5, JLC), false)); assert!(r.step("t3", &tabs(6, JLC), false));
        for i in 0..MAX as u64 + 9 { r.step(&format!("x{i}"), &tabs(100 + i, JLC), false); }
        assert_eq!(r.kept().unwrap().len(), MAX);
    }
    #[test] fn a_question_offers_the_browser_while_a_page_waits_behind_it() {
        assert!(offered(&tabs(1, JLC), false)); assert!(!offered(&tabs(1, JLC), true));
        assert!(!offered("", false)); assert!(!offered(&tabs(1, "about:blank"), false));
    }
    #[test] fn the_first_tab_is_the_agents_page_and_never_the_start_page_over_it() {
        let start = "https://www.google.com";
        let mut b = Binding::default(); assert_eq!(b.first(start), start);
        assert_eq!(b.heard(&tabs(5, JLC)), None); assert_eq!(b.first(start), JLC); assert!(!b.bound());
        let mut b = Binding::default(); b.heard(&tabs(5, "about:blank")); assert_eq!(b.first(start), start);
        // a page whose helper went away
        let mut v: Value = serde_json::from_str(&tabs(5, JLC)).unwrap(); v["parked"] = json!(true); v["external"] = json!(true);
        let mut b = Binding::default(); b.heard(&v.to_string()); assert_eq!(b.first(start), JLC); assert!(!b.bound());
    }
    #[test] fn a_helper_that_started_again_with_its_own_page_is_followed_once() {
        let mine = json!({"external": true, "tabs": [{"url": "https://a.example/", "active": true}]}).to_string();
        let mut b = Binding::default();
        assert_eq!(b.heard(&tabs(5, JLC)), None, "not attached yet: the first tab opens it");
        assert_eq!(b.heard(&mine), None); assert!(b.bound());
        assert_eq!(b.heard(""), None); assert_eq!(b.heard(&tabs(6, "about:blank")), None); assert!(b.bound());
        assert_eq!(b.heard(&tabs(6, JLC)).as_deref(), Some(JLC)); assert_eq!(b.heard(&tabs(6, JLC)), None);
        let old = json!({"tabs": [{"url": JLC, "active": true}]}).to_string();
        b.heard(&mine); assert_eq!(b.heard(&old), None, "a helper that does not say whose the page is");
    }
}
