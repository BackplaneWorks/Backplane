//! The browser's chrome, shared by both Browser pages (the embedded Chromium and the hub-frame fallback): a collapsible tab strip, a toolbar with icon buttons
//! (back, forward, reload or stop), an address field and "Hand back". Drawn only from the app's theme tokens, so light and dark match the rest of the window; the page decides
//! what each press does (`Act`).
use crate::{art, theme};
use gpui::{prelude::*, *};

pub struct TabView { pub id: String, pub title: String, pub url: String, pub active: bool }
#[derive(Clone, Debug, PartialEq)]
pub enum Act { Back, Forward, Reload, NewTab, Select(String), Close(String), FocusBar, TakeOver, HandBack }
pub struct NavIn<'a> { pub light: bool, /** what the field shows: the address being typed while it has the focus, else the page's */ pub value: String,
    pub focused: bool, pub taken: bool, pub have: bool, pub loading: bool, pub can_back: bool, pub can_forward: bool, pub bar_focus: &'a FocusHandle }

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
    let teaching = tools.read(cx).teaching();
    let header = if let Some(owner) = owner.and_then(|o| o.upgrade()) {
        owner.update(cx, |app, cx| {
            use crate::screens::pane_header::{button, content, Press};
            let mut tools: Vec<_> = nav_tools(i.have, i.can_back, i.can_forward, i.loading, i.taken).into_iter().filter(|nav| !teaching || nav.icon.is_some()).map(|nav| {
                let hand_back = matches!(nav.action, Act::HandBack);
                let mut tool = button(cx, nav.id, nav.label, Press::Browser(nav.action));
                tool.icon = nav.icon;
                tool.enabled = nav.enabled;
                tool.active = hand_back;
                tool
            }).collect();
            tools.insert(3, content("br-url", crate::i18n::trs("Search or enter address"), field));
            // The strip has its own +. Keep the same action within reach when collapsed.
            if i.have && !open {
                let mut new_tab = button(cx, "br-new", crate::i18n::trs("New tab"), Press::Browser(Act::NewTab));
                new_tab.icon = Some("plus");
                tools.insert(4, new_tab);
            }
            crate::screens::viewer::browser_header(app, cx, i.light, tools)
        })
    } else {
        // Bot pages have no viewer header, but use the same field and disclosure.
        navigation(&i, field, teaching, cx, on)
    };
    let strip = if open { tab_strip(i.light, tabs, cx, on) } else { div().h_0().into_any_element() };
    (header, strip)
}

pub fn tab_strip<T: 'static>(light: bool, tabs: &[TabView], cx: &mut Context<T>, on: fn(&mut T, Act, &mut Window, &mut Context<T>)) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut strip = div().id("br-tab-strip").min_w_0().flex_1().overflow_x_scroll().h(crate::scale::tpx(28.)).flex().flex_row().items_end().bg(c("panel")).border_b_1().border_color(c("line")).text_size(crate::scale::tpx(12.)).px_1().gap_px();
    for (n, t) in tabs.iter().enumerate() {
        let (sel, close, active) = (t.id.clone(), t.id.clone(), t.active);
        strip = strip.child(div().h(crate::scale::tpx(28.)).min_w(px(96.)).max_w(px(200.)).flex().flex_row().items_center().gap_1().pl_3().pr_1()
            .border_1().border_b_0().border_color(c(if active { "line" } else { "panel" })).bg(c(if active { "bg" } else { "panel" })).text_color(c(if active { "text" } else { "dim" }))
            .child(div().id(("btab", n)).flex_1().h_full().flex().items_center().min_w_0().cursor_pointer().overflow_hidden().whitespace_nowrap().text_ellipsis().tooltip(crate::keys::tip(&t.title, "", light)).child(tab_label(&t.title, &t.url))
                .on_click(cx.listener(move |this, _, w, cx| on(this, Act::Select(sel.clone()), w, cx))))
            .child(div().id(("btabx", n)).tooltip(crate::keys::tip(&crate::i18n::trs("Close"), "", light)).w(px(20.)).h(px(20.)).flex().items_center().justify_center().cursor_pointer().hover(|s| s.bg(c("raise"))).child(art::icon("x", 12., c("dim")))
                .on_click(cx.listener(move |this, _, w, cx| on(this, Act::Close(close.clone()), w, cx)))));
    }
    div().flex().items_center().flex_none().bg(c("panel")).child(strip).child(div().id("br-new").flex_none().tooltip(crate::keys::tip(&crate::i18n::trs("New tab"), "", light)).w(px(28.)).h(px(28.)).flex().items_center().justify_center().cursor_pointer().hover(|s| s.bg(c("raise"))).child(art::icon("plus", 14., c("text")))
        .on_click(cx.listener(move |this, _, w, cx| on(this, Act::NewTab, w, cx)))).into_any_element()
}

pub fn nav_tools(have: bool, back: bool, forward: bool, loading: bool, taken: bool) -> Vec<crate::pane_tool::PaneTool<Act>> {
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
    if taken { tools.push(PaneTool::new("br-hand", trs("Hand back"), Act::HandBack)); }
    else if have { tools.push(PaneTool::new("br-take", trs("Take over"), Act::TakeOver)); }
    tools
}

fn navigation<T: 'static>(i: &NavIn, field: AnyElement, teaching: bool, cx: &mut Context<T>, on: fn(&mut T, Act, &mut Window, &mut Context<T>)) -> AnyElement {
    let light = i.light; let c = |n: &str| theme::color(light, n);
    let mut bar = div().h(crate::scale::tpx(40.)).flex().flex_row().items_center().gap_1().px_2().bg(c("bg")).border_b_1().border_color(c("line"));
    let mut handoff = None;
    for tool in nav_tools(i.have, i.can_back, i.can_forward, i.loading, i.taken) {
        if let Some(icon) = tool.icon {
            bar = bar.child(icon_button(light, tool.id, icon, tool.enabled)
                .tooltip(crate::keys::tip(&tool.label, "", light))
                .when(tool.enabled, |d| d.on_click(cx.listener(move |this, _, w, cx| on(this, tool.action.clone(), w, cx)))));
        } else if !teaching { handoff = Some(tool); }
    }
    let bar = bar
        .child(div().flex_1().min_w_0().child(field))
        .when_some(handoff, |d, tool| d.child(div().id(SharedString::from(tool.id)).h(crate::scale::tpx(28.)).px_3().flex().items_center().cursor_pointer().bg(c("accent")).text_color(c("on-accent")).text_size(crate::scale::tpx(12.)).child(tool.label)
            .on_click(cx.listener(move |this, _, w, cx| on(this, tool.action.clone(), w, cx)))));
    bar.into_any_element()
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
            .track_focus(i.bar_focus).key_context("BrowserBar").key_context("Viewer").cursor_text()
            .on_key_down(cx.listener(move |this, e, w, cx| key(this, e, w, cx)))
            .on_click(cx.listener(move |this, _, w, cx| on(this, Act::FocusBar, w, cx)))
            .child(shown).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::tab_label;
    #[test] fn tabs_follow_count_until_the_person_chooses() {
        use super::tabs_open;
        assert!(!tabs_open(1, None));
        assert!(tabs_open(1, Some((1, true))));
        assert!(tabs_open(2, Some((1, false))));
        assert!(!tabs_open(2, Some((2, false))));
        assert!(!tabs_open(1, Some((2, true))));
    }
    #[test] fn compact_address_keeps_suffix_and_port() {
        for (host, width, shown) in [("parts.example.org", 12, "…example.org"),
            ("api.example.co.uk:443", 18, "…example.co.uk:443"), ("localhost:5000", 20, "localhost:5000"),
            ("測試.example", 8, "…example")] {
            assert_eq!(super::fit_host(host, |s| s.chars().count() <= width), shown);
        }
    }
    #[test] fn address_keeps_http_and_separates_authority_from_path() {
        use super::display_address;
        assert_eq!(display_address("https://parts.example.org/a?q=✓"), ("parts.example.org".to_owned(), "/a?q=✓"));
        assert_eq!(display_address("http://localhost:4000?q"), ("http://localhost:4000".to_owned(), "?q"));
        assert_eq!(display_address("https://user@example.org/"), ("example.org".to_owned(), "/"));
        assert_eq!(display_address("about:blank"), ("about:blank".to_owned(), ""));
        assert_eq!(super::nav_tools(true, false, false, false, false)[3].action, super::Act::TakeOver);
    }
    #[test] fn browser_tools_describe_the_same_actions_as_the_navigation_row() {
        use super::{nav_tools, Act};
        let tools = nav_tools(true, true, false, true, true);
        let expected = [("br-back","Back",true,Act::Back), ("br-fwd","Forward",false,Act::Forward),
            ("br-reload","Stop",true,Act::Reload), ("br-hand","Hand back",true,Act::HandBack)];
        assert_eq!(tools.len(), expected.len());
        for (tool,(id,label,enabled,action)) in tools.iter().zip(expected) {
            assert_eq!((&*tool.id,&tool.label,tool.enabled,tool.active,&tool.action),
                (id,&crate::i18n::trs(label),enabled,false,&action));
        }
        let idle = nav_tools(false, true, true, false, false);
        assert_eq!(idle.len(), 3);
        assert!(idle.iter().all(|tool| !tool.enabled));
        assert_eq!(idle[2].label, crate::i18n::trs("Reload"));
    }
    #[test] fn a_tab_is_named_by_its_title_then_its_address_then_new_tab() {
        assert_eq!(tab_label("Orders", "http://x/"), "Orders"); assert_eq!(tab_label("", "https://example.com/a/"), "example.com/a"); assert_eq!(tab_label("", "about:blank"), "New tab"); assert_eq!(tab_label(" ", ""), "New tab");
    }
}
