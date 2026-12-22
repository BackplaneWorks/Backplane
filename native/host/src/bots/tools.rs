//! The bots' own MCP tools: what a bot's agent calls to talk to other bots, keep memory, set its space and
//! routines, and remind the person. Only a bot's thread, and a run or back office working for a bot, has them (`Bots.route`, `Run.bot`). Every tool decides under the world
//! lock, logs through `World::also` (the uberbot's ops go beside its changes) and answers (ok, body) as `Mcp.content` shapes it.
//! Ported: bot_whoami, bot_list, bot_send, bot_create, room_list, room_create, room_post, room_read, memory_*, space_set/get/page, routine_list/set/delete, project_list, project_state_set (projindex.rs),
//! project_create, notify_person, remind_person, person_timezone, voice_dictionary_add; ledger.rs has every thread's told_* and task_board_*;
//! plane.rs has plane_read's text; task_* are the term lane's; decide, escalate, charter_set and tell_person go with the mailroom's runs (bots/mail).
use super::clock::{Zones, TzRule};
use super::post::{Pending, RoomRef};
use super::rpc::{now_s, Bots};
use super::routines::{plan, Pick};
use super::sched_text::{person_rule, rel, routine_json, saved, zone_source};
use super::world::{Bot, Routine, World};
use crate::state::fam::turnend::{trim_ws as trim, policy_direct};
use serde_json::{json, Value};
use std::sync::Arc;

pub const TOOLS_JSON: &str = include_str!("tools.json");
pub const NAMES: &[&str] = &["bot_whoami", "bot_list", "bot_send", "room_list", "room_create", "room_keep", "room_post", "room_read", "memory_save", "memory_recall", "memory_forget", "memory_list",
    "space_set", "space_get", "space_page", "routine_list", "routine_set", "routine_delete", "project_list", "bot_create", "voice_dictionary_add", "plane_read", "room_join", "room_leave", "notify_person", "remind_person", "person_timezone", "project_create", "project_state_set"];
const HOP_MAX: u64 = 6;
const MAX_PAGE: usize = 262_144;

type Res = (bool, Value);
fn fail(m: &str) -> Res { (false, json!({"error":m})) }
fn said(m: &str) -> Res { (true, json!({"ok":true,"note":m})) }
fn gs<'a>(a: &'a Value, k: &str) -> &'a str { a.get(k).and_then(Value::as_str).unwrap_or("") }
fn gb(a: &Value, k: &str, d: bool) -> bool { a.get(k).and_then(Value::as_bool).unwrap_or(d) }
/// Bots.nat: a number (or its digits) in the arguments, else the default
fn gn(a: &Value, k: &str, d: usize) -> usize { match a.get(k) { Some(Value::Number(n)) => n.as_u64().map_or(d, |x| x as usize), _ => d } }

/// The tool definitions an agent is shown in a bot's thread: the JS hub's own, in its order.
pub fn defs() -> Vec<Value> { serde_json::from_str(TOOLS_JSON).unwrap_or_default() }
pub fn owns(name: &str) -> bool { NAMES.contains(&name) || super::ledger::NAMES.contains(&name) }

fn mem_json(m: &super::world::Mem) -> Value {
    let mut v = json!({"key":m.key,"kind":m.kind,"text":m.text,"tags":m.tags,"updated":m.updated});
    if m.pinned { v["pinned"] = json!(true) }
    if !m.scope.is_empty() { v["scope"] = json!(m.scope) }
    v
}
/// the bot's memories, newest first (the key decides equal times)
fn mems<'a>(w: &'a World, bot: &str) -> Vec<&'a super::world::Mem> {
    let mut v: Vec<_> = w.mems.values().filter(|m| m.bot == bot).collect(); v.sort_by(|a, c| c.updated.cmp(&a.updated).then_with(|| a.key.cmp(&c.key))); v
}
/// Bots.status: what a bot's thread is doing (a thread whose worktree is not made yet reads ready here: PARITY)
fn state(w: &World, thread: &str) -> &'static str {
    let open = |k: &str| w.asks.values().any(|(t, kind, open)| *open && t == thread && kind == k);
    if open("approval") { "approval" } else if open("question") { "input" } else { match w.turns.get(thread).map(String::as_str) { Some("running") => "working", Some("failed") => "failed", _ => "ready" } }
}
fn room_json(r: &super::world::Room) -> Value { json!({"id":r.id,"name":r.name,"members":r.members}) }
/// A later 24-hour cutoff can only shorten the newest-first prefix.
/// Keep the timestamps of *all* posts in it: even a post by the person
/// terminates the scan if its timestamp crosses the cutoff.
pub(super) struct NewsWindow {
    len: usize,
    last_line: usize,
    seen: u64,
    at: u64,
    unread: usize,
    // None for oversized rooms: retain the exact count for the same cutoff.
    posts: Option<Vec<(u64, bool)>>,
}

impl NewsWindow {
    fn count(&self, seen: u64) -> usize {
        if seen == self.seen { return self.unread }
        self.posts.iter().flatten().take_while(|(at, _)| *at > seen).filter(|(_, other)| *other).count()
    }
}

pub(super) type NewsCache = crate::retained::Cache<(String, usize), Arc<NewsWindow>, 512, { 512 << 10 }>;

/// World.rooms: the listed rooms (live, permanent, not a direct room), by id: what room_list, bot_whoami and plane_read show. An ephemeral room is no bot's context.
fn rooms(w: &World) -> Vec<&super::world::Room> { let mut v: Vec<_> = w.rooms.values().filter(|r| r.listed() && !r.id.starts_with("dm:")).collect(); v.sort_by(|a, b| a.id.cmp(&b.id)); v }
/// the open ephemeral rooms bot `me` is in, by id: its own exchanges, found by id or topic, never listed
fn exchanges<'a>(w: &'a World, me: &str) -> Vec<&'a super::world::Room> {
    let mut v: Vec<_> = w.rooms.values().filter(|r| r.live() && r.ephemeral && !r.id.starts_with("dm:") && r.members.iter().any(|m| m == me)).collect(); v.sort_by(|a, b| a.id.cmp(&b.id)); v
}
/// World.find_room: a listed room by id or by name in any case, else one of `me`'s open exchanges
fn find_room<'a>(w: &'a World, name: &str, me: &str) -> Option<&'a super::world::Room> {
    let l = name.to_lowercase(); let hit = |r: &&super::world::Room| r.id == name || r.name.to_lowercase() == l;
    rooms(w).into_iter().find(hit).or_else(|| exchanges(w, me).into_iter().find(hit))
}
/// a bot pair's room about a topic: one of the pair's open exchanges first, else a listed room of just the two
fn pair_room<'a>(w: &'a World, me: &str, name: &str, other: impl Fn(&str) -> bool) -> Option<&'a super::world::Room> {
    let fit = |r: &&super::world::Room| r.name.to_lowercase() == name.to_lowercase() && r.members.len() == 2 && r.members.iter().any(|m| m == me) && r.members.iter().any(|m| other(m));
    exchanges(w, me).into_iter().find(fit).or_else(|| rooms(w).into_iter().find(fit))
}
fn routines_of<'a>(w: &'a World, bot: &str) -> Vec<&'a Routine> { let mut v: Vec<_> = w.routines.values().filter(|r| !r.deleted && r.bot == bot).collect(); v.sort_by(|a, b| a.id.cmp(&b.id)); v }
/// the log position in a hub id (`b<secs>-<seq>`): bots made in one second keep the order they were made in
fn id_seq(id: &str) -> u64 { id.rsplit('-').next().and_then(|n| n.parse().ok()).unwrap_or(0) }
/// Room.dm
fn dm(a: &str, b: &str) -> String { if a <= b { format!("dm:{a}:{b}") } else { format!("dm:{b}:{a}") } }
/// the RoomSet that closes an ephemeral room (Life.close)
pub(super) fn close_ev(id: &str, name: &str, members: &[String], now: u64) -> Value { json!({"$":"RoomSet","id":id,"name":name,"members":members.join("\n"),"ephemeral":true,"closed":true,"at":now}) }
/// Bots.members: the maker first, then the names given as ids (a name that is no bot is dropped; name@machine stays), one per line
fn members(w: &World, me: &str, text: &str) -> String {
    let mut v = vec![me.to_string()];
    for x in text.replace([',', '\n'], " ").split(' ').filter(|x| !x.is_empty()) {
        let id = if x.contains('@') { x.to_string() } else { w.named(x).map(|b| b.id.clone()).or_else(|| w.bot(x).filter(|b| !b.deleted).map(|b| b.id.clone())).unwrap_or_default() };
        if !id.is_empty() { v.push(id) }
    }
    v.join("\n")
}

impl Bots {
    /// The bot whose thread this is, if any
    pub async fn tool_bot(&self, thread: &str) -> bool { self.world_read().await.bots.values().any(|b| !b.deleted && b.thread == thread) }

    /// One tools/call from the agent of `thread`: (ok, body)
    pub async fn tool_call(self: &Arc<Self>, thread: &str, name: &str, a: &Value) -> Res { self.tool_call_at(thread, name, a, now_s()).await }
    /// the same at a given time (a replay of a recording keeps its clock)
    pub(crate) async fn tool_call_at(self: &Arc<Self>, thread: &str, name: &str, a: &Value, now: u64) -> Res {
        if name == "project_create" { return self.t_project(thread, a, now).await } // it waits for the person, so it holds no lock
        // Bots.call.private/scoped: a back office refuses, a managed thread's notice goes through the coordinator; it takes the world's lock itself
        if name == "notify_person" {
            if let Some(r) = self.notify_relay(thread, a).await { return r }
            return self.t_notify_unlocked(thread, now, trim(gs(a, "reason")), trim(gs(a, "text")), trim(gs(a, "thread")), trim(gs(a, "ask"))).await;
        }
        // swarms (docs/SWARM.md): every thread may start one; a member thread that is no bot's posts and reads its rooms here
        if super::swarm::NAMES.contains(&name) { return self.thread_tool(thread, name, a).await }
        if super::ledger::NAMES.contains(&name) { return self.ledger_call_unlocked(thread, name, a, now).await } // Bots.route: every thread's, a bot's or not
        if name == "room_read" {
            let take: Vec<usize> = {
                let w = self.world_read().await;
                let Some(b) = w.run_bot(thread).cloned() else { drop(w); return self.thread_tool(thread, name, a).await };
                let room = gs(a, "room"); let n = gn(a, "limit", 30);
                // a closed exchange is still read by its id (kept for history)
                let id = find_room(&w, room, &b.id).or_else(|| w.rooms.get(room).filter(|r| !r.deleted && !r.id.starts_with("dm:"))).map(|r| r.id.clone()).unwrap_or_else(|| dm(&b.name, &w.named(room).map_or(room.to_string(), |o| o.name.clone())));
                let lines = w.room_lines.get(&id).cloned().unwrap_or_default();
                lines.iter().rev().take(n).rev().copied().collect()
            };
            let idxs: Vec<usize> = take.into_iter().filter(|l| *l > 0).map(|l| l - 1).collect();
            let mut out = vec![];
            for raw in self.hub.store.get_many(&idxs).unwrap_or_default() {
                if let Ok(e) = serde_json::from_str::<Value>(&raw) {
                    let mut x = json!({"from":e["from"],"text":e["text"],"at":e["at"]});
                    if e["attachments"].is_array() {
                        x["images"] = json!(crate::files::room_images::paths(&self.hub.cfg.home, gs(&e, "room"), &e["attachments"]));
                    }
                    for k in ["tags", "reply", "held"] { if e.get(k).map_or(false, |v| !v.is_null()) { x[k] = e[k].clone() } }
                    out.push(x);
                }
            }
            return (true, Value::Array(out));
        }
        if name == "bot_list" {
            let here: Vec<Value> = {
                let w = self.world_read().await;
                if w.run_bot(thread).is_none() { return fail("unknown tool") }
                let mut v: Vec<_> = w.bots.values().filter(|b| !b.deleted).collect(); v.sort_by_key(|x| (x.created, id_seq(&x.id), x.id.clone()));
                v.into_iter().map(|x| json!({"name":x.name,"id":x.id,"state":state(&w, &x.thread)})).collect()
            };
            return (true, json!({"here":here,"elsewhere":self.far_bots().await}));
        }
        if name == "plane_read" {
            { let w = self.world_read().await; if w.run_bot(thread).is_none() { return fail("unknown tool") } }
            let word = gs(a, "machine").trim(); // Fm.plan.pw: another machine's plane is asked of it (bots/far.rs)
            let idle = gb(a, "idle", false);
            if !word.is_empty() { return match self.far_plane(thread, word, idle).await { Ok(text) => (true, json!({"text":text})), Err(e) => fail(&e) } }
            return (true, json!({"text":self.plane_text_unlocked(now, idle).await}));
        }
        if name == "project_list" {
            { let w = self.world_read().await; if w.run_bot(thread).is_none() { return fail("unknown tool") } }
            return match self.project_list(gb(a, "all", false) || gb(a, "state", false), gs(a, "disposition")).await {
                Ok(v) => (true, v),
                Err(e) => fail(&e),
            };
        }
        if name == "room_post" && self.world_read().await.run_bot(thread).is_none() { return self.thread_tool(thread, name, a).await }
        if matches!(name, "memory_recall" | "memory_list") {
            let ms = {
                let w = self.world_read().await;
                let Some(bot) = w.run_bot(thread) else { return fail("unknown tool") };
                mems(&w, &bot.id).into_iter().filter(|m| gb(a, "include_archived", false) || !super::memory::archived(m, now)).cloned().collect::<Vec<_>>()
            };
            let hits = if name == "memory_list" {
                let k = gs(a, "kind");
                ms.iter().filter(|m| k.is_empty() || m.kind == k).map(mem_json).collect()
            } else {
                super::memory::rank(&ms.iter().collect::<Vec<_>>(), gs(a, "query")).into_iter()
                    .filter(|(score, _)| *score > 0.0).take(gn(a, "limit", 8)).map(|(_, m)| mem_json(m)).collect()
            };
            return (true, Value::Array(hits))
        }
        if matches!(name, "bot_whoami" | "room_list" | "space_get" | "routine_list")
            || (name == "person_timezone" && gs(a, "zone").trim().is_empty())
        {
            let w = self.world_read().await;
            return self.tool_read(&w, thread, name, a, now);
        }
        let _tx = self.tx_lock().await;
        let mut later: Option<(Pending, u64)> = None;
        let r = self.tool_mutate(thread, name, a, &mut later, now).await;
        drop(_tx);
        // the members of a room hear a post only once the lock is let go (a delivery can take a while)
        if let Some((p, hop)) = later { self.post_finish(p, hop).await }
        r
    }

    /// Synchronous read-only bot tools: never `.await` under `bots.world`.
    fn tool_read(&self, w: &World, thread: &str, name: &str, a: &Value, now: u64) -> Res {
        let Some(b) = w.run_bot(thread).cloned() else { return fail("unknown tool") };
        match name {
            "bot_whoami" => {
                let z = Zones { settings: &w.settings }; let hop = w.hops.get(&b.id).map_or(0, |h| h.now);
                let mut hooks: Vec<_> = w.hooks.values().filter(|h| h.bot == b.id && !h.revoked).collect(); hooks.sort_by(|a, c| a.id.cmp(&c.id));
                (true, json!({"name":b.name,"id":b.id,"hop":hop,"maxHop":HOP_MAX,
                    "rooms":rooms(w).into_iter().filter(|r| r.members.contains(&b.id)).map(room_json).collect::<Vec<_>>(),
                    "routines":routines_of(w, &b.id).into_iter().map(|r| routine_json(&z, r, now)).collect::<Vec<_>>(),
                    "webhooks":hooks.into_iter().map(|h| json!({"id":h.id,"name":h.name,"path":format!("/hook/{}",h.id),"last":h.last,"count":h.count})).collect::<Vec<_>>()}))
            }
            "room_list" => (true, Value::Array(rooms(w).into_iter().map(room_json).collect())),
            "space_get" => (true, json!({"spec":w.spaces.get(&b.id).cloned().unwrap_or_default(),"page":w.pages.get(&b.id).map(|p| p.0.clone()).unwrap_or_default()})),
            "routine_list" => { let z = Zones { settings: &w.settings }; (true, Value::Array(routines_of(w, &b.id).into_iter().map(|r| routine_json(&z, r, now)).collect())) }
            "person_timezone" => {
                let z = Zones { settings: &w.settings };
                let rule = person_rule(&z, now); let o = rule.off(now);
                (true, json!({"zone":z.person(),"source":zone_source(&z),"offset":TzRule::offset_text(&o),"abbreviation":TzRule::abbr(&o),"localTime":rule.show(now),"iso":rule.iso(now)}))
            }
            _ => fail("unknown tool"),
        }
    }

    /// Mutating bot tools: caller holds `tx_lock()` and must NOT hold `bots.world`; every `world_read()` scope drops before any `.await`.
    async fn tool_mutate(self: &Arc<Self>, thread: &str, name: &str, a: &Value, later: &mut Option<(Pending, u64)>, now: u64) -> Res {
        let b = {
            let w = self.world_read().await;
            let Some(b) = w.run_bot(thread).cloned() else { return fail("unknown tool") };
            b
        };
        match name {
            "bot_list" | "room_read" | "plane_read" | "notify_person" => fail("handled outside world lock"),
            "bot_send" => self.t_send(&b, now, a, later).await,
            "room_keep" => {
                let evs = {
                    let w = self.world_read().await;
                    let Some(r) = find_room(&w, gs(a, "room"), &b.id).or_else(|| w.rooms.get(gs(a, "room")).filter(|r| !r.deleted)).cloned() else { return fail("no such room (its id, or the topic of one of your exchanges)") };
                    if !r.ephemeral { return said("that room is permanent already") }
                    w.also(now, vec![json!({"$":"RoomSet","id":r.id,"name":r.name,"members":r.members.join("\n"),"ephemeral":false,"closed":false,"at":now})])
                };
                self.commit_evs(evs).await.map_or_else(|e| fail(&e), |_| said("kept: the room is permanent now, listed and shown to the person"))
            }
            "room_create" => {
                let keep = gb(a, "keep", false);
                let (rid, evs) = {
                    let w = self.world_read().await;
                    let ms = members(&w, &b.id, gs(a, "members"));
                    if let Err(e) = self.far_members_ok(&ms.lines().map(str::to_string).collect::<Vec<_>>()) { return fail(&e) }
                    let rid = self.hub_id("r", now);
                    // a bot's room is for one exchange unless the person asked for one that lasts (`keep`)
                    let ev = json!({"$":"RoomSet","id":rid,"name":a.get("name").and_then(Value::as_str).unwrap_or("room"),"members":ms,"ephemeral":!keep,"at":now});
                    (rid, w.also(now, vec![ev]))
                };
                self.commit_evs(evs).await.map_or_else(|e| fail(&e), |_| if keep { said("room made") } else { (true, json!({"ok":true,"room":rid,"note":"room made for this exchange: post and read it by its id; it is listed to nobody and closes when the exchange ends"})) })
            }
            "room_join" | "room_leave" => self.t_room_membership(&b, now, name == "room_join", a).await,
            "room_post" => {
                let rr = {
                    let w = self.world_read().await;
                    if let Some(r) = w.rooms.get(gs(a, "room")).filter(|r| r.closed && !r.deleted) { return fail(&format!("#{} is closed: that exchange is over. bot_send starts a new one", r.name)) }
                    let Some(room) = find_room(&w, gs(a, "room"), &b.id).cloned() else { return fail("no such room here (room_list). A room on another machine: room_join it with `machine` first (it is copied here), then post; or bot_send name@machine") };
                    RoomRef { id: room.id, name: room.name, members: room.members }
                };
                self.t_post_a(&b, now, &rr, a, vec![], later, |_| said("posted")).await
            }
            "memory_save" => {
                let key = super::rpc::mem_key(gs(a, "key"));
                let kind = super::rpc::mem_kind(gs(a, "kind"));
                let text = gs(a, "text");
                let mut ev = json!({"$":"MemorySaved","bot":b.id,"key":key,"kind":kind,"text":text,"tags":gs(a, "tags"),"at":now});
                if let Some(v) = a.get("pinned") {
                    if !v.is_boolean() { return fail("pinned must be a boolean") }
                    ev["pinned"] = v.clone();
                }
                if let Some(v) = a.get("scope") {
                    let Some(scope) = v.as_str().map(str::trim) else { return fail("scope must be a string") };
                    if !matches!(scope, "" | "global") && !scope.strip_prefix("project:").is_some_and(|id| !id.is_empty() && !id.contains(char::is_whitespace)) {
                        return fail("use global, project:<id>, or an empty scope")
                    }
                    ev["scope"] = json!(scope);
                }
                let (evs, note) = {
                    let w = self.world_read().await;
                    (w.also(now, vec![ev]), super::memory::guidance(&mems(&w, &b.id), &key, &kind, text))
                };
                self.commit_evs(evs).await.map_or_else(|e| fail(&e), |_| said(&note))
            }
            "project_state_set" => self.project_state_set(&format!("bot:{}", b.id), a, now).await.map_or_else(|e| fail(&e), |row| (true, row)),
            "memory_forget" => {
                let evs = { let w = self.world_read().await; w.also(now, vec![json!({"$":"MemoryForgot","bot":b.id,"key":gs(a, "key"),"at":now})]) };
                self.commit_evs(evs).await.map_or_else(|e| fail(&e), |_| said("forgotten"))
            }
            "space_set" => {
                let spec = gs(a, "spec");
                if !lenient_json(spec) { return fail("that is not valid JSON") }
                let evs = { let w = self.world_read().await; w.also(now, vec![json!({"$":"SpaceSet","bot":b.id,"spec":spec,"at":now})]) };
                self.commit_evs(evs).await.map_or_else(|e| fail(&e), |_| said("your space is updated"))
            }
            "space_page" => {
                let html = gs(a, "html");
                if html.chars().count() > MAX_PAGE { return fail("the page is over 256 KB") }
                let evs = { let w = self.world_read().await; w.also(now, vec![json!({"$":"SpacePageSet","bot":b.id,"html":html,"at":now})]) };
                self.commit_evs(evs).await.map_or_else(|e| fail(&e), |_| said(if html.is_empty() { "your page is removed" } else { "your page is updated" }))
            }
            "routine_set" => self.t_routine_set(&b, now, a).await,
            "routine_delete" => {
                let id = gs(a, "id");
                let evs = {
                    let w = self.world_read().await;
                    if !w.routines.get(id).map_or(false, |r| r.bot == b.id) { return fail("that routine is not yours") }
                    w.also(now, vec![json!({"$":"RoutineDeleted","id":id,"at":now})])
                };
                self.commit_evs(evs).await.map_or_else(|e| fail(&e), |_| said("deleted"))
            }
            "bot_create" => self.t_spawn(&b, now, a).await,
            "remind_person" => {
                let text = gs(a, "text").trim().to_string();
                if text.is_empty() { return fail("say what to remind them of (text)") }
                let (evs, note) = {
                    let w = self.world_read().await;
                    let z = Zones { settings: &w.settings };
                    match plan(&z, now, gs(a, "tz"), "", gs(a, "at"), None) {
                        Pick::Bad(m) => return fail(&m),
                        Pick::Plan { once, tz, .. } => {
                            let rid = self.hub_id("o", now); let rule = person_rule(&z, now);
                            let note = format!("I'll remind them {} ({}): {text}", rule.show(once), rel(now, once));
                            let evs = w.also(now, vec![json!({"$":"RoutineSet","id":rid,"bot":b.id,"name":text.chars().take(48).collect::<String>(),"cron":"","prompt":text,"on":true,"at":now}),
                                json!({"$":"RoutinePlan","id":rid,"once":once,"tz":tz,"kind":"remind","by":b.id,"at":now})]);
                            (evs, note)
                        }
                    }
                };
                self.commit_evs(evs).await.map_or_else(|e| fail(&e), |_| said(&note))
            }
            "person_timezone" => self.t_zone(now, gs(a, "zone").trim()).await,
            "voice_dictionary_add" => {
                let term = trim(gs(a, "term")); let n = term.chars().count();
                if n == 0 || n > 80 { return fail("a term is 1 to 80 characters") }
                let (k, v) = crate::voice::dictation::entry_kv(&term);
                let evs = { let w = self.world_read().await; w.also(now, vec![json!({"$":"SettingSet","key":k,"value":v,"at":now})]) };
                match self.commit_evs(evs).await { Ok(()) => said(&format!("added {term} to the voice dictionary")), Err(e) => fail(&e) }
            }
            _ => fail("unknown tool"),
        }
    }

    /// Commit a tool's pre-planned events (already wrapped with `World::also`) outside `bots.world`.
    async fn commit_evs(&self, evs: Vec<Value>) -> Result<(), String> { self.hub.commit_many(&evs).await.map(|_| ()).map_err(|e| format!("{e:#}")) }

    /// room_join / room_leave: the bot's own membership; with `machine`, the room lives on that machine (it is replicated here once the bot is in it)
    async fn t_room_membership(&self, b: &Bot, now: u64, join: bool, a: &Value) -> Res {
        let (room, machine) = (gs(a, "room").trim(), gs(a, "machine").trim());
        if room.is_empty() { return fail("name the room (room_list)") }
        if !machine.is_empty() { return match self.far_membership(&b.name, join, room, machine).await { Ok(()) => said(if join { "joined; the room is copied here in a moment" } else { "left" }), Err(e) => fail(&e) } }
        let evs = {
            let w = self.world_read().await;
            let Some(r) = find_room(&w, room, &b.id).cloned() else { return fail("no such room (room_list; with `machine`, one on another machine)") };
            let has = r.members.contains(&b.id);
            if join == has { return said(if join { "you are in it already" } else { "you are not in it" }) }
            let ms: Vec<String> = if join { let mut v = r.members.clone(); v.push(b.id.clone()); v } else { r.members.iter().filter(|m| **m != b.id).cloned().collect() };
            w.also(now, vec![json!({"$":"RoomSet","id":r.id,"name":r.name,"members":ms.join("\n"),"at":now})])
        };
        self.commit_evs(evs).await.map_or_else(|e| fail(&e), |_| said(if join { "joined" } else { "left" }))
    }

    /// A bot's post in a room: within the depth bound the post goes out at the next hop; past it, held (kept in the room for the person, heard by no bot)
    async fn t_post(&self, b: &Bot, now: u64, room: &RoomRef, text: &str, before: Vec<Value>, later: &mut Option<(Pending, u64)>, said: impl Fn(&RoomRef) -> Res) -> Res {
        self.t_post_a(b, now, room, &json!({"text":text}), before, later, said).await
    }
    /// A bot's post (room_post, bot_send): its hop is one past its turn's, and the room's guards decide (swarm::member_post_unlocked); the hop past the backstop holds it.
    #[allow(clippy::too_many_arguments)]
    async fn t_post_a(&self, b: &Bot, now: u64, room: &RoomRef, a: &Value, before: Vec<Value>, later: &mut Option<(Pending, u64)>, said: impl Fn(&RoomRef) -> Res) -> Res {
        let hop = { let w = self.world_read().await; w.hops.get(&b.id).map_or(0, |h| h.now) + 1 };
        let who = super::swarm::Who { member: b.id.clone(), meta: b.name.to_lowercase(), name: b.name.clone(), thread: b.thread.clone(), hop, bot: true, mid: String::new() };
        let (ans, pending, _claim) = match self.member_post_unlocked(now, &who, room, a, before).await { Ok(x) => x, Err(e) => return fail(&e) };
        *later = Some((pending, hop));
        let r = said(room);
        if ans["held"] == true { return (true, json!({"ok":true,"held":true,"closed":ans["closed"] == true,"note":ans["note"]})) }
        if !r.0 { return r }
        let mut out = r.1; if let Some(o) = out.as_object_mut() { for k in ["mentioned"] { if !ans[k].is_null() { o.insert(k.into(), ans[k].clone()); } } } (true, out)
    }

    async fn t_send(&self, b: &Bot, now: u64, a: &Value, later: &mut Option<(Pending, u64)>) -> Res {
        let (to, direct, topic) = (gs(a, "to"), gb(a, "direct", false), gs(a, "topic").trim());
        // Life.make: the room bot_send makes is for this exchange (listed to nobody, closed when it ends) unless the person asked for one that lasts
        let keep = gb(a, "keep", false);
        if let Some((name, mach)) = to.rsplit_once('@') { // a bot on a linked machine: the room is shared with it (bots/far.rs)
            let Some(link) = self.machine_link(mach) else { return fail(&format!("no linked machine called {mach} (see bot_list)")) };
            if direct { return fail("a private message to a bot on another machine is not available: give a `topic`") }
            let theirs = format!("{name}@{link}");
            let rname = if topic.is_empty() { let (x, y) = (b.name.to_lowercase(), format!("{}@{}", name.to_lowercase(), mach.to_lowercase())); if x <= y { format!("{x} + {y}") } else { format!("{y} + {x}") } } else { topic.chars().take(60).collect() };
            let (rr, before) = {
                let w = self.world_read().await;
                let found = pair_room(&w, &b.id, &rname, |m| m.to_lowercase() == theirs.to_lowercase() || m.rsplit_once('@').map_or(false, |(n, mm)| n.eq_ignore_ascii_case(name) && self.machine_link(mm).as_deref() == Some(link.as_str()))).cloned();
                match found {
                    Some(r) => (RoomRef { id: r.id, name: r.name, members: r.members }, vec![]),
                    None => { let id = self.hub_id("r", now); let ms = vec![b.id.clone(), theirs];
                        let ev = json!({"$":"RoomSet","id":id,"name":rname,"members":ms.join("\n"),"ephemeral":!keep,"at":now}); (RoomRef { id, name: rname, members: ms }, vec![ev]) }
                }
            };
            return self.t_post(b, now, &rr, gs(a, "text"), before, later, |r| (true, json!({"ok":true,"room":r.id,"roomName":r.name,"note":format!("posted in #{}, shared with {to}; keep everything about this request there", r.name)}))).await
        }
        let text = gs(a, "text");
        enum LocalSend { Direct(RoomRef, String), Room(RoomRef, Vec<Value>, bool) }
        let plan = {
            let w = self.world_read().await;
            let Some(t) = w.named(to).cloned().or_else(|| w.bot(to).filter(|x| !x.deleted).cloned()) else { return fail("no bot by that name here (see bot_list)") };
            if t.id == b.id { return fail("that is you") }
            if direct {
                let rr = RoomRef { id: dm(&b.name, &t.name), name: t.name.clone(), members: vec![t.id.clone()] };
                LocalSend::Direct(rr, t.name.clone())
            } else {
                // Req.send: the request goes to the room the two bots already have about this topic, else a new one
                let name = if topic.is_empty() { let (x, y) = (b.name.to_lowercase(), t.name.to_lowercase()); if x <= y { format!("{x} + {y}") } else { format!("{y} + {x}") } } else { topic.chars().take(60).collect() };
                let found = pair_room(&w, &b.id, &name, |m| m == t.id).cloned();
                let (rr, before) = match found {
                    Some(r) => (RoomRef { id: r.id, name: r.name, members: r.members }, vec![]),
                    None => { let id = self.hub_id("r", now); let ms = vec![b.id.clone(), t.id.clone()];
                        let ev = json!({"$":"RoomSet","id":id,"name":name,"members":ms.join("\n"),"ephemeral":!keep,"at":now}); (RoomRef { id, name, members: ms }, vec![ev]) }
                };
                let eph = w.rooms.get(&rr.id).map_or(!keep, |r| r.ephemeral);
                LocalSend::Room(rr, before, eph)
            }
        };
        match plan {
            LocalSend::Direct(rr, n) => self.t_post(b, now, &rr, text, vec![], later, move |_| said(&format!("sent to {n}"))).await,
            LocalSend::Room(rr, before, eph) => self.t_post(b, now, &rr, text, before, later, move |r| (true, json!({"ok":true,"room":r.id,"roomName":r.name,
                "note":if eph { format!("posted in #{}, this request's own room (listed to nobody; it closes when the exchange ends); keep everything about this request there (bot_send with the same topic, or room_post with its id)", r.name) }
                    else { format!("posted in #{}, where the person can follow it; keep everything about this request there (bot_send with the same topic, or room_post)", r.name) }}))).await,
        }
    }

    async fn t_routine_set(&self, b: &Bot, now: u64, a: &Value) -> Res {
        let rid_in = gs(a, "id");
        let (evs, note) = {
            let w = self.world_read().await;
            let ex = w.routines.get(rid_in).filter(|r| !r.deleted);
            if !rid_in.is_empty() && !w.routines.get(rid_in).map_or(false, |r| r.bot == b.id) { return fail("that routine is not yours") }
            let z = Zones { settings: &w.settings };
            match plan(&z, now, gs(a, "tz"), gs(a, "schedule"), gs(a, "at"), ex) {
                Pick::Bad(m) => return fail(&m),
                Pick::Plan { cron, once, tz } => {
                    let rid = if rid_in.is_empty() { self.hub_id("o", now) } else { rid_in.to_string() };
                    let (name, prompt, on) = (a.get("name").and_then(Value::as_str).unwrap_or("routine"), gs(a, "prompt"), gb(a, "on", true));
                    let kind = w.routines.get(rid_in).map_or("", |r| r.kind.as_str());
                    let evs = vec![json!({"$":"RoutineSet","id":rid,"bot":b.id,"name":name,"cron":cron,"prompt":prompt,"on":on,"at":now}),
                        json!({"$":"RoutinePlan","id":rid,"once":once,"tz":tz,"kind":kind,"by":b.id,"at":now})];
                    // the routine as it will stand (World.routine_set / routine_plan)
                    let old = w.routines.get(&rid).cloned();
                    let (was_on, deleted, last, created, slot) = old.map_or((false, true, 0, 0, 0), |o| (o.on, o.deleted, o.last, o.created, o.slot));
                    let was = was_on && !deleted;
                    let after = Routine { by: b.id.clone(), id: rid.clone(), bot: b.id.clone(), name: name.into(), cron, prompt: prompt.into(), on, last: if !was && on { now } else { last }, created: if deleted { now } else { created }, deleted: false,
                        once, tz, kind: kind.into(), done: false, slot: 0 };
                    let _ = slot;
                    let note = format!("routine saved: {}", saved(&z, &after, now));
                    (w.also(now, evs), note)
                }
            }
        };
        self.commit_evs(evs).await.map_or_else(|e| fail(&e), |_| said(&note))
    }

    /// Bots.spawn: a sub-bot (a persistent bot of its own, this one its maker): at most Spawn.max levels below a person-made bot, Spawn.kids of them each
    async fn t_spawn(self: &Arc<Self>, b: &Bot, now: u64, a: &Value) -> Res {
        const MAX_DEPTH: u64 = 2; const KIDS: usize = 8;
        let name = gs(a, "name").trim().to_string();
        // Spawn.depth: how far below a person-made bot this one sits (walks at most four makers)
        let parents = self.hub.settings_with_prefix("bot.parent.").await;
        let (mut depth, mut cur) = (0u64, b.id.clone());
        for _ in 0..4 { let p = parents.get(&format!("bot.parent.{cur}")).cloned().unwrap_or_default(); if !p.is_empty() { depth += 1 } cur = p }
        if depth + 1 > MAX_DEPTH { return fail("bots made by bots go at most 2 levels deep; ask the person, or a bot higher up") }
        let live_ids: Vec<String> = { let w = self.world_read().await; w.bots.values().filter(|x| !x.deleted).map(|x| x.id.clone()).collect() };
        let kids = live_ids.iter().filter(|id| parents.get(&format!("bot.parent.{id}")).map(String::as_str) == Some(b.id.as_str())).count();
        if kids >= KIDS { return fail("you keep 8 sub-bots already; ask the person to retire one") }
        if !super::rpc::name_ok(&name) { return fail("a bot's name is 1 to 24 letters, digits, - or _") }
        if self.world_read().await.named(&name).is_some() { return fail(&format!("a bot named {name} already exists")) }
        let (bot, th) = (self.hub_id("b", now), self.hub_id("t", now));
        let provider = { let p = gs(a, "provider"); if p.is_empty() { self.hub.model().await.threads.get(&b.thread).map(|t| t.provider.clone()).unwrap_or_default() } else { p.to_string() } };
        let model = crate::settings::models::sanitize_model_now(&provider, gs(a, "model"));
        let evs = vec![json!({"$":"ThreadCreated","id":th,"project":"","title":name,"env":"local","branch":"","worktree":"","provider":provider,"model":model,"at":now}),
            super::catrig::with(json!({"$":"BotSet","id":bot,"name":name,"thread":th,"look":super::cat::look_of(&name),"persona":gs(a, "persona"),"at":now}), super::cat::look_of(&name), true, ""),
            json!({"$":"SettingSet","key":format!("bot.parent.{bot}"),"value":b.id,"at":now})];
        let evs = self.accounts_created(evs).await;
        let all = {
            let w = self.world_read().await;
            if w.named(&name).is_some() { return fail(&format!("a bot named {name} already exists")) }
            w.also(now, evs)
        };
        if let Err(e) = self.commit_evs(all).await { return fail(&e) }
        let me = self.clone(); let (b2, t2) = (bot.clone(), th.clone()); self.job(async move { me.home_pub(&b2, &t2).await }); // BotFx home
        (true, json!({"bot":bot,"name":name,"note":format!("{name} is made: talk to it with bot_send")}))
    }

    /// the state as the log has it, for a hub whose state lane has not started or is still folding
    pub(super) fn state_folded(&self) -> crate::state::State {
        let mut st = crate::state::State::default();
        let total = self.hub.store.len();
        let mut at = 0usize;
        while at < total {
            let to = (at + 4096).min(total);
            let Ok(lines) = self.hub.store.range(at, to) else { break };
            if lines.is_empty() { break }
            for l in &lines { st.apply_line(l); }
            at += lines.len();
        }
        st
    }
    /// Plane.rooms.go: each room's unread posts (those since the setting room.seen.<room>, or the last day, that the person did not write) and the last one's time
    /// Plane.read of this machine (reads room news outside `bots.world`).
    pub(super) async fn plane_text_unlocked(&self, now: u64, idle: bool) -> String {
        let rooms = self.room_news_unlocked(now).await;
        let pw = {
            let w = self.world_read().await;
            super::plane::PlaneWorld::from_world(&w, now)
        };
        let text = crate::statehost::policies().and_then(|p| p.with_state(|st| super::plane::read_snap(st, &pw, &rooms, now, idle)));
        match text { Some(t) => t, None => { let st = self.state_folded(); super::plane::read_snap(&st, &pw, &rooms, now, idle) } }
    }
    pub(super) async fn room_news_unlocked(&self, now: u64) -> Vec<super::plane::RoomNews> {
        let seen_map = self.hub.settings_with_prefix("room.seen.").await;
        let default_seen = now.saturating_sub(86400);
        let generation = self.hub.store.quarantine_count();
        enum Slot {
            Hit { id: String, name: String, window: Arc<NewsWindow>, seen: u64 },
            Miss { id: String, name: String, lines: Vec<usize>, seen: u64 },
        }
        let slots: Vec<Slot> = {
            let w = self.world_read().await;
            let mut cache = self.room_news_cache.lock().unwrap();
            let mut key_buf = String::with_capacity(48);
            rooms(&w).into_iter().map(|r| {
                let lines = w.room_lines.get(&r.id).map(Vec::as_slice).unwrap_or(&[]);
                let len = lines.len();
                let last_line = lines.last().copied().unwrap_or(0);
                key_buf.clear();
                key_buf.push_str("room.seen.");
                key_buf.push_str(&r.id);
                let seen = seen_map
                    .get(key_buf.as_str())
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(default_seen);
                if let Some(c) = cache.get((r.id.clone(), generation)) {
                    if c.len == len && c.last_line == last_line && (seen == c.seen || (seen > c.seen && c.posts.is_some())) {
                        return Slot::Hit { id: r.id.clone(), name: r.name.clone(), window: c, seen };
                    }
                }
                Slot::Miss { id: r.id.clone(), name: r.name.clone(), lines: lines.to_vec(), seen }
            }).collect()
        };
        let mut last_idxs: Vec<usize> = Vec::new();
        let mut last_pos: Vec<Option<usize>> = Vec::with_capacity(slots.len());
        for s in &slots {
            if let Slot::Miss { lines, .. } = s {
                if let Some(&l) = lines.last().filter(|&&l| l > 0) {
                    last_pos.push(Some(last_idxs.len()));
                    last_idxs.push(l - 1);
                    continue;
                }
            }
            last_pos.push(None);
        }
        let newest_raw = if last_idxs.is_empty() {
            Vec::new()
        } else {
            self.hub.store.get_many(&last_idxs).unwrap_or_default()
        };
        let mut updates = Vec::new();
        let mut out = Vec::with_capacity(slots.len());
        for (slot, pos) in slots.into_iter().zip(last_pos) {
            let Slot::Miss { id, name, lines, seen } = slot else {
                if let Slot::Hit { id, name, window, seen } = slot {
                    out.push(super::plane::RoomNews { id, name, unread: window.count(seen), at: window.at });
                }
                continue;
            };
            let (mut unread, mut last) = (0, 0);
            let mut posts = Some(Vec::new());
            let mut record = |at, other: bool| {
                if other { unread += 1 }
                if let Some(p) = &mut posts {
                    if p.len() < 16_384 { p.push((at, other)); } else { posts = None; }
                }
            };
            let mut complete = true;
            if let Some(p) = pos {
                let mut need_older = false;
                if let Some(raw) = newest_raw.get(p) {
                    if let Ok(e) = serde_json::from_str::<Value>(raw) {
                        let at = e["at"].as_u64().unwrap_or(0);
                        last = at;
                        if at > seen {
                            record(at, e["from"] != "you");
                            need_older = true;
                        }
                    } else {
                        need_older = true;
                    }
                } else {
                    complete = false;
                    need_older = true;
                }
                if need_older && lines.len() > 1 {
                    for chunk in lines[..lines.len() - 1].rchunks(32) {
                        let idxs: Vec<usize> = chunk.iter().rev().copied().filter(|&l| l > 0).map(|l| l - 1).collect();
                        let Ok(raws) = self.hub.store.get_many(&idxs) else { complete = false; break };
                        let mut done = false;
                        for raw in raws {
                            let Ok(e) = serde_json::from_str::<Value>(&raw) else { continue };
                            let at = e["at"].as_u64().unwrap_or(0);
                            if last == 0 { last = at }
                            if at <= seen { done = true; break }
                            record(at, e["from"] != "you");
                        }
                        if done { break }
                    }
                }
            }
            let last_line = lines.last().copied().unwrap_or(0);
            if complete {
                updates.push((id.clone(), NewsWindow { len: lines.len(), last_line, seen, at: last, unread, posts }));
            }
            out.push(super::plane::RoomNews { id, name, unread, at: last });
        }
        if !updates.is_empty() {
            let mut cache = self.room_news_cache.lock().unwrap();
            for (id, window) in updates {
                let bytes = 128 + id.capacity() + window.posts.as_ref().map_or(0, Vec::capacity) * std::mem::size_of::<(u64, bool)>();
                cache.put((id, generation), Arc::new(window), bytes);
            }
        }
        out
    }

    /// What notify_person reads of the thread (NO.Turn.of.state, NO.Policy.person): the message its turn answers (not one still queued) as (text, at), and the person's last
    /// message's id. Uses `PolicyState`'s O(1) `person_id` and `ThreadMeta::recent_user_seqs` (1 `store.get_many` call) when available so long threads with >32 trailing
    /// `ActivityLogged` entries never hydrate their entire history.
    async fn turn_of(&self, thread: &str) -> ((String, u64), String) {
        let queued = self.inbox.queued(thread).await;
        let mut turn: Option<(String, u64)> = None;
        let mut person: Option<String> = crate::statehost::with_state_of(&self.hub, |st| {
            st.ext.sum.get(thread).map(|s| s.person_id.clone()).unwrap_or_default()
        });
        let recent_user_seqs = { let m = self.hub.model().await; m.recent_user_seqs(thread) };
        if !recent_user_seqs.is_empty() {
            let ents: Vec<crate::model::Ent> = recent_user_seqs.into_iter().map(|seq| crate::model::Ent { seq, ord: 0 }).collect();
            if let Ok(rows) = crate::model::hydrate_rows(&self.hub.store, &ents, true) {
                for r in rows.into_iter().filter(|r| r.kind == "msg" && r.role == "user") {
                    if turn.is_none() && !queued.contains(&r.id) { turn = Some((r.text.clone(), r.at)) }
                    if person.is_none() && policy_direct(&r.id, &r.text) { person = Some(r.id.clone()) }
                    if turn.is_some() && person.is_some() { break }
                }
            }
        }
        if turn.is_none() || person.is_none() {
            let ents_snap = { let m = self.hub.model().await; m.thread_ents_snap(thread, 0) };
            let resolved = ents_snap.resolve();
            let first_ents = resolved.latest_context_ents(32);
            if let Ok(rows) = crate::model::hydrate_rows(&self.hub.store, &first_ents, true) {
                for r in rows.into_iter().filter(|r| r.kind == "msg" && r.role == "user") {
                    if turn.is_none() && !queued.contains(&r.id) { turn = Some((r.text.clone(), r.at)) }
                    if person.is_none() && policy_direct(&r.id, &r.text) { person = Some(r.id.clone()) }
                    if turn.is_some() && person.is_some() { break }
                }
            }
            if (turn.is_none() || person.is_none()) && first_ents.len() == 32 {
                let all_ents = resolved.latest_context_ents(usize::MAX);
                for chunk in all_ents.get(32..).unwrap_or(&[]).chunks(64) {
                    let Ok(rows) = crate::model::hydrate_rows(&self.hub.store, chunk, true) else { break };
                    for r in rows.into_iter().filter(|r| r.kind == "msg" && r.role == "user") {
                        if turn.is_none() && !queued.contains(&r.id) { turn = Some((r.text.clone(), r.at)) }
                        if person.is_none() && policy_direct(&r.id, &r.text) { person = Some(r.id.clone()) }
                        if turn.is_some() && person.is_some() { break }
                    }
                    if turn.is_some() && person.is_some() { break }
                }
            }
        }
        (turn.unwrap_or_default(), person.unwrap_or_default())
    }

    /// Bots.notify: runs all slow history scans (`told_all`, `turn_of`, `tail`) outside `bots.world`,
    /// then takes `tx_lock()` for the atomic `alert.{th}` check + commit (dropping `world_read()` before `commit_many`).
    async fn t_notify_unlocked(&self, thread: &str, now: u64, reason: &str, text: &str, link: &str, ask: &str) -> Res {
        let (b, source) = {
            let w = self.world_read().await;
            let Some(b) = w.run_bot(thread).cloned() else { return fail("unknown tool") };
            let source = crate::push::Source::notify(&w, &b.id);
            (b, source)
        };
        if text.is_empty() { return fail("Say what the person should know.") }
        // Push.gate: the only source a bot can hold, and it is the uberbot's; a repeat is refused against the told records before anything is recorded
        if crate::push::repeat(reason, &self.told_all().await, now, text) { return fail("Not sent: the person was already told this in the last day. told_check shows when.") }
        if !link.is_empty() && !self.hub.model().await.threads.contains_key(link) { return fail("Not sent: no such thread to link to.") }
        if !ask.is_empty() && crate::data::ask_thread(&self.hub, ask).filter(|t| link.is_empty() || t == link).is_none() { return fail("Not sent: no such open approval on that thread.") }
        let th = &b.thread; let ((trigger, start), pid) = self.turn_of(th).await;
        let backend = {
            let ents_snap = { let m = self.hub.model().await; m.thread_ents_snap(th, 0) };
            let picks = ents_snap.resolve().page_picks(0, 48);
            let rows = crate::model::Model::hydrate_page(&self.hub.store, picks).map(|p| p.rows).unwrap_or_default();
            crate::present::thread::last_input_backend(&rows)
        };
        let _tx = self.tx_lock().await;
        let rec = self.hub.setting(&format!("alert.{th}")).await.unwrap_or_default();
        let f: Vec<&str> = rec.splitn(5, '\t').collect(); let field = |i: usize| f.get(i).copied().unwrap_or("");
        let mem = field(2).to_string();
        // Bots.notify.used: an alert this turn already: a note record written since its message
        let used = field(0) == "note" && field(3).chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u64>().unwrap_or(0) >= start;
        let on = |name: &'static str| { let hub = self.hub.clone(); async move { hub.setting(&format!("notify.{name}")).await.as_deref() != Some("off") } }; // Policy.on: these default on
        let (on, settled) = match reason {
            "needs_you" => { if used { return fail("Not sent: already alerted the person this turn.") } (on("needs").await, mem) }
            "reminder" | "digest" => {
                if !trigger.starts_with("[routine: ") { return fail("Not sent: reminders and digests alert only from a routine the person scheduled. Use routine_set (or remind_person) to schedule it.") }
                if used { return fail("Not sent: already alerted the person this turn.") } (on("reminders").await, mem)
            }
            "done" => { if pid.is_empty() || pid == mem { return fail("Not sent: the person was already told this work is done, or they did not ask for it here.") } (on("settled").await, pid) }
            _ => return fail("Not sent: notify_person is for three things only: needs_you (you are blocked until the person decides, approves, logs in, enters a code or answers), done (work they gave you in your own thread is finished) and reminder or digest (only in a routine's turn). Put it in a room, your Space or on the task board instead."),
        };
        let stamp = format!("{now}.{}", self.hub.store.len());
        let value = if on { format!("note\tnote-{}\t{settled}\t{stamp}\t{}", self.hub_id("n", now), one_line(text, 500)) } else { format!("\t\t{settled}\t{stamp}\t") };
        let mut evs = vec![json!({"$":"SettingSet","key":format!("alert.{th}"),"value":value,"at":now})];
        let target = if !ask.is_empty() && link.is_empty() { crate::data::ask_thread(&self.hub, ask).unwrap_or_default() } else if link.is_empty() { th.to_string() } else { link.to_string() };
        if let (true, Some(s)) = (on, &source) { evs.push(s.order(&self.hub_id("push", now), reason, &target, ask, text, now)) }
        // Bot.backend: from a turn that was not the person's (a restart's wake, a report, another bot, a routine, a webhook) the reply stays private; this is how the
        // bot speaks to the person from it: the text lands in its chat as a message of its own (`tell:`), shown like a reply
        if backend { evs.push(json!({"$":"MessagePosted","thread":th,"msg":format!("tell:{}", self.hub_id("n", now)),"role":"assistant","text":text,"at":now})) }
        // Push.undelivered: the last alert reached no registered phone, so this one will not either: say so, never "sent"
        let miss = if on && source.is_some() { self.hub.setting(crate::push::UNDELIVERED).await.unwrap_or_default() } else { String::new() };
        let answer = if !on { "recorded; the person turned these alerts off".to_string() } else if !miss.is_empty() { format!("shown in your conversation, but NOT on the person's phone: alerts are not getting through ({miss}); do not say they were notified") } else if source.is_some() { "sent to the person".to_string() } else { "shown on the person's desktop; only the uberbot reaches their phone".to_string() };
        let all = { let w = self.world_read().await; w.also(now, evs) };
        self.hub.commit_many(&all).await.map_or_else(|e| fail(&format!("{e:#}")), |_| said(&answer))
    }

    /// project_create (Hub.newproj): the person is asked first, unless they allowed it for this session; once they accept, the folder is made when missing and resolved, and
    /// becomes a project. Nothing is made before the answer. An answer comes as plain text, not JSON, when it is a refusal (Gg.say).
    async fn t_project(&self, thread: &str, a: &Value, now: u64) -> Res {
        let text = |m: String| (false, Value::String(m));
        if !self.tool_bot(thread).await { return text("only bots have this tool".into()) }
        let (path, name) = (trim(gs(a, "path")), trim(gs(a, "name")));
        // Bots.newproj.detail
        let detail = format!("New project{}\nFolder: {path} (made when missing)", if name.is_empty() { String::new() } else { format!(" {name}") });
        match self.inbox.approve(thread, "project_create", &detail).await { Err(e) => return text(e), Ok(x) if x != "accept" && x != "session" => return text("The person declined this.".into()), Ok(_) => {} }
        if path.is_empty() { return text("error: name a folder".into()) }
        // Np.sh: the folder, made when missing, resolved
        let root = match crate::commands::fs::resolve(path).await {
            Ok(d) => d,
            Err(e) if gs(&e, "error").starts_with("no such folder") => match crate::commands::fs::make(path).await { Ok(d) => d, Err(e) => return text(format!("error: {}", gs(&e, "error"))) },
            Err(e) => return text(format!("error: {}", gs(&e, "error"))),
        };
        let root = root_norm(&root);
        let _tx = self.tx_lock().await;
        let (id, title, evs) = {
            let w = self.world_read().await;
            // Bots.newproj.made: a folder that is a project already answers that project; any other becomes one
            if let Some((id, p)) = w.projects.iter().find(|(_, p)| !p.2 && root_norm(&p.1) == root) { return (true, json!({"project":{"id":id,"name":p.0,"folder":p.1},"note":"already a project"})) }
            let title = if name.is_empty() { root.rsplit('/').find(|x| !x.is_empty()).unwrap_or("project").to_string() } else { name.to_string() };
            let id = self.hub_id("p", now);
            let ev = json!({"$":"ProjectCreated","id":id,"title":title,"root":root,"at":now});
            (id, title, w.also(now, vec![ev]))
        };
        match self.hub.commit_many(&evs).await { Ok(_) => (true, json!({"project":{"id":id,"name":title,"folder":root},"note":"created"})), Err(e) => fail(&format!("{e:#}")) }
    }

    async fn t_zone(&self, now: u64, zone: &str) -> Res {
        enum Act { Done(Res), Commit(Vec<Value>, String), Lookup(String, String) }
        let act = {
            let w = self.world_read().await;
            let z = Zones { settings: &w.settings };
            if zone.is_empty() {
                let rule = person_rule(&z, now); let o = rule.off(now);
                Act::Done((true, json!({"zone":z.person(),"source":zone_source(&z),"offset":TzRule::offset_text(&o),"abbreviation":TzRule::abbr(&o),"localTime":rule.show(now),"iso":rule.iso(now)})))
            } else if zone == "auto" {
                let now_zone = ["person.tz.device", "tz.machine"].iter().filter_map(|k| w.settings.get(*k)).find(|s| !s.is_empty()).map(|s| s.into_owned()).unwrap_or_else(|| "UTC".into());
                let evs = w.also(now, vec![json!({"$":"SettingSet","key":"person.tz","value":"","at":now})]);
                Act::Commit(evs, format!("the person's time zone follows their phone again (now {now_zone})"))
            } else if !Zones::valid(zone) {
                Act::Done(fail("that is not a time zone name (like Europe/Helsinki; auto follows their phone)"))
            } else if z.rule(zone).is_some() {
                let note = format!("the person's time zone was {}; it is {zone} now", z.person());
                let evs = w.also(now, vec![json!({"$":"SettingSet","key":"person.tz","value":zone,"at":now})]);
                Act::Commit(evs, note)
            } else {
                Act::Lookup(zone.to_string(), z.person().to_string())
            }
        };
        match act {
            Act::Done(r) => r,
            Act::Commit(evs, note) => self.commit_evs(evs).await.map_or_else(|e| fail(&e), |_| said(&note)),
            Act::Lookup(zn, prev) => {
                // BotFx "zone": the rule is looked up and the zone set once it resolves (settings lane's zone.set), after this answer
                let hub = self.hub.clone(); let zn2 = zn.clone();
                tokio::spawn(async move { if let Some(h) = hub.rpc_for("zone.set") { let _ = h.call(&hub, &crate::api::Caller { gen: "bots".into(), client: 0 }, &json!(0), "zone.set", &json!({"zone":zn2})).await; } });
                said(&format!("looking up {zn}; the person's time zone changes from {prev} when it resolves (person_timezone shows it)"))
            }
        }
    }
}

/// Alert.text: a text as one line, cut to max characters after trimming
fn one_line(t: &str, max: usize) -> String { trim(t).chars().take(max).map(|c| if c == '\t' || c == '\n' { ' ' } else { c }).collect() }
/// Hub.root.norm: a root without trailing slashes ("/" stays)
fn root_norm(r: &str) -> String { let t = r.trim_end_matches('/'); if t.is_empty() && !r.is_empty() { "/".into() } else { t.into() } }

/// Json.parse's verdict, as far as the recorded hub shows it: a value, or a bare word the lexer lets through; text that opens an object or an array and does not close is malformed
fn lenient_json(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() { return false }
    serde_json::from_str::<Value>(t).is_ok() || !(t.starts_with('{') || t.starts_with('[') || t.starts_with('"'))
}

/// The bots' tools as the agents' MCP server serves them: listed in a bot's thread only (Bots.route: a thread that is no bot's lists and answers none of them)
pub struct BotToolSet(pub Arc<Bots>);
impl crate::agents::mcp::ToolSet for BotToolSet {
    fn list(&self, thread: &str) -> Vec<Value> { let mut v = super::ledger::defs(); if self.0.is_bot_thread(thread) { v.extend(defs()); v.extend(super::swarm::defs()) } else { v.extend(super::swarm::defs()); if self.0.member_of(thread) { v.extend(super::swarm::room_defs()) } } v }
    fn owns(&self, name: &str) -> bool { owns(name) || super::swarm::NAMES.contains(&name) }
    fn call<'a>(&'a self, thread: &'a str, name: &'a str, a: &'a Value) -> crate::api::Fut<'a, (bool, Value)> { Box::pin(async move { self.0.tool_call(thread, name, a).await }) }
}

#[cfg(test)]
mod perf_tests {
    use super::*;
    use crate::hub::{Cfg, Hub};
    use crate::presenter::Canned;

    struct NoInbox;
    impl super::super::rpc::Inbox for NoInbox {
        fn deliver<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str, _: Option<(String, String, String)>) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn stop<'a>(&'a self, _: &'a str) -> crate::api::Fut<'a, ()> { Box::pin(async {}) }
        fn ride<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn note<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
    }

    #[tokio::test]
    async fn turn_of_uses_o1_policy_person_id_and_avoids_full_history_scan_bench() {
        let dir = crate::plat::tmp::dir("bots-turn-of-bench");
        let hub = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let _pol = crate::statehost::start_unshared(hub.clone());
        let bots = Bots::start_with(hub.clone(), Arc::new(NoInbox)).await;

        // Seed a routine bot thread with 4,000 entries and ZERO direct person messages (matching the
        // 15-minute routine bot that previously triggered a 766-page store.get_many + model.read storm).
        let mut evs = vec![
            json!({"$":"ThreadCreated","id":"t-routine","project":"","title":"RoutineBot","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
        ];
        for i in 0..2000u64 {
            evs.push(json!({"$":"MessagePosted","thread":"t-routine","msg":format!("m-u-{i}"),"role":"user","text":format!("[Routine] check #{i}"),"at":100 + i * 2}));
            evs.push(json!({"$":"MessagePosted","thread":"t-routine","msg":format!("m-a-{i}"),"role":"assistant","text":format!("ok #{i}"),"at":101 + i * 2}));
        }
        hub.commit_many(&evs).await.unwrap();

        // Simulate old unoptimized `turn_of` loop (page_picks + hydrate_page across all 4,000 entries).
        let t_old = std::time::Instant::now();
        let mut old_pages = 0usize;
        let (mut old_turn, mut old_person, mut before): (Option<(String, u64)>, Option<String>, u64) = (None, None, 0);
        while old_turn.is_none() || old_person.is_none() {
            let picks = { let m = hub.model().await; m.page_picks("t-routine", before, 32) };
            let page = match crate::model::Model::hydrate_page(&hub.store, picks) { Ok(p) => p, Err(_) => break };
            old_pages += 1;
            if page.rows.is_empty() { break }
            let oldest = page.rows.iter().map(|r| r.ord).min().unwrap_or(0);
            let mut rows: Vec<_> = page.rows.iter().filter(|r| before == 0 || r.ord < before).collect();
            rows.sort_by(|a, b| b.seq.cmp(&a.seq));
            for r in rows.into_iter().filter(|r| r.kind == "msg" && r.role == "user") {
                if old_turn.is_none() { old_turn = Some((r.text.clone(), r.at)) }
                if old_person.is_none() && policy_direct(&r.id, &r.text) { old_person = Some(r.id.clone()) }
            }
            if oldest <= 1 || page.below == 0 { break }
            before = oldest;
        }
        let old_ms = t_old.elapsed().as_secs_f64() * 1000.0;
        assert!(old_pages >= 80, "old loop should scan >=80 pages, got {old_pages}");

        // New `turn_of`: O(1) person_id from PolicyState + 1 batch of 32 newest entries.
        let t_new = std::time::Instant::now();
        let (new_turn, new_person) = bots.turn_of("t-routine").await;
        let new_ms = t_new.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(new_turn, old_turn.unwrap_or_default());
        assert_eq!(new_person, old_person.unwrap_or_default());
        assert!(new_person.is_empty());

        // Now post a real direct person message followed by 200 routine messages and verify parity.
        let mut more = vec![
            json!({"$":"MessagePosted","thread":"t-routine","msg":"m-person-1","role":"user","text":"hey bot","at":10_000}),
        ];
        for i in 0..100u64 {
            more.push(json!({"$":"MessagePosted","thread":"t-routine","msg":format!("m-u2-{i}"),"role":"user","text":format!("[Routine] after #{i}"),"at":10_001 + i * 2}));
            more.push(json!({"$":"MessagePosted","thread":"t-routine","msg":format!("m-a2-{i}"),"role":"assistant","text":"ok","at":10_002 + i * 2}));
        }
        hub.commit_many(&more).await.unwrap();
        let (t2, p2) = bots.turn_of("t-routine").await;
        assert_eq!(t2.0, "[Routine] after #99");
        assert_eq!(p2, "m-person-1");

        eprintln!(
            "bench turn_of (4,000 entries, no direct person msg): old_scan={old_ms:.2}ms ({old_pages} pages), new_turn_of={new_ms:.2}ms ({:.1}x)",
            old_ms / new_ms.max(0.001),
        );
    }

    #[tokio::test]
    async fn room_news_unlocked_batches_seen_and_newest_posts_accurately() {
        let dir = crate::plat::tmp::dir("bots-room-news-batch");
        let hub = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let bots = Bots::start_with(hub.clone(), Arc::new(NoInbox)).await;
        let now = 2_000_000u64;
        let mut evs = Vec::new();
        for i in 0..40u64 {
            let rid = format!("r-{i:02}");
            evs.push(json!({"$":"RoomSet","id":rid,"name":format!("Room {i}"),"at":now - 1000}));
            evs.push(json!({"$":"SettingSet","key":format!("room.seen.{rid}"),"value":format!("{}", now - 50),"at":now - 50}));
            // Idle room post (at <= seen)
            evs.push(json!({"$":"RoomPosted","room":rid,"id":format!("p-old-{i}"),"from":"bot1","text":"old","at":now - 100}));
        }
        // Two rooms with unread posts (including one from "you" that must not count as unread)
        evs.push(json!({"$":"RoomPosted","room":"r-05","id":"p-new-1","from":"bot1","text":"u1","at":now - 30}));
        evs.push(json!({"$":"RoomPosted","room":"r-05","id":"p-new-2","from":"you","text":"me","at":now - 20}));
        evs.push(json!({"$":"RoomPosted","room":"r-05","id":"p-new-3","from":"bot2","text":"u2","at":now - 10}));
        evs.push(json!({"$":"RoomPosted","room":"r-12","id":"p-new-4","from":"bot1","text":"u3","at":now - 5}));
        hub.commit_many(&evs).await.unwrap();

        let news = bots.room_news_unlocked(now).await;
        assert_eq!(news.len(), 40);
        let r05 = news.iter().find(|n| n.id == "r-05").unwrap();
        assert_eq!((r05.unread, r05.at), (2, now - 10));
        let r12 = news.iter().find(|n| n.id == "r-12").unwrap();
        assert_eq!((r12.unread, r12.at), (1, now - 5));
        let r00 = news.iter().find(|n| n.id == "r-00").unwrap();
        assert_eq!((r00.unread, r00.at), (0, now - 100));

        // Second call on unchanged rooms must hit room_news_cache with 0 store.get_many calls.
        hub.store.reset_get_many_calls();
        let news2 = bots.room_news_unlocked(now).await;
        assert_eq!(hub.store.get_many_calls(), 0, "unchanged rooms must not hit store.get_many");
        assert_eq!(news2.len(), 40);
        assert_eq!(news2.iter().find(|n| n.id == "r-05").map(|n| (n.unread, n.at)), Some((2, now - 10)));

        // Updating room.seen.r-05 or posting to r-00 invalidates only those 2 rooms (38 unchanged rooms stay cached):
        // at most 3 store.get_many calls (settings_with_prefix + 2-room newest batch + r-00 older chunk).
        hub.commit_many(&[
            json!({"$":"SettingSet","key":"room.seen.r-05","value":format!("{}", now - 10),"at":now}),
            json!({"$":"RoomPosted","room":"r-00","id":"p-new-0","from":"bot2","text":"hi","at":now}),
        ]).await.unwrap();
        hub.store.reset_get_many_calls();
        let news3 = bots.room_news_unlocked(now).await;
        let calls3 = hub.store.get_many_calls();
        assert!(calls3 <= 3, "only changed rooms should hit store.get_many, got {calls3}");
        assert_eq!(news3.iter().find(|n| n.id == "r-05").map(|n| (n.unread, n.at)), Some((0, now - 10)));
        assert_eq!(news3.iter().find(|n| n.id == "r-00").map(|n| (n.unread, n.at)), Some((1, now)));
    }

    #[tokio::test]
    async fn room_news_sliding_cutoff_preserves_order_and_seen_changes() {
        let dir = crate::plat::tmp::dir("room-news-shift");
        let hub = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let bots = Bots::start_with(hub.clone(), Arc::new(NoInbox)).await;
        let now = 2_000_000u64;
        let cutoff = now - 86400;
        let mut events = vec![json!({"$":"RoomSet","id":"r","name":"Room","at":1})];
        // The newest-first scan stops even on an out-of-order post by "you".
        for (i, (offset, from)) in [(0,"b"), (1800,"b"), (900,"you"), (2700,"b")].into_iter().enumerate() {
            events.push(json!({"$":"RoomPosted","room":"r","id":format!("p{i}"),"from":from,"text":"x","at":cutoff + offset}));
        }
        hub.commit_many(&events).await.unwrap();
        assert_eq!(bots.room_news_unlocked(now).await[0].unread, 2);
        hub.store.reset_get_many_calls();
        for (shift, expected) in [(899, 2), (900, 1), (2700, 0), (100, 2)] {
            let news = bots.room_news_unlocked(now + shift).await;
            assert_eq!((news[0].unread, news[0].at), (expected, cutoff + 2700));
        }
        assert_eq!(hub.store.get_many_calls(), 0);
        assert_eq!(bots.room_news_unlocked(now - 1).await[0].unread, 3);
        hub.commit(&json!({"$":"RoomPostDeleted","room":"r","id":"p3","at":now})).await.unwrap();
        assert_eq!(bots.room_news_unlocked(now + 900).await[0].unread, 0);
    }

    #[tokio::test]
    #[ignore]
    async fn bench_room_news_prod_scale() {
        let dir = crate::plat::tmp::dir("room-news-bench");
        let hub = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let now = 2_000_000u64;
        let mut events = vec![];
        for i in 0..242 {
            let id = format!("r{i}");
            events.push(json!({"$":"RoomSet","id":id,"name":id,"at":1}));
            for j in 0..if i < 24 { 96 } else { 1 } {
                let at = if i < 24 { now - 7200 + j } else { 10 };
                events.push(json!({"$":"RoomPosted","room":id,"id":format!("p{i}-{j}"),"from":"bot","text":"post ".repeat(100),"at":at}));
            }
        }
        hub.commit_many(&events).await.unwrap();
        let report = hub.store.compact(&crate::store::CompactConfig {
            trigger_bytes: 256 << 10, hot_target_bytes: 64 << 10, segment_bytes: 512 << 10,
            frame_bytes: 64 << 10, min_archive_bytes: 128 << 10,
        }).unwrap();
        assert!(report.lines_archived > 2000);
        let bots = Bots::start_with(hub.clone(), Arc::new(NoInbox)).await;
        for shift in [0, 900] {
            hub.store.reset_get_many_calls();
            let start = std::time::Instant::now();
            let news = bots.room_news_unlocked(now + shift).await;
            let calls = hub.store.get_many_calls();
            eprintln!("room_news +{shift}s: {:?}, {calls} batches", start.elapsed());
            assert_eq!(news.len(), 242);
            assert_eq!(news.iter().map(|r| r.unread).sum::<usize>(), 24 * 96);
            assert_eq!(calls, if shift == 0 { 73 } else { 0 });
        }
    }

    #[tokio::test]
    async fn turn_of_10k_trailing_activities_single_get_many_parity_and_bench() {
        let dir = crate::plat::tmp::dir("bots-turn-of-10k-activities");
        let hub = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let _pol = crate::statehost::start_unshared(hub.clone());
        let bots = Bots::start_with(hub.clone(), Arc::new(NoInbox)).await;

        // Build a 10,200+ entry thread where the newest user message is followed by 150 trailing ActivityLogged entries
        // (and 10,000 older ActivityLogged entries before it). Previously, `first_ents(32)` missed the user message and
        // fell back to `all_ents.chunks(64)`, triggering ~159 sequential `store.get_many` calls.
        let mut evs = Vec::with_capacity(10_200);
        evs.push(json!({"$":"ThreadCreated","id":"t-long","project":"","title":"LongBot","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}));
        evs.push(json!({"$":"MessagePosted","thread":"t-long","msg":"u-direct","role":"user","text":"run nightly checks","at":10}));
        for i in 0..10_000u64 {
            evs.push(json!({"$":"ActivityLogged","thread":"t-long","act":format!("a-old-{i}"),"kind":"tool","text":"step","at":20 + i}));
        }
        evs.push(json!({"$":"MessagePosted","thread":"t-long","msg":"u-routine-1","role":"user","text":"[routine: r1] check status","at":20_000}));
        for i in 0..150u64 {
            evs.push(json!({"$":"ActivityLogged","thread":"t-long","act":format!("a-tail-{i}"),"kind":"tool","text":"tail step","at":20_001 + i}));
        }
        hub.commit_many(&evs).await.unwrap();

        // 1. Measure old fallback scan (first_ents(32) + all_ents[32..].chunks(64) on cold cache).
        // Simulate old behavior where person_id wasn't found in first_ents(32) or full chunk scan ran.
        hub.store.reset_get_many_calls();
        let t_old = std::time::Instant::now();
        let ents_snap = { let m = hub.model().await; m.thread_ents_snap("t-long", 0) };
        let resolved = ents_snap.resolve();
        let all_ents = resolved.latest_context_ents(usize::MAX);
        let mut old_turn: Option<(String, u64)> = None;
        let mut old_person: Option<String> = None;
        for chunk in all_ents.chunks(64) {
            let rows = crate::model::hydrate_rows(&hub.store, chunk, true).unwrap();
            for r in rows.into_iter().filter(|r| r.kind == "msg" && r.role == "user") {
                if old_turn.is_none() { old_turn = Some((r.text.clone(), r.at)); }
                if old_person.is_none() && policy_direct(&r.id, &r.text) { old_person = Some(r.id.clone()); }
                if old_turn.is_some() && old_person.is_some() { break; }
            }
            if old_turn.is_some() && old_person.is_some() { break; }
        }
        let old_calls = hub.store.get_many_calls();
        let old_ms = t_old.elapsed().as_secs_f64() * 1000.0;
        assert!(old_calls >= 150, "old full chunk scan should make >=150 get_many calls, got {old_calls}");

        // 2. Measure new `turn_of` on a fresh Hub (cold row cache!) with the same log.
        let hub2 = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let _pol2 = crate::statehost::start_unshared(hub2.clone());
        let bots2 = Bots::start_with(hub2.clone(), Arc::new(NoInbox)).await;
        hub2.store.reset_get_many_calls();
        let t_new = std::time::Instant::now();
        let (new_turn, new_person) = bots2.turn_of("t-long").await;
        let new_calls = hub2.store.get_many_calls();
        let new_ms = t_new.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(new_calls, 1, "new turn_of must make exactly 1 store.get_many call on cold cache, got {new_calls}");
        assert_eq!(new_turn, old_turn.unwrap_or_default());
        assert_eq!(new_person, old_person.unwrap_or_default());
        assert_eq!(new_turn, ("[routine: r1] check status".to_string(), 20_000));
        assert_eq!(new_person, "u-direct");

        // 3. Verify MessageDeleted prunes recent_user_seqs cleanly and falls back to the previous user message.
        hub2.commit(&json!({"$":"MessageDeleted","thread":"t-long","msg":"u-routine-1","at":20_500})).await.unwrap();
        let (after_del_turn, after_del_person) = bots2.turn_of("t-long").await;
        assert_eq!(after_del_turn, ("run nightly checks".to_string(), 10));
        assert_eq!(after_del_person, "u-direct");

        // 4. Verify legacy checkpoint fallback (empty recent_user_seqs) still finds exact turn + person.
        {
            let mut m = hub2.model.write().await;
            if let Some(th) = m.threads.get_mut("t-long") {
                th.recent_user_seqs.clear();
            }
        }
        let (legacy_turn, legacy_person) = bots2.turn_of("t-long").await;
        assert_eq!(legacy_turn, ("run nightly checks".to_string(), 10));
        assert_eq!(legacy_person, "u-direct");

        eprintln!(
            "PERF_TURN_OF_10K (10,152 entries, 150 trailing activities): old_scan={old_ms:.3}ms ({old_calls} get_many) | new_turn_of={new_ms:.3}ms ({new_calls} get_many) ({:.1}x)",
            old_ms / new_ms.max(0.001)
        );
    }

    #[tokio::test]
    async fn tool_mutate_releases_world_before_commit_and_avoids_sync_stall() {
        let dir = crate::plat::tmp::dir("bots-tool-world-lock");
        let hub = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let bots = Bots::start_with(hub.clone(), Arc::new(NoInbox)).await;
        let now = 2_000_000u64;
        hub.commit_many(&[
            json!({"$":"ThreadCreated","id":"t-bot1","project":"","title":"Alpha","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":now}),
            json!({"$":"BotSet","id":"b-alpha","name":"alpha","thread":"t-bot1","look":0,"persona":"","at":now}),
        ]).await.unwrap();

        // Read-only tools must not block behind tx_lock().
        let tx = bots.tx_lock().await;
        let (ok_ro, _) = tokio::time::timeout(
            std::time::Duration::from_millis(200),
            bots.tool_call_at("t-bot1", "memory_list", &json!({}), now + 1),
        ).await.expect("memory_list must not block behind tx_lock");
        assert!(ok_ro);
        drop(tx);

        // Mutating tools must commit cleanly and leave bots.world uncontended during disk fsync.
        let (ok_save, _) = bots.tool_call_at("t-bot1", "memory_save", &json!({"key":"k1","kind":"fact","text":"hello","tags":"t"}), now + 2).await;
        assert!(ok_save);
        let (ok_room, room_res) = bots.tool_call_at("t-bot1", "room_create", &json!({"name":"ops","keep":true}), now + 3).await;
        assert!(ok_room, "room_create failed: {room_res}");
        let (ok_post, post_res) = bots.tool_call_at("t-bot1", "room_post", &json!({"room":"ops","text":"ping"}), now + 4).await;
        assert!(ok_post, "room_post failed: {post_res}");

        // Measure worst-case world_read() wait latency while 20 mutating tool calls commit concurrently.
        let bots_w = bots.clone();
        let writer = tokio::spawn(async move {
            for i in 0..20u64 {
                let (ok, _) = bots_w.tool_call_at("t-bot1", "memory_save", &json!({"key":format!("m{i}"),"kind":"fact","text":"v","tags":""}), now + 10 + i).await;
                assert!(ok);
            }
        });
        let mut max_wait_ms = 0.0f64;
        let mut polls = 0usize;
        while !writer.is_finished() {
            let t0 = std::time::Instant::now();
            let _w = bots.world_read().await;
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            if ms > max_wait_ms { max_wait_ms = ms; }
            polls += 1;
            drop(_w);
            tokio::task::yield_now().await;
        }
        writer.await.unwrap();
        eprintln!("BOTS_WORLD_TOOL_MUTATE_BENCH: polls={polls} max_world_read_wait={max_wait_ms:.3}ms");
        assert!(max_wait_ms < 25.0, "world_read wait spiked to {max_wait_ms:.2}ms during mutating tool commits");
    }

    #[tokio::test]
    async fn turn_of_routine_only_and_empty_user_history_zero_full_scan_bench() {
        let dir = crate::plat::tmp::dir("bots-turn-of-routine-only");
        let hub = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let _pol = crate::statehost::start_unshared(hub.clone());
        let bots = Bots::start_with(hub.clone(), Arc::new(NoInbox)).await;

        let mut evs = Vec::with_capacity(6_200);
        evs.push(json!({"$":"ThreadCreated","id":"t-rout","project":"","title":"RoutineBot","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}));
        evs.push(json!({"$":"ThreadCreated","id":"t-actonly","project":"","title":"ActOnly","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}));
        for i in 0..3_000u64 {
            evs.push(json!({"$":"MessagePosted","thread":"t-rout","msg":format!("m-r-{i}"),"role":"user","text":format!("[routine: r1] tick #{i}"),"at":100 + i * 2}));
            evs.push(json!({"$":"ActivityLogged","thread":"t-rout","act":format!("a-r-{i}"),"kind":"tool","text":"ok","at":101 + i * 2}));
        }
        for i in 0..1_000u64 {
            evs.push(json!({"$":"ActivityLogged","thread":"t-actonly","act":format!("a-o-{i}"),"kind":"tool","text":"step","at":100 + i}));
        }
        hub.commit_many(&evs).await.unwrap();

        // Cold-cache fresh hub
        let hub2 = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let _pol2 = crate::statehost::start_unshared(hub2.clone());
        let bots2 = Bots::start_with(hub2.clone(), Arc::new(NoInbox)).await;
        // Wait for async PolicyState boot_task to finish folding hub2's log
        for _ in 0..200 {
            if crate::statehost::with_state_of(&hub2, |st| st.ext.sum.contains_key("t-rout")).unwrap_or(false) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }

        // 1. Old full-chunk scan baseline on t-rout (simulating person.is_none() falling through)
        hub2.store.reset_get_many_calls();
        let t_old = std::time::Instant::now();
        let ents_snap = { let m = hub2.model().await; m.thread_ents_snap("t-rout", 0) };
        let all_ents = ents_snap.resolve().latest_context_ents(usize::MAX);
        for chunk in all_ents.chunks(64) {
            let _ = crate::model::hydrate_rows(&hub2.store, chunk, true).unwrap();
        }
        let old_calls = hub2.store.get_many_calls();
        let old_ms = t_old.elapsed().as_secs_f64() * 1000.0;
        assert!(old_calls >= 90, "expected >=90 get_many calls in full scan, got {old_calls}");

        // 2. New turn_of on routine-only thread (person_id == "")
        hub2.store.reset_get_many_calls();
        let t_new = std::time::Instant::now();
        let (turn, person) = bots2.turn_of("t-rout").await;
        let new_calls = hub2.store.get_many_calls();
        let new_ms = t_new.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(turn, ("[routine: r1] tick #2999".to_string(), 100 + 2999 * 2));
        assert_eq!(person, "");
        assert_eq!(new_calls, 1, "routine-only turn_of must make 1 get_many call, got {new_calls}");

        // 3. Activity-only thread (0 user messages): turn_of returns empty without panicking
        let (t0, p0) = bots2.turn_of("t-actonly").await;
        assert_eq!(t0, (String::new(), 0));
        assert_eq!(p0, "");

        eprintln!(
            "PERF_TURN_OF_ROUTINE_ONLY (6,000 entries, person_id=\"\"): old_scan={old_ms:.3}ms ({old_calls} get_many) | new_turn_of={new_ms:.3}ms ({new_calls} get_many) ({:.1}x)",
            old_ms / new_ms.max(0.001)
        );
    }
}
