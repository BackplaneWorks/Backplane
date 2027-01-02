//! The right-click menu on the sidebar's rows: a thread or subthread (Pin, Settle, Snooze, New subthread, Rename, Archive, Delete) and a project (New thread, Remove). Each item is a
//! hub action the hub already answers (commands/actions.rs); Delete and Remove ask in the menu itself, as 0.14 did (law menu_delete_asks): the first
//! click turns the item into "Click again to delete", the second does it; nothing is drawn over the window. A thread's Delete arms the hub's own
//! confirm with the first click (`@del`), and a menu shut with it armed disarms it (`delete-no`). The menu opens where the mouse was pressed.
use crate::{hub::Command, screens::attach::raw_id, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Item { pub label: String, pub action: String, pub value: String, pub confirm: bool, /** what an armed item says it does, the hub's words (a bot's Delete bot: what goes with it); "" for none */ pub note: String }
#[derive(Clone, Debug)]
pub struct Menu { pub at: Point<Pixels>, pub items: Vec<Item>, /// the item whose confirming click is awaited
    pub armed: Option<usize>, pub armed_at: Option<std::time::Instant>, /// the probe ids of its entries are `<probe>:<label>` ("ctx" unless the opener names its own, e.g. "run-on")
    pub probe: &'static str, /// the highlighted row: Up/Down/Home/End move it, the pointer over a row puts it there, Enter or Space takes it
    pub cur: Option<usize>, pub scroll: ScrollHandle }
impl Menu { pub fn new(at: Point<Pixels>, items: Vec<Item>, probe: &'static str) -> Self { Menu { at, items, armed: None, armed_at: None, probe, cur: None, scroll: ScrollHandle::new() } } }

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
    /* i18n-ok: menu labels, drawn through trs in render */ if super::linkroute::whole_path(path) { v.extend([item("Open", LOCAL_FILE_OPEN, path, false), item("Show in folder", LOCAL_FILE_REVEAL, path, false), item("Copy path", LOCAL_COPY, path, false)]); }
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
    let qid = string(t, "id");
    let mut v = vec![];
    /* i18n-ok: menu labels, tested; drawn through trs in render */ v.push(if t["pinned"].as_bool().unwrap_or(false) { item("Unpin", "row-unpin", &qid, false) } else { item("Pin", "row-pin", &qid, false) });
    if let Some(l) = t["lead"].as_array().and_then(|l| l.first()) { v.push(item(&string(l, "label"), &string(l, "action"), &string(l, "value"), false)); }
    // a row of the sections (the hub's `menu`): Settle or Unsettle, by hand (the clock never settles a pinned thread)
    else if let Some(m) = t["menu"].as_array().and_then(|m| m.iter().find(|x| matches!(x["id"].as_str(), Some("settle" | "unsettle")))) { v.push(item(&string(m, "label"), &string(m, "action"), &string(m, "value"), false)); }
    /* i18n-ok: menu labels, tested; drawn through trs in render */ for o in t["trail"].as_array().into_iter().flatten().flat_map(|x| x["options"].as_array().into_iter().flatten()) { v.push(item(&format!("Snooze {}", string(o, "label").to_lowercase()), "row-snooze", &string(o, "value"), false)); }
    // a chat in no project (the hub's `chat`): Move to project… (the hub's `menu` item, a second menu of the projects), and no subthread: it has no project to be under
    let chat = t["chat"] == true;
    v.extend(move_item(&t["menu"]));
    v.extend(move_machine_item(&t["menu"]));
    v.extend(folder_items(&t["menu"]));
    /* i18n-ok: menu labels, tested; drawn through trs in render */ if !chat && t["canChild"].as_bool().unwrap_or(true) { v.push(item("New subthread", "thread-child", &format!("{}|{}", raw_id(&qid), project), false)); }
    /* i18n-ok: menu labels, tested; drawn through trs in render */ if t["depth"].as_u64().unwrap_or(0) > 0 { v.push(item("Move to top level", "row-detach", raw_id(&qid), false)); }
    /* i18n-ok: menu labels, tested; drawn through trs in render */ if t["depth"].is_u64() && !project.is_empty() { v.push(item("Move under\u{2026}", LOCAL_MOVE, &format!("{}|{}", raw_id(&qid), project), false)); }
    /* i18n-ok: menu labels, tested; drawn through trs in render */ v.push(item("Rename", "row-rename", raw_id(&qid), false));
    /* i18n-ok: menu labels, tested; drawn through trs in render */ v.push(item("Regenerate title", "row-retitle", raw_id(&qid), false));
    // no Archive: it is Settle (the hub reads an archive as a settle), already above
    /* i18n-ok: menu labels, tested; drawn through trs in render */ v.push(item("Delete", "row-delete", &qid, true));
    v
}
/// The threads a thread may go under (Move under…): the project's rows as the sidebar shows them (live, then settled), not the thread itself,
/// not a row of its own subtree (the rows after it that stand deeper) and not the parent it has now; `(title, row-reparent value)` each.
/// The hub checks the move again (same project, no cycle).
pub fn parent_choices(data: &Value, project: &str, tid: &str) -> Vec<Item> {
    let Some(p) = data["projects"].as_array().into_iter().flatten().find(|p| raw_id(p["id"].as_str().unwrap_or("")) == project) else { return vec![] };
    let rows: Vec<&Value> = ["threads", "settled"].iter().flat_map(|k| p[*k].as_array().into_iter().flatten()).collect();
    let depth = |r: &Value| r["depth"].as_u64().unwrap_or(0);
    let Some(at) = rows.iter().position(|r| raw_id(&string(r, "id")) == tid) else { return vec![] };
    let d = depth(rows[at]);
    let subtree_end = rows[at + 1..].iter().position(|r| depth(r) <= d).map_or(rows.len(), |n| at + 1 + n);
    let parent = (d > 0).then(|| rows[..at].iter().rev().find(|r| depth(r) < d).map(|r| raw_id(&string(r, "id")).to_string())).flatten();
    rows.iter().enumerate().filter(|(i, r)| (*i < at || *i >= subtree_end) && parent.as_deref() != Some(raw_id(&string(r, "id"))))
        .map(|(_, r)| item(&string(r, "title"), "row-reparent", &format!("{tid}|{}", raw_id(&string(r, "id"))), false)).collect()
}
/// A thread's row in the sidebar's picture (top level, settled or a subthread under another), by its raw id.
fn find_row<'a>(v: &'a Value, rid: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => { if m.get("id").and_then(Value::as_str).map_or(false, |id| raw_id(id) == rid) && m.contains_key("title") { return Some(v) } m.values().find_map(|x| find_row(x, rid)) }
        Value::Array(a) => a.iter().find_map(|x| find_row(x, rid)),
        _ => None,
    }
}
/// The thread's own menu: the ▾ beside its name in the top bar, and a right click on the name (the old header's thread menu). Rename and the
/// thread's place (New subthread, Move to top level), then the hub's thread menu (Diff, Terminal, Find file, Snooze, Delete); the header's
/// tools (Pin, Settle, Archive, Fork) are on the header itself. Empty with no thread.
pub fn title_items(data: &Value) -> Vec<Item> {
    let thread = &data["thread"];
    let rid = raw_id(thread["id"].as_str().unwrap_or("")).to_string();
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
    data["sections"].as_array()?.iter().filter(|s| s["id"] == crate::keys::CHATS).flat_map(|s| s["rows"].as_array().into_iter().flatten()).find(|t| raw_id(t["id"].as_str().unwrap_or("")) == rid)
}
/// The items for a project's header.
/// A project that is also on linked machines (the hub's `newOn`): one New thread per machine, this one first, each naming its machine.
pub fn new_items(pid_raw: &str, new_on: &Value) -> Vec<Item> {
    // (the hub's machine picker: a machine, Wait for <machine>, Clone it here, a Boat; one it says is not ready yet is left out)
    let on: Vec<Item> = new_on.as_array().into_iter().flatten().filter(|n| n["disabled"] != true).map(|n| item(&string(n, "label"), n["action"].as_str().filter(|a| !a.is_empty()).unwrap_or("new-thread"), &string(n, "value"), false)).filter(|i| !i.label.is_empty() && !i.value.is_empty()).collect();
    /* i18n-ok: menu labels, drawn through trs in render */ if on.len() > 1 { on } else { vec![item("New thread", "new-thread", pid_raw, false)] }
}
/// The composer's machine picker (the hub's `newOn`, default first): a machine or Wait for one is chosen for the next new thread (`run-on`
/// `<project>|<where>`); Clone it here and a Boat send their own action. One the hub says is not ready is left out.
pub fn run_items(pid_raw: &str, new_on: &Value) -> Vec<Item> {
    new_on.as_array().into_iter().flatten().filter(|n| n["disabled"] != true).filter_map(|n| {
        let (label, value) = (string(n, "label"), string(n, "value")); if label.is_empty() || value.is_empty() { return None }
        Some(match n["action"].as_str().filter(|a| !a.is_empty()) { Some(a) => item(&label, a, &value, false), None => item(&label, "run-on", &format!("{pid_raw}|{value}"), false) })
    }).collect()
}
pub fn project_items_on(pid_raw: &str, new_on: &Value) -> Vec<Item> { let mut v = new_items(pid_raw, new_on); /* i18n-ok: a menu label, drawn through trs in render */ v.push(item("New swarm", "swarm-new", pid_raw, false)); v.extend(project_rest(pid_raw)); v }
/// A project's menu with the hub's Link with… entries (a project with no remote: `linkWith`, each `proj-link`) before Remove.
pub fn project_items_of(pid_raw: &str, project: &Value) -> Vec<Item> {
    let mut v = project_items_on(pid_raw, &project["newOn"]);
    let at = v.len().saturating_sub(1);
    if super::projects::movable(pid_raw) { v.insert(at, item(&crate::i18n::trs("Change folder"), "picker-move", pid_raw, false)); }
    for (i, l) in project["linkWith"].as_array().into_iter().flatten().enumerate() { v.insert(at + i, item(&string(l, "label"), "proj-link", &string(l, "value"), false)); }
    v
}
/// A project row's menu in the hub's sections: the hub's `menu` (present/sections.rs `project_menu`) as it is, Open folder the window's own
/// (the folder opens on the hub's machine) and Move to group a second menu. The hub decides the items, their order and which group is left out.
pub fn section_items(menu: &Value) -> Vec<Item> {
    fn one(i: &Value) -> Item {
        let (id, label, action, value) = (string(i, "id"), string(i, "label"), string(i, "action"), string(i, "value"));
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
        Item { note: string(i, "note"), ..item(&label, &action, &value, i["confirm"] == true) }
    }
    let mut items: Vec<_> = menu.as_array().into_iter().flatten().map(one).filter(|i| !i.label.is_empty() && (!i.action.is_empty())).collect();
    if let Some(at) = items.iter().position(|i| i.action == "proj-remove" && super::projects::movable(&i.value)) {
        let id = items[at].value.clone();
        items.insert(at, item(&crate::i18n::trs("Change folder"), "picker-move", &id, false));
    }
    items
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
        let images = self.screens.images.clone();
        cx.spawn(async move |weak, cx| {
            let fallback = save.img.clone();
            let img = cx.background_executor().spawn(async move { images.original(&save) }).await
                .unwrap_or_else(|e| { eprintln!("copy image: {e}; copying the picture as drawn"); fallback });
            let _ = weak.update(cx, |this, cx| {
                cx.write_to_clipboard(ClipboardItem::new_image(&img));
                this.media_feedback("lightbox".into(), true, cx);
            });
        }).detach();
    }
    pub(crate) fn file_open(&mut self, path: &str, reveal: bool) {
        let thread = raw_id(self.data["thread"]["id"].as_str().unwrap_or("")).to_string();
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
        m.cur = step(m.cur, m.items.len(), key);
        if let Some(i) = m.cur { m.scroll.scroll_to_item(i); }
        cx.notify();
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
                    raw_id(&id).contains('~') || self.selected != raw_id(&id) || self.thread_source != "hub" { return }
                let open = a == PREVIEW_OPEN;
                let params = serde_json::json!({"thread":raw_id(&id),"path":rel,"how":if open {"open"} else {"reveal"}});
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
        if m.items.get(i).map_or(false, |it| it.action == "new-thread" || super::tools::makes_thread(&it.action)) { self.arm_new(cx); }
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
        m.armed_at = Some(std::time::Instant::now());
        return Step { send: if it.action == "row-delete" { send } else { None }, close: false };
    }
    if it.confirm && m.armed_at.is_some_and(super::confirm::early) { return Step { send: None, close: false } }
    if it.action == "row-delete" && raw_id(&string(&data["deleting"], "id")) != raw_id(&it.value) { return Step { send, close: false } }
    Step { send, close: true }
}
/// A menu shut with a thread's Delete armed: the hub's confirm goes too, so a later Delete asks again.
pub fn disarm(m: &Menu) -> Option<Command> {
    let it = m.items.get(m.armed?)?;
    (it.action == "row-delete").then(|| Command::Action("delete-no".into(), String::new()))
}
/// The note of a project's Remove while something of the project runs: its second click says that it stops the agents and commands.
pub const RUNS: &str = "runs";
/// What an armed item says (0.14's words).
pub fn armed_label(it: &Item) -> String {
    /* i18n-ok: menu labels, tested; drawn through trs in render */ match it.action.as_str() { "row-delete" => "Click again to delete".into(), "proj-remove" => if it.note.is_empty() { "Click again to remove".into() } else { "Click again to remove it and stop its agents and their commands".into() }, _ => format!("Click again to {}", it.label.to_lowercase()) }
}

/// `armed_label` as drawn: the catalog's words for it, the item's own label translated inside.
pub fn shown_armed_label(it: &Item) -> String {
    if !it.note.is_empty() && it.action != "proj-remove" { return format!("{} {}", crate::i18n::trs(&it.note), crate::i18n::trs("Click again to delete")) }
    match it.action.as_str() { "row-delete" | "proj-remove" => crate::i18n::trs(&armed_label(it)), _ => crate::i18n::tf("gpui.ctx.click.again.to", &[("what", crate::i18n::trs(&it.label).to_lowercase().into())]) }
}

/// A thread's Delete with terminals open in it (this machine's: a linked one's are not known here): how many are closed with it.
fn with_terms(it: &Item, data: &Value) -> Item {
    let (mut it, n) = (it.clone(), data["deleting"]["terms"].as_u64().unwrap_or(0));
    if it.action == "row-delete" && n > 0 && raw_id(&string(&data["deleting"], "id")) == raw_id(&it.value) { it.note = crate::i18n::tf("gpui.ctx.delete.terms", &[("n", n.into())]) }
    it
}

/// Where a menu of `n` entries opens from a control: its left edge under the control, or above it when below there is not room for all of it
/// (an entry is about 22 px scaled by text size, the border and padding 10 px; 4 px of air).
pub fn anchored(from: Bounds<Pixels>, window_h: Pixels, n: usize) -> Point<Pixels> {
    let h = px(n as f32 * 22. * crate::scale::s() + 10.);
    let below = from.origin.y + from.size.height + px(4.);
    let y = if below + h <= window_h - px(4.) { below } else { (from.origin.y - h - px(4.)).max(px(4.)) };
    point(from.origin.x, y)
}

/// The menu over everything, with a backdrop that closes it; never past the window's edge.
pub fn render(cx: &mut Context<Backplane>, window: &Window, light: bool, m: &Menu, data: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let max_h = (window.viewport_size().height - px(8.)).max(px(64.));
    let mut list = div().id("ctx-menu-list").track_scroll(&m.scroll).min_w(px(190.)).max_h(max_h).overflow_y_scroll().flex().flex_col().py_1().border_1().border_color(c("line")).bg(c("panel")).text_size(crate::scale::tpx(12.)).occlude();
    for (i, it) in m.items.iter().enumerate() {
        let (armed, lit) = (m.armed == Some(i), m.cur == Some(i));
        let label = if armed { shown_armed_label(&with_terms(it, data)) } else if it.action == LOCAL_SUB { format!("{} \u{203a}", crate::i18n::trs(&it.label)) } else if it.action == LOCAL_QUOTE { crate::i18n::t("menu.quote") } else { crate::i18n::trs(&it.label) };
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
    div().absolute().inset_0()
        // the whole window behind the menu is out of reach, the wheel too: what was clicked must not scroll away under its open menu
        .child(div().id("ctx-backdrop").absolute().inset_0().occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| { cx.stop_propagation(); this.ctx_close(cx); }))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| { cx.stop_propagation(); this.ctx_close(cx); })))
        // at the pointer, flipped above or to its left when it would go past the window's edge (a right click near the bottom: a field's menu)
        .child(gpui::anchored().position(m.at).child(list)).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*; use core::prelude::v1::test;
    fn j(s: &str) -> Value { serde_json::from_str(s).unwrap() }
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
        let mut m = Menu::new(Point::default(), thread_items(&t, "p1"), "ctx");
        let del = m.items.iter().position(|i| i.action == "row-delete").unwrap();
        let s1 = press(&mut m, del, &Value::Null);
        assert_eq!(sent(&s1.send), Some(("row-delete".into(), "http://h:1|t7".into())), "the first click arms the hub's confirm"); assert!(!s1.close && m.armed == Some(del));
        assert_eq!(armed_label(&m.items[del]), "Click again to delete");
        // the terminals open in it are named, for this thread only
        for (d, want) in [(r#"{"deleting":{"id":"http://h:1|t7","terms":2}}"#, "2 terminals in it are closed too. Click again to delete"), (r#"{"deleting":{"id":"http://h:1|t7","terms":1}}"#, "1 terminal in it is closed too. Click again to delete"), (r#"{"deleting":{"id":"http://h:1|t7","terms":0}}"#, "Click again to delete"), (r#"{"deleting":{"id":"http://h:1|t8","terms":2}}"#, "Click again to delete"), ("{}", "Click again to delete")] { assert_eq!(shown_armed_label(&with_terms(&m.items[del], &j(d))), want) }
        let armed = j(r#"{"deleting":{"id":"http://h:1|t7"}}"#);
        m.armed_at = None;
        let s2 = press(&mut m, del, &armed); assert_eq!(sent(&s2.send), Some(("row-delete".into(), "http://h:1|t7".into()))); assert!(s2.close, "the second click deletes and shuts the menu");
        // the hub forgot the armed delete in between (a sidebar page): the click arms it again, the menu stays
        let mut m2 = Menu { armed: Some(del), ..Menu::new(Point::default(), thread_items(&t, "p1"), "ctx") };
        let s3 = press(&mut m2, del, &Value::Null); assert!(!s3.close && sent(&s3.send).is_some());
        // shut with Delete armed: the hub's confirm goes too; shut with nothing armed sends nothing
        assert_eq!(sent(&disarm(&m2)), Some(("delete-no".into(), String::new()))); m2.armed = None; assert!(disarm(&m2).is_none());
        // a project's Remove asks in the menu, the hub hears only the second click
        let mut p = Menu::new(Point::default(), project_items_on("p1", &Value::Null), "ctx");
        let s = press(&mut p, 5, &Value::Null); assert!(s.send.is_none() && !s.close); assert_eq!(armed_label(&p.items[5]), "Click again to remove"); p.items[5].note = RUNS.into(); assert_eq!(shown_armed_label(&p.items[5]), "Click again to remove it and stop its agents and their commands"); assert!(disarm(&p).is_none());
        p.armed_at = None;
        let s = press(&mut p, 5, &Value::Null); assert_eq!(sent(&s.send), Some(("proj-remove".into(), "p1".into()))); assert!(s.close);
        // any other item does what it says at once
        let mut m3 = Menu::new(Point::default(), thread_items(&t, "p1"), "ctx"); let s = press(&mut m3, 0, &Value::Null); assert!(s.close && sent(&s.send).unwrap().0 == "row-pin");
    }
    #[test] fn the_thread_names_menu_asks_before_its_delete_too() {
        let d = j(r#"{"thread":{"id":"http://h:1|t7","menu":[{"label":"Diff","action":"diff","value":""},{"label":"Delete","action":"row-delete","value":"t7","danger":true}]},"projects":[]}"#);
        let it = title_items(&d); assert!(it.iter().find(|i| i.label == "Delete").unwrap().confirm && !it.iter().find(|i| i.label == "Diff").unwrap().confirm);
    }
    #[test] fn move_under_offers_every_row_but_itself_its_subtree_and_its_parent() {
        let d = j(r#"{"projects":[{"id":"h|p1","threads":[{"id":"h|a","title":"A","depth":0},{"id":"h|b","title":"B","depth":1},{"id":"h|c","title":"C","depth":2},{"id":"h|d","title":"D","depth":0}],"settled":[{"id":"h|e","title":"E","depth":0}]},{"id":"h|p2","threads":[{"id":"h|x","title":"X","depth":0}]}]}"#);
        let vals = |tid: &str| parent_choices(&d, "p1", tid).into_iter().map(|i| i.value).collect::<Vec<_>>();
        assert_eq!(vals("b"), ["b|d", "b|e"], "not itself, not its child C, not its parent A, never another project's X");
        assert_eq!(vals("a"), ["a|d", "a|e"]); assert_eq!(vals("d"), ["d|a", "d|b", "d|c", "d|e"]);
        assert!(parent_choices(&d, "p1", "zz").is_empty() && parent_choices(&d, "p9", "a").is_empty());
        let it = thread_items(&j(r#"{"id":"h|b","depth":1}"#), "p1"); let m = it.iter().find(|i| i.action == LOCAL_MOVE).unwrap(); assert_eq!(m.value, "b|p1");
    }
}

#[core::prelude::v1::test]
fn r154_double_click() {
    let mut menu = Menu::new(Point::default(), project_items_on("p1", &Value::Null), "ctx");
    let i = menu.items.iter().position(|v| v.action == "proj-remove").unwrap();
    assert!(press(&mut menu, i, &Value::Null).send.is_none());
    assert!(press(&mut menu, i, &Value::Null).send.is_none());
}

#[core::prelude::v1::test] fn r153_move_menu_keeps_its_local_project() {
    for id in ["p7", "peer~p7", "scratch", "chats", ""] {
        let items = project_items_of(id, &Value::Null);
        let moves: Vec<_> = items.iter().filter(|i| i.action == "picker-move").map(|i| i.value.as_str()).collect();
        assert_eq!(moves, if id == "p7" { vec![id] } else { vec![] });
    }
}
