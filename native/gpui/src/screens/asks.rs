//! Asks and approvals: `thread.asks` from the hub.
//! Four shapes: proposed plan cards (`kind == "plan"` with elevated header, rich Markdown body,
//! Copy / Expand / Implement / inline Revise / Dismiss), standard permission/input cards, settings
//! proposals, and buy-thread "Backplane needs" cards.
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
    pub has_proposal: bool,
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
        Some(Ask {
            id, kind: string(a, "kind"), head: string(a, "head"), detail: string(a, "detail"),
            blocks: a["blocks"].as_array().cloned().unwrap_or_default(),
            buttons: a["buttons"].as_array().into_iter().flatten().filter_map(button).collect(),
            needs: a["needs"].as_bool().unwrap_or(false), typed: a["typed"].as_bool().unwrap_or(false),
            multi: a["multi"].as_bool().unwrap_or(false),
            inline_input: a["inlineInput"].as_bool().unwrap_or(false),
            pre: string(a, "pre"), placeholder: string(a, "placeholder"),
            go: string(a, "go"),
            skip: button(&a["skip"]),
            revise: a["revise"] == true,
            revise_pre: string(a, "revisePre"),
            raw: string(a, "raw"),
            has_proposal: super::proposal_modal::parse(a).is_some(),
        })
    }).collect()
}

/// What pressing a button sends.
pub fn answer(value: &str) -> Command { Command::Action("answer".into(), value.to_string()) }

/// What the typed box sends: the ask's `pre` or `revise_pre` and the trimmed text, nothing for empty text.
pub fn typed_answer(ask: &Ask, text: &str) -> Option<Command> {
    let t = text.trim();
    if t.is_empty() { return None }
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
    d.on_click(cx.listener(move |this, _, _, cx| {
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

fn plan_card(cx: &mut Context<Backplane>, reg: &Reg, light: bool, input: Option<Entity<Composer>>, ask: &Ask, i: usize, expanded: bool, revising: bool, toggle: Stateful<Div>) -> AnyElement {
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
            .on_click(cx.listener(move |_, _, window, cx| { super::copyable::copy(&copy_id, &raw, window, cx); })));
    }
    hdr_btns = hdr_btns.child(div().id(SharedString::from(format!("ask-{i}-expand"))).px_2().py(px(2.)).border_1().border_color(c("line")).bg(c("panel")).text_size(crate::scale::tpx(11.)).text_color(c("dim")).cursor_pointer().hover(|s| s.bg(c("raise")).text_color(c("text")))
        .child(if expanded { trs("Collapse") } else { trs("Expand") })
        .on_click(cx.listener(move |this, _, _, cx| {
            if !this.screens.plan_expanded.remove(&aid_exp) { this.screens.plan_expanded.insert(aid_exp.clone()); }
            cx.notify();
        })));
    let head = div().flex().flex_wrap().items_center().justify_between().gap_2().child(left).child(hdr_btns.child(toggle));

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
            let can_send = !input.read(cx).content.trim().is_empty();
            content = content.child(div().pt_2().border_t_1().border_color(c("line")).flex().flex_wrap().items_center().gap_2()
                .child(div().flex_1().flex_basis(px(220.)).min_w_0().px_2().py_1().border_1().border_color(c("input")).bg(c("view")).child(input))
                .child(div().id(SharedString::from(format!("ask-{i}-revise-send"))).px_3().py_1().text_size(crate::scale::tpx(12.)).border_1()
                    .border_color(c(if can_send { "input" } else { "line" }))
                    .bg(c(if can_send { "input" } else { "raise" }))
                    .text_color(c(if can_send { "on-accent" } else { "faint" }))
                    .when(can_send, |d| d.cursor_pointer().hover(|s| s.opacity(0.9)))
                    .child(trs("Send revision"))
                    .on_click(cx.listener(move |this, _, _, cx| submit(this, &sid, cx))))
                .child(div().id(SharedString::from(format!("ask-{i}-revise-cancel"))).px_2().py_1().text_size(crate::scale::tpx(12.)).text_color(c("dim")).cursor_pointer().hover(|s| s.text_color(c("text")))
                    .child(trs("Cancel"))
                    .on_click(cx.listener(|this, _, _, cx| { this.screens.plan_revising = None; cx.notify(); }))));
        }
    }

    card_frame(i).bg(c("panel")).border_color(c("input"))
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

fn card_frame(i: usize) -> Stateful<Div> {
    div().id(SharedString::from(format!("ask-{i}-card"))).w_full().flex_none().flex().border_1()
}

fn card_header() -> Div { div().flex().items_center().gap_2() }

fn card(cx: &mut Context<Backplane>, reg: &Reg, light: bool, input: Option<Entity<Composer>>, ask: &Ask, i: usize, expanded: bool, revising: bool, toggle: Stateful<Div>) -> AnyElement {
    if ask.kind == "plan" { return plan_card(cx, reg, light, input, ask, i, expanded, revising, toggle) }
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
        head = head.child(crate::ui::compact_action().id(SharedString::from(format!("ask-{i}-skip"))).text_size(crate::scale::tpx(11.)).text_color(c("dim")).cursor_pointer().hover(|s| s.text_color(c("text"))).child(trs(&skip.label))
            .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(answer(&v)); cx.notify(); })));
    }
    col = col.child(head.child(toggle));
    if !ask.blocks.is_empty() {
        col = col.child(div().id(SharedString::from(format!("ask-{i}-body"))).max_h(px(220.)).overflow_y_scroll().flex().flex_col().gap_1().children(Registry::scoped(reg, ASK_ROW + i, &format!("{ASK_ID}{}-b", ask.id), || ask.blocks.iter().map(|b| crate::ui::block_in(b, light, 0, Some(reg))).collect::<Vec<_>>())));
    } else if let Some(detail) = detail_text {
        col = col.child(div().id(SharedString::from(format!("ask-{i}-detail"))).max_h(px(300.)).overflow_y_scroll().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(detail));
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        LONGER_OPEN.with(|lo| *lo.borrow_mut() = None);
                        GRANT_NOTICE.with(|gn| *gn.borrow_mut() = Some((th_id.clone(), notice.clone(), user_msgs_now)));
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        LONGER_OPEN.with(|lo| *lo.borrow_mut() = None);
                        GRANT_NOTICE.with(|gn| *gn.borrow_mut() = Some((th_id.clone(), notice.clone(), user_msgs_now)));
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
        let boxed = div().flex().gap_2().items_center()
            .child(with_rect(div(), || format!("ask:{i}:box")).flex_1().min_w_0().px_2().py_1().border_1().border_color(c("line")).bg(c("view")).child(input))
            .child(with_rect(crate::ui::compact_action().id(SharedString::from(format!("ask-{i}-go"))), || format!("ask:{i}:go")).min_w_0().px_3().py_1().cursor_pointer().text_size(crate::scale::tpx(12.))
                .bg(if ask.typed || ask.buttons.is_empty() { c("accent") } else { c("raise") }).text_color(if ask.typed || ask.buttons.is_empty() { c("on-accent") } else { c("text") }).child(trs(&ask.go))
                .on_click(cx.listener(move |this, _, _, cx| submit(this, &id, cx))));
        col = if ask.typed { col.child(boxed).child(chips) } else if ask.buttons.is_empty() { col.child(boxed) } else { col.child(chips).child(boxed) };
    } else {
        col = col.child(chips);
    }
    if let Some(menu) = longer_menu_el {
        col = col.child(menu);
    }
    card_frame(i).bg(c("panel")).border_color(c("line"))
        .child(div().w(px(3.)).flex_shrink_0().bg(c(rail)))
        .child(col)
        .into_any_element()
}

/// The typed answer of an ask: its box's text, sent as `pre + text`; the box is cleared once sent.
pub fn submit(this: &mut Backplane, id: &str, cx: &mut Context<Backplane>) {
    if this.screens.hidden_asks.contains(&(this.selected.clone(),id.to_owned())) { return }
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
    if let Some(cmd) = typed_answer(ask, &text) {
        let _ = this.tx.try_send(cmd);
        input.update(cx, |i, cx| i.set(String::new(), cx));
        if this.screens.plan_revising.as_deref() == Some(id) { this.screens.plan_revising = None; }
    }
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
    let open_ids: HashSet<String> = asks.iter().map(|a| a.id.clone()).collect();
    this.screens.hidden_asks.retain(|(th, id)| th == &this.selected && open_ids.contains(id));
    this.screens.proposal_modal.prune(&open_ids);
    let needs_box = |a: &Ask| ((a.needs || a.inline_input) && !a.pre.is_empty()) || (a.revise && !a.revise_pre.is_empty());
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
        let id = a.id.clone();
        cx.subscribe(&input, move |this, _, ev: &ComposerEvent, cx| if matches!(ev, ComposerEvent::Submit) { submit(this, &id, cx); }).detach();
        if a.revise { cx.observe(&input, |_, _, cx| cx.notify()).detach(); }
        this.screens.ask_inputs.insert(a.id.clone(), input);
    }
}

// Only the first settings proposal owns the modal. After it is collapsed,
// expose its Show action without rendering the proposal as an approval card.
fn inline_asks(asks: &Value, thread: &str, hidden: &HashSet<(String, String)>) -> Vec<Ask> {
    parse(asks).into_iter().filter(|a| !a.has_proposal || hidden.contains(&(thread.to_owned(), a.id.clone()))).collect()
}

fn ask_stack() -> Stateful<Div> {
    div().id("asks").max_h(px(620.)).overflow_y_scroll().flex().flex_col().gap_2()
}

/// The asks card stack above the composer, scrolling when tall; none when the thread has no open ask.
/// Their text is on the timeline's surface (`timeline_down`): drag, double and triple click, Shift+click, right-click Copy; the buttons work as before.
pub fn view(cx: &mut Context<Backplane>, reg: &Reg, light: bool, inputs: &std::collections::HashMap<String, Entity<Composer>>, asks: &Value, hidden: &HashSet<(String,String)>, expanded: &HashSet<String>, revising: Option<&str>) -> Option<AnyElement> {
    reg.borrow_mut().begin_asks();
    let active_thread = ACTIVE_CTX.with(|ctx| ctx.borrow().0.clone());
    let asks = inline_asks(asks, &active_thread, hidden);
    let notice = GRANT_NOTICE.with(|gn| {
        gn.borrow()
            .as_ref()
            .filter(|(th, _, _)| th == &active_thread)
            .map(|(_, msg, _)| msg.clone())
    });
    let live_tasks = crate::bot_tasks_view::live_tasks_snapshot();
    let show_stale = crate::approval_cards_view::take_stale_banner();
    if asks.is_empty() && notice.is_none() && live_tasks.is_empty() && !show_stale { return None; }
    let mut cards: Vec<AnyElement> = Vec::new();
    if !live_tasks.is_empty() {
        cards.push(crate::bot_tasks_view::render_task_rows(cx, light, &live_tasks, None).into_any_element());
    }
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
        let key = (active_thread.clone(), a.id.clone());
        let collapsed = hidden.contains(&key);
        let label = if collapsed { crate::i18n::trs("Show") } else { crate::i18n::trs("Hide") };
        // This is a local disclosure only. Neither choice answers or grants permission.
        let toggle = crate::ui::compact_action().id(SharedString::from(format!("ask-{i}-toggle"))).px_2().py_1().cursor_pointer()
            .text_color(theme::color(light, "dim")).hover(|s| s.bg(theme::color(light,"raise")))
            .tooltip(crate::keys::tip(&label, "", light))
            .child(if collapsed { label } else { "×".to_string() })
            .on_click(cx.listener(move |this, _, w, cx| {
                if key.0 != this.selected { return }
                if !this.screens.hidden_asks.remove(&key) {
                    this.screens.hidden_asks.insert(key.clone());
                    w.focus(&this.screens.root_focus);
                }
                cx.notify();
            }));
        cards.push(if collapsed {
            let title = if a.has_proposal { crate::i18n::trs("Suggested settings") } else { a.head.clone() };
            div().w_full().flex_none().flex().items_center()
                .child(div().min_w_0().flex_1().truncate().child(title)).child(toggle).into_any_element()
        } else {
            card(cx, reg, light, inputs.get(&a.id).cloned(), a, i, expanded.contains(&a.id), revising == Some(a.id.as_str()), toggle)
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
    Some(ask_stack().children(cards)
        .on_mouse_down(MouseButton::Left, cx.listener(|this, e, w, cx| this.timeline_down(e, w, cx))).on_mouse_down(MouseButton::Right, cx.listener(|this, e, w, cx| this.timeline_down(e, w, cx)))
        .on_mouse_move(cx.listener(|this, e, _, cx| this.timeline_move(e, cx))).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test; // gpui::* also exports a `test` macro
    fn std_ask() -> Value { serde_json::from_str(r#"[{"id":"a1","kind":"permission","head":"Run Bash?","detail":"ls -la","blocks":[],
        "buttons":[{"label":"Allow","value":"a1|accept","primary":true},{"label":"Session","value":"a1|session","primary":false},{"label":"Deny","value":"a1|decline","primary":false}]}]"#).unwrap() }
    fn node(tag: &str, mut el: impl Styled, children: Vec<TestLayoutNode>) -> TestLayoutNode {
        let mut style = Style::default();
        style.refine(el.style());
        TestLayoutNode::Container { tag: Some(tag.into()), style, children }
    }

    // Like GPUI TextLayout, only wrap when given a definite width. Intrinsic
    // measurements see the entire string, even when it contains spaces.
    fn text(tag: &str, value: &str) -> TestLayoutNode {
        let natural = value.chars().count() as f32 * 7.;
        TestLayoutNode::Leaf {
            tag: Some(tag.into()),
            style: Style::default(),
            measure: Box::new(move |known, available| {
                let width = known.width.or(match available.width {
                    AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                }).unwrap_or(px(natural));
                let used = f32::from(width).clamp(1., natural);
                size(px(used), px(18. * (natural / used).ceil()))
            }),
        }
    }

    #[test]
    fn open_question_keeps_the_toolbar_at_the_bottom() {
        for (width, height) in [(1434., 1104.), (734., 800.), (404., 510.)] {
            let header = node("head", card_header(), vec![
                node("title", div().flex_1().min_w_0(), vec![text("heading", "The agent asks · Commit Attribution Fix")]),
                node("skip", crate::ui::compact_action(), vec![text("skip-label", "Dismiss")]),
                node("hide", crate::ui::compact_action().px_2().py_1(), vec![text("cross", "×")]),
            ]);
            let options = node("options", question_options(), (0..3).map(|i| {
                node(&format!("option-{i}"), question_row(pill_frame(true)), vec![
                    node("label", pill_line(), vec![text("choice", "Update commits")]),
                    node("description", pill_line(), vec![text("lines", &"Keep existing history. ".repeat(12))]),
                ])
            }).collect());
            let content = node("content", div().flex_1().min_w_0().flex().flex_col().gap_2().p_3(), vec![
                header, text("detail", &"Which commits should change? ".repeat(10)), options,
                node("answer", div().h(px(30.)), vec![]),
            ]);
            let card = node("card", card_frame(0), vec![
                node("rail", div().w(px(3.)).flex_shrink_0(), vec![]), content,
            ]);
            let column = node("column", crate::ui::composer_column(), vec![
                node("asks", ask_stack(), vec![card]),
                node("box", div().min_h(px(60.)), vec![]),
                node("bar", crate::screens::bar::row(), ["Model", "Attach", "Stop", "Send"].into_iter()
                    .map(|name| node(name, crate::screens::bar::fit(div().flex_none().px_3()), vec![text("action", name)])).collect()),
            ]);
            let pane = node("pane", div().w(px(width)).h(px(height)).flex().flex_col(), vec![
                node("timeline", div().flex_1().min_h_0(), vec![]),
                node("dock", crate::ui::composer_dock(true), vec![column]),
            ]);
            let (_, layout) = compute_test_layout(pane, size(px(width).into(), px(height).into()), px(16.));
            let b = |name: &str| layout[name].bounds;
            assert_eq!(b("Send").bottom(), px(height - 12.), "toolbar at {width}");
            assert_eq!(b("asks").bottom() + px(8.), b("box").top());
            assert!(b("timeline").size.height > px(0.));
            assert_eq!(b("card").right(), b("box").right());
            assert!(b("hide").right() <= b("card").right() - px(12.));
            assert!(b("skip").right() < b("hide").left());
            assert!(b("lines").size.height > px(18.));
            if width > 500. {
                assert_eq!(b("asks").bottom(), b("card").bottom(), "unnecessary scroll at {width}");
            } else {
                assert!(b("asks").bottom() < b("card").bottom());
            }
        }
    }

    #[test]
    fn long_options_wrap_inside_the_card() {
        for width in [220., 360., 868.] {
            let described = node("option", question_row(pill_frame(true)), vec![
                node("title", pill_line(), vec![text("label", &"Wait for both changes ".repeat(10))]),
                node("detail", pill_line(), vec![text("description", &"a".repeat(300))]),
            ]);
            let plain = node("plain", question_row(pill_frame(false)), vec![text("plain-label", &"x".repeat(180))]);
            let toggle = node("toggle", question_row(pill_frame(false)), vec![
                node("row", toggle_row(), vec![
                    node("tick", div().flex_none().size(px(13.)), vec![]),
                    node("words", toggle_words(), vec![text("toggle-label", &"Select this build ".repeat(12))]),
                ]),
            ]);
            let later = node("later", question_row(pill_frame(false)), vec![text("later-label", "Later")]);
            let submit = node("submit", question_row(pill_frame(false)), vec![text("submit-label", "Submit")]);
            // An approval action can contain the full tool name, and shares a flex line
            // with other buttons instead of using the single-column question layout.
            let allow = node("allow", pill_frame(false), vec![text("allow-label", &"tool".repeat(80))]);
            let approval = node("approval", div().flex().flex_wrap().gap_2(), vec![allow]);
            let options = node("options", question_options(), vec![described, plain, toggle, later, submit, approval]);
            let card = node("card", div().w(px(width)).p_3().flex().flex_col(), vec![options]);
            let (_, layout) = compute_test_layout(card, size(px(width).into(), AvailableSpace::MinContent), px(16.));
            for (name, button) in [("label", "option"), ("description", "option"), ("plain-label", "plain"), ("toggle-label", "toggle"), ("allow-label", "allow")] {
                let b = layout[button].bounds;
                let t = layout[name].bounds;
                assert!(b.left() >= px(12.) && b.right() <= px(width - 12.), "{button} at {width}: {b:?}");
                assert!(t.left() > b.left() && t.right() < b.right() && t.bottom() < b.bottom(), "{name}: {t:?} in {b:?}");
                assert!(t.size.height > px(18.), "{name} did not wrap at {width}");
            }
            assert!(layout["description"].bounds.top() > layout["label"].bounds.bottom());
            assert!(layout["toggle-label"].bounds.left() > layout["tick"].bounds.right());
            // A short choice following a long one should stay legible on one line.
            assert_eq!(layout["later-label"].bounds.size.height, px(18.));
            assert_eq!(layout["submit-label"].bounds.size.height, px(18.));
            assert!(layout["later"].bounds.bottom() < layout["submit"].bounds.top());
            assert!(layout["submit"].bounds.bottom() <= layout["card"].bounds.bottom());
        }
    }

    #[test] fn buy_it_list_items_are_checkboxes_without_their_text_marks() {
        let a = parse(&serde_json::from_str(r#"[{"id":"p","kind":"input","needs":true,"pick":true,"buttons":[{"label":"\u2713 Main board","value":"p|toggle:0","primary":false,"on":true},{"label":"\u2717 Enclosure","value":"p|toggle:1","primary":false,"on":false},{"label":"Continue","value":"p|go","primary":true}]}]"#).unwrap());
        let b = &a[0].buttons;
        assert_eq!((b[0].label.as_str(), b[0].selected, b[0].check), ("Main board", true, true));
        assert_eq!((b[1].label.as_str(), b[1].selected, b[1].check), ("Enclosure", false, true));
        assert!(!b[2].check && b[2].label == "Continue", "Continue stays a button");
    }
    #[test]
    fn hiding_a_pending_proposal_keeps_its_show_action_scoped_to_the_thread() {
        let mut asks = std_ask();
        asks.as_array_mut().unwrap().push(serde_json::json!({
            "id":"pref", "kind":"approval", "head":"Theme", "proposal":{"items":[{"key":"theme"}]}
        }));
        let original = asks.clone();
        let hidden = HashSet::from([("one".to_owned(), "pref".to_owned())]);
        let one = inline_asks(&asks, "one", &hidden);
        assert_eq!(one.len(), 2);
        assert!(one[1].has_proposal);
        let other = inline_asks(&asks, "two", &hidden);
        assert_eq!(other.len(), 1);
        assert_eq!(other[0].buttons[0].value, "a1|accept");
        assert_eq!(asks, original);
    }
    #[test] fn parses_a_permission_ask() {
        let a = parse(&std_ask());
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].head, "Run Bash?");
        assert_eq!(a[0].buttons.iter().map(|b| b.value.as_str()).collect::<Vec<_>>(), ["a1|accept", "a1|session", "a1|decline"]);
        assert!(a[0].buttons[0].primary && !a[0].needs);
    }
    #[test] fn pressing_sends_answer_with_the_buttons_value() {
        match answer("a1|decline") { Command::Action(a, v) => assert_eq!((a.as_str(), v.as_str()), ("answer", "a1|decline")), c => panic!("{c:?}") }
    }
    #[test] fn needs_card_sends_pre_plus_text_and_nothing_when_empty() {
        let a = parse(&serde_json::from_str(r#"[{"id":"q","kind":"input","needs":true,"head":"Backplane needs","detail":"Ship where?","blocks":[],"typed":true,"pre":"q|",
            "placeholder":"Type it here","go":"Continue","skip":{"label":"Skip","value":"q|","primary":false},"buttons":[{"label":"US","value":"q|US","primary":true}]}]"#).unwrap());
        assert!(a[0].needs && a[0].typed);
        assert_eq!(a[0].skip.as_ref().unwrap().value, "q|");
        assert!(typed_answer(&a[0], "   ").is_none());
        match typed_answer(&a[0], " US east ").unwrap() { Command::Action(n, v) => assert_eq!((n.as_str(), v.as_str()), ("answer", "q|US east")), c => panic!("{c:?}") }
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
        assert_eq!(a[0].buttons.len(), 3);
        assert_eq!(a[0].buttons[0].description, "Power + data");
        assert!(a[0].buttons[0].selected && !a[0].buttons[1].selected);
        match typed_answer(&a[0], " CAN ").unwrap() {
            Command::Action(n, v) => assert_eq!((n.as_str(), v.as_str()), ("answer", "q1|submit:CAN")),
            c => panic!("{c:?}"),
        }
    }
}
