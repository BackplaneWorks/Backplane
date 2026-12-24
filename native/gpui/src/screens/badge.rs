//! A project's badge in the sidebar: its colour and icon as the hub names them (`project.css`, `project.icon`), and the editor the project menu opens
//! (`project.look`: every choice carries the `look-set` value it sends). The choices, the current mark and the writes are the hub's (present/badge.rs).
use crate::{art, hub::Command, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;

/// The icons the hub may name (its list, present/badge.rs); anything else is the folder.
const ICONS: [&str; 20] = ["folder", "circuit-board", "cpu", "zap", "radio", "box", "layers", "code", "terminal", "globe", "wrench", "flask-conical", "book", "star",
    "usb", "plug", "presentation", "gauge", "file-text", "image"];
/// The icon drawn for a name: itself when the client's icons.json has it, else the folder (a safety net: the build ships every listed icon).
pub fn drawable(n: &'static str, has: impl Fn(&str) -> bool) -> &'static str { if has(n) { n } else { "folder" } }
pub fn icon_name(n: &str) -> &'static str { ICONS.iter().copied().find(|i| *i == n).unwrap_or("folder") }
/// The status glyphs the hub may name on a row or a section head (present/sections.rs `glyph`, `section_glyph`); anything else is the circle.
const GLYPHS: [&str; 18] = ["circle", "circle-alert", "circle-x", "circle-pause", "circle-play", "circle-check", "user", "message-square", "radio", "clock",
    "layers", "bell", "archive", "pin", "history", "moon", "folder", "check"];
pub fn glyph_name(n: &str) -> &'static str { GLYPHS.iter().copied().find(|i| *i == n).unwrap_or("circle") }
/// "#rrggbb" as a colour; None for anything else.
pub fn parse_css(css: &str) -> Option<Rgba> {
    let h = css.strip_prefix('#').filter(|h| h.len() == 6)?;
    u32::from_str_radix(h, 16).ok().map(rgb)
}
/// The project's mark at a given pixel size: its icon in its colour (the theme's `ok` while the hub names none).
pub fn mark_sized(light: bool, project: &Value, size: f32) -> AnyElement {
    // a project named Backplane: the app's own logo (the hub's `backplane`, which no editor offers)
    if logo(project) { return div().size(px(size)).flex_shrink_0().child(art::logo(light, size, "badge-logo")).into_any_element() }
    // a name this client cannot draw (not in its list, or missing from its icons.json) is the folder: a project's mark is never blank
    art::icon(drawable(icon_name(project["icon"].as_str().unwrap_or("")), art::has_icon), size, parse_css(project["css"].as_str().unwrap_or("")).unwrap_or_else(|| theme::color(light, "ok")))
}
/// The project's mark: its icon in its colour (the theme's `ok` while the hub names none).
pub fn mark(light: bool, project: &Value) -> AnyElement { mark_sized(light, project, 14.) }
/// The editor's choices as (label, value, on, css).
pub fn choices(look: &Value, key: &str) -> Vec<(String, String, bool, String)> {
    look[key].as_array().into_iter().flatten().map(|c| (c["label"].as_str().unwrap_or("").to_string(), c["value"].as_str().unwrap_or("").to_string(), c["on"].as_bool().unwrap_or(false), c["css"].as_str().unwrap_or("").to_string())).collect()
}

/// Whether the hub named the logo for this project (present/badge.rs `SECRET`).
pub fn logo(project: &Value) -> bool { project["icon"] == "backplane" }
/// The editor's Pick again: its words and the project it is for, when the hub offers it.
pub fn again(look: &Value) -> Option<(String, String)> {
    let v = look["again"]["value"].as_str().filter(|v| !v.is_empty())?; Some((look["again"]["label"].as_str().unwrap_or("").to_string(), v.to_string()))
}
/// The editor under a project's header: the colours, then the icons, then Pick again.
pub fn editor(cx: &mut Context<Backplane>, light: bool, pid: &str, look: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut colors = div().flex().flex_wrap().gap_1();
    for (label, value, on, css) in choices(look, "colors") {
        let fill = parse_css(&css).unwrap_or_else(|| c("dim"));
        colors = colors.child(crate::ui::with_rect(div().id(SharedString::from(format!("look-color-{pid}-{label}"))), { let v = value.clone(); move || format!("look:{v}") }).size(px(18.)).bg(fill).cursor_pointer().border_2().border_color(if on { c("text") } else { fill })
            .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("look-set".into(), value.clone())); cx.notify(); })));
    }
    let mut icons = div().flex().flex_wrap().gap_1();
    for (label, value, on, _) in choices(look, "icons") {
        icons = icons.child(crate::ui::with_rect(div().id(SharedString::from(format!("look-icon-{pid}-{label}"))), { let v = value.clone(); move || format!("look:{v}") }).size(px(24.)).flex().items_center().justify_center().cursor_pointer().border_1()
            .border_color(if on { c("text") } else { c("line") }).hover(|s| s.bg(c("raise")))
            .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("look-set".into(), value.clone())); cx.notify(); }))
            .child(art::icon(drawable(icon_name(&label), art::has_icon), 14., c(if on { "text" } else { "dim" }))));
    }
    // Pick again: the hub's model chooses anew (the person's choice is cleared); the hub names the press (`again`)
    let again = again(look).map(|(label, value)| crate::ui::with_rect(div().id(SharedString::from(format!("look-again-{pid}"))), || "look:again".to_string()).px_2().h(crate::scale::tpx(22.)).flex().items_center()
        .text_size(crate::scale::tpx(12.)).text_color(c("dim")).cursor_pointer().border_1().border_color(c("line")).hover(|s| s.bg(c("raise")).text_color(c("text"))).child(crate::i18n::trs(&label))
        .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("look-again".into(), value.clone())); cx.notify(); })));
    div().id(SharedString::from(format!("look-{pid}"))).flex().flex_col().gap_2().px_3().py_2().border_b_1().border_color(c("line")).bg(c("panel")).child(colors).child(icons).children(again.map(|b| div().flex().child(b))).into_any_element()
}

/// A thread's machine marker as the hub gives it (`mark` {name, short, away}; none on this machine's threads): the text drawn (`short` on
/// a row, `name` in the header; an away machine's says so), its opacity (dimmer when away) and the hover text (the full name).
pub fn machine_text(mark: &Value, full: bool) -> Option<(String, f32, String)> {
    let name = mark["name"].as_str().filter(|n| !n.is_empty())?;
    let away = mark["away"].as_bool().unwrap_or(false);
    let t = if full { name } else { mark["short"].as_str().filter(|s| !s.is_empty()).unwrap_or(name) };
    Some((if away && full { crate::i18n::tf("gpui.badge.away", &[("name", t.into())]) } else { t.to_string() }, if away { 0.5 } else { 1.0 }, if away { crate::i18n::tf("gpui.badge.away", &[("name", name.into())]) } else { name.to_string() }))
}
/// The marker drawn: dim text, small, quieter than the state dots; the full name on hover. `id` makes the hover's element unique.
pub fn machine_mark(light: bool, mark: &Value, full: bool, id: &str) -> Option<AnyElement> {
    let (t, o, hover) = machine_text(mark, full)?;
    Some(div().id(SharedString::from(format!("mark-{id}"))).flex_shrink_0().max_w(px(if full { 200. } else { 140. })).overflow_hidden().text_ellipsis().whitespace_nowrap()
        .text_size(crate::scale::tpx(11.)).text_color(theme::color(light, "faint")).opacity(o).tooltip(crate::keys::tip(&hover, "", light)).child(t).into_any_element())
}
/// Where a project or thread is when it is another machine's, as the hub words it (`mark.label` "on desktop"; a project of this machine that
/// is also on others: its `also` "also on desktop"): the text, its opacity (dimmer when away) and the hover (the full name). None: this machine's, drawn as always.
pub fn place_text(mark: &Value, also: &str) -> Option<(String, f32, String)> {
    if mark["name"].as_str().map_or(true, str::is_empty) { return (!also.is_empty()).then(|| (crate::i18n::trs(also), 1.0, crate::i18n::trs(also))) }
    let (_, o, hover) = machine_text(mark, true)?;
    let l = mark["label"].as_str().filter(|l| !l.is_empty()).map_or_else(|| crate::i18n::tf("gpui.badge.on", &[("name", mark["short"].as_str().unwrap_or("").into())]), crate::i18n::trs);
    Some((if o < 1.0 { crate::i18n::tf("gpui.badge.away", &[("name", l.into())]) } else { l }, o, hover))
}
/// The one place mark: the link icon and the words, quiet (the `faint` text of either theme), the full name on hover. `id` keeps the hover unique.
pub fn place(light: bool, mark: &Value, also: &str, id: &str) -> Option<AnyElement> {
    let (t, o, hover) = place_text(mark, also)?;
    let col = theme::color(light, "dim");
    Some(div().id(SharedString::from(format!("place-{id}"))).flex_shrink_0().flex().items_center().gap(px(3.)).max_w(px(220.)).overflow_hidden().whitespace_nowrap()
        .text_size(crate::scale::tpx(11.)).text_color(col).opacity(o).tooltip(crate::keys::tip(&hover, "", light))
        .child(art::icon("link", 11., col)).child(div().overflow_hidden().text_ellipsis().child(t)).into_any_element())
}
/// The note under the composer of another machine's thread: where an agent sent from here runs (`mark.runs` "runs on desktop"). None for this machine's.
pub fn runs_text(mark: &Value) -> Option<String> {
    mark["name"].as_str().filter(|n| !n.is_empty())?;
    Some(mark["runs"].as_str().filter(|r| !r.is_empty()).map_or_else(|| crate::i18n::tf("gpui.badge.runs.on", &[("name", mark["short"].as_str().unwrap_or("").into())]), crate::i18n::trs))
}
/// A page header's source on another machine: "desktop: boards/x.kicad_pcb"; this machine's is just what it shows.
pub fn from_machine(mark: &Value, what: &str) -> String {
    /* i18n-ok: a machine and a path, not words */ match mark["short"].as_str().filter(|s| !s.is_empty() && !mark["name"].as_str().unwrap_or("").is_empty()) { Some(m) if what.is_empty() => m.to_string(), Some(m) => format!("{m}: {what}"), None => what.to_string() }
}
