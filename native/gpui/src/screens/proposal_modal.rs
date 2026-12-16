//! Suggested settings: the dialog a `settings_proposal` ask opens. An agent proposes one setting or several (the hub's allowlist decides which
//! may be named; never a credential); the person reads each as current → proposed with its reason, unticks what they do not want, and accepts
//! the rest or declines the lot. Nothing is applied here: a press sends the ask's answer and the hub applies what is still current.
//!
//! The hub's ask carries `proposal: {reason, from, expires, stale, items: [{key, label, page, current, proposed, reason}]}`, every text already
//! as a person reads it. Answers: `<id>|accept` (every item), `<id>|accept:<key>,<key>` (the ticked ones), `<id>|decline`.
use crate::{i18n::{tf, trs}, string, theme, ui::with_rect, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// The ask's tool (host settings/proposal.rs `TOOL`).
pub const TOOL: &str = "settings_proposal";
/// The most settings one proposal shows (the hub refuses more).
pub const MAX_ITEMS: usize = 24;
/// The dialog's width and its greatest height.
pub const W: f32 = 560.;
pub const MAX_H: f32 = 640.;

/// One proposed setting: `key` answers for it, the rest is what the person reads.
#[derive(Clone, Debug, PartialEq)]
pub struct Item { pub key: String, pub label: String, pub page: String, pub current: String, pub proposed: String, pub reason: String }
/// A proposal as the hub's ask carries it. `stale`: its settings changed or it expired, so it can only be closed.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal { pub ask: String, pub reason: String, pub from: String, pub expires: u64, pub stale: bool, pub items: Vec<Item> }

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
        Some(Item { key: key.to_string(), label: if label.is_empty() { key.to_string() } else { label }, page: string(i, "page"), current: string(i, "current"), proposed: string(i, "proposed"), reason: string(i, "reason") })
    }).take(MAX_ITEMS).collect();
    if items.is_empty() { return None }
    Some(Proposal { ask: id.to_string(), reason: string(p, "reason"), from: string(p, "from"), expires: p["expires"].as_u64().unwrap_or(0), stale: p["stale"] == true, items })
}
/// The proposal the dialog shows: the first among a thread's asks (the others wait their turn behind it).
pub fn first(asks: &Value) -> Option<Proposal> { asks.as_array().into_iter().flatten().find_map(parse) }

/// What the person unticked, by ask (everything starts ticked). Kept on `Screens` as `proposal_modal`.
#[derive(Default)]
pub struct ModalState { off: HashMap<String, HashSet<String>>, refused: Option<(String, String)> }
impl ModalState {
    pub fn is_on(&self, ask: &str, key: &str) -> bool { !self.off.get(ask).map_or(false, |s| s.contains(key)) }
    pub fn toggle(&mut self, ask: &str, key: &str) {
        if self.refused.as_ref().is_some_and(|(a, _)| a == ask) { self.refused = None; }
        let s = self.off.entry(ask.to_string()).or_default(); if !s.remove(key) { s.insert(key.to_string()); }
    }
    pub fn set_refused(&mut self, ask: &str, msg: String) { self.refused = Some((ask.to_string(), msg)); }
    pub fn clear_refused(&mut self) { self.refused = None; }
    pub fn refused_for(&self, ask: &str) -> Option<&str> { self.refused.as_ref().filter(|(a, _)| a == ask).map(|(_, m)| m.as_str()) }
    /// The ticked items' keys, in the proposal's order.
    pub fn selected<'a>(&self, p: &'a Proposal) -> Vec<&'a str> { p.items.iter().filter(|i| self.is_on(&p.ask, &i.key)).map(|i| i.key.as_str()).collect() }
    /// Forgets the asks that are no longer open (`open`: the ids of the thread's asks).
    pub fn prune(&mut self, open: &HashSet<String>) {
        self.off.retain(|k, _| open.contains(k));
        if self.refused.as_ref().is_some_and(|(k, _)| !open.contains(k)) { self.refused = None; }
    }
}

/// What the primary button sends: every item, the ticked ones, or nothing while none is ticked or the proposal is stale.
pub fn accept_value(p: &Proposal, st: &ModalState) -> Option<String> {
    if p.stale { return None }
    let sel = st.selected(p);
    if sel.is_empty() { None } else if sel.len() == p.items.len() { Some(format!("{}|accept", p.ask)) } else { Some(format!("{}|accept:{}", p.ask, sel.join(","))) }
}
/// What Decline (and Escape, and Close on a stale one) sends.
pub fn decline_value(p: &Proposal) -> String { format!("{}|decline", p.ask) }
/// The primary button's words: "Accept" for a single setting, "Accept all" while every one is ticked, else how many.
pub fn primary_label(p: &Proposal, st: &ModalState) -> String {
    let n = st.selected(p).len();
    if p.items.len() == 1 { trs("Accept") } else if n == p.items.len() { trs("Accept all") } else { tf("gpui.proposal.accept.n", &[("n", n.into())]) }
}
/// How long the proposal still stands, in whole minutes rounded up (None once it is over, or when the hub named no expiry).
pub fn minutes_left(expires: u64, now: u64) -> Option<u64> { if expires == 0 || now >= expires { None } else { Some((expires - now + 59) / 60) } }

/// A dismissed proposal remains pending and can be reopened in the thread.
pub fn visible(app:&Backplane) -> bool {
    first(&app.data["thread"]["asks"]).is_some_and(|p|
        !app.screens.hidden_asks.contains(&(app.selected.clone(),p.ask)))
}

/// Enter accepts what is ticked, Escape declines. True when the key was the dialog's (it is modal: the caller swallows the rest too).
pub fn on_key(this: &mut Backplane, key: &str, cx: &mut Context<Backplane>) -> bool {
    if !visible(this) { return false }
    let Some(p) = first(&this.data["thread"]["asks"]) else { return false };
    let v = match key { "enter" => accept_value(&p, &this.screens.proposal_modal), "escape" => Some(decline_value(&p)), _ => None };
    if let Some(v) = v { this.screens.proposal_modal.clear_refused(); let _ = this.tx.try_send(super::asks::answer(&v)); cx.notify(); }
    true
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
fn item_el(cx: &mut Context<Backplane>, light: bool, p: &Proposal, it: &Item, i: usize, on: bool, many: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut words = div().flex_1().min_w_0().flex().flex_col().gap(px(6.));
    let mut head = div().flex().items_baseline().gap_2().child(div().min_w_0().font_weight(FontWeight::SEMIBOLD).text_size(crate::scale::tpx(13.)).text_color(c("text")).child(trs(&it.label)));
    if !it.page.is_empty() { head = head.child(crate::ui::flex_label().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(trs(&it.page))); }
    words = words.child(head)
        .child(div().flex().flex_wrap().items_center().gap_2().child(plate(light, &it.current, false)).child(div().flex_shrink_0().child(crate::art::icon("chevron-right", 14., c("accent")))).child(plate(light, &it.proposed, true)));
    if !it.reason.is_empty() { words = words.child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(it.reason.clone())); }
    let row = with_rect(div().id(SharedString::from(format!("proposal-item-{i}"))), || format!("proposal:item:{i}")).flex().items_start().gap_3().px_4().py_3().when(i > 0, |d| d.border_t_1().border_color(c("line")));
    if !many || p.stale { return row.child(words).into_any_element() }
    let (ask, key) = (p.ask.clone(), it.key.clone());
    row.cursor_pointer().hover(|s| s.bg(c("panel"))).when(!on, |d| d.opacity(0.55)).child(tick(light, on)).child(words)
        .on_click(cx.listener(move |this, _, _, cx| { this.screens.proposal_modal.toggle(&ask, &key); cx.notify(); })).into_any_element()
}
fn button(cx: &mut Context<Backplane>, light: bool, id: &'static str, label: String, value: Option<String>, primary: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let d = with_rect(crate::ui::flex_label().id(id), || format!("proposal:{id}")).px_4().py(px(6.)).text_size(crate::scale::tpx(12.)).border_1();
    let d = if primary { d.bg(c("accent")).text_color(c("on-accent")).border_color(c("accent")).font_weight(FontWeight::SEMIBOLD) } else { d.bg(c("panel")).border_color(c("line")).text_color(c("text")) };
    match value {
        Some(v) => d.cursor_pointer().hover(|s| s.opacity(0.9)).child(label).on_click(cx.listener(move |this, _, _, cx| { this.screens.proposal_modal.clear_refused(); let _ = this.tx.try_send(super::asks::answer(&v)); cx.notify(); })).into_any_element(),
        None => d.opacity(0.45).child(label).into_any_element(),
    }
}

/// The dialog over the app, for the first settings proposal among `asks`; None when there is none. `now`: Unix seconds. A press outside does
/// nothing: the proposal waits for a decision.
pub fn view(cx: &mut Context<Backplane>, light: bool, asks: &Value, st: &ModalState, now: u64, focus: &FocusHandle) -> Option<AnyElement> {
    let p = first(asks)?;
    let c = |n: &str| theme::color(light, n);
    let many = p.items.len() > 1;
    let n = st.selected(&p).len();
    let mut head = div().min_h(crate::scale::tpx(44.)).flex_shrink_0().px_4().flex().items_center().gap_2().border_b_1().border_color(c("line"))
        .child(crate::art::icon("settings", 16., c("accent")))
        .child(div().flex_1().min_w_0().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(14.)).child(if many { trs("Suggested settings") } else { trs("Suggested setting") }));
    if !p.from.is_empty() { head = head.child(div().max_w(px(240.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(tf("gpui.proposal.from", &[("who", p.from.clone().into())]))); }
    let id = p.ask.clone();
    head = head.child(div().id("proposal-hide").flex().size(px(28.)).items_center().justify_center()
        .cursor_pointer().hover(|s|s.bg(c("raise"))).tooltip(crate::keys::tip(&trs("Hide"),"",light))
        .child(crate::art::icon("x",14.,c("dim")))
        .on_click(cx.listener(move |app,_,w,cx| {
            cx.stop_propagation();
            if first(&app.data["thread"]["asks"]).is_some_and(|p|p.ask == id) {
                app.screens.hidden_asks.insert((app.selected.clone(),id.clone()));
                w.focus(&app.screens.root_focus);
                cx.notify();
            }
        })));
    let mut body = div().id("proposal-body").flex_1().min_h_0().overflow_y_scroll().flex().flex_col();
    if !p.reason.is_empty() { body = body.child(div().px_4().py_3().border_b_1().border_color(c("line")).bg(c("panel")).text_size(crate::scale::tpx(13.)).text_color(c("text")).child(p.reason.clone())); }
    for (i, it) in p.items.iter().enumerate() { body = body.child(item_el(cx, light, &p, it, i, st.is_on(&p.ask, &it.key), many)); }
    let refused = if p.stale { None } else { st.refused_for(&p.ask) };
    let note = if let Some(err) = refused { err.to_string() } else if p.stale { trs("These settings changed since this was suggested. Ask again for a fresh one.") } else {
        let left = match minutes_left(p.expires, now) { Some(m) => tf("gpui.proposal.expires", &[("n", m.into())]), None => String::new() };
        let picked = if many { tf("gpui.proposal.selected", &[("n", n.into()), ("m", p.items.len().into())]) } else { String::new() };
        [picked, left].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")
    };
    let mut foot = div().min_h(crate::scale::tpx(52.)).flex_shrink_0().px_4().flex().flex_wrap().items_center().gap_2().border_t_1().border_color(c("line"))
        .child(div().flex_1().flex_basis(px(128.)).min_w_0().text_size(crate::scale::tpx(11.)).text_color(if refused.is_some() { c("bad") } else { c("dim") }).child(note));
    foot = if p.stale { foot.child(button(cx, light, "proposal-close", trs("Close"), Some(decline_value(&p)), false)) } else {
        foot.child(button(cx, light, "proposal-decline", trs("Decline"), Some(decline_value(&p)), false)).child(button(cx, light, "proposal-accept", primary_label(&p, st), accept_value(&p, st), true))
    };
    let dialog = div().id("proposal-dialog").occlude().flex().flex_col().w(px(W)).max_w_full().max_h(px(MAX_H)).border_1().border_color(c("line")).bg(c("bg")).overflow_hidden().child(head).child(body).child(foot);
    Some(div().id("proposal").absolute().inset_0().occlude().track_focus(focus).bg(gpui::hsla(0., 0., 0., 0.55)).flex().items_center().justify_center().p_4().child(dialog).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test; // gpui::* also exports a `test` macro
    use serde_json::json;
    fn ask(items: Value) -> Value { json!({"id": "s1", "kind": "approval", "proposal": {"reason": "Quieter nights", "from": "Fix the build", "expires": 700, "items": items}}) }
    fn two() -> Proposal { parse(&ask(json!([{"key": "theme", "label": "Theme", "page": "Appearance", "current": "Light", "proposed": "Dark", "reason": "Easier at night"}, {"key": "quiet.on", "label": "Quiet hours", "current": "", "proposed": "22:00 to 07:00"}]))).unwrap() }
    #[test] fn parses_a_proposal_and_only_a_proposal() {
        let p = two();
        assert_eq!((p.ask.as_str(), p.reason.as_str(), p.from.as_str(), p.expires, p.stale, p.items.len()), ("s1", "Quieter nights", "Fix the build", 700, false, 2));
        assert_eq!(p.items[0], Item { key: "theme".into(), label: "Theme".into(), page: "Appearance".into(), current: "Light".into(), proposed: "Dark".into(), reason: "Easier at night".into() });
        assert!(parse(&json!({"id": "a1", "kind": "permission", "detail": "ls"})).is_none(), "another ask is not one");
        assert!(parse(&ask(json!([]))).is_none() && parse(&json!({"proposal": {"items": [{"key": "theme"}]}})).is_none(), "no item, or no id: nothing to answer");
    }
    #[test] fn an_item_that_cannot_be_answered_for_is_dropped() {
        let p = parse(&ask(json!([{"key": "a,b"}, {"key": ""}, {"label": "No key"}, {"key": "x|y"}, {"key": "ok"}, {"key": "ok", "label": "Twice"}]))).unwrap();
        assert_eq!(p.items.len(), 1); assert_eq!(p.items[0].label, "ok", "a missing label falls back to the key");
        let many: Vec<Value> = (0..40).map(|i| json!({"key": format!("k{i}")})).collect();
        assert_eq!(parse(&ask(Value::Array(many))).unwrap().items.len(), MAX_ITEMS);
    }
    #[test] fn the_first_proposal_among_the_asks_shows() {
        let asks = json!([{"id": "a1", "kind": "permission"}, ask(json!([{"key": "theme"}])), {"id": "s2", "proposal": {"items": [{"key": "lang"}]}}]);
        assert_eq!(first(&asks).unwrap().ask, "s1"); assert!(first(&json!([{"id": "a1"}])).is_none() && first(&Value::Null).is_none());
    }
    #[test] fn everything_starts_ticked_and_the_answer_names_what_stays() {
        let (p, mut st) = (two(), ModalState::default());
        assert_eq!(accept_value(&p, &st).as_deref(), Some("s1|accept"), "all ticked: the plain accept");
        st.toggle("s1", "theme");
        assert!(!st.is_on("s1", "theme") && st.is_on("s1", "quiet.on")); assert_eq!(accept_value(&p, &st).as_deref(), Some("s1|accept:quiet.on"));
        st.toggle("s1", "quiet.on"); assert_eq!(accept_value(&p, &st), None, "nothing ticked: nothing to accept");
        st.toggle("s1", "theme"); st.toggle("s1", "quiet.on"); assert_eq!(accept_value(&p, &st).as_deref(), Some("s1|accept"));
        assert_eq!(decline_value(&p), "s1|decline");
    }
    #[test] fn a_stale_proposal_can_only_be_closed() {
        let mut a = ask(json!([{"key": "theme"}])); a["proposal"]["stale"] = json!(true);
        let p = parse(&a).unwrap(); assert!(p.stale && accept_value(&p, &ModalState::default()).is_none());
    }
    #[test] fn ticks_are_per_ask_and_forgotten_once_it_closes() {
        let mut st = ModalState::default(); st.toggle("s1", "theme"); st.toggle("s2", "theme");
        assert!(st.is_on("s3", "theme"));
        st.prune(&["s2".to_string()].into_iter().collect()); assert!(st.is_on("s1", "theme") && !st.is_on("s2", "theme"));
    }
    #[test] fn the_primary_button_says_how_much_it_accepts() {
        let (p, mut st) = (two(), ModalState::default());
        assert_eq!(primary_label(&p, &st), "Accept all");
        st.toggle("s1", "theme"); assert_ne!(primary_label(&p, &st), "Accept all", "a part of them: it says how many (gpui.proposal.accept.n)");
        assert_eq!(primary_label(&parse(&ask(json!([{"key": "theme"}]))).unwrap(), &st), "Accept");
    }
    #[test] fn minutes_left_round_up_and_end() {
        assert_eq!(minutes_left(700, 100), Some(10)); assert_eq!(minutes_left(700, 699), Some(1)); assert_eq!(minutes_left(700, 641), Some(1)); assert_eq!(minutes_left(700, 639), Some(2));
        assert_eq!(minutes_left(700, 700), None); assert_eq!(minutes_left(0, 5), None);
    }
    #[test] fn refusal_tracks_open_ask_and_clears_on_toggle_or_prune() {
        let mut st = ModalState::default();
        st.set_refused("s1", "Model gpt-6 needs provider Codex; tick both or neither.".into());
        assert_eq!(st.refused_for("s1"), Some("Model gpt-6 needs provider Codex; tick both or neither."));
        assert_eq!(st.refused_for("s2"), None);
        st.toggle("s1", "theme");
        assert_eq!(st.refused_for("s1"), None);
        st.set_refused("s1", "Refused".into());
        st.prune(&["s2".to_string()].into_iter().collect());
        assert_eq!(st.refused_for("s1"), None);
    }
}
