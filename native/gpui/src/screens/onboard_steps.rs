//! The bodies of setup's three steps, drawn from the hub's `tour` (present/onboard.rs): tools and agents, the first project, bots.
//! Every word, every state and the gate are the hub's; this file only lays them out.
use super::settings::{self, FieldSlot};
use crate::{hub::Command, i18n::{t, trs}, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::collections::HashMap;

/// The widest a step's column gets.
pub const COLUMN: f32 = 960.;
const GAP: f32 = 12.;

/// The column's width in a window `w` px wide, and how many cards stand side by side in it: (width, agent cards, small tiles).
pub fn columns(w: f32) -> (f32, usize, usize) {
    let col = (w - 48.).clamp(120., COLUMN);
    if col >= 760. { (col, 2, 3) } else if col >= 520. { (col, 1, 2) } else { (col, 1, 1) }
}
/// Whether Continue answers: the hub's gate, open when it sends none.
pub fn gate_open(tour: &Value) -> bool { tour["gate"]["ok"] != false }
/// Why Continue waits, "" when it does not.
pub fn gate_text(tour: &Value) -> String { if gate_open(tour) { String::new() } else { string(&tour["gate"], "text") } }
/// Agents on this computer first (a card each), then the ones that are not (a small tile each), both in the hub's order.
pub fn split_agents(tour: &Value) -> (Vec<&Value>, Vec<&Value>) {
    tour["agents"].as_array().into_iter().flatten().partition(|a| a["installed"] == true || a["accounts"].as_array().is_some_and(|x| !x.is_empty()))
}

/// The project step's box for what to build, and how many lines of it show: at least, at most (past that it scrolls).
pub const PROMPT: &str = "obprompt";
pub const PROMPT_LINES: (f32, f32) = (5., 14.);

/// The boxes the step on screen draws itself: the project's, the assistant's name and its cat's custom colour.
pub fn own_fields(tour: &Value) -> impl Iterator<Item = &Value> {
    Some(&tour["project"]["prompt"]).into_iter().chain(list(&tour["project"]["fields"])).chain(Some(&tour["name_field"]).filter(|f| f.is_object())).chain(Some(&tour["cat"]["fields"][1])).filter(|f| f["name"].is_string())
}

fn list<'a>(v: &'a Value) -> impl Iterator<Item = &'a Value> { v.as_array().into_iter().flatten() }

/// A solid star (icons.json has only the outline): five points on the 24 x 24 grid.
fn solid_star(size: f32, color: Rgba) -> AnyElement {
    static STAR: std::sync::OnceLock<crate::art::Mark> = std::sync::OnceLock::new();
    let m = STAR.get_or_init(|| crate::art::Mark {
        /* i18n-ok: an svg path */ segs: crate::art::parse_d("M12 2 L15.09 8.26 L22 9.27 L17 14.14 L18.18 21.02 L12 17.77 L5.82 21.02 L7 14.14 L2 9.27 L8.91 8.26 Z"),
        vb: [0., 0., 24., 24.],
    });
    crate::art::mark(m, size, u32::from(color) >> 8).into_any_element()
}

/// A box on setup's page: the theme's panel, line and corners. What it holds to press or fill in is the kit's (kit.rs).
pub(super) fn card<E: Styled>(light: bool, e: E) -> E { e.bg(theme::color(light, "panel")).border_1().border_color(theme::color(light, "line")).rounded(theme::round(3.)) }
/// The lettering of a box's name.
fn name_of(size: f32, words: String) -> Div { theme::heads(div().text_size(crate::scale::tpx(size)).font_weight(FontWeight::SEMIBOLD)).child(words) }
fn small(light: bool, tone: &str) -> Div { div().text_size(crate::scale::tpx(12.)).line_height(crate::scale::tpx(17.)).text_color(theme::color(light, tone)) }

/// Presses an action the way every setup control does: typed text first, the last refusal gone.
fn go(d: Stateful<Div>, cx: &mut Context<Backplane>, action: String, value: String) -> Stateful<Div> {
    d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
        settings::flush_fields(this);
        let b = settings::Btn { label: String::new(), action: action.clone(), value: value.clone(), on: false };
        if action == "open-url" { if settings::openable(&value) { cx.open_url(&value); } }
        else if !super::onboard::press(this, &b, cx) { let _ = this.tx.try_send(Command::Action(action.clone(), value.clone())); }
        cx.notify();
    }))
}

/// What a found tool says under its name: nothing the mark beside it says already.
pub fn tool_note(t: &Value) -> String {
    let note = string(t, "note");
    if note.is_empty() || (t["state"] == "ready" && note == "Installed") { string(t, "desc") } else { note }
}
/// A list's buttons as quiet ones: blue is kept for Continue and for what a found agent still needs.
fn quiet(v: &Value) -> Value {
    let mut v = v.clone();
    for b in v.as_array_mut().into_iter().flatten() { b["on"] = Value::Bool(false); }
    v
}

fn button(cx: &mut Context<Backplane>, light: bool, id: String, b: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let (label, action, value) = (string(b, "label"), string(b, "action"), string(b, "value"));
    let d = div().id(SharedString::from(id)).flex_shrink_0().h(crate::scale::tpx(28.)).px_3().flex().items_center().gap(px(6.))
        .text_size(crate::scale::tpx(12.)).whitespace_nowrap();
    let d = super::kit::button(light, d, b["on"] == true);
    let art = if action == "open-url" { Some("external-link") } else if action.contains("install") || label == "Install" { Some("download") } else { None };
    let d = d.children(art.map(|n| crate::art::icon(n, 13., c(if b["on"] == true { "on-accent" } else { "dim" }))));
    go(d.child(trs(&label)), cx, action, value).into_any_element()
}
fn buttons(cx: &mut Context<Backplane>, light: bool, id: &str, v: &Value) -> Vec<AnyElement> {
    list(v).enumerate().map(|(i, b)| button(cx, light, format!("{id}-b{i}"), b)).collect()
}

fn heading(light: bool, title: String, note: String) -> Div {
    div().flex().items_baseline().gap_3().pb_2()
        .child(name_of(14., title).flex_shrink_0())
        .child(small(light, "faint").flex_1().min_w_0().child(note))
}

/// The slim bar over every step: the logo, and the three steps with a line between them. A step already passed is a way back.
pub fn stepper(cx: &mut Context<Backplane>, light: bool, tour: &Value, w: f32) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let at = tour["step"].as_u64().unwrap_or(0) as usize;
    let words = w > 760.;
    let mut row = div().flex().items_center().gap_3();
    for (i, s) in list(&tour["steps"]).enumerate() {
        if i > 0 { row = row.child(div().w(px(if words { 32. } else { 16. })).h(px(1.)).bg(c(if i <= at { "accent" } else { "line" }))); }
        let (here, past) = (i == at, i < at);
        // The digit's line starts at the box's inner top and is a pixel taller than the room there: the renderer rounds a baseline down to
        // a whole pixel, and in a line of just that room it is a hair short of the middle's (13.96, drawn at 13: a pixel high).
        let digit = || div().line_height(crate::scale::tpx(19.)).child(format!("{}", i + 1));
        let num = crate::ui::with_rect(div(), || format!("setup-mark-{}", i + 1)).size(crate::scale::tpx(20.)).flex_shrink_0().flex().items_center().justify_center().border_1().rounded(theme::round(3.)).text_size(crate::scale::tpx(11.)).font_weight(FontWeight::SEMIBOLD);
        let num = if here { num.bg(c("accent")).border_color(c("accent")).text_color(c("on-accent")).items_start().child(digit()) }
            else if past { num.border_color(c("accent")).child(crate::art::icon("check", 12., c("accent"))) }
            else { num.border_color(c("line")).text_color(c("faint")).items_start().child(digit()) };
        let d = div().id(SharedString::from(format!("setup-step-{i}"))).flex().items_center().gap_2().child(num)
            .when(words || here, |d| d.child(theme::heads(div()).whitespace_nowrap().text_size(crate::scale::tpx(12.)).text_color(c(if here { "text" } else { "dim" }))
                .when(here, |d| d.font_weight(FontWeight::SEMIBOLD)).child(trs(&string(s, "title")))));
        row = row.child(if past { go(d.hover(|s| s.opacity(0.8)), cx, "ob-go".into(), string(s, "id")).into_any_element() } else { d.into_any_element() });
    }
    div().id("setup-top").w_full().h(crate::scale::tpx(48.)).flex_shrink_0().px_6().flex().items_center().gap_6()
        .bg(c("panel")).border_b_1().border_color(c("rule"))
        .child(div().flex().items_center().gap_2().child(crate::art::logo(light, 20., "onboard-logo"))
            .when(words, |d| d.child(div().text_size(crate::scale::tpx(13.)).font_weight(FontWeight::SEMIBOLD).child("Backplane"))))
        .child(row).into_any_element()
}

fn hero(light: bool, tour: &Value) -> Div {
    let body = string(tour, "body");
    div().w_full().flex().flex_col().gap_2()
        .child(theme::heads(div().text_size(crate::scale::tpx(26.)).line_height(crate::scale::tpx(33.)).font_weight(FontWeight::BOLD)).child(trs(&string(tour, "title"))))
        .when(!body.is_empty(), |d| d.child(div().text_size(crate::scale::tpx(14.)).line_height(crate::scale::tpx(21.)).text_color(theme::color(light, "dim")).child(trs(&body))))
}

fn tool_row(cx: &mut Context<Backplane>, light: bool, t: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let (id, state) = (string(t, "id"), string(t, "state"));
    let (version, path) = (string(t, "version"), string(t, "path"));
    let line = trs(&tool_note(t));
    let mark = match state.as_str() {
        "ready" => Some(("check", "ok", trs("Installed"))), "failed" => Some(("circle-alert", "bad", trs("Failed"))),
        "installing" => Some(("download", "accent", trs("Installing"))), "checking" => Some(("search", "faint", trs("Checking"))), _ => None,
    };
    let mut words = div().flex_1().min_w_0().flex().flex_col()
        .child(div().flex().items_baseline().gap_2()
            .child(div().flex_shrink_0().text_size(crate::scale::tpx(13.)).font_weight(FontWeight::SEMIBOLD).child(string(t, "name")))
            .when(!version.is_empty(), |d| d.child(small(light, "dim").min_w_0().truncate().child(version))));
    if !line.is_empty() { words = words.child(small(light, if state == "failed" { "bad" } else { "faint" }).child(line)); }
    if !path.is_empty() { words = words.child(small(light, "faint").truncate().child(path)); }
    if let Some(p) = t["progress"].as_f64() {
        words = words.child(div().mt_1().w_full().h(px(3.)).bg(c("line")).child(div().h_full().w(relative(p.clamp(0., 1.) as f32)).bg(c("accent"))));
    }
    let btns = buttons(cx, light, &format!("setup-tool-{id}"), &quiet(&t["buttons"]));
    let inline_btns = if btns.len() > 1 {
        words = words.child(div().pt_2().flex().flex_wrap().gap_2().children(btns));
        vec![]
    } else {
        btns
    };
    div().id(SharedString::from(format!("setup-tool-{id}"))).w_full().min_h(crate::scale::tpx(52.)).px_3().py_2().flex().items_center().gap_3()
        .child(match crate::art::tool_logo(&id, 28.) { Some(l) => l.into_any_element(), None => div().size(px(28.)).flex_shrink_0().flex().items_center().justify_center().bg(c("raise")).child(crate::art::icon("wrench", 16., c("dim"))).into_any_element() })
        .child(words)
        .children(mark.map(|(i, tone, word)| div().flex_shrink_0().flex().items_center().gap_1().child(crate::art::icon(i, 13., c(tone))).child(small(light, tone).whitespace_nowrap().child(word))))
        .children(inline_btns)
        .into_any_element()
}

/// One of an agent's three marks (installed, working, set up): a tick, or an empty ring.
fn flag(light: bool, on: bool, word: String) -> Div {
    let c = |n: &str| theme::color(light, n);
    div().flex().items_center().gap_1()
        .child(if on { crate::art::icon("check", 12., c("ok")) } else { crate::art::icon("circle", 10., c("faint")) })
        .child(small(light, if on { "text" } else { "faint" }).whitespace_nowrap().child(word))
}

fn account_row(cx: &mut Context<Backplane>, light: bool, agent: &str, a: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let id = string(a, "id");
    let (ready, default) = (a["ready"] == true, a["default"] == true);
    let detail = { let d = string(a, "detail"); if d == string(a, "label") { String::new() } else { d } };
    let mut d = div().w_full().min_h(crate::scale::tpx(30.)).flex().items_center().gap_2()
        .child(div().size(px(6.)).flex_shrink_0().bg(c(if ready { "ok" } else { "faint" })))
        .child(div().flex_1().min_w_0().flex().items_baseline().gap_2()
            .child(div().min_w_0().truncate().text_size(crate::scale::tpx(12.)).child(trs(&string(a, "label"))))
            .when(!detail.is_empty(), |d| d.child(small(light, "faint").min_w_0().truncate().child(trs(&detail)))));
    if a["star"].is_object() || default {
        let sid = SharedString::from(format!("setup-star-{agent}-{id}"));
        let s = div().id(sid).flex_shrink_0().h(crate::scale::tpx(24.)).px_2().flex().items_center().gap(px(5.))
            .child(if default { solid_star(13., c("accent")) } else { crate::art::icon("star", 13., c("dim")) })
            .child(small(light, if default { "accent" } else { "dim" }).whitespace_nowrap().child(if default { trs("Default") } else { trs("Make default") }));
        d = d.child(if default { s.into_any_element() } else {
            go(super::kit::quiet(light, s).tooltip(crate::keys::tip("Make this default", "", light)), cx, string(&a["star"], "action"), string(&a["star"], "value")).into_any_element()
        });
    }
    d.children(buttons(cx, light, &format!("setup-acct-{agent}-{id}"), &a["buttons"])).into_any_element()
}

fn agent_card(cx: &mut Context<Backplane>, light: bool, a: &Value, w: f32) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let id = string(a, "id");
    let set_up = a["setup"] == true;
    let models: Vec<String> = list(&a["models"]).map(|m| m.as_str().map(str::to_string).unwrap_or_else(|| string(m, "name"))).filter(|m| !m.is_empty()).collect();
    let status = string(a, "status");
    let accounts: Vec<AnyElement> = list(&a["accounts"]).map(|x| account_row(cx, light, &id, x)).collect();
    let mut card = div().id(SharedString::from(format!("setup-agent-{id}"))).w(px(w)).min_w_0().p_3().flex().flex_col().gap_2().map(|d| self::card(light, d))
        .child(div().w_full().flex().items_center().gap_2()
            .child(super::picker::logo(&string(a, "logo")))
            .child(name_of(14., string(a, "name")).flex_1().min_w_0().truncate())
            .children(buttons(cx, light, &format!("setup-agent-{id}"), &a["buttons"])))
        .child(div().flex().flex_wrap().gap_x_4().gap_y_1()
            .child(flag(light, a["installed"] == true, trs("Installed"))).child(flag(light, a["working"] == true, t("onboard.step.fact.working"))).child(flag(light, set_up, t("onboard.step.fact.setup"))));
    if !status.is_empty() { card = card.child(small(light, "dim").child(trs(&status))); }
    if !accounts.is_empty() { card = card.child(div().w_full().pt_1().border_t_1().border_color(c("line")).flex().flex_col().children(accounts)); }
    if !models.is_empty() {
        // all of them: a long list (an agent that lists every model of its services) scrolls in its own box
        card = card.child(div().id(SharedString::from(format!("setup-models-{id}"))).w_full().max_h(crate::scale::tpx(74.)).overflow_y_scroll().pt_2().border_t_1().border_color(c("line"))
            .flex().flex_wrap().gap_1()
            .children(models.into_iter().map(|m| small(light, "dim").max_w_full().truncate().px(px(6.)).rounded(theme::round(2.)).bg(c("raise")).child(m))));
    }
    card.into_any_element()
}

fn agent_tile(cx: &mut Context<Backplane>, light: bool, a: &Value, w: f32) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let id = string(a, "id");
    div().id(SharedString::from(format!("setup-agent-{id}"))).w(px(w)).min_w_0().min_h(crate::scale::tpx(48.)).px_3().py_2().flex().items_center().gap_2()
        .border_1().border_color(c("line")).rounded(theme::round(3.))
        .child(super::picker::logo(&string(a, "logo")))
        .child(div().flex_1().min_w_0().flex().flex_col()
            .child(div().truncate().text_size(crate::scale::tpx(13.)).child(string(a, "name")))
            .child(small(light, "faint").truncate().child({ let s = string(a, "status"); if s.is_empty() { trs("Not installed") } else { trs(&s) } })))
        .children(buttons(cx, light, &format!("setup-agent-{id}"), &quiet(&a["buttons"])))
        .into_any_element()
}

fn grid(items: Vec<AnyElement>) -> Div { div().w_full().flex().flex_wrap().gap(px(GAP)).children(items) }
fn cell(col: f32, n: usize) -> f32 { ((col - GAP * (n as f32 - 1.)) / n as f32).floor() }

/// Nothing to see: where the box it fills ends up on the page, moved into view once when `want` is set.
fn seen(want: &std::rc::Rc<std::cell::Cell<bool>>, scroll: &ScrollHandle) -> AnyElement {
    let (want, scroll) = (want.clone(), scroll.clone());
    canvas(|_, _, _| (), move |b: Bounds<Pixels>, _, window: &mut Window, _| {
        if !want.take() { return }
        let (v, o) = (scroll.bounds(), scroll.offset());
        if let Some(y) = super::onboard::into_view((f32::from(v.top()), f32::from(v.bottom())), f32::from(o.y), f32::from(b.top()), f32::from(b.bottom())) { scroll.set_offset(point(o.x, px(y))); window.on_next_frame(|w, _| w.refresh()); }
    }).absolute().top_0().left_0().size_full().into_any_element()
}

/// Step 1: what is on this computer, and which agent does the work.
pub fn setup(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, tour: &Value, acct: &super::accounts::Accounts, term: &super::term::Term, signin: (std::rc::Rc<std::cell::Cell<bool>>, ScrollHandle), w: f32) -> Div {
    let c = |n: &str| theme::color(light, n);
    let (col, cards, tiles) = columns(w);
    let refresh = string(tour, "refresh_action");
    let tool_n = if cards == 2 { 2 } else { 1 };
    let mut tools = Vec::new();
    for g in list(&tour["tools"]) {
        let mut rows = card(light, div().w_full().flex_1().flex().flex_col());
        for (i, t) in list(&g["items"]).enumerate() {
            let r = tool_row(cx, light, t);
            rows = rows.child(div().w_full().when(i > 0, |d| d.border_t_1().border_color(c("line"))).child(r));
        }
        tools.push(div().w(px(cell(col, tool_n))).flex().flex_col().child(heading(light, trs(&string(g, "title")), String::new())).child(rows).into_any_element());
    }
    let locate = tour["kicad_locate"].is_object().then(|| {
        let parsed = settings::parse(&serde_json::json!({"rows": [tour["kicad_locate"]]}));
        parsed.into_iter().next().map(|r| {
            card(light, div().id("setup-kicad-locate").w_full().px_3()).when(r.tone == "warn", |d| d.border_color(c("bad")))
                .child(settings::row_el(cx, light, fields, None, None, term, &r, 999, col - 24.))
                .into_any_element()
        })
    }).flatten();
    let (here, missing) = split_agents(tour);
    let here: Vec<AnyElement> = here.into_iter().map(|a| agent_card(cx, light, a, cell(col, cards))).collect();
    let missing: Vec<AnyElement> = missing.into_iter().map(|a| agent_tile(cx, light, a, cell(col, tiles))).collect();
    let head = heading(light, trs("Agents"), trs("The starred one is used for new threads."));
    let mut agents = div().w_full().flex().flex_col().gap(px(GAP));
    if !here.is_empty() { agents = agents.child(grid(here)); }
    if !missing.is_empty() { agents = agents.child(grid(missing)); }
    // a sign-in under way, from an agent's Sign in
    let panel = string(tour, "panel");
    let rows = if panel.is_empty() { vec![] } else { super::accounts::panel(cx, light, acct, &panel) };
    if !rows.is_empty() { agents = agents.child(div().id("setup-signin").relative().child(seen(&signin.0, &signin.1)).w_full().p_3().flex().flex_col().gap_3().map(|d| card(light, d)).children(rows)); }
    div().w(px(col)).flex().flex_col().gap_6()
        .child(div().w_full().flex().items_start().gap_4().child(hero(light, tour).flex_1().min_w_0())
            .when(!refresh.is_empty(), |d| d.child(button(cx, light, "setup-header-refresh".into(), &serde_json::json!({"label": trs("Refresh"), "action": refresh, "value": ""})))))
        .children(org_row(tour).map(|r| org_line(cx, light, r)))
        .child(grid(tools)).children(locate).child(div().w_full().flex().flex_col().child(head).child(agents))
}

/// A labelled box.
fn field(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, f: &Value) -> Option<Div> {
    let c = |n: &str| theme::color(light, n);
    let name = string(f, "name");
    let slot = fields.get(&name)?;
    let h = slot.input.focus_handle(cx);
    let (note, error) = (string(f, "note"), string(f, "error"));
    Some(div().w_full().flex().flex_col().gap(px(6.))
        .child(div().text_size(crate::scale::tpx(12.)).font_weight(FontWeight::SEMIBOLD).child(trs(&string(f, "label"))))
        .child(div().id(SharedString::from(format!("setup-field-{name}"))).w_full().min_h(crate::scale::tpx(38.)).px_3().flex().items_center()
            .map(|d| super::kit::well(light, d)).when(!error.is_empty(), |d| d.border_color(c("bad"))).cursor_text()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| { window.focus(&h); cx.stop_propagation(); })
            .child(slot.input.clone()))
        .when(!note.is_empty(), |d| d.child(small(light, "faint").child(trs(&note))))
        .when(!error.is_empty(), |d| d.child(small(light, "bad").child(trs(&error)))))
}

/// What to build, in the person's words: a tall box, its label with what leaving it blank means.
fn prompt_field(light: bool, fields: &HashMap<String, FieldSlot>, f: &Value, cx: &mut Context<Backplane>) -> Option<Div> {
    let slot = fields.get(PROMPT)?;
    let h = slot.input.focus_handle(cx);
    Some(div().w_full().flex().flex_col().gap(px(6.))
        .child(div().w_full().flex().flex_wrap().items_baseline().gap_x_3()
            .child(div().text_size(crate::scale::tpx(12.)).font_weight(FontWeight::SEMIBOLD).child(trs(&string(f, "label"))))
            .child(small(light, "faint").child(trs(&string(f, "note")))))
        .child(div().id("setup-field-obprompt").w_full().min_h(crate::scale::tpx(PROMPT_LINES.0 * 20. + 20.)).px_3().py(px(10.)).flex().items_start()
            .map(|d| super::kit::well(light, d)).cursor_text()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| { window.focus(&h); cx.stop_propagation(); })
            .child(slot.input.clone())))
}

/// An example project: its name, and what it covers on each side of the work. A press puts its prompt in the box.
fn example_card(cx: &mut Context<Backplane>, light: bool, e: &Value, w: f32) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let on = e["on"] == true;
    let part = |p: &Value| {
        let (icon, word) = match p["kind"].as_str() { Some("simulation") => ("gauge", trs("Simulation")), Some("mechanics") => ("box", trs("Mechanical")), _ => ("circuit-board", trs("Electronics")) };
        div().w_full().flex().items_start().gap_2()
            .child(div().pt(px(2.)).flex_shrink_0().child(crate::art::icon(icon, 13., c("dim"))))
            .child(div().flex_1().min_w_0().flex().flex_col().child(small(light, "text").child(word)).child(small(light, "dim").child(trs(&string(p, "text"))))).into_any_element()
    };
    let id = SharedString::from(format!("setup-example-{}", string(e, "id")));
    let d = div().id(id.clone()).w(px(w)).p_3().flex().flex_col().gap_2().map(|d| card(light, d))
        .when(on, |d| d.bg(c("raise")).border_color(c("accent"))).hover(|s| s.border_color(c(if on { "accent" } else { "dim" })))
        .child(div().w_full().flex().items_center().justify_between().gap_2()
            .child(name_of(14., trs(&string(e, "title"))).min_w_0())
            .when(on, |d| d.child(crate::art::icon("check", 13., c("accent")))))
        .children(list(&e["parts"]).map(part));
    go(super::first::report_rect(d, id), cx, string(e, "action"), string(e, "value")).into_any_element()
}

/// The hub's row that opens the organization sign-in, among the step's other rows. It stands at the top of the first step: someone invited to a
/// team has nothing to install before they have seen it.
fn org_row(tour: &Value) -> Option<&Value> { if tour["id"] == "setup" { list(&tour["extras"]).find(|r| is_org(r)) } else { None } }
fn is_org(row: &Value) -> bool { list(&row["buttons"]).any(|b| b["action"] == "ob-cloud-mode" && b["value"] == "enterprise") }
/// One quiet line and not a box: whoever works alone answers no and reads on. Signed in, it says as whom.
fn org_line(cx: &mut Context<Backplane>, light: bool, row: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let link = |(i, b): (usize, &Value)| go(div().id(SharedString::from(format!("setup-org-b{i}"))), cx, string(b, "action"), string(b, "value"))
        .flex_shrink_0().py_1().text_size(crate::scale::tpx(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c("accent")).hover(|s| s.underline()).child(trs(&string(b, "label")));
    let links: Vec<_> = list(&row["buttons"]).enumerate().map(link).collect();
    super::first::report_rect(div().id("setup-org"), "setup-org").w_full().flex().items_center().gap_2()
        .child(small(light, "dim").min_w_0().child(org_words(row))).children(links).into_any_element()
}
/// The hub's row signed in names the person and the organization, and its button is Show; before that it is the question.
fn org_words(row: &Value) -> String {
    if list(&row["buttons"]).any(|b| b["label"] == "Sign in") { return t("onboard.step.enterprise.ask") } // i18n-ok: the hub's own word, compared
    [string(row, "label"), string(row, "note")].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" \u{b7} ")
}

/// Step 2: what to build, examples of it, a name and a place.
pub fn project(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, tour: &Value, w: f32) -> Div {
    let c = |n: &str| theme::color(light, n);
    let (col, two, three) = columns(w);
    let p = &tour["project"];
    let mut form = div().w_full().flex().flex_col().gap_5();
    form = form.children(prompt_field(light, fields, &p["prompt"], cx));
    let examples: Vec<AnyElement> = list(&p["examples"]).map(|e| example_card(cx, light, e, cell(col, if three == 3 { 3 } else { 1 }))).collect();
    if !examples.is_empty() {
        form = form.child(div().w_full().flex().flex_col().gap(px(6.))
            .child(div().text_size(crate::scale::tpx(12.)).font_weight(FontWeight::SEMIBOLD).child(trs("Or start from an example")))
            .child(grid(examples)));
    }
    let boxes: Vec<AnyElement> = list(&p["fields"]).filter_map(|f| field(cx, light, fields, f)).map(|d| div().w(px(cell(col, two))).child(d).into_any_element()).collect();
    if !boxes.is_empty() { form = form.child(grid(boxes)); }
    let old = &p["existing"];
    if old.is_object() {
        form = form.child(card(light, div().w_full().p_3().flex().items_center().gap_3())
            .child(crate::art::icon("circle-check", 18., c("ok")))
            .child(div().flex_1().min_w_0().flex().flex_col()
                .child(name_of(14., string(old, "title")).truncate())
                .child(small(light, "faint").truncate().child(string(old, "root")))));
    }
    let error = string(p, "error");
    if !error.is_empty() { form = form.child(small(light, "bad").child(trs(&error))); }
    div().w(px(col)).flex().flex_col().gap_6().child(hero(light, tour)).child(form)
}

/// The hub's other rows for this step (usage, data folder, Git...), folded behind one line.
pub fn extras(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, tour: &Value, term: &super::term::Term, more: bool, w: f32) -> Option<Div> {
    let rows = settings::parse(&serde_json::json!({"rows": tour["extras"]}));
    // the organization's sign-in is at the top of the step (`org_line`), not here as well
    let shown_above = |i: usize| org_row(tour).is_some() && is_org(&tour["extras"][i]);
    if (0..rows.len()).all(shown_above) { return None }
    let c = |n: &str| theme::color(light, n);
    let col = (w - 48.).clamp(120., match tour["id"].as_str() { Some("bots") => 760., _ => COLUMN });
    let line = div().id("setup-more").flex().items_center().gap_2().py_1().text_size(crate::scale::tpx(12.)).text_color(c("dim")).hover(|s| s.text_color(c("text")))
        .child(crate::art::icon(if more { "chevron-down" } else { "chevron-right" }, 13., c("dim"))).child(trs("More options"));
    let mut d = div().w(px(col)).pt_6().flex().flex_col().child(div().flex().child(go(line, cx, "ob-more".into(), String::new())));
    if more {
        // what a cloud computer costs is said before the press that makes one: over "Make it" where there is one, else under the row that names it
        let make = rows.iter().any(|r| r.label == "Make it");
        for (i, r) in rows.iter().enumerate().filter(|(i, _)| !shown_above(*i)) {
            let cost = Some(&tour["extras"][i]["costCard"]).filter(|v| v.is_object());
            if let Some(cc) = cost.filter(|_| make && r.label == "Make it") { d = d.children(super::cloud_cost_card::card_el(cx, light, cc, i, false)); }
            d = d.child(settings::row_el(cx, light, fields, None, None, term, r, 1000 + i, col));
            if let Some(cc) = cost.filter(|_| !make && r.note.starts_with("Chosen")) { d = d.children(super::cloud_cost_card::card_el(cx, light, cc, i, false)); }
        }
    }
    Some(d)
}

fn bot_icon(id: &str) -> &'static str {
    match id { "orders" => "shopping-cart", "email" => "bell", "followup" => "repeat", _ => "git-branch" }
}

/// Step 3: what bots are for, and the first one: its name with its cat, in the colour picked.
pub fn bots(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, tour: &Value, w: f32) -> Div {
    let c = |n: &str| theme::color(light, n);
    let col = (w - 48.).clamp(120., 760.);
    let n = if col >= 560. { 2 } else { 1 };
    let cards = list(&tour["bots"]).map(|b| {
        card(light, div().w(px(cell(col, n))).p_4().flex().items_start().gap_3())
            .child(div().size(crate::scale::tpx(32.)).flex_shrink_0().flex().items_center().justify_center().rounded(theme::round(3.)).bg(c("raise")).child(crate::art::icon(bot_icon(&string(b, "id")), 17., c("accent"))))
            .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                .child(name_of(14., trs(&string(b, "title"))))
                .child(small(light, "dim").child(trs(&string(b, "body"))))).into_any_element()
    }).collect();
    // an older hub has the name and no cat
    let cat = tour["cat"].is_object().then(|| super::catpick::view(cx, light, fields, &tour["cat"], col - 26.));
    let name = if cat.is_none() && tour["name_field"].is_object() { field(cx, light, fields, &tour["name_field"]) } else { None };
    let cat = cat.map(|v| { let e = string(&tour["name_field"], "error");
        div().w_full().flex().flex_col().gap_2()
            .child(name_of(14., trs(&string(&tour["name_field"], "label"))))
            .child(card(light, div().w_full().px_3().py_2()).child(v)
                .when(!e.is_empty(), |d| d.child(small(light, "bad").pb_2().child(trs(&e))))) });
    let manage = if tour["manage"].is_object() { Some(button(cx, light, "setup-bots-manage".into(), &tour["manage"])) } else { None };
    div().w(px(col)).flex().flex_col().gap_6().child(hero(light, tour)).child(grid(cards)).children(cat)
        .when(name.is_some() || manage.is_some(), |d| d.child(div().w_full().flex().flex_wrap().items_end().gap_3()
            .children(name.map(|f| div().w(px(col.min(320.))).child(f))).children(manage.map(|b| div().pb(px(5.)).child(b)))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test] fn continue_waits_for_the_hubs_gate_and_says_why() {
        let shut = json!({"gate": {"ok": false, "text": "Set up an agent first."}});
        assert!(!gate_open(&shut)); assert_eq!(gate_text(&shut), "Set up an agent first.");
        let open = json!({"gate": {"ok": true, "text": "stale"}});
        assert!(gate_open(&open)); assert_eq!(gate_text(&open), "");
        assert!(gate_open(&json!({})), "a step without a gate goes on");
    }
    #[test] fn an_agent_on_this_computer_or_with_an_account_gets_a_card() {
        let t = json!({"agents": [{"id": "claude", "installed": true}, {"id": "grok", "installed": false, "accounts": []}, {"id": "codex", "installed": false, "accounts": [{"id": "a"}]}]});
        let (here, missing) = split_agents(&t);
        assert_eq!(here.iter().map(|a| string(a, "id")).collect::<Vec<_>>(), ["claude", "codex"]);
        assert_eq!(missing.iter().map(|a| string(a, "id")).collect::<Vec<_>>(), ["grok"]);
    }
    #[test] fn the_organization_sign_in_is_found_on_the_first_step_only() {
        let org = json!({"label": "Backplane Enterprise", "buttons": [{"label": "Sign in", "action": "ob-cloud-mode", "value": "enterprise"}]});
        let t = |id: &str| json!({"id": id, "extras": [{"label": "Data folder", "buttons": []}, org.clone()]});
        assert_eq!(org_row(&t("setup")), Some(&org)); assert_eq!(org_row(&t("project")), None, "elsewhere it stays where the hub put it");
        assert_eq!(org_row(&json!({"id": "setup", "extras": [{"label": "Data folder"}]})), None, "a hub without it");
        assert!(!is_org(&json!({"buttons": [{"action": "ob-cloud-mode", "value": "choose"}]})));
        let asks = org_words(&org);
        assert!(asks.contains("Backplane Enterprise") && asks.ends_with('?') && !asks.contains("onboard."), "{asks}");
        let inside = json!({"label": "Backplane Enterprise", "note": "ada@example.com \u{b7} Example", "buttons": [{"label": "Show", "action": "ob-cloud-mode", "value": "enterprise"}]});
        assert_eq!(org_words(&inside), "Backplane Enterprise \u{b7} ada@example.com \u{b7} Example", "signed in, it asks nothing");
    }
    #[test] fn a_found_tool_says_installed_once() {
        assert_eq!(tool_note(&json!({"state": "ready", "note": "Installed", "desc": "Boards"})), "Boards");
        assert_eq!(tool_note(&json!({"state": "missing", "note": "Not installed"})), "Not installed");
        assert_eq!(tool_note(&json!({"state": "ready", "note": "An update is out"})), "An update is out");
    }
    #[test] fn every_tool_has_its_own_logo_and_it_draws() {
        for id in ["kicad", "tscircuit", "kicad-blood", "solidcraft", "freecad"] {
            let i = crate::screens::images::svg_square(crate::art::tool_logo_svg(id).unwrap(), 56).unwrap_or_else(|| panic!("{id}"));
            let px = i.as_bytes(0).unwrap(); assert_eq!(px.len(), 56 * 56 * 4);
            assert!(px.chunks(4).filter(|p| p[3] == 255).count() > 56 * 56 / 3, "{id} fills its box");
        }
        assert!(crate::art::tool_logo_svg("other").is_none());
    }
    #[test] fn the_prompt_is_one_of_the_steps_boxes() {
        let t = json!({"project": {"prompt": {"name": "obprompt"}, "fields": [{"name": "obname"}]}});
        assert_eq!(own_fields(&t).map(|f| string(f, "name")).collect::<Vec<_>>(), [PROMPT, "obname"]);
        assert_eq!(own_fields(&json!({})).count(), 0);
        let b = json!({"name_field": {"name": "obubername"}, "cat": {"fields": [{"name": "obubername"}, {"name": "obubercustom"}]}});
        assert_eq!(own_fields(&b).map(|f| string(f, "name")).collect::<Vec<_>>(), ["obubername", "obubercustom"], "the cat's name box is the step's, once");
    }
    #[test] fn the_cards_fit_their_column() {
        assert_eq!(columns(1440.), (COLUMN, 2, 3)); assert_eq!(columns(700.), (652., 1, 2)); assert_eq!(columns(400.), (352., 1, 1));
        for (w, n) in [(960., 2), (960., 3), (652., 2)] { assert!(cell(w, n) * n as f32 + GAP * (n as f32 - 1.) <= w); }
    }
    use core::prelude::v1::test;
}
