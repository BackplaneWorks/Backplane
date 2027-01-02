//! owner.mail: waiting mail for the uberbot's triage follows the conversation, not the local bot
//! replica. A machine that is not the holder of the uberbot's conversation sends the waiting input to the holder with the signed `owner.mail` request over /far/rpc;
//! the holder imports it (journal body, header, a ticket and a receipt) and answers "committed", or "moved" when it no longer holds the lease. Only journal
//! coordinates and the original header/conversation enter the log; bodies stay in the journal. A run claims its input with RunSet (the mail lane's), and an input
//! that is running is never copied to a second machine.
//! The transport is the net lane's: `OwnerLink` (a signed POST to a linked machine) is installed with `Bots::set_owner_link`; with none, the outbox waits.
//! The receiving side is `Bots::owner_received(link, request)`, which the /far/rpc route calls with the request's link and `{"m":"owner.mail","p":{..}}`.
use super::{body_line, body_parse, store, Body, Conv, Hdr};
use crate::{api::Fut, bots::{far::gs, rpc::{now_s, Bots}, world::World}};
use serde_json::{json, Value};
use std::sync::Arc;

/// A signed request to a linked machine: (HTTP status, body) or None when it could not be made (no route, the link is not the owner's, a timeout).
/// The implementation must send only to a link that is one of the owner's machines (Far.own.id: the request carries a ticket and the mail's text) and must end
/// every call in bounded time (the walk waits for it; it also cuts a call off after `POST_TIMEOUT`).
pub trait OwnerLink: Send + Sync {
    fn post<'a>(&'a self, link: &'a str, body: String) -> Fut<'a, Option<(u16, String)>>;
    /// The owner's machines this one is linked to: (link id, name, address). Empty for a transport with none.
    fn machines(&self) -> Vec<(String, String, String)> { vec![] }
}

/// longest a walk waits on one request
pub const POST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

fn gn(v: &Value, k: &str) -> u64 { v.get(k).and_then(Value::as_u64).unwrap_or(0) }
fn show(v: &Value) -> String { serde_json::to_string(v).unwrap_or_default() }
fn set(k: &str, v: &str, at: u64) -> Value { json!({"$":"SettingSet","key":k,"value":v,"at":at}) }

// ---- keys (Owner.global, Owner.key, Owner.*.key) ----
pub fn global(uid: &str, origin: &str, id: &str) -> String { format!("owner:{}", show(&json!([uid, origin, id]))) }
pub fn key(r: &Value) -> String { global(gs(r, "uid"), gs(r, "origin"), gs(&r["mail"], "id")) }
pub fn pending_key(k: &str) -> String { format!("owner.mail.pending.{k}") }
pub fn map_key(id: &str) -> String { format!("owner.mail.id.{id}") }
pub fn local_key(k: &str) -> String { format!("owner.mail.local.{k}") }
pub fn receipt_key(sender: &str, term: u64, k: &str) -> String { format!("owner.mail.receipt.{}", show(&json!([sender, term, k]))) }
fn hold_key(bot: &str, conv: &str) -> String { format!("triage.hold.{}", show(&json!([bot, conv]))) }
fn queue_key(bot: &str, conv: &str) -> String { format!("triage.queue.{}", show(&json!([bot, conv]))) }

/// Zombie key produced by earlier `owner_legacy()` boots when `owner.mail.local.*` was absent from `World::settings`.
const ZOMBIE_OWNER_KEY: &str = r#"owner:["","",""]"#;

fn is_valid_ticket(r: &Value) -> bool {
    !gs(r, "id").is_empty()
        && !gs(r, "uid").is_empty()
        && r["mail"].is_object()
        && !gs(&r["mail"], "id").is_empty()
}

/// Owner.register: the mapping from the mail's id, the local copy and the pending ticket
pub fn register(r: &Value, now: u64) -> Vec<Value> {
    if !is_valid_ticket(r) { return vec![] }
    let k = key(r);
    vec![set(&map_key(gs(r, "id")), &k, now), set(&local_key(&k), &show(r), now), set(&pending_key(&k), &show(r), now)]
}

/// Owner.remote: this machine has an uberbot of the same conversation and is not its holder
pub fn remote(w: &World) -> bool { w.ub_on() && !w.holder_me() }
/// Off-lock equivalent of `World::holder_me()` using pre-snapshotted RAM fields + `DiskMap`
/// so `owner_outbox` / `owner_received` perform ZERO `DiskMap` reads while holding `bots.world`.
pub fn holder_me_off_lock(me: &str, uid: &str, lease_raw: &str, settings: &crate::ckpt::DiskMap) -> bool {
    let parsed = serde_json::from_str::<Value>(lease_raw).ok();
    let holder = parsed
        .as_ref()
        .and_then(|v| v["holder"].as_str())
        .unwrap_or("");
    let probation = settings.get("update.probation").as_deref() == Some("on");
    if holder.is_empty() {
        return !probation;
    }
    let mut g = crate::bots::lease::LeaseGuard::new(me);
    if probation {
        g.set_probation(true);
    }
    if let Some(ref v) = parsed {
        let term = v["term"].as_u64().unwrap_or(0);
        let state = match v["state"].as_str() {
            Some("offered") => crate::bots::ident::LeaseState::Offered,
            _ => crate::bots::ident::LeaseState::Held,
        };
        let arbiter = match v["arbiter"].as_str() {
            Some("control_plane") => crate::bots::lease::Arbiter::ControlPlane,
            _ => crate::bots::lease::Arbiter::Person,
        };
        let rec = crate::bots::lease::LeaseRecord {
            bid: crate::bots::ident::BotId::new(uid),
            holder: holder.to_string(),
            term,
            state,
            from: v["from"].as_str().unwrap_or("").to_string(),
            why: v["why"].as_str().unwrap_or("").to_string(),
            arbiter,
            granted_boot_ms: v["granted_boot_ms"].as_u64().unwrap_or(0),
            ttl_ms: v["ttl_ms"].as_u64().unwrap_or(crate::bots::lease::DEFAULT_LEASE_TTL_MS),
            margin_ms: v["margin_ms"].as_u64().unwrap_or(crate::bots::lease::DEFAULT_FENCE_MARGIN_MS),
            revoked: v["revoked"].as_bool().unwrap_or(false),
        };
        g.apply_replicated(rec);
    }
    g.may_act(&crate::bots::ident::BotId::new(uid), crate::bots::lease::boot_time_ms()).is_ok()
}
/// Off-lock equivalent of `owner::remote(&w)`: zero `DiskMap` reads under `bots.world`.
pub fn remote_off_lock(ub_on: bool, me: &str, uid: &str, lease_raw: &str, settings: &crate::ckpt::DiskMap) -> bool {
    ub_on && !holder_me_off_lock(me, uid, lease_raw, settings)
}
pub fn addr(w: &World) -> String { format!("bot:{}", w.uber_bot()) }

/// Owner.response / Owner.response.is: only this exact protocol and key acknowledges (an older hub may answer 200 with an unknown-method error)
pub fn response(r: &Value, state: &str) -> String { show(&json!({"owner_mail":state,"key":key(r)})) }
pub fn response_is(text: &str, r: &Value, state: &str) -> bool { serde_json::from_str::<Value>(text).map_or(false, |j| gs(&j, "owner_mail") == state && gs(&j, "key") == key(r)) }

/// Owner.attempt: the recipient is persisted before IO, so an ambiguous request is retried at that recipient
pub fn attempt(r: &Value, to: &str, term: u64, stamp: &str) -> Value {
    json!({"uid":r["uid"],"origin":r["origin"],"mail":r["mail"],"conversation":r["conversation"],"id":r["id"],"conv":r["conv"],"stamp":stamp,"to":to,"lease":term})
}

/// percent-decoding of a ref's segment (Ref.unpct): invalid escapes stay as they are
fn unpct(s: &str) -> String {
    let b = s.as_bytes(); let mut out = Vec::with_capacity(b.len()); let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() { if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) { out.push(v); i += 3; continue } }
        out.push(b[i]); i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
/// Ref.of_addr, as far as the owner needs: (kind, first id) of a checked address ("person" and anything malformed: None)
pub(super) fn ref_of(a: &str) -> Option<(String, String)> {
    if a == "person" { return None }
    let (k, tail) = a.split_once(':')?;
    if !["thread", "bot", "room", "project", "routine", "task", "pr", "work", "file", "machine", "conv", "mail", "mailroom", "decision", "charter"].contains(&k) { return None }
    let parts: Vec<&str> = tail.trim_end_matches('/').split('/').collect();
    if parts.iter().any(|p| p.is_empty()) { return None }
    let ok = match parts.len() { 1 => !["pr", "file", "mail", "decision"].contains(&k), 2 => ["pr", "file", "mail", "decision"].contains(&k), _ => k == "file" };
    if !ok { return None }
    Some((k.to_string(), unpct(parts[0])))
}

impl World {
    fn link_of(&self, machine: &str) -> String { self.ub.settings.get(&format!("uber.link.{}.{}", self.uid(), machine)).cloned().unwrap_or_default() }
    /// Owner.source.id: an id on the sending machine named so this one can tell it apart
    fn source_id(&self, origin: &str, id: &str) -> String {
        if id.is_empty() || id.contains('~') || origin == self.me() { return id.to_string() }
        let l = self.link_of(origin); format!("{}~{id}", if l.is_empty() { origin } else { &l })
    }
    fn source_addr(&self, origin: &str, fallback: &str) -> String { match ref_of(fallback) { Some((k, id)) => format!("{k}:{}", self.source_id(origin, &id)), None => fallback.to_string() } }
    /// Owner.import.mail / .conv: the ticket's mail and conversation as this machine names things (the owner is this machine's uberbot)
    fn import_mail(&self, m: &Hdr, origin: &str, id: &str, conv: &str) -> Hdr {
        let launchlike = ["thread", "launch", "work", "lock"].contains(&m.kind.as_str());
        Hdr { id: id.into(), conv: conv.into(), from: self.source_addr(origin, &m.from).into(), to: addr(self).into(), kind: m.kind.clone(), r#ref: if launchlike { self.source_id(origin, &m.r#ref).into() } else { m.r#ref.clone() },
            want: m.want.clone(), head: m.head.clone(), size: m.size, at: m.at }
    }
    fn import_conv(&self, c: &Conv, origin: &str, conv: &str, oldowner: &str) -> Conv {
        let mut parts: Vec<String> = c.parts.iter().map(|h| if oldowner.starts_with("bot:") && h == oldowner { addr(self) } else { self.source_addr(origin, h) }).collect();
        let own = addr(self); if !parts.contains(&own) { parts.insert(0, own) }
        Conv { id: conv.into(), subject: c.subject.clone(), kind: c.kind.clone(), parts, project: self.source_id(origin, &c.project), tags: c.tags.clone(), made: c.made, last: c.last, n: c.n }
    }
    /// Ub.link of the sender is the link the request arrived on
    fn owner_peer(&self, link: &str, p: &Value) -> bool { self.ub_on() && gs(p, "uid") == self.uid() && !link.is_empty() && self.link_of(gs(p, "sender")) == link }
}

// A walk has at most 16 tickets. Read each journal on first use, keeping the original ticket order.
fn journal_groups(records: &[Value]) -> std::collections::HashMap<String, std::collections::HashSet<String>> {
    let mut by_conv = std::collections::HashMap::new();
    for r in records {
        by_conv.entry(gs(r, "conv").to_owned()).or_insert_with(std::collections::HashSet::new).insert(gs(r, "id").to_owned());
    }
    by_conv
}

impl Bots {
    pub fn set_owner_link(&self, l: Arc<dyn OwnerLink>) { let _ = self.owner_link.set(l); }

    async fn setting_or_empty(&self, k: &str) -> String { self.hub.setting(k).await.unwrap_or_default() }
    /// Owner.current: the ticket is still the one pending (a stale worker cannot clear one imported back after a lease move)
    async fn owner_current(&self, r: &Value) -> bool { self.setting_or_empty(&pending_key(&key(r))).await == show(r) }
    fn owner_stamp(&self, term: u64, now: u64) -> String { format!("{now}:{}:{term}", self.hub.store.len()) }

    /// Owner.records: at most sixteen pending tickets (up to 8 newest + up to 8 oldest so neither starves)
    pub async fn owner_records(&self) -> Vec<Value> {
        let snap = { self.hub.model().await.settings_snapshot(&["owner.mail.pending."], &[]) };
        let mut items: Vec<(String, u32)> = snap.resolve_seqs().into_iter().filter(|(_, s)| *s > 0).collect();
        if items.is_empty() { return vec![] }
        items.sort_unstable_by_key(|(_, s)| *s);
        let mut picked: Vec<(String, u32)> = Vec::with_capacity(16);
        for item in items.iter().rev().take(8) {
            picked.push(item.clone());
        }
        for item in items.iter().take(8) {
            if !picked.iter().any(|(_, s)| *s == item.1) {
                picked.push(item.clone());
            }
        }
        picked.truncate(16);
        if picked.is_empty() { return vec![] }
        let mut out = vec![];
        for t in self.hub.settings_by_key_seqs(&picked) {
            if t.is_empty() { continue }
            if let Ok(r) = serde_json::from_str::<Value>(&t) { out.push(r) }
        }
        out
    }

    /// OwnerJob.records: each pending ticket is read back from the journal and either routed here, sent to its holder, or planned again.
    /// Nothing on a hub started on a copy of a log (Copy.on: OwnerJob.start.on), one walker at a time (Fh.busy), and every decision about a ticket is made and
    /// committed under the writer tx lock (`bots.world` is dropped before async setting lookups and commit IO): Owner.current is only meaningful if the check and the write are one step, as in actor.
    pub async fn owner_outbox(&self) {
        if crate::copy::on() { return }
        if self.owner_busy.swap(true, std::sync::atomic::Ordering::AcqRel) { return }
        struct Idle<'a>(&'a std::sync::atomic::AtomicBool); impl Drop for Idle<'_> { fn drop(&mut self) { self.0.store(false, std::sync::atomic::Ordering::Release) } }
        let _idle = Idle(&self.owner_busy);
        let records = self.owner_records().await;
        if records.is_empty() { return }
        enum RecSnap {
            Keep,
            Drop,
            Check { hdr_to: String, live: bool },
        }
        enum RawSnap {
            Keep,
            Drop,
            Check { hdr_to: String },
        }
        let (ub_on, me, uid, lease_raw, live_bot_threads, live_bot_convs, settings, raw_snaps) = {
            let w = self.world_read().await;
            let ub_on = w.ub_on();
            let me = w.me();
            let uid = w.uid();
            let lease_raw = if ub_on { w.reg(&uid, "lease") } else { String::new() };
            let bots: std::collections::HashMap<String, String> = w.bots.values()
                .filter(|b| !b.deleted)
                .map(|b| (b.id.clone(), b.thread.clone()))
                .collect();
            let live_convs: std::collections::HashSet<(String, String)> = w.mail.live_runs()
                .map(|r| (r.bot.clone(), r.conv.clone()))
                .collect();
            let snaps: Vec<RawSnap> = records.iter().map(|r| {
                if !gs(r, "to").is_empty() { return RawSnap::Keep }
                let (conv, id) = (gs(r, "conv"), gs(r, "id"));
                if conv.is_empty() || id.is_empty() { return RawSnap::Drop }
                let Some(hdr) = w.mail.headers(conv).iter().find(|h| h.id == id) else { return RawSnap::Keep };
                if hdr.kind == "launch" || super::done::triage_end_thread_of_id(id).is_some() { return RawSnap::Keep }
                RawSnap::Check { hdr_to: hdr.to.to_string() }
            }).collect();
            (ub_on, me, uid, lease_raw, bots, live_convs, w.settings.clone(), snaps)
        };
        let is_remote = remote_off_lock(ub_on, &me, &uid, &lease_raw, &settings);
        let (ub, ub_is_owner) = super::run::resolve_uber_off_lock(&settings, &live_bot_threads);
        let (skip_filter, snaps) = if is_remote || ub.is_empty() || !ub_is_owner {
            (true, Vec::new())
        } else {
            let snaps: Vec<RecSnap> = records.iter().zip(raw_snaps).map(|(r, rs)| match rs {
                RawSnap::Keep => RecSnap::Keep,
                RawSnap::Drop => RecSnap::Drop,
                RawSnap::Check { hdr_to } => {
                    let conv = gs(r, "conv");
                    let live = live_bot_convs.contains(&(ub.clone(), conv.to_string()));
                    RecSnap::Check { hdr_to, live }
                }
            }).collect();
            (false, snaps)
        };
        let records: Vec<Value> = if skip_filter {
            records
        } else {
            let mail_on = settings.get("mail.on").as_deref() == Some("on");
            let ub_addr = format!("bot:{ub}");
            let mut conv_state: std::collections::HashMap<String, (bool, Vec<String>)> = std::collections::HashMap::new();
            records.into_iter().zip(snaps).filter_map(|(r, snap)| match snap {
                RecSnap::Keep => Some(r),
                RecSnap::Drop => None,
                RecSnap::Check { hdr_to, live } => {
                    let only_owner = hdr_to == ub_addr || (hdr_to.starts_with("room:") && !mail_on);
                    if !only_owner { return Some(r) }
                    let (conv, id) = (gs(&r, "conv"), gs(&r, "id"));
                    let (blocked, queue) = conv_state.entry(conv.to_string()).or_insert_with(|| {
                        let held = settings.get(&hold_key(&ub, conv)).is_some_and(|v| !v.is_empty());
                        let q = if held || live {
                            let raw = settings.get(&queue_key(&ub, conv));
                            serde_json::from_str::<Value>(raw.as_deref().unwrap_or("[]"))
                                .ok()
                                .and_then(|v| v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()))
                                .unwrap_or_default()
                        } else {
                            vec![]
                        };
                        (held || live, q)
                    });
                    (!(*blocked && queue.iter().any(|q_id| q_id == id))).then_some(r)
                }
            }).collect()
        };
        if records.is_empty() { return }
        let mut groups = journal_groups(&records);
        let mut bodies = std::collections::HashMap::new();
        for r in records {
            let conv = gs(&r, "conv");
            if let Some(ids) = groups.remove(conv) {
                let journal = store::path(&self.hub.cfg.home, conv);
                let found = tokio::task::spawn_blocking(move || store::exact(&journal, &ids)).await.unwrap_or_default();
                bodies.insert(conv.to_owned(), found);
            }
            let Some(b) = bodies.get_mut(conv).and_then(|group| group.remove(gs(&r, "id"))) else { continue };
            let to = gs(&r, "to").to_string();
            if to.is_empty() {
                let _tx = self.tx_lock().await;
                let (ub_on, me, uid, lease_raw, lease, settings) = {
                    let w = self.world_read().await;
                    let ub_on = w.ub_on();
                    let uid = w.uid();
                    let lease_raw = if ub_on { w.reg(&uid, "lease") } else { String::new() };
                    (ub_on, w.me(), uid, lease_raw, w.lease(), w.settings.clone())
                };
                let is_remote = remote_off_lock(ub_on, &me, &uid, &lease_raw, &settings);
                if is_remote {
                    let evs = self.owner_plan_snap(is_remote, &lease, &r).await;
                    self.owner_commit(evs).await;
                } else if self.owner_current(&r).await {
                    drop(_tx);
                    if let Some(rt) = self.router.get() { rt.routed(&b) } // Hub.owner.ready: Mail.route
                }
                continue
            }
            let (link, me, uid, live_bot_threads, settings, lease_term) = {
                let w = self.world_read().await;
                let bots: std::collections::HashMap<String, String> = w.bots.values()
                    .filter(|b| !b.deleted)
                    .map(|b| (b.id.clone(), b.thread.clone()))
                    .collect();
                (w.link_of(&to), w.me(), w.uid(), bots, w.settings.clone(), w.lease().1)
            };
            let (ub, _) = super::run::resolve_uber_off_lock(&settings, &live_bot_threads);
            let req = self.owner_request_snap(&me, &uid, &ub, lease_term, &r, &b).await;
            let Some(l) = self.owner_link.get() else { continue };
            if link.is_empty() { continue }
            let ans = tokio::time::timeout(POST_TIMEOUT, l.post(&link, req)).await.ok().flatten();
            match ans {
                Some((200, body)) if response_is(&body, &r, "committed") => {
                    let _tx = self.tx_lock().await;
                    let (live_bot_threads, settings) = {
                        let w = self.world_read().await;
                        let bots: std::collections::HashMap<String, String> = w.bots.values()
                            .filter(|b| !b.deleted)
                            .map(|b| (b.id.clone(), b.thread.clone()))
                            .collect();
                        (bots, w.settings.clone())
                    };
                    let (bot, _) = super::run::resolve_uber_off_lock(&settings, &live_bot_threads);
                    let evs = self.owner_sent_snap(&bot, &r).await;
                    self.owner_commit(evs).await
                }
                Some((409, body)) if response_is(&body, &r, "moved") => {
                    let _tx = self.tx_lock().await;
                    let (ub_on, me, uid, lease_raw, lease, settings) = {
                        let w = self.world_read().await;
                        let ub_on = w.ub_on();
                        let uid = w.uid();
                        let lease_raw = if ub_on { w.reg(&uid, "lease") } else { String::new() };
                        (ub_on, w.me(), uid, lease_raw, w.lease(), w.settings.clone())
                    };
                    let is_remote = remote_off_lock(ub_on, &me, &uid, &lease_raw, &settings);
                    let evs = self.owner_plan_snap(is_remote, &lease, &r).await;
                    self.owner_commit(evs).await
                }
                _ => {}
            }
        }
    }
    /// Owner.legacy (OwnerJob's start): every queued input of the uberbot has a ticket: one written before tickets existed gets its first, one a stop put back gets its own again.
    /// Reads `owner.mail.pending.*` and `owner.mail.local.*` from `Hub`/`Store` (since `World::kept()` intentionally excludes them) and self-heals any legacy `owner:["","",""]` zombie keys once.
    pub async fn owner_legacy(&self) {
        if crate::copy::on() { return }
        let _tx = self.tx_lock().await;
        let (now, seq) = (now_s(), self.hub.store.len());
        // Read `triage.queue.*` from a cheap cloned `DiskMap` OFF `bots.world`, then only acquire
        // `world_read()` for the (usually empty) non-empty queues.
        let settings = { self.world_read().await.settings.clone() };
        let mut raw_queues: Vec<(String, String, Vec<String>)> = Vec::new();
        {
            let mut entries = settings.entries_with_prefix("triage.queue.");
            entries.sort_by(|a, b| b.0.cmp(&a.0));
            for (k, raw) in entries {
                if raw.len() <= 2 { continue }
                let Ok(parts) = serde_json::from_str::<Vec<String>>(&k[13..]) else { continue };
                let Ok([bot, conv]) = <[String; 2]>::try_from(parts) else { continue };
                let Ok(ids) = serde_json::from_str::<Vec<String>>(&raw) else { continue };
                if !ids.is_empty() {
                    raw_queues.push((bot, conv, ids));
                }
            }
        }
        let (live_bot_threads, uid, me, term, raw_candidates) = {
            let w = self.world_read().await;
            let bots: std::collections::HashMap<String, String> = w.bots.values()
                .filter(|b| !b.deleted)
                .map(|b| (b.id.clone(), b.thread.clone()))
                .collect();
            let mut raw_candidates: Vec<(String, Body)> = Vec::new();
            for (bot, conv, ids) in raw_queues {
                let headers = w.mail.headers(&conv);
                let conv_rec = w.mail.conv(&conv);
                for id in ids {
                    let Some(m) = headers.iter().find(|h| h.id == id).cloned() else { continue };
                    raw_candidates.push((bot.clone(), Body { conv: conv_rec.clone(), mail: m, text: String::new() }));
                }
            }
            (bots, w.uid(), w.me(), w.lease().1, raw_candidates)
        };
        let (ub, ub_is_owner) = super::run::resolve_uber_off_lock(&settings, &live_bot_threads);
        let candidates: Vec<(String, Body)> = raw_candidates.into_iter()
            .filter(|(bot, _)| ub_is_owner && bot == &ub)
            .map(|(_, body)| {
                let existing_key = settings.get(&map_key(&body.mail.id)).map(|v| v.into_owned()).unwrap_or_default();
                (existing_key, body)
            })
            .collect();

        let zombie_pending = pending_key(ZOMBIE_OWNER_KEY);
        let zombie_map = map_key("");
        let mut evs: Vec<Value> = Vec::new();

        // Batch-resolve `owner.mail.pending.*`, `owner.mail.local.*`, and zombie `owner.mail.id.` off `bots.world`.
        let snap = {
            self.hub.model().await.settings_snapshot(&["owner.mail.pending.", "owner.mail.local."], &[&zombie_map])
        };
        let resolved_seqs = snap.resolve_seqs();

        // First batch read: zombie keys + `pending_key(&existing_key)` for all candidates that already have a map key.
        let mut batch1_keys: Vec<(String, u32)> = Vec::new();
        let mut seen_b1: std::collections::HashSet<String> = std::collections::HashSet::new();
        for zk in [&zombie_pending, &zombie_map] {
            if let Some(&s) = resolved_seqs.get(zk.as_str()).filter(|&&s| s > 0) {
                if seen_b1.insert(zk.clone()) {
                    batch1_keys.push((zk.clone(), s));
                }
            }
        }
        for (existing_key, _) in &candidates {
            if existing_key.is_empty() { continue }
            let pk = pending_key(existing_key);
            if let Some(&s) = resolved_seqs.get(&pk).filter(|&&s| s > 0) {
                if seen_b1.insert(pk.clone()) {
                    batch1_keys.push((pk, s));
                }
            }
        }
        let batch1_vals: std::collections::HashMap<String, String> = if batch1_keys.is_empty() {
            std::collections::HashMap::new()
        } else {
            let vals = self.hub.settings_by_key_seqs(&batch1_keys);
            batch1_keys.into_iter().map(|(k, _)| k).zip(vals).collect()
        };

        // Self-heal pre-existing zombie keys once (only if currently non-empty in Hub/Store).
        if batch1_vals.get(&zombie_pending).is_some_and(|v| !v.is_empty()) {
            evs.push(set(&zombie_pending, "", now));
        }
        if batch1_vals.get(&zombie_map).is_some_and(|v| v == ZOMBIE_OWNER_KEY) {
            evs.push(set(&zombie_map, "", now));
        }

        // Second batch read: `local_key(&existing_key)` only for candidates whose `pending_key` is missing/empty.
        let mut batch2_keys: Vec<(String, u32)> = Vec::new();
        let mut seen_b2: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (existing_key, _) in &candidates {
            if existing_key.is_empty() { continue }
            let pk = pending_key(existing_key);
            if batch1_vals.get(&pk).is_some_and(|v| !v.is_empty()) { continue }
            let lk = local_key(existing_key);
            if let Some(&s) = resolved_seqs.get(&lk).filter(|&&s| s > 0) {
                if seen_b2.insert(lk.clone()) {
                    batch2_keys.push((lk, s));
                }
            }
        }
        let batch2_vals: std::collections::HashMap<String, String> = if batch2_keys.is_empty() {
            std::collections::HashMap::new()
        } else {
            let vals = self.hub.settings_by_key_seqs(&batch2_keys);
            batch2_keys.into_iter().map(|(k, _)| k).zip(vals).collect()
        };

        let stamp = format!("{now}:{seq}");
        for (existing_key, body) in &candidates {
            if existing_key.is_empty() {
                evs.extend(self.owner_track_snap(&ub, &uid, &me, term, body).await);
                continue;
            }
            let pk = pending_key(existing_key);
            if batch1_vals.get(&pk).is_some_and(|v| !v.is_empty()) {
                continue;
            }
            let lk = local_key(existing_key);
            let prior: Value = batch2_vals
                .get(&lk)
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                .unwrap_or(Value::Null);
            if is_valid_ticket(&prior) {
                evs.extend(register(&attempt(&prior, "", term, &stamp), now));
            } else {
                // Corrupt/missing local ticket: rebuild from the real Body instead of emitting owner:["","",""].
                let addr_str = format!("bot:{ub}");
                let m = &body.mail;
                let addressed = m.to == addr_str || body.conv.parts.iter().any(|p| *p == addr_str);
                let inbound = m.from != addr_str && (m.to == addr_str || m.to.starts_with("room:"));
                if addressed && inbound && !uid.is_empty() && !m.id.is_empty() {
                    let rec = json!({
                        "uid": uid,
                        "origin": me,
                        "mail": super::file::mail_json(m),
                        "conversation": super::file::conv_json(&body.conv),
                        "id": m.id,
                        "conv": m.conv,
                        "stamp": format!("{}:{}:{}", m.at, seq, term),
                    });
                    evs.extend(register(&rec, m.at));
                }
            }
        }
        if !evs.is_empty() { self.owner_commit(evs).await }
    }
    /// run the outbox in the background (the mail lane calls this when it files mail that belongs to the owner's other machine)
    pub fn owner_kick(self: &Arc<Self>) { let me = self.clone(); self.job(async move { me.owner_outbox().await }); }
    async fn owner_commit(&self, evs: Vec<Value>) { if !evs.is_empty() { if let Err(e) = self.hub.commit_many(&evs).await { eprintln!("owner.mail: {e:#}") } } }

    /// Owner.plan: choose the recipient (the holder, for a machine that is not it) and persist it before IO
    async fn owner_plan_snap(&self, is_remote: bool, lease: &(String, u64), r: &Value) -> Vec<Value> {
        if !self.owner_current(r).await { return vec![] }
        let next = attempt(r, if is_remote { &lease.0 } else { "" }, lease.1, &format!("{}:{}", now_s(), self.hub.store.len()));
        vec![set(&pending_key(&key(r)), &show(&next), now_s())]
    }
    /// Owner.sent: clear the ticket and take the input out of the triage queue
    async fn owner_sent_snap(&self, bot: &str, r: &Value) -> Vec<Value> {
        if !self.owner_current(r).await { return vec![] }
        let (conv, now) = (gs(r, "conv"), now_s());
        let q: Vec<String> = serde_json::from_str::<Vec<Value>>(&self.setting_or_empty(&queue_key(bot, conv)).await).unwrap_or_default().iter().filter_map(|x| x.as_str().map(str::to_string)).filter(|x| x != gs(r, "id")).collect();
        vec![set(&pending_key(&key(r)), "", now), set(&queue_key(bot, conv), &show(&json!(q)), now)]
    }
    /// Owner.request: the signed body (the transport adds its nonce)
    async fn owner_request_snap(&self, me: &str, uid: &str, ub: &str, lease_term: u64, r: &Value, b: &Body) -> String {
        let body: Value = serde_json::from_str(body_line(b).trim_end()).unwrap_or(Value::Null);
        let hold = self.setting_or_empty(&hold_key(ub, gs(r, "conv"))).await;
        let term = r.get("lease").and_then(Value::as_u64).unwrap_or(lease_term);
        show(&json!({"m":"owner.mail","p":{"sender":me,"uid":uid,"term":term,"ticket":r,"body":body,"hold":hold}}))
    }

    /// Owner.import.body: the mail as this machine's uberbot sees it, None when the request is not a valid ticket for it
    fn owner_import_with_prior(w: &World, p: &Value, prior: &Value) -> Option<Body> {
        let r = p.get("ticket")?; let k = key(r);
        let origin = gs(r, "origin").to_string();
        let id = if gs(prior, "id").is_empty() { k.clone() } else { gs(prior, "id").to_string() };
        let conv = if gs(prior, "conv").is_empty() { format!("owner:{}", show(&json!([gs(r, "uid"), origin, gs(&r["conversation"], "id")]))) } else { gs(prior, "conv").to_string() };
        let b = body_parse(&show(p.get("body")?))?;
        let m = body_parse(&show(&json!({"v":1,"conv":r["conversation"],"mail":r["mail"],"text":""})))?; // the ticket's own mail and conversation, decoded the way a body's are
        if gs(r, "uid") != w.uid() || b.mail.id != gs(r, "id") || b.mail.conv != gs(r, "conv") { return None }
        Some(Body { conv: w.import_conv(&m.conv, &origin, &conv, &m.mail.to), mail: w.import_mail(&m.mail, &origin, &id, &conv), text: b.text })
    }
    /// Owner.import.changes: the ticket as imported, the receipt, and the sender's hold on the conversation
    fn owner_import_changes(&self, ub: &str, term: u64, p: &Value, b: &Body, now: u64) -> Vec<Value> {
        let r = &p["ticket"];
        let rec = json!({"uid":r["uid"],"origin":r["origin"],"mail":r["mail"],"conversation":r["conversation"],"id":b.mail.id,"conv":b.mail.conv,"stamp":self.owner_stamp(term, now)});
        let mut evs = register(&rec, now);
        evs.push(set(&receipt_key(gs(p, "sender"), gn(p, "term"), &key(&rec)), "committed", now));
        if !gs(p, "hold").is_empty() { evs.push(set(&hold_key(ub, &b.mail.conv), gs(p, "hold"), now)) }
        evs
    }

    /// Hub.owner.received: the holder's side of the request. (status, body)
    pub async fn owner_received(&self, link: &str, o: &Value) -> (u16, String) {
        let p = &o["p"]; let now = now_s();
        let r = p.get("ticket").cloned().unwrap_or(Value::Null);
        let k = key(&r);
        let rk = receipt_key(gs(p, "sender"), gn(p, "term"), &k);
        let tx = self.tx_lock().await;
        let (peer_ok, ub_on, me, uid, lease_raw, term_match, settings) = {
            let w = self.world_read().await;
            let peer_ok = w.owner_peer(link, p);
            let ub_on = w.ub_on();
            let uid = w.uid();
            let lease_raw = if ub_on { w.reg(&uid, "lease") } else { String::new() };
            let term_match = gs(p, "uid") == uid && gn(p, "term") == w.lease().1;
            (peer_ok, ub_on, w.me(), uid, lease_raw, term_match, w.settings.clone())
        };
        let accept_ok = ub_on && peer_ok && term_match && holder_me_off_lock(&me, &uid, &lease_raw, &settings);
        if !peer_ok { return (403, "owner identity mismatch".into()) }
        if !self.setting_or_empty(&rk).await.is_empty() { return (200, response(&r, "committed")) }
        if !accept_ok { return (409, response(&r, "moved")) }
        let prior: Value = serde_json::from_str(&self.setting_or_empty(&local_key(&k)).await).unwrap_or(Value::Null);
        let (b, term, already_has, live_bot_threads, settings) = {
            let w = self.world_read().await;
            let Some(b) = Self::owner_import_with_prior(&w, p, &prior) else { return (400, "invalid owner mail".into()) };
            let bots: std::collections::HashMap<String, String> = w.bots.values()
                .filter(|b| !b.deleted)
                .map(|b| (b.id.clone(), b.thread.clone()))
                .collect();
            let already_has = w.mail.has(&b.mail.id);
            (b, w.lease().1, already_has, bots, w.settings.clone())
        };
        let (ub, _) = super::run::resolve_uber_off_lock(&settings, &live_bot_threads);
        let changes = self.owner_import_changes(&ub, term, p, &b, now);
        if already_has { // already filed here (an input that came back): only the ticket and receipt, and route it again
            if let Err(e) = self.hub.commit_many(&changes).await { eprintln!("owner.mail: {e:#}"); return (503, "mail not committed".into()) }
            drop(tx); if let Some(rt) = self.router.get() { rt.routed(&b) }
        } else if let Err(e) = self.file_body_with_tx(&tx, b, Some(changes), vec![]).await { eprintln!("owner.mail: {e}"); return (503, "mail not committed".into()) } else { drop(tx) }
        if !self.setting_or_empty(&rk).await.is_empty() { (200, response(&r, "committed")) } else { (503, "mail not committed".into()) }
    }
}


#[test]
fn one_journal_pass_per_conversation_in_an_outbox_walk() {
    let home = crate::plat::tmp::dir("mail-groups");
    let mut tickets = vec![];
    for i in 0..16 {
        let id = format!("m{i}");
        let body = Body { conv: Conv { id: "c".into(), ..Default::default() },
            mail: Hdr { id: id.clone(), conv: "c".into(), want: "act".into(), ..Default::default() }, text: id.clone() };
        store::append(&home, &body).unwrap();
        if i == 0 { store::append(&home, &Body { text: "retry".into(), ..body }).unwrap(); }
        tickets.push(json!({"id":id,"conv":"c"}));
    }
    let mut groups = journal_groups(&tickets);
    assert_eq!(groups.len(), 1);
    let ids = groups.remove("c").unwrap();
    assert_eq!(ids.len(), 16);
    let found = store::exact(&store::path(&home, "c"), &ids);
    for id in ids { assert_eq!(found[&id].text, id); }
    tickets[3]["conv"] = json!("other");
    assert_eq!(journal_groups(&tickets).len(), 2);
}

#[test]
fn owner_remote_off_lock_parity_with_world() {
    let dir = crate::plat::tmp::dir("owner-remote-parity");
    let mut dm = crate::ckpt::DiskMap::default();
    for i in 0..1000u32 {
        dm.insert(format!("z.pad.{i:04}"), format!("v{i}"));
    }
    let dm_path = dir.join("settings.bin");
    dm.compact_to(&dm_path).unwrap();

    for probation in [false, true] {
        for lease_case in ["", "me_held", "other_held", "me_offered", "me_revoked"] {
            for ub_on in [false, true] {
                let mut w = World::default();
                w.settings = dm.clone();
                if probation {
                    w.settings.insert("update.probation".into(), "on".into());
                } else {
                    w.settings.remove("update.probation");
                }
                w.apply("BotSet", &json!({"id":"bub","name":"Bub","thread":"tb","at":1}));
                w.apply("SettingSet", &json!({"key":"uber.bot","value":"bub","at":1}));
                w.apply("SettingSet", &json!({"key":"uber.uid","value":"u1","at":1}));
                if ub_on {
                    w.apply("SettingSet", &json!({"key":"machine.id","value":"m-self","at":1}));
                }
                let boot = crate::bots::lease::boot_time_ms();
                let lease_val = match lease_case {
                    "me_held" => json!({"holder":"m-self","term":2,"state":"held","granted_boot_ms":boot,"ttl_ms":600_000,"margin_ms":10_000,"revoked":false}).to_string(),
                    "other_held" => json!({"holder":"m-other","term":2,"state":"held","granted_boot_ms":boot,"ttl_ms":600_000,"margin_ms":10_000,"revoked":false}).to_string(),
                    "me_offered" => json!({"holder":"m-self","term":2,"state":"offered","granted_boot_ms":boot,"ttl_ms":600_000,"margin_ms":10_000,"revoked":false}).to_string(),
                    "me_revoked" => json!({"holder":"m-self","term":2,"state":"held","granted_boot_ms":boot,"ttl_ms":600_000,"margin_ms":10_000,"revoked":true}).to_string(),
                    _ => String::new(),
                };
                if !lease_val.is_empty() {
                    w.apply("SettingSet", &json!({"key":"uber.r.u1.lease","value":lease_val,"at":2}));
                }
                let uid = w.uid();
                let lease_raw = if w.ub_on() { w.reg(&uid, "lease") } else { String::new() };
                assert_eq!(
                    holder_me_off_lock(&w.me(), &uid, &w.reg(&uid, "lease"), &w.settings),
                    w.holder_me(),
                    "holder_me parity failed: probation={probation} lease={lease_case} ub_on={ub_on}"
                );
                assert_eq!(
                    remote_off_lock(w.ub_on(), &w.me(), &uid, &lease_raw, &w.settings),
                    remote(&w),
                    "remote parity failed: probation={probation} lease={lease_case} ub_on={ub_on}"
                );
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "perf microbenchmark; run with --ignored --nocapture"]
fn perf_bench_owner_outbox_off_lock_129k_settings() {
    use std::time::Instant;
    let dir = crate::plat::tmp::dir("bench-owner-outbox");
    let mut w = World::default();
    w.apply("BotSet", &json!({"id":"bub","name":"Bub","thread":"tb","at":1}));
    w.apply("SettingSet", &json!({"key":"uber.bot","value":"bub","at":1}));
    w.apply("SettingSet", &json!({"key":"uber.uid","value":"u1","at":1}));
    w.apply("SettingSet", &json!({"key":"machine.id","value":"m-self","at":1}));
    let boot = crate::bots::lease::boot_time_ms();
    w.apply("SettingSet", &json!({
        "key":"uber.r.u1.lease",
        "value":json!({"holder":"m-self","term":2,"state":"held","granted_boot_ms":boot,"ttl_ms":600_000,"margin_ms":10_000,"revoked":false}).to_string(),
        "at":2
    }));
    let mut dm = crate::ckpt::DiskMap::default();
    dm.insert("uber.bot".into(), "bub".into());
    for i in 0..129_262u32 {
        dm.insert(format!("z.pad.{i:06}"), format!("v{i}"));
    }
    let dm_path = dir.join("settings.bin");
    dm.compact_to(&dm_path).unwrap();
    w.settings = dm;

    let iters = 500usize;
    let t0 = Instant::now();
    for _ in 0..iters {
        // BEFORE: owner::remote(&w) reads update.probation from DiskMap while holding bots.world
        std::hint::black_box((remote(&w), w.lease()));
    }
    let before_us = t0.elapsed().as_secs_f64() * 1e6 / iters as f64;

    let t1 = Instant::now();
    for _ in 0..iters {
        // AFTER: under bots.world, only RAM fields + O(1) DiskMap Arc clone
        let ub_on = w.ub_on();
        let uid = w.uid();
        let lease_raw = if ub_on { w.reg(&uid, "lease") } else { String::new() };
        std::hint::black_box((ub_on, w.me(), uid, lease_raw, w.lease(), w.settings.clone()));
    }
    let after_us = t1.elapsed().as_secs_f64() * 1e6 / iters as f64;

    eprintln!(
        "BENCH owner_outbox bots.world hold (129,262 DiskMap settings):\n\
         - BEFORE (remote(&w) DiskMap pread under lock): {before_us:.2} us\n\
         - AFTER  (RAM snapshot + Arc clone under lock): {after_us:.2} us ({:.1}x faster)",
        before_us / after_us.max(0.01),
    );
    let _ = std::fs::remove_dir_all(&dir);
}
