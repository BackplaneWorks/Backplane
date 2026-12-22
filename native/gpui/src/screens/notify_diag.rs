//! Settings → General → Notifications (GPUI):
//! Hub-synced 3-section Notifications & Push Diagnostics page driven by `push.status`,
//! `notify.page.act`, and `push.test`. All user-facing copy goes through `crate::i18n::t` / `tf`.
use crate::{
    hub::Command,
    i18n::{t, tf},
    scale::tpx,
    screens::settings::Secret,
    theme, Backplane,
};
use gpui::{div, prelude::FluentBuilder, px, AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, Styled};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

pub struct CategoryDef {
    pub key: &'static str,
    pub title_key: &'static str,
    pub note_key: &'static str,
    pub default_on: bool,
}

pub const CATEGORIES: &[CategoryDef] = &[
    CategoryDef { key: "notify.needs", title_key: "push.ui.cat.needs.title", note_key: "push.ui.cat.needs.note", default_on: true },
    CategoryDef { key: "notify.mailroom", title_key: "push.ui.cat.mailroom.title", note_key: "push.ui.cat.mailroom.note", default_on: true },
    CategoryDef { key: "notify.turns", title_key: "push.ui.cat.turns.title", note_key: "push.ui.cat.turns.note", default_on: false },
    CategoryDef { key: "notify.swarm", title_key: "push.ui.cat.swarm.title", note_key: "push.ui.cat.swarm.note", default_on: true },
    CategoryDef { key: "notify.system", title_key: "push.ui.cat.system.title", note_key: "push.ui.cat.system.note", default_on: true },
    CategoryDef { key: "notify.reminders", title_key: "push.ui.cat.reminders.title", note_key: "push.ui.cat.reminders.note", default_on: true },
];

pub const TIMEOUT_PRESETS: &[(&str, &str)] = &[
    ("30", "push.ui.timeout.s30"),
    ("60", "push.ui.timeout.s60"),
    ("120", "push.ui.timeout.s120"),
    ("300", "push.ui.timeout.s300"),
    ("0", "push.ui.timeout.s0"),
];

#[derive(Clone, Debug, Default)]
pub struct ActiveSession {
    pub kind: String,
    pub focused: bool,
    pub active: bool,
    pub idle_s: u64,
}

#[derive(Clone, Debug, Default)]
pub struct PushDevice {
    pub handle: String,
    pub name: String,
    pub platform: String,
    pub env: String,
    pub mute: bool,
    pub registered_at: u64,
    pub last_status: String,
    pub last_error: String,
    pub last_error_hint: String,
    pub last_raw_code: String,
    pub last_at: u64,
}

#[derive(Clone, Debug, Default)]
pub struct PushStatus {
    pub transport: String,
    pub timeout_s: u64,
    pub all_off: bool,
    pub deferred_count: u64,
    pub next_deferred_in_s: Option<u64>,
    pub any_active: bool,
    pub active_sessions: Vec<ActiveSession>,
    pub settings: HashMap<String, String>,
    pub devices: Vec<PushDevice>,
}

#[derive(Clone, Debug, Default)]
pub struct PushTestDevice {
    pub handle: String,
    pub name: String,
    pub status: String,
    pub raw_code: String,
    pub reason_code: String,
    pub hint: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default)]
pub struct PushTestResult {
    pub status: String,
    pub suppressed: bool,
    pub reason_code: String,
    pub sent: u64,
    pub failed: u64,
    pub results: Vec<PushTestDevice>,
}

#[derive(Clone, Debug, Default)]
struct DiagState {
    status: Option<PushStatus>,
    loaded_once: bool,
    load_error: String,
    test_busy: bool,
    test_result: Option<PushTestResult>,
    test_error: String,
}

static STATE: Mutex<DiagState> = Mutex::new(DiagState {
    status: None,
    loaded_once: false,
    load_error: String::new(),
    test_busy: false,
    test_result: None,
    test_error: String::new(),
});

pub fn is_category_on(settings: &HashMap<String, String>, def: &CategoryDef) -> bool {
    match settings.get(def.key).map(String::as_str) {
        Some("on") => true,
        Some("off") => false,
        _ => def.default_on,
    }
}

pub fn are_all_off(settings: &HashMap<String, String>) -> bool {
    CATEGORIES.iter().all(|c| !is_category_on(settings, c))
}

pub fn normalize_timeout(secs: u64) -> &'static str {
    if secs == 0 {
        "0"
    } else if secs <= 30 {
        "30"
    } else if secs <= 60 {
        "60"
    } else if secs <= 120 {
        "120"
    } else {
        "300"
    }
}

pub fn error_key_for_raw_code(raw: &str) -> &'static str {
    match raw {
        "BadDeviceToken" => "push.ui.err.baddevicetoken",
        "Unregistered" => "push.ui.err.unregistered",
        "DeviceTokenNotForTopic" => "push.ui.err.devicetokennotfortopic",
        "InvalidProviderToken" => "push.ui.err.invalidprovidertoken",
        "ExpiredProviderToken" => "push.ui.err.expiredprovidertoken",
        "TopicDisallowed" => "push.ui.err.topicdisallowed",
        "BadTopic" => "push.ui.err.badtopic",
        "ApnsUnconfigured" => "push.ui.err.apnsunconfigured",
        "TooManyRequests" => "push.ui.err.toomanyrequests",
        "BadCollapseId" => "push.ui.err.badcollapseid",
        "EnterpriseAuthExpired" => "push.ui.err.enterpriseauthexpired",
        "EnterpriseRateLimited" => "push.ui.err.enterpriseratelimited",
        "EnterpriseDeliveryFailed" => "push.ui.err.enterprisedeliveryfailed",
        "NetworkError" => "push.ui.err.networkerror",
        _ => "push.ui.err.unknown",
    }
}

pub fn status_key_for(status: &str) -> &'static str {
    match status {
        "ok" => "push.ui.status.ok",
        "error" => "push.ui.status.error",
        "dead" => "push.ui.status.dead",
        "suppressed" => "push.ui.status.suppressed",
        "deferred" => "push.ui.status.deferred",
        "no_devices" => "push.ui.status.no.devices",
        _ => "push.ui.status.none",
    }
}

pub fn env_key_for(env: &str) -> &'static str {
    match env {
        "sandbox" => "push.ui.env.sandbox",
        "fcm" => "push.ui.env.fcm",
        _ => "push.ui.env.production",
    }
}

pub fn transport_key_for(transport: &str) -> &'static str {
    match transport {
        "apns" => "push.ui.transport.apns",
        "enterprise" => "push.ui.transport.enterprise",
        "sink" => "push.ui.transport.sink",
        _ => "push.ui.transport.unconfigured",
    }
}

pub fn reason_key_for(code: &str) -> Option<&'static str> {
    match code {
        "suppressed_active_session" => Some("push.ui.reason.active"),
        "suppressed_viewing_thread" => Some("push.ui.reason.viewing"),
        "suppressed_category_off" => Some("push.ui.reason.catoff"),
        "deferred_active_session" => Some("push.ui.reason.deferred"),
        _ => None,
    }
}

pub fn format_countdown(secs: u64) -> String {
    if secs < 60 {
        tf("push.ui.in.secs", &[("n", secs.into())])
    } else {
        tf("push.ui.in.mins", &[("n", ((secs + 59) / 60).into())])
    }
}

pub fn display_device_name(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() { t("push.ui.device.unnamed") } else { trimmed.to_string() }
}

pub fn format_relative_time(epoch_s: u64, now_s: u64) -> String {
    if epoch_s == 0 {
        return t("push.ui.time.never");
    }
    let diff = now_s.saturating_sub(epoch_s);
    if diff < 60 {
        t("push.ui.time.justnow")
    } else if diff < 3600 {
        tf("push.ui.time.mins", &[("n", (diff / 60).into())])
    } else if diff < 48 * 3600 {
        tf("push.ui.time.hours", &[("n", (diff / 3600).into())])
    } else {
        tf("push.ui.time.days", &[("n", (diff / 86400).into())])
    }
}

pub fn parse_status(v: &Value) -> PushStatus {
    let mut settings = HashMap::new();
    if let Some(obj) = v["settings"].as_object() {
        for (k, val) in obj {
            if let Some(s) = val.as_str() {
                settings.insert(k.clone(), s.to_string());
            } else if let Some(n) = val.as_u64() {
                settings.insert(k.clone(), n.to_string());
            }
        }
    }
    let timeout_s = v["timeout_s"]
        .as_u64()
        .or_else(|| settings.get("notify.desk.timeout.s").and_then(|s| s.parse().ok()))
        .unwrap_or(60);
    let active_sessions = v["active_sessions"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|s| ActiveSession {
                    kind: s["kind"].as_str().unwrap_or("desktop").to_string(),
                    focused: s["focused"].as_bool().unwrap_or(false),
                    active: s["active"].as_bool().unwrap_or(false),
                    idle_s: s["idle_s"].as_u64().unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default();
    let devices = v["devices"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|d| PushDevice {
                    handle: d["handle"].as_str().unwrap_or("").to_string(),
                    name: d["name"].as_str().unwrap_or("").to_string(),
                    platform: d["platform"].as_str().unwrap_or("ios").to_string(),
                    env: d["env"].as_str().unwrap_or("production").to_string(),
                    mute: d["mute"].as_bool().unwrap_or(false),
                    registered_at: d["registered_at"].as_u64().unwrap_or(0),
                    last_status: d["last_status"].as_str().unwrap_or("none").to_string(),
                    last_error: d["last_error"].as_str().unwrap_or("").to_string(),
                    last_error_hint: d["last_error_hint"].as_str().unwrap_or("").to_string(),
                    last_raw_code: d["last_raw_code"].as_str().unwrap_or("").to_string(),
                    last_at: d["last_at"].as_u64().unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default();
    let all_off = v["all_off"].as_bool().unwrap_or_else(|| are_all_off(&settings));
    let next_deferred_in_s = v["next_deferred_in_s"]
        .as_u64()
        .or_else(|| v["last_delivery"]["fires_in_s"].as_u64());
    PushStatus {
        transport: v["transport"].as_str().unwrap_or("unconfigured").to_string(),
        timeout_s,
        all_off,
        deferred_count: v["deferred_count"].as_u64().unwrap_or(0),
        next_deferred_in_s,
        any_active: v["any_active"].as_bool().unwrap_or(false),
        active_sessions,
        settings,
        devices,
    }
}

pub fn parse_test(v: &Value) -> PushTestResult {
    let results = v["results"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|r| PushTestDevice {
                    handle: r["handle"].as_str().unwrap_or("").to_string(),
                    name: r["name"].as_str().unwrap_or("").to_string(),
                    status: r["status"].as_str().unwrap_or("error").to_string(),
                    raw_code: r["raw_code"].as_str().unwrap_or("").to_string(),
                    reason_code: r["reason_code"].as_str().unwrap_or("").to_string(),
                    hint: r["hint"].as_str().unwrap_or("").to_string(),
                    reason: r["reason"].as_str().unwrap_or("").to_string(),
                })
                .collect()
        })
        .unwrap_or_default();
    PushTestResult {
        status: v["status"].as_str().unwrap_or("error").to_string(),
        suppressed: v["suppressed"].as_bool().unwrap_or(false),
        reason_code: v["reason_code"].as_str().unwrap_or("").to_string(),
        sent: v["sent"].as_u64().unwrap_or(0),
        failed: v["failed"].as_u64().unwrap_or(0),
        results,
    }
}

pub fn request_status(tx: &tokio::sync::mpsc::Sender<Command>) {
    {
        let mut s = STATE.lock().unwrap();
        s.loaded_once = true;
    }
    let _ = tx.try_send(Command::Rpc("push.status".into(), Secret(json!({})), "push-status"));
}

pub fn ensure_loaded(tx: &tokio::sync::mpsc::Sender<Command>) {
    let need = {
        let mut s = STATE.lock().unwrap();
        if s.loaded_once { false } else { s.loaded_once = true; true }
    };
    if need {
        let _ = tx.try_send(Command::Rpc("push.status".into(), Secret(json!({})), "push-status"));
    }
}

pub fn send_act(tx: &tokio::sync::mpsc::Sender<Command>, action: &str, value: &str) {
    let _ = tx.try_send(Command::Rpc(
        "notify.page.act".into(),
        Secret(json!({"action": action, "value": value, "fields": {}})),
        "push-act",
    ));
}

pub fn send_test(tx: &tokio::sync::mpsc::Sender<Command>, force: bool) {
    {
        let mut s = STATE.lock().unwrap();
        s.test_busy = true;
        s.test_error.clear();
    }
    let _ = tx.try_send(Command::Rpc("push.test".into(), Secret(json!({"force": force})), "push-test"));
}

pub fn on_status(v: &Value) {
    let mut s = STATE.lock().unwrap();
    if v["ok"] == false {
        s.load_error = v["error"].as_str().unwrap_or("").to_string();
        return;
    }
    s.status = Some(parse_status(v));
    s.load_error.clear();
}

pub fn on_test(v: &Value) {
    let mut s = STATE.lock().unwrap();
    s.test_busy = false;
    if v["ok"] == false {
        s.test_error = v["error"].as_str().unwrap_or("").to_string();
        s.test_result = None;
        return;
    }
    s.test_error.clear();
    s.test_result = Some(parse_test(v));
}

fn now_s() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn section_head(light: bool, title: String, right: Option<AnyElement>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut row = div()
        .w_full()
        .pt(px(16.))
        .pb(px(6.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            div()
                .text_size(tpx(10.5))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(c("dim"))
                .child(title.to_uppercase()),
        );
    if let Some(el) = right {
        row = row.child(el);
    }
    row.into_any_element()
}

fn chip(light: bool, id: String, label: String, active: bool) -> gpui::Stateful<gpui::Div> {
    let c = |n: &str| theme::color(light, n);
    div()
        .id(gpui::SharedString::from(id))
        .px(px(10.))
        .py(px(4.))
        .border_1()
        .border_color(if active { c("accent") } else { c("line") })
        .bg(if active { c("accent") } else { c("raise") })
        .text_size(tpx(12.))
        .text_color(if active { c("on-accent") } else { c("text") })
        .cursor_pointer()
        .child(label)
}

fn switch_el(light: bool, id: String, is_on: bool) -> gpui::Stateful<gpui::Div> {
    let c = |n: &str| theme::color(light, n);
    let knob = div().size(px(12.)).bg(if is_on { gpui::rgb(0xffffff) } else { c("dim") });
    div()
        .id(gpui::SharedString::from(id))
        .w(px(36.))
        .h(px(20.))
        .p(px(3.))
        .flex()
        .items_center()
        .when(is_on, |d| d.justify_end())
        .cursor_pointer()
        .bg(if is_on { c("accent") } else { c("bg") })
        .border_1()
        .border_color(if is_on { c("accent") } else { c("rule") })
        .hover(|s| s.border_color(if is_on { c("accent") } else { c("dim") }))
        .child(knob)
}

/// Renders the 3-section Notifications & Push Diagnostics page in GPUI Settings.
pub fn render_page(cx: &mut Context<Backplane>, light: bool) -> Vec<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    let snap = STATE.lock().unwrap().clone();
    let st = snap.status.as_ref();
    let settings = st.map(|s| &s.settings);
    let now = now_s();
    let mut out: Vec<AnyElement> = Vec::new();

    if !snap.load_error.is_empty() {
        out.push(
            div()
                .w_full()
                .p(px(10.))
                .mb(px(8.))
                .border_1()
                .border_color(c("bad"))
                .bg(c("panel"))
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(8.))
                .child(div().text_size(tpx(12.)).text_color(c("text")).child(t("push.ui.load.failed")))
                .child(
                    chip(light, "notify-retry".into(), t("push.ui.retry"), false).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            request_status(&this.tx);
                            cx.notify();
                        }),
                    ),
                )
                .into_any_element(),
        );
    }

    // 1. What to notify me about
    out.push(
        div()
            .w_full()
            .pt(px(2.))
            .pb(px(6.))
            .text_size(tpx(10.5))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(c("dim"))
            .child(t("push.ui.sec.categories").to_uppercase())
            .into_any_element(),
    );

    let all_off = st.map_or(false, |s| s.all_off);
    if all_off {
        out.push(
            div()
                .w_full()
                .p(px(10.))
                .mb(px(8.))
                .border_1()
                .border_color(c("warn"))
                .bg(c("panel"))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().text_size(tpx(12.5)).text_color(c("text")).child(t("push.ui.all.off.title")))
                .child(div().text_size(tpx(11.5)).text_color(c("dim")).child(t("push.ui.all.off.note")))
                .into_any_element(),
        );
    }

    let empty_map = HashMap::new();
    let smap = settings.unwrap_or(&empty_map);
    let mut cat_card = div().w_full().bg(c("panel")).border_1().border_color(c("line")).flex().flex_col();
    let cat_len = CATEGORIES.len();
    for (idx, cat) in CATEGORIES.iter().enumerate() {
        let on = is_category_on(smap, cat);
        let next_val = if on { "off" } else { "on" };
        let act_val = format!("{}={next_val}", cat.key);
        let k_str = cat.key.to_string();
        let next_owned = next_val.to_string();
        let mut row = div()
            .w_full()
            .px(px(16.))
            .py(px(12.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(div().text_size(tpx(13.)).font_weight(gpui::FontWeight::MEDIUM).text_color(c("text")).child(t(cat.title_key)))
                    .child(div().text_size(tpx(12.)).text_color(c("dim")).child(t(cat.note_key))),
            )
            .child(
                switch_el(light, format!("cat-sw-{}", cat.key), on).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(s) = STATE.lock().unwrap().status.as_mut() {
                            s.settings.insert(k_str.clone(), next_owned.clone());
                            s.all_off = are_all_off(&s.settings);
                        }
                        send_act(&this.tx, "setting", &act_val);
                        cx.notify();
                    }),
                ),
            );
        if idx + 1 < cat_len {
            row = row.border_b_1().border_color(c("line"));
        }
        cat_card = cat_card.child(row);
    }
    out.push(cat_card.into_any_element());

    // 2. While I'm active on desktop or web
    out.push(section_head(light, t("push.ui.sec.active"), None));

    let cur_timeout = normalize_timeout(st.map_or(60, |s| s.timeout_s));
    let timeout_note = if cur_timeout == "0" {
        t("push.ui.timeout.off.note")
    } else {
        t("push.ui.timeout.note")
    };
    let mut presets_row = div().flex().flex_wrap().max_w_full().items_center().bg(c("bg")).border_1().border_color(c("line"));
    for (pidx, (val, lbl_key)) in TIMEOUT_PRESETS.iter().enumerate() {
        let active = *val == cur_timeout;
        let act_val = format!("notify.desk.timeout.s={val}");
        let v_num: u64 = val.parse().unwrap_or(0);
        let v_owned = val.to_string();
        let mut seg = div()
            .id(gpui::SharedString::from(format!("notify-timeout-{val}")))
            .px(px(12.))
            .py(px(5.))
            .text_size(tpx(12.))
            .cursor_pointer()
            .child(t(lbl_key));
        if pidx > 0 {
            seg = seg.border_l_1().border_color(c("line"));
        }
        seg = if active {
            seg.bg(c("accent")).text_color(c("on-accent")).font_weight(gpui::FontWeight::SEMIBOLD)
        } else {
            seg.text_color(c("dim")).hover(|s| s.bg(c("raise")).text_color(c("text")))
        };
        presets_row = presets_row.child(seg.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                if let Some(s) = STATE.lock().unwrap().status.as_mut() {
                    s.timeout_s = v_num;
                    s.settings.insert("notify.desk.timeout.s".into(), v_owned.clone());
                }
                send_act(&this.tx, "setting", &act_val);
                cx.notify();
            }),
        ));
    }
    let mut active_card = div()
        .w_full()
        .bg(c("panel"))
        .border_1()
        .border_color(c("line"))
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .px(px(16.))
                .py(px(12.))
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap(px(16.))
                .child(
                    div()
                        .flex_grow()
                        .flex_shrink()
                        .flex_basis(tpx(200.))
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(div().text_size(tpx(13.)).font_weight(gpui::FontWeight::MEDIUM).text_color(c("text")).child(t("push.ui.timeout.label")))
                        .child(div().text_size(tpx(12.)).text_color(c("dim")).child(timeout_note)),
                )
                .child(div().max_w_full().child(presets_row)),
        );

    if let Some(s) = st {
        let kind = s
            .active_sessions
            .iter()
            .find(|a| a.active)
            .or_else(|| s.active_sessions.first())
            .map(|a| a.kind.as_str())
            .unwrap_or("desktop");
        let kind_word = if kind == "web" { t("push.ui.kind.web") } else { t("push.ui.kind.desktop") };
        let timeout_lbl = TIMEOUT_PRESETS
            .iter()
            .find(|(v, _)| *v == cur_timeout)
            .map(|(_, k)| t(k))
            .unwrap_or_else(|| format!("{cur_timeout}s"));
        let mut line = if s.any_active && cur_timeout != "0" {
            tf("push.ui.active.now", &[("kind", kind_word.into()), ("timeout", timeout_lbl.into())])
        } else {
            t("push.ui.active.none")
        };
        if s.deferred_count > 0 {
            line.push(' ');
            if let Some(in_s) = s.next_deferred_in_s.filter(|&v| v > 0) {
                line.push_str(&tf(
                    "push.ui.active.deferred.in",
                    &[("count", s.deferred_count.into()), ("in", format_countdown(in_s).into())],
                ));
            } else {
                line.push_str(&tf("push.ui.active.deferred", &[("count", s.deferred_count.into())]));
            }
        }
        active_card = active_card.child(
            div()
                .w_full()
                .px(px(16.))
                .py(px(9.))
                .border_t_1()
                .border_color(c("line"))
                .bg(c("bg"))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().size(px(6.)).bg(if s.any_active { c("ok") } else { c("faint") }))
                .child(div().text_size(tpx(11.5)).text_color(c("dim")).child(line)),
        );
    }
    out.push(active_card.into_any_element());

    // 3. Devices & delivery
    let transport_pill = st.map(|s| {
        let bad = s.transport == "unconfigured";
        div()
            .px(px(6.))
            .py(px(1.))
            .border_1()
            .border_color(if bad { c("warn") } else { c("ok") })
            .text_size(tpx(10.5))
            .text_color(if bad { c("warn") } else { c("ok") })
            .child(t(transport_key_for(&s.transport)))
            .into_any_element()
    });
    out.push(section_head(light, t("push.ui.sec.devices"), transport_pill));

    if st.is_some_and(|s| s.transport == "unconfigured") {
        out.push(
            div()
                .w_full()
                .p(px(9.))
                .mb(px(8.))
                .border_1()
                .border_color(c("warn"))
                .bg(c("panel"))
                .text_size(tpx(11.5))
                .text_color(c("dim"))
                .child(t("push.ui.err.apnsunconfigured"))
                .into_any_element(),
        );
    }

    let devices = st.map(|s| s.devices.as_slice()).unwrap_or(&[]);
    if devices.is_empty() {
        out.push(
            div()
                .w_full()
                .p(px(10.))
                .mb(px(8.))
                .border_1()
                .border_color(c("rule"))
                .bg(c("panel"))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().text_size(tpx(12.5)).text_color(c("text")).child(t("push.ui.devices.empty.title")))
                .child(div().text_size(tpx(11.5)).text_color(c("dim")).child(t("push.ui.devices.empty.note")))
                .into_any_element(),
        );
    } else {
        for dev in devices {
            let has_err = dev.last_status == "error" || dev.last_status == "dead" || !dev.last_raw_code.is_empty();
            let display_name = display_device_name(&dev.name);
            let plat_lbl = if dev.platform == "android" { t("push.ui.platform.android") } else { t("push.ui.platform.ios") };
            let env_lbl = t(env_key_for(&dev.env));
            let reg_time = format_relative_time(dev.registered_at, now);
            let last_str = if dev.last_at > 0 {
                tf(
                    "push.ui.device.last.push",
                    &[
                        ("status", t(status_key_for(&dev.last_status)).into()),
                        ("time", format_relative_time(dev.last_at, now).into()),
                    ],
                )
            } else {
                t("push.ui.device.last.none")
            };
            let mut meta_line = format!(
                "{} · {}",
                tf("push.ui.device.registered", &[("time", reg_time.into())]),
                last_str
            );
            if dev.mute {
                meta_line.push_str(" · ");
                meta_line.push_str(&t("push.ui.device.muted"));
            }
            let mute_lbl = if dev.mute { t("push.ui.device.unmute.btn") } else { t("push.ui.device.mute.btn") };
            let mute_val = format!("{}={}", dev.handle, if dev.mute { "off" } else { "on" });
            let mut card = div()
                .w_full()
                .p(px(10.))
                .mb(px(6.))
                .border_1()
                .border_color(if has_err { c("bad") } else { c("rule") })
                .bg(c("panel"))
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_start()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(div().text_size(tpx(12.5)).text_color(c("text")).child(display_name))
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(4.))
                                        .child(
                                            div()
                                                .px(px(5.))
                                                .py(px(1.))
                                                .border_1()
                                                .border_color(c("rule"))
                                                .text_size(tpx(10.5))
                                                .text_color(c("dim"))
                                                .child(plat_lbl),
                                        )
                                        .child(
                                            div()
                                                .px(px(5.))
                                                .py(px(1.))
                                                .border_1()
                                                .border_color(if dev.env == "sandbox" { c("warn") } else { c("rule") })
                                                .text_size(tpx(10.5))
                                                .text_color(if dev.env == "sandbox" { c("warn") } else { c("dim") })
                                                .child(env_lbl),
                                        ),
                                ),
                        )
                        .child(
                            chip(light, format!("notify-mute-{}", dev.handle), mute_lbl, false).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    send_act(&this.tx, "notify-mute", &mute_val);
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .child(div().text_size(tpx(11.)).text_color(c("dim")).child(meta_line));

            if has_err {
                let err_key = error_key_for_raw_code(&dev.last_raw_code);
                let mut err_box = div()
                    .w_full()
                    .p(px(7.))
                    .border_l_2()
                    .border_color(c("bad"))
                    .bg(c("bg"))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_size(tpx(11.5)).text_color(c("text")).child(t(err_key)));
                if !dev.last_raw_code.is_empty() {
                    err_box = err_box.child(
                        div()
                            .text_size(tpx(10.5))
                            .text_color(c("dim"))
                            .child(tf("push.ui.err.code", &[("code", dev.last_raw_code.clone().into())])),
                    );
                }
                card = card.child(err_box);
            }
            out.push(card.into_any_element());
        }
    }

    // Test push button + result
    let can_test = !snap.test_busy && !devices.is_empty();
    let btn_lbl = if snap.test_busy { t("push.ui.test.sending") } else { t("push.ui.test.btn") };
    let mut test_bar = div().w_full().mt(px(4.)).flex().flex_wrap().items_center().gap(px(8.));
    let test_btn = div()
        .id("notify-test-push-btn")
        .px(px(10.))
        .py(px(5.))
        .border_1()
        .border_color(if can_test { c("accent") } else { c("rule") })
        .bg(if can_test { c("accent") } else { c("panel") })
        .text_size(tpx(12.))
        .text_color(if can_test { c("on-accent") } else { c("dim") })
        .child(btn_lbl);
    let test_btn = if can_test {
        test_btn
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    send_test(&this.tx, false);
                    cx.notify();
                }),
            )
            .into_any_element()
    } else {
        test_btn.into_any_element()
    };
    test_bar = test_bar.child(test_btn);
    if devices.is_empty() {
        test_bar = test_bar.child(
            div()
                .text_size(tpx(11.5))
                .text_color(c("dim"))
                .child(t("push.ui.test.disabled.nodevices")),
        );
    }
    out.push(test_bar.into_any_element());

    if !snap.test_error.is_empty() {
        out.push(
            div()
                .w_full()
                .mt(px(6.))
                .p(px(8.))
                .border_1()
                .border_color(c("bad"))
                .bg(c("panel"))
                .text_size(tpx(11.5))
                .text_color(c("text"))
                .child(snap.test_error)
                .into_any_element(),
        );
    } else if let Some(res) = &snap.test_result {
        let tone = if res.suppressed {
            c("warn")
        } else if res.failed > 0 {
            c("bad")
        } else {
            c("ok")
        };
        let mut rbox = div()
            .w_full()
            .mt(px(6.))
            .p(px(8.))
            .border_1()
            .border_color(tone)
            .bg(c("panel"))
            .flex()
            .flex_col()
            .gap(px(4.));
        if res.suppressed {
            let sup_msg = reason_key_for(&res.reason_code)
                .map(t)
                .unwrap_or_else(|| t("push.ui.test.suppressed"));
            rbox = rbox
                .child(div().text_size(tpx(11.5)).text_color(c("text")).child(sup_msg))
                .child(
                    chip(light, "notify-test-anyway".into(), t("push.ui.test.anyway"), true).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            send_test(&this.tx, true);
                            cx.notify();
                        }),
                    ),
                );
        } else {
            let summary = if res.sent > 0 && res.failed > 0 {
                tf("push.ui.test.mixed", &[("sent", res.sent.into()), ("failed", res.failed.into())])
            } else if res.failed > 0 {
                tf("push.ui.test.failed", &[("count", res.failed.into())])
            } else {
                tf("push.ui.test.sent", &[("count", res.sent.into())])
            };
            rbox = rbox.child(div().text_size(tpx(12.)).text_color(c("text")).child(summary));
            for r in &res.results {
                let dname = display_device_name(&r.name);
                let mut line = format!("{dname}: {}", t(status_key_for(&r.status))); // i18n-ok: device name + translated status
                if !r.raw_code.is_empty() {
                    line.push_str(&format!(
                        " — {} ({})",
                        t(error_key_for_raw_code(&r.raw_code)),
                        tf("push.ui.err.code", &[("code", r.raw_code.clone().into())])
                    ));
                }
                rbox = rbox.child(div().text_size(tpx(11.)).text_color(c("dim")).child(line));
            }
        }
        out.push(rbox.into_any_element());
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_defaults_and_all_off_match_contract() {
        let empty = HashMap::new();
        assert!(is_category_on(&empty, &CATEGORIES[0])); // notify.needs ON
        assert!(is_category_on(&empty, &CATEGORIES[1])); // notify.mailroom ON
        assert!(!is_category_on(&empty, &CATEGORIES[2])); // notify.turns OFF
        assert!(is_category_on(&empty, &CATEGORIES[3])); // notify.swarm ON
        assert!(is_category_on(&empty, &CATEGORIES[4])); // notify.system ON
        assert!(is_category_on(&empty, &CATEGORIES[5])); // notify.reminders ON
        assert!(!are_all_off(&empty));

        let mut off = HashMap::new();
        for c in CATEGORIES {
            off.insert(c.key.to_string(), "off".to_string());
        }
        assert!(are_all_off(&off));
    }

    #[test]
    fn closed_raw_codes_map_to_catalog_keys() {
        let codes = [
            "BadDeviceToken",
            "Unregistered",
            "DeviceTokenNotForTopic",
            "InvalidProviderToken",
            "ExpiredProviderToken",
            "TopicDisallowed",
            "BadTopic",
            "ApnsUnconfigured",
            "TooManyRequests",
            "BadCollapseId",
            "EnterpriseAuthExpired",
            "EnterpriseRateLimited",
            "EnterpriseDeliveryFailed",
            "NetworkError",
        ];
        for c in codes {
            let k = error_key_for_raw_code(c);
            assert_ne!(k, "push.ui.err.unknown", "missing mapping for {c}");
            assert_ne!(t(k).as_str(), k, "key {k} missing from catalog");
        }
    }

    #[test]
    fn parse_status_and_test_payloads() {
        let st = parse_status(&json!({
            "transport": "enterprise",
            "timeout_s": 120,
            "all_off": false,
            "deferred_count": 2,
            "next_deferred_in_s": 40,
            "any_active": true,
            "active_sessions": [{"kind": "web", "focused": true, "active": true, "idle_s": 4}],
            "settings": {"notify.needs": "on", "notify.turns": "off"},
            "devices": [{
                "handle": "abc123456789",
                "name": "Alex's Very Long iPhone 16 Pro Max Development Test Device Name",
                "platform": "ios",
                "env": "sandbox",
                "mute": false,
                "registered_at": 1000,
                "last_status": "error",
                "last_raw_code": "BadDeviceToken",
                "last_at": 1050
            }]
        }));
        assert_eq!(st.transport, "enterprise");
        assert_eq!(st.timeout_s, 120);
        assert_eq!(st.deferred_count, 2);
        assert_eq!(st.next_deferred_in_s, Some(40));
        assert_eq!(st.devices.len(), 1);
        assert_eq!(st.devices[0].env, "sandbox");
        assert_eq!(normalize_timeout(0), "0");
        assert_eq!(normalize_timeout(60), "60");
        assert_eq!(reason_key_for("suppressed_active_session"), Some("push.ui.reason.active"));
        assert_eq!(reason_key_for("suppressed_viewing_thread"), Some("push.ui.reason.viewing"));
        assert_eq!(reason_key_for("suppressed_category_off"), Some("push.ui.reason.catoff"));
        assert_eq!(reason_key_for("deferred_active_session"), Some("push.ui.reason.deferred"));

        let tr = parse_test(&json!({"status": "suppressed", "suppressed": true, "reason_code": "suppressed_active_session", "sent": 0, "failed": 0, "results": []}));
        assert!(tr.suppressed);
        assert_eq!(tr.status, "suppressed");
        assert_eq!(tr.reason_code, "suppressed_active_session");
    }
}
