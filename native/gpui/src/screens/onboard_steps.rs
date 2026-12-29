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

/// The boxes the step on screen draws itself: the project's, and the assistant's name.
pub fn own_fields(tour: &Value) -> impl Iterator<Item = &Value> {
    list(&tour["project"]["fields"]).chain(Some(&tour["name_field"]).filter(|f| f.is_object())).filter(|f| f["name"].is_string())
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
    let d = if b["on"] == true { d.bg(c("accent")).text_color(c("on-accent")).font_weight(FontWeight::SEMIBOLD).hover(|s| s.opacity(0.9)) }
        else { d.bg(c("raise")).border_1().border_color(c("line")).text_color(c("text")).hover(|s| s.bg(c("line"))) };
    let art = if action == "open-url" { Some("external-link") } else if action.contains("install") { Some("download") } else { None };
    let d = d.children(art.map(|n| crate::art::icon(n, 13., c(if b["on"] == true { "on-accent" } else { "dim" }))));
    go(d.child(trs(&label)), cx, action, value).into_any_element()
}
fn buttons(cx: &mut Context<Backplane>, light: bool, id: &str, v: &Value) -> Vec<AnyElement> {
    list(v).enumerate().map(|(i, b)| button(cx, light, format!("{id}-b{i}"), b)).collect()
}

fn heading(light: bool, title: String, note: String) -> Div {
    div().flex().items_baseline().gap_3().pb_2()
        .child(div().flex_shrink_0().text_size(crate::scale::tpx(14.)).font_weight(FontWeight::SEMIBOLD).child(title))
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
        let num = div().size(crate::scale::tpx(20.)).flex_shrink_0().flex().items_center().justify_center().text_size(crate::scale::tpx(11.)).font_weight(FontWeight::SEMIBOLD);
        let num = if here { num.bg(c("accent")).text_color(c("on-accent")).child(format!("{}", i + 1)) }
            else if past { num.border_1().border_color(c("accent")).child(crate::art::icon("check", 12., c("accent"))) }
            else { num.border_1().border_color(c("line")).text_color(c("faint")).child(format!("{}", i + 1)) };
        let d = div().id(SharedString::from(format!("setup-step-{i}"))).flex().items_center().gap_2().child(num)
            .when(words || here, |d| d.child(div().whitespace_nowrap().text_size(crate::scale::tpx(12.)).text_color(c(if here { "text" } else { "dim" }))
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
        .child(div().text_size(crate::scale::tpx(26.)).line_height(crate::scale::tpx(33.)).font_weight(FontWeight::BOLD).child(trs(&string(tour, "title"))))
        .when(!body.is_empty(), |d| d.child(div().text_size(crate::scale::tpx(14.)).line_height(crate::scale::tpx(21.)).text_color(theme::color(light, "dim")).child(trs(&body))))
}

fn tool_icon(id: &str) -> &'static str {
    match id { "kicad" => "circuit-board", "tscircuit" => "code", "kicad-blood" | "blood" => "zap", "solidcraft" => "box", "freecad" => "layers", _ => "wrench" }
}

fn tool_row(cx: &mut Context<Backplane>, light: bool, t: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let (id, state) = (string(t, "id"), string(t, "state"));
    let ready = state == "ready";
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
    div().id(SharedString::from(format!("setup-tool-{id}"))).w_full().min_h(crate::scale::tpx(52.)).px_3().py_2().flex().items_center().gap_3()
        .child(div().size(crate::scale::tpx(28.)).flex_shrink_0().flex().items_center().justify_center().bg(c("raise")).child(crate::art::icon(tool_icon(&id), 16., c(if ready { "text" } else { "dim" }))))
        .child(words)
        .children(mark.map(|(i, tone, word)| div().flex_shrink_0().flex().items_center().gap_1().child(crate::art::icon(i, 13., c(tone))).child(small(light, tone).whitespace_nowrap().child(word))))
        .children(buttons(cx, light, &format!("setup-tool-{id}"), &quiet(&t["buttons"])))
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
            go(s.hover(|s| s.bg(c("raise"))).tooltip(crate::keys::tip("Make this default", "", light)), cx, string(&a["star"], "action"), string(&a["star"], "value")).into_any_element()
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
    let mut card = div().id(SharedString::from(format!("setup-agent-{id}"))).w(px(w)).min_w_0().p_3().flex().flex_col().gap_2()
        .bg(c("panel")).border_1().border_color(c("line"))
        .child(div().w_full().flex().items_center().gap_2()
            .child(super::picker::logo(&string(a, "logo")))
            .child(div().flex_1().min_w_0().truncate().text_size(crate::scale::tpx(14.)).font_weight(FontWeight::SEMIBOLD).child(string(a, "name")))
            .children(buttons(cx, light, &format!("setup-agent-{id}"), &a["buttons"])))
        .child(div().flex().flex_wrap().gap_x_4().gap_y_1()
            .child(flag(light, a["installed"] == true, trs("Installed"))).child(flag(light, a["working"] == true, t("onboard.step.fact.working"))).child(flag(light, set_up, t("onboard.step.fact.setup"))));
    if !status.is_empty() { card = card.child(small(light, "dim").child(trs(&status))); }
    if !accounts.is_empty() { card = card.child(div().w_full().pt_1().border_t_1().border_color(c("line")).flex().flex_col().children(accounts)); }
    if !models.is_empty() {
        // all of them: a long list (an agent that lists every model of its services) scrolls in its own box
        card = card.child(div().id(SharedString::from(format!("setup-models-{id}"))).w_full().max_h(crate::scale::tpx(74.)).overflow_y_scroll().pt_2().border_t_1().border_color(c("line"))
            .flex().flex_wrap().gap_1()
            .children(models.into_iter().map(|m| small(light, "dim").max_w_full().truncate().px(px(6.)).bg(c("raise")).child(m))));
    }
    card.into_any_element()
}

fn agent_tile(cx: &mut Context<Backplane>, light: bool, a: &Value, w: f32) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let id = string(a, "id");
    div().id(SharedString::from(format!("setup-agent-{id}"))).w(px(w)).min_w_0().min_h(crate::scale::tpx(48.)).px_3().py_2().flex().items_center().gap_2()
        .border_1().border_color(c("line"))
        .child(super::picker::logo(&string(a, "logo")))
        .child(div().flex_1().min_w_0().flex().flex_col()
            .child(div().truncate().text_size(crate::scale::tpx(13.)).child(string(a, "name")))
            .child(small(light, "faint").truncate().child({ let s = string(a, "status"); if s.is_empty() { trs("Not installed") } else { trs(&s) } })))
        .children(buttons(cx, light, &format!("setup-agent-{id}"), &quiet(&a["buttons"])))
        .into_any_element()
}

fn grid(items: Vec<AnyElement>) -> Div { div().w_full().flex().flex_wrap().gap(px(GAP)).children(items) }
fn cell(col: f32, n: usize) -> f32 { ((col - GAP * (n as f32 - 1.)) / n as f32).floor() }

/// Step 1: what is on this computer, and which agent does the work.
pub fn setup(cx: &mut Context<Backplane>, light: bool, tour: &Value, acct: &super::accounts::Accounts, w: f32) -> Div {
    let c = |n: &str| theme::color(light, n);
    let (col, cards, tiles) = columns(w);
    let refresh = string(tour, "refresh_action");
    let tool_n = if cards == 2 { 2 } else { 1 };
    let mut tools = Vec::new();
    for g in list(&tour["tools"]) {
        let mut rows = div().w_full().flex_1().bg(c("panel")).border_1().border_color(c("line")).flex().flex_col();
        for (i, t) in list(&g["items"]).enumerate() {
            let r = tool_row(cx, light, t);
            rows = rows.child(div().w_full().when(i > 0, |d| d.border_t_1().border_color(c("line"))).child(r));
        }
        tools.push(div().w(px(cell(col, tool_n))).flex().flex_col().child(heading(light, trs(&string(g, "title")), String::new())).child(rows).into_any_element());
    }
    let (here, missing) = split_agents(tour);
    let here: Vec<AnyElement> = here.into_iter().map(|a| agent_card(cx, light, a, cell(col, cards))).collect();
    let missing: Vec<AnyElement> = missing.into_iter().map(|a| agent_tile(cx, light, a, cell(col, tiles))).collect();
    let head = heading(light, trs("Agents and accounts"), trs("The starred one is used for new threads."));
    let mut agents = div().w_full().flex().flex_col().gap(px(GAP)).child(head);
    if !here.is_empty() { agents = agents.child(grid(here)); }
    if !missing.is_empty() { agents = agents.child(grid(missing)); }
    let add = &tour["add_account"];
    let panel = string(tour, "panel");
    if add.is_object() {
        agents = agents.child(div().id("setup-add-account").w_full().p_3().flex().flex_col().gap_3().border_1().border_color(c("line")).bg(c("panel"))
            .child(div().flex().flex_wrap().items_center().gap_2()
                .child(crate::art::icon("plus", 14., c("dim")))
                .child(div().pr_2().text_size(crate::scale::tpx(13.)).font_weight(FontWeight::SEMIBOLD).child(trs(&string(add, "label"))))
                .when(list(&add["buttons"]).next().is_none(), |d| d.child(small(light, "dim").child(trs("Install Claude Code or Codex first."))))
                .children(buttons(cx, light, "setup-add", &add["buttons"])))
            .when(!panel.is_empty(), |d| d.children(super::accounts::panel(cx, light, acct, &panel))));
    }
    div().w(px(col)).flex().flex_col().gap_6()
        .child(div().w_full().flex().items_start().gap_4().child(hero(light, tour).flex_1().min_w_0())
            .when(!refresh.is_empty(), |d| d.child(button(cx, light, "setup-header-refresh".into(), &serde_json::json!({"label": trs("Refresh"), "action": refresh, "value": ""})))))
        .child(grid(tools)).child(agents)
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
            .bg(c("panel")).border_1().border_color(c(if error.is_empty() { "line" } else { "bad" })).cursor_text()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| { window.focus(&h); cx.stop_propagation(); })
            .child(slot.input.clone()))
        .when(!note.is_empty(), |d| d.child(small(light, "faint").child(trs(&note))))
        .when(!error.is_empty(), |d| d.child(small(light, "bad").child(trs(&error)))))
}

/// Step 2: a name, a place, a starting point.
pub fn project(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, tour: &Value, w: f32) -> Div {
    let c = |n: &str| theme::color(light, n);
    let col = (w - 48.).clamp(120., 600.);
    let p = &tour["project"];
    let mut form = div().w_full().flex().flex_col().gap_4();
    for f in list(&p["fields"]) {
        form = form.children(field(cx, light, fields, f));
    }
    let old = &p["existing"];
    if old.is_object() {
        form = form.child(div().w_full().p_3().flex().items_center().gap_3().bg(c("panel")).border_1().border_color(c("line"))
            .child(crate::art::icon("circle-check", 18., c("ok")))
            .child(div().flex_1().min_w_0().flex().flex_col()
                .child(div().truncate().text_size(crate::scale::tpx(14.)).font_weight(FontWeight::SEMIBOLD).child(string(old, "title")))
                .child(small(light, "faint").truncate().child(string(old, "root")))));
    }
    let n = if col >= 500. { 2 } else { 1 };
    let templates: Vec<AnyElement> = list(&p["templates"]).map(|t| {
        let on = t["on"] == true;
        let d = div().id(SharedString::from(format!("setup-template-{}", string(t, "id")))).w(px(cell(col, n))).p_3().flex().flex_col().gap_1()
            .bg(c(if on { "raise" } else { "panel" })).border_1().border_color(c(if on { "accent" } else { "line" })).hover(|s| s.border_color(c(if on { "accent" } else { "dim" })))
            .child(div().flex().items_center().justify_between().gap_2()
                .child(div().min_w_0().text_size(crate::scale::tpx(13.)).font_weight(FontWeight::SEMIBOLD).child(trs(&string(t, "label"))))
                .when(on, |d| d.child(crate::art::icon("check", 13., c("accent")))))
            .child(small(light, "dim").child(trs(&string(t, "desc"))));
        go(d, cx, string(t, "action"), string(t, "value")).into_any_element()
    }).collect();
    if !templates.is_empty() {
        form = form.child(div().w_full().flex().flex_col().gap(px(6.))
            .child(div().text_size(crate::scale::tpx(12.)).font_weight(FontWeight::SEMIBOLD).child(trs("Start from")))
            .child(grid(templates)));
    }
    let error = string(p, "error");
    if !error.is_empty() { form = form.child(small(light, "bad").child(trs(&error))); }
    div().w(px(col)).flex().flex_col().gap_6().pt_6().child(hero(light, tour)).child(form)
}

/// The hub's other rows for this step (usage, data folder, Git...), folded behind one line.
pub fn extras(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, tour: &Value, term: &super::term::Term, more: bool, w: f32) -> Option<Div> {
    let rows = settings::parse(&serde_json::json!({"rows": tour["extras"]}));
    if rows.is_empty() { return None }
    let c = |n: &str| theme::color(light, n);
    let col = (w - 48.).clamp(120., match tour["id"].as_str() { Some("project") => 600., Some("bots") => 760., _ => COLUMN });
    let line = div().id("setup-more").flex().items_center().gap_2().py_1().text_size(crate::scale::tpx(12.)).text_color(c("dim")).hover(|s| s.text_color(c("text")))
        .child(crate::art::icon(if more { "chevron-down" } else { "chevron-right" }, 13., c("dim"))).child(trs("More options"));
    let mut d = div().w(px(col)).pt_6().flex().flex_col().child(div().flex().child(go(line, cx, "ob-more".into(), String::new())));
    if more {
        // what a cloud computer costs is said before the press that makes one: over "Make it" where there is one, else under the row that names it
        let make = rows.iter().any(|r| r.label == "Make it");
        for (i, r) in rows.iter().enumerate() {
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

/// Step 3: what bots are for.
pub fn bots(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, tour: &Value, w: f32) -> Div {
    let c = |n: &str| theme::color(light, n);
    let col = (w - 48.).clamp(120., 760.);
    let n = if col >= 560. { 2 } else { 1 };
    let cards = list(&tour["bots"]).map(|b| {
        div().w(px(cell(col, n))).p_4().flex().items_start().gap_3().bg(c("panel")).border_1().border_color(c("line"))
            .child(div().size(crate::scale::tpx(32.)).flex_shrink_0().flex().items_center().justify_center().bg(c("raise")).child(crate::art::icon(bot_icon(&string(b, "id")), 17., c("accent"))))
            .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                .child(div().text_size(crate::scale::tpx(14.)).font_weight(FontWeight::SEMIBOLD).child(trs(&string(b, "title"))))
                .child(small(light, "dim").child(trs(&string(b, "body"))))).into_any_element()
    }).collect();
    let name = if tour["name_field"].is_object() { field(cx, light, fields, &tour["name_field"]) } else { None };
    let manage = if tour["manage"].is_object() { Some(button(cx, light, "setup-bots-manage".into(), &tour["manage"])) } else { None };
    div().w(px(col)).flex().flex_col().gap_6().pt_6().child(hero(light, tour)).child(grid(cards))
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
    #[test] fn a_found_tool_says_installed_once() {
        assert_eq!(tool_note(&json!({"state": "ready", "note": "Installed", "desc": "Boards"})), "Boards");
        assert_eq!(tool_note(&json!({"state": "missing", "note": "Not installed"})), "Not installed");
        assert_eq!(tool_note(&json!({"state": "ready", "note": "An update is out"})), "An update is out");
    }
    #[test] fn the_cards_fit_their_column() {
        assert_eq!(columns(1440.), (COLUMN, 2, 3)); assert_eq!(columns(700.), (652., 1, 2)); assert_eq!(columns(400.), (352., 1, 1));
        for (w, n) in [(960., 2), (960., 3), (652., 2)] { assert!(cell(w, n) * n as f32 + GAP * (n as f32 - 1.) <= w); }
    }
    use core::prelude::v1::test;
}
