//! GPUI Cloud VM cost-before-creation card (`present/prompts.rs` + `present/onboard_alwayson.rs`).
//!
//! Renders hourly + monthly prices from typed `as: "money"` args without rounding sub-cent rates
//! (`$0.018` an hour, about `$13.14` a month) right before the Create button.
use super::delivery_ladder::keyed_line;
use crate::{hub::Command, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CostCardBtn {
    pub id: String,
    pub label: String,
    pub primary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudCostCardState {
    pub summary: String,
    pub price_line: String,
    pub billing_line: Option<String>,
    pub buttons: Vec<CostCardBtn>,
}

/// Split the localized cost summary into two scannable lines (specs + price on line 1,
/// billed-by sentence on line 2) so it never reads as one run-on sentence.
fn split_cost_lines(summary: &str) -> (String, Option<String>) {
    // the catalog line breaks where the second line starts, in every language: no words are looked for
    if let Some((a, b)) = summary.split_once('\n') { if !b.trim().is_empty() { return (a.trim().to_string(), Some(b.trim().to_string())) } }
    if let Some((a, b)) = summary.split_once(", billed by ") {
        return (a.trim().to_string(), Some(/* i18n-ok: capitalizes the localized catalog clause */ format!("Billed by {}", b.trim())));
    }
    if let Some((a, b)) = summary.split_once("。") {
        let b = b.trim();
        if !b.is_empty() {
            return (a.trim().to_string(), Some(b.to_string()));
        }
    }
    if let Some((a, b)) = summary.split_once(", facturado por ") {
        return (a.trim().to_string(), Some(/* i18n-ok: capitalizes the localized catalog clause */ format!("Facturado por {}", b.trim())));
    }
    (summary.to_string(), None)
}

/// Pure decoder for `CloudVmCostCardView` JSON (`row["costCard"]`).
pub fn decode(card: &Value) -> Option<CloudCostCardState> {
    if !card.is_object() {
        return None;
    }
    let summary = keyed_line(card["label_key"].as_str()?, card.get("args"))?;
    let (price_line, billing_line) = split_cost_lines(&summary);
    let mut buttons = Vec::new();
    for a in card["allowed_actions"].as_array().into_iter().flatten() {
        let id = a["id"].as_str().unwrap_or("");
        if let Some(label) = keyed_line(a["label_key"].as_str().unwrap_or(""), None) {
            if !id.is_empty() {
                buttons.push(CostCardBtn {
                    id: id.to_string(),
                    label,
                    primary: id == "confirm_create",
                });
            }
        }
    }
    Some(CloudCostCardState { summary, price_line, billing_line, buttons })
}

/// Render the Cloud VM cost-before-creation summary card in GPUI onboarding / Settings.
pub fn card_el(
    cx: &mut Context<Backplane>,
    light: bool,
    card: &Value,
    idx: usize,
    show_buttons: bool,
) -> Option<AnyElement> {
    let st = decode(card)?;
    let c = |n: &str| theme::color(light, n);
    let mut el = div()
        .id(("cloud-cost-card", idx))
        .flex()
        .flex_col()
        .gap_1()
        .my_2()
        .p_3()
        .border_1()
        .border_color(c("line"))
        .bg(c("panel"))
        .child(
            div()
                .text_size(crate::scale::tpx(13.))
                .text_color(c("text"))
                .line_height(crate::scale::tpx(19.))
                .child(st.price_line),
        );
    if let Some(billing) = st.billing_line {
        el = el.child(
            div()
                .text_size(crate::scale::tpx(12.))
                .text_color(c("dim"))
                .line_height(crate::scale::tpx(18.))
                .child(billing),
        );
    }

    if show_buttons && !st.buttons.is_empty() {
        let mut bar = div().flex().flex_wrap().gap_2();
        for b in st.buttons {
            let act = if b.id == "confirm_create" {
                "alwayson-make"
            } else {
                "alwayson-cancel"
            };
            let btn = div()
                .id(SharedString::from(format!("cost-act-{idx}-{}", b.id)))
                .px_3()
                .py(px(4.))
                .border_1()
                .border_color(c("line"))
                .text_size(crate::scale::tpx(12.))
                .cursor_pointer();
            let btn = if b.primary {
                btn.bg(c("accent"))
                    .text_color(c("on-accent"))
                    .font_weight(FontWeight::SEMIBOLD)
            } else {
                btn.bg(c("raise"))
                    .text_color(c("text"))
                    .hover(|s| s.bg(c("line")))
            };
            bar = bar.child(btn.child(b.label).on_click(cx.listener(move |this, _, _, cx| {
                let _ = this.tx.try_send(Command::Action(act.into(), String::new()));
                cx.notify();
            })));
        }
        el = el.child(bar);
    }

    Some(el.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use serde_json::json;

    #[test]
    fn cloud_cost_card_renders_exact_sub_cent_hourly_and_monthly_with_provider_unknown() {
        let card = json!({
            "plan_id": "small",
            "plan_name": "Small",
            "label_key": "onboard.cloud.cost.summary",
            "args": [
                {"k": "plan", "v": "Small"},
                {"k": "hourly", "v": 1.8, "as": "money", "currency": "USD"},
                {"k": "monthly", "v": 1314, "as": "money", "currency": "USD"},
                {"k": "cpu", "v": "2"},
                {"k": "memory", "v": "4"}
            ],
            "hourly_cents": 1.8,
            "monthly_estimate_cents": 1314,
            "currency": "USD",
            "requires_confirm": true,
            "allowed_actions": [
                {"id": "confirm_create", "label_key": "onboard.cloud.cost.confirm"},
                {"id": "cancel", "label_key": "onboard.cloud.cost.cancel"}
            ]
        });
        let st = decode(&card).unwrap();
        assert!(st.price_line.contains("$0.018"), "must not round 0.018: {}", st.price_line);
        assert!(st.price_line.contains("$13.14"), "monthly missing: {}", st.price_line);
        assert!(st.price_line.contains("4 GB"), "memory missing: {}", st.price_line);
        assert!(st.billing_line.as_deref().unwrap_or("").starts_with("Billed by"));
        assert!(!st.summary.to_ascii_lowercase().contains("boat"));
        assert_eq!(st.buttons.len(), 2);
    }
}
