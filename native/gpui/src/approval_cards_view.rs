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

pub fn grant_revoke_cmd(grant_id: &str) -> Command {
    Command::Rpc(
        "approval.grants.revoke".into(),
        Secret(json!({ "id": grant_id })),
        "grant-revoke",
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrantRowModel {
    pub id: String,
    pub tool: String,
    pub project_name: Option<String>,
    pub status: String,
    pub meta_line: String,
    pub can_revoke: bool,
}

pub fn grant_row_model(v: &Value) -> Option<GrantRowModel> {
    let id = v["id"].as_str()?.to_string();
    let tool = v["tool"].as_str()?.to_string();
    let status = v["status"].as_str().unwrap_or("active").to_string();
    let project_name = v["project_name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(String::from);
    let created = v["created_at_ms"]
        .as_i64()
        .map(format_datetime_ms)
        .unwrap_or_default();
    let until_revoked = v["until_revoked"].as_bool().unwrap_or(false);
    let (granted_lbl, until_lbl, exp_lbl, expired_lbl, rev_lbl) = match i18n::active_lang() {
        i18n::Lang::Ja => ("許可", "取り消すまで有効", "期限", "期限切れ", "取消日時"),
        i18n::Lang::Es => ("Concedido", "Hasta revocar", "Caduca", "Caducó", "Revocado"),
        i18n::Lang::En => ("Granted", "Until revoked", "Expires", "Expired", "Revoked"),
    };
    let tail = if status == "revoked" {
        v["revoked_at_ms"]
            .as_i64()
            .map(|ms| format!("{rev_lbl} {}", format_datetime_ms(ms)))
            .unwrap_or_else(|| rev_lbl.to_string())
    } else if status == "expired" {
        v["expires_at_ms"]
            .as_i64()
            .map(|ms| format!("{expired_lbl} {}", format_datetime_ms(ms)))
            .unwrap_or_else(|| expired_lbl.to_string())
    } else if until_revoked || v["expires_at_ms"].is_null() {
        until_lbl.to_string()
    } else {
        v["expires_at_ms"]
            .as_i64()
            .map(|ms| format!("{exp_lbl} {}", format_datetime_ms(ms)))
            .unwrap_or_else(|| until_lbl.to_string())
    };
    let meta_line = format!("{granted_lbl} {created} · {tail}");
    Some(GrantRowModel {
        id,
        tool,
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

#[cfg(test)]
mod tests {
    use super::{allow_button_label, approval_card_model, grant_row_model, i18n};
    use serde_json::json;

    #[test]
    fn approval_card_renders_bot_and_thread_wording_in_en_and_ja() {
        let bot_card = json!({
            "approval_id": "apr-1",
            "status": "pending",
            "label_key": "approval.bot.action",
            "args": [
                {"k": "bot", "v": "Release Bot"},
                {"k": "person", "v": "Kelly"},
                {"k": "action", "v": "run DRC"},
                {"k": "machine", "v": "Lab Mac"}
            ],
            "tone": "attention",
            "expiry_label_key": "approval.request.expires",
            "expiry_args": [{"k": "until", "v": 1765500000000_i64, "as": "time"}],
            "scopes": [
                {"scope": "once", "label_key": "approval.scope.once", "args": []},
                {"scope": "session", "label_key": "approval.scope.session", "args": []},
                {"scope": "until_time", "label_key": "approval.scope.until", "args": [{"k": "until", "v": 1765500000000_i64, "as": "time"}], "presets": [{"hours": 168, "until_ms": 1765500000000_i64}]},
                {"scope": "this_project", "label_key": "approval.scope.project", "args": [{"k": "project", "v": "acme/psu"}]}
            ],
            "allowed_actions": [{"id": "deny", "label_key": "approval.action.deny", "args": []}]
        });
        let en = i18n::with_lang("en", || {
            let m = approval_card_model(&bot_card).unwrap();
            assert!(m.prompt.contains("Release Bot") && m.prompt.contains("Lab Mac"));
            assert_eq!(m.scopes.len(), 4);
            assert!(allow_button_label(&m, "this_project", None)
                .unwrap()
                .contains("acme/psu"));
            m
        });

        let ja = i18n::with_lang("ja", || approval_card_model(&bot_card).unwrap());
        assert!(ja.prompt.contains("Release Bot") && ja.prompt.contains("Lab Mac"));
        assert_ne!(en.prompt, ja.prompt);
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
