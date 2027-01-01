//! The sidebar's project search and Add project. Search: a field above the list; every change goes out as the view action `proj-find-q`
//! (the hub filters its rows), Enter is `proj-go` (the first project shown), and the hub's own clear comes back into the field. Add project:
//! the hub's folder picker (`folders`: a path field, an error, rows that each name their action), opened by `picker-open`, typed with
//! `picker-type`, left with `proj-close` (Esc too). The hub decides every row and its action; this only draws and sends.
use super::composer::{Composer, ComposerEvent};
use crate::{hub::Command, script::Ctl, string, theme, Backplane};
use gpui::{prelude::*, *};
use serde_json::Value;

#[derive(Default)]
pub struct Projects {
    pub launching: Option<(String, Option<String>, String)>,
    pub search: Option<Entity<Composer>>, pub folder: Option<Entity<Composer>>,
    sent_q: Vec<String>, sent_f: Vec<String>, echo_q: Option<String>, echo_f: Option<String>,
    search_hint: String, folder_hint: String,
    /// Set when a box wants the keys on the next frame: "search" or "folder".
    pub focus: Option<&'static str>, folder_open: bool, /// What the folder field held before its last change, whoever made it (`back`).
    prev_f: String,
    /// Enter was pressed before the hub's rows for this text came (the text, and which tab): done once when they do (`early`).
    pub early: Option<(String, String)>,
    /// The picker's row under the arrow keys (an index into the hub's rows; none: the field, where Enter is Add or Create), and its list's scroll.
    pub folder_ix: Option<usize>, pub folder_scroll: ScrollHandle,
    /// The project page's own reads: `project.home` (the folder's goal and notes, board and files) and `fab.look {project}` (the parts its fab files name).
    pub home: Home,
    /// The page's Edit: (the thread it opened, the text for its composer, the hub was asked), put there once that thread is on show.
    pub intent_edit: Option<(String, String, bool)>,
    /// A board row of the page: (the thread it opened, the board, when), shown there (`view-board`) once that thread's Board page lists it.
    pub board_edit: Option<(String, String, std::time::Instant)>,
    /// The page's viewer buttons: (the thread it opened, the view kind), sent as `view-kind` once that thread is on show.
    pub view_edit: Option<(String, &'static str)>,
    /// A rail press on the page that adds a pane beside the focused one: (the thread it opened, the kind), added once that thread is on show.
    pub add_edit: Option<(String, String)>,
    /// A rail press on the page of a project with no thread: (the project, what was pressed, when). The project's first thread was asked for
    /// (`new-thread`, once); the press is done on it when the hub names it as the page's host.
    pub host_wait: Option<(String, PageDo, std::time::Instant)>,
    /// The page's Terminal press is waiting for the window (the next frame opens it on the thread just selected under the page).
    pub term_want: bool,
    /// The page's Buy it: the thread it opened (the one the hub's button names), whose own Buy it (`fab-buy`) is pressed once that thread is on show.
    pub buy_edit: Option<String>,
    /// Send on a project's page (0.14's home composer): (the thread on show before, the message, when), sent once the new thread the page
    /// asked for is the one on show; back in the box if none came.
    pub first_send: Option<(String, String, std::time::Instant)>,
    /// Text a page's Send could not deliver, while the box holds something else: shown over the box with Restore (never merged into it)
    pub restore: Option<String>,
    /// The thread a New thread's reply named (raw id, `<link>~<id>` for a linked machine's), opened once the lists hold it
    /// A slash launch also remembers which thread or project page asked.
    pub made: Option<(String, Option<(String, Option<String>)>)>,
    /// First messages on their way, each with the thread made for it and the id it went out with (kept until its answer: a refusal gives it back to
    /// that thread, a cut line hands it to the outbox)
    pub sending: Vec<super::unsent::Item>,
    /// What the hub said when it would not make a page's New thread (its machine away, not linked...): drawn by the box until the next Send
    /// (kept apart from the window's `error`, which a view that says Connected clears)
    pub refused: String,
    /// Pushes on their way: (the request's tag, the project). Not among `Home`'s reads, whose oldest are let go: a push of a drive that does not
    /// answer waits for 15 s while pages open
    pushes: Vec<(u64, String)>,
    moves: Vec<(u64, String, String)>,
    move_error: Option<(String, String)>,
    /// The refused push the window's `error` tells of: (the project, the words). Gone as soon as the line says something else (`Backplane::receive`)
    pub push_refused: Option<(String, String)>,
    /// What the person picked on each project's runs-on line here (`run-on`): project id -> the target project id (`<link>~<id>` for a linked
    /// machine's). A page's Send never goes to another machine than this (`page_send`)
    pub picked: std::collections::HashMap<String, String>,
    /// The clone this window went to by itself already (`auto_open`)
    pub clone_opened: String,
}

/// What Edit puts in the composer: `/intent` and the goal and notes (the hub's `intent_edit`; its Send saves them), the template for none.
/* i18n-ok: the intent file's headings, sent to the hub */ pub fn intent_draft(intent: &str) -> String { format!("/intent\n{}", if intent.trim().is_empty() { "# Goal\n\n# Parts\n\n# Notes\n" } else { intent }) }

/// The longest draft the hub keeps while the goal is edited (its session/actor.rs).
const ASIDE_MAX: usize = 128 << 10;
#[derive(Debug, PartialEq)]
pub enum IntentStep { /** its thread is not here yet, or the hub's answer is not */ Wait, /** the person went elsewhere, or is editing the goal in that box already */ Drop, /** the hub keeps no draft this long, so it stays */ TooLong, Ask }
/// The page's Edit, at each picture: `here`: its thread is the one selected, no page over it; `shown`: the hub's picture of it is there; `held`: what its box holds.
pub fn intent_step(here: bool, shown: bool, asked: bool, held: &str) -> IntentStep {
    if asked { return IntentStep::Wait }
    if !here { return IntentStep::Drop }
    if !shown { return IntentStep::Wait }
    if held.trim_start().starts_with("/intent\n") { return IntentStep::Drop }
    if held.len() > ASIDE_MAX { IntentStep::TooLong } else { IntentStep::Ask }
}
/// What the hub puts in the box of `th` for the page's Edit. It has not always read the goal by then, and its empty template saved would wipe the goal: then
/// the page's own text goes in, and the hub is to be told of it (true).
pub fn intent_text(edit: &mut Option<(String, String, bool)>, th: &str, text: String) -> (String, bool) {
    if !text.starts_with("/intent\n") || !edit.as_ref().is_some_and(|e| e.2 && e.0 == super::attach::raw_id(th)) { return (text, false) }
    let own = edit.take().map(|e| e.1).unwrap_or_default();
    if text == intent_draft("") && own != text { (own, true) } else { (text, false) }
}

/// What the hub said of the project on show (asked when its page opens; an answer for another project is dropped).
#[derive(Default)]
pub struct Home { pub all_models: bool, pub pid: String, pub snap: Value, pub card: Value, /// the README's blocks, parsed once when the answer came
    pub readme: Vec<super::md::Block>, seq: u64, asks: Vec<(u64, &'static str, String)>,
    /// the page's spend chip has its panel open (`usage_chip`)
    pub cost_open: bool }
/// Ask tags of the project page (far above the Improvements page's own).
const TAG: u64 = 1 << 48;
/// The page opened (or opened again): its two reads go out; what the last answers said stays until the new ones come.
pub fn ask_home(this: &mut Backplane, pid: &str) {
    let h = &mut this.screens.projects.home;
    if h.pid != pid { h.all_models = false; h.snap = Value::Null; h.card = Value::Null; h.readme.clear(); h.pid = pid.to_string(); }
    for (m, p) in [("project.home", serde_json::json!({"project": pid})), ("fab.look", serde_json::json!({"project": pid}))] {
        let h = &mut this.screens.projects.home; h.seq += 1; let tag = TAG + h.seq;
        h.asks.push((tag, m, pid.to_string())); if h.asks.len() > 16 { h.asks.remove(0); }
        let _ = this.tx.try_send(Command::Ask(m.to_string(), p, tag));
    }
}
/// A change of the project's Mechanical shelf (the hub keeps it: `mech.tab`); the page is read again once it is made.
fn ask_tab(this: &mut Backplane, pid: &str, mut p: Value) {
    p["project"] = pid.rsplit('|').next().unwrap_or(pid).into();
    let h = &mut this.screens.projects.home; h.seq += 1; let tag = TAG + h.seq;
    h.asks.push((tag, "mech.tab", pid.to_string())); if h.asks.len() > 16 { h.asks.remove(0); }
    let _ = this.tx.try_send(Command::Ask("mech.tab".into(), p, tag));
}
/// The page's Push: asked by a number of its own, as another project's push can be on its way too and answers come in any order.
fn push(this: &mut Backplane, pid: &str) {
    let p = &mut this.screens.projects; p.home.seq += 1; let tag = TAG + p.home.seq;
    p.pushes.push((tag, pid.to_string())); if p.pushes.len() > 64 { p.pushes.remove(0); }
    let _ = this.tx.try_send(Command::Ask("project.push".into(), serde_json::json!({"project": pid}), tag));
}
/// The hub's answer to a push of `pid`: refused, the window says why; through, that project's last refusal is over. Another project's stays, and so
/// does any other error that came since.
fn pushed(this: &mut Backplane, pid: String, reply: &Value) {
    if reply["ok"] != true {
        this.error = super::settings::reply_error(reply);
        this.screens.projects.push_refused = Some((pid, this.error.clone()));
    } else if this.screens.projects.push_refused.as_ref().is_some_and(|(p, why)| *p == pid && *why == this.error) {
        this.error.clear(); this.screens.projects.push_refused = None;
    }
    let shown = this.screens.projects.home.pid.clone(); if !shown.is_empty() { ask_home(this, &shown); }
}
/// The previous connection can no longer answer. Allow an explicit retry, never replay a move.
pub fn reconnected(p: &mut Projects) {
    p.moves.clear();
    p.move_error = None;
}

/// An answer to one of the page's reads, Push or folder move.
pub fn answered(this: &mut Backplane, tag: u64, reply: &Value, cx: &mut Context<Backplane>) -> bool {
    if tag >= super::palette::TAG { return super::palette::answered(this, tag, reply, cx) } // the palette's searches
    if tag < TAG { return false }
    if let Some(i) = this.screens.projects.pushes.iter().position(|p| p.0 == tag) { let (_, pid) = this.screens.projects.pushes.remove(i); pushed(this, pid, reply); cx.notify(); return true }
    // The read queue evicts old pages. Keep moves separately so a slow repair still reports its warning.
    if let Some(i) = this.screens.projects.moves.iter().position(|a| a.0 == tag) {
        let (_, pid, choice) = this.screens.projects.moves.remove(i);
        // A reply must not close another picker or put its warning under a different path.
        let same = folders(&this.data).is_some_and(|f| {
            this.screens.projects.folder.as_ref().is_none_or(|i| i.read(cx).content.as_ref() == f.text)
                && f.items.iter().any(|i| i.action == "proj-relocate" && i.value == choice)
        });
        if reply["ok"] != true {
            let why = super::settings::reply_error(reply);
            if same { this.screens.projects.move_error = Some((choice, why)); }
            else { this.error = why; }
        } else {
            if same { let _ = this.tx.try_send(close_cmd()); }
            this.error = string(&reply["result"], "warning");
            this.screens.projects.home.asks.retain(|(_, _, owner)| owner != &pid);
            if this.project_page.as_deref() == Some(pid.as_str()) { ask_home(this, &pid); }
            let t = &this.data["thread"];
            if t["project"]["id"] == pid && !this.selected.contains('~') {
                if t["diff"].is_object() {
                    let scope = t["diff"]["scope"].as_str().unwrap_or("thread");
                    let _ = this.tx.try_send(Command::Action("diff-scope".into(), scope.into()));
                } else if t["viewer"]["open"] == "files" {
                    let _ = this.tx.try_send(Command::Action("fm-cd".into(), this.screens.files.dir.clone()));
                }
            }
        }
        cx.notify();
        return true
    }
    let h = &mut this.screens.projects.home;
    let Some(i) = h.asks.iter().position(|a| a.0 == tag) else { return true };
    let (_, m, pid) = h.asks.remove(i);
    if m == "mech.tab" {
        if reply["ok"] != true { this.error = super::settings::reply_error(reply); }
        if this.screens.projects.home.pid == pid { ask_home(this, &pid); }
        cx.notify(); return true
    }
    if pid != h.pid || reply["ok"] != true { return true }
    let r = reply["result"].clone();
    if m == "project.home" {
        if r.get("artifacts").is_some() {
            let readme = readme_untitled(r["readme"].as_array().map(|n| super::md::parse(n)).unwrap_or_default(), r["root"].as_str().unwrap_or(""));
            if this.screens.home_list_key == pid && this.screens.home_list.item_count() == items(h.readme.len()) {
                update_readme(&this.screens.home_list, &h.readme, &readme);
            }
            h.readme = readme;
            h.snap = r;
            if this.screens.projects.home.snap["mechTab"] == true {
                if let Some(owner) = find(&this.data, &pid).map(|p| string(p, "id")).filter(|o| this.local.mech_shelf.contains_key(o)) {
                    if let Some(p) = super::viewer::carried(this, &owner) { ask_tab(this, &pid, p); }
                }
            }
        }
    } else { h.card = r; }
    cx.notify(); true
}
fn update_readme(list: &ListState, old: &[super::md::Block], new: &[super::md::Block]) {
    // Item zero is the project header. Keep the measurements and positions
    // of the unchanged blocks on both sides of the edit.
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    if prefix == old.len() && prefix == new.len() { return }
    let suffix = old[prefix..].iter().rev().zip(new[prefix..].iter().rev()).take_while(|(a, b)| a == b).count();
    let changed = 1 + prefix..1 + old.len() - suffix;
    let top = list.logical_scroll_top();
    list.splice(changed.clone(), new.len() - prefix - suffix);
    if changed.contains(&top.item_ix) && !new.is_empty() {
        // Multiple edits can straddle the reader. Prefer the closest copy of
        // the same block, then the nearest remaining position if it vanished.
        let index = top.item_ix - 1;
        let same = new[prefix..new.len() - suffix].iter().enumerate()
            .filter(|(_, block)| **block == old[index])
            .map(|(i, _)| prefix + i).min_by_key(|i| i.abs_diff(index));
        list.scroll_to(ListOffset {
            item_ix: 1 + same.unwrap_or_else(|| index.min(new.len() - 1)),
            offset_in_item: if same.is_some() { top.offset_in_item } else { px(0.) },
        });
    }
}

/// The goal and notes as the person wrote them (`.backplane/intent.md`), a line each: (kind, text): "h" a heading, "li" a list item, "p" text.
pub fn intent_lines(text: &str) -> Vec<(&'static str, String)> {
    text.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).take(60).map(|l| {
        let t = l.trim_start();
        if let Some(h) = t.strip_prefix('#') { ("h", h.trim_start_matches('#').trim().to_string()) }
        else if let Some(i) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) { ("li", i.trim().to_string()) }
        else { ("p", t.to_string()) }
    }).collect()
}
/// The boards the project has: the board and schematic the hub found (`project.home`'s artifacts), else the card's board files.
pub fn boards(snap: &Value, card: &Value, root: &str) -> Vec<String> {
    // the hub's artifact paths and the root are the system's spelling (`E:\…\first-board\boards\x.kicad_pcb` on Windows); a row and the
    // card's board_files are `/`-separated, so both are compared that way (Windows QA F8, 0.17: one board listed twice, once as `\boards\…`)
    let (root, sep) = (root.replace('\\', "/"), |p: &str| p.replace('\\', "/"));
    let rel = |p: &str| { let p = sep(p); p.strip_prefix(root.trim_end_matches('/')).filter(|r| r.is_empty() || r.starts_with('/')).map(|r| r.trim_start_matches('/').to_string()).unwrap_or(p) };
    let mut out: Vec<String> = snap["artifacts"].as_array().into_iter().flatten().filter(|a| a["kind"] == "board").map(|a| rel(a["path"].as_str().unwrap_or(""))).filter(|p| !p.is_empty()).collect();
    for b in card["board_files"].as_array().into_iter().flatten().filter_map(Value::as_str).map(sep) { if !out.contains(&b) { out.push(b); } }
    // the project's own board first: a copy kept in a backup folder last, then the fewest folders deep (a page listed
    // backups/pre-lib-cleanup/x.kicad_pcb above x.kicad_pcb); otherwise as found
    out.sort_by_key(|p| { let backup = p.split('/').rev().skip(1).any(|d| d.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("backup"))); (backup, p.matches('/').count()) });
    out.truncate(12); out
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Item { pub label: String, pub action: String, pub value: String, pub kind: String, /// "project", "KiCad", "git" or none: what the folder is or looks like.
    pub tag: String, /// What the field shows on going into the row ("~/x/"); an older hub sends none and the value is shown.
    pub field: String, /// The project this folder is already (its id): a click opens its page.
    pub project: String, /// A suggested repository's description; a toggle's state; a note's tone ("bad": a refusal).
    pub sub: String, pub on: bool, pub tone: String }
#[derive(Clone, Debug, PartialEq)]
pub struct Folders { pub text: String, pub hint: String, pub error: String, pub items: Vec<Item>, /// Folders that match past the rows sent.
    pub more: u64, /// Clone from git (docs/CLONE.md): "clone" or "folder"; the two tabs; the field's icon ("git"); the repository being cloned (its
    /// label, Change goes back); the clone under way (`job`, as the hub sends it) and GitHub's sign-in (`signin`), Null when there is none.
    pub mode: String, pub tabs: Vec<Item>, pub icon: String, pub repo: Option<Item>, pub job: Value, pub signin: Value }

pub fn folders(data: &Value) -> Option<Folders> {
    let f = data["folders"].as_object()?;
    let s = |k: &str| f.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let item = |i: &Value| Item { label: string(i, "label"), action: string(i, "action"), value: string(i, "value"), kind: string(i, "kind"), tag: string(i, "tag"), field: string(i, "field"), project: string(i, "project"),
        sub: string(i, "sub"), on: i["on"] == true, tone: string(i, "tone") };
    let items = f.get("items").and_then(Value::as_array).into_iter().flatten().take(200).map(item).collect();
    let tabs = f.get("tabs").and_then(Value::as_array).into_iter().flatten().map(item).collect();
    let repo = f.get("repo").filter(|r| r.is_object()).map(item);
    Some(Folders { text: s("text"), hint: s("hint"), error: s("error"), items, more: f.get("more").and_then(Value::as_u64).unwrap_or(0),
        mode: s("mode"), tabs, icon: s("icon"), repo, job: f.get("job").cloned().unwrap_or(Value::Null), signin: f.get("signin").cloned().unwrap_or(Value::Null) })
}
pub const SEARCH_HINT: &str = "Search\u{2026}"; // i18n-ok: the hint, drawn through trs by the composer
/// Compact single-line height of the sidebar search box (fits cleanly inside `siderow::FOLD_ROW` beside the 16 px icons).
pub const SEARCH_BOX_H: f32 = 26.;

fn query_str(data: &Value) -> &str { data["search"]["query"].as_str().unwrap_or("") }
pub fn query(data: &Value) -> String { query_str(data).to_string() }
/// Whether the sidebar search box holds text that can be cleared (either typed locally or active in the hub's search query).
pub fn search_can_clear(typed: &str, hub_query: &str) -> bool { !typed.is_empty() || !hub_query.is_empty() }
/// Reset the sidebar search tracking queues for an explicit clear and return the hub command to send.
pub fn clear_search_state(typed: &str, hub_q: &str, sent_q: &mut Vec<String>, echo_q: &mut Option<String>, hub_search: &mut Value) -> Command {
    *echo_q = None;
    for old in [typed, hub_q] { if !old.is_empty() && !sent_q.iter().any(|s| s == old) { remember(sent_q, old); } }
    if sent_q.last().map(String::as_str) != Some("") { remember(sent_q, ""); }
    if hub_search.is_object() { hub_search["query"] = serde_json::json!(""); }
    search_cmd("")
}
/// Clear the sidebar search box immediately, reset the hub filter, and return focus to the search input.
pub fn clear_search(this: &mut Backplane, cx: &mut Context<Backplane>) -> bool {
    let typed = this.screens.projects.search.as_ref().map(|i| i.read(cx).content.to_string()).unwrap_or_default();
    let hub_q = query(&this.data);
    if !search_can_clear(&typed, &hub_q) { return false; }
    let cmd = clear_search_state(&typed, &hub_q, &mut this.screens.projects.sent_q, &mut this.screens.projects.echo_q, &mut this.data["search"]);
    let _ = this.tx.try_send(cmd);
    if let Some(input) = this.screens.projects.search.clone() { input.update(cx, |i, cx| i.set(String::new(), cx)); }
    this.screens.projects.focus = Some("search");
    cx.notify();
    true
}
fn hint_str(data: &Value) -> &str {
    match data["search"]["hint"].as_str() {
        None | Some("" | "Search projects and threads" | "Search projects") => SEARCH_HINT, // i18n-ok: match legacy hub hints
        Some(h) => h,
    }
}

/// The rows the hub's (filtered) sidebar has to draw under the Search field: projects and threads, Bub's section aside.
pub fn side_rows(data: &Value) -> usize {
    let n = |v: &Value| v.as_array().map_or(0, |r| r.len());
    match data["sections"].as_array() { Some(s) => s.iter().filter(|s| s["kind"] != "bub").map(|s| n(&s["rows"])).sum(), None => n(&data["projects"]) + n(&data["active"]["rows"]) }
}
/// Words in the Search field and no name matches them: the list says so, and Enter looks for them in what was said.
pub fn miss(query: &str, rows: usize) -> bool { !query.trim().is_empty() && rows == 0 }
/// The one dim line in place of the list when `miss` (where a thread's title would start, wrapped in a narrow sidebar; not a button).
pub fn nomatch(light: bool, data: &Value) -> Option<AnyElement> {
    miss(query_str(data), side_rows(data)).then(|| div().w_full().py(crate::scale::tpx(8.)).pl(px(22.)).pr_3().text_size(crate::scale::tpx(12.)).text_color(theme::color(light, "faint")).child(crate::i18n::t("gpui.side.nomatch")).into_any_element())
}
pub fn search_cmd(text: &str) -> Command { Command::Action("proj-find-q".into(), text.to_string()) }
pub fn go_cmd() -> Command { Command::Action("proj-go".into(), String::new()) }
pub(super) fn movable(pid: &str) -> bool {
    !matches!(pid, "" | "scratch" | "chats") && !pid.contains(['~', '|'])
}

pub fn locate(this: &Backplane, light: bool, cx: &mut Context<Backplane>) -> Option<AnyElement> {
    let thread = &this.data["thread"];
    let pid = if let Some(pid) = this.project_page.as_deref() {
        let page = &this.data["projectPage"]["project"];
        let h = &this.screens.projects.home;
        let gone = page["id"].as_str().and_then(|id| id.rsplit('|').next()) == Some(pid) && page["gone"].as_str().is_some_and(|s| !s.is_empty());
        if !gone && !(h.pid == pid && h.snap["error"].is_string()) { return None }
        pid
    } else {
        let files = &thread["viewer"]["files"];
        if this.selected.contains('~') || !(thread["project"]["gone"] == true
            || files["error"].as_str().is_some_and(|s| !s.is_empty())
            || thread["diff"]["summary"] == "Project folder is unavailable." /* i18n-ok: hub error discriminator */) { return None }
        thread["project"]["id"].as_str()?
    };
    if !movable(pid) { return None }
    let id = pid.to_owned();
    Some(div().id("locate-project").px_4().py_1().cursor_pointer().text_color(theme::color(light, "accent"))
        .child(crate::i18n::trs("Change folder")).on_click(cx.listener(move |this, _, _, cx| {
            let _ = this.tx.try_send(Command::Action("picker-move".into(), id.clone()));
            cx.notify();
        })).into_any_element())
}

pub fn open_cmd() -> Command { Command::Action("picker-open".into(), String::new()) }
pub fn type_cmd(text: &str) -> Command { Command::Action("picker-type".into(), text.to_string()) }
/// Enter in the path field: the Add or Create row of the hub's rows, when they were made from the text the field holds (else none: a row for an
/// older text would add the wrong folder).
pub fn submit_cmd(data: &Value, typed: &str) -> Option<Command> {
    let f = folders(data)?;
    if f.text != typed || enter_off(typed) { return None }
    f.items.into_iter().find(|i| i.kind == "add" && !i.action.is_empty()).map(|i| Command::Action(i.action, i.value))
}
/// The home folder or the root, where the dialog opens: Enter there does not add it (one key made the whole home folder a project); its Add row
/// is drawn unlit and is taken only by a click or the arrow keys.
pub fn enter_off(typed: &str) -> bool { matches!(typed.trim(), "" | "~" | "~/" | "/") }
/// Send on a project's page: the new thread goes where its "runs on" line says (the picker's choice, the hub's first `newOn` entry: this
/// machine's project id or a linked machine's `<link>~<id>`), and the typed text waits to be its first message once it is on show.
/// `picked`: what the person picked here for this project. The target must be on that machine, or nothing is sent (Err: the words to show,
/// the text stays in the box); the command carries the pick too, and the hub refuses a target on another machine as well.
pub fn page_send(data: &Value, pid: &str, text: &str, picked: Option<&str>) -> Option<Result<(Command, String), String>> {
    if text.trim().is_empty() { return None }
    let p = find(data, pid)?;
    let to = p["newOn"].as_array().and_then(|a| a.iter().find(|o| o["on"] == true && matches!(o["kind"].as_str(), Some("machine") | Some("wait") | None))).and_then(|o| o["value"].as_str()).filter(|v| !v.is_empty()).unwrap_or(pid);
    let machine = |id: &str| id.split_once('~').map(|x| x.0.to_string());
    if let Some(pk) = picked.filter(|p| !p.is_empty()) {
        if machine(to) != machine(pk) { return Some(Err(crate::i18n::trs("Not sent: the machine you picked is not where this would run. Pick it again, or another."))) }
        return Some(Ok((Command::Action("new-thread".into(), format!("{to}\u{1f}{pk}")), text.to_string())))
    }
    Some(Ok((Command::Action("new-thread".into(), to.to_string()), text.to_string())))
}
/// Send with no thread open and no project page (the "Pick a thread" state): the text starts a chat with it as its first message, as New chat
/// and Send would (`new-thread` in Chats, then `first_message`: the page's own way). `/project` and `/new-project` stay the hub's commands.
pub fn no_thread_send(selected: &str, page_open: bool, text: &str) -> Option<Command> {
    if !selected.is_empty() || page_open || text.trim().is_empty() { return None }
    let lead = text.trim_start();
    if ["/project", "/new-project"].iter().any(|w| lead.strip_prefix(w).is_some_and(|r| r.is_empty() || r.starts_with(char::is_whitespace))) { return None }
    Some(Command::Action("new-thread".into(), crate::keys::CHATS.into()))
}
/// The hub refused the new thread a page's Send asked for: the text goes back in the box (never lost), the window says why.
pub fn take_back(first_send: &mut Option<(String, String, std::time::Instant)>) -> Option<String> { first_send.take().map(|(_, text, _)| text) }
/// A page's Send, once the hub has made its thread (`id` from the reply, `<link>~<id>` on a linked machine): the typed text as that thread's first
/// message, sent by id (never to whatever thread is open).
pub fn first_item(id: &str, text: &str) -> super::unsent::Item {
    let msg = format!("m{}-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()), id.len());
    super::unsent::Item { thread: id.into(), text: text.into(), msg, ..Default::default() }
}
pub fn first_message(i: &super::unsent::Item) -> Command {
    Command::Rpc("turn.start".into(), crate::screens::settings::Secret(serde_json::json!({"thread": i.thread, "text": i.text, "msg": i.msg})), "first-message")
}
/// The line dropped with first messages unanswered: they go to the outbox, which sends each again under its id (the hub posts one id once).
pub fn first_cut(sending: &mut Vec<super::unsent::Item>, unsent: &mut super::unsent::Unsent) { for i in sending.drain(..) { unsent.adopt(i) } }
/// The answer to a `first_message` (`hub::answer_text`): its thread, its text, and the hub's words. One that never reached the hub has plain
/// words and names no thread: it is the last one sent.
pub fn first_answered(sending: &mut Vec<super::unsent::Item>, answer: &str) -> Option<(String, String, String)> {
    let v: Value = serde_json::from_str(answer).unwrap_or(Value::Null);
    let i = match v["asked"]["thread"].as_str() { Some(t) => sending.iter().position(|s| s.thread == t)?, None => sending.len().checked_sub(1)? };
    let i = sending.remove(i);
    Some((i.thread, i.text, v["error"].as_str().unwrap_or(answer).to_string()))
}
/// Where text that came back goes: into the box when it is empty, else held to restore (`restore`), so it is never merged with what is there.
pub fn give_back(text: String, box_now: &str, restore: &mut Option<String>) -> Option<String> {
    if box_now == text { return None } // (still in the box: the send keeps it there until the hub answers)
    if box_now.trim().is_empty() { Some(text) } else { *restore = Some(text); None }
}
/// The rows the arrow keys walk: the folders and "..", never the Add row (that is Enter in the field) or a note.
fn walkable(i: &Item) -> bool { !i.action.is_empty() && i.kind != "add" && i.kind != "toggle" }
/// Up and Down in the picker: from the field (none) Down takes the first folder row; Up from the first goes back to the field; the ends hold.
/// A row that is gone (the hub's rows changed) counts as the field.
pub fn step(items: &[Item], cur: Option<usize>, d: i32) -> Option<usize> {
    let rows: Vec<usize> = items.iter().enumerate().filter(|(_, i)| walkable(i)).map(|(n, _)| n).collect();
    let at = cur.and_then(|c| rows.iter().position(|r| *r == c));
    match (at, d) {
        (None, d) if d > 0 => rows.first().copied(),
        (None, _) => None,
        (Some(0), d) if d < 0 => None,
        (Some(p), d) if d < 0 => rows.get(p.saturating_sub(1)).copied(),
        (Some(p), d) if d > 0 => rows.get((p + 1).min(rows.len().saturating_sub(1))).copied(),
        (Some(p), _) => rows.get(p).copied(),
    }
}
/// The row under the arrow keys, when it is still one of the hub's rows.
pub fn marked(f: &Folders, ix: Option<usize>) -> Option<&Item> { ix.and_then(|i| f.items.get(i)).filter(|i| walkable(i)) }
/// What a key in the field does.
#[derive(Debug, PartialEq)]
pub enum Key { /// Go into this folder: the field takes the path (and tells the hub as typing does).
    Cd(String), /// The Add, Create or Clone row.
    Run(String, String), /// The folder is a project already: its page is opened and the picker shut.
    Open(String) }
/// What the field takes on going into a row: its `field` ("~/x/"), else its value.
fn into(i: &Item) -> String { if i.field.is_empty() { i.value.clone() } else { i.field.clone() } }
/// How the hub's rows stand to what the field holds: made from it (`Now`); made in the same folder for another name (`Same`: the name typed now,
/// lower case, by which the rows are narrowed here until the hub answers); or made for another folder (`Away`: the rows are drawn faint).
#[derive(Debug, PartialEq)]
pub enum Fresh { Now, Same(String), Away }
fn folder_of(t: &str) -> &str { &t[..t.rfind('/').map_or(0, |i| i + 1)] }
pub fn fresh(hub: &str, typed: &str) -> Fresh {
    if hub == typed { Fresh::Now } else if folder_of(hub) == folder_of(typed) { Fresh::Same(typed[folder_of(typed).len()..].to_lowercase()) } else { Fresh::Away }
}
/// Whether a row is drawn, and drawn faint, for how the rows stand: narrowed by the name typed now (a hidden one only once a dot is typed), the
/// Add or Create row faint while it is for an older text (Enter does not take it then: `submit_cmd`).
pub fn shows(i: &Item, f: &Fresh) -> (bool, bool) {
    match f {
        Fresh::Now => (true, false),
        Fresh::Away => (true, true),
        Fresh::Same(p) => match i.kind.as_str() {
            "dir" => { let n = i.label.to_lowercase(); (n.starts_with(p.as_str()) && (p.starts_with('.') || !n.starts_with('.')), false) }
            "up" => (true, false),
            _ => (true, true),
        },
    }
}
/// Backspace that took the "/" off the end of a folder goes up to its parent ("~/a/b/" to "~/a/"), as a shell's file prompt does; "~/" and "/" stay.
pub fn back(before: &str, now: &str) -> Option<String> {
    if !before.ends_with('/') || before.len() < 2 || before == "~/" || now != &before[..before.len() - 1] { return None }
    Some(folder_of(now).to_string()).filter(|p| !p.is_empty())
}
/// The footer's keys, each (key, what it does): Enter is named only while a row is marked (else it is on the Add row), Tab only while it has
/// something to complete, the arrows only while there are rows.
pub fn hints(f: &Folders, typed: &str, ix: Option<usize>) -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::with_capacity(3);
    if f.items.iter().any(walkable) { out.push(("↑↓", "select")); }
    let m = marked(f, ix);
    if let Some(i) = m {
        let enter_label = if i.kind == "dir" && !i.project.is_empty() { "open project" } // i18n-ok: translated by trs in the picker footer
            else if matches!(i.kind.as_str(), "dir" | "up") { "go into" } // i18n-ok: translated by trs in the picker footer
            else { "pick" };
        out.push(("Enter", enter_label)); // i18n-ok: a key and its words, drawn through trs
    }
    if m.is_some() || (!typed.ends_with('/') && f.items.iter().any(|i| i.kind == "dir")) { out.push(("Tab", "complete")); }  // i18n-ok: a key and its words, drawn through trs
    out
}
/// A label cut to `max` characters from the middle: its first word ("Add") and the end of the path, which is the part that tells folders apart.
pub fn fit(s: &str, max: usize) -> String {
    let n = s.chars().count(); if n <= max || max < 8 { return s.to_string() }
    let head = s.split_inclusive(' ').next().filter(|h| h.ends_with(' ') && h.chars().count() < max / 3).unwrap_or("");
    let keep = max - head.chars().count() - 1;
    let tail_byte = s.char_indices().nth(n - keep).map_or(s.len(), |(b, _)| b);
    let tail = &s[tail_byte..];
    let mut out = String::with_capacity(head.len() + '…'.len_utf8() + tail.len());
    out.push_str(head);
    out.push('…');
    out.push_str(tail);
    out
}
/// The marked row once the hub's rows are for what the field holds (until then the mark is on a row of an older list and no key takes it).
fn marked_now<'a>(f: &'a Folders, typed: &str, ix: Option<usize>) -> Option<&'a Item> { if f.text == typed { marked(f, ix) } else { None } }
/// What taking a folder row does: a project's page is opened, any other folder is gone into.
fn take(i: &Item) -> Key {
    if i.kind == "dir" && !i.project.is_empty() { Key::Open(i.project.clone()) } else if matches!(i.kind.as_str(), "dir" | "up") { Key::Cd(into(i)) } else { Key::Run(i.action.clone(), i.value.clone()) }
}
/// Enter: the marked folder is taken; with none marked it is the Add or Create row (`submit_cmd`).
pub fn enter(data: &Value, typed: &str, ix: Option<usize>) -> Option<Key> {
    let f = folders(data)?;
    if let Some(i) = marked_now(&f, typed, ix) { return Some(take(i)) }
    match submit_cmd(data, typed) { Some(Command::Action(a, v)) => Some(Key::Run(a, v)), _ => None }
}
/// Enter pressed while the rows are still for an older text: what to keep, so the press is done when the rows for this text come.
/// Nothing where Enter does nothing anyway (`enter_off`).
fn too_early(data: &Value, typed: &str) -> Option<(String, String)> {
    let f = folders(data)?; (f.text != typed && !enter_off(typed)).then(|| (typed.to_string(), f.mode))
}
/// The kept Enter against the hub's rows of now: (it goes on waiting, what it does). Gone without a word when the field, the tab or the
/// rows' own answer (a note, no Add row) no longer fit it.
fn early(data: &Value, typed: &str, kept: &(String, String)) -> (bool, Option<Key>) {
    let Some(f) = folders(data) else { return (false, None) };
    if typed != kept.0 || f.mode != kept.1 { return (false, None) }
    if f.text != typed { (true, None) } else { (false, enter(data, typed, None)) }
}
/// Tab: the marked folder (gone into, a project's too), else the first folder that matches the name being typed (none while no name is typed, or while the rows are for an older text).
pub fn complete(data: &Value, typed: &str, ix: Option<usize>) -> Option<String> {
    let f = folders(data)?;
    if let Some(i) = marked_now(&f, typed, ix) { return Some(into(i)) }
    if f.text != typed || typed.ends_with('/') || typed == "~" { return None }
    f.items.iter().find(|i| i.kind == "dir" && !i.action.is_empty()).map(into)
}
/// A click on row `n`, judged when it lands against what the field holds then: a row drawn faint or not drawn (made for an older text or
/// another folder) does nothing, so "Add ~" can never be taken once the field says "~/board/".
pub fn click(data: &Value, typed: &str, n: usize) -> Option<Key> {
    let f = folders(data)?; let i = f.items.get(n)?;
    if i.action.is_empty() || shows(i, &fresh(&f.text, typed)) != (true, false) { return None }
    Some(match i.kind.as_str() { "dir" | "up" if i.action == "proj-cd" => take(i), _ => Key::Run(i.action.clone(), i.value.clone()) })
}
/// Up and Down: only once the rows are for what the field holds.
pub fn walk(data: &Value, typed: &str, ix: Option<usize>, d: i32) -> Option<(Option<usize>, usize)> {
    let f = folders(data)?; if f.text != typed { return None }
    let to = step(&f.items, ix, d);
    Some((to, to.map_or(0, |t| f.items[..t].iter().filter(|i| i.kind != "add" && i.kind != "note").count())))
}
/// Going into a folder from here: the field shows the path at once and its change goes to the hub as typing does (no wait for the hub's echo).
fn cd(this: &mut Backplane, path: String, cx: &mut Context<Backplane>) {
    this.screens.projects.folder_ix = None; this.screens.projects.folder_scroll.scroll_to_item(0);
    if let Some(i) = this.screens.projects.folder.clone() { i.update(cx, |i, cx| i.set(path, cx)); }
    cx.notify();
}
fn key(this: &mut Backplane, k: Option<Key>, cx: &mut Context<Backplane>) {
    this.screens.projects.early = None;
    match k { Some(Key::Cd(p)) => cd(this, p, cx), Some(Key::Open(pid)) => { let _ = this.tx.try_send(close_cmd()); this.open_project(pid, cx); }
        Some(Key::Run(a, v)) if a == "proj-relocate" => {
            let Ok(params) = serde_json::from_str::<Value>(&v) else { return };
            let pid = string(&params, "project");
            if !movable(&pid) || this.screens.projects.moves.iter().any(|m| m.1 == pid) { return }
            this.screens.projects.move_error = None;
            let h = &mut this.screens.projects.home;
            h.seq += 1;
            let tag = TAG + h.seq;
            if this.tx.try_send(Command::Ask("project.move".into(), params, tag)).is_ok() {
                this.screens.projects.moves.push((tag, pid, v));
            } else { this.screens.projects.move_error = Some((v, crate::hub::disconnected_text().to_string())); }
            cx.notify();
        }
        Some(Key::Run(a, v)) if a == "proj-clone-open" => open_clone(this, &v, cx),
        Some(Key::Run(a, v)) => { if a == "proj-clone-go" || a.starts_with("proj-mode") || a == "proj-clone" || a == "proj-clone-back" { this.screens.projects.folder_ix = None; } if a == "proj-add" || a == "proj-new" { this.arm_new(cx); } let _ = this.tx.try_send(Command::Action(a, v)); cx.notify(); } None => {} }
}
/// A clone that is done (`<thread>\u{1f}<project>`, the hub's): the dialog shuts and the window goes to its first thread, else its project's page.
fn open_clone(this: &mut Backplane, v: &str, cx: &mut Context<Backplane>) {
    let (th, pid) = v.split_once('\u{1f}').unwrap_or((v, ""));
    let _ = this.tx.try_send(close_cmd());
    if !th.is_empty() { this.screens.projects.made = Some((th.to_string(), None)); this.adopt_new(cx); } else if !pid.is_empty() { this.open_project(pid.to_string(), cx); }
    cx.notify();
}
fn auto_open_job(job: &Value, done: &mut String) -> Option<String> {
    let id = job["id"].as_str().unwrap_or("");
    let o = job.get("open").filter(|o| o.is_object())?;
    if id.is_empty() || done == id { return None }
    *done = id.to_string();
    Some(format!("{}\u{1f}{}", o["thread"].as_str().unwrap_or(""), o["project"].as_str().unwrap_or("")))
}
pub fn close_cmd() -> Command { Command::Action("proj-close".into(), String::new()) }
/// Esc leaves the folder picker while it is open.
/// Esc with the keyboard in the sidebar's Search: that field's alone (its words go, then the keyboard goes back to the message box); a form
/// open beside it (New bot) stays. True when it was the Search's.
pub fn search_escape(this: &mut Backplane, window: &mut Window, cx: &mut Context<Backplane>) -> bool {
    let Some(s) = this.screens.projects.search.clone() else { return false };
    if !s.focus_handle(cx).is_focused(window) { return false }
    if s.read(cx).content.is_empty() { this.want_focus = true; } else { s.update(cx, |c, cx| c.set(String::new(), cx)); }
    cx.notify(); true
}
pub fn close_on_escape(data: &Value) -> Option<Command> { data["folders"].is_object().then(close_cmd) }
/// Whether the hub's text replaces what is in the box: only a real change that is not one of the last texts this box sent.
pub fn adopt(hub: &str, typed: &str, sent: &[String]) -> bool { hub != typed && !sent.iter().any(|s| s == hub) }
fn remember(v: &mut Vec<String>, t: &str) { v.push(t.to_string()); if v.len() > 16 { v.remove(0); } }

pub fn sync(this: &mut Backplane, cx: &mut Context<Backplane>) {
    // Send on the page asked for a new thread in the project: once it is on show, the message goes to it (or back in the box after 10 s)
    if let Some((before, text, at)) = this.screens.projects.first_send.clone() {
        let shown = string(&this.data["thread"], "id"); let shown = shown.rsplit('|').next().unwrap_or("").to_string();
        if this.arm_new.is_none() && !shown.is_empty() && shown != before && this.selected.rsplit('|').next() == Some(shown.as_str()) && this.data["thread"]["loading"] != true {
            this.screens.projects.first_send = None;
            let _ = this.tx.try_send(Command::Send(text));
        } else if at.elapsed() > std::time::Duration::from_secs(10) {
            this.screens.projects.first_send = None;
            let now = this.input.read(cx).content.to_string();
            if let Some(t) = give_back(text, &now, &mut this.screens.projects.restore) { this.input.update(cx, |i, cx| i.set(t, cx)); }
        }
    }
    // the page's Edit opened its thread: once that thread is on show, the hub puts what its box holds aside (the Save gives it back) and the goal and notes in
    if let Some((th, _, asked)) = this.screens.projects.intent_edit.clone() {
        let here = this.project_page.is_none() && super::attach::raw_id(&this.selected) == th;
        let shown = super::attach::raw_id(this.data["thread"]["id"].as_str().unwrap_or("")) == th && this.data["thread"]["loading"] != true;
        let held = this.input.read(cx).content.to_string();
        match intent_step(here, shown, asked, &held) {
            IntentStep::Wait => {}
            IntentStep::Drop => this.screens.projects.intent_edit = None,
            IntentStep::TooLong => { this.screens.projects.intent_edit = None; this.error = crate::i18n::t("gpui.hub.text.long"); }
            // (the draft first: the hub was not told of one that came back with the window)
            IntentStep::Ask => if this.tx.try_send(Command::Draft(held)).is_ok() && this.tx.try_send(Command::Action("fab-edit".into(), String::new())).is_ok() {
                if let Some(e) = &mut this.screens.projects.intent_edit { e.2 = true; }
            }
        }
    }
    if let Some((th, rel, at)) = this.screens.projects.board_edit.clone() {
        let shown = string(&this.data["thread"], "id"); let shown = shown.rsplit('|').next().unwrap_or("").to_string();
        match board_step(shown == th && this.selected.rsplit('|').next() == Some(th.as_str()), &crate::viewers::boards::list(&this.data["thread"]["viewer"]), &rel, at.elapsed()) {
            BoardStep::Wait => {}
            BoardStep::Drop => this.screens.projects.board_edit = None,
            BoardStep::Show => { this.screens.projects.board_edit = None; let _ = this.tx.try_send(Command::Action("view-board".into(), rel)); }
        }
    }
    if let Some((th, kind)) = this.screens.projects.view_edit.clone() {
        let shown = string(&this.data["thread"], "id"); let shown = shown.rsplit('|').next().unwrap_or("").to_string();
        if shown == th && this.selected.rsplit('|').next() == Some(th.as_str()) && this.data["thread"]["loading"] != true {
            // (the hub's idempotent `view`; a page already on show stays: a second Files would shut it)
            this.screens.projects.view_edit = None; let v = &this.data["thread"]["viewer"];
            // (and only a page this project has: a Board that followed from a hardware project's page opens nothing on a code repository's)
            if !(v["open"].as_str().map_or(false, |o| !o.is_empty()) && super::viewer::active_kind(v, None) == kind) && crate::ui::rail_enabled(v, kind) { let _ = this.tx.try_send(super::viewer::view_kind(kind)); }
        }
    }
    if let Some((th, kind)) = this.screens.projects.add_edit.clone() {
        let shown = string(&this.data["thread"], "id"); let shown = shown.rsplit('|').next().unwrap_or("").to_string();
        if shown == th && this.selected.rsplit('|').next() == Some(th.as_str()) && this.data["thread"]["loading"] != true {
            this.screens.projects.add_edit = None;
            // (a thread with no pane up has nothing to add beside: the page opens alone, as a plain press)
            if super::tile_menu::picker_target(&this.data["thread"]).is_some() && super::viewer::is_open(&this.data["thread"]) { super::tile_menu::rail_add(this, &kind, cx); }
            else if kind == "diff" { this.rail_press("diff", "", cx); }
            else if let Some(PageDo::View(k)) = page_do(&kind, false) { let _ = this.tx.try_send(super::viewer::view_kind(k)); }
        }
    }
    // the first thread a press on a threadless project's page asked for: the hub names it as the page's host, and the press is done on it
    if let Some((pid, what, at)) = this.screens.projects.host_wait.clone() {
        let host = if this.project_page.as_deref() == Some(pid.as_str()) { page_of(&this.data, &pid).map(|pp| string(pp, "host")).unwrap_or_default() } else { String::new() };
        if !host.is_empty() { this.screens.projects.host_wait = None;
            // made to carry the page's panes: the hub keeps it out of every list until someone writes in it (present/sections.rs `page_host_quiet`)
            let _ = this.tx.try_send(Command::Rpc("setting.set".into(), super::settings::Secret(serde_json::json!({"key": format!("sidebar.pagehost.{host}"), "value": "1"})), "page-host"));
            this.page_act(host, what, cx); }
        else if at.elapsed() > std::time::Duration::from_secs(10) || this.project_page.as_deref() != Some(pid.as_str()) { this.screens.projects.host_wait = None; }
    }
    if let Some(th) = this.screens.projects.buy_edit.clone() {
        let shown = string(&this.data["thread"], "id"); let shown = shown.rsplit('|').next().unwrap_or("").to_string();
        if shown == th && this.selected.rsplit('|').next() == Some(th.as_str()) && this.data["thread"]["loading"] != true {
            // (as the header's Buy it: the hub makes the buy thread and this window goes to it)
            this.screens.projects.buy_edit = None; this.arm_new(cx);
            let _ = this.tx.try_send(Command::Action("fab-buy".into(), String::new()));
        }
    }
    if this.screens.projects.search.is_none() {
        let input = cx.new(|cx| { let mut c = Composer::one_row(cx, "AskInput"); c.max_lines = 1.0; c });
        cx.observe(&input, |this, input, cx| {
            let text = input.read(cx).content.to_string(); let p = &mut this.screens.projects;
            if p.echo_q.as_deref() == Some(text.as_str()) { p.echo_q = None; return; }
            if p.sent_q.last() == Some(&text) { return; }
            remember(&mut p.sent_q, &text); let _ = this.tx.try_send(search_cmd(&text));
            cx.notify();
        }).detach();
        // Enter: the hub opens what was found and clears its query; the box forgets what it sent, so that clear is taken (an older "" sent is no echo).
        // When no name matches the words: the box clears and Find across threads opens holding them
        cx.subscribe(&input, |this, input, ev: &ComposerEvent, cx| if matches!(ev, ComposerEvent::Submit) {
            let typed = input.read(cx).content.to_string(); this.screens.projects.sent_q.clear();
            if !miss(&typed, side_rows(&this.data)) { let _ = this.tx.try_send(go_cmd()); return }
            remember(&mut this.screens.projects.sent_q, ""); let _ = this.tx.try_send(search_cmd(""));
            input.update(cx, |i, cx| i.set(String::new(), cx));
            this.palette_open_find(cx);
            if let Some(p) = this.screens.palette.input.clone() { p.update(cx, |i, cx| i.set(typed.trim().to_string(), cx)); }
        }).detach();
        this.screens.projects.search = Some(input);
    }
    if let Some(input) = this.screens.projects.search.clone() {
        let q = query_str(&this.data);
        let h = hint_str(&this.data);
        if this.screens.projects.search_hint != h {
            let h = h.to_string();
            this.screens.projects.search_hint = h.clone();
            input.update(cx, |i, _| i.set_placeholder(&h));
        }
        let should_adopt = adopt(q, &input.read(cx).content, &this.screens.projects.sent_q);
        if should_adopt {
            let q = q.to_string();
            this.screens.projects.echo_q = Some(q.clone());
            input.update(cx, |i, cx| i.set(q, cx));
        }
    }
    if !this.data["folders"].is_object() {
        this.screens.projects.move_error = None;
        this.screens.projects.folder_open = false; this.screens.projects.sent_f.clear(); this.screens.projects.folder_ix = None; this.screens.projects.early = None;
    } else {
        if let Some(v) = auto_open_job(&this.data["folders"]["job"], &mut this.screens.projects.clone_opened) { open_clone(this, &v, cx); return; }
        if this.screens.projects.folder.is_none() {
            let input = cx.new(|cx| Composer::one_row(cx, "AskInput"));
            // the arrows and Tab come here as the popup's keys do (one line: they have nothing to move in the field)
            input.update(cx, |i, _| i.popup_open = true);
            cx.observe(&input, |this, input, cx| {
                let text = input.read(cx).content.to_string(); let p = &mut this.screens.projects;
                // `prev`: what the field held before this change, typed here or put by the hub (a notify with the same text is no change)
                let prev = std::mem::replace(&mut p.prev_f, text.clone()); if prev == text { return; }
                p.move_error = None;
                p.early = None;
                if p.echo_f.as_deref() == Some(text.as_str()) { p.echo_f = None; return; }
                if p.sent_f.last() == Some(&text) { return; }
                p.folder_ix = None;
                if let Some(up) = back(&prev, &text) { input.update(cx, |i, cx| i.set(up, cx)); return; }
                remember(&mut p.sent_f, &text); let _ = this.tx.try_send(type_cmd(&text));
            }).detach();
            // Enter: the marked folder, else the picker's Add or Create row, as a click on it would (once the hub's rows are for what the field holds: pressed before, it waits for them)
            cx.subscribe(&input, |this, input, ev: &ComposerEvent, cx| {
                let typed = input.read(cx).content.to_string(); let ix = this.screens.projects.folder_ix;
                match ev {
                    ComposerEvent::Submit => { let k = enter(&this.data, &typed, ix); let wait = too_early(&this.data, &typed); key(this, k, cx); this.screens.projects.early = wait; }
                    ComposerEvent::PopupPick => { let k = complete(&this.data, &typed, ix).map(Key::Cd); key(this, k, cx); }
                    ComposerEvent::PopupMove(d) => if let Some((to, row)) = walk(&this.data, &typed, ix, *d) {
                        let p = &mut this.screens.projects;
                        if to != p.folder_ix { p.folder_ix = to; p.folder_scroll.scroll_to_item(row); cx.notify(); }
                    }
                    _ => {}
                }
            }).detach();
            this.screens.projects.folder = Some(input);
        }
        if !this.screens.projects.folder_open { this.screens.projects.folder_open = true; this.screens.projects.focus = Some("folder"); }
        if let Some(input) = this.screens.projects.folder.clone() {
            let f_hint = this.data["folders"]["hint"].as_str().unwrap_or("");
            if this.screens.projects.folder_hint != f_hint {
                let f_hint = f_hint.to_string();
                this.screens.projects.folder_hint = f_hint.clone();
                input.update(cx, |i, _| i.set_placeholder(&f_hint));
            }
            let f_text = this.data["folders"]["text"].as_str().unwrap_or("");
            if adopt(f_text, &input.read(cx).content, &this.screens.projects.sent_f) {
                let f_text = f_text.to_string();
                this.screens.projects.echo_f = Some(f_text.clone());
                input.update(cx, |i, cx| i.set(f_text, cx));
            }
            if let Some(kept) = this.screens.projects.early.clone() {
                let typed = input.read(cx).content.to_string();
                let (wait, k) = early(&this.data, &typed, &kept);
                if !wait { key(this, k, cx); }
            }
        }
    }
}

/// The sidebar's search box (an empty box before the first picture), with a clickable `×` clear button on the right whenever a query is present.
pub fn search_box(cx: &mut Context<Backplane>, light: bool, p: &Projects, data: &Value, ctl: &mut Vec<crate::script::CtlEntry>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let can_clear = search_can_clear(p.search.as_ref().map_or("", |i| &*i.read(cx).content), query_str(data));
    let clear = can_clear.then(|| {
        /* i18n-ok: registered control id the e2e drivers press */ ctl.push(crate::script::CtlEntry { id: "ui:Clear search".into(), label: "Clear search".into(), ctl: Ctl::ClearSearch });
        /* i18n-ok: a control id */ crate::ui::with_rect(div().id("side-search-clear"), || "ui:Clear search".to_string())
            .flex_none().w(px(18.)).h(px(18.)).flex().items_center().justify_center()
            .cursor_pointer().hover(|s| s.bg(c("raise")))
            .tooltip(crate::keys::tip_raw(&crate::i18n::t("sidebar.search.clear"), "", light))
            .child(crate::art::icon("x", 12., c("dim")))
            .on_click(cx.listener(|this, _, _, cx| { clear_search(this, cx); }))
    });
    div().flex_1().min_w_0().h(crate::scale::tpx(SEARCH_BOX_H)).flex().items_center().gap_1().overflow_hidden()
        .pl_2().pr(px(if can_clear { 4. } else { 8. }))
        .border_1().border_color(c("line")).bg(c("panel")).text_size(crate::scale::tpx(12.))
        .child(div().flex_1().min_w_0().overflow_hidden().children(p.search.clone()))
        .children(clear)
        .into_any_element()
}

/// The folder picker over the main area, while the hub shows `folders`: a column with the title (Esc and × on its right), the path field, the
/// Add or Create row under it, then "..", and the folders with what each is on the right: "added" (a project here already, drawn quieter), "KiCad"
/// or "git". Rows the hub made for an older text are narrowed or drawn faint until it answers (`fresh`); the footer names only the keys that do something now.
pub fn view(cx: &mut Context<Backplane>, light: bool, p: &Projects, data: &Value) -> Option<AnyElement> {
    prof!("ui.projects.page");
    let mut f = folders(data)?;
    if let Some((choice, why)) = &p.move_error {
        if f.items.iter().any(|i| i.action == "proj-relocate" && i.value == *choice) { f.error.clone_from(why); }
    }
    let c = |n: &str| theme::color(light, n);
    let typed = p.folder.as_ref().map(|i| i.read(cx).content.to_string()).unwrap_or_else(|| f.text.clone());
    let now = fresh(&f.text, &typed);
    let mark = p.folder_ix.filter(|&i| f.items.get(i).is_some_and(walkable));
    let mut top: Vec<AnyElement> = vec![];
    let mut list = div().id("folders-list").track_scroll(&p.folder_scroll).flex().flex_col().w_full().flex_initial().min_h_0().overflow_y_scroll();
    let mut dirs = 0;
    for (i, it) in f.items.iter().enumerate() {
        let (show, faint) = shows(it, &now); if !show { continue }
        let a = it.action.as_str(); let live = !a.is_empty();
        // a click is judged when it lands (`click`): the rows may be older than the field by then
        let make_hit = || cx.listener(move |this, _: &gpui::ClickEvent, _, cx| { let typed = this.screens.projects.folder.as_ref().map(|i| i.read(cx).content.to_string()); let k = typed.and_then(|t| click(&this.data, &t, i)); key(this, k, cx); });
        let row = crate::ui::with_rect(div().id(SharedString::from(format!("folder-{i}"))), move || format!("folder-{i}")).flex().flex_none().items_center().gap_2().w_full().when(faint, |d| d.opacity(0.45));
        match it.kind.as_str() {
            "add" => { let lit = !enter_off(&typed); top.push(row.h(crate::scale::tpx(34.)).px(px(11.)).when(lit, |d| d.bg(c("accent")).text_color(c("on-accent"))).when(!lit, |d| d.px(px(10.)).border_1().border_color(c("line")).text_color(c("text"))).text_size(crate::scale::tpx(13.)).when(!faint, |d| d.cursor_pointer().hover(|s| s.opacity(0.9)))
                .child(crate::ui::ic(light, if a == "proj-add" { "plus" } else if a == "proj-new" { "folder-plus" } else if a.starts_with("proj-clone") { "git-branch" } else { "folder-down" }, 15., if lit { "on-accent" } else { "dim" }))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(fit(&crate::i18n::trs(&it.label), 72)))
                .when(lit && mark.is_none() && !faint, |d| d.child(div().flex_none().text_size(crate::scale::tpx(11.)).opacity(0.7).child("Enter" /* i18n-ok: a key's name */)))
                .on_click(make_hit()).into_any_element()) },
            "note" => top.push(row.h(crate::scale::tpx(34.)).px(px(10.)).border_1().border_color(c(if it.tone == "bad" { "bad" } else { "line" })).text_size(crate::scale::tpx(13.)).text_color(c("dim"))
                .child(if it.tone == "bad" { crate::ui::ic(light, "x", 14., "bad") } else if it.action.is_empty() && it.label.ends_with('…') { crate::ui::ic(light, "clock", 14., "dim") } else { crate::ui::ic(light, "circle-check", 14., "ok") })
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(fit(&crate::i18n::trs(&it.label), 76))).into_any_element()),
            // Clone from git's "Start a thread in it": a box that is ticked or not
            "toggle" => top.push(row.h(crate::scale::tpx(30.)).px(px(10.)).text_size(crate::scale::tpx(13.)).text_color(c("text")).cursor_pointer()
                .child(div().size(px(14.)).flex().items_center().justify_center().border_1().border_color(c(if it.on { "accent" } else { "line" })).when(it.on, |d| d.bg(c("accent")).child(div().size(px(6.)).bg(c("on-accent")))))
                .child(div().flex_1().child(crate::i18n::trs(&it.label))).on_click(make_hit()).into_any_element()),
            // a suggested repository (the person's on GitHub): its name, what it is, "private"
            "repo" => {
                dirs += 1; let on = mark == Some(i);
                list = list.child(row.min_h(crate::scale::tpx(28.)).py(px(3.)).px(px(10.)).border_l_2().border_color(if on { c("accent") } else { gpui::Rgba { r: 0., g: 0., b: 0., a: 0. } })
                    .text_size(crate::scale::tpx(13.)).text_color(c("text")).when(on, |d| d.bg(c("raise"))).when(live && !on && !faint, |d| d.cursor_pointer().hover(|s| s.bg(c("panel"))))
                    .child(crate::ui::ic(light, "git-branch", 14., "accent"))
                    .child(div().flex_none().whitespace_nowrap().child(crate::i18n::trs(&it.label)))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(12.)).text_color(c("faint")).child(it.sub.clone()))
                    .when(!it.tag.is_empty(), |d| d.child(div().flex_none().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(crate::i18n::trs(&it.tag))))
                    .on_click(make_hit()));
            }
            kind => {
                let up = kind == "up"; if !up { dirs += 1; }
                let on = mark == Some(i); let added = it.tag == "project";
                let name = if up { it.label.clone() } else { it.label.trim_end_matches('/').to_string() };
                // the marked row: a bar of the accent on its left over the raised colour; the pointer's row only the panel's colour
                list = list.child(row.h(crate::scale::tpx(28.)).px(px(10.)).border_l_2().border_color(if on { c("accent") } else { gpui::Rgba { r: 0., g: 0., b: 0., a: 0. } })
                    .text_size(crate::scale::tpx(13.)).text_color(c(if !live { "faint" } else if added { "dim" } else { "text" })).when(on, |d| d.bg(c("raise"))).when(live && !on && !faint, |d| d.cursor_pointer().hover(|s| s.bg(c("panel"))))
                    .child(crate::ui::ic(light, if up { "corner-left-up" } else if added { "circle-check" } else { "folder" }, 14., if added { "ok" } else if it.tag.is_empty() { "dim" } else { "accent" }))
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name))
                    .when(!it.tag.is_empty(), |d| d.child(div().flex_none().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(crate::i18n::trs(if added { "added" } else { it.tag.as_str() }))))
                    .on_click(make_hit()));
            }
        }
    }
    let naming = matches!(&now, Fresh::Same(n) if !n.is_empty()) || (now == Fresh::Now && !typed.ends_with('/'));
    if dirs == 0 && f.error.is_empty() && !naming { list = list.child(div().px(px(12.)).h(crate::scale::tpx(28.)).flex().items_center().text_size(crate::scale::tpx(12.)).text_color(c("faint")).child(crate::i18n::trs("No folders"))); }
    if f.more > 0 && now == Fresh::Now { list = list.child(div().px(px(12.)).h(crate::scale::tpx(28.)).flex().flex_none().items_center().text_size(crate::scale::tpx(12.)).text_color(c("faint")).child(crate::i18n::trs(&format!("{} more: type to filter", f.more)))); }
    let cancel = crate::ui::with_rect(div().id("folders-cancel"), || "folders-cancel".to_string()).flex().items_center().gap_2().h(crate::scale::tpx(26.)).px_2().cursor_pointer().hover(|s| s.bg(c("raise")))
        .child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child("Esc" /* i18n-ok: a key's name */)).child(crate::ui::ic(light, "x", 14., "dim"))
        .on_click(cx.listener(|this, _, _, cx| { let _ = this.tx.try_send(close_cmd()); cx.notify(); }));
    let keys: Vec<_> = hints(&f, &typed, p.folder_ix).into_iter().map(|(k, w)| div().flex().gap_1().child(div().text_color(c("dim")).child(k)).child(crate::i18n::trs(w))).collect();
    Some(div().id("folders-q").absolute().inset_0().occlude().bg(c("bg")).flex().flex_col().items_center().px_6().pt(px(56.)).pb_4()
        .child(div().flex().flex_col().w_full().max_w(px(680.)).flex_1().min_h_0().gap_2()
            .child(div().flex().flex_none().items_center().justify_between().pb_1().child(div().text_size(crate::scale::tpx(15.)).font_weight(FontWeight::SEMIBOLD).child(if f.mode == "move" { crate::i18n::trs("Change folder") } else { crate::i18n::trs("New project") })).child(cancel))
            .when(!f.tabs.is_empty(), |d| d.child(tabs_row(cx, light, &f.tabs)))
            .children(f.repo.clone().map(|r| repo_row(cx, light, &r)))
            .when(!f.job.is_object(), |d| d.children(p.folder.clone().map(|i| div().flex().flex_none().items_center().gap_2().w_full().h(crate::scale::tpx(36.)).px(px(10.)).border_1().border_color(c(if f.error.is_empty() { "line" } else { "bad" })).bg(c("view")).text_size(crate::scale::tpx(14.))
                .child(crate::ui::ic(light, if f.icon == "git" { "git-branch" } else { "folder" }, 15., "dim")).child(div().flex_1().min_w_0().child(i)))))
            .when(!f.error.is_empty(), |d| d.child(div().flex_none().w_full().px(px(10.)).text_size(crate::scale::tpx(12.)).text_color(c("bad")).child(crate::i18n::trs(&f.error))))
            .when(f.job.is_object(), |d| d.child(job_box(cx, light, &f.job)))
            .when(f.signin.is_object(), |d| d.child(signin_box(cx, light, &f.signin)))
            .children(top)
            .child(list)
            // the keys sit right under the last row (the list takes only the height of its rows), not at the foot of the window
            .when(!keys.is_empty(), |d| d.child(div().flex().flex_none().gap_4().h(crate::scale::tpx(22.)).px(px(12.)).items_end().text_size(crate::scale::tpx(11.)).text_color(c("faint")).children(keys))))
        .into_any_element())
}

fn run_cmd(action: String, value: String) -> impl Fn(&mut Backplane, &gpui::ClickEvent, &mut Window, &mut Context<Backplane>) + 'static {
    move |this, _, _, cx| key(this, Some(Key::Run(action.clone(), value.clone())), cx)
}
/// Open folder | Clone from git
fn tabs_row(cx: &mut Context<Backplane>, light: bool, tabs: &[Item]) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let mut row = div().flex().flex_none().gap_1().w_full();
    for (n, t) in tabs.iter().enumerate() {
        let id = format!("proj-tab-{n}");
        row = row.child(crate::ui::with_rect(div().id(SharedString::from(id.clone())), move || id.clone()).h(crate::scale::tpx(28.)).px(px(12.)).flex().items_center().text_size(crate::scale::tpx(13.))
            .border_b_2().border_color(if t.on { c("accent") } else { gpui::Rgba { r: 0., g: 0., b: 0., a: 0. } }).text_color(c(if t.on { "text" } else { "dim" }))
            .when(!t.on, |d| d.cursor_pointer().hover(|s| s.text_color(c("text")))).child(crate::i18n::trs(&t.label))
            .on_click(cx.listener(run_cmd(t.action.clone(), t.value.clone()))));
    }
    row.into_any_element()
}
/// The repository the destination step clones, with Change (back to the repository step).
fn repo_row(cx: &mut Context<Backplane>, light: bool, r: &Item) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    div().flex().flex_none().items_center().gap_2().w_full().h(crate::scale::tpx(28.)).px(px(10.)).text_size(crate::scale::tpx(13.)).text_color(c("text"))
        .child(crate::ui::ic(light, "git-branch", 14., "accent")).child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(r.label.clone()))
        .child(crate::ui::with_rect(div().id("clone-change"), || "clone-change".to_string()).text_size(crate::scale::tpx(12.)).text_color(c("accent")).cursor_pointer().child(crate::i18n::trs("Change"))
            .on_click(cx.listener(run_cmd(r.action.clone(), r.value.clone()))))
        .into_any_element()
}
fn button(cx: &mut Context<Backplane>, light: bool, id: String, label: &str, primary: bool, action: String, value: String) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let rid = id.clone();
    crate::ui::with_rect(div().id(SharedString::from(id)), move || rid.clone()).h(crate::scale::tpx(28.)).px(px(12.)).flex().items_center().text_size(crate::scale::tpx(13.)).cursor_pointer()
        .when(primary, |d| d.bg(c("accent")).text_color(c("on-accent")).hover(|s| s.opacity(0.9))).when(!primary, |d| d.border_1().border_color(c("line")).text_color(c("text")).hover(|s| s.bg(c("raise"))))
        .child(crate::i18n::trs(label)).on_click(cx.listener(run_cmd(action, value))).into_any_element()
}
/// The share of the bar a clone's progress fills (none: the phase is drawn without a bar).
pub fn bar(job: &Value) -> Option<f32> { job["pct"].as_u64().map(|p| (p.min(100) as f32) / 100.) }
/// The clone under way: what it is doing (git's phase, its percent and rate), its notes, why it failed, and what can be done now.
fn job_box(cx: &mut Context<Backplane>, light: bool, j: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let s = |k: &str| j[k].as_str().unwrap_or("").to_string();
    let state = s("state");
    let line = { let mut l = crate::i18n::trs(&s("phase")); if let Some(p) = j["pct"].as_u64() { l = format!("{l} {p}%"); } let d = s("detail"); if !d.is_empty() { l = format!("{l} · {d}"); } l };
    let mut col = div().id("clone-job").flex().flex_col().flex_none().gap_2().w_full().p(px(12.)).border_1().border_color(c(if state == "failed" { "bad" } else { "line" })).bg(c("view"))
        .child(div().text_size(crate::scale::tpx(14.)).text_color(c("text")).child(s("title")));
    if state == "running" {
        let w = bar(j);
        col = col.child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(line))
            .child(div().h(px(4.)).w_full().bg(c("raise")).children(w.map(|w| div().h_full().w(relative(w)).bg(c("accent")))));
    }
    if state == "failed" { col = col.child(div().text_size(crate::scale::tpx(13.)).text_color(c("bad")).child(crate::i18n::trs(&s("error")))); }
    for n in j["notes"].as_array().into_iter().flatten().filter_map(Value::as_str) { col = col.child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(crate::i18n::trs(n))); }
    let mut btns = div().flex().gap_2().pt_1();
    for (n, a) in j["actions"].as_array().into_iter().flatten().enumerate() {
        let g = |k: &str| a[k].as_str().unwrap_or("").to_string();
        btns = btns.child(button(cx, light, format!("clone-act-{n}"), &g("label"), g("kind") == "primary", g("action"), g("value")));
    }
    col.child(btns).into_any_element()
}
/// GitHub's device sign-in: the code to enter and where (any device), then whether it worked.
fn signin_box(cx: &mut Context<Backplane>, light: bool, si: &Value) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    let s = |k: &str| si[k].as_str().unwrap_or("").to_string();
    let mut col = div().id("clone-signin").flex().flex_col().flex_none().gap_2().w_full().p(px(12.)).border_1().border_color(c("line")).bg(c("view")).text_size(crate::scale::tpx(13.)).text_color(c("text"));
    match s("state").as_str() {
        "waiting" => {
            let (code, url) = (s("code"), s("url"));
            let (code2, url2) = (code.clone(), url.clone());
            col = col.child(div().child(crate::i18n::trs("Sign in to GitHub: enter this code at the address below, on any device.")))
                .child(div().flex().items_center().gap_3()
                    .child(div().text_size(crate::scale::tpx(20.)).font_weight(FontWeight::SEMIBOLD).child(code.clone()))
                    .child(crate::ui::with_rect(div().id("signin-copy"), || "signin-copy".to_string()).cursor_pointer().child(crate::ui::ic(light, "copy", 14., "dim"))
                        .on_click(cx.listener(move |_, _, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(code2.clone())))))
                    .child(crate::ui::with_rect(div().id("signin-open"), || "signin-open".to_string()).flex().items_center().gap_1().cursor_pointer().text_color(c("accent")).child(url.clone()).child(crate::ui::ic(light, "external-link", 13., "accent"))
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url2)))));
        }
        "starting" => col = col.child(div().text_color(c("dim")).child(crate::i18n::trs("Asking GitHub for a sign-in code…"))),
        "done" => col = col.child(div().child(crate::i18n::trs("Signed in to GitHub. Try again."))),
        _ => col = col.child(div().text_color(c("bad")).child(crate::i18n::trs(&s("error")))),
    }
    col.into_any_element()
}

/// The top bar's place while a project's page is on show: the project's name (its page stands for the selection, not the last thread).
pub fn page_title(data: &Value, page: Option<&str>) -> Option<String> { page.and_then(|p| find(data, p)).map(|p| string(p, "title")) }
/// Whether an action sent to the hub goes somewhere (a bot's chat, a room, a link, a thread): the project's page on show gives way to it.
/// The page is this window's own; the hub's selection may not move at all (the uberbot's chat was already selected under the page), so
/// a click on the uberbot after a project page left the page up.
/// The thread a New thread made (its id from the hub's reply), as the window opens it: its row's id when the lists hold it, else, for a thread of
/// this hub, the id itself (a project lists only its pins and one other thread, so a new one beside a running one is not listed); a thread on a
/// linked machine (`link~id`) only once it is listed, when that machine has sent it.
pub fn open_made(id: &str, listed: &[String]) -> Option<String> {
    listed.iter().find(|t| t.rsplit_once('|').map_or(t.as_str(), |(_, x)| x) == id).cloned().or_else(|| (!id.is_empty() && !id.contains('~')).then(|| id.to_string()))
}
/// What a rail press does on a project's page that no thread of the project is under yet.
#[derive(Clone, Debug, PartialEq)]
pub enum PageDo { View(&'static str), Add(String), Diff, Terminal }
/// The rail entry `id` pressed on a project's page (`add`: its + or Shift, a pane beside the focused one), as what to do on the project's thread.
pub fn page_do(id: &str, add: bool) -> Option<PageDo> {
    if add { return (id != "terminal" && id != "commands").then(|| PageDo::Add(id.to_string())) }
    match id {
        "terminal" => Some(PageDo::Terminal), "diff" => Some(PageDo::Diff), "simulation" => Some(PageDo::View("schematic")),
        _ => ["board", "schematic", "3d", "gerbers", "split", "mech", "files", "review", "browser"].into_iter().find(|k| *k == id).map(PageDo::View),
    }
}
/// The hub's word for the page on show (`projectPage`, present/screen.rs `page_rail`), once it is that project's: its rail and its host.
fn page_of<'a>(data: &'a Value, page: &str) -> Option<&'a Value> {
    let pp = &data["projectPage"];
    (pp["rail"].is_array() && pp["project"]["id"].as_str().unwrap_or("").rsplit('|').next() == Some(page)).then_some(pp)
}
/// The threads the sidebar lists for a project (its pins and a few more: not all of them), borrowed without allocation.
fn listed_ids<'a>(p: &'a Value) -> impl Iterator<Item = &'a str> {
    p["threads"].as_array().into_iter().flatten()
        .chain(p["settled"].as_array().into_iter().flatten())
        .filter_map(|t| t["id"].as_str())
        .filter(|i| !i.is_empty())
}
/// The project's thread that carries its page's panes: the hub's host (the thread selected while it is the project's, else its most recent;
/// "" for a project with no thread), or, until the hub has answered for this page, the first thread the sidebar lists for it.
pub fn page_host(data: &Value, page: &str) -> String {
    if let Some(pp) = page_of(data, page) { return string(pp, "host") }
    find(data, page).and_then(|p| listed_ids(p).next().map(str::to_string)).unwrap_or_default()
}
/// Whether a project's page is on show over a thread that is not the project's (the one open before the page, or none): then nothing of that
/// thread belongs beside the page, not its rail, its panes nor its badges.
pub fn page_foreign(data: &Value, page: Option<&str>, selected: &str) -> bool {
    let Some(p) = page.and_then(|pg| find(data, pg).map(|p| (pg, p))) else { return false };
    let sel = selected.rsplit('|').next().unwrap_or("");
    match page_of(data, p.0) { Some(pp) => sel.is_empty() || pp["host"].as_str().unwrap_or("") != sel, None => !listed_ids(p.1).any(|i| i.rsplit('|').next() == Some(sel)) }
}
/// The rail a project's page draws while no thread of the project is under it (or its thread is still loading): the hub's list for the
/// project's own folder, with the host's live signals; an empty list for the frame or two before the hub has answered for this page.
pub fn page_rail(data: &Value, page: Option<&str>, selected: &str, thread_rail: bool) -> Option<Value> {
    let pg = page.filter(|pg| find(data, pg).is_some())?;
    if !page_foreign(data, page, selected) && thread_rail { return None }
    Some(page_of(data, pg).map_or_else(|| serde_json::json!([]), |pp| pp["rail"].clone()))
}
pub fn leaves_page(action: &str) -> bool { matches!(action, "bot" | "room" | "link-open" | "link-file" | "select") }
/// A viewer page asked for (the rail, its key) while a project's page is on show: the viewer is that project's, never the thread's that was open before the
/// page. The thread to show it on (the page's host, the page staying) and the kind; None when the thread selected is already the project's, the project
/// has no thread (the press makes its first: `Backplane::page_press`), or `kind` is no page.
pub fn page_view(data: &Value, page: Option<&str>, selected: &str, kind: &str) -> Option<(String, &'static str)> {
    let Some(PageDo::View(k)) = page_do(kind, false) else { return None };
    if !page_foreign(data, page, selected) { return None }
    Some(page_host(data, page?)).filter(|h| !h.is_empty()).map(|h| (h, k))
}
/// The sidebar's project with this (raw) id.
pub fn find<'a>(data: &'a Value, pid: &str) -> Option<&'a Value> {
    data["projects"].as_array().and_then(|ps| ps.iter().find(|p| p["id"].as_str().unwrap_or("").rsplit('|').next() == Some(pid))).or_else(|| super::sections::find(data, pid))
}
/// The jump list's section key for a project id (covers projects inside folded sections like Quiet, All projects, or Archived).
fn jump_key(data: &Value, pid: &str) -> Option<String> {
    data["jump"].as_array().into_iter().flatten()
        .find(|j| j["kind"] == "project" && j["pid"].as_str() == Some(pid))
        .and_then(|j| j["value"].as_str())
        .filter(|k| !k.is_empty())
        .map(str::to_string)
}
/// Resolve a raw or hub-qualified project id (including a remote copy's id in a merged project's `ids`) to the canonical project id
/// that `open_project` opens; returns empty for non-projects (`chats`, `scratch`, empty, or removed projects).
pub fn resolve_pid(data: &Value, raw: &str) -> String {
    let pid = raw.rsplit('|').next().unwrap_or("");
    if pid.is_empty() || pid == crate::keys::CHATS || pid == "scratch" { return String::new() }
    if find(data, pid).is_some() || jump_key(data, pid).is_some() { return pid.to_string() }
    super::sections::projects(data).into_iter()
        .find(|p| p["ids"].as_array().into_iter().flatten().any(|c| c["id"].as_str() == Some(pid)))
        .and_then(|p| p["id"].as_str().unwrap_or("").rsplit('|').next().map(str::to_string))
        .unwrap_or_default()
}
/// The project's section `nav` key, preferring the live sections row over a legacy `projects` entry that lacks `nav` (falling back to `jump` for folded sections).
pub fn nav_key(data: &Value, pid: &str) -> String {
    super::sections::find(data, pid).map(|p| string(p, "nav")).filter(|k| !k.is_empty())
        .or_else(|| find(data, pid).map(|p| string(p, "nav")).filter(|k| !k.is_empty()))
        .or_else(|| jump_key(data, pid))
        .unwrap_or_default()
}
/// The folder's mechanical parts, assembly first: (path, name, bytes) of the `mech` artifacts, the largest file (the assembly, the one with the most parts in it) at the top.
pub fn mech_parts(snap: &Value) -> Vec<(String, String, u64)> {
    let mut v: Vec<(String, String, u64)> = snap["artifacts"].as_array().into_iter().flatten().filter(|a| a["kind"] == "mech").map(|a| {
        let p = a["path"].as_str().unwrap_or("").to_string(); let n = p.rsplit('/').next().unwrap_or("").to_string(); (p, n, a["size"].as_u64().unwrap_or(0))
    }).collect();
    v.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.cmp(&b.1))); v
}
/// What a page's board row does next, once its thread was opened on Board: wait for the hub's Boards menu to list the board, show it, or let go
/// (it is the one on show already, or the menu never listed it: a project with one board has none).
#[derive(Debug, PartialEq)]
pub enum BoardStep { Wait, Show, Drop }
pub fn board_step(on_show: bool, menu: &[crate::viewers::boards::Board], rel: &str, waited: std::time::Duration) -> BoardStep {
    if waited > std::time::Duration::from_secs(10) { return BoardStep::Drop }
    if !on_show { return BoardStep::Wait }
    match menu.iter().find(|b| b.value == rel) { Some(b) if b.on => BoardStep::Drop, Some(_) => BoardStep::Show, None => BoardStep::Wait }
}
/// The viewers a project's page offers, from what the folder holds: (label, view kind, icon).
pub fn viewer_buttons(snap: &Value) -> Vec<(&'static str, &'static str, &'static str)> {
    let has = |k: &str| snap["artifacts"].as_array().map_or(false, |a| a.iter().any(|x| x["kind"] == k));
    let mut v = vec![];
    /* i18n-ok: viewer kinds, drawn through trs */ { if has("board") { v.push(("Board", "board", "circuit-board")); } if has("schematic") { v.push(("Schematic", "schematic", "cpu")); } if has("board") { v.push(("3D", "3d", "box")); } if has("mech") { v.push(("Mech", "mech", "layers")); } v.push(("Files", "files", "folder")); }
    v
}
/// The page's Buy it from the hub's card (`buy`): (label, tooltip, the thread it buys from), None when the hub offers none.
pub fn buy_button(card: &Value) -> Option<(String, String, String)> {
    let b = &card["buy"]; let (label, thread) = (string(b, "label"), string(b, "value"));
    if b["action"] != "fab-buy" || label.is_empty() || thread.is_empty() { return None }
    Some((label, string(b, "tip"), thread))
}
/// Estimate lead time and warnings from `fab.look` (`lead_days`, `estimate_warnings`).
pub fn fab_estimate_meta(card: &Value) -> (u64, String) {
    (card["lead_days"].as_u64().unwrap_or(0), string(card, "estimate_warnings"))
}
/// The page's "N commits not pushed" from the hub's card (`unpushed`: the main checkout's commits its upstream lacks), None when there are none.
pub fn unpushed(card: &Value) -> Option<(u64, String)> {
    let n = card["unpushed"]["count"].as_u64().unwrap_or(0);
    (n > 0).then(|| (n, string(&card["unpushed"], "upstream")))
}
/// A thread of the page's project as the window selects it (`<hub>|<id>`): its row's id when the page lists it, else the project's hub with the id.
fn page_thread(project: &Value, threads: &[&Value], raw: &str) -> String {
    if let Some(id) = threads.iter().filter_map(|t| t["id"].as_str()).find(|i| i.rsplit('|').next() == Some(raw)) { return id.to_string() }
    match project["id"].as_str().unwrap_or("").rsplit_once('|') { Some((hub, _)) => format!("{hub}|{raw}"), None => raw.to_string() }
}
/// A size in words: 1.2 MB, 340 KB.
pub fn size_text(b: u64) -> String { if b >= 1 << 20 { format!("{:.1} MB", b as f64 / (1u64 << 20) as f64) } else { format!("{} KB", (b + 1023) >> 10) } }
fn section(light: bool, label: String, right: Option<AnyElement>) -> AnyElement {
    let c = |n: &str| theme::color(light, n);
    div().flex().items_center().justify_between().pt_5().pb_1().border_b_1().border_color(c("line")).child(div().text_size(crate::scale::tpx(11.)).text_color(c("faint")).child(label)).children(right).into_any_element()
}
fn action_button(light: bool, id: impl Into<ElementId>, icon: &'static str, label: String, primary: bool) -> Stateful<Div> {
    let c = |n: &str| theme::color(light, n);
    div().id(id).flex().items_center().gap_2().px_3().h(crate::scale::tpx(30.)).border_1().border_color(c(if primary { "accent" } else { "line" })).bg(c(if primary { "accent" } else { "raise" })).text_size(crate::scale::tpx(12.)).cursor_pointer()
        .hover(|s| s.bg(c(if primary { "accent" } else { "panel" })).opacity(0.9))
        .child(crate::ui::ic(light, icon, 14., if primary { "bg" } else { "text" })).child(div().text_color(c(if primary { "bg" } else { "text" })).child(label))
}
/// A project's page, from the sidebar's own rows (no round trip): its name and folder with the actions (New thread, Open folder, the viewers), its threads, the README,
/// the goal and notes, the mechanical parts (assembly first), the parts to order and the boards.
/// The page's parts as its list draws them: what comes before the README (its name, actions, threads and the README's heading), and what
/// comes after it (the goal, the parts, the boards); the README's blocks are items of their own (`readme_block`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Part { Head, Tail }
/// The list's items for a page whose README has `n` blocks: the head, each block, the tail.
pub fn items(n: usize) -> usize { n + 2 }
/// What item `ix` of that list is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PageItem { Head, Block(usize), Tail }
pub fn item(ix: usize, n: usize) -> PageItem { if ix == 0 { PageItem::Head } else if ix <= n { PageItem::Block(ix - 1) } else { PageItem::Tail } }
/// The top-level README block each anchor (`#usage`) is in, so a `#` link scrolls the list to it though it is not drawn.
pub fn anchors(blocks: &[super::md::Block]) -> std::collections::HashMap<String, usize> {
    use super::md::Block as B;
    fn walk(b: &B, i: usize, out: &mut std::collections::HashMap<String, usize>) {
        match b {
            B::Anchor(id) => { out.entry(id.clone()).or_insert(i); }
            B::Aligned(_, bs) | B::Callout(_, bs) | B::Details { blocks: bs, .. } => for x in bs { walk(x, i, out) },
            _ => {}
        }
    }
    let mut out = Default::default();
    for (i, b) in blocks.iter().enumerate() { walk(b, i, &mut out) }
    out
}
/// The README without a first heading that only repeats the project's name (its folder's): the page says it at its top already, and the
/// same words twice in the same weight read as two pages. A heading that says more ("boost-48v: 480 W converter") stays.
pub fn readme_untitled(mut blocks: Vec<super::md::Block>, root: &str) -> Vec<super::md::Block> {
    use super::md::{Block as B, Inline};
    let norm = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let name = norm(root.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(""));
    let at = blocks.iter().position(|b| !matches!(b, B::Anchor(_)));
    let title = at.and_then(|i| match &blocks[i] {
        B::Heading(1, spans) => Some(spans.iter().map(|x| x.text.as_str()).collect::<String>()),
        B::Flow(parts, 1) if parts.iter().all(|x| matches!(x, Inline::Text(_))) => Some(parts.iter().map(|x| match x { Inline::Text(sp) => sp.iter().map(|x| x.text.as_str()).collect::<String>(), _ => String::new() }).collect()),
        _ => None });
    if let (Some(i), Some(t)) = (at, title) { if !name.is_empty() && norm(&t) == name { blocks.remove(i); } }
    blocks
}
/// The folder as the page's second line says it: the person's home as `~`; a folder elsewhere by its last two names (`…/projs/boost-48v`,
/// as the web's page has it): where it is, not the whole way there. Open folder goes to it.
pub fn folder_shown(root: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    if let Some(rest) = root.strip_prefix(home).filter(|rest| !home.is_empty() && (rest.is_empty() || rest.starts_with('/'))) { return format!("~{rest}") }
    let parts: Vec<&str> = root.split('/').filter(|x| !x.is_empty()).collect();
    if root.starts_with('/') && parts.len() > 2 { format!("…/{}", parts[parts.len() - 2..].join("/")) } else { root.to_string() }
}
/// One README block, as the page's list draws it.
pub fn readme_block(cx: &mut Context<Backplane>, reg: &super::timeline::Reg, light: bool, home: &Home, i: usize, doc: &super::timeline::Doc) -> AnyElement {
    let Some(b) = home.readme.get(i) else { return div().into_any_element() };
    let key = format!("home-readme-{i}");
    reg.borrow_mut().enter(i + 1, &key);
    div().id(SharedString::from(key.clone())).pb_3().text_size(crate::scale::tpx(14.))
        .on_mouse_down(MouseButton::Left, cx.listener(|this, e, w, cx| this.doc_down(e, w, cx)))
        .on_mouse_down(MouseButton::Right, cx.listener(|this, e, w, cx| this.doc_down(e, w, cx)))
        .on_mouse_move(cx.listener(|this, e, _, cx| this.doc_move(e, cx)))
        .child(super::timeline::block_el(cx, reg, light, b, &key, Some(super::timeline::Media::Doc(doc)))).into_any_element()
}

/// A mechanical model's path relative to the project's root, normalized to `/` separators.
/// Only strips `root` on a path-separator boundary so `/p` never strips `/p-other/part.step`.
pub fn mech_relative(path: &str, root: &str) -> String {
    let p = path.replace('\\', "/");
    let r = root.replace('\\', "/");
    let r = r.trim_end_matches('/');
    if !r.is_empty() {
        if let Some(rest) = p.strip_prefix(r).filter(|rest| rest.is_empty() || rest.starts_with('/')) {
            return rest.trim_start_matches('/').to_string();
        }
    }
    p.trim_start_matches('/').to_string()
}

fn home_dir() -> &'static str {
    static HOME_DIR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HOME_DIR.get_or_init(|| std::env::var("HOME").unwrap_or_default())
}

pub fn page(cx: &mut Context<Backplane>, light: bool, data: &Value, home: &Home, pid: &str, ctl: &mut Vec<crate::script::CtlEntry>, part: Part, local: &crate::local::Local) -> Vec<AnyElement> {
    use crate::script::CtlEntry;
    let Some(p) = find(data, pid) else { return vec![] };
    let loaded = home.pid == pid;
    if part == Part::Tail && !loaded { return vec![] }
    let c = |n: &str| theme::color(light, n);
    let (snap, card) = (&home.snap, &home.card);
    let root = if loaded { let r = string(snap, "root"); if r.is_empty() { string(p, "root") } else { r } } else { string(p, "root") };
    let top = listed_ids(p).next().map(str::to_string);
    if part == Part::Head {
        let threads: Vec<&Value> = p["threads"].as_array().into_iter().flatten().chain(p["settled"].as_array().into_iter().flatten()).collect();
        let mut host_chip: Option<AnyElement> = None;
        // the panes beside the page (and the rail's counts) are one thread's of the project: which one, at the right end of the page's name, and a press opens
        // it; a thread the page made only to carry them, with nothing written in it yet, is "this project"
        { let th = &data["thread"]; let id = string(th, "id");
          if !id.is_empty() && super::viewer::is_open(th) && !page_foreign(data, Some(pid), &id) {
            let quiet = data["projectPage"]["hostQuiet"] == true;
            let title = { let t = string(th, "title"); if t.is_empty() { crate::i18n::trs("New thread") } else { t } };
            /* i18n-ok: a ctl id */ ctl.push(CtlEntry { id: "page-host".into(), label: title.clone(), ctl: Ctl::Select(id.clone()) });
            let chip = crate::ui::with_rect(div().id("page-host"), || "page-host".to_string()).flex_shrink().min_w_0().max_w(gpui::relative(0.6)).flex().items_center().gap_1().text_size(crate::scale::tpx(11.)).text_color(c("dim")).cursor_pointer().hover(|s| s.text_color(c("text")))
                .child(crate::ui::ic(light, "layout-panel-left", 12., "dim"));
            let chip = if quiet { chip.child(div().flex_shrink_0().child(crate::i18n::trs("Panes of this project"))) } else {
                chip.child(div().flex_shrink_0().child(crate::i18n::trs("Panes of")))
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(c("text")).child(crate::streamer::shown(&title)))
                    .child(crate::ui::ic(light, "chevron-right", 12., "dim")) };
            host_chip = Some(chip.on_click(cx.listener(move |this, _, window, cx| this.select(id.clone(), window, cx))).into_any_element());
          } }
        let mut out: Vec<AnyElement> = vec![
            div().flex().items_center().justify_between().gap_3()
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(crate::scale::tpx(22.)).line_height(crate::scale::tpx(32.)).font_weight(FontWeight::BOLD).child(crate::streamer::project_shown(p["title"].as_str().unwrap_or(""))))
                .children(host_chip).into_any_element(),
            div().flex().items_center().gap_3()
                .child(div().flex_1().min_w_0().text_size(crate::scale::tpx(12.)).text_color(c("dim")).whitespace_nowrap().overflow_hidden().text_ellipsis().child(crate::streamer::shown(&folder_shown(&root, home_dir()))))
                .children(usage_chip(cx, light, &data["projectPage"]["project"]["usage"], home.cost_open)).into_any_element(),
        ];
        // the hub's word that this machine's folder of the project is gone (present/sections.rs `folder_gone`)
        let gone = data["projectPage"]["project"]["gone"].as_str().unwrap_or("");
        if !gone.is_empty() { out.push(div().text_size(crate::scale::tpx(12.)).text_color(c("bad")).child(crate::i18n::trs(gone)).into_any_element()) }
        // the actions: New thread first (the way in), Open folder
        let mut bar = div().flex().flex_wrap().items_center().gap_2().pt_3().pb_1();
        { let pid2 = pid.to_string();
          /* i18n-ok: ctl labels and ui: ids are what drivers press */ ctl.push(CtlEntry { id: "page-new-thread".into(), label: "New thread".into(), ctl: Ctl::Node("new-thread".into(), pid.to_string()) });
          bar = bar.child(crate::ui::with_rect(action_button(light, "page-new-thread", "plus", crate::i18n::trs("New thread"), true), || "page-new-thread".to_string())
            .on_click(cx.listener(move |this, _, _, cx| { this.arm_new(cx); let _ = this.tx.try_send(Command::Action("new-thread".into(), pid2.clone())); cx.notify(); }))); }
        { let project = format!("project-home-{}",pid.rsplit('|').next().unwrap_or(pid));
          bar = bar.child(action_button(light, "page-editor", "external-link", crate::i18n::trs("Open in Editor"), false)
            .on_click(cx.listener(move |this, _, _, _| {
                let params = serde_json::json!({"thread":project,"path":"","how":"editor"});
                let _ = this.tx.try_send(Command::Rpc("files.reveal".into(), super::settings::Secret(params), "files-editor"));
            }))); }
        { let r = root.clone();
          bar = bar.child(action_button(light, "page-open-folder", "folder", crate::i18n::trs("Open folder"), false).on_click(cx.listener(move |this, _, _, _| this.file_open(&r, false)))); }
        // (the viewers are the rail's, beside the page: Board, Schematic, 3D, Mech and Files open there, on this project; only what makes something new is here)
        if loaded { if let Some(top) = top.clone() {
            // (a new part is offered where there is a design to make it for: a code repository's page has no such button)
            let kinds: Vec<&str> = viewer_buttons(snap).iter().map(|v| v.1).collect();
            if !kinds.contains(&"mech") && (kinds.contains(&"board") || kinds.contains(&"schematic")) {
                let t = top.clone();
                /* i18n-ok: ctl labels and ids */ ctl.push(CtlEntry { id: "page-open-mech".into(), label: "New 3D part".into(), ctl: Ctl::Select(top.clone()) });
                bar = bar.child(action_button(light, "page-open-mech", "box", crate::i18n::trs("New 3D part"), false).on_click(cx.listener(move |this, _, window, cx| {
                    let raw = t.rsplit('|').next().unwrap_or("").to_string(); this.screens.solidcraft_create_next = true; this.screens.projects.view_edit = Some((raw, "mech")); this.select(t.clone(), window, cx);
                })));
            }
        } }
        // Buy it, as the thread's header has it: the hub's button for this project (`fab.look {project}` → `buy`, present/ready.rs `page_button`); it opens
        // the thread the hub names and presses that thread's Buy it. Nothing to order, Ordering off or no thread: no button.
        let has_buy = if let Some((label, tip, thread)) = if loaded { buy_button(card) } else { None } {
            let id = page_thread(p, &threads, &thread);
            /* i18n-ok: ctl labels and ids */ ctl.push(CtlEntry { id: "page-buy".into(), label: label.clone(), ctl: Ctl::Select(id.clone()) });
            let shown = crate::i18n::trs(&label); let (word, est) = super::head::split_buy(&shown); let (word, est) = (word.to_string(), est.to_string());
            bar = bar.child(div().w(px(1.)).h(px(18.)).mx_1().bg(c("line")));
            /* i18n-ok: a ctl id */ bar = bar.child(crate::ui::with_rect(div().id("page-buy"), || "page-buy".to_string()).flex().items_center().gap_2().px_3().h(crate::scale::tpx(30.)).border_1().border_color(c("accent")).bg(c("raise")).text_size(crate::scale::tpx(12.)).text_color(c("accent")).cursor_pointer()
                .hover(|s| s.bg(c("panel")))
                .child(crate::ui::ic(light, "shopping-cart", 14., "accent")).child(div().child(word))
                .when(!est.is_empty(), |d| d.child(div().text_color(c("faint")).child(est)))
                .tooltip(crate::keys::tip(&tip, "", light))
                .on_click(cx.listener(move |this, _, window, cx| { this.screens.projects.buy_edit = Some(thread.clone()); this.select(id.clone(), window, cx); })));
            true
        } else { false };
        // commits the remote lacks (the hub pushes on its own only when Settings > Projects and git says so, #1171): one deliberate Push
        if let Some((n, up)) = if loaded { unpushed(card) } else { None } {
            let pid2 = pid.to_string();
            bar = bar.child(div().w(px(1.)).h(px(18.)).mx_1().bg(c("line")))
                .child(div().text_size(crate::scale::tpx(12.)).text_color(c("dim")).child(crate::i18n::tf("gpui.projects.unpushed", &[("n", n.into()), ("upstream", up.into())])))
                .child(crate::ui::with_rect(action_button(light, "page-push", "arrow-up", crate::i18n::trs("Push"), false), || "page-push".to_string())
                    .on_click(cx.listener(move |this, _, _, cx| { push(this, &pid2); cx.notify(); })));
        }
        out.push(bar.into_any_element());
        if has_buy {
            let (lead_days, warns) = fab_estimate_meta(card);
            if lead_days > 0 || !warns.is_empty() {
                let mut meta = div().flex().flex_col().gap_1().pb_2();
                if lead_days > 0 {
                    meta = meta.child(div().text_size(crate::scale::tpx(11.)).text_color(c("dim")).child(crate::i18n::tf("order.lead.days", &[("days", lead_days.into())])));
                }
                if !warns.is_empty() {
                    meta = meta.child(div().px_2().py_1().border_l_2().border_color(c("warn")).bg(c("raise")).text_size(crate::scale::tpx(11.)).text_color(c("warn")).child(crate::i18n::tf("order.estimate.warnings", &[("warnings", warns.as_str().into())])));
                }
                out.push(meta.into_any_element());
            }
        }
        // threads: the hub's lists for this project (running, needs you, recent, Done (n)), every machine's threads
        let lists = super::sections::page_lists(cx, light, data, pid, ctl);
        let listed = lists.is_some();
        if let Some(l) = lists { out.extend(l); }
        if !listed {
            out.push(section(light, crate::i18n::tf("gpui.projects.threads", &[("n", threads.len().into())]), None));
            if threads.is_empty() { out.push(div().py_2().text_color(c("dim")).child(crate::i18n::trs("No threads yet.")).into_any_element()); }
            for t in &threads {
                let id = string(t, "id"); let raw = id.rsplit('|').next().unwrap_or(&id).to_string();
                let title = string(t, "title");
                ctl.push(CtlEntry { id: format!("page-thread:{raw}"), label: title.clone(), ctl: Ctl::Select(id.clone()) });
                out.push(crate::ui::with_rect(div().id(SharedString::from(format!("page-thread-{raw}"))), move || format!("page-thread:{raw}")).flex().items_center().gap_2().px_2().h(crate::scale::tpx(30.)).border_b_1().border_color(c("line")).cursor_pointer().hover(|s| s.bg(c("raise")))
                    .child(super::siderow::dot(light, t)).child(div().flex_1().overflow_hidden().whitespace_nowrap().child(title))
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, window, cx| this.select(id.clone(), window, cx))).into_any_element());
            }
        }
        if !loaded { return out }
        // the README, drawn from its Markdown as GitHub draws it (pictures, alignment, alerts, details: the hub's md/doc.rs): its heading here,
        // its blocks items of the list (readme_block), so only those on screen are laid out (Hubble_DK's: 15,600 px, 135 ms a frame drawn whole)
        // the goal and notes: what the project is for comes before its README (the order every client's page has: threads, goal, README, parts, boards)
        let intent = { let i = card["intent"].as_str().unwrap_or(""); if i.is_empty() && snap["artifacts"].as_array().map_or(false, |a| a.iter().any(|x| x["kind"] == "intent")) { snap["intent"].as_str().unwrap_or("") } else { i } };
        let edit = top.clone().map(|top| {
            let text = intent_draft(intent);
            /* i18n-ok: ctl labels and ui: ids are what drivers press */ ctl.push(CtlEntry { id: "home-intent-edit".into(), label: "Edit goal & notes".into(), ctl: Ctl::Select(top.clone()) });
            /* i18n-ok: ctl labels and ui: ids are what drivers press */ crate::ui::with_rect(div().id("home-intent-edit"), || "ui:Edit goal & notes".to_string()).px_2().py_px().border_1().border_color(c("line")).bg(c("raise")).text_size(crate::scale::tpx(11.)).cursor_pointer().hover(|s| s.bg(c("panel"))).child(crate::i18n::trs("Edit goal & notes"))
                .on_click(cx.listener(move |this, _, window, cx| { let raw = top.rsplit('|').next().unwrap_or("").to_string(); this.screens.projects.intent_edit = Some((raw, text.clone(), false)); this.select(top.clone(), window, cx); })).into_any_element()
        });
        out.push(section(light, crate::i18n::trs("GOAL & NOTES"), edit));
        if intent.trim().is_empty() { out.push(div().py_2().text_color(c("dim")).child(crate::i18n::trs("No goal yet. Edit to say what this project is for.")).into_any_element()); }
        if !intent.trim().is_empty() {
            let mut col = div().id("home-intent").flex().flex_col().gap_1().py_2().text_size(crate::scale::tpx(13.));
            for (k, t) in intent_lines(intent) {
                col = col.child(match k { "h" => div().pt_1().font_weight(FontWeight::BOLD).child(t), "li" => div().flex().gap_2().child(div().text_color(c("dim")).child("•")).child(div().flex_1().min_w_0().child(t)), _ => div().child(t) });
            }
            out.push(col.into_any_element());
        }
        if !home.readme.is_empty() { out.push(section(light, crate::i18n::trs("README"), None)); }
        return out;
    }
    let mut out: Vec<AnyElement> = vec![];
    let owner = string(p,"id");
    let models = mech_parts(snap);
    if !models.is_empty() {
        let featured: std::collections::HashSet<&str> = snap["artifacts"].as_array().into_iter().flatten().filter(|a|a["onShelf"] == true)
            .filter_map(|a| a["path"].as_str()).collect();
        let ours = snap["mechTab"] != true;
        let pins = local.mech_shelf.get(&owner).filter(|_| ours);
        let hidden: std::collections::HashSet<&str> = snap["mechHide"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let mech: Vec<_> = models.iter().filter_map(|(path, name, size)| {
            let rel = mech_relative(path, &root);
            let default = if featured.is_empty() { models[0].0 == *path && !hidden.contains(rel.as_str()) } else { featured.contains(path.as_str()) };
            let visible = pins.and_then(|m| m.get(&rel)).copied().unwrap_or(default);
            (home.all_models || visible).then_some((path, name, *size, rel, visible))
        }).collect();
        let open = top.clone().map(|top| {
            let t = top.clone();
            /* i18n-ok: a ctl id */ crate::ui::with_rect(div().id("home-mech-open"), || "ui:Open Mech".to_string()).px_2().py_px().border_1().border_color(c("line")).bg(c("raise")).text_size(crate::scale::tpx(11.)).cursor_pointer().hover(|s| s.bg(c("panel"))).child(crate::i18n::trs("Open in SolidCraft"))
                .on_click(cx.listener(move |this, _, window, cx| { let raw = t.rsplit('|').next().unwrap_or("").to_string(); this.screens.projects.view_edit = Some((raw, "mech")); this.select(t.clone(), window, cx); })).into_any_element()
        });
        let key = owner.clone();
        let tools = div().flex().items_center().gap_1()
            .child(div().id("home-models").cursor_pointer().px_2().py_1().text_color(c("accent")).hover(|s|s.bg(c("raise")))
                .child(crate::i18n::t(if home.all_models {"gpui.mech.onlyshelf"} else {"gpui.mech.allfiles"}))
                .on_click(cx.listener(|app,_,_,cx| {
                    let h = &mut app.screens.projects.home;
                    h.all_models = !h.all_models;
                    app.ui_epoch += 1;
                    cx.notify();
                })))
            .child(div().id("home-model-add").cursor_pointer().p_1().hover(|s|s.bg(c("raise")))
                .child(crate::art::icon("plus",16.,c("accent")))
                .tooltip(crate::keys::tip(&crate::i18n::t("gpui.mech.ask"),"",light))
                .on_click(cx.listener(move |app,_,_,cx|super::viewer::ask_model(app,&key,cx))))
            .children(open);
        out.push(section(light, crate::i18n::tf("gpui.projects.mech", &[("n", mech.len().into())]), Some(tools.into_any_element())));
        for (i, (path, name, size, rel, visible)) in mech.into_iter().enumerate() {
            let owner = owner.clone();
            let at = rel.clone();
            let (pth, first) = (path.clone(), models[0].0 == *path && models.len() > 1);
            out.push(div().id(SharedString::from(format!("home-mech-{i}"))).flex().gap_2().px_2().h(crate::scale::tpx(28.)).items_center().border_b_1().border_color(c("line")).text_size(crate::scale::tpx(12.)).cursor_pointer().hover(|s| s.bg(c("raise")))
                .child(crate::ui::ic(light, if first { "layers" } else { "box" }, 14., if first { "accent" } else { "dim" }))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().child(name.clone()))
                .child(div().text_color(c("faint")).child(size_text(size)))
                .child(div().id(("home-shelf",i)).cursor_pointer().p_1().hover(|s|s.bg(c("panel")))
                    .child(crate::art::icon(if visible {"minus"} else {"plus"},14.,c("accent")))
                    .tooltip(crate::keys::tip(&crate::i18n::t(if visible {"gpui.mech.hide"} else {"gpui.mech.pin"}),"",light))
                    .on_click(cx.listener(move |app,_,_,cx| {
                        cx.stop_propagation();
                        if app.project_page.as_deref().and_then(|pid|find(&app.data,pid)).is_none_or(|p|p["id"] != owner) { return }
                        if app.screens.projects.home.snap["mechTab"] == true {
                            let pid = app.screens.projects.home.pid.clone();
                            ask_tab(app, &pid, serde_json::json!({"op": if visible {"hide"} else {"show"}, "path": at}));
                            return
                        }
                        app.local.mech_shelf.entry(owner.clone()).or_default().insert(at.clone(),!visible);
                        if app.screens.plots[0].shelf_owner == owner { app.screens.plots[0].shelf.insert(at.clone(),!visible); }
                        app.local.save();
                        app.ui_epoch += 1;
                        cx.notify();
                    })))
                .on_click(cx.listener(move |this, _, _, cx| this.link_file(&pth, false, cx)))
                .tooltip(crate::keys::tip_raw(&rel, "", light))
                .into_any_element());
        }
    }
    let parts: Vec<&Value> = card["parts"].as_array().into_iter().flatten().collect();
    if !parts.is_empty() {
        out.push(section(light, crate::i18n::tf("gpui.projects.to.order", &[("n", parts.len().into())]), None));
        for (i, x) in parts.iter().enumerate() {
            out.push(div().id(SharedString::from(format!("home-part-{i}"))).flex().gap_2().px_2().h(crate::scale::tpx(26.)).items_center().border_b_1().border_color(c("line")).text_size(crate::scale::tpx(12.))
                .child(div().flex_1().child(string(x, "name"))).child(div().text_color(c("dim")).child(string(x, "kind"))).child(div().text_color(c("faint")).child(string(x, "path"))).into_any_element());
        }
    }
    let bs = boards(snap, card, &root);
    if !bs.is_empty() {
        out.push(section(light, crate::i18n::tf("gpui.projects.boards", &[("n", bs.len().into())]), None));
        // a row opens that board on the Board page of the project's top thread (the Boards menu's `view-board`, once the page lists it)
        for (i, b) in bs.iter().enumerate() {
            let row = div().id(SharedString::from(format!("home-board-{i}"))).px_2().h(crate::scale::tpx(26.)).flex().items_center().border_b_1().border_color(c("line")).text_size(crate::scale::tpx(12.)).child(b.clone());
            out.push(match top.clone() {
                Some(t) => { let rel = b.clone();
                    ctl.push(CtlEntry { id: format!("home-board:{i}"), label: b.clone(), ctl: Ctl::Select(t.clone()) });
                    crate::ui::with_rect(row, move || format!("home-board:{i}")).cursor_pointer().hover(|s| s.bg(c("raise"))).on_click(cx.listener(move |this, _, window, cx| {
                        let raw = t.rsplit('|').next().unwrap_or("").to_string();
                        this.screens.projects.view_edit = Some((raw.clone(), "board")); this.screens.projects.board_edit = Some((raw, rel.clone(), std::time::Instant::now()));
                        this.select(t.clone(), window, cx);
                    })).into_any_element() }
                None => row.into_any_element(),
            });
        }
    }
    out
}

/// The spend panel's id for `popover` (a press outside shuts it; the chip's own click then leaves it shut).
const USAGE_POP: &str = "page-usage";
/// The page's spend chip: the hub's `usage` for the project (host present/tokstats.rs `project`: tokens and estimated cost of every thread,
/// "+" and the warning colour when some of it has no cost), and, pressed, its panel: the biggest models, what the total leaves out, that it is
/// an estimate. Nothing before the project's first turn. Every word is the hub's.
fn usage_chip(cx: &mut Context<Backplane>, light: bool, u: &Value, open: bool) -> Option<AnyElement> {
    let chip = string(u, "chip");
    if chip.is_empty() { return None }
    let c = |n: &str| theme::color(light, n);
    let tone = if u["complete"].as_bool().unwrap_or(true) { "dim" } else { "warn" };
    /* i18n-ok: a ctl id */ let btn = crate::ui::with_rect(div().id("page-usage"), || "page-usage".to_string()).flex().items_center().gap_1().px_2().h(crate::scale::tpx(22.))
        .border_1().border_color(c(if open { "accent" } else { "line" })).text_size(crate::scale::tpx(11.)).text_color(c(tone)).whitespace_nowrap().cursor_pointer().hover(|s| s.bg(c("raise")))
        .child(crate::ui::ic(light, "gauge", 12., if open { "accent" } else { "dim" })).child(chip)
        .tooltip(crate::keys::tip("Tokens and estimated cost of every thread of this project", "", light))
        .on_click(cx.listener(|this, _, _, cx| { if super::popover::just_shut(USAGE_POP) { return } let h = &mut this.screens.projects.home; h.cost_open = !h.cost_open; cx.notify(); }));
    let mut wrap = div().relative().flex_shrink_0().child(btn);
    if open {
        let line = |t: String, tone: &'static str| div().text_size(crate::scale::tpx(11.)).text_color(c(tone)).child(t);
        let mut card = div().id("page-usage-panel").occlude().w(px(340.)).mt(px(3.)).p_3().flex().flex_col().gap_1().bg(c("panel")).border_1().border_color(c("line")).shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| { let h = &mut this.screens.projects.home; if h.cost_open { h.cost_open = false; super::popover::shut(USAGE_POP); cx.notify(); } }))
            .child(div().id("page-usage-total").flex().items_baseline().gap_2().pb_1()
                .child(div().text_size(crate::scale::tpx(18.)).font_weight(FontWeight::BOLD).text_color(c("text")).child(string(u, "tokens")))
                .child(div().text_size(crate::scale::tpx(13.)).text_color(c("text")).child(string(u, "cost")))
                .tooltip(crate::keys::tip_raw(&string(u, "tip"), "", light)));
        for (i, m) in u["models"].as_array().into_iter().flatten().enumerate() {
            card = card.child(div().id(SharedString::from(format!("page-usage-model-{i}"))).flex().items_center().gap_2().text_size(crate::scale::tpx(11.))
                .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_color(c("text")).child(crate::i18n::trs(&string(m, "model"))))
                .child(div().flex_shrink_0().text_color(c("dim")).child(string(m, "tokens")))
                .child(div().flex_shrink_0().w(crate::scale::tpx(76.)).flex().justify_end().text_color(c(if m["priced"] == true { "text" } else { "faint" })).child(string(m, "cost")))
                .tooltip(crate::keys::tip_raw(&string(m, "tip"), "", light)));
        }
        let more = string(u, "more");
        if !more.is_empty() { card = card.child(line(more, "faint")); }
        for n in u["notes"].as_array().into_iter().flatten() { card = card.child(line(crate::i18n::trs(n.as_str().unwrap_or("")), "warn")); }
        card = card.child(line(crate::i18n::trs(&string(u, "note")), "faint").pt_1());
        wrap = wrap.child(div().absolute().top(crate::scale::tpx(24.)).right_0().child(deferred(anchored().anchor(Corner::TopRight).snap_to_window_with_margin(px(8.)).child(card)).with_priority(3)));
    }
    Some(wrap.into_any_element())
}

/// The controls these draw, for the harness.
pub fn controls(data: &Value) -> Vec<(String, String, Ctl)> {
    /* i18n-ok: ctl labels and ui: ids are what drivers press */ let mut out = vec![("ui:Add project".to_string(), "Add project".to_string(), Ctl::Node("picker-open".into(), String::new()))];
    if let Some(f) = folders(data) {
        for (i, it) in f.items.iter().enumerate() { if !it.action.is_empty() { out.push((format!("folder-{i}"), it.label.clone(), Ctl::Node(it.action.clone(), it.value.clone()))); } else if it.kind == "note" { out.push((format!("folder-note-{i}"), it.label.clone(), Ctl::Node(String::new(), String::new()))); } }
        // Clone from git: the tabs and what the clone under way can do now
        for (n, t) in f.tabs.iter().enumerate() { out.push((format!("proj-tab-{n}"), t.label.clone(), Ctl::Node(t.action.clone(), t.value.clone()))); }
        for (n, a) in f.job["actions"].as_array().into_iter().flatten().enumerate() { out.push((format!("clone-act-{n}"), a["label"].as_str().unwrap_or("").to_string(), Ctl::Node(a["action"].as_str().unwrap_or("").to_string(), a["value"].as_str().unwrap_or("").to_string()))); }
        /* i18n-ok: ctl labels and ui: ids are what drivers press */ out.push(("folders-cancel".into(), "Cancel".into(), Ctl::Node("proj-close".into(), String::new())));
    }
    out
}

#[cfg(test)]
mod tests {

    use super::*; use core::prelude::v1::test;
    fn j(s: &str) -> Value { serde_json::from_str(s).unwrap() }
    #[test] fn scroll_stays_on_the_readme_block_when_a_refresh_adds_blocks() {
        use crate::screens::md::Block;
        let old: Vec<_> = (0..80).map(|i| Block::Code(i.to_string(), vec![], false)).collect();
        let list = ListState::new(items(old.len()), ListAlignment::Top, px(100.));
        list.scroll_to(ListOffset { item_ix: 50, offset_in_item: px(23.) });
        let mut new = old.clone();
        new.insert(2, Block::Rule);
        update_readme(&list, &old, &new);
        let top = list.logical_scroll_top();
        assert_eq!((top.item_ix, top.offset_in_item), (51, px(23.)));
        let mut changed = new.clone();
        changed.drain(3..8);
        changed[70] = Block::Rule;
        update_readme(&list, &new, &changed);
        let top = list.logical_scroll_top();
        assert_eq!((top.item_ix, top.offset_in_item), (46, px(23.)));
    }
    #[test] fn the_pages_edit_puts_the_draft_aside_and_never_an_empty_goal_in_its_place() {
        use IntentStep::*;
        assert_eq!(intent_step(true, false, false, ""), Wait); assert_eq!(intent_step(true, true, false, "half a thought"), Ask);
        assert_eq!(intent_step(false, false, false, ""), Drop, "gone elsewhere before the thread was here"); assert_eq!(intent_step(false, true, true, ""), Wait, "the hub's answer comes, and is taken");
        assert_eq!(intent_step(true, true, false, "/intent\n# Goal\nhalf written"), Drop, "that edit goes on"); assert_eq!(intent_step(true, true, false, &"x".repeat(ASIDE_MAX + 1)), TooLong);
        let own = intent_draft("# Goal\na lamp"); let armed = |asked| Some(("t1".to_string(), own.clone(), asked));
        let mut e = armed(true); assert_eq!(intent_text(&mut e, "t1", intent_draft("")), (own.clone(), true)); assert!(e.is_none());
        let newer = intent_draft("# Goal\na lamp, dimmed"); assert_eq!(intent_text(&mut armed(true), "h:1|t1", newer.clone()), (newer, false), "the hub read it: its text counts");
        for (th, asked, text) in [("t2", true, intent_draft("")), ("t1", false, intent_draft("")), ("t1", true, "words given back".into())] {
            let mut e = armed(asked); assert_eq!(intent_text(&mut e, th, text.clone()), (text, false)); assert!(e.is_some());
        }
        assert_eq!(intent_text(&mut Some(("t1".into(), intent_draft(""), true)), "t1", intent_draft("")), (intent_draft(""), false), "a project with no goal gets the template");
    }
    #[test] fn a_click_is_judged_against_the_field_when_it_lands_and_a_project_row_opens_its_page() {
        let d = j(r#"{"folders":{"text":"~/","items":[{"label":"Add ~","action":"proj-add","value":"/h","kind":"add"},{"label":"..","action":"proj-cd","value":"/","field":"/","kind":"up"},
            {"label":"alpha/","action":"proj-cd","value":"/h/alpha/","field":"~/alpha/","kind":"dir"},{"label":"mine/","action":"proj-cd","value":"/h/mine/","field":"~/mine/","kind":"dir","tag":"project","project":"p9"},
            {"label":"x is there","action":"","value":"","kind":"note"}]}}"#);
        assert_eq!(click(&d, "~/", 0), Some(Key::Run("proj-add".into(), "/h".into()))); assert_eq!(click(&d, "~/", 1), Some(Key::Cd("/".into()))); assert_eq!(click(&d, "~/", 2), Some(Key::Cd("~/alpha/".into())));
        assert_eq!(click(&d, "~/", 3), Some(Key::Open("p9".into())), "a folder that is a project: its page"); assert_eq!(click(&d, "~/", 4), None, "a note"); assert_eq!(click(&d, "~/", 9), None);
        // the field has moved on and the hub has not answered: "Add ~" must not add the home, and a row of the older folder is not gone into
        assert_eq!(click(&d, "~/alpha/", 0), None); assert_eq!(click(&d, "~/alpha/", 2), None); assert_eq!(click(&d, "~/alpha/", 3), None);
        assert_eq!(click(&d, "~/al", 0), None, "the Add row is for \"~/\""); assert_eq!(click(&d, "~/al", 2), Some(Key::Cd("~/alpha/".into())), "the same folder, and the row matches"); assert_eq!(click(&d, "~/al", 3), None, "narrowed away");
        assert_eq!(click(&d, "~/al", 1), Some(Key::Cd("/".into())));
        // the keys: Enter opens the project, Tab still goes in; neither takes a mark while the rows are for an older text
        assert_eq!(enter(&d, "~/", Some(3)), Some(Key::Open("p9".into()))); assert_eq!(complete(&d, "~/", Some(3)).as_deref(), Some("~/mine/"));
        assert_eq!(enter(&d, "~/alpha/", Some(3)), None); assert_eq!(complete(&d, "~/alpha/", Some(3)), None);
        assert_eq!(walk(&d, "~/", None, 1), Some((Some(1), 0))); assert_eq!(walk(&d, "~/", Some(2), 1), Some((Some(3), 2)), "the mark and its place in the list (the Add row is above it)"); assert_eq!(walk(&d, "~/alpha/", None, 1), None, "the arrows wait for the hub's rows");
        let f = folders(&d).unwrap(); assert_eq!(hints(&f, "~/", Some(3))[1], ("Enter", "open project")); assert_eq!(hints(&f, "~/", Some(2))[1], ("Enter", "go into"));
    }
    #[test] fn an_enter_before_the_hubs_rows_is_done_once_they_come() {
        let rows = |text: &str, mode: &str, add: &str| serde_json::json!({"folders": {"text": text, "mode": mode, "items": [{"label": "Create", "action": add, "value": "/h/new", "kind": "add"}]}});
        let old = rows("~/ne", "folder", "proj-new");
        assert_eq!(enter(&old, "~/new", None), None);
        let kept = too_early(&old, "~/new").expect("kept");
        assert_eq!(early(&old, "~/new", &kept), (true, None), "the rows are still the older text's");
        assert_eq!(early(&rows("~/new", "folder", "proj-new"), "~/new", &kept), (false, Some(Key::Run("proj-new".into(), "/h/new".into()))));
        // what no longer fits it ends it: more typed, the other tab, no Create row, the page closed
        assert_eq!(early(&rows("~/new", "folder", "proj-new"), "~/newer", &kept), (false, None));
        assert_eq!(early(&rows("~/new", "clone", "proj-clone"), "~/new", &kept), (false, None));
        assert_eq!(early(&rows("~/new", "folder", ""), "~/new", &kept), (false, None));
        assert_eq!(early(&serde_json::json!({}), "~/new", &kept), (false, None));
        // not kept: the rows are there already, or Enter does nothing there (the home folder)
        assert!(too_early(&rows("~/new", "folder", "proj-new"), "~/new").is_none()); assert!(too_early(&old, "~/").is_none());
    }
    #[test] fn names_that_are_not_ascii_are_cut_narrowed_and_gone_up_from_without_a_panic() {
        assert_eq!(fit("Add ~/基板/日本語のとても長いフォルダ名/プロジェクト", 15), "Add …ルダ名/プロジェクト"); assert_eq!(fit("基板基板基板基板基板基板", 8), "…板基板基板基板"); assert_eq!(fit("éééé", 3), "éééé", "too narrow to cut: as it is");
        assert_eq!(fit(&"é ".repeat(20), 9).chars().count(), 9);
        assert_eq!(fresh("~/基板/É", "~/基板/éc"), Fresh::Same("éc".into())); assert_eq!(fresh("~/基板/", "~/基"), Fresh::Away);
        let it = |l: &str| Item { label: l.into(), action: "proj-cd".into(), value: String::new(), kind: "dir".into(), tag: String::new(), field: String::new(), project: String::new(), ..Default::default() };
        assert_eq!(shows(&it("Écran/"), &Fresh::Same("éc".into())), (true, false)); assert_eq!(shows(&it("基板/"), &Fresh::Same("é".into())), (false, false));
        assert_eq!(back("~/基板/", "~/基板").as_deref(), Some("~/")); assert_eq!(back("~/a/é/", "~/a/é").as_deref(), Some("~/a/")); assert_eq!(back("é/", "é"), None, "no folder above");
    }
    #[test] fn the_search_clear_button_shows_when_non_empty_and_resets_state_without_stale_resurrection() {
        assert!(!search_can_clear("", ""));
        assert!(search_can_clear("a", ""));
        assert!(search_can_clear(" ", ""));
        assert!(search_can_clear("", "hub"));
        // Normal typed query: clears hub query, emits proj-find-q "", keeps prior query in sent_q so stale hub echo is ignored
        let mut sent = vec!["a".to_string(), "ab".to_string()];
        let mut echo = Some("ab".to_string());
        let mut hub_search = j(r#"{"query":"ab"}"#);
        let cmd = clear_search_state("ab", "ab", &mut sent, &mut echo, &mut hub_search);
        assert!(matches!(cmd, Command::Action(a, v) if a == "proj-find-q" && v.is_empty()));
        assert!(echo.is_none());
        assert_eq!(hub_search["query"], "");
        assert_eq!(sent.last().map(String::as_str), Some(""));
        assert!(!adopt("ab", "", &sent), "stale in-flight hub reply for cleared query must not resurrect text");
        assert!(!adopt("", "", &sent), "hub reply confirming clear is already in box");
        // Hub-pushed query when sent_q already ended with "": still emits clear and remembers the hub query against stale echo
        let mut sent2 = vec!["foo".to_string(), String::new()];
        let mut echo2 = None;
        let mut hub_search2 = j(r#"{"query":"bar"}"#);
        let cmd2 = clear_search_state("bar", "bar", &mut sent2, &mut echo2, &mut hub_search2);
        assert!(matches!(cmd2, Command::Action(a, v) if a == "proj-find-q" && v.is_empty()));
        assert_eq!(hub_search2["query"], "");
        assert_eq!(sent2.last().map(String::as_str), Some(""));
        assert!(!adopt("bar", "", &sent2), "stale hub reply for hub-pushed query must not resurrect text");
    }
}

#[cfg(test)]
mod home_tests {
    #[test] fn a_page_send_goes_to_the_machine_picked_and_a_refusal_gives_the_text_back() {
        let d: serde_json::Value = serde_json::from_str(r#"{"projects":[{"id":"h|pA1","runsOn":"runs on boat-hub","newOn":[{"value":"L~pB1","label":"New thread on boat-hub","kind":"machine","on":true},{"value":"pA1","label":"New thread on desktop","kind":"machine"},{"value":"github.com/o/demo","label":"A Boat (fresh clone)","kind":"boat","disabled":true}]}]}"#).unwrap();
        match page_send(&d, "pA1", "a thread sent to boat-hub", None) { Some(Ok((Command::Action(a, v), t))) => { assert_eq!((a.as_str(), v.as_str(), t.as_str()), ("new-thread", "L~pB1", "a thread sent to boat-hub")) } other => panic!("{other:?}") }
        match page_send(&d, "pA1", "x", Some("L~pB1")) { Some(Ok((Command::Action(_, v), _))) => assert_eq!(v, "L~pB1\u{1f}L~pB1", "the pick goes with it"), other => panic!("{other:?}") }
        let mut d2 = d.clone(); d2["projects"][0]["newOn"][0]["on"] = serde_json::json!(false);
        match page_send(&d2, "pA1", "x", None) { Some(Ok((Command::Action(_, v), _))) => assert_eq!(v, "pA1", "no choice: this project"), other => panic!("{other:?}") }
        // boat-hub picked, but the line's choice is desktop (the pick was lost, the rows moved): never sent to desktop, the text stays
        assert!(matches!(page_send(&d2, "pA1", "x", Some("L~pB1")), Some(Err(_))), "a pick of B never becomes a create on A");
        assert!(page_send(&d, "pA1", "  ", None).is_none(), "nothing typed: nothing sent");
        // boat-hub picked, then it goes away and drops out of the live rows entirely (only desktop is listed): still refused, never desktop
        let gone: serde_json::Value = serde_json::from_str(r#"{"projects":[{"id":"h|pA1","runsOn":"runs on desktop","newOn":[{"value":"pA1","label":"New thread","kind":"machine","on":true}]}]}"#).unwrap();
        assert!(matches!(page_send(&gone, "pA1", "x", Some("L~pB1")), Some(Err(_))), "the person's last pick stands when its machine has left the rows");
        // the window's line still offers it as away: sent there (the hub then refuses it while that machine is away)
        let away: serde_json::Value = serde_json::from_str(r#"{"projects":[{"id":"h|pA1","runsOn":"boat-hub is away","newOn":[{"value":"L~pB1","label":"Wait for boat-hub","kind":"wait","on":true},{"value":"pA1","label":"New thread on desktop","kind":"machine"}]}]}"#).unwrap();
        match page_send(&away, "pA1", "x", Some("L~pB1")) { Some(Ok((Command::Action(_, v), _))) => assert_eq!(v, "L~pB1\u{1f}L~pB1"), other => panic!("{other:?}") }
        let mut fs = Some(("t0".to_string(), "a thread sent to boat-hub".to_string(), std::time::Instant::now()));
        assert_eq!(take_back(&mut fs).as_deref(), Some("a thread sent to boat-hub")); assert!(fs.is_none());
        // given back: into an empty box exactly; a box with new text keeps it, and the old text waits to be restored (never merged)
        match no_thread_send("", false, "what is a pull-up resistor for") { Some(Command::Action(a, v)) => assert_eq!((a.as_str(), v.as_str()), ("new-thread", crate::keys::CHATS)), other => panic!("{other:?}") }
        match first_message(&first_item("L~t9", "a thread sent to boat-hub")) { Command::Rpc(m, p, _) => { assert_eq!(m, "turn.start"); assert_eq!((p.0["thread"].as_str(), p.0["text"].as_str()), (Some("L~t9"), Some("a thread sent to boat-hub"))) } other => panic!("{other:?}") }
        // two on their way: each refusal gives back its own words, to its own thread
        let mut on_way = vec![first_item("t1", "one"), first_item("t2", "two")];
        let no = |m: &str, p: serde_json::Value| crate::hub::answer_text(&serde_json::json!({"ok": false, "error": "away", "asked": crate::hub::asked_for(m, &p)}));
        assert_eq!(first_answered(&mut on_way, &no("turn.start", serde_json::json!({"thread": "t1", "text": "one"}))), Some(("t1".into(), "one".into(), "away".into())));
        assert_eq!(first_answered(&mut on_way, "Not sent"), Some(("t2".into(), "two".into(), "Not sent".into())));
        assert_eq!(first_answered(&mut on_way, "Not sent"), None);
        // the line drops first: sent again word for word, under the id it went out with, and once
        let (mut on_way, mut unsent) = (vec![first_item("L~t9", "one")], crate::screens::unsent::Unsent::default());
        let Command::Rpc(_, went, _) = first_message(&on_way[0]) else { panic!() };
        first_cut(&mut on_way, &mut unsent); first_cut(&mut on_way, &mut unsent);
        let again = crate::screens::unsent::Unsent::request(&unsent.next().unwrap());
        for k in ["thread", "text", "msg"] { assert_eq!(again[k], went.0[k], "{k}"); }
        assert!(on_way.is_empty() && unsent.items.len() == 1);
        assert_eq!(crate::screens::queue::joined("typed since", "one"), "typed since\n\none", "newer words stay, and stay first");
        assert_eq!(crate::screens::queue::joined(" ", "one"), "one");
        let mut r = None;
        assert_eq!(give_back("old".into(), "", &mut r).as_deref(), Some("old")); assert!(r.is_none());
        assert_eq!(give_back("old".into(), "new words", &mut r), None); assert_eq!(r.as_deref(), Some("old"));
        let mut r2 = None; assert_eq!(give_back("same".into(), "same", &mut r2), None); assert!(r2.is_none(), "still in the box: nothing to put back");
    }

    use super::*; use serde_json::json; use core::prelude::v1::test;
    #[test] fn resolve_pid_handles_local_remote_merged_folded_and_non_projects() {
        let data = json!({
            "projects": [{"id": "http://h:1|p1"}, {"id": "http://h:1|desk~p8"}],
            "sections": [{"kind": "projects", "rows": [
                {"id": "http://h:1|p1", "nav": "k1", "ids": [{"machine": "", "id": "p1"}, {"machine": "desk", "id": "desk~p2"}]},
                {"id": "http://h:1|desk~p8", "nav": "k8", "ids": [{"machine": "desk", "id": "desk~p8"}]}
            ]}],
            "jump": [{"kind": "project", "pid": "p3", "value": "k3"}]
        });
        assert_eq!(resolve_pid(&data, "p1"), "p1");
        assert_eq!(resolve_pid(&data, "http://h:1|p1"), "p1");
        assert_eq!(resolve_pid(&data, "desk~p8"), "desk~p8");
        assert_eq!(resolve_pid(&data, "desk~p2"), "p1", "merged remote copy resolves to canonical owner");
        assert_eq!(resolve_pid(&data, "p3"), "p3", "project in a folded section resolves via jump");
        assert_eq!(resolve_pid(&data, "chats"), "");
        assert_eq!(resolve_pid(&data, "scratch"), "");
        assert_eq!(resolve_pid(&data, "removed-p9"), "");
        assert_eq!(resolve_pid(&data, ""), "");
    }
    #[test] fn mech_relative_respects_path_boundaries_and_windows_separators() {
        assert_eq!(mech_relative("/home/user/proj/mech/case.step", "/home/user/proj"), "mech/case.step");
        assert_eq!(mech_relative("/home/user/proj/mech/case.step", "/home/user/proj/"), "mech/case.step");
        assert_eq!(mech_relative("/home/user/proj-other/mech/case.step", "/home/user/proj"), "home/user/proj-other/mech/case.step");
        assert_eq!(mech_relative(r"C:\work\proj\mech\case.step", r"C:\work\proj\"), "mech/case.step");
        assert_eq!(mech_relative(r"C:\work\proj\mech\case.step", "C:/work/proj"), "mech/case.step");
    }
}

#[cfg(test)]
mod no_thread_tests {
    use super::*;
    #[core::prelude::v1::test] fn a_message_with_no_thread_open_starts_a_chat_with_it() {
        assert!(matches!(no_thread_send("", false, "what is a pull-up resistor for"), Some(Command::Action(a, v)) if a == "new-thread" && v == crate::keys::CHATS));
        assert!(no_thread_send("h|t1", false, "hi").is_none(), "a thread is open: it goes there");
        assert!(no_thread_send("", true, "hi").is_none(), "a project's page starts its own thread");
        assert!(no_thread_send("", false, "   ").is_none(), "nothing typed: nothing sent");
        for w in ["/project ~/x", "/new-project puck", "/project"] { assert!(no_thread_send("", false, w).is_none(), "{w}: the hub's command") }
        assert!(no_thread_send("", false, "/projects are fun").is_some());
    }
}

#[cfg(all(test, target_os = "linux"))]
crate::screens::text_bounds::isolated_window!(r153_repeat_move, |a, cx, rx| {
    use serde_json::json;
    let params = json!({"project":"p1","path":"/new"});
    a.data = json!({"folders":{"mode":"move","text":"/new","items":[{"kind":"add","action":"proj-relocate","value":params.to_string()}]}});
    let why = "Choose this folder again within five minutes to confirm the move.";
    for ok in [false, true] {
        let k = enter(&a.data, "/new", None);
        key(a, k, cx);
        let Command::Ask(m, p, tag) = rx.try_recv().unwrap() else { panic!() };
        assert_eq!(m, "project.move");
        assert_eq!(p, params);
        assert!(rx.try_recv().is_err(), "closed before the answer");
        answered(a, tag, &json!({"ok":ok,"error":why}), cx);
        if !ok {
            assert!(rx.try_recv().is_err());
            assert_eq!(a.screens.projects.move_error.as_ref().unwrap().1, why);
        }
    }
    assert!(matches!(rx.try_recv(), Ok(Command::Action(m, _)) if m == "proj-close"));
});
