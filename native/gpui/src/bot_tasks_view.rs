//! GPUI desktop views for remote bot task rows (`bot.tasks.get` / `bot.tasks.act`) and
//! pre-dispatch sentences (`present/bot_tasks.rs`).
//!
//! Pure keyed catalog rendering: unknown keys or missing placeholders return `None` (never drawn).

use crate::{hub::Command, i18n, scale, screens::settings::Secret, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::cell::RefCell;

thread_local! {
    static LIVE_TASKS: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
    static RECENT_OPEN: RefCell<bool> = const { RefCell::new(false) };
}

fn friendly_tool_title(title: String) -> String {
    title
        .replace("kicad_drc", "DRC") // i18n-ok: proper acronym
        .replace("kicad_erc", "ERC") // i18n-ok: proper acronym
        .replace("kicad_export", "Gerber export") // i18n-ok: tool name normalization
}

fn recent_tasks_label(count: usize, open: bool) -> String {
    let caret = if open { "▾" } else { "▸" };
    match i18n::tag() {
        "ja" => format!("最近のタスク {count} 件 {caret}"), // i18n-ok: inline ja toggle
        "es" => {
            if count == 1 {
                format!("1 tarea reciente {caret}") // i18n-ok: inline es toggle
            } else {
                format!("{count} tareas recientes {caret}") // i18n-ok: inline es toggle
            }
        }
        _ => {
            if count == 1 {
                format!("1 recent task {caret}") // i18n-ok: inline en toggle
            } else {
                format!("{count} recent tasks {caret}") // i18n-ok: inline en toggle
            }
        }
    }
}

pub fn fetch_tasks_cmd(bot_id: &str) -> Command {
    Command::Rpc("bot.tasks.get".into(), Secret(json!({"bot_id": bot_id})), "bot-tasks")
}

pub fn set_tasks_data(v: &Value) {
    let list = v
        .get("tasks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    LIVE_TASKS.with(|t| *t.borrow_mut() = list);
}

pub fn apply_task_act_reply(v: &Value) {
    if crate::approval_cards_view::keep_refusal("task", "action_id", v) {
        return;
    }
    let Some(aid) = v.get("action_id").and_then(Value::as_str) else {
        return;
    };
    LIVE_TASKS.with(|t| {
        let mut rows = t.borrow_mut();
        for r in rows.iter_mut() {
            if r.get("action_id").and_then(Value::as_str) == Some(aid) {
                *r = v.clone();
                return;
            }
        }
        rows.insert(0, v.clone());
    });
}

pub fn live_tasks_snapshot() -> Vec<Value> {
    LIVE_TASKS.with(|t| t.borrow().clone())
}

pub fn clear_live_tasks() {
    LIVE_TASKS.with(|t| t.borrow_mut().clear());
}

const MONTHS_EN: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec", // i18n-ok: English short month names
];

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

fn format_datetime_parts(y: i32, m: u32, d: u32, h: u32, min: u32, now_year: i32) -> String {
    let other_year = y != now_year;
    match i18n::active_lang() {
        i18n::Lang::Ja => {
            if other_year { format!("{y}年{m}月{d}日 {h:02}:{min:02}") } // i18n-ok: ja date format
            else { format!("{m}月{d}日 {h:02}:{min:02}") } // i18n-ok: ja date format
        }
        i18n::Lang::Es => {
            if other_year { format!("{d}/{m}/{y} {h:02}:{min:02}") } // i18n-ok: es date format
            else { format!("{d}/{m} {h:02}:{min:02}") } // i18n-ok: es date format
        }
        i18n::Lang::En => {
            let mon = MONTHS_EN.get((m.saturating_sub(1)) as usize).copied().unwrap_or("Jan"); // i18n-ok: English month fallback
            if other_year { format!("{mon} {d} {y} {h:02}:{min:02}") } // i18n-ok: en date format
            else { format!("{mon} {d} {h:02}:{min:02}") } // i18n-ok: en date format
        }
    }
}

/// Pure testable variant of [`format_datetime_ms`] using an explicit `now_ms` and fixed UTC offset in seconds.
pub fn format_datetime_ms_in_offset(ms: i64, now_ms: i64, offset_secs: i64) -> String {
    let local_secs = ms.div_euclid(1_000) + offset_secs;
    let days = local_secs.div_euclid(86_400);
    let rem = local_secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let (ny, _, _) = civil_from_days((now_ms.div_euclid(1_000) + offset_secs).div_euclid(86_400));
    format_datetime_parts(y as i32, m, d, (rem / 3_600) as u32, ((rem % 3_600) / 60) as u32, ny as i32)
}

/// Format an epoch-ms timestamp as a compact localized date+time in the viewer's local zone
/// (`Dec 12 14:00` / `12月12日 14:00`, adding the year only when it differs from the current local year).
pub fn format_datetime_ms(ms: i64) -> String {
    let (y, m, d, h, min) = crate::plat::local_ymdhm(ms);
    let now_year = crate::plat::local_now().0;
    format_datetime_parts(y, m, d, h, min, now_year)
}

/// Extract placeholder names `{name}` from the English catalog entry for `key`.
fn catalog_placeholders(key: &str) -> Option<Vec<String>> {
    let head = format!("{key} = "); // i18n-ok: catalog parser key prefix
    let line = i18n::EN_MSG.lines().find(|l| l.starts_with(&head))?;
    let mut names = Vec::new();
    let mut rest = &line[head.len()..];
    while let Some(i) = rest.find('{') {
        let Some(j) = rest[i..].find('}') else { break };
        let name = rest[i + 1..i + j].split(',').next().unwrap_or("").trim();
        if !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
            && !names.iter().any(|n: &String| n == name)
        {
            names.push(name.to_string());
        }
        rest = &rest[i + j + 1..];
    }
    Some(names)
}

/// Say a hub-provided `{label_key, args}` from the client's catalog.
/// Returns `None` for any unknown key or missing placeholder value (never renders a raw key or hole).
pub fn keyed_line(key: &str, args_val: Option<&Value>, force_datetime: bool) -> Option<String> {
    if key.is_empty() {
        return None;
    }
    let needed = catalog_placeholders(key)?;
    let mut parsed: Vec<(String, i18n::Arg)> = Vec::new();
    if let Some(arr) = args_val.and_then(Value::as_array) {
        for a in arr {
            let Some(k) = a["k"].as_str() else { continue };
            let kind = a["as"].as_str().unwrap_or("");
            let v: i18n::Arg = if kind == "datetime" || (force_datetime && kind == "time") {
                let Some(ms) = a["v"].as_i64() else { continue };
                format_datetime_ms(ms).into()
            } else if kind == "time" {
                let Some(ms) = a["v"].as_i64() else { continue };
                let (h, m) = crate::plat::local_hm(ms);
                format!("{h:02}:{m:02}").into()
            } else if let Some(n) = a["v"].as_u64() {
                n.into()
            } else if let Some(s) = a["v"].as_str() {
                s.into()
            } else {
                continue;
            };
            parsed.push((k.to_string(), v));
        }
    }
    if needed.iter().any(|name| !parsed.iter().any(|(k, _)| k == name)) {
        return None;
    }
    let refs: Vec<(&str, i18n::Arg)> = parsed.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    let rendered = i18n::tf(key, &refs);
    if rendered.is_empty() || rendered == key {
        return None;
    }
    Some(rendered)
}

/// Pure view model for one GPUI task row (tested without a window).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRowModel {
    pub action_id: String,
    pub bot_id: String,
    pub state: String,
    pub title: Option<String>,
    pub status: String,
    pub reason: Option<String>,
    pub machine_name: Option<String>,
    pub tone: String,
    pub actions: Vec<(String, String)>,
}

pub fn task_row_model(v: &Value) -> Option<TaskRowModel> {
    let label_key = v["label_key"].as_str()?;
    let status = keyed_line(label_key, v.get("args"), false)?;
    let title = v["title_key"]
        .as_str()
        .and_then(|k| keyed_line(k, v.get("title_args"), false));
    let reason = v["reason_code"]
        .as_str()
        .and_then(|k| keyed_line(k, None, false));
    let state = v["state"].as_str().unwrap_or("reserved").to_string();
    let machine_name = v
        .pointer("/machine/name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(String::from);
    let status = if state == "reserved" {
        let proj = v["title_args"]
            .as_array()
            .and_then(|arr| {
                arr.iter()
                    .find(|a| a["k"].as_str() == Some("project"))
                    .and_then(|a| a["v"].as_str())
            })
            .filter(|s| !s.trim().is_empty());
        if let (Some(mach), Some(project)) = (machine_name.as_deref(), proj) {
            match i18n::active_lang() {
                i18n::Lang::Ja => format!("{mach} で {project} を使って実行されます。"), // i18n-ok: inline ja pre-dispatch statement
                i18n::Lang::Es => format!("Se ejecutará en {mach} usando {project}."), // i18n-ok: inline es pre-dispatch statement
                i18n::Lang::En => format!("Will run on {mach} using {project}."), // i18n-ok: inline en pre-dispatch statement
            }
        } else {
            status
        }
    } else {
        status
    };
    let mut actions = Vec::new();
    for act in v["allowed_actions"].as_array().into_iter().flatten() {
        let Some(id) = act["id"].as_str() else { continue };
        // Defensive guard: never show retry/run_again on outcome_unknown.
        if state == "outcome_unknown" && matches!(id, "run_again" | "retry") {
            continue;
        }
        let Some(lbl_key) = act["label_key"].as_str() else { continue };
        if let Some(lbl) = keyed_line(lbl_key, None, false) {
            actions.push((id.to_string(), lbl));
        }
    }
    Some(TaskRowModel {
        action_id: v["action_id"].as_str().unwrap_or("").to_string(),
        bot_id: v["bot_id"].as_str().unwrap_or("").to_string(),
        state,
        title: title.map(friendly_tool_title),
        status,
        reason,
        machine_name,
        tone: v["tone"].as_str().unwrap_or("neutral").to_string(),
        actions,
    })
}

pub fn pre_dispatch_text(v: &Value) -> Option<String> {
    let key = v["label_key"].as_str()?;
    keyed_line(key, v.get("args"), false)
}

/// Command dispatched when pressing a remote task row button.
pub fn task_action_cmd(bot_id: &str, action_id: &str, action: &str) -> Command {
    Command::Rpc(
        "bot.tasks.act".into(),
        Secret(json!({
            "bot_id": bot_id,
            "action_id": action_id,
            "action": action,
        })),
        "bot-task-act",
    )
}

/// Render a list of remote task rows (plus optional pre-dispatch sentence) in GPUI.
pub fn render_task_rows(
    cx: &mut Context<Backplane>,
    light: bool,
    rows: &[Value],
    pre_dispatch: Option<&Value>,
) -> Div {
    let c = |n: &str| theme::color(light, n);
    let mut list = div().flex().flex_col().gap_2().w_full();

    let has_reserved = rows
        .iter()
        .any(|r| r["state"].as_str() == Some("reserved"));
    if !has_reserved {
        if let Some(pd_text) = pre_dispatch.and_then(pre_dispatch_text) {
            list = list.child(
                div()
                    .px_3()
                    .py_1()
                    .border_1()
                    .border_color(c("line"))
                    .bg(c("panel"))
                    .text_size(scale::tpx(12.))
                    .text_color(c("dim"))
                    .child(pd_text),
            );
        }
    }

    let mut active_rows: Vec<&Value> = Vec::new();
    let mut finished_rows: Vec<&Value> = Vec::new();
    for row in rows {
        let st = row["state"].as_str().unwrap_or("");
        if matches!(st, "succeeded" | "cancelled") {
            finished_rows.push(row);
        } else {
            active_rows.push(row);
        }
    }
    let recent_open = RECENT_OPEN.with(|r| *r.borrow());
    let show_recent_toggle = !finished_rows.is_empty();
    let recent_count = finished_rows.len();

    let render_one = |row: &Value, cx: &mut Context<Backplane>| -> Option<AnyElement> {
        let m = task_row_model(row)?;
        let accent_border = match m.tone.as_str() {
            "positive" => c("ok"),
            "attention" => c("warn"),
            "danger" => c("bad"),
            _ => c("line"),
        };

        let mut head = div().flex().flex_wrap().items_center().justify_between().gap_2();
        let mut left = div().flex().flex_wrap().items_center().gap_2();
        if let Some(title) = m.title.clone() {
            left = left.child(
                div()
                    .text_size(scale::tpx(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c("text"))
                    .child(title),
            );
        }
        if let Some(mach) = m.machine_name.clone() {
            left = left.child(
                div()
                    .px_2()
                    .py(px(1.))
                    .border_1()
                    .border_color(c("line"))
                    .bg(c("raise"))
                    .text_size(scale::tpx(11.))
                    .text_color(c("dim"))
                    .child(mach),
            );
        }
        head = head.child(left);

        if !m.actions.is_empty() {
            let mut btns = div().flex().flex_wrap().items_center().gap_1();
            for (act_id, act_label) in &m.actions {
                let bot_id = m.bot_id.clone();
                let action_id = m.action_id.clone();
                let act_id_cl = act_id.clone();
                let key = format!("task-act-{action_id}-{act_id}");
                let is_danger = matches!(act_id.as_str(), "request_stop" | "cancel");
                let is_accent = matches!(act_id.as_str(), "open_result" | "check_result");
                let mut btn = div()
                    .id(SharedString::from(key))
                    .px_2()
                    .py(px(3.))
                    .border_1()
                    .text_size(scale::tpx(12.))
                    .cursor_pointer();
                btn = if is_accent {
                    btn.bg(c("accent"))
                        .border_color(c("accent"))
                        .text_color(c("on-accent"))
                } else if is_danger {
                    btn.bg(c("raise"))
                        .border_color(c("bad"))
                        .text_color(c("bad"))
                } else {
                    btn.bg(c("raise"))
                        .border_color(c("line"))
                        .text_color(c("text"))
                };
                if crate::art::rects_on() {
                    let rn = format!("task-act:{action_id}:{act_id}");
                    btn = btn.relative().child(crate::art::probe_rect(rn));
                }
                btns = btns.child(btn.child(act_label.clone()).on_click(cx.listener(
                    move |this, _, _, _| {
                        crate::approval_cards_view::clear_refusal(&format!("task:{action_id}"));
                        let _ = this.tx.try_send(task_action_cmd(&bot_id, &action_id, &act_id_cl));
                    },
                )));
            }
            head = head.child(btns);
        }

        let mut card = div()
            .flex()
            .flex_col()
            .gap_1()
            .px_3()
            .py_2()
            .border_1()
            .border_color(c("line"))
            .border_l_2()
            .border_color(accent_border)
            .bg(c("panel"))
            .child(head)
            .child(
                div()
                    .text_size(scale::tpx(12.))
                    .text_color(c("dim"))
                    .child(m.status),
            );

        if let Some(reason) = m.reason {
            card = card.child(
                div()
                    .text_size(scale::tpx(12.))
                    .text_color(c("dim"))
                    .child(reason),
            );
        }
        card = card.children(crate::approval_cards_view::refusal_line(light, &format!("task:{}", m.action_id)));
        Some(card.into_any_element())
    };

    for row in active_rows {
        if let Some(el) = render_one(row, cx) {
            list = list.child(el);
        }
    }
    if show_recent_toggle {
        let mut toggle = div()
            .id("task-recent-toggle")
            .px_2()
            .py_1()
            .text_size(scale::tpx(12.))
            .text_color(c("dim"))
            .cursor_pointer()
            .hover(|s| s.text_color(c("text")))
            .child(recent_tasks_label(recent_count, recent_open))
            .on_click(cx.listener(|_, _, _, cx| {
                RECENT_OPEN.with(|r| {
                    let mut v = r.borrow_mut();
                    *v = !*v;
                });
                cx.notify();
            }));
        if crate::art::rects_on() {
            toggle = toggle.relative().child(crate::art::probe_rect("task-recent-toggle".into()));
        }
        list = list.child(toggle);
        if recent_open {
            for row in finished_rows {
                if let Some(el) = render_one(row, cx) {
                    list = list.child(el);
                }
            }
        }
    }

    list
}

#[cfg(test)]
mod tests {
    use super::{i18n, task_row_model};
    use serde_json::json;

    #[test]
    fn task_row_model_renders_all_states_and_forbids_retry_on_outcome_unknown() {
        i18n::with_lang("en", || {
            let unknown = json!({
                "action_id": "act-unk",
                "bot_id": "bot-bub",
                "state": "outcome_unknown",
                "label_key": "task.state.outcome.unknown",
                "title_key": "task.title.thread.send",
                "title_args": [],
                "reason_code": "action.reason.timeout",
                "args": [{"k": "machine", "v": "Lab Mac"}],
                "tone": "attention",
                "machine": {"mid": "m-lab", "name": "Lab Mac"},
                "allowed_actions": [
                    {"id": "check_result", "label_key": "task.action.check.result"},
                    {"id": "run_again", "label_key": "task.action.run.again"}
                ]
            });
            let m = task_row_model(&unknown).unwrap();
            assert_eq!(m.title.as_deref(), Some("Send a message"));
            assert!(m.status.contains("Lab Mac"));
            assert_eq!(m.actions.len(), 1);
            assert_eq!(m.actions[0].0, "check_result");
            assert!(!m.status.contains("m-lab"));
        });
    }

    #[test]
    fn format_datetime_shows_year_only_when_different_in_viewers_zone() {
        use super::format_datetime_ms_in_offset;
        // 2026-12-31 23:30 EST == 2027-01-01 04:30 UTC (still 2026 in NY, already 2027 in UTC)
        let now_ny_2026 = 1_798_777_800_000_i64;
        let dec30_2026 = 1_798_657_500_000_i64; // 2026-12-30 14:05 EST / 19:05 UTC
        let jan01_2027 = 1_798_781_400_000_i64; // 2027-01-01 00:30 EST / 05:30 UTC
        let est = -5 * 3_600;

        i18n::with_lang("en", || {
            assert_eq!(format_datetime_ms_in_offset(dec30_2026, now_ny_2026, est), "Dec 30 14:05");
            assert_eq!(format_datetime_ms_in_offset(jan01_2027, now_ny_2026, est), "Jan 1 2027 00:30");
            assert_eq!(format_datetime_ms_in_offset(dec30_2026, now_ny_2026, 0), "Dec 30 2026 19:05");
            assert_eq!(format_datetime_ms_in_offset(jan01_2027, now_ny_2026, 0), "Jan 1 05:30");
        });
        i18n::with_lang("es", || {
            assert_eq!(format_datetime_ms_in_offset(dec30_2026, now_ny_2026, est), "30/12 14:05");
            assert_eq!(format_datetime_ms_in_offset(jan01_2027, now_ny_2026, est), "1/1/2027 00:30");
        });
        i18n::with_lang("ja", || {
            assert_eq!(format_datetime_ms_in_offset(dec30_2026, now_ny_2026, est), "12月30日 14:05");
            assert_eq!(format_datetime_ms_in_offset(jan01_2027, now_ny_2026, est), "2027年1月1日 00:30");
        });
    }

}
