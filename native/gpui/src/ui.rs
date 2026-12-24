//! The window: layout and colours follow the web client (src/web/style.css tokens).
use crate::screens::siderow::PillEl;
use crate::script::{Ctl, CtlEntry};
use crate::{art, hub::Command, string, theme, Backplane, Send};
use crate::i18n::{tf, trs};
use gpui::{prelude::*, *};
use serde_json::Value;

#[derive(Default)]
pub(crate) struct RailRow<'a> {
    pub id: &'a str, pub label: &'a str, pub icon: &'a str, pub group: &'a str, pub key: &'a str,
    pub state: &'a str, why: &'a str, pub present: bool,
    /// The hub's `fold`: the entry cannot open here, so the rail does not draw it; the palette still lists it and says why.
    pub fold: bool,
    /// The hub's `badge`: its text (empty for a dot) and tone.
    pub badge: Option<(&'a str, &'a str)>,
    /// The hub's `under`: the entry is offered from this row's header (Gerbers under Board), whose row is lit while it is on show.
    pub under: &'a str,
}

/// The address of the link under the pointer, at the top left of a list of messages (the thread, a room, a swarm): on one line, as wide as it
/// needs up to the list's width `w` (as last laid out; 0 when unknown), then shortened in its middle so both its site and its end show. It spans
/// the list's width itself (left and right set): an absolute box with only a left edge took the width of the list's left gutter and cut the address there.
pub fn link_address(light: bool, text: &str, w: Pixels) -> Div {
    let c = |n: &str| theme::color(light, n);
    let shown = if w > px(0.) { crate::screens::mgmt_bom::mid_ellipsis(text, link_chars(f32::from(w))) } else { text.to_string() };
    div().absolute().left_0().right_0().top_0().flex().child(div().max_w_full().px_2().py_1().bg(c("raise")).border_b_1().border_r_1().border_color(c("line"))
        .text_size(crate::scale::tpx(11.)).text_color(c("dim")).overflow_hidden().whitespace_nowrap().text_ellipsis().child(shown))
}
/// How many characters of an address fit in a list `w` px wide: its padding off, at about 0.62 em a character of the 11 px text at the size in force.
pub fn link_chars(w: f32) -> usize { ((w - 24.) / (11. * 0.62 * crate::scale::s())).floor().max(8.) as usize }
pub(crate) fn rail_rows(viewer: &Value, simulation: bool) -> Vec<RailRow<'_>> {
    if let Some(rows) = viewer["rail"].as_array() {
        return rows.iter().filter(|r| (simulation || r["id"] != "simulation") && r["id"] != "commands").map(|row| {
            let field = |name: &str| row[name].as_str().unwrap_or("");
            RailRow { id: field("id"), label: field("label"), icon: field("icon"), group: field("group"),
                key: field("key"), state: field("state"), why: field("why"), present: row["present"] == true,
                fold: row["fold"] == true, under: field("under"), badge: row["badge"].is_object().then(|| (row["badge"]["text"].as_str().unwrap_or(""), row["badge"]["tone"].as_str().unwrap_or("dim"))) }
        }).collect();
    }
    // Older hubs send choices and simFrame. Keep their existing rail and grouping.
    [("board", "Board", "circuit-board", "design"), ("schematic", "Schematic", "cpu", "design"), // i18n-ok: fallback labels drawn through trs
     ("3d", "3D", "box", "design"), ("mech", "Mech", "wrench", "design"), ("gerbers", "Gerbers", "layers", "design"), // i18n-ok: fallback labels drawn through trs
     ("simulation", "Simulation", "gauge", "design"), ("split", "Split", "layout-panel-left", "layout"), // i18n-ok: fallback labels drawn through trs
     ("files", "Files", "folder", "work"), ("diff", "Diff", "diff", "work"), // i18n-ok: fallback labels drawn through trs
     ("review", "Review", "circle-check", "work"), ("browser", "Browser", "globe", "work"), // i18n-ok: fallback labels drawn through trs
     ("terminal", "Terminal", "terminal", "tools")] // i18n-ok: fallback labels drawn through trs
        .into_iter().filter(|(id, ..)| *id != "simulation" || simulation)
        .map(|(id, label, icon, group)| RailRow { id, label, icon, group, key: crate::keys::rail_letter(id), ..Default::default() }).collect()
}

/// A room's or a linked machine's bot page (`data.bot.kind` room/remote, not a swarm): no thread is open, so every rail entry that needs one is drawn
/// off and says why, as on a bot's own page; Terminal stays.
pub(crate) fn rail_rows_off(rows: Vec<RailRow<'_>>) -> Vec<RailRow<'_>> {
    rows.into_iter().map(|r| if r.id == "terminal" { r } else { RailRow { state: "disabled", why: "Open a thread to use this" /* i18n-ok: drawn through trs (gpui.rail.no.thread) */, present: false, fold: true, badge: None, ..r } }).collect()
}
/// The top bar's crumb after Backplane on a bot's, a room's or a remote bot's page: Some(None) for a bot (its chat's title, the bot's name, follows),
/// `#room` for a room, the bot's name for a remote one; None on any other page (the project's crumb).
pub(crate) fn bot_crumb(bot: &Value) -> Option<Option<String>> {
    let name = string(bot, "name"); let name = if name.is_empty() { string(bot, "title") } else { name };
    match bot["kind"].as_str() {
        Some("bot") => Some(None),
        Some("room") if !name.is_empty() => Some(Some(format!("#{}", name.trim_start_matches('#')))),
        Some("remote") if !name.is_empty() => Some(Some(name)),
        _ => None,
    }
}
/// The project id the top bar's project breadcrumb opens when clicked; None when already on a project page, on a bot/room/chat/scratch view,
/// or when no navigable project exists for the current screen.
pub(crate) fn crumb_project_target(data: &Value, page: Option<&str>, head_thread: bool, swarm_form: bool) -> Option<String> {
    if page.is_some() { return None }
    if swarm_form {
        let pid = crate::screens::projects::resolve_pid(data, &string(&data["newSwarm"], "project"));
        return (!pid.is_empty()).then_some(pid);
    }
    if bot_crumb(&data["bot"]).is_some() || !head_thread { return None }
    let pid = crate::screens::projects::resolve_pid(data, &string(&data["thread"]["project"], "id"));
    (!pid.is_empty()).then_some(pid)
}
/// Whether the main window is currently displaying the embedded SolidCraft pane:
/// tracks `pane_up` (the exact condition that mounts `viewer::pane`) so swarm rooms
/// (`data["bot"] = {"kind": "room", "swarm": {...}}`), bot threads, and same-project
/// home pages with an open Mech viewer keep the embedded SolidCraft container visible,
/// while foreign project pages, closed viewers, diffs, and Backplane's native 3D hide it.
pub(crate) fn solidcraft_showing(data: &Value, project_page: Option<&str>, selected: &str) -> bool {
    let thread = &data["thread"];
    let pane_up = crate::screens::viewer::is_open(thread)
        && !crate::screens::projects::page_foreign(data, project_page, selected);
    if !pane_up || thread["diff"].is_object() || crate::screens::viewer::mech_native(thread) {
        return false;
    }
    if crate::screens::viewer::is_tiled(&thread["viewer"]) {
        crate::viewers::solidcraft_pane::mech_tile(&thread["viewer"]).is_some()
    } else {
        crate::screens::viewer::pane_page(thread, false).is_some_and(|(o, _)| o == "mech")
    }
}

/// Whether the page on show is a room's or a remote bot's (no swarm): the rail has no thread to act on.
pub(crate) fn rail_off_page(data: &Value) -> bool { data["bot"]["swarm"].is_null() && matches!(data["bot"]["kind"].as_str(), Some("room" | "remote")) }

pub(crate) fn rail_hint(local: &crate::local::Local, id: &str, key: &str) -> String {
    let binding = match id { "diff" | "files" => id, "terminal" => "term", "commands" => "palette", _ => "" };
    [key.to_uppercase(), crate::keys::hint(local, binding)].into_iter().filter(|k| !k.is_empty()).collect::<Vec<_>>().join(&format!(" {} ", trs("or")))
}

// The footer owns its rows and separator. Only the pages scroll in the remaining height.
fn rail_layout(height: Pixels, row: Pixels, tools: usize) -> (Pixels, Pixels) {
    let footer = if tools == 0 { px(0.) } else { (row * tools as f32 + px(1.)).min(height) };
    (height - footer, footer)
}

// Distances are measured down from the top of the scroll content, including group gaps.
fn reveal_rail_row(offset: Pixels, top: Pixels, row: Pixels, viewport: Pixels) -> Pixels {
    (top + row - viewport).max(offset).min(top).max(px(0.))
}

fn rail_sections(scroll: ScrollHandle, reveal: Option<Pixels>, pages: Vec<AnyElement>, tools: Vec<AnyElement>, rule: Rgba) -> impl IntoElement {
    canvas(move |bounds, window, cx| {
        let (page_h, footer_h) = rail_layout(bounds.size.height, crate::scale::tpx(48.), tools.len());
        if let Some(top) = reveal {
            let old = scroll.offset();
            let y = reveal_rail_row(-old.y, top, crate::scale::tpx(48.), page_h);
            scroll.set_offset(point(old.x, -y));
        }
        let mut sections = div().w(bounds.size.width).h(bounds.size.height).flex().flex_col()
            .child(div().id("rail-pages").h(page_h).overflow_y_scroll().track_scroll(&scroll).flex().flex_col().children(pages))
            .when(!tools.is_empty(), |d| d.child(div().h(footer_h).flex_shrink_0().border_t_1().border_color(rule).flex().flex_col().children(tools)))
            .into_any_element();
        sections.prepaint_as_root(bounds.origin, bounds.size.map(AvailableSpace::Definite), window, cx);
        sections
    }, |_, mut sections, window, cx| sections.paint(window, cx)).size_full()
}

fn has_workspace_projects(data: &Value) -> bool {
    // A folded or filtered section can have no visible rows.
    data["projects"].as_array().is_some_and(|p| !p.is_empty())
        || data["sections"].as_array().is_some_and(|sections| sections.iter().any(|s|
            s["kind"] == "projects" && s["count"].as_u64().unwrap_or(0) > 0))
        || crate::screens::projects::side_rows(data) > 0
}

#[cfg(test)]
mod workspace_tests {
    use serde_json::json;
    #[test]
    fn onboarding_is_for_a_truly_empty_snapshot() {
        assert!(!super::has_workspace_projects(&json!({"projects":[],"sections":[]})));
        assert!(super::has_workspace_projects(&json!({"projects":[{"id":"p"}],"sections":[]})));
        assert!(super::has_workspace_projects(&json!({"sections":[{"kind":"projects","fold":true,"count":2,"rows":[]}]})));
    }
}

pub(crate) fn rail_enabled(viewer: &Value, id: &str) -> bool {
    viewer["rail"].as_array().is_none_or(|rows| rows.iter().any(|r| r["id"] == id && r["state"] != "disabled"))
}

/// The rail entry lit for an embedded KiCad pane's wanted frame (`KicadPane::tab()`, which can be
/// ahead of KiCad while `pending_show` is set). Symbols and Footprints light their owning design
/// entry (Schematic and Board); Simulator lights Simulation. Pure mapping: never calls back into the pane.
pub(crate) fn kicad_rail_id(frame: &str) -> Option<&'static str> {
    match frame {
        "PCB" | "FOOTPRINT_EDITOR" | "EM_SIMULATOR" => Some("board"), // i18n-ok: wire frame kind enum names
        "SCH" | "SYMBOL_EDITOR" => Some("schematic"), // i18n-ok: wire frame kind enum names
        "PCB_3D" => Some("3d"), // i18n-ok: wire frame kind enum names
        "GERBVIEW" => Some("gerbers"), // i18n-ok: wire frame kind enum names
        "SIMULATOR" => Some("simulation"), // i18n-ok: wire frame kind enum names
        _ => None,
    }
}

/// The rail entry lit by the embedded KiCad pane's wanted frame (`KicadPane::tab()`, which can be
/// ahead of KiCad while `pending_show` is set), or `None` when the pane does not govern the rail:
/// requires a local thread whose viewer holds the editor (not covered by Diff), and that the mapped
/// entry exists and is enabled in the drawn `rows` (e.g. GerbView with no Gerbers row does not
/// suppress the hub's lit row and light nothing).
fn kicad_lit_id(rows: &[RailRow], local: bool, holds_editor: bool, diff_on: bool, pane_frame: Option<&str>) -> Option<&'static str> {
    if !local || !holds_editor || diff_on { return None; }
    let id = kicad_rail_id(pane_frame?)?;
    rows.iter().any(|r| r.id == id && r.state != "disabled").then_some(id)
}

/// Whether a viewer rail row is lit. An optimistic rail press (`pending`, including `""` when closing
/// the viewer) leads while set; otherwise when the local embedded KiCad pane is on show (`kicad_on`,
/// mapped from `KicadPane::tab()` / `wanted_kind()` to an enabled drawn row), its wanted frame leads
/// without waiting on a hub round trip; otherwise the hub's `row.state` (or `active_kind` on older hubs) leads.
fn viewer_row_on(row: &RailRow, kicad_on: Option<&str>, pending: Option<&str>, active_kind: &str) -> bool {
    if let Some(pending) = pending { return pending == row.id || split_shows(pending, row.id); }
    if let Some(id) = kicad_on { return id == row.id; }
    if split_shows(active_kind, row.id) { return true; }
    if row.state.is_empty() { active_kind == row.id } else { row.state == "on" }
}
/// Split is a layout, not a rail button (the hub's group "layout"): while it is on show the rail lights the three views it lays out.
fn split_shows(open: &str, id: &str) -> bool { open == "split" && matches!(id, "board" | "schematic" | "3d") }
/// A rail row the rail does not draw: the hub's layout rows (Split), offered from the pane's layout menu and their key instead.
pub(crate) fn rail_row_hidden(group: &str) -> bool { group == "layout" }
/// What a rail row's tooltip says under its name and key: what Review holds, and its badge in words.
fn rail_tip_lines(id: &str, badge: Option<(&str, &str)>) -> Vec<String> {
    let mut lines = Vec::new();
    if id == "review" { lines.push(["review.bom", "review.checks", "review.comments", "review.release"].map(crate::i18n::t).join(", ")); }
    match (id, badge) {
        ("diff", Some((n, _))) if !n.is_empty() => lines.push(tf("gpui.rail.badge.diff", &[("n", n.into())])),
        ("review", Some((n, _))) if !n.is_empty() => lines.push(tf("gpui.rail.badge.review", &[("n", n.into())])),
        ("terminal", Some(_)) => lines.push(crate::i18n::t("gpui.rail.badge.terminal")),
        ("browser", Some(_)) => lines.push(crate::i18n::t("gpui.rail.badge.browser")),
        _ => {}
    }
    lines
}
/// The room a tools-only page's header keeps free at its right end for the rail's tool button (Terminal: icon, word, padding, the gap to the
/// edge), before the text size's scale: the header's own controls (Keep this room) end left of it, never under it.
pub(crate) const RAIL_TOOL_ROOM: f32 = 116.;
/// Whether the rail draws tools only (and at least one): then it is no column, its tools are buttons at the page's top right.
fn rail_tools_only(groups: &[&str]) -> bool { !groups.is_empty() && groups.iter().all(|g| *g == "tools") }
/// A badge's colour token: the hub's tone when it is one of the theme's, else dim.
fn rail_badge_tone(tone: &str) -> &'static str { match tone { "accent" => "accent", "bad" => "bad", "warn" => "warn", "ok" => "ok", _ => "dim" } }
/// Where a rail badge of `chars` characters starts and its scale at the text size `s`. It sits at the icon's top right corner (the icon is
/// the row's middle 18 px at every text size, 3 px down): beside it, not over its strokes. The rail's width does not grow with the text, so
/// the badge stops growing where two digits still end inside the rail, and a longer count moves left over the icon rather than out of the window.
fn rail_badge_fit(chars: usize, s: f32) -> (f32, f32) {
    let k = s.min(1.2);
    let w = chars as f32 * 9. * k * 0.62 + 6. * k + 2.;
    (45f32.min(crate::screens::viewer::RAIL_W - 4. - w), k)
}
/// A rail row's live signal at the icon's top right: a count in a small box, or a dot when the hub sends no text. Tone is never the only
/// cue: an error's box is filled, a warning's is an outline, a plain count's is tinted, so they differ in greyscale too.
fn rail_badge(light: bool, text: &str, tone: &str) -> Div {
    let tone = rail_badge_tone(tone);
    let ink = theme::color(light, tone);
    let (left, k) = rail_badge_fit(text.chars().count(), crate::scale::s());
    let at = div().absolute().top(px(0.)).left(px(left));
    if text.is_empty() { return at.size(px(6. * k)).bg(ink); }
    let at = at.h(px(13. * k)).min_w(px(13. * k)).px(px(3. * k)).flex().items_center().justify_center()
        .border_1().border_color(ink).text_size(px(9. * k)).line_height(px(11. * k)).font_weight(FontWeight::BOLD);
    match tone {
        "bad" => at.bg(ink).text_color(theme::color(light, "bg")),
        "warn" => at.bg(theme::color(light, "panel")).text_color(ink),
        _ => at.bg(theme::color(light, "panel")).child(div().absolute().inset_0().bg(gpui::Rgba { a: 0.18, ..ink })).text_color(ink),
    }.child(text.to_owned())
}

/// Whether `BACKPLANE_GPUI_RECTS` is enabled for the process (checked once; off in normal use).
pub(crate) fn rail_rects_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("BACKPLANE_GPUI_RECTS").is_some_and(|v| !v.is_empty() && v != "0"))
}

/// Snapshot of what the right rail draws (`lit`, `entries`, `disabled` using the `rail:<Label>`
/// labels), returning `Some(snapshot)` on first paint and whenever it changes from `last`.
fn rail_metric_change(last: &mut Option<Value>, lit: &[&str], entries: &[&str], disabled: &[&str]) -> Option<Value> {
    let now = serde_json::json!({ "lit": lit, "entries": entries, "disabled": disabled });
    if last.as_ref() == Some(&now) { return None; }
    *last = Some(now.clone());
    Some(now)
}

/// The viewer rail entry currently shown lit for `thread`, using the exact same priority order as
/// `viewer_row_on` so pressing a lit entry (e.g. Schematic after a KiCad strip switch from Board)
/// shuts the viewer consistently.
pub(crate) fn rail_lit_id(thread: &Value, local: bool, pane_frame: Option<&str>, pending: Option<&str>) -> Option<String> {
    let diff_on = thread["diff"].is_object();
    let sim_rail = crate::viewers::kicad_pane::rail_simulation(&thread["viewer"], local).is_some();
    let rows = rail_rows(&thread["viewer"], sim_rail);
    let kicad_on = kicad_lit_id(&rows, local, crate::screens::viewer::holds_editor(thread), diff_on, pane_frame);
    let active_kind = if diff_on { "diff".to_owned() } else { crate::screens::viewer::active_kind(&thread["viewer"], pending) };
    // Split on show lights Board, Schematic and 3D, yet the lit id is Split's own: its key pressed again (and Esc) shuts it, as on the rail before
    let exact = |r: &RailRow| kicad_on.is_none() && rail_row_hidden(r.group) && pending.unwrap_or(&active_kind) == r.id;
    if let Some(r) = rows.iter().find(|r| r.state != "disabled" && exact(r)) { return Some(r.id.to_string()); }
    rows.into_iter()
        .find(|r| r.id != "terminal" && r.state != "disabled" && viewer_row_on(r, kicad_on, pending, &active_kind))
        .map(|r| r.id.to_string())
}

fn pager_row(cx: &mut Context<Backplane>, id: String, pager: &Value, light: bool, ctl: &mut Vec<CtlEntry>) -> Option<AnyElement> {
    let c = |name: &str| theme::color(light, name);
    let mut row = div().flex().gap_2().px_3().py_1().text_size(crate::scale::tpx(11.));
    let mut any = false;
    /* i18n-ok: the ctl labels; drawn through trs below */ for (name, key) in [("Newer", "previous"), ("Older", "next")] {
        if let Some(value) = pager[key]["value"].as_str() {
            any = true;
            let value = value.to_string();
            ctl.push(CtlEntry { id: format!("{id}-{key}"), label: name.to_string(), ctl: Ctl::Page(value.clone()) });
            row = row.child(with_rect(div().id(SharedString::from(format!("{id}-{key}"))), || format!("{id}-{key}")).cursor_pointer().text_color(c("accent")).hover(|s| s.bg(c("raise"))).px_1()
                .child(format!("{} ({})", trs(name), pager["total"]))
                .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Page(value.clone())); cx.notify(); })));
        }
    }
    if any { Some(row.into_any_element()) } else { None }
}

fn inline_text(node: &Value, out: &mut String) {
    if let Some(t) = node["text"].as_str() { out.push_str(t); }
    for k in node["kids"].as_array().into_iter().flatten() { inline_text(k, out); }
}

pub(crate) fn block(node: &Value, light: bool, depth: usize) -> AnyElement { block_in(node, light, depth, None) }
/// A hub block (an ask card's body); with `reg` its words are selectable text in the scope the caller opened, without it plain text.
pub(crate) fn block_in(node: &Value, light: bool, depth: usize, reg: Option<&crate::screens::timeline::Reg>) -> AnyElement {
    let c = |name: &str| theme::color(light, name);
    let words = |t: String| -> AnyElement { match reg { Some(r) => crate::screens::timeline::line_text(r, light, t, ""), None => t.into_any_element() } };
    let tag = node["tag"].as_str().unwrap_or("p");
    let mut text = String::new();
    match tag {
        "ul" | "ol" => {
            let mut list = div().flex().flex_col().gap_1().pl(px(16.));
            for (i, item) in node["kids"].as_array().into_iter().flatten().enumerate() {
                let mut t = String::new(); inline_text(item, &mut t);
                let mark = if tag == "ol" { format!("{}.", i + 1) } else { "•".to_string() };
                list = list.child(div().flex().gap_2().child(div().text_color(c("dim")).child(mark)).child(div().flex_1().min_w_0().child(words(t))));
            }
            list.into_any_element()
        }
        "pre" => { inline_text(node, &mut text); div().font(art::mono_font()).w_full().bg(c("raise")).border_1().border_color(c("line")).p_2().text_size(crate::scale::tpx(12.)).child(words(text)).into_any_element() }
        t if t.starts_with('h') && t.len() == 2 => { inline_text(node, &mut text); div().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(18.)).child(words(text)).into_any_element() }
        "blockquote" => {
            let mut q = div().border_l_2().border_color(c("line")).pl_3().text_color(c("dim"));
            if depth < 4 { for k in node["kids"].as_array().into_iter().flatten() { q = q.child(block_in(k, light, depth + 1, reg)); } }
            q.into_any_element()
        }
        _ => { inline_text(node, &mut text); div().child(words(text)).into_any_element() }
    }
}

/// The hub's project-home cards: generic nodes {tag, className, label, action, payload, kids|text}.
fn node_text(n: &Value, out: &mut String) {
    if let Some(t) = n["text"].as_str() { out.push_str(t); }
    for k in n["kids"].as_array().into_iter().flatten() { node_text(k, out); }
}
fn node_el(cx: &mut Context<Backplane>, n: &Value, light: bool, depth: usize, path: &str, ctl: &mut Vec<CtlEntry>) -> AnyElement {
    let c = |name: &str| theme::color(light, name);
    if let Some(t) = n["text"].as_str() { return div().child(trs(t)).into_any_element(); }
    if depth > 14 { return div().into_any_element(); }
    let tag = n["tag"].as_str().unwrap_or("div");
    let class = n["className"].as_str().unwrap_or("");
    let kids = |cx: &mut Context<Backplane>, ctl: &mut Vec<CtlEntry>| -> Vec<AnyElement> {
        n["kids"].as_array().into_iter().flatten().take(200).enumerate().map(|(i, k)| node_el(cx, k, light, depth + 1, &format!("{path}.{i}"), ctl)).collect()
    };
    match tag {
        "svg" | "path" | "img" => div().into_any_element(),
        "button" => {
            let (action, payload) = (string(n, "action"), string(n, "payload"));
            let mut label = String::new(); node_text(n, &mut label);
            if label.is_empty() { label = string(n, "label"); }
            if !action.is_empty() && !label.is_empty() { ctl.push(CtlEntry { id: format!("node:{path}"), label: label.clone(), ctl: Ctl::Node(action.clone(), payload.clone()) }); }
            if action.is_empty() || label.is_empty() { return div().flex().gap_1().children(kids(cx, ctl)).into_any_element(); }
            with_rect(div().id(SharedString::from(format!("n{path}"))), || format!("node:{path}")).px_2().py_1().border_1().border_color(c("line")).bg(c("raise")).text_size(crate::scale::tpx(12.)).cursor_pointer().hover(|s| s.bg(c("panel")))
                .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action(action.clone(), payload.clone())); cx.notify(); })).child(trs(&label)).into_any_element()
        }
        "h1" => { let mut t = String::new(); node_text(n, &mut t); div().text_size(crate::scale::tpx(22.)).font_weight(FontWeight::BOLD).child(trs(&t)).into_any_element() }
        "h2" | "h3" => { let mut t = String::new(); node_text(n, &mut t); div().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(13.)).child(trs(&t)).into_any_element() }
        "span" | "p" | "a" | "label" | "code" => {
            let mut t = String::new(); node_text(n, &mut t);
            let mut d = flex_label().child(if tag == "code" { t } else { trs(&t) });
            if class.contains("eyebrow") || class.contains("faint") || class.contains("dim") { d = d.text_size(crate::scale::tpx(11.)).text_color(c("faint")); }
            if class.contains("error") { d = d.text_color(c("bad")); }
            d.into_any_element()
        }
        "section" if class.contains("card") => div().flex().flex_col().gap_2().p_3().border_1().border_color(c("line")).bg(c("panel")).children(kids(cx, ctl)).into_any_element(),
        _ => {
            let row = class.contains("name") || class.contains("row") || class.contains("head") || class.contains("meta");
            let d = div().min_w_0().flex().gap_2();
            (if row { d.flex_wrap().items_center() } else { d.flex_col() }).children(kids(cx, ctl)).into_any_element()
        }
    }
}

/// In check mode the control records its window rectangle under its id (the e2e driver aims clicks with it); otherwise nothing is added.
pub(crate) fn with_rect<E: ParentElement + Styled>(e: E, id: impl FnOnce() -> String) -> E { if art::rects_on() { e.relative().child(art::probe_rect(id())) } else { e } }
pub(crate) fn ic(light: bool, name: &'static str, size: f32, tok: &str) -> AnyElement { art::icon(name, size, theme::color(light, tok)) }
/// A rail label: it grows with the text size until the longest ("Schematic") fills the rail's 72 px, and no further (it would wrap).
/// An activity line that is said whole (wrapped) instead of cut at the pane's width: an error, a restart, and a warning, which
/// is something the person has to read to the end to act on ("Design files not committed to main: …" was cut after "Author i").
fn act_whole(tone: &str) -> bool { tone.contains("error") || tone.contains("restart") || tone.contains("warn") }
/// An activity row that is likely drawn cut (more than one line, or long): its whole text is its tooltip.
fn act_cut(text: &str) -> bool { text.chars().nth(80).is_some() || text.trim_end().contains('\n') }
/// Whether the activity row `e` is one of a run of tool calls the person opened (the hub marks each with its run's id, present/thread.rs `act`): it
/// shows the whole of its text. The call that runs now (`now`) and a subagent's row keep their one line.
fn run_row(e: &Value) -> bool { e["run"].as_str().is_some_and(|r| !r.is_empty()) && e["now"] != true && string(e, "sub").is_empty() }
#[cfg(test)] mod act_tests {
    #[test] fn a_row_of_an_opened_run_says_all_of_its_text_and_the_timelines_own_rows_one_line() {
        use serde_json::json;
        assert!(super::run_row(&json!({"kind": "act", "tone": "tool", "label": "shell", "text": "a\nb", "run": "t1"})));
        assert!(super::run_row(&json!({"kind": "act", "tone": "info", "label": "steer", "text": "do this instead", "run": "s1"})), "a steer folded into the run"); // i18n-ok: test fixtures
        for e in [json!({"kind": "act", "tone": "info", "label": "antigravity", "text": "authentication failed"}), json!({"kind": "act", "text": "x", "run": ""}), // i18n-ok: test fixtures
            json!({"kind": "act", "text": "make", "run": "t1", "now": true}), json!({"kind": "act", "text": "explore", "run": "t1", "sub": "k"})] { assert!(!super::run_row(&e), "{e}") }
    }
    #[test] fn a_long_or_many_line_row_shows_all_of_it_under_the_pointer() {
        assert!(!super::act_cut(&"界".repeat(80)));
        assert!(super::act_cut(&"界".repeat(81)));
        assert!(super::act_cut("cat <<EOF\nline\nEOF") && super::act_cut(&"x".repeat(81)));
        assert!(!super::act_cut("grep -n go board.kicad_pcb # 1") && !super::act_cut("done\n"));
    }
    #[test] fn a_warning_line_is_said_whole_like_an_error() {
        /* i18n-ok: tone names the hub sends, not drawn */ for t in ["error", "warn", "info restart"] { assert!(super::act_whole(t), "{t}") }
        for t in ["info", "", "tool"] { assert!(!super::act_whole(t), "{t}") }
    }
}
/// The widest a rail label is drawn: the 72 px rail less its separator, the selection stripe and 2 px of air on each side.
const RAIL_LABEL_W: f32 = 65.;
// Fit all labels to that width.
fn rail_label_fit(target: f32, fits: impl Fn(f32) -> bool) -> (f32, bool) {
    const FLOOR: f32 = 9.5;
    let target = target.max(FLOOR);
    if fits(target) { return (target, false); }
    if !fits(FLOOR) { return (FLOOR, true); }
    // Find the largest fitting size at 1/64 px precision using actual shaped widths.
    let (mut lo, mut hi) = ((FLOOR * 64.) as u32, (target * 64.).ceil() as u32);
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if fits(mid as f32 / 64.) { lo = mid; } else { hi = mid; }
    }
    (lo as f32 / 64., false)
}

#[derive(Default)]
pub(crate) struct RailLabels {
    labels: Vec<String>,
    font: String,
    target: f32,
    fit: (f32, bool),
}

impl RailLabels {
    fn size(&mut self, labels: &[String], family: &str, target: f32, window: &mut Window) -> (f32, bool) {
        if self.target != target || self.font != family || self.labels != labels {
            let font = gpui::font(SharedString::from(family.to_owned()));
            self.fit = rail_label_fit(target, |size| labels.iter().all(|label| {
                let run = TextRun { len: label.len(), font: font.clone(), color: Hsla::default(),
                    background_color: None, underline: None, strikethrough: None };
                window.text_system().shape_line(SharedString::from(label.clone()), px(size), &[run], None).width <= px(RAIL_LABEL_W)
            }));
            self.labels = labels.to_vec();
            self.font = family.to_owned();
            self.target = target;
        }
        self.fit
    }
}
/// The Studio editor interface is round the page this frame: the thread docked in it wears its corners and its lettering.
pub(crate) fn in_studio() -> bool { crate::screens::viewer::SHELL.load(std::sync::atomic::Ordering::Relaxed) }
fn chip(light: bool, label: String) -> Div {
    let c = |name: &str| theme::color(light, name);
    div().min_w_0().max_w_full().px_3().py_1().flex().items_center().justify_center().border_1().border_color(c("line")).bg(c("panel")).when(in_studio(), |d| theme::heads(d.rounded(theme::round(3.)).bg(c(theme::chip())))).text_size(crate::scale::tpx(12.)).truncate().child(label)
}

/// What a pill of a message says while the pointer is on it: its name over its description and what it is (a skill: or that there is no such skill), under the pill.
fn skill_tip(light: bool, at: Bounds<Pixels>, tip: &(String, String)) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let card = div().max_w(crate::scale::tpx(380.)).px_2().py_1().flex().flex_col().bg(c("panel")).border_1().border_color(c("line")).text_size(crate::scale::tpx(11.)).text_color(c("text"))
        .child(div().font_weight(FontWeight::BOLD).child(tip.0.clone()))
        .children(tip.1.lines().map(|l| div().text_color(c("dim")).child(l.to_string())).collect::<Vec<_>>());
    deferred(anchored().position(point(at.left(), at.bottom() + px(4.))).snap_to_window_with_margin(px(8.)).child(card)).with_priority(2).into_any_element()
}

/// "Replying to ..." over the composer: its first line, a click goes to the message, × drops it.
fn reply_chip(cx: &mut Context<Backplane>, light: bool, replying: &Value) -> Option<AnyElement> {
    if !replying.is_object() { return None }
    let c = |n: &str| theme::color(light, n);
    let (target, line) = (string(replying, "id"), string(replying, "text"));
    Some(div().flex().items_center().gap_2().px_2().py_1().mb_1().border_1().border_color(c("line")).bg(c("panel")).text_size(crate::scale::tpx(12.))
        .child(div().id("reply-chip").flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(c("dim")).cursor_pointer().child(tf("gpui.b.replying.to", &[("line", line.into())]))
            .on_click(cx.listener(move |this, _, _, cx| { this.timeline_goto(&target); cx.notify(); })))
        .child(div().id("reply-drop").px_1().cursor_pointer().text_color(c("dim")).hover(|s| s.text_color(c("bad"))).child("\u{00d7}")
            .on_click(cx.listener(|this, _, _, cx| { let _ = this.tx.try_send(Command::Action("reply-drop".into(), String::new())); cx.notify(); }))).into_any_element())
}

// Cap the column first. An items_end child sizes itself to its content, even
// when the pane is narrower than 640 px, so cap that child at the column width.
fn bubble_column() -> Div { div().w_full().max_w(px(640.)).ml_auto() }
pub(crate) fn snug_bubble_column() -> Div { bubble_column().flex().flex_col().items_end() }

pub(crate) fn bubble_frame(wide: bool) -> Div {
    let frame = if wide { bubble_column() } else { div().min_w_0().max_w_full() };
    frame.px_3().py_2().border_1()
}

/// "In reply to: <first line>" over a person's reply: one line, cut at the bubble's edge.
pub(crate) fn bubble_quote() -> Div { div().mb_1().max_w_full().overflow_hidden().whitespace_nowrap().text_ellipsis() }

pub(crate) fn bubble_footer() -> Div { div().min_w_0().flex().flex_wrap().justify_end().items_center() }
fn message_actions() -> Div { action_row().max_w_full().whitespace_nowrap().gap_2() }

/// Wrap between actions. A single oversize action can occupy a line of its own.
/// Prose (including described choices) uses flex_label and can grow vertically.
pub(crate) fn action_row() -> Div { div().min_w_0().flex().flex_wrap().items_center() }
pub(crate) fn compact_action() -> Div { div().flex_none().min_w_0().max_w_full().truncate() }
fn activity_label() -> Div { icon_label().max_w(relative(0.4)) }

/// GPUI measures intrinsic text as one unwrapped line. A flex item's default
/// minimum keeps that entire width even on its own flex line. With justify_end
/// the excess lands to the left. Let Taffy assign a definite width for wrapping.
pub(crate) fn flex_label() -> Div { div().min_w_0().max_w_full() }

/// A compact label beside an icon. GPUI can measure a shrinkable label at
/// zero width even when the button has room. Keep it on one line through
/// those passes and ellipsize only within the space left by the icon.
pub(crate) fn icon_label() -> Div { div().min_w_0().truncate() }

fn error_banner() -> Div { action_row().w_full().max_w(px(930.)).px_4().py_2().gap_2() }

pub(crate) fn error_notice(cx: &mut Context<Backplane>, light: bool, error: &str) -> Div {
    div().flex().justify_center().child(error_banner()
        .child(flex_label().text_color(theme::color(light, "bad")).child(crate::i18n::trs(error)))
        .children(crate::screens::provider_notice::error_action(cx, light, error)))
}

/// Copy and Reply under a message (a reply puts its first line over the composer and the whole text ahead of what is sent, for the agent).
fn msg_tools(cx: &mut Context<Backplane>, light: bool, id: &str, text: &str, del: Option<AnyElement>) -> Div {
    let c = |n: &str| theme::color(light, n);
    // Share the message across both handlers. Only a click needs the wire payload.
    let copy = std::rc::Rc::<str>::from(text);
    let reply = copy.clone();
    let rid = id.to_string();
    let btn = |tag: &str, label: &'static str| div().id(SharedString::from(format!("{tag}-{rid}"))).px_1().cursor_pointer().text_size(crate::scale::tpx(11.)).text_color(c("faint")).hover(|s| s.text_color(c("text"))).child(trs(label));
    // Copy message: the copyable primitive's copy (the exact text, its check and "Copied" for a moment)
    let cid = SharedString::from(format!("msg-{rid}")); let done = crate::screens::copyable::just_copied(&cid);
    let copy_btn = div().id(SharedString::from(format!("copy-{rid}"))).px_1().cursor_pointer().text_size(crate::scale::tpx(11.)).text_color(c(if done { "ok" } else { "faint" })).hover(|s| s.text_color(c("text")))
        .flex().items_center().gap_1().child(crate::art::icon(if done { "check" } else { "copy" }, 11., c(if done { "ok" } else { "faint" })))
        /* i18n-ok: drawn through trs */ .child(trs(if done { "Copied" } else { "Copy" }))
        .relative().child(crate::art::probe_rect(format!("msgcopy:{rid}"))).on_click(move |_, window, cx| { cx.stop_propagation(); crate::screens::copyable::copy(&cid, &copy, window, cx) });
    /* i18n-ok: drawn through trs in btn */ message_actions().child(copy_btn)
        /* i18n-ok: drawn through trs in btn */ .child(btn("reply", "Reply").on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("reply".into(), format!("{rid}\u{1f}{reply}"))); cx.notify(); })))
        .children(del)
}

/// Delete under a message or a room's post (screens/msgdel.rs): a trash that shows while the pointer is on the row (`group`), in a slot that is always laid out,
/// so nothing moves on hover. One press asks in place (Delete, Cancel); the second sends `message.delete`. What the hub deletes leaves with the next picture.
pub(crate) fn delete_tool(cx: &mut Context<Backplane>, light: bool, ask: &str, target: crate::screens::msgdel::Target, group: SharedString) -> AnyElement {
    use crate::screens::msgdel::{self, Slot};
    let c = |n: &str| theme::color(light, n);
    let key = target.key();
    match msgdel::slot(ask, &target) {
        Slot::Trash => { let t = target.clone();
            div().id(SharedString::from(format!("del-{key}"))).px_1().flex().items_center().cursor_pointer().invisible().group_hover(group, |s| s.visible())
                .relative().child(crate::art::probe_rect(format!("msgdel:{key}")))
                .child(crate::art::icon("trash", 11., c("faint"))).hover(|s| s.bg(c("raise")))
                /* i18n-ok: drawn through trs */ .tooltip(crate::keys::tip_raw(&trs("Delete message"), "", light))
                .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); msgdel::press(&mut this.screens.delete_ask, &t); cx.notify(); })).into_any_element() }
        Slot::Confirm => {
            let p = target.params(); let sent = target.clone();
            let btn = |tag: &str, label: &'static str, bad: bool| div().id(SharedString::from(format!("{tag}-{key}"))).px_1().cursor_pointer().text_size(crate::scale::tpx(11.))
                .text_color(c(if bad { "bad" } else { "faint" })).hover(|s| s.text_color(c("text"))).child(trs(label));
            div().flex().items_center().gap_1().relative().child(crate::art::probe_rect(format!("msgdel-ask:{key}")))
                /* i18n-ok: drawn through trs in btn */ .child(btn("del-go", "Delete", true).on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); msgdel::clear(&mut this.screens.delete_ask); this.screens.delete_sent = Some(sent.clone());
                    let _ = this.tx.try_send(Command::Rpc("message.delete".into(), crate::screens::settings::Secret(p.clone()), "msg-delete")); cx.notify(); })))
                /* i18n-ok: drawn through trs in btn */ .child(btn("del-no", "Cancel", false).on_click(cx.listener(|this, _, _, cx| { cx.stop_propagation(); msgdel::clear(&mut this.screens.delete_ask); cx.notify(); })))
                .into_any_element() }
    }
}

/// The confirm of a message's Restore to before this, under its bubble: what it does, the snapshot's short info (the hub's `restore.info`), Restore and Cancel.
/// Restore sends `thread.restore {thread, turn, commit}`; the hub says in the thread what it restored.
fn restore_confirm(cx: &mut Context<Backplane>, light: bool, thread: &str, id: &str, r: &Value) -> Stateful<Div> {
    let c = |n: &str| theme::color(light, n);
    let p = serde_json::json!({"thread": thread, "turn": r["turn"].as_u64().unwrap_or(0), "commit": string(r, "commit")});
    let btn = |tag: &str, label: &'static str, main: bool| div().id(SharedString::from(format!("{tag}-{id}"))).px_2().py(px(2.)).border_1().cursor_pointer().text_size(crate::scale::tpx(12.))
        .border_color(c(if main { "accent" } else { "line" })).text_color(c(if main { "accent" } else { "dim" })).hover(|s| s.bg(c("raise"))).child(trs(label));
    div().id(SharedString::from(format!("restore-ask-{id}"))).px_3().py_2().border_1().border_color(c("line")).flex().flex_col().gap_1().text_size(crate::scale::tpx(12.))
        /* i18n-ok: drawn through trs */ .child(div().text_color(c("text")).child(trs("Restore the project to before this message?")))
        .child(div().text_color(c("faint")).font(art::mono_font()).child(string(r, "info")))
        /* i18n-ok: drawn through trs */ .child(div().text_color(c("dim")).child(trs("Restoring makes a new commit. The project as it is now is kept as a commit too.")))
        .child(div().flex().flex_wrap().justify_end().gap_2().mt_1()
            /* i18n-ok: drawn through trs in btn */ .child(btn("restore-no", "Cancel", false).on_click(cx.listener(|this, _, _, cx| { this.screens.restore_ask.clear(); cx.notify(); })))
            /* i18n-ok: drawn through trs in btn */ .child(btn("restore-go", "Restore", true).on_click(cx.listener(move |this, _, _, cx| { this.screens.restore_ask.clear(); let _ = this.tx.try_send(Command::Rpc("thread.restore".into(), crate::screens::settings::Secret(p.clone()), "restore")); cx.notify(); }))))
}

impl Backplane {
    /// One thread row of the sidebar (a project's, or the Active view's: `sub` names the project there, `faded` is a settled one).
    pub(crate) fn side_thread(&self, cx: &mut Context<Self>, light: bool, t: &Value, pid: &str, sub: &str, faded: bool, ctl: &mut Vec<CtlEntry>) -> AnyElement {
        let c = |name: &str| theme::color(light, name);
                let id = string(t, "id");
                let raw = id.rsplit_once('|').map_or(id.as_str(), |(_, i)| i);
                let selected = raw == self.selected && self.project_page.is_none() && !crate::screens::swarm::over_thread(&self.data); // a project's page on show: its head is the one highlighted, no row (nor on a room's page)
                ctl.push(CtlEntry { id: format!("thread:{raw}"), label: string(t, "title"), ctl: Ctl::Select(id.clone()) });
                let (depth, kids, open) = (t["depth"].as_u64().unwrap_or(0).min(6) as f32, t["children"].as_u64().unwrap_or(0), t["expanded"].as_bool().unwrap_or(false));
                // only a project's tree unfolds: an Active-view or Conversation-history row with subthreads has no rows to show under it, so no chevron
                // a row under its project row (`under`, the sections) is one of its few fixed rows: no tree of its own either
                let under = t["under"] == true;
                let in_folder = t["inFolder"] == true;
                let folder_indent = if in_folder { 14. } else { 0. };
                let tree = sub.is_empty() && !pid.is_empty() && !under;
                let gutter = if under { 22. + depth * 14. + folder_indent } else if tree { 6. + depth * 14. + 16. } else { crate::screens::sidetabs::GUTTER - 2. + depth * 14. }; // the indent and the chevron's slot (under a project: its title lines up with the project's name, the L hangs from the project's icon; a subthread's or filed row's one step further)
                // the chevron's target is the row's full height and the whole gutter left of the dot (the arrow alone, 16 x 14, was easy to miss: a near miss selected the thread)
                let toggle = (kids > 0 && tree).then(|| {
                    let tid = id.clone();
                    with_rect(div().id(SharedString::from(format!("tree-{id}"))), { let r = raw.to_string(); move || format!("tree:{r}") }).flex_shrink_0().w(px(gutter)).h_full().pl(px(6. + depth * 14.)).flex().items_center().cursor_pointer().hover(|s| s.bg(c("line"))).child(ic(light, if open { "chevron-down" } else { "chevron-right" }, 14., "dim"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("thread-tree".into(), format!("{tid}|{}", if open { 0 } else { 1 }))); cx.stop_propagation(); cx.notify(); }))
                });
                /* i18n-ok: a ctl label */ if kids > 0 && tree { ctl.push(CtlEntry { id: format!("tree:{raw}"), label: format!("{} subthreads", kids), ctl: Ctl::Node("thread-tree".into(), format!("{id}|{}", if open { 0 } else { 1 })) }); }
                let pill = crate::screens::siderow::pill(light, t);
                let labelled = t["label"].is_string();
                let inbox = labelled && !sub.is_empty();
                let row_scope = if inbox { "in" } else { "pr" };
                let pin_group = SharedString::from(format!("row-{row_scope}-{id}"));
                let gutter = if inbox { 2. } else { gutter }; // (then the row's gap: its dot on the sidebar's one gutter)
                // its title box takes the row's whole text width: the hover buttons, the machine, the label and the age step aside while it is open
                let renaming = crate::screens::siderow::renaming(&self.data, &id, "thread");
                { let (snz, wake) = (&t["snooze"], string(t, "wake"));
                  if !wake.is_empty() { ctl.push(CtlEntry { id: format!("wake:{raw}"), label: "Wake".into() /* i18n-ok: a ctl label */, ctl: Ctl::Node("row-snooze".into(), wake) }); }
                  for o in snz.as_array().into_iter().flatten() { ctl.push(CtlEntry { id: format!("snooze:{raw}:{}", string(o, "label")), label: format!("Snooze {}", string(o, "label")) /* i18n-ok: a ctl label */, ctl: Ctl::Node("row-snooze".into(), string(o, "value")) }); } }
                { let v = crate::screens::siderow::settle_value(t);
                  if !v.is_empty() { ctl.push(CtlEntry { id: format!("settle:{}", v.rsplit('|').next().unwrap_or("")), label: "Settle".into() /* i18n-ok: a ctl label */, ctl: Ctl::Node("row-settle".into(), v) }); } }
                { let (action, value) = crate::screens::siderow::pin_press(t); ctl.push(CtlEntry { id: format!("pin:{raw}"), label: action.into(), ctl: Ctl::Node(action.into(), value) }); }
                with_rect(div().id(SharedString::from(format!("thread-{row_scope}-{id}"))), || format!("thread:{raw}")).group(pin_group.clone()).relative().flex().items_center().gap_2().pr_3().h(crate::scale::tpx(if inbox { crate::screens::siderow::inbox_height(t) } else { crate::screens::sidetabs::ROW })).when(faded || t["off"] == true, |d| d.opacity(0.55))
                    // a row under its project: no bar and no block when open (the person, 2026-11-15); its L says where it is
                    .border_l_2().border_color(if selected && !under { c("accent") } else { transparent_black().into() })
                    .bg(if selected && !under { c("raise") } else { transparent_black().into() }).hover(|s| s.bg(c("raise"))).cursor_pointer()
                    // what a finished row did (the hub's `tip`), under the pointer rather than as a third line
                    .when(!string(t, "tip").is_empty(), |d| d.tooltip(crate::keys::tip_raw(&crate::streamer::shown(&string(t, "tip")), "", light)))
                    .when(t["off"] != true && !sub.is_empty(), |d| d.on_mouse_down(gpui::MouseButton::Left, cx.listener({ let sid = id.clone(); move |this, _, window, cx| this.select(sid.clone(), window, cx) })))
                    .when(t["off"] != true && sub.is_empty(), |d| {
                        let (dp, df) = (string(t, "projectKey"), string(t, "folder"));
                        d.on_click(cx.listener({ let sid = id.clone(); move |this, _, window, cx| this.select(sid.clone(), window, cx) })) // (a thread of a machine that is off: listed from the registry, nothing to open)
                            .on_drag(DragRow { id: raw.to_string(), label: string(t, "title"), project: dp.clone(), folder: df.clone() }, |d, _, _, cx| { let l = d.label.clone(); cx.new(|_| Ghost(l)) })
                            .drag_over::<DragRow>({ let a = c("accent"); let (tp, tf) = (dp.clone(), df.clone()); move |s, d: &DragRow, _, _| {
                                if !tp.is_empty() && !d.project.is_empty() && d.project != tp { return s }
                                // folders sort by (done, activity), so same-folder reorder is a no-op: suppress the top line
                                if !tf.is_empty() && d.folder == tf { return s }
                                s.border_t_2().border_color(a)
                            } })
                    })
                    .on_drop(cx.listener({
                        let (target, tp, tf) = (raw.to_string(), string(t, "projectKey"), string(t, "folder"));
                        move |this, d: &DragRow, _, cx| {
                            if !tp.is_empty() && !d.project.is_empty() && d.project != tp { return }
                            if under && !tp.is_empty() && d.project == tp && d.folder != tf {
                                let _ = this.tx.try_send(Command::Action("thread-file".into(), format!("{}\u{1f}{}", d.id, tf)));
                                cx.notify();
                                return;
                            }
                            if !tf.is_empty() && d.folder == tf { return }
                            let _ = this.tx.try_send(Command::Action("reorder".into(), format!("{}\u{1f}{}", d.id, target)));
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(MouseButton::Right, { let (row, pid2) = (t.clone(), pid.to_string()); cx.listener(move |this, e: &MouseDownEvent, _, cx| { let items = crate::screens::ctxmenu::thread_items(&row, &pid2); this.ctx_open(e.position, items, cx); }) })
                    // a row under its project row is indented a step from the project's name (no tick: the indent says whose it is)
                    .child(toggle.map_or_else(|| div().w(px(gutter)).h_full().flex_shrink_0().into_any_element(), |t| t.into_any_element()))
                    // a one-line row's dot leads it; a two-line row's is on its second line, beside the word it explains
                    // its status glyph (asks, works, finished, failed, waits) leads every row, one or two lines
                    .child(crate::screens::siderow::dot(light, t))
                    .child(if renaming { crate::screens::siderow::field(light, &self.screens.fields, &id, self.screens.ctx.is_some() || self.screens.ctx_field.is_some()) } else if inbox {
                        let (proj, ago) = (sub.trim().to_string(), trs(&string(t, "ago"))); let has_proj = !proj.is_empty();
                        div().flex_1().min_w_0().flex().flex_col().justify_center().gap(px(1.)).relative()
                            // its title, and its age at the row's end: a column the eye runs down
                            .child(div().w_full().flex().items_center().gap_2().line_height(crate::scale::tpx(18.))
                                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::SEMIBOLD).child(string(t, "title")))
                                .child(div().flex_shrink_0().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(ago)))
                            // its state: the status word in its tone (Approve, Failed, Unread, Done), then its project as a link to the project page
                            .child(div().flex().items_center().gap(px(6.)).min_w_0().overflow_hidden().whitespace_nowrap().text_size(crate::scale::tpx(11.)).line_height(crate::scale::tpx(16.)).text_color(c("faint"))
                                .children(pill.clone_el())
                                .children((pill.is_some() && has_proj).then(|| crate::screens::siderow::sep(light)))
                                .children(has_proj.then(|| {
                                    let proj_id = string(t, "projectId");
                                    let accent = c("accent");
                                    div().id(SharedString::from(format!("rproj-{id}"))).flex_shrink().min_w_0().overflow_hidden().text_ellipsis().text_color(c("dim"))
                                        .when(!proj_id.is_empty(), |d| d.cursor_pointer().hover(move |s| s.text_color(accent).underline())
                                            .tooltip(crate::keys::tip(&trs("Open project"), "", light))
                                            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.open_project(proj_id.clone(), cx); })))
                                        .child(proj)
                                }))
                                // the pull requests and commits it names (the hub's `refs`: present/home.rs)
                                .children(crate::screens::siderow::inbox_facts(light, t, &id)))
                            // what it asks, the step it is on or what it did, and the decision it leaves (`detail`, `next`): a status word alone said nothing
                            .children(crate::screens::siderow::inbox_lines(light, t))
                            .children(crate::screens::hints::digit_of(&self.screens.hold_threads, &id).map(|n| crate::screens::hints::over_end(crate::screens::hints::digit(light, n)))).into_any_element()
                    } else { div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().flex().gap_2().relative().child(div().flex_shrink().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(string(t, "title"))).children((!sub.is_empty()).then(|| div().flex_shrink_0().max_w(px(80.)).overflow_hidden().text_ellipsis().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(sub.to_string())))
                        // held Ctrl: this row's Ctrl+digit; held Alt, in the Active view: its project's Alt+digit; over the title's end, so nothing moves (screens/hints.rs)
                        .children(crate::screens::hints::digit_of(&self.screens.hold_threads, &id).or_else(|| (!sub.is_empty()).then(|| crate::screens::hints::digit_of(&self.screens.hold_projects, pid)).flatten()).map(|n| crate::screens::hints::over_end(crate::screens::hints::digit(light, n)))).into_any_element() })
                    // under the pointer: Snooze (a span from its menu; Wake on a snoozed row), Settle in one press (the hub's `settle`: a stop that asks
                    // nothing), the pin (always on a pinned row). On a two-line row they lie over the title's end, so they take no width from it;
                    // on a one-line row only a pinned row's pin is here, in the row, so the title never runs under a pin that is always drawn
                    .when(!renaming, |d| d.children({ let g = pin_group.clone(); let raise = c("raise");
                        if inbox { let acts = crate::screens::siderow::action_strip(cx, light, t, g.clone()); vec![acts.absolute().right(px(8.)).top(px(4.)).px(px(2.)).group_hover(g, move |s| s.bg(raise))] }
                        // a one-line row: under the pointer the hover-only actions lie over the row's end (its label and age), on the row's hover
                        // colour, so the title keeps its cut and nothing moves under the pointer; a pinned row's pin stays drawn in the row
                        else { crate::screens::siderow::always_drawn(t).map(|a| crate::screens::siderow::actions_of(cx, light, t, g.clone(), &[a]).flex_shrink_0()).into_iter().collect() } }))
                    .children(crate::screens::badge::machine_mark(light, &t["mark"], false, &id)) // (another machine's thread: its name, dim; none for this machine's)
                    // under its project: the label before its age (both give their place to the hover actions under the pointer)
                    .children((labelled && !inbox).then(|| pill.clone_el()).flatten().map(|p| { let g = pin_group.clone(); div().flex_shrink_0().group_hover(g, |s| s.invisible()).child(p) }))
                    // (no room for all three in a narrow sidebar: the title keeps the age's place beside a machine's name)
                    .children((!inbox && (t["mark"].is_null() || !string(t, "want").is_empty() || !crate::screens::machines::narrow(self.local.sidebar_px, crate::scale::s()))).then(|| { let g = pin_group.clone(); let want = if labelled { String::new() } else { string(t, "want") }; // a red row says what it wants where its age goes (0.14 Side.want, r01); the label says it now
                        if want.is_empty() { div().group_hover(g, |s| s.invisible()).text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(if kids > 0 && !under && string(t, "agents").is_empty() { format!("{kids}") } else { trs(&string(t, "ago")) }) }
                        else { div().group_hover(g, |s| s.invisible()).text_size(crate::scale::tpx(11.)).text_color(c(if want == "failed" { "dim" } else { "bad" })).child(trs(&want)) } }))
                    // (last, so it is drawn over the label and age it lies on)
                    .children((!inbox && !renaming).then(|| { let g = pin_group.clone(); let raise = c("raise");
                        crate::screens::siderow::actions_of(cx, light, t, g.clone(), &crate::screens::siderow::hover_actions(t)).absolute().right(px(8.)).top_0().bottom_0().pl(px(4.)).pr(px(2.)).group_hover(g, move |s| s.bg(raise)) })).into_any_element()
    }
}

impl Backplane {
    /// One row of the timeline, as the list asks for it: only rows on screen are drawn.
    /// Item `ix` of a project's page (screens/projects.rs `item`): its head, a README block, its tail; in the page's column.
    pub(crate) fn page_item(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        prof!("ui.timeline.page_item");
        use crate::screens::projects::{self as pr, PageItem as Item, Part};
        let light = self.light();
        let Some(pid) = self.project_page.clone() else { return div().into_any_element() };
        let home = &self.screens.projects.home;
        let n = if home.pid == pid { home.readme.len() } else { 0 };
        let reg = self.screens.reg.clone();
        let doc = crate::screens::timeline::Doc { imgs: &self.screens.images, target: self.screens.attacher.target.as_ref() };
        let mut ctl = Vec::new();
        let el = match pr::item(ix, n) {
            Item::Head => div().flex().flex_col().gap_3().pb_3().children(pr::page(cx, &reg, light, &self.data, home, &pid, &mut ctl, &doc, Part::Head,&self.local)).into_any_element(),
            Item::Block(i) => pr::readme_block(cx, &reg, light, home, i, &doc),
            Item::Tail => div().flex().flex_col().gap_3().children(pr::page(cx, &reg, light, &self.data, home, &pid, &mut ctl, &doc, Part::Tail,&self.local)).into_any_element(),
        };
        // the page's column: 930 at most, centred (`min_w_0` avoids a Taffy MinContent auto-min-width pass that can poison max_w card height caches)
        div().w_full().flex().justify_center().child(div().w_full().min_w_0().max_w(px(930.)).px_4().when(ix == 0, |d| d.pt_4()).when(matches!(pr::item(ix, n), Item::Tail), |d| d.pb_4()).child(el)).into_any_element()
    }
    pub(crate) fn timeline_row(&mut self, ei: usize, cx: &mut Context<Self>) -> AnyElement {
        prof!("ui.timeline.row");
        let light = self.light();
        let c = |name: &str| theme::color(light, name);
        let reg = self.screens.reg.clone();
        let e = &self.data["thread"]["entries"][ei];
        let id = string(e, "id");
        reg.borrow_mut().enter(ei, &id);
        let kind = e["kind"].as_str().unwrap_or("");
        let text = e["text"].as_str().unwrap_or_default();
        let stamp = string(e, "stamp");
        let allow_rel = {
            let pid = self.data["thread"]["project"]["id"].as_str().unwrap_or_default();
            !pid.is_empty() && pid != "chats" && pid != "scratch" && self.data["bot"]["kind"].as_str().unwrap_or("").is_empty()
        };
        let row: AnyElement = match kind {
            "user" => {
                // the message's reference words (`@bot >thread %project #room &model ~machine $skill`): a pill in each one's place
                let pills: Vec<crate::screens::md::RefChip> = e["refs"].as_array().into_iter().flatten().filter_map(crate::screens::md::RefChip::of).collect();
                let (body, has_pills) = crate::screens::timeline::user_text_with_pills_cached(&mut self.screens.parsed, &id, &reg, light, text, &pills, allow_rel);
                let wide = crate::screens::timeline::bubble_full_width_with_chips(text, &e["attachments"], has_pills);
                let atts = crate::screens::timeline::attachments(cx, light, &e["attachments"], &id, &self.screens.media_copy, self.screens.attacher.target.as_ref(), &self.screens.images);
                // Local delivery state for un-ACKed optimistic/outbox bubbles ("sending" | "queued" | "failed").
                // Any `local-echo-*` without a hub stamp also falls back to "sending" so an un-ACKed bubble never looks silently delivered.
                let local_state = {
                    let s = string(e, "localState");
                    if !s.is_empty() { s } else if id.starts_with("local-echo-") && stamp.is_empty() { "sending".to_string() } else { String::new() }
                };
                let is_local = !local_state.is_empty();
                let is_failed = local_state == "failed";
                let is_queued = local_state == "queued";
                // Delivery details can be much wider than a short message. Give
                // them a definite block width before measuring the footer.
                let wide = wide || is_failed || is_queued;
                let local_msg = string(e, "localMsg");
                let local_why = string(e, "localWhy");
                // r05: a follow-up the agent has not read yet: its text a step dimmer, its time ("not read yet · 06:13") in the queued colour
                let unread = e["unread"] == true;
                let del = (!is_local && crate::screens::msgdel::deletable(&self.selected, kind, &id, false, unread)).then(|| delete_tool(cx, light, &self.screens.delete_ask, crate::screens::msgdel::Target::Message { thread: self.selected.clone(), id: id.clone() }, SharedString::from(format!("um-{id}"))));
                let tools: AnyElement = if is_local {
                    let cid = SharedString::from(format!("msg-{id}"));
                    let done = crate::screens::copyable::just_copied(&cid);
                    let copy = text.to_owned();
                    let copy_btn = div().id(SharedString::from(format!("copy-{id}"))).px_1().cursor_pointer().text_size(crate::scale::tpx(11.)).text_color(c(if done { "ok" } else { "faint" })).hover(|s| s.text_color(c("text")))
                        .flex().items_center().gap_1().child(crate::art::icon(if done { "check" } else { "copy" }, 11., c(if done { "ok" } else { "faint" })))
                        /* i18n-ok: drawn through trs */ .child(trs(if done { "Copied" } else { "Copy" }))
                        .on_click(move |_, window, cx| { cx.stop_propagation(); crate::screens::copyable::copy(&cid, &copy, window, cx) });
                    let mut row = message_actions().child(copy_btn);
                    if !local_msg.is_empty() && (is_failed || is_queued) {
                        if is_failed {
                            let m = local_msg.clone();
                            row = row.child(div().id(SharedString::from(format!("retry-{id}"))).px_2().border_1().border_color(c("bad")).text_size(crate::scale::tpx(11.)).text_color(c("bad")).cursor_pointer().hover(|s| s.bg(c("panel")))
                                /* i18n-ok: drawn through trs */ .child(trs("Retry"))
                                .on_click(cx.listener(move |this, _, _, cx| { this.retry_unsent(&m, cx); })));
                        }
                        let m_edit = local_msg.clone();
                        row = row.child(div().id(SharedString::from(format!("edit-{id}"))).px_1().cursor_pointer().text_size(crate::scale::tpx(11.)).text_color(c("dim")).hover(|s| s.text_color(c("text")))
                            /* i18n-ok: drawn through trs */ .child(trs("Edit"))
                            .on_click(cx.listener(move |this, _, _, cx| { this.edit_unsent(&m_edit, cx); })));
                        let m_dismiss = local_msg.clone();
                        row = row.child(div().id(SharedString::from(format!("dismiss-{id}"))).px_1().cursor_pointer().text_size(crate::scale::tpx(11.)).text_color(c("dim")).hover(|s| s.text_color(c("bad")))
                            /* i18n-ok: drawn through trs */ .child(trs("Dismiss"))
                            .on_click(cx.listener(move |this, _, _, cx| { this.dismiss_unsent(&m_dismiss, cx); })));
                    }
                    row.into_any_element()
                } else {
                    msg_tools(cx, light, &id, text, del).into_any_element()
                };
                let spoken = (!is_local).then(|| crate::screens::voice::bubble_mark(cx, light, &self.screens.voice, &id, &e["voice"])).flatten();
                // Restore to before this (the hub's `restore`: the snapshot before the turn this message started): on hover; its confirm shows the snapshot
                let group = SharedString::from(format!("um-{id}"));
                let asking = !is_local && e["restore"].is_object() && self.screens.restore_ask == id;
                let restore = (!is_local && e["restore"].is_object() && !asking).then(|| { let rid = id.clone();
                    flex_label().id(SharedString::from(format!("restore-{id}"))).px_1().cursor_pointer().invisible().group_hover(group.clone(), |s| s.visible()).hover(|s| s.text_color(c("text")))
                        /* i18n-ok: drawn through trs */ .child(trs("Restore to before this")).on_click(cx.listener(move |this, _, _, cx| { this.screens.restore_ask = rid.clone(); cx.notify(); })) });
                let confirm = asking.then(|| restore_confirm(cx, light, &self.selected, &id, &e["restore"]));
                let status_el: AnyElement = if is_failed {
                    let msg = if local_why.is_empty() { crate::i18n::t("send.failed") } else { tf("send.failed.why", &[("why", trs(&local_why).into())]) };
                    flex_label().text_color(c("bad")).child(msg).into_any_element()
                } else if is_queued {
                    flex_label().text_color(c("queued")).child(crate::i18n::t("send.queued.retrying")).into_any_element()
                } else if local_state == "sending" {
                    /* i18n-ok: drawn through trs */ flex_label().text_color(c("faint")).child(trs("Sending…")).into_any_element()
                } else {
                    flex_label().when(unread, |d| d.text_color(c("queued"))).child(crate::i18n::trs(&stamp)).into_any_element()
                };
                let stamp_row = bubble_footer().id(SharedString::from(format!("bubble-foot-{}", string(e, "id")))).gap_3().text_size(crate::scale::tpx(11.)).text_color(c("faint")).children(restore).children(spoken).child(tools).child(status_el);
                let body = div().w_full().min_w_0().when(unread || is_queued, |d| d.opacity(0.75)).child(body);
                let reply_to = e["replyTo"].is_object().then(|| {
                    let (target, quote) = (string(&e["replyTo"], "id"), string(&e["replyTo"], "quote"));
                    bubble_quote().id(SharedString::from(format!("rt-{id}"))).text_size(crate::scale::tpx(11.)).text_color(c("dim")).cursor_pointer().hover(|s| s.text_color(c("text")))
                        .child(tf("gpui.b.in.reply.to", &[("quote", quote.into())])).on_click(cx.listener(move |this, _, _, cx| { this.timeline_goto(&target); cx.notify(); }))
                });
                let border_col = if is_failed { c("bad") } else { c("line") };
                let row = div().id(SharedString::from(format!("e-{id}"))).w_full().py_2().group(group);
                // A text that may wrap sits in block layout like a reply's (a shrink-to-fit flex bubble measured it at one width and painted it at another);
                // a message of short lines keeps the snug flex bubble.
                let bubble = bubble_frame(wide).id(SharedString::from(format!("bubble-{id}"))).bg(c("raise")).border_color(border_col).children(reply_to).child(body)
                    .children(atts.into_iter().map(|a| div().mt_1().child(a))).child(div().mt_1().child(stamp_row));
                if wide {
                    row.child(bubble).children(confirm.map(|k| bubble_column().mt_1().child(k))).into_any_element()
                } else {
                    row.child(snug_bubble_column().child(bubble).children(confirm.map(|k| div().max_w_full().mt_1().child(k)))).into_any_element()
                }
            }
            "fold" => {
                let Some(label) = crate::screens::history::activity_header(self.data["thread"]["entries"].as_array().unwrap(), ei) else {
                    return div().size_0().into_any_element()
                };
                let text = label.as_str();
                let value = string(e, "value");
                self.screens.parts.rows_ctl.push(CtlEntry { id: format!("fold:{id}"), label: text.to_owned(), ctl: Ctl::Fold(value.clone()) });
                // the label is one clipped line beside the chevron, never wider than the row; the chevron is centred on it
                div().id(SharedString::from(format!("e-{id}"))).w_full().py_2().child(
                    with_rect(div().id(SharedString::from(format!("f-{id}"))), || format!("fold:{id}")).w_full().min_w_0().overflow_hidden().flex().items_center().gap_2().px_2().py_1().border_1().border_color(c("line")).text_size(crate::scale::tpx(12.)).text_color(c("dim")).cursor_pointer()
                        .hover(|s| s.bg(c("raise")))
                        .child(div().flex_shrink_0().flex().items_center().child(ic(light, if e["open"] == true { "chevron-down" } else { "chevron-right" }, 14., "dim")))
                        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(trs(text)))
                        // a click opens and shuts it, and the keyboard too: Tab to it, Enter or Space (screens/thought.rs)
                        .map(|d| crate::screens::thought::keyed(d, &id, value, light, cx))).into_any_element()
            }
            // the agent still working: a blue square that breathes beside the word in its own isolated view so the 83 ms pulse never rebuilds the timeline
            "assistant" if id.starts_with("@live:") || id.starts_with("@working:") => {
                let started = self.started;
                let pulse = self.screens.working_pulse.get_or_insert_with(|| cx.new(|_| crate::screens::timeline::WorkingPulse::new(started, light))).clone();
                if pulse.read(cx).light != light { pulse.update(cx, |p, _| p.light = light); }
                div().id(SharedString::from(format!("e-{id}"))).w_full().py_2().child(pulse).into_any_element()
            }
            // a mailroom push card (screens/mailpush.rs): a row of the conversation's column like any other, so it is as wide as the replies around it
            "assistant" if e["push"].is_object() => {
                let del = crate::screens::msgdel::deletable(&self.selected, kind, &id, false, false).then(|| delete_tool(cx, light, &self.screens.delete_ask, crate::screens::msgdel::Target::Message { thread: self.selected.clone(), id: id.clone() }, SharedString::from(format!("msg-{id}"))));
                let tools = msg_tools(cx, light, &id, text, del).into_any_element();
                let mut rich = crate::screens::mailpush::Rich { reg: &reg, parsed: &mut self.screens.parsed, images: &self.screens.images, target: self.screens.attacher.target.as_ref() };
                crate::screens::mailpush::card(cx, light, &mut rich, e, &id, &stamp, tools)
            }
            "assistant" => {
                let mut col = div().id(SharedString::from(format!("e-{id}"))).w_full().py_2().flex().flex_col().gap_2();
                match self.screens.parsed.row(&id, text, e) {
                    Some(parsed) => { for el in crate::screens::timeline::chat_blocks(cx, &reg, light, &parsed, &id, &self.screens.images, self.screens.attacher.target.as_ref()) { col = col.child(el); } }
                    _ => { col = col.child(crate::screens::timeline::user_text_scoped(&reg, light, text, &[], allow_rel)); }
                }
                let files = crate::screens::timeline::reply_files(e);
                if !files.is_empty() {
                    col = col.children(crate::screens::timeline::attachments(cx, light, &Value::Array(files), &id, &self.screens.media_copy, self.screens.attacher.target.as_ref(), &self.screens.images));
                }
                if let Some(im) = crate::screens::timeline::images(cx, light, &e["images"], &id, self.screens.attacher.target.as_ref(), &self.screens.images) { col = col.child(im); }
                let del = crate::screens::msgdel::deletable(&self.selected, kind, &id, false, false).then(|| delete_tool(cx, light, &self.screens.delete_ask, crate::screens::msgdel::Target::Message { thread: self.selected.clone(), id: id.clone() }, SharedString::from(format!("msg-{id}"))));
                let tools = msg_tools(cx, light, &id, text, del);
                // s04: a reply inside a turn has no stamp of its own; its time (`hover`) shows while the pointer is on it
                let hover = string(e, "hover"); let group = SharedString::from(format!("msg-{id}"));
                // (after Copy and Reply, so the hidden time leaves no gap in front of them)
                let foot = div().flex().flex_wrap().items_center().gap_3().text_size(crate::scale::tpx(11.)).text_color(c("faint"));
                // (the stamp, "Finished 03:55 · 46s", is selectable as the reply above it is)
                let foot = if stamp.is_empty() && !hover.is_empty() { foot.child(tools).child(flex_label().invisible().group_hover(group.clone(), |s| s.visible()).child(crate::i18n::trs(&hover))) }
                    else { foot.child(if stamp.is_empty() { div().into_any_element() } else { flex_label().child(crate::screens::timeline::line_text(&reg, light, crate::i18n::trs(&stamp), "")).into_any_element() }).child(tools) };
                col.group(group).child(foot).into_any_element()
            }
            "incoming" => {
                let cat = string(e, "category");
                let label = string(e, "label");
                let meta = string(e, "meta");
                let from = string(e, "from");
                let from_title = string(e, "fromTitle");
                let tone = string(e, "tone");
                let icon_name = if tone == "error" { "circle-alert" } else { match cat.as_str() { "task" => "circle-check", "thread" | "launch" => "git-branch", _ => "message-square" } };
                let stripe = if tone == "error" { c("bad") } else if cat == "task" || cat == "launch" { c("accent") } else { c("dim") };
                let icon_tok = if tone == "error" { "bad" } else if cat == "task" || cat == "launch" { "accent" } else { "dim" };
                let mut left = div().id(SharedString::from(format!("inc-h-{id}"))).min_w_0().flex().items_center().gap_2()
                    .child(ic(light, icon_name, 12., icon_tok))
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::SEMIBOLD).text_size(crate::scale::tpx(12.)).text_color(if tone == "error" { c("bad") } else { c("text") }).child(trs(&label)))
                    .children((!from_title.is_empty()).then(|| div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(from_title)))
                    .children((!meta.is_empty()).then(|| flex_label().px_1().border_1().border_color(c("line")).bg(c("raise")).font(art::mono_font()).text_size(crate::scale::tpx(10.)).text_color(c("dim")).child(meta)));
                if !from.is_empty() {
                    let target = format!("backplane://thread/{from}");
                    left = left.cursor_pointer().hover(|s| s.opacity(0.85)).on_click(cx.listener(move |this, _, _, cx| { this.go("link-open", target.clone(), cx); }));
                }
                let head = div().flex().items_center().justify_between().gap_2()
                    .child(left)
                    .children((!stamp.is_empty()).then(|| div().flex_shrink_0().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs(&stamp))));
                let mut body_col = div().w_full().min_w_0().flex().flex_col().gap_2();
                match self.screens.parsed.row(&id, text, e) {
                    Some(parsed) => {
                        for el in crate::screens::timeline::chat_blocks(cx, &reg, light, &parsed, &id, &self.screens.images, self.screens.attacher.target.as_ref()) { body_col = body_col.child(el); }
                    }
                    _ => { body_col = body_col.child(crate::screens::timeline::user_text_scoped(&reg, light, text, &[], allow_rel)); }
                }
                let cid = SharedString::from(format!("msg-{id}"));
                let done = crate::screens::copyable::just_copied(&cid);
                let copy = text.to_owned();
                let copy_btn = div().id(SharedString::from(format!("copy-{id}"))).px_1().cursor_pointer().text_size(crate::scale::tpx(11.)).text_color(c(if done { "ok" } else { "faint" })).hover(|s| s.text_color(c("text")))
                    .flex().items_center().gap_1().child(crate::art::icon(if done { "check" } else { "copy" }, 11., c(if done { "ok" } else { "faint" })))
                    /* i18n-ok: drawn through trs */ .child(trs(if done { "Copied" } else { "Copy" }))
                    .on_click(move |_, window, cx| { cx.stop_propagation(); crate::screens::copyable::copy(&cid, &copy, window, cx) });
                // Block layout on the max_w card (like wide user bubbles) so Taffy clamps width to 720 px before laying out wrapped markdown children.
                let card = incoming_card_shell(light)
                    .child(div().absolute().left_0().top_0().bottom_0().w(px(2.)).bg(stripe))
                    .child(head).child(div().mt_2().child(body_col)).child(div().mt_2().flex().items_center().gap_2().child(copy_btn));
                div().id(SharedString::from(format!("e-{id}"))).w_full().py_2().child(card).into_any_element()
            }
            "term" => { let e = e.clone(); self.term_card(&e, light, cx) }
            "handoff" => crate::screens::handoff::card(cx, light, e),
            "halt" => { let e = e.clone(); crate::screens::halt::card(self, cx, light, &e) }
            "step" => crate::screens::histbar::step_row(cx, light, e),
            // an Agent or Task call: its subagent's own view opens from it (the hub names it `sub`)
            _ if !string(e, "sub").is_empty() => {
                let key = string(e, "sub");
                self.screens.parts.rows_ctl.push(CtlEntry { id: format!("sub:{key}"), label: string(e, "label"), ctl: Ctl::Sub(key.clone()) });
                let rid = format!("sub:{key}");
                with_rect(div().id(SharedString::from(format!("e-{id}"))), || rid).w_full().flex().items_center().gap_2().py_1().font(art::mono_font()).text_size(crate::scale::tpx(12.)).text_color(c("dim")).cursor_pointer().hover(|s| s.bg(c("raise")))
                    .on_click(cx.listener(move |this, _, _, cx| this.sub_open(key.clone(), cx)))
                    .child(activity_label().text_color(c("faint")).child(string(e, "label"))).child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(text.lines().next().unwrap_or("").to_string()))
                    .child(div().flex_shrink_0().text_color(c("accent")).child(trs("Open"))).child(ic(light, "chevron-right", 12., "accent")).into_any_element()
            }
            // s03: the call that runs now, in an open fold of the running turn: its name in the accent with the live mark beside it
            _ if !text.is_empty() && e["now"] == true => div().id(SharedString::from(format!("e-{id}"))).flex().items_center().gap_2().py_1().font(art::mono_font()).text_size(crate::scale::tpx(12.)).text_color(c("text"))
                .child(div().size(px(6.)).flex_shrink_0().bg(c("accent"))).child(activity_label().text_color(c("accent")).child(string(e, "label"))).child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(text.lines().next().unwrap_or("").to_string())).into_any_element(),
            // a thought (#1325): folded to its first line, opened by a click or Enter on it (screens/thought.rs), as a run of tool calls is
            _ if e["folds"] == true && !text.is_empty() => {
                let body = match (e["open"] == true).then(|| self.screens.parsed.row(&id, text, e)).flatten() { Some(parsed) => { crate::screens::timeline::chat_blocks(cx, &reg, light, &parsed, &id, &self.screens.images, self.screens.attacher.target.as_ref()) }
                    _ if e["open"] == true => vec![crate::screens::timeline::user_text_scoped(&reg, light, text, &[], allow_rel)], _ => vec![] };
                crate::screens::thought::row(&mut self.screens.parts.rows_ctl, cx, light, e, body)
            }
            // an activity: its kind faint, what it did on one line (a heredoc's first line, "…"), as 0.14's .act; an error, a warning or a restart says all of it
            _ if !text.is_empty() => {
                // a row of a run the person opened (the hub's `run`; a steer is one too): all the call says, wrapped and selectable, where it was one clipped
                // line. The hub sends these rows only while the run is open and bounds each (present/thread.rs `detail`), and the list draws only the rows
                // on screen, so a shut run costs its one row.
                let tone = string(e, "tone"); let in_run = run_row(e); let whole = act_whole(&tone) || in_run;
                let body = match self.screens.parsed.row(&id, text, e) {
                    Some(parsed) => {
                        div().flex_1().min_w_0().flex().flex_col().gap_1().when(tone.contains("error") && !tone.contains("restart"), |d| d.text_color(c("bad"))).children(crate::screens::timeline::chat_blocks(cx, &reg, light, &parsed, &format!("act-{id}"), &self.screens.images, self.screens.attacher.target.as_ref()))
                    }
                    _ => {
                        let line = if in_run { text.to_owned() } else if whole { crate::i18n::trs(text) } else { let mut l = text.lines().next().unwrap_or("").to_string(); if text.trim_end().contains('\n') { l.push_str(" …"); } l };
                        // selectable as a message is; drawn cut to one line, a copy that runs to its end gives all of it (`line_text`)
                        let line = crate::screens::timeline::line_text(&reg, light, line, if whole { "" } else { text });
                        div().flex_1().min_w_0().when(!whole, |d| d.overflow_hidden().whitespace_nowrap().text_ellipsis()).when(tone.contains("error") && !tone.contains("restart"), |d| d.text_color(c("bad"))).child(line)
                    }
                };
                let file_call = matches!(string(e,"label").to_ascii_lowercase().as_str(), "read"|"edit"|"write"|"read_file"|"write_file"|"update_file");
                let file = text.trim();
                let show_editor = file_call && !file.is_empty() && !file.contains(['\n','\r']) && (file.contains('/') || file.contains('.'));
                // a long or many-line row drawn on one line: all of it under the pointer
                let tip = (!whole && e["blocks"].as_array().map_or(!e["blocks"].is_string(), Vec::is_empty) && act_cut(text)).then(|| text.chars().take(2000).collect::<String>());
                div().id(SharedString::from(format!("e-{id}"))).w_full().flex().gap_2().py_1().font(art::mono_font()).text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(activity_label().text_color(c("faint")).child(crate::i18n::trs(&string(e, "label")))).child(body)
                    .when(show_editor, |d|d.child(crate::screens::filesui::editor_link_button(cx,light,file.into())))
                    .when_some(tip, |d, t| d.tooltip(crate::keys::tip_raw(&t, "", light))).into_any_element()
            }
            // a call whose summary is only its name (WebSearch, TaskUpdate...): its name alone, so an open fold shows as many rows as it counts
            _ if !string(e, "label").is_empty() => div().id(SharedString::from(format!("e-{id}"))).flex().gap_2().py_1().font(art::mono_font()).text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(flex_label().child(string(e, "label"))).into_any_element(),
            _ => div().into_any_element(),
        };
        // the message the find bar (or Find across threads) is on: a band in the accent beside it
        let marked = !id.is_empty() && id == self.screens.find.mark;
        let mut inner = timeline_row_shell(marked, light).child(row);
        if let Some(head) = self.data["thread"]["entries"].as_array()
            .and_then(|rows| crate::screens::history::activity_footer(rows, ei)) {
            inner = inner.child(crate::screens::thought::collapse(&mut self.screens.parts.rows_ctl, cx, light, head));
        }
        // A row that arrives while the thread is on screen (a sent message, the reply starting) fades and slides in over 220 ms instead of popping in.
        // Only the newest rows, only within a moment of their first draw, so scrolling back to a row or opening a thread never replays it.
        let len = self.data["thread"]["entries"].as_array().map_or(0, |r| r.len());
        let settled = self.screens.shown_at.elapsed().as_millis() > 800;
        // born: when the row came in with a picture (glue.rs timeline_picture), not when it was first drawn: a row scrolled to for the first time,
        // or drawn after a page re-laid the list, did not just arrive (Nov 10: the newest rows faded in again on opening Bub)
        let fresh = settled && ei + 3 >= len && self.screens.born.get(&id).map_or(false, |t| t.elapsed().as_millis() < 260);
        let inner: AnyElement = if fresh {
            inner.with_animation(SharedString::from(format!("arrive-{id}")), Animation::new(std::time::Duration::from_millis(220)).with_easing(ease_out_quint()),
                |el, d| el.opacity(d).mt(px(10. * (1. - d)))).into_any_element()
        } else { inner.into_any_element() };
        let start_cap: Option<AnyElement> = (ei == 0
            && crate::string(&self.data["thread"], "historyOlder").is_empty()
            && self.data["thread"]["historyTotal"].as_u64().unwrap_or(len as u64) >= 40
            && self.screens.paging.is_none()
            && self.screens.paging_error.is_none())
            .then(|| {
                div().w_full().pt_2().pb_3().flex().justify_center().child(
                    div().id("thread-start").px_3().py_1().border_1().border_color(c("line")).bg(c("panel"))
                        .text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs("Beginning of thread")),
                ).into_any_element()
            });
        timeline_list_item(start_cap, inner)
    }
    /// The Crew pane body, a cached part of its own (part.rs) so moving cats only repaint this small pane
    /// instead of rebuilding the 40-project sidebar list on every animation tick.
    pub(crate) fn sidebar_crew_part(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        prof!("ui.crew");
        let light = self.light();
        let mut ctl: Vec<CtlEntry> = Vec::new();
        let crew = self.side_crew(cx, light, &mut ctl);
        self.screens.parts.crew_ctl = ctl;
        let scroll = self.pane_scroll("crew");
        div().size_full().relative().flex().flex_col()
            .child(div().id("sidebar-list-crew").flex_1().min_h_0().overflow_y_scroll().track_scroll(&scroll).pb_2().children(crew.rows))
            .child(crate::screens::scrollbar::bar("sidebar-crew", crate::screens::scrollbar::Src::Handle(scroll), light))
            .into_any_element()
    }
    /// The Focus pane body, cached independently from Crew animations and Projects.
    pub(crate) fn sidebar_focus_part(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        prof!("ui.focus");
        let light = self.light();
        let searching = !crate::screens::projects::query(&self.data).is_empty();
        let sectioned = crate::screens::sections::on(&self.data);
        let mut ctl: Vec<CtlEntry> = Vec::new();
        let mut focus_rows: Vec<AnyElement> = Vec::new();
        if sectioned { self.section_rows(cx, light, "focus", searching, &mut focus_rows, &mut ctl); }
        self.screens.parts.focus_ctl = ctl;
        let scroll = self.pane_scroll("focus");
        div().size_full().relative().flex().flex_col()
            .child(div().id("sidebar-list-focus").flex_1().min_h_0().overflow_y_scroll().track_scroll(&scroll).pb_2().children(focus_rows))
            .child(crate::screens::scrollbar::bar("sidebar-focus", crate::screens::scrollbar::Src::Handle(scroll), light))
            .into_any_element()
    }
    /// The Projects pane body, cached independently so cat animations in Crew never rebuild the project/thread list.
    pub(crate) fn sidebar_projects_part(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        prof!("ui.projects");
        let light = self.light();
        let c = |name: &str| theme::color(light, name);
        let searching = !crate::screens::projects::query(&self.data).is_empty();
        let new_here = crate::keys::new_target(&self.data, &self.selected, self.project_page.as_deref());
        let sectioned = crate::screens::sections::on(&self.data);
        let mut ctl: Vec<CtlEntry> = Vec::new();
        let mut rows: Vec<AnyElement> = Vec::new();
        if sectioned { self.section_rows(cx, light, "projects", searching, &mut rows, &mut ctl); }
        // the Search field's words match no name: one dim line in place of the list
        rows.extend(crate::screens::projects::nomatch(light, &self.data));
        // what follows is the Projects pane's too (an older hub's lists, the chats with no project)
        if !sectioned {
        for project in self.data["projects"].as_array().into_iter().flatten() {
            let pid = string(project, "id"); let pid = pid.rsplit_once('|').map_or(pid.as_str(), |(_, r)| r).to_string();
            ctl.push(CtlEntry { id: format!("project:{pid}"), label: string(project, "title"), ctl: Ctl::Home(pid.clone()) });
            for n in crate::screens::ctxmenu::new_items(&pid, &project["newOn"]).into_iter().filter(|_| project["newOn"].is_array()) { ctl.push(CtlEntry { id: format!("new-on:{}", n.label), label: n.label.clone(), ctl: Ctl::Node(n.action, n.value) }); }
            let (pid_new, pid_new2, pid_thr, pid_set) = (pid.clone(), pid.clone(), pid.clone(), pid.clone());
            let (on_page, closed, qpid) = (self.project_page.as_deref() == Some(pid_new.as_str()), project["closed"].as_bool().unwrap_or(false), string(project, "id"));
            let fold_value = format!("project-closed:{pid}");
            /* i18n-ok: a ctl label */ ctl.push(CtlEntry { id: format!("fold:{pid}"), label: format!("{} {}", if closed { "Unfold" } else { "Fold" }, string(project, "title")), ctl: Ctl::Node("flag".into(), fold_value.clone()) });
            // a quiet project (nothing on a live shelf: the hub's `quiet`, the Older ones too) is drawn faded, its head and its rows
            let quiet = project["quiet"] == true;
            // its name box takes the row's width: the place, the digit and the + step aside while it is open
            let renaming = crate::screens::siderow::renaming(&self.data, &qpid, "project");
            rows.push(with_rect(div().id(SharedString::from(format!("proj-{pid}"))), || format!("project:{pid}")).when(quiet, |d| d.opacity(0.55)).flex().items_center().gap_2().pl(px(6.)).pr_3().pt_3().pb_1().text_size(crate::scale::tpx(11.)).text_color(if on_page { c("text") } else { c("dim") }).border_l_2().border_color(if on_page { c("accent") } else { c("bg") }).when(on_page, |d| d.bg(c("raise"))).cursor_pointer().hover(|s| s.text_color(c("text")))
                .on_click(cx.listener(move |this, _, _, cx| { this.open_project(pid.clone(), cx); }))
                .on_drag(DragProj { id: pid_new.clone(), label: crate::streamer::project_shown(&string(project, "title")) }, |d, _, _, cx| { let l = d.label.clone(); cx.new(|_| Ghost(l)) })
                .drag_over::<DragProj>({ let a = c("accent"); move |s, _, _, _| s.border_t_2().border_color(a) })
                .on_drop(cx.listener({ let target = pid_new.clone(); move |this, d: &DragProj, _, cx| { let _ = this.tx.try_send(Command::Action("reorder-project".into(), format!("{}\u{1f}{}", d.id, target))); cx.notify(); } }))
                .on_mouse_down(MouseButton::Right, { let pidm = pid_new.clone(); let proj = project.clone(); cx.listener(move |this, e: &MouseDownEvent, _, cx| { let items = crate::screens::ctxmenu::project_items_of(&pidm, &proj); this.ctx_open(e.position, items, cx); }) })
                .child(with_rect(div().id(SharedString::from(format!("fold-{pid_new}"))), || format!("fold:{pid_new}")).w(px(16.)).flex_shrink_0().flex().items_center().cursor_pointer().hover(|s| s.bg(c("raise"))).child(ic(light, if closed { "chevron-right" } else { "chevron-down" }, 14., "dim"))
                    .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); let _ = this.tx.try_send(Command::Action("flag".into(), fold_value.clone())); cx.notify(); })))
                .child(crate::screens::badge::mark(light, project)).child(div().flex_1().min_w_0().flex().items_center().gap_2().relative().child(if renaming { crate::screens::siderow::field(light, &self.screens.fields, &qpid, self.screens.ctx.is_some() || self.screens.ctx_field.is_some()) } else { icon_label().child(crate::streamer::project_shown(&string(project, "title")).to_uppercase()).into_any_element() }).children((!renaming).then(|| crate::screens::badge::place(light, &project["mark"], project["also"].as_str().unwrap_or(""), &format!("proj-{pid_new}"))).flatten())
                    /* i18n-ok: ctl labels and ui: ids the drivers press */ .children((!renaming).then(|| crate::screens::hints::digit_of(&self.screens.hold_projects, &pid_new).map(|n| crate::screens::hints::over_end(crate::screens::hints::digit(light, n)))).flatten())).when(!renaming, |d| d.child(with_rect(div().id(SharedString::from(format!("new-{pid_new}"))), || "ui:New thread".to_string()).cursor_pointer().tooltip(crate::keys::tip("New thread", &if pid_new == new_here { crate::keys::hint(&self.local, "new") } else { String::new() }, light)).on_click({ let new_on = project["newOn"].clone(); cx.listener(move |this, e: &ClickEvent, _, cx| { cx.stop_propagation();
                        // a project also on linked machines: the + asks which machine the thread starts on
                        let items = crate::screens::ctxmenu::new_items(&pid_new2, &new_on); if items.len() > 1 { this.ctx_open(e.position(), items, cx); return }
                        this.arm_new(); let _ = this.tx.try_send(Command::Action("new-thread".into(), pid_new2.clone())); cx.notify(); }) }).child(ic(light, "plus", 16., "dim")))).into_any_element());
            if project["look"].is_object() {
                for v in crate::screens::badge::choices(&project["look"], "colors").into_iter().chain(crate::screens::badge::choices(&project["look"], "icons")) { ctl.push(CtlEntry { id: format!("look:{}", v.1), label: v.0, ctl: Ctl::Node("look-set".into(), v.1) }); }
                if let Some((label, value)) = crate::screens::badge::again(&project["look"]) { ctl.push(CtlEntry { id: "look:again".into(), label, ctl: Ctl::Node("look-again".into(), value) }); }
                rows.push(crate::screens::badge::editor(cx, light, &pid_thr, &project["look"]));
            }
            if closed { continue } // folded: the head alone (0.14 project-closed:<id>)
            // the project's swarms (docs/SWARM.md), above its threads: the hub leaves their members out of the shelves
            { let open_room = if self.data["bot"]["kind"] == "room" { string(&self.data["bot"], "id") } else { String::new() }; rows.extend(crate::screens::swarm::side_rows(cx, light, project, &open_room, &mut ctl)); }
            for t in project["threads"].as_array().into_iter().flatten() { rows.push(self.side_thread(cx, light, t, &pid_thr, "", quiet, &mut ctl)); }
            // a long list: the hub's page controls for the rest (at most 48 rows a picture)
            if let Some(row) = pager_row(cx, format!("pg-t-{pid_thr}"), &project["threadsPage"], light, &mut ctl) { rows.push(row); }
            // the Settled shelf: a drop-down at the foot of the project; the hub builds its rows only while it is open
            let settled_n = project["settledCount"].as_u64().unwrap_or_else(|| project["settled"].as_array().map_or(0, |a| a.len() as u64));
            let settled_open = project["open"].as_bool().unwrap_or(false);
            if settled_n > 0 || settled_open {
                let value = string(project, "id");
                /* i18n-ok: a ctl label */ ctl.push(CtlEntry { id: format!("settled:{pid_set}"), label: format!("Settled ({settled_n})"), ctl: Ctl::Node("flag".into(), value.clone()) });
                rows.push(with_rect(div().id(SharedString::from(format!("settled-{pid_set}"))), || format!("settled:{pid_set}")).flex().items_center().gap_1().pl(px(6.)).pr_3().h(crate::scale::tpx(26.)).text_size(crate::scale::tpx(11.)).text_color(c("faint")).cursor_pointer().hover(|s| s.bg(c("raise")))
                    .child(div().w(px(16.)).flex_shrink_0().child(ic(light, if settled_open { "chevron-down" } else { "chevron-right" }, 14., "dim"))).child(tf("gpui.b.settled.shelf", &[("n", settled_n.into())]))
                    .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("flag".into(), value.clone())); cx.notify(); })).into_any_element());
                if settled_open { for t in project["settled"].as_array().into_iter().flatten() { rows.push(self.side_thread(cx, light, t, &pid_thr, "", true, &mut ctl)); } if let Some(row) = pager_row(cx, format!("pg-s-{pid_thr}"), &project["settledPage"], light, &mut ctl) { rows.push(row); } }
            }
            // the Archived shelf: under Settled, folded until opened (the hub's `arch:<project>` flag); a row's menu brings it back
            let arch_n = project["archivedCount"].as_u64().unwrap_or_else(|| project["archived"].as_array().map_or(0, |a| a.len() as u64));
            let arch_open = project["archOpen"].as_bool().unwrap_or(false);
            if arch_n > 0 || arch_open {
                let value = string(project, "value");
                ctl.push(CtlEntry { id: format!("archived:{pid_set}"), label: format!("Archived ({arch_n})") /* i18n-ok: a ctl label */, ctl: Ctl::Node("flag".into(), value.clone()) });
                rows.push(with_rect(div().id(SharedString::from(format!("archived-{pid_set}"))), { let p = pid_set.clone(); move || format!("archived:{p}") }).flex().items_center().gap_1().pl(px(6.)).pr_3().h(crate::scale::tpx(26.)).text_size(crate::scale::tpx(11.)).text_color(c("faint")).cursor_pointer().hover(|s| s.bg(c("raise")))
                    .child(div().w(px(16.)).flex_shrink_0().child(ic(light, if arch_open { "chevron-down" } else { "chevron-right" }, 14., "dim"))).child(crate::i18n::tf("gpui.sidebar.archived.count", &[("n", arch_n.into())]))
                    .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("flag".into(), value.clone())); cx.notify(); })).into_any_element());
                if arch_open { for t in project["archived"].as_array().into_iter().flatten() { rows.push(self.side_thread(cx, light, t, &pid_thr, "", true, &mut ctl)); } if let Some(row) = pager_row(cx, format!("pg-a-{pid_thr}"), &project["archivedPage"], light, &mut ctl) { rows.push(row); } }
            }
        }
        // the Active view: threads that need the person first, then the settled ones folded under "Settled N"
        for t in self.data["active"].as_array().into_iter().flatten() {
            let pid = string(t, "projectId"); let pid = pid.rsplit_once('|').map_or(pid.as_str(), |(_, r)| r).to_string();
            let sub = crate::streamer::project_shown(&string(t, "project"));
            rows.push(self.side_thread(cx, light, t, &pid, &sub, false, &mut ctl));
        }
        if let Some(n) = self.data["activeSettled"]["count"].as_u64().filter(|n| *n > 0) {
            let open = self.data["activeSettled"]["open"].as_bool().unwrap_or(false);
            /* i18n-ok: a ctl label */ ctl.push(CtlEntry { id: "side-settled".into(), label: "Settled".into(), ctl: Ctl::Node("side-settled".into(), String::new()) });
            rows.push(with_rect(div().id("side-settled"), || "side-settled".to_string()).flex().items_center().gap_2().px_3().py_1().mt_2().text_size(crate::scale::tpx(11.)).text_color(c("accent")).cursor_pointer().hover(|s| s.bg(c("raise")))
                .child(ic(light, if open { "chevron-down" } else { "chevron-right" }, 14., "dim")).child(tf("gpui.b.settled.active", &[("n", n.into())]))
                .on_click(cx.listener(|this, _, _, cx| { let _ = this.tx.try_send(Command::Action("side-settled".into(), String::new())); cx.notify(); })).into_any_element());
            for t in self.data["activeSettled"]["rows"].as_array().into_iter().flatten() {
                let pid = string(t, "projectId"); let pid = pid.rsplit_once('|').map_or(pid.as_str(), |(_, r)| r).to_string();
                let sub = crate::streamer::project_shown(&string(t, "project"));
                rows.push(self.side_thread(cx, light, t, &pid, &sub, true, &mut ctl));
            }
        }
        } // (not sectioned)
        for page in self.data["sidebarPages"].as_array().into_iter().flatten().filter(|_| !sectioned) { // (the projects' pagers: the sections page nothing)
            for key in ["projects", "active", "legacy"] { if let Some(row) = pager_row(cx, format!("pg-{key}"), &page[key], light, &mut ctl) { rows.push(row); } }
        }
        // Chats with no project: the old Scratch chats, the last fold of the list and drawn as one (the head of Quiet or Archived: it is the same kind of
        // thing, what is left once the projects are listed). Nothing starts here; a chat that wants attention always has its row, the rest open from this
        // row or from a search. It was "Conversation history" in the accent colour, which said neither what it holds nor why it is apart
        let history = &self.data["conversationHistory"];
        if history["toggle"] == true {
            let (n, open) = (history["count"].as_u64().unwrap_or(0), history["open"] == true);
            /* i18n-ok: a ctl label */ ctl.push(CtlEntry { id: "side-history".into(), label: "Chats with no project".into(), ctl: Ctl::Node("flag".into(), "conversation-history".into()) });
            rows.push(with_rect(div().id("side-history"), || "side-history".to_string()).flex().items_center().gap_2().pl(px(6.)).pr_3().pt_3().pb_1().text_size(crate::scale::tpx(11.)).text_color(c("dim")).cursor_pointer().hover(|s| s.text_color(c("text")))
                .tooltip(crate::keys::tip(&crate::i18n::trs("Older chats that belong to no project, kept as they are. New chat starts a new one."), "", light))
                .child(ic(light, if open { "chevron-down" } else { "chevron-right" }, 14., "dim")).child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(tf("gpui.b.history.count", &[("n", n.into())]).to_uppercase()))
                .on_click(cx.listener(|this, _, _, cx| { let _ = this.tx.try_send(Command::Action("flag".into(), "conversation-history".into())); cx.notify(); })).into_any_element());
        }
        for t in self.data["legacy"].as_array().into_iter().flatten() { rows.push(self.side_thread(cx, light, t, "", "", false, &mut ctl)); }
        // the Older group of projects (no live thread, quiet for a while): a row that opens and shuts it
        if let Some(n) = self.data["olderProjects"]["count"].as_u64().filter(|_| !sectioned) { // (the sections have Quiet instead)
            let open = self.data["olderProjects"]["open"].as_bool().unwrap_or(false);
            /* i18n-ok: a ctl label */ ctl.push(CtlEntry { id: "side-older".into(), label: "Older projects".into(), ctl: Ctl::Node("side-older".into(), String::new()) });
            rows.push(with_rect(div().id("side-older"), || "side-older".to_string()).flex().items_center().gap_2().px_3().py_1().text_size(crate::scale::tpx(11.)).text_color(c("accent")).cursor_pointer().hover(|s| s.bg(c("raise")))
                .child(ic(light, if open { "chevron-down" } else { "chevron-right" }, 14., "dim")).child(tf(if open { "gpui.b.older.open" } else { "gpui.b.older" }, &[("n", n.into())]))
                .on_click(cx.listener(|this, _, _, cx| { let _ = this.tx.try_send(Command::Action("side-older".into(), String::new())); cx.notify(); })).into_any_element());
        }
        self.screens.parts.projects_ctl = ctl;
        let scroll = self.pane_scroll("projects");
        div().size_full().relative().flex().flex_col()
            .child(div().id("sidebar-list-projects").flex_1().min_h_0().overflow_y_scroll().track_scroll(&scroll).pb_2().children(rows))
            .child(crate::screens::scrollbar::bar("sidebar", crate::screens::scrollbar::Src::Handle(scroll), light))
            .into_any_element()
    }
    /// The sidebar's shell: top banners + the three pane headers, mounting each open pane's body as its own cached `Part`.
    pub(crate) fn sidebar_shell(&mut self, cx: &mut Context<Self>) -> AnyElement {
        prof!("ui.sidebar");
        let light = self.light();
        let c = |name: &str| theme::color(light, name);
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(r) = crate::screens::onboard::resume_row(cx, light, &self.data) { rows.push(r); }
        // always on: listening is shown at the top of the sidebar whenever it is on
        if let Some(r) = crate::screens::voice::always_row(cx, light, &self.screens.voice, self.screens.voice.always_wanted) { rows.push(r); }
        // the bot's one line (the hub's presence: its key and values, said from this client's catalog); a hub from before it sends the home alone
        let presence = &self.data["presence"];
        let mut said = if self.data["home"]["moving"]["state"] == "failed"
            && self.data["home"]["moving"]["note"].as_str().is_some_and(|s| !s.is_empty())
        {
            let mv = &self.data["home"]["moving"];
            let to = mv["to"].as_str().unwrap_or("");
            let raw = mv["note"].as_str().unwrap_or("").trim();
            let clean = raw
                .strip_prefix("home.import:").or_else(|| raw.strip_prefix("home.file:"))
                .or_else(|| raw.strip_prefix("home.finish:")).unwrap_or(raw).trim();
            let low = clean.to_ascii_lowercase();
            let note = if low.contains("enospc") || low.contains("no space left on device") {
                let who = if to.is_empty() { /* i18n-ok: fallback machine label */ "The target machine" } else { to };
                /* i18n-ok: humanized disk-full detail matching host rows */ format!("{who} is out of disk space.")
            } else {
                clean.to_string()
            };
            Some((crate::i18n::tf("home.move.failed.note", &[("note", note.into())]), true))
        } else if presence.is_object() {
            presence_line(presence)
        } else {
            home_away_line(&self.data["home"])
        };
        let held_elsewhere = said.is_none()
            && self.data["home"]["kind"].as_str().is_some_and(|k| !k.is_empty() && k != "local")
            && self.data["home"]["online"].as_bool() == Some(true)
            && self.data["home"]["name"].as_str().is_some_and(|n| !n.is_empty());
        if held_elsewhere {
            let name = self.data["home"]["name"].as_str().unwrap_or("");
            said = Some((/* i18n-ok: remote holder sidebar label */ format!("Uberbot runs on {name}"), false));
        }
        let pending_reclaim = said.is_none()
            && self.data["info"]["home.reclaim"].as_str()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .is_some_and(|r| r["demoted"] != true && r["dismissed"] != true && !r["from_name"].as_str().unwrap_or("").is_empty());
        if pending_reclaim {
            let from = self.data["info"]["home.reclaim"].as_str()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .and_then(|r| r["from_name"].as_str().map(str::to_string))
                .unwrap_or_default();
            said = Some((/* i18n-ok: pending reclaim sidebar warning */ format!("Waiting for {from} to stop its old copy"), false));
        }
        if let Some((line, bad)) = said {
            let dismissible = if presence.is_object() { presence_offers(presence, "dismiss") } else { home_move_dismissible(&self.data["home"]) };
            let retrying = pending_reclaim || presence["tone"] == "warn" || self.data["home"]["moving"]["step"] == "retrying";
            let prog = move_progress(presence, &self.data["home"]);
            let mut top = div().flex().items_center().gap_1()
                .text_size(crate::scale::tpx(11.)).text_color(if bad { c("bad") } else if retrying { c("warn") } else { c("dim") })
                .child(div().flex_1().min_w_0().child(line));
            if bad && dismissible {
                let retry_to = self.data["home"]["moving"]["link"].as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| self.data["home"]["moving"]["to"].as_str().filter(|s| !s.is_empty()))
                    .unwrap_or("")
                    .to_string();
                top = top.child(
                    div().id("home-away-retry").flex_shrink_0().px_1().cursor_pointer()
                        .text_color(c("accent")).hover(|s| s.text_color(c("text")).bg(c("raise")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !retry_to.is_empty() {
                                let _ = this.tx.try_send(Command::Rpc("home.move".into(), crate::screens::settings::Secret(serde_json::json!({"to": retry_to})), "home-move-retry"));
                                cx.notify();
                            } else {
                                this.screens.settings_ui.left = "machines".into();
                                this.open_settings(cx);
                            }
                        }))
                        .child(crate::i18n::t("tools.retry")),
                );
            }
            if dismissible {
                top = top.child(
                    /* i18n-ok: a ui: id the drivers press */ with_rect(div().id("home-away-dismiss"), || "ui:Dismiss home move".to_string())
                        .flex_shrink_0().px_1().cursor_pointer().text_color(c("dim")).hover(|s| s.text_color(c("text")).bg(c("raise")))
                        .tooltip(crate::keys::tip_raw(&crate::i18n::t("approval.dismiss"), "", light))
                        .on_click(cx.listener(|this, _, _, cx| {
                            let _ = this.tx.try_send(home_move_dismiss_cmd());
                            cx.notify();
                        }))
                        .child("×"),
                );
            }
            let mut row = div().id("home-away-row").px_3().py_1().border_b_1().border_color(c("line")).bg(c("panel"))
                .flex().flex_col().gap_1().child(top);
            if held_elsewhere {
                row = row.cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
                    this.screens.settings_ui.left = "machines".into();
                    this.open_settings(cx);
                }));
            }
            if let Some((done, total)) = prog {
                let frac = (done.min(total) as f32 / total as f32).clamp(0., 1.);
                let bar_color = if retrying { c("warn") } else { c("accent") };
                row = row.child(
                    div().id("home-away-progress").h(px(2.)).w_full().bg(c("line"))
                        .child(div().h_full().w(relative(frac)).bg(bar_color)),
                );
            }
            rows.push(row.into_any_element());
        }
        let mut ctl: Vec<CtlEntry> = Vec::new();
        let panes = self.side_panes();
        // a window too short for every open pane at this text size: the stack scrolls, no pane is drawn over what is under the sidebar's list
        let mut stack = div().id("side-stack").flex_1().min_h_0().flex().flex_col().overflow_y_scroll();
        // the open pane over the one being drawn: the divider on a header's top edge is between those two
        let mut above: Option<String> = None;
        for (i, p) in panes.iter().enumerate() {
            stack = stack.child(self.pane_head(cx, light, p, above.clone(), i == 0, &mut ctl));
            if !p.open {
                match p.id.as_str() {
                    "crew" => self.screens.parts.crew_ctl.clear(),
                    "focus" => self.screens.parts.focus_ctl.clear(),
                    _ => self.screens.parts.projects_ctl.clear(),
                }
                continue;
            }
            above = Some(p.id.clone());
            // the open panes share the height left by the headers in proportion to their sizes
            let mut st = StyleRefinement::default().min_h(crate::scale::tpx(crate::screens::sidetabs::PANE_LEAST.min(40.)));
            st.flex_grow = Some(p.size.max(1.));
            st.flex_shrink = Some(1.);
            st.flex_basis = Some(relative(0.).into());
            let draw: crate::part::Draw = match p.id.as_str() {
                "crew" => Backplane::sidebar_crew_part,
                "focus" => Backplane::sidebar_focus_part,
                _ => Backplane::sidebar_projects_part,
            };
            stack = stack.child(self.screens.parts.el(draw, st, cx));
        }
        // every pane folded: the headers stay at the top
        self.screens.parts.side_ctl = ctl;
        /* i18n-ok: a key context */ div().id("sidebar").size_full().flex().flex_col().track_focus(&self.screens.side_focus).key_context("Sidebar")
            .children(rows)
            .child(stack).into_any_element()
    }
    /// The 3D pages' upkeep, once a frame by the window that draws the viewer: retired pages give their pictures back to that window's atlas,
    /// the background follows the setting and the theme, and pictures no longer on show leave the atlas once the GPU is done with them.
    pub(crate) fn solid_upkeep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for page in self.screens.retired_solids.drain(..) { page.update(cx, |p, _| p.release(window)); }
        let back = self.local.viewer_backdrop(self.light()); back.make_current();
        let renderer = self.local.renderer_mode(); renderer.make_current();
        if let Some(s) = self.screens.active_solid().cloned() { let (part, split) = (crate::screens::plotview::probed_part(self), self.data["thread"]["viewer"]["open"] == "split"); s.update(cx, |p, _| { p.set_backdrop(back); p.set_renderer(renderer); p.set_probe(&part); p.names_probe = !split; }); }
        if crate::screens::viewer::is_tiled(&self.data["thread"]["viewer"]) {
            let part = crate::screens::plotview::probed_part(self);
            for page in self.screens.tile_solids() {
                page.update(cx, |p, _| { p.set_backdrop(back); p.set_renderer(renderer); p.set_probe(&part); p.collect(window); });
            }
        }
        for (slot, page) in &self.screens.solids {
            if page.read(cx).atlas_images() > 0 {
                let shown = self.screens.plots.watches(slot) || self.screens.solid_slot.as_ref().is_some_and(|active| active == slot)
                    && crate::screens::viewer::shows_solid(&self.data["thread"]);
                page.update(cx, |p, _| { if !shown { p.put_away(); } p.collect(window); });
            }
        }
    }
    /// The viewer's page, a part of the window (part.rs): a board or schematic is drawn again only when the page itself changed, not for
    /// a hover in the sidebar or the caret's blink.
    pub(crate) fn viewer_part(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        prof!("ui.viewer");
        let light = self.light();
        let docked = crate::screens::viewer::is_tiled(&self.data["thread"]["viewer"]);
        let open = crate::screens::viewer::pane_page(&self.data["thread"], false)
            .map(|(kind, _)| kind).unwrap_or_default();
        let key = (self.data["thread"]["id"].as_str().unwrap_or_default().to_owned(), open.clone());
        let privacy = &mut self.screens.streamer;
        if privacy.revealed.as_ref() != Some(&key) { privacy.revealed = None; }
        let protected = privacy.why.is_some() && (docked || matches!(open.as_str(), "pdf" | "image")
            || (open == "browser" && cfg!(feature = "cef")));
        if protected && privacy.revealed.is_none() {
            let c = |n: &str| crate::theme::color(light, n);
            return div().size_full().flex().flex_col()
                .child(div().flex().justify_end().child(crate::screens::viewer::viewer_close(cx, light, Some(&open))))
                .child(div().flex_1().flex().flex_col().items_center().justify_center().gap_2().text_color(c("dim"))
                    .child(crate::i18n::t("gpui.streamer.cover"))
                    .child(div().id("streamer-show-viewer").cursor_pointer().border_1().border_color(c("line"))
                        .px_2().py_1().text_color(c("text")).hover(|s| s.bg(c("raise")))
                        .child(trs("Show this view anyway"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.screens.streamer.revealed = Some(key.clone()); cx.notify();
                        })))).into_any_element();
        }
        crate::screens::xprobe::zoom_pending(self);
        let reg = self.screens.reg.clone(); reg.borrow_mut().begin_outside(); reg.borrow_mut().app = Some(cx.entity().downgrade());
        // the Backplane KiCad update at Edit: a row of its own above the pane (screens/kicad_update.rs), only while an editor is up
        let update = if self.screens.kicad.is_some() { crate::screens::kicad_update::view(self, cx) } else { None };
        self.screens.plots[0].loading.begin_frame(self.data["thread"]["id"].as_str().unwrap_or(""));
        let review_panel = crate::screens::mgmt::review_panel(self, cx);
        let el = if docked {
            crate::screens::tiles::page(self, window, cx, light, review_panel)
        } else {
            let thread = &self.data["thread"];
            let editor = self.kicad_for(thread, cx);
            let studio = if editor.is_none() && !thread["diff"].is_object() { self.studio_view(None,window,cx) } else { None };
            let fallback = self.screens.studio.fallback;
            let thread = &self.data["thread"];
            let solidcraft = self.solidcraft_for(thread, cx);
            let solid = self.screens.active_solid().cloned();
            if studio.is_some() && let Some(page) = &solid {
                page.update(cx, |page, _| page.put_away());
            }
            let (pv, split) = self.screens.plots.views();
            crate::screens::viewer::page(cx, &reg, &mut self.screens.parsed, light, &self.screens.files, &self.screens.media_copy, &self.screens.images, self.screens.attacher.target.as_ref(), thread, &self.screens.plot, pv, split, studio, fallback, solid.as_ref(), self.screens.browser.as_ref().map(|(_, b)| b), editor.as_ref(), solidcraft.as_ref(), update, review_panel, &self.screens.mgmt.checks, &self.screens.tile_menu)
        };
        let el = if protected {
            div().size_full().flex().flex_col().child(div().id("streamer-hide-viewer").cursor_pointer()
                .text_color(crate::theme::color(light, "warn")).py_1().px_2()
                .child(trs("View visible · Hide again"))
                .on_click(cx.listener(|this, _, _, cx| { this.screens.streamer.revealed = None; cx.notify(); })))
                .child(div().flex_1().min_h_0().child(el)).into_any_element()
        } else { el };
        { let rows = self.active_rows(); reg.borrow_mut().resolve_by(|id| rows.iter().position(|e| e["id"].as_str() == Some(id))); }
        // full screen: the editor alone, without the management panels' strip under it
        let el = if self.screens.shell.on { crate::screens::shell::stage(self, el, cx) }
            else if crate::screens::viewer::KICAD_SCREEN.load(std::sync::atomic::Ordering::Relaxed) { el }
            else { crate::screens::mgmt::host(self, el, window, cx) };
        self.screens.plots[0].loading.end_frame_and_arm(cx);
        el
    }
    /// The thread's messages, a part of the window (part.rs): a list that draws only the rows on screen.
    pub(crate) fn timeline_part(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        prof!("ui.timeline");
        if crate::screens::subview::wanted(&self.screens.panels, &self.data["thread"]).is_some() { self.screens.parts.rows_ctl.clear(); return self.sub_page(cx) }
        let light = self.light();
        let c = |name: &str| theme::color(light, name);
        self.screens.reg.borrow_mut().begin_rows(); self.screens.reg.borrow_mut().app = Some(cx.entity().downgrade()); self.screens.parts.rows_ctl.clear();
        crate::screens::xprobe::want_names(self); self.screens.reg.borrow_mut().design = self.screens.xprobe.design.clone();
        let thread = &self.data["thread"];
        let has_thread = thread.is_object();
        let no_rows = thread["entries"].as_array().map_or(true, |e| e.is_empty());
        div().id("timeline").size_full().relative().flex().flex_col()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e, w, cx| this.timeline_down(e, w, cx))).on_mouse_down(MouseButton::Right, cx.listener(|this, e, w, cx| this.timeline_down(e, w, cx)))
            .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| { this.scroll_note(e); if this.screens.reg.borrow().tip.is_some() { this.screens.reg.borrow_mut().tip = None; cx.notify(); } }))
            .on_mouse_move(cx.listener(|this, e, _, cx| this.timeline_move(e, cx))).on_mouse_up(MouseButton::Left, cx.listener(|this, e, w, cx| this.timeline_up(e, w, cx))).on_mouse_up_out(MouseButton::Left, cx.listener(|this, e, w, cx| this.timeline_up(e, w, cx)))
            .children(if has_thread && self.selected.rsplit('|').next() == Some(self.screens.find.thread.as_str()) { crate::screens::find::bar(cx, light, &self.screens.find) } else { None })
            .children(self.screens.reg.borrow().tip.clone().map(|(at, t)| skill_tip(light, at, &t)))
            .on_hover(cx.listener(|this, on: &bool, _, cx| { if !*on && this.screens.reg.borrow().tip.is_some() { this.screens.reg.borrow_mut().tip = None; cx.notify(); } }))
            .when(no_rows, |d| {
                let loading = has_thread && thread["loading"] == true;
                let is_bot = has_thread && (thread["isBot"] == true || !string(thread, "bot").is_empty());
                let has_projects = has_workspace_projects(&self.data);
                d.child(crate::screens::onboard::empty_timeline(cx, light, has_thread, loading, is_bot, has_projects, thread["attaching"].as_array().is_some_and(|items| !items.is_empty())))
            })
            .when(!no_rows, |d| d.child(div().flex_1().min_h_0().relative().flex().flex_col()
                .child(list(self.timeline.clone(), cx.processor(|this, ix, _, cx| this.timeline_row(ix, cx))).flex_1().min_h_0())
                .child(crate::screens::scrollbar::bar("timeline", crate::screens::scrollbar::Src::List(self.timeline.clone()), light))))
            .children(thread["live"].as_array().into_iter().flatten().map(|live| div().w_full().flex().justify_center().child(div().w_full().max_w(px(930.)).px_4().py_2().child(trs(&string(live, "text"))))))
            .when(!self.screens.reg.borrow().hover.is_empty(), |d| { let t = self.screens.reg.borrow().hover.clone(); d.child(link_address(light, &t, self.timeline.viewport_bounds().size.width)) })
            // after the list has drawn its rows: put them in reading order, and see whether history is wanted
            .child(canvas({ let (me, reg) = (cx.entity().downgrade(), self.screens.reg.clone()); move |_, window, cx| {
                let Some(this) = me.upgrade() else { return };
                { let rows = &this.read(cx).data["thread"]["entries"]; reg.borrow_mut().resolve_by(|id| rows.as_array().and_then(|r| r.iter().position(|e| e["id"].as_str() == Some(id)))); }
                let needs_poll = { let r = this.read(cx); !r.screens.img_poll && r.screens.images.loading() };
                if needs_poll { window.refresh(); }
                cx.defer(move |cx| this.update(cx, |this, cx| this.history_want(cx)));
            } }, |_, _, _, _| {}).absolute().size_0())
            // far up a long thread: "Latest" goes back to the end (0.14 had the page's scrollbar); it shows and goes as the list is read
            .child(canvas({ let me = cx.entity().downgrade(); move |_, _, cx| {
                let Some(this) = me.upgrade() else { return };
                if this.read(cx).note_far() { cx.defer(move |cx| this.update(cx, |_, cx| cx.notify())); }
            } }, |_, _, _, _| {}).absolute().size_0())
            .when(!no_rows && self.screens.paging_error.is_some(), |d| d.child(div().absolute().top_2().left_0().right_0().flex().justify_center()
                .child(div().id("older-retry").min_w_0().flex().items_center().gap_2().px_3().py_1().border_1().border_color(c("line")).bg(c("raise"))
                    .text_size(crate::scale::tpx(11.)).text_color(c("dim"))
                    .child(flex_label().child(trs("Could not load earlier messages")))
                    .child(div().id("older-retry-btn").px_2().py_0p5().border_1().border_color(c("line")).bg(c("panel")).text_color(c("accent")).cursor_pointer().hover(|s| s.bg(c("raise")))
                        .child(trs("Retry"))
                        .on_click(cx.listener(|this, _, _, cx| this.retry_older(cx)))))))
            .when(!no_rows && self.screens.paging_error.is_none() && self.screens.paging.is_some_and(|t| t.elapsed().as_millis() >= crate::screens::history::SLOW_PAGING_MS as u128), |d| d.child(div().absolute().top_2().left_0().right_0().flex().justify_center()
                .child(div().id("older-loading").px_3().py_1().border_1().border_color(c("line")).bg(c("raise"))
                    .text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(trs("Loading earlier…")))))
            .when(!no_rows && self.far_from_end(), |d| d.child(div().id("to-latest").absolute().bottom_2().right_5().flex().items_center().gap_1().px_3().py_1().border_1().border_color(c("line")).bg(c("raise")).cursor_pointer().hover(|s| s.bg(c("panel")))
                .text_size(crate::scale::tpx(11.)).text_color(c("text")).tooltip(crate::keys::tip("Go to the newest message", "", light)).child(ic(light, "chevron-down", 13., "dim")).child(trs("Latest"))
                .on_click(cx.listener(|this, _, _, cx| { this.timeline_to_end(); cx.notify(); }))))
            .into_any_element()
    }
}

impl Render for Backplane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::scale::set(self.local.text_pct); // every text size this frame draws at goes through it (scale.rs)
        self.nav_see(); // Back and Forward hear what is on show (screens/navhist.rs)
        // the title says where the window is once the hub has said (F4); before that it keeps the start's
        // (not on Linux yet: its e2e scripts and dev-reload.sh find this window by the start's title; they move to WM_CLASS first)
        #[cfg(not(target_os = "linux"))]
        if !self.data.is_null() { let t = crate::screens::detach::main_title(&self.data, self.project_page.as_deref()); if t != self.screens.detach.main_title { window.set_window_title(&t); self.screens.detach.main_title = t; } }
        crate::screens::detach::note_main(window); if let Ok(mut h) = crate::screens::detach::HINT.lock() { *h = crate::keys::hint(&self.local, "viewer-window"); } self.viewer_restore(window, cx);
        self.voice_watch(window.is_window_active()); // always on: the open thread and the window's focus, to the hub when they change
        self.screens.plots[0].layers_key = crate::keys::hint(&self.local, "layers");
        let t_render = std::time::Instant::now();
        if crate::perf::hooked() { crate::perf::frame_start(); cx.defer(|_| crate::perf::frame_end()); }
        crate::screens::improvements::tick(self, window, cx);
        // a 3D page not drawn this frame gives its pictures back to the GPU (they stayed in the atlas until the window closed)
        // and its old pictures leave the atlas once the GPU is done with them (SolidPage::collect)
        // the 3D pages' background follows the setting and the theme, live
        // the 3D pages' pictures live in the atlas of the window that draws the viewer: this one, or the viewer's own (screens/detach.rs)
        if !self.screens.detach.out() { self.solid_upkeep(window, cx); }
        crate::screens::desk::tick(self, window, cx);
        self.term_script(window, cx);
        self.find_seek(window);
        crate::screens::settings::land(self, window, cx);
        // The picker keeps its input for next time. A detached focus handle
        // would swallow app shortcuts after Escape or a click on Cancel.
        if !self.data["folders"].is_object()
            && self.screens.projects.folder.as_ref().is_some_and(|e| e.focus_handle(cx).is_focused(window))
        {
            self.screens.root_focus.focus(window);
        }
        let mut focused_backplane = false;
        if self.want_focus && self.screens.pad.is_none() { self.want_focus = false; self.input.focus_handle(cx).focus(window); focused_backplane = true; }
        if std::mem::take(&mut self.screens.acct.script_menu) { self.combo_account(window, cx); }
        if self.models_pending { self.models_pending = false; self.picker_toggle(window, cx); }
        // Self-heal stale picker/account menu state (thread closed, switched to a project page or loading thread, or switched to a provider
        // without accounts) so an unmounted PickInput or AccountMenu handle never keeps focus or leaves covered() stuck true.
        {
            let chrome = self.thread_chrome_active();
            match crate::screens::combo::reconcile_open(self.screens.picker_open, self.screens.acct.menu, chrome, &self.data["thread"]) {
                crate::screens::combo::MenuHeal::Keep => {
                    if self.chip_menu_covered() {
                        let stranded = self.screens.pick.search.as_ref().is_some_and(|s| s.focus_handle(cx).is_focused(window))
                            || self.screens.acct.focus.as_ref().is_some_and(|f| f.is_focused(window));
                        if stranded {
                            window.focus(&self.screens.root_focus);
                            focused_backplane = true;
                        }
                    }
                }
                crate::screens::combo::MenuHeal::DropAcct => {
                    let was_acct = self.screens.acct.focus.as_ref().is_some_and(|f| f.is_focused(window));
                    self.screens.acct.menu = false;
                    if was_acct {
                        if !self.chip_menu_covered() {
                            let s = self.picker_ensure_search(cx);
                            window.focus(&s.focus_handle(cx));
                        } else {
                            window.focus(&self.screens.root_focus);
                        }
                        focused_backplane = true;
                    }
                }
                crate::screens::combo::MenuHeal::Close => {
                    let stranded = self.screens.pick.search.as_ref().is_some_and(|s| s.focus_handle(cx).is_focused(window))
                        || self.screens.acct.focus.as_ref().is_some_and(|f| f.is_focused(window));
                    self.screens.picker_open = false;
                    self.screens.acct.menu = false;
                    self.screens.pick.cur = None;
                    if stranded {
                        if self.screens.pad.is_none() && !self.chip_menu_covered() {
                            self.input.focus_handle(cx).focus(window);
                        } else {
                            window.focus(&self.screens.root_focus);
                        }
                        focused_backplane = true;
                    }
                }
            }
        }
        if let Some(w) = self.screens.projects.focus.take() { let e = if w == "folder" { self.screens.projects.folder.clone() } else { self.screens.projects.search.clone() }; if let Some(e) = e { window.focus(&e.focus_handle(cx)); focused_backplane = true; } }
        // a rename's title box (a row's Rename, F2) opens with the whole title selected: typing replaces it, as in every file manager
        if let Some(n) = self.screens.focus_field.take() { if let Some(s) = self.screens.fields.get(&n) { let input = s.input.clone(); window.focus(&input.focus_handle(cx)); if n == crate::screens::tools::focus_target(&self.data) && n == "title" { input.update(cx, |c, cx| c.select_everything(cx)); } focused_backplane = true; } }
        // a click elsewhere ends a rename (the box had the keys and lost them, no menu open): a changed title is saved, else it is dropped
        { let slot = if self.data["renaming"].is_object() { self.screens.fields.get("title").map(|s| s.input.clone()) } else { None };
          match slot {
              None => self.screens.rename_was = None,
              Some(input) => { let (has, text) = (input.focus_handle(cx).is_focused(window), input.read(cx).content.to_string());
                  let menu = self.screens.ctx.is_some() || self.screens.ctx_field.is_some();
                  match self.screens.rename_was.clone() {
                      None => if has { self.screens.rename_was = Some(text) },
                      Some(was) => if !has && !menu { self.screens.rename_was = None; let id = string(&self.data["renaming"], "id");
                          crate::screens::settings::flush_fields(self); let _ = self.tx.try_send(crate::screens::tools::rename_leave(&id, &was, &text)); },
                  } } } }
        // Settings opened, or its page changed: the keys go to the Settings window (Esc, Ctrl+K…), not to a field of the page that went away
        // (its input kept the focus, drawn nowhere, and every key went to nothing); the search box keeps them while it has them
        if self.screens.focus_settings { self.screens.focus_settings = false;
            if !self.screens.settings_ui.search.as_ref().is_some_and(|i| i.focus_handle(cx).is_focused(window)) { window.focus(&self.screens.settings_focus); focused_backplane = true; } }
        if self.screens.setup.want_focus { self.screens.setup.want_focus = false; window.focus(&self.screens.setup_focus); focused_backplane = true; }
        if self.screens.palette.focus && !self.screens.detach.palette_here { self.screens.palette.focus = false; if let Some(i) = self.screens.palette.input.clone() { window.focus(&i.focus_handle(cx)); focused_backplane = true; } }
        if self.screens.find.focus { self.screens.find.focus = false; if let Some(i) = self.screens.find.input.clone() { window.focus(&i.focus_handle(cx)); focused_backplane = true; } }
        let proposal_open = crate::screens::proposal_modal::visible(self);
        if proposal_open != self.screens.proposal_was_open {
            self.screens.proposal_was_open = proposal_open;
            if proposal_open { window.focus(&self.screens.proposal_focus); focused_backplane = true; } else { self.want_focus = true; }
        }
        if focused_backplane { self.solidcraft_reclaim_to(window, cx); }
        self.term_layout(window, cx);
        self.frame_marks(window, cx);
        self.hints_frame(window, cx);
        let light = self.light();
        let viewer_pill = self.detached_pill(cx, light);
        if self.swatches { return crate::swatch::view(light).into_any_element(); }
        if self.gallery { return crate::swatch::gallery(light).into_any_element(); }
        if self.fonts { return crate::swatch::fonts(light).into_any_element(); }
        if self.pair.is_some() { let (el, ctl) = crate::screens::pair::view(self, light, window, cx); self.controls = ctl; return el; }
        let c = |name: &str| theme::color(light, name);
        // the selectable text is the rows' part's and the viewer part's (part.rs); with the viewer shut, what its page drew is gone
        if !crate::screens::viewer::is_open(&self.data["thread"]) { self.screens.reg.borrow_mut().begin_outside(); }
        // the asks' cards are the window's own: they draw again below (or are gone)
        self.screens.reg.borrow_mut().begin_asks();
        if self.screens.images.frame() {
            self.screens.images.release(window, cx);
        }
        if self.input.read(cx).light != light { self.input.update(cx, |i, _| i.light = light); for i in self.screens.ask_inputs.values() { i.update(cx, |i, _| i.light = light); } if let Some(i) = self.screens.order_notes.input.clone() { i.update(cx, |i, _| i.light = light); } }
        // the page's Terminal press chose its thread (Backplane::page_act): the terminal opens on it now that the window is here
        if std::mem::take(&mut self.screens.projects.term_want) && !self.screens.term.open { self.term_toggle(window, cx); }
        // the crew pill for the top bar's right group (screens/crewbar.rs); the sidebar's fold it reads is last frame's (a full-window
        // KiCad folds the top bar to no height, the pill with it)
        let top_crew = self.top_crew(cx, light);
        use crate::screens::hubbar::Workspace;
        let workspace = self.workspace();
        let loading = workspace != Workspace::Loaded;
        let waiting = matches!(workspace, Workspace::Starting | Workspace::Restarting);
        let startup_title = match workspace {
            Workspace::Starting => crate::i18n::t("gpui.startup.title"),
            Workspace::Restarting => crate::i18n::t("hub.restarting"),
            Workspace::Unavailable => trs("The hub is not answering"),
            Workspace::Loaded => String::new(),
        };
        let sidebar_el = if loading {
            let mut rows = div().id("workspace-loading-side").size_full().flex().flex_col().gap_4().px_4().py_4()
                .text_color(c("dim")).child(if waiting { crate::i18n::t("gpui.startup.workspace") } else { startup_title.clone() });
            if waiting {
                for width in [0.65, 0.85, 0.52, 0.73, 0.58] {
                    rows = rows.child(div().flex().items_center().gap_2()
                        .child(div().size(px(12.)).bg(c("line")))
                        .child(div().h(px(8.)).w(relative(width)).bg(c("line"))));
                }
            }
            rows.into_any_element()
        } else { self.sidebar_shell(cx) };
        // Backplane's own editor interface (screens/shell.rs): on with a design page in the window, it draws everything round the page itself, so
        // the Classic parts give way as they do for full screen
        let (shell, shell_kicad) = {
            let t = &self.data["thread"]; let v = &t["viewer"];
            let up = crate::screens::viewer::is_open(t) && !crate::screens::projects::page_foreign(&self.data, self.project_page.as_deref(), &self.selected) && !self.screens.detach.out();
            let on = self.local.editor_shell && up && !crate::screens::viewer::is_tiled(v) && !self.screens.solidcraft_full;
            (on, on && self.screens.kicad_window.is_none() && self.kicad_for(t, cx).is_some() && crate::screens::viewer::holds_editor(t))
        };
        crate::screens::shell::frame(self, shell, shell_kicad, cx);
        // the editor interface's parts, made before the window's tree (each reads the app whole)
        use crate::screens::shell as sh;
        let docks = if shell { sh::docks(self, window, cx) } else { self.screens.term.place = None; Default::default() };
        let (shell_thread, shell_side) = (docks.thread, docks.projects);
        // a narrow thread: the model has a line of its own under the message
        let shell_tight = shell_thread.map(|r| r.w).filter(|w| *w < 620. * crate::scale::s());
        let shell_page = docks.page.map(|r| { let page = self.screens.parts.el(Backplane::viewer_part, StyleRefinement::default().flex_1().min_h_0(), cx); sh::put(div(), r).flex().flex_col().when(crate::art::rects_on(), |d| d.child(crate::art::probe_rect("tile:main".into()))).child(page) });
        let shell_top = if shell { vec![sh::top(self, window, cx), sh::tools(self, cx)] } else { vec![] };
        let shell_status = shell.then(|| sh::status(self, self.status == "Connected", cx));
        let shell_menu = if shell { sh::menu(self, window, cx) } else { None };
        let thread = &self.data["thread"];
        let dictating = self.screens.voice.views.get(&self.selected).map_or(false, |v| v["on"] == true);
        let has_thread = thread.is_object();
        // how the window's width is shared: in a narrow window the thread gives way, then the viewer, then the sidebar folds (the rail stays)
        // (a project's page over another project's thread: that thread's panes are not the page's, so none is drawn beside it)
        // the viewer in its own window (screens/detach.rs): none here, the thread takes the room
        let pane_up = crate::screens::viewer::is_open(thread) && !crate::screens::projects::page_foreign(&self.data, self.project_page.as_deref(), &self.selected) && !self.screens.detach.out();
        let (win_w, viewer_open) = (f32::from(window.viewport_size().width), pane_up);
        // a window too narrow for the top bar's words at this text size: Improvements is its icon, Jump gives up its width
        let compact = win_w < 760. * crate::scale::s();
        if crate::screens::viewer::fit(win_w, self.local.sidebar_px as f32, self.sidebar_open, false, viewer_open).0 { self.screens.side_force = false; } // room again: "anyway" is over
        let (side_shown, thread_least, pane_least, share) = crate::screens::viewer::fit(win_w, self.local.sidebar_px as f32, self.sidebar_open, self.screens.side_force, viewer_open);
        // the embedded editor at full size: the sidebar folds and the thread gives all its room (screens/viewer.rs pane)
        let docked = crate::screens::viewer::is_tiled(&thread["viewer"]);
        let kedit = !docked && viewer_open && self.screens.kicad.is_some() && self.screens.kicad_window.is_none() && matches!(thread["viewer"]["open"].as_str(), Some("board" | "schematic" | "3d"));
        // full screen: the editor and its strip are the whole window (no top bar, sidebar, thread, rail or pane bar)
        if !kedit { self.screens.kicad_screen = false; } // the editor left the pane: the next Edit starts in the pane, not over the window
        crate::screens::viewer::SHELL.store(shell, std::sync::atomic::Ordering::Relaxed); crate::screens::viewer::SHELL_PLAIN.store(self.screens.shell.plain, std::sync::atomic::Ordering::Relaxed);
        let kscreen = (self.screens.kicad_screen && kedit) || shell;
        let kfull = kscreen || (!docked && self.screens.kicad_full && viewer_open && self.screens.kicad.is_some() && matches!(thread["viewer"]["open"].as_str(), Some("board" | "schematic" | "3d")));
        crate::screens::viewer::KICAD_SCREEN.store(kscreen, std::sync::atomic::Ordering::Relaxed);
        let sc_mine = self.solidcraft_for(thread, cx).is_some();
        let sc_showing = solidcraft_showing(&self.data, self.project_page.as_deref(), &self.selected);
        let sc_active = viewer_open && sc_mine && self.screens.solidcraft_window.is_none() && sc_showing;
        if !sc_active {
            self.screens.solidcraft_full = false;
        }
        let sc_full = self.screens.solidcraft_full && sc_active;
        // whether the page holds the embedded editor this frame (popped out: its own window does), from this frame's state: macOS hides
        // KiCad's frame by it when the pane is not drawn (#1199: the viewer closed, the PCB Editor stayed on screen)
        if let Some(p) = self.screens.kicad.clone() {
            if p.read(cx).needs_theme_sync(light) { p.update(cx, |p, cx| p.set_light(light, cx)); }
            let mine = self.kicad_for(thread, cx).is_some();
            let in_page = self.screens.kicad_window.is_some() || (!docked && mine && crate::screens::viewer::holds_editor(thread));
            // #1345: off screen because the person moved away (another thread or design, or the viewer closed or on another page): the hub
            // hears it once settled (KicadPane::set_in_page), so the idle close and the cap can apply to it; a sheet over the pane is not this
            // ("thread": another thread than the one the pane was last on screen in, the same project's included; "viewer": the same thread)
            let tid = thread["id"].as_str().unwrap_or("");
            if p.read(cx).in_page != in_page { p.update(cx, |p, cx| p.set_in_page(in_page, if mine && p.page_thread == tid { "viewer" } else { "thread" }, cx)); } // i18n-ok: wire words
            if in_page && p.read(cx).page_thread != tid { let t = tid.to_string(); p.update(cx, |p, _| p.page_thread = t); }
        }
        if let Some(p) = self.screens.solidcraft.clone() {
            if p.read(cx).light != light { p.update(cx, |p, cx| p.set_light(light, cx)); }
            let sc_in_page = self.screens.solidcraft_window.is_some() || (sc_mine && sc_showing);
            if p.read(cx).in_page != sc_in_page { p.update(cx, |p, cx| p.set_in_page(sc_in_page, cx)); }
        }
        // Follow agent in KiCad: the hub learns whether this thread's page holds KiCad and which frame it shows (viewer.state, on change)
        let kshown = match self.screens.kicad.clone() { Some(p) if p.read(cx).in_page => (true, p.read(cx).tab()), _ => (false, String::new()) };
        if self.screens.kicad_shown != kshown { self.screens.kicad_shown = kshown; let me = cx.entity(); cx.defer(move |cx| me.update(cx, |this, _| crate::screens::plotview::report_state(this))); }
        let pane_full = kfull || sc_full || shell;
        let (side_shown, thread_least) = if pane_full { (false, 0.) } else { (side_shown, thread_least) };
        crate::screens::viewer::KICAD_FULL.store(kfull, std::sync::atomic::Ordering::Relaxed); crate::screens::viewer::SOLIDCRAFT_FULL.store(sc_full, std::sync::atomic::Ordering::Relaxed); crate::screens::viewer::KICAD_POPPED.store(self.screens.kicad_window.is_some(), std::sync::atomic::Ordering::Relaxed);
        crate::screens::viewer::set_least(pane_least); crate::screens::viewer::set_share(share); self.screens.side_shown = side_shown;
        // an open panel at the design's side widens the pane at the thread's cost, down to the thread's least (screens/viewer.rs `with_panel`)
        crate::screens::viewer::set_most(win_w - if side_shown { self.local.sidebar_px as f32 } else { crate::screens::viewer::STRIP_W } - crate::screens::viewer::RAIL_W - thread_least);
        crate::screens::viewer::set_panel(if viewer_open { crate::screens::mgmt::side_room(thread, &self.screens.mgmt) } else { 0. });
        let mut ctl: Vec<CtlEntry> = Vec::new(); // the controls drawn this frame (the e2e harness's inventory)
        // project home replaces the thread when the hub selected it
        let home = &self.data["projectHome"];
        let page = self.project_page.clone().filter(|p| crate::screens::projects::find(&self.data, p).is_some());
        let has_home = home.is_object() || page.is_some();
        let has_swarm = self.data["bot"]["kind"] == "room" && self.data["bot"]["swarm"].is_object();
        if !has_swarm { self.screens.swarm_list_key.clear(); self.screens.swarm_post_sigs.clear(); }
        let bot_room = !has_swarm && matches!(self.data["bot"]["kind"].as_str(), Some("room" | "remote"));
        // the project home or a non-swarm room/remote page replaces the rows' part: what it drew last is not on screen (its controls, its text for selection)
        if has_home || bot_room { self.screens.parts.rows_ctl.clear(); self.screens.reg.borrow_mut().begin_rows(); }
        if bot_room { self.screens.reg.borrow_mut().app = Some(cx.entity().downgrade()); }
        // a project's page: a list, so only what is on screen is laid out and painted (Hubble_DK's README drawn whole: 135 ms a frame,
        // every hover); its controls are all listed for the drivers, drawn or not
        let page_list = if let (false, Some(p)) = (home.is_object(), page.as_ref()) {
            let doc = crate::screens::timeline::Doc { imgs: &self.screens.images, target: self.screens.attacher.target.as_ref() };
            for part in [crate::screens::projects::Part::Head, crate::screens::projects::Part::Tail] { let _ = crate::screens::projects::page(cx, &self.screens.reg.clone(), light, &self.data, &self.screens.projects.home, p, &mut ctl, &doc, part,&self.local); }
            let n = if self.screens.projects.home.pid == *p { self.screens.projects.home.readme.len() } else { 0 };
            let want = crate::screens::projects::items(n);
            let st = &self.screens.home_list;
            if self.screens.home_list_key != *p { st.reset(want); self.screens.home_list_key = p.clone(); }
            else if st.item_count() != want { let old = st.item_count(); st.splice(1..old.saturating_sub(1).max(1), n); }
            self.screens.home_anchors = crate::screens::projects::anchors(if n > 0 { &self.screens.projects.home.readme } else { &[] });
            true
        } else { self.screens.home_list_key.clear(); false };
        let home_els: Vec<AnyElement> = if page_list { Vec::new() } else if has_home {
            home["cards"].as_array().into_iter().flatten().take(60).enumerate().map(|(i, k)| node_el(cx, k, light, 0, &format!("h{i}"), &mut ctl)).collect()
        } else { Vec::new() };
        // popup
        // the popup is the hub's: rows are shown when thread.skills is non-empty (no client-side rows)
        let input = self.input.read(cx);
        let text = input.content.as_ref();
        let caret = input.editor().head();
        if self.screens.popup_off.as_ref().is_some_and(|(d, c)| d != text || *c != caret) {
            self.screens.popup_off = None;
        }
        let box_th = crate::screens::box_thread(&self.selected, self.project_page.is_some());
        let skills = crate::screens::effective_popup_skills(thread, self.screens.popup_fast.as_ref(), box_th, text, caret);
        self.screens.popup_shut = self.screens.popup_off.is_some() || skills.is_none();
        let skills = skills.filter(|_| !self.screens.popup_shut);
        // the highlighted row starts at the first for each new set of rows; the composer is told so Up/Down/Tab drive the popup while it shows
        { let key = self.popup_rows(cx).join("\u{1f}"); if key != self.screens.popup_key { self.screens.popup_key = key; self.screens.popup_ix = 0; self.screens.popup_scroll.scroll_to_item(0); } }
        let popup_ix = self.screens.popup_ix.min(skills.map_or(0, |s| s.len()).saturating_sub(1));
        // eight rows show; the rest scroll, and the highlighted row is kept in view (glue.rs)
        let mut popup = div().id("popup-list").track_scroll(&self.screens.popup_scroll).max_h(px(8. * 28.)).overflow_y_scroll().flex().flex_col().py_1();
        let mut group = String::new();
        for (index, skill) in skills.into_iter().flatten().enumerate() {
            // a source's rows sit under its name (the hub groups them; rows without one draw as before); the name is drawn in its first row's box,
            // so the list keeps one child per row and scroll_to_item(popup_ix) lands on the highlighted row
            let g = skill.get("group").and_then(Value::as_str).unwrap_or("").to_string();
            let head = (!g.is_empty() && g != group).then(|| div().px_3().pt_1().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(trs(&g)));
            group = g;
            let word = skill.get("word").or_else(|| skill.get("name")).and_then(Value::as_str).unwrap_or("").to_string();
            let machine = skill.get("online").and_then(Value::as_bool).filter(|_| word.starts_with('~'));
            let label = if machine.is_some() { word.clone() } else { skill.get("label").and_then(Value::as_str).unwrap_or(&word).to_string() };
            let badge = machine.map(|online| {
                let status = if skill["local"] == true { trs("Local") } else if online { trs("Online") } else { trs("Offline") };
                div().flex_shrink_0().px_1().text_size(crate::scale::tpx(12.)).border_1().border_color(c("line"))
                    .text_color(c(if online { "ok" } else { "dim" })).child(status)
            });
            let desc = ["text", "hint", "desc", "detail", "about"].iter().find_map(|k| skill.get(*k).and_then(Value::as_str)).unwrap_or("").to_string();
            /* i18n-ok: brackets round the hub's note, drawn through trs */ let desc = match skill.get("note").and_then(Value::as_str) { Some(n) if !n.is_empty() => format!("[{}] {desc}", trs(n)), _ => desc };
            ctl.push(CtlEntry { id: format!("skill:{word}"), label: label.clone(), ctl: Ctl::Skill(word.clone()) });
            popup = popup.child(div().flex().flex_col().children(head).child(with_rect(div().id(("skill", index)), || format!("skill:{word}")).flex().gap_3().px_3().py_1().cursor_pointer().when(index == popup_ix, |d| d.bg(c("raise"))).hover(|s| s.bg(c("raise")))
                .child(icon_label().max_w(relative(0.6)).overflow_hidden().whitespace_nowrap().font_weight(FontWeight::BOLD).child(label)).children(badge).child(div().flex_1().w_0().overflow_hidden().whitespace_nowrap().text_color(c("dim")).child(desc))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick_word(word.clone(),cx);
                    this.screens.studio.reclaim(window); this.solidcraft_reclaim_to(window, cx);
                    this.input.focus_handle(cx).focus(window); cx.notify();
                }))));
        }
        let signature = self.screens.popup_fast.as_ref().filter(|f| f.thread == box_th && f.draft == text && f.caret == caret && !self.screens.popup_shut)
            .and_then(|f| {
                let p = &f.position;
                let hint = p["hint"].as_str().unwrap_or("");
                if p["showError"] == true { return Some(div().text_size(crate::scale::tpx(12.)).text_color(c("bad")).child(string(p,"error"))) }
                if hint.is_empty() { return None }
                let (active,rest) = hint.split_at(hint.find(['>',']']).map_or(hint.len(),|i|i+1));
                Some(div().flex().gap_1().text_size(crate::scale::tpx(12.)).text_color(c("dim"))
                    .child(div().text_color(c("accent")).child(active.to_owned())).child(rest.to_owned()))
            });
        // the draft's reference words as the hub knows them (`draftRefs`: every sigil): the box draws each as a pill in the word's place; a word the
        // popup offers is a reference too (a row just picked is a pill before the hub's next answer)
        { if self.screens.draft_skills.0 != self.selected { self.screens.draft_skills = (self.selected.clone(), vec![]); }
          let mut refs: Vec<(String, bool)> = thread["draftRefs"].as_array().into_iter().flatten().filter_map(crate::screens::md::RefChip::of).map(|k| { let m = k.missing(); (k.word, m) }).collect();
          for w in skills.into_iter().flatten().filter_map(|s| s.get("word").and_then(Value::as_str)).filter(|w| w.len() > 1 && w.starts_with(['$', '@', '>', '%', '#', '&', '~']) && !w.starts_with("$install") && !w.starts_with("$replace") && !w.contains(char::is_whitespace)) { if !refs.iter().any(|r| r.0 == w) { refs.push((w.to_string(), false)); } }
          let in_sync = thread["draft"].as_str() == Some(self.input.read(cx).content.as_ref());
          if crate::screens::pills::remember(&mut self.screens.draft_skills.1, &refs, thread["draft"].as_str().unwrap_or(""), in_sync) || self.screens.draft_skills.1.is_empty() {
              let k = self.screens.draft_skills.1.clone(); self.input.update(cx, |i, cx| { i.set_skills(k, cx); }); } }
        let show_popup = !self.screens.popup_shut && skills.is_some_and(|s| !s.is_empty());
        if self.input.read(cx).popup_open != show_popup { self.input.update(cx, |c, _| c.popup_open = show_popup); }
        let (pv, pm, py) = (f32::from(self.screens.popup_scroll.bounds().size.height), f32::from(self.screens.popup_scroll.max_offset().height), -f32::from(self.screens.popup_scroll.offset().y));
        let popup_bar = crate::screens::picker::thumb(pv, pv, pm, py).map(|(top, h)| div().absolute().top(px(top)).right(px(2.)).w(px(6.)).h(px(h)).bg(c("faint")).opacity(0.7));
        // chips
        // Thread permissions are read-only here and are not drawn in the composer: the web's composer chip beside the model chip is the account chip.
        /* i18n-ok: parses the hub's picker label */ let ctx = string(&thread["picker"], "label").split("ctx ").nth(1).map(|s| format!("ctx {}", s.split(' ').next().unwrap_or(""))).unwrap_or_default();
        // the one chip (screens/combo.rs): the row's width last frame, less its other controls, is what the chip may use
        let bar_w = self.screens.acct.bar_w.get();
        // infinite context (the hub's bots/recall/progress.rs): the context chip draws the memory's bar and its words instead of the session's context
        let memory = self.data["memory"].clone(); let mem_on = memory.is_object();
        let (tok, ctx) = if mem_on { (crate::i18n::trs(&string(&memory, "line")), crate::i18n::trs(&string(&memory, "short"))) } else { (string(&self.data, "tokChip"), ctx) };
        let plan_chip_w = if crate::screens::planmode::parse(&thread["planMode"]).is_some() { crate::screens::combo::plan_w() } else { 0. };
        let bar_w = if shell_tight.is_some() { bar_w + 210. } else { bar_w }; // the chip has the whole line there
        let (combo_avail, tok_words) = crate::screens::combo::split(if bar_w > 0. { (bar_w - if mem_on { crate::screens::combo::MEM_BAR } else { 0. } - plan_chip_w).max(0.) } else { 0. }, &thread["combo"], &tok, &ctx);
        // the thread's header (screens/head.rs): its state and tools beside the name in the top bar when it has the room, else a row of their own
        // a project's page over a thread: the header is the page's (its project's name), not the thread's
        // a swarm's page over the thread its viewer is drawn for: the page is what is open, so that thread has no header
        // the New swarm form open: the header is the form's (its project / New swarm), as a project's page is, so none of the thread under it shows
        let swarm_form = self.data["newSwarm"].is_object();
        let head_thread = has_thread && !has_home && !swarm_form && !crate::screens::swarm::over_thread(&self.data);
        // a project's page over a thread: its Send starts a new thread on the default model, so nothing of the open thread is drawn there
        // (its dock, its asks and queue, its model, plan and context chips): they would act on the thread, not on what the page sends
        let on_page = has_home; let chrome = thread_chrome_on(on_page, !string(thread, "id").is_empty());
        crate::screens::combo::schedule(&mut self.screens.pick.reset_tick, &thread["combo"], chrome, cx);
        // Keep GPUI's text target for hand-back and IME. The native pane has its own
        // keyboard focus even while GPUI considers the top-level active.
        let native_keys = self.screens.kicad.as_ref().is_some_and(|p| p.read(cx).has_keyboard_in(window));
        if self.input.read(cx).native_keys != native_keys { self.input.update(cx, |i, _| i.native_keys = native_keys); }
        let composer_focused = self.input.read(cx).has_keyboard(window);
        let quiet = Value::Null; let box_thread = if chrome { thread } else { &quiet };
        crate::keys::set_tip_font(&self.local.face());
        crate::keys::set_tip_menu(self.screens.ctx.is_some());
        let head = if head_thread { self.screens.head.layout(window, f32::from(window.viewport_size().width), &string(thread, "title"), &crate::screens::head::header_tools(thread), &self.local.face(), 13. * self.local.text_pct as f32 / 100.) } else { Default::default() };
        let (mut top_mid, mut head_row): (Option<AnyElement>, Option<AnyElement>) = (None, None);
        if head_thread {
            let cells = crate::screens::panels::cells(cx, light, &self.screens.panels, thread);
            let st = crate::screens::head::state(cx, light, thread, cells, self.screens.head.state.clone());
            let tl = crate::screens::head::strip(cx, light, thread, &self.local, head);
            let menu = { let mut items = crate::screens::head::dropped_items(thread, self.screens.head.dropped.get()); items.extend(crate::screens::tools::context_items(thread)); cx.listener(move |this: &mut Self, e: &MouseDownEvent, _, cx| { if !items.is_empty() { this.ctx_open(e.position, items.clone(), cx); } }) };
            if head.one { top_mid = Some(with_rect(div().id("thread-head-top"), || "pane-row-reference".into()).flex_1().min_w_0().h(crate::scale::tpx(crate::screens::head::ROW_H)).overflow_hidden().flex().items_center().mx(px(crate::screens::head::GAP)).on_mouse_down(MouseButton::Right, menu).child(st).child(div().flex_1().min_w(px(crate::screens::head::GAP))).child(tl).into_any_element()); }
            else { head_row = Some(with_rect(div().flex_shrink_0(), || "pane-row-reference".into()).child(div().id("thread-head").h(crate::scale::tpx(crate::screens::head::ROW_H)).flex_shrink_0().flex().items_center().relative().pr(px(crate::screens::head::ROW_END)).border_b_1().border_color(c("rule")).child(crate::screens::head::measure(cx, self.screens.head.row.clone())).on_mouse_down(MouseButton::Right, menu).child(st).child(div().flex_1().min_w(px(crate::screens::head::GAP))).child(tl)).into_any_element()); }
        }
        // the crumb after Backplane: the thread's project, or the project whose page is open, by name
        let form_title = if swarm_form { Some(string(&self.data["newSwarm"], "title")).filter(|t| !t.is_empty()) } else { None };
        let crumb = match form_title.or_else(|| page.as_ref().and_then(|p| crate::screens::projects::find(&self.data, p)).map(|p| string(p, "title")).filter(|t| !t.is_empty())) {
            Some(t) => Some(crate::streamer::project_shown(&t)),
            None => match bot_crumb(&self.data["bot"]) { Some(c) => c, None if head_thread => { let t = string(&thread["project"], "title"); Some(if t.is_empty() { trs("Project") } else { crate::streamer::project_shown(&t) }) } None => Some(trs("Projects")) } };
        let crumb_target = crumb_project_target(&self.data, page.as_deref(), head_thread, swarm_form);
        if let (Some(label), Some(pid)) = (crumb.as_ref(), crumb_target.as_ref()) {
            if !swarm_form { ctl.push(CtlEntry { id: "crumb:project".into(), label: label.clone(), ctl: Ctl::Home(pid.clone()) }); }
        }
        let mut rail_pages = Vec::new();
        let mut rail_tools = Vec::new();
        // held Ctrl: each rail button's bare key in its corner (the old rail's keycaps), lit on the view on show
        let keycaps = self.screens.held == crate::keys::Held::Threads;
        let keycap = move |k: &str, lit: bool| (keycaps && k.chars().count() == 1).then(|| crate::screens::hints::cap(light, &k.to_uppercase(), lit).absolute().top(px(3.)).right(px(3.)));
        crate::screens::viewer::follow(&self.tx, thread);
        // a project's page over a thread that is not the project's (or while its own is loading): the rail is the page's (the hub's list for the
        // project's folder, screens::projects::page_rail), and nothing of that other thread is lit or drawn beside the page
        let page_foreign = crate::screens::projects::page_foreign(&self.data, self.project_page.as_deref(), &self.selected);
        let page_rail = crate::screens::projects::page_rail(&self.data, self.project_page.as_deref(), &self.selected, thread["viewer"]["rail"].is_array()).map(|r| serde_json::json!({"rail": r}));
        let rail_viewer = page_rail.as_ref().unwrap_or(&thread["viewer"]);
        let active_kind = if page_foreign { String::new() } else if thread["diff"].is_object() { "diff".to_owned() } else { crate::screens::viewer::active_kind(&thread["viewer"], self.screens.rail_pending.as_deref()) };
        // the rail's Simulation entry (the hub's word, in a window that can hold KiCad)
        let can_embed = crate::viewers::kicad_pane::local(self.screens.attacher.target.as_ref().map(|t| t.addr.as_str()), thread);
        let dock_editor_active = self.dock_editor_active(thread, can_embed, cx);
        self.screens.palette.editor_active = dock_editor_active;
        let sim_rail = crate::viewers::kicad_pane::rail_simulation(rail_viewer, can_embed).is_some();
        let rows = if bot_room { rail_rows_off(rail_rows(rail_viewer, sim_rail)) } else { rail_rows(rail_viewer, sim_rail) };
        // when the local embedded KiCad pane is on show in this thread, light the rail from its wanted frame (`KicadPane::tab()`,
        // which can be ahead of KiCad while `pending_show` is set), provided the mapped entry exists and is enabled in `rows`
        let pane_frame = can_embed.then(|| self.kicad_for(thread, cx).map(|p| p.read(cx).tab())).flatten();
        let kicad_on = if page_foreign { None } else { kicad_lit_id(&rows, can_embed, crate::screens::viewer::holds_editor(thread), thread["diff"].is_object(), pane_frame.as_deref()) };
        let mut previous_group = None;
        let mut page_top = px(0.);
        let mut selected_row = None;
        let collect_inv = crate::art::rects_on();
        let (mut inv_page, mut inv_tool): (Vec<RailInvRow>, Vec<RailInvRow>) = (Vec::new(), Vec::new());
        let emit_rail = rail_rects_on();
        let (mut m_page_lit, mut m_page_entries, mut m_page_disabled): (Vec<&str>, Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new(), Vec::new());
        let (mut m_tool_lit, mut m_tool_entries, mut m_tool_disabled): (Vec<&str>, Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new(), Vec::new());
        // the root's control inventory is read only by a script run and the check runs' rect report (script.rs `all_controls`): not built otherwise
        let track_ctl = self.script_total > 0 || crate::art::rects_on();
        // a layout row has no button: a script still reaches it by its old id (`rail:Split`)
        // (so does an entry offered from another's header: `rail:Gerbers`, `rail:Simulation`)
        if track_ctl {
            for row in rows.iter().filter(|row| (rail_row_hidden(row.group) || !row.under.is_empty()) && row.state != "disabled") {
                let action = if row.id == "simulation" { Ctl::KicadAct("simulation".into()) } else { Ctl::Rail(row.id.into()) };
                ctl.push(CtlEntry { id: format!("rail:{}", row.label), label: row.label.into(), ctl: action });
            }
        }
        // an entry offered from another's header (the hub's `under`) lights that row while it is on show, so the rail never has none lit
        let lit_under: Vec<&str> = rows.iter().filter(|row| !row.under.is_empty() && row.state != "disabled"
            && viewer_row_on(row, kicad_on, self.screens.rail_pending.as_deref(), &active_kind)).map(|row| row.under).collect();
        let rows: Vec<_> = rows.into_iter().filter(|row| !rail_row_hidden(row.group) && !row.fold).collect();
        // a page whose rail draws tools only (a room's: the hub folds every entry that needs a thread): no column; the tool is a small
        // button at the page's top right, with the same key, and the page takes the width
        let tools_only = rail_tools_only(&rows.iter().map(|row| row.group).collect::<Vec<_>>());
        let labels: Vec<_> = rows.iter().map(|row| trs(row.label)).collect();
        let (label_size, ellipsis) = self.screens.rail_labels.size(&labels, &self.local.face(), f32::from(crate::scale::tpx(11.)), window);
        for (row, label) in rows.into_iter().zip(labels) {
            let is_tool = row.group == "tools";
            let rail = if is_tool { &mut rail_tools } else { &mut rail_pages };
            if !is_tool {
                if previous_group.is_some_and(|g| g != row.group) {
                    rail.push(div().h(px(12.)).flex_shrink_0().into_any_element());
                    page_top += px(12.);
                }
                previous_group = Some(row.group);
            }
            let id = row.id;
            let disabled = row.state == "disabled";
            let active = !disabled && match id {
                "terminal" => self.screens.term.open,
                _ => lit_under.contains(&id) || viewer_row_on(&row, kicad_on, self.screens.rail_pending.as_deref(), &active_kind),
            };
            if !is_tool {
                if active { selected_row = Some((row.id, page_top)); }
                page_top += crate::scale::tpx(48.);
            }
            if emit_rail {
                let (lit, entries, dis) = if is_tool { (&mut m_tool_lit, &mut m_tool_entries, &mut m_tool_disabled) } else { (&mut m_page_lit, &mut m_page_entries, &mut m_page_disabled) };
                entries.push(row.label);
                if disabled { dis.push(row.label); }
                if active { lit.push(row.label); }
            }
            let icon_resolved = art::icon_name(row.icon);
            // its bounds as drawn, for its tooltip: wholly left of the rail, never over the button's own label (keys::tip_left_of)
            let at = std::rc::Rc::new(std::cell::Cell::new(Bounds::default()));
            let mut button = with_rect(div().id(SharedString::from(format!("rail-{}", row.label))), || format!("rail:{}", row.label))
                .relative().flex().flex_col().items_center().h(crate::scale::tpx(48.)).flex_shrink_0().justify_center().gap_1().text_size(px(label_size))
                .border_l_2().border_color(if row.present { gpui::Rgba { a: 0.6, ..c("accent") } } else { gpui::transparent_black().into() })
                .when(active, |d| d.bg(c("raise")).border_color(c("accent")))
                .text_color(c(if active { "text" } else if disabled { "rail-disabled" } else { "dim" }))
                .child(ic(light, icon_resolved.unwrap_or("folder"), 18., if active { "accent" } else if disabled { "rail-disabled-icon" } else { "dim" })).child(div().max_w_full().when(ellipsis, |d| d.whitespace_nowrap().overflow_hidden().text_ellipsis()).child(label))
                .child({ let at = at.clone(); canvas(move |b, _, _| at.set(b), |_, _, _, _| ()).absolute().inset_0() });
            if tools_only {
                button = button.flex_row().h(crate::scale::tpx(26.)).px_2().gap_1().border_1().border_color(c(if active { "accent" } else { "line" })).bg(c("panel"));
            }
            if let Some((text, tone)) = row.badge.filter(|_| !disabled) {
                let text = text.to_owned();
                button = button.child(rail_badge(light, &text, tone).when(tools_only, |d| d.top(px(2.)).left(px(20.))).when(art::rects_on(), |d| d.child(art::probe_rect(format!("rail-badge:{id}:{text}")))));
            }
            if disabled {
                button = button.tooltip(crate::keys::tip_left_of(&crate::i18n::tr(row.why), light, at.clone()));
                if collect_inv {
                    (if is_tool { &mut inv_tool } else { &mut inv_page }).push(RailInvRow {
                        id: id.into(), label: trs(row.label), group: row.group.into(), state: "disabled".into(), disabled: true,
                        icon: row.icon.into(), icon_known: icon_resolved.is_some(),
                        tooltip_label: trs(row.why), tooltip_hint: String::new(),
                        key: row.key.into(), keycap_drawn: String::new(), keycap_eligible: false,
                    });
                }
            } else {
                let letter = row.key;
                let hint = rail_hint(&self.local, id, letter);
                let cap_el = keycap(letter, active);
                if collect_inv {
                    let cap_drawn = if cap_el.is_some() { letter.to_uppercase() } else { String::new() };
                    (if is_tool { &mut inv_tool } else { &mut inv_page }).push(RailInvRow {
                        id: id.into(), label: trs(row.label), group: row.group.into(), state: (if active { "on" } else { "off" }).into(), disabled: false,
                        icon: row.icon.into(), icon_known: icon_resolved.is_some(),
                        tooltip_label: trs(row.label), tooltip_hint: hint.clone(),
                        key: letter.into(), keycap_drawn: cap_drawn, keycap_eligible: letter.chars().count() == 1,
                    });
                }
                let layout = &thread["viewer"]["layout"];
                let add_beside = !is_tool && !page_foreign && id != "split" && layout["focus"].is_string()
                    && !dock_editor_active;
                let mut tooltip = crate::keys::tip_text(&trs(row.label), &hint);
                for line in rail_tip_lines(id, row.badge) { tooltip.push('\n'); tooltip.push_str(&line); }
                if add_beside {
                    tooltip.push('\n');
                    tooltip.push_str(&crate::i18n::t("viewer.tile.rail.add"));
                    let kind = id.to_owned();
                    button = button.on_mouse_up(MouseButton::Middle, cx.listener(move |this, _, _, cx| {
                        crate::screens::tile_menu::rail_add(this, &kind, cx);
                        cx.stop_propagation();
                    }));
                }
                button = button.cursor_pointer().hover(|s| s.bg(c("raise")).text_color(c("text")))
                    .tooltip(crate::keys::tip_left_of(&tooltip, light, at.clone())).children(cap_el);
                // Add beside in one press: a plus at the row's top left while the pointer is on a row that is not the one on show
                // (what Shift-click and the middle button do, without having to know them).
                if add_beside && !active {
                    let kind = id.to_owned();
                    let group = SharedString::from(format!("rail-row-{id}"));
                    let plus = div().id(SharedString::from(format!("rail-add-{id}"))).absolute().top(crate::scale::tpx(4.)).left(crate::scale::tpx(4.))
                        .size(crate::scale::tpx(16.)).flex().items_center().justify_center().border_1().border_color(c("line")).bg(c("panel"))
                        .invisible().group_hover(group.clone(), |s| s.visible()).hover(|s| s.border_color(c("accent")))
                        .child(ic(light, "plus", 11., "text"))
                        .tooltip(crate::keys::tip(&crate::i18n::t("gpui.rail.add.beside"), "", light))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| { if !this.page_press(&kind, true, cx) { crate::screens::tile_menu::rail_add(this, &kind, cx); } cx.stop_propagation(); }));
                    ctl.push(CtlEntry { id: format!("rail-add:{}", row.label), label: row.label.into(), ctl: Ctl::None });
                    // (its probe is a box of its own: `with_rect` would put the plus back in the row's flow)
                    button = button.group(group).when(art::rects_on(), |b| b.child(div().absolute().top(crate::scale::tpx(4.)).left(crate::scale::tpx(4.)).size(crate::scale::tpx(16.)).child(art::probe_rect(format!("rail-add:{id}"))))).child(plus);
                }
                let action = match id {
                    "terminal" => Ctl::ToggleTerminal, "commands" => Ctl::OpenPalette, "simulation" => Ctl::KicadAct("simulation".into()),
                    "diff" => Ctl::Node("diff".into(), "".into()), _ => Ctl::Rail(id.into()),
                };
                ctl.push(CtlEntry { id: format!("rail:{}", row.label), label: row.label.into(), ctl: action });
                let id = id.to_owned();
                button = button.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| match id.as_str() {
                    kind if this.page_press(kind, add_beside && event.modifiers().shift, cx) => {}
                    kind if add_beside && event.modifiers().shift => crate::screens::tile_menu::rail_add(this, kind, cx),
                    "terminal" => this.term_toggle(window, cx), "commands" => this.palette_open(cx),
                    "simulation" => this.open_simulation(cx), "diff" => this.rail_press("diff", "", cx),
                    kind => this.rail_press("view-kind", kind, cx),
                }));
            }
            rail.push(button.into_any_element());
        }
        if collect_inv {
            inv_page.extend(inv_tool);
            emit_rail_inventory_if_changed(self.started, &self.data, can_embed, &self.local, inv_page);
        }
        let selected = selected_row.map(|(id, _)| id);
        let reveal = if !kscreen && self.screens.rail_last_lit.as_deref() != selected {
            self.screens.rail_last_lit = selected.map(str::to_owned);
            selected_row.map(|(_, top)| top)
        } else { None };
        if emit_rail {
            m_page_lit.extend(m_tool_lit);
            m_page_entries.extend(m_tool_entries);
            m_page_disabled.extend(m_tool_disabled);
            if let Some(snap) = rail_metric_change(&mut self.screens.rail_metric, &m_page_lit, &m_page_entries, &m_page_disabled) {
                crate::script::metric(self.started, "rail", serde_json::json!({ "rail": snap }));
            }
        }
        if track_ctl {
            // the open asks' buttons are controls too (the harness answers them by index: ask:<i>:<j>)
            for (i, a) in crate::screens::asks::parse(&thread["asks"]).into_iter().filter(|a| !a.has_proposal).enumerate() {
                for (j, b) in a.buttons.iter().enumerate() { ctl.push(CtlEntry { id: format!("ask:{i}:{j}"), label: b.label.clone(), ctl: Ctl::Node("answer".into(), b.value.clone()) }); }
                if let Some(s) = &a.skip { ctl.push(CtlEntry { id: format!("ask:{i}:skip"), label: s.label.clone(), ctl: Ctl::Node("answer".into(), s.value.clone()) }); }
                // a "Backplane needs" card's typed box and its Continue (the harness clicks the box and types, as a person does)
                if a.needs && !a.pre.is_empty() { ctl.push(CtlEntry { id: format!("ask:{i}:box"), label: a.placeholder.clone(), ctl: Ctl::None }); ctl.push(CtlEntry { id: format!("ask:{i}:go"), label: a.go.clone(), ctl: Ctl::None }); }
            }
            // the review bar's button (#1305): Allow edits, or Read-only again
            ctl.extend(crate::screens::review::control(&thread["review"]));
            // the header's tools (Buy it is tool:fab-buy) and the Order card's Buy now are controls too
            for t in crate::screens::tools::tools(thread) { ctl.push(CtlEntry { id: format!("tool:{}", t.action), label: t.label.clone(), ctl: Ctl::Node(t.action.clone(), t.value.clone()) }); }
            /* i18n-ok: registered controls the e2e drivers press */ if let Some(o) = crate::screens::order::parse(&thread["order"]).filter(crate::screens::order::payable) { ctl.push(CtlEntry { id: "ui:Buy now".into(), label: if o.label.is_empty() { "Buy now".into() } else { o.label }, ctl: Ctl::None }); }
            /* i18n-ok: registered controls the e2e drivers press */ if crate::screens::order::parse(&thread["order"]).is_some_and(|o| o.requote) { ctl.push(CtlEntry { id: "ui:Re-quote".into(), label: "Re-quote".into(), ctl: Ctl::None }); }
            // the Mechanical page's parts are controls too (the harness presses them by index)
            /* i18n-ok: registered controls the e2e drivers press */ for (i, p) in crate::screens::viewer::mech_parts(&thread["viewer"]).into_iter().enumerate() { ctl.push(CtlEntry { id: format!("mech-part-{i}"), label: p.label, ctl: Ctl::Node("mech-part".into(), p.value) }); }
            // the viewer bar's Open in KiCad, and the Subagents panel's row buttons (Release, Cancel, Stop: `<act>-<value>`, as the rows name them)
            /* i18n-ok: registered controls the e2e drivers press */ if crate::screens::viewer::is_open(thread) && crate::screens::viewer::has_design(&thread["viewer"]) { let alt = crate::screens::viewer::is_altium(&thread["viewer"]); ctl.push(CtlEntry { id: if alt { "ui:Open in Altium" } else { "ui:Open in KiCad" }.into(), label: if alt { "Open in Altium" } else { "Open in KiCad" }.into(), ctl: Ctl::Node("kicad-open".into(), crate::screens::viewer::shown_key(&thread["viewer"])) });
                /* i18n-ok: registered controls the e2e drivers press */ if crate::viewers::kicad_pane::local(self.screens.attacher.target.as_ref().map(|t| t.addr.as_str()), thread) { ctl.push(CtlEntry { id: "ui:Edit".into(), label: "Edit".into(), ctl: Ctl::KicadEdit(true) }); if thread["viewer"]["gerbers"] == true && thread["viewer"]["gerberFiles"].as_array().is_some_and(|a| !a.is_empty()) && crate::viewers::kicad_pane::GERBVIEW.load(std::sync::atomic::Ordering::Relaxed) { ctl.push(CtlEntry { id: "ui:Open in GerbView".into(), label: "Open in GerbView".into(), ctl: Ctl::KicadAct("gerbview".into()) }); } if self.screens.kicad.is_some() { /* i18n-ok: ctl ids the drivers press */ for (k, l) in crate::viewers::kicad_pane::TABS { ctl.push(CtlEntry { id: format!("kicad-tab:{k}"), label: (*l).into(), ctl: Ctl::KicadAct((*k).into()) }); } if self.screens.kicad.as_ref().is_some_and(|p| p.read(cx).failed()) { ctl.push(CtlEntry { id: "kicad:retry".into(), label: "Try again".into(), ctl: Ctl::KicadAct("retry".into()) }); } if self.screens.kicad.as_ref().is_some_and(|p| crate::viewers::kicad_pane::open_again(&p.read(cx).seen_info())) { ctl.push(CtlEntry { id: "kicad:open-again".into(), label: "Open the editor again".into(), ctl: Ctl::KicadAct("retry".into()) }); } for (a, l) in [("full", "Full size"), ("screen", "Full screen"), ("popout", "Pop out"), ("popin", "Pop back in")] { ctl.push(CtlEntry { id: format!("kicad:{a}"), label: l.into(), ctl: Ctl::KicadAct(a.into()) }); } } ctl.push(CtlEntry { id: "ui:View".into(), label: "View".into(), ctl: Ctl::KicadEdit(false) }); } }
            if self.screens.solidcraft.is_some() {
                /* i18n-ok: ctl ids for e2e drivers */ for (id, label, act) in [("solidcraft:install", "Install SolidCraft", "install"), ("solidcraft:retry", "Try again", "retry"), ("solidcraft:full", "Full screen", "full"), ("solidcraft:detach", "Pop out", "detach"), ("solidcraft:bring_back", "Bring back", "bring_back"), ("solidcraft:close", "Close", "close")] {
                    ctl.push(CtlEntry { id: id.into(), label: label.into(), ctl: Ctl::SolidCraftAct(act.into()) });
                }
            }
            // the management panels' tabs, dock buttons and the open panel's rows (screens/mgmt.rs)
            for (id, label, a) in crate::screens::mgmt::controls(thread, &self.screens.mgmt) { ctl.push(CtlEntry { id, label, ctl: Ctl::Mgmt(a) }); }
            // the Diff page's Commit, PR and Revert (and the Revert question's two buttons), by the ids the page draws
            for (id, label, a, v) in crate::screens::viewer::diff_controls(&thread["diff"]) { ctl.push(CtlEntry { id: id.into(), label: label.into(), ctl: Ctl::Node(a.into(), v.into()) }); }
            // a Subagents row opens its own view (sub:<key>); with one open, its Back and its Stop
            for r in thread["subs"]["rows"].as_array().into_iter().flatten().filter(|r| r["detail"].is_object() && !string(r, "key").is_empty()) { ctl.push(CtlEntry { id: format!("subs:{}", string(r, "key")), label: string(r, "title"), ctl: Ctl::Sub(string(r, "key")) }); }
            /* i18n-ok: ctl labels and ui: ids the drivers press */ if crate::screens::subview::wanted(&self.screens.panels, thread).is_some() { ctl.push(CtlEntry { id: "ui:Back".into(), label: "Back to the thread".into(), ctl: Ctl::Sub(String::new()) });
                /* i18n-ok: ctl labels and ui: ids the drivers press */ let v = &thread["subView"]; if !string(v, "act").is_empty() { ctl.push(CtlEntry { id: "ui:Stop subagent".into(), label: string(v, "label"), ctl: Ctl::Node(string(v, "act"), string(v, "value")) }); } }
            for r in thread["subs"]["rows"].as_array().into_iter().flatten().filter(|r| !string(r, "act").is_empty()) { ctl.push(CtlEntry { id: format!("{}-{}", string(r, "act"), string(r, "value")), label: string(r, "label"), ctl: Ctl::Node(string(r, "act"), string(r, "value")) }); }
            // controls with no handler yet are registered too, so the harness finds them dead instead of missing
            /* i18n-ok: registered controls the e2e drivers press */ for (id, label, c) in crate::screens::tools::controls(&self.data) { ctl.push(CtlEntry { id, label, ctl: c }); }
            // the bot form, a bot's tabs and its Webhooks page are controls too (screens::bots::controls)
            /* i18n-ok: registered controls the e2e drivers press */ for (id, label, c) in crate::screens::bots::controls(&self.data).into_iter().chain(crate::screens::swarm::controls(&self.data)) { ctl.push(CtlEntry { id, label, ctl: c }); }
            /* i18n-ok: registered controls the e2e drivers press */ if has_thread { ctl.push(CtlEntry { id: "ui:Thread menu".into(), label: "Thread actions".into(), ctl: Ctl::ThreadMenu }); }
            /* i18n-ok: registered controls the e2e drivers press */ if has_thread && chrome { ctl.push(CtlEntry { id: "ui:Model".into(), label: "Model".into(), ctl: Ctl::ModelChip }); }
            /* i18n-ok: registered controls the e2e drivers press */ if has_thread && self.data["thread"]["sandbox"].is_object() { ctl.push(CtlEntry { id: "sandbox:cell".into(), label: "Sandbox".into(), ctl: Ctl::Sandbox }); }
            /* i18n-ok: registered controls the e2e drivers press */ if has_thread && chrome && crate::screens::planmode::parse(&thread["planMode"]).is_some() { ctl.push(CtlEntry { id: "ui:Plan mode".into(), label: "Plan".into(), ctl: Ctl::None }); }
            /* i18n-ok: registered controls the e2e drivers press */ if crate::screens::settings::is_open(self) { for (id, label) in [("@keys", "Keyboard"), ("@hubs", "Hubs"), ("@accounts", "Accounts")] { ctl.push(CtlEntry { id: format!("set-nav:{id}"), label: label.into(), ctl: Ctl::SettingsPage(id.into()) }); } }
            /* i18n-ok: registered controls the e2e drivers press */ ctl.push(CtlEntry { id: "ui:Settings".into(), label: "Settings".into(), ctl: Ctl::Node("flag".into(), "settings".into()) });
            /* i18n-ok: registered controls the e2e drivers press */ if self.data["settings"].is_object() { for (page, title) in &self.screens.settings_ui.nav { ctl.push(CtlEntry { id: format!("set-nav:{page}"), label: title.clone(), ctl: Ctl::SettingsPage(page.clone()) }); } }
            // the search's results while the page area lists them: `set-hit:<page>:<n>`, the page's `n`th
            /* i18n-ok: registered controls the e2e drivers press */ if crate::screens::settings::is_open(self) && crate::screens::settings::results_shown(&self.screens.settings_ui) { let mut at: std::collections::HashMap<String, usize> = Default::default(); for (page, _, f) in crate::screens::settings::results(self) { let n = at.entry(page.clone()).or_default(); ctl.push(CtlEntry { id: format!("set-hit:{page}:{n}"), label: f.label.clone(), ctl: Ctl::SettingsHit(page.clone(), *n) }); *n += 1; } }
            // the shown page's Advanced fold, while it has one: `set-adv:<page>`
            /* i18n-ok: registered controls the e2e drivers press */ if let Some(p) = crate::screens::settings::adv_shown(self) { ctl.push(CtlEntry { id: format!("set-adv:{p}"), label: "Advanced".into(), ctl: Ctl::SettingsAdv(p) }); }
            // Settings > CAD's Install KiCad buttons (Install KiCad, Install, Cancel, Try again): `set:<action>`
            /* i18n-ok: registered controls the e2e drivers press */ for b in crate::screens::settings::parse(&self.data["settings"]).into_iter().flat_map(|r| r.buttons).filter(|b| b.action.starts_with("kicad-install") || b.action == "device-share-revoke") { ctl.push(CtlEntry { id: format!("set:{}", b.action), label: b.label, ctl: Ctl::Node(b.action, b.value) }); }
            /* i18n-ok: registered controls the e2e drivers press */ if let Some(p) = self.data["projects"].as_array().and_then(|p| p.first()) { let id = string(p, "id"); let id = id.rsplit_once('|').map_or(id.as_str(), |(_, r)| r).to_string(); ctl.push(CtlEntry { id: "ui:New thread".into(), label: "New thread".into(), ctl: Ctl::Node("new-thread".into(), id) }); }
            /* i18n-ok: registered controls the e2e drivers press */ ctl.push(CtlEntry { id: "send".into(), label: "Send".into(), ctl: Ctl::Send });
            /* i18n-ok: registered controls the e2e drivers press */ if chrome { ctl.push(CtlEntry { id: "ui:Context".into(), label: "Context".into(), ctl: Ctl::ToggleContext }); }
            /* i18n-ok: registered controls the e2e drivers press */ ctl.push(CtlEntry { id: "ui:Jump or run a command".into(), label: "Jump or run a command".into(), ctl: Ctl::OpenPalette });
            /* i18n-ok: registered controls the e2e drivers press */ if has_thread && chrome && crate::screens::combo::accounts_enabled(thread) { ctl.push(CtlEntry { id: "ui:Account".into(), label: "Account".into(), ctl: Ctl::AccountMenu }); }
            /* i18n-ok: registered controls the e2e drivers press */ ctl.push(CtlEntry { id: "ui:Accounts".into(), label: "Accounts".into(), ctl: Ctl::AccountsPage });
            /* i18n-ok: registered controls the e2e drivers press */ ctl.push(CtlEntry { id: "ui:Dictate".into(), label: "Dictate".into(), ctl: Ctl::Dictate });
            crate::screens::improvements::controls(self, &mut ctl);
            /* i18n-ok: registered controls the e2e drivers press */ if crate::screens::focus::is_enabled(&self.data) { ctl.push(CtlEntry { id: "ui:Focus".into(), label: "Focus".into(), ctl: Ctl::FocusAct("toggle".into()) }); ctl.push(CtlEntry { id: "ui:Focus EOD".into(), label: "Focus EOD".into(), ctl: Ctl::FocusAct("eod".into()) }); ctl.push(CtlEntry { id: "ui:Focus Radar".into(), label: "Focus Radar".into(), ctl: Ctl::FocusAct("radar".into()) }); }
            /* i18n-ok: registered controls the e2e drivers press */ for (id, label, c) in crate::screens::projects::controls(&self.data) { ctl.push(CtlEntry { id, label, ctl: c }); }
            /* i18n-ok: registered controls the e2e drivers press */ ctl.push(CtlEntry { id: "ui:Search".into(), label: "Search".into(), ctl: Ctl::FocusSearch });
            /* i18n-ok: registered controls the e2e drivers press */ ctl.push(CtlEntry { id: "ui:Fold sidebar".into(), label: "Fold sidebar".into(), ctl: Ctl::ToggleSidebar });
            /* i18n-ok: registered controls the e2e drivers press */ ctl.push(CtlEntry { id: "ui:Attach".into(), label: "Attach".into(), ctl: Ctl::PickFiles });
            /* i18n-ok: registered controls the e2e drivers press */ if !side_shown { ctl.push(CtlEntry { id: "ui:Unfold sidebar".into(), label: "Unfold sidebar".into(), ctl: Ctl::ToggleSidebar }); }
        }
        let connected = self.status == "Connected";
        if !self.screens.img_poll && self.screens.images.loading() { self.screens.img_poll = true; crate::screens::timeline::poll(window, cx); }

        // a key typed in Backplane (any window of the app, before its bindings and actions: Enter, Backspace, Ctrl+V in the composer are
        // actions, which an element's key listener never sees): a hand-in to KiCad still waiting for its frame is dropped, the person is
        // typing here (kicad_pane::key_turns_to_backplane). KiCad's own keys never come here. Registered once, for the app's life.
        static KEY_WATCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !KEY_WATCH.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let weak = cx.entity().downgrade();
            cx.intercept_keystrokes(move |ev, _, cx| {
                let key = ev.keystroke.unparse();
                if let Ok(mut l) = crate::viewers::kicad_pane::LAST_KEY.lock() { *l = Some((key.clone(), std::time::Instant::now())); }
                let _ = weak.update(cx, |this, cx| if let Some(p) = this.screens.kicad.clone() { p.update(cx, |p, _| p.typed_in_backplane(&key)); });
            }).detach();
        }
        // a key typed in Backplane (and, below, a press on the window's root): noted, so a KiCad install's reopen hands KiCad the keyboard
        // only if the person did nothing since their Install press (kicad_update::turned_since). Not seen: presses on surfaces that occlude
        // (Settings, the palette, menus, the lightbox) and in a popped-out KiCad window; keys are seen everywhere. Registered once
        static ACT_WATCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !ACT_WATCH.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let weak = cx.entity().downgrade();
            cx.intercept_keystrokes(move |_, _, cx| { let _ = weak.update(cx, |this, _| crate::screens::kicad_update::person_acted(this)); }).detach();
        }
        // a shortcut waiting for its keys in Settings › Keyboard takes the next key typed, before any binding acts on it (Esc too: it ends the
        // wait and shuts nothing): screens/settings.rs `recorded`. Registered once
        static REC_WATCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !REC_WATCH.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let weak = cx.entity().downgrade();
            cx.intercept_keystrokes(move |ev, _, cx| { if weak.update(cx, |this, cx| crate::screens::settings::recorded(this, &ev.keystroke, cx)).unwrap_or(false) { cx.stop_propagation(); } }).detach();
        }
        let mut editor_notice = self.screens.files.editor_notice.as_ref().map(|(ok, message)| {
            div().min_w_0().max_w(px(440.))
                .border_1().border_color(c("line")).bg(c("raise")).px_3().py_2()
                .text_size(crate::scale::tpx(13.)).text_color(c(if *ok { "text" } else { "bad" }))
                .child(message.clone())
                .when(!*ok, |el| el.child(div().id("editor-choose").cursor_pointer()
                    .text_color(c("accent")).child(trs("Choose editor"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.screens.files.editor_notice = None;
                        if !this.screens.settings_ui.open_local && !this.data["settings"].is_object() {
                            this.open_settings(cx);
                        }
                        crate::screens::settings::open_nav(this, "general", cx);
                    }))))
        });
        // Settings and a full-screen viewer cover the thread column. In normal
        // layouts the result has its own row above the entire composer dock.
        let floating_editor_notice = if pane_full || crate::screens::settings::is_open(self) {
            editor_notice.take().map(|notice| notice.absolute().bottom(px(96.)).right(px(80.)))
        } else { None };
        let el = crate::keys::attach(div().size_full().flex().flex_col().bg(c("bg")).capture_any_mouse_down(cx.listener(|this, e: &MouseDownEvent, window, cx| { crate::keys::tip_pressed(e.position); crate::screens::kicad_update::person_acted(this); crate::screens::desk::note_interaction(&this.tx); this.screens.studio.reclaim(window); this.solidcraft_reclaim_to(window, cx); })).capture_key_down(cx.listener(|this, _, _, _| { crate::screens::desk::note_interaction(&this.tx); })).on_scroll_wheel(cx.listener(|this, _, _, _| { crate::screens::desk::note_interaction(&this.tx); }))
            // a mouse's Back and Forward buttons, wherever no web page took them (viewers/browser.rs): screens/navhist.rs
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Back), cx.listener(|this, e: &MouseDownEvent, _, cx| if let MouseButton::Navigate(d) = e.button { this.nav_button(d, cx) }))
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Forward), cx.listener(|this, e: &MouseDownEvent, _, cx| if let MouseButton::Navigate(d) = e.button { this.nav_button(d, cx) })),self.picker_keys(),self.screens.ctx.is_some(),cx)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.attach_event(&crate::screens::composer::ComposerEvent::Files(paths.paths().to_vec()), cx))).text_color(c("text")).text_size(crate::scale::tpx(13.)).font_family(self.local.face()).line_height(crate::scale::tpx(20.))
            .relative().child(div().absolute().size_0().track_focus(&self.screens.root_focus))
            // a plain left press that no text surface took (an empty pane area, a row, a button) clears the window's text selection, as a click on a
            // page's empty area does in a browser. Painted first, so its bubble runs after every other press handler: none where one stopped the press
            // (a scrollbar, a field's box), none while a menu is open (its Copy and Quote read the selection), none with Shift (it extends)
            .child({
                let view = cx.entity().downgrade();
                gpui::canvas(|_, _, _| {}, move |_, _, window, _| {
                    let seen = std::rc::Rc::new(std::cell::Cell::new(None::<u64>));
                    let view = view.clone();
                    window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
                        if e.button != MouseButton::Left || e.modifiers.shift { return }
                        let Some(v) = view.upgrade() else { return };
                        match phase {
                            DispatchPhase::Capture => { let b = v.read(cx); seen.set(b.screens.ctx.is_none().then(|| b.screens.reg.borrow().click_seq)); }
                            DispatchPhase::Bubble => if let Some(seq) = seen.take() { if v.read(cx).screens.reg.borrow().click_seq == seq { v.update(cx, |this, cx| { this.selection_escape(cx); }); } },
                        }
                    });
                }).absolute().size(px(0.))
            }).on_action(cx.listener(|this, _: &crate::OpenPaletteKey, _, cx| if !this.palette_close(cx) { this.palette_open(cx) })).on_action(cx.listener(|this, _: &crate::screens::composer::FieldMenu, _, cx| this.field_menu(cx))).on_action(cx.listener(|this, _: &crate::screens::improvements::Toggle, _, cx| crate::screens::improvements::toggle(this, cx))).on_action(cx.listener(|this, _: &crate::ToggleSidebarKey, _, cx| this.side_flip(cx))).on_action(cx.listener(|this, _: &crate::FocusSearchKey, _, cx| if !this.palette_close(cx) { this.palette_open_find(cx) })).on_action(cx.listener(|this, _: &crate::FindInThreadKey, _, cx| this.find_open(cx))).on_action(cx.listener(Self::send)).on_action(cx.listener(Self::close_popup)).on_action(cx.listener(Self::copy_selection)).on_action(cx.listener(Self::select_all_keyed))
            // the dev build strip, only while a build is being made or waits to relaunch
            .children(self.screens.devbar.clone().map(|b| crate::screens::devbar::strip(cx, &b, light, self.screens.devbar_confirm.is_some())))
            .children({ let s = std::mem::take(&mut self.screens.hubbar); let e = crate::screens::hubbar::strip(cx, &s, light); self.screens.hubbar = s; e })
            // a window on another computer's hub: a thin accent line along the top the whole time, and "on desktop" beside the name
            .when(self.screens.elsewhere.is_some(), |d| d.child(div().id("elsewhere-strip").h(px(2.)).flex_shrink_0().bg(c("accent"))))
            // top bar
            .child(div().h(crate::scale::tpx(36.)).flex_shrink_0().relative().child(art::probe("topbar")).children(crate::perf::mark("topbar")).flex().items_center().justify_between().px_3().border_b_1().border_color(c("rule")).bg(c("bg"))
                .when(kscreen || sc_full, |d| d.h(px(0.)).border_b_0().overflow_hidden())
                .child(div().relative().min_w_0().flex().items_center().gap_2().child(crate::screens::head::measure(cx, self.screens.head.left.clone()))
                    .child(div().relative().size(px(18.)).child(art::logo(light, 18., "logo"))
                        .child(div().absolute().right(px(-2.)).bottom(px(-1.)).size(px(6.)).bg(if waiting { c("accent") } else if connected { c("ok") } else { c("bad") })))
                    .when(win_w >= 930., |d| d.child(div().font_weight(FontWeight::BOLD).child("Backplane")))
                    /* i18n-ok: UI automation identifier */ .when(self.screens.streamer.why.is_none(), |d| d.child(with_rect(div().id("streamer-off"), || "ui:Streamer mode".to_string())
                        .flex().items_center().justify_center().size(px(22.)).cursor_pointer().hover(|h| h.bg(c("raise")))
                        .tooltip(crate::keys::tip("Streamer mode: hide emails, paths and machine names", &crate::keys::hint(&self.local, "streamer"), light))
                        .on_click(cx.listener(|this, _, _, cx| this.streamer_toggle(cx))).child(ic(light, "radio", 13., "dim"))))
                    // streamer mode is on: said while it lasts, with why when auto-detect turned it on; a click turns it off
                    /* i18n-ok: ui: ids (tips go through keys::tip, words through trs) */ .children(self.screens.streamer.why.clone().map(|why| with_rect(icon_label().id("streamer-on"), || "ui:Streamer mode".to_string()).flex().items_center().gap(px(5.)).px_2().py(px(2.)).bg(gpui::Hsla::from(c("warn")).opacity(0.10)).border_1().border_color(c("warn")).text_size(crate::scale::tpx(11.)).text_color(c("warn")).cursor_pointer()
                        .tooltip(crate::keys::tip("Streamer mode: emails, paths, machine names and codes are hidden. Click to turn it off.", &crate::keys::hint(&self.local, "streamer"), light))
                        .on_click(cx.listener(|this, _, _, cx| this.streamer_toggle(cx)))
                        .child(ic(light, "radio", 11., "warn")).child(if why.is_empty() { trs("Streamer mode") } else { format!("{} · {}", trs("Streamer mode"), trs(&why)) })))
                    .children(self.screens.elsewhere.clone().map(|(short, full)| icon_label().id("elsewhere").flex().items_center().gap(px(3.)).px_1().border_1().border_color(c("accent")).text_size(crate::scale::tpx(11.)).text_color(c("accent"))
                        .tooltip(crate::keys::tip_raw(&tf("gpui.b.window.on.machine", &[("machine", full.into())]), "", light)).child(ic(light, "link", 11., "accent")).child(tf("gpui.b.on.machine", &[("machine", short.into())]))))
                    .when_some(crumb, |d, crumb| {
                        let d = d.child(div().text_color(c("faint")).child("/"));
                        if let Some(pid) = crumb_target {
                            let tip = trs("Open project");
                            let is_form = swarm_form;
                            d.child(with_rect(icon_label().id("crumb-project"), || "ui:Project breadcrumb".to_string()) /* i18n-ok: ui: id */
                                .px_1().py(px(2.)).text_color(c("dim")).whitespace_nowrap().cursor_pointer()
                                .hover(|s| s.bg(c("raise")).text_color(c("text")))
                                .tooltip(crate::keys::tip(&tip, "", light))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if is_form { this.go("form-close", "@snew".into(), cx); }
                                    this.open_project(pid.clone(), cx);
                                }))
                                .child(crumb))
                        } else {
                            d.child(icon_label().text_color(c("dim")).child(crumb))
                        }
                    })
                    .when(swarm_form, |d| d.child(div().text_color(c("faint")).child("/")).child(div().id("form-title").font_weight(FontWeight::BOLD).whitespace_nowrap().child(trs("New swarm"))))
                    // another machine's thread: "Project · on desktop" (this machine's looks as always)
                    .when(head_thread, |d| d.children(crate::screens::badge::place(light, &thread["mark"], "", "crumb").map(|p| div().flex().items_center().gap_2().child(div().text_color(c("faint")).child("·")).child(p))))
                    // a buy thread's title is marked an Order with the cart, as 0.14's was (the hub sends its Order card only for a buy thread)
                    .when(head_thread && thread["order"].is_object(), |d| d.child(div().text_color(c("faint")).child("/")).child(div().id("order-mark").flex().items_center().gap(px(3.)).text_size(crate::scale::tpx(11.)).text_color(c("accent"))
                        .tooltip(crate::keys::tip("This thread orders the project's parts", "", light)).child(ic(light, "shopping-cart", 12., "accent")).child(trs("Order"))))
                    // a thread in review mode says so by its name too (#1305); the bar over the message box says why and switches it
                    .when(head_thread && thread["review"]["on"] == true, |d| d.child(div().text_color(c("faint")).child("/")).child(div().id("review-mark").flex().items_center().gap(px(3.)).text_size(crate::scale::tpx(11.)).text_color(c("warn"))
                        .tooltip(crate::keys::tip("Review mode: the design files are read-only for this thread", "", light)).child(ic(light, "search", 12., "warn")).child(trs("Read-only"))))
                    .children(head_thread.then(|| crate::screens::planmode::top_mark(light, thread)).flatten())
                    .when(head_thread, |d| d.child(div().text_color(c("faint")).child("/")).child(div().id("thread-title").relative().min_w_0().flex().font_weight(FontWeight::BOLD).child(crate::screens::head::measure(cx, self.screens.head.title.clone())).child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(string(thread, "title")))
                        // the name is not a button (Rename is in its menu): a right click on it, or the ▾ beside it, opens the thread's menu;
                        // a double click renames it, as F2 and the menu's Rename do (the hub opens the title box in the thread's row)
                        .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, _, cx| { let items = this.title_menu(); if !items.is_empty() { this.ctx_open(e.position, items, cx); } }))
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| { if e.click_count == 2 { this.rename_open_thread(cx); } })))
                        /* i18n-ok: ui: ids (tips go through keys::tip, words through trs) */ .child(with_rect(div().id("thread-menu"), || "ui:Thread menu".to_string()).px_1().h_full().flex().items_center().cursor_pointer().hover(|s| s.bg(c("raise")))
                            // the menu drops from under the ▾
                            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| { cx.stop_propagation(); let items = this.title_menu(); if !items.is_empty() { this.ctx_open(point(e.position.x - px(8.), e.position.y + px(14.)), items, cx); } }))
                            .child(ic(light, "chevron-down", 14., "dim")))))
                .children(top_mid)
                // the window's own controls: Jump gives up room first (down to 120 px) on a narrow window, so Settings is never cut off
                .child(div().relative().min_w_0().flex().items_center().gap_3().child(crate::screens::head::measure(cx, self.screens.head.right.clone()))
                    // the crew: Bub and the switcher (screens/crewbar.rs), first in the group so the command bar gives up room before it does
                    .children(top_crew)
                    /* i18n-ok: ui: ids (tips go through keys::tip, words through trs) */ .child(with_rect(div().id("palette-bar").cursor_pointer().on_click(cx.listener(|this, _, _, cx| this.palette_open(cx))).tooltip(crate::keys::tip("Jump or run a command", &crate::keys::hint(&self.local, "palette"), light)), || "ui:Jump or run a command".to_string()).w(crate::scale::tpx(if compact { 160. } else { 320. })).min_w(px(if compact { 32. } else { 120. })).flex_shrink().overflow_hidden().px_2().flex().items_center().gap_2().border_1().border_color(c("line")).text_size(crate::scale::tpx(12.)).text_color(c("faint")).child(div().flex_none().child(ic(light, "chevron-right", 13., "faint"))).child(icon_label().child(trs("Jump or run a command")))
                        // held Ctrl: its key at the end of the bar (0.14's "Ctrl K"), in room the bar always has
                        .when(self.screens.held == crate::keys::Held::Threads, |d| d.child(div().flex_1()).child(div().flex().gap(px(2.)).children(crate::keys::caps(&crate::keys::hint(&self.local, "palette")).iter().map(|k| crate::screens::hints::cap(light, k, false))))))
                    .children(crate::screens::focus::top_button(self, cx, light))
                    .child(with_rect(div().id("improvements-btn"), || "ui:Improvements".to_string()).cursor_pointer().on_click(cx.listener(|this, _, _, cx| crate::screens::improvements::toggle(this, cx))).px_2().flex().items_center().gap_2().border_1().border_color(c("line")).text_size(crate::scale::tpx(12.)).text_color(c("dim")).flex_none().child(ic(light, "message-square", 15., "dim"))
                        // a window with no room for the word: the icon, its word in the tip
                        .map(|d| if compact { d.py(px(3.)).tooltip(crate::keys::tip("Improvements", "", light)) } else { d.child(trs("Improvements")) }))
                    .child(with_rect(div().id("gear"), || "ui:Settings".to_string()).cursor_pointer().on_click(cx.listener(|this, _, _, cx| { this.open_settings(cx); })).child(ic(light, "settings", 15., "dim")))))
            .children(if kscreen || sc_full { None } else { crate::screens::strip::view(light, &self.data) })
            .children(shell_top)
            .child(div().flex_1().min_h_0().flex().when(shell, |d| d.relative().overflow_hidden().bg(crate::screens::shell::gutter(light)))
                .children(docks.low).children(shell_page).children(docks.mid)
                // sidebar
                // folded: the 44 px strip, its unfold chevron where the fold chevron is (screens/siderow.rs)
                .when(!side_shown && !kscreen && !sc_full, |d| d.child(div().id("side-strip").w(px(44.)).h_full().flex_shrink_0().overflow_hidden().bg(c("bg")).border_r_1().border_color(c("rule")).flex().flex_col().children(self.side_strip(cx, light))))
                .child(div().w(px(if side_shown { self.local.sidebar_px as f32 } else { 0. })).overflow_hidden().h_full().flex_shrink_0().relative().when(shell, |d| d.absolute().h(px(0.))).when_some(shell_side, |d, r| sh::put(d, r)).child(art::probe("sidebar")).children(crate::perf::mark("sidebar")).bg(c(if shell { theme::ground() } else { "bg" })).when(side_shown, |d| d.border_r_1()).border_color(c("rule")).flex().flex_col()
                    // two rows over the list: fold, which machines it shows (and the hub, screens/machines.rs) and New; then the search box
                    .child({
                        /* i18n-ok: a ui: id the drivers press */ let fold = with_rect(div().id("fold-sidebar"), || "ui:Fold sidebar".to_string()).flex_none().cursor_pointer().tooltip(crate::keys::tip("Fold the sidebar", &crate::keys::hint(&self.local, "sidebar"), light)).child(ic(light, "chevron-left", 16., "dim")).on_click(cx.listener(|this, _, _, cx| this.side_flip(cx)));
                        let machines = crate::screens::machines::switcher(self, cx, light, &mut ctl);
                        div().flex().items_center().gap(px(4.)).pl(px(8.)).pr(px(10.)).h(crate::scale::tpx(crate::screens::siderow::HOST_ROW)).when(!shell, |d| d.child(fold)).child(machines).child(self.create_button(cx, light, false))
                    })
                    .child(div().flex().items_center().px(px(10.)).pb(px(8.)).child(crate::screens::projects::search_box(cx, light, &self.screens.projects, &self.data, &mut ctl)))
                    .child(div().flex_1().min_h_0().child(sidebar_el))
                    // this app beside its hub: a newer build waiting (Restart to update), or the two versions apart (selfupdate.rs)
                    .children(crate::selfupdate::notice(cx, light))
                    .when(!shell, |d| d.child(div().px_3().py_1().border_t_1().border_color(c("line")).text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(if waiting { crate::i18n::t("gpui.startup.hub") } else { trs(&self.status) })))
                    // held Ctrl: the short legend over the sidebar's foot (0.14's keys-legend)
                    .when(self.screens.held == crate::keys::Held::Threads, |d| d.child(crate::screens::hints::legend(cx, light, &self.local))))
                // the open sidebar's right edge: drag to resize, double click for the default (screens/viewer.rs side_handle); no width of its own
                .when(side_shown && !kscreen && !sc_full, |d| d.child(crate::screens::viewer::side_handle(cx)))
                // main
                .child(div().flex_1().min_w(px(thread_least)).when(pane_full, |d| d.flex_none().w(px(0.)).overflow_hidden()).h_full().relative().child(art::probe("main")).children(crate::perf::mark("main")).flex().flex_col()
                    // the editor interface docks the thread wherever the person has it
                    .when(shell, |d| d.absolute().h(px(0.)).bg(c(theme::ground())))
                    .when_some(shell_thread, |d, r| sh::put(d, r))
                    .children(shows_bot_overlay(has_home).then(|| crate::screens::bots::bar(cx, light, &self.data["bot"])).flatten())
                    .children(head_row)
                    .children(chrome.then(|| crate::screens::mailpush::summary_bar(cx, light, thread, &self.selected)).flatten())
                    .children(chrome.then(|| crate::screens::panels::dock(cx, light, &self.screens.fields, &self.screens.panels, thread)).flatten())
                    .when(page_list, |d| d.child(list(self.screens.home_list.clone(), cx.processor(|this, ix, _, cx| this.page_item(ix, cx))).flex_1().min_h_0()))
                    .when(page_list, |d| d.child(canvas({ let reg = self.screens.reg.clone(); move |_, _, _| {
                        reg.borrow_mut().resolve_by(|id| id.strip_prefix("home-readme-").and_then(|s| s.parse::<usize>().ok()).map(|i| i + 1));
                    } }, |_, _, _, _| {}).absolute().size_0()))
                    .when(has_home && !page_list, |d| d.child(div().id("home").track_scroll(&self.screens.home_scroll).overflow_y_scroll().flex_1().min_h_0().child(timeline_center_shell().child(div().w_full().min_w_0().max_w(px(930.)).p_4().child(div().w_full().flex().flex_col().gap_3().children(home_els))))))
                    // a list: only the rows on screen are drawn, however much of the thread is held, and it keeps the reader's place as rows land above them
                    .when(loading && !has_home && !bot_room && !has_swarm && !has_thread, |d| {
                        let detail = if self.screens.hubbar.starting {
                            self.screens.hubbar.bar.as_ref().map(|b| trs(&b.text))
                        } else { None }.unwrap_or_else(|| crate::i18n::t("gpui.startup.workspace"));
                        d.child(div().id("workspace-loading").flex_1().flex().flex_col().items_center().justify_center().gap_3()
                            .child(art::logo(light, 36., "loading-logo"))
                            .child(div().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(18.)).child(startup_title))
                            .when(waiting, |d| d.child(div().text_color(c("dim")).child(detail))))
                    })
                    .when(!has_home && !bot_room && !has_swarm && (!loading || has_thread), |d| d.child(div().flex_1().min_h_0().relative().flex().flex_col().child(self.screens.parts.el(Backplane::timeline_part, StyleRefinement::default().flex_1().min_h_0(), cx))
                        // the viewer out in its own window: Focus viewer and Dock back over the thread's top right, taking no room from the top bar (screens/detach.rs)
                        .children(viewer_pill.map(|p| div().absolute().top(px(8.)).right(px(12.)).child(p)))))
                    // (in the composer's column: their left edge is the box's)
                    .when(!self.error.is_empty() && (!loading || self.error != crate::hub::disconnected_text()), |d| d.child(error_notice(cx, light, &self.error)))
                    .when(!self.note.is_empty(), |d| d.child(div().flex().justify_center().child(div().w_full().max_w(px(930.)).px_4().py_2().text_color(c("dim")).child(crate::i18n::trs(&self.note)))))
                    .children(editor_notice.map(|notice| div().flex_none().flex().justify_center().px_3().py_1().child(notice)))
                    .child(composer_dock(chrome && thread["asks"].as_array().is_some_and(|a| !a.is_empty())).child(art::probe("composer")).children(crate::perf::mark("composer")).border_color(c("rule")).child(composer_column()
                        .when(show_popup, |d| d.child(div().relative().border_1().border_color(c("line")).bg(c("panel")).child(popup).children(popup_bar)))
                        .children(crate::screens::provider_notice::view(cx, light, &self.data["noProvider"], self.data["tour"].is_object() || (self.project_page.is_none() && thread["mark"].is_object())))
                        .when(chrome, |d| d.children(crate::screens::review::view(cx, light, &thread["review"]))
                        .children(crate::screens::planmode::bar(cx, light, thread))
                        .children(crate::screens::order::view(cx, light, &thread["order"], &self.screens.mgmt.data("bom"), &self.screens.order_notes, self.screens.folded_orders.contains(&self.selected, &thread["order"])))
                        // Optional per-task spend budget prompt (screens/budget.rs; null when off)
                        .children(crate::screens::budget::view(cx, light, &thread["budget"]))
                        // Optional unattended usage-window stop prompt (screens/budget.rs; null when off)
                        .children(crate::screens::budget::view_for(cx, light, &thread["quota"], "quota"))
                        .children(crate::screens::asks::view(cx, &self.screens.reg.clone(), light, &self.screens.ask_inputs, &thread["asks"], &self.screens.hidden_asks, &self.screens.plan_expanded, self.screens.plan_revising.as_deref()))
                        .children(crate::screens::voice::pending_view(cx, light, &self.screens.voice, &self.selected.clone()))
                        .children(self.screens.voice.views.get(&self.selected).cloned().and_then(|v| crate::screens::voice::view(cx, light, &v, self.screens.voice.level, self.screens.voice.fix.clone().as_ref())))
                        .children(crate::screens::sidebox::btw(cx, light, &thread["btw"]))
                        .children(crate::screens::sidebox::secret(cx, light, &self.screens.fields, &thread["secretBox"]))
                        .children(reply_chip(cx, light, &thread["replying"])))
                        .when(chrome, |d| d.children(crate::screens::attach::chips(cx, light, &self.screens.attacher, &self.screens.images, thread)))
                        // the messages waiting for the agent (screens/queue.rs)
                        .when(chrome, |d| d.children(crate::screens::queue::strip(cx, light, thread, &self.screens.unsent.rows(thread["id"].as_str().unwrap_or("")))))
                        .children(signature)
                        .child(div().id("composer-box").relative().child(canvas({ let at = self.screens.box_at.clone(); move |b, _, _| at.set(b) }, |_, _, _, _| {}).absolute().size_full()).border_1().border_color(c(crate::screens::planmode::composer_border(box_thread, composer_focused))).bg(c("view")).px_3().py_2().min_h(px(60.)).cursor(CursorStyle::IBeam).on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| { this.screens.studio.reclaim(window); this.solidcraft_reclaim_to(window, cx); this.input.focus_handle(cx).focus(window); })).child(self.input.clone()))
                        // another machine's thread: where an agent sent from here runs
                        .children(if self.project_page.is_some() { None } else { crate::screens::badge::runs_text(&thread["mark"]).map(|r| div().id("runs-on").flex().items_center().gap(px(3.)).text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(ic(light, "link", 11., "dim")).child(r)) })
                        // a project's page: what the hub said when it would not do what the page asked (a New thread refused), one line by the box
                        .children((self.project_page.is_some() && !self.screens.projects.refused.is_empty()).then(|| div().id("page-error").flex().flex_wrap().items_center().gap_2()
                            .child(flex_label().text_size(crate::scale::tpx(11.)).text_color(c("bad")).child(crate::i18n::trs(&self.screens.projects.refused)))
                            .children(crate::screens::provider_notice::error_action(cx, light, &self.screens.projects.refused))))
                        // text a page's Send could not deliver while the box held new text: offered back, never merged (Restore puts it in the box, what was there is kept to restore)
                        .children(self.screens.projects.restore.clone().map(|t| { let preview: String = t.chars().take(60).collect();
                            /* i18n-ok: a ctl id the drivers press */ with_rect(div().id("restore-unsent"), || "ui:restore unsent".to_string()).flex().items_center().gap(px(6.)).text_size(crate::scale::tpx(11.)).text_color(c("dim")).cursor_pointer().hover(|s| s.text_color(c("text")))
                                .child(crate::i18n::tf("gpui.unsent.restore", &[("text", preview.into())]))
                                .on_click(cx.listener(move |this, _, _, cx| { let now = this.input.read(cx).content.to_string(); this.screens.projects.restore = if now.trim().is_empty() { None } else { Some(now) }; let t2 = t.clone(); this.input.update(cx, |i, cx| i.set(t2, cx)); cx.notify(); })) }))
                        // a project's page: where the thread this sends starts ("runs on desktop"), and the machine picker behind it (D6; the hub's `runsOn`, `newOn`)
                        .children(self.project_page.clone().and_then(|pid| crate::screens::projects::find(&self.data, &pid).map(|p| (pid, p.clone()))).filter(|(_, p)| !string(p, "runsOn").is_empty()).map(|(pid, p)| {
                            let items = crate::screens::ctxmenu::run_items(&pid, &p["newOn"]); let more = items.len() > 1;
                            for it in &items { ctl.push(CtlEntry { id: format!("run-on:{}", it.label), label: it.label.clone(), ctl: Ctl::Node(it.action.clone(), it.value.clone()) }); }
                            /* i18n-ok: a ctl id the drivers press */ div().flex().child(with_rect(div().id("runs-on-pick"), || "ui:runs on".to_string()).flex().items_center().gap(px(3.)).text_size(crate::scale::tpx(11.)).text_color(c("dim")).when(more, |d| d.cursor_pointer().hover(|s| s.text_color(c("text"))))
                                .child(ic(light, "link", 11., "dim")).child(trs(&string(&p, "runsOn"))).when(more, |d| d.child(ic(light, "chevron-down", 11., "dim")))
                                // (its own width, not the composer's: the menu opens at the words, under them or over them near the bottom edge)
                                .child(canvas({ let at = self.screens.runs_at.clone(); move |b, _, _| at.set(b) }, |_, _, _, _| {}).absolute().inset_0())
                                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, window, cx| { if items.len() > 1 { let b = this.screens.runs_at.get(); this.ctx_open_from(b, window.viewport_size().height, items.clone(), "run-on", cx); } })))
                        }))
                        .child(crate::screens::bar::row()
                            // the row as drawn: its width sizes the chip's words; the menu floats from where it is (another frame when it moved under an open menu)
                            .child(canvas({ let (me, cell, at, open) = (cx.entity().downgrade(), self.screens.acct.bar_w.clone(), self.screens.pick.row.clone(), self.screens.picker_open); move |b, _, cx| {
                                let moved = at.get() != b; at.set(b);
                                let w = f32::from(b.size.width); let resized = (cell.get() - w).abs() >= 1.;
                                if resized { cell.set(w); }
                                if resized || (moved && open) { if let Some(this) = me.upgrade() { cx.defer(move |cx| this.update(cx, |_, cx| cx.notify())) } }
                            } }, |_, _, _, _| {}).absolute().size_full())
                            // the chip's menu (screens/combo.rs): out of the row's flow, floating over the thread from the row; hidden while something covers the page
                            .children((chrome && !self.chip_menu_covered()).then(|| crate::screens::usage::view(cx, light, self, &self.screens.ctx_chip, &self.screens.box_at, (f32::from(window.viewport_size().width), f32::from(window.viewport_size().height)))).flatten())
                            .children((chrome && !self.chip_menu_covered()).then(|| crate::screens::combo::menu(cx, light, &thread, self, bar_w, (f32::from(window.viewport_size().width), f32::from(window.viewport_size().height)))).flatten())
                            // (on a page: the chip's room, so Attach, Dictate and Send stay at the row's right end)
                            .when(!chrome, |d| d.child(div().flex_1()))
                            .when(chrome, |d| d.child(crate::screens::bar::fit(with_rect(crate::screens::combo::chip(cx, light, thread, combo_avail, (&crate::keys::hint(&self.local, "models"), &crate::keys::hint(&self.local, "account")), &self.screens.pick.chip, self.screens.picker_open), || "ui:Model".to_string()))
                                // docked at the right the box is narrow: the model has a line of its own, the buttons the next one
                                .when_some(shell_tight, |d, w| d.flex_none().flex_basis(px(w - 32.)))
                                // held Ctrl: the menu's key over the chip's end (0.14's "Ctrl M"), so the chip keeps its width
                                .when(self.screens.held == crate::keys::Held::Threads, |d| d.relative().child(div().absolute().right(px(4.)).top_0().bottom_0().flex().items_center().gap(px(2.)).children(crate::keys::caps(&crate::keys::hint(&self.local, "models")).iter().map(|k| crate::screens::hints::cap(light, k, false)))))))
                            .children(chrome.then(|| crate::screens::planmode::chip(cx, light, thread, &crate::keys::hint(&self.local, "plan-mode"))).flatten())
                            // (the Draw button is gone for now: screens/pad.rs stays, to come back redone)
                            .when(chrome, |d| d.child(crate::screens::bar::fit(with_rect(chip(light, String::new()).id("ctx-chip"), || "ui:Context".to_string())).min_w(px(42.)).overflow_hidden().cursor_pointer().tooltip(crate::keys::tip("Tokens, cost and context: the thread's numbers", "", light)).on_click(cx.listener(|this, _, _, cx| { this.screens.ctx_open = !this.screens.ctx_open; cx.notify(); })).relative().flex().items_center().gap_2().when(self.screens.ctx_open, |d| d.border_color(c("accent"))).child(canvas({ let at = self.screens.ctx_chip.clone(); move |b, _, _| at.set(b) }, |_, _, _, _| {}).absolute().inset_0()).child(ic(light, "gauge", 14., if self.screens.ctx_open { "accent" } else { "dim" }))
                                .children(mem_on.then(|| crate::screens::combo::mem_bar(light, &memory)))
                                // the hub's words for the thread's tokens, cost and context (0.14's token button), else the context alone
                                .when(!tok_words.is_empty(), |d| d.child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(tok_words)))))
                            .child(crate::screens::bar::fit(with_rect(chip(light, String::new()).id("attach"), || "ui:Attach".to_string())).flex_shrink_0().cursor_pointer().on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))).child(ic(light, "paperclip", 16., "dim")))
                            .children(crate::screens::voice::always_pill(cx, light, &self.screens.voice))
                            .child(crate::screens::bar::fit(with_rect(chip(light, String::new()).id("dictate"), || "ui:Dictate".to_string())).flex_shrink_0().cursor_pointer()
                                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.voice_down(cx))).on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.voice_up(cx))).on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.voice_up(cx))).child(ic(light, "mic", 16., if dictating { "accent" } else { "dim" })))
                            .children(crate::screens::sidebox::show_stop(box_thread).then(|| {
                                crate::screens::bar::fit(with_rect(div().id("composer-stop"), || "tool:interrupt".to_string()))
                                    .flex_shrink_0().px_3().py_1().flex().items_center().gap_1()
                                    .border_1().border_color(c("bad")).bg(c("panel")).text_color(c("bad")).cursor_pointer()
                                    .hover(|s| s.bg(c("bad")).text_color(c("on-accent")))
                                    .tooltip(crate::keys::tip("Stop the running turn", &crate::keys::hint(&self.local, "stop"), light))
                                    .child(ic(light, "stop", 12., "bad"))
                                    .child(crate::i18n::trs("Stop"))
                                    .on_click(cx.listener(|this, _, _, cx| { let _ = this.tx.try_send(Command::Action("interrupt".into(), String::new())); cx.notify(); }))
                            }))
                            .when(shell_tight.is_some(), |d| d.child(div().flex_1()))
                            .child({ let (lbl, bg) = crate::screens::planmode::send_button(box_thread, crate::screens::voice::flashing(&self.screens.voice));
                                crate::screens::bar::fit(with_rect(div().id("send"), || "send".to_string())).flex_shrink_0().when(shell, |d| theme::heads(d.rounded(theme::round(3.)).font_weight(FontWeight::BOLD))).px_4().py_1().bg(c(bg)).text_color(c("on-accent")).cursor_pointer().child(crate::i18n::trs(&lbl)).on_click(cx.listener(|this, _, window, cx| this.send(&Send, window, cx))) }))))
                    .when(has_swarm && shows_bot_overlay(has_home), |d| d.child(self.screens.parts.el(Backplane::swarm_part, StyleRefinement::default().absolute().inset_0(), cx)))
                    .children(shows_bot_overlay(has_home).then(|| { let reg = self.screens.reg.clone(); crate::screens::bots::page(cx, light, &self.screens.fields, &self.data["bot"], self.screens.browser.as_ref().map(|(_, b)| b), &reg, &mut self.screens.parsed, &self.screens.images, &self.screens.attacher, &self.screens.delete_ask.clone()) }).flatten())
                    .children(crate::screens::tools::questions(cx, light, &self.screens.fields, &self.data, side_shown))
                    .children(crate::screens::projects::view(cx, light, &self.screens.projects, &self.data))
                    .children(crate::screens::bots::forms(cx, light, &self.screens.fields, &self.data))
                    .children(crate::screens::swarm::form(cx, light, &self.screens.fields, &self.data))
                    .children((!self.screens.detach.palette_here).then(|| crate::screens::palette::view(cx, light, &self.data, &self.screens.palette, &self.local, &self.selected)).flatten())
                    .children(crate::screens::images::lightbox(cx, self.screens.lightbox.as_ref(), &self.screens.media_copy, window.scale_factor()))
                )
                .children(crate::perf::mark("viewer"))
                .children((pane_up && !shell).then(|| self.screens.parts.el(Backplane::viewer_part, StyleRefinement::default().flex_1().min_h_0(), cx)).and_then(|page| crate::screens::viewer::pane(cx, light, thread, page)))
                .children(docks.top).children(docks.over)
                // right rail
                .child(div().w(px(72.)).h_full().flex_shrink_0().relative().when(shell, |d| d.absolute()).child(art::probe("rail")).children(crate::perf::mark("rail")).border_l_1().border_color(c("rule")).flex().flex_col().pt(px(4.)).pb_2().when(kscreen || sc_full, |d| d.w(px(0.)).border_l_0().py_0().overflow_hidden()).when(tools_only && !kscreen, |d| d.w(px(0.)).border_l_0().py_0())
                    .map(|d| if kscreen || sc_full { d } else if tools_only { d.child(div().absolute().top(crate::scale::tpx(5.)).right(px(8.)).flex().gap_1().children(rail_tools)) }
                        else { d.child(rail_sections(self.screens.rail_scroll.clone(), reveal, rail_pages, rail_tools, c("rail-rule"))) })))
            .children(shell_status)
            // the one-time telemetry notice (screens/tmnotice.rs)
            .children({ let (n, shown) = (self.screens.tm_notice.clone(), self.screens.tm_shown.clone()); crate::screens::tmnotice::strip(cx, n.as_ref(), &shown, light) })
            // the one-time notice that the hub no longer pushes on its own (#1171)
            .children({ let n = self.screens.gp_notice.clone(); crate::screens::tmnotice::gp_strip(cx, n.as_ref(), light) })
            // downloads from the hub (screens/dlbar.rs)
            .children({ let l = self.screens.downloads.list.clone(); crate::screens::dlbar::strip(cx, &l, light, &self.screens.media_copy) })
            .children(crate::perf::mark("over"))
            // Settings over the whole window: its dialog is sized from the window (settings::fit), so it must not sit in the thread column
            // (its words selectable: `with_sel`)
            .children({ let reg = self.screens.reg.clone(); crate::screens::settings::with_sel(&reg, "settings", || crate::screens::settings::view(cx, light, &self.screens.fields, &self.data["settings"], &self.screens.settings_focus, &self.screens.settings_ui, &self.local, &self.screens.acct, &self.screens.term, crate::screens::settings::fit(f32::from(window.viewport_size().width), f32::from(window.viewport_size().height)),&self.hubs,self.screens.offers.on_home.as_deref(),&self.data["fleet"])) })
            .children(crate::screens::thread_context::view(&self.screens.thread_context, cx, light, window.viewport_size()))
            .children(crate::screens::improvements::view(cx, light, &self.screens.imp))
            .children(crate::screens::focus::view(cx, light, &self.screens.focus))
            .children(crate::screens::improvements::indicator(cx, light, &self.screens.imp))
            .children(crate::screens::padview::view(cx, window, light, &self.local, &mut self.screens.pad, &mut ctl))
            .children({ let reg = self.screens.reg.clone(); crate::screens::settings::with_sel(&reg, "setup", || crate::screens::onboard::view(cx, light, &self.screens.fields, &self.data["tour"], &self.screens.acct, &self.screens.term, &self.screens.setup_focus, &self.screens.setup.scroll, f32::from(window.viewport_size().width), &self.error)) })
            .children({ let title = crate::screens::badge::from_machine(&self.data["thread"]["mark"], &string(&self.data["thread"], "title")); if shell && !self.screens.term.is_remote() { None } else { crate::screens::term::view(cx, window, light, &self.local, &title, &self.screens.term, if self.screens.side_shown { self.local.sidebar_px as f32 } else { crate::screens::viewer::STRIP_W }) } })
            // a 0.14 home coming across: over setup and everything else of the window
            // the keys sheet, over setup too (? and F1 work there)
            .children(crate::screens::keysheet::view(cx, light, self.screens.keysheet, &self.local))
            // the comment window over the KiCad pane (Ctrl+;)
            .children(crate::screens::kcomment::view(self, cx, light, window))
            .children(crate::screens::migrate::view(cx, light, &self.data["migrate"]))
            // the GitHub star suggestion, while the hub says it is out: a small card over the sidebar's foot, at a pause (screens/star.rs `due`, `place`)
            .children(self.star_up(cx).then(|| crate::screens::star::card(cx, self.screens.star.clone().as_ref(), light, crate::screens::star::place(side_shown, self.local.sidebar_px as f32))).flatten())
            .children(floating_editor_notice)
            .children(shell_menu)
            // the right-click menu of a sidebar row, over everything
            .children(self.screens.ctx.clone().filter(|m|m.probe != "preview" || !self.screens.detach.out()).map(|m| { for it in &m.items { ctl.push(CtlEntry { id: format!("ctx:{}", it.label), label: it.label.clone(), ctl: Ctl::Node(it.action.clone(), it.value.clone()) }); } crate::screens::ctxmenu::render(cx, light, &m) }))
            .children(crate::perf::on().then(|| crate::perf::overlay(light, &crate::keys::hint(&self.local, "perf")))).children(crate::perf::dev_elements(light))
            .children({
                proposal_open.then(|| crate::screens::proposal_modal::view(cx, light, &thread["asks"], &self.screens.proposal_modal, &self.screens.proposal_focus)).flatten().map(|el| {
                    div().absolute().inset_0()
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                            window.focus(&this.screens.proposal_focus);
                            cx.stop_propagation();
                        }))
                        .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                            if crate::screens::proposal_modal::visible(this) {
                                let k = e.keystroke.key.as_str();
                                if matches!(k, "enter" | "escape") {
                                    crate::screens::proposal_modal::on_key(this, k, cx);
                                }
                                cx.stop_propagation();
                            }
                        }))
                        .child(el)
                })
            })
            .child({
                let drag_view = cx.entity().clone();
                gpui::canvas(|_, _, _| {}, move |_, _, window, _| {
                    let mv = drag_view.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble && mv.read(cx).screens.reg.borrow().dragging {
                            mv.update(cx, |this, cx| this.timeline_drag_move(e, window, cx));
                        }
                    });
                    let up = drag_view.clone();
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble
                            && e.button == MouseButton::Left
                            && up.read(cx).screens.reg.borrow().dragging
                        {
                            up.update(cx, |this, cx| this.timeline_up(e, window, cx));
                        }
                    });
                })
                .absolute()
                .size(px(0.))
            })
            .into_any_element();
        self.controls = ctl;
        if !self.screens.img_poll && self.screens.images.loading() { self.screens.img_poll = true; crate::screens::timeline::poll(window, cx); }
        // the selection's ends as ordinals of the blocks known now (the rows' part does the same when it draws)
        {
            let bot = &self.data["bot"];
            if has_swarm {
                let rows = self.active_rows();
                self.screens.reg.borrow_mut().resolve_by(|id| rows.iter().position(|e| e["id"].as_str() == Some(id)));
            } else if matches!(bot["kind"].as_str(), Some("room" | "remote")) {
                let posts = bot["posts"].as_array();
                self.screens.reg.borrow_mut().resolve_by(|id| {
                    posts.and_then(|ps| ps.iter().enumerate().position(|(i, _)| id == format!("talk-{i}")))
                });
            } else if page_list {
                self.screens.reg.borrow_mut().resolve_by(|id| id.strip_prefix("home-readme-").and_then(|s| s.parse::<usize>().ok()).map(|i| i + 1));
            } else {
                let rows = &self.data["thread"]["entries"];
                self.screens.reg.borrow_mut().resolve_by(|id| rows.as_array().and_then(|r| r.iter().position(|e| e["id"].as_str() == Some(id))));
            }
        }
        if crate::perf::hooked() { crate::perf::built(); }
        self.render_us = t_render.elapsed().as_micros() as u64;
        el
    }
}

/// A thread row being dragged (the sidebar's reorder: dropped on another row of its shelf), and a project header being dragged.
#[derive(Clone)] pub struct DragRow { pub id: String, pub label: String, pub project: String, pub folder: String }
#[derive(Clone)] pub struct DragProj { pub id: String, pub label: String }
/// What follows the pointer while dragging: the label in a small box.
pub struct Ghost(pub String);
impl Render for Ghost { fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { div().px_3().py_1().bg(gpui::rgb(0x2a2f3a)).border_1().border_color(gpui::rgb(0x4a5060)).text_color(gpui::rgb(0xe6e8ee)).text_size(crate::scale::tpx(12.)).child(self.0.clone()) } }

// An automatic minimum here reserves the min-content height of wrapped asks and
// toolbar buttons. Let the ask scroller give up space on short windows.
pub(crate) fn composer_dock(has_asks: bool) -> Div {
    div().min_h_0().w_full().relative().border_t_1().flex().justify_center()
        // Keep part of the conversation visible even with a long question.
        .when(has_asks, |d| d.max_h(relative(0.8)))
        .when(!has_asks, |d| d.flex_shrink_0())
}

// Give Taffy the actual wrap width during height measurement. With w_full and a
// 930px maximum it can measure at the wider pane width and clip the answer row.
pub(crate) fn composer_column() -> Div {
    div().w(px(930.)).max_w_full().min_w_0().px_4().py_3().flex().flex_col().gap_2()
}

/// Centered horizontal row container for a timeline item (`div().w_full().flex().justify_center()`).
/// Keeps `timeline_row_shell` (`w_full().min_w_0().max_w(930)`) on the horizontal main axis where
/// Taffy 0.9.0 clamps `max_w(930)` before computing cross-axis (height) layout.
/// Never place `timeline_row_shell` directly inside `flex().flex_col().items_center()`: Taffy's
/// `determine_flex_base_size` passes unclamped `child.size.width` (100% of viewport) while measuring
/// flex-base height, causing tall wrapped messages/tables on viewports > 930px to report a truncated
/// list-item height and bleed over subsequent rows.
pub(crate) fn timeline_center_shell() -> Div {
    div().w_full().flex().justify_center()
}

/// Outer list-item wrapper for a centered timeline row, with an optional top cap (e.g. "Beginning of thread").
/// Stacks a top cap above `timeline_center_shell()` inside a plain block `div().w_full()` so Taffy never
/// measures `timeline_row_shell` as a column-flex child.
pub(crate) fn timeline_list_item(start_cap: Option<AnyElement>, inner: AnyElement) -> AnyElement {
    let centered = timeline_center_shell().child(inner);
    match start_cap {
        Some(cap) => div().w_full().child(cap).child(centered).into_any_element(),
        None => centered.into_any_element(),
    }
}

/// Centered 930 px timeline row shell. `min_w_0` prevents the outer `flex().justify_center()` row from running
/// an automatic `MinContent` width pass over the row (which measures wrapped text unwrapped and poisons Taffy's
/// `final_layout` cache for `max_w` cards inside the row).
pub(crate) fn timeline_row_shell(marked: bool, light: bool) -> Div {
    let c = |name: &str| theme::color(light, name);
    div().w_full().min_w_0().max_w(px(930.)).px_4().when(marked, |d| d.bg(c("raise")).border_l_2().border_color(c("accent")))
}

/// Incoming-message card shell (720 px max). Keeps block layout (never `flex().flex_col()`) so Taffy resolves
/// and clamps the 720 px width before laying out wrapped multi-section / nested-list markdown children.
pub(crate) fn incoming_card_shell(light: bool) -> Div {
    let c = |name: &str| theme::color(light, name);
    div().relative().w_full().max_w(px(720.)).pl(px(14.)).pr_3().py_2().bg(c("panel")).border_1().border_color(c("line"))
}

/// Built-button evidence for one right-rail entry, collected where the button is constructed
/// under `BACKPLANE_GPUI_RECTS` (inert in normal clients).
#[derive(Clone, Debug, PartialEq, Eq)]
struct RailInvRow {
    id: String,
    label: String,
    group: String,
    state: String,
    disabled: bool,
    icon: String,
    icon_known: bool,
    tooltip_label: String,
    tooltip_hint: String,
    key: String,
    keycap_drawn: String,
    keycap_eligible: bool,
}

fn rail_inventory_json(rows: &[RailInvRow], pal_map: &std::collections::HashMap<String, (String, String)>) -> Vec<Value> {
    rows.iter().map(|r| {
        let pal = pal_map.get(&r.id);
        serde_json::json!({
            "id": r.id,
            "label": r.label,
            "group": r.group,
            "state": r.state,
            "disabled": r.disabled,
            "icon": r.icon,
            "icon_known": r.icon_known,
            "tooltip": r.tooltip_label,
            "tooltip_hint": r.tooltip_hint,
            "key": r.key,
            "keycap": r.keycap_drawn,
            "keycap_eligible": r.keycap_eligible,
            "palette_label": pal.map(|(l, _)| l.as_str()).unwrap_or(""),
            "palette_shortcut": pal.map(|(_, s)| s.as_str()).unwrap_or(""),
        })
    }).collect()
}

/// Emit `GPUI_METRIC {"event":"rail_inventory",...}` only when the built rail buttons or
/// palette commands changed (compares raw rows + palette map before serializing JSON).
fn emit_rail_inventory_if_changed(started: std::time::Instant, data: &Value, can_embed: bool, local: &crate::local::Local, rows: Vec<RailInvRow>) {
    static LAST: std::sync::Mutex<Option<(Vec<RailInvRow>, Vec<(String, String, String)>)>> = std::sync::Mutex::new(None);
    let pal_map = crate::screens::palette::rail_commands_map(data, can_embed, local);
    let mut pal_key: Vec<(String, String, String)> = pal_map.iter().map(|(k, (l, s))| (k.clone(), l.clone(), s.clone())).collect();
    pal_key.sort();
    let mut g = LAST.lock().unwrap();
    if g.as_ref().is_some_and(|(prev_r, prev_p)| *prev_r == rows && *prev_p == pal_key) {
        return;
    }
    let entries = rail_inventory_json(&rows, &pal_map);
    *g = Some((rows, pal_key));
    drop(g);
    crate::script::metric(started, "rail_inventory", serde_json::json!({"entries": entries}));
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_rail_badge_ends_inside_the_rail_at_every_text_size() {
        for pct in crate::local::text_sizes() {
            for n in 0..=3 {
                let (left, k) = super::rail_badge_fit(n, pct as f32 / 100.);
                let w = if n == 0 { 6. * k } else { (n as f32 * 9. * k * 0.6 + 6. * k + 2.).max(13. * k) }; // the mono font's advance
                assert!(left + w <= crate::screens::viewer::RAIL_W - 2. && left >= 28., "{n} characters at {pct}%: {left} + {w}");
                if n < 3 { assert_eq!(left, 45., "beside the icon"); }
            }
        }
    }
    #[test]
    fn translated_rail_labels_fit_as_a_group_at_both_text_scales() {
        // Fixed test font advances in em, independent of the machine's font installation.
        for (label, advance) in [("Simulation", 0.5_f32), ("Esquemático", 0.55), ("シミュレーション", 1.)] {
            let em = label.chars().count() as f32 * advance;
            for target in [11., 13.75] {
                let fits = |size| em * size <= super::RAIL_LABEL_W;
                let (size, ellipsis) = super::rail_label_fit(target, fits);
                assert!((9.5..=target).contains(&size));
                assert_eq!(ellipsis, !fits(9.5));
                if ellipsis { assert_eq!(size, 9.5); }
                else { assert!(fits(size)); assert!(size == target || !fits(size + 1./64.)); }
            }
        }
    }

    use super::{bot_crumb, crumb_project_target, kicad_lit_id, kicad_rail_id, rail_inventory_json, rail_lit_id, rail_metric_change, rail_off_page, rail_rows, rail_rows_off, rail_badge_tone, rail_tip_lines, rail_tools_only, viewer_row_on, RailInvRow, RailRow};
    use serde_json::{json, Value};
    #[test]
    fn rail_rows_follow_hub_order_content_and_empty_list() {
        let viewer = json!({"rail":[
            {"id":"files","label":"Project files","icon":"folder","group":"work","state":"on","key":"f","present":true},
            {"id":"board","label":"Board","icon":"cpu","group":"design","state":"disabled","key":"b","why":"No board"}]});
        let rows = rail_rows(&viewer, false);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].present && !rows[1].present);
        assert_eq!((rows[0].id, rows[0].label, rows[0].state), ("files", "Project files", "on"));
        assert_eq!((rows[1].icon, rows[1].group, rows[1].key, rows[1].state, rows[1].why), ("cpu", "design", "b", "disabled", "No board"));
        assert!(rail_rows(&json!({"rail":[]}), true).is_empty());
        assert_eq!(rail_rows(&Value::Null, false).last().unwrap().id, "terminal");
        assert!(rail_rows(&json!({"rail":[{"id":"terminal","label":"Terminal","icon":"terminal","group":"tools","state":"off","key":"`"},{"id":"commands","label":"Commands","icon":"search","group":"tools","state":"off","key":""}]}), false).iter().all(|r| r.id != "commands"));
    }

    #[test]
    fn a_bots_and_a_rooms_page_name_themselves_in_the_top_bar() {
        assert_eq!(bot_crumb(&json!({"kind":"bot","name":"Scout"})), Some(None), "the bot's chat title follows: no Project");
        assert_eq!(bot_crumb(&json!({"kind":"room","name":"bench"})), Some(Some("#bench".into())));
        assert_eq!(bot_crumb(&json!({"kind":"room","name":"#bench"})), Some(Some("#bench".into())));
        assert_eq!(bot_crumb(&json!({"kind":"remote","name":"Kit"})), Some(Some("Kit".into())));
        assert_eq!(bot_crumb(&Value::Null), None);
    }

    #[test]
    fn project_breadcrumb_target_resolves_only_navigable_projects() {
        let base = json!({
            "projects": [{"id": "h|p1", "title": "Sensor"}, {"id": "h|desk~p8", "title": "Motor"}],
            "sections": [{"kind": "projects", "rows": [
                {"id": "h|p1", "nav": "k1", "ids": [{"machine": "", "id": "p1"}, {"machine": "desk", "id": "desk~p2"}]},
                {"id": "h|desk~p8", "nav": "k8", "ids": [{"machine": "desk", "id": "desk~p8"}]}
            ]}],
            "jump": [{"kind": "project", "pid": "p3", "value": "k3"}]
        });
        let with_thread = |pid: &str| { let mut d = base.clone(); d["thread"] = json!({"id": "h|t1", "project": {"id": pid, "title": "Sensor"}}); d };
        assert_eq!(crumb_project_target(&with_thread("p1"), None, true, false), Some("p1".into()));
        assert_eq!(crumb_project_target(&with_thread("desk~p8"), None, true, false), Some("desk~p8".into()), "remote-only project is navigable");
        assert_eq!(crumb_project_target(&with_thread("desk~p2"), None, true, false), Some("p1".into()), "merged remote project resolves to owner");
        assert_eq!(crumb_project_target(&with_thread("p3"), None, true, false), Some("p3".into()), "folded project resolves via jump");
        assert_eq!(crumb_project_target(&with_thread("p1"), Some("p1"), true, false), None, "already on project page");
        assert_eq!(crumb_project_target(&with_thread("chats"), None, true, false), None, "quick chat has no project page");
        assert_eq!(crumb_project_target(&with_thread("scratch"), None, true, false), None, "scratch has no project page");
        assert_eq!(crumb_project_target(&with_thread("removed"), None, true, false), None, "removed project has no page");
        assert_eq!(crumb_project_target(&with_thread("p1"), None, false, false), None, "no thread header");
        let mut bot = with_thread("p1"); bot["bot"] = json!({"kind": "room", "name": "bench"});
        assert_eq!(crumb_project_target(&bot, None, true, false), None, "room crumb is not a project");
        let mut form = base.clone(); form["newSwarm"] = json!({"project": "p1", "title": "Sensor"});
        assert_eq!(crumb_project_target(&form, None, false, true), Some("p1".into()), "new swarm form crumb navigates back to its project");
    }

    #[test]
    fn a_rooms_page_draws_the_thread_entries_of_the_rail_off() {
        let rows = rail_rows_off(rail_rows(&Value::Null, false));
        for r in &rows { assert_eq!(r.state == "disabled", r.id != "terminal", "{}", r.id); }
        assert!(rail_off_page(&json!({"bot":{"kind":"room"}})) && rail_off_page(&json!({"bot":{"kind":"remote"}})));
        assert!(!rail_off_page(&json!({"bot":{"kind":"room","swarm":{}}})) && !rail_off_page(&json!({"bot":{"kind":"bot"}})) && !rail_off_page(&Value::Null));
    }

    #[test]
    fn reveal_only_scrolls_as_far_as_the_selected_row_needs() {
        use gpui::px;
        let offset = |old, top, height| super::reveal_rail_row(px(old), px(top), px(48.), px(height));
        assert_eq!(offset(0., 396., 300.), px(144.));
        assert_eq!(offset(144., 180., 300.), px(144.));
        assert_eq!(offset(144., 48., 300.), px(48.));
        assert_eq!(offset(0., 396., 24.), px(396.));
    }
    #[test]
    fn short_rail_reserves_the_tools_before_allocating_scroll_space() {
        use gpui::px;
        for (height, pages) in [(720., 623.), (160., 63.), (97., 0.)] {
            assert_eq!(super::rail_layout(px(height), px(48.), 2), (px(pages), px(97.)));
        }
        assert_eq!(super::rail_layout(px(160.), px(48.), 0), (px(160.), px(0.)));
    }
    #[test]
    fn hub_rows_carry_fold_and_badge_and_a_page_with_no_thread_folds_all_but_the_terminal() {
        let viewer = serde_json::json!({"rail": [
            {"id": "board", "state": "disabled", "group": "design", "fold": true, "why": "No board in this project"},
            {"id": "diff", "state": "off", "group": "work", "badge": {"text": "3", "tone": "accent"}},
            {"id": "browser", "state": "off", "group": "work", "badge": {"tone": "ok"}},
            {"id": "terminal", "state": "off", "group": "tools"}]});
        let rows = rail_rows(&viewer, false);
        assert_eq!(rows.iter().map(|r| (r.id, r.fold, r.badge)).collect::<Vec<_>>(),
            [("board", true, None), ("diff", false, Some(("3", "accent"))), ("browser", false, Some(("", "ok"))), ("terminal", false, None)]);
        let off = rail_rows_off(rows);
        assert_eq!(off.iter().filter(|r| !r.fold).map(|r| r.id).collect::<Vec<_>>(), ["terminal"]);
        assert!(off.iter().all(|r| r.badge.is_none()));
        assert_eq!(rail_tip_lines("review", Some(("12", "bad"))), ["BOM, Checks, Comments, Release", "12 checks failing"]);
        assert_eq!(rail_tip_lines("diff", Some(("99+", "accent"))), ["99+ files changed"]);
        assert!(rail_tip_lines("files", None).is_empty() && rail_tip_lines("terminal", None).is_empty());
        assert!(rail_tools_only(&["tools"]) && !rail_tools_only(&[]) && !rail_tools_only(&["work", "tools"]));
        assert_eq!(["accent", "bad", "warn", "ok", "odd"].map(rail_badge_tone), ["accent", "bad", "warn", "ok", "dim"]);
    }

    #[test]
    fn pending_press_lights_the_target_until_the_hub_replies() {
        let files = RailRow { id: "files", state: "on", ..Default::default() };
        let board = RailRow { id: "board", state: "off", ..Default::default() };
        assert!(viewer_row_on(&board, None, Some("board"), "files"));
        assert!(!viewer_row_on(&files, None, Some("board"), "files"));
        assert!(!viewer_row_on(&files, None, Some(""), "files"));
        assert!(viewer_row_on(&files, None, None, "board"));
        assert!(!viewer_row_on(&board, None, None, "board"));
    }

    #[test]
    fn kicad_frame_maps_to_its_rail_entry_and_leads_without_round_trip() {
        for (frame, rail) in [
            ("PCB", Some("board")),
            ("FOOTPRINT_EDITOR", Some("board")),
            ("SCH", Some("schematic")),
            ("SYMBOL_EDITOR", Some("schematic")),
            ("PCB_3D", Some("3d")),
            ("GERBVIEW", Some("gerbers")),
            ("SIMULATOR", Some("simulation")),
            ("EM_SIMULATOR", Some("board")),
            ("UNKNOWN", None),
        ] {
            assert_eq!(kicad_rail_id(frame), rail, "{frame}");
        }
        let board = RailRow { id: "board", state: "on", ..Default::default() };
        let sch = RailRow { id: "schematic", state: "off", ..Default::default() };
        let files = RailRow { id: "files", state: "off", ..Default::default() };
        let split = RailRow { id: "split", state: "off", ..Default::default() };
        let sim = RailRow { id: "simulation", state: "off", ..Default::default() };
        // Strip switched to Schematic (or Symbol Editor) while hub's page is still Board (no pending press): Schematic lights, Board dims.
        let lit = kicad_rail_id("SCH");
        assert!(viewer_row_on(&sch, lit, None, "board"));
        assert!(!viewer_row_on(&board, lit, None, "board"));
        let sym = kicad_rail_id("SYMBOL_EDITOR");
        assert!(viewer_row_on(&sch, sym, None, "board"));
        assert!(!viewer_row_on(&board, sym, None, "board"));
        // Footprint Editor lights Board; Simulator lights Simulation with no pending press.
        assert!(viewer_row_on(&board, kicad_rail_id("FOOTPRINT_EDITOR"), None, "schematic"));
        assert!(viewer_row_on(&sim, kicad_rail_id("SIMULATOR"), None, "schematic"));
        assert!(!viewer_row_on(&sch, kicad_rail_id("SIMULATOR"), None, "schematic"));
        // Pending rail press always leads over the embedded KiCad pane's wanted frame:
        // 1) pressing Files or Split while pane is on Board/Schematic lights that target, never Board
        assert!(viewer_row_on(&files, Some("board"), Some("files"), "board"));
        assert!(!viewer_row_on(&board, Some("board"), Some("files"), "board"));
        assert!(viewer_row_on(&split, Some("board"), Some("split"), "schematic"));
        // Split has no rail button: the three views it lays out light instead, pressed or on show
        for id in ["board", "schematic", "3d"] {
            let row = RailRow { id, state: "off", ..Default::default() };
            assert!(viewer_row_on(&row, Some("board"), Some("split"), "schematic"), "{id}");
            assert!(viewer_row_on(&row, None, None, "split"), "{id}");
        }
        assert!(!viewer_row_on(&files, None, None, "split"));
        assert!(crate::ui::rail_row_hidden("layout") && !crate::ui::rail_row_hidden("design") && !crate::ui::rail_row_hidden("tools"));
        // 2) pressing Schematic while pane is on Board lights Schematic and unlights Board
        assert!(viewer_row_on(&sch, Some("board"), Some("schematic"), "board"));
        assert!(!viewer_row_on(&board, Some("board"), Some("schematic"), "board"));
        // 3) pressing the lit entry or X to close (pending = "") lights nothing
        assert!(!viewer_row_on(&board, Some("board"), Some(""), "board"));
        assert!(!viewer_row_on(&sch, Some("board"), Some(""), "board"));

        // Gates on kicad_lit_id:
        let no_gerbers = [
            RailRow { id: "board", state: "on", ..Default::default() },
            RailRow { id: "schematic", state: "disabled", ..Default::default() },
        ];
        // Linked thread (local = false) must never light the local pane's frame.
        assert_eq!(kicad_lit_id(&no_gerbers, false, true, false, Some("PCB")), None);
        // GerbView open with no Gerbers row in `rows` does not suppress the hub's lit row.
        assert_eq!(kicad_lit_id(&no_gerbers, true, true, false, Some("GERBVIEW")), None);
        // Disabled target row is not lit by the pane either.
        assert_eq!(kicad_lit_id(&no_gerbers, true, true, false, Some("SCH")), None);
        // Enabled target row on a local thread holding the editor is lit.
        assert_eq!(kicad_lit_id(&no_gerbers, true, true, false, Some("PCB")), Some("board"));

        // Split open: the lit id is Split's own (its key pressed again shuts it), though the rail lights the three views it lays out
        let split = json!({"viewer":{"open":"split","rail":[
            {"id":"board","group":"design","state":"off"},{"id":"schematic","group":"design","state":"off"},{"id":"3d","group":"design","state":"off"},
            {"id":"split","group":"layout","state":"on"},{"id":"files","group":"work","state":"off"}]}});
        assert_eq!(rail_lit_id(&split, false, None, None).as_deref(), Some("split"));
        assert_eq!(rail_lit_id(&split, false, None, Some("board")).as_deref(), Some("board"));
        assert_eq!(rail_lit_id(&split, false, None, Some("")), None);
        // rail_lit_id end-to-end (used by both rail rendering and rail_press close check):
        let thread = json!({"viewer":{"open":"board","rail":[
            {"id":"board","state":"on"},{"id":"schematic","state":"off"},{"id":"files","state":"off"}]}});
        // Local thread with pane on SCH lights "schematic"; linked thread keeps hub's "board".
        assert_eq!(rail_lit_id(&thread, true, Some("SCH"), None).as_deref(), Some("schematic"));
        assert_eq!(rail_lit_id(&thread, false, Some("SCH"), None).as_deref(), Some("board"));
        // GerbView with no Gerbers row falls back to hub's "board" instead of lighting nothing.
        assert_eq!(rail_lit_id(&thread, true, Some("GERBVIEW"), None).as_deref(), Some("board"));
        // Pending press leads (leaving editor or closing).
        assert_eq!(rail_lit_id(&thread, true, Some("PCB"), Some("files")).as_deref(), Some("files"));
        assert_eq!(rail_lit_id(&thread, true, Some("PCB"), Some("")), None);
        // Fallback for older hubs / linked threads without `viewer.rail`.
        let legacy = json!({"viewer":{"open":"board"}});
        assert_eq!(rail_lit_id(&legacy, false, Some("SCH"), None).as_deref(), Some("board"));
        assert_eq!(rail_lit_id(&legacy, true, Some("SCH"), None).as_deref(), Some("schematic"));
    }

    #[test]
    fn rail_metric_emits_on_first_paint_and_on_change_only() {
        let mut last = None;
        let first = rail_metric_change(&mut last, &["Board"], &["Board", "Schematic", "Split"], &["Split"]);
        assert_eq!(first, Some(json!({"lit": ["Board"], "entries": ["Board", "Schematic", "Split"], "disabled": ["Split"]})));
        assert_eq!(rail_metric_change(&mut last, &["Board"], &["Board", "Schematic", "Split"], &["Split"]), None, "unchanged frame emits nothing");
        let switched = rail_metric_change(&mut last, &["Simulation"], &["Board", "Schematic", "Simulation", "Split"], &["Split"]);
        assert_eq!(switched, Some(json!({"lit": ["Simulation"], "entries": ["Board", "Schematic", "Simulation", "Split"], "disabled": ["Split"]})));
        assert_eq!(rail_metric_change(&mut last, &["Simulation"], &["Board", "Schematic", "Simulation", "Split"], &["Split"]), None);
    }
    #[test]
    fn rail_inventory_reports_drawn_icon_label_tooltip_keycap_and_palette() {
        let local = crate::local::Local::default();
        let data = serde_json::json!({"thread":{"viewer":{"rail":[
            {"id":"board","label":"Board","icon":"circuit-board","group":"design","state":"off","key":"b"},
            {"id":"gerbers","label":"Gerbers","icon":"layers","group":"design","state":"off","key":""},
            {"id":"split","label":"Split","icon":"columns","group":"design","state":"disabled","key":"v","why":"No schematic"}
        ]}}});
        let pal_map = crate::screens::palette::rail_commands_map(&data, false, &local);
        let rows = vec![
            RailInvRow { id: "board".into(), label: "Board".into(), group: "design".into(), state: "off".into(), disabled: false, icon: "circuit-board".into(), icon_known: true, tooltip_label: "Board".into(), tooltip_hint: "B".into(), key: "b".into(), keycap_drawn: String::new(), keycap_eligible: true },
            RailInvRow { id: "gerbers".into(), label: "Gerbers".into(), group: "design".into(), state: "off".into(), disabled: false, icon: "layers".into(), icon_known: true, tooltip_label: "Gerbers".into(), tooltip_hint: String::new(), key: String::new(), keycap_drawn: String::new(), keycap_eligible: false },
            RailInvRow { id: "split".into(), label: "Split".into(), group: "design".into(), state: "disabled".into(), disabled: true, icon: "columns".into(), icon_known: true, tooltip_label: "No schematic".into(), tooltip_hint: String::new(), key: "v".into(), keycap_drawn: String::new(), keycap_eligible: false },
        ];
        let inv = rail_inventory_json(&rows, &pal_map);
        assert_eq!(inv.len(), 3);
        assert_eq!(inv[0]["id"], "board");
        assert_eq!(inv[0]["tooltip"], "Board");
        assert_eq!(inv[0]["tooltip_hint"], "B");
        assert_eq!(inv[0]["keycap"], "");
        assert_eq!(inv[0]["palette_label"], "Board");
        assert_eq!(inv[0]["palette_shortcut"], "B");
        assert_eq!(inv[1]["tooltip_hint"], "");
        assert_eq!(inv[2]["disabled"], true);
        assert_eq!(inv[2]["tooltip"], "No schematic");
        assert_eq!(inv[2]["palette_label"], "");
    }
}

/// Status line for `shown.home` (docs/PHONE-DATA.md, The home) when the home machine is away or a home move is in flight/failed.
/// Returns `(text, is_error)`. None when the home is online and idle (or absent on older hubs).
/// How a bot's name tag in the crew band looks, from its mood (the hub's `mood` on its sidebar row).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TagTone { Busy, Wants, Asleep, Idle }
pub(crate) fn bot_tag_tone(mood: &str) -> TagTone {
    match mood { "work" | "talk" => TagTone::Busy, "wait" | "error" => TagTone::Wants, "sleep" => TagTone::Asleep, _ => TagTone::Idle }
}
/// The name a bot's tag shows: its name without a leading word (up to and with the first `-`, `_`, `.` or space) that another bot's name starts with too,
/// so `Backplane-Chuddy` and `Backplane-Bouncer` read `Chuddy` and `Bouncer` rather than two `Backplane-…`. The full name stays in the tooltip.
pub(crate) fn tag_label(name: &str, all: &[&str]) -> String {
    let Some(cut) = name.find(['-', '_', '.', ' ']) else { return name.to_string() };
    let (head, rest) = (&name[..=cut], name[cut + 1..].trim_start_matches(['-', '_', '.', ' ']));
    if rest.is_empty() { return name.to_string(); }
    let shared = all.iter().filter(|n| n.len() > head.len() && n.starts_with(head)).count() >= 2;
    if shared { rest.to_string() } else { name.to_string() }
}
/// A bot tag's tooltip: its name and how it is (the note, translated), then what it is for (the hub's `about`) on a line of its own when it has one.
/* i18n-ok: a name, a translated note and the bot's own words */
pub(crate) fn bot_tag_tip(name: &str, note: &str, about: &str) -> String {
    let head = if note.is_empty() { name.to_string() } else { format!("{name} · {note}") };
    let about = about.trim();
    if about.is_empty() { head } else { format!("{head}\n{about}") }
}
pub(crate) fn home_away_line(home: &Value) -> Option<(String, bool)> {
    if !home.is_object() { return None; }
    if let Some(mv) = home.get("moving").filter(|m| m.is_object()) {
        let state = mv["state"].as_str().unwrap_or("");
        if state == "moving" {
            let to = mv["to"].as_str().unwrap_or("");
            let step = mv["step"].as_str().unwrap_or("");
            let s = if !step.is_empty() {
                crate::i18n::tf("home.moving.step", &[("to", to.into()), ("step", step.into())])
            } else {
                crate::i18n::tf("home.moving", &[("to", to.into())])
            };
            return Some((s, false));
        }
        if state == "failed" {
            let note = mv["note"].as_str().unwrap_or("");
            let s = if !note.is_empty() {
                crate::i18n::tf("home.move.failed.note", &[("note", note.into())])
            } else {
                // by key, like its siblings: tr() looks English text up, and a key is no message's English
                crate::i18n::tf("home.move.failed", &[])
            };
            return Some((s, true));
        }
    }
    if home["online"].as_bool() != Some(false) { return None; }
    let name = home["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("home");
    let time = home["awaySince"].as_i64().filter(|&n| n > 0).map(|ms| {
        let (h, m) = crate::plat::local_hm(ms);
        format!("{h:02}:{m:02}")
    });
    let q = home["queuedCount"].as_u64().unwrap_or(0);
    let s = match (time.as_deref(), q > 0) {
        (Some(tm), true) => crate::i18n::tf("home.away.since.queued", &[("name", name.into()), ("time", tm.into()), ("n", q.into())]),
        (Some(tm), false) => crate::i18n::tf("home.away.since", &[("name", name.into()), ("time", tm.into())]),
        (None, true) => crate::i18n::tf("home.away.queued", &[("name", name.into()), ("n", q.into())]),
        (None, false) => crate::i18n::tf("home.away", &[("name", name.into())]),
    };
    Some((s, false))
}

/// The bot's status line from the hub's presence (net/presence.rs): `label_key` said from the catalog with `args` (a time written as this
/// machine's clock does), and whether it is a failure. None while there is nothing to know (`attention` false) or the key is not in the catalog
/// (a newer hub's state: say nothing rather than a key).
pub(crate) fn presence_line(p: &Value) -> Option<(String, bool)> {
    if p["attention"].as_bool() != Some(true) { return None; }
    Some((keyed_text(p)?, p["tone"] == "bad"))
}
/// What the hub hands a client to say by key (`{label_key, args: [{k, v, as?}]}`: a bot's presence, the fleet bar): the catalog's line with
/// its values, a time written as this machine's clock does. None for a key this build has no words for (never a key on screen).
pub(crate) fn keyed_text(o: &Value) -> Option<String> {
    let key = o["label_key"].as_str().filter(|k| !k.is_empty())?;
    let args: Vec<(String, crate::i18n::Arg)> = o["args"].as_array().into_iter().flatten().filter_map(|a| {
        let k = a["k"].as_str()?.to_string();
        let v = if a["as"] == "time" { let (h, m) = crate::plat::local_hm(a["v"].as_i64()?); format!("{h:02}:{m:02}").into() }
            else if let Some(n) = a["v"].as_u64() { n.into() } else { a["v"].as_str()?.into() };
        Some((k, v))
    }).collect();
    // every value the line takes must have come (the catalog writes a missing one as nothing: "still on " with no version)
    if line_values(key)?.iter().any(|name| !args.iter().any(|(k, _)| k == name)) { return None; }
    let refs: Vec<(&str, crate::i18n::Arg)> = args.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    let s = crate::i18n::tf(key, &refs);
    if s == key { return None; }
    Some(s)
}
/// The names of the values a catalog line takes (`{name}` in its English), None when the catalog has no such key.
fn line_values(key: &str) -> Option<Vec<String>> {
    let head = format!("{key} = ");
    let line = crate::i18n::EN_MSG.lines().find(|l| l.starts_with(&head))?;
    let mut names = vec![]; let mut rest = &line[head.len()..];
    while let Some(i) = rest.find('{') {
        let Some(j) = rest[i..].find('}') else { break };
        let name = rest[i + 1..i + j].split(',').next().unwrap_or("").trim();
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !names.iter().any(|n: &String| n == name) { names.push(name.to_string()) }
        rest = &rest[i + j + 1..];
    }
    Some(names)
}
/// The hub's `fleet` (present/fleet.rs) in one line, for Settings → Machines: which version the person's machines are on, and whether it asks for
/// a look (a refused downgrade). None for one machine (the hub sends none) or a key this build cannot say.
pub(crate) fn fleet_line(f: &Value) -> Option<(String, bool)> {
    if !f.is_object() { return None; }
    Some((keyed_text(f)?, f["tone"] == "attention"))
}
/// Each machine with its version, as the hub words it ("bot-home · 0.17.3 · update waiting"), and whether it is behind the newest.
pub(crate) fn fleet_machines(f: &Value) -> Vec<(String, bool)> {
    f["machines"].as_array().into_iter().flatten().filter_map(|m| {
        let line = keyed_text(&serde_json::json!({"label_key": m["label_key"], "args": [{"k": "machine", "v": m["name"]}, {"k": "version", "v": m["version"]}]}))?;
        Some((line, m["state"] == "older"))
    }).collect()
}
/// Whether the hub offers this action on the presence now (`allowed_actions`): the client draws what is offered and decides nothing.
pub(crate) fn presence_offers(p: &Value, id: &str) -> bool { p["allowed_actions"].as_array().into_iter().flatten().any(|a| a["id"] == id) }

/// Whether the sidebar home status banner represents a failed move that the user can dismiss.
pub(crate) fn home_move_dismissible(home: &Value) -> bool {
    home.get("moving").and_then(|m| m["state"].as_str()) == Some("failed")
}

/// Live move progress `(done, total)` for the sidebar banner progress bar, from `presence.move` or `home.moving`.
pub(crate) fn move_progress(presence: &Value, home: &Value) -> Option<(u64, u64)> {
    for mv in [presence.get("move"), home.get("moving")].into_iter().flatten() {
        if mv["state"] == "moving" {
            if let (Some(done), Some(total)) = (mv["done"].as_u64(), mv["total"].as_u64().filter(|&t| t > 0)) {
                return Some((done.min(total), total));
            }
        }
    }
    None
}

/// Command sent when the user dismisses a failed home-move banner.
pub(crate) fn home_move_dismiss_cmd() -> Command {
    Command::Rpc("home.move.dismiss".into(), crate::screens::settings::Secret(serde_json::json!({})), "home-move-dismiss")
}

impl Backplane {
    /// The ▾ menu by the thread's name: the header's tools a tight header did not draw, then the thread's own items (ctxmenu::title_items).
    pub(crate) fn title_menu(&self) -> Vec<crate::screens::ctxmenu::Item> {
        let mut v = crate::screens::head::dropped_items(&self.data["thread"], self.screens.head.dropped.get());
        v.extend(crate::screens::ctxmenu::title_items(&self.data)); v
    }
    /// Whether the composer's thread chrome (model/plan/context chips and their menus) is drawn for the current view.
    pub(crate) fn thread_chrome_active(&self) -> bool {
        thread_chrome_active_for(&self.data, self.project_page.as_deref())
    }
}

/// Whether the composer's thread chrome (model/plan/context chips and their menus) is drawn for `data` and `project_page`.
/// Must match `render()`'s `has_home` check: `data["projectHome"]` is the project home screen, whereas `data["home"]` is
/// the hub's home-machine status object (which is always present on a running hub).
pub(crate) fn thread_chrome_active_for(data: &Value, project_page: Option<&str>) -> bool {
    let has_home = data["projectHome"].is_object()
        || project_page.is_some_and(|p| crate::screens::projects::find(data, p).is_some());
    thread_chrome_on(has_home, !string(&data["thread"], "id").is_empty())
}

/// Whether the bot/swarm page and bar may cover the main column (suppressed while a project page is open).
pub(crate) fn shows_bot_overlay(has_home: bool) -> bool { !has_home }
/// Whether the open thread's chrome (its dock, composer boxes, model/plan/context chips, Send's words) is drawn: not over a project's page,
/// whose Send starts a new thread, and not on the start page with no thread at all (the chip read "✳ …", the meter was empty).
pub(crate) fn thread_chrome_on(on_page: bool, has_id: bool) -> bool { !on_page && has_id }

#[cfg(test)]
mod home_tests {
    use super::{home_away_line, home_move_dismiss_cmd, home_move_dismissible};
    use crate::hub::Command;
    use serde_json::{json, Value};

    #[test]
    fn bot_tags_take_their_tone_from_the_mood_and_say_what_the_bot_is_for() {
        use super::{bot_tag_tip, bot_tag_tone, TagTone};
        assert_eq!(bot_tag_tone("work"), TagTone::Busy);
        assert_eq!(bot_tag_tone("talk"), TagTone::Busy);
        assert_eq!(bot_tag_tone("wait"), TagTone::Wants);
        assert_eq!(bot_tag_tone("error"), TagTone::Wants);
        assert_eq!(bot_tag_tone("sleep"), TagTone::Asleep);
        assert_eq!(bot_tag_tone("idle"), TagTone::Idle);
        assert_eq!(bot_tag_tone(""), TagTone::Idle, "an unknown mood is a quiet tag");
        assert_eq!(bot_tag_tip("Pebble", "", ""), "Pebble");
        assert_eq!(bot_tag_tip("Pebble", "ready", ""), "Pebble · ready");
        assert_eq!(bot_tag_tip("Pebble", "ready", "  Sorts the inbox.  "), "Pebble · ready\nSorts the inbox.", "what it is for, on its own line");
    }
    #[test]
    fn bot_tags_drop_a_leading_word_other_bots_share() {
        use super::tag_label;
        let all = ["Backplane-Chuddy", "Backplane-Bouncer", "Email-Whipper", "Calendar", "Backplane-"];
        assert_eq!(tag_label("Backplane-Chuddy", &all), "Chuddy");
        assert_eq!(tag_label("Backplane-Bouncer", &all), "Bouncer");
        assert_eq!(tag_label("Email-Whipper", &all), "Email-Whipper", "a prefix only one bot has stays");
        assert_eq!(tag_label("Calendar", &all), "Calendar");
        assert_eq!(tag_label("Backplane-", &all), "Backplane-", "nothing after the word: keep the name");
        assert_eq!(tag_label("Backplane-Chuddy", &["Backplane-Chuddy"]), "Backplane-Chuddy", "alone, nothing to tell apart");
    }
    #[test]
    fn presence_line_says_the_hubs_key_with_its_values_and_nothing_while_awake() {
        use super::{presence_line, presence_offers};
        assert_eq!(presence_line(&json!({"attention":false,"label_key":"presence.awake","args":[{"k":"bot","v":"Bub"},{"k":"home","v":"Desktop"}]})), None);
        let p = json!({"attention":true,"label_key":"presence.asleep.since.queued","tone":"","allowed_actions":[],
            "args":[{"k":"bot","v":"Bub"},{"k":"home","v":"Desktop"},{"k":"time","v":50520000,"as":"time"},{"k":"n","v":2}]});
        let (t, bad) = presence_line(&p).unwrap();
        /* i18n-ok: test */ assert!(!bad && t.starts_with("Bub is asleep \u{b7} Desktop has not answered since ") && t.ends_with(" \u{b7} 2 waiting to be sent") && !t.contains('{'), "{t}");
        let p = json!({"attention":true,"label_key":"presence.move.failed.disk.full","tone":"bad","allowed_actions":[{"id":"dismiss"}],
            "args":[{"k":"bot","v":"Bub"},{"k":"home","v":"Desktop"},{"k":"to","v":"Mac mini"}]});
        /* i18n-ok: test */ assert_eq!(presence_line(&p), Some(("Bub did not move: Mac mini is short of disk space. Free some space there, then try again. Bub still lives on Desktop.".into(), true)));
        assert!(presence_offers(&p, "dismiss") && !presence_offers(&p, "move_here"));
        assert_eq!(presence_line(&json!({"attention":true,"label_key":"presence.some.later.state","args":[]})), None, "a key this build has no words for is not drawn as a key");
        let prog = json!({"attention":true,"label_key":"presence.moving.files.progress","args":[{"k":"bot","v":"Bub"},{"k":"to","v":"bot-home"},{"k":"done","v":120},{"k":"total","v":600},{"k":"pct","v":20}],"tone":"","move":{"state":"moving","phase":"files","done":120,"total":600}});
        /* i18n-ok: test */ assert_eq!(presence_line(&prog), Some(("Moving Bub to bot-home · files 120/600 (20%)".into(), false)));
        assert_eq!(super::move_progress(&prog, &Value::Null), Some((120, 600)));
        assert_eq!(super::move_progress(&Value::Null, &json!({"moving":{"state":"moving","done":50,"total":100}})), Some((50, 100)));
        assert_eq!(super::move_progress(&Value::Null, &json!({"moving":{"state":"failed","done":50,"total":100}})), None);
    }
    #[test]
    fn fleet_line_says_the_hubs_key_and_nothing_for_one_machine_or_a_line_with_a_hole() {
        use super::fleet_line;
        assert_eq!(fleet_line(&Value::Null), None, "one machine: the hub sends none, and no bar is drawn");
        let m = |n: &str, v: &str, s: &str| json!({"name": n, "version": v, "state": s, "label_key": format!("fleet.machine.{s}")});
        /* i18n-ok: test */ assert_eq!(super::fleet_machines(&json!({"machines": [m("alex-mac", "0.16.3", "older"), m("desk", "0.16.4", "current"), m("win01", "0.16.4", "away")]})),
            [("alex-mac \u{b7} 0.16.3 \u{b7} update waiting".to_string(), true), ("desk \u{b7} 0.16.4".into(), false), ("win01 \u{b7} 0.16.4 \u{b7} off".into(), false)], "every machine's version is said");
        let calm = json!({"label_key":"fleet.current","tone":"neutral","calm":true,"args":[{"k":"current","v":2},{"k":"total","v":2},{"k":"version","v":"0.16.4"}]});
        /* i18n-ok: test */ assert_eq!(fleet_line(&calm), Some(("2 of 2 machines on 0.16.4".into(), false)), "Settings says the calm count too");
        let f = json!({"label_key":"fleet.rolling","tone":"neutral","args":[{"k":"current","v":2},{"k":"total","v":3},{"k":"version","v":"0.18.2"},{"k":"next","v":"Laptop"}]});
        /* i18n-ok: test */ assert_eq!(fleet_line(&f), Some(("2 of 3 machines on 0.18.2 \u{b7} Laptop is on an older version".into(), false)));
        let f = json!({"label_key":"fleet.refused.log.too.new.generic","tone":"attention","args":[{"k":"this","v":"0.18.1"}]});
        /* i18n-ok: test */ assert_eq!(fleet_line(&f), Some(("This computer cannot go back to 0.18.1: its data was already upgraded.".into(), true)));
        assert_eq!(fleet_line(&json!({"label_key":"fleet.away.behind","args":[{"k":"machine","v":"Laptop"}]})), None, "a value the line needs is missing: nothing, never a brace on screen");
    }
    #[test]
    fn every_fleet_key_is_said_whole_in_each_language() {
        use super::fleet_line;
        let args = json!([{"k":"current","v":"2"}, {"k":"total","v":"3"}, {"k":"version","v":"0.18.2"}, {"k":"next","v":"Laptop"}, {"k":"machine","v":"Laptop"}, {"k":"until","v":"14:02"}, {"k":"this","v":"0.18.1"}, {"k":"min","v":"0.18.3"}]);
        for lang in ["en", "es", "ja"] { crate::i18n::with_lang(lang, || {
            for key in ["fleet.current", "fleet.rolling", "fleet.draining", "fleet.away.behind", "fleet.probation", "fleet.soak", "fleet.standby.lagging", "fleet.refused.log.too.new", "fleet.refused.log.too.new.generic", "fleet.machine.current", "fleet.machine.older", "fleet.machine.draining", "fleet.machine.away", "fleet.local.behind", "fleet.machine.unknown"] {
                let line = fleet_line(&json!({"label_key": key, "tone": "neutral", "args": args}));
                assert!(line.as_ref().is_some_and(|(t, _)| !t.contains('{') && !t.contains("fleet.")), "{lang} {key}: {line:?}");
            }
        }); }
    }
    #[test]
    fn home_away_line_formats_offline_queued_and_moving_states() {
        assert_eq!(home_away_line(&Value::Null), None);
        assert_eq!(home_away_line(&json!({"kind":"local","name":"desk","online":true,"queuedCount":0})), None);
        let (away_txt, away_err) = home_away_line(&json!({"kind":"peer","name":"desktop","online":false,"awaySince":50520000,"queuedCount":3})).unwrap();
        assert!(!away_err);
        /* i18n-ok: test */ assert!(away_txt.starts_with("Uberbot is on desktop, which has not answered since ") && away_txt.ends_with(" \u{b7} 3 queued"), "{away_txt}");
        let mv = home_away_line(&json!({"kind":"peer","name":"desktop","online":true,"moving":{"to":"laptop","state":"moving","step":"copying"}}));
        /* i18n-ok: test */ assert_eq!(mv, Some(("Moving Uberbot to laptop: copying".into(), false)));
        let fail = home_away_line(&json!({"kind":"peer","name":"desktop","online":true,"moving":{"to":"laptop","state":"failed","note":"disk full"}}));
        /* i18n-ok: test */ assert_eq!(fail, Some(("Uberbot did not move: disk full".into(), true)));
        // a failed move with no note says its message, not the raw key: the bare banner goes through the catalog (tf by key)
        let bare = home_away_line(&json!({"kind":"peer","name":"desktop","online":true,"moving":{"to":"laptop","state":"failed","note":""}}));
        /* i18n-ok: test */ assert_eq!(bare, Some(("Uberbot did not move".into(), true)));
        let ja = crate::i18n::with_lang("ja", || home_away_line(&json!({"kind":"peer","name":"desktop","online":true,"moving":{"to":"laptop","state":"failed","note":""}})));
        /* i18n-ok: test */ assert_eq!(ja, Some(("Uberbot は移動しませんでした".into(), true)), "the bare failed banner is translated, not the raw key");
    }

    #[test]
    fn home_move_dismiss_only_applies_to_failed_moves() {
        assert!(!home_move_dismissible(&Value::Null));
        assert!(!home_move_dismissible(&json!({"kind":"local","name":"desk","online":true})));
        assert!(!home_move_dismissible(&json!({"kind":"peer","name":"desk","online":false})));
        assert!(!home_move_dismissible(&json!({"kind":"peer","name":"desk","online":true,"moving":{"to":"laptop","state":"moving","step":"copying"}})));
        assert!(home_move_dismissible(&json!({"kind":"peer","name":"desk","online":true,"moving":{"to":"laptop","state":"failed","note":"that machine is away"}})));
        match home_move_dismiss_cmd() {
            Command::Rpc(method, _, tag) => {
                assert_eq!(method, "home.move.dismiss");
                assert_eq!(tag, "home-move-dismiss");
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn bot_overlay_does_not_occlude_open_project_page() {
        assert!(!super::shows_bot_overlay(true));
        assert!(super::shows_bot_overlay(false));
    }

    #[test]
    fn a_project_page_shows_none_of_the_previous_threads_chrome() {
        assert!(!super::thread_chrome_on(true, true));
        assert!(super::thread_chrome_on(false, true));
        assert!(!super::thread_chrome_on(false, false), "the start page: no thread, no thread chrome");
        // what the page's Send and box get in place of the thread: plain Send on the accent, the normal border, whatever the thread was doing
        let planning = json!({"planMode": {"phase": "planning", "interaction": "plan", "once": false}, "send": "Send", "sendAct": "send"});
        assert_eq!(crate::screens::planmode::send_button(&planning, false), ("Plan".into(), "input"));
        assert_eq!(crate::screens::planmode::send_button(&Value::Null, false), ("Send".into(), "accent"));
        assert_eq!(crate::screens::planmode::composer_border(&Value::Null, true), "accent");
    }

    #[test]
    fn thread_chrome_active_ignores_home_hub_status_and_allows_model_picker_on_regular_and_bot_threads() {
        use crate::screens::combo::{menu_enabled, reconcile_open, MenuHeal};
        use crate::screens::picker::has_picker;

        let home_hub = json!({"kind": "local", "name": "desk", "online": true, "queuedCount": 0});
        let picker = json!({
            "providers": [{"value": "@claude", "label": "Claude", "on": true}],
            "models": [{"value": "opus", "label": "Opus", "on": true}]
        });

        // Regular thread on a running hub (data["home"] is an object, data["projectHome"] is null)
        let regular = json!({
            "home": home_hub,
            "projectHome": null,
            "bot": null,
            "thread": {"id": "t1700000003-8", "provider": "claude", "picker": picker}
        });
        assert!(super::thread_chrome_active_for(&regular, None), "data[\"home\"] is hub status, not projectHome");
        assert!(has_picker(&regular["thread"]));
        assert!(menu_enabled(&regular["thread"]));
        assert_eq!(reconcile_open(true, false, super::thread_chrome_active_for(&regular, None), &regular["thread"]), MenuHeal::Keep);

        // Bot chat thread with data["home"] and data["bot"] tab=chat
        let bot_chat = json!({
            "home": home_hub,
            "projectHome": null,
            "bot": {"kind": "bot", "id": "b1700000003-9", "name": "Pebble", "tab": "chat"},
            "thread": {"id": "b1700000003-9", "provider": "claude", "picker": picker}
        });
        assert!(super::thread_chrome_active_for(&bot_chat, None), "bot chat thread must have active thread chrome");
        assert!(has_picker(&bot_chat["thread"]));
        assert!(menu_enabled(&bot_chat["thread"]));
        assert_eq!(reconcile_open(true, false, super::thread_chrome_active_for(&bot_chat, None), &bot_chat["thread"]), MenuHeal::Keep);

        // Hub-selected projectHome hides thread chrome and closes any open picker
        let proj_home = json!({
            "home": home_hub,
            "projectHome": {"title": "Project", "cards": []},
            "thread": {"id": "t1700000003-8", "provider": "claude", "picker": picker}
        });
        assert!(!super::thread_chrome_active_for(&proj_home, None));
        assert_eq!(reconcile_open(true, false, super::thread_chrome_active_for(&proj_home, None), &proj_home["thread"]), MenuHeal::Close);

        // Local project_page hides thread chrome when it matches a project in data["projects"]
        let local_proj = json!({
            "home": home_hub,
            "projectHome": null,
            "projects": [{"id": "p1", "title": "Alpha"}],
            "thread": {"id": "t1700000003-8", "provider": "claude", "picker": picker}
        });
        assert!(!super::thread_chrome_active_for(&local_proj, Some("p1")));
        assert!(super::thread_chrome_active_for(&local_proj, Some("missing")));

        // Start page / empty no-thread state (#1765): chrome stays off and picker stays closed
        let empty = json!({"home": home_hub, "projectHome": null, "thread": null});
        assert!(!super::thread_chrome_active_for(&empty, None));
        assert!(!menu_enabled(&empty["thread"]));
        assert_eq!(reconcile_open(true, false, super::thread_chrome_active_for(&empty, None), &empty["thread"]), MenuHeal::Close);

        // Loading thread with no picker/provider (#1765): menu cannot open and stale picker closes
        let loading = json!({"home": home_hub, "projectHome": null, "thread": {"id": "t1", "loading": true, "entries": []}});
        assert!(super::thread_chrome_active_for(&loading, None));
        assert!(!menu_enabled(&loading["thread"]));
        assert_eq!(reconcile_open(true, false, super::thread_chrome_active_for(&loading, None), &loading["thread"]), MenuHeal::Close);
    }

    #[test]
    fn solidcraft_showing_stays_on_in_swarm_rooms_and_hides_on_foreign_project_or_diff() {
        let projects = json!([
            {"id": "p1", "title": "Scanner", "threads": [{"id": "t1"}]},
            {"id": "p2", "title": "Other", "threads": [{"id": "t2"}]}
        ]);
        let mech_thread = json!({
            "id": "t1",
            "project": {"id": "p1", "root": "/proj/scanner"},
            "viewer": {"open": "mech", "mech": {"rel": "mech/assembly.sc"}}
        });

        // Swarm room on a project has data["bot"] populated with kind="room" + swarm object;
        // the Mech viewer pane is mounted beside the room, so SolidCraft MUST remain visible.
        let swarm_room = json!({
            "projects": projects,
            "bot": {"kind": "room", "id": "r1", "swarm": {"room": {"id": "r1"}, "posts": []}},
            "thread": mech_thread
        });
        assert!(super::solidcraft_showing(&swarm_room, None, "t1"), "swarm room with Mech open must show SolidCraft");

        // Regular thread with Mech open
        let regular = json!({
            "projects": projects,
            "bot": null,
            "thread": mech_thread
        });
        assert!(super::solidcraft_showing(&regular, None, "t1"));

        // Same-project home page keeps the viewer pane open beside it
        assert!(super::solidcraft_showing(&regular, Some("p1"), "t1"), "same-project home page keeps Mech pane mounted");

        // Foreign project home page hides the viewer pane (page_foreign = true)
        assert!(!super::solidcraft_showing(&regular, Some("p2"), "t1"), "foreign project home page hides viewer pane");

        // Diff overlay hides SolidCraft
        let mut with_diff = regular.clone();
        with_diff["thread"]["diff"] = json!({"files": []});
        assert!(!super::solidcraft_showing(&with_diff, None, "t1"));

        // Non-mech viewer tab hides SolidCraft
        let mut schematic = regular.clone();
        schematic["thread"]["viewer"]["open"] = json!("schematic");
        assert!(!super::solidcraft_showing(&schematic, None, "t1"));

        // Closed viewer hides SolidCraft
        let mut closed = regular.clone();
        closed["thread"]["viewer"]["open"] = json!(null);
        assert!(!super::solidcraft_showing(&closed, None, "t1"));

        // Tiled/docked layout with a mech tile in a swarm room shows SolidCraft
        let tiled_swarm = json!({
            "projects": projects,
            "bot": {"kind": "room", "id": "r1", "swarm": {"room": {"id": "r1"}, "posts": []}},
            "thread": {
                "id": "t1",
                "project": {"id": "p1", "root": "/proj/scanner"},
                "viewer": {
                    "open": "tiles",
                    "tiled": true,
                    "layout": {"focus": "m1"},
                    "tiles": {
                        "m1": {"kind": "mech", "mech": {"rel": "mech/assembly.sc"}},
                        "f1": {"kind": "files"}
                    }
                }
            }
        });
        assert!(super::solidcraft_showing(&tiled_swarm, None, "t1"), "tiled swarm room with mech tile must show SolidCraft");
    }

    #[test]
    fn tall_nested_markdown_timeline_shells_avoid_taffy_min_content_overflow() {
        use gpui::{Display, Length, Styled, px};
        use serde_json::json;
        // 1. Centered timeline row shell must set min_w_0 so the outer `flex().justify_center()`
        //    row never triggers a MinContent auto-min-width layout pass over max_w children.
        let mut row_shell = super::timeline_row_shell(false, true);
        let rs = row_shell.style();
        assert_eq!(rs.min_size.width, Some(Length::Definite(px(0.).into())), "timeline row shell must set min_w_0");
        assert_eq!(rs.max_size.width, Some(Length::Definite(px(930.).into())));

        // 2. Incoming card shell with max_w(720) must use block layout (not Display::Flex) so Taffy
        //    clamps width to 720 px before measuring wrapped nested-list markdown children.
        let mut card = super::incoming_card_shell(true);
        let cs = card.style();
        assert_ne!(cs.display, Some(Display::Flex), "incoming max_w card must stay in block layout");
        assert_eq!(cs.max_size.width, Some(Length::Definite(px(720.).into())));

        // 3. Multi-section nested-list markdown (ordered list with nested bullet items + inline code)
        //    parses cleanly into nested Block::List items without dropping sub-items.
        let nodes = vec![
            json!({"tag": "h3", "kids": [{"text": "Setup"}]}),
            json!({"tag": "ol", "start": 1, "kids": [
                {"tag": "li", "kids": [{"text": "Read docs"}]},
                {"tag": "li", "kids": [
                    {"text": "Create a recurring routine that:"},
                    {"tag": "ul", "kids": [
                        {"tag": "li", "kids": [{"text": "Runs "}, {"tag": "code", "kids": [{"text": "dev-profile report --json"}]}]},
                        {"tag": "li", "kids": [{"text": "Flags any runaway repaint sources"}]},
                    ]}
                ]},
                {"tag": "li", "kids": [{"text": "Check running desktop build"}]},
            ]}),
        ];
        let parsed = crate::screens::md::parse(&nodes);
        assert_eq!(parsed.len(), 2);
        match &parsed[1] {
            crate::screens::md::Block::List { ordered, items, .. } => {
                assert!(*ordered);
                assert_eq!(items.len(), 3);
                assert_eq!(items[1].sub.len(), 1);
                match &items[1].sub[0] {
                    crate::screens::md::Block::List { ordered: sub_ord, items: sub_items, .. } => {
                        assert!(!*sub_ord);
                        assert_eq!(sub_items.len(), 2);
                    }
                    other => panic!("expected nested list, got {other:?}"),
                }
            }
            other => panic!("expected ordered list, got {other:?}"),
        }
    }

    #[test]
    fn tall_markdown_table_timeline_rows_have_zero_vertical_overlap() {
        use gpui::{
            AvailableSpace, FlexDirection, InteractiveElement, Pixels, Refineable, Size,
            StatefulInteractiveElement, Style, Styled, TestLayoutNode, compute_test_layout, div,
            px, size,
        };
        use crate::screens::timeline::{table_cell_shell, table_row_shell, table_shell};

        // Refine a GPUI Div/Stateful<Div>'s StyleRefinement onto Style::default(), matching GPUI's layout path.
        fn style_of(mut el: impl Styled) -> Style {
            let mut s = Style::default();
            s.refine(el.style());
            s
        }

        // Realistic wrapped-text leaf measure callback matching GPUI TextLayout::layout wrapping.
        fn wrapped_text(tag: Option<&str>, text_len_chars: usize, char_w: f32, line_h: f32) -> TestLayoutNode {
            let natural_w = text_len_chars as f32 * char_w;
            TestLayoutNode::Leaf {
                tag: tag.map(str::to_string),
                style: Style::default(),
                measure: Box::new(move |known: Size<Option<Pixels>>, avail: Size<AvailableSpace>| {
                    let wrap_w = known.width.or(match avail.width {
                        AvailableSpace::Definite(w) => Some(w),
                        AvailableSpace::MinContent => Some(px(char_w * 8.)),
                        AvailableSpace::MaxContent => None,
                    });
                    match wrap_w {
                        Some(w) if f32::from(w) > 0. => {
                            let w_f = f32::from(w);
                            let lines = (natural_w / w_f).ceil().max(1.);
                            let used_w = if lines <= 1. { natural_w.min(w_f) } else { w_f };
                            size(px(used_w.ceil()), px(lines * line_h))
                        }
                        _ => size(px(natural_w.ceil()), px(line_h)),
                    }
                }),
            }
        }

        fn build_table_node(cols: usize, rows: usize) -> TestLayoutNode {
            let mut row_nodes = Vec::with_capacity(rows + 1);
            for r in 0..=rows {
                let mut cell_nodes = Vec::with_capacity(cols);
                for c in 0..cols {
                    let chars = if r == 0 {
                        12
                    } else if c == 0 {
                        2
                    } else if c + 1 == cols {
                        220 // long wrapped description column like the bug report
                    } else {
                        44 // wrapped title / branch column
                    };
                    cell_nodes.push(TestLayoutNode::Container {
                        tag: None,
                        style: style_of(table_cell_shell()),
                        children: vec![wrapped_text(None, chars, 7.2, 18.0)],
                    });
                }
                row_nodes.push(TestLayoutNode::Container {
                    tag: None,
                    style: style_of(table_row_shell(true, cols)),
                    children: cell_nodes,
                });
            }
            TestLayoutNode::Container {
                tag: Some("table".into()),
                style: style_of(table_shell(true, "m0-0")),
                children: row_nodes,
            }
        }

        fn build_table_message_row(cols: usize, rows: usize, with_start_cap: bool, buggy_flex_col: bool) -> TestLayoutNode {
            let assistant_col = TestLayoutNode::Container {
                tag: Some("msg0-col".into()),
                style: style_of(div().w_full().py_2().flex().flex_col().gap_2()),
                children: vec![
                    TestLayoutNode::Container {
                        tag: Some("msg0-top".into()),
                        style: style_of(div().w_full().h(px(1.))),
                        children: vec![],
                    },
                    build_table_node(cols, rows),
                    wrapped_text(Some("msg0-after-table"), 48, 7.5, 20.0),
                    TestLayoutNode::Container {
                        tag: Some("msg0-foot".into()),
                        style: style_of(div().w_full().h(px(1.))),
                        children: vec![],
                    },
                ],
            };
            let inner = TestLayoutNode::Container {
                tag: Some("row-shell".into()),
                style: style_of(super::timeline_row_shell(false, true)),
                children: vec![assistant_col],
            };
            let cap = with_start_cap.then(|| TestLayoutNode::Container {
                tag: Some("start-cap".into()),
                style: style_of(div().w_full().pt_2().pb_3().flex().justify_center()),
                children: vec![TestLayoutNode::Container {
                    tag: None,
                    style: style_of(div().px_3().py_1().border_1()),
                    children: vec![wrapped_text(None, 19, 6.5, 16.0)],
                }],
            });
            if buggy_flex_col {
                let mut kids = Vec::new();
                if let Some(c) = cap { kids.push(c); }
                kids.push(inner);
                TestLayoutNode::Container {
                    tag: None,
                    style: style_of(div().w_full().flex().flex_col().items_center()),
                    children: kids,
                }
            } else {
                let centered = TestLayoutNode::Container {
                    tag: None,
                    style: style_of(super::timeline_center_shell()),
                    children: vec![inner],
                };
                match cap {
                    Some(c) => TestLayoutNode::Container {
                        tag: None,
                        style: style_of(div().w_full()),
                        children: vec![c, centered],
                    },
                    None => centered,
                }
            }
        }

        fn build_followup_row(tag: &str, chars: usize) -> TestLayoutNode {
            let body = TestLayoutNode::Container {
                tag: None,
                style: style_of(div().w_full().py_2().flex().flex_col().gap_2()),
                children: vec![
                    TestLayoutNode::Container {
                        tag: Some(format!("{tag}-top")),
                        style: style_of(div().w_full().h(px(1.))),
                        children: vec![],
                    },
                    wrapped_text(None, chars, 7.5, 20.0),
                    TestLayoutNode::Container {
                        tag: Some(format!("{tag}-foot")),
                        style: style_of(div().w_full().h(px(1.))),
                        children: vec![],
                    },
                ],
            };
            let inner = TestLayoutNode::Container {
                tag: None,
                style: style_of(super::timeline_row_shell(false, true)),
                children: vec![body],
            };
            TestLayoutNode::Container {
                tag: None,
                style: style_of(super::timeline_center_shell()),
                children: vec![inner],
            }
        }

        // Verify the production outer shell uses horizontal Row flex (not Column flex) so Taffy clamps max_w(930) first.
        let center_style = style_of(super::timeline_center_shell());
        assert_eq!(center_style.flex_direction, FlexDirection::Row, "timeline_center_shell must stay FlexDirection::Row");

        // 1. Regression guard across wide, medium, exact-930, and narrow viewports, with and without start_cap,
        //    and with both 4-column and wide 15-column tables.
        for &(vw, cols, with_cap) in &[
            (1600.0_f32, 4usize, false),
            (1600.0, 4, true),
            (1200.0, 4, false),
            (930.0, 4, false),
            (600.0, 4, false),
            (1600.0, 15, false),
            (600.0, 15, false),
        ] {
            let avail = size(AvailableSpace::Definite(px(vw)), AvailableSpace::MinContent);
            let (r0, m0) = compute_test_layout(build_table_message_row(cols, 8, with_cap, false), avail, px(16.));
            let (r1, m1) = compute_test_layout(build_followup_row("msg1", 90), avail, px(16.));
            let (r2, m2) = compute_test_layout(build_followup_row("msg2", 240), avail, px(16.));

            let msg0_foot_bot = m0["msg0-foot"].bounds.bottom();
            assert!(
                r0.bounds.size.height >= msg0_foot_bot - r0.bounds.top(),
                "vw={vw} cols={cols} cap={with_cap}: item0 reported height {:?} < painted foot bottom {:?}",
                r0.bounds.size.height,
                msg0_foot_bot - r0.bounds.top(),
            );
            if with_cap {
                let cap_bot = m0["start-cap"].bounds.bottom();
                let msg0_top = m0["msg0-top"].bounds.top();
                assert!(cap_bot <= msg0_top, "vw={vw}: start_cap bottom {cap_bot:?} overlapped row0 top {msg0_top:?}");
            }

            // Stack items sequentially exactly as gpui::List::prepaint_items does (item_origin.y += item.size.height).
            let y1 = r0.bounds.size.height;
            let y2 = y1 + r1.bounds.size.height;
            let msg1_top = y1 + m1["msg1-top"].bounds.top();
            let msg1_foot_bot = y1 + m1["msg1-foot"].bounds.bottom();
            let msg2_top = y2 + m2["msg2-top"].bounds.top();
            assert!(
                msg0_foot_bot <= msg1_top,
                "vw={vw} cols={cols} cap={with_cap}: msg0 foot ({msg0_foot_bot:?}) overlapped msg1 top ({msg1_top:?})"
            );
            assert!(
                msg1_foot_bot <= msg2_top,
                "vw={vw} cols={cols} cap={with_cap}: msg1 foot ({msg1_foot_bot:?}) overlapped msg2 top ({msg2_top:?})"
            );
        }

        // 2. Incoming card (max_w(720)) containing a tall 4-column table also has zero vertical bleed.
        {
            let avail = size(AvailableSpace::Definite(px(1600.)), AvailableSpace::MinContent);
            let body_col = TestLayoutNode::Container {
                tag: None,
                style: style_of(div().w_full().min_w_0().flex().flex_col().gap_2()),
                children: vec![
                    build_table_node(4, 8),
                    TestLayoutNode::Container {
                        tag: Some("inc-foot".into()),
                        style: style_of(div().w_full().h(px(1.))),
                        children: vec![],
                    },
                ],
            };
            let card = TestLayoutNode::Container {
                tag: None,
                style: style_of(super::incoming_card_shell(true)),
                children: vec![body_col],
            };
            let row = TestLayoutNode::Container {
                tag: None,
                style: style_of(div().w_full().py_2()),
                children: vec![card],
            };
            let inner = TestLayoutNode::Container {
                tag: None,
                style: style_of(super::timeline_row_shell(false, true)),
                children: vec![row],
            };
            let root = TestLayoutNode::Container {
                tag: None,
                style: style_of(super::timeline_center_shell()),
                children: vec![inner],
            };
            let (r, m) = compute_test_layout(root, avail, px(16.));
            assert!(
                r.bounds.size.height >= m["inc-foot"].bounds.bottom(),
                "incoming card table overflowed list item: root_h={:?} < inc_foot={:?}",
                r.bounds.size.height,
                m["inc-foot"].bounds.bottom(),
            );
        }

        // 3. Sensitivity check: the regressed `flex().flex_col().items_center()` wrapper DOES trigger
        //    the Taffy 0.9.0 height underestimation bug on wide viewports (> 930px), confirming this test catches it.
        {
            let avail = size(AvailableSpace::Definite(px(1600.)), AvailableSpace::MinContent);
            let (buggy_root, buggy_map) = compute_test_layout(build_table_message_row(4, 8, false, true), avail, px(16.));
            let overflow = buggy_map["msg0-foot"].bounds.bottom() - buggy_root.bounds.size.height;
            assert!(
                overflow > px(400.),
                "expected flex_col().items_center() counter-example to reproduce >400px Taffy overflow, got {overflow:?}"
            );
        }

        // 4. Scroll containers (#home, #sub-steps) using timeline_center_shell() + block max_w(930) report
        //    full content_size.height at 1600px viewport so bottom content stays reachable by scrolling.
        {
            let mut items = Vec::new();
            for _ in 0..20 {
                items.push(wrapped_text(None, 220, 7.5, 20.0));
            }
            items.push(TestLayoutNode::Container {
                tag: Some("scroll-end".into()),
                style: style_of(div().w_full().h(px(1.))),
                children: vec![],
            });
            let col = TestLayoutNode::Container {
                tag: None,
                style: style_of(div().w_full().flex().flex_col().gap_2()),
                children: items,
            };
            let shell = TestLayoutNode::Container {
                tag: None,
                style: style_of(div().w_full().min_w_0().max_w(px(930.)).px_4().pb_4()),
                children: vec![col],
            };
            let centered = TestLayoutNode::Container {
                tag: None,
                style: style_of(super::timeline_center_shell()),
                children: vec![shell],
            };
            let scroll = TestLayoutNode::Container {
                tag: None,
                style: style_of(div().id("sub-steps").size_full().overflow_y_scroll()),
                children: vec![centered],
            };
            let (r, m) = compute_test_layout(
                scroll,
                size(AvailableSpace::Definite(px(1600.)), AvailableSpace::Definite(px(400.))),
                px(16.),
            );
            assert!(
                r.content_size.height >= m["scroll-end"].bounds.bottom(),
                "scroll container content_size {:?} truncated before scroll-end {:?}",
                r.content_size.height,
                m["scroll-end"].bounds.bottom(),
            );
        }
    }
}

#[cfg(test)]
mod text_bounds {
    //! Exercise the production Div styles in GPUI's Taffy engine, including intrinsic passes.
    use super::*;
    use core::prelude::v1::test;

    fn node(name: &str, mut el: impl Styled, children: Vec<TestLayoutNode>) -> TestLayoutNode {
        let mut style = Style::default();
        style.refine(el.style());
        TestLayoutNode::Container { tag: Some(name.into()), style, children }
    }

    #[test]
    fn remaining_space_shrinks_without_overriding_explicit_minima() {
        for (mut el, width) in [(div().flex_1(), 0.), (div().flex_1().min_w(px(48.)), 48.), (div().min_w(px(48.)).flex_1(), 48.)] {
            let mut style = Style::default();
            style.refine(el.style());
            assert_eq!(style.min_size.width, Length::from(px(width)));
        }
    }

    // Like TextLayout, report the entire line for intrinsic sizes and wrap only at a
    // definite width. Fixed advances keep these tests independent of platform fonts.
    fn text(name: &str, value: &str) -> TestLayoutNode { sized_text(name, value, 13.) }
    /// `text` at a font size: a 7 px advance and an 18 px line at 13 px, in proportion at another.
    fn sized_text(name: &str, value: &str, font: f32) -> TestLayoutNode {
        let chars = value.chars().count() as f32;
        let (adv, line) = (7. * font / 13., 18. * font / 13.);
        TestLayoutNode::Leaf {
            tag: Some(name.into()), style: Style::default(),
            measure: Box::new(move |known, available| {
                let width = known.width.or(match available.width {
                    AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                });
                let columns = width.map_or(chars, |w| (f32::from(w) / adv).floor().max(1.));
                size(width.unwrap_or(px(chars * adv)).min(px(chars * adv)), px((chars / columns).ceil() * line))
            }),
        }
    }

    /// One line that ends in an ellipsis, as TextLayout measures it: whole for an intrinsic size, cut at a definite width, one line tall in both.
    fn cut_text(name: &str, value: &str, font: f32) -> TestLayoutNode {
        let (whole, line) = (value.chars().count() as f32 * 7. * font / 13., 18. * font / 13.);
        let mut style = Style::default();
        style.min_size.width = px(0.).into();
        TestLayoutNode::Leaf { tag: Some(name.into()), style, measure: Box::new(move |known, available| {
            let width = known.width.or(match available.width { AvailableSpace::Definite(w) => Some(w), _ => None });
            size(width.map_or(px(whole), |w| w.min(px(whole))), px(line))
        }) }
    }

    fn check(root: TestLayoutNode, width: f32, parent: &str, children: &[&str], wrapped: &str) {
        let (_, layout) = compute_test_layout(root, size(px(width).into(), AvailableSpace::MinContent), px(16.));
        let b = layout[parent].bounds;
        assert!(b.left() >= px(0.) && b.right() <= px(width), "{parent} at {width}: {b:?}");
        for name in children {
            let t = layout[*name].bounds;
            assert!(t.left() >= b.left() && t.right() <= b.right() && t.top() >= b.top() && t.bottom() <= b.bottom(),
                "{name} at {width}: {t:?} outside {parent} {b:?}");
        }
        assert!(layout[wrapped].bounds.size.height > px(18.), "{wrapped} did not wrap at {width}");
    }

    const FAILURE: &str = "Not sent: No AI provider connected yet. Open Settings → Accounts to connect Claude, Codex, Antigravity, or another provider.";

    #[test]
    fn failed_send_stays_inside_the_bubble() {
        for width in [899., 360., 220.] {
            for reason in [FAILURE, &"x".repeat(400)] {
                for message in ["aaa", &"long message ".repeat(20)] {
                    let wide = crate::screens::timeline::bubble_full_width(message, &Value::Null);
                    let actions = node("tools", message_actions(), ["Copy", "Retry", "Edit", "Dismiss"].into_iter()
                        .map(|label| node(label, div().px_2(), vec![text(&format!("{label}-text"), label)])).collect());
                    let footer = node("footer", bubble_footer().gap_3(), vec![actions,
                        node("status", flex_label(), vec![text("reason", reason)])]);
                    let bubble = node("bubble", bubble_frame(wide), vec![
                        node("body", div(), vec![text("message", message)]),
                        if wide { node("spacing", div().mt_1(), vec![footer]) } else { footer },
                    ]);
                    let row = div().w_full().py_2();
                    let bubble = if wide { bubble } else { node("column", snug_bubble_column(), vec![bubble]) };
                    check(node("row", row, vec![bubble]), width, "bubble",
                        &["reason", "status", "message", "footer", "tools", "Copy-text", "Retry-text", "Edit-text", "Dismiss-text"], "reason");
                }
            }
        }
    }

    /// A reply to a message ("In reply to: <first line>") with one short line: the bubble ends right under its footer, whatever the text size and the
    /// column's width. Its one-line quote is wider than the bubble's 640 px, so the bubble's min-content width and its final width are the same 640 px:
    /// Taffy's size cache answered the final height with the min-content one, where the footer's Copy, Reply, trash and time each had a row of their own.
    #[test]
    fn a_short_reply_hugs_its_content_at_every_text_size_and_width() {
        let mut bad = Vec::new();
        for pct in crate::local::text_sizes() {
            let k = pct as f32 / 100.;
            for width in [210., 283., 360., 480., 640., 641., 740., 898., 1280., 3840.] {
                for quote in ["ok", "Here is every change made to the board in this session and how far along each one of them is today:", &"q".repeat(900)] {
                    for body in ["which of these still waits for a decision?", "ok", "a\nb"] {
                        let line = |tag: &str, s: &str, n: f32| sized_text(tag, s, n * k);
                        let actions = node("tools", message_actions(), ["Copy", "Reply", "x"].into_iter()
                            .map(|l| node(l, div().px_1(), vec![line(&format!("{l}-t"), l, 11.)])).collect());
                        let footer = node("footer", bubble_footer().gap_3(), vec![
                            node("restore", flex_label().px_1(), vec![line("restore-t", "Restore to before this", 11.)]), actions,
                            node("status", flex_label(), vec![line("time", "00:38", 11.)])]);
                        let label = cut_text("quote-t", quote, 11. * k);
                        let bubble = node("bubble", bubble_frame(false), vec![
                            node("quote", bubble_quote(), vec![label]),
                            node("body", div().w_full().min_w_0(), vec![line("body-t", body, 13.)]),
                            node("foot", div().mt_1(), vec![footer])]);
                        let row = node("row", div().w_full().py_2(), vec![node("column", snug_bubble_column(), vec![bubble])]);
                        let list = node("center", timeline_center_shell(), vec![node("shell", timeline_row_shell(false, true), vec![row])]);
                        let (_, l) = compute_test_layout(list, size(px(width).into(), AvailableSpace::MinContent), px(16.));
                        let (b, foot) = (l["bubble"].bounds, l["footer"].bounds);
                        let last = ["restore", "tools", "status"].iter().map(|n| l[*n].bounds.bottom()).max().unwrap();
                        let void = b.bottom() - last - px(9.);   // py_2 and the border
                        if void > px(1.) || foot.bottom() > b.bottom() || b.left() < px(0.) || b.right() > px(width) {
                            bad.push(format!("{pct}% at {width} px, quote of {}: {void:?} empty under the footer, bubble {b:?}", quote.len()));
                        }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{} of the cases, first:\n{}", bad.len(), bad[..bad.len().min(12)].join("\n"));
    }

    /// The other half of the size cache's patch: a paragraph wider than its column's cap was given its one-line height, measured at its natural
    /// width, and ran out under the row.
    #[test]
    fn a_paragraph_in_a_capped_column_is_as_tall_as_its_lines() {
        for wrap in [false, true] { for n in [20, 60, 200] {
            let row = if wrap { div().w_full().flex().flex_wrap() } else { div().w_full().flex() };
            let column = node("column", div().flex().flex_col().items_end().max_w(px(200.)), vec![text("words", &"w".repeat(n))]);
            let (_, l) = compute_test_layout(node("row", row.items_center(), vec![column]), size(px(640.).into(), AvailableSpace::MinContent), px(16.));
            let lines = (n as f32 / (200f32 / 7.).floor()).ceil();
            assert_eq!(l["words"].bounds.size.height, px(lines * 18.), "{n} letters, wrap {wrap}");
            assert!(l["row"].bounds.size.height >= px(lines * 18.), "{n} letters, wrap {wrap}: the row is {:?}", l["row"].bounds.size.height);
        } }
    }

    #[test]
    fn compact_messages_fit_their_content_and_long_attachment_names_wrap() {
        for width in [899., 220.] {
            for file in ["notes.txt", &"file".repeat(80)] {
                let chip = node("chip", flex_label().px_2().py_1().border_1(), vec![text("filename", file)]);
                let files = node("files", div().flex().flex_wrap().gap_1(), vec![chip]);
                let frame = node("bubble", bubble_frame(false), vec![files]);
                let column = node("column", snug_bubble_column(), vec![frame]);
                let root = node("row", div().w_full(), vec![column]);
                let (_, layout) = compute_test_layout(root, size(px(width).into(), AvailableSpace::MinContent), px(16.));
                let bubble = layout["bubble"].bounds;
                let name = layout["filename"].bounds;
                assert_eq!(bubble.right(), px(width));
                assert!(bubble.left() >= px(0.) && name.left() > bubble.left() && name.right() < bubble.right());
                if file == "notes.txt" {
                    assert!(bubble.size.width < px(150.));
                } else {
                    assert!(name.size.height > px(18.) && name.bottom() < bubble.bottom());
                }
            }
        }
    }

    #[test]
    fn composer_banner_wraps_with_an_action() {
        for width in [360., 220.] {
            let banner = error_banner();
            check(node("banner", banner, vec![
                node("error", flex_label(), vec![text("reason", FAILURE)]),
                node("button", div().px_2().border_1(), vec![text("action", "Accounts")]),
            ]), width, "banner", &["reason", "action"], "reason");
        }
    }

    #[test]
    fn card_title_wraps_beside_an_icon() {
        for width in [220., 320., 640.] {
            let title = node("title", flex_label(), vec![text("label", &"provider".repeat(50))]);
            let icon = node("icon", div().flex_none().size(px(14.)), vec![]);
            let head = node("head", div().flex().items_center().gap_2(), vec![icon, title]);
            let body = node("body", div().flex_1().min_w_0().px_3().py_2().flex().flex_col().gap_1(), vec![
                head, node("description", div(), vec![text("detail", FAILURE)]),
            ]);
            check(node("card", div().w_full().flex().border_1(), vec![body]),
                width, "card", &["label", "detail", "icon"], "label");
        }
    }
}
