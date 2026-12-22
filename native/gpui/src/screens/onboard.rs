//! Setup, drawn from the hub's `tour` (present/onboard.rs): step rail on the left (hidden on narrow windows),
//! centered focal canvas on Welcome / Choice / Enterprise Sign-In / Ready, and clean centered rows on task steps.
//! Every word and every decision is the hub's.
use super::settings::{self, Field, FieldSlot};
use crate::{hub::Command, i18n::{t, trs}, string, theme, Backplane};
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
pub fn form_fields(data: &Value) -> Vec<Field> {
    let mut out: Vec<Field> = settings::parse(&serde_json::json!({"rows": data["tour"]["rows"]}))
        .into_iter()
        .flat_map(|r| r.fields)
        .collect();
    let ef = &data["tour"]["enterprise_form"];
    if ef.is_object() && ef["mode"] == "idle" {
        out.push(Field { name: "obcloudorg".into(), hint: t("enterprise.org.optional"), secret: false, value: string(ef, "org"), vault: false });
        if ef["show_server"] == true {
            out.push(Field { name: "obcloudurl".into(), hint: t("onboard.enterprise.server.label"), secret: false, value: string(ef, "server_url"), vault: false });
        }
        if ef["show_token"] == true {
            out.push(Field { name: "obcloudtoken".into(), hint: t("enterprise.token.placeholder"), secret: true, value: string(ef, "token"), vault: false });
        }
    }
    out
}

/// Enter in a field presses its row's first button, or launches on Step 3 (`obproject` / `obfirst`).
pub fn submit(this: &mut Backplane, name: &str, cx: &mut Context<Backplane>) -> bool {
    if name == "obcloudtoken" {
        settings::flush_fields(this);
        let _ = this.tx.try_send(Command::Action("ob-cloud-token".into(), String::new()));
        cx.notify();
        return true;
    }
    if matches!(name, "obproject" | "obfirst") && this.data["tour"]["id"] == "start" {
        settings::flush_fields(this);
        this.error.clear();
        this.arm_new();
        let _ = this.tx.try_send(Command::Action("ob-finish".into(), String::new()));
        cx.notify();
        return true;
    }
    if name == "obubername" {
        settings::flush_fields(this);
        this.error.clear();
        // in the cat's control Enter is its Say hello or Save; in the step's own name box it launches, as the folder and the first task do
        if name_enter(&this.data["tour"]) == "ob-finish" { this.arm_new(); let _ = this.tx.try_send(Command::Action("ob-finish".into(), String::new())); }
        else { let _ = this.tx.try_send(Command::Action("ob-uber".into(), "go".into())); }
        cx.notify();
        return true;
    }
    let rows = settings::parse(&serde_json::json!({"rows": this.data["tour"]["rows"]}));
    let Some(b) = rows.iter().find(|r| r.fields.iter().any(|f| f.name == name)).and_then(|r| r.buttons.first().cloned()) else { return false };
    settings::flush_fields(this);
    if settings::is_vault_save(&b) { settings::save_vault(this, &b, cx); } else { let _ = this.tx.try_send(settings::press(&b)); }
    cx.notify(); true
}

/// What Enter in the assistant's name box does: `ob-uber` (the cat control's own Say hello or Save) when the box is in that control, else
/// `ob-finish` on the last step, where the box stands beside the folder and the first task.
pub fn name_enter(tour: &Value) -> &'static str {
    let in_cat = tour["rows"].as_array().into_iter().flatten().any(|r| r["kind"] == "cat");
    if !in_cat && tour["id"] == "start" { "ob-finish" } else { "ob-uber" }
}

/// The window came to the front while setup's Agents and tools step is up: the checks run again, so an agent installed or signed in
/// somewhere else (a terminal, a browser) is picked up with nothing pressed. True when the checks were asked for.
pub fn window_active(this: &mut Backplane) -> bool {
    if !recheck_on_return(&this.data["tour"]) { return false }
    let _ = this.tx.try_send(Command::Action("ob-check".into(), String::new()));
    true
}
/// Whether coming back to the window asks for the checks again: only on the step that shows them.
pub fn recheck_on_return(tour: &Value) -> bool { tour.is_object() && tour["id"] == "setup" }

/// Keeps the client's own part of setup in step with the picture.
pub fn sync(this: &mut Backplane, cx: &mut Context<Backplane>) {
    if !this.data["tour"].is_object() {
        if this.screens.setup.up { this.want_focus = true; }
        this.screens.setup.up = false;
        this.screens.setup.step.clear();
        this.screens.setup.panel.clear();
        return;
    }
    let t = &this.data["tour"];
    let id = string(t, "id");
    let panel = string(t, "panel");
    if !this.screens.setup.up {
        this.screens.setup.up = true;
        let _ = this.tx.try_send(Command::Action("ob-check".into(), String::new()));
    }
    if this.screens.setup.want_open {
        if let Some(url) = open_once(&id, &string(t, "open_url")) {
            this.screens.setup.want_open = false;
            cx.open_url(&url);
        } else if id != "welcome" && id != "cloud" {
            this.screens.setup.want_open = false;
        }
    }
    if this.screens.setup.step != id {
        this.screens.setup.step = id;
        this.screens.setup.want_focus = true;
        this.screens.setup.scroll.set_offset(point(px(0.), px(0.)));
    }
    if this.screens.setup.panel != panel {
        this.screens.setup.panel = panel.clone();
        if !panel.is_empty() {
            this.screens.acct.add_provider = panel;
            super::accounts::open_page(this, cx);
        }
    }
}

/// The sign-in page to open after Continue: the hub's, on the welcome/account step only, and strictly HTTPS or loopback HTTP with no userinfo.
pub fn open_once(step: &str, url: &str) -> Option<String> {
    (matches!(step, "welcome" | "cloud") && super::enterprise::is_safe_auth_url(url)).then(|| url.to_string())
}

/// Resolves the live 5-phase Cloud Hub onboarding stepper for `enterprise_form`, either from
/// `ef["cloud_progress"]` or synthesized from `ef["mode"]` (`waiting` → `signing_in`, `provisioning` → `creating`).
pub fn onboard_cloud_progress(ef: &Value) -> Option<super::enterprise::CloudProgressView> {
    let raw = if ef["cloudProgress"].is_object() { &ef["cloudProgress"] } else { &ef["cloud_progress"] };
    if let Some(cp) = super::enterprise::cloud_progress_view(raw) {
        return Some(cp);
    }
    let phase = match ef["mode"].as_str().unwrap_or("") {
        "waiting" => "signing_in",
        "creating" => "creating",
        "booting" | "provisioning" => "booting",
        "pairing" => "pairing",
        _ => return None,
    };
    super::enterprise::cloud_progress_view(&serde_json::json!({ "phase": phase }))
}

/// A sign-in finished while setup is up: the checks run again, so the step turns done.
pub fn accounts_changed(this: &mut Backplane) {
    let n = super::accounts::profiles(&this.screens.acct.snap).iter().filter(|p| p["state"] == "connected").count();
    if n != this.screens.setup.connected {
        this.screens.setup.connected = n;
        if this.data["tour"].is_object() { let _ = this.tx.try_send(Command::Action("ob-check".into(), String::new())); }
    }
}

/// The presses the client answers itself, before or beside the hub. True when nothing more is to be sent.
pub fn press(this: &mut Backplane, b: &settings::Btn, cx: &mut Context<Backplane>) -> bool {
    if this.data["tour"].is_object() { this.error.clear(); }
    match (b.action.as_str(), b.value.as_str()) {
        ("copy", v) => { cx.write_to_clipboard(ClipboardItem::new_string(v.to_string())); true }
        ("ob-home", _) => { crate::launch::forget(); if let Ok(me) = std::env::current_exe() { let _ = std::process::Command::new(me).args(std::env::args().skip(1)).spawn(); } cx.quit(); true }
        ("ob-connect", v @ ("claude" | "codex")) => { super::accounts::connect(this, v); false }
        ("ob-open-accounts", _) => { this.open_accounts(cx); true }
        ("ob-cloud-signin", _) => { this.screens.setup.want_open = true; false }
        ("ob-cloud-cancel", _) | ("ob-cloud-local", _) => { this.screens.setup.want_open = false; false }
        ("ob-try", "palette") => { let _ = this.tx.try_send(settings::press(b)); this.palette_open(cx); true }
        _ => false,
    }
}

fn action_btn(cx: &mut Context<Backplane>, light: bool, id: impl Into<SharedString>, label: String, action: String, value: String, primary: bool, full_width: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let d = div().id(id.into()).min_h(crate::scale::tpx(36.)).px_4().flex().items_center().justify_center()
        .text_size(crate::scale::tpx(13.)).cursor_pointer().text_center();
    let d = if full_width { d.w_full() } else { d.min_w_0() };
    let d = if primary {
        d.bg(c("accent")).text_color(c("on-accent")).font_weight(FontWeight::SEMIBOLD).hover(|s| s.opacity(0.9))
    } else {
        d.bg(c("raise")).border_1().border_color(c("line")).text_color(c("text")).font_weight(FontWeight::MEDIUM).hover(|s| s.bg(c("line")))
    };
    d.child(crate::ui::flex_label().child(label)).on_click(cx.listener(move |this, _, _, cx| {
        settings::flush_fields(this);
        this.error.clear();
        if action == "open-url" {
            if settings::openable(&value) { cx.open_url(&value); }
        } else if action == "ob-open-accounts" {
            this.open_accounts(cx);
        } else {
            if action == "ob-cloud-signin" { this.screens.setup.want_open = true; }
            if action == "ob-cloud-cancel" || action == "ob-cloud-local" { this.screens.setup.want_open = false; }
            let _ = this.tx.try_send(Command::Action(action.clone(), value.clone()));
        }
        cx.notify();
    })).into_any_element()
}

/// A footer button; none when the hub sends no label for it.
fn foot(cx: &mut Context<Backplane>, light: bool, id: &'static str, label: String, action: String, primary: bool) -> Option<AnyElement> {
    if label.trim().is_empty() { return None }
    let c = |n: &str| theme::color(light, n);
    let d = div().id(id).h(crate::scale::tpx(32.)).px_4().flex().items_center().text_size(crate::scale::tpx(13.)).cursor_pointer().whitespace_nowrap();
    let d = if primary { d.bg(c("accent")).text_color(c("on-accent")).font_weight(FontWeight::SEMIBOLD).hover(|s| s.opacity(0.9)) }
        else { d.bg(c("raise")).border_1().border_color(c("line")).hover(|s| s.bg(c("line"))) };
    d.child(label).on_click(cx.listener(move |this, _, _, cx| {
        settings::flush_fields(this);
        this.error.clear();
        if action == "ob-finish" || (action == "ob-next" && this.data["tour"]["id"] == "start") {
            this.arm_new();
        }
        let _ = this.tx.try_send(Command::Action(action.clone(), String::new()));
        cx.notify();
    })).into_any_element().into()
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

fn inline_field(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, name: &str) -> Option<AnyElement> {
    let slot = fields.get(name)?;
    let c = |n: &str| theme::color(light, n);
    let h = slot.input.focus_handle(cx);
    Some(div().id(SharedString::from(format!("setup-ef-{name}")))
        .w_full().h(crate::scale::tpx(34.)).px_3().flex().items_center()
        .bg(c("bg")).border_1().border_color(c("line")).cursor_text()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| { window.focus(&h); cx.stop_propagation(); })
        .child(slot.input.clone())
        .into_any_element())
}

fn cloud_stepper(light: bool, cp: &super::enterprise::CloudProgressView) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut box_el = div()
        .id("setup-cloud-stepper")
        .w_full()
        .p_3()
        .bg(c("panel"))
        .border_1()
        .border_color(c(if cp.is_failed { "bad" } else { "line" }))
        .flex()
        .flex_col()
        .gap_2();
    let mut header = div().flex().items_center().justify_between().gap_2()
        .child(div().text_size(crate::scale::tpx(11.)).font_weight(FontWeight::SEMIBOLD).text_color(c("dim")).child(t("cloud.onboard.setup.title")));
    if !cp.elapsed_label.is_empty() {
        header = header.child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(cp.elapsed_label.clone()));
    }
    box_el = box_el.child(header);
    for (i, step) in cp.steps.iter().enumerate() {
        let (mark_el, lbl_color, weight) = match step.state {
            "done" => (
                div().size(px(12.)).bg(c("ok")).flex().items_center().justify_center().child(crate::art::icon("check", 9., c("on-accent"))).into_any_element(),
                c("dim"),
                FontWeight::NORMAL,
            ),
            "active" => (
                div().size(px(10.)).bg(c("accent")).into_any_element(),
                c("text"),
                FontWeight::SEMIBOLD,
            ),
            "failed" => (
                div().size(px(12.)).bg(c("bad")).flex().items_center().justify_center().child(crate::art::icon("circle-alert", 9., c("on-accent"))).into_any_element(),
                c("bad"),
                FontWeight::SEMIBOLD,
            ),
            _ => (
                div().size(px(10.)).border_1().border_color(c("line")).into_any_element(),
                c("faint"),
                FontWeight::NORMAL,
            ),
        };
        box_el = box_el.child(
            div()
                .id(SharedString::from(format!("setup-cloud-step-{i}")))
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(14.)).h(px(14.)).flex_shrink_0().flex().items_center().justify_center().child(mark_el))
                .child(div().text_size(crate::scale::tpx(12.)).font_weight(weight).text_color(lbl_color).child(t(step.label_key))),
        );
    }
    box_el.into_any_element()
}

fn error_banner(light: bool, title: &str, detail: &str) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut text_col = div().flex_1().min_w_0().flex().flex_col().gap_1();
    if !title.is_empty() {
        text_col = text_col.child(div().text_size(crate::scale::tpx(13.)).font_weight(FontWeight::SEMIBOLD).text_color(c("bad")).child(trs(title)));
    }
    if !detail.is_empty() {
        text_col = text_col.child(div().text_size(crate::scale::tpx(13.)).text_color(c(if title.is_empty() { "bad" } else { "text" })).line_height(crate::scale::tpx(19.)).child(trs(detail)));
    }
    div().id("setup-error-banner").w_full().p_3().flex().items_start().gap_2()
        .bg(c("panel")).border_1().border_color(c("bad"))
        .child(div().pt(px(2.)).flex_shrink_0().child(crate::art::icon("circle-alert", 15., c("bad"))))
        .child(text_col)
        .into_any_element()
}

/// The setup screen in a window `w` px wide: the step list's width (0 on narrow windows <= 620px), and the content width.
pub fn fit(w: f32) -> (f32, f32) {
    let rail = if w <= 620. { 0. } else if w < 900. { 170. } else { 220. };
    let avail = (w - rail - 48.).min(720.).max(120.);
    (rail, avail)
}

pub fn view(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, tour: &Value, acct: &super::accounts::Accounts, term: &super::term::Term, focus: &FocusHandle, scroll: &ScrollHandle, w: f32, refused: &str) -> Option<AnyElement> {
    if !tour.is_object() { return None }
    let c = |n: &str| theme::color(light, n);
    let (rail_w, avail) = fit(w);
    let on = string(tour, "id");
    let focal = tour["focal"] == true;
    let ef = &tour["enterprise_form"];
    let ef_mode = string(ef, "mode");
    let has_cards = tour["choice_cards"].as_array().is_some_and(|a| !a.is_empty());

    // Left step rail (hidden on narrow windows <= 620px so Choice/Sign-In never clip)
    let rail_el = if rail_w > 0. {
        let mut rail = div().id("setup-rail").flex().flex_col().w(px(rail_w)).flex_shrink_0().min_h_0().overflow_x_hidden().bg(c("panel")).px_3().py_6().gap(px(2.)).overflow_y_scroll().border_r_1().border_color(c("rule"));
        let mut group = String::new();
        for (i, s) in tour["steps"].as_array().into_iter().flatten().enumerate() {
            let g = string(s, "group");
            if g != group { rail = rail.child(div().pt_3().pb_1().px_2().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs(&g))); group = g; }
            let (id, state) = (string(s, "id"), string(s, "state"));
            let here = id == on;
            let row = div().id(SharedString::from(format!("setup-step-{i}"))).flex().items_start().gap_2().px_2().py(px(6.)).border_l_2().border_color(c(if here { "accent" } else { "panel" })).text_size(crate::scale::tpx(12.)).cursor_pointer();
            let row = if here { row.bg(c("raise")).text_color(c("text")).font_weight(FontWeight::SEMIBOLD) } else { row.text_color(c("dim")).hover(|x| x.bg(c("raise")).text_color(c("text"))) };
            rail = rail.child(row.child(div().w(px(14.)).h(px(16.)).flex_shrink_0().flex().items_center().justify_center().child(rail_mark(&state, here, light))).child(div().flex_1().min_w_0().child(trs(&string(s, "title")))).on_click(cx.listener(move |this, _, _, cx| { settings::flush_fields(this); this.error.clear(); let _ = this.tx.try_send(Command::Action("ob-go".into(), id.clone())); cx.notify(); })));
        }
        Some(rail)
    } else {
        None
    };

    let rows = settings::parse(&serde_json::json!({"rows": tour["rows"]}));
    let mut body: Div;
    let hide_footer_primary = false;

    if has_cards {
        // Focal centered Welcome + Sign-In Choice: logo mark, headline, 1-line subhead, two equal-weight cards, quiet usage/folder footer, optional 0.14 import rows.
        let col_w = avail.min(680.);
        let stack = col_w < 540.;
        body = div().flex().flex_col().items_center().gap_4().w(px(col_w)).max_w_full().py_4();
        let mut head = div().flex().flex_col().items_center().text_center().gap_2().w_full();
        if on == "welcome" {
            head = head.child(crate::art::logo(light, 40., "onboard-logo"));
        } else {
            let counter = string(tour, "counter");
            if !counter.is_empty() { head = head.child(div().text_size(crate::scale::tpx(12.)).text_color(c("faint")).child(trs(&counter))); }
        }
        head = head.child(div().text_size(crate::scale::tpx(26.)).font_weight(FontWeight::BOLD).child(trs(&string(tour, "title"))));
        let body_text = string(tour, "body");
        if !body_text.is_empty() { head = head.child(div().text_size(crate::scale::tpx(14.)).text_color(c("dim")).line_height(crate::scale::tpx(21.)).child(trs(&body_text))); }
        body = body.child(head);

        let mut grid = div().id("setup-choice-cards").pt_2().w_full().flex().gap_4();
        grid = if stack { grid.flex_col() } else { grid.flex_row() };
        for (i, card) in tour["choice_cards"].as_array().into_iter().flatten().enumerate() {
            let (cid, cicon, ctitle, cdesc, ccta, cact, cval) = (
                string(card, "id"), string(card, "icon"), string(card, "title"),
                string(card, "desc"), string(card, "cta"), string(card, "action"), string(card, "value"),
            );
            let chosen = card["chosen"] == true;
            let icon_name = if cicon == "cloud" { "cloud" } else { "laptop" };
            let mut top = div().flex().items_center().justify_between().gap_2()
                .child(div().min_w_0().flex().items_center().gap_2()
                    .child(crate::art::icon(icon_name, 18., c("accent")))
                    .child(crate::ui::flex_label().text_size(crate::scale::tpx(15.)).font_weight(FontWeight::SEMIBOLD).text_color(c("text")).child(trs(&ctitle))));
            if chosen { top = top.child(div().text_size(crate::scale::tpx(11.)).text_color(c("ok")).child(trs("Chosen"))); }
            let cta_label = match cid.as_str() {
                "enterprise" => t("onboard.choice.enterprise.cta"),
                "local" => t("onboard.choice.local.cta"),
                _ => trs(&ccta),
            };
            let btn_el = action_btn(cx, light, format!("setup-card-btn-{cid}-{i}"), cta_label, cact, cval, false, true);
            let card_el = div().id(SharedString::from(format!("setup-card-{cid}")))
                .flex_1().min_w_0().flex().flex_col().justify_between().gap_4().p_5()
                .bg(c("panel")).border_1().border_color(c(if chosen { "accent" } else { "line" }))
                .child(div().flex().flex_col().gap_2()
                    .child(top)
                    .child(div().text_size(crate::scale::tpx(13.)).text_color(c("dim")).line_height(crate::scale::tpx(19.)).child(trs(&cdesc))))
                .child(btn_el);
            grid = grid.child(card_el);
        }
        body = body.child(grid);

        if on == "welcome" {
            let usage_on = rows.iter().find(|r| r.label == "Share anonymous usage").and_then(|r| r.buttons.first()).is_some_and(|b| b.on);
            let next_usage = if usage_on { "off" } else { "on" };
            let usage_lbl = if usage_on { trs("Anonymous usage: On") } else { trs("Anonymous usage: Off") };
            let mut quiet = div().pt_4().flex().flex_wrap().items_center().justify_center().gap_3().text_size(crate::scale::tpx(11.)).text_color(c("faint"))
                .child(div().id("setup-welcome-usage").cursor_pointer().underline().hover(|s| s.text_color(c("text"))).child(usage_lbl).on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.tx.try_send(Command::Action("ob-usage".into(), next_usage.into()));
                    cx.notify();
                })));
            let can_change_home = rows.iter().find(|r| r.label == "Data folder").is_some_and(|r| r.buttons.iter().any(|b| b.action == "ob-home"));
            if can_change_home {
                quiet = quiet.child(div().child("·")).child(div().id("setup-welcome-home").cursor_pointer().underline().hover(|s| s.text_color(c("text"))).child(trs("Change data folder")).on_click(cx.listener(|_, _, _, cx| {
                    crate::launch::forget();
                    if let Ok(me) = std::env::current_exe() { let _ = std::process::Command::new(me).args(std::env::args().skip(1)).spawn(); }
                    cx.quit();
                })));
            }
            body = body.child(quiet);
            for (i, r) in rows.iter().enumerate().skip(2) {
                body = body.child(div().w_full().text_left().child(settings::row_el(cx, light, fields, None, None, term, r, 1000 + i, col_w)));
            }
        }
    } else if ef.is_object() {
        // Focal centered Enterprise Sign-In / Waiting / Policy-Blocked / Signed-In
        let col_w = avail.min(460.);
        body = div().flex().flex_col().items_center().gap_4().w(px(col_w)).max_w_full().py_4();
        let counter = string(tour, "counter");
        let mut head = div().flex().flex_col().items_center().text_center().gap_2().w_full();
        if !counter.is_empty() { head = head.child(div().text_size(crate::scale::tpx(12.)).text_color(c("faint")).child(trs(&counter))); }
        if ef_mode == "waiting" {
            head = head.child(crate::art::icon("clock", 28., c("accent")));
        } else if ef_mode == "signed_in" {
            head = head.child(crate::art::icon("circle-check", 32., c("ok")));
        }
        head = head.child(div().text_size(crate::scale::tpx(24.)).font_weight(FontWeight::BOLD).child(trs(&string(tour, "title"))));
        let body_text = string(tour, "body");
        if !body_text.is_empty() { head = head.child(div().text_size(crate::scale::tpx(14.)).text_color(c("dim")).child(trs(&body_text))); }
        body = body.child(head);

        match ef_mode.as_str() {
            "waiting" => {
                if let Some(cp) = onboard_cloud_progress(ef) {
                    body = body.child(cloud_stepper(light, &cp));
                }
                let url = string(ef, "open_url");
                body = body.child(div().w_full().flex().flex_col().gap_2().pt_2()
                    .child(action_btn(cx, light, "setup-ef-open", trs("Open sign-in page"), "open-url".into(), url, true, true))
                    .child(action_btn(cx, light, "setup-ef-cancel", trs("Cancel"), "ob-cloud-cancel".into(), String::new(), false, true)));
            }
            "provisioning" | "creating" | "booting" | "pairing" => {
                if let Some(cp) = onboard_cloud_progress(ef) {
                    body = body.child(cloud_stepper(light, &cp));
                    if cp.is_failed {
                        let detail = if cp.error.is_empty() { t("cloud.onboard.setup.incomplete") } else { cp.error.clone() };
                        body = body.child(error_banner(light, &t("cloud.onboard.setup.failed"), &detail));
                        let mut acts = div().w_full().flex().flex_col().gap_2().pt_1();
                        if cp.can_retry {
                            acts = acts.child(action_btn(cx, light, "setup-ef-retry", t("cloud.onboard.retry"), cp.retry_action, cp.retry_value, true, true));
                        }
                        acts = acts.child(action_btn(cx, light, "setup-ef-local-fallback", t("cloud.onboard.use.local"), "ob-cloud-local".into(), String::new(), false, true));
                        body = body.child(acts);
                    } else {
                        body = body.child(div().w_full().flex().flex_col().gap_2().pt_1()
                            .child(action_btn(cx, light, "setup-ef-cancel", trs("Cancel"), "ob-cloud-cancel".into(), String::new(), false, true)));
                    }
                }
            }
            "policy_blocked" => {
                body = body.child(error_banner(light, &string(ef, "error_title"), &string(ef, "error_detail")));
                body = body.child(div().w_full().flex().flex_col().gap_2().pt_1()
                    .child(action_btn(cx, light, "setup-ef-google", t("onboard.enterprise.google"), "ob-cloud-signin".into(), "google".into(), true, true))
                    .child(action_btn(cx, light, "setup-ef-github", t("onboard.enterprise.github"), "ob-cloud-signin".into(), "github".into(), false, true))
                    .child(action_btn(cx, light, "setup-ef-signout", trs("Sign out"), "ob-cloud-signout".into(), String::new(), false, true)));
            }
            "signed_in" => {
                if let Some(cp) = onboard_cloud_progress(ef) {
                    body = body.child(cloud_stepper(light, &cp));
                    if cp.is_failed {
                        let detail = if cp.error.is_empty() { t("cloud.onboard.setup.incomplete") } else { cp.error.clone() };
                        body = body.child(error_banner(light, &t("cloud.onboard.setup.failed"), &detail));
                        if cp.can_retry {
                            body = body.child(action_btn(cx, light, "setup-ef-retry", t("cloud.onboard.retry"), cp.retry_action, cp.retry_value, true, true));
                        }
                    }
                }
                let mut card = div().w_full().p_4().flex().flex_col().gap_2().bg(c("panel")).border_1().border_color(c("line"))
                    .child(div().text_size(crate::scale::tpx(14.)).font_weight(FontWeight::SEMIBOLD).child(string(ef, "who")));
                let seat_line = string(ef, "seat_line");
                if !seat_line.is_empty() {
                    card = card.child(div().text_size(crate::scale::tpx(12.)).text_color(c("accent")).child(trs(&seat_line)));
                }
                let link_note = string(ef, "link_note");
                if !link_note.is_empty() {
                    card = card.child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(trs(&link_note)));
                }
                let mut btns = div().pt_2().flex().flex_wrap().gap_2();
                if ef["can_create_hub"] == true {
                    btns = btns.child(action_btn(cx, light, "setup-ef-create-hub", t("cloud.onboard.create"), "enterprise-vm-create".into(), String::new(), true, false));
                }
                let one_bub_act = string(ef, "one_bub_action");
                if !one_bub_act.is_empty() {
                    let lbl = { let l = string(ef, "one_bub_label"); if l.is_empty() { t("cloud.onboard.move.uberbot") } else { trs(&l) } };
                    btns = btns.child(action_btn(cx, light, "setup-ef-one-bub", lbl, one_bub_act, string(ef, "one_bub_value"), true, false));
                }
                btns = btns
                    .child(action_btn(cx, light, "setup-ef-manage", trs("Manage"), "ob-open-accounts".into(), String::new(), false, false))
                    .child(action_btn(cx, light, "setup-ef-signout", trs("Sign out"), "ob-cloud-signout".into(), String::new(), false, false));
                card = card.child(btns);
                body = body.child(card);
            }
            _ => {
                // idle Enterprise Sign-In form (Google-first, optional Org, collapsed Custom server, clean API token toggle)
                let (et, ed) = (string(ef, "error_title"), string(ef, "error_detail"));
                if !et.is_empty() || !ed.is_empty() {
                    body = body.child(error_banner(light, &et, &ed));
                }
                let show_server = ef["show_server"] == true;
                let show_token = ef["show_token"] == true;
                let mut form = div().w_full().flex().flex_col().gap_3();
                form = form
                    .child(action_btn(cx, light, "setup-ef-google", t("onboard.enterprise.google"), "ob-cloud-signin".into(), "google".into(), !show_token, true))
                    .child(action_btn(cx, light, "setup-ef-github", t("onboard.enterprise.github"), "ob-cloud-signin".into(), "github".into(), false, true));
                if let Some(org_f) = inline_field(cx, light, fields, "obcloudorg") {
                    form = form.child(div().pt_1().child(org_f));
                }
                let quiet_link = |cx: &mut Context<Backplane>, id: &'static str, label: String, action: &'static str| {
                    div().id(id).cursor_pointer().text_size(crate::scale::tpx(12.)).text_color(c("dim")).hover(|s| s.text_color(c("text")).underline())
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            settings::flush_fields(this);
                            this.error.clear();
                            let _ = this.tx.try_send(Command::Action(action.into(), String::new()));
                            cx.notify();
                        }))
                };
                let toggles = div().pt_1().flex().items_center().justify_center().gap_2().text_size(crate::scale::tpx(12.)).text_color(c("faint"))
                    .child(quiet_link(cx, "setup-ef-token-toggle", if show_token { t("onboard.enterprise.token.hide") } else { t("onboard.enterprise.token.toggle") }, "ob-cloud-token-toggle"))
                    .child(div().child("·"))
                    .child(quiet_link(cx, "setup-ef-server-toggle", if show_server { t("onboard.enterprise.server.hide") } else { t("onboard.enterprise.server.custom") }, "ob-cloud-server-toggle"));
                form = form.child(toggles);
                if show_server {
                    if let Some(url_f) = inline_field(cx, light, fields, "obcloudurl") {
                        form = form.child(div().flex().flex_col().gap_1()
                            .child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs("Server address")))
                            .child(url_f));
                    }
                }
                if show_token {
                    if let Some(tok_f) = inline_field(cx, light, fields, "obcloudtoken") {
                        form = form.child(div().flex().flex_col().gap_2()
                            .child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs("API token")))
                            .child(tok_f)
                            .child(action_btn(cx, light, "setup-ef-token-go", trs("Connect with token"), "ob-cloud-token".into(), String::new(), true, true)));
                    }
                }
                body = body.child(form);
            }
        }
    } else {
        // Task steps (Agents & tools, Start building): centered balanced column
        body = div().flex().flex_col().flex_shrink_0().w(px(avail)).max_w_full();
        let mut head = div().flex().flex_col().gap_2().w(px(avail)).max_w_full().pb_4().mb_1().border_b_1().border_color(c("line"));
        let counter = string(tour, "counter");
        if !counter.is_empty() { head = head.child(div().text_size(crate::scale::tpx(12.)).text_color(c("faint")).child(trs(&counter))); }
        let refresh_act = string(tour, "refresh_action");
        let mut title_row = div().flex().flex_wrap().items_center().justify_between().gap_2().w_full()
            .child(crate::ui::flex_label().text_size(crate::scale::tpx(22.)).font_weight(FontWeight::BOLD).child(trs(&string(tour, "title"))));
        if !refresh_act.is_empty() {
            title_row = title_row.child(action_btn(cx, light, "setup-header-refresh", trs("Refresh"), refresh_act, String::new(), false, false));
        }
        head = head.child(title_row);
        let body_text = string(tour, "body");
        if !body_text.is_empty() {
            head = head.child(settings::words(cx, light, div().flex_shrink_0().w(px(avail)).max_w_full().text_size(crate::scale::tpx(14.)).text_color(c("dim")).line_height(crate::scale::tpx(21.)), trs(&body_text)));
        }
        let pricing = string(&tour["org_configured"], "pricing_line");
        if on == "start" && !pricing.is_empty() {
            head = head.child(div().pt_1().flex().child(crate::ui::flex_label().px_2().py(px(2.)).bg(c("panel")).border_1().border_color(c("line")).text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(trs(&pricing))));
        }
        body = body.child(head);
        let raw_rows = tour["rows"].as_array();
        let has_make_row = rows.iter().any(|r| r.label == "Make it");
        let starters: Vec<String> = tour["starters"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
        for (i, r) in rows.iter().enumerate() {
            let cost_card = raw_rows.and_then(|arr| arr.get(i)).and_then(|raw| raw.get("costCard")).filter(|v| v.is_object());
            if let Some(cc) = cost_card {
                if has_make_row && r.label == "Make it" {
                    if let Some(card) = super::cloud_cost_card::card_el(cx, light, cc, i, false) { body = body.child(card); }
                }
            }
            body = body.child(settings::row_el(cx, light, fields, None, None, term, r, 1000 + i, avail));
            if r.label == "First task" && !starters.is_empty() {
                let mut chips = div().id("setup-starters").flex().flex_wrap().gap_2().pb_3().border_b_1().border_color(c("line"));
                for (si, prompt) in starters.iter().enumerate() {
                    let p_val = prompt.clone();
                    chips = chips.child(
                        crate::ui::flex_label().id(SharedString::from(format!("setup-starter-{si}")))
                            .px_3().py(px(5.)).bg(c("panel")).border_1().border_color(c("line"))
                            .text_size(crate::scale::tpx(12.)).text_color(c("dim")).cursor_pointer()
                            .hover(|s| s.bg(c("raise")).border_color(c("accent")).text_color(c("text")))
                            .child(trs(prompt))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                settings::flush_fields(this);
                                let _ = this.tx.try_send(Command::Action("ob-starter".into(), p_val.clone()));
                                cx.notify();
                            })),
                    );
                }
                body = body.child(chips);
            }
            if let Some(cc) = cost_card {
                if !has_make_row && r.note.starts_with("Chosen") {
                    if let Some(card) = super::cloud_cost_card::card_el(cx, light, cc, i, false) { body = body.child(card); }
                }
            }
        }
        let panel = string(tour, "panel");
        if !panel.is_empty() { body = body.child(div().pt_3().flex().flex_col().gap_2().children(super::accounts::panel(cx, light, acct, &panel))); }

        let guide = tour["guide"].as_array().map(|a| a.as_slice()).unwrap_or(&[]);
        if !guide.is_empty() {
            let mut cards_row = div().id("setup-guide").pt_4().w_full().flex().flex_wrap().gap_2();
            let card_w = if avail < 540. { avail } else { (avail - 8.) / 2. };
            for (gi, g) in guide.iter().enumerate() {
                cards_row = cards_row.child(
                    div().id(SharedString::from(format!("setup-guide-{gi}")))
                        .w(px(card_w)).max_w_full().min_w_0().p_3().bg(c("panel")).border_1().border_color(c("line"))
                        .flex().flex_col().gap_1()
                        .child(div().text_size(crate::scale::tpx(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c("text")).child(trs(&string(g, "title"))))
                        .child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).line_height(crate::scale::tpx(17.)).child(trs(&string(g, "desc")))),
                );
            }
            body = body.child(cards_row);
        }
    }

    // Footer: Back on left, at most ONE quiet exit ("Skip setup" or "Skip project") + primary Next when not already focal
    let mut left = div().flex().gap_2();
    let show_back = tour["first"] != true || ef_mode == "idle";
    if show_back { left = left.children(foot(cx, light, "setup-back", trs(&string(tour, "back")), "ob-back".into(), false)); }
    let next_btn = if hide_footer_primary { None } else { foot(cx, light, "setup-next", trs(&string(tour, "next")), "ob-next".into(), tour["quiet_next"] != true) };
    let skip_action = { let a = string(tour, "skip_action"); if a.is_empty() { "ob-skip".to_string() } else { a } };
    let skip_btn = foot(cx, light, "setup-later", trs(&string(tour, "skip")), skip_action, false);
    let show_footer = show_back || skip_btn.is_some() || next_btn.is_some() || !refused.is_empty();
    let footer = if show_footer {
        Some(div().flex().justify_between().items_center().gap_3().px_6().py_3().bg(c("panel")).border_t_1().border_color(c("rule")).child(left)
            .child(div().id("setup-refused").flex_1().min_w_0().child(settings::words(cx, light, div().text_size(crate::scale::tpx(12.)).text_color(c("bad")), trs(refused))))
            .child(div().flex().flex_shrink_0().gap_2().children(skip_btn).children(next_btn)))
    } else {
        None
    };

    let center_vertically = focal && (on != "welcome" || rows.len() <= 2);
    let content_area = if center_vertically {
        div().id("setup-main").flex_1().min_h_0().w_full().flex().flex_col().items_center().justify_center().px_6().py_6().child(body)
    } else {
        let scroll_inner = div().w_full().flex().flex_col().items_center().px_6().py_6().child(body);
        div().id("setup-main").flex_1().min_h_0().overflow_y_scroll().track_scroll(scroll).child(scroll_inner)
    };
    let main = div().flex().flex_col().flex_1().min_w_0()
        .child(content_area)
        .children(footer);

    Some(div().id("setup").absolute().top_0().left_0().size_full().flex().bg(c("bg")).text_color(c("text")).occlude().key_context("Setup").track_focus(focus)
        .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
            if e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() {
                settings::flush_fields(this);
                this.error.clear();
                if this.data["tour"]["id"] == "start" { this.arm_new(); }
                let _ = this.tx.try_send(Command::Action("ob-next".into(), String::new()));
                cx.notify();
            }
        }))
        .children(rail_el)
        .child(main)
        .into_any_element())
}

/// The sidebar's Finish setup row, while setup waits.
pub fn resume_row(cx: &mut Context<Backplane>, light: bool, data: &Value) -> Option<AnyElement> {
    let r = &data["setup"]; if !r.is_object() { return None }
    let c = |n: &str| theme::color(light, n);
    let (a, v) = (string(r, "action"), string(r, "value"));
    Some(div().id("setup-resume").mx_2().my_1().px_3().py_2().bg(c("raise")).border_l_2().border_color(c("accent")).text_size(crate::scale::tpx(12.)).cursor_pointer().hover(|x| x.bg(c("line"))).child(trs(&string(r, "label"))).on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action(a.clone(), v.clone())); cx.notify(); })).into_any_element())
}

/// Starter prompts for a brand-new empty thread or assistant chat.
pub fn thread_starters(is_bot: bool) -> &'static [&'static str] {
    if is_bot {
        &["What can you help me with?", "Set up a daily reminder", "Help me start a new hardware project"] // i18n-ok: drawn through trs
    } else {
        &["Create a 2-layer USB-C blinky board", "Review this project and list next steps", "Model a snap-fit enclosure in SolidCraft"] // i18n-ok: drawn through trs
    }
}

/// Actionable empty timeline view (replaces dead-end passive text when no thread or no messages exist yet).
pub fn empty_timeline(cx: &mut Context<Backplane>, light: bool, has_thread: bool, loading: bool, is_bot: bool, has_projects: bool, attaching: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    if has_thread && attaching { return div().flex_1().into_any_element(); }
    if has_thread && loading {
        return div().flex_1().flex().justify_center().items_end()
            .child(div().w_full().max_w(px(930.)).px_4().py_6().text_color(c("dim")).child(trs("Loading…")))
            .into_any_element();
    }
    if has_thread {
        let mut chips = div().flex().flex_wrap().gap_2();
        for (i, prompt) in thread_starters(is_bot).iter().enumerate() {
            let p_str = (*prompt).to_string();
            chips = chips.child(
                crate::ui::flex_label().id(SharedString::from(format!("empty-starter-{i}")))
                    .px_3().py(px(6.)).bg(c("panel")).border_1().border_color(c("line"))
                    .text_size(crate::scale::tpx(12.)).text_color(c("dim")).cursor_pointer()
                    .hover(|s| s.bg(c("raise")).border_color(c("accent")).text_color(c("text")))
                    .child(trs(prompt))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.input.update(cx, |inp, cx| inp.set(p_str.clone(), cx));
                        window.focus(&this.input.focus_handle(cx));
                        cx.notify();
                    })),
            );
        }
        let hints = div().flex().items_center().gap_3().text_size(crate::scale::tpx(11.)).text_color(c("faint"))
            .child(div().id("empty-hint-keys").cursor_pointer().hover(|s| s.text_color(c("text")).underline())
                .child(trs("Shortcuts (?)"))
                .on_click(cx.listener(|this, _, _, cx| this.keysheet_toggle(cx))))
            .child(div().child("·"))
            .child(div().id("empty-hint-palette").cursor_pointer().hover(|s| s.text_color(c("text")).underline())
                .child(trs("Commands"))
                .on_click(cx.listener(|this, _, _, cx| this.palette_open(cx))));
        return div().flex_1().flex().justify_center().items_end()
            .child(div().w_full().max_w(px(930.)).px_4().py_6().flex().flex_col().gap_3()
                .child(div().text_size(crate::scale::tpx(14.)).text_color(c("dim")).child(trs("Start a conversation.")))
                .child(chips)
                .child(hints))
            .into_any_element();
    }

    let (title, sub) = if has_projects {
        ("Pick a thread or start one", "Select a thread on the left, or start a new chat or project.") // i18n-ok: drawn through trs
    } else {
        ("Start your first project", "Open an existing folder or create a new hardware project.") // i18n-ok: drawn through trs
    };
    let mk_btn = |id: &'static str, label: String, primary: bool| {
        let d = div().id(id).h(crate::scale::tpx(32.)).px_4().flex().items_center().text_size(crate::scale::tpx(13.)).cursor_pointer().whitespace_nowrap();
        if primary { d.bg(c("accent")).text_color(c("on-accent")).font_weight(FontWeight::SEMIBOLD).hover(|s| s.opacity(0.9)).child(label) }
        else { d.bg(c("raise")).border_1().border_color(c("line")).text_color(c("text")).hover(|s| s.bg(c("line"))).child(label) }
    };
    let acts = div().flex().flex_wrap().gap_2().pt_1()
        .child(mk_btn("empty-add-project", trs("New project"), !has_projects).on_click(cx.listener(|this, _, _, cx| {
            let _ = this.tx.try_send(super::projects::open_cmd());
            cx.notify();
        })))
        .child(mk_btn("empty-new-chat", trs("New chat (no project)"), has_projects).on_click(cx.listener(|this, _, _, cx| {
            this.new_chat(cx);
        })))
        .child(mk_btn("empty-shortcuts", trs("Shortcuts (?)"), false).on_click(cx.listener(|this, _, _, cx| {
            this.keysheet_toggle(cx);
        })));
    div().flex_1().flex().justify_center().items_center()
        .child(div().w(px(520.)).max_w_full().p_6().bg(c("panel")).border_1().border_color(c("line")).flex().flex_col().gap_3()
            .child(div().text_size(crate::scale::tpx(18.)).font_weight(FontWeight::BOLD).text_color(c("text")).child(trs(title)))
            .child(div().text_size(crate::scale::tpx(13.)).text_color(c("dim")).line_height(crate::scale::tpx(19.)).child(trs(sub)))
            .child(acts))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn the_sign_in_page_opens_only_on_the_welcome_or_account_step_and_only_a_web_address() {
        assert_eq!(open_once("welcome", "https://cloud.example.com/start?x=1").as_deref(), Some("https://cloud.example.com/start?x=1"));
        assert_eq!(open_once("cloud", "https://cloud.example.com/start?x=1").as_deref(), Some("https://cloud.example.com/start?x=1"));
        assert_eq!(open_once("welcome", "http://127.0.0.1:8787/start").as_deref(), Some("http://127.0.0.1:8787/start"));
        assert_eq!(open_once("welcome", ""), None); assert_eq!(open_once("setup", "https://cloud.example.com/start"), None);
        assert_eq!(open_once("welcome", "file:///etc/passwd"), None); assert_eq!(open_once("welcome", "backplane://settings"), None);
        assert_eq!(open_once("welcome", "http://evil.example/start"), None);
        assert_eq!(open_once("welcome", "https://enterprise.backplaneworks.com@evil.example/start"), None);
    }
    #[test] fn onboard_cloud_progress_derives_stepper_from_hub_progress_or_waiting_mode() {
        let w = onboard_cloud_progress(&serde_json::json!({"mode": "waiting"})).unwrap();
        assert_eq!(w.steps[0].state, "active");
        assert_eq!(w.steps[1].state, "todo");
        let p = onboard_cloud_progress(&serde_json::json!({
            "mode": "provisioning",
            "cloud_progress": {"phase": "pairing", "startedMs": 1000, "phaseMs": 31000}
        })).unwrap();
        assert_eq!(p.steps[2].state, "done");
        assert_eq!(p.steps[3].state, "active");
        assert_eq!(p.elapsed_label, "30s");
        assert!(onboard_cloud_progress(&serde_json::json!({"mode": "idle"})).is_none());
    }
    #[test] fn enter_in_the_name_box_launches_on_the_last_step_and_says_hello_in_the_cat_control() {
        let own = serde_json::json!({"id": "start", "rows": [{"label": "Your assistant", "fields": [{"name": "obubername"}]}]});
        assert_eq!(name_enter(&own), "ob-finish");
        let cat = serde_json::json!({"id": "start", "rows": [{"label": "Your assistant"}, {"kind": "cat", "fields": [{"name": "obubername"}]}]});
        assert_eq!(name_enter(&cat), "ob-uber");
        assert_eq!(name_enter(&serde_json::json!({"id": "setup", "rows": []})), "ob-uber");
    }
    #[test] fn coming_back_to_the_window_checks_again_only_on_the_agents_step() {
        assert!(recheck_on_return(&serde_json::json!({"id": "setup"})));
        assert!(!recheck_on_return(&serde_json::json!({"id": "start"})) && !recheck_on_return(&serde_json::json!({"id": "welcome"})) && !recheck_on_return(&Value::Null));
    }
    #[test] fn setup_fits_a_small_window() {
        assert_eq!(fit(1400.), (220., 720.)); assert_eq!(fit(1024.), (220., 720.)); assert_eq!(fit(860.), (170., 642.)); assert_eq!(fit(520.), (0., 472.));
        let chips = [settings::chip_w("Noto Sans Mono"); 5];
        let f = settings::row_fit(fit(1400.).1, &chips, 0., 0.); assert!(!f.stack && f.lines.len() > 1, "beside the words, the chips over several lines: {f:?}");
        let f = settings::row_fit(fit(800.).1, &chips, 0., 0.); assert!(f.stack && f.lines.len() == 2, "under them where that takes fewer lines: {f:?}");
        assert!(settings::row_fit(fit(340.).1, &chips, 0., 0.).stack, "a thin one stacks the controls under the words");
    }
    use core::prelude::v1::test;
    #[test] fn only_the_steps_own_fields_are_kept() {
        let d = serde_json::json!({"tour": {"rows": [{"label": "x", "fields": [{"name": "obproject", "hint": "Folder", "secret": false, "value": "/a"}]}, {"label": "y"}]}});
        let f = form_fields(&d); assert_eq!(f.len(), 1); assert_eq!(f[0].name, "obproject"); assert_eq!(f[0].value, "/a");
        assert!(form_fields(&serde_json::json!({})).is_empty());
    }
}
