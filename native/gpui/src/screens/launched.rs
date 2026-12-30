//! Clickable pills for threads kicked off by `thread_launch` during a turn (`entry["launched"]`).
use crate::{art, screens::mailpush, string, theme, ui::ic, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchedPill {
    pub thread_id: String,
    pub label: String,
    pub url: String,
}

fn fallback_label(item: &Value, thread_id: &str) -> String {
    let proj = string(item, "projectName");
    let proj = proj.trim().trim_start_matches('%');
    let title = string(item, "title");
    let title = title.trim();
    let machine = string(item, "machine");
    let machine = machine.trim().trim_start_matches('~');
    let base = match (!proj.is_empty(), !title.is_empty()) {
        (true, true) => /* i18n-ok: sigil identifier pill */ format!("%{proj} · {title}"),
        (false, true) => title.to_string(),
        (true, false) => /* i18n-ok: sigil identifier pill */ format!("%{proj} · {thread_id}"),
        (false, false) => thread_id.to_string(),
    };
    if machine.is_empty() {
        base
    } else {
        /* i18n-ok: sigil identifier pill */ format!("{base} · ~{machine}")
    }
}

/// Extract deduplicated kicked-off thread pills from a timeline entry.
pub fn pills_of(e: &Value) -> Vec<LaunchedPill> {
    let Some(arr) = e.get("launched").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let tid = string(item, "threadId");
        let tid = tid.trim();
        if tid.is_empty() || !seen.insert(tid.to_string()) {
            continue;
        }
        let raw_label = string(item, "label");
        let label = if raw_label.trim().is_empty() {
            fallback_label(item, tid)
        } else {
            raw_label.trim().to_string()
        };
        let raw_url = string(item, "url");
        let url = if raw_url.trim().is_empty() {
            format!("backplane://thread/{tid}")
        } else {
            raw_url.trim().to_string()
        };
        out.push(LaunchedPill {
            thread_id: tid.to_string(),
            label,
            url,
        });
    }
    out
}

/// Render a neat wrapping row of clickable kicked-off thread pills, or `None` when empty.
pub fn row(
    cx: &mut Context<Backplane>,
    light: bool,
    entry_id: &str,
    e: &Value,
    align_end: bool,
) -> Option<AnyElement> {
    let pills = pills_of(e);
    if pills.is_empty() {
        return None;
    }
    let c = |n: &str| theme::color(light, n);
    let mut wrap = div().w_full().min_w_0().flex().flex_wrap().items_center().gap(px(6.));
    if align_end {
        wrap = wrap.justify_end();
    }
    for (i, p) in pills.into_iter().enumerate() {
        let url = p.url;
        let pill = div()
            .id(SharedString::from(format!("launched-{entry_id}-{i}")))
            .flex_none()
            .min_w_0()
            .max_w_full()
            .flex()
            .items_center()
            .gap(px(5.))
            .px(px(7.))
            .py(px(2.))
            .border_1()
            .border_color(c("line"))
            .bg(c("panel"))
            .font(art::mono_font())
            .text_size(crate::scale::tpx(11.))
            .text_color(c("text"))
            .cursor_pointer()
            .hover(|s| s.border_color(c("accent")).text_color(c("accent")))
            .child(div().flex_none().size(px(10.)).child(ic(light, "git-branch", 10., "accent")))
            .child(
                div()
                    .min_w_0()
                    .max_w(px(360.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(p.label),
            )
            .child(div().flex_none().size(px(10.)).child(ic(light, "external-link", 10., "faint")))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open_link(&mailpush::link_of(&url), cx);
            }));
        wrap = wrap.child(pill);
    }
    Some(wrap.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn pills_of_deduplicates_and_falls_back_cleanly() {
        let entry: Value = serde_json::from_str(
            r#"{
                "id": "say1",
                "kind": "assistant",
                "launched": [
                    {
                        "threadId": "t1",
                        "title": "Fix rail",
                        "projectName": "Board",
                        "label": "%Board · Fix rail",
                        "url": "backplane://thread/t1"
                    },
                    {
                        "threadId": "t1",
                        "title": "Duplicate",
                        "label": "%Board · Duplicate",
                        "url": "backplane://thread/t1"
                    },
                    {
                        "threadId": "L1~t2",
                        "title": "Remote build",
                        "projectName": "Backplane",
                        "machine": "mac-mini"
                    },
                    {
                        "threadId": ""
                    }
                ]
            }"#,
        )
        .unwrap();
        let got = pills_of(&entry);
        assert_eq!(got.len(), 2);
        assert_eq!(
            got[0],
            LaunchedPill {
                thread_id: "t1".into(),
                label: "%Board · Fix rail".into(),
                url: "backplane://thread/t1".into(),
            }
        );
        assert_eq!(
            got[1],
            LaunchedPill {
                thread_id: "L1~t2".into(),
                label: "%Backplane · Remote build · ~mac-mini".into(),
                url: "backplane://thread/L1~t2".into(),
            }
        );
    }

    #[test]
    fn pills_of_empty_when_missing() {
        let entry: Value = serde_json::from_str(r#"{"id": "m1", "kind": "user"}"#).unwrap();
        assert!(pills_of(&entry).is_empty());
    }
}
