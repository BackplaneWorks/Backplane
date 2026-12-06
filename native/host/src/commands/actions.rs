//! The thread-row actions of the view protocol, as pure functions over the session:
//! `row-menu`, `proj-menu`, `menu-close`, `row-pin`, `row-unpin`, `row-archive`, `row-unarchive`, `row-settle`, `row-unsettle`, `row-snooze`,
//! `row-rename`, `rename-save`, `rename-no` and `new-thread`, and the selected thread's own `pin`, `unpin`, `settle`, `unsettle`, `archive`, `unarchive`, `snooze`. An action answers what presenter answers: a patch of the session (its scratch
//! drafts `@menu`, `@del`, `@ren`..., and the request counter `rid`) and the commands the client runs (the `send` of the hub request, a `focus`).
//! Not the dispatcher: the selection (`select`, `nextTarget`) and everything shared by all actions are the session module's; a row action takes the
//! thread from its `value` and never selects. `None` is "not mine" (the helper answers). Oracle: test/commands/fixtures/actions.json, recorded
//! from bp-policy by test/commands/actions-fixture.mjs.
use serde_json::{json, Map, Value};

#[derive(Clone, Copy)]
pub struct Req<'a> {
    /// the hub the client names in a `send` command
    pub hub: &'a str,
    /// the session the request carries (`sel`, `rid`, `drafts`, `info`...)
    pub session: &'a Value,
    /// the thread the view shows (the request's target): the one the header's buttons and keys act on
    pub sel: &'a str,
    pub action: &'a str,
    pub value: &'a str,
    /// a thread's title as the sidebar shows it (Active.title): the field a rename starts from
    pub title_of: &'a dyn Fn(&str) -> String,
}

#[derive(Debug, Default, PartialEq)]
pub struct ActOut {
    /// `{"rid": n?, "drafts": {...}}`: only what the action sets; the presenter merges it into the session
    pub session_patch: Value,
    pub cmds: Vec<Value>,
    pub next_target: Option<Value>,
}

/// Whether two project ids are on one machine: a linked machine's are `<link>~<id>`, this machine's have no `~`.
pub fn same_machine(a: &str, b: &str) -> bool { a.split_once('~').map(|x| x.0) == b.split_once('~').map(|x| x.0) }
fn draft<'a>(s: &'a Value, k: &str) -> &'a str { s["drafts"][k].as_str().unwrap_or("") }
/// Where Add project's folder field starts: the folder the last project was added or made in (`@proj.last`, the field's "~/" form) while it is
/// there, else the home folder; the next project is nearly always beside the last one.
fn picker_start(s: &Value) -> String {
    let last = draft(s, "@proj.last");
    if last.is_empty() { return "~/".into() }
    let home = crate::plat::dirs::home_or_empty();
    let abs = match last.strip_prefix("~/") { Some(r) if !home.is_empty() => format!("{}/{r}", home.trim_end_matches('/')), _ => last.to_string() };
    if std::path::Path::new(&abs).is_dir() { last.to_string() } else { "~/".into() }
}
/// The folder a project at `path` (absolute, "/"-separated as the picker sends it) sits in, in the field's form: "~/work/boards/" for ~/work/boards/a.
fn parent_shown(path: &str) -> String {
    let t = path.trim_end_matches('/');
    let up = match t.rfind('/') { Some(0) | None => "/".to_string(), Some(i) => format!("{}/", &t[..i]) };
    let shown = crate::commands::clone::tilde(up.trim_end_matches('/'), &crate::plat::dirs::home_or_empty());
    if shown.ends_with('/') { shown } else { format!("{shown}/") }
}

struct Acc<'a> { r: &'a Req<'a>, d: Map<String, Value>, rid: u64, cmds: Vec<Value>, unselect: bool }
impl<'a> Acc<'a> {
    fn new(r: &'a Req<'a>) -> Acc<'a> { Acc { r, d: Map::new(), rid: r.session["rid"].as_u64().unwrap_or(1), cmds: vec![], unselect: false } }
    fn set(&mut self, k: &str, v: &str) { self.d.insert(k.into(), json!(v)) ; }
    /// Ui.rpc: the request goes out numbered, the counter moves on
    fn rpc(&mut self, m: &str, p: Value) {
        let text = json!({"id": self.rid, "m": m, "p": p}).to_string();
        self.cmds.push(json!({"type": "send", "hub": self.r.hub, "text": text})); self.rid += 1;
    }
    fn out(self) -> ActOut {
        let mut patch = Map::new();
        if self.rid != self.r.session["rid"].as_u64().unwrap_or(1) { patch.insert("rid".into(), json!(self.rid)); }
        patch.insert("drafts".into(), Value::Object(self.d));
        // Ui.unselect: the thread on show was deleted; back to the start (the dispatcher keeps a room or bot context it knows of)
        if self.unselect { patch.insert("sel".into(), json!("")); }
        ActOut { session_patch: Value::Object(patch), cmds: self.cmds, next_target: self.unselect.then(|| json!({"kind": "recent", "id": ""})) }
    }
    /// Ren.clear
    fn ren_clear(&mut self) { for k in ["@ren", "@ren.kind", "@ren.owner", "@ren.inline", "@f.title"] { self.set(k, "") } }
}

/// Menu.set: one menu at a time; the same pick closes it; a pick forgets an armed Delete or Remove.
fn menu_set(a: &mut Acc, m: &str) {
    let now = if draft(a.r.session, "@menu") == m { "" } else { m };
    a.set("@del", ""); a.set("@rm", ""); a.set("@menu", now);
}

/// A value qualified by its hub ("http://127.0.0.1:3834|t3", what the sidebar of a client with several hubs sends): the hub and the rest.
fn qualified(v: &str) -> Option<(&str, &str)> { if v.starts_with("http://") || v.starts_with("https://") { v.split_once('|') } else { None } }

pub fn act(req: &Req) -> Option<ActOut> {
    // a qualified id names its hub: the request goes there and the thread is the id (the routing of Rpc.text strips the prefix)
    let raw = req.value;
    let (hub, v) = qualified(raw).unwrap_or((req.hub, raw));
    let r = &Req { hub, value: v, ..*req };
    let mut a = Acc::new(r);
    match r.action {
        "row-menu" => menu_set(&mut a, &format!("t:{v}")),
        "proj-menu" => menu_set(&mut a, &format!("p:{v}")),
        "menu-close" => { a.set("@menu", ""); a.set("@del", ""); a.set("@rm", "") }
        // Menu.shut after the request; any action but a Delete forgets an armed one
        "row-pin" | "row-unpin" | "row-archive" | "row-unarchive" | "row-settle" | "row-unsettle" => {
            let m = match r.action { "row-pin" => "thread.pin", "row-unpin" => "thread.unpin", "row-archive" => "thread.archive", "row-unarchive" => "thread.unarchive", "row-settle" => "thread.settle", _ => "thread.unsettle" };
            a.rpc(m, json!({"thread": v})); a.set("@del", ""); a.set("@menu", "");
        }
        // the selected thread's own buttons and keys (Ui.on_thread); the thread is the view's
        "pin" | "unpin" | "archive" | "unarchive" | "settle" | "unsettle" => {
            let m = format!("thread.{}", r.action);
            a.rpc(&m, json!({"thread": r.sel})); a.set("@del", ""); a.set("@menu", "");
        }
        "snooze" => { a.rpc("thread.snooze", json!({"thread": r.sel, "for": v})); a.set("@del", ""); a.set("@menu", ""); }
        // "<thread>|<for>": 1h, 1w, tomorrow or off
        "row-snooze" => {
            let (th, span) = v.split_once('|')?;
            a.rpc("thread.snooze", json!({"thread": th, "for": span})); a.set("@del", ""); a.set("@menu", "");
        }
        // Ren.open: the thread's title becomes the field, the menu shuts, the title gets the keyboard
        "row-rename" => {
            a.set("@del", ""); a.set("@ren.inline", ""); a.set("@menu", ""); a.set("@ren", v); a.set("@ren.kind", "thread");
            a.set("@ren.owner", r.session["sel"].as_str().unwrap_or("")); a.set("@f.title", &(r.title_of)(v));
            a.cmds.push(json!({"type": "focus", "id": "thread-title"}));
        }
        // a subthread to the top level of its project (thread.detach)
        "row-detach" => { if v.is_empty() { return None } a.rpc("thread.detach", json!({"thread": v})); a.set("@del", ""); a.set("@menu", ""); }
        // a thread under another of its project (`<thread>|<parent>`, thread.reparent; the hub refuses a cycle or another project)
        "row-reparent" => {
            let Some((th, parent)) = v.split_once('|') else { return None };
            if th.is_empty() || parent.is_empty() || th == parent { return None }
            a.rpc("thread.reparent", json!({"thread": th, "parent": parent})); a.set("@del", ""); a.set("@menu", "");
        }
        // promote a Quick Chat into an existing project (`<thread>\u{1f}<project>`, thread.move_project)
        "row-move-project" => {
            let Some((raw_th, project)) = v.split_once('\u{1f}') else { return None };
            let th = raw_th.rsplit_once('|').map_or(raw_th, |(_, r)| r);
            if th.is_empty() || project.is_empty() { return None }
            a.rpc("thread.move_project", json!({"thread": th, "project": project})); a.set("@del", ""); a.set("@menu", "");
        }
        // move/continue a thread on another paired machine (`<thread>\u{1f}<link_or_@here>`, thread.move_machine)
        "row-move-machine" => {
            let Some((raw_th, to)) = v.split_once('\u{1f}') else { return None };
            let th = raw_th.rsplit_once('|').map_or(raw_th, |(_, r)| r);
            if th.is_empty() || to.is_empty() { return None }
            a.rpc("thread.move_machine", json!({"source": th, "to": to, "queue_if_away": true})); a.set("@del", ""); a.set("@menu", "");
        }
        // the project's menu: Rename opens the same rename box a thread's does, on the project (rename-save sends project.rename)
        "proj-rename" => {
            if v.is_empty() { return None }
            a.set("@del", ""); a.set("@rm", ""); a.set("@ren.inline", ""); a.set("@menu", ""); a.set("@look", ""); a.set("@ren", v); a.set("@ren.kind", "project");
            a.set("@ren.owner", r.session["sel"].as_str().unwrap_or("")); a.set("@f.title", &(r.title_of)(v));
            a.cmds.push(json!({"type": "focus", "id": "thread-title"}));
        }
        // the project's badge editor (@look is the project it is open for): the same press shuts it; look-set writes `project.color.<id>=<tint>` or `project.icon.<id>=<icon>` and leaves it open
        "look" => { if v.is_empty() { return None } let now = if draft(r.session, "@look") == v { "" } else { v }; a.set("@look", now); a.set("@menu", ""); a.set("@del", ""); a.set("@rm", ""); }
        "look-set" => { let (key, val) = crate::present::badge::setting_of(v)?; a.rpc("setting.set", json!({"key": key, "value": val})); }
        // Pick again: the person's icon and colour go, and the hub's model picks anew (agents/iconpick.rs `project.pick`)
        "look-again" => { if v.is_empty() { return None } a.rpc("project.pick", json!({"project": v})); }
        // Regenerate title: the hub's title model writes a new one (thread.retitle)
        "row-retitle" => { a.rpc("thread.retitle", json!({"thread": v})); a.set("@del", ""); a.set("@menu", ""); }
        // the phones send "id\u{1f}title"; a blank id or title is never sent
        "rename-save" => {
            let (id, title) = if v.contains('\u{1f}') { let mut p = v.split('\u{1f}'); (p.next().unwrap_or("").to_string(), p.collect::<Vec<_>>().join(" ")) } else { (draft(r.session, "@ren").to_string(), draft(r.session, "@f.title").to_string()) };
            let title = title.trim().to_string();
            a.set("@del", "");
            if id.is_empty() || title.is_empty() { a.ren_clear() } else {
                let kind = draft(r.session, "@ren.kind").to_string();
                match kind.as_str() {
                    "project" => { a.ren_clear(); a.rpc("project.rename", json!({"project": id, "title": title})) }
                    // a sidebar group (present/sections.rs): its name is a setting of this hub
                    "group" => { a.ren_clear(); a.rpc("setting.set", json!({"key": format!("sidebar.group.name.{id}"), "value": title.chars().take(40).collect::<String>()})) }
                    // New group…: a group of that name with this project (`id` its key) in it
                    "group-new" => { a.ren_clear(); for (k, val) in crate::present::sections::new_group_sets(&id, &title).unwrap_or_default() { a.rpc("setting.set", json!({"key": k, "value": val})) } }
                    // a sidebar task folder (present/sections.rs): its name is a setting of this hub
                    "folder" => { a.ren_clear(); a.rpc("setting.set", json!({"key": format!("sidebar.folder.name.{id}"), "value": title.chars().take(40).collect::<String>()})) }
                    // New folder…: create the folder under this project (`id` its key), optionally filing `@ren.owner` into it
                    "folder-new" => {
                        let owner = draft(r.session, "@ren.owner").to_string();
                        let rid = r.session["rid"].as_u64().unwrap_or(1);
                        a.ren_clear();
                        for (k, val) in crate::present::sections::new_folder_sets_stateless(&id, &title, rid, (!owner.is_empty()).then_some(owner.as_str())).unwrap_or_default() {
                            a.rpc("setting.set", json!({"key": k, "value": val}));
                        }
                    }
                    // a room's row menu, Rename: its name only, the hub keeps its members (bots/rpc.rs `room`)
                    "room" => { a.ren_clear(); a.rpc("bots.room", json!({"room": id, "name": title.chars().take(60).collect::<String>()})) }
                    "artifact" => return None, // a project setting: the helper's
                    _ => { a.ren_clear(); a.rpc("thread.rename", json!({"thread": id, "title": title})) }
                }
            }
        }
        // Deleting asks first (Ui.row_delete / Ui.delete): the first press arms @del with what it was given, the same again deletes and goes back to the start when the thread was the selected one
        "row-delete" | "delete" => {
            let (id, armed_with) = if r.action == "delete" { (r.sel, r.sel) } else { (v, raw) };
            if !id.is_empty() && draft(r.session, "@del") == armed_with {
                a.set("@del", ""); a.rpc("thread.delete", json!({"thread": id})); a.set("@menu", "");
                a.unselect = id == r.sel;
            } else { a.set("@del", armed_with) } // the menu stays open while an armed Delete waits for its second press (Menu.keep)
        }
        // the project menu's Remove (the client asks twice) and a thread's New subthread (`<parent>|<project>`: the new thread is selected as New thread's is)
        // the machine picker's Clone it here (present/screen.rs `picker`): this hub clones the remote and adds it (net/registry.rs `project.clone`)
        // it opens the folder picker on ~/Documents/<repo> to confirm (or change) the folder; the picker's Clone row sends `proj-clone-go` `<origin>\u{1f}<folder>`
        "proj-clone" => {
            if v.is_empty() { return None }
            let home = crate::plat::dirs::home_or_empty();
            let dest = crate::commands::clone::parse(v).map(|r| crate::commands::clone::default_dest(&crate::commands::clone::default_parent(&home), &r, &home).to_string_lossy().into_owned())
                .unwrap_or_else(|| format!("{home}/Documents/{}", v.rsplit('/').next().unwrap_or("project")));
            a.set("@proj.open", "1"); a.set("@proj.mode", "clone"); a.set("@proj.text", &crate::commands::clone::tilde(&dest, &home)); a.set("@proj.clone", v); a.set("@proj.job", ""); a.set("@proj.err", ""); a.set("@menu", "");
        }
        // Clone (commands/clone): the job is named here so the dialog follows it at once; `@proj.first`: /project's first message for its thread
        "proj-clone-go" => {
            let (repo, path) = v.split_once('\u{1f}')?;
            let id = crate::commands::clone::new_id();
            a.rpc("clone.start", json!({"id": id, "repo": repo, "dest": path, "thread": draft(r.session, "@proj.nothread").is_empty(), "text": draft(r.session, "@proj.first")}));
            a.set("@proj.job", &id); a.set("@proj.signin", ""); a.set("@proj.err", "");
        }
        "proj-clone-cancel" if !v.is_empty() => a.rpc("clone.cancel", json!({"id": v})),
        // Try again: the same clone as a new job (its spec is the hub's)
        "proj-clone-retry" if !v.is_empty() => {
            let j = crate::commands::clone::job(v)?; let id = crate::commands::clone::new_id();
            let mut p = j.spec.clone(); p["id"] = json!(id); p["dest"] = json!(j.dest); p["parent"] = json!(""); p["name"] = json!("");
            a.rpc("clone.start", p); a.set("@proj.job", &id); a.set("@proj.signin", "");
        }
        // Back: from a clone that ended to its destination step (`v`: the job), or from the destination step to the repository step
        "proj-clone-back" => {
            if let Some(j) = crate::commands::clone::job(v).filter(|_| !v.is_empty()) {
                a.set("@proj.job", ""); a.set("@proj.clone", j.spec["repo"].as_str().unwrap_or("")); a.set("@proj.text", &crate::commands::clone::tilde(&j.dest, &crate::plat::dirs::home_or_empty()));
            } else if !draft(r.session, "@proj.job").is_empty() { a.set("@proj.job", ""); }
            else { let repo = draft(r.session, "@proj.clone").to_string(); a.set("@proj.clone", ""); a.set("@proj.text", &repo); }
            a.set("@proj.mode", "clone"); a.set("@proj.err", "");
        }
        "proj-clone-thread" => a.set("@proj.nothread", if v == "off" { "1" } else { "" }),
        // Sign in to GitHub: gh's device sign-in on this hub's machine; its code is drawn in the dialog (`signin`), the person enters it on any device
        "proj-gh-signin" => { a.rpc("clone.signin", json!({"restart": true})); a.set("@proj.signin", "1"); }
        "proj-mode" => {
            let clone = v == "clone";
            a.set("@proj.mode", if clone { "clone" } else { "" }); a.set("@proj.text", &if clone { String::new() } else { picker_start(r.session) }); a.set("@proj.clone", ""); a.set("@proj.job", ""); a.set("@proj.err", ""); a.set("@proj.signin", "");
        }
        // Link with… (a project with no remote): this project shows as one with the other (`project.link.<id>` = the other's key, present/merged.rs); "" unlinks
        "proj-link" => { let (id, key) = v.split_once('|')?; if id.is_empty() { return None } a.rpc("setting.set", json!({"key": format!("project.link.{id}"), "value": key})); a.set("@menu", ""); }
        "proj-remove" => { if v.is_empty() { return None } a.rpc("project.remove", json!({"project": v})); a.set("@menu", ""); a.set("@del", ""); }
        "thread-child" => {
            let (parent, project) = v.split_once('|')?;
            let rid = a.rid.to_string();
            let at = format!("{}|{}", r.session["info"]["local.machine"].as_str().unwrap_or(""), r.session["info"]["local.generation"].as_str().unwrap_or(""));
            a.set("@del", ""); a.set("@menu", ""); a.set("@want.viewer", ""); a.set("@want.new", &rid); a.set("@want.new.at", &at);
            a.rpc("thread.create", json!({"project": project, "title": "New thread", "parent": parent}));
        }
        "delete-no" => { a.set("@del", ""); a.set("@menu", "") }
        "rename-no" => { a.set("@del", ""); a.ren_clear() }
        // Made.want + Ui.new_thread.project: the next request makes a thread; its reply selects it (the session module's)
        // the composer's machine picker (present/screen.rs `picker`): `<project>|<where>` (a copy's project id, here or on a linked machine); the
        // next new thread of that project from this window starts there. `<project>|` goes back to the default.
        "run-on" => { let (p, to) = v.split_once('|')?; if p.is_empty() { return None } a.set(&format!("@runon.{p}"), to); a.set("@menu", ""); }
        "new-thread" => {
            if v.is_empty() { return None } // no project named: the new-bot form, the helper's
            if v == crate::sidebar::CHATS {
                let rid = a.rid.to_string();
                let at = format!("{}|{}", r.session["info"]["local.machine"].as_str().unwrap_or(""), r.session["info"]["local.generation"].as_str().unwrap_or(""));
                a.set("@del", ""); a.set("@menu", ""); a.set("@want.viewer", ""); a.set("@want.new", &rid); a.set("@want.new.at", &at);
                a.rpc("thread.create", json!({"project": crate::sidebar::CHATS, "title": "New chat"}));
                return Some(a.out())
            }
            // `<target>\u{1f}<picked>`: the window says which machine the person picked; a target on any other machine is refused, never made there
            let (v, picked) = v.split_once('\u{1f}').unwrap_or((v, ""));
            let chosen = draft(r.session, &format!("@runon.{v}")).to_string(); let v = if chosen.is_empty() { v } else { chosen.as_str() };
            if !picked.is_empty() && !same_machine(v, picked) {
                a.cmds.push(json!({"type": "say", "of": "new-thread", "text": "Not started: the machine you picked is not where this would run. Pick it again, or another."}));
                return Some(a.out())
            }
            let rid = a.rid.to_string();
            let at = format!("{}|{}", r.session["info"]["local.machine"].as_str().unwrap_or(""), r.session["info"]["local.generation"].as_str().unwrap_or(""));
            a.set("@del", ""); a.set("@menu", ""); a.set("@want.viewer", ""); a.set("@want.new", &rid); a.set("@want.new.at", &at);
            a.rpc("thread.create", json!({"project": v, "title": "New thread"}));
        }
        // Add project: the folder picker (present/picker.rs draws it from `@proj.open`, `@proj.text`). Typing and going into a folder set the text;
        // Add and Create send the request that makes the project (and its first thread, which the reply selects: Made.want).
        // a clone still running when the dialog was closed: it opens on that clone again
        "picker-open" => {
            let running = crate::commands::clone::job(draft(r.session, "@proj.job")).map_or(false, |j| j.state == crate::commands::clone::State::Running);
            a.set("@proj.open", "1"); a.set("@menu", "");
            if !running { a.set("@proj.text", &picker_start(r.session)); a.set("@proj.err", ""); a.set("@proj.clone", ""); a.set("@proj.mode", ""); a.set("@proj.job", ""); a.set("@proj.signin", ""); a.set("@proj.first", ""); }
        }
        // /project on a folder that holds something (its reply's `exists`): the dialog opens on that folder, its Add row adding it as it is, the reason above it
        "proj-exists" if !v.is_empty() => { a.set("@proj.open", "1"); a.set("@proj.text", v.trim_end_matches('/')); a.set("@proj.err", &crate::commands::fs::not_empty(v)); a.set("@proj.clone", ""); a.set("@menu", "") }
        "picker-type" => { a.set("@proj.text", v); a.set("@proj.err", "") }
        "proj-cd" => { let t = if v.ends_with('/') { v.to_string() } else { format!("{v}/") }; a.set("@proj.text", &t); a.set("@proj.err", "") }
        // closed while a clone runs: the clone goes on (Add project opens on it again); `@proj.job` is kept for that
        "proj-close" => {
            let running = crate::commands::clone::job(draft(r.session, "@proj.job")).map_or(false, |j| j.state == crate::commands::clone::State::Running);
            a.set("@proj.open", ""); a.set("@proj.text", ""); a.set("@proj.err", ""); a.set("@proj.clone", ""); a.set("@proj.mode", ""); a.set("@proj.signin", ""); a.set("@proj.first", ""); a.set("@proj.nothread", "");
            if !running { a.set("@proj.job", ""); }
        }
        "proj-add" | "proj-new" if !v.trim().is_empty() => {
            let rid = a.rid.to_string();
            let at = format!("{}|{}", r.session["info"]["local.machine"].as_str().unwrap_or(""), r.session["info"]["local.generation"].as_str().unwrap_or(""));
            a.set("@want.new", &rid); a.set("@want.new.at", &at);
            a.rpc(if r.action == "proj-add" { "project.add" } else { "project.new" }, json!({"path": v.trim()}));
            a.set("@proj.open", ""); a.set("@proj.text", ""); a.set("@proj.err", "");
            a.set("@proj.last", &parent_shown(v.trim())); // the next Add project opens beside it (proj-close keeps it)
        }
        _ => return None,
    }
    Some(a.out())
}

/// Merge a patch into a session (the presenter's job; here for the tests).
pub fn merge(session: &Value, patch: &Value) -> Value {
    let mut s = session.clone();
    if let Some(r) = patch.get("rid") { s["rid"] = r.clone() }
    if let Some(x) = patch.get("sel") { s["sel"] = x.clone() }
    if let (Some(d), Some(p)) = (s.get_mut("drafts").and_then(Value::as_object_mut), patch["drafts"].as_object()) { for (k, x) in p { d.insert(k.clone(), x.clone()); } }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    const FIX: &str = include_str!("../../../../test/commands/fixtures/actions.json");
    #[test] fn the_project_menu_renames_edits_the_badge_and_a_subthread_goes_to_the_top() {
        let sess = json!({"rid": 3, "sel": "t1", "drafts": {}, "info": {}});
        let run = |action: &str, value: &str, session: &Value| act(&Req { hub: "h", session, sel: "t1", action, value, title_of: &|id| if id == "p1" { "Board".into() } else { String::new() } });
        let o = run("proj-rename", "p1", &sess).unwrap(); let d = &o.session_patch["drafts"];
        assert_eq!((d["@ren"].as_str(), d["@ren.kind"].as_str(), d["@f.title"].as_str()), (Some("p1"), Some("project"), Some("Board")));
        let mut s2 = sess.clone(); s2["drafts"] = json!({"@ren": "p1", "@ren.kind": "project", "@f.title": "Board 2"});
        let o = run("rename-save", "", &s2).unwrap(); assert!(o.cmds[0]["text"].as_str().unwrap().contains("\"project.rename\""));
        // New group… (a sections project's menu): the bar's name makes the group with the project in it
        let mut s3 = sess.clone(); s3["drafts"] = json!({"@ren": "github.com/a/b", "@ren.kind": "group-new", "@f.title": " Clients "});
        let o = run("rename-save", "", &s3).unwrap(); let sent: Vec<String> = o.cmds.iter().map(|c| c["text"].as_str().unwrap().to_string()).collect();
        assert!(sent.len() == 2 && sent[0].contains("sidebar.group.of.github.com/a/b") && sent[0].contains("custom:clients") && sent[1].contains("sidebar.group.name.custom:clients") && sent[1].contains("\"Clients\""), "{sent:?}");
        // New folder… (a project's menu or Move to folder… -> New folder…): sends sidebar.folder.def + name (+ of when @ren.owner is set), never thread.rename
        let mut s_fld = sess.clone(); s_fld["drafts"] = json!({"@ren": "github.com/a/b", "@ren.kind": "folder-new", "@ren.owner": "t9", "@f.title": " Bring-up "});
        let o = run("rename-save", "", &s_fld).unwrap(); let sent: Vec<String> = o.cmds.iter().map(|c| c["text"].as_str().unwrap().to_string()).collect();
        assert!(sent.len() == 3 && sent[0].contains("sidebar.folder.def.") && sent[1].contains("sidebar.folder.name.") && sent[1].contains("\"Bring-up\"") && sent[2].contains("sidebar.folder.of.t9"), "{sent:?}");
        assert!(sent.iter().all(|s| !s.contains("thread.rename")), "folder-new must never send thread.rename: {sent:?}");
        assert!(run("proj-rename", "", &sess).is_none());
        let o = run("look", "p1", &sess).unwrap(); assert_eq!(o.session_patch["drafts"]["@look"], "p1");
        let mut s3 = sess.clone(); s3["drafts"] = json!({"@look": "p1"}); assert_eq!(run("look", "p1", &s3).unwrap().session_patch["drafts"]["@look"], "", "the same press shuts it");
        let o = run("look-set", "project.color.p1=pink", &sess).unwrap();
        assert_eq!(o.cmds[0]["text"].as_str().unwrap(), "{\"id\":3,\"m\":\"setting.set\",\"p\":{\"key\":\"project.color.p1\",\"value\":\"pink\"}}");
        assert!(run("look-again", "p1", &sess).unwrap().cmds[0]["text"].as_str().unwrap().contains("\"m\":\"project.pick\",\"p\":{\"project\":\"p1\"}")); assert!(run("look-again", "", &sess).is_none());
        assert!(run("look-set", "agent.provider=codex", &sess).is_none() && run("look-set", "project.icon.p1=skull", &sess).is_none(), "only the badge settings, only listed values");
        let o = run("row-detach", "t2", &sess).unwrap(); assert_eq!(o.cmds[0]["text"].as_str().unwrap(), "{\"id\":3,\"m\":\"thread.detach\",\"p\":{\"thread\":\"t2\"}}");
        let o = run("row-reparent", "t2|t1", &sess).unwrap(); assert_eq!(o.cmds[0]["text"].as_str().unwrap(), "{\"id\":3,\"m\":\"thread.reparent\",\"p\":{\"thread\":\"t2\",\"parent\":\"t1\"}}");
        assert!(run("row-reparent", "t2", &sess).is_none() && run("row-reparent", "t2|t2", &sess).is_none() && run("row-reparent", "|t1", &sess).is_none(), "a move needs a thread and another parent");
    }
    // Add project: open, type, go in, add; the add sends project.add with the path and arms the want for the first thread; close clears
    // Clone from git: the tabs switch the field; Clone names the job and sends clone.start with the thread choice and /project's first message
    #[test] fn the_clone_actions_switch_mode_start_the_job_and_go_back() {
        let _parent = crate::commands::clone::test_parent(true);
        let run = |action: &str, value: &str, session: &Value| act(&Req { hub: "h", session, sel: "", action, value, title_of: &|_| String::new() }).unwrap();
        let sess = json!({"rid": 3, "drafts": {"@proj.open": "1"}, "info": {}});
        let d = run("proj-mode", "clone", &sess).session_patch["drafts"].clone(); assert_eq!((d["@proj.mode"].as_str(), d["@proj.text"].as_str()), (Some("clone"), Some("")));
        let d = run("proj-mode", "folder", &sess).session_patch["drafts"].clone(); assert_eq!((d["@proj.mode"].as_str(), d["@proj.text"].as_str()), (Some(""), Some("~/")));
        let d = run("proj-clone", "o/kit", &sess).session_patch["drafts"].clone(); assert_eq!((d["@proj.clone"].as_str(), d["@proj.mode"].as_str()), (Some("o/kit"), Some("clone")));
        assert!(d["@proj.text"].as_str().unwrap().ends_with("/kit"), "{d}");
        let s2 = json!({"rid": 3, "drafts": {"@proj.open": "1", "@proj.clone": "o/kit", "@proj.nothread": "1", "@proj.first": "go"}, "info": {}});
        let o = run("proj-clone-go", "o/kit\u{1f}/h/kit", &s2); let job = o.session_patch["drafts"]["@proj.job"].as_str().unwrap().to_string(); assert!(job.starts_with('c'));
        let sent: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(sent["m"], "clone.start"); assert_eq!(sent["p"], json!({"id": job, "repo": "o/kit", "dest": "/h/kit", "thread": false, "text": "go"}));
        let d = run("proj-clone-back", "", &s2).session_patch["drafts"].clone(); assert_eq!((d["@proj.clone"].as_str(), d["@proj.text"].as_str()), (Some(""), Some("o/kit")), "back to the repository step");
        assert_eq!(run("proj-clone-thread", "on", &s2).session_patch["drafts"]["@proj.nothread"], "");
        let o = run("proj-gh-signin", "", &s2); assert!(o.cmds[0]["text"].as_str().unwrap().contains("clone.signin"));
    }
    #[test] fn the_folder_picker_actions_set_the_text_and_add_sends_the_request() {
        let sess = json!({"rid": 3, "drafts": {}, "info": {"local.machine": "m", "local.generation": "g"}});
        let run = |action: &str, value: &str, session: &Value| act(&Req { hub: "h", session, sel: "", action, value, title_of: &|_| String::new() }).unwrap();
        let o = run("proj-exists", "/h/board", &sess); let d = &o.session_patch["drafts"];
        assert_eq!((d["@proj.open"].as_str(), d["@proj.text"].as_str()), (Some("1"), Some("/h/board"))); assert!(d["@proj.err"].as_str().unwrap().contains("Add existing"));
        let o = run("picker-open", "", &sess); assert_eq!((o.session_patch["drafts"]["@proj.open"].as_str(), o.session_patch["drafts"]["@proj.text"].as_str()), (Some("1"), Some("~/")));
        assert_eq!(run("picker-type", "~/pro", &sess).session_patch["drafts"]["@proj.text"], "~/pro");
        assert_eq!(run("proj-cd", "/home/x/proj", &sess).session_patch["drafts"]["@proj.text"], "/home/x/proj/");
        let o = run("proj-add", "/home/x/proj", &sess); assert_eq!(o.cmds.len(), 1);
        let sent: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap(); assert_eq!((sent["m"].as_str(), sent["p"]["path"].as_str()), (Some("project.add"), Some("/home/x/proj")));
        assert_eq!((o.session_patch["drafts"]["@proj.open"].as_str(), o.session_patch["drafts"]["@want.new"].as_str()), (Some(""), Some("3")));
        assert_eq!(serde_json::from_str::<Value>(run("proj-new", "/home/x/n", &sess).cmds[0]["text"].as_str().unwrap()).unwrap()["m"], "project.new");
        assert!(act(&Req { hub: "h", session: &sess, sel: "", action: "proj-add", value: "  ", title_of: &|_| String::new() }).is_none(), "no path, no request");
        assert_eq!(run("proj-close", "", &sess).session_patch["drafts"]["@proj.open"], "");
    }
    #[test] fn add_project_opens_where_the_last_one_was_added() {
        let run = |action: &str, value: &str, session: &Value| act(&Req { hub: "h", session, sel: "", action, value, title_of: &|_| String::new() }).unwrap();
        let sess = json!({"rid": 3, "drafts": {}, "info": {}});
        assert_eq!(run("proj-add", "/h/work/boards/a", &sess).session_patch["drafts"]["@proj.last"], "/h/work/boards/");
        assert_eq!(run("proj-new", "/h/work/boards/b/", &sess).session_patch["drafts"]["@proj.last"], "/h/work/boards/");
        assert_eq!(run("proj-add", "/a", &sess).session_patch["drafts"]["@proj.last"], "/");
        let home = crate::plat::dirs::home_or_empty();
        if !home.is_empty() { assert_eq!(parent_shown(&format!("{}/work/boards/a", home.trim_end_matches('/'))), "~/work/boards/", "under the home: the field's ~/ form"); }
        // open again: on that folder while it is there, else the home folder; closing keeps it
        let dir = crate::plat::tmp::dir("picker-last"); let last = format!("{}/", dir.to_string_lossy().trim_end_matches('/'));
        let with = json!({"rid": 3, "drafts": {"@proj.last": last}, "info": {}});
        assert_eq!(run("picker-open", "", &with).session_patch["drafts"]["@proj.text"].as_str(), Some(last.as_str()));
        assert_eq!(run("proj-mode", "folder", &with).session_patch["drafts"]["@proj.text"].as_str(), Some(last.as_str()));
        assert_eq!(run("proj-mode", "clone", &with).session_patch["drafts"]["@proj.text"], "");
        assert_eq!(run("picker-open", "", &sess).session_patch["drafts"]["@proj.text"], "~/");
        let gone = json!({"rid": 3, "drafts": {"@proj.last": "/h/no-such-folder-here/"}, "info": {}});
        assert_eq!(run("picker-open", "", &gone).session_patch["drafts"]["@proj.text"], "~/", "a folder that is gone: the home folder");
        assert!(run("proj-close", "", &with).session_patch["drafts"].get("@proj.last").is_none(), "closing keeps it");
        assert!(run("proj-clone-go", "o/kit\u{1f}/h/x/kit", &with).session_patch["drafts"].get("@proj.last").is_none(), "a clone does not move it");
    }
    // presenter answers each recorded action with this session change and these commands: same keys, same values, same requests
    #[test] fn every_recorded_row_action_is_answered_as_the_presenter_answers_it() {
        let fx: Value = serde_json::from_str(FIX).unwrap();
        let titles = fx["titles"].clone();
        let title_of = |t: &str| titles[t].as_str().unwrap_or("").to_string();
        let (mut mine, mut passed) = (0, 0);
        for s in fx["steps"].as_array().unwrap() {
            let (action, value) = (s["action"].as_str().unwrap(), s["value"].as_str().unwrap());
            let sel = s["target"]["id"].as_str().unwrap_or(""); let req = Req { hub: "h", session: &s["session_in"], sel, action, value, title_of: &title_of };
            let Some(o) = act(&req) else { passed += 1; assert!(matches!(action, "noop") || (action == "row-delete") || (action == "new-thread" && value.is_empty()), "{action} {value:?} fell through"); continue };
            mine += 1;
            let want = &s["session"]; let was = &s["session_in"];
            let got = merge(was, &o.session_patch);
            // The shared post-hook (Fab.sync / Dv.sync / Mpage.sync, the dispatcher's) may add `fab.look` requests after mine and set `@fab.at`; nothing else may differ.
            let want_cmds = s["cmds"].as_array().unwrap(); let mine_n = o.cmds.len();
            assert_eq!(&want_cmds[..mine_n], &o.cmds[..], "{action} {value:?}: cmds");
            let extra = &want_cmds[mine_n..];
            for c in extra { assert!(c["type"] == "send" && c["text"].as_str().unwrap().contains("\"m\":\"fab.look\""), "{action} {value:?}: unexpected extra command {c}") }
            for (k, x) in want["drafts"].as_object().unwrap() { if was["drafts"][k] != *x && k != "@fab.at" { assert_eq!(got["drafts"][k], *x, "{action} {value:?}: draft {k}") } }
            for (k, x) in o.session_patch["drafts"].as_object().unwrap() { assert_eq!(want["drafts"][k], *x, "{action} {value:?}: draft {k} set here but not so there") }
            assert_eq!(got["rid"].as_u64().unwrap() + extra.len() as u64, want["rid"].as_u64().unwrap(), "{action} {value:?}: rid");
            assert_eq!(o.next_target, if s["nextTarget"].is_null() { None } else { Some(s["nextTarget"].clone()) }, "{action} {value:?}: nextTarget");
            passed += 1;
        }
        assert!(mine >= 33, "{mine} actions of the recorded ones are served here"); assert_eq!(passed, fx["steps"].as_array().unwrap().len());
    }
    // Ui.row_delete / Ui.delete
    #[test] fn delete_asks_first_and_the_same_press_again_deletes_with_a_hubs_qualified_id_too() {
        let t = |_: &str| String::new();
        let step = |sess: &Value, sel: &str, action: &str, value: &str| { let o = act(&Req { hub: "h", session: sess, sel, action, value, title_of: &t }).unwrap(); (merge(sess, &o.session_patch), o) };
        let s0 = json!({"sel":"","rid":3,"drafts":{"@menu":"","@del":""},"info":{}});
        let q = "http://127.0.0.1:3834|t3";
        let (s1, o1) = step(&s0, "", "row-delete", q); assert_eq!(s1["drafts"]["@del"], q); assert!(o1.cmds.is_empty() && o1.next_target.is_none());
        let (s2, o2) = step(&s1, "", "row-delete", q);
        assert_eq!(o2.cmds, vec![json!({"type":"send","hub":"http://127.0.0.1:3834","text":"{\"id\":3,\"m\":\"thread.delete\",\"p\":{\"thread\":\"t3\"}}"})]); assert_eq!(s2["drafts"]["@del"], ""); assert_eq!(s2["rid"], 4); assert!(o2.next_target.is_none(), "not the selected thread: the selection stays");
        // another thread's press in between disarms nothing here but re-arms: only the identical value deletes
        let (s3, o3) = step(&s1, "", "row-delete", "http://127.0.0.1:3834|t4"); assert!(o3.cmds.is_empty()); assert_eq!(s3["drafts"]["@del"], "http://127.0.0.1:3834|t4");
        // the selected thread: deleting goes back to the start
        let (s4, _) = step(&s0, "t3", "row-delete", "t3"); let (s5, o5) = step(&s4, "t3", "row-delete", "t3");
        assert_eq!(o5.session_patch["sel"], ""); assert_eq!(o5.next_target, Some(json!({"kind":"recent","id":""}))); assert_eq!(s5["sel"], ""); assert_eq!(o5.cmds.len(), 1);
        // the header's delete arms with the selected thread and deletes on the second press; delete-no disarms
        let (h1, ho1) = step(&s0, "t3", "delete", ""); assert_eq!(h1["drafts"]["@del"], "t3"); assert!(ho1.cmds.is_empty());
        let (_, ho2) = step(&h1, "t3", "delete", ""); assert!(ho2.cmds[0]["text"].as_str().unwrap().contains("thread.delete")); assert_eq!(ho2.next_target, Some(json!({"kind":"recent","id":""})));
        let (n1, _) = step(&h1, "t3", "delete-no", ""); assert_eq!(n1["drafts"]["@del"], "");
        // nothing selected: the header's delete arms nothing and never deletes
        let (_, none) = step(&s0, "", "delete", ""); assert!(none.cmds.is_empty());
        // a row's other buttons take a qualified id too
        let (_, p) = step(&s0, "", "row-pin", q); assert_eq!(p.cmds[0]["hub"], "http://127.0.0.1:3834"); assert!(p.cmds[0]["text"].as_str().unwrap().contains("\"thread\":\"t3\""));
    }
    #[test] fn a_rename_without_a_title_or_a_thread_sends_nothing_and_an_artifact_is_not_mine() {
        let s = json!({"sel":"","rid":4,"drafts":{"@ren":"t1","@f.title":"  ","@ren.kind":"thread"},"info":{}}); let t = |_: &str| String::new();
        let o = act(&Req { hub: "h", session: &s, sel: "", action: "rename-save", value: "", title_of: &t }).unwrap(); assert!(o.cmds.is_empty()); assert!(o.session_patch.get("rid").is_none());
        let s2 = json!({"sel":"","rid":4,"drafts":{"@ren":"a","@f.title":"x","@ren.kind":"artifact"},"info":{}});
        assert!(act(&Req { hub: "h", session: &s2, sel: "", action: "rename-save", value: "", title_of: &t }).is_none());
        assert!(act(&Req { hub: "h", session: &s, sel: "", action: "row-snooze", value: "t1", title_of: &t }).is_none(), "a snooze without its span is not mine");
        let o = act(&Req { hub: "h", session: &json!({"sel":"","rid":4,"drafts":{},"info":{"local.machine":"m","local.generation":"7"}}), sel: "", action: "new-thread", value: "p1", title_of: &t }).unwrap();
        assert_eq!(o.session_patch["drafts"]["@want.new.at"], "m|7"); assert_eq!(o.session_patch["drafts"]["@want.new"], "4");
    }
    /// New subthread (`<parent>|<project>`) arms the same selection as New thread and asks for the thread under its parent.
    #[test] fn a_new_subthread_is_made_under_its_parent_and_selected_as_a_new_thread_is() {
        let t = |_: &str| String::new();
        let o = act(&Req { hub: "h", session: &json!({"sel":"t1","rid":4,"drafts":{"@menu":"x"},"info":{"local.machine":"m","local.generation":"7"}}), sel: "t1", action: "thread-child", value: "t1|p1", title_of: &t }).unwrap();
        let d = &o.session_patch["drafts"]; assert_eq!((d["@want.new"].as_str(), d["@want.new.at"].as_str(), d["@menu"].as_str()), (Some("4"), Some("m|7"), Some("")));
        let sent: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!((sent["m"].as_str(), sent["p"]["project"].as_str(), sent["p"]["parent"].as_str()), (Some("thread.create"), Some("p1"), Some("t1")));
        assert!(act(&Req { hub: "h", session: &json!({"sel":"","rid":4,"drafts":{},"info":{}}), sel: "", action: "thread-child", value: "t1", title_of: &t }).is_none(), "no project: nothing made");
    }
    /// No pick of machine X becomes a create on machine Y: a target on another machine than the one picked is refused (the window keeps the text).
    #[test] fn a_new_thread_on_another_machine_than_the_one_picked_is_refused() {
        let t = |_: &str| String::new();
        let o = act(&Req { hub: "h", session: &json!({"sel":"","rid":4,"drafts":{},"info":{}}), sel: "", action: "new-thread", value: "p1\u{1f}L~p9", title_of: &t }).unwrap();
        assert!(o.cmds.iter().all(|c| c["type"] != "send"), "nothing is made"); assert!(o.cmds.iter().any(|c| c["type"] == "say" && c["of"] == "new-thread"));
        let o = act(&Req { hub: "h", session: &json!({"sel":"","rid":4,"drafts":{},"info":{}}), sel: "", action: "new-thread", value: "L~p9\u{1f}L~p9", title_of: &t }).unwrap();
        let sent: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap(); assert_eq!(sent["p"]["project"], "L~p9");
        assert!(same_machine("p1", "p2") && same_machine("L~a", "L~b") && !same_machine("p1", "L~p1") && !same_machine("L~a", "M~a"));
    }
    /// The composer's machine picker: run-on keeps the choice for that project; the next new thread there starts on the machine chosen.
    #[test] fn run_on_sends_the_next_new_thread_to_the_machine_chosen() {
        let t = |_: &str| String::new();
        let o = act(&Req { hub: "h", session: &json!({"sel":"","rid":4,"drafts":{},"info":{}}), sel: "", action: "run-on", value: "p1|L~p9", title_of: &t }).unwrap();
        assert_eq!(o.session_patch["drafts"]["@runon.p1"], "L~p9");
        let o = act(&Req { hub: "h", session: &json!({"sel":"","rid":4,"drafts":{"@runon.p1":"L~p9"},"info":{}}), sel: "", action: "new-thread", value: "p1", title_of: &t }).unwrap();
        let sent: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap(); assert_eq!((sent["m"].as_str(), sent["p"]["project"].as_str()), (Some("thread.create"), Some("L~p9")));
        // Clone it here opens the folder picker on ~/Documents/<repo> to confirm it
        let _parent = crate::commands::clone::test_parent(true); // the default folder: no other test's clone has set the folder used last
        // act() reads the machine's real home: ~/Documents/<repo> where it has a Documents folder, else ~/<repo>; a Board already there takes the next name
        let home = crate::plat::dirs::home_or_empty(); let parent = if std::path::Path::new(&home).join("Documents").is_dir() { format!("{home}/Documents") } else { home.clone() };
        let docs_board = crate::commands::clone::tilde(&crate::commands::clone::default_dest(&parent, &crate::commands::clone::parse("github.com/o/Board").unwrap(), &home).to_string_lossy(), &home);
        assert!(docs_board.ends_with("/Board") || docs_board.contains("/Board-"), "{docs_board}");
        let o = act(&Req { hub: "h", session: &json!({"sel":"","rid":4,"drafts":{},"info":{}}), sel: "", action: "proj-clone", value: "github.com/o/Board", title_of: &t }).unwrap();
        assert_eq!((o.session_patch["drafts"]["@proj.open"].as_str(), o.session_patch["drafts"]["@proj.text"].as_str(), o.session_patch["drafts"]["@proj.clone"].as_str()), (Some("1"), Some(docs_board.as_str()), Some("github.com/o/Board")));
        assert!(o.cmds.is_empty(), "nothing is cloned before the folder is confirmed");
    }
}
