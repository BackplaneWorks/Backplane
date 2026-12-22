//! The right-click menu on the sidebar's rows: a thread or subthread (Pin, Settle, Snooze, New subthread, Rename, Archive, Delete) and a project (New thread, Remove). Each item is a
//! hub action the hub already answers (commands/actions.rs); Delete and Remove ask in the menu itself, as 0.14 did (law menu_delete_asks): the first
//! click turns the item into "Click again to delete", the second does it; nothing is drawn over the window. A thread's Delete arms the hub's own
//! confirm with the first click (`@del`), and a menu shut with it armed disarms it (`delete-no`). The menu opens where the mouse was pressed.
use crate::{hub::Command, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Item { pub label: String, pub action: String, pub value: String, pub confirm: bool, /** what an armed item says it does, the hub's words (a bot's Delete bot: what goes with it); "" for none */ pub note: String }
#[derive(Clone, Debug)]
pub struct Menu { pub at: Point<Pixels>, pub items: Vec<Item>, /// the item whose confirming click is awaited
    pub armed: Option<usize>, /// the probe ids of its entries are `<probe>:<label>` ("ctx" unless the opener names its own, e.g. "run-on")
    pub probe: &'static str, /// the highlighted row: Up/Down/Home/End move it, the pointer over a row puts it there, Enter or Space takes it
    pub cur: Option<usize> }
impl Menu { pub fn new(at: Point<Pixels>, items: Vec<Item>, probe: &'static str) -> Self { Menu { at, items, armed: None, probe, cur: None } } }

/// A key that moves a menu's highlight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Nav { Up, Down, Home, End }
/// Where the highlight goes: Down and Up wrap round (with none, Down takes the first row and Up the last), Home and End jump; an empty menu has none.
pub fn step(cur: Option<usize>, n: usize, key: Nav) -> Option<usize> {
    if n == 0 { return None }
    Some(match (key, cur.filter(|&i| i < n)) {
        (Nav::Home, _) | (Nav::Down, None) => 0,
        (Nav::End, _) | (Nav::Up, None) => n - 1,
        (Nav::Down, Some(i)) => (i + 1) % n,
        (Nav::Up, Some(i)) => (i + n - 1) % n,
    })
}

/// The ▾ menu's "Find in thread": the window's own (the find bar over that thread, find.rs).
pub const LOCAL_SEARCH: &str = "local:search-thread";
/// A project's "Intent…" (0.14): its page, which shows what the project is for and edits it. The window's own, nothing sent.
pub const LOCAL_INTENT: &str = "local:intent";
/// A thread's "Move under…": the window's own second menu, the threads it may go under (`parent_choices`); each sends `row-reparent`.
pub const LOCAL_MOVE: &str = "local:move";
/// A link's or a picture's menu (right click in a message): the window's own items, each acting on its `value`.
pub const PREVIEW_OPEN: &str = "local:preview-open";
pub const PREVIEW_REVEAL: &str = "local:preview-reveal";
pub const LOCAL_FILE_OPEN: &str = "local:file-open";
pub const LOCAL_FILE_REVEAL: &str = "local:file-reveal";
pub const LOCAL_COPY: &str = "local:copy";
pub const LOCAL_QUOTE: &str = "local:quote";
pub const LOCAL_ASK_AI: &str = "local:ask-ai";
/// A hub request the item makes (its value: {"m": method, "p": params}); a refusal is shown as the window's error (`Event::Rpc("ctx-rpc")`).
pub const LOCAL_RPC: &str = "local:rpc";
pub const LOCAL_COPY_IMAGE: &str = "local:copy-image";
/// A picture's Save image as…: the original file, at full size (images.rs `Save`).
pub const LOCAL_SAVE_IMAGE: &str = "local:save-image";
pub const LOCAL_URL_OPEN: &str = "local:url-open";
/// A file link's Open: inside Backplane (the hub's `link-file`: its project's thread, the viewer tab that draws it), never the system's app.
pub const LOCAL_LINK_FILE: &str = "local:link-file";
/// A KiCad file link's Open in KiCad (embedded): opened as above, then the KiCad pane in the viewer edits it (kicad_pane.rs).
pub const LOCAL_KICAD_EMBED: &str = "local:kicad-embed";
/// A CAD file link's Open in SolidCraft: opened inside the embedded SolidCraft pane.
pub const LOCAL_SOLIDCRAFT_OPEN: &str = "local:solidcraft-open";
/// A Download from the hub to this computer (screens/dlbar.rs): its `value` is the hub address and the name, a line apart.
pub const LOCAL_DOWNLOAD: &str = "local:download";
/// An item that opens a second menu where the first was (a project's Move to group): its `value` is the second menu's items, as JSON.
pub const LOCAL_SUB: &str = "local:sub";
/// A right click in a text field: the window's own items, acting on that field (`ctx_field`); the value says which ("cut", "copy", "paste", "all").
pub const LOCAL_FIELD: &str = "local:field";
/// A right click in the floating terminal: Copy and Paste there ("copy", "paste").
pub const LOCAL_TERM: &str = "local:term";
/// Select all in the thread: every block of its rows on screen (`Backplane::timeline_select_all`).
pub const LOCAL_SELECT_ALL: &str = "local:select-all";
fn s(v: &Value, k: &str) -> String { v[k].as_str().unwrap_or("").to_string() }
fn raw(id: &str) -> &str { id.rsplit('|').next().unwrap_or(id) }
/// A right-click with text selected in the timeline: Copy and Quote (nothing without a selection).
pub fn selection_items(selected: &str) -> Vec<Item> {
    if selected.is_empty() { vec![] }
    /* i18n-ok: menu labels, drawn through trs/t in render */ else { vec![item("Copy", LOCAL_COPY, selected, false), item("Quote", LOCAL_QUOTE, selected, false)] }
}
/// A right-click on a message's text with nothing selected: Copy message (its whole text, as its Copy button gives) and Select all.
pub fn message_items(text: &str) -> Vec<Item> {
    /* i18n-ok: menu labels, drawn through trs in render */ let mut v = if text.is_empty() { vec![] } else { vec![item("Copy message", LOCAL_COPY, text, false)] };
    /* i18n-ok: a menu label, drawn through trs in render */ v.push(item("Select all", LOCAL_SELECT_ALL, "", false)); v
}
/// A text field's menu: Cut and Copy with a selection (never a secret's), Paste always, Select all with any text.
pub fn field_items(has_sel: bool, has_text: bool) -> Vec<Item> {
    let mut v = Vec::new();
    /* i18n-ok: menu labels, drawn through trs in render */ if has_sel { v.extend([item("Cut", LOCAL_FIELD, "cut", false), item("Copy", LOCAL_FIELD, "copy", false)]); }
    /* i18n-ok: a menu label, drawn through trs in render */ v.push(item("Paste", LOCAL_FIELD, "paste", false));
    /* i18n-ok: a menu label, drawn through trs in render */ if has_text { v.push(item("Select all", LOCAL_FIELD, "all", false)); }
    v
}
/// The floating terminal's menu: Copy with a selection, Paste always.
pub fn term_items(has_sel: bool) -> Vec<Item> {
    /* i18n-ok: menu labels, drawn through trs in render */ let mut v = if has_sel { vec![item("Copy", LOCAL_TERM, "copy", false)] } else { vec![] };
    /* i18n-ok: a menu label, drawn through trs in render */ v.push(item("Paste", LOCAL_TERM, "paste", false)); v
}
pub(crate) fn item(label: &str, action: &str, value: &str, confirm: bool) -> Item { Item { label: label.into(), action: action.into(), value: value.into(), confirm, note: String::new() } }

/// A Download item: (hub address, name) in its value.
pub fn download_item(url: &str, name: &str) -> Item { /* i18n-ok: a menu label, drawn through trs in render */ item("Download", LOCAL_DOWNLOAD, &format!("{url}\n{name}"), false) }
/// The menu of a link in a message: a file opens, shows in its folder, or has its path copied; a web address opens or is copied; any other link is copied.
/// `download`: the file's Download from the hub (a share, or a file on another computer's hub: timeline.rs `link_download`).
pub fn link_items(href: &str, file: bool, download: Option<(String, String)>) -> Vec<Item> {
    use super::linkroute::{route, Route};
    /* i18n-ok: menu labels, drawn through trs in render */ match route(href, file) {
        /* i18n-ok: menu labels, drawn through trs in render */ Route::Share(u) => { let mut v: Vec<Item> = download.iter().map(|(u, n)| download_item(u, n)).collect(); v.push(item("Copy link", LOCAL_COPY, &u, false)); v }
        /* i18n-ok: menu labels, drawn through trs in render */ Route::File(p) => {
            /* i18n-ok: menu labels, drawn through trs in render */ let mut v = if super::linkroute::cad_file(&p) { vec![item("Open in SolidCraft", LOCAL_SOLIDCRAFT_OPEN, &p, false)] } else { vec![item("Open", LOCAL_LINK_FILE, &p, false)] };
            if let Some((u, n)) = &download { v.push(download_item(u, n)); }
            if !super::linkroute::design_file(&p) && !p.ends_with(".zip") {
                v.push(item("Open in Editor","local:editor-link",&p,false)); // i18n-ok: menu label drawn through trs in render
            }
            /* i18n-ok: a menu label, drawn through trs in render */ if super::linkroute::kicad_file(&p) { v.push(item("Open in KiCad (embedded)", LOCAL_KICAD_EMBED, &p, false)); }
            /* i18n-ok: menu labels, drawn through trs in render */ v.extend([item("Show in folder", LOCAL_FILE_REVEAL, &p, false), item("Copy path", LOCAL_COPY, &p, false)]); v }
        /* i18n-ok: menu labels, drawn through trs in render */ Route::Web(u) => vec![item("Open link", LOCAL_URL_OPEN, &u, false), item("Copy link", LOCAL_COPY, &u, false)],
        /* i18n-ok: menu labels, drawn through trs in render */ _ => vec![item("Copy link", LOCAL_COPY, href.trim(), false)],
    }
}
/// The menu of a picture in a message: copy it, save it, and when it is a file on the hub's machine open it, show it in its folder, or copy its path.
pub fn image_items(path: &str) -> Vec<Item> {
    /* i18n-ok: menu labels, drawn through trs in render */ let mut v = vec![item("Copy image", LOCAL_COPY_IMAGE, "", false), item("Save image as\u{2026}", LOCAL_SAVE_IMAGE, "", false)];
    /* i18n-ok: menu labels, drawn through trs in render */ if path.starts_with('/') || path.starts_with("~/") { v.extend([item("Open", LOCAL_FILE_OPEN, path, false), item("Show in folder", LOCAL_FILE_REVEAL, path, false), item("Copy path", LOCAL_COPY, path, false)]); }
    v
}

/// A chat's Move to project…: the hub's `menu` item `move`, whose `sub` lists the projects (each sends `row-move-project`); none when the hub sent
/// none (a thread of a project, an older hub, no project to move to).
pub fn move_item(menu: &Value) -> Option<Item> {
    let m = menu.as_array()?.iter().find(|x| x["id"] == "move" && x["sub"].as_array().map_or(false, |a| !a.is_empty()))?;
    section_items(&Value::Array(vec![m.clone()])).into_iter().next()
}
/// A thread's Move to machine…: the hub's `menu` item `move_machine`, whose `sub` lists paired machines (each sends `row-move-machine`).
pub fn move_machine_item(menu: &Value) -> Option<Item> {
    let m = menu.as_array()?.iter().find(|x| x["id"] == "move_machine" && x["sub"].as_array().map_or(false, |a| !a.is_empty()))?;
    section_items(&Value::Array(vec![m.clone()])).into_iter().next()
}
/// Task-folder items from the hub's thread `menu`: `Move to folder…` (`file` submenu) and `Remove from folder` (`unfile`).
pub fn folder_items(menu: &Value) -> Vec<Item> {
    let picked: Vec<Value> = menu.as_array().into_iter().flatten()
        .filter(|x| (x["id"] == "file" && x["sub"].as_array().map_or(false, |a| !a.is_empty())) || x["id"] == "unfile")
        .cloned().collect();
    if picked.is_empty() { return vec![] }
    section_items(&Value::Array(picked))
}
/// The items for a thread row of the sidebar (`t` is its row, `project` the raw id of the project it is in).
pub fn thread_items(t: &Value, project: &str) -> Vec<Item> {
    let qid = s(t, "id");
    let mut v = vec![];
    /* i18n-ok: menu labels, tested; drawn through trs in render */ v.push(if t["pinned"].as_bool().unwrap_or(false) { item("Unpin", "row-unpin", &qid, false) } else { item("Pin", "row-pin", &qid, false) });
    if let Some(l) = t["lead"].as_array().and_then(|l| l.first()) { v.push(item(&s(l, "label"), &s(l, "action"), &s(l, "value"), false)); }
    // a row of the sections (the hub's `menu`): Settle or Unsettle, by hand (the clock never settles a pinned thread)
    else if let Some(m) = t["menu"].as_array().and_then(|m| m.iter().find(|x| matches!(x["id"].as_str(), Some("settle" | "unsettle")))) { v.push(item(&s(m, "label"), &s(m, "action"), &s(m, "value"), false)); }
    /* i18n-ok: menu labels, tested; drawn through trs in render */ for o in t["trail"].as_array().into_iter().flatten().flat_map(|x| x["options"].as_array().into_iter().flatten()) { v.push(item(&format!("Snooze {}", s(o, "label").to_lowercase()), "row-snooze", &s(o, "value"), false)); }
    // a chat in no project (the hub's `chat`): Move to project… (the hub's `menu` item, a second menu of the projects), and no subthread: it has no project to be under
    let chat = t["chat"] == true;
    v.extend(move_item(&t["menu"]));
    v.extend(move_machine_item(&t["menu"]));
    v.extend(folder_items(&t["menu"]));
    /* i18n-ok: menu labels, tested; drawn through trs in render */ if !chat && t["canChild"].as_bool().unwrap_or(true) { v.push(item("New subthread", "thread-child", &format!("{}|{}", raw(&qid), project), false)); }
    /* i18n-ok: menu labels, tested; drawn through trs in render */ if t["depth"].as_u64().unwrap_or(0) > 0 { v.push(item("Move to top level", "row-detach", raw(&qid), false)); }
    /* i18n-ok: menu labels, tested; drawn through trs in render */ if t["depth"].is_u64() && !project.is_empty() { v.push(item("Move under\u{2026}", LOCAL_MOVE, &format!("{}|{}", raw(&qid), project), false)); }
    /* i18n-ok: menu labels, tested; drawn through trs in render */ v.push(item("Rename", "row-rename", raw(&qid), false));
    /* i18n-ok: menu labels, tested; drawn through trs in render */ v.push(item("Regenerate title", "row-retitle", raw(&qid), false));
    // no Archive: it is Settle (the hub reads an archive as a settle), already above
    /* i18n-ok: menu labels, tested; drawn through trs in render */ v.push(item("Delete", "row-delete", &qid, true));
    v
}
/// The threads a thread may go under (Move under…): the project's rows as the sidebar shows them (live, then settled), not the thread itself,
/// not a row of its own subtree (the rows after it that stand deeper) and not the parent it has now; `(title, row-reparent value)` each.
/// The hub checks the move again (same project, no cycle).
pub fn parent_choices(data: &Value, project: &str, tid: &str) -> Vec<Item> {
    let Some(p) = data["projects"].as_array().into_iter().flatten().find(|p| raw(p["id"].as_str().unwrap_or("")) == project) else { return vec![] };
    let rows: Vec<&Value> = ["threads", "settled"].iter().flat_map(|k| p[*k].as_array().into_iter().flatten()).collect();
    let depth = |r: &Value| r["depth"].as_u64().unwrap_or(0);
    let Some(at) = rows.iter().position(|r| raw(&s(r, "id")) == tid) else { return vec![] };
    let d = depth(rows[at]);
    let subtree_end = rows[at + 1..].iter().position(|r| depth(r) <= d).map_or(rows.len(), |n| at + 1 + n);
    let parent = (d > 0).then(|| rows[..at].iter().rev().find(|r| depth(r) < d).map(|r| raw(&s(r, "id")).to_string())).flatten();
    rows.iter().enumerate().filter(|(i, r)| (*i < at || *i >= subtree_end) && parent.as_deref() != Some(raw(&s(r, "id"))))
        .map(|(_, r)| item(&s(r, "title"), "row-reparent", &format!("{tid}|{}", raw(&s(r, "id"))), false)).collect()
}
/// A thread's row in the sidebar's picture (top level, settled or a subthread under another), by its raw id.
fn find_row<'a>(v: &'a Value, rid: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => { if m.get("id").and_then(Value::as_str).map_or(false, |id| raw(id) == rid) && m.contains_key("title") { return Some(v) } m.values().find_map(|x| find_row(x, rid)) }
        Value::Array(a) => a.iter().find_map(|x| find_row(x, rid)),
        _ => None,
    }
}
/// The thread's own menu: the ▾ beside its name in the top bar, and a right click on the name (the old header's thread menu). Rename and the
/// thread's place (New subthread, Move to top level), then the hub's thread menu (Diff, Terminal, Find file, Snooze, Delete); the header's
/// tools (Pin, Settle, Archive, Fork) are on the header itself. Empty with no thread.
pub fn title_items(data: &Value) -> Vec<Item> {
    let thread = &data["thread"];
    let rid = raw(thread["id"].as_str().unwrap_or("")).to_string();
    if rid.is_empty() { return vec![] }
    let row = find_row(&data["projects"], &rid);
    let project = row.map(|_| crate::keys::project_of(data, &rid)).unwrap_or_default();
    /* i18n-ok: menu labels, drawn through trs in render */ let mut v = vec![item("Find in thread", LOCAL_SEARCH, &rid, false), item("Rename", "row-rename", &rid, false), item("Regenerate title", "row-retitle", &rid, false)];
    /* i18n-ok: menu labels, drawn through trs in render */ if !project.is_empty() && row.map_or(false, |r| r["canChild"].as_bool().unwrap_or(true)) { v.push(item("New subthread", "thread-child", &format!("{rid}|{project}"), false)); }
    /* i18n-ok: menu labels, drawn through trs in render */ if row.map_or(false, |r| r["depth"].as_u64().unwrap_or(0) > 0) { v.push(item("Move to top level", "row-detach", &rid, false)); }
    // a chat in no project: Move to project… here too (the hub's `thread.menu` or its row's)
    v.extend(move_item(&thread["menu"]).or_else(|| chat_row(data, &rid).and_then(|r| move_item(&r["menu"]))));
    // multi-machine thread mobility: Move to machine… from the thread's menu, section row menu, or project row
    v.extend(
        move_machine_item(&thread["menu"])
            .or_else(|| section_row(data, &rid).and_then(|r| move_machine_item(&r["menu"])))
            .or_else(|| row.and_then(|r| move_machine_item(&r["menu"]))),
    );
    /* i18n-ok: menu label translated in render */ v.push(item("Context & Prompt", "local:thread-context", &rid, false));
    v.extend(super::tools::context_items(thread));
    v
}
/// Any thread row in `data["sections"]` (including nested `threads` under project rows), by its raw id.
pub fn section_row<'a>(data: &'a Value, rid: &str) -> Option<&'a Value> {
    find_row(&data["sections"], rid)
}
/// The row of a chat in no project in the sections (`id` "chats"), by its raw id.
pub fn chat_row<'a>(data: &'a Value, rid: &str) -> Option<&'a Value> {
    data["sections"].as_array()?.iter().filter(|s| s["id"] == crate::keys::CHATS).flat_map(|s| s["rows"].as_array().into_iter().flatten()).find(|t| raw(t["id"].as_str().unwrap_or("")) == rid)
}
/// The items for a project's header.
/// A project that is also on linked machines (the hub's `newOn`): one New thread per machine, this one first, each naming its machine.
pub fn new_items(pid_raw: &str, new_on: &Value) -> Vec<Item> {
    // (the hub's machine picker: a machine, Wait for <machine>, Clone it here, a Boat; one it says is not ready yet is left out)
    let on: Vec<Item> = new_on.as_array().into_iter().flatten().filter(|n| n["disabled"] != true).map(|n| item(&s(n, "label"), n["action"].as_str().filter(|a| !a.is_empty()).unwrap_or("new-thread"), &s(n, "value"), false)).filter(|i| !i.label.is_empty() && !i.value.is_empty()).collect();
    /* i18n-ok: menu labels, drawn through trs in render */ if on.len() > 1 { on } else { vec![item("New thread", "new-thread", pid_raw, false)] }
}
/// The composer's machine picker (the hub's `newOn`, default first): a machine or Wait for one is chosen for the next new thread (`run-on`
/// `<project>|<where>`); Clone it here and a Boat send their own action. One the hub says is not ready is left out.
pub fn run_items(pid_raw: &str, new_on: &Value) -> Vec<Item> {
    new_on.as_array().into_iter().flatten().filter(|n| n["disabled"] != true).filter_map(|n| {
        let (label, value) = (s(n, "label"), s(n, "value")); if label.is_empty() || value.is_empty() { return None }
        Some(match n["action"].as_str().filter(|a| !a.is_empty()) { Some(a) => item(&label, a, &value, false), None => item(&label, "run-on", &format!("{pid_raw}|{value}"), false) })
    }).collect()
}
pub fn project_items(pid_raw: &str) -> Vec<Item> { project_items_on(pid_raw, &Value::Null) }
pub fn project_items_on(pid_raw: &str, new_on: &Value) -> Vec<Item> { let mut v = new_items(pid_raw, new_on); /* i18n-ok: a menu label, drawn through trs in render */ v.push(item("New swarm", "swarm-new", pid_raw, false)); v.extend(project_rest(pid_raw)); v }
/// A project's menu with the hub's Link with… entries (a project with no remote: `linkWith`, each `proj-link`) before Remove.
pub fn project_items_of(pid_raw: &str, project: &Value) -> Vec<Item> {
    let mut v = project_items_on(pid_raw, &project["newOn"]);
    let at = v.len().saturating_sub(1);
    for (i, l) in project["linkWith"].as_array().into_iter().flatten().enumerate() { v.insert(at + i, item(&s(l, "label"), "proj-link", &s(l, "value"), false)); }
    v
}
/// A project row's menu in the hub's sections: the hub's `menu` (present/sections.rs `project_menu`) as it is, Open folder the window's own
/// (the folder opens on the hub's machine) and Move to group a second menu. The hub decides the items, their order and which group is left out.
pub fn section_items(menu: &Value) -> Vec<Item> {
    fn one(i: &Value) -> Item {
        let (id, label, action, value) = (s(i, "id"), s(i, "label"), s(i, "action"), s(i, "value"));
        let label = if (id == "group" && action == "group-move" && !value.ends_with('\u{1f}')) || (id == "folder" && action == "thread-file") {
            crate::streamer::group_shown(&label)
        } else if action == "row-move-project" {
            crate::streamer::project_shown(&label)
        } else {
            label
        };
        if i["sub"].is_array() {
            let sub: Vec<Value> = i["sub"].as_array().into_iter().flatten().map(|x| { let it = one(x); serde_json::json!([it.label, it.action, it.value, it.confirm]) }).collect();
            return item(&label, LOCAL_SUB, &Value::Array(sub).to_string(), false)
        }
        if id == "open" { return item(&label, LOCAL_FILE_OPEN, &value, false) }
        Item { note: s(i, "note"), ..item(&label, &action, &value, i["confirm"] == true) }
    }
    menu.as_array().into_iter().flatten().map(one).filter(|i| !i.label.is_empty() && (!i.action.is_empty())).collect()
}
/// The second menu an item of `LOCAL_SUB` holds.
pub fn sub_items(value: &str) -> Vec<Item> {
    serde_json::from_str::<Vec<(String, String, String, bool)>>(value).unwrap_or_default().into_iter().map(|(l, a, v, c)| item(&l, &a, &v, c)).collect()
}
/* i18n-ok: menu labels, drawn through trs in render */ fn project_rest(pid_raw: &str) -> Vec<Item> { vec![item("Intent…", LOCAL_INTENT, pid_raw, false), item("Rename", "proj-rename", pid_raw, false), item("Badge", "look", pid_raw, false), item("Remove project", "proj-remove", pid_raw, true)] }

impl Backplane {
    /// A right click in a text field (composer::FieldMenu): its menu where the pointer was.
    pub(crate) fn field_menu(&mut self, cx: &mut Context<Self>) {
        let Some((field, at)) = super::composer::take_field_menu() else { return };
        let Some((has_sel, has_text)) = field.upgrade().map(|f| f.read(cx).menu_state()) else { return };
        self.screens.ctx_field = Some(field);
        self.ctx_open(at, field_items(has_sel, has_text), cx);
    }
    pub(crate) fn ctx_open(&mut self, at: Point<Pixels>, items: Vec<Item>, cx: &mut Context<Self>) {
        if let Some(c) = self.screens.ctx.as_ref().and_then(disarm) { let _ = self.tx.try_send(c); }
        crate::art::forget_probes("ctx:"); crate::art::forget_probes("run-on:");
        self.screens.ctx = Some(Menu::new(at, items, "ctx")); cx.notify();
    }
    /// A file named in a message: the hub opens it (or shows it in its folder) on its machine; a relative path is from the thread's folder.
    /// A file link pressed (or its menu's Open): the hub opens it inside Backplane (`link-file`: its project's thread, the viewer tab that draws
    /// it). `edit`: Open in KiCad (embedded): once the viewer shows that file, the KiCad pane edits it (`edit_due`).
    pub(crate) fn link_file(&mut self, path: &str, edit: bool, cx: &mut Context<Self>) {
        self.screens.edit_after = edit.then(|| (super::linkroute::stem_of(path), std::time::Instant::now()));
        self.go("link-file", path.to_string(), cx);
    }
    /// After a picture: the KiCad pane for an Open in KiCad (embedded) once the viewer shows its file (10 s at most).
    pub(crate) fn edit_due(&mut self, cx: &mut Context<Self>) {
        let Some((stem, at)) = self.screens.edit_after.clone() else { return };
        if at.elapsed() > std::time::Duration::from_secs(10) { self.screens.edit_after = None; return }
        let viewer = &self.data["thread"]["viewer"];
        if super::linkroute::shows_file(viewer["open"].as_str().unwrap_or(""), &super::viewer::shown_key(viewer), &stem) { self.screens.edit_after = None; crate::viewers::kicad_pane::as_deferred_open(|| self.kicad_edit(cx)); }
    }
    /// Copy image: the picture as its file is (a picture drawn from a smaller copy is fetched again, whole, as Save image as does), as one
    /// image entry (other programs get image/png; the composer attaches it); the clipboard is written on the window's thread once the bytes are in hand.
    fn copy_image(&mut self, cx: &mut Context<Self>) {
        let (save, shown) = (self.screens.ctx_save.take(), self.screens.ctx_img.take());
        let Some(save) = save else { if let Some(img) = shown { cx.write_to_clipboard(ClipboardItem::new_image(&img)); } return };
        self.copy_saved_image(save, cx)
    }
    pub(crate) fn copy_saved_image(&self, save: super::images::Save, cx: &mut Context<Self>) {
        cx.spawn(async move |weak, cx| {
            let fallback = save.img.clone();
            let img = cx.background_executor().spawn(async move { super::images::original(&save) }).await
                .unwrap_or_else(|e| { eprintln!("copy image: {e}; copying the picture as drawn"); fallback });
            let _ = weak.update(cx, |this, cx| {
                cx.write_to_clipboard(ClipboardItem::new_image(&img));
                this.media_feedback("lightbox".into(), true, cx);
            });
        }).detach();
    }
    pub(crate) fn file_open(&mut self, path: &str, reveal: bool) {
        let thread = raw(self.data["thread"]["id"].as_str().unwrap_or("")).to_string();
        let _ = self.tx.try_send(Command::Rpc("file.open".into(), crate::screens::settings::Secret(serde_json::json!({"path": path, "thread": thread, "how": if reveal { "reveal" } else { "open" }})), "fileopen"));
    }
    /// Esc or a click outside: true when there was a menu to close.
    /// A menu that opens from a control (the composer's machine picker): under it, or over it when the window has no room below for all of
    /// its entries; its entries' probe ids are `<probe>:<label>`.
    pub(crate) fn ctx_open_from(&mut self, from: Bounds<Pixels>, window_h: Pixels, items: Vec<Item>, probe: &'static str, cx: &mut Context<Self>) {
        let at = anchored(from, window_h, items.len());
        if let Some(c) = self.screens.ctx.as_ref().and_then(disarm) { let _ = self.tx.try_send(c); }
        crate::art::forget_probes("ctx:"); crate::art::forget_probes("run-on:");
        self.screens.ctx = Some(Menu::new(at, items, probe)); cx.notify();
    }
    pub(crate) fn ctx_close(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(m) = self.screens.ctx.take() else { return false };
        crate::art::forget_probes(&format!("{}:", m.probe));
        if let Some(c) = disarm(&m) { let _ = self.tx.try_send(c); }
        cx.notify(); true
    }
    /// Up/Down/Home/End in an open menu, wherever the keyboard is (keys.rs binds them under `CtxMenu` at each field's depth, so the field behind it never gets them).
    pub(crate) fn ctx_nav(&mut self, key: Nav, cx: &mut Context<Self>) {
        let Some(m) = self.screens.ctx.as_mut() else { return };
        m.cur = step(m.cur, m.items.len(), key); cx.notify();
    }
    /// Enter or Space: what a click on the highlighted row does (a Delete's first press arms it, the second does it); nothing highlighted, nothing done.
    pub(crate) fn ctx_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.screens.ctx.as_ref().and_then(|m| m.cur) { self.ctx_click(i, window, cx) }
    }
    fn ctx_click(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.screens.ctx.as_mut() else { return };
        match m.items.get(i).map(|it| (it.action.clone(), it.value.clone())) {
            // the window's own items: the menu shuts as Esc shuts it (an armed Delete is disarmed), then the item opens its place
            Some((a, v)) if a == "local:thread-context" => { self.ctx_close(cx); super::thread_context::open(self, v, cx); return }
            Some((a, v)) if a == LOCAL_SEARCH => { self.ctx_close(cx); self.find_open_for(&v, cx); return }
            Some((a, _)) if a == "local:new-project" => { self.new_project(cx); return }
            Some((a, _)) if a == "local:new-thread" => { self.ctx_close(cx); self.new_thread(cx); return }
            Some((a, _)) if a == "local:new-chat" => { self.ctx_close(cx); self.new_chat(cx); return }
            Some((a, v)) if a == LOCAL_INTENT => { self.ctx_close(cx); self.open_project(v, cx); return }
            Some((a, v)) if a == PREVIEW_OPEN || a == PREVIEW_REVEAL => {
                self.ctx_close(cx);
                let Ok((id,rel)) = serde_json::from_str::<(String,String)>(&v) else { return };
                let thread = &self.data["thread"];
                if self.screens.elsewhere.is_some() || thread["id"] != id || thread["viewer"]["file"]["rel"] != rel ||
                    raw(&id).contains('~') || self.selected != raw(&id) || self.thread_source != "hub" { return }
                let open = a == PREVIEW_OPEN;
                let params = serde_json::json!({"thread":raw(&id),"path":rel,"how":if open {"open"} else {"reveal"}});
                let _ = self.tx.try_send(Command::Rpc("files.reveal".into(),super::settings::Secret(params),if open {"files-open"} else {"files-reveal"}));
                return
            }
            Some((a, v)) if a == LOCAL_FILE_OPEN || a == LOCAL_FILE_REVEAL => { self.ctx_close(cx); self.file_open(&v, a == LOCAL_FILE_REVEAL); return }
            Some((a, v)) if a == LOCAL_COPY => { self.ctx_close(cx); cx.write_to_clipboard(ClipboardItem::new_string(v)); return }
            Some((a, v)) if a == LOCAL_QUOTE => { self.ctx_close(cx); self.quote_into_composer(&v, window, cx); return }
            Some((a, v)) if a == LOCAL_ASK_AI => { self.ctx_close(cx); self.insert_context_into_composer(&v, window, cx); return }
            Some((a, v)) if a == LOCAL_RPC => { self.ctx_close(cx);
                if let Ok(c) = serde_json::from_str::<Value>(&v) { if let Some(m) = c["m"].as_str() { let _ = self.tx.try_send(Command::Rpc(m.to_string(), super::settings::Secret(c["p"].clone()), "ctx-rpc")); } }
                return }
            Some((a, v)) if a == LOCAL_URL_OPEN => { self.ctx_close(cx); cx.open_url(&v); return }
            Some((a,v)) if a == "local:editor-link" => {
                self.ctx_close(cx);
                let params=serde_json::json!({"thread":self.thread_raw_id(),"path":v,"how":"editor-link"});
                let _ = self.tx.try_send(Command::Rpc("files.reveal".into(),super::settings::Secret(params),"files-editor"));
                return
            }
            Some((a, v)) if a == LOCAL_LINK_FILE || a == LOCAL_KICAD_EMBED || a == LOCAL_SOLIDCRAFT_OPEN => { self.ctx_close(cx); self.link_file(&v, a == LOCAL_KICAD_EMBED, cx); return }
            Some((a, v)) if a == LOCAL_DOWNLOAD => { self.ctx_close(cx); if let Some((u, n)) = v.split_once('\n') { self.download(u.to_string(), n.to_string(), super::dlbar::From::Other, cx); } return }
            Some((a, _)) if a == LOCAL_SAVE_IMAGE => { self.ctx_close(cx); if let Some(s) = self.screens.ctx_save.take() { self.save_image(s, cx); } return }
            Some((a, _)) if a == LOCAL_COPY_IMAGE => { self.ctx_close(cx); self.copy_image(cx); return }
            // a text field's Cut, Copy, Paste, Select all: done in that field, and the keyboard goes back to it
            Some((a, v)) if a == LOCAL_FIELD => {
                self.ctx_close(cx);
                if let Some(field) = self.screens.ctx_field.take().and_then(|f| f.upgrade()) { field.update(cx, |c, cx| c.menu_do(&v, window, cx)); window.focus(&field.focus_handle(cx)); }
                return
            }
            Some((a, v)) if a == LOCAL_TERM => { self.ctx_close(cx); self.term_menu_do(&v, window, cx); return }
            Some((a, _)) if a == LOCAL_SELECT_ALL => { self.ctx_close(cx); self.timeline_select_all(window, cx); return }
            // a second menu, where the first was (Move to group: the other groups, then New group…)
            Some((a, v)) if a == LOCAL_SUB => {
                let items = sub_items(&v);
                let (at, probe) = (m.at, m.probe); self.screens.ctx = (!items.is_empty()).then(|| Menu::new(at, items, probe)); cx.notify(); return
            }
            // the second menu, where the first was: the threads this one may go under
            Some((a, v)) if a == LOCAL_MOVE => {
                let (tid, project) = v.split_once('|').unwrap_or((v.as_str(), ""));
                let items = parent_choices(&self.data, project, tid);
                let (at, probe) = (m.at, m.probe); self.screens.ctx = (!items.is_empty()).then(|| Menu::new(at, items, probe)); cx.notify(); return
            }
            _ => {}
        }
        // the person's pick on a runs-on line, kept here: a page's Send goes only to that machine (projects::page_send)
        let pick = m.items.get(i).filter(|it| it.action == "run-on").and_then(|it| it.value.split_once('|')).map(|(p, t)| (p.to_string(), t.to_string()));
        if m.items.get(i).map_or(false, |it| it.action == "new-thread" || super::tools::makes_thread(&it.action)) { self.arm_new(); }
        if let Some((p, to)) = pick { self.screens.projects.picked.insert(p, to); }
        let Some(m) = self.screens.ctx.as_mut() else { return };
        let step = press(m, i, &self.data);
        if let Some(c) = step.send { let _ = self.tx.try_send(c); }
        if step.close { if let Some(m) = self.screens.ctx.take() { crate::art::forget_probes(&format!("{}:", m.probe)); } }
        cx.notify();
    }
}

/// What a click on item `i` does: what it sends and whether the menu shuts. A confirming item's first click only arms it (a thread's Delete
/// also arms the hub's, which keeps the thread's `deleting`); the second does it, and a Delete whose hub confirm went away (the sidebar paged
/// in between) arms it again instead of shutting with nothing deleted.
pub struct Step { pub send: Option<Command>, pub close: bool }
pub fn press(m: &mut Menu, i: usize, data: &Value) -> Step {
    let Some(it) = m.items.get(i).cloned() else { return Step { send: None, close: false } };
    let send = Some(Command::Action(it.action.clone(), it.value.clone()));
    if it.confirm && m.armed != Some(i) {
        m.armed = Some(i);
        return Step { send: if it.action == "row-delete" { send } else { None }, close: false };
    }
    if it.action == "row-delete" && raw(&s(&data["deleting"], "id")) != raw(&it.value) { return Step { send, close: false } }
    Step { send, close: true }
}
/// A menu shut with a thread's Delete armed: the hub's confirm goes too, so a later Delete asks again.
pub fn disarm(m: &Menu) -> Option<Command> {
    let it = m.items.get(m.armed?)?;
    (it.action == "row-delete").then(|| Command::Action("delete-no".into(), String::new()))
}
/// What an armed item says (0.14's words).
pub fn armed_label(it: &Item) -> String {
    /* i18n-ok: menu labels, tested; drawn through trs in render */ match it.action.as_str() { "row-delete" => "Click again to delete".into(), "proj-remove" => "Click again to remove".into(), _ => format!("Click again to {}", it.label.to_lowercase()) }
}

/// `armed_label` as drawn: the catalog's words for it, the item's own label translated inside.
pub fn shown_armed_label(it: &Item) -> String {
    if !it.note.is_empty() { return format!("{} {}", crate::i18n::trs(&it.note), crate::i18n::trs("Click again to delete")) }
    match it.action.as_str() { "row-delete" | "proj-remove" => crate::i18n::trs(&armed_label(it)), _ => crate::i18n::tf("gpui.ctx.click.again.to", &[("what", crate::i18n::trs(&it.label).to_lowercase().into())]) }
}

/// Where a menu of `n` entries opens from a control: its left edge under the control, or above it when below there is not room for all of it
/// (an entry is about 22 px, the border and padding 10 px; 4 px of air).
pub fn anchored(from: Bounds<Pixels>, window_h: Pixels, n: usize) -> Point<Pixels> {
    let h = px(n as f32 * 22. + 10.);
    let below = from.origin.y + from.size.height + px(4.);
    let y = if below + h <= window_h - px(4.) { below } else { (from.origin.y - h - px(4.)).max(px(4.)) };
    point(from.origin.x, y)
}

/// The menu over everything, with a backdrop that closes it; never past the window's edge.
pub fn render(cx: &mut Context<Backplane>, light: bool, m: &Menu) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut list = div().min_w(px(190.)).flex().flex_col().py_1().border_1().border_color(c("line")).bg(c("panel")).text_size(crate::scale::tpx(12.)).occlude();
    for (i, it) in m.items.iter().enumerate() {
        let (armed, lit) = (m.armed == Some(i), m.cur == Some(i));
        let label = if armed { shown_armed_label(it) } else if it.action == LOCAL_SUB { format!("{} \u{203a}", crate::i18n::trs(&it.label)) } else if it.action == LOCAL_QUOTE { crate::i18n::t("menu.quote") } else { crate::i18n::trs(&it.label) };
        let danger = it.confirm;
        list = list.child(crate::ui::with_rect(div().id(SharedString::from(format!("ctx-{i}"))), { let (l, pr) = (it.label.clone(), m.probe); move || format!("{pr}:{l}") }).px_3().py_1().cursor_pointer().text_color(if armed || danger { c("bad") } else { c("text") })
            .when(armed, |d| d.font_weight(FontWeight::BOLD)).when(armed || lit, |d| d.bg(c("raise"))).child(label)
            .when(matches!(it.action.as_str(), "local:new-project" | "local:new-thread" | "local:new-chat"), |d| d.flex().items_center().justify_between().gap_4()
                .child(div().text_color(c("dim")).child(it.value.clone())))
            // one highlight: the pointer over a row moves the keyboard's there (the row's hover look is the highlight)
            .on_hover(cx.listener(move |this, over: &bool, _, cx| if let Some(m) = this.screens.ctx.as_mut() {
                let to = if *over { Some(i) } else if m.cur == Some(i) { None } else { m.cur };
                if to != m.cur { m.cur = to; cx.notify(); }
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.ctx_click(i, window, cx))));
    }
    div().id("ctx-backdrop").absolute().inset_0().occlude()
        .on_click(cx.listener(|this, _, _, cx| { this.ctx_close(cx); }))
        .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| { this.ctx_close(cx); }))
        // at the pointer, flipped above or to its left when it would go past the window's edge (a right click near the bottom: a field's menu)
        .child(gpui::anchored().position(m.at).child(list)).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*; use core::prelude::v1::test;
    fn j(s: &str) -> Value { serde_json::from_str(s).unwrap() }
    /// The composer's machine picker opens at its line: under it when there is room, over it near the window's bottom edge (never clipped).
    #[test] fn a_chat_in_no_project_moves_to_a_project_from_its_menu_and_has_no_subthread() {
        let sep = '\u{1f}';
        let t = serde_json::json!({"id": "h|c1", "title": "quick question", "chat": true, "depth": 0, "menu": [
            {"id": "pin", "label": "Pin", "action": "row-pin", "value": "h|c1"}, {"id": "settle", "label": "Settle", "action": "row-settle", "value": "h|c1"},
            {"id": "move", "label": "Move to project\u{2026}", "sub": [{"label": "amp", "action": "row-move-project", "value": format!("h|c1{sep}p1")}, {"label": "psu", "action": "row-move-project", "value": format!("h|c1{sep}p2")}]}]});
        let it = thread_items(&t, "");
        assert!(!it.iter().any(|i| i.action == "thread-child" || i.action == LOCAL_MOVE), "no project to be under");
        let mv = it.iter().find(|i| i.label == "Move to project\u{2026}").expect("the hub's Move item"); assert_eq!(mv.action, LOCAL_SUB);
        let sub = sub_items(&mv.value);
        assert_eq!(sub.iter().map(|i| (i.label.as_str(), i.action.as_str(), i.value.as_str())).collect::<Vec<_>>(), [("amp", "row-move-project", "h|c1\u{1f}p1"), ("psu", "row-move-project", "h|c1\u{1f}p2")]);
        // the open chat's ▾ menu has it too, from its row in the Chats section
        let d = serde_json::json!({"thread": {"id": "h|c1"}, "sections": [{"id": "chats", "kind": "threads", "rows": [t.clone()]}]});
        assert!(title_items(&d).iter().any(|i| i.action == LOCAL_SUB && i.label == "Move to project\u{2026}"));
        // a thread of a project, or a chat with no project to go to: nothing
        assert!(move_item(&serde_json::json!([{"id": "pin", "label": "Pin", "action": "row-pin", "value": "h|t1"}])).is_none());
        assert!(move_item(&serde_json::json!([{"id": "move", "label": "Move to project\u{2026}", "sub": []}])).is_none());
    }
    #[test] fn a_menu_from_a_control_opens_at_it_and_above_it_near_the_bottom() {
        let b = |x: f32, y: f32| Bounds { origin: point(px(x), px(y)), size: size(px(120.), px(16.)) };
        assert_eq!(anchored(b(500., 300.), px(1000.), 3), point(px(500.), px(320.)), "under it");
        let up = anchored(b(500., 938.), px(1000.), 3);
        assert_eq!(up.x, px(500.)); assert!(up.y + px(3. * 22. + 10.) <= px(938.), "over it: {up:?}");
        assert!(anchored(b(10., 20.), px(60.), 9).y >= px(4.), "never off the top");
    }
    #[test] fn a_file_on_another_computers_hub_and_a_share_offer_download() {
        let dl = Some(("/file?path=%2Fw%2Fa.zip".to_string(), "a.zip".to_string()));
        let v = link_items("/w/a.zip", true, dl);
        assert_eq!(v.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["Open", "Download", "Show in folder", "Copy path"], "Open stays");
        assert_eq!((v[1].action.as_str(), v[1].value.as_str()), (LOCAL_DOWNLOAD, "/file?path=%2Fw%2Fa.zip\na.zip"));
        let tok = "0123456789abcdef0123456789abcdef"; let href = format!("/s/{tok}/a.zip");
        let v = link_items(&href, false, Some((href.clone(), "a.zip".into())));
        assert_eq!(v.iter().map(|i| (i.label.as_str(), i.action.as_str())).collect::<Vec<_>>(), [("Download", LOCAL_DOWNLOAD), ("Copy link", LOCAL_COPY)]);
    }
    #[test] fn a_link_and_a_picture_have_menus() {
        let l = |h: &str, f: bool| link_items(h, f, None).into_iter().map(|i| (i.label, i.action, i.value)).collect::<Vec<_>>();
        assert_eq!(l("mfg/a.zip", true).iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["Open", "Show in folder", "Copy path"]); assert_eq!(l("mfg/a.zip", true)[1], ("Show in folder".into(), LOCAL_FILE_REVEAL.into(), "mfg/a.zip".into()));
        assert_eq!(l("mfg/a.zip", true)[0].1, LOCAL_LINK_FILE, "a file opens inside Backplane, never the system's app");
        // a KiCad file: Open, Open in KiCad (embedded), Show in folder, Copy path
        assert_eq!(l("boards/main/main.kicad_sch", true).iter().map(|x| (x.0.as_str(), x.1.as_str())).collect::<Vec<_>>(),
            [("Open", LOCAL_LINK_FILE), ("Open in KiCad (embedded)", LOCAL_KICAD_EMBED), ("Show in folder", LOCAL_FILE_REVEAL), ("Copy path", LOCAL_COPY)]);
        assert_eq!(l("file:///w/a.kicad_pcb", true).len(), 4);
        assert_eq!(l("/w/case.step", true).iter().map(|x| (x.0.as_str(), x.1.as_str())).collect::<Vec<_>>(),
            [("Open in SolidCraft", LOCAL_SOLIDCRAFT_OPEN), ("Show in folder", LOCAL_FILE_REVEAL), ("Copy path", LOCAL_COPY)]);
        assert_eq!(l("/w/case.sc", true).iter().map(|x| (x.0.as_str(), x.1.as_str())).collect::<Vec<_>>(),
            [("Open in SolidCraft", LOCAL_SOLIDCRAFT_OPEN), ("Show in folder", LOCAL_FILE_REVEAL), ("Copy path", LOCAL_COPY)]);
        assert_eq!(l("https://x.io", false).iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), [LOCAL_URL_OPEN, LOCAL_COPY]); assert_eq!(l("javascript:x", false).len(), 1);
        assert_eq!(image_items("/h/a.png").iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["Copy image", "Save image as\u{2026}", "Open", "Show in folder", "Copy path"]);
        assert_eq!(image_items("").iter().map(|i| i.action.as_str()).collect::<Vec<_>>(), [LOCAL_COPY_IMAGE, LOCAL_SAVE_IMAGE], "a picture with no file of its own (a web picture, a relative one) still copies and saves");
        assert_eq!(image_items("docs/a.png").len(), 2);
    }
    #[test] fn the_thread_names_menu_offers_rename_its_place_and_the_hubs_thread_menu() {
        let d = j(r#"{"thread":{"id":"http://h:1|t7","menu":[{"label":"Diff","action":"diff","value":""},{"label":"Snooze","action":"snooze","value":"","options":[{"label":"1 hour","value":"1h"}]},{"label":"Delete","action":"row-delete","value":"t7","danger":true}]},
            "projects":[{"id":"http://h:1|p1","threads":[{"id":"http://h:1|t7","title":"x","canChild":true,"depth":0}]}]}"#);
        let it = title_items(&d);
        assert_eq!(it.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["Find in thread", "Rename", "Regenerate title", "New subthread", "Context & Prompt", "Diff", "Snooze 1 hour", "Delete"]);
        assert_eq!(it[0].action, LOCAL_SEARCH); assert_eq!((it[1].action.as_str(), it[1].value.as_str()), ("row-rename", "t7")); assert_eq!(it[3].value, "t7|p1");
        assert!(title_items(&j(r#"{"thread":null}"#)).is_empty(), "no thread, no menu");
        let sub = j(r#"{"thread":{"id":"h|c1"},"projects":[{"id":"h|p1","threads":[{"id":"h|t1","title":"a","children":[{"id":"h|c1","title":"b","depth":1,"canChild":false}]}]}]}"#);
        let names: Vec<String> = title_items(&sub).into_iter().map(|i| i.label).collect(); assert!(names.contains(&"Move to top level".to_string()) && !names.contains(&"New subthread".to_string()), "{names:?}");
    }
    #[test] fn a_thread_row_offers_what_the_hub_does() {
        let t = j(r#"{"id":"http://h:1|t7","pinned":false,"canChild":true,"lead":[{"label":"Settle","action":"row-settle","value":"http://h:1|t7"}],"trail":[{"label":"Delete"},{"label":"Snooze","options":[{"label":"1 hour","value":"http://h:1|t7|1h"}]}]}"#);
        let it = thread_items(&t, "p1");
        let names: Vec<&str> = it.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(names, ["Pin", "Settle", "Snooze 1 hour", "New subthread", "Rename", "Regenerate title", "Delete"], "no Archive: it is Settle");
        assert_eq!(it[3].value, "t7|p1"); assert_eq!(it[4].value, "t7"); assert!(it.last().unwrap().confirm && !it[0].confirm);
        let pinned = j(r#"{"id":"t1","pinned":true}"#); assert_eq!(thread_items(&pinned, "p")[0].action, "row-unpin");
    }
    fn sent(c: &Option<Command>) -> Option<(String, String)> { match c { Some(Command::Action(a, v)) => Some((a.clone(), v.clone())), _ => None } }
    #[test] fn the_keyboard_moves_the_highlight_round_the_menu() {
        use Nav::*;
        assert_eq!(step(None, 3, Down), Some(0), "the first Down takes the first row"); assert_eq!(step(None, 3, Up), Some(2), "the first Up the last");
        assert_eq!(step(Some(0), 3, Down), Some(1)); assert_eq!(step(Some(2), 3, Down), Some(0), "Down wraps round"); assert_eq!(step(Some(0), 3, Up), Some(2), "Up wraps round");
        assert_eq!(step(Some(1), 3, Home), Some(0)); assert_eq!(step(None, 3, End), Some(2)); assert_eq!(step(None, 3, Home), Some(0));
        assert_eq!(step(Some(7), 3, Down), Some(0), "a row past the end (a shorter second menu) counts as none");
        for k in [Up, Down, Home, End] { assert_eq!(step(None, 0, k), None, "an empty menu has no highlight"); assert_eq!(step(Some(0), 0, k), None); }
        assert_eq!(step(Some(0), 1, Down), Some(0)); assert_eq!(step(Some(0), 1, Up), Some(0));
    }
    #[test] fn delete_asks_in_the_menu_and_the_second_click_deletes() {
        let t = j(r#"{"id":"http://h:1|t7","pinned":false}"#);
        let mut m = Menu { at: Point::default(), items: thread_items(&t, "p1"), armed: None, probe: "ctx", cur: None };
        let del = m.items.iter().position(|i| i.action == "row-delete").unwrap();
        let s1 = press(&mut m, del, &Value::Null);
        assert_eq!(sent(&s1.send), Some(("row-delete".into(), "http://h:1|t7".into())), "the first click arms the hub's confirm"); assert!(!s1.close && m.armed == Some(del));
        assert_eq!(armed_label(&m.items[del]), "Click again to delete");
        let armed = j(r#"{"deleting":{"id":"http://h:1|t7"}}"#);
        let s2 = press(&mut m, del, &armed); assert_eq!(sent(&s2.send), Some(("row-delete".into(), "http://h:1|t7".into()))); assert!(s2.close, "the second click deletes and shuts the menu");
        // the hub forgot the armed delete in between (a sidebar page): the click arms it again, the menu stays
        let mut m2 = Menu { at: Point::default(), items: thread_items(&t, "p1"), armed: Some(del), probe: "ctx", cur: None };
        let s3 = press(&mut m2, del, &Value::Null); assert!(!s3.close && sent(&s3.send).is_some());
        // shut with Delete armed: the hub's confirm goes too; shut with nothing armed sends nothing
        assert_eq!(sent(&disarm(&m2)), Some(("delete-no".into(), String::new()))); m2.armed = None; assert!(disarm(&m2).is_none());
        // a project's Remove asks in the menu, the hub hears only the second click
        let mut p = Menu { at: Point::default(), items: project_items("p1"), armed: None, probe: "ctx", cur: None };
        let s = press(&mut p, 5, &Value::Null); assert!(s.send.is_none() && !s.close); assert_eq!(armed_label(&p.items[5]), "Click again to remove"); assert!(disarm(&p).is_none());
        let s = press(&mut p, 5, &Value::Null); assert_eq!(sent(&s.send), Some(("proj-remove".into(), "p1".into()))); assert!(s.close);
        // any other item does what it says at once
        let mut m3 = Menu { at: Point::default(), items: thread_items(&t, "p1"), armed: None, probe: "ctx", cur: None }; let s = press(&mut m3, 0, &Value::Null); assert!(s.close && sent(&s.send).unwrap().0 == "row-pin");
    }
    #[test] fn the_thread_names_menu_asks_before_its_delete_too() {
        let d = j(r#"{"thread":{"id":"http://h:1|t7","menu":[{"label":"Diff","action":"diff","value":""},{"label":"Delete","action":"row-delete","value":"t7","danger":true}]},"projects":[]}"#);
        let it = title_items(&d); assert!(it.iter().find(|i| i.label == "Delete").unwrap().confirm && !it.iter().find(|i| i.label == "Diff").unwrap().confirm);
    }
    #[test] fn a_project_offers_new_thread_new_swarm_rename_badge_and_a_confirmed_remove() {
        let on = serde_json::json!([{"value":"p1","label":"New thread on desk"},{"value":"L~p9","label":"New thread on lap (away)"}]);
        let it = project_items_on("p1", &on); assert_eq!(it.iter().map(|i| (i.label.as_str(), i.value.as_str())).take(3).collect::<Vec<_>>(), [("New thread on desk", "p1"), ("New thread on lap (away)", "L~p9"), ("New swarm", "p1")]);
        assert_eq!(it[1].action, "new-thread");
        let it = project_items("p1"); assert_eq!(it.iter().map(|i| i.action.as_str()).collect::<Vec<_>>(), ["new-thread", "swarm-new", LOCAL_INTENT, "proj-rename", "look", "proj-remove"]); assert!(it[5].confirm && !it[3].confirm && it[3].value == "p1" && it[1].value == "p1");
    }
    #[test] fn no_row_offers_archive() {
        for t in [j(r#"{"id":"h|t7","lead":[{"label":"Unarchive","action":"row-unarchive","value":"h|t7"}]}"#), j(r#"{"id":"h|t8"}"#)] {
            let it = thread_items(&t, "p1"); assert!(it.iter().all(|i| i.action != "row-archive"), "{:?}", it.iter().map(|i| &i.action).collect::<Vec<_>>());
        }
    }
    #[test] fn move_under_offers_every_row_but_itself_its_subtree_and_its_parent() {
        let d = j(r#"{"projects":[{"id":"h|p1","threads":[{"id":"h|a","title":"A","depth":0},{"id":"h|b","title":"B","depth":1},{"id":"h|c","title":"C","depth":2},{"id":"h|d","title":"D","depth":0}],"settled":[{"id":"h|e","title":"E","depth":0}]},{"id":"h|p2","threads":[{"id":"h|x","title":"X","depth":0}]}]}"#);
        let vals = |tid: &str| parent_choices(&d, "p1", tid).into_iter().map(|i| i.value).collect::<Vec<_>>();
        assert_eq!(vals("b"), ["b|d", "b|e"], "not itself, not its child C, not its parent A, never another project's X");
        assert_eq!(vals("a"), ["a|d", "a|e"]); assert_eq!(vals("d"), ["d|a", "d|b", "d|c", "d|e"]);
        assert!(parent_choices(&d, "p1", "zz").is_empty() && parent_choices(&d, "p9", "a").is_empty());
        let it = thread_items(&j(r#"{"id":"h|b","depth":1}"#), "p1"); let m = it.iter().find(|i| i.action == LOCAL_MOVE).unwrap(); assert_eq!(m.value, "b|p1");
    }
    #[test] fn an_armed_item_reads_in_the_language_in_force() {
        let t = j(r#"{"id":"h|t7"}"#); let items = thread_items(&t, "p1");
        let del = items.iter().find(|i| i.action == "row-delete").unwrap(); let arch = Item { confirm: true, label: "Archive".into(), action: "row-archive".into(), value: "h|t7".into(), note: String::new() };
        assert_eq!((shown_armed_label(del), shown_armed_label(&arch)), ("Click again to delete".to_string(), "Click again to archive".to_string()));
        crate::i18n::with_lang("ja", || {
            assert_eq!(shown_armed_label(del), crate::i18n::catalog().japanese("Click again to delete").unwrap());
            assert!(!shown_armed_label(&arch).contains("Archive") && !shown_armed_label(&arch).contains("archive"), "{}", shown_armed_label(&arch));
        });
    }
    #[test] fn only_a_subthread_offers_to_move_to_the_top_level() {
        let sub = j(r#"{"id":"http://h:1|t8","depth":1,"canChild":true}"#); let it = thread_items(&sub, "p1");
        let m = it.iter().find(|i| i.label == "Move to top level").unwrap(); assert_eq!((m.action.as_str(), m.value.as_str()), ("row-detach", "t8"));
        assert!(thread_items(&j(r#"{"id":"t1","depth":0}"#), "p1").iter().all(|i| i.action != "row-detach") && thread_items(&j(r#"{"id":"t1"}"#), "p1").iter().all(|i| i.action != "row-detach"));
    }
    /// 11 Nov: the sections sidebar's project menu had only Pin, New swarm and a Move to per group (some twice); it is the hub's whole menu again.
    #[test] fn a_section_project_menu_is_the_hubs_with_move_to_group_a_second_menu() {
        let menu = serde_json::json!([
            {"id":"pin","label":"Pin project","action":"project-pin","value":"k1"}, {"id":"swarm","label":"New swarm","action":"swarm-new","value":"p1"},
            {"id":"rename","label":"Rename","action":"proj-rename","value":"p1"}, {"id":"badge","label":"Badge","action":"look","value":"p1"},
            {"id":"open","label":"Open folder","action":"open-folder","value":"/w/p1"},
            {"id":"move","label":"Move to group","action":"","value":"","sub":[{"id":"group","label":"Nordic","action":"group-move","value":"k1\u{1f}folder:/w/n"},{"id":"new-group","label":"New group\u{2026}","action":"group-new-start","value":"k1"}]},
            {"id":"archive","label":"Archive","action":"project-archive","value":"k1"}, {"id":"remove","label":"Remove project","action":"proj-remove","value":"p1","confirm":true}]);
        let it = section_items(&menu);
        assert_eq!(it.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["Pin project", "New swarm", "Rename", "Badge", "Open folder", "Move to group", "Archive", "Remove project"]);
        assert_eq!((it[4].action.as_str(), it[4].value.as_str()), (LOCAL_FILE_OPEN, "/w/p1"), "the folder opens on the hub's machine");
        assert!(it[7].confirm && it[7].action == "proj-remove" && !it[0].confirm, "Remove asks first");
        assert_eq!(armed_label(&it[7]), "Click again to remove");
        assert_eq!(it[5].action, LOCAL_SUB);
        let sub = sub_items(&it[5].value);
        assert_eq!(sub, vec![item("Nordic", "group-move", "k1\u{1f}folder:/w/n", false), item("New group\u{2026}", "group-new-start", "k1", false)]);
        assert!(section_items(&Value::Null).is_empty(), "an older hub: the window's own menu");
    }
    #[test] fn cad_file_links_offer_open_in_solidcraft() {
        for p in ["mech/case.step", "mech/part.sc", "model.stl"] {
            let items = link_items(p, true, None);
            assert_eq!(items.iter().filter(|i| i.action == LOCAL_SOLIDCRAFT_OPEN || i.action == LOCAL_LINK_FILE).count(), 1, "{p}");
            assert!(items.iter().any(|i| i.action == LOCAL_SOLIDCRAFT_OPEN && i.label == "Open in SolidCraft"), "{p}");
        }
        assert!(!link_items("board.kicad_pcb", true, None).iter().any(|i| i.action == LOCAL_SOLIDCRAFT_OPEN));
    }
    #[test] fn a_text_fields_menu_offers_what_it_can_do() {
        let labels = |v: Vec<Item>| v.iter().map(|i| { assert_eq!(i.action, LOCAL_FIELD); (i.label.clone(), i.value.clone()) }).collect::<Vec<_>>();
        let l = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(labels(field_items(false, false)), [l("Paste", "paste")], "an empty field: Paste only");
        assert_eq!(labels(field_items(false, true)), [l("Paste", "paste"), l("Select all", "all")], "no selection");
        assert_eq!(labels(field_items(true, true)), [l("Cut", "cut"), l("Copy", "copy"), l("Paste", "paste"), l("Select all", "all")]);
        for (lang, want) in [("ja", ["切り取り", "コピー", "貼り付け", "すべて選択"]), ("es", ["Cortar", "Copiar", "Pegar", "Seleccionar todo"])] {
            crate::i18n::with_lang(lang, || assert_eq!(field_items(true, true).iter().map(|i| crate::i18n::trs(&i.label)).collect::<Vec<_>>(), want, "{lang}"));
        }
    }
    #[test] fn a_right_click_on_a_message_with_nothing_selected_copies_it_or_selects_all() {
        let v = message_items("R1 is the anode load.\n\nR2 biases the cathode.");
        assert_eq!(v.iter().map(|i| (i.label.as_str(), i.action.as_str(), i.value.as_str())).collect::<Vec<_>>(),
            [("Copy message", LOCAL_COPY, "R1 is the anode load.\n\nR2 biases the cathode."), ("Select all", LOCAL_SELECT_ALL, "")]);
        assert_eq!(message_items("").iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["Select all"], "nothing to copy: Select all alone");
        for (lang, want) in [("ja", ["メッセージをコピー", "すべて選択"]), ("es", ["Copiar mensaje", "Seleccionar todo"])] {
            crate::i18n::with_lang(lang, || assert_eq!(message_items("x").iter().map(|i| crate::i18n::trs(&i.label)).collect::<Vec<_>>(), want, "{lang}"));
        }
    }
    #[test] fn the_terminals_menu_copies_only_a_selection_and_always_pastes() {
        let l = |v: Vec<Item>| v.into_iter().map(|i| { assert_eq!(i.action, LOCAL_TERM); (i.label, i.value) }).collect::<Vec<_>>();
        assert_eq!(l(term_items(true)), [("Copy".to_string(), "copy".to_string()), ("Paste".to_string(), "paste".to_string())]);
        assert_eq!(l(term_items(false)), [("Paste".to_string(), "paste".to_string())]);
    }
    #[test] fn selection_items_offer_copy_and_quote_when_non_empty() {
        assert!(selection_items("").is_empty());
        let items = selection_items("line one\nline two");
        assert_eq!(items.len(), 2);
        assert_eq!((items[0].label.as_str(), items[0].action.as_str(), items[0].value.as_str()), ("Copy", LOCAL_COPY, "line one\nline two"));
        assert_eq!((items[1].label.as_str(), items[1].action.as_str(), items[1].value.as_str()), ("Quote", LOCAL_QUOTE, "line one\nline two"));
        assert_eq!(crate::i18n::t("menu.quote"), "Quote");
        crate::i18n::with_lang("es", || assert_eq!(crate::i18n::t("menu.quote"), "Citar"));
        crate::i18n::with_lang("ja", || assert_eq!(crate::i18n::t("menu.quote"), "引用"));
    }
    #[test] fn filed_thread_menu_has_remove_from_folder_and_no_move_to_top_level() {
        let row = serde_json::json!({
            "id": "h|t1", "title": "Bring-up", "pinned": false, "depth": 0, "inFolder": true, "folder": "f1",
            "menu": [
                {"id": "pin", "label": "Pin", "action": "row-pin", "value": "h|t1"},
                {"id": "settle", "label": "Settle", "action": "row-settle", "value": "h|t1"},
                {"id": "file", "label": "Move to folder\u{2026}", "action": "", "value": "", "sub": [
                    {"id": "folder", "label": "Other", "action": "thread-file", "value": "h|t1\u{1f}f2"},
                    {"id": "new-folder", "label": "New folder\u{2026}", "action": "folder-new-start", "value": "k1\u{1f}t1"}
                ]},
                {"id": "unfile", "label": "Remove from folder", "action": "thread-file", "value": "h|t1\u{1f}"}
            ]
        });
        let items = thread_items(&row, "p1");
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert!(labels.contains(&"Move to folder\u{2026}"), "{labels:?}");
        assert!(labels.contains(&"Remove from folder"), "{labels:?}");
        assert!(!labels.contains(&"Move to top level"), "filed rows must not get bogus Move to top level: {labels:?}");
    }
}
