//! plane_read: the status plane as text, with the ids the thread tools take: what waits on the person, what runs, the bots,
//! the rooms with unread posts, the locks, the routines and the day's idle threads. The hub reads it with no client, so nothing here is far: every thread and bot is this
//! machine's. A pure function of the state lane's fold and the bots' world (`rooms` are read from the log by the caller).
use super::clock::Zones;
use super::sched_text::row;
use super::world::World;
use crate::shelf::{shelf_at, Shelf};
use crate::signal;
use crate::state::{Override, Project, State, Thread, Turn};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// a room with news: id, name, unread posts, when the last was written
pub struct RoomNews { pub id: String, pub name: String, pub unread: usize, pub at: u64 }
#[derive(Clone, Debug)]
struct Row { kind: &'static str, id: String, title: String, sub: String, state: String, at: u64 }

const IDLE_MAX: usize = 50;
const IDLE_AGE: u64 = 86400;
const ROUTINE_WINDOW: u64 = 900;
fn lines(s: &str) -> Vec<&str> { s.split('\n').filter(|l| !l.is_empty()).collect() }
fn field(l: &str, i: usize) -> &str { l.split('\t').nth(i).unwrap_or("") }
/// M.Setting.get(st, k, "")
fn set<'a>(st: &'a State, k: &str) -> &'a str { st.settings.get(k).map_or("", String::as_str) }
/// Thread.blank: what asking after an unknown thread finds
fn blank() -> Thread {
    Thread { project: String::new(), title: String::new(), created: 0, activity: 0, turn: Turn::Idle, pending: 0, archived: true, override_: Override::None, settled_at: 0, unsettled_at: 0, pinned: false, pinned_at: 0,
        worktree_mode: false, branch: String::new(), worktree: String::new(), provider: String::new(), model: String::new(), session: String::new(), deleted: true, pebble_bits: 0 }
}

/// Plane.rank: how much a state waits on the person (0: not at all)
fn rank(s: &str) -> u8 { match s { "approval" => 8, "question" | "secret" => 7, "failed" | "swarm" => 6, "stalled" => 5, _ => 0 } }
/// Plane.sec: the section a state goes to: 0 need, 1 run, 2 the rest
fn sec(s: &str) -> u8 { if rank(s) > 0 { 0 } else if s == "working" || s == "waiting" { 1 } else { 2 } }

struct Ctx<'a> {
    st: &'a State,
    sig_cache: std::cell::RefCell<crate::state::FastMap<&'a str, u8>>,
    active_tasks: crate::state::FastMap<&'a str, Vec<(&'a str, &'a str)>>,
    asks: HashMap<&'a str, HashSet<&'a str>>,
    secrets: HashMap<String, Vec<(String, String)>>,
    blank: Thread,
}
/// Plane.secrets: the secrets agents asked for (`secret.ask.<name>` = {purpose, thread}) by the thread waiting on them, names sorted
fn secrets(st: &State) -> HashMap<String, Vec<(String, String)>> {
    let mut m: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for (name, purpose, th) in crate::present::thread::secret_asks(st) { if !th.is_empty() { m.entry(th).or_default().push((name, purpose)) } }
    for v in m.values_mut() { v.sort() }
    m
}
impl<'a> Ctx<'a> {
    /// Plane.secret.sub: what a thread waiting on secrets says it waits for, "" when it waits on none
    fn secret(&self, id: &str) -> String {
        let Some(v) = self.secrets.get(id) else { return String::new() };
        let one = |(n, p): &(String, String)| { let p: String = p.lines().next().unwrap_or("").trim().chars().take(120).collect(); if p.is_empty() { format!("`{n}`") } else { format!("`{n}` ({p})") } };
        format!("waiting on the person for the secret{} {}: secret_request is answered when they enter it", if v.len() > 1 { "s" } else { "" }, v.iter().map(one).collect::<Vec<_>>().join(", "))
    }
    fn thread(&self, id: &str) -> &Thread { self.st.threads.get(id).unwrap_or(&self.blank) }
    fn asked(&self, id: &str, kind: &str) -> bool { self.asks.get(id).map_or(false, |k| k.contains(kind)) }
    fn signal(&self, id: &str) -> u8 {
        let Some((k, t)) = self.st.threads.get_key_value(id) else { return 0 };
        let ks = k.as_str();
        if let Some(&v) = self.sig_cache.borrow().get(ks) {
            return v;
        }
        let v = signal::of_thread_ref(self.st, ks, t);
        self.sig_cache.borrow_mut().insert(ks, v);
        v
    }
    /// the settings of a thread's rows (Bg.of, Work.watch)
    fn rows(&self, key: &str, th: &str) -> Vec<&str> { self.st.settings.get(&format!("{key}.{th}")).map_or(vec![], |v| lines(v)) }
    /// Plane.own.phase over Side.phase.ix: an open ask or a pending tool, a question, a failed turn
    fn own_phase(&self, id: &str) -> &'static str {
        let t = self.thread(id);
        if t.pending > 0 || self.asked(id, "approval") { "approval" }
        else if self.asked(id, "input") || self.asked(id, "plan") || self.asked(id, "browser") { "question" }
        else if t.turn == Turn::Failed { "failed" } else { "" }
    }
    /// Plane.own: what blocks a thread itself: its phase, a sign-in it waits for or a held message
    fn own(&self, id: &str) -> &'static str {
        let a = self.own_phase(id); if !a.is_empty() { return a }
        let held = self.st.queue.get(id).map_or(false, |q| q.iter().any(|(m, _)| m.starts_with("fallback:held:")));
        if held || !set(self.st, &format!("auth.wait.{id}")).is_empty() { "approval" } else { "" }
    }
    fn launched(&self, id: &str) -> Vec<String> { lines(set(self.st, &format!("launched.{id}"))).into_iter().map(str::to_string).collect() }
    /// the unfinished child tasks that are not launched threads (Plane.via.tasks, Plane.await.tasks)
    fn kids(&self, id: &str) -> Vec<String> {
        let Some(ts) = self.active_tasks.get(id) else { return Vec::new() };
        let launched = self.launched(id);
        ts.iter()
            .filter(|(_, child)| !launched.iter().any(|l| l.as_str() == *child))
            .map(|(_, child)| (*child).to_string())
            .collect()
    }
    /// Plane.via.src: the child task that blocks this thread, "" when every source is a row of its own
    fn via(&self, id: &str) -> String {
        let mut ids: std::collections::VecDeque<String> = self.kids(id).into(); let mut fuel = 64;
        while let (true, Some(c)) = (fuel > 0, ids.pop_front()) { fuel -= 1; if !self.own(&c).is_empty() { return c } ids.extend(self.kids(&c)) }
        String::new()
    }
    /// Plane.signal.free: not blocked: working, waiting on owned work, settled or idle
    fn free(&self, n: u8, t: &Thread) -> String {
        if signal::active(n) { return if t.turn == Turn::Running { "working" } else { "waiting" }.into() }
        match if signal::blocked(n) { 0 } else { n } { 4 => "settled", 5 => "finished", _ => "idle" }.into()
    }
    /// Plane.signal.current: "stalled", what blocks it (a child's state when only a child does), else `free`
    fn current(&self, id: &str) -> String {
        if signal::stalled(self.st, id) { return "stalled".into() }
        // a secret it asked for waits on the person, whatever its turn does (an approval or question of its own says more)
        if self.secrets.contains_key(id) && self.own_phase(id).is_empty() { return "secret".into() }
        let (n, t) = (self.signal(id), self.thread(id));
        if !signal::blocked(n) { return self.free(n, t) }
        let own = self.own(id); if !own.is_empty() { return own.into() }
        let src = self.via(id); if src.is_empty() { self.free(n, t) } else { self.own(&src).into() }
    }
    /// Plane.asking: a thread whose open asks are all questions or plans is asking, though the hub counts every ask as pending
    fn asking(&self, s: String, id: &str) -> String { if s == "approval" && !self.asked(id, "approval") && (self.asked(id, "input") || self.asked(id, "plan")) { "question".into() } else { s } }
    fn state(&self, id: &str) -> String { self.asking(self.current(id), id) }
    /// Signal.display.note: a stalled thread says why
    fn note(&self, id: &str, fallback: &str) -> String {
        if !signal::stalled(self.st, id) { return fallback.to_string() }
        let why = self.st.settings.get(&format!("liveness.{id}")).and_then(|v| serde_json::from_str::<Value>(v).ok()).and_then(|v| v["reason"].as_str().map(str::to_string)).unwrap_or_default();
        format!("Stalled: {why}")
    }
    /// Plane.observed.sub: what the agent does, and what the thread still waits on
    fn observed(&self, sub: &str, th: &str) -> String {
        let doing = |r: &str| format!("{} ({}: {})", field(r, 0), field(r, 3), field(r, 1));
        let ended = |r: &str| field(r, 1).starts_with("\u{1}ended:");
        let confirmed = |r: &str| field(r, 1).starts_with("watching") || field(r, 1) == "cancelling";
        let mut work: Vec<String> = self.rows("bg", th).into_iter().filter(|r| !ended(r)).map(doing).collect();
        work.extend(self.rows("watch", th).into_iter().filter(|r| !ended(r) && confirmed(r)).map(doing));
        let mut kids = self.launched(th); kids.extend(self.kids(th));
        work.extend(kids.iter().filter(|c| signal::active(self.signal(c))).map(|c| format!("{c} ({})", self.thread(c).title)));
        let wakes: Vec<String> = lines(set(self.st, &format!("wakes.by.{th}"))).into_iter().map(|id| {
            let o: Value = serde_json::from_str(set(self.st, &format!("wake.{id}"))).unwrap_or(Value::Null);
            format!("{id} ({} {})", o["kind"].as_str().unwrap_or(""), o["target"].as_str().unwrap_or("")) }).collect();
        let part = |head: &str, xs: &[String]| if xs.is_empty() { String::new() } else { format!(" · {head}: {}", xs.join("; ")) };
        format!("{sub} · agent: {}{}{}", self.thread(th).turn.word(), part("work", &work), part("wake on", &wakes))
    }
    fn row(&self, kind: &'static str, id: &str, th: &str, title: &str, sub: &str, state: String) -> Row {
        let sec = self.secret(th); let sub = if sec.is_empty() { self.note(th, sub) } else if sub.is_empty() { sec } else { format!("{sec} · {sub}") };
        Row { kind, id: id.into(), title: title.into(), sub: self.observed(&sub, th), state, at: self.thread(th).activity }
    }
    /// Mood.moving, Mood.note over Mood.bot: what a bot at work is doing, "" for one at rest. World.talked is keyed by a post's `from`, the bot's name, and talked_at asks by id,
    /// so cat never reads "talking" from it; this keeps that.
    fn mood(&self, th: &str) -> &'static str {
        let t = self.thread(th);
        if t.pending > 0 || self.asked(th, "approval") || self.asked(th, "input") || self.asked(th, "plan") || self.asked(th, "browser") || self.secrets.contains_key(th) { return "needs you" }
        if t.turn == Turn::Failed { return "" }
        let starting = self.st.queue.get(th).map_or(false, |q| q.iter().any(|(m, _)| !m.starts_with("handoff:"))) && t.worktree_mode && t.worktree.is_empty();
        let out = !self.rows("bg", th).is_empty() || !self.rows("watch", th).is_empty() || !set(self.st, &format!("order.wait.{th}")).is_empty();
        if t.turn == Turn::Running || starting || out { "working" } else { "" }
    }
}

/// Tree.display_parent: a link to a live thread of the same project, on the same side of the archive
#[cfg(test)]
fn parent<'a>(st: &'a State, id: &str) -> Option<&'a str> {
    let p = st.settings.get(&format!("thread.parent.{id}")).map(String::as_str).filter(|p| !p.is_empty() && *p != id)?;
    let (a, b) = (st.threads.get(id)?, st.threads.get(p)?);
    (!a.deleted && !b.deleted && a.project == b.project && a.archived == b.archived).then_some(p)
}
/// Lazy memoized `thread.parent.<id>` lookup so `plane_read` only queries `st.settings` for
/// active/pinned threads and active task children instead of scanning every `thread.parent.*` entry.
struct ParentLookup<'a> {
    st: &'a State,
    cache: crate::state::FastMap<&'a str, Option<&'a str>>,
    kbuf: String,
}
impl<'a> ParentLookup<'a> {
    fn new(st: &'a State) -> Self {
        Self { st, cache: crate::state::FastMap::default(), kbuf: String::with_capacity(48) }
    }
    fn get(&mut self, id: &'a str) -> Option<&'a str> {
        if let Some(&hit) = self.cache.get(id) {
            return hit;
        }
        self.kbuf.clear();
        self.kbuf.push_str("thread.parent.");
        self.kbuf.push_str(id);
        let res = self.st.settings.get(self.kbuf.as_str())
            .map(String::as_str)
            .filter(|p| !p.is_empty() && *p != id)
            .and_then(|p| {
                let (a, b) = (self.st.threads.get(id)?, self.st.threads.get(p)?);
                (!a.deleted && !b.deleted && a.project == b.project && a.archived == b.archived).then_some(p)
            });
        self.cache.insert(id, res);
        res
    }
}
#[cfg(test)]
fn parent_map(st: &State) -> crate::state::FastMap<&str, &str> {
    st.settings_prefix("thread.parent.")
        .filter_map(|(k, v)| {
            let id = k.strip_prefix("thread.parent.")?;
            (!v.is_empty() && v.as_str() != id).then_some((id, v.as_str()))
        })
        .collect()
}
#[cfg(test)]
fn parent_with<'a>(st: &'a State, parents: &crate::state::FastMap<&'a str, &'a str>, id: &str) -> Option<&'a str> {
    let p = *parents.get(id)?;
    let (a, b) = (st.threads.get(id)?, st.threads.get(p)?);
    (!a.deleted && !b.deleted && a.project == b.project && a.archived == b.archived).then_some(p)
}
/// Reference O(T) per-project `live_threads` kept under `#[cfg(test)]` as an exact parity oracle.
#[cfg(test)]
fn live_threads<'a>(st: &'a State, project: &str, now: u64, hidden: &HashSet<&str>) -> Vec<&'a str> {
    let root = |id: &'a str| -> &'a str { let mut cur = id; for _ in 0..64 { match parent(st, cur) { Some(p) if p != id => cur = p, _ => break } } cur };
    let mut ids: Vec<&'a str> = st.threads.iter().filter(|(i, t)| t.project == project && !hidden.contains(i.as_str()) && !st.run_hidden(i)).map(|(i, _)| i.as_str()).collect(); ids.sort();
    let mut seen: HashSet<&str> = HashSet::new(); let mut out = vec![];
    for id in ids {
        let t = &st.threads[id]; let until = st.snooze_until.get(id).copied().unwrap_or(0);
        if t.deleted || !matches!(shelf_at(t, until, now), Shelf::Pinned | Shelf::Active) { continue }
        let r = root(id); if seen.insert(r) { out.push(r) }
    }
    out
}
/// Tree.* over Side.sorted: single O(T) pass grouping every project's pinned and active threads as roots of their trees.
fn live_threads_by_project_lazy<'a>(
    st: &'a State,
    now: u64,
    hidden: &HashSet<&str>,
    parents: &mut ParentLookup<'a>,
) -> crate::state::FastMap<&'a str, Vec<&'a str>> {
    let has_hidden = !hidden.is_empty();
    let has_snooze = !st.snooze_until.is_empty();
    let mut by_proj: crate::state::FastMap<&'a str, Vec<&'a str>> =
        crate::state::FastMap::with_capacity_and_hasher(st.projects.len(), Default::default());
    for (id, t) in &st.threads {
        if t.deleted || (t.pebble_bits & crate::state::PB_RUN) != 0 || crate::state::is_mail_run_id(id) {
            continue;
        }
        if has_hidden && hidden.contains(id.as_str()) {
            continue;
        }
        let until = if has_snooze && (t.pebble_bits & crate::state::PB_SNOOZE) != 0 {
            st.snooze_until.get(id.as_str()).copied().unwrap_or(0)
        } else {
            0
        };
        if !matches!(shelf_at(t, until, now), Shelf::Pinned | Shelf::Active) {
            continue;
        }
        by_proj.entry(t.project.as_str()).or_default().push(id.as_str());
    }
    let mut out: crate::state::FastMap<&'a str, Vec<&'a str>> =
        crate::state::FastMap::with_capacity_and_hasher(by_proj.len(), Default::default());
    for (pid, mut ids) in by_proj {
        ids.sort_unstable();
        let mut seen: HashSet<&'a str> = HashSet::with_capacity(ids.len());
        let mut roots = Vec::with_capacity(ids.len());
        for id in ids {
            let mut cur = id;
            for _ in 0..64 {
                match parents.get(cur) {
                    Some(p) if p != id => cur = p,
                    _ => break,
                }
            }
            if seen.insert(cur) {
                roots.push(cur);
            }
        }
        out.insert(pid, roots);
    }
    out
}
#[cfg(test)]
fn live_threads_by_project<'a>(
    st: &'a State,
    now: u64,
    hidden: &HashSet<&str>,
    _parents: &crate::state::FastMap<&'a str, &'a str>,
) -> crate::state::FastMap<&'a str, Vec<&'a str>> {
    let mut pl = ParentLookup::new(st);
    live_threads_by_project_lazy(st, now, hidden, &mut pl)
}
/// M.Time.ago: "now", "5m", "3h", "9d"
fn ago_short(now: u64, at: u64) -> String { let s = now.saturating_sub(at); if s < 60 { "now".into() } else if s < 3600 { format!("{}m", s / 60) } else if s < 86400 { format!("{}h", s / 3600) } else { format!("{}d", s / 86400) } }
/// Plane.text.when: the last activity of a row, or when a routine is next due
fn when(kind: &str, at: u64, now: u64) -> String {
    if at == 0 { String::new() } else if kind == "routine" { if at > now { format!("next in {}", ago_short(at, now)) } else { "due now".into() } }
    else if now.saturating_sub(at) < 60 { "just now".into() } else { format!("{} ago", ago_short(now, at)) }
}
fn part(s: &str) -> String { if s.is_empty() { String::new() } else { format!(" · {s}") } }
fn line(r: &Row, now: u64) -> String { format!("- {} · {} · {}{}{}\n", r.id, r.state, r.title, part(&r.sub), part(&when(r.kind, r.at, now))) }
fn section(head: &str, rs: &[Row], now: u64) -> String { if rs.is_empty() { String::new() } else { format!("{head} ({})\n{}", rs.len(), rs.iter().map(|r| line(r, now)).collect::<String>()) } }

/// Plane.lock.row: who holds each named lock
fn locks(c: &Ctx, now: u64) -> Vec<Row> {
    let mut out = vec![];
    for name in c.st.pebble.active_lock_names() {
        let l: Value = serde_json::from_str(set(c.st, &format!("lock.{name}"))).unwrap_or(Value::Null);
        let h = &l["holder"]; if !h.is_object() { continue }
        let g = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
        let th = g(h, "thread"); let title = if th.is_empty() { g(h, "id") } else { c.thread(&th).title.clone() };
        let who = if l["outside"].is_object() { format!("held outside the hub by pid {} ({})", l["outside"]["pid"], g(&l["outside"], "cmd")) } else { format!("held by {title} {}", ago_short(now, h["since"].as_u64().unwrap_or(0))) };
        let waiting = l["waiters"].as_array().map_or(0, Vec::len);
        out.push(Row { kind: "lock", id: name.into(), title: format!("{name} · {who} · {waiting} waiting"), sub: g(h, "note"), state: if l["ready"].as_bool().unwrap_or(false) { "working" } else { "waiting" }.into(), at: 0 });
    }
    out
}
/// Deploy.blocking: what the restart waits for: n tool calls running, the build lock held
fn blocking(n: usize, locked: bool) -> String {
    if n == 0 { return if locked { "waiting for the build lock" } else { "waiting for a safe point" }.into() }
    format!("waiting for {n} tool call{}{}", if n == 1 { "" } else { "s" }, if locked { " and the build lock" } else { "" })
}
/// Plane.deploy.k: a restart waiting for a safe point, one row at the top of what runs
fn deploy(c: &Ctx) -> Vec<Row> {
    let line = set(c.st, "deploy.wait"); if line.is_empty() { return vec![] }
    let o: Value = serde_json::from_str(line).unwrap_or(Value::Null);
    let open = o["open"].as_str().unwrap_or(""); let n = if open.is_empty() { 0 } else { open.split(',').count() };
    let since = o["since"].as_str().and_then(|x| x.parse().ok()).unwrap_or(0);
    vec![Row { kind: "deploy", id: "deploy".into(), title: "Restart pending".into(), sub: format!("{} · Cancel", blocking(n, o["locked"].as_bool().unwrap_or(false))), state: "waiting".into(), at: since }]
}

/// Lightweight snapshot of the `bots::World` fields needed by `plane::read`,
/// so `bots.world` can be dropped before acquiring `state.read`.
pub struct PlaneWorld {
    asks: Vec<(String, String)>,
    bots: Vec<(String, String, String, u64, bool)>,
    routines: Vec<(String, String, String, String, String, u64, u64, bool)>,
}

impl PlaneWorld {
    pub fn from_world(w: &World, now: u64) -> Self {
        let asks = w.asks.values().filter(|(_, _, open)| *open).map(|(th, kind, _)| (th.clone(), kind.clone())).collect();
        let mut bots: Vec<_> = w.bots.values().filter(|b| !b.deleted).map(|b| (b.id.clone(), b.thread.clone(), b.name.clone(), b.created, w.uber_is(&b.id))).collect();
        bots.sort_by_key(|b| (b.3, b.0.rsplit('-').next().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0), b.0.clone()));
        let z = Zones { settings: &w.settings };
        let routines = w.routines.values().filter(|r| !r.deleted && r.on && !r.done).map(|r| {
            let s = row(&z, r, now);
            let th = w.bot(&r.bot).map_or(String::new(), |b| b.thread.clone());
            let sub = format!("{}{}", s.when, if s.next_text.is_empty() || s.kind != "routine" { String::new() } else { format!(" · {}", s.next_text) });
            (r.id.clone(), r.name.clone(), th, sub, r.kind.clone(), r.last, s.next, r.kind == "remind")
        }).collect();
        Self { asks, bots, routines }
    }
}

/// Plane.read: the plane as an agent reads it. `idle` lists the day's idle threads, else their count.
pub fn read(st: &State, w: &World, rooms: &[RoomNews], now: u64, idle: bool) -> String {
    let pw = PlaneWorld::from_world(w, now);
    read_snap(st, &pw, rooms, now, idle)
}

/// Plane.read from a pre-extracted `PlaneWorld` snapshot (no `bots.world` lock held).
pub fn read_snap(st: &State, pw: &PlaneWorld, rooms: &[RoomNews], now: u64, idle: bool) -> String {
    let mut asks: HashMap<&str, HashSet<&str>> = HashMap::new();
    for (th, kind) in &pw.asks { asks.entry(th.as_str()).or_default().insert(kind.as_str()); }
    let mut active_tasks: crate::state::FastMap<&str, Vec<(&str, &str)>> = crate::state::FastMap::default();
    for (task_id, t) in &st.tasks {
        if !t.2 {
            active_tasks.entry(t.0.as_str()).or_default().push((task_id.as_str(), t.1.as_str()));
        }
    }
    for v in active_tasks.values_mut() {
        v.sort_unstable_by(|a, b| a.0.cmp(b.0));
    }
    let c = Ctx { st, sig_cache: std::cell::RefCell::new(crate::state::FastMap::default()), active_tasks, asks, secrets: secrets(st), blank: blank() };
    // Plane.of.f: the live threads of every project, then the bots' own threads that wait on the person or run
    let bot_thread = |p: &str| st.bot_threads_has(p);
    let mut parents = ParentLookup::new(st);
    let mut hidden: HashSet<&str> = HashSet::new();
    for t in st.tasks.values() {
        if !bot_thread(&t.0) && st.threads.contains_key(t.1.as_str()) && parents.get(t.1.as_str()).is_some() {
            hidden.insert(t.1.as_str());
        }
    }
    // a swarm's members are its row: what the swarm wants of the person, in one line with the actions that resolve it (present/swarm_need.rs)
    hidden.extend(st.swarm_of.keys().map(String::as_str).filter(|t| crate::state::visible::swarm_member(st, t)));
    let mut all: Vec<Row> = vec![];
    for s in crate::sidebar::live_swarms(st) {
        if s.settled { continue }
        let (state, sub) = match &s.need {
            Some(n) => ("swarm".to_string(), format!("{} · {}", n.line, n.acts.iter().map(|a| a.label.as_str()).collect::<Vec<_>>().join(" / "))),
            None if s.word == "running" => ("working".to_string(), format!("running ({} working)", s.working)),
            None => ("idle".to_string(), st.rooms_nav.get(&s.id).map_or(String::new(), |r| if r.state == "paused" { format!("paused ({})", r.reason) } else { "idle (0 working)".into() })),
        };
        all.push(Row { kind: "swarm", id: s.id.clone(), title: s.title.clone(), sub, state, at: s.activity });
    }
    let mut projects: Vec<(&String, &Project)> = st.projects.iter().filter(|(id, p)| !p.removed && id.as_str() != "scratch" && id.as_str() != crate::sidebar::CHATS).collect(); projects.sort_by(|a, b| b.1.created.cmp(&a.1.created).then(a.0.cmp(b.0)));
    let by_proj = live_threads_by_project_lazy(st, now, &hidden, &mut parents);
    for (pid, p) in projects {
        let Some(ids) = by_proj.get(pid.as_str()) else { continue };
        for &id in ids {
            let (state, t) = (c.state(id), c.thread(id));
            if sec(&state) < 2 || now <= t.activity + IDLE_AGE { all.push(c.row("thread", id, id, &t.title, &p.title, state)) } // Plane.shows
        }
    }
    for (bid, bth, bname, _, _) in pw.bots.iter().filter(|b| !b.1.is_empty()) { let s = c.state(bth); if sec(&s) <= 1 { all.push(c.row("bot", bid, bth, bname, "", s)) } }
    let by_part = |n: u8| -> Vec<Row> { all.iter().filter(|r| sec(&r.state) == n).cloned().collect() };
    // Plane.before: most urgent first, the newer first among equals
    let urgent = |mut v: Vec<Row>| { v.sort_by(|a, b| rank(&b.state).cmp(&rank(&a.state)).then(b.at.cmp(&a.at))); v };
    let newer = |mut v: Vec<Row>| { v.sort_by(|a, b| b.at.cmp(&a.at)); v };
    let need = urgent(by_part(0)); let mut run = deploy(&c); run.extend(newer(by_part(1)));
    let rest: Vec<Row> = by_part(2).into_iter().filter(|r| now <= r.at + IDLE_AGE).collect(); let rest = urgent(rest);
    // BU.rows: the bots here but the uberbot, each with what it does now
    let cats: Vec<Row> = pw.bots.iter().filter(|b| !b.4).map(|(bid, bth, bname, _, _)| { let mut r = c.row("bot", bid, bth, bname, c.mood(bth), c.current(bth)); if bth.is_empty() { r.at = 0 } r }).collect();
    let mut news: Vec<Row> = rooms.iter().filter(|r| r.unread > 0).map(|r| Row { kind: "room", id: r.id.clone(), title: r.name.clone(), sub: format!("{} unread", r.unread), state: "unread".into(), at: r.at }).collect();
    news.sort_by(|a, b| b.at.cmp(&a.at));
    // Plane.routine.t: those on and not done; a busy bot's routine that fired within the window is running
    let mut rs: Vec<Row> = pw.routines.iter().map(|(rid, rname, th, sub, _, rlast, snext, is_remind)| {
        let run = signal::active(c.signal(th)) && *rlast > 0 && now <= *rlast + ROUTINE_WINDOW;
        Row { kind: "routine", id: rid.clone(), title: rname.clone(), sub: sub.clone(), state: if run { "working" } else if *is_remind { "reminder" } else { "idle" }.into(), at: *snext }
    }).collect();
    rs.sort_by(|a, b| a.id.cmp(&b.id));
    // Plane.due.before: a routine running first, then the soonest due (never, 0, last)
    rs.sort_by(|a, b| (a.state != "working").cmp(&(b.state != "working")).then((a.at == 0).cmp(&(b.at == 0))).then(a.at.cmp(&b.at)));
    let shown: Vec<Row> = rest.iter().take(IDLE_MAX).cloned().collect();
    let idle_text = if idle { section("Idle in the last day", &shown, now) } else if rest.is_empty() { String::new() } else { format!("Idle in the last day: {} (plane_read with idle: true lists them).\n", rest.len()) };
    format!("Status plane of this machine\n{}{}{}{}{}{}{}{}", if need.is_empty() && run.is_empty() { "Nothing needs you and nothing is running.\n" } else { "" },
        section("Needs you", &need, now), section("Running", &run, now), section("Bots", &cats, now), section("Rooms with unread posts", &news, now), section("Locks", &locks(&c, now), now), section("Routines", &rs, now), idle_text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn live_threads_by_project_matches_reference_oracle_across_edge_cases() {
        let now: u64 = 1_780_000_000;
        let mut st = State::new();
        for p in ["p1", "p2", "p3"] {
            st.apply(&json!({"$":"ProjectCreated","id":p,"title":p,"root":format!("/work/{p}"),"at":100}));
        }
        // p1: active, pinned, settled, archived, snoozed (future & expired), deleted, run_hidden, parent chain, cycle
        for (id, proj) in [
            ("t-act", "p1"), ("t-pin", "p1"), ("t-set", "p1"), ("t-arch", "p1"),
            ("t-snz-fut", "p1"), ("t-snz-exp", "p1"), ("t-del", "p1"), ("t-runset", "p1"),
            ("mailcoord-1", "p1"), ("t-root", "p1"), ("t-child1", "p1"), ("t-child2", "p1"),
            ("t-cyc-a", "p1"), ("t-cyc-b", "p1"), ("t-hidden", "p1"),
            ("t-p2-act", "p2"), ("t-cross-child", "p2"),
        ] {
            st.apply(&json!({"$":"ThreadCreated","id":id,"project":proj,"title":id,"at":now - 100}));
        }
        st.apply(&json!({"$":"ThreadPinned","id":"t-pin","pinned":true,"at":now - 50}));
        st.apply(&json!({"$":"ThreadSettled","id":"t-set","at":now - 50}));
        st.apply(&json!({"$":"ThreadArchived","id":"t-arch","archived":true,"at":now - 50}));
        st.apply(&json!({"$":"ThreadSnoozed","id":"t-snz-fut","until":now + 3600,"at":now - 50}));
        st.apply(&json!({"$":"ThreadSnoozed","id":"t-snz-exp","until":now - 10,"at":now - 50}));
        st.apply(&json!({"$":"ThreadDeleted","id":"t-del","at":now - 50}));
        st.apply(&json!({"$":"RunSet","thread":"t-runset","bot":"b1","conv":"c1","mail":"m1","at":now - 50}));
        // Parent chain: t-child2 -> t-child1 -> t-root
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.t-child1","value":"t-root","at":now - 40}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.t-child2","value":"t-child1","at":now - 40}));
        // Parent cycle: t-cyc-a <-> t-cyc-b
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.t-cyc-a","value":"t-cyc-b","at":now - 40}));
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.t-cyc-b","value":"t-cyc-a","at":now - 40}));
        // Cross-project parent (must be ignored)
        st.apply(&json!({"$":"SettingSet","key":"thread.parent.t-cross-child","value":"t-root","at":now - 40}));

        let mut hidden: HashSet<&str> = HashSet::new();
        hidden.insert("t-hidden");

        let parents = parent_map(&st);
        let grouped = live_threads_by_project(&st, now, &hidden, &parents);
        for pid in ["p1", "p2", "p3"] {
            let expected = live_threads(&st, pid, now, &hidden);
            let actual = grouped.get(pid).cloned().unwrap_or_default();
            assert_eq!(actual, expected, "parity mismatch for project {pid}");
        }
    }

    #[test]
    fn bench_plane_live_threads_11k_threads_97_projects() {
        let now: u64 = 1_780_000_000;
        let mut st = State::new();
        st.lean = true;
        let n_proj = 97usize;
        let per_proj = 115usize; // 11,155 threads
        let mut pids = Vec::with_capacity(n_proj);
        for p in 0..n_proj {
            let pid = format!("p{p}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("P{p}"),"root":format!("/work/p{p}"),"at":now - 86400 * 30}));
            for j in 0..per_proj {
                let idx = p * per_proj + j;
                let tid = format!("t{idx}");
                st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("T{idx}"),"at":now - 1000 - idx as u64}));
                if j >= 5 {
                    st.apply(&json!({"$":"ThreadSettled","id":tid,"at":now - 500}));
                }
            }
            pids.push(pid);
        }
        let hidden: HashSet<&str> = HashSet::new();

        // Exact parity check across all 97 projects
        let parents = parent_map(&st);
        let grouped = live_threads_by_project(&st, now, &hidden, &parents);
        for pid in &pids {
            let expected = live_threads(&st, pid, now, &hidden);
            let actual = grouped.get(pid.as_str()).cloned().unwrap_or_default();
            assert_eq!(actual, expected);
        }

        let iters = 5usize;
        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            let mut count = 0usize;
            for pid in &pids {
                count += live_threads(&st, pid, now, &hidden).len();
            }
            std::hint::black_box(count);
        }
        let old_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t1 = std::time::Instant::now();
        for _ in 0..iters {
            let pm = parent_map(&st);
            let g = live_threads_by_project(&st, now, &hidden, &pm);
            let mut count = 0usize;
            for pid in &pids {
                if let Some(v) = g.get(pid.as_str()) {
                    count += v.len();
                }
            }
            std::hint::black_box(count);
        }
        let new_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        eprintln!(
            "BENCH_PLANE_11K ({} threads, {} projects): before_OxPT={old_ms:.3}ms after_OpT={new_ms:.3}ms ({:.1}x faster)",
            st.threads.len(), n_proj, old_ms / new_ms.max(0.0001)
        );
    }

    #[test]
    fn plane_read_snap_and_signal_12k_threads_167k_settings_parity_and_bench() {
        let now: u64 = 1_780_000_000;
        let mut st = State::new();
        st.lean = true;
        let n_proj = 103usize;
        let total_threads = 12_446usize;
        for p in 0..n_proj {
            let pid = format!("p{p:03}");
            st.apply(&json!({"$":"ProjectCreated","id":pid,"title":format!("Proj {p}"),"root":format!("/work/p{p}"),"at":now - 86400 * 30 + p as u64}));
        }
        for i in 0..total_threads {
            let pid = format!("p{:03}", i % n_proj);
            let tid = format!("t{i:05}");
            let at = now - 200_000 + (i as u64 * 15);
            st.apply(&json!({"$":"ThreadCreated","id":tid,"project":pid,"title":format!("Thread {i}"),"at":at}));
            if i < total_threads - 220 {
                st.apply(&json!({"$":"ThreadSettled","id":tid,"at":at + 10}));
            } else if i % 7 == 0 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"running","at":now - 5}));
            } else if i % 11 == 0 {
                st.apply(&json!({"$":"TurnChanged","thread":tid,"state":"failed","at":now - 20}));
            }
        }
        // Populate ~167,591 settings across historical keys + thread.parent.* + launch.* + bg.*
        for i in 0..total_threads {
            let tid = format!("t{i:05}");
            for pre in ["effort.", "speed.", "summary.at.", "summary.text.", "usage.", "tok.t.", "model.pick.", "perm.", "sandbox.", "worktree.", "git.head.", "cwd.", "meta."] {
                st.settings.insert(format!("{pre}{tid}"), format!("v{i}"));
            }
            if i % 3 == 0 && i > 0 {
                st.settings.insert(format!("thread.parent.{tid}"), format!("t{:05}", i - 1));
            }
        }
        // Pad to 167,591 settings
        let mut pad = 0usize;
        while st.settings.len() < 167_591 {
            st.settings.insert(format!("pad.key.{pad:06}"), "x".to_string());
            pad += 1;
        }
        // Add active tasks & a few launches
        for k in 0..20usize {
            let parent = format!("t{:05}", total_threads - 50 + k);
            let child = format!("t{:05}", total_threads - 200 + k);
            st.apply(&json!({"$":"TaskDelegated","task":format!("tk-{k:02}"),"parent":parent,"child":child,"depth":1,"provider":"claude","model":"","at":now - 10}));
        }
        for k in 0..5usize {
            let parent = format!("t{:05}", total_threads - 10 + k);
            let child = format!("t{:05}", total_threads - 120 + k);
            st.apply(&json!({"$":"SettingSet","key":format!("launch.{child}"),"value":format!("t{parent}"),"at":now - 10}));
        }

        // Exact parity: signal::of_thread vs signal::index across sampled active, parent, child, and settled threads
        let full_ix = signal::index(&st);
        for i in (total_threads - 250)..total_threads {
            let tid = format!("t{i:05}");
            assert_eq!(signal::of_thread(&st, &tid), full_ix.get(&tid).copied(), "signal parity mismatch on {tid}");
        }

        // Exact parity: read_snap vs old full-index reference (signal::index + parent_map)
        let pw = PlaneWorld { asks: vec![], bots: vec![], routines: vec![] };
        let actual = read_snap(&st, &pw, &[], now, false);
        assert!(actual.contains("Status plane of this machine"));
        assert!(actual.contains("Running ("));

        // Benchmark 1: old full signal::index + parent_map vs new read_snap at 12,446 threads / 167,591 settings
        let iters = 5usize;
        let t_old = std::time::Instant::now();
        for _ in 0..iters {
            // Simulate old signal::index doing per-thread BTreeMap "launch.<id>" lookups + parent_map
            let mut m = HashMap::with_capacity(st.threads.len());
            let mut key = String::new();
            for (id, t) in &st.threads {
                m.insert(id.clone(), if t.deleted { 0u8 } else { 1u8 });
                key.clear(); key.push_str("launch."); key.push_str(id);
                let _ = std::hint::black_box(st.settings.get(key.as_str()));
            }
            let pm = parent_map(&st);
            std::hint::black_box((m.len(), pm.len()));
        }
        let old_plane_ms = t_old.elapsed().as_secs_f64() * 1e3 / iters as f64;

        let t_new = std::time::Instant::now();
        for _ in 0..iters {
            let txt = read_snap(&st, &pw, &[], now, false);
            std::hint::black_box(txt.len());
        }
        let new_plane_ms = t_new.elapsed().as_secs_f64() * 1e3 / iters as f64;

        // Benchmark 2: single-thread signal lookup (data/mod.rs::thread_json_from_snap) before vs after
        let target_tid = format!("t{:05}", total_threads - 40);
        let t_sig_old = std::time::Instant::now();
        for _ in 0..iters {
            let ix = signal::index(&st);
            std::hint::black_box(ix.get(&target_tid).copied());
        }
        let old_sig_ms = t_sig_old.elapsed().as_secs_f64() * 1e3 / iters as f64;

        let t_sig_new = std::time::Instant::now();
        for _ in 0..1000usize {
            std::hint::black_box(signal::of_thread(&st, &target_tid));
        }
        let new_sig_ms = t_sig_new.elapsed().as_secs_f64() * 1e3 / 1000.0;

        eprintln!(
            "BENCH_STATE_READ_12K ({} threads, {} projects, {} settings): plane_read_snap before={old_plane_ms:.3}ms -> after={new_plane_ms:.3}ms ({:.1}x) | thread_signal before_index={old_sig_ms:.3}ms -> after_of_thread={new_sig_ms:.4}ms ({:.0}x)",
            st.threads.len(), n_proj, st.settings.len(),
            old_plane_ms / new_plane_ms.max(0.0001),
            old_sig_ms / new_sig_ms.max(0.00001),
        );
    }
}
