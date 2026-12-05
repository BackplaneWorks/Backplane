//! GPUI memory-conflict "keep which?" picker card (`present/mem_conflict.rs`, `bot.memory.conflicts` / `bot.memory.resolve`).
//!
//! Displays each conflicting version with its machine name, clock time, value preview, and
//! a localized "Keep the one from {machine}" button. Never shows raw internal revision numbers (`rn`)
//! or machine IDs (`mid`) on screen.
use super::delivery_ladder::{format_clock_time, keyed_line};
use crate::{hub::Command, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionChoice {
    pub rn: String,
    pub machine_name: String,
    pub time: String,
    pub preview: String,
    pub keep_label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictCardState {
    pub key: String,
    pub prompt: String,
    pub versions: Vec<VersionChoice>,
}

fn preview_value(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Pure decoder for one `MemoryConflictCard` JSON object.
pub fn decode(card: &Value) -> Option<ConflictCardState> {
    let key = card["key"].as_str()?;
    let label_key = card["label_key"].as_str()?;
    let prompt = keyed_line(label_key, card.get("args"))?;

    let actions = card["allowed_actions"].as_array();
    let versions: Vec<VersionChoice> = card["versions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| {
            let rn = v["rn"].as_str().unwrap_or("").to_string();
            let machine_name = v["machine"]["name"].as_str().unwrap_or("").to_string();
            let time = format_clock_time(v["at"].as_u64().unwrap_or(0));
            let preview = preview_value(&v["value"]);
            let keep_label = actions.and_then(|acts| {
                acts.iter()
                    .find(|a| a["rn"].as_str() == Some(rn.as_str()))
                    .and_then(|a| keyed_line(a["label_key"].as_str().unwrap_or(""), a.get("args")))
            });
            VersionChoice {
                rn,
                machine_name,
                time,
                preview,
                keep_label,
            }
        })
        .collect();

    Some(ConflictCardState {
        key: key.to_string(),
        prompt,
        versions,
    })
}

/// Render a memory-conflict card in GPUI, wiring each Keep button to `bot.memory.resolve`.
pub fn card_el(
    cx: &mut Context<Backplane>,
    light: bool,
    uid: String,
    card: &Value,
    idx: usize,
) -> Option<AnyElement> {
    let st = decode(card)?;
    let c = |n: &str| theme::color(light, n);
    let mut box_el = div()
        .id(("mem-conflict", idx))
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .border_1()
        .border_color(c("line"))
        .bg(c("panel"))
        .child(
            div()
                .text_size(crate::scale::tpx(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c("text"))
                .child(st.prompt),
        );

    for (vi, v) in st.versions.into_iter().enumerate() {
        let uid_c = uid.clone();
        let key_c = st.key.clone();
        let rn_c = v.rn.clone();
        let mut ver = div()
            .id(("mem-conflict-ver", idx * 100 + vi))
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .border_1()
            .border_color(c("line"))
            .bg(c("raise"))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap_2()
                    .text_size(crate::scale::tpx(12.))
                    .text_color(c("dim"))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(v.machine_name))
                    .child(v.time),
            )
            .child(
                div()
                    .text_size(crate::scale::tpx(12.))
                    .text_color(c("text"))
                    .child(v.preview),
            );
        if let Some(label) = v.keep_label {
            ver = ver.child(
                div()
                    .id(("mem-conflict-keep", idx * 100 + vi))
                    .mt_1()
                    .px_2()
                    .py(px(3.))
                    .border_1()
                    .border_color(c("line"))
                    .bg(c("panel"))
                    .text_size(crate::scale::tpx(12.))
                    .text_color(c("text"))
                    .cursor_pointer()
                    .hover(|s| s.bg(c("line")))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = this.tx.try_send(Command::Ask(
                            "bot.memory.resolve".into(),
                            json!({"uid": uid_c, "key": key_c, "keep": rn_c}),
                            0,
                        ));
                        cx.notify();
                    })),
            );
        }
        box_el = box_el.child(ver);
    }

    Some(box_el.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use serde_json::json;

    #[test]
    fn memory_conflict_card_decodes_two_and_many_versions_without_exposing_ids() {
        let c = json!({
            "key": "pcb",
            "label_key": "memory.conflict.prompt",
            "args": [
                {"k": "key", "v": "pcb"},
                {"k": "first", "v": "Desktop"},
                {"k": "second", "v": "Laptop"}
            ],
            "versions": [
                {"rn": "m1.2", "machine": {"mid": "m1", "name": "Desktop"}, "at": 1700000000, "value": "rev B desktop"},
                {"rn": "m2.1", "machine": {"mid": "m2", "name": "Laptop"}, "at": 1700000120, "value": "rev B laptop"}
            ],
            "allowed_actions": [
                {"id": "keep_version", "rn": "m1.2", "label_key": "memory.conflict.keep", "args": [{"k": "machine", "v": "Desktop"}]},
                {"id": "keep_version", "rn": "m2.1", "label_key": "memory.conflict.keep", "args": [{"k": "machine", "v": "Laptop"}]}
            ]
        });
        let st = decode(&c).unwrap();
        /* i18n-ok: test */
        assert_eq!(st.prompt, "\"pcb\" was edited on Desktop and on Laptop. Keep which?");
        assert_eq!(st.versions.len(), 2);
        /* i18n-ok: test */
        assert_eq!(st.versions[0].keep_label.as_deref(), Some("Keep the one from Desktop"));
        assert!(!st.prompt.contains("m1.2"));
    }
}
