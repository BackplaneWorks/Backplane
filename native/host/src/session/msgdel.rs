//! Delete one message: `message.delete {thread, msg}` (a thread's, a bot chat's: the person's message or the agent's reply) or `{room, post}` (a room's post).
//!
//! The log is append-only, so a delete is an event of its own: `MessageDeleted {thread, msg, role, at}` or `RoomPostDeleted {room, id, at}`. The message's
//! own line stays where it is; the folds that list messages drop it from what they hold (`Model::settle`: pages, tails, contexts, hand-overs; `Index`:
//! search and find; the bots' `World`: a room's posts, the guards' newest posts), so every reader that goes through them stops seeing it, now and after a
//! restart. Subscribed clients hear `entry.removed` / `room.post.removed` (data/mod.rs) and the desktop's view is drawn again from the model.
//!
//! What it does not do: an agent that has already read the message keeps it in its own session (the provider's transcript is not ours to edit), and a
//! linked machine's mirror is not told (a `<link>~<id>` thread or room is deleted on its own machine).
//!
//! Refused, with a sentence the client shows: a reply still being streamed (it is no message yet), a message of the turn that is running or of one still
//! queued (the agent is reading it: stop the turn or wait), anything that is not the person's or an agent's message (notes, tool rows, asks).
use crate::api::{Caller, Fut, RpcHandler};
use crate::hub::Hub;
use serde_json::{json, Value};
use std::sync::Arc;

pub const STREAMING: &str = "This reply is still being written. Stop the turn or wait for it to finish, then delete it.";
pub const IN_TURN: &str = "This message is part of the turn that is running. Stop the turn or wait for it to finish, then delete it.";
pub const QUEUED: &str = "This message is waiting in the queue. Remove it from the queue instead.";
pub const NO_MESSAGE: &str = "That message is not in this thread (it may already be deleted).";
pub const NOT_A_MESSAGE: &str = "Only your messages and the agents' replies can be deleted.";
pub const ELSEWHERE: &str = "This conversation lives on another machine. Delete the message there.";
pub const NO_POST: &str = "That post is not in this room (it may already be deleted).";

fn now_s() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) }

/// Ids the clients draw that are no logged message: the reply being streamed (`live:…` on data/1, `@live:`/`@working:` on the desktop) and other synthetic rows (`@…`).
fn streaming_id(msg: &str) -> bool { msg.starts_with("live:") && !msg.ends_with(":stopped") || msg.starts_with("@live:") || msg.starts_with("@stream:") || msg.starts_with("@paras:") || msg.starts_with("@working:") }

/// What a delete of `msg` in `thread` would be refused for, or the role of the message it may delete. Pure over the model and the log.
pub fn check(m: &crate::model::Model, store: &crate::store::Store, thread: &str, msg: &str) -> Result<String, &'static str> {
    if thread.contains('~') { return Err(ELSEWHERE) }
    let Some(th) = m.threads.get(thread).filter(|t| !t.deleted) else { return Err("unknown thread") };
    if msg.is_empty() { return Err(NO_MESSAGE) }
    let ents = m.own_ents_snap(thread).read();
    check_ents(th, &ents, store, msg)
}

fn check_ents(th: &crate::model::ThreadMeta, ents: &[crate::model::Ent], store: &crate::store::Store, msg: &str) -> Result<String, &'static str> {
    let lines = crate::model::Model::hydrate_message_lines(store, ents, msg);
    let Some((newest, role)) = lines.last().cloned() else { return Err(if streaming_id(msg) { STREAMING } else { NO_MESSAGE }) };
    if !matches!(role.as_str(), "user" | "assistant") { return Err(NOT_A_MESSAGE) }
    // the turn that is running: its prompt (the person's newest message before the turn began) and everything since. A turn still queued: everything since the last turn's end.
    let running = th.turn == "running";
    if running || th.pending > 0 {
        let from = if running { prompt_line_ents(ents, store, th.turn_seq).unwrap_or(th.turn_seq) } else { th.turn_seq + 1 };
        if newest >= from { return Err(if running { IN_TURN } else { QUEUED }) }
    }
    Ok(role)
}

/// The log line of the person's newest message of `thread` before line `before`: the prompt of the turn that began there.
fn prompt_line_ents(ents: &[crate::model::Ent], store: &crate::store::Store, before: u32) -> Option<u32> {
    ents.iter().rev().filter(|e| e.seq < before).take(64).find(|e| {
        store.get(e.seq as usize - 1).ok().and_then(|l| serde_json::from_str::<Value>(&l).ok()).map_or(false, |v| v["$"] == "MessagePosted" && v["role"] == "user")
    }).map(|e| e.seq)
}

/// Delete a thread's message. Ok once the delete is in the log (durable) and the model no longer lists the message.
pub async fn delete_message(hub: &Arc<Hub>, thread: &str, msg: &str) -> Result<(), String> {
    if thread.contains('~') { return Err(ELSEWHERE.to_string()) }
    if msg.is_empty() { return Err(NO_MESSAGE.to_string()) }
    let (th, snap) = {
        let m = hub.model().await;
        let Some(th) = m.threads.get(thread).filter(|t| !t.deleted).cloned() else { return Err("unknown thread".to_string()) };
        (th, m.own_ents_snap(thread))
    };
    let ents = snap.read();
    let role = check_ents(&th, &ents, &hub.store, msg).map_err(str::to_string)?;
    hub.commit(&json!({"$":"MessageDeleted","thread":thread,"msg":msg,"role":role,"at":now_s()})).await.map_err(|_| "store write failed".to_string())?;
    Ok(())
}

/// Delete a room's post (the person's or a bot's; a guard's own note stays: it says why the room paused).
pub async fn delete_post(hub: &Arc<Hub>, room: &str, post: &str) -> Result<(), String> {
    if room.contains('~') { return Err(ELSEWHERE.into()) }
    if post.is_empty() { return Err(NO_POST.into()) }
    let Some(b) = crate::bots::api::of(hub) else { return Err("unknown room".into()) };
    let lines = { let w = b.world_read().await; if w.room(room).is_none() { return Err("unknown room".into()) } w.room_lines.get(room).cloned().unwrap_or_default() };
    let needle = serde_json::to_string(post).unwrap_or_default();
    let found = lines.iter().rev().find_map(|l| { let raw = hub.store.get(*l - 1).ok()?; if !raw.contains(&needle) { return None }
        let e: Value = serde_json::from_str(&raw).ok()?; (e["$"] == "RoomPosted" && e["id"] == post).then_some(e) });
    let Some(e) = found else { return Err(NO_POST.into()) };
    if e["from"] == "hub" { return Err(NOT_A_MESSAGE.into()) }
    hub.commit(&json!({"$":"RoomPostDeleted","room":room,"id":post,"at":now_s()})).await.map_err(|_| "store write failed".to_string())?;
    Ok(())
}

pub struct MsgDelete;
impl RpcHandler for MsgDelete {
    fn methods(&self) -> &'static [&'static str] { &["message.delete"] }
    fn call<'a>(&'a self, hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, _method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let g = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("");
            let r = if !g("room").is_empty() { delete_post(hub, g("room"), g("post")).await } else { delete_message(hub, g("thread"), g("msg")).await };
            vec![match r { Ok(()) => json!({"t":"reply","id":id,"ok":true,"result":{"deleted":true}}), Err(e) => json!({"t":"reply","id":id,"ok":false,"error":e}) }]
        })
    }
}
