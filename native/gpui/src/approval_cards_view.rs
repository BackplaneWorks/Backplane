//! GPUI desktop views for cross-machine approval cards (`approval.cards.get` / `approval.cards.act`)
//! and the Settings -> Permissions grants list (`approval.grants.get` / `approval.grants.revoke`).

use crate::{
    bot_tasks_view::{format_datetime_ms, keyed_line},
    hub::Command,
    i18n, scale,
    screens::settings::Secret,
    theme, Backplane,
};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::HashMap};

thread_local! {
    static LIVE_GRANTS: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
    static ARMED_REVOKE: RefCell<Option<(String, std::time::Instant)>> = const { RefCell::new(None) };
    static LIVE_CARDS: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
    static STALE_BANNER: RefCell<bool> = const { RefCell::new(false) };
    /// What the hub said when it refused a press, by what was pressed (`card:<id>`, `grant:<id>`, `task:<id>`, `push:<action>`; `grant:` is the list itself).
    static REFUSED: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

/// A refusal is kept for the place that was pressed (`kind`, and the request's `key`): true when `v` is one.
pub fn keep_refusal(kind: &str, key: &str, v: &Value) -> bool {
    if v["ok"] != false || !v["error"].is_string() {
        return false;
    }
    let words = i18n::tf("gpui.hub.refused.it", &[("why", i18n::trs(v["error"].as_str().unwrap_or("")).into())]);
    let at = format!("{kind}:{}", v["asked"][key].as_str().unwrap_or(""));
    REFUSED.with(|r| r.borrow_mut().insert(at, words));
    true
}
/// Pressed again (or answered): what was said there before goes.
pub fn clear_refusal(at: &str) { REFUSED.with(|r| r.borrow_mut().remove(at)); }
pub(crate) fn refusal_at(at: &str) -> Option<String> { REFUSED.with(|r| r.borrow().get(at).cloned()) }
/// The hub's refusal, under what was pressed.
pub fn refusal_line(light: bool, at: &str) -> Option<Div> {
    refusal_at(at).map(|w| div().text_size(scale::tpx(12.)).text_color(theme::color(light, "bad")).child(w))
}

pub fn fetch_cards_cmd() -> Command {
    Command::Rpc("approval.cards.get".into(), Secret(json!({})), "approval-cards")
}

pub fn set_cards_data(v: &Value) {
    let list = v
        .get("cards")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    LIVE_CARDS.with(|c| *c.borrow_mut() = list);
}

/// True when the hub refused: the card stays, with its words.
pub fn apply_decide_reply(v: &Value) -> bool {
    if keep_refusal("card", "id", v) {
        return true;
    }
    if v.get("stale").and_then(Value::as_bool) == Some(true) {
        STALE_BANNER.with(|s| *s.borrow_mut() = true);
        if let Some(cards) = v.get("cards").and_then(Value::as_array) {
            LIVE_CARDS.with(|c| *c.borrow_mut() = cards.clone());
        }
    } else {
        STALE_BANNER.with(|s| *s.borrow_mut() = false);
    }
    false
}

pub fn take_stale_banner() -> bool {
    STALE_BANNER.with(|s| *s.borrow())
}

pub fn clear_stale_banner() {
    STALE_BANNER.with(|s| *s.borrow_mut() = false);
}

/// Update the live Settings › Permissions grants cache from `approval.grants.get` / `approval.grants.revoke`.
pub fn set_grants_data(v: &Value) {
    // refused: the list stays as it is
    if keep_refusal("grant", "id", v) {
        return;
    }
    clear_refusal("grant:");
    let list = v
        .get("grants")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    LIVE_GRANTS.with(|g| *g.borrow_mut() = list);
    ARMED_REVOKE.with(|a| *a.borrow_mut() = None);
}

/// Request fresh grants from the hub (`approval.grants.get`).
pub fn fetch_grants_cmd() -> Command {
    Command::Rpc("approval.grants.get".into(), Secret(json!({})), "approval-grants")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalScopeModel {
    pub scope: String,
    pub label: String,
    pub presets: Vec<(u64, i64)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalCardModel {
    pub approval_id: String,
    pub status: String,
    pub prompt: String,
    pub expiry: Option<String>,
    pub outcome: Option<String>,
    pub tone: String,
    pub scopes: Vec<ApprovalScopeModel>,
    pub can_deny: bool,
    pub project_name: Option<String>,
}

pub fn approval_card_model(v: &Value) -> Option<ApprovalCardModel> {
    let label_key = v["label_key"].as_str()?;
    let prompt = keyed_line(label_key, v.get("args"), true)?;
    let status = v["status"].as_str().unwrap_or("pending").to_string();
    let expiry = v["expiry_label_key"]
        .as_str()
        .and_then(|k| keyed_line(k, v.get("expiry_args"), true));
    let outcome = v["outcome_label_key"]
        .as_str()
        .and_then(|k| keyed_line(k, v.get("outcome_args"), true));
    let mut scopes = Vec::new();
    let mut project_name = None;
    for s in v["scopes"].as_array().into_iter().flatten() {
        let Some(scope) = s["scope"].as_str() else { continue };
        let Some(lbl_key) = s["label_key"].as_str() else { continue };
        let Some(label) = keyed_line(lbl_key, s.get("args"), true) else { continue };
        if scope == "this_project" {
            project_name = s["args"]
                .as_array()
                .and_then(|arr| arr.iter().find(|a| a["k"] == "project"))
                .and_then(|a| a["v"].as_str())
                .map(String::from);
        }
        let presets = s["presets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| Some((p["hours"].as_u64()?, p["until_ms"].as_i64()?)))
            .collect();
        scopes.push(ApprovalScopeModel {
            scope: scope.to_string(),
            label,
            presets,
        });
    }
    let can_deny = v["allowed_actions"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|a| a["id"] == "deny");

    Some(ApprovalCardModel {
        approval_id: v["approval_id"].as_str().unwrap_or("").to_string(),
        status,
        prompt,
        expiry,
        outcome,
        tone: v["tone"].as_str().unwrap_or("neutral").to_string(),
        scopes,
        can_deny,
        project_name,
    })
}

pub fn allow_button_label(
    model: &ApprovalCardModel,
    selected_scope: &str,
    until_ms: Option<i64>,
) -> Option<String> {
    match selected_scope {
        "once" => keyed_line("approval.action.allow.once", None, true),
        "session" => keyed_line("approval.action.allow.session", None, true),
        "until_time" => {
            let ms = until_ms?;
            keyed_line(
                "approval.action.allow.until",
                Some(&json!([{"k": "until", "v": ms, "as": "datetime"}])),
                true,
            )
        }
        "this_project" => {
            let proj = model.project_name.as_deref()?;
            keyed_line(
                "approval.action.allow.project",
                Some(&json!([{"k": "project", "v": proj}])),
                true,
            )
        }
        _ => None,
    }
}

pub fn approval_decide_cmd(id: &str, scope: &str, until_ms: Option<i64>, deny: bool) -> Command {
    let mut body = json!({
        "id": id,
        "scope": scope,
        "deny": deny,
    });
    if let Some(ms) = until_ms {
        body["until_ms"] = json!(ms);
    }
    Command::Rpc("approval.cards.act".into(), Secret(body), "approval-decide")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantRowModel {
    pub id: String,
    pub tool: String,
    pub scope_title: String,
    pub project_name: Option<String>,
    pub status: String,
    pub meta_line: String,
    pub can_revoke: bool,
}

pub fn grant_row_model(v: &Value) -> Option<GrantRowModel> {
    let id = v["id"].as_str()?.to_string();
    let tool = v["tool"].as_str()?.to_string();
    let scope = v["scope"].as_str().unwrap_or("until_time");
    let status = v["status"].as_str().unwrap_or("active").to_string();
    let project_name = v["project_name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(String::from);
    let thread_title = v["thread_title"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(String::from);
    let scope_title = if scope == "this_project" {
        let proj = project_name.as_deref().unwrap_or("this project"); // i18n-ok: fallback for inline en/es/ja scope
        match i18n::active_lang() {
            i18n::Lang::Ja => format!("{proj} の {tool} をすべて許可"), // i18n-ok: inline ja grant scope
            i18n::Lang::Es => format!("Todo {tool} en {proj}"), // i18n-ok: inline es grant scope
            i18n::Lang::En => format!("All {tool} in {proj}"), // i18n-ok: inline en grant scope
        }
    } else {
        match (thread_title.as_deref(), project_name.as_deref(), i18n::active_lang()) {
            (Some(th), Some(proj), i18n::Lang::Ja) => format!("スレッド「{th}」({proj}) の {tool} をすべて許可"), // i18n-ok: inline ja grant scope
            (Some(th), None, i18n::Lang::Ja) => format!("スレッド「{th}」の {tool} をすべて許可"), // i18n-ok: inline ja grant scope
            (None, Some(proj), i18n::Lang::Ja) => format!("このスレッド ({proj}) の {tool} をすべて許可"), // i18n-ok: inline ja grant scope
            (None, None, i18n::Lang::Ja) => format!("このスレッドの {tool} をすべて許可"), // i18n-ok: inline ja grant scope
            (Some(th), Some(proj), i18n::Lang::Es) => format!("Todo {tool} en el hilo {th} ({proj})"), // i18n-ok: inline es grant scope
            (Some(th), None, i18n::Lang::Es) => format!("Todo {tool} en el hilo {th}"), // i18n-ok: inline es grant scope
            (None, Some(proj), i18n::Lang::Es) => format!("Todo {tool} en este hilo ({proj})"), // i18n-ok: inline es grant scope
            (None, None, i18n::Lang::Es) => format!("Todo {tool} en este hilo"), // i18n-ok: inline es grant scope
            (Some(th), Some(proj), i18n::Lang::En) => format!("All {tool} in thread {th} ({proj})"), // i18n-ok: inline en grant scope
            (Some(th), None, i18n::Lang::En) => format!("All {tool} in thread {th}"), // i18n-ok: inline en grant scope
            (None, Some(proj), i18n::Lang::En) => format!("All {tool} in this thread ({proj})"), // i18n-ok: inline en grant scope
            (None, None, i18n::Lang::En) => format!("All {tool} in this thread"), // i18n-ok: inline en grant scope
        }
    };
    let created = v["created_at_ms"]
        .as_i64()
        .map(format_datetime_ms)
        .unwrap_or_default();
    let until_revoked = v["until_revoked"].as_bool().unwrap_or(false);
    let (granted_lbl, until_lbl, exp_lbl, expired_lbl, rev_lbl) = match i18n::active_lang() {
        i18n::Lang::Ja => ("許可", "取り消すまで有効", "期限", "期限切れ", "取消日時"), // i18n-ok: inline ja grant meta
        i18n::Lang::Es => ("Concedido", "Hasta revocar", "Caduca", "Caducó", "Revocado"), // i18n-ok: inline es grant meta
        i18n::Lang::En => ("Granted", "Until revoked", "Expires", "Expired", "Revoked"), // i18n-ok: inline en grant meta
    };
    let tail = if status == "revoked" {
        v["revoked_at_ms"]
            .as_i64()
            .map(|ms| format!("{rev_lbl} {}", format_datetime_ms(ms))) // i18n-ok: localized label + date
            .unwrap_or_else(|| rev_lbl.to_string())
    } else if status == "expired" {
        v["expires_at_ms"]
            .as_i64()
            .map(|ms| format!("{expired_lbl} {}", format_datetime_ms(ms))) // i18n-ok: localized label + date
            .unwrap_or_else(|| expired_lbl.to_string())
    } else if until_revoked || v["expires_at_ms"].is_null() {
        until_lbl.to_string()
    } else {
        v["expires_at_ms"]
            .as_i64()
            .map(|ms| format!("{exp_lbl} {}", format_datetime_ms(ms))) // i18n-ok: localized label + date
            .unwrap_or_else(|| until_lbl.to_string())
    };
    let meta_line = format!("{granted_lbl} {created} · {tail}"); // i18n-ok: composed localized meta line
    Some(GrantRowModel {
        id,
        tool,
        scope_title,
        project_name,
        status: status.clone(),
        meta_line,
        can_revoke: status == "active",
    })
}

/// Render a cross-machine approval card in GPUI using the existing ask card square-corner chrome.
#[allow(dead_code)]
pub fn render_approval_card(
    cx: &mut Context<Backplane>,
    light: bool,
    card: &Value,
    selected_scope: &str,
    selected_until_ms: Option<i64>,
) -> Option<Div> {
    let m = approval_card_model(card)?;
    let c = |n: &str| theme::color(light, n);
    let mut box_el = div()
        .flex()
        .flex_col()
        .gap_2()
        .px_3()
        .py_2()
        .border_1()
        .border_color(c("line"))
        .bg(c("panel"))
        .child(
            div()
                .text_size(scale::tpx(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c("text"))
                .child(m.prompt.clone()),
        );

    if let Some(exp) = &m.expiry {
        box_el = box_el.child(
            div()
                .text_size(scale::tpx(11.5))
                .text_color(c("dim"))
                .child(exp.clone()),
        );
    }

    if let Some(out) = &m.outcome {
        box_el = box_el.child(
            div()
                .px_2()
                .py(px(2.))
                .border_1()
                .border_color(c("line"))
                .bg(c("raise"))
                .text_size(scale::tpx(12.))
                .text_color(c("text"))
                .child(out.clone()),
        );
    }

    if m.status == "pending" && !m.scopes.is_empty() {
        let mut actions = div().flex().flex_wrap().items_center().gap_2();
        if let Some(allow_lbl) = allow_button_label(&m, selected_scope, selected_until_ms) {
            let id = m.approval_id.clone();
            let scope = selected_scope.to_string();
            actions = actions.child(
                div()
                    .id(SharedString::from(format!("appr-allow-{id}")))
                    .px_3()
                    .py_1()
                    .bg(c("accent"))
                    .border_1()
                    .border_color(c("accent"))
                    .text_size(scale::tpx(12.))
                    .text_color(c("on-accent"))
                    .cursor_pointer()
                    .child(allow_lbl)
                    .on_click(cx.listener(move |this, _, _, _| {
                        let _ = this.tx.try_send(approval_decide_cmd(
                            &id,
                            &scope,
                            selected_until_ms,
                            false,
                        ));
                    })),
            );
        }
        if m.can_deny {
            if let Some(deny_lbl) = keyed_line("approval.action.deny", None, true) {
                let id = m.approval_id.clone();
                actions = actions.child(
                    div()
                        .id(SharedString::from(format!("appr-deny-{id}")))
                        .px_3()
                        .py_1()
                        .bg(c("raise"))
                        .border_1()
                        .border_color(c("bad"))
                        .text_size(scale::tpx(12.))
                        .text_color(c("bad"))
                        .cursor_pointer()
                        .child(deny_lbl)
                        .on_click(cx.listener(move |this, _, _, _| {
                            let _ = this.tx.try_send(approval_decide_cmd(&id, "once", None, true));
                        })),
                );
            }
        }
        box_el = box_el.child(actions);
    }

    Some(box_el)
}

/// Format a UTC millisecond timestamp as a short calendar date ("Dec 12", "12 dic", "12月12日")
/// so duration presets read naturally ("for 7 days (until Dec 12)") without date arithmetic.
pub fn format_short_date_ms(ms: i64, lang: &str) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as usize;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as usize;
    match lang {
        "ja" => format!("{m}月{d}日"),
        "es" => {
            const ES: [&str; 12] = [
                "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic",
            ];
            format!("{d} {}", ES.get(m.saturating_sub(1)).copied().unwrap_or(""))
        }
        _ => {
            const EN: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec", // i18n-ok: English short month names
            ];
            format!("{} {d}", EN.get(m.saturating_sub(1)).copied().unwrap_or(""))
        }
    }
}

/// Extract the tool name from an approval card heading (e.g. `"Allow Bash?"` -> `"Bash"`).
pub fn tool_name_from_head(head: &str) -> String {
    let h = head.trim();
    if let Some(rest) = h.strip_prefix("Allow ") {
        let t = rest.trim_end_matches('?').trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    if let Some(rest) = h.strip_prefix("Run ") {
        let t = rest.trim_end_matches('?').trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    "tool".to_string()
}

pub fn session_button_label(tool: &str) -> String {
    match i18n::tag() {
        "es" => format!("Permitir todo {tool} en esta sesión"), // i18n-ok: inline es approval label
        "ja" => format!("セッション中は {tool} をすべて許可"), // i18n-ok: inline ja approval label
        _ => format!("Allow all {tool} for session"), // i18n-ok: inline en approval label
    }
}

pub fn longer_button_label(open: bool) -> String {
    let caret = if open { "▴" } else { "▾" };
    match i18n::tag() {
        "es" => format!("Permitir más tiempo {caret}"), // i18n-ok: inline es approval label
        "ja" => format!("期間指定で許可 {caret}"), // i18n-ok: inline ja approval label
        _ => format!("Allow longer {caret}"), // i18n-ok: inline en approval label
    }
}

fn duration_phrase(hours: u64, lang: &str) -> String {
    match (hours, lang) {
        (24, "es") => "24 horas".to_string(), // i18n-ok: inline es duration
        (24, "ja") => "24時間".to_string(), // i18n-ok: inline ja duration
        (24, _) => "24 hours".to_string(), // i18n-ok: inline en duration
        (h, "es") if h % 24 == 0 => format!("{} días", h / 24), // i18n-ok: inline es duration
        (h, "ja") if h % 24 == 0 => format!("{}日間", h / 24), // i18n-ok: inline ja duration
        (h, _) if h % 24 == 0 => format!("{} days", h / 24), // i18n-ok: inline en duration
        (h, "es") => format!("{h} horas"), // i18n-ok: inline es duration
        (h, "ja") => format!("{h}時間"), // i18n-ok: inline ja duration
        (h, _) => format!("{h} hours"), // i18n-ok: inline en duration
    }
}

pub fn longer_preset_label(tool: &str, hours: u64, until_ms: i64) -> String {
    let lang = i18n::tag();
    let dur = duration_phrase(hours, lang);
    let date = format_short_date_ms(until_ms, lang);
    match lang {
        "es" => format!("Permitir todo {tool} en este hilo durante {dur} (hasta {date})"), // i18n-ok: inline es preset
        "ja" => format!("このスレッドで {tool} を {dur} 許可（{date}まで）"), // i18n-ok: inline ja preset
        _ => format!("Allow all {tool} in this thread for {dur} (until {date})"), // i18n-ok: inline en preset
    }
}

pub fn longer_project_label(tool: &str, project: &str) -> String {
    match i18n::tag() {
        "es" => format!("Permitir todo {tool} en {project} hasta que lo revoque"), // i18n-ok: inline es project preset
        "ja" => format!("{project} で取り消すまで {tool} をすべて許可"), // i18n-ok: inline ja project preset
        _ => format!("Allow all {tool} in {project} until I revoke"), // i18n-ok: inline en project preset
    }
}

pub fn resolved_grant_notice(
    tool: &str,
    scope: &str,
    hours: Option<u64>,
    until_ms: Option<i64>,
    project: Option<&str>,
) -> String {
    let lang = i18n::tag();
    if scope == "this_project" {
        let proj = project.unwrap_or("this project"); // i18n-ok: fallback for inline grant notice
        return match lang {
            "es" => format!("Permitido todo {tool} en {proj} hasta que lo revoques"), // i18n-ok: inline es notice
            "ja" => format!("{proj} で取り消すまで {tool} をすべて許可しました"), // i18n-ok: inline ja notice
            _ => format!("Allowed all {tool} in {proj} until you revoke"), // i18n-ok: inline en notice
        };
    }
    let dur = duration_phrase(hours.unwrap_or(168), lang);
    let date = until_ms
        .map(|ms| format_short_date_ms(ms, lang))
        .unwrap_or_default();
    match lang {
        "es" => format!("Permitido todo {tool} en este hilo durante {dur} (hasta {date})"), // i18n-ok: inline es notice
        "ja" => format!("このスレッドで {tool} を {dur} 許可しました（{date}まで）"), // i18n-ok: inline ja notice
        _ => format!("Allowed all {tool} in this thread for {dur} (until {date})"), // i18n-ok: inline en notice
    }
}

pub fn change_link_label() -> &'static str {
    match i18n::tag() {
        "es" => "Cambiar", // i18n-ok: inline es link label
        "ja" => "変更", // i18n-ok: inline ja link label
        _ => "Change", // i18n-ok: inline en link label
    }
}

/// Render the live Settings › Permissions grants list in GPUI with two-press Revoke confirmation.
pub fn render_permissions_page(cx: &mut Context<Backplane>, light: bool) -> Vec<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    let grants = LIVE_GRANTS.with(|g| g.borrow().clone());
    let armed = ARMED_REVOKE.with(|a| a.borrow().clone());
    let mut out: Vec<AnyElement> = Vec::new();
    out.extend(refusal_line(light, "grant:").map(|d| d.into_any_element()));
    if grants.is_empty() && out.is_empty() {
        let empty = keyed_line("permissions.grants.empty", None, true).unwrap_or_else(|| {
            match i18n::tag() {
                "es" => "No hay permisos activos.", // i18n-ok: fallback for catalog key
                "ja" => "有効な許可はありません。", // i18n-ok: fallback for catalog key
                _ => "No active permission grants.", // i18n-ok: fallback for catalog key
            }
            .to_string()
        });
        out.push(
            div()
                .py_4()
                .text_size(scale::tpx(12.))
                .text_color(c("dim"))
                .child(empty)
                .into_any_element(),
        );
        return out;
    }
    for (idx, g) in grants.iter().enumerate() {
        let Some(m) = grant_row_model(g) else {
            continue;
        };
        let is_armed = armed.as_ref().is_some_and(|(id, _)| id == &m.id);
        let title = m.scope_title.clone();
        let mut row = div()
            .id(SharedString::from(format!("perm-grant-{idx}")))
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .py_3()
            .border_b_1()
            .border_color(c("line"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(scale::tpx(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c("text"))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(scale::tpx(11.))
                            .text_color(c("dim"))
                            .child(m.meta_line),
                    )
                    .children(refusal_line(light, &format!("grant:{}", m.id))),
            );
        if m.can_revoke {
            let gid = m.id.clone();
            let btn_lbl = if is_armed {
                keyed_line("permissions.grants.revoke.confirm", None, true).unwrap_or_else(|| {
                    match i18n::tag() {
                        "es" => "Revocar: pulsa otra vez", // i18n-ok: fallback for catalog key
                        "ja" => "もう一度押して取り消す", // i18n-ok: fallback for catalog key
                        _ => "Revoke: press again", // i18n-ok: fallback for catalog key
                    }
                    .to_string()
                })
            } else {
                keyed_line("permissions.grants.revoke", None, true).unwrap_or_else(|| {
                    match i18n::tag() {
                        "es" => "Revocar", // i18n-ok: fallback for catalog key
                        "ja" => "取り消す", // i18n-ok: fallback for catalog key
                        _ => "Revoke", // i18n-ok: fallback for catalog key
                    }
                    .to_string()
                })
            };
            let rect_name = format!("perm-revoke:{idx}");
            let mut btn = div()
                .id(SharedString::from(format!("perm-revoke-btn-{idx}")))
                .px_3()
                .py_1()
                .border_1()
                .border_color(if is_armed { c("bad") } else { c("line") })
                .bg(if is_armed { c("panel") } else { c("raise") })
                .text_size(scale::tpx(12.))
                .text_color(if is_armed { c("bad") } else { c("text") })
                .cursor_pointer()
                .hover(|s| s.bg(c("panel")))
                .child(btn_lbl)
                .on_click(cx.listener(move |this, _, _, cx| {
                    press_revoke(this, &gid, cx);
                }));
            if crate::art::rects_on() {
                btn = btn.relative().child(crate::art::probe_rect(rect_name));
            }
            row = row.child(btn);
        }
        out.push(row.into_any_element());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        apply_decide_reply, clear_refusal, grant_row_model, i18n, refusal_at, set_grants_data, LIVE_GRANTS,
    };
    use serde_json::json;

    #[test]
    fn a_refused_press_is_said_where_it_was_made_and_takes_nothing_away() {
        use crate::hub::{asked_for, refusal_of};
        i18n::with_lang("en", || {
            let mut x = json!({"ok": false, "error": "That approval is not yours"});
            x["asked"] = asked_for("approval.cards.act", &json!({"id": "a1", "scope": "until_time"})).unwrap();
            assert!(apply_decide_reply(&refusal_of(&x)));
            assert!(refusal_at("card:a1").unwrap().ends_with("That approval is not yours"));
            assert_eq!(refusal_at("card:a2"), None);
            clear_refusal("card:a1");
            assert_eq!(refusal_at("card:a1"), None, "pressed again");
            assert!(!apply_decide_reply(&json!({"stale": false})));

            set_grants_data(&json!({"grants": [{"id": "g1"}]}));
            x["asked"] = asked_for("approval.grants.revoke", &json!({"id": "g1"})).unwrap();
            set_grants_data(&refusal_of(&x));
            assert_eq!(LIVE_GRANTS.with(|g| g.borrow().len()), 1, "a refused Revoke does not empty the list");
            assert!(refusal_at("grant:g1").is_some());
            // the list itself refused: said over it, never "no active grants"
            set_grants_data(&refusal_of(&json!({"ok": false, "error": "no"})));
            assert!(refusal_at("grant:").is_some());
            set_grants_data(&json!({"grants": []}));
            assert_eq!(refusal_at("grant:"), None);

            x["asked"] = asked_for("bot.tasks.act", &json!({"bot_id": "b", "action_id": "t1", "action": "cancel"})).unwrap();
            crate::bot_tasks_view::apply_task_act_reply(&refusal_of(&x));
            assert!(refusal_at("task:t1").is_some());
            assert!(crate::bot_tasks_view::live_tasks_snapshot().is_empty(), "a refusal is no task");
        });
    }

    #[test]
    fn grant_row_drops_until_revoked_once_revoked() {
        i18n::with_lang("en", || {
            let revoked = json!({
                "id": "pgr-1",
                "tool": "Bash",
                "project_name": "acme/psu",
                "status": "revoked",
                "created_at_ms": 1764900000000_i64,
                "until_revoked": true,
                "revoked_at_ms": 1765000000000_i64
            });
            let m = grant_row_model(&revoked).unwrap();
            assert!(!m.can_revoke);
            assert!(!m.meta_line.contains("Until revoked"));
            assert!(m.meta_line.contains("Revoked"));
        });
    }

}

fn press_revoke(this: &mut Backplane, gid: &str, cx: &mut Context<Backplane>) {
    let armed = ARMED_REVOKE.with(|a| a.borrow().as_ref().filter(|(id, _)| id == gid).map(|(_, at)| *at));
    if let Some(at) = armed {
        if crate::screens::confirm::early(at) { return }

        ARMED_REVOKE.with(|a| *a.borrow_mut() = None);
        clear_refusal(&format!("grant:{gid}"));
        let _ = this.tx.try_send(Command::Rpc(
            "approval.grants.revoke".into(),
            Secret(json!({"id": gid})),
            "approval-grant-revoke",
        ));
    } else {
        ARMED_REVOKE.with(|a| *a.borrow_mut() = Some((gid.to_string(), std::time::Instant::now())));
    }
    cx.notify();
}

#[cfg(all(test, target_os = "linux"))]
crate::screens::text_bounds::isolated_window!(r154_settings_grant, |a, cx, rx| {
    press_revoke(a, "grant", cx);
    press_revoke(a, "grant", cx);
    assert!(rx.try_recv().is_err());
});
