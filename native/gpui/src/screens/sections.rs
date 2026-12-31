//! The sidebar's sections (docs/ALWAYS-ON.md section 8), as the hub presents them (`sections`: present/sections.rs): Needs you, Pinned,
//! Active, the groups and Quiet. Drawn generically: a section is a head (its title, a count, a chevron when it folds) and its rows, a thread
//! row (`kind` "threads") or a project row with its visible threads under it ("projects"). Bub is drawn above by the window as before.
//! The Chats section (`id` "chats": the threads in no project) is a "threads" section whose head has a + (New chat).
//! The hub decides everything shown; this only draws and sends `side-section`, `project-page`, `project-pin`, `project-fold`, `group-rename-start`, `group-move`.
//! A project row's chevron (and Left/Right while the sidebar has the keyboard) folds its threads away; the hub keeps the fold per project.
use crate::i18n::{tf, trs};
use crate::script::{Ctl, CtlEntry};
use super::rows_in_view::Rows;
use crate::{string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;

/// Whether the hub sent sections (an older hub sends none: the window draws its projects as before).
pub fn on(data: &Value) -> bool { data["sections"].is_array() }

/// Every project row of the sections, for the project page and the keys (the rows' `id` is `<hub>|<project id>`; `nav` the project's key).
pub fn projects(data: &Value) -> Vec<&Value> {
    data["sections"].as_array().into_iter().flatten().filter(|s| s["kind"] == "projects").flat_map(|s| s["rows"].as_array().into_iter().flatten()).collect()
}
/// A project row of the sections by its raw id.
pub fn find<'a>(data: &'a Value, pid: &str) -> Option<&'a Value> {
    let page = &data["projectPage"]["project"];
    projects(data).into_iter().find(|p| string(p, "id").rsplit('|').next() == Some(pid)).or_else(|| (page.is_object() && string(page, "id").rsplit('|').next() == Some(pid)).then_some(page))
}

/// How high `head` is, its space above counted.
fn head_height() -> Pixels { crate::scale::tpx(super::sidetabs::HEAD + 4.) + px(6.) }
/// The head of a section: its title, its count when it folds or lists threads, a chevron when it folds.
fn head(this: &Backplane, cx: &mut Context<Backplane>, light: bool, s: &Value, ctl: &mut Vec<CtlEntry>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let (id, title, fold, open) = (string(s, "id"), string(s, "title"), s["fold"] == true, s["open"] == true);
    let n = s["count"].as_u64().unwrap_or(0);
    let toggle = string(s, "toggle");
    let gid = string(s, "group");
    let shown_title = if !gid.is_empty() || id.starts_with("group:") { crate::streamer::group_shown(&title) } else { trs(&title) };
    let label = if fold || matches!(s["kind"].as_str(), Some("threads" | "agenda" | "waiting" | "note")) || n > 0 { format!("{} {n}", shown_title.to_uppercase()) } else { shown_title.to_uppercase() };
    if fold { ctl.push(CtlEntry { id: format!("section:{id}"), label: title.clone(), ctl: Ctl::Node("side-section".into(), toggle.clone()) }); }
    let needs = id == "needs";
    let mut d = crate::ui::with_rect(div().id(SharedString::from(format!("sec-{id}"))), { let id = id.clone(); move || format!("section:{id}") })
        // one quiet line: the title and its count on the gutter every row starts on, what it says of itself, its one press, and its fold at the end
        .flex().items_center().gap(px(8.)).h(crate::scale::tpx(super::sidetabs::HEAD + 4.)).mt(px(6.)).pl(px(2.)).pr(px(super::sidetabs::GUTTER - 4.)).text_size(crate::scale::tpx(11.)).text_color(if needs { c("bad") } else { c("faint") })
        // its fold first (every head with rows folds: ▸ shut, ▾ open), then what kind of list it is when named
        .child(div().flex_shrink_0().flex().items_center()
            .child(div().w(px(10.)).flex().items_center().justify_center().children(fold.then(|| crate::ui::ic(light, if open { "chevron-down" } else { "chevron-right" }, 10., "dim"))))
            .children(Some(string(s, "glyph")).filter(|g| !g.is_empty()).map(|g| div().w(px(super::siderow::GLYPH)).flex().items_center().justify_center().child(crate::art::icon(crate::screens::badge::glyph_name(&g), 11., c(head_token(&id)))))))
        .child(crate::ui::icon_label().font_weight(FontWeight::SEMIBOLD).child(label))
        // what the section says of itself after its count (the hub's `summary`: "Fab in 3d", "2 due", "1 unread"), so a shut one still says when to look
        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(summary_color(light, &string(s, "summaryTone"))).child(phrases(&string(s, "summary"))));
    // its one press (the hub's `headAction`: Recent's "Settle 3" puts every project that is ready to settle in Quiet)
    if let Some(a) = s.get("headAction").filter(|a| a.is_object()) {
        let (label, action, value, hint) = (string(a, "label"), string(a, "action"), string(a, "value"), string(a, "hint"));
        let (icon, names) = (if string(a, "icon") == "undo" { "undo" } else { "check" }, string(a, "names"));
        let tip = if names.is_empty() { trs(&hint) } else { format!("{}: {}", trs(&hint), crate::streamer::shown(&names)) };
        ctl.push(CtlEntry { id: format!("section-act:{id}"), label: label.clone(), ctl: Ctl::Node(action.clone(), value.clone()) });
        d = d.child(crate::ui::with_rect(div().id(SharedString::from(format!("sec-act-{id}"))), { let id = id.clone(); move || format!("section-act:{id}") })
            .flex_shrink_0().px(px(4.)).h(px(20.)).flex().items_center().gap(px(4.)).text_size(crate::scale::tpx(11.)).text_color(c("dim")).cursor_pointer()
            .hover(|s| s.text_color(c("text")).bg(c("raise")))
            .tooltip(crate::keys::tip_raw(&tip, "", light))
            .child(crate::art::icon(icon, 11., c("dim"))).child(trs(&label))
            .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.go(&action, value.clone(), cx); })));
    }
    if fold {
        d = d.cursor_pointer().hover(|s| s.text_color(c("text")).bg(c("raise"))).on_click(cx.listener(move |this, _, _, cx| { this.go("side-section", toggle.clone(), cx); }));
    }
    // Chats (the threads in no project): its + starts one, as the sidebar's New chat does
    if id == crate::keys::CHATS {
        /* i18n-ok: a ctl label and a ui: id the drivers press */ ctl.push(CtlEntry { id: "section-new-chat".into(), label: "New chat".into(), ctl: Ctl::Node("new-thread".into(), crate::keys::CHATS.into()) });
        /* i18n-ok: a ui: id the drivers press; the tip is drawn through tr */ d = d.child(crate::ui::with_rect(div().id("sec-new-chat"), || "ui:New chat in Chats".to_string()).cursor_pointer().tooltip(crate::keys::tip("New chat (no project)", &crate::keys::hint(&this.local, "new-chat"), light))
            .on_click(cx.listener(|this, _, _, cx| { cx.stop_propagation(); this.new_chat(cx); })).child(crate::ui::ic(light, "plus", 14., "dim")));
    }
    if s["rename"] == true && !gid.is_empty() {
        /* i18n-ok: a ctl label */ ctl.push(CtlEntry { id: format!("group-rename:{gid}"), label: "Rename group".into(), ctl: Ctl::Node("group-rename-start".into(), gid.clone()) });
        d = d.on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
            /* i18n-ok: menu labels, drawn through trs */ let items = vec![crate::screens::ctxmenu::Item { label: "Rename group".into(), action: "group-rename-start".into(), value: gid.clone(), confirm: false, note: String::new() }];
            this.ctx_open(e.position, items, cx);
        }));
    }
    d.into_any_element()
}

/// A project row: its badge and name, the machines' dots, the running count; a press opens its page, the menu pins it or moves it to a group.
/// `line`: a project that waits on the world, in Focus: one line led by a dot in the waiting colour (no fold, no badge), its name on the
/// same left edge as every thread row's there.
fn project(this: &Backplane, cx: &mut Context<Backplane>, light: bool, p: &Value, faded: bool, line: bool, ctl: &mut Vec<CtlEntry>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    // its lifecycle, as the hub says it: what it waits on and when that asks, how old it is, whether one press settles it
    let life = life_of(p);
    let qid = string(p, "id"); let pid = qid.rsplit_once('|').map_or(qid.as_str(), |(_, r)| r).to_string();
    let key = string(p, "nav");
    let on_page = this.project_page.as_deref() == Some(pid.as_str());
    ctl.push(CtlEntry { id: format!("project:{pid}"), label: string(p, "title"), ctl: Ctl::Home(pid.clone()) });
    let (running, _rest) = (p["running"].as_u64().unwrap_or(0), p["rest"].as_u64().unwrap_or(0));
    let dots: Vec<AnyElement> = p["dots"].as_array().into_iter().flatten().filter(|_| p["dots"].as_array().map_or(0, |d| d.len()) > 1).map(|m| {
        div().size(px(6.)).rounded_full().bg(c(if m["dim"] == true { "faint" } else if m["here"] == true { "accent" } else { "dim" })).into_any_element()
    }).collect();
    let pinned = p["pinned"] == true;
    let groups = this.data["groupsTo"].clone();
    let menu = p["menu"].clone();
    let (pid2, key3, pid3) = (pid.clone(), key.clone(), pid.clone());
    // the fold (the hub keeps it per project): a chevron while something is under the row or it is folded, an empty slot otherwise
    let (folded, under, needs_n) = (this.screens.parts.project_fold.closed(p), p["under"].as_u64().unwrap_or(0), p["needsCount"].as_u64().unwrap_or(0));
    let fold_action = string(p, "fold");
    let can_fold = !fold_action.is_empty() && (folded || under > 0);
    /* i18n-ok: a ctl label */ if can_fold { ctl.push(CtlEntry { id: format!("project-fold:{pid}"), label: format!("{} {}", if folded { "Unfold" } else { "Fold" }, string(p, "title")), ctl: Ctl::Node(fold_action.clone(), key.clone()) }); }
    let twisty = crate::ui::with_rect(div().id(SharedString::from(format!("pfold-{pid}"))), { let p = pid.clone(); move || format!("project-fold:{p}") })
        .w(px(12.)).h(crate::scale::tpx(super::sidetabs::ROW)).flex_shrink_0().flex().items_center().justify_center()
        .when(can_fold, |d| { let (a, k) = (fold_action.clone(), key.clone()); let (dim, text, line) = (c("dim"), c("text"), c("line")); let g = SharedString::from(format!("pfold-{pid}"));
            // the chevron: dim, lit with a square behind it under the pointer
            d.cursor_pointer().group(g.clone())
            .child(div().w(px(12.)).h(px(16.)).flex().items_center().justify_center().group_hover(g.clone(), move |s| s.bg(line))
                .child(svg().path(SharedString::from(format!("icon/{}.svg", if folded { "chevron-right" } else { "chevron-down" }))).size(px(10.)).text_color(dim).group_hover(g, move |s| s.text_color(text))))
            .on_click(cx.listener(move |this, _, w, cx| { cx.stop_propagation(); w.focus(&this.screens.side_focus); this.go(&a, k.clone(), cx); })) });
    /* i18n-ok: a ctl label */ ctl.push(CtlEntry { id: format!("project-pin:{pid}"), label: if pinned { "Unpin project".into() } else { "Pin project".into() }, ctl: Ctl::Node("project-pin".into(), key.clone()) });
    let proj_group = SharedString::from(format!("sproj-g-{pid}"));
    let accent = c("accent");
    let drop_tint = accent_tint(light);
    crate::ui::with_rect(div().id(SharedString::from(format!("sproj-{pid}"))), { let p = pid.clone(); move || format!("project:{p}") })
        .group(proj_group.clone()).relative()
        .when(faded || p["off"] == true, |d| d.opacity(0.55)).flex().items_center().gap_2().pl(px(if line { super::sidetabs::GUTTER - 2. } else { 0. })).pr(px(super::sidetabs::GUTTER)).h(crate::scale::tpx(super::sidetabs::ROW)).text_size(crate::scale::tpx(13.))
        .border_l_2().border_color(if on_page { accent } else { transparent_black().into() }).when(on_page, |d| d.bg(c("raise"))).cursor_pointer().hover(|s| s.bg(c("raise")))
        .can_drop({ let k = key.clone(); move |d: &dyn std::any::Any, _, _| d.downcast_ref::<crate::ui::DragRow>().is_some_and(|r| can_drop_unfile_on_project(&r.project, &r.folder, &k)) })
        .drag_over::<crate::ui::DragRow>({ let k = key.clone(); move |s, d: &crate::ui::DragRow, _, _| if can_drop_unfile_on_project(&d.project, &d.folder, &k) { s.bg(drop_tint).border_t_1().border_b_1().border_r_1().border_l_2().border_color(accent).text_color(accent) } else { s } })
        .on_drop(cx.listener({ let k = key.clone(); move |this, d: &crate::ui::DragRow, _, cx| {
            if can_drop_unfile_on_project(&d.project, &d.folder, &k) {
                this.go("thread-file", format!("{}\u{1f}", d.id), cx);
            }
        } }))
        .on_hover({ let p = pid.clone(); cx.listener(move |this, on: &bool, _, _| { if *on { this.screens.side_hover = Some(p.clone()) } else if this.screens.side_hover.as_deref() == Some(p.as_str()) { this.screens.side_hover = None } }) })
        .on_click(cx.listener(move |this, _, w, cx| { w.focus(&this.screens.side_focus); this.open_project(pid2.clone(), cx); }))
        .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
            // the hub's menu (Pin, New swarm, New folder, Rename, Badge, Open folder, Move to group ›, Make quiet, Remove project); an older hub sends none
            let mut hub_menu = crate::screens::ctxmenu::section_items(&menu);
            if running > 0 { for i in hub_menu.iter_mut().filter(|i| i.action == "proj-remove") { i.note = crate::screens::ctxmenu::RUNS.into() } }
            if !hub_menu.is_empty() { this.ctx_open(e.position, hub_menu, cx); return }
            /* i18n-ok: menu labels, drawn through trs */ let mut items = vec![crate::screens::ctxmenu::Item { label: if pinned { "Unpin project".into() } else { "Pin project".into() }, action: "project-pin".into(), value: key3.clone(), confirm: false, note: String::new() },
                /* i18n-ok: a menu label, drawn through trs */ crate::screens::ctxmenu::Item { label: "New swarm".into(), action: "swarm-new".into(), value: pid3.clone(), confirm: false, note: String::new() }];
            for g in groups.as_array().into_iter().flatten() {
                items.push(crate::screens::ctxmenu::Item { label: tf("gpui.sections.move.to", &[("group", crate::streamer::group_shown(&string(g, "label")).into())]), action: "group-move".into(), value: format!("{}\u{1f}{}", key3, string(g, "value")), confirm: false, note: String::new() });
            }
            this.ctx_open(e.position, items, cx);
        }))
        .children((!line).then_some(twisty))
        .child(if line { div().w(px(20.)).flex_shrink_0().flex().items_center().justify_center().child(crate::screens::badge::mark_sized(light, p, super::siderow::FOCUS_BADGE)).into_any_element() } else { crate::screens::badge::mark(light, p) })
        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(crate::streamer::project_shown(&string(p, "title"))))
        // on one other machine alone (the hub's `mark`): which
        .children(crate::screens::badge::machine_mark(light, &p["mark"], false, &format!("proj-{pid}")).map(|m| div().flex_shrink_0().group_hover(proj_group.clone(), |s| s.invisible()).child(m)))
        // what it waits on in the world, and when that asks ("Fab", "in 3d"; "due" in the waiting colour once it has)
        .children(life.wait.as_ref().map(|w| div().min_w_0().max_w(relative(0.5)).flex().items_center().gap(px(5.)).group_hover(proj_group.clone(), |s| s.invisible())
            .text_size(crate::scale::tpx(11.))
            .child(crate::ui::icon_label().text_color(c(super::siderow::WAIT)).child(trs(&w.tag)))
            .children((!w.when.is_empty()).then(|| crate::screens::siderow::sep(light)))
            .children((!w.when.is_empty()).then(|| crate::ui::icon_label().text_color(c(if w.over { super::siderow::WAIT } else { "dim" })).child(trs(&w.when))))))
        // how old it is, said only when that says something (the hub's `age`: nothing under a day), on a row with nothing live; a row that waits says when it asks instead
        .children((!life.age.is_empty() && running == 0 && needs_n == 0 && life.wait.as_ref().map_or(true, |w| w.when.is_empty())).then(|| div().flex_shrink_0().group_hover(proj_group.clone(), |s| s.invisible()).text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs(&life.age))))
        .children((!dots.is_empty()).then(|| div().flex().gap_1().items_center().children(dots)))
        // what of it runs (its rows are in Running): a count in the running colour, outlined as the Working label is
        // (a dot, not a boxed digit: the rows themselves are above; the number is in its tip)
        .children((running > 0 && needs_n == 0).then(|| div().id(SharedString::from(format!("prun-{pid}"))).flex_shrink_0().group_hover(proj_group.clone(), |s| s.invisible()).text_size(crate::scale::tpx(11.)).text_color(c("accent")).child(tf("gpui.sections.running", &[("n", running.into())]))))
        // what of it waits on the person (its rows are in Needs you): said in words, in the asking colour
        .children((needs_n > 0).then(|| div().flex_shrink_0().group_hover(proj_group.clone(), |s| s.invisible()).text_size(crate::scale::tpx(11.)).text_color(c("bad")).child(trs("Needs you"))))
        .when(pinned, |d| d.child(div().flex_shrink_0().group_hover(proj_group.clone(), |s| s.invisible()).child(crate::ui::ic(light, "pin", 12., "dim"))))
        // its buttons, under the pointer only and laid over the row's end on its hover colour: they take no width from the name at rest
        // (kept in the row, forty + signs were the loudest thing on the bench and cut a waiting project's name to two letters)
        .child(div().absolute().right(px(8.)).top_0().bottom_0().flex().items_center().gap_2().pl(px(6.)).invisible().group_hover(proj_group.clone(), { let raise = c("raise"); move |s| s.visible().bg(raise) })
        // Settle on a project that is ready (the hub's `settle`: it goes to Quiet), Resume on one that waits (`wake`)
        .children(life.press.as_ref().map(|(name, icon, tip, action, value)| {
            ctl.push(CtlEntry { id: format!("{name}:{pid}"), label: (*tip).into(), ctl: Ctl::Node(action.clone(), value.clone()) });
            let (action, value, name) = (action.clone(), value.clone(), *name);
            crate::ui::with_rect(div().id(SharedString::from(format!("{name}-{pid}"))), { let p = pid.clone(); move || format!("{name}:{p}") })
                .flex_shrink_0().w(px(16.)).h(px(16.)).flex().items_center().justify_center().cursor_pointer().hover(|s| s.bg(c("line")))
                .tooltip(crate::keys::tip(&trs(tip), "", light))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.go(&action, value.clone(), cx); }))
                .child(crate::art::icon(icon, 12., c("dim")))
        }))
        // New task folder in this project (hover-only beside + so the row stays uncluttered)
        .when(p["off"] != true && !key.is_empty(), |d| {
            let kf = key.clone();
            /* i18n-ok: a ctl label */ ctl.push(CtlEntry { id: format!("new-folder:{pid}"), label: "New folder".into(), ctl: Ctl::Node("folder-new-start".into(), kf.clone()) });
            d.child(crate::ui::with_rect(div().id(SharedString::from(format!("new-folder-{pid}"))), { let p = pid.clone(); move || format!("new-folder:{p}") })
                .cursor_pointer()
                .tooltip(crate::keys::tip_raw(&crate::i18n::t("gpui.sections.folder.new"), "", light))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.go("folder-new-start", kf.clone(), cx); }))
                .child(crate::ui::ic(light, "folder-plus", 14., "dim")))
        })
        // New thread in this project (a project also on linked machines: the + asks which machine)
        /* i18n-ok: a ctl id the drivers press */ .child(crate::ui::with_rect(div().id(SharedString::from(format!("new-{pid}"))), || "ui:New thread".to_string()).cursor_pointer().tooltip(crate::keys::tip("New thread", "", light)).on_click({ let (new_on, pidn) = (p["newOn"].clone(), pid.clone()); cx.listener(move |this, e: &ClickEvent, _, cx| { cx.stop_propagation();
            let items = crate::screens::ctxmenu::new_items(&pidn, &new_on); if items.len() > 1 { this.ctx_open(e.position(), items, cx); return }
            this.arm_new(cx); let _ = this.tx.try_send(crate::hub::Command::Action("new-thread".into(), pidn.clone())); cx.notify(); }) }).child(crate::ui::ic(light, "plus", 16., "dim"))))
        .into_any_element()
}

/// A project row's lifecycle as the hub sent it: what it waits on, its age, and the one press under the pointer.
#[derive(Debug, Default, PartialEq)]
pub struct Life { pub wait: Option<WaitMark>, pub age: String, /// (control name, icon, tip, action, value)
    pub press: Option<(&'static str, &'static str, &'static str, String, String)> }
#[derive(Debug, PartialEq)]
pub struct WaitMark { pub tag: String, pub when: String, pub over: bool }
/// Pure: the row's `waitTag`/`waitWhen`/`waitOver`, `age`, and its press: Resume (`wake`, action `project-wait`) on a project that waits, else
/// Settle (`settle` with `settleAction`) on one that is ready; none on any other row (an older hub sends none of these).
pub fn life_of(p: &Value) -> Life {
    let tag = string(p, "waitTag");
    let wait = (!tag.is_empty()).then(|| WaitMark { tag, when: string(p, "waitWhen"), over: p["waitOver"] == true });
    /* i18n-ok: a tip drawn through trs */ let press = if wait.is_some() && !string(p, "wake").is_empty() { Some(("project-resume", "bell", "Resume", "project-wait".to_string(), string(p, "wake"))) }
        /* i18n-ok: a tip drawn through trs */ else if p["settleReady"] == true && !string(p, "settle").is_empty() { Some(("project-settle", "check", "Settle", { let a = string(p, "settleAction"); if a.is_empty() { "project-archive".to_string() } else { a } }, string(p, "settle"))) }
        else { None };
    Life { wait, age: string(p, "age"), press }
}
/// When a snoozed row wakes, from the hub's span ("1d", "3h"): "in 1d" in the language in force (a span the catalog does not know stays as it is).
pub fn wakes_in(span: &str) -> String { if span.is_empty() || span == "now" { trs(span) } else { trs(&format!("in {span}")) } }
/// A line of the hub's made of phrases apart by " · " ("Fab · in 3d"), each drawn in the language in force.
pub fn phrases(text: &str) -> String { text.split(" \u{b7} ").map(trs).collect::<Vec<_>>().join(" \u{b7} ") }
/// The colour token of a section head's glyph: what asks red, what works blue, what waits amber, what finished green, the rest dim.
pub fn head_token(id: &str) -> &'static str { match id { "needs" => "bad", "running" => "accent", "waiting" => super::siderow::WAIT, "recent" => "ok", _ => "dim" } }
/// The colour of a section head's `summary` by its tone.
fn summary_color(light: bool, tone: &str) -> Hsla { theme::color(light, match tone { "wait" => super::siderow::WAIT, "ok" => "ok", "bad" => "bad", _ => "faint" }).into() }
/// A Running row at rest is one line (its dot says working or in the background, then its title and its project): the hub's label and lines are
/// dropped unless it is the thread on show, which keeps what it is doing under its title. Pure.
pub fn running_row(t: &Value, selected: bool) -> Value {
    let mut t = t.clone();
    if !selected { if let Some(o) = t.as_object_mut() { for k in ["label", "detail", "next", "refs", "checks"] { o.remove(k); } } }
    t
}

/// Subtle ~14% alpha tint of the theme's accent colour, for square-corner drop-target highlighting.
pub fn accent_tint(light: bool) -> gpui::Rgba {
    let mut col = theme::color(light, "accent");
    col.a = 0.14;
    col
}

/// Whether a dragged thread row may be dropped into this task folder (same project, not already in this folder).
pub fn can_drop_into_folder(drag_project: &str, drag_folder: &str, folder_project: &str, folder_id: &str) -> bool {
    !folder_project.is_empty() && drag_project == folder_project && drag_folder != folder_id
}

/// Whether a dragged thread row may be dropped onto this project header to un-file it back to top-level.
pub fn can_drop_unfile_on_project(drag_project: &str, drag_folder: &str, project_key: &str) -> bool {
    !project_key.is_empty() && drag_project == project_key && !drag_folder.is_empty()
}

/// A task folder row under a project: chevron + folder icon + name (or inline rename field) + plain count.
/// Dragging a thread of the same project over it highlights the row with an accent fill + 1px accent outline (square corners).
fn folder_row(this: &Backplane, cx: &mut Context<Backplane>, light: bool, fld: &Value, faded: bool, ctl: &mut Vec<CtlEntry>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let fid = string(fld, "id");
    let pkey = string(fld, "project");
    let title = crate::streamer::group_shown(&string(fld, "title"));
    let open = fld["open"] == true;
    let count = fld["count"].as_u64().unwrap_or(0);
    let menu = fld["menu"].clone();
    let renaming = crate::screens::siderow::renaming(&this.data, &fid, "folder");
    ctl.push(CtlEntry { id: format!("folder:{fid}"), label: title.clone(), ctl: Ctl::Node("folder-fold".into(), fid.clone()) });
    let accent = c("accent");
    let drop_tint = accent_tint(light);
    let (fid_click, fid_drop, pk_can, fid_can, pk_over, fid_over, pk_drop) = (fid.clone(), fid.clone(), pkey.clone(), fid.clone(), pkey.clone(), fid.clone(), pkey.clone());
    crate::ui::with_rect(div().id(SharedString::from(format!("pfolder-{fid}"))), { let f = fid.clone(); move || format!("folder:{f}") })
        .when(faded, |d| d.opacity(0.55))
        .flex().items_center().gap(px(5.)).pl(px(22.)).pr_3().h(crate::scale::tpx(super::sidetabs::ROW))
        .border_1().border_color(transparent_black())
        .text_size(crate::scale::tpx(12.)).text_color(c("dim")).cursor_pointer()
        .hover(|s| s.bg(c("raise")).text_color(c("text")))
        .can_drop(move |d: &dyn std::any::Any, _, _| d.downcast_ref::<crate::ui::DragRow>().is_some_and(|r| can_drop_into_folder(&r.project, &r.folder, &pk_can, &fid_can)))
        .drag_over::<crate::ui::DragRow>(move |s, d: &crate::ui::DragRow, _, _| {
            if can_drop_into_folder(&d.project, &d.folder, &pk_over, &fid_over) {
                s.bg(drop_tint).border_1().border_color(accent).text_color(accent)
            } else { s }
        })
        .on_drop(cx.listener(move |this, d: &crate::ui::DragRow, _, cx| {
            if can_drop_into_folder(&d.project, &d.folder, &pk_drop, &fid_drop) {
                this.go("thread-file", format!("{}\u{1f}{fid_drop}", d.id), cx);
            }
        }))
        .on_click(cx.listener(move |this, _, _, cx| { this.go("folder-fold", fid_click.clone(), cx); }))
        .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
            let items = crate::screens::ctxmenu::section_items(&menu);
            if !items.is_empty() { this.ctx_open(e.position, items, cx); }
        }))
        .child(crate::ui::ic(light, if open { "chevron-down" } else { "chevron-right" }, 12., "dim"))
        .child(crate::ui::ic(light, "folder", 13., "dim"))
        .child(if renaming {
            crate::screens::siderow::field(light, &this.screens.fields, &fid, this.screens.ctx.is_some() || this.screens.ctx_field.is_some())
        } else {
            div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(title).into_any_element()
        })
        .children((!renaming && count > 0).then(|| div().flex_shrink_0().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(count.to_string())))
        .into_any_element()
}

/// The project row Left and Right fold and unfold in the sidebar: the one under the pointer, else the project page on show, else the open
/// thread's project. (the action, the project's key, whether it is folded now), None when that row has nothing to fold.
pub fn fold_target(data: &Value, hover: Option<&str>, page: Option<&str>, sel: &str) -> Option<(String, String, bool)> {
    let pid = hover.map(String::from).or_else(|| page.map(String::from)).unwrap_or_else(|| crate::keys::project_of(data, sel));
    let p = find(data, &pid)?;
    let (action, folded) = (string(p, "fold"), p["folded"] == true);
    (!action.is_empty() && (folded || p["under"].as_u64().unwrap_or(0) > 0)).then(|| (action, string(p, "nav"), folded))
}

/// The collapsed-by-default `Done (N)` fold row under a project (count, open, toggle key), or None when folded or empty.
pub fn project_done_fold(p: &Value) -> Option<(u64, bool, String)> {
    if p["folded"] == true { return None }
    let n = p["doneCount"].as_u64().unwrap_or(0);
    let open = p["doneOpen"] == true;
    let toggle = string(p, "doneToggle");
    ((n > 0 || open) && !toggle.is_empty()).then_some((n, open, toggle))
}

/// Paint a press immediately, including while a picture from before the press is in flight.
/// The hub still owns the fold and its contents. Keep at most the last closed row so a
/// quick reopen can show its children without cloning them or waiting for the reply.
#[derive(Default)]
pub struct ProjectFold {
    pending: Option<(String, bool, std::time::Instant)>,
    last: Value,
}

fn row_for<'a>(data: &'a Value, key: &str) -> Option<&'a Value> {
    data["sections"].as_array()?.iter().filter(|s| s["kind"] == "projects")
        .flat_map(|s| s["rows"].as_array().into_iter().flatten()).find(|p| p["nav"] == key)
}

// The hub keeps the selected thread visible, including inside a collapsed folder.
fn shows_thread(p: &Value, selected: &str) -> bool {
    let same = |t: &Value| t["id"].as_str().and_then(|id| id.rsplit('|').next()) == Some(selected);
    !selected.is_empty() && p["threads"].as_array().into_iter().flatten()
        .chain(p["done"].as_array().into_iter().flatten())
        .chain(p["folders"].as_array().into_iter().flatten()
            .flat_map(|f| f["threads"].as_array().into_iter().flatten()))
        .any(same)
}

impl ProjectFold {
    fn closed(&self, p: &Value) -> bool {
        match &self.pending {
            Some((key, closed, _)) if p["nav"] == key.as_str() && p["fold"] == "project-fold" => *closed,
            _ => p["folded"] == true,
        }
    }

    fn contents<'a>(&'a self, p: &'a Value) -> &'a Value {
        if p["folded"] == true && p["nav"] == self.last["nav"] && p["id"] == self.last["id"] { &self.last } else { p }
    }

    pub fn picture(&mut self, old: &mut Value, new: &Value) {
        if let Some(key) = self.last["nav"].as_str() {
            if !row_for(new, key).is_some_and(|p| p["id"] == self.last["id"] && p["folded"] == true && p["under"] == self.last["under"]) {
                self.last = Value::Null;
            }
        }
        let Some((key, closed, _)) = &self.pending else { return };
        let Some(p) = row_for(new, key).filter(|p| p["fold"] == "project-fold") else { self.pending = None; return };
        if p["folded"] != *closed { return }
        if *closed {
            if let Some(row) = old.get_mut("sections").and_then(Value::as_array_mut).into_iter().flatten()
                .filter(|s| s["kind"] == "projects")
                .flat_map(|s| s.get_mut("rows").and_then(Value::as_array_mut).into_iter().flatten())
                .find(|r| r["nav"] == p["nav"] && r["id"] == p["id"] && r["folded"] == false && r["under"] == p["under"]) {
                self.last = row.take();
            }
        }
        self.pending = None;
    }
}

/// The plain rooms a project's row lists: none while it is folded.
pub fn rooms_under(p: &Value) -> impl Iterator<Item = &Value> { p["rooms"].as_array().filter(|_| p["folded"] != true).into_iter().flatten() }
/// A row's id without the hub it came through.
fn raw_id(r: &Value) -> String { let id = string(r, "id"); id.rsplit('|').next().unwrap_or(&id).to_string() }

impl Backplane {
    pub(crate) fn press_project_fold(&mut self, key: String, cx: &mut Context<Self>) {
        if self.tx.try_send(crate::whose::now("project-fold", &key)).is_err() { return }
        let Some(p) = row_for(&self.data, &key) else { return };
        let closed = !self.screens.parts.project_fold.closed(p);
        if closed && shows_thread(p, &self.selected) { return }
        let at = std::time::Instant::now();
        self.screens.parts.project_fold.pending = Some((key, closed, at));
        self.screens.parts.notify(Self::sidebar_projects_part, cx);
        // A refused press, lost connection or selected thread holding the project open
        // must not leave the preview in place. No repeated timer once the hub answers.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
            let _ = this.update(cx, |app, cx| {
                let parts = &mut app.screens.parts;
                if parts.project_fold.pending.as_ref().is_some_and(|p| p.2 == at) {
                    parts.project_fold.pending = None;
                    parts.notify(Self::sidebar_projects_part, cx);
                }
            });
        }).detach();
    }

    /// Left (fold: true) or Right on the sidebar: fold or unfold the project `fold_target` names; a row already so is left alone.
    pub(crate) fn key_fold(&mut self, fold: bool, cx: &mut Context<Self>) {
        let Some((action, key, folded)) = fold_target(&self.data, self.screens.side_hover.as_deref(), self.project_page.as_deref(), &self.selected) else { return };
        let closed = row_for(&self.data, &key).map_or(folded, |p| self.screens.parts.project_fold.closed(p));
        if closed != fold { self.go(&action, key, cx); }
    }
    /// The box a thread's title is typed in, while its row is being renamed.
    fn title_box(&self, light: bool, t: &Value) -> Option<AnyElement> {
        let id = string(t, "id");
        crate::screens::siderow::renaming(&self.data, &id, "thread").then(|| crate::screens::siderow::field(light, &self.screens.fields, &id, self.screens.ctx.is_some() || self.screens.ctx_field.is_some()))
    }
    // Offscreen threads cost only their height. Keep a live rename field mounted outside the viewport.
    fn project_thread(&self, cx: &mut Context<Self>, light: bool, rows: &mut Rows, ctl: &mut Vec<CtlEntry>,
                      t: &Value, pid: &str, faded: bool, in_folder: bool) {
        let line = crate::scale::tpx(super::sidetabs::ROW);
        let editing = super::siderow::renaming(&self.data, t["id"].as_str().unwrap_or(""), "thread");
        if !rows.editable(line, editing) { return }
        let mut row = t.clone();
        row["under"] = Value::Bool(true);
        if in_folder { row["inFolder"] = Value::Bool(true); }
        rows.put(self.side_thread(cx, light, &row, pid, "", faded, ctl));
    }
    /// The sections' rows, in the hub's order (Bub is drawn above them by the window).
    pub(crate) fn section_rows(&self, cx: &mut Context<Self>, light: bool, tab: &str, searching: bool, rows: &mut Rows, ctl: &mut Vec<CtlEntry>) {
        let c = |n: &str| theme::color(light, n);
        let (line, two) = (crate::scale::tpx(super::sidetabs::ROW), crate::scale::tpx(38.)); // a one-line row; a wait, a reminder, a swarm
        // the swarm page on show (its room), for the row's highlight (screens/swarm.rs draws the swarm rows)
        let open_room = if self.data["bot"]["kind"] == "room" { string(&self.data["bot"], "id") } else { String::new() };
        for s in self.data["sections"].as_array().into_iter().flatten() {
            // only this pane's sections (screens/sidetabs.rs); a search filters each pane's own
            if s["kind"] != "bub" && super::sidetabs::tab_of(s) != tab { continue }
            match s["kind"].as_str().unwrap_or("") {
                "bub" => continue,
                // a line of its own with no rows (Idle: what a week old can be settled, named in its head with the press that does it)
                "note" => rows.add(head_height(), || head(self, cx, light, s, ctl)),
                "threads" => {
                    rows.add(head_height(), || head(self, cx, light, s, ctl));
                    for t in s["rows"].as_array().into_iter().flatten() {
                        // a swarm that waits on the person: its own row (screens/swarm.rs), which opens the swarm's page
                        if t["kind"] == "swarm" { if rows.keeps(two) { for r in crate::screens::swarm::side_rows(cx, light, &serde_json::json!({"swarms": [t]}), &open_room, ctl) { rows.put(r); } } continue }
                        // a wait that is due: the project asks, with its answers in the row
                        if t["kind"] == "wait" { if rows.wants(two) { rows.put(crate::screens::siderow::wait_due_row(cx, light, t, ctl)); } continue }
                        let running = s["id"] == "running";
                        // (a title being typed is kept: its box has the keys)
                        let h = if running || !t["label"].is_string() { line } else { crate::scale::tpx(crate::screens::siderow::inbox_height(t)) };
                        let title_box = self.title_box(light, t);
                        if !rows.editable(h, title_box.is_some()) { continue }
                        let on_show = { let id = string(t, "id"); id.rsplit('|').next() == Some(self.selected.as_str()) && self.project_page.is_none() };
                        let t = &if running { running_row(t, on_show) } else { t.clone() };
                        if running {
                            let sub = if t["chat"] == true { String::new() } else { let s = string(t, "project"); if s.is_empty() { s } else { crate::streamer::project_shown(&s) } };
                            // (one dot colour in Running: every row there is at work, whether it works itself or watches what it started)
                            let mut r = running_row(t, false); r["status"] = serde_json::json!("active"); r["sideWidth"] = serde_json::json!(self.local.sidebar_px);
                            rows.put(crate::screens::siderow::compact_row(cx, light, &r, &sub, on_show, title_box, ctl)); continue
                        }
                        // no project name after the title: the sidebar is narrow and the title is what the person reads (sub " ": an Active-view row, so no tree chevron and no drag)
                        // a stop says so by its dot alone (the right column is the title's); an ask keeps its red word (approval, question)
                        let mut t = t.clone(); if matches!(t["want"].as_str(), Some("failed" | "stopped")) { t["want"] = serde_json::json!(""); }
                        // Running lists every project's work in one place, so each row names its project (faint, after the title)
                        // (a chat's section already says what it is: no "Chats" after every title)
                        let sub = if t["chat"] == true { String::new() } else { let s = string(&t, "project"); if s.is_empty() { s } else { crate::streamer::project_shown(&s) } };
                        // Recently finished: what the person has read is dimmed, so what they have not stands out
                        let read = s["id"] == "recent" && t["unread"] != true;
                        rows.put(self.side_thread(cx, light, &t, "", if sub.is_empty() { " " } else { &sub }, t["off"] == true || read, ctl));
                    }
                    // what a shut section holds past the rows it lists (New results: the hub's `more`): one faint line that opens it
                    let more = s["more"].as_u64().unwrap_or(0);
                    if more > 0 { let (toggle, sid) = (string(s, "toggle"), string(s, "id"));
                        rows.add(crate::scale::tpx(24.), || div().id(SharedString::from(format!("sec-more-{sid}"))).pl(px(super::sidetabs::GUTTER + 14.)).pr_3().h(crate::scale::tpx(24.)).flex().items_center().text_size(crate::scale::tpx(11.)).text_color(c("faint")).cursor_pointer()
                            .hover(|s| s.text_color(c("dim"))).child(trs(&format!("{more} more")))
                            .on_click(cx.listener(move |this, _, _, cx| { this.go("side-section", toggle.clone(), cx); })).into_any_element()); }
                }
                // Waiting: the projects that wait on the world, one line each, then the threads the person snoozed
                "waiting" => {
                    rows.add(head_height(), || head(self, cx, light, s, ctl));
                    for r in s["rows"].as_array().into_iter().flatten() {
                        if r["kind"] == "project" {
                            rows.add(line, || project(self, cx, light, r, false, true, ctl));
                            let qid = string(r, "id"); let pid = qid.rsplit_once('|').map_or(qid.as_str(), |(_, x)| x).to_string();
                            for t in r["threads"].as_array().into_iter().flatten() { rows.add(line, || { let mut t = t.clone(); t["under"] = serde_json::json!(true); self.side_thread(cx, light, &t, &pid, "", false, ctl) }); }
                            continue
                        }
                        let title_box = self.title_box(light, r);
                        if !rows.editable(line, title_box.is_some()) { continue }
                        let sub = if r["chat"] == true { String::new() } else { let p = string(r, "project"); if p.is_empty() { p } else { crate::streamer::project_shown(&p) } };
                        // a snoozed thread: one line, its clock, and when it wakes ("in 1d")
                        let mut t = running_row(r, false); t["ago"] = serde_json::json!(wakes_in(&string(r, "ago"))); t["sideWidth"] = serde_json::json!(self.local.sidebar_px);
                        let on_show = { let id = string(r, "id"); id.rsplit('|').next() == Some(self.selected.as_str()) && self.project_page.is_none() };
                        rows.put(crate::screens::siderow::compact_row(cx, light, &t, &sub, on_show, title_box, ctl));
                    }
                }
                // Reminders & tasks: what is coming up, each row drawn by screens/siderow.rs
                "agenda" => {
                    rows.add(head_height(), || head(self, cx, light, s, ctl));
                    for r in s["rows"].as_array().into_iter().flatten() { if rows.wants(two) { rows.put(crate::screens::siderow::agenda_row(cx, light, r)); } }
                }
                _ => {
                    let empty = s["rows"].as_array().map_or(true, |r| r.is_empty());
                    if s["id"] == "active" && empty && s["fold"] != true { continue }
                    rows.add(head_height(), || head(self, cx, light, s, ctl));
                    let faded = s["id"] == "quiet";
                    for p in s["rows"].as_array().into_iter().flatten() {
                        if rows.wants(line) { rows.put(project(self, cx, light, p, faded, false, ctl)); }
                        if self.screens.parts.project_fold.closed(p) { continue }
                        let p = self.screens.parts.project_fold.contents(p);
                        // its live swarms, above its threads (their members have no rows: the swarm stands for them)
                        for t in crate::screens::swarm::under_project(p) { if rows.keeps(two) { for r in crate::screens::swarm::side_rows(cx, light, &serde_json::json!({"swarms": [t]}), &open_room, ctl) { rows.put(r); } } }
                        // and its plain rooms, a line each (the hub sends none while it is folded; those of no one project are in the Crew pane)
                        for r in rooms_under(p) {
                            ctl.push(crate::screens::sidetabs::room_ctl(r));
                            if rows.wants(line) { rows.put(crate::screens::sidetabs::room_row(cx, light, r, raw_id(r) == open_room, 22.)); }
                        }
                        let pid = p["id"].as_str().unwrap_or("").rsplit('|').next().unwrap_or("");
                        for t in p["threads"].as_array().into_iter().flatten() {
                            self.project_thread(cx, light, rows, ctl, t, pid, faded, false);
                        }
                        for fld in p["folders"].as_array().into_iter().flatten() {
                            let editing = super::siderow::renaming(&self.data, fld["id"].as_str().unwrap_or(""), "folder");
                            if rows.editable(line, editing) {
                                rows.put(folder_row(self, cx, light, fld, faded, ctl));
                            }
                            for t in fld["threads"].as_array().into_iter().flatten() {
                                self.project_thread(cx, light, rows, ctl, t, pid, faded || t["faded"] == true, true);
                            }
                        }
                        if let Some((done_n, done_open, done_toggle)) = project_done_fold(p) {
                            /* i18n-ok: a ctl label */ ctl.push(CtlEntry { id: format!("project-done:{pid}"), label: format!("Done ({done_n})"), ctl: Ctl::Node("side-section".into(), done_toggle.clone()) });
                            let toggle_click = done_toggle.clone();
                            rows.add(crate::scale::tpx(24.), || crate::ui::with_rect(div().id(SharedString::from(format!("pdone-{pid}"))), { let p = pid.to_owned(); move || format!("project-done:{p}") })
                                .flex().items_center().gap_1().pl(px(22.)).pr_3().h(crate::scale::tpx(24.)).text_size(crate::scale::tpx(11.)).text_color(c("faint")).cursor_pointer().hover(|s| s.bg(c("raise")).text_color(c("dim")))
                                .child(crate::ui::ic(light, if done_open { "chevron-down" } else { "chevron-right" }, 12., "dim"))
                                .child(tf("gpui.sections.done", &[("n", done_n.into())]))
                                .on_click(cx.listener(move |this, _, _, cx| { this.go("side-section", toggle_click.clone(), cx); }))
                                .into_any_element());
                            if done_open {
                                for t in p["done"].as_array().into_iter().flatten() {
                                    self.project_thread(cx, light, rows, ctl, t, pid, true, false);
                                }
                            }
                        }
                    }
                }
            }
        }
        // (what follows the lists is always there: its height counts for nothing out of view)
        if tab == "focus" {
            if let Some(sm) = super::second_machine::prompt_el(cx, light, &self.data["secondMachinePrompt"]) {
                rows.put(div().px_2().pt_2().pb_2().child(sm).into_any_element());
            }
            if let Some(cards) = self.data["memoryConflicts"].as_array() {
                let uid = string(&self.data, "memoryConflictUid");
                let uid = if uid.is_empty() { "uber".to_string() } else { uid };
                for (ci, card) in cards.iter().enumerate() {
                    if let Some(el) = super::memory_conflicts::card_el(cx, light, uid.clone(), card, ci) {
                        rows.put(div().px_2().pt_1().pb_2().child(el).into_any_element());
                    }
                }
            }
            if super::focus::is_enabled(&self.data) {
                let pending = super::focus::pending_count(&self.screens.focus)
                    .max(self.data["focusPendingCount"].as_u64().unwrap_or(0));
                if pending > 0 {
                    rows.put(
                        div()
                            .id("side-exec-focus")
                            .mx_2()
                            .mt_2()
                            .px_2p5()
                            .py_2()
                            .bg(c("raise"))
                            .border_1()
                            .border_color(c("line"))
                            .cursor_pointer()
                            .hover(|s| s.border_color(c("accent")))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .on_click(cx.listener(|this, _, _, cx| {
                                super::focus::open(this, cx);
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(crate::ui::ic(light, "star", 13., "accent"))
                                    .child(
                                        div()
                                            .text_size(crate::scale::tpx(12.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c("text"))
                                            .child(trs("Executive Focus")),
                                    ),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .bg(c("accent"))
                                    .text_size(crate::scale::tpx(10.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c("bg"))
                                    .child(pending.to_string()),
                            )
                            .into_any_element(),
                    );
                }
            }
        }
        // Focus with nothing in it: a calm line, so an empty tab does not read as a broken one
        if rows.is_empty() && tab == "focus" && !searching {
            rows.put(div().pl(px(super::sidetabs::GUTTER)).pr_3().pt(px(14.)).text_size(crate::scale::tpx(12.)).text_color(c("faint")).child(trs("Nothing needs you. Nothing is running.")).into_any_element());
        }
    }
}

/// The project page's thread lists from the hub (`projectPage`: running, needs you, recent, done behind "Done (n)"), or None when the hub
/// sent none for this project.
pub fn page_lists(cx: &mut Context<Backplane>, light: bool, data: &Value, pid: &str, ctl: &mut Vec<CtlEntry>) -> Option<Vec<AnyElement>> {
    let pg = &data["projectPage"];
    let p = find(data, pid)?;
    if !pg.is_object() || pg["key"] != p["nav"] { return None }
    let c = |n: &str| theme::color(light, n);
    let mut out = vec![];
    for s in pg["sections"].as_array().into_iter().flatten() {
        let rows = s["rows"].as_array().cloned().unwrap_or_default();
        let fold = s["fold"] == true;
        if rows.is_empty() && !fold { continue }
        if fold && s["count"].as_u64().unwrap_or(0) == 0 { continue }
        let (id, title, open, toggle) = (string(s, "id"), string(s, "title"), s["open"] == true, string(s, "toggle"));
        if fold {
            for cid in fold_ids(&id, open) { ctl.push(CtlEntry { id: cid, label: title.clone(), ctl: Ctl::Node("side-section".into(), toggle.clone()) }); }
        }
        // (ruled and inset as the page's other section labels are, GOAL & NOTES and README under it: the fold's chevron is at the row's right end)
        let head = crate::ui::with_rect(div().id(SharedString::from(format!("page-sec-{id}"))), { let id = id.clone(); move || format!("page-section:{id}") });
        out.push(head.pt_5().pb_1().border_b_1().border_color(c("line")).flex().items_center().justify_between().text_size(crate::scale::tpx(11.)).text_color(c("faint"))
            .child(trs(&title).to_uppercase()).children(fold.then(|| crate::ui::ic(light, if open { "chevron-down" } else { "chevron-right" }, 14., "dim")))
            .when(fold, |d| { let key = toggle.clone(); d.cursor_pointer().focusable().tab_stop(true).focus(|s| s.text_color(c("accent")))
                .on_key_down(cx.listener(move |this, e: &KeyDownEvent, w, cx| if activates(e) { cx.stop_propagation(); w.prevent_default(); this.go("side-section", key.clone(), cx); }))
                .on_click(cx.listener(move |this, _, _, cx| { this.go("side-section", toggle.clone(), cx); })) }).into_any_element());
        for t in &rows {
            let id = string(t, "id"); let raw = id.rsplit('|').next().unwrap_or(&id).to_string();
            if t["off"] != true { ctl.push(CtlEntry { id: format!("page-thread:{raw}"), label: string(t, "title"), ctl: Ctl::Select(id.clone()) }); }
            let off = t["off"] == true;
            if t["kind"] == "swarm" { out.extend(crate::screens::swarm::side_rows(cx, light, &serde_json::json!({"swarms": [t]}), "", ctl)); continue }
            // a thread of this machine (the hub's `menu`) has its pin and its menu here too: the page is where every thread of the project is,
            // so it is where one is picked to stay in the sidebar (the pin shows on a pinned row, on hover on the others)
            let own = !off && t["menu"].as_array().map_or(false, |m| !m.is_empty());
            let pin_group = SharedString::from(format!("page-row-{id}"));
            let pin = own.then(|| super::siderow::pin_button_as(cx, light, t, pin_group.clone(), "page-pin"));
            if own { let (action, value) = super::siderow::pin_press(t); ctl.push(CtlEntry { id: format!("page-pin:{raw}"), label: action.into(), ctl: Ctl::Node(action.into(), value) }); }
            out.push(crate::ui::with_rect(div().id(SharedString::from(format!("page-thread-{raw}"))), { let r = raw.clone(); move || format!("page-thread:{r}") }).group(pin_group).flex().items_center().gap_2().px_2().h(crate::scale::tpx(30.)).border_b_1().border_color(c("line")).when(off, |d| d.opacity(0.55))
                .when(!off, |d| d.cursor_pointer().hover(|s| s.bg(c("raise"))))
                .when(own, |d| d.on_mouse_down(MouseButton::Right, { let (row, pid2) = (t.clone(), pid.to_string()); cx.listener(move |this, e: &MouseDownEvent, _, cx| { let items = crate::screens::ctxmenu::thread_items(&row, &pid2); this.ctx_open(e.position, items, cx); }) }))
                .child(super::siderow::dot(light, t)).child(div().flex_1().overflow_hidden().whitespace_nowrap().child(string(t, "title")))
                .children(pin)
                .children(crate::screens::badge::machine_mark(light, &t["mark"], false, &id))
                .child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(if string(t, "say").is_empty() { trs(&string(t, "ago")) } else { trs(&string(t, "say")) }))
                .when(!off, |d| { let key = id.clone(); d.focusable().tab_stop(true).focus(|s| s.bg(c("raise")))
                    .on_key_down(cx.listener(move |this, e: &KeyDownEvent, w, cx| if activates(e) { cx.stop_propagation(); w.prevent_default(); this.select(key.clone(), w, cx); }))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| this.select(id.clone(), window, cx))) }).into_any_element());
        }
    }
    // the project's plain rooms, whatever the sidebar's row of it lists (one that waits, or is in a shut section, lists none)
    let rooms: Vec<&Value> = pg["rooms"].as_array().into_iter().flatten().collect();
    if !rooms.is_empty() {
        out.push(div().pt_5().pb_1().border_b_1().border_color(c("line")).text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs("Rooms").to_uppercase()).into_any_element());
        for r in rooms { ctl.push(crate::screens::sidetabs::room_ctl(r)); out.push(crate::screens::sidetabs::room_row(cx, light, r, false, 0.)); }
    }
    Some(out)
}
/// A fold of the page's lists as a driver presses it: `page-section:<id>` toggles; `page-section:<id>:open` is there only while it is folded
/// (`:close` only while open), so a driver that needs a thread filed under Done opens it without knowing how the person left it.
fn fold_ids(id: &str, open: bool) -> [String; 2] { [format!("page-section:{id}"), format!("page-section:{id}:{}", if open { "close" } else { "open" })] }
/// Enter or Space on a focused row of the page's lists presses it, as a click does.
fn activates(e: &KeyDownEvent) -> bool { matches!(e.keystroke.key.as_str(), "enter" | "space") }

#[cfg(test)]
mod tests {
    use super::*;  use core::prelude::v1::test;
    #[test]
    fn project_fold_preview_survives_an_old_picture_and_reopens_with_the_last_rows() {
        use serde_json::json;
        let data = |closed: bool| json!({"sections":[{"kind":"projects","rows":[{
            "id":"h|p","nav":"desk/p","fold":"project-fold","folded":closed,"under":2,
            "threads":if closed {json!([])} else {json!([{"id":"h|active"}])},
            "done":if closed {json!([])} else {json!([{"id":"h|settled"}])},
            "rooms":if closed {json!([])} else {json!([{"id":"h|room"}])}
        }]}]});
        let mut state = ProjectFold::default();
        let mut open = data(false);
        let mut closed = data(true);
        let key = "desk/p";
        let row = row_for(&open, key).unwrap();
        assert!(shows_thread(row, "active") && shows_thread(row, "settled"));
        assert!(!shows_thread(row, "other"));
        assert!(shows_thread(&json!({"folders":[{"threads":[{"id":"h|filed"}]}]}), "filed"));
        state.pending = Some((key.into(), true, std::time::Instant::now()));
        state.picture(&mut open, &data(false));
        assert!(state.closed(row_for(&open, key).unwrap()));
        state.picture(&mut open, &closed);
        assert!(state.pending.is_none());
        state.pending = Some((key.into(), false, std::time::Instant::now()));
        let row = row_for(&closed, key).unwrap();
        assert!(!state.closed(row));
        assert_eq!(state.contents(row)["threads"][0]["id"], "h|active");
        assert_eq!(state.contents(row)["done"][0]["id"], "h|settled");
        assert_eq!(rooms_under(state.contents(row)).map(raw_id).collect::<Vec<_>>(), ["room"]);
        state.picture(&mut closed, &data(false));
        assert!(state.pending.is_none() && state.last.is_null());
    }

    #[test] fn a_folded_project_lists_no_swarm_and_no_room() {
        let mut p = serde_json::json!({"folded": false, "running": 1, "swarms": [{"name": "Placement", "state": "active", "working": 2}, {"name": "Old", "state": "done"}, {"name": "Away", "state": "active", "settled": true}], "rooms": [{"id": "h|r1", "name": "amp-review"}]});
        let under = |p: &Value| (crate::screens::swarm::under_project(p).map(|x| string(x, "name")).collect::<Vec<_>>(), rooms_under(p).map(raw_id).collect::<Vec<_>>());
        assert_eq!(under(&p), (vec!["Placement".to_string()], vec!["r1".to_string()]));
        p["folded"] = true.into();
        assert_eq!(under(&p), (vec![], vec![]), "a working swarm folds away too: the project's row says it runs");
        assert_eq!(under(&serde_json::json!({})), (vec![], vec![]), "an older hub sends no rooms");
    }
    #[test] fn folder_drop_predicates_gate_same_project_and_unfile_targets() {
        assert!(can_drop_into_folder("k1", "", "k1", "f1"));
        assert!(can_drop_into_folder("k1", "f2", "k1", "f1"));
        assert!(!can_drop_into_folder("k1", "f1", "k1", "f1"), "dropping onto own folder does not highlight");
        assert!(!can_drop_into_folder("k2", "", "k1", "f1"), "cross-project folder does not highlight");
        assert!(!can_drop_into_folder("k1", "", "", "f1"));
        assert!(can_drop_unfile_on_project("k1", "f1", "k1"));
        assert!(!can_drop_unfile_on_project("k1", "", "k1"), "unfiled thread does not highlight project row");
        assert!(!can_drop_unfile_on_project("k2", "f1", "k1"), "cross-project thread does not highlight project row");
        let dark = accent_tint(false); let light = accent_tint(true);
        assert!((dark.a - 0.14).abs() < 1e-4 && (light.a - 0.14).abs() < 1e-4);
    }
}
