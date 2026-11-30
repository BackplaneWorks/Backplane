//! Non-destructive prompt over the composer when a thread reaches its optional per-task spend budget
//! (`thread.budget` from `native/host/src/agents/budget.rs`). Null (renders nothing) when budgets
//! are off (the default) or the thread is not paused at its cap.
use crate::{i18n::trs, string, theme, ui::{ic, with_rect}, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub head: String,
    pub text: String,
    pub buttons: Vec<(String, String, String, bool)>,
}

/// The hub's budget notice, or None (null when budgets are off or not paused).
pub fn parse(v: &Value) -> Option<Notice> {
    let head = v["head"].as_str().filter(|h| !h.trim().is_empty())?.to_string();
    let buttons = v["buttons"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| {
            Some((
                b["label"].as_str()?.to_string(),
                b["action"].as_str()?.to_string(),
                string(b, "value"),
                b["primary"] == true,
            ))
        })
        .collect();
    Some(Notice { head, text: string(v, "text"), buttons })
}

pub fn view(cx: &mut Context<Backplane>, light: bool, v: &Value) -> Option<AnyElement> {
    let n = parse(v)?;
    let c = |k: &str| theme::color(light, k);
    let top = div()
        .flex()
        .items_center()
        .gap_2()
        .child(ic(light, "pause", 14., "warn"))
        .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(c("text")).child(trs(&n.head)));
    let mut acts = div().flex().flex_wrap().items_center().gap_2().mt_1();
    for (i, (label, action, value, primary)) in n.buttons.into_iter().enumerate() {
        let key = format!("budget:{action}");
        let btn = with_rect(div().id(SharedString::from(format!("budget-{i}"))), move || key)
            .px_3()
            .py_1()
            .text_size(px(12.))
            .cursor_pointer();
        let btn = if primary {
            btn.bg(c("accent")).text_color(c("on-accent")).hover(|s| s.opacity(0.9))
        } else {
            btn.border_1().border_color(c("line")).text_color(c("text")).hover(|s| s.bg(c("raise")))
        };
        acts = acts.child(btn.child(trs(&label)).on_click(cx.listener(move |this, _, _, cx| {
            this.go(&action, value.clone(), cx);
        })));
    }
    let mut body = div().flex_1().min_w_0().flex().flex_col().gap_1().px_3().py_2().child(top);
    if !n.text.is_empty() {
        body = body.child(div().text_size(px(12.)).text_color(c("dim")).child(trs(&n.text)));
    }
    Some(
        with_rect(div().id("budget-notice"), || "budget".to_string())
            .w_full()
            .flex()
            .border_1()
            .border_color(c("line"))
            .bg(c("panel"))
            .child(div().w(px(3.)).flex_shrink_0().bg(c("warn")))
            .child(body.child(acts))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn draws_budget_notice_and_nothing_when_off() {
        let v: Value = serde_json::from_str(
            r#"{"head":"Task budget of $5 reached","text":"Estimated spend is $5.12. Autonomous turns are paused until you choose how to proceed.",
            "buttons":[{"label":"Raise budget to $10","action":"budget-raise","value":"10","primary":true},
                       {"label":"Continue unlimited","action":"budget-unlimited","value":"","primary":false},
                       {"label":"Stop","action":"budget-stop","value":"","primary":false}]}"#,
        )
        .unwrap();
        let n = parse(&v).unwrap();
        assert_eq!(n.head, "Task budget of $5 reached");
        assert_eq!(n.buttons.len(), 3);
        assert_eq!(n.buttons[0], ("Raise budget to $10".into(), "budget-raise".into(), "10".into(), true));
        assert_eq!(n.buttons[1], ("Continue unlimited".into(), "budget-unlimited".into(), String::new(), false));
        assert_eq!(n.buttons[2], ("Stop".into(), "budget-stop".into(), String::new(), false));
        assert_eq!(parse(&Value::Null), None);
        assert_eq!(parse(&serde_json::json!({"head": ""})), None);
        let icons: serde_json::Map<String, Value> = serde_json::from_str(include_str!("../../../../assets/icons.json")).unwrap();
        assert!(icons.contains_key("pause"));
    }
}
