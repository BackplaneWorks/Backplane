//! The log's part of a home move (net/homemove.rs), for a receiver that says `log: 1` in its `home.state`; an older one gets `home.import`.
//!
//! One far request, `home.log`, in three forms, each with the move's own id:
//! - `{move, open: true, fresh}` -> `{count, hash}`: what this hub took of the last such log from that machine and kept (0 and "" with `fresh`,
//!   or when its record no longer fits its log); `{wait: true}` while it still reads its own log for the lines it holds.
//! - `{move, n, z}` -> `{next, count}`: call number n (from 0): whole lines joined by a newline, deflated, in base64. The lines are appended
//!   strictly in the calls' order: one that comes early is held (`EARLY` at most) and not counted in `next`; one that came already is taken once;
//!   a gap stops it. Below `next` everything is on disk.
//! - `{move, end: n, count, hash}` -> `{same, count, hash}`: whether both logs' lines are the same, by count and by hash.
//! `{gone: true}`: this hub knows no such move (it was restarted): the sender opens again and goes on from the last line both have.
//!
//! The hash is a chain over the lines (`botmove::chain_hash`): the sender's as it reads them, the receiver's as its log holds them after the
//! append. The sender keeps at most `WINDOW` calls (deflated) and the receiver `EARLY`: neither ever holds the log.
use super::{botmove, far_move, gs, line_hash, seen_hashes_from_store, tell_progress, PROGRESS_TICK};
use crate::hub::Hub;
use base64::Engine as _;
use serde_json::{json, Value};
use std::{collections::BTreeMap, io::{Read, Write}, path::PathBuf, sync::Arc, time::{Duration, Instant}};

/// What `home.state` says a hub takes.
pub const V: u64 = 1;
/// `BACKPLANE_MOVE_ONE_BY_ONE=1` on either machine: this hub neither offers nor uses `home.log`; a move's log goes by `home.import` as before it.
fn off_by(v: Option<&str>) -> bool { !matches!(v.map(str::trim), None | Some("" | "0")) }
fn off(hub: &Hub) -> bool { *hub.home_move.one_by_one.get_or_init(|| off_by(std::env::var("BACKPLANE_MOVE_ONE_BY_ONE").ok().as_deref())) }
/// Whether this hub takes `home.log` (its `home.state` says so).
pub fn offered(hub: &Hub) -> bool { !off(hub) }
/// Whether this hub sends `home.log` to that machine: not when switched off, nor after it failed there (`failed`).
pub fn usable(hub: &Hub, link: &str) -> bool { !off(hub) && !hub.home_move.log_failed.lock().unwrap_or_else(|e| e.into_inner()).contains(link) }
/// A log that did not go over by `home.log`. Unless that machine was only away, the relay busy or the move cancelled (then the next try goes on where this one stopped), the next moves
/// to it use `home.import` until this hub restarts, so a fault of this way over cannot refuse every press.
pub fn failed(hub: &Hub, link: &str, why: &str) {
    if why.starts_with(super::AWAY) || why.starts_with(super::BUSY) || why == super::homecopy::CANCELLED { return }
    eprintln!("backplane: home move: home.log failed ({why}): the next try sends one call after another");
    hub.home_move.log_failed.lock().unwrap_or_else(|e| e.into_inner()).insert(link.to_string());
}
/// Calls on the way at once (a far connection takes 32 requests at a time, net/peerws.rs).
const WINDOW: usize = 16;
/// Calls a receiver holds before their turn.
const EARLY: u64 = 32;
/// The base64 one call carries: a far request's body is at most 256 KiB, its JSON around it included.
const BODY: usize = 250_000;
/// The lines' bytes one call holds at most, before deflate (one longer line goes alone), and what a receiver unpacks at most.
const RAW: usize = 1 << 20;
const RAW_MAX: u64 = 16 << 20;
/// Lines appended at once: one fsync for the calls that waited for their turn.
const APPEND: usize = 8 << 20;
/// Carried lines read from the store at once.
const STEP: usize = 512;

// ---- the receiver ----

/// The log being taken from another machine: everything before call `next` is in this hub's log.
pub struct Intake { id: String, link: String, from: (u64, String), next: u64, count: u64, hash: String, early: BTreeMap<u64, Vec<String>> }

/// What a late call of a move that was taken back is told.
pub const OVER: &str = "that move is over";
pub fn over_here(hub: &Hub, of: &str) -> bool { !of.is_empty() && hub.home_move.over.lock().unwrap_or_else(|e| e.into_inner()).contains(of) }
/// Nothing of that move is taken from here on.
pub fn end(hub: &Hub, of: &str) { if !of.is_empty() { hub.home_move.over.lock().unwrap_or_else(|e| e.into_inner()).insert(of.to_string()); } }
/// Ends the taking of a move that is taken back: the lines on the way are written first, later ones are refused, and only then `then` runs.
pub async fn close<T>(hub: &Arc<Hub>, link: &str, of: &str, then: impl std::future::Future<Output = T>) -> T {
    let mut i = hub.home_move.intake.lock().await;
    let _one = hub.home_move.taking.lock().await;
    end(hub, of);
    if i.as_ref().is_some_and(|x| x.link == link) { *i = None }
    then.await
}
/// Adds the lines this hub does not hold yet (a move back carries what came from here) to its log, on disk when it returns. Answers how many it
/// took and all of them as the log holds them (one that it gives back otherwise than it came: that, and "" each time it comes again, so the
/// chain never says "the same" for it). When the write fails none counts as held, so a later try takes them.
pub async fn take(hub: &Arc<Hub>, lines: Vec<String>, of: &str) -> Result<(usize, Vec<String>), String> {
    let _one = hub.home_move.taking.lock().await; // (a call sent again while the first is still being written waits for it)
    if over_here(hub, of) { return Err(OVER.into()) }
    let h = hub.clone();
    let (lines, fresh) = tokio::task::spawn_blocking(move || {
        let mut g = h.home_move.seen.lock().unwrap_or_else(|e| e.into_inner());
        let seen = g.get_or_insert_with(|| seen_hashes_from_store(&h.store));
        let fresh: Vec<bool> = lines.iter().map(|l| seen.insert(line_hash(l))).collect();
        (lines, fresh)
    }).await.map_err(|_| "this hub's log could not be read".to_string())?;
    let new: Vec<String> = lines.iter().zip(&fresh).filter(|(_, f)| **f).map(|(l, _)| l.clone()).collect();
    let n = new.len();
    if n == 0 { let altered = hub.home_move.altered.lock().unwrap_or_else(|e| e.into_inner()); return Ok((0, lines.into_iter().map(|l| if !altered.is_empty() && altered.contains(&line_hash(&l)) { String::new() } else { l }).collect())) }
    let parsed: Vec<Value> = new.iter().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let hashes: Vec<_> = new.iter().map(|l| line_hash(l)).collect();
    match hub.import_lines(new).await {
        Ok(end) => {
            crate::statehost::fold_quiet(hub, end - n as u64 + 1, parsed);
            let store = hub.store.clone();
            let mut kept = tokio::task::spawn_blocking(move || store.range(end as usize - n, end as usize)).await.ok().and_then(Result::ok).filter(|k| k.len() == n)
                .ok_or("the lines just written could not be read back")?.into_iter();
            let mut altered = hub.home_move.altered.lock().unwrap_or_else(|e| e.into_inner());
            Ok((n, lines.into_iter().zip(fresh).map(|(l, f)| {
                if !f { return if !altered.is_empty() && altered.contains(&line_hash(&l)) { String::new() } else { l } }
                let k = kept.next().unwrap_or_default(); if k != l { altered.insert(line_hash(&l)); } k
            }).collect()))
        }
        Err(e) => {
            if let Some(seen) = hub.home_move.seen.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { for x in &hashes { seen.remove(x); } }
            Err(format!("{e:#}"))
        }
    }
}
/// The record of what came from a machine: `{link, count, hash, len, last}`; `len` and `last` (the log's length and its last line's hash then) say
/// whether it still speaks of this log.
fn record(hub: &Hub) -> PathBuf { hub.cfg.home.join("home-move-in.json") }
fn hex_of(l: &str) -> String { hex::encode(line_hash(l)) }
fn keep(hub: &Hub, i: &Intake) {
    let len = hub.store.len(); let last = if len == 0 { String::new() } else { hub.store.get(len - 1).map(|l| hex_of(&l)).unwrap_or_default() };
    let (p, tmp) = (record(hub), hub.cfg.home.join("home-move-in.json.tmp"));
    // written after the lines are on disk; lost or old, the lines come again and are taken once
    let _ = std::fs::write(&tmp, json!({"link": i.link, "count": i.count, "hash": i.hash, "len": len, "last": last}).to_string()).and_then(|_| std::fs::rename(&tmp, &p));
}
fn kept(hub: &Hub, link: &str) -> (u64, String) {
    let v: Value = std::fs::read(record(hub)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
    let len = v["len"].as_u64().unwrap_or(0) as usize;
    let fits = gs(&v, "link") == link && len > 0 && len <= hub.store.len() && hub.store.get(len - 1).is_ok_and(|l| hex_of(&l) == gs(&v, "last"));
    if fits { (v["count"].as_u64().unwrap_or(0), gs(&v, "hash").to_string()) } else { (0, String::new()) }
}
/// The move is over: nothing of it is held.
pub async fn done(hub: &Arc<Hub>) { *hub.home_move.intake.lock().await = None; hub.home_move.altered.lock().unwrap_or_else(|e| e.into_inner()).clear(); let _ = std::fs::remove_file(record(hub)); }

fn unpack(z: &str) -> Result<Vec<String>, String> {
    let b = base64::engine::general_purpose::STANDARD.decode(z).map_err(|_| "not base64")?;
    let mut t = String::new();
    let n = flate2::read::DeflateDecoder::new(&b[..]).take(RAW_MAX + 1).read_to_string(&mut t).map_err(|_| "the call could not be unpacked")?;
    if n as u64 > RAW_MAX { return Err("the call unpacks to more than 16 MB".into()) }
    let lines: Vec<String> = t.split('\n').map(str::to_string).collect();
    if lines.iter().any(|l| serde_json::from_str::<serde::de::IgnoredAny>(l).is_err()) { return Err("a line that is not one JSON event".into()) }
    Ok(lines)
}
/// Whether this hub knows which lines it holds; when it does not, it starts reading its log for them.
async fn ready(hub: &Arc<Hub>) -> bool {
    let known = || hub.home_move.seen.try_lock().map(|g| g.is_some()).unwrap_or(false);
    if known() { return true }
    let h = hub.clone();
    let mut t = tokio::task::spawn_blocking(move || { h.home_move.seen.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| seen_hashes_from_store(&h.store)); });
    tokio::time::timeout(Duration::from_secs(8), &mut t).await.is_ok()
}
pub async fn serve(hub: &Arc<Hub>, link: &str, p: &Value) -> Value {
    // on a task of its own: a connection cut while the lines are written stops nothing half way
    let (h, l, p) = (hub.clone(), link.to_string(), p.clone());
    match tokio::spawn(async move { serve_in(&h, &l, &p).await }).await { Ok(Ok(v)) => { let mut v = v; v["ok"] = json!(true); v } Ok(Err(e)) => json!({"ok": false, "error": e}), Err(_) => json!({"ok": false, "error": "the lines could not be taken"}) }
}
async fn serve_in(hub: &Arc<Hub>, link: &str, p: &Value) -> Result<Value, String> {
    if !offered(hub) { return Err("this machine takes a log one call after another (BACKPLANE_MOVE_ONE_BY_ONE)".into()) }
    let id = gs(p, "move"); if id.is_empty() { return Err("no move named".into()) }
    if over_here(hub, gs(p, "of")) { return Err(OVER.into()) }
    if p["open"] == true {
        if !ready(hub).await { return Ok(json!({"wait": true})) }
        let mut g = hub.home_move.intake.lock().await;
        // asked again (its answer was lost, or it comes late): the same answer, and what came since stays
        if let Some(i) = g.as_ref().filter(|i| i.id == id && i.link == link) { return Ok(json!({"count": i.from.0, "hash": i.from.1})) }
        let (count, hash) = if p["fresh"] == true { (0, String::new()) } else { kept(hub, link) };
        *g = Some(Intake { id: id.into(), link: link.into(), from: (count, hash.clone()), next: 0, count, hash: hash.clone(), early: BTreeMap::new() });
        return Ok(json!({"count": count, "hash": hash}))
    }
    let end = p["end"].as_u64();
    let call = match (end, p["n"].as_u64()) { (Some(_), _) => None, (None, Some(n)) => { let z = gs(p, "z").to_string(); Some((n, tokio::task::spawn_blocking(move || unpack(&z)).await.map_err(|_| "the call could not be unpacked")??)) } _ => return Err("no call number".into()) };
    let mut g = hub.home_move.intake.lock().await;
    let Some(i) = g.as_mut().filter(|i| i.id == id && i.link == link) else { return Ok(json!({"gone": true})) };
    #[cfg(test)] if end.is_some() && hub.home_move.spoil.load(std::sync::atomic::Ordering::SeqCst) { i.hash = "spoilt".into() }
    if let Some(end) = end { return Ok(json!({"same": i.next == end && i.count == p["count"].as_u64().unwrap_or(0) && i.hash == gs(p, "hash"), "next": i.next, "count": i.count, "hash": i.hash})) }
    if let Some((n, lines)) = call { if n >= i.next && n < i.next + EARLY { i.early.insert(n, lines); } }
    while i.early.contains_key(&i.next) {
        let (mut to, mut lines, mut size) = (i.next, Vec::<String>::new(), 0usize);
        while size < APPEND { let Some(l) = i.early.remove(&to) else { break }; size += l.iter().map(|x| x.len() + 1).sum::<usize>(); lines.extend(l); to += 1 }
        let n = lines.len() as u64;
        // (a write that failed: the calls are gone from here and not counted, so the sender's next try brings them again)
        let (_, held) = take(hub, lines, gs(p, "of")).await?;
        for l in &held { i.hash = botmove::chain_hash(&i.hash, l) }
        i.next = to; i.count += n; keep(hub, i);
    }
    Ok(json!({"next": i.next, "count": i.count}))
}

// ---- the sender ----

/// The lines a move carries, in order: by their places in this hub's log, or as they are.
pub enum Lines { At(crate::store::Store, Vec<u32>), Are(Vec<String>) }
impl Lines {
    pub fn len(&self) -> usize { match self { Lines::At(_, v) => v.len(), Lines::Are(v) => v.len() } }
    /// Some of the lines from `a` on (`STEP` at most); none at the end.
    pub fn from(&self, a: usize) -> Result<Vec<String>, String> {
        let b = (a + STEP).min(self.len()); if a >= b { return Ok(vec![]) }
        match self { Lines::At(s, v) => s.get_many(&v[a..b].iter().map(|x| *x as usize).collect::<Vec<_>>()).map_err(|e| format!("{e:#}")), Lines::Are(v) => Ok(v[a..b].to_vec()) }
    }
    /// The chain over the first `n` lines.
    fn hash_to(&self, n: usize) -> Result<String, String> {
        let (mut h, mut a) = (String::new(), 0);
        while a < n { let ls = self.from(a)?; if ls.is_empty() { return Err("the log is shorter than it was".into()) } for l in ls.iter().take(n - a) { h = botmove::chain_hash(&h, l) } a += ls.len() }
        Ok(h)
    }
}
enum Made { Call { z: String, upto: usize }, End { hash: String } }
fn pack(lines: &[String]) -> String {
    let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
    for (i, l) in lines.iter().enumerate() { if i > 0 { let _ = e.write_all(b"\n"); } let _ = e.write_all(l.as_bytes()); }
    base64::engine::general_purpose::STANDARD.encode(e.finish().unwrap_or_default())
}
/// Reads the lines from `at` on into calls as full as they may be (what fits is learned from the call before), as fast as they are taken.
fn make(src: &Lines, mut at: usize, mut hash: String, out: &tokio::sync::mpsc::Sender<Result<Made, String>>) -> Result<(), String> {
    let (mut have, mut read, mut aim) = (std::collections::VecDeque::<String>::new(), at, RAW / 2);
    loop {
        let (mut n, mut size) = (0, 0);
        loop {
            if n == have.len() { let more = src.from(read)?; if more.is_empty() { break } read += more.len(); have.extend(more); }
            let l = have[n].len() + 1; if n > 0 && size + l > aim { break }
            size += l; n += 1;
        }
        if n == 0 { let _ = out.blocking_send(Ok(Made::End { hash })); return Ok(()) }
        have.make_contiguous();
        let z = loop { let z = pack(&have.as_slices().0[..n]); if z.len() <= BODY || n == 1 { break z } n = (n * BODY / z.len() * 9 / 10).clamp(1, n - 1); aim = (aim * 9 / 10).max(BODY / 2) };
        if z.len() < BODY * 8 / 10 { aim = (aim * 5 / 4).min(RAW) }
        for l in have.drain(..n) { hash = botmove::chain_hash(&hash, &l) }
        at += n;
        if out.blocking_send(Ok(Made::Call { z, upto: at })).is_err() { return Ok(()) }
    }
}
/// Ends a sending that failed: first the calls on the way end, so none of them arrives after the bots it made there were switched off again.
async fn over(set: &mut tokio::task::JoinSet<Result<Value, String>>, e: String) -> Result<usize, String> {
    let _ = tokio::time::timeout(Duration::from_secs(25), async { while set.join_next().await.is_some() {} }).await;
    Err(e)
}
/// Sends the lines to a receiver that takes `home.log`, `WINDOW` calls on the way, and answers how many there were once both sides hold the same
/// ones by count and hash. It goes on from the last line both have: after calls that got no answer, after the receiver was restarted, and (not
/// `fresh`) after a move that stopped half way. `progress` is `(events before these, all events)`.
pub async fn send(hub: &Arc<Hub>, link: &str, src: Arc<Lines>, fresh: bool, progress: Option<(usize, usize)>) -> Result<usize, String> {
    let total = src.len(); let mut fresh = fresh; let mut last_tick = Instant::now();
    for _ in 0..10 {
        let new_id = || { use aes_gcm::aead::rand_core::RngCore; let mut b = [0u8; 12]; aes_gcm::aead::OsRng.fill_bytes(&mut b); hex::encode(b) };
        let (id, from, hash) = loop {
            let id = new_id();
            let t0 = Instant::now();
            let v = loop {
                let v = far_move(hub, link, "home.log", &json!({"move": id, "open": true, "fresh": fresh})).await?;
                if v["wait"] != true { break v }
                if t0.elapsed() > Duration::from_secs(1800) { return Err("the other machine was still reading its own log after half an hour".into()) }
                tokio::time::sleep(Duration::from_secs(1)).await;
            };
            let (n, h) = (v["count"].as_u64().unwrap_or(0) as usize, gs(&v, "hash").to_string());
            if n == 0 { break (id, 0, String::new()) }
            let s = src.clone();
            if n <= total && tokio::task::spawn_blocking(move || s.hash_to(n)).await.map_err(|_| "the log could not be read".to_string())?? == h { eprintln!("backplane: home move: going on after {n} of {total} events"); break (id, n, h) }
            fresh = true; // it holds another log's beginning
        };
        fresh = false;
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let s = src.clone(); tokio::task::spawn_blocking(move || if let Err(e) = make(&s, from, hash, &tx) { let _ = tx.blocking_send(Err(e)); });
        let mut set: tokio::task::JoinSet<Result<Value, String>> = tokio::task::JoinSet::new();
        // sent and not yet known to be on the receiver's disk: the call, and how many lines there are with it
        let mut out: BTreeMap<u64, (Arc<Value>, usize)> = BTreeMap::new();
        let (mut n, mut next, mut end, mut stuck, mut gone) = (0u64, 0u64, None::<String>, 0, false);
        let go = |set: &mut tokio::task::JoinSet<Result<Value, String>>, p: Arc<Value>| { let (h, l) = (hub.clone(), link.to_string()); set.spawn(async move { far_move(&h, &l, "home.log", &p).await }); };
        while !gone && !(end.is_some() && out.is_empty()) {
            if set.is_empty() && out.len() >= WINDOW || set.is_empty() && end.is_some() {
                // all answered and some not on disk there: it lost calls it held (or a gap): those again
                stuck += 1; if stuck > 5 { return over(&mut set, "the other machine did not take the log in order".into()).await }
                for (p, _) in out.values() { go(&mut set, p.clone()) }
            }
            tokio::select! {
                // (an answer may speak for calls whose own answers are still to come: those count as on the way too)
                m = rx.recv(), if end.is_none() && out.len() < WINDOW && set.len() < WINDOW => match m {
                    Some(Ok(Made::Call { z, upto })) => { let p = Arc::new(json!({"move": id, "n": n, "z": z})); out.insert(n, (p.clone(), upto)); n += 1; go(&mut set, p) }
                    Some(Ok(Made::End { hash })) => end = Some(hash),
                    Some(Err(e)) => { return over(&mut set, e).await }
                    None => { return over(&mut set, "the log could not be read".into()).await }
                },
                Some(r) = set.join_next(), if !set.is_empty() => {
                    let v = match r { Ok(Ok(v)) => v, Ok(Err(e)) => { return over(&mut set, e).await } Err(e) => { return over(&mut set, format!("home.log: {e}")).await } };
                    if v["gone"] == true { gone = true; continue }
                    let k = v["next"].as_u64().unwrap_or(0);
                    if k > next {
                        stuck = 0; let mut upto = 0;
                        while out.first_key_value().is_some_and(|(x, _)| *x < k) { if let Some((_, (_, u))) = out.pop_first() { upto = u } }
                        next = k;
                        if let Some((base, all)) = progress { let done = (base + upto).min(all); if done == all || last_tick.elapsed() >= PROGRESS_TICK { last_tick = Instant::now(); tell_progress(hub, "log", &format!("{done} / {all} events"), done, all, done == all).await } }
                    }
                }
            }
        }
        set.abort_all();
        if gone { eprintln!("backplane: home move: the other machine was restarted: opening again"); continue }
        let hash = end.unwrap_or_default();
        let v = far_move(hub, link, "home.log", &json!({"move": id, "end": n, "count": total, "hash": hash})).await?;
        if v["gone"] == true { continue }
        if v["same"] != true { return Err(format!("the history there is not the same as here ({} of {total} events arrived): nothing was handed over", v["count"])) }
        eprintln!("backplane: home move: the log is the same on both machines: {total} events, {hash}");
        return Ok(total)
    }
    Err("the other machine was restarted again and again".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{FarRouter, Fut};
    use std::sync::{atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst}, Mutex};

    async fn hub_at(home: &std::path::Path) -> Arc<Hub> {
        Hub::start(crate::hub::Cfg { home: home.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() }, Arc::new(crate::presenter::Canned { reply: json!({}) })).await.unwrap()
    }
    fn ev(i: usize, pad: usize) -> String { json!({"$":"MessagePosted","thread":"tb","msg":format!("m{i}"),"role":"user","text":format!("nr {i} \u{e4}\u{1f600} \"q\"\\ {}", (0..pad).map(|k| hex_of(&format!("{i}.{k}"))).collect::<String>()),"at":i}).to_string() }
    fn mine(h: &Hub) -> Vec<String> { h.store.all().into_iter().filter(|l| l.contains("\"MessagePosted\"")).collect() }
    fn chain(ls: &[String]) -> String { ls.iter().fold(String::new(), |h, l| botmove::chain_hash(&h, l)) }

    #[tokio::test(flavor = "multi_thread")] async fn the_receiver_appends_in_the_calls_order_once_and_stops_at_a_gap() {
        let home = crate::plat::tmp::dir("hl-order"); let hub = hub_at(&home).await;
        let ls: Vec<String> = (0..10).map(|i| ev(i, 1)).collect(); let call = |n: usize| json!({"move":"m1","n":n,"z":pack(&ls[n * 2..n * 2 + 2])});
        assert_eq!(serve(&hub, "L", &call(0)).await["gone"], true, "a move it was not told of");
        let o = serve(&hub, "L", &json!({"move":"m1","open":true})).await; assert_eq!((&o["ok"], &o["count"]), (&json!(true), &json!(0)), "{o}");
        // 1 and 2 before 0: held, not counted; nothing in the log
        for n in [2, 1] { assert_eq!(serve(&hub, "L", &call(n)).await["next"], 0) } assert!(mine(&hub).is_empty());
        assert_eq!(serve(&hub, "L", &json!({"move":"m1","n":EARLY,"z":pack(&ls[..1])})).await["next"], 0, "too far ahead is not even held");
        let r = serve(&hub, "L", &call(0)).await; assert_eq!((&r["next"], &r["count"]), (&json!(3), &json!(6)), "{r}"); assert_eq!(mine(&hub), ls[..6]);
        for n in [0, 1, 2] { assert_eq!(serve(&hub, "L", &call(n)).await["next"], 3) } assert_eq!(mine(&hub), ls[..6], "a call that comes twice is taken once");
        assert_eq!(serve(&hub, "L", &json!({"move":"m1","open":true})).await["count"], 0, "an open that comes late says what the first said"); assert_eq!(serve(&hub, "L", &call(0)).await["next"], 3, "and resets nothing");
        assert_eq!(serve(&hub, "L", &call(4)).await["next"], 3, "3 is missing"); assert_eq!(mine(&hub).len(), 6);
        // the end is only the same when all of it is there
        let end = |n: u64, c: u64, h: &str| json!({"move":"m1","end":n,"count":c,"hash":h});
        assert_eq!(serve(&hub, "L", &end(5, 10, &chain(&ls))).await["same"], false);
        for bad in [json!({"move":"m1","n":3,"z":"%%"}), json!({"move":"m1","n":3,"z":pack(&["{\"a\":1".to_string()])}), json!({"move":"m1"}), json!({"n":3})] { assert_eq!(serve(&hub, "L", &bad).await["ok"], false, "{bad}") }
        assert_eq!(serve(&hub, "other", &call(3)).await["gone"], true, "another machine has no part in it");
        assert_eq!(serve(&hub, "L", &call(3)).await["next"], 5); assert_eq!(mine(&hub), ls);
        assert_eq!(serve(&hub, "L", &end(5, 10, &chain(&ls))).await["same"], true);
        for (n, c, h) in [(5, 10, chain(&ls[1..])), (5, 9, chain(&ls)), (4, 10, chain(&ls))] { assert_eq!(serve(&hub, "L", &end(n, c, &h)).await["same"], false) }
    }

    /// Another hub in this process behind a bad connection: calls that never arrive, answers that never come back, any order, and restarts of the hub.
    struct Bad { to: Mutex<Arc<Hub>>, calls: AtomicUsize, at_once: AtomicUsize, most: AtomicUsize, biggest: AtomicUsize, lost: AtomicUsize, every: usize, restart_at: Vec<usize>, spoil: bool,
        /// Nobody is answered until `WINDOW` calls of the log are on the way at once: a sender that waits for an answer first never gets there. `late`: given up after `STUCK`.
        hold: bool, held: Mutex<Option<Instant>>, late: AtomicBool }
    /// Only a fault waits this long, however slow the box.
    const STUCK: Duration = Duration::from_secs(60);
    impl Bad { fn to(h: &Arc<Hub>, every: usize, restart_at: Vec<usize>) -> Arc<Bad> { Arc::new(Bad { to: Mutex::new(h.clone()), calls: 0.into(), at_once: 0.into(), most: 0.into(), biggest: 0.into(), lost: 0.into(), every, restart_at, spoil: false, hold: false, held: Mutex::new(None), late: false.into() }) } }
    struct Route(Arc<Bad>);
    /// One call on the way, until it is answered or its sender drops it (`send` drops those left when the other hub was restarted).
    struct OnWay<'a>(&'a AtomicUsize);
    impl Drop for OnWay<'_> { fn drop(&mut self) { self.0.fetch_sub(1, SeqCst); } }
    impl FarRouter for Route {
        fn wants(&self, _: &str, _: &Value) -> bool { false }
        fn call<'a>(&'a self, _: &'a Arc<Hub>, _: u64, _: &'a Value, _: &'a str, _: &'a Value) -> Fut<'a, Vec<Value>> { Box::pin(async { vec![] }) }
        fn raw<'a>(&'a self, _: &'a Arc<Hub>, _: &'a str, m: &'a str, p: &'a Value) -> Fut<'a, (u16, String)> {
            Box::pin(async move {
                let b = &self.0; let k = b.calls.fetch_add(1, SeqCst) + 1; b.biggest.fetch_max(json!({"id":0,"m":m,"p":p}).to_string().len(), SeqCst);
                b.most.fetch_max(b.at_once.fetch_add(1, SeqCst) + 1, SeqCst); let _way = OnWay(&b.at_once);
                if b.hold && p["n"].is_u64() {
                    let from = *b.held.lock().unwrap().get_or_insert_with(Instant::now);
                    while b.most.load(SeqCst) < WINDOW && !b.late.load(SeqCst) { if from.elapsed() > STUCK { b.late.store(true, SeqCst) } tokio::time::sleep(Duration::from_millis(5)).await }
                }
                tokio::time::sleep(Duration::from_millis((k as u64 * 7) % 23)).await; // any order
                // restarted: what it held in memory is gone, its files are as they were
                if b.restart_at.contains(&k) { let h = b.to.lock().unwrap().clone(); *h.home_move.intake.lock().await = None; *h.home_move.seen.lock().unwrap() = None; }
                let hub = b.to.lock().unwrap().clone(); let bad = b.every > 0 && k % b.every == 0; if bad { b.lost.fetch_add(1, SeqCst); }
                if bad && k % (2 * b.every) == 0 { (0, String::new()) } else { let mut p = p.clone(); if b.spoil && p["end"].is_u64() { p["hash"] = json!("x") } let v = super::super::serve(&hub, "L", m, &p).await; if bad { (0, String::new()) } else { (200, v.to_string()) } }
            })
        }
    }
    async fn sender(tag: &str, ls: &[String]) -> (crate::plat::tmp::TempDir, Arc<Hub>, Arc<Lines>) {
        let home = crate::plat::tmp::dir(tag); std::fs::write(home.join("events.jsonl"), ls.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        let hub = hub_at(&home).await; let at = Lines::At(hub.store.clone(), (0..ls.len() as u32).collect()); (home, hub, Arc::new(at))
    }

    #[tokio::test(flavor = "multi_thread")] async fn a_log_arrives_whole_over_a_bad_connection_and_both_sides_agree() {
        let ls: Vec<String> = (0..6000).map(|i| ev(i, 40)).collect(); let (_a, a, src) = sender("hl-bad-a", &ls).await; let bh = crate::plat::tmp::dir("hl-bad-b"); let b = hub_at(&bh).await;
        let mut bad = Arc::try_unwrap(Bad::to(&b, 5, vec![6, 14, 21])).ok().unwrap(); bad.hold = true; let bad = Arc::new(bad); a.set_far_router(Arc::new(Route(bad.clone())));
        assert_eq!(send(&a, "B", src, false, None).await, Ok(ls.len()));
        assert_eq!(mine(&b), ls, "every line, in order, once, byte for byte"); assert!(bad.lost.load(SeqCst) >= 5, "calls and answers were lost");
        assert!(!bad.late.load(SeqCst), "it waits for an answer before it sends the next ones: {} on the way", bad.most.load(SeqCst));
        assert!(bad.most.load(SeqCst) > 4 && bad.most.load(SeqCst) <= WINDOW, "several on the way, {}", bad.most.load(SeqCst)); assert!(bad.biggest.load(SeqCst) <= 256 << 10, "a far request's size: {}", bad.biggest.load(SeqCst));
    }
    #[tokio::test(flavor = "multi_thread")] async fn full_calls_carry_far_fewer_requests_than_lines_one_call_at_a_time() {
        let ls: Vec<String> = (0..4000).map(|i| ev(i, 24)).collect(); let raw: usize = ls.iter().map(String::len).sum(); let (_a, a, src) = sender("hl-few-a", &ls).await; let bh = crate::plat::tmp::dir("hl-few-b"); let b = hub_at(&bh).await;
        let good = Bad::to(&b, 0, vec![]); a.set_far_router(Arc::new(Route(good.clone()))); send(&a, "B", src, false, None).await.unwrap();
        let old = raw / super::super::CHUNK; assert!(good.calls.load(SeqCst) - 2 <= old * 2 / 3, "{} calls for {raw} bytes; {old} before", good.calls.load(SeqCst));
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_move_tried_again_goes_on_from_the_last_line_both_have() {
        let ls: Vec<String> = (0..3000).map(|i| ev(i, 12)).collect(); let (_a, a, src) = sender("hl-again-a", &ls).await; let bh = crate::plat::tmp::dir("hl-again-b"); let b = hub_at(&bh).await;
        serve(&b, "L", &json!({"move":"x","open":true})).await; for n in 0..4 { assert_eq!(serve(&b, "L", &json!({"move":"x","n":n,"z":pack(&ls[n * 500..(n + 1) * 500])})).await["next"], n + 1) }
        *b.home_move.intake.lock().await = None; *b.home_move.seen.lock().unwrap() = None;
        let good = Bad::to(&b, 0, vec![]); a.set_far_router(Arc::new(Route(good.clone())));
        assert_eq!(kept(&b, "L"), (2000, chain(&ls[..2000]))); assert_eq!(kept(&b, "M").0, 0, "another machine's log");
        let before = good.calls.load(SeqCst); assert_eq!(send(&a, "B", src.clone(), false, None).await, Ok(3000)); let went = good.calls.load(SeqCst) - before; assert_eq!(mine(&b), ls);
        // from the start (the same lines again): taken once, and more calls
        done(&b).await; send(&a, "B", src, false, None).await.unwrap(); assert!(good.calls.load(SeqCst) - before - went > went, "only the rest went"); assert_eq!(mine(&b), ls);
        // a record that no longer fits the log is not believed
        std::fs::write(record(&b), json!({"link":"L","count":2000,"hash":"h","len":999_999,"last":"x"}).to_string()).unwrap(); assert_eq!(kept(&b, "L").0, 0);
        // nor one of another log's beginning: it starts over
        let len = b.store.len(); std::fs::write(record(&b), json!({"link":"L","count":2,"hash":"not these","len":len,"last":hex_of(&b.store.get(len - 1).unwrap())}).to_string()).unwrap(); assert_eq!(kept(&b, "L").0, 2);
        let (_c, c, two) = sender("hl-again-c", &ls[..2000]).await; c.set_far_router(Arc::new(Route(good))); assert_eq!(send(&c, "B", two, false, None).await, Ok(2000)); assert_eq!(mine(&b), ls);
    }
    #[tokio::test(flavor = "multi_thread")] async fn logs_that_differ_hand_nothing_over() {
        let ls: Vec<String> = (0..50).map(|i| ev(i, 1)).collect(); let (_a, a, src) = sender("hl-diff-a", &ls).await; let bh = crate::plat::tmp::dir("hl-diff-b"); let b = hub_at(&bh).await;
        let mut bad = Arc::try_unwrap(Bad::to(&b, 0, vec![])).ok().unwrap(); bad.spoil = true; a.set_far_router(Arc::new(Route(Arc::new(bad))));
        let e = send(&a, "B", src, false, None).await.unwrap_err(); assert!(e.contains("not the same as here"), "{e}");
    }
    #[tokio::test(flavor = "multi_thread")] async fn lines_that_could_not_be_written_are_not_taken_for_held() {
        let home = crate::plat::tmp::dir("hl-full"); let hub = hub_at(&home).await; let ls: Vec<String> = (0..3).map(|i| ev(i, 1)).collect();
        // a line with a newline inside is refused by the log, as a full disk would refuse the write
        let mut broken = ls.clone(); broken.push("{\"a\":\n1}".into());
        assert!(take(&hub, broken, "").await.is_err()); assert!(mine(&hub).is_empty());
        assert_eq!(take(&hub, ls.clone(), "").await.unwrap().0, 3, "a later try takes them"); assert_eq!(mine(&hub), ls); assert_eq!(take(&hub, ls, "").await.unwrap().0, 0);
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_second_press_while_a_move_is_checked_starts_no_second_move() {
        let home = crate::plat::tmp::dir("hl-twice"); let hub = hub_at(&home).await; let held = hub.home_move.one.clone().try_lock_owned().unwrap();
        assert_eq!(super::super::begin(&hub, "B").await, Err("a move is running".to_string())); drop(held);
        assert_ne!(super::super::begin(&hub, "B").await, Err("a move is running".to_string())); assert!(hub.home_move.one.try_lock().is_ok(), "a move refused by the check lets go");
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_home_on_its_way_back_does_not_say_moving_for_ever() {
        let (ah, bh) = (crate::plat::tmp::dir("hl-back-a"), crate::plat::tmp::dir("hl-back-b")); let (a, b) = (hub_at(&ah).await, hub_at(&bh).await); a.set_far_router(Arc::new(Route(Bad::to(&b, 0, vec![]))));
        let state = |h: &Arc<Hub>| h.home_move.state.lock().unwrap().clone().unwrap_or(Value::Null);
        let moving = json!({"state":"moving","step":"log","note":"1 / 9 events","done":1,"total":9}); *b.home_move.state.lock().unwrap() = Some(moving);
        let h = a.clone(); let t = tokio::spawn(async move { super::super::watch_back(&h, "B", "here", Duration::from_millis(20), Duration::from_millis(600)).await });
        tokio::time::sleep(Duration::from_millis(1500)).await; assert!(!t.is_finished(), "as long as the other machine says it moves"); assert_eq!((&state(&a)["state"], &state(&a)["done"]), (&json!("moving"), &json!(1)));
        *b.home_move.state.lock().unwrap() = None; // restarted: it knows of no move
        tokio::time::timeout(Duration::from_secs(20), t).await.expect("it ends").unwrap(); assert_eq!(state(&a)["state"], "failed", "a new move can be asked for");
        assert!(a.setting("home.moving").await.unwrap_or_default().contains("failed"));
    }
    // ---- the way back to `home.import` ----

    /// Counts what goes over by name, then passes it on.
    struct Names(Arc<Hub>, Mutex<Vec<String>>);
    struct Named(Arc<Names>);
    impl FarRouter for Named {
        fn wants(&self, _: &str, _: &Value) -> bool { false }
        fn call<'a>(&'a self, _: &'a Arc<Hub>, _: u64, _: &'a Value, _: &'a str, _: &'a Value) -> Fut<'a, Vec<Value>> { Box::pin(async { vec![] }) }
        fn raw<'a>(&'a self, _: &'a Arc<Hub>, _: &'a str, m: &'a str, p: &'a Value) -> Fut<'a, (u16, String)> { Box::pin(async move { self.0.1.lock().unwrap().push(m.into()); (200, super::super::serve(&self.0.0, "L", m, p).await.to_string()) }) }
    }
    async fn pair(tag: &str, ls: &[String]) -> ((crate::plat::tmp::TempDir, Arc<Hub>, Arc<Lines>), crate::plat::tmp::TempDir, Arc<Names>) {
        let s = sender(&format!("{tag}-a"), ls).await; let bh = crate::plat::tmp::dir(&format!("{tag}-b")); let names = Arc::new(Names(hub_at(&bh).await, Mutex::new(vec![])));
        s.1.set_far_router(Arc::new(Named(names.clone()))); (s, bh, names)
    }
    fn all(h: &Arc<Hub>, n: usize) -> Lines { Lines::At(h.store.clone(), (0..n as u32).collect()) }
    fn went(n: &Names) -> Vec<String> { let mut v = std::mem::take(&mut *n.1.lock().unwrap()); v.dedup(); v }

    #[test] fn the_off_switch_is_read_as_a_person_writes_it() { for on in [None, Some(""), Some("0"), Some(" ")] { assert!(!off_by(on), "{on:?}") } for o in ["1", "true", "yes"] { assert!(off_by(Some(o))) } }
    #[tokio::test(flavor = "multi_thread")] async fn a_receiver_switched_off_does_not_offer_the_new_way_nor_take_it() {
        let ls: Vec<String> = (0..40).map(|i| ev(i, 1)).collect(); let ((_a, a, _), _b, n) = pair("hl-off-b", &ls).await; let b = &n.0;
        assert_eq!(super::super::serve(&a, "L", "home.state", &json!({})).await["log"], V, "offered as long as nobody switched it off");
        b.home_move.one_by_one.set(true).unwrap(); let st = super::super::serve(b, "L", "home.state", &json!({})).await; assert!(st["ok"] == true && st.get("log").is_none(), "{st}");
        assert_eq!(serve(b, "L", &json!({"move":"m","open":true})).await["ok"], false);
        super::super::send_lines(&a, "B", st["log"].as_u64().is_some(), all(&a, 40), false, None).await.unwrap(); assert_eq!(went(&n), ["home.import"]); assert_eq!(mine(b), ls);
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_sender_switched_off_uses_the_old_way_to_a_receiver_that_offers_the_new() {
        let ls: Vec<String> = (0..40).map(|i| ev(i, 1)).collect(); let ((_a, a, _), _b, n) = pair("hl-off-a", &ls).await; a.home_move.one_by_one.set(true).unwrap();
        super::super::send_lines(&a, "B", true, all(&a, 40), false, None).await.unwrap(); assert_eq!(went(&n), ["home.import"]); assert_eq!(mine(&n.0), ls);
    }
    #[tokio::test(flavor = "multi_thread")] async fn after_a_failure_of_the_new_way_itself_the_next_try_takes_the_old_and_after_a_cut_it_does_not() {
        let ls: Vec<String> = (0..40).map(|i| ev(i, 1)).collect(); let ((_a, a, _), _b, n) = pair("hl-back", &ls).await;
        failed(&a, "B", &format!("{}: home.log of 9 bytes had no answer after 5 tries", super::super::AWAY)); assert!(usable(&a, "B"), "a cut connection is not the new way's fault");
        n.0.home_move.spoil.store(true, SeqCst);
        let e = super::super::send_lines(&a, "B", true, all(&a, 40), false, None).await.unwrap_err(); assert!(e.contains("not the same as here"), "{e}"); assert_eq!(went(&n), ["home.log"]);
        assert!(!usable(&a, "B") && usable(&a, "C"), "only for that machine");
        super::super::send_lines(&a, "B", true, all(&a, 40), false, None).await.unwrap(); assert_eq!(went(&n), ["home.import"]); assert_eq!(mine(&n.0), ls, "what came before the failure is taken once");
    }
    #[tokio::test(flavor = "multi_thread")] async fn a_line_the_log_gives_back_otherwise_never_passes_for_the_same() {
        let home = crate::plat::tmp::dir("hl-alt"); let hub = hub_at(&home).await;
        // half an emoji: the log reads it as U+FFFD (store::clean); a sender's own log would have given it so already
        let ls = vec![ev(1, 1), r#"{"$":"MessagePosted","thread":"tb","msg":"x","role":"user","text":"\ud83d","at":1}"#.to_string(), ev(2, 1)];
        for (round, new) in [3, 0, 0].into_iter().enumerate() { let (n, held) = take(&hub, ls.clone(), "").await.unwrap(); assert_eq!(n, new); assert_ne!(chain(&held), chain(&ls), "round {round}"); assert_eq!((&held[0], &held[2]), (&ls[0], &ls[2])) }
        let (n, held) = take(&hub, vec![ls[1].clone(), ev(3, 1)], "").await.unwrap(); assert_eq!(n, 1); assert_ne!(held[0], ls[1]);
    }
}
