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
    files: ViewerTrail,
    reopen_sub: Option<(String, String)>,
    hub: String,
}
// A Files command acts on the current thread. Never replay it into another
// thread or a different pane, even if the two projects share a path.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Entry { Folder(String), File(String), Page(String) }

fn entry(viewer: &Value) -> Option<Entry> {
    if viewer.is_null() { return Some(Entry::Page(String::new())) }
    match viewer["open"].as_str()? {
        "" | "board" | "schematic" | "3d" | "split" | "review" | "mech" | "gerbers" =>
            Some(Entry::Page(super::viewer::active_kind(viewer,None))),
        "files" if viewer["files"]["trail"].is_array() =>
            Some(Entry::Folder(super::filesui::cur_dir(&viewer["files"]))),
        "pdf" | "image" | "text" | "video" | "markdown" =>
            Some(Entry::File(viewer["file"]["rel"].as_str()?.to_owned())).filter(|_| viewer["file"]["rel"] != ""),
        _ => None,
    }
}

#[derive(Default, Debug)]
struct ViewerTrail {
    owner: String, visits: Vec<Entry>, cursor: usize, leaving: Option<(Entry, std::time::Instant)>,
}
impl ViewerTrail {
    fn see(&mut self, owner: &str, at: Option<Entry>) {
        if owner != self.owner || at.is_none() {
            *self = Self { owner: owner.to_owned(), ..Self::default() };
        }
        let Some(at) = at else { return };
        if self.visits.get(self.cursor) == Some(&at) { self.leaving = None; return }
        if let Some((from,since)) = &self.leaving {
            if from == &at {
                if since.elapsed() < std::time::Duration::from_secs(3) { return }
                // Refused or lost action. A missing file must not trap Back forever.
                self.visits.remove(self.cursor);
                self.cursor = self.visits.iter().enumerate().min_by_key(|(i,e)|
                    if **e == at { i.abs_diff(self.cursor) } else {usize::MAX}).map_or(0,|(i,_)|i);
                self.leaving = None;
                return
            }
        }
        self.leaving = None;
        self.visits.truncate(self.cursor + 1);
        self.visits.push(at);
        if self.visits.len() > CAP { self.visits.remove(0); }
        self.cursor = self.visits.len() - 1;
    }
    fn step(&mut self, forward: bool) -> Option<Entry> {
        let n = if forward { self.cursor + 1 } else { self.cursor.checked_sub(1)? };
        let target = self.visits.get(n)?.clone();
        self.leaving = self.visits.get(self.cursor).cloned().map(|e|(e,std::time::Instant::now()));
        self.cursor = n;
        Some(target)
    }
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
        let thread = &self.data["thread"];
        let id = string(thread, "id");
        let hub = id.rsplit_once('|').map_or("", |(h,_)| h);
        let nav = &mut self.screens.nav;
        if !hub.is_empty() && hub != nav.hub && self.thread_source == "hub" {
            *nav = History { hub: hub.to_owned(), ..History::default() };
        }
        if let Some(at) = place(&self.data, &self.selected, self.thread_source == "hub", self.project_page.as_deref()) {
            let v = &thread["viewer"];
            let local = matches!(&at, Place::Thread(t) if id.rsplit('|').next() == Some(t.as_str()))
                && !super::viewer::is_tiled(v);
            let dest = local.then(|| entry(v)).flatten();
            if nav.files.owner == id && nav.files.leaving.is_none() &&
                nav.files.visits.get(nav.files.cursor).is_some_and(|prev| dest.as_ref().is_some_and(|next| prev != next)) {
                nav.forward.clear();
                nav.reopen_sub = None;
            }
            if nav.here.as_ref() != Some(&at) || self.screens.panels.sub_view.is_some() {
                nav.reopen_sub = None;
            }
            nav.files.see(&id, dest);
            nav.see(at);
        }
    }
    /// Go back or forward one place (the keys, the palette, and the thumb buttons when they are set to).
    pub(crate) fn nav_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.ctx_close(cx); // a right-click menu was for the place being left
        self.nav_see();
        // a view open in place of the thread's messages (subview.rs) is the nearest thing to go back from: Back shuts it and stays on the thread
        if let Some(sub) = self.screens.panels.sub_view.clone() {
            if !forward { self.screens.nav.reopen_sub = Some(sub); self.sub_back(cx); }
            return;
        }
        if self.data["thread"]["viewer"]["open"] == "text" && self.screens.files.doc.as_ref().is_some_and(|d|super::codeedit::dirty(d,cx)) {
            self.note = crate::i18n::trs("Unsaved changes");
            cx.notify();
            return
        }
        let thread = &self.data["thread"];
        let owner = string(thread, "id");
        if self.thread_source == "hub" && self.project_page.is_none() && self.data["bot"]["kind"].as_str().is_none_or(str::is_empty) {
            if forward {
                if let Some((id,key)) = self.screens.nav.reopen_sub.take() {
                    if id == owner { return self.sub_open(key,cx) }
                }
            }
            let files = &mut self.screens.nav.files;
            let v = &thread["viewer"];
            if files.owner == owner && !super::viewer::is_tiled(v) && entry(v).as_ref() == files.visits.get(files.cursor) {
                if let Some(dest) = files.step(forward) {
                    self.screens.nav.reopen_sub = None;
                    return match dest {
                        Entry::Page(kind) => self.go("view",kind,cx),
                        Entry::Folder(dir) => self.go("fm-cd",dir,cx),
                        Entry::File(rel) => self.go("fm-open",rel,cx),
                    }
                }
            } else if files.leaving.is_some() { return }
        }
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

    #[test]
    fn folders_and_previews_follow_both_buttons_and_branch_on_a_new_visit() {
        let root = entry(&json!({"open":"files","files":{"trail":[{"value":""}]}}));
        let folder = Some(Entry::Folder("prints".into()));
        let page = entry(&json!({"open":"pdf","file":{"rel":"prints/A.pdf"}}));
        let mut h = ViewerTrail::default();
        for e in [root.clone(),folder.clone(),page.clone()] { h.see("one",e); }
        assert_eq!(h.step(false),folder);
        h.see("one",page.clone()); // previous hub frame
        h.see("one",folder.clone());
        assert_eq!(h.step(true),page);
        h.see("one",page);
        assert_eq!(h.step(false),folder);
        h.see("one",folder);
        h.see("one",root.clone());
        assert_eq!(h.step(true),None);
        h.see("two",root);
        assert_eq!(h.step(false),None);
    }
    fn t(id: &str) -> Place { Place::Thread(id.into()) }
    #[test]
    fn history_replays_rail_pages_as_well_as_files() {
        let pages = ["","board","schematic","mech","review"].map(|open|entry(&json!({"open":open})));
        let mut h = ViewerTrail::default();
        for p in &pages { h.see("one",p.clone()); }
        for p in pages.iter().rev().skip(1) { assert_eq!(h.step(false).as_ref(),p.as_ref()); h.see("one",p.clone()); }
        for p in pages.iter().skip(1) { assert_eq!(h.step(true).as_ref(),p.as_ref()); h.see("one",p.clone()); }
    }
    #[test]
    fn a_missing_file_does_not_block_the_previous_folder() {
        let mut h = ViewerTrail::default();
        let root = Some(Entry::Folder(String::new()));
        let folder = Some(Entry::Folder("fab".into()));
        for e in [root.clone(),Some(Entry::File("gone".into())),folder.clone()] { h.see("one",e); }
        h.step(false);
        h.leaving.as_mut().unwrap().1 -= std::time::Duration::from_secs(4);
        h.see("one",folder);
        assert_eq!(h.step(false),root);
    }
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
