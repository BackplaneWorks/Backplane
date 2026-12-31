//! The net lane: pairing and /auth/*, QR, devices, push, far threads, peers.
//!
//! Security properties (owner trust, pairing proofs, invitations, device credentials) live in `owner.rs`
//! and `pairing.rs` as the same rules core/auth and server/effects/pairing.js state, each with a
//! test named after its law. They are never weaker than rule: a case rule refuses is
//! refused here.
//!
//! Seams other lanes provide (asked of the core lead, see docs/HUB-API.md "net"):
//! * routes that do their own credential check (`/auth/enroll`, `/bots/pair`, `/far/*`, `/hook/*`) and
//!   take POST: `routes::auth` is complete and tested without the hub's GET-only gate.
//! * `Auth` asking `pairing::Registry::resolve` instead of reading devices-v1.json once.
#[cfg(test)]
mod copy_outs;
pub mod alwayson;
pub mod enterprise_autolink;
pub mod enterprise_create;
pub mod enterprise_hub;
pub mod botnet;
pub mod homemove;
pub mod threadmove;
pub mod home;
pub mod presence;
pub mod farblob;
pub mod farblob_cache;
pub mod farfiles;
pub mod farprefetch;
pub mod farslow;
pub mod farwatch;
pub mod devices;
pub mod devicespage;
pub mod far;
pub mod feed;
pub mod farsend;
pub mod farsync;
pub mod firstfetch;
pub mod farview;
pub mod fartype;
pub mod farstore;
pub mod listener;
pub mod machinespage;
pub mod machinesetup;
pub mod machines;
pub mod kept;
pub mod lan;
pub mod life;
pub mod mesh;
pub mod once;
pub mod origin;
pub mod outbox;
pub mod owner;
pub mod pairflow;
pub mod pairing;
pub mod plan;
pub mod registry;
pub mod peerrpc;
pub mod peerver;
pub mod peerws;
mod blob_delta;
mod peerpack;
pub(crate) mod quiet;
#[cfg(test)]
mod wire_budget;
pub mod peerhttp;
pub mod peering;
pub mod peers;
pub(crate) mod proxy;
pub mod qr;
pub mod routes;
pub mod rpc;
pub mod settings_backup;
pub mod settings_sync;
pub mod sign;
pub mod start; pub mod startgate;
pub mod tailnet;

/// Monotonic generation bumped whenever net/peering/outbox/draining/home-move/log-level state
/// read by `Hub::enrich_shown` changes, so `ENRICH_CACHE` invalidates immediately (0 ms staleness)
/// without needing a short TTL.
static ENRICH_STATE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[inline]
pub fn enrich_state_gen() -> u64 { ENRICH_STATE_GEN.load(std::sync::atomic::Ordering::Acquire) }
#[inline]
pub fn bump_enrich_state() { ENRICH_STATE_GEN.fetch_add(1, std::sync::atomic::Ordering::Release); }

/// The mirrors: open them off the async workers, tell the hub (`FarView`), show them to the presenter (state and the last
/// message of each thread, not their history), accept `/far/push`, and pull every five minutes from each of the owner's
/// machines (anti-entropy; a gap or another epoch pulls at once, and a new link within seconds: `firstfetch`).
pub fn farhttp_start(hub: std::sync::Arc<crate::hub::Hub>, peering: std::sync::Arc<peering::Peering>) {
    tokio::spawn(async move {
        let home = hub.cfg.home.clone();
        let Ok(Ok(store)) = tokio::task::spawn_blocking(move || farstore::FarStore::open(&home)).await else { eprintln!("backplane: could not read the far mirrors"); return };
        hub.set_far(store.clone());
        hub.set_mirror_feed(std::sync::Arc::new(farsync::Refeed(store.clone())));
        // the mirrors of machines no longer linked go before anything is shown of them (the peer table is read first: at most a minute)
        for _ in 0..600 { if peering.table.with(|p| p.replayed()) { break } tokio::time::sleep(std::time::Duration::from_millis(100)).await; }
        for l in farsync::gone_links(&store, &peering) { let s = store.clone(); let link = l.clone(); if tokio::task::spawn_blocking(move || crate::api::FarView::drop_link(s.as_ref(), &link)).await.unwrap_or(false) { eprintln!("far: the mirror of {l} was dropped (no longer linked)") } }
        for l in store.links() {
            let _g = hub.mirror_gate().await;
            farsync::give_whole(&hub, &store, &l).await;
        }
        { let p = peering.clone(); hub.mirrors().set_names(std::sync::Arc::new(move || farsync::shown_names(&p))); } // (the machines the sidebar shows)
        hub.bump_views(); // (a view drawn before this has none of their rows: drawn again)
        { let p = peering.clone(); crate::settings::privacy::set_machines(Box::new(move || { // (streamer mode hides them: settings/privacy.rs)
            let mut v = crate::settings::privacy::machine_names(&p.routes.machines_value());
            v.extend(p.table.with(|t| t.live().into_iter().flat_map(|r| [r.name, crate::settings::privacy::host_of(&r.url)]).collect::<Vec<_>>())); v })); }
        let sync = farsync::FarSync::new(store, peering.clone());
        // the owner's side: the feed index (built from the log off the workers) answers pulls and drives the pushes
        let feed = feed::Feed::new();
        let rx = feed.pushes();
        feed.start(&hub).await;
        let _ = sync.feed.set(feed.clone());
        tokio::spawn(outbox::run(hub.clone(), peering.clone(), outbox::Outbox::new(), rx));
        hub.register_http(std::sync::Arc::new(farsync::FarRoutes(sync.clone())));
        // /far/rpc: asking (a client's request about a thing elsewhere goes there) and answering; the bots lane's owner.mail transport
        hub.register_http(std::sync::Arc::new(rpc::RpcRoutes(sync.clone())));
        peerws::start(&hub, sync.clone());
        firstfetch::start(&hub, sync.clone()); // (a new link's threads when no socket brings them)
        { // the person's messages to threads elsewhere wait in <home>/far-sends.json until their machine takes them (net/farsend.rs)
            let out = farsend::set_global(farsend::Outbox::open(Some(hub.cfg.home.join("far-sends.json"))));
            farsend::bind_hub(&hub);
            hub.register_rpc(std::sync::Arc::new(farsend::Rpc(out.clone()))); let _ = crate::session::composer::UNSENT.set(farsend::rows_now);
            let r = std::sync::Arc::new(rpc::Router::with_outbox(sync.clone(), crate::copy::on(), out)); r.work(&hub);
            hub.set_far_router(r); }
        farfiles::bind(&hub, sync.clone()); // (Files of a thread whose project is on another machine, both ways)
        crate::net::registry::install(&hub);
        crate::net::threadmove::install(&hub);
        crate::mirror::watch_origins(hub.clone()); // (each linked machine's projects' origins, for one sidebar project per repository)
        { // (the bots start on their own; the transport is handed over once they exist, looked for for ten minutes)
            let (hub, sync, peering_w) = (hub.clone(), sync.clone(), peering.clone());
            tokio::spawn(async move {
                for _ in 0..300 {
                    if let Some(b) = crate::bots::api::of(&hub) { b.set_owner_link(std::sync::Arc::new(rpc::Link { sync, hub: std::sync::Arc::downgrade(&hub), copy: crate::copy::on() })); b.far_start(); b.mesh_watch(peering_w); return }
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                }
            });
        }
        loop {
            // a link revoked since (an invite revoked in Settings → Devices, another machine's unlink): its mirror goes too
            farsend::unlinked_all(&hub, &peering.table).await;
            for l in farsync::gone_links(&sync.store, &peering) { farsync::forget_link(&hub, &l, "").await; }
            let links: Vec<String> = peering.table.with(|p| p.live().into_iter().map(|x| x.id).collect());
            for l in links { sync.pull(&hub, &l).await; }
            tokio::time::sleep(std::time::Duration::from_secs(300)).await;
        }
    });
}
