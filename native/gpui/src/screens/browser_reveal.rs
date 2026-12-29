//! When a thread's Browser opens by itself, and which page it opens. Pure: the hub's tabs info (`browser.tabs.<owner>`) says when an agent last
//! showed the page (`shown`), so a window that comes to the thread later opens its Browser too; the push at the call itself (`view`) reaches only
//! the window that shows the thread then. A Browser the person left in a thread stays shut there until they open it again.
use serde_json::Value;
use std::{collections::HashMap, time::{Duration, Instant}};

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
/// When opening a new pane, drive the existing target through the hub. Even an
/// external page belongs to another window if this one has no Browser to reuse.
pub fn live(tabs: &str) -> bool {
    let v = read(tabs);
    v["parked"] != true && url_of(&v).is_some()
}
/// Whether a waiting question's card offers the Browser: a page is open and the pane is not on it.
pub fn offered(tabs: &str, open: bool) -> bool { !open && page(tabs).is_some() }

/// What is kept for a thread: the last show its window answered, and whether the person left the Browser there.
pub type Seen = (u64, bool);
#[derive(Default)]
pub struct Reveal {
    seen: HashMap<String, Seen>,
    /// the thread on screen and whether its Browser was open in the last picture
    at: (String, bool),
    /// an agent moved the viewer to another page just now: the Browser going away is not the person's doing
    moved: Option<Instant>,
    /// the Browser was asked for and is not in the picture yet
    asked: Option<(String, Instant)>,
    pub loaded: bool,
}
/// How long the hub's picture may take to show what was asked for.
const PICTURE: Duration = Duration::from_secs(4);
impl Reveal {
    /// The Browser is to be opened for `owner`: whether to send it. Asked for already it is not asked again, as the hub's `view` on the page that a
    /// tiled viewer has in focus closes it: the push and the tabs info of one show come together.
    pub fn ask(&mut self, owner: &str) -> bool {
        if self.asked.as_ref().is_some_and(|(o, at)| o == owner && at.elapsed() < PICTURE) { return false }
        self.asked = Some((owner.to_string(), Instant::now()));
        true
    }
    pub fn load(&mut self, kept: HashMap<String, Seen>) { if !self.loaded { self.seen = kept; self.loaded = true; } }
    pub fn kept(&self) -> Option<HashMap<String, Seen>> { self.loaded.then(|| self.seen.clone()) }
    pub fn left(&self, owner: &str) -> bool { self.seen.get(owner).is_some_and(|s| s.1) }
    /// An agent showed another page of the thread on screen.
    pub fn agent_moved(&mut self) { self.moved = self.at.1.then(Instant::now); }
    /// The thread on screen with its tabs info, and whether its Browser is open: true when it is to open now (once for each show).
    pub fn step(&mut self, owner: &str, tabs: &str, open: bool) -> bool {
        if owner.is_empty() { return false }
        let was = self.at.0 == owner && self.at.1;
        if self.at.0 != owner { self.moved = None; }
        self.at = (owner.to_string(), open);
        if open && self.asked.as_ref().is_some_and(|a| a.0 == owner) { self.asked = None; }
        let moved = was && !open && self.moved.take().is_some_and(|at| at.elapsed() < PICTURE);
        let n = shown(tabs);
        let (seen, mut left) = self.seen.get(owner).copied().unwrap_or((0, false));
        if open { left = false } else if was && !moved { left = true }
        let go = n > seen && !open && !left;
        let next = (n.max(seen), left);
        if next == (0, false) { self.seen.remove(owner); }
        else if next != (seen, self.left(owner)) {
            if self.seen.len() >= MAX && !self.seen.contains_key(owner) {
                if let Some(k) = self.seen.iter().min_by_key(|(_, s)| s.0).map(|(k, _)| k.clone()) { self.seen.remove(&k); }
            }
            self.seen.insert(owner.to_string(), next);
        }
        go
    }
}

/// A parked page can be reopened by URL. For a live page the window uses the
/// helper's frames. An embedded browser follows a restarted helper.
#[cfg_attr(not(feature = "cef"), allow(dead_code))]
#[derive(Default)]
pub struct Binding { bound: bool, parked: Option<String> }
/// What the tabs info asks of this window's page.
#[cfg_attr(not(feature = "cef"), allow(dead_code))]
#[derive(Debug, PartialEq)]
pub enum Heard {
    Nothing,
    /// the helper that drove this window's page now has another page, at this address: to go on here
    Open(String),
    /// that helper has a blank page of its own: this window's page is to be attached again
    Again,
}
#[cfg_attr(not(feature = "cef"), allow(dead_code))]
impl Binding {
    /// Whether the helper has said that it drives this window's own page.
    pub fn bound(&self) -> bool { self.bound }
    /// Missing tabs info is not proof of an empty browser. Start neutral until
    /// the helper chooses between a live target, the last URL and the start page.
    pub fn first(&self) -> String { self.parked.clone().unwrap_or_else(|| "about:blank".into()) }
    pub fn heard(&mut self, tabs: &str) -> Heard {
        let v = read(tabs);
        self.parked = None;
        if v["parked"] == true { self.parked = url_of(&v); return Heard::Nothing }
        if v["external"] == true { self.bound = true; return Heard::Nothing }
        // (a helper from before `external` says nothing; with no tab at all there is no page of the helper's to take over)
        if v["external"] != false || !self.bound || v["tabs"].as_array().is_none_or(Vec::is_empty) { return Heard::Nothing }
        self.bound = false;
        url_of(&v).map_or(Heard::Again, Heard::Open)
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
    #[test] fn one_show_heard_twice_asks_for_the_browser_once() {
        let mut r = Reveal::default();
        assert!(r.ask("t1")); assert!(r.step("t1", &tabs(5, JLC), false)); assert!(!r.ask("t1"), "the push came first, its tabs info after it");
        assert!(r.ask("t2"), "another thread's is its own"); r.step("t2", "", true); assert!(r.ask("t2"), "shown since, and shut again");
    }
    #[test] fn a_move_that_did_not_happen_excuses_no_later_leaving() {
        let mut r = Reveal::default();
        r.step("t1", &tabs(5, JLC), true); r.agent_moved(); // the show was refused, or went to another tile
        r.step("t2", "", false); r.step("t1", &tabs(5, JLC), true); r.step("t1", &tabs(5, JLC), false); assert!(r.left("t1"));
        // left before any show, then opened again: nothing is kept of it
        let mut r = Reveal::default(); r.load(HashMap::new());
        r.step("t1", "", true); r.step("t1", "", false); assert!(r.left("t1")); r.step("t1", "", true); assert!(!r.left("t1")); assert!(r.kept().unwrap().is_empty());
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
    #[test] fn a_new_pane_reuses_a_live_target_and_only_reloads_a_parked_address() {
        assert!(!live("")); assert!(!live(&tabs(5, "about:blank")));
        assert!(live(&tabs(5, JLC)));
        let neutral = "about:blank";
        let mut b = Binding::default(); assert_eq!(b.first(), neutral);
        assert_eq!(b.heard(&tabs(5, JLC)), Heard::Nothing); assert_eq!(b.first(), neutral); assert!(!b.bound());
        let mut b = Binding::default(); b.heard(&tabs(5, "about:blank")); assert_eq!(b.first(), neutral);
        // a page whose helper went away
        let mut v: Value = serde_json::from_str(&tabs(5, JLC)).unwrap(); v["external"] = json!(true);
        assert!(live(&v.to_string()));
        v["parked"] = json!(true);
        assert!(!live(&v.to_string()));
        let mut b = Binding::default(); b.heard(&v.to_string()); assert_eq!(b.first(), JLC); assert!(!b.bound());
    }
    #[test] fn a_helper_that_started_again_with_its_own_page_is_followed_once() {
        let mine = json!({"external": true, "tabs": [{"url": "https://a.example/", "active": true}]}).to_string();
        let mut b = Binding::default();
        assert_eq!(b.heard(&tabs(5, JLC)), Heard::Nothing, "not attached yet: the first attach checks for a live target");
        assert_eq!(b.heard(&mine), Heard::Nothing); assert!(b.bound());
        assert_eq!(b.heard(""), Heard::Nothing); assert!(b.bound());
        assert_eq!(b.heard(&json!({"external": false, "tabs": []}).to_string()), Heard::Nothing); assert!(b.bound());
        assert_eq!(b.heard(&tabs(6, JLC)), Heard::Open(JLC.into())); assert_eq!(b.heard(&tabs(6, JLC)), Heard::Nothing);
        b.heard(&mine); assert_eq!(b.heard(&tabs(6, "about:blank")), Heard::Again, "the page here is still the thread's"); assert_eq!(b.heard(&tabs(6, "about:blank")), Heard::Nothing);
        let old = json!({"tabs": [{"url": JLC, "active": true}]}).to_string();
        b.heard(&mine); assert_eq!(b.heard(&old), Heard::Nothing, "a helper that does not say whose the page is");
    }
}
