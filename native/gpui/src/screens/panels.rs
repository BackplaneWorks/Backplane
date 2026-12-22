//! The thread's to-do list and subagents: two cells in the header bar ("To-do 1/4", "Subagents · 2 at work") that open their rows in a dock under it (client
//! `Todos.*`, subs `Subs.*`). The rows come from the hub (`thread.todos`, `thread.subs`); whether a panel is open is this device's: to-do stays shut until opened,
//! subagents are open while any is at work and fold to their head once all are done (a click on the head holds the choice).
use crate::{hub::Command, i18n::{tf, trs}, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Default)]
pub struct Panels { pub todos_open: HashMap<String, bool>, pub subs_open: HashMap<String, bool>, /** the sandbox sheet, by thread: shut until its cell is pressed */ pub sandbox_open: HashMap<String, bool>, pub sub_open: std::collections::HashSet<String>,
    /** the subagent whose own view is open (subview.rs): the thread it opened over and its key */ pub sub_view: Option<(String, String)>,
    /** that view's scroll, the steps it last drew, and the results opened whole */ pub sub_scroll: ScrollHandle, pub sub_seen: usize, pub sub_results: std::collections::HashSet<String> }

/// A subagent row's drill-down is open: this device's choice, by thread and the call that started it (a click shows it at once: the rows carry it).
pub fn sub_is_open(p: &Panels, thread: &Value, key: &str) -> bool { !key.is_empty() && p.sub_open.contains(&format!("{}\u{1f}{key}", string(thread, "id"))) }

pub fn todos_is_open(p: &Panels, thread: &Value) -> bool { thread["todos"].is_object() && p.todos_open.get(&string(thread, "id")).copied().unwrap_or(false) }
/// Open while any is at work, unless the person chose.
pub fn subs_is_open(p: &Panels, thread: &Value) -> bool {
    thread["subs"].is_object() && p.subs_open.get(&string(thread, "id")).copied().unwrap_or_else(|| thread["subs"]["live"].as_u64().unwrap_or(0) > 0)
}

/// The sandbox sheet is open: this device's choice; a thread whose hub says nothing of a sandbox (an older hub) has no cell.
pub fn sandbox_is_open(p: &Panels, thread: &Value) -> bool { thread["sandbox"].is_object() && p.sandbox_open.get(&string(thread, "id")).copied().unwrap_or(false) }
/// The colour a sandbox state is drawn in (its glyph and word change too: sandbox/view.rs `icon`).
pub fn sandbox_color(light: bool, tone: &str) -> Rgba { theme::color(light, match tone { "ok" => "ok", "warn" => "warn", "bad" => "bad", _ => "faint" }) }
/// The hub's shield for a state, as a name this client's icon set has (an unknown one from a newer hub draws the plain shield).
pub fn sandbox_icon(name: &str) -> &'static str { match name { "shield-check" => "shield-check", "shield-alert" => "shield-alert", "shield-x" => "shield-x", "shield-off" => "shield-off", _ => "shield" } }

fn cell(light: bool, id: &'static str, label: String, detail: String, open: bool) -> Stateful<Div> {
    let c = |n: &str| theme::color(light, n);
    div().id(id).px_3().h_full().flex().items_center().gap_2().text_size(crate::scale::tpx(11.)).cursor_pointer().hover(|s| s.bg(c("raise"))).when(open, |d| d.bg(c("raise")))
        .child(div().text_color(c("faint")).child(trs(&label))).child(trs(&detail)).child(crate::art::icon(if open { "chevron-down" } else { "chevron-right" }, 12., c("faint")))
}

/// The two header cells (those the thread has).
pub fn cells(cx: &mut Context<Backplane>, light: bool, p: &Panels, thread: &Value) -> Vec<AnyElement> {
    let mut out = vec![]; let tid = string(thread, "id");
    if thread["todos"].is_object() {
        let t = tid.clone(); let open = todos_is_open(p, thread);
        /* i18n-ok: drawn through trs in cell or label */ out.push(cell(light, "todos-cell", "TO-DO".into(), string(&thread["todos"], "count"), open).on_click(cx.listener(move |this, _, _, cx| { let o = this.screens.panels.todos_open.entry(t.clone()).or_insert(false); *o = !*o; cx.notify(); })).into_any_element());
    }
    if thread["subs"].is_object() {
        let t = tid.clone(); let open = subs_is_open(p, thread);
        let word = string(&thread["subs"], "word"); let live = thread["subs"]["live"].as_u64().unwrap_or(0) > 0;
        let (dc, ac) = (theme::color(light, "accent"), theme::color(light, "faint"));
        /* i18n-ok: drawn through trs in cell or label */ out.push(cell(light, "subs-cell", "SUBAGENTS".into(), word, open).child(div().size(px(6.)).bg(if live { dc } else { ac }))
            .on_click(cx.listener(move |this, _, _, cx| { let now = subs_is_open(&this.screens.panels, &this.data["thread"]); this.screens.panels.subs_open.insert(t.clone(), !now); cx.notify(); })).into_any_element());
    }
    // the sandbox: its shield and "Workspace · bwrap+landlock", always the same width for a thread's life but when its policy changes; the sheet opens under the bar
    if thread["sandbox"].is_object() {
        let sb = &thread["sandbox"]; let t = tid.clone(); let open = sandbox_is_open(p, thread);
        let col = sandbox_color(light, &string(sb, "tone")); let denied = sb["denials"].as_array().map_or(0, |d| d.len());
        let c = |n: &str| theme::color(light, n);
        let mut cl = crate::ui::with_rect(div().id("sandbox-cell"), || "sandbox:cell".to_string()).px_3().h_full().flex().items_center().gap(px(6.)).text_size(crate::scale::tpx(11.)).cursor_pointer().hover(|s| s.bg(c("raise"))).when(open, |d| d.bg(c("raise")))
            .child(crate::art::icon(sandbox_icon(&string(sb, "icon")), 13., col))
            .child(div().whitespace_nowrap().text_color(if string(sb, "state") == "enforced" { c("dim") } else { col }).child(trs(&string(sb, "label"))));
        if denied > 0 { cl = cl.child(div().px(px(5.)).bg(c("raise")).text_color(theme::color(light, "warn")).child(trs(&format!("{denied} blocked")))); }
        let tip = string(sb, "headline");
        out.push(cl.child(crate::art::icon(if open { "chevron-down" } else { "chevron-right" }, 12., c("faint")))
            .tooltip(crate::keys::tip(&tip, "", light))
            .on_click(cx.listener(move |this, _, _, cx| { let o = this.screens.panels.sandbox_open.entry(t.clone()).or_insert(false); *o = !*o; cx.notify(); })).into_any_element());
    }
    out
}

/// A row's button: a delegated task's Open shows its thread here; any other goes to the hub.
fn press(this: &mut Backplane, act: &str, value: &str, cx: &mut Context<Backplane>) {
    if act == "open-thread" { this.select_id(value.to_string(), cx); return }
    let _ = this.tx.try_send(Command::Action(act.into(), value.into())); cx.notify();
}
fn field_none(fields: &std::collections::HashMap<String, super::settings::FieldSlot>, id: &str) -> bool { !fields.contains_key(&format!("todo.{id}")) }
/// The fields the to-do list types into: each step's text and the new one's (typed through `bfield`, sent on Enter).
pub fn form_fields(data: &Value) -> Vec<super::settings::Field> {
    let t = &data["thread"]["todos"];
    if !t.is_object() { return vec![] }
    let f = |name: String, hint: &str, value: String| super::settings::Field { name, hint: hint.into(), secret: false, value, vault: false };
    /* i18n-ok: hints, drawn through trs by the composer */ let mut out = vec![f("todonew".into(), "Add an item", String::new())];
    /* i18n-ok: hints, drawn through trs by the composer */ for r in t["rows"].as_array().into_iter().flatten() { out.push(f(format!("todo.{}", string(r, "id")), "To-do", string(r, "text"))); }
    out
}
/// The dock under the bar: the open panels' rows.
pub fn dock(cx: &mut Context<Backplane>, light: bool, fields: &std::collections::HashMap<String, super::settings::FieldSlot>, p: &Panels, thread: &Value) -> Option<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    let (to, su, sb) = (todos_is_open(p, thread), subs_is_open(p, thread), sandbox_is_open(p, thread));
    if !to && !su && !sb { return None }
    let mut col = div().id("panels-dock").flex_shrink_0().max_h(px(300.)).overflow_y_scroll().flex().flex_col().border_b_1().border_color(c("line")).bg(c("panel")).px_3().py_1().text_size(crate::scale::tpx(12.));
    if to {
        col = col.child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs(&string(&thread["todos"], "head")).to_uppercase()));
        let to_rows: Vec<Value> = thread["todos"]["rows"].as_array().cloned().unwrap_or_default();
        for r in to_rows.iter() {
            let st = string(r, "status");
            // s05: a done step a green tick, an open one an empty square, the one in progress an accent square with brighter text
            let mark: AnyElement = match st.as_str() { "completed" => div().text_color(c("ok")).child("✓").into_any_element(),
                "in_progress" => div().size(px(8.)).bg(c("accent")).into_any_element(), _ => div().size(px(8.)).border_1().border_color(c("faint")).into_any_element() };
            let id = string(r, "id"); let n = to_rows.len();
            let (i, row_id) = (to_rows.iter().position(|x| string(x, "id") == id).unwrap_or(0), id.clone());
            let btn = |cx: &mut Context<Backplane>, key: String, label: AnyElement, action: &'static str, value: String| div().id(SharedString::from(key)).px_1().flex().items_center().justify_center().cursor_pointer().text_color(c("dim")).hover(|s| s.text_color(c("text"))).child(label)
                .on_click(cx.listener(move |this, _, _, cx| { crate::screens::settings::flush_fields(this); let _ = this.tx.try_send(Command::Action(action.into(), value.clone())); cx.notify(); }));
            // the reorder and remove buttons show on the row the pointer is on (they keep their place, so nothing moves)
            let group = SharedString::from(format!("todo-row-{id}"));
            let quiet = |cx: &mut Context<Backplane>, key: String, label: &'static str, action: &'static str, value: String| btn(cx, key, div().child(label).into_any_element(), action, value).invisible().group_hover(group.clone(), |s| s.visible());
            let text_c = match st.as_str() { "in_progress" => c("text"), "completed" => c("faint"), _ => c("dim") };
            let field = fields.get(&format!("todo.{id}")).map(|s| s.input.clone());
            col = col.child(div().id(SharedString::from(format!("todo-{id}"))).group(group.clone()).flex().gap_2().items_center().py(px(1.)).hover(|s| s.bg(c("raise")))
                .child(btn(cx, format!("todo-check-{id}"), mark, "todo-check", row_id.clone()).w(px(18.)).h(px(16.)))
                .child(div().flex_1().min_w_0().text_color(text_c).when(st == "completed", |d| d.line_through()).children(field).when(field_none(fields, &id), |d| d.child(string(r, "text"))))
                .child(quiet(cx, format!("todo-up-{id}"), "\u{2191}", "todo-move", format!("{id}\u{1f}{}", i.saturating_sub(1))))
                .child(quiet(cx, format!("todo-down-{id}"), "\u{2193}", "todo-move", format!("{id}\u{1f}{}", (i + 1).min(n.saturating_sub(1)))))
                .child(quiet(cx, format!("todo-del-{id}"), "\u{d7}", "todo-del", row_id)));
        }
        col = col.child(div().flex().gap_2().items_center().py(px(2.)).child(div().flex_1().min_w_0().children(fields.get("todonew").map(|s| s.input.clone())))
            .child(div().id("todo-add").px_2().cursor_pointer().text_color(c("accent")).child(trs("Add")).on_click(cx.listener(|this, _, _, cx| crate::screens::settings::send_todo(this, cx)))));
    }
    if su {
        col = col.child(div().mt_1().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(tf("gpui.panels.subagents", &[("word", trs(&string(&thread["subs"], "word")).to_uppercase().into())])));
        for r in thread["subs"]["rows"].as_array().into_iter().flatten() {
            let working = string(r, "state") == "working"; let doing = string(r, "doing"); let key = string(r, "key");
            let detail = r["detail"].is_object(); let open = detail && sub_is_open(p, thread, &key);
            let state = { let t = string(r, "took"); if t.is_empty() { trs(&string(r, "state")) } else { format!("{} · {t}", trs(&string(r, "state"))) } };
            let mark_c = if working { c("accent") } else { c("faint") };
            let mark: AnyElement = if detail { crate::art::icon("chevron-right", 12., mark_c) } else { div().child(if working { "▸" } else { "✓" }).into_any_element() };
            let mut head = crate::ui::with_rect(div().id(SharedString::from(format!("sub-{}", if key.is_empty() { string(r, "title") } else { key.clone() }))), || format!("subs:{key}")).flex().gap_2().py(px(1.)).items_center()
                .child(div().w(crate::scale::tpx(14.)).flex_shrink_0().flex().items_center().text_color(mark_c).child(mark))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(c("text")).child(string(r, "title")))
                .child(div().flex_shrink_0().text_color(c("faint")).child(if detail { state.clone() } else if doing.is_empty() { format!("{} · {}", trs(&string(r, "kind")), state) } else { format!("{} · {}{}", trs(&string(r, "kind")), doing, { let t = string(r, "took"); if t.is_empty() { String::new() } else { format!(" · {t}") } }) }));
            if detail && !key.is_empty() {
                // its own view: what it was asked, said and did, live while it works (subview.rs)
                let k = key.clone();
                head = head.cursor_pointer().hover(|s| s.bg(c("raise"))).on_click(cx.listener(move |this, _, _, cx| this.sub_open(k.clone(), cx)));
            }
            // a delegated task's row opens its own thread (as Open does)
            let head = if string(r, "act") == "open-thread" { let v = string(r, "value"); head.cursor_pointer().hover(|s| s.bg(c("raise"))).on_click(cx.listener(move |this, _, _, cx| press(this, "open-thread", &v, cx))) } else { head };
            let head = head.when(!string(r, "act").is_empty(), |d| { let (act, value) = (string(r, "act"), string(r, "value"));
                d.child(div().id(SharedString::from(format!("{act}-{value}"))).flex_shrink_0().px_1().cursor_pointer().text_color(c("accent")).child(trs(&string(r, "label")))
                    .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); press(this, &act, &value, cx); }))) });
            let line = |t: String, col_: Rgba| div().w_full().pl(px(22.)).flex().text_size(crate::scale::tpx(11.)).text_color(col_).child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(t));
            let mut row = div().w_full().flex().flex_col().py(px(2.)).child(head);
            if detail {
                // what it is (harness and type, model, steps, tokens) and what it is doing now (Claude's word for it, else its newest step)
                let meta = string(r, "meta"); if !meta.is_empty() { row = row.child(line(meta, c("faint"))); }
                let now = if !doing.is_empty() { doing.clone() } else { string(r, "last") }; if !now.is_empty() && !open { row = row.child(line(now, c("dim"))); }
            }
            if open {
                let d = &r["detail"]; let label = |l: &'static str, t: String| div().w_full().pl(px(22.)).flex().gap_2().text_size(crate::scale::tpx(11.)).child(div().flex_shrink_0().w(crate::scale::tpx(64.)).text_color(c("faint")).child(trs(l))).child(div().flex_1().min_w_0().text_color(c("dim")).child(t));
                /* i18n-ok: drawn through trs in cell or label */ row = row.child(label("Runs", string(d, "where")));
                /* i18n-ok: drawn through trs in cell or label */ if !doing.is_empty() { row = row.child(label("Doing", doing.clone())); }
                /* i18n-ok: drawn through trs in cell or label */ if !string(d, "ask").is_empty() { row = row.child(label("Asked", string(d, "ask"))); }
                let more = d["more"].as_u64().unwrap_or(0);
                let steps: Vec<Value> = d["steps"].as_array().cloned().unwrap_or_default();
                /* i18n-ok: drawn through trs in cell or label */ if steps.is_empty() { row = row.child(label("Steps", trs("none reported yet"))); }
                for (n, st) in steps.iter().enumerate() {
                    let t = format!("{} {}", string(st, "kind"), string(st, "text"));
                    /* i18n-ok: drawn through trs in cell or label */ row = row.child(label(if n == 0 { "Steps" } else { "" }, if n == 0 && more > 0 { tf("gpui.panels.earlier", &[("more", more.into()), ("step", t.into())]) } else { t }));
                }
                /* i18n-ok: drawn through trs in cell or label */ if !string(d, "outcome").is_empty() { row = row.child(label("Reported", string(d, "outcome"))); }
            }
            col = col.child(row);
        }
    }
    if sb { col = col.child(sandbox_sheet(cx, light, &thread["sandbox"])); }
    Some(col.into_any_element())
}

/// The sandbox sheet: what the thread's agent may write, read and reach, what enforces it, what it was refused (with the press that allows
/// a folder) and the presses that change the policy. Every word is the hub's (`thread.sandbox`, agents/sandbox/view.rs).
fn sandbox_sheet(cx: &mut Context<Backplane>, light: bool, sb: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let col = sandbox_color(light, &string(sb, "tone"));
    let line = |label: String, text: String, tc: Rgba| div().flex().gap_2().py(px(1.)).child(div().w(crate::scale::tpx(96.)).flex_shrink_0().text_color(c("faint")).child(label)).child(div().flex_1().min_w_0().text_color(tc).child(text));
    let press = |cx: &mut Context<Backplane>, key: String, label: String, action: String, value: String, strong: bool| div().id(SharedString::from(key)).px_2().h(px(22.)).flex().items_center().flex_shrink_0().border_1().border_color(if strong { c("accent") } else { c("line") }).text_color(if strong { c("accent") } else { c("text") }).cursor_pointer().hover(|s| s.bg(c("raise"))).child(label)
        .on_click(cx.listener(move |this, _, _, cx| {
            // Sandbox settings opens Settings on Agents (the hub opens it on that page in the one action); the others change what the sheet shows
            let _ = this.tx.try_send(Command::Action(action.clone(), value.clone()));
            cx.notify(); }));
    let mut s = crate::ui::with_rect(div().id("sandbox-sheet"), || "sandbox:sheet".to_string()).mt_1().mb_1().flex().flex_col().text_size(crate::scale::tpx(12.));
    s = s.child(div().flex().items_center().gap_2().child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs("Sandbox").to_uppercase()))
        .child(crate::art::icon(sandbox_icon(&string(sb, "icon")), 13., col)).child(div().text_color(if string(sb, "state") == "enforced" { c("text") } else { col }).child(trs(&string(sb, "headline")))));
    for g in sb["gaps"].as_array().into_iter().flatten().filter_map(Value::as_str) { s = s.child(line(trs("Not enforced"), trs(g), col)); }
    for l in sb["lines"].as_array().into_iter().flatten() { s = s.child(line(trs(&string(l, "label")), trs(&string(l, "text")), c("text"))); }
    let writable: Vec<String> = sb["writable"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    if !writable.is_empty() {
        // long lists and long paths: at most six, each on one line cut at its start's side (the end of a path says which folder it is)
        let shown: Vec<String> = writable.iter().take(6).cloned().collect(); let more = writable.len().saturating_sub(shown.len());
        let mut colw = div().flex_1().min_w_0().flex().flex_col();
        for w in shown { colw = colw.child(div().font_family(crate::art::MONO).text_size(crate::scale::tpx(11.)).truncate().child(w)); }
        if more > 0 { colw = colw.child(div().text_color(c("faint")).child(trs(&format!("and {more} more")))); }
        s = s.child(div().flex().gap_2().py(px(1.)).child(div().w(crate::scale::tpx(96.)).flex_shrink_0().text_color(c("faint")).child(trs("Writable now"))).child(colw));
    }
    for (i, d) in sb["denials"].as_array().into_iter().flatten().enumerate() {
        let mut r = div().flex().items_center().gap_2().py(px(1.)).child(div().w(crate::scale::tpx(96.)).flex_shrink_0().text_color(theme::color(light, "warn")).child(trs("Blocked"))).child(div().flex_1().min_w_0().truncate().child(trs(&string(d, "text"))));
        if d["allow"].is_object() { r = r.child(press(cx, format!("sandbox-allow-{i}"), trs(&string(&d["allow"], "label")), string(&d["allow"], "action"), format!("{}\u{1f}{}", string(sb, "project"), string(&d["allow"], "value")), true)); }
        else if !string(d, "why_not").is_empty() { r = r.child(div().flex_shrink_0().max_w(px(360.)).truncate().text_color(c("faint")).child(trs(&string(d, "why_not")))); }
        s = s.child(r);
    }
    if !string(sb, "pending").is_empty() { s = s.child(line(trs("Next start"), trs(&string(sb, "pending")), theme::color(light, "warn"))); }
    s = s.child(line(trs("Set by"), format!("{} {}", trs(&string(sb, "source_text")), trs(&string(sb, "applies"))), c("dim")));
    let mut acts = div().mt_1().flex().flex_wrap().gap_2();
    for (i, a) in sb["actions"].as_array().into_iter().flatten().enumerate() { acts = acts.child(press(cx, format!("sandbox-act-{i}"), trs(&string(a, "label")), string(a, "action"), string(a, "value"), false)); }
    s.child(acts).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use core::prelude::v1::test;
    #[test] fn to_do_stays_shut_until_opened_and_subagents_are_open_while_any_works_unless_chosen() {
        let thread = json!({"id": "h|t1", "todos": {"count": "1/3"}, "subs": {"live": 2}});
        let mut p = Panels::default();
        assert!(!todos_is_open(&p, &thread) && subs_is_open(&p, &thread));
        p.todos_open.insert("h|t1".into(), true); p.subs_open.insert("h|t1".into(), false);
        assert!(todos_is_open(&p, &thread) && !subs_is_open(&p, &thread), "the person's choice holds");
        let done = json!({"id": "h|t1", "subs": {"live": 0}}); assert!(!subs_is_open(&Panels::default(), &done), "all done: folded");
        assert!(!todos_is_open(&p, &json!({"id": "h|t1"})) && !subs_is_open(&p, &json!({"id": "h|t1"})), "no list, no panel");
    }
    #[test] fn the_sandbox_sheet_is_shut_until_its_cell_is_pressed_and_each_state_has_its_own_shield() {
        let thread = json!({"id": "h|t1", "sandbox": {"label": "Workspace · bwrap+landlock", "icon": "shield-check", "tone": "ok"}});
        let mut p = Panels::default(); assert!(!sandbox_is_open(&p, &thread));
        p.sandbox_open.insert("h|t1".into(), true); assert!(sandbox_is_open(&p, &thread) && !sandbox_is_open(&p, &json!({"id": "h|t1"})), "an older hub's thread has no sheet");
        let icons: Vec<&str> = ["shield-check", "shield-alert", "shield-x", "shield-off"].iter().map(|i| sandbox_icon(i)).collect();
        assert_eq!(icons, ["shield-check", "shield-alert", "shield-x", "shield-off"]); assert_eq!(sandbox_icon("shield-from-a-newer-hub"), "shield");
        // the repository's own icons.json, not the copy beside whatever binary runs this test (a build box's can be older)
        let have: std::collections::HashMap<String, Value> = serde_json::from_str(include_str!("../../../../assets/icons.json")).unwrap();
        for i in icons.iter().chain(["shield"].iter()) { assert!(have.contains_key(*i), "{i} is in assets/icons.json") }
        assert_ne!(sandbox_color(false, "ok"), sandbox_color(false, "warn")); assert_ne!(sandbox_color(false, "warn"), sandbox_color(false, "bad")); assert_ne!(sandbox_color(false, ""), sandbox_color(false, "ok"));
    }
}
