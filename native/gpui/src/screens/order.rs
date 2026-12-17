//! A buy thread's Order card: `thread.order` from the hub (settings/order.rs `card`), null for any other thread.
//! The hub decides everything: the steps and which is on, the line, the total with its customs line, and Buy now's link
//! (only while the quote can be paid), and the boards' specs once quoted. Above Buy now an optional box takes notes for manufacturing:
//! with notes, Buy now asks the hub to send them (`order.notes`) and opens the link only once the order server has them; without, it
//! opens the link at once, as the phones do.
use super::composer::Composer;
use crate::{i18n::{tf, trs}, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;

/// A board's specs as the hub says them: its name and (label, value) rows, both English words drawn through trs.
pub type Spec = (String, Vec<(String, String)>);
#[derive(Debug, Clone, PartialEq)]
pub struct Card { pub name: String, pub steps: Vec<(String, String)>, pub line: String, pub waiting: bool, pub total: String, pub customs: String, pub pay: String, pub label: String, pub requote: bool, pub stale: bool, pub requote_text: String, pub lead_days: u64, pub estimate_warnings: String, pub cancellable: bool, pub dismissable: bool, pub specs: Vec<Spec> }

/// Local to this window and thread. Remember only a digest, never a checkout URL.
/// A new question, quote or payment state opens the card again.
#[derive(Default)]
pub struct Folded(std::collections::HashMap<String, u64>);

fn digest(order: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    order.hash(&mut h);
    h.finish()
}
impl Folded {
    pub fn contains(&self, thread: &str, order: &Value) -> bool {
        self.0.get(thread).is_some_and(|v| *v == digest(order))
    }
    fn sync(&mut self, thread: &str, order: &Value) {
        if !self.contains(thread, order) { self.0.remove(thread); }
    }
    fn toggle(&mut self, thread: &str, key: u64) {
        if self.0.remove(thread) != Some(key) { self.0.insert(thread.to_owned(), key); }
    }
}

/// The notes box of the card on screen: which thread it is for, what the hub said when it did not take them, and whether Buy now waits on it.
#[derive(Default)]
pub struct Notes { pub thread: String, pub input: Option<Entity<Composer>>, pub error: String, pub busy: bool }
/// The order server keeps at most this many characters of notes.
pub const NOTES_MAX: usize = 2000;
pub const NOTES_TAG: u64 = 0xF1_0000_0002;

pub fn parse(order: &Value) -> Option<Card> {
    if !order.is_object() { return None; }
    Some(Card {
        name: string(order, "name"),
        steps: order["steps"].as_array().into_iter().flatten().map(|s| (string(s, "label"), string(s, "mark"))).collect(),
        line: string(order, "line"), waiting: order["waiting"].as_bool().unwrap_or(false),
        total: string(order, "total"), customs: string(order, "customs"),
        pay: string(order, "pay"), label: string(order, "label"), requote: order["requote"].as_bool().unwrap_or(false),
        stale: order["stale"].as_bool().unwrap_or(false), requote_text: string(order, "requote_text"),
        lead_days: order["lead_days"].as_u64().unwrap_or(0),
        estimate_warnings: string(order, "estimate_warnings"),
        cancellable: order["cancellable"].as_bool().unwrap_or(false),
        dismissable: order["dismissable"].as_bool().unwrap_or(false),
        specs: order["specs"].as_array().into_iter().flatten().map(|b| (string(b, "name"), b["rows"].as_array().into_iter().flatten().map(|r| (string(r, "label"), string(r, "value"))).collect())).collect(),
    })
}

/// What Buy now does with the box's text: None opens the link at once (no notes); Some(Err) is a line to show (too long); Some(Ok) asks the hub.
pub fn pay_request(thread: &str, notes: &str) -> Option<Result<Value, ()>> {
    let t = notes.trim(); if t.is_empty() { return None }
    if t.chars().count() > NOTES_MAX { return Some(Err(())) }
    Some(Ok(serde_json::json!({"thread": thread.rsplit('|').next().unwrap_or(""), "notes": t})))
}
/// The box for the card's thread, made when a payable card shows and new for another thread (its text is that quote's only).
pub fn sync(this: &mut Backplane, cx: &mut Context<Backplane>) {
    this.screens.folded_orders.sync(&this.selected, &this.data["thread"]["order"]);
    let pays = parse(&this.data["thread"]["order"]).is_some_and(|c| payable(&c));
    if !pays { if this.screens.order_notes.thread != this.selected { this.screens.order_notes = Notes::default(); } return }
    if this.screens.order_notes.thread == this.selected && this.screens.order_notes.input.is_some() { return }
    let input = cx.new(|cx| Composer::with_context(cx, "ImpInput"));
    input.update(cx, |i, _| i.set_placeholder(&tf("gpui.order.notes.hint", &[])));
    cx.observe(&input, |_, _, cx| cx.notify()).detach();
    this.screens.order_notes = Notes { thread: this.selected.clone(), input: Some(input), error: String::new(), busy: false };
}
/// Whether a link pressed in the thread is its Order card's Buy now (the quote message carries the same link).
pub fn is_card_pay(order: &Value, href: &str) -> bool { parse(order).is_some_and(|c| payable(&c) && c.pay == href) }
/// Buy now, from the card or the quote message: with notes in the box they go to the hub first, else the link opens at once.
pub fn pay(this: &mut Backplane, link: &str, cx: &mut Context<Backplane>) {
    if this.screens.order_notes.busy { return }
    let text = this.screens.order_notes.input.as_ref().map(|i| i.read(cx).content.to_string()).unwrap_or_default();
    match pay_request(&this.selected, &text) {
        None => { this.screens.order_notes.error.clear(); cx.open_url(link) }
        Some(Err(())) => this.screens.order_notes.error = tf("gpui.order.notes.long", &[("max", (NOTES_MAX as u64).into())]),
        Some(Ok(p)) => { this.screens.order_notes.error.clear(); this.screens.order_notes.busy = true; let _ = this.tx.try_send(crate::hub::Command::Ask("order.notes".into(), p, NOTES_TAG)); }
    }
    cx.notify();
}
/// The hub's answer to `order.notes`: the link opens only once the notes are with the order server; otherwise the card says why.
pub fn answered(this: &mut Backplane, tag: u64, reply: &Value, cx: &mut Context<Backplane>) -> bool {
    if tag != NOTES_TAG { return false }
    let n = &mut this.screens.order_notes; n.busy = false;
    let link = reply["result"]["pay"].as_str().unwrap_or("");
    if reply["ok"] == true && (link.starts_with("https://") || link.starts_with("http://")) { n.error.clear(); cx.open_url(link) }
    else { n.error = if reply["ok"] == true { tf("gpui.order.notes.failed", &[]) } else { crate::hub::rpc_error(reply) } }
    cx.notify(); true
}
fn specs_view(light: bool, specs: &[Spec]) -> Option<AnyElement> {
    if specs.is_empty() { return None }
    let c = |n: &str| theme::color(light, n);
    Some(div().id("order-specs").flex().flex_col().gap_2().children(specs.iter().map(|(name, rows)| {
        div().flex().flex_col().gap(px(2.)).text_size(crate::scale::tpx(11.))
            .when(!name.is_empty(), |d| d.child(div().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(12.)).child(name.clone())))
            .children(rows.iter().map(|(l, v)| div().flex().gap_2().child(div().w(crate::scale::tpx(120.)).flex_shrink_0().text_color(c("dim")).child(trs(l))).child(div().text_color(c("text")).child(trs(v))).into_any_element()))
            .into_any_element()
    }).collect::<Vec<_>>()).into_any_element())
}

/// Only an http(s) link is opened: anything else the hub sent is drawn without a button.
pub fn payable(card: &Card) -> bool { card.pay.starts_with("https://") || card.pay.starts_with("http://") }

/// What Re-quote tells the agent: the parts could not be priced for lack of a distributor answer; make a new quote.
/* i18n-ok: a message to the agent, never drawn */ pub const REQUOTE_TEXT: &str = "Make a new quote: the parts could not be priced a moment ago (sourcing was unavailable); nothing needs to change on the board.";
/// What Re-quote tells the agent when the design changed after the quote was made.
/* i18n-ok: a message to the agent, never drawn */ pub const REQUOTE_STALE_TEXT: &str = "Export the latest design files and make a new quote: the design changed after the last quote.";
/// Action buttons shown on the card, in display order: Re-quote always comes ahead of Buy when both apply (stale quote).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action { Requote { primary: bool }, Buy { primary: bool } }
pub fn actions(card: &Card) -> Vec<Action> {
    let mut out = Vec::new();
    let can_pay = payable(card);
    if card.requote { out.push(Action::Requote { primary: true }); }
    if can_pay { out.push(Action::Buy { primary: !card.requote }); }
    out
}
/// The request a Re-quote press sends (as the composer's Send does); `thread` is the window's key, `<hub>|<id>`.
pub fn requote_request(thread: &str) -> Value { serde_json::json!({"thread": thread.rsplit('|').next().unwrap_or(""), "text": REQUOTE_TEXT, "mode": "steer"}) }
/// The request a Re-quote press sends for a specific card (uses the hub's `requote_text`, else stale vs unavailable text).
pub fn requote_request_for(thread: &str, card: &Card) -> Value {
    let text = if !card.requote_text.is_empty() { card.requote_text.as_str() } else if card.stale { REQUOTE_STALE_TEXT } else { REQUOTE_TEXT };
    serde_json::json!({"thread": thread.rsplit('|').next().unwrap_or(""), "text": text, "mode": "steer"})
}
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

pub fn view(cx: &mut Context<Backplane>, light: bool, order: &Value, bom: &Value, notes: &Notes, folded: bool) -> Option<AnyElement> {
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
    let key = digest(order);
    let toggle = div().id("order-fold").cursor_pointer().px_2().py_1().text_size(crate::scale::tpx(12.)).text_color(c("accent"))
        .hover(|s| s.bg(c("raise")))
        .child(if folded { trs("Expand") } else { trs("Collapse") })
        .on_click(cx.listener(move |this, _, _, cx| {
            this.screens.folded_orders.toggle(&this.selected, key);
            cx.notify();
        }));
    if folded {
        return Some(head.px_3().py_1().bg(c("panel")).child(card.total).child(toggle).into_any_element())
    }
    head = head.child(toggle);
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
    let line_el = if card.stale && !card.waiting {
        div().px_2().py_1().border_l_2().border_color(c("warn")).bg(c("raise")).text_size(crate::scale::tpx(12.)).text_color(c("warn")).child(trs(&card.line))
    } else {
        div().text_size(crate::scale::tpx(12.)).text_color(if card.waiting { c("dim") } else { c("text") }).child(trs(&card.line))
    };
    let mut col = div().id("order-body").max_h(px(260.)).overflow_y_scroll().flex().flex_col().gap_2()
        .child(steps)
        .child(line_el);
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
    if let Some(s) = specs_view(light, &card.specs) { col = col.child(s); }
    if payable(&card) {
        if let Some(input) = notes.input.clone() {
            col = col.child(div().flex().flex_col().gap_1().child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(tf("gpui.order.notes", &[])))
                .child(div().id("order-notes").w_full().px_2().py_1().border_1().border_color(c("line")).bg(c("view")).child(input)));
        }
        if !notes.error.is_empty() { col = col.child(div().text_size(crate::scale::tpx(11.)).text_color(c("bad")).child(trs(&notes.error))); }
    }
    let btns = actions(&card);
    if !btns.is_empty() {
        let mut row = div().flex().flex_wrap().items_center().gap_2();
        for a in btns {
            match a {
                Action::Requote { primary } => {
                    let req_card = card.clone();
                    /* i18n-ok: a ui: id is what drivers press */ let btn = crate::ui::with_rect(div().id("order-requote"), || "ui:Re-quote".to_string()).px_3().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer()
                        .when(primary, |d| d.bg(c("accent")).text_color(c("on-accent")).border_1().border_color(c("accent")))
                        .when(!primary, |d| d.bg(c("raise")).text_color(c("text")).border_1().border_color(c("line")).hover(|s| s.bg(c("panel"))))
                        .child(tf("gpui.order.requote", &[]))
                        .on_click(cx.listener(move |this, _, _, cx| { let r = requote_request_for(&this.selected, &req_card); let _ = this.tx.try_send(crate::hub::Command::Ask("turn.start".into(), r, REQUOTE_TAG)); cx.notify(); }));
                    row = row.child(btn);
                }
                Action::Buy { primary } => {
                    let link = card.pay.clone();
                    let label = if card.label.is_empty() { trs("Buy now") } else { trs(&card.label) };
                    let busy = notes.busy;
                    /* i18n-ok: a ui: id is what drivers press */ let btn = crate::ui::with_rect(div().id("order-pay"), || "ui:Buy now".to_string()).px_3().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer()
                        .when(primary, |d| d.bg(c("accent")).text_color(c("on-accent")).border_1().border_color(c("accent")))
                        .when(!primary, |d| d.bg(c("raise")).text_color(c("text")).border_1().border_color(c("line")).hover(|s| s.bg(c("panel")).border_color(c("accent"))))
                        .when(busy, |d| d.opacity(0.6)).child(label)
                        .on_click(cx.listener(move |this, _, _, cx| pay(this, &link, cx)));
                    row = row.child(btn);
                }
            }
        }
        if payable(&card) && notes.busy {
            row = row.child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(tf("gpui.order.notes.sending", &[])));
        }
        col = col.child(row);
    }
    Some(div().id("order-card").flex().flex_col().gap_2().p_3().bg(c("panel")).border_1().border_color(c("line"))
        .child(head).child(col).into_any_element())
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
    #[test] fn stale_quote_offers_requote_ahead_of_buy_with_stale_prompt() {
        let v = serde_json::json!({
            "name": "Main",
            "line": "This quote is for files before the latest changes.",
            "total": "$27.20",
            "pay": "https://example.com/q/q_1?t=x",
            "label": "Buy now · $27.20",
            "stale": true,
            "requote": true
        });
        let c = parse(&v).unwrap();
        assert!(c.stale && c.requote && payable(&c));
        assert_eq!(actions(&c), vec![Action::Requote { primary: true }, Action::Buy { primary: false }]);
        let req = requote_request_for("hub|t_9", &c);
        assert_eq!(req["thread"], "t_9");
        assert_eq!(req["mode"], "steer");
        assert_eq!(req["text"], REQUOTE_STALE_TEXT);
        let mut with_hub_text = v.clone();
        with_hub_text["requote_text"] = serde_json::json!("Custom hub prompt");
        assert_eq!(requote_request_for("hub|t_9", &parse(&with_hub_text).unwrap())["text"], "Custom hub prompt");
        let fresh = parse(&serde_json::json!({"name":"Main","pay":"https://example.com/q/q_1?t=x"})).unwrap();
        assert_eq!(actions(&fresh), vec![Action::Buy { primary: true }]);
    }
    #[test] fn folding_is_local_and_a_changed_card_reopens() {
        let quote = serde_json::json!({"pay":"https://example.com/quote/1","total":"$5"});
        let mut folded = Folded::default();
        folded.toggle("a", digest(&quote));
        folded.sync("a", &quote);
        assert!(folded.contains("a", &quote) && !folded.contains("b", &quote));
        let next = serde_json::json!({"pay":"https://example.com/quote/2","total":"$5"});
        assert!(!folded.contains("a", &next));
        folded.sync("a", &next);
        assert!(!folded.contains("a", &quote));
        folded.toggle("a", digest(&quote));
        folded.toggle("a", digest(&quote));
        assert!(!folded.contains("a", &quote));
    }
    #[test] fn a_thread_without_an_order_has_no_card() { assert_eq!(parse(&Value::Null), None); }
    #[test] fn the_specs_are_the_hubs_and_notes_go_only_when_written() {
        let v = serde_json::json!({"name":"b","steps":[],"line":"x","pay":"https://s/q/q_1?t=x","label":"Buy now","specs":[{"name":"Main board","rows":[{"label":"Surface finish","value":"Lead-free HASL"},{"label":"Quantity","value":"5"}]}]});
        let c = parse(&v).unwrap(); assert_eq!(c.specs, vec![("Main board".to_string(), vec![("Surface finish".to_string(), "Lead-free HASL".to_string()), ("Quantity".to_string(), "5".to_string())])]);
        assert!(parse(&serde_json::json!({"name":"b"})).unwrap().specs.is_empty());
        assert!(is_card_pay(&v, "https://s/q/q_1?t=x") && !is_card_pay(&v, "https://elsewhere") && !is_card_pay(&Value::Null, "https://s/q/q_1?t=x"), "the message's Buy now is the card's");
        assert_eq!(pay_request("hub|t_9", "  \n "), None, "no notes: the link opens at once");
        assert_eq!(pay_request("hub|t_9", " lead-free only \n"), Some(Ok(serde_json::json!({"thread":"t_9","notes":"lead-free only"}))));
        assert_eq!(pay_request("t", &"x".repeat(NOTES_MAX)).map(|r| r.is_ok()), Some(true)); assert_eq!(pay_request("t", &"é".repeat(NOTES_MAX + 1)), Some(Err(())));
        assert_ne!(NOTES_TAG, REQUOTE_TAG); assert_ne!(NOTES_TAG, CANCEL_TAG);
    }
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
