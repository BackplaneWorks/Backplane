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

/// A new thread on another machine has a name of its own (commands/plan.rs `create`), so asked twice on the way it is one thread.
fn named_there(project: &str, p: &mut Value) { if crate::net::far::is(project) { p["clientKey"] = json!(hex::encode(crate::net::pairing::urandom(16))); } }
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
            let mut p = json!({"project": project, "title": "New thread", "parent": parent});
            named_there(project, &mut p); a.rpc("thread.create", p);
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
            let mut p = json!({"project": v, "title": "New thread"});
            named_there(v, &mut p); a.rpc("thread.create", p);
        }
        // Add project: the folder picker (present/picker.rs draws it from `@proj.open`, `@proj.text`). Typing and going into a folder set the text;
        // Add and Create send the request that makes the project (and its first thread, which the reply selects: Made.want).
        // a clone still running when the dialog was closed: it opens on that clone again
        "picker-open" | "picker-move" => {
            let running = crate::commands::clone::job(draft(r.session, "@proj.job")).map_or(false, |j| j.state == crate::commands::clone::State::Running);
            a.set("@proj.move", if r.action == "picker-move" { v } else { "" });
            a.set("@proj.open", "1"); a.set("@menu", "");
            if !running || r.action == "picker-move" { a.set("@proj.text", &picker_start(r.session)); a.set("@proj.err", ""); a.set("@proj.clone", ""); a.set("@proj.mode", ""); if !running { a.set("@proj.job", ""); } a.set("@proj.signin", ""); a.set("@proj.first", ""); }
        }
        // /project on a folder that holds something (its reply's `exists`): the dialog opens on that folder, its Add row adding it as it is, the reason above it
        "proj-exists" if !v.is_empty() => { a.set("@proj.open", "1"); a.set("@proj.text", v.trim_end_matches('/')); a.set("@proj.err", &crate::commands::fs::not_empty(v)); a.set("@proj.clone", ""); a.set("@menu", "") }
        "picker-type" => { a.set("@proj.text", v); a.set("@proj.err", "") }
        "proj-cd" => { let t = if v.ends_with('/') { v.to_string() } else { format!("{v}/") }; a.set("@proj.text", &t); a.set("@proj.err", "") }
        // closed while a clone runs: the clone goes on (Add project opens on it again); `@proj.job` is kept for that
        "proj-close" => {
            a.set("@proj.move", "");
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
#[cfg(test)]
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
    #[test] fn a_new_thread_on_another_machine_is_named_by_the_press() {
        let t = |_: &str| String::new(); let s0 = json!({"sel":"","rid":3,"drafts":{},"info":{}});
        let press = |v: &str| -> Value { let o = act(&Req { hub: "h", session: &s0, sel: "", action: "new-thread", value: v, title_of: &t }).unwrap(); serde_json::from_str::<Value>(o.cmds[0]["text"].as_str().unwrap()).unwrap()["p"].clone() };
        assert_eq!(press("p1"), json!({"project":"p1","title":"New thread"}), "here: as ever");
        let (a, b) = (press("pl~p1"), press("pl~p1"));
        for p in [&a, &b] { let k = p["clientKey"].as_str().unwrap(); assert!(k.len() == 32 && k.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)), "{k}"); }
        assert_ne!(a["clientKey"], b["clientKey"], "two presses are two threads");
        let child = |v: &str| -> Value { let o = act(&Req { hub: "h", session: &s0, sel: "", action: "thread-child", value: v, title_of: &t }).unwrap(); serde_json::from_str::<Value>(o.cmds[0]["text"].as_str().unwrap()).unwrap()["p"].clone() };
        assert_eq!(child("t1|p1"), json!({"project":"p1","title":"New thread","parent":"t1"})); assert_eq!(child("pl~t1|pl~p1")["clientKey"].as_str().map(str::len), Some(32), "a subthread too");
    }
}
