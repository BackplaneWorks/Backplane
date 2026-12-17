//! Mailroom push notification cards in the Uberbot (Bub) chat timeline.
//! Drawn from the hub's `entry["push"]` payload (`{urgent, acked, items: [{kind, badge, tone, title, titleBlocks, previewBlocks, bodyBlocks, nextBlocks,
//! source, links, checks, at}]}`, native/host/src/present/mailpush.rs). The hub says every word: a card's Markdown arrives as the blocks a reply's
//! does and is drawn by the same code (bold, code, links that open), and a one-line row shows the hub's plain `title`, so no mark is ever drawn raw.
//! A card is the conversation's width, a hairline box on the panel colour: a small square and a word say what it is, its links are quiet pills,
//! Copy and Reply show under the pointer, and a card that was read folds to one line.
use crate::screens::timeline::{self, ParseCache, Reg};
use crate::{art, i18n::{t, tf}, string, theme, ui::ic, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

/// Entry ids whose push notification details/stack are expanded by the user.
static EXPANDED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

pub fn is_expanded(key: &str) -> bool {
    EXPANDED.lock().unwrap().contains(key)
}

pub fn toggle_expanded(key: &str) -> bool {
    let mut set = EXPANDED.lock().unwrap();
    if set.contains(key) {
        set.remove(key);
        false
    } else {
        set.insert(key.to_string());
        true
    }
}

/// Map hub tone name (`warn`, `ok`, `accent`, `bad`, `dim`) to theme color token.
pub fn tone_token(tone: &str) -> &'static str {
    match tone {
        "warn" => "warn",
        "ok" => "ok",
        "accent" => "accent",
        "bad" => "bad",
        _ => "dim",
    }
}

/// A card's buttons as the hub lists them (`links`: what it is about, then the pull requests and threads its words link); an older hub's one
/// (`refLabel`, `refUrl`).
pub fn links_of(item: &Value) -> Vec<(String, String)> {
    let listed: Vec<(String, String)> = item["links"].as_array().into_iter().flatten().map(|l| (string(l, "label"), string(l, "url"))).filter(|(l, u)| !l.is_empty() && !u.is_empty()).collect();
    if !listed.is_empty() { return listed }
    let (l, u) = (string(item, "refLabel"), string(item, "refUrl"));
    if l.is_empty() || u.is_empty() { Vec::new() } else { vec![(l, u)] }
}

/// A card's button as a link of the timeline, so a press on it goes where a link in a message goes (screens/linkroute.rs `route`): a web address
/// (a pull request, a release) to the system browser, a `backplane://` one (a thread, a room) to the hub, a path or `file://` to its viewer. The
/// hub's `link-open` knows only its own addresses: a pull request sent there answered "That link does not open here."
pub fn link_of(url: &str) -> crate::screens::md::Link {
    let u = url.trim();
    let path = u.starts_with('/') || u.starts_with("~/") || (u.len() > 2 && u.as_bytes()[1] == b':' && u.as_bytes()[0].is_ascii_alphabetic());
    crate::screens::md::Link { href: u.to_string(), file: path && crate::screens::linkroute::share_name(u).is_none() }
}

fn short_stamp(stamp: &str) -> String {
    let s = stamp.trim();
    if s.is_empty() {
        return String::new();
    }
    // Strip verbose "Finished " prefix on push notifications so only the crisp clock remains.
    let s = s.strip_prefix("Finished ").unwrap_or(s);
    s.split(" · ").next().unwrap_or(s).trim().to_string()
}

/// What a card's Markdown is drawn with: the timeline's selection registry, its parse cache and its pictures (as a reply's blocks are).
pub struct Rich<'a> {
    pub reg: &'a Reg,
    pub parsed: &'a mut ParseCache,
    pub images: &'a crate::screens::images::Images,
    pub target: Option<&'a crate::screens::attach::Target>,
}

/// One Markdown field of an item (`titleBlocks` beside `titleMd`…) as the reply's renderer draws it; the plain words when the hub sent no blocks.
fn rich(cx: &mut Context<Backplane>, light: bool, r: &mut Rich, key: &str, item: &Value, field: &str, plain: &str) -> Div {
    let col = div().w_full().min_w_0().flex().flex_col().gap_1();
    match item[format!("{field}Blocks")].as_array() {
        Some(b) if !b.is_empty() => {
            let parsed = r.parsed.get(key, item[format!("{field}Md")].as_str().unwrap_or(plain), b);
            col.children(timeline::chat_blocks(cx, r.reg, light, &parsed, key, r.images, r.target))
        }
        _ => col.child(timeline::line_text(r.reg, light, plain.to_string(), "")),
    }
}

// Wrap between actions. Only a link wider than the row needs to shorten its label.
fn actions_frame() -> Div { crate::ui::action_row().w_full().gap(px(6.)) }

fn pill_frame() -> Div {
    div().flex_none().min_w_0().max_w_full().flex().items_center().gap(px(5.)).px(px(7.)).py(px(2.)).border_1()
}

fn link_icon() -> Div { div().flex_none().size(px(10.)) }

/// A link of a card: a quiet pill (a hairline, the words, the arrow that says it leaves), in the accent for the one a person must act on.
fn pill(cx: &mut Context<Backplane>, light: bool, elem_id: String, label: String, url: String, primary: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let tok = if primary { "accent" } else { "dim" };
    pill_frame()
        .id(SharedString::from(elem_id))
        .border_color(if primary { c("accent") } else { c("line") })
        .bg(c("bg"))
        .font(art::mono_font())
        .text_size(crate::scale::tpx(11.))
        .text_color(c(if primary { "accent" } else { "text" }))
        .cursor_pointer()
        .hover(|s| s.border_color(c("accent")).text_color(c("accent")))
        .child(crate::ui::icon_label().child(label))
        .child(link_icon().child(ic(light, "external-link", 10., tok)))
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.open_link(&link_of(&url), cx);
        }))
        .into_any_element()
}

/// A link with no box: in a folded row, where the line stays one line.
fn text_link(cx: &mut Context<Backplane>, light: bool, elem_id: String, label: String, url: String) -> Stateful<Div> {
    let c = |n: &str| theme::color(light, n);
    div()
        .id(SharedString::from(elem_id))
        .min_w_0()
        .max_w(relative(0.4))
        .flex()
        .items_center()
        .gap(px(4.))
        .font(art::mono_font())
        .text_size(crate::scale::tpx(11.))
        .text_color(c("dim"))
        .cursor_pointer()
        .hover(|s| s.text_color(c("accent")))
        .child(crate::ui::icon_label().child(label))
        .child(link_icon().child(ic(light, "external-link", 10., "faint")))
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.open_link(&link_of(&url), cx);
        }))
}

/// A word that acts (Mark all read, Show more, Expand all): no box, dim until the pointer is on it.
fn word(id: String, label: String, light: bool) -> Stateful<Div> {
    let c = |n: &str| theme::color(light, n);
    crate::ui::compact_action()
        .id(SharedString::from(id))
        .font(art::mono_font())
        .text_size(crate::scale::tpx(11.))
        .text_color(c("dim"))
        .cursor_pointer()
        .hover(|s| s.text_color(c("text")))
        .child(label)
}

/// The kind of an update: a small square in its colour and its word. `lit`: not read yet (a read card's square is an outline).
fn badge(light: bool, tone: &str, label: String, lit: bool) -> Div {
    let c = |n: &str| theme::color(light, n);
    let dot = div().size(px(6.)).flex_shrink_0();
    div()
        .flex_none().min_w_0().max_w_full()
        .whitespace_nowrap()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(if lit { dot.bg(c(tone)) } else { dot.border_1().border_color(c("faint")) })
        .child(crate::ui::icon_label().font(art::mono_font()).text_size(crate::scale::tpx(10.)).font_weight(FontWeight::BOLD).text_color(c(if lit { tone } else { "faint" })).child(label))
}

fn project_frame() -> Div {
    div().flex().items_center().gap(px(5.)).min_w_0().max_w(relative(0.4))
}

fn project_label(light: bool, item: &Value) -> Option<Div> {
    let project = &item["project"];
    let title = project["title"].as_str()?.trim();
    if title.is_empty() { return None }
    Some(project_frame()
        .child(div().flex_none().size(px(14.)).child(super::badge::mark(light, project)))
        .child(crate::ui::icon_label().font(art::mono_font()).text_size(crate::scale::tpx(11.))
            .font_weight(FontWeight::SEMIBOLD).text_color(theme::color(light, "text")).child(title.to_owned())))
}

fn source_frame() -> Div {
    div().flex_1().min_w_0().truncate()
}

/// The unread push notifications of the thread, over its timeline in the conversation's column: how many, how many need the person, and the two
/// things to do about them (only shown when `pushSummary.unread > 0`).
pub fn summary_bar(cx: &mut Context<Backplane>, light: bool, thread: &Value, thread_id: &str) -> Option<AnyElement> {
    let ps = &thread["pushSummary"];
    let unread = ps["unread"].as_u64().unwrap_or(0);
    if unread == 0 {
        return None;
    }
    let needs = ps["needsYou"].as_u64().unwrap_or(0);
    let latest = string(ps, "latestId");
    let c = |n: &str| theme::color(light, n);
    let th = thread_id.to_string();
    let mut row = div()
        .w_full()
        .max_w(px(930.))
        .px_4()
        .py(px(5.))
        .min_w_0()
        .flex().flex_wrap()
        .items_center()
        .gap(px(8.))
        .font(art::mono_font())
        .text_size(crate::scale::tpx(11.))
        .child(div().size(px(6.)).flex_shrink_0().bg(c(if needs > 0 { "warn" } else { "accent" })))
        .child(div().flex_shrink_0().text_color(c("text")).child(tf("push.card.unread", &[("n", unread.into())])));
    if needs > 0 {
        row = row.child(div().flex_shrink_0().text_color(c("faint")).child("·")).child(div().flex_shrink_0().text_color(c("warn")).child(tf("push.card.needyou", &[("n", needs.into())])));
    }
    row = row.child(div().flex_1().min_w_0());
    if !latest.is_empty() {
        row = row.child(word("push-jump".into(), t("push.card.jump"), light).on_click(cx.listener(move |this, _, _, cx| {
            this.timeline_goto(&latest);
            cx.notify();
        })));
    }
    row = row.child(word("push-ack-all".into(), t("push.card.markallread"), light).ml(px(8.)).on_click(cx.listener(move |this, _, _, cx| {
        this.go("push-ack-all", th.clone(), cx);
    })));
    Some(div().w_full().flex_shrink_0().flex().justify_center().border_b_1().border_color(c("line")).bg(c("bg")).child(row).into_any_element())
}

/// Mark read (a check) on an unread card; Mark unread, in words, on one that was read and opened again.
fn ack_button(cx: &mut Context<Backplane>, light: bool, id: &str, acked: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mid = id.to_string();
    let act_name = if acked { "push-unack" } else { "push-ack" };
    let on = cx.listener(move |this, _: &ClickEvent, _, cx| {
        cx.stop_propagation();
        this.go(act_name, mid.clone(), cx);
    });
    if acked {
        return word(format!("push-ack-{id}"), t("push.card.markunread"), light).on_click(on).into_any_element();
    }
    div()
        .id(SharedString::from(format!("push-ack-{id}")))
        .flex_shrink_0()
        .size(px(18.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|s| s.bg(c("raise")))
        .tooltip(crate::keys::tip_raw(&t("push.card.markread"), "", light))
        .child(ic(light, "check", 12., "dim"))
        .on_click(on)
        .into_any_element()
}

/// A card that was read: one line (a check, what it was, its headline, its link, when), opened again by a click.
fn collapsed_receipt(cx: &mut Context<Backplane>, light: bool, id: &str, clock: &str, items: &[&Value]) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let first = items[0];
    let what = if items.len() == 1 { string(first, "badge") } else { tf("push.card.updates", &[("n", items.len().into())]) };
    let exp_key = format!("push-acked:{id}");
    let mut row = div()
        .id(SharedString::from(format!("push-rcpt-{id}")))
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .px_2()
        .py_1()
        .border_1()
        .border_color(c("line"))
        .flex().flex_wrap()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .hover(|s| s.bg(c("panel")))
        .on_click(cx.listener(move |_, _, _, cx| {
            toggle_expanded(&exp_key);
            cx.notify();
        }))
        .child(div().flex_shrink_0().flex().items_center().child(ic(light, "check", 12., "faint")))
        .child(div().flex_shrink_0().font(art::mono_font()).text_size(crate::scale::tpx(10.)).font_weight(FontWeight::BOLD).text_color(c("faint")).child(what))
        .children(project_label(light, first))
        .child(source_frame().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(string(first, "title")));
    if let Some((label, url)) = links_of(first).into_iter().next() {
        row = row.child(text_link(cx, light, format!("push-rcpt-ref-{id}"), label, url));
    }
    if !clock.is_empty() {
        row = row.child(div().flex_shrink_0().font(art::mono_font()).text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(clock.to_string()));
    }
    div().id(SharedString::from(format!("e-{id}"))).w_full().py(px(3.)).child(row).into_any_element()
}

fn checks_frame() -> Div { div().flex_none().min_w_0().max_w_full().pl(px(4.)).flex().items_center().gap(px(4.)) }

/// Whether its checks passed, in a word and its colour.
fn checks_el(light: bool, checks: &str) -> Option<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    let (icon, tok, label) = match checks {
        "passed" => ("check", "ok", t("push.card.checks.passed")),
        "failed" => ("x", "bad", t("push.card.checks.failed")),
        _ => return None,
    };
    Some(checks_frame().font(art::mono_font()).text_size(crate::scale::tpx(11.)).text_color(c(tok))
        .child(div().flex_none().child(ic(light, icon, 11., tok)))
        .child(crate::ui::icon_label().child(label)).into_any_element())
}

/// What to do next: the word in the accent, the step beside it wrapping inside the card.
fn next_row(cx: &mut Context<Backplane>, light: bool, r: &mut Rich, key: &str, item: &Value) -> Option<AnyElement> {
    let next = string(item, "next");
    if next.is_empty() {
        return None;
    }
    let c = |n: &str| theme::color(light, n);
    Some(
        div()
            .w_full()
            .min_w_0()
            .flex()
            .items_start()
            .gap(px(8.))
            .child(div().flex_shrink_0().pt(px(2.)).font(art::mono_font()).text_size(crate::scale::tpx(10.)).font_weight(FontWeight::BOLD).text_color(c("accent")).child(t("push.card.next")))
            .child(div().flex_1().min_w_0().text_size(crate::scale::tpx(12.5)).child(rich(cx, light, r, key, item, "next", &next)))
            .into_any_element(),
    )
}

/// A card's last line: its links as pills, then whether its checks passed. None when it has neither.
fn actions_row(cx: &mut Context<Backplane>, light: bool, key: &str, item: &Value, from: usize) -> Option<AnyElement> {
    let links: Vec<(String, String)> = links_of(item).into_iter().skip(from).collect();
    let checks = checks_el(light, &string(item, "checks"));
    if links.is_empty() && checks.is_none() {
        return None;
    }
    let urgent = item["kind"] == "needs_you";
    let mut row = actions_frame();
    for (i, (label, url)) in links.into_iter().enumerate() {
        row = row.child(pill(cx, light, format!("push-link-{key}-{i}"), label, url, urgent && i == 0 && from == 0));
    }
    if let Some(ch) = checks {
        row = row.child(ch);
    }
    Some(row.into_any_element())
}

/// The body of an item: its preview while folded (with Show more), all of it when open or when it is short.
fn body_el(cx: &mut Context<Backplane>, light: bool, r: &mut Rich, key: &str, item: &Value, fold_key: Option<&str>) -> Option<AnyElement> {
    let body = string(item, "body");
    if body.is_empty() {
        return None;
    }
    let folds = fold_key.is_some() && (item["previewBlocks"].is_array() || !string(item, "previewMd").is_empty());
    let open = !folds || fold_key.is_some_and(is_expanded);
    let mut col = div().w_full().min_w_0().flex().flex_col().gap(px(3.)).text_size(crate::scale::tpx(12.5));
    col = col.child(if open { rich(cx, light, r, &format!("{key}b"), item, "body", &body) } else { rich(cx, light, r, &format!("{key}p"), item, "preview", &body) });
    if folds {
        let k = fold_key.unwrap_or("").to_string();
        col = col.child(
            div().flex().child(
                word(format!("push-more-{key}"), t(if open { "push.card.less" } else { "push.card.more" }), light)
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .child(ic(light, if open { "chevron-down" } else { "chevron-right" }, 11., "dim"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        toggle_expanded(&k);
                        cx.notify();
                    })),
            ),
        );
    }
    Some(col.into_any_element())
}

/// The box every card is: the conversation's width, a hairline on the panel colour (the warning's colour while one in it needs the person).
fn shell(light: bool, id: &str, urgent: bool, acked: bool) -> Stateful<Div> {
    let c = |n: &str| theme::color(light, n);
    div()
        .id(SharedString::from(format!("push-card-{id}")))
        .group(SharedString::from(format!("push-{id}")))
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .border_1()
        .border_color(if urgent && !acked { c("warn") } else { c("line") })
        .bg(c("panel"))
}

/// Copy and Reply, shown while the pointer is on the card.
fn hover_tools(id: &str, tools: AnyElement) -> Div {
    div().flex_none().min_w_0().max_w_full().invisible().group_hover(SharedString::from(format!("push-{id}")), |s| s.visible()).child(tools)
}

/// Render a Mailroom Push Notification Card (single push or grouped burst stack).
pub fn card(cx: &mut Context<Backplane>, light: bool, r: &mut Rich, e: &Value, id: &str, stamp: &str, tools: AnyElement) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let push = &e["push"];
    let items: Vec<&Value> = push["items"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    if items.is_empty() {
        return div().into_any_element();
    }
    let urgent = push["urgent"] == true;
    let acked = push["acked"] == true;
    let clock = short_stamp(stamp);

    if acked && !is_expanded(&format!("push-acked:{id}")) {
        return collapsed_receipt(cx, light, id, &clock, &items);
    }

    if items.len() == 1 {
        return single_card(cx, light, r, id, &clock, acked, items[0], tools);
    }

    // Grouped burst notification stack (2+ items within micro-coalesce window).
    let needs_count = items.iter().filter(|i| i["kind"] == "needs_you").count();
    let stack_key = format!("push-stack:{id}");
    let all_open = is_expanded(&stack_key);
    let lead_tone = if urgent { "warn" } else { tone_token(items[0]["tone"].as_str().unwrap_or("accent")) };

    let mut hdr = crate::ui::action_row()
        .w_full()
        .gap(px(8.))
        .px_3()
        .py(px(7.))
        .border_b_1()
        .border_color(c("line"))
        .child(badge(light, lead_tone, tf("push.card.updates", &[("n", items.len().into())]), !acked));
    if needs_count > 0 {
        hdr = hdr.child(div().flex_shrink_0().font(art::mono_font()).text_size(crate::scale::tpx(10.)).font_weight(FontWeight::BOLD).text_color(c("warn")).child(format!("· {}", tf("push.card.needyou.caps", &[("n", needs_count.into())]))));
    }
    hdr = hdr.child(div().flex_1().min_w_0()).child(hover_tools(id, tools));
    let toggle_key = stack_key.clone();
    hdr = hdr.child(word(format!("push-toggle-{id}"), t(if all_open { "push.card.collapse" } else { "push.card.expand" }), light).on_click(cx.listener(move |_, _, _, cx| {
        toggle_expanded(&toggle_key);
        cx.notify();
    })));
    if !clock.is_empty() {
        hdr = hdr.child(div().flex_shrink_0().font(art::mono_font()).text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(clock));
    }
    hdr = hdr.child(ack_button(cx, light, id, acked));

    // the kinds in a column of their own, so the headlines start on one line down the card
    let kind_w = px(74. * crate::scale::s());
    let mut rows = div().w_full().min_w_0().flex().flex_col();
    for (idx, item) in items.iter().enumerate() {
        let it_tone = tone_token(item["tone"].as_str().unwrap_or("dim"));
        let title = string(item, "title");
        let urgent_item = item["kind"] == "needs_you";
        let row_key = format!("push-item:{id}:{idx}");
        let key = format!("{id}\u{1}{idx}");
        let has_detail = !string(item, "body").is_empty() || !string(item, "checks").is_empty() || !string(item, "next").is_empty() || links_of(item).len() > 1 || title.chars().count() > 80;
        let row_open = all_open || urgent_item || is_expanded(&row_key);
        let links = links_of(item);

        let mut top = crate::ui::action_row().w_full().items_start().gap(px(8.)).child(div().w(kind_w).flex_shrink_0().pt(px(2.)).child(badge(light, it_tone, string(item, "badge"), !acked)));
        top = top.children(project_label(light, item)).child(if row_open {
            div().flex_1().min_w(kind_w).text_size(crate::scale::tpx(12.5)).font_weight(FontWeight::SEMIBOLD).child(rich(cx, light, r, &format!("{key}t"), item, "title", &title))
        } else {
            div().flex_1().min_w(kind_w).truncate().text_size(crate::scale::tpx(12.5)).text_color(c("text")).child(title)
        });
        if !row_open {
            if let Some((label, url)) = links.first().cloned() {
                top = top.child(text_link(cx, light, format!("push-ref-{id}-{idx}"), label, url).pt(px(2.)));
            }
        }
        if has_detail && !urgent_item && !all_open {
            top = top.child(div().flex_shrink_0().pt(px(3.)).child(ic(light, if row_open { "chevron-down" } else { "chevron-right" }, 12., "faint")));
        }

        let mut row_el = div()
            .id(SharedString::from(format!("push-row-{id}-{idx}")))
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .px_3()
            .py(px(7.))
            .when(idx + 1 < items.len(), |d| d.border_b_1().border_color(c("line")))
            .when(has_detail && !urgent_item && !all_open, |d| {
                let k = row_key.clone();
                d.cursor_pointer().hover(|s| s.bg(c("raise"))).on_click(cx.listener(move |_, _, _, cx| {
                    toggle_expanded(&k);
                    cx.notify();
                }))
            })
            .child(top);

        if row_open {
            let mut detail = div().w_full().min_w_0().flex().flex_col().gap(px(6.));
            let mut any = false;
            if let Some(b) = body_el(cx, light, r, &key, item, None) { detail = detail.child(b); any = true; }
            if let Some(n) = next_row(cx, light, r, &format!("{key}n"), item) { detail = detail.child(n); any = true; }
            if let Some(a) = actions_row(cx, light, &format!("{id}-{idx}"), item, 0) { detail = detail.child(div().pt(px(1.)).child(a)); any = true; }
            if any { row_el = row_el.child(detail); }
        }
        rows = rows.child(row_el);
    }

    div().id(SharedString::from(format!("e-{id}"))).w_full().py(px(6.)).child(shell(light, id, urgent, acked).child(hdr).child(rows)).into_any_element()
}

fn card_inner() -> Div {
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(6.))
        .px_3()
        .pt(px(8.))
        .pb(px(10.))
}

fn single_card(cx: &mut Context<Backplane>, light: bool, r: &mut Rich, id: &str, clock: &str, acked: bool, item: &Value, tools: AnyElement) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let tone = tone_token(item["tone"].as_str().unwrap_or("dim"));
    let title = string(item, "title");
    let source = string(item, "source");
    let urgent = item["kind"] == "needs_you";
    let key = format!("{id}\u{1}0");

    let mut top = crate::ui::action_row().w_full().gap(px(8.)).child(badge(light, tone, string(item, "badge"), !acked));
    top = top.children(project_label(light, item))
        .child(source_frame().when(!source.is_empty(), |d| d.min_w(crate::scale::tpx(48.))).font(art::mono_font()).text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(source));
    top = top.child(hover_tools(id, tools));
    if !clock.is_empty() {
        top = top.child(div().flex_shrink_0().font(art::mono_font()).text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(clock.to_string()));
    }
    top = top.child(ack_button(cx, light, id, acked));

    let mut inner = card_inner()
        .child(top)
        .child(div().w_full().min_w_0().text_size(crate::scale::tpx(13.5)).font_weight(FontWeight::SEMIBOLD).child(rich(cx, light, r, &format!("{key}t"), item, "title", &title)));
    let fold_key = format!("push-body:{id}");
    if let Some(b) = body_el(cx, light, r, &key, item, Some(&fold_key)) { inner = inner.child(b); }
    if let Some(n) = next_row(cx, light, r, &format!("{key}n"), item) { inner = inner.child(div().pt(px(2.)).child(n)); }
    if let Some(a) = actions_row(cx, light, id, item, 0) { inner = inner.child(div().pt(px(3.)).child(a)); }

    div().id(SharedString::from(format!("e-{id}"))).w_full().py(px(6.)).child(shell(light, id, urgent, acked).child(inner)).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn style_of(mut el: impl Styled) -> Style {
        let mut style = Style::default();
        style.refine(el.style());
        style
    }

    fn node(tag: &str, el: impl Styled, children: Vec<TestLayoutNode>) -> TestLayoutNode {
        TestLayoutNode::Container { tag: Some(tag.into()), style: style_of(el), children }
    }

    #[core::prelude::v1::test]
    fn footer_labels_truncate_instead_of_wrapping_beside_the_icon() {
        let style = style_of(crate::ui::icon_label());
        assert_eq!(style.text.white_space, Some(WhiteSpace::Nowrap));
        assert!(style.text.text_overflow.is_some());
        assert_eq!(style.overflow.x, Overflow::Hidden);
        assert_eq!(style.overflow.y, Overflow::Hidden);
        assert_eq!(pill_frame().style().flex_shrink, Some(0.));
        assert_eq!(link_icon().style().flex_shrink, Some(0.));
    }

    // Fixed advances and the timeline's 20 px line height. Intrinsic sizing
    // sees the whole string, truncation uses the definite width left by the icon.
    fn label(value: &str) -> TestLayoutNode {
        let style = style_of(crate::ui::icon_label());
        let nowrap = style.text.white_space == Some(WhiteSpace::Nowrap);
        let natural = px(7. * value.chars().count() as f32);
        let text = TestLayoutNode::Leaf {
            tag: Some(value.into()), style: Style::default(),
            measure: Box::new(move |known, available| {
                let width = known.width.unwrap_or(match available.width {
                    AvailableSpace::Definite(w) => w,
                    _ => natural,
                }).min(natural);
                let lines = if nowrap { 1. } else { (f32::from(natural) / f32::from(width).max(7.)).ceil() };
                size(width, px(20. * lines))
            }),
        };
        TestLayoutNode::Container { tag: None, style, children: vec![text] }
    }

    #[core::prelude::v1::test]
    fn project_and_source_share_the_header_without_shrinking_the_badge() {
        assert!(project_label(true, &json!({})).is_none());
        assert!(project_label(true, &json!({"project":{"title":"  "}})).is_none());
        assert!(project_label(true, &json!({"project":{"title":"Board"}})).is_some());
        let name = "Board_".repeat(80);
        let source = "Layout ".repeat(80);
        for width in [180., 240., 380., 918.] {
            let owner = node("owner", project_frame(), vec![
                node("mark", div().flex_none().size(px(14.)), vec![]), label(&name),
            ]);
            let row = node("header", crate::ui::action_row().w_full().gap(px(8.)), vec![
                node("badge", div().flex_none().w(px(74.)).h(px(20.)), vec![]),
                owner, node("source", source_frame().min_w(px(48.)), vec![label(&source)]),
                node("tools", div().flex_none().w(px(110.)).h(px(20.)), vec![]),
                node("clock", div().flex_none().w(px(36.)).h(px(20.)), vec![]),
            ]);
            let (_, m) = compute_test_layout(row, size(px(width).into(), AvailableSpace::MinContent), px(16.));
            let b = |s: &str| m[s].bounds;
            assert_eq!(b("badge").size.width, px(74.));
            assert_eq!(b("mark").size.width, px(14.));
            assert!(b(&name).left() > b("mark").right());
            assert!(b(&name).right() <= b("owner").right());
            for part in ["badge", "owner", "source", "tools", "clock"] {
                assert!(b(part).right() <= px(width), "{part} at {width}");
            }
            assert!(b("source").size.width >= px(48.));
            assert_eq!(b("source").size.height, px(20.));
        }
    }

    #[core::prelude::v1::test]
    fn footer_actions_keep_one_line_inside_each_border() {
        for width in [1280., 640., 220., 140., 100.] {
            let pill = |tag: &str, word: &str| node(tag, pill_frame(), vec![
                label(word), node(&format!("{tag}-icon"), link_icon(), vec![]),
            ]);
            let actions = node("actions", actions_frame(), vec![
                pill("pr", "PR #2567"), pill("thread", "Open thread"),
                node("checks", checks_frame(), vec![
                    node("check", div().flex_none().size(px(11.)), vec![]),
                    label("checks passed"),
                ]),
            ]);
            let inner = node("inner", card_inner(), vec![
                node("body", div().h(px(60.)), vec![]),
                node("footer", div().pt(px(3.)), vec![actions]),
            ]);
            let card = node("card", shell(true, "test", false, false), vec![inner]);
            let entry = node("entry", div().w_full().py(px(6.)), vec![card]);
            let row = node("row", crate::ui::timeline_row_shell(false, true), vec![entry]);
            let root = node("root", crate::ui::timeline_center_shell(), vec![row]);
            let (_, m) = compute_test_layout(root, size(px(width).into(), AvailableSpace::MinContent), px(16.));
            let b = |name: &str| m[name].bounds;
            let actions = b("actions");
            assert!(actions.left() > b("card").left() && actions.right() < b("card").right());
            assert!(actions.top() > b("body").bottom() && actions.bottom() < b("card").bottom());
            for (tag, word) in [("pr", "PR #2567"), ("thread", "Open thread")] {
                let button = b(tag);
                let text = b(word);
                let icon = b(&format!("{tag}-icon"));
                assert_eq!(button.size.height, px(26.), "{tag} at {width}");
                assert_eq!(text.size.height, px(20.));
                assert_eq!(icon.size, size(px(10.), px(10.)));
                // Two 8 px insets (padding + border), a 5 px gap and a 10 px arrow.
                assert_eq!(text.size.width, px(7. * word.len() as f32).min(actions.size.width - px(31.)));
                assert!(text.left() > button.left() && text.right() < icon.left() && icon.right() < button.right());
                for child in [text, icon] {
                    assert!(child.top() > button.top() && child.bottom() < button.bottom());
                }
                assert!(button.top() >= actions.top() && button.bottom() <= actions.bottom());
                assert!(button.left() >= actions.left() && button.right() <= actions.right());
            }
            assert_eq!(b("checks passed").size.height, px(20.));
            if width >= 640. {
                assert_eq!(b("thread").top(), b("pr").top());
                assert!(b("thread").left() > b("pr").right());
                assert_eq!(actions.size.height, px(26.));
            } else {
                assert!(b("thread").top() > b("pr").bottom());
                assert!(b("checks").top() > b("thread").bottom());
            }
        }
    }

    #[core::prelude::v1::test]
    fn a_cards_buttons_are_the_hubs_links_or_an_older_hubs_one_ref() {
        let new = json!({"refLabel": "Open thread", "refUrl": "backplane://thread/t1", "links": [{"label": "Open thread", "url": "backplane://thread/t1"}, {"label": "PR #2014", "url": "https://github.com/o/r/pull/2014"}, {"label": "", "url": "x"}]});
        assert_eq!(links_of(&new), vec![("Open thread".to_string(), "backplane://thread/t1".to_string()), ("PR #2014".to_string(), "https://github.com/o/r/pull/2014".to_string())]);
        let old = json!({"refLabel": "PR #7", "refUrl": "https://github.com/o/r/pull/7"});
        assert_eq!(links_of(&old), vec![("PR #7".to_string(), "https://github.com/o/r/pull/7".to_string())]);
        assert!(links_of(&json!({"refLabel": "PR #7"})).is_empty());
    }

    #[core::prelude::v1::test]
    fn a_cards_button_goes_where_a_link_in_a_message_goes() {
        use crate::screens::linkroute::{route, Route};
        let go = |u: &str| { let l = link_of(u); route(&l.href, l.file) };
        // outside: the system browser, never the hub (which answered "That link does not open here.")
        assert_eq!(go("https://github.com/BackplaneWorks/Backplane/pull/2019"), Route::Web("https://github.com/BackplaneWorks/Backplane/pull/2019".into()));
        assert_eq!(go("http://example.com/a"), Route::Web("http://example.com/a".into()));
        assert_eq!(go(" https://github.com/o/r/releases/tag/v0.16.4 "), Route::Web("https://github.com/o/r/releases/tag/v0.16.4".into()));
        // inside: the hub resolves its own addresses
        assert_eq!(go("backplane://thread/t-ios"), Route::Hub("backplane://thread/t-ios".into()));
        assert_eq!(go("backplane://room/r1"), Route::Hub("backplane://room/r1".into()));
        // a file: the viewer, through the hub's link-file
        assert_eq!(go("file:///home/user/proj/docs/dsc_encoder.md"), Route::File("file:///home/user/proj/docs/dsc_encoder.md".into()));
        assert_eq!(go("/home/user/proj/docs/dsc_encoder.md"), Route::File("/home/user/proj/docs/dsc_encoder.md".into()));
        assert!(matches!(go("nonsense"), Route::Note(_)));
    }

    #[core::prelude::v1::test]
    fn short_stamp_strips_finished_prefix() {
        assert_eq!(short_stamp("Finished 14:32 · 4s"), "14:32");
        assert_eq!(short_stamp("14:32"), "14:32");
        assert_eq!(short_stamp(""), "");
    }

    #[core::prelude::v1::test]
    fn what_is_open_is_remembered_by_key() {
        let k = "push-test:toggle";
        assert!(!is_expanded(k));
        assert!(toggle_expanded(k) && is_expanded(k));
        assert!(!toggle_expanded(k) && !is_expanded(k));
    }
}
