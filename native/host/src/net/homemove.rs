//! Moving the person's home between their linked machines (docs/BOAT-HUB.md): the uberbot, the other bots, rooms, hooks, mail, memories,
//! routines, the vault, APNs and the paired devices go from this hub to another one, with their ids, and this hub keeps its projects. The same
//! job moves it back (the receiver skips the lines it already holds). One owner at a time: the sender retires what it sent the moment the
//! receiver holds it all, and a move whose check fails is undone at once.
//!
//! Requests (this hub's clients): `home.move {to}` (a linked machine's link id or name; "back" asks the machine that holds the home now to move
//! it here), `home.move.dismiss`, `home.status`, `hub.offer.take {id}`, `hub.offer.done {id, ok}`. Far requests (an owner's machine, signed): `home.state`,
//! `home.adopt`, `home.secret`, `home.file`, `home.import`, `home.finish`, `home.retire`, `home.mint`, `home.pull`.
//! Settings: `home.at` (JSON `{link, name, url, at}`: the machine that holds the home now; "" when this one does), `home.here` (on the holder:
//! `{from, at}`). Info: `home.move` (the job's state), `hub.offer` (docs/PHONE-DATA.md: a client adds the holder to its hubs by itself).
#[path = "botmove.rs"]
pub mod botmove;
#[path = "custody.rs"]
pub mod custody;

use crate::{api::{Caller, Fut, RpcHandler}, hub::{now_ms, Hub}};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}, sync::{Arc, Mutex}};

fn now_s() -> u64 { now_ms() / 1000 }

/// Per-hub runtime state for home moves (replaces process-global statics so multiple hubs in-process
/// never bleed move state, held messages, import dedup hashes, or preflight caches into each other).
#[derive(Default)]
pub struct MoveRuntime {
    pub state: Mutex<Option<Value>>,
    pub warn: Mutex<Vec<String>>,
    moving: Mutex<Option<Moving>>,
    seen: Mutex<Option<HashSet<[u8; 32]>>>,
    preflight: Mutex<Option<HashMap<String, Value>>>,
    preflight_in_flight: Mutex<HashSet<String>>,
    pub ownership: tokio::sync::Mutex<()>,
}

/// Sanitize raw transport / RPC / OS error strings into plain-English user-facing copy.
pub fn humanize_move_error(target: &str, raw: &str) -> String {
    let mut s = raw.trim();
    for prefix in [
        "home.import:", "home.file:", "home.finish:", "home.begin:",
        "home.adopt:", "home.secret:", "home.state:", "home.pull:",
        "home.retire:", "home.move.preflight:", "home.reconcile:",
    ] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.trim();
        }
    }
    let low = s.to_ascii_lowercase();
    let who = if target.is_empty() { "The target machine" } else { target };
    if low.contains("enospc") || low.contains("no space left on device") {
        return format!("{who} is out of disk space. Free up space there and try again.");
    }
    if low.contains("eacces") || low.contains("permission denied") {
        return format!("{who} could not write files because of a permissions error.");
    }
    if low.contains("econnrefused") || low.contains("connection refused") {
        return format!("Could not connect to {who}. Make sure Backplane is running there.");
    }
    if low.contains("/far/rpc") || low.contains("/far/ws") || low.contains("nat/firewall") {
        return format!("{who} cannot reach this computer back over the network.");
    }
    s.to_string()
}
/// The uberbot of this hub, as the bots lane folds it (UberSet is not a SettingSet: `Hub::setting` does not have it); "" for none.
pub async fn uber(hub: &Arc<Hub>) -> String { match crate::bots::api::of(hub) { Some(b) => b.world_read().await.uber_bot(), None => String::new() } }
/// Whether this hub has an uberbot and whether it is an untouched/empty default vs an active one with user history or config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UberStatus {
    /// Active uberbot id on this hub ("" when none).
    pub uber: String,
    /// True when there is no uberbot, or only an untouched/empty default uberbot
    /// (zero user/assistant messages, empty persona, no other bots/rooms/hooks/memories/routines/spaces).
    pub empty: bool,
    /// Human-readable summary of what makes the uberbot non-empty ("" when empty).
    pub used: String,
}
/// Pure classifier for an uberbot's usage counts on a hub.
#[allow(clippy::too_many_arguments)]
pub fn classify_uber(uber: String, messages: usize, other_bots: usize, rooms: usize, hooks: usize, mems: usize, routines: usize, has_space: bool, has_persona: bool) -> UberStatus {
    if uber.is_empty() {
        return UberStatus { uber, empty: true, used: String::new() };
    }
    let mut parts = Vec::new();
    if messages > 0 { parts.push(if messages == 1 { "1 message".into() } else { format!("{messages} messages") }); }
    if other_bots > 0 { parts.push(if other_bots == 1 { "1 other bot".into() } else { format!("{other_bots} other bots") }); }
    if rooms > 0 { parts.push(if rooms == 1 { "1 room".into() } else { format!("{rooms} rooms") }); }
    if routines > 0 { parts.push(if routines == 1 { "1 routine".into() } else { format!("{routines} routines") }); }
    if mems > 0 { parts.push(if mems == 1 { "1 memory".into() } else { format!("{mems} memories") }); }
    if hooks > 0 { parts.push(if hooks == 1 { "1 webhook".into() } else { format!("{hooks} webhooks") }); }
    if has_space { parts.push("a custom space".into()); }
    if has_persona { parts.push("a custom persona".into()); }
    let empty = parts.is_empty();
    UberStatus { uber, empty, used: parts.join(", ") }
}
/// Inspects this hub's local uberbot, excluding any entities in `exclude_*` (used during `home.finish` after `home.import` has already landed incoming lines).
async fn uber_status_excluding(hub: &Arc<Hub>, exclude_bots: &HashSet<String>, exclude_rooms: &HashSet<String>, exclude_hooks: &HashSet<String>) -> UberStatus {
    let Some(bots) = crate::bots::api::of(hub) else {
        return UberStatus { uber: String::new(), empty: true, used: String::new() };
    };
    let (uber, uber_thread, other_bots, rooms, hooks, mems, routines, has_space, has_persona) = {
        let w = bots.world_read().await;
        let uber = w.uber_bot();
        if uber.is_empty() {
            return UberStatus { uber, empty: true, used: String::new() };
        }
        let uber_thread = w.bot(&uber).map(|b| b.thread.clone()).unwrap_or_default();
        let has_persona = w.bot(&uber).is_some_and(|b| !b.persona.trim().is_empty());
        let other_bots = w.bots.values().filter(|b| !b.deleted && b.id != uber && !b.id.contains('~') && !exclude_bots.contains(&b.id)).count();
        let rooms = w.rooms.values().filter(|r| !r.deleted && !r.id.contains('~') && !exclude_rooms.contains(&r.id)).count();
        let hooks = w.hooks.values().filter(|h| !h.revoked && !h.id.contains('~') && !exclude_hooks.contains(&h.id)).count();
        let mems = w.mems.values().filter(|m| !m.bot.contains('~') && !exclude_bots.contains(&m.bot)).count();
        let routines = w.routines.values().filter(|r| !r.deleted && !r.bot.contains('~') && !exclude_bots.contains(&r.bot)).count();
        let has_space = w.spaces.iter().any(|(b, s)| !b.contains('~') && !exclude_bots.contains(b) && !s.trim().is_empty())
            || w.pages.iter().any(|(b, (h, _))| !b.contains('~') && !exclude_bots.contains(b) && !h.trim().is_empty());
        (uber, uber_thread, other_bots, rooms, hooks, mems, routines, has_space, has_persona)
    };
    let mut messages = 0usize;
    if !uber_thread.is_empty() {
        let (ents_snap, has_last_user) = {
            let m = hub.model().await;
            match m.threads.get(&uber_thread).filter(|th| !th.deleted) {
                Some(th) => (Some(m.thread_ents_snap(&uber_thread, 0)), !th.last_user_msg.is_empty()),
                None => (None, false),
            }
        };
        if let Some(snap) = ents_snap {
            let picks = snap.resolve().page_picks(0, 64);
            if let Ok(pg) = crate::model::Model::hydrate_page(&hub.store, picks) {
                messages = pg.rows.iter().filter(|r| r.kind == "msg" && matches!(r.role.as_str(), "user" | "assistant")).count();
            }
            if messages == 0 && has_last_user {
                messages = 1;
            }
        }
    }
    classify_uber(uber, messages, other_bots, rooms, hooks, mems, routines, has_space, has_persona)
}
/// Inspects this hub's local uberbot for `home.state`.
pub async fn uber_status(hub: &Arc<Hub>) -> UberStatus {
    let empty_set = HashSet::new();
    uber_status_excluding(hub, &empty_set, &empty_set, &empty_set).await
}
/// Checks `home.state` from `name` before copying: returns `None` when the move may proceed
/// (no uberbot on `name`, an untouched/empty default uberbot that `home.finish` will replace, or `replace == true`),
/// and `Some(error)` when `name` has an active/used uberbot to protect.
pub fn target_uber_error(name: &str, st: &Value, replace: bool) -> Option<String> {
    if gs(st, "uber").is_empty() || replace {
        return None;
    }
    if st["uber_empty"] == true {
        return None;
    }
    let used = gs(st, "uber_used");
    if !used.is_empty() {
        Some(format!("{name} already has an active Uberbot ({used}). Remove it on {name} first, or replace it."))
    } else if st.get("uber_empty").is_some() {
        Some(format!("{name} already has an active Uberbot. Remove it on {name} first, or replace it."))
    } else {
        Some(format!("{name} has an uberbot of its own (update {name} if it is an unused default, or remove it there first)"))
    }
}
/// On the receiver during `home.finish`: if this hub already has a different uberbot, verify it is untouched/empty (or `replace == true`)
/// and return the cleanup events that retire it (and its empty thread) atomically before `revive` commits.
async fn existing_uber_cleanup(hub: &Arc<Hub>, revive: &[Value], replace: bool, now: u64) -> Result<Vec<Value>, String> {
    let incoming_uber = revive.iter().find(|e| e["$"] == "UberSet").map_or("", |e| gs(e, "bot"));
    let incoming_bots: HashSet<String> = revive.iter().filter(|e| e["$"] == "BotSet").map(|e| gs(e, "id").to_string()).filter(|s| !s.is_empty()).collect();
    let incoming_threads: HashSet<String> = revive.iter().filter(|e| e["$"] == "BotSet").map(|e| gs(e, "thread").to_string()).filter(|s| !s.is_empty()).collect();
    let incoming_rooms: HashSet<String> = revive.iter().filter(|e| e["$"] == "RoomSet").map(|e| gs(e, "id").to_string()).filter(|s| !s.is_empty()).collect();
    let incoming_hooks: HashSet<String> = revive.iter().filter(|e| e["$"] == "HookSet").map(|e| gs(e, "id").to_string()).filter(|s| !s.is_empty()).collect();
    let status = uber_status_excluding(hub, &incoming_bots, &incoming_rooms, &incoming_hooks).await;
    if status.uber.is_empty() || status.uber == incoming_uber {
        return Ok(vec![]);
    }
    if !status.empty && !replace {
        return Err(if status.used.is_empty() {
            "this machine already has an active Uberbot".into()
        } else {
            format!("this machine already has an active Uberbot ({})", status.used)
        });
    }
    let Some(bots) = crate::bots::api::of(hub) else { return Ok(vec![]) };
    let w = bots.world_read().await;
    let mut cleanup = Vec::new();
    for b in w.bots.values().filter(|b| !b.deleted && !b.id.contains('~') && !incoming_bots.contains(&b.id)) {
        if b.id == status.uber || replace {
            cleanup.push(json!({"$":"BotDeleted","id":b.id,"at":now}));
            if !b.thread.is_empty() && !incoming_threads.contains(&b.thread) {
                cleanup.push(json!({"$":"ThreadDeleted","id":b.thread,"at":now}));
            }
        }
    }
    if replace {
        for r in w.rooms.values().filter(|r| !r.deleted && !r.id.contains('~') && !incoming_rooms.contains(&r.id)) {
            cleanup.push(json!({"$":"RoomDeleted","id":r.id,"at":now}));
        }
        for h in w.hooks.values().filter(|h| !h.revoked && !h.id.contains('~') && !incoming_hooks.contains(&h.id)) {
            cleanup.push(json!({"$":"HookSet","id":h.id,"bot":"","name":"","revoked":true,"at":now}));
        }
    }
    Ok(cleanup)
}
fn gs<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
/// A far request's JSON body is at most 256 KiB (net/rpc.rs `body_max`): what one carries.
const CHUNK: usize = 150 << 10;

// ---- what moves (pure) ----

/// What a move carries, worked out from the sender's whole log.
#[derive(Debug, Default)]
pub struct Carry {
    /// the lines, as they are in the log
    pub lines: Vec<String>,
    pub bots: Vec<String>, pub rooms: Vec<String>, pub hooks: Vec<String>,
    /// the uberbot's id ("" none)
    pub uber: String,
    /// committed on the receiver after the lines: each live bot (its thread as its last BotSet that named one), room and hook, and the uberbot, at `now`
    pub revive: Vec<Value>,
    /// committed on the sender once the receiver holds it all
    pub retire: Vec<Value>,
    /// the 64-hex names the lines mention (message images are kept under them)
    pub hashes: HashSet<String>,
}
const SKIP_T: &[&str] = &["UberOp", "LockChanged", "SessionSet", "WorktreeSet", "PeerSet", "ProjectCreated", "ProjectRemoved", "TaskDelegated", "TaskDelivered", "TaskStateSet", "PushCleared"];
const DEVICE_T: &[&str] = &["DeviceRegistered", "DevicePrefs", "DeviceDropped"];
/// Settings of this machine, or naming it, or a project thread's: they stay.
const SKIP_K: &[&str] = &["machine.", "peer.", "uber.", "projects.", "probe:", "layout:", "lock.", "locks.", "accounts.", "account.", "allowance.", "limit.", "session.", "tz.checked",
    "restart.", "liveness.", "hub.", "update.", "sandbox.", "far.", "home.", "push.apns.", "ring.front", "enterprise."];

fn subject(e: &Value) -> &str {
    for k in ["thread", "room", "bot", "hook"] { let v = gs(e, k); if !v.is_empty() { return v } }
    gs(e, "id")
}
fn hex64(text: &str, out: &mut HashSet<String>) {
    let b = text.as_bytes(); let mut i = 0;
    while i + 64 <= b.len() {
        if b[i].is_ascii_hexdigit() && (i == 0 || !b[i - 1].is_ascii_hexdigit()) {
            let mut j = i; while j < b.len() && b[j].is_ascii_hexdigit() { j += 1 }
            if j - i == 64 { out.insert(text[i..j].to_ascii_lowercase()); }
            i = j;
        } else { i += 1 }
    }
}
pub fn carry(lines: &[String], now: u64) -> Carry {
    let ev: Vec<Option<Value>> = lines.iter().map(|l| serde_json::from_str::<Value>(l).ok()).collect();
    let (mut desk, mut bots, mut rooms, mut hooks): (HashSet<String>, HashMap<String, Value>, HashMap<String, Value>, HashMap<String, Value>) = Default::default();
    let mut thread_of: HashMap<String, String> = HashMap::new(); let mut uber: Option<Value> = None;
    let (mut bot_order, mut room_order, mut hook_order) = (vec![], vec![], vec![]);
    for e in ev.iter().flatten() {
        let id = gs(e, "id").to_string();
        match gs(e, "$") {
            "ThreadCreated" | "ThreadForked" if !gs(e, "project").is_empty() => { desk.insert(id); }
            "ProjectCreated" => { desk.insert(id); }
            "BotSet" => { if !gs(e, "thread").is_empty() { thread_of.insert(id.clone(), gs(e, "thread").into()); } if !bots.contains_key(&id) { bot_order.push(id.clone()) } bots.insert(id, e.clone()); }
            "BotDeleted" => { bots.remove(&id); }
            "RoomSet" => { if !rooms.contains_key(&id) { room_order.push(id.clone()) } rooms.insert(id, e.clone()); }
            "RoomDeleted" => { rooms.remove(&id); }
            "HookSet" => { if e["revoked"] == true { hooks.remove(&id); } else { if !hooks.contains_key(&id) { hook_order.push(id.clone()) } hooks.insert(id, e.clone()); } }
            "UberSet" => { uber = if gs(e, "bot").is_empty() { None } else { Some(e.clone()) }; }
            _ => {}
        }
    }
    let mut c = Carry::default();
    let mut last_setting: HashMap<String, String> = HashMap::new();
    let mut setting_order: Vec<String> = Vec::new();
    for (l, e) in lines.iter().zip(ev.iter()) {
        let Some(e) = e else { continue };
        let t = gs(e, "$");
        if t == "UberSet" || SKIP_T.contains(&t) { continue }
        if t == "SettingSet" {
            let k = gs(e, "key");
            if SKIP_K.iter().any(|p| k.starts_with(p)) || k.replace(':', ".").split('.').any(|p| desk.contains(p)) { continue }
            if !last_setting.contains_key(k) { setting_order.push(k.to_string()); }
            last_setting.insert(k.to_string(), l.clone());
            continue;
        } else if !DEVICE_T.contains(&t) {
            let s = subject(e);
            if s.is_empty() || desk.contains(s) { continue }
            if ["parent", "by", "source"].iter().any(|f| desk.contains(gs(e, f))) { continue }
        }
        hex64(l, &mut c.hashes);
        c.lines.push(l.clone());
    }
    for k in setting_order {
        if let Some(l) = last_setting.remove(&k) {
            hex64(&l, &mut c.hashes);
            c.lines.push(l);
        }
    }
    let ub = uber.as_ref().map(|u| gs(u, "bot").to_string()).unwrap_or_default();
    for id in bot_order.iter().filter(|b| bots.contains_key(*b)) {
        let mut b = bots[id].clone(); if gs(&b, "thread").is_empty() { b["thread"] = json!(thread_of.get(id).cloned().unwrap_or_default()) } b["at"] = json!(now);
        c.revive.push(b); c.retire.push(json!({"$":"BotDeleted","id":id,"at":now})); c.bots.push(id.clone());
    }
    for id in room_order.iter().filter(|r| rooms.contains_key(*r)) { let mut r = rooms[id].clone(); r["at"] = json!(now); c.revive.push(r); c.retire.push(json!({"$":"RoomDeleted","id":id,"at":now})); c.rooms.push(id.clone()); }
    for id in hook_order.iter().filter(|h| hooks.contains_key(*h)) { let mut h = hooks[id].clone(); h["at"] = json!(now); c.revive.push(h); c.retire.push(json!({"$":"HookSet","id":id,"bot":"","name":"","revoked":true,"at":now})); c.hooks.push(id.clone()); }
    if let Some(mut u) = uber { u["at"] = json!(now); c.revive.push(u); c.retire.insert(0, json!({"$":"UberSet","bot":"","uid":"","at":now})); }
    c.uber = ub;
    c
}
/// Streaming version of `carry` + `uber_lines` over `store[from..to)` in bounded 4096-line chunks,
/// avoiding loading multi-GB logs (and archived zstd segments) whole into RAM.
pub fn carry_from_store(store: &crate::store::Store, from: usize, to: usize, uid: &str, now: u64) -> Result<(Carry, Vec<String>), String> {
    const STEP: usize = 4096;
    let to = to.min(store.len());
    let (mut desk, mut bots, mut rooms, mut hooks): (HashSet<String>, HashMap<String, Value>, HashMap<String, Value>, HashMap<String, Value>) = Default::default();
    let mut thread_of: HashMap<String, String> = HashMap::new();
    let mut uber: Option<Value> = None;
    let (mut bot_order, mut room_order, mut hook_order) = (vec![], vec![], vec![]);

    // Pass 1: collect metadata (desk threads/projects, bots, rooms, hooks, uber).
    // Fast-path skips JSON parsing on >99% of lines via `event_type`.
    for a in (from..to).step_by(STEP) {
        let b = (a + STEP).min(to);
        let chunk = store.range(a, b).map_err(|e| format!("{e:#}"))?;
        for l in &chunk {
            let need_parse = match crate::session::event_type(l) {
                Some("ThreadCreated" | "ThreadForked" | "ProjectCreated" | "BotSet" | "BotDeleted" | "RoomSet" | "RoomDeleted" | "HookSet" | "UberSet") => true,
                Some(_) => false,
                None => true,
            };
            if !need_parse { continue }
            let Ok(e) = serde_json::from_str::<Value>(l) else { continue };
            let id = gs(&e, "id").to_string();
            match gs(&e, "$") {
                "ThreadCreated" | "ThreadForked" if !gs(&e, "project").is_empty() => { desk.insert(id); }
                "ProjectCreated" => { desk.insert(id); }
                "BotSet" => { if !gs(&e, "thread").is_empty() { thread_of.insert(id.clone(), gs(&e, "thread").into()); } if !bots.contains_key(&id) { bot_order.push(id.clone()) } bots.insert(id, e); }
                "BotDeleted" => { bots.remove(&id); }
                "RoomSet" => { if !rooms.contains_key(&id) { room_order.push(id.clone()) } rooms.insert(id, e); }
                "RoomDeleted" => { rooms.remove(&id); }
                "HookSet" => { if e["revoked"] == true { hooks.remove(&id); } else { if !hooks.contains_key(&id) { hook_order.push(id.clone()) } hooks.insert(id, e); } }
                "UberSet" => { uber = if gs(&e, "bot").is_empty() { None } else { Some(e) }; }
                _ => {}
            }
        }
    }

    // Pass 2: filter carried lines and collect active uberbot's UberOps in original log order.
    let mut c = Carry::default();
    let mut ops = Vec::new();
    let mut last_setting: HashMap<String, String> = HashMap::new();
    let mut setting_order: Vec<String> = Vec::new();
    for a in (from..to).step_by(STEP) {
        let b = (a + STEP).min(to);
        let chunk = store.range(a, b).map_err(|e| format!("{e:#}"))?;
        for l in chunk {
            if let Some(t) = crate::session::event_type(&l) {
                if t == "UberOp" {
                    if !uid.is_empty() && l.contains(uid) {
                        if let Ok(e) = serde_json::from_str::<Value>(&l) {
                            if e["$"] == "UberOp" && e["uid"] == uid { ops.push(l); }
                        }
                    }
                    continue;
                }
                if t == "UberSet" || SKIP_T.contains(&t) { continue }
            }
            let Ok(e) = serde_json::from_str::<Value>(&l) else { continue };
            let t = gs(&e, "$");
            if t == "UberOp" {
                if !uid.is_empty() && e["uid"] == uid { ops.push(l); }
                continue;
            }
            if t == "UberSet" || SKIP_T.contains(&t) { continue }
            if t == "SettingSet" {
                let k = gs(&e, "key");
                if SKIP_K.iter().any(|p| k.starts_with(p)) || k.replace(':', ".").split('.').any(|p| desk.contains(p)) { continue }
                if !last_setting.contains_key(k) { setting_order.push(k.to_string()); }
                last_setting.insert(k.to_string(), l);
                continue;
            } else if !DEVICE_T.contains(&t) {
                let s = subject(&e);
                if s.is_empty() || desk.contains(s) { continue }
                if ["parent", "by", "source"].iter().any(|f| desk.contains(gs(&e, f))) { continue }
            }
            hex64(&l, &mut c.hashes);
            c.lines.push(l);
        }
    }
    for k in setting_order {
        if let Some(l) = last_setting.remove(&k) {
            hex64(&l, &mut c.hashes);
            c.lines.push(l);
        }
    }

    let ub = uber.as_ref().map(|u| gs(u, "bot").to_string()).unwrap_or_default();
    for id in bot_order.iter().filter(|b| bots.contains_key(*b)) {
        let mut b = bots[id].clone(); if gs(&b, "thread").is_empty() { b["thread"] = json!(thread_of.get(id).cloned().unwrap_or_default()) } b["at"] = json!(now);
        c.revive.push(b); c.retire.push(json!({"$":"BotDeleted","id":id,"at":now})); c.bots.push(id.clone());
    }
    for id in room_order.iter().filter(|r| rooms.contains_key(*r)) { let mut r = rooms[id].clone(); r["at"] = json!(now); c.revive.push(r); c.retire.push(json!({"$":"RoomDeleted","id":id,"at":now})); c.rooms.push(id.clone()); }
    for id in hook_order.iter().filter(|h| hooks.contains_key(*h)) { let mut h = hooks[id].clone(); h["at"] = json!(now); c.revive.push(h); c.retire.push(json!({"$":"HookSet","id":id,"bot":"","name":"","revoked":true,"at":now})); c.hooks.push(id.clone()); }
    if let Some(mut u) = uber { u["at"] = json!(now); c.revive.push(u); c.retire.insert(0, json!({"$":"UberSet","bot":"","uid":"","at":now})); }
    c.uber = ub;
    Ok((c, ops))
}
/// Streaming recovery of the last live bots, rooms, hooks, and Uberbot on this machine right before
/// they were retired by a home move (`UberSet { bot: "" }`). Used by `reclaim` when the remote holder
/// is unreachable, broken, or stuck so the person can always get their Uberbot back on this computer.
pub fn reclaim_events_from_store(store: &crate::store::Store, now: u64) -> Result<(Vec<Value>, Vec<Value>, String), String> {
    const STEP: usize = 4096;
    let total = store.len();
    let (mut bots, mut rooms, mut hooks): (HashMap<String, Value>, HashMap<String, Value>, HashMap<String, Value>) = Default::default();
    let mut thread_of: HashMap<String, String> = HashMap::new();
    let mut uber: Option<Value> = None;
    let (mut bot_order, mut room_order, mut hook_order) = (vec![], vec![], vec![]);
    // Snapshot taken right before the most recent `UberSet { bot: "" }` retirement while an Uberbot was active.
    let mut snap: Option<(HashMap<String, Value>, HashMap<String, Value>, HashMap<String, Value>, Value, Vec<String>, Vec<String>, Vec<String>)> = None;

    for a in (0..total).step_by(STEP) {
        let b = (a + STEP).min(total);
        let chunk = store.range(a, b).map_err(|e| format!("{e:#}"))?;
        for l in &chunk {
            let need_parse = match crate::session::event_type(l) {
                Some("BotSet" | "BotDeleted" | "RoomSet" | "RoomDeleted" | "HookSet" | "UberSet") => true,
                Some(_) => false,
                None => true,
            };
            if !need_parse { continue }
            let Ok(e) = serde_json::from_str::<Value>(l) else { continue };
            let id = gs(&e, "id").to_string();
            match gs(&e, "$") {
                "BotSet" => {
                    if !gs(&e, "thread").is_empty() { thread_of.insert(id.clone(), gs(&e, "thread").into()); }
                    if !bots.contains_key(&id) { bot_order.push(id.clone()); }
                    bots.insert(id, e);
                }
                "BotDeleted" => { bots.remove(&id); }
                "RoomSet" => {
                    if !rooms.contains_key(&id) { room_order.push(id.clone()); }
                    rooms.insert(id, e);
                }
                "RoomDeleted" => { rooms.remove(&id); }
                "HookSet" => {
                    if e["revoked"] == true { hooks.remove(&id); }
                    else { if !hooks.contains_key(&id) { hook_order.push(id.clone()); } hooks.insert(id, e); }
                }
                "UberSet" => {
                    if gs(&e, "bot").is_empty() {
                        if let Some(u) = uber.take() {
                            snap = Some((bots.clone(), rooms.clone(), hooks.clone(), u, bot_order.clone(), room_order.clone(), hook_order.clone()));
                        }
                    } else {
                        uber = Some(e);
                    }
                }
                _ => {}
            }
        }
    }

    let Some((sbots, srooms, shooks, mut suber, sbo, sro, sho)) = snap else {
        return Err("no previously moved Uberbot found in this machine's log".into());
    };
    let uid = gs(&suber, "uid").to_string();
    let mut revive = Vec::new();
    let mut retire = Vec::new();
    for id in sbo.iter().filter(|b| sbots.contains_key(*b)) {
        let mut b = sbots[id].clone();
        if gs(&b, "thread").is_empty() { b["thread"] = json!(thread_of.get(id).cloned().unwrap_or_default()); }
        b["at"] = json!(now);
        revive.push(b);
        retire.push(json!({"$":"BotDeleted","id":id,"at":now}));
    }
    for id in sro.iter().filter(|r| srooms.contains_key(*r)) {
        let mut r = srooms[id].clone();
        r["at"] = json!(now);
        revive.push(r);
        retire.push(json!({"$":"RoomDeleted","id":id,"at":now}));
    }
    for id in sho.iter().filter(|h| shooks.contains_key(*h)) {
        let mut h = shooks[id].clone();
        h["at"] = json!(now);
        revive.push(h);
        retire.push(json!({"$":"HookSet","id":id,"bot":"","name":"","revoked":true,"at":now}));
    }
    suber["at"] = json!(now);
    revive.push(suber);
    retire.insert(0, json!({"$":"UberSet","bot":"","uid":"","at":now}));
    Ok((revive, retire, uid))
}

/// Persisted monotonic ownership generation bumped on `Reclaim here now`.
/// Stored via `SettingSet` so persisted events remain 100% backward-compatible forever.
pub const RECLAIM_EPOCH_KEY: &str = "home.reclaim_epoch";
/// Persisted JSON record of the latest reclaim and whether the stale remote copy has been demoted.
pub const RECLAIM_RECORD_KEY: &str = "home.reclaim_record";

/// Current persisted ownership generation (`0` before any reclaim).
pub async fn current_reclaim_epoch(hub: &Arc<Hub>) -> u64 {
    hub.setting(RECLAIM_EPOCH_KEY)
        .await
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

/// Current persisted reclaim reconciliation record (`Value::Null` when none).
pub async fn reclaim_record(hub: &Arc<Hub>) -> Value {
    hub.setting(RECLAIM_RECORD_KEY)
        .await
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or(Value::Null)
}

/// Publish the current reclaim/demotion status to `info["home.reclaim"]` for Settings → Machines.
pub async fn publish_reclaim_info(hub: &Arc<Hub>) {
    let rec = reclaim_record(hub).await;
    if rec.is_object() && rec["dismissed"] != true {
        hub.set_info("home.reclaim", &rec.to_string()).await;
    } else {
        hub.set_info("home.reclaim", "").await;
    }
    hub.bump_views();
}

/// Dismiss the post-reclaim / stale-copy-demoted status banner in Settings → Machines.
pub async fn dismiss_reclaim_info(hub: &Arc<Hub>) -> Result<Value, String> {
    let mut rec = reclaim_record(hub).await;
    if let Some(o) = rec.as_object_mut() {
        o.insert("dismissed".into(), json!(true));
        hub.commit(&json!({"$":"SettingSet","key":RECLAIM_RECORD_KEY,"value":rec.to_string(),"at":now_s()}))
            .await
            .map_err(|e| format!("{e:#}"))?;
    }
    hub.set_info("home.reclaim", "").await;
    Ok(json!({}))
}

/// Toggle inline confirmation state for the destructive `Reclaim here now` action (GPUI + Web parity).
pub async fn set_reclaim_confirm(hub: &Arc<Hub>, open: bool) -> Result<Value, String> {
    hub.set_info("home.reclaim.confirm", if open { "1" } else { "" }).await;
    hub.bump_views();
    Ok(json!({"confirm": open}))
}

/// Build the full local demotion event list for a stale remote hub (Uberbot, local bots, routines, rooms, hooks).
/// Also returns the retired hook ids so the caller can forget their on-disk secrets via `hooks::forget`.
async fn local_demote_events(hub: &Arc<Hub>, now: u64) -> (Vec<Value>, usize, usize, usize, usize, Vec<String>) {
    let Some(bots) = crate::bots::api::of(hub) else {
        return (vec![], 0, 0, 0, 0, vec![]);
    };
    let w = bots.world_read().await;
    let mut ev = Vec::new();
    let mut n_bots = 0usize;
    let mut n_routines = 0usize;
    let mut n_rooms = 0usize;
    let mut n_hooks = 0usize;
    if !w.uber_bot().is_empty() {
        ev.push(json!({"$":"UberSet","bot":"","uid":"","at":now}));
    }
    let mut bot_ids: Vec<String> = w.bots.values().filter(|b| !b.deleted && !b.id.contains('~')).map(|b| b.id.clone()).collect();
    bot_ids.sort();
    for id in &bot_ids {
        ev.push(json!({"$":"BotDeleted","id":id,"at":now}));
        n_bots += 1;
    }
    let mut routine_ids: Vec<String> = w.routines.values().filter(|r| !r.deleted && !r.bot.contains('~')).map(|r| r.id.clone()).collect();
    routine_ids.sort();
    for id in &routine_ids {
        ev.push(json!({"$":"RoutineDeleted","id":id,"at":now}));
        n_routines += 1;
    }
    let mut room_ids: Vec<String> = w.rooms.values().filter(|r| !r.deleted && !r.id.contains('~')).map(|r| r.id.clone()).collect();
    room_ids.sort();
    for id in &room_ids {
        ev.push(json!({"$":"RoomDeleted","id":id,"at":now}));
        n_rooms += 1;
    }
    let mut hook_ids: Vec<String> = w.hooks.values().filter(|h| !h.revoked && !h.id.contains('~')).map(|h| h.id.clone()).collect();
    hook_ids.sort();
    for id in &hook_ids {
        ev.push(json!({"$":"HookSet","id":id,"bot":"","name":"","revoked":true,"at":now}));
        n_hooks += 1;
    }
    (ev, n_bots, n_routines, n_rooms, n_hooks, hook_ids)
}

/// Reconcile a stale remote holder after a local `Reclaim here now`: sends `home.reconcile` (with
/// fallback to `home.retire` on older peers) and marks `home.reclaim_record.demoted = true` once confirmed.
pub async fn reconcile_peer(hub: &Arc<Hub>, link: &str) -> Result<Value, String> {
    if link.is_empty() {
        return Ok(json!({"demoted": false}));
    }
    let epoch = current_reclaim_epoch(hub).await;
    if epoch == 0 || uber(hub).await.is_empty() {
        return Ok(json!({"demoted": false}));
    }
    let rec = reclaim_record(hub).await;
    let uid = gs(&rec, "uid").to_string();
    let holder_mid = crate::bots::api::of(hub).map(|b| b.my_mid()).unwrap_or_default();
    let holder_name = crate::net::botnet::name().await;
    let payload = json!({
        "epoch": epoch,
        "uid": uid,
        "holder_mid": holder_mid,
        "holder_name": holder_name,
    });
    let res = match far_move(hub, link, "home.reconcile", &payload).await {
        Ok(v) => Ok(v),
        Err(e) if e.contains("not something this machine does") || e.contains("501") || e.contains("not something this machine shares") => {
            // Older peer without `home.reconcile`: fall back to `home.retire` so stale Uberbot is still retired.
            let store = hub.store.clone();
            let now = now_s();
            let retire = tokio::task::spawn_blocking(move || reclaim_events_from_store(&store, now))
                .await
                .ok()
                .and_then(|r| r.ok())
                .map(|(_, ret, _)| ret)
                .unwrap_or_else(|| vec![json!({"$":"UberSet","bot":"","uid":"","at":now})]);
            far_move(
                hub,
                link,
                "home.retire",
                &json!({"retire": retire, "uid": uid, "leaseTerm": 0, "reclaimEpoch": epoch}),
            )
            .await
        }
        Err(e) => Err(e),
    };
    match res {
        Ok(v) => {
            let mut updated = if rec.is_object() { rec } else { json!({"epoch": epoch, "from_link": link}) };
            updated["demoted"] = json!(true);
            updated["demoted_at"] = json!(now_s());
            updated["retired_bots"] = v.get("retired_bots").cloned().unwrap_or(json!(0));
            updated["retired_routines"] = v.get("retired_routines").cloned().unwrap_or(json!(0));
            updated["dismissed"] = json!(false);
            let _ = hub.commit(&json!({"$":"SettingSet","key":RECLAIM_RECORD_KEY,"value":updated.to_string(),"at":now_s()})).await;
            publish_reclaim_info(hub).await;
            eprintln!("backplane: home move: reconciled stale remote copy on {link} at reclaim epoch {epoch}");
            Ok(v)
        }
        Err(e) => Err(e),
    }
}

/// Called from `peerws.rs` whenever a `/far/ws` `hello` handshake completes with `link`.
/// Automatically reconciles split-brain ownership in both directions AND refreshes bot-move
/// preflight so updating or reconnecting a peer clears stale blockers without a manual Recheck:
/// 1. If this hub holds Uberbot with a pending reclaim (or strictly newer `reclaim_epoch`), demote the peer.
/// 2. If the peer holds Uberbot with a strictly higher `reclaim_epoch` while this hub still has a stale copy, demote locally.
/// 3. Invalidate stale `update_required` preflight cache when the peer now advertises all required move capabilities,
///    and automatically re-run `preflight` in the background.
pub fn on_peer_connected(hub: &Arc<Hub>, link: &str, hello: &Value) {
    if crate::copy::on() || link.is_empty() {
        return;
    }
    let h = hub.clone();
    let l = link.to_string();
    let peer_epoch = hello["reclaim_epoch"].as_u64().unwrap_or(0);
    let peer_holds = hello["holds_uber"].as_bool().unwrap_or(false);
    let hello_feats: Vec<String> = hello["features"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect();
    let hello_ver = gs(hello, "version").to_string();
    let hello_commit = gs(hello, "commit").to_string();
    tokio::spawn(async move {
        let local_epoch = current_reclaim_epoch(&h).await;
        let local_holds = !uber(&h).await.is_empty();
        let rec = reclaim_record(&h).await;
        let pending_demote = local_holds
            && local_epoch > 0
            && gs(&rec, "from_link") == l
            && rec["demoted"] != true;
        let peer_is_stale_holder = local_holds && peer_holds && local_epoch > peer_epoch;
        if pending_demote || peer_is_stale_holder {
            let _ = reconcile_peer(&h, &l).await;
        } else if local_holds && peer_holds && peer_epoch > local_epoch {
            // Peer has a strictly newer reclaim epoch: demote our own stale copy immediately.
            let peer_name = h
                .far_machines()
                .into_iter()
                .find(|(id, _, _)| id == &l)
                .map(|(_, n, _)| n)
                .unwrap_or_else(|| l.clone());
            let _ = apply_demotion(&h, &l, peer_epoch, "", "", &peer_name).await;
        }
        invalidate_preflight_on_peer_hello(&h, &l, &hello_ver, &hello_commit, &hello_feats).await;
        let has_cached = h
            .home_move
            .preflight
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|m| m.contains_key(&l));
        if local_holds || has_cached {
            recheck_preflight_soon(&h, &l);
        }
    });
}

/// Apply split-brain demotion on this hub when another machine holds a newer `reclaim_epoch`.
/// Guards against an unrelated paired peer demoting a home that did not come from it (requires
/// `home.here.from == link` or a matching Uberbot `uid`).
async fn apply_demotion(hub: &Arc<Hub>, link: &str, epoch: u64, expected_uid: &str, holder_mid: &str, holder_name: &str) -> Result<Value, String> {
    let _guard = hub.home_move.ownership.lock().await;
    let local_epoch = current_reclaim_epoch(hub).await;
    if epoch < local_epoch {
        return Err("reclaim epoch is stale".into());
    }
    let me_mid = crate::bots::api::of(hub).map(|b| b.my_mid()).unwrap_or_default();
    let local_holds = !uber(hub).await.is_empty();
    if epoch == local_epoch && (!local_holds || (!holder_mid.is_empty() && holder_mid == me_mid)) {
        return Ok(json!({"demoted": false, "already_demoted": true, "epoch": local_epoch}));
    }
    if local_holds {
        let here: Value = serde_json::from_str(&hub.setting("home.here").await.unwrap_or_default()).unwrap_or(Value::Null);
        let from_matches = !link.is_empty() && gs(&here, "from") == link;
        let local_uid = match crate::bots::api::of(hub) {
            Some(b) => b.world_read().await.uid(),
            None => String::new(),
        };
        let uid_matches = !expected_uid.is_empty() && !local_uid.is_empty() && expected_uid == local_uid;
        if !from_matches && !uid_matches {
            return Err("this machine's Uberbot does not belong to that peer's home".into());
        }
    }
    let now = now_s();
    let (mut ev, n_bots, n_routines, n_rooms, n_hooks, hook_ids) = local_demote_events(hub, now).await;
    let peer_url = hub
        .far_machines()
        .into_iter()
        .find(|(id, _, _)| id == link)
        .map(|(_, _, u)| u)
        .unwrap_or_default();
    let name = if holder_name.is_empty() {
        hub.far_machines()
            .into_iter()
            .find(|(id, _, _)| id == link)
            .map(|(_, n, _)| n)
            .unwrap_or_else(|| link.to_string())
    } else {
        holder_name.to_string()
    };
    let at_val = json!({"link": link, "mid": holder_mid, "name": name, "url": peer_url, "at": now}).to_string();
    ev.push(json!({"$":"SettingSet","key":RECLAIM_EPOCH_KEY,"value":epoch.to_string(),"at":now}));
    ev.push(json!({"$":"SettingSet","key":"home.here","value":"","at":now}));
    ev.push(json!({"$":"SettingSet","key":"home.switching","value":"","at":now}));
    ev.push(json!({"$":"SettingSet","key":"home.moving","value":"","at":now}));
    ev.push(json!({"$":"SettingSet","key":"home.at","value":at_val,"at":now}));
    hub.commit_many(&ev).await.map_err(|e| format!("{e:#}"))?;
    for h in &hook_ids {
        crate::bots::hooks::forget(&hub.cfg.home, h);
    }
    *hub.home_move.state.lock().unwrap() = None;
    hub.home_move.warn.lock().unwrap().clear();
    hub.set_info("home.move", "").await;
    publish_offer(hub).await;
    if let Some(b) = crate::bots::api::of(hub) {
        b.ring_publish().await;
    }
    eprintln!(
        "backplane: home move: demoted stale copy (epoch {epoch}, {n_bots} bots, {n_routines} routines, {n_rooms} rooms, {n_hooks} hooks) in favor of {name}"
    );
    Ok(json!({
        "demoted": true,
        "epoch": epoch,
        "retired_bots": n_bots,
        "retired_routines": n_routines,
        "retired_rooms": n_rooms,
        "retired_hooks": n_hooks,
    }))
}

/// Immediately reclaim Uberbot and its bots/rooms/hooks on this computer from the local event log
/// (without waiting for the remote holder to run `home.pull`). Bumps persisted `reclaim_epoch`,
/// notifies the old holder if reachable, and automatically demotes any stale copy when it reconnects.
pub async fn reclaim(hub: &Arc<Hub>) -> Result<Value, String> {
    let _guard = hub.home_move.ownership.lock().await;
    let _ = set_reclaim_confirm(hub, false).await;
    if !uber(hub).await.is_empty() {
        return Ok(already_here());
    }
    let at: Value = serde_json::from_str(&hub.setting("home.at").await.unwrap_or_default()).unwrap_or(Value::Null);
    let old_link = gs(&at, "link").to_string();
    let old_name = if gs(&at, "name").is_empty() { old_link.clone() } else { gs(&at, "name").to_string() };
    let now = now_s();
    let prev_epoch = current_reclaim_epoch(hub).await;
    let new_epoch = prev_epoch.saturating_add(1);
    let store = hub.store.clone();
    let (mut revive, retire, uid) = tokio::task::spawn_blocking(move || reclaim_events_from_store(&store, now))
        .await
        .map_err(|_| "reclaim scan failed".to_string())??;
    let holder_mid = crate::bots::api::of(hub).map(|b| b.my_mid()).unwrap_or_default();
    let holder_name = crate::net::botnet::name().await;
    // Advance lease term as well when bots lane is active so stale remote lease ops cannot override.
    if let Some(bots) = crate::bots::api::of(hub) {
        let w = bots.world_read().await;
        if !uid.is_empty() {
            let me = if w.me().is_empty() { holder_mid.clone() } else { w.me() };
            let next_term = w.lease().1.saturating_add(1).max(new_epoch);
            revive.extend(w.ops_as(&uid, &me, now, &[crate::bots::uber::b_lease(&me, next_term)]));
        }
    }
    let record = json!({
        "epoch": new_epoch,
        "uid": uid,
        "holder_mid": holder_mid,
        "holder_name": holder_name,
        "from_link": old_link,
        "from_name": old_name,
        "at": now,
        "demoted": old_link.is_empty(),
        "demoted_at": if old_link.is_empty() { now } else { 0 },
        "dismissed": false,
    });
    revive.push(json!({"$":"SettingSet","key":RECLAIM_EPOCH_KEY,"value":new_epoch.to_string(),"at":now}));
    revive.push(json!({"$":"SettingSet","key":RECLAIM_RECORD_KEY,"value":record.to_string(),"at":now}));
    revive.push(json!({"$":"SettingSet","key":"home.at","value":"","at":now}));
    revive.push(json!({"$":"SettingSet","key":"home.switching","value":"","at":now}));
    revive.push(json!({"$":"SettingSet","key":"home.moving","value":"","at":now}));
    hub.commit_many(&revive).await.map_err(|e| format!("{e:#}"))?;
    *hub.home_move.state.lock().unwrap() = None;
    hub.home_move.warn.lock().unwrap().clear();
    hub.set_info("home.move", "").await;
    publish_reclaim_info(hub).await;
    publish_offer(hub).await;
    if let Some(b) = crate::bots::api::of(hub) { b.ring_publish().await; }
    let mut demoted_now = old_link.is_empty();
    if !old_link.is_empty() {
        // Attempt immediate reconciliation if the old holder is currently connected; otherwise
        // `on_peer_connected` and the periodic sweep will reconcile automatically when it reconnects.
        if super::peerws::connected(&hub.cfg.home, &old_link) {
            if reconcile_peer(hub, &old_link).await.is_ok() {
                demoted_now = true;
            }
        } else {
            let h = hub.clone();
            let l = old_link.clone();
            tokio::spawn(async move {
                if reconcile_peer(&h, &l).await.is_err() {
                    let _ = h.far_raw_paired(&l, "home.retire", &json!({"retire": retire, "uid": uid, "leaseTerm": 0, "reclaimEpoch": new_epoch})).await;
                }
            });
        }
    }
    eprintln!("backplane: home move: reclaimed Uberbot locally on this computer (epoch {new_epoch}, demoted_now={demoted_now})");
    Ok(json!({"reclaimed": true, "epoch": new_epoch, "demoted": demoted_now}))
}

/// Streaming collection of active hook ids without loading the entire log into RAM.
pub fn hooks_from_store(store: &crate::store::Store) -> Vec<String> {
    const STEP: usize = 4096;
    let total = store.len();
    let mut hooks: HashSet<String> = HashSet::new();
    let mut hook_order: Vec<String> = Vec::new();
    for a in (0..total).step_by(STEP) {
        let Ok(chunk) = store.range(a, (a + STEP).min(total)) else { break };
        for l in &chunk {
            if matches!(crate::session::event_type(l), Some(t) if t != "HookSet") { continue }
            let Ok(e) = serde_json::from_str::<Value>(l) else { continue };
            if gs(&e, "$") != "HookSet" { continue }
            let id = gs(&e, "id").to_string();
            if e["revoked"] == true { hooks.remove(&id); }
            else if hooks.insert(id.clone()) { hook_order.push(id); }
        }
    }
    hook_order.into_iter().filter(|h| hooks.contains(h)).collect()
}
/// Streaming hash set of all lines in `store` (bounded RAM: only 32-byte SHA-256 digests, never raw log text).
fn seen_hashes_from_store(store: &crate::store::Store) -> HashSet<[u8; 32]> {
    const STEP: usize = 4096;
    let total = store.len();
    let mut seen = HashSet::with_capacity(total.min(65_536));
    for a in (0..total).step_by(STEP) {
        let Ok(chunk) = store.range(a, (a + STEP).min(total)) else { break };
        for l in &chunk { seen.insert(line_hash(l)); }
    }
    seen
}
/// O(1) logical byte size + O(threads) projectless-thread provider discovery from `hub.store.archive_stats()`
/// and `hub.model()`, eliminating the full-archive `store.range` scan that `on_peer_connected` -> `preflight`
/// triggered for every connected peer on every boot.
pub async fn providers_and_bytes_fast(hub: &Hub) -> (u64, Vec<String>) {
    let st = hub.store.archive_stats();
    let bytes = st.archived_raw_bytes.saturating_add(st.hot_bytes);
    let m = hub.model().await;
    let mut v: Vec<String> = m
        .threads
        .values()
        .filter(|t| !t.deleted && t.project.is_empty())
        .map(|t| if t.provider.is_empty() { "claude".to_string() } else { t.provider.clone() })
        .collect();
    v.sort();
    v.dedup();
    (bytes, v)
}

/// Streaming provider discovery + total logical byte size over `store`.
pub fn providers_and_bytes_from_store(store: &crate::store::Store) -> (u64, Vec<String>) {
    const STEP: usize = 4096;
    let total = store.len();
    let mut bytes = 0u64;
    let mut by: HashMap<String, String> = HashMap::new();
    let mut gone: HashSet<String> = HashSet::new();
    for a in (0..total).step_by(STEP) {
        let Ok(chunk) = store.range(a, (a + STEP).min(total)) else { break };
        for l in &chunk {
            bytes += l.len() as u64 + 1;
            let need_parse = match crate::session::event_type(l) {
                Some("ThreadCreated" | "ThreadForked" | "ProviderSet" | "ThreadDeleted") => true,
                Some(_) => false,
                None => true,
            };
            if !need_parse { continue }
            let Ok(e) = serde_json::from_str::<Value>(l) else { continue };
            match gs(&e, "$") {
                "ThreadCreated" | "ThreadForked" if gs(&e, "project").is_empty() => { by.insert(gs(&e, "id").into(), gs(&e, "provider").into()); }
                "ProviderSet" => { if let Some(p) = by.get_mut(gs(&e, "id")) { *p = gs(&e, "provider").into() } }
                "ThreadDeleted" => { gone.insert(gs(&e, "id").into()); }
                _ => {}
            }
        }
    }
    let mut v: Vec<String> = by.into_iter().filter(|(t, _)| !gone.contains(t)).map(|(_, p)| if p.is_empty() { "claude".into() } else { p }).collect();
    v.sort(); v.dedup();
    (bytes, v)
}
/// A move carries the active uberbot's ops in their original log order.
fn uber_lines(lines: &[String], uid: &str) -> Vec<String> {
    if uid.is_empty() { return vec![] }
    lines.iter().filter(|line| {
        serde_json::from_str::<Value>(line).is_ok_and(|event| event["$"] == "UberOp" && event["uid"] == uid)
    }).cloned().collect()
}

/// The retire lines a sender wrote are not news for the receiver: they leave the lines written after the carry was taken.
pub fn not_retire(line: &str, retire: &[Value]) -> bool {
    let Ok(e) = serde_json::from_str::<Value>(line) else { return false };
    !retire.iter().any(|r| r["$"] == e["$"] && r["id"] == e["id"] && r["bot"] == e["bot"] && r["at"] == e["at"])
}
pub fn line_hash(l: &str) -> [u8; 32] { Sha256::digest(l.as_bytes()).into() }

/// A file path a move may write: relative, inside one of the roots it knows, nothing that climbs out.
pub fn rel_ok(root: &str, rel: &str) -> bool {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') || rel.split('/').any(|p| p.is_empty() || p == "." || p == "..") { return false }
    match root {
        "bots" | "apns" => true,
        "home" => ["mail/", "ring/", "message-images/", "secrets/hooks/"].iter().any(|p| rel.starts_with(p)) || rel == "secrets/ring.key",
        _ => false,
    }
}
fn root_dir(hub: &Hub, root: &str) -> Option<PathBuf> {
    match root {
        "bots" => Some(crate::bots::relocate::root(&hub.cfg.home)),
        "home" => Some(hub.cfg.home.clone()),
        "apns" => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/backplane/apns")),
        _ => None,
    }
}

// ---- the receiving side (far requests from an owner's machine) ----

pub async fn serve(hub: &Arc<Hub>, link: &str, m: &str, p: &Value) -> Value {
    let ok = |v: Value| { let mut v = v; v["ok"] = json!(true); v };
    let no = |e: &str| json!({"ok": false, "error": e});
    match m {
        "home.thread_adopt" => return super::threadmove::serve_adopt(hub, link, p).await,
        "home.thread_pull" => return super::threadmove::serve_pull(hub, link, p).await,
        "home.state" => {
            let status = uber_status(hub).await;
            let mid = crate::bots::api::of(hub).map(|bots| bots.my_mid()).unwrap_or_default();
            let epoch = current_reclaim_epoch(hub).await;
            ok(json!({"mid":mid,"uber": status.uber, "uber_empty": status.empty, "uber_used": status.used, "version": hub.cfg.version, "commit": hub.cfg.commit, "features": super::peerver::PEER_FEATURES, "capabilities": super::peerver::REQUIRED_MOVE_CAPABILITIES, "reclaim_epoch": epoch, "lines": hub.store.len(), "here": hub.setting("home.here").await.unwrap_or_default(), "at": hub.setting("home.at").await.unwrap_or_default(), "move": hub.home_move.state.lock().unwrap().clone().unwrap_or(Value::Null)}))
        }
        "home.ping" => {
            let mid = crate::bots::api::of(hub).map(|bots| bots.my_mid()).unwrap_or_default();
            let epoch = current_reclaim_epoch(hub).await;
            ok(json!({"pong": true, "nonce": gs(p, "nonce"), "mid": mid, "version": hub.cfg.version, "commit": hub.cfg.commit, "reclaim_epoch": epoch}))
        }
        "home.move.preflight" => {
            let providers: Vec<String> = p["providers"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                .unwrap_or_default();
            let ready = ready_here(hub, providers).await;
            let status = uber_status(hub).await;
            let mid = crate::bots::api::of(hub).map(|bots| bots.my_mid()).unwrap_or_default();
            let epoch = current_reclaim_epoch(hub).await;
            let (ent_state, ent_err) = super::enterprise_hub::enterprise_policy_status(&hub.cfg.home);
            let nonce = gs(p, "nonce");
            // Active bidirectional callback probe: verify this target can call back to `link` over `/far/ws` and `/far/rpc`.
            let cb_t0 = std::time::Instant::now();
            let via_ws = super::peerws::connected(&hub.cfg.home, link);
            let (cb_code, cb_body) = hub.far_raw_paired(link, "home.ping", &json!({"nonce": nonce})).await;
            let cb_rtt_ms = cb_t0.elapsed().as_millis() as u64;
            let cb_parsed: Value = serde_json::from_str(&cb_body).unwrap_or(Value::Null);
            let cb_ok = cb_code == 200
                && cb_parsed["ok"] == true
                && cb_parsed["pong"] == true
                && (nonce.is_empty() || gs(&cb_parsed, "nonce") == nonce);
            let cb_err = if cb_ok {
                String::new()
            } else if cb_code == 0 {
                "target could not reach this computer (link down or one-way tunnel)".to_string()
            } else {
                format!("callback returned HTTP {cb_code}: {}", cb_body.chars().take(120).collect::<String>())
            };
            // A hub waiting in `step: "back"` is specifically waiting to receive this `home.pull`, not running a conflicting move.
            let moving = hub.home_move.state.lock().unwrap().as_ref().is_some_and(|s| {
                s["state"] == "moving" && gs(s, "step") != "back"
            });
            ok(json!({
                "mid": mid,
                "version": hub.cfg.version,
                "commit": hub.cfg.commit,
                "features": super::peerver::PEER_FEATURES,
                "capabilities": super::peerver::REQUIRED_MOVE_CAPABILITIES,
                "reclaim_epoch": epoch,
                "uber": status.uber,
                "uber_empty": status.empty,
                "uber_used": status.used,
                "enterprise_state": ent_state,
                "enterprise_error": ent_err,
                "moving": moving,
                "ready": ready,
                "callback": {
                    "ok": cb_ok,
                    "via_ws": via_ws,
                    "code": cb_code,
                    "rtt_ms": cb_rtt_ms,
                    "error": cb_err,
                },
            }))
        }
        "home.reconcile" => {
            let epoch = p["epoch"].as_u64().unwrap_or(0);
            let expected_uid = gs(p, "uid");
            let holder_mid = gs(p, "holder_mid");
            let holder_name = gs(p, "holder_name");
            match apply_demotion(hub, link, epoch, expected_uid, holder_mid, holder_name).await {
                Ok(v) => ok(v),
                Err(e) => json!({"ok": false, "stale": e.contains("stale"), "epoch": current_reclaim_epoch(hub).await, "error": e}),
            }
        }
        "home.adopt" => {
            let ds = p["devices"].as_array().cloned().unwrap_or_default();
            match crate::net::start::registry(&hub.cfg.home) { Some(r) => ok(json!({"added": r.adopt(&ds).unwrap_or(0)})), None => no("no device registry") }
        }
        "home.secret" => {
            let (name, purpose) = (gs(p, "name"), gs(p, "purpose"));
            let owned_val;
            let value = if let Some(sealed_val) = p.get("sealed") {
                let Ok(env) = serde_json::from_value::<custody::SealedCustodyEnvelope>(sealed_val.clone()) else {
                    return no("invalid sealed custody envelope");
                };
                let sec = crate::net::botnet::peer_secret(&hub.cfg.home, link);
                if sec.is_empty() {
                    let rc = botmove::PreflightReasonCode::NotPaired.as_str();
                    return json!({
                        "ok": false,
                        "error": "this computer is not securely linked: pair it again, then try the move",
                        "reason_code": rc,
                        "label_key": botmove::catalog_key(rc),
                    });
                }
                let mid = crate::bots::api::of(hub).map(|bots| bots.my_mid()).unwrap_or_default();
                let key = custody::derive_sealing_key(sec.as_bytes(), &mid);
                let Ok(pt) = custody::open_secret(&key, &env, &env.bid, env.term, name) else {
                    return no("sealed custody verification failed");
                };
                let Ok(s) = String::from_utf8(pt) else { return no("sealed secret is not utf-8") };
                owned_val = s;
                owned_val.as_str()
            } else {
                gs(p, "value")
            };
            use crate::settings::vault as v;
            let r = if v::reserved(name) { if v::own_get(name).is_some() { "kept".to_string() } else { v::own_put(name, value, purpose) } }
                    else if v::names().iter().any(|n| n == name) { "kept".to_string() } else { v::put(name, value, purpose, "home move") };
            if r.starts_with("fail") { no(&r) } else { ok(json!({})) }
        }
        "bot.stage.delta" => {
            let Ok(delta) = serde_json::from_value::<botmove::JournalDelta>(p.clone()) else {
                return no("invalid journal delta");
            };
            let home = hub.cfg.home.clone();
            match tokio::task::spawn_blocking(move || {
                let mut stager = botmove::WarmStager::open(&home, &delta.bid)?;
                stager.apply_delta(&delta)
            })
            .await
            {
                Ok(Ok(head)) => ok(json!({"seq": head.seq, "hash": head.hash})),
                Ok(Err(e)) => no(&format!("stage delta failed: {e:?}")),
                Err(e) => no(&e.to_string()),
            }
        }
        "home.file" => {
            let (root, rel) = (gs(p, "root"), gs(p, "rel"));
            let entry = botmove::ManifestEntry {
                rel: rel.to_string(),
                size: 0,
                sha256: String::new(),
                is_symlink: p["is_symlink"].as_bool().unwrap_or(false),
            };
            if let Err(issue) = botmove::validate_manifest_entry(&entry) {
                return json!({"ok": false, "error": "unsafe manifest path", "reason_code": issue.reason_code, "issue": issue});
            }
            if !rel_ok(root, rel) { return no("not a path a move writes") }
            let Some(dir) = root_dir(hub, root) else { return no("no such root") };
            use base64::Engine as _;
            let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(gs(p, "b64")) else { return no("not base64") };
            let off = p["off"].as_u64().unwrap_or(0);
            let (path, first, secret) = (dir.join(rel), off == 0, root == "apns" || rel.starts_with("secrets/"));
            let rel = rel.to_string(); let root = root.to_string();
            let r = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
                use std::io::Write; use crate::plat::fs::OpenOptionsExt;
                if let Some(d) = path.parent() { std::fs::create_dir_all(d)?; }
                // a file this hub has already (a move back): replaced, whatever its mode (git keeps its objects read-only)
                if first && std::fs::symlink_metadata(&path).map_or(false, |m| m.is_file()) { std::fs::remove_file(&path)?; }
                // each chunk at its own offset, so one sent again (its answer was lost) writes the same bytes once
                use std::io::Seek;
                let mut o = std::fs::OpenOptions::new(); o.create(true).write(true); if first { o.truncate(true); } if secret { o.mode(0o600); }
                let mut f = o.open(&path)?; f.seek(std::io::SeekFrom::Start(off))?; f.write_all(&bytes)?; f.set_len(off + bytes.len() as u64)?; f.sync_all()
            }).await;
            match r { Ok(Ok(())) => ok(json!({})), Ok(Err(e)) => no(&format!("could not write {root}/{rel}: {e}")), Err(_) => no("could not write it") }
        }
        "home.import" => {
            let lines: Vec<String> = p["lines"].as_array().map(|a| a.iter().filter_map(|l| l.as_str().map(str::to_string)).collect()).unwrap_or_default();
            if lines.iter().any(|l| l.contains('\n') || serde_json::from_str::<Value>(l).is_err()) { return no("a line that is not one JSON event") }
            // the lines this hub holds already (a move back carries what came from here): taken once
            let fresh: Vec<String> = {
                let store = hub.store.clone();
                let h = hub.clone();
                tokio::task::spawn_blocking(move || {
                    let mut g = h.home_move.seen.lock().unwrap();
                    if g.is_none() { *g = Some(seen_hashes_from_store(&store)); }
                    let seen = g.as_mut().unwrap();
                    lines.into_iter().filter(|l| seen.insert(line_hash(l))).collect()
                }).await.unwrap_or_default()
            };
            if fresh.is_empty() { return ok(json!({"took": 0})) }
            let parsed: Vec<Value> = fresh.iter().filter_map(|l| serde_json::from_str(l).ok()).collect();
            let n = fresh.len();
            match hub.import_lines(fresh).await {
                Ok(end) => { crate::statehost::fold_quiet(hub, end - n as u64 + 1, parsed); ok(json!({"took": n})) }
                Err(e) => no(&format!("{e:#}")),
            }
        }
        "home.finish" => {
            let _guard = hub.home_move.ownership.lock().await;
            *hub.home_move.seen.lock().unwrap() = None;
            let mut ev: Vec<Value> = p["revive"].as_array().cloned().unwrap_or_default().into_iter().filter(|e| matches!(gs(e, "$"), "BotSet" | "RoomSet" | "HookSet" | "UberSet")).collect();
            let now = now_s();
            let local_epoch = current_reclaim_epoch(hub).await;
            let incoming_epoch = p["reclaimEpoch"].as_u64().unwrap_or(0);
            if incoming_epoch < local_epoch {
                return no("stale reclaim epoch: this machine has a newer ownership generation");
            }
            let replace = p["replace"] == true;
            let cleanup = match existing_uber_cleanup(hub, &ev, replace, now).await {
                Ok(c) => c,
                Err(e) => return no(&e),
            };
            if !cleanup.is_empty() {
                let mut combined = cleanup;
                combined.append(&mut ev);
                ev = combined;
            }
            ev.push(json!({"$":"SettingSet","key":"home.here","value":json!({"from":link,"at":now}).to_string(),"at":now}));
            ev.push(json!({"$":"SettingSet","key":"home.at","value":"","at":now}));
            if incoming_epoch > local_epoch {
                ev.push(json!({"$":"SettingSet","key":RECLAIM_EPOCH_KEY,"value":incoming_epoch.to_string(),"at":now}));
            }
            // APNs: the sender's key, written into apns/ above, named here
            let a = &p["apns"];
            if !gs(a, "file").is_empty() { if let Some(d) = root_dir(hub, "apns") {
                for (k, v) in [("push.apns.key", d.join(gs(a, "file")).to_string_lossy().into_owned()), ("push.apns.keyid", gs(a, "keyid").to_string()), ("push.apns.team", gs(a, "team").to_string())] {
                    if !v.is_empty() { ev.push(json!({"$":"SettingSet","key":k,"value":v,"at":now})) } } } }
            let Some(bots) = crate::bots::api::of(hub) else { return no("bots are not running") };
            let _tx = bots.tx_lock().await;
            let uid = ev.iter().find(|e| e["$"] == "UberSet").map_or("", |e| gs(e, "uid")).to_string();
            if !uid.is_empty() {
                let requested = p["leaseTerm"].as_u64().unwrap_or(0);
                let retired = hub.setting(&format!("home.retired.{uid}")).await
                    .and_then(|term| term.parse::<u64>().ok()).unwrap_or(0);
                let lease_evs = {
                    let w = bots.world_read().await;
                    let me = if w.me().is_empty() { bots.my_mid() } else { w.me() };
                    let lease = w.reg(&uid, "lease");
                    let lease: Value = serde_json::from_str(&lease).unwrap_or(Value::Null);
                    if requested <= retired || lease["term"].as_u64().unwrap_or(0) > requested {
                        return no("the move's lease term is stale");
                    }
                    if lease["term"] == requested && lease["holder"] != me {
                        return no("the move's lease term already names another holder");
                    }
                    let mut extra = Vec::new();
                    if lease["term"] != requested {
                        if w.me().is_empty() {
                            extra.push(json!({"$":"SettingSet","key":"machine.id","value":me,"at":now}));
                        }
                        extra.extend(w.ops_as(&uid, &me, now, &[crate::bots::uber::b_lease(&me, requested)]));
                    }
                    extra
                };
                ev.extend(lease_evs);
            }
            if let Err(e) = hub.commit_many(&ev).await { return no(&format!("{e:#}")) }
            drop(_tx);
            // the ring's front door (bots/front.rs): this hub owns its hooks now. When it is the front, it takes them itself; otherwise it asks the front to pass them here
            let front = hub.setting("ring.front").await.unwrap_or_default();
            let me = crate::bots::ring::base(hub).await;
            let front_link = hub.setting("ring.front.link").await.unwrap_or_default();
            let front_is_local = front_link == "here" || (front_link.is_empty()
                && (front.is_empty() || front.trim_end_matches('/') == me.trim_end_matches('/')));
            let front_peer = if front_is_local { None } else if !front_link.is_empty() { Some(front_link) } else {
                hub.far_machines().into_iter().find(|(_, _, url)| same_host(url, &front)).map(|(id, _, _)| id)
            };
            for h in p["hooks"].as_array().cloned().unwrap_or_default().iter().filter_map(|h| h.as_str()) {
                if front_is_local {
                    let _ = hub.commit(&json!({"$":"SettingSet","key":format!("ring.front.to.{h}"),"value":"","at":now})).await;
                } else if let Some(peer) = &front_peer {
                    if let Err(error) = far_move(hub, peer, "ring.front", &json!({"hook": h, "on": true})).await {
                        eprintln!("backplane: home move: could not refresh the ring front for {h}: {error}");
                    }
                }
            }
            ok(json!({}))
        }
        "home.retire" => {
            // a move that did not hold: what came here is switched off again (its lines stay)
            let ev: Vec<Value> = p["retire"].as_array().cloned().unwrap_or_default();
            let now = now_s();
            let mut ev: Vec<Value> = ev.into_iter().filter(|e| matches!(gs(e, "$"), "BotDeleted" | "RoomDeleted" | "HookSet" | "UberSet")).collect();
            ev.push(json!({"$":"SettingSet","key":"home.here","value":"","at":now}));
            let uid = gs(p, "uid");
            if let Some(term) = p["leaseTerm"].as_u64().filter(|_| !uid.is_empty()) {
                ev.push(json!({"$":"SettingSet","key":format!("home.retired.{uid}"),"value":term.to_string(),"at":now}));
            }
            match hub.commit_many(&ev).await { Ok(_) => ok(json!({})), Err(e) => no(&format!("{e:#}")) }
        }
        // the ring's record on the machine that holds the home now, for the Ring page of the one that asks
        "home.ready" => ok(ready_here(hub, p["providers"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()).await),
        // a delivery the sender held during a move (or that reached its old copy after one): made here, once (a message id already in the thread is not taken again)
        "home.deliver" => {
            let (th, msg) = (gs(p, "thread"), gs(p, "msg"));
            if hub.model().await.threads.get(th).map_or(true, |t| t.deleted) { return no("that thread is not here") }
            let seen = hub.page(th, 0, 64).await.map(|pg| pg.rows.iter().any(|r| r.id == msg)).unwrap_or(false);
            if seen { return ok(json!({"seen": true})) }
            match hub.rpc_for("thread.deliver") { Some(h) => { let r = h.call(hub, &Caller { gen: "home".into(), client: 0 }, &json!(0), "thread.deliver", p).await.into_iter().next().unwrap_or(Value::Null); if r["ok"] == true { ok(json!({})) } else { no(gs(&r, "error")) } } None => no("agents are not running") }
        }
        "home.ring" => match crate::bots::api::of(hub) { Some(b) => ok(json!({"setup": b.ring_setup_info().await})), None => no("bots are not running") },
        "home.mint" => match crate::net::start::routes() {
            Some(rt) => { let j = rt.invite(); if j["error"].is_string() { no(gs(&j, "error")) } else { ok(json!({"link": gs(&j, "link")})) } }
            None => no("no registry"),
        },
        "home.pull" => {
            // the machine that asks wants the home back: acknowledge immediately and run `begin` (which runs
            // `check` + log/disk scan + reverse `home.state` RPC) asynchronously so `home.pull` never times out
            // the caller's `/far/rpc` wait. The caller polls `home.state` for live progress or failure.
            let local_epoch = current_reclaim_epoch(hub).await;
            let incoming_epoch = p["reclaimEpoch"].as_u64().unwrap_or(0);
            if incoming_epoch < local_epoch {
                return no("stale reclaim epoch: this machine has a newer ownership generation");
            }
            if !hub.setting("home.here").await.unwrap_or_default().contains(link) && uber(hub).await.is_empty() { return no("the home is not here") }
            if hub.home_move.state.lock().unwrap().as_ref().map_or(false, |s| s["state"] == "moving") { return no("a move is running") }
            let h = hub.clone();
            let l = link.to_string();
            tokio::spawn(async move {
                if let Err(e) = begin(&h, &l).await {
                    eprintln!("backplane: home move: home.pull begin failed: {e}");
                }
            });
            ok(json!({"started": true}))
        }
        _ => no("not something this machine does"),
    }
}
fn same_host(a: &str, b: &str) -> bool {
    let h = |u: &str| u.split("://").nth(1).unwrap_or(u).split(['/', ':']).next().unwrap_or("").to_ascii_lowercase();
    !h(a).is_empty() && h(a) == h(b)
}

// ---- never losing sight of Bub during a move ----

/// The uberbot row's mood and note for the setting `home.moving` (`{to, state, why, at}`): "Moving to boat-hub" while it goes; a failed move says
/// so in the row for a while (one line, no alert), then the row is as it was. None: nothing to say.
pub fn moving_note(v: &str, now: u64) -> Option<(&'static str, String)> {
    let v: Value = serde_json::from_str(v).ok()?; let to = gs(&v, "to");
    match gs(&v, "state") {
        "moving" if gs(&v, "step") == "retrying" && !to.is_empty() => {
            let attempt = v["attempt"].as_u64().unwrap_or(0);
            let max = v["max_attempts"].as_u64().unwrap_or(5);
            if attempt > 0 {
                Some(("warn", format!("Reconnecting to {to} ({attempt}/{max})")))
            } else {
                Some(("warn", format!("Reconnecting to {to}…")))
            }
        }
        "moving" if !to.is_empty() => {
            let done = v["done"].as_u64();
            let total = v["total"].as_u64().filter(|&t| t > 0);
            if let (Some(d), Some(t)) = (done, total) {
                Some(("work", format!("Moving to {to} ({}%)", (d.min(t) * 100) / t)))
            } else {
                Some(("work", format!("Moving to {to}")))
            }
        }
        "failed" if now <= v["at"].as_u64().unwrap_or(0) + FAILED_SHOWN_S => {
            let clean = humanize_move_error(to, gs(&v, "why"));
            Some(("error", format!("Did not move to {to}: {clean}")))
        }
        _ => None,
    }
}
pub(crate) const FAILED_SHOWN_S: u64 = 600;
/// The thread a client asked for, when the home moved away and took it: `<link>~<id>` on the new home (the same id there), drawn in its place.
/// `at` the setting `home.at`; `project` the local thread's project (a project's thread never moves); `there` whether the mirror has an id.
pub fn moved_thread(at: &str, thread: &str, project: Option<&str>, there: &dyn Fn(&str) -> bool) -> Option<String> {
    if thread.is_empty() || crate::net::far::is(thread) || project.map_or(true, |p| !p.is_empty()) { return None }
    let at: Value = serde_json::from_str(at).ok()?; let link = gs(&at, "link"); if link.is_empty() { return None }
    let id = crate::net::far::id(link, thread); there(&id).then_some(id)
}

/// The move in progress: where to, and the threads it carries (the person's messages to them are held until it is over).
/// Kept in `<home>/home-held.json` from the move's start to the last held message's delivery (as net/farsend.rs keeps far-sends.json), so a hub that
/// restarts mid-move loses none of them: `recover` delivers them on the next start, to the new home when the move finished, else here.
#[derive(Clone, serde::Serialize, serde::Deserialize, Default)]
struct Moving { link: String, threads: HashSet<String>, held: Vec<Value>, #[serde(skip)] path: Option<PathBuf> }
fn held_path(home: &Path) -> PathBuf { home.join("home-held.json") }
impl Moving {
    fn save(&self) {
        let Some(p) = &self.path else { return };
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, serde_json::to_vec(self).unwrap_or_default()).is_ok() { let _ = std::fs::rename(&tmp, p); }
    }
    /// Hold `q` (once: a message id held already is not held again).
    fn hold(&mut self, q: Value) { let id = gs(&q, "msg").to_string(); if id.is_empty() || !self.held.iter().any(|h| gs(h, "msg") == id && gs(h, "thread") == gs(&q, "thread")) { self.held.push(q); self.save(); } }
}
/// The threads a move carries: every live thread of no project (the uberbot's, the bots', their routines').
async fn carried_threads(hub: &Arc<Hub>) -> HashSet<String> { hub.model().await.threads.iter().filter(|(_, t)| !t.deleted && t.project.is_empty()).map(|(k, _)| k.clone()).collect() }
async fn set_moving(hub: &Arc<Hub>, v: Value) { let _ = hub.commit(&json!({"$":"SettingSet","key":"home.moving","value":if v.is_null() { String::new() } else { v.to_string() },"at":now_s()})).await; }

/// A person's message (`turn.start` params `p`) to a local thread: Some(reply) when the home move takes it instead of this hub. During a move a
/// message to a thread that moves is held (answered ok: not dropped, not an error) and goes to the new home when the move is done, or here if it
/// failed. After a move, a message to the old copy of a moved thread goes to the new home (a client that still had it open).
pub async fn intercept(hub: &Arc<Hub>, thread: &str, p: &Value, forwarded: bool) -> Option<Result<(), String>> {
    let bound = || {
        let mut q = p.clone();
        crate::session::composer::mention::bind_forward(&mut q, forwarded);
        q
    };
    if crate::net::far::is(thread) { return None }
    let held_msg: Option<(String, String)> = {
        let mut g = hub.home_move.moving.lock().unwrap();
        if let Some(m) = g.as_mut() {
            if m.threads.contains(thread) {
                let mut q = bound();
                q["thread"] = json!(thread);
                let msg_id = if gs(&q, "msg").is_empty() {
                    let id = format!("hm{}", now_ms());
                    q["msg"] = json!(id);
                    id
                } else {
                    gs(&q, "msg").to_string()
                };
                let text = gs(&q, "text").to_string();
                m.hold(q);
                Some((msg_id, text))
            } else { None }
        } else { None }
    };
    if let Some((msg_id, text)) = held_msg {
        if !text.is_empty() {
            hub.incoming_add(thread, &msg_id, &crate::voice::mark::split(&text).0, now_s());
        }
        return Some(Ok(()));
    }
    let at: Value = serde_json::from_str(&hub.setting("home.at").await.unwrap_or_default()).ok()?;
    let link = gs(&at, "link"); if link.is_empty() { return None }
    let project = hub.model().await.threads.get(thread).map(|t| t.project.clone());
    let far = hub.far(); let there = |id: &str| far.as_ref().map_or(false, |f| f.has(id));
    let to = moved_thread(&hub.setting("home.at").await.unwrap_or_default(), thread, project.as_deref(), &there)?;
    Some(forward(&to, link, &bound()))
}
/// A delivery to a local thread (agents `deliver_k`, every way but the person's own message: another bot, a routine, a room, a webhook, mail, a
/// launched thread's report; `d` its params as `thread.deliver` takes them): Some(Ok) when a home move takes it. Held during a move of that thread,
/// sent on to the new home after one (once: the far outbox keys it by its message id, the owner takes an id once).
pub async fn hold_delivery(hub: &Arc<Hub>, thread: &str, d: &Value) -> Option<Result<(), String>> {
    if crate::net::far::is(thread) { return None }
    { let mut g = hub.home_move.moving.lock().unwrap(); if let Some(m) = g.as_mut() { if m.threads.contains(thread) { let mut q = d.clone(); crate::session::composer::mention::bind_forward(&mut q, d["machineTargets"].is_object()); q["via"] = json!("deliver"); m.hold(q); return Some(Ok(())) } } }
    let at_s = hub.setting("home.at").await.unwrap_or_default(); if at_s.is_empty() { return None }
    let at: Value = serde_json::from_str(&at_s).ok()?; let link = gs(&at, "link").to_string(); if link.is_empty() { return None }
    let project = hub.model().await.threads.get(thread).map(|t| t.project.clone());
    let far = hub.far(); let there = |id: &str| far.as_ref().map_or(false, |f| f.has(id));
    let to = moved_thread(&at_s, thread, project.as_deref(), &there)?;
    Some(deliver_there(&to, &link, d))
}
fn deliver_there(to: &str, link: &str, d: &Value) -> Result<(), String> {
    let Some(out) = crate::net::farsend::global() else { return Err("this hub cannot reach another machine".into()) };
    let mut q = d.clone();
    crate::session::composer::mention::bind_forward(&mut q, d["machineTargets"].is_object());
    q["thread"] = json!(crate::net::far::local(to)); if let Some(o) = q.as_object_mut() { o.remove("via"); }
    let msg = if gs(&q, "msg").is_empty() { format!("hd{}", now_ms()) } else { gs(&q, "msg").to_string() }; q["msg"] = json!(msg);
    out.hold_m(to, link, "home.deliver", &format!("hd:{msg}"), q, crate::net::farsend::now_ms()); Ok(())
}
/// A held message to its thread on the new home, through the far outbox (it goes when that machine answers, and shows in that thread's strip until it does).
fn forward(to: &str, link: &str, p: &Value) -> Result<(), String> {
    let Some(out) = crate::net::farsend::global() else { return Err("this hub cannot reach another machine".into()) };
    let mut q = p.clone(); q["thread"] = json!(crate::net::far::local(to));
    if gs(&q, "msg").is_empty() { q["msg"] = json!(format!("hm{}-{}", now_ms(), q.to_string().len())) }
    out.hold(to, link, q, crate::net::farsend::now_ms()); Ok(())
}
/// A move's hold on `threads` toward `link`, as `begin` sets it (the tests set it alone).
#[cfg(test)] pub(crate) fn hold_for(hub: &Arc<Hub>, link: &str, threads: &[&str]) { let m = Moving { link: link.into(), threads: threads.iter().map(|t| t.to_string()).collect(), held: vec![], path: Some(held_path(&hub.cfg.home)) }; m.save(); *hub.home_move.moving.lock().unwrap() = Some(m); }
/// The process ends mid-move (the tests' restart): what was held is only on disk.
#[cfg(test)] pub(crate) fn forget_in_memory(hub: &Arc<Hub>) { *hub.home_move.moving.lock().unwrap() = None; }
#[cfg(test)] pub(crate) fn held_now(hub: &Arc<Hub>) -> usize { hub.home_move.moving.lock().unwrap().as_ref().map_or(0, |m| m.held.len()) }
/// The end of a move: the held messages go to the new home (`moved`) or, when it failed, to this hub's own threads as they would have.
pub(crate) async fn release(hub: &Arc<Hub>, moved: bool) {
    let Some(m) = hub.home_move.moving.lock().unwrap().take() else { return };
    deliver_held(hub, m, moved).await
}
/// A hub that starts with held messages on disk and no move running (it restarted mid-move): they go now, to the new home when the move had
/// finished (`home.at` names that machine), else here.
pub async fn recover(hub: &Arc<Hub>) {
    if hub.home_move.moving.lock().unwrap().is_some() { return }
    let path = held_path(&hub.cfg.home);
    let Some(mut m) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Moving>(&b).ok()) else { return };
    m.path = Some(path);
    if hub.setting("home.switching").await.is_some_and(|link| link == m.link) {
        *hub.home_move.moving.lock().unwrap() = Some(m);
        return;
    }
    let at: Value = serde_json::from_str(&hub.setting("home.at").await.unwrap_or_default()).unwrap_or(Value::Null);
    let moved = !m.link.is_empty() && gs(&at, "link") == m.link;
    eprintln!("backplane: home move: {} held from a move cut by a restart go {}", m.held.len(), if moved { "to the new home" } else { "here" });
    deliver_held(hub, m, moved).await
}
/// Whether `thread` here has the message `msg` already (a delivery made once, whatever restarts came between).
async fn has_msg(hub: &Arc<Hub>, thread: &str, msg: &str) -> bool {
    if msg.is_empty() { return false }
    hub.page(thread, 0, 64).await.map(|pg| pg.rows.iter().any(|r| r.id == msg)).unwrap_or(false)
}
async fn deliver_held(hub: &Arc<Hub>, mut m: Moving, moved: bool) {
    let mut failed: Vec<Value> = vec![];
    while !m.held.is_empty() {
        let p = m.held[0].clone();
        let th = gs(&p, "thread").to_string();
        let to = crate::net::far::id(&m.link, &th);
        let delivered = if p["via"] == "deliver" {
            if moved {
                match deliver_there(&to, &m.link, &p) {
                    Ok(()) => true,
                    Err(e) => {
                        eprintln!("backplane: home move: a held delivery to {th} was not sent: {e}");
                        false
                    }
                }
            } else if has_msg(hub, &th, gs(&p, "msg")).await {
                true
            } else if let Some(h) = hub.rpc_for("thread.deliver") {
                let r = h.call(hub, &Caller { gen: "home".into(), client: 0 }, &json!(0), "thread.deliver", &p).await;
                if r.iter().any(|v| v["ok"] == true) {
                    true
                } else {
                    eprintln!("backplane: home move: a held delivery to {th} failed locally: {:?}", r.first());
                    false
                }
            } else {
                eprintln!("backplane: home move: a held delivery to {th} has no thread.deliver handler");
                false
            }
        } else if moved {
            match forward(&to, &m.link, &p) {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("backplane: home move: a held message to {th} was not sent: {e}");
                    false
                }
            }
        } else if has_msg(hub, &th, gs(&p, "msg")).await {
            true
        } else if let Some(h) = hub.rpc_for("turn.start") {
            let r = h.call(hub, &Caller { gen: "home".into(), client: 1 }, &json!(0), "turn.start", &p).await;
            if r.iter().any(|v| v["ok"] == true) {
                true
            } else {
                eprintln!("backplane: home move: a held message to {th} failed locally: {:?}", r.first());
                false
            }
        } else {
            eprintln!("backplane: home move: a held message to {th} has no turn.start handler");
            false
        };
        let item = m.held.remove(0);
        if delivered {
            if item["via"] != "deliver" {
                let msg_id = gs(&item, "msg");
                if !msg_id.is_empty() { hub.incoming_done(&th, msg_id); }
            }
        } else {
            failed.push(item);
        }
        if failed.is_empty() {
            m.save();
        } else {
            let mut snap = m.clone();
            snap.held = failed.iter().chain(m.held.iter()).cloned().collect();
            snap.save();
        }
    }
    if failed.is_empty() {
        if let Some(p) = &m.path { let _ = std::fs::remove_file(p); }
    } else {
        m.held = failed;
        m.save();
        eprintln!("backplane: home move: {} held message(s) remain saved after delivery failure", m.held.len());
    }
}

// ---- the readiness check (before a move; nothing here signs in, installs or costs a request to a provider) ----

/// The free disk under `dir` and the memory available, in MB (None where it cannot be read).
fn disk_mb(dir: &Path) -> Option<u64> {
    #[cfg(unix)] {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?; let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 { return None }
        Some((st.f_bavail as u64).saturating_mul(st.f_frsize as u64) >> 20)
    }
    #[cfg(not(unix))] { let _ = dir; None }
}
fn mem_mb() -> Option<u64> { std::fs::read_to_string("/proc/meminfo").ok()?.lines().find(|l| l.starts_with("MemAvailable:"))?.split_whitespace().nth(1)?.parse::<u64>().ok().map(|kb| kb / 1024) }
/// One provider's sign-in here: `yes`, `no` or `unknown` (installed, but its CLI has no status to read), and who. Claude and Codex are asked their own
/// status (`auth status`, `login status`: no turn, no usage); a connected named account (a sync account included) counts as signed in.
async fn signed_here(hub: &Arc<Hub>, cli: &crate::agents::proc::Cli, provider: &str) -> Value {
    // the manager's own snapshot (a sync account counts), the info only where there is no manager
    let live: Value = match hub.accounts.get() { Some(m) => m.snapshot(), None => hub.info_now()["accounts.live"].as_str().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null) };
    let named: Vec<String> = live["profiles"].as_array().into_iter().flatten().filter(|p| p["state"] == "connected" && p["provider"] == provider).filter_map(|p| p["label"].as_str().map(str::to_string)).collect();
    let name = if provider == "claude" { "claude" } else { crate::agents::providers::driver(provider).map_or(provider, |m| m.cli) };
    let Ok(prog) = cli.resolve(name) else { return json!({"installed": false, "signed": if named.is_empty() { "no" } else { "yes" }, "accounts": named}) };
    async fn run(p: &Path, args: &[&str]) -> Option<(i32, String, String)> {
        let mut c = crate::proc::tokio_cmd(crate::proc::Kind::Agent, p); c.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
        let o = tokio::time::timeout(std::time::Duration::from_secs(15), c.output()).await.ok()?.ok()?;
        Some((o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned()))
    }
    let (mut signed, who) = match provider {
        "claude" => run(&prog, &["auth", "status"]).await.map_or(("unknown", String::new()), |r| crate::settings::onboard::claude_signed(r.0, &r.1)),
        "codex" => (run(&prog, &["login", "status"]).await.map_or("unknown", |r| crate::settings::onboard::codex_signed(r.0, &r.1, &r.2)), String::new()),
        "antigravity" => (crate::settings::onboard::probe_agy_signed(&prog, cli.child_path().as_deref(), std::time::Duration::from_secs(15)).await, String::new()),
        _ => ("unknown", String::new()),
    };
    if !named.is_empty() { signed = "yes" }
    json!({"installed": true, "signed": signed, "who": who, "accounts": named})
}
/// The receiver's side of the check: its build, room and the sign-ins of `providers`.
pub async fn ready_here(hub: &Arc<Hub>, providers: Vec<String>) -> Value {
    let cli = crate::agents::proc::Cli::from_env(); let mut ps = serde_json::Map::new();
    for p in providers.iter().take(12) { ps.insert(p.clone(), signed_here(hub, &cli, p).await); }
    let on_probation = hub.setting("update.probation").await.unwrap_or_default() == "on";
    json!({
        "version": hub.cfg.version,
        "commit": hub.cfg.commit,
        "log_read_max": 12u32,
        "proto": {"min": 3u32, "max": 4u32},
        "on_probation": on_probation,
        "disk_mb": disk_mb(&hub.cfg.home),
        "mem_mb": mem_mb(),
        "providers": ps
    })
}
/// The providers the threads that move run on (the uberbot's, the bots', their routines'): the threads of no project.
pub fn providers_of(lines: &[String]) -> Vec<String> {
    let mut by: HashMap<String, String> = HashMap::new(); let mut gone: HashSet<String> = HashSet::new();
    for e in lines.iter().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
        match gs(&e, "$") {
            "ThreadCreated" | "ThreadForked" if gs(&e, "project").is_empty() => { by.insert(gs(&e, "id").into(), gs(&e, "provider").into()); }
            "ProviderSet" => { if let Some(p) = by.get_mut(gs(&e, "id")) { *p = gs(&e, "provider").into() } }
            "ThreadDeleted" => { gone.insert(gs(&e, "id").into()); }
            _ => {}
        }
    }
    let mut v: Vec<String> = by.into_iter().filter(|(t, _)| !gone.contains(t)).map(|(_, p)| if p.is_empty() { "claude".into() } else { p }).collect(); v.sort(); v.dedup(); v
}
/// What one provider lacks on `name` (st: the receiver's answer), in words; None when it is signed in there (or its CLI has no status to read).
fn provider_issue(name: &str, st: &Value, p: &str) -> Option<String> {
    let s = &st["providers"][p];
    let nm = crate::present::onboard::AGENTS.iter().find(|a| a.id == crate::settings::agent_versions::program(p)).map_or(p, |a| a.name);
    if s["installed"] == false && s["signed"] != "yes" { Some(format!("{nm} is not installed on {name}")) }
    else if s["signed"] == "no" { Some(format!("{nm} is not signed in on {name}")) } else { None }
}
/// Build a structured `PreflightVerdict` from a receiver's `home.ready` payload.
pub fn preflight_verdict(name: &str, st: &Value, need_mb: u64, need_providers: &[String]) -> botmove::PreflightVerdict {
    let signed_in: Vec<String> = need_providers
        .iter()
        .filter(|p| provider_issue(name, st, p).is_none())
        .cloned()
        .collect();
    let needs = botmove::PreflightNeeds {
        bid: String::new(),
        source_log_level: 11,
        source_proto_min: 3,
        source_proto_max: 4,
        required_disk_mb: need_mb,
        required_providers: need_providers.to_vec(),
    };
    let target = botmove::TargetCapabilities {
        mid: gs(st, "mid").to_string(),
        name: name.to_string(),
        online: true,
        on_probation: st["on_probation"].as_bool().unwrap_or(false),
        log_read_max: st["log_read_max"].as_u64().unwrap_or(11) as u32,
        proto_min: st["proto"]["min"].as_u64().unwrap_or(3) as u32,
        proto_max: st["proto"]["max"].as_u64().unwrap_or(4) as u32,
        free_disk_mb: st["disk_mb"].as_u64().unwrap_or(need_mb),
        signed_in_providers: signed_in,
        move_in_progress: false,
    };
    botmove::preflight_check(&needs, &target)
}

/// What stops a move to `name`, one human-readable sentence each (legacy readers), from the receiver's answer `st`.
/// Structured machine-readable codes live exclusively in `preflight_verdict(...).reasons`, NEVER in this list.
pub fn reasons(name: &str, me: (&str, &str), st: &Value, uber: &str, need_mb: u64) -> Vec<String> {
    let mut r = vec![];
    if st["log_read_max"].is_u64() {
        let v = preflight_verdict(name, st, need_mb, &[uber.to_string()]);
        for issue in &v.reasons {
            match issue.reason_code.as_str() {
                "presence.move.failed.target_probation" => r.push(format!("{name} is finishing an update: wait a moment and try again")),
                "presence.move.failed.log_too_old" => r.push(format!("{name} needs a newer version of Backplane to read this data: update it first")),
                "presence.move.failed.proto_incompatible" => r.push(format!("{name} needs a newer version of Backplane: update it first")),
                "presence.move.failed.already_moving" => r.push(format!("another move is already in progress on {name}")),
                "presence.move.failed.target_away" => r.push(format!("{name} is away: wake it up and try again")),
                "presence.move.failed.disk_full" => {} // emitted below as a sentence while verdict.reasons keeps typed bytes
                _ => r.push(format!("{name} is not ready for the move yet")),
            }
        }
    } else if gs(st, "version") != me.0 || gs(st, "commit") != me.1 {
        r.push(format!("{name} runs another build ({} {}; this one is {} {}): update it first", gs(st, "version"), gs(st, "commit"), me.0, me.1));
    }
    if let Some(why) = provider_issue(name, st, uber) { r.push(format!("{why}: the uberbot runs on it, so sign in there first")) }
    if let Some(d) = st["disk_mb"].as_u64() { if d < need_mb { r.push(format!("{name} has {d} MB of disk free; the move needs about {need_mb} MB")) } }
    if let Some(m) = st["mem_mb"].as_u64() { if m < MIN_MEM_MB { r.push(format!("{name} has {m} MB of memory free; Uberbot needs about {MIN_MEM_MB} MB")) } }
    r
}
/// The code of what `reasons` refuses for outside the verdict (the uberbot's own provider not signed in there, another build on a peer from before
/// the verdict, too little disk or memory), most telling first; None when it refuses for none of these.
pub fn legacy_reason_code(name: &str, me: (&str, &str), st: &Value, uber: &str, need_mb: u64) -> Option<&'static str> {
    use botmove::PreflightReasonCode as C;
    if !st["log_read_max"].is_u64() && (gs(st, "version") != me.0 || gs(st, "commit") != me.1) { return Some(C::ProtocolIncompatible.as_str()) }
    if provider_issue(name, st, uber).is_some() { return Some(C::ProviderMissing.as_str()) }
    if st["disk_mb"].as_u64().is_some_and(|d| d < need_mb) { return Some(C::DiskFull.as_str()) }
    if st["mem_mb"].as_u64().is_some_and(|m| m < MIN_MEM_MB) { return Some(C::LowMemory.as_str()) }
    None
}
/// What the move does not wait for: each other provider the moving bots use that `name` lacks (they run on the next provider of the fallback order there
/// until it is signed in).
pub fn warnings(name: &str, st: &Value, uber: &str, need: &[String]) -> Vec<String> {
    need.iter().filter(|p| p.as_str() != uber).filter_map(|p| provider_issue(name, st, p)).map(|w| format!("{w}: the bots on it use the next provider in the fallback order until you sign in there")).collect()
}
/// The provider the uberbot's own thread runs on now ("claude" when it names none, or there is no uberbot).
pub async fn uber_provider(hub: &Arc<Hub>) -> String {
    let th = match crate::bots::api::of(hub) { Some(b) => { let w = b.world().await; let u = w.uber_bot(); if u.is_empty() { String::new() } else { w.bot(&u).map(|x| x.thread.clone()).unwrap_or_default() } } None => String::new() };
    let p = hub.model().await.threads.get(&th).map(|t| t.provider.clone()).unwrap_or_default();
    if p.is_empty() { "claude".into() } else { p }
}
/// The memory a home's hub needs free to take it (it folds the log at about 200 MB and runs the bots' agents).
const MIN_MEM_MB: u64 = 600;
/// Structured per-link preflight results cached per-hub and published to `info["home.preflight"]`
/// so Settings → Machines immediately reflects blocked states (capabilities, auth, callback) and clears on success.
async fn publish_preflight_cache(hub: &Arc<Hub>, link: &str, entry: Value) {
    let map_json = {
        let mut g = hub.home_move.preflight.lock().unwrap();
        let m = g.get_or_insert_with(HashMap::new);
        if entry.is_null() {
            m.remove(link);
        } else {
            m.insert(link.to_string(), entry);
        }
        serde_json::to_string(m).unwrap_or_default()
    };
    hub.set_info("home.preflight", &map_json).await;
    hub.bump_views();
}

/// Immediately clears a stale cached preflight entry when a peer's `hello` reports a newer
/// build or all required move capabilities, so a resolved capability blocker disappears right
/// away while the fresh preflight handshake completes.
async fn invalidate_preflight_on_peer_hello(
    hub: &Arc<Hub>,
    link: &str,
    peer_version: &str,
    peer_commit: &str,
    hello_features: &[String],
) {
    let caps_now_ok = !hello_features.is_empty()
        && super::peerver::missing_move_capabilities(hello_features).is_empty();
    let should_clear = {
        let g = hub.home_move.preflight.lock().unwrap();
        g.as_ref().and_then(|m| m.get(link)).is_some_and(|cached| {
            let cap_stale = cached["update_required"] == true && caps_now_ok;
            let ver_changed = (!peer_version.is_empty()
                && !gs(cached, "peer_version").is_empty()
                && gs(cached, "peer_version") != peer_version)
                || (!peer_commit.is_empty()
                    && !gs(cached, "peer_commit").is_empty()
                    && gs(cached, "peer_commit") != peer_commit);
            let was_unreachable = cached["block_kind"] == "unreachable";
            cap_stale || ver_changed || was_unreachable
        })
    };
    if should_clear {
        publish_preflight_cache(hub, link, Value::Null).await;
    }
}

struct PreflightFlightGuard {
    hub: Arc<Hub>,
    link: String,
}
impl Drop for PreflightFlightGuard {
    fn drop(&mut self) {
        self.hub.home_move.preflight_in_flight.lock().unwrap().remove(&self.link);
    }
}

/// Triggers a deduplicated background `preflight` re-evaluation for `link` (no manual Recheck needed).
pub fn recheck_preflight_soon(hub: &Arc<Hub>, link: &str) {
    if crate::copy::on() || link.is_empty() {
        return;
    }
    {
        let mut g = hub.home_move.preflight_in_flight.lock().unwrap();
        if !g.insert(link.to_string()) {
            return;
        }
    }
    let h = hub.clone();
    let l = link.to_string();
    tokio::spawn(async move {
        let _guard = PreflightFlightGuard { hub: h.clone(), link: l.clone() };
        if h.mirrors().away_since(&l).is_some() {
            return;
        }
        let has_peer = h.far_machines().into_iter().any(|(id, _, _)| id == l);
        if !has_peer {
            return;
        }
        let has_cached = h
            .home_move
            .preflight
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|m| m.contains_key(&l));
        if uber(&h).await.is_empty() && !has_cached {
            return;
        }
        let _ = preflight(&h, &l).await;
    });
}

/// Called by `update::fleet` when a remote peer update completes or fails so preflight re-evaluates automatically.
pub fn on_fleet_update_finished(hub: &Arc<Hub>, link: &str) {
    if crate::copy::on() || link.is_empty() {
        return;
    }
    if hub.mirrors().away_since(link).is_none() {
        recheck_preflight_soon(hub, link);
    }
}

/// Refreshes bot-move preflight automatically for connected paired peers when Settings → Machines opens,
/// sign-in summaries change, or Enterprise sessions sync. Skips recently verified `ready: true` entries
/// to avoid redundant RPC traffic during 2 s UI polling.
pub fn refresh_preflights_soon(hub: &Arc<Hub>) {
    if crate::copy::on() {
        return;
    }
    let h = hub.clone();
    tokio::spawn(async move {
        if uber(&h).await.is_empty() {
            return;
        }
        let now = now_s();
        let peers: Vec<String> = h
            .far_machines()
            .into_iter()
            .map(|(id, _, _)| id)
            .filter(|id| h.mirrors().away_since(id).is_none())
            .collect();
        for link in peers {
            let needs_check = {
                let g = h.home_move.preflight.lock().unwrap();
                match g.as_ref().and_then(|m| m.get(&link)) {
                    None => true,
                    Some(entry) => {
                        let age = now.saturating_sub(entry["at"].as_u64().unwrap_or(0));
                        // Re-check blocked entries every 5 s while panel refreshes; ready entries every 30 s.
                        if entry["ready"] == true { age >= 30 } else { age >= 5 }
                    }
                }
            };
            if needs_check {
                recheck_preflight_soon(&h, &link);
            }
        }
    });
}

/// Evaluate a target's `home.move.preflight` raw HTTP/WS response into a structured preflight result
/// (pure helper used by both live `preflight` and unit tests).
pub fn evaluate_preflight_response(
    name: &str,
    link: &str,
    me: (&str, &str),
    code: u16,
    text: &str,
    uber: &str,
    need: &[String],
    need_mb: u64,
    source_enterprise_active: bool,
    enterprise_sync_result: Option<Result<bool, String>>,
) -> Value {
    use botmove::PreflightReasonCode as C;
    use super::peerver::{format_missing_capabilities, missing_move_capabilities, REQUIRED_MOVE_CAPABILITIES};

    let body = text.trim();
    // 1. Distinguish transport / auth / legacy-without-preflight cleanly before parsing JSON.
    if code == 0 {
        let msg = why_not(name, "the pre-flight check", 0, body);
        return json!({
            "ready": false, "link": link, "machine": name,
            "reason_code": C::TargetAway.as_str(), "label_key": botmove::catalog_key(C::TargetAway.as_str()),
            "reasons": [msg], "warnings": [], "block_kind": "unreachable",
            "update_required": false, "auth_sync_failed": false, "callback_failed": false,
            "missing_capabilities": [], "missing_labels": "", "at": now_s(),
        });
    }
    let is_missing_preflight = code == 501
        || (code == 403 && body == "not something this machine shares")
        || (code == 200 && body.contains("not something this machine does"));
    if is_missing_preflight {
        let missing: Vec<&str> = REQUIRED_MOVE_CAPABILITIES.to_vec();
        let labels = format_missing_capabilities(&missing);
        let msg = format!(
            "Update {name} first: it runs an older Backplane without required transfer support ({labels}). Moving now could strand Uberbot on {name}."
        );
        return json!({
            "ready": false, "link": link, "machine": name,
            "reason_code": C::CapabilitiesMissing.as_str(), "label_key": botmove::catalog_key(C::CapabilitiesMissing.as_str()),
            "reasons": [msg], "warnings": [], "block_kind": "capabilities",
            "update_required": true, "auth_sync_failed": false, "callback_failed": false,
            "missing_capabilities": missing, "missing_labels": labels, "at": now_s(),
        });
    }
    if code == 401 || code == 403 {
        let msg = why_not(name, "the pre-flight check", code, body);
        return json!({
            "ready": false, "link": link, "machine": name,
            "reason_code": C::NotPaired.as_str(), "label_key": botmove::catalog_key(C::NotPaired.as_str()),
            "reasons": [msg], "warnings": [], "block_kind": "auth_pair",
            "update_required": false, "auth_sync_failed": false, "callback_failed": false,
            "missing_capabilities": [], "missing_labels": "", "at": now_s(),
        });
    }
    if code != 200 {
        let msg = why_not(name, "the pre-flight check", code, body);
        return json!({
            "ready": false, "link": link, "machine": name,
            "reason_code": C::TransferFailed.as_str(), "label_key": botmove::catalog_key(C::TransferFailed.as_str()),
            "reasons": [msg], "warnings": [], "block_kind": "error",
            "update_required": false, "auth_sync_failed": false, "callback_failed": false,
            "missing_capabilities": [], "missing_labels": "", "at": now_s(),
        });
    }
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return json!({
            "ready": false, "link": link, "machine": name,
            "reason_code": C::TransferFailed.as_str(), "label_key": botmove::catalog_key(C::TransferFailed.as_str()),
            "reasons": [format!("{name} returned an unreadable pre-flight response")], "warnings": [],
            "block_kind": "error", "update_required": false, "auth_sync_failed": false, "callback_failed": false,
            "missing_capabilities": [], "missing_labels": "", "at": now_s(),
        });
    };
    if v["ok"] != true {
        let e = gs(&v, "error");
        let msg = if e.contains("not something this machine does") {
            let missing: Vec<&str> = REQUIRED_MOVE_CAPABILITIES.to_vec();
            let labels = format_missing_capabilities(&missing);
            return json!({
                "ready": false, "link": link, "machine": name,
                "reason_code": C::CapabilitiesMissing.as_str(), "label_key": botmove::catalog_key(C::CapabilitiesMissing.as_str()),
                "reasons": [format!("Update {name} first: it runs an older Backplane without required transfer support ({labels}). Moving now could strand Uberbot on {name}.")],
                "warnings": [], "block_kind": "capabilities",
                "update_required": true, "auth_sync_failed": false, "callback_failed": false,
                "missing_capabilities": missing, "missing_labels": labels, "at": now_s(),
            });
        } else {
            format!("{name} refused pre-flight check: {e}")
        };
        return json!({
            "ready": false, "link": link, "machine": name,
            "reason_code": C::TransferFailed.as_str(), "label_key": botmove::catalog_key(C::TransferFailed.as_str()),
            "reasons": [msg], "warnings": [], "block_kind": "error",
            "update_required": false, "auth_sync_failed": false, "callback_failed": false,
            "missing_capabilities": [], "missing_labels": "", "at": now_s(),
        });
    }

    // 2. Check required move capabilities (`async_home_pull`, `far_bot_turn`, `enterprise_sync`, `reclaim_epoch`).
    let mut advertised: Vec<String> = v["capabilities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect();
    for f in v["features"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if !advertised.iter().any(|a| a == f) {
            advertised.push(f.to_string());
        }
    }
    let missing = missing_move_capabilities(&advertised);
    let missing_labels = format_missing_capabilities(&missing);

    let mut all_reasons: Vec<String> = Vec::new();
    let mut primary_code: Option<String> = None;
    let mut block_kind = "";
    let mut update_required = false;
    let mut auth_sync_failed = false;
    let mut callback_failed = false;

    if !missing.is_empty() {
        update_required = true;
        block_kind = "capabilities";
        primary_code = Some(C::CapabilitiesMissing.as_str().to_string());
        all_reasons.push(format!(
            "Update {name} first: it is missing required transfer support ({missing_labels}). Moving now could strand Uberbot on {name}."
        ));
    }

    // 3. Check Enterprise session state (and auto-sync result if attempted).
    let target_ent = gs(&v, "enterprise_state");
    let target_ent_err = gs(&v, "enterprise_error");
    let mut auto_sync_attempted = false;
    if source_enterprise_active && target_ent != "active" {
        match enterprise_sync_result {
            Some(Ok(true)) => {} // auto-sync succeeded and verified active
            Some(Err(err)) => {
                auto_sync_attempted = true;
                auth_sync_failed = true;
                if primary_code.is_none() {
                    primary_code = Some(C::EnterpriseSyncFailed.as_str().to_string());
                    block_kind = "enterprise_auth";
                }
                let clean_err = humanize_move_error(name, &err);
                all_reasons.push(format!(
                    "Automatic Enterprise session sync to {name} failed ({clean_err}). Sign in on {name}; readiness updates automatically."
                ));
            }
            _ => {
                auth_sync_failed = true;
                if primary_code.is_none() {
                    primary_code = Some(C::EnterpriseSyncFailed.as_str().to_string());
                    block_kind = "enterprise_auth";
                }
                let detail = if target_ent_err.is_empty() { target_ent } else { target_ent_err };
                all_reasons.push(format!(
                    "{name} does not have an active Enterprise session ({detail}). Sync Enterprise sign-in before moving Uberbot."
                ));
            }
        }
    } else if target_ent == "revoked" {
        auto_sync_attempted = true;
        auth_sync_failed = true;
        if primary_code.is_none() {
            primary_code = Some(C::EnterpriseSyncFailed.as_str().to_string());
            block_kind = "enterprise_auth";
        }
        let detail = if target_ent_err.is_empty() { "sign-in expired or revoked" } else { target_ent_err };
        all_reasons.push(format!(
            "Enterprise sign-in on {name} is expired or revoked ({detail}). Sign in again on {name}; readiness updates automatically."
        ));
    }

    // 4. Check bidirectional callback reachability (`/far/ws` AND `/far/rpc` back to source).
    let cb = &v["callback"];
    let cb_ws_ok = cb["via_ws"] == true;
    if cb["ok"] != true || !cb_ws_ok {
        callback_failed = true;
        if primary_code.is_none() {
            primary_code = Some(C::CallbackUnreachable.as_str().to_string());
            block_kind = "callback";
        }
        if cb["ok"] != true {
            all_reasons.push(format!(
                "{name} cannot reach this computer back over the network. Check your connection so move-back and remote tools can work."
            ));
        } else {
            all_reasons.push(format!(
                "{name} does not have an active live link to this computer. Readiness updates automatically once both machines connect."
            ));
        }
    }

    // 5. Existing target readiness checks (provider sign-in, disk, memory, probation, already moving).
    let ready_st = if v["ready"].is_object() { &v["ready"] } else { &v };
    let mut ready_with_moving = ready_st.clone();
    if v["moving"] == true {
        if primary_code.is_none() {
            primary_code = Some(C::BotAlreadyMoving.as_str().to_string());
            block_kind = "moving";
        }
        all_reasons.push(format!("another move is already in progress on {name}"));
    }
    if ready_with_moving.get("mid").is_none() {
        ready_with_moving["mid"] = v["mid"].clone();
    }
    let rs = reasons(name, me, &ready_with_moving, uber, need_mb);
    let ws = warnings(name, &ready_with_moving, uber, need);
    let verdict = preflight_verdict(name, &ready_with_moving, need_mb, need);
    if primary_code.is_none() {
        primary_code = verdict
            .reasons
            .first()
            .map(|i| i.reason_code.clone())
            .or_else(|| legacy_reason_code(name, me, &ready_with_moving, uber, need_mb).map(str::to_string));
        if primary_code.as_deref() == Some(C::ProviderMissing.as_str()) && block_kind.is_empty() {
            block_kind = "provider_auth";
        }
    }
    all_reasons.extend(rs);

    let ready = all_reasons.is_empty() && verdict.ready;
    json!({
        "ready": ready,
        "link": link,
        "machine": name,
        "reasons": all_reasons,
        "warnings": ws,
        "verdict": verdict,
        "reason_code": primary_code,
        "label_key": primary_code.as_deref().map(botmove::catalog_key),
        "block_kind": block_kind,
        "update_required": update_required,
        "auth_sync_failed": auth_sync_failed,
        "auto_sync_attempted": auto_sync_attempted,
        "callback_failed": callback_failed,
        "missing_capabilities": missing,
        "missing_labels": missing_labels,
        "callback": cb,
        "enterprise_state": target_ent,
        "peer_version": gs(&v, "version"),
        "peer_commit": gs(&v, "commit"),
        "reclaim_epoch": v["reclaim_epoch"].as_u64().unwrap_or(0),
        "needs": need,
        "uber": uber,
        "checks": ready_with_moving,
        "at": now_s(),
    })
}

/// Mandatory pre-flight handshake (`home.move.preflight` over `far_move`) before any transfer commits:
/// verifies required capabilities, Enterprise/provider auth (auto-running `enterprise.sync` + verifying),
/// bidirectional `/far/ws` + `/far/rpc` callback reachability, and disk/memory readiness.
pub async fn preflight(hub: &Arc<Hub>, link: &str) -> Result<Value, String> {
    let Some((_, name, _)) = hub.far_machines().into_iter().find(|(id, _, _)| id == link) else {
        return Err("no such machine is linked".into());
    };
    let (bytes, mut need) = providers_and_bytes_fast(hub).await;
    let uber = uber_provider(hub).await;
    if !need.contains(&uber) {
        need.push(uber.clone());
        need.sort();
    }
    let need_mb = (bytes >> 20) * 3 + 512;
    let src_ent_active = matches!(
        crate::enterprise::policy::state_for(&hub.cfg.home),
        crate::enterprise::policy::PolicyState::Active(_)
    );
    let nonce = format!("pf-{}", now_ms());
    let req = json!({
        "providers": need,
        "nonce": nonce,
        "source_enterprise_active": src_ent_active,
    });
    let (code, text, _tries) = tries(
        &MOVE_BACKOFF_S,
        std::time::Duration::from_secs(1),
        || hub.far_raw_paired(link, "home.move.preflight", &req),
    )
    .await;

    // If the target supports preflight and source has an active Enterprise session while target doesn't,
    // automatically run `enterprise.sync` and verify it succeeded before committing.
    let mut ent_sync_res: Option<Result<bool, String>> = None;
    let mut final_code = code;
    let mut final_text = text;
    if final_code == 200 && src_ent_active {
        if let Ok(parsed) = serde_json::from_str::<Value>(&final_text) {
            if parsed["ok"] == true && gs(&parsed, "enterprise_state") != "active" {
                let sync_res = super::enterprise_hub::push_to_link_checked(hub, link).await;
                let synced_ok = matches!(sync_res, Ok(true));
                ent_sync_res = Some(sync_res);
                if synced_ok {
                    // Re-verify preflight on target to confirm active Enterprise session post-sync.
                    let nonce2 = format!("pf2-{}", now_ms());
                    let req2 = json!({
                        "providers": need,
                        "nonce": nonce2,
                        "source_enterprise_active": src_ent_active,
                    });
                    let (c2, t2, _) = tries(
                        &MOVE_BACKOFF_S,
                        std::time::Duration::from_secs(1),
                        || hub.far_raw_paired(link, "home.move.preflight", &req2),
                    )
                    .await;
                    if c2 == 200 {
                        final_code = c2;
                        final_text = t2;
                    }
                }
            }
        }
    }

    let result = evaluate_preflight_response(
        &name,
        link,
        (&hub.cfg.version, &hub.cfg.commit),
        final_code,
        &final_text,
        &uber,
        &need,
        need_mb,
        src_ent_active,
        ent_sync_res,
    );
    publish_preflight_cache(hub, link, result.clone()).await;
    Ok(result)
}

/// The readiness check: delegates to the full `preflight` handshake so `home.check` and `home.move.preflight`
/// enforce identical zero-strand guarantees.
pub async fn check(hub: &Arc<Hub>, link: &str) -> Result<Value, String> {
    preflight(hub, link).await
}

// ---- the sending side ----

/// Returns `v` when it represents a live move or a non-expired failed move at unix seconds `now`.
pub(crate) fn active_move(v: &Value, now: u64) -> Option<Value> {
    match gs(v, "state") {
        "moving" => Some(v.clone()),
        "failed" => {
            let at = v["at"].as_u64().unwrap_or(0);
            if now > 0 && now > at.saturating_add(FAILED_SHOWN_S) { None } else { Some(v.clone()) }
        }
        _ => None,
    }
}
/// The sending side's move job at unix seconds `now` while it runs or before a failed state expires, else null.
pub fn job_at(hub: &Arc<Hub>, now: u64) -> Value {
    hub.home_move.state.lock().unwrap().as_ref().and_then(|v| active_move(v, now)).unwrap_or(Value::Null)
}
/// The sending side's move job while it runs or after it failed (`{state, step, note}`), else null: the home object's `moving` (net/home.rs).
pub fn job(hub: &Arc<Hub>) -> Value { job_at(hub, now_s()) }
/// Dismiss a failed home move banner/state on this hub. Leaves an active `"moving"` job untouched.
pub async fn dismiss(hub: &Arc<Hub>) -> Value {
    let cleared_state = {
        let mut g = hub.home_move.state.lock().unwrap();
        if g.as_ref().is_some_and(|v| v["state"] != "moving") {
            *g = None;
            hub.home_move.warn.lock().unwrap().clear();
            true
        } else {
            false
        }
    };
    if cleared_state {
        hub.set_info("home.move", "").await;
    }
    let moving_setting = hub.setting("home.moving").await.unwrap_or_default();
    if !moving_setting.is_empty() {
        let parsed: Value = serde_json::from_str(&moving_setting).unwrap_or(Value::Null);
        if parsed["state"] != "moving" {
            set_moving(hub, Value::Null).await;
        }
    }
    json!({"home": crate::net::home::now(hub).await})
}
/// The check's warnings for the move running now (or the last one), shown with its state: what the bots there wait for (`warnings`).
async fn tell(hub: &Arc<Hub>, state: &str, step: &str, note: &str) {
    tell_full(hub, state, step, note, None, None, true).await;
}
async fn tell_detail(hub: &Arc<Hub>, state: &str, step: &str, note: &str, detail: Option<(&str, &str, bool)>) {
    tell_full(hub, state, step, note, None, detail, true).await;
}
async fn tell_progress(hub: &Arc<Hub>, step: &str, note: &str, done: usize, total: usize, log: bool) {
    tell_full(hub, "moving", step, note, Some((done, total)), None, log).await;
}
async fn tell_full(
    hub: &Arc<Hub>,
    state: &str,
    step: &str,
    note: &str,
    progress: Option<(usize, usize)>,
    detail: Option<(&str, &str, bool)>,
    log: bool,
) {
    let mut v = json!({"state": state, "step": step, "note": note, "warnings": hub.home_move.warn.lock().unwrap().clone(), "at": now_s()});
    if let Some((done, total)) = progress {
        if total > 0 {
            v["done"] = json!(done);
            v["total"] = json!(total);
        }
    }
    if let Some((link, target, replace_needed)) = detail {
        v["link"] = json!(link);
        v["to"] = json!(target);
        if replace_needed {
            v["replace_needed"] = json!(true);
        }
    } else if state == "moving" || state == "failed" {
        // Keep target machine link/name across step, progress, and mid-transfer failure updates
        // so failure rows name the target machine and offer `Retry move`.
        let prev = hub.home_move.state.lock().unwrap().clone();
        if let Some(p) = prev {
            if !gs(&p, "link").is_empty() { v["link"] = json!(gs(&p, "link")); }
            if !gs(&p, "to").is_empty() { v["to"] = json!(gs(&p, "to")); }
        }
    }
    *hub.home_move.state.lock().unwrap() = Some(v.clone());
    hub.set_info("home.move", &v.to_string()).await;
    hub.bump_views();
    if log {
        eprintln!("backplane: home move: {state} {step} {note}");
    }
}
/// Why machine `name` gave no answer to `what` (the check, the move), from the code and body of its reply, by the rule Sign in there uses
/// (settings/accounts_there.rs `answer`): only a hub from before this needs the update: it answers 501, the generic far path's 403 "not something this
/// machine shares" (it has no home.*), or its own "not something this machine does" (home.* without this request). Any other 403 or a 401 is access.
pub fn why_not(name: &str, what: &str, code: u16, body: &str) -> String {
    let body = body.trim();
    match code {
        0 => format!("{name} is away: the link is down"),
        501 => format!("{name} runs a Backplane without {what}: update it first"),
        403 if body == "not something this machine shares" => format!("{name} runs a Backplane without {what}: update it first"),
        403 if body.contains("copied log") => format!("{name} refused {what}: it runs on a copy of a log and takes no requests"),
        403 => format!("{name} refused {what}: it does not count this computer as yours (check Settings, Machines on it)"),
        401 => format!("{name} refused {what}: it did not take this computer's signature (pair them again in Settings, Machines)"),
        200 if body.contains("not something this machine does") => format!("{name} runs a Backplane without {what}: update it first"),
        _ => format!("{name} did not answer {what}: {code} {}", body.chars().take(160).collect::<String>()),
    }
}
/// `far`, with a refusal said as `why_not` says it.
async fn ask(hub: &Arc<Hub>, link: &str, name: &str, what: &str, m: &str, p: &Value) -> Result<Value, String> {
    let (code, text) = hub.far_raw(link, m, p).await;
    if code == 200 { if let Ok(v) = serde_json::from_str::<Value>(&text) { if v["ok"] == true { return Ok(v) } let e = gs(&v, "error").to_string(); return Err(if e.contains("not something this machine does") { why_not(name, what, 200, &e) } else { format!("{m}: {e}") }) } }
    Err(why_not(name, what, code, &text))
}
/// The waits between the tries of one of the move's calls (code 0: no answer, or 5xx): five tries in all.
pub const MOVE_BACKOFF_S: [u64; 4] = [1, 2, 4, 8];
/// Tries `call` until it is answered (anything but code 0 or 5xx), waiting `waits` between tries; the last answer when none was.
pub async fn tries<F, Fu>(waits: &[u64], unit: std::time::Duration, mut call: F) -> (u16, String, usize) where F: FnMut() -> Fu, Fu: std::future::Future<Output = (u16, String)> {
    let mut n = 0;
    loop {
        let (code, text) = call().await; n += 1;
        if !(code == 0 || (code >= 500 && code != 501)) || n > waits.len() { return (code, text, n) }
        tokio::time::sleep(unit * waits[n - 1] as u32).await;
    }
}
/// One of the move's own calls (each idempotent on the receiver: a chunk taken again is taken once): sent to the paired machine whatever another
/// caller's last answer marked it (away), tried again on no answer or a 5xx, and logged with its size and time so a failure says which.
/// While a move is active, transient away-flaps surface a visible `retrying` state (attempt N/5) distinct from normal progress and failure.
async fn far_move(hub: &Arc<Hub>, link: &str, m: &str, p: &Value) -> Result<Value, String> {
    let size = p.to_string().len();
    let t0 = std::time::Instant::now();
    let max_tries = MOVE_BACKOFF_S.len() + 1;
    let prev_state = hub.home_move.state.lock().unwrap().clone();
    let mut n = 0usize;
    let (code, text) = loop {
        let (c, t) = hub.far_raw_paired(link, m, p).await;
        n += 1;
        if !(c == 0 || (c >= 500 && c != 501)) || n > MOVE_BACKOFF_S.len() {
            break (c, t);
        }
        let cur_state = hub.home_move.state.lock().unwrap().clone();
        if let Some(prev) = cur_state.as_ref().filter(|s| s["state"] == "moving") {
            let mut retrying = prev.clone();
            let prev_step = gs(prev, "step").to_string();
            let prev_note = gs(prev, "note").to_string();
            if !prev_step.is_empty() && prev_step != "retrying" {
                retrying["prev_step"] = json!(prev_step);
            }
            if !prev_note.is_empty() && retrying.get("prev_note").is_none() {
                retrying["prev_note"] = json!(prev_note);
            }
            retrying["state"] = json!("moving");
            retrying["step"] = json!("retrying");
            retrying["retrying"] = json!(true);
            retrying["attempt"] = json!(n + 1);
            retrying["max_attempts"] = json!(max_tries);
            retrying["at"] = json!(now_s());
            *hub.home_move.state.lock().unwrap() = Some(retrying.clone());
            hub.set_info("home.move", &retrying.to_string()).await;
            hub.bump_views();
            let to_name = gs(&retrying, "to").to_string();
            if !to_name.is_empty() {
                set_moving(hub, json!({"to": to_name, "state": "moving", "step": "retrying", "attempt": n + 1, "max_attempts": max_tries, "at": now_s()})).await;
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(MOVE_BACKOFF_S[n - 1])).await;
    };
    if n > 1 && code == 200 {
        // Restore prior moving step & progress note so the warning badge clears immediately once the link recovers.
        if let Some(mut restored) = prev_state {
            if restored["state"] == "moving" {
                if let Some(o) = restored.as_object_mut() {
                    o.remove("retrying");
                    o.remove("attempt");
                    o.remove("max_attempts");
                    o.remove("prev_step");
                    o.remove("prev_note");
                }
                restored["at"] = json!(now_s());
                *hub.home_move.state.lock().unwrap() = Some(restored.clone());
                hub.set_info("home.move", &restored.to_string()).await;
                hub.bump_views();
            }
        }
    }
    eprintln!("backplane: home move: {m} {size} B: {code} in {} ms{}", t0.elapsed().as_millis(), if n > 1 { format!(" after {n} tries") } else { String::new() });
    if code == 0 { return Err(format!("that machine is away: {m} of {size} bytes had no answer after {n} tries")) }
    if code != 200 {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            if let Some(err) = v["error"].as_str().filter(|s| !s.is_empty()) {
                return Err(err.to_string());
            }
        }
        return Err(format!("{m}: {code} {}", text.chars().take(160).collect::<String>()));
    }
    let v: Value = serde_json::from_str(&text).map_err(|_| format!("{m}: not JSON"))?;
    if v["ok"] == true { Ok(v) } else { Err(format!("{m}: {}", gs(&v, "error"))) }
}
async fn far(hub: &Arc<Hub>, link: &str, m: &str, p: &Value) -> Result<Value, String> {
    let (code, text) = hub.far_raw(link, m, p).await;
    if code == 0 { return Err("that machine is away".into()) }
    if code != 200 { return Err(format!("{m}: {code} {}", text.chars().take(160).collect::<String>())) }
    let v: Value = serde_json::from_str(&text).map_err(|_| format!("{m}: not JSON"))?;
    if v["ok"] == true { Ok(v) } else { Err(format!("{m}: {}", gs(&v, "error"))) }
}
/// Every file under `dir`, relative to it (no links followed). When `skip_git` is true, `.git` directories are skipped:
/// bot workspaces are `git init`'d locally for turn snapshots and accumulate thousands of unpacked loose objects that are not needed on the target.
fn walk(dir: &Path, rel: &str, skip_git: bool, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir.join(rel)) else { return };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        if skip_git && name == ".git" && ft.is_dir() { continue }
        let r = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        if ft.is_dir() { walk(dir, &r, skip_git, out) } else if ft.is_file() { out.push(r) }
    }
}
async fn send_file(hub: &Arc<Hub>, link: &str, root: &str, rel: &str, path: &Path) -> Result<(), String> {
    use base64::Engine as _;
    let bytes = std::fs::read(path).map_err(|e| format!("{rel}: {e}"))?;
    let mut off = 0usize;
    loop {
        let end = (off + CHUNK).min(bytes.len());
        far_move(hub, link, "home.file", &json!({"root": root, "rel": rel, "off": off, "b64": base64::engine::general_purpose::STANDARD.encode(&bytes[off..end])})).await?;
        off = end; if off >= bytes.len() { return Ok(()) }
    }
}
/// Maximum concurrent `home.file` uploads during a home move (works with any peer build).
const FILE_CONCURRENCY: usize = 16;
/// Minimum interval between intermediate progress broadcasts so tight loops do not flood WS frames.
const PROGRESS_TICK: std::time::Duration = std::time::Duration::from_millis(250);

async fn send_files_concurrent(hub: &Arc<Hub>, link: &str, items: Vec<(&'static str, String, PathBuf)>) -> Result<(), String> {
    let total = items.len();
    if total == 0 {
        tell_progress(hub, "files", "0 / 0 files", 0, 0, true).await;
        return Ok(());
    }
    tell_progress(hub, "files", &format!("0 / {total} files"), 0, total, true).await;
    let mut iter = items.into_iter();
    let mut set: tokio::task::JoinSet<Result<(), String>> = tokio::task::JoinSet::new();
    let mut done = 0usize;
    let mut last_tick = std::time::Instant::now();
    for _ in 0..FILE_CONCURRENCY {
        let Some((root, rel, path)) = iter.next() else { break };
        let h = hub.clone(); let l = link.to_string();
        set.spawn(async move { send_file(&h, &l, root, &rel, &path).await });
    }
    while let Some(res) = set.join_next().await {
        match res {
            Ok(Ok(())) => {
                done += 1;
                if done == total || last_tick.elapsed() >= PROGRESS_TICK {
                    last_tick = std::time::Instant::now();
                    tell_progress(hub, "files", &format!("{done} / {total} files"), done, total, done == total).await;
                }
                if let Some((root, rel, path)) = iter.next() {
                    let h = hub.clone(); let l = link.to_string();
                    set.spawn(async move { send_file(&h, &l, root, &rel, &path).await });
                }
            }
            Ok(Err(e)) => { set.abort_all(); return Err(e); }
            Err(e) => { set.abort_all(); return Err(format!("home.file task failed: {e}")); }
        }
    }
    Ok(())
}
async fn send_lines(hub: &Arc<Hub>, link: &str, lines: &[String]) -> Result<usize, String> {
    send_lines_progress(hub, link, lines, None).await
}
async fn send_lines_progress(hub: &Arc<Hub>, link: &str, lines: &[String], progress: Option<(usize, usize)>) -> Result<usize, String> {
    let (mut i, mut took) = (0usize, 0usize);
    let mut last_tick = std::time::Instant::now();
    while i < lines.len() {
        let (mut j, mut size) = (i, 0usize);
        while j < lines.len() {
            let next = serde_json::to_string(&lines[j]).map_err(|e| e.to_string())?.len() + 1;
            if j > i && size + next >= CHUNK { break }
            size += next;
            j += 1;
        }
        let v = far_move(hub, link, "home.import", &json!({"lines": &lines[i..j]})).await?;
        took += v["took"].as_u64().unwrap_or(0) as usize; i = j;
        if let Some((base, total)) = progress {
            let done = (base + i).min(total);
            if done == total || last_tick.elapsed() >= PROGRESS_TICK {
                last_tick = std::time::Instant::now();
                tell_progress(hub, "log", &format!("{done} / {total} events"), done, total, done == total).await;
            }
        }
    }
    Ok(took)
}

/// The whole move of the home from this hub to `link`. Err with what went wrong; a failure after the sender retired is undone.
pub async fn move_to(hub: &Arc<Hub>, link: &str) -> Result<Value, String> { move_to_with(hub, link, false).await }
/// Like `move_to`, with an explicit `replace` flag to replace even an active/used Uberbot on `link`.
/// Enforces server-side `preflight` before any data moves.
pub async fn move_to_with(hub: &Arc<Hub>, link: &str, replace: bool) -> Result<Value, String> {
    move_to_inner(hub, link, replace, false).await
}
async fn move_to_inner(hub: &Arc<Hub>, link: &str, replace: bool, preflight_done: bool) -> Result<Value, String> {
    let Some((_, name, url)) = hub.far_machines().into_iter().find(|(id, _, _)| id == link) else { return Err("no such machine is linked".into()) };
    if !preflight_done {
        let c = match preflight(hub, link).await {
            Ok(c) => c,
            Err(e) => {
                tell_detail(hub, "failed", "checking", &e, Some((link, &name, false))).await;
                return Err(e);
            }
        };
        if c["ready"] != true {
            let why = c["reasons"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("; ");
            tell_detail(hub, "failed", "checking", &why, Some((link, &name, false))).await;
            return Err(why);
        }
    }
    tell_detail(hub, "moving", "checking", &name, Some((link, &name, false))).await;
    let st = match far_move(hub, link, "home.state", &json!({})).await { Ok(v) => v, Err(e) => { tell_detail(hub, "failed", "checking", &e, Some((link, &name, false))).await; return Err(e) } };
    let bots = crate::bots::api::of(hub).ok_or("bots are not running")?;
    let (uber_here, uid) = { let w = bots.world().await; (w.uber_bot(), w.uid()) };
    if uber_here.is_empty() { tell_detail(hub, "failed", "checking", "Uberbot does not run on this computer", Some((link, &name, false))).await; return Err("Uberbot does not run on this computer".into()) }
    if let Some(why) = target_uber_error(&name, &st, replace) {
        let replace_needed = !replace && st.get("uber_empty").is_some();
        tell_detail(hub, "failed", "checking", &why, Some((link, &name, replace_needed))).await;
        return Err(why);
    }
    if !gs(&st, "uber").is_empty() {
        eprintln!("backplane: home move: replacing {} uberbot {} on {name}", if replace { "existing" } else { "untouched default" }, gs(&st, "uber"));
    }
    // a rehearsal (test/e2e/homemove/everywhere.py) holds the copy open a moment, so a message can be sent mid-move
    if let Some(ms) = std::env::var("BACKPLANE_MOVE_PAUSE_MS").ok().and_then(|v| v.parse::<u64>().ok()) { tokio::time::sleep(std::time::Duration::from_millis(ms.min(30_000))).await; }
    let home = hub.cfg.home.clone();
    // the log as it is now
    let n0 = hub.store.len();
    let (c, ops) = {
        let store = hub.store.clone();
        let uid_s = uid.clone();
        tokio::task::spawn_blocking(move || carry_from_store(&store, 0, n0, &uid_s, now_s())).await.map_err(|_| "carry".to_string())??
    };
    let step = |s: &'static str| s;
    let r: Result<(), String> = async {
        tell(hub, "moving", step("devices"), "").await;
        let ds: Vec<Value> = std::fs::read_to_string(home.join("devices-v1.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["devices"].as_array().cloned()).unwrap_or_default();
        far_move(hub, link, "home.adopt", &json!({"devices": ds})).await?;
        tell(hub, "moving", step("vault"), "").await;
        let target_mid = gs(&st, "mid");
        let cur_term = { bots.world().await.lease().1 };
        let peer_sec = crate::net::botnet::peer_secret(&home, link);
        if let Ok(items) = crate::settings::vault::read_other(&home) {
            let total = items.len();
            if total > 0 {
                tell_progress(hub, "vault", &format!("0 / {total} secrets"), 0, total, false).await;
            }
            for (idx, (nm, purpose, value)) in items.into_iter().enumerate() {
                if !peer_sec.is_empty() && !target_mid.is_empty() && !uid.is_empty() {
                    let key = custody::derive_sealing_key(peer_sec.as_bytes(), target_mid);
                    let env = custody::seal_secret_random(&key, &uid, cur_term, &nm, value.as_bytes())
                        .map_err(|e| format!("seal secret {nm}: {e:?}"))?;
                    far_move(hub, link, "home.secret", &json!({"name": nm, "purpose": purpose, "sealed": env})).await?;
                } else {
                    far_move(hub, link, "home.secret", &json!({"name": nm, "purpose": purpose, "value": value})).await?;
                }
                let done = idx + 1;
                tell_progress(hub, "vault", &format!("{done} / {total} secrets"), done, total, false).await;
            }
        }
        // the sync accounts arrive whole: their registry entries with their tokens (the vault entries above are only the tokens; a renewal made since is in this one)
        tell(hub, "moving", step("accounts"), "").await;
        crate::settings::accounts_sync::push_to(hub, link).await?;
        // Best-effort Enterprise session refresh on the target (no-op if unenrolled or target predates `enterprise.sync`).
        crate::net::enterprise_hub::push_to_link(hub, link).await;
        let bots_dir = crate::bots::relocate::root(&home);
        let mut all_files: Vec<(&'static str, String, PathBuf)> = Vec::new();
        for b in &c.bots {
            let mut fs = vec![];
            walk(&bots_dir, b, true, &mut fs);
            for f in fs { let p = bots_dir.join(&f); all_files.push(("bots", f, p)); }
        }
        let mut fs = vec![]; for d in ["mail", "ring"] { walk(&home, d, false, &mut fs); }
        for h in &c.hooks { for f in [format!("secrets/hooks/{h}"), format!("secrets/hooks/{h}.token")] { if home.join(&f).is_file() { fs.push(f) } } }
        if home.join("secrets/ring.key").is_file() { fs.push("secrets/ring.key".into()) }
        let mut imgs = vec![]; walk(&home, "message-images", false, &mut imgs);
        fs.extend(imgs.into_iter().filter(|f| f.rsplit('/').next().and_then(|n| n.split('.').next()).map_or(false, |s| c.hashes.contains(&s.to_ascii_lowercase()))));
        for f in fs { let p = home.join(&f); all_files.push(("home", f, p)); }
        send_files_concurrent(hub, link, all_files).await?;
        let total_lines = c.lines.len() + ops.len();
        tell_progress(hub, "log", &format!("0 / {total_lines} events"), 0, total_lines, true).await;
        if !uid.is_empty() && !c.lines.is_empty() {
            let mut h = String::new();
            for l in &c.lines { h = botmove::chain_hash(&h, l); }
            let delta = botmove::JournalDelta {
                bid: uid.clone(),
                from_seq: 0,
                prev_hash: String::new(),
                lines: c.lines.clone(),
                end_seq: c.lines.len() as u64,
                end_hash: h,
            };
            // Best-effort warm staging on targets that support `bot.stage.delta`; falls back cleanly on older builds.
            let _ = far(hub, link, "bot.stage.delta", &serde_json::to_value(&delta).unwrap_or(Value::Null)).await;
        }
        send_lines_progress(hub, link, &c.lines, Some((0, total_lines))).await?;
        send_lines_progress(hub, link, &ops, Some((c.lines.len(), total_lines))).await?;
        Ok(())
    }.await;
    if let Err(e) = r { tell(hub, "failed", "copying", &e).await; return Err(e) }
    // one owner: the receiver holds it all; this hub lets go now, and what was written meanwhile follows
    tell(hub, "moving", "switching", "").await;
    let lease_term = {
        let w = bots.world().await;
        if w.uid() != uid || !w.holder_me() { return Err("the home changed during the move".into()) }
        let term = w.lease().1.checked_add(1).ok_or("the home lease cannot be advanced")?;
        let mut retire = c.retire.clone();
        retire.push(json!({"$":"SettingSet","key":"home.switching","value":link,"at":now_s()}));
        hub.commit_many(&retire).await.map_err(|e| format!("{e:#}"))?;
        term
    };
    for h in &c.hooks { crate::bots::hooks::forget(&home, h); }
    let n1 = hub.store.len();
    let later = hub.store.range(n0, n1).unwrap_or_default();
    let late = carry(&later, now_s());
    let extra: Vec<String> = late.lines.into_iter().filter(|l| not_retire(l, &c.retire)).collect();
    let apns = apns_of(hub).await;
    let fin: Result<(), String> = async {
        if let Some((file, path)) = apns.as_ref().map(|a| (gs(a, "file").to_string(), PathBuf::from(gs(a, "path")))) { if path.is_file() { send_file(hub, link, "apns", &file, &path).await?; } }
        send_lines(hub, link, &extra).await?;
        send_lines(hub, link, &uber_lines(&later, &uid)).await?;
        let cur_epoch = current_reclaim_epoch(hub).await;
        far_move(hub, link, "home.finish", &json!({"revive": c.revive, "leaseTerm":lease_term, "reclaimEpoch": cur_epoch, "hooks": c.hooks, "apns": apns.clone().unwrap_or(Value::Null), "replace": replace})).await?;
        Ok(())
    }.await;
    let at = json!({"link": link, "mid": gs(&st, "mid"), "name": name, "url": url, "at": now_s()}).to_string();
    let verified = match fin { Ok(()) => verify(hub, link, &c).await, Err(e) => Err(e) };
    if let Err(e) = verified {
        // undo: this hub takes the home back as it was, the receiver lets go
        tell(hub, "moving", "undoing", &e).await;
        if let Err(undo) = far_move(hub, link, "home.retire", &json!({"retire": c.retire,"uid":uid,"leaseTerm":lease_term})).await {
            let why = format!("{e}; could not confirm that {name} retired: {undo}");
            tell(hub, "failed", "switching", &why).await;
            return Err(why);
        }
        let w = bots.world().await;
        let mut restore = c.revive.clone();
        let term = lease_term.checked_add(1).ok_or("the home lease cannot be restored")?;
        restore.extend(w.ops_with(&uid, now_s(), &[crate::bots::uber::b_lease(&w.me(), term)]));
        restore.push(json!({"$":"SettingSet","key":"home.switching","value":"","at":now_s()}));
        hub.commit_many(&restore).await.map_err(|e| format!("{e:#}"))?;
        tell(hub, "failed", "undone", &format!("{e}; Uberbot stayed on this computer")).await;
        return Err(e)
    }
    hub.commit_many(&[
        json!({"$":"SettingSet","key":"home.at","value":at,"at":now_s()}),
        json!({"$":"SettingSet","key":"home.here","value":"","at":now_s()}),
        json!({"$":"SettingSet","key":"home.switching","value":"","at":now_s()}),
    ]).await.map_err(|e| format!("{e:#}"))?;
    publish_offer(hub).await;
    tell(hub, "done", "moved", &name).await;
    Ok(json!({"to": name, "events": c.lines.len() + extra.len(), "bots": c.bots.len(), "rooms": c.rooms.len(), "hooks": c.hooks.len()}))
}
/// APNs of this hub, to carry: `{file, path, keyid, team}`, None when it has none.
async fn apns_of(hub: &Arc<Hub>) -> Option<Value> {
    let (k, id, team) = (hub.setting("push.apns.key").await.unwrap_or_default(), hub.setting("push.apns.keyid").await.unwrap_or_default(), hub.setting("push.apns.team").await.unwrap_or_default());
    let (k, id, team) = if k.is_empty() || id.is_empty() {
        let e = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/backplane/apns.env")).and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let g = |n: &str| e.lines().find_map(|l| l.trim().trim_start_matches("export ").strip_prefix(&format!("{n}="))).unwrap_or("").trim_matches('"').to_string();
        let id = if id.is_empty() { g("BACKPLANE_APNS_KEY_ID") } else { id };
        (if k.is_empty() { g("BACKPLANE_APNS_PRIVATE_KEY_PATH") } else { k }, id, if team.is_empty() { g("BACKPLANE_APNS_TEAM_ID") } else { team })
    } else { (k, id, team) };
    let k = if k.is_empty() && !id.is_empty() { std::env::var_os("HOME").map(|h| PathBuf::from(h).join(format!(".config/backplane/apns/AuthKey_{id}.p8")).to_string_lossy().into_owned()).unwrap_or_default() } else { k };
    if k.is_empty() || id.is_empty() || team.is_empty() { return None }
    let file = Path::new(&k).file_name()?.to_string_lossy().into_owned();
    Some(json!({"file": file, "path": k, "keyid": id, "team": team}))
}
/// The move holds when the receiver has the uberbot, and this hub sees it there (its mirror has the uberbot's bot).
async fn verify(hub: &Arc<Hub>, link: &str, c: &Carry) -> Result<(), String> {
    for _ in 0..60 {
        if let Ok(st) = far_move(hub, link, "home.state", &json!({})).await {
            if gs(&st, "uber") == c.uber && (c.uber.is_empty() || hub.mirrors().has_bot(link, &c.uber)) { return Ok(()) }
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    Err("the other machine did not show the uberbot within two minutes".into())
}

/// The ring's record from the machine that holds the home (`home.at`), marked as being there; None when the home is here or that machine is away.
pub async fn ring_elsewhere(hub: &Arc<Hub>) -> Option<Value> {
    let at: Value = serde_json::from_str(&hub.setting("home.at").await.unwrap_or_default()).ok()?;
    let link = gs(&at, "link"); if link.is_empty() { return None }
    let v = far(hub, link, "home.ring", &json!({})).await.ok()?;
    let mut s = v["setup"].clone();
    if gs(&s, "hook").is_empty() || gs(&s, "url").is_empty() { return None }
    s["home"] = json!({"url": gs(&s, "url"), "machine": gs(&at, "name")});
    Some(s)
}
/// The offer the clients take (docs/PHONE-DATA.md `hub.offer`): the holder of the home, when it is another machine.
pub fn offer_of(at: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(at) else { return String::new() };
    if gs(&v, "url").is_empty() { return String::new() }
    json!({"id": format!("home-{}", v["at"].as_u64().unwrap_or(0)), "name": gs(&v, "name"), "url": public_url(gs(&v, "url")), "why": "home", "credential": "same"}).to_string()
}
/// A phone reaches a hub served by `tailscale serve` at its https address; the link table may name its plain port.
pub fn public_url(u: &str) -> String {
    let u = u.trim_end_matches('/');
    if let Some(rest) = u.strip_prefix("http://") { if let Some((host, port)) = rest.split_once(':') { if host.ends_with(".ts.net") && port.chars().all(|c| c.is_ascii_digit()) { return format!("https://{host}") } } }
    u.to_string()
}
pub async fn publish_offer(hub: &Arc<Hub>) { let at = hub.setting("home.at").await.unwrap_or_default(); hub.set_info("hub.offer", &offer_of(&at)).await; }

/// A move from this hub to `l`, checked first (a move that would leave Bub where it cannot answer is refused before anything is copied, and says why),
/// then run in the background with the person's messages to the moving threads held.
pub async fn begin(hub: &Arc<Hub>, l: &str) -> Result<(), String> { begin_with(hub, l, false).await }
/// Like `begin`, with an explicit `replace` flag to replace an active/used Uberbot on `l`.
pub async fn begin_with(hub: &Arc<Hub>, l: &str, replace: bool) -> Result<(), String> {
    if hub.setting("home.switching").await.is_some_and(|link| !link.is_empty()) {
        return Err("a previous home move is awaiting confirmation".into());
    }
    let l = l.to_string();
    let c = match check(hub, &l).await { Ok(c) => c, Err(e) => { tell(hub, "failed", "checking", &e).await; return Err(e) } };
    let name = gs(&c, "machine").to_string();
    *hub.home_move.warn.lock().unwrap() = c["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    if c["ready"] != true {
        let why = c["reasons"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("; ");
        let rc = c["reason_code"].as_str().unwrap_or(botmove::PreflightReasonCode::TransferFailed.as_str());
        let lk = botmove::catalog_key(rc);
        tell_detail(hub, "failed", "checking", &why, Some((&l, &name, false))).await;
        // (the uberbot's own agent by its name, for the line that says where to sign in)
        let provider = crate::present::onboard::AGENTS.iter().find(|a| a.id == gs(&c, "uber")).map_or("", |a| a.name);
        set_moving(hub, json!({"to": name, "state": "failed", "why": why, "reason_code": rc, "label_key": lk, "provider": provider, "verdict": c["verdict"], "at": now_s()})).await;
        return Err(why);
    }
    let threads = carried_threads(hub).await;
    { let m = Moving { link: l.clone(), threads, held: vec![], path: Some(held_path(&hub.cfg.home)) }; m.save(); *hub.home_move.moving.lock().unwrap() = Some(m); }
    set_moving(hub, json!({"to": name, "state": "moving", "at": now_s()})).await;
    let h = hub.clone(); tokio::spawn(async move {
        let r = move_to_inner(&h, &l, replace, true).await;
        match &r {
            Ok(_) => set_moving(&h, Value::Null).await,
            Err(e) => {
                let rc = if e.contains("away") || e.contains("link is down") {
                    botmove::PreflightReasonCode::TargetAway.as_str()
                } else {
                    botmove::PreflightReasonCode::TransferFailed.as_str()
                };
                set_moving(&h, json!({"to": name, "state": "failed", "why": e, "reason_code": rc, "label_key": botmove::catalog_key(rc), "at": now_s()})).await;
            }
        }
        if r.is_ok() || !uber(&h).await.is_empty() { release(&h, r.is_ok()).await; }
    });
    Ok(())
}
/// One press: `to` a linked machine (its link id or name) moves the home there; "back" asks the machine that holds it to move it here.
pub async fn start(hub: &Arc<Hub>, to: &str) -> Result<Value, String> { start_with(hub, to, false).await }
/// Like `start`, with an explicit `replace` flag to replace an active/used Uberbot on the target machine.
pub async fn start_with(hub: &Arc<Hub>, to: &str, replace: bool) -> Result<Value, String> {
    if hub.setting("home.switching").await.is_some_and(|link| !link.is_empty()) {
        return Err("a previous home move is awaiting confirmation".into());
    }
    if hub.home_move.state.lock().unwrap().as_ref().map_or(false, |s| s["state"] == "moving") { return Err("a move is running".into()) }
    if to == "back" {
        let at: Value = serde_json::from_str(&hub.setting("home.at").await.unwrap_or_default()).unwrap_or(Value::Null);
        // already here: nothing to do and nothing failed (a press that arrives late, or twice)
        let l = gs(&at, "link").to_string(); if l.is_empty() { return Ok(already_here()) }
        let me = crate::net::botnet::name().await;
        let cur_epoch = current_reclaim_epoch(hub).await;
        if let Err(e) = far_move(hub, &l, "home.pull", &json!({"reclaimEpoch": cur_epoch})).await {
            let rc = if e.contains("away") || e.contains("link is down") {
                botmove::PreflightReasonCode::TargetAway.as_str()
            } else {
                botmove::PreflightReasonCode::TransferFailed.as_str()
            };
            tell(hub, "failed", "back", &e).await;
            set_moving(hub, json!({"to": me, "state": "failed", "why": e, "reason_code": rc, "label_key": botmove::catalog_key(rc), "at": now_s()})).await;
            return Err(e);
        }
        tell(hub, "moving", "back", gs(&at, "name")).await;
        // this hub's own row of the uberbot (a far row until the move is done) says it is coming here, until it is here or the other machine says the move failed
        set_moving(hub, json!({"to": me, "state": "moving", "step": "back", "at": now_s()})).await;
        let (h, l2) = (hub.clone(), l.clone()); tokio::spawn(async move {
            for _ in 0..900 {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                if !uber(&h).await.is_empty() { set_moving(&h, Value::Null).await; tell(&h, "done", "moved", "this machine").await; return }
                if let Ok(st) = far_move(&h, &l2, "home.state", &json!({})).await {
                    let mv = &st["move"];
                    if mv["state"] == "failed" {
                        let rc = mv["reason_code"].as_str().unwrap_or(botmove::PreflightReasonCode::TransferFailed.as_str());
                        set_moving(&h, json!({"to": me, "state": "failed", "why": gs(mv, "note"), "reason_code": rc, "label_key": botmove::catalog_key(rc), "at": now_s()})).await;
                        tell(&h, "failed", "back", gs(mv, "note")).await;
                        return;
                    }
                    if mv["state"] == "moving" {
                        let step = gs(mv, "step");
                        let note = gs(mv, "note");
                        let done = mv["done"].as_u64().unwrap_or(0) as usize;
                        let total = mv["total"].as_u64().unwrap_or(0) as usize;
                        if total > 0 {
                            tell_progress(&h, if step.is_empty() { "back" } else { step }, note, done, total, false).await;
                        } else if !step.is_empty() {
                            tell(&h, "moving", step, note).await;
                        }
                    }
                }
            }
        });
        return Ok(json!({"started": true}))
    }
    let Some(l) = hub.far_machines().into_iter().find(|(lid, n, _)| lid == to || n.eq_ignore_ascii_case(to)).map(|(lid, _, _)| lid) else { return Err("no machine of yours by that name is linked".into()) };
    // the machine asked for already holds it: nothing to do, and no failed move is recorded "to" where it already lives
    let at: Value = serde_json::from_str(&hub.setting("home.at").await.unwrap_or_default()).unwrap_or(Value::Null);
    if gs(&at, "link") == l { return Ok(already_here()) }
    begin_with(hub, &l, replace).await?;
    Ok(json!({"started": true}))
}
/// `home.move`'s answer when the home is already where it was asked to go.
pub fn already_here() -> Value { json!({"started": false, "already": true, "reason_code": "presence.move.already_here"}) }
/// The check's warnings on a move's state (info `home.move`) as one note, None when there are none.
pub fn warn_note(mv: &Value) -> Option<String> {
    let w: Vec<&str> = mv["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    (!w.is_empty()).then(|| w.join(". ") + ".")
}
/// Format a compact relative age ("just now", "4m ago", "2h ago", "3d ago") for remote-holder status.
fn since_words(at_s: u64, now: u64) -> String {
    if at_s == 0 || now < at_s { return String::new() }
    let d = now.saturating_sub(at_s);
    if d < 60 { "just now".into() }
    else if d < 3600 { format!("{}m ago", d / 60) }
    else if d < 86_400 { format!("{}h ago", d / 3600) }
    else { format!("{}d ago", d / 86_400) }
}

/// Human-readable step label for live transfer progress (never raw internal step tokens alone).
fn step_label(step: &str) -> &'static str {
    match step {
        "checking" => "Running pre-flight checks",
        "devices" => "Copying paired devices",
        "vault" => "Copying vault secrets",
        "accounts" => "Syncing accounts",
        "files" => "Copying bot files",
        "log" => "Copying history",
        "switching" => "Switching ownership",
        "back" => "Moving back to this computer",
        "undoing" => "Restoring Uberbot on this computer",
        "retrying" => "Reconnecting",
        _ => "Moving",
    }
}

/// Settings, Machines: where the uberbot runs and the one press that moves it (the phones' Machines page draws the same rows).
/// `uber`: this hub has the uberbot; `at`: the setting `home.at`; `mv`: the info `home.move`; `offer`: the paired machines it can be moved to
/// from this row (the ones with no set-up list up: a list has the move as its own step, and says how it goes).
pub fn rows(uber: bool, at: &str, mv: &str, offer: &Value) -> Vec<Value> {
    rows_with(uber, at, mv, offer, "", "", false, false)
}

/// Extended Settings → Machines Uberbot rows including preflight blocks, away-flap retry status,
/// remote-holder age, inline Reclaim confirmation, and post-reconnect stale-copy demotion status.
#[allow(clippy::too_many_arguments)]
pub fn rows_with(
    uber: bool,
    at: &str,
    mv: &str,
    offer: &Value,
    preflight_json: &str,
    reclaim_json: &str,
    reclaim_confirm: bool,
    home_away: bool,
) -> Vec<Value> {
    rows_with_fleet(uber, at, mv, offer, preflight_json, reclaim_json, reclaim_confirm, home_away, "")
}

/// Extended Settings → Machines Uberbot rows with live per-machine fleet update state folded
/// directly into capability-blocked preflight rows (downloading / restarting / reconnecting / errors).
#[allow(clippy::too_many_arguments)]
pub fn rows_with_fleet(
    uber: bool,
    at: &str,
    mv: &str,
    offer: &Value,
    preflight_json: &str,
    reclaim_json: &str,
    reclaim_confirm: bool,
    home_away: bool,
    fleet_json: &str,
) -> Vec<Value> {
    let row = |label: &str, note: &str, b: Vec<Value>| json!({"label": label, "note": note, "buttons": b});
    let btn = |label: &str, v: &str| json!({"label": label, "action": "machine-home", "value": v, "on": false});
    let mut r = vec![];
    let at: Value = serde_json::from_str(at).unwrap_or(Value::Null);
    let mv: Value = serde_json::from_str(mv).unwrap_or(Value::Null);
    let pf_map: Value = serde_json::from_str(preflight_json).unwrap_or(Value::Null);
    let rec: Value = serde_json::from_str(reclaim_json).unwrap_or(Value::Null);
    let fleet_snap: Value = serde_json::from_str(fleet_json).unwrap_or(Value::Null);
    let fleet_running = fleet_snap["running"].as_bool().unwrap_or(false);
    let moving = gs(&mv, "state") == "moving";
    let targets: Vec<&Value> = offer.as_array().into_iter().flatten().filter(|l| gs(l, "state") == "paired").collect();
    let has_remote_holder = !gs(&at, "name").is_empty();

    if has_remote_holder {
        let holder_name = gs(&at, "name");
        let age = since_words(at["at"].as_u64().unwrap_or(0), now_s());
        let since_part = if age.is_empty() { String::new() } else { format!(" (active since {age})") };
        let (note, buttons, tone) = if home_away {
            (
                format!(
                    "Runs on {holder_name}{since_part}, which is not answering right now. What you send waits here until it reconnects, or reclaim Uberbot on this computer now."
                ),
                if moving {
                    vec![]
                } else {
                    vec![json!({"label": "Reclaim here now", "action": "machine-home-reclaim-ask", "value": "reclaim", "on": false})]
                },
                Some("warn"),
            )
        } else {
            (
                format!(
                    "Runs on {holder_name}{since_part}, which stays on when this computer sleeps. Bots, routines, reminders and phone alerts run there too."
                ),
                if moving {
                    vec![]
                } else {
                    vec![
                        btn("Move back", "back"),
                        json!({"label": "Reclaim here now", "action": "machine-home-reclaim-ask", "value": "reclaim", "on": false}),
                    ]
                },
                None,
            )
        };
        let mut x = row("Uberbot", &note, buttons);
        if let Some(t) = tone { x["tone"] = json!(t); }
        r.push(x);
        if reclaim_confirm && !moving {
            let mut c = row(
                &format!("Reclaim Uberbot from {holder_name}?"),
                &format!(
                    "Uberbot will start running on this computer again from your local history. Anything Uberbot did on {holder_name} since the move will not be brought back. When {holder_name} reconnects, its old copy will be stopped automatically so routines never run twice."
                ),
                vec![
                    json!({"label": "Confirm reclaim here now", "action": "machine-home-reclaim", "value": "reclaim", "on": true}),
                    json!({"label": "Cancel", "action": "machine-home-reclaim-cancel", "value": "reclaim", "on": false}),
                ],
            );
            c["sub"] = json!(true);
            c["tone"] = json!("warn");
            r.push(c);
        }
    } else if uber && !targets.is_empty() {
        // Check each target's cached preflight or advertised peer features so a behind target's Move button is NEVER clickable.
        let mut buttons = vec![];
        let mut blocked_rows: Vec<Value> = vec![];
        for l in &targets {
            let lid = gs(l, "id");
            let lname = gs(l, "name");
            let pf = pf_map.get(lid).filter(|v| v.is_object());
            let feats: Vec<String> = l["features"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect();
            let missing_from_hello = if !feats.is_empty() {
                super::peerver::missing_move_capabilities(&feats)
            } else {
                vec![]
            };
            // If the peer's live `hello` already advertises all required move capabilities, a stale
            // cached `update_required: true` from an older build must never keep blocking the move.
            let cap_blocked = if !feats.is_empty() {
                !missing_from_hello.is_empty()
            } else {
                pf.is_some_and(|p| p["update_required"] == true)
            };
            let ent_blocked = pf.is_some_and(|p| p["auth_sync_failed"] == true);
            let cb_blocked = pf.is_some_and(|p| p["callback_failed"] == true);
            let prov_blocked = pf.is_some_and(|p| gs(p, "block_kind") == "provider_auth");

            if cap_blocked {
                let labels = pf
                    .map(|p| gs(p, "missing_labels").to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| super::peerver::format_missing_capabilities(&missing_from_hello));
                let peer_upd = fleet_snap["machines"]
                    .as_array()
                    .and_then(|ms| ms.iter().find(|m| gs(m, "id") == lid));
                let m_state = peer_upd.map(|m| gs(m, "state")).unwrap_or("");
                let app_state = peer_upd.map(|m| gs(&m["app"], "state")).unwrap_or("");
                let app_note = peer_upd.map(|m| gs(&m["app"], "note")).unwrap_or("");
                let m_note = peer_upd.map(|m| gs(m, "note")).unwrap_or("");
                let detail = if !app_note.is_empty() { app_note } else { m_note };
                let is_updating = fleet_running
                    && matches!(
                        m_state,
                        "checking" | "updating" | "waiting_idle"
                    );
                let mut b = if is_updating {
                    let live_note = match app_state {
                        "downloading" => {
                            if detail.is_empty() {
                                format!("Downloading Backplane update on {lname}…")
                            } else {
                                format!("Downloading Backplane update on {lname} ({detail})…")
                            }
                        }
                        "restarting" => format!("Restarting {lname} and waiting for it to reconnect… Readiness updates automatically."),
                        "updating" => {
                            if detail.is_empty() {
                                format!("Installing Backplane update and restarting {lname}… Waiting for it to reconnect.")
                            } else {
                                format!("Installing Backplane update on {lname} ({detail})… Waiting for it to reconnect.")
                            }
                        }
                        "waiting_idle" => {
                            if detail.is_empty() {
                                format!("Waiting for active turns on {lname} to finish before updating…")
                            } else {
                                format!("{detail}. Readiness updates automatically once {lname} restarts.")
                            }
                        }
                        _ => format!("Checking for a newer Backplane build on {lname}…"),
                    };
                    let mut x = row(
                        &format!("Updating {lname}…"),
                        &live_note,
                        vec![json!({"label": "Cancel update", "action": "fleet-update-cancel", "value": "", "on": false})],
                    );
                    x["tone"] = json!("info");
                    x["phase"] = json!("updating");
                    x
                } else if matches!(m_state, "updated" | "done") && matches!(app_state, "updated" | "up_to_date") {
                    let mut x = row(
                        &format!("Rechecking {lname}…"),
                        &format!("Update finished on {lname}. Waiting for {lname} to reconnect on the new build — Move will enable automatically."),
                        vec![],
                    );
                    x["tone"] = json!("info");
                    x["phase"] = json!("checking");
                    x
                } else if m_state == "failed" || app_state == "failed" {
                    let err_line = if detail.is_empty() {
                        format!("Could not trigger a remote update on {lname}. Update Backplane directly on {lname} (or its host/AWS control plane) once.")
                    } else {
                        detail.to_string()
                    };
                    let mut x = row(
                        &format!("Could not update {lname} remotely"),
                        &format!("{err_line}\nReadiness updates automatically once {lname} reconnects on a newer build."),
                        vec![json!({"label": format!("Retry updating {lname}"), "action": "fleet-update-start", "value": lid, "on": true})],
                    );
                    x["tone"] = json!("bad");
                    x["phase"] = json!("failed");
                    x
                } else if matches!(app_state, "package" | "off") {
                    let why = if detail.is_empty() {
                        format!("{lname} manages Backplane updates outside the app. Update it from its host or package manager.")
                    } else {
                        detail.to_string()
                    };
                    let mut x = row(
                        &format!("Update {lname} from its host"),
                        &format!("{why}\nReadiness updates automatically once {lname} reconnects on a newer build."),
                        vec![json!({"label": format!("Retry updating {lname}"), "action": "fleet-update-start", "value": lid, "on": false})],
                    );
                    x["tone"] = json!("warn");
                    x["phase"] = json!("failed");
                    x
                } else if m_state == "offline" {
                    let why = if detail.is_empty() {
                        format!("{lname} is offline right now.")
                    } else {
                        detail.to_string()
                    };
                    let mut x = row(
                        &format!("{lname} is offline"),
                        &format!("{why} Readiness updates automatically once {lname} reconnects."),
                        vec![json!({"label": format!("Retry updating {lname}"), "action": "fleet-update-start", "value": lid, "on": true})],
                    );
                    x["tone"] = json!("warn");
                    x["phase"] = json!("failed");
                    x
                } else {
                    let mut x = row(
                        &format!("Update {lname} before moving Uberbot"),
                        &format!(
                            "{lname} needs a Backplane update before Uberbot can move safely ({labels}). Update {lname} first so Uberbot cannot be stranded there — readiness updates automatically once it reconnects."
                        ),
                        vec![
                            json!({"label": format!("Update {lname} first"), "action": "fleet-update-start", "value": lid, "on": true}),
                        ],
                    );
                    x["tone"] = json!("warn");
                    x["phase"] = json!("blocked");
                    x
                };
                b["sub"] = json!(true);
                blocked_rows.push(b);
            } else if ent_blocked {
                let reason = pf
                    .and_then(|p| p["reasons"].as_array().and_then(|a| a.first()).and_then(Value::as_str))
                    .unwrap_or("Enterprise session sync to this machine failed.");
                let auto_tried = pf.is_some_and(|p| p["auto_sync_attempted"] == true || gs(p, "enterprise_state") == "revoked");
                let (title, btns) = if auto_tried {
                    (
                        format!("Enterprise sign-in expired on {lname}"),
                        vec![
                            json!({"label": "Sign in to Enterprise", "action": "settings-page", "value": "enterprise", "on": true}),
                            json!({"label": "Retry sync", "action": "machine-enterprise-sync", "value": lid, "on": false}),
                        ],
                    )
                } else {
                    (
                        format!("Sign-in sync required on {lname}"),
                        vec![
                            json!({"label": format!("Sync Enterprise session to {lname}"), "action": "machine-enterprise-sync", "value": lid, "on": true}),
                        ],
                    )
                };
                let mut b = row(&title, reason, btns);
                b["sub"] = json!(true);
                b["tone"] = json!("warn");
                b["phase"] = json!("failed");
                blocked_rows.push(b);
            } else if cb_blocked {
                let raw_reason = pf
                    .and_then(|p| p["reasons"].as_array().and_then(|a| a.first()).and_then(Value::as_str))
                    .unwrap_or("Target machine cannot call back to this computer over the network.");
                let reason = humanize_move_error(lname, raw_reason);
                let mut b = row(
                    &format!("{lname} cannot reach this computer back"),
                    &format!("{reason} Readiness updates automatically once both machines can reach each other."),
                    vec![],
                );
                b["sub"] = json!(true);
                b["tone"] = json!("warn");
                b["phase"] = json!("failed");
                blocked_rows.push(b);
            } else if prov_blocked {
                let prov_id = pf.map(|p| gs(p, "uber")).unwrap_or("claude");
                let prov_name = crate::present::onboard::AGENTS
                    .iter()
                    .find(|a| a.id == prov_id)
                    .map_or("its AI provider", |a| a.name);
                let reason = format!("Uberbot needs {prov_name} signed in on {lname} to answer messages. Readiness updates automatically once signed in.");
                let mut b = row(
                    &format!("Sign in required on {lname}"),
                    &reason,
                    vec![
                        json!({"label": "Sign in agents", "action": "machine-signin-open", "value": lid, "on": true}),
                    ],
                );
                b["sub"] = json!(true);
                b["tone"] = json!("warn");
                b["phase"] = json!("signin");
                blocked_rows.push(b);
            } else if !moving {
                buttons.push(btn(&format!("Move Uberbot to {lname}"), lid));
            }
        }
        r.push(row(
            "Uberbot",
            "Runs on this computer, so it stops when this computer sleeps. Bots, routines, reminders and phone alerts run here too.",
            if moving { vec![] } else { buttons },
        ));
        r.extend(blocked_rows);
    } else if !rec.is_object() || rec["dismissed"] == true {
        return r;
    }

    // Post-reclaim & stale-remote-copy demotion status banner (persisted across restarts until dismissed).
    if uber && !has_remote_holder && rec.is_object() && rec["dismissed"] != true && rec["epoch"].as_u64().unwrap_or(0) > 0 {
        let from_name = if gs(&rec, "from_name").is_empty() { "the previous machine" } else { gs(&rec, "from_name") };
        let demoted = rec["demoted"] == true;
        let (label, note, tone, btns) = if demoted {
            let n_bots = rec["retired_bots"].as_u64().unwrap_or(0);
            let n_routines = rec["retired_routines"].as_u64().unwrap_or(0);
            let detail = if n_bots > 0 || n_routines > 0 {
                let b_word = if n_bots == 1 { "bot" } else { "bots" };
                let r_word = if n_routines == 1 { "routine" } else { "routines" };
                format!(" ({n_bots} {b_word} stopped, {n_routines} {r_word} removed on {from_name})")
            } else {
                String::new()
            };
            (
                format!("Old copy on {from_name} stopped"),
                format!("Uberbot is active on this computer. {from_name} reconnected and its old copy was stopped{detail} so routines cannot run twice. Moving Uberbot back later restores your routines."),
                "ok",
                vec![json!({"label": "Dismiss", "action": "machine-home-reclaim-dismiss", "value": "reclaim", "on": false})],
            )
        } else {
            (
                "Uberbot reclaimed on this computer".to_string(),
                format!("Uberbot is running on this computer again. Until {from_name} reconnects, routines may still run on both machines — its old copy will be stopped automatically as soon as it reconnects."),
                "warn",
                vec![],
            )
        };
        let mut x = row(&label, &note, btns);
        x["sub"] = json!(true);
        x["tone"] = json!(tone);
        r.push(x);
    }

    // Live transfer progress, retrying away-flap, or mid-transfer failure row.
    if !matches!(gs(&mv, "state"), "" | "idle" | "done") {
        let done = mv["done"].as_u64();
        let total = mv["total"].as_u64().filter(|&t| t > 0);
        let step = gs(&mv, "step");
        let is_retrying = gs(&mv, "state") == "moving" && (mv["retrying"] == true || step == "retrying");
        let target_name = {
            let t = gs(&mv, "to");
            if !t.is_empty() {
                t.to_string()
            } else {
                let l = gs(&mv, "link");
                targets.iter().find(|x| gs(x, "id") == l).map(|x| gs(x, "name").to_string()).unwrap_or_default()
            }
        };
        let progress_summary = |st: &str, detail: &str| -> String {
            let pct = match (done, total) {
                (Some(d), Some(t)) => format!(" ({}%)", (d.min(t) * 100) / t),
                _ => String::new(),
            };
            let label = step_label(st);
            if detail.is_empty() {
                format!("{label}{pct}")
            } else {
                format!("{label}: {detail}{pct}")
            }
        };
        let note = match gs(&mv, "state") {
            "moving" if is_retrying => {
                let attempt = mv["attempt"].as_u64().unwrap_or(2);
                let max_attempts = mv["max_attempts"].as_u64().unwrap_or(5);
                let prev_step = {
                    let ps = gs(&mv, "prev_step");
                    if !ps.is_empty() { ps } else if step != "retrying" { step } else { "" }
                };
                let prev_note = {
                    let pn = gs(&mv, "prev_note");
                    if !pn.is_empty() { pn } else { gs(&mv, "note") }
                };
                let step_part = if !prev_step.is_empty() {
                    format!(" · {}", progress_summary(prev_step, prev_note))
                } else if !prev_note.is_empty() && !prev_note.starts_with("Reconnecting") {
                    format!(" · {prev_note}")
                } else {
                    String::new()
                };
                format!("Attempt {attempt} of {max_attempts}{step_part} — paused, will resume automatically.")
            }
            "moving" if step == "back" => "Moving back to this computer now.".to_string(),
            "moving" => progress_summary(step, gs(&mv, "note")),
            _ => {
                let clean = humanize_move_error(&target_name, gs(&mv, "note"));
                if clean.contains("stayed on this computer") {
                    format!("The move did not finish: {clean}")
                } else {
                    format!("The move did not finish: {clean}\nNothing was lost: Uberbot stayed on this computer.")
                }
            }
        };
        let mut buttons = vec![];
        if gs(&mv, "state") == "failed" {
            let link = gs(&mv, "link");
            let retry_target = if !link.is_empty() {
                targets.iter().find(|l| gs(l, "id") == link).copied()
            } else if !target_name.is_empty() {
                targets.iter().find(|l| gs(l, "name").eq_ignore_ascii_case(&target_name)).copied()
            } else {
                None
            };
            if let Some(t) = retry_target.filter(|_| uber && !has_remote_holder) {
                let tid = gs(t, "id");
                let tname = if gs(t, "name").is_empty() { &target_name } else { gs(t, "name") };
                if mv["replace_needed"] == true {
                    buttons.push(json!({"label": format!("Replace and move to {tname}"), "action": "machine-home-replace", "value": tid, "on": true}));
                } else {
                    let cap_blocked = pf_map.get(tid).is_some_and(|p| p["update_required"] == true);
                    if !cap_blocked {
                        buttons.push(json!({"label": "Retry move", "action": "machine-home", "value": tid, "on": true}));
                    }
                }
            }
            buttons.push(json!({"label": "Dismiss", "action": "machine-home-dismiss", "value": "dismiss", "on": false}));
        }
        let mut x = row("Uberbot move", note.trim(), buttons);
        if is_retrying {
            x["tone"] = json!("warn");
            x["phase"] = json!("retrying");
            if let (Some(d), Some(t)) = (done, total) {
                x["progress"] = json!((d.min(t) as f64) / (t as f64));
            }
        } else if gs(&mv, "state") == "failed" {
            x["tone"] = json!("bad");
            x["phase"] = json!("failed");
        } else if gs(&mv, "state") == "moving" {
            x["phase"] = json!("moving");
            if let (Some(d), Some(t)) = (done, total) {
                x["progress"] = json!((d.min(t) as f64) / (t as f64));
            }
        }
        r.push(x);
        if let Some(w) = warn_note(&mv) { let mut x = row("Not signed in there yet", &w, vec![]); x["tone"] = json!("warn"); r.push(x); }
    }
    r
}
pub struct HomeRpc;
impl RpcHandler for HomeRpc {
    fn methods(&self) -> &'static [&'static str] {
        &[
            "home.move",
            "home.move.preflight",
            "home.move.dismiss",
            "home.reclaim",
            "home.reconcile",
            "home.check",
            "home.status",
            "hub.offer.take",
            "hub.offer.done",
            "ring.front.use",
        ]
    }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let reply = |v: Value| vec![json!({"t":"reply","id":id,"ok":true,"result":v})];
            let fail = |e: &str| vec![json!({"t":"reply","id":id,"ok":false,"error":e})];
            match m {
                "home.status" => reply(hub.home_move.state.lock().unwrap().clone().unwrap_or(json!({"state":"idle"}))),
                "home.move" => match start_with(hub, gs(p, "to"), p["replace"] == true).await { Ok(v) => reply(v), Err(e) => fail(&e) },
                "home.move.dismiss" => reply(dismiss(hub).await),
                "home.reclaim" => match reclaim(hub).await { Ok(v) => reply(v), Err(e) => fail(&e) },
                "home.reconcile" => {
                    let to = gs(p, "to");
                    match hub.far_machines().into_iter().find(|(lid, n, _)| lid == to || n.eq_ignore_ascii_case(to)).map(|(lid, _, _)| lid) {
                        Some(l) => match reconcile_peer(hub, &l).await { Ok(v) => reply(v), Err(e) => fail(&e) },
                        None => fail("no machine of yours by that name is linked"),
                    }
                }
                // the dry check alone (Settings, Machines and scripts/home-move-check.sh): what a move there would find, nothing moved
                "home.move.preflight" | "home.check" => {
                    let to = gs(p, "to");
                    match hub.far_machines().into_iter().find(|(lid, n, _)| lid == to || n.eq_ignore_ascii_case(to)).map(|(lid, _, _)| lid) {
                        Some(l) => match preflight(hub, &l).await { Ok(v) => reply(v), Err(e) => fail(&e) },
                        None => fail("no machine of yours by that name is linked"),
                    }
                }
                "hub.offer.take" => {
                    let at: Value = serde_json::from_str(&hub.setting("home.at").await.unwrap_or_default()).unwrap_or(Value::Null);
                    let l = gs(&at, "link"); if l.is_empty() { return fail("no hub is offered") }
                    match far(hub, l, "home.mint", &json!({})).await { Ok(v) => reply(json!({"link": gs(&v, "link")})), Err(e) => fail(&e) }
                }
                // the ring's front door (bots/front.rs): `link` (the always-on machine) takes every delivery for this hub's hooks and passes them here while they are here
                "ring.front.use" => {
                    let Some(l) = hub.far_machines().into_iter().find(|(lid, n, _)| lid == gs(p, "to") || n.eq_ignore_ascii_case(gs(p, "to"))).map(|(lid, _, _)| lid) else { return fail("no machine of yours by that name is linked") };
                    let hooks: Vec<String> = match crate::bots::api::of(hub) {
                        Some(bots) => {
                            let w = bots.world_read().await;
                            let mut ids: Vec<String> = w.hooks.values().filter(|h| !h.revoked).map(|h| h.id.clone()).collect();
                            ids.sort();
                            ids
                        }
                        None => {
                            let s = hub.store.clone();
                            tokio::task::spawn_blocking(move || hooks_from_store(&s)).await.unwrap_or_default()
                        }
                    };
                    let mut base = String::new();
                    for h in &hooks { match far(hub, &l, "ring.front", &json!({"hook": h, "on": true})).await { Ok(v) => base = gs(&v, "base").to_string(), Err(e) => return fail(&e) } }
                    if base.is_empty() { return fail("no webhook here to front") }
                    if let Err(e) = hub.commit_many(&[
                        json!({"$":"SettingSet","key":"ring.front","value":base,"at":now_s()}),
                        json!({"$":"SettingSet","key":"ring.front.link","value":l,"at":now_s()}),
                    ]).await { return fail(&format!("{e:#}")) }
                    reply(json!({"base": base, "hooks": hooks}))
                }
                "hub.offer.done" => { eprintln!("backplane: hub offer {} taken: {}", gs(p, "id"), p["ok"]); reply(json!({})) }
                _ => fail("unknown"),
            }
        })
    }
}
pub fn install(hub: &Arc<Hub>) {
    hub.register_rpc(Arc::new(HomeRpc));
    let h = hub.clone(); tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await; publish_offer(&h).await; publish_reclaim_info(&h).await;
        // a move cut by a restart: what it held goes now (once the agents answer `thread.deliver`)
        for _ in 0..30 { if h.rpc_for("thread.deliver").is_some() && h.rpc_for("turn.start").is_some() { break } tokio::time::sleep(std::time::Duration::from_secs(1)).await; }
        recover(&h).await;
        // a row still saying "Moving to" after a restart cut the move: it says the move did not happen, or nothing once the home is there
        if let Ok(v) = serde_json::from_str::<Value>(&h.setting("home.moving").await.unwrap_or_default()) {
            if gs(&v, "state") == "moving" && h.home_move.moving.lock().unwrap().is_none() {
                let there = !h.setting("home.at").await.unwrap_or_default().is_empty();
                let rc = botmove::PreflightReasonCode::RestartedDuringMove.as_str();
                set_moving(&h, if there { Value::Null } else { json!({"to": gs(&v, "to"), "state": "failed", "why": "this machine restarted during the move; Uberbot stayed on this computer", "reason_code": rc, "label_key": botmove::catalog_key(rc), "at": now_s()}) }).await;
            }
        }
        let me = crate::bots::ring::base(&h).await; if me.starts_with("https://") { crate::push::set_hub_url(&me) }
        // Periodic sweep: keep Ring page fresh while home is elsewhere, and retry any pending
        // post-reclaim demotion if the old holder is connected (handles transient 5xx after WS hello).
        loop {
            if !h.setting("home.at").await.unwrap_or_default().is_empty() {
                if let Some(b) = crate::bots::api::of(&h) { b.ring_publish().await; }
            } else if !uber(&h).await.is_empty() {
                let rec = reclaim_record(&h).await;
                let from_link = gs(&rec, "from_link").to_string();
                if rec.is_object()
                    && rec["demoted"] != true
                    && !from_link.is_empty()
                    && super::peerws::connected(&h.cfg.home, &from_link)
                {
                    let _ = reconcile_peer(&h, &from_link).await;
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    #[test] fn every_refusal_of_the_older_checks_has_its_own_code_never_a_failed_copy() {
        let ok = json!({"log_read_max": 12, "disk_mb": 90_000, "mem_mb": 9_000, "providers": {"claude": {"installed": true, "signed": "yes"}}});
        assert_eq!(legacy_reason_code("Mac mini", ("0.2", "y"), &ok, "claude", 900), None);
        let mut st = ok.clone(); st["providers"]["claude"]["signed"] = json!("no");
        assert_eq!(legacy_reason_code("Mac mini", ("0.2", "y"), &st, "claude", 900), Some("presence.move.failed.provider_missing"), "not signed in is said as that");
        let mut st = ok.clone(); st["mem_mb"] = json!(100);
        assert_eq!(legacy_reason_code("Mac mini", ("0.2", "y"), &st, "claude", 900), Some("presence.move.failed.low_memory"));
        let mut st = ok.clone(); st["disk_mb"] = json!(10);
        assert_eq!(legacy_reason_code("Mac mini", ("0.2", "y"), &st, "claude", 900), Some("presence.move.failed.disk_full"));
        let old = json!({"version": "0.1", "commit": "x"});
        assert_eq!(legacy_reason_code("Mac mini", ("0.2", "y"), &old, "claude", 900), Some("presence.move.failed.proto_incompatible"), "a peer from before the verdict on another build");
        // and each sentence `reasons` gives for these has a code beside it
        for st in [&old] { assert!(!reasons("Mac mini", ("0.2", "y"), st, "claude", 900).is_empty()); }
    }

    use super::*;
    fn l(v: Value) -> String { v.to_string() }
    #[test] fn a_move_carries_the_home_and_leaves_the_projects() {
        let img = "ab".repeat(32);
        let log = vec![
            l(json!({"$":"ProjectCreated","id":"p1","title":"Board","at":1})),
            l(json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"layout","at":1})),
            l(json!({"$":"MessagePosted","thread":"t1","msg":"m1","text":"route it","at":2})),
            l(json!({"$":"ThreadCreated","id":"tb","project":"","title":"Bub","at":1})),
            l(json!({"$":"BotSet","id":"b1","name":"Bub","thread":"tb","at":1})),
            l(json!({"$":"BotSet","id":"b1","name":"Bub","thread":"","at":3})),
            l(json!({"$":"UberSet","bot":"b1","uid":"u1","at":1})),
            l(json!({"$":"MessagePosted","thread":"tb","msg":"m2","text":"hi","images":[img.clone()],"at":4})),
            l(json!({"$":"RoomSet","id":"r1","name":"staff","members":"b1","at":5})),
            l(json!({"$":"HookSet","id":"h1","bot":"b1","name":"Pebble Index","revoked":false,"at":5})),
            l(json!({"$":"SettingSet","key":"machine.id","value":"desk","at":1})),
            l(json!({"$":"SettingSet","key":"alert.t1","value":"x","at":1})),
            l(json!({"$":"SettingSet","key":"voice.engine","value":"local","at":1})),
            l(json!({"$":"SettingSet","key":"peer.own.L","value":"approved","at":1})),
            l(json!({"$":"UberOp","uid":"u1","op":"{}","at":1})),
            l(json!({"$":"DeviceRegistered","token":"ab12","platform":"ios","at":1})),
            l(json!({"$":"BotSet","id":"b2","name":"Gone","thread":"tg","at":1})),
            l(json!({"$":"BotDeleted","id":"b2","at":2})),
        ];
        let c = carry(&log, 100);
        let texts: Vec<&str> = c.lines.iter().map(String::as_str).collect();
        assert!(!texts.iter().any(|t| t.contains("\"t1\"") || t.contains("\"p1\"") || t.contains("machine.id") || t.contains("peer.own") || t.contains("UberOp")), "{texts:#?}");
        assert!(texts.iter().any(|t| t.contains("\"m2\"")) && texts.iter().any(|t| t.contains("voice.engine")) && texts.iter().any(|t| t.contains("DeviceRegistered")));
        assert_eq!((c.bots.clone(), c.rooms.clone(), c.hooks.clone(), c.uber.as_str()), (vec!["b1".to_string()], vec!["r1".to_string()], vec!["h1".to_string()], "b1"));
        let bub = c.revive.iter().find(|e| e["$"] == "BotSet").unwrap(); assert_eq!((bub["thread"].as_str(), bub["at"].as_u64()), (Some("tb"), Some(100)), "the thread from its last BotSet that named one");
        assert_eq!(c.retire[0], json!({"$":"UberSet","bot":"","uid":"","at":100}));
        assert!(c.retire.iter().any(|e| e["$"] == "BotDeleted" && e["id"] == "b1") && !c.retire.iter().any(|e| e["id"] == "b2"));
        assert!(c.hashes.contains(&img));
        assert!(!not_retire(&l(json!({"$":"BotDeleted","id":"b1","at":100})), &c.retire) && not_retire(&l(json!({"$":"BotDeleted","id":"b1","at":99})), &c.retire));
    }
    #[test] fn a_move_writes_only_inside_its_roots() {
        assert!(rel_ok("bots", "b1/notes.md") && rel_ok("home", "mail/x.jsonl") && rel_ok("home", "secrets/hooks/h1.token") && rel_ok("home", "secrets/ring.key") && rel_ok("apns", "AuthKey_X.p8"));
        for (r, p) in [("home", "events.jsonl"), ("home", "secrets/vault.key"), ("home", "mail/../token"), ("bots", "/etc/passwd"), ("bots", "a//b"), ("x", "a"), ("home", "ring/./a")] { assert!(!rel_ok(r, p), "{r} {p}") }
    }
    #[test] fn the_machines_page_offers_one_press_each_way() {
        let linked = json!([{"id":"L1","name":"cloud-vm","state":"paired"},{"id":"L2","name":"old","state":"unpaired"}]);
        let r = rows(true, "", "", &linked); assert_eq!(r.len(), 1); assert_eq!(r[0]["label"], "Uberbot"); assert_eq!(r[0]["buttons"].as_array().unwrap().len(), 1, "only a paired machine");
        assert_eq!((r[0]["buttons"][0]["action"].as_str(), r[0]["buttons"][0]["value"].as_str(), r[0]["buttons"][0]["label"].as_str()), (Some("machine-home"), Some("L1"), Some("Move Uberbot to cloud-vm")));
        let at = json!({"link":"L1","name":"cloud-vm","url":"u","at":1}).to_string();
        let r = rows(false, &at, "", &linked); assert!(r[0]["note"].as_str().unwrap().starts_with("Runs on cloud-vm")); assert_eq!((r[0]["buttons"][0]["value"].as_str(), r[0]["buttons"][0]["label"].as_str()), (Some("back"), Some("Move back")));
        assert!(rows(false, "", "", &linked).is_empty(), "no uberbot here and none elsewhere: nothing to move");
        assert!(rows(true, "", "", &json!([])).is_empty(), "nowhere to move it from this row (a set-up list has the move as its step)");
        let mv = json!({"state":"moving","step":"log","note":"94000 events"}).to_string(); let r = rows(true, "", &mv, &linked); assert!(r[0]["buttons"].as_array().unwrap().is_empty() && r[1]["note"].as_str().unwrap().starts_with("Copying history: 94000 events"));
        let mv = json!({"state":"failed","note":"x; Uberbot stayed on this computer"}).to_string(); let r = rows(true, "", &mv, &linked); assert_eq!((r[1]["label"].as_str(), r[1]["tone"].as_str()), (Some("Uberbot move"), Some("bad")));
        assert!(!rows(true, &at, "", &linked).iter().any(|x| format!("{}{}", x["label"], x["note"]).to_lowercase().contains("home")), "the page says Uberbot, never home");
    }
    #[test] fn the_offer_names_the_holder_at_its_https_address() {
        let at = json!({"link":"L","name":"boat-hub","url":"http://boat-hub.tail9e0cf2.ts.net:3797","at":7}).to_string();
        let o: Value = serde_json::from_str(&offer_of(&at)).unwrap();
        assert_eq!(o, json!({"id":"home-7","name":"boat-hub","url":"https://boat-hub.tail9e0cf2.ts.net","why":"home","credential":"same"}));
        assert_eq!(offer_of(""), ""); assert_eq!(public_url("https://boat-hub.x.ts.net/"), "https://boat-hub.x.ts.net");
        assert!(same_host("https://boat-hub.x.ts.net", "http://boat-hub.x.ts.net:3797/") && !same_host("https://a.ts.net", "https://b.ts.net"));
    }
    #[test] fn the_check_names_each_reason_a_move_would_fail_and_passes_a_ready_machine() {
        let lines = vec![l(json!({"$":"ProjectCreated","id":"p1","title":"x","root":"/r","at":1})), l(json!({"$":"ThreadCreated","id":"tb","project":"","provider":"claude","model":"","at":1})),
            l(json!({"$":"ThreadCreated","id":"tr","project":"","provider":"","model":"","at":1})), l(json!({"$":"ThreadCreated","id":"tp","project":"p1","provider":"grok","model":"","at":1})),
            l(json!({"$":"ThreadCreated","id":"tc","project":"","provider":"claude","model":"","at":1})), l(json!({"$":"ProviderSet","id":"tc","provider":"codex","model":"","at":2})),
            l(json!({"$":"ThreadCreated","id":"td","project":"","provider":"muse","model":"","at":1})), l(json!({"$":"ThreadDeleted","id":"td","at":3}))];
        assert_eq!(providers_of(&lines), vec!["claude", "codex"], "the moving threads' providers: not a project's, not a deleted one's; a switch counts");
        let need = vec!["claude".to_string(), "codex".to_string()];
        let good = json!({"version":"0.15.0","commit":"abc","disk_mb":9000,"mem_mb":2700,"providers":{"claude":{"installed":true,"signed":"yes"},"codex":{"installed":true,"signed":"yes"}}});
        assert!(reasons("boat-hub", ("0.15.0", "abc"), &good, "claude", 900).is_empty() && warnings("boat-hub", &good, "claude", &need).is_empty());
        let mut bad = good.clone(); bad["commit"] = json!("def"); bad["disk_mb"] = json!(100); bad["mem_mb"] = json!(200);
        bad["providers"]["claude"]["signed"] = json!("no"); bad["providers"]["codex"] = json!({"installed":false,"signed":"no"});
        let r = reasons("boat-hub", ("0.15.0", "abc"), &bad, "claude", 900);
        assert_eq!(r, vec!["boat-hub runs another build (0.15.0 def; this one is 0.15.0 abc): update it first", "Claude Code is not signed in on boat-hub: the uberbot runs on it, so sign in there first",
            "boat-hub has 100 MB of disk free; the move needs about 900 MB", "boat-hub has 200 MB of memory free; Uberbot needs about 600 MB"]);
        assert_eq!(warnings("boat-hub", &bad, "claude", &need), vec!["Codex is not installed on boat-hub: the bots on it use the next provider in the fallback order until you sign in there"], "another bot's provider never stops the move");
        // a sync account is a sign-in; a provider whose CLI has no status to read does not stop the move
        let mut ok = good.clone(); ok["providers"]["claude"] = json!({"installed":true,"signed":"yes","accounts":["Synced"]}); ok["providers"]["codex"] = json!({"installed":true,"signed":"unknown"});
        assert!(reasons("boat-hub", ("0.15.0", "abc"), &ok, "claude", 900).is_empty());
    }
    /// Nov 11 (the person's move to boat-hub, blocked): only what the uberbot runs on is required; the other bots' providers are warnings.
    #[test] fn a_home_whose_bots_use_other_providers_moves_where_only_the_uberbots_is_signed_in_with_warnings() {
        let need: Vec<String> = ["antigravity", "claude", "codex", "grok", "muse"].iter().map(|s| s.to_string()).collect();
        let st = json!({"version":"0.15.0","commit":"abc","disk_mb":9000,"mem_mb":2700,"providers":{"claude":{"installed":true,"signed":"yes"},
            "codex":{"installed":true,"signed":"no"},"grok":{"installed":false,"signed":"no"},"muse":{"installed":false,"signed":"no"},"antigravity":{"installed":true,"signed":"unknown"}}});
        assert!(reasons("boat-hub", ("0.15.0", "abc"), &st, "claude", 900).is_empty(), "ready: the uberbot's Claude is signed in there");
        let w = warnings("boat-hub", &st, "claude", &need);
        assert_eq!(w.len(), 3, "Codex, Grok and Muse are said, Antigravity (no status to read) is not: {w:?}");
        assert!(w[0].starts_with("Codex is not signed in on boat-hub") && w[1].starts_with("Grok Build is not installed") && w[2].starts_with("Muse Code is not installed"), "{w:?}");
        // the uberbot on another provider: that one is required, Claude is a warning
        let r = reasons("boat-hub", ("0.15.0", "abc"), &st, "codex", 900); assert_eq!(r, vec!["Codex is not signed in on boat-hub: the uberbot runs on it, so sign in there first"]);
        // the move's state carries them; Settings, Machines shows them as one warn row
        let mv = json!({"state":"moving","step":"log","note":"","warnings":w}).to_string();
        let rows = rows(true, "", &mv, &json!([{"id":"L1","name":"boat-hub","state":"paired"}]));
        let x = rows.iter().find(|r| r["label"] == "Not signed in there yet").expect("a row of its own"); assert_eq!(x["tone"], "warn"); assert!(x["note"].as_str().unwrap().contains("Grok Build"));
    }
    #[test] fn bubs_row_says_where_it_is_moving_and_its_chat_follows_it_there() {
        assert_eq!(moving_note(&json!({"to":"boat-hub","state":"moving","at":10}).to_string(), 20), Some(("work", "Moving to boat-hub".to_string())));
        let failed = json!({"to":"boat-hub","state":"failed","why":"Claude Code is not signed in on boat-hub: sign in there first","at":10}).to_string();
        assert_eq!(moving_note(&failed, 20), Some(("error", "Did not move to boat-hub: Claude Code is not signed in on boat-hub: sign in there first".to_string())));
        assert_eq!(moving_note(&failed, 10 + FAILED_SHOWN_S + 1), None, "said once, for a while, then the row is as it was"); assert_eq!(moving_note("", 5), None);
        let at = json!({"link":"L1","name":"boat-hub","url":"u","at":1}).to_string(); let there = |id: &str| id == "L1~tbub";
        assert_eq!(moved_thread(&at, "tbub", Some(""), &there).as_deref(), Some("L1~tbub"), "Bub's chat is drawn from the new home, the same id there");
        assert_eq!(moved_thread(&at, "tdesk", Some("p1"), &|_| true), None, "a project's thread never moves");
        assert_eq!(moved_thread(&at, "tother", Some(""), &there), None, "only what the new home has");
        assert_eq!(moved_thread("", "tbub", Some(""), &there), None, "the home is here"); assert_eq!(moved_thread(&at, "L1~tbub", Some(""), &|_| true), None);
    }
    #[test] fn a_refused_check_says_access_and_only_an_old_build_is_told_to_update() {
        let w = |c: u16, b: &str| why_not("boat-hub", "the move check", c, b);
        let old = "boat-hub runs a Backplane without the move check: update it first";
        assert_eq!(w(501, "home.ready is not ported"), old, "an unknown method");
        assert_eq!(w(403, "not something this machine shares"), old, "a hub with no home.* answers the generic path's 403");
        assert_eq!(w(200, "not something this machine does"), old, "home.* without home.ready");
        assert_eq!(w(403, "threads are shared with the owner's own machines"), "boat-hub refused the move check: it does not count this computer as yours (check Settings, Machines on it)");
        assert_eq!(w(403, "a hub on a copied log does not take /far/rpc"), "boat-hub refused the move check: it runs on a copy of a log and takes no requests");
        assert_eq!(w(401, "bad or stale signature"), "boat-hub refused the move check: it did not take this computer's signature (pair them again in Settings, Machines)");
        assert_eq!(w(0, ""), "boat-hub is away: the link is down");
        for (c, b) in [(403, "threads are shared with the owner's own machines"), (401, "unknown sender"), (403, "sync is off")] { assert!(!w(c, b).contains("update it"), "{c} {b}: access, never 'update it'") }
    }
    /// Nov 11 (the person's move to boat-hub: one home.import chunk got no answer and the move failed): a call with no answer, or a 5xx, is sent again,
    /// five tries in all; any other answer ends it at once.
    #[tokio::test] async fn a_move_call_with_no_answer_is_sent_again_and_any_answer_ends_the_tries() {
        let ms = std::time::Duration::from_millis(1);
        let n = std::sync::atomic::AtomicUsize::new(0);
        let r = tries(&MOVE_BACKOFF_S, ms, || { let k = n.fetch_add(1, std::sync::atomic::Ordering::SeqCst); async move { if k == 0 { (0, String::new()) } else { (200, "{\"ok\":true}".to_string()) } } }).await;
        assert_eq!((r.0, r.2), (200, 2), "the dropped answer, then the one that came");
        let r = tries(&MOVE_BACKOFF_S, ms, || async { (503, "busy".to_string()) }).await; assert_eq!((r.0, r.2), (503, 5), "five tries, then the move fails");
        let r = tries(&MOVE_BACKOFF_S, ms, || async { (403, "no".to_string()) }).await; assert_eq!(r.2, 1, "a refusal is not tried again");
    }
    /// The receiver takes a chunk sent again once: the lines of a home.import (by their hash) and a file's chunk (at its offset).
    #[tokio::test(flavor = "multi_thread")] async fn a_chunk_sent_again_is_taken_once() {
        let home = crate::plat::tmp::dir("hm-again");
        let hub = crate::hub::Hub::start(crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, std::sync::Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let lines = vec![l(json!({"$":"MemorySaved","bot":"b1","key":"k","text":"the desktop","at":5}))];
        let a = serve(&hub, "L", "home.import", &json!({"lines": lines})).await; let b = serve(&hub, "L", "home.import", &json!({"lines": lines})).await;
        assert_eq!((a["took"].as_u64(), b["took"].as_u64()), (Some(1), Some(0)), "{a} {b}");
        use base64::Engine as _; let b64 = |x: &[u8]| base64::engine::general_purpose::STANDARD.encode(x);
        for (off, part) in [(0u64, &b"abc"[..]), (3, b"def"), (3, b"def")] { let r = serve(&hub, "L", "home.file", &json!({"root":"home","rel":"mail/x.txt","off":off,"b64":b64(part)})).await; assert_eq!(r["ok"], true, "{r}") }
        assert_eq!(std::fs::read(home.join("mail/x.txt")).unwrap(), b"abcdef", "the chunk sent again is written once");
    }

    #[tokio::test(flavor = "multi_thread")] async fn deliver_held_keeps_failed_items_on_disk() {
        use crate::api::{Caller, Fut, RpcHandler};
        struct DummyTurn(bool);
        impl RpcHandler for DummyTurn {
            fn methods(&self) -> &'static [&'static str] { &["turn.start"] }
            fn call<'a>(&'a self, _h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, _m: &'a str, _p: &'a Value) -> Fut<'a, Vec<Value>> {
                let ok = self.0;
                Box::pin(async move {
                    vec![if ok { json!({"t":"reply","id":id,"ok":true}) } else { json!({"t":"reply","id":id,"ok":false,"error":"refused"}) }]
                })
            }
        }
        let home = crate::plat::tmp::dir("hm-keep");
        let hub = Hub::start(crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        let path = held_path(&home);
        let held_item = json!({"thread":"t1","msg":"m1","text":"keep me"});
        let m = Moving { link: "L1".into(), threads: ["t1".to_string()].into_iter().collect(), held: vec![held_item.clone()], path: Some(path.clone()) };
        m.save();
        deliver_held(&hub, m.clone(), false).await;
        let saved: Moving = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved.held.len(), 1, "missing handler must retain held item");

        hub.register_rpc(Arc::new(DummyTurn(false)));
        deliver_held(&hub, m.clone(), false).await;
        let saved2: Moving = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved2.held.len(), 1, "failed turn.start must retain held item");

        let home2 = crate::plat::tmp::dir("hm-drop");
        let hub2 = Hub::start(crate::hub::Cfg { home: home2.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        hub2.register_rpc(Arc::new(DummyTurn(true)));
        let path2 = held_path(&home2);
        let m2 = Moving { link: "L1".into(), threads: ["t1".to_string()].into_iter().collect(), held: vec![held_item], path: Some(path2.clone()) };
        m2.save();
        deliver_held(&hub2, m2, false).await;
        assert!(!path2.exists(), "successful delivery removes held file");
    }

    #[test]
    fn active_move_expires_failed_and_keeps_running() {
        let moving = json!({"state":"moving","step":"copying","at":100});
        assert_eq!(active_move(&moving, 100 + FAILED_SHOWN_S + 10_000), Some(moving));
        let failed = json!({"state":"failed","note":"that machine is away","at":100});
        assert_eq!(active_move(&failed, 110), Some(failed.clone()));
        assert_eq!(active_move(&failed, 100 + FAILED_SHOWN_S), Some(failed.clone()));
        assert_eq!(active_move(&failed, 100 + FAILED_SHOWN_S + 1), None);
        assert_eq!(active_move(&json!({"state":"failed","note":"no ts"}), FAILED_SHOWN_S + 1), None);
        assert_eq!(active_move(&json!({"state":"done","at":100}), 110), None);
        assert_eq!(active_move(&json!({"state":"idle"}), 110), None);
        assert_eq!(active_move(&Value::Null, 110), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn failed_move_expires_and_dismiss_clears_state_and_setting() {
        let home = crate::plat::tmp::dir("hm-dismiss");
        let hub = Hub::start(
            crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();

        let ts = now_s();
        tell(&hub, "failed", "checking", "that machine is away").await;
        set_moving(&hub, json!({"to":"boat","state":"failed","why":"that machine is away","at":ts})).await;

        assert_eq!(job(&hub)["state"], "failed");
        assert_eq!(crate::net::home::now(&hub).await["moving"]["state"], "failed");
        assert_eq!(job_at(&hub, ts + FAILED_SHOWN_S + 1), Value::Null);

        let reply = HomeRpc.call(&hub, &Caller { gen: "test".into(), client: 1 }, &json!(7), "home.move.dismiss", &json!({})).await;
        assert_eq!(reply.len(), 1);
        assert_eq!(reply[0]["ok"], true);
        assert!(reply[0]["result"]["home"].is_object());
        assert!(reply[0]["result"]["home"].get("moving").is_none());
        assert_eq!(job(&hub), Value::Null);
        assert!(hub.setting("home.moving").await.unwrap_or_default().is_empty());
        assert!(hub.info_now().get("home.move").is_none());
        assert!(crate::net::home::now(&hub).await.get("moving").is_none());

        // Dismiss must not clobber an active in-flight move.
        tell(&hub, "moving", "copying", "boat").await;
        let active_reply = HomeRpc.call(&hub, &Caller { gen: "test".into(), client: 1 }, &json!(8), "home.move.dismiss", &json!({})).await;
        assert_eq!(active_reply[0]["result"]["home"]["moving"]["state"], "moving");

        *hub.home_move.state.lock().unwrap() = None;
        hub.home_move.warn.lock().unwrap().clear();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn warm_preflight_manifest_guard_and_stage_delta_handlers() {
        // 1. Different-commit hubs with compatible log_read_max >= 11 + proto overlap PASS!
        let st_compat = json!({
            "version": "0.18.0",
            "commit": "different-commit-sha",
            "log_read_max": 12,
            "proto": {"min": 3, "max": 4},
            "on_probation": false,
            "disk_mb": 4096,
            "mem_mb": 2048,
            "providers": {"claude": {"installed": true, "signed": "yes"}}
        });
        assert!(reasons("Lab Mac", ("0.17.0", "old-sha"), &st_compat, "claude", 512).is_empty());
        let v_ok = preflight_verdict("Lab Mac", &st_compat, 512, &["claude".into()]);
        assert!(v_ok.ready);

        // 2. Incompatible log_read_max (10 < 11) + probation + low disk:
        //    verdict.reasons carries structured codes + typed bytes + dot-spelled label_key,
        //    while legacy `reasons()` NEVER leaks raw dotted keys into user-visible sentences!
        let mut st_old = st_compat.clone();
        st_old["log_read_max"] = json!(10);
        st_old["on_probation"] = json!(true);
        st_old["disk_mb"] = json!(100);
        let v_old = preflight_verdict("Lab Mac", &st_old, 512, &["claude".into()]);
        assert!(!v_old.ready);
        assert!(v_old.reasons.iter().any(|r| r.reason_code == "presence.move.failed.log_too_old" && r.label_key == "presence.move.failed.log.too.old"));
        assert!(v_old.reasons.iter().any(|r| r.reason_code == "presence.move.failed.disk_full" && r.args.iter().any(|a| a.name == "needed" && a.as_kind.as_deref() == Some("bytes"))));

        let legacy_sentences = reasons("Lab Mac", ("0.17.0", "old-sha"), &st_old, "claude", 512);
        assert!(!legacy_sentences.is_empty());
        for s in &legacy_sentences {
            assert!(!s.starts_with("presence."), "raw key leaked into legacy reasons: {s}");
            assert!(!s.contains("presence.move.failed."), "raw key leaked into legacy reasons: {s}");
        }

        // 3. Handler-level checks: unsafe home.file paths rejected, bot.stage.delta stages cleanly,
        //    and sealed home.secret round-trips through custody::seal_secret_random + open_secret.
        let home = crate::plat::tmp::dir("hm-warm-handlers");
        let hub = Hub::start(
            crate::hub::Cfg { home: home.to_path_buf(), version: "0.17.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();

        let bad_trav = serve(&hub, "L", "home.file", &json!({"root":"home","rel":"../secrets/vault.json","off":0,"b64":"YWJj"})).await;
        assert_eq!(bad_trav["ok"], false);
        assert_eq!(bad_trav["reason_code"], "presence.move.failed.unsafe_path");

        let bad_sym = serve(&hub, "L", "home.file", &json!({"root":"home","rel":"mail/link.txt","is_symlink":true,"off":0,"b64":"YWJj"})).await;
        assert_eq!(bad_sym["ok"], false);
        assert_eq!(bad_sym["reason_code"], "presence.move.failed.unsafe_path");

        let line = r#"{"$":"RecallNoted","n":1}"#.to_string();
        let h1 = botmove::chain_hash("", &line);
        let delta = botmove::JournalDelta {
            bid: "B01HANDLER".into(),
            from_seq: 0,
            prev_hash: String::new(),
            lines: vec![line],
            end_seq: 1,
            end_hash: h1.clone(),
        };
        let staged = serve(&hub, "L", "bot.stage.delta", &serde_json::to_value(&delta).unwrap()).await;
        assert_eq!(staged["ok"], true, "{staged}");
        assert_eq!(staged["seq"], 1);
        assert_eq!(staged["hash"], h1);

        // Sealed secret via custody::seal_secret_random:
        // 1. Without a paired peer_secret -> refused with structured `presence.move.failed.not_paired`.
        let fake_link_key = custody::derive_sealing_key(b"L", "");
        let fake_env = custody::seal_secret_random(&fake_link_key, "B01", 1, "test-sec", b"val").unwrap();
        let unpaired = serve(&hub, "L", "home.secret", &json!({"name": "test-sec", "purpose": "test", "sealed": fake_env})).await;
        assert_eq!(unpaired["ok"], false);
        assert_eq!(unpaired["reason_code"], "presence.move.failed.not_paired");
        assert_eq!(unpaired["label_key"], "presence.move.failed.not.paired");

        // 2. With a real paired peer_secret on disk: sealing with public `link.as_bytes()` is REJECTED,
        //    while sealing with the real `peer_secret` opens cleanly!
        let peer_sec_val = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        assert!(crate::net::botnet::peer_save(&home, "L", peer_sec_val));
        let wrong_key_env = custody::seal_secret_random(&fake_link_key, "B01", 1, "test-sec", b"val").unwrap();
        let rejected_public_link = serve(&hub, "L", "home.secret", &json!({"name": "test-sec", "purpose": "test", "sealed": wrong_key_env})).await;
        assert_eq!(rejected_public_link["ok"], false, "sealing with public link id must be rejected");

        let real_key = custody::derive_sealing_key(peer_sec_val.as_bytes(), "");
        let good_env = custody::seal_secret_random(&real_key, "B01", 1, "test-sec", b"val").unwrap();
        let opened = custody::open_secret(&real_key, &good_env, "B01", 1, "test-sec").unwrap();
        assert_eq!(opened, b"val");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_hub_warm_move_e2e_verifies_sealed_secret_staged_delta_and_blocked_preflight() {
        use crate::net::{
            farstore::FarStore,
            farsync::FarSync,
            peering::tests::{know, link_by_code, node_extra},
            peerws,
        };
        use std::time::Duration;

        // Spin up two linked hubs (source A -> target B) over a real persistent /far/ws socket.
        let a = node_extra("warm-e2e-a", false, false, None).await;
        let b = node_extra("warm-e2e-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link_id = link_by_code(&b, &a).await;

        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        a.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sa.clone(), false)));
        b.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sb.clone(), false)));
        peerws::start(&a.hub, sa.clone());
        peerws::start(&b.hub, sb.clone());

        let lb = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_b = lb.local_addr().unwrap().port();
        let url_b = format!("http://127.0.0.1:{port_b}");
        let hb_srv = b.hub.clone();
        let srv = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = lb.accept().await else { break };
                let h = hb_srv.clone();
                tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; });
            }
        });
        let conn = tokio::spawn(peerws::connect_outbound(a.hub.clone(), sa.clone(), link_id.clone(), url_b));
        for _ in 0..50 {
            if peerws::connected(&a.home, &link_id) && peerws::connected(&b.home, &link_id) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert!(peerws::connected(&a.home, &link_id) && peerws::connected(&b.home, &link_id));

        // 1. Blocked preflight: target with insufficient log_read_max returns structured verdict + label_key
        //    over /far/ws while source stays home.
        let (c_state, b_state) = a.hub.far_raw(&link_id, "home.state", &json!({})).await;
        assert_eq!(c_state, 200, "{b_state}");
        let target_state: Value = serde_json::from_str::<Value>(&b_state).unwrap()["result"].clone();
        let mut blocked_state = target_state.clone();
        blocked_state["log_read_max"] = json!(10);
        let verdict = preflight_verdict("Target Mac", &blocked_state, 256, &[]);
        assert!(!verdict.ready);
        assert_eq!(verdict.reasons[0].reason_code, "presence.move.failed.log_too_old");
        assert_eq!(verdict.reasons[0].label_key, "presence.move.failed.log.too.old");

        // 2. Sealed secret transfer over live /far/ws using real paired peer_secret (no plaintext on wire!).
        let peer_sec = crate::net::botnet::peer_secret(&a.home, &link_id);
        assert!(!peer_sec.is_empty(), "paired hubs have shared peer_secret");
        let target_mid = target_state["mid"].as_str().unwrap_or("");
        let sealing_key = custody::derive_sealing_key(peer_sec.as_bytes(), target_mid);
        let env = custody::seal_secret_random(&sealing_key, "B01E2E", 1, "api-key", b"super-secret-val").unwrap();
        let wire_json = json!({"name": "api-key", "purpose": "e2e", "sealed": env});
        assert!(!wire_json.to_string().contains("super-secret-val"), "plaintext secret must never appear on wire");
        let (c_sec, b_sec) = a.hub.far_raw(&link_id, "home.secret", &wire_json).await;
        assert_eq!(c_sec, 200, "{b_sec}");
        let sec_rep: Value = serde_json::from_str(&b_sec).unwrap();
        assert_eq!(sec_rep["ok"], true, "target B opened sealed custody envelope over /far/ws: {sec_rep}");

        // 3. Incremental hash-chained delta staging over live /far/ws (`bot.stage.delta`).
        let jl1 = r#"{"$":"RecallNoted","n":1,"text":"warm delta 1"}"#.to_string();
        let h1 = botmove::chain_hash("", &jl1);
        let delta = botmove::JournalDelta {
            bid: "B01E2E".into(),
            from_seq: 0,
            prev_hash: String::new(),
            lines: vec![jl1],
            end_seq: 1,
            end_hash: h1.clone(),
        };
        let (c_delta, b_delta) = a.hub.far_raw(&link_id, "bot.stage.delta", &serde_json::to_value(&delta).unwrap()).await;
        assert_eq!(c_delta, 200, "{b_delta}");
        let delta_rep: Value = serde_json::from_str(&b_delta).unwrap();
        assert_eq!(delta_rep["ok"], true, "{delta_rep}");
        assert_eq!(delta_rep["seq"], 1, "{delta_rep}");
        assert_eq!(delta_rep["hash"], h1, "{delta_rep}");
        assert!(b.home.join("bots-staged").join("B01E2E").join("journal.jsonl").exists());

        conn.abort();
        srv.abort();
    }

    #[tokio::test]
    async fn two_hub_enterprise_sync_unblocks_revoked_cloud_hub_over_far_ws() {
        use crate::enterprise::policy;
        use crate::net::{
            enterprise_hub,
            farstore::FarStore,
            farsync::FarSync,
            peering::tests::{know, link_by_code, node_extra},
            peerws,
        };
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        // Tiny mock Enterprise control plane on loopback returning /v1/me (200) and /v1/policy (404).
        let mock_l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_url = format!("http://127.0.0.1:{}", mock_l.local_addr().unwrap().port());
        let mock_srv = tokio::spawn(async move {
            for _ in 0..4 {
                let Ok((mut s, _)) = mock_l.accept().await else { break };
                let mut buf = [0u8; 2048];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let resp = if req.contains("GET /v1/me ") {
                    let body = r#"{"email":"person@example.com","tenantName":"Acme","role":"org_admin"}"#;
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string()
                };
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let a = node_extra("ent-sync-a", false, false, None).await;
        let b = node_extra("ent-sync-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link_id = link_by_code(&b, &a).await;

        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        a.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sa.clone(), false)));
        b.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sb.clone(), false)));
        peerws::start(&a.hub, sa.clone());
        peerws::start(&b.hub, sb.clone());

        let lb = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url_b = format!("http://127.0.0.1:{}", lb.local_addr().unwrap().port());
        let hb_srv = b.hub.clone();
        let srv = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = lb.accept().await else { break };
                let h = hb_srv.clone();
                tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; });
            }
        });
        let conn = tokio::spawn(peerws::connect_outbound(a.hub.clone(), sa.clone(), link_id.clone(), url_b));
        for _ in 0..50 {
            if peerws::connected(&a.home, &link_id) && peerws::connected(&b.home, &link_id) { break; }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert!(peerws::connected(&a.home, &link_id) && peerws::connected(&b.home, &link_id));

        // Hub A (desktop) has an active Enterprise session; Hub B (Cloud Hub) has an expired/revoked session blocking turns.
        enterprise_hub::write_credentials(&a.home, &mock_url, "bpe_u_desktop_fresh").unwrap();
        let resolved = policy::resolve_policy(None, None, crate::hub::now_ms());
        policy::set_active(&a.home, resolved);

        enterprise_hub::write_credentials(&b.home, &mock_url, "bpe_u_stale_revoked").unwrap();
        policy::set_revoked(&b.home, "Sign-in expired or token revoked.");
        assert!(policy::state_for(&b.home).check_rpc("turn.start", &json!({"thread":"t1","text":"hi"})).is_err(), "revoked Cloud Hub must block turn.start before sync");

        // Hub A pushes its active session over live /far/ws -> Hub B recovers automatically to Active and allows turn.start.
        enterprise_hub::push_to_link(&a.hub, &link_id).await;
        assert!(matches!(policy::state_for(&b.home), policy::PolicyState::Active(_)), "Hub B must transition Revoked -> Active after enterprise.sync");
        assert!(policy::state_for(&b.home).check_rpc("turn.start", &json!({"thread":"t1","text":"hi"})).is_ok(), "Hub B must allow turn.start after enterprise.sync");
        let synced = crate::enterprise::read_secrets(&b.home).expect("Hub B should have synced secrets/enterprise.json");
        assert_eq!((synced.url, synced.token), (mock_url, "bpe_u_desktop_fresh".to_string()));

        policy::clear(&a.home);
        policy::clear(&b.home);
        conn.abort();
        srv.abort();
        mock_srv.abort();
    }

    #[test]
    fn streaming_store_helpers_match_full_log_carry_and_providers() {
        let d = crate::plat::tmp::dir("homemove-stream-parity");
        let p = d.join("events.jsonl");
        let img = "cd".repeat(32);
        let mut raw = Vec::new();
        raw.push(l(json!({"$":"ProjectCreated","id":"p1","title":"Board","at":1})));
        raw.push(l(json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"layout","provider":"grok","at":1})));
        raw.push(l(json!({"$":"ThreadCreated","id":"tb","project":"","title":"Bub","provider":"claude","at":1})));
        raw.push(l(json!({"$":"ThreadCreated","id":"tc","project":"","title":"Bot2","provider":"claude","at":1})));
        // non-first-key "$" JSON to exercise fallback path when event_type() returns None
        raw.push(r#"{"id":"tc","$":"ProviderSet","provider":"codex","model":"","at":2}"#.to_string());
        raw.push(l(json!({"$":"BotSet","id":"b1","name":"Bub","thread":"tb","at":1})));
        raw.push(l(json!({"$":"UberSet","bot":"b1","uid":"u1","at":1})));
        raw.push(l(json!({"$":"HookSet","id":"h1","bot":"b1","name":"Hook1","revoked":false,"at":2})));
        raw.push(l(json!({"$":"HookSet","id":"h2","bot":"b1","name":"Hook2","revoked":false,"at":2})));
        raw.push(l(json!({"$":"HookSet","id":"h2","bot":"b1","name":"","revoked":true,"at":3})));
        raw.push(l(json!({"$":"UberOp","uid":"u1","op":"{\"a\":1}","at":4})));
        // >4096 lines to cross chunk boundaries
        for i in 0..4200 {
            if i % 2 == 0 {
                raw.push(l(json!({"$":"MessagePosted","thread":"t1","msg":format!("md{i}"),"text":"desk","at":10 + i})));
            } else {
                raw.push(l(json!({"$":"MessagePosted","thread":"tb","msg":format!("mb{i}"),"text":"bot","images":[img.clone()],"at":10 + i})));
            }
        }
        raw.push(l(json!({"$":"UberOp","uid":"u1","op":"{\"a\":2}","at":5000})));
        std::fs::write(&p, raw.iter().map(|s| format!("{s}\n")).collect::<String>()).unwrap();

        let store = crate::store::Store::open(&p).unwrap();
        let all = store.all();
        let expected_c = carry(&all, 999);
        let expected_ops = uber_lines(&all, "u1");
        let (got_c, got_ops) = carry_from_store(&store, 0, store.len(), "u1", 999).unwrap();

        assert_eq!(got_c.lines, expected_c.lines);
        assert_eq!(got_c.bots, expected_c.bots);
        assert_eq!(got_c.rooms, expected_c.rooms);
        assert_eq!(got_c.hooks, expected_c.hooks);
        assert_eq!(got_c.uber, expected_c.uber);
        assert_eq!(got_c.revive, expected_c.revive);
        assert_eq!(got_c.retire, expected_c.retire);
        assert_eq!(got_c.hashes, expected_c.hashes);
        assert_eq!(got_ops, expected_ops);

        assert_eq!(hooks_from_store(&store), expected_c.hooks);
        let (got_bytes, got_provs) = providers_and_bytes_from_store(&store);
        let expected_bytes: u64 = all.iter().map(|s| s.len() as u64 + 1).sum();
        assert_eq!(got_bytes, expected_bytes);
        assert_eq!(got_provs, providers_of(&all));
        assert_eq!(seen_hashes_from_store(&store).len(), all.len());
    }

    #[test]
    fn homemove_model_page_and_ckpt_stay_exact_across_zstd_compaction() {
        let d = crate::plat::tmp::dir("homemove-compact-e2e");
        let p = d.join("events.jsonl");
        let img = "ef".repeat(32);
        let pad = "payload_padding_".repeat(16);
        let mut raw = Vec::new();
        raw.push(l(json!({"$":"ProjectCreated","id":"p1","title":"Board","at":1})));
        raw.push(l(json!({"$":"ThreadCreated","id":"t1","project":"p1","title":"desk","provider":"grok","at":1})));
        raw.push(l(json!({"$":"ThreadCreated","id":"tb","project":"","title":"Bub","provider":"claude","at":1})));
        raw.push(l(json!({"$":"BotSet","id":"b1","name":"Bub","thread":"tb","at":1})));
        raw.push(l(json!({"$":"UberSet","bot":"b1","uid":"u1","at":1})));
        raw.push(l(json!({"$":"HookSet","id":"h1","bot":"b1","name":"Hook1","revoked":false,"at":2})));
        for i in 0..300u64 {
            let th = if i % 3 == 0 { "t1" } else { "tb" };
            raw.push(l(json!({"$":"MessagePosted","thread":th,"msg":format!("m{i}"),"role":if i%2==0 {"user"} else {"assistant"},"text":format!("msg-{i} {pad}"),"images":[img.clone()],"at":10 + i})));
            if i % 50 == 0 {
                raw.push(l(json!({"$":"UberOp","uid":"u1","op":format!("{{\"i\":{i}}}"),"at":10 + i})));
            }
        }
        std::fs::write(&p, raw.iter().map(|s| format!("{s}\n")).collect::<String>()).unwrap();

        let s_before = crate::store::Store::open(&p).unwrap();
        let n_before = s_before.len();
        let fp_before = crate::ckpt::fingerprint(&s_before, n_before);
        let m_before = crate::model::Model::open(&s_before).unwrap();
        let _ = m_before.save(&s_before);
        let page_tb_before = m_before.page(&s_before, "tb", 0, 40).unwrap();
        let page_t1_before = m_before.page(&s_before, "t1", 0, 40).unwrap();
        let (carry_before, ops_before) = carry_from_store(&s_before, 0, n_before, "u1", 555).unwrap();
        let (bytes_before, provs_before) = providers_and_bytes_from_store(&s_before);
        let hooks_before = hooks_from_store(&s_before);
        let hashes_before = seen_hashes_from_store(&s_before);

        // Compact into multiple zstd segments + hot tail
        let cfg = crate::store::archive::CompactConfig {
            trigger_bytes: 24_000,
            hot_target_bytes: 12_000,
            segment_bytes: 16_000,
            frame_bytes: 4_096,
            min_archive_bytes: 8_000,
        };
        let rep = s_before.compact(&cfg).unwrap();
        assert!(rep.compacted && rep.segments_written >= 2, "{rep:?}");

        // Reopen cold and verify 100% parity across Model::page, ckpt::fingerprint, and homemove streaming
        let s_after = crate::store::Store::open(&p).unwrap();
        assert_eq!(s_after.len(), n_before);
        assert_eq!(crate::ckpt::fingerprint(&s_after, n_before), fp_before);
        assert!(s_after.archive_stats().archived_lines > 150);

        let m_after = crate::model::Model::open(&s_after).unwrap();
        let page_tb_after = m_after.page(&s_after, "tb", 0, 40).unwrap();
        let page_t1_after = m_after.page(&s_after, "t1", 0, 40).unwrap();
        assert_eq!(page_tb_after.rows.len(), page_tb_before.rows.len());
        for (a, b) in page_tb_after.rows.iter().zip(page_tb_before.rows.iter()) {
            assert_eq!((a.seq, &a.id, &a.text), (b.seq, &b.id, &b.text));
        }
        assert_eq!(page_t1_after.rows.len(), page_t1_before.rows.len());
        for (a, b) in page_t1_after.rows.iter().zip(page_t1_before.rows.iter()) {
            assert_eq!((a.seq, &a.id, &a.text), (b.seq, &b.id, &b.text));
        }

        let (carry_after, ops_after) = carry_from_store(&s_after, 0, s_after.len(), "u1", 555).unwrap();
        assert_eq!(carry_after.lines, carry_before.lines);
        assert_eq!(carry_after.bots, carry_before.bots);
        assert_eq!(carry_after.hooks, carry_before.hooks);
        assert_eq!(carry_after.hashes, carry_before.hashes);
        assert_eq!(ops_after, ops_before);
        assert_eq!(providers_and_bytes_from_store(&s_after), (bytes_before, provs_before));
        assert_eq!(hooks_from_store(&s_after), hooks_before);
        assert_eq!(seen_hashes_from_store(&s_after), hashes_before);
    }

    /// Real-log end-to-end compaction, parity, latency, search.bin, and homemove benchmark.
    /// Run against a read-only copy in `$BP_TMP` (NEVER live home):
    ///   BP_BENCH_DIR=$BP_TMP/events-compact-bench scripts/cargo-q test --offline --profile fast bench_real_3_5gb_compaction_parity_and_latency -- --ignored --nocapture
    #[test]
    #[ignore]
    fn bench_real_3_5gb_compaction_parity_and_latency() {
        use std::time::Instant;
        let Ok(bench_dir) = std::env::var("BP_BENCH_DIR") else { return };
        let base = PathBuf::from(&bench_dir);
        let orig_log = base.join("orig/events.jsonl");
        let work_dir = base.join("compacted");
        let _ = std::fs::remove_dir_all(&work_dir);
        std::fs::create_dir_all(&work_dir).unwrap();
        let work_log = work_dir.join("events.jsonl");
        std::fs::copy(&orig_log, &work_log).unwrap();

        let rss_mb = || -> f64 {
            std::fs::read_to_string("/proc/self/status").ok()
                .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()))
                .unwrap_or(0) as f64 / 1024.0
        };

        // 1. Open uncompacted copy
        let t0 = Instant::now();
        let s_before = crate::store::Store::open(&work_log).unwrap();
        let open_before_s = t0.elapsed().as_secs_f64();
        let n = s_before.len();
        let bad_before = s_before.bad;
        let fp_before = crate::ckpt::fingerprint(&s_before, n);
        let hot_before = std::fs::metadata(&work_log).unwrap().len();

        // Stream hash of every logical line before compaction
        let mut fnv_before = 0xcbf29ce484222325u64;
        for a in (0..n).step_by(4096) {
            for l in s_before.range(a, (a + 4096).min(n)).unwrap() {
                for &b in l.as_bytes() { fnv_before ^= b as u64; fnv_before = fnv_before.wrapping_mul(0x100000001b3); }
                fnv_before ^= b'\n' as u64; fnv_before = fnv_before.wrapping_mul(0x100000001b3);
            }
        }

        // Baseline model + checkpoints + search.bin + homemove
        let t_m0 = Instant::now();
        let m_before = crate::model::Model::open(&s_before).unwrap();
        let model_before_s = t_m0.elapsed().as_secs_f64();
        let _ = m_before.save(&s_before);
        let _ = s_before.save_index();

        // Pick 20 oldest threads with messages (guaranteed to live in archived zstd segments)
        let mut by_age: Vec<(u64, String)> = m_before.threads.iter()
            .filter(|(_, t)| !t.deleted && t.activity > 0)
            .map(|(id, t)| (t.activity, id.clone()))
            .collect();
        by_age.sort_unstable();
        let mut archived_threads: Vec<String> = Vec::new();
        let mut sample_pages_before: Vec<Vec<(u64, String)>> = Vec::new();
        for (_, th) in by_age {
            if let Ok(pg) = m_before.page(&s_before, &th, 0, 30) {
                if !pg.rows.is_empty() && pg.rows.last().unwrap().seq < (n as u64 / 2) {
                    archived_threads.push(th);
                    sample_pages_before.push(pg.rows.into_iter().map(|r| (r.seq, r.text)).collect());
                    if archived_threads.len() >= 20 { break }
                }
            }
        }

        let t_hm0 = Instant::now();
        let (bytes_before, provs_before) = providers_and_bytes_from_store(&s_before);
        let hm_prov_before_s = t_hm0.elapsed().as_secs_f64();
        let t_c0 = Instant::now();
        let (carry_before, _) = carry_from_store(&s_before, 0, n, "", 1_796_500_000).unwrap();
        let hm_carry_before_s = t_c0.elapsed().as_secs_f64();

        eprintln!("BENCH_BEFORE: hot_bytes={hot_before} ({:.1} MiB) lines={n} bad={bad_before} open_s={open_before_s:.2} model_s={model_before_s:.2} hm_prov_s={hm_prov_before_s:.2} hm_carry_s={hm_carry_before_s:.2} carry_lines={} rss_mb={:.1}",
            hot_before as f64 / 1048576.0, carry_before.lines.len(), rss_mb());

        // 2. Run rolling compaction with default config (trigger 96 MiB, hot target 48 MiB, 64 MiB segs, 256 KiB frames)
        let t_cmp = Instant::now();
        let rep = s_before.compact(&crate::store::archive::CompactConfig::default()).unwrap();
        let compact_s = t_cmp.elapsed().as_secs_f64();
        assert!(rep.compacted);
        assert!(rep.hot_bytes_after < 100 * 1024 * 1024, "hot tail must be <100 MiB, got {}", rep.hot_bytes_after);
        let _ = s_before.save_index();
        drop(m_before);
        drop(s_before);

        // 3. Reopen compacted Store cold
        let t_open2 = Instant::now();
        let s_after = crate::store::Store::open(&work_log).unwrap();
        let open_after_s = t_open2.elapsed().as_secs_f64();
        let stats = s_after.archive_stats();
        assert_eq!(s_after.len(), n, "line count parity");
        assert_eq!(s_after.bad, bad_before, "bad line count parity");
        assert_eq!(crate::ckpt::fingerprint(&s_after, n), fp_before, "ckpt::fingerprint parity");

        // Full 3.8M-line logical content parity
        let t_par = Instant::now();
        let mut fnv_after = 0xcbf29ce484222325u64;
        for a in (0..n).step_by(4096) {
            for l in s_after.range(a, (a + 4096).min(n)).unwrap() {
                for &b in l.as_bytes() { fnv_after ^= b as u64; fnv_after = fnv_after.wrapping_mul(0x100000001b3); }
                fnv_after ^= b'\n' as u64; fnv_after = fnv_after.wrapping_mul(0x100000001b3);
            }
        }
        let parity_scan_s = t_par.elapsed().as_secs_f64();
        assert_eq!(fnv_after, fnv_before, "100% byte-for-byte logical stream parity failed!");

        // Model reload (checkpoint hit) + archived thread page parity + latency
        let t_m1 = Instant::now();
        let m_after = crate::model::Model::open(&s_after).unwrap();
        let model_after_s = t_m1.elapsed().as_secs_f64();

        let mut page_cold_us = Vec::new();
        for (idx, th) in archived_threads.iter().enumerate() {
            let t = Instant::now();
            let pg = m_after.page(&s_after, th, 0, 30).unwrap();
            page_cold_us.push(t.elapsed().as_micros() as u64);
            let got: Vec<(u64, String)> = pg.rows.into_iter().map(|r| (r.seq, r.text)).collect();
            assert_eq!(got, sample_pages_before[idx], "archived thread page mismatch for {th}");
        }
        let mut page_warm_us = Vec::new();
        for th in &archived_threads {
            let t = Instant::now();
            let _ = m_after.page(&s_after, th, 0, 30).unwrap();
            page_warm_us.push(t.elapsed().as_micros() as u64);
        }
        page_cold_us.sort_unstable();
        page_warm_us.sort_unstable();

        // Random single-line archived read latency (200 deterministic indices across archived prefix)
        let arch_n = stats.archived_lines.max(1);
        let mut get_cold_us = Vec::new();
        let mut x = 0x9e3779b97f4a7c15u64;
        for _ in 0..200 {
            x ^= x << 13; x ^= x >> 7; x ^= x << 17;
            let li = (x as usize) % arch_n;
            let t = Instant::now();
            let _ = s_after.get(li).unwrap();
            get_cold_us.push(t.elapsed().as_micros() as u64);
        }
        get_cold_us.sort_unstable();

        // Homemove streaming parity on compacted store
        let t_hm1 = Instant::now();
        let (bytes_after, provs_after) = providers_and_bytes_from_store(&s_after);
        let hm_prov_after_s = t_hm1.elapsed().as_secs_f64();
        assert_eq!((bytes_after, provs_after), (bytes_before, provs_before));

        let p50 = |v: &[u64]| v.get(v.len() / 2).copied().unwrap_or(0);
        let p95 = |v: &[u64]| v.get(v.len() * 95 / 100).copied().unwrap_or(0);
        let p99 = |v: &[u64]| v.get(v.len() * 99 / 100).copied().unwrap_or(0);
        let ratio = stats.archived_raw_bytes as f64 / stats.archived_zst_bytes.max(1) as f64;
        eprintln!("BENCH_AFTER: compact_s={compact_s:.2} segs={} archived_lines={} hot_lines={} hot_bytes={} ({:.1} MiB) arch_raw_mb={:.1} arch_zst_mb={:.1} ratio={ratio:.2}x open_s={open_after_s:.3} model_ckpt_s={model_after_s:.3} parity_scan_s={parity_scan_s:.2} hm_prov_s={hm_prov_after_s:.2} rss_mb={:.1}",
            stats.segments, stats.archived_lines, stats.hot_lines, stats.hot_bytes, stats.hot_bytes as f64 / 1048576.0,
            stats.archived_raw_bytes as f64 / 1048576.0, stats.archived_zst_bytes as f64 / 1048576.0, rss_mb());
        eprintln!("BENCH_LATENCY_US: get_200(p50={}, p95={}, p99={}) page_cold_20(p50={}, p95={}, p99={}) page_warm_20(p50={}, p95={}, p99={})",
            p50(&get_cold_us), p95(&get_cold_us), p99(&get_cold_us),
            p50(&page_cold_us), p95(&page_cold_us), p99(&page_cold_us),
            p50(&page_warm_us), p95(&page_warm_us), p99(&page_warm_us));
    }

    struct DummyInbox;
    impl crate::bots::Inbox for DummyInbox {
        fn deliver<'a>(&'a self, _t: &'a str, _m: &'a str, _tx: &'a str, _o: Option<(String, String, String)>) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn stop<'a>(&'a self, _t: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
        fn ride<'a>(&'a self, _t: &'a str, _id: &'a str, _tx: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn note<'a>(&'a self, _t: &'a str, _id: &'a str, _tx: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
    }

    #[test]
    fn target_uber_error_adopts_empty_default_and_protects_used_uberbot() {
        // No uberbot on target: allowed.
        assert_eq!(target_uber_error("bot-home", &json!({"uber": "", "uber_empty": true, "uber_used": ""}), false), None);

        // Untouched/empty default uberbot on target: seamlessly adopted.
        assert_eq!(target_uber_error("bot-home", &json!({"uber": "b1", "uber_empty": true, "uber_used": ""}), false), None);

        // Active/used uberbot on target: protected by default with a clear summary.
        let used_st = json!({"uber": "b1", "uber_empty": false, "uber_used": "3 messages, 1 routine"});
        let err = target_uber_error("bot-home", &used_st, false).expect("used uberbot must be protected");
        assert!(err.contains("bot-home already has an active Uberbot (3 messages, 1 routine)"), "{err}");
        assert!(err.contains("replace"), "{err}");

        // Explicit replace=true overrides the guard.
        assert_eq!(target_uber_error("bot-home", &used_st, true), None);

        // Older target without `uber_empty` field: protected by default with update guidance.
        let old_st = json!({"uber": "b1"});
        let old_err = target_uber_error("bot-home", &old_st, false).expect("legacy uberbot must be protected");
        assert!(old_err.contains("update bot-home"), "{old_err}");
        assert_eq!(target_uber_error("bot-home", &old_st, true), None);

        // Pure classifier checks.
        assert!(classify_uber(String::new(), 5, 2, 1, 1, 1, 1, true, true).empty);
        assert!(classify_uber("b1".into(), 0, 0, 0, 0, 0, 0, false, false).empty);
        let u = classify_uber("b1".into(), 1, 1, 2, 1, 3, 1, true, true);
        assert!(!u.empty);
        assert_eq!(u.used, "1 message, 1 other bot, 2 rooms, 1 routine, 3 memories, 1 webhook, a custom space, a custom persona");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn home_finish_replaces_untouched_default_uberbot_cleanly() {
        let home = crate::plat::tmp::dir("hm-empty-uber");
        let hub = Hub::start(
            crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let bots = crate::bots::Bots::start_with(hub.clone(), Arc::new(DummyInbox)).await;

        // Seed target with an untouched default Bub uberbot + a system restart wake and failed activity (zero human/assistant messages).
        hub.commit_many(&[
            json!({"$":"ThreadCreated","id":"t-old","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
            json!({"$":"BotSet","id":"b-old","name":"Bub","thread":"t-old","look":8,"persona":"","at":1}),
            json!({"$":"UberSet","bot":"b-old","uid":"u-old","at":1}),
            json!({"$":"MessagePosted","thread":"t-old","msg":"sys1","role":"system","text":"You were restarted.","at":2}),
            json!({"$":"ActivityLogged","thread":"t-old","act":"a1","tone":"error","kind":"error","summary":"No AI provider connected","at":3}),
        ]).await.unwrap();

        let st = serve(&hub, "L1", "home.state", &json!({})).await;
        assert_eq!(st["ok"], true, "{st}");
        assert_eq!(st["uber"], "b-old");
        assert_eq!(st["uber_empty"], true, "system wake / error activity alone must still count as untouched: {st}");
        assert_eq!(st["uber_used"], "");
        assert_eq!(target_uber_error("bot-home", &st, false), None);

        // Simulate home.import of the incoming home (which has its own Bub, a second bot, a memory, and user messages).
        let incoming_lines = vec![
            l(json!({"$":"ThreadCreated","id":"t-src","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":10})),
            l(json!({"$":"BotSet","id":"b-src","name":"Bub","thread":"t-src","look":8,"persona":"helpful","at":10})),
            l(json!({"$":"MessagePosted","thread":"t-src","msg":"m-src","role":"user","text":"hello from desktop","at":11})),
            l(json!({"$":"BotSet","id":"b-helper","name":"Scout","thread":"t-helper","look":7,"persona":"","at":12})),
            l(json!({"$":"MemorySaved","bot":"b-src","key":"pref","kind":"user","text":"likes tea","tags":"","at":13})),
        ];
        let imp = serve(&hub, "L1", "home.import", &json!({"lines": incoming_lines})).await;
        assert_eq!(imp["ok"], true, "{imp}");

        // home.finish with replace=false must succeed, retire b-old + t-old, and activate b-src without duplicate Bub bots.
        let revive = vec![
            json!({"$":"BotSet","id":"b-src","name":"Bub","thread":"t-src","look":8,"persona":"helpful","at":20}),
            json!({"$":"BotSet","id":"b-helper","name":"Scout","thread":"t-helper","look":7,"persona":"","at":20}),
            json!({"$":"UberSet","bot":"b-src","uid":"u-src","at":20}),
        ];
        let fin = serve(&hub, "L1", "home.finish", &json!({"revive": revive, "leaseTerm": 2, "hooks": [], "replace": false})).await;
        assert_eq!(fin["ok"], true, "home.finish must seamlessly replace untouched default uberbot: {fin}");

        let w = bots.world().await;
        assert_eq!(w.uber_bot(), "b-src");
        assert!(!w.live("b-old"), "old untouched default uberbot must be deleted");
        assert!(w.live("b-src") && w.live("b-helper"));
        drop(w);
        assert!(hub.model().await.threads.get("t-old").is_some_and(|t| t.deleted), "old empty uberbot thread must be deleted");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn home_state_and_finish_protect_used_uberbot_unless_replace_is_true() {
        let home = crate::plat::tmp::dir("hm-used-uber");
        let hub = Hub::start(
            crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let bots = crate::bots::Bots::start_with(hub.clone(), Arc::new(DummyInbox)).await;

        // Seed target with a real, used uberbot (a human message + a second custom bot).
        hub.commit_many(&[
            json!({"$":"ThreadCreated","id":"t-used","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
            json!({"$":"BotSet","id":"b-used","name":"Bub","thread":"t-used","look":8,"persona":"","at":1}),
            json!({"$":"UberSet","bot":"b-used","uid":"u-used","at":1}),
            json!({"$":"MessagePosted","thread":"t-used","msg":"u1","role":"user","text":"keep my history","at":2}),
            json!({"$":"BotSet","id":"b-extra","name":"Ada","thread":"t-ada","look":31,"persona":"","at":3}),
        ]).await.unwrap();

        let st = serve(&hub, "L1", "home.state", &json!({})).await;
        assert_eq!(st["ok"], true, "{st}");
        assert_eq!(st["uber"], "b-used");
        assert_eq!(st["uber_empty"], false, "used uberbot must NOT be marked empty: {st}");
        let used = st["uber_used"].as_str().unwrap_or("");
        assert!(used.contains("1 message") && used.contains("1 other bot"), "{st}");
        assert!(target_uber_error("bot-home", &st, false).is_some());

        let revive = vec![
            json!({"$":"BotSet","id":"b-src","name":"Bub","thread":"t-src","look":8,"persona":"","at":20}),
            json!({"$":"UberSet","bot":"b-src","uid":"u-src","at":20}),
        ];
        // Default (replace=false) must refuse and keep b-used intact.
        let refused = serve(&hub, "L1", "home.finish", &json!({"revive": revive, "leaseTerm": 2, "hooks": [], "replace": false})).await;
        assert_eq!(refused["ok"], false, "used uberbot must be refused by default: {refused}");
        assert!(refused["error"].as_str().unwrap_or("").contains("active Uberbot"), "{refused}");
        assert_eq!(bots.world().await.uber_bot(), "b-used");

        // Explicit replace=true succeeds and cleans up b-used and b-extra.
        let replaced = serve(&hub, "L1", "home.finish", &json!({"revive": revive, "leaseTerm": 2, "hooks": [], "replace": true})).await;
        assert_eq!(replaced["ok"], true, "explicit replace=true must succeed: {replaced}");
        let w = bots.world().await;
        assert_eq!(w.uber_bot(), "b-src");
        assert!(!w.live("b-used") && !w.live("b-extra"));
        assert!(w.live("b-src"));
    }

    #[test]
    fn rows_offers_replace_and_move_button_when_target_has_active_uberbot() {
        let offer = json!([{"id": "p1", "name": "bot-home", "state": "paired"}]);
        let mv = json!({
            "state": "failed",
            "step": "checking",
            "note": "bot-home already has an active Uberbot (2 messages). Remove it on bot-home first, or use Replace and move.",
            "link": "p1",
            "to": "bot-home",
            "replace_needed": true
        }).to_string();
        let rs = rows(true, "", &mv, &offer);
        let err_row = rs.iter().find(|r| r["label"] == "Uberbot move").expect("Uberbot move row");
        assert_eq!(err_row["tone"], "bad");
        assert_eq!(
            err_row["buttons"],
            json!([
                {"label": "Replace and move to bot-home", "action": "machine-home-replace", "value": "p1", "on": true},
                {"label": "Dismiss", "action": "machine-home-dismiss", "value": "dismiss", "on": false}
            ])
        );

        // Other failures (without replace_needed) must NOT show a replace button.
        let other = json!({"state": "failed", "step": "checking", "note": "disk full", "link": "p1", "to": "bot-home"}).to_string();
        let rs_other = rows(true, "", &other, &offer);
        let err_other = rs_other.iter().find(|r| r["label"] == "Uberbot move").expect("Uberbot move row");
        assert!(!err_other["buttons"].as_array().unwrap().iter().any(|b| b["action"] == "machine-home-replace"), "{err_other}");

        // Unmatched link must NOT show a replace button.
        let wrong_link = json!({"state": "failed", "step": "checking", "note": "active Uberbot", "link": "p99", "to": "other", "replace_needed": true}).to_string();
        let rs_wrong = rows(true, "", &wrong_link, &offer);
        let err_wrong = rs_wrong.iter().find(|r| r["label"] == "Uberbot move").expect("Uberbot move row");
        assert!(!err_wrong["buttons"].as_array().unwrap().iter().any(|b| b["action"] == "machine-home-replace"), "{err_wrong}");
    }

    #[test]
    fn walk_skip_git_excludes_dot_git_and_rows_emits_progress() {
        let dir = crate::plat::tmp::dir("homemove-walk-git");
        let bot = dir.join("b1");
        std::fs::create_dir_all(bot.join(".git/objects/ab")).unwrap();
        std::fs::create_dir_all(bot.join("notes")).unwrap();
        std::fs::write(bot.join(".git/objects/ab/1234"), b"loose").unwrap();
        std::fs::write(bot.join("notes/plan.md"), b"keep").unwrap();
        let mut out = vec![];
        walk(&dir, "b1", true, &mut out);
        assert_eq!(out, vec!["b1/notes/plan.md".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);

        let offer = json!([{"id": "p1", "name": "bot-home", "state": "paired"}]);
        let mv = json!({"state": "moving", "step": "files", "note": "30 / 60 files", "done": 30, "total": 60}).to_string();
        let rs = rows(true, "", &mv, &offer);
        let row = rs.iter().find(|r| r["label"] == "Uberbot move").expect("Uberbot move row");
        assert!(row["note"].as_str().unwrap_or("").contains("30 / 60 files (50%)"), "{row}");
        assert_eq!(row["progress"].as_f64(), Some(0.5));
    }

    #[test]
    fn carry_deduplicates_setting_set_last_write_wins() {
        let lines = vec![
            json!({"$":"SettingSet","key":"registry.m.desktop","value":"v1","at":1}).to_string(),
            json!({"$":"SettingSet","key":"registry.m.desktop","value":"v2","at":2}).to_string(),
            json!({"$":"SettingSet","key":"registry.m.desktop","value":"v3","at":3}).to_string(),
            json!({"$":"SettingSet","key":"notify.all","value":"on","at":4}).to_string(),
        ];
        let c = carry(&lines, 10);
        assert_eq!(c.lines.len(), 2, "only the latest SettingSet per key is carried: {:?}", c.lines);
        assert!(c.lines[0].contains("\"v3\""));
        assert!(c.lines[1].contains("\"notify.all\""));
    }

    #[test]
    fn reclaim_events_from_store_restores_bots_rooms_hooks_and_uberbot_from_before_retire() {
        let d = crate::plat::tmp::dir("homemove-reclaim");
        let p = d.join("events.jsonl");
        let lines = vec![
            json!({"$":"BotSet","id":"b1","name":"Bub","thread":"t1","at":1}).to_string(),
            json!({"$":"BotSet","id":"b2","name":"Helper","thread":"t2","at":2}).to_string(),
            json!({"$":"RoomSet","id":"r1","name":"Ops","at":3}).to_string(),
            json!({"$":"HookSet","id":"h1","bot":"b1","name":"gh","at":4}).to_string(),
            json!({"$":"UberSet","bot":"b1","uid":"u1","at":5}).to_string(),
            // Retired when moved away:
            json!({"$":"UberSet","bot":"","uid":"","at":10}).to_string(),
            json!({"$":"BotDeleted","id":"b1","at":10}).to_string(),
            json!({"$":"BotDeleted","id":"b2","at":10}).to_string(),
            json!({"$":"RoomDeleted","id":"r1","at":10}).to_string(),
            json!({"$":"HookSet","id":"h1","bot":"","name":"","revoked":true,"at":10}).to_string(),
        ];
        std::fs::write(&p, lines.join("\n") + "\n").unwrap();
        let store = crate::store::Store::open(&p).unwrap();
        let (revive, retire, uid) = reclaim_events_from_store(&store, 99).unwrap();
        assert_eq!(uid, "u1");
        assert!(revive.iter().any(|e| e["$"] == "BotSet" && e["id"] == "b1" && e["thread"] == "t1" && e["at"] == 99));
        assert!(revive.iter().any(|e| e["$"] == "BotSet" && e["id"] == "b2" && e["at"] == 99));
        assert!(revive.iter().any(|e| e["$"] == "RoomSet" && e["id"] == "r1" && e["at"] == 99));
        assert!(revive.iter().any(|e| e["$"] == "HookSet" && e["id"] == "h1" && e["at"] == 99));
        assert!(revive.iter().any(|e| e["$"] == "UberSet" && e["bot"] == "b1" && e["uid"] == "u1" && e["at"] == 99));
        assert!(retire.iter().any(|e| e["$"] == "UberSet" && e["bot"] == ""));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn preflight_blocks_old_capabilities_unauth_and_oneway_callback_with_distinct_codes() {
        let need = vec!["claude".to_string()];
        // 1. Legacy peer without `home.move.preflight` (501) -> CapabilitiesMissing, update_required = true.
        let old = evaluate_preflight_response("bot-home", "L1", ("0.16.0", "abc"), 501, "not ported", "claude", &need, 512, false, None);
        assert_eq!(old["ready"], false);
        assert_eq!(old["reason_code"], "presence.move.failed.capabilities_missing");
        assert_eq!(old["update_required"], true);
        assert_eq!(old["missing_capabilities"].as_array().unwrap().len(), 4);
        assert!(old["missing_labels"].as_str().unwrap().contains("reliable move-back"));

        // 2. Partial capabilities -> CapabilitiesMissing listing only missing ones.
        let partial_body = json!({
            "ok": true, "mid": "m2", "version": "0.16.0", "commit": "abc",
            "capabilities": ["async_home_pull", "far_bot_turn"],
            "enterprise_state": "active",
            "callback": {"ok": true, "via_ws": true, "code": 200, "rtt_ms": 5, "error": ""},
            "ready": {"log_read_max": 12, "proto": {"min": 3, "max": 4}, "disk_mb": 9000, "mem_mb": 4000, "providers": {"claude": {"installed": true, "signed": "yes"}}}
        }).to_string();
        let part = evaluate_preflight_response("bot-home", "L1", ("0.16.0", "abc"), 200, &partial_body, "claude", &need, 512, true, None);
        assert_eq!(part["ready"], false);
        assert_eq!(part["reason_code"], "presence.move.failed.capabilities_missing");
        assert_eq!(part["missing_capabilities"], json!(["enterprise_sync", "reclaim_epoch"]));

        // 3. 401/403 pairing auth refusal -> NotPaired (NOT CapabilitiesMissing!).
        let unauth = evaluate_preflight_response("bot-home", "L1", ("0.16.0", "abc"), 401, "bad signature", "claude", &need, 512, false, None);
        assert_eq!(unauth["reason_code"], "presence.move.failed.not_paired");
        assert_eq!(unauth["update_required"], false);

        // 4. Unreachable (code 0) -> TargetAway.
        let away = evaluate_preflight_response("bot-home", "L1", ("0.16.0", "abc"), 0, "", "claude", &need, 512, false, None);
        assert_eq!(away["reason_code"], "presence.move.failed.target_away");

        // 5. Enterprise sync failed -> EnterpriseSyncFailed (distinct from CapabilitiesMissing).
        let ent_body = json!({
            "ok": true, "mid": "m2", "version": "0.16.0", "commit": "abc",
            "capabilities": super::super::peerver::REQUIRED_MOVE_CAPABILITIES,
            "enterprise_state": "revoked", "enterprise_error": "token expired",
            "callback": {"ok": true, "via_ws": true, "code": 200, "rtt_ms": 5, "error": ""},
            "ready": {"log_read_max": 12, "proto": {"min": 3, "max": 4}, "disk_mb": 9000, "mem_mb": 4000, "providers": {"claude": {"installed": true, "signed": "yes"}}}
        }).to_string();
        let ent = evaluate_preflight_response("bot-home", "L1", ("0.16.0", "abc"), 200, &ent_body, "claude", &need, 512, true, Some(Err("401 unauthorized".into())));
        assert_eq!(ent["ready"], false);
        assert_eq!(ent["reason_code"], "presence.move.failed.enterprise_sync_failed");
        assert_eq!(ent["auth_sync_failed"], true);

        // 6. One-way callback failed -> CallbackUnreachable. Also verify `via_ws: false` alone blocks!
        let cb_body = json!({
            "ok": true, "mid": "m2", "version": "0.16.0", "commit": "abc",
            "capabilities": super::super::peerver::REQUIRED_MOVE_CAPABILITIES,
            "enterprise_state": "active",
            "callback": {"ok": false, "via_ws": false, "code": 0, "rtt_ms": 5000, "error": "one-way tunnel"},
            "ready": {"log_read_max": 12, "proto": {"min": 3, "max": 4}, "disk_mb": 9000, "mem_mb": 4000, "providers": {"claude": {"installed": true, "signed": "yes"}}}
        }).to_string();
        let cb = evaluate_preflight_response("bot-home", "L1", ("0.16.0", "abc"), 200, &cb_body, "claude", &need, 512, true, None);
        assert_eq!(cb["ready"], false);
        assert_eq!(cb["reason_code"], "presence.move.failed.callback_unreachable");
        assert_eq!(cb["callback_failed"], true);

        let cb_nows_body = json!({
            "ok": true, "mid": "m2", "version": "0.16.0", "commit": "abc",
            "capabilities": super::super::peerver::REQUIRED_MOVE_CAPABILITIES,
            "enterprise_state": "active",
            "callback": {"ok": true, "via_ws": false, "code": 200, "rtt_ms": 5, "error": ""},
            "ready": {"log_read_max": 12, "proto": {"min": 3, "max": 4}, "disk_mb": 9000, "mem_mb": 4000, "providers": {"claude": {"installed": true, "signed": "yes"}}}
        }).to_string();
        let cb_nows = evaluate_preflight_response("bot-home", "L1", ("0.16.0", "abc"), 200, &cb_nows_body, "claude", &need, 512, true, None);
        assert_eq!(cb_nows["ready"], false, "callback without active /far/ws must be rejected");
        assert_eq!(cb_nows["reason_code"], "presence.move.failed.callback_unreachable");

        // 7. UI rows: capabilities-blocked target MUST hide Move button and show "Update <target> first".
        let offer = json!([{"id": "L1", "name": "backplane-cloud-staging", "state": "paired"}]);
        let pf_json = json!({"L1": old}).to_string();
        let rs = rows_with(true, "", "", &offer, &pf_json, "", false, false);
        let uber_row = rs.iter().find(|r| r["label"] == "Uberbot").unwrap();
        assert!(uber_row["buttons"].as_array().unwrap().is_empty(), "Move button must be blocked when target lacks capabilities: {uber_row}");
        let blk = rs.iter().find(|r| r["label"].as_str().unwrap_or("").contains("Update backplane-cloud-staging")).unwrap();
        assert_eq!(blk["buttons"][0]["label"], "Update backplane-cloud-staging first");

        // 8. UI rows: retrying during away-flap has tone="warn", phase="retrying", AND preserves progress bar + step!
        let mv_retry = json!({"state": "moving", "step": "retrying", "prev_step": "files", "prev_note": "7 / 12 files", "done": 7, "total": 12, "retrying": true, "attempt": 3, "max_attempts": 5}).to_string();
        let rs_retry = rows_with(true, "", &mv_retry, &offer, "", "", false, false);
        let r_row = rs_retry.iter().find(|r| r["label"] == "Uberbot move").unwrap();
        assert_eq!((r_row["tone"].as_str(), r_row["phase"].as_str()), (Some("warn"), Some("retrying")));
        assert!(r_row["progress"].as_f64().unwrap() > 0.5, "progress bar must stay visible during retry: {r_row}");
        assert!(r_row["note"].as_str().unwrap().contains("7 / 12 files"), "step progress must stay visible during retry: {r_row}");

        // 9. UI rows: post-reclaim demoted banner has tone="ok" and accurate copy matching RoutineDeleted.
        let rec = json!({"epoch": 2, "from_name": "backplane-cloud-staging", "demoted": true, "retired_bots": 2, "retired_routines": 1, "dismissed": false}).to_string();
        let rs_demoted = rows_with(true, "", "", &offer, "", &rec, false, false);
        let d_row = rs_demoted.iter().find(|r| r["label"].as_str().unwrap_or("").contains("Old copy on backplane-cloud-staging stopped")).unwrap();
        assert_eq!(d_row["tone"], "ok");
        assert!(d_row["note"].as_str().unwrap().contains("2 bots stopped, 1 routine removed"), "{d_row}");

        // 10. UI rows: failure sanitizes ENOSPC + strips RPC prefix + offers Retry move.
        let mv_fail = json!({"state": "failed", "step": "log", "link": "L1", "to": "backplane-cloud-staging", "note": "home.import: disk write error: ENOSPC"}).to_string();
        let rs_fail = rows_with(true, "", &mv_fail, &offer, "", "", false, false);
        let f_row = rs_fail.iter().find(|r| r["label"] == "Uberbot move").unwrap();
        assert!(!f_row["note"].as_str().unwrap().contains("home.import:"), "must not leak RPC prefix: {f_row}");
        assert!(f_row["note"].as_str().unwrap().contains("out of disk space"), "must translate ENOSPC: {f_row}");
        assert!(f_row["buttons"].as_array().unwrap().iter().any(|b| b["label"] == "Retry move"), "must offer Retry move: {f_row}");
    }

    // home.finish installs the bot before the sender verifies the move. The receiver's
    // "back" watcher also finishes independently. job() hides a successful job and a missing one alike.
    #[derive(Debug)]
    struct PullSide {
        bot: String,
        state: String,
        step: String,
        holding: bool,
    }

    async fn pull_side(hub: &Arc<Hub>) -> PullSide {
        let bot = uber(hub).await;
        let job = hub.home_move.state.lock().unwrap().clone().unwrap_or(Value::Null);
        let holding = hub.home_move.moving.lock().unwrap().is_some();
        PullSide { bot, state: gs(&job, "state").into(), step: gs(&job, "step").into(), holding }
    }

    fn pull_finished(a: &PullSide, b: &PullSide) -> bool {
        a.bot == "b-bub" && b.bot.is_empty()
            && [a, b].iter().all(|s| s.state == "done" && s.step == "moved" && !s.holding)
    }

    #[test]
    fn pull_waits_for_both_callbacks_and_release_in_either_order() {
        let mut a = PullSide { bot: "b-bub".into(), state: "moving".into(), step: "back".into(), holding: false };
        let mut b = PullSide { bot: String::new(), state: "moving".into(), step: "switching".into(), holding: true };
        let done = |bot: &str| PullSide { bot: bot.into(), state: "done".into(), step: "moved".into(), holding: false };
        assert!(!pull_finished(&a, &b), "only the bot has arrived");
        assert!(!pull_finished(&a, &done("")), "A's watcher is late");
        a = done("b-bub");
        assert!(!pull_finished(&a, &b), "B is still verifying");
        b = PullSide { holding: true, ..done("") };
        assert!(!pull_finished(&a, &b), "B still holds messages");
        b.holding = false;
        assert!(pull_finished(&a, &b));
        b.state = "failed".into();
        assert!(!pull_finished(&a, &b), "a failed job is not a successful pull");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_hub_full_round_trip_preflight_move_mcp_pull_and_reclaim_demotion_e2e() {
        use crate::api::{Caller, FarMcp, Fut, RpcHandler};
        use crate::enterprise::policy;
        use crate::net::{
            enterprise_hub,
            farstore::FarStore,
            farsync::FarSync,
            peering::tests::{know, link_by_code, node_extra},
            peerws,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        struct CountTurn(Arc<AtomicUsize>);
        impl RpcHandler for CountTurn {
            fn methods(&self) -> &'static [&'static str] { &["turn.start"] }
            fn call<'a>(&'a self, _h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, _m: &'a str, _p: &'a Value) -> Fut<'a, Vec<Value>> {
                let c = self.0.clone();
                Box::pin(async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    vec![json!({"t":"reply","id":id,"ok":true,"result":{"started":true}})]
                })
            }
        }
        struct CountMcp(Arc<AtomicUsize>);
        impl FarMcp for CountMcp {
            fn serve<'a>(&'a self, _link: &'a str, _from: &'a str, tool: &'a str, _args: &'a Value) -> Fut<'a, (bool, Value)> {
                let c = self.0.clone();
                let t = tool.to_string();
                Box::pin(async move {
                    c.fetch_add(1, Ordering::SeqCst);
                    (true, json!({"tool": t, "threads": []}))
                })
            }
        }

        // Mock Enterprise control plane on loopback.
        let mock_l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_url = format!("http://127.0.0.1:{}", mock_l.local_addr().unwrap().port());
        let mock_srv = tokio::spawn(async move {
            for _ in 0..16 {
                let Ok((mut s, _)) = mock_l.accept().await else { break };
                let mut buf = [0u8; 2048];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let resp = if req.contains("GET /v1/me ") {
                    let body = r#"{"email":"person@example.com","tenantName":"Acme","role":"org_admin"}"#;
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string()
                };
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });

        let a = node_extra("rt-e2e-a", false, false, None).await;
        let b = node_extra("rt-e2e-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link_id = link_by_code(&b, &a).await;

        let bots_a = crate::bots::Bots::start_with(a.hub.clone(), Arc::new(DummyInbox)).await;
        let bots_b = crate::bots::Bots::start_with(b.hub.clone(), Arc::new(DummyInbox)).await;

        let turn_hits_b = Arc::new(AtomicUsize::new(0));
        b.hub.register_rpc(Arc::new(CountTurn(turn_hits_b.clone())));
        let mcp_hits_a = Arc::new(AtomicUsize::new(0));
        a.hub.set_far_mcp(Arc::new(CountMcp(mcp_hits_a.clone())));

        // Install and start Feed + real Outbox on A and B so `/far/ws` mirrors replicate organically!
        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        let fa = crate::net::feed::Feed::new();
        let fb = crate::net::feed::Feed::new();
        let rxa = fa.pushes();
        let rxb = fb.pushes();
        fa.start(&a.hub).await;
        fb.start(&b.hub).await;
        let _ = sa.feed.set(fa);
        let _ = sb.feed.set(fb);
        let ob_a = tokio::spawn(crate::net::outbox::run(a.hub.clone(), a.p.clone(), crate::net::outbox::Outbox::new(), rxa));
        let ob_b = tokio::spawn(crate::net::outbox::run(b.hub.clone(), b.p.clone(), crate::net::outbox::Outbox::new(), rxb));
        a.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sa.clone(), false)));
        b.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sb.clone(), false)));
        peerws::start(&a.hub, sa.clone());
        peerws::start(&b.hub, sb.clone());

        let lb = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url_b = format!("http://127.0.0.1:{}", lb.local_addr().unwrap().port());
        let hb_srv = b.hub.clone();
        let srv_b = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = lb.accept().await else { break };
                let h = hb_srv.clone();
                tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; });
            }
        });
        let conn = tokio::spawn(peerws::connect_outbound(a.hub.clone(), sa.clone(), link_id.clone(), url_b.clone()));
        for _ in 0..60 {
            if peerws::connected(&a.home, &link_id) && peerws::connected(&b.home, &link_id) { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(peerws::connected(&a.home, &link_id) && peerws::connected(&b.home, &link_id), "two hubs must connect over /far/ws");

        // Seed Hub A with Uberbot, second bot, routine, room, hook, and message.
        // Mark Claude as connected on both hubs via `accounts.live` (no global PATH/env mutation needed).
        let live_acct = json!({"profiles":[{"provider":"claude","state":"connected","label":"Synced"}]}).to_string();
        a.hub.set_info("accounts.live", &live_acct).await;
        b.hub.set_info("accounts.live", &live_acct).await;
        a.hub.commit_many(&[
            json!({"$":"ThreadCreated","id":"t-bub","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
            json!({"$":"BotSet","id":"b-bub","name":"Bub","thread":"t-bub","look":8,"persona":"ready","at":1}),
            json!({"$":"BotSet","id":"b-scout","name":"Scout","thread":"t-scout","look":7,"persona":"","at":1}),
            json!({"$":"UberSet","bot":"b-bub","uid":"u-e2e","at":1}),
            json!({"$":"RoomSet","id":"r-ops","name":"ops","members":"b-bub,b-scout","at":2}),
            json!({"$":"HookSet","id":"h-gh","bot":"b-bub","name":"gh","revoked":false,"at":2}),
            json!({"$":"RoutineSet","id":"rt-daily","bot":"b-bub","name":"Daily Brief","kind":"cron","cron":"0 9 * * *","on":true,"at":3}),
            json!({"$":"MessagePosted","thread":"t-bub","msg":"m1","role":"user","text":"hello bub","at":4}),
        ]).await.unwrap();

        // Phase 1: Hub A has active Enterprise session; Hub B has revoked session -> preflight auto-syncs & verifies callback!
        enterprise_hub::write_credentials(&a.home, &mock_url, "bpe_u_fresh_e2e").unwrap();
        policy::set_active(&a.home, policy::resolve_policy(None, None, crate::hub::now_ms()));
        enterprise_hub::write_credentials(&b.home, &mock_url, "bpe_u_revoked_e2e").unwrap();
        policy::set_revoked(&b.home, "expired");

        let pf = preflight(&a.hub, &link_id).await.expect("preflight RPC succeeds");
        assert_eq!(pf["ready"], true, "preflight must auto-sync Enterprise and pass callback: {pf}");
        assert_eq!(pf["callback"]["ok"], true, "bidirectional callback probe must succeed: {pf}");
        assert!(matches!(policy::state_for(&b.home), policy::PolicyState::Active(_)), "Hub B must be Active post-preflight");

        // Phase 2: Full move A -> B over /far/ws + /far/rpc (real outbox::run replicates mirrors organically!).
        let moved = move_to_with(&a.hub, &link_id, false).await.expect("move A -> B must succeed");
        assert_eq!(moved["bots"], 2, "{moved}");
        assert_eq!(bots_b.world_read().await.uber_bot(), "b-bub");
        assert!(bots_a.world_read().await.uber_bot().is_empty());

        // Phase 3: Remote-control plane: desktop A messages far bot on B (`turn.start`), and B calls `mcp.call` back to A!
        let (tc, tb) = a.hub.far_raw_paired(&link_id, "turn.start", &json!({"thread":"t-bub","msg":"m-far-1","text":"ping remote bub"})).await;
        assert_eq!(tc, 200, "far bot turn.start must succeed: {tb}");
        assert!(turn_hits_b.load(Ordering::SeqCst) >= 1, "B must receive turn.start");

        let (mc, mb) = b.hub.far_raw_paired(&link_id, "mcp.call", &json!({"from":"t-bub","tool":"thread_list","args":{}})).await;
        assert_eq!(mc, 200, "remote mcp.call from B -> A must succeed: {mb}");
        let mrep: Value = serde_json::from_str(&mb).unwrap();
        assert_eq!(mrep["ok"], true, "{mrep}");
        assert!(mcp_hits_a.load(Ordering::SeqCst) >= 1, "A must serve remote mcp.call");

        // Phase 4: Clean async `home.pull` move-back B -> A (returns immediately, completes asynchronously via real outbox!).
        let pull_ack = start(&a.hub, "back").await.expect("async home.pull must acknowledge immediately");
        assert_eq!(pull_ack["started"], true);
        let mut last = None;
        tokio::time::timeout(Duration::from_secs(15), async {
            let mut tick = tokio::time::interval(Duration::from_millis(100));
            loop {
                tick.tick().await;
                let (left, right) = (pull_side(&a.hub).await, pull_side(&b.hub).await);
                assert!(left.state != "failed" && right.state != "failed",
                    "home.pull B -> A failed: A={left:?} B={right:?}, jobs A={} B={}", job(&a.hub), job(&b.hub));
                if pull_finished(&left, &right) {
                    for (name, hub) in [("A", &a.hub), ("B", &b.hub)] {
                        for key in ["home.moving", "home.switching"] {
                            assert!(hub.setting(key).await.unwrap_or_default().is_empty(), "home.pull left {key} set on {name}");
                        }
                    }
                    break
                }
                last = Some((left, right));
            }
        }).await.unwrap_or_else(|_| panic!("home.pull B -> A did not finish in 15 s, last (A, B): {last:?}"));
        assert_eq!(bots_a.world_read().await.uber_bot(), "b-bub", "Uberbot must return to A via async home.pull");
        assert!(bots_b.world_read().await.uber_bot().is_empty(), "B must retire the returned Uberbot");

        // Phase 5: Move A -> B again, disconnect /far/ws, run `Reclaim here now` on A, verify stale epoch rejection
        // (both explicit epoch 0 AND omitted `reclaimEpoch`!), unrelated-peer demotion guard,
        // then reconnect /far/ws and verify automatic split-brain demotion on B (bots + routines retired!).
        move_to_with(&a.hub, &link_id, false).await.expect("second move A -> B must succeed");
        assert_eq!(bots_b.world_read().await.uber_bot(), "b-bub");
        // Ensure B has the active routine before disconnect.
        b.hub.commit(&json!({"$":"RoutineSet","id":"rt-daily","bot":"b-bub","name":"Daily Brief","kind":"cron","cron":"0 9 * * *","on":true,"at":50})).await.unwrap();
        assert!(!bots_b.world_read().await.routines["rt-daily"].deleted);

        // Guard check: an unrelated peer cannot demote B's Uberbot!
        let unrelated = serve(&b.hub, "L-unrelated-peer", "home.reconcile", &json!({"epoch": 9, "uid": "u-wrong", "holder_mid": "m-other", "holder_name": "Other"})).await;
        assert_eq!(unrelated["ok"], false, "unrelated peer must not demote B's Uberbot: {unrelated}");
        assert_eq!(bots_b.world_read().await.uber_bot(), "b-bub");

        // Sever /far/ws so B is unreachable during reclaim (true split-brain!).
        peerws::disconnect(&a.home, &link_id);
        peerws::disconnect(&b.home, &link_id);
        conn.abort();
        peerws::disconnect_for_test(&a.home, &link_id);
        peerws::disconnect_for_test(&b.home, &link_id);

        let rec_res = reclaim(&a.hub).await.expect("reclaim on A must succeed while B is disconnected");
        assert_eq!(rec_res["reclaimed"], true);
        assert_eq!(rec_res["epoch"], 1);
        assert_eq!(current_reclaim_epoch(&a.hub).await, 1);
        assert_eq!(bots_a.world_read().await.uber_bot(), "b-bub");
        // B still holds stale copy while disconnected.
        assert_eq!(bots_b.world_read().await.uber_bot(), "b-bub");

        // Stale `home.finish` and `home.pull` with reclaimEpoch: 0 OR omitted must be rejected on A!
        let stale_fin = serve(&a.hub, &link_id, "home.finish", &json!({"revive": [], "leaseTerm": 99, "reclaimEpoch": 0})).await;
        assert_eq!(stale_fin["ok"], false, "stale home.finish must be rejected: {stale_fin}");
        assert!(stale_fin["error"].as_str().unwrap_or("").contains("stale reclaim epoch"));
        let omitted_fin = serve(&a.hub, &link_id, "home.finish", &json!({"revive": [], "leaseTerm": 99})).await;
        assert_eq!(omitted_fin["ok"], false, "omitted reclaimEpoch on home.finish must be rejected: {omitted_fin}");
        let stale_pull = serve(&a.hub, &link_id, "home.pull", &json!({"reclaimEpoch": 0})).await;
        assert_eq!(stale_pull["ok"], false, "stale home.pull must be rejected: {stale_pull}");
        let omitted_pull = serve(&a.hub, &link_id, "home.pull", &json!({})).await;
        assert_eq!(omitted_pull["ok"], false, "omitted reclaimEpoch on home.pull must be rejected: {omitted_pull}");

        // Reconnect /far/ws -> automatic split-brain reconciliation demotes B's Uberbot, bots, and routines!
        let conn2 = tokio::spawn(peerws::connect_outbound(a.hub.clone(), sa.clone(), link_id.clone(), url_b));
        for _ in 0..160 {
            if bots_b.world_read().await.uber_bot().is_empty()
                && reclaim_record(&a.hub).await["demoted"] == true
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(bots_b.world_read().await.uber_bot().is_empty(), "stale Uberbot on B must be demoted on reconnect");
        assert!(bots_b.world_read().await.routines["rt-daily"].deleted, "stale routine on B must be deleted on reconnect");
        assert_eq!(current_reclaim_epoch(&b.hub).await, 1, "B must adopt reclaim_epoch=1");
        assert_eq!(reclaim_record(&a.hub).await["demoted"], true, "A must record stale copy as demoted");

        policy::clear(&a.home);
        policy::clear(&b.home);
        conn2.abort();
        ob_a.abort();
        ob_b.abort();
        srv_b.abort();
        mock_srv.abort();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn away_flap_retry_recovers_and_reclaim_record_survives_restart() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        // 1. Verify `tries` retries transient 503/502 and recovers without retrying permanent 501.
        let hits = Arc::new(AtomicUsize::new(0));
        let h2 = hits.clone();
        let (code, body, attempts) = tries(&[1, 1], Duration::from_millis(5), move || {
            let n = h2.fetch_add(1, Ordering::SeqCst);
            async move {
                if n < 2 { (503, "temporary flap".to_string()) } else { (200, r#"{"ok":true}"#.to_string()) }
            }
        }).await;
        assert_eq!((code, attempts), (200, 3));
        assert!(body.contains("true"));

        let hits_501 = Arc::new(AtomicUsize::new(0));
        let h501 = hits_501.clone();
        let (c501, _, a501) = tries(&[1, 1], Duration::from_millis(5), move || {
            h501.fetch_add(1, Ordering::SeqCst);
            async { (501, "not implemented".to_string()) }
        }).await;
        assert_eq!((c501, a501), (501, 1), "501 must fail fast with zero retries");

        // 2. Verify `home.reclaim_epoch` and `home.reclaim_record` survive hub restart!
        let home = crate::plat::tmp::dir("hm-reclaim-restart");
        {
            let hub1 = Hub::start(
                crate::hub::Cfg { home: home.to_path_buf(), version: "0.18.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
                Arc::new(crate::presenter::Canned { reply: json!({}) }),
            ).await.unwrap();
            let _bots1 = crate::bots::Bots::start_with(hub1.clone(), Arc::new(DummyInbox)).await;
            hub1.commit_many(&[
                json!({"$":"ThreadCreated","id":"t1","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
                json!({"$":"BotSet","id":"b1","name":"Bub","thread":"t1","at":1}),
                json!({"$":"UberSet","bot":"b1","uid":"u1","at":1}),
                json!({"$":"UberSet","bot":"","uid":"","at":2}),
                json!({"$":"BotDeleted","id":"b1","at":2}),
                json!({"$":"SettingSet","key":"home.at","value":json!({"link":"L-cloud","name":"backplane-cloud-staging","at":2}).to_string(),"at":2}),
            ]).await.unwrap();
            let res = reclaim(&hub1).await.expect("reclaim succeeds");
            assert_eq!(res["epoch"], 1);
            assert_eq!(reclaim_record(&hub1).await["demoted"], false);
        }
        // Re-open the same home directory on a fresh Hub instance (simulated restart).
        let hub2 = Hub::start(
            crate::hub::Cfg { home: home.to_path_buf(), version: "0.18.0".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        assert_eq!(current_reclaim_epoch(&hub2).await, 1, "reclaim_epoch must survive restart");
        let rec2 = reclaim_record(&hub2).await;
        assert_eq!(rec2["from_link"], "L-cloud");
        assert_eq!(rec2["demoted"], false, "pending un-demoted reclaim_record must survive restart");
        publish_reclaim_info(&hub2).await;
        assert!(hub2.info_now().get("home.reclaim").is_some(), "reclaim banner info must re-publish on restart");
    }

    #[test]
    fn update_preflight_row_is_peer_scoped_shows_live_progress_and_omits_manual_recheck() {
        let need = vec!["claude".to_string()];
        let old_pf = evaluate_preflight_response("cloud-vm", "L1", ("0.16.6", "new"), 501, "not ported", "claude", &need, 512, false, None);
        let offer_old = json!([{"id": "L1", "name": "cloud-vm", "state": "paired", "features": ["peerws", "peerwsV2"]}]);
        let pf_json = json!({"L1": old_pf}).to_string();

        // 1. Idle blocked state: scoped `value = "L1"`, NO manual "Recheck" button.
        let rs_idle = rows_with_fleet(true, "", "", &offer_old, &pf_json, "", false, false, "");
        let blk = rs_idle.iter().find(|r| r["label"] == "Update cloud-vm before moving Uberbot").unwrap();
        assert_eq!(blk["buttons"].as_array().unwrap().len(), 1, "no manual Recheck button: {blk}");
        assert_eq!(blk["buttons"][0]["action"], "fleet-update-start");
        assert_eq!(blk["buttons"][0]["value"], "L1", "must target specific peer link id");

        // 2. Live downloading progress shown inline.
        let fleet_dl = json!({
            "running": true,
            "machines": [{"id": "L1", "name": "cloud-vm", "state": "updating", "online": true, "app": {"state": "downloading", "note": "v0.16.4 → v0.16.6"}}]
        }).to_string();
        let rs_dl = rows_with_fleet(true, "", "", &offer_old, &pf_json, "", false, false, &fleet_dl);
        let dl_row = rs_dl.iter().find(|r| r["label"] == "Updating cloud-vm…").unwrap();
        assert_eq!(dl_row["phase"], "updating");
        assert!(dl_row["note"].as_str().unwrap().contains("Downloading"), "{dl_row}");
        assert_eq!(dl_row["buttons"][0]["action"], "fleet-update-cancel");

        // 3. Live restarting / reconnecting progress shown inline.
        let fleet_rst = json!({
            "running": true,
            "machines": [{"id": "L1", "name": "cloud-vm", "state": "updating", "online": true, "app": {"state": "restarting", "note": "Restarting and reconnecting…"}}]
        }).to_string();
        let rs_rst = rows_with_fleet(true, "", "", &offer_old, &pf_json, "", false, false, &fleet_rst);
        let rst_row = rs_rst.iter().find(|r| r["label"] == "Updating cloud-vm…").unwrap();
        assert!(rst_row["note"].as_str().unwrap().contains("Restarting cloud-vm"), "{rst_row}");

        // 4. Failed remote update surfaces clear actionable error inline + peer-scoped Retry.
        let fleet_fail = json!({
            "running": false,
            "machines": [{"id": "L1", "name": "cloud-vm", "state": "failed", "online": true, "app": {"state": "failed", "note": "Runs an older Backplane build that predates remote self-update. Update this Cloud Hub from its host/AWS control plane once; future updates can run from here."}}]
        }).to_string();
        let rs_fail = rows_with_fleet(true, "", "", &offer_old, &pf_json, "", false, false, &fleet_fail);
        let fail_row = rs_fail.iter().find(|r| r["label"] == "Could not update cloud-vm remotely").unwrap();
        assert_eq!(fail_row["tone"], "bad");
        assert!(fail_row["note"].as_str().unwrap().contains("host/AWS control plane"), "{fail_row}");
        assert_eq!(fail_row["buttons"][0]["action"], "fleet-update-start");
        assert_eq!(fail_row["buttons"][0]["value"], "L1");
        assert!(fail_row["buttons"].as_array().unwrap().iter().all(|b| b["label"] != "Recheck"));

        // 5. Once peer reconnects with all required move capabilities in `features`, stale cached
        //    `update_required: true` clears automatically and enables Move without any Recheck click!
        let offer_upgraded = json!([{
            "id": "L1", "name": "cloud-vm", "state": "paired",
            "features": super::super::peerver::REQUIRED_MOVE_CAPABILITIES
        }]);
        let rs_ok = rows_with_fleet(true, "", "", &offer_upgraded, &pf_json, "", false, false, &fleet_fail);
        let uber_row = rs_ok.iter().find(|r| r["label"] == "Uberbot").unwrap();
        assert!(uber_row["buttons"].as_array().unwrap().iter().any(|b| b["label"] == "Move Uberbot to cloud-vm" && b["value"] == "L1"),
            "Move button must enable automatically when peer advertises required capabilities: {rs_ok:?}");
        assert!(rs_ok.iter().all(|r| !r["label"].as_str().unwrap_or("").contains("Update cloud-vm")),
            "stale update blocker must disappear automatically: {rs_ok:?}");

        // 6. None of the other blocked states (enterprise auth, callback, provider auth) render a manual "Recheck" button.
        let ent_pf = json!({"L1": {"auth_sync_failed": true, "auto_sync_attempted": true, "reasons": ["Expired."]}}).to_string();
        let cb_pf = json!({"L1": {"callback_failed": true, "reasons": ["Unreachable."]}}).to_string();
        let prov_pf = json!({"L1": {"block_kind": "provider_auth", "uber": "claude"}}).to_string();
        for p in [&ent_pf, &cb_pf, &prov_pf] {
            let rows = rows_with_fleet(true, "", "", &offer_upgraded, p, "", false, false, "");
            for row in &rows {
                for b in row["buttons"].as_array().into_iter().flatten() {
                    assert_ne!(b["label"], "Recheck", "manual Recheck button must not be emitted: {row}");
                }
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn peer_reconnect_auto_rechecks_and_clears_stale_preflight_without_manual_recheck() {
        use crate::net::{
            farstore::FarStore,
            farsync::FarSync,
            peering::tests::{know, link_by_code, node_extra},
            peerws,
        };
        use std::time::Duration;

        let a = node_extra("auto-recheck-a", false, false, None).await;
        let b = node_extra("auto-recheck-b", false, false, None).await;
        know(&a, &b);
        know(&b, &a);
        let link_id = link_by_code(&b, &a).await;

        let _bots_a = crate::bots::Bots::start_with(a.hub.clone(), Arc::new(DummyInbox)).await;
        let _bots_b = crate::bots::Bots::start_with(b.hub.clone(), Arc::new(DummyInbox)).await;
        a.hub.commit_many(&[
            json!({"$":"ThreadCreated","id":"t1","project":"","title":"Uberbot","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
            json!({"$":"BotSet","id":"b1","name":"Uberbot","thread":"t1","at":1}),
            json!({"$":"UberSet","bot":"b1","uid":"u-auto-recheck","at":1}),
        ]).await.unwrap();

        let sa = FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone());
        let sb = FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone());
        a.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sa.clone(), false)));
        b.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(sb.clone(), false)));
        peerws::start(&a.hub, sa.clone());
        peerws::start(&b.hub, sb.clone());

        let lb = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url_b = format!("http://127.0.0.1:{}", lb.local_addr().unwrap().port());
        let hb_srv = b.hub.clone();
        let srv_b = tokio::spawn(async move {
            loop {
                let Ok((s, _)) = lb.accept().await else { break };
                let h = hb_srv.clone();
                tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; });
            }
        });
        let conn = tokio::spawn(peerws::connect_outbound(a.hub.clone(), sa.clone(), link_id.clone(), url_b.clone()));
        for _ in 0..60 {
            if peerws::connected(&a.home, &link_id) && peerws::connected(&b.home, &link_id) { break; }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(peerws::connected(&a.home, &link_id) && peerws::connected(&b.home, &link_id));

        // Seed a stale `update_required: true` preflight cache (as if B had been on an old commit like d73b8ca4af).
        let stale = evaluate_preflight_response("auto-recheck-b", &link_id, ("0.16.6", "new"), 501, "not ported", "claude", &["claude".into()], 512, false, None);
        assert_eq!(stale["update_required"], true);
        publish_preflight_cache(&a.hub, &link_id, stale).await;

        // Simulate B reconnecting on the upgraded build (sending `/far/ws` `hello` with all required capabilities).
        let hello = json!({
            "k": "hello",
            "version": b.hub.cfg.version,
            "commit": b.hub.cfg.commit,
            "features": super::super::peerver::PEER_FEATURES,
            "reclaim_epoch": 0,
            "holds_uber": false,
        });
        on_peer_connected(&a.hub, &link_id, &hello);

        // Wait for automatic background recheck to replace the stale entry without any manual Recheck call.
        let mut refreshed = Value::Null;
        for _ in 0..80 {
            let raw = a.hub.info_now()["home.preflight"].as_str().unwrap_or("").to_string();
            if let Ok(map) = serde_json::from_str::<Value>(&raw) {
                let entry = &map[&link_id];
                if entry.is_object() && entry["update_required"] == false {
                    refreshed = entry.clone();
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(refreshed["update_required"], false, "peer reconnect must auto-recheck and clear stale update_required: {refreshed}");
        assert!(refreshed["missing_capabilities"].as_array().unwrap().is_empty(), "must detect all required capabilities on reconnected peer: {refreshed}");

        conn.abort();
        srv_b.abort();
    }

    #[tokio::test]
    async fn providers_and_bytes_fast_matches_store_scan_with_zero_range_calls() {
        let dir = crate::plat::tmp::dir("homemove-fast-pb");
        let log_path = dir.join("events.jsonl");
        let mut raw = Vec::new();
        raw.push(json!({"$":"ProjectCreated","id":"p1","title":"P","root":"/r","at":1}).to_string());
        raw.push(json!({"$":"ThreadCreated","id":"t-proj","project":"p1","title":"Proj","provider":"grok","at":2}).to_string());
        raw.push(json!({"$":"ThreadCreated","id":"t-bot-a","project":"","title":"A","provider":"codex","at":3}).to_string());
        raw.push(json!({"$":"ThreadCreated","id":"t-bot-b","project":"","title":"B","provider":"","at":4}).to_string());
        raw.push(json!({"$":"ThreadCreated","id":"t-bot-del","project":"","title":"D","provider":"pi","at":5}).to_string());
        raw.push(json!({"$":"ThreadDeleted","id":"t-bot-del","at":6}).to_string());
        raw.push(json!({"$":"ProviderSet","id":"t-bot-a","provider":"antigravity","model":"","at":7}).to_string());
        for i in 0..8_500usize {
            raw.push(json!({"$":"MessagePosted","thread":"t-proj","msg":format!("m{i}"),"role":"assistant","text":"payload ".repeat(20),"at":10 + i as u64}).to_string());
        }
        std::fs::write(&log_path, format!("{}\n", raw.join("\n"))).unwrap();
        let store = crate::store::Store::open(&log_path).unwrap();
        let rep = store.compact(&crate::store::CompactConfig {
            trigger_bytes: 1024,
            hot_target_bytes: 4096,
            segment_bytes: 64 * 1024,
            frame_bytes: 8 * 1024,
            min_archive_bytes: 1024,
        }).unwrap();
        assert!(rep.compacted && store.archived_lines() > 4000, "must have zstd archive segments");
        drop(store);

        let hub = Hub::start(
            crate::hub::Cfg { home: dir.to_path_buf(), version: "0.17.3".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();

        hub.store.reset_range_calls();
        let t_old = std::time::Instant::now();
        let (old_bytes, old_provs) = providers_and_bytes_from_store(&hub.store);
        let old_dur = t_old.elapsed();
        let old_ranges = hub.store.range_calls();
        assert!(old_ranges >= 2, "old scan must hit store.range across chunks (got {old_ranges})");

        hub.store.reset_range_calls();
        let t_new = std::time::Instant::now();
        let (new_bytes, new_provs) = providers_and_bytes_fast(&hub).await;
        let new_dur = t_new.elapsed();
        let new_ranges = hub.store.range_calls();

        assert_eq!(new_ranges, 0, "providers_and_bytes_fast must make zero store.range calls");
        assert_eq!(new_bytes, old_bytes, "logical byte count must match exactly across archive + hot tail");
        assert_eq!(new_provs, old_provs, "provider set must match exactly");
        assert_eq!(new_provs, vec!["antigravity".to_string(), "claude".to_string()]);
        eprintln!("BENCH homemove providers_and_bytes (8.5k archived lines): old={old_dur:?} ({old_ranges} range calls) vs fast={new_dur:?} ({new_ranges} range calls)");
    }
}
