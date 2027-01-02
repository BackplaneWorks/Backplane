//! The mail requests a client makes: mail.list, mail.read,
//! mail.find, mail.mark, mail.tag, mail.send. They are the person's: always on, whatever `mail.on` says. Bodies are read from the journal (store.rs) only here.
use super::{file::subject, store, Body, Conv, Hdr, Origin};
use crate::{api::{Caller, Fut, RpcHandler}, hub::Hub, state::fam::json::gnat as gn};
use crate::bots::{far::gs, rpc::{err, now_s, ok, Bots}, world::World};
use serde_json::{json, Value};
use std::sync::Arc;

fn data(id: &Value, v: Value) -> Value { json!({"t":"reply","id":id,"ok":true,"result":v}) }
/// Mail.limit
fn limit(n: u64) -> usize { n.min(200) as usize }

#[inline]
fn mark_ref<'a>(w: &'a World, bot: &str, conv: &str, kbuf: &mut String) -> Option<&'a super::mailbox::Mark> {
    kbuf.clear();
    kbuf.push_str(bot);
    kbuf.push('/');
    kbuf.push_str(conv);
    w.mail.marks.get(kbuf.as_str())
}
#[inline]
fn newest_ref<'a>(w: &'a World, conv: &str) -> Option<&'a Hdr> {
    w.mail.mails.get(conv).and_then(|hs| hs.first())
}
#[inline]
fn cmp_conv(a: &&Conv, b: &&Conv) -> std::cmp::Ordering {
    b.last.cmp(&a.last).then_with(|| a.id.cmp(&b.id))
}
#[inline]
fn bot_part_key(bot: &str) -> String {
    if bot.starts_with("thread:") {
        bot.to_string()
    } else {
        let mut s = String::with_capacity(4 + bot.len());
        s.push_str("bot:");
        s.push_str(bot);
        s
    }
}

/// Mail.row (zero-clone borrowed lookup using a reusable key buffer)
fn row_with_buf(w: &World, bot: &str, c: &Conv, kbuf: &mut String) -> Value {
    let mark = mark_ref(w, bot, &c.id, kbuf);
    let (status, mark_tags): (&str, &[String]) = match mark {
        Some(m) => (m.status.as_str(), m.tags.as_slice()),
        None => ("", &[]),
    };
    let last = newest_ref(w, &c.id);
    let (head, from) = match last {
        Some(h) => (h.head.as_str(), h.from.as_str()),
        None => ("", ""),
    };
    let mut tags: Vec<&str> = Vec::with_capacity(c.tags.len() + mark_tags.len());
    for t in &c.tags { tags.push(t.as_str()); }
    for t in mark_tags { tags.push(t.as_str()); }
    json!({"id":c.id,"subject":c.subject,"kind":c.kind,"parts":c.parts,"project":c.project,"tags":tags,"last":c.last,"n":c.n,"status":status,"unread":status == "unread","head":head,"from":from})
}
/// Mail.row
fn row(w: &World, bot: &str, c: &Conv) -> Value {
    let mut kbuf = String::with_capacity(bot.len() + 1 + c.id.len());
    row_with_buf(w, bot, c, &mut kbuf)
}
fn has(s: &str, q_lower: &str) -> bool {
    if q_lower.is_empty() { return true }
    if s.is_ascii() && q_lower.is_ascii() {
        let qb = q_lower.as_bytes();
        return s.as_bytes().windows(qb.len()).any(|w| w.eq_ignore_ascii_case(qb));
    }
    s.to_lowercase().contains(q_lower)
}
/// Box.search over short header metadata (zero-clone borrowed lookups)
fn search_with_buf(w: &World, bot: &str, c: &Conv, q: &str, kbuf: &mut String) -> bool {
    if q.is_empty() || has(&c.subject, q) || c.parts.iter().any(|p| has(p, q)) || c.tags.iter().any(|t| has(t, q)) {
        return true;
    }
    if let Some(m) = mark_ref(w, bot, &c.id, kbuf) {
        if m.tags.iter().any(|t| has(t, q)) {
            return true;
        }
    }
    if let Some(h) = newest_ref(w, &c.id) {
        if has(&h.head, q) {
            return true;
        }
    }
    false
}

/// Owned row data extracted under `bots.world` for the selected page (`<= 200` items),
/// so `serde_json::Value` allocation runs completely off-lock.
pub(crate) struct ConvRowData {
    pub(crate) id: String,
    pub(crate) subject: String,
    pub(crate) kind: String,
    pub(crate) parts: Vec<String>,
    pub(crate) project: String,
    pub(crate) tags: Vec<String>,
    pub(crate) last: u64,
    pub(crate) n: u64,
    pub(crate) status: String,
    pub(crate) head: String,
    pub(crate) from: String,
    pub(crate) want: String,
}
pub(crate) struct ConvPageData {
    pub(crate) rows: Vec<ConvRowData>,
    pub(crate) total: usize,
}
fn row_data(w: &World, bot: &str, c: &Conv, kbuf: &mut String) -> ConvRowData {
    let mark = mark_ref(w, bot, &c.id, kbuf);
    let (status, mark_tags): (&str, &[String]) = match mark {
        Some(m) => (m.status.as_str(), m.tags.as_slice()),
        None => ("", &[]),
    };
    let last = newest_ref(w, &c.id);
    let (head, from, want) = match last {
        Some(h) => (h.head.as_str(), h.from.as_str(), h.want.as_str()),
        None => ("", "", ""),
    };
    let mut tags = Vec::with_capacity(c.tags.len() + mark_tags.len());
    tags.extend(c.tags.iter().cloned());
    tags.extend(mark_tags.iter().cloned());
    ConvRowData {
        id: c.id.clone(),
        subject: c.subject.clone(),
        kind: c.kind.clone(),
        parts: c.parts.clone(),
        project: c.project.clone(),
        tags,
        last: c.last,
        n: c.n,
        status: status.to_string(),
        head: head.to_string(),
        from: from.to_string(),
        want: want.to_string(),
    }
}
fn row_data_to_json(r: ConvRowData) -> Value {
    let unread = r.status == "unread";
    json!({"id":r.id,"subject":r.subject,"kind":r.kind,"parts":r.parts,"project":r.project,"tags":r.tags,"last":r.last,"n":r.n,"status":r.status,"unread":unread,"head":r.head,"from":r.from})
}
pub(crate) fn list_page(w: &World, p: &Value) -> ConvPageData {
    let bot = p.get("bot").and_then(Value::as_str).unwrap_or("*");
    let (status, project) = (gs(p, "status"), gs(p, "project"));
    let skip = gn(p, "skip", 0) as usize;
    let lim = limit(gn(p, "n", 50));
    let all_bots = bot == "*";
    let key = if all_bots { String::new() } else { bot_part_key(bot) };
    let mut kbuf = String::with_capacity(bot.len() + 48);
    let mut hits: Vec<&Conv> = Vec::new();
    for c in w.mail.convs.values() {
        if !all_bots && !c.parts.iter().any(|part| part == key.as_str()) { continue }
        if !project.is_empty() && c.project != project { continue }
        if !status.is_empty() {
            let st_str = mark_ref(w, bot, &c.id, &mut kbuf).map_or("", |m| m.status.as_str());
            if st_str != status { continue }
        }
        hits.push(c);
    }
    let total = hits.len();
    if skip >= total || lim == 0 {
        return ConvPageData { rows: Vec::new(), total };
    }
    let end = skip.saturating_add(lim).min(total);
    if hits.len() > end {
        hits.select_nth_unstable_by(end, cmp_conv);
        hits.truncate(end);
    }
    if skip > 0 && skip < hits.len() {
        hits.select_nth_unstable_by(skip, cmp_conv);
        hits[skip..].sort_unstable_by(cmp_conv);
    } else {
        hits.sort_unstable_by(cmp_conv);
    }
    let rows = hits[skip..end].iter().map(|c| row_data(w, bot, c, &mut kbuf)).collect();
    ConvPageData { rows, total }
}
pub(crate) fn list_json(page: ConvPageData) -> Value {
    let convs: Vec<Value> = page.rows.into_iter().map(row_data_to_json).collect();
    json!({"convs":convs,"total":page.total})
}
pub fn list(w: &World, p: &Value) -> Value {
    list_json(list_page(w, p))
}
pub(crate) fn find_page(w: &World, p: &Value) -> ConvPageData {
    let bot = p.get("bot").and_then(Value::as_str).unwrap_or("*");
    let q = gs(p, "q").to_lowercase();
    let lim = limit(gn(p, "n", 50));
    if lim == 0 {
        return ConvPageData { rows: Vec::new(), total: 0 };
    }
    let all_bots = bot == "*";
    let key = if all_bots { String::new() } else { bot_part_key(bot) };
    let mut kbuf = String::with_capacity(bot.len() + 48);
    let mut hits: Vec<&Conv> = Vec::new();
    for c in w.mail.convs.values() {
        if !all_bots && !c.parts.iter().any(|part| part == key.as_str()) { continue }
        if !search_with_buf(w, bot, c, &q, &mut kbuf) { continue }
        hits.push(c);
    }
    if hits.len() > lim {
        hits.select_nth_unstable_by(lim, cmp_conv);
        hits.truncate(lim);
    }
    hits.sort_unstable_by(cmp_conv);
    let rows: Vec<ConvRowData> = hits.iter().map(|c| row_data(w, bot, c, &mut kbuf)).collect();
    let total = rows.len();
    ConvPageData { rows, total }
}
pub(crate) fn find_json(page: ConvPageData) -> Value {
    let convs: Vec<Value> = page.rows.into_iter().map(row_data_to_json).collect();
    json!({"total":page.total,"convs":convs})
}
pub fn find(w: &World, p: &Value) -> Value {
    find_json(find_page(w, p))
}
fn body_row(b: &Body) -> Value { let m = &b.mail; json!({"id":m.id,"from":m.from,"to":m.to,"kind":m.kind,"want":m.want,"at":m.at,"text":b.text}) }

impl Bots {
    pub(crate) async fn mail_read(&self, id: &Value, p: &Value) -> Vec<Value> {
        let (conv, bot, n) = (gs(p, "conv"), gs(p, "bot"), limit(gn(p, "n", 50))); let before = gs(p, "before").to_string();
        // under the writer tx lock only when marking seen; `bots.world_read` is always dropped before commit IO and blocking file reads.
        let snap = if !bot.is_empty() {
            let _tx = self.tx_lock().await;
            let (mark_ev, snap) = {
                let w = self.world_read().await;
                let now = now_s(); let c = w.mail.conv(conv);
                let ev = json!({"$":"MailMarked","bot":bot,"conv":conv,"status":"open","seen":c.last,"until":0,"at":now});
                let snap = if conv.starts_with("room:") { match room_snapshot(&w, conv, &before, n) { Ok(s) => Some(s), Err(e) => return vec![err(id, &e)] } } else { None };
                (ev, snap)
            };
            if let Err(e) = self.hub.commit(&mark_ev).await { return vec![err(id, &format!("{e:#}"))] }
            snap
        } else if conv.starts_with("room:") {
            let w = self.world_read().await;
            match room_snapshot(&w, conv, &before, n) { Ok(s) => Some(s), Err(e) => return vec![err(id, &e)] }
        } else {
            None
        };
        let (store_, home, c2) = (self.hub.store.clone(), self.hub.cfg.home.clone(), conv.to_string());
        let read = tokio::task::spawn_blocking(move || match snap { Some(s) => read_room(&store_, &home, &c2, s), None => read_plain(&home, &c2, &before, n) }).await;
        let (mails, more) = match read { Ok(Ok(v)) => v, Ok(Err(e)) => return vec![err(id, &e)], Err(e) => return vec![err(id, &e.to_string())] };
        let w = self.world_read().await;
        vec![data(id, json!({"conv":row(&w, bot, &w.mail.conv(conv)),"mails":mails,"more":more}))]
    }

    /// Mail.ui.request: the target must be a thread of this hub (a bot's address is its thread). A bot's thread: the mailbox only. Any other: the message is
    /// delivered to the thread as the person's first, then filed (Mail.send.worker's order), and the reply comes last, so a failed delivery or filing is told.
    ///
    async fn mail_send(&self, id: &Value, p: &Value) -> Vec<Value> {
        let to = gs(p, "to");
        let now = now_s(); let msg = self.hub_id("mail", now); let text = gs(p, "text");
        let o = Origin::new("person", "thread", "");
        let (thread, addr, is_bot, cid, old, bots_map, addr_th, already) = {
            let w = self.world_read().await;
            let thread = if let Some(t) = to.strip_prefix("thread:") { t.split('/').next().unwrap_or("").to_string() } else if let Some(b) = to.strip_prefix("bot:") { w.bot(b.split('/').next().unwrap_or("")).map(|b| b.thread.clone()).unwrap_or_default() } else { String::new() };
            if thread.is_empty() { return vec![err(id, "invalid mail target")] }
            let addr = w.mail_addr(&thread);
            let is_bot = w.bots.values().any(|b| !b.deleted && b.thread == thread);
            let cid = { let c = gs(p, "conv"); if c.is_empty() { super::route(&o, &addr) } else { c.to_string() } };
            let old = w.mail.conv(&cid);
            let (bots_map, addr_th) = if old.id.is_empty() {
                let bots_map = w.bots.values().filter(|b| !b.deleted).map(|b| (b.id.clone(), b.name.clone())).collect();
                let addr_th = if let Some(tid) = addr.strip_prefix("thread:") { tid.to_string() } else if let Some(bid) = addr.strip_prefix("bot:") { w.bot(bid).map(|b| b.thread.clone()).unwrap_or_default() } else { String::new() };
                (bots_map, addr_th)
            } else { (std::collections::HashMap::new(), String::new()) };
            let already = w.mail.has(&msg);
            (thread, addr, is_bot, cid, old, bots_map, addr_th, already)
        };
        let (exists, title_map, project) = {
            let m = self.hub.model().await;
            if !m.threads.contains_key(&thread) { return vec![err(id, "invalid mail target")] }
            let mut tm = std::collections::HashMap::new();
            if old.id.is_empty() {
                if let Some(tid) = addr.strip_prefix("thread:") {
                    if let Some(t) = m.threads.get(tid) { tm.insert(tid.to_string(), t.title.clone()); }
                }
            }
            let proj = if old.id.is_empty() && !addr_th.is_empty() { m.threads.get(&addr_th).map(|t| t.project.clone()).unwrap_or_default() } else { String::new() };
            (true, tm, proj)
        };
        let _ = exists;
        let conv = if old.id.is_empty() {
            let n = super::file::Names { bots: bots_map, threads: title_map };
            let subj = { let s = gs(p, "subject"); if s.is_empty() { subject(false, &n, &o, &addr) } else { s.to_string() } };
            Conv { id: cid.clone(), subject: subj, kind: super::conv_mail_kind(&cid, "thread"), parts: vec![o.from.clone(), addr.clone()], project, tags: vec![], made: now, last: now, n: 0 }
        } else { old };
        let mail = Hdr { id: msg.clone(), conv: cid.into(), from: "person".into(), to: addr.into(), kind: "thread".into(), r#ref: Default::default(), want: super::want("thread", gs(p, "want"), &super::flags(&o, text)).into(), head: super::head(text), size: super::bytes(text), at: now };
        let body = Body { conv, mail, text: text.into() };
        if !is_bot && !already { if let Err(e) = self.inbox_deliver_raw(&thread, &msg, text, None).await { return vec![err(id, &format!("could not deliver the message: {e}"))] } }
        let tx = self.tx_lock().await;
        if let Err(e) = self.file_body_tx(&tx, body).await { return vec![err(id, &e)] }
        vec![ok(id)]
    }
}

struct MailRpc(Arc<Bots>);
impl RpcHandler for MailRpc {
    fn methods(&self) -> &'static [&'static str] { &["mail.list", "mail.read", "mail.find", "mail.mark", "mail.tag", "mail.send"] }
    fn call<'a>(&'a self, _hub: &'a Arc<Hub>, _who: &'a Caller, id: &'a Value, method: &'a str, p: &'a Value) -> Fut<'a, Vec<Value>> {
        Box::pin(async move {
            let b = &self.0;
            match method {
                "mail.list" => { let w = b.world_read().await; vec![data(id, list(&w, p))] }
                "mail.find" => { let w = b.world_read().await; vec![data(id, find(&w, p))] }
                "mail.read" => b.mail_read(id, p).await,
                "mail.mark" => {
                    let status = p.get("status").and_then(Value::as_str).unwrap_or("open");
                    if !["unread", "open", "snoozed", "done"].contains(&gs(p, "status")) { return vec![err(id, "invalid mail status")] }
                    let _tx = b.tx_lock().await;
                    let seen = { let w = b.world_read().await; w.mail.conv(gs(p, "conv")).last };
                    let now = now_s();
                    match b.hub.commit_many(&[json!({"$":"MailMarked","bot":gs(p, "bot"),"conv":gs(p, "conv"),"status":status,"seen":seen,"until":gn(p, "until", 0),"at":now})]).await { Ok(_) => vec![ok(id)], Err(e) => vec![err(id, &format!("{e:#}"))] }
                }
                "mail.tag" => {
                    let _tx = b.tx_lock().await; let now = now_s();
                    let tags: Vec<&str> = p.get("tags").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
                    match b.hub.commit_many(&[json!({"$":"MailTagged","bot":gs(p, "bot"),"conv":gs(p, "conv"),"tags":tags.join("\n"),"at":now})]).await { Ok(_) => vec![ok(id)], Err(e) => vec![err(id, &format!("{e:#}"))] }
                }
                "mail.send" => b.mail_send(id, p).await,
                _ => vec![err(id, "unknown mail request")],
            }
        })
    }
}
pub fn register(hub: &Arc<Hub>, b: &Arc<Bots>) { hub.register_rpc(Arc::new(MailRpc(b.clone()))); }

/// What a room read copies under the lock: the conversation, the page's headers (newest first), whether headers remain, and the room's log lines
struct RoomSnap { c: Conv, page: Vec<Hdr>, more: bool, lines: Vec<usize> }
/// RoomHistory.page: the headers after the cursor
fn room_snapshot(w: &World, conv: &str, before: &str, n: usize) -> Result<RoomSnap, String> {
    let unknown = || format!("{conv}: unknown room conversation or mail cursor");
    let c = w.mail.conv(conv); if c.id.is_empty() { return Err(unknown()) }
    let hs = w.mail.headers(conv);
    let rest = if before.is_empty() { hs } else { &hs[hs.iter().position(|h| h.id == before).ok_or_else(unknown)? + 1..] };
    let page: Vec<Hdr> = rest.iter().take(n).cloned().collect(); let more = rest.len() > n;
    // which log lines hold a wanted text is the log's to say: the room's line numbers are copied (numbers, not text)
    Ok(RoomSnap { c, page, more, lines: w.room_lines.get(&conv[5..]).cloned().unwrap_or_default() })
}
type Read = (Vec<Value>, bool);
/// MailJob.room.*: each header's text from the room's RoomPosted line (a legacy post, searched newest first until all are found) or else from the journal;
/// a header whose text is in neither is an error, never a made-up body
fn read_room(store_: &crate::store::Store, home: &std::path::Path, conv: &str, s: RoomSnap) -> Result<Read, String> {
    let mut want: std::collections::HashSet<String> = s.page.iter().map(|h| h.id.clone()).collect();
    let mut texts: std::collections::HashMap<String, String> = Default::default();
    for line in s.lines.iter().rev() {
        if want.is_empty() { break }
        let Ok(raw) = store_.get(line - 1) else { continue };
        let Ok(e) = serde_json::from_str::<Value>(&raw) else { continue };
        let pid = e["id"].as_str().unwrap_or("");
        if want.remove(pid) { texts.insert(pid.to_string(), e["text"].as_str().unwrap_or("").to_string()); }
    }
    let from_journal = if want.is_empty() { Default::default() } else { store::exact(&store::path(home, conv), &want) };
    let mut mails = vec![];
    for h in &s.page {
        let text = match texts.get(&h.id) { Some(t) => t.clone(), None => match from_journal.get(&h.id) { Some(b) => b.text.clone(), None => return Err(format!("{conv}: mail body unavailable: {}", h.id)) } };
        mails.push(body_row(&Body { conv: s.c.clone(), mail: h.clone(), text }));
    }
    Ok((mails, s.more))
}
/// MailStore.read for a conversation that is no room's
fn read_plain(home: &std::path::Path, conv: &str, before: &str, n: usize) -> Result<Read, String> {
    let path = store::path(home, conv);
    let (bs, more) = match store::page(&path, before, n) {
        Ok(Some(p)) => p, Ok(None) => (vec![], false), // no journal yet: the conversation with no bodies
        Err(store::PageError::Cursor) => return Err(format!("{}: unknown mail cursor", path.display())),
        Err(store::PageError::Store(e)) => return Err(format!("{}: {e}", path.display())),
    };
    Ok((bs.iter().map(body_row).collect(), more))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bots::mail::mailbox::Mark;

    fn naive_row(w: &World, bot: &str, c: &Conv) -> Value {
        let mark = w.mail.mark_of(bot, &c.id);
        let last = w.mail.newest(&c.id);
        let tags: Vec<&String> = c.tags.iter().chain(mark.tags.iter()).collect();
        json!({"id":c.id,"subject":c.subject,"kind":c.kind,"parts":c.parts,"project":c.project,"tags":tags,"last":c.last,"n":c.n,"status":mark.status,"unread":mark.status == "unread","head":last.head,"from":last.from})
    }
    fn naive_scope<'a>(w: &'a World, bot: &str) -> Vec<&'a Conv> {
        let key = if bot.starts_with("thread:") { bot.to_string() } else { format!("bot:{bot}") };
        let mut v: Vec<&'a Conv> = w.mail.convs.values().filter(|c| bot == "*" || c.parts.contains(&key)).collect();
        v.sort_by(|a, b| b.last.cmp(&a.last).then_with(|| a.id.cmp(&b.id)));
        v
    }
    fn naive_search(w: &World, bot: &str, c: &Conv, q: &str) -> bool {
        q.is_empty() || has(&c.subject, q) || c.parts.iter().any(|p| has(p, q)) || c.tags.iter().any(|t| has(t, q)) || w.mail.mark_of(bot, &c.id).tags.iter().any(|t| has(t, q)) || has(&w.mail.newest(&c.id).head, q)
    }
    fn naive_list(w: &World, p: &Value) -> Value {
        let bot = p.get("bot").and_then(Value::as_str).unwrap_or("*");
        let (status, project) = (gs(p, "status"), gs(p, "project"));
        let all = naive_scope(w, bot);
        let plain = status.is_empty() && project.is_empty();
        let hits: Vec<&Conv> = if plain {
            all
        } else {
            all.into_iter().filter(|c| (status.is_empty() || w.mail.mark_of(bot, &c.id).status == status) && (project.is_empty() || c.project == project)).collect()
        };
        let total = hits.len();
        let page: Vec<Value> = hits.iter().skip(gn(p, "skip", 0) as usize).take(limit(gn(p, "n", 50))).map(|c| naive_row(w, bot, c)).collect();
        json!({"convs":page,"total":total})
    }
    fn naive_find(w: &World, p: &Value) -> Value {
        let bot = p.get("bot").and_then(Value::as_str).unwrap_or("*");
        let q = gs(p, "q").to_lowercase();
        let cs: Vec<Value> = naive_scope(w, bot).into_iter().filter(|c| naive_search(w, bot, c, &q)).take(limit(gn(p, "n", 50))).map(|c| naive_row(w, bot, c)).collect();
        json!({"total":cs.len(),"convs":cs})
    }

    fn build_mail_world(n_convs: usize) -> World {
        let mut w = World::default();
        let statuses = ["open", "unread", "done", "snoozed"];
        let projects = ["p0", "p1", "p2", "p3", ""];
        for i in 0..n_convs {
            let cid = format!("c{i:05}");
            let bot = if i % 3 == 0 { "b1" } else if i % 3 == 1 { "b2" } else { "b3" };
            let mut parts = vec!["person".to_string(), format!("bot:{bot}")];
            if i % 7 == 0 { parts.push("thread:t42".to_string()); }
            let last = 1_700_000_000u64 + ((i as u64 * 17) % 500);
            let tags = if i % 11 == 0 { vec!["urgent".to_string()] } else { vec![] };
            let subject = if i % 97 == 0 { format!("PCB review #{i}") } else { format!("Thread note {i}") };
            w.mail.convs.insert(cid.clone(), Conv {
                id: cid.clone(),
                subject,
                kind: "thread".into(),
                parts,
                project: projects[i % projects.len()].into(),
                tags,
                made: last - 10,
                last,
                n: 3,
            });
            let st_str = statuses[i % statuses.len()];
            let mtags = if i % 53 == 0 { vec!["FabQuote".to_string()] } else { vec![] };
            w.mail.marks.insert(format!("{bot}/{cid}"), Mark {
                bot: bot.into(),
                conv: cid.clone(),
                status: st_str.into(),
                seen: last,
                until: 0,
                tags: mtags,
            });
            let head = if i % 83 == 0 { format!("Gerber check passed for {i}") } else { format!("Status update {i}") };
            w.mail.mails.insert(cid.clone(), vec![Hdr {
                id: format!("m{i:05}"),
                conv: cid.into(),
                from: "person".into(),
                to: format!("bot:{bot}").into(),
                kind: "thread".into(),
                r#ref: Default::default(),
                want: "fyi".into(),
                head,
                size: 42,
                at: last,
            }]);
        }
        w
    }

    #[test]
    fn mail_list_and_find_exact_parity_and_bench() {
        use std::time::Instant;
        let w = build_mail_world(5_000);
        let list_cases = [
            json!({"bot":"*","n":50,"skip":0}),
            json!({"bot":"*","n":25,"skip":40}),
            json!({"bot":"b1","status":"unread","n":50,"skip":0}),
            json!({"bot":"b1","status":"unread","project":"p1","n":20,"skip":5}),
            json!({"bot":"b2","project":"p2","n":10,"skip":100}),
            json!({"bot":"thread:t42","n":30,"skip":0}),
            json!({"bot":"b1","status":"unread","n":0,"skip":0}),
            json!({"bot":"b1","status":"unread","n":50,"skip":99999}),
        ];
        for p in &list_cases {
            assert_eq!(list(&w, p), naive_list(&w, p), "list parity mismatch for {p}");
        }
        let find_cases = [
            json!({"bot":"*","q":"","n":50}),
            json!({"bot":"*","q":"pcb review","n":50}),
            json!({"bot":"b1","q":"fabquote","n":50}),
            json!({"bot":"b2","q":"gerber check","n":25}),
            json!({"bot":"thread:t42","q":"urgent","n":20}),
            json!({"bot":"*","q":"no_such_needle_xyz","n":50}),
            json!({"bot":"*","q":"pcb","n":0}),
        ];
        for p in &find_cases {
            assert_eq!(find(&w, p), naive_find(&w, p), "find parity mismatch for {p}");
        }

        // Benchmark: 5,000 conversations, 20 iterations
        let iters = 20u32;
        let p_list = json!({"bot":"b1","status":"unread","project":"p1","n":50,"skip":0});
        let p_find = json!({"bot":"b1","q":"gerber check","n":50});
        let t0 = Instant::now();
        for _ in 0..iters { std::hint::black_box(naive_list(&w, &p_list)); }
        let naive_list_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        let t1 = Instant::now();
        for _ in 0..iters { std::hint::black_box(list(&w, &p_list)); }
        let fast_list_ms = t1.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        let t2 = Instant::now();
        for _ in 0..iters { std::hint::black_box(naive_find(&w, &p_find)); }
        let naive_find_ms = t2.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        let t3 = Instant::now();
        for _ in 0..iters { std::hint::black_box(find(&w, &p_find)); }
        let fast_find_ms = t3.elapsed().as_secs_f64() * 1000.0 / iters as f64;

        eprintln!(
            "BENCH_MAIL_5K list: naive={naive_list_ms:.3}ms fast={fast_list_ms:.3}ms ({:.1}x) | find: naive={naive_find_ms:.3}ms fast={fast_find_ms:.3}ms ({:.1}x)",
            naive_list_ms / fast_list_ms.max(0.001),
            naive_find_ms / fast_find_ms.max(0.001),
        );
    }
}
