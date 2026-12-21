//! Pieces of a sidebar row that follow 0.14: the status dot (working blue, finished green, wanting the person red, waiting on its subagents
//! the waiting colour, idle grey; `style.css` .dot.* of 0.14) and the rename field drawn in the row itself (a right click's or the ▾ menu's
//! Rename: the hub's `renaming`, no page over the window). The hub decides the status word and what is being renamed; this only draws.
use super::settings::FieldSlot;
use crate::{hub::Command, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::collections::HashMap;

/// How a row's dot is drawn: its colour token, whether it is round (0.14: work, finished and idle are round; a block or a failure square) and
/// whether it is only an outline (a failed turn waits on nothing: r01).
#[derive(Debug, PartialEq)]
pub struct Dot { pub token: &'static str, pub round: bool, pub hollow: bool }

/// The dot for a row's `status` (the hub's signal word) and `state` (its turn: run, fail, stop, idle).
pub fn dot_of(status: &str, state: &str) -> Dot {
    let d = |token, round, hollow| Dot { token, round, hollow };
    match status {
        "blocked" => d("bad", false, false),
        "failed" => d("bad", false, true),
        "stalled" => d("warn", false, false),
        "active" | "working" => d("accent", true, false),
        // waiting on subagents or work it started: not finished, not idle
        "waiting" | "monitoring" => d("waiting", true, false),
        "finished" => d("ok", true, false),
        "inactive" | "settled" | "stopped" => d("faint", true, false),
        _ => match state { "run" => d("accent", true, false), "fail" => d("bad", false, true), _ => d("faint", true, false) },
    }
}

/// The colour token of a row's glyph: its tone's (the hub's `tone`: asks red, works blue, waits amber, finished green), else its dot's.
pub fn glyph_token(t: &Value) -> &'static str {
    match t["tone"].as_str().unwrap_or("") { "bad" => "bad", "run" => "accent", "wait" => "waiting", "ok" => "ok",
        _ => if t["status"] == "snoozed" { "dim" } else { dot_of(t["status"].as_str().unwrap_or(""), t["state"].as_str().unwrap_or("")).token } }
}
/// The width of a row's glyph slot (its icon is 12 px), so every row's title starts on one edge.
pub const GLYPH: f32 = 14.;
/// The size of a project badge on Focus rows (larger than the 14 px project-tree mark so projects read at a glance).
pub const FOCUS_BADGE: f32 = 18.;
/// Whether a thread row carries its project's badge (`icon` or `css`: sent on Focus rows).
pub fn has_project_badge(t: &Value) -> bool {
    t["icon"].as_str().is_some_and(|s| !s.is_empty()) || t["css"].as_str().is_some_and(|s| !s.is_empty())
}
/// A row's leading mark: on Focus rows, the project's own larger badge (or chat icon for project-free Chats); elsewhere, its status glyph or 6 px dot.
pub fn dot(light: bool, t: &Value) -> AnyElement {
    if has_project_badge(t) {
        return div().w(px(20.)).flex_shrink_0().flex().items_center().justify_center().child(super::badge::mark_sized(light, t, FOCUS_BADGE)).into_any_element()
    }
    if t["chat"] == true {
        return div().w(px(20.)).flex_shrink_0().flex().items_center().justify_center().child(crate::art::icon("message-square", 15., theme::color(light, "dim"))).into_any_element()
    }
    let g = t["glyph"].as_str().unwrap_or("");
    let g = if g.is_empty() && t["status"] == "snoozed" { "clock" } else { g };
    if !g.is_empty() {
        return div().w(px(GLYPH)).flex_shrink_0().flex().items_center().justify_center().child(crate::art::icon(super::badge::glyph_name(g), 12., theme::color(light, glyph_token(t)))).into_any_element()
    }
    let k = dot_of(t["status"].as_str().unwrap_or(""), t["state"].as_str().unwrap_or(""));
    let col = theme::color(light, k.token);
    div().w(px(GLYPH)).flex_shrink_0().flex().justify_center().child(div().size(px(6.)).when(k.round, |d| d.rounded_full()).when(k.hollow, |d| d.border_1().border_color(col)).when(!k.hollow, |d| d.bg(col))).into_any_element()
}

/// Whether the hub's open rename is this row's (`qid`, the row's qualified id) of this kind ("thread" or "project").
pub fn renaming(data: &Value, qid: &str, kind: &str) -> bool {
    let r = &data["renaming"];
    if !r.is_object() { return false }
    let k = match r["kind"].as_str().filter(|s| !s.is_empty()) {
        Some(k) => k,
        None => if r["title"].as_str().is_some_and(|t| t.contains("project")) { "project" } else { "thread" },
    };
    fn raw(s: &str) -> &str { s.rsplit('|').next().unwrap_or("") }
    k == kind && raw(r["id"].as_str().unwrap_or("")) == raw(qid)
}

/// Whether a row will draw the rename: the thread's or project's row is in the sidebar's picture (and the sidebar is open).
pub fn rename_in_sidebar(data: &Value, sidebar_open: bool) -> bool {
    let r = &data["renaming"];
    if !r.is_object() || !sidebar_open { return false }
    let raw = r["id"].as_str().unwrap_or("").rsplit('|').next().unwrap_or("");
    // the hub's sections draw a thread's or task folder's title box in its row, never a project's or a group's (those take the bar)
    if crate::screens::sections::on(data) { return matches!(r["kind"].as_str().unwrap_or(""), "thread" | "folder") && walk(&data["sections"], raw) }
    fn walk(v: &Value, raw: &str) -> bool {
        match v {
            Value::Object(m) => m.get("id").and_then(Value::as_str).map_or(false, |id| id.rsplit('|').next() == Some(raw) && m.contains_key("title")) || m.values().any(|x| walk(x, raw)),
            Value::Array(a) => a.iter().any(|x| walk(x, raw)),
            _ => false,
        }
    }
    let projects = data["projects"].as_array().into_iter().flatten().any(|p| {
        let head = p["id"].as_str().map_or(false, |id| id.rsplit('|').next() == Some(raw));
        head || (p["closed"] != true && walk(p, raw)) // a folded project draws its head alone
    });
    projects || ["active", "activeSettled", "legacy"].iter().any(|k| walk(&data[*k], raw))
}

/// The title box in place of a row's title: Enter keeps it, Esc leaves it (the window's own keys: settings::submit, close_question).
/// A press in it never selects or drags the row. A left press anywhere else takes the keys from it (unless a menu is open: its Paste is
/// for the box), and the window then saves a changed title or drops the rename (ui.rs, `rename_was`); the bar's own buttons say which.
pub fn field(light: bool, fields: &HashMap<String, FieldSlot>, id: &str, menu: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let input = fields.get("title").map(|s| s.input.clone());
    div().id(SharedString::from(format!("rename-{id}")))
        .when_some(input.filter(|_| !menu && id != "bar"), |d, input| d.on_mouse_down_out(move |e, window, cx| {
            if e.button == MouseButton::Left && input.focus_handle(cx).is_focused(window) { window.blur(); }
        }))
        .flex_1().min_w_0().h(crate::scale::tpx(22.)).px_1().flex().items_center().border_1().border_color(c("accent")).bg(c("view")).text_size(crate::scale::tpx(12.))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .children(fields.get("title").map(|s| s.input.clone())).into_any_element()
}

/// The rename when no row can show it (its project folded, the sidebar shut): a small bar at the top of the main column, never the whole of it.
pub fn bar(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, data: &Value, sidebar_open: bool) -> Option<AnyElement> {
    let r = &data["renaming"];
    if !r.is_object() || rename_in_sidebar(data, sidebar_open) { return None }
    let c = |n: &str| theme::color(light, n);
    let id = string(r, "id");
    let btn = |id: &'static str, label: String| div().id(id).px_2().h(crate::scale::tpx(22.)).flex().items_center().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1().border_color(c("line")).bg(c("raise")).hover(|s| s.bg(c("panel"))).child(label);
    Some(div().id("rename-bar").absolute().top_0().left_0().right_0().flex().items_center().gap_2().px_3().py_1().border_b_1().border_color(c("line")).bg(c("panel")).occlude()
        .child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(string(r, "title")))
        .child(div().flex_1().max_w(px(520.)).flex().child(field(light, fields, "bar", true)))
        .child(btn("rename-bar-no", string(r, "no")).on_click(cx.listener(|this, _, _, cx| { let _ = this.tx.try_send(crate::hub::Command::Action("rename-no".into(), String::new())); cx.notify(); })))
        .child(btn("rename-bar-yes", string(r, "yes")).on_click(cx.listener(move |this, _, _, cx| {
            super::settings::flush_fields(this);
            let text = this.screens.fields.get("title").map(|s| s.input.read(cx).content.to_string()).unwrap_or_default();
            if let Some(c) = super::tools::rename_save(&id, &text) { let _ = this.tx.try_send(c); }
            cx.notify();
        }))).into_any_element())
}

/// The height of the sidebar's fold row (the fold chevron, the search box, Add project), and of the folded strip's unfold row, so the chevron
/// sits on the same spot folded and unfolded (0.14 style.css .side-fold / .side-strip).
pub const FOLD_ROW: f32 = 34.;
/// The sidebar's first row: the fold chevron, the machine's name (the hub picker) and New chat, Add project; the folded strip's unfold row is as tall.
pub const HOST_ROW: f32 = 30.;
/// The project badges the folded strip shows: (raw project id, title, the project) in the sidebar's order.
/// The press a row's pin makes: Unpin on a pinned row, Pin on the others (the hub's `row-pin` / `row-unpin`, the context menu's too).
pub fn pin_press(t: &Value) -> (&'static str, String) { (if t["pinned"].as_bool().unwrap_or(false) { "row-unpin" } else { "row-pin" }, t["id"].as_str().unwrap_or("").to_string()) }
/// A thread row's pin: drawn on a pinned row, shown on hover on the others; a press pins or unpins and does not select the row.
pub fn pin_button(cx: &mut Context<Backplane>, light: bool, t: &Value, group: SharedString) -> AnyElement { pin_button_as(cx, light, t, group, "pin") }
/// The same pin under another control name (`<name>:<thread>`): a project page's row and the sidebar's row of one thread are both on screen.
pub fn pin_button_as(cx: &mut Context<Backplane>, light: bool, t: &Value, group: SharedString, name: &'static str) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let (action, value) = pin_press(t); let pinned = action == "row-unpin";
    /* i18n-ok: the context menu's words, drawn through trs */ let tip = crate::i18n::trs(if pinned { "Unpin" } else { "Pin" });
    let raw = value.rsplit('|').next().unwrap_or("").to_string();
    crate::ui::with_rect(div().id(SharedString::from(format!("{name}-{group}"))), move || format!("{name}:{raw}")).flex_shrink_0().w(px(16.)).h(px(16.)).flex().items_center().justify_center().cursor_pointer()
        .when(!pinned, |d| d.invisible().group_hover(group, |s| s.visible()))
        .tooltip(crate::keys::tip(&tip, "", light))
        .child(crate::art::icon("pin", 12., c(if pinned { "dim" } else { "faint" })))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action(action.into(), value.clone())); cx.stop_propagation(); cx.notify(); }))
        .into_any_element()
}

/// A row's status label (the hub's `label` and `tone`): a short word in its tone's colour, filled when it asks the person (Approve, Input,
/// Sign in), outlined otherwise. Read at a glance where a 6 px dot was not. `None` for a row with nothing to say.
pub struct Pill { text: String, token: &'static str, filled: bool, light: bool }
pub fn pill(light: bool, t: &Value) -> Option<Pill> {
    let text = string(t, "label"); if text.is_empty() { return None }
    let token = pill_token(t["tone"].as_str().unwrap_or(""));
    Some(Pill { filled: t["word"] == "needs", text, token, light })
}
/// The lines an Inbox row has under its title and its label line: the hub's `detail` (what it asks, the step it is on, what it did) and `next`
/// (the decision it leaves the person). Present/home.rs writes them; a row with neither is the two lines it was.
pub fn inbox_extra(t: &Value) -> usize {
    ["detail", "next"].iter().filter(|k| t[*k].as_str().is_some_and(|s| !s.trim().is_empty())).count()
}
/// An Inbox row's height at scale 1: title and label line with room above and below (42), and 16 for each line of `inbox_extra`.
pub fn inbox_height(t: &Value) -> f32 { 42. + 16. * inbox_extra(t) as f32 }
/// How the hub's `checks` word reads on a row: its mark and colour token ("passed": a tick in the ok colour, "failed": a cross in the bad one).
pub fn checks_mark(word: &str) -> Option<(&'static str, &'static str)> { match word { "passed" => Some(("\u{2713}", "ok")), "failed" => Some(("\u{d7}", "bad")), _ => None } }
/// What a row's label line says after its project: the pull requests and commits it names (`refs`), each opening its link
/// in the browser when it has one (a press on one does not select the row).
pub fn inbox_facts(light: bool, t: &Value, id: &str) -> Vec<AnyElement> {
    let mut out = vec![];
    for (i, r) in t["refs"].as_array().into_iter().flatten().take(3).enumerate() {
        let (label, url) = (string(r, "label"), string(r, "url")); if label.is_empty() { continue }
        let chip = div().id(SharedString::from(format!("ref-{id}-{i}"))).flex_shrink_0().text_size(crate::scale::tpx(11.)).text_color(theme::color(light, "dim")).child(label);
        out.push(if url.is_empty() { chip.into_any_element() } else {
            let (accent, u) = (theme::color(light, "accent"), url.clone());
            chip.cursor_pointer().hover(move |s| s.text_color(accent)).tooltip(crate::keys::tip_raw(&url, "", light))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_click(move |_, _, cx| { cx.open_url(&u); cx.stop_propagation(); }).into_any_element() });
    }
    out
}
/// The lines of `inbox_extra`: the detail in the dim colour, then "Next: …" with its word in the accent colour. One line each, cut with an ellipsis.
pub fn inbox_lines(light: bool, t: &Value) -> Vec<AnyElement> {
    let line = || div().w_full().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(11.)).line_height(crate::scale::tpx(16.));
    let detail = t["detail"].as_str().unwrap_or("");
    let next = t["next"].as_str().unwrap_or("");
    let mut out = Vec::with_capacity(2);
    if !detail.trim().is_empty() { out.push(line().text_color(theme::color(light, "dim")).child(crate::streamer::shown(detail)).into_any_element()); }
    if !next.trim().is_empty() { out.push(line().flex().gap(px(4.)).text_color(theme::color(light, "text"))
        .child(div().flex_shrink_0().text_color(theme::color(light, "accent")).child(format!("{}:", crate::i18n::t("gpui.f.next"))))
        .child(div().min_w_0().overflow_hidden().text_ellipsis().child(crate::streamer::shown(next))).into_any_element()); }
    out
}
/// An agenda row's status as a label and its colour token: a task's doing, blocked or to do, a reminder that is due. None for a reminder still to come.
pub fn agenda_label(kind: &str, status: &str) -> Option<(&'static str, &'static str)> {
    match (kind, status) { ("task", "doing") => Some(("inbox.task.doing", "accent")), ("task", "blocked") => Some(("inbox.task.blocked", "bad")), ("task", _) => Some(("inbox.task.todo", "dim")),
        ("reminder", "due") => Some(("inbox.reminder.due", "waiting")), _ => None }
}
/// A row of Reminders & tasks (the hub's `agenda` section: present/home.rs): a bell for a reminder, a tick for a task, its title, then its label,
/// when it is due and the project or bot it belongs to. A reminder opens its bot's thread (`nav`); a task opens nothing.
pub fn agenda_row(cx: &mut Context<Backplane>, light: bool, r: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let id = r["id"].as_str().unwrap_or("");
    let kind = r["kind"].as_str().unwrap_or("");
    let nav = string(r, "nav");
    let place = match r["project"].as_str().filter(|p| !p.is_empty()) {
        Some(p) => crate::streamer::project_shown(p),
        None => string(r, "owner"),
    };
    let label = agenda_label(kind, r["status"].as_str().unwrap_or(""));
    let row = div().id(SharedString::from(format!("agenda-{id}"))).flex().items_center().gap_2().pl(px(super::sidetabs::GUTTER - 4.)).pr(px(super::sidetabs::GUTTER)).h(crate::scale::tpx(38.))
        .child(div().flex_shrink_0().w(px(14.)).flex().justify_center().child(crate::art::icon(if kind == "reminder" { "bell" } else { "check" }, 12., c("dim"))))
        .child(div().flex_1().min_w_0().flex().flex_col().justify_center().gap(px(1.))
            .child(div().w_full().overflow_hidden().whitespace_nowrap().text_ellipsis().line_height(crate::scale::tpx(18.)).child(crate::streamer::shown(r["title"].as_str().unwrap_or(""))))
            .child(div().flex().items_center().gap(px(6.)).min_w_0().overflow_hidden().whitespace_nowrap().text_size(crate::scale::tpx(11.)).line_height(crate::scale::tpx(16.)).text_color(c("faint"))
                .children(label.map(|(key, token)| div().flex_shrink_0().text_color(c(token)).child(crate::i18n::t(key))))
                .children(r["when"].as_str().filter(|w| !w.is_empty()).map(|w| div().flex_shrink_0().text_color(c("dim")).child(w.to_string())))
                .children((!place.is_empty()).then(|| div().min_w_0().overflow_hidden().text_ellipsis().child(place)))));
    if nav.is_empty() { return row.into_any_element() }
    row.cursor_pointer().hover(move |s| s.bg(theme::color(light, "raise"))).on_click(cx.listener(move |this, _, window, cx| this.select(nav.clone(), window, cx))).into_any_element()
}
/// A one-line thread row of the sections' lists (Running at rest, a snoozed thread in Waiting): its dot in the gutter, then its title on the
/// same left edge as every two-line row's, its project (faint) and its age; under the pointer its actions lie over the row's end. A press
/// opens the thread, a right press its menu.
/// Whether a one-line row has room for its project after its whole title, in a sidebar `side` px wide: the title is never cut to make room
/// for the project, and a project is named whole or (a long one) cut in a column of its own, never as a lone ellipsis. Pure; widths are
/// the mono face's at scale 1 (13 px title, 11 px project).
pub fn project_fits(title: &str, sub: &str, side: f32) -> bool {
    if !side.is_finite() { return false }
    let sub = sub.trim();
    if sub.is_empty() { return false }
    let room = side - 2. * super::sidetabs::GUTTER - 14. - 36. - 16.; // the gutters, the dot and its gap, the age, the gaps
    let (t, s) = (title.chars().count() as f32 * 7.8, sub.chars().count().min(9) as f32 * 6.6);
    t + s <= room
}
pub fn compact_row(cx: &mut Context<Backplane>, light: bool, t: &Value, sub: &str, selected: bool, ctl: &mut Vec<crate::script::CtlEntry>) -> AnyElement {
    let title = t["title"].as_str().unwrap_or("");
    let sub = if project_fits(title, sub, t["sideWidth"].as_f64().unwrap_or(264.) as f32) { sub.trim() } else { "" };
    let c = |n: &str| theme::color(light, n);
    let id = string(t, "id"); let raw = id.rsplit('|').next().unwrap_or("").to_string();
    let off = t["off"] == true;
    if !off { ctl.push(crate::script::CtlEntry { id: format!("thread:{raw}"), label: title.to_string(), ctl: crate::script::Ctl::Select(id.clone()) }); }
    let group = SharedString::from(format!("row-in-{id}"));
    let raise = c("raise");
    crate::ui::with_rect(div().id(SharedString::from(format!("thread-in-{id}"))), move || format!("thread:{raw}"))
        .group(group.clone()).relative().flex().items_center().gap(px(8.)).pl(px(super::sidetabs::GUTTER - 2.)).pr(px(super::sidetabs::GUTTER)).h(crate::scale::tpx(super::sidetabs::ROW)).when(off, |d| d.opacity(0.55))
        .border_l_2().border_color(if selected { c("accent") } else { transparent_black().into() }).when(selected, |d| d.bg(raise)).cursor_pointer().hover(move |s| s.bg(raise))
        .when(!off, |d| d.on_mouse_down(MouseButton::Left, cx.listener({ let sid = id.clone(); move |this, _, window, cx| this.select(sid.clone(), window, cx) })))
        .on_mouse_down(MouseButton::Right, { let row = t.clone(); cx.listener(move |this, e: &MouseDownEvent, _, cx| { let items = crate::screens::ctxmenu::thread_items(&row, ""); this.ctx_open(e.position, items, cx); }) })
        .child(dot(light, t))
        // the title has the row; its project is a short column at its end (whole or cut at the column, never mid-row), then its age
        // the title has the row: its project takes only the room the title leaves (a column of 64 at most, cut at its end, gone before the
        // title loses a letter to it), then its age. Under the pointer the project and the age give their place whole to the row's actions
        .child(div().flex_shrink().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(title.to_string()))
        .child(div().flex_1().min_w_0().flex().justify_end().group_hover(group.clone(), |s| s.min_w(px(40.)))
            .children((!sub.is_empty()).then(|| {
                let proj_id = string(t, "projectId");
                let accent = c("accent");
                div().id(SharedString::from(format!("cproj-{id}"))).group_hover(group.clone(), |s| s.invisible()).min_w_0().max_w(crate::scale::tpx(76.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(11.)).text_color(c("dim"))
                    .when(!proj_id.is_empty(), |d| d.cursor_pointer().hover(move |s| s.text_color(accent).underline())
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.open_project(proj_id.clone(), cx); })))
                    .child(sub.to_string())
            })))
        .children(crate::screens::badge::machine_mark(light, &t["mark"], false, &id))
        .child(div().flex_shrink_0().group_hover(group.clone(), |s| s.invisible()).text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(crate::i18n::trs(t["ago"].as_str().unwrap_or(""))))
        .child(actions_of(cx, light, t, group.clone(), &hover_actions(t)).absolute().right(px(8.)).top_0().bottom_0().pl(px(4.)).pr(px(2.)).group_hover(group, move |s| s.bg(raise)))
        .into_any_element()
}
/// The faint point between two facts of a row's second line ("Approve · ecc83-preamp · 22m").
pub fn sep(light: bool) -> Div { div().flex_shrink_0().text_color(theme::color(light, "faint")).child("\u{b7}") }
/// A wait that is due, in Needs you (the hub's row of `kind` "wait": present/sections.rs `wait_due_row`): the project's name, then what it
/// waited on as its label, how long, and the question; its answers (`actions`: Resume, +3 days) are small buttons under the pointer (three
/// filled buttons at rest were the loudest thing in a calm list). A press on the row opens the project's page.
pub fn wait_due_row(cx: &mut Context<Backplane>, light: bool, t: &Value, ctl: &mut Vec<crate::script::CtlEntry>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let (id, page) = (string(t, "id"), string(t, "page"));
    let pid = page.rsplit('|').next().unwrap_or("").to_string();
    // its answers (Resume, +3 days), plain words at the end of its second line: the first in the accent, the others dim
    let mut buttons = div().flex_shrink_0().flex().items_center().gap(px(2.));
    for (i, a) in t["actions"].as_array().into_iter().flatten().enumerate() {
        let (label, action, value) = (string(a, "label"), string(a, "action"), string(a, "value"));
        ctl.push(crate::script::CtlEntry { id: format!("wait-act:{pid}:{i}"), label: label.clone(), ctl: crate::script::Ctl::Node(action.clone(), value.clone()) });
        buttons = buttons.child(crate::ui::with_rect(div().id(SharedString::from(format!("wait-act-{id}-{i}"))), { let p = pid.clone(); move || format!("wait-act:{p}:{i}") })
            .px(px(4.)).h(px(16.)).flex().items_center().text_size(crate::scale::tpx(11.)).text_color(c(if i == 0 { "accent" } else { "dim" })).cursor_pointer()
            .hover(move |s| s.bg(theme::color(light, "line")).text_color(theme::color(light, "text")))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.go(&action, value.clone(), cx); }))
            .child(crate::i18n::trs(&label)));
    }
    crate::ui::with_rect(div().id(SharedString::from(format!("wait-{id}"))), { let p = pid.clone(); move || format!("wait:{p}") })
        .flex().items_center().pl(px(super::sidetabs::GUTTER - 2.)).pr(px(super::sidetabs::GUTTER - 4.)).h(crate::scale::tpx(38.)).border_l_2().border_color(transparent_black()).cursor_pointer().hover(move |s| s.bg(theme::color(light, "raise")))
        .on_click(cx.listener(move |this, _, _, cx| this.open_project(pid.clone(), cx)))
        .gap(px(8.)).child(div().w(px(20.)).flex_shrink_0().flex().items_center().justify_center().child(if has_project_badge(t) { super::badge::mark_sized(light, t, FOCUS_BADGE) } else { crate::art::icon("clock", 14., c(WAIT)) }))
        .child(div().flex_1().min_w_0().flex().flex_col().justify_center().gap(px(1.))
            .child(div().w_full().flex().items_center().gap_2().pr(px(4.)).line_height(crate::scale::tpx(18.))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::SEMIBOLD).child(crate::streamer::project_shown(t["title"].as_str().unwrap_or(""))))
                .child(div().flex_shrink_0().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(crate::i18n::trs(t["ago"].as_str().unwrap_or("")))))
            .child(div().flex().items_center().gap(px(6.)).min_w_0().overflow_hidden().whitespace_nowrap().text_size(crate::scale::tpx(11.)).line_height(crate::scale::tpx(16.)).text_color(c("faint"))
                .child(div().flex_shrink_0().text_color(c(WAIT)).child(crate::i18n::trs(t["label"].as_str().unwrap_or(""))))
                .child(sep(light))
                .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().text_color(c("dim")).child(crate::i18n::trs(t["detail"].as_str().unwrap_or(""))))
                .child(buttons)))
        .into_any_element()
}
/// The colour token of what waits on the world (Fab, Parts, Print, Bench, Review): amber, apart from the red of what asks and failed.
pub const WAIT: &str = "warn";
/// The colour token of a label's tone.
pub fn pill_token(tone: &str) -> &'static str { match tone { "bad" => "bad", "run" => "accent", "wait" => "waiting", "ok" => "ok", _ => "dim" } }
pub trait PillEl { fn clone_el(&self) -> Option<AnyElement>; }
impl PillEl for Option<Pill> {
    fn clone_el(&self) -> Option<AnyElement> {
        let p = self.as_ref()?; let col = theme::color(p.light, p.token);
        // a plain word in its tone's colour, no box: the dot before it (the row's glyph) and this word say the row's state
        Some(div().flex_shrink_0().text_size(crate::scale::tpx(11.)).text_color(col).child(crate::i18n::trs(&p.text)).into_any_element())
    }
}
/// Snooze, under the pointer: a clock that opens the hub's spans (`snooze`: 1 hour, Tomorrow, 1 week); on a snoozed row (`wake`) it wakes it in
/// one press. None for a row that can do neither.
pub fn snooze_button(cx: &mut Context<Backplane>, light: bool, t: &Value, group: SharedString) -> Option<AnyElement> {
    let wake = string(t, "wake");
    let opts: Vec<(String, String)> = if wake.is_empty() {
        t["snooze"].as_array().into_iter().flatten().map(|o| (string(o, "label"), string(o, "value"))).collect()
    } else { Vec::new() };
    if wake.is_empty() && opts.is_empty() { return None }
    let c = |n: &str| theme::color(light, n);
    let raw = t["id"].as_str().unwrap_or("").rsplit('|').next().unwrap_or("").to_string();
    /* i18n-ok: the menu's words, drawn through trs */ let tip = crate::i18n::trs(if wake.is_empty() { "Snooze" } else { "Wake" });
    Some(crate::ui::with_rect(div().id(SharedString::from(format!("snooze-{group}"))), move || format!("snooze:{raw}")).flex_shrink_0().w(px(16.)).h(px(16.)).flex().items_center().justify_center().cursor_pointer()
        .invisible().group_hover(group, |s| s.visible()).hover(|s| s.bg(c("line")))
        .tooltip(crate::keys::tip(&tip, "", light))
        .child(crate::art::icon(if wake.is_empty() { "clock" } else { "bell" }, 12., c("dim")))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| { cx.stop_propagation();
            if !wake.is_empty() { let _ = this.tx.try_send(Command::Action("row-snooze".into(), wake.clone())); cx.notify(); return }
            /* i18n-ok: menu labels, drawn through trs */ let items = opts.iter().map(|(label, value)| crate::screens::ctxmenu::Item { label: format!("Snooze {}", label.to_lowercase()), action: "row-snooze".into(), value: value.clone(), confirm: false, note: String::new() }).collect();
            this.ctx_open(e.position(), items, cx); }))
        .into_any_element())
}

fn settle_value_str(t: &Value) -> &str {
    if let Some(direct) = t["settle"].as_str().filter(|s| !s.is_empty()) { return direct }
    t["lead"].as_array().into_iter().flatten()
        .find(|item| item["action"].as_str() == Some("row-settle"))
        .and_then(|item| item["value"].as_str())
        .unwrap_or("")
}

/// The id sent for `row-settle` on this row (`t["settle"]`, or a `row-settle` item in `t["lead"]`), "" when not settleable.
pub fn settle_value(t: &Value) -> String { settle_value_str(t).to_string() }

/// One hover/row action button on a sidebar thread row, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowAction { Wake, Snooze, Settle, Pin, Unpin }

impl RowAction {
    /// Icon name in `art::icon` for this action.
    pub fn icon(self) -> &'static str {
        match self { Self::Wake => "bell", Self::Snooze => "clock", Self::Settle => "check", Self::Pin | Self::Unpin => "pin" }
    }
    /// Tooltip label for this action (drawn through `crate::i18n::trs` by the button builders).
    pub fn tip(self) -> &'static str {
        match self { Self::Wake => "Wake", Self::Snooze => "Snooze", Self::Settle => "Settle", Self::Pin => "Pin", Self::Unpin => "Unpin" } /* i18n-ok: tooltip words drawn through trs by the button builders */
    }
}

/// Pure planner for a sidebar thread row's hover action strip: emits at most one action per slot, never duplicating Settle or Wake/Snooze.
pub fn row_actions(t: &Value) -> Vec<RowAction> {
    let mut out = Vec::with_capacity(3);
    if t["wake"].as_str().is_some_and(|s| !s.is_empty()) { out.push(RowAction::Wake); }
    else if t["snooze"].as_array().is_some_and(|a| !a.is_empty()) { out.push(RowAction::Snooze); }
    if !settle_value_str(t).is_empty() { out.push(RowAction::Settle); }
    out.push(if t["pinned"].as_bool().unwrap_or(false) { RowAction::Unpin } else { RowAction::Pin });
    out
}

/// The planner's actions drawn only under the pointer: all but a pinned row's pin.
pub fn hover_actions(t: &Value) -> Vec<RowAction> {
    let mut out = Vec::with_capacity(3);
    if t["wake"].as_str().is_some_and(|s| !s.is_empty()) { out.push(RowAction::Wake); }
    else if t["snooze"].as_array().is_some_and(|a| !a.is_empty()) { out.push(RowAction::Snooze); }
    if !settle_value_str(t).is_empty() { out.push(RowAction::Settle); }
    if !t["pinned"].as_bool().unwrap_or(false) { out.push(RowAction::Pin); }
    out
}
/// The planner's action drawn whether hovered or not: a pinned row's pin (it says the row is pinned), None on the others.
pub fn always_drawn(t: &Value) -> Option<RowAction> { t["pinned"].as_bool().unwrap_or(false).then_some(RowAction::Unpin) }

/// The row's hover action strip (`Snooze`/`Wake`, `Settle`, `Pin`/`Unpin`), built once from `row_actions(t)` so no icon can appear twice.
pub fn action_strip(cx: &mut Context<Backplane>, light: bool, t: &Value, group: SharedString) -> Div { actions_of(cx, light, t, group, &row_actions(t)) }
/// Some of the planner's actions (`hover_actions`, `always_drawn`), as `action_strip` draws them.
pub fn actions_of(cx: &mut Context<Backplane>, light: bool, t: &Value, group: SharedString, acts: &[RowAction]) -> Div {
    let mut strip = div().flex().items_center().gap_1();
    for &act in acts {
        match act {
            RowAction::Wake | RowAction::Snooze => { strip = strip.children(snooze_button(cx, light, t, group.clone())); }
            RowAction::Settle => { strip = strip.children(settle_button(cx, light, t, group.clone())); }
            RowAction::Pin | RowAction::Unpin => { strip = strip.child(pin_button(cx, light, t, group.clone())); }
        }
    }
    strip
}

/// Settle in one press: a check on a row the hub says can be settled (`settle`: its id), shown under the pointer. None for any other row.
pub fn settle_button(cx: &mut Context<Backplane>, light: bool, t: &Value, group: SharedString) -> Option<AnyElement> {
    let value = settle_value(t); if value.is_empty() { return None }
    let c = |n: &str| theme::color(light, n);
    let raw = value.rsplit('|').next().unwrap_or("").to_string();
    Some(crate::ui::with_rect(div().id(SharedString::from(format!("settle-{group}"))), move || format!("settle:{raw}")).flex_shrink_0().w(px(16.)).h(px(16.)).flex().items_center().justify_center().cursor_pointer()
        .invisible().group_hover(group, |s| s.visible()).hover(|s| s.bg(c("line")))
        /* i18n-ok: the context menu's word, drawn through trs */ .tooltip(crate::keys::tip(&crate::i18n::trs("Settle"), "", light))
        .child(crate::art::icon("check", 12., c("dim")))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("row-settle".into(), value.clone())); cx.stop_propagation(); cx.notify(); }))
        .into_any_element())
}

pub fn strip_projects(data: &Value) -> Vec<(String, String, &Value)> {
    data["projects"].as_array().into_iter().flatten().map(|p| { let id = string(p, "id"); (id.rsplit('|').next().unwrap_or("").to_string(), string(p, "title"), p) }).filter(|(id, _, _)| !id.is_empty()).collect()
}

impl Backplane {
    pub(crate) fn create_actions(&self, cx: &mut Context<Self>, light: bool) -> Div {
        let c = |n: &str| theme::color(light, n);
        let project = crate::i18n::trs("New project");
        let thread = crate::i18n::trs("New thread");
        let can_thread = !crate::keys::new_target(&self.data, &self.selected, self.project_page.as_deref()).is_empty();
        // The two buttons wrap together at narrow widths or large text sizes.
        let units = |s: &str| s.chars().map(|ch| if ch.is_ascii() { 1 } else { 2 }).sum::<usize>();
        let both = (units(&project) + units(&thread)) as f32 * crate::scale::s() * 7.3 + 86.;
        let stack = can_thread && (self.local.sidebar_px as f32) < both;
        let button = || div().flex().items_center().justify_center().gap_1().min_h(crate::scale::tpx(28.))
            .when(!stack, |d| d.flex_grow()).cursor_pointer().border_1().border_color(c("line"))
            .text_size(crate::scale::tpx(12.)).bg(c("panel")).hover(|s| s.bg(c("raise")));
        div().mx(px(10.)).flex_none().flex().gap(px(6.)).when(stack, |d| d.flex_col())
            /* i18n-ok: preserve the existing driver id */ .child(crate::ui::with_rect(button().id("add-project"), || "ui:Add project".to_string())
                .tooltip(crate::keys::tip("New project", &crate::keys::hint(&self.local, "new-project"), light))
                .on_click(cx.listener(|this, _, _, cx| this.new_project(cx)))
                .child(crate::ui::ic(light, "folder-plus", 15., "accent"))
                .text_color(c("accent")).font_weight(FontWeight::SEMIBOLD).child(project))
            .when(can_thread, |d| d.child(button().id("new-project-thread")
                .tooltip(crate::keys::tip("New thread", &crate::keys::hint(&self.local, "new"), light))
                .on_click(cx.listener(|this, _, _, cx| this.new_thread(cx))).child(thread)))
    }

    /// The folded sidebar: a 44 px strip (0.14's View.strip) with the unfold chevron where the fold chevron was, over the projects' badges,
    /// each in its colour; a badge opens its project's page.
    pub(crate) fn side_strip(&self, cx: &mut Context<Self>, light: bool) -> Vec<AnyElement> {
        let c = |n: &str| theme::color(light, n);
        let mut out = vec![
            // as tall as the open sidebar's first row (hubpick.rs), so the unfold chevron lands where the fold chevron is
            div().h(crate::scale::tpx(HOST_ROW)).px_2().flex().items_center().child(crate::ui::with_rect(div().id("unfold-sidebar"), || /* i18n-ok: a control id */ "ui:Unfold sidebar".to_string()).cursor_pointer()
                .tooltip(crate::keys::tip(&crate::i18n::trs("Unfold the sidebar"), &crate::keys::hint(&self.local, "sidebar"), light)).child(crate::ui::ic(light, "chevron-right", 16., "dim"))
                .on_click(cx.listener(|this, _, _, cx| this.side_flip(cx)))).into_any_element(),
            div().id("strip-new-project").w_full().h(crate::scale::tpx(32.)).flex_none().flex().items_center().justify_center()
                .cursor_pointer().hover(|s| s.bg(c("raise"))).border_b_1().border_color(c("line"))
                .tooltip(crate::keys::tip("New project", &crate::keys::hint(&self.local, "new-project"), light))
                .child(crate::ui::ic(light, "folder-plus", 17., "accent"))
                .on_click(cx.listener(|this, _, _, cx| this.new_project(cx))).into_any_element(),
        ];
        for (pid, title, p) in strip_projects(&self.data) {
            let on = self.project_page.as_deref() == Some(pid.as_str());
            out.push(div().id(SharedString::from(format!("strip-{pid}"))).w_full().h(crate::scale::tpx(30.)).flex().items_center().justify_center().cursor_pointer().hover(|s| s.bg(c("raise"))).when(on, |d| d.bg(c("raise")))
                .tooltip(crate::keys::tip(&crate::streamer::project_shown(&title), "", light)).child(super::badge::mark(light, p))
                .on_click(cx.listener(move |this, _, _, cx| this.open_project(pid.clone(), cx))).into_any_element());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #[test] fn an_inbox_row_grows_a_line_for_its_detail_and_one_for_what_is_next() {
        use serde_json::json;
        assert_eq!(super::inbox_height(&json!({"title":"t"})), 42., "a row the hub says nothing more about is the two lines it was");
        assert_eq!(super::inbox_height(&json!({"detail":"Running the tests (2/3)","next":""})), 58.);
        assert_eq!(super::inbox_height(&json!({"detail":"Landed the fix","next":"Port it to the phones?"})), 74.);
        assert_eq!(super::inbox_extra(&json!({"detail":"  ","next":null})), 0);
        assert_eq!(super::agenda_label("task", "blocked"), Some(("inbox.task.blocked", "bad")));
        assert_eq!(super::agenda_label("task", "todo"), Some(("inbox.task.todo", "dim")));
        assert_eq!((super::agenda_label("reminder", "due"), super::agenda_label("reminder", "")), (Some(("inbox.reminder.due", "waiting")), None));
        assert_eq!((super::checks_mark("passed"), super::checks_mark("failed"), super::checks_mark("")), (Some(("\u{2713}", "ok")), Some(("\u{d7}", "bad")), None));
    }
    use super::*; use core::prelude::v1::test; use serde_json::json;
    #[test] fn a_one_line_rows_project_is_named_only_when_the_whole_title_leaves_it_room() {
        assert!(project_fits("Fix the registry", "hub", 264.));
        assert!(!project_fits("Watch the nightly symbol check", "kicad-skills", 264.), "the title is not cut for its project");
        assert!(project_fits("Watch the nightly symbol check", "kicad-skills", 420.), "a wider sidebar has the room");
        assert!(!project_fits("Short", "  ", 264.));
        assert!(!project_fits("Short", "hub", f32::NAN));
        assert!(!project_fits("Short", "hub", f32::INFINITY));
        assert!(!project_fits("Short", "hub", -100.));
    }
    #[test] fn has_project_badge_checks_icon_and_css_without_panicking_on_non_strings() {
        assert!(!has_project_badge(&json!({})));
        assert!(!has_project_badge(&json!({"icon": "", "css": null})));
        assert!(has_project_badge(&json!({"icon": "cpu"})));
        assert!(has_project_badge(&json!({"css": "badge-a"})));
    }
    #[test] fn a_rows_pin_unpins_a_pinned_thread_and_pins_the_others() {
        assert_eq!(pin_press(&serde_json::json!({"id":"http://h:1|t7","pinned":true})), ("row-unpin", "http://h:1|t7".to_string()));
        assert_eq!(pin_press(&serde_json::json!({"id":"t1"})), ("row-pin", "t1".to_string()));
    }
    #[test] fn the_dots_are_0_14s_colours() {
        assert_eq!(dot_of("active", "run").token, "accent", "working is blue");
        assert_eq!(dot_of("finished", "idle"), Dot { token: "ok", round: true, hollow: false }, "finished is the green dot");
        assert_eq!(dot_of("waiting", "idle").token, "waiting", "waiting on subagents is neither finished nor working");
        assert_eq!(dot_of("blocked", "idle"), Dot { token: "bad", round: false, hollow: false }, "wanting the person: a red square");
        assert_eq!(dot_of("failed", "fail"), Dot { token: "bad", round: false, hollow: true }, "a failed turn: the red square drawn hollow");
        for s in ["inactive", "settled", "stopped"] { assert_eq!(dot_of(s, "idle").token, "faint", "{s}"); }
        assert_eq!(dot_of("", "run").token, "accent"); assert_eq!(dot_of("", "").token, "faint");
        for s in ["active", "waiting", "finished", "blocked", "failed", "inactive"] { assert_eq!(dot_of(s, "").token == "ok", s == "finished", "only finished is green: {s}"); }
    }
    #[test] fn the_rename_is_drawn_in_its_own_row_or_in_a_bar_when_no_row_shows() {
        let d = json!({"renaming": {"id": "http://h:1|t7", "kind": "thread", "title": "Rename thread"}, "projects": [{"id": "http://h:1|p1", "title": "P", "threads": [{"id": "http://h:1|t7", "title": "x"}]}]});
        assert!(renaming(&d, "http://h:1|t7", "thread") && !renaming(&d, "http://h:1|t8", "thread") && !renaming(&d, "http://h:1|t7", "project"));
        assert!(rename_in_sidebar(&d, true) && !rename_in_sidebar(&d, false));
        let p = json!({"renaming": {"id": "h|p1", "title": "Rename project"}, "projects": [{"id": "h|p1", "title": "P", "threads": []}]});
        assert!(renaming(&p, "h|p1", "project"), "an older hub's rename says its kind in its title");
        let hidden = json!({"renaming": {"id": "h|t9", "kind": "thread"}, "projects": [{"id": "h|p1", "title": "P", "threads": []}]});
        assert!(!rename_in_sidebar(&hidden, true));
        assert!(!renaming(&Value::Null, "h|t1", "thread"));
        assert_eq!(strip_projects(&d).iter().map(|x| (x.0.as_str(), x.1.as_str())).collect::<Vec<_>>(), [("p1", "P")], "the folded strip's badges: each project by its raw id");
        let mut folded = d.clone(); folded["projects"][0]["closed"] = json!(true); assert!(!rename_in_sidebar(&folded, true), "a folded project shows no row");
    }
    #[test] fn row_actions_never_duplicate_settle_or_icons() {
        let snz = json!([{"label":"1 hour","value":"h|t1|1h"}]);
        let done = json!({"id":"h|t1","snooze":snz,"settle":"h|t1","pinned":false});
        let acts = row_actions(&done);
        assert_eq!(acts, vec![RowAction::Snooze, RowAction::Settle, RowAction::Pin]);
        assert_eq!(acts.iter().map(|a| a.icon()).collect::<Vec<_>>(), vec!["clock", "check", "pin"]);
        assert_eq!(acts.iter().map(|a| a.tip()).collect::<Vec<_>>(), vec!["Snooze", "Settle", "Pin"]);
        assert_eq!(acts.iter().filter(|a| a.icon() == "check").count(), 1);

        let snoozed_pinned = json!({"id":"h|t2","wake":"h|t2|off","snooze":snz,"settle":"h|t2","pinned":true});
        assert_eq!(row_actions(&snoozed_pinned), vec![RowAction::Wake, RowAction::Settle, RowAction::Unpin], "Wake suppresses Snooze");

        let running = json!({"id":"h|t3","snooze":snz,"settle":"","pinned":false});
        assert_eq!(row_actions(&running), vec![RowAction::Snooze, RowAction::Pin]);

        let needs = json!({"id":"h|t4","snooze":[],"settle":"","pinned":false});
        assert_eq!(row_actions(&needs), vec![RowAction::Pin]);

        let lead_only = json!({"id":"h|t5","snooze":[],"lead":[{"label":"Settle","action":"row-settle","value":"h|t5"}],"pinned":false});
        assert_eq!(settle_value(&lead_only), "h|t5");
        assert_eq!(row_actions(&lead_only), vec![RowAction::Settle, RowAction::Pin]);

        let already_settled = json!({"id":"h|t6","snooze":[],"settle":"","lead":[],"pinned":false});
        // a one-line row: the hover-only actions lie over the title's end, a pinned row's pin stays drawn in the row (never both)
        assert_eq!(hover_actions(&done), row_actions(&done), "an unpinned row's actions are all hover-only");
        assert_eq!(always_drawn(&done), None);
        assert_eq!(hover_actions(&snoozed_pinned), vec![RowAction::Wake, RowAction::Settle], "a pinned row's pin is never hover-only");
        assert_eq!(always_drawn(&snoozed_pinned), Some(RowAction::Unpin));
        for r in [&done, &snoozed_pinned, &running, &needs, &lead_only] { let mut all = hover_actions(r); all.extend(always_drawn(r)); assert_eq!(all, row_actions(r)); }
        assert_eq!(settle_value(&already_settled), "");
        assert_eq!(row_actions(&already_settled), vec![RowAction::Pin]);

        for has_wake in [false, true] {
            for has_snooze in [false, true] {
                for has_settle in [false, true] {
                    for pinned in [false, true] {
                        let row = json!({
                            "id": "h|t",
                            "wake": if has_wake { "h|t|off" } else { "" },
                            "snooze": if has_snooze { snz.clone() } else { json!([]) },
                            "settle": if has_settle { "h|t" } else { "" },
                            "pinned": pinned,
                        });
                        let got = row_actions(&row);
                        let mut uniq_acts = std::collections::HashSet::new();
                        let mut uniq_icons = std::collections::HashSet::new();
                        let mut uniq_tips = std::collections::HashSet::new();
                        for a in &got {
                            assert!(uniq_acts.insert(format!("{a:?}")), "duplicate action in {got:?}");
                            assert!(uniq_icons.insert(a.icon()), "duplicate icon {} in {got:?}", a.icon());
                            assert!(uniq_tips.insert(a.tip()), "duplicate tip {} in {got:?}", a.tip());
                        }
                    }
                }
            }
        }
    }
}
