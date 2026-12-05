//! GPUI second-machine Needs-you prompt & remote-tool refusal notice (`present/prompts.rs`, `net/rpc.rs`).
//!
//! Renders `prompt.second.machine` + `prompt.second.machine.settings.hint` + Allow / Not now buttons
//! wired to `prompt.second_machine.act`, and `bot.tools.not.allowed.on.machine` refusals.
//! Never shows `target_mid` on screen.
use super::delivery_ladder::keyed_line;
use crate::{hub::Command, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptBtn {
    pub id: String,
    pub label: String,
    pub primary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecondMachineState {
    pub target_mid: String,
    pub text: String,
    pub settings_hint: Option<String>,
    pub buttons: Vec<PromptBtn>,
}

/// Pure decoder for `SecondMachinePromptView` JSON.
pub fn decode(p: &Value) -> Option<SecondMachineState> {
    if !p.is_object() {
        return None;
    }
    let text = keyed_line(p["label_key"].as_str()?, p.get("args"))?;
    let settings_hint = p["settings_hint_key"]
        .as_str()
        .and_then(|k| keyed_line(k, None));
    let mut buttons = Vec::new();
    for a in p["allowed_actions"].as_array().into_iter().flatten() {
        let id = a["id"].as_str().unwrap_or("");
        if let Some(label) = keyed_line(a["label_key"].as_str().unwrap_or(""), None) {
            if !id.is_empty() {
                buttons.push(PromptBtn {
                    id: id.to_string(),
                    label,
                    primary: id == "allow_tools",
                });
            }
        }
    }
    Some(SecondMachineState {
        target_mid: p["target_mid"].as_str().unwrap_or("").to_string(),
        text,
        settings_hint,
        buttons,
    })
}

/// Pure decoder for a remote-tool refusal (`bot.tools.not.allowed.on.machine`).
pub fn decode_refusal(r: &Value) -> Option<String> {
    if !r.is_object() {
        return None;
    }
    keyed_line(r["label_key"].as_str()?, r.get("args"))
}

/// Render the second-machine consent prompt in GPUI's Needs-you section.
pub fn prompt_el(cx: &mut Context<Backplane>, light: bool, prompt: &Value) -> Option<AnyElement> {
    let st = decode(prompt)?;
    let c = |n: &str| theme::color(light, n);
    let mut el = div()
        .id("second-machine-prompt")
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
                .text_color(c("text"))
                .child(st.text),
        );

    if let Some(hint) = st.settings_hint {
        el = el.child(
            div()
                .text_size(crate::scale::tpx(12.))
                .text_color(c("dim"))
                .child(hint),
        );
    }

    if !st.buttons.is_empty() {
        let mut bar = div().flex().flex_wrap().gap_2();
        for b in st.buttons {
            let mid = st.target_mid.clone();
            let act_id = b.id.clone();
            let btn = div()
                .id(SharedString::from(format!("sm-act-{}", b.id)))
                .px_3()
                .py(px(4.))
                .border_1()
                .border_color(c("line"))
                .text_size(crate::scale::tpx(12.))
                .cursor_pointer();
            let btn = if b.primary {
                btn.bg(c("accent"))
                    .text_color(c("on-accent"))
                    .font_weight(FontWeight::SEMIBOLD)
            } else {
                btn.bg(c("raise"))
                    .text_color(c("text"))
                    .hover(|s| s.bg(c("line")))
            };
            bar = bar.child(btn.child(b.label).on_click(cx.listener(move |this, _, _, cx| {
                let _ = this.tx.try_send(Command::Ask(
                    "prompt.second_machine.act".into(),
                    json!({"mid": mid, "action": act_id}),
                    0,
                ));
                cx.notify();
            })));
        }
        el = el.child(bar);
    }

    Some(el.into_any_element())
}

/// Render the remote-tool refusal banner when a bot tries to run a tool on an unallowed machine.
pub fn refusal_el(light: bool, refusal: &Value) -> Option<AnyElement> {
    let text = decode_refusal(refusal)?;
    let c = |n: &str| theme::color(light, n);
    Some(
        div()
            .id("bot-tools-refusal")
            .px_3()
            .py_2()
            .border_1()
            .border_color(c("bad"))
            .bg(c("panel"))
            .text_size(crate::scale::tpx(12.))
            .text_color(c("bad"))
            .child(text)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use serde_json::json;

    #[test]
    fn second_machine_prompt_and_refusal_decode_cleanly() {
        let p = json!({
            "label_key": "prompt.second.machine",
            "settings_hint_key": "prompt.second.machine.settings.hint",
            "args": [
                {"k": "bot", "v": "Bub"},
                {"k": "home", "v": "Cloud VM"},
                {"k": "machine", "v": "Mac mini"}
            ],
            "target_mid": "link-mac",
            "allowed_actions": [
                {"id": "allow_tools", "label_key": "prompt.second.machine.allow"},
                {"id": "not_now", "label_key": "prompt.second.machine.skip"}
            ]
        });
        let st = decode(&p).unwrap();
        /* i18n-ok: test */
        assert_eq!(st.text, "Bub already lives on Cloud VM.\nAllow Bub to run builds and tools on Mac mini?");
        /* i18n-ok: test */
        assert_eq!(st.settings_hint.as_deref(), Some("You can change this later in Settings, Machines."));
        assert_eq!(st.buttons.len(), 2);
        assert!(!st.text.contains("link-mac"));

        let r = json!({
            "reason_code": "bot.tools.not_allowed_on_machine",
            "label_key": "bot.tools.not.allowed.on.machine",
            "args": [{"k": "machine", "v": "Mac mini"}]
        });
        /* i18n-ok: test */
        assert_eq!(decode_refusal(&r).as_deref(), Some("Not run: this bot may not use tools on Mac mini yet. Allow it in Settings, Machines."));
    }
}
