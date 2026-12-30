//! The browser's chrome, shared by both Browser pages (the embedded Chromium and the hub-frame fallback): a collapsible tab strip, a toolbar with icon buttons
//! (back, forward, reload or stop) and an address field. Nobody presses a button to change who drives: the person's first input takes the page
//! over, and the hub gives it back to the agent once they leave it alone. Drawn only from the app's theme tokens, so light and dark match the rest of the window; the page decides
//! what each press does (`Act`).
use crate::{art, theme};
use gpui::{prelude::*, *};

pub struct TabView { pub id: String, pub title: String, pub url: String, pub active: bool }
#[derive(Clone, Debug, PartialEq)]
pub enum Act { Back, Forward, Reload, NewTab, Select(String), Close(String), FocusBar }
pub struct NavIn<'a> { pub light: bool, /** what the field shows: the address being typed while it has the focus, else the page's */ pub value: String,
    pub focused: bool, /** the person drives the page, not the agent */ pub taken: bool, pub have: bool, pub loading: bool, pub can_back: bool, pub can_forward: bool, pub bar_focus: &'a FocusHandle }

/// Keep the whole search in one query parameter, including plus signs and fragments.
pub fn search_url(query: &str) -> String {
    format!("https://www.google.com/search?q={}", super::downloads::pct(query))
}

/// The label of a tab: its title, else the address without its scheme, else "New tab".
pub fn tab_label(title: &str, url: &str) -> String {
    let t = title.trim(); if !t.is_empty() { return crate::streamer::shown(t).chars().take(24).collect() }
    let u = url.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/');
    if u.is_empty() || u == "about:blank" { crate::i18n::trs("New tab") } else { crate::streamer::shown(u).chars().take(24).collect() }
}

fn icon_button(light: bool, id: String, name: &'static str, on: bool) -> Stateful<Div> {
    let c = |n: &str| theme::color(light, n);
    div().id(SharedString::from(id)).w(px(28.)).h(px(28.)).flex().items_center().justify_center().flex_shrink_0().border_1().border_color(c("bg"))
        .child(art::icon(name, 16., c(if on { "text" } else { "faint" })))
        .when(on, |d| d.cursor_pointer().hover(|s| s.bg(c("raise")).border_color(c("line")))).when(!on, |d| d.opacity(0.6))
}

/// Emphasize the host, including the port. Leave other schemes intact.
/// Only the inactive label is shortened. Edits always use the original string.
fn display_address(value: &str) -> (String, &str) {
    let rest = if let Some(host) = value.strip_prefix("https://") { host }
        else if let Some(host) = value.strip_prefix("http://") { host }
        else { return (value.to_owned(), "") };
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    if authority.is_empty() { return (value.to_owned(), "") }
    let host = authority.rsplit('@').next().unwrap_or_default();
    if host.is_empty() { return (value.to_owned(), "") }
    let prefix = if value.starts_with("http://") { "http://" } else { "" };
    (format!("{prefix}{host}"), path)
}

/// A single page needs no persistent strip. A new tab count resets the disclosure.
fn tabs_open(count: usize, choice: Option<(usize, bool)>) -> bool {
    choice.filter(|(n, _)| *n == count).map_or(count > 1, |(_, open)| open)
}

fn toggle_tabs(state: &Entity<Option<(usize, bool)>>, count: usize, cx: &mut App) {
    state.update(cx, |choice, cx| {
        *choice = Some((count, !tabs_open(count, *choice)));
        cx.notify();
    });
}

pub fn render<T: 'static>(tools: &Entity<super::browser_tools::BrowserTools>, owner: Option<&WeakEntity<crate::Backplane>>, tabs: &[TabView], i: NavIn, window: &mut Window, cx: &mut Context<T>, on: fn(&mut T, Act, &mut Window, &mut Context<T>), key: fn(&mut T, &KeyDownEvent, &mut Window, &mut Context<T>)) -> (AnyElement, AnyElement) {
    let count = tabs.len();
    let state = window.use_keyed_state(("browser-tab-disclosure", cx.entity_id()), cx, |_, _| None::<(usize, bool)>);
    if state.read(cx).is_some_and(|(previous, _)| previous != count) {
        state.update(cx, |choice, _| *choice = None);
    }
    let open = tabs_open(count, *state.read(cx));
    let c = |name| theme::color(i.light, name);
    let mouse = state.clone();
    let tip = format!("{} ({count})", crate::i18n::trs("Tabs")); // i18n-ok: localized label plus numeric count
    let ink = c(if open { "accent" } else { "dim" });
    let toggle = div().id("br-tabs").size(crate::scale::tpx(24.)).flex_none().flex().items_center().justify_center()
        .cursor_pointer().focusable().tab_stop(true).focus(|s| s.bg(c("raise"))).hover(|s| s.bg(c("raise")))
        .tooltip(crate::keys::tip(&tip, "", i.light))
        .child(div().w(px(15.)).h(px(13.)).border_1().border_color(ink)
            .child(div().h(px(4.)).border_b_1().border_color(ink)
                .child(div().w(px(6.)).h_full().bg(ink))))
        .on_click(move |_, _, cx| toggle_tabs(&mouse, count, cx))
        .on_key_down(move |e, w, cx| {
            if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                w.prevent_default();
                cx.stop_propagation();
                toggle_tabs(&state, count, cx);
            }
        });
    let field = div().w_full().min_w_0().flex().items_center().gap_px().child(address(&i, cx, on, key)).when(count > 0, |d| d.child(toggle)).child(tools.update(cx, |t,cx|t.buttons(i.light,cx))).into_any_element();
    let who = (i.have && !tools.read(cx).teaching()).then(|| driver(i.light, i.taken));
    let header = if let Some(owner) = owner.and_then(|o| o.upgrade()) {
        owner.update(cx, |app, cx| {
            use crate::screens::pane_header::{button, content, Press};
            let mut tools: Vec<_> = nav_tools(i.have, i.can_back, i.can_forward, i.loading).into_iter().map(|nav| {
                let mut tool = button(cx, nav.id, nav.label, Press::Browser(nav.action));
                tool.icon = nav.icon;
                tool.enabled = nav.enabled;
                tool
            }).collect();
            tools.insert(3, content("br-url", crate::i18n::trs("Search or enter address"), field));
            // The strip has its own +. Keep the same action within reach when collapsed.
            if i.have && !open {
                let mut new_tab = button(cx, "br-new", crate::i18n::trs("New tab"), Press::Browser(Act::NewTab));
                new_tab.icon = Some("plus");
                tools.insert(4, new_tab);
            }
            if let Some((label, dot)) = who { tools.push(content("br-who", label, dot)); }
            crate::screens::viewer::browser_header(app, cx, i.light, tools)
        })
    } else {
        // Bot pages have no viewer header, but use the same field and disclosure.
        navigation(&i, field, who.map(|w| w.1), cx, on)
    };
    let strip = if open { tab_strip(i.light, tabs, cx, on) } else { div().h_0().into_any_element() };
    (header, strip)
}

pub fn tab_strip<T: 'static>(light: bool, tabs: &[TabView], cx: &mut Context<T>, on: fn(&mut T, Act, &mut Window, &mut Context<T>)) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut strip = div().id("br-tab-strip").min_w_0().flex_1().overflow_x_scroll().h(crate::scale::tpx(28.)).flex().flex_row().items_end().bg(c("panel")).border_b_1().border_color(c("line")).text_size(crate::scale::tpx(12.)).px_1().gap_px();
    for t in tabs {
        let (sel, close, active) = (t.id.clone(), t.id.clone(), t.active);
        strip = strip.child(div().h(crate::scale::tpx(28.)).min_w(px(96.)).max_w(px(200.)).flex().flex_row().items_center().gap_1().pl_3().pr_1()
            .border_1().border_b_0().border_color(c(if active { "line" } else { "panel" })).bg(c(if active { "bg" } else { "panel" })).text_color(c(if active { "text" } else { "dim" }))
            .child(div().id(SharedString::from(format!("btab-{}", t.id))).flex_1().h_full().flex().items_center().min_w_0().cursor_pointer().overflow_hidden().whitespace_nowrap().text_ellipsis().tooltip(crate::keys::tip(&t.title, "", light)).child(tab_label(&t.title, &t.url))
                .on_click(cx.listener(move |this, _, w, cx| on(this, Act::Select(sel.clone()), w, cx))))
            .child(div().id(SharedString::from(format!("btabx-{}", t.id))).tooltip(crate::keys::tip(&crate::i18n::trs("Close"), "", light)).w(px(20.)).h(px(20.)).flex().items_center().justify_center().cursor_pointer().hover(|s| s.bg(c("raise"))).child(art::icon("x", 12., c("dim")))
                .on_click(cx.listener(move |this, _, w, cx| on(this, Act::Close(close.clone()), w, cx)))));
    }
    div().flex().items_center().flex_none().bg(c("panel")).child(strip).child(div().id("br-new").flex_none().tooltip(crate::keys::tip(&crate::i18n::trs("New tab"), "", light)).w(px(28.)).h(px(28.)).flex().items_center().justify_center().cursor_pointer().hover(|s| s.bg(c("raise"))).child(art::icon("plus", 14., c("text")))
        .on_click(cx.listener(move |this, _, w, cx| on(this, Act::NewTab, w, cx)))).into_any_element()
}

pub fn nav_tools(have: bool, back: bool, forward: bool, loading: bool) -> Vec<crate::pane_tool::PaneTool<Act>> {
    use crate::{i18n::trs, pane_tool::PaneTool};
    let mut tools = Vec::new();
    for (id, label, icon, enabled, action) in [
        ("br-back", trs("Back"), "chevron-left", have && back, Act::Back),
        ("br-fwd", trs("Forward"), "chevron-right", have && forward, Act::Forward),
        ("br-reload", if loading { trs("Stop") } else { trs("Reload") }, if loading { "x" } else { "undo" }, have, Act::Reload),
    ] {
        let mut tool = PaneTool::new(id, label, action);
        tool.icon = Some(icon);
        tool.enabled = enabled;
        tools.push(tool);
    }
    tools
}

/// Who drives the page, to look at and not to press: a dot, filled while the person does. Its label is its tip.
fn driver(light: bool, person: bool) -> (String, AnyElement) {
    let c = |n: &str| theme::color(light, n);
    let label = crate::i18n::t(if person { "teach.youhave" } else { "model.col.agent" });
    let dot = div().id("br-who").w(px(24.)).h(crate::scale::tpx(24.)).flex_none().flex().items_center().justify_center().tooltip(crate::keys::tip(&label, "", light))
        .child(div().size(px(7.)).rounded_full().border_1().border_color(c(if person { "accent" } else { "dim" })).when(person, |d| d.bg(c("accent"))));
    (label, dot.into_any_element())
}

fn navigation<T: 'static>(i: &NavIn, field: AnyElement, who: Option<AnyElement>, cx: &mut Context<T>, on: fn(&mut T, Act, &mut Window, &mut Context<T>)) -> AnyElement {
    let light = i.light; let c = |n: &str| theme::color(light, n);
    let mut bar = div().h(crate::scale::tpx(40.)).flex().flex_row().items_center().gap_1().px_2().bg(c("bg")).border_b_1().border_color(c("line"));
    for tool in nav_tools(i.have, i.can_back, i.can_forward, i.loading) {
        if let Some(icon) = tool.icon {
            bar = bar.child(icon_button(light, tool.id, icon, tool.enabled)
                .tooltip(crate::keys::tip(&tool.label, "", light))
                .when(tool.enabled, |d| d.on_click(cx.listener(move |this, _, w, cx| on(this, tool.action.clone(), w, cx)))));
        }
    }
    bar.child(div().flex_1().min_w_0().child(field)).children(who).into_any_element()
}

/// Prefer whole labels, then shorten an unusually long label from the left.
/// Never present the shortened address as the actual input value.
fn fit_host(host: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(host) { return host.to_owned() }
    for (start, _) in host.match_indices('.') {
        let suffix = &host[start + 1..];
        if !suffix.contains('.') { break }
        let shown = format!("…{suffix}");
        if fits(&shown) { return shown }
    }
    let mut start = host.len();
    for (index, _) in host.char_indices().rev() {
        if !fits(&format!("…{}", &host[index..])) { break }
        start = index;
    }
    format!("…{}", &host[start..])
}

fn address<T: 'static>(i: &NavIn, cx: &Context<T>, on: fn(&mut T, Act, &mut Window, &mut Context<T>), key: fn(&mut T, &KeyDownEvent, &mut Window, &mut Context<T>)) -> AnyElement {
    let c = |n: &str| theme::color(i.light, n);
    let border = if i.focused { c("accent") } else { c("line") };
    let label = div().min_w_0().whitespace_nowrap().overflow_hidden();
    let safe = crate::streamer::shown(&i.value);
    let shown = if i.value.is_empty() {
        label.text_ellipsis().text_color(c("dim")).child(crate::i18n::trs("Search or enter address"))
    } else if i.focused {
        label.flex().justify_end().text_color(c("text")).child(div().flex_none().child(format!("{}▏", safe)))
    } else {
        let (host, path) = display_address(&safe);
        let path = path.to_owned();
        let https = i.value.starts_with("https://");
        let light = i.light;
        label.size_full().child(canvas(move |bounds, w, cx| {
            let width = bounds.size.width;
            let size = crate::scale::tpx(if width < crate::scale::tpx(145.) { 11. } else { 12. });
            let mut font = art::mono_font();
            font.weight = FontWeight::BOLD;
            let measure = |s: &str| {
                let mut run = w.text_style().to_run(s.len());
                run.font = font.clone();
                w.text_system().shape_line(s.to_owned().into(), size, &[run], None).width
            };
            let icon = https && (width >= crate::scale::tpx(145.) || measure(&host) + px(17.) <= width);
            let room = if icon { width - px(17.) } else { width };
            let shown = fit_host(&host, |s| measure(s) <= room);
            let path = if shown == host { path } else { String::new() };
            let mut row = div().size_full().flex().items_center().text_size(size).whitespace_nowrap()
                .when(icon, |d| d.child(div().flex_none().w(px(17.)).child(art::icon("globe", 13., theme::color(light, "dim")))))
                .child(div().flex_none().font(font).text_color(theme::color(light, "text")).child(shown))
                .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().text_size(crate::scale::tpx(12.)).text_color(theme::color(light, "dim")).child(path))
                .into_any_element();
            row.prepaint_as_root(bounds.origin, gpui::size(width.into(), bounds.size.height.into()), w, cx);
            row
        }, |_, mut row, w, cx| row.paint(w, cx)).size_full())
    };
    crate::ui::with_rect(div().id("br-url"), || "ui:BrowserAddress".to_string()).flex_1().min_w_0().overflow_hidden().tooltip(crate::keys::tip_raw(&safe, "", i.light)).h(crate::scale::tpx(28.)).px_1().flex().flex_row().items_center().gap_1().text_size(crate::scale::tpx(12.)).bg(c("panel")).border_1().border_color(border)
            .when(i.loading, |d| d.border_b_2().border_color(c("accent")))
            .track_focus(i.bar_focus).key_context("BrowserBar Viewer").cursor_text()
            .on_key_down(cx.listener(move |this, e, w, cx| key(this, e, w, cx)))
            .on_click(cx.listener(move |this, _, w, cx| on(this, Act::FocusBar, w, cx)))
            .child(shown).into_any_element()
}

#[cfg(test)]
mod tests {
    #[test] fn address_search_keeps_every_word() {
        assert_eq!(super::search_url("C++ & C#"), "https://www.google.com/search?q=C%2B%2B%20%26%20C%23");
    }
    
    #[test] fn address_keeps_http_and_separates_authority_from_path() {
        use super::display_address;
        assert_eq!(display_address("https://parts.example.org/a?q=✓"), ("parts.example.org".to_owned(), "/a?q=✓"));
        assert_eq!(display_address("http://localhost:4000?q"), ("http://localhost:4000".to_owned(), "?q"));
        assert_eq!(display_address("https://user@example.org/"), ("example.org".to_owned(), "/"));
        assert_eq!(display_address("about:blank"), ("about:blank".to_owned(), ""));
    }
    #[test] fn the_toolbar_has_no_button_for_who_drives() {
        let tools = super::nav_tools(true, true, true, false);
        assert_eq!(tools.iter().map(|t| t.id.to_string()).collect::<Vec<_>>(), ["br-back", "br-fwd", "br-reload"]);
        assert!(tools.iter().all(|t| t.icon.is_some()));
    }
}
