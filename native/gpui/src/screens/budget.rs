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
    view_for(cx, light, v, "budget")
}

pub fn view_for(cx: &mut Context<Backplane>, light: bool, v: &Value, kind: &'static str) -> Option<AnyElement> {
    let n = parse(v)?;
    let c = |k: &str| theme::color(light, k);
    let top = div()
        .flex()
        .items_center()
        .gap_2()
        .child(ic(light, "pause", 14., "warn"))
        .child(crate::ui::flex_label().text_size(crate::scale::tpx(13.)).font_weight(FontWeight::SEMIBOLD).text_color(c("text")).child(trs(&n.head)));
    let mut acts = crate::ui::action_row().gap_2().mt_1();
    for (i, (label, action, value, primary)) in n.buttons.into_iter().enumerate() {
        let key = format!("{kind}:{action}");
        let btn = with_rect(crate::ui::compact_action().id(SharedString::from(format!("{kind}-{i}"))), move || key)
            .px_3()
            .py_1()
            .text_size(crate::scale::tpx(12.))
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
        body = body.child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(trs(&n.text)));
    }
    let notice_id = SharedString::from(format!("{kind}-notice"));
    let rect_key = kind.to_string();
    Some(
        with_rect(div().id(notice_id), move || rect_key)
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

    #[test]
    fn draws_quota_notice_with_continue_and_stop() {
        let v: Value = serde_json::from_str(
            r#"{"head":"Paused at 80% of 5-hour usage limit","text":"Account 5-hour usage is at 82% (resets 14:00, keeping 20% in reserve). Unattended turns are paused until reset or you continue anyway.",
            "buttons":[{"label":"Continue anyway","action":"quota-continue","value":"","primary":true},
                       {"label":"Stop","action":"quota-stop","value":"","primary":false}]}"#,
        )
        .unwrap();
        let n = parse(&v).unwrap();
        assert_eq!(n.head, "Paused at 80% of 5-hour usage limit");
        assert_eq!(n.buttons.len(), 2);
        assert_eq!(n.buttons[0], ("Continue anyway".into(), "quota-continue".into(), String::new(), true));
        assert_eq!(n.buttons[1], ("Stop".into(), "quota-stop".into(), String::new(), false));
    }
}
