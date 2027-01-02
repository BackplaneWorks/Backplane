//! The sidebar's panes and its crew. Three panes are stacked under the search row, all in sight at once (the person, 2026-12-04: "not tabs
//! anymore", "see all three sections at once each has a scroll bar"), each with a header saying its name and count (the hub's `sideTabs`):
//! Crew (Bub, the bots, the rooms), Focus (whose move it is: the person's, the agents', the world's, what finished) and Projects (the places).
//! The hub says which pane a section is under (`tab`), their order, which are folded and how the open ones share the height, so every client
//! follows a fold, a header dragged onto another and a divider's drag. A search filters each pane's own rows. The top bar's crew pill
//! (screens/crewbar.rs) keeps Bub and whoever asks or works in sight while the Crew pane is folded.
use crate::i18n::trs;
use crate::script::{Ctl, CtlEntry};
use crate::ui::{bot_tag_tip, bot_tag_tone, ic, tag_label, with_rect, TagTone};
use crate::{art, hub::Command, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};

/// The left edge every row's content starts on (heads, dots, cats, tabs): one gutter down the whole sidebar.
pub const GUTTER: f32 = 12.;
/// A one-line row, a two-line row's first step, and a section head, at scale 1.
pub const ROW: f32 = 28.;
/// Where the title of a row under a project or a bot starts (ui.rs `side_thread`: its bar, indent, status glyph and gaps).
const UNDER_TEXT: f32 = 54.;
pub const HEAD: f32 = 24.;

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
/// A pane of the sidebar as the hub's `sideTabs` has it: the three are stacked, each open one with its own scroll. An older hub says
/// neither `open` nor `size`: every pane open, the crew a short one.
#[derive(Clone, Debug, PartialEq)]
pub struct Pane { pub id: String, pub title: String, pub count: u64, pub tone: String, pub open: bool, pub size: f32 }
pub fn panes_of(data: &Value) -> Vec<Pane> {
    let sm_count = u64::from(data["secondMachinePrompt"].is_object());
    let mc_count = data["memoryConflicts"].as_array().map_or(0, |a| a.len() as u64);
    let extra_focus = sm_count.saturating_add(mc_count);
    tabs_of(data).iter().map(|t| { let id = string(t, "id");
        let mut count = t["count"].as_u64().unwrap_or(0);
        let mut tone = string(t, "tone");
        if id == "focus" && extra_focus > 0 {
            count = count.saturating_add(extra_focus);
            if tone.is_empty() { tone = "bad".to_string(); }
        }
        let mut size = t["size"].as_f64().filter(|n| *n > 0.).unwrap_or(if id == "crew" { 20. } else { 40. }) as f32;
        if id == "focus" && extra_focus >= 1 {
            size *= if extra_focus >= 2 { 1.8 } else { 1.4 };
        }
        Pane { title: string(t, "title"), count, tone, open: t["open"].as_bool().unwrap_or(true), size, id } }).collect()
}
/// How much of a pane's height is given up at most to end it at a row's edge.
const ROW_MOST: f32 = 48.;
/// The heights of the open panes in `total` px: their shares by size (`panes`: the size and where each of its rows ends, top to bottom), but
/// none higher than its rows need, what it leaves goes to the others, and none cut in the middle of a row where an edge is near. The last
/// one has the rest and may scroll. None: not known yet, or too little room for `least` each (the shares as they are, then). Pure.
pub fn settle(total: f32, panes: &[(f32, Vec<f32>)], least: f32) -> Option<Vec<f32>> {
    let n = panes.len(); if n < 2 || total < least * n as f32 { return None }
    let mut h: Vec<Option<f32>> = vec![None; n];
    loop {
        let left = total - h.iter().flatten().sum::<f32>(); let sizes: f32 = (0..n).filter(|i| h[*i].is_none()).map(|i| panes[i].0.max(1.)).sum();
        let small = (0..n - 1).filter(|i| h[*i].is_none()).find_map(|i| { let need = panes[i].1.last()?.max(least); (need <= left * panes[i].0.max(1.) / sizes).then_some((i, need)) });
        if let Some((i, need)) = small { h[i] = Some(need); continue }
        for i in 0..n - 1 { if h[i].is_none() {
            let share = left * panes[i].0.max(1.) / sizes;
            let edge = panes[i].1.iter().copied().filter(|b| *b <= share && *b >= least && share - *b <= ROW_MOST).fold(0., f32::max);
            h[i] = Some(if edge > 0. { edge } else { share.max(least) });
        } }
        break
    }
    let rest = total - h.iter().flatten().sum::<f32>(); if rest < least { return None }
    Some(h.into_iter().map(|x| x.unwrap_or(rest)).collect())
}
/// The least an open pane's rows keep while a divider is dragged (about two rows).
pub const PANE_LEAST: f32 = 56.;
/// A divider dragged between two open panes `ha` and `hb` px tall, the upper one now `want` px: their two heights (their sum is kept, neither
/// under PANE_LEAST while there is room for both).
pub fn resplit(ha: f32, hb: f32, want: f32) -> (f32, f32) {
    let total = (ha + hb).max(0.);
    let least = PANE_LEAST.min(total / 2.);
    let a = want.clamp(least, total - least);
    (a, total - a)
}
/// The weights `pane-size` sends once a drag rests: every pane's, the open ones by the heights on screen (`px`: id and height), a folded one
/// keeping its share of the whole. Out of 1000, so a later drag on any client reads the same split.
pub fn sizes_value(panes: &[Pane], px: &[(String, f32)]) -> String {
    let open_w: f32 = panes.iter().filter(|p| px.iter().any(|x| x.0 == p.id)).map(|p| p.size).sum();
    let open_px: f32 = px.iter().map(|x| x.1).sum();
    let all: f32 = panes.iter().map(|p| p.size).sum();
    panes.iter().map(|p| {
        let w = match px.iter().find(|x| x.0 == p.id) { Some(x) if open_px > 0. => open_w * x.1 / open_px, _ => p.size };
        format!("{}={}", p.id, ((w / all.max(1.)) * 1000.).round().max(1.) as u64)
    }).collect::<Vec<_>>().join(",")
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
        div().px_2().py_1().bg(c("panel")).border_1().border_color(c("accent")).text_size(crate::scale::tpx(12.)).text_color(c("text")).child(self.label.clone())
    }
}
/// A divider's drag: the open pane over it and the one under it.
#[derive(Clone)]
struct DragSplit { above: String, below: String }
struct NoGhost;
impl Render for NoGhost { fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { div() } }
/// A pane's header at scale 1.
pub const PANE_HEAD: f32 = 26.;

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

/// How long a bot that has just come to ask the person hops: five calm cycles. Then it holds still, its red name the mark that stays, so a question
/// left for hours draws no frame (a cat that hopped for ever repainted the window 15 times a second, a core or more on a machine without a GPU).
pub const BOUNCE_FOR: std::time::Duration = std::time::Duration::from_millis(8000); // 5 × BOUNCE_CYCLE_MS
/// Whether a cat in `mood`, `elapsed` after its bot came to need the person, still moves: only a bot asking (`wait`), only for BOUNCE_FOR. A failed bot
/// (`error`) never does: nothing on its side will change until the person looks, and a cat moving for it would draw frames for nothing.
pub fn attention_moves(mood: &str, elapsed: std::time::Duration) -> bool { mood == "wait" && elapsed < BOUNCE_FOR }

/// A moving cat in a view of its own: one at work, or one hopping because its bot came to ask the person something. Its steps (art.rs `cat_tick`)
/// notify only this view, never the root, so the window's cached parts are reused. GPUI redraws a notified view's ancestors too: a cat in the top bar
/// costs the root's shell, one in the Crew pane that pane as well. Dropped when its bot no longer moves, so the next question hops anew.
pub struct BounceCat {
    pub rig: Option<std::sync::Arc<art::Rig>>,
    pub mood: String,
    pub size: f32,
    pub started: std::time::Instant,
    pub name: String,
    pub active: bool,
}
impl BounceCat {
    pub fn new(rig: Option<std::sync::Arc<art::Rig>>, mood: String, size: f32, started: std::time::Instant, name: String) -> Self {
        Self { rig, mood, size, started, name, active: true }
    }
    /// Whether this cat hops for attention, for a while (`attention_moves`), rather than moving for as long as its mood does.
    fn hops(&self) -> bool { attention_moves(&self.mood, std::time::Duration::ZERO) }
    /// Whether this cat asks for another frame: it is on show and, if it hops, still does.
    pub fn moves(&self) -> bool { self.active && (!self.hops() || attention_moves(&self.mood, self.started.elapsed())) }
}
impl Render for BounceCat {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let moves = self.moves();
        let dy = if moves && self.hops() { bounce_dy(self.started.elapsed()) } else { 0.0 };
        art::cat_with_dy(self.rig.clone(), &self.mood, self.size, self.started, self.name.clone(), dy, !moves)
    }
}

/// Renders a bot's cat: a `BounceCat` view of its own while it moves (at work, or asking the person something), a plain `art::cat` otherwise (a failed
/// bot's cat does not move: its name is red instead).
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
    let hops = attention_moves(mood, std::time::Duration::ZERO);
    if !hops && !rig.as_ref().is_some_and(|r| r.moving) {
        return art::cat(rig, mood, size, started, rect_name);
    }
    let key = format!("{slot}:{id}");
    bounce_keys.insert(key.clone());
    if let Some(existing) = bounces.get(&key).cloned() {
        existing.update(cx, |v, _| {
            // from work to a question or back: its hops start now, its work keeps the window's clock
            if v.hops() != hops { v.started = if hops { std::time::Instant::now() } else { started }; }
            v.rig = rig;
            v.mood = mood.to_string();
            v.size = size;
            v.name = rect_name;
            v.active = true;
        });
        existing.into_any_element()
    } else {
        let started = if hops { std::time::Instant::now() } else { started };
        let ent = cx.new(|_| BounceCat::new(rig, mood.to_string(), size, started, rect_name));
        bounces.insert(key, ent.clone());
        ent.into_any_element()
    }
}

/// The Crew list's rooms: those of no one project (the hub's `project` on a room; that project's own row lists the others).
pub fn crew_rooms(data: &Value) -> Vec<&Value> { data["rooms"].as_array().into_iter().flatten().filter(|r| string(r, "project").is_empty()).collect() }
/// A room as a driver presses it, wherever its row is.
pub fn room_ctl(r: &Value) -> CtlEntry { CtlEntry { id: format!("room:{}", string(r, "name")), label: string(r, "name"), ctl: Ctl::Node("room".into(), string(r, "id")) } }
/// A plain room's line: # (a cat is a bot's alone), its name, its members, its machine; `left`: how far in it stands (under its project, or in the Crew list).
pub fn room_row(cx: &mut Context<Backplane>, light: bool, r: &Value, sel: bool, left: f32) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let (rid, rname, menu) = (string(r, "id"), string(r, "name"), r["menu"].clone());
    let (rid2, rname2) = (rid.clone(), rname.clone());
    with_rect(div().id(SharedString::from(format!("room-{rid}"))), move || format!("room:{rname2}")).flex().items_center().gap(px(8.)).pl(px(left)).pr(px(GUTTER)).h(crate::scale::tpx(ROW))
        .border_l_2().border_color(if sel { c("accent") } else { transparent_black().into() }).cursor_pointer().when(sel, |d| d.bg(c("raise"))).hover(|s| s.bg(c("raise")))
        .on_click(cx.listener(move |this, _, _, cx| this.go("room", rid2.clone(), cx)))
        .when(menu.as_array().map_or(false, |m| !m.is_empty()), |d| d.on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| { let items = crate::screens::ctxmenu::section_items(&menu); if !items.is_empty() { this.ctx_open(e.position, items, cx); } })))
        .child(div().flex_none().w(crate::scale::tpx(22.)).flex().justify_center().text_color(c("faint")).child("#"))
        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(13.)).child(rname))
        .child(div().flex_shrink_0().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(crate::i18n::tf("room.members.count", &[("n", r["members"].as_u64().unwrap_or(0).into())])))
        .children(crate::screens::badge::machine_mark(light, &r["mark"], false, &rid)).into_any_element()
}
/// A small head of the crew's lists: its title and count, and a worded + at its end.
fn crew_head(cx: &mut Context<Backplane>, light: bool, title: &str, n: usize, add_id: &'static str, add: &str, action: &'static str) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    div().flex().items_center().h(crate::scale::tpx(HEAD)).mt(px(6.)).pl(px(GUTTER)).pr(px(GUTTER)).gap_2().text_size(crate::scale::tpx(11.)).text_color(c("faint"))
        .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(format!("{} {n}", trs(title).to_uppercase())))
        .child(with_rect(div().id(add_id), move || add_id.to_string()).whitespace_nowrap().flex().items_center().gap(px(3.)).h(px(20.)).px(px(4.)).cursor_pointer().text_color(c("dim")).hover(|s| s.text_color(c("text")).bg(c("raise")))
            .child(ic(light, "plus", 12., "dim")).child(trs(add))
            .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action(action.into(), String::new())); cx.notify(); }))).into_any_element()
}

/// Whether the hub has said its bots and none is an uberbot: Create Uberbot is offered.
pub(crate) fn needs_uber(data: &Value) -> bool { data["bots"].as_array().is_some_and(|b| !b.iter().any(|b| b["uber"] == true)) }

/// What the sidebar draws of the crew: the Crew pane's rows.
pub struct Crew { pub rows: Vec<AnyElement> }

/// A bot as the crew's views draw it, copied out of the hub's `bots` so the cats' cache can be filled.
pub(crate) struct CrewBot { pub name: String, pub mood: String, pub note: String, pub id: String, pub sel: bool, pub uber: bool, pub about: String, pub mark: Value, pub menu: Value, /** its own threads (the hub's `work`, present/botwork.rs), null for none */ pub work: Value, pub rig: Option<std::sync::Arc<art::Rig>> }
impl CrewBot {
    /// How it is, in words. With its threads folded away the line counts what they do, as a folded project's does; the bot's own ask or turn comes first.
    fn says(&self) -> (String, &'static str) {
        let (needs, failed, running) = (self.work["needs"].as_u64().unwrap_or(0), self.work["failed"].as_u64().unwrap_or(0), self.work["running"].as_u64().unwrap_or(0));
        let quiet = self.work["folded"] == true && matches!(self.mood.as_str(), "sleep" | "idle");
        if quiet && needs > 0 { return (trs("Needs you"), "bad") }
        if quiet && failed > 0 { return (trs("Failed"), "bad") }
        if quiet && running > 0 { return (crate::i18n::tf("gpui.sections.running", &[("n", running.into())]), "accent") }
        (trs(&self.note), note_token(&self.mood))
    }
}

impl Backplane {
    /// The panes as they are drawn: the hub's, with the heights of a divider's drag still on its way to the hub over them.
    pub(crate) fn side_panes(&mut self) -> Vec<Pane> {
        let mut panes = panes_of(&self.data);
        let key = panes.iter().map(|p| format!("{}={}", p.id, p.size)).collect::<Vec<_>>().join(",");
        // the hub answered the drag (its sizes moved): its split is the one drawn again
        if self.screens.pane_over.as_ref().is_some_and(|o| o.0 != key) { self.screens.pane_over = None; }
        if let Some((_, over)) = &self.screens.pane_over { for p in panes.iter_mut() { if let Some(x) = over.iter().find(|x| x.0 == p.id) { p.size = x.1; } } }
        panes
    }
    /// A pane brought into sight (the top bar's Crew, a driver's `side-tab:<id>`): opened if it was folded. A search on is ended first, as a
    /// tab's press did.
    pub(crate) fn pick_side_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        if !crate::screens::projects::query(&self.data).is_empty() {
            if let Some(input) = self.screens.projects.search.clone() { input.update(cx, |i, cx| i.set(String::new(), cx)); }
            if self.data["search"].is_object() { self.data["search"]["query"] = json!(""); }
        }
        if panes_of(&self.data).iter().any(|p| p.id == id && !p.open) { self.go("pane-fold", id.to_string(), cx); }
        cx.notify();
    }
    /// The open panes' heights for `total` px of room, by their rows as they were laid out last (`settle`).
    pub(crate) fn pane_heights(&mut self, panes: &[Pane], total: f32) -> Option<Vec<f32>> {
        let open: Vec<(f32, Vec<f32>)> = panes.iter().filter(|p| p.open).map(|p| {
            let s = self.pane_scroll(&p.id); let top = f32::from(s.bounds().origin.y);
            let mut ends: Vec<f32> = (0..s.children_count()).filter_map(|i| s.bounds_for_item(i)).map(|b| (f32::from(b.origin.y + b.size.height) - top).ceil()).collect();
            // (Focus and Projects build only the rows in view: their edges move with the scroll, only where the last one ends does not)
            if p.id != "crew" { ends.drain(..ends.len().saturating_sub(1)); }
            // (the list's own foot, pb_2: with less than that it would scroll)
            if let Some(e) = ends.last_mut() { *e += 8.; }
            (p.size, ends)
        }).collect();
        settle(total, &open, crate::scale::s() * 40.)
    }
    /// The scroll of a pane's rows (one each, kept while the window lives).
    pub(crate) fn pane_scroll(&mut self, id: &str) -> ScrollHandle { self.screens.pane_scrolls.entry(id.to_string()).or_default().clone() }
    /// A pane's header: its fold, its name and its count. A press folds or opens it (the hub's, so every client follows), a drag onto another
    /// header moves it there, and the strip on its top edge (when an open pane is over it) is the divider between the two.
    pub(crate) fn pane_head(&mut self, cx: &mut Context<Self>, light: bool, p: &Pane, above: Option<String>, first: bool, ctl: &mut Vec<CtlEntry>) -> AnyElement {
        let c = |n: &str| theme::color(light, n);
        let id = p.id.clone();
        /* i18n-ok: a ctl id the drivers press */ ctl.push(CtlEntry { id: format!("side-tab:{id}"), label: p.title.clone(), ctl: Ctl::SideTab(id.clone()) });
        /* i18n-ok: a ctl id the drivers press */ ctl.push(CtlEntry { id: format!("side-pane-fold:{id}"), label: p.title.clone(), ctl: Ctl::Node("pane-fold".into(), id.clone()) });
        let count_col = match p.tone.as_str() { "bad" => c("bad"), "run" => c("accent"), _ => c("faint") };
        let accent = c("accent");
        let (fold_id, drop_id, over_id) = (id.clone(), id.clone(), id.clone());
        let mut head = with_rect(div().id(SharedString::from(format!("side-pane-{id}"))), { let id = id.clone(); move || format!("side-tab:{id}") })
            .relative().flex_none().flex().items_center().gap(px(6.)).h(crate::scale::tpx(PANE_HEAD)).pl(px(GUTTER - 8.)).pr(px(GUTTER)).bg(c("panel")).cursor_pointer()
            .when(!first, |d| d.border_t_1().border_color(c("line")))
            .text_size(crate::scale::tpx(11.)).font_weight(FontWeight::BOLD).text_color(if p.open { c("text") } else { c("dim") }).hover(|s| s.text_color(c("text")))
            .child(ic(light, if p.open { "chevron-down" } else { "chevron-right" }, 14., "dim"))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(trs(&p.title).to_uppercase()))
            .children((p.count > 0).then(|| div().font_weight(FontWeight::NORMAL).text_color(count_col).child(p.count.to_string())))
            .on_click(cx.listener(move |this, _, _, cx| this.go("pane-fold", fold_id.clone(), cx)))
            .on_drag(DragTab { id: id.clone(), label: trs(&p.title), light }, |d, _, _, cx| { let (label, light) = (d.label.clone(), d.light); cx.new(|_| TabGhost { label, light }) })
            .drag_over::<DragTab>(move |s, d: &DragTab, _, _| if d.id != over_id { s.border_t_2().border_color(accent) } else { s })
            .on_drop(cx.listener(move |this, d: &DragTab, _, cx| {
                let cur: Vec<String> = tabs_of(&this.data).iter().map(|t| string(t, "id")).collect();
                if let Some(next) = reorder_tabs(&cur, &d.id, &drop_id) { this.go("tabs-order", next, cx); }
            }));
        if let Some(above) = above.filter(|_| p.open) {
            let split = DragSplit { above, below: id.clone() };
            /* i18n-ok: a ui: id the drivers press */ head = head.child(with_rect(div().id(SharedString::from(format!("side-split-{id}"))), { let id = id.clone(); move || format!("ui:Pane divider {id}") })
                .absolute().left_0().right_0().top(px(-3.)).h(px(6.)).cursor_row_resize().hover(|d| d.bg(rgba(0x80808040)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, _, cx| cx.stop_propagation())
                .on_drag(split, |_, _, _, cx| cx.new(|_| NoGhost))
                .on_drag_move(cx.listener(|this, e: &DragMoveEvent<DragSplit>, _, cx| {
                    let d = e.drag(cx).clone();
                    this.pane_split(&d.above, &d.below, f32::from(e.event.position.y), cx);
                })));
        }
        head.into_any_element()
    }
    /// The divider over `below` dragged to window y `y`: the two panes' heights on screen at once, and `pane-size` to the hub once the drag
    /// rests (300 ms: not an event per pointer move).
    fn pane_split(&mut self, above: &str, below: &str, y: f32, cx: &mut Context<Self>) {
        let panes = self.side_panes();
        let (sa, sb) = (self.pane_scroll(above), self.pane_scroll(below));
        let (ba, bb) = (sa.bounds(), sb.bounds());
        let (ha, hb) = (f32::from(ba.size.height), f32::from(bb.size.height));
        if ha + hb <= 0. { return }
        // what lies between the upper pane's rows and the pointer: the headers of the folded panes between the two (the divider is on the lower one's)
        let between = f32::from(bb.origin.y - ba.origin.y) - ha - f32::from(crate::scale::tpx(PANE_HEAD));
        let (na, nb) = resplit(ha, hb, y - f32::from(ba.origin.y) - between.max(0.));
        if (na - ha).abs() < 0.5 { return }
        // the open panes' heights: the two that moved, the others as they are on screen
        let px: Vec<(String, f32)> = panes.iter().filter(|p| p.open).map(|p| { let h = if p.id == above { na } else if p.id == below { nb } else { f32::from(self.pane_scroll(&p.id).bounds().size.height) }; (p.id.clone(), h) }).collect();
        let value = sizes_value(&panes, &px);
        let key = panes_of(&self.data).iter().map(|p| format!("{}={}", p.id, p.size)).collect::<Vec<_>>().join(",");
        let over: Vec<(String, f32)> = value.split(',').filter_map(|x| x.split_once('=')).filter_map(|(k, v)| Some((k.to_string(), v.parse::<f32>().ok()?))).collect();
        self.screens.pane_over = Some((key, over));
        self.screens.pane_gen += 1; let turn = self.screens.pane_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
            let _ = this.update(cx, |this, cx| { if this.screens.pane_gen == turn { this.go("pane-size", value, cx); } });
        }).detach();
        cx.notify();
    }
    /// The hub's bots in its order, each with its cat's rig.
    pub(crate) fn crew_bots(&mut self) -> Vec<CrewBot> {
        let mut bots = vec![];
        for b in self.data["bots"].as_array().cloned().unwrap_or_default() {
            let (mood, look, color) = (string(&b, "mood"), b["look"].as_u64().unwrap_or(0), string(&b, "color"));
            let rig = self.cats.rig(look, &mood, &color);
            bots.push(CrewBot { name: string(&b, "name"), note: string(&b, "note"), id: string(&b, "id"), sel: b["sel"] == true, uber: b["uber"] == true, about: string(&b, "about"), mark: b["mark"].clone(), menu: b["menu"].clone(), work: b["work"].clone(), mood, rig });
        }
        bots
    }
    /// The chevron over a bot row's left edge, in the gutter where a project row has its own: it folds the bot's threads (the same press, kept by the hub).
    fn work_fold(cx: &mut Context<Self>, light: bool, b: &CrewBot, ctl: &mut Vec<CtlEntry>) -> Option<AnyElement> {
        if !b.work.is_object() { return None }
        let (key, folded, name) = (string(&b.work, "key"), b.work["folded"] == true, b.name.clone());
        /* i18n-ok: a ctl label */ ctl.push(CtlEntry { id: format!("bot-fold:{}", b.name), label: format!("{} {}", if folded { "Unfold" } else { "Fold" }, b.name), ctl: Ctl::Node("project-fold".into(), key.clone()) });
        let (dim, text) = (theme::color(light, "dim"), theme::color(light, "text")); let g = SharedString::from(format!("bfold-{}", b.id));
        Some(with_rect(div().id(g.clone()), move || format!("bot-fold:{name}")).group(g.clone()).absolute().left(px(-2.)).top_0().bottom_0().w(px(GUTTER)).flex().items_center().justify_center().cursor_pointer()
            .child(svg().path(SharedString::from(format!("icon/{}.svg", if folded { "chevron-right" } else { "chevron-down" }))).size(px(10.)).text_color(dim).group_hover(g, move |s| s.text_color(text)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.go("project-fold", key.clone(), cx); })).into_any_element())
    }
    /// A bot's own threads under it: a project's thread rows, a few of them and the line that lists the rest.
    fn work_rows(&self, cx: &mut Context<Self>, light: bool, b: &CrewBot, rows: &mut Vec<AnyElement>, ctl: &mut Vec<CtlEntry>) {
        if !b.work.is_object() || b.work["folded"] == true { return }
        let c = |n: &str| theme::color(light, n);
        let (all, few, more) = (b.work["all"] == true, b.work["few"].as_u64().unwrap_or(0) as usize, b.work["more"].as_u64().unwrap_or(0));
        let (shown, more) = work_shown(&b.work["rows"], if all { usize::MAX } else { few }, more, &self.selected);
        for t in shown {
            let mut t = t.clone(); t["under"] = json!(true);
            rows.push(self.side_thread(cx, light, &t, "", "", false, ctl));
        }
        if more == 0 { return }
        let (toggle, id, name) = (string(&b.work, "allKey"), b.id.clone(), b.name.clone());
        /* i18n-ok: a ctl label */ ctl.push(CtlEntry { id: format!("bot-more:{name}"), label: format!("More of {name}"), ctl: Ctl::Node("side-section".into(), toggle.clone()) });
        rows.push(with_rect(div().id(SharedString::from(format!("bot-more-{id}"))), move || format!("bot-more:{name}")).pl(px(UNDER_TEXT)).pr(px(GUTTER)).h(crate::scale::tpx(24.)).flex().items_center().text_size(crate::scale::tpx(11.)).text_color(c("faint")).cursor_pointer()
            .hover(|s| s.text_color(c("dim"))).child(if all { crate::i18n::t("todos.fewer") } else { crate::i18n::tf("web.bots.more", &[("n", more.into())]) })
            .on_click(cx.listener(move |this, _, _, cx| this.go("side-section", toggle.clone(), cx))).into_any_element());
    }
    pub(crate) fn side_crew(&mut self, cx: &mut Context<Self>, light: bool, ctl: &mut Vec<CtlEntry>) -> Crew {
        let c = |n: &str| theme::color(light, n);
        let started = self.started;
        // the bots, copied out so the cats' cache can be filled
        let bots = self.crew_bots();
        let names: Vec<String> = bots.iter().filter(|b| !b.uber).map(|b| b.name.clone()).collect();
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let cat_name = |n: &str| if art::rects_on() { format!("cat:{n}") } else { String::new() };
        for b in &bots { ctl.push(CtlEntry { id: format!("bot:{}", b.name), label: b.name.clone(), ctl: Ctl::Node("bot".into(), b.id.clone()) }); }
        /* i18n-ok: ui: ids the drivers press */ ctl.push(CtlEntry { id: "ui:New bot".into(), label: "New bot".into(), ctl: Ctl::Node("bot-new".into(), String::new()) });
        let no_uber = needs_uber(&self.data);
        /* i18n-ok: ui: ids the drivers press */ if no_uber { ctl.push(CtlEntry { id: "ui:Create Uberbot".into(), label: "Create Uberbot".into(), ctl: Ctl::Node("bot-new".into(), "uber".into()) }); }
        /* i18n-ok: ui: ids the drivers press */ ctl.push(CtlEntry { id: "ui:New room".into(), label: "New room".into(), ctl: Ctl::Node("room-new".into(), String::new()) });
        for r in crew_rooms(&self.data) { ctl.push(room_ctl(r)); }
        // the Crew pane lists them while it is open
        let in_crew = panes_of(&self.data).iter().any(|p| p.id == "crew" && p.open);
        let mut bounce_keys: std::collections::HashSet<String> = std::collections::HashSet::new();
        // the Crew tab: Bub, then every bot on a line of its own (its cat, its name, how it is in words), then the rooms
        let mut rows: Vec<AnyElement> = vec![];
        if in_crew {
            for b in bots.iter().filter(|b| b.uber) {
                let bid = b.id.clone(); let name = b.name.clone();
                let cat = bot_cat(&mut self.screens.crew_bounces, &mut bounce_keys, cx, "tab", b.rig.clone(), &b.id, &b.mood, 34., started, cat_name(&b.name));
                rows.push(with_rect(div().id(SharedString::from(format!("bot-{}", b.id))), move || format!("bot:{name}")).relative().flex().items_center().gap(px(10.)).mt(px(6.)).pl(px(GUTTER - 2.)).pr(px(GUTTER)).h(px(48.))
                    .border_l_2().border_color(if b.sel { c("accent") } else { transparent_black().into() }).cursor_pointer().when(b.sel, |d| d.bg(c("raise"))).hover(|s| s.bg(c("raise")))
                    .on_click(cx.listener(move |this, _, _, cx| this.go("bot", bid.clone(), cx)))
                    .child(cat)
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(1.))
                        .child(crate::ui::icon_label().text_size(crate::scale::tpx(13.)).child(b.name.clone()))
                        .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(11.)).text_color(c(b.says().1)).child(b.says().0)))
                    .children(crate::screens::badge::machine_mark(light, &b.mark, false, &b.id)).children(Self::work_fold(cx, light, b, ctl)).into_any_element());
                self.work_rows(cx, light, b, &mut rows, ctl);
            }
            // no uberbot yet: the way to one stands where it will
            if no_uber {
                /* i18n-ok: a ctl id */ rows.push(div().mt(px(6.)).px(px(GUTTER)).child(with_rect(div().id("side-create-uberbot"), || "ui:Create Uberbot".to_string()).w_full().h(crate::scale::tpx(30.)).flex().items_center().justify_center().gap(px(6.))
                    .bg(c("raise")).border_1().border_color(c("line")).cursor_pointer().hover(|s| s.bg(c("line"))).text_size(crate::scale::tpx(12.)).font_weight(FontWeight::SEMIBOLD)
                    .child(ic(light, "plus", 13., "accent")).child(crate::ui::icon_label().child(trs("Create Uberbot")))
                    .on_click(cx.listener(|this, _, _, cx| this.go("bot-new", "uber".into(), cx)))).into_any_element());
            }
            /* i18n-ok: words drawn through trs */ rows.push(crew_head(cx, light, "Bots", names.len(), "ui:New bot", "New bot", "bot-new"));
            for b in bots.iter().filter(|b| !b.uber) {
                let (bid, name, menu) = (b.id.clone(), b.name.clone(), b.menu.clone());
                let cat = bot_cat(&mut self.screens.crew_bounces, &mut bounce_keys, cx, "tab", b.rig.clone(), &b.id, &b.mood, 22., started, cat_name(&b.name));
                rows.push(with_rect(div().id(SharedString::from(format!("bot-{}", b.id))), move || format!("bot:{name}")).relative().flex().items_center().gap(px(8.)).pl(px(GUTTER - 2.)).pr(px(GUTTER)).h(crate::scale::tpx(32.))
                    .border_l_2().border_color(if b.sel { c("accent") } else { transparent_black().into() }).cursor_pointer().when(b.sel, |d| d.bg(c("raise"))).hover(|s| s.bg(c("raise")))
                    .tooltip(crate::keys::tip_raw(&bot_tag_tip(&b.name, &trs(&b.note), &b.about), "", light))
                    .on_click(cx.listener(move |this, _, _, cx| this.go("bot", bid.clone(), cx)))
                    .when(menu.as_array().map_or(false, |m| !m.is_empty()), |d| d.on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| { let items = crate::screens::ctxmenu::section_items(&menu); if !items.is_empty() { this.ctx_open(e.position, items, cx); } })))
                    .child(div().flex_none().child(cat))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(13.)).child(tag_label(&b.name, &name_refs)))
                    .child(crate::ui::icon_label().max_w(relative(0.4)).text_size(crate::scale::tpx(11.)).text_color(c(b.says().1)).child(b.says().0))
                    .children(crate::screens::badge::machine_mark(light, &b.mark, false, &b.id)).children(Self::work_fold(cx, light, b, ctl)).into_any_element());
                self.work_rows(cx, light, b, &mut rows, ctl);
            }
            let rooms = crew_rooms(&self.data);
            /* i18n-ok: words drawn through trs */ rows.push(crew_head(cx, light, "Rooms", rooms.len(), "ui:New room", "New room", "room-new"));
            for r in rooms { rows.push(room_row(cx, light, r, r["sel"] == true, GUTTER - 2.)); }
        }
        // Stop and drop any BounceCat entities whose bot no longer needs attention (0% idle CPU, zero timers)
        self.screens.crew_bounces.retain(|k, ent| {
            if bounce_keys.contains(k) { true } else { ent.update(cx, |v, _| { v.active = false; }); false }
        });
        Crew { rows }
    }
}

/// The rows of a bot's threads to draw and how many stay behind "n more": the first `few`, and the open thread wherever it is among the rest.
fn work_shown<'a>(rows: &'a Value, few: usize, more: u64, open: &str) -> (Vec<&'a Value>, u64) {
    let (mut out, mut extra) = (Vec::new(), 0);
    for (i, t) in rows.as_array().into_iter().flatten().enumerate() {
        if i < few { out.push(t); continue }
        let id = t["id"].as_str().unwrap_or("");
        if !open.is_empty() && id.rsplit_once('|').map_or(id, |(_, r)| r) == open { out.push(t); extra += 1 }
    }
    (out, more.saturating_sub(extra))
}
#[cfg(test)]
mod tests {
    use super::*; use core::prelude::v1::test;
    #[test] fn an_uberbot_is_offered_only_to_a_hub_that_said_it_has_none() {
        assert!(!needs_uber(&Value::Null), "nothing heard from the hub yet");
        assert!(needs_uber(&json!({"bots":[]})) && needs_uber(&json!({"bots":[{"name":"Ada"}]})));
        assert!(!needs_uber(&json!({"bots":[{"name":"Ada"},{"name":"Bub","uber":true}]})));
    }
    #[test] fn a_pane_is_as_high_as_its_rows_and_ends_at_one() {
        let rows = |n: usize| (1..=n).map(|i| i as f32 * 30.).collect::<Vec<_>>();
        // Crew with six rows, a nearly empty Focus, a long Projects: Focus gives its room away, Crew shows all it has
        assert_eq!(settle(600., &[(20., rows(6)), (40., rows(1)), (40., rows(50))], 40.), Some(vec![180., 40., 380.]));
        // more rows than room: cut between two rows, the last one has the rest
        let h = settle(400., &[(20., rows(20)), (40., rows(1)), (40., rows(50))], 40.).unwrap(); assert_eq!(h, [120., 40., 240.]);
        assert_eq!(h.iter().sum::<f32>(), 400., "all the room is used");
        // no edge near (one tall row): its share as it is
        assert_eq!(settle(300., &[(50., vec![400.]), (50., rows(9))], 40.), Some(vec![150., 150.]));
        // rows not laid out yet, one pane alone, no room for all: the shares as they were
        assert_eq!(settle(300., &[(50., vec![]), (50., rows(9))], 40.), Some(vec![150., 150.]));
        assert_eq!((settle(300., &[(50., rows(3))], 40.), settle(100., &[(20., rows(6)), (40., rows(1)), (40., rows(5))], 40.)), (None, None));
    }
    #[test] fn the_crew_list_has_the_rooms_of_no_one_project() {
        let d = json!({"rooms":[{"name":"amp-review","project":"p1"},{"name":"bots","project":""},{"name":"older hub"}]});
        assert_eq!(crew_rooms(&d).iter().map(|r| string(r, "name")).collect::<Vec<_>>(), ["bots", "older hub"]);
    }
    #[test] fn the_open_thread_shows_among_its_bots_first_rows_wherever_it_is() {
        let rows = json!((0..7).map(|i| json!({"id": format!("t{i}")})).collect::<Vec<_>>());
        let ids = |few, open| { let (r, more) = work_shown(&rows, few, 2, open); (r.iter().map(|t| string(t, "id")).collect::<Vec<_>>().join(" "), more) };
        assert_eq!(ids(5, ""), ("t0 t1 t2 t3 t4".into(), 2));
        assert_eq!(ids(5, "t1"), ("t0 t1 t2 t3 t4".into(), 2));
        assert_eq!(ids(5, "t6"), ("t0 t1 t2 t3 t4 t6".into(), 1));
        assert_eq!(ids(usize::MAX, "t6"), ("t0 t1 t2 t3 t4 t5 t6".into(), 2), "all shown: the line folds them again");
    }
    #[test] fn a_section_is_under_the_hubs_tab_and_an_older_hubs_by_its_id() {
        assert_eq!(tab_of(&json!({"id":"all","tab":"focus"})), "focus", "the hub says");
        for id in ["needs", "running", "waiting", "recent", "agenda", "stale"] { assert_eq!(tab_of(&json!({"id":id})), "focus", "{id}"); }
        for id in ["pinned", "active", "all", "quiet", "chats", "group:g"] { assert_eq!(tab_of(&json!({"id":id})), "projects", "{id}"); }
        assert_eq!(tab_of(&json!({"id":"bub"})), "");
    }
}
