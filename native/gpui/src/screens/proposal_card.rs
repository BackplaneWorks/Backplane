//! Suggested settings: the card of a `settings_proposal` ask, in its thread with the other asks (asks.rs). An agent proposes one setting or several (any that Settings has; never
//! a credential); the person reads each as current → proposed with what it does and its reason, unticks what they do not want, and accepts
//! the rest or declines the lot. Nothing is applied here: a press sends the ask's answer and the hub applies what is still current.
//!
//! The hub's ask carries `proposal: {reason, from, stale, items: [{key, label, page, current, proposed, effect, reason}]}`, every text already
//! as a person reads it. Answers: `<id>|accept` (every item), `<id>|accept:<key>,<key>` (the ticked ones), `<id>|decline`.
use crate::{i18n::{tf, trs}, string, theme, ui::with_rect, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// The most settings one proposal shows (the hub refuses more).
pub const MAX_ITEMS: usize = 24;

/// One proposed setting: `key` answers for it, the rest is what the person reads.
#[derive(Clone, Debug, PartialEq)]
pub struct Item { pub key: String, pub label: String, pub page: String, pub current: String, pub proposed: String, pub effect: String, pub reason: String }
/// A proposal as the hub's ask carries it. `stale`: its settings changed, so it can only be closed.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal { pub ask: String, pub reason: String, pub from: String, pub stale: bool, pub items: Vec<Item> }

/// A key that can travel in an answer: no separator of the answer's own.
fn key_ok(k: &str) -> bool { !k.is_empty() && k.len() <= 120 && !k.chars().any(|c| c == ',' || c == '|' || c == ':' || c.is_whitespace() || c.is_control()) }

/// The proposal of an ask, if it is a settings proposal with at least one item that can be answered for. An item with no key, or a key met
/// before, is dropped: it could not be told apart in the answer.
pub fn parse(ask: &Value) -> Option<Proposal> {
    let id = ask["id"].as_str().filter(|i| !i.is_empty())?;
    let p = ask.get("proposal").filter(|p| p.is_object())?;
    let mut seen: HashSet<&str> = HashSet::new();
    let items: Vec<Item> = p["items"].as_array().into_iter().flatten().filter_map(|i| {
        let key = i["key"].as_str().filter(|k| key_ok(k))?;
        if !seen.insert(key) { return None }
        let label = string(i, "label");
        Some(Item { key: key.to_string(), label: if label.is_empty() { key.to_string() } else { label }, page: string(i, "page"), current: string(i, "current"), proposed: string(i, "proposed"), effect: string(i, "effect"), reason: string(i, "reason") })
    }).take(MAX_ITEMS).collect();
    if items.is_empty() { return None }
    Some(Proposal { ask: id.to_string(), reason: string(p, "reason"), from: string(p, "from"), stale: p["stale"] == true, items })
}

/// What the person unticked, by ask (everything starts ticked). Kept on `Screens` as `proposals`.
/// `sent`: the proposal answered last, which the hub's next refusal is about; `refused`: what it said.
#[derive(Default)]
pub struct Ticks { off: HashMap<String, HashSet<String>>, sent: Option<String>, refused: Option<(String, String)> }
impl Ticks {
    pub fn is_on(&self, ask: &str, key: &str) -> bool { !self.off.get(ask).map_or(false, |s| s.contains(key)) }
    pub fn toggle(&mut self, ask: &str, key: &str) {
        if self.refused.as_ref().is_some_and(|(a, _)| a == ask) { self.refused = None; }
        let s = self.off.entry(ask.to_string()).or_default(); if !s.remove(key) { s.insert(key.to_string()); }
    }
    pub fn sent(&mut self, ask: &str) { self.sent = Some(ask.to_string()); self.refused = None; }
    /// The hub refused something: said on the proposal just answered, if one was (true).
    pub fn refuse(&mut self, msg: &str) -> bool { match self.sent.take() { Some(ask) => { self.refused = Some((ask, msg.to_string())); true } None => false } }
    pub fn refused_for(&self, ask: &str) -> Option<&str> { self.refused.as_ref().filter(|(a, _)| a == ask).map(|(_, m)| m.as_str()) }
    /// The ticked items' keys, in the proposal's order.
    pub fn selected<'a>(&self, p: &'a Proposal) -> Vec<&'a str> { p.items.iter().filter(|i| self.is_on(&p.ask, &i.key)).map(|i| i.key.as_str()).collect() }
    /// Forgets the asks that are no longer open (`open`: the ids of the thread's asks).
    pub fn prune(&mut self, open: &HashSet<String>) {
        self.off.retain(|k, _| open.contains(k));
        if self.refused.as_ref().is_some_and(|(k, _)| !open.contains(k)) { self.refused = None; }
        if self.sent.as_ref().is_some_and(|k| !open.contains(k)) { self.sent = None; }
    }
}

/// What the primary button sends: every item, the ticked ones, or nothing while none is ticked or the proposal is stale.
pub fn accept_value(p: &Proposal, st: &Ticks) -> Option<String> {
    if p.stale { return None }
    let sel = st.selected(p);
    if sel.is_empty() { None } else if sel.len() == p.items.len() { Some(format!("{}|accept", p.ask)) } else { Some(format!("{}|accept:{}", p.ask, sel.join(","))) }
}
/// What Decline (and Close on a stale one) sends.
pub fn decline_value(p: &Proposal) -> String { format!("{}|decline", p.ask) }
/// The primary button's words: "Accept" for a single setting, "Accept all" while every one is ticked, else how many.
pub fn primary_label(p: &Proposal, st: &Ticks) -> String {
    let n = st.selected(p).len();
    if p.items.len() == 1 { trs("Accept") } else if n == p.items.len() { trs("Accept all") } else { tf("gpui.proposal.accept.n", &[("n", n.into())]) }
}

fn tick(light: bool, on: bool) -> Div {
    let c = |n: &str| theme::color(light, n);
    let b = div().w(px(16.)).h(px(16.)).mt(px(2.)).flex_shrink_0().flex().items_center().justify_center().border_1();
    if on { b.bg(c("accent")).border_color(c("accent")).child(crate::art::icon("check", 12., c("on-accent"))) } else { b.bg(c("view")).border_color(c("line")) }
}
/// A value as set or as proposed: a small plate, the proposed one edged in the accent. An empty value reads "not set".
fn plate(light: bool, text: &str, proposed: bool) -> Div {
    let c = |n: &str| theme::color(light, n);
    let d = div().min_w_0().px_2().py(px(2.)).border_1().text_size(crate::scale::tpx(12.)).bg(c("view"));
    let d = if proposed { d.border_color(c("accent")).text_color(c("text")) } else { d.border_color(c("line")).text_color(c("dim")) };
    if text.is_empty() { d.child(trs("not set")) } else { d.child(trs(text)) }
}
fn item_el(cx: &mut Context<Backplane>, light: bool, at: usize, p: &Proposal, it: &Item, i: usize, on: bool, many: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut words = div().flex_1().min_w_0().flex().flex_col().gap(px(6.));
    let mut head = div().flex().items_baseline().gap_2().child(div().min_w_0().font_weight(FontWeight::SEMIBOLD).text_size(crate::scale::tpx(13.)).text_color(c("text")).child(trs(&it.label)));
    if !it.page.is_empty() { head = head.child(crate::ui::flex_label().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(trs(&it.page))); }
    words = words.child(head)
        .child(div().flex().flex_wrap().items_center().gap_2().child(plate(light, &it.current, false)).child(div().flex_shrink_0().child(crate::art::icon("chevron-right", 14., c("accent")))).child(plate(light, &it.proposed, true)));
    // what it does beyond the value (it reaches the network, runs a program): in full ink, above the agent's own reason
    if !it.effect.is_empty() { words = words.child(div().text_size(crate::scale::tpx(12.)).text_color(c("text")).child(trs(&it.effect))); }
    if !it.reason.is_empty() { words = words.child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(it.reason.clone())); }
    let row = with_rect(div().id(SharedString::from(format!("ask-{at}-item-{i}"))), || format!("proposal:item:{i}")).flex().items_start().gap_3().py_2().when(i > 0, |d| d.border_t_1().border_color(c("line")));
    if !many || p.stale { return row.child(words).into_any_element() }
    let (ask, key) = (p.ask.clone(), it.key.clone());
    row.cursor_pointer().hover(|s| s.bg(c("raise"))).when(!on, |d| d.opacity(0.55)).child(tick(light, on)).child(words)
        .map(|d| super::asks::stop(d, light, false))
        .on_click(cx.listener(move |this, _, _, cx| { this.screens.proposals.toggle(&ask, &key); cx.notify(); })).into_any_element()
}
fn button(cx: &mut Context<Backplane>, light: bool, at: usize, id: &'static str, label: String, ask: &str, value: Option<String>, primary: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let d = with_rect(crate::ui::flex_label().id(SharedString::from(format!("ask-{at}-{id}"))), || format!("proposal:{id}")).px_3().py_1().text_size(crate::scale::tpx(12.)).border_1();
    let d = if primary { d.bg(c("accent")).text_color(c("on-accent")).border_color(c("accent")) } else { d.bg(c("raise")).border_color(c("line")).text_color(c("text")) };
    let ask = ask.to_string();
    match value {
        Some(v) => super::asks::stop(d, light, v.ends_with("|decline")).cursor_pointer().hover(|s| s.opacity(0.9)).child(label).on_click(cx.listener(move |this, _, _, cx| { this.screens.proposals.sent(&ask); let _ = this.tx.try_send(super::asks::answer(&v)); cx.notify(); })).into_any_element(),
        None => d.opacity(0.45).child(label).into_any_element(),
    }
}

/// What the card of ask number `at` says, for asks.rs to frame: its reason, each setting as current → proposed, Decline and Accept.
pub fn body(cx: &mut Context<Backplane>, light: bool, at: usize, p: &Proposal, st: &Ticks) -> Div {
    let c = |n: &str| theme::color(light, n);
    let many = p.items.len() > 1;
    let mut head = div().flex().items_center().gap_2()
        .child(crate::art::icon("settings", 14., c("accent")))
        .child(div().flex_1().min_w_0().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(13.)).text_color(c("text")).child(if many { trs("Suggested settings") } else { trs("Suggested setting") }));
    if !p.from.is_empty() { head = head.child(div().min_w_0().max_w(px(240.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(tf("gpui.proposal.from", &[("who", p.from.clone().into())]))); }
    let mut col = div().flex_1().min_w_0().flex().flex_col().gap_2().p_3().child(head);
    if !p.reason.is_empty() { col = col.child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(p.reason.clone())); }
    let items: Vec<AnyElement> = p.items.iter().enumerate().map(|(i, it)| item_el(cx, light, at, p, it, i, st.is_on(&p.ask, &it.key), many)).collect();
    col = col.child(div().flex().flex_col().children(items));
    let refused = if p.stale { None } else { st.refused_for(&p.ask) };
    let note = if let Some(err) = refused { err.to_string() } else if p.stale { trs("These settings changed since this was suggested. Ask again for a fresh one.") }
        else if many { tf("gpui.proposal.selected", &[("n", st.selected(p).len().into()), ("m", p.items.len().into())]) } else { String::new() };
    let mut foot = crate::ui::action_row().gap_2();
    foot = if p.stale { foot.child(button(cx, light, at, "proposal-close", trs("Close"), &p.ask, Some(decline_value(p)), false)) } else {
        foot.child(button(cx, light, at, "proposal-accept", primary_label(p, st), &p.ask, accept_value(p, st), true)).child(button(cx, light, at, "proposal-decline", trs("Decline"), &p.ask, Some(decline_value(p)), false))
    };
    if !note.is_empty() { col = col.child(div().text_size(crate::scale::tpx(11.)).text_color(if refused.is_some() { c("bad") } else { c("dim") }).child(note)); }
    col.child(foot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test; // gpui::* also exports a `test` macro
    use serde_json::json;
    fn ask(items: Value) -> Value { json!({"id": "s1", "kind": "approval", "proposal": {"reason": "Quieter nights", "from": "Fix the build", "expires": 700, "items": items}}) }
    fn two() -> Proposal { parse(&ask(json!([{"key": "theme", "label": "Theme", "page": "Appearance", "current": "Light", "proposed": "Dark", "reason": "Easier at night"}, {"key": "quiet.on", "label": "Quiet hours", "current": "", "proposed": "22:00 to 07:00"}]))).unwrap() }
    #[test] fn everything_starts_ticked_and_the_answer_names_what_stays() {
        let (p, mut st) = (two(), Ticks::default());
        assert_eq!(accept_value(&p, &st).as_deref(), Some("s1|accept"), "all ticked: the plain accept");
        st.toggle("s1", "theme");
        assert!(!st.is_on("s1", "theme") && st.is_on("s1", "quiet.on")); assert_eq!(accept_value(&p, &st).as_deref(), Some("s1|accept:quiet.on"));
        st.toggle("s1", "quiet.on"); assert_eq!(accept_value(&p, &st), None, "nothing ticked: nothing to accept");
        st.toggle("s1", "theme"); st.toggle("s1", "quiet.on"); assert_eq!(accept_value(&p, &st).as_deref(), Some("s1|accept"));
        assert_eq!(decline_value(&p), "s1|decline");
    }
    #[test] fn what_a_setting_does_is_read_and_an_older_hub_says_none() {
        let p = parse(&ask(json!([{"key": "web.forwarding", "effect": "Exposes the Web UI on your tailnet via Tailscale HTTPS."}, {"key": "ui.theme"}]))).unwrap();
        assert_eq!((p.items[0].effect.as_str(), p.items[1].effect.as_str()), ("Exposes the Web UI on your tailnet via Tailscale HTTPS.", ""));
    }
    #[test] fn a_stale_proposal_can_only_be_closed() {
        let mut a = ask(json!([{"key": "theme"}])); a["proposal"]["stale"] = json!(true);
        let p = parse(&a).unwrap(); assert!(p.stale && accept_value(&p, &Ticks::default()).is_none());
    }
    #[test] fn ticks_are_per_ask_and_forgotten_once_it_closes() {
        let mut st = Ticks::default(); st.toggle("s1", "theme"); st.toggle("s2", "theme");
        assert!(st.is_on("s3", "theme"));
        st.prune(&["s2".to_string()].into_iter().collect()); assert!(st.is_on("s1", "theme") && !st.is_on("s2", "theme"));
    }
    #[test] fn a_refusal_is_said_on_the_proposal_just_answered_and_on_no_other() {
        let mut st = Ticks::default();
        assert!(!st.refuse("no such thread"), "nothing was answered: the refusal is about something else");
        st.sent("s1"); assert!(st.refuse("changed meanwhile")); assert_eq!((st.refused_for("s1"), st.refused_for("s2")), (Some("changed meanwhile"), None));
        assert!(!st.refuse("another"), "one refusal for one answer");
        st.sent("s1"); st.prune(&HashSet::new()); assert!(!st.refuse("late") && st.refused_for("s1").is_none(), "it closed: the answer was taken");
    }
}
