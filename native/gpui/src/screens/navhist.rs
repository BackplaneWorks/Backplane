//! Back and Forward: the places the person was at in this window, as a browser keeps its pages. A mouse's two thumb buttons (gpui's
//! `MouseButton::Navigate`) and the Go back / Go forward keys step through it; Settings, Mouse and trackpad says what the buttons do (`mouse.nav`,
//! host/src/mouse.rs `Nav`). Over a web page the buttons are the page's own (viewers/browser.rs, viewers/cef_page.rs) and never reach here.
//!
//! The history is pure: `place` names what the screen shows, `History::see` is told it every frame (so every way of getting somewhere counts: a
//! sidebar row, the palette, a link, a key, a thread the hub opened), and `History::step` says where a press goes. Kept while the app runs, not stored.
use crate::{mouse::Nav, string, Backplane};
use gpui::{Context, NavigationDirection};
use serde_json::Value;

/// A place the main area shows. Ids as the client holds them: a thread's and a project's raw, a bot's and a room's as the hub's data names it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Place { Thread(String), Page(String), Bot(String), Room(String) }

/// How many places Back remembers; the oldest go first.
pub const CAP: usize = 50;

/// What the screen shows: a project's page over everything, else the open bot or room, else the thread selected. None before the first thread is
/// here, and while the thread selected is not the hub's yet (`hub` false: it is drawn from the client's cache, or as "Loading…"): a press on a
/// row selects at once, before the hub has said the thread exists, and a thread that is gone must never count as shown (`History::see`).
pub fn place(data: &Value, selected: &str, hub: bool, page: Option<&str>) -> Option<Place> {
    if let Some(p) = page.filter(|p| !p.is_empty()) { return Some(Place::Page(p.to_string())) }
    let id = string(&data["bot"], "id");
    match data["bot"]["kind"].as_str() {
        Some("bot") if !id.is_empty() => return Some(Place::Bot(id)),
        Some("room") if !id.is_empty() => return Some(Place::Room(id)),
        _ => {}
    }
    (hub && !selected.is_empty()).then(|| Place::Thread(selected.to_string()))
}

#[derive(Default, Debug)]
pub struct History {
    back: Vec<Place>, here: Option<Place>, forward: Vec<Place>,
    /// A step was taken and the screen does not show its target yet (a bot or a room is on show only once the hub says so): the place it was
    /// taken from, which the screen may go on showing until then. `here` is already the target.
    from: Option<Place>,
}
impl History {
    /// The screen shows `at`. A new place goes on top of Back and ends Forward, as a link followed in a browser; the place already here, or the
    /// one a step is leaving, changes nothing. A step that ends anywhere but its target (the thread was deleted, the room is gone) loses the
    /// target: the place shown takes its slot, so the history never holds a place that cannot be opened twice.
    pub fn see(&mut self, at: Place) {
        if self.here.as_ref() == Some(&at) { self.from = None; return }
        if let Some(from) = self.from.take() {
            if from == at { self.from = Some(from); return }
            self.here = Some(at); return
        }
        if let Some(was) = self.here.replace(at) {
            self.back.push(was);
            if self.back.len() > CAP { let over = self.back.len() - CAP; self.back.drain(..over); }
        }
        self.forward.clear();
    }
    /// A press of Back (or Forward): the place to open, None at that end of the history. The place left goes on the other side.
    pub fn step(&mut self, forward: bool) -> Option<Place> {
        let was = self.here.clone()?;
        let (take, give) = if forward { (&mut self.forward, &mut self.back) } else { (&mut self.back, &mut self.forward) };
        let to = take.pop()?;
        give.push(was.clone());
        self.here = Some(to.clone());
        // a second press before the first one shows keeps the place the screen is really at
        if self.from.is_none() { self.from = Some(was); }
        Some(to)
    }
    pub fn can(&self, forward: bool) -> bool { self.here.is_some() && !(if forward { &self.forward } else { &self.back }).is_empty() }
}

/// What a press of a thumb button does, by the person's setting: a step through the history, the thread above (Back) or below (Forward) in the
/// sidebar, or nothing. Nothing either while something covers the page (Settings, the palette, a picture shown large): what is behind stays put.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Press { Step { forward: bool }, Neighbour { forward: bool }, Nothing }
pub fn press(nav: Nav, dir: NavigationDirection, covered: bool) -> Press {
    let forward = dir == NavigationDirection::Forward;
    match nav { _ if covered => Press::Nothing, Nav::History => Press::Step { forward }, Nav::Threads => Press::Neighbour { forward }, Nav::Off => Press::Nothing }
}

impl Backplane {
    /// Each frame: the history hears what is on show.
    pub(crate) fn nav_see(&mut self) {
        if let Some(at) = place(&self.data, &self.selected, self.thread_source == "hub", self.project_page.as_deref()) { self.screens.nav.see(at); }
    }
    /// Go back or forward one place (the keys, the palette, and the thumb buttons when they are set to).
    pub(crate) fn nav_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.ctx_close(cx); // a right-click menu was for the place being left
        // a view open in place of the thread's messages (subview.rs) is the nearest thing to go back from: Back shuts it and stays on the thread
        if !forward && self.screens.panels.sub_view.is_some() { return self.sub_back(cx) }
        let Some(to) = self.screens.nav.step(forward) else { return };
        match to {
            // a thread of another machine opens through the hub, as the palette opens it; this hub's own at once, from the cache
            Place::Thread(id) if id.contains('~') => self.go("select", id, cx),
            Place::Thread(id) => { self.select_id(id, cx); self.want_focus = true; }
            Place::Page(pid) => self.open_project(pid, cx),
            Place::Bot(id) => self.go("bot", id, cx),
            Place::Room(id) => self.go("room", id, cx),
        }
    }
    /// A thumb button pressed outside a web page.
    pub(crate) fn nav_button(&mut self, dir: NavigationDirection, cx: &mut Context<Self>) {
        match press(crate::mousecfg::nav(), dir, self.covered()) {
            Press::Step { forward } => self.nav_step(forward, cx),
            Press::Neighbour { forward } => { if let Some(id) = crate::keys::neighbour(&self.data, &self.selected, forward) { self.select_id(id, cx); self.want_focus = true; } }
            Press::Nothing => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn t(id: &str) -> Place { Place::Thread(id.into()) }
    fn seen(places: &[Place]) -> History { let mut h = History::default(); for p in places { h.see(p.clone()); } h }

    #[test] fn the_place_is_the_page_then_the_bot_or_room_then_the_thread() {
        let none = json!({});
        assert_eq!(place(&none, "", true, None), None, "nothing is open yet");
        assert_eq!(place(&none, "t1", true, None), Some(t("t1")));
        assert_eq!(place(&none, "t1", true, Some("p1")), Some(Place::Page("p1".into())), "a project's page is over its thread");
        assert_eq!(place(&json!({"bot": {"kind": "bot", "id": "h|b1"}}), "t1", true, None), Some(Place::Bot("h|b1".into())));
        assert_eq!(place(&json!({"bot": {"kind": "room", "id": "r1"}}), "t1", true, None), Some(Place::Room("r1".into())));
        assert_eq!(place(&json!({"bot": {"kind": "room", "id": "r1"}}), "t1", true, Some("p1")), Some(Place::Page("p1".into())));
        // another machine's page (kind remote) and a bot with no id are not places of their own: the thread under them is
        assert_eq!(place(&json!({"bot": {"kind": "remote", "id": "m"}}), "t1", true, None), Some(t("t1")));
        assert_eq!(place(&json!({"bot": {"kind": "bot"}}), "t1", true, None), Some(t("t1")));
        // a thread selected that the hub has not shown yet (from the cache, or "Loading…") is no place: it may be gone
        assert_eq!(place(&none, "t1", false, None), None);
        assert_eq!(place(&json!({"bot": {"kind": "room", "id": "r1"}}), "t1", false, None), Some(Place::Room("r1".into())), "the room the hub last showed is still what is known");
        assert_eq!(place(&none, "t1", false, Some("p1")), Some(Place::Page("p1".into())), "a page opens at once, from what the sidebar holds");
    }
    #[test] fn back_and_forward_walk_the_places_seen() {
        let mut h = seen(&[t("a"), t("b"), t("c")]);
        assert!(h.can(false) && !h.can(true));
        assert_eq!(h.step(false), Some(t("b"))); h.see(t("b"));
        assert_eq!(h.step(false), Some(t("a"))); h.see(t("a"));
        assert_eq!(h.step(false), None, "the first place: Back has nowhere to go"); assert!(!h.can(false));
        assert_eq!(h.step(true), Some(t("b"))); h.see(t("b"));
        assert_eq!(h.step(true), Some(t("c"))); h.see(t("c"));
        assert_eq!(h.step(true), None);
    }
    #[test] fn a_frame_that_shows_the_same_place_adds_nothing() {
        let mut h = seen(&[t("a"), t("a"), t("b"), t("b"), t("b")]);
        assert_eq!(h.step(false), Some(t("a"))); h.see(t("a")); assert_eq!(h.step(false), None);
    }
    #[test] fn a_new_place_after_going_back_ends_forward() {
        let mut h = seen(&[t("a"), t("b"), t("c")]);
        h.step(false); h.see(t("b"));
        h.see(t("d"));
        assert!(!h.can(true), "as a link followed in a browser");
        assert_eq!(h.step(false), Some(t("b"))); h.see(t("b")); assert_eq!(h.step(false), Some(t("a")));
    }
    #[test] fn a_place_seen_twice_is_kept_twice_in_the_order_visited() {
        let mut h = seen(&[t("a"), t("b"), t("a")]);
        assert_eq!(h.step(false), Some(t("b"))); h.see(t("b")); assert_eq!(h.step(false), Some(t("a")));
    }
    #[test] fn nothing_seen_is_nowhere_to_go() { let mut h = History::default(); assert_eq!((h.step(false), h.step(true), h.can(false), h.can(true)), (None, None, false, false)); }
    #[test] fn the_oldest_places_go_past_the_cap() {
        let all: Vec<Place> = (0..CAP + 10).map(|i| t(&i.to_string())).collect();
        let mut h = seen(&all);
        let mut n = 0; let mut last = None;
        while let Some(p) = h.step(false) { h.see(p.clone()); last = Some(p); n += 1; }
        assert_eq!(n, CAP); assert_eq!(last, Some(t("9")), "the ten oldest are gone");
    }
    /// A room is on show only when the hub says so: for some frames after Back the screen still shows the thread it was pressed on.
    #[test] fn the_place_a_step_leaves_may_stay_on_show_until_the_target_is() {
        let room = Place::Room("r".into());
        let mut h = seen(&[t("a"), room.clone(), t("b")]);
        assert_eq!(h.step(false), Some(room.clone()));
        h.see(t("b")); h.see(t("b")); // the hub has not answered
        assert!(h.can(true), "the stale frames ended nothing");
        h.see(room.clone());
        assert_eq!(h.step(true), Some(t("b"))); h.see(room.clone()); h.see(t("b"));
        assert_eq!(h.step(false), Some(room)); assert!(h.can(false));
    }
    #[test] fn two_presses_before_the_first_shows_go_two_places() {
        let mut h = seen(&[t("a"), Place::Room("r".into()), t("b")]);
        assert_eq!(h.step(false), Some(Place::Room("r".into())));
        h.see(t("b"));
        assert_eq!(h.step(false), Some(t("a")));
        h.see(t("b")); h.see(t("a")); // still the place really left, then the target
        assert_eq!(h.step(true), Some(Place::Room("r".into()))); h.see(Place::Room("r".into()));
        assert_eq!(h.step(true), Some(t("b")));
    }
    /// The thread Back names was deleted: the hub shows another instead, and the dead one is not kept. (The frames between, with the dead thread
    /// selected and "Loading…" drawn, are no place at all: `place` with `hub` false, so `see` never hears of it.)
    #[test] fn a_step_to_a_place_that_is_gone_drops_it() {
        let mut h = seen(&[t("a"), t("gone"), t("b")]);
        assert_eq!(h.step(false), Some(t("gone")));
        h.see(t("b")); // refused: the screen stays where it was
        h.see(t("x")); // and then shows something else
        assert_eq!(h.step(false), Some(t("a")), "Back goes past where the dead thread was"); h.see(t("a"));
        assert_eq!(h.step(true), Some(t("x"))); h.see(t("x"));
        assert_eq!(h.step(true), Some(t("b")), "the place Back was pressed on is still ahead");
    }
    #[test] fn a_press_follows_the_setting_and_does_nothing_under_a_cover() {
        use NavigationDirection::{Back, Forward};
        assert_eq!(press(Nav::History, Back, false), Press::Step { forward: false }); assert_eq!(press(Nav::History, Forward, false), Press::Step { forward: true });
        assert_eq!(press(Nav::Threads, Back, false), Press::Neighbour { forward: false }); assert_eq!(press(Nav::Threads, Forward, false), Press::Neighbour { forward: true });
        assert_eq!(press(Nav::Off, Back, false), Press::Nothing); assert_eq!(press(Nav::Off, Forward, false), Press::Nothing);
        for n in Nav::ALL { assert_eq!(press(n, Back, true), Press::Nothing, "{n:?} under Settings or the palette"); }
    }
}
