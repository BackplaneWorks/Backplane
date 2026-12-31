//! Swarms across the owner's linked machines (docs/SWARM.md, "Across machines").
//!
//! **One home, many replicas.** The machine a swarm is started on is its *home*: the only place a post is ordered, a guard decides, a claim's lock is
//! granted and the budget is counted. A member on another machine is `thread:<link>~<id>` there. Every other machine with a member holds a *replica*
//! of the room under the same id (`room.home.<room>` names the link to its home): the same posts in the same order, the members, the claims, the
//! state. A replica decides nothing: a member's `room_post` there is asked of the home, and what the home logged comes back with the next sync. So two
//! machines can never both grant one file, and no guard counts a post twice.
//!
//! What travels (signed `/far/rpc` between the owner's own machines, `Bots::far_received`):
//!   `bots.swarm_join`  home -> replica   make the replica (or add to it) and start one member thread there; started once per `lk`
//!   `bots.swarm_adopt` home -> replica   the same for a thread that is there already (bots/adopt.rs): `look` asks what it is, else it joins with its
//!                                        brief. A request of its own, so a machine that does not know it refuses instead of starting a new thread
//!   `bots.swarm_sync`  home -> replica   the room as it is (state, members, claims, need) and the posts after the one the replica said it has;
//!                                        the answer says what the replica has now (`have`, `n`, `digest`) and its members' live states and usage
//!   `bots.swarm_post`  replica -> home   a member's (or the person's) post, with the id it keeps on every try (`msg`): logged once
//!   `bots.swarm_state` replica -> home   its members' live states and usage, when a turn starts or ends
//!   `bots.swarm_act`   replica -> home   the person's pause, resume, stop, add (`adopt` with an existing thread) or remove, done on the home
//!   `bots.swarm_tell`  home -> replica   a note for one member thread (a retry, a claim that lapsed)
//!
//! **Idempotent, in order.** A sync carries `after`, the post the home believes the replica has; a replica that has something else answers with what
//! it has and takes nothing, and the home sends again from there. A post is stored once by its id, so a sync that comes twice changes nothing. The
//! answer's count and digest of ids are compared with the home's: when they differ (a deleted post, a replica restored from a backup) the home sends
//! the ids themselves and the replica drops what the home does not have and names what it lacks.
//!
//! **Away and back.** Nothing is dropped while a machine is away. The home keeps one sender per (room, machine) that tries again (2 s doubling to
//! 30 s, and at once when that machine is heard from); the minute tick starts it again after a restart. A replica keeps what its members post in a
//! durable outbox (`room.out.<room>.<msg>`), in order, shown on its board as waiting, sent when the home answers. A claim made while the home is away
//! is *not* granted: its answer says to wait for the grant.
//!
//! **Leases.** A remote member's lock on the home is a party of kind `far` with a lease (`agents/locks.rs`, 15 min) the home renews each time that
//! machine reports. A replica that has not reached its home for 10 min tells its members their claims are suspended, five minutes before the home
//! lets them go: the holder stops before the next one starts.
use super::{far::gs, gate::Budget, post::RoomRef, rpc::{now_s, Bots}, swarm::{ThreadInfo, Who}, world::{Room, World, THREAD}};
use crate::net::far;
use serde_json::{json, Value};
use std::{collections::{HashMap, HashSet}, sync::{Arc, Mutex}};

pub const JOIN: &str = "bots.swarm_join";
pub const ADOPT: &str = "bots.swarm_adopt";
pub const SYNC: &str = "bots.swarm_sync";
pub const POST: &str = "bots.swarm_post";
pub const STATE: &str = "bots.swarm_state";
pub const ACT: &str = "bots.swarm_act";
pub const TELL: &str = "bots.swarm_tell";
const IMAGE: &str = "bots.swarm_image";
pub const METHODS: [&str; 8] = [IMAGE, JOIN, ADOPT, SYNC, POST, STATE, ACT, TELL];

/// In a forwarded `add`: the member is to run on the machine that asks.
pub const CALLER: &str = "=caller";
/// A machine not heard from for this long is shown `offline` (before that: `reconnecting`).
pub const OFFLINE_AFTER: u64 = 60;
/// A machine that came back is said to be back, and whether all is caught up, on the board for this long.
pub const BACK_SHOWN: u64 = 45;
/// A replica that has not reached its home this long tells its members their claims are suspended (the home lets them go at `FAR_LEASE`, later).
pub const SUSPEND_AFTER: u64 = 600;
/// The most a sync carries of posts, in bytes of their JSON (the route takes 256 KiB).
const CHUNK: usize = 120 << 10;
/// The most ids an anti-entropy pass names.
const IDS_MAX: usize = 5000;

const NAME_KEY: &str = "room.xname.";
pub fn me_key(room: &str) -> String { format!("room.xme.{room}") }
fn home_key(room: &str) -> String { format!("room.home.{room}") }
fn out_prefix(room: &str) -> String { format!("room.out.{room}.") }
fn xused_key(room: &str, link: &str) -> String { format!("room.xused.{room}.{link}") }
fn set(k: &str, v: &str, at: u64) -> Value { json!({"$":"SettingSet","key":k,"value":v,"at":at}) }

/// Whether a machine answers: `Live`, or not since `since` (`Reconnecting` for the first `OFFLINE_AFTER` seconds, then `Offline`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reach { Live, Reconnecting(u64), Offline(u64) }
impl Reach {
    pub fn word(&self) -> &'static str { match self { Reach::Live => "live", Reach::Reconnecting(_) => "reconnecting", Reach::Offline(_) => "offline" } }
    pub fn since(&self) -> u64 { match self { Reach::Live => 0, Reach::Reconnecting(s) | Reach::Offline(s) => *s } }
    pub fn up(&self) -> bool { matches!(self, Reach::Live) }
}
/// Open boards are drawn again when a swarm's other machine goes away or comes back (`x_marks`): nothing in the log says so, and a board that
/// nobody posts to would go on saying "live". Looked at every `WATCH_EVERY` seconds; ends with the hub.
pub const WATCH_EVERY: u64 = 2;
pub async fn x_watch(me: std::sync::Weak<Bots>) {
    let mut before: Option<HashMap<String, String>> = None;
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(WATCH_EVERY)).await;
        let Some(b) = me.upgrade() else { return };
        // (a hub with no swarm across machines reads nothing here: reading the world folds what is new in the log, which is not this loop's to hurry)
        if !b.xs.spans.load(std::sync::atomic::Ordering::Relaxed) { continue }
        let now = b.x_marks().await;
        if before.as_ref().is_some_and(|w| *w != now) { b.hub.bump_views() }
        before = Some(now);
    }
}
/// The reach of a machine whose requests have failed since `fail_since` (0: the last one was answered).
pub fn reach_of(fail_since: u64, now: u64) -> Reach {
    if fail_since == 0 { Reach::Live } else if now.saturating_sub(fail_since) < OFFLINE_AFTER { Reach::Reconnecting(fail_since) } else { Reach::Offline(fail_since) }
}

/// A thread id as it is written for another machine: this machine's own and the receiver's (`<link>~<id>` here) stay as they are (the receiver
/// renames them: `thread_in`); a third machine's is named by that machine's id (`=<mid>~<id>`), a link id being made per pair.
pub fn thread_out(th: &str, to_link: &str, mid_of: impl Fn(&str) -> Option<String>) -> String {
    if !far::is(th) || far::link(th) == to_link { return th.to_string() }
    match mid_of(&far::link(th)) { Some(mid) => format!("={mid}~{}", far::local(th)), None => th.to_string() }
}
/// A thread id from the machine at `link` as this machine names it: its own threads become `<link>~<id>`, ours (`<link>~<id>` there) lose the
/// link, a third machine's (`=<mid>~<id>`) is named through our link to it when there is one (else kept: shown, never woken).
pub fn thread_in(th: &str, link: &str, link_of_mid: impl Fn(&str) -> Option<String>) -> String {
    if let Some(rest) = th.strip_prefix('=') { if let Some((mid, id)) = rest.split_once('~') { return match link_of_mid(mid) { Some(l) => far::id(&l, id), None => th.to_string() } } }
    far::sender(link, th)
}
/// The count and digest of a set of post ids (order does not matter: a replica that lacks one in the middle differs as much as one at the end).
pub fn digest(ids: impl Iterator<Item = impl AsRef<str>>) -> (u64, u64) {
    let (mut n, mut d) = (0u64, 0u64);
    for id in ids { n += 1; d = d.wrapping_add(crate::ckpt::fnv(id.as_ref().as_bytes()).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1) }
    (n, d)
}
/// The seconds before the next try after `fails` failed ones in a row: 2, 4, 8, 16, then 30.
pub fn backoff(fails: u32) -> u64 { (1u64 << fails.clamp(1, 5)).min(30) }
/// The id a forwarded post is logged under on the home: the same for every try of one `msg` from one machine.
pub fn post_id(link: &str, msg: &str) -> String { format!("p{link}.{msg}") }

fn synthesis(post: &Value) -> Option<(&str, &str)> {
    post["tags"].as_array()?.iter().any(|tag| tag == "synthesis")
        .then(|| (gs(post, "from"), gs(post, "text")))
}

fn end_synthesis<'a>(payload: &'a Value, fresh: &'a [Value]) -> Option<(&'a str, &'a str)> {
    let summary = &payload["synthesis"];
    fresh.iter().rev().find_map(synthesis)
        .or_else(|| Some((summary["from"].as_str()?, summary["text"].as_str()?)))
}
/// `name@machine`, the way a member elsewhere is written everywhere (a member here is its bare name).
/// A line the home wrote about the members (a join, a guard's pause, a lapse), as a copy reads it: the home names its own members bare and
/// this machine's `name@<this machine>`; here it is the other way round. `mine`: the members that run here; `theirs`: the home's own; `me`: this
/// machine as the home calls it; `home`: the home as this machine calls it. A bare name is only taken for a member where a name stands (after
/// "with", "by", a comma..., or before "'s", " joined"...): "15 minutes" is not the member `minutes`. What follows " Goal: " is the person's text.
pub fn relabel(text: &str, me: &str, home: &str, mine: &[String], theirs: &[String]) -> String {
    let (head, tail) = match text.find(" Goal: ") { Some(i) => text.split_at(i), None => (text, "") };
    let mut s = head.to_string();
    if !me.is_empty() { let mut m: Vec<&String> = mine.iter().collect(); m.sort_by(|a, b| b.len().cmp(&a.len()));
        for n in m { s = s.replace(&format!("{n}@{me}"), n) } }
    if !home.is_empty() {
        let is_name = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
        let mut t: Vec<&String> = theirs.iter().filter(|n| !n.is_empty()).collect(); t.sort_by(|a, b| b.len().cmp(&a.len()));
        let mut out = String::new(); let mut i = 0;
        'scan: while i < s.len() {
            let at_start = s[..i].chars().next_back().map_or(true, |c| !is_name(c) && c != '@');
            if at_start { for n in &t {
                if !s[i..].starts_with(n.as_str()) { continue }
                let after = &s[i + n.len()..]; if after.chars().next().map_or(false, |c| is_name(c) || c == '@') { continue }
                let before = &s[..i];
                let lead = before.is_empty() || [", ", "with ", "by ", "for ", "is ", "and ", ": "].iter().any(|p| before.ends_with(p));
                let trail = ["'s", " joined", " left", " posted", " was removed", " did not"].iter().any(|p| after.starts_with(p));
                if lead || trail { out.push_str(&format!("{n}@{home}")); i += n.len(); continue 'scan }
            } }
            let c = s[i..].chars().next().unwrap(); out.push(c); i += c.len_utf8();
        }
        s = out;
    }
    s + tail
}
pub fn label(name: &str, machine: &str) -> String { if machine.is_empty() { name.to_string() } else { format!("{name}@{machine}") } }

/// What a machine last said of one member thread there.
#[derive(Clone, Debug, Default)]
pub struct Seen { pub info: ThreadInfo, pub at: u64, /// (a replica: not reachable from the home since)
    pub off: u64 }
#[derive(Default)]
struct SyncSt { running: bool, dirty: bool, have: Option<String>, ids: bool, /** (an ended swarm: this machine has all of it, the tick leaves it be) */ level: bool }
#[derive(Default, Clone)]
struct Ids { len: usize, last_line: usize, n: u64, digest: u64, last: String, all: Vec<String> }

/// Where a member may run, as every client's picker draws it (`linked`: each `{link, name, state}`): This machine, then each linked one; one that does
/// not answer says so (`note`) and cannot be picked (`ok` false). Empty with none linked: no choice is shown.
pub fn places(linked: &[Value]) -> Vec<Value> {
    if linked.is_empty() { return vec![] }
    let mut v = vec![json!({"label":"This machine","value":"","note":"","ok":true})];
    for m in linked { let st = gs(m, "state");
        v.push(json!({"label":gs(m, "name"),"value":gs(m, "link"),"note":match st { "offline" => "offline", "reconnecting" => "reconnecting…", _ => "" },"ok":st != "offline"})); }
    v
}
/// How long a machine was away, in words: "under a minute", "3 minutes", "2 hours".
pub fn away_for(secs: u64) -> String {
    let n = |v: u64, w: &str| format!("{v} {w}{}", if v == 1 { "" } else { "s" });
    if secs < 60 { "under a minute".into() } else if secs < 3600 { n(secs / 60, "minute") } else if secs < 86400 { n(secs / 3600, "hour") } else { n(secs / 86400, "day") }
}

/// What this machine keeps of the swarms it shares (in memory: a restart asks again and is told again).
#[derive(Default)]
pub struct XState {
    /// a board that spans machines has been read here (`x_board` said something): until then `x_watch` leaves the world alone
    spans: std::sync::atomic::AtomicBool,
    /// home: the sender of each (room, link)
    sync: Mutex<HashMap<(String, String), SyncSt>>,
    /// the members elsewhere, as last reported: thread id here (`<link>~<id>`) -> what was said
    seen: Mutex<HashMap<String, Seen>>,
    /// each link: when its requests began to fail (0: answered), and when it was last heard from
    contact: Mutex<HashMap<String, (u64, u64)>>,
    /// each link's name as last listed: a machine that has been away a while leaves the machine list (the finder stops listing it), and the
    /// board goes on calling it by its name, not by its link
    names: Mutex<HashMap<String, String>>,
    /// replica: the outboxes being sent, and the rooms whose members were told their claims are suspended
    draining: Mutex<HashSet<String>>, suspended: Mutex<HashSet<String>>,
    /// replica: the swarm's usage as the home counts it
    used: Mutex<HashMap<String, Budget>>,
    ids: Mutex<HashMap<String, Ids>>,
    /// each link that came back after not answering: (when it came back, when it had stopped answering); the board says so for `BACK_SHOWN`
    back: Mutex<HashMap<String, (u64, u64)>>,
    /// a machine was heard from: every sender that waits tries now
    wake: tokio::sync::Notify,
    /// home: the claims being put right (one pass at a time)
    fixing: tokio::sync::Mutex<()>,
}

impl XState {
    /// a swarm's usage as its home last said it (a copy's board)
    pub fn used_of(&self, room: &str) -> Option<Budget> { self.used.lock().unwrap().get(room).copied() }
}

fn info_json(th: &str, i: &ThreadInfo) -> Value { json!({"thread":th,"turn":i.turn,"asking":i.asking,"busy":i.busy,"gone":i.gone,"settled":i.settled,"provider":i.provider,"model":i.model,"title":i.title,"why":i.why}) }
fn info_of(v: &Value) -> ThreadInfo {
    ThreadInfo { provider: gs(v, "provider").into(), model: gs(v, "model").into(), title: gs(v, "title").into(), turn: gs(v, "turn").into(), asking: v["asking"] == true, gone: v["gone"] == true, settled: v["settled"] == true,
        why: gs(v, "why").into(), busy: v["busy"].as_u64().unwrap_or(0), ..Default::default() }
}
/// The links a room's member threads are on, in the room's order.
pub fn links_of(r: &Room) -> Vec<String> { let mut v: Vec<String> = vec![]; for th in r.threads() { if far::is(&th) { let l = far::link(&th); if !l.starts_with('=') && !v.contains(&l) { v.push(l) } } } v }
/// The link to a room's home when this machine holds a replica of it.
pub fn home_of(w: &World, room: &str) -> Option<String> { home_of_settings(&w.settings, room) }
pub fn home_of_settings(settings: &crate::ckpt::DiskMap, room: &str) -> Option<String> {
    settings.get(&home_key(room)).map(|v| v.into_owned()).filter(|l| !l.is_empty())
}
/// The posts waiting in a replica's outbox, oldest first: (msg, {thread, person, args, at}).
pub fn outbox(w: &World, room: &str) -> Vec<(String, Value)> { outbox_from_settings(&w.settings, room) }
pub fn outbox_from_settings(settings: &crate::ckpt::DiskMap, room: &str) -> Vec<(String, Value)> {
    let p = out_prefix(room);
    let mut v: Vec<(String, Value)> = settings.entries_with_prefix(&p).into_iter().filter(|(_, x)| !x.is_empty()).filter_map(|(k, x)| Some((k[p.len()..].to_string(), serde_json::from_str::<Value>(&x).ok()?))).collect();
    v.sort_by(|a, b| a.1["at"].as_u64().cmp(&b.1["at"].as_u64()).then(a.1["n"].as_u64().cmp(&b.1["n"].as_u64())).then(a.0.cmp(&b.0))); v
}
/// A swarm's usage with what the members elsewhere used (`room.xused.<room>.<link>`, as each machine last reported it).
/// Off-lock variant: reads `DiskMap` outside `bots.world`.
pub fn used_all_with_settings(mut u: Budget, settings: &crate::ckpt::DiskMap, room: &str) -> Budget {
    for (_, v) in settings.entries_with_prefix(&format!("room.xused.{room}.")) {
        if let Ok(b) = serde_json::from_str::<Budget>(&v) {
            u.turns += b.turns;
            u.tokens += b.tokens;
        }
    }
    u
}
pub fn used_all(w: &World, room: &str) -> Budget {
    used_all_with_settings(w.room_used.get(room).copied().unwrap_or_default(), &w.settings, room)
}

impl Bots {
    pub(super) fn x(&self) -> &XState { &self.xs }
    fn x_mid_of(&self, link: &str) -> Option<String> { self.mid_known(link) }
    /// A machine's name as this one calls it ("" for this machine: `link` empty)
    pub(super) fn x_machine(&self, link: &str) -> String { if link.is_empty() { String::new() } else if link.starts_with('=') { "another machine".into() } else { self.x_named(link) } }
    /// A machine's name as listed is kept (`room.xname.<link>`: a restart while it is away still names it)
    fn x_name_seen(&self, link: &str, name: &str) {
        if name.is_empty() { return }
        { let mut m = self.xs.names.lock().unwrap(); if m.get(link).map(String::as_str) == Some(name) { return } m.insert(link.to_string(), name.to_string()); }
        if tokio::runtime::Handle::try_current().is_ok() { let (hub, ev) = (self.hub.clone(), set(&format!("{NAME_KEY}{link}"), name, now_s())); tokio::spawn(async move { let _ = hub.commit(&ev).await; }); }
    }
    /// The names kept before a restart, for the machines not listed yet
    pub(super) async fn x_names_load(&self) {
        let settings = { self.world_read().await.settings.clone() };
        let kept = settings.entries_with_prefix(NAME_KEY);
        let mut m = self.xs.names.lock().unwrap();
        for (k, v) in kept { if !v.is_empty() { m.entry(k[NAME_KEY.len()..].to_string()).or_insert(v.to_string()); } }
    }
    /// The link of a machine that is linked but not listed now (it has been away a while), by the name it had or its link
    pub(super) fn x_link_away(&self, word: &str) -> Option<String> {
        let w = word.trim().trim_start_matches('~').to_lowercase(); let ww = super::mesh::word(&w);
        self.xs.names.lock().unwrap().iter().find(|(l, n)| l.to_lowercase() == w || n.to_lowercase() == w || (!ww.is_empty() && super::mesh::word(n) == ww)).map(|(l, _)| l.clone())
    }
    /// A linked machine's name: as listed now, else as it was last listed (it is away), else the link
    fn x_named(&self, link: &str) -> String {
        match self.machines().into_iter().find(|m| m.0 == link).map(|m| m.1).filter(|n| !n.is_empty()) {
            Some(n) => { self.x_name_seen(link, &n); n }
            None => self.xs.names.lock().unwrap().get(link).cloned().unwrap_or_else(|| link.to_string()),
        }
    }
    fn x_heard(&self, link: &str, now: u64) { let woke = { let mut c = self.xs.contact.lock().unwrap(); let e = c.entry(link.to_string()).or_default(); let was = e.0; *e = (0, now); if was != 0 { self.xs.back.lock().unwrap().insert(link.to_string(), (now, was)); } was != 0 }; if woke { self.hub.mirrors().bump() } self.xs.wake.notify_waiters(); }
    fn x_failed(&self, link: &str, now: u64) { let mut c = self.xs.contact.lock().unwrap(); let e = c.entry(link.to_string()).or_default(); if e.0 == 0 { e.0 = now.max(1); drop(c); self.hub.mirrors().bump() } }
    /// Whether the machine at `link` answers (this lane's own requests, and what the machine finder says of it)
    pub fn x_reach(&self, link: &str, now: u64) -> Reach {
        let fail = self.xs.contact.lock().unwrap().get(link).map_or(0, |c| c.0);
        if fail != 0 { return reach_of(fail, now) }
        match self.hub.mirrors().away_since(link) { Some(ms) => reach_of((ms / 1000).max(1), now), None => Reach::Live }
    }
    /// One request to a linked machine: its answer when it took it (200), Err(true) when it could not be reached (try again), Err(false) when it refused.
    async fn x_send(&self, link: &str, m: &str, p: Value) -> Result<Value, (bool, String)> {
        // Bytes precede the post, including on an outbox retry. Keep both the
        // event and the durable queue small and never forward a local path.
        if m == POST || m == SYNC {
            let posts = p["posts"].as_array().into_iter().flatten().chain(p.get("args"));
            for post in posts {
                self.send_room_images(link, gs(&p,"room"), &post["attachments"]).await?;
            }
        }
        self.x_request(link,m,p).await
    }
    pub(crate) async fn send_room_images(&self, link: &str, room: &str, list: &Value) -> Result<(), (bool,String)> {
        use crate::files::room_images;
        use base64::{engine::general_purpose::STANDARD, Engine};
        let mut sent = HashSet::new();
        for a in list.as_array().into_iter().flatten() {
            let id = gs(a,"id");
            if !sent.insert(id) { continue }
            let (home, r, i) = (self.hub.cfg.home.clone(),room.to_owned(),id.to_owned());
            let bytes = tokio::task::spawn_blocking(move || room_images::read(&home,&r,&i)).await
                .map_err(|e| (true,e.to_string()))?.map_err(|e| (false,e.to_string()))?;
            for (n, part) in bytes.chunks(room_images::CHUNK).enumerate() {
                let offset = n * room_images::CHUNK;
                self.x_request(link, IMAGE, json!({"room":far::local(room),"mirror":far::is(room),"id":id,"offset":offset,
                    "last":offset + part.len() == bytes.len(),"data":STANDARD.encode(part)})).await?;
            }
        }
        Ok(())
    }
    async fn x_request(&self, link: &str, m: &str, p: Value) -> Result<Value, (bool, String)> {
        let r = self.far_send(link, m, p).await; let now = now_s();
        match r {
            Some((200, t)) => { self.x_heard(link, now); Ok(serde_json::from_str(&t).unwrap_or(Value::Null)) }
            Some((c, t)) if (400..500).contains(&c) && c != 408 && c != 429 => { self.x_heard(link, now); Err((false, t.chars().take(200).collect())) }
            _ => { self.x_failed(link, now); Err((true, format!("{} is away", self.x_machine(link)))) }
        }
    }
    /// A member thread as a swarm sees it: this machine's, or one elsewhere as its machine last reported it.
    pub(super) async fn x_info(&self, th: &str) -> Option<ThreadInfo> {
        if !far::is(th) { return self.inbox.info(th).await }
        self.xs.seen.lock().unwrap().get(th).map(|s| s.info.clone())
    }
    /// Batch lookup for all member threads of a board: one `inbox.info_many` for local threads
    /// and one `xs.seen` lock for far threads.
    pub(super) async fn x_info_many(&self, threads: &[String]) -> HashMap<String, ThreadInfo> {
        let mut local = Vec::new();
        let mut far_ids = Vec::new();
        for th in threads {
            if far::is(th) { far_ids.push(th); } else { local.push(th.clone()); }
        }
        let mut out = if local.is_empty() { HashMap::new() } else { self.inbox.info_many(&local).await };
        if !far_ids.is_empty() {
            let seen = self.xs.seen.lock().unwrap();
            for th in far_ids {
                if let Some(s) = seen.get(th.as_str()) {
                    out.insert(th.clone(), s.info.clone());
                }
            }
        }
        out
    }
    /// Whether a member elsewhere can be reached now (on a replica: as the home sees it, and the home itself)
    pub(super) fn x_member_reach(&self, home: Option<&str>, th: &str, now: u64) -> Reach {
        if !far::is(th) { return Reach::Live }
        let l = far::link(th);
        match home { None => self.x_reach(&l, now),
            Some(h) => { let r = self.x_reach(h, now); if !r.up() || l == h { return r } let off = self.xs.seen.lock().unwrap().get(th).map_or(0, |s| s.off); reach_of(off, now) } }
    }
    pub(super) fn x_seen_at(&self, th: &str) -> u64 { self.xs.seen.lock().unwrap().get(th).map_or(0, |s| s.at) }

    /// The ids of a room's posts here: count, digest, the newest (kept as the room grows; read again when a post was deleted)
    fn x_ids(&self, room: &str, lines: &[usize]) -> Ids {
        let mut c = self.xs.ids.lock().unwrap().get(room).cloned().unwrap_or_default();
        let grown = c.len <= lines.len() && (c.len == 0 || lines.get(c.len - 1) == Some(&c.last_line));
        if !grown { c = Ids::default() }
        if c.len < lines.len() {
            let new = &lines[c.len..];
            for (_, e) in self.read_room_events(new, new.len(), "") { let id = gs(&e, "id").to_string(); if !id.is_empty() { c.all.push(id) } }
            c.len = lines.len(); c.last_line = lines.last().copied().unwrap_or(0);
            let (n, d) = digest(c.all.iter()); c.n = n; c.digest = d; c.last = c.all.last().cloned().unwrap_or_default();
            self.xs.ids.lock().unwrap().insert(room.to_string(), c.clone());
        }
        c
    }

    // ================= the home's side =================

    /// A swarm's room changed here, or a post went in: every machine with a member in it is sent the news (a sender per machine, started when none runs).
    pub(super) fn x_kick(self: &Arc<Self>, room: &str, links: &[String]) {
        for l in links {
            let key = (room.to_string(), l.clone());
            let start = { let mut m = self.xs.sync.lock().unwrap(); let st = m.entry(key).or_default(); st.dirty = true; st.level = false; if st.running { false } else { st.running = true; true } };
            if start { let (b, room, l) = (self.clone(), room.to_string(), l.clone()); tokio::spawn(async move { b.x_sync_loop(&room, &l).await }); }
        }
        self.xs.wake.notify_waiters();
    }
    fn x_targets_from_settings(settings: &crate::ckpt::DiskMap, r: &Room) -> Vec<String> {
        let mut v = if r.deleted { vec![] } else { links_of(r) };
        let xlinks = settings.get(&format!("room.xlinks.{}", r.id)).map(|s| s.into_owned()).unwrap_or_default();
        for l in xlinks.split('\n').filter(|x| !x.is_empty()) { if !v.iter().any(|x| x == l) { v.push(l.to_string()) } }
        v
    }
    /// The sender of one room to one machine: sends until that machine holds what this one does, trying again while it is away.
    async fn x_sync_loop(self: &Arc<Self>, room: &str, link: &str) {
        let key = (room.to_string(), link.to_string()); let mut fails = 0u32; let mut refilled = false;
        loop {
            { let mut m = self.xs.sync.lock().unwrap(); if let Some(st) = m.get_mut(&key) { st.dirty = false } }
            let (have, ids) = { let m = self.xs.sync.lock().unwrap(); m.get(&key).map(|s| (s.have.clone(), s.ids)).unwrap_or_default() };
            let Some((payload, gone, more, mine)) = self.x_payload(room, link, have.as_deref(), ids).await else { self.xs.sync.lock().unwrap().remove(&key); return };
            match self.x_send(link, SYNC, payload).await {
                Ok(v) => {
                    fails = 0;
                    if v["gone"] == true || gone {
                        // that machine holds no copy (any more): it is no longer told
                        let _tx = self.tx_lock().await;
                        let ev = { let w = self.world_read().await; let k = format!("room.xlinks.{room}"); let left: Vec<String> = w.setting(&k, "").split('\n').filter(|x| !x.is_empty() && *x != link).map(str::to_string).collect();
                            let still = w.room(room).map_or(false, |r| links_of(r).iter().any(|l| l == link));
                            if still && v["gone"] == true { None } else { Some(set(&k, &left.join("\n"), now_s())) } };
                        if let Some(ev) = ev { let _ = self.hub.commit(&ev).await; self.xs.sync.lock().unwrap().remove(&key); return }
                    }
                    self.x_states_in(link, room, &v).await;
                    let theirs = (v["n"].as_u64().unwrap_or(0), v["digest"].as_str().unwrap_or("").to_string());
                    let mut m = self.xs.sync.lock().unwrap(); let st = m.entry(key.clone()).or_default();
                    st.have = Some(gs(&v, "have").to_string());
                    let same = theirs == (mine.0, format!("{:016x}", mine.1));
                    // the ids went and it names posts it lacks (one in the middle: its last is ours, so nothing more was owed by position): the
                    // board is sent again from its start, and it takes what it does not have. Once a run of this sender (the minute's tick starts the next): a post it cannot take does not loop.
                    let lacks = !same && v["missing"].as_array().map_or(false, |a| !a.is_empty()) && !refilled;
                    if lacks { refilled = true; st.have = Some(String::new()); st.ids = false }
                    // behind (more to send, or it refused the base) goes on at once; level with a different set of ids: the ids themselves next
                    let again = lacks || more || v["ok"] == false || st.dirty || (!same && !st.ids);
                    if !lacks { st.ids = !same && !more && v["ok"] != false && !st.ids; }
                    if !again && !st.ids { st.running = false; st.level = true; return }
                }
                Err((retry, why)) => {
                    if !retry { eprintln!("swarm: {link} refused room {room}: {why}"); let mut m = self.xs.sync.lock().unwrap(); if let Some(st) = m.get_mut(&key) { st.running = false; st.have = None } return }
                    fails += 1;
                    { let mut m = self.xs.sync.lock().unwrap(); if let Some(st) = m.get_mut(&key) { st.have = None; st.ids = false } }
                    tokio::select! { _ = tokio::time::sleep(std::time::Duration::from_secs(backoff(fails))) => {}, _ = self.xs.wake.notified() => {} }
                }
            }
        }
    }
    /// What a sync says to the machine at `link`: (payload, the room is gone for it, more posts wait, this machine's (n, digest)). None: no such room.
    pub(super) async fn x_payload(&self, room: &str, link: &str, have: Option<&str>, with_ids: bool) -> Option<(Value, bool, bool, (u64, u64))> {
        let now = now_s();
        let (r, metas, claims, need, lines, used) = {
            let w = self.world_read().await;
            let r = w.rooms.get(room)?.clone();
            let metas: Vec<(String, Value)> = r.threads().into_iter().map(|th| { let m = serde_json::from_str::<Value>(&w.setting(&format!("room.member.{room}.{THREAD}{th}"), "")).unwrap_or(Value::Null); (th, m) }).collect();
            let claims = super::swarm::claims_of(&w, room);
            let need: Value = serde_json::from_str(&w.setting(&super::swarm::need_key(room), "")).unwrap_or(Value::Null);
            (r, metas, claims, need, w.room_lines.get(room).cloned().unwrap_or_default(), used_all(&w, room))
        };
        let out = |th: &str| thread_out(th, link, |l| self.x_mid_of(l));
        let gone = r.deleted || !links_of(&r).iter().any(|l| l == link);
        let ids = self.x_ids(room, &lines);
        if gone { return Some((json!({"room":room,"gone":true,"t":now}), true, false, (ids.n, ids.digest))) }
        let mut members = vec![];
        for (th, meta) in &metas {
            let mut m = json!({"thread":out(th),"meta":meta});
            if !(far::is(th) && far::link(th) == link) { // (its own members it knows better)
                if let Some(i) = self.x_info(th).await { m["info"] = info_json("", &i) }
                m["off"] = json!(self.x_member_reach(None, th, now).since());
            }
            members.push(m);
        }
        let claims: Vec<Value> = claims.into_iter().map(|(p, c)| json!({"post":p,"thread":out(gs(&c, "thread")),"files":c["files"],"state":c["state"]})).collect();
        let mut need = need; if let Some(f) = need.get_mut("failed").and_then(Value::as_array_mut) { for x in f { let t = out(gs(x, "thread")); x["thread"] = json!(t) } }
        // the posts after the one that machine has, oldest first, as many as fit; not known what it has: none (its answer says)
        let (mut posts, mut more, mut after) = (vec![], false, String::new());
        if let Some(h) = have {
            after = h.to_string();
            let known = h.is_empty() || ids.all.iter().any(|i| i == h);
            if !known { after = String::new() }
            let evs = self.read_room_events(&lines, lines.len(), &after);
            let mut size = 0usize;
            for (_, e) in evs {
                let mut p = (*e).clone(); if let Some(o) = p.as_object_mut() { o.remove("$"); o.remove("room"); o.remove("wakes"); // (whom it woke here is no other machine's)
                    if let Some(t) = o.get("thread").and_then(Value::as_str).map(str::to_string) { if !t.is_empty() { o.insert("thread".into(), json!(out(&t))); } }
                    if let Some(a) = o.get_mut("mentions").and_then(Value::as_array_mut) { for x in a { if let Some(t) = x.as_str().and_then(|s| s.strip_prefix(THREAD)) { *x = json!(format!("{THREAD}{}", out(t))) } } } }
                size += p.to_string().len(); if !posts.is_empty() && size > CHUNK { more = true; break }
                posts.push(p);
            }
        }
        let mut p = json!({"room":room,"mid":self.my_mid(),"name":r.name,"goal":r.goal,"state":r.state,"reason":r.reason,"budget":r.budget,"used":used,"members":members,"claims":claims,"need":need,
            "probe":have.is_none(),"after":after,"posts":posts,"n":ids.n,"digest":format!("{:016x}", ids.digest),"t":now,"you":self.x_machine(link)});
        // A reconnect probe carries room state ahead of the posts. The replica
        // sends its one completion notice on that transition, even if the
        // synthesis was already delivered or is still in a later batch.
        if r.state == "done" && !posts.iter().any(|post| synthesis(post).is_some()) {
            let recent = self.read_room_events(&lines, 2, "");
            if let Some((by, text)) = recent.iter().rev().find_map(|(_, post)| synthesis(post)) {
                p["synthesis"] = json!({"from":by,"text":text});
            }
        }
        if with_ids && !more { let skip = ids.all.len().saturating_sub(IDS_MAX); p["ids"] = json!(ids.all[skip..]); p["ids_all"] = json!(skip == 0) }
        Some((p, false, more, (ids.n, ids.digest)))
    }
    /// What a replica said of its members (a sync's answer, a `swarm_state`): kept for the board and the idle guard; its usage joins the budget; its
    /// threads' locks here keep their lease.
    async fn x_states_in(&self, link: &str, room: &str, v: &Value) {
        let now = now_s();
        if let Some(a) = v["states"].as_array() { let mut seen = self.xs.seen.lock().unwrap(); for s in a { let th = gs(s, "thread"); if th.is_empty() || far::is(th) { continue } seen.insert(far::id(link, th), Seen { info: info_of(s), at: now, off: 0 }); } }
        if v["states"].is_array() { self.inbox.far_renew(link).await }
        if let Ok(u) = serde_json::from_value::<Budget>(v["used"].clone()) {
            let _tx = self.tx_lock().await;
            let ev = { let w = self.world_read().await; let k = xused_key(room, link); let old: Budget = serde_json::from_str(&w.setting(&k, "")).unwrap_or_default();
                let next = Budget { posts: 0, turns: old.turns.max(u.turns), tokens: old.tokens.max(u.tokens) };
                (w.room(room).is_some() && next != old).then(|| set(&k, &serde_json::to_string(&next).unwrap_or_default(), now)) };
            if let Some(ev) = ev { let _ = self.hub.commit(&ev).await; }
        }
    }
    /// What a thread on the machine at `link` is, and whether it may join a swarm (that machine's word).
    pub(super) async fn x_look(&self, link: &str, thread: &str, room: &str) -> Result<ThreadInfo, String> {
        match self.x_send(link, ADOPT, json!({"look":true,"thread":thread,"room":room})).await {
            Ok(v) if v["ok"] == true => Ok(info_of(&v["info"])),
            Ok(v) => Err(if gs(&v, "error").is_empty() { "that machine did not say what it is".into() } else { gs(&v, "error").to_string() }),
            Err((true, why)) => Err(format!("{why}: a thread joins from a machine that answers")),
            Err((false, why)) => Err(self.x_older(link, why, "adding existing threads to a swarm")),
        }
    }
    /// A refusal that means the other machine does not know the request
    fn x_older(&self, link: &str, why: String, what: &str) -> String { if why.contains("unknown request") || why.contains("not something this machine shares") { format!("{} runs an older Backplane with no {what}: update it", self.x_machine(link)) } else { why } }
    /// Start one member on the machine at `link` (its replica is made or grown there first), or have the thread `m` names there join: the thread's id there.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn x_join(&self, link: &str, room: &str, topic: &str, goal: &str, budget: &Budget, project: &str, meta: &Value, m: &Value, prompt: &str, title: &str, after: &str, lk: &str) -> Result<String, String> {
        let (ptitle, pkey) = { let w = self.world_read().await; (w.projects.get(project).map(|p| p.0.clone()).unwrap_or_default(), crate::net::registry::key_of_local(&self.hub, project).unwrap_or_default()) };
        let there = if gs(m, "thread").is_empty() { String::new() } else { far::local(gs(m, "thread")) };
        let mut p = json!({"room":room,"name":topic,"goal":goal,"budget":budget,"project":{"title":ptitle,"key":pkey,"word":gs(m, "project")},"meta":meta,"account":m.get("account").cloned().unwrap_or(Value::Null),"prompt":prompt,"title":title,"after":after,"lk":lk});
        if !there.is_empty() { p["thread"] = json!(there) }
        match self.x_send(link, if there.is_empty() { JOIN } else { ADOPT }, p).await {
            Ok(v) if v["ok"] == true && !gs(&v, "thread").is_empty() => Ok(gs(&v, "thread").to_string()),
            Ok(v) => Err(if gs(&v, "error").is_empty() { "that machine did not start it".to_string() } else { gs(&v, "error").to_string() }),
            Err((true, why)) => Err(format!("{why}: a member is started on a machine that answers (it is not held)")),
            Err((false, why)) => Err(self.x_older(link, why, "swarms across machines")),
        }
    }
    /// A machine is remembered as told about a room (so it is told when its last member leaves)
    pub(super) fn x_link_ev(w: &World, room: &str, link: &str, now: u64) -> Option<Value> {
        let k = format!("room.xlinks.{room}"); let cur = w.setting(&k, "");
        if cur.split('\n').any(|l| l == link) { return None }
        Some(set(&k, &if cur.is_empty() { link.to_string() } else { format!("{cur}\n{link}") }, now))
    }
    /// A member elsewhere posts (or the person does, on that machine's board): the one way in (`member_post_unlocked`), once per `msg`.
    async fn x_post_recv(self: &Arc<Self>, link: &str, p: &Value) -> (u16, String) {
        let (room, msg) = (gs(p, "room"), gs(p, "msg"));
        if room.is_empty() || msg.is_empty() || msg.len() > 64 { return (400, "which post?".into()) }
        let mid = post_id(link, msg);
        let mut a = p["args"].clone(); if !a.is_object() { return (400, "no post".into()) }
        a["room"] = json!(room);
        if p["person"] == true {
            { let w = self.world_read().await; let ok = w.room(room).map_or(false, |r| r.swarm() && home_of(&w, room).is_none() && links_of(r).iter().any(|l| l == link)); if !ok { return (200, json!({"ok":false,"gone":true,"error":"no swarm of this machine has a member there"}).to_string()) } }
            a["msg"] = json!(mid);
            a["machineTargets"] = crate::session::composer::mention::received_targets(&p["args"]);
            return match self.post_person(&a).await { Ok(()) => (200, json!({"ok":true,"body":{"ok":true,"room":room,"post":mid}}).to_string()), Err(e) => (200, json!({"ok":false,"error":e}).to_string()) }
        }
        let th = far::id(link, gs(p, "thread")); let member = format!("{THREAD}{th}");
        let _tx = self.tx_lock().await;
        let (who, rr) = {
            let w = self.world_read().await;
            let Some(r) = w.room(room).filter(|r| r.swarm() && home_of(&w, room).is_none() && r.members.contains(&member)).cloned() else { return (200, json!({"ok":false,"gone":true,"error":"that thread is no member of a swarm here"}).to_string()) };
            if w.has_post(&mid) { // taken before (its answer was lost): the same answer, nothing logged again
                let claim = super::swarm::claims_of(&w, room).into_iter().find(|(p, _)| *p == mid).map(|(_, mut c)| { if let Some(o) = c.as_object_mut() { o.remove("_key"); } c });
                let mut body = json!({"ok":true,"room":room,"post":mid,"again":true}); if let Some(c) = claim { body["claim"] = c }
                return (200, json!({"ok":true,"body":body}).to_string())
            }
            let nm = super::swarm::member_name(&w, room, &member);
            (Who { member: member.clone(), meta: member, name: nm, thread: th, hop: 1, bot: false, mid: mid.clone() }, RoomRef { id: r.id.clone(), name: r.name.clone(), members: r.members.clone() })
        };
        match self.member_post_unlocked(now_s(), &who, &rr, &a, vec![]).await {
            Ok((mut ans, pending, claim)) => {
                drop(_tx);
                if let Some(c) = claim { self.finish_claim(&mut ans, c).await; }
                self.post_finish(pending, 1).await;
                (200, json!({"ok":true,"body":ans}).to_string())
            }
            Err(e) => (200, json!({"ok":false,"error":e}).to_string()),
        }
    }
    /// A replica's members' states, pushed when a turn starts or ends there
    async fn x_state_recv(&self, link: &str, p: &Value) -> (u16, String) {
        let room = gs(p, "room");
        let ok = { let w = self.world_read().await; w.room(room).map_or(false, |r| r.swarm() && home_of(&w, room).is_none() && links_of(r).iter().any(|l| l == link)) };
        if !ok { return (200, json!({"ok":false,"gone":true}).to_string()) }
        self.x_states_in(link, room, p).await;
        (200, json!({"ok":true}).to_string())
    }
    /// The person's control of a swarm from a machine that holds a replica: done here, as the person's
    async fn x_act_recv(self: &Arc<Self>, link: &str, p: &Value) -> (u16, String) {
        let room = gs(p, "room");
        let ok = { let w = self.world_read().await; w.room(room).map_or(false, |r| r.swarm() && home_of(&w, room).is_none() && links_of(r).iter().any(|l| l == link)) };
        if !ok { return (200, json!({"ok":false,"gone":true,"error":"no swarm of this machine has a member there"}).to_string()) }
        let mut a = p["args"].clone(); a["room"] = json!(room);
        // a member named by its thread there is `<link>~<id>` here; one named as that machine sees ours (`<link>~<id>`) is ours
        if let Some(t) = a.get("thread").and_then(Value::as_str).filter(|t| !t.is_empty()).map(str::to_string) { a["thread"] = json!(thread_in(&t, link, |m| self.link_of_mid(m))) }
        if let Some(t) = a["member"].get("thread").and_then(Value::as_str).filter(|t| !t.is_empty()).map(str::to_string) { a["member"]["thread"] = json!(thread_in(&t, link, |m| self.link_of_mid(m))) }
        // a member "on the machine that asks" is one on that link
        if a["machine"] == CALLER { a["machine"] = json!(link) }
        if a["member"]["machine"] == CALLER { a["member"]["machine"] = json!(link) }
        let (ok, r) = self.swarm_control("", &a).await;
        (200, json!({"ok":ok,"body":r,"error":r["error"]}).to_string())
    }
    /// The claims of a swarm of ours against the locks as they are now: one that waited and holds its locks is `held`; one whose party left every lock
    /// (its lease ran out: a holder idle past it, a machine out of reach) is let go, and the board says so.
    pub(super) async fn x_claims_fix(&self, room: &str) {
        let _one = self.xs.fixing.lock().await;
        // Snapshot the room + CoW DiskMap under `bots.world` and run all DiskMap scans off-lock.
        let (r, settings) = {
            let w = self.world_read().await;
            let Some(r) = w.room(room).filter(|r| r.swarm() && !r.ended()).cloned() else { return };
            (r, w.settings.clone())
        };
        if home_of_settings(&settings, room).is_some() { return }
        let cl = super::swarm::claims_from_settings(&settings, room);
        let now = now_s(); let mut evs = vec![]; let mut lapsed: Vec<(String, Value)> = vec![];
        for (post, c) in cl {
            let th = gs(&c, "thread"); let locks: Vec<&str> = c["locks"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            if locks.is_empty() { continue }
            let (mut held, mut has) = (0usize, 0usize); let mut known = true;
            for n in &locks { match self.inbox.lock_parties(n).await { None => { known = false; break } Some((owner, ready, waiters)) => { if owner == th { has += 1; if ready { held += 1 } } else if waiters.iter().any(|w| w == th) { has += 1 } } } }
            if !known { return }
            let Some(key) = c.get("_key").and_then(Value::as_str) else { continue };
            if has == 0 { evs.push(set(key, "", now)); lapsed.push((post, c.clone())); continue }
            let state = if held == locks.len() { "held" } else { "waiting" };
            if c["state"] != state { let mut n = c.clone(); if let Some(o) = n.as_object_mut() { o.remove("_key"); } n["state"] = json!(state); evs.push(set(key, &n.to_string(), now)) }
        }
        if evs.is_empty() { return }
        let _tx = self.tx_lock().await;
        let mut tells = vec![];
        if !lapsed.is_empty() {
            let fresh_settings = { self.world_read().await.settings.clone() };
            for (post, c) in &lapsed {
                // let go meanwhile (a done frees the locks and clears the record: between the two it is not a lapse)
                if c.get("_key").and_then(Value::as_str).map_or(true, |k| fresh_settings.get(k).map_or(true, |v| v.is_empty())) { continue }
                let th = gs(c, "thread"); let nm = super::swarm::member_name_from_settings(&fresh_settings, room, &format!("{THREAD}{th}")); let mach = if far::is(th) { self.x_machine(&far::link(th)) } else { String::new() };
                let files: Vec<&str> = c["files"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
                let why = if far::is(th) { format!("{mach} was out of reach for {} minutes", crate::agents::locks::FAR_LEASE / 60) } else { "its lock's lease ran out while it was idle".to_string() };
                evs.push(self.guard_post_ev(room, &format!("{}'s claim on {} lapsed: {why}. The files are free to claim.", label(&nm, &mach), files.join(", ")), now));
                tells.push((th.to_string(), post.clone(), files.join(", ")));
            }
        }
        let evs = { let w = self.world_read().await; w.also(now, evs) };
        if self.hub.commit_many(&evs).await.is_err() { return }
        drop(_tx);
        for (th, post, files) in tells { let text = format!("[#{}] Your claim {post} on {files} lapsed: stop editing those files, and claim them again if you still need them.", r.name);
            if far::is(&th) { let _ = self.x_tell(&th, &format!("room:{room}:lapsed:{post}"), &text, false).await; } else { let _ = self.inbox_note(&th, &format!("room:{room}:lapsed:{post}"), &text).await; } }
    }
    /// A note for a member thread on another machine (`ride`: it starts a turn there). Err: that machine did not take it.
    pub(super) async fn x_tell(&self, th: &str, id: &str, text: &str, ride: bool) -> Result<(), String> {
        let link = far::link(th);
        match self.x_send(&link, TELL, json!({"thread":far::local(th),"id":id,"text":text,"ride":ride})).await { Ok(v) if v["ok"] == true => Ok(()), Ok(v) => Err(gs(&v, "error").to_string()), Err((_, why)) => Err(why) }
    }

    // ================= a replica's side =================

    /// The home asks what a thread here is before its swarm takes it (`look`), or has it join (`x_join_recv`).
    async fn x_adopt_recv(self: &Arc<Self>, link: &str, p: &Value) -> (u16, String) {
        let th = gs(p, "thread"); if th.is_empty() || far::is(th) { return (400, "which thread?".into()) }
        if p["look"] != true { return self.x_join_recv(link, p).await }
        let r = match self.adopt_local("", th).await { Ok(a) => { let w = self.world_read().await; super::adopt::may_join(&w, &a, gs(p, "room")).map(|_| a) } Err(e) => Err(e) };
        (200, match r { Ok(a) => json!({"ok":true,"info":info_json(th, &a.info)}), Err(e) => json!({"ok":false,"error":e}) }.to_string())
    }
    /// The home asks for a member thread here: the replica (made, or grown), then the thread with its brief. Started once per `lk`. With `thread` it is
    /// that thread, which joins as it is (bots/adopt.rs).
    async fn x_join_recv(self: &Arc<Self>, link: &str, p: &Value) -> (u16, String) {
        let fail = |e: String| (200, json!({"ok":false,"error":e}).to_string());
        if crate::copy::on() { return fail("a copy run starts no swarm member".into()) }
        let (room, lk, now) = (gs(p, "room").to_string(), gs(p, "lk"), now_s());
        if room.is_empty() || !room.starts_with('r') || far::is(&room) || lk.is_empty() || lk.len() > 64 { return (400, "which room?".into()) }
        let meta = p["meta"].clone(); let (prov, model) = (gs(&meta, "provider").to_string(), gs(&meta, "model").to_string());
        let mach = self.x_machine(link);
        let adopt = if gs(p, "thread").is_empty() { None } else { match self.adopt_local("", gs(p, "thread")).await { Ok(a) => Some(a), Err(e) => return fail(e) } };
        let (tid, key, project, joining) = {
            let _tx = self.tx_lock().await;
            let (evs, tid, key, project, joining) = {
                let w = self.world_read().await;
                let old = w.rooms.get(&room).filter(|r| !r.deleted).cloned();
                if old.is_some() && home_of(&w, &room).as_deref() != Some(link) { return (409, "a room here already has that id".into()) }
                let done = w.setting(&format!("room.xjoin.{room}.{lk}"), "");
                if !done.is_empty() { return (200, json!({"ok":true,"thread":done,"again":true}).to_string()) }
                // its project here: the one the member names, else the home's by key (the same remote), else by name
                let word = gs(&p["project"], "word"); let find = |x: &str| if x.is_empty() { None } else { w.projects.iter().find(|(id, pr)| !pr.2 && (id.as_str() == x || pr.0.eq_ignore_ascii_case(x))).map(|(id, _)| id.clone()).or_else(|| crate::net::registry::local_id(x).filter(|id| w.projects.get(id).map_or(false, |pr| !pr.2))) };
                let project = if !word.is_empty() { find(word) } else { old.as_ref().map(|r| r.project.clone()).filter(|x| !x.is_empty()).or_else(|| find(gs(&p["project"], "key"))).or_else(|| find(gs(&p["project"], "title"))) };
                let Some(project) = project else { return fail(if word.is_empty() { format!("this machine has no project \"{}\": name one of its projects for that member (machine_list shows them)", gs(&p["project"], "title")) } else { format!("this machine has no project \"{word}\" (machine_list shows them)") }) };
                if let Some(a) = &adopt {
                    // (in this swarm here already: an answer that was lost)
                    if old.as_ref().is_some_and(|r| !r.ended() && r.members.contains(&format!("{THREAD}{}", a.thread))) { return (200, json!({"ok":true,"thread":a.thread,"again":true}).to_string()) }
                    if let Err(e) = super::adopt::may_join(&w, a, &room).and_then(|_| super::adopt::same_project(&w, a, &project)) { return fail(e) }
                }
                let tid = adopt.as_ref().map_or_else(|| self.id("t", now), |a| a.thread.clone()); let key = format!("{THREAD}{tid}");
                let joining = adopt.as_ref().map(|_| self.joining(&room, &tid));
                let mut members = old.as_ref().map(|r| r.members.clone()).unwrap_or_default(); members.push(key.clone());
                let budget: Budget = serde_json::from_value(p["budget"].clone()).unwrap_or_default();
                let (state, reason) = old.as_ref().map_or((String::new(), String::new()), |r| (r.state.clone(), r.reason.clone()));
                let mut evs = vec![json!({"$":"RoomSet","id":room,"name":gs(p, "name"),"members":members.join("\n"),"ephemeral":false,"closed":false,"kind":"swarm","project":project,"goal":gs(p, "goal"),"by":"","state":state,"reason":reason,"budget":budget,"at":now}),
                    set(&home_key(&room), link, now), set(&format!("room.member.{room}.{key}"), &meta.to_string(), now), set(&format!("room.xjoin.{room}.{lk}"), &tid, now)];
                if !gs(p, "after").is_empty() { evs.push(set(&format!("room.joined.{room}.{key}"), gs(p, "after"), now)) }
                if let Some(a) = &adopt { evs.push(set(&format!("room.heard.{room}.{key}"), "", now)); evs.extend(a.wake_ev(now)) }
                (w.also(now, evs), tid, key, project, joining)
            };
            if let Err(e) = self.hub.commit_many(&evs).await { return (503, format!("{e:#}")) }
            (tid, key, project, joining)
        };
        { let _w = self.world_read().await; } // the member cache sees the room before the agent lists its tools
        let mut args = json!({"project":project,"prompt":gs(p, "prompt"),"provider":prov,"model":model,"title":gs(p, "title"),"subthread":false,"report":false,"_id":tid});
        if p["account"].as_str().map_or(false, |a| !a.is_empty()) { args["account"] = p["account"].clone() }
        // (neither is owed past a restart here: the home has then said it did not start, and an agent it does not list would run)
        let started = match joining { Some(j) => self.onboard(j, &format!("room:{room}:join:{}", self.id("j", now)), gs(p, "prompt")).await.map(|_| tid.clone()).map_err(|e| json!({"error":e})), None => self.inbox.launch("", args).await };
        match started {
            Ok(t) if t == tid => { self.x_heard(link, now); (200, json!({"ok":true,"thread":tid}).to_string()) }
            r => {
                let why = match r { Ok(t) => format!("started as {t}, not the id the room lists"), Err(e) => gs(&e, "error").to_string() };
                let _tx = self.tx_lock().await;
                let evs = { let w = self.world_read().await; w.room(&room).cloned().map(|r| { let left: Vec<String> = r.members.iter().filter(|m| **m != key).cloned().collect();
                    let mut evs = vec![set(&format!("room.xjoin.{room}.{lk}"), "", now), set(&format!("room.member.{room}.{key}"), "", now)];
                    if left.iter().any(|m| m.strip_prefix(THREAD).map_or(false, |t| !far::is(t))) { evs.push(r.set_ev(now, |x| x.members = left)) } else { evs.push(json!({"$":"RoomDeleted","id":room,"at":now})); evs.push(set(&home_key(&room), "", now)) }
                    w.also(now, evs) }) };
                if let Some(evs) = evs { let _ = self.hub.commit_many(&evs).await; }
                fail(format!("{why} (on {})", if mach.is_empty() { "that machine".to_string() } else { "this machine".to_string() }))
            }
        }
    }
    /// This machine's members of a replica, as the home is told: their live states and what they used
    async fn x_states_local(&self, room: &str) -> Value {
        let (ths, used) = { let w = self.world_read().await; (w.room(room).map(|r| r.threads()).unwrap_or_default(), w.room_used.get(room).copied().unwrap_or_default()) };
        let mut states = vec![];
        for th in ths.iter().filter(|t| !far::is(t)) { let i = self.inbox.info(th).await.unwrap_or(ThreadInfo { gone: true, ..Default::default() }); states.push(info_json(th, &i)) }
        json!({"states":states,"used":{"turns":used.turns,"tokens":used.tokens}})
    }
    /// A member's turn started or ended here: its swarm's home is told now (the idle guard there reads it), not at the next sync.
    pub(super) async fn x_state_push(self: &Arc<Self>, room: &str) {
        let Some(link) = ({ let w = self.world_read().await; home_of(&w, room) }) else { return };
        let mut p = self.x_states_local(room).await; p["room"] = json!(room);
        if let Ok(v) = self.x_send(&link, STATE, p).await { if v["gone"] == true { self.x_replica_drop(room, "its home no longer lists a member here").await } else { self.x_drain_kick(room) } }
    }
    /// The home no longer has a member here (or the room is gone there): the copy goes, and its members are told.
    async fn x_replica_drop(&self, room: &str, why: &str) {
        let now = now_s(); let _tx = self.tx_lock().await;
        let (evs, ths, name) = { let w = self.world_read().await; let Some(r) = w.room(room).filter(|_| home_of(&w, room).is_some()).cloned() else { return };
            let mut evs = vec![json!({"$":"RoomDeleted","id":room,"at":now}), set(&home_key(room), "", now)];
            for (m, _) in outbox(&w, room) { evs.push(set(&format!("{}{m}", out_prefix(room)), "", now)) }
            for (k, _) in w.settings.entries_with_prefix(&format!("room.claim.{room}.")) { evs.push(set(&k, "", now)) }
            (w.also(now, evs), r.threads().into_iter().filter(|t| !far::is(t)).collect::<Vec<_>>(), r.name.clone()) };
        if self.hub.commit_many(&evs).await.is_err() { return }
        drop(_tx);
        self.xs.used.lock().unwrap().remove(room); self.xs.ids.lock().unwrap().remove(room);
        for th in ths { let _ = self.inbox_note(&th, &format!("room:{room}:left"), &format!("[#{name}] You are no longer in this swarm ({why}): nothing more is needed from you there.")).await; }
    }
    /// The home's sync: the room is made what the home says, the posts this machine lacks are stored in the home's order, and this machine's members
    /// hear them as a local swarm's would. The answer: what this machine has now.
    async fn x_sync_recv(self: &Arc<Self>, link: &str, p: &Value) -> (u16, String) {
        let (room, now) = (gs(p, "room").to_string(), now_s());
        { let w = self.world_read().await; let known = w.rooms.get(&room).map_or(false, |r| !r.deleted);
            if !known || home_of(&w, &room).as_deref() != Some(link) { return if known { (409, "that room is not a copy of yours".into()) } else { (200, json!({"ok":true,"gone":true}).to_string()) } } }
        if p["gone"] == true { self.x_replica_drop(&room, "you were removed, or it was deleted").await; return (200, json!({"ok":true,"gone":true}).to_string()) }
        for post in p["posts"].as_array().into_iter().flatten().filter(|e| e["attachments"].is_array()) {
            let (home, r, post) = (self.hub.cfg.home.clone(), room.clone(), post.clone());
            let result = tokio::task::spawn_blocking(move || {
                use crate::files::room_images;
                let meta = room_images::prepare(&home,&r,&post["attachments"])?;
                if post["attachments"] != Value::Array(meta) { return Err("Invalid image metadata") }
                room_images::snapshot(&home,&r,gs(&post,"id"),&post["attachments"])
            }).await;
            if !matches!(result, Ok(Ok(()))) { return (400,"Invalid swarm image".into()) }
        }
        let tin = |t: &str| thread_in(t, link, |m| self.link_of_mid(m));
        let _tx = self.tx_lock().await;
        let plan = {
            let w = self.world_read().await;
            let Some(r) = w.room(&room).cloned() else { return (200, json!({"ok":true,"gone":true}).to_string()) };
            let lines = w.room_lines.get(&room).cloned().unwrap_or_default();
            let ids = self.x_ids(&room, &lines);
            let mut evs: Vec<Value> = vec![];
            // --- members, their names and colours ---
            let ms: Vec<(String, &Value)> = p["members"].as_array().into_iter().flatten().map(|m| (tin(gs(m, "thread")), m)).collect();
            if !ms.iter().any(|(t, _)| !far::is(t)) { drop(w); drop(_tx); self.x_replica_drop(&room, "you were removed").await; return (200, json!({"ok":true,"gone":true}).to_string()) }
            let members: Vec<String> = ms.iter().map(|(t, _)| format!("{THREAD}{t}")).collect();
            let budget: Budget = serde_json::from_value(p["budget"].clone()).unwrap_or(r.budget);
            let was_ended = r.ended();
            let next = Room { name: gs(p, "name").to_string(), goal: gs(p, "goal").to_string(), state: gs(p, "state").to_string(), reason: gs(p, "reason").to_string(), members: members.clone(), budget, ..r.clone() };
            let room_changed = next != r;
            if room_changed { evs.push(next.set_ev(now, |_| {})) }
            for (t, m) in &ms { let k = format!("room.member.{room}.{THREAD}{t}"); let v = m["meta"].to_string(); if m["meta"].is_object() && w.setting(&k, "") != v { evs.push(set(&k, &v, now)) } }
            let removed: Vec<String> = r.threads().into_iter().filter(|t| !far::is(t) && !members.contains(&format!("{THREAD}{t}"))).collect();
            for t in r.threads() { if !members.contains(&format!("{THREAD}{t}")) { evs.push(set(&format!("room.member.{room}.{THREAD}{t}"), "", now)) } }
            // --- claims: the home's, whole; a claim of a thread here that waited and is held now is told to it ---
            let old_claims = super::swarm::claims_of(&w, &room); let mut granted: Vec<(String, String, String)> = vec![]; let mut want: HashSet<String> = HashSet::new();
            for c in p["claims"].as_array().into_iter().flatten() {
                let (post, th) = (gs(c, "post").to_string(), tin(gs(c, "thread"))); want.insert(post.clone());
                let rec = json!({"thread":th,"files":c["files"],"locks":[],"state":c["state"]});
                let old = old_claims.iter().find(|(p, _)| *p == post).map(|(_, c)| c);
                if old.map_or(true, |o| o["thread"] != rec["thread"] || o["files"] != rec["files"] || o["state"] != rec["state"]) { evs.push(set(&super::swarm::claim_key_of(&room, &post), &rec.to_string(), now)) }
                if !far::is(&th) && c["state"] == "held" && old.map_or(false, |o| o["state"] == "waiting") { granted.push((th, post, c["files"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default())) }
            }
            for (post, _) in &old_claims { if !want.contains(post) { evs.push(set(&super::swarm::claim_key_of(&room, post), "", now)) } }
            // --- what it needs of the person ---
            let mut need = p["need"].clone(); if let Some(f) = need.get_mut("failed").and_then(Value::as_array_mut) { for x in f { let t = tin(gs(x, "thread")); x["thread"] = json!(t) } }
            // --- what the home calls this machine (its lines about the members are read the other way round here: `relabel`) ---
            let you = gs(p, "you"); if !you.is_empty() && w.setting(&me_key(&room), "") != you { evs.push(set(&me_key(&room), you, now)) }
            let need_s = if need.as_object().map_or(true, |o| o.is_empty()) { String::new() } else { need.to_string() };
            if w.setting(&super::swarm::need_key(&room), "") != need_s { evs.push(set(&super::swarm::need_key(&room), &need_s, now)) }
            // --- posts: only when they follow what this machine has ---
            let after = gs(p, "after");
            let follows = p["probe"] != true && (after.is_empty() || after == ids.last || w.has_post(after));
            let mut fresh: Vec<Value> = vec![]; let mut batch: HashSet<String> = HashSet::new();
            if follows { for e in p["posts"].as_array().into_iter().flatten() {
                let id = gs(e, "id"); if id.is_empty() || w.has_post(id) || !batch.insert(id.to_string()) { continue }
                let Some(src) = e.as_object() else { continue };
                // the kind leads the line (the log's readers find it there), then the room, then the post as the home holds it
                let mut ev = json!({"$":"RoomPosted","room":room}); let o = ev.as_object_mut().unwrap(); for (k, v) in src { if k != "$" && k != "room" { o.insert(k.clone(), v.clone()); } }
                if let Some(t) = o.get("thread").and_then(Value::as_str).map(str::to_string) { if !t.is_empty() { o.insert("thread".into(), json!(tin(&t))); } }
                if let Some(a) = o.get_mut("mentions").and_then(Value::as_array_mut) { for x in a { if let Some(t) = x.as_str().and_then(|s| s.strip_prefix(THREAD)) { *x = json!(format!("{THREAD}{}", tin(t))) } } }
                fresh.push(ev);
            } }
            // --- the ids themselves: what the home does not have goes, what this machine lacks is named ---
            let mut missing: Vec<String> = vec![]; let mut dead = 0usize;
            if let Some(a) = p["ids"].as_array() { let theirs: HashSet<&str> = a.iter().filter_map(Value::as_str).collect();
                if p["ids_all"] == true { for id in ids.all.iter().filter(|i| !theirs.contains(i.as_str())) { evs.push(json!({"$":"RoomPostDeleted","room":room,"id":id,"at":now})); dead += 1 } }
                missing = theirs.iter().filter(|i| !w.has_post(i)).take(200).map(|s| s.to_string()).collect(); }
            // a resume among the new posts releases what was held while it was paused, as a resume here does
            if fresh.iter().any(|e| e["guard"] == true && e["tags"].as_array().map_or(false, |t| t.iter().any(|x| x == "resume"))) || fresh.iter().any(|e| gs(e, "from") == "you" && gs(e, "thread").is_empty() && r.paused()) { self.release_held(&w, &r) }
            let ended_now = !was_ended && next.ended();
            let threads: Vec<String> = next.threads().into_iter().filter(|t| !far::is(t)).collect();
            evs.extend(fresh.iter().cloned());
            let evs = if evs.is_empty() { evs } else { w.also(now, evs) };
            (evs, fresh, threads, removed, granted, ended_now, next, follows, missing, dead)
        };
        let (evs, fresh, threads, removed, granted, ended_now, next, follows, missing, _dead) = plan;
        if !evs.is_empty() { if let Err(e) = self.hub.commit_many(&evs).await { return (503, format!("{e:#}")) } }
        drop(_tx);
        self.x_heard(link, now);
        // what the home says of the others' members, and of the budget
        { let mut seen = self.xs.seen.lock().unwrap();
          for m in p["members"].as_array().into_iter().flatten() { let th = tin(gs(m, "thread")); if !far::is(&th) || !m["info"].is_object() { continue } seen.insert(th, Seen { info: info_of(&m["info"]), at: now, off: m["off"].as_u64().unwrap_or(0) }); } }
        if let Ok(u) = serde_json::from_value::<Budget>(p["used"].clone()) { self.xs.used.lock().unwrap().insert(room.clone(), u); }
        self.xs.suspended.lock().unwrap().remove(&room);
        // this machine's members hear the new posts (batched as ever; the person's word and a mention at once), and what changed for them
        let mut urgent: Vec<String> = vec![]; let mut live = false;
        for e in &fresh { if !gs(e, "held").is_empty() { continue } live = true;
            let person = gs(e, "from") == "you" && gs(e, "thread").is_empty() && e["guard"] != true;
            for th in &threads { if (person || e["mentions"].as_array().map_or(false, |a| a.iter().any(|x| x.as_str() == Some(&format!("{THREAD}{th}")))) || (e["guard"] == true && e["tags"].as_array().map_or(false, |t| t.iter().any(|x| x == "resume")))) && !urgent.contains(th) { urgent.push(th.clone()) } } }
        if live && !next.ended() { self.give_later(&room, &threads, &urgent, now).await }
        for (th, post, files) in granted { let _ = self.inbox_ride(&th, &format!("room:{room}:granted:{post}"), &format!("[#{}] Your claim {post} is yours now: {files}. Edit away, and post done (reply: {post}) when it is finished.", next.name)).await; }
        for th in removed { let _ = self.inbox_note(&th, &format!("room:{room}:removed"), &format!("[#{}] You were removed from the swarm: nothing more is needed from you there.", next.name)).await; }
        if ended_now { let syn = end_synthesis(p, &fresh);
            let note = match (&next.state[..], syn) { ("done", Some((by, text))) => format!("[#{}] The swarm is done: {by} posted the synthesis. Nothing more is needed from you here.\n\n{text}", next.name),
                ("done", None) => format!("[#{}] The swarm is done. Nothing more is needed from you here.", next.name),
                _ => format!("[#{}] The swarm was stopped. Nothing more is needed from you here; let go of anything you claimed.", next.name) };
            for th in &threads { let _ = self.inbox_note(th, &format!("room:{room}:end"), &note).await; } }
        self.x_drain_kick(&room);
        let ids = { let w = self.world_read().await; let lines = w.room_lines.get(&room).cloned().unwrap_or_default(); self.x_ids(&room, &lines) };
        let mut ans = self.x_states_local(&room).await;
        ans["ok"] = json!(follows || p["probe"] == true); ans["have"] = json!(ids.last); ans["n"] = json!(ids.n); ans["digest"] = json!(format!("{:016x}", ids.digest));
        if !missing.is_empty() { ans["missing"] = json!(missing) }
        (200, ans.to_string())
    }
    /// A note from the home for one member thread here
    async fn x_tell_recv(&self, link: &str, p: &Value) -> (u16, String) {
        let th = gs(p, "thread");
        let ok = { let w = self.world_read().await; w.member_rooms.get(th).map_or(false, |rs| rs.iter().any(|r| home_of(&w, r).as_deref() == Some(link))) };
        if !ok { return (200, json!({"ok":false,"error":"that thread is in no swarm of yours here"}).to_string()) }
        let r = if p["ride"] == true { self.inbox_ride(th, gs(p, "id"), gs(p, "text")).await } else { self.inbox_note(th, gs(p, "id"), gs(p, "text")).await };
        (200, match r { Ok(()) => json!({"ok":true}), Err(e) => json!({"ok":false,"error":e}) }.to_string())
    }
    /// A member here posts in a replica (or the person does: `thread` ""): asked of the home, which logs it; while the home is away it waits in the
    /// outbox, in order, and the answer says so (a claim is not granted until the home says it is).
    pub(super) async fn x_post_send(self: &Arc<Self>, thread: &str, room: &str, link: &str, a: &Value) -> (bool, Value) {
        // the person's window names its post, so that one sent again after a lost answer is one post
        let (now, named) = (now_s(), if thread.is_empty() { gs(a, "msg") } else { "" });
        let msg = if named.is_empty() || named.len() > 64 { self.id("x", now) } else { named.to_string() };
        let mut args = json!({"text":gs(a, "text")}); for k in ["tags", "reply", "files"] { if let Some(v) = a.get(k) { args[k] = v.clone() } }
        if thread.is_empty() && a["attachments"].as_array().is_some_and(|a| !a.is_empty()) { args["attachments"] = a["attachments"].clone() }
        else if gs(a, "text").trim().is_empty() { return (false, json!({"error":"a post needs text"})) }
        if thread.is_empty() {
            args["machineTargets"] = a["machineTargets"].clone();
            crate::session::composer::mention::bind_forward(&mut args, a["machineTargets"].is_object());
        }
        let (again, empty, n, name, ended) = { let w = self.world_read().await; let o = outbox(&w, room); (o.iter().any(|(m, _)| *m == msg), o.is_empty(), o.len() as u64, w.room(room).map(|r| r.name.clone()).unwrap_or_default(), w.room(room).map_or(true, |r| r.ended())) };
        if ended { return (false, json!({"error":format!("the swarm #{name} is over: its members are not woken any more")})) }
        if again { return (true, json!({"ok":true,"room":room,"queued":true,"post":msg})) }
        let p = json!({"room":room,"thread":thread,"person":thread.is_empty(),"msg":msg,"args":args});
        if empty { match self.x_send(link, POST, p.clone()).await {
            Ok(v) => { if v["gone"] == true { self.x_replica_drop(room, "its home no longer lists a member here").await } return if v["ok"] == true { (true, v["body"].clone()) } else { (false, json!({"error":gs(&v, "error")})) } }
            Err((false, why)) => return (false, json!({"error":why})),
            Err((true, _)) => {}
        } }
        // the home is away (or older posts wait): this one waits behind them, durably
        if n >= 200 { return (false, json!({"error":format!("{} has been away too long: 200 posts already wait for it. Stop posting until it is back.", self.x_machine(link))})) }
        if args["attachments"].is_array() {
            let (home, room, msg, list) = (self.hub.cfg.home.clone(), room.to_owned(), msg.clone(), args["attachments"].clone());
            let saved = tokio::task::spawn_blocking(move || crate::files::room_images::snapshot(&home, &room, &msg, &list)).await;
            if !matches!(saved, Ok(Ok(()))) { return (false, json!({"error":"Room image unavailable"})) }
        }
        let rec = json!({"thread":thread,"person":thread.is_empty(),"args":args,"at":now,"n":n});
        if let Err(e) = self.hub.commit(&set(&format!("{}{msg}", out_prefix(room)), &rec.to_string(), now)).await { return (false, json!({"error":format!("{e:#}")})) }
        self.x_drain_kick(room);
        let claim = args["tags"].as_array().map_or(false, |t| t.iter().any(|x| x == "claim")) && args["files"].as_array().map_or(false, |f| !f.is_empty());
        let mach = self.x_machine(link);
        let mut ans = json!({"ok":true,"room":room,"queued":true,"post":msg,"note":format!("{mach}, this swarm's home, is away: your post waits here and goes on the board the moment it is back. Don't send it again.")});
        if claim { ans["claim"] = json!({"state":"waiting","files":args["files"]}); ans["note"] = json!(format!("{mach}, this swarm's home, is away, and only it grants a claim: yours waits here. Don't edit {} until the message that says the claim is yours.", if args["files"].as_array().map_or(0, Vec::len) == 1 { "that file" } else { "those files" })) }
        (true, ans)
    }
    pub(super) fn x_drain_kick(self: &Arc<Self>, room: &str) {
        if !self.xs.draining.lock().unwrap().insert(room.to_string()) { self.xs.wake.notify_waiters(); return }
        let (b, room) = (self.clone(), room.to_string()); tokio::spawn(async move { b.x_drain(&room).await; b.xs.draining.lock().unwrap().remove(&room); });
    }
    /// Send a replica's outbox, oldest first, one at a time; what the home answered each is told to its poster (it posted before the answer).
    async fn x_drain(self: &Arc<Self>, room: &str) {
        let mut fails = 0u32;
        loop {
            let (next, link, name) = { let w = self.world_read().await; let Some(l) = home_of(&w, room) else { return }; (outbox(&w, room).into_iter().next(), l, w.room(room).map(|r| r.name.clone()).unwrap_or_default()) };
            let Some((msg, rec)) = next else { return };
            let th = gs(&rec, "thread").to_string();
            let r = self.x_send(&link, POST, json!({"room":room,"thread":th,"person":rec["person"] == true,"msg":msg,"args":rec["args"]})).await;
            let (ok, body, err) = match r { Err((true, _)) => { fails += 1; tokio::select! { _ = tokio::time::sleep(std::time::Duration::from_secs(backoff(fails))) => {}, _ = self.xs.wake.notified() => {} } continue }
                Err((false, why)) => (false, Value::Null, why), Ok(v) => (v["ok"] == true, v["body"].clone(), gs(&v, "error").to_string()) };
            fails = 0;
            let gone = !ok && err.contains("no member");
            if self.hub.commit(&set(&format!("{}{msg}", out_prefix(room)), "", now_s())).await.is_err() { return }
            if gone { self.x_replica_drop(room, "its home no longer lists a member here").await; return }
            if th.is_empty() { continue }
            let text = gs(&rec["args"], "text").chars().take(80).collect::<String>();
            let note = if !ok { format!("[#{name}] Your post that waited for the swarm's home (\"{text}\") was not taken: {err}") }
                else if body["claim"]["state"] == "held" { format!("[#{name}] Your claim that waited for the swarm's home is yours now: {}. Post done (reply: {}) when it is finished.", body["claim"]["files"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default(), gs(&body, "post")) }
                else if body["claim"]["state"] == "waiting" { format!("[#{name}] Your claim that waited for the swarm's home is on the board, and waits: {} Don't edit until the message that says it is yours.", gs(&body, "note")) }
                else if body["held"] == true { format!("[#{name}] Your post that waited for the swarm's home is on the board, held: {}", gs(&body, "note")) }
                else { continue };
            let id = format!("room:{room}:out:{msg}");
            let _ = if body["claim"]["state"] == "held" { self.inbox_ride(&th, &id, &note).await } else { self.inbox_note(&th, &id, &note).await };
        }
    }
    /// The person's control of a replica's swarm: done on its home
    pub(super) async fn x_act_send(&self, room: &str, link: &str, a: &Value) -> (bool, Value) {
        let mut args = a.clone(); if let Some(o) = args.as_object_mut() { o.remove("room"); }
        match self.x_send(link, ACT, json!({"room":room,"args":args})).await {
            Ok(v) if v["ok"] == true => (true, v["body"].clone()),
            // (a home that does not know `adopt` lists the actions it has)
            Ok(v) if gs(a, "action") == "adopt" && gs(&v, "error").starts_with("action:") => (false, json!({"error":self.x_older(link, "unknown request".into(), "adding existing threads to a swarm")})),
            Ok(v) => (false, json!({"error":gs(&v, "error")})),
            Err((_, why)) => (false, json!({"error":format!("{why}: this swarm runs there, and is paused, resumed or changed there. Try again when it is back.")})),
        }
    }
    /// The minute tick of the swarms shared with other machines. A swarm of ours: its machines are told again (a heartbeat: a restart's lost sender starts,
    /// their states come back), its claims are put right. A replica: its home hears its members' states, its outbox is tried, and after `SUSPEND_AFTER`
    /// out of reach its members are told their claims are suspended.
    pub(super) async fn x_tick(self: &Arc<Self>, now: u64) {
        let (settings, swarm_rooms): (crate::ckpt::DiskMap, Vec<Room>) = {
            let w = self.world_read().await;
            (w.settings.clone(), w.rooms.values().filter(|r| r.swarm()).cloned().collect())
        };
        let mut homes: Vec<(String, Vec<String>, bool)> = vec![];
        let mut replicas: Vec<(Room, String, bool, bool)> = vec![];
        for room in swarm_rooms {
            match home_of_settings(&settings, &room.id) {
                Some(l) if !room.deleted => {
                    let mine = super::swarm::claims_from_settings(&settings, &room.id).iter().any(|(_, c)| !far::is(gs(c, "thread")));
                    let waiting = !outbox_from_settings(&settings, &room.id).is_empty();
                    replicas.push((room, l, mine, waiting));
                }
                Some(_) => {}
                None => {
                    let t = Self::x_targets_from_settings(&settings, &room);
                    let claims = !room.deleted && !room.ended() && !super::swarm::claims_from_settings(&settings, &room.id).is_empty();
                    if !t.is_empty() || claims {
                        let links = if room.ended() {
                            let m = self.xs.sync.lock().unwrap();
                            t.into_iter().filter(|l| !m.get(&(room.id.clone(), l.clone())).map_or(false, |s| s.level)).collect()
                        } else {
                            t
                        };
                        homes.push((room.id, links, claims));
                    }
                }
            }
        }
        for (room, links, claims) in homes { if !links.is_empty() { self.x_kick(&room, &links) } if claims { self.x_claims_fix(&room).await } }
        for (r, link, claims, waiting) in replicas {
            if !r.ended() || waiting { self.x_state_push(&r.id).await }
            if waiting { self.x_drain_kick(&r.id) }
            let reach = self.x_reach(&link, now);
            if claims && !r.ended() && !reach.up() && now.saturating_sub(reach.since()) >= SUSPEND_AFTER && self.xs.suspended.lock().unwrap().insert(r.id.clone()) {
                let fresh_settings = { self.world_read().await.settings.clone() };
                let mine: Vec<(String, String)> = super::swarm::claims_from_settings(&fresh_settings, &r.id).into_iter().filter(|(_, c)| !far::is(gs(c, "thread"))).map(|(_, c)| (gs(&c, "thread").to_string(), c["files"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default())).collect();
                for (th, files) in mine { let _ = self.inbox_ride(&th, &format!("room:{}:suspended:{}", r.id, reach.since()), &format!("[#{}] {}, this swarm's home, has been out of reach for {} minutes. Your claim on {files} is suspended: stop editing those files now. The home lets the claim go after {} minutes out of reach; when it is back, read the board and claim again before you go on.", r.name, self.x_machine(&link), SUSPEND_AFTER / 60, crate::agents::locks::FAR_LEASE / 60)).await; }
            }
        }
    }
    /// The requests of this lane from a linked machine (the route has vouched for the link)
    pub(super) async fn x_received(self: &Arc<Self>, link: &str, m: &str, p: &Value) -> (u16, String) {
        self.x_heard(link, now_s());
        match m {
            IMAGE => {
                let room = gs(p,"room").to_owned();
                let allowed = {
                    let w = self.world_read().await;
                    w.room(&room).is_some_and(|r| {
                        // An owner posting from the synced room list is not a member.
                        // The signed route already requires one of the owner's machines.
                        if p["mirror"] == true { return !room.starts_with("dm:") && !far::is(&room) }
                        if !r.swarm() { return self.remote_link(&r.members).iter().any(|l| l == link) }
                        match home_of(&w,&room) {
                            Some(home) => home == link,
                            None => links_of(r).iter().any(|l| l==link),
                        }
                    })
                };
                if !allowed { return (403,"Not a linked swarm".into()) }
                let (home, p) = (self.hub.cfg.home.clone(), p.clone());
                match tokio::task::spawn_blocking(move || crate::files::room_images::receive(&home,&room,&p)).await {
                    Ok(Ok(())) => (200,json!({"ok":true}).to_string()),
                    _ => (400,"Invalid swarm image".into())
                }
            }
            JOIN => self.x_join_recv(link, p).await,
            ADOPT => self.x_adopt_recv(link, p).await,
            SYNC => self.x_sync_recv(link, p).await,
            POST => self.x_post_recv(link, p).await,
            STATE => self.x_state_recv(link, p).await,
            ACT => self.x_act_recv(link, p).await,
            TELL => self.x_tell_recv(link, p).await,
            _ => (400, "unknown request".into()),
        }
    }
    /// What a board says of the machines its swarm spans (`room.sync` and the machines of the add-member picker): this machine a replica: its home and
    /// whether it answers, how many posts wait for it; the home: each machine with members, and whether it answers.
    pub(super) fn x_board(&self, w_home: Option<&str>, r: &Room, pending: usize, now: u64) -> Value {
        let row = |l: &str, n: usize| { let re = self.x_reach(l, now); json!({"link":l,"name":self.x_machine(l),"state":re.word(),"since":re.since(),"members":n}) };
        // a machine that answers again after it did not: for a while the board says it is back, and how long it was away
        let back = |l: &str| self.xs.back.lock().unwrap().get(l).copied().filter(|b| now.saturating_sub(b.0) < BACK_SHOWN).map(|b| away_for(b.0.saturating_sub(b.1)));
        let count = |n: usize| format!("{n} member{}", if n == 1 { "" } else { "s" });
        match w_home {
            Some(h) => { let re = self.x_reach(h, now); let name = self.x_machine(h);
                let (say, tone) = match re {
                    Reach::Live if pending > 0 => (format!("Sending {pending} waiting post{} to {name}…", if pending == 1 { "" } else { "s" }), "warn"),
                    Reach::Live => match back(h) { Some(a) => (format!("{name} is back (it was away {a}). Caught up: nothing waits here."), "ok"), None => (String::new(), "") },
                    Reach::Reconnecting(_) => (format!("Reconnecting to {name}… Posts made here wait and are sent when it answers."), "warn"),
                    Reach::Offline(s) => (format!("{name} is offline (since {}). The board shows what arrived before; posts made here wait and are sent when it is back.", super::api::ago(now, s)), "warn") };
                let n = r.threads().iter().filter(|t| far::is(t) && far::link(t) == h).count();
                json!({"role":"replica","home":row(h, n),"state":re.word(),"since":re.since(),"pending":pending,"say":say,"tone":tone,
                    "title":format!("Runs on {name} · {}", match re { Reach::Live => "live".to_string(), Reach::Reconnecting(_) => "reconnecting…".to_string(), Reach::Offline(s) => format!("offline since {}", super::api::ago(now, s)) })}) }
            None => { let ls = links_of(r); if ls.is_empty() { return Value::Null }
                let rows: Vec<Value> = ls.iter().map(|l| row(l, r.threads().iter().filter(|t| far::is(t) && far::link(t) == *l).count())).collect();
                let down: Vec<String> = rows.iter().filter(|x| x["state"] != "live").map(|x| if x["state"] == "offline" { format!("{} is offline (since {})", gs(x, "name"), super::api::ago(now, x["since"].as_u64().unwrap_or(now))) } else { format!("Reconnecting to {}…", gs(x, "name")) }).collect();
                let state = if rows.iter().any(|x| x["state"] == "offline") { "offline" } else if rows.iter().any(|x| x["state"] == "reconnecting") { "reconnecting" } else { "live" };
                let (say, tone) = if !down.is_empty() { (format!("{}. Its members hear the board again when it is back; a file one of them claimed is let go after {} minutes.", down.join("; "), crate::agents::locks::FAR_LEASE / 60), "warn") } else {
                    // all answer: one that came back says so, and whether it has everything yet
                    let backs: Vec<String> = ls.iter().filter_map(|l| back(l).map(|a| { let level = self.xs.sync.lock().unwrap().get(&(r.id.clone(), l.clone())).map_or(false, |s| s.have.is_some() && !s.ids);
                        format!("{} is back (it was away {a}). {}", self.x_machine(l), if level { "Caught up: it has every post and claim." } else { "Catching up…" }) })).collect();
                    if backs.is_empty() { (String::new(), "") } else { (backs.join(" "), "ok") } };
                let title = format!("Runs here · {}", rows.iter().map(|x| format!("{} on {} ({})", count(x["members"].as_u64().unwrap_or(0) as usize), gs(x, "name"), match gs(x, "state") { "reconnecting" => "reconnecting…", s => s })).collect::<Vec<_>>().join(" · "));
                json!({"role":"home","machines":rows,"state":state,"pending":0,"say":say,"tone":tone,"title":title}) }
        }
    }
    /// The owner's linked machines a member may be started on (the add-member picker, `swarm_create`'s `machine`): name, link, whether it answers
    /// What each swarm that spans machines says of them now (`x_board`'s state and sentences): a client that holds a board open reads it again when
    /// its mark moves, since a machine going away or coming back writes no line in this hub's log.
    /// A board said something of other machines: `x_watch` looks from now on.
    pub(super) fn x_spans(&self) { self.xs.spans.store(true, std::sync::atomic::Ordering::Relaxed) }
    pub async fn x_marks(&self) -> HashMap<String, String> {
        if !self.xs.spans.load(std::sync::atomic::Ordering::Relaxed) { return HashMap::new() } // (no board across machines was read here: nothing to mark, and the world is left alone)
        let w = self.world_read().await; let now = now_s();
        w.rooms.values().filter(|r| !r.deleted && r.swarm()).filter_map(|r| { let v = self.x_board(home_of(&w, &r.id).as_deref(), r, 0, now);
            (!v.is_null()).then(|| (r.id.clone(), format!("{}|{}|{}", gs(&v, "state"), gs(&v, "title"), gs(&v, "say")))) }).collect()
    }
    pub fn x_machines(&self, now: u64) -> Vec<Value> {
        let listed = self.machines();
        for (l, n, _) in &listed { self.x_name_seen(l, n) }
        // one that was listed and is away now (the finder stops listing it after a while) stays in the list, as not answering: the picker shows it and does not offer it
        let mut away: Vec<(String, String, String)> = self.xs.names.lock().unwrap().iter().filter(|(l, _)| !listed.iter().any(|m| &m.0 == *l)).map(|(l, n)| (l.clone(), n.clone(), String::new())).collect();
        away.retain(|(l, _, _)| !matches!(self.x_reach(l, now), Reach::Live)); away.sort();
        listed.into_iter().chain(away).map(|(l, n, _)| { let re = self.x_reach(&l, now); json!({"link":l,"name":if n.is_empty() { l.clone() } else { n },"state":re.word(),"since":re.since()}) }).collect()
    }
}

/// Registered with the hub: a change of a swarm's room, a post in it, a member's meta, a claim or its need goes to the machines with members in it; a lock
/// that changed puts the claims right; a member's turn on a replica is told to its home.
pub struct XOut(pub std::sync::Weak<Bots>);
impl crate::api::Observer for XOut {
    fn committed(&self, _hub: &Arc<crate::hub::Hub>, events: &[Value], _first_seq: u32) {
        let mut rooms: Vec<String> = vec![]; let mut locks = false; let mut turns: Vec<String> = vec![];
        for e in events {
            match gs(e, "$") {
                "RoomSet" | "RoomDeleted" => { let id = gs(e, "id"); if !rooms.iter().any(|r| r == id) { rooms.push(id.to_string()) } }
                "RoomPosted" | "RoomPostDeleted" => { let id = gs(e, "room"); if !rooms.iter().any(|r| r == id) { rooms.push(id.to_string()) } }
                "SettingSet" => { let k = gs(e, "key");
                    for p in ["room.member.", "room.claim.", "room.need."] { if let Some(rest) = k.strip_prefix(p) { let id = rest.split('.').next().unwrap_or(""); if !id.is_empty() && !rooms.iter().any(|r| r == id) { rooms.push(id.to_string()) } } } }
                "LockChanged" => locks = true,
                "TurnChanged" => { let th = gs(e, "thread"); if !turns.iter().any(|t| t == th) { turns.push(th.to_string()) } }
                _ => {}
            }
        }
        if rooms.is_empty() && !locks && turns.is_empty() { return }
        let Some(b) = self.0.upgrade() else { return };
        if rooms.is_empty() && !locks && !turns.iter().any(|t| b.member_of(t)) { return }
        tokio::spawn(async move {
            // Snapshot in-memory room metadata + CoW DiskMap under `bots.world`, then perform all
            // DiskMap lookups/prefix scans (`home_of_settings`, `x_targets_from_settings`, `claims_from_settings`) off-lock.
            let (settings, kick_cands, fix_cands, push_cands) = {
                let w = b.world_read().await;
                let kick_cands: Vec<Room> = rooms.iter()
                    .filter_map(|id| w.rooms.get(id).filter(|r| r.swarm()).cloned())
                    .collect();
                let fix_cands: Vec<String> = if locks {
                    w.rooms.values()
                        .filter(|r| r.swarm() && !r.deleted && !r.ended())
                        .map(|r| r.id.clone())
                        .collect()
                } else {
                    vec![]
                };
                let mut push_cands: Vec<String> = vec![];
                for t in &turns {
                    for r in w.member_rooms.get(t).into_iter().flatten() {
                        if !push_cands.contains(r) { push_cands.push(r.clone()) }
                    }
                }
                (w.settings.clone(), kick_cands, fix_cands, push_cands)
            };
            let kick: Vec<(String, Vec<String>)> = kick_cands.iter().filter_map(|r| {
                if home_of_settings(&settings, &r.id).is_some() { return None }
                let t = Bots::x_targets_from_settings(&settings, r);
                (!t.is_empty()).then(|| (r.id.clone(), t))
            }).collect();
            let fix: Vec<String> = fix_cands.into_iter().filter(|id| {
                home_of_settings(&settings, id).is_none() && !super::swarm::claims_from_settings(&settings, id).is_empty()
            }).collect();
            let push: Vec<String> = push_cands.into_iter().filter(|r| home_of_settings(&settings, r).is_some()).collect();
            for (room, links) in kick { b.x_kick(&room, &links) }
            for room in fix { b.x_claims_fix(&room).await }
            for room in push { b.x_state_push(&room).await }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn done_probe_and_post_batch_give_the_same_completion_notice() {
        let post = json!({"from":"critic","text":"final result","tags":["synthesis"]});
        let probe = json!({"probe":true,"synthesis":{"from":"critic","text":"final result"}});
        assert_eq!(end_synthesis(&probe, &[]), Some(("critic", "final result")));
        assert_eq!(end_synthesis(&json!({}), &[post]), Some(("critic", "final result")));
        assert_eq!(end_synthesis(&json!({}), &[]), None);
    }

    #[test] fn x_claims_fix_settings_helpers_match_world_methods_off_lock() {
        let mut w = super::super::world::World::default();
        w.settings.insert(home_key("r_rep"), "link1".into());
        w.settings.insert(
            "room.member.r_home.thread:t1".into(),
            json!({"name":"alex"}).to_string(),
        );
        w.settings.insert(
            "room.claim.r_home.p1".into(),
            json!({"thread":"t1","locks":["lk1"],"files":["src/a.rs"],"state":"waiting"}).to_string(),
        );
        // CoW clone off-lock must produce identical results to in-lock World helpers
        let snap = w.settings.clone();
        assert_eq!(home_of_settings(&snap, "r_rep"), home_of(&w, "r_rep"));
        assert_eq!(home_of_settings(&snap, "r_home"), home_of(&w, "r_home"));
        assert_eq!(
            super::super::swarm::claims_from_settings(&snap, "r_home"),
            super::super::swarm::claims_of(&w, "r_home"),
        );
        assert_eq!(
            super::super::swarm::member_name_from_settings(&snap, "r_home", "thread:t1"),
            super::super::swarm::member_name(&w, "r_home", "thread:t1"),
        );
        assert_eq!(
            super::super::swarm::member_name_from_settings(&snap, "r_home", "thread:missing"),
            "peer",
        );
    }
}
