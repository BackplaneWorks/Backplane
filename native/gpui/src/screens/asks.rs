//! Asks and approvals: `thread.asks` from the hub.
//! Four shapes: proposed plan cards (`kind == "plan"` with elevated header, rich Markdown body,
//! Copy / Expand / Implement / inline Revise / Dismiss), standard permission/input cards, settings
//! proposals (proposal_card.rs), and buy-thread "Backplane needs" cards.
//! They are drawn in the thread, under its last message, and nowhere else: a question never covers the
//! window, never takes the keyboard, and scrolls away with the messages. Its Dismiss answers it for good.
use super::composer::{Composer, ComposerEvent};
use super::timeline::{line_text, Reg, Registry, ASK_ID, ASK_ROW};
use crate::{hub::Command, i18n::trs, string, theme, ui::{ic, with_rect}, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashSet;

thread_local! {
    static LONGER_OPEN: RefCell<Option<String>> = const { RefCell::new(None) };
    /// `(thread_id, notice_text, user_msg_count_at_grant)` — clears on dismiss, thread switch, or subsequent turn.
    static GRANT_NOTICE: RefCell<Option<(String, String, usize)>> = const { RefCell::new(None) };
    static ACTIVE_CTX: RefCell<(String, Option<String>, usize)> = const { RefCell::new((String::new(), None, 0)) };
    static LAST_BOT_ID: RefCell<String> = const { RefCell::new(String::new()) };
}

#[derive(Debug, Clone, PartialEq)]
/// `check`: an item of a list ticked on or off (Buy it's "what would be ordered", the hub's `on`), drawn as a checkbox.
pub struct Button { pub label: String, pub description: String, pub value: String, pub primary: bool, pub selected: bool, pub check: bool }

#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub id: String, pub kind: String, pub head: String, pub detail: String,
    pub blocks: Vec<Value>, pub buttons: Vec<Button>,
    pub needs: bool, pub typed: bool, pub multi: bool, pub inline_input: bool,
    pub pre: String, pub placeholder: String, pub go: String, pub skip: Option<Button>,
    pub revise: bool, pub revise_pre: String, pub raw: String,
    pub proposal: Option<super::proposal_card::Proposal>,
}

fn button(v: &Value) -> Option<Button> {
    let value = v["value"].as_str()?;
    // Buy it's list sends each item as "✓ name" / "✗ name" with `on` (the phones draw the mark as text): here the box says it
    let check = v["on"].is_boolean();
    let label = string(v, "label");
    let label = if check { label.trim_start_matches(['\u{2713}', '\u{2717}']).trim_start().to_string() } else { label };
    Some(Button {
        label,
        description: string(v, "description"),
        value: value.to_string(),
        primary: v["primary"].as_bool().unwrap_or(false),
        selected: v["selected"].as_bool().or(v["on"].as_bool()).unwrap_or(false),
        check,
    })
}

/// Parse the hub's asks array. Nothing is dropped: an ask that is not drawn can never be answered.
pub fn parse(asks: &Value) -> Vec<Ask> {
    asks.as_array().into_iter().flatten().filter_map(|a| {
        let id = a["id"].as_str()?.to_string();
        let multi = a["multi"].as_bool().unwrap_or(false);
        let inline_input = a["inlineInput"].as_bool().unwrap_or(false);
        let pre = string(a, "pre");
        let mut buttons: Vec<_> = a["buttons"].as_array().into_iter().flatten().filter_map(button).collect();
        // The inline Submit sends both ticks and text. A second, choices-only
        // Submit would silently discard whatever was typed in the field.
        if multi && inline_input && pre == format!("{id}|submit:") {
            buttons.retain(|b| Some(b.value.as_str()) != pre.strip_suffix(':'));
        }
        Some(Ask {
            id, kind: string(a, "kind"), head: string(a, "head"), detail: string(a, "detail"),
            blocks: a["blocks"].as_array().cloned().unwrap_or_default(),
            buttons,
            needs: a["needs"].as_bool().unwrap_or(false), typed: a["typed"].as_bool().unwrap_or(false),
            multi, inline_input, pre, placeholder: string(a, "placeholder"),
            go: string(a, "go"),
            skip: button(&a["skip"]),
            revise: a["revise"] == true,
            revise_pre: string(a, "revisePre"),
            raw: string(a, "raw"),
            proposal: super::proposal_card::parse(a),
        })
    }).collect()
}

thread_local! { /// Typed answers on their way: the ask, its words, and when.
    static SENT: RefCell<std::collections::HashMap<String, (String, std::time::Instant)>> = RefCell::default(); }
/// Pressed again before the hub's answer: still one answer. (One the line lost does not stop it for good; other words are another answer.)
fn waits(id: &str, text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && SENT.with(|s| s.borrow().get(id).is_some_and(|(w, at)| w == t && at.elapsed() < std::time::Duration::from_secs(10)))
}
fn on_its_way(id: &str, text: &str) { SENT.with(|s| s.borrow_mut().insert(id.into(), (text.trim().into(), std::time::Instant::now()))); }
/// The hub refused something, or the line is gone: the words still in a box can be sent again.
pub fn may_send_again() { SENT.with(|s| s.borrow_mut().clear()) }

/// What pressing a button sends.
pub fn answer(value: &str) -> Command { Command::Action("answer".into(), value.to_string()) }

/// A multi-select may have only ticks. The hub checks its latest selection
/// before closing, even if Submit was clicked before the last toggle redrew.
pub fn typed_answer(ask: &Ask, text: &str) -> Option<Command> {
    let t = text.trim();
    if t.is_empty() && !(ask.multi && ask.inline_input) { return None }
    let prefix = if !ask.pre.is_empty() { &ask.pre } else { &ask.revise_pre };
    if prefix.is_empty() { None } else { Some(answer(&format!("{prefix}{t}"))) }
}

// A wrapping flex row breaks between buttons, but can measure a single
// choice at its full text width. Give each question option its own line.
fn question_options() -> Div { div().w_full().min_w_0().flex().flex_col().gap_2() }

fn question_row<T: Styled>(button: T) -> T {
    button.w_full().min_w_0().whitespace_normal()
}

fn pill_frame(has_desc: bool) -> Div {
    let d = div().min_w_0().max_w_full().px_3().border_1();
    if has_desc { d.flex().flex_col().gap(px(2.)).py_2() } else { d.py_1() }
}

fn pill_line() -> Div { div().w_full().min_w_0() }
fn toggle_row() -> Div { pill_line().flex().items_center().gap_2() }
fn toggle_words() -> Div { div().flex_auto().min_w_0() }

fn pill(cx: &mut Context<Backplane>, light: bool, key: String, rect: String, b: &Button, quiet: bool, multi: bool) -> Stateful<Div> {
    let c = |n: &str| theme::color(light, n);
    let value = b.value.clone();
    let is_toggle = (multi || b.check) && b.value.contains("|toggle:");
    let has_desc = !b.description.is_empty();
    let d = with_rect(pill_frame(has_desc).id(SharedString::from(key)), || rect).text_size(crate::scale::tpx(12.)).cursor_pointer();
    let d = if b.primary {
        d.bg(c("accent")).text_color(c("on-accent")).border_color(c("accent")).hover(|s| s.opacity(0.9))
    } else if b.selected {
        d.bg(c("raise")).border_color(c("input")).text_color(c("text")).hover(|s| s.bg(c("panel")))
    } else if quiet {
        d.bg(c("panel")).border_color(c("line")).text_color(c("dim")).hover(|s| s.bg(c("raise")).text_color(c("text")))
    } else {
        d.bg(c("raise")).border_color(c("line")).text_color(c("text")).hover(|s| s.bg(c("panel")))
    };
    let label_text: AnyElement = if is_toggle {
        // a real checkbox, not a mark in the text: ticked is filled with the accent, unticked an empty box
        let tick = crate::scale::tpx(13.);
        let bx = div().flex_none().w(tick).h(tick).border_1().flex().items_center().justify_center().text_size(crate::scale::tpx(10.)).line_height(tick);
        let bx = if b.selected { bx.bg(c("accent")).border_color(c("accent")).text_color(c("on-accent")).child("\u{2713}") } else { bx.bg(c("view")).border_color(c("input")) };
        toggle_row().child(bx).child(toggle_words().child(trs(&b.label))).into_any_element()
    } else {
        trs(&b.label).into_any_element()
    };
    let d = if has_desc {
        d.child(pill_line().font_weight(FontWeight::SEMIBOLD).child(label_text))
            .child(pill_line().text_size(crate::scale::tpx(11.)).text_color(if b.primary { c("on-accent") } else { c("dim") }).child(b.description.clone()))
    } else {
        d.child(label_text)
    };
    stop(d, light, b.value.ends_with("|decline")).on_click(cx.listener(move |this, _, _, cx| {
        if this.screens.plan_revising.as_deref() == Some(value.split('|').next().unwrap_or("")) {
            this.screens.plan_revising = None;
        }
        let _ = this.tx.try_send(answer(&value));
        cx.notify();
    }))
}

/// What Copy message gives for the ask `id` of the hub's asks (its words as the card's Copy would).
pub fn copy_text(asks: &Value, id: &str) -> String { parse(asks).iter().find(|a| a.id == id).map(copy_text_of).unwrap_or_default() }
fn copy_text_of(ask: &Ask) -> String {
    if !ask.raw.is_empty() { return ask.raw.clone() }
    if !ask.detail.is_empty() { return ask.detail.clone() }
    let parsed = super::md::parse(&ask.blocks);
    parsed.iter().map(super::md::block_text).collect::<Vec<_>>().join("\n\n")
}

fn plan_card(frame: Stateful<Div>, cx: &mut Context<Backplane>, reg: &Reg, light: bool, input: Option<Entity<Composer>>, ask: &Ask, i: usize, expanded: bool, revising: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let aid = ask.id.clone();
    let aid_exp = aid.clone();
    let aid_rev = aid.clone();
    let raw = copy_text_of(ask);
    let copy_id = SharedString::from(format!("ask-{i}-copy"));
    let copied = super::copyable::just_copied(&copy_id);

    // (a scope is replaced when entered again: the body is its own, "-b", after the head)
    // the plan's head and text are selectable as a message's are, in the asks' scope after the thread's rows (a selection runs into them)
    let sid = format!("{ASK_ID}{}", ask.id);
    let head_text = Registry::scoped(reg, ASK_ROW + i, &sid, || line_text(reg, light, trs(&ask.head), ""));
    let left = div().flex().flex_wrap().items_center().gap_2().flex_1().min_w(px(140.))
        .child(ic(light, "file-text", 14., "input"))
        .child(crate::ui::flex_label().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(13.)).text_color(c("text")).child(head_text))
        .child(div().px(px(5.)).py(px(1.)).border_1().border_color(c("input")).bg(c("raise")).text_size(crate::scale::tpx(10.)).text_color(c("input")).child(trs("Ready for review")));

    let mut hdr_btns = div().flex().flex_wrap().items_center().gap_1().min_w_0();
    if !raw.is_empty() {
        hdr_btns = hdr_btns.child(div().id(copy_id.clone()).flex().items_center().gap_1().px_2().py(px(2.)).border_1().border_color(c("line")).bg(c("panel")).text_size(crate::scale::tpx(11.)).text_color(c(if copied { "ok" } else { "dim" })).cursor_pointer().hover(|s| s.bg(c("raise")).text_color(c("text")))
            .child(ic(light, if copied { "check" } else { "copy" }, 11., if copied { "ok" } else { "dim" }))
            .child(if copied { trs("Copied") } else { trs("Copy") })
            .map(|d| stop(d, light, false))
            .on_click(cx.listener(move |_, _, window, cx| { super::copyable::copy(&copy_id, &raw, window, cx); })));
    }
    hdr_btns = hdr_btns.child(div().id(SharedString::from(format!("ask-{i}-expand"))).px_2().py(px(2.)).border_1().border_color(c("line")).bg(c("panel")).text_size(crate::scale::tpx(11.)).text_color(c("dim")).cursor_pointer().hover(|s| s.bg(c("raise")).text_color(c("text")))
        .child(if expanded { trs("Collapse") } else { trs("Expand") })
        .map(|d| stop(d, light, false))
        .on_click(cx.listener(move |this, _, _, cx| {
            if !this.screens.plan_expanded.remove(&aid_exp) { this.screens.plan_expanded.insert(aid_exp.clone()); }
            cx.notify();
        })));
    let head = div().flex().flex_wrap().items_center().justify_between().gap_2().child(left).child(hdr_btns);

    let body_el = if !ask.blocks.is_empty() {
        let parsed = super::md::parse(&ask.blocks);
        // the window's registry (no registry of its own): Copy, Ctrl+C and the primary selection reach the plan's text
        let els = Registry::scoped(reg, ASK_ROW + i, &format!("{sid}-b"), || super::timeline::blocks(cx, reg, light, &parsed, &format!("plan-ask-{}", ask.id)));
        div().flex().flex_col().gap(px(6.)).children(els)
    } else {
        div().text_size(crate::scale::tpx(12.5)).text_color(c("text")).child(Registry::scoped(reg, ASK_ROW + i, &format!("{sid}-b"), || line_text(reg, light, ask.detail.clone(), "")))
    };
    let body = div().id(SharedString::from(format!("ask-{i}-body")))
        .max_h(px(if expanded { 560. } else { 280. }))
        .overflow_y_scroll().p_3().border_1().border_color(c("line")).bg(c("view"))
        .child(body_el);

    let mut actions = div().flex().flex_wrap().items_center().gap_2();
    let implement_btn = ask.buttons.first();
    let rest_btns = ask.buttons.iter().skip(1);
    if let Some(b) = implement_btn {
        actions = actions.child(pill(cx, light, format!("ask-{i}-b0"), format!("ask:{i}:0"), b, false, false));
    }
    if ask.revise && !ask.revise_pre.is_empty() {
        actions = actions.child(with_rect(div().id(SharedString::from(format!("ask-{i}-revise"))), || format!("ask:{i}:revise"))
            .px_3().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1()
            .border_color(c(if revising { "input" } else { "line" }))
            .bg(c(if revising { "raise" } else { "panel" }))
            .text_color(c(if revising { "input" } else { "text" }))
            .hover(|s| s.bg(c("raise")))
            .flex().items_center().gap_1()
            .child(ic(light, "square-pen", 12., if revising { "input" } else { "dim" }))
            .child(trs("Revise"))
            .map(|d| stop(d, light, false))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.screens.plan_revising.as_deref() == Some(aid_rev.as_str()) {
                    this.screens.plan_revising = None;
                } else {
                    this.screens.plan_revising = Some(aid_rev.clone());
                    if let Some(inp) = this.screens.ask_inputs.get(&aid_rev) {
                        inp.focus_handle(cx).focus(window);
                    }
                }
                cx.notify();
            })));
    }
    for (idx, b) in rest_btns.enumerate() {
        let j = idx + 1;
        actions = actions.child(pill(cx, light, format!("ask-{i}-b{j}"), format!("ask:{i}:{j}"), b, true, false));
    }

    let mut content = div().flex_1().min_w_0().flex().flex_col().gap_2().p_3()
        .child(head).child(body).child(actions);

    if revising {
        if let Some(input) = input {
            let sid = ask.id.clone();
            let can_send = { let t = &input.read(cx).content; !t.trim().is_empty() && !waits(&ask.id, t) };
            content = content.child(div().pt_2().border_t_1().border_color(c("line")).flex().flex_wrap().items_center().gap_2()
                .child(div().flex_1().flex_basis(px(220.)).min_w_0().px_2().py_1().border_1().border_color(c("input")).bg(c("view")).child(input))
                .child(div().id(SharedString::from(format!("ask-{i}-revise-send"))).px_3().py_1().text_size(crate::scale::tpx(12.)).border_1()
                    .border_color(c(if can_send { "input" } else { "line" }))
                    .bg(c(if can_send { "input" } else { "raise" }))
                    .text_color(c(if can_send { "on-accent" } else { "faint" }))
                    .when(can_send, |d| d.cursor_pointer().hover(|s| s.opacity(0.9)))
                    .child(trs("Send revision"))
                    .map(|d| stop(d, light, false))
                    .on_click(cx.listener(move |this, _, _, cx| submit(this, &sid, cx))))
                .child(div().id(SharedString::from(format!("ask-{i}-revise-cancel"))).px_2().py_1().text_size(crate::scale::tpx(12.)).text_color(c("dim")).cursor_pointer().hover(|s| s.text_color(c("text")))
                    .child(trs("Cancel"))
                    .map(|d| stop(d, light, false))
                    .on_click(cx.listener(|this, _, _, cx| { this.screens.plan_revising = None; cx.notify(); }))));
        }
    }

    frame.bg(c("panel")).border_color(c("input"))
        .child(div().w(px(3.)).flex_shrink_0().bg(c("input")))
        .child(content)
        .into_any_element()
}

/// Close any open inline Plan Revise drawer on Escape and return focus to the main composer.
pub fn escape_revise(app: &mut Backplane, cx: &mut Context<Backplane>) -> bool {
    if app.screens.plan_revising.is_none() { return false }
    app.screens.plan_revising = None;
    app.want_focus = true;
    cx.notify();
    true
}

/// What Escape in an ask's own box does: an empty box dismisses the question, one with words only gives the keyboard back (they stay).
fn escaped(ask: &Ask, text: &str) -> Option<String> { ask.skip.as_ref().filter(|_| text.trim().is_empty()).map(|s| s.value.clone()) }

/// Escape while an ask's box has the keyboard (nowhere else: Escape over the thread is not about its questions).
pub fn escape_box(app: &mut Backplane, window: &Window, cx: &mut Context<Backplane>) -> bool {
    let Some((id, text)) = app.screens.ask_inputs.iter().find(|(_, i)| i.focus_handle(cx).is_focused(window)).map(|(id, i)| (id.clone(), i.read(cx).content.to_string())) else { return false };
    if let Some(v) = parse(&app.data["thread"]["asks"]).iter().find(|a| a.id == id).and_then(|a| escaped(a, &text)) { let _ = app.tx.try_send(answer(&v)); }
    app.want_focus = true;
    cx.notify();
    true
}

/// The tab group is owned by a request, never by the next one drawn at the same place.
#[derive(Default)]
pub struct Keys {
    thread: String,
    cards: Vec<(Ask, FocusHandle)>,
    gone: Vec<FocusHandle>,
    down: Option<(FocusHandle, String)>,
    pub returned_at: Option<std::time::Instant>,
}

impl Keys {
    fn sync(&mut self, thread: &str, asks: &[Ask], cx: &App) -> bool {
        if self.thread != thread { self.returned_at = None; }
        // Ticking a choice on the same question keeps its keyboard position.
        let same = |a: &Ask, b: &Ask| a.id == b.id && a.kind == b.kind && a.head == b.head &&
            a.detail == b.detail && a.blocks == b.blocks && a.raw == b.raw && a.proposal == b.proposal &&
            a.buttons.iter().map(|v| (&v.value, &v.label)).eq(b.buttons.iter().map(|v| (&v.value, &v.label)));
        let mut changed = false;
        for (i, b) in asks.iter().enumerate() {
            if let Some((a, h)) = self.cards.get_mut(i) {
                if self.thread == thread && same(a, b) { continue }
                self.gone.push(std::mem::replace(h, cx.focus_handle().tab_index(i as isize)));
                *a = b.clone();
            } else {
                self.cards.push((b.clone(), cx.focus_handle().tab_index(i as isize)));
            }
            changed = true;
        }
        for (_, h) in self.cards.drain(asks.len()..) { self.gone.push(h); changed = true; }
        if changed {
            self.down = None;
            self.thread = thread.to_owned();
        }
        changed
    }

    /// An Enter aimed at the vanished card must not send a half-written message instead.
    pub fn just_returned(&self) -> bool {
        self.returned_at.is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(1))
    }

    pub fn lost_focus(&mut self, w: &Window, cx: &App) -> bool {
        self.gone.drain(..).any(|h| h.contains_focused(w, cx))
    }

    fn frame(&self, i: usize, cx: &mut Context<Backplane>) -> Stateful<Div> {
        let frame = card_frame(i);
        let Some((_, group)) = self.cards.get(i) else { return frame };
        let handle = group.clone();
        frame.track_focus(group).tab_index(i as isize).tab_stop(false).tab_group()
            .on_any_mouse_down(|_, w, _| w.prevent_default())
            .capture_key_down(cx.listener(move |this, ev: &KeyDownEvent, w, cx| {
                let keys = &mut this.screens.ask_keys;
                let stroke = &ev.keystroke;
                keys.down = None;
                if stroke.key == "tab" && !stroke.modifiers.control && !stroke.modifiers.alt && !stroke.modifiers.platform {
                    if stroke.modifiers.shift { w.focus_prev(); } else { w.focus_next(); }
                    if !keys.cards.iter().any(|(_, h)| h.contains_focused(w, cx)) { this.input.focus_handle(cx).focus(w); }
                    cx.stop_propagation();
                } else if !ev.is_held && matches!(stroke.key.as_str(), "enter" | "space") && !stroke.modifiers.modified() {
                    keys.down = w.focused(cx).map(|h| (h, stroke.key.clone()));
                }
            }))
            // GPUI clicks on key UP. A repeat, an old frame or a release over a different control is not a press.
            .capture_key_up(cx.listener(move |this, ev: &KeyUpEvent, w, _| {
                if !matches!(ev.keystroke.key.as_str(), "enter" | "space") { return }
                let keys = &mut this.screens.ask_keys;
                if !keys.cards.get(i).is_some_and(|(_, h)| h == &handle)
                    || !keys.down.take().is_some_and(|(h, key)| h.is_focused(w) && key == ev.keystroke.key) {
                    w.prevent_default();
                }
            }))
    }
}

pub(super) fn stop(d: Stateful<Div>, light: bool, deny: bool) -> Stateful<Div> {
    d.tab_index(if deny { -1 } else { 0 })
        .capture_any_mouse_down(|_, w, _| w.prevent_default())
        .focus(|mut s| {
            // Not 0: the Linux and Windows shaders sample over the blur's width and draw nothing without one, so the ring was there on a Mac only.
            s.box_shadow = Some(vec![BoxShadow { color: theme::color(light, "text").into(), offset: Point::default(), blur_radius: px(0.5), spread_radius: px(2.) }]);
            s
        })
}

fn card_frame(i: usize) -> Stateful<Div> {
    div().id(SharedString::from(format!("ask-{i}-card"))).w_full().flex_none().flex().border_1()
}

fn card_header() -> Div { div().flex().items_center().gap_2() }

fn card(frame: Stateful<Div>, cx: &mut Context<Backplane>, reg: &Reg, light: bool, input: Option<Entity<Composer>>, ask: &Ask, i: usize, expanded: bool, revising: bool, browser: bool) -> AnyElement {
    if ask.kind == "plan" { return plan_card(frame, cx, reg, light, input, ask, i, expanded, revising) }
    let c = |n: &str| theme::color(light, n);
    let rail = if ask.needs { "accent" } else if ask.kind == "input" { "input" } else { "bad" };
    let mut col = div().flex_1().min_w_0().flex().flex_col().gap_2().p_3();
    // the question and the command or detail it asks about are selectable text, after the thread's rows (a selection runs into them)
    let (head_text, detail_text) = Registry::scoped(reg, ASK_ROW + i, &format!("{ASK_ID}{}", ask.id), || {
        (line_text(reg, light, trs(&ask.head), ""), (ask.blocks.is_empty() && !ask.detail.is_empty()).then(|| line_text(reg, light, ask.detail.clone(), "")))
    });
    let mut head = card_header().child(div().flex_1().min_w_0().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(13.)).text_color(if ask.needs { c("accent") } else { c("text") }).child(head_text));
    if let Some(skip) = &ask.skip {
        let v = skip.value.clone();
        head = head.child(crate::ui::dismiss_x(light, format!("ask-{i}-skip"), format!("ask:{i}:skip"), &skip.label)
            // last, though drawn first: the first answer looks chosen, and Tab, Enter must not throw the question away
            .map(|d| stop(d, light, false).tab_index(1))
            .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(answer(&v)); cx.notify(); })));
    }
    col = col.child(head);
    if !ask.blocks.is_empty() {
        col = col.child(div().id(SharedString::from(format!("ask-{i}-body"))).max_h(px(220.)).overflow_y_scroll().flex().flex_col().gap_1().children(Registry::scoped(reg, ASK_ROW + i, &format!("{ASK_ID}{}-b", ask.id), || ask.blocks.iter().map(|b| crate::ui::block_in(b, light, 0, Some(reg))).collect::<Vec<_>>())));
    } else if let Some(detail) = detail_text {
        col = col.child(div().id(SharedString::from(format!("ask-{i}-detail"))).max_h(px(300.)).overflow_y_scroll().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(detail));
    }
    // the page the question is about is open in this thread's Browser, which is not on show
    if browser && ask.kind != "approval" {
        col = col.child(div().flex().child(with_rect(crate::ui::compact_action().id(SharedString::from(format!("ask-{i}-browser"))), || format!("ask:{i}:browser"))
            .px_3().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1().bg(c("raise")).border_color(c("line")).text_color(c("text")).hover(|s| s.bg(c("panel")))
            .child(trs("Open Browser"))
            .map(|d| stop(d, light, false))
            .on_click(cx.listener(|this, _, _, cx| { this.browser_show(); cx.notify(); }))));
    }
    let question = ask.kind == "input" && !ask.needs;
    let mut chip_els: Vec<AnyElement> = Vec::new();
    let mut longer_menu_el: Option<AnyElement> = None;
    if ask.kind == "approval" {
        let tool = crate::approval_cards_view::tool_name_from_head(&ask.head);
        let (active_thread, project_title, user_msgs_now) = ACTIVE_CTX.with(|ctx| ctx.borrow().clone());
        let is_longer_open = LONGER_OPEN.with(|lo| lo.borrow().as_deref() == Some(ask.id.as_str()));
        let mut deny_btns: Vec<(usize, &Button)> = Vec::new();
        for (j, b) in ask.buttons.iter().enumerate() {
            if b.value.ends_with("|decline") {
                deny_btns.push((j, b));
                continue;
            }
            if b.value.ends_with("|session") {
                let mut honest = b.clone();
                honest.label = crate::approval_cards_view::session_button_label(&tool);
                chip_els.push(
                    pill(cx, light, format!("ask-{i}-b{j}"), format!("ask:{i}:{j}"), &honest, false, ask.multi)
                        .into_any_element(),
                );
            } else {
                chip_els.push(
                    pill(cx, light, format!("ask-{i}-b{j}"), format!("ask:{i}:{j}"), b, false, ask.multi)
                        .into_any_element(),
                );
            }
        }
        // Calm "Allow longer ▾" toggle BEFORE Deny so Deny is never buried between allows.
        let toggle_ask_id = ask.id.clone();
        let longer_btn = with_rect(
            crate::ui::compact_action().id(SharedString::from(format!("ask-{i}-longer"))),
            || format!("ask:{i}:longer"),
        )
        .px_3()
        .py_1()
        .text_size(crate::scale::tpx(12.))
        .cursor_pointer()
        .border_1()
        .bg(if is_longer_open { c("panel") } else { c("raise") })
        .border_color(if is_longer_open { c("input") } else { c("line") })
        .text_color(c("text"))
        .hover(|s| s.bg(c("panel")))
        .child(crate::approval_cards_view::longer_button_label(is_longer_open))
        .map(|d| stop(d, light, false))
        .on_click(cx.listener(move |_, _, _, cx| {
            LONGER_OPEN.with(|lo| {
                let mut cur = lo.borrow_mut();
                if cur.as_deref() == Some(toggle_ask_id.as_str()) {
                    *cur = None;
                } else {
                    *cur = Some(toggle_ask_id.clone());
                }
            });
            cx.notify();
        }));
        chip_els.push(longer_btn.into_any_element());

        for (j, b) in deny_btns {
            chip_els.push(
                pill(cx, light, format!("ask-{i}-b{j}"), format!("ask:{i}:{j}"), b, false, ask.multi)
                    .into_any_element(),
            );
        }

        if is_longer_open {
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let mut menu_rows: Vec<AnyElement> = Vec::new();
            for (tag, hours) in [("24h", 24_u64), ("7d", 168_u64), ("30d", 720_u64)] {
                let until_ms = now_ms + (hours as i64) * 3_600_000;
                let lbl = crate::approval_cards_view::longer_preset_label(&tool, hours, until_ms);
                let notice = crate::approval_cards_view::resolved_grant_notice(
                    &tool,
                    "until_time",
                    Some(hours),
                    Some(until_ms),
                    None,
                );
                let ask_id = ask.id.clone();
                let th_id = active_thread.clone();
                menu_rows.push(
                    with_rect(
                        div().id(SharedString::from(format!("ask-{i}-longer-{tag}"))),
                        || format!("ask:{i}:longer:{tag}"),
                    )
                    .w_full()
                    .px_3()
                    .py_1()
                    .text_size(crate::scale::tpx(12.))
                    .text_color(c("text"))
                    .cursor_pointer()
                    .hover(|s| s.bg(c("raise")))
                    .child(lbl)
                    .map(|d| stop(d, light, false))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        LONGER_OPEN.with(|lo| *lo.borrow_mut() = None);
                        GRANT_NOTICE.with(|gn| *gn.borrow_mut() = Some((th_id.clone(), notice.clone(), user_msgs_now)));
                        crate::approval_cards_view::clear_refusal(&format!("card:{ask_id}"));
                        let _ = this.tx.try_send(crate::approval_cards_view::approval_decide_cmd(
                            &ask_id,
                            "until_time",
                            Some(until_ms),
                            false,
                        ));
                        cx.notify();
                    }))
                    .into_any_element(),
                );
            }
            if let Some(proj) = project_title.filter(|p| !p.trim().is_empty()) {
                let lbl = crate::approval_cards_view::longer_project_label(&tool, &proj);
                let notice = crate::approval_cards_view::resolved_grant_notice(
                    &tool,
                    "this_project",
                    None,
                    None,
                    Some(&proj),
                );
                let ask_id = ask.id.clone();
                let th_id = active_thread.clone();
                menu_rows.push(
                    with_rect(
                        div().id(SharedString::from(format!("ask-{i}-longer-project"))),
                        || format!("ask:{i}:longer:project"),
                    )
                    .w_full()
                    .px_3()
                    .py_1()
                    .text_size(crate::scale::tpx(12.))
                    .text_color(c("text"))
                    .cursor_pointer()
                    .border_t_1()
                    .border_color(c("line"))
                    .hover(|s| s.bg(c("raise")))
                    .child(lbl)
                    .map(|d| stop(d, light, false))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        LONGER_OPEN.with(|lo| *lo.borrow_mut() = None);
                        GRANT_NOTICE.with(|gn| *gn.borrow_mut() = Some((th_id.clone(), notice.clone(), user_msgs_now)));
                        crate::approval_cards_view::clear_refusal(&format!("card:{ask_id}"));
                        let _ = this.tx.try_send(crate::approval_cards_view::approval_decide_cmd(
                            &ask_id,
                            "this_project",
                            None,
                            false,
                        ));
                        cx.notify();
                    }))
                    .into_any_element(),
                );
            }
            longer_menu_el = Some(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .bg(c("view"))
                    .border_1()
                    .border_color(c("line"))
                    .children(menu_rows)
                    .into_any_element(),
            );
        }
    } else {
        chip_els = ask
            .buttons
            .iter()
            .enumerate()
            .map(|(j, b)| {
                pill(cx, light, format!("ask-{i}-b{j}"), format!("ask:{i}:{j}"), b, false, ask.multi)
                    .when(question, question_row).into_any_element()
            })
            .collect();
    }
    let chips = if question { question_options() } else { crate::ui::action_row().gap_2() };
    let chips = chips.children(chip_els);
    if let (true, Some(input)) = ((ask.needs || ask.inline_input) && !ask.pre.is_empty(), input) {
        let id = ask.id.clone();
        let sent = waits(&ask.id, &input.read(cx).content);
        let primary = !sent && (ask.typed || ask.buttons.is_empty() || ask.multi && ask.buttons.iter().any(|b| b.selected));
        let boxed = div().flex().gap_2().items_center()
            .child(with_rect(div(), || format!("ask:{i}:box")).flex_1().min_w_0().px_2().py_1().border_1().border_color(c("line")).bg(c("view")).child(input))
            .child(with_rect(crate::ui::compact_action().id(SharedString::from(format!("ask-{i}-go"))), || format!("ask:{i}:go")).min_w_0().px_3().py_1().cursor_pointer().text_size(crate::scale::tpx(12.))
                .bg(if primary { c("accent") } else { c("raise") }).text_color(if sent { c("faint") } else if primary { c("on-accent") } else { c("text") }).child(trs(&ask.go))
                .map(|d| stop(d, light, false))
                .on_click(cx.listener(move |this, _, _, cx| submit(this, &id, cx))));
        col = if ask.typed { col.child(boxed).child(chips) } else if ask.buttons.is_empty() { col.child(boxed) } else { col.child(chips).child(boxed) };
    } else {
        col = col.child(chips);
    }
    if let Some(menu) = longer_menu_el {
        col = col.child(menu);
    }
    col = col.children(crate::approval_cards_view::refusal_line(light, &format!("card:{}", ask.id)));
    framed(frame, light, rail, col)
}

/// The hub refused what the notice under the card already says was allowed.
pub fn not_granted() { GRANT_NOTICE.with(|gn| *gn.borrow_mut() = None); }

fn framed(frame: Stateful<Div>, light: bool, rail: &str, col: Div) -> AnyElement {
    frame.bg(theme::color(light, "panel")).border_color(theme::color(light, "line"))
        .child(div().w(px(3.)).flex_shrink_0().bg(theme::color(light, rail)))
        .child(col)
        .into_any_element()
}

// The drafts writer already separates hubs. Ask ids are unique on their hub.
fn draft_key(thread: &str, id: &str) -> String { format!("@ask:{thread}:{id}") }

fn keep(this: &mut Backplane, key: &str, text: &str) {
    if this.drafts.get(key).map_or(text.is_empty(), |old| old == text) { return }
    if text.is_empty() { this.drafts.remove(key); } else { this.drafts.insert(key.into(), text.into()); }
    this.screens.drafts.set(key, text);
}

/// Include the last edit even when the observer has not run yet.
pub fn save_boxes(this: &mut Backplane, cx: &App) {
    for (id, field) in this.screens.ask_inputs.clone() {
        let key = draft_key(&this.screens.ask_owner, &id);
        keep(this, &key, &field.read(cx).content.to_string());
    }
}

const TAG: u64 = 0x6173 << 48;
pub(super) struct Pending {
    thread: String, id: String, text: String, answer: String, pub(super) tag: Option<u64>,
}

fn retry(this: &mut Backplane, cx: &App) {
    if !this.screens.unsent.live { return }
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(TAG);
    let owner = &this.screens.ask_owner;
    let inputs = &this.screens.ask_inputs;
    this.screens.unsent.answers.retain_mut(|p| {
        if p.tag.is_some() || &p.thread != owner { return true }
        let Some(input) = inputs.get(&p.id) else { return false };
        if input.read(cx).content.as_ref() != p.text { return false }
        let tag = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let params = serde_json::json!({"id":p.id, "answer":p.answer, "receipt":true});
        if this.tx.try_send(Command::Ask("ask.answer".into(), params, tag)).is_err() {
            this.error = trs("The hub is not reachable. Try again.");
            return false
        }
        p.tag = Some(tag);
        on_its_way(&p.id, &p.text);
        true
    });
}

/// "Not sent: …" with the start of the words, which are back in the thread's message box.
fn not_sent(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let why = if line.chars().count() > 60 { line.chars().take(59).chain(['…']).collect() } else { line };
    crate::i18n::tf("send.failed.why", &[("why", why.into())])
}

/// A different answer closed the question. Put the words behind any newer
/// message in that thread. Never send them as a chat message automatically.
fn recover(this: &mut Backplane, thread: &str, open: &HashSet<String>, cx: &mut Context<Backplane>) {
    let prefix = draft_key(thread, "");
    let gone: Vec<_> = this.drafts.keys().filter(|key| key.strip_prefix(&prefix).is_some_and(|id| {
        !open.contains(id) && !this.screens.unsent.answers.iter().any(|p| p.id == id && p.tag.is_some())
    })).cloned().collect();
    for key in gone {
        let text = this.drafts[&key].clone();
        super::queue::words_back(this, thread.into(), &text, cx);
        keep(this, &key, "");
        this.note = not_sent(&text);
    }
}

pub fn answered(this: &mut Backplane, tag: u64, reply: &Value, cx: &mut Context<Backplane>) -> bool {
    if tag >> 48 != TAG >> 48 { return false }
    let Some(i) = this.screens.unsent.answers.iter().position(|p| p.tag == Some(tag)) else { return true };
    let p = this.screens.unsent.answers.remove(i);
    SENT.with(|s| s.borrow_mut().remove(&p.id));
    let key = draft_key(&p.thread, &p.id);
    let field = this.screens.ask_inputs.get(&p.id).filter(|_| p.thread == this.screens.ask_owner).cloned();
    if let Some(f) = &field { keep(this, &key, &f.read(cx).content.to_string()); }
    if reply["ok"] == true && reply["result"]["alreadyClosed"] != true {
        if this.drafts.get(&key) == Some(&p.text) {
            keep(this, &key, "");
            if let Some(f) = &field { f.update(cx, |i,cx| i.set(String::new(),cx)); }
        }
    } else if reply["ok"] != true {
        this.error = crate::i18n::tf("gpui.hub.refused.it", &[("why", trs(&crate::hub::rpc_error(reply)).into())]);
    }
    if field.is_none() && p.thread == this.screens.ask_owner {
        let open = this.screens.ask_inputs.keys().cloned().collect();
        recover(this, &p.thread, &open, cx);
    }
    cx.notify();
    true
}

/// The typed answer of an ask: its box's text, sent as `pre + text`. The words stay in the box, which goes with its card once the hub has them: an answer it
/// refuses (a full disk) is still there to send again. Until the hub answers, the same words are not sent twice (`waits`) and the button is grey.
pub fn submit(this: &mut Backplane, id: &str, cx: &mut Context<Backplane>) {
    // Fetch live remote bot task rows whenever a bot thread is active.
    let bot_id = if this.data["bot"]["kind"] == "bot" {
        string(&this.data["bot"], "id")
    } else {
        String::new()
    };
    let bot_changed = LAST_BOT_ID.with(|lb| {
        let mut cur = lb.borrow_mut();
        if *cur != bot_id {
            *cur = bot_id.clone();
            true
        } else {
            false
        }
    });
    if bot_changed {
        if bot_id.is_empty() {
            crate::bot_tasks_view::clear_live_tasks();
        } else {
            let _ = this.tx.try_send(crate::bot_tasks_view::fetch_tasks_cmd(&bot_id));
            let _ = this.tx.try_send(crate::approval_cards_view::fetch_cards_cmd());
        }
    }
    let asks = parse(&this.data["thread"]["asks"]);
    let (Some(ask), Some(input)) = (asks.iter().find(|a| a.id == id), this.screens.ask_inputs.get(id).cloned()) else { return };
    let text = input.read(cx).content.to_string();
    if waits(id, &text) { return }
    let Some(Command::Action(_, value)) = typed_answer(ask, &text) else { return };
    let Some((_, answer)) = value.split_once('|') else { return };
    let pending = &mut this.screens.unsent.answers;
    // The existing waits() guard expires if a reply never comes. An explicit
    // retry replaces the old attempt so that its late reply has no effect.
    pending.retain(|p| p.id != id);
    let thread = this.screens.ask_owner.clone();
    keep(this, &draft_key(&thread, id), &text);
    this.screens.unsent.answers.push(Pending { thread, id: id.into(), text, answer: answer.into(), tag: None });
    retry(this, cx);
    cx.notify();
}

/// One box per open typed ask or plan-revise drawer (keyed by its id), made when the ask arrives and dropped when it goes.
pub fn sync(this: &mut Backplane, cx: &mut Context<Backplane>) {
    let proj_title = string(&this.data["thread"]["project"], "title");
    let user_msgs = this.data["thread"]["entries"]
        .as_array()
        .map(|arr| arr.iter().filter(|e| e["kind"] == "user").count())
        .unwrap_or(0);
    ACTIVE_CTX.with(|ctx| {
        *ctx.borrow_mut() = (
            this.selected.clone(),
            if proj_title.is_empty() { None } else { Some(proj_title) },
            user_msgs,
        );
    });
    // Auto-clear the transient green grant banner when switching threads or after moving past the next turn.
    GRANT_NOTICE.with(|gn| {
        let mut cur = gn.borrow_mut();
        if let Some((ref th, _, at_msgs)) = *cur {
            if th != &this.selected || user_msgs > at_msgs + 1 {
                *cur = None;
            }
        }
    });
    // Fetch live remote bot task rows whenever a bot thread is active.
    let bot_id = if this.data["bot"]["kind"] == "bot" {
        string(&this.data["bot"], "id")
    } else {
        String::new()
    };
    let bot_changed = LAST_BOT_ID.with(|lb| {
        let mut cur = lb.borrow_mut();
        if *cur != bot_id {
            *cur = bot_id.clone();
            true
        } else {
            false
        }
    });
    if bot_changed {
        if bot_id.is_empty() {
            crate::bot_tasks_view::clear_live_tasks();
        } else {
            let _ = this.tx.try_send(crate::bot_tasks_view::fetch_tasks_cmd(&bot_id));
            let _ = this.tx.try_send(crate::approval_cards_view::fetch_cards_cmd());
        }
    }
    let asks = parse(&this.data["thread"]["asks"]);
    let keys = &mut this.screens.ask_keys;
    if keys.sync(&this.selected, &asks, cx) {
        let groups = keys.cards.iter().map(|(_, h)| h.clone()).collect();
        this.input.update(cx, |c, cx| { c.set_ask_groups(groups); cx.notify(); });
    }
    let open_ids: HashSet<String> = asks.iter().map(|a| a.id.clone()).collect();
    this.screens.proposals.prune(&open_ids);
    let needs_box = |a: &Ask| ((a.needs || a.inline_input) && !a.pre.is_empty()) || (a.revise && !a.revise_pre.is_empty());
    SENT.with(|s| s.borrow_mut().retain(|id, _| open_ids.contains(id)));
    let thread = super::attach::raw_id(&string(&this.data["thread"], "id")).to_string();
    // A loading picture can name a thread without its open questions.
    // Leave the last full picture alone until we know which boxes still exist.
    if thread.is_empty() || this.data["thread"]["loading"] == true || !this.data["thread"]["asks"].is_array() {
        save_boxes(this, cx);
        this.screens.ask_inputs.clear();
        this.screens.ask_owner.clear();
        return
    }
    let entering = thread != this.screens.ask_owner;
    let closing = this.screens.ask_inputs.keys().any(|id| !open_ids.contains(id));
    if entering || closing { save_boxes(this, cx); }
    if entering {
        this.screens.ask_inputs.clear();
        this.screens.ask_owner = thread.clone();
    }
    let interrupted = this.screens.unsent.answers.iter().any(|p| p.thread == thread && p.tag.is_none());
    if entering || closing || interrupted { recover(this, &thread, &open_ids, cx); }
    this.screens.ask_inputs.retain(|id, _| asks.iter().any(|a| needs_box(a) && a.id == *id));
    this.screens.plan_expanded.retain(|id| asks.iter().any(|a| a.id == *id));
    if let Some(ref rev) = this.screens.plan_revising {
        if !asks.iter().any(|a| a.revise && a.id == *rev) { this.screens.plan_revising = None; }
    }
    for a in asks.iter().filter(|a| needs_box(a)) {
        if this.screens.ask_inputs.contains_key(&a.id) { continue; }
        let input = cx.new(|cx| Composer::with_context(cx, "AskInput"));
        let placeholder = if a.revise { trs("What should change in the plan?") } else { trs(&a.placeholder) };
        input.update(cx, |i, _| i.set_placeholder(&placeholder));
        let key = draft_key(&thread, &a.id);
        if let Some(text) = this.drafts.get(&key).cloned() {
            input.update(cx, |i, cx| i.set(text, cx));
            if a.revise { this.screens.plan_revising = Some(a.id.clone()); }
        }
        let id = a.id.clone();
        cx.subscribe(&input, move |this, _, ev: &ComposerEvent, cx| if matches!(ev, ComposerEvent::Submit) { submit(this, &id, cx); }).detach();
        let revise = a.revise;
        let aid = a.id.clone();
        cx.observe(&input, move |this, field, cx| {
            if this.screens.ask_inputs.get(&aid) != Some(&field) { return }
            keep(this, &key, &field.read(cx).content.to_string());
            if revise { cx.notify(); }
        }).detach();
        this.screens.ask_inputs.insert(a.id.clone(), input);
    }
    retry(this, cx);
}

/// A bot thread's remote tasks, above the message box; none when it has none.
pub fn tasks(cx: &mut Context<Backplane>, light: bool) -> Option<AnyElement> {
    let live = crate::bot_tasks_view::live_tasks_snapshot();
    (!live.is_empty()).then(|| div().id("bot-tasks").max_h(px(320.)).overflow_y_scroll().child(crate::bot_tasks_view::render_task_rows(cx, light, &live, None)).into_any_element())
}

/// The open asks' cards, under the thread's last row (ui.rs `ask_rows`); none when nothing waits. Their text is on the timeline's surface, as a
/// message's is: drag, double and triple click, Shift+click, right-click Copy.
pub fn view(keys: &Keys, cx: &mut Context<Backplane>, reg: &Reg, light: bool, inputs: &std::collections::HashMap<String, Entity<Composer>>, asks: &Value, ticks: &super::proposal_card::Ticks, expanded: &HashSet<String>, revising: Option<&str>, browser: bool) -> Option<AnyElement> {
    let active_thread = ACTIVE_CTX.with(|ctx| ctx.borrow().0.clone());
    let asks = parse(asks);
    let notice = GRANT_NOTICE.with(|gn| {
        gn.borrow()
            .as_ref()
            .filter(|(th, _, _)| th == &active_thread)
            .map(|(_, msg, _)| msg.clone())
    });
    let show_stale = crate::approval_cards_view::take_stale_banner();
    if asks.is_empty() && notice.is_none() && !show_stale { return None; }
    let mut cards: Vec<AnyElement> = Vec::new();
    if show_stale {
        if let Some(stale_msg) = crate::bot_tasks_view::keyed_line("approval.stale", None, true) {
            let c = |n: &str| theme::color(light, n);
            cards.push(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .bg(c("panel"))
                    .border_1()
                    .border_color(c("line"))
                    .child(div().flex_1().min_w_0().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(stale_msg))
                    .child(
                        div()
                            .id("ask-stale-dismiss")
                            .text_size(crate::scale::tpx(12.))
                            .text_color(c("dim"))
                            .cursor_pointer()
                            .hover(|s| s.text_color(c("text")))
                            .child("×")
                            .on_click(cx.listener(|_, _, _, cx| {
                                crate::approval_cards_view::clear_stale_banner();
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
    }
    for (i, a) in asks.iter().enumerate() {
        let frame = keys.frame(i, cx);
        cards.push(match &a.proposal {
            Some(p) => framed(frame, light, "accent", super::proposal_card::body(cx, light, i, p, ticks)),
            None => card(frame, cx, reg, light, inputs.get(&a.id).cloned(), a, i, expanded.contains(&a.id), revising == Some(a.id.as_str()), browser),
        });
    }
    if let Some(msg) = notice.filter(|_| !show_stale) {
        let c = |n: &str| theme::color(light, n);
        let banner = div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .px_3()
            .py_2()
            .bg(c("panel"))
            .border_1()
            .border_color(c("line"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(crate::scale::tpx(12.))
                    .text_color(c("ok"))
                    .child(msg),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        with_rect(div().id("ask-grant-change"), || "ask:grant:change".to_string())
                            .text_size(crate::scale::tpx(12.))
                            .text_color(c("accent"))
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.85))
                            .child(crate::approval_cards_view::change_link_label())
                            .on_click(cx.listener(|this, _, _, cx| {
                                crate::screens::settings::open_permissions(this, cx);
                            })),
                    )
                    .child(
                        with_rect(div().id("ask-grant-dismiss"), || "ask:grant:dismiss".to_string())
                            .text_size(crate::scale::tpx(12.))
                            .text_color(c("dim"))
                            .cursor_pointer()
                            .hover(|s| s.text_color(c("text")))
                            .child("×")
                            .on_click(cx.listener(|_, _, _, cx| {
                                GRANT_NOTICE.with(|gn| *gn.borrow_mut() = None);
                                cx.notify();
                            })),
                    ),
            );
        cards.push(banner.into_any_element());
    }
    Some(div().id("asks").tab_group().w_full().flex().flex_col().gap_2().children(cards).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test; // gpui::* also exports a `test` macro
    fn std_ask() -> Value { serde_json::from_str(r#"[{"id":"a1","kind":"permission","head":"Run Bash?","detail":"ls -la","blocks":[],
        "buttons":[{"label":"Allow","value":"a1|accept","primary":true},{"label":"Session","value":"a1|session","primary":false},{"label":"Deny","value":"a1|decline","primary":false}]}]"#).unwrap() }

    #[test] fn a_settings_proposal_is_a_card_among_the_asks_in_its_place() {
        let mut asks = std_ask();
        asks.as_array_mut().unwrap().insert(0, serde_json::json!({"id":"pref", "kind":"approval", "head":"Suggested settings", "proposal":{"items":[{"key":"theme"}]}}));
        let a = parse(&asks);
        assert_eq!(a.iter().map(|a| (a.id.as_str(), a.proposal.is_some())).collect::<Vec<_>>(), [("pref", true), ("a1", false)]);
    }
    #[test] fn escape_dismisses_a_question_only_from_an_empty_box() {
        let mut asks = serde_json::json!([{"id":"q", "kind":"input", "head":"Which?", "inlineInput":true, "pre":"q|", "skip":{"label":"Dismiss","value":"q|"}, "buttons":[]}]);
        let a = &parse(&asks)[0];
        assert_eq!(escaped(a, " \n").as_deref(), Some("q|"), "the empty answer: dismissed");
        assert_eq!(escaped(a, "keep the LDO"), None, "typed words are not thrown away");
        asks[0].as_object_mut().unwrap().remove("skip");
        assert_eq!(escaped(&parse(&asks)[0], ""), None);
    }
    #[test] fn pressing_sends_answer_with_the_buttons_value() {
        match answer("a1|decline") { Command::Action(a, v) => assert_eq!((a.as_str(), v.as_str()), ("answer", "a1|decline")), c => panic!("{c:?}") }
    }
    #[test] fn plan_card_parses_revise_pre_and_sends_prefixed_feedback() {
        let a = parse(&serde_json::from_str(r##"[{"id":"kp1","kind":"plan","head":"Proposed plan","detail":"","revise":true,"revisePre":"kp1|revise:","raw":"# Steps\n1. A",
            "blocks":[{"tag":"h1","kids":[{"text":"Steps"}]}],"buttons":[{"label":"Implement","value":"kp1|implement","primary":true},{"label":"Dismiss","value":"kp1|dismiss","primary":false}]}]"##).unwrap());
        assert!(a[0].revise && a[0].revise_pre == "kp1|revise:");
        assert_eq!(copy_text_of(&a[0]), "# Steps\n1. A");
        assert!(typed_answer(&a[0], " ").is_none());
        match typed_answer(&a[0], " Keep LDO ").unwrap() {
            Command::Action(n, v) => assert_eq!((n.as_str(), v.as_str()), ("answer", "kp1|revise:Keep LDO")),
            c => panic!("{c:?}"),
        }
    }
    #[test] fn a_typed_answer_goes_once_until_the_hub_refuses_it() {
        assert!(!waits("k1", "CAN")); on_its_way("k1", "CAN ");
        assert!(waits("k1", " CAN")); assert!(!waits("k1", "CAN bus") && !waits("k2", "CAN"));
        may_send_again(); assert!(!waits("k1", "CAN"));
        on_its_way("k1", ""); assert!(!waits("k1", ""), "a list's ticks may have changed: the hub looks at them");
        SENT.with(|s| s.borrow_mut().insert("k1".into(), ("CAN".into(), std::time::Instant::now().checked_sub(std::time::Duration::from_secs(11)).unwrap())));
        assert!(!waits("k1", "CAN"), "an answer that never comes holds none up");
    }
    #[test] fn keeps_every_ask_and_skips_malformed() {
        let many: Vec<Value> = (0..20).map(|i| serde_json::from_str(&format!(r#"{{"id":"x{i}","buttons":[]}}"#)).unwrap()).collect();
        assert_eq!(parse(&Value::Array(many)).len(), 20, "no ask may be hidden");
        assert!(parse(&serde_json::from_str(r#"[{"kind":"permission"}]"#).unwrap()).is_empty());
        assert!(parse(&Value::Null).is_empty());
    }
    #[test] fn parses_structured_question_with_descriptions_multi_select_and_inline_input() {
        let a = parse(&serde_json::from_str(r#"[{"id":"q1","kind":"input","head":"The agent asks · Interfaces","detail":"Pick interfaces","blocks":[],"multi":true,"inlineInput":true,"pre":"q1|submit:","placeholder":"Or type another answer","go":"Submit","skip":{"label":"Dismiss","value":"q1|","primary":false},"buttons":[{"label":"USB-C","description":"Power + data","value":"q1|toggle:0","primary":false,"selected":true},{"label":"SWD","description":"Debug header","value":"q1|toggle:1","primary":false,"selected":false},{"label":"Submit","value":"q1|submit","primary":true}]}]"#).unwrap());
        assert_eq!(a.len(), 1);
        assert!(a[0].multi && a[0].inline_input);
        assert_eq!(a[0].buttons.len(), 2, "only the inline Submit should be shown");
        assert!(matches!(typed_answer(&a[0], " "), Some(Command::Action(_, v)) if v == "q1|submit:"));
        assert_eq!(a[0].buttons[0].description, "Power + data");
        assert!(a[0].buttons[0].selected && !a[0].buttons[1].selected);
        match typed_answer(&a[0], " CAN ").unwrap() {
            Command::Action(n, v) => assert_eq!((n.as_str(), v.as_str()), ("answer", "q1|submit:CAN")),
            c => panic!("{c:?}"),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_permission_key_stays_with_its_question() {
        let out = crate::screens::size_matrix::child("screens::asks::tests::permission_keys_in_a_window", &crate::tmp::dir("ask-key-home")).output().unwrap();
        assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "a_permission_key_stays_with_its_question runs this in its own home"]
    fn permission_keys_in_a_window() {
        use serde_json::json;
        gpui::enable_headless_windows();
        Application::headless().with_assets(crate::art::Assets).run(move |cx| {
            crate::art::load_fonts(cx);
            cx.bind_keys(crate::keys::bindings(&crate::local::Local::default()));
            let (tx, mut rx) = tokio::sync::mpsc::channel(256);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1280.), px(900.)));
            let window = cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, move |w, cx| cx.new(|cx| {
                let mut a = crate::screens::text_bounds::test_app(w, cx, crate::tmp::dir("ask-key").join("unused"));
                (a.pair, a.usable, a.tx) = (None, true, tx);
                a.sidebar_open = false;
                a.selected = "t".into();
                a.status = "Connected".into();
                a.screens.unsent.live = true;
                a.timeline.reset(1);
                a.data = json!({"thread":{"id":"t","entries":[{"id":"m","kind":"user","text":"Check this."}]}});
                a.input.focus_handle(cx).focus(w);
                a
            })).unwrap();
            let draw = |cx: &mut App| AnyWindowHandle::from(window).update(cx, |_, w, cx| { w.refresh(); w.draw(cx).clear() }).unwrap();
            let show = |cx: &mut App, asks: Value| {
                window.update(cx, |a, _, cx| {
                    a.data["thread"]["asks"] = asks;
                    sync(a, cx);
                    cx.notify();
                }).unwrap();
                draw(cx);
                draw(cx);
            };
            let message = |cx: &mut App| window.update(cx, |a, w, cx| a.input.focus_handle(cx).is_focused(w)).unwrap();
            let key = |cx: &mut App, name: &str, held: bool, up: bool| {
                let keystroke = Keystroke::parse(name).unwrap();
                AnyWindowHandle::from(window).update(cx, |_, w, cx| {
                    w.dispatch_event(if up { PlatformInput::KeyUp(KeyUpEvent { keystroke }) }
                        else { PlatformInput::KeyDown(KeyDownEvent { keystroke, is_held: held }) }, cx);
                }).unwrap();
                draw(cx);
            };
            let press = |cx: &mut App, name: &str| { key(cx, name, false, false); key(cx, name, false, true); };
            let mut answers = || {
                let mut sent = vec![];
                while let Ok(c) = rx.try_recv() {
                    match c {
                        Command::Action(action, value) if action == "answer" => sent.push(value),
                        Command::Ask(_, _, crate::screens::unsent::TAG) => sent.push("message".into()),
                        _ => {}
                    }
                }
                sent
            };
            let request = |id: &str| json!({"id":id,"kind":"approval","head":"Run Bash?","buttons":[
                {"label":"Allow","value":format!("{id}|accept"),"primary":true},{"label":"Deny","value":format!("{id}|decline")}]});
            show(cx, json!([request("first"), request("second")]));
            assert!(message(cx), "a new question must not take focus");
            press(cx, "tab");
            assert!(!message(cx), "Tab did not reach Deny");
            press(cx, "shift-tab");
            assert!(message(cx), "reverse Tab from Deny must leave the cards");
            window.update(cx, |a, _, cx| a.input.update(cx, |i, cx| i.set("Half written".into(), cx))).unwrap();
            let draft = |cx: &mut App| window.update(cx, |a, _, cx| {
                (a.input.read(cx).content.to_string(), a.screens.unsent.items.len())
            }).unwrap();
            press(cx, "tab");
            press(cx, "tab"); // Allow on the first card
            show(cx, json!([request("second")])); // another device answered the first
            assert!(message(cx), "the next card must not inherit focus");
            press(cx, "enter");
            assert_eq!(draft(cx), ("Half written".into(), 0), "Enter meant for Allow sent the draft");
            assert!(answers().is_empty());
            std::thread::sleep(std::time::Duration::from_millis(1050));
            press(cx, "enter");
            assert_eq!(draft(cx), (String::new(), 1));
            assert_eq!(answers(), ["message"]);
            press(cx, "tab");
            press(cx, "space");
            assert_eq!(answers(), ["second|decline"]);
            press(cx, "tab");
            key(cx, "enter", true, false);
            key(cx, "enter", false, true);
            assert!(answers().is_empty(), "a held key must not grant permission");
            press(cx, "enter");
            assert_eq!(answers(), ["second|accept"]);
            key(cx, "space", false, false);
            show(cx, json!([{"id":"q","kind":"input","head":"Which?","buttons":[{"label":"Red","value":"q|red"}]}]));
            key(cx, "space", false, true);
            assert!(message(cx));
            assert!(answers().is_empty(), "release after replacement");
            press(cx, "tab");
            press(cx, "enter");
            assert_eq!(answers(), ["q|red"]);
            press(cx, "tab");
            assert!(message(cx), "Tab must also leave the last card");
            // the dismiss x is drawn first and comes last
            show(cx, json!([{"id":"x","kind":"input","head":"Which?","skip":{"label":"Dismiss","value":"x|"},
                "buttons":[{"label":"Red","value":"x|red","primary":true},{"label":"Blue","value":"x|blue"}]}]));
            press(cx, "tab"); press(cx, "enter"); assert_eq!(answers(), ["x|red"]);
            press(cx, "tab"); press(cx, "enter"); assert_eq!(answers(), ["x|blue"]);
            press(cx, "tab"); press(cx, "enter"); assert_eq!(answers(), ["x|"]);
            press(cx, "tab"); assert!(message(cx), "after the dismiss x, the message");
            show(cx, json!([request("same")]));
            press(cx, "tab");
            press(cx, "tab");
            let mut other = request("same");
            other["detail"] = json!("different command");
            show(cx, json!([other]));
            press(cx, "enter");
            assert!(message(cx) && answers().is_empty(), "a redrawn command must be chosen again");
            std::process::exit(0);
        });
    }
}

#[cfg(all(test, target_os = "linux"))]
crate::screens::text_bounds::isolated_window!(r154_answer, |a, cx, _| {
    a.data = serde_json::json!({"thread":{"id":"one","asks":[{"id":"q","needs":true,"pre":"q|text:"}]}});
    sync(a, cx);
    a.screens.ask_inputs["q"].clone().update(cx, |i,cx| i.set("mine".into(),cx));
    let saved = a.data.clone();
    a.data = serde_json::json!({"thread":{"id":"two","asks":[]}});
    sync(a, cx);
    a.data = saved;
    sync(a, cx);
    assert_eq!(a.screens.ask_inputs["q"].read(cx).content.as_ref(), "mine");
});

#[cfg(all(test, target_os = "linux"))]
fn type_answer(a: &mut Backplane, cx: &mut Context<Backplane>) {
    a.selected = "t1".into();
    a.data = serde_json::json!({"thread":{"id":"t1","asks":[{"id":"q1","needs":true,"pre":"q1|"}]}});
    sync(a, cx);
    a.screens.ask_inputs["q1"].clone().update(cx, |i,cx| i.set("one | two".into(),cx));
}

#[cfg(all(test, target_os = "linux"))]
crate::screens::text_bounds::isolated_window!(answer_kept_close, |a, cx, _| {
    let home = crate::tmp::dir("question");
    let file = home.join("gpui-drafts.json");
    a.screens.drafts.retarget(file.clone());
    type_answer(a, cx);
    a.texts_put_away(cx);
    a.screens.ask_inputs.clear();
    a.screens.ask_owner.clear();
    a.drafts = crate::screens::drafts::load(&file);
    sync(a, cx);
    assert_eq!(a.screens.ask_inputs["q1"].read(cx).content.as_ref(), "one | two");
});

#[cfg(all(test, target_os = "linux"))]
crate::screens::text_bounds::isolated_window!(answer_kept_drop, |a, cx, rx| {
    use crate::hub::Event;
    use serde_json::json;
    type_answer(a, cx);
    a.screens.unsent.live = true;
    submit(a, "q1", cx);
    submit(a, "q1", cx);
    let first: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert_eq!(first.len(), 1);
    a.receive(Event::Error("gone".into()), cx);
    a.screens.unsent.live = true;
    sync(a, cx);
    sync(a, cx);
    let mut sent = std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|c| match c {
        Command::Ask(m, p, tag) if m == "ask.answer" => Some((p, tag)),
        _ => None,
    });
    let (p, tag) = sent.next().expect("the unanswered press goes again");
    assert_eq!(p["id"], "q1");
    assert_eq!(p["answer"], "one | two");
    assert!(sent.next().is_none());
    a.receive(Event::Answer(tag, json!({"ok":true})), cx);
    a.data["thread"]["asks"] = json!([]);
    sync(a, cx);
    assert!(a.input.read(cx).content.is_empty());
});

#[cfg(all(test, target_os = "linux"))]
crate::screens::text_bounds::isolated_window!(answer_kept_closed_elsewhere, |a, cx, _| {
    type_answer(a, cx);
    a.input.update(cx, |i,cx| i.set("newer words".into(),cx));
    a.data["thread"]["asks"] = serde_json::json!([]);
    sync(a, cx);
    sync(a, cx);
    assert_eq!(a.input.read(cx).content.as_ref(), "newer words\n\none | two");
    assert_eq!(a.note, not_sent("one | two"));
    assert!(a.note.contains("one | two"), "{}", a.note);
    let long = not_sent(&"word\n".repeat(40)); assert!(long.ends_with('…') && !long.contains('\n') && long.chars().count() < 90, "{long}");
});

#[cfg(all(test, target_os = "linux"))]
crate::screens::text_bounds::isolated_window!(answer_kept_race, |a, cx, rx| {
    use serde_json::json;
    type_answer(a, cx);
    a.screens.unsent.live = true;
    submit(a, "q1", cx);
    let Command::Ask(_, _, tag) = rx.try_recv().unwrap() else { panic!() };
    a.data["thread"]["asks"] = json!([]);
    sync(a, cx);
    assert!(a.input.read(cx).content.is_empty());
    a.receive(crate::hub::Event::Answer(tag, json!({"ok":true,"result":{"alreadyClosed":true}})), cx);
    assert_eq!(a.input.read(cx).content.as_ref(), "one | two");
});

#[cfg(all(test, target_os = "linux"))]
crate::screens::text_bounds::isolated_window!(answer_kept_loading, |a, cx, _| {
    use serde_json::json;
    type_answer(a, cx);
    let page = |thread| crate::hub::Event::Picture(json!({"shown":{"thread":thread}}), Default::default());
    a.receive(page(json!({"id":"t2","entries":[],"asks":[]})), cx);
    a.input.update(cx, |i,cx| i.set("another thread".into(),cx));
    a.receive(page(json!({"id":"t1","loading":true,"entries":[],"asks":[]})), cx);
    assert!(a.input.read(cx).content.is_empty());
    a.receive(page(json!({"id":"t1","entries":[],"asks":[]})), cx);
    assert_eq!(a.input.read(cx).content.as_ref(), "one | two");
    assert_eq!(a.drafts["t2"], "another thread");
});

#[cfg(all(test, target_os = "linux"))]
crate::screens::text_bounds::isolated_window!(answer_kept_later_typing, |a, cx, rx| {
    use serde_json::json;
    type_answer(a, cx);
    a.screens.unsent.live = true;
    submit(a, "q1", cx);
    let Command::Ask(_, _, tag) = rx.try_recv().unwrap() else { panic!() };
    a.screens.ask_inputs["q1"].clone().update(cx, |i,cx| i.set("later".into(),cx));
    a.receive(crate::hub::Event::Answer(tag, json!({"ok":true})), cx);
    a.data["thread"]["asks"] = json!([]);
    sync(a, cx);
    assert_eq!(a.input.read(cx).content.as_ref(), "later");
});
