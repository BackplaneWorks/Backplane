//! Bots and rooms (docs/bots.md) from the hub's screen model: the sidebar rows, the new-bot and new-room forms, a bot's tab strip and
//! its memory, routines and hooks pages, a room's or a remote bot's posts. Every press is the view action the phones send
//! (`bot`, `room`, `bot-tab`, `bot-new`, `bot-create`, `room-pick`, `room-save`, `form-close`, `room-post`, `routine-*`, `hook-*`,
//! `mem-forget`); typed fields are the form fields of screens::settings (`bfield`). Nothing here decides what a bot is or does.
//! Status (the plane as text), Mail (the conversation headers), Space (the bot's blocks) and Settings (name, persona) are drawn; Browser and Tasks say they are not available here yet.
use super::settings::{Field, FieldSlot};
use crate::{hub::Command, i18n::{t, tf, trs}, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::{json, Value};
use std::collections::HashMap;

const SEP: char = '\u{1f}';

#[derive(Clone, Debug, PartialEq)]
pub struct Tab { pub id: String, pub label: String }
#[derive(Clone, Debug, PartialEq)]
pub struct Post { pub from: String, pub text: String, pub ago: String, pub mine: bool }
#[derive(Clone, Debug, PartialEq)]
pub struct Pick { pub id: String, pub name: String, pub on: bool }
#[derive(Clone, Debug, PartialEq)]
pub struct Provider { pub label: String, pub provider: String, pub on: bool }

fn arr<'a>(v: &'a Value, k: &str) -> impl Iterator<Item = &'a Value> { v[k].as_array().into_iter().flatten() }
pub fn tabs(bot: &Value, key: &str) -> Vec<Tab> { arr(bot, key).map(|t| Tab { id: string(t, "id"), label: string(t, "label") }).collect() }
/// Sub-tabs shown under the top strip, omitting any entry already in `tabs` or matching `navTab` (defensive against older hubs that repeated the parent tab).
pub fn subtabs(bot: &Value) -> Vec<Tab> {
    let parent = bot["navTab"].as_str();
    let top = tabs(bot, "tabs");
    tabs(bot, "subtabs").into_iter().filter(|t| !top.iter().any(|p| p.id == t.id) && parent.map_or(true, |p| t.id != p)).collect()
}
fn post(p: &Value) -> Post { Post { from: string(p, "from"), text: string(p, "text"), ago: string(p, "ago"), mine: p["mine"].as_bool().unwrap_or(false) } }
pub fn picks(form: &Value) -> Vec<Pick> { arr(form, "picks").map(|p| Pick { id: string(p, "id"), name: string(p, "name"), on: p["on"].as_bool().unwrap_or(false) }).collect() }
pub fn providers(form: &Value) -> Vec<Provider> { arr(form, "providers").map(|p| Provider { label: string(p, "label"), provider: string(p, "provider"), on: p["on"].as_bool().unwrap_or(false) }).collect() }

/// The typed fields these screens need, so screens::settings::sync keeps one input for each: the new-bot form's name and persona, the
/// new-room form's name, a room's post box and a remote bot's message box.
pub fn form_fields(data: &Value) -> Vec<Field> {
    let f = |name: &str, hint: &str, value: String| Field { name: name.into(), hint: hint.into(), secret: false, value, vault: false };
    let mut out = Vec::new();
    let nb = &data["newBot"];
    // Create Uberbot: the name and the cat's custom colour, no persona
    if nb["uber"] == true { for x in nb["cat"]["fields"].as_array().into_iter().flatten() { out.push(f(&string(x, "name"), &trs(&string(x, "hint")), string(x, "value"))); } }
    else if nb.is_object() { out.push(f("name", &trs(&string(nb, "hint")), string(nb, "name"))); out.push(f("persona", &trs("Persona"), string(nb, "persona"))); }
    let nr = &data["newRoom"];
    if nr.is_object() { out.push(f("rname", &trs("Room name"), string(nr, "name"))); }
    let b = &data["bot"];
    match b["kind"].as_str() { Some("room") => out.push(f("rpost", &trs("Post to the room"), String::new())), Some("remote") => out.push(f("rtext", &trs("Message"), String::new())), _ => {} }
    // a space's inputs: the typed text stays here (a vault field sends nothing) until the input's Send, which carries it in the space action
    // the cat control's name and custom colour boxes: typed changes redraw it (the cat follows each letter), and its presses carry the text
    if b["kind"] == "bot" && b["tab"] == "settings" { for x in b["catpick"]["fields"].as_array().into_iter().flatten() { out.push(f(&string(x, "name"), &trs(&string(x, "hint")), string(x, "value"))); } }
    if b["kind"] == "bot" && b["tab"] == "settings" { out.push(Field { name: persona_field(&string(b, "id")), hint: trs("Persona"), secret: false, value: string(b, "persona"), vault: true }); }
    if b["kind"] == "bot" && b["tab"] == "routines" && b["routine"]["open"] == true { out.push(f("oname", &trs("Name"), string(&b["routine"], "name"))); out.push(f("ocron", &trs("When"), string(&b["routine"], "cron"))); out.push(f("oprompt", &trs("What to do each time"), string(&b["routine"], "prompt"))); }
    if b["kind"] == "bot" && b["tab"] == "hooks" { out.push(Field { name: "hk.name".into(), hint: trs("Webhook name"), secret: false, value: String::new(), vault: true }); }
    if b["kind"] == "bot" && b["tab"] == "tasks" { for t in arr(b, "tasks") { for p in arr(t, "params") { out.push(Field { name: task_field(&string(t, "slug"), &string(p, "name")), hint: { let e = string(p, "example"); if e.is_empty() { string(p, "label") } else { tf("gpui.bots.eg", &[("label", string(p, "label").into()), ("e", e.into())]) } }, secret: false, value: String::new(), vault: true }); } } }
    if b["kind"] == "bot" { let mut ins = Vec::new(); space_inputs(&b["space"]["blocks"], &mut ins); for (a, l) in ins { out.push(Field { name: format!("sp.{a}"), hint: l, secret: false, value: String::new(), vault: true }); } }
    out
}

/// A task's run-form field for one of its parameters.
pub fn task_field(slug: &str, param: &str) -> String { format!("tk.{slug}.{param}") }
fn run_task(this: &mut Backplane, slug: &str, params: &[String], cx: &mut Context<Backplane>) {
    let mut o = serde_json::Map::new();
    for p in params { let v = this.screens.fields.get(&task_field(slug, p)).map(|s| s.input.read(cx).content.to_string()).unwrap_or_default(); o.insert(p.clone(), json!(v)); }
    let _ = this.tx.try_send(act("task-run", &format!("{slug}{SEP}{}", Value::Object(o))));
    cx.notify();
}
fn delete_task(this: &mut Backplane, slug: &str, cx: &mut Context<Backplane>) {
    if super::confirm::accept(cx, format!("task:{}:{slug}", string(&this.data["bot"], "id"))) {
        let _ = this.tx.try_send(act("task-del", slug));
    }
}
/// The Tasks tab (MBots.tasks.tab): a card per task with its run form, Run and Delete (which asks first), then the newest runs.
fn tasks_page(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, bot: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let items: Vec<&Value> = arr(bot, "tasks").collect();
    if items.is_empty() { return div().p_3().text_color(c("dim")).child(trs("No tasks yet. Tasks this bot learns in its Browser tab are listed here.")).into_any_element(); }
    let owner = string(bot, "id");
    let mut col = div().flex().flex_col();
    for (i, t) in items.into_iter().enumerate() {
        let slug = string(t, "slug"); let names: Vec<String> = arr(t, "params").map(|p| string(p, "name")).collect();
        let mut card = div().flex().flex_col().gap_2().px_3().py_2().border_b_1().border_color(c("line"))
            .child(div().flex().gap_2().items_center().child(div().font_weight(FontWeight::BOLD).child(string(t, "name"))).child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(string(t, "last"))));
        let d = string(t, "desc"); if !d.is_empty() { card = card.child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(d)); }
        for p in &names { if let Some(b) = field_box(light, fields, &task_field(&slug, p)) { card = card.child(b); } }
        let (s1, s2, n2) = (slug.clone(), slug.clone(), names.clone());
        card = card.child(div().flex().gap_2()
            .child(div().id(SharedString::from(format!("task-run-{i}"))).px_2().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1().bg(c("accent")).text_color(c("on-accent")).border_color(c("accent")).child(trs("Run")).on_click(cx.listener(move |this, _, _, cx| run_task(this, &s1, &n2, cx))))
            .child(div().id(SharedString::from(format!("task-del-{i}"))).px_2().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1().bg(c("raise")).border_color(c("line")).hover(|s| s.bg(c("panel"))).child(if super::confirm::since(cx, &format!("task:{owner}:{slug}")).is_some() { trs("Delete this task?") } else { trs("Delete") }).on_click(cx.listener(move |this, _, _, cx| delete_task(this, &s2, cx)))));
        col = col.child(card);
    }
    let runs: Vec<&Value> = arr(bot, "taskRuns").collect();
    if !runs.is_empty() {
        col = col.child(div().px_3().pt_3().pb_1().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(trs("Recent runs").to_uppercase()));
        for r in runs { col = col.child(div().flex().gap_2().px_3().py_1().text_size(crate::scale::tpx(12.)).child(div().child(string(r, "run"))).child(div().text_color(c("dim")).child(string(r, "status")))); }
    }
    col.into_any_element()
}

/// The (action, label) of every input block of a space, rows included.
pub fn space_inputs(blocks: &Value, out: &mut Vec<(String, String)>) {
    for b in blocks.as_array().into_iter().flatten() {
        match b["type"].as_str() { Some("input") => out.push((string(b, "action"), string(b, "label"))), Some("row") => space_inputs(&b["blocks"], out), _ => {} }
    }
}
/// An input's Send: the typed text goes with the action as `bots.space` (the bot hears "action: text"); the box is emptied.
pub fn send_space(this: &mut Backplane, action: &str, cx: &mut Context<Backplane>) {
    let name = format!("sp.{action}");
    let Some(input) = this.screens.fields.get(&name).map(|s| s.input.clone()) else { return };
    let text = input.read(cx).content.to_string();
    if text.trim().is_empty() { return; }
    let _ = this.tx.try_send(act("space-act", &format!("{action}{SEP}{text}")));
    input.update(cx, |i, cx| i.set(String::new(), cx));
    cx.notify();
}

pub fn act(a: &str, v: &str) -> Command { Command::Action(a.into(), v.into()) }

fn btn(cx: &mut Context<Backplane>, light: bool, id: String, label: String, on: bool, cmd: fn(&str) -> Command, arg: String) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let d = div().id(SharedString::from(id)).px_2().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1();
    let d = if on { d.bg(c("accent")).text_color(c("on-accent")).border_color(c("accent")) } else { d.bg(c("raise")).border_color(c("line")).hover(|s| s.bg(c("panel"))) };
    let key = match cmd(&arg) {
        Command::Action(op, _) if matches!(op.as_str(), "mem-forget" | "hook-revoke" | "routine-delete") => Some(format!("{op}:{arg}")),
        _ => None,
    };
    let label = if let Some(k) = &key { super::confirm::label(cx, k, label) } else { label };
    d.child(label).on_click(cx.listener(move |this, _, _, cx| {
        if let Some(k) = &key { if !super::confirm::accept(cx, k.clone()) { return } }
        super::settings::flush_fields(this); let _ = this.tx.try_send(cmd(&arg)); cx.notify(); })).into_any_element()
}
fn tab_cmd(id: &str) -> Command { act("bot-tab", id) }
fn memory_cmd(from: &str) -> Command { act("bot-memory", from) }
fn pick_cmd(id: &str) -> Command { act("room-pick", id) }
fn forget_cmd(id: &str) -> Command { act("mem-forget", id) }
fn routine_edit(id: &str) -> Command { act("routine-edit", id) }
fn routine_save(_: &str) -> Command { act("routine-save", "") }
fn close_routine_form(_: &str) -> Command { act("form-close", "@onew") }
fn routine_toggle(id: &str) -> Command { act("routine-toggle", id) }
fn routine_run(id: &str) -> Command { act("routine-run", id) }
fn routine_delete(id: &str) -> Command { act("routine-delete", id) }
fn space_cmd(v: &str) -> Command { act("space-act", v) }
fn hook_revoke(id: &str) -> Command { act("hook-revoke", id) }
fn create_bot(_: &str) -> Command { act("bot-create", "") }
fn save_room(_: &str) -> Command { act("room-save", "") }
fn keep_room(id: &str) -> Command { act("room-keep", id) }
fn close_bot_form(_: &str) -> Command { act("form-close", "@bnew") }
fn close_room_form(_: &str) -> Command { act("form-close", "@rnew") }
fn provider_cmd(v: &str) -> Command { Command::Action("bfield".into(), format!("provider{SEP}{v}")) }

/// A disabled control: drawn dimmed, no pointer, no handler, sends nothing.
fn inert(light: bool, label: &str) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    div().px_2().py_1().text_size(crate::scale::tpx(12.)).border_1().border_color(c("line")).bg(c("raise")).text_color(c("faint")).opacity(0.6).child(label.to_string()).into_any_element()
}

/// What a form or page asks the window to focus when it opens: the name of its first typed field, "" for none.
pub fn focus_target(data: &Value) -> String {
    if data["renaming"].is_object() { return super::tools::focus_target(data).into(); }
    if let Some(f) = super::swarm::focus_target(data) { return f; }
    if data["newBot"].is_object() { return "name".into(); }
    if data["newRoom"].is_object() { return "rname".into(); }
    match data["bot"]["kind"].as_str() { Some("room") => "rpost".into(), Some("remote") => "rtext".into(), _ => String::new() }
}
/// Enter in a one-line field of the New bot or New room form: the form's accent button (Create, Save) when it is enabled; None otherwise.
/// `named`: the Name box holds more than blanks.
fn form_enter(data: &Value, field: &str, named: bool) -> Option<Command> {
    // a blank uberbot is named by the hub
    if data["newBot"].is_object() && matches!(field, "name" | "persona") { return (named || data["newBot"]["uber"] == true).then(|| create_bot("")) }
    if data["newRoom"].is_object() && field == "rname" { return picks(&data["newRoom"]).iter().any(|p| p.on).then(|| save_room("")) }
    None
}
/// Enter in a field (screens/settings.rs `submit`): true when it was one of these forms' and was handled.
pub fn form_submit(this: &mut Backplane, field: &str, cx: &mut Context<Backplane>) -> bool {
    if super::catpick::enter_custom(this, &this.data["newBot"]["cat"].clone(), field, cx) { return true }
    if !matches!(field, "name" | "persona" | "rname") || !(this.data["newBot"].is_object() || this.data["newRoom"].is_object()) { return false }
    let named = this.screens.fields.get("name").map_or(false, |s| !s.input.read(cx).content.trim().is_empty());
    if let Some(c) = form_enter(&this.data, field, named) { super::settings::flush_fields(this); let _ = this.tx.try_send(c); cx.notify(); }
    true
}
/// Esc on a form: the action that drops it.
pub fn close_form(data: &Value) -> Option<Command> {
    if let Some(c) = super::tools::close_question(data) { return Some(c); }
    if let Some(c) = super::swarm::close_form(data) { return Some(c); }
    if data["newBot"].is_object() { Some(act("form-close", "@bnew")) } else if data["newRoom"].is_object() { Some(act("form-close", "@rnew")) } else { None }
}

fn can_post(bot: &Value, text: &str) -> bool {
    !text.trim().is_empty() || (bot["kind"] == "room" && !super::attach::pictures(bot).is_empty())
}

/// Flush typing before the send action. A room can send pictures without a caption.
pub fn send_post(this: &mut Backplane, field: &str, action: &str, cx: &mut Context<Backplane>) {
    let Some(input) = this.screens.fields.get(field).map(|s| s.input.clone()) else { return };
    let text = input.read(cx).content.to_string();
    let trimmed = text.trim().to_string();
    let bot = &this.data["bot"];
    if !can_post(bot, &trimmed) { return; }
    if trimmed.len() > crate::wire::TEXT_MAX { this.error = crate::i18n::t("gpui.hub.text.long"); cx.notify(); return }
    if this.say_lost() { cx.notify(); return }
    let bot = &this.data["bot"];
    if let Some(room) = super::attach::room_target(bot) {
        if super::attach::pictures(bot).len() > super::attach::MAX_FILES {
            this.error = crate::i18n::t("upload.failed");
            return
        }
        if !string(bot,"uploading").is_empty() || this.screens.attacher.batches.iter().any(|b| b.thread==room && b.active()) { return }
    }
    // A room's post is in this window's own list (unsent.rs) before it goes out: a cut line, a busy disk or a closed window does not lose it.
    if action == "room-post" && this.data["bot"]["kind"] == "room" {
        let (room, pictures) = (string(&this.data["bot"], "id"), super::attach::pictures(&this.data["bot"]));
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        // they go with the post: off the box here at once, and in the hub's list of what waits above it
        for path in &pictures {
            let _ = this.tx.try_send(act("detach", path));
            this.screens.attacher.removing.push(path.clone());
        }
        this.screens.unsent_rooms.push_room(&room, &trimmed, pictures, now);
        // (emptying the box sends the hub its empty draft)
        input.update(cx, |i, cx| i.set(String::new(), cx));
        this.sync_removed();
        this.room_posts_changed(cx);
        return
    }
    super::settings::flush_fields(this);
    if this.tx.try_send(act(action, "")).is_err() { return }
    input.update(cx, |i, cx| i.set(String::new(), cx));
    cx.notify();
}

/// Edit on a post that was not taken: its text after what is in the box, its pictures above it.
pub fn post_to_box(this: &mut Backplane, post: super::unsent::Item, cx: &mut Context<Backplane>) {
    let bot = serde_json::json!({"kind": "room", "id": post.room.clone().unwrap_or_else(|| string(&this.data["bot"], "id"))});
    let of = super::shown::post_key(&bot);
    // (another room is open by now: they wait in its own room's draft)
    if of != this.screens.drafts.post_of {
        let text = [this.drafts.get(&of).map_or("", |d| d.trim()), post.text.as_str()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n");
        this.screens.drafts.set(&of, &text); this.drafts.insert(of, text);
    } else if let Some(input) = this.screens.fields.get("rpost").map(|s| s.input.clone()) {
        let typed = input.read(cx).content.to_string();
        let text = [typed.trim(), post.text.as_str()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n");
        input.update(cx, |i, cx| i.set(text, cx));
    }
    let room = super::attach::room_target(&bot).unwrap_or_default();
    for path in post.attachments {
        this.screens.attacher.removing.retain(|p| *p != path);
        let _ = this.tx.try_send(act("attach-end", &serde_json::json!({"attached": path, "thread": room}).to_string()));
    }
    this.room_posts_changed(cx);
}

fn field_box(light: bool, fields: &HashMap<String, FieldSlot>, name: &str) -> Option<AnyElement> { field_box_h(light, fields, name, 0.) }
/// A field's box at least `min_h` px tall (the persona wraps to several lines; the box is as tall as the text it holds).
fn field_box_h(light: bool, fields: &HashMap<String, FieldSlot>, name: &str, min_h: f32) -> Option<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    fields.get(name).map(|s| div().w_full().max_w(px(520.)).min_h(px(min_h)).px_2().py_1().border_1().border_color(c("line")).bg(c("view")).child(s.input.clone()).into_any_element())
}

/// A modal-ish form over the main area (new bot, new room): title, fields, choices, Cancel and the action.
pub fn forms(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, data: &Value) -> Option<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    let nb = &data["newBot"]; let nr = &data["newRoom"];
    let (title, body, close, go, go_label, ok): (&str, Vec<AnyElement>, fn(&str) -> Command, fn(&str) -> Command, &str, bool);
    if nb.is_object() {
        let mut els: Vec<AnyElement> = Vec::new();
        let uber = nb["uber"] == true;
        if uber { els.push(div().max_w(px(760.)).child(super::catpick::view(cx, light, fields, &nb["cat"], 760.)).into_any_element()); }
        else { for n in ["name", "persona"] { if let Some(b) = field_box(light, fields, n) { els.push(b); } } }
        let provs = providers(nb);
        // why the hub would not take the name (the form stays open with what was typed)
        if let Some(e) = Some(string(nb, "error")).filter(|e| !e.is_empty()) { els.push(div().id("bot-form-error").text_size(crate::scale::tpx(12.)).text_color(c("bad")).child(trs(&e)).into_any_element()); }
        if !provs.is_empty() { els.push(div().flex().flex_wrap().gap_2().children(provs.iter().enumerate().map(|(i, p)| btn(cx, light, format!("prov-{i}"), p.label.clone(), p.on, provider_cmd, p.provider.clone())).collect::<Vec<_>>()).into_any_element()); }
        /* i18n-ok: drawn through tr */ (title, body, close, go, go_label, ok) = (if uber { "Create Uberbot" } else { "New bot" }, els, close_bot_form, create_bot, "Create", uber || fields.get("name").map_or(false, |s| !s.input.read(cx).content.trim().is_empty()));
    } else if nr.is_object() {
        let mut els: Vec<AnyElement> = Vec::new();
        if let Some(b) = field_box(light, fields, "rname") { els.push(b); }
        els.push(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(trs("Members")).into_any_element());
        els.push(div().flex().flex_wrap().gap_2().children(picks(nr).iter().enumerate().map(|(i, p)| btn(cx, light, format!("pick-{i}"), p.name.clone(), p.on, pick_cmd, p.id.clone())).collect::<Vec<_>>()).into_any_element());
        /* i18n-ok: drawn through tr */ (title, body, close, go, go_label, ok) = ("New room", els, close_room_form, save_room, "Save", picks(nr).iter().any(|p| p.on));
    } else { return None; }
    Some(div().id("bot-form").absolute().inset_0().occlude().bg(c("bg")).flex().flex_col().p_4().gap_3()
        .child(div().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(15.)).child(trs(title)))
        .children(body)
        .child(div().flex().gap_2().child(btn(cx, light, "form-cancel".into(), trs("Cancel"), false, close, String::new()))
            .child(if ok { crate::ui::with_rect(div(), || "form-go".to_string()).child(btn(cx, light, "form-go".into(), trs(go_label), true, go, String::new())).into_any_element() } else { inert(light, &trs(go_label)) }))
        .into_any_element())
}

/// The bot's header and tab strip at the top of the main area (a bot only); a fixed height so the page below can sit under it.
/// One row, a thread's header's height: its rule lines up with the threads' and the sidebar's. The bot's name and state are the top bar's
/// (title and STATE), not said again here (the page had its name twice and its state in two words, "inactive" and "asleep").
pub const BAR_H: f32 = super::head::ROW_H;
/// The strip is taller with a row of sub-tabs under it (Browser: Tasks, Mailroom: Status, Settings: Webhooks), or they sit under the page.
/// At the text size in force (scale.rs): it holds two or three lines.
pub fn bar_h(bot: &Value) -> f32 { crate::scale::s() * if !subtabs(bot).is_empty() { BAR_H + 36. } else { BAR_H } }
pub fn bar(cx: &mut Context<Backplane>, light: bool, bot: &Value) -> Option<AnyElement> {
    if bot["kind"] != "bot" { return None; }
    let c = |n: &str| theme::color(light, n);
    let on = bot["navTab"].as_str().or(bot["tab"].as_str()).unwrap_or("chat").to_string();
    let mut strip = div().id("bot-tab-strip").flex_1().min_w_0().overflow_x_scroll().flex().items_center().gap_1();
    for (i, t) in tabs(bot, "tabs").into_iter().enumerate() { let is = t.id == on; strip = strip.child(div().flex_shrink_0().child(btn(cx, light, format!("btab-{i}"), trs(&t.label), is, tab_cmd, t.id))); }
    let subs = subtabs(bot);
    // the tabs in a band of their own, the sub-tabs in the next: the first row never moves when a tab has sub-tabs
    let mut col = div().w_full().min_w_0().overflow_hidden().h(px(bar_h(bot))).flex_shrink_0().px_3().flex().flex_col().border_b_1().border_color(c("line")).bg(c("bg"))
        .child(div().w_full().min_w_0().h(px(BAR_H * crate::scale::s())).flex_shrink_0().flex().gap_2().items_center().child(strip).children(super::badge::place(light, &bot["mark"], "", "bot-bar")));
    if !subs.is_empty() { let cur = string(bot, "tab"); col = col.child(div().w_full().min_w_0().flex_1().flex().items_center().gap_1().children(subs.into_iter().enumerate().map(|(i, t)| { let is = t.id == cur; div().flex_shrink_0().child(btn(cx, light, format!("bsub-{i}"), trs(&t.label), is, tab_cmd, t.id)) }).collect::<Vec<_>>())); }
    Some(col.into_any_element())
}

fn memory_page(cx: &mut Context<Backplane>, light: bool, bot: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let conflicts: Vec<&Value> = arr(bot, "memoryConflicts").collect();
    let conflict_uid = {
        let u = string(bot, "memoryConflictUid");
        if u.is_empty() { string(bot, "id") } else { u }
    };
    let conflict_els: Vec<AnyElement> = conflicts
        .iter()
        .enumerate()
        .filter_map(|(ci, card)| super::memory_conflicts::card_el(cx, light, conflict_uid.clone(), card, ci))
        .collect();
    let items: Vec<&Value> = arr(bot, "memory").collect();
    if items.is_empty() && conflict_els.is_empty() {
        return div().p_3().text_color(c("dim")).child(trs("Nothing remembered yet.")).into_any_element();
    }
    let more = bot["memoryMore"].as_u64().unwrap_or(0); let items_len = items.len();
    div().id(SharedString::from(format!("memory-list-{}", bot["memoryFrom"].as_u64().unwrap_or(0)))).size_full().overflow_y_scroll().flex().flex_col()
        .when(!conflict_els.is_empty(), |d| d.child(div().flex().flex_col().gap_2().p_3().border_b_1().border_color(c("line")).children(conflict_els)))
        .children(items.into_iter().enumerate().map(|(i, m)| {
        div().flex().flex_col().gap_1().px_3().py_2().border_b_1().border_color(c("line"))
            .child(div().flex().gap_2().child(div().font_weight(FontWeight::BOLD).child(string(m, "key"))).child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(string(m, "kind")))
                .child(div().flex_1()).child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(string(m, "updated"))).child(btn(cx, light, format!("forget-{i}"), trs("Forget"), false, forget_cmd, string(m, "key"))))
            .child(div().child(string(m, "text"))).into_any_element()
    }).collect::<Vec<_>>()).child({
        let from = bot["memoryFrom"].as_u64().unwrap_or(0); let total = bot["memoryTotal"].as_u64().unwrap_or(0);
        let mut bar = div().flex().gap_2().items_center().p_3().child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(tf("gpui.bots.mem.range", &[("from", (from + 1).into()), ("to", (from + items_len as u64).into()), ("total", total.into())])));
        if let Some(p) = bot["memoryPrev"].as_u64() { bar = bar.child(btn(cx, light, "mem-newer".into(), trs("Newer"), false, memory_cmd, p.to_string())); }
        if let Some(n) = bot["memoryNext"].as_u64() { bar = bar.child(btn(cx, light, "mem-older".into(), tf("gpui.bots.mem.older", &[("more", more.into())]), false, memory_cmd, n.to_string())); }
        bar
    }).into_any_element()
}

/// The hub's reason a routine did not save (`routine.error`), shown on the form; None when there is none.
fn routine_error(form: &Value) -> Option<String> { Some(string(form, "error")).filter(|e| !e.is_empty()) }
/// A routine row's time line: when it runs, the next run, how far off, and when it last ran (the hub's words, `ran`).
fn routine_when(r: &Value) -> String { [string(r, "label"), string(r, "next"), string(r, "rel"), string(r, "ran")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ") }
fn routines_page(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, bot: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let items: Vec<&Value> = arr(bot, "routines").collect();
    let form = &bot["routine"];
    let head = if form["open"] == true {
        let hint = string(form, "hint");
        let can = fields.get("ocron").map_or(false, |s| !s.input.read(cx).content.trim().is_empty());
        div().flex().flex_col().gap_2().px_3().py_2().border_b_1().border_color(c("line"))
            .child(div().font_weight(FontWeight::BOLD).child(if string(form, "id").is_empty() { trs("New routine") } else { trs("Routine") }))
            .children(field_box(light, fields, "oname")).children(field_box(light, fields, "ocron"))
            .child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(if hint.is_empty() { trs("When: every 15m, daily 09:30, weekdays 08:00, or a one-time time") } else { trs(&hint) }))
            .children(field_box_h(light, fields, "oprompt", 60.))
            .children(routine_error(form).map(|e| div().id("rt-error").text_size(crate::scale::tpx(12.)).text_color(c("bad")).child(trs(&e))))
            .child(div().flex().gap_2().child(btn(cx, light, "rt-cancel".into(), trs("Cancel"), false, close_routine_form, String::new())).child(if can { btn(cx, light, "rt-save".into(), trs("Save"), true, routine_save, String::new()) } else { div().px_2().py_1().text_size(crate::scale::tpx(12.)).text_color(c("faint")).child(trs("Save")).into_any_element() }))
    } else {
        div().flex().px_3().py_2().border_b_1().border_color(c("line")).child(btn(cx, light, "rt-new".into(), trs("New routine"), false, routine_edit, String::new()))
    };
    if items.is_empty() { return div().flex().flex_col().child(head).child(div().p_3().text_color(c("dim")).child(trs("No routines."))).into_any_element(); }
    div().flex().flex_col().child(head).children(items.into_iter().enumerate().map(|(i, r)| {
        let id = string(r, "id");
        let when = routine_when(r);
        div().flex().flex_col().gap_1().px_3().py_2().border_b_1().border_color(c("line"))
            .child(div().flex().gap_2().items_center().child(div().font_weight(FontWeight::BOLD).child(string(r, "name"))).child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(if when.is_empty() { string(r, "cron") } else { when }))
                .child(div().flex_1())
                .child(btn(cx, light, format!("rt-on-{i}"), if r["on"] == true { trs("On") } else { trs("Off") }, r["on"] == true, routine_toggle, id.clone()))
                .child(btn(cx, light, format!("rt-edit-{i}"), trs("Edit"), false, routine_edit, id.clone()))
                .child(if r["running"] == true { div().id(SharedString::from(format!("rt-running-{i}"))).px_2().py_1().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(trs("Running")).into_any_element() }
                    else if r["again"].is_string() { btn(cx, light, format!("rt-run-{i}"), trs("Run again"), false, |v| act("routine-again", v), string(r, "again")) }
                    else if r["done"] == true { div().into_any_element() }
                    else { btn(cx, light, format!("rt-run-{i}"), trs("Run"), false, routine_run, id.clone()) })
                .child(btn(cx, light, format!("rt-del-{i}"), trs("Delete"), false, routine_delete, id)))
            .child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(string(r, "prompt"))).into_any_element()
    }).collect::<Vec<_>>()).into_any_element()
}


fn note(light: bool, t: &str) -> AnyElement { div().p_3().text_color(theme::color(light, "dim")).child(t.to_string()).into_any_element() }

fn status_page(light: bool, bot: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let text = string(bot, "plane");
    if text.trim().is_empty() { return note(light, &trs("Nothing to report.")); }
    div().flex().flex_col().p_3().gap_1().font_family("monospace").text_size(crate::scale::tpx(12.)).children(text.lines().map(|l| {
        let head = !l.starts_with(' ') && !l.is_empty();
        div().when(head, |d| d.font_weight(FontWeight::BOLD).pt_2()).when(!head, |d| d.text_color(c("dim"))).child(l.to_string())
    }).collect::<Vec<_>>()).into_any_element()
}

/// A mailroom row's second line: who wrote last and its first words ("Scout: Bot report…"); a conversation with nothing in it yet draws nothing (it drew ":").
fn mail_line(from: &str, head: &str) -> String { if from.is_empty() || head.is_empty() { format!("{from}{head}") } else { format!("{from}: {head}") /* i18n-ok: a name and the hub's words */ } }
fn mail_kind_badge(kind: &str) -> (&'static str, &'static str) {
    match kind {
        "ask" => ("ASK", "warn"), /* i18n-ok: mailroom badge */
        "launch" => ("THREAD", "accent"), /* i18n-ok: mailroom badge */
        "wake" => ("WAKE", "accent"), /* i18n-ok: mailroom badge */
        "routine" => ("ROUTINE", "dim"), /* i18n-ok: mailroom badge */
        "hook" => ("HOOK", "warn"), /* i18n-ok: mailroom badge */
        "room" => ("ROOM", "ok"), /* i18n-ok: mailroom badge */
        "pair" => ("DM", "accent"), /* i18n-ok: mailroom badge */
        _ => ("MAIL", "dim"), /* i18n-ok: mailroom badge */
    }
}
/// Active filter for the Mailroom tab ("all" | "unread" | "act").
static MAIL_FILTER: std::sync::Mutex<&'static str> = std::sync::Mutex::new("all");
/// Whether a mailroom row is shown under a filter: all of them, the unread ones, or the ones that ask the person to act and are not done.
fn mail_shown(m: &Value, filter: &str) -> bool {
    match filter { "unread" => m["unread"] == true, "act" => m["want"] == "act" && m["status"] != "done", _ => true }
}
/// The Mailroom tab: its filters as words with their counts (the one in force underlined), then a row per conversation: an unread square, what
/// kind it is, its subject on one line, how many messages and when, Open and Done as words, and under it who wrote last and their first words.
fn mail_page(cx: &mut Context<Backplane>, light: bool, bot: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let items: Vec<&Value> = arr(bot, "mail").collect();
    if items.is_empty() { return note(light, &trs("No mail.")); }
    let total = bot["mailTotal"].as_u64().unwrap_or(0);
    let cur = *MAIL_FILTER.lock().unwrap();
    let mono = crate::art::mono_font;
    let chip = |cx: &mut Context<Backplane>, id: &'static str, label: String| {
        let on = cur == id; let n = items.iter().filter(|m| mail_shown(m, id)).count();
        let under: Hsla = if on { c("accent").into() } else { transparent_black() };
        div().id(SharedString::from(format!("mail-flt-{id}"))).flex().items_center().gap(px(6.)).pt(px(8.)).pb(px(6.)).border_b_2().border_color(under)
            .font(mono()).text_size(crate::scale::tpx(11.)).cursor_pointer().text_color(c(if on { "text" } else { "dim" })).hover(|s| s.text_color(c("text")))
            .child(label).child(div().text_color(c("faint")).child(n.to_string()))
            .on_click(cx.listener(move |_, _, _, cx| { *MAIL_FILTER.lock().unwrap() = id; cx.notify(); }))
    };
    let bar = div().flex().items_center().gap_4().px_3().border_b_1().border_color(c("line"))
        .child(chip(cx, "all", crate::i18n::t("push.mail.all"))).child(chip(cx, "unread", crate::i18n::t("push.mail.unread"))).child(chip(cx, "act", crate::i18n::t("push.mail.act")));
    let word = |id: String, label: String, hot: &'static str| div().id(SharedString::from(id)).flex_shrink_0().font(mono()).text_size(crate::scale::tpx(11.)).text_color(c("dim")).cursor_pointer().hover(move |s| s.text_color(c(hot))).child(label);
    let kind_w = px(58. * crate::scale::s());

    let mut list_el = div().flex().flex_col();
    let filtered: Vec<&Value> = items.iter().copied().filter(|m| mail_shown(m, cur)).collect();
    if filtered.is_empty() { list_el = list_el.child(note(light, &crate::i18n::t("push.mail.none"))); }
    for (idx, m) in filtered.iter().enumerate() {
        let unread = m["unread"] == true;
        let (klabel, ktone) = mail_kind_badge(&string(m, "kind"));
        let status = string(m, "status");
        let (conv_id, thread) = (string(m, "id"), string(m, "thread"));
        let is_act = m["want"] == "act" && status != "done";
        let mut top = div().w_full().min_w_0().flex().items_center().gap(px(8.))
            .child(div().w(kind_w).flex_shrink_0().font(mono()).text_size(crate::scale::tpx(10.)).font_weight(FontWeight::BOLD).text_color(c(ktone)).child(klabel))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(12.5)).text_color(c(if status == "done" { "dim" } else { "text" })).when(unread, |d| d.font_weight(FontWeight::SEMIBOLD)).child(string(m, "subject")))
            .children(is_act.then(|| div().flex_shrink_0().font(mono()).text_size(crate::scale::tpx(10.)).font_weight(FontWeight::BOLD).text_color(c("warn")).child(crate::i18n::t("push.mail.act.caps"))))
            .children((status == "snoozed").then(|| div().flex_shrink_0().font(mono()).text_size(crate::scale::tpx(10.)).text_color(c("faint")).child(crate::i18n::t("push.mail.snoozed"))))
            .child(div().flex_shrink_0().font(mono()).text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(format!("{} · {}", m["n"], string(m, "ago"))));
        if !thread.is_empty() {
            let u = format!("backplane://thread/{thread}");
            top = top.child(word(format!("mail-open-{idx}"), crate::i18n::t("push.mail.open"), "accent").on_click(cx.listener(move |this, _, _, cx| { this.go("link-open", u.clone(), cx); })));
        }
        if status != "done" && !conv_id.is_empty() {
            let cid = conv_id.clone();
            top = top.child(word(format!("mail-done-{idx}"), crate::i18n::t("push.mail.done"), "ok").on_click(cx.listener(move |this, _, _, cx| { let _ = this.tx.try_send(act("mail-done", &cid)); cx.notify(); })));
        }
        // the first words under the subject, unless they are the subject again (a conversation of one message): then who sent it
        let head = string(m, "head"); let line = if head == string(m, "subject") { string(m, "from") } else { mail_line(&string(m, "from"), &head) };
        list_el = list_el.child(
            div().id(SharedString::from(format!("mail-row-{idx}"))).w_full().min_w_0().flex().items_start().gap(px(8.)).px_3().py(px(7.)).border_b_1().border_color(c("line")).hover(|s| s.bg(c("panel")))
                .child(div().pt(px(5.)).flex_shrink_0().child(div().size(px(6.)).when(unread, |d| d.bg(c("accent")))))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).child(top)
                    .children((!line.is_empty()).then(|| div().w_full().min_w_0().pl(kind_w + px(8.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(line))))
        );
    }
    div().flex().flex_col().child(bar).child(list_el)
        .children((total as usize > items.len()).then(|| div().p_3().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(tf("gpui.bots.mail.older", &[("n", (total as usize - items.len()).into())])))).into_any_element()
}

fn space_block(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, b: &Value, key: String) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let strs = |v: &Value| -> Vec<String> { v.as_array().into_iter().flatten().map(|x| x.as_str().map(str::to_string).unwrap_or_else(|| x.to_string())).collect() };
    match b["type"].as_str().unwrap_or("") {
        "heading" => div().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(16.)).child(string(b, "text")).into_any_element(),
        "text" => div().child(string(b, "text")).into_any_element(),
        "stat" => div().flex().flex_col().child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(string(b, "label"))).child(div().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(20.)).child(string(b, "value"))).child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(string(b, "hint"))).into_any_element(),
        "progress" => { let v = b["value"].as_f64().unwrap_or(0.).clamp(0., 1.) as f32;
            div().flex().flex_col().gap_1().child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(format!("{} {}%", string(b, "label"), (v * 100.) as u32)))
                .child(div().h(px(6.)).w_full().bg(c("line")).child(div().h_full().w(relative(v)).bg(c("accent")))).into_any_element() }
        "list" => div().flex().flex_col().children(strs(&b["items"]).into_iter().map(|t| div().child(format!("• {t}"))).collect::<Vec<_>>()).into_any_element(),
        "kv" => div().flex().flex_col().children(arr(b, "rows").map(|r| { let p = strs(r); div().flex().gap_2().child(div().w(crate::scale::tpx(140.)).text_color(c("dim")).child(p.first().cloned().unwrap_or_default())).child(p.get(1).cloned().unwrap_or_default()) }).collect::<Vec<_>>()).into_any_element(),
        "table" => div().flex().flex_col().child(div().flex().gap_3().font_weight(FontWeight::BOLD).children(strs(&b["head"]).into_iter().map(|h| div().w(crate::scale::tpx(120.)).child(h)).collect::<Vec<_>>()))
            .children(arr(b, "rows").map(|r| div().flex().gap_3().children(strs(r).into_iter().map(|x| div().w(crate::scale::tpx(120.)).child(x)).collect::<Vec<_>>())).collect::<Vec<_>>()).into_any_element(),
        "button" => btn(cx, light, key, string(b, "label"), false, space_cmd, format!("{}{SEP}", string(b, "action"))),
        "input" => { let action = string(b, "action");
            div().flex().flex_col().gap_1().child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(string(b, "label")))
                .child(div().flex().gap_2().items_end().child(div().flex_1().children(field_box(light, fields, &format!("sp.{action}"))))
                    .child(div().id(SharedString::from(format!("{key}-send"))).px_2().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1().bg(c("accent")).text_color(c("on-accent")).border_color(c("accent")).child(trs("Send"))
                        .on_click(cx.listener(move |this, _, _, cx| send_space(this, &action, cx))))).into_any_element() }
        "divider" => div().h(px(1.)).w_full().bg(c("line")).into_any_element(),
        "row" => { let kids: Vec<AnyElement> = arr(b, "blocks").enumerate().map(|(i, k)| space_block(cx, light, fields, k, format!("{key}-{i}"))).collect(); div().flex().gap_3().children(kids).into_any_element() }
        _ => div().into_any_element(),
    }
}

fn space_page(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, bot: &Value) -> AnyElement {
    let sp = &bot["space"];
    if !sp.is_object() { return note(light, &if bot["spacePage"] == true { trs("This space is a web page; it is shown in the phone apps.") } else { trs("No space yet. A space is a page this bot keeps for you; ask it in Chat to make one.") }); }
    let blocks: Vec<AnyElement> = arr(sp, "blocks").enumerate().map(|(i, b)| space_block(cx, light, fields, b, format!("sp-{i}"))).collect();
    div().flex().flex_col().gap_2().p_3().children((!string(sp, "title").is_empty()).then(|| div().font_weight(FontWeight::BOLD).text_size(crate::scale::tpx(18.)).child(string(sp, "title")))).children(blocks).into_any_element()
}

fn settings_page(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, bot: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let row = |k: &str, v: String| div().flex().flex_col().gap_1().child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(k.to_string())).child(div().child(v));
    let (id, field) = (string(bot, "id"), persona_field(&string(bot, "id")));
    // its name and cat: the control setup's Meet your bots draws (screens/catpick.rs, the hub's `catpick`); an older hub sends none: the name as words
    let name = if bot["catpick"].is_object() { super::catpick::view(cx, light, fields, &bot["catpick"], 700.) } else { row(&trs("Name"), string(bot, "name")).into_any_element() };
    // (as tall as the pane at least: the paw is at its foot)
    div().flex_grow().flex_shrink_0().flex().flex_col().gap_3().p_3().child(name)
        .child(div().flex().flex_col().gap_1().child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(trs("Persona"))).children(field_box_h(light, fields, &field, 96.)))
        .child(div().flex().gap_2().child(div().id("bot-save").px_2().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1().bg(c("accent")).text_color(c("on-accent")).border_color(c("accent")).child(trs("Save"))
            .on_click(cx.listener(move |this, _, _, cx| save_persona(this, &id, cx)))))
        .children(crate::approval_cards_view::refusal_line(light, &format!("persona:{}", string(bot, "id"))))
        .children(bot["mode"].is_string().then(|| mode_row(cx, light, bot["mode"] == "coordinator")))
        .children(bot["recall"].is_object().then(|| recall_row(cx, light, &bot["recall"]))) // only with the flag on (Settings > Agents)
        .child(row(&trs("Created"), string(bot, "created")))
        .children(delete_button(cx, light, bot))
        .child(super::catlounge::paw(cx, light, &string(bot, "id"))).into_any_element()
}
/// The bot whose Delete bot was clicked: its confirm is open (Delete bot or Cancel) until one is pressed or another bot's page arms its own.
static BOT_DEL: std::sync::Mutex<Option<(String, std::time::Instant)>> = std::sync::Mutex::new(None);
/// Delete bot's confirm, as the hub words it (`delete.ask`: the bot by name and what goes with it; bots/api.rs `delete_ask`) and what its yes sends.
#[derive(Debug, PartialEq)]
pub struct DeleteAsk { pub label: String, pub title: String, pub body: String, pub yes: String, pub action: String, pub value: String }
/// The hub's Delete bot (`delete`: a bot of this hub that is not the uberbot), None when it offers none. An older hub sends no `ask`: its title
/// names the bot and the body stays empty (that hub removes only the bot).
pub fn delete_ask(bot: &Value) -> Option<DeleteAsk> {
    let d = &bot["delete"]; let (action, value) = (string(d, "action"), string(d, "value"));
    if action.is_empty() || value.is_empty() { return None }
    let label = string(d, "label"); let a = &d["ask"];
    let title = Some(string(a, "title")).filter(|t| !t.is_empty()).unwrap_or_else(|| crate::i18n::tf("native.bot.delete.ask", &[("name", string(bot, "name").into())]));
    let yes = Some(string(a, "yes")).filter(|t| !t.is_empty()).unwrap_or_else(|| label.clone());
    Some(DeleteAsk { label, title, body: string(a, "body"), yes, action, value })
}
/// A press on Delete bot's controls: "open" arms this bot's confirm, "yes" deletes (only while it is armed for this bot), "no" shuts it.
/// (armed after, delete now)
pub fn delete_press(armed: Option<&str>, bot: &str, what: &str) -> (Option<String>, bool) {
    match what { "open" => (Some(bot.to_string()), false), "yes" if armed == Some(bot) => (None, true), "yes" => (armed.map(str::to_string), false), _ => (None, false) }
}
/// Delete bot at the foot of Settings, when the hub offers it. It asks first: the hub's confirm (the bot by name, what goes with it), Delete bot or Cancel.
fn delete_button(cx: &mut Context<Backplane>, light: bool, bot: &Value) -> Option<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    let ask = delete_ask(bot)?;
    let armed = BOT_DEL.lock().map_or(false, |g| g.as_ref().is_some_and(|(v, _)| v == &ask.value));
    fn press(what: &'static str, value: String, action: String) -> impl Fn(&mut Backplane, &ClickEvent, &mut Window, &mut Context<Backplane>) + 'static {
        move |this, _, _, cx| {
            let go = BOT_DEL.lock().map_or(false, |mut g| { if what == "yes" && g.as_ref().is_some_and(|(_, t)| super::confirm::early(*t)) { return false }
                let (next, go) = delete_press(g.as_ref().map(|x| x.0.as_str()), &value, what);
                *g = next.map(|v| (v, std::time::Instant::now())); go });
            if go { let _ = this.tx.try_send(act(&action, &value)); }
            cx.notify();
        }
    }
    let btn = |id: &'static str, probe: &'static str, label: String, bad: bool| crate::ui::with_rect(div().id(id), move || probe.to_string()).px_2().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1()
        .when(bad, |x| x.border_color(c("bad")).bg(c("bad")).text_color(c("on-accent"))).when(!bad, |x| x.border_color(c("line")).bg(c("raise")).text_color(c("text")).hover(|s| s.bg(c("panel")))).child(label);
    let foot = div().pt_3().mt_2().border_t_1().border_color(c("line")).flex().flex_col().gap_2();
    if !armed {
        /* i18n-ok: a ctl id */ let open = crate::ui::with_rect(div().id("bot-delete"), || "ui:Delete bot".to_string()).px_2().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1().border_color(c("bad"))
            .bg(c("raise")).text_color(c("bad")).hover(|s| s.bg(c("panel"))).child(trs(&ask.label)).on_click(cx.listener(press("open", ask.value.clone(), ask.action.clone())));
        return Some(foot.child(div().flex().child(open)).into_any_element())
    }
    Some(foot.child(div().font_weight(FontWeight::BOLD).child(trs(&ask.title)))
        .children((!ask.body.is_empty()).then(|| div().text_color(c("dim")).child(trs(&ask.body))))
        /* i18n-ok: ctl ids */ .child(div().flex().gap_2().child(btn("bot-delete-yes", "ui:Delete bot yes", trs(&ask.yes), true).on_click(cx.listener(press("yes", ask.value.clone(), ask.action.clone()))))
            /* i18n-ok: a ctl id */ .child(btn("bot-delete-no", "ui:Delete bot cancel", crate::i18n::t("common.cancel"), false).on_click(cx.listener(press("no", ask.value.clone(), ask.action.clone())))))
        .into_any_element())
}
/// Settings' long work (the hub's bots/own.rs): in threads of the bot's own, so its chat stays free, or in its chat.
fn mode_row(cx: &mut Context<Backplane>, light: bool, own: bool) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    div().flex().flex_col().gap_1().child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(t("gpui.bots.mode")))
        .child(div().flex().gap_2().items_center()
            .child(btn(cx, light, "bot-mode-own".into(), t("gpui.bots.mode.own"), own, mode_cmd, "coordinator".to_string()))
            .child(btn(cx, light, "bot-mode-chat".into(), t("gpui.bots.mode.chat"), !own, mode_cmd, "worker".to_string()))).into_any_element()
}
fn mode_cmd(v: &str) -> Command { act("bot-mode", v) }
/// Settings' infinite context (the hub's bots/recall): the switch, and how far the memory tree is written.
fn recall_row(cx: &mut Context<Backplane>, light: bool, r: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let on = r["on"] != false;
    let label = if on { t("gpui.bots.recall.on") } else { t("gpui.bots.recall.off") };
    // with the hub's progress (its bars say the lines written and what is left) the old words would count the same lines differently
    let stats = if r["progress"].is_object() { String::new() } else { match (r["messages"].as_u64(), r["lines"].as_u64(), r["left"].as_u64()) { (Some(m), Some(l), Some(n)) => tf("gpui.bots.recall.stats", &[("messages", m.into()), ("lines", l.into()), ("left", n.into())]), _ => String::new() } };
    div().flex().flex_col().gap_1().child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(t("gpui.bots.recall")))
        .child(div().flex().gap_2().items_center().child(btn(cx, light, "recall-toggle".into(), label, on, recall_cmd, (if on { "off" } else { "on" }).to_string()))
            .child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(stats)))
        .children(recall_progress(light, &r["progress"]))
        .child(div().max_w(px(520.)).text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(t("gpui.bots.recall.note"))).into_any_element()
}
/// A meter's fill, 0..1, from the hub's numbers (`done` of `total`).
pub fn fill(done: &Value, total: &Value) -> f64 { match (done.as_f64(), total.as_f64()) { (Some(d), Some(t)) if t > 0. => (d / t).clamp(0., 1.), (Some(_), Some(_)) => 1., _ => 0. } }
/// The memory tree's progress (the hub's bots/recall/progress.rs): the lines written of the tree's, caught up, behind or held with its retry
/// time, and the view against its limit. Every word is the hub's.
fn recall_progress(light: bool, p: &Value) -> Option<AnyElement> {
    if !p.is_object() { return None }
    let c = |n: &str| theme::color(light, n);
    let meter = |f: f64, tone: &str| div().w(px(320.)).h(px(6.)).flex_shrink_0().bg(c("line")).child(div().h_full().w(px(super::halt::meter_w(320., f))).bg(c(tone)));
    let held = p["state"] == "held";
    let tone = if held { "warn" } else if p["state"] == "caught" { "ok" } else { "accent" };
    let words = |a: &str, b: &str| div().flex().gap_2().text_size(crate::scale::tpx(11.)).child(div().text_color(c(if held && a == "status" { "warn" } else { "text" })).child(trs(&string(p, a)))).child(div().text_color(c("faint")).child(trs(&string(p, b))));
    Some(crate::ui::with_rect(div().id("recall-progress"), || "bot:recall-progress".to_string()).flex().flex_col().gap_1().mt_1()
        .child(meter(fill(&p["done"], &p["total"]), tone)).child(words("status", "lines"))
        .child(meter(fill(&p["view"], &p["viewMax"]), if p["over"] == true { "warn" } else { "dim" })).child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(trs(&string(p, "viewLine"))))
        .into_any_element())
}
fn recall_cmd(v: &str) -> Command { act("recall-toggle", v) }
/// The persona box of one bot: its name carries the bot, so another bot's page never shows this one's text.
pub fn persona_field(bot: &str) -> String { format!("bp.{bot}") }
/// Settings' Save: the persona goes to the hub as `bots.edit` (the name is the bot's for good).
pub fn save_persona(this: &mut Backplane, bot: &str, cx: &mut Context<Backplane>) {
    let Some(input) = this.screens.fields.get(&persona_field(bot)).map(|s| s.input.clone()) else { return };
    let text = input.read(cx).content.to_string();
    crate::approval_cards_view::clear_refusal(&format!("persona:{bot}")); cx.notify();
    let _ = this.tx.try_send(Command::Rpc("bots.edit".into(), super::settings::Secret(serde_json::json!({"bot": bot, "persona": text})), "botedit"));
}
/// The answer to that Save (`hub::answer_text`): a refusal is kept for the page of the bot it was for. One that never reached the hub has plain words and
/// names no bot: it is the one on show (`shown`).
pub fn persona_answered(ok: bool, answer: &str, shown: &str) {
    if ok { return }
    let v: Value = serde_json::from_str(answer).unwrap_or(Value::Null);
    let (bot, why) = (v["asked"]["bot"].as_str().unwrap_or(shown), v["error"].as_str().unwrap_or(answer));
    crate::approval_cards_view::keep_refusal("persona", "bot", &json!({"ok": false, "error": why, "asked": {"bot": bot}}));
}

/// What the last webhook request answered: a new hook's secret (once), or a token and where to post. Shown on the Hooks tab of the bot it was asked for
/// until the next one, or until that page is left.
#[derive(Default)]
struct Reveal { bot: String, what: Value, /** its page has been on show with it */ seen: bool }
static REVEAL: std::sync::Mutex<Option<Reveal>> = std::sync::Mutex::new(None);
/// What a webhook request answered. The hub's replies for these are flat, like the secret ones: `{t, id, ok, tokenHook, token, tokenUrl}`, no `result`. What it reveals goes to the screen only: never a log line.
/// `asked` is the bot it was for (`hub::asked_for`).
pub fn hook_answer(reply: &Value) -> Value {
    let mut o = if reply["result"].is_object() { reply["result"].clone() } else { reply.clone() }.as_object().cloned().unwrap_or_default();
    for k in ["t", "id", "ok"] { o.remove(k); }
    if reply["ok"] != true { o = json!({"error": super::settings::reply_error(reply)}).as_object().cloned().unwrap_or_default(); }
    if reply["asked"].is_object() { o.insert("asked".into(), reply["asked"].clone()); }
    Value::Object(o)
}
/// The answer for the page of its bot. One that never reached the hub has plain words and names no bot: it is the one on show (`shown`).
fn revealed(ok: bool, answer: &str, shown: &str) -> Reveal {
    let mut what: Value = serde_json::from_str(answer).ok().filter(Value::is_object).unwrap_or_else(|| json!({"error": answer}));
    let asked = what.as_object_mut().and_then(|o| o.remove("asked")).unwrap_or_default();
    /* i18n-ok: drawn through tr */ if !ok && what["error"].as_str().is_none_or(str::is_empty) { what["error"] = json!("The hub refused it."); }
    Reveal { bot: asked["bot"].as_str().unwrap_or(shown).to_string(), what, seen: false }
}
/// At each picture: what was on show goes with its page; one that came while the person was elsewhere waits for its own.
pub fn reveal_follows(data: &Value) { follows(&mut REVEAL.lock().unwrap(), &data["bot"]) }
fn follows(r: &mut Option<Reveal>, bot: &Value) {
    let Some(x) = r else { return };
    if bot["tab"] == "hooks" && bot["id"] == x.bot.as_str() { x.seen = true } else if x.seen { *r = None }
}
/// The answer of `bots.hook` / `bots.hook_token` (the hub hands the whole reply on for these tags).
pub fn hook_done(this: &mut Backplane, _tag: &str, ok: bool, why: &str, cx: &mut Context<Backplane>) {
    let r = revealed(ok, why, &string(&this.data["bot"], "id")); let here = this.data["bot"]["id"] == r.bot.as_str();
    *REVEAL.lock().unwrap() = Some(r); reveal_follows(&this.data);
    if ok && here { if let Some(input) = this.screens.fields.get("hk.name").map(|s| s.input.clone()) { input.update(cx, |i, cx| i.set(String::new(), cx)); } }
    let _ = this.tx.try_send(act("hook-refresh", "")); cx.notify();
}
fn new_hook(this: &mut Backplane, bot: &str, cx: &mut Context<Backplane>) {
    let name = this.screens.fields.get("hk.name").map(|s| s.input.read(cx).content.trim().to_string()).unwrap_or_default();
    let _ = this.tx.try_send(Command::Rpc("bots.hook".into(), super::settings::Secret(json!({"bot": bot, "name": if name.is_empty() { "webhook".to_string() } else { name }})), "hook-new")); cx.notify();
}
fn hook_token(this: &mut Backplane, hook: &str, op: &str, cx: &mut Context<Backplane>) {
    if op != "show" && !super::confirm::accept(cx, format!("token:{op}:{hook}")) { return }
    let bot = string(&this.data["bot"], "id"); // (for the answer: whose page it goes on)
    let _ = this.tx.try_send(Command::Rpc("bots.hook_token".into(), super::settings::Secret(json!({"hook": hook, "op": op, "bot": bot})), "hook-token")); cx.notify();
}
fn chip(cx: &mut Context<Backplane>, light: bool, id: String, label: &str, accent: bool, f: impl Fn(&mut Backplane, &mut Context<Backplane>) + 'static) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let d = div().id(SharedString::from(id)).px_2().py_1().text_size(crate::scale::tpx(12.)).cursor_pointer().border_1();
    let d = if accent { d.bg(c("accent")).text_color(c("on-accent")).border_color(c("accent")) } else { d.bg(c("raise")).border_color(c("line")).hover(|s| s.bg(c("panel"))) };
    d.child(label.to_string()).on_click(cx.listener(move |this, _, _, cx| f(this, cx))).into_any_element()
}
/// The registered controls of the bots page (the e2e harness's `click`), named as the elements are: the new-bot form's `prov-<i>`, `form-go`, `form-cancel`;
/// a bot's `btab-<i>` and `bsub-<i>`; the Webhooks tab's `hook-new` and each hook's `hook-tok-<i>`, `hook-new-tok-<i>`, `hook-no-tok-<i>`, `hook-<i>` (Revoke).
pub fn controls(data: &Value) -> Vec<(String, String, crate::script::Ctl)> {
    use crate::script::Ctl;
    let mut out = vec![];
    let a = |a: &str, v: &str| Ctl::Bot("act".into(), format!("{a}{SEP}{v}"));
    let nb = &data["newBot"];
    if nb.is_object() {
        /* i18n-ok: e2e control labels */ for (i, p) in providers(nb).iter().enumerate() { out.push((format!("prov-{i}"), p.label.clone(), a("bfield", &format!("provider{SEP}{}", p.provider)))); }
        /* i18n-ok: e2e control labels */ out.push(("form-go".into(), "Create".into(), a("bot-create", ""))); out.push(("form-cancel".into(), trs("Cancel"), a("form-close", "@bnew")));
    }
    let bot = &data["bot"];
    if bot["kind"] != "bot" { return out }
    /* i18n-ok: e2e control labels */ for (i, t) in tabs(bot, "tabs").into_iter().enumerate() { out.push((format!("btab-{i}"), t.label, a("bot-tab", &t.id))); }
    /* i18n-ok: e2e control labels */ for (i, t) in subtabs(bot).into_iter().enumerate() { out.push((format!("bsub-{i}"), t.label, a("bot-tab", &t.id))); }
    if bot["tab"] == "hooks" {
        /* i18n-ok: e2e control labels */ out.push(("hook-new".into(), "New webhook".into(), Ctl::Bot("hook-new".into(), string(bot, "id"))));
        for (i, h) in arr(bot, "hooks").enumerate() {
            let id = string(h, "id");
            /* i18n-ok: e2e control labels */ for (c, label, op) in [("hook-tok", "Token", "show"), ("hook-new-tok", "New token", "new"), ("hook-no-tok", "No token", "off")] { out.push((format!("{c}-{i}"), label.into(), Ctl::Bot("hook-token".into(), format!("{op}{SEP}{id}")))); }
            /* i18n-ok: e2e control labels */ out.push((format!("hook-{i}"), "Revoke".into(), a("hook-revoke", &id)));
        }
    }
    out
}
/// A registered control's press: what its element's click does.
pub fn press(this: &mut Backplane, kind: &str, v: &str, cx: &mut Context<Backplane>) {
    let (x, y) = v.split_once(SEP).unwrap_or((v, ""));
    match kind {
        "act" => { super::settings::flush_fields(this); let _ = this.tx.try_send(act(x, y)); cx.notify(); }
        "hook-new" => new_hook(this, v, cx),
        "hook-token" => hook_token(this, y, x, cx),
        _ => {}
    }
}
/// The Webhooks tab: a name and New webhook, what the last request revealed (a secret is shown once), then each hook with its token controls and Revoke.
fn hooks_page(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, bot: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let bot_id = string(bot, "id");
    let mut col = div().flex().flex_col();
    col = col.child(div().flex().gap_2().items_center().px_3().py_2().border_b_1().border_color(c("line"))
        .children(field_box(light, fields, "hk.name")).child(chip(cx, light, "hook-new".into(), &trs("New webhook"), true, move |t, cx| new_hook(t, &bot_id, cx))));
    let r = REVEAL.lock().unwrap().as_ref().filter(|r| bot["id"] == r.bot.as_str()).map(|r| r.what.clone()).unwrap_or_default();
    if r.is_object() {
        let line = |k: &str, v: String| div().flex().gap_2().child(div().w(crate::scale::tpx(80.)).text_color(c("dim")).child(k.to_string())).child(div().child(v));
        let mut box_ = div().flex().flex_col().gap_1().px_3().py_2().border_b_1().border_color(c("line")).bg(c("raise")).text_size(crate::scale::tpx(12.));
        if let Some(e) = r["error"].as_str() { box_ = box_.child(div().child(trs(e))); }
        if let Some(s) = r["secret"].as_str() { box_ = box_.child(div().font_weight(FontWeight::BOLD).child(trs("Webhook made. Keep its secret: it is shown only now."))).child(line(&trs("Secret"), s.into())).child(line(&trs("Path"), string(&r, "path"))); }
        if r["tokenHook"].is_string() { box_ = box_.child(line(&trs("Token"), if string(&r, "token").is_empty() { t("gpui.bots.token.off") } else { string(&r, "token") })).child(line(&trs("Post to"), string(&r, "tokenUrl"))); }
        col = col.child(box_);
    }
    let items: Vec<&Value> = arr(bot, "hooks").collect();
    if items.is_empty() { return col.child(div().p_3().text_color(c("dim")).child(trs("No webhooks."))).into_any_element(); }
    col.children(items.into_iter().enumerate().map(|(i, h)| {
        let (a, b, d) = (string(h, "id"), string(h, "id"), string(h, "id"));
        div().flex().gap_2().items_center().px_3().py_2().border_b_1().border_color(c("line"))
            .child(div().font_weight(FontWeight::BOLD).child(string(h, "name"))).child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(string(h, "path")))
            .child(div().flex_1()).child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(tf("gpui.bots.hook.calls", &[("n", h["count"].as_u64().unwrap_or(0).into())])))
            .child(chip(cx, light, format!("hook-tok-{i}"), &trs("Token"), false, move |t, cx| hook_token(t, &a, "show", cx)))
            .child(chip(cx, light, format!("hook-new-tok-{i}"), &super::confirm::label(cx, &format!("token:new:{b}"), trs("New token")), false, move |t, cx| hook_token(t, &b, "new", cx)))
            .child(chip(cx, light, format!("hook-no-tok-{i}"), &super::confirm::label(cx, &format!("token:off:{d}"), trs("No token")), false, move |t, cx| hook_token(t, &d, "off", cx)))
            .child(btn(cx, light, format!("hook-{i}"), trs("Revoke"), false, hook_revoke, string(h, "id"))).into_any_element()
    }).collect::<Vec<_>>()).into_any_element()
}

pub(super) fn room_composer(cx: &mut Context<Backplane>, light: bool, fields: &HashMap<String, FieldSlot>, bot: &Value, attacher: &super::attach::Attacher, imgs: &super::images::Images) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let room = bot["kind"] == "room";
    let (field, action) = if room { ("rpost", "room-post") } else { ("rtext", "remote-send") };
    let input = div().flex_1().min_w_0().flex().flex_col().px_2().py_1()
        .border_1().border_color(c("line")).bg(c("view"))
        .children(fields.get(field).map(|s| s.input.clone()));
    let send = div().id("talk-send").flex_none().px_3().py_1().text_size(crate::scale::tpx(12.))
        .cursor_pointer().border_1().bg(c("accent")).text_color(c("on-accent"))
        .border_color(c("accent")).child(trs("Send"))
        .on_click(cx.listener(move |this, _, _, cx| send_post(this, field, action, cx)));
    crate::ui::composer_dock().border_color(c("line"))
        .child(crate::ui::composer_column()
            .when(room, |col| col.children(super::queue::strip(cx, light, &Value::Null, bot["unsentRows"].as_array().map_or(&[][..], Vec::as_slice))))
            .when(room, |col| col.children(super::attach::chips(cx,light,attacher,imgs,bot)))
            .child(div().w_full().flex().gap_2().items_end()
                .when(room, |row| row.child(div().id("room-attach").flex_none().p_1().cursor_pointer()
                    .child(crate::art::icon("paperclip",16.,c("dim")))
                    .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx)))))
                .child(input).child(send))).into_any_element()
}

/// The name a post's row goes by: its id; one without goes by its place (timeline.rs `row_at` reads both).
fn post_key(post: &Value, i: usize) -> String { post["id"].as_str().filter(|s| !s.is_empty()).map_or_else(|| format!("talk-{i}"), str::to_string) } // i18n-ok: a row's key

/// A room's (or a linked machine's bot's) list follows its posts: another room starts at its end, new posts leave the reader where they read.
/// What came while another page was open comes in the same way, so the reader is back where they were.
pub fn sync_list(screens: &mut super::Screens, bot: &Value) {
    let posts = bot["posts"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut sigs = super::swarm::post_sigs(posts, &HashMap::new());
    for (i, s) in sigs.iter_mut().enumerate() { s.id = post_key(&posts[i], i); }
    let key = format!("{}:{}", string(bot, "kind"), string(bot, "id")); // i18n-ok: a list's key
    if screens.room_list_key != key { screens.room_list.reset(posts.len()); screens.room_list_key = key; }
    else { super::swarm::posts_changed(&screens.room_list, &screens.room_post_sigs, &sigs); }
    screens.room_post_sigs = sigs;
}

impl Backplane {
    /// One post of a plain room or of a linked machine's bot. The list draws only those on screen.
    pub(super) fn talk_row(&mut self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let light = self.light();
        let c = |n: &str| theme::color(light, n);
        let bot = &self.data["bot"];
        let Some(raw) = bot["posts"].as_array().and_then(|a| a.get(i)).cloned() else { return div().into_any_element() };
        // Delete on a room's posts (msgdel.rs): the person's and the bots', in a room of this machine
        let room = if bot["kind"] == "room" { string(bot, "id") } else { String::new() };
        let reg = self.screens.reg.clone();
        let p = post(&raw);
        let who = if p.mine { trs("You") } else { p.from.clone() };
        let pid = post_key(&raw, i);
        reg.borrow_mut().enter(i, &pid);
        let blocks_rc = match raw["blocks"].as_array() {
            Some(b) if !b.is_empty() => self.screens.parsed.get(&pid, &p.text, b),
            _ => std::rc::Rc::new(super::md::plain_fallback_scoped(&p.text, false)),
        };
        let (imgs, target) = (&self.screens.images, self.screens.attacher.target.as_ref());
        let mut body_els = super::timeline::chat_blocks(cx, &reg, light, &blocks_rc, &pid, imgs, target);
        let images = super::timeline::images(cx, light, &raw["images"], &pid, target, imgs);
        let has_media = images.is_some();
        body_els.extend(images);
        let post_id = string(&raw, "id");
        let group = SharedString::from(format!("post-{i}"));
        let cid = SharedString::from(format!("talk-msg-{i}-{post_id}"));
        let done = super::copyable::just_copied(&cid);
        let copy_txt = p.text.clone();
        let copy_btn = div().id(SharedString::from(format!("talk-copy-{i}"))).px_1().cursor_pointer()
            .text_size(crate::scale::tpx(11.)).text_color(c(if done { "ok" } else { "faint" })).hover(|s| s.text_color(c("text")))
            .when(!done && !p.mine, |d| d.invisible().group_hover(group.clone(), |s| s.visible()))
            .flex().items_center().gap_1()
            .child(crate::art::icon(if done { "check" } else { "copy" }, 11., c(if done { "ok" } else { "faint" })))
            /* i18n-ok: drawn through trs */ .child(trs(if done { "Copied" } else { "Copy" }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| { cx.stop_propagation(); super::copyable::copy(&cid, &copy_txt, window, cx); });
        let del = super::msgdel::post_deletable(&room, &post_id, &p.from).then(|| crate::ui::delete_tool(cx, light, &self.screens.delete_ask, super::msgdel::Target::Post { room: room.clone(), id: post_id.clone() }, group.clone()));
        let row = if p.mine {
            let mut foot = crate::ui::bubble_footer().gap_2()
                .text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(copy_btn).children(del);
            if !p.ago.is_empty() { foot = foot.child(crate::ui::flex_label().child(p.ago.clone())); }
            let wide = super::swarm::post_bubble_wide(&p.text, body_els.len(), has_media);
            let row = if wide {
                let mut bubble = crate::ui::bubble_frame(true).bg(c("raise")).border_color(c("line"));
                for (bi, el) in body_els.into_iter().enumerate() {
                    bubble = bubble.child(if bi == 0 { el } else { div().mt_2().child(el).into_any_element() });
                }
                div().w_full().group(group).child(bubble.child(div().mt_1().child(foot)))
            } else {
                let mut bubble = crate::ui::bubble_frame(false).bg(c("raise")).border_color(c("line"));
                for el in body_els { bubble = bubble.child(el); }
                div().w_full().group(group).child(crate::ui::snug_bubble_column().child(bubble.child(foot)))
            };
            row
        } else {
            div().group(group).flex().flex_col().gap_2().border_l_2().border_color(c("rule")).pl_3()
                .child(div().flex().items_center().gap_2()
                    .child(crate::ui::flex_label().font_weight(FontWeight::BOLD).child(who))
                    .child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(p.ago.clone()))
                    .child(div().flex_1()).child(copy_btn).children(del))
                .child(div().flex().flex_col().gap_1().children(body_els))
        };
        div().w_full().flex().justify_center().child(div().w(px(930.)).max_w_full().min_w_0().px_4().py_2().child(row)).into_any_element()
    }
}

fn talk_page(cx: &mut Context<Backplane>, chat: &mut super::chat::Feed, posts_list: &ListState, light: bool, fields: &HashMap<String, FieldSlot>, bot: &Value, field: &'static str, reg: &super::timeline::Reg, imgs: &super::images::Images, attacher: &super::attach::Attacher) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let posts = bot["posts"].as_array().map(Vec::as_slice).unwrap_or_default();
    let footer = chat.footer(cx, light, "posts-latest", format!("{}:{}", field, string(bot,"id")), posts, Some(posts_list.clone())); // i18n-ok: a list's key
    let rows = if posts.is_empty() {
        crate::ui::composer_column().mx_auto().text_color(c("dim")).child(trs("No messages yet.")).into_any_element()
    } else { list(posts_list.clone(), cx.processor(|this, i, _, cx| this.talk_row(i, cx))).flex_1().min_h_0().py_1().into_any_element() };
    let hover = reg.borrow().hover.clone();
    let viewport = div().id("posts").flex_1().min_h_0().relative().flex().flex_col()
        .on_mouse_down(MouseButton::Left, cx.listener(|this, e, w, cx| this.timeline_down(e, w, cx)))
        .on_mouse_down(MouseButton::Right, cx.listener(|this, e, w, cx| this.timeline_down(e, w, cx)))
        .on_mouse_move(cx.listener(|this, e, _, cx| this.timeline_move(e, cx)))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, e, w, cx| this.timeline_up(e, w, cx)))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|this, e, w, cx| this.timeline_up(e, w, cx)))
        .child(rows)
        // after the list has drawn its rows: the selection's ends among them, and the pictures they ask for
        .child(canvas({
            let (me, reg) = (cx.entity().downgrade(), reg.clone());
            move |_, window, cx| {
                let Some(this) = me.upgrade() else { return };
                { let rows = this.read(cx).active_rows(); reg.borrow_mut().resolve_by(|key| super::timeline::row_at(rows, key)); }
                super::timeline::poll_after_frame(&this, window, cx);
            }
        }, |_, _, _, _| {}).absolute().size_0())
        .child(super::scrollbar::bar("posts", super::scrollbar::Src::List(posts_list.clone()), light))
        .when(!hover.is_empty(), |d| d.child(crate::ui::link_address(light, &hover, px(0.))));
    div().w_full().flex_1().min_h_0().min_w_0().flex().flex_col().child(viewport).child(footer)
        .child(room_composer(cx, light, fields, bot, attacher, imgs)).into_any_element()
}

/// The page under a bot's tab strip, or a room's or remote bot's whole page; None for a bot's chat (the thread view) and for no bot.
pub fn page(cx: &mut Context<Backplane>, chat: &mut super::chat::Feed, posts_list: &ListState, light: bool, fields: &HashMap<String, FieldSlot>, bot: &Value, browser: Option<&Entity<crate::viewers::browser::BrowserPage>>, reg: &super::timeline::Reg, imgs: &super::images::Images, attacher: &super::attach::Attacher, lounge: Option<&Entity<super::catlounge::Lounge>>) -> Option<AnyElement> {
    let c = |n: &str| theme::color(light, n);
    let kind = bot["kind"].as_str().unwrap_or("");
    let header = |t: String| div().h(crate::scale::tpx(36.)).flex_shrink_0().px_3().flex().items_center().border_b_1().border_color(c("line")).font_weight(FontWeight::BOLD).child(t);
    let frame = |inner: AnyElement, top: f32, header: Option<Div>| div().id("bot-page").absolute().top(px(top)).left_0().right_0().bottom_0().occlude().bg(c("bg")).flex().flex_col().children(header).child(div().id("bot-body").flex_1().min_h_0().overflow_y_scroll()
        // Settings fills the pane, so that its last row is at the foot of it
        .when(bot["tab"] == "settings", |d| d.flex().flex_col()).child(inner)).into_any_element();
    match kind {
        // a swarm's room is the cached swarm part (screens::swarm::swarm_part)
        "room" if bot["swarm"].is_object() => None,
        "room" => {
            // a bots' exchange opened by its id: Keep this room makes it permanent (`roomPage.keep`); a closed one says so
            let keep = (bot["keep"] == true).then(|| div().ml_auto().font_weight(FontWeight::NORMAL).child(btn(cx, light, "room-keep".into(), trs("Keep this room"), false, keep_room, string(bot, "id"))));
            let closed = (bot["closed"] == true).then(|| div().px_3().py_1().text_size(crate::scale::tpx(12.)).text_color(c("dim")).border_b_1().border_color(c("line")).child(trs("This exchange between bots is over. It is kept for reference.")));
            // (the header's right end is the rail's Terminal button on this page, ui.rs `rail_tools_only`: the header's controls stop before it)
            Some(div().id("room-page").absolute().inset_0().occlude().bg(c("bg")).flex().flex_col().child(header(bot["title"].as_str().map(str::to_string).unwrap_or_else(|| string(bot, "name"))).pr(crate::scale::tpx(crate::ui::RAIL_TOOL_ROOM)).gap_2().children(super::badge::place(light, &bot["mark"], "", "room-head")).children(keep)).children(closed).child(talk_page(cx, chat, posts_list, light, fields, bot, "rpost", reg, imgs, attacher)).into_any_element())
        }
        "remote" => Some(div().id("remote-page").absolute().inset_0().occlude().bg(c("bg")).flex().flex_col().child(header(bot["title"].as_str().map(str::to_string).unwrap_or_else(|| string(bot, "name"))).pr(crate::scale::tpx(crate::ui::RAIL_TOOL_ROOM))).child(talk_page(cx, chat, posts_list, light, fields, bot, "rtext", reg, imgs, attacher)).into_any_element()),
        "bot" => {
            let tab = bot["tab"].as_str().unwrap_or("chat");
            let inner = match tab {
                "chat" => return None,
                "memory" => memory_page(cx, light, bot),
                "routines" => routines_page(cx, light, fields, bot),
                "hooks" => hooks_page(cx, light, fields, bot),
                "status" => status_page(light, bot),
                "mail" => mail_page(cx, light, bot),
                "space" => space_page(cx, light, fields, bot),
                // the secret under it (catlounge.rs) takes the whole page while the person is there
                "settings" if lounge.is_some() => return lounge.map(|l| div().id("bot-page").absolute().top(px(bar_h(bot))).left_0().right_0().bottom_0().occlude().child(l.clone()).into_any_element()),
                "settings" => settings_page(cx, light, fields, bot),
                // the bot's page as the hub last drew it (a picture, polled while shown); the person's clicks and keys into it, teach mode and the task runs are not here yet
                "browser" => match browser { Some(b) => div().size_full().child(b.clone()).into_any_element(), None => note(light, &trs("Connecting to the bot's browser page.")) },
                "tasks" => tasks_page(cx, light, fields, bot),
                other => div().p_3().text_color(c("dim")).child(tf("gpui.bots.page.notyet", &[("page", other.into())])).into_any_element(),
            };
            Some(frame(inner, bar_h(bot), None))
        }
        _ => None,
    }
}

#[cfg(test)]
mod hook_tests {
    use super::hook_answer; use core::prelude::v1::test;
    use serde_json::json;
    #[test] fn a_token_reply_is_read_flat_as_the_hub_sends_it() {
        let a = hook_answer(&json!({"t":"reply","id":7,"ok":true,"tokenHook":"h1","token":"tok","tokenUrl":"http://hub/hook/h1"}));
        assert_eq!(a, json!({"tokenHook":"h1","token":"tok","tokenUrl":"http://hub/hook/h1"}));
        assert_eq!(hook_answer(&json!({"t":"reply","id":7,"ok":true,"secret":"s1","secretFor":"h1"}))["secret"], "s1");
        assert_eq!(hook_answer(&json!({"t":"reply","id":7,"ok":true,"result":{"token":"x"}}))["token"], "x");
    }
}

#[cfg(test)]
mod tests {
    #[test] fn a_webhooks_secret_stands_on_its_own_bots_page_and_goes_with_it() {
        use super::{follows, hook_answer, revealed}; use crate::hub::asked_for; use serde_json::json;
        let page = |id: &str, tab: &str| json!({"kind": "bot", "id": id, "tab": tab});
        let mut x = json!({"t": "reply", "id": 7, "ok": true, "secret": "s1", "path": "/hook/h1"}); x["asked"] = asked_for("bots.hook", &json!({"bot": "a", "name": "n"})).unwrap();
        // it came while another bot's page was on show: kept for its own, and gone once that was left
        let mut r = Some(revealed(true, &hook_answer(&x).to_string(), "b")); assert_eq!(r.as_ref().unwrap().bot, "a"); assert_eq!(r.as_ref().unwrap().what, json!({"secret": "s1", "path": "/hook/h1"}));
        follows(&mut r, &page("b", "hooks")); assert!(r.is_some()); follows(&mut r, &page("a", "hooks")); assert!(r.is_some()); follows(&mut r, &page("a", "hooks")); assert!(r.is_some());
        for left in [page("b", "hooks"), page("a", "settings"), json!(null)] {
            let mut r = Some(revealed(true, &hook_answer(&x).to_string(), "a")); follows(&mut r, &page("a", "hooks")); follows(&mut r, &left); assert!(r.is_none(), "{left}");
        }
        // a refusal: the hub's words, on the page that asked; one that never reached the hub, on the one on show
        x = json!({"ok": false, "result": {"error": "no such webhook"}, "error": "no such webhook", "asked": {"bot": "a"}});
        let r = revealed(false, &hook_answer(&x).to_string(), "b"); assert_eq!((r.bot.as_str(), &r.what), ("a", &json!({"error": "no such webhook"})));
        let r = revealed(false, "the hub is away", "b"); assert_eq!((r.bot.as_str(), &r.what["error"]), ("b", &json!("the hub is away"))); // i18n-ok: test
        assert_eq!(revealed(false, "", "b").what["error"], "The hub refused it."); // i18n-ok: test
    }
    #[test] fn a_refused_persona_is_said_on_the_page_of_its_bot() {
        use crate::{approval_cards_view::{clear_refusal, refusal_at}, hub::{answer_text, asked_for}, i18n}; use serde_json::json;
        i18n::with_lang("en", || {
            let mut x = json!({"ok": false, "error": "no such bot"}); x["asked"] = asked_for("bots.edit", &json!({"bot": "b1", "persona": "kind"})).unwrap();
            super::persona_answered(false, &answer_text(&x), "b2"); assert!(refusal_at("persona:b1").unwrap().ends_with("no such bot")); assert_eq!(refusal_at("persona:b2"), None);
            super::persona_answered(false, "the hub is away", "b2"); assert!(refusal_at("persona:b2").unwrap().ends_with("the hub is away")); // i18n-ok: test
            clear_refusal("persona:b1"); super::persona_answered(true, "{}", "b1"); assert_eq!(refusal_at("persona:b1"), None);
        });
    }
    #[test] fn a_rooms_row_is_found_by_its_posts_id_and_one_without_by_its_place() {
        let posts = [serde_json::json!({"id": "a"}), serde_json::json!({"text": "from an older machine"}), serde_json::json!({"id": "c"})];
        for (i, p) in posts.iter().enumerate() { assert_eq!(super::super::timeline::row_at(&posts, &super::post_key(p, i)), Some(i)); }
        // the oldest dropped out: the same post is a row higher, and the one that went is nowhere
        assert_eq!(super::super::timeline::row_at(&posts[1..], "c"), Some(1));
        assert_eq!(super::super::timeline::row_at(&posts[1..], "a"), None);
        assert_eq!(super::super::timeline::row_at(&posts, "talk-9"), None);
    }
    use super::*;
    use core::prelude::v1::test;
    fn j(s: &str) -> Value { serde_json::from_str(s).unwrap() }
    #[test] fn forms_and_boxes_ask_for_the_fields_they_show() {
        let d = j(r#"{"newBot":{"name":"","hint":"Name","persona":"","provider":"claude","providers":[{"label":"Claude","provider":"claude","on":true}]},"newRoom":null,"bot":{"kind":"room","id":"r1"}}"#);
        assert_eq!(form_fields(&d).iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["name", "persona", "rpost"]);
        let u = j(r#"{"newBot":{"uber":true,"name":"","providers":[],"cat":{"fields":[{"name":"name"},{"name":"bcustom"}]}}}"#);
        assert_eq!(form_fields(&u).iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["name", "bcustom"], "Create Uberbot asks for a name and a colour");
        assert!(form_enter(&u, "name", false).is_some() && form_enter(&d, "name", false).is_none(), "only an uberbot may be left unnamed");
        let d = j(r#"{"newRoom":{"name":"x","picks":[]},"bot":{"kind":"remote"}}"#);
        assert_eq!(form_fields(&d).iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["rname", "rtext"]); assert!(form_fields(&Value::Null).is_empty());
        assert!(form_fields(&d).iter().all(|f| !f.vault && !f.secret));
    }
    #[test] fn room_images_are_sendable_and_render_as_media() {
        let room = json!({"kind":"room","id":"r1","attaching":[{"path":"abc.png","image":true}]});
        assert_eq!(super::super::attach::room_target(&room).as_deref(),Some("room:r1"));
        assert!(can_post(&room,"") && can_post(&room,"caption"));
        assert!(!can_post(&json!({"kind":"room"})," "));
        let posts = [json!({"id":"p","text":"","images":[{"url":"/message-image?entry=p&path=abc.png"}]})];
        let sigs = super::super::swarm::post_sigs(&posts,&HashMap::new());
        assert_eq!(sigs[0].imgs_len,1);
        assert!(super::super::swarm::post_bubble_wide("",0,true));
    }
    #[test] fn delete_bot_asks_first_with_the_hubs_words_and_only_yes_on_the_same_bot_deletes() {
        let page = j(r#"{"kind":"bot","id":"b1","name":"Bub","delete":{"label":"Delete bot","action":"bot-delete","value":"b1","ask":{"title":"Delete Bub?","body":"This removes Bub's threads, its routines and its home folder.","yes":"Delete bot"}}}"#);
        let a = delete_ask(&page).unwrap();
        assert_eq!((a.title.as_str(), a.body.as_str(), a.yes.as_str(), a.action.as_str(), a.value.as_str()), ("Delete Bub?", "This removes Bub's threads, its routines and its home folder.", "Delete bot", "bot-delete", "b1"), "the confirm is the hub's, as it is");
        assert!(delete_ask(&j(r#"{"kind":"bot","id":"u","name":"Uber"}"#)).is_none(), "no delete offered (the uberbot): no button");
        let old = delete_ask(&j(r#"{"kind":"bot","id":"b1","name":"Bub","delete":{"label":"Delete bot","action":"bot-delete","value":"b1"}}"#)).unwrap();
        assert!(old.body.is_empty() && old.title.contains("Bub"), "an older hub: the bot by name, no claim of what goes");
        let (armed, go) = delete_press(None, "b1", "open"); assert!(!go && armed.as_deref() == Some("b1"), "Delete bot only opens the confirm");
        assert_eq!(delete_press(armed.as_deref(), "b1", "yes"), (None, true), "yes deletes");
        assert_eq!(delete_press(armed.as_deref(), "b1", "no"), (None, false), "cancel shuts it");
        assert_eq!(delete_press(armed.as_deref(), "b2", "yes"), (Some("b1".into()), false), "yes for another bot than the armed one deletes nothing");
        assert_eq!(delete_press(None, "b1", "yes"), (None, false), "nothing armed: nothing deleted");
    }
}

#[cfg(all(test, target_os = "linux"))]
crate::screens::text_bounds::isolated_window!(r154_token, |a, cx, rx| {
    hook_token(a, "hook", "new", cx);
    assert!(rx.try_recv().is_err());
});
#[cfg(all(test, target_os = "linux"))]
crate::screens::text_bounds::isolated_window!(r154_settings_task, |a, cx, rx| {
    delete_task(a, "one", cx);
    delete_task(a, "one", cx);
    assert!(rx.try_recv().is_err());
});

#[cfg(all(test, target_os = "linux"))]
crate::screens::text_bounds::isolated_window!(r154_bot_tabs, |a, cx, _| {
    a.data = json!({"bot":{"kind":"bot","id":"b","tab":"hooks"}});
    crate::screens::settings::sync(a, cx);
    a.screens.fields["hk.name"].input.clone().update(cx, |i,cx| i.set("mine".into(),cx));
    for tab in ["settings", "hooks"] {
        a.data["bot"]["tab"] = json!(tab);
        crate::screens::settings::sync(a, cx);
    }
    assert_eq!(a.screens.fields["hk.name"].input.read(cx).content.as_ref(), "mine");
    a.data["bot"]["id"] = json!("other");
    crate::screens::settings::sync(a, cx);
    assert!(a.screens.fields["hk.name"].input.read(cx).content.is_empty());
});
