//! core/far, the pure part: threads that live on a linked machine. A thing there is named here by the link
//! and its id there ("<link>~<id>"), so nothing can be mistaken for a local one. The owning hub pushes each shared
//! change as its own log numbers it (`Item`), a mirror takes a batch only when it follows what it has and only the
//! items it lacks (`take`), so a batch that comes twice, late or out of order is harmless. Laws `far_*`.
use serde_json::{json, Map, Value};

// ----- ids -----
/// A thing on the machine a link reaches, named here.
pub fn id(link: &str, id: &str) -> String { format!("{link}~{id}") }
/// The same, keeping "" (no project, no parent) as it is.
pub fn opt(link: &str, i: &str) -> String { if i.is_empty() { String::new() } else { id(link, i) } }
/// Whether an id names a thing elsewhere (local ids never hold a "~").
pub fn is(i: &str) -> bool { i.contains('~') }
/// The link an id elsewhere lives behind.
pub fn link(i: &str) -> String { let p: Vec<&str> = i.split('~').collect(); if p.len() >= 2 { p[0].to_string() } else { String::new() } }
/// Its id on its own machine (an id here is itself).
pub fn local(i: &str) -> String { match i.split_once('~') { Some((_, rest)) => rest.to_string(), None => i.to_string() } }

/// M.Link.from: the thread a message came from ("" for the user's own): the second ':' field when the first is
/// "t" and a third follows.
pub fn link_from(msg: &str) -> String {
    let Some(rest) = msg.strip_prefix("t:") else { return String::new() };
    rest.split_once(':').map(|(f, _)| f.to_string()).unwrap_or_default()
}
/// M.Link.id
pub fn link_id(from: &str, n: &str) -> String { format!("t:{from}:{n}") }

/// The thread that sent a message from another thread, as a machine that mirrors it names it: one of that
/// machine's own ("<link>~<id>" there, the link being this one) is its own again, one of the owner's is named
/// through the link.
pub fn sender(l: &str, from: &str) -> String { if is(from) { if link(from) == l { local(from) } else { from.to_string() } } else { id(l, from) } }
/// A message id as the mirror names it ("t:<from>:<n>" with the sender renamed; other ids are kept).
pub fn sent(l: &str, msg: &str) -> String {
    let from = link_from(msg);
    if from.is_empty() { return msg.to_string() }
    link_id(&sender(l, &from), &msg.chars().skip(3 + from.chars().count()).collect::<String>())
}
/// Mail addresses retain their kind while the object id follows `sender`.
pub fn address(l: &str, from: &str) -> String {
    if let Some(r) = from.strip_prefix("thread:") { format!("thread:{}", sender(l, r)) }
    else if let Some(r) = from.strip_prefix("bot:") { format!("bot:{}", sender(l, r)) } else { from.to_string() }
}

/// A room's members (one a line) as the mirror names them: a bot of the owner's is `<link>~<bot>`, a `name@machine` member is kept as written.
pub fn members(l: &str, m: &str) -> String { m.split('\n').filter(|x| !x.is_empty()).map(|x| if x.contains('@') { x.to_string() } else { sender(l, x) }).collect::<Vec<_>>().join("\n") }

// ----- changes, as a client here reads them -----
#[derive(Clone, Copy)]
enum K { Id, Opt, Sender, Sent, Addr, Text, Members }
use K::*;
/// Fr.change's table: for each change that shows a thread, a bot and its space, the fields renamed into this hub's
/// ids. Settings, devices, links, webhooks, rooms (shared rooms travel on their own), ordering and usage are absent:
/// they stay home.
/// Every variant `change` renames; the test below checks each field against codec's wire names.
/// Requests to a thing elsewhere: only these may go to a linked machine (thread.delete is not one: law far_no_delete).
pub const METHODS: &[&str] = &["turn.start", "turn.interrupt", "ask.answer", "queue.move", "queue.remove", "queue.resume", "queue.steer", "queue.edit",
    "thread.settle", "thread.unsettle", "thread.back", "thread.rename", "thread.btw", "thread.modes", "thread.planonce", "thread.provider", "thread.effort", "thread.speed", "thread.review", "thread.context", "thread.context.mcp", "sandbox.thread", "bots.space", "bots.routine_run",
    "thread.create", "thread.fork", "thread.archive", "thread.unarchive", "thread.pin", "thread.unpin",
    "project.add", "project.new", "project.remove", "fs.list", "fs.mkdir", "fs.find", "thread.detach", "todos.edit", "viewer.state", "boards.list",
    // never `kicad.open` (the viewer's "Open the KiCad app instead" opens a synced mirror in local KiCad via kicad/remote.rs::open_for_thread, #2378)
    // the viewers of a thread whose project is there: its Diff and its Files (listing, and a file's bytes to show here)
    "git.diff", "files.dir", "files.get", "viewer.documents", "file.piece", "files.resolve", "files.messageImage",
    // its side explorer's badges and edits (load, guarded save, trash, duplicate, new file, rename): done on that machine, to its files;
    // never `files.reveal` (a file there has no window here)
    "files.op", "files.git",
    // its Diff's Commit, PR and Revert act on that machine's repository
    "git.act", "git.revert",
    // its Diff page as the clients draw it, a hunk staged or discarded there, and the line comments of a review (kept and sent on that machine)
    "git.review", "git.hunk", "review.code",
    // a person's post in a room there, and driving a remote thread's browser
    "bots.post", "bots.browser"];
pub fn may(m: &str) -> bool { METHODS.contains(&m) }
/// The params that name a thing (the ones renamed on the way)
const KEYS: &[&str] = &["thread", "id", "bot", "routine", "task", "parent", "child", "project", "ask", "room"];
/// A param value that names a thing elsewhere: has `~` and what precedes the first `~` is a non-empty link id, not a path (`/` or `\`).
pub(crate) fn is_far_val(v: &str) -> bool { v.split_once('~').is_some_and(|(pre, _)| !pre.is_empty() && !pre.contains(['/', '\\'])) }
/// `Fr.params.link`: the link a request's params name, "" for nothing elsewhere. The first field that decides wins: a renamed key holding a
/// `<link>~<id>`, or `on` holding a machine's link that is not itself an id elsewhere.
pub fn params_link(p: &Value) -> String {
    let Some(o) = p.as_object() else { return String::new() };
    for (k, v) in o {
        let Some(v) = v.as_str() else { continue };
        if KEYS.contains(&k.as_str()) && is_far_val(v) { return link(v) }
        if k == "on" && !v.is_empty() && !is(v) { return v.to_string() }
    }
    String::new()
}
/// `Fr.params.local`: the params with that link's ids made local (the request as the owning hub takes it)
pub fn params_local(p: &Value, l: &str) -> Value {
    let Some(o) = p.as_object() else { return p.clone() };
    Value::Object(o.iter().map(|(k, v)| (k.clone(), match v.as_str() { Some(s) if KEYS.contains(&k.as_str()) && is_far_val(s) && link(s) == l => Value::String(local(s)), _ => v.clone() })).collect())
}
/// `Fr.reply.on`: the owning hub's reply on the receiving hub: the caller's request id back, and the thread a reply names made an id here
pub fn reply_on(mut r: Value, id: &Value, l: &str) -> Value {
    if let Some(o) = r.as_object_mut() {
        o.insert("id".into(), id.clone());
        if let Some(t) = o.get("thread").and_then(Value::as_str).map(str::to_string) { o.insert("thread".into(), Value::String(if is(&t) { t } else { opt(l, &t) })); }
        // (a result naming its thread, as git.diff's does, names it as this hub shows it)
        if let Some(t) = o.get("result").and_then(|r| r.get("thread")).and_then(Value::as_str).filter(|t| !t.is_empty() && !is(t)).map(|t| opt(l, t)) { o.get_mut("result").unwrap()["thread"] = Value::String(t); }
    }
    r
}
fn table(variant: &str) -> Option<&'static [(&'static str, K)]> {
    Some(match variant {
        "ProjectCreated" | "ProjectRemoved" | "ThreadRenamed" | "ThreadSettled" | "ThreadUnsettled" | "ThreadWoke" | "ThreadArchived" | "ThreadPinned"
        | "ThreadDeleted" | "ModesSet" | "ProviderSet" | "AskClosed" | "BotDeleted" | "RoutineDeleted" | "RoutineFired" | "RoutinePlan" | "RoutineSlot" | "RoutineDone" => &[("id", Id)],
        "ThreadCreated" | "ThreadProjectSet" => &[("id", Id), ("project", Opt)],
        "MessagePosted" => &[("thread", Id), ("msg", Sent), ("text", Text)],
        "MessageFrom" => &[("thread", Id), ("msg", Sent), ("from", Addr)],
        "TurnChanged" | "PendingChanged" | "TurnQueued" | "QueueTaken" | "QueueEdited" | "QueueRemoved" | "QueueMoved" | "QueueTakenOne"
        | "TodosChanged" | "TodosSet" | "WorkSet" => &[("thread", Id)],
        "ActivityLogged" => &[("thread", Id), ("summary", Text)],
        "ThreadForked" => &[("id", Id), ("source", Id)],
        "TaskDelegated" => &[("task", Id), ("parent", Opt), ("child", Opt)],
        "TaskStateSet" | "TaskDelivered" => &[("task", Id)],
        "AskOpened" => &[("id", Id), ("thread", Id)],
        // (an edit with no thread keeps the bot's: "" stays "")
        "BotSet" => &[("id", Id), ("thread", Opt)],
        "RoutineSet" => &[("id", Id), ("bot", Id)],
        "Reminded" => &[("id", Id), ("bot", Id), ("thread", Id)],
        "MemorySaved" | "MemoryForgot" | "TaskSet" | "TaskDeleted" | "SpaceSet" | "SpacePageSet" => &[("bot", Id)],
        "ThreadParentSet" => &[("id", Id), ("parent", Opt)],
        "ThreadLaunched" => &[("id", Id), ("by", Sender)],
        "UberSet" => &[("bot", Opt)],
        "RoomSet" => &[("id", Id), ("members", Members)],
        "RoomDeleted" => &[("id", Id)],
        "RoomPosted" => &[("id", Id), ("room", Id)],
        _ => return None,
    })
}
/// The thread whose predicted next prompt this sets (present/suggest.rs): the person's other machines offer it in their boxes too.
pub(super) fn suggest_thread(c: &Value) -> Option<&str> { c["value"].as_str()?; c["key"].as_str()?.strip_prefix("suggest.").filter(|t| !t.is_empty() && !is(t)) }

/// The thread whose review mode (`review.ro.<thread>`) this sets: mirrored so remote review bars can be seen and toggled.
pub(super) fn review_thread(c: &Value) -> Option<&str> {
    let v = c["value"].as_str()?;
    if !matches!(v, "" | "0" | "1" | "pin") { return None }
    c["key"].as_str()?.strip_prefix("review.ro.").filter(|t| !t.is_empty() && !is(t))
}

/// The other setting a mirror needs is an ask's transient checkbox state.
/// Accept only the index list written by sel_flip, including an empty selection.
pub(super) fn selection_ask(c: &Value) -> Option<&str> {
    let ask = c["key"].as_str()?.strip_prefix("ask.sel.")?;
    let value = c["value"].as_str()?;
    if ask.is_empty() || is(ask) { return None }
    if !value.is_empty() && !value.split(',').all(|i| i.parse::<usize>().is_ok()) { return None }
    Some(ask)
}

/// The thread whose kicked-off thread links this sets (present/launched.rs): mirrors show the same pills.
pub(super) fn launched_msg_thread(c: &Value) -> Option<&str> {
    c["value"].as_str()?;
    let (th, msg) = c["key"].as_str()?.strip_prefix("launched.msg.")?.split_once('/')?;
    (!th.is_empty() && !msg.is_empty() && !is(th)).then_some(th)
}

/// The thread whose bot message this names an answered message for (present/replyref.rs): mirrors show the same reference.
pub(super) fn reply_msg_thread(c: &Value) -> Option<&str> {
    c["value"].as_str()?;
    crate::present::replyref::parse_key(c["key"].as_str()?).map(|(th, _)| th).filter(|th| !is(th))
}

fn rewrite_launched_value(l: &str, raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Some(String::new());
    }
    let mut arr = serde_json::from_str::<Vec<Value>>(raw).ok()?;
    for item in &mut arr {
        let Some(o) = item.as_object_mut() else { continue };
        if let Some(tid) = o.get("threadId").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string) {
            o.insert("threadId".into(), Value::String(sender(l, &tid)));
        }
        if let Some(pid) = o.get("projectId").and_then(Value::as_str).filter(|s| !s.is_empty() && !is(s)).map(str::to_string) {
            o.insert("projectId".into(), Value::String(opt(l, &pid)));
        }
        if let Some(rto) = o.get("replyTo").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string) {
            o.insert("replyTo".into(), Value::String(sent(l, &rto)));
        }
    }
    serde_json::to_string(&arr).ok()
}

/// The owning hub's change renamed into this hub's ids; None for what stays home. `origin` rewrites the thread and
/// project references inside a message's text (ORIGIN.Origin.show), given the text and the link.
pub fn change(l: &str, c: &Value, origin: &dyn Fn(&str, &str) -> String) -> Option<Value> {
    if c["$"] == "SettingSet" {
        if let Some(t) = suggest_thread(c) { return Some(json!({"$":"SettingSet", "key":format!("suggest.{}", id(l, t)), "value":c["value"], "at":c["at"]})) }
        if let Some(t) = review_thread(c) { return Some(json!({"$":"SettingSet", "key":format!("review.ro.{}", id(l, t)), "value":c["value"], "at":c["at"]})) }
        if let Some((th, msg)) = c["key"].as_str().and_then(|k| k.strip_prefix("launched.msg.")).and_then(|r| r.split_once('/')).filter(|(th, msg)| !th.is_empty() && !msg.is_empty() && !is(th)) {
            let val = rewrite_launched_value(l, c["value"].as_str()?)?;
            return Some(json!({"$":"SettingSet", "key":format!("launched.msg.{}/{}", id(l, th), sent(l, msg)), "value":val, "at":c["at"]}));
        }
        if let Some((th, msg)) = c["key"].as_str().and_then(crate::present::replyref::parse_key).filter(|(th, _)| !is(th)) {
            let refs: Vec<_> = crate::present::replyref::parse(c["value"].as_str()?).into_iter().map(|mut r| { r.id = sent(l, &r.id); r }).collect();
            return Some(json!({"$":"SettingSet", "key":crate::present::replyref::key(&id(l, th), &sent(l, msg)), "value":crate::present::replyref::merge("", &refs), "at":c["at"]}));
        }
        let ask = selection_ask(c)?;
        return Some(json!({"$":"SettingSet", "key":format!("ask.sel.{}", id(l, ask)), "value":c["value"], "at":c["at"]}));
    }
    let t = table(c["$"].as_str()?)?;
    let mut o: Map<String, Value> = c.as_object()?.clone();
    for (f, k) in t {
        let Some(v) = o.get(*f).and_then(Value::as_str).map(str::to_string) else { continue };
        let r = match k { Id => id(l, &v), Opt => opt(l, &v), Sender => sender(l, &v), Sent => sent(l, &v), Addr => address(l, &v), Text => origin(&v, l), Members => members(l, &v) };
        o.insert((*f).to_string(), Value::String(r));
    }
    Some(Value::Object(o))
}

// ----- what the owning hub shares -----
/// What `shared` asks of the owner's state, after the change.
///
/// `ask_thread` MUST see a closed ask: `Fr.ask.shared` reads the asks after the change, where a closed ask
/// stays in the map with its flag off. A state that removes an ask on close (`commands::Fold`, the agents' world,
/// the lean state) makes this answer None, so `AskClosed` is never shared and the mirror's ask stays open forever.
/// Back it with the full state, or look the ask up before the fold. The same holds for `task_parent` of a finished task.
pub trait Owned {
    /// A thread of this hub's own (mirrors are client projections, never re-exported).
    fn thread(&self, id: &str) -> bool;
    /// The thread an ask is about, if the ask exists.
    fn ask_thread(&self, id: &str) -> Option<String>;
    /// The parent thread of a delegated task, if the task exists.
    fn task_parent(&self, id: &str) -> Option<String>;
}
fn thread_shared(o: &dyn Owned, th: &str) -> bool { o.thread(th) && !is(th) }
/// Whether a change (with the state after it) goes to the owner's other machines.
pub fn shared(o: &dyn Owned, c: &Value) -> bool {
    let f = |k: &str| c[k].as_str().unwrap_or("");
    let ts = |k: &str| thread_shared(o, f(k));
    match c["$"].as_str().unwrap_or("") {
        "ProjectCreated" | "ProjectRemoved" => !is(f("id")),
        "ThreadCreated" | "ThreadRenamed" | "ThreadProjectSet" | "ThreadSettled" | "ThreadUnsettled" | "ThreadWoke" | "ThreadArchived" | "ThreadPinned" | "ThreadForked"
        | "ThreadDeleted" | "ModesSet" | "ProviderSet" | "ThreadParentSet" | "ThreadLaunched" => ts("id"),
        "MessagePosted" | "MessageFrom" | "TurnChanged" | "PendingChanged" | "ActivityLogged" | "TurnQueued" | "QueueTaken" | "QueueEdited" | "QueueRemoved"
        | "QueueMoved" | "QueueTakenOne" | "TodosChanged" | "TodosSet" | "WorkSet" | "AskOpened" => ts("thread"),
        "TaskDelegated" => ts("parent"),
        "TaskStateSet" | "TaskDelivered" => o.task_parent(f("task")).map_or(false, |p| thread_shared(o, &p)) || (o.task_parent(f("task")).is_none() && thread_shared(o, "")),
        "SettingSet" if suggest_thread(c).is_some() => suggest_thread(c).is_some_and(|t| thread_shared(o, t)),
        "SettingSet" if review_thread(c).is_some() => review_thread(c).is_some_and(|t| thread_shared(o, t)),
        "SettingSet" if launched_msg_thread(c).is_some() => launched_msg_thread(c).is_some_and(|t| thread_shared(o, t)),
        "SettingSet" if reply_msg_thread(c).is_some() => reply_msg_thread(c).is_some_and(|t| thread_shared(o, t)),
        "SettingSet" => selection_ask(c).and_then(|a| o.ask_thread(a)).is_some_and(|t| thread_shared(o, &t)),
        "AskClosed" => o.ask_thread(f("id")).map_or(false, |t| thread_shared(o, &t)) || (o.ask_thread(f("id")).is_none() && thread_shared(o, "")),
        "BotSet" | "BotDeleted" | "RoutineSet" | "RoutineDeleted" | "RoutineFired" | "RoutinePlan" | "RoutineSlot" | "RoutineDone" | "Reminded"
        | "MemorySaved" | "MemoryForgot" | "TaskSet" | "TaskDeleted" | "SpaceSet" | "SpacePageSet" | "UberSet" => true,
        "RoomSet" | "RoomDeleted" => !f("id").starts_with("dm:") && !is(f("id")),
        "RoomPosted" => !f("room").starts_with("dm:") && !is(f("room")),
        _ => false,
    }
}

// ----- batches -----
/// An item is a change as its own hub numbers it (its place in that log) and sends it (its wire JSON, ids its own).
#[derive(Clone, Debug, PartialEq)]
pub struct Item { pub n: u64, pub c: Value }
impl Item {
    pub fn json(&self) -> Value { json!({"n": self.n, "c": self.c}) }
    pub fn of(o: &Value) -> Item { Item { n: o["n"].as_u64().unwrap_or(0), c: o.get("c").cloned().unwrap_or(Value::Null) } }
}
/// What a batch leaves: the new head, the items to take, and whether a gap came first (then nothing is taken
/// and the rest is asked for).
#[derive(Debug, PartialEq)]
pub struct Got { pub head: u64, pub items: Vec<Item>, pub gap: bool }
/// A batch that follows `since` and ends at `to`, for a mirror at `head`.
pub fn take(head: u64, since: u64, to: u64, xs: &[Item]) -> Got {
    if since > head { return Got { head, items: vec![], gap: true } }
    Got { head: head.max(to), items: xs.iter().filter(|i| i.n > head).cloned().collect(), gap: false }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn same(_: &str, l: &str) -> String { format!("<{l}>") }
    struct St { threads: Vec<&'static str>, asks: Vec<(&'static str, &'static str)>, tasks: Vec<(&'static str, &'static str)> }
    impl Owned for St {
        fn thread(&self, id: &str) -> bool { self.threads.contains(&id) }
        fn ask_thread(&self, id: &str) -> Option<String> { self.asks.iter().find(|(a, _)| *a == id).map(|(_, t)| t.to_string()) }
        fn task_parent(&self, id: &str) -> Option<String> { self.tasks.iter().find(|(a, _)| *a == id).map(|(_, p)| p.to_string()) }
    }
    fn st() -> St { St { threads: vec!["t1", "p9~tm"], asks: vec![("a1", "t1"), ("a2", "p9~tm")], tasks: vec![("k1", "t1")] } }

    #[test] fn far_settings_stay_home() {
        for v in ["SettingSet", "PeerSet", "HookSet", "DeviceRegistered", "OrderPlaced", "TurnUsage", "Nope"] {
            let c = json!({"$":v,"key":"k","value":"v","id":"t1","at":1});
            assert!(!shared(&st(), &c) && change("p1", &c, &same).is_none(), "{v}");
        }
    }
    #[test] fn a_predicted_prompt_goes_to_the_other_machines_under_their_id() {
        let c = |t: &str, v: &str| json!({"$":"SettingSet","key":format!("suggest.{t}"),"value":v,"at":1});
        for v in ["run the tests", ""] {
            assert!(shared(&st(), &c("t1", v)));
            assert_eq!(change("p1", &c("t1", v), &same).unwrap(), json!({"$":"SettingSet","key":format!("suggest.{}", id("p1", "t1")),"value":v,"at":1}));
        }
        assert!(!shared(&st(), &c("gone", "x")) && !shared(&st(), &c("p9~tm", "x")) && change("p1", &c("p9~tm", "x"), &same).is_none());
    }
    #[test] fn review_mode_setting_goes_to_other_machines_and_toggle_is_allowed() {
        assert!(may("thread.review"));
        let c = |t: &str, v: &str| json!({"$":"SettingSet","key":format!("review.ro.{t}"),"value":v,"at":1});
        for v in ["1", "pin", "0", ""] {
            assert!(shared(&st(), &c("t1", v)), "{v}");
            assert_eq!(change("p1", &c("t1", v), &same).unwrap(), json!({"$":"SettingSet","key":format!("review.ro.{}", id("p1", "t1")),"value":v,"at":1}));
        }
        assert!(!shared(&st(), &c("t1", "bogus")) && change("p1", &c("t1", "bogus"), &same).is_none());
        assert!(!shared(&st(), &c("p9~tm", "pin")) && change("p1", &c("p9~tm", "pin"), &same).is_none());
    }
    #[test] fn a_bots_reply_reference_goes_to_mirrors_with_rewritten_ids() {
        let c = json!({"$":"SettingSet","key":"reply.msg.t1/tell:5","value":r#"[{"id":"m1","quote":"Fix it"}]"#,"at":10});
        assert_eq!(reply_msg_thread(&c), Some("t1"));
        let moved = change("p1", &c, &|t, _| t.to_string()).unwrap();
        let (th, msg) = crate::present::replyref::parse_key(moved["key"].as_str().unwrap()).unwrap();
        assert_eq!((th, msg), ("p1~t1", sent("p1", "tell:5").as_str()));
        let refs = crate::present::replyref::parse(moved["value"].as_str().unwrap());
        assert_eq!((refs[0].id.as_str(), refs[0].quote.as_str()), (sent("p1", "m1").as_str(), "Fix it"));
        let foreign = json!({"$":"SettingSet","key":"reply.msg.p9~t1/a","value":"[]","at":10});
        assert_eq!(reply_msg_thread(&foreign), None);
    }
    #[test] fn launched_msg_links_go_to_mirrors_with_rewritten_ids() {
        let val = serde_json::to_string(&vec![
            crate::present::launched::Record {
                thread_id: "t9".into(),
                title: "Worker".into(),
                project_id: "proj1".into(),
                project_name: "Alpha".into(),
                machine: String::new(),
                reply_to: "m1".into(),
                at: 10,
            },
            crate::present::launched::Record {
                thread_id: "p1~t4".into(),
                title: "On mirror".into(),
                project_id: "p1~proj2".into(),
                project_name: "Alpha".into(),
                machine: "bench".into(),
                reply_to: "t:t2:lr-1".into(),
                at: 11,
            },
        ])
        .unwrap();
        let c = json!({"$":"SettingSet","key":"launched.msg.t1/say1","value":val,"at":10});
        assert!(shared(&st(), &c));
        let moved = change("p1", &c, &same).unwrap();
        assert_eq!(moved["key"], "launched.msg.p1~t1/say1");
        let recs = crate::present::launched::parse_records(moved["value"].as_str().unwrap());
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].thread_id, "p1~t9");
        assert_eq!(recs[0].project_id, "p1~proj1");
        assert_eq!(recs[0].reply_to, "m1");
        assert_eq!(recs[1].thread_id, "t4");
        assert_eq!(recs[1].project_id, "p1~proj2");
        assert_eq!(recs[1].reply_to, "t:p1~t2:lr-1");
        // a mirrored thread's setting is never re-exported
        let foreign = json!({"$":"SettingSet","key":"launched.msg.p9~tm/say1","value":"[]","at":10});
        assert!(!shared(&st(), &foreign));
        assert!(change("p1", &foreign, &same).is_none());
    }
    #[test] fn far_only_threads_here_are_shared() {
        let s = st();
        let m = |t: &str| json!({"$":"MessagePosted","thread":t,"msg":"m","role":"user","text":"x","at":1});
        assert!(shared(&s, &m("t1")), "a thread here");
        assert!(!shared(&s, &m("p9~tm")), "a mirror is never re-exported");
        assert!(!shared(&s, &m("zz")), "no such thread");
        assert!(shared(&s, &json!({"$":"AskClosed","id":"a1","answer":"y","at":1})) && !shared(&s, &json!({"$":"AskClosed","id":"a2","answer":"y","at":1})) && !shared(&s, &json!({"$":"AskClosed","id":"gone","answer":"y","at":1})));
        assert!(shared(&s, &json!({"$":"TaskStateSet","task":"k1","state":"done","summary":"","at":1})) && !shared(&s, &json!({"$":"TaskDelivered","task":"nope","at":1})));
        assert!(shared(&s, &json!({"$":"BotSet","id":"b","name":"n","thread":"","look":1,"persona":"","at":1})), "bots are shared");
        assert!(shared(&s, &json!({"$":"ProjectCreated","id":"proj","title":"t","root":"/","at":1})) && !shared(&s, &json!({"$":"ProjectCreated","id":"p9~proj","title":"t","root":"/","at":1})));
        assert!(shared(&s, &json!({"$":"TaskDelegated","task":"k","parent":"t1","child":"","depth":1,"provider":"","model":"","at":1})));
    }
    fn it(n: u64) -> Item { Item { n, c: json!(n) } }
    #[test] fn far_overlap_takes_new() { assert_eq!(take(5, 3, 8, &[it(4), it(6), it(8)]), Got { head: 8, items: vec![it(6), it(8)], gap: false }); }
    #[test] fn params_link_and_local_ignore_paths_with_tilde() {
        for path in [r"C:\Users\RUNNER~1\AppData\Local\Temp\p\b.kicad_pro", "/home/user/a~b/b.kicad_pro", r"\\server\a~b\x", "~/board/b.kicad_pro"] {
            let p = json!({"project": path});
            assert_eq!(params_link(&p), "", "{path}");
            assert_eq!(params_local(&p, "L"), p, "{path}");
        }
        // a path in project does not stop the search: thread still yields L, and params_local leaves project untouched
        let mixed = json!({"project": r"C:\Users\RUNNER~1\x", "thread": "L~t"});
        assert_eq!(params_link(&mixed), "L");
        assert_eq!(params_local(&mixed, "L"), json!({"project": r"C:\Users\RUNNER~1\x", "thread": "t"}));
        // real far ids (including =<mid>~x and normal L~p) and `on` stay unchanged
        assert_eq!(params_link(&json!({"project": "=m1~p1"})), "=m1");
        assert_eq!(params_local(&json!({"project": "=m1~p1"}), "=m1"), json!({"project": "p1"}));
        assert_eq!(params_link(&json!({"project": "L~p"})), "L");
        assert_eq!(params_local(&json!({"project": "L~p"}), "L"), json!({"project": "p"}));
        assert_eq!(params_link(&json!({"on": "L1", "project": "/home/user/a~b/b.kicad_pro"})), "L1");
    }
}
