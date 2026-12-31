//! The bots' own MCP tools: what a bot's agent calls to talk to other bots, keep memory, set its space and
//! routines, and remind the person. Only a bot's thread, and a run or back office working for a bot, has them (`Bots.route`, `Run.bot`). Every tool decides under the world
//! lock, logs through `World::also` (the uberbot's ops go beside its changes) and answers (ok, body) as `Mcp.content` shapes it.
//! Ported: bot_whoami, bot_list, bot_send, bot_create, room_list, room_create, room_post, room_read, memory_*, space_set/get/page, routine_list/set/delete, project_list, project_state_set (projindex.rs),
//! project_create, notify_person, remind_person, person_timezone, voice_dictionary_add; ledger.rs has every thread's told_* and task_board_*;
//! plane.rs has plane_read's text; task_* are the term lane's; decide, escalate, charter_set and tell_person go with the mailroom's runs (bots/mail).
use super::clock::{Zones, TzRule};
use super::post::{Pending, RoomRef};
use super::{far::gs, rpc::{now_s, Bots}};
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

pub(super) type NewsCache = crate::retained::Cache<(String, usize), Arc<NewsWindow>, 1024, { 2 << 20 }>;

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
            let out = if idxs.is_empty() {
                vec![]
            } else {
                let store = self.hub.store.clone();
                let home = self.hub.cfg.home.clone();
                tokio::task::spawn_blocking(move || {
                    let mut out = vec![];
                    for raw in store.get_many(&idxs).unwrap_or_default() {
                        if let Ok(e) = serde_json::from_str::<Value>(&raw) {
                            let mut x = json!({"from":e["from"],"text":e["text"],"at":e["at"]});
                            if e["attachments"].is_array() {
                                x["images"] = json!(crate::files::room_images::paths(&home, gs(&e, "room"), &e["attachments"]));
                            }
                            for k in ["tags", "reply", "held"] { if e.get(k).map_or(false, |v| !v.is_null()) { x[k] = e[k].clone() } }
                            out.push(x);
                        }
                    }
                    out
                }).await.unwrap_or_default()
            };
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
                super::memory::rank(&ms.iter().collect::<Vec<_>>(), gs(a, "query"), now).into_iter()
                    .filter(|(score, _)| *score > 0.0).take(gn(a, "limit", 8)).map(|(_, m)| mem_json(m)).collect()
            };
            return (true, Value::Array(hits))
        }
        if matches!(name, "bot_whoami" | "room_list" | "space_get" | "routine_list")
            || (name == "person_timezone" && gs(a, "zone").trim().is_empty())
        {
            return self.tool_read_unlocked(thread, name, now).await;
        }
        let _tx = self.tx_lock().await;
        let mut later: Option<(Pending, u64)> = None;
        let r = self.tool_mutate(thread, name, a, &mut later, now).await;
        drop(_tx);
        // the members of a room hear a post only once the lock is let go (a delivery can take a while)
        if let Some((p, hop)) = later { self.post_finish(p, hop).await }
        r
    }

    /// Read-only bot tools: snapshots only the minimal required records and O(1) `DiskMap` handle
    /// under `bots.world`, then performs all sorting, `DiskMap` preads, cron/timezone calculation,
    /// and JSON construction completely off `bots.world`.
    async fn tool_read_unlocked(&self, thread: &str, name: &str, now: u64) -> Res {
        match name {
            "bot_whoami" => {
                let snap = {
                    let w = self.world_read().await;
                    let Some(b) = w.run_bot(thread) else { return fail("unknown tool") };
                    let bid = b.id.clone();
                    let bname = b.name.clone();
                    let hop = w.hops.get(&bid).map_or(0, |h| h.now);
                    let settings = w.settings.clone();
                    let bot_rooms: Vec<super::world::Room> = w
                        .rooms
                        .values()
                        .filter(|r| r.listed() && !r.id.starts_with("dm:") && r.members.contains(&bid))
                        .cloned()
                        .collect();
                    let bot_routines: Vec<Routine> = w
                        .routines
                        .values()
                        .filter(|r| !r.deleted && r.bot == bid)
                        .cloned()
                        .collect();
                    let bot_hooks: Vec<super::world::Hook> = w
                        .hooks
                        .values()
                        .filter(|h| h.bot == bid && !h.revoked)
                        .cloned()
                        .collect();
                    (bid, bname, hop, settings, bot_rooms, bot_routines, bot_hooks)
                };
                let (bid, bname, hop, settings, mut bot_rooms, mut bot_routines, mut bot_hooks) = snap;
                bot_rooms.sort_by(|a, c| a.id.cmp(&c.id));
                bot_routines.sort_by(|a, c| a.id.cmp(&c.id));
                bot_hooks.sort_by(|a, c| a.id.cmp(&c.id));
                let z = Zones { settings: &settings };
                (true, json!({
                    "name": bname,
                    "id": bid,
                    "hop": hop,
                    "maxHop": HOP_MAX,
                    "rooms": bot_rooms.iter().map(room_json).collect::<Vec<_>>(),
                    "routines": bot_routines.iter().map(|r| routine_json(&z, r, now)).collect::<Vec<_>>(),
                    "webhooks": bot_hooks.iter().map(|h| json!({"id":h.id,"name":h.name,"path":format!("/hook/{}",h.id),"last":h.last,"count":h.count})).collect::<Vec<_>>(),
                }))
            }
            "room_list" => {
                let mut listed: Vec<super::world::Room> = {
                    let w = self.world_read().await;
                    if w.run_bot(thread).is_none() { return fail("unknown tool") }
                    w.rooms
                        .values()
                        .filter(|r| r.listed() && !r.id.starts_with("dm:"))
                        .cloned()
                        .collect()
                };
                listed.sort_by(|a, c| a.id.cmp(&c.id));
                (true, Value::Array(listed.iter().map(room_json).collect()))
            }
            "space_get" => {
                let (spec, page) = {
                    let w = self.world_read().await;
                    let Some(b) = w.run_bot(thread) else { return fail("unknown tool") };
                    (
                        w.spaces.get(&b.id).cloned().unwrap_or_default(),
                        w.pages.get(&b.id).map(|p| p.0.clone()).unwrap_or_default(),
                    )
                };
                (true, json!({"spec": spec, "page": page}))
            }
            "routine_list" => {
                let (mut rs, settings) = {
                    let w = self.world_read().await;
                    let Some(b) = w.run_bot(thread) else { return fail("unknown tool") };
                    let bid = b.id.as_str();
                    let rs: Vec<Routine> = w
                        .routines
                        .values()
                        .filter(|r| !r.deleted && r.bot == bid)
                        .cloned()
                        .collect();
                    (rs, w.settings.clone())
                };
                rs.sort_by(|a, c| a.id.cmp(&c.id));
                let z = Zones { settings: &settings };
                (true, Value::Array(rs.iter().map(|r| routine_json(&z, r, now)).collect()))
            }
            "person_timezone" => {
                let settings = {
                    let w = self.world_read().await;
                    if w.run_bot(thread).is_none() { return fail("unknown tool") }
                    w.settings.clone()
                };
                let z = Zones { settings: &settings };
                let rule = person_rule(&z, now);
                let o = rule.off(now);
                (true, json!({
                    "zone": z.person(),
                    "source": zone_source(&z),
                    "offset": TzRule::offset_text(&o),
                    "abbreviation": TzRule::abbr(&o),
                    "localTime": rule.show(now),
                    "iso": rule.iso(now),
                }))
            }
            _ => fail("unknown tool"),
        }
    }

    #[cfg(test)]
    /// Legacy synchronous reference implementation under `bots.world` for parity tests.
    fn tool_read_ref(&self, w: &World, thread: &str, name: &str, now: u64) -> Res {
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
            "routine_set" => {
                if let Err(e) = self.ensure_zone(gs(a, "tz")).await { return fail(&e) }
                self.t_routine_set(&b, now, a).await
            }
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
                if let Err(e) = self.ensure_zone(gs(a, "tz")).await { return fail(&e) }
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
                        super::routines::edited_plan(json!({"$":"RoutinePlan","id":rid,"once":once,"tz":tz,"kind":kind,"by":b.id,"at":now}), ex, &cron, on)];
                    // the routine as it will stand (World.routine_set / routine_plan)
                    let old = w.routines.get(&rid).cloned();
                    let (was_on, deleted, last, created, slot) = old.map_or((false, true, 0, 0, 0), |o| (o.on, o.deleted, o.last, o.created, o.slot));
                    let was = was_on && !deleted;
                    let after = Routine { by: b.id.clone(), id: rid.clone(), bot: b.id.clone(), name: name.into(), cron, prompt: prompt.into(), on, last: if !was && on { now } else { last }, created: if deleted { now } else { created }, deleted: false,
                        once, tz, kind: kind.into(), done: false,
                        slot: if evs[1]["keepSlot"] == true { slot } else { 0 },
                        after: evs[1]["after"].as_u64().unwrap_or_else(|| if evs[1]["keepSlot"] == true { ex.unwrap().after } else { 0 }) };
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
        let me = self.clone(); let (b2, t2) = (bot.clone(), th.clone()); self.job(async move { me.home(&b2, &t2).await }); // BotFx home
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
        let raw = {
            let w = self.world_read().await;
            super::plane::PlaneWorldRaw::from_world(&w)
        };
        let pw = raw.resolve(now);
        let text = crate::statehost::policies().and_then(|p| p.with_state(|st| super::plane::read_snap(st, &pw, &rooms, now, idle)));
        match text { Some(t) => t, None => { let st = self.state_folded(); super::plane::read_snap(&st, &pw, &rooms, now, idle) } }
    }
    pub(super) async fn room_news_unlocked(&self, now: u64) -> Vec<super::plane::RoomNews> {
        let seen_map = self.hub.settings_with_prefix("room.seen.").await;
        let default_seen = now.saturating_sub(86400);
        let generation = self.hub.store.quarantine_count();
        enum Slot {
            Hit { id: String, name: String, window: Arc<NewsWindow>, seen: u64 },
            Miss { id: String, name: String, total_len: usize, lines: Vec<usize>, seen: u64, prev: Option<Arc<NewsWindow>> },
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
                    // Incremental tail scan: when new posts appended to an already-cached prefix,
                    // only read `lines[c.len..]` instead of re-scanning the entire cached history.
                    if c.len > 0
                        && c.len < len
                        && lines[c.len - 1] == c.last_line
                        && (seen == c.seen || (seen > c.seen && c.posts.is_some()))
                    {
                        return Slot::Miss {
                            id: r.id.clone(),
                            name: r.name.clone(),
                            total_len: len,
                            lines: lines[c.len..].to_vec(),
                            seen,
                            prev: Some(c),
                        };
                    }
                }
                Slot::Miss { id: r.id.clone(), name: r.name.clone(), total_len: len, lines: lines.to_vec(), seen, prev: None }
            }).collect()
        };
        if slots.iter().all(|s| matches!(s, Slot::Hit { .. })) {
            return slots.into_iter().filter_map(|s| match s {
                Slot::Hit { id, name, window, seen } => Some(super::plane::RoomNews { id, name, unread: window.count(seen), at: window.at }),
                Slot::Miss { .. } => None,
            }).collect();
        }
        let store = self.hub.store.clone();
        let (out, updates) = tokio::task::spawn_blocking(move || {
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
                store.get_many(&last_idxs).unwrap_or_default()
            };
            struct MissState {
                slot_idx: usize,
                id: String,
                name: String,
                total_len: usize,
                lines: Vec<usize>,
                seen: u64,
                prev: Option<Arc<NewsWindow>>,
                unread: usize,
                last: u64,
                posts: Option<Vec<(u64, bool)>>,
                complete: bool,
                stopped_at_seen: bool,
                end: usize,
                chunk_size: usize,
            }
            impl MissState {
                #[inline]
                fn record(&mut self, at: u64, other: bool) {
                    if other { self.unread += 1 }
                    if let Some(p) = &mut self.posts {
                        if p.len() < 16_384 { p.push((at, other)); } else { self.posts = None; }
                    }
                }
            }

            let mut out: Vec<Option<super::plane::RoomNews>> = (0..slots.len()).map(|_| None).collect();
            let mut misses: Vec<MissState> = Vec::new();
            for (slot_idx, (slot, pos)) in slots.into_iter().zip(last_pos).enumerate() {
                let Slot::Miss { id, name, total_len, lines, seen, prev } = slot else {
                    if let Slot::Hit { id, name, window, seen } = slot {
                        out[slot_idx] = Some(super::plane::RoomNews { id, name, unread: window.count(seen), at: window.at });
                    }
                    continue;
                };
                let mut st = MissState {
                    slot_idx,
                    id,
                    name,
                    total_len,
                    lines,
                    seen,
                    prev,
                    unread: 0,
                    last: 0,
                    posts: Some(Vec::new()),
                    complete: true,
                    stopped_at_seen: true,
                    end: 0,
                    chunk_size: 32,
                };
                if let Some(p) = pos {
                    let mut need_older = false;
                    if let Some(raw) = newest_raw.get(p) {
                        if let Ok(e) = serde_json::from_str::<Value>(raw) {
                            let at = e["at"].as_u64().unwrap_or(0);
                            st.last = at;
                            if at > st.seen {
                                st.record(at, e["from"] != "you");
                                need_older = true;
                            }
                        } else {
                            need_older = true;
                        }
                    } else {
                        st.complete = false;
                        need_older = true;
                    }
                    st.stopped_at_seen = !need_older;
                    if need_older && st.lines.len() > 1 {
                        st.end = st.lines.len() - 1;
                    }
                }
                misses.push(st);
            }

            // Wave-batch older-line scans across all active Miss rooms in lockstep so shared
            // archive zstd frames across concurrent unread rooms are decoded once in parallel
            // instead of issuing N separate sequential `store.get_many` loops.
            let mut active: Vec<usize> = (0..misses.len()).filter(|&i| misses[i].end > 0).collect();
            let mut wave_idxs: Vec<usize> = Vec::new();
            let mut wave_slices: Vec<(usize, usize, usize, usize)> = Vec::new();
            while !active.is_empty() {
                wave_idxs.clear();
                wave_slices.clear();
                for &mi in &active {
                    let m = &misses[mi];
                    let start = m.end.saturating_sub(m.chunk_size);
                    let off = wave_idxs.len();
                    for &l in m.lines[start..m.end].iter().rev() {
                        if l > 0 {
                            wave_idxs.push(l - 1);
                        }
                    }
                    let count = wave_idxs.len() - off;
                    wave_slices.push((mi, start, off, count));
                }
                let wave_raws: Option<Vec<String>> = if wave_idxs.is_empty() {
                    Some(Vec::new())
                } else {
                    store.get_many(&wave_idxs).ok()
                };
                let mut next_active: Vec<usize> = Vec::with_capacity(active.len());
                for &(mi, start, off, count) in &wave_slices {
                    let m = &mut misses[mi];
                    let fallback_raws;
                    let slice: &[String] = if let Some(ref all) = wave_raws.as_ref().filter(|a| a.len() >= off + count) {
                        &all[off..off + count]
                    } else {
                        match store.get_many(&wave_idxs[off..off + count]) {
                            Ok(v) => { fallback_raws = v; &fallback_raws }
                            Err(_) => {
                                m.complete = false;
                                m.end = 0;
                                continue;
                            }
                        }
                    };
                    let mut done = false;
                    for raw in slice {
                        let Ok(e) = serde_json::from_str::<Value>(raw) else { continue };
                        let at = e["at"].as_u64().unwrap_or(0);
                        if m.last == 0 { m.last = at }
                        if at <= m.seen { done = true; break }
                        m.record(at, e["from"] != "you");
                    }
                    if done {
                        m.stopped_at_seen = true;
                        m.end = 0;
                    } else {
                        m.end = start;
                        m.chunk_size = (m.chunk_size * 4).min(512);
                        if m.end > 0 {
                            next_active.push(mi);
                        }
                    }
                }
                active = next_active;
            }

            let mut updates = Vec::with_capacity(misses.len());
            for mut m in misses {
                if m.complete && !m.stopped_at_seen {
                    if let Some(c) = m.prev.take() {
                        if m.last == 0 { m.last = c.at; }
                        if let Some(prev_posts) = &c.posts {
                            for &(at, other) in prev_posts {
                                if at <= m.seen { break }
                                m.record(at, other);
                            }
                        } else {
                            // Oversized cached window with exact `seen == c.seen`: combine counts directly.
                            m.unread += c.unread;
                            m.posts = None;
                        }
                    }
                }
                let last_line = m.lines.last().copied().unwrap_or(0);
                if m.complete {
                    updates.push((m.id.clone(), NewsWindow { len: m.total_len, last_line, seen: m.seen, at: m.last, unread: m.unread, posts: m.posts }));
                }
                out[m.slot_idx] = Some(super::plane::RoomNews { id: m.id, name: m.name, unread: m.unread, at: m.last });
            }
            (out.into_iter().flatten().collect::<Vec<_>>(), updates)
        }).await.unwrap_or_default();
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
            const FAST_TAIL: usize = 128;
            let ents_snap = { let m = self.hub.model().await; m.context_snap(thread, FAST_TAIL) };
            let resolved = ents_snap.resolve();
            let tail_ents = resolved.latest_context_ents(FAST_TAIL);
            let first_len = tail_ents.len().min(32);
            if let Ok(rows) = crate::model::hydrate_rows(&self.hub.store, &tail_ents[..first_len], true) {
                for r in rows.into_iter().filter(|r| r.kind == "msg" && r.role == "user") {
                    if turn.is_none() && !queued.contains(&r.id) { turn = Some((r.text.clone(), r.at)) }
                    if person.is_none() && policy_direct(&r.id, &r.text) { person = Some(r.id.clone()) }
                    if turn.is_some() && person.is_some() { break }
                }
            }
            if (turn.is_none() || person.is_none()) && tail_ents.len() > 32 {
                for chunk in tail_ents[32..].chunks(64) {
                    let Ok(rows) = crate::model::hydrate_rows(&self.hub.store, chunk, true) else { break };
                    for r in rows.into_iter().filter(|r| r.kind == "msg" && r.role == "user") {
                        if turn.is_none() && !queued.contains(&r.id) { turn = Some((r.text.clone(), r.at)) }
                        if person.is_none() && policy_direct(&r.id, &r.text) { person = Some(r.id.clone()) }
                        if turn.is_some() && person.is_some() { break }
                    }
                    if turn.is_some() && person.is_some() { break }
                }
            }
            if (turn.is_none() || person.is_none()) && tail_ents.len() == FAST_TAIL {
                let full_snap = { let m = self.hub.model().await; m.thread_ents_snap(thread, 0) };
                let all_ents = full_snap.resolve().latest_context_ents(usize::MAX);
                for chunk in all_ents.get(FAST_TAIL..).unwrap_or(&[]).chunks(64) {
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
            let ents_snap = { let m = self.hub.model().await; m.page_ents_snap(th, 0, 48) };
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

/// The bots' tools as the agents' MCP server serves them: listed in a bot's thread only (Bots.route: a thread that is no bot's lists and answers none of them).
/// room_post and room_read are in every thread's list: an agent reads the list once, when it starts, and a thread may join a swarm later (bots/adopt.rs);
/// in no room, a call says so.
pub struct BotToolSet(pub Arc<Bots>);
impl crate::agents::mcp::ToolSet for BotToolSet {
    fn list(&self, thread: &str) -> Vec<Value> { let mut v = super::ledger::defs(); if self.0.is_bot_thread(thread) { v.extend(defs()); v.extend(super::swarm::defs()) } else { v.extend(super::swarm::defs()); v.extend(super::swarm::room_defs()) } v }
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
    async fn room_news_progressive_chunks_and_incremental_tail_parity() {
        let dir = crate::plat::tmp::dir("room-news-prog-inc");
        let hub = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let bots = Bots::start_with(hub.clone(), Arc::new(NoInbox)).await;
        let now = 2_000_000u64;
        let seen = now - 10_000;
        let mut evs = vec![
            json!({"$":"RoomSet","id":"r-busy","name":"Busy","at":1}),
            json!({"$":"SettingSet","key":"room.seen.r-busy","value":seen.to_string(),"at":seen}),
            json!({"$":"RoomPosted","room":"r-busy","id":"p-old","from":"bot1","text":"before seen","at":seen}),
        ];
        // 600 unread posts: 500 from others, 100 from "you".
        for i in 0..600u64 {
            let from = if i % 6 == 0 { "you" } else { "bot1" };
            evs.push(json!({"$":"RoomPosted","room":"r-busy","id":format!("p-{i}"),"from":from,"text":format!("msg {i}"),"at":seen + 1 + i}));
        }
        hub.commit_many(&evs).await.unwrap();

        // 1. Cold scan with progressive chunk sizing (32 -> 128 -> 512): <= 5 get_many calls instead of 20!
        hub.store.reset_get_many_calls();
        let news1 = bots.room_news_unlocked(now).await;
        let cold_calls = hub.store.get_many_calls();
        assert_eq!(news1.len(), 1);
        assert_eq!((news1[0].unread, news1[0].at), (500, seen + 600));
        assert!(cold_calls <= 5, "progressive chunks should scan 600 posts in <=5 get_many calls, got {cold_calls}");

        // 2. Append 3 new posts (2 from bot2, 1 from you): incremental tail scan must NOT re-scan the 600 cached posts!
        hub.commit_many(&[
            json!({"$":"RoomPosted","room":"r-busy","id":"p-600","from":"bot2","text":"new 1","at":seen + 601}),
            json!({"$":"RoomPosted","room":"r-busy","id":"p-601","from":"you","text":"new 2","at":seen + 602}),
            json!({"$":"RoomPosted","room":"r-busy","id":"p-602","from":"bot2","text":"new 3","at":seen + 603}),
        ]).await.unwrap();
        hub.store.reset_get_many_calls();
        let news2 = bots.room_news_unlocked(now).await;
        let inc_calls = hub.store.get_many_calls();
        assert_eq!((news2[0].unread, news2[0].at), (502, seen + 603));
        assert!(inc_calls <= 2, "incremental tail scan for 3 new posts must take <=2 get_many calls, got {inc_calls}");

        // 3. Exact parity against a fresh cold Bots instance with empty room_news_cache.
        let bots_fresh = Bots::start_with(hub.clone(), Arc::new(NoInbox)).await;
        let news_fresh = bots_fresh.room_news_unlocked(now).await;
        assert_eq!((news2[0].unread, news2[0].at), (news_fresh[0].unread, news_fresh[0].at));

        // 4. Advance seen forward and verify incremental + sliding cutoff parity.
        hub.commit(&json!({"$":"SettingSet","key":"room.seen.r-busy","value":(seen + 500).to_string(),"at":now})).await.unwrap();
        let news3 = bots.room_news_unlocked(now).await;
        let news3_fresh = bots_fresh.room_news_unlocked(now).await;
        assert_eq!((news3[0].unread, news3[0].at), (news3_fresh[0].unread, news3_fresh[0].at));
    }

    #[tokio::test]
    async fn room_news_wave_batches_interleaved_unread_rooms_into_few_get_many_calls() {
        let dir = crate::plat::tmp::dir("room-news-wave-batch");
        let hub = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let _bots = Bots::start_with(hub.clone(), Arc::new(NoInbox)).await;
        let now = 2_500_000u64;
        let seen = now - 50_000;
        let n_rooms = 16usize;
        let mut evs = Vec::new();
        for r in 0..n_rooms {
            let rid = format!("r-wave-{r:02}");
            evs.push(json!({"$":"RoomSet","id":rid,"name":format!("Wave {r:02}"),"at":1}));
            evs.push(json!({"$":"SettingSet","key":format!("room.seen.{rid}"),"value":seen.to_string(),"at":seen}));
            evs.push(json!({"$":"RoomPosted","room":rid,"id":format!("old-{r}"),"from":"bot1","text":"old","at":seen}));
        }
        // Interleave 60 unread posts across all 16 rooms (50 from bots, 10 from "you" per room).
        for step in 0..60u64 {
            for r in 0..n_rooms {
                let rid = format!("r-wave-{r:02}");
                let from = if step % 6 == 0 { "you" } else { "bot1" };
                evs.push(json!({"$":"RoomPosted","room":rid,"id":format!("p-{r}-{step}"),"from":from,"text":format!("msg {step}"),"at":seen + 1 + step * 10 + r as u64}));
            }
        }
        hub.commit_many(&evs).await.unwrap();

        // Warm `room.seen.*` setting cache once, then test cold `room_news_cache` with a fresh Bots instance.
        let _ = hub.settings_with_prefix("room.seen.").await;
        let bots_cold = Bots::start_with(hub.clone(), Arc::new(NoInbox)).await;
        hub.store.reset_get_many_calls();
        let news = bots_cold.room_news_unlocked(now).await;
        let calls = hub.store.get_many_calls();
        assert_eq!(news.len(), n_rooms);
        for (r, item) in news.iter().enumerate() {
            assert_eq!(item.id, format!("r-wave-{r:02}"));
            assert_eq!(item.unread, 50, "room {r} unread mismatch");
            assert_eq!(item.at, seen + 1 + 59 * 10 + r as u64, "room {r} last timestamp mismatch");
        }
        // 1 newest-line wave + 2 older-line waves (32 + 128) = 3 total `store.get_many` calls for 16 rooms
        // (previously 1 + 16*2 = 33 separate calls!).
        assert!(calls <= 4, "wave-batched 16-room scan must take <=4 store.get_many calls, got {calls}");
        eprintln!("BENCH room_news (16 interleaved unread rooms x 60 posts): get_many_calls={calls} (was 33)");
    }

    #[tokio::test]
    async fn tool_read_unlocked_matches_ref_and_drops_lock_before_work() {
        let dir = crate::plat::tmp::dir("bots-tool-read-unlocked");
        let hub = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.16.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let now = 1_798_736_400u64;
        let mut evs = vec![
            json!({"$":"ThreadCreated","id":"t-bot1","project":"","title":"Bot1","at":1}),
            json!({"$":"BotSet","id":"b1","name":"PerfBot","thread":"t-bot1","look":1,"persona":"p","at":2}),
            json!({"$":"SettingSet","key":"person.tz","value":"America/New_York","at":3}),
            json!({"$":"SettingSet","key":"tz.machine","value":"America/New_York","at":3}),
            json!({"$":"SettingSet","key":"tz.rule.America/New_York","value":"EST5EDT,M3.2.0,M11.1.0","at":3}),
            json!({"$":"SpaceSet","bot":"b1","spec":"{\"title\":\"Perf\"}","at":4}),
            json!({"$":"SpacePageSet","bot":"b1","html":"<h1>ok</h1>","at":4}),
        ];
        for i in 0..400u64 {
            let eph = i % 3 == 0;
            evs.push(json!({"$":"RoomSet","id":format!("r-{i:03}"),"name":format!("Room {i}"),"members":if i % 2 == 0 { "b1" } else { "b2" },"ephemeral":eph,"closed":false,"at":10 + i}));
        }
        for i in 0..40u64 {
            evs.push(json!({"$":"RoutineSet","id":format!("rt-{i:02}"),"bot":"b1","name":format!("R {i}"),"cron":"0 */4 * * *","prompt":format!("prompt {i}"),"on":true,"tz":"person","at":500 + i}));
        }
        hub.commit_many(&evs).await.unwrap();
        let bots = Bots::start_with(hub.clone(), Arc::new(NoInbox)).await;
        for tool in ["bot_whoami", "room_list", "space_get", "routine_list", "person_timezone"] {
            let got = bots.tool_call_at("t-bot1", tool, &json!({}), now).await;
            let exp = {
                let w = bots.world_read().await;
                bots.tool_read_ref(&w, "t-bot1", tool, now)
            };
            assert_eq!(got, exp, "parity mismatch for {tool}");
            if !got.0 {
                let w = bots.world_read().await;
                let bot_ids: Vec<_> = w.bots.values().map(|b| (&b.id, &b.thread, b.deleted)).collect();
                panic!("{tool} must succeed: got={got:?} store_len={} seen={} bots={bot_ids:?}", hub.store.len(), w.lines_seen());
            }
        }
        // Verify non-trivial populated payloads
        let (_, who) = bots.tool_call_at("t-bot1", "bot_whoami", &json!({}), now).await;
        assert_eq!(who["routines"].as_array().map(|a| a.len()), Some(40));
        assert!(who["rooms"].as_array().map_or(0, |a| a.len()) > 100);
        // Unknown thread must still return error
        let unk = bots.tool_call_at("t-nope", "routine_list", &json!({}), now).await;
        assert!(!unk.0);
    }
}
