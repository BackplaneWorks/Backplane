//! A thread's own actions, as the hub lists them: the header's tools (`thread.tools`: pin, settle, archive, fork, stop...; drawn by head.rs) and its menu
//! (`thread.menu`: Diff, Terminal, Find file, Snooze with its choices, Delete...), plus the two questions the hub asks back, a rename
//! (`renaming`: a title box, drawn in the sidebar row: siderow.rs) and a delete (`deleting`: armed by the menu's first click, confirmed by its
//! second: ctxmenu.rs). Every press is the action the item names. Nothing here decides what a thread can do.
use crate::script::Ctl;
use super::settings::Field;
use crate::{hub::Command, string};
use serde_json::Value;

const SEP: char = '\u{1f}';

#[derive(Clone, Debug, PartialEq)]
pub struct Item { pub label: String, pub icon: String, pub tip: String, pub action: String, pub value: String, pub on: bool, pub danger: bool, pub options: Vec<(String, String)> }

fn items(v: &Value) -> Vec<Item> {
    v.as_array().into_iter().flatten().map(|t| Item {
        label: string(t, "label"), icon: string(t, "icon"), tip: string(t, "tip"), action: string(t, "action"), value: string(t, "value"), on: t["on"].as_bool().unwrap_or(false), danger: t["danger"].as_bool().unwrap_or(false),
        options: t["options"].as_array().into_iter().flatten().map(|o| (string(o, "label"), string(o, "value"))).collect(),
    }).filter(|i| !i.action.is_empty() || !i.options.is_empty()).collect()
}
pub fn tools(thread: &Value) -> Vec<Item> { items(&thread["tools"]) }
pub fn menu(thread: &Value) -> Vec<Item> { items(&thread["menu"]) }

pub fn press(i: &Item) -> Command { Command::Action(i.action.clone(), i.value.clone()) }

/// The rename box's field (`@f.title`, typed as `bfield title`), while the hub has a rename open.
pub fn form_fields(data: &Value) -> Vec<Field> {
    let r = &data["renaming"];
    /* i18n-ok: the hint, drawn through trs by the composer */ if r.is_object() { vec![Field { name: "title".into(), hint: "Title".into(), secret: false, value: string(r, "text"), vault: false }] } else { Vec::new() }
}
/// What a form or question asks the window to focus when it opens (see bots::focus_target).
pub fn focus_target(data: &Value) -> &'static str { if data["renaming"].is_object() { "title" } else { "" } }
/// Esc on a question: the action that drops it.
pub fn close_question(data: &Value) -> Option<Command> {
    if data["renaming"].is_object() { Some(Command::Action("rename-no".into(), String::new())) } else if data["deleting"].is_object() { Some(Command::Action("delete-no".into(), String::new())) } else { None }
}
/// The rename's box lost the keys to a click elsewhere: the new title is saved when it changed and is not empty, else the rename is dropped.
pub fn rename_leave(id: &str, was: &str, text: &str) -> Command {
    if text.trim() == was.trim() { return Command::Action("rename-no".into(), String::new()) }
    rename_save(id, text).unwrap_or_else(|| Command::Action("rename-no".into(), String::new()))
}
pub fn rename_save(id: &str, text: &str) -> Option<Command> { let t = text.trim(); if t.is_empty() { None } else { Some(Command::Action("rename-save".into(), format!("{id}{SEP}{t}"))) } }

/// A thread tool whose answer is a new thread the window goes to (Fork thread, Buy it, New subthread): the window arms for it before sending, as New
/// thread does. Unarmed, the hub's `created` reply is dropped (main.rs) and the window stays where it was while the thread is made out of sight.
pub fn makes_thread(action: &str) -> bool { matches!(action, "fork" | "fab-buy" | "thread-child") }
/// The hub's requests whose reply names the thread they made: the window goes to it by that id (hub.rs `created`). It is not looked for in the lists,
/// which leave out a new idle thread beside a running one: a fork stayed out of sight that way.
pub fn made_by(method: &str) -> bool { matches!(method, "thread.create" | "project.new" | "project.start" | "thread.fork" | "order.buy") }
/// The header's right-click menu: the hub's thread menu (Diff, Terminal, Find file, Snooze choices, Delete...) as context-menu items.
pub fn context_items(thread: &Value) -> Vec<super::ctxmenu::Item> {
    let mut v = Vec::new();
    for m in menu(thread) {
        // a dangerous item (Delete) asks in the menu itself: the first click arms it, the second does it
        if m.options.is_empty() { v.push(super::ctxmenu::Item { label: m.label, action: m.action, value: m.value, confirm: m.danger, note: String::new() }); }
        else { for (l, val) in m.options { v.push(super::ctxmenu::Item { label: format!("{} {}", m.label, l.to_lowercase()), action: m.action.clone(), value: val, confirm: false, note: String::new() }); } }
    }
    v
}

/// A thread id as the sidebar's rows carry it (`<hub>|<id>`), found in the picture by its raw part; the value a row's own menu sends.
pub fn qualify(data: &Value, raw: &str) -> String {
    fn walk(v: &Value, raw: &str) -> Option<String> {
        match v {
            Value::Object(m) => { if let Some(Value::String(id)) = m.get("id") { if id.rsplit_once('|').map_or(false, |(_, r)| r == raw) { return Some(id.clone()); } } m.values().find_map(|x| walk(x, raw)) }
            Value::Array(a) => a.iter().find_map(|x| walk(x, raw)),
            _ => None,
        }
    }
    walk(&data["projects"], raw).unwrap_or_else(|| raw.to_string())
}

/// The controls this header and its questions draw, for the harness: (id, label, what a click does).
pub fn controls(data: &Value) -> Vec<(String, String, Ctl)> {
    let mut out = Vec::new();
    let thread = &data["thread"];
    for (i, t) in tools(thread).into_iter().enumerate() { out.push((format!("tool-{i}"), t.label.clone(), Ctl::Node(t.action.clone(), t.value.clone()))); }
    if data["renaming"].is_object() {
        /* i18n-ok: ctl labels are what drivers press */ out.push(("rename-yes".into(), "Save".into(), Ctl::RenameSave(string(&data["renaming"], "id"))));
        /* i18n-ok: ctl labels are what drivers press */ out.push(("rename-no".into(), "Cancel".into(), Ctl::Node("rename-no".into(), String::new())));
    }
    if data["deleting"].is_object() {
        /* i18n-ok: ctl labels are what drivers press */ out.push(("delete-yes".into(), "Delete".into(), Ctl::Node("row-delete".into(), string(&data["deleting"], "id"))));
        /* i18n-ok: ctl labels are what drivers press */ out.push(("delete-no".into(), "Cancel".into(), Ctl::Node("delete-no".into(), String::new())));
    }
    out
}


#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    fn j(s: &str) -> Value { serde_json::from_str(s).unwrap() }
    #[test] fn every_tool_that_makes_a_thread_is_followed_to_it() {
        // the action the window arms for, and the request the hub makes of it (session/thread_actions.rs, commands/actions.rs)
        for (action, method) in [("fork", "thread.fork"), ("fab-buy", "order.buy"), ("thread-child", "thread.create")] { assert!(makes_thread(action) && made_by(method), "{action}"); }
        assert!(!made_by("thread.back") && !made_by("post") && !made_by(""));
    }
    #[test] fn a_raw_id_is_qualified_from_the_sidebar_rows() {
        let d = j(r#"{"projects":[{"id":"h|p1","threads":[{"id":"h|t3"},{"id":"h|t1"}]}]}"#);
        assert_eq!(qualify(&d, "t3"), "h|t3"); assert_eq!(qualify(&d, "zz"), "zz");
    }
    #[test] fn delete_yes_sends_row_delete_with_the_asked_id() {
        let d = j(r#"{"thread":{"id":"t1"},"deleting":{"id":"t2"}}"#);
        let c = controls(&d);
        assert!(c.iter().any(|(id, _, ctl)| id == "delete-yes" && matches!(ctl, Ctl::Node(a, v) if a == "row-delete" && v == "t2")));
    }
}
