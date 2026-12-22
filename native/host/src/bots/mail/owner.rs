//! owner.mail: waiting mail for the uberbot's triage follows the conversation, not the local bot
//! replica. A machine that is not the holder of the uberbot's conversation sends the waiting input to the holder with the signed `owner.mail` request over /far/rpc;
//! the holder imports it (journal body, header, a ticket and a receipt) and answers "committed", or "moved" when it no longer holds the lease. Only journal
//! coordinates and the original header/conversation enter the log; bodies stay in the journal. A run claims its input with RunSet (the mail lane's), and an input
//! that is running is never copied to a second machine.
//! The transport is the net lane's: `OwnerLink` (a signed POST to a linked machine) is installed with `Bots::set_owner_link`; with none, the outbox waits.
//! The receiving side is `Bots::owner_received(link, request)`, which the /far/rpc route calls with the request's link and `{"m":"owner.mail","p":{..}}`.
use super::{body_line, body_parse, store, Body, Conv, Hdr};
use crate::{api::Fut, bots::{rpc::{now_s, Bots}, world::World}};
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

fn gs<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }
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

/// Owner.register: the mapping from the mail's id, the local copy and the pending ticket
pub fn register(r: &Value, now: u64) -> Vec<Value> { let k = key(r); vec![set(&map_key(gs(r, "id")), &k, now), set(&local_key(&k), &show(r), now), set(&pending_key(&k), &show(r), now)] }

/// Owner.remote: this machine has an uberbot of the same conversation and is not its holder
pub fn remote(w: &World) -> bool { w.ub_on() && !w.holder_me() }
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
        Hdr { id: id.into(), conv: conv.into(), from: self.source_addr(origin, &m.from), to: addr(self), kind: m.kind.clone(), r#ref: if launchlike { self.source_id(origin, &m.r#ref) } else { m.r#ref.clone() },
            want: m.want.clone(), head: m.head.clone(), size: m.size, at: m.at }
    }
    fn import_conv(&self, c: &Conv, origin: &str, conv: &str, oldowner: &str) -> Conv {
        let mut parts: Vec<String> = c.parts.iter().map(|h| if oldowner.starts_with("bot:") && h == oldowner { addr(self) } else { self.source_addr(origin, h) }).collect();
        let own = addr(self); if !parts.contains(&own) { parts.insert(0, own) }
        Conv { id: conv.into(), subject: c.subject.clone(), kind: c.kind.clone(), parts, project: self.source_id(origin, &c.project), tags: c.tags.clone(), made: c.made, last: c.last, n: c.n }
    }
    /// Ub.link of the sender is the link the request arrived on
    fn owner_peer(&self, link: &str, p: &Value) -> bool { self.ub_on() && gs(p, "uid") == self.uid() && !link.is_empty() && self.link_of(gs(p, "sender")) == link }
    /// Owner.accept: the holder, at the lease term the sender used
    fn owner_accept(&self, link: &str, p: &Value) -> bool { self.ub_on() && self.holder_me() && gs(p, "uid") == self.uid() && gn(p, "term") == self.lease().1 && self.owner_peer(link, p) }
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
        let records: Vec<Value> = {
            let w = self.world_read().await;
            let is_remote = remote(&w);
            let ub = w.uber_bot();
            if is_remote || ub.is_empty() || !w.triage_owner(&ub) {
                records
            } else {
                let mail_on = w.setting("mail.on", "off") == "on";
                let ub_addr = format!("bot:{ub}");
                let mut conv_state: std::collections::HashMap<String, (bool, Vec<String>)> = std::collections::HashMap::new();
                records.into_iter().filter(|r| {
                    if !gs(r, "to").is_empty() { return true }
                    let (conv, id) = (gs(r, "conv"), gs(r, "id"));
                    if conv.is_empty() || id.is_empty() { return true }
                    let Some(hdr) = w.mail.headers(conv).iter().find(|h| h.id == id) else { return true };
                    let only_owner = hdr.to == ub_addr || (hdr.to.starts_with("room:") && !mail_on);
                    if !only_owner || hdr.kind == "launch" || super::done::triage_end_thread(id).is_some() { return true }
                    let (blocked, queue) = conv_state.entry(conv.to_string()).or_insert_with(|| {
                        let held = !w.setting(&hold_key(&ub, conv), "").is_empty();
                        let live = !w.mail.live(&ub, conv).is_empty();
                        let q = if held || live {
                            serde_json::from_str::<Value>(&w.setting(&queue_key(&ub, conv), "[]"))
                                .ok()
                                .and_then(|v| v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()))
                                .unwrap_or_default()
                        } else {
                            vec![]
                        };
                        (held || live, q)
                    });
                    !(*blocked && queue.iter().any(|q_id| q_id == id))
                }).collect()
            }
        };
        if records.is_empty() { return }
        for r in records {
            let (home, conv, id) = (self.hub.cfg.home.clone(), gs(&r, "conv").to_string(), gs(&r, "id").to_string());
            let ids: std::collections::HashSet<String> = [id].into();
            let b = tokio::task::spawn_blocking(move || store::exact(&store::path(&home, &conv), &ids).into_values().next()).await.ok().flatten();
            let Some(b) = b else { continue };
            let to = gs(&r, "to").to_string();
            if to.is_empty() {
                let _tx = self.tx_lock().await;
                let (is_remote, lease) = { let w = self.world_read().await; (remote(&w), w.lease()) };
                if is_remote {
                    let evs = self.owner_plan_snap(is_remote, &lease, &r).await;
                    self.owner_commit(evs).await;
                } else if self.owner_current(&r).await {
                    drop(_tx);
                    if let Some(rt) = self.router.get() { rt.routed(&b) } // Hub.owner.ready: Mail.route
                }
                continue
            }
            let (link, me, uid, ub, lease_term) = {
                let w = self.world_read().await;
                (w.link_of(&to), w.me(), w.uid(), w.uber_bot(), w.lease().1)
            };
            let req = self.owner_request_snap(&me, &uid, &ub, lease_term, &r, &b).await;
            let Some(l) = self.owner_link.get() else { continue };
            if link.is_empty() { continue }
            let ans = tokio::time::timeout(POST_TIMEOUT, l.post(&link, req)).await.ok().flatten();
            match ans {
                Some((200, body)) if response_is(&body, &r, "committed") => {
                    let _tx = self.tx_lock().await;
                    let bot = { self.world_read().await.uber_bot() };
                    let evs = self.owner_sent_snap(&bot, &r).await;
                    self.owner_commit(evs).await
                }
                Some((409, body)) if response_is(&body, &r, "moved") => {
                    let _tx = self.tx_lock().await;
                    let (is_remote, lease) = { let w = self.world_read().await; (remote(&w), w.lease()) };
                    let evs = self.owner_plan_snap(is_remote, &lease, &r).await;
                    self.owner_commit(evs).await
                }
                _ => {}
            }
        }
    }
    /// Owner.legacy (OwnerJob's start): every queued input of the uberbot has a ticket: one written before tickets existed gets its first, one a stop put back gets its own again
    pub async fn owner_legacy(&self) {
        if crate::copy::on() { return }
        let _tx = self.tx_lock().await;
        let settings = { self.world_read().await.settings.clone() };
        let mut entries = settings.entries_with_prefix("triage.queue.");
        entries.sort_by(|a, b| b.0.cmp(&a.0));
        let non_empty: Vec<(String, String, Vec<String>)> = entries.into_iter().filter_map(|(k, raw)| {
            if raw.len() <= 2 { return None }
            let parts: Vec<String> = serde_json::from_str(&k[13..]).ok()?;
            let [bot, conv] = <[String; 2]>::try_from(parts).ok()?;
            let ids: Vec<String> = serde_json::from_str(&raw).ok()?;
            (!ids.is_empty()).then_some((bot, conv, ids))
        }).collect();
        if non_empty.is_empty() { return }
        let (evs, to_track) = {
            let w = self.world_read().await; let (now, seq) = (now_s(), self.hub.store.len());
            let mut evs = vec![];
            let mut to_track = vec![];
            for (bot, conv, ids) in non_empty {
                if !w.triage_owner(&bot) { continue }
                for id in ids {
                    let Some(m) = w.mail.headers(&conv).iter().find(|h| h.id == id).cloned() else { continue };
                    let key = settings.get(&map_key(&id)).map(|v| v.into_owned()).unwrap_or_default();
                    if key.is_empty() { to_track.push((w.uber_bot(), w.uid(), w.me(), w.lease().1, Body { conv: w.mail.conv(&conv), mail: m, text: String::new() })) }
                    else if settings.get(&pending_key(&key)).map_or(true, |v| v.is_empty()) { // Owner.waiting.known
                        let prior: Value = serde_json::from_str(&settings.get(&local_key(&key)).map(|v| v.into_owned()).unwrap_or_default()).unwrap_or(Value::Null);
                        evs.extend(register(&attempt(&prior, "", w.lease().1, &format!("{now}:{seq}")), now));
                    }
                }
            }
            (evs, to_track)
        };
        let mut evs = evs;
        for (ub, uid, me, term, b) in &to_track {
            evs.extend(self.owner_track_snap(ub, uid, me, *term, b).await);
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
        let (peer_ok, accept_ok) = {
            let w = self.world_read().await;
            (w.owner_peer(link, p), w.owner_accept(link, p))
        };
        if !peer_ok { return (403, "owner identity mismatch".into()) }
        if !self.setting_or_empty(&rk).await.is_empty() { return (200, response(&r, "committed")) }
        if !accept_ok { return (409, response(&r, "moved")) }
        let prior: Value = serde_json::from_str(&self.setting_or_empty(&local_key(&k)).await).unwrap_or(Value::Null);
        let (b, changes, already_has) = {
            let w = self.world_read().await;
            let Some(b) = Self::owner_import_with_prior(&w, p, &prior) else { return (400, "invalid owner mail".into()) };
            let changes = self.owner_import_changes(&w.uber_bot(), w.lease().1, p, &b, now);
            let already_has = w.mail.has(&b.mail.id);
            (b, changes, already_has)
        };
        if already_has { // already filed here (an input that came back): only the ticket and receipt, and route it again
            if let Err(e) = self.hub.commit_many(&changes).await { eprintln!("owner.mail: {e:#}"); return (503, "mail not committed".into()) }
            drop(tx); if let Some(rt) = self.router.get() { rt.routed(&b) }
        } else if let Err(e) = self.file_body_with_tx(&tx, b, Some(changes), vec![]).await { eprintln!("owner.mail: {e}"); return (503, "mail not committed".into()) } else { drop(tx) }
        if !self.setting_or_empty(&rk).await.is_empty() { (200, response(&r, "committed")) } else { (503, "mail not committed".into()) }
    }
}

#[cfg(test)]
mod owner_cache_tests {
    use super::*;
    use crate::{hub::{Cfg, Hub}, presenter::Canned};

    struct NoInbox;
    impl crate::bots::rpc::Inbox for NoInbox {
        fn deliver<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str, _: Option<(String, String, String)>) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn stop<'a>(&'a self, _: &'a str) -> Fut<'a, ()> { Box::pin(async {}) }
        fn ride<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn note<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn owner_records_uses_setting_cache_zero_get_many_on_warm_poll_and_parity() {
        let dir = crate::plat::tmp::dir("owner-records-cache");
        let hub = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.1.0-dev".into(), commit: "c".into(), listen: "x".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let bots = Bots::start_with(hub.clone(), Arc::new(NoInbox)).await;

        let mut evs = Vec::new();
        for i in 0..24u64 {
            let k = format!("owner:[\"u\",\"m\",\"id-{i:02}\"]");
            let rec = json!({"uid":"u","origin":"m","mail":{"id":format!("id-{i:02}")},"id":format!("id-{i:02}"),"conv":"c1","stamp":format!("{i}")});
            evs.push(set(&pending_key(&k), &show(&rec), 1000 + i));
        }
        hub.commit_many(&evs).await.unwrap();
        let rep = hub.store.compact(&crate::store::CompactConfig {
            trigger_bytes: 512,
            hot_target_bytes: 512,
            segment_bytes: 4096,
            frame_bytes: 1024,
            min_archive_bytes: 256,
        }).unwrap();
        assert!(rep.lines_archived > 0);

        // Cold poll: returns 16 tickets (8 newest + 8 oldest), populates setting_cache.
        let cold = bots.owner_records().await;
        assert_eq!(cold.len(), 16);
        assert_eq!(cold[0]["id"], "id-23");
        assert_eq!(cold[7]["id"], "id-16");
        assert_eq!(cold[8]["id"], "id-00");
        assert_eq!(cold[15]["id"], "id-07");

        // Warm poll: 0 store.get_many calls, exact parity!
        hub.store.reset_get_many_calls();
        let warm = bots.owner_records().await;
        assert_eq!(warm, cold);
        assert_eq!(hub.store.get_many_calls(), 0, "warm owner_records must do 0 store.get_many calls");

        // Mutating one pending ticket invalidates only that key's seq and returns the updated ticket.
        let k23 = "owner:[\"u\",\"m\",\"id-23\"]";
        let updated = json!({"uid":"u","origin":"m","mail":{"id":"id-23"},"id":"id-23","conv":"c1","stamp":"updated"});
        hub.commit_many(&[set(&pending_key(k23), &show(&updated), 2000)]).await.unwrap();
        let after_mut = bots.owner_records().await;
        assert_eq!(after_mut[0]["stamp"], "updated");

        // Benchmark: apples-to-apples uncached store.get_many + parse vs warm setting_cache (`settings_by_key_seqs`).
        let iters = 200usize;
        let snap = { hub.model().await.settings_snapshot(&["owner.mail.pending."], &[]) };
        let mut items: Vec<(String, u32)> = snap.resolve_seqs().into_iter().filter(|(_, s)| *s > 0).collect();
        items.sort_unstable_by_key(|(_, s)| *s);
        let mut picked: Vec<(String, u32)> = Vec::with_capacity(16);
        for item in items.iter().rev().take(8) { picked.push(item.clone()); }
        for item in items.iter().take(8) { if !picked.iter().any(|(_, s)| *s == item.1) { picked.push(item.clone()); } }
        let picked_idxs: Vec<usize> = picked.iter().map(|(_, s)| *s as usize - 1).collect();

        let t_old = std::time::Instant::now();
        for _ in 0..iters {
            let mut n = 0usize;
            for l in hub.store.get_many(&picked_idxs).unwrap_or_default() {
                if let Some(t) = serde_json::from_str::<Value>(&l).ok().and_then(|v| v["value"].as_str().map(str::to_string)) {
                    if !t.is_empty() { n += 1; }
                }
            }
            std::hint::black_box(n);
        }
        let old_us = t_old.elapsed().as_secs_f64() * 1e6 / iters as f64;

        hub.store.reset_get_many_calls();
        let t_new = std::time::Instant::now();
        for _ in 0..iters {
            let vals = hub.settings_by_key_seqs(&picked);
            std::hint::black_box(vals.len());
        }
        let new_us = t_new.elapsed().as_secs_f64() * 1e6 / iters as f64;
        assert_eq!(hub.store.get_many_calls(), 0);
        eprintln!(
            "BENCH_OWNER_RECORDS (24 archived pending tickets, 16 picked): before_get_many={old_us:.1}us -> after_setting_cache={new_us:.1}us ({:.1}x)",
            old_us / new_us.max(0.01)
        );
    }
}

