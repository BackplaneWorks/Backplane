//! Mailroom push notification cards in the Uberbot (Bub) chat timeline.
//! Drawn from the hub's `entry["push"]` payload (`{v, urgent, summary, items: [{kind, badge, tone, title, body, source, refLabel, refUrl, checks, next, at}]}`).
//! Square corners, 3px semantic left accent bar, compact scannable layout, expandable details, direct action chips.
use crate::{art, string, theme, ui::ic, Backplane};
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

/// Truncate body preview to 2 lines / 180 chars when collapsed; returns `(preview, truncated)`.
pub fn preview_body(body: &str) -> (String, bool) {
    let clean = body.trim();
    if clean.is_empty() {
        return (String::new(), false);
    }
    let lines: Vec<&str> = clean.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let multi = lines.len() > 2;
    let joined = lines.iter().take(2).copied().collect::<Vec<_>>().join("\n");
    if joined.chars().count() > 180 {
        let head: String = joined.chars().take(179).collect();
        (format!("{}…", head.trim_end()), true)
    } else {
        (joined, multi)
    }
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

fn ref_chip(
    cx: &mut Context<Backplane>,
    light: bool,
    elem_id: String,
    label: String,
    url: String,
    primary: bool,
) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut d = div()
        .id(SharedString::from(elem_id))
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .py(px(2.))
        .border_1()
        .font(art::mono_font())
        .text_size(crate::scale::tpx(11.))
        .cursor_pointer();
    if primary {
        d = d
            .border_color(c("accent"))
            .bg(c("panel"))
            .text_color(c("accent"))
            .hover(|s| s.bg(c("accent")).text_color(c("on-accent")));
    } else {
        d = d
            .border_color(c("line"))
            .bg(c("panel"))
            .text_color(c("dim"))
            .hover(|s| s.border_color(c("accent")).text_color(c("text")));
    }
    d.child(label)
        .child(div().text_size(crate::scale::tpx(10.)).child("↗"))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.go("link-open", url.clone(), cx);
        }))
        .into_any_element()
}

/// Pinned unread push notification summary bar right above the timeline (only shown when `pushSummary.unread > 0`).
pub fn summary_bar(
    cx: &mut Context<Backplane>,
    light: bool,
    thread: &Value,
    thread_id: &str,
) -> Option<AnyElement> {
    let ps = &thread["pushSummary"];
    let unread = ps["unread"].as_u64().unwrap_or(0);
    if unread == 0 {
        return None;
    }
    let needs = ps["needsYou"].as_u64().unwrap_or(0);
    let c = |n: &str| theme::color(light, n);
    let dot_tok = if needs > 0 { "warn" } else { "accent" };
    let th = thread_id.to_string();
    let label = if unread == 1 {
        "1 unread notification".to_string() /* i18n-ok: push notification UI */
    } else {
        format!("{unread} unread notifications") /* i18n-ok: push notification UI */
    };
    let bar = div()
        .w_full()
        .flex()
        .justify_center()
        .border_b_1()
        .border_color(if needs > 0 { c("warn") } else { c("line") })
        .bg(c("panel"))
        .child(
            div()
                .w_full()
                .max_w(px(930.))
                .px_4()
                .py(px(6.))
                .flex()
                .items_center()
                .gap_2()
                .child(div().size(px(6.)).flex_shrink_0().bg(c(dot_tok)))
                .child(
                    div()
                        .font(art::mono_font())
                        .text_size(crate::scale::tpx(11.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(c("text"))
                        .child(label),
                )
                .children((needs > 0).then(|| {
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .border_1()
                        .border_color(c("warn"))
                        .font(art::mono_font())
                        .text_size(crate::scale::tpx(10.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(c("warn"))
                        .child(format!("{needs} NEEDS YOU")) /* i18n-ok: push notification UI */
                }))
                .child(div().flex_1())
                .child(
                    div()
                        .id("push-ack-all")
                        .px_2()
                        .py(px(2.))
                        .border_1()
                        .border_color(c("line"))
                        .bg(c("raise"))
                        .font(art::mono_font())
                        .text_size(crate::scale::tpx(11.))
                        .text_color(c("dim"))
                        .cursor_pointer()
                        .hover(|s| s.border_color(c("accent")).text_color(c("text")))
                        .child("Mark all read ✓") /* i18n-ok: push notification UI */
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.go("push-ack-all", th.clone(), cx);
                        })),
                ),
        )
        .into_any_element();
    Some(bar)
}

fn ack_button(cx: &mut Context<Backplane>, light: bool, id: &str, acked: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mid = id.to_string();
    let act_name = if acked { "push-unack" } else { "push-ack" };
    div()
        .id(SharedString::from(format!("push-ack-{id}")))
        .px(px(6.))
        .py(px(1.))
        .border_1()
        .border_color(c("line"))
        .bg(c("panel"))
        .font(art::mono_font())
        .text_size(crate::scale::tpx(10.5))
        .text_color(c("dim"))
        .cursor_pointer()
        .hover(|s| s.border_color(c("ok")).text_color(c("ok")))
        .child(if acked { "Mark unread" } else { "✓" }) /* i18n-ok: push notification UI */
        .on_click(cx.listener(move |this, _, _, cx| {
            this.go(act_name, mid.clone(), cx);
        }))
        .into_any_element()
}

/// Collapsed 1-line acknowledged push receipt (click to expand full card).
fn collapsed_receipt(
    cx: &mut Context<Backplane>,
    light: bool,
    id: &str,
    clock: &str,
    items: &[&Value],
) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let first = items[0];
    let badge = if items.len() == 1 {
        string(first, "badge")
    } else {
        format!("{} UPDATES", items.len()) /* i18n-ok: push notification UI */
    };
    let title = string(first, "title");
    let ref_label = string(first, "refLabel");
    let ref_url = string(first, "refUrl");
    let exp_key = format!("push-acked:{id}");

    let mut row = div()
        .id(SharedString::from(format!("push-rcpt-{id}")))
        .w_full()
        .max_w(px(640.))
        .px_3()
        .py(px(5.))
        .border_1()
        .border_color(c("line"))
        .bg(c("panel"))
        .flex()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .hover(|s| s.bg(c("raise")))
        .on_click(cx.listener(move |_, _, _, cx| {
            toggle_expanded(&exp_key);
            cx.notify();
        }))
        .child(
            div()
                .font(art::mono_font())
                .text_size(crate::scale::tpx(11.))
                .text_color(c("ok"))
                .child("✓"),
        )
        .child(
            div()
                .font(art::mono_font())
                .text_size(crate::scale::tpx(10.))
                .font_weight(FontWeight::BOLD)
                .text_color(c("faint"))
                .child(badge),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(crate::scale::tpx(12.))
                .text_color(c("dim"))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(title),
        );
    if !ref_label.is_empty() && !ref_url.is_empty() {
        row = row.child(ref_chip(
            cx,
            light,
            format!("push-rcpt-ref-{id}"),
            ref_label,
            ref_url,
            false,
        ));
    }
    if !clock.is_empty() {
        row = row.child(
            div()
                .font(art::mono_font())
                .text_size(crate::scale::tpx(10.5))
                .text_color(c("faint"))
                .child(clock.to_string()),
        );
    }
    div()
        .id(SharedString::from(format!("e-{id}")))
        .w_full()
        .py(px(3.))
        .child(row)
        .into_any_element()
}

/// Render a Mailroom Push Notification Card (single push or grouped burst stack).
pub fn card(
    cx: &mut Context<Backplane>,
    light: bool,
    e: &Value,
    id: &str,
    text: &str,
    stamp: &str,
    tools: AnyElement,
) -> AnyElement {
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
        return single_card(cx, light, id, text, &clock, acked, items[0], tools);
    }

    // Grouped burst notification stack (2+ items within micro-coalesce window).
    let needs_count = items.iter().filter(|i| i["kind"] == "needs_you").count();
    let accent_tok = if urgent { "warn" } else { tone_token(items[0]["tone"].as_str().unwrap_or("accent")) };
    let border_col = if urgent { c("warn") } else { c("line") };
    let stack_key = format!("push-stack:{id}");
    let all_open = is_expanded(&stack_key);

    let mut hdr = div()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py(px(6.))
        .border_b_1()
        .border_color(c("line"))
        .bg(c("panel"))
        .child(
            div()
                .font(art::mono_font())
                .text_size(crate::scale::tpx(10.))
                .font_weight(FontWeight::BOLD)
                .text_color(c(accent_tok))
                .child(format!("{} UPDATES", items.len())) /* i18n-ok: push notification UI */,
        );
    if needs_count > 0 {
        hdr = hdr.child(
            div()
                .px(px(5.))
                .py(px(1.))
                .border_1()
                .border_color(c("warn"))
                .font(art::mono_font())
                .text_size(crate::scale::tpx(10.))
                .font_weight(FontWeight::BOLD)
                .text_color(c("warn"))
                .child(format!("{needs_count} NEEDS YOU")) /* i18n-ok: push notification UI */,
        );
    }
    hdr = hdr.child(div().flex_1());
    if !clock.is_empty() {
        hdr = hdr.child(
            div()
                .font(art::mono_font())
                .text_size(crate::scale::tpx(11.))
                .text_color(c("faint"))
                .child(clock),
        );
    }
    hdr = hdr.child(ack_button(cx, light, id, acked));

    let mut rows = div().flex().flex_col();
    for (idx, item) in items.iter().enumerate() {
        let it_tone = tone_token(item["tone"].as_str().unwrap_or("dim"));
        let it_badge = string(item, "badge");
        let it_title = string(item, "title");
        let it_body = string(item, "body");
        let it_ref_label = string(item, "refLabel");
        let it_ref_url = string(item, "refUrl");
        let it_checks = string(item, "checks");
        let it_next = string(item, "next");
        let is_urgent_item = item["kind"] == "needs_you";
        let row_key = format!("push-item:{id}:{idx}");
        let row_open = all_open || is_urgent_item || is_expanded(&row_key);
        let has_detail = !it_body.is_empty() || !it_checks.is_empty() || !it_next.is_empty();

        let mut top = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().size(px(6.)).flex_shrink_0().bg(c(it_tone)))
            .child(
                div()
                    .flex_shrink_0()
                    .font(art::mono_font())
                    .text_size(crate::scale::tpx(10.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c(it_tone))
                    .child(it_badge),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(crate::scale::tpx(12.5))
                    .font_weight(if is_urgent_item { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                    .text_color(c("text"))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(it_title),
            );
        if !it_ref_label.is_empty() && !it_ref_url.is_empty() {
            top = top.child(ref_chip(
                cx,
                light,
                format!("push-ref-{id}-{idx}"),
                it_ref_label,
                it_ref_url,
                is_urgent_item,
            ));
        }

        let mut row_el = div()
            .id(SharedString::from(format!("push-row-{id}-{idx}")))
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py(px(7.))
            .when(idx + 1 < items.len(), |d| d.border_b_1().border_color(c("line")))
            .when(has_detail && !is_urgent_item, |d| {
                let k = row_key.clone();
                d.cursor_pointer()
                    .hover(|s| s.bg(c("panel")))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        toggle_expanded(&k);
                        cx.notify();
                    }))
            })
            .child(top);

        if row_open && has_detail {
            let mut detail = div().pl(px(14.)).flex().flex_col().gap_1();
            if !it_body.is_empty() {
                detail = detail.child(
                    div()
                        .text_size(crate::scale::tpx(12.))
                        .text_color(c("dim"))
                        .child(it_body),
                );
            }
            if let Some(meta) = meta_strip(light, &it_checks, &it_next) {
                detail = detail.child(meta);
            }
            row_el = row_el.child(detail);
        }
        rows = rows.child(row_el);
    }

    let toggle_key = stack_key.clone();
    let foot = div()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py(px(5.))
        .border_t_1()
        .border_color(c("line"))
        .bg(c("panel"))
        .text_size(crate::scale::tpx(11.))
        .text_color(c("faint"))
        .child(
            div()
                .id(SharedString::from(format!("push-toggle-{id}")))
                .cursor_pointer()
                .text_color(c("dim"))
                .hover(|s| s.text_color(c("text")))
                .child(if all_open { "Collapse all" } else { "Expand all" }) /* i18n-ok: push notification UI */
                .on_click(cx.listener(move |_, _, _, cx| {
                    toggle_expanded(&toggle_key);
                    cx.notify();
                })),
        )
        .child(div().flex_1())
        .child(tools);

    let _ = text;
    div()
        .id(SharedString::from(format!("e-{id}")))
        .w_full()
        .py_2()
        .child(
            div()
                .w_full()
                .max_w(px(640.))
                .flex()
                .border_1()
                .border_color(border_col)
                .bg(c("raise"))
                .child(div().w(px(3.)).flex_shrink_0().bg(c(accent_tok)))
                .child(div().flex_1().min_w_0().flex().flex_col().child(hdr).child(rows).child(foot)),
        )
        .into_any_element()
}

fn meta_strip(light: bool, checks: &str, next: &str) -> Option<AnyElement> {
    if checks.is_empty() && next.is_empty() {
        return None;
    }
    let c = |n: &str| theme::color(light, n);
    let mut row = div().flex().flex_wrap().items_center().gap_2().pt(px(2.));
    if checks == "passed" {
        row = row.child(
            div()
                .font(art::mono_font())
                .text_size(crate::scale::tpx(11.))
                .text_color(c("ok"))
                .child("✓ checks passed") /* i18n-ok: push notification UI */,
        );
    } else if checks == "failed" {
        row = row.child(
            div()
                .font(art::mono_font())
                .text_size(crate::scale::tpx(11.))
                .text_color(c("bad"))
                .child("✕ checks failed") /* i18n-ok: push notification UI */,
        );
    }
    if !next.is_empty() {
        row = row.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .text_size(crate::scale::tpx(11.5))
                .child(
                    div()
                        .font(art::mono_font())
                        .font_weight(FontWeight::BOLD)
                        .text_color(c("accent"))
                        .child("Next:") /* i18n-ok: push notification UI */,
                )
                .child(div().text_color(c("text")).child(next.to_string())),
        );
    }
    Some(row.into_any_element())
}

fn single_card(
    cx: &mut Context<Backplane>,
    light: bool,
    id: &str,
    _text: &str,
    clock: &str,
    acked: bool,
    item: &Value,
    tools: AnyElement,
) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let tone = tone_token(item["tone"].as_str().unwrap_or("dim"));
    let badge = string(item, "badge");
    let title = string(item, "title");
    let body = string(item, "body");
    let source = string(item, "source");
    let ref_label = string(item, "refLabel");
    let ref_url = string(item, "refUrl");
    let checks = string(item, "checks");
    let next = string(item, "next");
    let urgent = item["kind"] == "needs_you";
    let border_col = if urgent { c("warn") } else { c("line") };

    let exp_key = format!("push-body:{id}");
    let open = is_expanded(&exp_key);
    let (preview, truncated) = preview_body(&body);
    let shown_body = if open { body.clone() } else { preview };

    let mut top = div()
        .flex()
        .items_center()
        .gap_2()
        .children((!acked).then(|| div().size(px(6.)).flex_shrink_0().bg(c(tone))))
        .child(
            div()
                .px(px(5.))
                .py(px(1.))
                .border_1()
                .border_color(c(tone))
                .bg(c("panel"))
                .font(art::mono_font())
                .text_size(crate::scale::tpx(10.))
                .font_weight(FontWeight::BOLD)
                .text_color(c(tone))
                .child(badge),
        );
    if !source.is_empty() {
        top = top.child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font(art::mono_font())
                .text_size(crate::scale::tpx(11.))
                .text_color(c("dim"))
                .child(source),
        );
    }
    top = top.child(div().flex_1());
    if !clock.is_empty() {
        top = top.child(
            div()
                .font(art::mono_font())
                .text_size(crate::scale::tpx(11.))
                .text_color(c("faint"))
                .child(clock.to_string()),
        );
    }
    top = top.child(ack_button(cx, light, id, acked));

    let mut inner = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(5.))
        .px_3()
        .py(px(9.))
        .child(top)
        .child(
            div()
                .text_size(crate::scale::tpx(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c("text"))
                .child(title),
        );

    if !shown_body.is_empty() {
        inner = inner.child(
            div()
                .text_size(crate::scale::tpx(12.5))
                .text_color(c("dim"))
                .child(shown_body),
        );
    }
    if truncated {
        let k = exp_key.clone();
        inner = inner.child(
            div()
                .id(SharedString::from(format!("push-more-{id}")))
                .cursor_pointer()
                .font(art::mono_font())
                .text_size(crate::scale::tpx(11.))
                .text_color(c("accent"))
                .hover(|s| s.text_color(c("text")))
                .child(if open { "Show less" } else { "Show more" }) /* i18n-ok: push notification UI */
                .on_click(cx.listener(move |_, _, _, cx| {
                    toggle_expanded(&k);
                    cx.notify();
                })),
        );
    }
    if let Some(meta) = meta_strip(light, &checks, &next) {
        inner = inner.child(meta);
    }

    let mut foot = div()
        .flex()
        .items_center()
        .gap_2()
        .pt(px(4.))
        .mt(px(2.))
        .border_t_1()
        .border_color(c("line"))
        .text_size(crate::scale::tpx(11.))
        .text_color(c("faint"));
    if !ref_label.is_empty() && !ref_url.is_empty() {
        foot = foot.child(ref_chip(
            cx,
            light,
            format!("push-open-{id}"),
            ref_label,
            ref_url,
            true,
        ));
    }
    foot = foot.child(div().flex_1()).child(tools);
    inner = inner.child(foot);

    let _ = ic;
    div()
        .id(SharedString::from(format!("e-{id}")))
        .w_full()
        .py_2()
        .child(
            div()
                .w_full()
                .max_w(px(640.))
                .flex()
                .border_1()
                .border_color(border_col)
                .bg(c("raise"))
                .child(div().w(px(3.)).flex_shrink_0().bg(c(tone)))
                .child(inner),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn preview_body_truncates_long_and_multiline_text() {
        let (p, t) = preview_body("Short line.");
        assert_eq!(p, "Short line.");
        assert!(!t);

        let (p, t) = preview_body("Line 1\nLine 2\nLine 3");
        assert_eq!(p, "Line 1\nLine 2");
        assert!(t);
    }

    #[core::prelude::v1::test]
    fn short_stamp_strips_finished_prefix() {
        assert_eq!(short_stamp("Finished 14:32 · 4s"), "14:32");
        assert_eq!(short_stamp("14:32"), "14:32");
        assert_eq!(short_stamp(""), "");
    }
}
