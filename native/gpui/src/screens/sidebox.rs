//! What sits over the composer for its own commands: the side question and its answer (`thread.btw`), and the masked box (`thread.secretBox`). The hub decides both; the secret's
//! value is the app's own (a vault field), never in the view, and leaves once at Save as `secret.set`.
use super::settings::{Btn, Field, FieldSlot};
use crate::{hub::Command, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::collections::HashMap;

// Also available before a thread is selected, when thread.commands is absent.
#[allow(dead_code)]
#[path = "../../../host/src/session/slash_args.rs"]
pub mod registry;

/// Draft.preview: a command of the composer is never drawn as a message. `words` is `thread.commands`, the hub's own table; the rule is the hub's `command_is`.
pub fn is_command(words: &Value, draft: &str) -> bool {
    let Some(first) = draft.split_whitespace().next() else { return false };
    words.as_array().into_iter().flatten().any(|w| w["word"] == first)
}

/// `/project <folder> …` (or `/new-project`): the draft makes a project whose first thread opens here once the hub has made it; the word alone opens Add project.
pub fn makes_project(draft: &str) -> bool {
    let lead = draft.trim();
    ["/project", "/new-project"].iter().any(|w| lead.strip_prefix(w).map_or(false, |r| r.starts_with([' ', '\n', '\t']) && !r.trim().is_empty()))
}

/// What the Send button says: the hub's word for this draft (Ask, Give, Save, Steer), Send otherwise; Stop sits beside it when a turn runs.
/* i18n-ok: the hub's word for the button, drawn by ui.rs */ pub fn send_label(thread: &Value) -> String { match string(thread, "send") { s if s.is_empty() || thread["sendAct"] != "send" => "Send".into(), s => s } }

/// Whether the composer action bar shows the Stop button beside Send: whenever the thread or bot has an active running turn.
pub fn show_stop(thread: &Value) -> bool {
    super::tools::tools(thread).iter().any(|t| t.action == "interrupt") || thread["state"] == "run" || thread["sendAct"] == "interrupt"
}

/// The thread a Stop (the button and its key) names: the one it is drawn for, as the hub knows it. A Stop that reaches the hub late, or another hub,
/// never ends some other thread's turn.
pub fn stop_thread(data: &Value, selected: &str) -> String {
    let drawn = data["thread"]["id"].as_str().filter(|id| !id.is_empty()).unwrap_or(selected);
    super::attach::raw_id(drawn).to_string()
}

pub fn form_fields(data: &Value) -> Vec<Field> {
    let b = &data["thread"]["secretBox"];
    if !b.is_object() { return vec![] }
    let mut out = vec![];
    /* i18n-ok: hints, drawn through trs by the composer */ if b["fresh"] == true { out.push(Field { name: "sname".into(), hint: "Name".into(), secret: false, value: String::new(), vault: true }); }
    /* i18n-ok: hints, drawn through trs by the composer */ out.push(Field { name: "sval".into(), hint: "Paste the value".into(), secret: true, value: String::new(), vault: true });
    out
}

/// The side question and its answer, until ×.
pub fn btw(cx: &mut Context<Backplane>, light: bool, b: &Value) -> Option<AnyElement> {
    if !b.is_object() { return None }
    let c = |n: &str| theme::color(light, n);
    Some(div().id("btw-card").flex().flex_col().gap_1().px_3().py_2().mb_1().max_h(px(240.)).overflow_y_scroll().border_1().border_color(c("line")).bg(c("panel")).text_size(crate::scale::tpx(13.))
        .child(div().flex().items_center().gap_2()
            /* i18n-ok: btw is the command's name */ .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(c("dim")).child(format!("btw \u{b7} {}", string(b, "q"))))
            .child(div().id("btw-close").px_1().cursor_pointer().text_color(c("dim")).hover(|s| s.text_color(c("bad"))).child("\u{d7}")
                .on_click(cx.listener(|this, _, _, cx| { let _ = this.tx.try_send(Command::Action("btw-close".into(), String::new())); cx.notify(); }))))
        .child(div().child(string(b, "a"))).into_any_element())
}

fn btn(cx: &mut Context<Backplane>, light: bool, id: &'static str, label: &'static str, main: bool, f: impl Fn(&mut Backplane, &mut Context<Backplane>) + 'static) -> Stateful<Div> {
    let c = |n: &str| theme::color(light, n);
    let d = crate::ui::with_rect(crate::ui::compact_action().id(id), || format!("ui:{id}")).px_3().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1();
    (if main { d.bg(c("accent")).text_color(c("on-accent")).border_color(c("accent")) } else { d.bg(c("raise")).border_color(c("line")) }).child(crate::i18n::trs(label)).on_click(cx.listener(move |this, _, _, cx| { f(this, cx); cx.notify(); }))
}

/// The masked box: `/secret` opened it here, or an agent asked for this secret.
pub fn secret(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, b: &Value) -> Option<AnyElement> {
    if !b.is_object() { return None }
    let c = |n: &str| theme::color(light, n);
    let (name, purpose, err, packed) = (string(b, "name"), string(b, "purpose"), string(b, "err"), string(b, "save"));
    let input = |n: &str| fields.get(n).map(|s| div().px_2().py_1().border_1().border_color(c("line")).bg(c("view")).child(s.input.clone()));
    let head = if name.is_empty() { crate::i18n::trs("A secret for this chat. Agents use it by name and never see the value.") } else { crate::i18n::tf("gpui.sidebox.secret", &[("name", name.as_str().into())]) };
    let drop = name.clone();
    /* i18n-ok: button labels drawn through trs in btn */ let row = crate::ui::action_row().gap_2().child(btn(cx, light, "secret-save", "Save", true, move |this, cx| { super::settings::save_vault(this, &Btn { label: "Save".into(), action: "secret-save".into(), value: packed.clone(), on: true }, cx); }))
        /* i18n-ok: button labels drawn through trs in btn */ .child(btn(cx, light, "secret-shut", "Cancel", false, |this, _| { let _ = this.tx.try_send(Command::Action("secret-shut".into(), String::new())); }));
    Some(div().id("secret-box").flex().flex_col().gap_2().px_3().py_2().mb_1().border_1().border_color(c("accent")).bg(c("panel")).text_size(crate::scale::tpx(13.))
        .child(div().flex().items_start().gap_2().child(div().flex_1().min_w_0().child(head))
            // an agent's request: × says no to it (its agent goes on without), Cancel only shuts the box
            /* i18n-ok: drawn through tr by the tooltip */ .children((b["ask"] == true).then(|| crate::ui::dismiss_x(light, "secret-dismiss".into(), "ui:secret-dismiss".into(), "Not needed")
                .on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(Command::Action("secret-dismiss".into(), drop.clone())); cx.notify(); })))))
        .children((!purpose.is_empty()).then(|| div().text_color(c("dim")).child(crate::i18n::trs(&purpose))))
        .children(if b["fresh"] == true { input("sname") } else { None }).children(input("sval"))
        .children((!err.is_empty()).then(|| div().text_color(c("bad")).child(crate::i18n::trs(&err)))).child(row).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*; use core::prelude::v1::test;
    use serde_json::json;
    fn words() -> Value { json!([{"word":"/btw"},{"word":"/give"},{"word":"/secret"},{"word":"/intent"}]) }
    #[test] fn a_command_is_the_drafts_first_word() {
        for d in ["/btw why", " /btw\twhy", "/btw", "  /give >x", "/secret\nname", "/intent  "] { assert!(is_command(&words(), d), "{d}"); }
        for (d, made) in [("/project ~/x Build a sensor puck", true), ("/new-project puck", true), ("/project", false), ("/project   ", false), ("/projects x", false), ("say /project x", false)] { assert_eq!(makes_project(d), made, "{d}"); }
        for d in ["hi /btw", "/btwx", "/compact", ""] { assert!(!is_command(&words(), d), "{d}"); }
        assert!(!is_command(&Value::Null, "/btw why"), "an older hub lists none: nothing changes");
    }
    #[test] fn composer_stop_shows_only_while_a_turn_is_running() {
        assert!(show_stop(&json!({"state":"run"})));
        assert!(show_stop(&json!({"sendAct":"interrupt"})));
        let at = |id: &str, selected: &str| stop_thread(&json!({"thread": {"id": id}}), selected);
        assert_eq!(at("http://127.0.0.1:3799|t1", "t1"), "t1");
        assert_eq!(at("http://127.0.0.1:3799|lap~t1", "lap~t1"), "lap~t1", "a linked machine's thread keeps its machine");
        assert_eq!(at("t1", "t2"), "t1", "the one the button is drawn for");
        assert_eq!(at("t1", ""), "t1", "a bot's chat, or the first picture before a selection");
        assert_eq!(stop_thread(&Value::Null, "t2"), "t2"); assert_eq!(stop_thread(&Value::Null, ""), "");
        assert!(show_stop(&json!({"tools":[{"action":"interrupt","icon":"stop","label":"Stop"}]})));
        assert!(!show_stop(&json!({"state":"idle","sendAct":"send","tools":[{"action":"pin","icon":"pin","label":"Pin"}]})));
        assert!(!show_stop(&Value::Null));
    }
}
