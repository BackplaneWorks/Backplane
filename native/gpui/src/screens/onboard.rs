//! Setup, drawn from the hub's `tour` (present/onboard.rs): the step list on the left, the step on the right. Five steps and Done; a step's
//! `group`, when the hub sends one, heads the rail. Every word and every decision is the hub's; rows
//! are the Settings rows, drawn by the same code. The accounts panel is the Accounts page's own, for the provider the step names.
use super::settings::{self, Field, FieldSlot};
use crate::{hub::Command, i18n::trs, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Default)]
pub struct Setup {
    /// The picture has shown setup since it last went away: its checks were asked for and the keys were moved here.
    pub up: bool,
    /// The step last drawn, so a new one scrolls to its top and takes the keys.
    pub step: String,
    /// The accounts panel last opened (the Agents step's Connect), so a new one opens the Accounts page's own for that provider.
    pub panel: String,
    /// Continue was pressed on the account step: the sign-in page the hub then names (`open_url`) is opened once, so signing in is one press.
    pub want_open: bool,
    /// The connected accounts last seen, so a new sign-in runs the checks again.
    pub connected: usize,
    pub want_focus: bool,
    pub scroll: ScrollHandle,
}

/// The fields of the step on screen, kept with the other forms' (settings::sync).
pub fn form_fields(data: &Value) -> Vec<Field> { settings::parse(&serde_json::json!({"rows": data["tour"]["rows"]})).into_iter().flat_map(|r| r.fields).collect() }

/// Enter in a field presses its row's first button, as a click would.
pub fn submit(this: &mut Backplane, name: &str, cx: &mut Context<Backplane>) -> bool {
    let rows = settings::parse(&serde_json::json!({"rows": this.data["tour"]["rows"]}));
    let Some(b) = rows.iter().find(|r| r.fields.iter().any(|f| f.name == name)).and_then(|r| r.buttons.first().cloned()) else { return false };
    settings::flush_fields(this);
    // step 4's masked box (a Boat API key, a Tailscale key): its Save goes straight to the vault, as Settings' does, never as a view action
    if settings::is_vault_save(&b) { settings::save_vault(this, &b, cx); } else { let _ = this.tx.try_send(settings::press(&b)); }
    cx.notify(); true
}

/// Keeps the client's own part of setup in step with the picture.
pub fn sync(this: &mut Backplane, cx: &mut Context<Backplane>) {
    // setup went away: the keys go to the message box (it is drawn as the place to type; left where they were, the first words typed ran the rail's letters)
    if !this.data["tour"].is_object() { if this.screens.setup.up { this.want_focus = true; } this.screens.setup.up = false; this.screens.setup.step.clear(); this.screens.setup.panel.clear(); return }
    let t = &this.data["tour"];
    let id = string(t, "id"); let panel = string(t, "panel");
    if !this.screens.setup.up { this.screens.setup.up = true; let _ = this.tx.try_send(Command::Action("ob-check".into(), String::new())); }
    if this.screens.setup.want_open { if let Some(url) = open_once(&id, &string(t, "open_url")) { this.screens.setup.want_open = false; cx.open_url(&url); } else if id != "cloud" { this.screens.setup.want_open = false; } }
    if this.screens.setup.step != id { this.screens.setup.step = id; this.screens.setup.want_focus = true; this.screens.setup.scroll.set_offset(point(px(0.), px(0.))); }
    if this.screens.setup.panel != panel { this.screens.setup.panel = panel.clone(); if !panel.is_empty() { this.screens.acct.add_provider = panel; super::accounts::open_page(this, cx); } }
}

/// The sign-in page to open after Continue: the hub's, on the account step only, and only a web address.
pub fn open_once(step: &str, url: &str) -> Option<String> { (step == "cloud" && settings::openable(url)).then(|| url.to_string()) }

/// A sign-in finished while setup is up: the checks run again, so the step turns done.
pub fn accounts_changed(this: &mut Backplane) {
    let n = super::accounts::profiles(&this.screens.acct.snap).iter().filter(|p| p["state"] == "connected").count();
    if n != this.screens.setup.connected { this.screens.setup.connected = n; if this.data["tour"].is_object() { let _ = this.tx.try_send(Command::Action("ob-check".into(), String::new())); } }
}

/// The presses the client answers itself, before or beside the hub. True when nothing more is to be sent.
pub fn press(this: &mut Backplane, b: &settings::Btn, cx: &mut Context<Backplane>) -> bool {
    if this.data["tour"].is_object() { this.error.clear(); } // setup's refusal line is about the last press
    match (b.action.as_str(), b.value.as_str()) {
        ("copy", v) => { cx.write_to_clipboard(ClipboardItem::new_string(v.to_string())); true }
        ("ob-home", _) => { crate::launch::forget(); if let Ok(me) = std::env::current_exe() { let _ = std::process::Command::new(me).args(std::env::args().skip(1)).spawn(); } cx.quit(); true }
        // Connect: the hub signs in at once (or uses the login already there); the press still goes on, so the step shows the account's card
        ("ob-connect", v @ ("claude" | "codex")) => { super::accounts::connect(this, v); false }
        ("ob-open-accounts", _) => { this.open_accounts(cx); true }
        // Continue with ...: the hub starts the sign-in and names its page; it is opened when it comes (sync), and the press goes on
        ("ob-cloud-signin", _) => { this.screens.setup.want_open = true; false }
        ("ob-cloud-cancel", _) | ("ob-cloud-local", _) => { this.screens.setup.want_open = false; false }
        ("ob-try", "palette") => { let _ = this.tx.try_send(settings::press(b)); this.palette_open(cx); true }
        _ => false,
    }
}

/// A footer button; none when the hub sends no label for it (End setup is on the last step only).
fn foot(cx: &mut Context<Backplane>, light: bool, id: &'static str, label: String, action: &'static str, primary: bool) -> Option<AnyElement> {
    if label.trim().is_empty() { return None }
    let c = |n: &str| theme::color(light, n);
    let d = div().id(id).h(crate::scale::tpx(32.)).px_4().flex().items_center().text_size(crate::scale::tpx(13.)).cursor_pointer().whitespace_nowrap();
    let d = if primary { d.bg(c("accent")).text_color(c("on-accent")).font_weight(FontWeight::SEMIBOLD).hover(|s| s.opacity(0.9)) }
        else { d.bg(c("raise")).border_1().border_color(c("line")).hover(|s| s.bg(c("line"))) };
    d.child(label).on_click(cx.listener(move |this, _, _, cx| { settings::flush_fields(this); this.error.clear(); let _ = this.tx.try_send(Command::Action(action.into(), String::new())); cx.notify(); })).into_any_element().into()
}

/// The mark beside a step in the left rail: a filled check for done, a dash for skipped, and an outline box for todo.
fn rail_mark(state: &str, here: bool, light: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    match state {
        "done" => div().size(px(12.)).bg(c("ok")).flex().items_center().justify_center().child(crate::art::icon("check", 9., c("on-accent"))).into_any_element(),
        "skipped" => div().w(px(10.)).h(px(2.)).bg(c("dim")).into_any_element(),
        _ => div().size(px(10.)).border_1().border_color(c(if here { "accent" } else { "dim" })).into_any_element(),
    }
}

/// The setup screen in a window `w` px wide: the step list's width, and the width its rows are laid out in (settings::row_fit decides each row).
pub fn fit(w: f32) -> (f32, f32) { let rail = if w < 900. { 170. } else { 230. }; (rail, (w - rail - 50.).min(760.).max(120.)) /* the rail's border, the step's 24 px margins */ }
pub fn view(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, tour: &Value, acct: &super::accounts::Accounts, focus: &FocusHandle, scroll: &ScrollHandle, w: f32, refused: &str) -> Option<AnyElement> {
    if !tour.is_object() { return None }
    let c = |n: &str| theme::color(light, n);
    // the list of steps, under their groups
    let (rail_w, avail) = fit(w);
    let mut rail = div().id("setup-rail").flex().flex_col().w(px(rail_w)).flex_shrink_0().min_h_0().overflow_x_hidden().bg(c("panel")).px_3().py_6().gap(px(2.)).overflow_y_scroll().border_r_1().border_color(c("rule"));
    let (mut group, on) = (String::new(), string(tour, "id"));
    for (i, s) in tour["steps"].as_array().into_iter().flatten().enumerate() {
        let g = string(s, "group");
        if g != group { rail = rail.child(div().pt_3().pb_1().px_2().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs(&g))); group = g; }
        let (id, state) = (string(s, "id"), string(s, "state"));
        let here = id == on;
        let row = div().id(SharedString::from(format!("setup-step-{i}"))).flex().items_start().gap_2().px_2().py(px(6.)).border_l_2().border_color(c(if here { "accent" } else { "panel" })).text_size(crate::scale::tpx(12.)).cursor_pointer();
        let row = if here { row.bg(c("raise")).text_color(c("text")).font_weight(FontWeight::SEMIBOLD) } else { row.text_color(c("dim")).hover(|x| x.bg(c("raise")).text_color(c("text"))) };
        // the title wraps in the rail's width (a narrow window clipped "Where your uberbot lives"); the mark stays on its first line
        rail = rail.child(row.child(div().w(px(14.)).h(px(16.)).flex_shrink_0().flex().items_center().justify_center().child(rail_mark(&state, here, light))).child(div().flex_1().min_w_0().child(trs(&string(s, "title")))).on_click(cx.listener(move |this, _, _, cx| { settings::flush_fields(this); this.error.clear(); let _ = this.tx.try_send(Command::Action("ob-go".into(), id.clone())); cx.notify(); })));
    }
    // the step
    let rows = settings::parse(&serde_json::json!({"rows": tour["rows"]}));
    let mut body = div().flex().flex_col().flex_shrink_0().w(px(avail)).max_w_full();
    let mut head = div().flex().flex_col().gap_2().w(px(avail)).max_w_full().pb_4().mb_1().border_b_1().border_color(c("line"));
    let counter = string(tour, "counter");
    if !counter.is_empty() { head = head.child(div().text_size(crate::scale::tpx(12.)).text_color(c("faint")).child(trs(&counter))); } // none on Done; "1 of 6" (the steps listed on the left say what is done: "1 of 6 · 2 of 6 done" read as a mistake)
    head = head.child(div().text_size(crate::scale::tpx(22.)).font_weight(FontWeight::BOLD).child(trs(&string(tour, "title"))));
    let body_text = string(tour, "body");
    if !body_text.is_empty() {
        head = head.child(settings::words(cx, light, div().flex_shrink_0().w(px(avail)).max_w_full().text_size(crate::scale::tpx(14.)).text_color(c("dim")).line_height(crate::scale::tpx(21.)), trs(&body_text))); // measured at the width the rows use, so body lines and rows share one right edge
    }
    body = body.child(head);
    let raw_rows = tour["rows"].as_array();
    let has_make_row = rows.iter().any(|r| r.label == "Make it");
    for (i, r) in rows.iter().enumerate() {
        let cost_card = raw_rows.and_then(|arr| arr.get(i)).and_then(|raw| raw.get("costCard")).filter(|v| v.is_object());
        if let Some(cc) = cost_card {
            if has_make_row && r.label == "Make it" {
                if let Some(card) = super::cloud_cost_card::card_el(cx, light, cc, i, false) {
                    body = body.child(card);
                }
            }
        }
        body = body.child(settings::row_el(cx, light, fields, None, r, 1000 + i, avail));
        if let Some(cc) = cost_card {
            if !has_make_row && r.note.starts_with("Chosen") {
                if let Some(card) = super::cloud_cost_card::card_el(cx, light, cc, i, false) {
                    body = body.child(card);
                }
            }
        }
    }
    let panel = string(tour, "panel");
    if !panel.is_empty() { body = body.child(div().pt_3().flex().flex_col().gap_2().children(super::accounts::panel(cx, light, acct, &panel))); }
    for (i, ch) in tour["choices"].as_array().into_iter().flatten().enumerate() {
        let (a, v) = (string(ch, "action"), string(ch, "value"));
        body = body.child(div().pt_4().flex().child(div().id(SharedString::from(format!("setup-choice-{i}"))).h(crate::scale::tpx(32.)).px_4().flex().items_center().text_size(crate::scale::tpx(13.)).cursor_pointer().bg(c("raise")).border_1().border_color(c("line")).hover(|x| x.bg(c("line"))).child(trs(&string(ch, "label")))
            .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action(a.clone(), v.clone())); cx.notify(); }))));
    }
    let mut left = div().flex().gap_2();
    if tour["first"] != true { left = left.children(foot(cx, light, "setup-back", trs(&string(tour, "back")), "ob-back", false)); }
    let footer = div().flex().justify_between().items_center().gap_3().px_6().py_3().bg(c("panel")).border_t_1().border_color(c("rule")).child(left)
        // what the hub refused (a folder it cannot make, a path it cannot open): setup covers the window's own error line, so it is said here
        .child(div().id("setup-refused").flex_1().min_w_0().child(settings::words(cx, light, div().text_size(crate::scale::tpx(12.)).text_color(c("bad")), trs(refused))))
        .child(div().flex().flex_shrink_0().gap_2().children(foot(cx, light, "setup-end", trs(&string(tour, "end")), "ob-end", false)).children(foot(cx, light, "setup-later", trs(&string(tour, "skip")), "ob-skip", false)).children(foot(cx, light, "setup-next", trs(&string(tour, "next")), "ob-next", tour["quiet_next"] != true)));
    let main = div().flex().flex_col().flex_1().min_w_0().child(div().id("setup-main").flex_1().min_h_0().overflow_y_scroll().track_scroll(scroll).px_6().py_6().child(body)).child(footer);
    Some(div().id("setup").absolute().top_0().left_0().size_full().flex().bg(c("bg")).text_color(c("text")).occlude().key_context("Setup").track_focus(focus)
        .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| { if e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() { settings::flush_fields(this); this.error.clear(); let _ = this.tx.try_send(Command::Action("ob-next".into(), String::new())); cx.notify(); } }))
        .child(rail).child(main).into_any_element())
}

/// The sidebar's Finish setup row, while setup waits.
pub fn resume_row(cx: &mut Context<Backplane>, light: bool, data: &Value) -> Option<AnyElement> {
    let r = &data["setup"]; if !r.is_object() { return None }
    let c = |n: &str| theme::color(light, n);
    let (a, v) = (string(r, "action"), string(r, "value"));
    Some(div().id("setup-resume").mx_2().my_1().px_3().py_2().bg(c("raise")).border_l_2().border_color(c("accent")).text_size(crate::scale::tpx(12.)).cursor_pointer().hover(|x| x.bg(c("line"))).child(trs(&string(r, "label"))).on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action(a.clone(), v.clone())); cx.notify(); })).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn the_sign_in_page_opens_only_on_the_account_step_and_only_a_web_address() {
        assert_eq!(open_once("cloud", "https://cloud.example.com/start?x=1").as_deref(), Some("https://cloud.example.com/start?x=1"));
        assert_eq!(open_once("cloud", ""), None); assert_eq!(open_once("agents", "https://cloud.example.com/start"), None);
        assert_eq!(open_once("cloud", "file:///etc/passwd"), None); assert_eq!(open_once("cloud", "backplane://settings"), None);
    }
    #[test] fn setup_fits_a_small_window() {
        assert_eq!(fit(1400.), (230., 760.)); assert_eq!(fit(1024.), (230., 744.)); assert_eq!(fit(860.), (170., 640.)); assert_eq!(fit(800.), (170., 580.));
        let chips = [settings::chip_w("Noto Sans Mono"); 5];
        let f = settings::row_fit(fit(800.).1, &chips, 0., 0.); assert!(!f.stack && f.lines.len() > 1, "beside the words, the chips over several lines: {f:?}");
        assert!(settings::row_fit(fit(420.).1, &chips, 0., 0.).stack, "a thin one stacks the controls under the words");
    }
    use core::prelude::v1::test;
    #[test] fn only_the_steps_own_fields_are_kept() {
        let d = serde_json::json!({"tour": {"rows": [{"label": "x", "fields": [{"name": "obproject", "hint": "Folder", "secret": false, "value": "/a"}]}, {"label": "y"}]}});
        let f = form_fields(&d); assert_eq!(f.len(), 1); assert_eq!(f[0].name, "obproject"); assert_eq!(f[0].value, "/a");
        assert!(form_fields(&serde_json::json!({})).is_empty());
    }
}
