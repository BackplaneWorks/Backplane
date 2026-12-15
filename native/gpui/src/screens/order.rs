//! A buy thread's Order card: `thread.order` from the hub (settings/order.rs `card`), null for any other thread.
//! The hub decides everything: the steps and which is on, the line, the total with its customs line, and Buy now's link
//! (only while the quote can be paid). Buy now opens that link in the browser, as the phones do.
use crate::{i18n::{tf, trs}, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Card { pub name: String, pub steps: Vec<(String, String)>, pub line: String, pub waiting: bool, pub total: String, pub customs: String, pub pay: String, pub label: String, pub requote: bool, pub lead_days: u64, pub estimate_warnings: String, pub cancellable: bool, pub dismissable: bool }

pub fn parse(order: &Value) -> Option<Card> {
    if !order.is_object() { return None; }
    Some(Card {
        name: string(order, "name"),
        steps: order["steps"].as_array().into_iter().flatten().map(|s| (string(s, "label"), string(s, "mark"))).collect(),
        line: string(order, "line"), waiting: order["waiting"].as_bool().unwrap_or(false),
        total: string(order, "total"), customs: string(order, "customs"),
        pay: string(order, "pay"), label: string(order, "label"), requote: order["requote"].as_bool().unwrap_or(false),
        lead_days: order["lead_days"].as_u64().unwrap_or(0),
        estimate_warnings: string(order, "estimate_warnings"),
        cancellable: order["cancellable"].as_bool().unwrap_or(false),
        dismissable: order["dismissable"].as_bool().unwrap_or(false),
    })
}

/// Only an http(s) link is opened: anything else the hub sent is drawn without a button.
pub fn payable(card: &Card) -> bool { card.pay.starts_with("https://") || card.pay.starts_with("http://") }

/// What Re-quote tells the agent: the parts could not be priced for lack of a distributor answer; make a new quote.
/* i18n-ok: a message to the agent, never drawn */ pub const REQUOTE_TEXT: &str = "Make a new quote: the parts could not be priced a moment ago (sourcing was unavailable); nothing needs to change on the board.";
/// The request a Re-quote press sends (as the composer's Send does); `thread` is the window's key, `<hub>|<id>`.
pub fn requote_request(thread: &str) -> Value { serde_json::json!({"thread": thread.rsplit('|').next().unwrap_or(""), "text": REQUOTE_TEXT, "mode": "steer"}) }
pub const REQUOTE_TAG: u64 = 0xF1_0000_0000;
/// The request a Cancel / Dismiss press sends to `order.cancel`; `thread` is the window's key, `<hub>|<id>`.
pub fn cancel_request(thread: &str) -> Value { serde_json::json!({"thread": thread.rsplit('|').next().unwrap_or("")}) }
pub const CANCEL_TAG: u64 = 0xF1_0000_0001;

/// Summarize pre-flight fab stock readiness from `mgmt.bom.<digest>` for display on the Order card.
/// Returns `(tone, text)` where tone is `"bad"`, `"warn"`, `"dim"`, or `"ok"`.
pub fn bom_readiness_banner(bom: &Value) -> Option<(&'static str, String)> {
    let r = bom.get("readiness").filter(|v| v.is_object())?;
    let total = r["total"].as_u64().unwrap_or(0);
    if total == 0 { return None }
    let out = r["out"].as_u64().unwrap_or(0);
    let low = r["low"].as_u64().unwrap_or(0);
    let unknown = r["unknown"].as_u64().unwrap_or(0);
    let unassigned = r["unassigned"].as_u64().unwrap_or(0);
    let checking = r["checking"].as_u64().unwrap_or(0);
    let extended = r["extended"].as_u64().unwrap_or(0);
    let no_fee = r["basic"].as_u64().unwrap_or(0) + r["preferred"].as_u64().unwrap_or(0);
    if out > 0 || unknown > 0 || unassigned > 0 || low > 0 {
        let mut bits: Vec<String> = Vec::new();
        if out > 0 { bits.push(format!("{out} {}", trs("out of stock"))); } // i18n-ok: formatted with trs label
        if low > 0 { bits.push(format!("{low} {}", trs("low stock"))); } // i18n-ok: formatted with trs label
        if unknown > 0 { bits.push(format!("{unknown} {}", trs("not in fab stock"))); } // i18n-ok: formatted with trs label
        if unassigned > 0 { bits.push(format!("{unassigned} {}", trs("missing part number"))); } // i18n-ok: formatted with trs label
        if extended > 0 { bits.push(format!("{extended} {}", trs("extended"))); } // i18n-ok: formatted with trs label
        let tone = if out > 0 { "bad" } else { "warn" };
        return Some((tone, format!("{}: {}", trs("Parts check"), bits.join(" · "))));
    }
    if checking > 0 {
        return Some(("dim", format!("{} ({checking}/{total})", trs("Checking fab stock…")))); // i18n-ok: formatted with trs label
    }
    let detail = if extended > 0 {
        format!("{no_fee} {} · {extended} {}", trs("no-fee"), trs("extended")) // i18n-ok: formatted with trs labels
    } else {
        format!("{no_fee} {}", trs("no-fee")) // i18n-ok: formatted with trs label
    };
    Some(("ok", format!("✓ {total} {} ({detail})", trs("BOM lines in fab stock")))) // i18n-ok: formatted with trs label
}

pub fn view(cx: &mut Context<Backplane>, light: bool, order: &Value, bom: &Value) -> Option<AnyElement> {
    let card = parse(order)?;
    let c = |n: &str| theme::color(light, n);
    let steps = div().flex().flex_wrap().gap_1().items_center().children(card.steps.iter().enumerate().map(|(i, (label, mark))| {
        let (fg, bold) = match mark.as_str() { "done" => (c("dim"), false), "on" => (c("accent"), true), _ => (c("faint"), false) };
        /* i18n-ok: a mark and the hub's step, drawn through trs */ let t = if mark == "done" { format!("✓ {}", trs(label)) } else { trs(label) };
        div().flex().gap_1().items_center().text_size(crate::scale::tpx(11.)).text_color(fg).when(bold, |d| d.font_weight(FontWeight::BOLD))
            .when(i > 0, |d| d.child(div().text_color(c("faint")).child("›"))).child(t).into_any_element()
    }).collect::<Vec<_>>());
    let mut head = div().flex().items_center().justify_between().gap_2()
        .child(div().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(13.)).child(if card.name.is_empty() { trs("Order") } else { tf("gpui.order.named", &[("name", card.name.as_str().into())]) }));
    if card.cancellable || card.dismissable {
        let lbl = if card.cancellable { trs("Cancel") } else { trs("Dismiss") };
        /* i18n-ok: a ui: id is what drivers press */ head = head.child(crate::ui::with_rect(div().id("order-cancel"), || "ui:Cancel order".to_string())
            .px_2().py(px(2.)).text_size(crate::scale::tpx(11.)).text_color(c("dim")).bg(c("raise")).border_1().border_color(c("line"))
            .cursor_pointer().hover(|s| s.bg(c("panel")).text_color(c("text")).border_color(c("danger")))
            .child(lbl)
            .on_click(cx.listener(move |this, _, _, cx| {
                let r = cancel_request(&this.selected);
                let _ = this.tx.try_send(crate::hub::Command::Ask("order.cancel".into(), r, CANCEL_TAG));
                cx.notify();
            })));
    }
    let mut col = div().id("order-card").flex().flex_col().gap_2().p_3().bg(c("panel")).border_1().border_color(c("line"))
        .child(head)
        .child(steps)
        .child(div().text_size(crate::scale::tpx(12.)).text_color(if card.waiting { c("dim") } else { c("text") }).child(trs(&card.line)));
    if let Some((tone, text)) = bom_readiness_banner(bom) {
        let show_btn = matches!(tone, "bad" | "warn");
        col = col.child(div().flex().items_center().gap_2().px_2().py_1().border_l_2().border_color(c(tone)).bg(c("raise")).text_size(crate::scale::tpx(11.))
            .child(div().flex_1().min_w_0().text_color(c(tone)).child(text))
            .when(show_btn, |d| d.child(div().id("order-review-bom").flex_shrink_0().px_2().py(px(1.)).border_1().border_color(c("line")).bg(c("panel")).text_color(c("text")).cursor_pointer().hover(|s| s.bg(c("bg")))
                .child(trs("Review BOM")).on_click(cx.listener(|this, _, _, cx| crate::screens::mgmt::open_bom_issues(this, cx))))));
    }
    if !card.total.is_empty() {
        col = col.child(div().flex().flex_col().gap_1().child(div().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(14.)).child(card.total.clone()))
            .children((!card.customs.is_empty()).then(|| div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(trs(&card.customs)))));
    }
    if card.lead_days > 0 {
        col = col.child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(tf("order.lead.days", &[("days", card.lead_days.into())])));
    }
    if !card.estimate_warnings.is_empty() {
        col = col.child(div().px_2().py_1().border_l_2().border_color(c("warn")).bg(c("raise")).text_size(crate::scale::tpx(11.)).text_color(c("warn"))
            .child(tf("order.estimate.warnings", &[("warnings", card.estimate_warnings.as_str().into())])));
    }
    if payable(&card) {
        let link = card.pay.clone();
        let label = if card.label.is_empty() { trs("Buy now") } else { trs(&card.label) };
        /* i18n-ok: a ui: id is what drivers press */ col = col.child(div().flex().child(crate::ui::with_rect(div().id("order-pay"), || "ui:Buy now".to_string()).px_3().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer()
            .bg(c("accent")).text_color(c("on-accent")).border_1().border_color(c("accent")).child(label)
            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&link)))));
    }
    if card.requote {
        /* i18n-ok: a ui: id is what drivers press */ col = col.child(div().flex().child(crate::ui::with_rect(div().id("order-requote"), || "ui:Re-quote".to_string()).px_3().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer()
            .bg(c("accent")).text_color(c("on-accent")).border_1().border_color(c("accent")).child(tf("gpui.order.requote", &[]))
            .on_click(cx.listener(move |this, _, _, cx| { let r = requote_request(&this.selected); let _ = this.tx.try_send(crate::hub::Command::Ask("turn.start".into(), r, REQUOTE_TAG)); cx.notify(); }))));
    }
    Some(col.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test] fn requote_is_the_hubs_and_sends_a_steer_turn() {
        let v: Value = serde_json::from_str(r#"{"name":"b","steps":[],"line":"x","waiting":false,"total":"$1","customs":"","pay":"","label":"","requote":true}"#).unwrap();
        let c = parse(&v).unwrap(); assert!(c.requote && !payable(&c), "no Buy now beside Re-quote");
        let r = requote_request("hub|t_9"); assert_eq!(r["thread"], "t_9"); assert_eq!(r["mode"], "steer"); assert!(r["text"].as_str().unwrap().contains("new quote"));
        assert!(!parse(&serde_json::json!({"name":"b"})).unwrap().requote);
    }
    #[test] fn a_thread_without_an_order_has_no_card() { assert_eq!(parse(&Value::Null), None); }
    #[test] fn the_card_is_the_hubs() {
        let v: Value = serde_json::from_str(r#"{"name":"Main board","steps":[{"label":"Details","mark":"done"},{"label":"Quote","mark":"on"},{"label":"Pay","mark":""}],
            "line":"Quoted. Buy now to place the order.","waiting":false,"total":"$27.20","customs":"Includes import VAT and duties: nothing to pay on delivery.","pay":"http://127.0.0.1:3871/q/q_1?t=x","label":"Buy now · $27.20"}"#).unwrap();
        let c = parse(&v).unwrap();
        assert_eq!(c.steps[1], ("Quote".into(), "on".into())); assert_eq!(c.total, "$27.20"); assert!(payable(&c));
        assert_eq!(c.lead_days, 0); assert_eq!(c.estimate_warnings, "");
        let mut v_extra = v.clone(); v_extra["lead_days"] = serde_json::json!(9); v_extra["estimate_warnings"] = serde_json::json!("thin board");
        let c_extra = parse(&v_extra).unwrap();
        assert_eq!(c_extra.lead_days, 9); assert_eq!(c_extra.estimate_warnings, "thin board");
        let mut v2 = v.clone(); v2["pay"] = "".into(); assert!(!payable(&parse(&v2).unwrap()), "no link, no button");
        v2["pay"] = "javascript:alert(1)".into(); assert!(!payable(&parse(&v2).unwrap()), "only http(s) opens");
    }
    #[test] fn cancel_and_dismiss_flags_parse_and_build_cancel_request() {
        let c = parse(&serde_json::json!({"name":"Main","cancellable":true,"dismissable":false})).unwrap();
        assert!(c.cancellable && !c.dismissable);
        let d = parse(&serde_json::json!({"name":"Main","cancellable":false,"dismissable":true})).unwrap();
        assert!(!d.cancellable && d.dismissable);
        assert_eq!(cancel_request("hub|t_42"), serde_json::json!({"thread": "t_42"}));
        assert_eq!(cancel_request("t_42"), serde_json::json!({"thread": "t_42"}));
    }
    #[test] fn bom_readiness_banner_surfaces_stock_blockers_before_checkout() {
        assert_eq!(bom_readiness_banner(&Value::Null), None);
        let bad = serde_json::json!({"readiness": {"total": 10, "out": 2, "low": 1, "unknown": 1, "unassigned": 1, "extended": 3, "basic": 5, "preferred": 0}});
        let (tone, text) = bom_readiness_banner(&bad).unwrap();
        assert_eq!(tone, "bad");
        assert!(text.contains("2 ") && text.contains("out of stock") && text.contains("missing part number"));
        let ok = serde_json::json!({"readiness": {"total": 12, "in_stock": 12, "out": 0, "low": 0, "unknown": 0, "unassigned": 0, "checking": 0, "basic": 8, "preferred": 2, "extended": 2}});
        let (tone_ok, text_ok) = bom_readiness_banner(&ok).unwrap();
        assert_eq!(tone_ok, "ok");
        assert!(text_ok.contains("12") && text_ok.contains("10 "));
    }
}
