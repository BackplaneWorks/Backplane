//! The first fetch of a linked machine's threads. `/far/ws` brings them the moment it opens (net/farprefetch.rs); where it cannot open (a company
//! proxy that lets no WebSocket through) nothing asked for them at the link, only the five-minute round did (net/mod.rs `farhttp_start`), and
//! until then the sidebar had their names but none could be opened. So a link that has become the owner's own is asked once here, after `GRACE`
//! for the socket; a fetch that fails is tried again after `AGAIN`, then left to the five-minute round, so a machine that is away is not asked
//! for ever. Per run of the hub: after a restart the mirror on disk is shown at once, and this fetches what came meanwhile.
use super::{farsync::{self, FarSync}, peerws};
use crate::hub::Hub;
use std::{collections::HashMap, sync::{Arc, Mutex}, time::Duration};

/// What the socket gets before the link is asked without it, in ms (peerws dials every 3 to 5 s).
pub const GRACE: u64 = 6_000;
/// The waits after the first, second ... failed fetch, in ms; after the last one no more is tried here.
pub const AGAIN: [u64; 4] = [2_000, 5_000, 15_000, 60_000];

#[derive(Debug, PartialEq)]
struct One { due: Option<u64>, fails: usize, head: Option<u64> }
/// The links not fetched yet, on a clock given by the caller (ms).
#[derive(Default)]
pub struct First { links: HashMap<String, One> }
impl First {
    /// Only these links are waited for; one that comes back later begins again.
    pub fn keep(&mut self, links: &[String]) { self.links.retain(|l, _| links.contains(l)) }
    /// Whether to fetch `link` now. `streaming`: a socket is open that sends the threads by itself, and how far they are here; it is left alone
    /// while it gets on, and asked when it stands still for `GRACE`. True once: `failed` says when the next one is due.
    pub fn due(&mut self, now: u64, link: &str, streaming: Option<u64>) -> bool {
        let o = self.links.entry(link.to_string()).or_insert(One { due: Some(now + GRACE), fails: 0, head: None });
        if !o.due.is_some_and(|t| now >= t) { return false }
        if streaming.is_some() && streaming != o.head { o.head = streaming; o.due = Some(now + GRACE); return false }
        o.due = None; true
    }
    pub fn failed(&mut self, now: u64, link: &str) {
        if let Some(o) = self.links.get_mut(link) { o.due = AGAIN.get(o.fails).map(|w| now + w); o.fails += 1 }
    }
    /// How long until the next look: a second while a link has a time to be asked at, else the socket's own dial pace.
    pub fn pause(&self) -> Duration { Duration::from_secs(if self.links.values().any(|o| o.due.is_some()) { 1 } else { 3 }) }
}

/// One look at the links: starts the fetches that are due, each on a task of its own (a machine that does not answer holds up no other).
pub fn look(hub: &Arc<Hub>, sync: &Arc<FarSync>, first: &Arc<Mutex<First>>, clock: &Arc<dyn Fn() -> u64 + Send + Sync>) -> Vec<tokio::task::JoinHandle<()>> {
    let waiting: Vec<String> = sync.peering.table.with(|p| p.live().into_iter().map(|r| r.id).filter(|l| !sync.fetched(l)).collect());
    let own: Vec<String> = if waiting.is_empty() { waiting } else {
        let j = sync.peering.routes.machines_value();
        sync.peering.table.with(|p| waiting.into_iter().filter(|l| farsync::own_link(p, &j, l)).collect())
    };
    let mut g = first.lock().unwrap();
    g.keep(&own);
    own.into_iter().filter(|l| {
        let streaming = super::farprefetch::supports_delta(&hub.cfg.home, l).then(|| sync.store.head(l));
        !sync.fetching(l) && g.due(clock(), l, streaming)
    }).map(|l| {
        let (hub, sync, first, clock) = (hub.clone(), sync.clone(), first.clone(), clock.clone());
        tokio::spawn(async move { if !sync.pull(&hub, &l).await { first.lock().unwrap().failed(clock(), &l) } })
    }).collect()
}

/// The loop, for as long as the hub runs. A hub on a copied log asks nobody.
pub fn start(hub: &Arc<Hub>, sync: Arc<FarSync>) {
    if crate::copy::on() { return }
    let hub = Arc::downgrade(hub);
    tokio::spawn(async move {
        let t0 = tokio::time::Instant::now();
        let clock: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(move || t0.elapsed().as_millis() as u64);
        let first = Arc::new(Mutex::new(First::default()));
        loop {
            { let Some(hub) = hub.upgrade() else { return }; look(&hub, &sync, &first, &clock); }
            let pause = first.lock().unwrap().pause();
            tokio::time::sleep(pause).await;
        }
    });
}

/// Said once when a link's threads came without `/far/ws`, and again only after the socket has been there in between. Whether it was said now.
pub(super) fn road(sync: &FarSync, link: &str) -> bool {
    let socket = peerws::connected(&sync.peering.home, link);
    let mut g = sync.plain.lock().unwrap();
    if socket { g.remove(link); return false }
    let new = g.insert(link.to_string());
    if new { eprintln!("far: {link}: no socket, using plain HTTP") }
    new
}

#[cfg(test)]
mod tests;
