//! The editor interface's docks (screens/shell.rs draws them): a tree of splits with groups of tabs at its leaves, and groups floating over it.
//! Every panel can go anywhere: into another group, beside one, along an edge of the window, or loose over the rest. No drawing here, only where
//! things are and what a drop does, so all of it is tested without a window. Sizes are kept in unscaled px.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Legacy single-slot id kept only for migrating saved layouts into independent `view:*` tabs (`PAGES`).
pub const PAGE: &str = "page";
/// Independent, individually dockable viewer tabs (each can be reordered, split, floated, or closed on its own).
pub const PAGES: [&str; 10] = [
    "view:board",
    "view:schematic",
    "view:3d",
    "view:mech",
    "view:gerbers",
    "view:simulation",
    "view:files",
    "view:diff",
    "view:review",
    "view:browser",
];
pub fn is_page(id: &str) -> bool { id.starts_with("view:") }
pub fn page_kind(id: &str) -> Option<&str> { id.strip_prefix("view:") }
pub fn page_id(kind: &str) -> String { format!("view:{kind}") }
/// The panels that live along the bottom until they are put elsewhere; the hub's own list of design panels decides which exist.
pub const LOW: [&str; 6] = ["checks", "bom", "plan", "fab", "life", "terminal"];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }
impl R {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> R { R { x, y, w, h } }
    pub fn has(&self, (x, y): (f32, f32)) -> bool { x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h }
    pub fn mid(&self) -> (f32, f32) { (self.x + self.w / 2., self.y + self.h / 2.) }
    fn along(&self, row: bool) -> f32 { if row { self.w } else { self.h } }
    fn part(&self, row: bool, at: f32, len: f32) -> R { if row { R { x: self.x + at, w: len, ..*self } } else { R { y: self.y + at, h: len, ..*self } } }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side { Left, Right, Top, Bottom }
impl Side { pub fn row(self) -> bool { matches!(self, Side::Left | Side::Right) } fn after(self) -> bool { matches!(self, Side::Right | Side::Bottom) } }

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Group { pub tabs: Vec<String>, #[serde(default)] pub on: String, #[serde(default)] pub folded: bool }
impl Group {
    fn of(tabs: &[&str]) -> Group { Group { tabs: tabs.iter().map(|t| t.to_string()).collect(), on: tabs[0].into(), folded: false } }
    fn has(&self, id: &str) -> bool { self.tabs.iter().any(|t| t == id) }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Node { Tabs(Group), Split { row: bool, kids: Vec<(f32, Node)> } }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Float { pub at: (f32, f32, f32, f32), pub group: Group }
/// Where a closed panel was: with which tabs, or beside which panels, and how big.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Home { with: Vec<String>, near: Option<(Vec<String>, Side)>, /** its share of the split it was in, and the px that came to */ size: f32, #[serde(default)] px: f32, float: Option<(f32, f32, f32, f32)> }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dock { pub root: Node, #[serde(default)] pub floats: Vec<Float>, #[serde(default)] shut: BTreeMap<String, Home>, /** the one panel that fills the window */ #[serde(skip)] pub max: Option<String> }

/// Where a drop goes. A group is named by a panel in it, so it is still found once the dragged ones have left.
#[derive(Clone, Debug, PartialEq)]
pub enum Target { Tab { group: String, before: Option<String> }, Beside { group: String, side: Side }, Edge(Side), Float(f32, f32) }

/// What the drawing measures things by, in px of the screen.
#[derive(Clone, Copy, Debug)]
pub struct Rule { pub scale: f32, pub gap: f32, pub strip: f32 }
/// A group in its place. `path`: its place in the tree; `float`: which loose one. `tabs`: those there now; `body`: empty while it is folded.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed { pub path: Vec<usize>, pub float: Option<usize>, pub rect: R, pub strip: R, pub body: R, pub tabs: Vec<String>, pub on: String, pub folded: bool, /** folded to a strip that stands on end */ pub upright: bool }
#[derive(Clone, Debug, PartialEq)]
pub struct Bar { pub path: Vec<usize>, pub row: bool, pub rect: R, /** the children it lies between */ pub a: usize, pub b: usize }
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan { pub groups: Vec<Placed>, pub bars: Vec<Bar> }
impl Plan {
    pub fn of(&self, id: &str) -> Option<&Placed> { self.groups.iter().find(|g| g.tabs.iter().any(|t| t == id)) }
    /// First group holding any design view tab.
    pub fn first_page(&self) -> Option<&Placed> { self.groups.iter().find(|g| g.tabs.iter().any(|t| is_page(t))) }
    /// Where a panel is drawn, when it is.
    pub fn body(&self, id: &str) -> Option<R> { self.groups.iter().find(|g| g.on == id && !g.folded && g.body.h > 0.).map(|g| g.body) }
    /// The group under a point: a loose one first, the last one on top.
    pub fn at(&self, p: (f32, f32)) -> Option<&Placed> { self.groups.iter().rev().find(|g| g.float.is_some() && g.rect.has(p)).or_else(|| self.groups.iter().find(|g| g.float.is_none() && g.rect.has(p))) }
}

fn tabs(t: &[&str]) -> Node { Node::Tabs(Group::of(t)) }
fn split(row: bool, kids: Vec<(f32, Node)>) -> Node { Node::Split { row, kids } }
fn low() -> Node { let mut g = Group::of(&LOW); g.folded = true; Node::Tabs(g) }

impl Dock {
    pub const LAYOUTS: [(&'static str, &'static str); 5] = [("workbench", "Workbench"), ("agent", "Agent first"), ("classic", "Agent, like Classic"), ("review", "Checks beside the board"), ("board", "Board only")]; // i18n-ok: drawn through trs
    pub fn layout(name: &str) -> Dock {
        let root = match name {
            // the thread is the big one, the board beside it
            "agent" => split(true, vec![(250., tabs(&["projects"])), (2000., tabs(&["thread"])), (800., split(false, vec![(1200., tabs(&PAGES)), (300., low()), (310., tabs(&["inspector", "layers", "outline"]))]))]),
            // where Classic has everything: the projects, the thread, the design at the right; what is about a part waits in a strip
            "classic" => split(true, vec![(256., tabs(&["projects"])), (2000., tabs(&["thread"])), (780., split(false, vec![(2000., tabs(&PAGES)), (300., low())])), (320., { let mut g = Group::of(&["inspector", "layers", "outline"]); g.folded = true; Node::Tabs(g) })]),
            "review" => split(true, vec![(286., tabs(&["layers", "outline", "projects"])), (2000., tabs(&PAGES)), (430., split(false, vec![(480., tabs(&["checks", "bom", "plan", "fab", "life", "terminal"])), (420., tabs(&["thread", "inspector"]))]))]),
            "board" => split(true, vec![(286., { let mut g = Group::of(&["layers", "outline", "projects"]); g.folded = true; Node::Tabs(g) }), (2000., split(false, vec![(2000., tabs(&PAGES)), (300., low())])), (380., { let mut g = Group::of(&["thread", "inspector"]); g.folded = true; Node::Tabs(g) })]),
            _ => split(true, vec![(272., split(false, vec![(430., tabs(&["layers", "projects"])), (440., tabs(&["outline"]))])), (2000., split(false, vec![(2000., tabs(&PAGES)), (300., low())])), (360., split(false, vec![(400., tabs(&["inspector"])), (560., tabs(&["thread"]))]))]),
        };
        Dock { root, floats: vec![], shut: BTreeMap::new(), max: None }
    }
    /// A layout as it was kept; the default one for anything that is not a whole layout.
    /// Legacy layouts containing the old tethered `"page"` id are expanded in-place into independent `PAGES` tabs.
    pub fn read(text: &str) -> Dock {
        let Ok(mut d) = serde_json::from_str::<Dock>(text) else { return Dock::layout("") };
        // Reject legacy malformed layouts that floated `"page"` directly.
        if d.floats.iter().any(|f| f.group.has(PAGE)) { return Dock::layout("") }
        // Expand legacy `"page"` slot in place so existing saved layouts gain untethered view tabs without losing panel geometry.
        d.each(&mut |g| {
            while let Some(pos) = g.tabs.iter().position(|t| t == PAGE) {
                g.tabs.remove(pos);
                for (k, p) in PAGES.iter().enumerate() { g.tabs.insert(pos + k, (*p).into()); }
                if g.on == PAGE { g.on = PAGES[0].into(); }
            }
        });
        d.shut.remove(PAGE);
        let mut seen = BTreeSet::new();
        d.each(&mut |g| { g.tabs.retain(|t| seen.insert(t.clone())); if !g.has(&g.on.clone()) { g.on = g.tabs.first().cloned().unwrap_or_default(); } });
        if d.docked_pages() == 0 || !d.sound() { return Dock::layout("") }
        d.shut.retain(|k, _| !seen.contains(k)); d.tidy(); d
    }
    pub fn text(&self) -> String { serde_json::to_string(self).unwrap_or_default() }
    fn sound(&self) -> bool {
        fn ok(n: &Node, deep: usize) -> bool { deep < 24 && match n { Node::Tabs(_) => true, Node::Split { kids, .. } => kids.iter().all(|(s, k)| s.is_finite() && *s >= 0. && ok(k, deep + 1)) } }
        ok(&self.root, 0) && self.floats.iter().all(|f| [f.at.0, f.at.1, f.at.2, f.at.3].iter().all(|v| v.is_finite()))
    }
    fn each(&mut self, f: &mut impl FnMut(&mut Group)) {
        fn walk(n: &mut Node, f: &mut impl FnMut(&mut Group)) { match n { Node::Tabs(g) => f(g), Node::Split { kids, .. } => for (_, k) in kids { walk(k, f) } } }
        walk(&mut self.root, f); for x in &mut self.floats { f(&mut x.group) }
    }
    pub fn group(&self, id: &str) -> Option<&Group> {
        fn walk<'a>(n: &'a Node, id: &str) -> Option<&'a Group> { match n { Node::Tabs(g) => g.has(id).then_some(g), Node::Split { kids, .. } => kids.iter().find_map(|(_, k)| walk(k, id)) } }
        walk(&self.root, id).or_else(|| self.floats.iter().map(|f| &f.group).find(|g| g.has(id)))
    }
    fn with_group(&mut self, id: &str, f: impl FnOnce(&mut Group)) { let mut f = Some(f); self.each(&mut |g| if g.has(id) { if let Some(f) = f.take() { f(g) } }) }
    pub fn holds(&self, id: &str) -> bool { self.group(id).is_some() }
    /// How many `view:*` tabs are currently docked in `root` (not floating).
    pub fn docked_pages(&self) -> usize {
        fn count(n: &Node) -> usize { match n { Node::Tabs(g) => g.tabs.iter().filter(|t| is_page(t)).count(), Node::Split { kids, .. } => kids.iter().map(|(_, k)| count(k)).sum() } }
        count(&self.root)
    }
    /// True if removing `ids` from `root` would leave zero docked `view:*` tabs in `root`.
    pub fn takes_last_docked_page(&self, ids: &[String]) -> bool {
        fn count_in(n: &Node, ids: &[String]) -> usize {
            match n {
                Node::Tabs(g) => g.tabs.iter().filter(|t| is_page(t) && ids.contains(t)).count(),
                Node::Split { kids, .. } => kids.iter().map(|(_, k)| count_in(k, ids)).sum(),
            }
        }
        let total = self.docked_pages();
        total > 0 && count_in(&self.root, ids) >= total
    }
    /// Whether a panel's group can be put away to its strip: not a loose one, and not the group holding the last remaining docked design view.
    pub fn folds(&self, id: &str) -> bool {
        if self.floats.iter().any(|f| f.group.has(id)) { return false }
        self.group(id).is_some_and(|g| !self.takes_last_docked_page(&g.tabs))
    }

    /// Empty groups and splits of one go; a split inside one of the same direction becomes part of it.
    fn tidy(&mut self) {
        fn walk(n: Node) -> Option<Node> {
            match n {
                Node::Tabs(g) => (!g.tabs.is_empty()).then_some(Node::Tabs(g)),
                Node::Split { row, kids } => {
                    let mut out: Vec<(f32, Node)> = vec![];
                    for (s, k) in kids {
                        match walk(k) {
                            Some(Node::Split { row: r, kids }) if r == row => { let sum: f32 = kids.iter().map(|k| k.0).sum::<f32>().max(1.); for (t, k) in kids { out.push((s * t / sum, k)) } }
                            Some(k) => out.push((s, k)), None => {}
                        }
                    }
                    if out.len() < 2 { out.pop().map(|k| k.1) } else { Some(Node::Split { row, kids: out }) }
                }
            }
        }
        let root = std::mem::replace(&mut self.root, tabs(&[PAGES[0]])); if let Some(r) = walk(root) { self.root = r; }
        self.floats.retain(|f| !f.group.tabs.is_empty());
    }
    /// Panels out of wherever they are, the rest left as it was.
    fn take(&mut self, ids: &[String]) {
        self.each(&mut |g| {
            let at = g.tabs.iter().position(|t| *t == g.on).unwrap_or(0); g.tabs.retain(|t| !ids.contains(t));
            if !g.has(&g.on.clone()) { g.on = g.tabs.get(at.min(g.tabs.len().saturating_sub(1))).cloned().unwrap_or_default(); }
        });
        self.tidy();
    }
    fn node(&mut self, path: &[usize]) -> &mut Node { let mut n = &mut self.root; for i in path { n = match n { Node::Split { kids, .. } => &mut kids[*i].1, t => return t } } n }
    fn path_of(&self, ids: &[String]) -> Option<Vec<usize>> {
        // the smallest part of the tree that has every one of `ids` that is still docked
        fn has(n: &Node, id: &str) -> bool { match n { Node::Tabs(g) => g.has(id), Node::Split { kids, .. } => kids.iter().any(|(_, k)| has(k, id)) } }
        let ids: Vec<&String> = ids.iter().filter(|i| has(&self.root, i)).collect(); if ids.is_empty() { return None }
        let (mut n, mut path) = (&self.root, vec![]);
        while let Node::Split { kids, .. } = n { match kids.iter().position(|(_, k)| ids.iter().all(|i| has(k, i))) { Some(i) => { path.push(i); n = &kids[i].1; } None => break } }
        Some(path)
    }
    /// `g` beside the part of the tree at `path`, `new` px of the `len` that part has now.
    fn beside(&mut self, path: &[usize], side: Side, g: Group, new: f32, len: f32) {
        let row = side.row(); let kid = (new, Node::Tabs(g));
        if let Some((&i, up)) = path.split_last() {
            if let Node::Split { row: r, kids } = self.node(up) { if *r == row { kids[i].0 = (len - new).max(1.); kids.insert(i + side.after() as usize, kid); return } }
        }
        let n = self.node(path);
        if let Node::Split { row: r, kids } = n { if *r == row { let at = if side.after() { kids.len() } else { 0 }; kids.insert(at, kid); return } }
        let old = ((len - new).max(1.), std::mem::replace(n, tabs(&[PAGES[0]]))); *n = split(row, if side.after() { vec![old, kid] } else { vec![kid, old] });
    }
    /// A drop: `ids` (with `on` in front) go to `to`. `plan` is the picture they were dropped on. False: nothing to do.
    pub fn drop_at(&mut self, ids: &[String], on: &str, to: &Target, plan: &Plan, area: R, scale: f32) -> bool {
        let last_page = self.takes_last_docked_page(ids); let any_page = ids.iter().any(|i| is_page(i)); let own = |g: &str| ids.iter().any(|i| i == g);
        // a group is known by a panel that stays in it
        let stay = |g: &str| -> Option<String> { let there = self.group(g)?; if !own(g) { return Some(g.to_string()) } there.tabs.iter().find(|t| !own(t)).cloned() };
        let g = Group { tabs: ids.to_vec(), on: on.to_string(), folded: false }; let was = self.clone(); let size = plan.of(on).map(|p| p.rect).unwrap_or_default();
        match to {
            Target::Tab { group, before } => {
                let Some(a) = stay(group) else { return false };
                let next = before.clone().filter(|b| !own(b));
                // Do not move the last docked design view(s) into a floating panel.
                if last_page && self.floats.iter().any(|f| f.group.has(&a)) { return false }
                self.take(ids);
                self.with_group(&a, |t| { let at = next.and_then(|b| t.tabs.iter().position(|x| *x == b)).unwrap_or(t.tabs.len()); for (n, i) in ids.iter().enumerate() { t.tabs.insert(at + n, i.clone()); } t.on = on.to_string(); if any_page { t.folded = false; } });
                if self.docked_pages() == 0 { *self = was; return false }
            }
            Target::Beside { group, side } => {
                let Some(a) = stay(group) else { return false };
                let Some(r) = plan.of(&a).map(|p| p.rect) else { return false };
                if self.floats.iter().any(|f| f.group.has(&a)) { return false }
                let len = r.along(side.row()) / scale; let share = if self.group(&a).is_some_and(|g| g.tabs.iter().any(|t| is_page(t))) && !any_page { 0.36 } else { 0.5 };
                self.take(ids); self.with_group(&a, |g| g.folded = false);
                let Some(p) = self.path_of(&[a]) else { *self = was; return false }; self.beside(&p, *side, g, len * share, len);
            }
            Target::Edge(side) => {
                let len = area.along(side.row()) / scale; self.take(ids);
                if let Node::Tabs(root_g) = &self.root { if root_g.tabs.iter().all(|t| ids.contains(t)) { *self = was; return false } }
                self.beside(&[], *side, g, len * if any_page { 0.5 } else { 0.26 }, len);
            }
            Target::Float(x, y) => {
                if last_page { return false }
                let (w, h) = (if size.w < 1. || size.w > area.w * 0.6 { 420. } else { (size.w / scale).max(260.) }, if size.h < 80. || size.h > area.h * 0.7 { 460. } else { (size.h / scale).max(200.) });
                self.take(ids); self.floats.push(Float { at: (*x / scale, *y / scale, w, h), group: g });
            }
        }
        for i in ids { self.shut.remove(i); } self.max = None; *self != was
    }
    pub fn close(&mut self, id: &str, plan: &Plan, scale: f32) {
        if self.takes_last_docked_page(&[id.to_string()]) { return } let Some(g) = self.group(id) else { return };
        let with: Vec<String> = g.tabs.iter().filter(|t| *t != id).cloned().collect();
        let mut home = Home { with, float: self.floats.iter().find(|f| f.group.has(id)).map(|f| f.at), ..Default::default() };
        if home.with.is_empty() && home.float.is_none() {
            fn all(n: &Node, out: &mut Vec<String>) { match n { Node::Tabs(g) => out.extend(g.tabs.iter().cloned()), Node::Split { kids, .. } => for (_, k) in kids { all(k, out) } } }
            if let Some((&i, up)) = self.path_of(&[id.to_string()]).as_deref().and_then(|p| p.split_last()) {
                let mut near = vec![]; if let Node::Split { row, kids } = self.node(up) {
                    let row = *row; let side = if i > 0 { all(&kids[i - 1].1, &mut near); if row { Side::Right } else { Side::Bottom } } else { all(&kids[1].1, &mut near); if row { Side::Left } else { Side::Top } };
                    home.size = kids[i].0; home.px = plan.of(id).filter(|p| !p.folded).map_or(home.size, |p| p.rect.along(row) / scale); home.near = Some((near, side));
                }
            }
        }
        self.take(&[id.to_string()]); self.shut.insert(id.into(), home); if self.max.as_deref() == Some(id) { self.max = None; }
    }
    /// A panel brought to the front, wherever it is: opened where it was when it is closed, unfolded, and out from behind a panel that fills the window.
    pub fn show(&mut self, id: &str, plan: &Plan, area: R, scale: f32) {
        if !self.holds(id) {
            let home = self.shut.remove(id).unwrap_or_default(); let one = Group { tabs: vec![id.into()], on: id.into(), folded: false };
            let mates: Vec<String> = if home == Home::default() && LOW.contains(&id) { LOW.iter().map(|s| s.to_string()).collect() }
                else if home == Home::default() && is_page(id) { PAGES.iter().map(|s| s.to_string()).collect() }
                else { home.with.clone() };
            if let Some(a) = mates.iter().find(|a| self.holds(a)).cloned() { self.with_group(&a, |g| g.tabs.push(id.into())); }
            else if let Some(at) = home.float { self.floats.push(Float { at, group: one }); }
            else if let Some((p, side)) = home.near.as_ref().and_then(|(n, s)| Some((self.path_of(n)?, *s))) {
                // back in the row it was in it has the size it had there, and the others theirs
                if let (Some((&i, up)), row) = (p.split_last(), side.row()) { if let Node::Split { row: r, kids } = self.node(up) { if *r == row { kids.insert(i + side.after() as usize, (home.size, Node::Tabs(one))); return self.show(id, plan, area, scale) } } }
                let len = home.near.as_ref().and_then(|(n, _)| n.iter().filter_map(|i| plan.of(i)).map(|p| p.rect.along(side.row())).reduce(f32::max)).unwrap_or(area.along(side.row())) / scale;
                self.beside(&p, side, one, home.px.clamp(80., (len * 0.8).max(81.)), len);
            } else if id == "theme" { // i18n-ok: an id
                // it is about all the others: loose over them, at the right
                self.floats.push(Float { at: ((area.x + area.w) / scale - 372., area.y / scale + 44., 344., (area.h / scale - 88.).clamp(240., 700.)), group: one });
            } else {
                let side = if LOW.contains(&id) { Side::Bottom } else if matches!(id, "thread" | "inspector") { Side::Right } else { Side::Left }; // i18n-ok: ids
                let len = area.along(side.row()) / scale; self.beside(&[], side, one, len * 0.24, len);
            }
        }
        self.with_group(id, |g| { g.on = id.into(); g.folded = false; });
        if let Some(i) = self.floats.iter().position(|f| f.group.has(id)) { let f = self.floats.remove(i); self.floats.push(f); }
        if self.max.as_deref().is_some_and(|m| m != id && !self.group(m).is_some_and(|g| g.has(id))) { self.max = None; } else if self.max.is_some() { self.max = Some(id.into()); }
    }
    pub fn fold(&mut self, id: &str, to: bool) { if self.folds(id) { self.with_group(id, |g| g.folded = to); } }
    pub fn fill(&mut self, id: &str) { self.max = if self.max.is_some() { None } else { self.with_group(id, |g| { g.on = id.into(); g.folded = false; }); Some(id.into()) }; }
    /// A panel no layout has said anything about yet joins those it belongs with, folded or not as they are.
    pub fn meet(&mut self, id: &str) {
        if self.holds(id) || self.shut.contains_key(id) { return }
        if is_page(id) {
            if let Some(a) = PAGES.iter().find(|a| self.holds(a)) { self.with_group(a, |g| g.tabs.push(id.into())); }
            else { self.shut.insert(id.into(), Home::default()); }
            return
        }
        if let Some(a) = LOW.iter().find(|a| self.holds(a)) { self.with_group(a, |g| g.tabs.push(id.into())); } else { self.shut.insert(id.into(), Home::default()); }
    }

    /// Everything in its place in `area`. `there`: the panels that exist now (no layers in a schematic); a group with none of them takes no room.
    pub fn plan(&self, area: R, rule: Rule, there: &dyn Fn(&str) -> bool) -> Plan {
        let mut out = Plan::default(); let c = Ctx { rule, there };
        if let Some(g) = self.max.as_deref().and_then(|m| self.group(m)) { if let Some(p) = c.group(g, vec![], None, area, None) { out.groups.push(Placed { folded: false, ..p }); return out } }
        c.node(&self.root, vec![], area, None, &mut out);
        for (i, f) in self.floats.iter().enumerate() {
            let s = rule.scale; let (w, h) = ((f.at.2 * s).clamp(180. * s, area.w.max(200.)), (f.at.3 * s).clamp(110. * s, area.h.max(120.)));
            // never lost past an edge: its strip can always be reached
            let r = R { x: (f.at.0 * s).clamp(area.x - w + 90. * s, (area.x + area.w - 90. * s).max(area.x)), y: (f.at.1 * s).clamp(area.y, (area.y + area.h - rule.strip).max(area.y)), w, h };
            if let Some(p) = c.group(&f.group, vec![], Some(i), r, None) { out.groups.push(p) }
        }
        out
    }
    /// The px the parts of the split at `path` have, by child; what a dragged edge starts from.
    pub fn sizes(&self, path: &[usize], area: R, rule: Rule, there: &dyn Fn(&str) -> bool) -> Vec<Option<f32>> {
        let c = Ctx { rule, there }; let (mut n, mut r, mut roll) = (&self.root, area, None);
        for i in path { let Node::Split { row, kids } = n else { return vec![] }; let Some((at, len)) = c.share(*row, kids, r, roll).into_iter().nth(*i).flatten() else { return vec![] }; if roll.is_none() && c.rolled(&kids[*i].1) { roll = Some(*row); } r = r.part(*row, at, len); n = &kids[*i].1; }
        let Node::Split { row, kids } = n else { return vec![] }; c.share(*row, kids, r, roll).into_iter().map(|x| x.map(|x| x.1)).collect()
    }
    /// The edge between children `a` and `b` of the split at `path`, `by` px from where `from` had it.
    pub fn slide(&mut self, bar: &Bar, from: &[Option<f32>], by: f32, rule: Rule, there: &dyn Fn(&str) -> bool) {
        let c = Ctx { rule, there }; let Node::Split { row, kids } = self.node(&bar.path) else { return }; let row = *row;
        let (Some(Some(a)), Some(Some(b))) = (from.get(bar.a), from.get(bar.b)) else { return }; if from.len() != kids.len() { return }
        let (la, lb) = (c.least(&kids[bar.a].1, row), c.least(&kids[bar.b].1, row)); if a + b < la + lb { return }
        let by = by.clamp(la - a, b - lb);
        for (i, k) in kids.iter_mut().enumerate() { if c.rolled(&k.1) { continue } if let Some(v) = from[i] { k.0 = (v + if i == bar.a { by } else if i == bar.b { -by } else { 0. }) / rule.scale; } }
    }
    /// A double press on an edge: the two parts it lies between become equal.
    pub fn even(&mut self, bar: &Bar, from: &[Option<f32>], rule: Rule, there: &dyn Fn(&str) -> bool) { if let (Some(Some(a)), Some(Some(b))) = (from.get(bar.a), from.get(bar.b)) { self.slide(bar, from, (b - a) / 2., rule, there) } }
}

struct Ctx<'a> { rule: Rule, there: &'a dyn Fn(&str) -> bool }
impl Ctx<'_> {
    fn seen(&self, n: &Node) -> bool { match n { Node::Tabs(g) => g.tabs.iter().any(|t| (self.there)(t)), Node::Split { kids, .. } => kids.iter().any(|(_, k)| self.seen(k)) } }
    /// Every group in it is folded: it is only as thick as a strip.
    fn rolled(&self, n: &Node) -> bool { match n { Node::Tabs(g) => g.folded, Node::Split { kids, .. } => kids.iter().filter(|(_, k)| self.seen(k)).all(|(_, k)| self.rolled(k)) } }
    fn page(n: &Node) -> bool { match n { Node::Tabs(g) => g.tabs.iter().any(|t| is_page(t)), Node::Split { kids, .. } => kids.iter().any(|(_, k)| Self::page(k)) } }
    fn least(&self, n: &Node, row: bool) -> f32 {
        if self.rolled(n) { return self.rule.strip }
        match n {
            Node::Tabs(g) => self.rule.scale * match (g.tabs.iter().any(|t| is_page(t)), row) { (true, true) => 320., (true, false) => 200., (_, true) => 170., (_, false) => 84. },
            Node::Split { row: r, kids } => { let v: Vec<f32> = kids.iter().filter(|(_, k)| self.seen(k)).map(|(_, k)| self.least(k, row)).collect(); if *r == row { v.iter().sum::<f32>() + self.rule.gap * v.len().saturating_sub(1) as f32 } else { v.into_iter().fold(0., f32::max) } }
        }
    }
    /// Where each child of a split goes along it: (from, length), None for one with nothing to show. The biggest takes what the window gives and loses;
    /// the rest keep the size they were given, down to the least that is of use.
    fn share(&self, row: bool, kids: &[(f32, Node)], r: R, roll: Option<bool>) -> Vec<Option<(f32, f32)>> {
        let vis: Vec<usize> = (0..kids.len()).filter(|i| self.seen(&kids[*i].1)).collect(); let mut out = vec![None; kids.len()]; if vis.is_empty() { return out }
        let room = (r.along(row) - self.rule.gap * (vis.len() - 1) as f32).max(0.);
        let mut len: Vec<f32> = if roll.is_some() { vec![room / vis.len() as f32; vis.len()] } else {
            let s = self.rule.scale; let least: Vec<f32> = vis.iter().map(|i| self.least(&kids[*i].1, row)).collect(); let fixed: Vec<bool> = vis.iter().map(|i| self.rolled(&kids[*i].1)).collect();
            let mut v: Vec<f32> = vis.iter().enumerate().map(|(n, i)| if fixed[n] { self.rule.strip } else { (kids[*i].0 * s).max(least[n]) }).collect();
            let big = (0..vis.len()).filter(|n| !fixed[*n]).reduce(|a, b| { let (x, y) = (v[a], v[b]); if y > x || (y == x && Self::page(&kids[vis[b]].1)) { b } else { a } });
            if let Some(b) = big {
                v[b] = room - (v.iter().sum::<f32>() - v[b]);
                if v[b] < least[b] { // the others give way, each by what it has over its least
                    let over: f32 = (0..v.len()).filter(|n| *n != b).map(|n| v[n] - least[n]).sum(); let k = if over > 0. { ((least[b] - v[b]) / over).min(1.) } else { 0. };
                    for n in 0..v.len() { if n != b { v[n] -= (v[n] - least[n]) * k; } }
                    v[b] = room - (v.iter().sum::<f32>() - v[b]);
                    if v[b] < least[b] { let sum: f32 = least.iter().sum::<f32>().max(1.); for n in 0..v.len() { v[n] = least[n] * room / sum; } } // not even that fits
                }
            }
            v
        };
        // whole px, the last one ending where the split does
        let (mut at, n) = (0f32, vis.len()); for (j, i) in vis.iter().enumerate() { let to = if j + 1 == n && len.iter().sum::<f32>() > room - 1. { r.along(row) } else { (at + len[j]).round() }; len[j] = (to - at).max(0.); out[*i] = Some((at, len[j])); at = to + self.rule.gap; }
        out
    }
    fn group(&self, g: &Group, path: Vec<usize>, float: Option<usize>, r: R, roll: Option<bool>) -> Option<Placed> {
        let tabs: Vec<String> = g.tabs.iter().filter(|t| (self.there)(t)).cloned().collect(); let on = if tabs.contains(&g.on) { g.on.clone() } else { tabs.first()?.clone() };
        let s = self.rule.strip; let folded = g.folded && float.is_none(); let upright = folded && roll == Some(true);
        let strip = if folded { r } else { R { h: s.min(r.h), ..r } }; let body = if folded { R { h: 0., w: 0., ..r } } else { R { y: r.y + s, h: (r.h - s).max(0.), ..r } };
        Some(Placed { path, float, rect: r, strip, body, tabs, on, folded, upright })
    }
    fn node(&self, n: &Node, path: Vec<usize>, r: R, roll: Option<bool>, out: &mut Plan) {
        match n {
            Node::Tabs(g) => out.groups.extend(self.group(g, path, None, r, roll)),
            Node::Split { row, kids } => {
                let at = self.share(*row, kids, r, roll); let mut last: Option<usize> = None;
                for (i, (_, k)) in kids.iter().enumerate() {
                    let Some((a, len)) = at[i] else { continue }; let rolled = self.rolled(k); let mut p = path.clone(); p.push(i);
                    self.node(k, p, r.part(*row, a, len), if roll.is_some() { roll } else { rolled.then_some(*row) }, out);
                    if rolled { continue }
                    // the edge a person takes hold of is the gap before this one, moving it against the last that is not folded
                    if let (Some(l), None) = (last, roll) { out.bars.push(Bar { path: path.clone(), row: *row, rect: r.part(*row, a - self.rule.gap, self.rule.gap), a: l, b: i }); }
                    last = Some(i);
                }
            }
        }
    }
}

/// The compass over a group and the four marks along the window's edges, as a drag shows them: the square each one is, and what it does.
pub fn guides(plan: &Plan, over: Option<&Placed>, area: R, held: &[String], scale: f32) -> Vec<(R, Target)> {
    let b = 38. * scale; let step = b + 4. * scale;
    let docked_page_count: usize = plan.groups.iter().filter(|g| g.float.is_none()).flat_map(|g| &g.tabs).filter(|t| is_page(t)).count();
    let held_docked_pages: usize = plan.groups.iter().filter(|g| g.float.is_none()).flat_map(|g| &g.tabs).filter(|t| is_page(t) && held.contains(t)).count();
    let last_page = docked_page_count > 0 && held_docked_pages >= docked_page_count;
    let mut out = vec![];
    if let Some(g) = over.filter(|g| !g.folded) {
        if let Some(name) = g.tabs.iter().find(|t| !held.contains(t)).cloned() {
            let (x, y) = g.rect.mid(); let at = |dx: f32, dy: f32| R::new(x + dx * step - b / 2., y + dy * step - b / 2., b, b);
            if !(last_page && g.float.is_some()) { out.push((at(0., 0.), Target::Tab { group: name.clone(), before: None })); }
            if g.float.is_none() { for (dx, dy, side) in [(-1., 0., Side::Left), (1., 0., Side::Right), (0., -1., Side::Top), (0., 1., Side::Bottom)] { out.push((at(dx, dy), Target::Beside { group: name.clone(), side })); } }
        }
    }
    if plan.groups.iter().any(|g| g.tabs.iter().any(|t| !held.contains(t))) {
        let ((x, y), m) = (area.mid(), 10. * scale);
        let edge = [(R::new(area.x + m, y - b / 2., b, b), Side::Left), (R::new(area.x + area.w - m - b, y - b / 2., b, b), Side::Right), (R::new(x - b / 2., area.y + m, b, b), Side::Top), (R::new(x - b / 2., area.y + area.h - m - b, b, b), Side::Bottom)];
        // (a narrow panel along an edge has its compass where the edge's mark would be: the mark gives way a little)
        for (mut r, side) in edge { let hit = |r: &R, out: &Vec<(R, Target)>| out.iter().any(|(o, _)| r.x < o.x + o.w && o.x < r.x + r.w && r.y < o.y + o.h && o.y < r.y + r.h); let mut n = 0; while hit(&r, &out) && n < 6 { if side.row() { r.y -= step } else { r.x -= step } n += 1; } out.push((r, Target::Edge(side))); }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*; use core::prelude::v1::test;
    const A: R = R { x: 0., y: 0., w: 1920., h: 980. }; const RULE: Rule = Rule { scale: 1., gap: 4., strip: 28. };
    fn all(_: &str) -> bool { true }
    fn plan(d: &Dock) -> Plan { d.plan(A, RULE, &all) }
    fn ids(v: &[&str]) -> Vec<String> { v.iter().map(|s| s.to_string()).collect() }
    /// Nothing overlaps, nothing leaves the window, every panel is in one place.
    fn whole(d: &Dock, there: &dyn Fn(&str) -> bool, a: R) {
        let p = d.plan(a, RULE, there); let docked: Vec<&Placed> = p.groups.iter().filter(|g| g.float.is_none()).collect();
        for (i, g) in docked.iter().enumerate() {
            assert!(g.rect.x >= a.x - 0.5 && g.rect.y >= a.y - 0.5 && g.rect.x + g.rect.w <= a.x + a.w + 0.5 && g.rect.y + g.rect.h <= a.y + a.h + 0.5, "{:?} leaves {a:?}", g);
            for o in &docked[i + 1..] { let (x, y) = (g.rect, o.rect); assert!(x.x + x.w <= y.x + 0.5 || y.x + y.w <= x.x + 0.5 || x.y + x.h <= y.y + 0.5 || y.y + y.h <= x.y + 0.5, "{g:?} over {o:?}"); }
        }
        let mut seen = BTreeSet::new(); for t in p.groups.iter().flat_map(|g| &g.tabs) { assert!(seen.insert(t.clone()), "{t} twice"); } assert!(seen.iter().any(|t| is_page(t)), "no page: {d:?}");
    }
    const BOARD: &str = "view:board";
    #[test] fn every_layout_fills_the_window_and_the_agent_one_gives_it_to_the_agent() {
        for (n, _) in Dock::LAYOUTS { for a in [A, R::new(0., 70., 900., 560.), R::new(0., 0., 3840., 2000.), R::new(0., 0., 300., 200.)] { whole(&Dock::layout(n), &all, a); whole(&Dock::layout(n), &|t| t != "layers" && t != "inspector", a); } }
        let area = |d: &Dock, id: &str| { let r = plan(d).body(id).unwrap(); r.w * r.h };
        for n in ["agent", "classic"] { let d = Dock::layout(n); assert!(area(&d, "thread") > area(&d, BOARD), "{n}"); } let d = Dock::layout(""); assert!(area(&d, BOARD) > 4. * area(&d, "thread"));
    }
    #[test] fn the_biggest_part_takes_what_the_window_gives_and_the_rest_stay() {
        let d = Dock::layout("workbench"); let w = |a: f32, id: &str| d.plan(R { w: a, ..A }, RULE, &all).body(id).unwrap().w;
        assert_eq!(w(1920., "thread"), w(1500., "thread")); assert!((w(1920., BOARD) - w(1500., BOARD) - 420.).abs() < 1.5); assert!(w(820., BOARD) >= 319. && w(820., "thread") < 372.);
    }
    #[test] fn a_panel_with_nothing_to_show_gives_its_room_away() {
        let d = Dock::layout("workbench"); let p = d.plan(A, RULE, &|t| !matches!(t, "layers" | "projects" | "outline")); assert!(p.of("layers").is_none()); assert_eq!(p.of(BOARD).unwrap().rect.x, 0.);
        let p = d.plan(A, RULE, &|t| t != "layers"); assert_eq!(p.of("projects").unwrap().on, "projects", "the next tab stands in for one that is not there"); assert_eq!(d.group("layers").unwrap().on, "layers", "and the choice is kept");
    }
    #[test] fn the_agent_can_be_dropped_anywhere() {
        let base = Dock::layout("workbench"); let t = ids(&["thread"]);
        for to in [Target::Tab { group: BOARD.into(), before: None }, Target::Tab { group: "layers".into(), before: Some("projects".into()) }, Target::Beside { group: BOARD.into(), side: Side::Left }, Target::Beside { group: "outline".into(), side: Side::Top }, Target::Beside { group: "checks".into(), side: Side::Right }, Target::Edge(Side::Bottom), Target::Edge(Side::Left), Target::Float(300., 200.)] {
            let mut d = base.clone(); assert!(d.drop_at(&t, "thread", &to, &plan(&d), A, 1.), "{to:?}"); whole(&d, &all, A); assert!(plan(&d).body("thread").is_some(), "{to:?}: on show"); assert_eq!(Dock::read(&d.text()), d, "{to:?}: kept");
        }
        let mut d = base.clone(); d.drop_at(&t, "thread", &Target::Edge(Side::Left), &plan(&d), A, 1.); let r = plan(&d).of("thread").unwrap().rect; assert_eq!((r.x, r.h), (0., 980.));
        let mut d = base.clone(); d.drop_at(&t, "thread", &Target::Tab { group: "layers".into(), before: Some("projects".into()) }, &plan(&d), A, 1.); assert_eq!(d.group("thread").unwrap().tabs, ["layers", "thread", "projects"]);
    }
    #[test] fn untethered_view_tabs_can_split_tab_float_close_and_migrate_legacy_page() {
        // Legacy saved layouts holding `"page"` expand in-place into real `PAGES` tabs.
        let legacy = r#"{"root":{"tabs":{"tabs":["page","render"],"on":"page"}}}"#;
        let migrated = Dock::read(legacy);
        let g = migrated.group(BOARD).expect("migrated view:board");
        assert!(g.has("view:schematic") && g.has("view:files") && g.has("render"));
        assert!(!g.has(PAGE));
        // Dragging `view:3d` beside `view:board` splits them into two live groups.
        let mut d = Dock::layout("workbench");
        let p = plan(&d);
        assert!(d.drop_at(&ids(&["view:3d"]), "view:3d", &Target::Beside { group: BOARD.into(), side: Side::Right }, &p, A, 1.));
        let p = plan(&d);
        assert!(p.body(BOARD).is_some() && p.body("view:3d").is_some());
        assert!(p.body("view:3d").unwrap().x > p.body(BOARD).unwrap().x);
        // Dragging `view:files` into `projects` or floating `view:browser` works independently.
        assert!(d.drop_at(&ids(&["view:files"]), "view:files", &Target::Tab { group: "projects".into(), before: None }, &p, A, 1.));
        assert!(d.group("projects").unwrap().has("view:files"));
        let p = plan(&d);
        assert!(d.drop_at(&ids(&["view:browser"]), "view:browser", &Target::Float(240., 180.), &p, A, 1.));
        assert!(d.floats.iter().any(|f| f.group.has("view:browser")));
        // Closing `view:diff` removes it and `show` puts it back.
        d.close("view:diff", &plan(&d), 1.);
        assert!(!d.holds("view:diff"));
        let p = plan(&d);
        d.show("view:diff", &p, A, 1.);
        assert!(d.holds("view:diff"));
        whole(&d, &all, A);
    }
    #[test] fn what_cannot_be_does_nothing() {
        let base = Dock::layout("workbench"); let mut d = base.clone(); let p = plan(&d);
        for side in [Side::Left, Side::Bottom] { assert!(!d.drop_at(&ids(&["thread"]), "thread", &Target::Beside { group: "thread".into(), side }, &p, A, 1.), "beside itself"); }
        assert!(!d.drop_at(&ids(&["thread"]), "thread", &Target::Tab { group: "thread".into(), before: None }, &p, A, 1.));
        let all_pages: Vec<String> = PAGES.iter().map(|s| s.to_string()).collect();
        assert!(!d.drop_at(&all_pages, BOARD, &Target::Float(1., 1.), &p, A, 1.), "cannot float away all docked design views");
        d.fold(BOARD, true); assert_eq!(d, base);
        d.drop_at(&ids(&["thread"]), "thread", &Target::Float(300., 200.), &p, A, 1.); let p = plan(&d);
        assert!(!d.drop_at(&all_pages, BOARD, &Target::Tab { group: "thread".into(), before: None }, &p, A, 1.));
        assert!(!d.drop_at(&ids(&["bom"]), "bom", &Target::Beside { group: "thread".into(), side: Side::Left }, &p, A, 1.));
    }
    #[test] fn one_tab_can_leave_its_group_for_the_side_of_it() {
        let mut d = Dock::layout("workbench"); d.fold("bom", false); let p = plan(&d); assert!(d.drop_at(&ids(&["bom"]), "bom", &Target::Beside { group: "bom".into(), side: Side::Right }, &p, A, 1.));
        let p = plan(&d); let (a, b) = (p.of("checks").unwrap().rect, p.of("bom").unwrap().rect); assert_eq!((a.y, a.h), (b.y, b.h)); assert!(b.x > a.x && (a.w - b.w).abs() < 6., "{a:?} {b:?}"); whole(&d, &all, A);
    }
    #[test] fn a_closed_panel_comes_back_where_it_was() {
        for id in ["thread", "inspector", "outline", "layers", "bom", "terminal"] {
            let mut d = Dock::layout("workbench"); let before = plan(&d); let was = before.of(id).unwrap().rect; d.close(id, &plan(&d), 1.); assert!(!d.holds(id)); whole(&d, &all, A);
            let mut d = Dock::read(&d.text()); let p = plan(&d); d.show(id, &p, A, 1.); let now = plan(&d); let r = now.of(id).unwrap(); assert_eq!(r.on, id); assert!(!r.folded);
            if !LOW.contains(&id) { assert!((r.rect.x - was.x).abs() < 3. && (r.rect.y - was.y).abs() < 5. && (r.rect.w - was.w).abs() < 3. && (r.rect.h - was.h).abs() < 5., "{id}: {was:?} -> {:?}", r.rect); }
        }
        // a big one is as big again, whatever is folded beside it
        let mut d = Dock::layout("agent"); d.fold("projects", true); let was = plan(&d).of("thread").unwrap().rect; d.close("thread", &plan(&d), 1.); let p = plan(&d); d.show("thread", &p, A, 1.); assert_eq!(plan(&d).of("thread").unwrap().rect, was);
        // the whole right side closed, one after the other: it is the right side again, not a part of the page's column
        let mut d = Dock::layout("workbench"); d.close("inspector", &plan(&d), 1.); d.close("thread", &plan(&d), 1.); let p = plan(&d); d.show("thread", &p, A, 1.); assert_eq!(plan(&d).of("thread").unwrap().rect.h, 980.);
    }
    #[test] fn folded_groups_are_strips_and_the_page_takes_the_room() {
        let mut d = Dock::layout("workbench"); let w = plan(&d).body(BOARD).unwrap().w; for id in ["layers", "outline", "thread", "inspector"] { d.fold(id, true); }
        let p = plan(&d); let l = p.of("layers").unwrap(); assert!(l.folded && l.upright && l.rect.w == 28. && l.body.h == 0.); assert!(p.body(BOARD).unwrap().w > w + 550.); whole(&d, &all, A);
        let c = p.of("checks").unwrap(); assert!(c.folded && !c.upright && c.rect.h == 28.); d.show("layers", &p, A, 1.); assert!(plan(&d).body("layers").is_some());
        let mut d = Dock::layout("workbench"); d.fold("inspector", true); let p = plan(&d); assert!(!p.of("inspector").unwrap().upright && p.of("inspector").unwrap().rect.h == 28., "over another panel it lies flat");
    }
    #[test] fn an_edge_moves_its_two_neighbours_and_stops_at_their_least() {
        let mut d = Dock::layout("workbench"); let p = plan(&d); let bar = p.bars.iter().find(|b| b.path.is_empty() && b.b == 2).unwrap().clone(); let from = d.sizes(&bar.path, A, RULE, &all);
        d.slide(&bar, &from, -700., RULE, &all); let q = plan(&d); assert!((q.body("thread").unwrap().w - p.body("thread").unwrap().w - 700.).abs() < 2.); assert_eq!(q.of("layers").unwrap().rect.w, p.of("layers").unwrap().rect.w);
        d.slide(&bar, &from, -5000., RULE, &all); let q = plan(&d); assert!((q.body(BOARD).unwrap().w - 320.).abs() < 2.); assert!(q.body("thread").unwrap().w > 1000., "the agent can be the biggest"); whole(&d, &all, A);
        d.even(&bar, &from, RULE, &all); let q = plan(&d); assert!((q.body("thread").unwrap().w - q.body(BOARD).unwrap().w).abs() < 3.);
        assert!(!p.bars.iter().any(|b| b.path == [1]), "nothing to drag over a folded strip");
    }
    #[test] fn one_panel_fills_the_window_until_another_is_asked_for() {
        let mut d = Dock::layout("workbench"); d.fill("thread"); let p = plan(&d); assert_eq!(p.groups.len(), 1); assert_eq!(p.groups[0].rect, A); assert!(p.body(BOARD).is_none());
        d.show("layers", &p, A, 1.); assert!(d.max.is_none()); d.fill("checks"); assert!(plan(&d).body("checks").is_some()); d.show("bom", &p, A, 1.); assert_eq!(d.max.as_deref(), Some("bom")); d.fill("bom"); assert!(d.max.is_none());
    }
    #[test] fn a_layout_that_is_broken_is_the_default_one() {
        let base = Dock::layout(""); for t in ["", "{}", "null", r#"{"root":{"tabs":{"tabs":["thread"]}}}"#, r#"{"root":{"tabs":{"tabs":["page"]}},"floats":[{"at":[0,0,1,1],"group":{"tabs":["page"]}}]}x"#] { assert_eq!(Dock::read(t), base, "{t}"); }
        let d = Dock::read(r#"{"root":{"split":{"row":true,"kids":[[10,{"tabs":{"tabs":["page","page"],"on":"gone"}}],[10,{"tabs":{"tabs":["page"]}}]]}}}"#); assert_eq!(d.root, tabs(&PAGES));
    }
    #[test] fn a_new_panel_of_the_hub_joins_the_bottom_ones() { let mut d = Dock::layout(""); d.meet("cost"); assert!(d.group("checks").unwrap().has("cost") && d.group("cost").unwrap().folded); d.close("cost", &plan(&d), 1.); d.meet("cost"); assert!(!d.holds("cost"), "closed is closed"); }
    #[test] fn the_guides_do_what_they_say_and_never_lie_on_each_other() {
        let d = Dock::layout("workbench"); let p = plan(&d); let held = ids(&["thread"]);
        for id in [BOARD, "layers", "outline", "inspector"] { let g = guides(&p, p.of(id), A, &held, 1.); assert_eq!(g.len(), 9, "{id}");
            for (i, (a, t)) in g.iter().enumerate() { for (b, _) in &g[i + 1..] { assert!(a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y, "{id}: {a:?} {b:?}"); } let mut e = d.clone(); assert!(e.drop_at(&held, "thread", t, &p, A, 1.), "{id} {t:?}"); } }
        assert_eq!(guides(&p, p.of("thread"), A, &held, 1.).len(), 4, "over itself: only the window's edges"); assert_eq!(guides(&p, p.of("checks"), A, &held, 1.).len(), 4, "a folded strip has no room for one");
    }
    /// Thousands of drops, closes, folds and drags in a row leave a whole layout every time.
    #[test] fn nothing_a_person_does_breaks_it() {
        let mut seed = 7u64; let mut r = move |n: usize| { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed % n as u64) as usize };
        let all_ids = [BOARD, "view:schematic", "view:3d", "view:files", "layers", "outline", "projects", "thread", "inspector", "checks", "bom", "plan", "fab", "life", "terminal"]; let sides = [Side::Left, Side::Right, Side::Top, Side::Bottom];
        let mut d = Dock::layout("");
        for n in 0..6000 {
            let (id, g) = (all_ids[r(all_ids.len())], all_ids[r(all_ids.len())].to_string()); let p = plan(&d);
            match r(9) {
                0 => d.close(id, &plan(&d), 1.), 1 => d.show(id, &p, A, 1.), 2 => d.fold(id, r(2) == 0), 3 => { d.fill(id); if r(3) > 0 { d.max = None } }
                4 => if !p.bars.is_empty() { let b = p.bars[r(p.bars.len())].clone(); let f = d.sizes(&b.path, A, RULE, &all); d.slide(&b, &f, r(900) as f32 - 450., RULE, &all) }
                k => if d.holds(id) { let held = if k == 5 { d.group(id).unwrap().tabs.clone() } else { ids(&[id]) }; let t = match r(4) { 0 => Target::Tab { group: g, before: Some(all_ids[r(all_ids.len())].into()) }, 1 => Target::Beside { group: g, side: sides[r(4)] }, 2 => Target::Edge(sides[r(4)]), _ => Target::Float(r(2000) as f32, r(1000) as f32) }; d.drop_at(&held, id, &t, &p, A, 1.); }
            }
            if d.max.is_none() { whole(&d, &all, A); } if n % 50 == 0 { let mut e = d.clone(); e.max = None; assert_eq!(Dock::read(&d.text()), e, "step {n}"); }
        }
    }
}
