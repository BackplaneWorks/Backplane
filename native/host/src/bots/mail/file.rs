//! Filing: a mail's body is appended to its conversation's
//! journal, then its header events (and the owner ticket, for mail to the uberbot) are committed. Routing (waking triage and private threads) is slice 3:
//! `Router` is its seam. No text or address is logged here.
use super::{conv_event, header_event, store, Body, Conv, Hdr, Origin};
use crate::bots::{rpc::Bots, world::World};
use serde_json::{json, Value};
use std::path::PathBuf;

/// What happens after a mail is filed (Hub.mail.routed → B.Mail.route): triage runs and private threads. Slice 3.
pub trait Router: Send + Sync {
    fn routed(&self, body: &Body);
    /// the journal refused the body (B.Mail.failure: for mail to the uberbot, triage is told the delivery failed)
    fn failed(&self, body: &Body, why: store::StoreError);
}

/// ML.Mail.encode / ML.Conv.encode as JSON values (Body.mail.encode, Body.conv.encode)
pub fn mail_json(m: &Hdr) -> Value { json!({"id":m.id,"conv":m.conv,"from":m.from,"to":m.to,"kind":m.kind,"ref":m.r#ref,"want":m.want,"head":m.head,"size":m.size,"at":m.at}) }
pub fn conv_json(c: &Conv) -> Value { json!({"id":c.id,"subject":c.subject,"kind":c.kind,"parts":c.parts,"project":c.project,"tags":c.tags,"made":c.made,"last":c.last,"n":c.n}) }

/// What names an address in a conversation's subject: a bot's name, a thread's title, "Person", else the address
#[derive(Default)]
pub struct Names { pub bots: std::collections::HashMap<String, String>, pub threads: std::collections::HashMap<String, String> }
impl Names {
    /// Mail.name
    pub fn of(&self, addr: &str) -> String {
        if addr == "person" { return "Person".into() }
        if let Some(id) = addr.strip_prefix("bot:") { if let Some(n) = self.bots.get(id) { return n.clone() } }
        if let Some(id) = addr.strip_prefix("thread:") { if let Some(t) = self.threads.get(id) { return t.clone() } }
        addr.into()
    }
}
/// Mail.subject
pub fn subject(launch: bool, n: &Names, o: &Origin, to: &str) -> String { if launch { format!("Launch: {}", n.of(&o.from)) } else { format!("{} ↔ {}", n.of(&o.from), n.of(to)) } }
/// Mail.or
#[cfg(test)]
fn or(a: String, b: String) -> String { if a.is_empty() { b } else { a } }

impl World {
    /// Mail.addr: the address of the bot a thread belongs to, else of the thread
    pub fn mail_addr(&self, thread: &str) -> String { match self.bots.values().find(|b| !b.deleted && b.thread == thread) { Some(b) => format!("bot:{}", b.id), None => format!("thread:{thread}") } }
    /// Mail.sender: a post's sender as an address ("" is the person)
    pub fn mail_sender(&self, from: &str) -> String { if from.is_empty() { "person".into() } else { self.mail_addr(from) } }
}

impl Bots {
    /// O(1) variant of `names_for`: looks up only the thread titles referenced by `addrs` instead of cloning every thread in the hub.
    async fn names_for_addrs(&self, bots: std::collections::HashMap<String, String>, addrs: &[&str]) -> Names {
        let tids: Vec<&str> = addrs.iter().filter_map(|a| a.strip_prefix("thread:")).collect();
        let threads = if tids.is_empty() {
            std::collections::HashMap::new()
        } else {
            let m = self.hub.model().await;
            tids.into_iter()
                .filter_map(|id| m.threads.get(id).map(|t| (id.to_string(), t.title.clone())))
                .collect()
        };
        Names { bots, threads }
    }
    #[cfg(test)]
    pub(crate) async fn project_of(&self, w: &World, addr: &str) -> String {
        let th = if let Some(id) = addr.strip_prefix("thread:") { id.to_string() } else if let Some(id) = addr.strip_prefix("bot:") { w.bot(id).map(|b| b.thread.clone()).unwrap_or_default() } else { return String::new() };
        self.hub.model().await.threads.get(&th).map(|t| t.project.clone()).unwrap_or_default()
    }
    async fn project_of_thread(&self, th: &str) -> String {
        if th.is_empty() { return String::new() }
        self.hub.model().await.threads.get(th).map(|t| t.project.clone()).unwrap_or_default()
    }
    /// Mail.file without holding `bots.world` across disk IO or `commit_many` (caller holds `tx_lock()`).
    pub async fn file_mail_tx(&self, _tx: &tokio::sync::MutexGuard<'_, ()>, now: u64, o: &Origin, to: &str, text: &str, msg: &str) -> Result<bool, String> {
        self.file_operational_tx(_tx, now, o, to, text, msg, "", vec![]).await
    }
    /// Operational.mail without holding `bots.world` across disk IO or `commit_many` (caller holds `tx_lock()`).
    #[allow(clippy::too_many_arguments)]
    pub async fn file_operational_tx(&self, _tx: &tokio::sync::MutexGuard<'_, ()>, now: u64, o: &Origin, to: &str, text: &str, msg: &str, want: &str, after: Vec<Value>) -> Result<bool, String> {
        self.file_in_tx(_tx, now, o, to, text, msg, want, after, "").await
    }
    /// `file_in` without holding `bots.world` across `model()`, `store::append`, or `commit_many` (caller holds `tx_lock()`).
    #[allow(clippy::too_many_arguments)]
    pub async fn file_in_tx(&self, _tx: &tokio::sync::MutexGuard<'_, ()>, now: u64, o: &Origin, to: &str, text: &str, msg: &str, want: &str, after: Vec<Value>, conv: &str) -> Result<bool, String> {
        let conv_id = if conv.is_empty() { super::route(o, to) } else { conv.to_string() };
        let (has_msg, old, bots_map, from_th, to_th, owner_meta) = {
            let w = self.world_read().await;
            if w.mail.has(msg) {
                (true, Conv::default(), std::collections::HashMap::new(), String::new(), String::new(), None)
            } else {
                let old = w.mail.conv(&conv_id);
                let (bots_map, from_th, to_th) = if old.id.is_empty() {
                    let bots_map = w.bots.values().filter(|b| !b.deleted).map(|b| (b.id.clone(), b.name.clone())).collect();
                    let resolve_th = |addr: &str| -> String {
                        if let Some(id) = addr.strip_prefix("thread:") { id.to_string() }
                        else if let Some(id) = addr.strip_prefix("bot:") { w.bot(id).map(|b| b.thread.clone()).unwrap_or_default() }
                        else { String::new() }
                    };
                    (bots_map, resolve_th(&o.from), resolve_th(to))
                } else {
                    (std::collections::HashMap::new(), String::new(), String::new())
                };
                let live_bot_threads: std::collections::HashMap<String, String> = w.bots.values()
                    .filter(|b| !b.deleted)
                    .map(|b| (b.id.clone(), b.thread.clone()))
                    .collect();
                (false, old, bots_map, from_th, to_th, Some((live_bot_threads, w.settings.clone(), w.uid(), w.me(), w.lease().1)))
            }
        };
        let owner_snap = owner_meta.and_then(|(live_bot_threads, settings, uid, me, term)| {
            let (ub, is_owner) = super::run::resolve_uber_off_lock(&settings, &live_bot_threads);
            is_owner.then_some((ub, uid, me, term))
        });
        if has_msg {
            if !after.is_empty() { self.hub.commit_many(&after).await.map_err(|e| format!("{e:#}"))?; }
            return Ok(false);
        }
        let is_new_conv = old.id.is_empty();
        let conv = if is_new_conv {
            let n = self.names_for_addrs(bots_map, &[&o.from, to]).await;
            let subj = subject(o.kind == "launch", &n, o, to);
            let p1 = self.project_of_thread(&from_th).await;
            let project = if p1.is_empty() { self.project_of_thread(&to_th).await } else { p1 };
            Conv { id: conv_id.clone(), subject: subj, kind: super::conv_mail_kind(&conv_id, &o.kind), parts: vec![o.from.clone(), to.to_string()], project, tags: vec![], made: now, last: now, n: 0 }
        } else {
            old
        };
        let mail = Hdr { id: msg.into(), conv: conv_id.into(), from: (&o.from).into(), to: to.into(), kind: (&o.kind).into(), r#ref: (&o.r#ref).into(), want: super::want(&o.kind, want, &super::flags(o, text)).into(), head: super::head(text), size: super::bytes(text), at: now };
        self.file_new_unlocked(Body { conv, mail, text: text.into() }, is_new_conv, owner_snap, None, after).await
    }
    /// `file_room_mail` without holding `bots.world` across `store::append` or `commit_many` (caller holds `tx_lock()`).
    #[allow(clippy::too_many_arguments)]
    pub async fn file_room_mail_tx(&self, _tx: &tokio::sync::MutexGuard<'_, ()>, now: u64, from: &str, room: &str, text: &str, msg: &str, parts: Vec<String>, subject: &str) -> Result<bool, String> {
        let o = Origin::new(from, "room", room); let to = format!("room:{room}"); let conv = super::route(&o, &to);
        let c = Conv { id: conv.clone(), subject: subject.into(), kind: super::conv_mail_kind(&conv, "room"), parts, project: String::new(), tags: vec![], made: now, last: now, n: 0 };
        let mail = Hdr { id: msg.into(), conv: (&conv).into(), from: from.into(), to: to.into(), kind: "room".into(), r#ref: room.into(), want: "fyi".into(), head: super::head(text), size: super::bytes(text), at: now };
        let body = Body { conv: c, mail, text: text.into() };
        let (has_mail, is_new_conv, live_bot_threads, settings, uid, me, term) = {
            let w = self.world_read().await;
            let live_bot_threads: std::collections::HashMap<String, String> = w.bots.values()
                .filter(|b| !b.deleted)
                .map(|b| (b.id.clone(), b.thread.clone()))
                .collect();
            (
                w.mail.has(&body.mail.id),
                w.mail.conv(&body.conv.id).id.is_empty(),
                live_bot_threads,
                w.settings.clone(),
                w.uid(),
                w.me(),
                w.lease().1,
            )
        };
        let mail_on = settings.get("mail.on").as_deref() == Some("on");
        if mail_on && has_mail { return Ok(false); }
        let (ub, is_owner) = super::run::resolve_uber_off_lock(&settings, &live_bot_threads);
        let owner_snap = is_owner.then_some((ub, uid, me, term));
        self.file_new_unlocked(body, is_new_conv, owner_snap, None, vec![]).await
    }
    /// `file_body` without holding `bots.world` across `store::append` or `commit_many` (caller holds `tx_lock()`).
    pub async fn file_body_tx(&self, _tx: &tokio::sync::MutexGuard<'_, ()>, body: Body) -> Result<bool, String> {
        self.file_body_with_tx(_tx, body, None, vec![]).await
    }
    /// `file_body_with` without holding `bots.world` across `store::append` or `commit_many` (caller holds `tx_lock()`).
    pub async fn file_body_with_tx(&self, _tx: &tokio::sync::MutexGuard<'_, ()>, body: Body, extra: Option<Vec<Value>>, after: Vec<Value>) -> Result<bool, String> {
        let (skip, is_new_conv, owner_meta) = {
            let w = self.world_read().await;
            if w.mail.has(&body.mail.id) {
                (true, false, None)
            } else {
                let is_new_conv = w.mail.conv(&body.conv.id).id.is_empty();
                let owner_meta = if extra.is_some() {
                    None
                } else {
                    let live_bot_threads: std::collections::HashMap<String, String> = w.bots.values()
                        .filter(|b| !b.deleted)
                        .map(|b| (b.id.clone(), b.thread.clone()))
                        .collect();
                    Some((live_bot_threads, w.settings.clone(), w.uid(), w.me(), w.lease().1))
                };
                (false, is_new_conv, owner_meta)
            }
        };
        if skip { return Ok(false); }
        let owner_snap = owner_meta.and_then(|(live_bot_threads, settings, uid, me, term)| {
            let (ub, is_owner) = super::run::resolve_uber_off_lock(&settings, &live_bot_threads);
            is_owner.then_some((ub, uid, me, term))
        });
        self.file_new_unlocked(body, is_new_conv, owner_snap, extra, after).await
    }
    async fn file_new_unlocked(&self, body: Body, is_new_conv: bool, owner_snap: Option<(String, String, String, u64)>, extra: Option<Vec<Value>>, after: Vec<Value>) -> Result<bool, String> {
        let home = self.hub.cfg.home.clone(); let b2 = body.clone();
        if let Err(e) = tokio::task::spawn_blocking(move || store::append(&home, &b2)).await.map_err(|e| e.to_string())? {
            eprintln!("mail: append failed: {e}"); if let Some(r) = self.router.get() { r.failed(&body, e) } return Err(e.to_string())
        }
        let mut ev: Vec<Value> = vec![];
        if is_new_conv { ev.push(conv_event(&body.conv)) }
        ev.push(header_event(&body.mail));
        match extra {
            Some(x) => ev.extend(x),
            None => if let Some((ub, uid, me, term)) = owner_snap {
                ev.extend(self.owner_track_snap(&ub, &uid, &me, term, &body).await);
            }
        }
        ev.extend(after);
        self.hub.commit_many(&ev).await.map_err(|e| format!("{e:#}"))?;
        if let Some(r) = self.router.get() { r.routed(&body) }
        Ok(true)
    }
    pub(super) async fn owner_track_snap(&self, ub: &str, uid: &str, me: &str, term: u64, b: &Body) -> Vec<Value> {
        let addr = format!("bot:{ub}"); let m = &b.mail;
        let addressed = m.to == addr || b.conv.parts.iter().any(|p| *p == addr);
        let inbound = m.from != addr && (m.to == addr || m.to.starts_with("room:"));
        if !(addressed && inbound) || self.hub.setting(&format!("owner.mail.id.{}", m.id)).await.map_or(false, |v| !v.is_empty()) { return vec![] }
        let rec = json!({"uid":uid,"origin":me,"mail":mail_json(m),"conversation":conv_json(&b.conv),"id":m.id,"conv":m.conv,"stamp":format!("{}:{}:{}", m.at, self.hub.store.len(), term)});
        let key = format!("owner:{}", json!([uid, me, m.id]));
        let r = rec.to_string();
        vec![json!({"$":"SettingSet","key":format!("owner.mail.id.{}", m.id),"value":key,"at":m.at}), json!({"$":"SettingSet","key":format!("owner.mail.local.{key}"),"value":r,"at":m.at}),
            json!({"$":"SettingSet","key":format!("owner.mail.pending.{key}"),"value":r,"at":m.at})]
    }
    /// Operational.mail: `want`: "fyi", "act", or "" for the kind's own; `after`: the producer's acknowledgements, committed with the header (alone when the header is there already)
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub async fn file_operational(&self, w: &World, now: u64, o: &Origin, to: &str, text: &str, msg: &str, want: &str, after: Vec<Value>) -> Result<bool, String> { self.file_in(w, now, o, to, text, msg, want, after, "").await }
    /// `conv`: the conversation it joins, "" for Mail.route's
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub async fn file_in(&self, w: &World, now: u64, o: &Origin, to: &str, text: &str, msg: &str, want: &str, after: Vec<Value>, conv: &str) -> Result<bool, String> {
        if w.mail.has(msg) { if !after.is_empty() { self.hub.commit_many(&after).await.map_err(|e| format!("{e:#}"))?; } return Ok(false) }
        let conv_id = if conv.is_empty() { super::route(o, to) } else { conv.to_string() };
        let old = w.mail.conv(&conv_id);
        let conv = if old.id.is_empty() {
            let bots_map = w.bots.values().filter(|b| !b.deleted).map(|b| (b.id.clone(), b.name.clone())).collect();
            let n = self.names_for_addrs(bots_map, &[&o.from, to]).await;
            let subj = subject(o.kind == "launch", &n, o, to);
            let project = or(self.project_of(w, &o.from).await, self.project_of(w, to).await);
            Conv { id: conv_id.clone(), subject: subj, kind: super::conv_mail_kind(&conv_id, &o.kind), parts: vec![o.from.clone(), to.to_string()], project, tags: vec![], made: now, last: now, n: 0 }
        } else { old };
        let mail = Hdr { id: msg.into(), conv: conv_id.into(), from: (&o.from).into(), to: to.into(), kind: (&o.kind).into(), r#ref: (&o.r#ref).into(), want: super::want(&o.kind, want, &super::flags(o, text)).into(), head: super::head(text), size: super::bytes(text), at: now };
        self.file_body_with(w, Body { conv, mail, text: text.into() }, None, after).await
    }
    /// `extra`: the changes that replace Owner.track's (an imported owner mail brings its own ticket and receipt); `after`: Operational.after's, last in the commit
    #[cfg(test)]
    pub async fn file_body_with(&self, w: &World, body: Body, extra: Option<Vec<Value>>, after: Vec<Value>) -> Result<bool, String> {
        if w.mail.has(&body.mail.id) { return Ok(false) }
        self.file_new(w, body, extra, after).await
    }
    #[cfg(test)]
    async fn file_new(&self, w: &World, body: Body, extra: Option<Vec<Value>>, after: Vec<Value>) -> Result<bool, String> {
        let home = self.hub.cfg.home.clone(); let b2 = body.clone();
        if let Err(e) = tokio::task::spawn_blocking(move || store::append(&home, &b2)).await.map_err(|e| e.to_string())? {
            // MailJob.failed: counted and logged (the kind only); the changes that led here stay committed, as in ; mail to the uberbot's triage is told by the router
            eprintln!("mail: append failed: {e}"); if let Some(r) = self.router.get() { r.failed(&body, e) } return Err(e.to_string())
        }
        let mut ev: Vec<Value> = vec![];
        if w.mail.conv(&body.conv.id).id.is_empty() { ev.push(conv_event(&body.conv)) }
        ev.push(header_event(&body.mail));
        match extra { Some(x) => ev.extend(x), None => ev.extend(self.owner_track(w, &body).await) }
        ev.extend(after);
        self.hub.commit_many(&ev).await.map_err(|e| format!("{e:#}"))?;
        if let Some(r) = self.router.get() { r.routed(&body) }
        Ok(true)
    }
    /// Owner.track: mail addressed to the uberbot's triage is recorded as a ticket (journal coordinates and header only, never the text)
    #[cfg(test)]
    async fn owner_track(&self, w: &World, b: &Body) -> Vec<Value> {
        let ub = w.uber_bot();
        if !w.triage_owner(&ub) { return vec![] }
        let addr = format!("bot:{ub}"); let m = &b.mail;
        let addressed = m.to == addr || b.conv.parts.iter().any(|p| *p == addr);
        let inbound = m.from != addr && (m.to == addr || m.to.starts_with("room:"));
        if !(addressed && inbound) || self.hub.setting(&format!("owner.mail.id.{}", m.id)).await.map_or(false, |v| !v.is_empty()) { return vec![] }
        let rec = json!({"uid":w.uid(),"origin":w.me(),"mail":mail_json(m),"conversation":conv_json(&b.conv),"id":m.id,"conv":m.conv,"stamp":format!("{}:{}:{}", m.at, self.hub.store.len(), w.lease().1)});
        let key = format!("owner:{}", json!([w.uid(), w.me(), m.id]));
        let r = rec.to_string();
        vec![json!({"$":"SettingSet","key":format!("owner.mail.id.{}", m.id),"value":key,"at":m.at}), json!({"$":"SettingSet","key":format!("owner.mail.local.{key}"),"value":r,"at":m.at}),
            json!({"$":"SettingSet","key":format!("owner.mail.pending.{key}"),"value":r,"at":m.at})]
    }
}

impl Bots {
    /// MailStore.recover + Hub.mail.recovered: a body that reached the journal but whose header never reached the log (a crash between the two) gets its
    /// ConvSet (if the conversation is unknown), MailPosted and, for the uberbot's, an owner ticket now (the outbox walk routes it).
    pub async fn mail_recover(&self) -> usize {
        if crate::copy::on() { return 0 } // it commits headers: not on a copy of a log
        let dir = self.hub.cfg.home.join("mail");
        let mut names: Vec<PathBuf> = tokio::task::spawn_blocking(move || std::fs::read_dir(&dir).map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().map_or(false, |x| x == "jsonl")).collect()).unwrap_or_default()).await.unwrap_or_default();
        names.sort();
        let mut all_headers: Vec<(Conv, Hdr)> = vec![];
        for p in names { // one journal at a time, one line at a time: no body text survives, only the headers the box lacks
            all_headers.extend(tokio::task::spawn_blocking(move || store::headers(&p)).await.unwrap_or_default());
        }
        if all_headers.is_empty() { return 0 }
        // Deduplicate journal headers by message id strictly off-lock before touching `bots.world` or `tx_lock`.
        let mut deduped: Vec<(Conv, Hdr)> = Vec::with_capacity(all_headers.len());
        let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::with_capacity(all_headers.len());
        for (c, m) in all_headers {
            if seen_ids.insert(m.id.clone()) {
                deduped.push((c, m));
            }
        }
        // Fast off-tx check in bounded chunks under `world_read()` so large mail journals (e.g. 20k+ headers)
        // never stall writers or `tx_lock()` on boot when nothing needs recovery (the 99.99% case).
        const CHUNK: usize = 1024;
        let mut missing: Vec<(Conv, Hdr)> = Vec::new();
        let mut iter = deduped.into_iter();
        loop {
            let mut batch: Vec<(Conv, Hdr)> = Vec::new();
            for _ in 0..CHUNK {
                match iter.next() {
                    Some(item) => batch.push(item),
                    None => break,
                }
            }
            if batch.is_empty() { break }
            {
                let w = self.world_read().await;
                for item in batch {
                    if !w.mail.has(&item.1.id) {
                        missing.push(item);
                    }
                }
            }
            if iter.len() > 0 {
                tokio::task::yield_now().await;
            }
        }
        if missing.is_empty() { return 0 }

        let _tx = self.tx_lock().await;
        let (mut ev, mut convs): (Vec<Value>, std::collections::HashSet<String>) = (vec![], Default::default());
        let mut to_track: Vec<Body> = vec![];
        let owner_meta = {
            let w = self.world_read().await;
            for (c, m) in missing {
                if w.mail.has(&m.id) { continue }
                if w.mail.conv(&c.id).id.is_empty() && convs.insert(c.id.clone()) { ev.push(conv_event(&c)) }
                ev.push(header_event(&m));
                to_track.push(Body { conv: c, mail: m, text: String::new() });
            }
            if to_track.is_empty() {
                None
            } else {
                let live_bot_threads: std::collections::HashMap<String, String> = w.bots.values()
                    .filter(|b| !b.deleted)
                    .map(|b| (b.id.clone(), b.thread.clone()))
                    .collect();
                Some((live_bot_threads, w.settings.clone(), w.uid(), w.me(), w.lease().1))
            }
        };
        let owner_snap = owner_meta.and_then(|(live_bot_threads, settings, uid, me, term)| {
            let (ub, is_owner) = super::run::resolve_uber_off_lock(&settings, &live_bot_threads);
            is_owner.then_some((ub, uid, me, term))
        });
        if let Some((ub, uid, me, term)) = owner_snap {
            for b in &to_track {
                ev.extend(self.owner_track_snap(&ub, &uid, &me, term, b).await); // Owner.recovered: a body that survived a torn commit is new input
            }
        }
        let n = ev.iter().filter(|e| e["$"] == "MailPosted").count();
        if n > 0 && self.hub.commit_many(&ev).await.is_err() { return 0 }
        n
    }
}

#[cfg(test)]
mod perf_tests {
    use super::*;
    use crate::hub::{Cfg, Hub};
    use crate::presenter::Canned;
    use std::sync::Arc;

    struct NoInbox;
    impl crate::bots::rpc::Inbox for NoInbox {
        fn deliver<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str, _: Option<(String, String, String)>) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn stop<'a>(&'a self, _: &'a str) -> crate::api::Fut<'a, ()> { Box::pin(async {}) }
        fn ride<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
        fn note<'a>(&'a self, _: &'a str, _: &'a str, _: &'a str) -> crate::api::Fut<'a, Result<(), String>> { Box::pin(async { Ok(()) }) }
    }

    #[tokio::test]
    async fn mail_recover_dedups_chunks_short_circuits_and_recovers_missing() {
        let dir = crate::plat::tmp::dir("mail-recover-chunked");
        let hub = Hub::start(
            Cfg { home: dir.to_path_buf(), version: "0.17.4".into(), commit: "c".into(), listen: "127.0.0.1:0".into(), os: "linux".into(), arch: "x64".into() },
            Arc::new(Canned { reply: json!({}) }),
        ).await.unwrap();
        let bots = Bots::start_with(hub.clone(), Arc::new(NoInbox)).await;

        let mail_dir = dir.join("mail");
        std::fs::create_dir_all(&mail_dir).unwrap();
        let journal = mail_dir.join("m-2026-12.jsonl");

        // Pre-populate 2,400 known headers (> 2x CHUNK=1024) in both hub log and mail journal,
        // plus duplicate journal entries and 3 genuinely missing headers.
        let known_n = 2_400usize;
        let conv1 = Conv {
            id: "c1".into(),
            subject: "Inbox".into(),
            kind: "person".into(),
            parts: vec!["person".into(), "bot:b1".into()],
            made: 1,
            last: 1,
            n: 0,
            ..Default::default()
        };
        let mut evs = Vec::with_capacity(known_n + 1);
        evs.push(conv_event(&conv1));
        let mut lines = String::new();
        for i in 0..known_n {
            let hdr = Hdr {
                id: format!("msg-{i:05}"),
                conv: "c1".into(),
                from: "person".into(),
                to: "bot:b1".into(),
                kind: "person".into(),
                want: "fyi".into(),
                head: "Subj".into(),
                size: 4,
                at: 1_000_000 + i as u64,
                ..Default::default()
            };
            evs.push(header_event(&hdr));
            let line = super::super::body_line(&Body { conv: conv1.clone(), mail: hdr, text: "body".into() });
            lines.push_str(&line);
            if i % 4 == 0 {
                // Duplicate entry in journal to exercise off-lock dedup.
                lines.push_str(&line);
            }
        }
        hub.commit_many(&evs).await.unwrap();
        std::fs::write(&journal, &lines).unwrap();

        // Measure baseline single-lock scan (old behavior: hold tx_lock + world_read over all raw journal headers with inline HashSet dedup)
        // vs new chunked off-lock dedup + bounded world_read chunks (<=1024/lock, 0 tx_lock when 0 missing).
        let raw_headers = store::headers(&journal);
        assert_eq!(raw_headers.len(), known_n + known_n / 4);
        let t_old = std::time::Instant::now();
        {
            let _tx = bots.tx_lock().await;
            let w = bots.world_read().await;
            let mut seen = std::collections::HashSet::new();
            let mut missing_old = 0usize;
            for (_c, m) in &raw_headers {
                if w.mail.has(&m.id) || !seen.insert(m.id.clone()) { continue }
                missing_old += 1;
            }
            assert_eq!(missing_old, 0);
        }
        let old_hold_us = t_old.elapsed().as_secs_f64() * 1e6;

        // Measure max single world_read() chunk hold with the new algorithm (off-lock dedup + CHUNK=1024).
        let mut deduped = Vec::with_capacity(raw_headers.len());
        let mut seen_ids = std::collections::HashSet::with_capacity(raw_headers.len());
        for (c, m) in raw_headers {
            if seen_ids.insert(m.id.clone()) { deduped.push((c, m)); }
        }
        let mut max_chunk_hold_us = 0.0f64;
        for chunk in deduped.chunks(1024) {
            let tc = std::time::Instant::now();
            {
                let w = bots.world_read().await;
                for (_, m) in chunk {
                    assert!(w.mail.has(&m.id));
                }
            }
            max_chunk_hold_us = max_chunk_hold_us.max(tc.elapsed().as_secs_f64() * 1e6);
        }

        // 1. All journal headers already in world: must short-circuit with 0 recovered and 0 new commits.
        let before_len = hub.store.len();
        let rec0 = bots.mail_recover().await;
        assert_eq!(rec0, 0);
        assert_eq!(hub.store.len(), before_len, "0-missing mail_recover must not commit anything");

        // 2. Append 3 missing headers (each duplicated twice in the journal, one in a new conv c2).
        let conv2 = Conv {
            id: "c2".into(),
            subject: "New".into(),
            kind: "person".into(),
            parts: vec!["person".into(), "bot:b1".into()],
            made: 2,
            last: 2,
            n: 0,
            ..Default::default()
        };
        let mut extra = String::new();
        for k in 0..3u64 {
            let conv = if k == 2 { conv2.clone() } else { conv1.clone() };
            let hdr = Hdr {
                id: format!("msg-missing-{k}"),
                conv: (&conv.id).into(),
                from: "person".into(),
                to: "bot:b1".into(),
                kind: "person".into(),
                want: "fyi".into(),
                head: "Missing".into(),
                size: 14,
                at: 2_000_000 + k,
                ..Default::default()
            };
            let line = super::super::body_line(&Body { conv, mail: hdr, text: "recovered body".into() });
            extra.push_str(&line);
            extra.push_str(&line);
        }
        use std::io::Write;
        std::fs::OpenOptions::new().append(true).open(&journal).unwrap().write_all(extra.as_bytes()).unwrap();

        let rec1 = bots.mail_recover().await;
        assert_eq!(rec1, 3, "must recover exactly 3 unique missing headers");
        // Verify all 3 are now in world and a second call returns 0.
        {
            let w = bots.world_read().await;
            for k in 0..3u64 {
                assert!(w.mail.has(&format!("msg-missing-{k}")));
            }
            assert_eq!(w.mail.conv("c2").id, "c2");
        }
        assert_eq!(bots.mail_recover().await, 0);
        eprintln!(
            "BENCH mail_recover (3000 journal lines / 2400 unique, 0 missing): old_single_lock_hold={old_hold_us:.1}us new_max_chunk_hold={max_chunk_hold_us:.1}us speedup={:.1}x (tx_lock=0)",
            old_hold_us / max_chunk_hold_us.max(0.001)
        );
    }
}
