//! A hub that ends while the bots of a room are being woken: the ones that have not heard the post hear it at the next start.
//! A post names whom it wakes and each one's message id (`wakes`); a bot has heard it once a message with that id is in the log. (That a bot was
//! woken, BotWoke, is logged before its message, so it says nothing.) An id is stored once by the agents too, so none hears a post twice.
use super::{mail::funnel::link_from, rpc::{note, now_s, Bots}, waking::Wake};
use crate::store::Store;
use serde_json::Value;
use std::{collections::HashSet, sync::Arc};

/// Only posts of the last minutes before the hub ended
const BEFORE_END: u64 = 600;
/// A hub that was away longer wakes nobody: the talk has gone on, or is over. The post stays in the room.
const AWAY: u64 = 3600;
/// Only this many lines at the log's end are read
const LINES: usize = 20_000;

/// A post and the bots that have not heard it
pub(super) struct Missed { wakes: Vec<Wake>, from: String, hop: u64 }

/// The posts among the lines `..end` that not every bot heard, in the log's order, each with those bots and their message ids; `last`: when the last line was written
fn unheard(store: &Store, end: usize, last: u64) -> Vec<(Value, Vec<(String, String)>)> {
    let mut posts: Vec<(Value, Vec<(String, String)>)> = vec![];
    let _ = store.for_each_chunk(end.saturating_sub(LINES), end, 1000, |_, lines| {
        for l in lines {
            // most lines are neither, and are not parsed; a message can only follow its post
            let post = l.contains("RoomPosted") && l.contains("\"wakes\"");
            if !post && (posts.is_empty() || !(l.contains("MessagePosted") || l.contains("RoomPostDeleted"))) { continue }
            let Ok(e) = serde_json::from_str::<Value>(l) else { continue };
            match e["$"].as_str() {
                Some("RoomPosted") => {
                    if e["at"].as_u64().map_or(true, |at| at + BEFORE_END < last) { continue }
                    let wakes: Vec<_> = e["wakes"].as_array().into_iter().flatten().filter_map(|w| Some((w[0].as_str()?.to_string(), w[1].as_str()?.to_string()))).collect();
                    posts.push((e, wakes));
                }
                Some("MessagePosted") => { if let Some(m) = e["msg"].as_str() { for (_, w) in &mut posts { w.retain(|x| x.1 != m) } } }
                Some("RoomPostDeleted") => posts.retain(|(p, _)| p["id"] != e["id"]),
                _ => {}
            }
        }
        Ok(())
    });
    posts.retain(|(_, w)| !w.is_empty());
    posts
}

impl Bots {
    /// Finds what the last run left, and takes the bots' turns for it. Nobody is woken in safe mode, nor on a copy of a home (its bots hear the post at home).
    pub(super) async fn find_missed(&self) {
        let found = self.hub.found;
        if found.at == 0 || found.at + AWAY < now_s() || crate::copy::on() || crate::guard::safe() { return }
        let store = self.hub.store.clone();
        let posts = tokio::task::spawn_blocking(move || unheard(&store, found.lines, found.at)).await.unwrap_or_default();
        if posts.is_empty() { return }
        let w = self.world_read().await; let mut missed = vec![];
        for (p, bots) in posts {
            let s = |k: &str| p[k].as_str().unwrap_or("");
            let Some(r) = w.room(s("room")).filter(|r| r.live() && !r.paused()) else { continue };
            let mut text = self.delivery(&r.id, s("text"), &p["attachments"]);
            if s("from") == "you" { text.push_str(&crate::agents::refs::delivery_hint(s("text"), &Value::Null)) }
            let text = note(s("from"), &r.id, &r.name, &text);
            let mut seen = HashSet::new();
            let wakes: Vec<Wake> = bots.into_iter().filter(|(b, _)| r.members.contains(b) && seen.insert(b.clone())).filter_map(|(b, msg)| {
                let b = w.bot(&b).filter(|b| !b.deleted)?;
                Some(Wake { bot: b.id.clone(), thread: b.thread.clone(), msg, text: text.clone(), turn: self.waking.turn(&b.thread) })
            }).collect();
            let Some(first) = wakes.first() else { continue };
            missed.push(Missed { from: link_from(&first.msg).to_string(), hop: p["hop"].as_u64().unwrap_or(0), wakes });
        }
        *self.missed.lock().unwrap() = missed;
    }
    #[cfg(test)] pub(super) fn missed_count(&self) -> usize { self.missed.lock().unwrap().iter().map(|m| m.wakes.len()).sum() }
    /// Wakes them; the start does not wait for it
    pub(super) fn wake_missed(self: &Arc<Self>) {
        let missed = std::mem::take(&mut *self.missed.lock().unwrap());
        if missed.is_empty() { return }
        eprintln!("bots: {} message(s) of room posts had not reached their bots when the hub ended: sent now", missed.iter().map(|m| m.wakes.len()).sum::<usize>());
        for m in missed { let b = self.clone(); tokio::spawn(async move { b.wake(m.wakes, &m.from, m.hop, now_s()).await }); }
    }
}
