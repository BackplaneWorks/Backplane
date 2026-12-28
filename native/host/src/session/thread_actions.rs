//! The thread screen's own buttons, each `Ui.act` case as a pure function of the request's session: `answer`, `interrupt`, `copy`, `panel`, `dismiss`, `fork`,
//! `diff`, `git`, `term-toggle` and the phones' `find-open`. Each is None for what it does not own; the answer carries the session patch and the commands, and whether the shared
//! post-hook's `Fab.sync` tail follows (`look`). `Menu.after` (a non-menu action shuts an open menu unless it is the armed Delete's second press) is applied here for all of them.
//! `syncs_pending` is the other half of the post-hook: `Mpage.sync` / `Dv.sync` / `Fv.sync` add commands for the viewer on show, which are not ported: the dispatcher answers None then.
use super::dispatch::Facts;
use serde_json::{json, Value};

pub struct Out { pub session_patch: Value, pub cmds: Vec<Value>, pub look: bool }

fn s<'a>(v: &'a Value, k: &str) -> &'a str { v[k].as_str().unwrap_or("") }
fn draft<'a>(session: &'a Value, k: &str) -> &'a str { s(&session["drafts"], k) }
fn info<'a>(session: &'a Value, k: &str) -> &'a str { s(&session["info"], k) }


/// Mpage.sync (the page on show asks for its parts when the thread or view.n moved from "@mech.at") and Dv.sync (an open Diff follows the thread's changes) have something
/// to add for this session: the dispatcher cannot produce it. A thread of another machine has none here: its requests go to that machine (net/rpc.rs), and its viewers
/// are drawn there (net/farview.rs), so its composer, buttons and rows are answered like this machine's.
pub fn syncs_pending(session: &Value) -> bool {
    let sel = s(session, "sel");
    if sel.is_empty() { return false }
    if sel.contains('~') { return false }
    let kind = info(session, &format!("view.kind:{sel}"));
    let mech = kind == "mech" || (kind == "3d" && crate::files::fm::is_cad(info(session, &format!("view.path:{sel}"))));
    if mech && format!("{sel}#{}", info(session, &format!("view.n:{sel}"))) != draft(session, "@mech.at") { return true }
    session["panel"].as_bool().unwrap_or(false) && kind == "diff"
}

/// Hist.family: a version's or a comparison's live file ("git\t<gitdir>\t<commit>\t<len top>\t<top>/<rel>": the fifth tab field; "diff\n<old>\n<new>": the new one's), else the path.
fn family(p: &str) -> String {
    fn abs(p: &str) -> String { if p.starts_with("git\t") { p.split('\t').nth(4).unwrap_or("").to_string() } else { p.to_string() } }
    if p.starts_with("diff\n") { abs(p.split('\n').nth(2).unwrap_or("")) } else { abs(p) }
}

struct B<'a> { hub: &'a str, session: &'a Value, rid: u64, drafts: serde_json::Map<String, Value>, info: serde_json::Map<String, Value>, patch: serde_json::Map<String, Value>, cmds: Vec<Value> }
impl<'a> B<'a> {
    fn new(hub: &'a str, session: &'a Value) -> B<'a> { B { hub, session, rid: session["rid"].as_u64().unwrap_or(1), drafts: Default::default(), info: Default::default(), patch: Default::default(), cmds: vec![] } }
    fn rpc(&mut self, m: &str, p: Value) {
        let text = json!({"id": self.rid, "m": m, "p": p}).to_string();
        self.cmds.push(json!({"type": "send", "hub": self.hub, "text": text})); self.rid += 1;
    }
    fn out(mut self, look: bool) -> Out {
        // Menu.after: an open menu shuts after any action that does not keep it (the armed Delete's second press does, and no action here is one)
        if !draft(self.session, "@menu").is_empty() { self.drafts.insert("@menu".into(), json!("")); }
        if self.rid != self.session["rid"].as_u64().unwrap_or(1) { self.patch.insert("rid".into(), json!(self.rid)); }
        if !self.drafts.is_empty() { self.patch.insert("drafts".into(), Value::Object(self.drafts)); }
        if !self.info.is_empty() { self.patch.insert("info".into(), Value::Object(self.info)); }
        Out { session_patch: Value::Object(self.patch), cmds: self.cmds, look }
    }
}

/// The picker's four (model, effort, speed, provider) act on a thread the facts know, this machine's or, over that machine's mirror, a linked machine's.
fn picks<F: Facts>(f: &F, sel: &str) -> bool { !sel.is_empty() && !sel.starts_with('@') && crate::session::select::Facts::thread_exists(f, sel) }

/// The word on a button of the budget and quota prompts and of the usage popover (agents/budget.rs, agents/quota.rs) -> the request it is and that
/// request's own word. The window sends the request itself; the phones and the web client send the button's word as it is (data/ext.rs).
pub fn pause_word(word: &str) -> Option<(&'static str, &'static str)> {
    Some(match word {
        "budget-raise" => ("thread.budget", "raise"),
        "budget-unlimited" => ("thread.budget", "unlimited"),
        "budget-default" => ("thread.budget", "default"),
        "budget-stop" => ("thread.budget", "stop"),
        "quota-continue" => ("thread.quota", "continue"),
        "quota-default" => ("thread.quota", "default"),
        "quota-stop" => ("thread.quota", "stop"),
        _ => return None,
    })
}

pub fn act<F: Facts>(f: &F, hub: &str, session: &Value, sel: &str, action: &str, value: &str) -> Option<Out> {
    let mut b = B::new(hub, session);
    match action {
        // Ui.answer: "id|answer…" -> ask.answer {id, answer}; no value, no params
        "answer" => {
            let mut parts = value.split('|');
            let id = parts.next().unwrap_or("");
            let p = if value.is_empty() { json!({}) } else { json!({"id": id, "answer": parts.collect::<Vec<_>>().join("|")}) };
            b.rpc("ask.answer", p);
        }
        // Upload.start: a file about to upload is named in `@att.up:<thread>`; one over the cap shows the refusal instead
        "attach-up" => {
            if sel.is_empty() { return None }
            let v: Value = serde_json::from_str(value).unwrap_or(Value::Null);
            let (name, size) = (v["name"].as_str().filter(|n| !n.is_empty()).unwrap_or("file"), v["size"].as_u64().unwrap_or(0));
            let cap = f.attach_cap();
            if size > cap { b.patch.insert("error".into(), json!(crate::files::attach::failure(sel, "upload.cap", &(cap / 1048576).to_string())["text"])); }
            else { b.drafts.insert(format!("@att.up:{sel}"), json!(name)); }
        }
        // Upload.end: the hub's answer to the POST /attach; the path joins the thread's attachments (once), or the failure shows
        "attach-end" => {
            let v: Value = serde_json::from_str(value).ok().filter(Value::is_object).unwrap_or_else(|| crate::files::attach::failure(sel, "upload.failed", ""));
            let thread = v["thread"].as_str().unwrap_or("").rsplit('|').next().unwrap_or("").to_string();
            if thread.is_empty() || thread.starts_with('@') { return None }
            b.drafts.insert(format!("@att.up:{thread}"), json!(""));
            match v["attached"].as_str().filter(|p| !p.is_empty()) {
                Some(path) => {
                    let mut ps: Vec<String> = super::composer::att_paths(draft(session, &format!("@att:{thread}"))).into_iter().filter(|x| x != path).collect();
                    ps.push(path.to_string());
                    b.drafts.insert(format!("@att:{thread}"), json!(ps.join("\n")));
                }
                None if v["upload"].as_bool().unwrap_or(false) => { b.patch.insert("error".into(), json!(v["text"].as_str().unwrap_or("the upload failed"))); }
                None => {}
            }
        }
        // Att.drop: Remove on a chip
        "detach" => {
            if sel.is_empty() { return None }
            let ps: Vec<String> = super::composer::att_paths(draft(session, &format!("@att:{sel}"))).into_iter().filter(|x| x != value).collect();
            b.drafts.insert(format!("@att:{sel}"), json!(ps.join("\n")));
        }
        // ThreadTree.dispatch "thread-tree": a row's children opened or shut, kept as the setting `thread.tree.<id>` ("1"/"0"); value `<id>|1` opens, `<id>|0` shuts
        "thread-tree" => {
            let (id, open) = value.rsplit_once('|').unwrap_or((value, "1"));
            let id = id.rsplit('|').next().unwrap_or(id);
            if id.is_empty() || id.starts_with('@') || !matches!(open, "0" | "1") { return None }
            b.rpc("setting.set", json!({"key": format!("thread.tree.{id}"), "value": open}));
        }
        // `value`: the thread Stop was drawn for. That one stops, also when the view shows another by now; one this hub does not have (another hub's:
        // the window moved here meanwhile) stops nothing. Empty from an older window: the thread on show.
        "interrupt" => {
            let id = if value.is_empty() { sel } else { value.rsplit('|').next().unwrap_or(value) };
            if id.is_empty() || !(id == sel || f.thread_exists(id)) { return None }
            b.rpc("turn.interrupt", json!({"thread": id}))
        }
        // the buttons of the budget and quota prompts and of the usage popover (`pause_word`)
        a if pause_word(a).is_some() => {
            if sel.is_empty() { return None }
            let (m, word) = pause_word(a)?;
            let mut p = json!({"thread": sel, "action": word});
            if m == "thread.budget" { p["value"] = json!(if word == "raise" { value } else { "" }) }
            b.rpc(m, p);
        }
        "copy" => {}
        // Ui.toggle_panel: opened or shut by hand (the hub's own view leaves it alone now); shut forgets the Mech parts asked for
        "panel" => {
            let open = session["panel"].as_bool().unwrap_or(false);
            b.patch.insert("panel".into(), json!(!open));
            b.drafts.insert("@revert".into(), json!(""));
            if open { b.drafts.insert("@mech.at".into(), json!("")); }
            b.info.insert(format!("panel.hand:{sel}"), json!("1"));
        }
        // Ui.dismiss: the error line goes
        "dismiss" => { b.patch.insert("error".into(), json!("")); }
        // Dv.ask: Diff asked for by hand
        "diff" => {
            if sel.is_empty() { return None }
            // Diff pressed while Diff is on show closes it: the hub decides, the button only says "diff"
            if super::pages::diff_on(session, sel) {
                b.patch.insert("panel".into(), json!(false));
                b.info.insert(format!("panel:{sel}"), json!(""));
                b.drafts.insert("@revert".into(), json!(""));
                b.info.insert(format!("panel.hand:{sel}"), json!("1"));
                return Some(b.out(true));
            }
            b.info.insert(format!("diff.auto:{sel}"), json!(""));
            b.rpc("git.diff", json!({"thread": sel, "from": 0, "to": -1}));
        }
        "git" => { if sel.is_empty() { return None } b.rpc("git.act", json!({"thread": sel, "action": value})) }
        // Ui.term_toggle: shut (the composer gets the keyboard) or open (term.open with the size it has room for)
        "term-toggle" => {
            if sel.is_empty() { return None }
            if session["open"]["term"].as_bool().unwrap_or(false) {
                b.patch.insert("open".into(), json!({"term": false}));
                b.cmds.push(json!({"type": "focus", "id": "composer"}));
            } else {
                // Term.size.k: two parts each read on their own (a part that is not a number is 100 / 24); fewer than two parts is 100x24
                let parts: Vec<&str> = value.split('x').collect();
                let (c, r) = if parts.len() >= 2 { (parts[0].parse::<u32>().unwrap_or(100), parts[1].parse::<u32>().unwrap_or(24)) } else { (100, 24) };
                b.patch.insert("open".into(), json!({"term": true}));
                b.rpc("term.open", json!({"thread": sel, "cols": c.max(20), "rows": r.max(5)}));
                b.cmds.push(json!({"type": "focus", "id": "term"}));
            }
        }
        // the picker under the composer (any thread the facts know: a linked machine's `<link>~<id>` is kept, its hub's router sends it there, net/far.rs METHODS):
        // a model within the provider (Ui.model: thread.modes), a reasoning effort or, for a "@provider" chip, another agent (Ui.effort.set)
        "model" => {
            if !picks(f, sel) { return None }
            b.rpc("thread.modes", json!({"thread": sel, "model": value}));
        }
        "effort" => {
            if !picks(f, sel) { return None }
            match value.strip_prefix('@') {
                Some(provider) => b.rpc("thread.provider", json!({"thread": sel, "provider": provider})),
                None => b.rpc("thread.effort", json!({"thread": sel, "effort": value})),
            }
        }
        // the speed dial: Normal (""), Fast or UltraFast
        "speed" => {
            if !picks(f, sel) { return None }
            b.rpc("thread.speed", json!({"thread": sel, "speed": value}));
        }
        // the desktop picker's cursor put on another agent (ModelPick.plan): one switch carrying `<provider>\u{1f}<model>`, then `\u{1f}<effort>` when the effort changed too; between turns the hub takes all of it or none
        "provider" => {
            if !picks(f, sel) { return None }
            let mut p = value.split('\u{1f}');
            let provider = p.next().unwrap_or(""); if provider.is_empty() { return None }
            let mut q = json!({"thread": sel, "provider": provider, "model": p.next().unwrap_or("")});
            if let Some(e) = p.next() { q["effort"] = json!(e) }
            b.rpc("thread.provider", q);
        }
        // Ui.fork.with: the next request makes a thread; the viewer on show is recorded for it (Viewer.record)
        // the thread's panel: a lock's Release and Cancel, a job's Stop
        "lock-release" | "lock-cancel" | "work-cancel" | "task-stop" => {
            if sel.is_empty() || value.is_empty() { return None }
            match action { "lock-release" => b.rpc("lock.release", json!({"thread": sel, "name": value})), "lock-cancel" => b.rpc("lock.cancel", json!({"thread": sel, "name": value})), "task-stop" => b.rpc("task.stop", json!({"thread": sel, "id": value})), _ => b.rpc("work.cancel", json!({"thread": sel, "id": value})) };
        }
        "fork" => {
            let th = if value.is_empty() { sel } else { value };
            if th.is_empty() || th.starts_with("http") || th.contains('~') || th.starts_with("project-home-") || th.starts_with('@') || !crate::session::select::Facts::thread_exists(f, th) { return None }
            let open = if th == sel { if session["panel"].as_bool().unwrap_or(false) { "1" } else { "" } } else { info(session, &format!("panel:{th}")) };
            let live = |k: &str| family(info(session, &format!("{k}:{th}")));
            let record = json!({"open": open, "thread": th, "root": f.root_of(th), "kind": info(session, &format!("view.kind:{th}")),
                "path": live("view.path"), "design": live("view.design"), "tree": live("view.tree"), "drawingSheet": live("view.sheet"),
                "sheet": draft(session, &format!("@sch:{th}")), "split": draft(session, &format!("@split.sheet:{th}"))}).to_string();
            b.drafts.insert("@want.viewer".into(), json!(record));
            b.drafts.insert("@want.new".into(), json!(b.rid.to_string()));
            b.drafts.insert("@want.new.at".into(), json!(format!("{}|{}", info(session, "local.machine"), info(session, "local.generation"))));
            b.rpc("thread.fork", json!({"thread": th}));
        }
        // Fab.buy.start: Buy it: the hub makes the buy thread and this client goes to it (nothing while a new thread is already on its way)
        "fab-buy" => {
            if sel.is_empty() || sel.contains('~') || sel.starts_with("project-home-") || !crate::session::select::Facts::thread_exists(f, sel) { return None }
            if draft(session, "@want.new").is_empty() {
                b.drafts.insert("@want.new".into(), json!(b.rid.to_string()));
                b.drafts.insert("@want.new.at".into(), json!(format!("{}|{}", info(session, "local.machine"), info(session, "local.generation"))));
                b.rpc("order.buy", json!({"thread": sel}));
            }
        }
        "order-cancel" => {
            if sel.is_empty() || sel.contains('~') || !crate::session::select::Facts::thread_exists(f, sel) { return None }
            b.rpc("order.cancel", json!({"thread": sel}));
        }
        // the phones' thread search / file picker: the palette opens (files also asks for the thread's files, through the table)
        "find-open" => {
            if value != "search" && value != "files" { return None }
            b.drafts.insert("@palette".into(), json!("")); b.drafts.insert("@palette.i".into(), json!("0")); b.drafts.insert("@palette.mode".into(), json!(value));
            b.patch.insert("open".into(), json!({"palette": true}));
            if value == "files" {
                if sel.is_empty() { return None }
                b.rpc("files.list", json!({"thread": sel}));
                return Some(b.out(true));
            }
            return Some(b.out(false)); // search: Act{Palette.open, Nil}, no post-hook
        }
        _ => return None,
    }
    Some(b.out(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{composer, select};
    struct F;
    impl composer::Facts for F { fn bot_thread(&self, _: &str) -> bool { false } }
    impl select::Facts for F {
        fn thread_exists(&self, id: &str) -> bool { id.starts_with('t') } fn turn_name(&self, _: &str) -> String { "idle".into() }
        fn order_enabled(&self) -> bool { true } fn estimates_on(&self) -> bool { true }
    }
    impl Facts for F { fn title_of(&self, _: &str) -> String { String::new() } fn root_of(&self, _: &str) -> String { "/w/r".into() } }

    fn merged(s: &Value, o: Out) -> Value { let mut s = s.clone(); crate::session::patch::merge(&mut s, &o.session_patch); s }
    #[test] fn a_pasted_picture_uploads_attaches_sends_and_detaches() {
        let s0 = json!({"sel": "t1", "rid": 3, "drafts": {"t1": "look"}, "info": {}});
        let s1 = merged(&s0, act(&F, "h", &s0, "t1", "attach-up", r#"{"name":"pasted-1.png","size":10}"#).unwrap());
        assert_eq!(s1["drafts"]["@att.up:t1"], "pasted-1.png");
        let s2 = merged(&s1, act(&F, "h", &s1, "t1", "attach-end", r#"{"attached":"/a/t1/k9-pasted-1.png","thread":"t1"}"#).unwrap());
        assert_eq!((s2["drafts"]["@att.up:t1"].as_str(), s2["drafts"]["@att:t1"].as_str()), (Some(""), Some("/a/t1/k9-pasted-1.png")));
        let cx = composer::SendCtx { hub: "h", cid: "c", now_s: 1, bot_thread: false, bot: None, binding: None };
        let sent = composer::send(&cx, &s2).unwrap();
        assert!(sent.cmds[1]["text"].as_str().unwrap().contains(r"look\n\n[attachment: /a/t1/k9-pasted-1.png]"), "{:?}", sent.cmds[1]);
        let s3 = merged(&s2, act(&F, "h", &s2, "t1", "detach", "/a/t1/k9-pasted-1.png").unwrap());
        assert_eq!(s3["drafts"]["@att:t1"], "");
        let s4 = merged(&s0, act(&F, "h", &s0, "t1", "attach-end", r#"{"thread":"t1","upload":true,"text":"the upload failed","uiError":"upload.failed"}"#).unwrap());
        assert_eq!(s4["error"], "the upload failed");
        let over = act(&F, "h", &s0, "t1", "attach-up", &format!(r#"{{"name":"b","size":{}}}"#, 600u64 << 20)).unwrap();
        assert!(over.session_patch["error"].as_str().unwrap().contains("512 MB"));
    }    

    /// A linked machine's thread (`<link>~<id>`, known to the facts over its mirror): the picker's four requests name it as it is, and the far router takes each
    /// (allowed, its link read from `thread`, the id made that machine's own on the way); one the facts do not know, and a "@" page, still get nothing.
    #[test] fn the_picker_acts_on_a_linked_machines_thread() {
        const FAR: &str = "lap~t1700000002-3";
        struct Far;
        impl composer::Facts for Far { fn bot_thread(&self, _: &str) -> bool { false } }
        impl select::Facts for Far {
            fn thread_exists(&self, id: &str) -> bool { id == FAR } fn turn_name(&self, _: &str) -> String { "idle".into() }
            fn order_enabled(&self) -> bool { true } fn estimates_on(&self) -> bool { true }
        }
        impl Facts for Far { fn title_of(&self, _: &str) -> String { String::new() } fn root_of(&self, _: &str) -> String { String::new() } }
        let s = json!({"sel": FAR, "rid": 5, "drafts": {}, "info": {}, "open": {}});
        for (a, v, m) in [("model", "opus", "thread.modes"), ("effort", "high", "thread.effort"), ("effort", "@codex", "thread.provider"), ("speed", "fast", "thread.speed"), ("provider", "codex\u{1f}gpt-6", "thread.provider")] {
            let o = act(&Far, "h", &s, FAR, a, v).unwrap_or_else(|| panic!("{a} {v}: refused"));
            let req: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!((req["m"].as_str(), req["p"]["thread"].as_str()), (Some(m), Some(FAR)), "{a} {v}");
            assert!(crate::net::far::may(m), "{m}: the far router takes it");
            assert_eq!(crate::net::far::params_link(&req["p"]), "lap");
            assert_eq!(crate::net::far::params_local(&req["p"], "lap")["thread"], json!("t1700000002-3"));
        }
        assert!(act(&Far, "h", &s, "other~t1", "model", "opus").is_none(), "a thread no mirror holds");
        for (sel, value) in [(FAR, FAR), (FAR, ""), ("t9", FAR)] {
            let o = act(&Far, "h", &s, sel, "interrupt", value).unwrap_or_else(|| panic!("Stop {sel} {value}: refused"));
            let req: Value = serde_json::from_str(o.cmds[0]["text"].as_str().unwrap()).unwrap();
            assert_eq!((req["m"].as_str(), req["p"]["thread"].as_str()), (Some("turn.interrupt"), Some(FAR)));
        }
        assert!(act(&Far, "h", &s, FAR, "interrupt", "other~t1").is_none(), "Stop in a thread no mirror holds");
        assert!(act(&Far, "h", &s, "@lap~x", "model", "opus").is_none());
    }
}
