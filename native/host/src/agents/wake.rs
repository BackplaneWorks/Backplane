//! wake_on / wake_list / wake_cancel.
//! A subscription is the log's `WakeSet`/`WakeDropped` (the state stream folds them as `wake.<id>`); what a firing has already
//! told is `wake.seen.<id>.<event>`. This module keeps its own fold of those three, tails the log, and on a thread's turn end or
//! opened ask tells the subscriber through `Agents::deliver_as`, like a launcher's report. Kinds served: `thread`, the only one
//! `wake_on` offers. `work`, `pr` and `file` are refused with the tool that does it (work_watch, work_run) until their pollers exist.
use super::{lines::hub_id, mcp::fail, now_s, Agents};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::{Arc, Mutex}};

/// A copy of a log wakes nothing: a thread ending there must not start or feed another (the same gate as work.rs).
pub const COPY_LINE: &str = "wake subscriptions are off on a copy of a log (BACKPLANE_COPY=1): nothing is subscribed, cancelled or woken here";
const KINDS: [&str; 4] = ["thread", "work", "pr", "file"];
const SERVED: [&str; 1] = ["thread"];
/// Said to an agent that asks for another kind: what does the job instead.
pub const UNSERVED: &str = "wake_on watches threads only (kind: thread). For a file or a process use work_watch, for a command that waits use work_run";

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Wake { pub id: String, pub by: String, pub kind: String, pub target: String, pub events: Vec<String>, pub once: bool, pub note: String, pub created: u64 }
impl Wake {
    fn json(&self) -> Value { json!({"id":self.id,"by":self.by,"kind":self.kind,"target":self.target,"events":self.events,"once":self.once,"note":self.note,"created":self.created}) }
}

/// Wake.defaults
pub fn defaults(kind: &str) -> Vec<String> { match kind { "pr" => vec!["merged".into(), "closed".into()], "file" => vec!["changed".into()], _ => vec!["end".into()] } }
/// Wake.allowed
pub fn allowed(kind: &str) -> &'static [&'static str] { match kind { "thread" => &["end", "done", "fail", "ask", "idle"], "work" => &["end"], "pr" => &["merged", "closed", "ci", "ci_fail"], "file" => &["exists", "changed"], _ => &[] } }

/// Wake.error; "" when the request is fine.
pub fn error(by: &str, kind: &str, target: &str, events: &[String]) -> String {
    if !KINDS.contains(&kind) { return UNSERVED.into() }
    if target.is_empty() || events.is_empty() || !events.iter().all(|e| allowed(kind).contains(&e.as_str())) { return "target and valid nonempty events are required".into() }
    if kind == "thread" && target.contains('~') { return "wake on a thread elsewhere is not supported yet".into() }
    if kind == "thread" && target == by { return "a subscriber cannot wake itself".into() }
    if kind == "file" && !crate::plat::fs::is_abs(target) { return "file target must be an absolute path".into() }
    if kind == "pr" && !pr_valid(target) { return "PR target must be owner/repo#N; bots must give owner/repo".into() }
    String::new()
}
fn pr_valid(t: &str) -> bool {
    let p: Vec<&str> = t.split('#').collect(); if p.len() != 2 { return false }
    let word = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'));
    let r: Vec<&str> = p[0].split('/').collect();
    r.len() == 2 && word(r[0]) && word(r[1]) && !p[1].is_empty() && p[1].chars().all(|c| c.is_ascii_digit()) && p[1] != "0"
}

/// Wake.note: one paragraph, whatever line breaks the reply held.
pub fn note(w: &Wake, text: &str, events: &[String]) -> String {
    let raw = format!("Wake {}: {} Events: {}.{}{}", w.id, text, events.join(", "),
        if w.note.is_empty() { String::new() } else { format!(" Note: {}.", w.note) },
        if w.once { String::new() } else { format!(" Cancel with wake_cancel {{id: {}}}.", w.id) });
    raw.chars().map(|c| if matches!(c, '\n' | '\r' | '\t') { ' ' } else { c }).collect()
}

/// What a turn end or an opened ask means for a subscription: (event, key) pairs, in order (end, done, fail, ask, idle).
/// `end`: 1 completed, 2 failed, 3 interrupted (0 none). `ask`: the ask's id and time when one opened.
pub fn signals(end: u8, at: u64, thread: &str, ask: Option<(&str, u64)>, idle: bool) -> Vec<(&'static str, String)> {
    let ek = format!("{thread}:{at}:{end}"); let mut v = vec![];
    if end > 0 { v.push(("end", ek.clone())) }
    if end == 1 { v.push(("done", ek.clone())) }
    if end == 2 { v.push(("fail", ek.clone())) }
    if let Some((id, t)) = ask { v.push(("ask", format!("{thread}:ask:{id}:{t}"))) }
    if end > 0 && idle { v.push(("idle", ek)) }
    v
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Book { wakes: HashMap<String, Wake>, seen: HashMap<String, String>, at: usize,
    /// wake id: the end (1|2|3) and its time of the target's newest turn, while no `wake.seen` answers it. The next start tells it (`Wakes::owed`)
    #[serde(default)] owed: HashMap<String, (u8, u64)> }
/// 1 completed, 2 failed, 3 interrupted, 0 none.
fn end_of(state: &str) -> u8 { match state { "completed" => 1, "failed" => 2, "interrupted" => 3, _ => 0 } }
impl Book {
    fn path(store: &crate::store::Store) -> std::path::PathBuf { crate::ckpt::dir(store.path()).join("wakes.json") }
    pub(crate) fn load(store: &crate::store::Store) -> Option<Book> { let b = crate::ckpt::load_json(&Self::path(store), store, crate::ckpt::stamps::WAKES, |b: &Book| b.at); if let Some(b) = &b { crate::ckpt::saved("wakes", b.at);
        if crate::ckpt::check_on() { let (s, n, a) = (store.clone(), b.at, serde_json::to_value(b).unwrap_or_default()); std::thread::spawn(move || { let mut f = Book::default(); while f.at < n { let e = (f.at + 4096).min(n); if let Ok(ls) = s.range(f.at, e) { for l in ls { f.apply(&l) } } f.at = e; } crate::ckpt::check("wakes book", a, serde_json::to_value(&f).unwrap_or_default()) }); } } b }
    pub(crate) fn save(&self, store: &crate::store::Store) { if crate::ckpt::due("wakes", self.at) { crate::ckpt::save_json(&Self::path(store), store, self.at, crate::ckpt::stamps::WAKES, self); crate::ckpt::saved("wakes", self.at) } }
    /// Fold the lines up to `total`. A line that breaks the fold is quarantined and the rest goes on (`Store::fold`).
    pub(crate) fn sync_to(&mut self, store: &crate::store::Store, total: usize) -> anyhow::Result<()> {
        while self.at < total { let (from, e) = (self.at, (self.at + 4096).min(total)); for (i, l) in store.range(from, e)?.iter().enumerate() { store.fold(from + i, l, |l| self.apply(l)) } self.at = e; }
        Ok(())
    }
    pub(crate) fn apply(&mut self, line: &str) {
        let Some(t) = crate::session::event_type(line) else { return };
        if !matches!(t, "WakeSet" | "WakeDropped" | "SettingSet" | "TurnChanged") { return }
        if t == "TurnChanged" && !self.wakes.values().any(|w| line.contains(&w.target)) { return }
        if t == "SettingSet" && !line.contains("wake.seen.") { return }
        let Ok(v) = serde_json::from_str::<Value>(line) else { return };
        let g = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        match t {
            "TurnChanged" => { let (th, end, at) = (g("thread"), end_of(&g("state")), v.get("at").and_then(Value::as_u64).unwrap_or(0));
                for w in self.wakes.values().filter(|w| w.kind == "thread" && w.target == th) { if end > 0 { self.owed.insert(w.id.clone(), (end, at)); } else { self.owed.remove(&w.id); } } }
            "WakeSet" => { self.owed.remove(&g("id")); let events = v.get("events").and_then(Value::as_array).map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
                self.wakes.insert(g("id"), Wake { id: g("id"), by: g("by"), kind: g("kind"), target: g("target"), events, once: v.get("once").and_then(Value::as_bool).unwrap_or(true), note: g("note"), created: v.get("at").and_then(Value::as_u64).unwrap_or(0) }); }
            "WakeDropped" => { self.wakes.remove(&g("id")); self.owed.remove(&g("id")); }
            "SettingSet" => { let (k, told) = (g("key"), g("value")); let Some((id, _)) = k.strip_prefix("wake.seen.").and_then(|x| x.rsplit_once('.')) else { return };
                if let (Some(w), Some((end, at))) = (self.wakes.get(id), self.owed.get(id)) { if told == format!("{}:{at}:{end}", w.target) { self.owed.remove(id); } } // of that end, not of one before it
                self.seen.insert(k, told); }
            _ => {}
        }
    }
    pub fn on(&self, kind: &str, target: &str) -> Vec<&Wake> { let mut v: Vec<&Wake> = self.wakes.values().filter(|w| w.kind == kind && w.target == target).collect(); v.sort_by(|a, b| a.created.cmp(&b.created).then(a.id.cmp(&b.id))); v }
    pub fn by(&self, by: &str) -> Vec<&Wake> { let mut v: Vec<&Wake> = self.wakes.values().filter(|w| w.by == by).collect(); v.sort_by(|a, b| a.created.cmp(&b.created).then(a.id.cmp(&b.id))); v }
}

pub struct Wakes { ag: Arc<Agents>, book: Mutex<Book>, tailing: tokio::sync::Mutex<()> }

pub fn defs(names: &[&str]) -> Vec<Value> {
    let all: Value = serde_json::from_str(super::mcp::TOOLS_JSON).unwrap_or_default();
    all["result"]["tools"].as_array().cloned().unwrap_or_default().into_iter().filter(|t| names.contains(&t["name"].as_str().unwrap_or(""))).collect()
}

impl Wakes {
    /// Catch up with the log, register the tools, follow the log, and tell what the last run of the hub did not get to.
    pub async fn start(ag: Arc<Agents>) -> Arc<Wakes> {
        let w = Arc::new(Wakes { ag: ag.clone(), book: Mutex::new(Book::load(&ag.hub.store).unwrap_or_default()), tailing: tokio::sync::Mutex::new(()) });
        w.catch_up();
        {
            let me = w.clone();
            crate::ckpt::register(move |store| {
                let snap = {
                    let b = me.book.lock().unwrap_or_else(|e| e.into_inner());
                    if crate::ckpt::due("wakes", b.at) { Some(b.clone()) } else { None }
                };
                if let Some(b) = snap { b.save(store); }
            });
        }
        ag.add_tools(Arc::new(WakeTools(w.clone())));
        if crate::copy::on() { return w } // the book is read for wake_list; nothing follows the log, nothing fires
        let me = w.clone(); let mut rx = ag.hub.subscribe();
        tokio::spawn(async move { loop {
            match rx.recv().await { Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => me.tail().await, Err(_) => return }
        } });
        let me = w.clone();
        tokio::spawn(async move { tokio::time::sleep(std::time::Duration::from_secs(crate::guard::carry_wait())).await; me.owed(None).await });
        w
    }
    /// Tells the ends that are in the log and were told to nobody: `recover` cuts a turn before anything here follows the log, and a hub can die between an end and its
    /// wake. Not of a thread that runs or is in line to carry on: its real end comes. `only`: of this thread.
    async fn owed(&self, only: Option<&str>) {
        if crate::guard::safe() || crate::copy::on() { return }
        let _one = self.tailing.lock().await; self.owed_now(only).await
    }
    /// `owed`, with `tailing` held.
    async fn owed_now(&self, only: Option<&str>) {
        let mut due: Vec<(u64, String, String, u8)> = { let b = self.book.lock().unwrap_or_else(|e| e.into_inner()); b.owed.iter().filter_map(|(id, (end, at))| b.wakes.get(id).map(|w| (*at, id.clone(), w.target.clone(), *end))).collect() };
        due.sort();
        for (at, id, th, end) in due {
            if only.is_some_and(|o| o != th) { continue }
            { let w = self.ag.world().await; if w.running(&th) || w.setting(&super::wait_key(&th)) == "1" { continue } }
            self.fire(&th, end, at, None, Some(&id)).await
        }
    }
    fn catch_up(&self) {
        let store = &self.ag.hub.store; let _ = self.book.lock().unwrap_or_else(|e| e.into_inner()).sync_to(store, store.len());
    }
    /// New log lines: fold them, and fire for the turn ends and asks among them.
    async fn tail(&self) {
        if crate::copy::on() { return }
        let _one = self.tailing.lock().await; // one reader at a time: two would fire the same lines twice
        let store = &self.ag.hub.store; let total = store.len();
        let from = self.book.lock().unwrap_or_else(|e| e.into_inner()).at; if from >= total { return }
        let lines = match store.range(from, total) { Ok(l) => l, Err(_) => return };
        let mut ends: Vec<(String, u8, u64, Option<(String, u64)>)> = vec![]; let mut gone: Vec<String> = vec![]; let mut left: Vec<String> = vec![];
        {
            let mut b = self.book.lock().unwrap_or_else(|e| e.into_inner());
            for (i, l) in lines.iter().enumerate() {
                store.fold(from + i, l, |l| b.apply(l)); // as catch_up: a line that breaks the fold is quarantined, the tail goes on
                let Some(t) = crate::session::event_type(l) else { continue };
                if !matches!(t, "TurnChanged" | "AskOpened" | "ThreadDeleted") && !(t == "SettingSet" && l.contains("carry.wait.")) { continue }
                let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
                let g = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string(); let at = v.get("at").and_then(Value::as_u64).unwrap_or(0);
                match t {
                    "TurnChanged" => { let e = end_of(&g("state")); if e > 0 { ends.push((g("thread"), e, at, None)) } }
                    "AskOpened" => ends.push((g("thread"), 0, at, Some((g("id"), at)))),
                    "SettingSet" => if let (Some(th), "") = (g("key").strip_prefix("carry.wait."), g("value").as_str()) { left.push(th.to_string()) }, // out of the line: with a turn, or it does not go on
                    _ => gone.push(g("id")),
                }
            }
            b.at = total;
        }
        for th in gone { let ids: Vec<String> = self.book.lock().unwrap_or_else(|e| e.into_inner()).by(&th).iter().map(|w| w.id.clone()).collect(); if !ids.is_empty() { let at = now_s(); self.ag.commit_events(ids.into_iter().map(|id| json!({"$":"WakeDropped","id":id,"at":at})).collect()).await } }
        for (th, end, _, _) in &ends { if *end > 0 { plan_once_end(&self.ag, th).await } }
        for (th, end, at, ask) in ends { self.fire(&th, end, at, ask, None).await }
        for th in left { self.owed_now(Some(&th)).await }
    }
    /// `only`: this subscription, not every one on the thread.
    async fn fire(&self, th: &str, end: u8, at: u64, ask: Option<(String, u64)>, only: Option<&str>) {
        if crate::guard::safe() { return } // the wake stays in the book for the normal start that follows
        if crate::copy::on() { return }
        let subs: Vec<Wake> = self.book.lock().unwrap_or_else(|e| e.into_inner()).on("thread", th).into_iter().filter(|w| only.is_none_or(|o| o == w.id)).cloned().collect(); if subs.is_empty() { return }
        let (title, reply, idle, live, asked) = { let w = self.ag.world().await;
            let t = w.threads.get(th); let idle = end > 0 && w.ready(th) && !w.running(th);
            let asked = ask.as_ref().map(|(id, _)| w.asks.get(id).map(|a| { let d: String = a.detail.chars().take(600).collect(); let h = if a.tool.is_empty() { a.kind.clone() } else { format!("{} ({})", a.kind, a.tool) }; if d.is_empty() { h } else { format!("{h}: {d}") } }).unwrap_or_default());
            (t.map(|t| t.title.clone()).unwrap_or_default(), t.map(|t| t.last_assistant.chars().take(1500).collect::<String>()).unwrap_or_default(), idle, subs.iter().map(|s| (s.id.clone(), w.threads.get(&s.by).map_or(false, |t| !t.deleted))).collect::<HashMap<_, _>>(), asked) };
        let sig = signals(end, at, th, ask.as_ref().map(|(i, t)| (i.as_str(), *t)), idle);
        for s in subs {
            if !live.get(&s.id).copied().unwrap_or(false) { continue }
            let matches: Vec<&(&'static str, String)> = sig.iter().filter(|(e, k)| s.events.iter().any(|x| x == e) && self.book.lock().unwrap_or_else(|e| e.into_inner()).seen.get(&format!("wake.seen.{}.{e}", s.id)).map(String::as_str) != Some(k.as_str())).collect();
            if matches.is_empty() { continue }
            let evs: Vec<String> = matches.iter().map(|(e, _)| e.to_string()).collect();
            let text = format!("thread \"{title}\" ({th}) {}", if end > 0 { format!("ended its turn ({}). Its last reply: {reply}", super::launch::word(end, "")) } else { format!("opened an ask: {}", asked.clone().unwrap_or_default()) });
            let now = now_s(); let mut before: Vec<Value> = matches.iter().map(|(e, k)| json!({"$":"SettingSet","key":format!("wake.seen.{}.{e}", s.id),"value":k,"at":now})).collect();
            if s.once { before.push(json!({"$":"WakeDropped","id":s.id,"at":now})) }
            let room = self.ag.mailroom(); let to_uber = match &room { Some(m) => m.chat_is(&s.by).await, None => false };
            // Wake.thread.fire.covered: the uberbot already hears of a thread it launched through the report; the wake is only marked
            if to_uber && self.ag.world().await.launched.get(th).map_or(false, |(by, on)| *on && *by == s.by) { let told = before.clone(); self.ag.commit_events(before).await; self.told(&told); continue }
            let key = matches.iter().map(|(_, k)| k.as_str()).collect::<Vec<_>>().join("|");
            let msg = format!("t:{th}:lr-{}", hub_id("w", now, self.ag.seq_n()));
            let told = before.clone();
            let sent = self.ag.inbound_ref("user", &s.by, &msg, &note(&s, &text, &evs), (th.to_string(), "wake".into(), s.id.clone()), &format!("thread:{th}:{key}"), before).await;
            if sent.is_ok() { self.told(&told) }
        }
    }
    /// What a firing wrote, in the book at once: the tail folds those lines only on its next round, and the same end must not be told again until then.
    fn told(&self, ev: &[Value]) { let mut b = self.book.lock().unwrap_or_else(|e| e.into_inner()); for e in ev { b.apply(&e.to_string()) } }
}

pub struct WakeTools(Arc<Wakes>);
pub(super) const NAMES: [&str; 3] = ["wake_on", "wake_list", "wake_cancel"];

impl super::mcp::ToolSet for WakeTools {
    fn list(&self, _thread: &str) -> Vec<Value> { defs(&NAMES) }
    fn owns(&self, name: &str) -> bool { NAMES.contains(&name) }
    fn call<'a>(&'a self, thread: &'a str, name: &'a str, a: &'a Value) -> crate::api::Fut<'a, (bool, Value)> { Box::pin(async move { self.0.call(thread, name, a).await }) }
}

impl Wakes {
    async fn call(&self, by: &str, name: &str, a: &Value) -> (bool, Value) {
        self.tail().await; // the book is the log as of now (a drop committed with a message is seen)
        match name {
            "wake_list" => { (true, json!({"wakes": self.book.lock().unwrap_or_else(|e| e.into_inner()).by(by).iter().map(|w| w.json()).collect::<Vec<_>>()})) }
            "wake_cancel" => {
                if crate::copy::on() { return fail(COPY_LINE) }
                let id = a.get("id").and_then(Value::as_str).unwrap_or("");
                let own = !id.is_empty() && self.book.lock().unwrap_or_else(|e| e.into_inner()).wakes.get(id).map_or(false, |w| w.by == by);
                if !own { return fail("no such wake subscription owned by this thread") }
                self.ag.commit_events(vec![json!({"$":"WakeDropped","id":id,"at":now_s()})]).await; self.book.lock().unwrap_or_else(|e| e.into_inner()).wakes.remove(id);
                (true, json!({"id":id,"cancelled":true}))
            }
            _ => self.on(by, a).await,
        }
    }
    async fn on(&self, by: &str, a: &Value) -> (bool, Value) {
        if crate::copy::on() { return fail(COPY_LINE) }
        let (kind, target) = (a.get("kind").and_then(Value::as_str).unwrap_or(""), a.get("target").and_then(Value::as_str).unwrap_or(""));
        let events: Vec<String> = match a.get("events").and_then(Value::as_array) { Some(x) => x.iter().map(|e| e.as_str().unwrap_or("").to_string()).collect(), None => defaults(kind) };
        let e = error(by, kind, target, &events); if !e.is_empty() { return fail(&e) }
        if !SERVED.contains(&kind) { return fail(UNSERVED) }
        { let w = self.ag.world().await; if kind == "thread" && !w.threads.get(target).map_or(false, |t| !t.deleted) { return fail("no such local target thread") }
          if kind == "thread" && w.launched.get(target).map_or(false, |(l, on)| *on && l == by) { return (true, json!({"id":format!("launch:{target}"),"existing":true,"delivery":"existing launched-thread report pipeline; no extra subscription"})) } }
        if let Some(w) = self.book.lock().unwrap_or_else(|e| e.into_inner()).on(kind, target).into_iter().find(|w| w.by == by && w.events.join(",") == events.join(",")) { return (true, json!({"id":w.id,"existing":true})) }
        let now = now_s(); let id = hub_id("w", now, self.ag.seq_n());
        let once = a.get("once").and_then(Value::as_bool).unwrap_or(true); let note = a.get("note").and_then(Value::as_str).unwrap_or("");
        let ev = json!({"$":"WakeSet","id":id,"by":by,"kind":kind,"target":target,"events":events,"once":once,"note":note,"at":now});
        self.book.lock().unwrap_or_else(|e| e.into_inner()).apply(&ev.to_string());
        self.ag.commit_events(vec![ev]).await;
        (true, Wake { id, by: by.into(), kind: kind.into(), target: target.into(), events, once, note: note.into(), created: now }.json())
    }
}

#[cfg(test)]
mod poison_tests {
    use super::*;
    /// The hub outlives a panic by design (guard.rs); so must what the panic held. One task that panics with the book, the watched-work switches or the lock
    /// files in hand used to leave them poisoned: every later wake tool, work tool and lock tick panicked in turn, until a restart.
    #[tokio::test] async fn a_panic_holding_the_book_or_the_work_switches_does_not_end_the_tools() {
        let home = crate::plat::tmp::dir("wake-poison");
        std::fs::write(home.join("events.jsonl"), "{\"$\":\"ProjectCreated\",\"id\":\"p1\",\"title\":\"p\",\"root\":\"/tmp\",\"at\":1}\n{\"$\":\"ThreadCreated\",\"id\":\"t1\",\"project\":\"p1\",\"title\":\"a\",\"provider\":\"claude\",\"model\":\"opus\",\"at\":2}\n{\"$\":\"ThreadCreated\",\"id\":\"t2\",\"project\":\"p1\",\"title\":\"b\",\"provider\":\"claude\",\"model\":\"opus\",\"at\":3}\n").unwrap();
        let hub = crate::hub::Hub::start(crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let ag = Agents::start_with(hub, crate::agents::proc::Cli::standin(&home)).await.unwrap();
        let w = Wakes::start(ag.clone()).await;
        let (w2, ag2, ag3) = (w.clone(), ag.clone(), ag.clone());
        assert!(std::thread::spawn(move || { let _g = w2.book.lock().unwrap(); panic!("with the book") }).join().is_err());
        assert!(std::thread::spawn(move || { let _g = ag2.works.lock().unwrap(); panic!("with the switches") }).join().is_err());
        assert!(std::thread::spawn(move || { let _g = ag3.guards.lock().unwrap(); panic!("with the lock files") }).join().is_err());
        assert!(w.book.is_poisoned() && ag.works.is_poisoned() && ag.guards.is_poisoned());
        let (ok, r) = w.call("t1", "wake_on", &json!({"kind":"thread","target":"t2"})).await; assert!(ok, "{r}"); let id = r["id"].as_str().unwrap().to_string();
        let (ok, r) = w.call("t1", "wake_list", &json!({})).await; assert!(ok && r["wakes"].as_array().unwrap().len() == 1, "{r}");
        let (ok, r) = w.call("t1", "wake_cancel", &json!({"id":id})).await; assert!(ok, "{r}");
        let (ok, r) = ag.tool_work_watch("t1", &json!({"kind":"file","target":home.join("never").to_string_lossy()})).await; assert!(ok, "{r}");
        let (ok, r) = ag.tool_work_unwatch("t1", &json!({"id":r["id"]})).await; assert!(ok, "{r}");
        assert!(ag.guard_file("build", "nobody").is_none());
        ag.shutdown();
    }
}

/// The next flag of "plan this turn only" (`plan.once.<thread>`) at a turn's end: "2" (set while a turn ran) counts the next turn, "1" is spent.
pub fn plan_once_next(flag: &str) -> Option<&'static str> { match flag { "2" => Some("1"), "1" => Some(""), _ => None } }
/// A turn of a thread ended: "plan this turn only" set for it puts the thread back to its own mode (plan mode off), once.
pub async fn plan_once_end(ag: &Arc<super::Agents>, th: &str) {
    let (next, t) = { let w = ag.world().await; (plan_once_next(&w.setting(&format!("plan.once.{th}"))), w.threads.get(th).cloned()) };
    let (Some(next), Some(t)) = (next, t) else { return };
    let now = now_s();
    let mut ev = vec![json!({"$":"SettingSet","key":format!("plan.once.{th}"),"value":next,"at":now})];
    if next.is_empty() && t.interaction == "plan" {
        let model = crate::settings::models::sanitize_model_now(&t.provider, &t.model);
        ev.push(json!({"$":"ModesSet","id":th,"runtime":if t.runtime.is_empty() { "full-access".to_string() } else { t.runtime.clone() },"interaction":"default","model":model,"at":now}))
    }
    ag.commit_events(ev).await;
}
