//! Moving the person's home between their linked machines (docs/BOAT-HUB.md): the uberbot, the other bots, rooms, hooks, mail, memories,
//! routines, the vault, APNs and the paired devices go from this hub to another one, with their ids, and this hub keeps its projects. The same
//! job moves it back (the receiver skips the lines it already holds). One owner at a time: the sender retires what it sent the moment the
//! receiver holds it all, and a move whose check fails is undone at once.
//!
//! Requests (this hub's clients): `home.move {to}` (a linked machine's link id or name; "back" asks the machine that holds the home now to move
//! it here), `home.move.cancel`, `home.move.dismiss`, `home.status`, `hub.offer.take {id}`, `hub.offer.done {id, ok}`. Far requests (an owner's machine, signed): `home.state`,
//! `home.adopt`, `home.secret`, `home.file`, `home.have` and `home.drop` (net/homecopy.rs), `home.log` (net/homelog.rs), `home.import` (an older sender's), `home.finish`, `home.retire`, `home.mint`, `home.pull`, `home.cancel`.
//! Settings: `home.at` (JSON `{link, name, url, at}`: the machine that holds the home now; "" when this one does), `home.here` (on the holder:
//! `{from, at}`). Info: `home.move` (the job's state), `hub.offer` (docs/PHONE-DATA.md: a client adds the holder to its hubs by itself).
#[path = "botmove.rs"]
pub mod botmove;
#[path = "custody.rs"]
pub mod custody;
#[path = "homelog.rs"]
pub mod homelog;
#[path = "homecopy.rs"]
pub mod homecopy;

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
    /// held while a move from this hub is checked and made: one at a time
    one: Arc<tokio::sync::Mutex<()>>,
    /// the copy of the files: its pace, and whether it is to stop
    copy: homecopy::Copying,
    /// one taking of lines at a time (`homelog::take`)
    taking: tokio::sync::Mutex<()>,
    /// moves to this hub that were taken back (their `of`): nothing of them is taken any more
    over: Mutex<HashSet<String>>,
    intake: tokio::sync::Mutex<Option<homelog::Intake>>,
    /// hashes of lines taken that this hub's log gives back otherwise than they came (`homelog::take`)
    altered: Mutex<HashSet<[u8; 32]>>,
    /// the switch `BACKPLANE_MOVE_ONE_BY_ONE`, read once
    one_by_one: std::sync::OnceLock<bool>,
    /// machines `home.log` failed to: the next move there uses `home.import`
    log_failed: Mutex<HashSet<String>>,
    #[cfg(test)] spoil: std::sync::atomic::AtomicBool,
    preflight: Mutex<Option<HashMap<String, Value>>>,
    preflight_in_flight: Mutex<HashSet<String>>,
    pub ownership: tokio::sync::Mutex<()>,
    /// what the machine of an open switch was called, when its link is gone since
    switch_name: Mutex<Option<String>>,
    #[cfg(test)] cut: std::sync::atomic::AtomicU8,
}

/// Sanitize raw transport / RPC / OS error strings into plain-English user-facing copy.
pub fn humanize_move_error(target: &str, raw: &str) -> String {
    let mut s = raw.trim();
    for prefix in [
        "home.import:", "home.log:", "home.file:", "home.finish:", "home.begin:",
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
                Some(th) => (Some(m.page_ents_snap(&uber_thread, 0, 64)), !th.last_user_msg.is_empty()),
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
    /// the threads whose messages the lines hold: the pictures filed for them go along (`homecopy::collect`)
    pub threads: HashSet<String>,
}
const SKIP_T: &[&str] = &["UberOp", "LockChanged", "SessionSet", "WorktreeSet", "PeerSet", "ProjectCreated", "ProjectRemoved", "TaskDelegated", "TaskDelivered", "TaskStateSet", "PushCleared"];
const DEVICE_T: &[&str] = &["DeviceRegistered", "DevicePrefs", "DeviceDropped"];
/// Settings of this machine, or naming it, or a project thread's: they stay.
const SKIP_K: &[&str] = &["machine.", "peer.", "uber.", "projects.", "probe:", "layout:", "lock.", "locks.", "accounts.", "account.", "allowance.", "limit.", "session.", "tz.checked",
    "restart.", "liveness.", "hub.", "update.", "sandbox.", "far.", "home.", "words.", "push.apns.", "ring.front", "enterprise."];
/// Whether a setting stays here. A routine's mail that is not filed yet (bots/routines.rs `file_owed`) goes along, under its own id: the machine that takes the home files it.
fn stays_here(k: &str) -> bool { SKIP_K.iter().any(|p| k.starts_with(p)) && !k.starts_with("words.mail.") }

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
            if stays_here(k) || k.replace(':', ".").split('.').any(|p| desk.contains(p)) { continue }
            if !last_setting.contains_key(k) { setting_order.push(k.to_string()); }
            last_setting.insert(k.to_string(), l.clone());
            continue;
        } else if !DEVICE_T.contains(&t) {
            let s = subject(e);
            if s.is_empty() || desk.contains(s) { continue }
            if ["parent", "by", "source"].iter().any(|f| desk.contains(gs(e, f))) { continue }
        }
        hex64(l, &mut c.hashes);
        if t == "MessagePosted" { c.threads.insert(gs(e, "thread").into()); }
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
/// `carry` + `uber_lines` over `store[from..to)`, read 4096 lines at a time: the carried lines (then the uberbot's own ops) by their places in
/// the log, never the lines themselves (`Carry::lines` stays empty): a log of gigabytes does not fit in memory.
pub fn carry_from_store(store: &crate::store::Store, from: usize, to: usize, uid: &str, now: u64) -> Result<(Carry, Vec<u32>, Vec<u32>), String> {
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
    let (mut lines, mut ops) = (Vec::<u32>::new(), Vec::<u32>::new());
    let mut last_setting: HashMap<String, u32> = HashMap::new();
    let mut setting_order: Vec<String> = Vec::new();
    for a in (from..to).step_by(STEP) {
        let b = (a + STEP).min(to);
        let chunk = store.range(a, b).map_err(|e| format!("{e:#}"))?;
        for (i, l) in chunk.into_iter().enumerate() {
            let at = (a + i) as u32;
            if let Some(t) = crate::session::event_type(&l) {
                if t == "UberOp" {
                    if !uid.is_empty() && l.contains(uid) {
                        if let Ok(e) = serde_json::from_str::<Value>(&l) {
                            if e["$"] == "UberOp" && e["uid"] == uid { ops.push(at); }
                        }
                    }
                    continue;
                }
                if t == "UberSet" || SKIP_T.contains(&t) { continue }
            }
            let Ok(e) = serde_json::from_str::<Value>(&l) else { continue };
            let t = gs(&e, "$");
            if t == "UberOp" {
                if !uid.is_empty() && e["uid"] == uid { ops.push(at); }
                continue;
            }
            if t == "UberSet" || SKIP_T.contains(&t) { continue }
            if t == "SettingSet" {
                let k = gs(&e, "key");
                if stays_here(k) || k.replace(':', ".").split('.').any(|p| desk.contains(p)) { continue }
                if !last_setting.contains_key(k) { setting_order.push(k.to_string()); }
                last_setting.insert(k.to_string(), at);
                continue;
            } else if !DEVICE_T.contains(&t) {
                let s = subject(&e);
                if s.is_empty() || desk.contains(s) { continue }
                if ["parent", "by", "source"].iter().any(|f| desk.contains(gs(&e, f))) { continue }
            }
            hex64(&l, &mut c.hashes);
            if t == "MessagePosted" && !c.threads.contains(gs(&e, "thread")) { c.threads.insert(gs(&e, "thread").into()); }
            lines.push(at);
        }
    }
    for k in setting_order {
        if let Some(at) = last_setting.remove(&k) {
            hex64(&store.get(at as usize).map_err(|e| format!("{e:#}"))?, &mut c.hashes);
            lines.push(at);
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
    Ok((c, lines, ops))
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

/// A switch that was never confirmed (the hub ended, or the line broke, between "this machine lets go" and "it is there"): `{link, name}` of the
/// machine it was going to, None while the home is here or known to be elsewhere, or while the move still runs.
async fn open_switch(hub: &Arc<Hub>) -> Option<Value> {
    let link = hub.setting("home.switching").await.filter(|l| !l.is_empty())?;
    if !hub.setting("home.at").await.unwrap_or_default().is_empty() || !uber(hub).await.is_empty() || job(hub)["state"] == "moving" { return None }
    let name = hub.far_machines().into_iter().find(|(l, _, _)| *l == link).map(|(_, n, _)| n).filter(|n| !n.is_empty())
        .or_else(|| hub.home_move.switch_name.lock().unwrap().clone()).unwrap_or_else(|| "the other machine".into());
    Some(json!({"link": link, "name": name}))
}
/// The answer an open switch still lacks: the machine it was going to says that it holds this very uberbot. Then the move is done, as if its answer had come at once,
/// and what waited here goes there. One of the two wins, this or a Reclaim (`ownership`): after a Reclaim there is no open switch left to close. False: nothing is known yet.
async fn close_switch(hub: &Arc<Hub>, link: &str) -> bool {
    let same = |v: Option<Value>| v.filter(|v| gs(v, "link") == link);
    let Some(sw) = same(open_switch(hub).await) else { return false };
    let Ok(st) = far_move(hub, link, "home.state", &json!({})).await else { return false };
    let their = gs(&st, "uber").to_string(); if their.is_empty() || !hub.mirrors().has_bot(link, &their) { return false }
    let (store, now) = (hub.store.clone(), now_s());
    let Ok(Ok((was, _, _))) = tokio::task::spawn_blocking(move || reclaim_events_from_store(&store, now)).await else { return false };
    if !was.iter().any(|e| e["$"] == "UberSet" && gs(e, "bot") == their) { return false } // it has one of its own
    let one = hub.home_move.ownership.lock().await;
    if same(open_switch(hub).await).is_none() { return false }
    let url = hub.far_machines().into_iter().find(|(l, _, _)| l == link).map(|(_, _, u)| u).unwrap_or_default();
    let at = json!({"link": link, "mid": gs(&st, "mid"), "name": gs(&sw, "name"), "url": url, "at": now}).to_string();
    let ev: Vec<Value> = [("home.at", at.as_str()), ("home.here", ""), ("home.switching", ""), ("home.moving", "")].iter().map(|(k, v)| json!({"$":"SettingSet","key":k,"value":v,"at":now})).collect();
    if hub.commit_many(&ev).await.is_err() { return false }
    *hub.home_move.state.lock().unwrap() = None; hub.set_info("home.move", "").await;
    let _ = set_reclaim_confirm(hub, false).await; publish_switch(hub).await; publish_offer(hub).await;
    drop(one); release(hub, true).await;
    if let Some(b) = crate::bots::api::of(hub) { b.ring_publish().await; }
    eprintln!("backplane: home move: {} has the home; the move that was cut short is done", gs(&sw, "name"));
    true
}
/// Publish `open_switch` to `info["home.switch"]` for Settings → Machines (`open_switch_rows`).
async fn publish_switch(hub: &Arc<Hub>) {
    let v = open_switch(hub).await.map_or(String::new(), |v| v.to_string());
    hub.set_info("home.switch", &v).await;
    hub.bump_views();
}
/// The value of the press that answers the question about an open switch: it reclaims nothing else.
pub const SWITCH: &str = "switch";
/// The Uberbot rows of Settings → Machines while a switch is open: what is known, and the way out.
pub fn open_switch_rows(switch: &Value, confirm: bool) -> Vec<Value> {
    let name = gs(switch, "name");
    let ask = json!({"label": "Reclaim here now", "action": "machine-home-reclaim-ask", "value": "reclaim", "on": true});
    let mut r = vec![json!({"label": "Uberbot", "tone": "warn", "buttons": [ask], "note": format!(
        "The move to {name} was cut short. Uberbot and its bots no longer run on this computer, and {name} did not confirm that they run there. What you send them waits here.")})];
    if confirm {
        r.push(json!({"label": format!("Reclaim Uberbot from {name}?"), "sub": true, "tone": "warn", "note": format!(
            "Uberbot and its bots run on this computer again, as they were when the move was cut short, and what waited here is delivered to them. If {name} did finish the move, its copy stops as soon as the two machines are connected. Until then both run, and what the copy on {name} did is not brought back."),
            "buttons": [
                json!({"label": "Confirm reclaim here now", "action": "machine-home-reclaim", "value": SWITCH, "on": true}),
                json!({"label": "Cancel", "action": "machine-home-reclaim-cancel", "value": "reclaim", "on": false}),
            ]}));
    }
    r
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
            let updated = told(if rec.is_object() { rec } else { json!({"epoch": epoch, "from_link": link}) }, Some(&v), now_s());
            let _ = hub.commit(&json!({"$":"SettingSet","key":RECLAIM_RECORD_KEY,"value":updated.to_string(),"at":now_s()})).await;
            publish_reclaim_info(hub).await;
            eprintln!("backplane: home move: reconciled stale remote copy on {link} at reclaim epoch {epoch}");
            Ok(v)
        }
        Err(e) => {
            if rec["demoted"] == true { let _ = hub.commit(&json!({"$":"SettingSet","key":RECLAIM_RECORD_KEY,"value":told(rec, None, now_s()).to_string(),"at":now_s()})).await; }
            Err(e)
        }
    }
}

/// A machine that said it gave up its copy and had no bot to give up is asked again, this long after and at most so many times. A build without the gate of
/// net/startgate.rs says so while it starts, before it has read its bots, and then runs them for good. The next answer tells the two apart: it had none
/// ("already"), or it finds them now.
const SURE_AFTER_S: u64 = 30;
const SURE_ASKS: u64 = 10;
/// Whether the machine the home was taken back from is to be told (again). Nothing is asked of one that never had it.
fn to_tell(rec: &Value, now: u64) -> bool {
    if gs(rec, "from_link").is_empty() { return false }
    if rec["demoted"] != true { return true }
    let n = |k: &str| rec[k].as_u64().unwrap_or(0);
    rec["sure"] != true && n("retired_bots") == 0 && n("asked") < SURE_ASKS && now.saturating_sub(n("demoted_at")) >= SURE_AFTER_S
}
/// The record after that machine's answer (None: it could not be asked again). An answer to a second question that found nothing more leaves what the person reads as it was.
fn told(mut rec: Value, answer: Option<&Value>, now: u64) -> Value {
    let again = rec["demoted"] == true;
    let n = |k: &str| answer.and_then(|v| v[k].as_u64()).unwrap_or(0);
    if answer.is_some() && (!again || n("retired_bots") > 0) {
        rec["retired_bots"] = json!(n("retired_bots"));
        rec["retired_routines"] = json!(n("retired_routines"));
        rec["dismissed"] = json!(false);
    }
    rec["asked"] = json!(if again { rec["asked"].as_u64().unwrap_or(0) + 1 } else { 1 });
    rec["demoted_at"] = json!(now);
    if let Some(v) = answer { rec["demoted"] = json!(true); rec["sure"] = json!(!(v["demoted"] == true && v["retired_bots"].as_u64() == Some(0))); }
    rec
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
            && to_tell(&rec, now_s());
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
        // a move that was never confirmed: this machine can say now whether it has the home (its bots may show here a moment after it does)
        for _ in 0..15 { if local_holds || open_switch(&h).await.is_none_or(|v| gs(&v, "link") != l) || !super::peerws::connected(&h.cfg.home, &l) || close_switch(&h, &l).await { break } tokio::time::sleep(std::time::Duration::from_secs(2)).await; }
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
    // (no bots to be seen is not no bots: the other machine asks again, and this one has them after a start that went well)
    if crate::bots::api::of(hub).is_none() && crate::guard::bots_away() { return Err("the bots are not running there".into()) }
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
    publish_switch(hub).await;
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
pub async fn reclaim(hub: &Arc<Hub>) -> Result<Value, String> { reclaim_as(hub, "").await }
/// `asked`: `SWITCH` when the person answered the question about an open switch. The other machine's answer may have come while it was open: then the home is there, which is
/// not what they were asked, and nothing is reclaimed.
pub async fn reclaim_as(hub: &Arc<Hub>, asked: &str) -> Result<Value, String> {
    let _guard = hub.home_move.ownership.lock().await;
    let _ = set_reclaim_confirm(hub, false).await;
    if !uber(hub).await.is_empty() {
        return Ok(already_here());
    }
    if asked == SWITCH && open_switch(hub).await.is_none() && job(hub)["state"] != "moving" {
        let at: Value = serde_json::from_str(&hub.setting("home.at").await.unwrap_or_default()).unwrap_or(Value::Null);
        return Err(format!("{} has confirmed the move meanwhile: Uberbot and its bots run there. Nothing was changed.", if gs(&at, "name").is_empty() { "The other machine" } else { gs(&at, "name") }));
    }
    // a switch that was never confirmed: the machine it went to may hold a copy, so it is told as a known holder is
    let open = hub.setting("home.switching").await.filter(|l| !l.is_empty());
    if open.is_some() && job(hub)["state"] == "moving" { return Err("a move is running".into()) }
    let at: Value = match open_switch(hub).await {
        Some(v) => v,
        None => serde_json::from_str(&hub.setting("home.at").await.unwrap_or_default()).unwrap_or(Value::Null),
    };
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
            // (the machine of an open switch may hold the next term already: this one is past it)
            let held = serde_json::from_str::<Value>(&w.reg(&uid, "lease")).ok().and_then(|v| v["term"].as_u64()).unwrap_or(0);
            let next_term = held.saturating_add(if open.is_some() { 2 } else { 1 }).max(new_epoch);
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
        "cut": open.is_some(),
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
    publish_switch(hub).await;
    publish_offer(hub).await;
    // what the person and the bots sent since the switch waited here: it goes to them now (nothing waits so for an ordinary reclaim: what was sent on to that machine is the far outbox's)
    if open.is_some() { let h = hub.clone(); tokio::spawn(async move { release(&h, false).await }); }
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
/// O(1) logical byte size + O(providers) projectless-thread provider discovery via
/// `Model::projectless_provider_counts`, eliminating both full-archive `store.range` scans
/// and 16k-thread `model.read` scans during `homemove::preflight`.
pub async fn providers_and_bytes_fast(hub: &Hub) -> (u64, Vec<String>) {
    let st = hub.store.archive_stats();
    let bytes = st.archived_raw_bytes.saturating_add(st.hot_bytes);
    let mut providers: Vec<String> = {
        let m = hub.model().await;
        m.projectless_provider_counts
            .iter()
            .filter(|(p, &n)| !p.is_empty() && n > 0)
            .map(|(p, _)| p.clone())
            .collect()
    };
    providers.sort_unstable();
    (bytes, providers)
}

/// Streaming provider discovery + total logical byte size over `store`.
#[cfg(test)]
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
        // a call that was on its way when its move was taken back
        "home.file" | "home.secret" | "home.adopt" | "home.finish" | "home.import" | "home.log" if homelog::over_here(hub, gs(p, "of")) || homecopy::over(hub, link, gs(p, "of")) => no(homelog::OVER),
        "home.thread_adopt" => return super::threadmove::serve_adopt(hub, link, p).await,
        "home.thread_pull" => return super::threadmove::serve_pull(hub, link, p).await,
        "home.state" => {
            let status = uber_status(hub).await;
            let mid = crate::bots::api::of(hub).map(|bots| bots.my_mid()).unwrap_or_default();
            let epoch = current_reclaim_epoch(hub).await;
            let mut st = json!({"mid":mid,"uber": status.uber, "uber_empty": status.empty, "uber_used": status.used, "version": hub.cfg.version, "commit": hub.cfg.commit, "features": super::peerver::PEER_FEATURES, "capabilities": super::peerver::REQUIRED_MOVE_CAPABILITIES, "reclaim_epoch": epoch, "lines": hub.store.len(), "here": hub.setting("home.here").await.unwrap_or_default(), "at": hub.setting("home.at").await.unwrap_or_default(), "move": hub.home_move.state.lock().unwrap().clone().unwrap_or(Value::Null)});
            if homelog::offered(hub) { st["log"] = json!(homelog::V) }
            st["resume"] = json!(homecopy::V);
            ok(st)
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
            homecopy::take_secret(hub, link, gs(p, "of"), name, value, purpose)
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
        "home.have" | "home.drop" => match homecopy::serve(hub, link, m, p).await { Ok(v) => ok(v), Err(e) => no(&e) },
        "home.cancel" => match cancel(hub).await { Ok(v) => ok(v), Err(e) => no(&e) },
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
            if root_dir(hub, root).is_none() { return no("no such root") }
            use base64::Engine as _;
            let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(gs(p, "b64")) else { return no("not base64") };
            let off = p["off"].as_u64().unwrap_or(0);
            // (it waits apart until `home.finish`, net/homecopy.rs)
            let (rel, root, h, from) = (rel.to_string(), root.to_string(), hub.clone(), link.to_string());
            let (ro, re, of, seq) = (root.clone(), rel.clone(), gs(p, "of").to_string(), p["seq"].as_u64().unwrap_or(0));
            let r = tokio::task::spawn_blocking(move || homecopy::take_piece(&h, &from, (&of, seq), &ro, &re, off, &bytes)).await;
            match r { Ok(Ok(())) => ok(json!({})), Ok(Err(e)) => no(&format!("could not write {root}/{rel}: {e}")), Err(_) => no("could not write it") }
        }
        "home.import" => {
            let lines: Vec<String> = p["lines"].as_array().map(|a| a.iter().filter_map(|l| l.as_str().map(str::to_string)).collect()).unwrap_or_default();
            if lines.iter().any(|l| l.contains('\n') || serde_json::from_str::<Value>(l).is_err()) { return no("a line that is not one JSON event") }
            // (on a task of its own: a cut connection stops nothing half way)
            let (h, of) = (hub.clone(), gs(p, "of").to_string());
            match tokio::spawn(async move { homelog::take(&h, lines, &of).await }).await { Ok(Ok((n, _))) => ok(json!({"took": n})), Ok(Err(e)) => no(&e), Err(_) => no("the lines could not be taken") }
        }
        "home.log" => homelog::serve(hub, link, p).await,
        "home.finish" => {
            let _guard = hub.home_move.ownership.lock().await;
            if homelog::over_here(hub, gs(p, "of")) { return no(homelog::OVER) }
            *hub.home_move.seen.lock().unwrap() = None;
            homelog::done(hub).await;
            let was_open = hub.setting("home.switching").await.is_some_and(|l| !l.is_empty());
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
            ev.push(json!({"$":"SettingSet","key":"home.switching","value":"","at":now})); // (a switch from here that was never confirmed: the home is here again)
            ev.push(json!({"$":"SettingSet","key":"home.moving","value":"","at":now})); // (one asked back that `watch_back` had given up on)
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
            // what came is put in its place, and goes back when the move does not hold after all
            let term = p["leaseTerm"].as_u64().unwrap_or(0);
            let (h, l, of) = (hub.clone(), link.to_string(), gs(p, "of").to_string());
            if let Err(e) = tokio::task::spawn_blocking(move || homecopy::place(&h, &l, &of, term).inspect_err(|_| homecopy::unplace(&h, &l, term))).await.unwrap_or_else(|_| Err("what came could not be put in its place".into())) { return no(&e) }
            if let Err(e) = hub.commit_many(&ev).await {
                let (h, l) = (hub.clone(), link.to_string()); let _ = tokio::task::spawn_blocking(move || homecopy::unplace(&h, &l, term)).await;
                return no(&format!("{e:#}"))
            }
            { let h = hub.clone(); tokio::spawn(async move { file_owed(&h).await }); } // what a routine had not filed there (it waits for `_tx`)
            drop(_tx);
            homecopy::Book::forget(&hub.cfg.home);
            publish_switch(hub).await;
            if was_open && hub.home_move.state.lock().unwrap().as_ref().map_or(true, |s| s["state"] != "moving") { let h = hub.clone(); tokio::spawn(async move { release(&h, false).await }); }
            if job(hub)["state"] == "failed" { tell(hub, "done", "moved", "this machine").await }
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
            // a move that did not hold: what came here is switched off again (its lines stay). One at a time with `home.finish`, and after the last line taken
            let _guard = hub.home_move.ownership.lock().await;
            let unfinished = gs(p, "unfinished");
            let of = if unfinished.is_empty() { gs(p, "of") } else { unfinished };
            // (said late, of a move that never got as far: the home has come here since, from another machine or by a later move)
            // (said late, with a lease that another has followed since: the home came here by a later move, from whichever machine, and stays. One that
            // failed here is not such a case: its sender takes no new lease before this has answered)
            let (uid, term) = (gs(p, "uid").to_string(), p["leaseTerm"].as_u64().unwrap_or(0));
            let followed = if uid.is_empty() || term == 0 { false } else {
                let held = match crate::bots::api::of(hub) { Some(b) => serde_json::from_str::<Value>(&b.world_read().await.reg(&uid, "lease")).ok().and_then(|v| v["term"].as_u64()).unwrap_or(0), None => 0 };
                held.max(hub.setting(&format!("home.retired.{uid}")).await.and_then(|t| t.parse::<u64>().ok()).unwrap_or(0)) > term
            };
            if followed || homecopy::past(hub, link, of) || !unfinished.is_empty() && !hub.setting("home.here").await.unwrap_or_default().is_empty() && !uber(hub).await.is_empty() { return homelog::close(hub, link, of, async { match homecopy::shut(hub, link, of) { Ok(()) => ok(json!({"moot": true})), Err(e) => no(&e) } }).await }
            let ev: Vec<Value> = p["retire"].as_array().cloned().unwrap_or_default();
            let now = now_s();
            let mut ev: Vec<Value> = ev.into_iter().filter(|e| matches!(gs(e, "$"), "BotDeleted" | "RoomDeleted" | "HookSet" | "UberSet")).collect();
            ev.push(json!({"$":"SettingSet","key":"home.here","value":"","at":now}));
            let uid = gs(p, "uid");
            if let Some(term) = p["leaseTerm"].as_u64().filter(|_| !uid.is_empty()) {
                ev.push(json!({"$":"SettingSet","key":format!("home.retired.{uid}"),"value":term.to_string(),"at":now}));
            }
            // (on disk before this answers, so that a call still on the way is refused after a restart too)
            if let Err(e) = homelog::close(hub, link, of, async { homecopy::shut(hub, link, of)?; hub.commit_many(&ev).await.map_err(|e| format!("{e:#}")) }).await { return no(&e) }
            // the files and secrets that `home.finish` of this same move put in place
            if let Some(term) = p["leaseTerm"].as_u64().filter(|t| *t > 0 && !uid.is_empty()) {
                let (h, l) = (hub.clone(), link.to_string()); let _ = tokio::task::spawn_blocking(move || homecopy::unplace(&h, &l, term)).await;
            }
            ok(json!({}))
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
    fn save(&self) -> Result<(), String> {
        let Some(p) = &self.path else { return Ok(()) };
        let data = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        crate::ckpt::write_atomic(p, &[&data]).map_err(|e| format!("Could not save messages during the move. {e}"))
    }
    /// Only a saved message can be acknowledged, or count as a duplicate.
    fn hold(&mut self, q: Value) -> Result<(), String> {
        let id = gs(&q, "msg");
        if !id.is_empty() && self.held.iter().any(|h| gs(h, "msg") == id && gs(h, "thread") == gs(&q, "thread")) { return Ok(()) }
        self.held.push(q);
        if let Err(e) = self.save() { self.held.pop(); return Err(e) }
        Ok(())
    }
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
                if let Err(e) = m.hold(q) { return Some(Err(e)) }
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
    { let mut g = hub.home_move.moving.lock().unwrap(); if let Some(m) = g.as_mut() { if m.threads.contains(thread) { let mut q = d.clone(); crate::session::composer::mention::bind_forward(&mut q, d["machineTargets"].is_object()); q["via"] = json!("deliver"); return Some(m.hold(q)) } } }
    let at_s = hub.setting("home.at").await.unwrap_or_default(); if at_s.is_empty() { return None }
    let at: Value = serde_json::from_str(&at_s).ok()?; let link = gs(&at, "link").to_string(); if link.is_empty() { return None }
    let project = hub.model().await.threads.get(thread).map(|t| t.project.clone());
    let far = hub.far(); let there = |id: &str| far.as_ref().map_or(false, |f| f.has(id));
    let to = moved_thread(&at_s, thread, project.as_deref(), &there)?;
    Some(deliver_there(&to, &link, d))
}
/// Whether a home move carries this thread now or took it: `hold_delivery` would keep its message from the copy here.
pub async fn holds(hub: &Arc<Hub>, thread: &str) -> bool {
    if hub.home_move.moving.lock().unwrap().as_ref().is_some_and(|m| m.threads.contains(thread)) { return true }
    let at = hub.setting("home.at").await.unwrap_or_default(); if at.is_empty() { return false }
    let project = hub.model().await.threads.get(thread).map(|t| t.project.clone());
    let far = hub.far(); moved_thread(&at, thread, project.as_deref(), &|id| far.as_ref().map_or(false, |f| f.has(id))).is_some()
}
fn deliver_there(to: &str, link: &str, d: &Value) -> Result<(), String> {
    let Some(out) = crate::net::farsend::global() else { return Err("this hub cannot reach another machine".into()) };
    let mut q = d.clone();
    crate::session::composer::mention::bind_forward(&mut q, d["machineTargets"].is_object());
    q["thread"] = json!(crate::net::far::local(to)); if let Some(o) = q.as_object_mut() { o.remove("via"); }
    let msg = if gs(&q, "msg").is_empty() { format!("hd{}", now_ms()) } else { gs(&q, "msg").to_string() }; q["msg"] = json!(msg);
    out.hold_m(to, link, "home.deliver", &format!("hd:{msg}"), q, crate::net::farsend::now_ms()).map_err(str::to_string)
}
/// A held message to its thread on the new home, through the far outbox (it goes when that machine answers, and shows in that thread's strip until it does).
fn forward(to: &str, link: &str, p: &Value) -> Result<(), String> {
    let Some(out) = crate::net::farsend::global() else { return Err("this hub cannot reach another machine".into()) };
    let mut q = p.clone(); q["thread"] = json!(crate::net::far::local(to));
    if gs(&q, "msg").is_empty() { q["msg"] = json!(format!("hm{}-{}", now_ms(), q.to_string().len())) }
    out.hold(to, link, q, crate::net::farsend::now_ms()).map_err(str::to_string)
}
/// A move's hold on `threads` toward `link`, as `begin` sets it (the tests set it alone).
#[cfg(test)] pub(crate) fn hold_for(hub: &Arc<Hub>, link: &str, threads: &[&str]) { let m = Moving { link: link.into(), threads: threads.iter().map(|t| t.to_string()).collect(), held: vec![], path: Some(held_path(&hub.cfg.home)) }; m.save().unwrap(); *hub.home_move.moving.lock().unwrap() = Some(m); }
/// The process ends mid-move (the tests' restart): what was held is only on disk.
#[cfg(test)] pub(crate) fn forget_in_memory(hub: &Arc<Hub>) { *hub.home_move.moving.lock().unwrap() = None; }
#[cfg(test)] pub(crate) fn held_now(hub: &Arc<Hub>) -> usize { hub.home_move.moving.lock().unwrap().as_ref().map_or(0, |m| m.held.len()) }
/// The end of a move: the held messages go to the new home (`moved`) or, when it failed, to this hub's own threads as they would have.
pub(crate) async fn release(hub: &Arc<Hub>, moved: bool) {
    file_owed(hub).await; // the bots run here: filed. They went: that machine files it, and it is owed here no longer
    let Some(m) = hub.home_move.moving.lock().unwrap().take() else { return };
    deliver_held(hub, m, moved).await
}
async fn file_owed(hub: &Arc<Hub>) { if let Some(b) = crate::bots::api::of(hub) { b.file_owed().await } }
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
            if let Err(e) = m.save() { eprintln!("home move: {e}") }
        } else {
            let mut snap = m.clone();
            snap.held = failed.iter().chain(m.held.iter()).cloned().collect();
            if let Err(e) = snap.save() { eprintln!("home move: {e}") }
        }
    }
    if failed.is_empty() {
        if let Some(p) = &m.path { let _ = std::fs::remove_file(p); }
    } else {
        m.held = failed;
        if let Err(e) = m.save() { eprintln!("home move: {e}") }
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
/// status (`auth status`, `login status`, `account/read`: no turn, no usage); a connected named account (a sync account included) counts as signed in.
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
        "codex" => (crate::settings::onboard::probe_codex_signed(&prog, cli.child_path().as_deref(), std::time::Duration::from_secs(15)).await, String::new()),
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
#[cfg(test)]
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
    let th = match crate::bots::api::of(hub) { Some(b) => { let w = b.world_read().await; let u = w.uber_bot(); if u.is_empty() { String::new() } else { w.bot(&u).map(|x| x.thread.clone()).unwrap_or_default() } } None => String::new() };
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
    if state == "moving" && step != "stopping" && (hub.home_move.copy.may_stop() || hub.home_move.copy.there.load(std::sync::atomic::Ordering::SeqCst)) { v["cancel"] = json!(true) }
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
/// The calls that copy: these wait for a relay or a machine that is gone for a while (`homecopy::QUIET`), the others only for the tries above.
const COPIES: &[&str] = &["home.have", "home.drop", "home.file", "home.adopt", "home.secret", "home.log", "home.import"];
/// How an error of `far_move` begins when the machine gave no answer at all.
const AWAY: &str = "that machine is away";
/// And when a relay on the way refused it all the time.
const BUSY: &str = "the relay between the two machines takes no more for now";
/// One of the move's own calls (each idempotent on the receiver: a chunk taken again is taken once): sent to the paired machine whatever another
/// caller's last answer marked it (away), tried again on no answer or a 5xx, and logged with its size and time so a failure says which.
/// While a move is active, transient away-flaps surface a visible `retrying` state (attempt N/5) distinct from normal progress and failure.
async fn far_move(hub: &Arc<Hub>, link: &str, m: &str, p: &Value) -> Result<Value, String> {
    let size = p.to_string().len();
    let t0 = std::time::Instant::now();
    let max_tries = MOVE_BACKOFF_S.len() + 1;
    let copy = &hub.home_move.copy;
    // what the move copies waits out a relay that is busy or gone, as long as any of it is answered now and then
    let patient = COPIES.contains(&m);
    let with; let p = if patient || matches!(m, "home.finish" | "home.retire") { let mut v = p.clone(); v["of"] = json!(copy.id()); v["seq"] = json!(copy.next()); with = v; &with } else { p };
    let (mut n, mut lost, mut told) = (0usize, 0usize, false);
    let (code, text) = loop {
        copy.turn(hub, link, p).await?;
        let (c, t) = hub.far_raw_paired(link, m, p).await;
        n += 1;
        let busy = c == 429;
        if !(busy || c == 0 || (c >= 500 && c != 501)) { copy.answered(); break (c, t) }
        if patient { copy.lower() }
        if if patient { copy.silent() } else if busy { t0.elapsed() > homecopy::QUIET[2] } else { lost >= MOVE_BACKOFF_S.len() } { break (c, t) }
        if busy { copy.nap(homecopy::busy_wait(&t, n)).await?; continue }
        lost += 1;
        if patient && told { copy.nap(std::time::Duration::from_secs(MOVE_BACKOFF_S[(lost - 1).min(3)])).await?; continue }
        told = true;
        let cur_state = hub.home_move.state.lock().unwrap().clone();
        if let Some(prev) = cur_state.as_ref().filter(|s| s["state"] == "moving") {
            let mut retrying = prev.clone();
            let prev_step = gs(prev, "step").to_string();
            let prev_note = gs(prev, "note").to_string();
            if !prev_step.is_empty() && prev_step != "retrying" {
                retrying["prev_step"] = json!(prev_step);
            }
            if !prev_note.is_empty() && prev_step != "retrying" {
                retrying["prev_note"] = json!(prev_note);
            }
            retrying["state"] = json!("moving");
            retrying["step"] = json!("retrying");
            retrying["retrying"] = json!(true);
            if !patient { retrying["attempt"] = json!(lost + 1); retrying["max_attempts"] = json!(max_tries); }
            retrying["at"] = json!(now_s());
            *hub.home_move.state.lock().unwrap() = Some(retrying.clone());
            hub.set_info("home.move", &retrying.to_string()).await;
            hub.bump_views();
            let to_name = gs(&retrying, "to").to_string();
            if !to_name.is_empty() {
                let mut v = json!({"to": to_name, "state": "moving", "step": "retrying", "at": now_s()});
                if !patient { v["attempt"] = json!(lost + 1); v["max_attempts"] = json!(max_tries); }
                set_moving(hub, v).await;
            }
        }
        copy.nap(std::time::Duration::from_secs(MOVE_BACKOFF_S[(lost - 1).min(3)])).await?;
    };
    if told && code == 200 {
        // Restore prior moving step & progress note so the warning badge clears immediately once the link recovers.
        let prev_state = hub.home_move.state.lock().unwrap().clone().filter(|s| gs(s, "step") == "retrying");
        if let Some(mut restored) = prev_state {
            if restored["state"] == "moving" {
                for (k, from) in [("step", "prev_step"), ("note", "prev_note")] { let v = gs(&restored, from).to_string(); restored[k] = json!(v); }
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
                let to_name = gs(&restored, "to");
                if !to_name.is_empty() { set_moving(hub, json!({"to": to_name, "state": "moving", "at": now_s()})).await; }
            }
        }
    }
    eprintln!("backplane: home move: {m} {size} B: {code} in {} ms{}", t0.elapsed().as_millis(), if n > 1 { format!(" after {n} tries") } else { String::new() });
    if code == 429 { return Err(format!("{BUSY} ({m} was refused {n} times in {} minutes): try again later, and the move goes on from here", t0.elapsed().as_secs().div_ceil(60))) }
    if code == 0 { return Err(format!("{AWAY}: {m} of {size} bytes had no answer after {n} tries")) }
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

/// The lines to the receiver: by `home.log` when it takes that (`log`: its `home.state` said so), then compared on both sides before this returns;
/// to an older one by one `home.import` after another, as it always was (also when switched off, or after `home.log` failed there).
async fn send_lines(hub: &Arc<Hub>, link: &str, log: bool, lines: homelog::Lines, fresh: bool, progress: Option<(usize, usize)>) -> Result<(), String> {
    let lines = Arc::new(lines);
    if log && homelog::usable(hub, link) { return homelog::send(hub, link, lines, fresh, progress).await.map(|_| ()).inspect_err(|e| homelog::failed(hub, link, e)) }
    let mut at = 0;
    loop {
        // (a few calls' lines at a time, so the log is never in memory whole)
        let (l, mut part) = (lines.clone(), Vec::new());
        while part.iter().map(String::len).sum::<usize>() < 32 * CHUNK {
            let (l, from) = (l.clone(), at + part.len());
            let more = tokio::task::spawn_blocking(move || l.from(from)).await.map_err(|_| "the log could not be read".to_string())??;
            if more.is_empty() { break } part.extend(more);
        }
        if part.is_empty() { return Ok(()) }
        send_lines_progress(hub, link, &part, progress.map(|(base, total)| (base + at, total))).await?;
        at += part.len();
    }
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

/// Like `move_to`, with an explicit `replace` flag to replace even an active/used Uberbot on `link`.
/// Enforces server-side `preflight` before any data moves.
#[cfg(test)]
pub async fn move_to_with(hub: &Arc<Hub>, link: &str, replace: bool) -> Result<Value, String> {
    move_to_inner(hub, link, replace, false, false).await
}
async fn move_to_inner(hub: &Arc<Hub>, link: &str, replace: bool, preflight_done: bool, hold: bool) -> Result<Value, String> {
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
    let (uber_here, uid) = { let w = bots.world_read().await; (w.uber_bot(), w.uid()) };
    if uber_here.is_empty() { tell_detail(hub, "failed", "checking", "Uberbot does not run on this computer", Some((link, &name, false))).await; return Err("Uberbot does not run on this computer".into()) }
    if let Some(why) = target_uber_error(&name, &st, replace) {
        let replace_needed = !replace && st.get("uber_empty").is_some();
        tell_detail(hub, "failed", "checking", &why, Some((link, &name, replace_needed))).await;
        return Err(why);
    }
    if !gs(&st, "uber").is_empty() {
        eprintln!("backplane: home move: replacing {} uberbot {} on {name}", if replace { "existing" } else { "untouched default" }, gs(&st, "uber"));
    }
    let home = hub.cfg.home.clone();
    let log = st["log"].as_u64().unwrap_or(0) >= 1;
    let relayed = homecopy::relayed(hub, link, &url).await;
    hub.home_move.copy.begin(relayed);
    let copy = homecopy::Copy::new(hub, link, gs(&st, "mid"), st["resume"].as_u64().unwrap_or(0) >= 1, relayed);
    let scan = || {
        let (store, uid) = (hub.store.clone(), uid.clone()); let n = store.len();
        async move { tokio::task::spawn_blocking(move || carry_from_store(&store, 0, n, &uid, now_s()).map(|(c, places, ops)| (c, places, ops, n))).await.map_err(|_| "carry".to_string())? }
    };
    let r: Result<(Arc<Carry>, Vec<u32>, usize), String> = async {
        // the files first, while the bots still answer: pass after pass, until what changed since the last one is little
        let files = async |c: &Arc<Carry>| homecopy::collect(hub, c).await.into_iter().filter(|i| !homecopy::secret(i)).collect::<Vec<_>>();
        copy.clear().await?;
        let c = Arc::new(scan().await?.0);
        let mut items = files(&c).await;
        copy.ask(&items).await?;
        for _ in 0..4 {
            let t0 = std::time::Instant::now();
            let sent = copy.pass(items, false).await?;
            if sent < 16 << 20 && t0.elapsed().as_secs() < 30 { break }
            items = files(&c).await;
        }
        // a turn that runs now may end first
        let t0 = std::time::Instant::now();
        while t0.elapsed().as_secs() < 120 && carried_threads(hub).await.iter().any(|t| crate::bots::api::turn_running(t)) { hub.home_move.copy.nap(std::time::Duration::from_secs(1)).await? }
        // from here on messages to the bots wait for the new home; the log is not sent before this, or their routines would run on both machines
        if hold { hold_from_now(hub, link).await? }
        hub.home_move.copy.phase(1);
        // a rehearsal (test/e2e/homemove/everywhere.py) holds the copy open a moment, so a message can be sent mid-move
        if let Some(ms) = std::env::var("BACKPLANE_MOVE_PAUSE_MS").ok().and_then(|v| v.parse::<u64>().ok()) { tokio::time::sleep(std::time::Duration::from_millis(ms.min(30_000))).await; }
        super::registry::flush(hub).await;
        // the log as it is now
        let (c, places, ops, n0) = scan().await?;
        let c = Arc::new(c);
        copy.pass(files(&c).await, false).await?;
        // (this hub may end in the middle: then it still knows what the other machine is to let go of)
        { let mut b = copy.book.lock().unwrap(); b.retire = c.retire.iter().filter(|e| e["$"] != "UberSet").cloned().collect(); }
        copy.save()?;
        let lines = homelog::Lines::At(hub.store.clone(), places.iter().chain(&ops).copied().collect());
        let total_lines = lines.len();
        tell_progress(hub, "log", &format!("0 / {total_lines} events"), 0, total_lines, true).await;
        send_lines(hub, link, log, lines, false, Some((0, total_lines))).await?;
        tell(hub, "moving", "devices", "").await;
        let ds: Vec<Value> = std::fs::read_to_string(home.join("devices-v1.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["devices"].as_array().cloned()).unwrap_or_default();
        far_move(hub, link, "home.adopt", &json!({"devices": ds})).await?;
        // what is secret goes last, so a move that fails has most often sent none of it
        tell(hub, "moving", "vault", "").await;
        copy.book.lock().unwrap().secrets = true; copy.save()?;
        let target_mid = gs(&st, "mid");
        let cur_term = { bots.world_read().await.lease().1 };
        let peer_sec = crate::net::botnet::peer_secret(&home, link);
        if let Ok(items) = crate::settings::vault::read_other(&home) {
            // (what a move to this hub left waiting here is not this hub's)
            let items: Vec<_> = items.into_iter().filter(|x| !homecopy::passing(&x.0)).collect();
            let total = items.len(); let mut differ = vec![];
            if total > 0 {
                tell_progress(hub, "vault", &format!("0 / {total} secrets"), 0, total, false).await;
            }
            for (idx, (nm, purpose, value)) in items.into_iter().enumerate() {
                let r = if !peer_sec.is_empty() && !target_mid.is_empty() && !uid.is_empty() {
                    let key = custody::derive_sealing_key(peer_sec.as_bytes(), target_mid);
                    let env = custody::seal_secret_random(&key, &uid, cur_term, &nm, value.as_bytes())
                        .map_err(|e| format!("seal secret {nm}: {e:?}"))?;
                    far_move(hub, link, "home.secret", &json!({"name": nm, "purpose": purpose, "sealed": env})).await?
                } else {
                    far_move(hub, link, "home.secret", &json!({"name": nm, "purpose": purpose, "value": value})).await?
                };
                if r["differs"] == true && !crate::settings::vault::reserved(&nm) { differ.push(nm) }
                let done = idx + 1;
                tell_progress(hub, "vault", &format!("{done} / {total} secrets"), done, total, false).await;
            }
            if !differ.is_empty() { hub.home_move.warn.lock().unwrap().push(format!("{name} keeps its own value of these secrets, which is not the one here: {}", differ.join(", "))); }
        }
        // the sync accounts arrive whole: their registry entries with their tokens (the vault entries above are only the tokens; a renewal made since is in this one)
        tell(hub, "moving", "accounts", "").await;
        let mut n = 0;
        while let Err(e) = crate::settings::accounts_sync::push_to(hub, link).await {
            // (a relay that is busy just now does not undo all that went)
            if n >= 2 * MOVE_BACKOFF_S.len() { return Err(e) }
            hub.home_move.copy.nap(std::time::Duration::from_secs(MOVE_BACKOFF_S[n.min(3)])).await?; n += 1;
        }
        // Best-effort Enterprise session refresh on the target (no-op if unenrolled or target predates `enterprise.sync`).
        crate::net::enterprise_hub::push_to_link(hub, link).await;
        // what changed while the log went, and the secrets that are files
        copy.pass(homecopy::collect(hub, &c).await, true).await?;
        let lost = copy.lost.lock().unwrap().len();
        if lost > 0 { hub.home_move.warn.lock().unwrap().push(format!("{lost} {} of the chats could not be read here and did not move", if lost == 1 { "picture" } else { "pictures" })); }
        let stays = copy.stays.load(std::sync::atomic::Ordering::SeqCst);
        if stays > 0 { hub.home_move.warn.lock().unwrap().push(format!("{stays} {} deleted here during the move and {} on {name}", if stays == 1 { "file was" } else { "files were" }, if stays == 1 { "stays" } else { "stay" })); }
        hub.home_move.copy.commit()?;
        Ok((c, places, n0))
    }.await;
    let (c, places, n0) = match r {
        Ok(v) => v,
        Err(e) => {
            let cancelled = e == homecopy::CANCELLED;
            hub.home_move.copy.end();
            tell(hub, "moving", "stopping", "").await;
            let e = match homecopy::undo(hub, &copy, &name, cancelled).await { Some(more) => format!("{e}; {more}"), None => e };
            if e == homecopy::CANCELLED { no_move(hub).await } else { tell(hub, "failed", "copying", &e).await }
            return Err(e)
        }
    };
    hub.home_move.copy.phase(2);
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
    #[cfg(test)] if hub.home_move.cut.load(std::sync::atomic::Ordering::SeqCst) == 1 { return Err("cut".into()) }
    for h in &c.hooks { crate::bots::hooks::forget(&home, h); }
    let n1 = hub.store.len();
    let later = hub.store.range(n0, n1).unwrap_or_default();
    let late = carry(&later, now_s());
    let mut extra: Vec<String> = late.lines.into_iter().filter(|l| not_retire(l, &c.retire)).collect();
    let events = places.len() + extra.len();
    extra.extend(uber_lines(&later, &uid));
    let apns = apns_of(hub).await;
    let fin: Result<(), String> = async {
        if let Some((file, path)) = apns.as_ref().map(|a| (gs(a, "file").to_string(), PathBuf::from(gs(a, "path")))) { if path.is_file() { send_file(hub, link, "apns", &file, &path).await?; } }
        send_lines(hub, link, log, homelog::Lines::Are(extra), true, None).await?;
        let cur_epoch = current_reclaim_epoch(hub).await;
        far_move(hub, link, "home.finish", &json!({"revive": c.revive, "leaseTerm":lease_term, "reclaimEpoch": cur_epoch, "hooks": c.hooks, "apns": apns.clone().unwrap_or(Value::Null), "replace": replace})).await?;
        Ok(())
    }.await;
    let at = json!({"link": link, "mid": gs(&st, "mid"), "name": name, "url": url, "at": now_s()}).to_string();
    #[cfg(test)] if hub.home_move.cut.load(std::sync::atomic::Ordering::SeqCst) == 2 { return Err("cut".into()) }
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
        copy.book.lock().unwrap().retire.clear(); // (that machine has just retired them)
        let e = match homecopy::undo(hub, &copy, &name, false).await { Some(more) => format!("{e}; {more}"), None => e };
        tell(hub, "failed", "undone", &format!("{e}; Uberbot stayed on this computer")).await;
        return Err(e)
    }
    hub.commit_many(&[
        json!({"$":"SettingSet","key":"home.at","value":at,"at":now_s()}),
        json!({"$":"SettingSet","key":"home.here","value":"","at":now_s()}),
        json!({"$":"SettingSet","key":"home.switching","value":"","at":now_s()}),
    ]).await.map_err(|e| format!("{e:#}"))?;
    homecopy::held(hub, &copy).await;
    publish_offer(hub).await;
    tell(hub, "done", "moved", &name).await;
    Ok(json!({"to": name, "events": events, "bots": c.bots.len(), "rooms": c.rooms.len(), "hooks": c.hooks.len()}))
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

/// The bots' messages are held from now until the move is over (`release`).
async fn hold_from_now(hub: &Arc<Hub>, link: &str) -> Result<(), String> {
    let m = Moving { link: link.into(), threads: carried_threads(hub).await, held: vec![], path: Some(held_path(&hub.cfg.home)) };
    m.save()?; *hub.home_move.moving.lock().unwrap() = Some(m); eprintln!("backplane: home move: messages are held"); Ok(())
}
/// The state of a hub that moves nothing and has nothing to say about it.
async fn no_move(hub: &Arc<Hub>) {
    *hub.home_move.state.lock().unwrap() = None; hub.home_move.warn.lock().unwrap().clear();
    hub.set_info("home.move", "").await; hub.bump_views();
}
/// The person's "Cancel": a move that still copies stops, what it brought leaves the other machine, and the bots never stopped answering here. On the
/// machine a home is coming back to, the one that sends it is asked. Refused once the home changes hands.
pub async fn cancel(hub: &Arc<Hub>) -> Result<Value, String> {
    let late = "the move can no longer be cancelled";
    if hub.home_move.copy.ask_stop() { tell(hub, "moving", "stopping", "").await; return Ok(json!({"cancelled": true})) }
    if !hub.home_move.copy.there.load(std::sync::atomic::Ordering::SeqCst) { return Err(late.into()) }
    let at: Value = serde_json::from_str(&hub.setting("home.at").await.unwrap_or_default()).unwrap_or(Value::Null);
    far_move(hub, gs(&at, "link"), "home.cancel", &json!({})).await?;
    hub.home_move.copy.stopped_there.store(true, std::sync::atomic::Ordering::SeqCst);
    Ok(json!({"cancelled": true}))
}

/// A move from this hub to `l`, checked first (a move that would leave Bub where it cannot answer is refused before anything is copied, and says why),
/// then run in the background. The person's messages to the moving threads are held once the files are over (`hold_from_now`).
pub async fn begin(hub: &Arc<Hub>, l: &str) -> Result<(), String> { begin_with(hub, l, false).await }
/// Like `begin`, with an explicit `replace` flag to replace an active/used Uberbot on `l`.
pub async fn begin_with(hub: &Arc<Hub>, l: &str, replace: bool) -> Result<(), String> {
    if hub.setting("home.switching").await.is_some_and(|link| !link.is_empty()) {
        return Err("a previous home move is awaiting confirmation".into());
    }
    // (the check takes a while: a second press meanwhile started a second move beside the first)
    let Ok(one) = hub.home_move.one.clone().try_lock_owned() else { return Err("a move is running".into()) };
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
    set_moving(hub, json!({"to": name, "state": "moving", "at": now_s()})).await;
    let h = hub.clone(); tokio::spawn(async move {
        let _one = one;
        let r = move_to_inner(&h, &l, replace, true, true).await;
        match &r {
            Ok(_) => set_moving(&h, Value::Null).await,
            Err(e) if e == homecopy::CANCELLED => set_moving(&h, Value::Null).await,
            Err(e) => {
                let rc = if e.contains("away") || e.contains("link is down") {
                    botmove::PreflightReasonCode::TargetAway.as_str()
                } else {
                    botmove::PreflightReasonCode::TransferFailed.as_str()
                };
                set_moving(&h, json!({"to": name, "state": "failed", "why": e, "reason_code": rc, "label_key": botmove::catalog_key(rc), "at": now_s()})).await;
            }
        }
        if r.is_ok() || !uber(&h).await.is_empty() { release(&h, r.is_ok()).await; } else { publish_switch(&h).await }
    });
    Ok(())
}
/// How long a home on its way back may go without a word that it moves, before it counts as failed.
const BACK_QUIET: std::time::Duration = std::time::Duration::from_secs(600);
/// Follows the home on its way back from `link` until it is here, the machine there says the move failed, or nothing was heard of the move for
/// `quiet`: then it says so, so the row does not say "moving" for ever and the move can be asked for again.
async fn watch_back(hub: &Arc<Hub>, link: &str, me: &str, tick: std::time::Duration, quiet: std::time::Duration) {
    let mut heard = std::time::Instant::now();
    loop {
        tokio::time::sleep(tick).await;
        if !uber(hub).await.is_empty() { set_moving(hub, Value::Null).await; tell(hub, "done", "moved", "this machine").await; return }
        if heard.elapsed() > quiet {
            let why = "the other machine did not say how the move goes; try again";
            let rc = botmove::PreflightReasonCode::TargetAway.as_str();
            set_moving(hub, json!({"to": me, "state": "failed", "why": why, "reason_code": rc, "label_key": botmove::catalog_key(rc), "at": now_s()})).await;
            tell(hub, "failed", "back", why).await;
            return
        }
        if let Ok(st) = far_move(hub, link, "home.state", &json!({})).await {
            let mv = &st["move"];
            hub.home_move.copy.there.store(mv["state"] == "moving" && mv["cancel"] == true, std::sync::atomic::Ordering::SeqCst);
            if mv["state"] != "moving" && mv["state"] != "failed" && hub.home_move.copy.stopped_there.swap(false, std::sync::atomic::Ordering::SeqCst) { set_moving(hub, Value::Null).await; no_move(hub).await; return }
            if mv["state"] == "failed" {
                let rc = mv["reason_code"].as_str().unwrap_or(botmove::PreflightReasonCode::TransferFailed.as_str());
                set_moving(hub, json!({"to": me, "state": "failed", "why": gs(mv, "note"), "reason_code": rc, "label_key": botmove::catalog_key(rc), "at": now_s()})).await;
                tell(hub, "failed", "back", gs(mv, "note")).await;
                return;
            }
            if mv["state"] == "moving" {
                heard = std::time::Instant::now();
                let step = gs(mv, "step");
                let note = gs(mv, "note");
                let done = mv["done"].as_u64().unwrap_or(0) as usize;
                let total = mv["total"].as_u64().unwrap_or(0) as usize;
                if total > 0 {
                    tell_progress(hub, if step.is_empty() { "back" } else { step }, note, done, total, false).await;
                } else if !step.is_empty() {
                    tell(hub, "moving", step, note).await;
                }
            }
        }
    }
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
        hub.home_move.copy.stopped_there.store(false, std::sync::atomic::Ordering::SeqCst); hub.home_move.copy.there.store(false, std::sync::atomic::Ordering::SeqCst);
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
        let (h, l2) = (hub.clone(), l.clone()); tokio::spawn(async move { watch_back(&h, &l2, &me, std::time::Duration::from_secs(2), BACK_QUIET).await });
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
        "stopping" => "Stopping the move",
        "retrying" => "Reconnecting",
        _ => "Moving",
    }
}


/// Extended Settings → Machines Uberbot rows including preflight blocks, away-flap retry status,
/// remote-holder age, inline Reclaim confirmation, and post-reconnect stale-copy demotion status.
#[cfg(test)]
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
    rows_with_fleet(uber, at, mv, offer, preflight_json, reclaim_json, reclaim_confirm, home_away, "", &|_| false)
}

/// Extended Settings → Machines Uberbot rows with live per-machine fleet update state folded
/// directly into capability-blocked preflight rows (downloading / restarting / reconnecting / errors).
/// `unlinked`: whether a link is over, here or there: a copy behind it cannot be stopped from here, and nothing says it will be.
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
    unlinked: &dyn Fn(&str) -> bool,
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
    let holder_unlinked = has_remote_holder && !gs(&at, "link").is_empty() && unlinked(gs(&at, "link"));

    if has_remote_holder {
        let holder_name = gs(&at, "name");
        let age = since_words(at["at"].as_u64().unwrap_or(0), now_s());
        let since_part = if age.is_empty() { String::new() } else { format!(" (active since {age})") };
        let (note, buttons, tone) = if holder_unlinked {
            (
                format!("Runs on {holder_name}, which is no longer linked to this computer. Reclaim Uberbot to run it here again."),
                if moving {
                    vec![]
                } else {
                    vec![json!({"label": "Reclaim here now", "action": "machine-home-reclaim-ask", "value": "reclaim", "on": false})]
                },
                Some("warn"),
            )
        } else if home_away {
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
                &if holder_unlinked { format!("Uberbot will start running on this computer again from your local history. Anything Uberbot did on {holder_name} since the move will not be brought back. {holder_name} is no longer linked, so its old copy cannot be stopped from here: if that machine still runs, turn off its routines there, or they may run twice.") } else { format!(
                    "Uberbot will start running on this computer again from your local history. Anything Uberbot did on {holder_name} since the move will not be brought back. When {holder_name} reconnects, its old copy will be stopped automatically so routines never run twice."
                ) },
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
        let never = rec["cut"] == true && rec["retired_bots"].as_u64().unwrap_or(0) == 0;
        let (label, note, tone, btns) = if demoted && never {
            (
                "Uberbot reclaimed on this computer".to_string(),
                format!("Uberbot is active on this computer. {from_name} had not taken it over, so only this one runs."),
                "ok",
                vec![json!({"label": "Dismiss", "action": "machine-home-reclaim-dismiss", "value": "reclaim", "on": false})],
            )
        } else if demoted {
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
        } else if !gs(&rec, "from_link").is_empty() && unlinked(gs(&rec, "from_link")) {
            (
                "Uberbot reclaimed on this computer".to_string(),
                format!("Uberbot is running on this computer again. {from_name} is no longer linked, so its old copy cannot be stopped from here: if that machine still runs, turn off its routines there, or they may run twice."),
                "warn",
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
                if mv["attempt"].is_null() { format!("Reconnecting{step_part} — paused, will resume automatically.") }
                else { format!("Attempt {attempt} of {max_attempts}{step_part} — paused, will resume automatically.") }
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
        if gs(&mv, "state") == "moving" && mv["cancel"] == true {
            buttons.push(json!({"label": "Cancel", "action": "machine-home-cancel", "value": "cancel", "on": false}));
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
            "home.move.cancel",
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
                "home.move.cancel" => match cancel(hub).await { Ok(v) => reply(v), Err(e) => fail(&e) },
                "home.reclaim" => match reclaim_as(hub, gs(p, "asked")).await { Ok(v) => reply(v), Err(e) => fail(&e) },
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
        if let Ok(v) = serde_json::from_str::<Value>(&h.setting("home.moving").await.unwrap_or_default()) { if !gs(&v, "to").is_empty() { *h.home_move.switch_name.lock().unwrap() = Some(gs(&v, "to").to_string()) } }
        publish_switch(&h).await;
        // a move cut by a restart: what it held goes now (once the agents answer `thread.deliver`)
        for _ in 0..30 { if h.rpc_for("thread.deliver").is_some() && h.rpc_for("turn.start").is_some() { break } tokio::time::sleep(std::time::Duration::from_secs(1)).await; }
        recover(&h).await;
        // a row still saying "Moving to" after a restart cut the move: it says the move did not happen, or nothing once the home is there
        if let Ok(v) = serde_json::from_str::<Value>(&h.setting("home.moving").await.unwrap_or_default()) {
            if let Some(sw) = open_switch(&h).await.filter(|_| gs(&v, "state") == "moving") {
                let rc = botmove::PreflightReasonCode::TransferFailed.as_str();
                set_moving(&h, json!({"to": gs(&v, "to"), "state": "failed", "why": format!("the move was cut short before {} confirmed it: Settings, Machines brings Uberbot back to this computer", gs(&sw, "name")), "reason_code": rc, "label_key": botmove::catalog_key(rc), "at": now_s()})).await;
            } else if gs(&v, "state") == "moving" && h.home_move.moving.lock().unwrap().is_none() {
                let there = !h.setting("home.at").await.unwrap_or_default().is_empty();
                let rc = botmove::PreflightReasonCode::RestartedDuringMove.as_str();
                set_moving(&h, if there { Value::Null } else { json!({"to": gs(&v, "to"), "state": "failed", "why": "this machine restarted during the move; Uberbot stayed on this computer", "reason_code": rc, "label_key": botmove::catalog_key(rc), "at": now_s()}) }).await;
            }
        }
        let me = crate::bots::ring::base(&h).await; if me.starts_with("https://") { crate::push::set_hub_url(&me) }
        // Periodic sweep: keep Ring page fresh while home is elsewhere, and retry any pending
        // post-reclaim demotion if the old holder is connected (handles transient 5xx after WS hello).
        loop {
            homecopy::settle(&h).await;
            { let h = h.clone(); let _ = tokio::task::spawn_blocking(move || homecopy::sweep(&h, now_s())).await; }
            if !h.setting("home.at").await.unwrap_or_default().is_empty() {
                if let Some(b) = crate::bots::api::of(&h) { b.ring_publish().await; }
            } else if !uber(&h).await.is_empty() {
                let rec = reclaim_record(&h).await;
                let from_link = gs(&rec, "from_link").to_string();
                if rec.is_object()
                    && to_tell(&rec, now_s())
                    && super::peerws::connected(&h.cfg.home, &from_link)
                {
                    let _ = reconcile_peer(&h, &from_link).await;
                }
            } else if let Some(sw) = open_switch(&h).await.filter(|v| super::peerws::connected(&h.cfg.home, gs(v, "link"))) { close_switch(&h, gs(&sw, "link")).await; }
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    });
}

#[cfg(test)]
mod tests {

    use super::*;
    #[cfg(unix)]
    #[tokio::test]
    async fn short_write_during_move_refuses_the_message_until_it_is_saved() {
        use crate::store::short_write;
        if !short_write::child() { return }
        let home = crate::plat::tmp::dir("moving-full");
        let hub = Hub::start(crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap();
        hold_for(&hub, "L", &["t"]);
        let file = held_path(&home);
        let before = std::fs::read(&file).unwrap();
        let p = json!({"thread":"t","msg":"keep","text":"save me"});
        let cap = short_write::limit(12);
        let r = intercept(&hub, "t", &p, false).await.unwrap();
        let d = hold_delivery(&hub, "t", &json!({"thread":"t","msg":"other"})).await.unwrap();
        drop(cap);
        assert_eq!(std::fs::read(&file).unwrap(), before);
        assert!(r.is_err() && d.is_err(), "{r:?} {d:?}");
        assert_eq!(held_now(&hub), 0);
        for _ in 0..2 { intercept(&hub, "t", &p, false).await.unwrap().unwrap(); }
        let saved: Moving = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        assert_eq!(saved.held.len(), 1);
        assert_eq!(saved.held[0]["text"], "save me");
    }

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
        assert!(!home.join("mail/x.txt").exists(), "nothing is in its place before the move is finished");
        let r = serve(&hub, "L", "home.file", &json!({"root":"home","rel":"mail/x.txt","off":9,"b64":b64(b"x")})).await; assert_eq!(r["ok"], false, "a piece with nothing before it: {r}");
        homecopy::place(&hub, "L", "", 1).unwrap(); assert_eq!(std::fs::read(home.join("mail/x.txt")).unwrap(), b"abcdef", "the chunk sent again is written once");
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
        m.save().unwrap();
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
        m2.save().unwrap();
        deliver_held(&hub2, m2, false).await;
        assert!(!path2.exists(), "successful delivery removes held file");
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
        // The target keeps the secret in the vault, and the process has one: without the lock this test met one that another test had locked on purpose.
        use crate::settings::vault;
        let _vault = tokio::task::block_in_place(|| vault::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner()));
        std::env::set_var("BACKPLANE_VAULT_KEYRING", "file");
        assert_eq!(vault::open(&b.home)["locked"], false);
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
        let (carry_before, at_before, ops_before) = carry_from_store(&s_before, 0, n_before, "u1", 555).unwrap();
        assert_eq!(s_before.get_many(&at_before.iter().map(|i| *i as usize).collect::<Vec<_>>()).unwrap(), carry(&s_before.all(), 555).lines, "the same lines as the whole log in memory gives");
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
            first_wait_secs: 0,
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

        let (carry_after, at_after, ops_after) = carry_from_store(&s_after, 0, s_after.len(), "u1", 555).unwrap();
        assert_eq!(at_after, at_before);
        assert_eq!(carry_after.bots, carry_before.bots);
        assert_eq!(carry_after.hooks, carry_before.hooks);
        assert_eq!(carry_after.hashes, carry_before.hashes);
        assert_eq!(ops_after, ops_before);
        assert_eq!(providers_and_bytes_from_store(&s_after), (bytes_before, provs_before));
        assert_eq!(hooks_from_store(&s_after), hooks_before);
        assert_eq!(seen_hashes_from_store(&s_after), hashes_before);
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
        // First with logs that B says differ: the move fails, the home stays on A, nothing is switched; pressed again it goes by `home.import`.
        b.hub.home_move.spoil.store(true, Ordering::SeqCst);
        let e = move_to_with(&a.hub, &link_id, false).await.expect_err("logs that differ must not hand the home over");
        assert!(e.contains("not the same as here"), "{e}"); assert_eq!(job(&a.hub)["state"], "failed");
        assert_eq!(bots_a.world_read().await.uber_bot(), "b-bub"); assert!(bots_b.world_read().await.uber_bot().is_empty());
        for key in ["home.at", "home.switching"] { assert!(a.hub.setting(key).await.unwrap_or_default().is_empty(), "{key}") }
        let moved = move_to_with(&a.hub, &link_id, false).await.expect("move A -> B must succeed");
        b.hub.home_move.spoil.store(false, Ordering::SeqCst);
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

        // Phase 4b: the same way back when A had given up waiting for it: the finished move takes A's "failed" away.
        move_to_with(&a.hub, &link_id, false).await.expect("move A -> B again");
        set_moving(&a.hub, json!({"to": "A", "state": "failed", "why": "no word", "at": now_s()})).await;
        tell(&a.hub, "failed", "back", "no word").await;
        let (pc, pb) = a.hub.far_raw_paired(&link_id, "home.pull", &json!({})).await; assert_eq!(pc, 200, "{pb}");
        tokio::time::timeout(Duration::from_secs(15), async { while bots_a.world_read().await.uber_bot().is_empty() || !job(&b.hub).is_null() || !b.hub.setting("home.moving").await.unwrap_or_default().is_empty() { tokio::time::sleep(Duration::from_millis(100)).await } }).await.expect("the home comes back");
        assert!(a.hub.setting("home.moving").await.unwrap_or_default().is_empty(), "the row says nothing of a failed move");
        assert!(job(&a.hub).is_null(), "and the note is gone: {}", job(&a.hub));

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

    /// A home move cut in the middle of the switch.
    mod cut {
    use super::*;
    use crate::api::{Caller, Fut, RpcHandler};
    use crate::net::{farstore::FarStore, farsync::FarSync, peering::tests::{know, link_by_code, node_extra}, peerws};
    use std::{sync::atomic::{AtomicUsize, Ordering}, time::Duration};
    struct CountTurn(Arc<AtomicUsize>);
    impl RpcHandler for CountTurn {
        fn methods(&self) -> &'static [&'static str] { &["turn.start"] }
        fn call<'a>(&'a self, _h: &'a Arc<Hub>, _w: &'a Caller, id: &'a Value, _m: &'a str, _p: &'a Value) -> Fut<'a, Vec<Value>> {
            self.0.fetch_add(1, Ordering::SeqCst); Box::pin(async move { vec![json!({"t":"reply","id":id,"ok":true})] })
        }
    }

    /// What a test does with a call on its way to the other machine.
    enum Act { Pass, Say(u16, &'static str) }
    type Rule = Box<dyn Fn(&str, &Value) -> Act + Send + Sync>;
    /// The first hub's way to the second: as it is, or as a test makes it.
    struct Gate { to: crate::net::rpc::Router, rule: std::sync::Mutex<Option<Rule>>, old: std::sync::atomic::AtomicBool, calls: std::sync::Mutex<Vec<(String, Value)>> }
    struct Gated(Arc<Gate>);
    impl crate::api::FarRouter for Gated {
        fn wants(&self, m: &str, p: &Value) -> bool { self.0.to.wants(m, p) }
        fn call<'a>(&'a self, h: &'a Arc<Hub>, c: u64, id: &'a Value, m: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> { self.0.to.call(h, c, id, m, p) }
        fn machines(&self) -> Vec<(String, String, String)> { self.0.to.machines() }
        fn raw<'a>(&'a self, h: &'a Arc<Hub>, l: &'a str, m: &'a str, p: &'a Value) -> Fut<'a, (u16, String)> { self.0.to.raw(h, l, m, p) }
        fn raw_paired<'a>(&'a self, h: &'a Arc<Hub>, l: &'a str, m: &'a str, p: &'a Value) -> Fut<'a, (u16, String)> {
            Box::pin(async move {
                let g = &self.0;
                if let Some(Act::Say(code, body)) = g.rule.lock().unwrap().as_ref().map(|r| r(m, p)) { return (code, body.to_string()) }
                g.calls.lock().unwrap().push((m.into(), p.clone()));
                // (a receiver of 0.17.3: it knows neither of these requests and does not say `resume`)
                let old = g.old.load(Ordering::SeqCst);
                if old && matches!(m, "home.have" | "home.drop" | "home.cancel") { return (200, json!({"ok": false, "error": "not something this machine does"}).to_string()) }
                let mut q = p.clone(); if old { if let Some(o) = q.as_object_mut() { o.remove("of"); } } // (nor does it read the move's name)
                let (code, body) = g.to.raw_paired(h, l, m, &q).await;
                if old && m == "home.state" { if let Ok(mut v) = serde_json::from_str::<Value>(&body) { if let Some(o) = v.as_object_mut() { o.remove("resume"); o.remove("log"); } return (code, v.to_string()) } }
                (code, body)
            })
        }
        fn on_peer_connected(&self, h: &Arc<Hub>, l: &str) { self.0.to.on_peer_connected(h, l) }
        fn on_peer_disconnected(&self, h: &Arc<Hub>, l: &str) { self.0.to.on_peer_disconnected(h, l) }
    }
    include!("homecopy_moves_tests.rs");

    /// Two hubs that see each other over a real `/far/ws`, the first with an uberbot.
    struct Two { gate: Arc<Gate>, a: crate::net::peering::tests::Node, b: crate::net::peering::tests::Node, link: String, url_b: String, sa: Arc<FarSync>, _sb: Arc<FarSync>, bots_a: Arc<crate::bots::Bots>, bots_b: Arc<crate::bots::Bots>, tasks: Vec<tokio::task::JoinHandle<()>> }
    impl Two {
        async fn new(tag: &str) -> Two {
            let a = node_extra(&format!("{tag}-a"), false, false, None).await;
            let b = node_extra(&format!("{tag}-b"), false, false, None).await;
            know(&a, &b); know(&b, &a);
            let link = link_by_code(&b, &a).await;
            let bots_a = crate::bots::Bots::start_with(a.hub.clone(), Arc::new(DummyInbox)).await;
            let bots_b = crate::bots::Bots::start_with(b.hub.clone(), Arc::new(DummyInbox)).await;
            let (sa, sb) = (FarSync::new(FarStore::open(&a.home).unwrap(), a.p.clone()), FarSync::new(FarStore::open(&b.home).unwrap(), b.p.clone()));
            let gate = Arc::new(Gate { to: crate::net::rpc::Router::with_copy(sa.clone(), false), rule: Default::default(), old: Default::default(), calls: Default::default() }); a.hub.set_far_router(Arc::new(Gated(gate.clone())));
            let mut tasks = vec![];
            for (n, s) in [(&a, &sa), (&b, &sb)] {
                let f = crate::net::feed::Feed::new(); let rx = f.pushes(); f.start(&n.hub).await; let _ = s.feed.set(f);
                let (h, p) = (n.hub.clone(), n.p.clone()); tasks.push(tokio::spawn(async move { crate::net::outbox::run(h, p, crate::net::outbox::Outbox::new(), rx).await; }));
                n.hub.set_far_router(Arc::new(crate::net::rpc::Router::with_copy(s.clone(), false)));
                peerws::start(&n.hub, s.clone());
            }
            let lb = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(); let url_b = format!("http://127.0.0.1:{}", lb.local_addr().unwrap().port());
            let hb = b.hub.clone(); tasks.push(tokio::spawn(async move { while let Ok((s, _)) = lb.accept().await { let h = hb.clone(); tokio::spawn(async move { let _ = crate::wire::serve(h, s).await; }); } }));
            let mut two = Two { gate, a, b, link, url_b, sa, _sb: sb, bots_a, bots_b, tasks };
            two.connect().await;
            // signed in on both, so that the check before a move does not depend on this machine
            let live = json!({"profiles":[{"provider":"claude","state":"connected","label":"Synced"}]}).to_string();
            for n in [&two.a, &two.b] { n.hub.set_info("accounts.live", &live).await; }
            two.a.hub.commit_many(&[
                json!({"$":"ThreadCreated","id":"t-bub","project":"","title":"Bub","env":"local","branch":"","worktree":"","provider":"claude","model":"","at":1}),
                json!({"$":"BotSet","id":"b-bub","name":"Bub","thread":"t-bub","look":8,"persona":"ready","at":1}),
                json!({"$":"BotSet","id":"b-scout","name":"Scout","thread":"t-scout","look":7,"persona":"","at":1}),
                json!({"$":"UberSet","bot":"b-bub","uid":"u-cut","at":1}),
                json!({"$":"MessagePosted","thread":"t-bub","msg":"m1","role":"user","text":"hello bub","at":4}),
            ]).await.unwrap();
            two
        }
        fn up(&self) -> bool { peerws::connected(&self.a.home, &self.link) && peerws::connected(&self.b.home, &self.link) }
        async fn connect(&mut self) {
            let (h, s, l, u) = (self.a.hub.clone(), self.sa.clone(), self.link.clone(), self.url_b.clone());
            self.tasks.push(tokio::spawn(async move { peerws::connect_outbound(h, s, l, u).await; }));
            for _ in 0..200 { if self.up() { return } tokio::time::sleep(Duration::from_millis(25)).await; }
            panic!("the two hubs did not connect");
        }
        fn break_line(&mut self) {
            self.tasks.pop().unwrap().abort();
            for n in [&self.a, &self.b] { peerws::disconnect(&n.home, &self.link); peerws::disconnect_for_test(&n.home, &self.link); }
        }
        async fn ubers(&self) -> (String, String) { (self.bots_a.world_read().await.uber_bot(), self.bots_b.world_read().await.uber_bot()) }
        async fn until(&self, what: &str, want: (&str, &str)) {
            for _ in 0..200 { let u = self.ubers().await; if (u.0.as_str(), u.1.as_str()) == want { return } tokio::time::sleep(Duration::from_millis(50)).await; }
            panic!("{what}: {:?}, wanted {want:?}", self.ubers().await);
        }
        fn note(&self) -> Value { serde_json::from_str(self.a.hub.info_arc()["home.switch"].as_str().unwrap_or("")).unwrap_or(Value::Null) }
    }
    impl Drop for Two { fn drop(&mut self) { for t in &self.tasks { t.abort() } } }

    /// The id of what waits: one of its own for each pair, since the outbox of a test run is one for all and keeps an id once.
    fn waits(two: &Two) -> String { format!("w1-{}", two.link) }
    /// A press for a bot while its home is under way, then the switch cut at `cut`: 1 before the other machine took the home, 2 after it did.
    async fn cut_switch(two: &Two, cut: u8) {
        let hub = &two.a.hub;
        hold_for(hub, &two.link, &["t-bub"]);
        hub.home_move.cut.store(cut, Ordering::SeqCst);
        assert_eq!(move_to_with(hub, &two.link, false).await.unwrap_err(), "cut");
        hub.home_move.cut.store(0, Ordering::SeqCst);
        // the hub ends and starts again: nothing of the move is left in memory
        forget_in_memory(hub); *hub.home_move.state.lock().unwrap() = None;
        recover(hub).await; publish_switch(hub).await;
        assert_eq!(intercept(hub, "t-bub", &json!({"thread":"t-bub","msg":waits(two),"text":"are you there"}), false).await, Some(Ok(())), "kept, not refused");
        assert_eq!(held_now(hub), 1);
        assert_eq!(two.note()["link"], json!(two.link), "Settings is told of the open switch");
        assert!(start(hub, &two.link).await.is_err() && start(hub, "back").await.is_err(), "no other press gets out of it");
    }
    async fn reclaimed(two: &Two, turns: &Arc<AtomicUsize>) {
        reclaim(&two.a.hub).await.expect("the way out");
        assert_eq!(two.ubers().await.0, "b-bub");
        assert!(two.a.hub.setting("home.switching").await.unwrap_or_default().is_empty() && two.note().is_null());
        for _ in 0..100 { if turns.load(Ordering::SeqCst) > 0 { break } tokio::time::sleep(Duration::from_millis(20)).await; }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(turns.load(Ordering::SeqCst), 1, "what waited here goes to the bot, once, without another start");
        assert!(!held_path(&two.a.home).exists());
    }
    async fn demoted(two: &Two) { for _ in 0..200 { if reclaim_record(&two.a.hub).await["demoted"] == true { return } tokio::time::sleep(Duration::from_millis(50)).await; } panic!("the other machine was never told: {}", reclaim_record(&two.a.hub).await) }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_switch_cut_before_the_other_machine_took_the_home_is_reclaimed_here() {
        let two = Two::new("cut-1").await; let turns = Arc::new(AtomicUsize::new(0)); two.a.hub.register_rpc(Arc::new(CountTurn(turns.clone())));
        cut_switch(&two, 1).await;
        assert_eq!(two.ubers().await, (String::new(), String::new()), "no machine runs the bots");
        reclaimed(&two, &turns).await; demoted(&two).await;
        assert_eq!(two.ubers().await, ("b-bub".into(), String::new()));
        // the finish of the cut move, late: it does not make a second home
        let late = serve(&two.b.hub, &two.link, "home.finish", &json!({"revive": [json!({"$":"BotSet","id":"b-bub","name":"Bub","thread":"t-bub","at":9}), json!({"$":"UberSet","bot":"b-bub","uid":"u-cut","at":9})], "leaseTerm": 2, "reclaimEpoch": 0})).await;
        assert_eq!(late["ok"], false, "{late}"); assert_eq!(two.ubers().await.1, "");
        // and the home can move again
        move_to_with(&two.a.hub, &two.link, false).await.expect("a new move after the reclaim");
        two.until("moved", ("", "b-bub")).await;
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn a_switch_cut_after_the_other_machine_took_the_home_leaves_one_home() {
        let two = Two::new("cut-2").await; let turns = Arc::new(AtomicUsize::new(0)); two.a.hub.register_rpc(Arc::new(CountTurn(turns.clone())));
        cut_switch(&two, 2).await;
        assert_eq!(two.ubers().await, (String::new(), "b-bub".into()), "the other machine had finished");
        reclaimed(&two, &turns).await;
        two.until("its copy stops at once, the machines are connected", ("b-bub", "")).await; demoted(&two).await;
        assert!(two.bots_b.world_read().await.bots.values().all(|b| b.deleted), "none of its bots runs on");
        move_to_with(&two.a.hub, &two.link, false).await.expect("a new move after the reclaim");
        two.until("moved", ("", "b-bub")).await;
    }
    /// What an older build says while it starts is not the last word; what it says of bots it really gave up, or never had, is.
    #[test]
    fn a_machine_that_gave_up_no_bots_is_asked_again_until_it_is_sure_and_not_for_ever() {
        let none = json!({"ok": true, "demoted": true, "retired_bots": 0, "retired_routines": 0}); let two = json!({"ok": true, "demoted": true, "retired_bots": 2, "retired_routines": 1});
        let already = json!({"ok": true, "demoted": false, "already_demoted": true}); let old_word = json!({"ok": true});
        let fresh = || json!({"epoch": 1, "from_link": "L", "demoted": false, "dismissed": false});
        assert!(!to_tell(&json!({"epoch": 1, "from_link": "", "demoted": true}), 9999) && !to_tell(&Value::Null, 9999), "it never had them: nothing is asked");
        assert!(to_tell(&fresh(), 100));
        for sure in [&two, &already, &old_word] { let r = told(fresh(), Some(sure), 100); assert!(r["demoted"] == true && !to_tell(&r, 1_000_000), "{sure}: {r}"); }
        let r = told(fresh(), Some(&none), 100); assert!(r["demoted"] == true && !to_tell(&r, 129) && to_tell(&r, 130), "{r}");
        // it finds them now: the person reads it, also when the first word was put away
        let mut away = r.clone(); away["dismissed"] = json!(true);
        let found = told(away.clone(), Some(&two), 130); assert!(found["retired_bots"] == 2 && found["retired_routines"] == 1 && found["dismissed"] == false && !to_tell(&found, 1_000_000), "{found}");
        let had = told(away, Some(&already), 130); assert!(had["dismissed"] == true && !to_tell(&had, 1_000_000), "nothing new to read: {had}");
        // a record of an older build counts as not sure, and there is an end to it, with an answer each time and with none
        for answer in [Some(&none), None] {
            let (mut rec, mut now, mut asked) = (json!({"epoch": 1, "from_link": "L", "demoted": true, "demoted_at": 5, "retired_bots": 0}), 1000, 0);
            while to_tell(&rec, now) { asked += 1; rec = told(rec, answer, now); now += 60; assert!(asked <= 100) }
            assert_eq!(asked, 10);
        }
    }
    /// The state an older build left: this computer noted the other copy as given up, and it runs there. The machines see each other: it ends.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_copy_noted_as_given_up_that_still_runs_ends_when_the_machines_see_each_other() {
        let mut two = Two::new("cut-5").await; let turns = Arc::new(AtomicUsize::new(0)); two.a.hub.register_rpc(Arc::new(CountTurn(turns.clone())));
        cut_switch(&two, 2).await; two.break_line(); reclaimed(&two, &turns).await;
        let (a, b) = (&two.a.hub, &two.b.hub); let epoch = current_reclaim_epoch(a).await;
        let mut rec = reclaim_record(a).await; for (k, v) in [("demoted", json!(true)), ("demoted_at", json!(1)), ("retired_bots", json!(0)), ("retired_routines", json!(0))] { rec[k] = v; }
        a.commit(&json!({"$":"SettingSet","key":RECLAIM_RECORD_KEY,"value":rec.to_string(),"at":now_s()})).await.unwrap();
        b.commit_many(&[json!({"$":"SettingSet","key":RECLAIM_EPOCH_KEY,"value":epoch.to_string(),"at":now_s()}), json!({"$":"SettingSet","key":"home.here","value":"","at":now_s()})]).await.unwrap();
        assert_eq!(two.ubers().await, ("b-bub".into(), "b-bub".into()), "both run");
        two.connect().await;
        two.until("the copy there ends", ("b-bub", "")).await;
        for _ in 0..200 { if reclaim_record(&two.a.hub).await["sure"] == true { break } tokio::time::sleep(Duration::from_millis(25)).await; }
        let rec = reclaim_record(&two.a.hub).await; assert!(rec["sure"] == true && rec["retired_bots"].as_u64() > Some(0), "{rec}");
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn a_home_reclaimed_with_the_line_down_stops_the_other_copy_when_they_see_each_other() {
        let mut two = Two::new("cut-3").await; let turns = Arc::new(AtomicUsize::new(0)); two.a.hub.register_rpc(Arc::new(CountTurn(turns.clone())));
        let there = Arc::new(AtomicUsize::new(0)); two.b.hub.register_rpc(Arc::new(CountTurn(there.clone())));
        cut_switch(&two, 2).await; two.break_line();
        reclaimed(&two, &turns).await;
        assert_eq!(two.ubers().await, ("b-bub".into(), "b-bub".into()), "both run while the line is down, as the question says");
        two.connect().await;
        two.until("the older copy ends by itself", ("b-bub", "")).await; demoted(&two).await;
        // it stays that way, and what waited was said once: here, not there too
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(two.ubers().await, ("b-bub".into(), String::new())); assert!(two.bots_b.world_read().await.bots.values().all(|b| b.deleted), "none of its bots runs on");
        assert_eq!((turns.load(Ordering::SeqCst), there.load(Ordering::SeqCst)), (1, 0)); assert!(sent_on(&two).is_empty(), "nothing is on its way to it");
    }
    /// What this hub's far outbox holds for the other machine: (thread, message).
    fn sent_on(two: &Two) -> Vec<(String, String)> { crate::net::farsend::set_global(crate::net::farsend::Outbox::open(None)).items().into_iter().filter(|h| h.link == two.link).map(|h| (h.thread, h.msg)).collect() }
    async fn closed_as_moved(two: &Two) {
        for _ in 0..200 { if two.note().is_null() && !two.a.hub.setting("home.at").await.unwrap_or_default().is_empty() { break } tokio::time::sleep(Duration::from_millis(50)).await; }
        assert!(two.note().is_null() && two.a.hub.setting("home.switching").await.unwrap_or_default().is_empty(), "the switch is closed"); assert!(two.a.hub.setting("home.at").await.unwrap_or_default().contains(&two.link), "the home is there");
        assert_eq!(two.ubers().await, (String::new(), "b-bub".into()));
    }
    #[tokio::test(flavor = "multi_thread")]
    async fn a_switch_the_other_machine_confirms_late_is_done_and_the_open_question_reclaims_nothing() {
        let mut two = Two::new("cut-4").await; sent_on(&two); let turns = Arc::new(AtomicUsize::new(0)); two.a.hub.register_rpc(Arc::new(CountTurn(turns.clone())));
        cut_switch(&two, 2).await; two.break_line();
        assert!(!close_switch(&two.a.hub, &two.link).await, "away: nothing is known"); assert!(!two.note().is_null());
        // the person has the question open when the machine comes back
        set_reclaim_confirm(&two.a.hub, true).await.unwrap(); two.connect().await; closed_as_moved(&two).await;
        assert_eq!(two.a.hub.info_arc()["home.reclaim.confirm"].as_str().unwrap_or(""), "", "the question is gone");
        let e = reclaim_as(&two.a.hub, SWITCH).await.unwrap_err(); assert!(e.contains("has confirmed the move meanwhile"), "{e}"); closed_as_moved(&two).await;
        for _ in 0..100 { if !sent_on(&two).is_empty() { break } tokio::time::sleep(Duration::from_millis(20)).await; }
        assert_eq!(sent_on(&two), [(crate::net::far::id(&two.link, "t-bub"), waits(&two))], "what waited goes there, once"); assert_eq!(turns.load(Ordering::SeqCst), 0, "and not to the copy here");
        // the ordinary way back is there as after any move
        reclaim(&two.a.hub).await.expect("an ordinary reclaim"); two.until("back here", ("b-bub", "")).await;
    }
    /// The answer and the press at the same moment: one of them wins whole.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_late_confirmation_and_a_reclaim_at_once_leave_one_home() {
        for round in 0..4 {
            let two = Two::new(&format!("cut-5-{round}")).await; sent_on(&two); let turns = Arc::new(AtomicUsize::new(0)); two.a.hub.register_rpc(Arc::new(CountTurn(turns.clone())));
            cut_switch(&two, 2).await; let (h, l) = (two.a.hub.clone(), two.link.clone());
            let (closed, back) = tokio::join!(close_switch(&h, &l), async { tokio::time::sleep(Duration::from_millis(round * 15)).await; reclaim_as(&h, SWITCH).await });
            assert_ne!(closed, back.is_ok(), "{round}: {back:?}"); tokio::time::sleep(Duration::from_millis(500)).await;
            if closed { closed_as_moved(&two).await; assert_eq!((turns.load(Ordering::SeqCst), sent_on(&two).len()), (0, 1), "{round}") }
            else { two.until("reclaimed", ("b-bub", "")).await; assert_eq!((turns.load(Ordering::SeqCst), sent_on(&two).len()), (1, 0), "{round}") }
        }
    }
    /// A routine's mail that was not filed when the home moves: filed once, where the bots run then, under its own id.
    #[tokio::test(flavor = "multi_thread")]
    async fn mail_a_routine_still_owes_is_filed_once_where_the_bots_are() {
        for cut in [false, true] {
            let two = Two::new(&format!("owed-{cut}")).await; let id = format!("m1700000000-123.{}", u8::from(cut)); let key = format!("words.mail.{id}");
            two.a.hub.commit_many(&[json!({"$":"RoutineFired","id":"r","at":4}), json!({"$":"RoutineDone","id":"r","at":4}),
                json!({"$":"SettingSet","key":key,"value":json!({"from":"routine:r","kind":"routine","ref":"r","to":"bot:b-bub","text":"test mail"}).to_string(),"at":4})]).await.unwrap();
            let filed = |n: &crate::net::peering::tests::Node| n.hub.store.range(0, n.hub.store.len()).unwrap().iter().filter(|l| l.contains("\"MailPosted\"") && l.contains(&id)).count();
            let until = async |n: &crate::net::peering::tests::Node| for _ in 0..200 { if filed(n) > 0 && n.hub.setting(&key).await.unwrap_or_default().is_empty() { break } tokio::time::sleep(Duration::from_millis(25)).await; };
            if cut { cut_switch(&two, 1).await; two.bots_a.file_owed().await; assert_eq!((filed(&two.a), two.a.hub.setting(&key).await.unwrap_or_default().is_empty()), (0, false), "a start in between leaves it"); reclaim(&two.a.hub).await.unwrap(); until(&two.a).await; }
            else { move_to_with(&two.a.hub, &two.link, false).await.expect("moved"); until(&two.b).await; release(&two.a.hub, true).await; }
            two.bots_a.file_owed().await; two.bots_b.file_owed().await;
            assert_eq!((filed(&two.a), filed(&two.b)), if cut { (1, 0) } else { (0, 1) }, "{cut}");
            assert_eq!(two.a.hub.setting(&key).await.unwrap_or_default(), "", "owed here no longer");
        }
    }
    /// An ordinary reclaim, the other machine away: what is held or on its way to it is not given to anyone here.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_ordinary_reclaim_delivers_nothing_that_waits_for_a_machine_away() {
        let mut two = Two::new("cut-6").await; sent_on(&two); let turns = Arc::new(AtomicUsize::new(0)); two.a.hub.register_rpc(Arc::new(CountTurn(turns.clone())));
        move_to_with(&two.a.hub, &two.link, false).await.expect("moved"); two.until("moved", ("", "b-bub")).await; two.break_line();
        let far = crate::net::far::id(&two.link, "t-elsewhere"); crate::net::farsend::global().unwrap().hold(&far, &two.link, json!({"thread":"t-elsewhere","msg":"o1","text":"for the machine that is away"}), 1).unwrap();
        hold_for(&two.a.hub, &two.link, &["t-x"]); assert_eq!(intercept(&two.a.hub, "t-x", &json!({"thread":"t-x","msg":"h1","text":"held"}), false).await, Some(Ok(())));
        reclaim(&two.a.hub).await.expect("an ordinary reclaim"); assert_eq!(two.ubers().await.0, "b-bub"); tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!((turns.load(Ordering::SeqCst), held_now(&two.a.hub)), (0, 1)); assert_eq!(sent_on(&two), [(far, "o1".to_string())]);
    }
    #[test] fn an_open_switch_says_what_a_reclaim_does() {
        let sw = json!({"link": "L1", "name": "boat"});
        let r = open_switch_rows(&sw, false); assert_eq!(r.len(), 1); assert_eq!(r[0]["buttons"][0]["action"], "machine-home-reclaim-ask");
        let r = open_switch_rows(&sw, true); assert_eq!((&r[1]["buttons"][0]["action"], &r[1]["buttons"][0]["value"]), (&json!("machine-home-reclaim"), &json!(SWITCH)));
        assert!(gs(&r[1], "note").contains("its copy stops as soon as the two machines are connected"));
    }
    }

    #[tokio::test]
    async fn providers_and_bytes_fast_parity_and_bench() {
        use std::time::Instant;
        let dir = crate::plat::tmp::dir("homemove-prov-bench");
        let hub = Hub::start(
            crate::hub::Cfg { home: dir.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(crate::presenter::Canned { reply: json!({}) }),
        ).await.unwrap();
        let mut batch = Vec::with_capacity(16_000);
        let provs = ["claude", "codex", "grok", "", "opencode"];
        // 10,000 projectless threads (mail runs / bot threads) + 6,000 project threads + deleted thread
        batch.push(json!({"$":"ProjectCreated","id":"p1","title":"P1","root":"/home/user/p1","at":1}));
        for i in 0..10_000usize {
            let prov = provs[i % provs.len()];
            batch.push(json!({"$":"ThreadCreated","id":format!("r_{i:05}"),"project":"","title":"Run","provider":prov,"at":10 + i as u64}));
        }
        batch.push(json!({"$":"ThreadCreated","id":"r_del","project":"","title":"Del","provider":"deleted_only_prov","at":20_000}));
        batch.push(json!({"$":"ThreadDeleted","id":"r_del","at":20_001}));
        batch.push(json!({"$":"ProviderSet","id":"r_00000","provider":"antigravity","model":"m","at":20_002}));
        for i in 0..6_000usize {
            batch.push(json!({"$":"ThreadCreated","id":format!("t_{i:05}"),"project":"p1","title":"T","provider":"project_only_prov","at":30_000 + i as u64}));
        }
        hub.commit_many(&batch).await.unwrap();

        let fast = providers_and_bytes_fast(&hub).await;
        let from_store = providers_and_bytes_from_store(&hub.store);
        assert_eq!(fast, from_store, "providers_and_bytes_fast must match providers_and_bytes_from_store");
        assert_eq!(fast.1, vec!["antigravity", "claude", "codex", "grok", "opencode"]);

        // Incremental cache parity: add new projectless provider, switch provider, delete, move out/into empty project.
        hub.commit_many(&[
            json!({"$":"ThreadCreated","id":"r_incr","project":"","title":"Incr","provider":"muse","at":40_000}),
            json!({"$":"MessagePosted","thread":"t_00001","msg":"m1","role":"user","text":"noise","at":40_001}),
        ]).await.unwrap();
        let fast2 = providers_and_bytes_fast(&hub).await;
        assert_eq!(fast2, providers_and_bytes_from_store(&hub.store));
        assert!(fast2.1.contains(&"muse".to_string()));

        hub.commit_many(&[
            json!({"$":"ProviderSet","id":"r_incr","provider":"pi","model":"m","at":40_002}),
        ]).await.unwrap();
        let fast3 = providers_and_bytes_fast(&hub).await;
        assert_eq!(fast3, providers_and_bytes_from_store(&hub.store));
        assert!(!fast3.1.contains(&"muse".to_string()));
        assert!(fast3.1.contains(&"pi".to_string()));

        hub.commit_many(&[
            json!({"$":"ThreadProjectSet","id":"r_incr","project":"p1","at":40_003}),
        ]).await.unwrap();
        let fast4 = providers_and_bytes_fast(&hub).await;
        assert!(!fast4.1.contains(&"pi".to_string()), "moving thread into a project removes its projectless provider");

        hub.commit_many(&[
            json!({"$":"ThreadProjectSet","id":"r_incr","project":"","at":40_004}),
        ]).await.unwrap();
        let fast5 = providers_and_bytes_fast(&hub).await;
        assert!(fast5.1.contains(&"pi".to_string()), "moving thread back to empty project restores provider via fallback rebuild");

        hub.commit_many(&[
            json!({"$":"ThreadDeleted","id":"r_incr","at":40_005}),
        ]).await.unwrap();
        let fast6 = providers_and_bytes_fast(&hub).await;
        assert_eq!(fast6, providers_and_bytes_from_store(&hub.store));
        assert!(!fast6.1.contains(&"pi".to_string()));

        // Microbenchmark: 16,000 threads (~10,000 projectless)
        let iters = 50usize;
        let t_before = Instant::now();
        for _ in 0..iters {
            let m = hub.model().await;
            let mut v: Vec<String> = m
                .threads
                .values()
                .filter(|t| !t.deleted && t.project.is_empty())
                .map(|t| if t.provider.is_empty() { "claude".to_string() } else { t.provider.clone() })
                .collect();
            v.sort();
            v.dedup();
            std::hint::black_box(v);
        }
        let before_ms = t_before.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        // Warm exact-hit benchmark + incremental-delta benchmark (zero model.read)
        let t_after = Instant::now();
        for _ in 0..iters {
            let res = providers_and_bytes_fast(&hub).await;
            std::hint::black_box(res);
        }
        let after_ms = t_after.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        eprintln!(
            "BENCH homemove::providers_and_bytes_fast (16,000 threads, 10,000 projectless): before={before_ms:.3}ms -> after={after_ms:.4}ms ({:.1}x)",
            before_ms / after_ms.max(0.0001)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

}
