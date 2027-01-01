//! Setup's shell, drawn from the hub's `tour` (present/onboard.rs): the bar with the three steps, the footer with its gate, the keys,
//! and the Enterprise sign-in setup can open. The steps' bodies are onboard_steps.rs. Every word and every decision is the hub's.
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
    /// More options is open on the step on screen.
    pub more: bool,
    pub scroll: ScrollHandle,
    /// Sign in was pressed: its box, drawn under the agents, is moved into view once (`into_view`).
    pub show_signin: std::rc::Rc<std::cell::Cell<bool>>,
}

/// The fields of the step on screen, kept with the other forms' (settings::sync).
pub fn form_fields(data: &Value) -> Vec<Field> {
    let mut out: Vec<Field> = settings::parse(&serde_json::json!({"rows": data["tour"]["rows"]}))
        .into_iter()
        .flat_map(|r| r.fields)
        .collect();
    out.extend(settings::parse(&serde_json::json!({"rows": data["tour"]["extras"]})).into_iter().flat_map(|r| r.fields));
    if data["tour"]["kicad_locate"].is_object() {
        out.extend(settings::parse(&serde_json::json!({"rows": [data["tour"]["kicad_locate"]]})).into_iter().flat_map(|r| r.fields));
    }
    for f in super::onboard_steps::own_fields(&data["tour"]) {
        out.push(Field { name: string(f, "name"), hint: string(f, "hint"), secret: false, value: string(f, "value"), vault: false });
    }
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
    // the prompt is written in lines: Enter starts the next one
    if name == super::onboard_steps::PROMPT { if let Some(slot) = this.screens.fields.get(name) { slot.input.clone().update(cx, |i, cx| i.line_break(cx)); } return true }
    if super::catpick::enter_custom(this, &this.data["tour"]["cat"].clone(), name, cx) { return true }
    if super::onboard_steps::own_fields(&this.data["tour"]).any(|f| f["name"] == name) { return go_on(this, cx) }
    let mut rows = settings::parse(&serde_json::json!({"rows": this.data["tour"]["extras"]}));
    if this.data["tour"]["kicad_locate"].is_object() {
        rows.extend(settings::parse(&serde_json::json!({"rows": [this.data["tour"]["kicad_locate"]]})));
    }
    let Some(b) = rows.iter().find(|r| r.fields.iter().any(|f| f.name == name)).and_then(|r| r.buttons.first().cloned()) else { return false };
    settings::flush_fields(this);
    if settings::is_vault_save(&b) { settings::save_vault(this, &b, cx); } else { let _ = this.tx.try_send(settings::press(&b)); }
    cx.notify(); true
}

/// Continue, from its button, Enter on the step or Enter in one of its boxes. Nothing while the gate is shut (the hub refuses it too).
fn go_on(this: &mut Backplane, cx: &mut Context<Backplane>) -> bool {
    settings::flush_fields(this);
    this.error.clear();
    let tour = &this.data["tour"];
    if super::onboard_steps::gate_open(tour) && !string(tour, "next").is_empty() {
        // the project's first thread is made here, and setup ends inside it: its reply opens it under setup
        if tour["id"] == "project" { this.arm_new(cx); }
        let _ = this.tx.try_send(Command::Action("ob-next".into(), String::new()));
    }
    cx.notify();
    true
}

/// The window came to the front while setup's first step is up: the checks run again, so an agent installed or signed in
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
        } else if id != "setup" || !t["enterprise_form"].is_object() {
            this.screens.setup.want_open = false;
        }
    }
    if this.screens.setup.step != id {
        this.screens.setup.step = id;
        this.screens.setup.want_focus = true;
        this.screens.setup.more = false;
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

/// The sign-in page to open after Continue: the hub's, on the first step only (Enterprise), and strictly HTTPS or loopback HTTP with no userinfo.
pub fn open_once(step: &str, url: &str) -> Option<String> {
    (step == "setup" && super::enterprise::is_safe_auth_url(url)).then(|| url.to_string())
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

/// Start again and choose the data folder anew.
fn other_home(cx: &mut gpui::App) {
    if !crate::closing::free(cx, other_home) { return }
    crate::launch::forget();
    super::small_files::flush(); // the new program reads them
    if let Ok(me) = std::env::current_exe() { let _ = std::process::Command::new(me).args(std::env::args().skip(1)).spawn(); }
    cx.quit();
}

/// How far down a page scrolled by `offset` must stand so that a box at `top`..`bottom` is seen in `view` (`from`, `to`), None when it is. What grows
/// (the code to type, once the provider gave one) grows downwards, so the box goes near the top.
pub fn into_view(view: (f32, f32), offset: f32, top: f32, bottom: f32) -> Option<f32> {
    if top >= view.0 && bottom <= view.1 { return None }
    Some((offset + view.0 + 24. - top).min(0.))
}

/// The presses the client answers itself, before or beside the hub. True when nothing more is to be sent.
pub fn press(this: &mut Backplane, b: &settings::Btn, cx: &mut Context<Backplane>) -> bool {
    if this.data["tour"].is_object() { this.error.clear(); }
    match (b.action.as_str(), b.value.as_str()) {
        ("copy", v) => { cx.write_to_clipboard(ClipboardItem::new_string(v.to_string())); true }
        ("ob-home", _) => { other_home(cx); true }
        ("ob-connect", v @ ("claude" | "codex")) => { this.screens.setup.show_signin.set(true); super::accounts::connect(this, v); false }
        ("ob-more", _) => { this.screens.setup.more = !this.screens.setup.more; true }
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
    let d = crate::ui::with_rect(div().id(id), || id.to_string()).h(crate::scale::tpx(32.)).px_4().flex().items_center().text_size(crate::scale::tpx(13.)).cursor_pointer().whitespace_nowrap();
    let d = if primary { d.bg(c("accent")).text_color(c("on-accent")).font_weight(FontWeight::SEMIBOLD).hover(|s| s.opacity(0.9)) }
        else { d.bg(c("raise")).border_1().border_color(c("line")).hover(|s| s.bg(c("line"))) };
    d.child(label).on_click(cx.listener(move |this, _, _, cx| {
        settings::flush_fields(this);
        this.error.clear();
        if action == "ob-next" { go_on(this, cx); return }
        let _ = this.tx.try_send(Command::Action(action.clone(), String::new()));
        cx.notify();
    })).into_any_element().into()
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

pub fn view(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, tour: &Value, acct: &super::accounts::Accounts, term: &super::term::Term, focus: &FocusHandle, scroll: &ScrollHandle, show_signin: &std::rc::Rc<std::cell::Cell<bool>>, more: bool, w: f32, refused: &str) -> Option<AnyElement> {
    if !tour.is_object() { return None }
    let c = |n: &str| theme::color(light, n);
    let ef = &tour["enterprise_form"];
    let ef_mode = string(ef, "mode");
    let mut body: Div;
    if ef.is_object() {
        // Focal centered Enterprise Sign-In / Waiting / Policy-Blocked / Signed-In
        let col_w = (w - 48.).clamp(120., 460.);
        body = div().flex().flex_col().items_center().gap_4().w(px(col_w)).max_w_full().py_4();
        let mut head = div().flex().flex_col().items_center().text_center().gap_2().w_full();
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
        body = match tour["id"].as_str().unwrap_or("") {
            "project" => super::onboard_steps::project(cx, light, fields, tour, w),
            "bots" => super::onboard_steps::bots(cx, light, fields, tour, w),
            _ => super::onboard_steps::setup(cx, light, fields, tour, acct, term, (show_signin.clone(), scroll.clone()), w),
        };
        body = body.children(super::onboard_steps::extras(cx, light, fields, tour, term, more, w));
    }

    // Footer: Back and the quiet way out on the left; why Continue waits, and Continue, on the right
    let show_back = tour["first"] != true || ef.is_object();
    let open = super::onboard_steps::gate_open(tour);
    let gate = super::onboard_steps::gate_text(tour);
    let skip_action = { let a = string(tour, "skip_action"); if a.is_empty() { "ob-skip".to_string() } else { a } };
    let left = div().flex().flex_shrink_0().gap_2()
        .children(if show_back { foot(cx, light, "setup-back", trs(&string(tour, "back")), "ob-back".into(), false) } else { None })
        .children(foot(cx, light, "setup-later", trs(&string(tour, "skip")), skip_action, false));
    let next = string(tour, "next");
    let next_btn = if open { foot(cx, light, "setup-next", trs(&next), "ob-next".into(), true) }
        else if next.is_empty() { None }
        else { Some(div().id("setup-next").h(crate::scale::tpx(32.)).px_4().flex().items_center().text_size(crate::scale::tpx(13.)).font_weight(FontWeight::SEMIBOLD).whitespace_nowrap()
            .bg(c("raise")).border_1().border_color(c("line")).text_color(c("faint")).cursor_not_allowed().child(trs(&next)).into_any_element()) };
    let word = if !refused.is_empty() { div().text_color(c("bad")).child(settings::words(cx, light, div(), trs(refused))).into_any_element() }
        else if !gate.is_empty() { div().flex().items_center().justify_end().gap_2().text_color(c("text"))
            .child(div().flex_shrink_0().child(crate::art::icon("circle-alert", 14., c("warn")))).child(crate::ui::flex_label().child(trs(&gate))).into_any_element() }
        else { div().into_any_element() };
    let footer = div().flex_shrink_0().flex().items_center().gap_4().px_6().py_3().bg(c("panel")).border_t_1().border_color(c("rule"))
        .child(left)
        .child(div().id("setup-refused").flex_1().min_w_0().text_size(crate::scale::tpx(12.)).child(word))
        .children(next_btn.map(|b| div().flex_shrink_0().child(b)));

    let main = div().flex().flex_col().size_full().min_w_0()
        .child(super::onboard_steps::stepper(cx, light, tour, w))
        .child(div().id("setup-main").flex_1().min_h_0().overflow_y_scroll().track_scroll(scroll)
            .child(div().w_full().flex().flex_col().items_center().px_6().py_6().child(body)))
        .child(footer);

    Some(div().id("setup").absolute().top_0().left_0().size_full().flex().bg(c("bg")).text_color(c("text")).occlude().key_context("Setup").track_focus(focus)
        .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
            if e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() { go_on(this, cx); }
        }))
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
    if has_thread && attaching && !loading { return div().flex_1().into_any_element(); }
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
    #[test] fn a_sign_in_below_the_window_is_scrolled_near_its_top_and_one_on_screen_stays() {
        assert_eq!(into_view((60., 700.), -100., 300., 600.), None);
        assert_eq!(into_view((60., 700.), -100., 900., 1100.), Some(-916.), "it stands 24 under the top then");
        assert_eq!(into_view((60., 700.), -900., -200., 100.), Some(-616.), "above");
        assert_eq!(into_view((60., 700.), 0., 20., 800.), Some(0.), "never past the page's top");
    }
    #[test] fn the_sign_in_page_opens_only_on_the_first_step_and_only_a_web_address() {
        assert_eq!(open_once("setup", "https://cloud.example.com/start?x=1").as_deref(), Some("https://cloud.example.com/start?x=1"));
        assert_eq!(open_once("setup", "http://127.0.0.1:8787/start").as_deref(), Some("http://127.0.0.1:8787/start"));
        assert_eq!(open_once("setup", ""), None); assert_eq!(open_once("project", "https://cloud.example.com/start"), None);
        assert_eq!(open_once("setup", "file:///etc/passwd"), None); assert_eq!(open_once("setup", "backplane://settings"), None);
        assert_eq!(open_once("setup", "http://evil.example/start"), None);
        assert_eq!(open_once("setup", "https://enterprise.backplaneworks.com@evil.example/start"), None);
    }
    #[test] fn the_steps_own_boxes_are_fields_with_what_the_hub_holds() {
        let d = serde_json::json!({"tour": {"id": "project", "project": {"fields": [{"name": "obname", "hint": "first-board", "value": "blinky"}]}, "name_field": {"name": "obubername", "value": "Bub"}}});
        let f = form_fields(&d);
        assert_eq!(f.iter().map(|x| (x.name.as_str(), x.value.as_str())).collect::<Vec<_>>(), [("obname", "blinky"), ("obubername", "Bub")]);
        let loc = serde_json::json!({"tour": {"id": "setup", "kicad_locate": {"label": "Use a KiCad I already have", "fields": [{"name": "obkicad", "hint": "KiCad folder", "value": r"C:\Program Files\KiCad\10.0"}]}}});
        let lf = form_fields(&loc);
        assert_eq!(lf.iter().map(|x| (x.name.as_str(), x.value.as_str())).collect::<Vec<_>>(), [("obkicad", r"C:\Program Files\KiCad\10.0")]);
    }
    use core::prelude::v1::test;
}
