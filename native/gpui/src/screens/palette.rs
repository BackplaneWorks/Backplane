//! "Jump or run a command": one box over the window that finds a thread in any project, or an action, as you type, and does it on Enter
//! or a click. Threads come from the sidebar's rows (`projects`, or `active`), the actions are the window's and the open thread's own (its header tools, the viewer
//! kinds, Settings...). Opened from the bar at the top, the Commands item on the rail or Ctrl+Shift+P; Esc shuts it. The ranking is `rank`: what starts with the text,
//! then a word that does, then the letters in order.
use super::composer::{Composer, ComposerEvent};
use crate::{hub::Command, i18n::{tf, trs}, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Do { AddBeside, /** the viewer's own window (detach.rs): out, back, or to the front */ Viewer(String), Rail(String, String), SolidCraft(String), Export10, Thread(String), /** a message found by what it says: its thread and the message */ Message(String, String), Action(String, String), Settings, Sidebar, Models, Prev, Next, /** back or forward through the places this window showed (navhist.rs) */ Back, Forward, Uber, Shortcuts, /** streamer mode on or off (streamer.rs) */ Streamer, Hub(String),
    /** the sidebar's "New project" (the hub's folder picker) */ AddProject, /** Find across threads (Ctrl+Shift+F) */ FindAll, /** the sidebar's filter, focused */ Filter, /** the Improvements panel */ Improvements, /** Plan mode's next setting (Shift+Tab) */ PlanMode,
    /** dev-profile builds only: the profiler HUD up or down (devprof.rs) */ #[cfg(feature = "dev-profile")] DevHud,
    /** a Settings page (the hub's `settingsPages`, or this app's own: `@accounts`, `@hubs`, `@keys`) and the other words it is found by, lowercase */ SettingsPage(String, String) }
#[derive(Clone, Debug, PartialEq)]
pub struct Item { pub label: String, pub place: String, pub kind: &'static str, pub what: Do, /** a thread's row (its status, state and want): its dot and what it wants */ pub row: Value }
/// The key that does what an item does, as the person reads it ("" for none).
pub fn shortcut(it: &Item, current: &str, l: &crate::local::Local) -> String {
    let id = match &it.what {
        Do::Rail(id, key) => return crate::ui::rail_hint(l, id, key),
        Do::Action(a, _) if a=="studio-open" || a=="studio-png" => a.as_str(),
        Do::Action(a, v) => crate::keys::id_for(a, v, current),
        Do::Settings => "settings", Do::AddProject => "new-project", Do::Sidebar => "sidebar", Do::Models => "models", Do::Prev => "prev", Do::Next => "next", Do::Back => "back", Do::Forward => "forward", Do::Uber => "uber", Do::FindAll => "search", Do::Viewer(a) if a == "dock" || a == "popout" => "viewer-window", _ => "",
    };
    if id.is_empty() { String::new() } else { crate::keys::hint(l, id) }
}

#[derive(Default)]
pub struct Palette { can_embed: bool, pub(crate) viewer_out: bool, pub(crate) editors: Vec<(&'static str, bool)>, pub(crate) editor_active: bool, pub(crate) solidcraft_open: bool, pub(crate) solidcraft_popped: bool, pub(crate) solidcraft_full: bool, pub(crate) solidcraft_installed: Option<bool>, pub focus: bool, pub open: bool, pub input: Option<Entity<Composer>>, pub q: String, pub ix: usize,
    /// "Search in thread": the thread (its raw id) the box searches, "" for the whole palette
    pub scope: String,
    /// Find across threads (Ctrl+Shift+F): the box lists only what was said, and the threads named by the words
    pub find_all: bool,
    /// what the hub found said (`thread.search`) for `hits_q`; the ask in flight is `asked` with its tag
    pub hits: Vec<Item>, pub hits_q: String, asked: (u64, String), seq: u64,
    /// the list's scroll: it scrolls when its rows are taller than the box (a large text size), and keeps the chosen row in view
    pub scroll: ScrollHandle,
    /// the threads whose title has every word, from the hub (the sidebar's rows are only its first page), for `hits_q`
    pub titles: Vec<Item> }

/// Ask tags of the palette's searches (above the project page's).
pub const TAG: u64 = 1 << 49;
/// The search a text asks the hub for: two characters or more, or a single CJK/Kana/Hangul character (the hub's own rule), else none.
pub fn search_of(q: &str) -> Option<String> { super::find::query_of(q) }
/// Where the text's first word is in a found line (bytes, case ignored), to mark it; none when lower-casing would move the bytes.
pub fn mark(label: &str, q: &str) -> Option<std::ops::Range<usize>> {
    let w = q.split_whitespace().next()?.to_lowercase(); let low = label.to_lowercase();
    if low.len() != label.len() || w.is_empty() { return None }
    low.find(&w).map(|a| a..a + w.len()).filter(|r| label.is_char_boundary(r.start) && label.is_char_boundary(r.end))
}
/// The hub's answer to `thread.search` as items: each message found, its line as the label, its thread's title and project as the place.
pub fn hit_items(result: &Value, hub_of: &dyn Fn(&str) -> String) -> Vec<Item> {
    result["hits"].as_array().into_iter().flatten().map(|h| {
        let (th, title, project) = (string(h, "thread"), string(h, "title"), crate::streamer::project_shown(&string(h, "project")));
        /* i18n-ok: a title and project, not words */ let place = if project.is_empty() { title } else { format!("{title} · {project}") };
        /* i18n-ok: kinds, compared; drawn through trs */ Item { label: string(h, "text"), place, kind: if h["role"] == "user" { "you said" } else { "agent said" }, what: Do::Message(hub_of(&th), string(h, "msg")), row: Value::Null }
    }).collect()
}
/// The hub's title hits (`thread.search`'s `titles`) as thread items, with their project as the place.
pub fn title_items(result: &Value, hub_of: &dyn Fn(&str) -> String) -> Vec<Item> {
    result["titles"].as_array().into_iter().flatten().map(|t| Item { label: string(t, "title"), place: crate::streamer::project_shown(&string(t, "project")), kind: "thread", what: Do::Thread(hub_of(&string(t, "thread"))), row: Value::Null }).collect()
}
/// The palette's answer (false: not the palette's tag).
pub fn answered(this: &mut Backplane, tag: u64, reply: &Value, cx: &mut Context<Backplane>) -> bool {
    if tag >= super::find::TAG { return super::find::answered(this, tag, reply, cx) } // the find bar's
    if tag < TAG { return false }
    let p = &mut this.screens.palette;
    if tag != p.asked.0 || reply["ok"] != true { return true }
    let data = this.data.clone();
    let hub_of = move |raw: &str| super::tools::qualify(&data, raw);
    p.hits = hit_items(&reply["result"], &hub_of); p.titles = title_items(&reply["result"], &hub_of); p.hits_q = p.asked.1.clone();
    cx.notify(); true
}

/// 0: no match; a prefix 3, a word that starts with it 2, the letters in order in a stretch of at most 4 characters a letter typed 1 (an empty text matches everything a little).
pub fn rank(label: &str, q: &str) -> u8 {
    let (l, q) = (label.to_lowercase(), q.trim().to_lowercase());
    if q.is_empty() { return 1 }
    if l.starts_with(&q) { return 3 }
    if l.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(&q)) { return 2 }
    // the shortest stretch holding the letters in order (each start, matched greedily): a long one is junk ("search" in "Streamer mode: hide emails...")
    let (l, q): (Vec<char>, Vec<char>) = (l.chars().collect(), q.chars().collect());
    let end = |s: usize| { let (mut k, mut j) = (1, s); while k < q.len() { j += 1; if j >= l.len() { return None } if l[j] == q[k] { k += 1 } } Some(j) };
    let span = (0..l.len()).filter(|&s| l[s] == q[0]).filter_map(|s| end(s).map(|e| e - s + 1)).min();
    if span.is_some_and(|n| n <= 4 * q.len()) { 1 } else { 0 }
}
/// Words an item is also found by though its label does not hold them (lowercase, space separated).
fn also(what: &Do) -> &'static str {
    match what {
        Do::Shortcuts => "keys help hotkeys", Do::Settings => "preferences options", Do::Streamer => "privacy", Do::FindAll | Do::Filter => "search", // i18n-ok: search words the box matches, never drawn
        Do::AddProject => "add project clone git open folder new", Do::Improvements => "feedback bug report idea", // i18n-ok: search words the box matches, never drawn
        Do::Action(a, _) if a == "bot-new" || a == "room-new" => "create add", Do::Action(a, _) if a == "swarm-new" => "agents group team", // i18n-ok: search words the box matches, never drawn
        Do::Export10 => "kicad 10 export open downgrade stock copy", // i18n-ok: search words the box matches, never drawn
        Do::PlanMode => "plan first", _ => "", // i18n-ok: search words the box matches, never drawn
    }
}

/// The Settings pages the box offers: (id, title, other words lowercase). The hub's list (`settingsPages`: none from an older hub), then this app's
/// own pages, which no hub serves.
fn settings_pages(data: &Value) -> Vec<(String, String, String)> {
    let mut v: Vec<(String, String, String)> = data["settingsPages"].as_array().into_iter().flatten()
        .map(|p| (string(p, "id"), string(p, "title"), p["aka"].as_array().into_iter().flatten().filter_map(|w| w.as_str()).map(|w| crate::i18n::trs(w).to_lowercase()).collect::<Vec<_>>().join(" ")))
        .filter(|(id, t, _)| !id.is_empty() && !t.is_empty()).collect();
    /* i18n-ok: page titles drawn through trs; the words are only matched */ for (id, title, words) in [("@accounts", "Accounts", "login sign in account usage limits"), ("@hubs", "Hubs", "hub machine connect"), ("@keys", "Keyboard", "keys shortcuts")] {
        v.push((id.into(), title.into(), words.into()));
    }
    v
}
/// Every thing the box can offer now (before the text filters it).
/// The lifecycle commands of a project from its row's menu (the hub's: present/sections.rs `project_menu`): "Waiting on: Fab" for each kind,
/// "Resume", "Check back in: 3 days", "Make quiet" or "Back to Active". Pure; none when the hub sent no such row or items.
pub fn life_items(data: &Value, pid: &str, ptitle: &str) -> Vec<Item> {
    let Some(p) = super::sections::find(data, pid) else { return vec![] };
    let place = crate::streamer::project_shown(ptitle);
    let item = |label: String, i: &Value| Item { label, place: place.clone(), kind: "action", what: Do::Action(string(i, "action"), string(i, "value")), row: Value::Null };
    let mut v = vec![];
    for i in p["menu"].as_array().into_iter().flatten() {
        match i["id"].as_str().unwrap_or("") {
            "wait" | "wait-more" => for x in i["sub"].as_array().into_iter().flatten() { v.push(item(format!("{}: {}", trs(&string(i, "label")), trs(&string(x, "label"))) /* i18n-ok: two translated phrases */, x)); },
            "resume" => v.push(item(format!("{}: {}", trs("Resume"), trs("project")) /* i18n-ok: two translated words */, i)),
            "quiet" => v.push(item(trs(&string(i, "label")), i)),
            _ => {}
        }
    }
    v
}
/// The sections' one-press head actions as commands ("Settle 5" of All projects, "Undo 5" of Quiet), each named with its section.
pub fn head_items(data: &Value) -> Vec<Item> {
    data["sections"].as_array().into_iter().flatten().filter_map(|s| { let a = &s["headAction"]; if !a.is_object() { return None }
        Some(Item { label: format!("{}: {}", trs(&string(s, "title")), trs(&string(a, "label"))) /* i18n-ok: two translated phrases */, place: trs(&string(a, "hint")), kind: "action", what: Do::Action(string(a, "action"), string(a, "value")), row: Value::Null }) }).collect()
}
fn items(data: &Value, can_embed: bool) -> Vec<Item> {
    let mut v: Vec<Item> = vec![];
    let thread = &data["thread"];
    if thread.is_object() {
        for t in thread["tools"].as_array().into_iter().flatten().chain(thread["menu"].as_array().into_iter().flatten()) {
            let (label, action, value) = (string(t, "label"), string(t, "action"), string(t, "value"));
            if matches!(action.as_str(), "view-kind" | "diff") { continue }
            if label.is_empty() || action.is_empty() || action == "delete" || action == "row-delete" /* the thread menu's Delete: it asks first, in the menu; from here it did nothing */ || t["options"].as_array().map_or(false, |o| !o.is_empty()) { continue }
            v.push(Item { label: trs(&label), place: String::new(), kind: "action", what: Do::Action(action, value), row: Value::Null });
        }
    }
    let viewer = &thread["viewer"];
    if super::tile_menu::picker_target(thread).is_some() {
        v.push(Item { label: crate::i18n::t("viewer.tile.add.tip"), place: trs("viewer"), kind: "action", what: Do::AddBeside, row: Value::Null });
    }
    let simulation = crate::viewers::kicad_pane::rail_simulation(viewer, can_embed).is_some();
    let rows = crate::ui::rail_rows(viewer, simulation);
    for row in if crate::ui::rail_off_page(data) { crate::ui::rail_rows_off(rows) } else { rows } {
        if row.state == "disabled" || row.id == "commands" || (!thread.is_object() && row.id != "terminal") { continue }
        v.push(Item { label: trs(row.label), place: if row.id == "terminal" { String::new() } else { trs("viewer") }, kind: "action", what: Do::Rail(row.id.into(), row.key.into()), row: Value::Null });
    }
    if thread.is_object() {
        if super::viewer::can_export10(thread, thread["diff"].is_object()) {
            v.push(Item { label: crate::i18n::t("palette.kicad10"), place: trs("viewer"), kind: "action", what: Do::Export10, row: Value::Null });
        }
        if can_embed {
            v.push(Item { label: trs("Open in SolidCraft"), place: trs("viewer"), kind: "action", what: Do::SolidCraft("open".into()), row: Value::Null });
            v.push(Item { label: trs("New 3D part in SolidCraft"), place: trs("viewer"), kind: "action", what: Do::SolidCraft("new".into()), row: Value::Null });
        }
        v.push(Item { label: trs("Agent, model and effort"), place: String::new(), kind: "action", what: Do::Models, row: Value::Null });
        if super::planmode::parse(&thread["planMode"]).is_some() { v.push(Item { label: crate::i18n::t("gpui.keys.planmode"), place: String::new(), kind: "action", what: Do::PlanMode, row: Value::Null }); }
        // a project's thread: a swarm on its project (else only its row's right-click menu has it)
        let (pid, ptitle) = (string(&thread["project"], "id"), string(&thread["project"], "title"));
        // its project's lifecycle by keys (else only the row's right-click menu has it): Waiting on: Fab…, Resume, Check back in…, Make quiet
        v.extend(life_items(data, pid.rsplit('|').next().unwrap_or(""), &ptitle));
        if !pid.is_empty() && pid != "chats" { v.push(Item { label: crate::i18n::t("gpui.swarm.new"), place: ptitle, kind: "action", what: Do::Action("swarm-new".into(), pid), row: Value::Null }); }
        v.push(Item { label: trs("Previous thread"), place: String::new(), kind: "action", what: Do::Prev, row: Value::Null });
        v.push(Item { label: trs("Next thread"), place: String::new(), kind: "action", what: Do::Next, row: Value::Null });
        v.push(Item { label: trs("Go back"), place: String::new(), kind: "action", what: Do::Back, row: Value::Null });
        v.push(Item { label: trs("Go forward"), place: String::new(), kind: "action", what: Do::Forward, row: Value::Null });
    }
    if data["bots"].as_array().map_or(false, |b| b.iter().any(|b| b["uber"] == true)) { v.push(Item { label: trs("Uberbot chat"), place: String::new(), kind: "action", what: Do::Uber, row: Value::Null }); }
    else if data["bots"].is_array() { v.push(Item { label: trs("Create Uberbot"), place: String::new(), kind: "action", what: Do::Action("bot-new".into(), "uber".into()), row: Value::Null }); }
    v.extend(head_items(data));
    v.push(Item { label: trs("Keyboard shortcuts"), place: String::new(), kind: "action", what: Do::Shortcuts, row: Value::Null });
    v.push(Item { label: trs("Settings"), place: String::new(), kind: "action", what: Do::Settings, row: Value::Null });
    v.push(Item { label: if crate::streamer::is_on() { trs("Streamer mode: turn off") } else { trs("Streamer mode: hide emails, paths and machine names") }, place: String::new(), kind: "action", what: Do::Streamer, row: Value::Null });
    v.push(Item { label: trs("Fold or unfold the sidebar"), place: String::new(), kind: "action", what: Do::Sidebar, row: Value::Null });
    /* i18n-ok: a developer-only command, never in a nightly or release */ #[cfg(feature = "dev-profile")] v.push(Item { label: "Dev profiler HUD (dev-profile)".into(), place: crate::keys::show(crate::devprof::HUD_KEY, cfg!(target_os = "macos")), kind: "action", what: Do::DevHud, row: Value::Null });
    // the window's own buttons (the sidebar's +, the top bar's), so the box can do what they do
    for (label, what) in [(trs("New bot"), Do::Action("bot-new".into(), String::new())), (trs("New room"), Do::Action("room-new".into(), String::new())), (trs("New project"), Do::AddProject),
        (trs("Find in all threads"), Do::FindAll), (trs("Filter projects and threads"), Do::Filter), (trs("Improvements"), Do::Improvements)] { v.push(Item { label, place: String::new(), kind: "action", what, row: Value::Null }); }
    // always here, whatever the hub sends or fails to send: these do not go through it (hubbar.rs)
    for a in ["restart", "safe", "rollback"] { v.push(Item { label: trs(super::hubbar::label_of(a)), place: String::new(), kind: "action", what: Do::Hub(a.into()), row: Value::Null }); }
    // a chat in no project: always offered, whatever is open (the hub makes its folder)
    v.push(Item { label: trs("New chat (no project)"), place: String::new(), kind: "action", what: Do::Action("new-thread".into(), crate::keys::CHATS.into()), row: Value::Null });
    for p in data["projects"].as_array().into_iter().flatten() {
        let (pid, ptitle) = (string(p, "id"), crate::streamer::project_shown(&string(p, "title")));
        let raw = pid.rsplit_once('|').map_or(pid.as_str(), |(_, r)| r).to_string();
        v.push(Item { label: tf("gpui.palette.new.thread.in", &[("project", ptitle.as_str().into())]), place: String::new(), kind: "action", what: Do::Action("new-thread".into(), raw), row: Value::Null });
        for t in p["threads"].as_array().into_iter().flatten().chain(p["settled"].as_array().into_iter().flatten()) {
            v.push(Item { label: string(t, "title"), place: on_machine(&ptitle, t), kind: "thread", what: Do::Thread(string(t, "id")), row: row_of(t) });
        }
    }
    // bots and rooms are places to jump to as threads are: the sidebar's own rows, by name. A bot is its chat thread (so the hub's title hit for that thread is the same item).
    for b in data["bots"].as_array().into_iter().flatten() {
        let (name, nav) = (string(b, "name"), string(b, "nav"));
        if name.is_empty() { continue }
        /* i18n-ok: a kind, drawn through trs */ v.push(Item { label: name, place: String::new(), kind: "bot", what: if nav.is_empty() || nav.starts_with('@') { Do::Action("bot".into(), string(b, "id")) } else { Do::Thread(nav) }, row: Value::Null });
    }
    for r in data["rooms"].as_array().into_iter().flatten() {
        let (id, name) = (string(r, "id"), string(r, "name"));
        if id.is_empty() || name.is_empty() { continue }
        /* i18n-ok: a kind, drawn through trs */ v.push(Item { label: name, place: String::new(), kind: "room", what: Do::Action("room".into(), id), row: Value::Null });
    }
    for t in data["conversationHistory"]["jump"].as_array().into_iter().flatten().chain(data["legacy"].as_array().into_iter().flatten()) {
        v.push(Item { label: string(t, "title"), place: trs("Chats with no project"), kind: "thread", what: Do::Thread(string(t, "id")), row: Value::Null });
    }
    // every project and thread on every machine (the hub's `jump`, present/sections.rs): a project opens its page, a thread opens; one on a machine that is off is listed and opens nothing
    for j in data["jump"].as_array().into_iter().flatten() {
        let (action, value) = (string(j, "action"), string(j, "value"));
        if action.is_empty() { continue }
        let what = if action == "select" { Do::Thread(value) } else { Do::Action(action, value) };
        let kind = if j["kind"] == "project" { "project" } else { "thread" };
        let (label, place) = if kind == "project" {
            (crate::streamer::project_shown(&string(j, "label")), string(j, "place"))
        } else {
            let p = string(j, "place");
            (string(j, "label"), if p.is_empty() { p } else { crate::streamer::project_shown(&p) })
        };
        v.push(Item { label, place, kind, what, row: row_of(j) });
    }
    for t in data["active"].as_array().into_iter().flatten().chain(data["activeSettled"]["rows"].as_array().into_iter().flatten()) {
        v.push(Item { label: string(t, "title"), place: on_machine(&crate::streamer::project_shown(&string(t, "project")), t), kind: "thread", what: Do::Thread(string(t, "id")), row: row_of(t) });
    }
    // Settings' pages by name and by their other names ("phone" finds Devices), after the commands: the hub's, then this app's own three
    for (id, title, words) in settings_pages(data) { v.push(Item { label: format!("{}: {}", trs("Settings"), trs(&title)) /* i18n-ok: two translated words */, place: String::new(), kind: "action", what: Do::SettingsPage(id, words), row: Value::Null }); }
    v
}

/// A thread row's dot and want, as the palette keeps it.
fn row_of(t: &Value) -> Value { serde_json::json!({"status": t["status"], "state": t["state"], "want": t["want"]}) }
/// How much a thread waits on the person (0.14's Urg.rank, its top: an approval, then a question, then a failed turn); 0 for anything else.
pub fn urgency(it: &Item) -> u8 { match it.row["want"].as_str().unwrap_or("") { "approval" => 3, "question" => 2, "failed" => 1, _ => 0 } }

/// The items the text keeps, best first (threads before actions among equals), at most `n`. Opened with nothing typed, the threads that
/// wait on the person come first (r04: Ctrl+K, Enter goes to the one waiting).
pub fn found(all: Vec<Item>, q: &str, n: usize) -> Vec<Item> {
    let empty = q.trim().is_empty(); let ql = q.trim().to_lowercase();
    let mut r: Vec<(u8, usize, Item)> = all.into_iter().enumerate().filter_map(|(i, it)| {
        let s = rank(&it.label, q).max(if it.place.is_empty() { 0 } else { rank(&it.place, q).min(1) }).max(if !empty && match &it.what { Do::SettingsPage(_, w) => w.as_str(), w => also(w) }.split_whitespace().any(|w| w.starts_with(&ql)) { 2 } else { 0 });
        (s > 0).then_some((s, i, it)) }).collect();
    r.sort_by(|a, b| (if empty { urgency(&b.2).cmp(&urgency(&a.2)) } else { std::cmp::Ordering::Equal }).then(b.0.cmp(&a.0)).then((a.2.kind != "thread").cmp(&(b.2.kind != "thread"))).then(a.1.cmp(&b.1)));
    let mut seen = std::collections::HashSet::new();
    r.into_iter().map(|x| x.2).filter(|it| seen.insert((it.label.clone(), it.place.clone(), it.kind))).take(n).collect()
}

/// What the box lists for this text: in a thread's search only what was said there; else the jumps and commands, then what was said.
/// Opened empty it lists the first ten as before, then every command, so the box can be browsed.
pub fn listed(data: &Value, p: &Palette) -> Vec<Item> {
    let answered = search_of(&p.q).as_deref() == Some(p.hits_q.as_str());
    let hits: Vec<Item> = if answered { p.hits.clone() } else { vec![] };
    if !p.scope.is_empty() { return hits }
    // Find across threads: what was said, then the threads whose title has the words
    if p.find_all { let mut v = hits; if answered { v.extend(p.titles.iter().take(6).cloned()); } return v }
    // the sidebar's rows, then the hub's title hits for threads it does not hold (settled, older pages)
    let mut all = items(data, p.can_embed);
    if data["thread"].is_object() {
        let title = crate::viewers::studio::BRAND;
        let render = format!("{title} · {} PNG", crate::i18n::t("native.image.render")); // i18n-ok: file format
        for (label,id) in [(crate::i18n::t("sexcrandr.open"),"studio-open"), (render,"studio-png")] {
            all.push(Item {label,place:trs("viewer"),kind:"action",what:Do::Action(id.into(),String::new()),row:Value::Null});
        }
        if matches!(data["thread"]["viewer"]["open"].as_str(),Some("3d"|"split")) {
            let (act,label)=if p.viewer_out {("dock",trs("Dock back"))} else {("popout",trs("Pop out"))};
            all.push(Item {label:format!("{} · {}", title, label),place:trs("viewer"),kind:"action",what:Do::Viewer(act.into()),row:Value::Null});
        }
    }
    if p.solidcraft_open {
        if !p.solidcraft_popped {
            let label = if p.solidcraft_full { trs("SolidCraft: Exit full screen") } else { trs("SolidCraft: Full screen") };
            all.push(Item { label, place: trs("viewer"), kind: "action", what: Do::SolidCraft("full".into()), row: Value::Null });
        }
        let (act, label) = if p.solidcraft_popped { ("bring_back", trs("SolidCraft: Bring back")) } else { ("detach", trs("SolidCraft: Pop out")) };
        all.push(Item { label, place: trs("viewer"), kind: "action", what: Do::SolidCraft(act.into()), row: Value::Null });
    }
    // the viewer in a window of its own (detach.rs): Pop out, or while it is out, Show it and Dock it back
    if p.viewer_out {
        all.push(Item { label: trs("Viewer: Dock back into the main window"), place: trs("viewer"), kind: "action", what: Do::Viewer("dock".into()), row: Value::Null });
        all.push(Item { label: trs("Viewer: Show its window"), place: trs("viewer"), kind: "action", what: Do::Viewer("show".into()), row: Value::Null });
    } else {
        all.push(Item { label: trs("Viewer: Pop out into its own window"), place: trs("viewer"), kind: "action", what: Do::Viewer("popout".into()), row: Value::Null });
    }
    for (label, act) in crate::viewers::kicad_parts::palette_rows(&p.editors) {
        all.push(Item { label, place: trs("viewer"), kind: "action", what: Do::Viewer(act), row: Value::Null });
    }
    if p.solidcraft_installed == Some(false) {
        all.push(Item { label: trs("Install SolidCraft"), place: trs("Settings"), kind: "action", what: Do::SolidCraft("settings".into()), row: Value::Null });
    }
    if p.editor_active { all.retain(|item| item.what != Do::AddBeside); }
    if answered { let held: std::collections::HashSet<Do> = all.iter().map(|it| it.what.clone()).collect(); all.extend(p.titles.iter().filter(|t| !held.contains(&t.what)).cloned()); }
    let empty = p.q.trim().is_empty();
    let rest: Vec<Item> = if empty { all.iter().filter(|it| it.kind == "action").cloned().collect() } else { vec![] };
    let mut v = found(all, &p.q, 10);
    if empty {
        let held: std::collections::HashSet<Do> = v.iter().map(|it| it.what.clone()).collect();
        let mut seen: std::collections::HashSet<(String, String, &str)> = v.iter().map(|it| (it.label.clone(), it.place.clone(), it.kind)).collect();
        v.extend(rest.into_iter().filter(|it| !held.contains(&it.what) && seen.insert((it.label.clone(), it.place.clone(), it.kind))));
    }
    let room = 14usize.saturating_sub(v.len());
    v.extend(hits.into_iter().take(room)); v
}

impl Backplane {
    /// The text changed: after a pause, the hub is asked what was said with it (the last answer that matches the text is shown).
    fn palette_search(&mut self, cx: &mut Context<Self>) {
        let Some(q) = search_of(&self.screens.palette.q) else { return };
        if q == self.screens.palette.hits_q || q == self.screens.palette.asked.1 { return }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(220)).await;
            let _ = this.update(cx, |this, _| {
                let p = &mut this.screens.palette;
                if search_of(&p.q).as_deref() != Some(q.as_str()) || !p.open { return }
                p.seq += 1; let tag = TAG + p.seq; p.asked = (tag, q.clone());
                let mut params = serde_json::json!({"q": q, "limit": if p.find_all { 40 } else if p.scope.is_empty() { 20 } else { 60 }});
                if !p.scope.is_empty() { params["thread"] = serde_json::json!(p.scope); }
                let _ = this.tx.try_send(Command::Ask("thread.search".into(), params, tag));
            });
        }).detach();
    }
    /// Find across threads (Ctrl+Shift+F, 0.14's Find): the box finds what was said in any thread; a pick opens its thread at the message.
    pub(crate) fn palette_open_find(&mut self, cx: &mut Context<Self>) {
        self.palette_open(cx);
        self.screens.palette.find_all = true;
        /* i18n-ok: placeholders drawn through trs by the input, and the text through trs */ if let Some(i) = self.screens.palette.input.clone() { i.update(cx, |i, _| i.set_placeholder("Type a word said in any thread")); }
    }
    pub(crate) fn dock_editor_active(&self, thread: &Value, can_embed: bool, cx: &App) -> bool {
        can_embed && super::viewer::holds_editor(thread) && !super::viewer::is_tiled(&thread["viewer"])
            && self.kicad_for(thread, cx).is_some()
    }
    pub(crate) fn palette_open(&mut self, cx: &mut Context<Self>) {
        self.screens.palette.can_embed = crate::viewers::kicad_pane::can_embed(self.screens.attacher.target.as_ref().map(|t| t.addr.as_str()), &self.data["thread"]);
        self.screens.palette.editor_active = self.dock_editor_active(&self.data["thread"], self.screens.palette.can_embed, cx);
        self.screens.palette.solidcraft_open = self.screens.solidcraft.is_some();
        self.screens.palette.viewer_out = self.screens.detach.window.is_some();
        self.screens.palette.editors = self.screens.kicad.as_ref().map_or_else(Vec::new, |p| {
            let p = p.read(cx);
            crate::viewers::kicad_parts::PARTS.into_iter().filter(|k| p.is_apart(k) || p.can_part(k)).map(|k| (k, p.is_apart(k))).collect()
        });
        self.screens.palette.solidcraft_popped = self.screens.solidcraft.as_ref().is_some_and(|p| p.read(cx).popped);
        self.screens.palette.solidcraft_full = self.screens.solidcraft_full;
        self.screens.palette.solidcraft_installed = self.screens.solidcraft_infos.get("solidcraft.runtime").and_then(|v| v["installed"].as_bool());
        self.kicad_lend(cx);
        self.solidcraft_lend(cx);
        if self.screens.palette.input.is_none() {
            let input = cx.new(|cx| Composer::one_row(cx, "PickInput"));
            /* i18n-ok: hints, drawn through trs by the composer */ input.update(cx, |i, _| { i.set_placeholder("Jump to a thread or run a command"); });
            cx.observe(&input, |this, input, cx| { let q = input.read(cx).content.to_string(); if q != this.screens.palette.q { this.screens.palette.q = q; this.screens.palette.ix = 0; this.palette_search(cx); } cx.notify(); }).detach();
            cx.subscribe(&input, |this, _, ev: &ComposerEvent, cx| match ev {
                ComposerEvent::Submit | ComposerEvent::PopupPick => this.palette_run(None, cx),
                ComposerEvent::PopupMove(d) => { let n = listed(&this.data, &this.screens.palette).len().max(1); this.screens.palette.ix = (this.screens.palette.ix as i32 + d).rem_euclid(n as i32) as usize; this.screens.palette.scroll.scroll_to_item(this.screens.palette.ix); cx.notify(); }
                _ => {}
            }).detach();
            self.screens.palette.input = Some(input);
        }
        let input = self.screens.palette.input.clone().unwrap();
        /* i18n-ok: placeholders drawn through trs by the input, and the text through trs */ input.update(cx, |i, cx| { i.set(String::new(), cx); i.popup_open = true; i.set_placeholder("Jump to a thread, run a command or find what was said"); });
        self.screens.palette.q.clear(); self.screens.palette.ix = 0; self.screens.palette.scroll.set_offset(point(px(0.), px(0.))); self.screens.palette.open = true; self.screens.palette.scope.clear(); self.screens.palette.find_all = false;
        // what an earlier opening found is not this one's (a thread's search must never show another thread's hits)
        self.screens.palette.hits.clear(); self.screens.palette.titles.clear(); self.screens.palette.hits_q.clear(); self.screens.palette.asked = (0, String::new());
        self.screens.palette.focus = true; self.screens.detach.palette_here = false; cx.notify();
    }
    pub(crate) fn palette_close(&mut self, cx: &mut Context<Self>) -> bool {
        let was = self.screens.palette.open; self.screens.palette.open = false;
        if was { self.want_focus = true; self.kicad_return(cx); cx.notify(); } was
    }
    /// Do the highlighted item (or the one at `i`) and shut the box.
    fn palette_run(&mut self, i: Option<usize>, cx: &mut Context<Self>) {
        let list = listed(&self.data, &self.screens.palette);
        let Some(it) = list.get(i.unwrap_or(self.screens.palette.ix)).cloned() else { return };
        self.screens.palette.open = false; self.want_focus = true;
        // the keyboard goes back to KiCad after a choice that leaves the editor on show and wants none itself (a thread: only when it is
        // the one on show; the sidebar, streamer mode); one that opens something to type in (settings, the model picker, a find, the hub's
        // actions) keeps it
        let gives_back = matches!(it.what, Do::Thread(_) | Do::Prev | Do::Next | Do::Back | Do::Forward | Do::Sidebar | Do::Streamer);
        match it.what {
            // a thread of this hub: as its sidebar row does (the thread drawn at once from the cache, its viewer and editor as they were left);
            // the hub's `select` action left a thread with its viewer open closed (the embedded KiCad gone with it)
            Do::Thread(id) if it.kind == "thread" && !id.contains('~') => self.select_id(id, cx),
            Do::Thread(id) => self.go("select", id, cx),
            // a message found: its thread at the message, marked, with the find bar holding the words for the next and previous ones there
            Do::Message(id, msg) => { let q = self.screens.palette.q.trim().to_string(); self.find_open_at(&id, &msg, &q, cx); }
            Do::AddBeside => {
                if self.dock_editor_active(&self.data["thread"], self.screens.palette.can_embed, cx) { return; }
                if let Some(target) = super::tile_menu::picker_target(&self.data["thread"]) {
                    super::tile_menu::Action::Open(Some(target)).run(self, cx);
                }
            }
            Do::Rail(id, _) => match id.as_str() {
                "terminal" => cx.defer(|cx| cx.dispatch_action(&crate::keys::ToggleTerminal)),
                "simulation" => self.open_simulation(cx),
                "diff" => self.rail_press("diff", "", cx),
                kind => self.rail_press("view-kind", kind, cx),
            },
            Do::Viewer(act) => match act.as_str() {
                "dock" => self.viewer_dock(cx),
                "show" => self.viewer_show_window(cx),
                a if a.starts_with("in:") || a.starts_with("out:") => {
                    let (to, kind) = a.split_once(':').unwrap_or_default();
                    if let Some(kind) = crate::viewers::kicad_parts::part_kind(kind) { if to == "in" { self.kicad_part_in(kind, cx) } else { self.kicad_part_out(kind, cx) } }
                }
                _ => self.viewer_popout(None, cx),
            },
            Do::SolidCraft(act) => match act.as_str() {
                "open" => self.rail_press("view-kind", "mech", cx),
                "new" => self.solidcraft_new_part(cx),
                "full" => {
                    let on_mech = self.data["thread"]["viewer"]["open"] == "mech"
                        || (super::viewer::is_tiled(&self.data["thread"]["viewer"])
                            && crate::viewers::solidcraft_pane::mech_tile(&self.data["thread"]["viewer"]).is_some());
                    if !on_mech {
                        self.rail_press("view-kind", "mech", cx);
                        self.solidcraft_set_full(true, cx);
                    } else {
                        self.solidcraft_toggle_full(cx);
                    }
                }
                "detach" => self.solidcraft_popout(cx),
                "bring_back" => {
                    let h = self.screens.solidcraft_window;
                    self.solidcraft_bring_back(cx);
                    if let Some(h) = h { let _ = h.update(cx, |_, w, _| w.remove_window()); }
                }
                "settings" => self.go("link-open", "backplane://settings/cad".into(), cx),
                _ => {}
            },
            Do::Export10 => super::export10::open(self, cx),
            Do::Action(a, _) if a=="studio-open" || a=="studio-png" => self.studio_action(if a=="studio-open" {"open"} else {"png"},cx),
            // the hub answers this one for the phones' own file picker, which this window does not have
            Do::Action(a, _) if a == "find-open" => super::filesui::find_file(self, cx),
            Do::Action(a, v) => {
                if super::tools::makes_thread(&a) { self.arm_new(cx); }
                // a project from the jump list: its page opens here too (the hub fills its lists)
                let page = (a == "project-page").then(|| self.data["jump"].as_array().into_iter().flatten().find(|j| j["kind"] == "project" && j["value"] == v.as_str()).map(|j| string(j, "pid"))).flatten().filter(|p| !p.is_empty());
                self.go(&a, v, cx);
                if let Some(pid) = page { self.open_project(pid, cx); }
            }
            Do::Settings => self.open_settings(cx),
            Do::Sidebar => self.sidebar_toggle(cx),
            #[cfg(feature = "dev-profile")] Do::DevHud => crate::devprof::toggle(cx),
            Do::Models => self.models_pending = true,
            Do::Back | Do::Forward => self.nav_step(it.what == Do::Forward, cx),
            Do::Prev | Do::Next => { let n = crate::keys::neighbour(&self.data, &self.selected, it.what == Do::Next); if let Some(id) = n { self.select_id(id, cx); } }
            Do::Uber => { let id = self.data["bots"].as_array().into_iter().flatten().find(|b| b["uber"] == true).map(|b| crate::string(b, "id")); if let Some(id) = id { self.go("bot", id, cx); } }
            Do::Shortcuts => self.keysheet_toggle(cx),
            Do::Streamer => self.streamer_toggle(cx),
            Do::Hub(a) => self.hub_click(&a, cx),
            Do::AddProject => self.new_project(cx),
            // the box again, finding what was said: the first opening's loan ends first (the new one lends again when KiCad just had the keys)
            Do::FindAll => { self.kicad_release(cx); self.want_focus = false; self.palette_open_find(cx); return }
            Do::Filter => self.focus_search(cx),
            Do::Improvements => super::improvements::toggle(self, cx),
            Do::PlanMode => super::planmode::cycle(self, cx),
            // a hub page: its settings-page action opens Settings on it (the hub opens a shut Settings in the same action); this app's own pages open here
            Do::SettingsPage(id, _) => if id.starts_with('@') { if !(self.screens.settings_ui.open_local || self.data["settings"].is_object()) { self.open_settings(cx); } super::settings::open_nav(self, &id, cx) } else { super::settings::go_page(self, &id) },
        }
        if gives_back { self.kicad_return(cx) } else { self.kicad_release(cx) }
        cx.notify();
    }
}

pub fn view(cx: &mut Context<Backplane>, light: bool, data: &Value, p: &Palette, l: &crate::local::Local, sel: &str) -> Option<AnyElement> {
    prof!("ui.palette");
    if !p.open { return None }
    let c = |n: &str| theme::color(light, n);
    let list = listed(data, p);
    let ix = p.ix.min(list.len().saturating_sub(1));
    let current = crate::keys::project_of(data, sel);
    // (its rows are its children in order, so the scroll handle's item n is row n)
    let mut col = div().id("palette-list").flex().flex_col().py_1().flex_1().min_h_0().overflow_y_scroll().track_scroll(&p.scroll);
    /* i18n-ok: placeholders drawn through trs by the input, and the text through trs */ if list.is_empty() { col = col.child(div().px_3().py_1().text_color(c("faint")).child(crate::i18n::trs(if (!p.scope.is_empty() || p.find_all) && search_of(&p.q).is_none() { if p.find_all { "Type a word said in any thread" } else { "Type a word said in this thread" } } else { "Nothing matches" }))); }
    for (i, it) in list.iter().enumerate() {
        let want = it.row["want"].as_str().unwrap_or("").to_string();
        col = col.child(div().id(SharedString::from(format!("pal-{i}"))).flex().items_center().gap_3().px_3().py_1().cursor_pointer().when(i == ix, |d| d.bg(c("raise")))
            // one highlight: the pointer moves the keyboard's row (a resting pointer does nothing), so Enter runs the row that is lit
            .on_mouse_move(cx.listener(move |this, _, _, cx| if this.screens.palette.ix != i { this.screens.palette.ix = i; cx.notify(); }))
            .children(it.row.is_object().then(|| super::siderow::dot(light, &it.row)))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().when(matches!(it.what, Do::Message(..)), |d| d.text_color(c("dim")))
                .child(match (&it.what, mark(&it.label, &p.q)) { // a message found: the word it was found by stands out (0.14 marked it)
                    (Do::Message(..), Some(r)) => StyledText::new(it.label.clone()).with_highlights([(r, HighlightStyle { color: Some(c("text").into()), font_weight: Some(FontWeight::BOLD), ..Default::default() })]).into_any_element(),
                    _ => it.label.clone().into_any_element(),
                }))
            .when(!want.is_empty(), |d| d.child(div().text_size(crate::scale::tpx(11.)).text_color(c(if want == "failed" { "dim" } else { "bad" })).child(trs(&want))))
            .child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(shortcut(it, &current, l)))
            .child(div().flex_shrink_0().max_w(px(220.)).overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(if it.place.is_empty() { trs(it.kind) } else { it.place.clone() }))
            .on_click(cx.listener(move |this, _, _, cx| this.palette_run(Some(i), cx))));
    }
    let input = p.input.clone().map(|s| div().px_3().py_2().border_b_1().border_color(c("line")).child(s));
    Some(div().id("palette").absolute().inset_0().occlude().flex().justify_center().pt(px(90.)).pb(px(24.)).bg(gpui::hsla(0., 0., 0., 0.4))
        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| { this.palette_close(cx); }))
        .child(div().id("palette-box").w(crate::scale::tpx(560.)).max_w_full().h_auto().max_h(crate::scale::tpx(420.)).overflow_hidden().flex().flex_col().border_1().border_color(c("line")).bg(c("panel")).text_size(crate::scale::tpx(13.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).children(input).child(col)).into_any_element())
}

/// Test-mode helper for `ui.rs` rail inventory: builds the palette's rail-command lookup once per snapshot
/// (`rail id -> (drawn label, drawn shortcut)`).
pub(crate) fn rail_commands_map(data: &Value, can_embed: bool, local: &crate::local::Local) -> std::collections::HashMap<String, (String, String)> {
    let mut map = std::collections::HashMap::new();
    for it in items(data, can_embed) {
        if let Do::Rail(rid, _) = &it.what {
            map.insert(rid.clone(), (it.label.clone(), shortcut(&it, "", local)));
        }
    }
    map
}

/// Test-mode helper for `script::Step::Read("palette")`: reports whether the palette is open and
/// the currently highlighted item's label and canonical id (`"rail:<id>"`, `"thread:<id>"`, etc.).
pub(crate) fn selected_snapshot(data: &Value, p: &Palette) -> Value {
    let list = if p.open { listed(data, p) } else { Vec::new() };
    let sel = list.get(p.ix);
    let sel_id = sel.map(|it| match &it.what {
        Do::AddBeside => "add-beside".into(),
        Do::Rail(id, _) => format!("rail:{id}"),
        Do::SolidCraft(a) => format!("solidcraft:{a}"),
        Do::Export10 => "export10".into(),
        Do::Thread(id) => format!("thread:{id}"),
        Do::Action(a, v) => if v.is_empty() { format!("action:{a}") } else { format!("action:{a}:{v}") },
        Do::Settings => "settings".into(),
        Do::Sidebar => "sidebar".into(),
        #[cfg(feature = "dev-profile")] Do::DevHud => "devprof-hud".into(),
        Do::Models => "models".into(),
        Do::Prev => "prev".into(),
        Do::Next => "next".into(),
        Do::Back => "back".into(),
        Do::Forward => "forward".into(),
        Do::Uber => "uber".into(),
        Do::Shortcuts => "shortcuts".into(),
        Do::Streamer => "streamer".into(),
        Do::Hub(a) => format!("hub:{a}"),
        Do::AddProject => "add-project".into(),
        Do::FindAll => "find-all".into(),
        Do::Filter => "filter".into(),
        Do::Improvements => "improvements".into(),
        Do::PlanMode => "plan-mode".into(),
        Do::SettingsPage(id, _) => format!("settings:{id}"),
        Do::Message(t, m) => format!("message:{t}:{m}"),
        Do::Viewer(a) => format!("viewer:{a}"),
    }).unwrap_or_default();
    serde_json::json!({
        "open": p.open,
        "q": p.q,
        "count": list.len(),
        "selected_label": sel.map(|it| it.label.as_str()).unwrap_or(""),
        "selected_id": sel_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use core::prelude::v1::test;
    fn data() -> Value { json!({"thread": {"tools": [{"label": "Pin", "action": "pin"}, {"label": "Delete", "action": "delete"}], "menu": [{"label": "Delete", "action": "row-delete", "value": "t1"}]},
        "projects": [{"id": "h|p1", "title": "Demo", "threads": [{"id": "h|t1", "title": "Board layout review"}, {"id": "h|t2", "title": "Power budget"}], "settled": [{"id": "h|t3", "title": "Old notes"}]}]}) }
    #[test] fn threads_and_actions_are_found_by_what_is_typed_and_a_delete_is_never_offered() {
        let all = items(&data(), true);
        assert!(all.iter().any(|i| i.what == Do::Thread("h|t3".into())) && all.iter().any(|i| i.what == Do::Action("pin".into(), String::new())) && all.iter().any(|i| i.what == Do::Settings));
        assert!(!all.iter().any(|i| matches!(&i.what, Do::Action(a, _) if a == "delete" || a == "row-delete")), "Delete asks first and is not a palette action (the thread menu's is row-delete)");
        let r = found(all.clone(), "pow", 10); assert_eq!(r[0].label, "Power budget");
        assert!(found(all.clone(), "zzzz", 10).is_empty());
        let r = found(all.clone(), "new chat", 10); assert_eq!(r[0].what, Do::Action("new-thread".into(), "chats".into()), "a chat in no project, from anywhere");
        let r = found(all, "new thr", 10); assert_eq!(r[0].what, Do::Action("new-thread".into(), "p1".into()), "the project's raw id");
    }
    #[test] fn the_list_is_bounded_and_each_thing_is_listed_once() {
        let mut d = data(); d["active"] = json!([{"id": "h|t1", "title": "Board layout review", "project": "Demo"}]);
        let r = found(items(&d, true), "", 100); assert_eq!(r.iter().filter(|i| i.label == "Board layout review").count(), 1, "the same thread from two lists shows once");
        assert!(found(items(&d, true), "", 3).len() == 3);
    }
    #[test] fn export10_is_offered_in_the_palette_for_local_kicad_designs_only() {
        let mut d = json!({"thread": {"id": "h|t1", "viewer": {"open": "board", "has": {"board": true, "schematic": true}, "hasDesign": true}}});
        let all = items(&d, true);
        assert!(all.iter().any(|i| i.what == Do::Export10), "offered on local KiCad board");
        let hits = found(all, "downgrade", 10);
        assert!(hits.iter().any(|i| i.what == Do::Export10), "discoverable via search terms");
        d["thread"]["viewer"]["open"] = json!("schematic");
        assert!(items(&d, true).iter().any(|i| i.what == Do::Export10), "offered on local KiCad schematic");
        d["thread"]["diff"] = json!({"files": []});
        assert!(!items(&d, true).iter().any(|i| i.what == Do::Export10), "hidden while viewing diff");
        d["thread"]["diff"] = Value::Null;
        d["thread"]["viewer"]["open"] = json!("board");
        d["thread"]["viewer"]["gerbers"] = json!(true);
        assert!(!items(&d, true).iter().any(|i| i.what == Do::Export10), "hidden on gerbers");
        d["thread"]["viewer"]["gerbers"] = json!(false);
        d["thread"]["viewer"]["cad"] = json!("altium");
        assert!(!items(&d, true).iter().any(|i| i.what == Do::Export10), "hidden on Altium designs");
    }
}

/// A thread's place in the palette: its project, and the machine it runs on when that is another one (its marker's short name).
fn on_machine(place: &str, t: &serde_json::Value) -> String {
    match super::badge::machine_text(&t["mark"], false) { Some((m, _, _)) => format!("{place} · {m}"), None => place.to_string() }
}
