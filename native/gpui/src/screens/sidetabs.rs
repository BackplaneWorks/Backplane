//! The sidebar's tabs and its crew. Three worded tabs sit under the search row, each with its count (the hub's `sideTabs`): Focus (whose move
//! it is: the person's, the agents', the world's, what finished, what is idle), Projects (the places) and Crew (Bub, the bots, the rooms).
//! The hub says which tab a section is under (`tab`) and counts them; which tab is on show is this window's own. A search lists every
//! section whatever the tab. The crew has no band over the list any more: its tab lists it with words, and the top bar's crew pill
//! (screens/crewbar.rs) keeps Bub and whoever asks or works in sight from every tab.
use crate::i18n::trs;
use crate::script::{Ctl, CtlEntry};
use crate::ui::{bot_tag_tip, bot_tag_tone, ic, tag_label, with_rect, TagTone};
use crate::{art, hub::Command, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};

/// The left edge every row's content starts on (heads, dots, cats, tabs): one gutter down the whole sidebar.
pub const GUTTER: f32 = 12.;
/// A one-line row, a two-line row's first step, a section head and the tabs' row, at scale 1.
pub const ROW: f32 = 28.;
pub const HEAD: f32 = 24.;
pub const TABS: f32 = 30.;

/// The tab a section is under: the hub's `tab`, else (an older hub) by its id, as present/sections.rs `tab_of` has it.
pub fn tab_of(s: &Value) -> &'static str {
    match s["tab"].as_str() { Some("focus") => return "focus", Some("projects") => return "projects", _ => {} }
    match s["id"].as_str().unwrap_or("") { "bub" => "", "needs" | "running" | "waiting" | "recent" | "agenda" | "stale" => "focus", _ => "projects" }
}
/// The tabs to draw: the hub's `sideTabs`; an older hub's are counted here from its sections (none: Projects and Crew alone).
pub fn tabs_of(data: &Value) -> Vec<Value> {
    if let Some(t) = data["sideTabs"].as_array().filter(|t| !t.is_empty()) { return t.clone() }
    let asks = data["bots"].as_array().into_iter().flatten().filter(|b| bot_tag_tone(b["mood"].as_str().unwrap_or("")) == TagTone::Wants).count();
    /* i18n-ok: the hub's words, drawn through trs */ let crew = json!({"id":"crew","title":"Crew","count":asks,"tone":if asks > 0 { "bad" } else { "" }});
    let Some(secs) = data["sections"].as_array() else { return vec![/* i18n-ok: the hub's word, drawn through trs */ json!({"id":"projects","title":"Projects","count":data["projects"].as_array().map_or(0, |p| p.len()),"tone":""}), crew] };
    let n = |id: &str| secs.iter().find(|s| s["id"] == id).map_or(0, |s| s["count"].as_u64().unwrap_or(0));
    let (needs, running) = (n("needs"), n("running"));
    let projects: u64 = secs.iter().filter(|s| s["kind"] == "projects").map(|s| s["count"].as_u64().unwrap_or(0)).sum();
    /* i18n-ok: the hub's words, drawn through trs */ vec![json!({"id":"focus","title":"Focus","count":if needs > 0 { needs } else { running },"tone":if needs > 0 { "bad" } else if running > 0 { "run" } else { "" }}),
        /* i18n-ok: the hub's word, drawn through trs */ json!({"id":"projects","title":"Projects","count":projects,"tone":""}), crew]
}
/// The tab on show: the one the person pressed while the hub still has it, else Focus when present (position never hijacks launch), else the first.
pub fn current(data: &Value, picked: &str) -> String {
    let tabs = tabs_of(data);
    if tabs.iter().any(|t| t["id"] == picked) { return picked.to_string() }
    if tabs.iter().any(|t| t["id"] == "focus") { return "focus".to_string() }
    tabs.first().map(|t| string(t, "id")).unwrap_or_default()
}
/// Move tab `from` onto `to`'s slot in `order`; returns the comma-separated new order for `tabs-order`, or None if unchanged.
pub fn reorder_tabs(order: &[String], from: &str, to: &str) -> Option<String> {
    if from == to { return None }
    let fi = order.iter().position(|x| x == from)?;
    let ti = order.iter().position(|x| x == to)?;
    let mut next = order.to_vec();
    let item = next.remove(fi);
    next.insert(ti, item);
    Some(next.join(","))
}
#[derive(Clone)]
struct DragTab { id: String, label: String, light: bool }
struct TabGhost { label: String, light: bool }
impl Render for TabGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let c = |n: &str| theme::color(self.light, n);
        div().px_2().py_1().bg(c("panel")).border_1().border_color(c("accent")).text_size(px(12.)).text_color(c("text")).child(self.label.clone())
    }
}
/// Whether a section's rows are drawn: it is under the tab on show, or a search is on (every hit is listed where it is).
pub fn shows(s: &Value, tab: &str, searching: bool) -> bool { searching || tab_of(s) == tab }

/// The colour of a bot's status words by its mood.
pub(crate) fn note_token(mood: &str) -> &'static str { match bot_tag_tone(mood) { TagTone::Wants => "bad", TagTone::Busy => "accent", _ => "faint" } }

/// Whether a bot currently needs the person's attention (approval/question or failure, matching the hub's `wants` mood).
pub fn bot_needs_attention(mood: &str) -> bool { bot_tag_tone(mood) == TagTone::Wants }

/// Gentle "needs you" cat hop: ~2.5 px soft upward bounce over the first 45% of a calm 1.6 s cycle, resting quietly the rest of the cycle.
pub const BOUNCE_CYCLE_MS: f32 = 1600.0;
pub const BOUNCE_HOP_FRAC: f32 = 0.45;
pub const BOUNCE_AMPLITUDE_PX: f32 = 2.5;
pub fn bounce_dy(elapsed: std::time::Duration) -> f32 {
    let ms = elapsed.as_secs_f32() * 1000.0;
    let phase = ((ms % BOUNCE_CYCLE_MS) + BOUNCE_CYCLE_MS) % BOUNCE_CYCLE_MS / BOUNCE_CYCLE_MS;
    if phase < BOUNCE_HOP_FRAC {
        -BOUNCE_AMPLITUDE_PX * (std::f32::consts::PI * (phase / BOUNCE_HOP_FRAC)).sin()
    } else {
        0.0
    }
}

/// Self-contained GPUI view for a bouncing cat avatar when a bot needs attention.
/// Ticks at `art::CAT_STEP` by notifying ONLY itself (like `WorkingPulse`), so the sidebar and timeline never rebuild or re-layout.
/// Dropped immediately (0% idle CPU, zero timers) when no bot needs attention.
pub struct BounceCat {
    pub rig: Option<std::sync::Arc<art::Rig>>,
    pub mood: String,
    pub size: f32,
    pub started: std::time::Instant,
    pub name: String,
    pub active: bool,
    ticking: bool,
}
impl BounceCat {
    pub fn new(rig: Option<std::sync::Arc<art::Rig>>, mood: String, size: f32, started: std::time::Instant, name: String) -> Self {
        Self { rig, mood, size, started, name, active: true, ticking: false }
    }
}
impl Render for BounceCat {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.active && !self.ticking {
            self.ticking = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(art::CAT_STEP).await;
                let _ = this.update(cx, |this, cx| {
                    this.ticking = false;
                    if this.active { cx.notify(); }
                });
            }).detach();
        }
        let dy = if self.active { bounce_dy(self.started.elapsed()) } else { 0.0 };
        art::cat_with_dy(self.rig.clone(), &self.mood, self.size, self.started, self.name.clone(), dy)
    }
}

/// Renders a bot's cat: an isolated `BounceCat` entity when the bot needs attention (0% idle CPU when calm), or a plain `art::cat` otherwise.
pub(crate) fn bot_cat(
    bounces: &mut std::collections::HashMap<String, Entity<BounceCat>>,
    bounce_keys: &mut std::collections::HashSet<String>,
    cx: &mut Context<Backplane>,
    slot: &str,
    rig: Option<std::sync::Arc<art::Rig>>,
    id: &str,
    mood: &str,
    size: f32,
    started: std::time::Instant,
    rect_name: String,
) -> AnyElement {
    if !bot_needs_attention(mood) {
        return art::cat(rig, mood, size, started, rect_name);
    }
    let key = format!("{slot}:{id}");
    bounce_keys.insert(key.clone());
    if let Some(existing) = bounces.get(&key).cloned() {
        existing.update(cx, |v, _| {
            v.rig = rig;
            v.mood = mood.to_string();
            v.size = size;
            v.name = rect_name;
            v.active = true;
        });
        existing.into_any_element()
    } else {
        let ent = cx.new(|_| BounceCat::new(rig, mood.to_string(), size, std::time::Instant::now(), rect_name));
        bounces.insert(key, ent.clone());
        ent.into_any_element()
    }
}

/// A small head of the crew's lists: its title and count, and a worded + at its end.
fn crew_head(cx: &mut Context<Backplane>, light: bool, title: &str, n: usize, add_id: &'static str, add: &str, action: &'static str) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    div().flex().items_center().h(crate::scale::tpx(HEAD)).mt(px(6.)).pl(px(GUTTER)).pr(px(GUTTER)).gap_2().text_size(crate::scale::tpx(11.)).text_color(c("faint"))
        .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(format!("{} {n}", trs(title).to_uppercase())))
        .child(with_rect(div().id(add_id), move || add_id.to_string()).flex().items_center().gap(px(3.)).h(px(20.)).px(px(4.)).cursor_pointer().text_color(c("dim")).hover(|s| s.text_color(c("text")).bg(c("raise")))
            .child(ic(light, "plus", 12., "dim")).child(trs(add))
            .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action(action.into(), String::new())); cx.notify(); }))).into_any_element()
}

/// What the sidebar draws of the tabs and the crew: the tabs' row and the Crew tab's rows.
pub struct Crew { pub tabs: AnyElement, pub rows: Vec<AnyElement> }

/// A bot as the crew's views draw it, copied out of the hub's `bots` so the cats' cache can be filled.
pub(crate) struct CrewBot { pub name: String, pub mood: String, pub note: String, pub id: String, pub sel: bool, pub uber: bool, pub about: String, pub mark: Value, pub menu: Value, pub rig: Option<std::sync::Arc<art::Rig>> }

impl Backplane {
    /// The tab on show (`sidetabs::current`).
    pub(crate) fn side_tab(&self) -> String { current(&self.data, if self.screens.side_tab.is_empty() { &self.local.side_tab } else { &self.screens.side_tab }) }
    /// A press on a tab: that tab, at once and from its top. A search on lists every section whatever the tab (its results), so a tab
    /// pressed then ends the search first: before this the press changed nothing that could be seen ("the tabs seem to not do anything",
    /// 2026-12-03, with "fast" left in the search box). Only the sidebar's part is drawn again (part.rs), not the thread and the viewer.
    pub(crate) fn pick_side_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        let searching = !crate::screens::projects::query(&self.data).is_empty();
        self.screens.side_tab = id.to_string();
        if self.local.side_tab != id { self.local.side_tab = id.to_string(); self.local.save(); }
        self.screens.side_scroll.set_offset(point(px(0.), px(0.)));
        if searching {
            // the box empties (its observer sends the empty query) and the list stops being the search's now, before the hub answers
            if let Some(input) = self.screens.projects.search.clone() { input.update(cx, |i, cx| i.set(String::new(), cx)); }
            if self.data["search"].is_object() { self.data["search"]["query"] = json!(""); }
            cx.notify();
        } else if !self.screens.parts.notify(Backplane::sidebar_part, cx) { cx.notify(); }
    }
    /// The hub's bots in its order, each with its cat's rig.
    pub(crate) fn crew_bots(&mut self) -> Vec<CrewBot> {
        let mut bots = vec![];
        for b in self.data["bots"].as_array().cloned().unwrap_or_default() {
            let (mood, look, color) = (string(&b, "mood"), b["look"].as_u64().unwrap_or(0), string(&b, "color"));
            let rig = self.cats.rig(look, &mood, &color);
            bots.push(CrewBot { name: string(&b, "name"), note: string(&b, "note"), id: string(&b, "id"), sel: b["sel"] == true, uber: b["uber"] == true, about: string(&b, "about"), mark: b["mark"].clone(), menu: b["menu"].clone(), mood, rig });
        }
        bots
    }
    pub(crate) fn side_crew(&mut self, cx: &mut Context<Self>, light: bool, ctl: &mut Vec<CtlEntry>) -> Crew {
        let c = |n: &str| theme::color(light, n);
        let tab = self.side_tab();
        let started = self.started;
        // the tabs: words and their counts on one row, the one on show underlined in the accent
        // while a search is on, the list is its results under no tab: none is drawn as the one on show
        let searching = !crate::screens::projects::query(&self.data).is_empty();
        let mut bar = div().id("side-tabs").flex_none().flex().items_center().h(crate::scale::tpx(TABS)).px(px(GUTTER - 6.)).gap(px(2.)).border_b_1().border_color(c("line"));
        for t in tabs_of(&self.data) {
            let (id, title, n, tone) = (string(&t, "id"), string(&t, "title"), t["count"].as_u64().unwrap_or(0), string(&t, "tone"));
            let on = id == tab && !searching;
            /* i18n-ok: a ctl id the drivers press */ ctl.push(CtlEntry { id: format!("side-tab:{id}"), label: title.clone(), ctl: Ctl::SideTab(id.clone()) });
            let count_col = match tone.as_str() { "bad" => c("bad"), "run" => c("accent"), _ => c("faint") };
            let (accent, raise) = (c("accent"), c("raise"));
            let (drag_id, drag_lbl, over_id, drop_id) = (id.clone(), trs(&title), id.clone(), id.clone());
            bar = bar.child(with_rect(div().id(SharedString::from(format!("side-tab-{id}"))), { let id = id.clone(); move || format!("side-tab:{id}") })
                .h_full().px(px(6.)).flex().items_center().gap(px(6.)).cursor_pointer().text_size(crate::scale::tpx(12.))
                .border_b_2().border_color(if on { accent } else { transparent_black().into() }).text_color(if on { c("text") } else { c("dim") }).when(on, |d| d.font_weight(FontWeight::BOLD))
                .hover(|s| s.text_color(c("text")))
                .child(trs(&title))
                .children((n > 0).then(|| div().text_size(crate::scale::tpx(11.)).text_color(count_col).child(n.to_string())))
                .on_drag(DragTab { id: drag_id, label: drag_lbl, light }, |d, _, _, cx| { let (label, light) = (d.label.clone(), d.light); cx.new(|_| TabGhost { label, light }) })
                .drag_over::<DragTab>(move |s, d: &DragTab, _, _| if d.id != over_id { s.border_l_2().border_color(accent).bg(raise) } else { s })
                .on_drop(cx.listener(move |this, d: &DragTab, _, cx| {
                    let cur: Vec<String> = tabs_of(&this.data).iter().map(|t| string(t, "id")).collect();
                    if let Some(next) = reorder_tabs(&cur, &d.id, &drop_id) { this.go("tabs-order", next, cx); }
                }))
                // on the press itself (the button's down), not its release: the tab changes the moment it is pressed
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| { this.pick_side_tab(&id, cx); })));
        }
        // the bots, copied out so the cats' cache can be filled
        let bots = self.crew_bots();
        let names: Vec<String> = bots.iter().filter(|b| !b.uber).map(|b| b.name.clone()).collect();
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let cat_name = |n: &str| if art::rects_on() { format!("cat:{n}") } else { String::new() };
        for b in &bots { ctl.push(CtlEntry { id: format!("bot:{}", b.name), label: b.name.clone(), ctl: Ctl::Node("bot".into(), b.id.clone()) }); }
        /* i18n-ok: ui: ids the drivers press */ ctl.push(CtlEntry { id: "ui:New bot".into(), label: "New bot".into(), ctl: Ctl::Node("bot-new".into(), String::new()) });
        /* i18n-ok: ui: ids the drivers press */ ctl.push(CtlEntry { id: "ui:New room".into(), label: "New room".into(), ctl: Ctl::Node("room-new".into(), String::new()) });
        for r in self.data["rooms"].as_array().into_iter().flatten() { ctl.push(CtlEntry { id: format!("room:{}", string(r, "name")), label: string(r, "name"), ctl: Ctl::Node("room".into(), string(r, "id")) }); }
        let in_crew = tab == "crew";
        let mut bounce_keys: std::collections::HashSet<String> = std::collections::HashSet::new();
        // the Crew tab: Bub, then every bot on a line of its own (its cat, its name, how it is in words), then the rooms
        let mut rows: Vec<AnyElement> = vec![];
        if in_crew {
            for b in bots.iter().filter(|b| b.uber) {
                let bid = b.id.clone(); let name = b.name.clone();
                let cat = bot_cat(&mut self.screens.crew_bounces, &mut bounce_keys, cx, "tab", b.rig.clone(), &b.id, &b.mood, 34., started, cat_name(&b.name));
                rows.push(with_rect(div().id(SharedString::from(format!("bot-{}", b.id))), move || format!("bot:{name}")).flex().items_center().gap(px(10.)).mt(px(6.)).pl(px(GUTTER - 2.)).pr(px(GUTTER)).h(px(48.))
                    .border_l_2().border_color(if b.sel { c("accent") } else { transparent_black().into() }).cursor_pointer().when(b.sel, |d| d.bg(c("raise"))).hover(|s| s.bg(c("raise")))
                    .on_click(cx.listener(move |this, _, _, cx| this.go("bot", bid.clone(), cx)))
                    .child(cat)
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(1.))
                        .child(div().text_size(crate::scale::tpx(13.)).whitespace_nowrap().child(b.name.clone()))
                        .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(11.)).text_color(c(note_token(&b.mood))).child(trs(&b.note))))
                    .children(crate::screens::badge::machine_mark(light, &b.mark, false, &b.id)).into_any_element());
            }
            /* i18n-ok: words drawn through trs */ rows.push(crew_head(cx, light, "Bots", names.len(), "ui:New bot", "New bot", "bot-new"));
            for b in bots.iter().filter(|b| !b.uber) {
                let (bid, name, menu) = (b.id.clone(), b.name.clone(), b.menu.clone());
                let cat = bot_cat(&mut self.screens.crew_bounces, &mut bounce_keys, cx, "tab", b.rig.clone(), &b.id, &b.mood, 22., started, cat_name(&b.name));
                rows.push(with_rect(div().id(SharedString::from(format!("bot-{}", b.id))), move || format!("bot:{name}")).flex().items_center().gap(px(8.)).pl(px(GUTTER - 2.)).pr(px(GUTTER)).h(crate::scale::tpx(32.))
                    .border_l_2().border_color(if b.sel { c("accent") } else { transparent_black().into() }).cursor_pointer().when(b.sel, |d| d.bg(c("raise"))).hover(|s| s.bg(c("raise")))
                    .tooltip(crate::keys::tip_raw(&bot_tag_tip(&b.name, &trs(&b.note), &b.about), "", light))
                    .on_click(cx.listener(move |this, _, _, cx| this.go("bot", bid.clone(), cx)))
                    .when(menu.as_array().map_or(false, |m| !m.is_empty()), |d| d.on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| { let items = crate::screens::ctxmenu::section_items(&menu); if !items.is_empty() { this.ctx_open(e.position, items, cx); } })))
                    .child(div().flex_none().child(cat))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(13.)).child(tag_label(&b.name, &name_refs)))
                    .child(div().flex_shrink_0().max_w(px(110.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(11.)).text_color(c(note_token(&b.mood))).child(trs(&b.note)))
                    .children(crate::screens::badge::machine_mark(light, &b.mark, false, &b.id)).into_any_element());
            }
            let rooms: Vec<Value> = self.data["rooms"].as_array().cloned().unwrap_or_default();
            /* i18n-ok: words drawn through trs */ rows.push(crew_head(cx, light, "Rooms", rooms.len(), "ui:New room", "New room", "room-new"));
            for r in &rooms {
                let (rid, rname, sel, menu) = (string(r, "id"), string(r, "name"), r["sel"] == true, r["menu"].clone());
                let (rid2, rname2) = (rid.clone(), rname.clone());
                rows.push(with_rect(div().id(SharedString::from(format!("room-{rid}"))), move || format!("room:{rname2}")).flex().items_center().gap(px(8.)).pl(px(GUTTER - 2.)).pr(px(GUTTER)).h(crate::scale::tpx(ROW))
                    .border_l_2().border_color(if sel { c("accent") } else { transparent_black().into() }).cursor_pointer().when(sel, |d| d.bg(c("raise"))).hover(|s| s.bg(c("raise")))
                    .on_click(cx.listener(move |this, _, _, cx| this.go("room", rid2.clone(), cx)))
                    .when(menu.as_array().map_or(false, |m| !m.is_empty()), |d| d.on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| { let items = crate::screens::ctxmenu::section_items(&menu); if !items.is_empty() { this.ctx_open(e.position, items, cx); } })))
                    .child(div().flex_none().w(px(22.)).flex().justify_center().text_color(c("faint")).child("#"))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(13.)).child(rname))
                    .child(div().flex_shrink_0().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(crate::i18n::tf("room.members.count", &[("n", r["members"].as_u64().unwrap_or(0).into())])))
                    .children(crate::screens::badge::machine_mark(light, &r["mark"], false, &rid)).into_any_element());
            }
        }
        // Stop and drop any BounceCat entities whose bot no longer needs attention (0% idle CPU, zero timers)
        self.screens.crew_bounces.retain(|k, ent| {
            if bounce_keys.contains(k) { true } else { ent.update(cx, |v, _| { v.active = false; }); false }
        });
        Crew { tabs: bar.into_any_element(), rows }
    }
}

#[cfg(test)]
mod tests {
    use super::*; use core::prelude::v1::test;
    #[test] fn a_section_is_under_the_hubs_tab_and_an_older_hubs_by_its_id() {
        assert_eq!(tab_of(&json!({"id":"all","tab":"focus"})), "focus", "the hub says");
        for id in ["needs", "running", "waiting", "recent", "agenda", "stale"] { assert_eq!(tab_of(&json!({"id":id})), "focus", "{id}"); }
        for id in ["pinned", "active", "all", "quiet", "chats", "group:g"] { assert_eq!(tab_of(&json!({"id":id})), "projects", "{id}"); }
        assert_eq!(tab_of(&json!({"id":"bub"})), "");
        let s = json!({"id":"quiet"});
        assert!(shows(&s, "projects", false) && !shows(&s, "focus", false) && shows(&s, "focus", true), "a search lists every section");
    }
    #[test] fn the_tabs_are_the_hubs_and_the_one_on_show_is_the_persons_while_it_is_there() {
        let hub = json!({"sideTabs":[{"id":"focus","title":"Focus","count":7,"tone":"bad"},{"id":"projects","title":"Projects","count":41,"tone":""},{"id":"crew","title":"Crew","count":0,"tone":""}]});
        assert_eq!(tabs_of(&hub).len(), 3); assert_eq!(tabs_of(&hub)[0]["count"], 7);
        assert_eq!(current(&hub, ""), "focus"); assert_eq!(current(&hub, "crew"), "crew"); assert_eq!(current(&hub, "gone"), "focus");
        let older = json!({"sections":[{"id":"needs","kind":"threads","count":2},{"id":"active","kind":"projects","count":8},{"id":"all","kind":"projects","count":12}],"bots":[{"mood":"wait"},{"mood":"sleep"}]});
        let t = tabs_of(&older);
        assert_eq!((t[0]["count"].as_u64(), t[0]["tone"].as_str(), t[1]["count"].as_u64(), t[2]["count"].as_u64(), t[2]["tone"].as_str()), (Some(2), Some("bad"), Some(20), Some(1), Some("bad")));
        let none = json!({"projects":[{"id":"p"}]});
        assert_eq!(tabs_of(&none).iter().map(|t| string(t, "id")).collect::<Vec<_>>(), ["projects", "crew"]); assert_eq!(current(&none, ""), "projects");
        let reordered = json!({"sideTabs":[{"id":"crew","title":"Crew","count":0,"tone":""},{"id":"focus","title":"Focus","count":1,"tone":"run"},{"id":"projects","title":"Projects","count":3,"tone":""}]});
        assert_eq!(current(&reordered, ""), "focus", "tab position never hijacks launch default");
        let ord: Vec<String> = vec!["focus".into(), "projects".into(), "crew".into()];
        assert_eq!(reorder_tabs(&ord, "crew", "focus"), Some("crew,focus,projects".into()));
        assert_eq!(reorder_tabs(&ord, "focus", "crew"), Some("projects,crew,focus".into()));
        assert_eq!(reorder_tabs(&ord, "focus", "focus"), None);
    }
    #[test] fn needs_attention_bounce_hops_gently_and_rests_between_hops() {
        assert!(bot_needs_attention("wait") && bot_needs_attention("error"));
        for m in ["work", "talk", "idle", "sleep", "away", ""] { assert!(!bot_needs_attention(m), "{m}"); }
        use std::time::Duration;
        assert_eq!(bounce_dy(Duration::from_millis(0)), 0.0, "starts at rest");
        let peak = bounce_dy(Duration::from_millis(360));
        assert!((peak - (-BOUNCE_AMPLITUDE_PX)).abs() < 0.05, "peaks at ~-2.5px mid-hop, got {peak}");
        assert_eq!(bounce_dy(Duration::from_millis(800)), 0.0, "rests calmly in the second half");
        assert_eq!(bounce_dy(Duration::from_millis(1600)), 0.0, "periodic at 1600ms");
        let peak2 = bounce_dy(Duration::from_millis(1960));
        assert!((peak2 - (-BOUNCE_AMPLITUDE_PX)).abs() < 0.05, "second cycle peaks the same");
    }
}
